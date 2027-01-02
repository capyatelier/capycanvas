pub use ctk_runtime::state::GesturePhase;
use layer_engine::{PenEvent, PenPhase};
use layer_ui::proof_panel::ProofAction;
use layer_ui::{ContactPhase, PenDeviceInfo, PointerButton, UiAction, UiSnapshot, WorkspaceAdmission};
use ctk_runtime::platform::JobLane;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};

#[derive(Clone, Default, PartialEq, Eq)]
pub struct FilterPreviewDemand {
    pub visible: Vec<Arc<str>>,
    pub cached: Vec<Arc<str>>,
}

pub struct DecodedFilterPreview {
    pub id: Arc<str>,
    pub extent: [u32; 2],
    pub rgba: Vec<u8>,
}

pub struct BrushPixelsReady {
    pub ticket: u64,
    pub key: ctk_runtime::state::TextureKey,
    pub pool: ctk_runtime::state::TexturePoolSpec,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub struct PreparedProof {
    pub ticket: u64,
    pub owner: u64,
    pub edit: bool,
    pub preparation: layer_ui::proof_workflow::ProofPreparation,
    pub result: Result<(Arc<layer_color::ProofLut>, bool), layer_ui::ColorFeatureError>,
}

#[derive(Clone, Debug)]
pub struct CanvasTouch {
    pub id: u64, pub phase: ContactPhase, pub position_physical: [f32; 2], pub time: ctk_runtime::router::InputTimestamp,
    pub route: ctk_runtime::router::ContactRoute,
    pub cancel_reason: layer_ui::TouchCancelReason,
    pub navigation_only: bool,
    pub dismiss_surfaces: Arc<[ctk_scene::SurfaceId]>,
}

impl CanvasTouch {
    pub(crate) fn apply<R: layer_render::CanvasRenderer>(self, session: &mut layer_ui::UiSession<R>, viewport: [f32; 2], scale: f32)
        -> Result<layer_ui::InputReply, String> {
        use ctk_runtime::router::ContactRoute;
        let Self { id, phase, position_physical, time, route, cancel_reason, navigation_only, dismiss_surfaces } = self;
        let time_ns = time.event_ns;
        match route {
            ContactRoute::SingleGesture(revision) => {
                let admitted = phase != ContactPhase::Down || (!navigation_only && session.layout(viewport)
                    .edge_grab_at(position_physical.map(|p| p / scale), layer_ui::PointerKind::Touch, layer_ui::EdgeContact::Free, session.finger_drawing())
                    .is_some_and(|grab| grab.source_revision(session.edge_workspace_revision()) == revision));
                session.canvas_touch_nav(id, phase, position_physical, viewport, admitted, navigation_only, time_ns, cancel_reason, &dismiss_surfaces)
            }
            ContactRoute::Direct => session.canvas_touch_nav(id, phase, position_physical, viewport, false, navigation_only, time_ns, cancel_reason, &dismiss_surfaces),
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct CanvasLoupe {
    pub(crate) target: Option<layer_ui::ColorLoupe>,
    shown: Option<layer_ui::ColorLoupe>,
    radius: ctk::DragSettle,
}

impl CanvasLoupe {
    pub(crate) fn is_moving(&self) -> bool { self.radius.is_moving() }

    pub(crate) fn frame(&mut self, now_ns: u64, reduced: bool) -> Option<layer_render::ColorPickerOverlay> {
        self.shown = self.target.or(self.shown);
        let shown = self.shown?;
        let full = shown.full.radius;
        let target = if self.target.is_some() { full } else { 0.0 };
        if self.radius.target() != target {
            let mut spec = ctk::settle::free_spec(layer_ui_kit::components::charts::COMPARE_SPRING);
            spec.no_overshoot = self.target.is_none();
            let (from, velocity) = (self.radius.sample(now_ns), self.radius.motion_velocity(now_ns));
            self.radius.spring_to(&spec, from, target, velocity, now_ns, reduced || shown.full.classic);
        }
        let radius = self.radius.sample(now_ns);
        self.radius.finish(now_ns);
        (radius > 0.0).then(|| shown.at(radius / full))
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct CanvasPanMomentum {
    swipe: ctk::ScrollSwipe,
    zoom_and_horizontal: (bool, bool),
    coast: Option<ctk::ScrollCoast>,
}

impl CanvasPanMomentum {
    pub(crate) fn is_coasting(&self) -> bool { self.coast.is_some() }
    pub(crate) fn next_deadline_ns(&self) -> Option<u64> { self.swipe.release_due_ns() }

    pub(crate) fn stop(&mut self) {
        self.coast = None;
        self.swipe.stop();
    }

    pub(crate) fn poll_release(&mut self, now_ns: u64) -> bool {
        self.next_deadline_ns().is_some_and(|due| now_ns >= due) && self.release(now_ns)
    }

    fn release(&mut self, now_ns: u64) -> bool {
        let Some(handoff) = self.swipe.release([0.0; 2], now_ns) else { return false };
        self.coast = ctk::ScrollCoast::start(handoff.velocity, handoff.start_ns, now_ns);
        self.coast.is_some()
    }

    pub(crate) fn step_coast<R: layer_render::CanvasRenderer>(
        &mut self, session: &mut layer_ui::UiSession<R>, scale: f32, now_ns: u64,
    ) -> Result<layer_ui::GlidePanStep, String> {
        let Some(mut coast) = self.coast else { return Ok(layer_ui::GlidePanStep::default()) };
        let (delta, still_moving) = coast.step(now_ns);
        let step = session.glide_pan(delta, scale)?;
        self.coast = (still_moving && step.can_continue && (step.moved || delta[0].hypot(delta[1]) <= 1e-6)).then_some(coast);
        Ok(step)
    }

    pub(crate) fn scroll<R: layer_render::CanvasRenderer>(
        &mut self, session: &mut layer_ui::UiSession<R>, scroll: ctk_runtime::router::ContentScroll, scale: f32, now_ns: u64,
    ) -> Result<layer_ui::UiChange, String> {
        use ctk::{ScrollGesture, ScrollStep};
        use ctk_runtime::router::ScrollDelta;

        let delta = match scroll.delta {
            ScrollDelta::Value120(v) => layer_ui::ScrollAmount::Detents(v.map(|n| n as f32 / 120.0)),
            ScrollDelta::Pixels(p) => layer_ui::ScrollAmount::Pixels(p),
        }.logical_pixels();
        let held = (scroll.modifiers.zoom_wheel(), scroll.modifiers.shift);
        if scroll.gesture == ScrollGesture::Detent {
            (self.coast, self.swipe) = (None, ctk::ScrollSwipe::default());
            return session.scroll_with_pan(scroll.position_physical, delta, scale, held.0, held.1, true).map(|r| r.change);
        }
        if matches!(scroll.gesture, ScrollGesture::Held | ScrollGesture::Stream(_)) && self.swipe.is_following() && held != self.zoom_and_horizontal {
            self.swipe.clear();
        }
        let begins = match self.swipe.receive(&ctk::ScrollPacket { delta, gesture: scroll.gesture, input_ns: scroll.time_ns, now_ns }) {
            ScrollStep::Ignore => return Ok(layer_ui::UiChange::default()),
            ScrollStep::Begin if scroll.gesture == ScrollGesture::Momentum => {
                self.swipe.clear();
                return Ok(layer_ui::UiChange::default());
            }
            step => step == ScrollStep::Begin,
        };
        if begins { self.zoom_and_horizontal = held; }
        self.coast = None;
        let (zoom, horizontal) = self.zoom_and_horizontal;
        let result = session.scroll_with_pan(scroll.position_physical, delta, scale, zoom, horizontal, begins)?;
        match result.pan_logical {
            Some(pan) => self.swipe.moved_by(pan),
            None if delta != [0.0; 2] => self.swipe.clear(),
            None => {}
        }
        if self.swipe.has_lifted() { self.release(now_ns); }
        Ok(result.change)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Admission { Through, Waits, Dropped }

pub(crate) fn contact_goes_on(phase: ContactPhase, stroke_under_way: bool) -> bool {
    phase.admitted_while_workspace_busy() || stroke_under_way && phase == ContactPhase::Move
}

impl OwnerMsg {
    pub(crate) fn admission_while_closing(&self, stroke_under_way: bool) -> Admission {
        use Admission::{Dropped, Through, Waits};
        let when = |goes_on: bool| if goes_on { Through } else { Dropped };
        match self {
            Self::OpenPath(..) | Self::OpenFiles(_) | Self::FileDrop { .. } | Self::ClassifiedFiles { .. } => Waits,
            Self::Contact { batch, .. } | Self::PenSurfaceContact { batch, .. } => {
                let has = |phases: &[PenPhase]| batch.samples().iter().any(|sample| phases.contains(&sample.phase));
                when(!has(&[PenPhase::Down]) && (stroke_under_way || has(&[PenPhase::Up, PenPhase::Cancel])))
            }
            Self::Touch(contacts) => when(!contacts.is_empty()),
            Self::Pointer { phase, .. } | Self::TrackpadTouch { phase, .. } => when(contact_goes_on(*phase, stroke_under_way)),
            Self::Pinch { phase, .. } => when(matches!(phase, GesturePhase::End | GesturePhase::Cancel)),
            Self::Key { pressed, .. } => when(!pressed),
            Self::PenButton { held, .. } => when(held.is_none()),
            Self::Dispatch(action, _) | Self::DispatchAsync { action, .. } => when(action.admitted_while_workspace_busy()
                && !matches!(action, UiAction::Invoke { command: layer_ui::CommandId::ApplyTransform | layer_ui::CommandId::CancelTransform })
                || matches!(action, UiAction::Gallery { action: layer_ui::gallery::GalleryAction::CancelSaves })),
            Self::DispatchProofAsync { .. } | Self::Scroll(_) | Self::PencilGesture { .. } | Self::SwitchWorkspace(..) | Self::ShowDrawings
            | Self::SelectDrawingTab(_) | Self::CloseDrawingTab(_) | Self::ReorderDrawingTab { .. } | Self::DrawingTabOrderHistory { .. }
            | Self::StrokeRecording | Self::CrashReport | Self::RestartCanvas => Dropped,
            Self::HostCompleted(_) | Self::SystemStatusVisible(_) | Self::SystemStatusSampled(_) | Self::WindowControlOrder(_) | Self::SystemSettings(_)
            | Self::LanguagePrepared(..) | Self::PointerHover(_) | Self::StopScroll | Self::ContentFocusSettled | Self::CanvasGeometry { .. }
            | Self::LiveEditDabsReady { .. } | Self::ProofPrepared(_) | Self::ProofUploaded { .. } | Self::RequestThumbnails { .. } | Self::RequestGalleryThumbs(_)
            | Self::Gallery(_) | Self::GalleryWatched | Self::WindowActivated | Self::GalleryArtworkCaptured { .. } | Self::ReleaseGalleryTexturesBefore(_)
            | Self::LayerThumbnailReady { .. } | Self::RequestBrushSwatches(_) | Self::SetBrushPreview(_) | Self::SetBrushPad(_) | Self::BrushPixelsReady(_)
            | Self::RequestTileImages(_) | Self::TileImageReady(_) | Self::SetFilterPreviewDemand(_) | Self::DecodedFilterPreviews { .. } | Self::SetWaveform(_)
            | Self::SetNavigator(_) | Self::TextLaidOut(_) | Self::SetFontPictureDemand(_) | Self::FontPicturesReady { .. } | Self::FontFileArrived
            | Self::LatePictureRead(_) | Self::LateFontRead(..) | Self::OwnFontsRead | Self::DeviceFontsRead | Self::WaveformPrepared { .. } | Self::WorkspaceTick
            | Self::OpenedPath(_) | Self::Query(_) | Self::LocalWork(_) | Self::RequestClose | Self::SessionShutdown | Self::RespondDocumentClose { .. }
            | Self::RespondWindowClose { .. } | Self::RespondSessionRecovery { .. } | Self::Recovery(_) | Self::ProtectSave(_) | Self::SavedFileGone(_) | Self::CancelRequest(_) | Self::Chrome { .. }
            | Self::ReleaseKeys | Self::PencilSettings(_) | Self::Blur | Self::EndHeldPens | Self::StrokeRecordingStaged(_) | Self::StrokeRecordingDelivered(_)
            | Self::CrashReportDelivered(_) | Self::Platform(_) | Self::Shutdown => Through,
            #[cfg(any(test, feature = "bench"))]
            Self::BenchArm { .. } | Self::BenchDrain(_) | Self::BenchQuit | Self::BenchResetBrushes(_) | Self::OpenProject(..) => Through,
            #[cfg(any(test, feature = "test-support"))]
            Self::InjectStallMs(_) | Self::CaptureCanvas(_) => Through,
        }
    }
}

pub enum OwnerMsg {
    HostCompleted(crate::owner::HostCompletion),
    SystemStatusVisible(bool),
    SystemStatusSampled(crate::system_status::StatusSample),
    WindowControlOrder(ctk::WindowControlOrder),
    SystemSettings(Arc<ctk_runtime::services::SystemSettings>),
    LanguagePrepared(layer_ui::LanguageRequest, Arc<layer_ui::Localizer>),
    Contact {
        batch: content_input::ContentBatch,
        info: Arc<PenDeviceInfo>,
        dismiss_surfaces: Arc<[ctk_scene::SurfaceId]>,
    },
    PenSurfaceContact {
        batch: content_input::ContentBatch,
        info: Arc<PenDeviceInfo>,
    },
    PointerHover(Option<PenEvent>),
    Touch(Vec<CanvasTouch>),
    Pointer {
        id: u64,
        phase: ContactPhase,
        button: PointerButton,
        position_physical: [f32; 2],
        time: ctk_runtime::router::InputTimestamp,
        dismiss_surfaces: Arc<[ctk_scene::SurfaceId]>,
    },
    Pinch {
        phase: GesturePhase,
        origin_physical: [f32; 2],
        delta_physical: [f32; 2],
        scale: f32,
        rotation: f32,
        time_ns: u64,
        explicit_end: bool,
    },
    TrackpadTouch {
        id: u64,
        phase: ContactPhase,
        position_physical: [f32; 2],
        time_ns: u64,
    },
    Scroll(ctk_runtime::router::ContentScroll),
    StopScroll,
    ContentFocusSettled,
    CanvasGeometry { layout: Arc<ctk_runtime::state::ShellLayout> },
    Dispatch(UiAction, mpsc::Sender<Result<(), String>>),
    DispatchAsync {
        action: UiAction,
        seq: u64,
        accepted_ns: u64,
        surface: Option<layer_ui::SurfaceId>,
    },
    DispatchProofAsync {
        action: ProofAction,
        seq: u64,
        accepted_ns: u64,
    },
    LiveEditDabsReady {
        epoch: u64,
        job_id: u64,
        outcome: ctk_runtime::platform::Outcome<Vec<u8>>,
    },
    ProofPrepared(Box<PreparedProof>),
    ProofUploaded { owner: u64, serial: u64, result: Result<(), String> },
    RequestThumbnails { drawing: u64, layers: Vec<(u64, u64, bool)>, released: Vec<(u64, u64, bool)> },
    RequestGalleryThumbs(Arc<[layer_ui::gallery::GalleryThumb]>),
    Gallery(crate::owner::GalleryReply),
    GalleryWatched,
    WindowActivated,
    GalleryArtworkCaptured {
        flight_serial: u64,
        key: layer_ui::gallery::DrawingKey,
        texture: Option<wgpu::Texture>,
    },
    ReleaseGalleryTexturesBefore(u64),
    LayerThumbnailReady { request: u64, pixels: Option<([u32; 2], Vec<u8>)> },
    RequestBrushSwatches(Vec<(u32, Option<u64>)>),
    SetBrushPreview(Option<u64>),
    SetBrushPad(Option<u64>),
    BrushPixelsReady(BrushPixelsReady),
    RequestTileImages(Vec<layer_ui_app::TileImageRequest>),
    TileImageReady(ctk_runtime::state::CompMsg),
    SetFilterPreviewDemand(FilterPreviewDemand),
    DecodedFilterPreviews { rows: Vec<DecodedFilterPreview> },
    SetWaveform(Option<layer_ui::snapshot::WaveformRequest>),
    SetNavigator(Option<layer_ui_kit::components::charts::NavigatorOverviewSpec>),
    TextLaidOut(Box<layer_ui::TextLayoutReply>),
    SetFontPictureDemand(layer_ui_app::FontPictureDemand),
    FontPicturesReady { sample: u64, pictures: Vec<(layer_ui::fonts::FontPreview, layer_ui::font_pictures::FontPicture)>, waits: Option<u64> },
    FontFileArrived,
    LatePictureRead(JobLane),
    LateFontRead(JobLane, layer_ui::font_files::InterfaceFont, Option<Arc<[u8]>>),
    OwnFontsRead,
    DeviceFontsRead,
    WaveformPrepared { revision: u64, pixels: Option<([u32; 2], Vec<u8>)> },
    WorkspaceTick,
    SwitchWorkspace(String, mpsc::Sender<Result<(), String>>),
    OpenedPath(Box<crate::owner::OpenedPath>),
    OpenPath(PathBuf, mpsc::Sender<Result<[u32; 2], String>>),
    OpenFiles(Vec<ctk_runtime::services::FileHandle>),
    FileDrop { files: Vec<ctk_runtime::services::FileHandle>, target: layer_ui::FileDropTarget, position_logical: [f32; 2] },
    ClassifiedFiles { files: Vec<(ctk_runtime::services::FileHandle, layer_host::brush_files::PrefixClass, layer_ui::GalleryImportFileKind)>, drop: Option<(layer_ui::FileDropTarget, layer_core::Point)> },
    Query(mpsc::Sender<OwnerQuery>),
    LocalWork(Box<dyn FnOnce() + Send>),
    RequestClose,
    SessionShutdown,
    RespondDocumentClose {
        id: u32,
        decision: layer_ui::CloseDecision,
        reply: Option<mpsc::Sender<Result<(), String>>>,
    },
    RespondWindowClose {
        serial: u64,
        proceed: bool,
    },
    RespondSessionRecovery {
        serial: u64,
        choice: layer_ui::RestoreChoice,
    },
    Recovery(crate::owner::RecoveryReply),
    ProtectSave(crate::owner::SaveAsk),
    SavedFileGone(crate::owner::SaveGone),
    CancelRequest(u64),
    Chrome { event: layer_ui::ChromeEvent, facts: layer_ui::ChromeFacts, viewport: [f32; 2] },
    Key {
        key: ctk::KeyPress,
        pressed: bool,
        input_ns: u64,
        divider: Option<u32>,
    },
    ReleaseKeys,
    PenButton { held: Option<layer_ui::PenButton>, origin: Option<[f32; 2]> },
    PencilSettings(layer_ui::PencilSettings),
    PencilGesture {
        gesture: layer_ui::PencilGesture,
        position_logical: Option<[f32; 2]>,
    },
    ShowDrawings,
    Blur,
    EndHeldPens,
    SelectDrawingTab(String),
    CloseDrawingTab(String),
    ReorderDrawingTab { id: String, before_id: Option<String> },
    DrawingTabOrderHistory { redo: bool },
    StrokeRecording,
    StrokeRecordingStaged(Result<Option<layer_host::gallery::StagedStoreWrite>, String>),
    StrokeRecordingDelivered(Result<crate::file_delivery::FileDelivery, String>),
    CrashReport,
    CrashReportDelivered(Result<crate::file_delivery::FileDelivery, String>),
    RestartCanvas,
    Platform(ctk_runtime::lifecycle::PlatformEvent),
    #[cfg(any(test, feature = "bench"))]
    BenchArm { run: u32, repeat: u32, capacity: usize, detail: bool, profile: bool },
    #[cfg(any(test, feature = "bench"))]
    BenchDrain(mpsc::Sender<layer_canvas_host::frame_record::BenchDrain>),
    #[cfg(any(test, feature = "bench"))]
    BenchQuit,
    #[cfg(any(test, feature = "bench"))]
    BenchResetBrushes(mpsc::Sender<Result<(), String>>),
    #[cfg(any(test, feature = "test-support"))]
    InjectStallMs(u64),
    #[cfg(any(test, feature = "test-support"))]
    CaptureCanvas(mpsc::Sender<Result<layer_canvas_host::render_thread::Readback, String>>),
    #[cfg(any(test, feature = "bench"))]
    OpenProject(Box<layer_core::Document>, mpsc::Sender<Result<[u32; 2], String>>),
    Shutdown,
}

#[derive(Clone)]
pub struct OwnerQuery {
    pub startup_complete: bool,
    pub paint_ready: bool,
    pub frames_rendered: u64,
    pub frames_idle: bool,
    pub only_moving_effects: bool,
    pub frames_drawn: bool,
    pub region_cache_prepared: bool,
    pub compiling_shaders: bool,
    pub navigator_resize_pending: bool,
    pub workspace_save_pending: bool,
    pub ui_snapshot_deferred: bool,
    pub thumbnails_pending: bool,
    pub pending_document_edits: bool,
    pub document_revision: u64,
    pub camera_revision: u64,
    pub active_canvas: Option<[u32; 2]>,
    pub active_brush_preset: u32,
    pub active_brush_diameter: f32,
    pub camera_zoom: f32,
    pub camera_translation: [f32; 2],
    pub editing_layer: Option<u64>,
    pub layer_labels: Vec<(u64, String)>,
    pub host_error: Option<String>,
    pub camera_json: serde_json::Value,
    pub work_area_logical: [f64; 4],
    pub brush_tool: String,
    pub zen_mode: bool,
    pub placement_json: serde_json::Value,
    pub workspace_id: Option<String>,
    pub workspace_ready: bool,
    pub workspace_busy: bool,
    pub bubble_count: usize,
    pub color_shape: layer_ui::ColorShape,
    pub color_slot: layer_ui::ColorSlot,
    pub hdr_intensity: f32,
    pub is_float_document: bool,
    pub color_linear_srgb: [f32; 4],
    pub overviews_count: usize,
    pub next_presentation_ns: u64,
    pub frame_period_ns: u64,
    #[cfg(any(test, feature = "test-support"))]
    pub workspace_images_pending: bool,
    #[cfg(any(test, feature = "test-support"))]
    pub stats: Arc<std::sync::Mutex<layer_canvas_host::timing::Stats>>,
    #[cfg(any(test, feature = "bench"))]
    pub bench: BenchFacts,
}

impl OwnerQuery {
    pub fn unsettled(&self) -> impl Iterator<Item = &'static str> {
        [
            ("frames_rendered", self.frames_rendered > 0),
            ("startup_complete", self.startup_complete),
            ("paint_ready", self.paint_ready),
            ("frames_idle", self.frames_idle),
            ("workspace_ready", self.workspace_ready),
            ("workspace_busy", !self.workspace_busy),
            ("pending_document_edits", !self.pending_document_edits),
        ]
        .into_iter()
        .filter_map(|(term, holds)| (!holds).then_some(term))
    }

    pub fn settled(&self) -> bool {
        self.unsettled().next().is_none()
    }
}

#[cfg(any(test, feature = "bench"))]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BenchLayer {
    pub id: u64,
    pub opacity: f32,
    pub blend: u32,
    pub paint_revision: u64,
    pub content: Option<u64>,
}

#[cfg(any(test, feature = "bench"))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BenchDown {
    pub ordinal: u64,
    pub contact: u64,
    pub refusal: Option<String>,
    pub memory_refusals: u64,
}

#[cfg(any(test, feature = "bench"))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BenchCommit {
    pub ordinal: u64,
    pub stroke: u64,
    pub input_events: u64,
}

#[cfg(any(test, feature = "bench"))]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BenchFacts {
    pub launch_decided: bool,
    pub input_events: u64,
    pub committed_strokes: u64,
    pub commits: Vec<BenchCommit>,
    pub downs: Vec<BenchDown>,
    pub memory_refusals: u64,
    pub stroke_refusal: Option<String>,
    pub grid_epoch: u64,
    pub checkpoint: u64,
    pub layers: Vec<BenchLayer>,
    pub document_to_surface: [f32; 6],
    pub work_area: [f32; 4],
    pub scale: f32,
    pub prediction: serde_json::Value,
    pub device: BenchDevice,
}

#[cfg(any(test, feature = "bench"))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BenchAdapter {
    pub name: String,
    pub vendor: u32,
    pub device: u32,
    pub driver: String,
    pub backend: String,
}

#[cfg(any(test, feature = "bench"))]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BenchDevice {
    pub adapter: BenchAdapter,
    pub timestamp_queries: bool,
    pub gpu_phases: bool,
    pub present_mode: String,
    pub refresh_hz: Option<f64>,
    pub shown_source: String,
}

pub fn dark_theme_override_from_env() -> Option<bool> {
    if let Ok(value) = std::env::var("CAPY_NATIVE_TEST_THEME") {
        if value.eq_ignore_ascii_case("light") {
            return Some(false);
        }
        if value.eq_ignore_ascii_case("dark") {
            return Some(true);
        }
    }
    None
}

pub fn capture_language_key_from_env() -> bool {
    std::env::var("CAPY_CAPTURE_LANGUAGE_KEY").is_ok_and(|value| value == "1")
}

pub fn dark_theme_from_env(snapshot: Option<&UiSnapshot>) -> bool {
    if let Some(over) = dark_theme_override_from_env() {
        return over;
    }
    if let Some(snap) = snapshot {
        return !matches!(snap.settings.theme, layer_ui::Theme::Light);
    }
    true
}

#[cfg(test)]
pub(crate) fn scroll_canvas<R: layer_render::CanvasRenderer>(
    session: &mut layer_ui::UiSession<R>, scroll: ctk_runtime::router::ContentScroll, scale: f32,
) -> Result<layer_ui::UiChange, String> {
    CanvasPanMomentum::default().scroll(session, scroll, scale, scroll.time_ns)
}

#[cfg(test)]
mod admission_tests {
    use super::{Admission::{self, Dropped, Through, Waits}, *};
    use layer_ui::CommandId;

