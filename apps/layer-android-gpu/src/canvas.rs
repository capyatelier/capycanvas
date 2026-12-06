use ctk_android::{NativeWindow, VsyncTimeline};
use ctk_runtime::linux::{monotonic_ns, thread_cpu_ms};
use layer_canvas_host::display_color::ViewColor;
use layer_canvas_host::frame_clock::FrameClock;
use layer_canvas_host::pacing::StrokeFrame;
use layer_canvas_host::platform::{CanvasPlatform, InkPresentation};
use layer_canvas_host::surface::{CanvasParent, CanvasSurface, Geometry, LaunchCompletion, OutputScale};
use layer_color::screen::ScreenColor;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

pub fn platform() -> CanvasPlatform {
    CanvasPlatform {
        instance_descriptor: || {
            let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
            descriptor.backends = wgpu::Backends::VULKAN;
            descriptor
        },
        hdr_color_space: (wgpu::SurfaceColorSpaces::PASS_THROUGH, wgpu::SurfaceColorSpace::PassThrough),
        presentation_refusal: |_| None,
        configure_surface: |config, caps| {
            config.alpha_mode = [wgpu::CompositeAlphaMode::Opaque, wgpu::CompositeAlphaMode::Inherit]
                .into_iter()
                .find(|mode| caps.alpha_modes.contains(mode))
                .unwrap_or(caps.alpha_modes[0]);
            config.present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
                wgpu::PresentMode::Mailbox
            } else {
                wgpu::PresentMode::Fifo
            };
        },
        swap_chain_addresses: |_| Vec::new(),
        monotonic_ns,
        thread_cpu_ms,
        frames_in_flight: 2,
        release_after_gpu: false,
        ink: InkPresentation::FrontBuffer,
    }
}

pub struct AndroidCanvasParent {
    pub window: Arc<NativeWindow>,
    pub vsync: Arc<VsyncTimeline>,
    pub buffer_quarter_turns: Arc<AtomicU32>,
}

impl CanvasParent for AndroidCanvasParent {
    fn create_surface(&self, clock: Arc<FrameClock>) -> Result<Box<dyn CanvasSurface>, String> {
        let mut surface = AndroidCanvasSurface {
            window: Arc::clone(&self.window),
            vsync: Arc::clone(&self.vsync),
            buffer_quarter_turns: Arc::clone(&self.buffer_quarter_turns),
            clock,
            last_geometry: None,
            initial_commit_requested: AtomicBool::new(false),
            initial_applied: false,
            pending_launch: Mutex::new(VecDeque::new()),
            pending_feedback: VecDeque::new(),
        };
        surface.observe_vsync(monotonic_ns());
        Ok(Box::new(surface))
    }
}

struct AndroidCanvasSurface {
    window: Arc<NativeWindow>,
    vsync: Arc<VsyncTimeline>,
    buffer_quarter_turns: Arc<AtomicU32>,
    clock: Arc<FrameClock>,
    last_geometry: Option<Geometry>,
    initial_commit_requested: AtomicBool,
    initial_applied: bool,
    pending_launch: Mutex<VecDeque<Arc<LaunchCompletion>>>,
    pending_feedback: VecDeque<StrokeFrame>,
}

impl AndroidCanvasSurface {
    fn observe_vsync(&mut self, now_ns: u64) -> (u64, u64) {
        let period_ns = self.vsync.period_ns();
        let vsync_ns = self.vsync.latest_vsync_ns(now_ns);
        self.clock.observe(if vsync_ns > 0 { vsync_ns } else { now_ns }, period_ns);
        (vsync_ns, period_ns)
    }
}

impl CanvasSurface for AndroidCanvasSurface {
    fn compositor_gpu(&mut self) -> Result<Option<String>, String> {
        Ok(None)
    }

    fn target(&self) -> wgpu::SurfaceTargetUnsafe {
        self.window.target()
    }

    fn describe_hdr(&mut self) -> Result<Option<layer_render_wgpu::SdrSurfaceColor>, String> {
        Ok(None)
    }

    fn compositor_describes_wide_color(&mut self) -> Result<bool, String> {
        Ok(false)
    }

    fn describe_sdr(&mut self) -> Result<ViewColor, String> {
        Ok(ViewColor::Srgb)
    }

    fn dispatch(&mut self) -> Result<(), String> {
        let now_ns = monotonic_ns();
        let (vsync_ns, period_ns) = self.observe_vsync(now_ns);
        if self.initial_commit_requested.swap(false, Ordering::AcqRel) {
            self.initial_applied = true;
        }
        for completion in self.pending_launch.lock().unwrap().drain(..) {
            completion.parent_committed();
        }
        while let Some(stroke) = self.pending_feedback.front() {
            let ready_ns = stroke.ready_ns.load(Ordering::Acquire);
            if ready_ns == 0 || (vsync_ns <= ready_ns && now_ns.saturating_sub(ready_ns) < period_ns) {
                break;
            }
            self.clock.presented(vsync_ns.max(ready_ns), period_ns, Some(stroke));
            self.pending_feedback.pop_front();
        }
        Ok(())
    }

    fn take_initial_commit(&mut self) -> bool {
        std::mem::take(&mut self.initial_applied)
    }

    fn synchronize(&mut self, _synchronized: bool) -> Result<(), String> {
        Ok(())
    }

    fn screen_color(&self) -> (u64, ScreenColor) {
        (1, ScreenColor::Unreported)
    }

    fn feedback_pending(&self) -> bool {
        !self.pending_feedback.is_empty()
    }

    fn watching_display(&self) -> bool {
        false
    }

    fn observe_draw_work(&self, elapsed_ns: u64) {
        self.clock.observe_draw_work(elapsed_ns);
    }

    fn set_clock(&mut self, clock: Arc<FrameClock>) {
        self.clock = clock;
        self.observe_vsync(monotonic_ns());
    }

    fn has_viewport(&self) -> bool {
        false
    }

    fn buffer_quarter_turns(&self) -> u32 {
        self.buffer_quarter_turns.load(Ordering::Acquire)
    }

    fn geometry(&mut self, geometry: Geometry) -> bool {
        self.last_geometry.replace(geometry) != Some(geometry)
    }

    fn initial_commit(&self) {
        self.initial_commit_requested.store(true, Ordering::Release);
    }

    fn launch_frame(&self, completion: Arc<LaunchCompletion>) {
        self.pending_launch.lock().unwrap().push_back(completion);
    }

    fn feedback(&mut self, _id: u64, stroke: Option<StrokeFrame>) {
        self.pending_feedback.extend(stroke);
    }

    fn set_viewport_crop(&mut self, _physical: [u32; 2], _scale: OutputScale) {}
}
