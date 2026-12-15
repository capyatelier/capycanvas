use std::sync::Arc;
use std::time::{Duration, Instant};

use layer_ui::{
    CommandId, ContactPhase, Localizer, Platform, PreparedWorkspace, UiAction, UiChange,
    UiLanguage, UiSession, UiSnapshot, WorkspaceCapture, WorkspacePreset, regions,
};
use layer_ui_app::{
    WorkspaceHost, measure_header_action, measure_panel_batch,
};
use layer_ui_kit::color_shaders::register_capy_render_nodes;
use layer_ui_driver::bench_scenes::{g0_benchmark_scene, l1_benchmark_scene};
use ctk_render::{BackdropBinding, CompositorDriver, SurfaceColorSpace, UiRenderer};
use ctk_scene::{Rect, SceneTransaction};
use layer_ui_app::SliderId;

#[derive(Default)]
struct DummyRenderer;

impl layer_render::CanvasRenderer for DummyRenderer {
    type Error = std::io::Error;

    fn wet_status(&mut self) -> layer_render::WetStatus {
        Default::default()
    }

    fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}

    fn set_display_rate(&mut self, _: u32) {}

    fn resize_surface(&mut self, _width: u32, _height: u32) -> Result<(), Self::Error> {
        Ok(())
    }

    fn prepare_asset(
        &mut self,
        _asset: &layer_core::AssetId,
        _image: layer_render::HostImage<'_>,
    ) -> Result<(), Self::Error> {
        Ok(())
    }

    fn release_asset(&mut self, _asset: &layer_core::AssetId) {}

    fn submit(&mut self, _packet: layer_render::FramePacket<'_>) -> Result<(), Self::Error> {
        Ok(())
    }
}

struct L1eBenchState {
    host: WorkspaceHost,
    active_layer_id: u64,
    active_panel_rect: Rect,
}

impl L1eBenchState {
    fn new(logical_vp: [f32; 2], scale: f32) -> Self {
        let mut session = UiSession::blank_localized(
            DummyRenderer,
            [logical_vp[0].round() as u32, logical_vp[1].round() as u32],
            Platform::Gtk,
            Localizer::shared(UiLanguage::English),
        )
        .expect("blank localized session");
        let layout = WorkspacePreset::initial(Platform::Gtk, false).layout(Platform::Gtk);
        let capture = WorkspaceCapture::from_template(&layout).expect("workspace capture");
        let prepared = PreparedWorkspace::new(capture).expect("prepared workspace");
        let _ = session.adopt_workspace(prepared).expect("adopt workspace");
        let _ = session.finish_workspace_startup();

        for _ in 0..12 {
            let _ = session.dispatch(UiAction::Invoke {
                command: CommandId::AddLayer,
            });
        }

        let change0 = UiChange {
            revision: session.state().revision,
            regions: regions::ALL,
            ..Default::default()
        };
        let snap0 = UiSnapshot::from_state(session.state(), change0, 0)
            .publish_session(&mut session, change0, 1);
        let _ = session.dispatch(measure_header_action(&snap0, logical_vp[0]));
        let measurements = measure_panel_batch(&snap0, logical_vp, scale, true, 1);
        let _ = session.dispatch(UiAction::MeasurePanels { measurements });

        let change1 = UiChange {
            revision: session.state().revision,
            regions: regions::ALL,
            ..Default::default()
        };
        let snap1 = Arc::new(snap0.publish_session(&mut session, change1, 2));
        let active_layer_id = snap1
            .document
            .layers
            .first()
            .map(|l| l.id)
            .unwrap_or(1);

        let mut host = WorkspaceHost::new();
        host.update_snapshot(snap1, 0);
        let initial = host.build_scene(logical_vp, scale, Some(true), 0);
        let vp_area = (logical_vp[0] * logical_vp[1]).max(1.0);
        let target_area = vp_area * 0.25;
        let active_panel_rect = initial
            .scene
            .display_list
            .commands
            .iter()
            .filter_map(|cmd| match cmd {
                ctk_scene::DrawCmd::GlassPanel { .. } => Some(cmd.world_bounds(&initial.scene.transforms)),
                _ => None,
            })
            .filter(|r| r.y > 50.0 && r.width > 120.0 && r.height > 120.0)
            .min_by(|a, b| {
                let da = (a.width * a.height - target_area).abs();
                let db = (b.width * b.height - target_area).abs();
                da.total_cmp(&db)
            })
            .unwrap_or_else(|| {
                Rect::new(
                    logical_vp[0] * 0.62,
                    90.0,
                    logical_vp[0] * 0.36,
                    (logical_vp[1] - 100.0).min(logical_vp[1] * 0.55),
                )
            });

        Self {
            host,
            active_layer_id,
            active_panel_rect,
        }
    }

