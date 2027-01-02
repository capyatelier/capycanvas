use ctk_android::{FrameTimeline, NativeWindow};
use ctk_runtime::linux::{monotonic_ns, thread_cpu_ms};
use layer_canvas_host::display_color::ViewColor;
use layer_canvas_host::frame_clock::FrameClock;
use layer_canvas_host::pacing::FrameFeedback;
use layer_canvas_host::platform::{CanvasPlatform, InkPresentation};
use layer_canvas_host::surface::{CanvasParent, CanvasSurface, DrawableTarget, Geometry, LaunchCompletion, OutputScale};
use layer_color::screen::{Chromaticities, CompositorDescription, ScreenColor, Transfer};
use layer_core::color::RgbSpace;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub fn platform() -> CanvasPlatform {
    CanvasPlatform {
        instance_descriptor: || {
            let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
            descriptor.backends = wgpu::Backends::VULKAN;
            descriptor
        },
        hdr_color_space: (wgpu::SurfaceColorSpaces::EXTENDED_SRGB_LINEAR, wgpu::SurfaceColorSpace::ExtendedSrgbLinear),
        presentation_refusal: |_| None,
        configure_surface: |config, caps| {
            config.alpha_mode = [wgpu::CompositeAlphaMode::Opaque, wgpu::CompositeAlphaMode::Inherit]
                .into_iter()
                .find(|mode| caps.alpha_modes.contains(mode))
                .unwrap_or(caps.alpha_modes[0]);
            config.present_mode = wgpu::PresentMode::Fifo;
        },
        swap_chain_addresses: |_| Vec::new(),
        monotonic_ns,
        thread_cpu_ms: Some(thread_cpu_ms),
        frames_in_flight: 2,
        release_after_gpu: false,
        ink: InkPresentation::FrontBuffer,
    }
}

pub struct AndroidCanvasParent {
    pub window: Arc<NativeWindow>,
    pub frame_timeline: Arc<FrameTimeline>,
}

impl CanvasParent for AndroidCanvasParent {
    fn create_surface(&self, clock: Arc<FrameClock>) -> Result<Box<dyn CanvasSurface>, String> {
        let surface = AndroidCanvasSurface {
            window: Arc::clone(&self.window),
            frame_timeline: Arc::clone(&self.frame_timeline),
            clock,
            last_geometry: None,
            initial_commit_requested: AtomicBool::new(false),
            initial_applied: false,
            pending_launch: Mutex::new(VecDeque::new()),
            last_window_gen: self.window.generation(),
            hdr_request_active: false,
            last_sent_request: 1.0,
            request_revision: 0,
        };
        surface.observe_target();
        Ok(Box::new(surface))
    }
}

struct AndroidCanvasSurface {
    window: Arc<NativeWindow>,
    frame_timeline: Arc<FrameTimeline>,
    clock: Arc<FrameClock>,
    last_geometry: Option<Geometry>,
    initial_commit_requested: AtomicBool,
    initial_applied: bool,
    pending_launch: Mutex<VecDeque<Arc<LaunchCompletion>>>,
    last_window_gen: u64,
    hdr_request_active: bool,
    last_sent_request: f32,
    request_revision: u32,
}

impl AndroidCanvasSurface {
    fn observe_target(&self) {
        if let Some(target) = self.frame_timeline.target() {
            self.clock.observe_target(target.expected_present_ns, target.deadline_ns, target.period_ns);
        }
    }

    fn sync_hdr_headroom(&mut self) {
        let (_, display) = ctk_android::current_display_color();
        let request = ctk_android::desired_hdr_headroom(self.hdr_request_active, display);
        if request != self.last_sent_request {
            self.last_sent_request = request;
            self.request_revision = self.request_revision.wrapping_add(1);
            ctk_android::set_desired_hdr_headroom(request);
        }
    }
}

impl CanvasSurface for AndroidCanvasSurface {
    fn compositor_gpu(&mut self) -> Result<Option<String>, String> {
        Ok(None)
    }

    fn target(&self) -> wgpu::SurfaceTargetUnsafe {
        self.window.target()
    }

    fn drawable_target(&self) -> Option<DrawableTarget> {
        self.window.drawable_target()
    }