    #[test]
    fn a_closing_window_takes_endings_and_answers_keeps_files_and_drops_the_rest() {
        let action = |action| OwnerMsg::DispatchAsync { action, seq: 1, accepted_ns: 1, surface: None };
        let invoke = |command| action(UiAction::Invoke { command });
        let pointer = |phase| OwnerMsg::Pointer {
            id: 1, phase, button: PointerButton::Primary, position_physical: [0.0; 2], time: ctk_runtime::router::InputTimestamp::same(1), dismiss_surfaces: Arc::default(),
        };
        let pinch = |phase| OwnerMsg::Pinch { phase, origin_physical: [0.0; 2], delta_physical: [0.0; 2], scale: 1.0, rotation: 0.0, time_ns: 1, explicit_end: true };
        let tab = || "1".to_owned();
        for (name, message, idle, during_a_stroke) in [
            ("close again", OwnerMsg::RequestClose, Through, Through),
            ("the answer", OwnerMsg::RespondWindowClose { serial: 1, proceed: true }, Through, Through),
            ("Cancel of Save All", action(UiAction::Gallery { action: layer_ui::gallery::GalleryAction::CancelSaves }), Through, Through),
            ("Save All from the Gallery", action(UiAction::Gallery { action: layer_ui::gallery::GalleryAction::SaveAll }), Dropped, Dropped),
            ("end of the session", OwnerMsg::SessionShutdown, Through, Through),
            ("Cancel of a running job", OwnerMsg::CancelRequest(1), Through, Through),
            ("keys let go", OwnerMsg::ReleaseKeys, Through, Through),
            ("Move", pointer(ContactPhase::Move), Dropped, Through),
            ("Up", pointer(ContactPhase::Up), Through, Through),
            ("Down", pointer(ContactPhase::Down), Dropped, Dropped),
            ("pinch goes on", pinch(GesturePhase::Update), Dropped, Dropped),
            ("pinch ends", pinch(GesturePhase::End), Through, Through),
            ("file", OwnerMsg::OpenFiles(Vec::new()), Waits, Waits),
            ("another tab", OwnerMsg::SelectDrawingTab(tab()), Dropped, Dropped),
            ("close a tab", OwnerMsg::CloseDrawingTab(tab()), Dropped, Dropped),
            ("restart the canvas", OwnerMsg::RestartCanvas, Dropped, Dropped),
            ("new layer", invoke(CommandId::AddLayer), Dropped, Dropped),
            ("Apply", invoke(CommandId::ApplyTransform), Dropped, Dropped),
        ] {
            let admitted: [Admission; 2] = [false, true].map(|stroke| message.admission_while_closing(stroke));
            assert_eq!(admitted, [idle, during_a_stroke], "{name}");
        }
    }
}

#[cfg(test)]
mod loupe_tests {
    use super::*;

