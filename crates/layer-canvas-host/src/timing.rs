//! Hardware-test and bench instrumentation; absent from application builds.
use layer_render_wgpu::WgpuRasterizer;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use web_time::Instant;

#[derive(Default)]
pub struct Stats {
    pub input_cpu: Vec<f64>,
    pub input_handler_cpu: Vec<f64>,
    pub frame_handler_cpu: Vec<f64>,
    pub wake_lateness: Vec<f64>,
    /// Frame id, acquire/configure elapsed ms, render+present ms, total ms, enqueue ns.
    pub cpu: Vec<[f64; 5]>,
    /// Frame id, composition, encode, queue submit, feedback, present elapsed ms.
    pub cpu_stages: Vec<[f64; 6]>,
    /// Frame id, acquire/configure, composition, encode, submit, feedback, present
    /// actual thread CPU ms. Unlike elapsed time, excludes waiting/descheduling.
    pub thread_cpu: Vec<[f64; 7]>,
    /// Frame id, GPU elapsed ms (timestamps, not callback arrival time).
    pub gpu: Vec<[f64; 2]>,
    /// Frame id, presentation ns, refresh ns, presented=1/discarded=0.
    pub presented: Vec<[u64; 4]>,
    /// Frame id, document-to-surface matrix, artwork preview revision. Allows
    /// camera requests to be matched to actual presentation without timing guesses.
    pub camera_views: Vec<(u64, [f32; 6], u64)>,
    pub camera_publications: Vec<(u64, u64, Option<usize>)>,
    /// Recipe actually used by this presented frame, for local-tone latency.
    pub hdr_views: Vec<(u64, Option<layer_core::color::hdr::SdrRendition>)>,
    /// GTK owner delivery ns, source layer id, surface point, resulting pose.
    pub photo_inputs: Vec<(u64, u64, [f32; 2], [i64; 2])>,
    /// Frame id, source layer id and its submitted placement for presentation correlation.
    pub photo_frames: Vec<(u64, u64, [i64; 2])>,
    /// Frame id, cumulative recomposited pixels, display bytes, source tile misses,
    /// and this canvas frame's source misses (excludes background thumbnail work).
    pub camera_work: Vec<[u64; 5]>,
    pub material_sample_bytes: Vec<[u64; 2]>,
    pub renderer_phases: Vec<(u64, [f64; 6])>,
    pub material_phases: Vec<(u64, [f64; 5])>,
    /// Frame id, cumulative source upload submissions, peak staging bytes.
    pub source_transfers: Vec<[u64; 3]>,
    pub pen_routes: Vec<(u64, String, &'static str)>,
    /// Frame id and enqueue timestamp for a native raster publication.
    pub raster_commits: Vec<[u64; 2]>,
    pub overview_revisions: Vec<u64>,
    pub backdrop_frames: [u64; 2],
    pub overview_frames: usize,
    pub overview_presented: bool,
    /// Monotonic ns when the worker applied each paper relief.
    pub paper_overlays: Vec<u64>,
    pub presented_live_candidates: u64,
}
struct Slot {
    query: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    readback: wgpu::Buffer,
    free: Arc<AtomicBool>,
}
pub struct Timing {
    platform: crate::platform::CanvasPlatform,
    slots: Vec<Slot>,
    active: Option<usize>,
    detail: bool,
    sampled: bool,
    stats: Option<Arc<Mutex<Stats>>>,
    id: u64,
    start: Instant,
    render_start: Instant,
    start_cpu: f64,
    render_cpu: f64,
    surface_acquire: [f64; 2],
    queued_ns: u64,
    #[cfg(any(test, feature = "test-support"))]
    source_misses_before: u64,
    stages: std::cell::Cell<[[f64; 2]; 4]>,
}

impl Timing {
    #[cfg(any(test, feature = "test-support"))]
    pub fn hdr_view(&self, rendition: Option<layer_core::color::hdr::SdrRendition>) {
        self.recorded().hdr_views.push((self.id, rendition));
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn photo_frame(&self, scene: layer_core::authored::SceneView<'_>) {
        self.recorded().photo_frames.extend(scene.order().iter().copied()
            .filter(|h| scene.paint_source(*h).is_some_and(|p| p.base.is_some()))
            .map(|h| (self.id, layer_ui::occurrence_token(h), scene.occurrence(h).unwrap().offset)));
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn camera_work(&self, renderer: &WgpuRasterizer) {
        let mut stats = self.recorded();
        let metrics = renderer.metrics();
        stats.camera_work.push([self.id, metrics.composited_pixels,
            renderer.display_bytes(), metrics.source_tile_misses,
            metrics.source_tile_misses.saturating_sub(self.source_misses_before)]);
        stats.material_sample_bytes.push([self.id, metrics.material_sample_storage_bytes]);
        stats.renderer_phases.push((self.id, metrics.frame_cpu_ms));
        stats.material_phases.push((self.id, metrics.material_cpu_ms));
        stats.source_transfers.push([self.id, metrics.source_upload_submissions,
            metrics.source_upload_peak_bytes]);
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn live_candidates(&self, presented: u64) {
        self.recorded().presented_live_candidates = presented;
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn paper_overlay(&self) {
        self.recorded().paper_overlays.push((self.platform.monotonic_ns)());
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn raster_commit(&self) {
        self.recorded().raster_commits.push([self.id, self.queued_ns]);
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn overview(&self, revision: Option<u64>) {
        let mut stats = self.recorded();
        stats.overview_presented = revision.is_some();
        if let Some(revision) = revision {
            stats.overview_frames += 1;
            if stats.overview_revisions.last() != Some(&revision) {
                stats.overview_revisions.push(revision);
            }
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    fn recorded(&self) -> std::sync::MutexGuard<'_, Stats> {
        self.stats.as_ref().expect("hardware tests record stats").lock().unwrap()
    }
    pub fn new(device: &wgpu::Device, stats: Option<Arc<Mutex<Stats>>>, platform: crate::platform::CanvasPlatform) -> Self {
        let enabled = cfg!(not(target_arch = "wasm32"))
            && std::env::var("LAYER_PACING_GPU_TIMESTAMPS").as_deref() != Ok("0")
            && device
                .features()
                .contains(wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);
        let slots = (0..if enabled { 4 } else { 0 })
            .map(|_| Slot {
                query: device.create_query_set(&wgpu::QuerySetDescriptor {
                    label: Some("benchmark timestamps"),
                    ty: wgpu::QueryType::Timestamp,
                    count: 2,
                }),
                resolve: device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("benchmark resolve"),
                    size: 16,
                    usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                    mapped_at_creation: false,
                }),
                readback: device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("benchmark timestamps only"),
                    size: 16,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                }),
                free: Arc::new(AtomicBool::new(true)),
            })
            .collect();
        Self {
            platform,
            slots,
            active: None,
            detail: false,
            sampled: false,
            stats,
            id: 0,
            start: Instant::now(),
            render_start: Instant::now(),
            start_cpu: 0.,
            render_cpu: 0.,
            surface_acquire: [0.; 2],
            queued_ns: 0,
            #[cfg(any(test, feature = "test-support"))]
            source_misses_before: 0,
            stages: Default::default(),
        }
    }
    pub fn id(&self) -> u64 {
        self.id
    }
    fn thread_cpu(&self) -> f64 {
        match self.platform.thread_cpu_ms {
            Some(thread_cpu_ms) if self.sampled => thread_cpu_ms(),
            _ => 0.,
        }
    }
    pub fn begin(&mut self, queued_ns: u64, detail: bool) {
        self.detail = detail;
        self.sampled = detail || self.stats.is_some();
        if let Some(index) = self.active.take() {
            self.slots[index].free.store(true, Ordering::Release);
        }
        self.id += 1;
        self.start = Instant::now();
        self.start_cpu = self.thread_cpu();
        self.queued_ns = queued_ns;
        self.stages.set([[0.; 2]; 4]);
        self.surface_acquire = [0.; 2];
    }
    pub fn mark(&self, stage: usize) {
        let mut stages = self.stages.get();
        stages[stage] = [
            self.render_start.elapsed().as_secs_f64() * 1000.,
            self.thread_cpu() - self.render_cpu,
        ];
        self.stages.set(stages);
    }
    pub fn rendering(&mut self, renderer: &mut WgpuRasterizer, gpu: bool) {
        #[cfg(any(test, feature = "test-support"))]
        {
            self.source_misses_before = renderer.metrics().source_tile_misses;
        }
        self.render_start = Instant::now();
        self.render_cpu = self.thread_cpu();
        self.active = (gpu || self.stats.is_some())
            .then(|| self.slots.iter().position(|s| s.free.swap(false, Ordering::AcqRel)))
            .flatten();
        renderer.stamp_next_frame(self.active.map(|index| (self.slots[index].query.clone(), 0)));
    }
    pub fn acquire<T>(&mut self, acquire: impl FnOnce() -> T) -> T {
        let start = Instant::now();
        let start_cpu = self.thread_cpu();
        let result = acquire();
        self.surface_acquire = [start.elapsed().as_secs_f64() * 1000., self.thread_cpu() - start_cpu];
        result
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn backdrop(&self, frames: [u64; 2]) {
        self.recorded().backdrop_frames = frames;
    }
    pub fn encoded(&mut self, renderer: &mut WgpuRasterizer, encoder: &mut wgpu::CommandEncoder) {
        if !renderer.take_frame_stamped() {
            if let Some(index) = self.active.take() {
                self.slots[index].free.store(true, Ordering::Release);
            }
        } else if let Some(index) = self.active {
            let slot = &self.slots[index];
            encoder.write_timestamp(&slot.query, 1);
            encoder.resolve_query_set(&slot.query, 0..2, &slot.resolve, 0);
            encoder.copy_buffer_to_buffer(&slot.resolve, 0, &slot.readback, 0, 16);
        }
    }
    pub fn end(&mut self, renderer: &mut WgpuRasterizer, present: Option<(Arc<crate::frame_clock::FrameClock>, u64)>) {
        let end = self.render_start.elapsed().as_secs_f64() * 1000.;
        let end_cpu = self.thread_cpu() - self.render_cpu;
        let gpu = self.active.take();
        if let (Some(index), None) = (gpu, &present) {
            self.slots[index].free.store(true, Ordering::Release);
            renderer.take_frame_stamped();
        }
        let gpu = gpu.filter(|_| present.is_some());
        let present = present.filter(|_| self.detail);
        if let Some((clock, id)) = &present {
            let render_ms = self.platform.thread_cpu_ms.map(|_| self.render_cpu - self.start_cpu + end_cpu);
            clock.recorder().with(|recorder| recorder.render_cpu(*id, render_ms, gpu.is_some()));
        }
        if let Some(stats) = &self.stats {
            let stages = self.stages.get();
            let [compose, encode, submit, feedback] = stages.map(|s| s[0]);
            let mut stats = stats.lock().unwrap();
            stats.cpu_stages.push([
                self.id as f64,
                compose,
                encode - compose - self.surface_acquire[0],
                submit - encode,
                feedback - submit,
                end - feedback,
            ]);
            let [compose, encode, submit, feedback] = stages.map(|s| s[1]);
            stats.thread_cpu.push([
                self.id as f64,
                self.render_cpu - self.start_cpu + self.surface_acquire[1],
                compose,
                encode - compose - self.surface_acquire[1],
                submit - encode,
                feedback - submit,
                end_cpu - feedback,
            ]);
            stats.cpu.push([
                self.id as f64,
                self.render_start.duration_since(self.start).as_secs_f64() * 1000.0 + self.surface_acquire[0],
                end - self.surface_acquire[0],
                self.start.elapsed().as_secs_f64() * 1000.0,
                self.queued_ns as f64,
            ]);
        }
        if let Some(index) = gpu {
            self.read_gpu(renderer, index, present);
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn read_gpu(&self, renderer: &WgpuRasterizer, index: usize, present: Option<(Arc<crate::frame_clock::FrameClock>, u64)>) {
        let slot = &self.slots[index];
        let buffer = slot.readback.clone();
        let stats = self.stats.clone();
        let free = FreeSlot(slot.free.clone());
        let period = renderer.queue().get_timestamp_period() as f64;
        let id = self.id;
        renderer.map_read(&slot.readback, move |result:Result<(),wgpu::BufferAsyncError>| {
                let elapsed = result.is_ok().then(|| {
                    let bytes = buffer.get_mapped_range(..).unwrap();
                    let start = u64::from_le_bytes(bytes[..8].try_into().unwrap());
                    let end = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
                    drop(bytes);
                    buffer.unmap();
                    end.saturating_sub(start) as f64 * period / 1_000_000.0
                });
                if let (Some(stats), Some(elapsed)) = (stats, elapsed) {
                    stats.lock().unwrap().gpu.push([id as f64, elapsed]);
                }
                if let Some((clock, present)) = present {
                    clock.recorder().with(|recorder| recorder.gpu(present, elapsed));
                }
                drop(free);
            });
    }
    #[cfg(target_arch = "wasm32")]
    fn read_gpu(&self, _: &WgpuRasterizer, _: usize, _: Option<(Arc<crate::frame_clock::FrameClock>, u64)>) {}
    #[cfg(any(test, feature = "test-support"))]
    pub fn camera_feedback(&self, samples: Vec<crate::surface::CameraFeedbackSample>) {
        if !samples.is_empty() {
            let mut stats = self.recorded();
            for (id, matrix, artwork, chrome, queued_frames) in samples {
                stats.camera_views.push((id, matrix, artwork));
                stats.camera_publications.push((id, chrome, queued_frames));
            }
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn presented(&self, samples: Vec<[u64; 4]>) {
        if !samples.is_empty() {
            self.recorded().presented.extend(samples);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct FreeSlot(Arc<AtomicBool>);
#[cfg(not(target_arch = "wasm32"))]
impl Drop for FreeSlot {fn drop(&mut self) {self.0.store(true,Ordering::Release);}}
