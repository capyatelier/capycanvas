#![cfg_attr(test, allow(unused_must_use))]
//! Shared transport facade for native hosts. No UI toolkit or surface ownership.
//! Call from one engine/render owner; platform callbacks enqueue owned batches.
mod base64;
pub mod brush_files;
#[cfg(not(target_arch="wasm32"))]
pub mod bubbles;
pub mod browser_memory;
pub mod clipboard;
#[cfg(not(target_arch="wasm32"))]
pub mod export;
pub mod psd_export;
pub mod export_worker;
pub mod svg_export;
mod svg_text;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod svg_import_proof_tests;
pub mod gallery;
pub mod gpu;
#[cfg(not(target_arch="wasm32"))]
pub mod handles;
#[cfg(not(target_arch="wasm32"))]
pub mod ffi;
#[cfg(not(target_arch="wasm32"))]
mod frame_rate;
#[cfg(not(target_arch="wasm32"))]
mod header;
#[cfg(not(target_arch="wasm32"))]
mod snapshot;
#[cfg(not(target_arch="wasm32"))]
mod model_update;
#[cfg(not(target_arch="wasm32"))]
pub use model_update::{ModelLayout, ModelUpdates};
#[cfg(not(target_arch="wasm32"))]
pub mod open;
pub mod device_fonts;
pub use device_fonts::{DeviceFonts, DeviceList};
pub mod font_store;
pub use font_store::FontStore;
pub mod papers;
pub use papers::PaperStore;
pub mod packaged_files;
pub use packaged_files::{PackagedFileError, PackagedFiles};
pub mod photo_reader;
pub mod preparation;
pub mod profiles;
pub use preparation::PreparationWake;
#[cfg(not(target_arch="wasm32"))]
pub mod scene;
pub mod crash_report;
pub mod delivery;
pub mod export_presets;
pub mod identity;
pub use identity::StorageIdentity;
pub use export_presets::ExportPresetStore;
pub mod saved_settings;
pub use saved_settings::SettingsStore;
pub mod recovery;
#[cfg(any(target_arch = "wasm32", test))]
pub mod browser_recovery;
#[cfg(target_arch="wasm32")]
pub use layer_web_store::raw_transport as browser_store_transport;
#[cfg(not(target_arch="wasm32"))]
pub mod session_recovery;
pub mod session_stores;
pub mod storage;
#[cfg(not(target_arch="wasm32"))]
pub mod tasks;
#[cfg(not(target_arch="wasm32"))]
pub mod tone;
#[cfg(not(target_arch="wasm32"))]
pub mod window;
#[cfg(not(target_arch="wasm32"))]
use layer_core::Point;
#[cfg(not(target_arch="wasm32"))]
use layer_engine::{PenEvent, PenPhase, SampleFlags, ToolKind};
#[cfg(not(target_arch="wasm32"))]
use layer_render::CanvasRenderer;
#[cfg(not(target_arch="wasm32"))]
use layer_ui::{ContactPhase, PointerButton, PointerKind, UiAction, UiInput, UiSession};
pub use gpu::{DeviceWatch, GpuContext, RendererOptions, UiColor, admit_adapter, request_device, unsupported_adapter};
pub use storage::StorageRoots;
#[cfg(not(target_arch="wasm32"))]
pub use frame_rate::CanvasFrameRate;
#[cfg(not(target_arch="wasm32"))]
pub use layer_render_wgpu::AttachedRenderer as Renderer;
#[cfg(not(target_arch="wasm32"))]
pub use snapshot::{SnapshotFields, extend_update};
#[cfg(not(target_arch="wasm32"))]
use serde::Deserialize;
#[cfg(not(target_arch="wasm32"))]
use serde_json::{Value, json};

pub fn frame_delay(demand: layer_render::FrameDemand) -> Option<std::time::Duration> {
    use layer_render::FrameDemand;
    match demand {
        FrameDemand::Animate | FrameDemand::Work => Some(std::time::Duration::ZERO),
        FrameDemand::WaitUntil(deadline) => {
            let remaining = deadline.saturating_duration_since(web_time::Instant::now());
            Some(std::time::Duration::from_millis(remaining.as_nanos().div_ceil(1_000_000).max(1) as u64))
        }
        FrameDemand::Wait => None,
    }
}

#[cfg(not(target_arch="wasm32"))]
pub fn finish_native_process() {
    layer_render_wgpu::stop_shader_compilers();
    session_stores::drain_native_work();
}

#[derive(Clone, PartialEq)]
#[cfg(not(target_arch="wasm32"))]
struct SnapshotKey {
    revision: u64,
    canvas_bars: [Option<layer_ui::CanvasBarPresentation>; 2],
    localization_generation: u64,
    command_search_revision: u64,
    logical: [f32; 2],
    pixel_scale: f32,
    chrome_hidden: bool,
    keep_zen_button: bool,
    navigation_cursor: Option<layer_ui::NavigationMode>,
    gpu_ready: bool,
    startup: layer_render_wgpu::StartupProgress,
    canvas_notice: Option<layer_ui::CanvasNotice>,
    launch: layer_ui::LaunchView,
    error: Option<String>,
}

/// Owned by the caller for this call. The camera revision is captured with the
/// samples, not looked up after they have waited in a platform work queue.
#[cfg(not(target_arch="wasm32"))]
pub struct PointerBatch<'a> {
    pub id: u64,
    pub tool: u8,
    pub button: u8,
    /// Records: x/y, pressure, projected XZ/YZ tilt radians, twist, distance, monotonic ns, phase.
    /// Phase 0 hover, 1 down, 2 move, 3 up, 4 cancel. Tool 0 pen, 1 mouse,
    /// 2 eraser, 3 touch. Pointer routing is decided by the shared core.
    pub records: &'a [f64],
    pub predicted: bool,
    pub view_revision: u64,
    pub device_flags: SampleFlags,
}

#[cfg(not(target_arch="wasm32"))]
impl PointerBatch<'_> {
    pub fn validate(&self, updates: &[u64], correction: bool) -> Result<(), &'static str> {
        if self.device_flags.0 & !(SampleFlags::UNCLASSIFIED.0 | SampleFlags::INDIRECT_POINTER.0 | SampleFlags::BARREL_TWIST.0) != 0
            || self.records.is_empty() || !self.records.len().is_multiple_of(9)
        {
            return Err("Invalid native pointer batch");
        }
        if (!updates.is_empty() && updates.len() != self.records.len() / 9 * 2)
            || updates.as_chunks::<2>().0.iter().any(|u| u[1] > 1 || (u[1] != 0 && u[0] == 0))
            || (correction && (self.predicted || updates.is_empty() || updates.as_chunks::<2>().0.iter().any(|u| u[0] == 0)))
            || (self.predicted && !updates.is_empty())
        {
            return Err("Invalid native input estimates");
        }
        Ok(())
    }
    pub fn contact_start(&self) -> Option<[f32; 2]> {
        let event = self.event(self.records.first_chunk::<9>()?, [0, 0], false, 0);
        (!self.predicted && event.phase == PenPhase::Down && event.is_finite())
            .then_some([event.surface_position.x, event.surface_position.y])
    }
    fn pointer_tool(&self) -> ToolKind {
        match self.tool {1 => ToolKind::Mouse, 2 => ToolKind::Eraser, 3 => ToolKind::Finger, _ => ToolKind::Pen}
    }
    fn event(&self, sample: &[f64; 9], update: [u64; 2], correction: bool, sequence: u64) -> PenEvent {
        let valid_phase = sample[8].is_finite() && (0. ..=4.).contains(&sample[8]) && sample[8].fract() == 0.;
        let phase = match if valid_phase {sample[8] as u8} else {4} {
            0 => PenPhase::Hover, 1 => PenPhase::Down, 2 => PenPhase::Move, 3 => PenPhase::Up, _ => PenPhase::Cancel,
        };
        PenEvent {
            device_id: self.id,
            sequence: if update[0] != 0 {update[0]} else {sequence},
            timestamp_ns: sample[7] as u64,
            view_revision: self.view_revision,
            surface_position: Point {x: sample[0] as f32, y: sample[1] as f32},
            pressure: if valid_phase && sample[7].is_finite() && sample[7] >= 0. {sample[2] as f32} else {f32::NAN},
            tilt_radians: [sample[3] as f32, sample[4] as f32],
            twist_radians: sample[5] as f32,
            distance: sample[6] as f32,
            phase,
            tool: self.pointer_tool(),
            flags: SampleFlags(SampleFlags::PRIMARY.0
                | if correction {SampleFlags::CORRECTION.0} else {0}
                | if update[1] != 0 {SampleFlags::ESTIMATED.0} else {0}
                | if self.predicted {SampleFlags::PREDICTED.0} else {0}
                | self.device_flags.0),
        }
    }
}

#[cfg(not(target_arch="wasm32"))]
pub struct NativeHost {
    pub canvas_frame_rate: std::sync::Arc<CanvasFrameRate>,
    pub display_period: Option<u64>,
    pub session: Box<UiSession<Renderer>>,
    /// Number of drawings owned by the window, for shared header geometry.
    pub document_count: usize,
    /// Configure before publishing UI; hosts tag these preview values to match.
    pub ui_color: UiColor,
    pub logical: [f32; 2],
    pub dirty: bool,
    pub finger_dpi: f32,
    preparation:PreparationWake,
    device_failure: Option<gpu::FailureWake>,
    pub chrome_hidden: bool,
    keep_zen_button: bool,
    pub error: Option<String>,
    pub sequence: u64,
    pub startup: layer_render_wgpu::StartupProgress,
    chrome_ready: bool,
    pub(crate) document_close_prepared: bool,
    poisoned: Option<String>,
    pub proof: layer_ui::proof_workflow::ProofView,
    last_pen: Option<PenEvent>,
    paint_start_sequence: u64,
    last_snapshot: Option<SnapshotKey>,
    model_updates: ModelUpdates,
    model_layout: ModelLayout,
    panel_vectors: std::cell::RefCell<layer_ui::PanelVectorCache>,
    pixel_scale: f32,
    last_workspace_model_revision: Option<u64>,
    last_workspace_content_revision: Option<u64>,
    last_camera_revision: Option<u64>,
    last_color_preview: Option<(Vec<u8>, Value)>,
    document_view_revision: u64,
    service_changes: u32,
    header_drag: Option<layer_ui::HeaderDrag>,
    preview_clock: std::time::Instant,
    filter_preview_image: Option<layer_render::FilterPreviewImage>,
    catalog: Box<layer_ui::UiCatalog>,
    localization_generation: u64,
    thumbnails: layer_ui::ThumbnailRequests,
    warm: window::WarmTabs,
    navigator_shown: bool,
}

#[cfg(not(target_arch="wasm32"))]
pub fn contain<O: AsMut<NativeHost>, T>(owner: &mut O, work: impl FnOnce(&mut O) -> Result<T, String>) -> Result<T, String> {
    if let Some(cause) = owner.as_mut().poisoned() {
        return Err(cause.to_owned());
    }
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&mut *owner)))
        .unwrap_or_else(|payload| Err(owner.as_mut().poison(&*payload)))
}

#[cfg(not(target_arch="wasm32"))]
pub fn panic_diagnostic(payload: &(dyn std::any::Any + Send)) -> String {
    format!("Native operation panicked: {}", layer_render_wgpu::panic_message(payload))
}

#[cfg(not(target_arch="wasm32"))]
impl AsMut<NativeHost> for NativeHost {
    fn as_mut(&mut self) -> &mut NativeHost { self }
}
#[cfg(not(target_arch="wasm32"))]
impl NativeHost {
    pub fn poisoned(&self) -> Option<&str> { self.poisoned.as_deref() }
    pub fn poison(&mut self, payload: &(dyn std::any::Any + Send)) -> String {
        self.poisoned.get_or_insert_with(|| panic_diagnostic(payload)).clone()
    }
    fn require_document_owner(&self) -> Result<(), String> {
        if self.document_close_prepared {
            return Err(layer_ui::DocumentTransportRefusal::ChangeInProgress.message(self.session.localization()).to_string());
        }
        Ok(())
    }
    pub fn document_close_prepared(&self) -> bool { self.document_close_prepared }
    pub fn replace_renderer(&mut self, renderer: Renderer) -> Result<Renderer, String> {
        self.replace_renderer_with(renderer, |_| Ok(())).map(|(retired, ())| retired)
    }
    pub fn replace_renderer_with<T>(&mut self, renderer: Renderer, prepare: impl FnOnce(&mut Self) -> Result<T, String>) -> Result<(Renderer, T), String> {
        self.require_document_owner()?;
        let previous = self.session.state().revision;
        let (retired, change) = self.session.replace_renderer(renderer)?;
        let device = self.session.engine().backend().0.as_ref().map(|gpu| gpu.device());
        self.warm.retain(|_, gpu| device == Some(gpu.device()));
        self.chrome_ready = false;
        self.preparation.retire();
        self.install_preparation_wake();
        self.apply_change(previous, change);
        let prepared = prepare(self)?;
        if self.session.engine().backend().0.is_some() {self.prepare_canvas_startup()?;}
        Ok((retired, prepared))
    }

    pub fn release_gpu(&mut self) -> Renderer {
        self.warm.retain(|_, _| false);
        self.device_failure = None;
        Renderer(self.session.renderer_mut().0.take())
    }
    pub fn watch_device(&mut self, watch: &DeviceWatch) {
        self.device_failure = None;
        self.device_failure = Some(watch.wake_on_failure(self.preparation.signal()));
    }

    pub fn set_wake(&mut self,wake:std::sync::Arc<dyn Fn()+Send+Sync>) {
        self.preparation.set_notify(wake);self.install_preparation_wake();
    }
    pub fn wake_callback(&self)->std::sync::Arc<dyn Fn()+Send+Sync> {self.preparation.signal()}
    fn install_preparation_wake(&mut self) {
        if let Some(renderer)=self.session.renderer_mut().0.as_mut() {self.preparation.install(renderer);}
        else {self.preparation.retire();}
    }
    pub fn poll_preparation(&mut self)->layer_render::FrameDemand {
        self.session.poll_completed_stroke();
        if self.preparation.take() {
            self.warm.retain(|_, gpu| gpu.keeps_warm());
            if !self.startup.complete && let Some(Ok(progress)) = self.session.renderer_mut().0.as_mut().map(|gpu| gpu.poll_startup()) {
                self.dirty |= progress != self.startup;
            }
        }
        self.frame_demand()
    }
    /// Only demand this host can serve: the session frames once the canvas is
    /// ready, so until then the renderer's own work and wakes drive frames.
    pub fn frame_demand(&self)->layer_render::FrameDemand {
        use layer_render::CanvasRenderer;
        if self.dirty {layer_render::FrameDemand::Work}
        else if self.startup.canvas_ready {self.session.frame_demand()}
        else {self.session.engine().backend().next_frame()}
    }
    pub fn close_wake(&mut self) {self.preparation.close();}

