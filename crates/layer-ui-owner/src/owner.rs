use crate::capy_app::{
    CapySharedState as SharedState, CapyUiEvent, CapyUiMsg as UiMsg, HostServices,
    PublishedBackdropSource, brush_stamp_key, brush_stamp_pool, layer_thumb_key,
    layer_thumb_pool, to_backdrop_regions,
};
use crate::owner_state::{GesturePhase, OwnerMsg, OwnerQuery, dark_theme_from_env};
use ctk_runtime::platform::{LoopWaker, ShellHandle};
use ctk_runtime::state::{ChannelSender, CompMsg, CompSender, ShellCmd};
use layer_canvas_host::clock::FRAME_NS;
use layer_canvas_host::pacing::{
    StrokeTarget, canvas_deadline_aligned, plan_canvas_deadline, should_expedite_pen_down,
    stroke_rearm_not_before,
};
use layer_canvas_host::render_thread::{RenderWorker, WakeHost};
use layer_canvas_host::surface::{CanvasParent, Geometry};
use layer_core::Point;
use layer_engine::{PenEvent, PenPhase, SampleFlags, ToolKind};
use layer_render::{CanvasRenderer, FrameDemand};
use layer_ui::proof_panel::ProofAction;
use layer_ui::{
    BubbleAction, CanvasCursor, ColorAction, ColorWheelPart, ContactPhase, DocumentLocation,
    EffectAction, Localizer, NumericOperation, Platform, PointerButton, PointerKind, ResizeEdge,
    TouchPolicy, UiAction, UiChange, UiInput, UiLanguage, UiSession, UiSnapshot, WorkspacePreset,
};
use layer_workspace::{Owner as WorkspaceOwner, StoreWorker, WorkspaceController, WorkspaceInput};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn wall_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

const STROKE_SAFE_UI_REGIONS: u32 = layer_ui::regions::SETTINGS
    | layer_ui::regions::LAYOUT
    | layer_ui::regions::HOST
    | layer_ui::regions::CUSTOMIZATION
    | layer_ui::regions::BUBBLES;

const CHROME_VISIBLE_REGIONS: u32 = STROKE_SAFE_UI_REGIONS
    | layer_ui::regions::BRUSH
    | layer_ui::regions::DOCUMENT
    | layer_ui::regions::COMMANDS
    | layer_ui::regions::COLOR_PREVIEW
    | layer_ui::regions::HISTOGRAM;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum ContinuousKey {
    LayerOpacity(Option<u64>),
    BrushSize,
    BrushOpacity,
    BrushStrength,
    ToolSetting(String),
    ToolSettingMove(String),
    Zoom,
    Rotation,
    ColorWheel(std::mem::Discriminant<ColorWheelPart>),
    HdrIntensity,
    DragDivider(u32),
    DragWorkspace,
    ResizeFloating(u32, std::mem::Discriminant<ResizeEdge>),
    BubbleDrag,
    Navigator,
    EffectSet(u64, String),
    EffectLayerOpacity(u64),
    EffectNumber(u64, String),
    ProofDial,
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
        EffectAction::Gesture {
            phase: ContactPhase::Move,
            action,
        } => effect_action_continuous_key(action),
        _ => None,
    }
}

fn continuous_action_key(action: &UiAction) -> Option<ContinuousKey> {
    match action {
        UiAction::SetLayerOpacity { id, .. } => Some(ContinuousKey::LayerOpacity(*id)),
        UiAction::SetBrushSize { .. } => Some(ContinuousKey::BrushSize),
        UiAction::SetBrushOpacity { .. } => Some(ContinuousKey::BrushOpacity),
        UiAction::SetBrushStrength { .. } => Some(ContinuousKey::BrushStrength),
        UiAction::SetToolSetting { id, .. } => Some(ContinuousKey::ToolSetting(id.clone())),
        UiAction::ToolSettingContact {
            id,
            phase: ContactPhase::Move,
            ..
        } => Some(ContinuousKey::ToolSettingMove(id.clone())),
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
        _ => false,
    }
}

fn coalesce_owner_batch(batch: Vec<OwnerMsg>) -> Vec<OwnerMsg> {
    if batch.len() <= 1 {
        return batch;
    }
    let mut out: Vec<OwnerMsg> = Vec::with_capacity(batch.len());
    let mut active_slots: HashMap<ContinuousKey, usize> = HashMap::new();
    let mut hover_slot: Option<usize> = None;
    let mut thumb_slot: Option<usize> = None;

    for msg in batch {
        match msg {
            OwnerMsg::DispatchAsync {
                action,
                seq,
                accepted_ns,
            } => {
                if let Some(key) = continuous_action_key(&action) {
                    if let Some(&idx) = active_slots.get(&key) {
                        if let OwnerMsg::DispatchAsync {
                            action: prev_action,
                            seq: prev_seq,
                            accepted_ns: prev_acc,
                        } = &mut out[idx]
                        {
                            *prev_action = action;
                            *prev_seq = (*prev_seq).max(seq);
                            *prev_acc = (*prev_acc).max(accepted_ns);
                        }
                    } else {
                        let idx = out.len();
                        active_slots.insert(key, idx);
                        out.push(OwnerMsg::DispatchAsync {
                            action,
                            seq,
                            accepted_ns,
                        });
                    }
                } else {
                    active_slots.clear();
                    out.push(OwnerMsg::DispatchAsync {
                        action,
                        seq,
                        accepted_ns,
                    });
                }
            }
            OwnerMsg::DispatchProofAsync {
                action,
                seq,
                accepted_ns,
            } => {
                let coalescable = matches!(
                    action,
                    ProofAction::Dial {
                        phase: ContactPhase::Move,
                        ..
                    }
                );
                if coalescable {
                    if let Some(&idx) = active_slots.get(&ContinuousKey::ProofDial) {
                        if let OwnerMsg::DispatchProofAsync {
                            action: prev_action,
                            seq: prev_seq,
                            accepted_ns: prev_acc,
                        } = &mut out[idx]
                        {
                            *prev_action = action;
                            *prev_seq = (*prev_seq).max(seq);
                            *prev_acc = (*prev_acc).max(accepted_ns);
                        }
                    } else {
                        let idx = out.len();
                        active_slots.insert(ContinuousKey::ProofDial, idx);
                        out.push(OwnerMsg::DispatchProofAsync {
                            action,
                            seq,
                            accepted_ns,
                        });
                    }
                } else {
                    active_slots.clear();
                    out.push(OwnerMsg::DispatchProofAsync {
                        action,
                        seq,
                        accepted_ns,
                    });
                }
            }
            OwnerMsg::PointerHover(event) => {
                if let Some(idx) = hover_slot {
                    out[idx] = OwnerMsg::PointerHover(event);
                } else {
                    hover_slot = Some(out.len());
                    out.push(OwnerMsg::PointerHover(event));
                }
            }
            OwnerMsg::RequestThumbnails(reqs) => {
                if let Some(idx) = thumb_slot {
                    if let OwnerMsg::RequestThumbnails(existing) = &mut out[idx] {
                        existing.extend(reqs);
                    }
                } else {
                    thumb_slot = Some(out.len());
                    out.push(OwnerMsg::RequestThumbnails(reqs));
                }
            }
            other => {
                active_slots.clear();
                hover_slot = None;
                thumb_slot = None;
                out.push(other);
            }
        }
    }
    out
}

struct OwnerWakeHost {
    waker: Arc<dyn LoopWaker>,
    local_tx: mpsc::Sender<OwnerMsg>,
    comp_tx: CompSender,
}

impl WakeHost for OwnerWakeHost {
    fn wake_canvas(&self) {
        self.waker.wake();
    }

    fn chrome_ready(&self, _owner: u64) {
        self.waker.wake();
    }

    fn brush_stamp(&self, _owner: u64) {
        self.waker.wake();
    }

    fn request_parent_commit(&self) {
        let _ = self.comp_tx.send(CompMsg::ParentCommitOnly);
    }

    fn schedule_local(&self, work: Box<dyn FnOnce() + Send>) {
        let _ = self.local_tx.send(OwnerMsg::LocalWork(work));
        self.waker.wake();
    }
}

pub struct OwnerInit {
    pub parent: Arc<dyn CanvasParent>,
    pub surface_lease: Arc<dyn std::any::Any + Send + Sync>,
    pub services: Arc<dyn HostServices>,
    pub shell: Arc<dyn ShellHandle>,
    pub waker: Arc<dyn LoopWaker>,
    pub initial_logical: [u32; 2],
    pub initial_scale: f64,
    pub screen: Option<layer_ui::ScreenInfo>,
}

#[derive(Clone)]
pub struct OwnerSender(ChannelSender<OwnerMsg>);

impl OwnerSender {
    pub fn send(&self, msg: OwnerMsg) {
        let _ = self.0.send(msg);
    }
}