    fn build(&mut self, logical_vp: [f32; 2], scale: f32, frame: u32) -> SceneTransaction {
        let opacity = 0.25 + 0.70 * ((frame as f32 * 0.21).sin() * 0.5 + 0.5);
        self.host.set_slider_value(
            &SliderId::LayerOpacity(self.active_layer_id),
            opacity,
            ContactPhase::Move,
            &mut Default::default(),
        );
        self.host
            .build_scene(logical_vp, scale, Some(true), u64::from(frame) * 8_333_333)
            .scene
    }
}

struct Args {
    scene: String,
    width: u32,
    height: u32,
    scale: f32,
    canvas_mp: u32,
    frames: u32,
}

impl Default for Args {
    fn default() -> Self {
        Self {
            scene: "g0".to_string(),
            width: 1440,
            height: 2200,
            scale: 2.0,
            canvas_mp: 24,
            frames: 120,
        }
    }
}

fn parse_args() -> Args {
    let mut args = Args::default();
    for arg in std::env::args().skip(1) {
        if let Some(v) = arg.strip_prefix("--scene=") {
            args.scene = v.to_string();
        } else if let Some(v) = arg.strip_prefix("--width=") {
            if let Ok(n) = v.parse() {
                args.width = n;
            }
        } else if let Some(v) = arg.strip_prefix("--height=") {
            if let Ok(n) = v.parse() {
                args.height = n;
            }
        } else if let Some(v) = arg.strip_prefix("--scale=") {
            if let Ok(n) = v.parse() {
                args.scale = n;
            }
        } else if let Some(v) = arg.strip_prefix("--canvas-mp=") {
            if let Ok(n) = v.parse() {
                args.canvas_mp = n;
            }
        } else if let Some(v) = arg.strip_prefix("--frames=") && let Ok(n) = v.parse() {
            args.frames = n;
        }
    }
    args
}

