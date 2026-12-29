use ctk_loop::RuntimeClock;
use layer_canvas_host::display_color::ViewColor;
use layer_canvas_host::frame_clock::FrameClock;
use layer_canvas_host::glass::ChromeState;
use layer_canvas_host::pacing::FrameFeedback;
use layer_canvas_host::platform::{CanvasPlatform, InkPresentation};
use layer_canvas_host::render_thread::{RenderWorker, WakeHost};
use layer_canvas_host::surface::{CanvasParent, CanvasSurface, Geometry, HdrOutput, LaunchCompletion, OutputScale};
use layer_core::SourceTarget;
use layer_render::{CanvasRenderer, FrameDemand, FramePacket, ViewState};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, mpsc};
use std::time::{Duration, Instant};

const QUIET_WINDOW_NS: u64 = 50_000_000;

fn monotonic_ns() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_nanos() as u64 + 1_000_000_000
}

fn process_budget_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

enum ClockMode {
    Live { origin_wall: Instant, origin_ns: u64 },
    Fixed(u64),
    Straddle { first_ns: u64, second_ns: u64, before_reads: usize, reads: usize },
    Gate {
        at_read: usize,
        reads: usize,
        now_ns: u64,
        entered: Option<mpsc::Sender<()>>,
        resume: Option<mpsc::Receiver<()>>,
    },
}

struct ClockState {
    mode: ClockMode,
    floor_ns: u64,
    straddle_reads: usize,
}

struct HookClock(Mutex<ClockState>);

impl HookClock {
    fn new() -> Arc<Self> {
        let now = monotonic_ns();
        Arc::new(Self(Mutex::new(ClockState {
            mode: ClockMode::Live { origin_wall: Instant::now(), origin_ns: now },
            floor_ns: now,
            straddle_reads: 0,
        })))
    }

    fn current_ns(&self) -> u64 {
        let state = self.0.lock().unwrap();
        match &state.mode {
            ClockMode::Live { origin_wall, origin_ns } => {
                origin_ns.saturating_add(origin_wall.elapsed().as_nanos() as u64).max(state.floor_ns)
            }
            ClockMode::Fixed(ns) | ClockMode::Gate { now_ns: ns, .. } => (*ns).max(state.floor_ns),
            ClockMode::Straddle { first_ns, second_ns, before_reads, reads } => {
                if *reads < *before_reads { *first_ns } else { *second_ns }.max(state.floor_ns)
            }
        }
    }

    fn freeze_at(&self, ns: u64) -> u64 {
        let mut state = self.0.lock().unwrap();
        let target = ns.max(state.floor_ns);
        state.floor_ns = target;
        state.mode = ClockMode::Fixed(target);
        target
    }

    fn live_from(&self, ns: u64) {
        let mut state = self.0.lock().unwrap();
        let target = ns.max(state.floor_ns);
        state.floor_ns = target;
        state.mode = ClockMode::Live { origin_wall: Instant::now(), origin_ns: target };
    }

    fn arm_straddle(&self, first_ns: u64, second_ns: u64, before_reads: usize) {
        let mut state = self.0.lock().unwrap();
        state.straddle_reads = 0;
        state.mode = ClockMode::Straddle {
            first_ns: first_ns.max(state.floor_ns),
            second_ns: second_ns.max(first_ns).max(state.floor_ns),
            before_reads,
            reads: 0,
        };
    }

    fn straddle_reads(&self) -> usize {
        self.0.lock().unwrap().straddle_reads
    }

    fn arm_gate(&self, at_read: usize, now_ns: u64) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (entered_tx, entered_rx) = mpsc::channel();
        let (resume_tx, resume_rx) = mpsc::channel();
        let mut state = self.0.lock().unwrap();
        let target = now_ns.max(state.floor_ns);
        state.floor_ns = target;
        state.mode = ClockMode::Gate {
            at_read,
            reads: 0,
            now_ns: target,
            entered: Some(entered_tx),
            resume: Some(resume_rx),
        };
        (entered_rx, resume_tx)
    }
}

