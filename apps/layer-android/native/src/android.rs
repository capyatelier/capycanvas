//! JNI and Vulkan window ownership. Session methods run on the Android render
//! Looper. Stateless number/color presentation helpers never access an App or GPU.
use crate::app::App;
use jni::{
    JNIEnv,
    objects::{JClass, JDoubleArray, JFloatArray, JIntArray, JObject, JObjectArray, JString},
    sys::{jboolean, jfloat, jint, jintArray, jlong, jstring},
};
use layer_host::scene::SceneDisplay;
use layer_render::FrameDemand;
use layer_render_wgpu::{TargetRetention, ViewportPresenter, WgpuRasterizer, SdrSurfaceColor};
use raw_window_handle::{
    AndroidDisplayHandle, AndroidNdkWindowHandle, RawDisplayHandle, RawWindowHandle,
};
use std::ptr::NonNull;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_launchMarkSize(mut env: JNIEnv, _: JClass, width: jfloat, height: jfloat) -> jfloat {
    crate::jni_entry!(env, { layer_ui::launch_mark_size([width, height]) })
}

fn owner_callback(vm:Arc<jni::JavaVM>,reference:Arc<jni::objects::GlobalRef>,method:&'static str)->Arc<dyn Fn()+Send+Sync> {
    Arc::new(move || {
        let Ok(mut env)=vm.attach_current_thread() else {return;};
        let result=env.with_local_frame(4,|env| {
            let owner=env.call_method(reference.as_obj(),"get","()Ljava/lang/Object;",&[])?.l()?;
            if !owner.is_null() {env.call_method(owner,method,"()V",&[])?;}
            Ok::<(),jni::errors::Error>(())
        });
        if result.is_err() {let _=env.exception_clear();}
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_setWake(mut env:JNIEnv,_:JClass,handle:jlong,owner:JObject) {
    crate::jni_entry!(env,handle,capy_app, {
        if owner.is_null() {
            capy_app.host.close_wake();
            capy_app.workspace_wake=None;
            if let Some(controller)=&mut capy_app.workspaces {controller.stop();}
            return Ok(());
        }
        let result=(|| {
            let vm=Arc::new(env.get_java_vm().map_err(error)?);
            let reference=env.new_object("java/lang/ref/WeakReference","(Ljava/lang/Object;)V",&[jni::objects::JValue::Object(&owner)]).map_err(error)?;
            let reference=Arc::new(env.new_global_ref(reference).map_err(error)?);
            capy_app.host.set_wake(owner_callback(vm.clone(),reference.clone(),"onNativeWake"));
            capy_app.workspace_wake=Some(owner_callback(vm,reference,"onWorkspaceWake"));
            Ok(())
        })();
        fail(&mut env,result)
    })
}

const SCREEN_CHECK_DELAY: std::time::Duration = std::time::Duration::from_millis(250);

mod surface_capture;

// Allow CPU, GPU and display consumption to overlap during full-view motion.
// Depths 1–2 stalled near 96 FPS on Wacom; 3 sustained approximately 119 FPS.
const NAVIGATION_FRAME_LATENCY: u32 = 3;
const MEDIATEK_NULL_THROTTLE_FENCE_DEQUEUED_BUFFERS: u32 = 3;

struct Window(NonNull<ndk_sys::ANativeWindow>);
impl Drop for Window {
    fn drop(&mut self) {
        unsafe { ndk_sys::ANativeWindow_release(self.0.as_ptr()) };
    }
}
pub(crate) struct Surface {
    pending_target: Option<(wgpu::SurfaceTexture, Option<u64>)>,
    launch_frame: crate::launch::LaunchFrame,
    // Drop the swapchain before releasing its native-window reference.
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    sdr_format: wgpu::TextureFormat,
    presenter: ViewportPresenter,
    color: SdrSurfaceColor,
    hdr_capable: bool,
    p3_capable: bool,
    presented_hdr: Option<bool>,
    presented_tone_publications: Option<u64>,
    submitted_frames: u64,
    trace_timings: bool,
    // One surface-owned completion source for startup and update admission.
    completed_frames: Arc<AtomicU64>,
    completion_waiter: Arc<AtomicBool>,
    completion_observer: Option<Arc<Mutex<Vec<[u64; 6]>>>>,
    logical_extent: [u32; 2],
    quarter_turns: u32,
    last_view: Option<layer_render::ViewState>,
    last_paint_start: u64,
    presentation_switches: u64,
    last_presentation_switch_ns: u64,
    navigation_latency: u32,
    ink_present_mode: wgpu::PresentMode,
    copy_destination: bool,
    ink: bool,
    _instance: wgpu::Instance,
    _window: Window,
}
impl Surface {
    fn waits_for_completion(&self, frames: u64) -> bool {
        let busy = || self.submitted_frames.saturating_sub(self.completed_frames.load(Ordering::Acquire)) >= frames;
        if !busy() { return false; }
        self.completion_waiter.store(true, Ordering::Release);
        busy()
    }
    fn sync_launch(&mut self, current: Option<u64>) {
        self.launch_frame.cancel(current);
        if let Some((_,ticket)) = &mut self.pending_target && *ticket != current { *ticket = None; }
    }
    fn track_launch(&mut self, gpu: &WgpuRasterizer, frame: Option<u64>, wake: Arc<dyn Fn()+Send+Sync>) {
        let Some(complete) = self.launch_frame.submit(frame) else { return; };
        gpu.on_gpu_done(move || { complete.store(true, Ordering::Release); wake(); });
    }
    fn configure(&mut self, gpu: &WgpuRasterizer, extent: [u32; 2]) -> Result<(), String> {
        self.quarter_turns = match (unsafe { self.surface.as_hal::<wgpu::hal::api::Vulkan>() },
            unsafe { gpu.adapter().as_hal::<wgpu::hal::api::Vulkan>() }) {
            (Some(surface), Some(adapter)) => surface.pre_rotate(&adapter).map_err(error)?,
            _ => 0,
        };
        self.logical_extent = extent;
        let [width, height] = if self.quarter_turns.is_multiple_of(2) { extent } else { [extent[1], extent[0]] };
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(gpu.device(), &self.config);
        self.presenter.set_target_retention(TargetRetention::for_surface(&self.config));
        Ok(())
    }
    fn present_with(&mut self, ink: bool) {
        self.ink = ink;
        self.config.present_mode = if ink { self.ink_present_mode } else { wgpu::PresentMode::Fifo };
        self.config.usage.set(wgpu::TextureUsages::COPY_DST, self.copy_destination && self.config.present_mode == wgpu::PresentMode::Fifo);
        self.config.desired_maximum_frame_latency = if ink { 1 } else { self.navigation_latency };
    }
}

fn mediatek_android_14() -> bool {
    if unsafe { ndk_sys::android_get_device_api_level() } != 34 { return false; }
    let mut manufacturer = [0; libc::PROP_VALUE_MAX as usize];
    unsafe { libc::__system_property_get(c"ro.soc.manufacturer".as_ptr(), manufacturer.as_mut_ptr()) };
    unsafe { std::ffi::CStr::from_ptr(manufacturer.as_ptr()) }.to_bytes().eq_ignore_ascii_case(b"mediatek")
}

fn navigation_frame_latency(surface: &wgpu::Surface, adapter: &wgpu::Adapter) -> u32 {
    use wgpu::hal::Adapter as _;
    if !mediatek_android_14() { return NAVIGATION_FRAME_LATENCY; }
    let latencies = match (unsafe { surface.as_hal::<wgpu::hal::api::Vulkan>() },
        unsafe { adapter.as_hal::<wgpu::hal::api::Vulkan>() }) {
        (Some(surface), Some(adapter)) => unsafe { adapter.surface_capabilities(&surface) }.map(|caps| caps.maximum_frame_latency),
        _ => None,
    };
    let Some(latencies) = latencies else { return NAVIGATION_FRAME_LATENCY };
    let latency = NAVIGATION_FRAME_LATENCY.clamp(*latencies.start(), *latencies.end());
    let min_undequeued_buffers = latencies.start().saturating_sub(1);
    let max_dequeued_buffers = (latency + 1).saturating_sub(min_undequeued_buffers);
    if max_dequeued_buffers == MEDIATEK_NULL_THROTTLE_FENCE_DEQUEUED_BUFFERS { latency + 1 } else { latency }
}

pub(crate) fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn monotonic_ns() -> u64 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // CLOCK_MONOTONIC is also Android System.nanoTime's time base.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time); }
    time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64
}

/// Opt-in bounded completion observations. This does not enable GPU queries,
/// wait for the queue, or change the canvas update schedule.
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_completionTimings(
    mut env: JNIEnv, _: JClass, handle: jlong, enabled: jboolean,
) -> jstring {
    crate::jni_entry!(env, handle, capy_app, {
    let a = &mut *capy_app;
    let mut rows = Vec::new();
    if let Some(surface) = &mut a.surface {
        if let Some(observer) = surface.completion_observer.take() {
            rows = observer.lock().unwrap().clone();
        }
        if enabled != 0 {
            surface.completion_observer = Some(Arc::new(Mutex::new(Vec::with_capacity(32768))));
        }
    }
    string(&mut env, Ok(serde_json::to_string(&rows).unwrap()))
    })
}

/// Query the actual Vulkan surface, rather than inferring output support from
/// document depth or from Android's video HDR capabilities alone.
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_displayStatus(
    mut env: JNIEnv, _: JClass, handle: jlong,
) -> jstring {
    crate::jni_entry!(env, handle, capy_app, {
    let a = &mut *capy_app;
    let value = match (&a.surface, &a.host.session.engine().backend().0) {
        (Some(surface), Some(gpu)) => {
            let caps = surface.surface.get_capabilities(gpu.adapter());
            serde_json::json!({
                "format": format!("{:?}", surface.config.format),
                "color_space": format!("{:?}", surface.config.color_space),
                "present_mode": format!("{:?}", surface.config.present_mode),
                "ink_present_mode": format!("{:?}", surface.ink_present_mode),
                "retained_target": surface.presenter.retains_target(),
                "pending_composition": !gpu.settled(),
                "pending_edits": a.host.session.engine().has_pending_document_edits(),
                "pending_presentation": surface.pending_target.is_some(),
                "canvas_revision": gpu.canvas_preview_revision(),
                "presented_canvas_revision": surface.presenter.canvas_revision(),
                "overview_count": a.navigators.count(),
                "glass_regions": a.glass.len(),
                "backdrop_frames": surface.presenter.backdrop_frames(),
                "extent": [surface.config.width, surface.config.height],
                "desired_maximum_frame_latency": surface.config.desired_maximum_frame_latency,
                "display_memory_limits": gpu.display_memory_limits(),
                "presentation_switches": surface.presentation_switches,
                "last_presentation_switch_ns": surface.last_presentation_switch_ns,
                "surface_quarter_turns": surface.quarter_turns,
                // Submission progress is not proof that Android displayed a buffer.
                "submitted_frames": surface.submitted_frames,
                "completed_frames": surface.completed_frames.load(Ordering::Acquire),
                "hdr_capable": a.hdr_capable(),
                "display_wide": a.display_wide,
                "hdr_output": a.hdr_output(),
                "presented_hdr": surface.presented_hdr,
                "presented_tone_publications": surface.presented_tone_publications,
                "formats": caps.format_capabilities.iter().map(|f| serde_json::json!({
                    "format": format!("{:?}", f.format),
                    "color_spaces": format!("{:?}", f.color_spaces),
                })).collect::<Vec<_>>(),
            })
        }
        _ => serde_json::json!({"error": "Canvas surface is unavailable", "gpu_failure": a.gpu_watch.failure()}),
    };
    string(&mut env, Ok(value.to_string()))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_renderingPending(
    mut env: JNIEnv, _: JClass, handle: jlong,
) -> jboolean {
    crate::jni_entry!(env, handle, capy_app, {
    let a = &mut *capy_app;
    let engine = a.host.session.engine();
    (engine.has_pending_document_edits()
        || engine.backend().0.as_ref().is_some_and(|gpu| !gpu.settled())
        || a.surface.as_ref().is_some_and(|surface|
            surface.pending_target.is_some() || surface.completed_frames.load(Ordering::Acquire) < surface.submitted_frames)) as jboolean
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_rendererMemory(
    mut env: JNIEnv, _: JClass, handle: jlong,
) -> jstring {
    crate::jni_entry!(env, handle, capy_app, {
    let a = &mut *capy_app;
    let report = a.host.session.engine().backend().0.as_ref()
        .and_then(|gpu| gpu.device().generate_allocator_report().map(|report| (report, gpu.metrics(), gpu.display_bytes())))
        .map(|(report, metrics, display_bytes)| {
            let mut labels = std::collections::BTreeMap::<String, (u64, u64)>::new();
            for allocation in report.allocations {
                let entry = labels.entry(allocation.name).or_default();
                entry.0 += 1;
                entry.1 += allocation.size;
            }
            serde_json::json!({
                "allocated_bytes": report.total_allocated_bytes,
                "reserved_bytes": report.total_reserved_bytes,
                "allocations": labels,
                "source_tile_hits": metrics.source_tile_hits,
                "source_tile_misses": metrics.source_tile_misses,
                "source_tile_evictions": metrics.source_tile_evictions,
                "moving_image_evictions": metrics.moving_image_evictions,
                "source_upload_peak_bytes": metrics.source_upload_peak_bytes,
                "source_upload_submissions": metrics.source_upload_submissions,
                "display_bytes": display_bytes,
            })
        });
    string(&mut env, Ok(serde_json::to_string(&report).unwrap()))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_displayInfo(
    mut env: JNIEnv, _: JClass, handle: jlong, available: jboolean,
) {
    crate::jni_entry!(env, handle, capy_app, {
    let a = &mut *capy_app;
    let available = available != 0;
    if a.display_hdr_available != available {
        a.display_hdr_available = available;
        // Display policy is transient, but an idle canvas must present it too.
        a.host.dirty = true;
        a.sync_hdr_display();
    }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_displayRefresh(mut env: JNIEnv, _: JClass, handle: jlong, hertz: jfloat) {
    crate::jni_entry!(env, handle, capy_app, {
    let a = &mut *capy_app;
    a.host.display_period = (hertz.is_finite() && hertz > 0.).then(|| (1e9 / f64::from(hertz)).round() as u64);
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_screenInfo(
    mut env: JNIEnv, _: JClass, handle: jlong, name: JString, wide: jboolean, panel_wide: jboolean, hdr: jboolean, peak: jfloat,
) {
    crate::jni_entry!(env, handle, capy_app, {
    use layer_color::screen::{Chromaticities, ScreenReport};
    use layer_core::color::RgbSpace;
    let a = &mut *capy_app;
    let name = read(&mut env, &name).ok().filter(|n| !n.is_empty());
    let wide = wide != 0;
    let gamut = Chromaticities::of(if wide { RgbSpace::DisplayP3 } else { RgbSpace::Srgb });
    let hdr = hdr != 0;
    let wide_color_off = !wide && panel_wide != 0 && saturated_color_mode();
    let report = ScreenReport { wide_color_off, ..ScreenReport::managed(name, gamut, hdr, Some(peak), Some(hdr)) };
    let wide_changed = std::mem::replace(&mut a.display_wide, wide) != wide;
    if a.host.session.set_screen_report(report) | wide_changed {
        a.host.dirty = true;
    }
    })
}

fn saturated_color_mode() -> bool {
    let mut value = [0 as std::ffi::c_char; libc::PROP_VALUE_MAX as usize];
    let length = unsafe { libc::__system_property_get(c"persist.sys.sf.native_mode".as_ptr(), value.as_mut_ptr()) };
    length == 1 && value[0] == b'1' as std::ffi::c_char
}

#[derive(serde::Deserialize)]
struct Glass {
    boxes: Vec<[f32; 9]>,
    connections: Vec<GlassConnection>,
    #[serde(default)]
    bubble_boxes: Vec<[f32; 10]>,
    #[serde(default)]
    bubble_arcs: Vec<[f32; 7]>,
    #[serde(default)]
    bubble_colors: Vec<[f32; 7]>,
}

#[derive(serde::Deserialize)]
struct GlassConnection {
    connection: layer_ui::DrawerConnection,
    scale: f32,
    #[serde(default = "glass_strength")]
    strength: f32,
}
fn glass_strength()->f32 {1.0}

impl App {
    pub(crate) fn screen_tick(&mut self) -> bool {
        let clipped = {
            let (Some(surface), Some(gpu)) = (self.surface.as_mut(), self.host.session.engine().backend().0.as_deref()) else {
                return false;
            };
            match surface.presenter.screen_check_result() {
                Some(result) => result.ok(),
                None => {
                    if self.host.frame_demand() == layer_render::FrameDemand::Wait
                        && surface.submitted_frames == surface.completed_frames.load(Ordering::Acquire)
                        && self.screen_presented.elapsed() >= SCREEN_CHECK_DELAY
                    {
                        surface.presenter.check_screen(gpu);
                    }
                    return false;
                }
            }
        };
        self.host.session.set_screen_clipped(clipped)
    }
    fn sync_hdr_display(&mut self) {
        self.host.session.set_hdr_display_available(self.hdr_capable());
    }
    pub(crate) fn tick_tone(&mut self) -> bool {
        match self.tone.tick(&self.host) {
            Ok(changed) => {
                self.host.dirty |= changed;
                changed
            }
            Err(e) => {
                let changed = self.tone.error.as_ref() != Some(&e);
                self.tone.error = Some(e);
                changed
            }
        }
    }
    pub(crate) fn hdr_capable(&self) -> bool {
        self.display_hdr_available && self.surface.as_ref().is_some_and(|s|s.hdr_capable)
    }
    pub(crate) fn sdr_color(&self) -> SdrSurfaceColor {
        if self.display_wide && self.surface.as_ref().is_some_and(|s| s.p3_capable) {
            SdrSurfaceColor::DisplayP3
        } else {
            SdrSurfaceColor::Srgb
        }
    }
    pub(crate) fn hdr_output(&self) -> bool {
        self.hdr_capable() && self.host.session.engine().document().composition().color.depth.is_float()
            && self.host.session.hdr_presentation_allowed()
    }
    pub(crate) fn presentation_timings(&mut self, enabled: bool) -> serde_json::Value {
        let samples = match (&mut self.surface, &self.host.session.engine().backend().0) {
            (Some(surface), Some(renderer)) => surface.presenter.gpu_timings(renderer, enabled),
            _ => Vec::new(),
        };
        serde_json::json!(samples.into_iter().map(|s| [s.frame, s.elapsed_ns, s.status]).collect::<Vec<_>>())
    }
    pub(crate) fn project_adopted(&mut self) {
        self.cursor = Default::default();
        // The file worker has already rendered this candidate and waited for
        // its canvas/current-brush shaders. Do not discard the first contact
        // merely because the adopted window has not ticked another frame yet.
        self.host.startup = layer_render_wgpu::StartupProgress {
            canvas_ready: true,
            brush_ready: true,
            complete: false,
        };
        if let Some(surface) = &mut self.surface {
            let gpu = self.host.session.renderer_mut().0.as_ref().unwrap();
            let held = surface.presenter.capture_held(gpu.device(), gpu.queue());
            let mut presenter = ViewportPresenter::for_surface(
                gpu,
                surface.config.format,
                surface.color,
            ).expect("The negotiated surface encoding remains valid");
            presenter.adopt_held(held);
            surface.presenter = presenter;
            surface.presenter.set_target_retention(TargetRetention::for_surface(&surface.config));
            surface.last_view = None;
            surface.last_paint_start = self.host.paint_start_sequence();
        }
        self.blank_presented = true;
        self.sync_hdr_display();
    }

    fn attach(
        &mut self,
        env: &JNIEnv,
        surface: JObject,
    ) -> Result<(), String> {
        self.surface = None;
        self.host.reset_canvas_frame_rate();
        let window = NonNull::new(unsafe {
            ndk_sys::ANativeWindow_fromSurface(
                env.get_native_interface().cast(),
                surface.as_raw().cast(),
            )
        })
        .ok_or("Android did not provide a canvas surface")?;
        let window = Window(window);
        // Replacement surfaces must use the original Vulkan instance/device.
        let instance = self
            .instance
            .get_or_insert_with(|| {
                let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
                descriptor.backends = wgpu::Backends::VULKAN;
                layer_host::gpu::native_instance(descriptor)
            })
            .clone();
        let surface = unsafe {
            instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: Some(RawDisplayHandle::Android(AndroidDisplayHandle::new())),
                raw_window_handle: RawWindowHandle::AndroidNdk(AndroidNdkWindowHandle::new(
                    window.0.cast(),
                )),
            })
        }
        .map_err(error)?;
        let [width, height] = self.host.session.state().camera.viewport;
        let renderer = if self.host.session.engine().backend().0.is_none() {
            // Readiness belongs to this GPU initialization, including hosts
            // whose shared state otherwise defaults to eager rendering.
            self.host.startup = Default::default();
            let gpu = pollster::block_on(layer_host::gpu::process_gpu(
                &instance, &surface, self.host.session.localization(), wgpu::PowerPreference::None, &|_| None,
            ))?;
            // Callbacks record failures without panicking through JNI or owning
            // the device. The render owner suspends input and exposes recovery.
            self.gpu_generation = self
                .gpu_generation
                .checked_add(1)
                .ok_or("GPU generation exhausted")?;
            self.gpu_watch = gpu.watch;
            self.host.watch_device(&self.gpu_watch);
            let renderer = layer_host::GpuContext::from_factory(gpu.factory).rasterizer(
                self.host.session.engine().document().composition().color,
                &self.host.renderer_options(),
                false,
            )?;
            Some(renderer)
        } else { None };
        let gpu = renderer.as_ref().or(self.host.session.engine().backend().0.as_ref()).unwrap();
        let mut config = surface
            .get_default_config(gpu.adapter(), width, height)
            .ok_or("The Vulkan device cannot present to this surface")?;
        let caps = surface.get_capabilities(gpu.adapter());
        let ink_present_mode = if caps.present_modes.contains(&wgpu::PresentMode::SharedDemandRefresh) { wgpu::PresentMode::SharedDemandRefresh } else { wgpu::PresentMode::Fifo };
        // Instrumentation can inspect the actual retained HDR/SDR surface;
        // Android PixelCopy cannot read an acquired shared buffer.
        if self.profiling { config.usage |= wgpu::TextureUsages::COPY_SRC; }
        if let Some(format) = caps
            .formats
            .iter()
            .copied()
            .find(wgpu::TextureFormat::is_srgb)
        {
            config.format = format;
        }
        // Keep SDR on the native 8-bit target. Float16 adds conversion and
        // bandwidth costs even when the document has no HDR output.
        let sdr_format = config.format;
        let hdr_capable=crate::display::hdr_surface(&caps);
        let p3_capable=crate::display::p3_surface(&caps, sdr_format);
        // Start with sRGB; the first document frame selects P3 or PQ for the screen and artwork.
        let color=SdrSurfaceColor::Srgb;
        config.color_space=color.surface_color_space();
        let navigation_latency = navigation_frame_latency(&surface, gpu.adapter());
        let display = SceneDisplay {scale: width as f32 / self.host.logical[0], headroom: 1.,
            blank_presented: self.blank_presented, compositor_hdr: false};
        let prepare = |host: &mut layer_host::NativeHost| -> Result<ViewportPresenter, String> {
            let gpu = host.session.engine().backend().0.as_ref().unwrap();
            let mut presenter = ViewportPresenter::for_surface(gpu, config.format, color).map_err(error)?;
            host.compose_scene(&mut presenter, &mut self.cursor, &self.navigators, &self.glass, None, display)?;
            Ok(presenter)
        };
        let presenter = if let Some(renderer) = renderer {
            self.host.replace_renderer_with(layer_host::Renderer(Some(renderer)), prepare)?.1
        } else { prepare(&mut self.host)? };
        let gpu = self.host.session.engine().backend().0.as_ref().unwrap();
        let mut surface = Surface {
            pending_target: None,
            launch_frame: crate::launch::LaunchFrame::default(),
            surface,
            config,
            sdr_format,
            presenter,
            color,
            hdr_capable,
            p3_capable,
            presented_hdr: None,
            presented_tone_publications: None,
            submitted_frames: 0,
            trace_timings: false,
            completed_frames: Arc::new(AtomicU64::new(0)),
            completion_waiter: Arc::default(),
            completion_observer: None,
            logical_extent: [width, height],
            quarter_turns: 0,
            last_view: None,
            last_paint_start: 0,
            presentation_switches: 0,
            last_presentation_switch_ns: 0,
            navigation_latency,
            ink_present_mode,
            copy_destination: caps.usages.contains(wgpu::TextureUsages::COPY_DST),
            ink: true,
            _instance: instance,
            _window: window,
        };
        surface.present_with(true);
        surface.configure(gpu, [width, height])?;
        self.surface = Some(surface);
        self.sync_hdr_display();
        self.host.error = None;
        self.host.dirty = true;
        Ok(())
    }
    fn retire_gpu(&mut self) -> Result<(), String> {
        self.tone.clear();
        self.surface = None;
        self.host.reset_canvas_frame_rate();
        let retired = self.host.release_gpu().0;
        self.instance = None;
        self.window.gpu = None;
        self.blank_presented = false;
        self.cursor = Default::default();
        self.host.document_adopted();
        if retired.is_some() {
            // Capture-worker teardown can wait; never join it on the input owner.
            std::thread::Builder::new()
                .name("capy-retired-gpu".into())
                .spawn(move || drop(retired))
                .map_err(error)?;
        }
        Ok(())
    }
    fn observe_gpu_failure(&mut self) {
        if let Err(error) = self.check_gpu() {
            if !self.host.session.rendering_suspended() {
                let _ = self.host.suspend_renderer();
            }
            if self.host.session.engine().backend().0.is_some() {
                let _ = self.retire_gpu();
            }
            self.host.error = Some(error);
        }
    }
    fn check_gpu(&self) -> Result<(), String> {
        self.gpu_watch.failure().map_or(Ok(()), Err)
    }
    fn render(&mut self, now: u64, presentation: u64) -> Result<FrameDemand, String> {
        self.host.poll_preparation();
        let launch = self.host.launch_frame();
        if let Some(surface) = &mut self.surface { surface.sync_launch(launch); }
        if let Some(frame) = self.surface.as_mut().and_then(|surface| surface.launch_frame.take_completed()) {
            self.host.launch_presented(frame);
        }
        // A lost device may already have been retired by observe_gpu_failure.
        // Still propagate its error so the host offers renderer recovery.
        self.check_gpu()?;
        if self.host.session.rendering_suspended() || self.host.session.engine().backend().0.is_none() { return Ok(FrameDemand::Wait); }
        self.frame_cost.fill(0);
        if let Some(surface) = &mut self.surface
            && let Some((target, launch)) = surface.pending_target.take()
        {
            let clock = self.profiling.then(std::time::Instant::now);
            if let Err(target) = self.host.session.engine().backend().0.as_ref().unwrap().queue().try_present(target) {
                surface.pending_target = Some((target, launch));
                return Ok(FrameDemand::Work);
            }
            surface.track_launch(self.host.session.engine().backend().0.as_ref().unwrap(), launch, self.host.wake_callback());
            self.frame_cost[3] = clock.map_or(0, |clock| clock.elapsed().as_nanos() as i64);
            self.host.session.renderer_mut().0.as_mut().unwrap().after_present();
        }
        let launch_needed = self.host.launch_frame().is_some_and(|frame|
            self.surface.as_ref().is_some_and(|surface| surface.launch_frame.ticket() != Some(frame)));
        if (self.host.frame_demand() == FrameDemand::Wait && self.host.startup.complete && !launch_needed) || self.surface.is_none() {
            return Ok(work_when(self.surface.as_ref().is_some_and(|surface| surface.launch_frame.ticket().is_some())));
        }
        if self.surface.as_ref().is_some_and(|s| s.waits_for_completion(2)) { return Ok(FrameDemand::Wait); }
        let clock = self.profiling.then(std::time::Instant::now);
        let elapsed = || clock.map_or(0, |c| c.elapsed().as_nanos() as i64);
        let view = self.host.session.state().camera.view();
        let paint_start = self.host.paint_start_sequence();
        {
            let surface = self.surface.as_mut().unwrap();
            let gpu = self.host.session.engine().backend().0.as_ref().unwrap();
            let ink = if surface.last_view.is_some_and(|previous| previous != view) {
                false
            } else if paint_start != surface.last_paint_start
                || (self.host.session.workspace_view_unchanged()
                    && surface.ink_present_mode == wgpu::PresentMode::SharedDemandRefresh)
            {
                true
            } else {
                surface.ink
            };
            if surface.ink != ink {
                if surface.waits_for_completion(1) { return Ok(FrameDemand::Wait); }
                surface.present_with(ink);
                let switch_started = std::time::Instant::now();
                surface.configure(gpu, [view.width_px, view.height_px])?;
                surface.last_presentation_switch_ns = switch_started.elapsed().as_nanos() as u64;
                surface.presentation_switches += 1;
            }
        }
        let _presentation = self.host.session.engine().backend().0.as_deref()
            .map(WgpuRasterizer::prioritize_raster_presentation);
        self.host
            .prepare_canvas_frame(now, presentation, self.blank_presented)?;
        self.tick_tone();
        let view = self.host.session.state().camera.view();
        let zoom_milli_percent = (self.host.session.state().camera.zoom * 100_000.0).round() as i64;
        let surround = self.host.session.state().palette.surround_linear;
        let scale = self.host.session.state().camera.viewport[0] as f32 / self.host.logical[0];
        let tone = self.tone.current(&self.host);
        let presented_tone = tone.is_some().then(|| self.tone.publications());
        let consumed_paint_ns = self.host.session.engine().metrics().last_consumed_paint_ns;
        let hdr_output=self.hdr_output();
        let color=if hdr_output {SdrSurfaceColor::Bt2100Pq} else {self.sdr_color()};
        let screen = &self.host.session.state().screen;
        let screen_check = layer_render_wgpu::ScreenCheck::for_view(&screen.assessment, color.primaries(), hdr_output, screen.show_clipped);
        let surface = self.surface.as_mut().unwrap();
        let gpu = self.host.session.renderer_mut().0.as_ref().unwrap();
        let format = if hdr_output { wgpu::TextureFormat::Rgba16Float } else { surface.sdr_format };
        let output_changed = surface.color!=color || surface.config.format!=format;
        if output_changed {
            let held=surface.presenter.capture_held(gpu.device(),gpu.queue());
            let mut presenter=ViewportPresenter::for_surface(gpu,format,color).map_err(error)?;
            presenter.adopt_held(held);
            surface.config.format=format;
            surface.config.color_space=color.surface_color_space();
            surface.presenter=presenter;
            surface.color=color;
        }
        let extent = [view.width_px, view.height_px];
        if output_changed || extent != surface.logical_extent {
            surface.configure(gpu, extent)?;
        }
        let display = SceneDisplay { scale, headroom: 1., blank_presented: self.blank_presented, compositor_hdr: hdr_output };
        let composition = self.host.compose_scene(&mut surface.presenter, &mut self.cursor, &self.navigators, &self.glass, tone, display)?;
        surface.presenter.set_surface_rotation(surface.quarter_turns);
        if !composition.ready {return Ok(FrameDemand::Work);}
        let launch = self.host.launch_frame();
        surface.sync_launch(launch);
        let launch_needed = launch.is_some() && surface.launch_frame.ticket() != launch;
        let wake = self.host.wake_callback();
        let completed = wake.clone();
        let waiter = surface.completion_waiter.clone();
        let gpu = self.host.session.renderer_mut().0.as_ref().unwrap();
        surface.presenter.set_screen_check(gpu, screen_check);
        let trace_timings = unsafe { ndk_sys::ATrace_isEnabled() };
        if trace_timings || surface.trace_timings {
            for sample in surface.presenter.gpu_timings(gpu, trace_timings) {
                if sample.status == 1 {
                    unsafe { ndk_sys::ATrace_setCounter(c"Capy viewport GPU ns".as_ptr(), sample.elapsed_ns as i64); }
                }
            }
            surface.trace_timings = trace_timings;
        }

        self.frame_cost[0] = elapsed();
        if !surface.presenter.needs_present(gpu, view, surround) && !launch_needed {
            return Ok(self.host.frame_demand().sooner(work_when(surface.launch_frame.ticket().is_some())));
        }
        let target = match surface.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                surface.configure(gpu, extent)?;
                self.host.dirty = true;
                return Ok(FrameDemand::Work);
            }
            wgpu::CurrentSurfaceTexture::Timeout => {
                unsafe { ndk_sys::ATrace_setCounter(c"Capy canvas acquire timeout".as_ptr(), surface.submitted_frames as i64); }
                self.host.dirty = true;
                return Ok(FrameDemand::Work);
            }
            wgpu::CurrentSurfaceTexture::Occluded => return Ok(FrameDemand::Wait),
            wgpu::CurrentSurfaceTexture::Validation => {
                return Err("Vulkan surface validation failed".into());
            }
        };
        self.frame_cost[1] = elapsed() - self.frame_cost[0];
        surface
            .presenter
            .present(
                gpu,
                &target.texture.create_view(&Default::default()),
                view,
                surround,
            )
            .map_err(error)?;
        self.frame_cost[2] = elapsed() - self.frame_cost[0] - self.frame_cost[1];
        let submitted_ns = surface.completion_observer.as_ref().map_or(0, |_| monotonic_ns());
        if surface.ink { gpu.queue().present(target); }
        else { surface.pending_target = gpu.queue().try_present(target).err().map(|target| (target, launch)); }
        if surface.pending_target.is_none() { surface.track_launch(gpu, launch, wake); }
        surface.last_view = Some(view);
        surface.last_paint_start = paint_start;
        surface.submitted_frames += 1;
        if self.blank_presented && self.host.startup.canvas_ready {
            self.host.canvas_frame_rate.submitted();
        }
        {
            let complete = surface.completed_frames.clone();
            let frame = surface.submitted_frames;
            let observer = surface.completion_observer.clone();
            let raster_frame = observer.as_ref().map_or(0, |_| gpu.submitted_updates());
            let object_revision = observer.as_ref().map_or(u64::MAX,|_|gpu.canvas_preview_revision());
            if object_revision != u64::MAX {
                unsafe { ndk_sys::ATrace_setCounter(c"Capy artwork revision".as_ptr(), object_revision as i64); }
            }
            gpu.on_gpu_done(move || {
                complete.fetch_max(frame, Ordering::Release);
                if waiter.swap(false, Ordering::AcqRel) { completed(); }
                if let Some(observer) = observer {
                    let completed_ns = monotonic_ns();
                    let mut rows = observer.lock().unwrap();
                    if rows.len() < 32768 { rows.push([frame, submitted_ns, completed_ns, raster_frame, consumed_paint_ns, object_revision]); }
                }
                // Callback service time is an upper bound on GPU completion,
                // not scanout or physical pen-to-photon latency.
                unsafe { ndk_sys::ATrace_setCounter(c"Capy canvas completed".as_ptr(), frame as i64); }
            });
        }
        // Shared-image submissions are not distinct displayed frames. Perfetto
        // records producer progress here, not scanout or input visibility.
        unsafe {
            ndk_sys::ATrace_setCounter(c"Capy viewport damaged pixels".as_ptr(), surface.presenter.damage_area_pixels() as i64);
            ndk_sys::ATrace_setCounter(c"Capy canvas submitted".as_ptr(), surface.submitted_frames as i64);
            ndk_sys::ATrace_setCounter(c"Capy canvas zoom milli-percent".as_ptr(), zoom_milli_percent);
        }
        surface.presented_hdr = Some(hdr_output);
        surface.presented_tone_publications = presented_tone;
        self.blank_presented = true;
        self.screen_presented = std::time::Instant::now();
        self.frame_cost[3] += elapsed() - self.frame_cost[..3].iter().sum::<i64>();
        // Poll once before resource use, not again after submission. The next
        // frame/readback worker services completion; initial surface readiness
        // has its own poll while its first finished buffer is awaited.
        let pending = surface.pending_target.is_some();
        if !pending { self.host.session.renderer_mut().0.as_mut().unwrap().after_present(); }
        let launch_pending = surface.launch_frame.ticket().is_some();
        self.check_gpu()?;
        Ok(self.host.frame_demand().sooner(work_when(pending || launch_pending)))
    }
}
fn work_when(pending: bool) -> FrameDemand { if pending { FrameDemand::Work } else { FrameDemand::Wait } }

thread_local! {static APPS:layer_host::handles::LocalHandles=Default::default();}
pub(crate) fn with_app_owner<T>(handle:jlong,work:impl FnOnce(&mut App)->Result<T,String>)->Result<T,String> {
    let handle=layer_host::handles::Handle::from_raw(handle as u64).map_err(error)?;
    APPS.with(|apps|apps.with(handle,work)).map_err(error)?
}
pub(crate) fn with_app<T>(handle:jlong,work:impl FnOnce(&mut App)->Result<T,String>)->Result<T,String> {
    with_app_owner(handle,|app|layer_host::contain(app,|app| {
        app.observe_gpu_failure();
        let result = work(app);
        if let Some(surface) = &mut app.surface && (surface.launch_frame.ticket().is_some()
            || surface.pending_target.as_ref().is_some_and(|(_,ticket)| ticket.is_some())) {
            surface.sync_launch(app.host.launch_frame());
        }
        result
    }))
}
pub(crate) trait Fallback {
    fn fallback() -> Self;
}
impl Fallback for () {
    fn fallback() {}
}
impl Fallback for jboolean {
    fn fallback() -> Self { 0 }
}
impl Fallback for jni::sys::jint {
    fn fallback() -> Self { 0 }
}
impl Fallback for jlong {
    fn fallback() -> Self { 0 }
}
impl Fallback for jfloat {
    fn fallback() -> Self { 0. }
}
impl Fallback for jni::sys::jobject {
    fn fallback() -> Self { std::ptr::null_mut() }
}
pub(crate) fn refuse<T: Fallback>(env: &mut JNIEnv, cause: String) -> T {
    fail(env, Err(cause));
    T::fallback()
}
pub(crate) fn fail(env: &mut JNIEnv, result: Result<(), String>) {
    if let Err(message) = result {
        let _ = env.throw_new("java/lang/IllegalStateException", message);
    }
}
pub(crate) fn or_throw<T>(env: &mut JNIEnv, result: Result<T, String>, fallback: T) -> T {
    match result {
        Ok(value) => value,
        Err(message) => { fail(env, Err(message)); fallback }
    }
}
pub(crate) fn string(env: &mut JNIEnv, result: Result<String, String>) -> jstring {
    let result = result.and_then(|value| env.new_string(value).map(|value| value.into_raw()).map_err(error));
    or_throw(env, result, std::ptr::null_mut())
}
pub(crate) fn argb_array<'local>(env: &mut JNIEnv<'local>, rgba: &[u8]) -> Result<JIntArray<'local>, String> {
    let pixels: Vec<i32> = rgba.as_chunks::<4>().0.iter()
        .map(|p| i32::from_be_bytes([p[3], p[0], p[1], p[2]])).collect();
    let array = env.new_int_array(pixels.len() as i32).map_err(error)?;
    env.set_int_array_region(&array, 0, &pixels).map_err(error)?;
    Ok(array)
}
pub(crate) fn read(env: &mut JNIEnv, value: &JString) -> Result<String, String> {
    env.get_string(value).map(Into::into).map_err(error)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_frameCost(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    array: jni::objects::JLongArray,
) {
    crate::jni_entry!(env, handle, capy_app, {
    let app = &mut *capy_app;
    let result = env
        .set_long_array_region(&array, 0, &app.frame_cost)
        .map_err(error);
    fail(&mut env, result);
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_create(
    mut env: JNIEnv,
    _: JClass,
    saved: JString,
    locales: JObjectArray,
    screen: JString,
    profiling: jboolean,
) -> jlong {
    crate::jni_entry!(env, {
    let result = (|| {
        let saved = read(&mut env, &saved)?;
        let locales = locale_tags(&mut env, &locales)?;
        let screen = read(&mut env, &screen)?;
        let screen = if screen.is_empty() { None } else { serde_json::from_str(&screen).map_err(error)? };
        App::new(&saved, &locales.iter().map(String::as_str).collect::<Vec<_>>(), screen)
    })();
    match result {
        Ok(mut app) => {
            app.profiling = profiling != 0;
            APPS.with(|apps|apps.insert(app)).map_err(error)?.raw() as jlong
        }
        Err(e) => {
            fail(&mut env, Err(e));
            0
        }
    }
    })
}
fn locale_tags(env: &mut JNIEnv, locales: &JObjectArray) -> Result<Vec<String>, String> {
    (0..env.get_array_length(locales).map_err(error)?).map(|index| {
        let value = env.get_object_array_element(locales, index).map_err(error)?;
        read(env, &JString::from(value))
    }).collect()
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_bootstrap(
    mut env: JNIEnv, _: JClass, saved: JString, locales: JObjectArray,
) -> jstring {
    crate::jni_entry!(env, {
    let result = (|| {
        let saved = read(&mut env, &saved)?;
        let locales = locale_tags(&mut env, &locales)?;
        let tags = locales.iter().map(String::as_str).collect::<Vec<_>>();
        let localization = crate::launch::localization(&saved, &tags);
        serde_json::to_string(&crate::launch::bootstrap_view(&saved, &localization)).map_err(error)
    })();
    string(&mut env, result)
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_storage(
    mut env: JNIEnv, _: JClass, config: JString, data: JString, state: JString, cache: JString, temp: JString,
) -> jstring {
    crate::jni_entry!(env, {
    let result = (|| {
        let mut folder = |path: &JString| read(&mut env, path).map(std::path::PathBuf::from);
        let platform = layer_host::StorageRoots {
            config: folder(&config)?,
            data: folder(&data)?,
            state: folder(&state)?,
            cache: folder(&cache)?,
            temp: folder(&temp)?,
        };
        let roots = layer_host::StorageRoots::resolve(|| Ok(platform))?;
        serde_json::to_string(&serde_json::json!({
            "workspaces": roots.workspaces(),
            "sessions": roots.sessions(),
            "clipboard": roots.clipboard(),
            "color_profiles": roots.color_profiles(),
            "export_presets": roots.export_presets(),
            "papers": roots.papers(),
            "temp": roots.temp,
        })).map_err(error)
    })();
    string(&mut env, result)
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_languageRequest(
    mut env: JNIEnv, _: JClass, handle: jlong, locales: JObjectArray,
) -> jstring {
    crate::jni_entry!(env, handle, capy_app, {
    let result = (|| {
        let locales = locale_tags(&mut env, &locales)?;
        let a = &mut *capy_app;
        let preference = a.host.session.state().settings.language;
        if preference != a.language_preference {
            crate::launch::preference(preference);
        } else if let Some(preference) = crate::launch::current_preference()
            && preference != a.language_preference {
            let mut settings = a.host.session.state().settings.clone();
            settings.language = preference;
            a.host.dispatch(layer_ui::UiAction::RestoreSettings { settings: Box::new(settings) })?;
        }
        a.language_preference = a.host.session.state().settings.language;
        let tags = locales.iter().map(String::as_str).collect::<Vec<_>>();
        Ok(a.language.request(a.language_preference, &tags).map(|request|
            serde_json::json!({"generation": request.generation, "language": request.language}).to_string()))
    })();
    match result {
        Ok(Some(value)) => string(&mut env, Ok(value)),
        Ok(None) => std::ptr::null_mut(),
        Err(message) => string(&mut env, Err(message)),
    }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_prepareLanguage(
    mut env: JNIEnv, _: JClass, language: JString,
) -> jlong {
    crate::jni_entry!(env, {
    let result = read(&mut env, &language).and_then(|tag| {
        let language = serde_json::from_value(serde_json::Value::String(tag)).map_err(error)?;
        crate::inspection::owned(layer_ui::Localizer::shared(language))
    });
    or_throw(&mut env, result, 0)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_publishLanguage(
    mut env: JNIEnv, _: JClass, handle: jlong, generation: jlong, context: jlong, busy: jboolean,
) {
    crate::jni_entry!(env, handle, capy_app, {
    let a = &mut *capy_app;
    if context != 0 {
        let context = crate::inspection::take::<std::sync::Arc<layer_ui::Localizer>>(context)?;
        a.language.prepared(layer_ui::LanguageRequest { generation: generation as u64, language: context.language() }, context);
    }
    let busy = busy != 0 || a.host.session.localization_input_busy();
    if let Some(context) = crate::launch::publish(a.language_preference, || a.language.publish(busy)) {
        a.host.set_localization(context.clone());
        a.window.set_localization(context.clone());
        if let Some(controller) = &mut a.workspaces { controller.set_localization(context); }
    }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_freeLanguage(mut env: JNIEnv, _: JClass, context: jlong) {
    crate::jni_entry!(env, {
    if context != 0 { crate::inspection::release::<std::sync::Arc<layer_ui::Localizer>>(context)?; }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_destroy(mut env: JNIEnv, _: JClass, handle: jlong) {
    crate::jni_entry!(env, {
    if handle != 0 {
        let handle=layer_host::handles::Handle::from_raw(handle as u64).map_err(error)?;
        drop(APPS.with(|apps|apps.take::<App>(handle)).map_err(error)?);
    }
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_attach(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    surface: JObject,
) {
    crate::jni_entry!(env, handle, capy_app, {
    let app = &mut *capy_app;
    let result = app.attach(&env, surface);
    if let Err(e) = &result {
        app.host.error = Some(e.clone());
    }
    fail(&mut env, result);
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_finishStartupCatalog(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
) {
    crate::jni_entry!(env, handle, capy_app, {
    if let Some(gpu) = &mut capy_app.host.session.renderer_mut().0 {
        gpu.finish_startup_catalog();
    }
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_shaderInput(mut env: JNIEnv, _: JClass, handle: jlong) {
    crate::jni_entry!(env, handle, capy_app, {
    if let Some(gpu) = &capy_app.host.session.engine().backend().0 {
        gpu.shader_input();
    }
    })
}
/// Instrumentation removes only this window's device, never a driver/global GPU.
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_destroyGpuForTest(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
) {
    crate::jni_entry!(env, handle, capy_app, {
    let a = &mut *capy_app;
    let result = (|| {
        if !a.profiling {
            return Err("GPU fault injection requires a debug test session".into());
        }
        a.host
            .session
            .engine()
            .backend()
            .0
            .as_ref()
            .ok_or("Missing test GPU")?
            .destroy_device();
        Ok(())
    })();
    fail(&mut env, result);
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_resetGpu(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
) {
    crate::jni_entry!(env, handle, capy_app, {
    let a = &mut *capy_app;
    let result = (|| {
        a.host.suspend_renderer()?;
        a.retire_gpu()?;
        Ok(())
    })();
    fail(&mut env, result);
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_detach(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
) {
    crate::jni_entry!(env, handle, capy_app, {
    let app = &mut *capy_app;
    fail(
        &mut env,
        app.host.input(layer_ui::UiInput::Blur).map(|_| ()),
    );
    app.surface = None;
    app.host.reset_canvas_frame_rate();
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_resize(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    width: jint,
    height: jint,
    density: jfloat,
) {
    crate::jni_entry!(env, handle, capy_app, {
    fail(
        &mut env,
        capy_app
            .host
            .resize(width.max(0) as u32, height.max(0) as u32, density),
    );
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_scroll(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    x: jfloat,
    y: jfloat,
    dx: jfloat,
    dy: jfloat,
    zoom: jboolean,
    horizontal: jboolean,
) {
    crate::jni_entry!(env, handle, capy_app, {
    let app = &mut *capy_app;
    let dpi = app.host.session.state().camera.viewport[0] as f32 / app.host.logical[0];
    let result = app.host.scroll([x, y], [dx, dy], dpi, zoom != 0, horizontal != 0);
    fail(&mut env, result);
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_dispatch(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    action: JString,
) {
    crate::jni_entry!(env, handle, capy_app, {
    let result = read(&mut env, &action)
        .and_then(|s| serde_json::from_str(&s).map_err(error))
        .and_then(|action| capy_app.host.dispatch_user_action(action));
    fail(&mut env, result);
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_input(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    input: JString,
) -> jstring {
    crate::jni_entry!(env, handle, capy_app, {
    let result = read(&mut env, &input)
        .and_then(|s| serde_json::from_str(&s).map_err(error))
        .and_then(|input| {
            let a = &mut *capy_app;
            a.host.input(input)
        })
        .and_then(|reply| serde_json::to_string(&reply).map_err(error));
    string(&mut env, result)
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_predictionAvailability(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    available: jboolean,
) {
    crate::jni_entry!(env, handle, capy_app, {
    capy_app
        .host
        .session
        .set_platform_prediction_available(available != 0);
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_touchPolicy(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    tap_ms: jint,
    slop: jfloat,
    vertical_dpi: jfloat,
) {
    crate::jni_entry!(env, handle, capy_app, {
    capy_app.host.finger_dpi = vertical_dpi;
    let result = capy_app.host.session.set_touch_policy(layer_ui::TouchPolicy {
        tap_ms: tap_ms.max(0) as u32,
        slop,
    });
    fail(&mut env, result);
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_pointer(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    id: jlong,
    tool: jint,
    button: jint,
    records: JDoubleArray,
    count: jint,
    predicted: jboolean,
    device_flags: jint,
) {
    crate::jni_entry!(env, handle, capy_app, {
    let result = (|| {
        if count <= 0
            || count > 9 * 8192
            || count > env.get_array_length(&records).map_err(error)?
        {
            return Err("Invalid Android pointer batch length".into());
        }
        let app = &mut *capy_app;
        let mut data = std::mem::take(&mut app.pointer_records);
        data.resize(count as usize, 0.0);
        let result = env
            .get_double_array_region(&records, 0, &mut data)
            .map_err(error)
            .and_then(|()| {
                let view_revision = app.host.session.state().camera.revision;
                app.host.pointer_batch(layer_host::PointerBatch {
                    id: id.max(0) as u64,
                    tool: tool as u8,
                    button: button as u8,
                    records: &data,
                    predicted: predicted != 0,
                    view_revision,
                    device_flags: layer_engine::SampleFlags(u16::try_from(device_flags).map_err(|_| "Invalid Android pointer flags")?),
                })
            });
        app.pointer_records = data;
        result
    })();
    fail(&mut env, result);
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_canvasBarHold(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jint {
    crate::jni_entry!(env, handle, capy_app, {
    capy_app.host.session.canvas_bar_hold() as jint
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_frame(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    now: jlong,
    presentation: jlong,
) -> jlong {
    crate::jni_entry!(env, handle, capy_app, {
    let app = &mut *capy_app;
    let clock = app.profiling.then(std::time::Instant::now);
    app.observe_gpu_failure();
    let poll = clock.map_or(0, |clock| clock.elapsed().as_nanos() as i64);
    let previous_submission = app.host.session.engine().backend().0.as_ref().map(|gpu| gpu.submitted_updates());
    let result = app.render(now.max(0) as u64, presentation.max(now).max(0) as u64);
    app.frame_cost[4] = poll;
    if let Some(gpu) = &app.host.session.engine().backend().0
        && previous_submission != Some(gpu.submitted_updates()) {
        for (target, ms) in app.frame_cost[5..].iter_mut().zip(gpu.metrics().frame_cpu_ms) {
            *target = (ms * 1_000_000.) as i64;
        }
    }
    match result {
        Ok(demand) => layer_host::frame_delay(demand).map_or(-1, |delay| delay.as_millis() as jlong),
        Err(e) => {
            if !app.host.session.rendering_suspended() {
                let _ = app.host.suspend_renderer();
            }
            app.host.error = Some(e.clone());
            fail(&mut env, Err(e));
            -1
        }
    }
    })
}
/// Poll only during the first frame of each surface. The callback belongs to
/// that surface, so completion from a destroyed surface cannot reveal a new one.
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_surfaceReady(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jboolean {
    crate::jni_entry!(env, handle, capy_app, {
    let app = &mut *capy_app;
    let Some(surface) = app.surface.as_ref() else {
        return Ok(0);
    };
    (surface.completed_frames.load(Ordering::Acquire) > 0) as jboolean
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_snapshot(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jstring {
    crate::jni_entry!(env, handle, capy_app, {
    match capy_app.host.snapshot_bytes() {
        Ok(bytes) => string(&mut env, String::from_utf8(bytes).map_err(error)),
        Err(e) => string(&mut env, Err(error(e))),
    }
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_modelUpdate(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jstring {
    crate::jni_entry!(env, handle, capy_app, {
    let result = (|| {
        let a = &mut *capy_app;
        let Some(bytes) = a.host.take_model_update_bytes().map_err(error)? else { return Ok(None); };
        let Some(extension) = a.published_bootstrap.update(&mut a.host)? else {
            return String::from_utf8(bytes).map(Some).map_err(error);
        };
        let extension = serde_json::to_vec(&extension).map_err(error)?;
        String::from_utf8(layer_host::extend_update(bytes, &extension)).map(Some).map_err(error)
    })();
    match result {
        Ok(Some(value)) => string(&mut env, Ok(value)),
        Ok(None) => std::ptr::null_mut(),
        Err(message) => string(&mut env, Err(message)),
    }
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_panelVectors(
    mut env: JNIEnv, _: JClass, handle: jlong,
) -> jintArray {
    crate::jni_entry!(env, handle, capy_app, {
        let result=(|| {
            let values=capy_app.host.panel_vector_data();
            let array=env.new_int_array(values.len() as i32).map_err(error)?;
            env.set_int_array_region(&array,0,&values).map_err(error)?;
            Ok(array.into_raw())
        })();
        or_throw(&mut env,result,std::ptr::null_mut())
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_query(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    query: JString,
) -> jstring {
    crate::jni_entry!(env, handle, capy_app, {
    let result = read(&mut env, &query)
        .and_then(|s| serde_json::from_str(&s).map_err(error))
        .and_then(|query| {
            let a = &mut *capy_app;
            a.observe_gpu_failure();
            a.host.query(query)
        })
        .map(|v| v.to_string());
    string(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_workspace(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    request: JString,
) -> jstring {
    crate::jni_entry!(env, handle, capy_app, {
    let result = read(&mut env, &request)
        .and_then(|s| serde_json::from_str(&s).map_err(error))
        .and_then(|request| capy_app.workspace(request))
        .map(|v| v.to_string());
    string(&mut env, result)
    })
}

/// Native layout only. Navigator samples the live composition in the canvas
/// presentation pass, including while pen input or camera gestures are active.
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_navigatorPlacements(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    value: JString,
) {
    crate::jni_entry!(env, handle, capy_app, {
    let result = (|| {
        let slots = serde_json::from_str(&read(&mut env, &value)?).map_err(error)?;
        let a = &mut *capy_app;
        a.host.dirty |= a.navigators.set(slots)?;
        Ok(())
    })();
    fail(&mut env, result);
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_glassRegions(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    value: JString,
    triangles: JFloatArray,
) {
    crate::jni_entry!(env, handle, capy_app, {
    let result = (|| {
        let glass: Glass = serde_json::from_str(&read(&mut env, &value)?).map_err(error)?;
        let count=env.get_array_length(&triangles).map_err(error)? as usize;
        if count>8192*8 || !count.is_multiple_of(8) {return Err("Invalid glass triangles".into());}
        let mut values=vec![0.;count];
        env.get_float_array_region(&triangles,0,&mut values).map_err(error)?;
        if values.as_chunks::<8>().0.iter().any(|t|t.iter().any(|v|!v.is_finite())
            || !(0. ..=7.).contains(&t[6]) || t[6].fract()!=0. || !(0. ..=1.).contains(&t[7])) {return Err("Invalid glass triangles".into());}
        let squircle = layer_render_wgpu::BackdropRegion::SQUIRCLE;
        if glass.boxes.iter().any(|b| !(0.0..=1.0).contains(&b[8])) || glass.connections.iter().any(|c| !(0.0..=1.0).contains(&c.strength)) { return Err("Invalid glass strength".into()); }
        let regions: Vec<_> = glass
            .boxes
            .iter()
            .map(|b| layer_render_wgpu::BackdropRegion::rounded([b[0], b[1], b[2], b[3]], [b[4], b[5], b[6], b[7]], squircle).with_strength(b[8]))
            .chain(values.as_chunks::<8>().0.iter().map(|t| layer_render_wgpu::BackdropRegion::triangle(t[..6].try_into().unwrap(),t[6] as u32).with_strength(t[7])))
            .chain(glass.bubble_boxes.iter().map(|b| layer_render_wgpu::BackdropRegion::rounded(
                [b[0], b[1], b[2], b[3]], [b[4], b[5], b[6], b[7]], if b[8] > 0. { squircle } else { layer_render_wgpu::BackdropRegion::CIRCULAR }).with_strength(b[9])))
            .chain(glass.bubble_colors.iter().map(|c| layer_render_wgpu::BackdropRegion::color_bubble([c[0], c[1]], c[2], c[3], c[4], c[5]).with_strength(c[6])))
            .chain(glass.bubble_arcs.iter().map(|a| layer_render_wgpu::BackdropRegion::arc([a[0], a[1]], a[2], a[3], a[4], a[5]).with_strength(a[6])))
            .chain(glass.connections.iter().flat_map(|c| {
                c.connection.glass().into_iter().map(|(bounds, radii)| layer_render_wgpu::BackdropRegion {
                    bounds: bounds.map(|v| v * c.scale),
                    radii: radii.map(|v| v * c.scale),
                    shape: squircle,
                }.with_strength(c.strength))
            }))
            .collect();
        if regions.iter().any(|r| !r.bounds.iter().chain(&r.radii).all(|v| v.is_finite())) {
            return Err("Invalid glass geometry".into());
        }
        let a = &mut *capy_app;
        a.glass = regions;
        a.host.dirty = true;
        Ok(())
    })();
    fail(&mut env, result);
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_toolbarStamp(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    context: JString,
    known_request: jlong,
) -> jni::sys::jobjectArray {
    crate::jni_entry!(env, handle, capy_app, {
        let result = (|| {
            let context = read(&mut env, &context)?;
            let context = if context.is_empty() { None } else { Some(serde_json::from_str(&context).map_err(error)?) };
            capy_app.observe_gpu_failure();
            let Some(mut stamp) = capy_app.host.toolbar_stamp(context, (known_request > 0).then_some(known_request as u64))? else {
                return Ok(std::ptr::null_mut());
            };
            let alpha = std::mem::take(&mut stamp.alpha);
            let mut metadata = serde_json::to_value(stamp).map_err(error)?;
            metadata.as_object_mut().unwrap().remove("alpha");
            let values = env.new_object_array(2, "java/lang/Object", JObject::null()).map_err(error)?;
            let metadata = env.new_string(metadata.to_string()).map_err(error)?;
            let alpha = env.byte_array_from_slice(&alpha).map_err(error)?;
            env.set_object_array_element(&values, 0, metadata).map_err(error)?;
            env.set_object_array_element(&values, 1, alpha).map_err(error)?;
            Ok(values.into_raw())
        })();
        or_throw(&mut env, result, std::ptr::null_mut())
    })
}

/// One small metadata record and one packed RGBA array, not JSON per channel.
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_takeFilterPreviews(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jni::sys::jobjectArray {
    crate::jni_entry!(env, handle, capy_app, {
    let result = (|| {
        let a = &mut *capy_app;
        a.observe_gpu_failure();
        let Some(atlas) = a.host.take_filter_preview_image() else {
            return Ok(std::ptr::null_mut());
        };
        let image = atlas.image;
        let header =
            serde_json::json!([image.request_id, image.width, image.height, atlas.filters]);
        let values = env
            .new_object_array(2, "java/lang/Object", JObject::null())
            .map_err(error)?;
        let header = env.new_string(header.to_string()).map_err(error)?;
        let pixels = env.byte_array_from_slice(&image.bytes).map_err(error)?;
        env.set_object_array_element(&values, 0, header)
            .map_err(error)?;
        env.set_object_array_element(&values, 1, pixels)
            .map_err(error)?;
        Ok(values.into_raw())
    })();
    or_throw(&mut env, result, std::ptr::null_mut())
    })
}

fn localized_context(env: &mut JNIEnv, language: &JString) -> Result<std::sync::Arc<layer_ui::Localizer>, String> {
    let tag = read(env, language)?;
    if tag.is_empty() { return crate::launch::active_localization().map_err(error); }
    let language = serde_json::from_value(serde_json::Value::String(tag)).map_err(error)?;
    layer_ui::Localizer::prepared(language).ok_or_else(|| "android_language_not_prepared".to_owned())
}

enum AndroidNumericFailure {
    Literal(String),
    Known { reason: layer_ui::NumericError, text: String },
}
fn numeric_string(env: &mut JNIEnv, result: Result<String, AndroidNumericFailure>) -> jstring {
    match result {
        Ok(value) => string(env, Ok(value)),
        Err(AndroidNumericFailure::Literal(message)) => string(env, Err(message)),
        Err(AndroidNumericFailure::Known { reason, text }) => {
            let encoded = serde_json::json!({"reason": reason, "text": text}).to_string();
            let _ = env.throw_new("art/capycanvas/NumericFailure", encoded);
            std::ptr::null_mut()
        }
    }
}

/// Stateless numeric math is independent of the render-owned session. Safe to
/// call on the UI thread; no renderer lock, I/O or expression compilation loop.
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_number(
    mut env: JNIEnv,
    _: JClass,
    request: JString,
    language: JString,
) -> jstring {
    crate::jni_entry!(env, {
    let result = (|| {
        let context = localized_context(&mut env, &language).map_err(AndroidNumericFailure::Literal)?;
        let source = read(&mut env, &request).map_err(AndroidNumericFailure::Literal)?;
        let request: layer_ui::NumericRequest = serde_json::from_str(&source).map_err(|e| AndroidNumericFailure::Literal(error(e)))?;
        let value = request.resolve().map_err(|reason| AndroidNumericFailure::Known { text: reason.message(&context), reason })?;
        serde_json::to_string(&value).map_err(|e| AndroidNumericFailure::Literal(error(e)))
    })();
    numeric_string(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_numericLabels(
    mut env: JNIEnv,
    _: JClass,
    label: JString,
    language: JString,
) -> jstring {
    crate::jni_entry!(env, {
    let context = localized_context(&mut env, &language);
    let result = read(&mut env, &label)
        .and_then(|label| {
            let localization = context.as_ref().map_err(|reason| reason.clone())?;
            serde_json::to_string(&layer_ui::NumericLabels::new(&label, localization)).map_err(error)
        });
    string(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_toolbarUi(
    mut env: JNIEnv,
    _: JClass,
    request: JString,
    language: JString,
) -> jstring {
    crate::jni_entry!(env, {
    let result = (|| {
        let context = localized_context(&mut env, &language).map_err(AndroidNumericFailure::Literal)?;
        let source = read(&mut env, &request).map_err(AndroidNumericFailure::Literal)?;
        let request: layer_ui::ToolbarUiRequest = serde_json::from_str(&source).map_err(|e| AndroidNumericFailure::Literal(error(e)))?;
        let value = match request {
            layer_ui::ToolbarUiRequest::Number { request, compact, units } => serde_json::json!(layer_ui::toolbar_number(request, compact, units)
                .map_err(|reason| AndroidNumericFailure::Known { text: reason.message(&context), reason })?),
            request => layer_ui::toolbar_ui(request, &context).map_err(AndroidNumericFailure::Literal)?,
        };
        serde_json::to_string(&value).map_err(|e| AndroidNumericFailure::Literal(error(e)))
    })();
    numeric_string(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_bubbleUi(mut env: JNIEnv, _: JClass, request: JString) -> jstring {
    crate::jni_entry!(env, {
    let result = read(&mut env, &request)
        .and_then(|text| serde_json::from_str(&text).map_err(error))
        .and_then(layer_host::bubbles::query)
        .and_then(|value| serde_json::to_string(&value).map_err(error));
    string(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_phoneUi(mut env: JNIEnv, _: JClass, request: JString) -> jstring {
    crate::jni_entry!(env, {
        let result = read(&mut env, &request).and_then(|source| layer_ui::phone_ui(&source))
            .and_then(|value| serde_json::to_string(&value).map_err(error));
        string(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_dialogUi(mut env: JNIEnv, _: JClass, request: JString) -> jstring {
    crate::jni_entry!(env, {
        let result = read(&mut env, &request).and_then(|source| layer_ui::dialog_ui(&source))
            .and_then(|value| serde_json::to_string(&value).map_err(error));
        string(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_launchInteraction(mut env: JNIEnv, _: JClass, handle: jlong, open: jboolean) {
    crate::jni_entry!(env, handle, capy_app, {
        capy_app.host.set_launch_interaction(open != 0);
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_deviceClass(mut env: JNIEnv, _: JClass, handle: jlong, phone: jboolean) {
    crate::jni_entry!(env, handle, capy_app, {
        capy_app.host.set_device_class(if phone != 0 { layer_ui::DeviceClass::Phone } else { layer_ui::DeviceClass::Tablet });
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_colorWheelHit(
    mut env: JNIEnv,
    _: JClass,
    request: JString,
) -> jstring {
    crate::jni_entry!(env, {
    #[derive(serde::Deserialize)]
    struct Hit {
        size: f32,
        point: [f32; 2],
        shape: layer_ui::ColorShape,
    }
    let result = read(&mut env, &request)
        .and_then(|s| serde_json::from_str::<Hit>(&s).map_err(error))
        .and_then(|hit| {
            serde_json::to_string(
                &layer_ui::ColorWheelGeometry::new(hit.size)
                    .and_then(|geometry| geometry.hit_shape(hit.point, hit.shape)),
            )
            .map_err(error)
        });
    string(&mut env, result)
    })
}

fn color_shape(env: &mut JNIEnv, shape: &JString) -> Result<layer_ui::ColorShape, String> {
    match read(env, shape)?.as_str() {
        "circle" => Ok(layer_ui::ColorShape::Circle),
        "square" => Ok(layer_ui::ColorShape::Square),
        "triangle" => Ok(layer_ui::ColorShape::Triangle),
        _ => Err("Invalid color wheel shape".into()),
    }
}

/// Stateless color conversion/drafts; no render-owner handle is accessed.
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_colorUi(
    mut env: JNIEnv, _: JClass, request: JString,
    language: JString,
) -> jstring {
    crate::jni_entry!(env, {
    let context = localized_context(&mut env, &language);
    let result = (|| -> Result<_, crate::color_preferences::ColorCallError> {
        let request = serde_json::from_str(&read(&mut env, &request)?).map_err(error)?;
        let localizer = context.map_err(crate::color_preferences::ColorCallError::from)?;
        let value = if let layer_ui::ColorUiRequest::PrintProof {settings} = request {
            serde_json::to_value(settings.recipe()?).map_err(error)?
        } else { layer_ui::color_ui_localized(request, &localizer)? };
        Ok(env.new_string(serde_json::to_string(&value).map_err(error)?).map_err(error)?.into_raw())
    })();
    crate::color_preferences::color_or_throw(&mut env, result, std::ptr::null_mut())
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_nativeCaption(
    mut env: JNIEnv, _: JClass, request: JString,
    language: JString,
) -> jstring {
    crate::jni_entry!(env, {
    let context = localized_context(&mut env, &language);
    let result = read(&mut env, &request).and_then(|source| {
        let request: layer_ui::NativeCaption = serde_json::from_str(&source).map_err(error)?;
        let text = request.message(context.as_ref().map_err(|reason| reason.clone())?);
        Ok(serde_json::json!({"text": text}).to_string())
    });
    string(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_drawerFrame(
    mut env: JNIEnv, _: JClass, request: JString,
) -> jstring {
    crate::jni_entry!(env, {
    let result = read(&mut env, &request).and_then(|source| layer_ui::drawer_frame(&source))
        .and_then(|frame| serde_json::to_string(&frame).map_err(error));
    string(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_colorHueStops(
    mut env: JNIEnv,
    _: JClass,
    shape: JString,
    space: JString,
) -> jstring {
    crate::jni_entry!(env, {
    let result = color_shape(&mut env, &shape).and_then(|shape| {
        let mut state = layer_ui::ColorState::default();
        state.set_rgb_space(serde_json::from_value(serde_json::Value::String(read(&mut env, &space)?)).map_err(error)?)?;
        let localization = &*crate::launch::active_localization()?;
        state.apply(layer_ui::ColorAction::Shape { shape }).map_err(|reason| reason.message(localization))?;
        serde_json::to_string(state.wheel_hue_stops()).map_err(error)
    });
    string(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_colorFieldPixels(
    mut env: JNIEnv,
    _: JClass,
    size: jint,
    hue: jfloat,
    shape: JString,
    space: JString,
) -> jintArray {
    crate::jni_entry!(env, {
    let result = (|| {
        if !(1..=2048).contains(&size) || !hue.is_finite() {
            return Err("Invalid color field raster size or hue".to_owned());
        }
        let shape = color_shape(&mut env, &shape)?;
        let mut rgba = vec![0; size as usize * size as usize * 4];
        let space = serde_json::from_value(serde_json::Value::String(read(&mut env, &space)?)).map_err(error)?;
        let valid = layer_ui::render_color_field(size as u32, shape, hue, space, layer_core::color::RgbSpace::Srgb, &mut rgba);
        if !valid {
            return Err("Unsupported color field raster".into());
        }
        argb_array(&mut env, &rgba).map(JIntArray::into_raw)
    })();
    match result {
        Ok(array) => array,
        Err(message) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", message);
            std::ptr::null_mut()
        }
    }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_strokeRecordingData(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jni::sys::jbyteArray {
    crate::jni_entry!(env, handle, capy_app, {
    let result = capy_app
        .host
        .session
        .stroke_recording()
        .snapshot()
        .map_err(error)
        .and_then(|bytes| {
            env.byte_array_from_slice(&bytes)
                .map(|a| a.into_raw())
                .map_err(error)
        });
    or_throw(&mut env, result, std::ptr::null_mut())
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_paperPreview(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    id: JString,
) -> jni::sys::jbyteArray {
    crate::jni_entry!(env, handle, capy_app, {
    let result = read(&mut env, &id).and_then(|id| match capy_app.host.session.paper_preview(&id) {
        Some(preview) => env.byte_array_from_slice(&preview).map(|a| a.into_raw()).map_err(error),
        None => Ok(std::ptr::null_mut()),
    });
    or_throw(&mut env, result, std::ptr::null_mut())
    })
}

fn pack_brush_stamp(env: &mut JNIEnv, mut stamp: layer_ui::BrushStamp) -> Result<jni::sys::jobjectArray, String> {
    let alpha = std::mem::take(&mut stamp.alpha);
    let mut metadata = serde_json::to_value(stamp).map_err(error)?;
    metadata.as_object_mut().unwrap().remove("alpha");
    let values = env.new_object_array(2, "java/lang/Object", JObject::null()).map_err(error)?;
    let metadata = env.new_string(metadata.to_string()).map_err(error)?;
    let alpha = env.byte_array_from_slice(&alpha).map_err(error)?;
    env.set_object_array_element(&values, 0, metadata).map_err(error)?;
    env.set_object_array_element(&values, 1, alpha).map_err(error)?;
    Ok(values.into_raw())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_brushPadStamp(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    known_request: jlong,
) -> jni::sys::jobjectArray {
    crate::jni_entry!(env, handle, capy_app, {
        let result = (|| {
            capy_app.observe_gpu_failure();
            let Some(stamp) = capy_app.host.session.brush_pad_stamp((known_request > 0).then_some(known_request as u64))? else {
                return Ok(std::ptr::null_mut());
            };
            pack_brush_stamp(&mut env, stamp)
        })();
        or_throw(&mut env, result, std::ptr::null_mut())
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_brushSwatch(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    id: jint,
    known_request: jlong,
) -> jni::sys::jobjectArray {
    crate::jni_entry!(env, handle, capy_app, {
        let result = (|| {
            capy_app.observe_gpu_failure();
            let Some(stamp) = capy_app.host.session.brush_swatch(id as u32, (known_request > 0).then_some(known_request as u64))? else {
                return Ok(std::ptr::null_mut());
            };
            pack_brush_stamp(&mut env, stamp)
        })();
        or_throw(&mut env, result, std::ptr::null_mut())
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_tipPreview(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    id: JString,
) -> jni::sys::jbyteArray {
    crate::jni_entry!(env, handle, capy_app, {
        let result = read(&mut env, &id).and_then(|id| match capy_app.host.session.tip_preview(&id) {
            Some(preview) => env.byte_array_from_slice(&preview).map(|a| a.into_raw()).map_err(error),
            None => Ok(std::ptr::null_mut()),
        });
        or_throw(&mut env, result, std::ptr::null_mut())
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_texturePreview(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    id: JString,
) -> jni::sys::jbyteArray {
    crate::jni_entry!(env, handle, capy_app, {
        let result = read(&mut env, &id).and_then(|id| match capy_app.host.session.texture_preview(&id) {
            Some(preview) => env.byte_array_from_slice(&preview).map(|a| a.into_raw()).map_err(error),
            None => Ok(std::ptr::null_mut()),
        });
        or_throw(&mut env, result, std::ptr::null_mut())
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_brushMenu(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    id: jint,
) -> jstring {
    crate::jni_entry!(env, handle, capy_app, {
        let result = serde_json::to_string(&capy_app.host.session.brush_menu(id as u32)).map_err(error);
        string(&mut env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_Native_checkBrushName(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    id: jint,
    name: JString,
) -> jstring {
    crate::jni_entry!(env, handle, capy_app, {
        let result = u32::try_from(id)
            .map_err(|_| "Unknown brush".to_string())
            .and_then(|id| read(&mut env, &name).map(|name| (id, name)))
            .and_then(|(id, name)| match capy_app.host.session.check_brush_name(id, &name) {
                Ok(()) => Ok(std::ptr::null_mut()),
                Err(message) => env.new_string(message).map(|s| s.into_raw()).map_err(error),
            });
        or_throw(&mut env, result, std::ptr::null_mut())
    })
}
