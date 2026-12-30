use crate::protocol::{DriverInput, InputDriver, PenInputPhase};
use ctk_headless::{
    HeadlessAccessibilityHandle, HeadlessEmbeddedHost, HeadlessPresentationDriver,
    HeadlessRuntimePlatform, HeadlessServices, HeadlessShellController, HeadlessWindowConfig,
    ImeEvent as HeadlessImeEvent, ImeState as HeadlessImeState, InputPhase, KEYSYM_ESCAPE,
    KEYSYM_RETURN, KeyEvent, KeyModifiers, MouseButton, PenPhase as HeadlessPenPhase,
    PopupSlot as HeadlessPopupSlot, PresentationMode, SyntheticClock,
};
use ctk_runtime::platform::RuntimePlatform;
pub use ctk_headless::{HeadlessEvent, PenPhase, PenTool};
pub use ctk_runtime::services::FileChoice;
use layer_canvas_host::display_color::ViewColor;
use layer_canvas_host::frame_clock::FrameClock;
use layer_canvas_host::pacing::FrameFeedback;
use layer_canvas_host::surface::{CameraFeedbackSample, CanvasParent, CanvasSurface, DrawableTarget, Geometry, HdrOutput, LaunchCompletion, OutputScale};
use layer_color::screen::ScreenColor;
use layer_render_wgpu::SdrSurfaceColor;
use layer_ui::{ContactPhase, ScreenInfo};
use layer_ui_app::TargetQuery;
use layer_ui_owner::{
    CanvasHostInit, GpuApp, HostServices, OwnerQuery, headless_pen_device_info,
};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const READY_HANG_GUARD: Duration = Duration::from_secs(300);

#[derive(Clone, Debug)]
pub struct HeadlessAppConfig {
    pub window: HeadlessWindowConfig,
    pub workspaces_dir: Option<PathBuf>,
    pub storage_roots: Option<layer_ui_owner::StorageRoots>,
    pub downloads_dir: Option<PathBuf>,
    pub settings_path: Option<PathBuf>,
    pub screen: Option<ScreenInfo>,
    pub hdr: bool,
}

impl Default for HeadlessAppConfig {
    fn default() -> Self {
        let mut window = HeadlessWindowConfig::default();
        window.app_id = "art.capycanvas.Headless".into();
        Self {
            window,
            workspaces_dir: None,
            storage_roots: None,
            downloads_dir: None,
            settings_path: None,
            screen: Some(ScreenInfo {
                extent: [1600, 1000],
                ppi: Some(96),
            }),
            hdr: false,
        }
    }
}

impl HeadlessAppConfig {
    pub fn with_initial_size(mut self, size: [u32; 2]) -> Self {
        self.window = self.window.with_initial_size(size);
        self
    }

    pub fn with_maximized_size(mut self, size: [u32; 2]) -> Self {
        self.window = self.window.with_maximized_size(size);
        self
    }

    pub fn with_scale(mut self, scale: f64) -> Self {
        self.window = self.window.with_scale(scale);
        self
    }

    pub fn with_form_factor(mut self, form_factor: ctk_runtime::platform::FormFactor) -> Self {
        self.window = self.window.with_form_factor(form_factor);
        self
    }

    pub fn with_refresh_hz(mut self, refresh_hz: f64) -> Self {
        self.window = self.window.with_refresh_hz(refresh_hz);
        self
    }

    pub fn with_stepped_loops(mut self) -> Self {
        self.window = self.window.with_stepped_loops();
        self
    }

    pub fn with_live_clock(mut self) -> Self {
        self.window = self.window.with_live_clock();
        self
    }

    pub fn with_presentation_mode(mut self, mode: PresentationMode) -> Self {
        self.window = self.window.with_presentation_mode(mode);
        self
    }

    pub fn with_workspaces_dir(mut self, dir: PathBuf) -> Self {
        self.workspaces_dir = Some(dir);
        self
    }

    pub fn with_storage_roots(mut self, roots: layer_ui_owner::StorageRoots) -> Self {
        self.storage_roots = Some(roots);
        self
    }

    pub fn with_downloads_dir(mut self, dir: PathBuf) -> Self {
        self.downloads_dir = Some(dir);
        self
    }

    pub fn with_settings_path(mut self, path: PathBuf) -> Self {
        self.settings_path = Some(path);
        self
    }
}

pub type RecordedCanvasFrame = (u64, [u32; 2], Vec<u8>);

struct HeadlessCanvasShared {
    driver: HeadlessPresentationDriver,
    hdr: bool,
    presents: AtomicU64,
    last_extent: Mutex<[u32; 2]>,
    last_frame: Mutex<Option<ctk_headless::OffscreenFrameSnapshot>>,
    last_camera: Mutex<Option<[f32; 6]>>,
    recording: std::sync::atomic::AtomicBool,
    recorded: Mutex<Vec<RecordedCanvasFrame>>,
    drawable: Mutex<Option<DrawableTarget>>,
    wake: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

#[derive(Clone)]
pub struct HeadlessCanvasHandle {
    shared: Arc<HeadlessCanvasShared>,
}

impl HeadlessCanvasHandle {
    pub fn presents(&self) -> u64 {
        self.shared.presents.load(Ordering::Acquire)
    }

    pub fn set_drawable(&self, target: Option<DrawableTarget>) {
        *self.shared.drawable.lock().unwrap() = target;
        let wake = self.shared.wake.lock().unwrap().clone().filter(|_| target.is_some());
        if let Some(wake) = wake { wake(); }
    }

    pub fn last_extent(&self) -> [u32; 2] {
        *self.shared.last_extent.lock().unwrap()
    }