impl RuntimeClock for HookClock {
    fn now_ns(&self) -> u64 {
        let mut state = self.0.lock().unwrap();
        let now = match &mut state.mode {
            ClockMode::Live { origin_wall, origin_ns } => {
                origin_ns.saturating_add(origin_wall.elapsed().as_nanos() as u64)
            }
            ClockMode::Fixed(ns) => *ns,
            ClockMode::Straddle { first_ns, second_ns, before_reads, reads } => {
                let (first, second, split) = (*first_ns, *second_ns, *before_reads);
                *reads += 1;
                let count = *reads;
                state.straddle_reads = count;
                if count <= split {
                    first
                } else {
                    state.mode = ClockMode::Live { origin_wall: Instant::now(), origin_ns: second };
                    second
                }
            }
            ClockMode::Gate { at_read, reads, now_ns, entered, resume } => {
                *reads += 1;
                let ns = *now_ns;
                if *reads == *at_read {
                    let pair = entered.take().zip(resume.take());
                    state.floor_ns = state.floor_ns.max(ns);
                    let result = state.floor_ns;
                    drop(state);
                    if let Some((tx, rx)) = pair {
                        let _ = tx.send(());
                        let _ = rx.recv_timeout(Duration::from_secs(10));
                    }
                    return result;
                }
                ns
            }
        };
        state.floor_ns = state.floor_ns.max(now);
        state.floor_ns
    }
}

fn test_platform() -> CanvasPlatform {
    CanvasPlatform {
        instance_descriptor: || {
            let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
            descriptor.backends = wgpu::Backends::PRIMARY;
            descriptor
        },
        hdr_color_space: (wgpu::SurfaceColorSpaces::PASS_THROUGH, wgpu::SurfaceColorSpace::PassThrough),
        presentation_refusal: |_| None,
        configure_surface: |_, _| {},
        swap_chain_addresses: |_| Vec::new(),
        monotonic_ns,
        thread_cpu_ms: Some(|| 0.),
        frames_in_flight: 2,
        release_after_gpu: false,
        ink: InkPresentation::Retained,
    }
}

struct OffscreenSurface {
    presented: mpsc::Sender<()>,
    initial: bool,
}

impl CanvasSurface for OffscreenSurface {
    fn offscreen_format(&self) -> Option<wgpu::TextureFormat> { Some(wgpu::TextureFormat::Rgba8UnormSrgb) }
    fn on_offscreen_present(&mut self, _: [u32; 2]) { let _ = self.presented.send(()); }
    fn compositor_gpu(&mut self) -> Result<Option<String>, String> { Ok(None) }
    fn target(&self) -> wgpu::SurfaceTargetUnsafe { unreachable!() }
    fn describe_hdr(&mut self) -> Result<Option<HdrOutput>, String> { Ok(None) }
    fn compositor_describes_wide_color(&mut self) -> Result<bool, String> { Ok(false) }
    fn describe_sdr(&mut self) -> Result<ViewColor, String> { Ok(ViewColor::Srgb) }
    fn dispatch(&mut self) -> Result<(), String> { Ok(()) }
    fn take_initial_commit(&mut self) -> bool { std::mem::take(&mut self.initial) }
    fn screen_color(&self) -> (u64, layer_color::screen::ScreenColor) { Default::default() }
    fn feedback_pending(&self) -> bool { false }
    fn watching_display(&self) -> bool { false }
    fn set_clock(&mut self, _: Arc<FrameClock>) {}
    fn has_viewport(&self) -> bool { true }
    fn geometry(&mut self, _: Geometry) -> bool { false }
    fn initial_commit(&self) {}
    fn launch_frame(&self, completion: Arc<LaunchCompletion>) {
        completion.gpu_completed();
        completion.parent_committed();
    }
    fn feedback(&mut self, _: u64, _: FrameFeedback) {}
    fn set_viewport_crop(&mut self, _: [u32; 2], _: OutputScale) {}
}