    const MS: u64 = 1_000_000;

    fn loupe(finger: bool, classic: bool) -> layer_ui::ColorLoupe {
        layer_ui::ColorLoupe { finger, full: layer_render::ColorPickerOverlay {
            sample_color_only: false, center: [300.0, 166.0], sample: [300.0; 2], scale: 2.0, radius: layer_ui::LOUPE_RADIUS,
            classic, layer: false, original: [0.0, 0.0, 0.0, 1.0], candidate: [1.0; 4],
        } }
    }

    fn radii(canvas: &mut CanvasLoupe, from_ms: u64) -> Vec<f32> {
        let mut radii = Vec::new();
        for frame in 0.. {
            radii.push(canvas.frame((from_ms + frame * 8) * MS, false).map_or(0.0, |glass| glass.radius));
            if !canvas.is_moving() { return radii; }
            assert!(frame < 100, "the glass never comes to rest: {radii:?}");
        }
        radii
    }

    #[test]
    fn the_glass_springs_out_of_the_finger_and_ends_at_its_first_zero() {
        for finger in [true, false] {
            let target = loupe(finger, false);
            let mut canvas = CanvasLoupe { target: Some(target), ..Default::default() };
            let mut opening = canvas;
            let grown = radii(&mut opening, 0);
            let peak = grown.iter().copied().fold(0.0, f32::max);
            assert!((80.0..90.0).contains(&peak) && grown.last() == Some(&69.0), "{grown:?}");
            for at in (0..400).step_by(20) {
                let Some(glass) = canvas.frame(at * MS, false) else { assert_eq!(at, 0); continue };
                let still = if finger { [glass.center[0], glass.center[1] + glass.radius * 2.0] } else { glass.center };
                let expected = if finger { [300.0, 304.0] } else { [300.0, 166.0] };
                assert!((still[0] - expected[0]).abs().max((still[1] - expected[1]).abs()) < 0.001, "finger {finger}, {at} ms: {still:?}");
            }

            canvas = opening;
            canvas.target = None;
            assert_eq!(canvas.frame(1000 * MS, false), Some(target.full), "the glass keeps its last color as it closes");
            assert!(canvas.is_moving());
            for skipped in (80..400).step_by(20) {
                assert_eq!({ canvas }.frame((1000 + skipped) * MS, false), None, "{skipped} ms: a late frame never sees the glass bounce back");
            }
            let shrunk = radii(&mut canvas, 1000);
            assert!(shrunk.windows(2).all(|pair| pair[1] <= pair[0]) && shrunk.last() == Some(&0.0), "{shrunk:?}");
        }
    }