    fn set_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.window.set_wake(Arc::clone(&wake));
        ctk_android::set_display_wake(wake);
    }

    fn take_surface_replaced(&mut self) -> bool {
        let current = self.window.generation();
        if current != self.last_window_gen {
            self.last_window_gen = current;
            true
        } else {
            false
        }
    }

    fn set_hdr_headroom_active(&mut self, active: bool) {
        self.hdr_request_active = active;
        self.sync_hdr_headroom();
    }

    fn check_identity_transform(
        &self,
        surface: &wgpu::Surface<'_>,
        adapter: &wgpu::Adapter,
    ) -> Result<(), String> {
        if layer_render_wgpu::surface_supports_identity_transform(surface, adapter)? {
            Ok(())
        } else {
            Err("Canvas surface does not support identity pre-transform".into())
        }
    }

    fn present_if_permitted(
        &mut self,
        expected: DrawableTarget,
        handoff: &mut dyn FnMut(&mut dyn CanvasSurface) -> Result<(), String>,
    ) -> Option<Result<bool, String>> {
        let mut result = Ok(());
        let ok = Arc::clone(&self.window).present_if_permitted(expected, &mut || {
            result = handoff(self);
        });
        Some(result.map(|()| ok))
    }

    fn use_window_if_permitted(
        &mut self,
        expected: DrawableTarget,
        work: &mut dyn FnMut(&mut dyn CanvasSurface) -> Result<(), String>,
    ) -> Option<Result<bool, String>> {
        let mut result = Ok(());
        let ok = Arc::clone(&self.window).use_window_if_permitted(expected, &mut || {
            result = work(self);
        });
        Some(result.map(|()| ok))
    }

    fn describe_hdr(&mut self) -> Result<Option<layer_canvas_host::surface::HdrOutput>, String> {
        Ok(ctk_android::current_display_color().1.hosted_hdr.then_some(
            layer_canvas_host::surface::HdrOutput::ScreenHeadroom(
                layer_render_wgpu::SdrSurfaceColor::ExtendedLinearSrgb,
            ),
        ))
    }

    fn compositor_describes_wide_color(&mut self) -> Result<bool, String> {
        Ok(false)
    }

    fn describe_sdr(&mut self) -> Result<ViewColor, String> {
        Ok(ViewColor::Srgb)
    }

    fn dispatch(&mut self) -> Result<(), String> {
        self.observe_target();
        self.sync_hdr_headroom();
        if self.initial_commit_requested.swap(false, Ordering::AcqRel) {
            self.initial_applied = true;
        }
        for completion in self.pending_launch.lock().unwrap().drain(..) {
            completion.parent_committed();
        }
        Ok(())
    }

    fn take_initial_commit(&mut self) -> bool {
        std::mem::take(&mut self.initial_applied)
    }

    fn screen_color(&self) -> (u64, ScreenColor) {
        let (display_rev, display) = ctk_android::current_display_color();
        let revision = (u64::from(self.request_revision) << 32) | (display_rev & 0xFFFF_FFFF);
        let gamut = Chromaticities::of(if display.wide_gamut { RgbSpace::DisplayP3 } else { RgbSpace::Srgb });
        let screen = if display.hosted_hdr {
            let request = ctk_android::desired_hdr_headroom(self.hdr_request_active, display);
            let headroom = ctk_android::effective_headroom(request, display);
            ScreenColor::Described(CompositorDescription {
                primaries: Chromaticities::of(RgbSpace::Srgb),
                target: gamut,
                transfer: Transfer::Linear,
                reference_white: layer_core::color::hdr::REFERENCE_WHITE_NITS,
                target_peak: Some(layer_core::color::hdr::REFERENCE_WHITE_NITS * headroom),
            })
        } else {
            ScreenColor::Unreported
        };
        (revision + 1, screen)
    }

    fn feedback_pending(&self) -> bool {
        false
    }

    fn watching_display(&self) -> bool {
        false
    }

    fn set_clock(&mut self, clock: Arc<FrameClock>) {
        self.clock = clock;
        self.observe_target();
    }

    fn has_viewport(&self) -> bool {
        false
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

    fn feedback(&mut self, _id: u64, _frame: FrameFeedback) {}

    fn set_viewport_crop(&mut self, _physical: [u32; 2], _scale: OutputScale) {}
}