struct OffscreenParent(mpsc::Sender<()>);

impl CanvasParent for OffscreenParent {
    fn create_surface(&self, _: Arc<FrameClock>) -> Result<Box<dyn CanvasSurface>, String> {
        Ok(Box::new(OffscreenSurface { presented: self.0.clone(), initial: true }))
    }
}

struct SignalWake {
    woke: mpsc::Sender<()>,
    local: mpsc::Sender<Box<dyn FnOnce() + Send>>,
}

impl WakeHost for SignalWake {
    fn wake_canvas(&self) { let _ = self.woke.send(()); }
    fn chrome_ready(&self, _: u64) { let _ = self.woke.send(()); }
    fn brush_stamp(&self, _: u64) { let _ = self.woke.send(()); }
    fn schedule_local(&self, work: Box<dyn FnOnce() + Send>) { let _ = self.local.send(work); }
}

struct QuietOutlineHarness {
    _serial: MutexGuard<'static, ()>,
    worker: RenderWorker,
    document: layer_core::Document,
    extent: [u32; 2],
    view: ViewState,
    clock: Arc<HookClock>,
    presented_rx: mpsc::Receiver<()>,
    woke_rx: mpsc::Receiver<()>,
    local_rx: mpsc::Receiver<Box<dyn FnOnce() + Send>>,
}

impl QuietOutlineHarness {
    fn start(extent: [u32; 2]) -> Self {
        let serial = process_budget_lock();
        let mut document = layer_core::Document::new(
            layer_core::authored::PortableId::random(),
            extent[0],
            extent[1],
            layer_core::DocumentNames { paint: "Photo".into(), paper: "Paper".into() },
        );
        let SourceTarget::Paint(handle) = document.working.target.unwrap() else { unreachable!() };
        let half = extent[0] / 2;
        document.artwork.paint.get_mut(handle).unwrap().base = Some(layer_core::authored::PaintBase::new(
            layer_core::color::source::rgba8_source(extent, move |x, y| {
                if (x + y) % 97 == 0 { [20, 20, 20, 255] }
                else if x < half { [200, 40, 40, 255] }
                else { [40, 40, 200, 255] }
            }).into(),
        ));
        let color = document.composition().color;
        let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let (presented_tx, presented_rx) = mpsc::channel();
        let (woke_tx, woke_rx) = mpsc::channel();
        let (local_tx, local_rx) = mpsc::channel();
        let clock = HookClock::new();
        let platform = test_platform();
        let mut worker = RenderWorker::new_with_host(
            &ctk_loop::ThreadLoopHost::with_condvars(clock.clone()),
            ctk_loop::LoopStage(0),
            platform,
            OffscreenParent(presented_tx),
            None,
            Arc::new(SignalWake { woke: woke_tx, local: local_tx }),
            color,
            localization,
            None,
            None,
        ).unwrap();
        worker.geometry = Some(Geometry { epoch: 0, position: [0, 0], scale: OutputScale::ONE, corner_radius: 0. });
        let view = ViewState { width_px: extent[0], height_px: extent[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
        let deadline = Instant::now() + Duration::from_secs(30);
        while !worker.ready().unwrap() {
            assert!(woke_rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).is_ok());
        }
        let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        worker.prepare_startup(document.clone(), brush.clone(), false).unwrap();
        while !worker.paint_ready(&document, &brush, false) {
            let _ = worker.ready().unwrap();
            let _ = woke_rx.recv_timeout(Duration::from_millis(10));
        }
        let mut harness = Self { _serial: serial, worker, document, extent, view, clock, presented_rx, woke_rx, local_rx };
        harness.submit_doc(true);
        let status = harness.worker.chrome_status().clone();
        while !matches!(status.state(), ChromeState::Ready(_)) {
            assert!(Instant::now() < deadline, "worker did not reach ChromeState::Ready");
            let _ = harness.worker.ready().unwrap();
            if harness.worker.frames_drawn() && harness.worker.can_submit() && harness.worker.next_frame() == FrameDemand::Work {
                harness.submit_doc(false);
            }
            let _ = harness.woke_rx.recv_timeout(Duration::from_millis(10));
            while harness.woke_rx.try_recv().is_ok() {}
        }
        harness.worker.start_chrome(0).unwrap();
        assert!(harness.presented_rx.recv_timeout(Duration::from_secs(15)).is_ok());
        harness.settle_frames(deadline);
        while harness.presented_rx.try_recv().is_ok() {}
        while harness.woke_rx.try_recv().is_ok() {}
        let weights = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/models/selection.bin"),
        ).unwrap();
        harness.worker.load_object_weights(weights.into()).unwrap();
        harness
    }