pub fn spawn_owner_thread(
    init: OwnerInit,
    shared: Arc<SharedState>,
    ui_tx: mpsc::Sender<UiMsg>,
    comp_tx: CompSender,
) -> Result<(OwnerSender, JoinHandle<()>), String> {
    let waker = init.waker.clone();
    let (tx, rx) = mpsc::channel();
    let sender = OwnerSender(ChannelSender::new(tx.clone(), waker.clone()));
    let wake: Arc<dyn WakeHost> = Arc::new(OwnerWakeHost {
        waker: waker.clone(),
        local_tx: tx,
        comp_tx: comp_tx.clone(),
    });
    let thread_sender = sender.clone();
    let thread = std::thread::Builder::new()
        .name("capy-owner".into())
        .spawn(move || {
            if let Err(err) = run_owner(
                init,
                shared,
                waker,
                rx,
                thread_sender,
                wake,
                ui_tx,
                comp_tx,
            ) {
                eprintln!("capy-owner error: {err}");
            }
        })
        .map_err(|e| e.to_string())?;
    Ok((sender, thread))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowCloseState {
    Open,
    AwaitingSessionCapture,
    AwaitingWorkspaceClose,
    AwaitingWorkspaceRecovery,
    Closed,
}

struct OwnerRuntime {
    parent: Arc<dyn CanvasParent>,
    surface_lease: Arc<dyn std::any::Any + Send + Sync>,
    services: Arc<dyn HostServices>,
    shell: Arc<dyn ShellHandle>,
    screen: Option<layer_ui::ScreenInfo>,
    wake: Arc<dyn WakeHost>,
    localization: Arc<Localizer>,
    comp_tx: CompSender,
    ui_tx: mpsc::Sender<UiMsg>,
    shared: Arc<SharedState>,
    session: UiSession<RenderWorker>,
    workspaces: Option<WorkspaceController<StoreWorker>>,
    workspace_wake_pending: Arc<AtomicBool>,
    close_state: WindowCloseState,
    window_close_queued: bool,
    snapshot: UiSnapshot,
    cursor: CanvasCursor,
    configured_geometry: bool,
    logical_size: [u32; 2],
    scale: f64,
    corner_radius: f32,
    needs_present: bool,
    pending_regions: u32,
    waiting_for_worker: bool,
    navigation_input_ns: u64,
    next_deadline_ns: u64,
    touch_points: HashMap<u64, [f32; 2]>,
    touch_seq: u64,
    pinch_anchor: Option<([f32; 2], f32)>,
    action_seq: u64,
    last_chrome_presented: u64,
    last_camera_moving: bool,
    deferred_ui_snapshot: bool,
    last_ui_notify_slot: u64,
    last_continuous_edit_ns: u64,
    active_effect_gesture: bool,
    batch_regions: u32,
    batch_force_notify: bool,
    batch_accepted_ns: u64,
    next_thumbnail_req: u64,
    pending_thumbnails: HashMap<u64, (u64, bool, u64)>,
    deferred_thumbnails: BTreeMap<(u64, bool), u64>,
    last_thumbnail_submit_ns: u64,
    measurement_generation: u64,
    last_measure_style: Option<(i32, bool)>,
    last_panel_batch: Option<layer_ui::PanelMeasurementBatch>,
    #[cfg(any(test, feature = "test-support"))]
    all_stats: Arc<std::sync::Mutex<Vec<Arc<std::sync::Mutex<layer_canvas_host::timing::Stats>>>>>,
}

impl OwnerRuntime {
    fn now_ns(&self) -> u64 {
        self.shared.now_ns()
    }

    fn physical_extent(&self) -> [u32; 2] {
        [
            ((self.logical_size[0] as f64) * self.scale).round().max(1.0) as u32,
            ((self.logical_size[1] as f64) * self.scale).round().max(1.0) as u32,
        ]
    }

    fn geometry(&self) -> Geometry {
        let scale_i = self.scale.round().max(1.0) as i32;
        Geometry {
            position: [0, 0],
            scale: scale_i,
            corner_radius: self.corner_radius * (self.scale as f32 / scale_i as f32),
        }
    }

    fn prepare_startup(&mut self) -> Result<(), String> {
        let engine = self.session.engine();
        let transform = engine.transform_preview().is_some();
        if engine
            .backend()
            .startup_needs_update(engine.document(), engine.brush(), transform)
        {
            let (document, brush) = (engine.document().clone(), engine.brush().clone());
            self.session
                .renderer_mut()
                .prepare_startup(document, brush, transform)?;
        }
        Ok(())
    }

    fn stroke_pacing(&self) -> bool {
        let engine = self.session.engine();
        engine.backend().startup.complete
            && engine.backend().clock.stroke_work_fits()
            && self.session.state().layer_tools.tool == layer_ui::LayerCanvasTool::Paint
            && (engine.has_active_stroke() || engine.has_pending_input())
            && !engine.has_pending_document_edits()
            && engine.transform_preview().is_none()
    }

    fn frame_demand(&self) -> FrameDemand {
        if self.waiting_for_worker {
            return FrameDemand::Wait;
        }
        let demand = self.session.frame_demand();
        if self.needs_present
            || self.session.holding_input()
            || (self.close_state == WindowCloseState::AwaitingSessionCapture
                && self.session.capture_waiting())
        {
            demand.sooner(FrameDemand::Work)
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
        let period = self
            .session
            .engine()
            .backend()
            .clock
            .period()
            .max(1_000_000);
        now_ns.saturating_sub(self.last_continuous_edit_ns) < period * 2
    }

    fn note_action_continuity(&mut self, action: &UiAction, now_ns: u64) {
        if is_continuous_document_edit(action) {
            self.last_continuous_edit_ns = now_ns;
        }
        if let UiAction::Effect {
            action: EffectAction::Gesture { phase, .. },
        } = action
        {
            match phase {
                ContactPhase::Down | ContactPhase::Move => {
                    self.active_effect_gesture = true;
                    self.last_continuous_edit_ns = now_ns;
                }
                ContactPhase::Up | ContactPhase::Cancel => {
                    self.active_effect_gesture = false;
                }
            }
        }
    }

    fn publish_snapshot(&mut self, change: UiChange, force_notify_ui: bool) {
        let headroom = self.session.renderer_mut().display_headroom;
        let headroom_changed = (self.snapshot.display_headroom - headroom).abs() > 1e-4;
        if change.regions == 0 && !force_notify_ui && !headroom_changed {
            return;
        }
        self.pending_regions &= !change.regions;
        let mut next = self
            .snapshot
            .publish_session(&mut self.session, change, self.action_seq);
        next.display_headroom = headroom;
        let arc = Arc::new(next.clone());
        self.snapshot = next;
        self.shared.snapshot.store(Arc::new(Some(arc.clone())));
        let now_ns = self.now_ns();
        let active_stroke = self.session.engine().has_active_stroke();
        let structural = (change.regions & STROKE_SAFE_UI_REGIONS) != 0 || headroom_changed;
        let same_slot_continuous = !structural
            && self.in_continuous_document_edit(now_ns)
            && self.last_ui_notify_slot != 0
            && self.session.engine().backend().clock.presentation(now_ns)
                == self.last_ui_notify_slot;
        let notify_now = !same_slot_continuous
            && (force_notify_ui
                || structural
                || (!active_stroke && (change.regions & CHROME_VISIBLE_REGIONS) != 0));
        if notify_now {
            self.deferred_ui_snapshot = false;
            self.last_ui_notify_slot = self.session.engine().backend().clock.presentation(now_ns);
            let _ = self.ui_tx.send(UiMsg::Snapshot(arc));
        } else if force_notify_ui || (change.regions & CHROME_VISIBLE_REGIONS) != 0 {
            self.deferred_ui_snapshot = true;
        }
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
        self.publish_snapshot(change, force);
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

    fn flush_deferred_ui_snapshot(&mut self) {
        if !self.deferred_ui_snapshot || self.session.engine().has_active_stroke() {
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
        let arc = Arc::new(self.snapshot.clone());
        let _ = self.ui_tx.send(UiMsg::Snapshot(arc));
    }

    fn sync_chrome_status(&mut self) {
        if let layer_canvas_host::glass::ChromeState::Visible(_, rev) =
            self.session.renderer_mut().chrome_status().state()
        {
            if rev > self.last_chrome_presented {
                self.last_chrome_presented = rev;
                self.shared.chrome_presented.store(rev, Ordering::Release);
                let _ = self.ui_tx.send(UiMsg::ChromePresented(rev));
            }
        }
    }

    fn poll_brush_stamps(&mut self) {
        while let Some(result) = self.session.renderer_mut().take_brush_stamp() {
            if let Ok(img) = result {
                let mut rgba = Vec::with_capacity((img.width * img.height * 4) as usize);
                for y in 0..img.height as usize {
                    let row_start = y * img.stride as usize;
                    let row_end = row_start + (img.width * 4) as usize;
                    if row_end <= img.bytes.len() {
                        rgba.extend_from_slice(&img.bytes[row_start..row_end]);
                    }
                }
                if rgba.len() == (img.width * img.height * 4) as usize {
                    let bubble_id = img.request_id as u32;
                    let _ = self.comp_tx.send(CompMsg::UploadTexture {
                        key: brush_stamp_key(bubble_id),
                        pool: brush_stamp_pool(bubble_id),
                        width: img.width,
                        height: img.height,
                        rgba,
                    });
                }
            }
        }
    }

    fn request_thumbnails(&mut self, reqs: Vec<(u64, u64, bool)>) {
        for (layer_id, revision, mask) in reqs {
            let entry = self.deferred_thumbnails.entry((layer_id, mask)).or_insert(0);
            *entry = (*entry).max(revision);
        }
        let now_ns = self.now_ns();
        self.pump_deferred_thumbnails(now_ns);
    }

    fn pump_deferred_thumbnails(&mut self, now_ns: u64) {
        let period = self
            .session
            .engine()
            .backend()
            .clock
            .period()
            .max(1_000_000);
        if !thumbnail_pump_ready(
            !self.deferred_thumbnails.is_empty(),
            self.session.engine().has_pending_document_edits(),
            self.session.engine().has_active_stroke(),
            self.in_continuous_document_edit(now_ns),
            !self.pending_thumbnails.is_empty(),
            self.last_thumbnail_submit_ns,
            now_ns,
            period,
        ) {
            return;
        }
        while let Some(((layer_id, mask), revision)) = self.deferred_thumbnails.pop_first() {
            if self
                .pending_thumbnails
                .values()
                .any(|entry| *entry == (layer_id, mask, revision))
            {
                continue;
            }
            let Some(target) = layer_render::ThumbnailTarget::from_wire_id(layer_id) else {
                continue;
            };
            let req_id = self.next_thumbnail_req;
            self.next_thumbnail_req = self.next_thumbnail_req.wrapping_add(1).max(1);
            if self
                .session
                .renderer_mut()
                .request_thumbnail(req_id, target)
                .is_ok()
            {
                self.pending_thumbnails
                    .insert(req_id, (layer_id, mask, revision));
                self.last_thumbnail_submit_ns = now_ns;
                break;
            }
        }
    }

    fn poll_layer_thumbnails(&mut self) {
        while let Some(cancelled) = self.session.renderer_mut().take_cancelled_thumbnail() {
            self.pending_thumbnails.remove(&cancelled);
        }
        while let Some(result) = self.session.renderer_mut().take_thumbnail() {
            if let Ok(img) = result {
                if let Some((layer_id, mask, revision)) =
                    self.pending_thumbnails.remove(&img.request_id)
                {
                    let row_bytes = (img.width as usize) * 4;
                    let mut rgba = Vec::with_capacity(row_bytes * img.height as usize);
                    for y in 0..img.height as usize {
                        let start = y * img.stride as usize;
                        let end = start + row_bytes;
                        if end <= img.bytes.len() {
                            rgba.extend_from_slice(&img.bytes[start..end]);
                        }
                    }
                    if rgba.len() == row_bytes * img.height as usize {
                        let _ = self.comp_tx.send(CompMsg::UploadTexture {
                            key: layer_thumb_key(layer_id, mask, revision),
                            pool: layer_thumb_pool(),
                            width: img.width,
                            height: img.height,
                            rgba,
                        });
                    }
                }
            }
        }
    }

    fn handle_dispatch_proof_async(
        &mut self,
        action: layer_ui::proof_panel::ProofAction,
        seq: u64,
        accepted_ns: u64,
    ) {
        self.action_seq = self.action_seq.max(seq);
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

    fn sync_host_measurements(&mut self) -> u32 {
        let viewport = [
            self.logical_size[0].max(1) as f32,
            self.logical_size[1].max(1) as f32,
        ];
        let scale_f = self.scale.clamp(0.5, 8.0) as f32;
        let scale_i = self.scale.round().max(1.0) as i32;
        let dark = dark_theme_from_env(Some(&self.snapshot));
        if self.last_measure_style != Some((scale_i, dark)) {
            self.last_measure_style = Some((scale_i, dark));
            self.measurement_generation = self.measurement_generation.saturating_add(1).max(1);
        }
        let mut regions = 0u32;
        let header_action = layer_ui_app::measure_header_action(&self.snapshot, viewport[0]);
        if let Ok(change) = self.session.dispatch(header_action) {
            if change.regions != 0 {
                regions |= change.regions;
                self.snapshot = self
                    .snapshot
                    .publish_session(&mut self.session, change, self.action_seq);
            }
        }
        let batch = layer_ui_app::measure_panel_batch(
            &self.snapshot,
            viewport,
            scale_f,
            dark,
            self.measurement_generation,
        );
        if self.last_panel_batch.as_ref() != Some(&batch) {
            if let Ok(change) = self.session.dispatch(layer_ui::UiAction::MeasurePanels {
                measurements: batch.clone(),
            }) {
                self.last_panel_batch = Some(batch);
                if change.regions != 0 {
                    regions |= change.regions;
                    self.snapshot = self
                        .snapshot
                        .publish_session(&mut self.session, change, self.action_seq);
                }
            }
        }
        let drawer_action = layer_ui_app::measure_column_drawers_action(&self.snapshot, viewport);
        if let Ok(change) = self.session.dispatch(drawer_action) {
            if change.regions != 0 {
                regions |= change.regions;
                self.snapshot = self
                    .snapshot
                    .publish_session(&mut self.session, change, self.action_seq);
            }
        }
        regions
    }

    fn handle_dispatch_async(
        &mut self,
        action: layer_ui::UiAction,
        seq: u64,
        accepted_ns: u64,
        rx: &mpsc::Receiver<OwnerMsg>,
        carried_msgs: &mut VecDeque<OwnerMsg>,
    ) {
        self.action_seq = self.action_seq.max(seq);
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
        match self.session.dispatch(action) {
            Ok(mut change) => {
                self.pending_regions |= change.regions;
                if change.needs_present() {
                    self.needs_present = true;
                }
                if !moving
                    && (change.regions
                        & (layer_ui::regions::LAYOUT | layer_ui::regions::CUSTOMIZATION))
                        != 0
                {
                    self.snapshot = self
                        .snapshot
                        .publish_session(&mut self.session, change, self.action_seq);
                    let measured = self.sync_host_measurements();
                    change.regions |= measured;
                    self.pending_regions |= measured;
                    if (measured & layer_ui::regions::CAMERA) != 0 {
                        self.needs_present = true;
                    }
                }
                self.observe_workspace_regions(change.regions);
                self.batch_regions |= change.regions;
                self.batch_force_notify = true;
                self.batch_accepted_ns = self.batch_accepted_ns.max(accepted_ns);
                if self.session.state().document_file.close_ready || self.window_close_queued {
                    self.flush_batch_snapshot();
                    self.service_document_close(rx, carried_msgs);
                    self.drain_queued_window_close();
                }
            }
            Err(error) => {
                self.surface_host_error(error);
            }
        }
    }

    fn observe_workspace_regions(&mut self, regions: u32) {
        if (regions & layer_workspace::OBSERVED_REGIONS) != 0 {
            if let Some(controller) = self.workspaces.as_mut() {
                controller.observe_regions(&mut self.session, regions, wall_now_ms());
            }
        }
    }

    fn apply_workspace_change(&mut self, mut change: UiChange) -> bool {
        if change.regions == 0 && !change.needs_present() {
            return false;
        }
        self.action_seq += 1;
        self.pending_regions |= change.regions;
        if change.needs_present() {
            self.needs_present = true;
        }
        if (change.regions & (layer_ui::regions::LAYOUT | layer_ui::regions::CUSTOMIZATION)) != 0 {
            self.last_panel_batch = None;
            self.snapshot = self
                .snapshot
                .publish_session(&mut self.session, change, self.action_seq);
            let measured = self.sync_host_measurements();
            change.regions |= measured;
            self.pending_regions |= measured;
            if (measured & layer_ui::regions::CAMERA) != 0 {
                self.needs_present = true;
            }
        }
        self.publish_snapshot(change, true);
        change.needs_present() || (change.regions & layer_ui::regions::LAYOUT) != 0
    }

    fn tick_workspaces(&mut self) -> bool {
        self.workspace_wake_pending.store(false, Ordering::Release);
        let Some(controller) = self.workspaces.as_mut() else {
            return false;
        };
        let change = controller.tick(&mut self.session, wall_now_ms());
        let changed = self.apply_workspace_change(change);
        self.advance_window_close();
        changed
    }

    fn surface_host_error(&mut self, error: String) {
        self.session.set_host_error(Some(error));
        self.action_seq += 1;
        let change = UiChange {
            revision: self.session.state().revision,
            regions: layer_ui::regions::HOST
                | layer_ui::regions::DOCUMENT
                | layer_ui::regions::COMMANDS,
            ..Default::default()
        };
        self.publish_snapshot(change, true);
    }

    fn has_pending_document_request(&self) -> bool {
        self.session
            .state()
            .requests
            .iter()
            .any(|req| matches!(req.kind, layer_ui::HostRequestKind::Document { .. }))
    }

    fn request_window_close(&mut self) {
        if self.close_state != WindowCloseState::Open {
            return;
        }
        if self.has_pending_document_request() {
            self.window_close_queued = true;
            return;
        }
        match self.session.request_session_close() {
            Ok(change) => {
                self.action_seq += 1;
                self.publish_snapshot(change, true);
                self.close_state = WindowCloseState::AwaitingSessionCapture;
                self.advance_window_close();
            }
            Err(error) => {
                self.surface_host_error(error);
            }
        }
    }

    fn drain_queued_window_close(&mut self) {
        if self.window_close_queued
            && self.close_state == WindowCloseState::Open
            && !self.has_pending_document_request()
        {
            self.window_close_queued = false;
            self.request_window_close();
        }
    }

    fn service_document_close(
        &mut self,
        rx: &mpsc::Receiver<OwnerMsg>,
        carried_msgs: &mut VecDeque<OwnerMsg>,
    ) {
        if self.close_state != WindowCloseState::Open
            || !self.session.state().document_file.close_ready
        {
            return;
        }
        match layer_ui::startup_drawing(self.screen, &self.localization) {
            Ok(doc) => {
                if let Err(error) = self.adopt_project(doc, None, true, rx, carried_msgs) {
                    self.session.reset_document_close();
                    self.surface_host_error(error);
                }
            }
            Err(error) => {
                self.session.reset_document_close();
                self.surface_host_error(error);
            }
        }
    }

    fn write_existing_project_save(
        &mut self,
        save_id: u32,
        location: &DocumentLocation,
        path: &Path,
    ) -> Result<layer_ui::DestinationFingerprint, String> {
        let expectation = self
            .session
            .save_destination_expectation()
            .filter(|expected| expected.location == *location);
        let mut project = self
            .session
            .capture_project_save(save_id, location.clone())?;
        let context = self.session.engine().backend().capture_context()?;
        let preview_gpu = self.session.engine().backend().snapshot_gpu().ok();
        let destination_changed =
            layer_ui::DocumentDeliveryMessage::DestinationChanged.message(&self.localization);
        context.install(&mut project)?;
        let cancelled = AtomicBool::new(false);
        let preview = preview_gpu.and_then(|gpu| gpu.package_preview(&project, &cancelled));
        let package = layer_core::package::codec::PreparedPackage::prepare(
            &project,
            preview,
            &cancelled,
        )?;
        let mut fingerprint = None;
        layer_core::atomic_write_checked(
            path,
            |file| {
                let mut writer = layer_ui::FingerprintWriter::new(file);
                package.write(&mut writer, &cancelled)?;
                fingerprint = Some(writer.finish());
                Ok(())
            },
            || {
                if let Some(expected) = &expectation {
                    let observed = layer_ui::DestinationFingerprint::observe_path(
                        path,
                        expected.fingerprint.as_ref(),
                    );
                    if !expected.matches(observed.as_ref()) {
                        return Err(destination_changed.clone());
                    }
                }
                Ok(())
            },
        )?;
        fingerprint.ok_or_else(|| "Missing saved package fingerprint".to_owned())
    }

    fn service_pending_closing_save(&mut self) {
        let pending_save = self.session.state().requests.iter().find_map(|req| match &req.kind {
            layer_ui::HostRequestKind::Document {
                request: layer_ui::DocumentRequest::Save { location, .. },
            } => Some((req.id, location.clone())),
            _ => None,
        });
        let Some((save_id, location)) = pending_save else {
            return;
        };
        let Some(loc) = location else {
            if let Ok(change) = self.session.complete_document_request(save_id, Ok(false)) {
                self.action_seq += 1;
                self.publish_snapshot(change, true);
            }
            return;
        };
        let Some(raw_path) = loc.uri.strip_prefix("file://") else {
            if let Ok(change) = self.session.complete_document_request(save_id, Ok(false)) {
                self.action_seq += 1;
                self.publish_snapshot(change, true);
            }
            return;
        };
        let path = PathBuf::from(raw_path);
        match self.write_existing_project_save(save_id, &loc, &path) {
            Ok(fingerprint) => {
                if let Ok(change) = self.session.complete_document_request(save_id, Ok(true)) {
                    let _ = self.session.record_destination_fingerprint(&loc, fingerprint);
                    self.action_seq += 1;
                    self.publish_snapshot(change, true);
                }
            }
            Err(error) => {
                if let Ok(change) = self.session.complete_document_request(save_id, Err(error)) {
                    self.action_seq += 1;
                    self.publish_snapshot(change, true);
                }
            }
        }
    }

    fn respond_document_close(
        &mut self,
        id: u32,
        decision: layer_ui::CloseDecision,
        rx: &mpsc::Receiver<OwnerMsg>,
        carried_msgs: &mut VecDeque<OwnerMsg>,
    ) -> Result<(), String> {
        let change = self.session.respond_document_close(id, decision)?;
        self.action_seq += 1;
        self.publish_snapshot(change, true);
        if matches!(decision, layer_ui::CloseDecision::Save) {
            self.service_pending_closing_save();
        }
        self.service_document_close(rx, carried_msgs);
        self.drain_queued_window_close();
        Ok(())
    }

    fn open_workspace_close_recovery(&mut self) {
        if self.close_state == WindowCloseState::AwaitingWorkspaceRecovery {
            return;
        }
        self.close_state = WindowCloseState::AwaitingWorkspaceRecovery;
        let _ = self.ui_tx.send(UiMsg::Custom(CapyUiEvent::WorkspaceCloseRecovery(true)));
    }

    fn respond_workspace_close_recovery(&mut self, discard: bool) {
        if self.close_state != WindowCloseState::AwaitingWorkspaceRecovery {
            return;
        }
        let _ = self.ui_tx.send(UiMsg::Custom(CapyUiEvent::WorkspaceCloseRecovery(false)));
        let now = wall_now_ms();
        if discard {
            self.close_state = WindowCloseState::AwaitingWorkspaceClose;
            if self.workspaces.is_some() {
                let (input_change, tick_change) = {
                    let controller = self.workspaces.as_mut().unwrap();
                    let input_change = controller
                        .input(&mut self.session, WorkspaceInput::DiscardClose, now)
                        .ok();
                    let tick_change = controller.tick(&mut self.session, now);
                    (input_change, tick_change)
                };
                if let Some(change) = input_change {
                    self.apply_workspace_change(change);
                }
                self.apply_workspace_change(tick_change);
            }
            self.advance_window_close();
        } else {
            self.session.reset_document_close();
            self.close_state = WindowCloseState::Open;
            if self.workspaces.is_some() {
                let (input_change, tick_change) = {
                    let controller = self.workspaces.as_mut().unwrap();
                    let input_change = controller
                        .input(&mut self.session, WorkspaceInput::Resume, now)
                        .ok();
                    let tick_change = controller.tick(&mut self.session, now);
                    (input_change, tick_change)
                };
                if let Some(change) = input_change {
                    self.apply_workspace_change(change);
                }
                self.apply_workspace_change(tick_change);
            }
            let reset = UiChange {
                revision: self.session.state().revision,
                regions: layer_ui::regions::DOCUMENT | layer_ui::regions::COMMANDS,
                ..Default::default()
            };
            self.action_seq += 1;
            self.publish_snapshot(reset, true);
        }
    }

    fn advance_window_close(&mut self) {
        match self.close_state {
            WindowCloseState::Open
            | WindowCloseState::AwaitingWorkspaceRecovery
            | WindowCloseState::Closed => {}
            WindowCloseState::AwaitingSessionCapture => {
                if self.session.capture_waiting() {
                    return;
                }
                if self.workspaces.is_some() {
                    let now = wall_now_ms();
                    let (input_change, tick_change) = {
                        let controller = self.workspaces.as_mut().unwrap();
                        if !controller.view.closed && !controller.view.closing {
                            let input_change = controller
                                .input(&mut self.session, WorkspaceInput::Close, now)
                                .ok();
                            let tick_change = controller.tick(&mut self.session, now);
                            (input_change, Some(tick_change))
                        } else {
                            (None, None)
                        }
                    };
                    if let Some(change) = input_change {
                        self.apply_workspace_change(change);
                    }
                    if let Some(change) = tick_change {
                        self.apply_workspace_change(change);
                    }
                    self.close_state = WindowCloseState::AwaitingWorkspaceClose;
                    self.advance_window_close();
                } else {
                    self.finish_window_close();
                }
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
        let layout = preset.layout(Platform::Gtk);
        let capture = layer_ui::WorkspaceCapture::from_template(&layout)?;
        let prepared = layer_ui::PreparedWorkspace::new(capture).map_err(|e| format!("{e:?}"))?;
        let mut change = self.session.adopt_workspace(prepared)?;
        change.regions |= self.session.finish_workspace_startup().regions;
        change.presentation_wake = true;
        Ok(self.apply_workspace_change(change))
    }

    fn update_cursor(&mut self) {
        self.session.update_canvas_cursor(&mut self.cursor);
        self.session.append_layer_overlay(&mut self.cursor.segments);
        let picker = self.session.color_picker_overlay();
        let renderer = self.session.renderer_mut();
        if renderer.cursor != self.cursor.segments || renderer.picker != picker {
            renderer.picker = picker;
            std::mem::swap(&mut renderer.cursor, &mut self.cursor.segments);
            self.needs_present = true;
        }
    }

    fn render_frame(&mut self, now_ns: u64, paced: bool) -> Result<(), String> {
        if !self.configured_geometry {
            return Ok(());
        }
        let extent = self.physical_extent();
        self.session.engine().backend().resize_transition(extent);
        self.prepare_startup()?;
        let geom = self.geometry();
        let dark = dark_theme_from_env(Some(&self.snapshot));
        let surround = if dark {
            [0.11, 0.11, 0.12, 1.0]
        } else {
            [0.88, 0.88, 0.90, 1.0]
        };
        let backdrops = to_backdrop_regions(&self.shared.still_backdrops.load());
        let overviews_spec = self.shared.overviews.load_full();
        let overviews: Vec<layer_render_wgpu::OverviewPlacement> = if overviews_spec.is_empty() {
            Vec::new()
        } else {
            let state = self.session.state();
            let doc_size = state
                .tabs
                .iter()
                .find(|t| t.active)
                .or_else(|| state.tabs.first())
                .map(|t| [t.width, t.height]);
            let sc = self.scale.max(0.5) as f32;
            doc_size.map_or_else(Vec::new, |extent| {
                overviews_spec
                    .iter()
                    .filter(|s| s.opacity > 0.0)
                    .filter_map(|spec| {
                        let g = layer_ui::NavigatorGeometry::new(
                            &state.camera,
                            extent,
                            [spec.overview_rect.width, spec.overview_rect.height],
                        )?;
                        let img = [
                            (spec.overview_rect.x + g.image.x) * sc,
                            (spec.overview_rect.y + g.image.y) * sc,
                            g.image.width * sc,
                            g.image.height * sc,
                        ];
                        let clip = [
                            spec.clip_rect.x * sc,
                            spec.clip_rect.y * sc,
                            spec.clip_rect.width * sc,
                            spec.clip_rect.height * sc,
                        ];
                        Some(layer_render_wgpu::OverviewPlacement {
                            bounds: img,
                            clip: Some(clip),
                            work_area: g.work_area.map(|[x, y]| {
                                [
                                    (spec.overview_rect.x + x) * sc,
                                    (spec.overview_rect.y + y) * sc,
                                ]
                            }),
                            outline_linear: spec.outline_linear,
                            opacity: spec.opacity,
                            scale: sc,
                        })
                    })
                    .collect()
            })
        };
        let backdrop_full_cache = self.shared.backdrop_full_cache.load(Ordering::Acquire);
        let chrome_hold = self.shared.chrome_hold.load(Ordering::Acquire);
        let backdrop_hold = self.session.hold_canvas_backdrop();
        let blur = self.session.state().palette.glass.blur;
        let backdrop_style = layer_render_wgpu::BackdropBlurStyle {
            levels: blur.levels,
            offset: blur.offset,
        };
        let renderer = self.session.renderer_mut();
        renderer.surround = surround;
        renderer.backdrop_hold = backdrop_hold;
        renderer.backdrop_style = backdrop_style;
        let mut chrome_dirty = false;
        if renderer.backdrops.as_slice() != backdrops.as_slice() {
            renderer.backdrops = backdrops;
            chrome_dirty = true;
        }
        if renderer.overviews != overviews {
            renderer.overviews = overviews;
            chrome_dirty = true;
        }
        if renderer.backdrop_full_cache != backdrop_full_cache {
            renderer.backdrop_full_cache = backdrop_full_cache;
            chrome_dirty = true;
        }
        if renderer.chrome_hold != chrome_hold {
            renderer.chrome_hold = chrome_hold;
            chrome_dirty = true;
        }
        if chrome_dirty {
            renderer.chrome = renderer.chrome.wrapping_add(1).max(1);
        }
        if matches!(
            renderer.chrome_status().state(),
            layer_canvas_host::glass::ChromeState::Ready(_)
        ) {
            renderer.chrome = renderer.chrome.max(1);
            renderer.chrome_hold = chrome_hold;
            let _ = renderer.start_chrome(renderer.chrome);
        }
        self.waiting_for_worker = !renderer.ready()?;
        if self.waiting_for_worker {
            renderer.present_chrome().map_err(|e| e.to_string())?;
            return Ok(());
        }
        renderer.present_frames = true;
        if renderer.geometry != Some(geom) {
            renderer.geometry = Some(geom);
        }
        let resized = self.session.set_viewport(
            [self.logical_size[0].max(1) as f32, self.logical_size[1].max(1) as f32],
            extent,
        )?;
        let clock = &self.session.engine().backend().clock;
        let presentation_ns = clock.presentation(now_ns);
        let period = clock.period();
        let lead = clock.stroke_lead(period);
        let target = (paced
            && self.stroke_pacing()
            && presentation_ns.saturating_sub(now_ns).abs_diff(lead) <= period / 8)
            .then_some(StrokeTarget {
                presentation_ns,
                period_ns: period,
                lead_ns: lead,
            });
        self.session.renderer_mut().stroke_target = target;
        let mut changed = self.session.frame(now_ns, presentation_ns)?;
        self.session
            .renderer_mut()
            .present_chrome()
            .map_err(|e| e.to_string())?;
        let readiness = layer_ui::LaunchReadiness {
            canvas: self.session.engine().backend().startup.canvas_ready,
            brush: self.session.paint_ready(),
            chrome: true,
            failed: self.session.rendering_suspended()
                || self.session.state().host_error.is_some(),
        };
        let launch = self.session.launch_state(readiness);
        self.needs_present |= self
            .session
            .renderer_mut()
            .invalidate_launch_frame(launch.frame)?;
        for frame in self.session.renderer_mut().take_launch_presented() {
            if self.session.launch_presented(frame, readiness) {
                self.pending_regions |= layer_ui::regions::HOST;
                self.needs_present = true;
            }
        }
        let owner = self.session.engine().document().scene().owner();
        self.session
            .renderer_mut()
            .request_launch_frame(launch.frame, owner)?;
        changed.regions |= resized.regions | std::mem::take(&mut self.pending_regions);
        self.needs_present = false;
        self.observe_workspace_regions(changed.regions);
        self.sync_chrome_status();
        self.poll_brush_stamps();
        self.poll_layer_thumbnails();
        let now_ns = self.now_ns();
        self.pump_deferred_thumbnails(now_ns);
        self.publish_snapshot(changed, false);
        self.flush_deferred_ui_snapshot();
        Ok(())
    }

    fn open_photo_path(
        &mut self,
        path: &Path,
        rx: &mpsc::Receiver<OwnerMsg>,
        carried_msgs: &mut VecDeque<OwnerMsg>,
    ) -> Result<[u32; 2], String> {
        let policy = self.session.state().settings.photo_open;
        let (project, location) =
            self.services.import_photo(path, policy, &self.localization)?;
        self.adopt_project(project, location, false, rx, carried_msgs)
    }

    fn adopt_project(
        &mut self,
        project: layer_core::Document,
        location: Option<DocumentLocation>,
        startup_drawing: bool,
        rx: &mpsc::Receiver<OwnerMsg>,
        carried_msgs: &mut VecDeque<OwnerMsg>,
    ) -> Result<[u32; 2], String> {
        let canvas_size = project.composition().size;
        let color = project.composition().color;

        let retirement = self.session.renderer_mut().stop();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !retirement.is_complete() {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    OwnerMsg::LocalWork(work) => work(),
                    other => carried_msgs.push_back(other),
                }
            }
            if std::time::Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }

        let renderer = RenderWorker::new_with_host(
            self.services.canvas_platform(),
            self.parent.clone(),
            Some(Box::new(self.surface_lease.clone())),
            self.wake.clone(),
            color,
            self.localization.clone(),
            None,
        )?;
        renderer.clock.set_dedicated_owner(true);
        let _ = self
            .comp_tx
            .send(CompMsg::SetBackdropSource(Arc::new(
                PublishedBackdropSource(renderer.backdrop_handle()),
            )));
        #[cfg(any(test, feature = "test-support"))]
        self.all_stats.lock().unwrap().push(renderer.stats.clone());

        let mut session = UiSession::from_project_localized(
            renderer,
            project,
            location,
            self.physical_extent(),
            Platform::Gtk,
            self.localization.clone(),
        )?;
        if startup_drawing {
            session.mark_startup_drawing();
        }
        session.renderer_mut().finish_startup_catalog()?;
        let _ = session.inherit_window_state(&self.session)?;
        session.renderer_mut().geometry = Some(self.geometry());
        session.renderer_mut().present_frames = true;
        self.session = session;
        let _ = self.session.set_viewport(
            [self.logical_size[0].max(1) as f32, self.logical_size[1].max(1) as f32],
            self.physical_extent(),
        );
        self.pending_thumbnails.clear();
        self.deferred_thumbnails.clear();
        self.last_thumbnail_submit_ns = 0;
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
        self.prepare_startup()?;
        self.action_seq += 1;
        let full_change = UiChange {
            revision: self.session.state().revision,
            regions: layer_ui::regions::ALL,
            ..Default::default()
        };
        let mut snap = UiSnapshot::from_state(self.session.state(), full_change, 0).publish_session(
            &mut self.session,
            full_change,
            self.action_seq,
        );
        snap.display_headroom = self.session.renderer_mut().display_headroom;
        self.snapshot = snap;
        let _ = self.sync_host_measurements();
        let arc = Arc::new(self.snapshot.clone());
        self.shared.snapshot.store(Arc::new(Some(arc.clone())));
        let _ = self.ui_tx.send(UiMsg::Snapshot(arc));
        Ok(canvas_size)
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
        let work_area_logical = logical_work_area(state.camera.work_area, self.scale);
        let layout = &state.workspace.layout;
        let placement_json = serde_json::json!([
            &layout.bands,
            &layout.floating,
            &layout.collapsed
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
        let frame_period_ns = clock.period().max(1_000_000);
        OwnerQuery {
            startup_complete: engine.backend().startup.complete,
            paint_ready: engine.backend().paint_ready(
                engine.document(),
                engine.configured_brush(),
                engine.transform_preview().is_some(),
            ),
            frames_rendered: engine.metrics().frames,
            frames_idle: engine.backend().frames_idle(),
            pending_document_edits: engine.has_pending_document_edits(),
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
            overviews_count: engine.backend().overviews.len(),
            next_presentation_ns,
            frame_period_ns,
            #[cfg(any(test, feature = "test-support"))]
            stats: engine.backend().stats.clone(),
        }
    }

    fn handle_touch(
        &mut self,
        id: u64,
        phase: ContactPhase,
        position_physical: [f32; 2],
        time_ns: u64,
    ) {
        if phase == ContactPhase::Down {
            let _ = self.session.set_touch_policy(TouchPolicy {
                tap_ms: 500,
                slop: 8.0 * self.scale as f32,
            });
        }
        let reply = match self.session.input(UiInput::Pointer {
            id,
            phase,
            kind: PointerKind::Touch,
            button: PointerButton::Primary,
            position: position_physical,
            time_ns,
        }) {
            Ok(reply) => reply,
            Err(_) => return,
        };
        self.pending_regions |= reply.change.regions;
        if (reply.change.regions & layer_ui::regions::CAMERA) != 0 {
            self.navigation_input_ns = time_ns;
            self.needs_present = true;
        }
        if reply.cancel_paint {
            if let Some(pos) = self.touch_points.remove(&id) {
                self.touch_seq += 1;
                self.session.pen(PenEvent {
                    device_id: 1,
                    sequence: self.touch_seq,
                    timestamp_ns: time_ns,
                    view_revision: 0,
                    surface_position: Point { x: pos[0], y: pos[1] },
                    pressure: 0.0,
                    tilt_radians: [0.0; 2],
                    twist_radians: 0.0,
                    distance: 0.0,
                    phase: PenPhase::Cancel,
                    tool: ToolKind::Finger,
                    flags: SampleFlags::PRIMARY,
                });
                self.needs_present = true;
            }
        }
        if reply.paint {
            let pen_phase = match phase {
                ContactPhase::Down => PenPhase::Down,
                ContactPhase::Move => PenPhase::Move,
                ContactPhase::Up => PenPhase::Up,
                ContactPhase::Cancel => PenPhase::Cancel,
            };
            if matches!(phase, ContactPhase::Up | ContactPhase::Cancel) {
                self.touch_points.remove(&id);
            } else {
                self.touch_points.insert(id, position_physical);
            }
            self.touch_seq += 1;
            self.session.pen(PenEvent {
                device_id: 1,
                sequence: self.touch_seq,
                timestamp_ns: time_ns,
                view_revision: 0,
                surface_position: Point {
                    x: position_physical[0],
                    y: position_physical[1],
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
                tool: ToolKind::Finger,
                flags: SampleFlags::PRIMARY,
            });
            self.needs_present = true;
        } else {
            self.touch_points.remove(&id);
        }
    }
}

fn run_owner(
    init: OwnerInit,
    shared: Arc<SharedState>,
    waker: Arc<dyn LoopWaker>,
    rx: mpsc::Receiver<OwnerMsg>,
    owner_tx: OwnerSender,
    wake: Arc<dyn WakeHost>,
    ui_tx: mpsc::Sender<UiMsg>,
    comp_tx: CompSender,
) -> Result<(), String> {
    let localization = Localizer::shared(UiLanguage::English);
    let startup_doc = layer_ui::startup_drawing(init.screen, &localization)?;
    let color = startup_doc.composition().color;
    let renderer = RenderWorker::new_with_host(
        init.services.canvas_platform(),
        init.parent.clone(),
        Some(Box::new(init.surface_lease.clone())),
        wake.clone(),
        color,
        localization.clone(),
        None,
    )?;
    renderer.clock.set_dedicated_owner(true);
    let _ = comp_tx.send(CompMsg::SetBackdropSource(Arc::new(
        PublishedBackdropSource(renderer.backdrop_handle()),
    )));
    #[cfg(any(test, feature = "test-support"))]
    let all_stats = Arc::new(std::sync::Mutex::new(vec![renderer.stats.clone()]));

    let physical = [
        ((init.initial_logical[0] as f64) * init.initial_scale)
            .round()
            .max(1.0) as u32,
        ((init.initial_logical[1] as f64) * init.initial_scale)
            .round()
            .max(1.0) as u32,
    ];
    let mut session = UiSession::from_project_localized(
        renderer,
        startup_doc,
        None,
        physical,
        Platform::Gtk,
        localization.clone(),
    )?;
    session.mark_startup_drawing();
    session.renderer_mut().finish_startup_catalog()?;
    let workspace_wake_pending = Arc::new(AtomicBool::new(false));
    let workspaces = init
        .services
        .workspaces_dir()
        .and_then(|directory| StoreWorker::shared(&directory).ok())
        .map(|store| {
            let pending = workspace_wake_pending.clone();
            let wake_tx = owner_tx.clone();
            let ws_wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
                if !pending.swap(true, Ordering::AcqRel) {
                    wake_tx.send(OwnerMsg::WorkspaceTick);
                }
            });
            WorkspaceController::new_owned_localized(
                store,
                Platform::Gtk,
                WorkspaceOwner::fresh(),
                wall_now_ms(),
                localization.clone(),
                ws_wake,
            )
        });
    if workspaces.is_none() {
        let _ = session.finish_workspace_startup();
    }
    let initial_corner_radius = shared.layout.load().outer_corner_radius();
    let initial_scale_i = init.initial_scale.round().max(1.0) as i32;
    session.renderer_mut().geometry = Some(Geometry {
        position: [0, 0],
        scale: initial_scale_i,
        corner_radius: initial_corner_radius * (init.initial_scale as f32 / initial_scale_i as f32),
    });
    session.renderer_mut().present_frames = true;

    let initial_change = UiChange {
        revision: session.state().revision,
        regions: layer_ui::regions::ALL,
        ..Default::default()
    };
    let initial_snapshot = UiSnapshot::from_state(session.state(), initial_change, 0)
        .publish_session(&mut session, initial_change, 0);

    let mut rt = OwnerRuntime {
        parent: init.parent,
        surface_lease: init.surface_lease,
        services: init.services,
        shell: init.shell,
        screen: init.screen,
        wake,
        localization,
        comp_tx,
        ui_tx,
        shared,
        session,
        workspaces,
        workspace_wake_pending,
        close_state: WindowCloseState::Open,
        window_close_queued: false,
        snapshot: initial_snapshot,
        cursor: CanvasCursor::default(),
        configured_geometry: false,
        logical_size: init.initial_logical,
        scale: init.initial_scale,
        corner_radius: initial_corner_radius,
        needs_present: true,
        pending_regions: 0,
        waiting_for_worker: false,
        navigation_input_ns: 0,
        next_deadline_ns: 0,
        touch_points: HashMap::new(),
        touch_seq: 0,
        pinch_anchor: None,
        action_seq: 0,
        last_chrome_presented: 0,
        last_camera_moving: false,
        deferred_ui_snapshot: false,
        last_ui_notify_slot: 0,
        last_continuous_edit_ns: 0,
        active_effect_gesture: false,
        batch_regions: 0,
        batch_force_notify: false,
        batch_accepted_ns: 0,
        next_thumbnail_req: 1,
        pending_thumbnails: HashMap::new(),
        deferred_thumbnails: BTreeMap::new(),
        last_thumbnail_submit_ns: 0,
        measurement_generation: 0,
        last_measure_style: None,
        last_panel_batch: None,
        #[cfg(any(test, feature = "test-support"))]
        all_stats,
    };
    let _ = rt.tick_workspaces();
    let snap_arc = Arc::new(rt.snapshot.clone());
    rt.shared.snapshot.store(Arc::new(Some(snap_arc.clone())));
    let _ = rt.ui_tx.send(UiMsg::Snapshot(snap_arc));
    rt.prepare_startup()?;

    let mut timer_armed = false;
    let mut timer_is_frame_pace = false;
    let mut last_stroke_lead: Option<u64> = None;
    let mut last_workspace_tick = Instant::now();
    let mut carried_msgs: std::collections::VecDeque<OwnerMsg> = std::collections::VecDeque::new();

    loop {
        let mut pen_batch = Vec::new();
        let mut touch_batch = Vec::new();
        let mut other_batch = Vec::new();
        let mut shutdown = false;

        let mut enqueue = |msg: OwnerMsg| match msg {
            OwnerMsg::Pen { .. } => pen_batch.push(msg),
            OwnerMsg::Touch { .. } => touch_batch.push(msg),
            OwnerMsg::Shutdown => {
                shutdown = true;
            }
            other => other_batch.push(other),
        };
        while let Some(msg) = carried_msgs.pop_front() {
            enqueue(msg);
        }
        while let Ok(msg) = rx.try_recv() {
            enqueue(msg);
        }
        if shutdown {
            break;
        }

        let mut immediate_expedite = false;
        let was_active_stroke = rt.session.engine().has_active_stroke();
        let mut pen_down_arrived = false;

        for msg in pen_batch {
            if let OwnerMsg::Pen {
                mut event,
                info,
                buttons: _,
            } = msg
            {
                rt.session.register_pen_device(&info);
                event.view_revision = rt.session.state().camera.revision;
                let Some(event) = rt.session.filter_pen(event) else {
                    continue;
                };
                rt.session.cursor_input(Some(event));
                if event.phase != PenPhase::Hover {
                    if event.phase == PenPhase::Down {
                        pen_down_arrived = true;
                    }
                    if matches!(event.phase, PenPhase::Up | PenPhase::Cancel) {
                        immediate_expedite = true;
                    }
                    rt.session.pen(event);
                    rt.needs_present = true;
                }
                rt.update_cursor();
            }
        }

        for msg in touch_batch {
            if let OwnerMsg::Touch {
                id,
                phase,
                position_physical,
                time_ns,
            } = msg
            {
                rt.handle_touch(id, phase, position_physical, time_ns);
            }
        }

        let other_batch = coalesce_owner_batch(other_batch);

        for msg in other_batch {
            match msg {
                OwnerMsg::PointerHover(event) => {
                    rt.session.cursor_input(event);
                    rt.update_cursor();
                }
                OwnerMsg::Pointer {
                    id,
                    phase,
                    button,
                    position_physical,
                    time_ns,
                } => {
                    if let Ok(reply) = rt.session.input(UiInput::Pointer {
                        id,
                        phase,
                        kind: PointerKind::Mouse,
                        button,
                        position: position_physical,
                        time_ns,
                    }) {
                        rt.pending_regions |= reply.change.regions;
                        if (reply.change.regions & layer_ui::regions::CAMERA) != 0 {
                            rt.navigation_input_ns = time_ns;
                            rt.needs_present = true;
                        }
                        if reply.paint {
                            let pen_phase = match phase {
                                ContactPhase::Down => PenPhase::Down,
                                ContactPhase::Move => PenPhase::Move,
                                ContactPhase::Up => PenPhase::Up,
                                ContactPhase::Cancel => PenPhase::Cancel,
                            };
                            rt.touch_seq += 1;
                            rt.session.pen(PenEvent {
                                device_id: 1,
                                sequence: rt.touch_seq,
                                timestamp_ns: time_ns,
                                view_revision: 0,
                                surface_position: Point {
                                    x: position_physical[0],
                                    y: position_physical[1],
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
                                tool: ToolKind::Mouse,
                                flags: SampleFlags::PRIMARY,
                            });
                            rt.needs_present = true;
                        }
                    }
                }
                OwnerMsg::Pinch {
                    phase,
                    origin_physical,
                    delta_physical,
                    scale,
                    rotation,
                } => match phase {
                    GesturePhase::Begin => {
                        rt.pinch_anchor = Some((origin_physical, 1.0));
                        rt.session.begin_view_gesture();
                    }
                    GesturePhase::Update => {
                        if let Some((from, prev_scale)) = rt.pinch_anchor {
                            let to = [
                                from[0] + delta_physical[0],
                                from[1] + delta_physical[1],
                            ];
                            if scale.is_finite() && scale > 0.0 && prev_scale > 0.0 {
                                if let Ok(change) = rt.session.multi_touch_gesture(
                                    from,
                                    to,
                                    scale / prev_scale,
                                    rotation,
                                ) {
                                    rt.pending_regions |= change.regions;
                                    rt.navigation_input_ns = rt.now_ns();
                                    rt.needs_present = true;
                                }
                                rt.pinch_anchor = Some((to, scale));
                            }
                        }
                    }
                    GesturePhase::End => {
                        rt.pinch_anchor = None;
                    }
                },
                OwnerMsg::CanvasGeometry {
                    logical_size,
                    scale,
                } => {
                    let corner_radius = rt.shared.layout.load().outer_corner_radius();
                    let size_or_scale_changed = !rt.configured_geometry
                        || rt.logical_size != logical_size
                        || (rt.scale - scale).abs() > 1e-4;
                    let radius_changed = (rt.corner_radius - corner_radius).abs() > 1e-3;
                    if size_or_scale_changed || radius_changed {
                        let first_configure = !rt.configured_geometry;
                        rt.configured_geometry = true;
                        rt.logical_size = logical_size;
                        rt.scale = scale;
                        rt.corner_radius = corner_radius;
                        if size_or_scale_changed {
                            let extent = rt.physical_extent();
                            if let Ok(resized) = rt.session.set_viewport(
                                [logical_size[0].max(1) as f32, logical_size[1].max(1) as f32],
                                extent,
                            ) {
                                rt.pending_regions |= resized.regions;
                            }
                            let measured = rt.sync_host_measurements();
                            if measured != 0 {
                                rt.pending_regions |= measured;
                            }
                            if first_configure || measured != 0 {
                                let change = UiChange {
                                    revision: rt.session.state().revision,
                                    regions: measured
                                        | if first_configure {
                                            layer_ui::regions::LAYOUT | layer_ui::regions::CAMERA
                                        } else {
                                            0
                                        },
                                    ..Default::default()
                                };
                                rt.publish_snapshot(change, true);
                            }
                        }
                        rt.needs_present = true;
                        immediate_expedite = true;
                    }
                }
                OwnerMsg::ChromeChanged => {
                    rt.needs_present = true;
                    immediate_expedite = true;
                }
                OwnerMsg::Dispatch(action, reply) => {
                    rt.flush_batch_snapshot();
                    let now_ns = rt.now_ns();
                    rt.note_action_continuity(&action, now_ns);
                    let res = match rt.session.dispatch(action) {
                        Ok(mut change) => {
                            rt.action_seq += 1;
                            rt.pending_regions |= change.regions;
                            if change.needs_present() {
                                rt.needs_present = true;
                            }
                            if (change.regions
                                & (layer_ui::regions::LAYOUT | layer_ui::regions::CUSTOMIZATION))
                                != 0
                            {
                                rt.snapshot = rt
                                    .snapshot
                                    .publish_session(&mut rt.session, change, rt.action_seq);
                                let measured = rt.sync_host_measurements();
                                change.regions |= measured;
                                rt.pending_regions |= measured;
                                if (measured & layer_ui::regions::CAMERA) != 0 {
                                    rt.needs_present = true;
                                }
                            }
                            rt.observe_workspace_regions(change.regions);
                            rt.publish_snapshot(change, true);
                            rt.service_document_close(&rx, &mut carried_msgs);
                            rt.drain_queued_window_close();
                            Ok(())
                        }
                        Err(err) => {
                            rt.surface_host_error(err.clone());
                            Err(err)
                        }
                    };
                    let _ = reply.send(res);
                }
                OwnerMsg::DispatchAsync {
                    action,
                    seq,
                    accepted_ns,
                } => {
                    rt.handle_dispatch_async(action, seq, accepted_ns, &rx, &mut carried_msgs);
                }
                OwnerMsg::DispatchProofAsync {
                    action,
                    seq,
                    accepted_ns,
                } => {
                    rt.handle_dispatch_proof_async(action, seq, accepted_ns);
                }
                OwnerMsg::RequestThumbnails(reqs) => {
                    rt.request_thumbnails(reqs);
                }
                OwnerMsg::WorkspaceTick => {
                    if rt.tick_workspaces() {
                        immediate_expedite = true;
                    }
                    last_workspace_tick = Instant::now();
                }
                OwnerMsg::SwitchWorkspace(id, reply) => {
                    match rt.switch_workspace(id) {
                        Ok(expedite) => {
                            immediate_expedite |= expedite;
                            let _ = reply.send(Ok(()));
                        }
                        Err(err) => {
                            let _ = reply.send(Err(err));
                        }
                    }
                    last_workspace_tick = Instant::now();
                }
                OwnerMsg::OpenPath(path, reply) => {
                    let res = rt.open_photo_path(&path, &rx, &mut carried_msgs);
                    let _ = reply.send(res);
                    immediate_expedite = true;
                }
                OwnerMsg::Query(reply) => {
                    rt.flush_batch_snapshot();
                    let _ = rt.session.renderer_mut().ready();
                    rt.sync_chrome_status();
                    let _ = reply.send(rt.query());
                }
                OwnerMsg::LocalWork(work) => {
                    work();
                }
                OwnerMsg::RequestClose => {
                    rt.request_window_close();
                    immediate_expedite = true;
                }
                OwnerMsg::RespondDocumentClose {
                    id,
                    decision,
                    reply,
                } => {
                    let res = rt.respond_document_close(id, decision, &rx, &mut carried_msgs);
                    if let Some(reply) = reply {
                        let _ = reply.send(res);
                    }
                    immediate_expedite = true;
                }
                OwnerMsg::RespondWorkspaceCloseRecovery { discard } => {
                    rt.respond_workspace_close_recovery(discard);
                    immediate_expedite = true;
                }
                #[cfg(any(test, feature = "test-support"))]
                OwnerMsg::InjectStallMs(ms) => {
                    if ms > 0 {
                        std::thread::sleep(std::time::Duration::from_millis(ms));
                    }
                }
                #[cfg(any(test, feature = "test-support"))]
                OwnerMsg::OpenProject(project, reply) => {
                    let res = rt.adopt_project(*project, None, false, &rx, &mut carried_msgs);
                    let _ = reply.send(res);
                    immediate_expedite = true;
                }
                OwnerMsg::Pen { .. } | OwnerMsg::Touch { .. } | OwnerMsg::Shutdown => {}
            }
        }

        rt.flush_batch_snapshot();
        let _ = rt.session.renderer_mut().ready();
        rt.sync_chrome_status();
        rt.poll_brush_stamps();
        rt.poll_layer_thumbnails();
        let pump_now = rt.now_ns();
        rt.pump_deferred_thumbnails(pump_now);
        rt.flush_deferred_ui_snapshot();
        if !rt
            .session
            .state()
            .workspace
            .layout
            .bubbles
            .bubbles
            .is_empty()
        {
            let bubble_now = rt.now_ns();
            if rt.session.step_bubbles(bubble_now) {
                let change = UiChange {
                    revision: rt.session.state().revision,
                    regions: layer_ui::regions::BUBBLES,
                    ..Default::default()
                };
                rt.publish_snapshot(change, true);
            }
        }
        if matches!(
            rt.session.renderer_mut().chrome_status().state(),
            layer_canvas_host::glass::ChromeState::Ready(_)
        ) {
            let hold = rt.shared.chrome_hold.load(Ordering::Acquire);
            let renderer = rt.session.renderer_mut();
            renderer.chrome = renderer.chrome.max(1);
            renderer.chrome_hold = hold;
            let _ = renderer.start_chrome(renderer.chrome);
            rt.needs_present = true;
            immediate_expedite = true;
        }
        if rt.waiting_for_worker && rt.session.renderer_mut().ready().unwrap_or(false) {
            rt.waiting_for_worker = false;
            rt.needs_present = true;
        }

        let now = rt.now_ns();
        let period = rt.session.engine().backend().clock.period().max(1_000_000);
        let navigating = rt.navigation_input_ns != 0
            && now.saturating_sub(rt.navigation_input_ns) < period * 2;
        if navigating != rt.last_camera_moving {
            rt.last_camera_moving = navigating;
            let _ = rt.ui_tx.send(UiMsg::ContentMoving(navigating));
        }
        let demand = if navigating {
            FrameDemand::Animate
        } else {
            rt.frame_demand()
        };

        if matches!(demand, FrameDemand::Animate | FrameDemand::Work) && !timer_is_frame_pace {
            rt.next_deadline_ns = 0;
            timer_armed = false;
        }

        let should_render_now = match demand {
            FrameDemand::Animate | FrameDemand::Work => {
                if immediate_expedite {
                    true
                } else if rt.next_deadline_ns == 0 {
                    let clock = &rt.session.engine().backend().clock;
                    let plan = plan_canvas_deadline(
                        clock,
                        now,
                        navigating,
                        rt.navigation_input_ns,
                        rt.stroke_pacing(),
                        now,
                        0,
                    );
                    if should_expedite_pen_down(
                        pen_down_arrived,
                        was_active_stroke,
                        plan.deadline,
                        now,
                        period,
                    ) {
                        immediate_expedite = true;
                        true
                    } else if plan.deadline <= now + 300_000 {
                        rt.next_deadline_ns = plan.deadline;
                        timer_is_frame_pace = true;
                        last_stroke_lead = plan.stroke_lead;
                        true
                    } else {
                        rt.next_deadline_ns = plan.deadline;
                        timer_armed = true;
                        timer_is_frame_pace = true;
                        last_stroke_lead = plan.stroke_lead;
                        false
                    }
                } else if should_expedite_pen_down(
                    pen_down_arrived,
                    was_active_stroke,
                    rt.next_deadline_ns,
                    now,
                    period,
                ) {
                    immediate_expedite = true;
                    true
                } else {
                    now >= rt.next_deadline_ns
                }
            }
            FrameDemand::WaitUntil(deadline) => Instant::now() >= deadline,
            FrameDemand::Wait => false,
        };

        let valid_viewport = rt.logical_size[0] > 1 && rt.logical_size[1] > 1;
        if should_render_now && valid_viewport {
            let paced = !immediate_expedite && timer_is_frame_pace && rt.next_deadline_ns != 0;
            let previous_deadline = rt.next_deadline_ns;
            if let Err(err) = rt.render_frame(now, paced) {
                eprintln!("capy-owner render_frame error: {err}");
            }
            let mut post_batch = Vec::new();
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    OwnerMsg::DispatchAsync { .. }
                    | OwnerMsg::DispatchProofAsync { .. }
                    | OwnerMsg::Query(_)
                    | OwnerMsg::LocalWork(_) => {
                        post_batch.push(msg);
                    }
                    other => {
                        carried_msgs.push_back(other);
                    }
                }
            }
            for msg in coalesce_owner_batch(post_batch) {
                match msg {
                    OwnerMsg::DispatchAsync {
                        action,
                        seq,
                        accepted_ns,
                    } => {
                        rt.handle_dispatch_async(action, seq, accepted_ns, &rx, &mut carried_msgs);
                    }
                    OwnerMsg::DispatchProofAsync {
                        action,
                        seq,
                        accepted_ns,
                    } => {
                        rt.handle_dispatch_proof_async(action, seq, accepted_ns);
                    }
                    OwnerMsg::Query(reply) => {
                        rt.flush_batch_snapshot();
                        let _ = rt.session.renderer_mut().ready();
                        rt.sync_chrome_status();
                        let _ = reply.send(rt.query());
                    }
                    OwnerMsg::LocalWork(work) => work(),
                    _ => {}
                }
            }
            rt.flush_batch_snapshot();
            if !carried_msgs.is_empty() {
                waker.wake();
            }
            let after = rt.now_ns();
            let clock = &rt.session.engine().backend().clock;
            let post_period = clock.period().max(1_000_000);
            let post_navigating = rt.navigation_input_ns != 0
                && after.saturating_sub(rt.navigation_input_ns) < post_period * 2;
            if !post_navigating {
                rt.navigation_input_ns = 0;
            }
            let post_demand = if post_navigating {
                FrameDemand::Animate
            } else {
                rt.frame_demand()
            };
            match post_demand {
                FrameDemand::Animate | FrameDemand::Work => {
                    let stroke = !post_navigating && rt.stroke_pacing();
                    let next_grid = if previous_deadline == 0 || !timer_is_frame_pace || immediate_expedite {
                        0
                    } else {
                        previous_deadline
                            + ((now.saturating_sub(previous_deadline) / post_period) + 1)
                                * post_period
                    };
                    let aligned = next_grid != 0
                        && canvas_deadline_aligned(
                            clock,
                            next_grid,
                            post_period,
                            post_navigating,
                            stroke,
                            last_stroke_lead,
                        );
                    let (deadline, next_stroke_lead) = if aligned {
                        (next_grid, stroke.then(|| clock.stroke_lead(post_period)))
                    } else {
                        let stroke_guard =
                            !post_navigating && (last_stroke_lead.is_some() || stroke);
                        let not_before = stroke_rearm_not_before(
                            now,
                            post_period,
                            immediate_expedite,
                            stroke_guard,
                            after,
                        );
                        let plan = plan_canvas_deadline(
                            clock,
                            after,
                            post_navigating,
                            rt.navigation_input_ns,
                            stroke,
                            after + post_period,
                            not_before,
                        );
                        (plan.deadline, plan.stroke_lead)
                    };
                    last_stroke_lead = next_stroke_lead;
                    rt.next_deadline_ns = deadline;
                    timer_armed = true;
                    timer_is_frame_pace = true;
                }
                FrameDemand::WaitUntil(deadline) => {
                    let rem_ns = deadline
                        .saturating_duration_since(Instant::now())
                        .as_nanos()
                        .min(u64::MAX as u128) as u64;
                    let abs_ns = rt.now_ns().saturating_add(rem_ns);
                    rt.next_deadline_ns = abs_ns;
                    timer_armed = true;
                    timer_is_frame_pace = false;
                    last_stroke_lead = None;
                }
                FrameDemand::Wait => {
                    clear_frame_pace(
                        &mut rt.next_deadline_ns,
                        &mut last_stroke_lead,
                        &mut timer_is_frame_pace,
                    );
                    timer_armed = false;
                }
            }
        } else if !valid_viewport {
            clear_frame_pace(
                &mut rt.next_deadline_ns,
                &mut last_stroke_lead,
                &mut timer_is_frame_pace,
            );
            timer_armed = false;
        } else {
            match demand {
                FrameDemand::Animate | FrameDemand::Work => {
                    if !timer_armed || !timer_is_frame_pace || rt.next_deadline_ns <= now {
                        let clock = &rt.session.engine().backend().clock;
                        let plan = plan_canvas_deadline(
                            clock,
                            now,
                            navigating,
                            rt.navigation_input_ns,
                            rt.stroke_pacing(),
                            now + FRAME_NS,
                            0,
                        );
                        last_stroke_lead = plan.stroke_lead;
                        rt.next_deadline_ns = plan.deadline;
                        timer_armed = true;
                        timer_is_frame_pace = true;
                    }
                }
                FrameDemand::WaitUntil(deadline) => {
                    let rem_ns = deadline
                        .saturating_duration_since(Instant::now())
                        .as_nanos()
                        .min(u64::MAX as u128) as u64;
                    let abs_ns = rt.now_ns().saturating_add(rem_ns);
                    rt.next_deadline_ns = abs_ns;
                    timer_armed = true;
                    timer_is_frame_pace = false;
                    last_stroke_lead = None;
                }
                FrameDemand::Wait => {
                    clear_frame_pace(
                        &mut rt.next_deadline_ns,
                        &mut last_stroke_lead,
                        &mut timer_is_frame_pace,
                    );
                    timer_armed = false;
                }
            }
        }

        if rt.workspaces.is_some() && last_workspace_tick.elapsed() >= Duration::from_millis(250) {
            let _ = rt.tick_workspaces();
            last_workspace_tick = Instant::now();
        }
        if rt.close_state == WindowCloseState::AwaitingSessionCapture {
            rt.advance_window_close();
        }

        rt.poll_layer_thumbnails();
        let now_wait = rt.now_ns();
        rt.pump_deferred_thumbnails(now_wait);
        rt.flush_deferred_ui_snapshot();

        let wait_deadline = compute_owner_wait_deadline(&OwnerWaitInput {
            now_ns: now_wait,
            period_ns: period,
            timer_armed,
            next_deadline_ns: rt.next_deadline_ns,
            has_workspaces: rt.workspaces.is_some(),
            deferred_ui_snapshot: rt.deferred_ui_snapshot,
            active_stroke: rt.session.engine().has_active_stroke(),
            active_effect_gesture: rt.active_effect_gesture,
            last_continuous_edit_ns: rt.last_continuous_edit_ns,
            last_ui_notify_slot: rt.last_ui_notify_slot,
            current_slot: rt.session.engine().backend().clock.presentation(now_wait),
            has_deferred_thumbnails: !rt.deferred_thumbnails.is_empty(),
            has_pending_thumbnails: !rt.pending_thumbnails.is_empty(),
            has_pending_document_edits: rt.session.engine().has_pending_document_edits(),
            last_thumbnail_submit_ns: rt.last_thumbnail_submit_ns,
        });
        waker.wait_until(wait_deadline);
    }

    if let Some(ws) = rt.workspaces.as_mut() {
        ws.stop();
    }
    let retirement = rt.session.renderer_mut().stop();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !retirement.is_complete() {
        while let Ok(msg) = rx.try_recv() {
            if let OwnerMsg::LocalWork(work) = msg {
                work();
            }
        }
        if std::time::Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn thumbnail_pump_ready(
    has_deferred: bool,
    has_pending_edits: bool,
    active_stroke: bool,
    in_continuous_edit: bool,
    has_pending_thumbnails: bool,
    last_thumbnail_submit_ns: u64,
    now_ns: u64,
    period_ns: u64,
) -> bool {
    if !has_deferred
        || has_pending_edits
        || active_stroke
        || in_continuous_edit
        || has_pending_thumbnails
    {
        return false;
    }
    let period = period_ns.max(1_000_000);
    last_thumbnail_submit_ns == 0 || now_ns.saturating_sub(last_thumbnail_submit_ns) >= period
}

struct OwnerWaitInput {
    now_ns: u64,
    period_ns: u64,
    timer_armed: bool,
    next_deadline_ns: u64,
    has_workspaces: bool,
    deferred_ui_snapshot: bool,
    active_stroke: bool,
    active_effect_gesture: bool,
    last_continuous_edit_ns: u64,
    last_ui_notify_slot: u64,
    current_slot: u64,
    has_deferred_thumbnails: bool,
    has_pending_thumbnails: bool,
    has_pending_document_edits: bool,
    last_thumbnail_submit_ns: u64,
}

fn compute_owner_wait_deadline(input: &OwnerWaitInput) -> Option<u64> {
    let period = input.period_ns.max(1_000_000);
    let mut deadline = if input.timer_armed && input.next_deadline_ns > input.now_ns {
        Some(input.next_deadline_ns)
    } else if input.has_workspaces {
        Some(input.now_ns.saturating_add(250_000_000))
    } else {
        None
    };
    let mut take_min = |candidate: u64| {
        if candidate > input.now_ns {
            deadline = Some(match deadline {
                Some(existing) => existing.min(candidate),
                None => candidate,
            });
        }
    };
    if input.deferred_ui_snapshot && !input.active_stroke {
        if input.last_ui_notify_slot > input.now_ns && input.current_slot == input.last_ui_notify_slot
        {
            take_min(input.last_ui_notify_slot);
        } else {
            take_min(input.now_ns.saturating_add(period));
        }
    }
    if input.has_deferred_thumbnails
        && !input.active_stroke
        && !input.active_effect_gesture
        && !input.has_pending_document_edits
        && !input.has_pending_thumbnails
    {
        let edit_settle = input
            .last_continuous_edit_ns
            .saturating_add(period * 2 + 500_000);
        if input.last_continuous_edit_ns != 0 && edit_settle > input.now_ns {
            take_min(edit_settle);
        } else {
            let thumb_due = input.last_thumbnail_submit_ns.saturating_add(period);
            if input.last_thumbnail_submit_ns != 0 && thumb_due > input.now_ns {
                take_min(thumb_due);
            } else {
                take_min(input.now_ns.saturating_add(period));
            }
        }
    }
    deadline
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

pub fn clear_frame_pace(
    next_deadline_ns: &mut u64,
    last_stroke_lead: &mut Option<u64>,
    timer_is_frame_pace: &mut bool,
) {
    *next_deadline_ns = 0;
    *last_stroke_lead = None;
    *timer_is_frame_pace = false;
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let out = coalesce_owner_batch(batch);
        assert_eq!(out.len(), 4);
        assert!(matches!(
            out[0],
            OwnerMsg::DispatchAsync {
                action: UiAction::SetLayerOpacity { opacity, .. },
                seq: 4,
                accepted_ns: 300,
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
    fn wait_demand_clears_stale_frame_pace_so_worker_wake_repaces_to_clock() {
        let mut deadline = 1_000_000_000;
        let mut lead = Some(5_000_000);
        let mut paced = true;
        clear_frame_pace(&mut deadline, &mut lead, &mut paced);
        assert_eq!(deadline, 0);
        assert_eq!(lead, None);
        assert!(!paced);
    }

    #[derive(Default)]
    struct DummyRenderer;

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
        let base = std::env::var_os("TMPDIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("/mnt/localssd/capycanvas9-gpu-ui/tmp"));
        let dir = base.join(format!("ws-ctrl-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let localization = Localizer::shared(UiLanguage::English);
        let mut session = UiSession::blank_localized(
            DummyRenderer,
            [1600, 1000],
            Platform::Gtk,
            localization.clone(),
        )
        .unwrap();
        let store = StoreWorker::shared(&dir).unwrap();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
        let mut controller = WorkspaceController::new_owned_localized(
            store,
            Platform::Gtk,
            WorkspaceOwner::fresh(),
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
                items: Vec::new(),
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
            has_workspaces: false,
            deferred_ui_snapshot: false,
            active_stroke: false,
            active_effect_gesture: true,
            last_continuous_edit_ns: t0,
            last_ui_notify_slot: t0 + period,
            current_slot: t0 + period * 11,
            has_deferred_thumbnails: true,
            has_pending_thumbnails: false,
            has_pending_document_edits: false,
            last_thumbnail_submit_ns: 0,
        });
        assert_eq!(held_past, None);

        let blocked_viewport = compute_owner_wait_deadline(&OwnerWaitInput {
            now_ns: t0 + period * 2,
            period_ns: period,
            timer_armed: true,
            next_deadline_ns: t0,
            has_workspaces: false,
            deferred_ui_snapshot: false,
            active_stroke: false,
            active_effect_gesture: false,
            last_continuous_edit_ns: 0,
            last_ui_notify_slot: 0,
            current_slot: t0 + period * 3,
            has_deferred_thumbnails: false,
            has_pending_thumbnails: false,
            has_pending_document_edits: false,
            last_thumbnail_submit_ns: 0,
        });
        assert_eq!(blocked_viewport, None);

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
                has_workspaces: false,
                deferred_ui_snapshot: false,
                active_stroke: false,
                active_effect_gesture: false,
                last_continuous_edit_ns: 0,
                last_ui_notify_slot: 0,
                current_slot: now + period,
                has_deferred_thumbnails: deferred > 0,
                has_pending_thumbnails: pending,
                has_pending_document_edits: false,
                last_thumbnail_submit_ns: last_submit,
            });
            if let Some(d) = deadline {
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
        let idle = compute_owner_wait_deadline(&OwnerWaitInput {
            now_ns: now,
            period_ns: period,
            timer_armed: false,
            next_deadline_ns: 0,
            has_workspaces: false,
            deferred_ui_snapshot: false,
            active_stroke: false,
            active_effect_gesture: false,
            last_continuous_edit_ns: 0,
            last_ui_notify_slot: 0,
            current_slot: now + period,
            has_deferred_thumbnails: false,
            has_pending_thumbnails: false,
            has_pending_document_edits: false,
            last_thumbnail_submit_ns: last_submit,
        });
        assert_eq!(idle, None);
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
        let out = coalesce_owner_batch(vec![step1, step2, curve1, curve2, abs1, abs2]);
        assert_eq!(out.len(), 5);
    }
}
