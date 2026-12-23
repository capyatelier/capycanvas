pub use ctk_runtime::state::GesturePhase;
use layer_engine::PenEvent;
use layer_ui::proof_panel::ProofAction;
use layer_ui::{ContactPhase, PenDeviceInfo, PointerButton, UiAction, UiSnapshot};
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

#[derive(Debug, PartialEq, Eq)]
pub enum RecordingDelivery { Saved, Cancelled }

#[derive(Clone, Debug)]
pub struct CanvasTouch {
    pub id: u64, pub phase: ContactPhase, pub position_physical: [f32; 2], pub time: ctk_runtime::router::InputTimestamp,
    pub route: ctk_runtime::router::ContactRoute,
    pub gestures_only: bool,
    pub cancel_reason: layer_ui::TouchCancelReason,
}

impl CanvasTouch {
    pub(crate) fn sheet_edge<R: layer_render::CanvasRenderer>(&self, session: &mut layer_ui::UiSession<R>, viewport: [f32; 2]) -> Option<layer_ui::InputReply> {
        if self.gestures_only && self.phase == ContactPhase::Down { return None; }
        let revision = match self.route { ctk_runtime::router::ContactRoute::SingleGesture(revision) => Some(revision), ctk_runtime::router::ContactRoute::Direct => None };
        session.sheet_edge_touch(self.id, self.phase, self.position_physical, viewport, revision, self.time.event_ns).ok().flatten()
    }

    pub(crate) fn apply<R: layer_render::CanvasRenderer>(self, session: &mut layer_ui::UiSession<R>, viewport: [f32; 2], scale: f32)
        -> Result<layer_ui::InputReply, String> {
        use ctk_runtime::router::ContactRoute;
        let Self { id, phase, position_physical, time, route, gestures_only, cancel_reason } = self;
        let time_ns = time.event_ns;
        match route {
            ContactRoute::SingleGesture(revision) => {
                let admitted = phase != ContactPhase::Down || (!gestures_only && session.layout(viewport)
                    .edge_grab_at(position_physical.map(|p| p / scale), layer_ui::PointerKind::Touch, layer_ui::EdgeContact::Free, session.finger_drawing())
                    .is_some_and(|grab| grab.source_revision(session.edge_workspace_revision()) == revision));
                session.canvas_touch(id, phase, position_physical, viewport, admitted, gestures_only, time_ns, cancel_reason)
            }
            ContactRoute::Direct => session.canvas_touch(id, phase, position_physical, viewport, false, gestures_only, time_ns, cancel_reason),
        }
    }
}

pub(crate) fn scroll_canvas<R: layer_render::CanvasRenderer>(
    session: &mut layer_ui::UiSession<R>, scroll: ctk_runtime::router::ContentScroll, scale: f32,
) -> Result<layer_ui::UiChange, String> {
    use ctk_runtime::router::{ScrollDelta, ScrollPhase};
    if matches!(scroll.motion.phase, ScrollPhase::Momentum | ScrollPhase::MomentumEnd) {
        return Ok(layer_ui::UiChange::default());
    }
    let amount = match scroll.motion.delta {
        ScrollDelta::Value120(value120) => layer_ui::ScrollAmount::Detents(value120.map(|v| v as f32 / 120.0)),
        ScrollDelta::Pixels(pixels) => layer_ui::ScrollAmount::Pixels(pixels),
    };
    session.scroll(scroll.position_physical, amount.logical_pixels(), scale, scroll.modifiers.zoom_wheel(), scroll.modifiers.shift)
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
        time_ns: u64,
    },
    Pinch {
        phase: GesturePhase,
        origin_physical: [f32; 2],
        delta_physical: [f32; 2],
        scale: f32,
        rotation: f32,
    },
    Scroll(ctk_runtime::router::ContentScroll),
    CanvasGeometry { layout: Arc<ctk_runtime::state::ShellLayout> },
    Dispatch(UiAction, mpsc::Sender<Result<(), String>>),
    DispatchAsync {
        action: UiAction,
        seq: u64,
        accepted_ns: u64,
        palm_guarded: bool,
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
    GalleryArtworkCaptured {
        tab_id: u64,
        document_id: layer_core::PortableId,
        entry_key: u64,
        texture: Option<wgpu::Texture>,
    },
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
    WindowCloseRequested,
    RespondDocumentClose {
        id: u32,
        decision: layer_ui::CloseDecision,
        reply: Option<mpsc::Sender<Result<(), String>>>,
    },
    RespondWorkspaceCloseRecovery {
        discard: bool,
    },
    RespondSessionRecovery {
        serial: u64,
        choice: layer_ui::RestoreChoice,
    },
    Recovery(crate::owner::RecoveryReply),
    CancelRequest(u64),
    Chrome { event: layer_ui::ChromeEvent, facts: layer_ui::ChromeFacts, viewport: [f32; 2] },
    Key {
        key: ctk::KeyPress,
        pressed: bool,
        input_ns: u64,
        divider: Option<u32>,
    },
    ReleaseKeys,
    ShowDrawings,
    Blur,
    SelectDrawingTab(String),
    CloseDrawingTab(String),
    ReorderDrawingTab { id: String, before_id: Option<String> },
    DrawingTabOrderHistory { redo: bool },
    StrokeRecording,
    StrokeRecordingStaged(Result<Option<Vec<u8>>, String>),
    StrokeRecordingDelivered(Result<RecordingDelivery, String>),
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