    pub fn last_frame(&self) -> Option<ctk_headless::OffscreenFrameSnapshot> {
        self.shared.last_frame.lock().unwrap().clone()
    }

    pub fn last_camera(&self) -> Option<[f32; 6]> {
        *self.shared.last_camera.lock().unwrap()
    }

    pub fn take_last_frame(&self) -> Option<ctk_headless::OffscreenFrameSnapshot> {
        self.shared.last_frame.lock().unwrap().take()
    }

    pub fn readback_bgra8(&self) -> Option<([u32; 2], Vec<u8>)> {
        let frame = self.last_frame()?;
        Some((frame.extent, frame.readback_bgra8()))
    }

    pub fn set_record_frames(&self, recording: bool) {
        self.shared.recording.store(recording, Ordering::Release);
    }

    pub fn take_recorded_frames(&self) -> Vec<RecordedCanvasFrame> {
        std::mem::take(&mut *self.shared.recorded.lock().unwrap())
    }
}

struct HeadlessCanvasParent {
    shared: Arc<HeadlessCanvasShared>,
}

impl HeadlessCanvasParent {
    fn new(driver: HeadlessPresentationDriver, hdr: bool) -> (Arc<Self>, HeadlessCanvasHandle) {
        let shared = Arc::new(HeadlessCanvasShared {
            driver,
            hdr,
            presents: AtomicU64::new(0),
            last_extent: Mutex::new([0, 0]),
            last_frame: Mutex::new(None),
            last_camera: Mutex::new(None),
            recording: std::sync::atomic::AtomicBool::new(false),
            recorded: Mutex::new(Vec::new()),
            drawable: Mutex::new(Some(DrawableTarget::default())),
            wake: Mutex::new(None),
        });
        (
            Arc::new(Self {
                shared: shared.clone(),
            }),
            HeadlessCanvasHandle { shared },
        )
    }
}

impl CanvasParent for HeadlessCanvasParent {
    fn create_surface(&self, clock: Arc<FrameClock>) -> Result<Box<dyn CanvasSurface>, String> {
        Ok(Box::new(HeadlessCanvasSurface {
            shared: self.shared.clone(),
            frame_clock: clock,
            last_geometry: None,
            initial_commit_requested: AtomicBool::new(false),
            initial_applied: false,
            pending_launch: Mutex::new(VecDeque::new()),
            pending_feedback: VecDeque::new(),
            presenting: HashMap::new(),
            presented: Vec::new(),
            camera_feedback: Vec::new(),
            seen_vblank_epoch: self.shared.driver.vblank_epoch(),
        }))
    }
}

struct PendingCanvasFeedback {
    id: u64,
    camera: Option<([f32; 6], u64, u64, Option<usize>)>,
}

struct HeadlessCanvasSurface {
    shared: Arc<HeadlessCanvasShared>,
    frame_clock: Arc<FrameClock>,
    last_geometry: Option<Geometry>,
    initial_commit_requested: AtomicBool,
    initial_applied: bool,
    pending_launch: Mutex<VecDeque<Arc<LaunchCompletion>>>,
    pending_feedback: VecDeque<PendingCanvasFeedback>,
    presenting: HashMap<u64, PendingCanvasFeedback>,
    presented: Vec<[u64; 4]>,
    camera_feedback: Vec<CameraFeedbackSample>,
    seen_vblank_epoch: u64,
}

impl HeadlessCanvasSurface {
    fn complete_commit(&mut self) {
        if self.initial_commit_requested.swap(false, Ordering::AcqRel) {
            self.initial_applied = true;
        }
        let mut launch = self.pending_launch.lock().unwrap();
        while let Some(completion) = launch.pop_front() {
            completion.parent_committed();
        }
    }

    fn complete_feedback(&mut self, entry: PendingCanvasFeedback, present_ns: u64) {
        let period = self.shared.driver.clock().period_ns();
        self.frame_clock.observe(present_ns, period);
        self.presented.push([entry.id, present_ns, period, 1]);
        if let Some((matrix, rev, chrome_rev, queued)) = entry.camera {
            self.camera_feedback.push((entry.id, matrix, rev, chrome_rev, queued));
        }
    }
}

impl CanvasSurface for HeadlessCanvasSurface {
    fn offscreen_format(&self) -> Option<wgpu::TextureFormat> {
        Some(self.shared.driver.format())
    }

    fn on_offscreen_frame(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture: &wgpu::Texture,
        extent: [u32; 2],
    ) {
        let snapshot = ctk_headless::OffscreenFrameSnapshot::new(
            device.clone(),
            queue.clone(),
            texture.clone(),
            extent,
            Vec::new(),
        );
        if self.shared.recording.load(Ordering::Acquire) {
            let seq = self.shared.presents.load(Ordering::Acquire) + 1;
            let bytes = snapshot.readback_bgra8();
            self.shared.recorded.lock().unwrap().push((seq, extent, bytes));
        }
        *self.shared.last_extent.lock().unwrap() = extent;
        *self.shared.last_frame.lock().unwrap() = Some(snapshot);
        if let Some((matrix, ..)) = self.pending_feedback.back().and_then(|feedback| feedback.camera) {
            *self.shared.last_camera.lock().unwrap() = Some(matrix);
        }
    }

    fn on_offscreen_present(&mut self, extent: [u32; 2]) {
        *self.shared.last_extent.lock().unwrap() = extent;
        self.shared.presents.fetch_add(1, Ordering::AcqRel);
        self.complete_commit();
        let auto = self.shared.driver.mode() == PresentationMode::Auto;
        let now = self.shared.driver.clock().now_ns();
        while let Some(entry) = self.pending_feedback.pop_front() {
            if auto {
                self.complete_feedback(entry, now);
            } else {
                self.presenting.insert(self.shared.driver.request_canvas_feedback(), entry);
            }
        }
    }

