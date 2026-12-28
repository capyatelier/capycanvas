use ctk_apple::{AppleEmbeddedSurface, DisplayColor, DisplayTiming, PresentationFeedback};
use layer_canvas_host::display_color::ViewColor;
use layer_canvas_host::frame_clock::FrameClock;
use layer_canvas_host::pacing::FrameFeedback;
use layer_canvas_host::platform::{CanvasPlatform, InkPresentation};
use layer_canvas_host::surface::{CanvasParent, CanvasSurface, DrawableTarget, Geometry, LaunchCompletion, OutputScale};
use layer_color::screen::{Chromaticities, CompositorDescription, ScreenColor, Transfer};
use layer_core::color::RgbSpace;
use layer_core::color::hdr::REFERENCE_WHITE_NITS;
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub fn platform() -> CanvasPlatform {
    CanvasPlatform {
        instance_descriptor: || {
            let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
            descriptor.backends = wgpu::Backends::METAL;
            descriptor
        },
        hdr_color_space: (wgpu::SurfaceColorSpaces::EXTENDED_SRGB_LINEAR, wgpu::SurfaceColorSpace::ExtendedSrgbLinear),
        presentation_refusal: |caps| (!caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::Opaque))
            .then(|| "The Metal canvas layer requires opaque presentation".into()),
        configure_surface: |config, _| {
            config.alpha_mode = wgpu::CompositeAlphaMode::Opaque;
            config.present_mode = wgpu::PresentMode::Fifo;
        },
        swap_chain_addresses: |_| Vec::new(),
        monotonic_ns: ctk_apple::uptime_ns,
        thread_cpu_ms: Some(ctk_apple::thread_cpu_ms),
        frames_in_flight: 2,
        release_after_gpu: false,
        ink: if cfg!(target_os = "ios") { InkPresentation::RetainedOnArrival } else { InkPresentation::Retained },
    }
}

pub struct MetalCanvasParent {
    layer: usize,
    drawable_target: Arc<Mutex<DrawableTarget>>,
    presented: Arc<PresentationFeedback>,
    timing: Arc<DisplayTiming>,
    display: Arc<DisplayColor>,
}

impl MetalCanvasParent {
    pub fn from_embedded(embedded: &AppleEmbeddedSurface) -> Result<Self, String> {
        if embedded.canvas_layer.is_null() {
            return Err("The canvas CAMetalLayer is unavailable".into());
        }
        Ok(Self {
            layer: embedded.canvas_layer as usize,
            drawable_target: Arc::clone(&embedded.canvas_target),
            presented: Arc::clone(&embedded.canvas_presented),
            timing: Arc::clone(&embedded.display_timing),
            display: Arc::clone(&embedded.display_color),
        })
    }
}

#[derive(Default)]
struct PendingPresentations {
    next_tag: u64,
    frames: HashMap<u64, FrameFeedback>,
}

impl CanvasParent for MetalCanvasParent {
    fn create_surface(&self, clock: Arc<FrameClock>) -> Result<Box<dyn CanvasSurface>, String> {
        let clock = Arc::new(Mutex::new(clock));
        let pending = Arc::new(Mutex::new(PendingPresentations::default()));
        let sink_clock = Arc::clone(&clock);
        let sink_pending = Arc::clone(&pending);
        let timing = Arc::clone(&self.timing);
        self.presented.set_sink(Arc::new(move |tag, presented_ns, observed_ns| {
            let Some(frame) = sink_pending.lock().unwrap().frames.remove(&tag) else { return };
            let clock = sink_clock.lock().unwrap().clone();
            clock.reported(presented_ns, observed_ns, timing.period_ns(), &frame);
        }));
        let tick_clock = Arc::clone(&clock);
        self.timing.set_listener(Arc::new(move |target| {
            tick_clock.lock().unwrap().tick(target.expected_present_ns, target.deadline_ns, target.period_ns);
        }));
        Ok(Box::new(MetalCanvasSurface {
            layer: self.layer,
            drawable_target: Arc::clone(&self.drawable_target),
            presented: Arc::clone(&self.presented),
            display: Arc::clone(&self.display),
            clock,
            pending,
            geometry: None,
            initial_commit_requested: AtomicBool::new(false),
            initial_applied: false,
            pending_launch: Mutex::new(VecDeque::new()),
        }))
    }
}