    fn settle_frames(&mut self, deadline: Instant) {
        while !(self.worker.frames_idle() && self.worker.next_frame() != FrameDemand::Work) {
            assert!(Instant::now() < deadline, "document did not settle");
            let _ = self.worker.ready().unwrap();
            if self.worker.frames_drawn() && self.worker.can_submit() && self.worker.next_frame() == FrameDemand::Work {
                self.submit_doc(false);
            }
            let _ = self.woke_rx.recv_timeout(Duration::from_millis(10));
            while self.woke_rx.try_recv().is_ok() {}
        }
    }

    fn submit_doc(&mut self, reset: bool) {
        self.worker.submit(FramePacket {
            time_seconds: 0.,
            view: self.view,
            document_extent: self.extent,
            scene: self.document.scene(),
            inspect_mask: None,
            selection_overlays: None,
            dabs: &[],
            dab_batches: &[],
            restore_rasters: &[],
            stamp_publication: None,
            reset_layers: reset,
            commit_rasters: true,
            composite_all: reset,
            blend_space: Default::default(),
        }).unwrap();
    }

    fn wish_region(&self, region: [u32; 4], paused: bool) -> layer_render::OutlineMapWish {
        layer_render::OutlineMapWish {
            source: layer_render::RegionSource::Scene {
                snapshot: self.document.snapshot(),
                scope: layer_core::SceneScope::All,
            },
            region,
            paused,
        }
    }

    fn wish(&self, paused: bool) -> layer_render::OutlineMapWish {
        self.wish_region([0, 0, self.extent[0], self.extent[1]], paused)
    }

    fn collect_outline_map(&mut self, timeout: Duration) -> (layer_render::OutlineMap, usize) {
        let deadline = Instant::now() + timeout;
        let mut canvas_frames = 0usize;
        loop {
            assert!(Instant::now() < deadline, "quiet outline map timed out (canvas_frames={canvas_frames})");
            let _ = self.worker.ready().unwrap();
            let demand = self.worker.next_frame();
            if demand == FrameDemand::Work {
                if let Some(map) = self.worker.take_outline_map() {
                    return (map, canvas_frames);
                }
                if self.worker.can_submit() {
                    canvas_frames += 1;
                    self.submit_doc(false);
                    continue;
                }
            }
            let _ = self.woke_rx.recv_timeout(Duration::from_millis(50));
            while self.woke_rx.try_recv().is_ok() {}
        }
    }