    fn drawable_target(&self) -> Option<DrawableTarget> {
        *self.shared.drawable.lock().unwrap()
    }

    fn set_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        *self.shared.wake.lock().unwrap() = Some(wake);
    }

    fn compositor_gpu(&mut self) -> Result<Option<String>, String> {
        Ok(None)
    }

    fn target(&self) -> wgpu::SurfaceTargetUnsafe {
        unreachable!("headless canvas surface renders offscreen")
    }

    fn describe_hdr(&mut self) -> Result<Option<HdrOutput>, String> {
        Ok(self.shared.hdr.then_some(HdrOutput::SystemMapped(SdrSurfaceColor::ExtendedSrgb)))
    }

    fn compositor_describes_wide_color(&mut self) -> Result<bool, String> {
        Ok(false)
    }

    fn describe_sdr(&mut self) -> Result<ViewColor, String> {
        Ok(ViewColor::Srgb)
    }

    fn dispatch(&mut self) -> Result<(), String> {
        let epoch = self.shared.driver.vblank_epoch();
        if epoch != self.seen_vblank_epoch {
            self.seen_vblank_epoch = epoch;
            self.complete_commit();
        }
        let mut presented = self.shared.driver.take_canvas_presented(|token| self.presenting.contains_key(&token));
        presented.sort_unstable_by_key(|&(token, _)| token);
        for (token, present_ns) in presented {
            let entry = self.presenting.remove(&token).expect("owned canvas feedback");
            self.complete_feedback(entry, present_ns);
        }
        Ok(())
    }

    fn take_initial_commit(&mut self) -> bool {
        std::mem::take(&mut self.initial_applied)
    }

    fn screen_color(&self) -> (u64, ScreenColor) {
        (1, ScreenColor::default())
    }

    fn take_presented(&mut self) -> Vec<[u64; 4]> {
        std::mem::take(&mut self.presented)
    }

    fn take_camera_feedback(&mut self) -> Vec<CameraFeedbackSample> {
        std::mem::take(&mut self.camera_feedback)
    }

    fn feedback_pending(&self) -> bool {
        !self.pending_feedback.is_empty() || !self.presenting.is_empty()
    }

    fn watching_display(&self) -> bool {
        false
    }

    fn set_clock(&mut self, clock: Arc<FrameClock>) {
        self.frame_clock = clock;
    }

    fn has_viewport(&self) -> bool {
        true
    }

    fn geometry(&mut self, geometry: Geometry) -> bool {
        let changed = self.last_geometry != Some(geometry);
        self.last_geometry = Some(geometry);
        changed
    }

    fn initial_commit(&self) {
        self.initial_commit_requested.store(true, Ordering::Release);
    }

    fn launch_frame(&self, completion: Arc<LaunchCompletion>) {
        self.pending_launch.lock().unwrap().push_back(completion);
    }

    fn feedback(&mut self, id: u64, _frame: FrameFeedback) {
        self.pending_feedback
            .push_back(PendingCanvasFeedback { id, camera: None });
    }

    fn feedback_camera(
        &mut self,
        id: u64,
        _frame: FrameFeedback,
        matrix: [f32; 6],
        revision: u64,
        chrome_revision: u64,
        queued_frames_at_chrome_admission: Option<usize>,
    ) {
        self.pending_feedback.push_back(PendingCanvasFeedback {
            id,
            camera: Some((
                matrix,
                revision,
                chrome_revision,
                queued_frames_at_chrome_admission,
            )),
        });
    }

    fn set_viewport_crop(&mut self, _physical: [u32; 2], _scale: OutputScale) {}
}

struct HeadlessHostServices {
    workspaces_dir: Option<PathBuf>,
    storage_roots: Option<layer_ui_owner::StorageRoots>,
    downloads_dir: Option<PathBuf>,
    settings_path: PathBuf,
    remove_settings_on_drop: bool,
}

impl Drop for HeadlessHostServices {
    fn drop(&mut self) {
        if self.remove_settings_on_drop {
            let _ = std::fs::remove_file(&self.settings_path);
        }
    }
}

impl HostServices for HeadlessHostServices {
    fn init_process(&self) {
        if layer_core::temp_files::directory().is_err() {
            layer_core::temp_files::set_directory(std::env::temp_dir()).expect("headless temporary storage");
        }
    }

    fn canvas_platform(&self) -> layer_canvas_host::platform::CanvasPlatform {
        layer_linux_common::canvas::platform()
    }

    fn system_status(&self) -> Option<layer_ui_owner::SystemStatus> {
        None
    }

    fn workspace_store(&self) -> Option<layer_ui_owner::HostStore> {
        self.workspaces_dir.as_deref().and_then(|dir| layer_ui_owner::HostStore::shared(dir).ok())
    }

    fn settings_store(&self) -> Result<Option<layer_ui_owner::SettingsStore>, String> {
        Ok(Some(layer_ui_owner::SettingsStore::file(self.settings_path.clone())))
    }

    fn storage_roots(&self) -> Result<Option<layer_ui_owner::StorageRoots>, String> {
        Ok(self.storage_roots.clone())
    }

    fn downloads_dir(&self) -> Option<PathBuf> {
        self.downloads_dir.clone()
    }

    fn starter_drawings(&self) -> &'static [layer_ui::gallery::StarterDrawing] {
        &[]
    }
}

pub struct HeadlessController {
    shell: HeadlessShellController,
    canvas: HeadlessCanvasHandle,
}