    fn prepare_ui_previews(&mut self) -> Result<(), String> {
        let rendition = self.session.engine().document().composition().color.depth.is_float()
            .then(|| self.session.effective_sdr_rendition());
        if let Some(gpu) = self.session.renderer_mut().0.as_mut() {
            gpu.set_ui_rendition(rendition).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    /// Native adapters transfer only metadata and the completed packed atlas.
    pub fn poll_filter_previews(
        &mut self,
        filters: Vec<std::sync::Arc<str>>,
        cache: layer_ui::FilterPreviewCache,
    ) -> Result<layer_ui::FilterPreviewUpdate, String> {
        self.prepare_ui_previews()?;
        let ready = self.session.engine().backend().0.is_some();
        self.session.poll_filter_previews(
            self.preview_clock.elapsed().as_nanos().min(u64::MAX as u128) as u64,
            if ready { filters } else { Vec::new() },
            cache,
        )
    }
    pub fn take_filter_preview_image(&mut self) -> Option<layer_render::FilterPreviewImage> {
        self.filter_preview_image.take()
    }
    pub fn toolbar_stamp(&mut self, context: Option<layer_ui::ToolbarContext>, known_request: Option<u64>) -> Result<Option<layer_ui::BrushStamp>, String> {
        let context = context.unwrap_or_else(|| self.session.state().toolbar_context());
        self.session.toolbar_stamp(context, known_request)
    }
    pub fn launch(platform: layer_ui::Platform, saved: &str, preferred_tags: &[&str]) -> Result<Self, String> {
        Self::launch_localized(platform, saved, layer_ui::launch_localization(saved, preferred_tags))
    }
    pub fn launch_localized(platform: layer_ui::Platform, saved: &str, localization: std::sync::Arc<layer_ui::Localizer>) -> Result<Self, String> {
        Self::launch_on_screen(platform, saved, localization, None)
    }
    pub fn launch_on_screen(platform: layer_ui::Platform, saved: &str, localization: std::sync::Arc<layer_ui::Localizer>, screen: Option<layer_ui::ScreenInfo>) -> Result<Self, String> {
        let settings = layer_ui::Settings::restore_for(platform, saved, &localization);
        let paper = papers::PreparedPaper { texture: settings.new_document.paper(), identity: None, warning: None };
        Self::launch_prepared(platform, settings, localization, paper, screen)
    }
    pub fn launch_prepared(platform: layer_ui::Platform, settings: layer_ui::Settings, localization: std::sync::Arc<layer_ui::Localizer>,
        paper: papers::PreparedPaper, screen: Option<layer_ui::ScreenInfo>) -> Result<Self, String> {
        let mut session = UiSession::blank_with_settings(Renderer::default(), [1, 1], platform, localization, settings, screen)?;
        let papered = paper.apply(&mut session);
        let mut host = Self::from_session(Box::new(session));
        host.publish_change(papered);
        Ok(host)
    }
    pub fn bootstrap_view(&self) -> layer_ui::BootstrapView {
        layer_ui::launch_bootstrap_view(self.session.localization(), self.session.state().settings.zen_icon)
    }
    pub fn set_device_class(&mut self, device: layer_ui::DeviceClass) {
        let change = self.session.set_device_class(device);
        self.publish_change(change);
        self.invalidate_snapshot();
    }
    pub fn localization_generation(&self) -> u64 {
        self.localization_generation
    }
    pub fn set_localization(&mut self, localization: std::sync::Arc<layer_ui::Localizer>) -> bool {
        if !self.session.set_localization(localization) {
            return false;
        }
        *self.catalog = layer_ui::ui_catalog_localized(self.session.localization());
        self.localization_generation = self.localization_generation.saturating_add(1);
        self.reset_model_publication();
        true
    }
    pub fn reset_model_publication(&mut self) {
        self.last_snapshot = None;
        self.model_updates = ModelUpdates::default();
        self.last_workspace_model_revision = None;
        self.last_workspace_content_revision = None;
    }
    pub fn new(platform: layer_ui::Platform) -> Result<Self, String> {
        window::prepare_cleanup()?;
        Self::new_localized(platform, layer_ui::Localizer::shared(layer_ui::UiLanguage::English))
    }
    pub fn new_localized(
        platform: layer_ui::Platform,
        localization: std::sync::Arc<layer_ui::Localizer>,
    ) -> Result<Self, String> {
        let session = UiSession::blank_localized(Renderer::default(), [1, 1], platform, localization).map(Box::new)?;
        Ok(Self::from_session(session))
    }
    fn from_session(session: Box<UiSession<Renderer>>) -> Self {
        let catalog = Box::new(layer_ui::ui_catalog_localized(session.localization()));
        Self {
            canvas_frame_rate: std::sync::Arc::new(CanvasFrameRate::default()),
            display_period: None,
            session,
            ui_color: UiColor::Mapped,
            logical: [1.0, 1.0],
            dirty:true,
            finger_dpi: 0.,
            preparation:PreparationWake::default(),
            device_failure: None,
            chrome_hidden: false,
            keep_zen_button: false,
            error: None,
            sequence: 0,
            proof: Default::default(),
            // Eager hosts are ready on GPU attachment; staged hosts reset this.
            startup: layer_render_wgpu::StartupProgress::COMPLETE,
            chrome_ready: false,
            document_close_prepared: false,
            poisoned: None,
            last_pen: None,
            paint_start_sequence: 0,
            last_snapshot: None,
            model_updates: ModelUpdates::default(),
            model_layout: ModelLayout::Inline,
            panel_vectors: Default::default(),
            pixel_scale: 1.,
            last_workspace_model_revision: None,
            last_workspace_content_revision: None,
            last_camera_revision: None,
            last_color_preview: None,
            document_count: 1,
            document_view_revision: 0,
            service_changes: 0,
            header_drag: None,
            preview_clock: std::time::Instant::now(),
            filter_preview_image: None,
            catalog,
            localization_generation: 0,
            thumbnails: Default::default(),
            warm: Default::default(),
            navigator_shown: false,
        }
    }
    /// Regions changed since the platform service last observed accepted input.
    /// Independent of snapshot publication, so taking a UI update cannot erase
    /// a pending persistence observation. Call only from the exclusive owner.
    pub fn take_service_changes(&mut self) -> u32 {
        std::mem::take(&mut self.service_changes)
    }
    pub fn renderer_options(&self) -> RendererOptions {
        RendererOptions {
            ui_color: self.ui_color,
        }
    }
    /// Republish host-owned service state without changing the shared document.
    pub fn invalidate_snapshot(&mut self) {
        self.last_snapshot = None;
    }
    /// Invalidate host input and snapshot caches after shared document adoption.
    pub fn document_adopted(&mut self) {
        self.chrome_ready = false;
        self.install_preparation_wake();
        self.header_drag = None;
        self.last_pen = None;
        self.last_snapshot = None;
        self.last_camera_revision = None;
        self.document_view_revision = self.session.state().camera.revision;
        self.dirty = true;
    }
    pub fn resize(&mut self, width: u32, height: u32, density: f32) -> Result<(), String> {
        if width == 0 || height == 0 || !density.is_finite() || density <= 0.0 {
            return Err("Invalid native surface dimensions".into());
        }
        let logical = [width as f32 / density, height as f32 / density];
        if self.logical != logical {
            self.header_drag = None;
        }
        self.logical = logical;
        self.pixel_scale = density;
        let resized = self.session.set_viewport(self.logical, [width, height])?;
        self.publish_change(resized);
        self.dirty = true;
        Ok(())
    }
    fn prepare_canvas_startup(&mut self)->Result<(),String> {
        let engine = self.session.engine();
        let gpu = engine
            .backend()
            .0
            .as_ref()
            .ok_or("Missing native renderer")?;
        let transform = engine.transform_preview().is_some();
        if gpu.startup_needs_update(engine.document(), engine.brush(), transform) {
            let (document, brush) = (engine.document().clone(), engine.brush().clone());
            self.session
                .renderer_mut()
                .0
                .as_mut()
                .unwrap()
                .prepare_startup(&document, &brush, transform)
                .map_err(|e| e.to_string())?;
        }
        self.startup = self
            .session
            .renderer_mut()
            .0
            .as_mut()
            .unwrap()
            .poll_startup()
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    pub fn prepare_canvas_frame(&mut self,now:u64,presentation:u64,has_presented:bool)->Result<(),String> {
        self.dirty=false;
        self.prepare_canvas_capture(now,presentation,has_presented)
    }
    pub fn prepare_canvas_capture(&mut self,now:u64,presentation:u64,has_presented:bool)->Result<(),String> {
        self.prepare_canvas_startup()?;
        let presentable=self.session.engine().backend().0.as_ref().is_some_and(|gpu|gpu.has_presentable_frame());
        if self.startup.canvas_ready && (has_presented || !presentable) {
            let previous=self.session.state().revision;
            self.session.set_display_period(self.display_period);
            let change=self.session.frame(now,presentation)?.merged(self.session.poll_document_close());
            if let Some(id) = change.cancel_finger && self.last_pen.is_some_and(|p| p.tool == ToolKind::Finger && p.device_id == id) {
                self.last_pen = None;
            }
            self.apply_change(previous,change);
        }
        Ok(())
    }
    pub fn dispatch(&mut self, action: UiAction) -> Result<(), String> {self.dispatch_with(action,UiSession::dispatch)}
    pub fn dispatch_user_action(&mut self,action:UiAction)->Result<(),String> {self.dispatch_with(action,UiSession::dispatch_user_action)}
    fn dispatch_with(&mut self,action:UiAction,dispatch:impl FnOnce(&mut UiSession<Renderer>,UiAction)->Result<layer_ui::UiChange,String>)->Result<(),String> {
        if !action.is_host_report() { self.require_document_owner()?; }
        if matches!(action, UiAction::RestoreWorkspace { .. }) {
            self.header_drag = None;
        }
        let previous = self.session.state().revision;
        let change = dispatch(&mut self.session,action)?.merged(self.session.poll_document_close());
        self.apply_change(previous, change);
        Ok(())
    }

    pub fn layer_thumbnail_wait_ms(&self) -> u64 {
        if self.startup.canvas_ready
            && self.session.background_readback_idle()
            && !self.session.engine().has_scene_preview()
        {
            0
        } else {
            50
        }
    }

    /// Idle-time layer thumbnails with owned pixels, also used by JSON adapters.
    /// Native binary bridges can keep pixel arrays out of their metadata format.
    pub fn layer_thumbnails(
        &mut self,
        requests: impl IntoIterator<Item = (u64, u64)>,
    ) -> Result<(Vec<u64>, Vec<layer_render::ReadbackImage>), String> {
        self.prepare_ui_previews()?;
        let retry = self.thumbnails.retry(&self.session);
        let mut accepted = Vec::new();
        if self.startup.canvas_ready
            && self.session.background_readback_idle()
            && !self.session.engine().has_scene_preview()
            && self.session.engine().backend().0.as_ref().is_some_and(|gpu| gpu.ui_readback_ready())
        {
            let requests = requests.into_iter().map(|(request, target)| layer_render::ThumbnailTarget::from_wire_id(target)
                .map(|target| (request, target, false)).ok_or("Invalid thumbnail identity"));
            for next in retry.map(|(request, target)| Ok((request, target, true))).into_iter().chain(requests).take(1) {
                let (request, target, retry) = next?;
                // Match GTK's bounded cold-photo work. The UI retries requests
                // that are not yet accepted, leaving input/frame opportunities
                // between batches instead of scanning an entire photo here.
                let prepared = self.session.renderer_mut().0.as_mut().unwrap().prepare_thumbnail_batch(target);
                let submitted = match prepared {
                    Ok(layer_render_wgpu::ThumbnailBatch::Ready) => self.session.renderer_mut().request_thumbnail(request, target).map(|()| true),
                    Ok(_) => continue,
                    Err(error) => Err(error),
                };
                match submitted {
                    Ok(_) => {
                        if !retry { accepted.push(request); }
                        self.thumbnails.submitted(request, target, retry);
                    }
                    Err(error) if layer_render_wgpu::WgpuRasterizer::is_renderer_unavailable(&error)
                        || self.session.engine().backend().0.as_ref().is_some_and(|gpu| gpu.is_device_lost()) =>
                    {
                        return Err(error.to_string());
                    }
                    Err(error) if retry => self.thumbnails.refused(&self.session, matches!(error, layer_render_wgpu::GpuRasterError::ThumbnailUnavailable(_))),
                    Err(layer_render_wgpu::GpuRasterError::ThumbnailUnavailable(_)) => (),
                    Err(_) => accepted.push(request),
                }
            }
        }
        let mut images = Vec::new();
        while let Some(image) = self.session.renderer_mut().take_thumbnail() {
            let image = image.map_err(|e| e.to_string())?;
            self.thumbnails.completed(image.request_id);
            images.push(image);
        }
        Ok((accepted, images))
    }
    pub fn publish_change(&mut self, change: layer_ui::UiChange) {
        self.service_changes |= change.regions;
        self.dirty |= change.needs_present();
    }
    /// Camera motion changes the core revision without changing the workspace
    /// models. Only acknowledge it if no unpublished structural change precedes
    /// it; otherwise the next snapshot must still include that pending change.
    pub fn apply_change(&mut self, previous: u64, change: layer_ui::UiChange) {
        self.publish_change(change);
        if change.regions == layer_ui::regions::CAMERA
            && let Some(key) = &mut self.last_snapshot
            && key.revision == previous
        {
            key.revision = change.revision;
        }
    }
    pub fn input(&mut self, input: UiInput) -> Result<layer_ui::InputReply, String> {
        if self.document_close_prepared {
            return Ok(layer_ui::InputReply {change:layer_ui::UiChange {revision:self.session.state().revision,..Default::default()},
                handled:true,chrome_hidden:self.chrome_hidden,keep_zen_button:self.keep_zen_button,pan_cursor:self.session.navigation_mode()==Some(layer_ui::NavigationMode::Pan),navigation_cursor:self.session.navigation_mode(),..Default::default()});
        }
        if matches!(input, UiInput::Blur) {
            self.header_drag = None;
        }
        let previous = self.session.state().revision;
        let reply = self.session.input(input)?;
        self.chrome_hidden = reply.chrome_hidden;
        self.keep_zen_button = reply.keep_zen_button;
        self.apply_change(previous, reply.change);
        if reply.cancel_paint {
            if reply.paint_cancelled {
                if self.last_pen.is_some_and(|p| p.tool == ToolKind::Finger) {
                    self.last_pen = None;
                }
            } else {
                self.cancel_pen()?;
            }
        }
        Ok(reply)
    }
    pub fn scroll(
        &mut self,
        anchor: [f32; 2],
        delta: [f32; 2],
        density: f32,
        zoom: bool,
        horizontal: bool,
    ) -> Result<(), String> {
        if self.document_close_prepared { return Ok(()); }
        let previous = self.session.state().revision;
        let change = self
            .session
            .scroll(anchor, delta, density, zoom, horizontal)?;
        self.apply_change(previous, change);
        Ok(())
    }
    pub fn gesture(&mut self, anchor: [f32; 2], scale: f32, rotation: f32, began: bool) -> Result<(), String> {
        if !anchor
            .into_iter()
            .chain([scale, rotation])
            .all(f32::is_finite)
            || scale <= 0.0
        {
            return Err("Invalid native gesture".into());
        }
        if self.document_close_prepared { return Ok(()); }
        let previous = self.session.state().revision;
        if began { self.session.begin_view_gesture(); }
        let change = self.session.multi_touch_gesture(anchor, anchor, scale, rotation)?;
        self.apply_change(previous, change);
        Ok(())
    }
    fn cancel_pen(&mut self) -> Result<(), String> {
        if let Some(mut event) = self.last_pen.take() {
            event.phase = PenPhase::Cancel;
            self.sequence += 1;
            event.sequence = self.sequence;
            self.enqueue(event);
        }
        Ok(())
    }
    fn enqueue(&mut self, event: PenEvent) {
        self.session.pen(event);
        self.dirty = true;
    }

    pub fn accepts_pointer_input(&self, view_revision: u64, id: u64) -> bool {
        (view_revision >= self.document_view_revision || self.session.carries_switch_contact(id))
            && !self.session.state().document_file.close_ready
    }
    /// Latest admitted real paint contact, before a frame consumes its input.
    /// Surface hosts can prepare low-latency presentation before issuing ink.
    pub fn paint_start_sequence(&self) -> u64 {
        self.paint_start_sequence
    }
    pub fn pointer_batch(&mut self, batch: PointerBatch<'_>) -> Result<(), String> {
        self.pointer_batch_updates(batch, &[], false)
    }
    /// Optional pairs per sample: contact-local estimate token and whether
    /// further corrections are expected (0/1). Corrections bypass UI routing
    /// and pointer ownership: they refer to previously admitted paint only.
    pub fn pointer_batch_updates(
        &mut self,
        batch: PointerBatch<'_>,
        updates: &[u64],
        correction: bool,
    ) -> Result<(), String> {
        let PointerBatch {
            id,
            button,
            records,
            predicted,
            view_revision,
            ..
        } = batch;
        if !self.accepts_pointer_input(view_revision, id) {return Ok(());}
        if let Err(error) = batch.validate(updates, correction) {
            if !predicted && !correction {self.cancel_pointer(id, batch.pointer_tool())?;}
            return Err(error.into());
        }
        for (index, sample) in records.as_chunks::<9>().0.iter().enumerate() {
            let update: [u64; 2] = updates.get(index * 2..index * 2 + 2).unwrap_or(&[0, 0]).try_into().unwrap();
            let event = batch.event(sample, update, correction, self.sequence + 1);
            if correction {
                // Corrections refer to previously admitted sample tokens and never
                // enter UI pointer ownership or replace the current cursor.
                if let Some(event)=self.session.filter_pen(event) {
                    self.sequence += 1;
                    self.deliver(event);
                }
                continue;
            }
            self.pointer_event_inner(
                event,
                match button {
                    0 => PointerButton::Primary,
                    1 => PointerButton::Pan,
                    _ => PointerButton::Other,
                },
                update[0] != 0,
            )?;
        }
        Ok(())
    }
    fn cancel_pointer(&mut self, id:u64,tool:ToolKind) -> Result<(),String> {
        if let Some(event)=self.session.take_pen_cancel(id,tool) {self.pointer_event_inner(event,PointerButton::Primary,false)?;}
        Ok(())
    }
    /// Route a validated typed platform sample through shared input policy.
    /// Capture-time coordinates, axes, timestamps and flags remain unchanged.
    /// The host assigns engine sequence numbers, including inserted cancellations.
    pub fn pointer_event(&mut self, event: PenEvent, button: PointerButton) -> Result<(), String> {
        if !self.accepts_pointer_input(event.view_revision, event.device_id) {
            return Ok(());
        }
        self.pointer_event_inner(event, button, false)
    }
    pub fn suspend_renderer(&mut self) -> Result<(), String> {
        self.warm.retain(|_, _| false);
        self.last_pen = None;
        let previous = self.session.state().revision;
        let change = self.session.suspend_renderer()?;
        self.apply_change(previous, change);
        self.startup = Default::default();
        Ok(())
    }
    fn pointer_event_inner(
        &mut self,
        mut event: PenEvent,
        button: PointerButton,
        preserve_token: bool,
    ) -> Result<(), String> {
        let Some(physical) = self.session.filter_pen_contact(event) else { return Ok(()); };
        event = self.session.stroke_sample(physical);
        let id = event.device_id;
        let phase = event.phase;
        let predicted = event.flags.0 & SampleFlags::PREDICTED.0 != 0;
        let touch = event.tool == ToolKind::Finger;
        let contact = match phase {
            PenPhase::Hover => None,
            PenPhase::Down => Some(ContactPhase::Down),
            PenPhase::Move => Some(ContactPhase::Move),
            PenPhase::Up => Some(ContactPhase::Up),
            PenPhase::Cancel => Some(ContactPhase::Cancel),
        };
        let paint = if predicted {
            self.last_pen.is_some_and(|p| p.device_id == id) && !touch
        } else if let Some(phase) = contact {
            self.input(UiInput::Pointer {
                id,
                phase,
                kind: if touch {
                    PointerKind::Touch
                } else if event.tool == ToolKind::Mouse {
                    PointerKind::Mouse
                } else {
                    PointerKind::Pen
                },
                button,
                position: [event.surface_position.x, event.surface_position.y],
                time_ns: event.timestamp_ns,
            })?
            .paint
        } else {
            false
        };
        if touch && !predicted && phase == PenPhase::Down {
            self.session.set_finger_display_dpi(self.finger_dpi);
            if physical.flags.contains(SampleFlags::INDIRECT_POINTER) { self.session.decline_indirect_finger_hold(id); }
        }
        if !preserve_token {
            event.sequence = self.sequence + 1;
        }
        if !touch && !predicted {
            self.session.cursor_input(Some(PenEvent { phase: physical.phase, ..event }));
            self.dirty = true;
        }
        if paint && (self.session.engine().backend().0.is_some() || self.session.rendering_suspended()) {
            self.sequence += 1;
            self.deliver(event);
        }
        Ok(())
    }
    fn deliver(&mut self, event: PenEvent) {
        self.enqueue(event);
        if event.flags.contains(SampleFlags::PREDICTED) || event.flags.contains(SampleFlags::CORRECTION) {
            return;
        }
        if event.phase == PenPhase::Down {
            self.paint_start_sequence = event.sequence;
        }
        self.last_pen = if matches!(event.phase, PenPhase::Up | PenPhase::Cancel) {
            None
        } else {
            Some(event)
        };
    }
    fn export_validation(&self, recipe: &layer_ui::ExportRecipe) -> Result<(), layer_ui::ColorFeatureError> {
        recipe.validate()?;
        let document = self.session.engine().document();
        recipe.output_extent(document.composition().size)?;
        Ok(())
    }
    fn palette_panel(&self, query: &str) -> layer_ui::PalettePanelView {
        let state = self.session.state();
        let colors = state.display_colors();
        layer_ui::PalettePanelView::new(colors, &state.color_library, query,
            |color| self.swatch_preview(colors, color), self.session.localization())
    }
    pub fn query(&mut self, query: Value) -> Result<Value, String> {
        #[derive(Deserialize)]
        #[serde(rename_all = "snake_case")]
        enum StrokeRecordingAction {
            Start,
            Stop,
            Saved,
        }
        #[derive(Deserialize)]
        #[serde(tag = "type", rename_all = "snake_case")]
        enum Query {
            Bubbles,
            BubbleMotion { #[serde(default)] now_ns: u64, #[serde(default)] reduced: bool },
            BubbleHit { id: u32, x: f32, y: f32 },
            BubbleGrab { grab: layer_ui::BubbleGrab, held: bool },
            CanTakeBubble { grab: layer_ui::BubbleGrab, position: [f32; 2], viewport: [f32; 2] },
            BubbleStamp { #[serde(default)] known_request: Option<u64> },
            BubbleWheelColor,
            ToolbarStamp { context: layer_ui::ToolbarContext, #[serde(default)] known_request: Option<u64> },
            ImageLayerDrop { target: u64, fraction: f32 },
            DocumentColor,
            Requests,
            ProofPanel { action: Option<layer_ui::proof_panel::ProofAction> },
            ProofForm,
            ProofCopy,
            ProofStatus,
            BeginExportDialog { id: u32, presets: Vec<u8>, capabilities: layer_ui::ExportDialogCapabilities },
            ExportDialogAction { id: u32, action: Box<layer_ui::ExportDialogAction> },
            ExportDialogView { id: u32 },
            ExportDialogProfile { id: u32, index: usize },
            ProfileChannels { profile: layer_core::color::ColorProfile },
            ExportDialogProfiles { id: u32 },
            ExportDialogPrintProfile { id: u32 },
            ExportDialogSource { id: u32 },
            ExportDialogRecipe { id: u32 },
            ExportDialogLibrary { id: u32 },
            ExportDialogRememberWrite { id: u32 },
            ExportDialogPresetWrite { id: u32, operation: layer_ui::ExportDialogPresetOperation },
            ExportForm,
            ExportValidate { recipe: layer_ui::ExportRecipe },
            ExportValidation { recipe: layer_ui::ExportRecipe },
            ExportDraft { recipe: layer_ui::ExportRecipe, action: layer_ui::ExportDraftAction },
            Header { request: header::HeaderRequest },
            Catalog,
            NativeCaption { caption: layer_ui::NativeCaption },
            DocumentDeliveryMessage { message: layer_ui::DocumentDeliveryMessage },
            FileOpenFailure { name: String },
            ProfileEntriesCopy { entries: Vec<layer_ui::profile_library::ProfileEntry> },
            ProfileLibraryMatches { entry: layer_ui::profile_library::ProfileEntry, query: String },
            WorkspaceNameValidation { name: String },
            ProfileNameCopy { name: Option<String> },
            SourceDialogContext { id: u32 },
            SourceDialogProfile { id: u32 },
            SourceProfileCopy { name: Option<String>, assumed: bool },
            RasterizeDetails,
            ExportProfileNameCopy { name: String },
            ColorFeatureErrorCopy { reason: layer_ui::ColorFeatureError, profile: Option<bool>, proof: Option<bool> },
            ExportPresetCopy { names: Vec<String> },
            ExportMetadataCopy { format: layer_ui::ExportFormat, keep: layer_ui::MetadataKeep },
            ExportProfileCaptionsCopy { captions: Vec<layer_ui::ExportProfileCaption> },
            ApplicationMenu {
                menu: layer_ui::ApplicationMenu,
            },
            ApplicationMenuHover {
                open: Option<layer_ui::ApplicationMenu>,
                hovered: layer_ui::ApplicationMenu,
            },
            ApplicationLink {
                link: layer_ui::ApplicationLink,
            },
            RendererStats,
            CommandReason { command: layer_ui::CommandId },
            FilterPreviews {
                filters: Vec<std::sync::Arc<str>>,
                #[serde(default)]
                cache: layer_ui::FilterPreviewCache,
            },
            ActionTooltip {
                label: String,
                action: UiAction,
            },
            SelectionMenu {kind:layer_ui::SelectionMenu},
            CanvasBarMenu {
                context: layer_ui::CanvasBarContext,
                shown: usize,
            },
            CanvasBarChoiceMenu {
                context: layer_ui::CanvasBarContext,
                id: String,
            },
            ZoomMenu,
            LayerMenu {
                id: u64,
                mask: bool,
            },
            LayerBlendMenu {
                id: u64,
            },
            PaletteMenu {
                target: layer_ui::PaletteMenuTarget,
            },
            PalettePanel { query: String },
            SwatchSheet {
                query: String,
                current: layer_core::color::RgbColor,
            },
            StrokeRecording {
                #[serde(default)]
                action: Option<StrokeRecordingAction>,
            },
            RevealPanel {
                panel: layer_ui::Panel,
            },
            PaletteReorderPreview {
                palette: u64,
                id: u64,
                slot: usize,
            },
            PaletteAction {
                action: layer_ui::ColorLibraryAction,
                #[serde(default)]
                dry_run: bool,
            },
            LayerDrop {
                epoch: u64,
                id: u64,
                target: u64,
                fraction: f32,
                #[serde(default)]
                surface: layer_ui::LayerDropSurface,
            },
            LayerThumbnails {
                requests: Vec<(u64, u64)>,
            },
            Context {
                target: layer_ui::ContextTarget,
            },
            PanelHandleTarget {
                item: layer_ui::DockItem,
            },
            WorkspaceDragPreview {
                position: [f32; 2],
                tabs: Vec<layer_ui::TabHit>,
                item: layer_ui::DockItem,
            },
            Drop {
                position: [f32; 2],
                tabs: Vec<layer_ui::TabHit>,
                item: layer_ui::DockItem,
            },
            Drawer { #[serde(flatten)] query: layer_ui::DrawerFrameQuery },
            DrawerMeasure { column: Option<u32>, #[serde(default)] tiles: Vec<layer_ui::DrawerTileMeasurement> },
            LayerDrawerSizing { measurement: layer_ui::PanelScrollMeasurement, properties_height: f32, column: Option<u32> },
            CommandSearchPlacement { visible: Option<layer_ui::Bounds> },
            DialogPresentation { role: layer_ui::DialogRole, visible: layer_ui::Bounds },
            DialogBounds { role: layer_ui::DialogRole, visible: layer_ui::Bounds, measured: [f32; 2] },
            PreferencesLayout { width: f32, minimum: [f32; 2] },
            ToolPanel { panel: layer_ui::Panel, anchor: Option<layer_ui::DrawerAnchor> },
            DrawerToolbar {
                panel: layer_ui::Panel,
                width: f32,
                height: f32,
            },
            Navigator {
                viewport: [f32; 2],
            },
        }
        let result = match serde_json::from_value(query).map_err(|e| e.to_string())? {
            Query::Header { request } => self.header_request(request)?,
            Query::Catalog => json!(self.catalog),
            Query::NativeCaption { caption } => json!(caption.message(self.session.localization())),
            Query::DocumentDeliveryMessage { message } => json!(message.message(self.session.localization())),
            Query::FileOpenFailure { name } => json!(layer_ui::file_open_failure(self.session.localization(), &name)),
            Query::ProfileEntriesCopy { entries } => {
                if entries.len() > layer_ui::profile_library::PROFILE_LIBRARY_ENTRIES { return Err(layer_ui::ColorFeatureError::ProfileLibraryLimit.message(self.session.localization())); }
                json!(entries.into_iter().map(|mut entry| { entry.profile = None; entry.localized_view(self.session.localization()) }).collect::<Vec<_>>())
            },
            Query::WorkspaceNameValidation { name } => json!(layer_ui::workspace_name_validation(&name, self.session.localization())),
            Query::ProfileLibraryMatches { entry, query } => json!(entry.matches(&query, self.session.localization())),
            Query::ExportProfileNameCopy { name } => json!(layer_ui::ExportProfileCaption::for_name(name).message(self.session.localization())),
            Query::ProfileNameCopy { name } => json!(layer_ui::profile_library::profile_description_name(name, self.session.localization())),
            Query::SourceDialogContext { id } => self.session.source_dialog_context(id)?,
            Query::SourceDialogProfile { id } => json!(self.session.source_dialog_profile(id)?),
            Query::SourceProfileCopy { name, assumed } => json!({
                "name": layer_ui::profile_library::profile_description_name(name.clone(), self.session.localization()),
                "description": layer_ui::color_feature_copy::source_description(self.session.localization(), name, assumed),
            }),
            Query::RasterizeDetails => json!(layer_ui::color_feature_copy::rasterize_details(self.session.localization(), self.session.engine().document().composition().color)),
            Query::ColorFeatureErrorCopy { reason, profile, proof } => json!(if proof == Some(true) { reason.proof_message(self.session.localization()) } else { match profile {
                Some(true) => reason.profile_message(self.session.localization()),
                Some(false) => reason.preset_message(self.session.localization()),
                None => reason.message(self.session.localization()),
            }}),
            Query::ExportPresetCopy { mut names } => {
                layer_ui::ExportPresetView::localize_names_in(&mut names,self.session.engine().document().composition().color,self.session.localization());
                json!(names)
            },
            Query::ExportProfileCaptionsCopy { captions } => json!(captions.iter().map(|caption| caption.message(self.session.localization())).collect::<Vec<_>>()),
            Query::ExportMetadataCopy { format, keep } => json!(layer_ui::ExportMetadataView::localized_for(format, keep, self.session.localization())),
            Query::Bubbles => json!(self.session.bubble_presentations()),
            Query::BubbleMotion { now_ns, reduced } => {
                self.session.reduce_bubble_motion(reduced);
                let moving = self.session.step_bubbles(now_ns);
                json!(layer_ui::BubbleMotion { moving, placements: self.session.bubble_placements(), fade: self.session.bubble_fade() })
            }
            Query::BubbleHit { id, x, y } => json!(self.session.bubbles().iter().find(|view| view.id == id).and_then(|view| view.hit([x, y]))),
            Query::BubbleGrab { grab, held } => json!(self.session.bubble_grab(grab, held)),
            Query::CanTakeBubble { grab, position, viewport } => json!(self.session.can_take_bubble(grab, position, viewport)),
            Query::BubbleStamp { known_request } => json!(self.toolbar_stamp(None, known_request)?),
            Query::BubbleWheelColor => json!(self.session.state().colors.definition()),
            Query::ToolbarStamp { context, known_request } => json!(self.toolbar_stamp(Some(context), known_request)?),
            Query::ApplicationMenu { menu } => json!(self.session.application_menu(menu)),
            Query::ApplicationMenuHover { open, hovered } => json!(layer_ui::ApplicationMenu::switches_on_hover(open, hovered)),
            Query::ApplicationLink { link } => json!(link.url()),
            Query::ProofForm => layer_ui::proof_workflow::proof_form(&self.session),
            Query::ProofCopy => json!(layer_ui::proof_workflow::proof_copy(&self.session)),
            Query::ProofStatus => json!(self.proof.observe(&self.session)),
            Query::ProofPanel {action} => {
                if let Some(action)=action {
                    let previous=self.session.state().revision;
                    let change=layer_ui::proof_panel::apply(&mut self.session,action).map_err(|reason|reason.proof_message(self.session.localization()))?;
                    self.apply_change(previous,change);
                }
                layer_ui::color_management::proof_view(&self.session)
            },
            Query::DocumentColor => json!(self.session.engine().document().composition().color),
            Query::Requests => json!(self.session.state().requests),
            Query::BeginExportDialog { id, presets, capabilities } => json!(self.session.begin_export_dialog_for(id,capabilities,&presets)?),
            Query::ExportDialogAction { id, action } => json!(self.session.export_dialog_action(id,*action)?),
            Query::ExportDialogView { id } => json!(self.session.export_dialog_view(id)?),
            Query::ProfileChannels { profile } => json!(layer_color::profile_channels(&profile).map_err(|e|e.to_string())?),
            Query::ExportDialogProfile { id, index } => json!(self.session.export_dialog_profile(id,index)?),
            Query::ExportDialogProfiles { id } => json!(self.session.export_dialog_profiles(id)?),
            Query::ExportDialogPrintProfile { id } => json!(self.session.export_dialog_print_profile(id)?),
            Query::ExportDialogSource { id } => {
                let source = self.session.export_dialog_source(id)?;
                let composition = source.composition();
                json!({"extent":composition.size,"color":composition.color,"resolution":composition.resolution,
                    "metadata":!source.capture.artwork.metadata.is_empty()})
            }
            Query::ExportDialogRecipe { id } => json!(self.session.export_dialog_recipe(id).map_err(|e|e.message(self.session.localization()))?),
            Query::ExportDialogLibrary { id } => json!(self.session.export_dialog_library(id)?.encode().map_err(|e|e.message(self.session.localization()))?),
            Query::ExportDialogRememberWrite { id } => {
                let (expected,next) = self.session.export_dialog_remember_write(id).map_err(|e|e.message(self.session.localization()))?;
                json!({"expected":expected.encode().map_err(|e|e.message(self.session.localization()))?,
                    "next":next.encode().map_err(|e|e.message(self.session.localization()))?})
            }
            Query::ExportDialogPresetWrite { id, operation } => {
                let write = self.session.export_dialog_preset_write(id,operation).map_err(|e|e.message(self.session.localization()))?;
                json!({"expected":write.expected.encode().map_err(|e|e.message(self.session.localization()))?,
                    "next":write.next.encode().map_err(|e|e.message(self.session.localization()))?,"result":write})
            }
            Query::ExportForm => json!(layer_ui::ExportForm::new_localized(self.session.engine().document(), self.session.localization())),
            Query::ExportDraft { recipe, action } => json!(recipe.draft_localized(action, self.session.localization())),
            Query::ExportValidate { recipe } => {
                self.export_validation(&recipe).map_err(|reason|reason.message(self.session.localization()))?;
                json!(recipe)
            }
            Query::ExportValidation { recipe } => json!(self.export_validation(&recipe).err()),
            Query::RendererStats => json!(self.session.renderer_stats_with_frame_rate(self.canvas_frame_rate.sample())),
            Query::CommandReason { command } => json!(self.session.command_disabled_reason(command)),
            Query::FilterPreviews {
                filters,
                cache,
            } => {
                let update = self.poll_filter_previews(filters, cache)?;
                self.filter_preview_image = update.image;
                json!(update.status)
            }
            Query::ActionTooltip { label, action } => {
                let state = self.session.state();
                json!(
                    state
                        .settings
                        .action_tooltip_localized(&label, &action, state.platform, self.session.localization())
                )
            }
            Query::ImageLayerDrop { target, fraction } => json!({"position": self.session.image_layer_drop_hint(target, fraction)}),
            Query::SelectionMenu {kind} => json!(self.session.selection_menu(kind)),
            Query::CanvasBarMenu { context, shown } => json!(self.session.canvas_bar_menu(context, shown)),
            Query::CanvasBarChoiceMenu { context, id } => json!(self.session.canvas_bar_choice_menu(context, &id)),
            Query::ZoomMenu => json!(self.session.zoom_menu()),
            Query::LayerMenu { id, mask } => json!(self.session.layer_menu(id, mask)?),
            Query::LayerBlendMenu { id } => json!(self.session.layer_blend_menu(id)?),
            Query::StrokeRecording { action } => {
                let platform = json!(self.session.state().platform);
                let mut recorder = self.session.stroke_recording();
                match action {
                    Some(StrokeRecordingAction::Start) => {
                        recorder.start(platform.as_str().unwrap_or_default())?
                    }
                    Some(StrokeRecordingAction::Stop) => {
                        recorder.stop(layer_engine::recording::StopReason::Manual)
                    }
                    Some(StrokeRecordingAction::Saved) => recorder.saved(),
                    None => {}
                }
                json!(recorder.status())
            }
            Query::PaletteMenu { target } => {
                json!(self.session.state().color_library.menu(target, self.session.localization())?)
            }
            Query::PalettePanel { query } => json!(self.palette_panel(&query)),
            Query::SwatchSheet { query, current } => {
                let state = self.session.state();
                let colors = state.display_colors();
                json!(layer_ui::SwatchSheetView::new(&state.color_library, &query, current, |color| self.swatch_preview(colors, color), self.session.localization()))
            }
            Query::RevealPanel { panel } => {
                let previous = self.session.state().revision;
                let change = self.session.reveal_panel(panel)?;
                self.apply_change(previous, change);
                json!(null)
            }
            Query::PaletteReorderPreview { palette, id, slot } => json!(
                self.session
                    .state()
                    .color_library
                    .preview_reorder(palette, id, slot)
            ),
            Query::PaletteAction { action, dry_run } => {
                let result = if dry_run {
                    self.session.state().color_library.check(action, self.session.localization())
                } else {
                    self.dispatch(UiAction::Color {
                        action: layer_ui::ColorAction::Library { action },
                    })
                };
                json!({"error": result.err()})
            }
            Query::LayerDrop {
                epoch,
                id,
                target,
                fraction,
                surface,
            } => {
                let current = self.session.state().document_file.epoch;
                let hint = (epoch == current)
                    .then(|| self.session.layer_drop_preview(id, target, fraction, surface))
                    .flatten();
                json!({ "epoch": current, "target": hint.map(|h| h.target), "position": hint.map(|h| h.position), "effect_owner": hint.and_then(|h| h.effect_owner) })
            }
            Query::LayerThumbnails { requests } => {
                let wait_ms = self.layer_thumbnail_wait_ms();
                let (accepted, images) = self.layer_thumbnails(requests)?;
                let images: Vec<_> = images
                    .into_iter()
                    .map(|image| (image.request_id, image.width, image.height, image.bytes))
                    .collect();
                json!({ "accepted": accepted, "images": images, "canvas_wake": self.frame_demand() != layer_render::FrameDemand::Wait, "wait_ms": wait_ms })
            }
            Query::Context { target } => json!(self.session.context_menu(target)?),
            Query::PanelHandleTarget { item } => {
                json!(
                    self.session
                        .state()
                        .workspace
                        .layout
                        .panel_handle_target(item)
                )
            }
            Query::WorkspaceDragPreview {
                position,
                tabs,
                item,
            } => {
                let drop = self.workspace_drop(position, &tabs, item);
                json!({"drop": drop, "tab": self.session.tab_drag_preview(position)})
            }
            Query::Drop {
                position,
                tabs,
                item,
            } => self.workspace_drop(position, &tabs, item),
            Query::Drawer { mut query } => {
                query.viewport.get_or_insert(self.logical);
                json!(self.session.drawer_frame_for(query))
            }
            Query::DrawerMeasure { column, tiles } => self.session.drawer_measurement(self.logical, column, tiles)?,
            Query::LayerDrawerSizing { measurement, properties_height, column } => self.session.layer_drawer_sizing(self.logical, column, measurement, properties_height)?,
            Query::CommandSearchPlacement { visible } => json!(self.session.command_search_placement_in(self.logical,
                visible.unwrap_or(layer_ui::Bounds { x:0.,y:0.,width:self.logical[0],height:self.logical[1] }))),
            Query::DialogPresentation { role, visible } => json!(self.session.state().dialog_presentation_in(role, self.logical, visible)),
            Query::DialogBounds { role, visible, measured } => json!(self.session.state().dialog_presentation_in(role, self.logical, visible).bounds(|| measured)),
            Query::PreferencesLayout { width, minimum } => json!(self.session.state().preferences_layout(self.logical, width, minimum)),
            Query::ToolPanel { panel, anchor } => {
                let state = self.session.state();
                let drawer = anchor.and_then(|anchor| state.customization.drawer.iter().chain(&state.customization.column_drawers).find(|drawer| drawer.anchor == anchor));
                json!(state.tool_panel_presentation(panel, drawer))
            }
            Query::DrawerToolbar {
                panel,
                width,
                height,
            } => {
                if ![width, height].into_iter().all(|v| v.is_finite() && v > 0.) {
                    return Err("Invalid drawer toolbar size".into());
                }
                json!(self.session.state().workspace.layout.drawer_toolbar(panel,width)?)
            }
            Query::Navigator { viewport } => {
                let state = self.session.state();
                let doc = self.session.engine().document();
                json!(layer_ui::NavigatorGeometry::new(
                    &state.camera,
                    [doc.composition().size[0], doc.composition().size[1]],
                    viewport
                ))
            }
        };
        Ok(result)
    }

    fn workspace_drop(
        &self,
        position: [f32; 2],
        tabs: &[layer_ui::TabHit],
        item: layer_ui::DockItem,
    ) -> Value {
        self.session
            .drop_hint(self.logical, position, tabs, item)
            .map_or(Value::Null, |hint| {
                let action = item.move_action(hint.target.clone(), self.logical);
                let mut value = json!(hint);
                // Panel/group gestures commit through DragWorkspace, preserving
                // grab offsets and one history transaction. Tiles apply an action.
                if matches!(item, layer_ui::DockItem::Tile { .. }) {
                    value["action"] = json!(action);
                }
                value
            })
    }
}

#[cfg(all(test,not(target_arch="wasm32")))]
mod test_storage;
#[cfg(all(test,not(target_arch="wasm32")))]
mod app_preview_compat;
#[cfg(all(test,not(target_arch="wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn frame_delay_runs_work_now_waits_for_a_deadline_by_whole_milliseconds_and_never_less_than_one() {
        use layer_render::FrameDemand;
        use std::time::{Duration, Instant};
        assert_eq!(frame_delay(FrameDemand::Animate), Some(Duration::ZERO));
        assert_eq!(frame_delay(FrameDemand::Work), Some(Duration::ZERO));
        assert_eq!(frame_delay(FrameDemand::Wait), None);
        assert_eq!(frame_delay(FrameDemand::WaitUntil(Instant::now() - Duration::from_secs(1))), Some(Duration::from_millis(1)));
        assert_eq!(frame_delay(FrameDemand::WaitUntil(Instant::now())), Some(Duration::from_millis(1)));
        let delay = frame_delay(FrameDemand::WaitUntil(Instant::now() + Duration::from_micros(250_400))).unwrap();
        assert!((Duration::from_millis(240)..=Duration::from_millis(251)).contains(&delay), "{delay:?}");
        assert_eq!(delay.subsec_nanos() % 1_000_000, 0, "{delay:?}");
    }

    #[test]
    fn action_refusals_keep_the_native_host_usable() {
        let mut host=NativeHost::new(layer_ui::Platform::Windows).unwrap();
        host.set_launch_interaction(true);
        host.set_localization(layer_ui::Localizer::shared(layer_ui::UiLanguage::Italian));
        let before=host.session.engine().document().clone();let checkpoint=host.session.engine().checkpoint();
        assert!(host.dispatch(UiAction::Invoke {command:layer_ui::CommandId::PlacementOriginalSize}).is_err());
        assert!(host.session.state().notice.is_none());
        host.dispatch_user_action(UiAction::Invoke {command:layer_ui::CommandId::PlacementOriginalSize}).unwrap();
        assert!(host.session.state().notice.is_some());assert!(host.error.is_none());assert!(host.poisoned().is_none());
        assert_eq!(host.session.engine().document(),&before);assert_eq!(host.session.engine().checkpoint(),checkpoint);
        host.dispatch(UiAction::SetBrushSize {value:31.}).unwrap();assert_eq!(host.session.state().brush.diameter,31.);
    }

    #[test]
    fn idle_theme_presentation_marks_the_native_host_dirty_without_engine_work() {
        for platform in [layer_ui::Platform::Android, layer_ui::Platform::Mac, layer_ui::Platform::Ios, layer_ui::Platform::Windows] {
            let mut host = NativeHost::new(platform).unwrap();
            host.dirty = false;
            let previous = host.session.state().revision;
            let frames = host.session.engine().metrics().frames;
            let theme = if host.session.state().theme == layer_ui::Theme::Dark { layer_ui::Theme::Light } else { layer_ui::Theme::Dark };
            let change = host.session.dispatch(layer_ui::UiAction::SetTheme { theme: Some(theme) }).unwrap();
            assert!(!change.canvas_wake && change.presentation_wake);
            assert!(!host.dirty);
            host.apply_change(previous, change);
            assert!(host.dirty);
            assert_eq!(host.session.engine().metrics().frames, frames);
            assert!(host.session.engine().backend().0.is_none());
        }
    }

    #[test]
    fn a_panicking_native_call_stops_the_host() {
        let mut host = NativeHost::new(layer_ui::Platform::Android).unwrap();
        let stopped = Err("Native operation panicked: torn state".to_owned());
        assert_eq!(contain(&mut host, |_| -> Result<(), String> { panic!("torn state") }), stopped);
        assert_eq!(contain(&mut host, |_| Ok(())), stopped);
        assert_eq!(host.poisoned(), Some("Native operation panicked: torn state"));
    }

    #[test]
    fn launch_restores_settings_before_gpu_or_view_publication() {
        let saved = r#"{"language":{"Explicit":"ja"},"theme":"dark"}"#;
        let mut host = NativeHost::launch(layer_ui::Platform::Android, saved, &["ko-KR", "en-GB"]).unwrap();
        assert!(host.session.renderer_mut().0.is_none());
        assert_eq!(host.session.localization().language(), layer_ui::UiLanguage::Japanese);
        assert_eq!(host.session.state().settings.theme, Some(layer_ui::Theme::Dark));
        assert_eq!(host.bootstrap_view().active_tag, "ja");
        assert_eq!(host.bootstrap_view().shipped_tags, layer_ui::UiLanguage::ALL.map(layer_ui::UiLanguage::tag));
        assert!(std::sync::Arc::ptr_eq(host.session.localization(), &layer_ui::launch_localization(saved, &["en"])));
    }

    #[test]
    fn launch_opens_on_the_startup_sheet_before_first_publication() {
        let mut settings=layer_ui::Settings::default();
        settings.new_document.paper=Some("rough".into());
        let saved=serde_json::to_string(&settings).unwrap();
        let sheet=layer_ui::startup_setup(None);
        for platform in [layer_ui::Platform::Android,layer_ui::Platform::Windows,layer_ui::Platform::Mac,layer_ui::Platform::Ios] {
            let host=NativeHost::launch(platform,&saved,&["en"]).unwrap();
            let document=host.session.engine().document();
            assert_eq!(document.paper(None).texture,layer_core::paper::built_in_paper("cold_press").unwrap().texture.clone().unwrap());
            assert_eq!(document.composition().size,sheet.extent());
            assert_eq!(document.composition().resolution,Some(layer_core::ImageResolution::ppi(sheet.resolution)));
            assert!(!host.session.state().document_file.modified);
            assert!(!host.session.engine().can_undo());assert!(!host.session.engine().can_redo());
            assert!(!host.session.state().requests.iter().any(|request|matches!(request.kind,layer_ui::HostRequestKind::SaveSettings {..})));
        }
    }

    #[test]
    fn prepared_bootstrap_context_is_adopted_without_changing_active_language() {
        let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::Japanese);
        let bootstrap = layer_ui::bootstrap_view(&localization);
        let host = NativeHost::launch_localized(layer_ui::Platform::Mac, r#"{"theme":"dark"}"#, localization.clone()).unwrap();
        assert!(std::sync::Arc::ptr_eq(host.session.localization(), &localization));
        assert_eq!(host.bootstrap_view().active_tag, bootstrap.active_tag);
        assert_eq!(host.session.state().settings.theme, Some(layer_ui::Theme::Dark));
    }

    #[test]
    fn native_platforms_use_the_launch_display_for_the_startup_sheet() {
        for platform in [layer_ui::Platform::Android, layer_ui::Platform::Windows, layer_ui::Platform::Mac, layer_ui::Platform::Ios] {
            for (extent, ppi, expected, resolution) in [
                ([2880, 1800], Some(220), [2880, 1800], 220),
                ([1920, 1080], Some(96), [1920, 1080], 144),
                ([1080, 1920], None, [1080, 1920], 144),
            ] {
                let host = NativeHost::launch_on_screen(platform, "", layer_ui::Localizer::shared(layer_ui::UiLanguage::English), Some(layer_ui::ScreenInfo { extent, ppi })).unwrap();
                let document = host.session.engine().document();
                assert_eq!(document.composition().size, expected, "{platform:?}");
                assert_eq!(document.composition().resolution, Some(layer_core::ImageResolution::ppi(resolution)));
            }
        }
    }

    #[test]
    fn hosts_keep_independent_launch_localization() {
        let japanese = layer_ui::Localizer::shared(layer_ui::UiLanguage::Japanese);
        let korean = layer_ui::Localizer::shared(layer_ui::UiLanguage::Korean);
        let first = NativeHost::new_localized(layer_ui::Platform::Android, japanese.clone()).unwrap();
        let second = NativeHost::new_localized(layer_ui::Platform::Android, korean.clone()).unwrap();
        assert!(std::sync::Arc::ptr_eq(first.session.localization(), &japanese));
        assert!(std::sync::Arc::ptr_eq(second.session.localization(), &korean));
        assert!(!std::sync::Arc::ptr_eq(first.session.localization(), second.session.localization()));
    }

    #[test]
    fn typed_copy_queries_use_the_published_context_and_preserve_literal_names() {
        let name = "İı Tiếng Việt Tie\u{302}\u{301}ng Vie\u{323}\u{302}t ไทย 🎨 {draft} \"quoted\"";
        let mut host = NativeHost::new(layer_ui::Platform::Android).unwrap();
        for language in layer_ui::UiLanguage::ALL {
            let localization = layer_ui::Localizer::shared(language);
            host.set_localization(localization.clone());
            let catalog = host.query(json!({"type":"catalog"})).unwrap();
            assert_eq!(catalog["profile_copy"]["library_title"], localization.text(layer_ui::MessageId::COLOR_FEATURES_PROFILE_LIBRARY_TITLE).as_ref());
            assert_eq!(catalog["export_copy"]["title"], localization.text(layer_ui::MessageId::COLOR_FEATURES_EXPORT_TITLE).as_ref());
            assert_eq!(catalog["document_color_copy"]["correct_profile"], localization.text(layer_ui::MessageId::COLOR_FEATURES_COLOR_CORRECT_PROFILE).as_ref());
            assert_eq!(catalog["proof_copy"]["title"], localization.text(layer_ui::MessageId::COLOR_FEATURES_PROOF_TITLE).as_ref());
            assert_eq!(catalog["document_delivery_copy"]["separate_copy"], localization.text(layer_ui::MessageId::DOCUMENTS_ERROR_SEPARATE_COPY).as_ref());
            assert_eq!(catalog["document_delivery_copy"]["untitled"], localization.text(layer_ui::MessageId::DOCUMENTS_UNTITLED).as_ref());
            let caption = host.query(json!({"type":"native_caption","caption":{"type":"drawing_title","title":name,"width":12,"height":34}})).unwrap();
            assert_eq!(caption, layer_ui::NativeCaption::DrawingTitle { title:name.into(), width:12, height:34 }.message(&localization));
            let filename = host.query(json!({"type":"document_delivery_message","message":{"type":"converted_name","name":name}})).unwrap();
            assert_eq!(filename, layer_ui::DocumentDeliveryMessage::ConvertedName { name:name.into() }.message(&localization));
            assert!(filename.as_str().unwrap().contains(name));
            let failure = host.query(json!({"type":"file_open_failure","name":name})).unwrap();
            assert_eq!(failure, layer_ui::file_open_failure(&localization, name));
            assert!(failure.as_str().unwrap().contains(name));
            assert!(std::sync::Arc::ptr_eq(host.session.localization(), &localization));
            assert!(host.session.renderer_mut().0.is_none());
        }
    }

    #[test]
    fn live_prompt_and_profile_search_queries_use_the_current_localization() {
        let mut host = NativeHost::new(layer_ui::Platform::Android).unwrap();
        let entry = layer_ui::profile_library::ProfileEntry { id: "a".repeat(64), bytes: 2048,
            name: "Tiếng Việt".into(), channels: Some(layer_core::color::ProfileChannels::Gray), profile: None, issue: None };
        for language in layer_ui::UiLanguage::ALL {
            let localization = layer_ui::Localizer::shared(language);
            host.set_localization(localization.clone());
            for name in ["", "  ", "bad\nname", "Paint", "  Paint  "] {
                assert_eq!(host.query(json!({"type":"workspace_name_validation","name":name})).unwrap(),
                    json!(layer_ui::workspace_name_validation(name, &localization)));
            }
            for query in [entry.details(&localization), "Tie\u{302}\u{301}ng Vie\u{323}\u{302}t".into(), "not a profile".into()] {
                assert_eq!(host.query(json!({"type":"profile_library_matches","entry":entry,"query":query})).unwrap(),
                    entry.matches(&query, &localization));
            }
        }
        assert!(host.session.renderer_mut().0.is_none());
    }

    #[test]
    fn retained_color_metadata_queries_follow_context_without_profile_buffers_or_literal_changes() {
        let literal = "İı ไทย Tie\u{302}\u{301}ng Vie\u{323}\u{302}t { $name } 🎨";
        let metadata = json!({"id":"0123456789abcdef","bytes":1234,"name":"","channels":"Rgb","issue":"ProfileChanged"});
        let mut host = NativeHost::new(layer_ui::Platform::Android).unwrap();
        for language in layer_ui::UiLanguage::ALL {
            let localization = layer_ui::Localizer::shared(language); host.set_localization(localization.clone());
            let views = host.query(json!({"type":"profile_entries_copy","entries":[metadata]})).unwrap(); let view = &views[0];
            assert_eq!(view["name"], localization.text(layer_ui::MessageId::COLOR_FEATURES_PROFILE_EMBEDDED).as_ref());
            assert_eq!(view["issue"], localization.text(layer_ui::MessageId::COLOR_PROFILE_CHANGED_STORAGE).as_ref());
            assert!(view["details"].as_str().unwrap().contains("1234")); assert!(view["details"].as_str().unwrap().contains("0123456789ab"));
            assert!(view.get("profile").is_none()); assert_eq!(metadata["name"], ""); assert_eq!(metadata["issue"], "ProfileChanged");
            for name in [Some(literal),Some("")] { assert_eq!(host.query(json!({"type":"profile_name_copy","name":name})).unwrap(), name.unwrap()); }
            assert_eq!(host.query(json!({"type":"profile_name_copy","name":null})).unwrap(), localization.text(layer_ui::MessageId::COLOR_FEATURES_PROFILE_EMBEDDED).as_ref());
            let names = host.query(json!({"type":"export_preset_copy","names":["","","","",literal]})).unwrap();
            assert_eq!(names[0], localization.text(layer_ui::MessageId::COLOR_FEATURES_EXPORT_WEB_SHARE).as_ref()); assert_eq!(names[4], literal);
            let refusal = host.query(json!({"type":"color_feature_error_copy","reason":"WebpLimit"})).unwrap();
            assert_eq!(refusal, localization.text(layer_ui::MessageId::COLOR_EXPORT_WEBP_LIMIT).as_ref());
            let metadata_view = host.query(json!({"type":"export_metadata_copy","format":"Exr","keep":"All"})).unwrap();
            assert_eq!(metadata_view["available"], false); assert_eq!(metadata_view["note"], localization.text(layer_ui::MessageId::COLOR_FEATURES_EXPORT_METADATA_EXR).as_ref());
            let mut invalid = layer_ui::ExportRecipe::web_share(); invalid.jpeg_quality = 0;
            let raw = host.query(json!({"type":"export_validation","recipe":invalid})).unwrap();
            assert_eq!(raw, "ExportQuality");
            assert_eq!(host.query(json!({"type":"color_feature_error_copy","reason":raw})).unwrap(), localization.text(layer_ui::MessageId::COLOR_EXPORT_QUALITY_RANGE).as_ref());
            assert!(host.query(json!({"type":"profile_entries_copy","entries":vec![metadata.clone();layer_ui::profile_library::PROFILE_LIBRARY_ENTRIES+1]})).is_err());
            assert!(host.session.renderer_mut().0.is_none());
        }
    }

    #[repr(transparent)]
    pub(crate) struct GpuReference(Option<layer_render_wgpu::WgpuRasterizer>);
    impl GpuReference {
        fn new() -> Self {
            let mut reference = Self(None);
            reference.0 = Some(layer_render_wgpu::WgpuRasterizer::new_native_headless(Default::default()).unwrap());
            reference
        }
    }
    impl std::ops::Deref for GpuReference {
        type Target = layer_render_wgpu::WgpuRasterizer;
        fn deref(&self) -> &Self::Target { self.0.as_ref().unwrap() }
    }
    impl Drop for GpuReference {
        fn drop(&mut self) {
            drop(self.0.take());
            layer_render_wgpu::finish_shader_compiler_shutdown();
        }
    }

    pub(crate) fn gpu_host(platform: layer_ui::Platform, size: [u32; 2]) -> (GpuReference, crate::test_storage::StoredHost) {
        gpu_document_host(platform, layer_ui::new_drawing(size[0], size[1], &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap())
    }

    fn gpu_document_host(platform: layer_ui::Platform, document: layer_core::Document) -> (GpuReference, crate::test_storage::StoredHost) {
        let reference = GpuReference::new();
        let gpu = GpuContext::of(&reference).rasterizer(Default::default(), &RendererOptions::default(), true).unwrap();
        let mut host = NativeHost::new(platform).unwrap();
        *host.session = UiSession::from_project(Renderer(Some(gpu)), document, layer_ui::BeginSource::Clean, [640, 480], platform).unwrap();
        host.startup = Default::default();
        host.resize(640, 480, 1.).unwrap();
        (reference, crate::test_storage::StoredHost::new(host))
    }

    pub(crate) fn frame_step(host: &mut NativeHost, clock: &std::cell::Cell<u64>, deadline: std::time::Instant) {
        clock.set(clock.get() + 8_000_000);
        host.prepare_canvas_frame(clock.get(), clock.get(), true).unwrap();
        assert!(std::time::Instant::now() < deadline, "frame work timed out: {}; Scale/Rotate enabled: {:?}",
            host.session.rendering_diagnostics(),
            host.session.state().commands.iter().find(|command| command.id == layer_ui::CommandId::ScaleRotate).map(|command| command.enabled));
        std::thread::sleep(std::time::Duration::from_millis(2));
    }

    struct PresentedFrames { presenter: layer_render_wgpu::ViewportPresenter, target: wgpu::TextureView, navigators: scene::Navigators }
    impl PresentedFrames {
        fn new(host: &NativeHost) -> Self {
            let format = wgpu::TextureFormat::Rgba8UnormSrgb;
            let gpu = host.session.engine().backend().0.as_ref().unwrap();
            let mut presenter = layer_render_wgpu::ViewportPresenter::for_surface(gpu, format, layer_render_wgpu::SdrSurfaceColor::Srgb).unwrap();
            pollster::block_on(presenter.prepare(gpu)).unwrap();
            let target = gpu.device().create_texture(&wgpu::TextureDescriptor { label: None, size: wgpu::Extent3d { width: 640, height: 480, depth_or_array_layers: 1 },
                mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format, usage: wgpu::TextureUsages::RENDER_ATTACHMENT, view_formats: &[] });
            Self { presenter, target: target.create_view(&Default::default()), navigators: scene::Navigators::new(scene::SlotUnits::Physical) }
        }
        fn frame(&mut self, host: &mut NativeHost, clock: &std::cell::Cell<u64>, deadline: std::time::Instant) {
            frame_step(host, clock, deadline);
            host.poll_canvas_presentation(&mut self.presenter).unwrap();
            let composition = host.compose_scene(&mut self.presenter, &mut Default::default(), &self.navigators, &[], None,
                scene::SceneDisplay { scale: 1., headroom: 1., blank_presented: true, compositor_hdr: false }).unwrap();
            if host.withheld_frame(&composition).is_none() {
                let gpu = host.session.engine().backend().0.as_ref().unwrap();
                self.presenter.present(gpu, &self.target, host.session.state().camera.view(), [0.2; 4]).unwrap();
                gpu.on_gpu_done({ let wake = host.wake_callback(); move || wake() });
                host.session.renderer_mut().0.as_mut().unwrap().after_present();
            }
        }
        fn serve(&mut self, host: &mut NativeHost, clock: &std::cell::Cell<u64>, deadline: std::time::Instant, window: std::time::Duration) -> usize {
            let started = std::time::Instant::now();
            let mut frames = 0;
            while started.elapsed() < window {
                if host.poll_preparation() == layer_render::FrameDemand::Wait { std::thread::sleep(std::time::Duration::from_millis(1)); }
                else { frames += 1; self.frame(host, clock, deadline); }
            }
            frames
        }
    }

    fn settled_stamp_host() -> (GpuReference, crate::test_storage::StoredHost, PresentedFrames, std::cell::Cell<u64>, std::time::Instant) {
        let (reference, mut host) = gpu_host(layer_ui::Platform::Windows, [64; 2]);
        host.set_wake(std::sync::Arc::new(|| {}));
        host.session.renderer_mut().0.as_mut().unwrap().finish_startup_catalog();
        let clock = std::cell::Cell::new(0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !host.startup.complete || host.session.frame_demand() != layer_render::FrameDemand::Wait {
            frame_step(&mut host, &clock, deadline);
        }
        let presented = PresentedFrames::new(&host);
        (reference, host, presented, clock, deadline)
    }

    #[test]
    fn a_brush_stamp_that_finishes_while_its_preview_is_open_reaches_it_once_after_the_canvas_settles() {
        let (_reference, mut host, mut presented, clock, deadline) = settled_stamp_host();
        let stamp = loop {
            if let Some(stamp) = host.toolbar_stamp(None, None).unwrap().filter(|stamp| !stamp.alpha.is_empty()) { break stamp; }
            host.session.renderer_mut().0.as_mut().unwrap().wait_idle().unwrap();
            let frames = presented.serve(&mut host, &clock, deadline, std::time::Duration::from_millis(300));
            assert!(frames <= 4, "a finished stamp kept the canvas presenting until its preview read it: {frames} frames");
            assert!(std::time::Instant::now() < deadline, "the stamp never reached its open preview");
        };
        assert!(!stamp.pending);
        let again = host.toolbar_stamp(None, Some(stamp.request_id)).unwrap().unwrap();
        assert!(!again.pending && again.alpha.is_empty() && again.request_id == stamp.request_id, "the open preview receives the stamp's pixels once");
        assert_eq!(presented.serve(&mut host, &clock, deadline, std::time::Duration::from_millis(300)), 0);
        host.dispatch(UiAction::BrushSettings {
            action: layer_ui::BrushSettingsAction::SelectTextureImage {
                target: layer_ui::TipTarget::Primary,
                asset: Some(layer_core::paper::paper_asset_id("bristol")),
            },
        }).unwrap();
        let bristol = loop {
            if let Some(next) = host.toolbar_stamp(None, Some(stamp.request_id)).unwrap()
                .filter(|next| !next.alpha.is_empty() && next.request_id != stamp.request_id)
            {
                break next;
            }
            host.session.renderer_mut().0.as_mut().unwrap().wait_idle().unwrap();
            let frames = presented.serve(&mut host, &clock, deadline, std::time::Duration::from_millis(300));
            assert!(frames <= 8, "picking a brush paper on an idle canvas kept presenting: {frames} frames");
            assert!(std::time::Instant::now() < deadline, "the preview card for a brush with its own paper never appeared on an idle canvas");
        };
        assert!(!bristol.pending && !bristol.alpha.is_empty());
    }

    #[test]
    fn a_quick_hatch_keeps_each_stroke_as_it_was_first_drawn() {
        type Sample = (u64, [f64; 2], f64, f64, [u64; 2], bool);
        let root = |host: &NativeHost| crate::test_support::active_source(host.session.engine().document()).raster.identity();
        let draw = |samples: &[Sample], intervening: bool, frames_while_down: usize| -> (Vec<u8>, Vec<u8>, [u64; 2]) {
            let (_reference, mut stored) = gpu_host(layer_ui::Platform::Ios, [512, 384]);
            let host: &mut NativeHost = &mut stored;
            host.session.renderer_mut().0.as_mut().unwrap().finish_startup_catalog();
            let clock = std::cell::Cell::new(0u64);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
            while !host.startup.complete || host.frame_demand() != layer_render::FrameDemand::Wait { frame_step(host, &clock, deadline); }
            host.dispatch(UiAction::Preferences { action: layer_ui::PreferenceAction::Edit {
                id: layer_ui::PreferenceId::Feedback, value: layer_ui::PreferenceValue::Bool(false) } }).unwrap();
            let revision = host.session.state().camera.revision;
            let settle = |host: &mut NativeHost| {
                let mut frames = 0;
                while host.session.engine().has_pending_input() || host.session.engine().has_active_stroke()
                    || host.session.engine().has_pending_document_edits() || host.session.engine().raster_backing_pending() {
                    frame_step(host, &clock, deadline);
                    frames += 1;
                    assert!(frames < 200, "queued strokes never finished: {}", host.session.rendering_diagnostics());
                }
            };
            let mut first = 0;
            for (index, &(id, [x, y], pressure, phase, updates, correction)) in samples.iter().enumerate() {
                host.pointer_batch_updates(PointerBatch { id, tool: 0, button: 0, predicted: false, view_revision: revision,
                    device_flags: SampleFlags::NONE, records: &[x, y, pressure, 0.1, 0.1, 0., 0., 10_000_000. * (index + 1) as f64, phase] },
                    if updates[0] == 0 { &[] } else { &updates }, correction).unwrap();
                if phase == 3. && id == 1 && !correction {
                    settle(host);
                    first = root(host);
                }
                if correction && id == 1 && intervening { frame_step(host, &clock, deadline); }
                if id == 2 && phase == 2. && !correction { for _ in 0..frames_while_down { frame_step(host, &clock, deadline); } }
            }
            settle(host);
            let both = host.session.renderer_mut().0.as_mut().unwrap().readback_srgb_rgba8().unwrap();
            host.dispatch(UiAction::Invoke { command: layer_ui::CommandId::Undo }).unwrap();
            settle(host);
            let undone = root(host);
            let pixels = host.session.renderer_mut().0.as_mut().unwrap().readback_srgb_rgba8().unwrap();
            host.dispatch(UiAction::Invoke { command: layer_ui::CommandId::Undo }).unwrap();
            settle(host);
            assert!(!host.session.engine().can_undo(), "each stroke is one undo step");
            (pixels, both, [first, undone])
        };
        let drawn: [Sample; 6] = [
            (1, [40., 60.], 0.8, 1., [0; 2], false), (1, [140., 60.], 0.8, 2., [0; 2], false), (1, [240., 60.], 0.8, 3., [0; 2], false),
            (2, [40., 200.], 0.8, 1., [0; 2], false), (2, [140., 200.], 0.8, 2., [0; 2], false), (2, [240., 200.], 0.8, 3., [0; 2], false),
        ];
        let (first, both, _) = draw(&drawn, false, 0);
        let estimated: [Sample; 9] = [
            (1, [40., 60.], 0.8, 1., [101, 0], false), (1, [140., 60.], 0.8, 2., [102, 1], false), (1, [240., 60.], 0.8, 3., [103, 1], false),
            (1, [140., 60.], 0.2, 2., [102, 0], true), (1, [240., 60.], 0.2, 3., [103, 0], true),
            (2, [40., 200.], 0.8, 1., [201, 0], false), (2, [140., 200.], 0.8, 2., [202, 1], false),
            (2, [140., 200.], 0.2, 2., [202, 0], true), (2, [240., 200.], 0.8, 3., [203, 0], false),
        ];
        for (intervening, frames_while_down) in [(false, 0), (false, 4), (true, 0)] {
            let (undone, painted, [original, revealed]) = draw(&estimated, intervening, frames_while_down);
            let label = format!("intervening={intervening} frames_while_down={frames_while_down}");
            assert!(painted == both, "{label}: both strokes keep the values they committed");
            assert!(undone == first, "{label}: undoing the second stroke shows the first exactly as drawn");
            assert_eq!(original, revealed, "{label}: the first stroke keeps its original root");
        }
    }

    #[test]
    fn a_brush_stamp_whose_preview_closed_before_its_readback_lets_the_canvas_settle_and_reaches_the_reopened_preview() {
        let (_reference, mut host, mut presented, clock, deadline) = settled_stamp_host();
        let warm = loop {
            if let Some(stamp) = host.toolbar_stamp(None, None).unwrap().filter(|stamp| !stamp.alpha.is_empty()) { break stamp; }
            host.session.renderer_mut().0.as_mut().unwrap().wait_idle().unwrap();
            presented.frame(&mut host, &clock, deadline);
        };
        host.dispatch(UiAction::SetBrushOpacity { value: 0.5 }).unwrap();
        assert!(host.toolbar_stamp(None, None).unwrap().is_none_or(|stamp| stamp.pending && stamp.alpha.is_empty()));
        host.session.renderer_mut().0.as_mut().unwrap().wait_idle().unwrap();
        let settling = presented.serve(&mut host, &clock, deadline, std::time::Duration::from_millis(300));
        assert!(settling <= 4, "a stamp whose preview closed kept the canvas presenting: {settling} frames");
        assert_eq!(presented.serve(&mut host, &clock, deadline, std::time::Duration::from_millis(300)), 0, "presents continued after the canvas settled");
        let reopened = host.toolbar_stamp(None, None).unwrap().expect("the reopened preview receives the stamp that finished while it was closed");
        assert!(!reopened.pending && !reopened.alpha.is_empty());
        assert_eq!(reopened.request_id, warm.request_id + 1);
    }

    #[test]
    fn frames_served_before_a_held_layer_touch_deadline_do_not_wake_the_owner() {
        use std::time::{Duration, Instant};
        let (_reference, mut host) = gpu_host(layer_ui::Platform::Android, [64; 2]);
        let (woken, wakes) = std::sync::mpsc::channel();
        host.set_wake(std::sync::Arc::new(move || { let _ = woken.send(()); }));
        host.session.renderer_mut().0.as_mut().unwrap().finish_startup_catalog();
        let clock = std::cell::Cell::new(0);
        let deadline = Instant::now() + Duration::from_secs(60);
        while !host.startup.complete || host.frame_demand() != layer_render::FrameDemand::Wait {
            frame_step(&mut host, &clock, deadline);
        }
        host.session.set_touch_policy(layer_ui::TouchPolicy { hold_ms: 2000, slop: 16., ..Default::default() }).unwrap();
        let row = host.session.state().layers.iter().find(|layer| layer.editing).unwrap().id;
        for id in [1, 2] {
            host.input(UiInput::LayerTouch { surface: 1, id, phase: ContactPhase::Down, position: [40., 40.], row: Some(row), time_ns: id }).unwrap();
        }
        frame_step(&mut host, &clock, deadline);
        for frame in 0..3 {
            host.session.renderer_mut().0.as_mut().unwrap().wait_idle().unwrap();
            while wakes.try_recv().is_ok() {}
            let submitted = host.session.engine().backend().0.as_ref().unwrap().submitted_updates();
            frame_step(&mut host, &clock, deadline);
            assert!(host.session.engine().backend().0.as_ref().unwrap().submitted_updates() > submitted, "frame {frame} submits GPU work");
            assert!(matches!(host.poll_preparation(), layer_render::FrameDemand::WaitUntil(_)), "frame {frame}: the hold waits for its deadline");
            host.session.renderer_mut().0.as_mut().unwrap().wait_idle().unwrap();
            assert!(wakes.try_recv().is_err(), "frame {frame}: the served frame's GPU completion woke the owner before the deadline");
        }
    }

    #[test]
    fn a_settled_native_canvas_does_not_wake_for_completed_gpu_work() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        use std::time::{Duration, Instant};
        let (_reference, mut host) = gpu_host(layer_ui::Platform::Windows, [64; 2]);
        let notifications = Arc::new(AtomicUsize::new(0));
        let count = notifications.clone();
        host.set_wake(Arc::new(move || { count.fetch_add(1, Ordering::Relaxed); }));
        host.session.renderer_mut().0.as_mut().unwrap().finish_startup_catalog();
        let clock = std::cell::Cell::new(0);
        let deadline = Instant::now() + Duration::from_secs(60);
        while !host.startup.complete || host.session.frame_demand() != layer_render::FrameDemand::Wait {
            frame_step(&mut host, &clock, deadline);
        }
        assert!(host.startup.canvas_ready && host.startup.brush_ready);
        assert!(host.session.engine().backend().0.as_ref().unwrap().has_presentable_frame());
        host.session.renderer_mut().0.as_mut().unwrap().wait_idle().unwrap();
        host.poll_preparation();
        host.dirty = false;
        let submitted = host.session.engine().backend().0.as_ref().unwrap().submitted_updates();
        host.resize(641, 480, 1.).unwrap();
        frame_step(&mut host, &clock, deadline);
        let submitted = {
            let gpu = host.session.engine().backend().0.as_ref().unwrap();
            assert!(gpu.submitted_updates() > submitted, "the served frame must submit real GPU work");
            gpu.submitted_updates()
        };
        host.dirty = false;
        host.session.renderer_mut().0.as_mut().unwrap().wait_idle().unwrap();
        let frames = host.session.engine().metrics().frames;
        let revision = host.session.engine().document().revision;
        let started = Instant::now();
        let mut polls = 0;
        while started.elapsed() < Duration::from_secs(1) {
            polls += 1;
            assert!(host.poll_preparation() == layer_render::FrameDemand::Wait,
                "settled native canvas requested an idle frame: polls={polls}, notifications={}, frames={frames}, submissions={submitted}, elapsed={:?}",
                notifications.load(Ordering::Relaxed), started.elapsed());
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(polls > 0);
        assert_eq!(host.session.engine().metrics().frames, frames);
        assert_eq!(host.session.engine().backend().0.as_ref().unwrap().submitted_updates(), submitted);
        assert_eq!(host.session.engine().document().revision, revision);
        assert!(host.error.is_none());
        assert!(host.poisoned().is_none());
    }

    #[test]
    fn a_settled_native_host_requests_no_frames_for_five_seconds() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        use std::time::{Duration, Instant};
        let (_reference, mut host) = gpu_host(layer_ui::Platform::Windows, [64; 2]);
        let notifications = Arc::new(AtomicUsize::new(0));
        let count = notifications.clone();
        host.set_wake(Arc::new(move || { count.fetch_add(1, Ordering::Relaxed); }));
        host.session.renderer_mut().0.as_mut().unwrap().finish_startup_catalog();
        let clock = std::cell::Cell::new(0);
        let deadline = Instant::now() + Duration::from_secs(60);
        let serve = |host: &mut NativeHost, window: Duration| {
            let started = Instant::now();
            let mut frames = 0;
            while started.elapsed() < window {
                if host.poll_preparation() != layer_render::FrameDemand::Wait { frames += 1; frame_step(host, &clock, deadline); }
                else { std::thread::sleep(Duration::from_millis(1)); }
            }
            frames
        };
        while !host.startup.complete || host.session.frame_demand() != layer_render::FrameDemand::Wait || host.session.engine().has_pending_document_edits() {
            frame_step(&mut host, &clock, deadline);
        }
        host.session.renderer_mut().0.as_mut().unwrap().wait_idle().unwrap();
        let drained = serve(&mut host, Duration::from_millis(200));
        assert!(drained < 8, "idle frames kept waking the host: {drained}");
        let frames = serve(&mut host, Duration::from_secs(5));
        assert_eq!(frames, 0, "a settled host requested idle frames: notifications={}", notifications.load(Ordering::Relaxed));
        assert!(host.error.is_none() && host.poisoned().is_none());
    }

    #[test]
    fn an_android_host_keeps_its_filter_panel_cancel_back_and_undo_working_when_a_whole_drawing_filter_exceeds_the_live_limit() {
        use layer_core::raster::{RasterData,RasterPlane,RasterRevision,RasterTile,TileBlob,TileKey,TILE_SIZE};
        use layer_ui::{CommandId,EffectAction,MessageId,UiInput};
        let english = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let mut document = layer_ui::new_drawing(4096, 4096, &english).unwrap();
        let layer_core::SourceTarget::Paint(ink) = document.working.target.unwrap() else { panic!("a new drawing paints its first layer") };
        let pixels = [23, 47, 83, 255].repeat((TILE_SIZE * TILE_SIZE) as usize);
        let blob = std::sync::Arc::new(TileBlob::encode(document.composition().color.paint_descriptor(), &pixels).unwrap());
        document.artwork.paint.get_mut(ink).unwrap().raster = RasterRevision::backed(RasterData {
            tiles: [(TileKey { plane: RasterPlane::Color, coordinate: [3, 5] }, RasterTile::backed_shared(blob))].into(), ..Default::default()
        });
        let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts { total_bytes: Some(8 << 30), available_bytes: Some(6 << 30), ..Default::default() });
        let gpu = layer_render_wgpu::WgpuRasterizer::new_native_headless_in(document.composition().color,
            layer_core::DeviceMemoryFacts { budget_bytes: Some(256 << 20), ..Default::default() }, budget).unwrap();
        let mut native = NativeHost::new(layer_ui::Platform::Android).unwrap();
        *native.session = UiSession::from_project(Renderer(Some(gpu)), document, layer_ui::BeginSource::Clean, [640, 480], layer_ui::Platform::Android).unwrap();
        native.startup = Default::default();
        native.resize(640, 480, 1.).unwrap();
        let mut host = crate::test_storage::StoredHost::new(native);
        host.set_wake(std::sync::Arc::new(|| {}));
        host.set_launch_interaction(true);
        host.session.renderer_mut().0.as_mut().unwrap().finish_startup_catalog();
        let clock = std::cell::Cell::new(0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(240);
        let settle = |host: &mut NativeHost, done: &dyn Fn(&NativeHost) -> bool| {
            while !host.startup.complete || !done(host) || matches!(host.session.frame_demand(), layer_render::FrameDemand::Work | layer_render::FrameDemand::Animate) {
                frame_step(host, &clock, deadline);
                assert!(host.error.is_none() && host.poisoned().is_none());
            }
            assert!(!host.snapshot_bytes().unwrap().is_empty());
        };
        let notice = |host: &NativeHost, message: MessageId| host.session.state().notice.as_ref().is_some_and(|notice| notice.text == english.text(message).as_ref());
        settle(&mut host, &|_| true);
        host.dispatch_user_action(UiAction::Effect { action: EffectAction::Insert { effect: "swirl".into() } }).unwrap();
        settle(&mut host, &|host| {
            let document = host.session.engine().document();
            document.working.occurrence.is_some_and(|id| document.scene().effect(id).is_some_and(|effect| effect.program.id.as_ref() == "swirl"))
        });
        let swirl = host.session.engine().document().working.occurrence.unwrap();
        assert!(host.session.engine().document().scene().effect(swirl).is_some_and(|effect| effect.program.id.as_ref() == "swirl"));
        settle(&mut host, &|host| notice(host, MessageId::DOCUMENTS_FILTER_PREVIEW_SKIPPED));
        let with_filter = host.session.engine().document().clone();
        host.dispatch_user_action(UiAction::Invoke { command: CommandId::MergeDown }).unwrap();
        settle(&mut host, &|host| notice(host, MessageId::DOCUMENTS_FILTER_APPLY_REFUSED));
        assert!(host.session.engine().document().scene().same_artwork(with_filter.scene()), "a refused Apply leaves the drawing as it was");
        host.dispatch_user_action(UiAction::Layer { action: layer_ui::LayerAction::Delete { id: layer_ui::occurrence_token(swirl) } }).unwrap();
        settle(&mut host, &|host| host.session.engine().document().scene().occurrence(swirl).is_none());
        host.dispatch_user_action(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        settle(&mut host, &|host| host.session.engine().document().scene().effect(swirl).is_some());
        for pressed in [true, false] {
            host.input(UiInput::Key { latin: None, key: "Escape".into(), pressed, repeat: false, modifiers: Default::default(), editing: false, divider: None }).unwrap();
        }
        settle(&mut host, &|_| true);
        host.dispatch_user_action(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        settle(&mut host, &|host| host.session.engine().document().scene().occurrence(swirl).is_none());
        drop(host);
        layer_render_wgpu::finish_shader_compiler_shutdown();
    }

    #[test]
    fn a_windows_host_whose_stroke_waits_on_memory_frames_only_when_its_renderer_asks() {
        use std::time::{Duration, Instant};
        const MIB: u64 = 1 << 20;
        let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts { host_default_bytes: Some(8 << 30), override_bytes: Some(8 << 30), ..Default::default() });
        let roomy = layer_core::DeviceMemoryFacts { budget_bytes: Some(4 << 30), ..Default::default() };
        let document = layer_ui::new_drawing(4096, 3072, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
        let gpu = layer_render_wgpu::WgpuRasterizer::new_native_headless_in(document.composition().color, roomy, budget.clone()).unwrap();
        let device = gpu.renderer_factory().memory_device();
        let mut native = NativeHost::new(layer_ui::Platform::Windows).unwrap();
        *native.session = UiSession::from_project(Renderer(Some(gpu)), document, layer_ui::BeginSource::Clean, [640, 480], layer_ui::Platform::Windows).unwrap();
        native.startup = Default::default();
        native.resize(640, 480, 1.).unwrap();
        let mut host = crate::test_storage::StoredHost::new(native);
        host.set_wake(std::sync::Arc::new(|| {}));
        host.session.renderer_mut().0.as_mut().unwrap().finish_startup_catalog();
        let clock = std::cell::Cell::new(0);
        let deadline = Instant::now() + Duration::from_secs(240);
        while !host.startup.complete { frame_step(&mut host, &clock, deadline); }
        let presented = std::cell::RefCell::new(PresentedFrames::new(&host));
        let windows_frame = |host: &mut NativeHost| presented.borrow_mut().frame(host, &clock, deadline);
        let serve = |host: &mut NativeHost, window: Duration| presented.borrow_mut().serve(host, &clock, deadline, window);
        host.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::GPen as u32 }).unwrap();
        host.dispatch(UiAction::SetBrushSize { value: 400. }).unwrap();
        serve(&mut host, Duration::from_secs(10));
        let snapshot = || budget.snapshot().devices.into_iter().find(|d| d.device == device).unwrap();
        let before = snapshot();
        let retiring_bytes = 64 * MIB;
        assert!(before.limit_bytes - before.physical_bytes >= retiring_bytes);
        let release = host.session.engine().backend().0.as_ref().unwrap().fixture_hold_retiring_display(retiring_bytes);
        budget.flush_reports();
        let occupied = snapshot().physical_bytes;
        assert_eq!(occupied, before.physical_bytes + retiring_bytes);
        budget.update_device(device, layer_core::DeviceMemoryFacts { fixed_bytes: before.limit_bytes - before.physical_bytes, ..roomy });
        budget.flush_reports();
        assert_eq!(snapshot().limit_bytes, before.physical_bytes);
        let surface = layer_core::Affine(host.session.state().camera.document_to_surface());
        for sample in 0..24u32 {
            let at = surface.map(Point { x: 4096. * (0.2 + 0.6 * sample as f32 / 23.), y: 1600. });
            let phase = match sample { 0 => 1., 23 => 3., _ => 2. };
            pointer(&mut host, 77, 1, 0, &[f64::from(at.x), f64::from(at.y), 0.6, 0., 0., 0., 0., clock.get() as f64, phase], false).unwrap();
            windows_frame(&mut host);
        }
        let waiting = serve(&mut host, Duration::from_secs(2));
        assert!(host.session.engine().has_pending_document_edits() && host.session.engine().metrics().stroke_memory_refusals == 0, "the stroke waits on memory");
        assert!(waiting <= 4, "a stroke waiting on memory drove {waiting} frames that could not admit it");
        release();
        budget.update_device(device, roomy);
        budget.flush_reports();
        serve(&mut host, Duration::from_secs(10));
        assert_eq!(host.session.engine().document().revision, 1, "the stroke commits once room returns");
        assert_eq!(serve(&mut host, Duration::from_secs(2)), 0, "a settled host requested idle frames");
    }

    fn serve_on_wakes(host: &mut NativeHost, woken: &std::sync::mpsc::Receiver<()>, clock: &std::cell::Cell<u64>, deadline: std::time::Instant, done: impl Fn(&NativeHost) -> bool) {
        while !done(host) {
            match host.poll_preparation() {
                layer_render::FrameDemand::Wait => woken.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                    .unwrap_or_else(|_| {
                        let (startup, dirty, demand) = (host.startup, host.dirty, host.session.frame_demand());
                        let gpu = host.session.renderer_mut().0.as_mut().unwrap();
                        let preparation = gpu.frame_preparation_pending();
                        panic!("the host waited without a wake: startup={startup:?}, polled now={:?}, dirty={dirty}, session demand={demand:?}, renderer preparation pending={preparation}, {}",
                            gpu.poll_startup(), host.session.rendering_diagnostics())
                    }),
                layer_render::FrameDemand::WaitUntil(at) => { let _ = woken.recv_timeout(at.saturating_duration_since(std::time::Instant::now())); }
                _ => frame_step(host, clock, deadline),
            }
        }
    }

    #[test]
    fn native_startup_completes_from_wakes_without_polling_frames() {
        let (_reference, mut host) = gpu_host(layer_ui::Platform::Windows, [64; 2]);
        let (woke, woken) = std::sync::mpsc::channel();
        host.set_wake(std::sync::Arc::new(move || { let _ = woke.send(()); }));
        host.session.renderer_mut().0.as_mut().unwrap().finish_startup_catalog();
        let clock = std::cell::Cell::new(0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        frame_step(&mut host, &clock, deadline);
        serve_on_wakes(&mut host, &woken, &clock, deadline, |host| host.startup.complete);
    }

    #[test]
    fn a_tablet_photo_selection_move_at_fit_settles_from_wakes_and_still_drags() {
        use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey, TILE_SIZE};
        let _shutdown = GpuReference(None);
        let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts { total_bytes: Some(5648 << 20), available_bytes: Some(2183 << 20), tablet: true, ..Default::default() });
        let photo = [4248u32, 2832];
        let mut document = layer_ui::new_drawing(photo[0], photo[1], &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
        let [columns, rows] = photo.map(|extent| extent.div_ceil(TILE_SIZE));
        let descriptor = document.composition().color.paint_descriptor();
        let tile = RasterTile::backed(TileBlob::encode(descriptor, &vec![96; descriptor.byte_len([TILE_SIZE; 2]).unwrap()]).unwrap());
        let target = document.active_target().unwrap();
        *document.target_raster_mut(target).unwrap() = RasterRevision::backed(RasterData { watercolor: None,
            tiles: (0..columns * rows).map(|index| (TileKey { plane: RasterPlane::Color, coordinate: [index % columns, index / columns] }, tile.clone())).collect() });
        let gpu = layer_render_wgpu::WgpuRasterizer::new_native_headless_in(document.composition().color, layer_core::DeviceMemoryFacts { unified: true, ..Default::default() }, budget).unwrap();
        let mut native = NativeHost::new(layer_ui::Platform::Android).unwrap();
        *native.session = UiSession::from_project(Renderer(Some(gpu)), document, layer_ui::BeginSource::Clean, [1590, 1060], layer_ui::Platform::Android).unwrap();
        native.startup = Default::default();
        native.resize(1590, 1060, 1.).unwrap();
        let mut host = crate::test_storage::StoredHost::new(native);
        host.set_device_class(layer_ui::DeviceClass::Tablet);
        let (woke, woken) = std::sync::mpsc::channel();
        host.set_wake(std::sync::Arc::new(move || { let _ = woke.send(()); }));
        host.session.renderer_mut().0.as_mut().unwrap().finish_startup_catalog();
        let clock = std::cell::Cell::new(0);
        let within = |seconds| std::time::Instant::now() + std::time::Duration::from_secs(seconds);
        let idle = |host: &NativeHost| host.startup.complete && host.frame_demand() == layer_render::FrameDemand::Wait
            && !host.session.engine().has_pending_document_edits() && host.session.engine().backend().0.as_ref().unwrap().settled();
        let submissions = |host: &NativeHost| host.session.engine().backend().0.as_ref().unwrap().metrics().submissions;
        let contact = |host: &mut NativeHost, deadline: std::time::Instant, path: &dyn Fn(f64) -> [f64; 2]| {
            let [x, y, width, height] = host.session.state().camera.work_area.map(f64::from);
            for sample in 0..=48 {
                let [u, v] = path(f64::from(sample) / 48.);
                let phase = match sample { 0 => 1., 48 => 3., _ => 2. };
                pointer(host, 7, 0, 0, &[x + u * width, y + v * height, 1., 0., 0., 0., 0., clock.get() as f64, phase], false).unwrap();
                frame_step(host, &clock, deadline);
            }
        };
        let deadline = within(120);
        frame_step(&mut host, &clock, deadline);
        serve_on_wakes(&mut host, &woken, &clock, deadline, idle);
        host.dispatch(UiAction::Invoke { command: layer_ui::CommandId::FitCanvas }).unwrap();
        host.dispatch(UiAction::Invoke { command: layer_ui::CommandId::Lasso }).unwrap();
        contact(&mut host, deadline, &|p| { let turn = std::f64::consts::TAU * p; [0.5 + 0.25 * turn.sin(), 0.5 - 0.25 * turn.cos()] });
        serve_on_wakes(&mut host, &woken, &clock, deadline, idle);
        assert!(host.session.engine().document().working.selection.is_some(), "the lasso selects pixels");
        host.dispatch(UiAction::Invoke { command: layer_ui::CommandId::Move }).unwrap();
        serve_on_wakes(&mut host, &woken, &clock, within(30), idle);
        let (revision, before) = (host.session.engine().document().revision, submissions(&host));
        contact(&mut host, deadline, &|p| [0.5 + 0.1 * p, 0.5]);
        assert!(submissions(&host) > before, "the Move drag presents its frames");
        serve_on_wakes(&mut host, &woken, &clock, deadline, idle);
        assert!(host.session.engine().document().revision > revision, "the Move drag commits");
        host.close_wake();
    }

    #[test]
    fn host_thumbnail_service_leaves_gpu_callbacks_to_the_poll_owner() {
        use std::time::Duration;
        let (_reference, mut host) = gpu_host(layer_ui::Platform::Windows, [64; 2]);
        let (holding, held) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let (fired, firing) = std::sync::mpsc::channel();
        {
            let gpu = host.session.engine().backend().0.as_ref().unwrap();
            gpu.on_gpu_done(move || { let _ = holding.send(()); let _ = released.recv_timeout(Duration::from_secs(10)); });
            held.recv_timeout(Duration::from_secs(10)).expect("the poll owner fires the first completion");
            gpu.queue().on_submitted_work_done(move || { let _ = fired.send(std::thread::current().name().map(str::to_owned)); });
        }
        host.layer_thumbnails(std::iter::empty()).unwrap();
        let early = firing.try_recv().ok();
        release.send(()).unwrap();
        assert_eq!(early, None, "a host thread fired a later completion while the poll owner still held an earlier one");
        host.session.engine().backend().0.as_ref().unwrap().on_gpu_done(|| {});
        assert_eq!(firing.recv_timeout(Duration::from_secs(10)).unwrap().as_deref(), Some("capy-gpu-poll"));
    }

    #[test]
    fn native_pen_move_marquee_and_alt_drag_preserve_vector_edits() {
        use layer_ui::{CommandId, FigurePaint, LayerAction, Modifiers, Platform};
        let mut outcomes = Vec::new();
        for platform in [Platform::Windows, Platform::Gtk] {
            for (batched, paint) in [false, true].into_iter().flat_map(|batched| [FigurePaint::Both, FigurePaint::Fill].map(|paint| (batched, paint))) {
                let (_reference, mut host) = gpu_host(platform, [1000, 1000]);
                host.resize(1600, 1200, 1.).unwrap();
                host.dispatch(UiAction::Invoke { command: CommandId::FitCanvas }).unwrap();
                host.dispatch(UiAction::Layer { action: LayerAction::NewVector }).unwrap();
                let layer = host.session.engine().document().working.occurrence.unwrap();
                host.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: layer_ui::LayerCanvasTool::Figure { shape: layer_ui::FigureShape::Rectangle, paint } } }).unwrap();
                let clock = std::cell::Cell::new(1_000_000_000);
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
                while !host.startup.brush_ready || !host.session.paint_ready() { frame_step(&mut host, &clock, deadline); }
                assert_eq!(host.session.engine().document().working.occurrence, Some(layer));
                let drag = |host: &mut NativeHost, from: [f32; 2], to: [f32; 2]| {
                    let transform = layer_core::Affine(host.session.state().camera.document_to_surface());
                    let revision = host.session.state().camera.revision;
                    assert!(host.accepts_pointer_input(revision, 77));
                    let count = if from == to { 2 } else { 22 };
                    let records: Vec<_> = (0..count).flat_map(|i| {
                        let at = transform.map(Point { x: from[0] + (to[0] - from[0]) * i as f32 / (count - 1) as f32, y: from[1] + (to[1] - from[1]) * i as f32 / (count - 1) as f32 });
                        clock.set(clock.get() + 10_000_000);
                        [f64::from(at.x), f64::from(at.y), 0.5, 0., 0., 0., 0., clock.get() as f64, if i == 0 { 1. } else if i + 1 == count { 3. } else { 2. }]
                    }).collect();
                    let batch = PointerBatch { id: 77, tool: 0, button: 0, records: &records, predicted: false, view_revision: revision, device_flags: SampleFlags(0) };
                    if batched { host.pointer_batch(batch).unwrap(); frame_step(host, &clock, deadline); }
                    else {
                        for sample in records.as_chunks::<9>().0 {
                            host.pointer_event(batch.event(sample, [0, 0], false, 0), PointerButton::Primary).unwrap();
                            frame_step(host, &clock, deadline);
                        }
                    }
                };
                drag(&mut host, [400., 400.], [700., 620.]);
                let rectangle = host.session.engine().document().scene().vector_layer(layer).unwrap().paths().next().expect("native figure drag authors the rectangle").1.clone();
                assert!(rectangle.hit([550., 510.], 6.));
                host.dispatch(UiAction::Invoke { command: CommandId::Move }).unwrap();
                assert_eq!(host.session.state().layer_tools.tool, layer_ui::LayerCanvasTool::Move);
                drag(&mut host, [350., 350.], [750., 670.]);
                let marquee = host.session.engine().document().working.vector_items.as_ref().is_some_and(|selection| selection.items.contains(&rectangle.id));
                clock.set(clock.get() + 1_000_000_000);
                drag(&mut host, [550., 510.], [550., 510.]);
                let clicked = host.session.engine().document().working.vector_items.as_ref().is_some_and(|selection| selection.items.contains(&rectangle.id));
                host.dispatch(UiAction::Invoke { command: CommandId::SelectAll }).unwrap();
                assert!(host.session.engine().document().working.vector_items.as_ref().is_some_and(|selection| selection.items.contains(&rectangle.id)));
                let original = host.session.engine().document().scene().vector_layer(layer).unwrap().clone();
                let before = host.session.engine().checkpoint();
                host.input(UiInput::Key { latin: None, key: "alt".into(), pressed: true, repeat: false, modifiers: Modifiers { alt: true, ..Default::default() }, editing: false, divider: None }).unwrap();
                clock.set(clock.get() + 1_000_000_000);
                drag(&mut host, [550., 510.], [900., 510.]);
                host.input(UiInput::Key { latin: None, key: "alt".into(), pressed: false, repeat: false, modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
                let copied = host.session.engine().document().scene().vector_layer(layer).unwrap();
                let original_retained = copied.paths().any(|(_, path)| path == &rectangle);
                let copy = copied.path_count() == 2 && original_retained && host.session.engine().checkpoint() != before;
                let undo = if copy {
                    host.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
                    frame_step(&mut host, &clock, deadline);
                    host.session.engine().checkpoint() == before && host.session.engine().document().scene().vector_layer(layer) == Some(&original)
                } else { false };
                outcomes.push((platform, batched, paint, marquee, clicked, copy, undo));
            }
        }
        assert!(outcomes.iter().filter(|(_, _, paint, ..)| *paint == FigurePaint::Both).all(|(_, _, _, marquee, clicked, copy, undo)| *marquee && *clicked && *copy && *undo), "stroked controls: {outcomes:?}");
        assert!(outcomes.iter().all(|(_, _, _, marquee, clicked, copy, undo)| *marquee && *clicked && *copy && *undo), "platform, batched, paint, marquee, clicked, copied, undo: {outcomes:?}");
    }

    #[test]
    fn native_presentation_waits_for_initial_replacement_and_glass_pipelines() {
        let (_reference,mut host)=gpu_host(layer_ui::Platform::Android,[64;2]);
        for format in [wgpu::TextureFormat::Rgba8UnormSrgb,wgpu::TextureFormat::Bgra8UnormSrgb] {
            let gpu=host.session.engine().backend().0.as_ref().unwrap();
            let held=gpu.hold_compiles();
            let mut presenter=layer_render_wgpu::ViewportPresenter::for_surface(gpu,format,layer_render_wgpu::SdrSurfaceColor::Srgb).unwrap();
            host.dirty=false;
            assert!(!host.prepare_canvas_presentation(&presenter));
            assert!(host.dirty);
            drop(held);
            let gpu=host.session.engine().backend().0.as_ref().unwrap();
            pollster::block_on(presenter.prepare(gpu)).unwrap();
            host.dirty=false;
            assert!(host.prepare_canvas_presentation(&presenter));
            assert!(!host.dirty);
            if format==wgpu::TextureFormat::Rgba8UnormSrgb {
                let gpu=host.session.engine().backend().0.as_ref().unwrap();
                let held=gpu.hold_compiles();
                presenter.set_backdrop(gpu,&[layer_render_wgpu::BackdropRegion {
                    bounds:[4.,4.,32.,32.],radii:[2.;4],shape:layer_render_wgpu::BackdropRegion::SQUIRCLE,..Default::default()
                }],Default::default(),false);
                assert!(!host.prepare_canvas_presentation(&presenter));
                drop(held);
                let gpu=host.session.engine().backend().0.as_ref().unwrap();
                pollster::block_on(presenter.prepare(gpu)).unwrap();
                assert!(host.prepare_canvas_presentation(&presenter));
            }
        }
    }

    #[test]
    fn undrawable_overviews_do_not_hold_canvas_presentation() {
        use scene::{Navigators, NavigatorSlot, SceneDisplay, SlotUnits};
        let (_reference, mut host) = gpu_host(layer_ui::Platform::Windows, [64; 2]);
        host.startup.canvas_ready = true;
        let gpu = host.session.engine().backend().0.as_ref().unwrap();
        let mut presenter = layer_render_wgpu::ViewportPresenter::for_surface(gpu,
            wgpu::TextureFormat::Rgba8UnormSrgb, layer_render_wgpu::SdrSurfaceColor::Srgb).unwrap();
        for (units, bounds) in [(SlotUnits::Logical, [0.,0.,8.,30.]), (SlotUnits::Physical, [0.,0.,30.,16.])] {
            let mut navigators = Navigators::new(units);
            navigators.set(vec![NavigatorSlot { bounds, clip: bounds, order: 0, opacity: 1. }]).unwrap();
            assert_eq!(navigators.count(), 1);
            assert!(navigators.placements(&host, 2.).is_empty());
            assert!(host.compose_scene(&mut presenter, &mut Default::default(), &navigators, &[], None,
                SceneDisplay { scale: 2., headroom: 1., blank_presented: true, compositor_hdr: false }).unwrap().staged);
        }
    }

    #[test]
    fn a_starting_canvas_without_a_picture_sleeps_until_its_renderer_wakes() {
        use layer_render::{CanvasRenderer, FrameDemand};
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        use std::time::{Duration, Instant};
        let (_reference, mut host) = gpu_host(layer_ui::Platform::Windows, [640, 480]);
        let wakes = Arc::new(AtomicUsize::new(0));
        let woken = wakes.clone();
        host.set_wake(Arc::new(move || { woken.fetch_add(1, Ordering::AcqRel); }));
        let gpu = host.session.engine().backend().0.as_ref().unwrap();
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut presenter = layer_render_wgpu::ViewportPresenter::for_surface(gpu, format, layer_render_wgpu::SdrSurfaceColor::Srgb).unwrap();
        pollster::block_on(presenter.prepare(gpu)).unwrap();
        let target = gpu.device().create_texture(&wgpu::TextureDescriptor { label: None, size: wgpu::Extent3d { width: 640, height: 480, depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format, usage: wgpu::TextureUsages::RENDER_ATTACHMENT, view_formats: &[] });
        let navigators = scene::Navigators::new(scene::SlotUnits::Physical);
        let start = Instant::now();
        let (mut work, mut seen, mut frames, mut waiting, mut spins, mut unservable) = (true, 0, 0, 0, 0, 0);
        while !host.session.engine().backend().showing_drawing() || work {
            assert!(start.elapsed() < Duration::from_secs(60), "the canvas never showed after {frames} frames");
            if !work {
                let observed = wakes.load(Ordering::Acquire);
                if observed == seen { std::thread::sleep(Duration::from_millis(1)); continue; }
                seen = observed;
                work = host.poll_preparation() != FrameDemand::Wait;
                continue;
            }
            frames += 1;
            let now = start.elapsed().as_nanos() as u64 + 1;
            host.prepare_canvas_frame(now, now, true).unwrap();
            let waited = host.session.engine().backend().next_frame() == FrameDemand::Wait;
            let demand = host.frame_demand();
            let renderer_waits = waited && host.session.engine().backend().next_frame() == FrameDemand::Wait;
            unservable += usize::from(!host.startup.canvas_ready && !host.dirty && renderer_waits && demand != FrameDemand::Wait);
            let composition = host.compose_scene(&mut presenter, &mut Default::default(), &navigators, &[], None,
                scene::SceneDisplay { scale: 1., headroom: 1., blank_presented: true, compositor_hdr: false }).unwrap();
            let gpu = host.session.engine().backend().0.as_ref().unwrap();
            let waited = gpu.next_frame() == FrameDemand::Wait;
            let withheld = host.withheld_frame(&composition);
            let blocked = composition.ready && waited && gpu.next_frame() == FrameDemand::Wait;
            work = match withheld {
                Some(demand) => {
                    waiting += usize::from(blocked);
                    spins += usize::from(blocked && demand != FrameDemand::Wait);
                    demand != FrameDemand::Wait
                }
                None => {
                    presenter.present(gpu, &target.create_view(&Default::default()), host.session.state().camera.view(), [0.2; 4]).unwrap();
                    host.session.renderer_mut().0.as_mut().unwrap().after_present();
                    host.frame_demand() != FrameDemand::Wait
                }
            };
        }
        assert!(waiting > 0, "the canvas was presentable before its renderer waited on an input");
        assert_eq!(unservable, 0, "the host demanded session work on {unservable} frames before the canvas could run it");
        assert_eq!(spins, 0, "{spins} of {waiting} frames without a picture requested another frame while the renderer waited");
    }

    #[test]
    fn crop_apply_keeps_canvas_size_available_after_deleting_pixels() {
        use layer_ui::CommandId;
        let (_reference, mut host) = gpu_host(layer_ui::Platform::Android, [800, 600]);
        let clock = std::cell::Cell::new(0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let settle = |host: &mut NativeHost| {
            while !host.startup.complete || host.session.frame_demand() != layer_render::FrameDemand::Wait {
                frame_step(host, &clock, deadline);
                assert!(!host.session.rendering_suspended(), "{:?}", host.error);
            }
        };
        settle(&mut host);
        for command in [CommandId::SelectAll, CommandId::FillSelection, CommandId::Deselect, CommandId::RectangleSelect] {
            host.dispatch(UiAction::Invoke { command }).unwrap();
        }
        settle(&mut host);
        host.dispatch(UiAction::Invoke { command: CommandId::Crop }).unwrap();
        host.dispatch(UiAction::SetToolSetting { id: "crop_angle".into(), value: 0.1 }).unwrap();
        host.dispatch(UiAction::Invoke { command: CommandId::ApplyTransform }).unwrap();
        settle(&mut host);
        host.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        settle(&mut host);
        host.dispatch(UiAction::Invoke { command: CommandId::Crop }).unwrap();
        for (id, value) in [("crop_width", 480.), ("crop_height", 360.)] {
            host.dispatch(UiAction::SetToolSetting { id: id.into(), value }).unwrap();
        }
        host.dispatch(UiAction::Invoke { command: CommandId::CropDeleteCroppedPixels }).unwrap();
        host.dispatch(UiAction::Invoke { command: CommandId::ApplyTransform }).unwrap();
        settle(&mut host);
        assert_eq!(host.session.engine().document().composition().size, [480, 360]);
        assert!(host.session.command(CommandId::CanvasSize).enabled);
        host.dispatch(UiAction::Invoke { command: CommandId::CanvasSize }).unwrap();
        assert!(host.session.state().layer_tools.canvas_size.is_some());
    }

    #[test]
    fn turning_a_masked_drawing_presents_the_turned_canvas() {
        use layer_ui::CommandId;
        let mut document = layer_ui::new_drawing(384, 256, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
        document.working.selection = Some(layer_core::Selection::polygon(
            [[0., 0.], [300., 0.], [300., 200.], [0., 200.]].map(|[x, y]| Point { x, y }).to_vec()).unwrap());
        let (_reference, mut host) = gpu_document_host(layer_ui::Platform::Android, document);
        let clock = std::cell::Cell::new(0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let settle = |host: &mut NativeHost| {
            frame_step(host, &clock, deadline);
            while !host.startup.complete || host.dirty || host.session.frame_demand() != layer_render::FrameDemand::Wait
                || host.session.engine().raster_backing_pending()
            {
                frame_step(host, &clock, deadline);
            }
        };
        settle(&mut host);
        host.dispatch(UiAction::Invoke { command: CommandId::MaskSelection }).unwrap();
        settle(&mut host);
        let layer = host.session.engine().document().working.occurrence.unwrap();
        assert!(host.session.engine().document().scene().occurrence(layer).unwrap().mask.is_some());
        host.dispatch(UiAction::Invoke { command: CommandId::RotateImageRight }).unwrap();
        settle(&mut host);
        assert_eq!(host.session.engine().document().composition().size, [256, 384]);
    }

    #[test]
    fn rapid_history_commands_preserve_the_selected_picture_at_fit_and_native_zoom() {
        use layer_ui::CommandId;
        let (_reference, mut host) = gpu_host(layer_ui::Platform::Windows, [768, 512]);
        let clock = std::cell::Cell::new(0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        let settle = |host: &mut NativeHost| {
            frame_step(host, &clock, deadline);
            while !host.startup.complete || host.dirty || host.session.frame_demand() != layer_render::FrameDemand::Wait
                || host.session.engine().raster_backing_pending()
            {
                frame_step(host, &clock, deadline);
            }
        };
        settle(&mut host);
        let probes = [Point { x: 128., y: 128. }, Point { x: 384., y: 256. }];
        let mut states = Vec::new();
        host.dispatch(UiAction::Invoke { command: CommandId::SelectAll }).unwrap();
        for color in [[1., 0., 0., 1.], [0., 1., 0., 1.], [0., 0., 1., 1.]] {
            host.dispatch(serde_json::from_value(json!({"type":"set_color","rgba":color})).unwrap()).unwrap();
            host.dispatch(UiAction::Invoke { command: CommandId::FillSelection }).unwrap();
            settle(&mut host);
            states.push(host.session.engine().checkpoint());
        }
        for zoom in [0.25, 1.] {
            host.dispatch(UiAction::SetZoom { zoom }).unwrap();
            settle(&mut host);
            for selected in [2, 1] {
                if selected == 1 {
                    host.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
                    settle(&mut host);
                }
                let expected = presented(&host, &probes);
                let channel = if selected == 2 { 2 } else { 1 };
                assert!(expected.iter().all(|pixel| pixel[channel] > 240 && pixel[3] == 255), "selected fill: {expected:?}");
                let commands = if selected == 2 {
                    [CommandId::Undo, CommandId::Undo, CommandId::Redo, CommandId::Redo]
                } else {
                    [CommandId::Redo, CommandId::Undo, CommandId::Redo, CommandId::Undo]
                };
                for _ in 0..64 {
                    for command in commands {
                        host.dispatch(UiAction::Invoke { command }).unwrap();
                    }
                }
                settle(&mut host);
                assert_eq!(host.session.engine().checkpoint(), states[selected], "selected history at zoom {zoom}");
                assert_eq!(presented(&host, &probes), expected, "history picture at zoom {zoom}");
            }
            host.dispatch(UiAction::Invoke { command: CommandId::Redo }).unwrap();
            settle(&mut host);
        }
    }

    #[test]
    fn installing_a_native_renderer_prepares_the_current_brush_before_presentation() {
        let reference=layer_render_wgpu::WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        for platform in [layer_ui::Platform::Android,layer_ui::Platform::Windows,layer_ui::Platform::Mac,layer_ui::Platform::Ios] {
            let mut host=NativeHost::new(platform).unwrap();
            let color=host.session.engine().document().composition().color;
            let renderer=GpuContext::of(&reference).rasterizer(color,&RendererOptions::default(),false).unwrap();
            host.replace_renderer(Renderer(Some(renderer))).unwrap();
            let engine=host.session.engine();
            let gpu=engine.backend().0.as_ref().unwrap();
            assert!(!gpu.startup_needs_update(engine.document(),engine.brush(),false),"{platform:?}: installation declares startup without a surface frame");
            assert!(!gpu.has_presentable_frame());
        }
    }

    #[test]
    fn surface_requirements_are_declared_before_installation_admits_the_brush() {
        use crate::scene::{Navigators, SceneDisplay, SlotUnits};
        let reference=layer_render_wgpu::WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let mut host=NativeHost::new(layer_ui::Platform::Android).unwrap();
        let color=host.session.engine().document().composition().color;
        let renderer=GpuContext::of(&reference).rasterizer(color,&RendererOptions::default(),false).unwrap();
        let (_, (presenter, before))=host.replace_renderer_with(Renderer(Some(renderer)), |host| {
            let engine=host.session.engine();
            let gpu=engine.backend().0.as_ref().unwrap();
            let before=gpu.startup_needs_update(engine.document(),engine.brush(),false);
            let mut presenter=layer_render_wgpu::ViewportPresenter::for_surface(gpu,wgpu::TextureFormat::Rgba8UnormSrgb,
                layer_render_wgpu::SdrSurfaceColor::Srgb).map_err(|e|e.to_string())?;
            host.compose_scene(&mut presenter,&mut Default::default(),&Navigators::new(SlotUnits::Physical),
                &[layer_render_wgpu::BackdropRegion {bounds:[0.,0.,32.,32.],radii:[4.;4],shape:layer_render_wgpu::BackdropRegion::SQUIRCLE,..Default::default()}],None,
                SceneDisplay {scale:1.,headroom:1.,blank_presented:false,compositor_hdr:false})?;
            Ok((presenter,before))
        }).unwrap();
        let engine=host.session.engine();
        let gpu=engine.backend().0.as_ref().unwrap();
        let prepared=!gpu.startup_needs_update(engine.document(),engine.brush(),false);
        drop(presenter);
        drop(host);
        drop(reference);
        layer_render_wgpu::finish_shader_compiler_shutdown();
        assert!(before,"surface and chrome declarations precede brush admission");
        assert!(prepared,"installation still prepares the selected brush");
    }

    #[test]
    fn the_first_surface_frame_preserves_a_prepared_drawing() {
        for platform in [layer_ui::Platform::Android, layer_ui::Platform::Windows, layer_ui::Platform::Mac, layer_ui::Platform::Ios] {
            let (_reference, mut host) = gpu_host(platform, [64; 2]);
            let clock = std::cell::Cell::new(0);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
            while !host.startup.complete { frame_step(&mut host, &clock, deadline); }
            host.dispatch(serde_json::from_value(json!({"type":"set_color","rgba":[0.2,0.45,0.8,1]})).unwrap()).unwrap();
            for command in [layer_ui::CommandId::SelectAll, layer_ui::CommandId::FillSelection, layer_ui::CommandId::Deselect] {
                host.dispatch(UiAction::Invoke { command }).unwrap();
            }
            let points = [Point { x: 32., y: 32. }];
            let prepared = loop {
                frame_step(&mut host, &clock, deadline);
                let pixels = presented(&host, &points);
                if i32::from(pixels[0][2]) > i32::from(pixels[0][0]) + 50 { break pixels; }
            };
            let checkpoint = host.session.engine().checkpoint();
            let submitted = host.session.engine().backend().0.as_ref().unwrap().submitted_updates();
            for _ in 0..2 {
                host.prepare_canvas_frame(clock.get(), clock.get(), false).unwrap();
                assert_eq!(presented(&host, &points), prepared, "{platform:?}: an unpresented surface keeps the prepared drawing");
                assert_eq!(host.session.engine().checkpoint(), checkpoint);
            }
            assert_eq!(host.session.engine().backend().0.as_ref().unwrap().submitted_updates(), submitted,
                "{platform:?}: a prepared first frame needs no replacement submission");
            frame_step(&mut host, &clock, deadline);
            assert_eq!(presented(&host, &points), prepared, "{platform:?}: normal frame preparation keeps the drawing");
        }
    }

    #[test]
    fn first_ready_paper_presentation_is_lit_without_an_idle_transition() {
        let mut unlit: Option<Vec<u8>> = None;
        for lit in [false, true] {
            let mut document = layer_ui::new_drawing(128, 128, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
            document.set_paper_texture(layer_core::paper::built_in_paper("rough").unwrap().texture.clone());
            document.set_paper_color(layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.5, 0.5, 0.5, 1.]).unwrap());
            document.set_paper_relief(if lit { 150. } else { 0. });
            let (_reference, mut host) = gpu_document_host(layer_ui::Platform::Windows, document);
            let gpu = host.session.engine().backend().0.as_ref().unwrap();
            gpu.shader_idle(false, false);
            let format = wgpu::TextureFormat::Rgba8UnormSrgb;
            let mut presenter = layer_render_wgpu::ViewportPresenter::for_surface(gpu, format, layer_render_wgpu::SdrSurfaceColor::Srgb).unwrap();
            assert!(!host.startup.complete);
            let clock = std::cell::Cell::new(0);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
            loop {
                frame_step(&mut host, &clock, deadline);
                host.session.engine().backend().0.as_ref().unwrap().shader_idle(false, false);
                host.poll_canvas_presentation(&mut presenter).unwrap();
                let ready = host.prepare_canvas_presentation(&presenter);
                if host.startup.complete && ready && host.session.frame_demand() == layer_render::FrameDemand::Wait
                    && host.session.engine().backend().0.as_ref().unwrap().has_presentable_frame() { break; }
            }
            let gpu = host.session.engine().backend().0.as_ref().unwrap();
            let view = host.session.state().camera.view();
            let surround = host.session.state().palette.surround_linear;
            let texture = gpu.device().create_texture(&wgpu::TextureDescriptor {
                label: Some("first ready paper presentation"), size: wgpu::Extent3d { width: view.width_px, height: view.height_px, depth_or_array_layers: 1 },
                mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC, view_formats: &[],
            });
            let target = texture.create_view(&Default::default());
            presenter.present(gpu, &target, view, surround).unwrap();
            assert_eq!(presenter.paper_lighting_drawn(), lit, "the first ready canvas must use its configured lighting");
            let pixels = |host: &NativeHost| {
                let gpu = host.session.engine().backend().0.as_ref().unwrap();
                let row = (view.width_px * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
                let buffer = gpu.device().create_buffer(&wgpu::BufferDescriptor {
                    label: Some("idle paper readback"), size: u64::from(row * view.height_px),
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false,
                });
                let mut encoder = gpu.device().create_command_encoder(&Default::default());
                encoder.copy_texture_to_buffer(texture.as_image_copy(), wgpu::TexelCopyBufferInfo {
                    buffer: &buffer, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(view.height_px) },
                }, texture.size());
                gpu.queue().submit([encoder.finish()]);
                buffer.slice(..).map_async(wgpu::MapMode::Read, |result| result.unwrap());
                gpu.device().poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(std::time::Duration::from_secs(30)) }).unwrap();
                buffer.slice(..).get_mapped_range().unwrap().to_vec()
            };
            let first = pixels(&host);
            if lit { assert_ne!(&first, unlit.as_ref().unwrap(), "rough gray paper must visibly receive lighting"); }
            else { unlit = Some(first.clone()); }
            let revision = host.session.engine().document().revision;
            host.session.engine().backend().0.as_ref().unwrap().shader_idle(true, false);
            loop {
                host.poll_canvas_presentation(&mut presenter).unwrap();
                let gpu = host.session.engine().backend().0.as_ref().unwrap();
                if !lit || presenter.prepare_paper_lighting(gpu) { break; }
                assert!(std::time::Instant::now() < deadline, "paper lighting did not settle");
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            let gpu = host.session.engine().backend().0.as_ref().unwrap();
            pollster::block_on(presenter.prepare(gpu)).unwrap();
            presenter.present(gpu, &target, view, surround).unwrap();
            assert_eq!(first, pixels(&host), "first ready paper pixels must equal settled paper pixels");
            host.dirty = false;
            for _ in 0..4 {
                host.poll_canvas_presentation(&mut presenter).unwrap();
                assert!(!host.dirty, "paper lighting must not request a late idle presentation");
                assert_eq!(host.session.engine().document().revision, revision);
            }
            assert!(host.startup.complete);
        }
    }

    fn visible_layer_thumbnails(host: &mut NativeHost, pending: impl Fn(&NativeHost)) -> std::collections::BTreeMap<u64, Vec<u8>> {
        const MAX_THUMBNAIL_POLLS: usize = 2000;
        const MAX_ACCEPTED_PENDING: usize = 8;
        let mut slots = host.session.state().layers.iter().filter(|layer| layer.visible && layer.has_thumbnail)
            .map(|layer| (layer.id, None, None)).collect::<Vec<_>>();
        slots.sort_by_key(|slot| format!("{}:content", slot.0));
        assert_eq!(slots.len(), 4);
        let mut serial = 0u64;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        for _ in 0..MAX_THUMBNAIL_POLLS {
            if std::time::Instant::now() >= deadline { break; }
            pending(host);
            let accepted = slots.iter().filter(|slot| slot.1.is_some() && slot.2.is_none()).count();
            let requests = slots.iter().filter(|slot| slot.1.is_none() && slot.2.is_none()).take(MAX_ACCEPTED_PENDING - accepted)
                .map(|slot| { serial += 1; (serial, slot.0) }).collect::<Vec<_>>();
            let reply = host.query(json!({"type":"layer_thumbnails", "requests":requests})).unwrap();
            for accepted in reply["accepted"].as_array().unwrap() {
                let request = accepted.as_u64().unwrap();
                let (_, target) = requests.iter().find(|(id, _)| *id == request).unwrap();
                let slot = slots.iter_mut().find(|slot| slot.0 == *target).unwrap();
                assert!(slot.1.replace(request).is_none());
            }
            for image in reply["images"].as_array().unwrap() {
                let request = image[0].as_u64().unwrap();
                let slot = slots.iter_mut().find(|slot| slot.1 == Some(request)).unwrap();
                assert_eq!((image[1].as_u64(), image[2].as_u64()), (Some(32), Some(32)));
                let bytes = serde_json::from_value::<Vec<u8>>(image[3].clone()).unwrap();
                assert_eq!(bytes.len(), 4096);
                assert!(slot.2.replace(bytes).is_none());
            }
            if slots.iter().all(|slot| slot.2.is_some()) {
                pending(host);
                return slots.into_iter().map(|(id, _, image)| (id, image.unwrap())).collect();
            }
            std::thread::sleep(std::time::Duration::from_millis(reply["wait_ms"].as_u64().unwrap().max(8)));
        }
        let missing = slots.iter().filter(|slot| slot.2.is_none()).map(|slot| (slot.0, slot.1)).collect::<Vec<_>>();
        panic!("visible thumbnails missing while background work remains pending: {missing:?}");
    }

    #[test]
    fn fill_drag_stop_at_colors_keeps_the_press_region_under_its_own_preview() {
        #[derive(Clone, Copy, Debug)]
        enum Drag { Unseen, Previewed, PreviewedThenContinued }
        let (mut outcomes, mut commits) = (Vec::new(), Vec::new());
        for drag in [Drag::Unseen, Drag::Previewed, Drag::PreviewedThenContinued] {
            let document = layer_ui::new_drawing(384, 256, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
            let (_reference, mut host) = gpu_document_host(layer_ui::Platform::Windows, document);
            host.session.renderer_mut().0.as_mut().unwrap().finish_startup_catalog();
            let clock = std::cell::Cell::new(1_000_000_000);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
            let settle = |host: &mut NativeHost| while !host.startup.complete || host.frame_demand() != layer_render::FrameDemand::Wait
                || host.session.engine().has_pending_document_edits() || host.session.holding_input() { frame_step(host, &clock, deadline); };
            settle(&mut host);
            let ink = layer_core::color::source::rgba8_source([384, 256], |x, y| {
                let line = [40, 150, 270].into_iter().any(|left| x >= left && x < left + 90 && (50..170).contains(&y)
                    && (x < left + 6 || x >= left + 84 || !(56..164).contains(&y)));
                if line { [0, 0, 0, 255] } else { [0; 4] }
            });
            host.session.import_layer_source("Reference ink", std::sync::Arc::unwrap_or_clone(ink)).unwrap();
            host.dirty = true;
            settle(&mut host);
            host.dispatch(UiAction::Layer { action: layer_ui::LayerAction::ReferenceSelection }).unwrap();
            host.dispatch(UiAction::Layer { action: layer_ui::LayerAction::New { group: false, clipped: false } }).unwrap();
            for command in [layer_ui::CommandId::Fill, layer_ui::CommandId::FillConnected, layer_ui::CommandId::CloseGapsAuto, layer_ui::CommandId::SelectionReference] {
                host.dispatch(UiAction::Invoke { command }).unwrap();
            }
            host.dispatch(serde_json::from_value(json!({"type":"set_color","rgba":[0.85,0.1,0.05,1.]})).unwrap()).unwrap();
            host.dispatch(UiAction::SetToolSetting { id: "grain_depth".into(), value: 0. }).unwrap();
            assert!(host.session.command(layer_ui::CommandId::StopAtColors).selected);
            settle(&mut host);
            let surface = layer_core::Affine(host.session.state().camera.document_to_surface());
            let record = |[x, y]: [f32; 2], phase: f64, at: u64| {
                let p = surface.map(Point { x, y });
                [f64::from(p.x), f64::from(p.y), 0.5, 0., 0., 0., 0., at as f64, phase]
            };
            let checkpoint = host.session.engine().checkpoint();
            let start = clock.get();
            pointer(&mut host, 71, 1, 0, &record([85., 110.], 1., start), false).unwrap();
            let previewed = |host: &NativeHost| host.session.engine().backend().0.as_ref().unwrap().fill_preview_ready().is_some();
            if !matches!(drag, Drag::Unseen) { while !previewed(&host) { frame_step(&mut host, &clock, deadline); } }
            pointer(&mut host, 71, 1, 0, &record([195., 110.], 2., start + 10_000_000), false).unwrap();
            if matches!(drag, Drag::PreviewedThenContinued) {
                frame_step(&mut host, &clock, deadline);
                let shown = host.session.engine().backend().0.as_ref().unwrap().fill_preview_ready();
                while host.session.engine().backend().0.as_ref().unwrap().fill_preview_ready() == shown { frame_step(&mut host, &clock, deadline); }
            }
            pointer(&mut host, 71, 1, 0, &record([195., 110.], 3., start + 20_000_000), false).unwrap();
            while host.session.engine().checkpoint() == checkpoint { frame_step(&mut host, &clock, deadline); }
            settle(&mut host);
            let document = host.session.engine().document();
            let raster = document.scene().raster(document.active_target().unwrap()).unwrap().wait_data().unwrap();
            let mut tiles: Vec<_> = raster.tiles.iter().filter(|(key, _)| key.plane == layer_core::raster::RasterPlane::Color)
                .map(|(key, tile)| (key.coordinate, tile.wait_backing().unwrap().decode_on_worker().unwrap().to_vec())).collect();
            tiles.sort_by_key(|(coordinate, _)| *coordinate);
            let size = layer_core::raster::TILE_SIZE;
            let alpha = |x: u32, y: u32| tiles.iter().find(|(coordinate, _)| *coordinate == [x / size, y / size])
                .map_or(0, |(_, pixels)| pixels[((y % size * size + x % size) * 4 + 3) as usize]);
            outcomes.push((drag, alpha(85, 110), alpha(195, 110)));
            commits.push(tiles);
        }
        assert!(outcomes.iter().all(|&(_, press, crossed)| press == 255 && crossed == 255), "Fill drag lost a region it crossed: {outcomes:?}");
        assert!(commits.iter().all(|tiles| *tiles == commits[0]), "Fill drag pixels depend on when its preview appeared: {outcomes:?}");
    }

    #[test]
    fn optional_region_preparation_does_not_starve_visible_layer_thumbnails() {
        let mut document = layer_ui::new_drawing(128, 96, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
        for (name, rgba) in [("Red", [220, 40, 30, 255]), ("Blue", [30, 60, 220, 255])] {
            let image = layer_core::color::source::rgba8_source([32, 24], |_, _| rgba);
            let (_, edit) = document.create_object_layer_edit(name, layer_core::authored::ImageObject::new(image.into()), None, 0).unwrap();
            document.apply(edit).unwrap();
        }
        let (_reference, mut host) = gpu_document_host(layer_ui::Platform::Windows, document);
        let clock = std::cell::Cell::new(0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !host.startup.complete || host.session.frame_demand() != layer_render::FrameDemand::Wait { frame_step(&mut host, &clock, deadline); }
        assert!(host.session.engine().backend().next_frame()!=layer_render::FrameDemand::Work);
        host.session.renderer_mut().prepare_regions(Some(&layer_render::RegionPreparation {
            source: layer_render::RegionSource::Composite, reference_count: None, paper: None,
            tolerance: 0., refinement: Default::default(), enclosed: false,
        }));
        let images = visible_layer_thumbnails(&mut host, |host| assert!(host.session.engine().backend().next_frame()==layer_render::FrameDemand::Work));
        assert_eq!(images.len(), 4);
    }

    #[test]
    fn reopened_object_thumbnails_match_layers_while_display_work_is_pending() {
        if layer_core::temp_files::directory().is_err() {
            let directory = std::env::temp_dir().join("capy-layer-host-tests");
            assert!(directory.is_absolute());
            let initialized = layer_core::temp_files::set_directory(directory);
            assert!(layer_core::temp_files::directory().is_ok(), "test temporary storage did not initialize: {initialized:?}");
        }
        let mut document = layer_core::Document::new(layer_core::PortableId::random(), 2133, 1600,
            layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() });
        for (name, extent, rgba, affine) in [
            ("Red", [640, 480], [220, 40, 30, 255], [1., 0., 0., 1., 600., 520.]),
            ("Blue", [480, 360], [30, 60, 220, 255], [0., 1.25, -1.25, 0., 1450., 500.]),
        ] {
            let image = layer_core::color::source::rgba8_source(extent, |_, _| rgba);
            let mut object = layer_core::authored::ImageObject::new(image.into());
            object.affine = layer_core::authored::Affine64(affine);
            let (_, edit) = document.create_object_layer_edit(name, object, None, 0).unwrap();
            document.apply(edit).unwrap();
        }
        let (_reference, mut host) = gpu_document_host(layer_ui::Platform::Windows, document);
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let capture = crate::tasks::capture_document(host.session.engine().document());
        let package = layer_core::package::codec::PreparedPackage::prepare(&capture, None, &cancel).unwrap();
        let mut bytes = std::io::Cursor::new(Vec::new());
        package.write(&mut bytes, &cancel).unwrap();
        bytes.set_position(0);
        let admission = layer_ui::DocumentSessions::<()>::default().admission(&host.session.retained_document_tiles());
        let environment = crate::open::OpenEnvironment::capture(&host.session, admission, RendererOptions::default()).unwrap();
        let imported = environment.read(layer_core::Cancellable { inner: bytes, cancelled: || false },
            layer_ui::ImportIntent::Open, "Two images.capy", &cancel, crate::photo_reader::local).unwrap();
        let layer_ui::ImportOutcome::Editable(imported) = imported else { panic!("saved drawing must reopen for editing") };
        host.session = environment.prepare(imported.project.clone(), || false).unwrap();
        host.startup = Default::default();
        host.document_adopted();
        let clock = std::cell::Cell::new(1_000_000_000);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !host.startup.canvas_ready || !host.session.filter_previews_idle()
            || host.session.engine().has_pending_input() || host.session.engine().backend().next_frame()!=layer_render::FrameDemand::Work
        {
            frame_step(&mut host, &clock, deadline);
        }
        loop {
            let before = (host.session.engine().backend().showing_drawing(), host.session.engine().backend().showing_navigator());
            clock.set(clock.get() + 150_000_000);
            frame_step(&mut host, &clock, deadline);
            if before == (host.session.engine().backend().showing_drawing(), host.session.engine().backend().showing_navigator()) { break; }
        }
        assert!(host.session.engine().backend().next_frame()==layer_render::FrameDemand::Work, "the reopened fixture must retain real display work after transitions finish");
        assert!(!host.session.engine().has_pending_document_edits());
        let gpu = host.session.engine().backend().0.as_ref().unwrap().snapshot_gpu();
        let snapshot = host.session.engine().document().snapshot();
        let mut expected = std::collections::BTreeMap::new();
        for layer in host.session.state().layers.iter().filter(|layer| layer.visible && layer.has_thumbnail) {
            let handle = layer_ui::occurrence_handle(layer.id).unwrap();
            let point = match layer.label.as_str() {
                "Red" => [920, 760], "Blue" => [1225, 800], "Paint" | "Paper" => [100, 100],
                label => panic!("unexpected fixture layer: {label}"),
            };
            let mut canonical = gpu.capture_scene(snapshot.clone(), layer_core::SceneScope::Members(vec![handle].into()), Default::default()).unwrap();
            canonical.capture_window(point, [1; 2]).unwrap();
            let pixel = canonical.preview_document([1; 2], layer_core::color::RgbSpace::Srgb).unwrap().srgb_bytes().unwrap();
            if layer.label == "Paint" { assert_eq!(pixel[3], 0); }
            else { assert_eq!(pixel[3], 255); }
            expected.insert(layer.id, pixel);
        }
        let images = visible_layer_thumbnails(&mut host, |host| {
            assert!(host.session.engine().backend().next_frame()==layer_render::FrameDemand::Work);
            assert!(!host.session.engine().has_pending_document_edits());
        });
        for (id, pixels) in images {
            let canonical = &expected[&id];
            if canonical[3] == 0 {
                let values = pixels.as_chunks::<4>().0.iter().map(|pixel| {
                    assert_eq!(pixel[0], pixel[1]); assert_eq!(pixel[1], pixel[2]); assert_eq!(pixel[3], 255); pixel[0]
                }).collect::<std::collections::BTreeSet<_>>();
                assert!(values.len() > 1, "transparent layer has a checker, not stale artwork");
            } else {
                for y in 8..24 { for x in 8..24 {
                    let pixel = &pixels[(y * 32 + x) * 4..][..4];
                    assert!(pixel.iter().zip(canonical).all(|(a,b)|a.abs_diff(*b) <= 1), "layer {id} differs from its canonical interior: {pixel:?} != {canonical:?}");
                }}
            }
        }
    }

    #[test]
    fn a_maskless_fill_thumbnail_is_admitted_and_tracks_color() {
        let (_reference, mut host) = gpu_host(layer_ui::Platform::Android, [64; 2]);
        let clock = std::cell::Cell::new(0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !host.startup.complete { frame_step(&mut host, &clock, deadline); }
        let fill = layer_ui::occurrence_token(*host.session.engine().document().scene().constant_backdrop().first().unwrap());
        assert_eq!(Some(fill), host.session.engine().document().bottom_paper().map(layer_ui::occurrence_token));
        let mut images = Vec::new();
        loop {
            let (accepted, completed) = host.layer_thumbnails([(1, fill)]).unwrap();
            images.extend(completed);
            if accepted.contains(&1) { break; }
            frame_step(&mut host, &clock, deadline);
        }
        for action in [
            json!({"type":"select_layer","id":fill}),
            json!({"type":"effect","action":{"op":"set","layer":fill,"key":"color","value":{"kind":"color","value":{"space":"Srgb","rgba":[220. / 255.,236. / 255.,251. / 255.,1.]}}}}),
        ] { host.dispatch(serde_json::from_value(action).unwrap()).unwrap(); }
        frame_step(&mut host, &clock, deadline);
        assert!(host.session.background_readback_idle());
        let mut accepted = false;
        while !accepted || images.len() < 2 {
            let requests = (!accepted).then_some((2, fill));
            let (submitted, completed) = host.layer_thumbnails(requests).unwrap();
            accepted |= submitted.contains(&2);
            images.extend(completed);
            if !accepted || images.len() < 2 { frame_step(&mut host, &clock, deadline); }
        }
        images.sort_by_key(|image| image.request_id);
        assert_eq!(images.iter().map(|image| image.request_id).collect::<Vec<_>>(), [1, 2]);
        for (image, expected) in images.iter().zip([[255; 4], [220, 236, 251, 255]]) {
            assert_eq!((image.width, image.height, image.bytes.len()), (32, 32, 4096));
            assert!(image.bytes.as_chunks::<4>().0.iter().all(|pixel| *pixel == expected), "request {}", image.request_id);
        }
        let add_mask = |id| serde_json::from_value(json!({"type":"layer","action":{"op":"add_mask","id":id,"replace":false}})).unwrap();
        assert!(host.dispatch(add_mask(fill)).is_err());
        host.dispatch(serde_json::from_value(json!({"type":"effect","action":{"op":"insert","effect":"solid_color"}})).unwrap()).unwrap();
        let solid = layer_ui::occurrence_token(host.session.engine().document().working.occurrence.unwrap());
        host.dispatch(add_mask(solid)).unwrap();
        let mask = host.session.state().layers.iter().find(|layer| layer.id == solid).unwrap().mask_id.unwrap();
        loop {
            let (_, images) = host.layer_thumbnails([(3, mask)]).unwrap();
            if let Some(image) = images.iter().find(|image| image.request_id == 3) {
                assert!(image.bytes.as_chunks::<4>().0.iter().all(|pixel| *pixel == [255; 4]));
                break;
            }
            frame_step(&mut host, &clock, deadline);
        }
    }
    #[test]
    fn changing_paper_texture_holds_early_strokes_until_the_new_binding_is_ready() {
        let (_reference, mut host) = gpu_host(layer_ui::Platform::Android, [640, 480]);
        let clock = std::cell::Cell::new(0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
        host.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Pencil as u32 }).unwrap();
        while !host.session.paint_ready() { frame_step(&mut host, &clock, deadline); }
        let paper = layer_ui::occurrence_token(host.session.engine().document().bottom_paper().unwrap());
        for choice in [2, 1] {
            host.dispatch(UiAction::SelectLayer { id: paper }).unwrap();
            host.dispatch(UiAction::Effect { action: layer_ui::EffectAction::Set { layer: paper, key: "texture".into(), value: layer_core::EffectValue::Choice(choice) } }).unwrap();
            assert!(!host.session.paint_ready(), "the changed paper binding must prepare before painting");
            let checkpoint = host.session.engine().checkpoint();
            let committed = host.session.engine().metrics().committed_strokes;
            let surface = layer_core::Affine(host.session.state().camera.document_to_surface());
            let records: Vec<f64> = [100., 160., 220.].into_iter().enumerate().flat_map(|(step, x)| {
                let at = surface.map(Point { x, y: 200. });
                [f64::from(at.x), f64::from(at.y), 0.7, 0., 0., 0., 0., (clock.get() + step as u64 * 1_000_000) as f64, step as f64 + 1.]
            }).collect();
            pointer(&mut host, 7, 0, 0, &records, false).unwrap();
            assert!(host.session.holding_input(), "the complete early Down/Move/Up waits for the new paper");
            assert_eq!(host.session.engine().metrics().committed_strokes, committed);
            assert!(!host.session.engine().has_active_stroke());
            while host.session.holding_input() || host.session.engine().frame_demand() != layer_render::FrameDemand::Wait || host.session.engine().has_pending_document_edits() {
                frame_step(&mut host, &clock, deadline);
            }
            assert!(host.session.paint_ready());
            assert!(!host.session.engine().has_active_stroke());
            assert_eq!(host.session.engine().metrics().committed_strokes, committed + 1);
            let doc = host.session.engine().document();
            let Some(layer_core::SourceTarget::Paint(paint)) = doc.drawing_target() else { panic!("paint target") };
            assert!(doc.artwork.paint.get(paint).unwrap().raster.try_data().is_some_and(|data| data.is_ok_and(|data| !data.tiles.is_empty())), "the deferred stroke stores paint");
            assert_ne!(host.session.engine().checkpoint(), checkpoint);
            host.dispatch(UiAction::Invoke { command: layer_ui::CommandId::Undo }).unwrap();
            assert_eq!(host.session.engine().checkpoint(), checkpoint, "one Undo removes exactly the deferred stroke");
        }
    }

    #[test]
    fn a_paper_choice_queued_behind_a_finishing_stroke_prepares_before_the_next_stroke() {
        let (_reference, mut host) = gpu_host(layer_ui::Platform::Android, [640, 480]);
        let clock = std::cell::Cell::new(0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
        host.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Pencil as u32 }).unwrap();
        while !host.startup.brush_ready { frame_step(&mut host, &clock, deadline); }
        for _ in 0..4 { frame_step(&mut host, &clock, deadline); }
        let paper = layer_ui::occurrence_token(host.session.engine().document().bottom_paper().unwrap());
        let start = host.session.engine().checkpoint();
        let committed = host.session.engine().metrics().committed_strokes;
        let contact = |host: &mut NativeHost, y: f32| {
            let surface = layer_core::Affine(host.session.state().camera.document_to_surface());
            let records: Vec<f64> = [100., 160., 220.].into_iter().enumerate().flat_map(|(step, x)| {
                let at = surface.map(Point { x, y });
                [f64::from(at.x), f64::from(at.y), 0.7, 0., 0., 0., 0., (clock.get() + step as u64 * 1_000_000) as f64, step as f64 + 1.]
            }).collect();
            clock.set(clock.get() + 4_000_000);
            pointer(host, 7, 0, 0, &records, false).unwrap();
        };
        contact(&mut host, 200.);
        host.dispatch(UiAction::Effect { action: layer_ui::EffectAction::Set { layer: paper, key: "texture".into(), value: layer_core::EffectValue::Choice(2) } }).unwrap();
        assert_eq!(host.session.engine().checkpoint(), start, "the paper choice waits behind the stroke");
        contact(&mut host, 260.);
        while host.session.engine().metrics().committed_strokes < committed + 2 || host.session.engine().has_active_stroke()
            || host.session.engine().has_pending_document_edits() || host.session.engine().frame_demand() != layer_render::FrameDemand::Wait {
            frame_step(&mut host, &clock, deadline);
        }
        assert_eq!(host.session.engine().metrics().committed_strokes, committed + 2);
        let doc = host.session.engine().document();
        let Some(layer_core::SourceTarget::Paint(paint)) = doc.drawing_target() else { panic!("paint target") };
        assert!(doc.artwork.paint.get(paint).unwrap().raster.try_data().is_some_and(|data| data.is_ok_and(|data| !data.tiles.is_empty())));
        for _ in 0..3 { host.dispatch(UiAction::Invoke { command: layer_ui::CommandId::Undo }).unwrap(); }
        assert_eq!(host.session.engine().checkpoint(), start, "stroke, paper choice and stroke undo one step each");
    }

    #[test]
    fn the_first_eraser_stroke_on_a_new_image_layer_mask_waits_for_its_shaders_and_is_stored() {
        let mut document = layer_ui::new_drawing(640, 480, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
        let image = layer_core::color::source::rgba8_source([960, 720], |x, y| [(x % 256) as u8, (y % 256) as u8, 40, 255]);
        let mut object = layer_core::authored::ImageObject::new(image.into());
        object.affine = layer_core::Affine64([1., 0., 0., 1., -160., -120.]);
        let (layer, edit) = document.create_object_layer_edit("Photo", object, None, 0).unwrap();
        document.apply(edit).unwrap();
        let (_reference, mut host) = gpu_document_host(layer_ui::Platform::Android, document);
        let clock = std::cell::Cell::new(0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !host.startup.brush_ready { frame_step(&mut host, &clock, deadline); }
        host.dispatch(UiAction::Layer { action: layer_ui::LayerAction::AddMask { id: layer_ui::occurrence_token(layer), replace: false } }).unwrap();
        host.dispatch(UiAction::Invoke { command: layer_ui::CommandId::Eraser }).unwrap();
        assert!(!host.session.paint_ready(), "the first mask needs shaders the drawing did not use before");
        let surface = layer_core::Affine(host.session.state().camera.document_to_surface());
        let mut records = Vec::new();
        for (step, x) in [100., 160., 220.].into_iter().enumerate() {
            let at = surface.map(Point { x, y: 200. });
            records.extend([f64::from(at.x), f64::from(at.y), 1., 0., 0., 0., 0., (clock.get() + step as u64 * 1_000_000) as f64, step as f64 + 1.]);
        }
        pointer(&mut host, 7, 0, 0, &records, false).unwrap();
        assert!(host.session.holding_input(), "the stroke waits instead of being dropped");
        while host.session.holding_input() || host.session.engine().has_active_stroke() || host.session.engine().has_pending_document_edits() { frame_step(&mut host, &clock, deadline); }
        for _ in 0..4 { frame_step(&mut host, &clock, deadline); }
        let doc = host.session.engine().document();
        let mask = doc.scene().occurrence(layer).unwrap().mask.clone().unwrap().source;
        assert_eq!(doc.working.target, Some(layer_core::SourceTarget::Coverage(mask)));
        assert_eq!(host.session.engine().metrics().committed_strokes, 1);
        assert!(doc.artwork.coverage.get(mask).unwrap().raster.try_data().is_some_and(|data| data.is_ok_and(|data| !data.tiles.is_empty())), "the erased coverage is stored");
        assert!(host.session.engine().can_undo());
    }
    #[test]
    fn blurring_a_contact_held_for_shaders_finishes_its_prefix_after_readiness() {
        let mut document = layer_ui::new_drawing(640, 480, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
        let mut object = layer_core::authored::ImageObject::new(layer_core::color::source::rgba8_source([200, 150], |_, _| [200, 40, 30, 255]).into());
        object.affine = layer_core::Affine64([1., 0., 0., 1., 100., 100.]);
        let (layer, edit) = document.create_object_layer_edit("Photo", object, None, 0).unwrap();
        document.apply(edit).unwrap();
        let (_reference, mut host) = gpu_document_host(layer_ui::Platform::Android, document);
        let clock = std::cell::Cell::new(0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !host.startup.brush_ready { frame_step(&mut host, &clock, deadline); }
        host.dispatch(UiAction::Layer { action: layer_ui::LayerAction::AddMask { id: layer_ui::occurrence_token(layer), replace: false } }).unwrap();
        assert!(!host.session.paint_ready());
        let checkpoint = host.session.engine().checkpoint();
        let at = layer_core::Affine(host.session.state().camera.document_to_surface()).map(Point { x: 140., y: 140. });
        pointer(&mut host, 7, 1, 0, &[f64::from(at.x), f64::from(at.y), 0.5, 0., 0., 0., 0., clock.get() as f64, 1.], false).unwrap();
        assert!(host.session.holding_input());
        assert!(host.session.command_disabled_reason(layer_ui::CommandId::SaveDocumentAs).is_some());
        assert!(host.input(UiInput::Blur).unwrap().cancel_paint);
        assert!(host.session.holding_input());
        assert!(host.session.command_disabled_reason(layer_ui::CommandId::SaveDocumentAs).is_some());
        while host.session.holding_input() || host.session.engine().has_active_stroke() || host.session.engine().has_pending_document_edits() { frame_step(&mut host, &clock, deadline); }
        for _ in 0..4 { frame_step(&mut host, &clock, deadline); }
        assert!(!host.session.holding_input());
        assert!(!host.session.engine().has_active_stroke());
        assert!(host.session.command_disabled_reason(layer_ui::CommandId::SaveDocumentAs).is_none());
        assert_eq!(host.session.engine().metrics().committed_strokes, 1);
        assert_ne!(host.session.engine().checkpoint(), checkpoint);
        host.dispatch(UiAction::Invoke { command: layer_ui::CommandId::Undo }).unwrap();
        assert_eq!(host.session.engine().checkpoint(), checkpoint);
    }

    #[test]
    fn input_held_for_shaders_keeps_saving_waiting_until_it_is_delivered_or_cancelled() {
        let mut document = layer_ui::new_drawing(640, 480, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
        let mut object = layer_core::authored::ImageObject::new(layer_core::color::source::rgba8_source([200, 150], |_, _| [200, 40, 30, 255]).into());
        object.affine = layer_core::Affine64([1., 0., 0., 1., 100., 100.]);
        let (layer, edit) = document.create_object_layer_edit("Photo", object, None, 0).unwrap();
        document.apply(edit).unwrap();
        let base = document.working.occurrence.unwrap();
        let image = document.scene().object_handle(layer).unwrap();
        let (_reference, mut host) = gpu_document_host(layer_ui::Platform::Android, document);
        host.resize(1280, 960, 1.).unwrap();
        host.dispatch(UiAction::Invoke { command: layer_ui::CommandId::FitCanvas }).unwrap();
        let clock = std::cell::Cell::new(0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !host.startup.brush_ready { frame_step(&mut host, &clock, deadline); }
        let choose = UiAction::Layer { action: layer_ui::LayerAction::Select { id: layer_ui::occurrence_token(layer), mask: false } };
        host.dispatch(UiAction::Layer { action: layer_ui::LayerAction::AddMask { id: layer_ui::occurrence_token(layer), replace: false } }).unwrap();
        host.dispatch(choose.clone()).unwrap();
        host.dispatch(UiAction::Layer { action: layer_ui::LayerAction::Tool { tool: layer_ui::LayerCanvasTool::Move } }).unwrap();
        assert!(!host.session.paint_ready(), "the first mask needs shaders the drawing did not use before");
        host.dispatch(UiAction::SetZoom { zoom: 1. }).unwrap();
        let surface = layer_core::Affine(host.session.state().camera.document_to_surface());
        let contact = |host: &mut NativeHost, id: u64, path: &[([f64; 2], f64)]| {
            let records: Vec<f64> = path.iter().enumerate().flat_map(|(step, ([x, y], phase))| {
                let at = surface.map(Point { x: *x as f32, y: *y as f32 });
                [f64::from(at.x), f64::from(at.y), 0.5, 0., 0., 0., 0., (clock.get() + step as u64 * 1_000_000) as f64, *phase]
            }).collect();
            pointer(host, id, 1, 0, &records, false).unwrap();
        };
        let saving = |host: &NativeHost| host.session.command_disabled_reason(layer_ui::CommandId::SaveDocumentAs).is_none();
        contact(&mut host, 6, &[([140., 140.], 1.), ([155., 150.], 2.), ([170., 160.], 3.)]);
        assert!(!host.session.holding_input() && saving(&host), "cold Move runs immediately without blocking saving");
        for _ in 0..4 { frame_step(&mut host, &clock, deadline); }
        let affine = host.session.engine().document().scene().object(image).unwrap().affine.0;
        assert_eq!(affine[..4], [1., 0., 0., 1.]);
        let [.., x, y] = affine;
        assert!((x - 130.).abs() < 0.5 && (y - 120.).abs() < 0.5, "cold Move shifted the image once: {x}, {y}");

        host.dispatch(UiAction::Layer { action: layer_ui::LayerAction::Select { id: layer_ui::occurrence_token(layer), mask: true } }).unwrap();
        host.dispatch(UiAction::Invoke { command: layer_ui::CommandId::Brush }).unwrap();
        assert!(!host.session.paint_ready(), "mask painting still waits for its shaders");
        contact(&mut host, 7, &[([140., 140.], 1.), ([155., 150.], 2.), ([170., 160.], 3.)]);
        assert!(host.session.holding_input() && !saving(&host), "a held raster mask stroke keeps saving waiting");
        while host.session.holding_input() { frame_step(&mut host, &clock, deadline); }
        assert!(saving(&host), "delivering the stroke releases saving");
        for _ in 0..4 { frame_step(&mut host, &clock, deadline); }
        assert!(host.session.paint_ready());
        assert_eq!(host.session.engine().metrics().committed_strokes, 1);

        host.dispatch(UiAction::Layer { action: layer_ui::LayerAction::Select { id: layer_ui::occurrence_token(base), mask: false } }).unwrap();
        host.dispatch(UiAction::Invoke { command: layer_ui::CommandId::SelectAll }).unwrap();
        host.dispatch(UiAction::Invoke { command: layer_ui::CommandId::FillSelection }).unwrap();
        host.dispatch(UiAction::Layer { action: layer_ui::LayerAction::Tool { tool: layer_ui::LayerCanvasTool::Move } }).unwrap();
        assert!(host.session.engine().raster_backing_pending(), "FillSelection leaves real raster backing pending");
        contact(&mut host, 8, &[([140., 140.], 1.)]);
        assert!(host.session.holding_input() && !saving(&host), "a Move contact held for pending backing keeps saving waiting");
        contact(&mut host, 8, &[([140., 140.], 4.)]);
        assert!(!host.session.holding_input() && saving(&host), "cancelling a held Move contact releases saving");
        while host.session.engine().raster_backing_pending() { frame_step(&mut host, &clock, deadline); }
        host.dispatch(choose.clone()).unwrap();
        contact(&mut host, 9, &[([500., 400.], 1.), ([500., 400.], 3.)]);
        assert!(!host.session.holding_input() && saving(&host), "a contact while ready is never held");
    }
    #[test]
    fn one_undo_restores_the_presented_picture_of_a_moved_object_layer() {
        let mut document = layer_ui::new_drawing(2048, 1536, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
        let mut layers = Vec::new();
        for (name, color, size) in [("Red", [220, 40, 30, 255], [640, 480]), ("Blue", [30, 60, 220, 255], [480, 360])] {
            let mut object = layer_core::authored::ImageObject::new(layer_core::color::source::rgba8_source(size, move |_, _| color).into());
            object.affine = layer_core::Affine64([1., 0., 0., 1., f64::from(1024 - size[0] / 2), f64::from(768 - size[1] / 2)]);
            let (layer, edit) = document.create_object_layer_edit(name, object, None, 0).unwrap();
            document.apply(edit).unwrap();
            layers.push(layer);
        }
        let (_reference, mut host) = gpu_document_host(layer_ui::Platform::Windows, document);
        host.resize(2560, 1528, 1.5).unwrap();
        host.dispatch(UiAction::Invoke { command: layer_ui::CommandId::FitCanvas }).unwrap();
        host.dispatch(UiAction::SetZoom { zoom: 0.226 }).unwrap();
        let clock = std::cell::Cell::new(0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let settle = |host: &mut NativeHost| {
            frame_step(host, &clock, deadline);
            while !host.startup.complete || host.dirty || host.session.holding_input() || host.session.engine().has_pending_document_edits()
                || host.session.frame_demand() != layer_render::FrameDemand::Wait
            {
                frame_step(host, &clock, deadline);
            }
        };
        settle(&mut host);
        host.dispatch(UiAction::Layer { action: layer_ui::LayerAction::Select { id: layer_ui::occurrence_token(layers[1]), mask: false } }).unwrap();
        host.dispatch(UiAction::Layer { action: layer_ui::LayerAction::Tool { tool: layer_ui::LayerCanvasTool::Move } }).unwrap();
        settle(&mut host);
        let probes = [Point { x: 820., y: 620. }, Point { x: 1000., y: 760. }, Point { x: 1300., y: 1000. }, Point { x: 1420., y: 1060. }, Point { x: 1800., y: 1300. }];
        let before = presented(&host, &probes);
        let checkpoint = host.session.engine().checkpoint();
        let surface = layer_core::Affine(host.session.state().camera.document_to_surface());
        for step in 0..=9u64 {
            let t = step.min(8) as f32 / 8.;
            let at = surface.map(Point { x: 900. + 240. * t, y: 700. + 140. * t });
            let phase = match step { 0 => 1., 9 => 3., _ => 2. };
            pointer(&mut host, 7, 1, 0, &[f64::from(at.x), f64::from(at.y), 0.5, 0., 0., 0., 0., clock.get() as f64, phase], false).unwrap();
            frame_step(&mut host, &clock, deadline);
        }
        settle(&mut host);
        let moved = presented(&host, &probes);
        assert_ne!(host.session.engine().checkpoint(), checkpoint, "the drag moves the image");
        assert_ne!(moved, before, "the moved image changes the presented picture");
        host.dispatch(UiAction::Invoke { command: layer_ui::CommandId::Undo }).unwrap();
        settle(&mut host);
        assert_eq!(host.session.engine().checkpoint(), checkpoint, "one Undo restores the image placement");
        assert_eq!(presented(&host, &probes), before, "one Undo restores the presented picture");
    }
    fn presented(host: &NativeHost, points: &[Point]) -> Vec<[u8; 4]> {
        let view = host.session.state().camera.view();
        let gpu = host.session.engine().backend().0.as_ref().unwrap();
        let device = gpu.device();
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("presented warp"), size: wgpu::Extent3d { width: view.width_px, height: view.height_px, depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC, view_formats: &[],
        });
        let mut presenter = layer_render_wgpu::ViewportPresenter::for_surface(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, layer_render_wgpu::SdrSurfaceColor::Srgb).unwrap();
        pollster::block_on(presenter.prepare(gpu)).unwrap();
        presenter.present(gpu, &texture.create_view(&Default::default()), view, host.session.state().palette.surround_linear).unwrap();
        let row = (view.width_px * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: Some("presented warp readback"),
            size: u64::from(row * view.height_px), usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(texture.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(view.height_px) } },
            texture.size());
        gpu.queue().submit([encoder.finish()]);
        buffer.slice(..).map_async(wgpu::MapMode::Read, |result| result.unwrap());
        device.poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(std::time::Duration::from_secs(30)) }).unwrap();
        let bytes = buffer.slice(..).get_mapped_range().unwrap().to_vec();
        let surface = layer_core::Affine(host.session.state().camera.document_to_surface());
        points.iter().map(|point| {
            let at = surface.map(*point);
            let offset = at.y as usize * row as usize + at.x as usize * 4;
            bytes[offset..offset + 4].try_into().unwrap()
        }).collect()
    }
    #[test]
    fn a_warp_drag_released_before_its_meshes_compile_shows_the_warp() {
        use layer_ui::CommandId;
        let (_reference, mut host) = gpu_host(layer_ui::Platform::Mac, [2048, 1536]);
        let clock = std::cell::Cell::new(0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        while !host.startup.complete { frame_step(&mut host, &clock, deadline); }
        let settle = |host: &mut NativeHost| {
            frame_step(host, &clock, deadline);
            while host.dirty || host.session.engine().raster_backing_pending() { frame_step(host, &clock, deadline); }
        };
        host.dispatch(serde_json::from_value(json!({"type":"set_color","rgba":[0.2,0.45,0.8,1]})).unwrap()).unwrap();
        for command in [CommandId::SelectAll, CommandId::FillSelection, CommandId::ZoomOut, CommandId::ZoomOut] {
            host.dispatch(UiAction::Invoke { command }).unwrap();
            settle(&mut host);
        }
        for command in [CommandId::ScaleRotate, CommandId::TransformNearest, CommandId::TransformWarp, CommandId::WarpGridThree] {
            host.dispatch(UiAction::Invoke { command }).unwrap();
            settle(&mut host);
        }
        let [width, height] = host.session.engine().document().composition().size.map(|v| v as f32);
        let node = Point { x: width / 3., y: 0. };
        let probes = [Point { x: node.x + width * 0.08, y: height * 0.06 }, Point { x: width * 0.9, y: height * 0.06 }];
        assert!(presented(&host, &probes).iter().all(|p| p[2] > p[0] + 50), "the filled selection starts blue");
        let surface = layer_core::Affine(host.session.state().camera.document_to_surface());
        let drag = |host: &mut NativeHost, steps: std::ops::RangeInclusive<u32>| {
            let records: Vec<f64> = steps.flat_map(|step| {
                let at = surface.map(Point { x: node.x, y: height * 0.3 * step.min(12) as f32 / 12. });
                let phase = match step { 0 => 1., 13 => 3., _ => 2. };
                [f64::from(at.x), f64::from(at.y), 1., 0., 0., 0., 0., (clock.get() + u64::from(step) * 1_000_000) as f64, phase]
            }).collect();
            pointer(host, 9, 1, 0, &records, false).unwrap();
        };
        drag(&mut host, 0..=2);
        frame_step(&mut host, &clock, deadline);
        drag(&mut host, 3..=13);
        settle(&mut host);
        let [uncovered, kept] = presented(&host, &probes).try_into().unwrap();
        assert!(uncovered.iter().take(3).all(|&c| c > 240), "the bent edge uncovers the paper: {uncovered:?}");
        assert!(kept[2] > kept[0] + 50, "the far edge stays blue: {kept:?}");
    }
    #[test]
    fn thumbnails_in_flight_during_a_renderer_replacement_still_arrive() {
        let mut document = layer_ui::new_drawing(256, 256, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
        let image = layer_core::color::source::rgba8_source([64; 2], |_, _| [20, 200, 40, 255]);
        let (layer, edit) = document.create_object_layer_edit("Photo", layer_core::authored::ImageObject::new(image.into()), None, 0).unwrap();
        document.apply(edit).unwrap();
        let (reference, mut host) = gpu_document_host(layer_ui::Platform::Android, document);
        let clock = std::cell::Cell::new(0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !host.startup.brush_ready { frame_step(&mut host, &clock, deadline); }
        let target = layer_ui::occurrence_token(layer);
        let mut request = 40;
        let request = loop {
            request += 1;
            let (accepted, images) = host.layer_thumbnails([(request, target)]).unwrap();
            if accepted == [request] && images.iter().all(|image| image.request_id != request) { break request; }
            frame_step(&mut host, &clock, deadline);
        };
        let replacement = GpuContext::of(&reference).rasterizer(Default::default(), &RendererOptions::default(), true).unwrap();
        host.session.replace_renderer(Renderer(Some(replacement))).unwrap();
        host.startup = Default::default();
        while !(host.startup.canvas_ready && host.session.background_readback_idle()
            && host.session.engine().backend().0.as_ref().is_some_and(|gpu| gpu.ui_readback_ready())) { frame_step(&mut host, &clock, deadline); }
        host.session.renderer_mut().prepare_moving_layer(Some(layer));
        let (accepted, images) = host.layer_thumbnails(std::iter::empty()).unwrap();
        assert!(accepted.is_empty() && images.is_empty(), "a renderer without a drawn frame cannot preview the image yet");
        host.session.renderer_mut().prepare_moving_layer(None);
        let image = loop {
            frame_step(&mut host, &clock, deadline);
            let (accepted, images) = host.layer_thumbnails(std::iter::empty()).unwrap();
            assert!(accepted.is_empty(), "the resubmitted request is not reported as a new acceptance");
            if let Some(image) = images.into_iter().find(|image| image.request_id == request) { break image; }
        };
        assert_eq!(image.bytes.as_chunks::<4>().0[16 * 32 + 16], [20, 200, 40, 255]);
    }
    #[test]
    fn thumbnail_work_left_for_canvas_frames_wakes_the_host() {
        let mut document = layer_ui::new_drawing(2048, 1024, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
        let image = layer_core::color::source::rgba8_source([1024; 2], |x, y| [x as u8, y as u8, 90, 255]);
        let (layer, edit) = document.create_object_layer_edit("Photo", layer_core::authored::ImageObject::new(image.into()), None, 0).unwrap();
        document.apply(edit).unwrap();
        document.artwork.occurrences.get_mut(layer).unwrap().visible = false;
        let (_reference, mut host) = gpu_document_host(layer_ui::Platform::Android, document);
        let clock = std::cell::Cell::new(0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        assert_eq!(host.layer_thumbnail_wait_ms(), 50);
        assert_eq!(host.query(json!({"type":"layer_thumbnails","requests":[]})).unwrap()["wait_ms"].as_u64(), Some(50), "Preview polling yields while the canvas prepares");
        while !host.startup.brush_ready || host.session.engine().frame_demand() != layer_render::FrameDemand::Wait { frame_step(&mut host, &clock, deadline); }
        let mut woke = false;
        let mut prompt = false;
        loop {
            host.dirty = false;
            let wait_ms = host.layer_thumbnail_wait_ms();
            let reply = host.query(json!({"type":"layer_thumbnails","requests":[[1,layer_ui::occurrence_token(layer)]]})).unwrap();
            assert_eq!(reply["wait_ms"].as_u64(), Some(wait_ms));
            let demand = host.frame_demand() != layer_render::FrameDemand::Wait;
            assert_eq!(reply["canvas_wake"].as_bool(), Some(demand), "The query carries frame demand to its native caller");
            let images = reply["images"].as_array().unwrap();
            woke |= demand;
            prompt |= reply["wait_ms"].as_u64() == Some(0);
            assert!(demand || host.session.engine().frame_demand() == layer_render::FrameDemand::Wait, "work left for frames schedules one");
            if images.iter().any(|image| image[0].as_u64() == Some(1)) { break; }
            while host.frame_demand() != layer_render::FrameDemand::Wait { frame_step(&mut host, &clock, deadline); }
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        assert!(woke, "the thumbnail leaves decoding for canvas frames");
        assert!(prompt, "Idle preview batches resume promptly instead of waiting for a UI refresh");
    }
    #[test]
    fn saved_selection_first_show_resumes_after_its_merge_recipe_completes() {
        use layer_core::authored::{RecordChange,Occurrence,OccurrenceContent};
        use std::sync::{Arc,mpsc};
        let mut document=layer_ui::new_drawing(32,32,&layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
        let saved=RecordChange::insert(&document.artwork.selections,layer_core::SavedSelection {selection:layer_core::Selection::polygon(vec![Point{x:0.,y:0.},Point{x:16.,y:0.},Point{x:16.,y:32.},Point{x:0.,y:32.}]).unwrap()});
        let row=RecordChange::insert(&document.artwork.occurrences,Occurrence::new(OccurrenceContent::Selection(saved.handle),"Saved coverage"));
        let id=row.handle;
        let stack=document.composition().result;
        let mut entries=document.artwork.stacks.get(stack).unwrap().clone();entries.entries.insert(0,id);
        let entries=RecordChange::replace(&document.artwork.stacks,stack,Some(entries)).unwrap();
        document.apply(layer_core::Edit::Batch(vec![layer_core::Edit::SavedSelection(saved),layer_core::Edit::Occurrence(row),layer_core::Edit::Stack(entries)])).unwrap();
        document.working.selection_overlays.visibility.insert(id,false);
        let (_reference,mut host)=gpu_document_host(layer_ui::Platform::Windows,document);
        let clock=std::cell::Cell::new(0);
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(60);
        loop {
            frame_step(&mut host,&clock,deadline);
            if host.startup.complete&&!host.dirty&&host.session.engine().frame_demand()==layer_render::FrameDemand::Wait {break;}
        }
        let view=host.session.state().camera.view();
        let surround=host.session.state().palette.surround_linear;
        let gpu=host.session.engine().backend().0.as_ref().unwrap();
        let mut presenter=layer_render_wgpu::ViewportPresenter::for_renderer(gpu,wgpu::TextureFormat::Rgba8UnormSrgb);
        let hidden=pollster::block_on(presenter.readback_rgba8(gpu,view,surround)).unwrap();
        let (notify,notified)=mpsc::channel();
        host.set_wake(Arc::new(move || {let _=notify.send(());}));
        host.dispatch(UiAction::Layer {action:layer_ui::LayerAction::Visibility {id:layer_ui::occurrence_token(id),value:true}}).unwrap();
        frame_step(&mut host,&clock,deadline);
        while host.poll_preparation()!=layer_render::FrameDemand::Work {
            notified.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())).expect("first-show saved-selection merge completion must resume its visible tint");
        }
        loop {
            frame_step(&mut host,&clock,deadline);
            if host.dirty {continue;}
            if !host.session.engine().backend().0.as_ref().unwrap().frame_preparation_pending() {break;}
            notified.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())).expect("the deferred first-show frame must be resumed by a preparation wake");
            host.poll_preparation();
        }
        host.close_wake();
        let gpu=host.session.engine().backend().0.as_ref().unwrap();
        let shown=pollster::block_on(presenter.readback_rgba8(gpu,view,surround)).unwrap();
        assert!(hidden.bytes!=shown.bytes,"the resumed first-show frame must display its saved-selection tint");
    }
    #[test]
    fn deferred_presentation_recipe_completion_resumes_the_canvas_frame() {
        use std::sync::{Arc,mpsc};
        let (_reference,mut host)=gpu_host(layer_ui::Platform::Windows,[32,32]);
        let clock=std::cell::Cell::new(0);
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(60);
        loop {
            frame_step(&mut host,&clock,deadline);
            if host.startup.complete&&!host.dirty&&host.session.engine().frame_demand()==layer_render::FrameDemand::Wait {break;}
        }
        let (notify,notified)=mpsc::channel();
        host.set_wake(Arc::new(move || {let _=notify.send(());}));
        let gpu=host.session.engine().backend().0.as_ref().unwrap();
        let held=gpu.hold_compiles();
        let mut presenter=layer_render_wgpu::ViewportPresenter::for_surface(gpu,
            wgpu::TextureFormat::Bgra8UnormSrgb,layer_render_wgpu::SdrSurfaceColor::Srgb).unwrap();
        assert!(!host.prepare_canvas_presentation(&presenter));
        assert!(host.dirty);
        drop(held);
        notified.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert!(host.poll_preparation()==layer_render::FrameDemand::Work);
        let gpu=host.session.engine().backend().0.as_ref().unwrap();
        pollster::block_on(presenter.prepare(gpu)).unwrap();
        frame_step(&mut host,&clock,deadline);
        assert!(host.prepare_canvas_presentation(&presenter));
        host.close_wake();
    }
    #[test]
    fn unrelated_thumbnail_validation_completion_does_not_request_a_canvas_frame() {
        use std::sync::{Arc,mpsc};
        let (_reference,mut host)=gpu_host(layer_ui::Platform::Windows,[32,32]);
        let clock=std::cell::Cell::new(0);
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(60);
        loop {
            frame_step(&mut host,&clock,deadline);
            if host.startup.complete&&!host.dirty&&host.session.engine().frame_demand()==layer_render::FrameDemand::Wait
                &&host.session.engine().backend().0.as_ref().unwrap().has_presentable_frame() {break;}
        }
        let target=layer_ui::occurrence_token(host.session.engine().document().working.occurrence.unwrap());
        let (notify,notified)=mpsc::channel();
        host.set_wake(Arc::new(move || {let _=notify.send(());}));
        let gpu=host.session.renderer_mut().0.as_mut().unwrap();
        gpu.configure_ui_previews(layer_core::color::RgbSpace::DisplayP3).unwrap();
        assert!(!gpu.ui_readback_ready(),"the new thumbnail conversion recipe must start cold");
        notified.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        let frames=host.session.engine().metrics().frames;
        let mut needs_frame=host.poll_preparation()==layer_render::FrameDemand::Work;
        let mut accepted=false;
        let image=loop {
            let requests=if accepted {Vec::new()} else {vec![(1,target)]};
            let (submitted,images)=host.layer_thumbnails(requests).unwrap();
            accepted|=submitted.contains(&1);
            needs_frame|=host.poll_preparation()==layer_render::FrameDemand::Work;
            if let Some(image)=images.into_iter().find(|image|image.request_id==1) {break image;}
            assert!(std::time::Instant::now()<deadline,"thumbnail service did not complete without a canvas frame");
            std::thread::sleep(std::time::Duration::from_millis(2));
        };
        host.close_wake();
        assert!(accepted);
        assert!(!image.bytes.is_empty());
        assert_eq!(host.session.engine().metrics().frames,frames);
        assert!(!needs_frame,"unrelated thumbnail Validation completion must service its consumer without dirtying the canvas");
    }
    #[test]
    fn pending_store_decode_releases_frame_demand_and_completion_wakes_the_host() {
        use std::sync::{Arc,Mutex,Condvar,mpsc,atomic::AtomicBool};
        struct HeldReads(Arc<(Mutex<bool>,Condvar)>);
        impl Drop for HeldReads {
            fn drop(&mut self) {
                *self.0.0.lock().unwrap()=true;self.0.1.notify_all();
            }
        }
        let cache=layer_core::tile_io::ReadCache::new(layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts {host_default_bytes:Some(1<<30),override_bytes:Some(1<<30),..Default::default()}));
        let (entered,waiting)=mpsc::channel();
        let open=Arc::new((Mutex::new(false),Condvar::new()));let gate=open.clone();
        let observe=Arc::new(move |_,_| {
            let _=entered.send(());
            let mut released=gate.0.lock().unwrap();while !*released {released=gate.1.wait(released).unwrap();}drop(released);
        });
        let held=HeldReads(open);
        let mut document=layer_ui::new_drawing(32,32,&layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
        let image=layer_core::color::source::rgba8_source([32;2],|_,_|[0,0,255,255]);
        let (layer,edit)=document.create_object_layer_edit("Stored photo",layer_core::ImageObject::new(image.into()),None,0).unwrap();document.apply(edit).unwrap();
        let path=std::env::temp_dir().join(format!("capy-host-wake-{}",layer_core::PortableId::random()));
        let mut store=pollster::block_on(layer_core::package::store_io::test_support::open_observed(&path,cache,observe)).unwrap();
        pollster::block_on(store.make_durable(&layer_core::Editor::new(document.clone()).retained_tiles(),&AtomicBool::new(false))).unwrap();
        let (_reference,mut host)=gpu_document_host(layer_ui::Platform::Android,document);
        let (notify,woken)=mpsc::channel();host.set_wake(Arc::new(move ||{let _=notify.send(());}));
        let clock=std::cell::Cell::new(0);let deadline=std::time::Instant::now()+std::time::Duration::from_secs(60);
        while !host.startup.complete || host.session.engine().frame_demand() != layer_render::FrameDemand::Wait {frame_step(&mut host,&clock,deadline);}
        waiting.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        while woken.try_recv().is_ok() {}
        host.poll_preparation();host.dirty=false;
        assert!(host.poll_preparation() == layer_render::FrameDemand::Wait);assert!(woken.try_recv().is_err());
        *held.0.0.lock().unwrap()=true;held.0.1.notify_all();
        woken.recv_timeout(std::time::Duration::from_secs(10)).unwrap();assert!(host.poll_preparation() == layer_render::FrameDemand::Work);
        let pixels=thumbnail(&mut host,&clock,1,layer_ui::occurrence_token(layer));
        assert_eq!(&pixels[(16*32+16)*4..(16*32+16)*4+4],&[0,0,255,255]);
        host.close_wake();drop(host);drop(store);drop(held);let _=std::fs::remove_dir_all(path);
    }
    fn thumbnail(host: &mut NativeHost, clock: &std::cell::Cell<u64>, request: u64, target: u64) -> Vec<u8> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            while host.session.holding_input() || host.session.engine().frame_demand() != layer_render::FrameDemand::Wait || host.session.engine().has_pending_document_edits() { frame_step(host, clock, deadline); }
            let (_, images) = host.layer_thumbnails([(request, target)]).unwrap();
            if let Some(image) = images.into_iter().find(|image| image.request_id == request) { return image.bytes; }
            frame_step(host, clock, deadline);
        }
    }
    #[test]
    fn a_layer_thumbnail_returns_the_same_bytes_after_a_stroke_is_undone() {
        let (_reference, mut host) = gpu_host(layer_ui::Platform::Windows, [2048, 1536]);
        let clock = std::cell::Cell::new(0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !host.startup.brush_ready || host.session.engine().frame_demand() != layer_render::FrameDemand::Wait { frame_step(&mut host, &clock, deadline); }
        let layer = layer_ui::occurrence_token(host.session.engine().document().working.occurrence.unwrap());
        let original = thumbnail(&mut host, &clock, 1, layer);
        for attempt in 0..4u64 {
            let committed = host.session.engine().metrics().committed_strokes;
            let checkpoint = host.session.engine().checkpoint();
            stroke(&mut host, clock.get()).unwrap();
            let painted = thumbnail(&mut host, &clock, 10 + attempt * 2, layer);
            assert_eq!(host.session.engine().metrics().committed_strokes, committed + 1);
            assert_ne!(host.session.engine().checkpoint(), checkpoint);
            assert!(!host.session.holding_input() && !host.session.engine().has_active_stroke());
            assert_ne!(painted, original, "the stroke changes the thumbnail");
            host.dispatch(UiAction::Invoke { command: layer_ui::CommandId::Undo }).unwrap();
            let undone = thumbnail(&mut host, &clock, 11 + attempt * 2, layer);
            let differing: Vec<_> = original.iter().zip(&undone).enumerate().filter(|(_, (a, b))| a != b).take(8).collect();
            assert!(differing.is_empty(), "attempt {attempt}: Undo restores the thumbnail bytes: {differing:?}");
        }
    }
    #[test]
    fn stroke_publication_matches_the_full_model_delta_without_reparsing_the_model() {
        use layer_ui::{CommandId, LayerAction, UiAction};
        let platform = layer_ui::Platform::Ios;
        let (_reference, mut host) = gpu_host(platform, [1024, 768]);
        let clock = std::cell::Cell::new(0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        let settle = |host: &mut NativeHost| while !host.startup.brush_ready || host.session.holding_input()
            || host.session.engine().frame_demand() != layer_render::FrameDemand::Wait
            || host.session.engine().has_pending_document_edits() { frame_step(host, &clock, deadline); };
        settle(&mut host);
        let extension = |host: &NativeHost| serde_json::to_vec(&json!({"host_status": host.session.state().revision})).unwrap();
        let mut full = ModelUpdates::default();
        let mut publish = |host: &mut NativeHost, context: &str| -> Vec<Value> {
            let mut models = Vec::new();
            loop {
                let splits = model_update::MODEL_SPLITS.with(std::cell::Cell::get);
                let Some(packet) = host.take_model_update_with(ModelLayout::Inline, |host, _| Ok(extension(host))).unwrap() else { return models };
                assert_eq!(model_update::MODEL_SPLITS.with(std::cell::Cell::get), splits, "{context}: publication re-parsed the whole model");
                let value: Value = serde_json::from_slice(&packet).unwrap();
                if value.get("state").is_none() && value.get("model_update").is_none() { continue; }
                let expected = full.publish(extend_update(host.snapshot_bytes().unwrap(), &extension(host))).unwrap();
                assert_eq!(String::from_utf8(packet).unwrap(), String::from_utf8(expected).unwrap(), "{context}");
                models.push(value);
            }
        };
        assert!(publish(&mut host, "initial")[0]["state"].is_object());
        for index in 0..3 {
            stroke(&mut host, clock.get()).unwrap();
            settle(&mut host);
            let models = publish(&mut host, &format!("stroke {index}"));
            assert!(models.iter().any(|model| model["model_update"].as_array().unwrap().iter()
                .any(|change| change[0][0] == "state" && change[0][1] == "layers")), "stroke {index}: {models:?}");
        }
        let layer = layer_ui::occurrence_token(host.session.engine().document().working.occurrence.unwrap());
        for (context, action) in [
            ("undo", UiAction::Invoke { command: CommandId::Undo }),
            ("rename", UiAction::Layer { action: LayerAction::Rename { id: layer, name: "Hatching".into() } }),
            ("tool", UiAction::Invoke { command: CommandId::Eraser }),
            ("workspace", UiAction::RestoreWorkspace { workspace: Box::new(layer_ui::WorkspaceState {
                layout: layer_ui::WorkspacePreset::Painter.layout(platform), ..Default::default() }) }),
        ] {
            host.dispatch(action).unwrap();
            settle(&mut host);
            assert!(!publish(&mut host, context).is_empty(), "{context} publishes a model");
        }
        assert_eq!(host.session.state().layers.iter().filter(|row| row.label == "Hatching").count(), 1);
    }
    #[test]
    fn a_ready_brush_never_reports_preparing_after_its_strokes() {
        use layer_core::DefaultBrushPreset as D;
        let extent = [1024, 768];
        let (_reference, mut host) = gpu_host(layer_ui::Platform::Android, extent);
        let clock = std::cell::Cell::new(0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
        let settled = |host: &NativeHost| host.session.frame_demand() == layer_render::FrameDemand::Wait
            && !host.session.engine().has_pending_document_edits() && !host.session.engine().raster_backing_pending();
        let quiet = |host: &NativeHost, at: String| assert!(host.snapshot()["canvas_notice"].is_null(), "{at}: {}", host.snapshot()["canvas_notice"]);
        for (row, preset) in [D::GPen, D::GPen, D::Pencil, D::Pencil].into_iter().enumerate() {
            host.dispatch(UiAction::SelectBrush { id: preset as u32 }).unwrap();
            while !host.startup.complete || !host.session.paint_ready() || !settled(&host) { frame_step(&mut host, &clock, deadline); }
            for i in 0..24u64 {
                let surface = layer_core::Affine(host.session.state().camera.document_to_surface());
                let at = surface.map(Point { x: extent[0] as f32 * (0.2 + 0.6 * i as f32 / 23.), y: extent[1] as f32 * (0.2 + 0.15 * row as f32) });
                let phase = match i { 0 => 1., 23 => 3., _ => 2. };
                pointer(&mut host, 90, 1, 0, &[f64::from(at.x), f64::from(at.y), 0.6, 0., 0., 0., 0., clock.get() as f64, phase], false).unwrap();
                quiet(&host, format!("{preset:?} stroke {row} sample {i}"));
                frame_step(&mut host, &clock, deadline);
                quiet(&host, format!("{preset:?} stroke {row} frame {i}"));
            }
            while host.session.engine().has_active_stroke() || !settled(&host) {
                frame_step(&mut host, &clock, deadline);
                quiet(&host, format!("{preset:?} stroke {row} after pen-up"));
            }
        }
    }
    #[test]
    fn dry_brushes_never_compile_while_painting_any_pose() {
        use layer_core::DefaultBrushPreset as D;
        for (size, extent) in [(None, [512, 512]), (Some(36.), [512, 512]), (Some(300.), [2048, 2048])] {
            let (_reference, mut host) = gpu_host(layer_ui::Platform::Android, extent);
            let clock = std::cell::Cell::new(0);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(900);
            while !host.startup.brush_ready { frame_step(&mut host, &clock, deadline); }
            for preset in [D::Pencil, D::PointyPencil, D::ShadingPencil, D::Charcoal, D::Chalk, D::PastelBlock, D::Crayon] {
                host.dispatch(UiAction::SelectBrush { id: preset as u32 }).unwrap();
                if let Some(value) = size { host.dispatch(UiAction::SetBrushSize { value }).unwrap(); }
                while !host.session.paint_ready() { frame_step(&mut host, &clock, deadline); }
                for tool in [0, 2] {
                    let surface = layer_core::Affine(host.session.state().camera.document_to_surface());
                    for i in 0..48u64 {
                        let t = i as f32 / 47.;
                        let at = surface.map(Point { x: extent[0] as f32 * (0.2 + 0.6 * t), y: extent[1] as f32 * (0.5 + 0.2 * (t * std::f32::consts::TAU).sin()) });
                        let phase = match i { 0 => 1., 47 => 3., _ => 2. };
                        let record = [f64::from(at.x), f64::from(at.y), 0.02 + 0.98 * f64::from(t), 1.4 * f64::from(t), 0., 0., 0., clock.get() as f64, phase];
                        pointer(&mut host, 80 + u64::from(tool), tool, 0, &record, false).unwrap();
                        frame_step(&mut host, &clock, deadline);
                        assert!(host.session.paint_ready(), "{preset:?} size={size:?} tool={tool} stays prepared while painting");
                    }
                    while host.session.engine().has_active_stroke() { frame_step(&mut host, &clock, deadline); }
                }
            }
        }
    }
    fn pointer(host: &mut NativeHost, id: u64, tool: u8, button: u8, records: &[f64], predicted: bool) -> Result<(), String> {
        host.pointer_batch(PointerBatch {
            id, tool, button, records, predicted,
            view_revision: host.session.state().camera.revision,
            device_flags: SampleFlags::NONE,
        })
    }
    fn stroke(host: &mut NativeHost, start: u64) -> Result<(), String> {
        let [width, height] = host.session.engine().document().composition().size.map(|v| v as f32);
        let surface = layer_core::Affine(host.session.state().camera.document_to_surface());
        let records: Vec<f64> = (0..42u64).flat_map(|i| {
            let phase = match i { 0 => 1., 41 => 3., _ => 2. };
            let at = surface.map(Point { x: width * (0.25 + i as f32 / 82.), y: height * (0.5 + 0.1 * (i as f32 / 6.).sin()) });
            [f64::from(at.x), f64::from(at.y), 1., 0., 0., 0., 0., (start + i * 1_000_000) as f64, phase]
        }).collect();
        pointer(host, 77, 1, 0, &records, false)
    }

    #[test]
    fn command_reason_queries_current_input_while_published_commands_stay_stable() {
        let _shutdown = GpuReference(None);
        let mut host = NativeHost::new(layer_ui::Platform::Android).unwrap();
        host.session.renderer_mut().0 = Some(layer_render_wgpu::WgpuRasterizer::new_native_headless(Default::default()).unwrap().into());
        let query = json!({"type": "command_reason", "command": "add_layer"});
        assert!(host.query(query.clone()).unwrap().is_null());
        let commands = host.session.state().commands.clone();
        let mut event = PenEvent {
            device_id: 1, sequence: 1, timestamp_ns: 1,
            view_revision: host.session.state().camera.revision,
            surface_position: layer_core::Point { x: 50., y: 50. }, pressure: 1.,
            tilt_radians: [0.; 2], twist_radians: 0., distance: 0.,
            phase: PenPhase::Down, tool: ToolKind::Pen, flags: SampleFlags::PRIMARY,
        };
        host.session.pen(event);
        assert_eq!(host.session.state().commands, commands);
        assert_eq!(host.query(query.clone()).unwrap(), json!("Finish the canvas interaction first"));
        event.phase = PenPhase::Up; event.sequence = 2; event.timestamp_ns = 2; event.pressure = 0.;
        host.session.pen(event);
        assert_eq!(host.query(query.clone()).unwrap(), json!("Finish the canvas interaction first"));
        host.session.frame(3, 3).unwrap();
        assert!(host.query(query).unwrap().is_null());
    }
    #[test]
    fn layer_drop_query_preserves_surface_normalized_target_and_epoch() {
        use layer_ui::{EffectAction,LayerAction,Platform};
        let mut host=NativeHost::new(Platform::Android).unwrap();
        *host.session=UiSession::new(Renderer::default(),layer_ui::new_drawing(32,32,&layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap(),[1,1],Platform::Android).unwrap();
        let rows=&host.session.state().layers;let ink=rows[0].id;let paper=rows[1].id;
        host.dispatch(UiAction::Layer{action:LayerAction::New{group:false,clipped:false}}).unwrap();
        let id=host.session.state().layers.iter().find(|row|row.editing).unwrap().id;
        let epoch=host.session.state().document_file.epoch;let revision=host.session.engine().document().revision;
        for surface in [None,Some("row")] {
            let mut query=json!({"type":"layer_drop","epoch":epoch,"id":id,"target":ink,"fraction":1.});
            if let Some(surface)=surface{query["surface"]=json!(surface);}
            assert_eq!(host.query(query).unwrap(),json!({"epoch":epoch,"target":paper,"position":"above","effect_owner":null}));
        }
        assert_eq!(host.session.engine().document().revision,revision);
        host.dispatch(UiAction::Effect{action:EffectAction::Insert{effect:"curves".into()}}).unwrap();
        let effect=host.session.state().layers.iter().find(|row|row.editing).unwrap().id;
        let revision=host.session.engine().document().revision;
        let query=json!({"type":"layer_drop","epoch":epoch,"id":effect,"target":ink,"fraction":0.5,"surface":"thumbnail"});
        assert_eq!(host.query(query.clone()).unwrap(),json!({"epoch":epoch,"target":ink,"position":"attach","effect_owner":ink}));
        let mut stale=query.clone();stale["epoch"]=json!(epoch+1);
        assert_eq!(host.query(stale).unwrap(),json!({"epoch":epoch,"target":null,"position":null,"effect_owner":null}));
        let mut invalid=query;invalid["surface"]=json!("unknown");assert!(host.query(invalid).is_err());
        assert_eq!(host.session.engine().document().revision,revision);
        host.dispatch(UiAction::Layer{action:LayerAction::Clip{id,value:true}}).unwrap();
        let revision=host.session.engine().document().revision;
        for (target,fraction) in [(id,1.),(ink,0.)] {
            assert_eq!(host.query(json!({"type":"layer_drop","epoch":epoch,"id":effect,"target":target,"fraction":fraction,"surface":"row"})).unwrap(),json!({"epoch":epoch,"target":ink,"position":"above","effect_owner":ink}));
        }
        assert_eq!(host.session.engine().document().revision,revision);
    }

    #[test]
    fn object_layer_menu_query_keeps_layer_context_and_selection() {
        use layer_core::color::source::{SourceBuilder,SourceChannels,SourceInterpretation};
        let localizer=layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let mut document=layer_ui::new_drawing(32,32,&localizer).unwrap();
        let mut builder=SourceBuilder::new([4;2],SourceInterpretation{channels:SourceChannels::Rgba,depth:layer_core::color::SampleDepth::U8,profile:Default::default(),profile_assumed:false},1<<20).unwrap();
        for _ in 0..4 { builder.push_row(&[255;16]).unwrap(); }
        let image=layer_core::authored::Image::new(std::sync::Arc::new(builder.finish().unwrap()));
        let (layer,edit)=document.create_object_layer_edit("Photo",layer_core::ImageObject::new(image),None,0).unwrap();document.apply(edit).unwrap();
        let object=document.scene().object_handle(layer).unwrap();
        let reference=GpuReference::new();
        let gpu=GpuContext::of(&reference).rasterizer(Default::default(),&RendererOptions::default(),true).unwrap();
        let mut host=NativeHost::new(layer_ui::Platform::Android).unwrap();
        *host.session=UiSession::from_project(Renderer(Some(gpu)),document,layer_ui::BeginSource::Clean,[640,480],layer_ui::Platform::Android).unwrap();
        let id=layer_ui::occurrence_token(layer);
        let before=host.session.engine().document().working.clone();
        let menu=host.query(json!({"type":"layer_menu","id":id,"mask":false})).unwrap();
        assert_eq!(menu,json!(host.session.layer_menu(id,false).unwrap()));
        assert!(menu["sections"].as_array().is_some_and(|sections|!sections.is_empty()));
        assert_eq!(host.session.engine().document().working,before,"querying a menu does not change selection");
        host.dispatch(UiAction::Layer{action:layer_ui::LayerAction::Context{id,mask:false}}).unwrap();
        let working=&host.session.engine().document().working;
        assert_eq!(working.occurrence,Some(layer));
        assert_eq!(working.layer_selection,[layer].into());
        assert_eq!(host.session.engine().document().selected_objects(),[object].into());
        assert!(host.query(json!({"type":"layer_menu","id":layer_ui::object_token(object),"mask":false})).is_err());
    }

    #[test]
    fn requests_query_does_not_consume_publications() {
        let mut host = NativeHost::new(layer_ui::Platform::Android).unwrap();
        host.take_model_update_bytes().unwrap();
        host.dispatch(UiAction::Invoke {
            command: layer_ui::CommandId::ImportImage,
        })
        .unwrap();
        let query = json!({"type": "requests"});
        let requests = host.query(query.clone()).unwrap();
        assert_eq!(host.query(query).unwrap(), requests);
        assert!(
            requests
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["kind"]["type"] == "document")
        );
        let update: Value =
            serde_json::from_slice(&host.take_model_update_bytes().unwrap().unwrap()).unwrap();
        assert!(update.to_string().contains("requests"), "{update}");
    }
    #[test]
    fn application_menus_follow_actions_without_entering_camera_patches() {
        use layer_ui::{ApplicationMenu, CommandId, Platform};
        for platform in [Platform::Android, Platform::Ios, Platform::Mac, Platform::Windows] {
            let mut host = NativeHost::new(platform).unwrap();
            host.resize(1200, 900, 1.).unwrap();
            let menus = host.take_value().unwrap()["application_menus"].clone();
            assert_eq!(menus.as_array().unwrap().len(), ApplicationMenu::ALL.len());
            for (id, menu) in ApplicationMenu::ALL
                .into_iter()
                .zip(menus.as_array().unwrap())
            {
                let expected =
                    json!({"id":id,"label":id.canonical_label(),"model":host.session.application_menu(id)});
                assert_eq!(
                    host.query(json!({"type":"application_menu","menu":id}))
                        .unwrap(),
                    expected["model"]
                );
                assert_eq!(*menu, expected);
            }
            assert_eq!(
                menus.as_array().unwrap().iter().map(|menu| menu["id"].as_str().unwrap()).collect::<Vec<_>>(),
                ["file", "edit", "image", "layer", "select", "filter", "view", "window"]
            );
            assert!(host.take_value().is_none());
            host.dispatch(UiAction::Invoke {
                command: CommandId::SelectAll,
            })
            .unwrap();
            let next = host.take_value().unwrap();
            let select = next["application_menus"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["id"] == "select")
                .unwrap();
            assert!(
                select["model"]["sections"][0][1]["enabled"]
                    .as_bool()
                    .unwrap()
            );
            host.dispatch(UiAction::Invoke { command: CommandId::ZoomOut }).unwrap();
            let first_navigation = host.take_value().unwrap();
            assert!(first_navigation["state"]["camera"].is_object());
            assert!(first_navigation.get("application_menus").is_some());
            assert!(host.session.command(CommandId::PreviousView).enabled);
            host.dispatch(UiAction::Invoke { command: CommandId::ZoomIn }).unwrap();
            let camera = host.take_value().unwrap();
            assert!(camera.get("camera").is_some());
            assert!(
                camera.get("application_menus").is_none(),
                "No menu rebuild at camera input rate"
            );
            for link in [
                layer_ui::ApplicationLink::Website,
                layer_ui::ApplicationLink::SourceCode,
            ] {
                assert_eq!(
                    host.query(json!({"type":"application_link", "link":link}))
                        .unwrap(),
                    link.url()
                );
            }
        }
    }
    #[test]
    fn drawer_measure_query_prepares_every_width_and_toolbar_without_heights() {
        use layer_ui::{Bounds, HeaderItem, HeaderZone, Panel, ToolbarControl};
        let mut host=NativeHost::new(layer_ui::Platform::Windows).unwrap();
        for viewport in [[1600.,1000.],[640.,500.]] {
            for panel in [Panel::Toolbar,Panel::Color,Panel::Layers] {
                let mut workspace=layer_ui::WorkspaceState::default();
                let group=workspace.layout.panel_group(Panel::Brushes).unwrap();
                let header=if panel==Panel::Toolbar {
                    workspace.layout.move_panel(viewport,panel,layer_ui::DockTarget::Tab {group,index:None}).unwrap();
                    workspace.layout.set_column_collapsed(group,true,viewport).unwrap();
                    None
                } else {
                    workspace.layout.header.add(HeaderZone::Right,None,&[HeaderItem::Tool {control:ToolbarControl::Panel {panel}}]).unwrap();
                    Some(workspace.layout.header.entries().last().unwrap().id)
                };
                host.dispatch(UiAction::RestoreWorkspace {workspace:Box::new(workspace)}).unwrap();
                host.resize(viewport[0] as u32,viewport[1] as u32,1.).unwrap();
                let column=if let Some(id)=header {
                    host.dispatch(UiAction::MeasureHeader {height:48.,items:vec![layer_ui::HeaderItemBounds {id,
                        bounds:Bounds {x:viewport[0]-60.,y:0.,width:36.,height:48.}}], menu: None}).unwrap();
                    host.dispatch(UiAction::ActivateHeaderItem {id}).unwrap();
                    None
                } else {
                    let column=host.session.layout(viewport).collapsed.into_iter().find(|c|c.groups.iter().any(|g|g.group==group)).unwrap().id;
                    host.dispatch(UiAction::Customize {action:layer_ui::CustomizationAction::SetColumnDrawers {column,drawers:true}}).unwrap();
                    host.dispatch(UiAction::Customize {action:layer_ui::CustomizationAction::ToggleColumnDrawer {group,panel}}).unwrap();
                    let layer_ui::DrawerAnchor::Column {column,..}=host.session.state().customization.column_drawers[0].anchor else {panic!()};
                    Some(column)
                };
                let prepared=host.query(json!({"type":"drawer_measure","column":column})).unwrap();
                assert!(prepared["measure"].is_object());
                if panel==Panel::Toolbar {assert!(prepared["toolbars"].as_array().unwrap().iter().any(|toolbar|toolbar["panel"]=="toolbar" && toolbar["layout"]["content_height"].as_f64().unwrap()>0.));}
                for height in [60.,800.] {
                    let count=prepared["measure"]["placement"]["columns"].as_array().unwrap().len();
                    let heights=vec![height;count];
                    let placed=layer_ui::drawer_frame(&json!({"measure":prepared["measure"],"heights":heights,"progress":1}).to_string()).unwrap();
                    let expected=host.query(json!({"type":"drawer","column":column,"heights":heights,"progress":1})).unwrap();
                    assert_eq!(placed,expected);
                    assert_eq!(host.query(json!({"type":"drawer_measure","column":column})).unwrap(),prepared);
                }
                if panel==Panel::Layers {
                    let metric=json!({"fixed_height":80,"unit_height":40});
                    let sizes=layer_ui::drawer_frame(&json!({"measure":prepared["measure"],"progress":1,
                        "layer":{"measurement":metric,"rows":host.session.state().layers.len(),"viewport_height":viewport[1],"properties_height":120}}).to_string()).unwrap();
                    assert_eq!(sizes["sizes"],host.query(json!({"type":"layer_drawer_sizing","measurement":metric,"properties_height":120})).unwrap());
                }
            }
        }
    }

    #[test]
    fn drawer_queries_measure_and_close_after_the_model_is_removed() {
        use layer_ui::{CustomizationAction, Panel, ToolbarControl};
        let mut host = NativeHost::new(layer_ui::Platform::Windows).unwrap();
        host.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(layer_ui::WorkspaceState::default()) }).unwrap();
        host.resize(1600, 1000, 1.).unwrap();
        let tile = host.session.state().workspace.layout.panel(Panel::Toolbar).unwrap().tiles()
            .iter().find(|t| t.control == ToolbarControl::Color).unwrap().id;
        host.dispatch(UiAction::ActivateTile { panel: Panel::Toolbar, tile }).unwrap();
        assert!(host.query(json!({"type":"drawer","heights":[],"progress":1})).unwrap().is_null());
        let open = host.query(json!({"type":"drawer","heights":[360],"progress":1})).unwrap();
        let placement = open["placement"].clone();
        let width = host.session.state().customization.drawer.as_ref().unwrap()
            .placed_column_widths(&host.session.layout_resolve_input(), [1600., 1000.]).unwrap()[0];
        assert_eq!(placement["bounds"]["width"], width);
        assert_eq!(placement["bounds"]["height"], 360.);
        assert!(open["connection"].is_object());
        let revision = host.session.engine().document().revision;
        host.dispatch(UiAction::Customize { action: CustomizationAction::CloseExpanded }).unwrap();
        assert!(host.session.state().customization.drawer.is_none());
        for progress in [0., 1.] {
            let closed = host.query(json!({"type":"drawer","heights":[360],"progress":progress,"from":placement,"closing":true})).unwrap();
            if progress == 0. { assert_eq!(closed["placement"]["bounds"], placement["bounds"]); }
            else { assert_eq!(closed["placement"]["bounds"]["height"], 0.); }
        }
        assert_eq!(host.session.engine().document().revision, revision);

        let mut narrow_layout = layer_ui::WorkspacePreset::Painter.layout(layer_ui::Platform::Windows);
        let narrow_vp = [500., 900.];
        let bar = narrow_layout.add_toolbar(None, "LargeColor", &[ToolbarControl::Color]).unwrap();
        narrow_layout.move_panel(narrow_vp, bar, layer_ui::DockTarget::Edge { edge: layer_ui::Edge::Left, outer: false }).unwrap();
        narrow_layout.set_tile_style(bar, layer_ui::TileStyle::Large, narrow_vp).unwrap();
        let narrow_tile = narrow_layout.panel(bar).unwrap().tiles()[0].id;
        host.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(layer_ui::WorkspaceState { layout: narrow_layout, ..layer_ui::WorkspaceState::default() }),
        }).unwrap();
        host.resize(500, 900, 1.).unwrap();
        host.dispatch(UiAction::ActivateTile { panel: bar, tile: narrow_tile }).unwrap();
        let narrow_open = host.query(json!({"type":"drawer","heights":[400],"progress":1})).unwrap();
        let narrow_width = host.session.state().customization.drawer.as_ref().unwrap()
            .placed_column_widths(&host.session.layout_resolve_input(), narrow_vp).unwrap()[0];
        assert!(narrow_width < layer_ui::DrawerScale::from_tile_height(72.).color_drawer_width());
        assert_eq!(narrow_open["placement"]["bounds"]["width"], narrow_width);
    }

    #[test]
    fn android_drawer_queries_follow_collapsed_toolbar_measurements() {
        let mut app = NativeHost::new(layer_ui::Platform::Android).unwrap();
        app.resize(2880, 1800, 1.75).unwrap();
        let group = app
            .session
            .state()
            .workspace
            .layout
            .panel_group(layer_ui::Panel::Brushes)
            .unwrap();
        app.dispatch(serde_json::from_value(json!({"type":"move_panel", "panel":"toolbar", "target":{"kind":"tab","group":group}, "viewport":app.logical})).unwrap()).unwrap();
        app.dispatch(serde_json::from_value(json!({"type":"customize", "action":{"type":"set_column_collapsed","group":group,"collapsed":true}})).unwrap()).unwrap();
        let column = app
            .session
            .state()
            .workspace
            .layout
            .collapsed_column_for_group(group)
            .unwrap();
        app.dispatch(serde_json::from_value(json!({"type":"customize", "action":{"type":"set_column_drawers","column":column,"drawers":true}})).unwrap()).unwrap();
        app.dispatch(serde_json::from_value(json!({"type":"customize", "action":{"type":"toggle_column_drawer","group":group,"panel":"toolbar"}})).unwrap()).unwrap();
        let tile = app
            .session
            .state()
            .workspace
            .layout
            .panel(layer_ui::Panel::Toolbar)
            .unwrap()
            .tiles()[0]
            .id;
        app.dispatch(serde_json::from_value(json!({"type":"measure_drawer_tiles", "measurements":[{"column":column,"anchor":{"panel":"toolbar","tile":tile},"bounds":{"x":80.,"y":100.,"width":36.,"height":36.}}]})).unwrap()).unwrap();
        app.dispatch(serde_json::from_value(json!({"type":"customize", "action":{"type":"toggle_tool_drawer","anchor":{"panel":"toolbar","tile":tile}}})).unwrap()).unwrap();
        let query = json!({"type":"drawer","heights":[900.,200.],"progress":1.});
        let first = app.query(query.clone()).unwrap();
        assert_eq!(first["placement"]["anchor"]["y"], 100.);
        assert!(first["connection"].is_object());
        let projected=app.query(json!({"type":"drawer_measure","tiles":[{"column":column,
            "anchor":{"panel":"toolbar","tile":tile},"bounds":{"x":90.,"y":40.,"width":36.,"height":36.}}]})).unwrap();
        assert_eq!(projected["measure"]["placement"]["anchor"]["x"],90.);
        assert_eq!(projected["measure"]["placement"]["anchor"]["y"],40.);
        assert_eq!(app.query(query.clone()).unwrap()["placement"]["anchor"]["y"],100.);

        app.dispatch(serde_json::from_value(json!({"type":"measure_drawer_tiles", "measurements":[{"column":column,"anchor":{"panel":"toolbar","tile":tile},"bounds":{"x":80.,"y":60.,"width":36.,"height":20.}}]})).unwrap()).unwrap();
        assert_eq!(
            app.query(query.clone()).unwrap()["placement"]["anchor"]["height"],
            20.
        );
        app.dispatch(
            serde_json::from_value(json!({"type":"measure_drawer_tiles", "measurements":[]}))
                .unwrap(),
        )
        .unwrap();
        assert!(
            app.query(query).unwrap().is_null(),
            "A clipped-out tile has no child drawer"
        );
    }

    #[test]
    fn service_observation_survives_native_snapshot_publication() {
        let mut app = NativeHost::new(layer_ui::Platform::Windows).unwrap();
        app.take_service_changes();
        app.dispatch(UiAction::SetBrushSize { value: 42. }).unwrap();
        let revision = app.session.state().revision;
        app.take_update_bytes().unwrap();
        let changes = app.take_service_changes();
        assert_ne!(changes & layer_ui::regions::BRUSH, 0);
        assert_eq!(app.take_service_changes(), 0);
        assert_eq!(app.session.state().revision, revision);
        app.dispatch(UiAction::SetBrushSize { value: 63. }).unwrap();
        assert_ne!(app.take_service_changes() & layer_ui::regions::BRUSH, 0);
    }

    #[test]
    fn native_navigation_preserves_camera_patches_and_rejects_nonfinite_input() {
        let mut app = NativeHost::new(layer_ui::Platform::Mac).unwrap();
        app.resize(2400, 1800, 2.0).unwrap();
        app.take_value().unwrap();
        let anchor = [1200., 900.];
        let before = app.session.state().camera.clone();
        app.scroll(anchor, [30., -20.], 2., false, false).unwrap();
        let patch = app.take_value().unwrap();
        assert!(
            patch.get("state").is_none(),
            "Wheel pan must not rebuild all editor models"
        );
        assert_ne!(patch["camera"], json!(before));
        let zoom = app.session.state().camera.zoom;
        app.gesture(anchor, 1.5, 0.2, true).unwrap();
        assert!((app.session.state().camera.zoom - zoom * 1.5).abs() < 0.0001);
        assert!(app.take_value().unwrap().get("state").is_none());
        app.dispatch(UiAction::Preferences { action: layer_ui::PreferenceAction::Edit {
            id: layer_ui::PreferenceId::RotateWithTwoFingers, value: layer_ui::PreferenceValue::Bool(false),
        }}).unwrap();
        let before = app.session.state().camera.clone();
        app.gesture(anchor, 1.2, 0.5, true).unwrap();
        assert_eq!(app.session.state().camera.rotation, before.rotation);
        assert!((app.session.state().camera.zoom - before.zoom * 1.2).abs() < 0.0001);
        let camera = json!(app.session.state().camera);
        assert!(
            app.scroll(anchor, [f32::NAN, 0.], 2., false, false)
                .is_err()
        );
        assert!(app.gesture(anchor, 0., 0., true).is_err());
        assert_eq!(json!(app.session.state().camera), camera);
        app.dispatch(UiAction::SetBrushSize { value: 42. }).unwrap();
        app.scroll(anchor, [0., 1.], 2., false, false).unwrap();
        assert_eq!(
            app.take_value().unwrap()["state"]["brush"]["diameter"],
            42.
        );
    }
    #[test]
    fn filter_preview_geometry_before_gpu_attachment_is_optional() {
        let mut app = NativeHost::new(layer_ui::Platform::Android).unwrap();
        let response = app
            .query(json!({"type":"filter_previews",
            "filters":["curves"]}))
            .unwrap();
        assert_eq!(response["pending"], false);
        assert_eq!(response["requests"], 0);
        assert!(response["error"].is_null());
        assert!(app.take_filter_preview_image().is_none());
        assert!(app.session.renderer_mut().0.is_none());
    }
    #[test]
    fn command_search_uses_the_visible_tablet_extent_without_resizing_the_workspace() {
        let mut host = NativeHost::new(layer_ui::Platform::Android).unwrap();
        host.resize(1280,800,1.).unwrap();
        let full = host.query(json!({"type":"command_search_placement"})).unwrap();
        assert_eq!(full["y"],160.);
        let reduced = host.query(json!({"type":"command_search_placement","visible":{"x":0.,"y":0.,"width":1280.,"height":500.}})).unwrap();
        assert_eq!(reduced["y"],100.);
        assert_eq!(host.logical,[1280.,800.]);
        assert!(host.session.phone_layout().is_none());
    }
    #[test]
    fn native_phone_queries_share_drawer_frames_and_dialog_geometry() {
        let mut host = NativeHost::new(layer_ui::Platform::Gtk).unwrap();
        host.dispatch(UiAction::RestoreWorkspace { workspace:Box::new(layer_ui::WorkspaceState {
            layout:layer_ui::WorkspacePreset::Painter.layout(layer_ui::Platform::Gtk),..Default::default()
        }) }).unwrap();
        for viewport in [[412,891],[891,412]] {
            host.resize(viewport[0],viewport[1],1.).unwrap();
            assert_eq!(host.query(json!({"type":"drawer_measure"})).unwrap(),json!({"measure":null,"toolbars":[],"minimums":[],"scrolls_together":false,"content_sized":[]}));
            host.dispatch(UiAction::Phone { action:layer_ui::PhoneAction::Panel { panel:layer_ui::Panel::Color } }).unwrap();
            let value = host.query(json!({"type":"drawer_measure"})).unwrap();
            assert_eq!(value["scrolls_together"],true);
            assert!(!value["minimums"].as_array().unwrap().is_empty());
            assert!(value["content_sized"].is_array());
            let heights = vec![2000.;value["measure"]["placement"]["columns"].as_array().unwrap().len()];
            let column = host.session.state().customization.drawer.as_ref().unwrap().columns.iter().position(|panels| panels.contains(&layer_ui::Panel::Color)).unwrap();
            let frame = host.query(json!({"type":"drawer","heights":heights,"progress":1.,"color":{"fixed_height":80.,"hdr":false}})).unwrap();
            let stateless = layer_ui::drawer_frame(&json!({"measure":value["measure"],"heights":heights,"progress":1.,"color":{"column":column,"fixed_height":80.,"hdr":false}}).to_string()).unwrap();
            assert!(!frame.is_null()); assert!(!frame["color_fit"].is_null());
            assert_eq!(frame,stateless);
            let drawer = host.session.state().customization.drawer.as_ref().unwrap();
            let anchor = drawer.anchor;
            let expected = json!(host.session.state().tool_panel_presentation(layer_ui::Panel::Color,Some(drawer)));
            assert_eq!(host.query(json!({"type":"tool_panel","panel":"color","anchor":anchor})).unwrap(),expected);
            let visible = layer_ui::Bounds { x:0.,y:0.,width:host.logical[0],height:host.logical[1]-100. };
            for role in [layer_ui::DialogRole::Editor,layer_ui::DialogRole::Alert,layer_ui::DialogRole::CanvasPanel] {
                let presentation = host.session.state().dialog_presentation_in(role,host.logical,visible);
                assert_eq!(host.query(json!({"type":"dialog_presentation","role":role,"visible":visible})).unwrap(),json!(presentation));
                assert_eq!(host.query(json!({"type":"dialog_bounds","role":role,"visible":visible,"measured":[600.,200.]})).unwrap(),json!(presentation.bounds(|| [600.,200.])));
            }
            assert_eq!(host.query(json!({"type":"command_search_placement"})).unwrap(),json!(host.session.command_search_placement(host.logical)));
            assert_eq!(host.query(json!({"type":"preferences_layout","width":300.,"minimum":[126.,265.]})).unwrap(),json!(host.session.state().preferences_layout(host.logical,300.,[126.,265.])));
            host.dispatch(UiAction::Phone { action:layer_ui::PhoneAction::Menu }).unwrap();
            let menu = host.query(json!({"type":"drawer","heights":[],"progress":1.,"menu":{"width":280.,"height":400.,"row_height":40.}})).unwrap();
            assert_eq!(menu["placement"]["bounds"],json!(host.session.phone_layout().unwrap().sheet_layout(false).open));
            host.dispatch(UiAction::Phone { action:layer_ui::PhoneAction::Menu }).unwrap();
        }
    }

    #[test]
    fn workspace_views_expose_shared_actions_and_transient_measurements() {
        let mut app = NativeHost::new(layer_ui::Platform::Android).unwrap();
        app.resize(2560, 1600, 2.0).unwrap();
        let request=app.session.layout_resolve_input().resolve([1280.,800.]).measurement_requests.into_iter()
            .find(|request|request.identity.panel==layer_ui::Panel::Brushes).unwrap();
        let context=layer_ui::PanelMetricContext {layout_grid:0.,generation:1,scale:2.,text_scale:1.,style:"host-test".into()};
        app.dispatch(UiAction::MeasurePanels {
            measurements: layer_ui::PanelMeasurementBatch {context:context.clone(),reports:vec![layer_ui::PanelMeasurementReport {
                request:request.clone(),context,tab_widths:Some([76.,36.]),body:Some(layer_ui::PanelBodyMeasurement {
                    actual_width:request.width,content_height:480.,scroll:None,
                }),
            }]},
        })
        .unwrap();
        let snapshot = app.snapshot();
        let brushes=snapshot["panel_measurements"].as_array().unwrap().iter()
            .find(|measurement|measurement["panel"]=="brushes").unwrap();
        assert_eq!(brushes["tab_widths"], serde_json::json!([76.,36.]));
        assert!(
            snapshot["state"]["workspace"]["layout"]
                .get("measurements")
                .is_none()
        );
        assert_eq!(
            snapshot["workspace_menu"]["sections"][0][0]["action"]["type"],
            "invoke"
        );
        app.dispatch(
            serde_json::from_value(json!({
                "type": "move_panel", "panel": "toolbar", "viewport": [1280, 800],
                "target": {"kind": "float", "position": [500, 300]}
            }))
            .unwrap(),
        )
        .unwrap();
        let target = app.query(json!({"type": "panel_handle_target", "item": {"kind": "panel", "panel": "toolbar"}})).unwrap();
        assert!(target.is_u64());
        app.dispatch(serde_json::from_value(json!({"type": "customize", "action": {"type": "duplicate_toolbar", "panel": "toolbar"}})).unwrap()).unwrap();
        assert_eq!(
            app.snapshot()["toolbar_prompt"]["title"],
            "Duplicate Toolbar"
        );
    }

    #[test]
    fn palette_search_queries_filter_shared_names_without_editing_them() {
        let mut app = NativeHost::new(layer_ui::Platform::Android).unwrap();
        let id = app.session.state().color_library.active_palette().id;
        for (name, query) in [("한글", "한글"), ("Ｆｏｏ", "foo"), ("Foo", "Ｆｏｏ")] {
            app.dispatch(layer_ui::UiAction::Color { action: layer_ui::ColorAction::Library {
                action: layer_ui::ColorLibraryAction::RenamePalette { id, name: name.into() },
            }}).unwrap();
            let before = app.session.state().color_library.clone();
            let revision = app.session.engine().document().revision;
            for text in [query.to_owned(), format!("  {query}  ")] {
                let found = app.query(json!({"type":"palette_panel","query":text})).unwrap();
                assert_eq!(found["palettes"].as_array().unwrap().len(), 1);
                assert_eq!(found["palettes"][0]["id"], id);
                assert_eq!(found["palettes"][0]["name"], name);
            }
            let all = app.query(json!({"type":"palette_panel","query":""})).unwrap();
            assert_eq!(all["palettes"], app.snapshot()["palette_panel"]["palettes"]);
            assert!(app.query(json!({"type":"palette_panel","query":"missing palette"})).unwrap()["palettes"].as_array().unwrap().is_empty());
            assert_eq!(app.session.state().color_library, before);
            assert_eq!(app.session.engine().document().revision, revision);
        }
    }

    #[test]
    fn palette_queries_preview_validate_and_apply_through_the_session() {
        let mut app = NativeHost::new(layer_ui::Platform::Android).unwrap();
        app.resize(2560, 1600, 2.0).unwrap();
        let view = app.snapshot()["palette_panel"].clone();
        let palette = view["palette"].as_u64().unwrap();
        let ids: Vec<u64> = view["swatches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["id"].as_u64().unwrap())
            .collect();
        assert!(ids.len() > 3);
        let preview = app
            .query(json!({"type":"palette_reorder_preview","palette":palette,"id":ids[0],"slot":2}))
            .unwrap();
        assert_eq!(preview["order"][2], ids[0]);
        assert_eq!(
            app.snapshot()["palette_panel"]["swatches"][0]["id"],
            ids[0],
            "previews never edit"
        );
        let action = preview["action"].clone();
        let name = view["swatches"][1]["name"].clone();
        let duplicate = json!({"op":"rename","id":ids[0],"name":name});
        for dry_run in [true, false] {
            let result = app
                .query(json!({"type":"palette_action","action":duplicate,"dry_run":dry_run}))
                .unwrap();
            assert!(result["error"].is_string());
        }
        assert!(
            app.query(json!({"type":"palette_action","action":action,"dry_run":true}))
                .unwrap()["error"]
                .is_null()
        );
        assert_eq!(
            app.snapshot()["palette_panel"]["swatches"][0]["id"],
            ids[0],
            "dry runs never edit"
        );
        assert!(
            app.query(json!({"type":"palette_action","action":action}))
                .unwrap()["error"]
                .is_null()
        );
        let view = app.snapshot()["palette_panel"].clone();
        assert_eq!(view["swatches"][2]["id"], ids[0]);
        assert_eq!(view["can_undo"], true);
        let menu = app
            .query(json!({"type":"palette_menu","target":{"kind":"color","id":ids[0]}}))
            .unwrap();
        assert_eq!(menu[1][0]["enabled"], true);
        let panel = layer_ui::Panel::Palettes;
        assert_ne!(
            app.session.state().workspace.layout.active_panel(panel),
            Some(panel)
        );
        app.query(json!({"type":"reveal_panel","panel":"palettes"}))
            .unwrap();
        assert_eq!(
            app.session.state().workspace.layout.active_panel(panel),
            Some(panel)
        );
    }

    #[test]
    fn ui_is_available_without_a_gpu() {
        let mut app = NativeHost::new(layer_ui::Platform::Android).unwrap();
        app.resize(2560, 1600, 2.0).unwrap();
        app.dispatch(UiAction::OpenSettings {
            page: layer_ui::SettingsPage::Input,
        })
        .unwrap();
        let snapshot = app.snapshot();
        assert_eq!(snapshot["state"]["platform"], "android");
        assert_eq!(snapshot["gpu_ready"], false);
        assert_eq!(snapshot["preferences"]["page"], "input");
        assert!(!snapshot["layout"]["groups"].as_array().unwrap().is_empty());
        assert_eq!(
            app.query(json!({"type":"catalog"})).unwrap()["app_name"],
            "Capy Canvas"
        );
    }
    #[test]
    fn navigation_cursor_snapshots_follow_tool_commands_without_pointer_input() {
        use layer_ui::{CommandId, Modifiers, Platform};
        for platform in [Platform::Mac, Platform::Ios, Platform::Android, Platform::Windows] {
            let mut host = NativeHost::new(platform).unwrap();
            host.resize(1200, 900, 1.).unwrap();
            host.take_value().unwrap();
            for (command, cursor) in [(CommandId::Hand, Some("pan")), (CommandId::Zoom, Some("zoom")),
                (CommandId::RotateView, Some("rotate")), (CommandId::Brush, None)]
            {
                host.dispatch(UiAction::Invoke { command }).unwrap();
                assert!(host.session.command(command).selected, "{platform:?} {command:?}");
                let snapshot = host.take_value().unwrap();
                assert_eq!(snapshot["navigation_cursor"], json!(cursor), "{platform:?} {command:?}");
                assert_eq!(snapshot["pan_cursor"], cursor == Some("pan"), "{platform:?} {command:?}");
                assert!(host.take_value().is_none(), "{platform:?} {command:?}");
            }
            host.dispatch(UiAction::Invoke { command: CommandId::Zoom }).unwrap();
            assert_eq!(host.take_value().unwrap()["navigation_cursor"], "zoom");
            let alt_key = |pressed| UiInput::Key { latin: None, key: "Alt_L".into(), pressed, repeat: false,
                modifiers: Modifiers { alt: !pressed, ..Modifiers::default() }, editing: false, divider: None };
            for (input, cursor) in [(alt_key(true), "zoom_out"), (alt_key(false), "zoom"),
                (alt_key(true), "zoom_out"), (UiInput::Blur, "zoom")]
            {
                host.input(input).unwrap();
                let snapshot = host.take_value().expect("changed cursor must publish without a frame");
                assert!(snapshot["state"].is_object(), "the native owner must receive the cursor with a full publication");
                assert_eq!(snapshot["navigation_cursor"], cursor, "{platform:?}");
                assert_eq!(snapshot["pan_cursor"], false, "{platform:?}");
                assert!(host.take_value().is_none(), "{platform:?} {cursor}");
            }
        }
    }

    #[test]
    fn navigation_cursor_snapshots_follow_the_adopted_document_without_input() {
        use layer_ui::{CommandId, Modifiers, Platform};
        for platform in [Platform::Mac, Platform::Ios, Platform::Android, Platform::Windows] {
            for (command, cursor) in [(CommandId::Hand, Some("pan")), (CommandId::Zoom, Some("zoom")),
                (CommandId::RotateView, Some("rotate")), (CommandId::Brush, None)]
            {
                let mut host = NativeHost::new(platform).unwrap();
                host.resize(1200, 900, 1.).unwrap();
                host.take_value().unwrap();
                let reply = host.input(UiInput::Key { latin: None, key: " ".into(), pressed: true, repeat: false,
                    modifiers: Modifiers::default(), editing: false, divider: None }).unwrap();
                assert_eq!(reply.navigation_cursor, Some(layer_ui::NavigationMode::Pan));
                assert_eq!(host.take_value().unwrap()["navigation_cursor"], "pan");
                let mut adopted = NativeHost::new(platform).unwrap();
                adopted.resize(1200, 900, 1.).unwrap();
                adopted.dispatch(UiAction::Invoke { command }).unwrap();
                assert!(adopted.session.command(command).selected, "{platform:?} {command:?}");
                host.session = adopted.session;
                host.document_adopted();
                let snapshot = host.take_value().unwrap();
                assert_eq!(snapshot["navigation_cursor"], json!(cursor), "{platform:?} {command:?}");
                assert_eq!(snapshot["pan_cursor"], cursor == Some("pan"), "{platform:?} {command:?}");
                assert!(host.take_value().is_none(), "{platform:?} {command:?}");
            }
        }
    }

    #[test]
    fn snapshots_skip_unchanged_input_but_publish_state_and_chrome() {
        let mut app = NativeHost::new(layer_ui::Platform::Android).unwrap();
        app.resize(2560, 1600, 2.0).unwrap();
        assert!(app.take_value().is_some());
        for i in 0..1000 {
            pointer(&mut app,
                1,
                0,
                0,
                &[100. + i as f64, 200., 1., 0., 0., 0., 0., i as f64, 0.],
                false,
            )
            .unwrap();
            assert!(app.take_value().is_none());
        }
        app.dispatch(UiAction::SetBrushSize { value: 42.0 })
            .unwrap();
        assert_eq!(
            app.take_value().unwrap()["state"]["brush"]["diameter"],
            42.0
        );
        assert!(app.take_value().is_none());
        app.chrome_hidden = true;
        assert_eq!(app.take_value().unwrap()["chrome_hidden"], true);
        app.input(UiInput::Key { latin: None, key: " ".into(), pressed: true, repeat: false,
            modifiers: layer_ui::Modifiers::default(), editing: false, divider: None }).unwrap();
        app.keep_zen_button = true;
        let snapshot = app.take_value().unwrap();
        assert_eq!(snapshot["keep_zen_button"], true);
        assert_eq!(snapshot["pan_cursor"], true);
        assert!(app.take_value().is_none());
        app.error = Some("test surface error".into());
        assert_eq!(app.take_value().unwrap()["error"], "test surface error");
        assert!(app.take_value().is_none());
        app.resize(1600, 2560, 2.0).unwrap();
        assert!(app.take_value().is_some());
    }
    #[test]
    fn canvas_bar_queries_answer_for_the_current_bar() {
        use layer_ui::CommandId;
        let (_reference, mut app) = gpu_host(layer_ui::Platform::Android, [256, 192]);
        app.resize(2560, 1600, 2.0).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let clock = std::cell::Cell::new(0);
        while !app.startup.complete { frame_step(&mut app, &clock, deadline); }
        for command in [CommandId::RectangleSelect, CommandId::SelectAll, CommandId::FillSelection, CommandId::ScaleRotate] {
            app.dispatch(UiAction::Invoke { command }).unwrap();
            frame_step(&mut app, &clock, deadline);
        }
        while app.session.engine().transform_preview().is_none() { frame_step(&mut app, &clock, deadline); }
        let bar = app.session.state().canvas_bar.clone().expect("transform bar");
        let measure = json!({"context": bar.context, "label": 0, "items": vec![90.; bar.items.len()],
            "completion": vec![70.; bar.completion.len()], "more": 32, "height": 44, "gap": 4, "padding": 6});
        app.dispatch(serde_json::from_value(json!({"type": "measure_canvas_bar", "measure": measure})).unwrap()).unwrap();
        let presentation = *app.session.canvas_bar_presentation().unwrap();
        if presentation.layout.is_none() {
            app.dispatch(UiAction::RevealCanvasBar { context: presentation.context, hold: presentation.hold }).unwrap();
        }
        let layout = json!(app.session.canvas_bar_presentation().unwrap().layout.unwrap());
        assert!(layout["bounds"].is_object());
        assert_eq!(app.take_value().unwrap()["workspace_update"]["canvas_bar"]["layout"], layout);
        let menu = app.query(json!({"type": "canvas_bar_menu", "context": bar.context, "shown": 0})).unwrap();
        assert!(menu["sections"].is_array());
        assert_eq!(menu, json!(app.session.canvas_bar_menu(bar.context, 0)));
        fn find(sections: &[Vec<layer_ui::ContextMenuItem>], action: &UiAction) -> Option<UiAction> {
            sections.iter().flatten().find_map(|item| item.action.clone().filter(|a| matches!(a, UiAction::Control { input: layer_ui::ControlInput::Activate { action: inner, .. } } if **inner == *action)).or_else(|| find(&item.sections, action)))
        }
        let more = app.session.canvas_bar_menu(bar.context, 0).unwrap();
        let nearest = find(&more.sections, &UiAction::Invoke { command: CommandId::TransformNearest }).expect("More offers Interpolation");
        app.dispatch(nearest).unwrap();
        while !app.session.state().commands.iter().any(|c| c.id == CommandId::TransformNearest && c.selected) {
            frame_step(&mut app, &clock, deadline);
        }
        assert!(app.session.state().commands.iter().any(|c| c.id == CommandId::TransformNearest && c.selected));
    }

    #[test]
    fn zoom_menu_query_serves_the_readout_menu_and_its_actions() {
        let mut app = NativeHost::new(layer_ui::Platform::Android).unwrap();
        app.resize(2560, 1600, 2.0).unwrap();
        let menu = app.query(json!({"type": "zoom_menu"})).unwrap();
        assert_eq!(menu, json!(app.session.zoom_menu()));
        let double = menu["sections"][1].as_array().unwrap().iter().find(|item| item["label"] == "200%").unwrap();
        assert_eq!(double["action"], json!({"type": "set_zoom", "zoom": 2.0}));
        app.dispatch(serde_json::from_value(double["action"].clone()).unwrap()).unwrap();
        assert_eq!(app.session.state().camera.zoom, 2.0);
        let actual = menu["sections"][0].as_array().unwrap().iter().find(|item| item["label"] == "Actual Pixels").unwrap();
        app.dispatch(serde_json::from_value(actual["action"].clone()).unwrap()).unwrap();
        assert_eq!(app.session.state().camera.zoom, 1.0);
        app.take_value().unwrap();
        for action in [layer_ui::UiAction::SetZoomLocked { locked: true }, layer_ui::UiAction::SetRotationLocked { locked: true }] {
            app.dispatch(action).unwrap();
            let update = app.take_value().unwrap();
            assert_eq!(update["camera"], json!(app.session.state().camera));
        }
        let menu = app.query(json!({"type": "zoom_menu"})).unwrap();
        assert_eq!(menu["rotation_section"], 3);
        assert_eq!(menu["sections"][2][0]["selected"], true);
        assert_eq!(menu["sections"][3][1]["selected"], true);
        assert_eq!(menu["sections"][3][2]["selected"], true);
        let action = menu["sections"][3][1]["action"].clone();
        assert_eq!(action, json!({"type": "set_rotation_snapping", "enabled": false}));
        let camera = app.session.state().camera.clone();
        app.dispatch(serde_json::from_value(action).unwrap()).unwrap();
        assert!(!app.session.state().settings.snap_rotation);
        assert_eq!(app.session.state().camera, camera);
        let menu = app.query(json!({"type": "zoom_menu"})).unwrap();
        assert_eq!(menu["sections"][3][1]["selected"], false);
        assert_eq!(menu["sections"][3][2]["selected"], true);
        assert_eq!(menu["buttons"].as_array().unwrap().len(), layer_ui::NAVIGATOR_COMMANDS.len());
    }

    #[test]
    fn export_dialog_queries_round_trip_the_shared_request_and_presets() {
        let mut app = NativeHost::new(layer_ui::Platform::Android).unwrap();
        app.dispatch(layer_ui::UiAction::Invoke { command:layer_ui::CommandId::ExportDocument }).unwrap();
        let id = app.session.state().requests.last().unwrap().id;
        let view = app.query(json!({"type":"begin_export_dialog","id":id,"presets":[],
            "capabilities":{"formats":["Png"],"profile_import":false}})).unwrap();
        assert_eq!(view["page"],"root");
        assert_eq!(view["dialog"],json!(layer_ui::DialogIntent::editor(Some(layer_ui::DialogPrimary::Action))));
        let changed = app.query(json!({"type":"export_dialog_action","id":id,"action":{"type":"navigate","page":"size"}})).unwrap();
        assert_eq!(changed["page"],"size");
        assert_eq!(app.query(json!({"type":"export_dialog_view","id":id})).unwrap(),changed);
        let recipe = app.query(json!({"type":"export_dialog_recipe","id":id})).unwrap();
        assert_eq!(recipe["format"],"Png");
        let profiles = app.query(json!({"type":"export_dialog_profiles","id":id})).unwrap();
        assert_eq!(app.query(json!({"type":"export_dialog_profile","id":id,"index":0})).unwrap(),profiles[0]);
        assert!(app.query(json!({"type":"export_dialog_print_profile","id":id})).unwrap().is_null());
        assert_eq!(app.query(json!({"type":"export_dialog_source","id":id})).unwrap()["extent"],json!(app.session.engine().document().composition().size));
        assert!(app.query(json!({"type":"export_form"})).is_ok());
        assert!(app.query(json!({"type":"export_draft","recipe":recipe,"action":{"type":"refresh"}})).is_ok());
        assert!(app.query(json!({"type":"export_dialog_view","id":id.wrapping_add(1)})).is_err());
        app.session.complete_document_request(id,Ok(false)).unwrap();
        assert!(app.query(json!({"type":"export_dialog_recipe","id":id})).is_err());
    }

    #[test]
    fn export_validation_refuses_webp_beyond_its_encoder_limit_before_rendering() {
        use layer_ui::{ExportDraftAction, ExportFormat, ExportRecipe, ExportSize};
        let mut app = NativeHost::new(layer_ui::Platform::Android).unwrap();
        let webp = ExportRecipe::web_share().draft_canonical(ExportDraftAction::Format(ExportFormat::Webp)).recipe;
        assert_eq!(app.query(json!({"type": "export_validate", "recipe": webp})).unwrap(), json!(webp));
        let enlarged = ExportRecipe { size: ExportSize::Fit { bounds: [20000, 20000], enlarge: true }, ..webp.clone() };
        let error = app.query(json!({"type": "export_validate", "recipe": enlarged})).unwrap_err();
        assert!(error.starts_with("WebP export is limited to 16,384 pixels per side."), "{error}");
        let png = ExportRecipe { format: ExportFormat::Png, ..enlarged };
        assert!(app.query(json!({"type": "export_validate", "recipe": png})).is_ok());
    }

    #[test]
    fn camera_patches_preserve_pending_structural_updates() {
        let mut app = NativeHost::new(layer_ui::Platform::Android).unwrap();
        app.resize(2560, 1600, 2.0).unwrap();
        app.take_value().unwrap();
        let finger = |app: &mut NativeHost, id, x, phase| {
            pointer(app,
                id,
                3,
                0,
                &[x, 300., 1., 0., 0., 0., 0., 1_000_000., phase],
                false,
            )
            .unwrap();
        };
        finger(&mut app, 1, 400., 1.);
        finger(&mut app, 2, 600., 1.);
        let contact = app.take_value().unwrap();
        assert_eq!(contact["state"]["camera"], json!(app.session.state().camera));
        finger(&mut app, 2, 601., 2.);
        assert!(app.take_value().is_none());
        assert_eq!(contact["state"]["camera"], json!(app.session.state().camera));
        let span_slop = 2. * f64::from(app.session.touch_policy().slop);
        let drag_start = 600. + span_slop + 1.;
        for i in 0..100 {
            finger(&mut app, 2, drag_start + f64::from(i), 2.);
            let patch = app.take_value().unwrap();
            assert_eq!(patch["camera"], json!(app.session.state().camera));
            assert_eq!(patch["revision"], app.session.state().revision);
            assert!(
                patch.get("state").is_none(),
                "Camera motion must not build full UI models"
            );
            assert!(app.take_value().is_none());
        }
        // A camera update must not acknowledge an unpublished brush change.
        app.dispatch(UiAction::SetBrushSize { value: 42.0 })
            .unwrap();
        finger(&mut app, 2, 710., 2.);
        let full = app.take_value().unwrap();
        assert_eq!(full["state"]["brush"]["diameter"], 42.0);
        assert_eq!(full["state"]["camera"], json!(app.session.state().camera));
        // Also cover changes that bypass the host's dispatch wrapper.
        app.session
            .dispatch(UiAction::SetBrushSize { value: 52.0 })
            .unwrap();
        finger(&mut app, 2, 720., 2.);
        assert_eq!(
            app.take_value().unwrap()["state"]["brush"]["diameter"],
            52.0
        );
        app.error = Some("surface lost".into());
        finger(&mut app, 2, 730., 2.);
        assert_eq!(app.take_value().unwrap()["error"], "surface lost");
        app.resize(1600, 2560, 2.0).unwrap();
        assert!(app.take_value().unwrap().get("layout").is_some());
    }

    #[test]
    fn canvas_bar_measurements_publish_layout_and_reject_stale_contexts() {
        let mut app = NativeHost::new(layer_ui::Platform::Windows).unwrap();
        app.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(layer_ui::WorkspaceState::for_platform(layer_ui::Platform::Windows)),
        })
        .unwrap();
        app.resize(1600, 1000, 1.0).unwrap();
        app.dispatch(UiAction::Invoke { command: layer_ui::CommandId::SelectAll }).unwrap();
        app.dispatch(UiAction::Invoke { command: layer_ui::CommandId::Move }).unwrap();
        let bar = app.session.state().canvas_bar.clone().expect("selection bar");
        let measure = |context: layer_ui::CanvasBarContext| {
            json!({"type": "measure_canvas_bar", "measure": {
                "context": context, "items": vec![90.; bar.items.len()], "completion": vec![80.; bar.completion.len()],
                "more": 40., "height": 52., "gap": 4., "padding": 6.
            }})
        };
        app.dispatch(serde_json::from_value(measure(bar.context)).unwrap()).unwrap();
        let presentation = *app.session.canvas_bar_presentation().unwrap();
        if presentation.layout.is_none() {
            app.dispatch(UiAction::RevealCanvasBar { context: presentation.context, hold: presentation.hold }).unwrap();
        }
        let published = *app.session.canvas_bar_presentation().unwrap();
        let layout = published.layout.unwrap();
        assert!(layout.bounds.width > 0.);
        assert!(layout.items > 0);
        let stale = layer_ui::CanvasBarContext { generation: bar.context.generation + 1, ..bar.context };
        app.dispatch(serde_json::from_value(measure(stale)).unwrap()).unwrap();
        assert_eq!(app.session.canvas_bar_presentation(), Some(&published));
        app.dispatch(UiAction::Invoke { command: layer_ui::CommandId::QuickMask }).unwrap();
        let mask = app.session.state().canvas_bar.as_ref().expect("Quick Mask bar").context;
        let menu = app.query(json!({"type": "canvas_bar_menu", "context": mask, "shown": 0})).unwrap();
        assert!(menu.to_string().contains("show_canvas_action_bar"), "{menu}");
        let stale = layer_ui::CanvasBarContext { generation: mask.generation + 1, ..mask };
        assert!(app.query(json!({"type": "canvas_bar_menu", "context": stale, "shown": 0})).unwrap().is_null());
    }

    #[test]
    fn warp_opens_over_a_large_filled_selection() {
        let (_reference, mut host) = gpu_host(layer_ui::Platform::Android, [6000, 4000]);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let clock = std::cell::Cell::new(0);
        let frame = |host: &mut NativeHost| {
            frame_step(host, &clock, deadline);
        };
        while !host.startup.complete {
            frame(&mut host);
        }
        let mut accepted = None;
        for command in [
            layer_ui::CommandId::SelectAll,
            layer_ui::CommandId::FillSelection,
            layer_ui::CommandId::ScaleRotate,
            layer_ui::CommandId::TransformWarp,
        ] {
            host.dispatch(UiAction::Invoke { command }).unwrap();
            if command == layer_ui::CommandId::ScaleRotate {
                while host.session.engine().transform_preview().is_none() { frame(&mut host); }
            }
            for _ in 0..8 {
                frame(&mut host);
            }
            if command == layer_ui::CommandId::ScaleRotate {
                accepted = host.session.engine().transform_preview().map(|preview| preview.targets[0].transform.placement.clone());
            }
        }
        let selected = |host: &NativeHost, command| host.session.state().commands.iter().any(|c| c.id == command && c.selected);
        while !selected(&host, layer_ui::CommandId::TransformWarp) || !selected(&host, layer_ui::CommandId::WarpGridThree) { frame(&mut host); }
        assert!(selected(&host, layer_ui::CommandId::TransformWarp) && selected(&host, layer_ui::CommandId::WarpGridThree), "Warp offers its grid");
        let bar = host.session.state().canvas_bar.clone().expect("Warp bar");
        assert!(bar.items.iter().any(|item| item.menu == Some(layer_ui::CanvasBarMenu::WarpGrid)));
        let bounds = host.session.engine().document().working.selection.as_ref().unwrap().bounds();
        let anchor = bar.anchor.expect("the bar anchors to the warped pixels");
        for (actual, expected) in anchor.into_iter().zip([bounds.min.x, bounds.min.y, bounds.max.x, bounds.max.y]) {
            assert!((actual - expected).abs() <= 1., "the grid covers the selection: {anchor:?} against {bounds:?}");
        }
        let accepted = accepted.unwrap();
        let preview = host.session.engine().transform_preview().unwrap();
        assert_eq!(preview.targets[0].transform.placement.outer, accepted.outer, "Warp keeps the accepted pose");
        assert!(preview.targets[0].transform.placement.mesh.is_none(), "the untouched grid leaves the transform unchanged");
    }

    #[test]
    fn a_contact_begun_as_a_transform_opens_is_replayed_whole_once_it_is_prepared() {
        let (_reference, mut host) = gpu_host(layer_ui::Platform::Android, [256, 192]);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let clock = std::cell::Cell::new(0);
        let frame = |host: &mut NativeHost| {
            frame_step(host, &clock, deadline);
        };
        while !host.startup.complete {
            frame(&mut host);
        }
        for command in [layer_ui::CommandId::SelectAll, layer_ui::CommandId::FillSelection] {
            host.dispatch(UiAction::Invoke { command }).unwrap();
            frame(&mut host);
        }
        let open_distort = |host: &mut NativeHost| {
            host.dispatch(UiAction::Invoke { command: layer_ui::CommandId::ScaleRotate }).unwrap();
            while host.session.engine().transform_preview().is_none() { frame(host); }
            host.dispatch(UiAction::Invoke { command: layer_ui::CommandId::TransformDistort }).unwrap();
        };
        open_distort(&mut host);
        let surface = layer_core::Affine(host.session.state().camera.document_to_surface());
        let view_revision = host.session.state().camera.revision;
        let [corner, target] = [Point { x: 256., y: 0. }, Point { x: 216., y: 30. }].map(|p| surface.map(p));
        let send_pen = |host: &mut NativeHost, id: u64, samples: &[(PenPhase, Point)]| {
            for (step, (phase, at)) in samples.iter().enumerate() {
                let event = PenEvent {
                    device_id: id,
                    sequence: 0,
                    timestamp_ns: clock.get() + step as u64 * 1_000_000,
                    view_revision,
                    surface_position: *at,
                    pressure: 0.5,
                    tilt_radians: [0.; 2],
                    twist_radians: 0.,
                    distance: 0.,
                    phase: *phase,
                    tool: ToolKind::Pen,
                    flags: SampleFlags::PRIMARY,
                };
                host.pointer_event(event, PointerButton::Primary).unwrap();
            }
        };
        let saving = |host: &NativeHost| host.session.command_disabled_reason(layer_ui::CommandId::SaveDocumentAs).is_none();
        assert!(host.session.engine().raster_backing_pending(), "opening transform has real pending backing");
        send_pen(&mut host, 1, &[(PenPhase::Down, corner)]);
        assert!(host.session.holding_input() && !saving(&host), "real pending backing holds Transform contact and Save");
        send_pen(&mut host, 1, &[(PenPhase::Cancel, corner)]);
        assert!(!host.session.holding_input() && saving(&host), "Cancel releases held Transform contact and Save");

        while host.session.engine().raster_backing_pending() { frame(&mut host); }
        host.dispatch(UiAction::Invoke { command: layer_ui::CommandId::CancelTransform }).unwrap();
        while host.session.engine().transform_preview().is_some() { frame(&mut host); }
        let _held = host.session.engine().backend().0.as_ref().unwrap().hold_compiles();
        host.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::WatercolorWash as u32 }).unwrap();
        open_distort(&mut host);
        while host.session.engine().raster_backing_pending() { frame(&mut host); }
        assert!(!host.session.paint_ready(), "underlying wash brush is still cold");
        send_pen(&mut host, 2, &[(PenPhase::Down, corner), (PenPhase::Move, target), (PenPhase::Up, target)]);
        assert!(!host.session.holding_input() && saving(&host), "cold Transform Distort runs without waiting on paint shaders");
        frame(&mut host);
        let map = host.session.engine().transform_preview().unwrap().targets[0].transform.clone();
        let projective = map.projective().expect("the corner drag retains a homography");
        let moved = projective.map(Point { x: 256., y: 0. }).unwrap();
        assert!(
            (moved.x - 216.).abs() < 0.5 && (moved.y - 30.).abs() < 0.5,
            "the cold Distort drag moves the corner it grabbed once: {moved:?}"
        );
    }

    #[test]
    fn a_stroke_once_painting_is_reported_ready_paints_before_catalog_admission() {
        let (reference, mut host) = gpu_host(layer_ui::Platform::Windows, [256, 192]);
        let renderer = GpuContext::of(&reference).rasterizer(Default::default(), &RendererOptions::default(), false).unwrap();
        host.replace_renderer(Renderer(Some(renderer))).unwrap();
        host.session.set_workspace_access(layer_ui::WorkspaceAccess::Loading);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let clock = std::cell::Cell::new(0);
        let frame = |host: &mut NativeHost, busy: bool| {
            if busy {
                host.session.renderer_mut().0.as_mut().unwrap().shader_input();
            }
            frame_step(host, &clock, deadline);
        };
        let published = |host: &mut NativeHost| {
            host.invalidate_snapshot();
            let model = host.take_value().unwrap();
            (model["brush_ready"] == true, model["shaders_ready"] == true)
        };
        let mut brush_frames = 0;
        while !published(&mut host).0 {
            frame(&mut host, true);
            brush_frames += usize::from(host.session.paint_ready());
            if brush_frames == 3 {
                host.session.set_workspace_access(layer_ui::WorkspaceAccess::Writable);
            }
        }
        assert!(!published(&mut host).1, "the host catalog is still pending");
        stroke(&mut host, clock.get()).unwrap();
        for _ in 0..8 {
            frame(&mut host, true);
        }
        assert!(!published(&mut host).1, "painting does not admit the host catalog");
        assert_eq!(host.session.engine().metrics().committed_strokes, 1, "the stroke paints");
        assert!(host.session.state().document_file.modified);
        host.session.renderer_mut().0.as_mut().unwrap().finish_startup_catalog();
        while !published(&mut host).1 {
            frame(&mut host, false);
        }
    }

    #[test]
    fn invalid_packed_samples_do_not_discard_valid_hover_siblings() {
        let mut host=NativeHost::new(layer_ui::Platform::Android).unwrap();
        let mut control=NativeHost::new(layer_ui::Platform::Android).unwrap();
        let valid=[150.,120.,0.5,0.,0.,0.,0.,2_000_000.,0.];
        let records=[100.,100.,0.5,0.,0.,0.,0.,1_000_000.,0.,
            110.,110.,f64::NAN,0.,0.,0.,0.,1_500_000.,0.,
            150.,120.,0.5,0.,0.,0.,0.,2_000_000.,0.];
        pointer(&mut host,7,0,0,&records,false).unwrap();
        pointer(&mut control,7,0,0,&valid,false).unwrap();
        let actual=host.session.canvas_cursor().unwrap();
        let expected=control.session.canvas_cursor().unwrap();
        assert_eq!(actual.center,expected.center);
        assert_eq!(actual.mode,expected.mode);
    }

    #[test]
    fn only_direct_finger_batches_acquire_the_timed_canvas_loupe() {
        let (_reference, mut host) = gpu_host(layer_ui::Platform::Android, [32, 32]);
        host.resize(1200, 900, 2.).unwrap();
        host.finger_dpi = 320.;
        let clock = std::cell::Cell::new(1_000_000_000);
        let timeout = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !host.startup.canvas_ready { frame_step(&mut host, &clock, timeout); }
        for flags in [SampleFlags::INDIRECT_POINTER, SampleFlags::NONE] {
            let start = clock.get() + 1;
            let due = start + host.session.touch_policy().hold_ns() / 4 * 3;
            for (phase, time) in [(1., start), (3., due + 1)] {
                let view_revision = host.session.state().camera.revision;
                host.pointer_batch(PointerBatch {
                    id: 7, tool: 3, button: 0, records: &[600., 450., 1., 0., 0., 0., 0., time as f64, phase],
                    predicted: false, view_revision, device_flags: flags,
                }).unwrap();
                if phase == 1. {
                    host.prepare_canvas_frame(due - 1, due - 1, true).unwrap();
                    assert!(host.session.color_picker_overlay().is_none());
                    host.prepare_canvas_frame(due, due, true).unwrap();
                    let overlay = host.session.color_picker_overlay();
                    if flags == SampleFlags::NONE {
                        let expected_offset = (320. / 25.4) * 10. + 23. * 2.;
                        assert!((overlay.unwrap().center[1] - (450. - expected_offset)).abs() < 0.001);
                    } else {
                        assert!(overlay.is_none());
                    }
                }
            }
            clock.set(due+1);
        }
    }

    #[test]
    fn packed_pen_device_flags_reach_hover_and_reject_sample_flags() {
        let mut host = NativeHost::new(layer_ui::Platform::Android).unwrap();
        let mut settings = host.session.state().settings.clone();
        settings.cursor_shape = layer_ui::CursorShape::None;
        settings.brush_outline = layer_ui::BrushOutline::Never;
        host.dispatch(UiAction::RestoreSettings { settings: Box::new(settings) }).unwrap();
        for (device_flags, visible) in [
            (SampleFlags::NONE, false),
            (SampleFlags::UNCLASSIFIED, false),
            (SampleFlags::BARREL_TWIST, false),
            (SampleFlags::INDIRECT_POINTER, true),
            (SampleFlags(SampleFlags::INDIRECT_POINTER.0 | SampleFlags::BARREL_TWIST.0), true),
        ] {
            host.pointer_batch(PointerBatch {
                id: 7, tool: 0, button: 0, records: &[100., 100., 0.5, 0., 0., 0.5, 0., 1_000_000., 0.],
                predicted: false, view_revision: host.session.state().camera.revision, device_flags,
            }).unwrap();
            let mode = host.session.canvas_cursor().unwrap().mode;
            assert_eq!(mode, if visible { layer_ui::CursorShape::Sight } else { layer_ui::CursorShape::None });
        }
        for device_flags in [SampleFlags::PREDICTED, SampleFlags::CORRECTION, SampleFlags::ESTIMATED, SampleFlags(1 << 15)] {
            assert!(host.pointer_batch(PointerBatch {
                id: 7, tool: 0, button: 0, records: &[100., 100., 0.5, 0., 0., 0., 0., 1_000_000., 0.],
                predicted: false, view_revision: host.session.state().camera.revision, device_flags,
            }).is_err());
        }
    }

    #[test]
    fn a_finger_paint_contact_shows_the_brush_outline_at_the_finger() {
        let (_reference, mut host) = gpu_host(layer_ui::Platform::Android, [640, 480]);
        let mut settings = host.session.state().settings.clone();
        settings.brush_outline = layer_ui::BrushOutline::Always;
        host.dispatch(UiAction::RestoreSettings { settings: Box::new(settings) }).unwrap();
        pointer(&mut host, 9, 3, 0, &[200., 200., 1., 0., 0., 0., 0., 1_000_000., 1., 260., 200., 1., 0., 0., 0., 0., 9_000_000., 2.], false).unwrap();
        let cursor = host.session.canvas_cursor().unwrap();
        assert_eq!(cursor.center, [260., 200.]);
        assert!(cursor.segments.iter().any(|segment| segment.marker == 0.));
        pointer(&mut host, 9, 3, 0, &[260., 200., 1., 0., 0., 0., 0., 17_000_000., 3.], false).unwrap();
        assert!(host.session.canvas_cursor().is_none());
    }

    #[test]
    fn a_pen_contact_before_the_first_renderer_does_not_ink_once_it_installs() {
        let reference = GpuReference::new();
        for platform in [layer_ui::Platform::Windows, layer_ui::Platform::Mac] {
            let mut host = NativeHost::new(platform).unwrap();
            host.resize(640, 480, 1.).unwrap();
            let revision = host.session.engine().document().revision;
            let records: Vec<f64> = (0..8u64).flat_map(|i| {
                let phase = match i { 0 => 1., 7 => 3., _ => 2. };
                [100. + i as f64 * 20., 200., 0.8, 0., 0., 0., 0., (1_000_000_000 + i * 8_000_000) as f64, phase]
            }).collect();
            pointer(&mut host, 5, 0, 0, &records, false).unwrap();
            let color = host.session.engine().document().composition().color;
            let renderer = GpuContext::of(&reference).rasterizer(color, &RendererOptions::default(), false).unwrap();
            host.replace_renderer(Renderer(Some(renderer))).unwrap();
            host.session.renderer_mut().0.as_mut().unwrap().finish_startup_catalog();
            let clock = std::cell::Cell::new(0);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
            while !host.startup.complete || host.session.frame_demand() != layer_render::FrameDemand::Wait {
                frame_step(&mut host, &clock, deadline);
            }
            assert_eq!(host.session.engine().document().revision, revision, "{platform:?}: a contact made before the renderer existed inks once it installs");
        }
    }

    #[test]
    fn typed_touch_uses_the_same_shared_navigation_as_packed_input() {
        for (platform, size, samples) in [
            (layer_ui::Platform::Windows, [1600, 1000], [
                (1, 400., 300., 1_000_000, 1), (2, 600., 300., 1_000_000, 1),
                (2, 750., 300., 1_000_000, 2), (2, 750., 300., 1_000_000, 3),
            ]),
            (layer_ui::Platform::Android, [2560, 1600], [
                (1, 100., 100., 1_000_000, 1), (2, 200., 100., 1_000_000, 1),
                (1, 120., 120., 2_000_000, 2), (1, 120., 120., 3_000_000, 3),
            ]),
        ] {
            let mut typed = NativeHost::new(platform).unwrap();
            let mut packed = NativeHost::new(platform).unwrap();
            for app in [&mut typed, &mut packed] {
                app.resize(size[0], size[1], 2.0).unwrap();
            }
            let before = packed.session.state().camera.revision;
            for (id, x, y, timestamp_ns, phase) in samples {
                typed.pointer_event(PenEvent {
                    device_id: id, sequence: 1, timestamp_ns,
                    view_revision: typed.session.state().camera.revision,
                    surface_position: Point { x, y }, pressure: 1.,
                    tilt_radians: [0., 0.], twist_radians: 0., distance: 0.,
                    phase: match phase { 1 => PenPhase::Down, 2 => PenPhase::Move, _ => PenPhase::Up },
                    tool: ToolKind::Finger, flags: SampleFlags::PRIMARY,
                }, PointerButton::Primary).unwrap();
                pointer(&mut packed, id, 3, 0,
                    &[x as f64, y as f64, 1., 0., 0., 0., 0., timestamp_ns as f64, phase as f64], false).unwrap();
            }
            assert_eq!(json!(typed.session.state().camera), json!(packed.session.state().camera));
            assert_eq!(typed.sequence, 0);
            assert_eq!(packed.sequence, 0);
            assert_eq!(packed.paint_start_sequence(), 0);
            assert!(packed.session.state().camera.revision > before);
        }
    }

    #[test]
    fn typed_samples_from_retired_or_closed_documents_do_not_acquire_contacts() {
        let mut host = NativeHost::new(layer_ui::Platform::Windows).unwrap();
        host.resize(800, 600, 1.).unwrap();
        let old_revision = host.session.state().camera.revision;
        host.dispatch(UiAction::Invoke {
            command: layer_ui::CommandId::ZoomIn,
        })
        .unwrap();
        host.document_adopted();
        assert!(host.session.state().camera.revision > old_revision);
        let mut event = PenEvent {
            device_id: 1,
            sequence: 1,
            timestamp_ns: 1_000_000,
            view_revision: old_revision,
            surface_position: Point { x: 400., y: 300. },
            pressure: 0.5,
            tilt_radians: [0.; 2],
            twist_radians: 0.,
            distance: 0.,
            phase: PenPhase::Down,
            tool: ToolKind::Pen,
            flags: SampleFlags::PRIMARY,
        };
        host.pointer_event(event, PointerButton::Primary).unwrap();
        assert!(!host.session.holding_input());
        host.session.require_document_idle().unwrap();
        host.session.request_document_close().unwrap(); host.session.poll_document_close();
        assert!(host.session.state().document_file.close_ready);
        event.view_revision = host.session.state().camera.revision;
        host.pointer_event(event, PointerButton::Primary).unwrap();
        assert!(!host.session.holding_input());
        host.session.require_document_idle().unwrap();
    }

    #[test]
    #[ignore = "Requires an explicitly selected hardware GPU"]
    fn estimated_input_tokens_leave_committed_strokes_unchanged() {
        let _shutdown = GpuReference(None);
        let gpu = layer_render_wgpu::WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        assert_ne!(gpu.adapter().get_info().device_type, wgpu::DeviceType::Cpu);
        let mut host = NativeHost::new(layer_ui::Platform::Mac).unwrap();
        *host.session = UiSession::from_project(
            Renderer(Some(gpu.into())),
            layer_ui::new_drawing(64, 48, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap(),
            layer_ui::BeginSource::Clean,
            [64, 48],
            layer_ui::Platform::Mac,
        )
        .unwrap();
        host.session.frame(0, 0).unwrap();
        assert!(host.session.paint_ready());
        assert!(host.session.engine().brush().stabilization.strength > 0.);
        assert_eq!(host.paint_start_sequence(), 0);
        let revision = host.session.state().camera.revision;
        for (token, pending, x, phase, time) in [
            (9001, 1, 20., 1., 10_000_000.),
            (9002, 0, 40., 2., 20_000_000.),
            (9003, 0, 40., 3., 21_000_000.),
        ] {
            host.pointer_batch_updates(
                PointerBatch {
                    id: 7,
                    tool: 0,
                    button: 0,
                    predicted: false,
                    view_revision: revision,
                    device_flags: SampleFlags::NONE,
                    records: &[x, 24., 0.25, 0., 0., 0., 0., time, phase],
                },
                &[token, pending],
                false,
            )
            .unwrap();
            if phase == 1. {
                assert!(host.paint_start_sequence() > 0, "pen-down is visible before rendering ink");
                assert!(!host.session.engine().has_active_stroke(), "the frame has not consumed pen-down yet");
            }
            host.session.frame(time as u64, time as u64).unwrap();
        }
        assert!(host.last_pen.is_none());
        let clock = std::cell::Cell::new(21_000_000);
        let publication_deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while host.session.engine().has_active_stroke() || host.session.engine().has_pending_input()
            || host.session.engine().has_pending_document_edits() || host.session.engine().raster_backing_pending()
            || crate::test_support::active_source(host.session.engine().document()).raster.try_data().is_none()
        {
            frame_step(&mut host, &clock, publication_deadline);
        }
        assert_eq!(host.session.engine().metrics().committed_strokes, 1);
        assert!(!host.session.engine().has_active_stroke());
        assert!(!crate::test_support::active_source(host.session.engine().document()).raster.is_empty());
        assert!(host.session.engine().can_undo());
        let checkpoint = host.session.engine().checkpoint();
        let before = crate::test_support::active_source(host.session.engine().document()).raster.clone();
        assert!(before.try_data().is_some_and(|data| data.is_ok_and(|data| !data.tiles.is_empty())),
            "the original stroke must publish nonempty raster data before the late correction");
        let before_pixels = host.session
            .renderer_mut()
            .0
            .as_mut()
            .unwrap()
            .readback_srgb_rgba8()
            .unwrap();
        let camera = json!(host.session.state().camera);
        let paint_start = host.paint_start_sequence();
        let correction_deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        host.pointer_batch_updates(
            PointerBatch {
                id: 7,
                tool: 0,
                button: 0,
                predicted: false,
                view_revision: revision,
                device_flags: SampleFlags::NONE,
                records: &[24., 24., 0.9, 0.2, -0.3, 1.7, 0., 10_000_000., 1.],
            },
            &[9001, 0],
            true,
        )
        .unwrap();
        assert_eq!(host.paint_start_sequence(), paint_start, "corrected down samples do not start another contact");
        frame_step(&mut host, &clock, correction_deadline);
        while host.session.engine().has_pending_input() || host.session.engine().has_pending_document_edits()
            || host.session.engine().raster_backing_pending()
            || crate::test_support::active_source(host.session.engine().document()).raster.try_data().is_none()
        {
            frame_step(&mut host, &clock, correction_deadline);
        }
        let after = &crate::test_support::active_source(host.session.engine().document()).raster;
        assert_eq!(after.identity(), before.identity(), "a committed stroke keeps its raster root");
        assert_eq!(host.session.engine().checkpoint(), checkpoint, "a late update leaves the saved state clean");
        assert_eq!(host.session.engine().metrics().committed_strokes, 1);
        let after_pixels = host.session
            .renderer_mut()
            .0
            .as_mut()
            .unwrap()
            .readback_srgb_rgba8()
            .unwrap();
        assert!(after_pixels == before_pixels, "a late update changes no pixels");
        assert!(host.last_pen.is_none());
        assert!(!host.session.holding_input());
        assert_eq!(json!(host.session.state().camera), camera);
        host.session.require_document_idle().unwrap();
        host.dispatch(UiAction::Invoke { command: layer_ui::CommandId::Undo }).unwrap();
        frame_step(&mut host, &clock, publication_deadline);
        while host.session.engine().has_pending_document_edits() {
            frame_step(&mut host, &clock, publication_deadline);
        }
        assert!(crate::test_support::active_source(host.session.engine().document()).raster.is_empty());
        assert!(!host.session.engine().can_undo(), "the update adds no undo entry");
    }

    #[test]
    fn malformed_input_is_refused_or_dropped_before_changing_state() {
        let mut app = NativeHost::new(layer_ui::Platform::Android).unwrap();
        for sample in [
            vec![],
            vec![0.0; 8],
        ] {
            assert!(pointer(&mut app, 1, 0, 0, &sample, false).is_err());
        }
        pointer(&mut app,1,0,0,&[f64::NAN;9],false).unwrap();
        pointer(&mut app,1,0,0,&[0.,0.,1.,0.,0.,0.,0.,-1.,1.],false).unwrap();
        assert_eq!(app.sequence, 0);
        assert!(app.resize(0, 100, 1.0).is_err());
        assert!(app.resize(100, 100, 0.0).is_err());
    }

    fn apply_filter_trial(host: &mut NativeHost) {
        use layer_ui::{EffectAction, ToolOption};
        let apply = host.session.state().settings_bar.as_ref().expect("trial settings bar").completion.iter().find_map(|item| match &item.option {
            ToolOption::Choice { items, .. } => items.iter().map(|choice| &choice.action).find(|action| matches!(action, UiAction::Effect { action: EffectAction::ApplyTrial { .. } })).cloned(),
            _ => None,
        }).expect("the trial bar offers Apply");
        let change = layer_ui::UiChange { revision: host.session.state().revision, regions: layer_ui::regions::ALL, ..Default::default() };
        let controls = layer_ui::UiSnapshot::from_state(host.session.state(), change, 0).publish_session(&mut host.session, change, 0).controls;
        host.dispatch(controls.wrap_action(layer_ui::ControlSurface::SettingsBar, apply).unwrap()).unwrap();
    }

    #[test]
    fn filter_trial_with_selection_renders_and_matches_apply_pixels() {
        use layer_ui::{CommandId, EffectAction, ToolOption};

        let probes = [
            Point { x: 260., y: 320. },
            Point { x: 318., y: 320. },
            Point { x: 380., y: 320. },
            Point { x: 100., y: 100. },
            Point { x: 318., y: 100. },
            Point { x: 640., y: 640. },
        ];
        let mut document = layer_ui::new_drawing(768, 768, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
        let image = layer_core::color::source::rgba8_source([768; 2], |x, _| {
            if x < 320 { [220, 40, 40, 255] } else { [40, 60, 220, 255] }
        });
        test_support::active_source_mut(&mut document).base = Some(layer_core::authored::PaintBase::new(image.into()));
        let selection = layer_core::Selection::polygon(
            [[200., 200.], [440., 200.], [440., 440.], [200., 440.]].map(|[x, y]| Point { x, y }).to_vec(),
        ).unwrap();
        document.working.selection = Some(selection);

        let (_reference, mut host) = gpu_document_host(layer_ui::Platform::Mac, document);
        host.resize(800, 800, 1.).unwrap();
        let clock = std::cell::Cell::new(0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        let settle = |host: &mut NativeHost| {
            frame_step(host, &clock, deadline);
            while !host.startup.complete
                || host.dirty
                || host.session.frame_demand() != layer_render::FrameDemand::Wait
                || host.session.engine().raster_backing_pending()
            {
                frame_step(host, &clock, deadline);
            }
        };
        settle(&mut host);
        host.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(layer_ui::WorkspaceState {
                layout: layer_ui::WorkspacePreset::Painter.layout(layer_ui::Platform::Mac),
                ..Default::default()
            }),
        }).unwrap();
        host.dispatch(UiAction::Invoke { command: CommandId::FitCanvas }).unwrap();
        settle(&mut host);
        let before = presented(&host, &probes);

        for (effect, inverted) in [("invert", false), ("invert", true), ("gaussian_blur", false), ("gaussian_blur", true)] {
            if inverted {
                host.dispatch(UiAction::Invoke { command: CommandId::InvertSelection }).unwrap();
                settle(&mut host);
            }
            host.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: effect.into() } }).unwrap();
            settle(&mut host);
            assert!(host.session.has_filter_trial(), "{effect} inverted={inverted}: trial active");
            if effect == "gaussian_blur" {
                let bar = host.session.state().settings_bar.clone().expect("blur settings bar");
                let layer = bar.items.iter().find_map(|item| match &item.option {
                    ToolOption::Property { layer, control, .. } if control.key == "sigma" => Some(*layer),
                    _ => None,
                }).expect("sigma control");
                let change = layer_ui::UiChange { revision: host.session.state().revision, regions: layer_ui::regions::ALL, ..Default::default() };
                let controls = layer_ui::UiSnapshot::from_state(host.session.state(), change, 0)
                    .publish_session(&mut host.session, change, 0)
                    .controls;
                let action = controls.wrap_action(
                    layer_ui::ControlSurface::SettingsBar,
                    UiAction::Effect {
                        action: EffectAction::Set {
                            layer,
                            key: "sigma".into(),
                            value: layer_core::EffectValue::Number(16.0),
                        },
                    },
                ).unwrap();
                host.dispatch(action).unwrap();
                settle(&mut host);
            }
            let preview = presented(&host, &probes);
            if inverted {
                assert_eq!(preview[..3], before[..3], "{effect} inverted: inside selection stays unchanged");
                assert_ne!(preview[4], before[4], "{effect} inverted: seam tile outside selection changes");
                if effect == "invert" {
                    assert_ne!(preview[3], before[3], "{effect} inverted: flat tile outside selection changes");
                    assert_ne!(preview[5], before[5], "{effect} inverted: far tile outside selection changes");
                }
            } else {
                assert_ne!(preview[1], before[1], "{effect} plain: inside selection changes");
                assert_eq!(preview[3], before[3], "{effect} plain: seam tile outside selection stays unchanged");
                assert_eq!(preview[4], before[4], "{effect} plain: edge outside selection stays unchanged");
                assert_eq!(preview[5], before[5], "{effect} plain: far tile outside selection stays unchanged");
            }
            apply_filter_trial(&mut host);
            settle(&mut host);
            assert!(!host.session.has_filter_trial(), "{effect} inverted={inverted}: trial committed");
            let applied = presented(&host, &probes);
            assert_eq!(preview, applied, "{effect} inverted={inverted}: preview matches committed pixels");
            host.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
            settle(&mut host);
            assert_eq!(presented(&host, &probes), before, "{effect} inverted={inverted}: undo restores original pixels");
            if inverted {
                host.dispatch(UiAction::Invoke { command: CommandId::InvertSelection }).unwrap();
                settle(&mut host);
            }
        }
    }

    #[test]
    fn filter_handles_match_gradient_shader_and_raster_gradient_pixels() {
        use layer_ui::{CommandId, ContactPhase, EffectAction, PointerButton, PointerKind, ToolOption, UiInput};

        let document = layer_ui::new_drawing(512, 512, &layer_ui::Localizer::shared(layer_ui::UiLanguage::English)).unwrap();
        let (_reference, mut host) = gpu_document_host(layer_ui::Platform::Mac, document);
        host.resize(640, 640, 1.).unwrap();
        let clock = std::cell::Cell::new(0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        let settle = |host: &mut NativeHost| {
            frame_step(host, &clock, deadline);
            while !host.startup.complete
                || host.dirty
                || host.session.frame_demand() != layer_render::FrameDemand::Wait
                || host.session.engine().raster_backing_pending()
            {
                frame_step(host, &clock, deadline);
            }
        };
        settle(&mut host);
        host.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(layer_ui::WorkspaceState {
                layout: layer_ui::WorkspacePreset::Painter.layout(layer_ui::Platform::Mac),
                ..Default::default()
            }),
        }).unwrap();
        host.dispatch(UiAction::Invoke { command: CommandId::FitCanvas }).unwrap();
        host.dispatch(serde_json::from_value(json!({"type":"set_color","rgba":[0.2, 0.45, 0.8, 1.0]})).unwrap()).unwrap();
        for command in [CommandId::SelectAll, CommandId::FillSelection, CommandId::Deselect] {
            host.dispatch(UiAction::Invoke { command }).unwrap();
        }
        settle(&mut host);
        let filled = presented(&host, &[Point { x: 256., y: 256. }])[0];
        assert!(
            i32::from(filled[2]) > i32::from(filled[0]) + 40,
            "expected opaque filled layer before gradient trial: {filled:?}"
        );

        let doc_to_surface = |host: &NativeHost, pt: Point| -> [f32; 2] {
            let p = layer_core::Affine(host.session.state().camera.document_to_surface()).map(pt);
            [p.x, p.y]
        };
        let drag_handle = |host: &mut NativeHost, id: u64, from: [f32; 2], to: [f32; 2]| {
            for (phase, pos, dt) in [(ContactPhase::Down, from, 10), (ContactPhase::Move, to, 20), (ContactPhase::Up, to, 30)] {
                let reply = host.session.input(UiInput::Pointer {
                    id, kind: PointerKind::Mouse, phase, position: pos, button: PointerButton::Primary, time_ns: clock.get() + dt,
                }).unwrap();
                assert!(reply.handled && !reply.paint);
                host.dirty = true;
            }
        };

        host.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "gradient_fill".into() } }).unwrap();
        settle(&mut host);
        for (style, target_start, target_end) in [
            (0u32, Some(Point { x: 112., y: 256. }), Point { x: 400., y: 256. }),
            (1, None, Point { x: 400., y: 256. }),
            (2, None, Point { x: 400., y: 256. }),
        ] {
            let bar = host.session.state().settings_bar.clone().expect("gradient bar");
            let layer = bar.entries.iter().filter_map(|e| e.item.as_ref()).find_map(|item| match &item.option {
                ToolOption::Property { layer, .. } => Some(*layer),
                _ => None,
            }).expect("gradient trial layer");
            host.dispatch(UiAction::Effect {
                action: EffectAction::Set { layer, key: "style".into(), value: layer_core::EffectValue::Choice(style) },
            }).unwrap();
            settle(&mut host);
            let mut segs = Vec::new();
            if let Some(start_target) = target_start {
                host.session.append_layer_overlay(&mut segs);
                let axis = segs.iter().find(|s| s.marker == 1.).expect("gradient axis");
                let start_surface = doc_to_surface(&host, start_target);
                drag_handle(&mut host, 20 + u64::from(style), axis.from, start_surface);
                settle(&mut host);
                segs.clear();
            }
            host.session.append_layer_overlay(&mut segs);
            let axis = segs.iter().find(|s| s.marker == 1.).expect("gradient axis");
            let target_surface = doc_to_surface(&host, target_end);
            drag_handle(&mut host, 10 + u64::from(style), axis.to, target_surface);
            settle(&mut host);
            segs.clear();
            host.session.append_layer_overlay(&mut segs);
            let axis = segs.iter().find(|s| s.marker == 1.).expect("moved axis");
            let to_doc = host.session.state().camera.input_transform();
            let start_doc = to_doc.map(Point { x: axis.from[0], y: axis.from[1] });
            let end_doc = to_doc.map(Point { x: axis.to[0], y: axis.to[1] });
            let pixels = presented(&host, &[start_doc, end_doc]);
            assert!(pixels[0][0] < 30 && pixels[1][0] > 225, "style={style}: start={:?} end={:?}", pixels[0], pixels[1]);
        }
        let preview = presented(&host, &[Point { x: 256., y: 256. }, Point { x: 400., y: 256. }]);
        apply_filter_trial(&mut host);
        settle(&mut host);
        assert!(!host.session.has_filter_trial(), "applying gradient_fill exits the trial");
        let applied = presented(&host, &[Point { x: 256., y: 256. }, Point { x: 400., y: 256. }]);
        assert_eq!(preview, applied, "gradient_fill handle preview matches committed pixels");
        host.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        settle(&mut host);
        assert_eq!(presented(&host, &[Point { x: 256., y: 256. }])[0], filled, "undo restores filled layer");

        host.dispatch(UiAction::Layer {
            action: layer_ui::LayerAction::Tool {
                tool: layer_ui::LayerCanvasTool::Gradient { shape: layer_core::GradientShape::Linear },
            },
        }).unwrap();
        let from = doc_to_surface(&host, Point { x: 128., y: 256. });
        let to = doc_to_surface(&host, Point { x: 384., y: 256. });
        let t0 = clock.get();
        let records = [
            f64::from(from[0]), f64::from(from[1]), 1., 0., 0., 0., 0., (t0 + 1_000_000) as f64, 1.,
            f64::from(to[0]), f64::from(to[1]), 1., 0., 0., 0., 0., (t0 + 2_000_000) as f64, 2.,
            f64::from(to[0]), f64::from(to[1]), 1., 0., 0., 0., 0., (t0 + 3_000_000) as f64, 3.,
        ];
        pointer(&mut host, 50, 1, 0, &records, false).unwrap();
        settle(&mut host);
        let raster_px = presented(&host, &[Point { x: 132., y: 256. }, Point { x: 380., y: 256. }]);
        assert!(
            raster_px[0][0] < 100 && raster_px[1][0] > 200,
            "raster gradient tool paints foreground-to-background between endpoints: {raster_px:?}"
        );
    }

    #[test]
    fn clock_owner_8b_flatten_with_visible_image_object_under_warp() {
        use layer_core::authored::{ImageObject, OccurrenceContent};
        use layer_core::EffectValue;
        use layer_ui::{CommandId, EffectAction, UiAction, occurrence_token};
        let extent = [64, 64];
        let mut doc = layer_core::Document::new(
            layer_core::authored::PortableId::random(),
            extent[0],
            extent[1],
            layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() },
        );
        let source = layer_core::color::source::rgba8_source(extent, |x, y| {
            if ((x / 8) + (y / 8)).is_multiple_of(2) { [255, 255, 255, 255] } else { [0, 0, 0, 255] }
        });
        let (photo_occ, edit) = doc.create_object_layer_edit("Photo", ImageObject::new(source.into()), None, 0).unwrap();
        doc.apply(edit).unwrap();
        let gpu = layer_render_wgpu::WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let viewport = [128, 128];
        let mut session = UiSession::from_project(Renderer(Some(Box::new(gpu))), doc, layer_ui::BeginSource::Clean, viewport, layer_ui::Platform::Windows).unwrap();
        session.renderer_mut().0.as_mut().unwrap().finish_startup_catalog();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let step_to = |session: &mut UiSession<Renderer>, now_ns: u64, ready: &dyn Fn(&UiSession<Renderer>) -> bool| {
            loop {
                session.frame(now_ns, now_ns).unwrap();
                session.renderer_mut().0.as_mut().unwrap().wait_idle().unwrap();
                let gpu = session.engine().backend().0.as_ref().unwrap();
                if gpu.has_presentable_frame()
                    && !gpu.frame_preparation_pending()
                    && session.frame_demand() != layer_render::FrameDemand::Work
                    && ready(session)
                {
                    break;
                }
                assert!(std::time::Instant::now() < deadline, "session did not settle: {}", session.rendering_diagnostics());
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };
        session.dispatch(UiAction::Layer { action: layer_ui::LayerAction::Select { id: occurrence_token(photo_occ), mask: false } }).unwrap();
        session.dispatch(UiAction::Effect { action: EffectAction::Insert { effect: "domain_warp".into() } }).unwrap();
        let warp_occ = session.engine().document().working.occurrence.unwrap();
        assert_eq!(session.engine().document().scene().order()[..2], [warp_occ, photo_occ]);
        let warp_h = session.engine().document().scene().effect_handle(warp_occ).unwrap();
        let warp_tok = occurrence_token(warp_occ);
        session.dispatch(UiAction::Effect { action: EffectAction::Set { layer: warp_tok, key: "animate".into(), value: EffectValue::Toggle(true) } }).unwrap();
        session.dispatch(UiAction::Effect { action: EffectAction::Set { layer: warp_tok, key: "time".into(), value: EffectValue::Number(0.) } }).unwrap();
        session.dispatch(UiAction::Effect { action: EffectAction::Set { layer: warp_tok, key: "speed".into(), value: EffectValue::Number(1.) } }).unwrap();

        step_to(&mut session, 1_000_000_000, &|s| s.engine().metrics().frames >= 1);
        step_to(&mut session, 3_500_000_000, &|s| {
            s.engine().evaluation_context(&s.engine().document().artwork).phases.as_slice() == [(warp_h, 2.5)]
        });
        session.dispatch(UiAction::Effect { action: EffectAction::Set { layer: warp_tok, key: "speed".into(), value: EffectValue::Number(0.) } }).unwrap();
        let stopped_frames = session.engine().metrics().frames;
        step_to(&mut session, 3_500_000_000, &|s| s.engine().metrics().frames > stopped_frames && !s.engine().has_pending_document_edits());
        step_to(&mut session, 6_000_000_000, &|s| {
            let ctx = s.engine().evaluation_context(&s.engine().document().artwork);
            ctx.elapsed == 5.0 && ctx.phases.as_slice() == [(warp_h, 2.5)]
        });
        let snapshot_gpu = session.engine().backend().0.as_ref().unwrap().snapshot_gpu();
        let doc_before = session.engine().document().clone();
        let ctx_2_5 = session.engine().evaluation_context(&doc_before.artwork);
        let expected_2_5 = snapshot_gpu
            .capture_scene(doc_before.snapshot_with_context(ctx_2_5), layer_core::SceneScope::All, Default::default())
            .unwrap()
            .read_region([0, 0, extent[0], extent[1]])
            .unwrap();
        let ref_0 = snapshot_gpu
            .capture_scene(
                doc_before.snapshot_with_context(layer_core::EvaluationContext { elapsed: 0., phases: std::sync::Arc::default() }),
                layer_core::SceneScope::All,
                Default::default(),
            )
            .unwrap()
            .read_region([0, 0, extent[0], extent[1]])
            .unwrap();
        assert!(
            ref_0.iter().any(|p| p[0] <= 0.1 && p[3] >= 0.9) && ref_0.iter().any(|p| p[0] >= 0.9 && p[3] >= 0.9),
            "photo checkerboard must render"
        );
        let diff_indices: Vec<usize> = (0..expected_2_5.len())
            .filter(|&i| (expected_2_5[i][0] - ref_0[i][0]).abs() >= 0.5)
            .collect();
        assert!(diff_indices.len() >= 32, "expected >=32 differing pixels between phase 2.5 and 0, got {}", diff_indices.len());

        session.dispatch(UiAction::Invoke { command: CommandId::FlattenImage }).unwrap();
        if let Some(notice) = session.state().notice.clone() {
            let action = notice.actions.first().map(|a| a.id);
            session.dispatch(UiAction::Notice { id: notice.id, accept: true, action }).unwrap();
        }
        step_to(&mut session, 6_016_000_000, &|s| {
            s.engine().document().scene().occurrence(warp_occ).is_none()
                && !s.engine().has_pending_document_edits()
                && !s.engine().raster_backing_pending()
        });
        let flat_occ = session.engine().document().working.occurrence.unwrap();
        let OccurrenceContent::Paint(paint_h) = session.engine().document().scene().occurrence(flat_occ).unwrap().content else {
            panic!("expected flattened paint layer");
        };
        assert!(session.engine().document().artwork.paint.get(paint_h).unwrap().base.is_some(), "flatten with image object must run through Image capture");
        let flat_px = snapshot_gpu
            .capture_scene(
                session.engine().document().snapshot(),
                layer_core::SceneScope::Members(vec![flat_occ].into()),
                Default::default(),
            )
            .unwrap()
            .read_region([0, 0, extent[0], extent[1]])
            .unwrap();
        let max_err = flat_px
            .iter()
            .zip(&expected_2_5)
            .flat_map(|(a, b)| a.iter().zip(b).map(|(x, y)| (x - y).abs()))
            .fold(0f32, f32::max);
        let max_err_0 = flat_px
            .iter()
            .zip(&ref_0)
            .flat_map(|(a, b)| a.iter().zip(b).map(|(x, y)| (x - y).abs()))
            .fold(0f32, f32::max);
        assert!(
            max_err <= 0.02,
            "flattened paint must match pre-flatten phase 2.5 (max err vs 2.5 = {max_err}, vs 0 = {max_err_0})"
        );
        let wrong = diff_indices.iter().filter(|&&i| (flat_px[i][0] - expected_2_5[i][0]).abs() > 0.02).count();
        assert_eq!(wrong, 0, "{wrong} differing pixels diverged from phase 2.5 (max err vs 0 = {max_err_0})");
    }
}

#[cfg(all(test,not(target_arch="wasm32")))]
mod test_support {
    use layer_core::{Document, SourceTarget, authored::{PaintSource, Composition}};
    pub fn frames_until(owner: &mut super::NativeHost, ready: impl Fn(&layer_core::Document) -> bool) {
        let started = std::time::Instant::now();
        loop {
            let now = started.elapsed().as_nanos() as u64;
            owner.prepare_canvas_frame(now, now, true).unwrap();
            if owner.startup.canvas_ready && owner.session.can_park_document() && !owner.session.engine().raster_backing_pending()
                && ready(owner.session.engine().document()) { break; }
            assert!(started.elapsed() < std::time::Duration::from_secs(30), "canvas startup timed out");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
    pub fn active_source(document: &Document) -> &PaintSource {
        let SourceTarget::Paint(handle) = document.working.target.unwrap() else { panic!("paint target"); };
        document.artwork.paint.get(handle).unwrap()
    }
    pub fn active_source_mut(document: &mut Document) -> &mut PaintSource {
        let SourceTarget::Paint(handle) = document.working.target.unwrap() else { panic!("paint target"); };
        document.artwork.paint.get_mut(handle).unwrap()
    }
    pub fn composition_mut(document: &mut Document) -> &mut Composition {
        document.artwork.compositions.get_mut(document.artwork.root).unwrap()
    }
    pub fn hide_paper(document: &mut Document) {
        let handles = document.scene().constant_backdrop().to_vec();
        for handle in handles { document.artwork.occurrences.get_mut(handle).unwrap().visible = false; }
    }

}