    #[test]
    fn a_new_hold_carries_on_from_the_size_and_speed_of_the_closing_glass() {
        let mut canvas = CanvasLoupe { target: Some(loupe(true, false)), ..Default::default() };
        radii(&mut canvas, 0);
        canvas.target = None;
        let before = [0, 20, 24].map(|at| canvas.frame((1000 + at) * MS, false).unwrap().radius);
        let mut moved = loupe(true, false);
        moved.full.center[0] += 200.0;
        canvas.target = Some(moved);
        let after = [24, 28].map(|at| canvas.frame((1000 + at) * MS, false).unwrap());
        assert_eq!((after[0].center[0], after[0].radius), (500.0, before[2]));
        let (speed, carried) = (before[2] - before[1], after[1].radius - after[0].radius);
        assert!(speed < -4.0 && (carried - speed).abs() < 1.0, "{speed} then {carried}");
        assert_eq!(radii(&mut canvas, 1032).last(), Some(&69.0));
    }

    #[test]
    fn a_moving_finger_does_not_restart_the_glass() {
        let grow = |drift: f32| {
            let mut canvas = CanvasLoupe::default();
            (0..40).map(|step| {
                let mut target = loupe(true, false);
                target.full.center[0] += drift * step as f32;
                canvas.target = Some(target);
                canvas.frame(step * 8 * MS, false).map(|glass| (glass.center[0] - drift * step as f32, glass.radius))
            }).collect::<Vec<_>>()
        };
        assert_eq!(grow(3.0), grow(0.0));
    }

    #[test]
    fn low_motion_and_the_pipette_show_and_hide_at_once() {
        for (classic, reduced) in [(true, false), (false, true)] {
            let mut canvas = CanvasLoupe { target: Some(loupe(false, classic)), ..Default::default() };
            assert_eq!(canvas.frame(0, reduced), canvas.target.map(|loupe| loupe.full));
            assert!(!canvas.is_moving());
            canvas.target = None;
            assert_eq!(canvas.frame(MS, reduced), None);
            assert!(!canvas.is_moving());
        }
    }
}