impl HeadlessController {
    pub fn clock(&self) -> &Arc<SyntheticClock> {
        self.shell.clock()
    }

    pub fn step_idle(&self) -> bool {
        self.shell.step_idle()
    }

    fn advance(&self, step: impl FnOnce(&SyntheticClock) -> u64) -> u64 {
        self.sync_shell();
        let next = step(self.clock());
        self.wake_wakers();
        next
    }

    pub fn settle(&self) -> Option<u64> {
        self.shell.settle()
    }

    pub fn advance_to_next_deadline(&self) -> bool {
        self.shell.advance_to_next_deadline()
    }

    pub fn presentation(&self) -> &HeadlessPresentationDriver {
        self.shell.presentation()
    }

    pub fn canvas(&self) -> &HeadlessCanvasHandle {
        &self.canvas
    }

    pub fn accessibility(&self) -> &HeadlessAccessibilityHandle {
        self.shell.accessibility()
    }

    pub fn ime_state(&self) -> HeadlessImeState {
        self.shell.ime_state()
    }

    pub fn inject(&self, event: HeadlessEvent) -> u64 {
        self.shell.inject(event)
    }

    pub fn sync_shell(&self) {
        self.shell.sync_shell();
    }

    pub fn wake_wakers(&self) {
        self.shell.wake_wakers();
    }

    pub fn tick_vblank(&self) -> u64 {
        self.shell.tick_vblank()
    }
}

pub struct HeadlessInputDriver {
    controller: HeadlessController,
    last_pointer: [f32; 2],
}

impl HeadlessInputDriver {
    pub fn new(controller: HeadlessController) -> Self {
        Self {
            controller,
            last_pointer: [0.0, 0.0],
        }
    }

    pub fn controller(&self) -> &HeadlessController {
        &self.controller
    }
}

impl InputDriver for HeadlessInputDriver {
    fn perform(&mut self, events: &[DriverInput]) -> Vec<u64> {
        let mut timestamps = Vec::new();
        for event in events {
            match event {
                DriverInput::PointerMove { point } => {
                    let pos = [point[0] as f32, point[1] as f32];
                    self.last_pointer = pos;
                    timestamps.push(self.controller.inject(HeadlessEvent::PointerMove {
                        position_logical: pos,
                    }));
                }
                DriverInput::PointerButton { down } => {
                    timestamps.push(self.controller.inject(HeadlessEvent::PointerButton {
                        button: MouseButton::Primary,
                        pressed: *down,
                    }));
                }
                DriverInput::Touch { phase, slot, point } => {
                    let pos = point
                        .map(|p| [p[0] as f32, p[1] as f32])
                        .unwrap_or([f32::NAN, f32::NAN]);
                    let headless_phase = match phase {
                        ContactPhase::Down => InputPhase::Down,
                        ContactPhase::Move => InputPhase::Move,
                        ContactPhase::Up => InputPhase::Up,
                        ContactPhase::Cancel => InputPhase::Cancel,
                    };
                    timestamps.push(self.controller.inject(HeadlessEvent::Touch {
                        slot: slot.unwrap_or(0),
                        phase: headless_phase,
                        position_logical: pos,
                    }));
                }
                DriverInput::Pen {
                    phase,
                    point,
                    pressure,
                } => {
                    let stamp = if *phase == PenInputPhase::Leave {
                        self.controller.inject(HeadlessEvent::PenLeave)
                    } else {
                        let pen_phase = match phase {
                            PenInputPhase::Down => HeadlessPenPhase::Down,
                            PenInputPhase::Move => HeadlessPenPhase::Move,
                            PenInputPhase::Up => HeadlessPenPhase::Up,
                            PenInputPhase::Leave => unreachable!(),
                        };
                        let pos = point
                            .map(|p| [p[0] as f32, p[1] as f32])
                            .unwrap_or(self.last_pointer);
                        self.controller.inject(HeadlessEvent::Pen {
                            phase: pen_phase,
                            position_logical: pos,
                            pressure: pressure.unwrap_or(1.0) as f32,
                            tilt_radians: [0.0, 0.0],
                            twist_radians: 0.0,
                            distance: 0.0,
                            tool: PenTool::Pen,
                        })
                    };
                    timestamps.push(stamp);
                }
                DriverInput::Wheel { delta } => {
                    timestamps.push(self.controller.inject(HeadlessEvent::Scroll {
                        position_logical: self.last_pointer,
                        delta_logical: [delta[0] as f32 * 24.0, delta[1] as f32 * 24.0],
                    }));
                }
                DriverInput::Key { keysym, down } => {
                    if *down {
                        timestamps.push(self.controller.inject(HeadlessEvent::Key {
                            key: KeyEvent {
                                keysym: *keysym,
                                utf8: if *keysym == KEYSYM_RETURN {
                                    "\r".into()
                                } else {
                                    String::new()
                                },
                                modifiers: KeyModifiers::default(),
                            },
                        }));
                    }
                }
                DriverInput::WaitMs { ms } => {
                    self.controller.advance(|clock| clock.advance_ms(*ms));
                }
                DriverInput::Capture { .. } => {}
            }
        }
        self.controller.sync_shell();
        timestamps
    }
}

pub struct HeadlessApp {
    app: GpuApp,
    controller: HeadlessController,
    services: HeadlessServices,
}

impl HeadlessApp {
    pub fn launch(config: HeadlessAppConfig) -> Result<Self, String> {
        Self::launch_on(config, |platform| platform)
    }