struct MetalCanvasSurface {
    layer: usize,
    drawable_target: Arc<Mutex<DrawableTarget>>,
    presented: Arc<PresentationFeedback>,
    display: Arc<DisplayColor>,
    clock: Arc<Mutex<Arc<FrameClock>>>,
    pending: Arc<Mutex<PendingPresentations>>,
    geometry: Option<Geometry>,
    initial_commit_requested: AtomicBool,
    initial_applied: bool,
    pending_launch: Mutex<VecDeque<Arc<LaunchCompletion>>>,
}

impl CanvasSurface for MetalCanvasSurface {
    fn compositor_gpu(&mut self) -> Result<Option<String>, String> {
        Ok(None)
    }

    fn drawable_target(&self) -> Option<DrawableTarget> {
        Some(*self.drawable_target.lock().unwrap())
    }

    fn target(&self) -> wgpu::SurfaceTargetUnsafe {
        wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(self.layer as *mut c_void)
    }

    fn describe_hdr(&mut self) -> Result<Option<layer_canvas_host::surface::HdrOutput>, String> {
        Ok(self.display.current().1.extended_range().then_some(layer_canvas_host::surface::HdrOutput::ScreenHeadroom(layer_render_wgpu::SdrSurfaceColor::ExtendedLinearSrgb)))
    }

    fn compositor_describes_wide_color(&mut self) -> Result<bool, String> {
        Ok(self.display.current().1.wide)
    }

    fn describe_sdr(&mut self) -> Result<ViewColor, String> {
        Ok(if self.display.current().1.wide { ViewColor::DisplayP3 } else { ViewColor::Srgb })
    }

    fn dispatch(&mut self) -> Result<(), String> {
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
        let (revision, sample) = self.display.current();
        let gamut = Chromaticities::of(if sample.wide { RgbSpace::DisplayP3 } else { RgbSpace::Srgb });
        (revision, ScreenColor::Described(CompositorDescription {
            primaries: gamut,
            target: gamut,
            transfer: if sample.extended_range() { Transfer::Linear } else { Transfer::Srgb },
            reference_white: REFERENCE_WHITE_NITS,
            target_peak: Some(REFERENCE_WHITE_NITS * sample.peak_headroom()),
        }))
    }

    fn feedback_pending(&self) -> bool {
        !self.pending.lock().unwrap().frames.is_empty()
    }

    fn watching_display(&self) -> bool {
        false
    }

    fn set_clock(&mut self, clock: Arc<FrameClock>) {
        *self.clock.lock().unwrap() = clock;
    }

    fn has_viewport(&self) -> bool {
        false
    }

    fn geometry(&mut self, geometry: Geometry) -> bool {
        self.geometry.replace(geometry) != Some(geometry)
    }

    fn initial_commit(&self) {
        self.initial_commit_requested.store(true, Ordering::Release);
    }

    fn launch_frame(&self, completion: Arc<LaunchCompletion>) {
        self.pending_launch.lock().unwrap().push_back(completion);
    }

    fn feedback(&mut self, _id: u64, frame: FrameFeedback) {
        let tag = {
            let mut pending = self.pending.lock().unwrap();
            pending.next_tag += 1;
            let tag = pending.next_tag;
            pending.frames.insert(tag, frame);
            tag
        };
        if !self.presented.tag_latest(tag) {
            let untagged = self.pending.lock().unwrap().frames.remove(&tag);
            if let Some(frame) = untagged {
                self.clock.lock().unwrap().discarded(&frame);
            }
        }
    }

    fn set_viewport_crop(&mut self, _physical: [u32; 2], _scale: OutputScale) {}
}
