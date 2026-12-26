use layer_canvas_host::display_color::ViewColor;
use layer_canvas_host::frame_clock::FrameClock;
use layer_canvas_host::pacing::FrameFeedback;
use layer_canvas_host::platform::{CanvasPlatform, InkPresentation};
use layer_canvas_host::surface::{CanvasParent, CanvasSurface, Geometry, LaunchCompletion, OutputScale};
use ctk_loop::{Outcome, WorkerLane};
use ctk_web::TransferWorkerLane;
use layer_color::screen::ScreenColor;
use layer_core::raster::chunk;
use layer_render_wgpu::RendererFactory;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

pub fn platform() -> CanvasPlatform {
    CanvasPlatform {
        instance_descriptor: || {
            let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
            descriptor.backends = wgpu::Backends::BROWSER_WEBGPU;
            descriptor
        },
        hdr_color_space: (wgpu::SurfaceColorSpaces::EXTENDED_SRGB, wgpu::SurfaceColorSpace::ExtendedSrgb),
        presentation_refusal: |_| None,
        configure_surface: |config, caps| {
            config.alpha_mode = if caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::Opaque) {
                wgpu::CompositeAlphaMode::Opaque
            } else {
                caps.alpha_modes[0]
            };
            config.present_mode = wgpu::PresentMode::Fifo;
        },
        swap_chain_addresses: |_| Vec::new(),
        monotonic_ns: ctk_web::now_ns,
        thread_cpu_ms: None,
        frames_in_flight: 2,
        release_after_gpu: false,
        ink: InkPresentation::Retained,
    }
}

fn encode_raster_chunk(meta: Vec<u8>, pixels: js_sys::Uint8Array) -> Result<Vec<u8>, String> {
    let byte_len = pixels.byte_length() as usize;
    chunk::encode_packed_with(&meta, byte_len, |offset, dst| {
        let start = u32::try_from(offset).map_err(|_| "Raster worker offset overflow")?;
        let end = u32::try_from(offset + dst.len()).map_err(|_| "Raster worker offset overflow")?;
        pixels.subarray(start, end).copy_to(dst);
        Ok(())
    })
}

pub fn install_raster_workers(factory: &RendererFactory, encode: TransferWorkerLane, decode: WorkerLane) {
    factory.set_renderer_setup(Rc::new(move |renderer| {
        let decode = decode.clone();
        layer_render_wgpu::browser_decode::install(renderer, Rc::new(move |request, buffers| {
            let (decode, packed) = (decode.clone(), layer_render_wgpu::browser_decode::pack(&request, &buffers));
            Box::pin(async move {
                match decode.call(layer_render_wgpu::browser_decode::job, packed?).await {
                    Outcome::Done(bytes) => Ok(bytes),
                    Outcome::Cancelled => Err("Raster preparation was cancelled".into()),
                    Outcome::Failed(error) => Err(error),
                }
            })
        }));
        let encode = encode.clone();
        renderer.set_browser_raster_encoder(Rc::new(move |bytes, descriptors| {
            let reply = chunk::encode_descriptors(&descriptors)
                .map(|meta| encode.call(encode_raster_chunk, meta, bytes));
            Box::pin(async move {
                match reply?.await {
                    Outcome::Done(reply) => chunk::unpack_tiles(&reply, descriptors),
                    Outcome::Cancelled => Err("Raster encoding was cancelled".into()),
                    Outcome::Failed(error) => Err(error),
                }
            })
        }));
    }));
}

pub struct WebCanvasParent {
    canvas: web_sys::HtmlCanvasElement,
}

impl WebCanvasParent {
    pub fn new(canvas: web_sys::HtmlCanvasElement) -> Self {
        Self { canvas }
    }
}

impl CanvasParent for WebCanvasParent {
    fn create_surface(&self, clock: Arc<FrameClock>) -> Result<Box<dyn CanvasSurface>, String> {
        static NEXT_HANDLE: AtomicU32 = AtomicU32::new(1);
        let handle = NEXT_HANDLE.fetch_add(1, Ordering::Relaxed);
        self.canvas.set_attribute("data-raw-handle", &handle.to_string()).map_err(|error| format!("{error:?}"))?;
        Ok(Box::new(WebCanvasSurface {
            handle,
            clock,
            last_geometry: None,
            initial_commit_requested: false.into(),
            initial_applied: false,
            pending_launch: RefCell::default(),
        }))
    }
}

struct WebCanvasSurface {
    handle: u32,
    clock: Arc<FrameClock>,
    last_geometry: Option<Geometry>,
    initial_commit_requested: std::cell::Cell<bool>,
    initial_applied: bool,
    pending_launch: RefCell<Vec<Arc<LaunchCompletion>>>,
}

impl CanvasSurface for WebCanvasSurface {
    fn compositor_gpu(&mut self) -> Result<Option<String>, String> {
        Ok(None)
    }

    fn target(&self) -> wgpu::SurfaceTargetUnsafe {
        wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: Some(wgpu::rwh::RawDisplayHandle::Web(wgpu::rwh::WebDisplayHandle::new())),
            raw_window_handle: wgpu::rwh::RawWindowHandle::Web(wgpu::rwh::WebWindowHandle::new(self.handle)),
        }
    }

    fn describe_hdr(&mut self) -> Result<Option<layer_canvas_host::surface::HdrOutput>, String> {
        let high = web_sys::window().and_then(|window| window.match_media("(dynamic-range: high)").ok().flatten()).is_some_and(|query| query.matches());
        Ok(high.then_some(layer_canvas_host::surface::HdrOutput::SystemMapped(layer_render_wgpu::SdrSurfaceColor::ExtendedSrgb)))
    }

    fn compositor_describes_wide_color(&mut self) -> Result<bool, String> {
        Ok(false)
    }

    fn describe_sdr(&mut self) -> Result<ViewColor, String> {
        Ok(ViewColor::Srgb)
    }

    fn dispatch(&mut self) -> Result<(), String> {
        if self.initial_commit_requested.take() {
            self.initial_applied = true;
        }
        for completion in self.pending_launch.take() {
            completion.parent_committed();
        }
        Ok(())
    }

    fn take_initial_commit(&mut self) -> bool {
        std::mem::take(&mut self.initial_applied)
    }

    fn screen_color(&self) -> (u64, ScreenColor) {
        (1, ScreenColor::Unreported)
    }

    fn feedback_pending(&self) -> bool {
        false
    }

    fn watching_display(&self) -> bool {
        false
    }

    fn set_clock(&mut self, clock: Arc<FrameClock>) {
        self.clock = clock;
    }

    fn has_viewport(&self) -> bool {
        false
    }

    fn geometry(&mut self, geometry: Geometry) -> bool {
        self.last_geometry.replace(geometry) != Some(geometry)
    }

    fn initial_commit(&self) {
        self.initial_commit_requested.set(true);
    }

    fn launch_frame(&self, completion: Arc<LaunchCompletion>) {
        self.pending_launch.borrow_mut().push(completion);
    }

    fn feedback(&mut self, _id: u64, _frame: FrameFeedback) {}

    fn set_viewport_crop(&mut self, _physical: [u32; 2], _scale: OutputScale) {}
}