    fn launch_on(
        config: HeadlessAppConfig,
        platform: impl FnOnce(Box<HeadlessRuntimePlatform>) -> Box<dyn RuntimePlatform<HeadlessEmbeddedHost>>,
    ) -> Result<Self, String> {
        let app_id = config.window.app_id.clone();
        let initial_size = config.window.initial_size;
        let screen = Some(config.screen.unwrap_or(ScreenInfo {
            extent: initial_size,
            ppi: Some(96),
        }));
        let hdr = config.hdr;
        let remove_settings_on_drop = config.settings_path.is_none();
        let settings_path = config.settings_path.unwrap_or_else(|| {
            std::env::temp_dir().join(format!("capy-headless-settings-{}.json", layer_core::PortableId::random()))
        });
        let services: Arc<dyn HostServices> = Arc::new(HeadlessHostServices {
            workspaces_dir: config.workspaces_dir,
            storage_roots: config.storage_roots,
            downloads_dir: config.downloads_dir,
            settings_path,
            remove_settings_on_drop,
        });
        let (platform_box, controller_rx) = HeadlessRuntimePlatform::new(config.window);
        let platform_services = platform_box.services();
        let canvas_slot = Arc::new(Mutex::new(None));
        let canvas_slot_init = canvas_slot.clone();
        let app = GpuApp::launch_with_platform(
            &app_id,
            initial_size,
            services,
            platform(platform_box),
            move |embedded: HeadlessEmbeddedHost| {
                let (parent, handle) = HeadlessCanvasParent::new(embedded.driver, hdr);
                *canvas_slot_init.lock().unwrap() = Some(handle);
                Ok(CanvasHostInit {
                    parent,
                    surface_lease: Arc::new(()),
                    screen,
                    pen_info_fn: Arc::new(headless_pen_device_info),
                })
            },
        )?;
        let shell = controller_rx
            .recv_timeout(Duration::from_secs(10))
            .map_err(|_| "headless shell did not publish controller".to_string())?;
        let canvas = canvas_slot
            .lock()
            .unwrap()
            .take()
            .ok_or_else(|| "headless canvas handle not initialized".to_string())?;
        Ok(Self {
            app,
            controller: HeadlessController { shell, canvas },
            services: platform_services,
        })
    }

    pub fn launch_default() -> Result<Self, String> {
        Self::launch(HeadlessAppConfig::default())
    }

    pub fn app(&self) -> &GpuApp {
        &self.app
    }

    pub fn controller(&self) -> &HeadlessController {
        &self.controller
    }

    pub fn wait_until(&self, timeout: Duration, done: impl FnMut() -> bool) -> bool {
        crate::wait::wait_until(timeout, &|| { self.controller.step_idle(); }, done)
    }

    pub fn services(&self) -> &HeadlessServices {
        &self.services
    }

    pub fn clock(&self) -> &Arc<SyntheticClock> {
        self.controller.clock()
    }

    pub fn presentation(&self) -> &HeadlessPresentationDriver {
        self.controller.presentation()
    }

    pub fn canvas(&self) -> &HeadlessCanvasHandle {
        self.controller.canvas()
    }

    pub fn accessibility(&self) -> &HeadlessAccessibilityHandle {
        self.controller.accessibility()
    }

    pub fn ime_state(&self) -> HeadlessImeState {
        self.controller.ime_state()
    }

    pub fn advance_ns(&self, delta_ns: u64) -> u64 {
        self.controller.advance(|clock| clock.advance_ns(delta_ns))
    }

    pub fn advance_ms(&self, delta_ms: u64) -> u64 {
        self.controller.advance(|clock| clock.advance_ms(delta_ms))
    }

    pub fn advance_frame(&self) -> u64 {
        self.controller.advance(SyntheticClock::advance_frame)
    }

    pub fn tick_vblank(&self) -> u64 {
        self.controller.tick_vblank()
    }

    pub fn tick_vblank_at(&self, target_ns: u64) -> u64 {
        self.controller.shell.tick_vblank_at(target_ns)
    }

    pub fn inject(&self, event: HeadlessEvent) -> u64 {
        self.controller.inject(event)
    }

    pub fn sync_shell(&self) {
        self.controller.sync_shell();
    }

    pub fn pointer_move(&self, position_logical: [f32; 2]) {
        self.inject(HeadlessEvent::PointerMove { position_logical });
    }

    pub fn pointer_press(&self, button: MouseButton, position_logical: [f32; 2]) {
        self.pointer_move(position_logical);
        self.inject(HeadlessEvent::PointerButton {
            button,
            pressed: true,
        });
    }

    pub fn pointer_release(&self, button: MouseButton, position_logical: [f32; 2]) {
        self.pointer_move(position_logical);
        self.inject(HeadlessEvent::PointerButton {
            button,
            pressed: false,
        });
    }

    pub fn pointer_click(&self, position_logical: [f32; 2]) {
        self.pointer_press(MouseButton::Primary, position_logical);
        self.advance_ms(16);
        self.pointer_release(MouseButton::Primary, position_logical);
    }

    pub fn touch_drag(
        &self,
        slot: i32,
        from: [f32; 2],
        to: [f32; 2],
        steps: usize,
        step_ms: u64,
    ) {
        let steps = steps.max(1);
        self.inject(HeadlessEvent::Touch {
            slot,
            phase: InputPhase::Down,
            position_logical: from,
        });
        for i in 1..=steps {
            self.advance_ms(step_ms);
            let t = i as f32 / steps as f32;
            let pos = [
                from[0] + (to[0] - from[0]) * t,
                from[1] + (to[1] - from[1]) * t,
            ];
            self.inject(HeadlessEvent::Touch {
                slot,
                phase: InputPhase::Move,
                position_logical: pos,
            });
        }
        self.advance_ms(step_ms);
        self.inject(HeadlessEvent::Touch {
            slot,
            phase: InputPhase::Up,
            position_logical: to,
        });
    }