    fn wait_reserved(&self, want_nonzero: bool, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        while (layer_core::MemoryBudget::process().snapshot().reserved_bytes != 0) != want_nonzero {
            assert!(
                Instant::now() < deadline,
                "expected reserved_bytes nonzero={want_nonzero}, got {}",
                layer_core::MemoryBudget::process().snapshot().reserved_bytes
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn warm_outline_shaders(&mut self) {
        let warm = self.wish_region([0, 0, self.extent[0].min(64), self.extent[1].min(64)], false);
        self.worker.prepare_outline_map(Some(&warm));
        let _ = self.collect_outline_map(Duration::from_secs(120));
        self.worker.prepare_outline_map(None);
        self.wait_reserved(false, Duration::from_secs(10));
        self.settle_frames(Instant::now() + Duration::from_secs(15));
    }

    fn stop(mut self) {
        self.retire_worker();
    }

    fn retire_worker(&mut self) {
        if self.worker.is_retired() {
            return;
        }
        self.clock.live_from(self.clock.current_ns());
        let retirement = self.worker.stop();
        let deadline = Instant::now() + Duration::from_secs(15);
        while !retirement.is_complete() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let Ok(task) = self.local_rx.recv_timeout(remaining) else { break; };
            task();
        }
        if !std::thread::panicking() {
            assert!(retirement.is_complete(), "worker did not retire cleanly");
            self.wait_reserved(false, Duration::from_secs(10));
        }
    }
}

impl Drop for QuietOutlineHarness {
    fn drop(&mut self) {
        self.retire_worker();
    }
}

#[test]
fn quiet_outline_map_finishes_at_rest_with_few_canvas_frames() {
    let mut harness = QuietOutlineHarness::start([64, 64]);
    let wish = harness.wish(false);
    harness.worker.prepare_outline_map(Some(&wish));

    let (map, canvas_frames) = harness.collect_outline_map(Duration::from_secs(120));
    assert!(map.map.covers_region([0, 0, 64, 64]));
    assert!(
        canvas_frames <= 2,
        "at rest the outline map must finish without asking for per-step canvas frames, asked for {canvas_frames}"
    );
    harness.stop();
}

#[test]
fn straddling_quiet_deadline_runs_without_external_wake() {
    let mut harness = QuietOutlineHarness::start([64, 64]);
    harness.warm_outline_shaders();

    let base = harness.clock.freeze_at(harness.clock.current_ns() + 100_000_000);
    harness.view.document_to_surface[4] = 1.;
    harness.submit_doc(false);
    assert!(harness.presented_rx.recv_timeout(Duration::from_secs(15)).is_ok());
    harness.settle_frames(Instant::now() + Duration::from_secs(15));
    while harness.woke_rx.try_recv().is_ok() {}

    harness.clock.arm_straddle(base + QUIET_WINDOW_NS - 10_000, base + QUIET_WINDOW_NS + 10_000, 2);
    let wish = harness.wish(false);
    harness.worker.prepare_outline_map(Some(&wish));

    let (map, canvas_frames) = harness.collect_outline_map(Duration::from_secs(5));
    assert!(harness.clock.straddle_reads() >= 3);
    assert!(map.map.covers_region([0, 0, 64, 64]));
    assert!(canvas_frames <= 2, "straddling quiet map asked for {canvas_frames} frames");
    harness.stop();
}

#[test]
fn look_finishes_between_frames_before_the_canvas_is_quiet() {
    let mut harness = QuietOutlineHarness::start([512, 512]);
    harness.clock.freeze_at(harness.clock.current_ns() + 100_000_000);
    harness.view.document_to_surface[4] = 1.;
    harness.submit_doc(false);
    assert!(harness.presented_rx.recv_timeout(Duration::from_secs(15)).is_ok());
    harness.settle_frames(Instant::now() + Duration::from_secs(15));

    harness.worker.warm_looks();
    let wish = harness.wish(false);
    harness.worker.prepare_look(Some(&layer_render::LookRequest {
        id: 1,
        stroke: 1,
        source: wish.source,
        region: [0, 0, 512, 512],
        side: 256,
        points: Arc::from([layer_render::SnapPoint { x: 128., y: 256., adding: true }]),
        marks: Arc::from([]),
        previous: None,
    }));
    let deadline = Instant::now() + Duration::from_secs(120);
    let look = loop {
        assert!(Instant::now() < deadline, "the look waited for a drawn frame or a quiet canvas");
        let _ = harness.worker.ready().unwrap();
        if let Some(look) = harness.worker.take_look() { break look; }
        let _ = harness.woke_rx.recv_timeout(Duration::from_millis(20));
    };
    assert_eq!(look.id, 1);
    assert!(look.guesses.is_some());
    harness.stop();
}

#[test]
fn pausing_outline_map_stops_quiet_steps_and_resuming_finishes() {
    let mut harness = QuietOutlineHarness::start([512, 512]);
    harness.warm_outline_shaders();
    let wish = harness.wish(false);
    let paused = harness.wish(true);
    harness.worker.prepare_outline_map(Some(&wish));
    harness.wait_reserved(true, Duration::from_secs(30));

    harness.worker.prepare_outline_map(Some(&paused));
    let _ = harness.worker.ready().unwrap();
    while harness.woke_rx.try_recv().is_ok() {}
    assert!(harness.worker.take_outline_map().is_none(), "paused outline map must not finish");
    assert_eq!(harness.worker.next_frame(), FrameDemand::Wait);
    assert!(
        harness.woke_rx.recv_timeout(Duration::from_millis(200)).is_err(),
        "paused outline map must not wake or advance while at rest"
    );
    let _ = harness.worker.ready().unwrap();
    assert!(harness.worker.take_outline_map().is_none());

    harness.worker.prepare_outline_map(Some(&wish));
    let (map, canvas_frames) = harness.collect_outline_map(Duration::from_secs(120));
    assert!(map.map.covers_region([0, 0, 512, 512]));
    assert!(canvas_frames <= 2, "resumed map should finish quietly, asked for {canvas_frames} frames");
    harness.stop();
}

#[test]
fn canvas_frames_during_quiet_outline_map_still_get_their_turn_first() {
    let mut harness = QuietOutlineHarness::start([512, 512]);
    harness.warm_outline_shaders();
    let wish = harness.wish(false);
    harness.worker.prepare_outline_map(Some(&wish));
    harness.wait_reserved(true, Duration::from_secs(30));

    for i in 0..3usize {
        while !harness.worker.can_submit() {
            let _ = harness.woke_rx.recv_timeout(Duration::from_millis(20));
            let _ = harness.worker.ready().unwrap();
        }
        harness.view.document_to_surface[4] = (i + 1) as f32;
        harness.submit_doc(false);
        assert!(
            harness.presented_rx.recv_timeout(Duration::from_secs(10)).is_ok(),
            "canvas frame {i} must present promptly while outline map runs quietly"
        );
    }

    let (map, extra_frames) = harness.collect_outline_map(Duration::from_secs(120));
    assert!(map.map.covers_region([0, 0, 512, 512]));
    assert!(extra_frames <= 2, "expected quiet completion after interactive frames, asked for {extra_frames}");
    harness.stop();
}

#[test]
fn eighth_command_boundary_handles_waiting_command_before_prefetch() {
    let mut harness = QuietOutlineHarness::start([128, 128]);
    harness.warm_outline_shaders();
    let quiet_ns = harness.clock.freeze_at(harness.clock.current_ns() + 100_000_000);

    let (entered, resume) = harness.clock.arm_gate(1, quiet_ns);
    harness.worker.set_reduced_motion(true);
    assert!(entered.recv_timeout(Duration::from_secs(10)).is_ok(), "worker did not enter gate");

    let wish = harness.wish(false);
    let paused = harness.wish(true);
    harness.worker.prepare_outline_map(Some(&wish));
    for step in 0..7usize {
        harness.worker.set_reduced_motion(step % 2 == 1);
    }
    harness.worker.request_color_sample(layer_render::ColorSampleRequest {
        request_id: 1,
        source: layer_render::ColorSampleSource::Composite,
        position: [16, 16],
        area: layer_render::ColorSampleArea::Point,
    }).unwrap();
    harness.worker.prepare_outline_map(Some(&paused));
    resume.send(()).unwrap();

    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        assert!(Instant::now() < deadline, "color sample behind eighth command did not arrive");
        let _ = harness.worker.ready().unwrap();
        if let Some(sample) = harness.worker.take_color_sample() {
            sample.unwrap();
            break;
        }
        let _ = harness.woke_rx.recv_timeout(Duration::from_millis(20));
    }
    assert_eq!(
        layer_core::MemoryBudget::process().snapshot().reserved_bytes,
        0,
        "after eight commands, queued foreground commands and pause must run ahead of optional prefetch"
    );
    assert!(harness.worker.take_outline_map().is_none());

    harness.clock.live_from(quiet_ns);
    harness.worker.prepare_outline_map(Some(&wish));
    let (map, canvas_frames) = harness.collect_outline_map(Duration::from_secs(120));
    assert!(map.map.covers_region([0, 0, 128, 128]));
    assert!(canvas_frames <= 2);
    harness.stop();
}

#[test]
fn pause_arriving_during_thumbnail_batch_stops_prefetch_before_next_piece() {
    let mut harness = QuietOutlineHarness::start([256, 256]);
    harness.warm_outline_shaders();
    let target = layer_render::ThumbnailTarget::Source(harness.document.working.target.unwrap());
    let quiet_ns = harness.clock.freeze_at(harness.clock.current_ns() + 100_000_000);

    let (entered1, resume1) = harness.clock.arm_gate(3, quiet_ns);
    harness.worker.set_reduced_motion(true);
    assert!(entered1.recv_timeout(Duration::from_secs(10)).is_ok(), "worker did not enter initial gate");

    let wish = harness.wish(false);
    let paused = harness.wish(true);
    let (entered2, resume2) = harness.clock.arm_gate(3, quiet_ns);
    harness.worker.request_thumbnail(1, target).unwrap();
    harness.worker.prepare_outline_map(Some(&wish));
    resume1.send(()).unwrap();

    assert!(entered2.recv_timeout(Duration::from_secs(15)).is_ok(), "worker did not enter thumbnail report_frame gate");
    assert_eq!(
        layer_core::MemoryBudget::process().snapshot().reserved_bytes,
        0,
        "thumbnail gate must pause before step_object_prefetch runs"
    );
    harness.worker.request_color_sample(layer_render::ColorSampleRequest {
        request_id: 1,
        source: layer_render::ColorSampleSource::Composite,
        position: [16, 16],
        area: layer_render::ColorSampleArea::Point,
    }).unwrap();
    harness.worker.prepare_outline_map(Some(&paused));
    resume2.send(()).unwrap();

    let deadline = Instant::now() + Duration::from_secs(15);
    let (mut got_thumb, mut got_color) = (false, false);
    while !(got_thumb && got_color) {
        assert!(Instant::now() < deadline, "thumbnail={got_thumb} color={got_color} did not finish");
        let _ = harness.worker.ready().unwrap();
        if let Some(thumb) = harness.worker.take_thumbnail() {
            thumb.unwrap();
            got_thumb = true;
        }
        if let Some(sample) = harness.worker.take_color_sample() {
            sample.unwrap();
            got_color = true;
        }
        let _ = harness.woke_rx.recv_timeout(Duration::from_millis(20));
    }
    assert_eq!(
        layer_core::MemoryBudget::process().snapshot().reserved_bytes,
        0,
        "a pause arriving during thumbnail preparation must take effect before optional prefetch submits"
    );
    assert!(harness.worker.take_outline_map().is_none());

    harness.clock.live_from(quiet_ns);
    harness.worker.prepare_outline_map(Some(&wish));
    let (map, canvas_frames) = harness.collect_outline_map(Duration::from_secs(120));
    assert!(map.map.covers_region([0, 0, 256, 256]));
    assert!(canvas_frames <= 2);
    harness.stop();
}