fn canvas_dimensions(mp: u32) -> [u32; 2] {
    match mp {
        24 => [6000, 4000],
        12 => [4000, 3000],
        _ => {
            let pixels = f64::from(mp.max(1)) * 1_000_000.0;
            let h = ((pixels * (2.0 / 3.0)).sqrt().round() as u32)
                .next_multiple_of(16)
                .max(256);
            let w = (((h as f64) * 1.5).round() as u32)
                .next_multiple_of(16)
                .max(256);
            [w, h]
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn thread_cpu_ns() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    if rc == 0 {
        (ts.tv_sec as u64)
            .saturating_mul(1_000_000_000)
            .saturating_add(ts.tv_nsec as u64)
    } else {
        0
    }
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn thread_cpu_ns() -> u64 {
    0
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn vm_rss_mib() -> f64 {
    let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
        return 0.0;
    };
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let kb: f64 = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0.0);
            return kb / 1024.0;
        }
    }
    0.0
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn vm_rss_mib() -> f64 {
    0.0
}

#[cfg(target_os = "android")]
fn read_gpu_freq_khz() -> Option<u64> {
    for path in [
        "/sys/class/devfreq/13000000.mali/cur_freq",
        "/sys/class/kgsl/kgsl-3d0/devfreq/cur_freq",
        "/sys/class/kgsl/kgsl-3d0/gpuclk",
    ] {
        if let Ok(raw) = std::fs::read_to_string(path) {
            if let Ok(v) = raw.trim().parse::<u64>() {
                return Some(if v > 10_000_000 { v / 1000 } else { v });
            }
        }
    }
    None
}

#[cfg(not(target_os = "android"))]
fn read_gpu_freq_khz() -> Option<u64> {
    None
}

fn stats_ms(samples_ns: &[u64]) -> (f64, f64, f64) {
    if samples_ns.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    let mut sorted = samples_ns.to_vec();
    sorted.sort_unstable();
    let mean = sorted.iter().map(|&v| v as f64).sum::<f64>() / sorted.len() as f64 / 1_000_000.0;
    let p50 = sorted[sorted.len() / 2] as f64 / 1_000_000.0;
    let p95 = sorted[((sorted.len() - 1) * 95) / 100] as f64 / 1_000_000.0;
    (mean, p50, p95)
}

fn main() {
    let args = parse_args();
    let extent = [args.width.max(64), args.height.max(64)];
    let logical_vp = [
        extent[0] as f32 / args.scale.max(0.5),
        extent[1] as f32 / args.scale.max(0.5),
    ];

    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))
    .expect("hardware GPU adapter required");
    let info = adapter.get_info();
    let req_features = adapter.features()
        & (wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("ui_bench device"),
        required_features: req_features,
        required_limits: adapter.limits(),
        memory_hints: Default::default(),
        trace: Default::default(),
        experimental_features: Default::default(),
    }))
    .expect("device creation failed");

    let [canvas_w, canvas_h] = canvas_dimensions(args.canvas_mp);
    let canvas_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("bench canvas texture"),
        size: wgpu::Extent3d {
            width: canvas_w,
            height: canvas_h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let canvas_view = canvas_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let blur_size = [extent[0].div_ceil(4).max(1), extent[1].div_ceil(4).max(1)];
    let backdrop_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("bench quarter-res blurred backdrop"),
        size: wgpu::Extent3d {
            width: blur_size[0],
            height: blur_size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let mut blur_pixels = vec![0u8; (blur_size[0] * blur_size[1] * 4) as usize];
    for y in 0..blur_size[1] {
        for x in 0..blur_size[0] {
            let i = ((y * blur_size[0] + x) * 4) as usize;
            blur_pixels[i] = ((x * 220) / blur_size[0].max(1) + 20) as u8;
            blur_pixels[i + 1] = ((y * 200) / blur_size[1].max(1) + 30) as u8;
            blur_pixels[i + 2] = 165;
            blur_pixels[i + 3] = 255;
        }
    }
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &backdrop_tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &blur_pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(blur_size[0] * 4),
            rows_per_image: Some(blur_size[1]),
        },
        wgpu::Extent3d {
            width: blur_size[0],
            height: blur_size[1],
            depth_or_array_layers: 1,
        },
    );
    let backdrop_view = backdrop_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let ui_target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("bench ui target"),
        size: wgpu::Extent3d {
            width: extent[0],
            height: extent[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let ui_view = ui_target.create_view(&wgpu::TextureViewDescriptor::default());

    {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("commit canvas VRAM"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &canvas_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 0.12,
                        g: 0.13,
                        b: 0.15,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        drop(_pass);
        queue.submit(Some(encoder.finish()));
    }

    let mut renderer = UiRenderer::new(
        &device,
        &queue,
        wgpu::TextureFormat::Rgba8Unorm,
        SurfaceColorSpace::Srgb,
        None,
    );
    let compile_ms = renderer.compile_ms();
    register_capy_render_nodes(&mut renderer);
    let prewarm = renderer.prewarm_pipelines(&device);
    std::thread::spawn(move || prewarm.run());
    let mut driver = CompositorDriver::new(&device, &queue, renderer);
    let backdrop = BackdropBinding::new(
        &backdrop_view,
        blur_size,
        BackdropBinding::IDENTITY_REPROJECTION,
        ctk_render::BackdropSampleSpace::Srgb,
    );

    let mut l1e_state = (args.scene == "l1e").then(|| L1eBenchState::new(logical_vp, args.scale));
    let l1e_active_band = l1e_state
        .as_ref()
        .map(|s| s.active_panel_rect)
        .unwrap_or_else(|| Rect::new(0.0, 0.0, logical_vp[0] * 0.25, logical_vp[1]));
    let mut build_scene = |frame: u32, offset: [f32; 2]| {
        if let Some(state) = l1e_state.as_mut() {
            state.build(logical_vp, args.scale, frame)
        } else if args.scene == "l1" {
            l1_benchmark_scene(logical_vp, args.scale, true, offset).scene
        } else {
            g0_benchmark_scene(logical_vp, args.scale, true, offset).scene
        }
    };

    let mut warmup_scene = build_scene(0, [0.0, 0.0]);
    let draw_cmds = warmup_scene.display_list.commands.len();
    warmup_scene.full_redraw = true;
    let warm_start = Instant::now();
    let mut warm_frames = 0u32;
    while warm_frames < 24 || warm_start.elapsed() < Duration::from_millis(250) {
        driver.render(
            &device,
            &queue,
            &ui_view,
            extent,
            0,
            Some(backdrop),
            Some(&warmup_scene),
        );
        warm_frames += 1;
        if warm_frames.is_multiple_of(8) {
            let _ = device.poll(wgpu::PollType::Poll);
        }
    }
    let _ = device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: Some(Duration::from_secs(10)),
    });
    let _ = driver.take_gpu_timings(&device);

    let mut full_wall_ns = Vec::with_capacity(args.frames as usize);
    let mut full_cpu_ns = Vec::with_capacity(args.frames as usize);
    let mut full_ui_build_ns = Vec::with_capacity(args.frames as usize);
    let mut full_allocs = 0u64;

    for frame in 0..args.frames {
        let phase = (frame as f32 * 0.25).sin();
        let offset = [phase * 18.0, (frame as f32 * 0.17).cos() * 10.0];
        let b0 = thread_cpu_ns();
        let mut scene = build_scene(frame + 1, offset);
        let b1 = thread_cpu_ns();
        full_ui_build_ns.push(b1.saturating_sub(b0));
        scene.full_redraw = true;

        let t0 = Instant::now();
        let c0 = thread_cpu_ns();
        let profile = driver.render(
            &device,
            &queue,
            &ui_view,
            extent,
            0,
            Some(backdrop),
            Some(&scene),
        );
        let c1 = thread_cpu_ns();
        full_wall_ns.push(t0.elapsed().as_nanos() as u64);
        full_cpu_ns.push(c1.saturating_sub(c0));
        full_allocs += profile.alloc_count;
        if frame % 4 == 3 {
            let _ = device.poll(wgpu::PollType::Poll);
        }
    }
    let full_freq_khz = read_gpu_freq_khz();
    let _ = device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: Some(Duration::from_secs(10)),
    });
    let full_gpu_ns = driver.take_gpu_timings(&device);

    let mut inc_wall_ns = Vec::with_capacity(args.frames as usize);
    let mut inc_cpu_ns = Vec::with_capacity(args.frames as usize);
    let mut inc_ui_build_ns = Vec::with_capacity(args.frames as usize);
    let mut inc_damage_sum = 0u64;
    let mut inc_allocs = 0u64;

    let is_l1e = args.scene == "l1e";
    let mut prev_dirty = warmup_scene
        .dirty_rects
        .first()
        .copied()
        .unwrap_or(l1e_active_band);
    let panel_base = prev_dirty;
    let extra_h = (logical_vp[1] * 0.46).min(logical_vp[1] - panel_base.y);
    let active_band = if is_l1e {
        l1e_active_band
    } else {
        Rect::new(
            panel_base.x,
            panel_base.y,
            panel_base.width.min(logical_vp[0] * 0.38),
            extra_h.max(panel_base.height),
        )
    };
    for frame in 0..args.frames {
        let phase = (frame as f32 * 0.25).sin();
        let offset = [phase * 12.0, (frame as f32 * 0.17).cos() * 8.0];
        let b0 = thread_cpu_ns();
        let mut scene = build_scene(frame + args.frames + 1, offset);
        let b1 = thread_cpu_ns();
        inc_ui_build_ns.push(b1.saturating_sub(b0));
        if is_l1e {
            scene.dirty_rects = vec![active_band];
        } else {
            let panel_dirty = scene.dirty_rects.first().copied().unwrap_or(active_band);
            let combined = active_band.union(panel_dirty).union(prev_dirty);
            prev_dirty = panel_dirty;
            scene.dirty_rects = vec![combined];
        }
        scene.full_redraw = false;

        let t0 = Instant::now();
        let c0 = thread_cpu_ns();
        let profile = driver.render(
            &device,
            &queue,
            &ui_view,
            extent,
            2,
            Some(backdrop),
            Some(&scene),
        );
        let c1 = thread_cpu_ns();
        inc_wall_ns.push(t0.elapsed().as_nanos() as u64);
        inc_cpu_ns.push(c1.saturating_sub(c0));
        inc_damage_sum += profile.damage_px;
        inc_allocs += profile.alloc_count;
        if frame % 4 == 3 {
            let _ = device.poll(wgpu::PollType::Poll);
        }
    }
    let inc_freq_khz = read_gpu_freq_khz();
    let _ = device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: Some(Duration::from_secs(10)),
    });
    let inc_gpu_ns = driver.take_gpu_timings(&device);

    let viewport_px = u64::from(extent[0]) * u64::from(extent[1]);
    let inc_damage_pct = if viewport_px > 0 && args.frames > 0 {
        (inc_damage_sum as f64 / f64::from(args.frames)) / viewport_px as f64 * 100.0
    } else {
        0.0
    };

    let (inc_gpu_mean, inc_gpu_p50, inc_gpu_p95) = stats_ms(&inc_gpu_ns);
    let (inc_cpu_mean, inc_cpu_p50, inc_cpu_p95) = stats_ms(&inc_cpu_ns);
    let (inc_ui_mean, inc_ui_p50, inc_ui_p95) = stats_ms(&inc_ui_build_ns);
    let (inc_wall_mean, _, _) = stats_ms(&inc_wall_ns);
    let (full_gpu_mean, full_gpu_p50, full_gpu_p95) = stats_ms(&full_gpu_ns);
    let (full_cpu_mean, full_cpu_p50, full_cpu_p95) = stats_ms(&full_cpu_ns);
    let (full_ui_mean, full_ui_p50, full_ui_p95) = stats_ms(&full_ui_build_ns);
    let (full_wall_mean, _, _) = stats_ms(&full_wall_ns);

    let target_bytes = u64::from(extent[0]) * u64::from(extent[1]) * 4;
    let backdrop_bytes = u64::from(blur_size[0]) * u64::from(blur_size[1]) * 4;
    let ui_gpu_mib =
        (driver.renderer.estimated_gpu_bytes() + target_bytes + backdrop_bytes) as f64
            / (1024.0 * 1024.0);
    let canvas_gpu_mib = (u64::from(canvas_w) * u64::from(canvas_h) * 4) as f64 / (1024.0 * 1024.0);

    let summary = serde_json::json!({
        "scene": args.scene,
        "draw_cmds": draw_cmds,
        "adapter": info.name,
        "backend": format!("{:?}", info.backend),
        "width": extent[0],
        "height": extent[1],
        "scale": args.scale,
        "canvas_mp": args.canvas_mp,
        "canvas_extent": [canvas_w, canvas_h],
        "frames": args.frames,
        "compile_ms": (compile_ms * 1000.0).round() / 1000.0,
        "incremental": {
            "damage_pct": (inc_damage_pct * 100.0).round() / 100.0,
            "gpu_samples": inc_gpu_ns.len(),
            "gpu_mean_ms": (inc_gpu_mean * 1000.0).round() / 1000.0,
            "gpu_p50_ms": (inc_gpu_p50 * 1000.0).round() / 1000.0,
            "gpu_p95_ms": (inc_gpu_p95 * 1000.0).round() / 1000.0,
            "ui_build_mean_ms": (inc_ui_mean * 1000.0).round() / 1000.0,
            "ui_build_p50_ms": (inc_ui_p50 * 1000.0).round() / 1000.0,
            "ui_build_p95_ms": (inc_ui_p95 * 1000.0).round() / 1000.0,
            "cpu_thread_mean_ms": (inc_cpu_mean * 1000.0).round() / 1000.0,
            "cpu_thread_p50_ms": (inc_cpu_p50 * 1000.0).round() / 1000.0,
            "cpu_thread_p95_ms": (inc_cpu_p95 * 1000.0).round() / 1000.0,
            "cpu_wall_mean_ms": (inc_wall_mean * 1000.0).round() / 1000.0,
            "gpu_freq_khz": inc_freq_khz,
            "alloc_count": inc_allocs,
        },
        "full_redraw": {
            "damage_pct": 100.0,
            "gpu_samples": full_gpu_ns.len(),
            "gpu_mean_ms": (full_gpu_mean * 1000.0).round() / 1000.0,
            "gpu_p50_ms": (full_gpu_p50 * 1000.0).round() / 1000.0,
            "gpu_p95_ms": (full_gpu_p95 * 1000.0).round() / 1000.0,
            "ui_build_mean_ms": (full_ui_mean * 1000.0).round() / 1000.0,
            "ui_build_p50_ms": (full_ui_p50 * 1000.0).round() / 1000.0,
            "ui_build_p95_ms": (full_ui_p95 * 1000.0).round() / 1000.0,
            "cpu_thread_mean_ms": (full_cpu_mean * 1000.0).round() / 1000.0,
            "cpu_thread_p50_ms": (full_cpu_p50 * 1000.0).round() / 1000.0,
            "cpu_thread_p95_ms": (full_cpu_p95 * 1000.0).round() / 1000.0,
            "cpu_wall_mean_ms": (full_wall_mean * 1000.0).round() / 1000.0,
            "gpu_freq_khz": full_freq_khz,
            "alloc_count": full_allocs,
        },
        "vm_rss_mib": (vm_rss_mib() * 100.0).round() / 100.0,
        "ui_gpu_mib": (ui_gpu_mib * 100.0).round() / 100.0,
        "canvas_gpu_mib": (canvas_gpu_mib * 100.0).round() / 100.0,
    });
    println!("{summary}");
}