    pub fn pen_stroke(&self, points: &[([f32; 2], f32)], step_ms: u64) {
        if points.is_empty() {
            return;
        }
        for (idx, &(pos, pressure)) in points.iter().enumerate() {
            if idx > 0 {
                self.advance_ms(step_ms);
            }
            let phase = if idx == 0 {
                HeadlessPenPhase::Down
            } else {
                HeadlessPenPhase::Move
            };
            self.inject(HeadlessEvent::Pen {
                phase,
                position_logical: pos,
                pressure,
                tilt_radians: [0.0, 0.0],
                twist_radians: 0.0,
                distance: 0.0,
                tool: PenTool::Pen,
            });
        }
        let &(last_pos, _) = points.last().unwrap();
        self.advance_ms(step_ms);
        self.inject(HeadlessEvent::Pen {
            phase: HeadlessPenPhase::Up,
            position_logical: last_pos,
            pressure: 0.0,
            tilt_radians: [0.0, 0.0],
            twist_radians: 0.0,
            distance: 0.0,
            tool: PenTool::Pen,
        });
        self.inject(HeadlessEvent::PenLeave);
    }

    pub fn scroll(&self, position_logical: [f32; 2], delta_logical: [f32; 2]) {
        self.inject(HeadlessEvent::Scroll {
            position_logical,
            delta_logical,
        });
    }

    pub fn key_press(&self, key: KeyEvent) {
        self.inject(HeadlessEvent::Key { key });
    }

    pub fn press_escape(&self) {
        self.key_press(KeyEvent {
            keysym: KEYSYM_ESCAPE,
            utf8: String::new(),
            modifiers: KeyModifiers::default(),
        });
    }

    pub fn press_enter(&self) {
        self.key_press(KeyEvent {
            keysym: KEYSYM_RETURN,
            utf8: "\r".into(),
            modifiers: KeyModifiers::default(),
        });
    }

    pub fn ime_event(&self, ime: HeadlessImeEvent) {
        self.inject(HeadlessEvent::Ime { ime });
    }

    pub fn resize(&self, logical_size: [u32; 2], scale: f64, resizing: bool) {
        let layout = self.app.layout();
        self.inject(HeadlessEvent::WindowConfigure {
            logical_size,
            scale,
            resizing,
            maximized: layout.maximized,
            activated: layout.activated,
        });
    }

    pub fn dismiss_popup(&self, slot: HeadlessPopupSlot) {
        self.inject(HeadlessEvent::PopupDismiss { slot });
    }

    pub fn wait_ready(&self, quiet_timeout: Duration) -> Result<OwnerQuery, String> {
        let start = Instant::now();
        let mut quiet_since = None;
        loop {
            if self.presentation().mode() == PresentationMode::Manual {
                self.tick_vblank();
            }
            let mut quiet = None;
            if self.app.layout().configured
                && self.app.ui_presents() > 0
                && self.presentation().main_presents() > 0
                && self.canvas().presents() > 0
            {
                let query = self.app.query_owner()?;
                if let Some(error) = &query.host_error {
                    return Err(error.clone());
                }
                if query.startup_complete
                    && query.paint_ready
                    && query.frames_rendered > 0
                    && query.frames_idle
                    && query.workspace_ready
                    && !query.workspace_busy
                    && !query.pending_document_edits
                    && self.app.target_rect(TargetQuery::MainMenu).is_some()
                    && self.app.target_rect(TargetQuery::LaunchCover).is_none()
                {
                    if self.presentation().mode() == PresentationMode::Manual {
                        self.tick_vblank();
                    }
                    return Ok(query);
                }
                quiet = (query.frames_idle && !query.compiling_shaders && !query.workspace_busy && !query.pending_document_edits)
                    .then_some(query);
            }
            quiet_since = quiet.as_ref().map(|_| quiet_since.unwrap_or_else(Instant::now));
            if let Some(query) = quiet.filter(|_| quiet_since.is_some_and(|since| since.elapsed() >= quiet_timeout)) {
                return Err(format!("The headless app went idle with no shader compile outstanding but never became ready: \
                    startup_complete={} paint_ready={} frames_rendered={} workspace_ready={} main_menu={} launch_cover={}",
                    query.startup_complete, query.paint_ready, query.frames_rendered, query.workspace_ready,
                    self.app.target_rect(TargetQuery::MainMenu).is_some(), self.app.target_rect(TargetQuery::LaunchCover).is_some()));
            }
            if start.elapsed() >= READY_HANG_GUARD {
                return Err("Timed out waiting for headless app ready".into());
            }
            self.controller.step_idle();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    pub fn wait_gallery_ready(&self, timeout: Duration) -> Result<OwnerQuery, String> {
        let mut failure = None;
        let mut ready = None;
        self.wait_until(timeout, || {
            if self.presentation().mode() == PresentationMode::Manual {
                self.tick_vblank();
            }
            if !self.app.layout().configured || self.app.ui_presents() == 0 {
                return false;
            }
            let query = match self.app.query_owner() {
                Ok(query) => query,
                Err(error) => {
                    failure = Some(error);
                    return true;
                }
            };
            if let Some(error) = &query.host_error {
                failure = Some(error.clone());
                return true;
            }
            let settled = query.startup_complete
                && query.workspace_ready
                && !query.workspace_busy
                && !query.pending_document_edits
                && self.app.target_rect(TargetQuery::GalleryNew).is_some()
                && self.app.target_rect(TargetQuery::LaunchCover).is_none()
                && self.app.ui_settled();
            if settled {
                ready = Some(query);
            }
            settled
        });
        match (failure, ready) {
            (Some(error), _) => Err(error),
            (None, Some(query)) => Ok(query),
            (None, None) => Err("Timed out waiting for the gallery to settle".into()),
        }
    }

    pub fn open_new_drawing_from_gallery(&self, timeout: Duration) -> Result<OwnerQuery, String> {
        self.wait_gallery_ready(timeout)?;
        let [x, y, width, height] = self.app.target_rect(TargetQuery::GalleryNew).ok_or("The gallery has no + New button")?;
        self.pointer_click([x + width * 0.5, y + height * 0.5]);
        let dialog_id = || self.app.shared.model.snapshot.load().as_ref().as_ref().and_then(|snap| snap.document.new_drawing.as_ref()).map(|view| view.id);
        let mut id = None;
        if !self.wait_until(timeout, || { self.advance_frame(); id = dialog_id(); id.is_some() }) {
            return Err("+ New did not open the New drawing dialog".into());
        }
        self.app.dispatch(layer_ui::UiAction::NewDrawing { id: id.unwrap(), action: layer_ui::NewDrawingAction::Create })?;
        self.wait_ready(timeout)
    }

    pub fn wait_ui_present(&self, after_count: u64, timeout: Duration) -> Result<u64, String> {
        let deadline = Instant::now() + timeout;
        loop {
            let count = self.app.ui_presents();
            if count > after_count {
                return Ok(count);
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "Timed out waiting for UI present > {after_count} (stuck at {count})"
                ));
            }
            self.controller.step_idle();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    pub fn present_latest_frame(&self, timeout: Duration) -> Result<(), String> {
        let deadline = Instant::now() + timeout;
        let first_vblank = self.presentation().vblank_epoch();
        loop {
            self.controller.sync_shell();
            crate::protocol::wait_owner_idle_stepping(&self.app, deadline.saturating_duration_since(Instant::now()), |_| true,
                "Timed out waiting for the app to finish reacting before the next vblank", &|| { self.advance_frame(); })?;
            let latest = self.app.shared.composed_chrome.latest();
            let committed = latest.as_ref().is_some_and(|frame| {
                frame.feedback != 0
                    && self.presentation().committed_main_feedback() >= frame.feedback
            });
            let current = latest.as_ref().is_some_and(|frame| frame.revision == self.app.ui_presents());
            let awaiting_vblank = current && self.presentation().main_frame_callback_pending();
            let shown = current && self.presentation().vblank_epoch() > first_vblank
                && latest.as_ref().is_some_and(|frame| !self.presentation().pending_main_feedback().contains(&frame.feedback));
            if self.app.ui_settled() && committed && (awaiting_vblank || shown) {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "Timed out presenting composed frame (ui_settled={} committed={} awaiting_vblank={} shown={})",
                    self.app.ui_settled(),
                    committed,
                    awaiting_vblank,
                    shown,
                ));
            }
            if awaiting_vblank {
                self.tick_vblank();
            } else {
                self.advance_frame();
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    pub fn wait_idle(&self, timeout: Duration) -> Result<OwnerQuery, String> {
        self.wait_owner_idle(timeout, |_| true, "Timed out waiting for headless app idle")
    }

    pub fn wait_settled(&self, timeout: Duration) -> Result<OwnerQuery, String> {
        self.wait_owner_idle(timeout, |_| self.app.ui_settled(), "Timed out waiting for the headless app to present its settled scene")
    }

    pub fn wait_compiled(&self, timeout: Duration) -> Result<OwnerQuery, String> {
        self.wait_owner_idle(timeout, |query| !query.compiling_shaders && self.app.ui_settled(),
            "Timed out waiting for the headless app to finish compiling shaders and settle")
    }

    fn wait_owner_idle(&self, timeout: Duration, settled: impl Fn(&OwnerQuery) -> bool, timed_out: &str) -> Result<OwnerQuery, String> {
        self.controller.sync_shell();
        crate::protocol::wait_owner_idle_stepping(&self.app, timeout, settled, timed_out, &|| {
            self.controller.step_idle();
        })
    }

    pub fn readback_main_bgra8(&self) -> Option<([u32; 2], Vec<u8>)> {
        let gpu = self.app.shared.composed_chrome.gpu()?;
        let frame = self.app.shared.composed_chrome.latest()?;
        let extent = frame.physical;
        let read = |tex: wgpu::Texture| {
            ctk_headless::OffscreenFrameSnapshot::new(
                gpu.device.clone(),
                gpu.queue.clone(),
                tex,
                extent,
                Vec::new(),
            ).readback_bgra8()
        };
        let mut pixels = read(frame.texture.clone());
        for layer in &frame.elevated {
            let over = read(layer.texture.clone());
            for (dst, src) in pixels.as_chunks_mut::<4>().0.iter_mut().zip(over.as_chunks::<4>().0) {
                let sa = src[3] as u16;
                if sa == 0 { continue; }
                let inv = 255 - sa;
                for c in 0..4 {
                    dst[c] = (src[c] as u16 + (dst[c] as u16 * inv + 127) / 255).min(255) as u8;
                }
            }
        }
        drop(frame);
        Some((extent, pixels))
    }

    pub fn readback_canvas_bgra8(&self) -> Option<([u32; 2], Vec<u8>)> {
        self.canvas().readback_bgra8()
    }

    pub fn readback_composed_bgra8(&self) -> Option<([u32; 2], Vec<u8>)> {
        self.readback_canvas_bgra8()
    }

    pub fn into_parts(self) -> (GpuApp, HeadlessController) {
        (self.app, self.controller)
    }

    pub fn close(self) {
        self.app.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk_runtime::platform::{
        AccessibilityFactory, JobLane, LoopHost, LoopSlot, LoopStage, PipelineCompiler, RuntimeClock, ShellLaunchConfig, SpawnedShell,
    };
    use ctk_render::test_support::HeldPipelines;
    use ctk_runtime::state::{CompSender, RuntimeCore, ShellUiSender};

    #[derive(Clone)]
    struct Prewarm(Option<Arc<Mutex<Option<JobLane>>>>);

    struct WithPrewarm(Box<HeadlessRuntimePlatform>, Prewarm);

    struct PrewarmLanes(Arc<dyn LoopHost>, Prewarm);

    impl LoopHost for PrewarmLanes {
        fn clock(&self) -> Arc<dyn RuntimeClock> {
            self.0.clock()
        }
        fn register(&self, stage: LoopStage, name: &'static str) -> Result<LoopSlot, String> {
            self.0.register(stage, name)
        }
        fn job_lane(&self, name: &str) -> Result<JobLane, String> {
            if name != "ui-shader-prewarm" { return self.0.job_lane(name); }
            let started = self.1.0.as_ref().ok_or("no prewarm thread")?;
            let lane = self.0.job_lane(name)?;
            *started.lock().unwrap() = Some(lane.clone());
            Ok(lane)
        }
        fn exit_signal(&self) -> (ctk_runtime::platform::ExitNotice, Box<dyn ctk_runtime::platform::ShellJoin>) {
            self.0.exit_signal()
        }
    }

    impl RuntimePlatform<HeadlessEmbeddedHost> for WithPrewarm {
        fn loop_host(&self) -> Arc<dyn LoopHost> {
            Arc::new(PrewarmLanes(self.0.loop_host(), self.1.clone()))
        }
        fn accessibility_factory(&self) -> AccessibilityFactory {
            self.0.accessibility_factory()
        }
        fn spawn_shell(
            self: Box<Self>,
            config: ShellLaunchConfig,
            shared: Arc<RuntimeCore>,
            comp_tx: CompSender,
            ui_tx: ShellUiSender,
        ) -> Result<SpawnedShell<HeadlessEmbeddedHost>, String> {
            self.0.spawn_shell(config, shared, comp_tx, ui_tx)
        }
    }

    #[test]
    fn launch_presents_with_lazy_pipelines_when_the_prewarm_lane_is_unavailable() {
        let headless = HeadlessApp::launch_on(HeadlessAppConfig::default(), |platform| Box::new(WithPrewarm(platform, Prewarm(None)))).unwrap();
        headless.wait_ready(Duration::from_secs(30)).unwrap();
        assert!(headless.app().ui_presents() > 0);
        headless.close();
    }

    #[test]
    fn closing_waits_for_the_last_shader_prewarm_job() {
        let started = Arc::new(Mutex::new(None));
        let prewarm = Prewarm(Some(started.clone()));
        let headless = HeadlessApp::launch_on(HeadlessAppConfig::default(), |platform| Box::new(WithPrewarm(platform, prewarm))).unwrap();
        headless.wait_ready(Duration::from_secs(30)).unwrap();
        let finished = Arc::new(AtomicBool::new(false));
        let done = finished.clone();
        started.lock().unwrap().take().unwrap().submit(Box::new(move || {
            std::thread::sleep(Duration::from_millis(500));
            done.store(true, Ordering::Release);
        }));
        headless.close();
        assert!(finished.load(Ordering::Acquire), "the app closed while a shader job still ran");
    }

    struct WithHeldPipelines(Box<HeadlessRuntimePlatform>, HeldPipelines);

    impl RuntimePlatform<HeadlessEmbeddedHost> for WithHeldPipelines {
        fn loop_host(&self) -> Arc<dyn LoopHost> {
            self.0.loop_host()
        }
        fn accessibility_factory(&self) -> AccessibilityFactory {
            self.0.accessibility_factory()
        }
        fn pipeline_compiler(&self) -> Arc<dyn PipelineCompiler> {
            Arc::new(self.1.clone())
        }
        fn spawn_shell(
            self: Box<Self>,
            config: ShellLaunchConfig,
            shared: Arc<RuntimeCore>,
            comp_tx: CompSender,
            ui_tx: ShellUiSender,
        ) -> Result<SpawnedShell<HeadlessEmbeddedHost>, String> {
            self.0.spawn_shell(config, shared, comp_tx, ui_tx)
        }
    }

    #[test]
    fn web2_the_ui_presents_only_once_its_pending_pipelines_compile() {
        let held = HeldPipelines::default();
        let platform_held = held.clone();
        let headless =
            HeadlessApp::launch_on(HeadlessAppConfig::default(), |platform| Box::new(WithHeldPipelines(platform, platform_held))).unwrap();
        let configured_by = Instant::now() + Duration::from_secs(30);
        while !headless.app().layout().configured {
            assert!(Instant::now() < configured_by, "the window was never configured");
            std::thread::sleep(Duration::from_millis(2));
        }
        let held_until = Instant::now() + Duration::from_secs(1);
        while Instant::now() < held_until {
            if headless.presentation().mode() == PresentationMode::Manual {
                headless.tick_vblank();
            }
            assert_eq!(headless.app().ui_presents(), 0, "the UI presented before its pipelines compiled");
            std::thread::sleep(Duration::from_millis(10));
        }
        held.release();
        headless.wait_ready(Duration::from_secs(30)).unwrap();
        assert!(headless.app().ui_presents() > 0);
        headless.close();
    }
}
