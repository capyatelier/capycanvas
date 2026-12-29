use std::sync::Arc;

use ctk_scene::{
    ClipNode, ClipTree, Color, CornerCurve, CustomDraw, CustomNodeId, CustomParamData, CustomParams,
    DisplayList, DrawCmd, EffectId, EffectTree, FillQuad, FillStyle, FontFamilyKind, GlassMode,
    GradientStop, GradientStops, HitTestRegions, IconId, ParamReader, ParamWriter, PolylineVertex,
    Radii, Rect, RetainedLayer, SceneTransaction, ScrollTree, ShadowCutout, ShapeKind, Size, StrokeAlign,
    TextMeasureCache, TextMeasureRequest, TextMeasurer, TextRun, TextStyle, TextTruncate,
    TransformId, TransformTree,
};

use crate::layer_cache::{LayerCache, bucket_size};
use crate::{
    CompositorDriver, CustomDrawSpec, CustomPipelineSlot, CustomRenderInfo,
    CustomRenderNode, CustomStorageBuffer, PipelineHost, PrewarmQueue, SurfaceColorSpace, UiRenderer,
};
use crate::test_support::HeldPipelines;

const TEST_SURFACE_RADIUS: f32 = 18.0;

fn test_damage_scene(viewport: [f32; 2], scale: f32, offset: [f32; 2]) -> SceneTransaction {
    let mut transforms = TransformTree::new();
    let moving_tx = transforms.push(Some(TransformId::ROOT), offset, [1.0, 1.0]);
    transforms.resolve();
    let mut list = DisplayList::new(Size::new(viewport[0], viewport[1]), scale);

    let left_panel = Rect::new(24.0, 48.0, 220.0, 420.0);
    list.push(DrawCmd::ShadowSdf {
        rect: left_panel,
        radii: Radii::uniform(TEST_SURFACE_RADIUS),
        shape: ShapeKind::Squircle,
        color: [0.0, 0.0, 0.0, 0.24],
        offset: [0.0, 4.0],
        blur_radius: 10.0,
        spread: 0.0,
        cutout: None,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    });
    list.push(DrawCmd::GlassPanel {
        rect: left_panel,
        radii: Radii::uniform(TEST_SURFACE_RADIUS),
        shape: ShapeKind::Squircle,
        tint: [0.16, 0.17, 0.20, 0.88],
        border_color: [1.0, 1.0, 1.0, 0.12],
        border_width: 1.0,
        mode: GlassMode::CanvasBlur,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
        contrast: None,
    });
    list.push(DrawCmd::TextRun(TextRun::new(
        "Layers",
        Rect::new(40.0, 64.0, 180.0, 20.0),
        13.0,
        [0.95, 0.95, 0.97, 1.0],
        TransformId::ROOT,
        None,
        EffectId::ROOT,
    )));

    let moving_panel = Rect::new(520.0, 120.0, 220.0, 260.0);
    list.push(DrawCmd::ShadowSdf {
        rect: moving_panel,
        radii: Radii::uniform(TEST_SURFACE_RADIUS),
        shape: ShapeKind::Squircle,
        color: [0.0, 0.0, 0.0, 0.24],
        offset: [0.0, 4.0],
        blur_radius: 10.0,
        spread: 0.0,
        cutout: None,
        transform: moving_tx,
        clip: None,
        effect: EffectId::ROOT,
    });
    list.push(DrawCmd::GlassPanel {
        rect: moving_panel,
        radii: Radii::uniform(TEST_SURFACE_RADIUS),
        shape: ShapeKind::Squircle,
        tint: [0.18, 0.19, 0.23, 0.88],
        border_color: [1.0, 1.0, 1.0, 0.14],
        border_width: 1.0,
        mode: GlassMode::CanvasBlur,
        transform: moving_tx,
        clip: None,
        effect: EffectId::ROOT,
        contrast: None,
    });
    list.push(DrawCmd::QuadSdf {
        rect: Rect::new(536.0, 176.0, 188.0, 32.0),
        radii: Radii::uniform(8.0),
        shape: ShapeKind::Squircle,
        fill: [0.30, 0.52, 0.88, 0.92],
        border_color: Color::TRANSPARENT.to_array(),
        border_width: 0.0,
        transform: moving_tx,
        clip: None,
        effect: EffectId::ROOT,
    });
    let dirty_rect = moving_panel.translate(offset[0], offset[1]).expand(32.0);
    SceneTransaction {
        display_list: Arc::new(list),
        transforms,
        clips: Default::default(),
        effects: EffectTree::new(),
        scrolls: ScrollTree::new(),
        hit_regions: HitTestRegions::default(),
        dirty_rects: vec![dirty_rect],
        full_redraw: true,
    }
}

fn headless_device() -> (wgpu::Device, wgpu::Queue) {
    let (_, device, queue) = headless_gpu();
    (device, queue)
}

fn headless_gpu() -> (wgpu::Adapter, wgpu::Device, wgpu::Queue) {
    static SHARED: std::sync::OnceLock<(wgpu::Adapter, wgpu::Device, wgpu::Queue)> = std::sync::OnceLock::new();
    SHARED
        .get_or_init(|| {
            let instance =
                wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
            let adapter =
                pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    ..Default::default()
                }))
                .expect("hardware GPU adapter required");
            let features = adapter.features()
                & (wgpu::Features::TIMESTAMP_QUERY
                    | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);
            let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("ctk-render test device"),
                required_features: features,
                required_limits: adapter.limits(),
                memory_hints: Default::default(),
                trace: Default::default(),
                experimental_features: Default::default(),
            }))
            .expect("device creation failed");
            (adapter, device, queue)
        })
        .clone()
}

#[test]
fn gpu_tests_open_one_vulkan_instance() {
    assert_eq!(include_str!("tests.rs").matches(concat!("Instance", "::new(wgpu")).count(), 1,
        "another instance's adapter scan races the shared device's object names inside the Vulkan loader");
}

fn create_target(device: &wgpu::Device, extent: [u32; 2]) -> (wgpu::Texture, wgpu::TextureView) {
    create_target_in(device, extent, wgpu::TextureFormat::Rgba8Unorm)
}

fn create_target_in(device: &wgpu::Device, extent: [u32; 2], format: wgpu::TextureFormat) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("ui test target"),
        size: wgpu::Extent3d {
            width: extent[0],
            height: extent[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

fn readback_rgba8(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    extent: [u32; 2],
) -> Vec<u8> {
    let bytes_per_row = (extent[0] * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ui test readback"),
        size: u64::from(bytes_per_row) * u64::from(extent[1]),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bytes_per_row),
                rows_per_image: Some(extent[1]),
            },
        },
        wgpu::Extent3d {
            width: extent[0],
            height: extent[1],
            depth_or_array_layers: 1,
        },
    );
    queue.submit(Some(encoder.finish()));

    let slice = buffer.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |res| {
        let _ = tx.send(res);
    });
    device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(std::time::Duration::from_secs(10)),
        })
        .unwrap();
    rx.recv().unwrap().unwrap();

    let mapped = slice.get_mapped_range().unwrap();
    let row_len = (extent[0] * 4) as usize;
    let mut out = vec![0u8; row_len * extent[1] as usize];
    for y in 0..extent[1] as usize {
        let src_start = y * bytes_per_row as usize;
        let dst_start = y * row_len;
        out[dst_start..dst_start + row_len]
            .copy_from_slice(&mapped[src_start..src_start + row_len]);
    }
    drop(mapped);
    buffer.unmap();
    out
}

#[test]
fn incremental_damage_matches_full_redraw() {
    let (device, queue) = headless_device();
    let extent = [960, 640];
    let viewport = [extent[0] as f32, extent[1] as f32];
    let scale = 1.0;

    let (inc_tex, inc_view) = create_target(&device, extent);
    let (full_tex, full_view) = create_target(&device, extent);

    let renderer_inc = UiRenderer::new(
        &device,
        &queue,
        wgpu::TextureFormat::Rgba8Unorm,
        SurfaceColorSpace::Srgb,
        None,
    );
    let mut driver_inc = CompositorDriver::new(&device, &queue, renderer_inc);

    let scene1 = test_damage_scene(viewport, scale, [0.0, 0.0]);
    let old_dirty = scene1.dirty_rects[0];
    let p1 = driver_inc.render(
        &device,
        &queue,
        &inc_view,
        extent,
        0,
        Some(&scene1),
    );
    assert!(p1.full_redraw);

    let mut scene2 = test_damage_scene(viewport, scale, [-36.0, 22.0]);
    let new_dirty = scene2.dirty_rects[0];
    scene2.dirty_rects = vec![old_dirty.union(new_dirty)];
    scene2.full_redraw = false;

    let p2 = driver_inc.render(
        &device,
        &queue,
        &inc_view,
        extent,
        1,
        Some(&scene2),
    );
    assert!(!p2.full_redraw);
    assert!(p2.damage_px > 0);
    assert!(p2.damage_px < u64::from(extent[0]) * u64::from(extent[1]));

    let renderer_full = UiRenderer::new(
        &device,
        &queue,
        wgpu::TextureFormat::Rgba8Unorm,
        SurfaceColorSpace::Srgb,
        None,
    );
    let mut driver_full = CompositorDriver::new(&device, &queue, renderer_full);
    let mut scene2_full = scene2.clone();
    scene2_full.full_redraw = true;
    let p_full = driver_full.render(
        &device,
        &queue,
        &full_view,
        extent,
        0,
        Some(&scene2_full),
    );
    assert!(p_full.full_redraw);

    let inc_bytes = readback_rgba8(&device, &queue, &inc_tex, extent);
    let full_bytes = readback_rgba8(&device, &queue, &full_tex, extent);
    assert_eq!(inc_bytes.len(), full_bytes.len());

    let mut mismatches = 0usize;
    for (idx, (a, b)) in inc_bytes.as_chunks::<4>().0.iter().zip(full_bytes.as_chunks::<4>().0.iter()).enumerate() {
        if a != b {
            mismatches += 1;
            if mismatches <= 5 {
                let x = idx as u32 % extent[0];
                let y = idx as u32 / extent[0];
                eprintln!("pixel mismatch at ({x},{y}): inc={a:?} full={b:?}");
            }
        }
    }
    assert_eq!(mismatches, 0, "incremental damage diverged from full redraw");

    let mut scene3 = test_damage_scene(viewport, scale, [-48.0, 26.0]);
    let s3_dirty = scene3.dirty_rects[0];
    scene3.dirty_rects = vec![new_dirty.union(s3_dirty)];
    scene3.full_redraw = false;
    let p3 = driver_inc.render(
        &device,
        &queue,
        &inc_view,
        extent,
        2,
        Some(&scene3),
    );
    assert!(
        !p3.full_redraw,
        "double-buffered age=2 frame must remain incremental after a prior full frame"
    );
}

#[test]
fn glass_path_preserves_a_receiver_gap_and_draws_the_join_once() {
    use ctk_scene::display::{PathMask, PathSegment::*};
    let (device, queue) = headless_device();
    let renderer = UiRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None);
    let mut driver = CompositorDriver::new(&device, &queue, renderer);
    let path = Arc::new(PathMask {
        fill: vec![Move([0.,0.]), Line([18.,0.]), Line([18.,6.]), Cubic([[8.,6.],[3.,5.],[3.,10.]]),
            Cubic([[3.,15.],[8.,14.],[18.,14.]]), Line([18.,20.]), Line([0.,20.]), Close],
        subtract: vec![Move([14.,0.]), Line([18.,0.]), Line([18.,20.]), Line([14.,20.]), Close],
    });
    for scale in [1,2] {
        let extent = [32*scale,32*scale];
        let (texture, view) = create_target(&device, extent);
        let mut list = DisplayList::new(Size::new(32.,32.), scale as f32);
        list.push(DrawCmd::GlassPath { rect: Rect::new(4.,4.,18.,20.), origin: [4.,4.], path: path.clone(), backdrop: None,
            tint: [1.,0.,0.,0.5], contrast: None, mode: GlassMode::CanvasBlur, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT });
        let scene = SceneTransaction { display_list: Arc::new(list), transforms: TransformTree::new(), clips: Default::default(),
            effects: EffectTree::new(), scrolls: ScrollTree::new(), hit_regions: HitTestRegions::default(), dirty_rects: Vec::new(), full_redraw: true };
        driver.render(&device,&queue,&view,extent,0,Some(&scene));
        let pixels = readback_rgba8(&device,&queue,&texture,extent);
        let alpha = |x,y| pixels[4 * ((y*scale*extent[0]+x*scale) as usize) + 3];
        for (x,y) in [(5,14),(14,8),(14,20)] { assert!((126..=129).contains(&alpha(x,y)), "{x},{y} at {scale}x: {}", alpha(x,y)); }
        for (x,y) in [(14,14),(20,8),(3,8)] { assert_eq!(alpha(x,y), 0, "{x},{y} at {scale}x"); }
    }
}

#[test]
fn histogram_pixels_have_a_continuous_translucent_plateau_and_a_fractional_peak() {
    let (device, queue) = headless_device();
    let extent = [236, 20];
    let (texture, view) = create_target(&device, extent);
    let renderer = UiRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None);
    let mut driver = CompositorDriver::new(&device, &queue, renderer);
    let mut bins = [0.5; 256];
    bins[128] = 1.;
    let mut list = DisplayList::new(Size::new(236., 20.), 1.);
    list.push(DrawCmd::StepArea {
        rect: Rect::new(1.25, 1., 231., 16.), heights: bins.into(), color: [1., 0., 0., 0.55],
        transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
    });
    let scene = SceneTransaction {
        display_list: Arc::new(list), transforms: TransformTree::new(), clips: Default::default(),
        effects: EffectTree::new(), scrolls: ScrollTree::new(), hit_regions: HitTestRegions::default(),
        dirty_rects: Vec::new(), full_redraw: true,
    };
    driver.render(&device, &queue, &view, extent, 0, Some(&scene));
    let bytes = readback_rgba8(&device, &queue, &texture, extent);
    for x in 0..extent[0] {
        for (y, interval) in [(13, (1.25_f32, 232.25_f32)), (4, (116.75, 116.75 + 231. / 256.))] {
            let coverage = ((x as f32 + 1.).min(interval.1) - (x as f32).max(interval.0)).max(0.);
            let expected = (0.55 * 255. * coverage).round() as u8;
            let offset = ((y * extent[0] + x) * 4) as usize;
            let pixel = &bytes[offset..offset + 4];
            assert!(pixel[0].abs_diff(expected) <= 1 && pixel[3].abs_diff(expected) <= 1
                && pixel[1] == 0 && pixel[2] == 0, "({x},{y}) {pixel:?}, expected red/alpha {expected}");
        }
    }
}

fn test_rect_sdf(curve: CornerCurve, point: [f32; 2], bounds: [f32; 4], radii: [f32; 4]) -> f32 {
    let r = Radii(radii).clamped(bounds[2], bounds[3]).0;
    let [x, y, w, h] = bounds;
    let mut d = ((point[0] - (x + w * 0.5)).abs() - w * 0.5).max((point[1] - (y + h * 0.5)).abs() - h * 0.5);
    for (rad, cx, cy, in_corner) in [
        (r[0], x + r[0], y + r[0], point[0] < x + r[0] && point[1] < y + r[0]),
        (r[1], x + w - r[1], y + r[1], point[0] > x + w - r[1] && point[1] < y + r[1]),
        (r[2], x + w - r[2], y + h - r[2], point[0] > x + w - r[2] && point[1] > y + h - r[2]),
        (r[3], x + r[3], y + h - r[3], point[0] < x + r[3] && point[1] > y + h - r[3]),
    ] {
        if rad > 0.0 && in_corner {
            d = d.max(curve.norm(point[0] - cx, point[1] - cy) - rad);
        }
    }
    d
}

#[test]
fn squircle_corners_match_superellipse_and_corner_fit() {
    let (device, queue) = headless_device();

    for &scale in &[1.0_f32, 2.0_f32] {
        for &(dark, fill) in &[
            (false, [0.95_f32, 0.95, 0.96, 1.0]),
            (true, [0.14_f32, 0.15, 0.17, 1.0]),
        ] {
            let extent = [(128.0 * scale) as u32, (128.0 * scale) as u32];
            let (tex, view) = create_target(&device, extent);
            let renderer = UiRenderer::new(
                &device,
                &queue,
                wgpu::TextureFormat::Rgba8Unorm,
                SurfaceColorSpace::Srgb,
                None,
            );
            let mut driver = CompositorDriver::new(&device, &queue, renderer);

            let rect = Rect::new(16.0, 16.0, 96.0, 96.0);
            let mut list = DisplayList::new(Size::new(128.0, 128.0), scale);
            list.push(DrawCmd::QuadSdf {
                rect,
                radii: Radii::uniform(TEST_SURFACE_RADIUS),
                shape: ShapeKind::Squircle,
                fill,
                border_color: Color::TRANSPARENT.to_array(),
                border_width: 0.0,
                transform: TransformId::ROOT,
                clip: None,
                effect: EffectId::ROOT,
            });
            let tx = SceneTransaction {
                display_list: Arc::new(list),
                transforms: TransformTree::new(),
                clips: Default::default(),
                effects: EffectTree::new(),
                scrolls: ScrollTree::new(),
                hit_regions: HitTestRegions::default(),
                dirty_rects: Vec::new(),
                full_redraw: true,
            };

            driver.render(&device, &queue, &view, extent, 0, Some(&tx));
            let bytes = readback_rgba8(&device, &queue, &tex, extent);

            let px_bounds = [
                rect.x * scale,
                rect.y * scale,
                rect.width * scale,
                rect.height * scale,
            ];
            let px_r = TEST_SURFACE_RADIUS * scale;
            let curve = CornerCurve::SQUIRCLE;
            let fitted_r = px_r * curve.circle_fit();

            let mut max_err = 0i32;
            for y in 0..extent[1] {
                for x in 0..extent[0] {
                    let px = x as f32 + 0.5;
                    let py = y as f32 + 0.5;
                    let sdf = test_rect_sdf(curve, [px, py], px_bounds, [px_r; 4]);
                    let expected_cov = (0.5 - sdf).clamp(0.0, 1.0);
                    let expected_a = (expected_cov * 255.0).round() as i32;
                    let idx = ((y * extent[0] + x) * 4) as usize;
                    let actual_a = i32::from(bytes[idx + 3]);
                    let err = (actual_a - expected_a).abs();
                    max_err = max_err.max(err);

                    if px < px_bounds[0] + fitted_r && py < px_bounds[1] + fitted_r {
                        let cx = px_bounds[0] + fitted_r;
                        let cy = px_bounds[1] + fitted_r;
                        let circle_d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - fitted_r;
                        if circle_d > 0.6 {
                            assert_eq!(
                                actual_a, 0,
                                "squircle pixel ({x},{y}) escaped circle_fit at scale {scale} dark={dark}"
                            );
                        }
                    }
                }
            }
            assert!(
                max_err <= 1,
                "squircle corner error {max_err}/255 exceeded 1/255 at scale {scale} dark={dark}"
            );
        }
    }
}

#[test]
fn uc4_control_baselines_center_cap_ink_in_their_box_without_recentering_descenders_or_authored_text() {
    use ctk_scene::TextBaseline;
    let mut fonts = parley::FontContext::new();
    let mut families: Vec<_> = ["Segoe UI", "Adwaita Sans", "Cantarell"].into_iter()
        .filter(|name| fonts.collection.family_id(name).is_some()).collect();
    if cfg!(windows) { assert!(families.contains(&"Segoe UI")); }
    if families.is_empty() {
        families.push(["Helvetica Neue", "Noto Sans", "Liberation Sans", "Arial"].into_iter()
            .find(|name| fonts.collection.family_id(name).is_some()).expect("installed UI font"));
    }
    let (device, queue) = headless_device();
    for family in families {
        for scale in [1., 1.5] {
            let row = (32. * scale) as usize;
            let size = Size::new(128., 32. * 8.);
            let extent = [(size.width * scale) as u32, (size.height * scale) as u32];
            let mut list = DisplayList::new(size, scale);
            for (i, (text, height)) in [("H", 16.), ("H", 18.), ("H", 24.), ("H    gjpq", 18.),
                ("H", 18.), ("H", 18.), ("H\nH", 16.), ("H", 18.)].into_iter().enumerate() {
                let top = if i >= 6 { 0. } else { (32. - height) * 0.5 };
                let rect = Rect::new(2., 32. * i as f32 + top, 120., if i >= 6 { 32. } else { height });
                let mut run = TextRun::new(text, rect, 11. * 96. / 72., [1.; 4], TransformId::ROOT, None, EffectId::ROOT)
                    .with_family(FontFamilyKind::Named(family)).with_control_line(height);
                if i == 4 || i == 5 { run.baseline = TextBaseline::FromTop(if i == 4 { 13. } else { 17. }); }
                list.push(DrawCmd::TextRun(run));
            }
            let scene = SceneTransaction { display_list: Arc::new(list), transforms: TransformTree::new(), clips: Default::default(),
                effects: EffectTree::new(), scrolls: ScrollTree::new(), hit_regions: Default::default(), dirty_rects: Vec::new(), full_redraw: true };
            let (texture, view) = create_target(&device, extent);
            let mut renderer = UiRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None);
            renderer.set_font_context(parley::FontContext::new());
            CompositorDriver::new(&device, &queue, renderer).render(&device, &queue, &view, extent, 0, Some(&scene));
            let pixels = readback_rgba8(&device, &queue, &texture, extent);
            let bands = |index: usize, x_end: usize| {
                let stride = extent[0] as usize;
                (0..row).filter(|y| {
                    let start = (row * index + y) * stride * 4;
                    pixels[start..start + 4 * x_end].as_chunks::<4>().0.iter().any(|p| p[0] >= 128)
                }).collect::<Vec<_>>()
            };
            let width = extent[0] as usize;
            let cap = bands(1, width);
            let cap_mid = (*cap.first().unwrap() + cap.last().unwrap() + 1) as f32 * 0.5;
            assert!((cap_mid - row as f32 * 0.5).abs() <= 1., "{family} at {scale}× cap ink {cap:?}");
            for i in [0, 2, 3, 7] { assert_eq!(bands(i, (20. * scale) as usize), cap, "{family} row {i} at {scale}×"); }
            assert!(bands(3, width).last().unwrap() > cap.last().unwrap(), "{family} descenders");
            assert_eq!(bands(4, width).into_iter().map(|y| y + (4. * scale) as usize).collect::<Vec<_>>(), bands(5, width));
            let wrapped = bands(6, width);
            let (a, b) = wrapped.split_at(wrapped.partition_point(|y| *y < row / 2));
            assert_eq!(a.iter().map(|y| y + row / 2).collect::<Vec<_>>(), b, "{family} wrapped baselines");
        }
    }
}

#[test]
fn text_shaper_measures_lines_and_wraps_with_the_render_shaping() {
    use ctk_scene::TextMeasurer;
    let mut shaper = crate::TextShaper::default();
    let line = shaper.measure("Opacity", 13.0, 400.0, None);
    let wrapped = shaper.measure("Opacity Opacity Opacity", 13.0, 400.0, Some(line.width * 1.5));
    assert!(line.width > 20.0 && line.height >= 13.0);
    assert!(wrapped.width <= line.width * 1.5 && wrapped.height > line.height * 2.5);
}

#[test]
fn text_measured_at_one_scale_stays_on_one_line_when_laid_out_at_its_exact_width_at_any_scale() {
    use ctk_scene::TextMeasurer;
    let mut shaper = crate::TextShaper::default();
    for size in [13.0_f32, 14.0, 14.666667, 15.0, 16.0] {
        for text in ["New folder…", "Move to folder…", "Recently deleted", "Add folder…", "Show in Finder", "Select All", "Duplicate this one"] {
            let width = shaper.measure(text, size, 400.0, None).width;
            for scale in [1.0_f32, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0] {
                let style = ctk_scene::TextStyle::new(size).with_weight(400.0);
                let layout = shaper.layout_fitting(text, style, scale, ctk_scene::TextAlign::Start, Some(width * scale));
                assert_eq!(layout.len(), 1, "{text:?} at {size}px wraps at {scale}x in its measured width {width}");
            }
        }
    }
}

#[test]
fn shaped_and_positioned_glyphs_share_four_nearest_pixel_phases_at_both_scales() {
    let (device, queue) = headless_device();
    let origins = [-0.13, -0.12, 0., 0.25, 0.5, 0.75, 0.87, 0.88, 1.];
    let row = 40;
    let extent = [40, row * 2 * origins.len() as u32];
    let (texture, view) = create_target(&device, extent);
    for scale in [1., 2.] {
        let renderer = UiRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None);
        let mut driver = CompositorDriver::new(&device, &queue, renderer);
        let viewport = Size::new(extent[0] as f32 / scale, extent[1] as f32 / scale);
        let mut list = DisplayList::new(viewport, scale);
        for (i, x) in origins.iter().enumerate() {
            let y = (2 * i as u32 * row) as f32;
            let run = TextRun::new("O", Rect::new(x / scale, y / scale, viewport.width, row as f32 / scale),
                11. * 96. / 72., [1.; 4], TransformId::ROOT, None, EffectId::ROOT);
            let glyph = driver.renderer.glyph_atlas.shape_text_run(&run, scale).glyphs[0];
            list.push(DrawCmd::TextRun(run));
            list.push(DrawCmd::GlyphRun {
                glyphs: vec![ctk_scene::display::PositionedGlyph {
                    font_index: glyph.font_id, glyph_id: glyph.glyph_id, size_px: glyph.size_px / scale,
                    x: (x + glyph.x_px) / scale, y: (y + row as f32 + glyph.y_px) / scale, is_color: false,
                }],
                color: [1.; 4], transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
            });
        }
        let scene = SceneTransaction {
            display_list: Arc::new(list), transforms: TransformTree::new(), clips: Default::default(),
            effects: EffectTree::new(), scrolls: ScrollTree::new(), hit_regions: HitTestRegions::default(),
            dirty_rects: Vec::new(), full_redraw: true,
        };
        driver.render(&device, &queue, &view, extent, 0, Some(&scene));
        let pixels = readback_rgba8(&device, &queue, &texture, extent);
        let row_bytes = (extent[0] * row * 4) as usize;
        let mut masks = Vec::new();
        for pair in pixels.chunks(row_bytes * 2) {
            let (text_run, glyph_run) = pair.split_at(row_bytes);
            assert!(text_run == glyph_run, "text and positioned glyphs must sample the same mask");
            masks.push(text_run);
        }
        assert!(masks[2].iter().any(|&v| v != 0));
        assert!(masks[0] != masks[1], "−0.13 and −0.12 cross a phase boundary at {scale}×");
        assert!(masks[1] == masks[2], "−0.12 must carry to zero at {scale}×");
        assert!(masks[5] == masks[6], "0.87 rounds to 0.75 at {scale}×");
        assert!(masks[7] == masks[8], "0.88 must carry to one at {scale}×");
        let ink_center = |mask: &[u8]| {
            let (mass, moment) = mask.as_chunks::<4>().0.iter().enumerate().fold((0., 0.), |(mass, moment), (i, pixel)| {
                let ink = f64::from(pixel[0]);
                (mass + ink, moment + ink * (i % extent[0] as usize) as f64)
            });
            moment / mass
        };
        for (quarter, mask) in masks[2..6].iter().enumerate() {
            let shift = ink_center(mask) - ink_center(masks[2]);
            assert!((shift - quarter as f64 * 0.25).abs() < 0.1, "quarter {quarter} moves the ink {shift}px at {scale}×");
        }
        assert_eq!(driver.renderer.glyph_atlas.raster_count(), 4);
        assert_eq!(driver.renderer.glyph_atlas.shape_count(), 1);
        driver.render(&device, &queue, &view, extent, 0, Some(&scene));
        assert_eq!(driver.renderer.glyph_atlas.raster_count(), 4);
        assert_eq!(driver.renderer.glyph_atlas.shape_count(), 1);
    }
}

#[test]
fn rotated_glyphs_land_on_their_rotated_pen_and_keep_their_ink() {
    let (device, queue) = headless_device();
    let cell = 48u32;
    let angles = [30f32, -55., 90.];
    let extent = [cell * 5, cell * angles.len() as u32];
    let (texture, view) = create_target(&device, extent);
    for scale in [1f32, 2.] {
        let renderer = UiRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None);
        let mut driver = CompositorDriver::new(&device, &queue, renderer);
        let mut list = DisplayList::new(Size::new(extent[0] as f32 / scale, extent[1] as f32 / scale), scale);
        let size = 11.;
        let shifts = |angle: f32| (0..5).map(move |k| ctk_scene::Rotation::degrees(angle).vector([0., k as f32 * 0.25]));
        for (row, &angle) in angles.iter().enumerate() {
            for (k, shift) in shifts(angle).enumerate() {
                let anchor = [(k as u32 * cell) as f32 + 20.3 + shift[0], (row as u32 * cell) as f32 + 24.6 + shift[1]];
                let mut run = TextRun::new("8", Rect::new(anchor[0] / scale - size, anchor[1] / scale - size, size * 2., size * 2.),
                    size, [1.; 4], TransformId::ROOT, None, EffectId::ROOT).with_align(ctk_scene::TextAlign::Center);
                run.rotation = ctk_scene::Rotation::degrees(angle);
                run.baseline = ctk_scene::TextBaseline::FromTop(size);
                list.push(DrawCmd::TextRun(run));
            }
        }
        driver.render(&device, &queue, &view, extent, 0, Some(&empty_tx(list, ClipTree::new())));
        let pixels = readback_rgba8(&device, &queue, &texture, extent);
        let ink = |row: u32, k: u32| {
            let (mut mass, mut cx, mut cy) = (0f64, 0f64, 0f64);
            for y in row * cell..(row + 1) * cell {
                for x in k * cell..(k + 1) * cell {
                    let a = f64::from(px_at(&pixels, extent[0], x, y)[3]);
                    (mass, cx, cy) = (mass + a, cx + a * f64::from(x - k * cell), cy + a * f64::from(y - row * cell));
                }
            }
            (mass, [cx / mass, cy / mass])
        };
        for (row, &angle) in angles.iter().enumerate() {
            let (base_mass, base) = ink(row as u32, 0);
            for (k, shift) in shifts(angle).enumerate().skip(1) {
                let (mass, center) = ink(row as u32, k as u32);
                let error = [center[0] - base[0] - f64::from(shift[0]), center[1] - base[1] - f64::from(shift[1])];
                assert!(error.iter().all(|e| e.abs() <= 0.25), "{angle}° glyph moved {k}/4 px off its pen by {error:?} at {scale}×");
                assert!((mass / base_mass - 1.).abs() < 0.015, "{angle}° glyph ink {mass} differs from {base_mass} at {scale}×");
            }
        }
    }
}

#[test]
fn text_shapes_and_rasterizes_15_languages_and_emoji() {
    let (device, queue) = headless_device();
    let extent = [640, 760];
    let (tex, view) = create_target(&device, extent);
    let renderer = UiRenderer::new(
        &device,
        &queue,
        wgpu::TextureFormat::Rgba8Unorm,
        SurfaceColorSpace::Srgb,
        None,
    );
    let mut driver = CompositorDriver::new(&device, &queue, renderer);

    let samples = [
        ("en", "English Brush Layers"),
        ("ja", "日本語 レイヤー ブラシ"),
        ("zh-Hans", "简体中文 图层 画笔"),
        ("zh-Hant", "繁體中文 圖層 畫筆"),
        ("ko", "한국어 레이어 브러시"),
        ("es", "Español Pincel Capas"),
        ("pt-BR", "Português (Brasil) Pincel"),
        ("id", "Bahasa Indonesia Kuas"),
        ("fr", "Français Pinceau Calques"),
        ("de", "Deutsch Pinsel Ebenen"),
        ("ru", "Русский Кисть Слои"),
        ("th", "ไทย แปรง เลเยอร์"),
        ("vi", "Tiếng Việt Cọ vẽ Lớp"),
        ("tr", "Türkçe Fırça Katmanlar"),
        ("it", "Italiano Pennello Livelli"),
        ("bidi", "العربية עברית 123"),
        ("emoji", "Paint 🎨✨"),
    ];

    let mut list = DisplayList::new(Size::new(extent[0] as f32, extent[1] as f32), 1.0);
    let mut color_glyphs_seen = 0usize;
    for (i, (_code, sample)) in samples.iter().enumerate() {
        let run = TextRun::new(
            *sample,
            Rect::new(16.0, 12.0 + i as f32 * 40.0, 608.0, 32.0),
            20.0,
            [1.0, 1.0, 1.0, 1.0],
            TransformId::ROOT,
            None,
            EffectId::ROOT,
        );
        let shaped = driver.renderer.glyph_atlas.shape_text_run(&run, 1.0);
        assert!(
            !shaped.glyphs.is_empty(),
            "no shaped glyphs produced for sample: {sample}"
        );
        let glyphs_copy = shaped.glyphs.clone();
        let mut rasterized_any = false;
        for g in glyphs_copy {
            if let Some((_, cached, _)) = driver.renderer.glyph_atlas.placed_glyph(
                &queue, g.font_id, g.glyph_id, g.size_px, [g.x_px, g.y_px], ctk_scene::Rotation::IDENTITY,
            ) {
                rasterized_any = true;
                if cached.is_color {
                    color_glyphs_seen += 1;
                }
            }
        }
        assert!(
            rasterized_any,
            "no non-empty rasterized glyphs for sample: {sample}"
        );
        list.push(DrawCmd::TextRun(run));
    }
    assert!(
        color_glyphs_seen > 0,
        "expected color emoji glyph to rasterize into color atlas"
    );

    let tx = SceneTransaction {
        display_list: Arc::new(list),
        transforms: TransformTree::new(),
        clips: Default::default(),
        effects: EffectTree::new(),
        scrolls: ScrollTree::new(),
        hit_regions: HitTestRegions::default(),
        dirty_rects: Vec::new(),
        full_redraw: true,
    };

    let shapes_after_prewarm = driver.renderer.glyph_atlas.shape_count();
    driver.render(&device, &queue, &view, extent, 0, Some(&tx));

    assert_eq!(
        driver.renderer.glyph_atlas.shape_count(),
        shapes_after_prewarm
    );

    let shapes_steady = driver.renderer.glyph_atlas.shape_count();
    let rasters_steady = driver.renderer.glyph_atlas.raster_count();
    driver.render(&device, &queue, &view, extent, 0, Some(&tx));
    assert_eq!(driver.renderer.glyph_atlas.shape_count(), shapes_steady);
    assert_eq!(driver.renderer.glyph_atlas.raster_count(), rasters_steady);

    let bytes = readback_rgba8(&device, &queue, &tex, extent);
    let lit_pixels = bytes.as_chunks::<4>().0.iter().filter(|px| px[3] > 20).count();
    assert!(
        lit_pixels > 2_000,
        "expected substantial rendered text pixels across 15 languages + emoji, got {lit_pixels}"
    );
}

#[test]
fn steady_resize_within_bucket_zero_allocations() {
    let (device, _queue) = headless_device();
    let mut cache = LayerCache::default();
    let format = wgpu::TextureFormat::Rgba8Unorm;

    assert_eq!(bucket_size(1), 128);
    assert_eq!(bucket_size(128), 128);
    assert_eq!(bucket_size(129), 256);
    assert_eq!(bucket_size(300), 384);
    assert_eq!(bucket_size(400), 512);

    cache.begin_frame();
    let initial = cache.acquire(&device, 300, 400, format);
    assert_eq!(initial.bucket_width, 384);
    assert_eq!(initial.bucket_height, 512);
    assert_eq!(cache.alloc_count(), 1);
    cache.release(initial.id);

    let allocs_before = cache.alloc_count();
    for frame in 0..20u32 {
        cache.begin_frame();
        let w = 260 + (frame * 6) % 120;
        let h = 390 + (frame * 5) % 120;
        let handle = cache.acquire(&device, w, h, format);
        assert_eq!(handle.bucket_width, 384);
        assert_eq!(handle.bucket_height, 512);
        assert_eq!(handle.id, initial.id);
        cache.release(handle.id);
    }
    assert_eq!(cache.alloc_count() - allocs_before, 0);
}

#[test]
fn shadow_sdf_is_finite_across_extreme_blur_ratios_and_surface_color_spaces() {
    let (device, queue) = headless_device();
    for (format, space) in [
        (wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb),
        (wgpu::TextureFormat::Rgba8UnormSrgb, SurfaceColorSpace::Srgb),
        (wgpu::TextureFormat::Bgra8Unorm, SurfaceColorSpace::DisplayP3),
        (
            wgpu::TextureFormat::Rgba16Float,
            SurfaceColorSpace::ExtendedLinearSrgb,
        ),
        (
            wgpu::TextureFormat::Rgba16Float,
            SurfaceColorSpace::ExtendedSrgb,
        ),
        (
            wgpu::TextureFormat::Rgba16Float,
            SurfaceColorSpace::WindowsScrgb,
        ),
        (wgpu::TextureFormat::Rgba16Float, SurfaceColorSpace::Bt2100Pq),
    ] {
        let renderer = UiRenderer::new(&device, &queue, format, space, None);
        assert!(renderer.compile_ms() >= 0.0);
    }

    let extent = [128, 128];
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("hdr shadow test target"),
        size: wgpu::Extent3d {
            width: extent[0],
            height: extent[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    let renderer = UiRenderer::new(
        &device,
        &queue,
        wgpu::TextureFormat::Rgba16Float,
        SurfaceColorSpace::ExtendedLinearSrgb,
        None,
    );
    let mut driver = CompositorDriver::new(&device, &queue, renderer);

    let mut list = DisplayList::new(Size::new(128.0, 128.0), 1.0);
    for (i, &(radius, blur)) in [
        (0.0_f32, 0.0_f32),
        (9.72, 24.0),
        (18.0, 0.0005),
        (18.0, 8.0),
    ]
    .iter()
    .enumerate()
    {
        let rect = Rect::new(24.0 + i as f32 * 4.0, 24.0, 48.0, 48.0);
        list.push(DrawCmd::ShadowSdf {
            rect,
            radii: Radii::uniform(radius),
            shape: ShapeKind::Squircle,
            color: [0.0, 0.0, 0.0, 0.16],
            offset: [0.0, 2.0],
            blur_radius: blur,
            spread: 0.0,
            cutout: None,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
    }
    let tx = SceneTransaction {
        display_list: Arc::new(list),
        transforms: TransformTree::new(),
        clips: Default::default(),
        effects: EffectTree::new(),
        scrolls: ScrollTree::new(),
        hit_regions: HitTestRegions::default(),
        dirty_rects: Vec::new(),
        full_redraw: true,
    };
    driver.render(&device, &queue, &view, extent, 0, Some(&tx));

    let pixels = readback_rgba16f(&device, &queue, &tex, extent);
    for bits in pixels.iter().flatten() {
        assert_ne!(bits & 0x7c00, 0x7c00, "non-finite f16 in shadow output: 0x{bits:04x}");
    }
    assert!(pixels.iter().filter(|px| px[3] & 0x7fff != 0).count() > 100);
}

fn readback_rgba16f(device: &wgpu::Device, queue: &wgpu::Queue, tex: &wgpu::Texture, extent: [u32; 2]) -> Vec<[u16; 4]> {
    let bytes_per_row = (extent[0] * 8).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("rgba16f readback"),
        size: u64::from(bytes_per_row) * u64::from(extent[1]),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(
        tex.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buf,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bytes_per_row), rows_per_image: Some(extent[1]) },
        },
        wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
    );
    queue.submit(Some(encoder.finish()));
    let slice = buf.slice(..);
    let (stx, srx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |res| { let _ = stx.send(res); });
    device.poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(std::time::Duration::from_secs(10)) }).unwrap();
    srx.recv().unwrap().unwrap();
    let mapped = slice.get_mapped_range().unwrap();
    (0..extent[1] as usize).flat_map(|y| {
        let row = &mapped[y * bytes_per_row as usize..][..extent[0] as usize * 8];
        row.as_chunks::<8>().0.iter().map(|px| std::array::from_fn(|c| u16::from_le_bytes([px[c * 2], px[c * 2 + 1]]))).collect::<Vec<_>>()
    }).collect()
}

#[test]
fn damage_render_area_does_not_stick_to_reused_view() {
    let (device, queue) = headless_device();
    let extent = [256, 256];
    let (tex, view) = create_target(&device, extent);
    let renderer = UiRenderer::new(
        &device,
        &queue,
        wgpu::TextureFormat::Rgba8Unorm,
        SurfaceColorSpace::Srgb,
        None,
    );
    let mut driver = CompositorDriver::new(&device, &queue, renderer);

    let make_quad_scene = |rect: Rect, fill: [f32; 4], full: bool, dirty: Vec<Rect>| {
        let mut list = DisplayList::new(Size::new(256.0, 256.0), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect,
            radii: Radii::ZERO,
            shape: ShapeKind::Squircle,
            fill,
            border_color: Color::TRANSPARENT.to_array(),
            border_width: 0.0,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        SceneTransaction {
            display_list: Arc::new(list),
            transforms: TransformTree::new(),
            clips: Default::default(),
            effects: EffectTree::new(),
            scrolls: ScrollTree::new(),
            hit_regions: HitTestRegions::default(),
            dirty_rects: dirty,
            full_redraw: full,
        }
    };

    let init = make_quad_scene(Rect::new(0.0, 0.0, 256.0, 256.0), [0.1, 0.1, 0.8, 1.0], true, vec![]);
    driver.render(&device, &queue, &view, extent, 0, Some(&init));

    let partial = make_quad_scene(
        Rect::new(0.0, 0.0, 64.0, 64.0),
        [0.9, 0.1, 0.1, 1.0],
        false,
        vec![Rect::new(0.0, 0.0, 64.0, 64.0)],
    );
    let p_part = driver.render(&device, &queue, &view, extent, 1, Some(&partial));
    assert!(!p_part.full_redraw);

    let after_partial = readback_rgba8(&device, &queue, &tex, extent);
    let outside_i = (200 * extent[0] as usize + 200) * 4;
    assert!(
        after_partial[outside_i + 2] > 180 && after_partial[outside_i] < 40,
        "pixel outside partial damage rect must retain earlier blue fill: {:?}",
        &after_partial[outside_i..outside_i + 4]
    );

    let full_green = make_quad_scene(
        Rect::new(0.0, 0.0, 256.0, 256.0),
        [0.1, 0.85, 0.2, 1.0],
        true,
        vec![],
    );
    let p_full = driver.render(&device, &queue, &view, extent, 0, Some(&full_green));
    assert!(p_full.full_redraw);

    let bytes = readback_rgba8(&device, &queue, &tex, extent);
    for (x, y) in [(16usize, 16usize), (128, 128), (240, 240)] {
        let i = (y * extent[0] as usize + x) * 4;
        assert!(
            bytes[i + 1] > 200 && bytes[i] < 40 && bytes[i + 3] == 255,
            "pixel ({x},{y}) after full pass on reused view was {:?}",
            &bytes[i..i + 4]
        );
    }

    let partial2 = make_quad_scene(
        Rect::new(0.0, 0.0, 64.0, 64.0),
        [0.9, 0.1, 0.1, 1.0],
        false,
        vec![Rect::new(0.0, 0.0, 64.0, 64.0)],
    );
    let p_part2 = driver.render(&device, &queue, &view, extent, 1, Some(&partial2));
    assert!(!p_part2.full_redraw);

    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let _pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("full load check on reused view"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 0.2,
                        g: 0.4,
                        b: 0.9,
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
    }
    queue.submit(Some(enc.finish()));
    let cleared = readback_rgba8(&device, &queue, &tex, extent);
    for (x, y) in [(16usize, 16usize), (200, 200)] {
        let i = (y * extent[0] as usize + x) * 4;
        assert!(
            cleared[i + 2] > 200 && cleared[i] < 80,
            "pixel ({x},{y}) on reused view after partial pass must not stay clipped: {:?}",
            &cleared[i..i + 4]
        );
    }
}

#[test]
fn text_clips_and_reflows_inside_narrowing_panel_rect() {
    let (device, _queue) = headless_device();
    let mut atlas = crate::text::GlyphAtlas::new(&device);
    let wide = TextRun::new(
        "Unsharp Mask And Very Long Panel Control Label",
        Rect::new(10.0, 10.0, 260.0, 18.0),
        12.0,
        [1.0, 1.0, 1.0, 1.0],
        TransformId::ROOT,
        None,
        EffectId::ROOT,
    )
    .with_max_lines(Some(1));
    let narrow = TextRun::new(
        "Unsharp Mask And Very Long Panel Control Label",
        Rect::new(10.0, 10.0, 64.0, 18.0),
        12.0,
        [1.0, 1.0, 1.0, 1.0],
        TransformId::ROOT,
        None,
        EffectId::ROOT,
    )
    .with_max_lines(Some(1));

    let wide_count = atlas.shape_text_run(&wide, 1.0).glyphs.len();
    let narrow_glyphs = atlas.shape_text_run(&narrow, 1.0).glyphs.clone();
    assert!(wide_count > narrow_glyphs.len());
    assert!(!narrow_glyphs.is_empty());
    for g in &narrow_glyphs {
        assert!(
            g.x_px <= narrow.rect.width + 1.0,
            "glyph x_px={} overflowed narrow rect width {}",
            g.x_px,
            narrow.rect.width
        );
    }

    let wrapped = TextRun::new(
        "Unsharp Mask And Very Long Panel Control Label",
        Rect::new(10.0, 10.0, 96.0, 60.0),
        12.0,
        [1.0, 1.0, 1.0, 1.0],
        TransformId::ROOT,
        None,
        EffectId::ROOT,
    )
    .with_max_lines(Some(3));
    let wrapped_glyphs = atlas.shape_text_run(&wrapped, 1.0).glyphs.clone();
    let min_y = wrapped_glyphs
        .iter()
        .map(|g| g.y_px)
        .fold(f32::INFINITY, f32::min);
    let max_y = wrapped_glyphs
        .iter()
        .map(|g| g.y_px)
        .fold(f32::NEG_INFINITY, f32::max);
    assert!(max_y - min_y >= 10.0, "multi-line text did not wrap into multiple lines");
}

#[test]
fn surface_edges_meet_on_device_pixels_at_rest_and_in_motion() {
    let (device, queue) = headless_device();
    let extent = [128u32, 64u32];
    let (tex, view) = create_target(&device, extent);
    let renderer = UiRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None);
    let mut driver = CompositorDriver::new(&device, &queue, renderer);
    let mut transforms = TransformTree::new();
    let moving = transforms.push(Some(TransformId::ROOT), [20.0, 0.3], [1.0, 1.0]);
    transforms.set_moving(moving, true);
    transforms.resolve();
    let glass = |rect, transform| DrawCmd::GlassPanel {
        rect, radii: Radii::ZERO, shape: ShapeKind::Squircle, tint: [0.9, 0.9, 0.9, 1.0], border_color: [0.0; 4],
        border_width: 0.0, mode: GlassMode::CanvasBlur, transform, clip: None, effect: EffectId::ROOT,
        contrast: None,
    };
    let quad = |rect, fill, border_width| DrawCmd::QuadSdf {
        rect, radii: Radii::ZERO, shape: ShapeKind::Squircle, fill, border_color: [1.0; 4], border_width,
        transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
    };
    let offsets = [0.0, 0.2, 0.45, 0.7];
    let mut list = DisplayList::new(Size::new(80.0, 40.0), 1.6);
    list.push(glass(Rect::new(2.0, 4.0, 12.0, 10.3), TransformId::ROOT));
    list.push(glass(Rect::new(2.0, 14.3, 12.0, 20.0), TransformId::ROOT));
    list.push(glass(Rect::new(2.0, 4.0, 12.0, 10.3), moving));
    for (k, offset) in offsets.iter().enumerate() {
        list.push(quad(Rect::new(40.0 + 9.0 * k as f32 + offset, 4.0, 6.0, 28.0), [0.0; 4], 1.0));
        list.push(quad(Rect::new(40.0 + 9.0 * k as f32, 35.0 + offset, 6.0, 1.0), [1.0; 4], 0.0));
    }
    let tx = SceneTransaction { transforms, ..empty_tx(list, ClipTree::new()) };
    driver.render(&device, &queue, &view, extent, 0, Some(&tx));
    let px = readback_rgba8(&device, &queue, &tex, extent);
    let column = |x: u32| (0..extent[1]).map(|y| px_at(&px, extent[0], x, y)[3]).collect::<Vec<_>>();
    let rest = column(12);
    assert!(rest[..6].iter().all(|&a| a == 0) && rest[6..55].iter().all(|&a| a == 255) && rest[55..].iter().all(|&a| a == 0),
        "resting surfaces must cover whole device pixels with a shared edge at 22.88 px: {rest:?}");
    let moved = column(44);
    assert!(moved[..6].iter().all(|&a| a == 0) && moved[6..23].iter().all(|&a| a == 255) && moved[23..].iter().all(|&a| a == 0),
        "a moving surface moves by a whole device offset and keeps its resting rows: {moved:?}");
    let inked = |alphas: Vec<u8>| alphas.iter().filter(|&&a| a > 0).map(|&a| (a == 255).then_some(1)).collect::<Option<Vec<_>>>().map(|v| v.len());
    for k in 0..offsets.len() as u32 {
        let x0 = (40.0 + 9.0 * k as f32) * 1.6;
        let border = inked((x0 as u32 - 2..x0 as u32 + 6).map(|x| px_at(&px, extent[0], x, 24)[3]).collect());
        let line = inked((52..64).map(|y| px_at(&px, extent[0], x0 as u32 + 4, y)[3]).collect());
        assert_eq!((border, line), (Some(2), Some(2)), "a 1.6 px border and line at offset {} must each fill two whole pixels", offsets[k as usize]);
    }
}

#[test]
fn cached_shadow_matches_analytical_across_panels_pills_and_rails() {
    let (device, queue) = headless_device();
    struct ShadowCase {
        extent: [u32; 2],
        rect: Rect,
        radii: [f32; 4],
        blur: f32,
        offset: [f32; 2],
        scale: f32,
    }
    let cases = [
        ShadowCase { scale: 1.0, extent: [320, 320], rect: Rect::new(40.0, 40.0, 180.0, 180.0), radii: [18.0; 4], blur: 8.0, offset: [0.0; 2] },
        ShadowCase { scale: 2.0, extent: [320, 320], rect: Rect::new(40.0, 40.0, 180.0, 180.0), radii: [18.0; 4], blur: 8.0, offset: [0.0, 2.0] },
        ShadowCase { scale: 2.0, extent: [320, 128], rect: Rect::new(32.0, 32.0, 200.0, 36.0), radii: [18.0; 4], blur: 8.0, offset: [0.0, 2.0] },
        ShadowCase { scale: 2.0, extent: [128, 320], rect: Rect::new(32.0, 32.0, 36.0, 200.0), radii: [18.0; 4], blur: 8.0, offset: [0.0, 2.0] },
        ShadowCase { scale: 2.0, extent: [128, 128], rect: Rect::new(40.0, 40.0, 36.0, 36.0), radii: [18.0; 4], blur: 8.0, offset: [0.0, 2.0] },
    ];

    for ShadowCase { extent, rect, radii, blur, offset, scale } in cases {
        let phys_extent = extent.map(|n| (n as f32 * scale) as u32);
        let (tex, view) = create_target(&device, phys_extent);
        let renderer = UiRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Rgba8Unorm,
            SurfaceColorSpace::Srgb,
            None,
        );
        let mut driver = CompositorDriver::new(&device, &queue, renderer);
        let mut list = DisplayList::new(Size::new(extent[0] as f32, extent[1] as f32), scale);
        let alpha = 0.16_f32;
        list.push(DrawCmd::ShadowSdf {
            rect,
            radii: Radii(radii),
            shape: ShapeKind::Squircle,
            color: [0.0, 0.0, 0.0, alpha],
            offset,
            blur_radius: blur,
            spread: 0.0,
            cutout: None,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        let tx = SceneTransaction {
            display_list: Arc::new(list),
            transforms: TransformTree::new(),
            clips: Default::default(),
            effects: EffectTree::new(),
            scrolls: ScrollTree::new(),
            hit_regions: HitTestRegions::default(),
            dirty_rects: Vec::new(),
            full_redraw: true,
        };
        let _ = driver.render(&device, &queue, &view, phys_extent, 0, Some(&tx));
        let p1 = driver.render(&device, &queue, &view, phys_extent, 0, Some(&tx));
        assert_eq!(p1.alloc_count, 0);

        let px = readback_rgba8(&device, &queue, &tex, phys_extent);
        let b = [
            rect.x * scale,
            rect.y * scale,
            rect.width * scale,
            rect.height * scale,
        ];
        let sb = [
            (rect.x + offset[0]) * scale,
            (rect.y + offset[1]) * scale,
            rect.width * scale,
            rect.height * scale,
        ];
        let r_px = radii.map(|v| v * scale);
        let blur_px = blur * scale;

        let mut max_err = 0i32;
        let mut lit = 0usize;
        for y in 0..phys_extent[1] {
            for x in 0..phys_extent[0] {
                let pt = [x as f32 + 0.5, y as f32 + 0.5];
                let panel_d = test_rect_sdf(CornerCurve::SQUIRCLE, pt, b, r_px);
                let mask = 1.0 - (0.5 - panel_d).clamp(0.0, 1.0);
                let z = 2.0 * test_rect_sdf(CornerCurve::SQUIRCLE, pt, sb, r_px) / blur_px;
                let t = 1.0 / (1.0 + 0.2316419 * z.abs());
                let tail = 0.398_942_3 * (-0.5 * z * z).exp() * t
                    * (0.31938153 + t * (-0.35656378 + t * (1.7814779 + t * (-1.821256 + 1.3302744 * t))));
                let falloff = if z < 0.0 { 1.0 - tail } else { tail };
                let expected = (alpha * falloff * mask * 255.0).round() as i32;
                let actual = i32::from(px[((y * phys_extent[0] + x) * 4 + 3) as usize]);
                if actual > 0 {
                    lit += 1;
                }
                max_err = max_err.max((actual - expected).abs());
            }
        }
        if scale == 1.0 {
            let alpha_at = |x, y| px_at(&px, phys_extent[0], x, y)[3];
            for (i, expected) in [18_u8, 14, 11, 8, 5, 3].into_iter().enumerate() {
                let i = i as u32;
                for actual in [alpha_at(39 - i, 130), alpha_at(220 + i, 130),
                               alpha_at(130, 39 - i), alpha_at(130, 220 + i)] {
                    assert!(actual.abs_diff(expected) <= 1, "blur profile at {i}: {actual} != {expected}");
                }
            }
            let corner = alpha_at(39, 39);
            assert!(corner > 0 && corner < alpha_at(39, 130));
            for actual in [alpha_at(220, 39), alpha_at(39, 220), alpha_at(220, 220)] {
                assert!(actual.abs_diff(corner) <= 1, "asymmetric corner: {actual} != {corner}");
            }
        }
        assert!(lit > 500, "cached shadow produced too few lit pixels for {rect:?}");
        assert!(
            max_err <= 1,
            "cached shadow max error {max_err}/255 exceeded 1/255 for {rect:?}"
        );
    }
}

static TEST_CUSTOM_NODE: std::sync::LazyLock<CustomNodeId> =
    std::sync::LazyLock::new(CustomNodeId::allocate);
const TEST_CUSTOM_WGSL: &str = r#"
struct TestCustomInst {
    bounds: vec4<f32>,
    color: vec4<f32>,
};
@group(1) @binding(0) var<storage, read> instances: array<TestCustomInst>;
struct VOut {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
};
@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> VOut {
    let inst = instances[instance];
    let c = quad_corner(vertex);
    let pixel = inst.bounds.xy + c * inst.bounds.zw;
    return VOut(pixel_to_ndc(pixel), ui_to_output(inst.color));
}
@fragment
fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    return in.color;
}
"#;

#[derive(Clone, Copy, Debug, PartialEq)]
struct TestColorParams {
    rgb: [f32; 3],
}

impl CustomParamData for TestColorParams {
    fn encode_params(&self, dst: &mut [u8]) -> usize {
        let mut w = ParamWriter::new(dst);
        w.write_f32_array(self.rgb);
        w.finish()
    }

    fn decode_params(src: &[u8]) -> Option<Self> {
        Some(Self {
            rgb: ParamReader::new(src).read_f32_array::<3>()?,
        })
    }
}

#[derive(Default)]
struct TestColorNode {
    pipelines: CustomPipelineSlot,
    bake_buf: Option<CustomStorageBuffer>,
    direct_buf: Option<CustomStorageBuffer>,
    bake_data: Vec<[f32; 8]>,
    direct_data: Vec<[f32; 8]>,
    sorted_direct: Vec<[f32; 8]>,
    bytes: Vec<u8>,
    bake_calls: std::sync::Arc<std::sync::atomic::AtomicU32>,
    direct_calls: std::sync::Arc<std::sync::atomic::AtomicU32>,
}

impl CustomRenderNode for TestColorNode {
    fn prewarm(
        &mut self,
        device: &wgpu::Device,
        info: &CustomRenderInfo<'_>,
        queue: &mut PrewarmQueue,
    ) {
        self.pipelines.prewarm(
            device,
            info,
            queue,
            "test custom node",
            &[info.storage_layout],
            || TEST_CUSTOM_WGSL.to_string(),
            "vs_main",
            "fs_main",
        );
    }

    fn pipelines_ready(&self) -> bool {
        self.pipelines.is_ready()
    }

    fn begin_frame(&mut self) {
        self.bake_data.clear();
        self.direct_data.clear();
        self.sorted_direct.clear();
    }

    fn prepare_bake(
        &mut self,
        device: &wgpu::Device,
        info: &CustomRenderInfo<'_>,
        spec: &CustomDrawSpec<'_>,
    ) -> u32 {
        let _ = self.pipelines.ensure_bake(
            device,
            info,
            "test custom node",
            &[info.storage_layout],
            || TEST_CUSTOM_WGSL.to_string(),
            "vs_main",
            "fs_main",
        );
        self.bake_calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let idx = self.bake_data.len() as u32;
        let b = spec.px_bounds.to_array();
        let p = spec.params::<TestColorParams>().map_or([0.0; 3], |v| v.rgb);
        self.bake_data
            .push([b[0], b[1], b[2], b[3], p[0], p[1], p[2], spec.opacity]);
        idx
    }

    fn upload_bakes(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        info: &CustomRenderInfo<'_>,
        allocs: &mut u64,
    ) {
        self.bytes.clear();
        for row in &self.bake_data {
            for f in row {
                self.bytes.extend_from_slice(&f.to_le_bytes());
            }
        }
        let buf = self.bake_buf.get_or_insert_with(|| {
            *allocs = allocs.saturating_add(1);
            CustomStorageBuffer::new(device, info.storage_layout, "test bake buf", 512)
        });
        buf.upload_bytes(device, queue, info.storage_layout, &self.bytes, allocs);
    }

    fn draw_bake<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, bake_index: u32) {
        pass.set_pipeline(self.pipelines.bake().unwrap());
        pass.set_bind_group(1, self.bake_buf.as_ref().unwrap().bind_group(), &[]);
        pass.draw(0..6, bake_index..bake_index + 1);
    }

    fn prepare_direct(
        &mut self,
        device: &wgpu::Device,
        info: &CustomRenderInfo<'_>,
        spec: &CustomDrawSpec<'_>,
    ) -> u32 {
        let _ = self.pipelines.ensure_direct(
            device,
            info,
            "test custom node",
            &[info.storage_layout],
            || TEST_CUSTOM_WGSL.to_string(),
            "vs_main",
            "fs_main",
        );
        self.direct_calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let idx = self.direct_data.len() as u32;
        let b = spec.px_bounds.to_array();
        let p = spec.params::<TestColorParams>().map_or([0.0; 3], |v| v.rgb);
        self.direct_data
            .push([b[0], b[1], b[2], b[3], p[0], p[1], p[2], spec.opacity]);
        idx
    }

    fn compact_direct(&mut self, slices: &[(u32, u32)]) -> (u32, u32) {
        let start = self.sorted_direct.len() as u32;
        for &(s, c) in slices {
            let a = s as usize;
            self.sorted_direct
                .extend_from_slice(&self.direct_data[a..a + c as usize]);
        }
        (start, self.sorted_direct.len() as u32 - start)
    }

    fn upload_direct(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        info: &CustomRenderInfo<'_>,
        allocs: &mut u64,
    ) {
        self.bytes.clear();
        for row in &self.sorted_direct {
            for f in row {
                self.bytes.extend_from_slice(&f.to_le_bytes());
            }
        }
        let buf = self.direct_buf.get_or_insert_with(|| {
            *allocs = allocs.saturating_add(1);
            CustomStorageBuffer::new(device, info.storage_layout, "test direct buf", 512)
        });
        buf.upload_bytes(device, queue, info.storage_layout, &self.bytes, allocs);
    }

    fn draw_direct<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, start: u32, count: u32) {
        pass.set_pipeline(self.pipelines.direct().unwrap());
        pass.set_bind_group(1, self.direct_buf.as_ref().unwrap().bind_group(), &[]);
        pass.draw(0..6, start..start + count);
    }

    fn estimated_gpu_bytes(&self) -> u64 {
        self.bake_buf.as_ref().map_or(0, CustomStorageBuffer::capacity)
            + self
                .direct_buf
                .as_ref()
                .map_or(0, CustomStorageBuffer::capacity)
    }
}

#[test]
fn moving_a_retained_layer_composites_its_raster_without_reemitting_content() {
    use std::sync::atomic::Ordering;
    let (device, queue) = headless_device();
    let extent = [480u32, 320u32];
    let (tex, view) = create_target(&device, extent);
    let mut renderer = UiRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None);
    let node = TestColorNode::default();
    let content_renders = node.direct_calls.clone();
    renderer.register_custom_node(*TEST_CUSTOM_NODE, Box::new(node));
    let mut driver = CompositorDriver::new(&device, &queue, renderer);
    let panel_at = |offset: [f32; 2]| {
        let mut transforms = TransformTree::new();
        let panel = transforms.push(Some(TransformId::ROOT), offset, [1.0, 1.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(480.0, 320.0), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(0.0, 0.0, 160.0, 120.0), radii: Radii::uniform(10.0), shape: ShapeKind::Squircle,
            fill: [0.2, 0.22, 0.25, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: panel, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::TextRun(TextRun::new(
            "Navigator", Rect::new(12.0, 8.0, 136.0, 20.0), 13.0, [0.95, 0.95, 0.97, 1.0], panel, None, EffectId::ROOT,
        )));
        list.push(DrawCmd::Custom(CustomDraw {
            node: *TEST_CUSTOM_NODE, rect: Rect::new(12.0, 40.0, 64.0, 64.0), cache_key: None, cache_group: 0,
            params: CustomParams::encode(&TestColorParams { rgb: [0.8, 0.3, 0.2] }), extra: None,
            transform: panel, clip: None, effect: EffectId::ROOT,
        }));
        list.layers.push(RetainedLayer {
            id: 1, revision: 1, start: 0, end: 3, transform: panel, clip: None, effect: EffectId::ROOT, reserved_elevated: false,
        });
        SceneTransaction {
            display_list: Arc::new(list), transforms, clips: Default::default(), effects: EffectTree::new(),
            scrolls: ScrollTree::new(), hit_regions: HitTestRegions::default(), dirty_rects: Vec::new(), full_redraw: true,
        }
    };
    let mut frame = |offset: [f32; 2]| {
        let before = content_renders.load(Ordering::Relaxed);
        let draws = driver.render(&device, &queue, &view, extent, 0, Some(&panel_at(offset))).draw_calls;
        (content_renders.load(Ordering::Relaxed) - before, draws)
    };
    let direct = frame([40.0, 30.0]);
    assert!(direct.0 == 1 && direct.1 > 1, "a layer at rest draws its content directly: {direct:?}");
    assert_eq!(frame([52.0, 30.0]), direct, "the first move only learns the layer is moving");
    assert_eq!(frame([64.0, 34.0]), (1, 1), "a stable moving layer renders once into its raster");
    assert_eq!(frame([90.0, 50.0]), (0, 1), "a moved layer composites its raster without re-encoding content");
    let px = readback_rgba8(&device, &queue, &tex, extent);
    let alpha = |x: usize, y: usize| px[(y * extent[0] as usize + x) * 4 + 3];
    assert_eq!((alpha(100, 100), alpha(240, 160), alpha(70, 40)), (255, 255, 0));
    assert_eq!(frame([90.0, 50.0]), direct, "a settled layer draws crisp content directly again");
}

#[test]
fn stopped_retained_layer_repaints_full_panel_on_both_buffers() {
    use std::sync::atomic::Ordering;
    let (device, queue) = headless_device();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let scale = 1.25_f32;
    let extent = [600u32, 400];
    let panel_size = Rect::new(0.0, 0.0, 160.0, 120.0);
    let popup_rect = Rect::new(300.0, 40.0, 140.0, 120.0);

    for with_elevated in [false, true] {
        let mut renderer = UiRenderer::new(&device, &queue, format, SurfaceColorSpace::Srgb, None);
        let node = TestColorNode::default();
        let content_renders = node.direct_calls.clone();
        renderer.register_custom_node(*TEST_CUSTOM_NODE, Box::new(node));
        let mut driver = CompositorDriver::new(&device, &queue, renderer);
        let base_targets = [create_target(&device, extent), create_target(&device, extent)];
        let elev_targets = [create_target(&device, extent), create_target(&device, extent)];

        let build = |offset: [f32; 2], revision: u64, indicator: [f32; 4], dirty: Vec<Rect>, full: bool| {
            let mut transforms = TransformTree::new();
            let panel = transforms.push(Some(TransformId::ROOT), offset, [1.0, 1.0]);
            transforms.resolve();
            let mut list = DisplayList::new(Size::new(extent[0] as f32 / scale, extent[1] as f32 / scale), scale);
            list.push(DrawCmd::QuadSdf {
                rect: panel_size, radii: Radii::uniform(10.0), shape: ShapeKind::Squircle,
                fill: [0.2, 0.22, 0.25, 1.0], border_color: [0.0; 4], border_width: 0.0,
                transform: panel, clip: None, effect: EffectId::ROOT,
            });
            list.push(DrawCmd::QuadSdf {
                rect: Rect::new(10.0, 12.0, 40.0, 40.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
                fill: [0.95, 0.25, 0.2, 1.0], border_color: [0.0; 4], border_width: 0.0,
                transform: panel, clip: None, effect: EffectId::ROOT,
            });
            list.push(DrawCmd::Custom(CustomDraw {
                node: *TEST_CUSTOM_NODE, rect: Rect::new(12.0, 64.0, 36.0, 36.0), cache_key: None, cache_group: 0,
                params: CustomParams::encode(&TestColorParams { rgb: [0.25, 0.65, 0.85] }), extra: None,
                transform: panel, clip: None, effect: EffectId::ROOT,
            }));
            list.push(DrawCmd::QuadSdf {
                rect: Rect::new(120.0, 88.0, 24.0, 20.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
                fill: indicator, border_color: [0.0; 4], border_width: 0.0,
                transform: panel, clip: None, effect: EffectId::ROOT,
            });
            list.layers.push(RetainedLayer {
                id: 1, revision, start: 0, end: 4, transform: panel, clip: None, effect: EffectId::ROOT, reserved_elevated: false,
            });
            if with_elevated {
                let start = list.commands.len();
                list.push(DrawCmd::Popover {
                    outline: ctk_scene::PopupOutline { rect: popup_rect, radius: 12.0, shape: ShapeKind::Squircle, pointer: None },
                    background_clip: ctk_scene::BackgroundClip::BorderBox,
                    fill: [0.18, 0.18, 0.2, 0.85], border_color: [1.0, 1.0, 1.0, 0.12], border_width: 1.0,
                    glass: Some(GlassMode::ElevatedBlur), contrast: None, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
                });
                list.layers.push(RetainedLayer {
                    id: 2, revision: 1, start, end: list.commands.len(),
                    transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT, reserved_elevated: true,
                });
            }
            let mut tx = SceneTransaction { transforms, ..empty_tx(list, ClipTree::new()) };
            tx.dirty_rects = dirty;
            tx.full_redraw = full;
            tx
        };

        let mut step = 0usize;
        let mut present = |tx: &SceneTransaction| {
            let slot = step % 2;
            let age = if step < 2 { 0 } else { 2 };
            let fresh = if with_elevated && step < 2 { 1u8 } else { 0u8 };
            let before = content_renders.load(Ordering::Relaxed);
            let elev: &[_] = if with_elevated { std::slice::from_ref(&elev_targets[slot].1) } else { &[] };
            let out = driver.render_layers(&device, &queue, slot, &base_targets[slot].1, elev, fresh, extent, age, Some(tx));
            step += 1;
            (out, content_renders.load(Ordering::Relaxed) - before)
        };

        let panel_rect = |o: [f32; 2]| panel_size.translate(o[0], o[1]);
        let col_a = [0.2, 0.8, 0.3, 1.0];
        let col_b = [0.95, 0.85, 0.15, 1.0];

        let _ = present(&build([40.0, 30.0], 1, col_a, Vec::new(), true));
        let _ = present(&build([41.4, 30.0], 1, col_a, Vec::new(), true));
        let (_, bake_renders) = present(&build([43.0, 30.0], 1, col_a, vec![panel_rect([41.4, 30.0]).union(panel_rect([43.0, 30.0]))], false));
        assert_eq!(bake_renders, 1, "moving panel bakes its raster once (elevated={with_elevated})");
        let (o_reuse1, reuse1_renders) = present(&build([43.4, 30.0], 1, col_a, vec![panel_rect([43.0, 30.0]).union(panel_rect([43.4, 30.0]))], false));
        assert_eq!(reuse1_renders, 0, "moving panel reuses its raster (elevated={with_elevated})");
        let (o_reuse2, reuse2_renders) = present(&build([44.0, 30.0], 1, col_a, vec![panel_rect([43.4, 30.0]).union(panel_rect([44.0, 30.0]))], false));
        assert_eq!(reuse2_renders, 0, "moving panel keeps reusing its raster (elevated={with_elevated})");
        assert!(!o_reuse1.profile.full_redraw && !o_reuse2.profile.full_redraw);
        let expected_move = panel_rect([43.4, 30.0]).union(panel_rect([44.0, 30.0])).to_pixel_rect(scale, extent).align_16(extent);
        assert_eq!(o_reuse2.profile.present_damage, vec![expected_move],
            "steady motion must not widen damage beyond moved panel (elevated={with_elevated})");

        let final_panel = panel_rect([44.0, 30.0]);
        let (o_stop, stop_renders) = present(&build([44.0, 30.0], 2, col_b, vec![final_panel], false));
        assert_eq!(stop_renders, 1, "stopped panel draws content directly again (elevated={with_elevated})");
        assert!(!o_stop.profile.full_redraw);

        let _ = present(&build([44.0, 30.0], 2, col_b, Vec::new(), false));

        let (ref_base, ref_base_view) = create_target(&device, extent);
        let (ref_elev, ref_elev_view) = create_target(&device, extent);
        let mut ref_renderer = UiRenderer::new(&device, &queue, format, SurfaceColorSpace::Srgb, None);
        ref_renderer.register_custom_node(*TEST_CUSTOM_NODE, Box::new(TestColorNode::default()));
        let mut ref_driver = CompositorDriver::new(&device, &queue, ref_renderer);
        let ref_elevs: &[_] = if with_elevated { std::slice::from_ref(&ref_elev_view) } else { &[] };
        ref_driver.render_layers(&device, &queue, 0, &ref_base_view, ref_elevs, u8::from(with_elevated), extent, 0, Some(&build([44.0, 30.0], 2, col_b, Vec::new(), true)));
        let ref_px = readback_rgba8(&device, &queue, &ref_base, extent);
        let _ = ref_elev;

        for (slot, (tex, _)) in base_targets.iter().enumerate() {
            let got = readback_rgba8(&device, &queue, tex, extent);
            let diffs = got.as_chunks::<4>().0.iter().zip(ref_px.as_chunks::<4>().0).filter(|(a, b)| a != b).count();
            assert_eq!(diffs, 0, "target {slot} must match full redraw pixel by pixel (elevated={with_elevated})");
        }

        let expected_panel_px = final_panel.to_pixel_rect(scale, extent);
        let recorded_union = o_stop.profile.present_damage.iter().fold(ctk_scene::PixelRect::EMPTY, |a, &r| a.union(r));
        assert_eq!(recorded_union.intersect(expected_panel_px), expected_panel_px,
            "stop frame must record full panel in damage history (elevated={with_elevated}): {recorded_union:?} vs {expected_panel_px:?}");
    }
}

#[test]
fn custom_render_node_caches_layer_and_supports_direct_draw() {
    let (device, queue) = headless_device();
    let extent = [256u32, 256u32];
    let (tex, view) = create_target(&device, extent);
    let mut renderer = UiRenderer::new(
        &device,
        &queue,
        wgpu::TextureFormat::Rgba8Unorm,
        SurfaceColorSpace::Srgb,
        None,
    );
    renderer.register_custom_node(*TEST_CUSTOM_NODE, Box::new(TestColorNode::default()));
    let mut driver = CompositorDriver::new(&device, &queue, renderer);

    let make_scene = |step: u64, rgb: [f32; 3], direct_rgb: [f32; 3]| {
        let mut list = DisplayList::new(Size::new(256.0, 256.0), 1.0);
        list.push(DrawCmd::Custom(CustomDraw {
            node: *TEST_CUSTOM_NODE,
            rect: Rect::new(16.0, 16.0, 160.0, 160.0),
            cache_key: Some(step),
            cache_group: 0,
            params: CustomParams::encode(&TestColorParams { rgb }),
            extra: None,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        }));
        list.push(DrawCmd::Custom(CustomDraw {
            node: *TEST_CUSTOM_NODE,
            rect: Rect::new(192.0, 192.0, 48.0, 48.0),
            cache_key: None,
            cache_group: 1,
            params: CustomParams::encode(&TestColorParams { rgb: direct_rgb }),
            extra: None,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        }));
        SceneTransaction {
            display_list: Arc::new(list),
            transforms: TransformTree::new(),
            clips: Default::default(),
            effects: EffectTree::new(),
            scrolls: ScrollTree::new(),
            hit_regions: HitTestRegions::default(),
            dirty_rects: Vec::new(),
            full_redraw: true,
        }
    };

    let tx0 = make_scene(1, [0.9, 0.2, 0.1], [0.1, 0.8, 0.2]);
    let _ = driver.render(&device, &queue, &view, extent, 0, Some(&tx0));
    let px0 = readback_rgba8(&device, &queue, &tex, extent);
    let cached_px0 = &px0[(96 * 256 + 96) * 4..][..4];
    let direct_px0 = &px0[(216 * 256 + 216) * 4..][..4];
    assert!(cached_px0[0] > 210 && cached_px0[1] < 70 && cached_px0[3] == 255);
    assert!(direct_px0[1] > 180 && direct_px0[0] < 60 && direct_px0[3] == 255);

    let p_hit = driver.render(&device, &queue, &view, extent, 0, Some(&tx0));
    assert_eq!(p_hit.alloc_count, 0);
    assert_eq!(px0, readback_rgba8(&device, &queue, &tex, extent));

    let tx1 = make_scene(2, [0.1, 0.3, 0.95], [0.9, 0.8, 0.1]);
    let _ = driver.render(&device, &queue, &view, extent, 0, Some(&tx1));
    let px1 = readback_rgba8(&device, &queue, &tex, extent);
    let cached_px1 = &px1[(96 * 256 + 96) * 4..][..4];
    assert!(cached_px1[2] > 220 && cached_px1[0] < 60);

    let bytes_after_two = driver.renderer.estimated_gpu_bytes();
    for step in 3..15u64 {
        let t = (step as f32) / 15.0;
        let tx = make_scene(step, [t, 1.0 - t, 0.5], [0.2, t, 0.8]);
        let prof = driver.render(&device, &queue, &view, extent, 0, Some(&tx));
        assert_eq!(prof.alloc_count, 0, "custom cache allocated on step {step}");
    }
    assert_eq!(driver.renderer.estimated_gpu_bytes(), bytes_after_two);

    for space in [crate::ChromeWorkingSpace::Rec2100Pq, crate::ChromeWorkingSpace::Srgb] {
        driver.composition.set_color_policy(space, Default::default());
        let tx = make_scene(14, [0.25, 0.50, 0.75], [0.25, 0.50, 0.75]);
        driver.render(&device, &queue, &view, extent, 0, Some(&tx));
        let pixels = readback_rgba8(&device, &queue, &tex, extent);
        for (x, y) in [(96, 96), (216, 216)] {
            let got = px_at(&pixels, extent[0], x, y);
            assert!(got.iter().zip([64, 128, 191, 255]).all(|(v, w)| v.abs_diff(w) <= 2), "{space:?} at {x},{y}: {got:?}");
        }
    }

}

#[test]
fn custom_cache_releases_undrawn_entries_and_respects_budget_and_cap() {
    use std::sync::atomic::Ordering;

    let (device, queue) = headless_device();
    let extent = [256u32, 256u32];
    let (tex, view) = create_target(&device, extent);
    let mut renderer = UiRenderer::new(
        &device,
        &queue,
        wgpu::TextureFormat::Rgba8Unorm,
        SurfaceColorSpace::Srgb,
        None,
    );
    let node = TestColorNode::default();
    let bake_calls = node.bake_calls.clone();
    renderer.register_custom_node(*TEST_CUSTOM_NODE, Box::new(node));
    assert!(!renderer.pipelines_ready());
    renderer.prewarm_pipelines(&device).run();
    assert!(renderer.pipelines_ready());

    let baseline_in_use = renderer.layer_cache.in_use_bytes();
    let baseline_total = renderer.layer_cache.total_bytes();
    let mut driver = CompositorDriver::new(&device, &queue, renderer);

    let make_tx = |cmds: Vec<DrawCmd>, full_redraw: bool, dirty_rects: Vec<Rect>| {
        let mut list = DisplayList::new(Size::new(256.0, 256.0), 1.0);
        for cmd in cmds {
            list.push(cmd);
        }
        SceneTransaction {
            display_list: Arc::new(list),
            transforms: TransformTree::new(),
            clips: Default::default(),
            effects: EffectTree::new(),
            scrolls: ScrollTree::new(),
            hit_regions: HitTestRegions::default(),
            dirty_rects,
            full_redraw,
        }
    };
    let custom_cmd = |rect: Rect, key: u64, rgb: [f32; 3]| {
        DrawCmd::Custom(CustomDraw {
            node: *TEST_CUSTOM_NODE,
            rect,
            cache_key: Some(key),
            cache_group: 0,
            params: CustomParams::encode(&TestColorParams { rgb }),
            extra: None,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        })
    };

    let open_tx = make_tx(
        vec![custom_cmd(Rect::new(16.0, 16.0, 160.0, 160.0), 1, [0.9, 0.2, 0.1])],
        true,
        Vec::new(),
    );
    driver.render(&device, &queue, &view, extent, 0, Some(&open_tx));
    assert_eq!(driver.renderer.custom_cache_len(), 1);
    assert!(driver.renderer.layer_cache.in_use_bytes() > baseline_in_use);
    assert_eq!(bake_calls.load(Ordering::Relaxed), 1);

    let inc_tx = make_tx(
        vec![
            custom_cmd(Rect::new(16.0, 16.0, 160.0, 160.0), 1, [0.9, 0.2, 0.1]),
            DrawCmd::QuadSdf {
                rect: Rect::new(200.0, 200.0, 40.0, 40.0),
                radii: Radii::ZERO,
                shape: ShapeKind::Squircle,
                fill: [0.1, 0.8, 0.2, 1.0],
                border_color: Color::TRANSPARENT.to_array(),
                border_width: 0.0,
                transform: TransformId::ROOT,
                clip: None,
                effect: EffectId::ROOT,
            },
        ],
        false,
        vec![Rect::new(200.0, 200.0, 40.0, 40.0)],
    );
    for _ in 0..8 {
        let p = driver.render(&device, &queue, &view, extent, 1, Some(&inc_tx));
        assert!(!p.full_redraw);
        assert_eq!(driver.renderer.custom_cache_len(), 1);
    }
    driver.render(&device, &queue, &view, extent, 0, Some(&open_tx));
    assert_eq!(bake_calls.load(Ordering::Relaxed), 1);

    let empty_tx = make_tx(Vec::new(), true, Vec::new());
    driver.render(&device, &queue, &view, extent, 0, Some(&empty_tx));
    assert_eq!(driver.renderer.custom_cache_len(), 0);
    assert_eq!(driver.renderer.layer_cache.in_use_bytes(), baseline_in_use);
    for _ in 0..6 {
        driver.render(&device, &queue, &view, extent, 0, Some(&empty_tx));
    }
    assert_eq!(driver.renderer.layer_cache.total_bytes(), baseline_total);

    let mut twelve_cmds = Vec::new();
    for i in 0..12u64 {
        let col = (i % 4) as f32;
        let row = (i / 4) as f32;
        let rgb = [
            if i % 3 == 0 { 0.9 } else { 0.15 },
            if i % 3 == 1 { 0.9 } else { 0.15 },
            if i % 3 == 2 { 0.9 } else { 0.15 },
        ];
        twelve_cmds.push(custom_cmd(
            Rect::new(col * 64.0 + 4.0, row * 80.0 + 4.0, 56.0, 56.0),
            100 + i,
            rgb,
        ));
    }
    let twelve_tx = make_tx(twelve_cmds, true, Vec::new());
    driver.render(&device, &queue, &view, extent, 0, Some(&twelve_tx));
    assert!(driver.renderer.custom_cache_len() <= 8);
    assert!(
        driver.renderer.layer_cache.total_bytes() <= driver.renderer.layer_cache.budget_bytes()
    );
    let px = readback_rgba8(&device, &queue, &tex, extent);
    for i in 0..12usize {
        let cx = (i % 4) * 64 + 32;
        let cy = (i / 4) * 80 + 32;
        let off = (cy * extent[0] as usize + cx) * 4;
        let expected_channel = i % 3;
        assert!(
            px[off + expected_channel] > 200 && px[off + 3] == 255,
            "tile {i} at ({cx},{cy}) rendered {:?}, expected channel {expected_channel}",
            &px[off..off + 4]
        );
    }

    let pq_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("pq budget test target"),
        size: wgpu::Extent3d {
            width: extent[0],
            height: extent[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgb10a2Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let pq_view = pq_tex.create_view(&wgpu::TextureViewDescriptor::default());
    let mut pq_renderer = UiRenderer::new(
        &device,
        &queue,
        wgpu::TextureFormat::Rgb10a2Unorm,
        SurfaceColorSpace::Bt2100Pq,
        None,
    );
    pq_renderer.register_custom_node(*TEST_CUSTOM_NODE, Box::new(TestColorNode::default()));
    let pq_baseline = pq_renderer.layer_cache.total_bytes();
    let mut pq_driver = CompositorDriver::new(&device, &queue, pq_renderer);

    let huge_cmds: Vec<DrawCmd> = (0..10u64)
        .map(|i| custom_cmd(Rect::new(0.0, 0.0, 1022.0, 1022.0), 500 + i, [0.5, 0.4, 0.3]))
        .collect();
    let huge_tx = make_tx(huge_cmds, true, Vec::new());
    pq_driver.render(&device, &queue, &pq_view, extent, 0, Some(&huge_tx));
    assert!(
        pq_driver.renderer.layer_cache.total_bytes()
            <= pq_driver.renderer.layer_cache.budget_bytes(),
        "PQ custom cache exceeded 64 MiB budget: {} > {}",
        pq_driver.renderer.layer_cache.total_bytes(),
        pq_driver.renderer.layer_cache.budget_bytes()
    );
    for _ in 0..6 {
        pq_driver.render(&device, &queue, &pq_view, extent, 0, Some(&empty_tx));
    }
    assert_eq!(pq_driver.renderer.custom_cache_len(), 0);
    assert_eq!(pq_driver.renderer.layer_cache.total_bytes(), pq_baseline);
}

#[test]
fn aabb_clipped_quads_and_occluded_interiors_match_reference() {
    let (device, queue) = headless_device();
    let extent = [256u32, 256u32];
    let (tex, view) = create_target(&device, extent);
    let renderer = UiRenderer::new(
        &device,
        &queue,
        wgpu::TextureFormat::Rgba8Unorm,
        SurfaceColorSpace::Srgb,
        None,
    );
    let mut driver = CompositorDriver::new(&device, &queue, renderer);

    let mut clips = ctk_scene::ClipTree::new();
    let aabb_clip = clips.push(ctk_scene::ClipNode {
        parent: None,
        rect: Rect::new(32.0, 32.0, 160.0, 160.0),
        radii: Radii::ZERO,
        shape: ShapeKind::Squircle,
        transform: TransformId::ROOT,
    });

    let mut list = DisplayList::new(Size::new(256.0, 256.0), 1.0);
    list.push(DrawCmd::QuadSdf {
        rect: Rect::new(16.0, 16.0, 224.0, 224.0),
        radii: Radii::ZERO,
        shape: ShapeKind::Squircle,
        fill: [0.15, 0.25, 0.45, 0.9],
        border_color: Color::TRANSPARENT.to_array(),
        border_width: 0.0,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    });
    list.push(DrawCmd::QuadSdf {
        rect: Rect::new(20.0, 48.0, 184.0, 64.0),
        radii: Radii::uniform(12.0),
        shape: ShapeKind::Squircle,
        fill: [0.85, 0.35, 0.20, 1.0],
        border_color: [1.0, 1.0, 1.0, 1.0],
        border_width: 2.0,
        transform: TransformId::ROOT,
        clip: Some(aabb_clip),
        effect: EffectId::ROOT,
    });
    list.push(DrawCmd::QuadSdf {
        rect: Rect::new(200.0, 200.0, 40.0, 40.0),
        radii: Radii::uniform(6.0),
        shape: ShapeKind::Squircle,
        fill: [0.0, 1.0, 0.0, 1.0],
        border_color: Color::TRANSPARENT.to_array(),
        border_width: 0.0,
        transform: TransformId::ROOT,
        clip: Some(aabb_clip),
        effect: EffectId::ROOT,
    });
    list.push(DrawCmd::QuadSdf {
        rect: Rect::new(64.0, 64.0, 96.0, 96.0),
        radii: Radii::ZERO,
        shape: ShapeKind::Squircle,
        fill: [0.20, 0.70, 0.35, 1.0],
        border_color: Color::TRANSPARENT.to_array(),
        border_width: 0.0,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    });

    let tx = SceneTransaction {
        display_list: Arc::new(list),
        transforms: TransformTree::new(),
        clips,
        effects: EffectTree::new(),
        scrolls: ScrollTree::new(),
        hit_regions: HitTestRegions::default(),
        dirty_rects: Vec::new(),
        full_redraw: true,
    };
    driver.render(&device, &queue, &view, extent, 0, Some(&tx));
    let px = readback_rgba8(&device, &queue, &tex, extent);

    let at = |x: usize, y: usize| -> [u8; 4] {
        let i = (y * extent[0] as usize + x) * 4;
        [px[i], px[i + 1], px[i + 2], px[i + 3]]
    };

    let outside_clip_left = at(24, 80);
    assert!(
        outside_clip_left[2] > outside_clip_left[0] && outside_clip_left[3] > 200,
        "clipped quad leaked left of AABB clip: {outside_clip_left:?}"
    );
    let inside_clipped_red = at(48, 80);
    assert!(
        inside_clipped_red[0] > 180 && inside_clipped_red[1] < 120 && inside_clipped_red[3] == 255,
        "clipped quad interior missing: {inside_clipped_red:?}"
    );
    let culled_spot = at(216, 216);
    assert!(
        culled_spot[1] < 90 && culled_spot[2] > 90,
        "fully clipped-out green quad leaked: {culled_spot:?}"
    );
    let occluded_green = at(112, 112);
    assert!(
        occluded_green[1] > 160 && occluded_green[0] < 80 && occluded_green[3] == 255,
        "opaque occluder failed: {occluded_green:?}"
    );
    let surrounding_blue = at(24, 24);
    assert!(
        surrounding_blue[2] > 90 && surrounding_blue[1] < 80,
        "surrounding quad around occluder corrupted: {surrounding_blue:?}"
    );
}

#[test]
fn a_letter_without_a_font_leaves_its_place_empty_while_a_font_is_awaited() {
    let (device, _) = headless_device();
    let mut atlas = crate::text::GlyphAtlas::new(&device);
    let run = TextRun::new("A\u{378}B", Rect::new(0.0, 0.0, 400.0, 40.0), 20.0, [1.0; 4], TransformId::ROOT, None, EffectId::ROOT);
    let mut shape = |awaits_font| {
        atlas.set_letter_finder(std::sync::Arc::new(move |_, text, _| { assert_eq!(text, "A\u{378}B"); awaits_font }));
        atlas.shape_text_run(&run, 1.0).glyphs.iter().map(|glyph| (glyph.glyph_id == 0, glyph.x_px)).collect::<Vec<_>>()
    };
    let boxed = shape(false);
    assert_eq!(boxed.iter().map(|(missing, _)| *missing).collect::<Vec<_>>(), [false, true, false]);
    assert_eq!(shape(true), [boxed[0], boxed[2]]);
    assert_eq!(shape(false), boxed);
    let short = TextRun { rect: Rect::new(0.0, 0.0, 60.0, 40.0), truncate: ctk_scene::TextTruncate::Ellipsis, max_lines: Some(1), ..TextRun::new("A\u{378}B, a longer name", run.rect, 20.0, [1.0; 4], TransformId::ROOT, None, EffectId::ROOT) };
    atlas.set_letter_finder(std::sync::Arc::new(|_, text, _| { assert!(text.starts_with("A\u{378}") && text.ends_with('…'), "{text}"); true }));
    assert!(atlas.shape_text_run(&short, 1.0).glyphs.iter().all(|glyph| glyph.glyph_id != 0));
    atlas.set_letter_finder(std::sync::Arc::new(|_, text, _| panic!("{text} has all its letters")));
    atlas.shape_text_run(&TextRun { text: "Line art".into(), ..run }, 1.0);
}

#[test]
fn ellipsized_text_draws_only_what_fits_down_to_nothing() {
    let (device, _) = headless_device();
    let mut atlas = crate::text::GlyphAtlas::new(&device);
    let mut shaper = crate::TextShaper::default();
    let run = |text: &str, width: f32, truncate| {
        TextRun::new(text, Rect::new(0.0, 0.0, width, 20.0), 14.0, [1.0; 4], TransformId::ROOT, None, EffectId::ROOT)
            .with_max_lines(Some(1))
            .with_truncate(truncate)
    };
    for scale in [1.0, 2.0] {
        let mut advance = |text: &str| shaper.layout(text, run(text, 0.0, TextTruncate::Ellipsis).style(), scale, ctk_scene::TextAlign::Start, None).width() / scale;
        let (ellipsis, name) = (advance("…"), advance("Capy Canvas"));
        let mut glyphs = |width: f32, truncate| -> Vec<u16> {
            atlas.shape_text_run(&run("Capy Canvas", width, truncate), scale).glyphs.iter().map(|glyph| glyph.glyph_id).collect()
        };
        let whole = glyphs(0.0, TextTruncate::None);
        assert_eq!(whole.len(), "Capy Canvas".len(), "text without an ellipsis is not limited by an empty box");
        assert_eq!(glyphs(name, TextTruncate::Ellipsis), whole, "an exact fit keeps every letter");
        let only = glyphs(ellipsis, TextTruncate::Ellipsis);
        assert_eq!(only.len(), 1, "an exact fit keeps the ellipsis");
        let shortened = glyphs(name - 2.0, TextTruncate::Ellipsis);
        assert!(shortened.len() < whole.len() && shortened.last() == only.last(), "{shortened:?}");
        for width in [0.25, ellipsis * 0.5, ellipsis - 1.0] {
            assert!(glyphs(width, TextTruncate::Ellipsis).is_empty(), "{width} of {ellipsis}");
        }
    }
}

#[test]
fn glyph_atlas_makes_room_for_new_text_by_dropping_glyphs_earlier_frames_drew() {
    let (device, queue) = headless_device();
    let mut atlas = crate::text::GlyphAtlas::new(&device);
    let draw = |atlas: &mut crate::text::GlyphAtlas, size: f32| {
        let run = TextRun::new(
            "ABCDEFGHIJKLMNOPQRSTUVWXYZ",
            Rect::new(0.0, 0.0, 8192.0, size * 2.0),
            size,
            [1.0; 4],
            TransformId::ROOT,
            None,
            EffectId::ROOT,
        );
        let shaped = atlas.shape_text_run(&run, 1.0).glyphs.clone();
        let placed = shaped
            .iter()
            .filter_map(|sg| atlas.placed_glyph(&queue, sg.font_id, sg.glyph_id, sg.size_px, [sg.x_px, sg.y_px], ctk_scene::Rotation::IDENTITY))
            .map(|(_, cached, _)| cached.uv)
            .collect::<Vec<_>>();
        (shaped.len(), placed)
    };
    for step in 0..24 {
        atlas.begin_frame();
        let size = 96.0 + step as f32 * 4.0;
        let (shaped, placed) = draw(&mut atlas, size);
        assert_eq!(placed.len(), shaped, "letters at {size} px went missing once the atlas filled");
    }

    atlas.begin_frame();
    let (_, kept) = draw(&mut atlas, 96.0);
    let overflow = (0..24).find(|step| {
        let (shaped, placed) = draw(&mut atlas, 120.0 + *step as f32 * 4.0);
        placed.len() < shaped
    });
    let overflow = overflow.expect("one frame of every size fills the atlas");
    assert_eq!(draw(&mut atlas, 96.0).1, kept, "a glyph drawn this frame moved");

    atlas.begin_frame();
    let size = 120.0 + overflow as f32 * 4.0;
    let (shaped, placed) = draw(&mut atlas, size);
    assert_eq!(placed.len(), shaped, "letters that missed a full frame stayed missing at {size} px");
}

#[test]
fn glyph_hinting_cache_rasterizes_popup_runs_cleanly() {
    let (device, queue) = headless_device();
    let mut atlas = crate::text::GlyphAtlas::new(&device);
    let labels = [
        ("New Document", "Ctrl+N"),
        ("Open…", "Ctrl+O"),
        ("Save", "Ctrl+S"),
        ("Save As…", "Ctrl+Shift+S"),
        ("Export…", "Ctrl+Shift+E"),
        ("Undo", "Ctrl+Z"),
        ("Redo", "Ctrl+Shift+Z"),
        ("Preferences", "Ctrl+,"),
    ];
    for &scale in &[1.0_f32, 2.0_f32] {
        for (i, (label, shortcut)) in labels.iter().enumerate() {
            let r0 = TextRun::new(
                *label,
                Rect::new(12.0, 8.0 + i as f32 * 28.0, 140.0, 15.0),
                12.0,
                [1.0; 4],
                TransformId::ROOT,
                None,
                EffectId::ROOT,
            );
            let r1 = TextRun::new(
                *shortcut,
                Rect::new(152.0, 8.0 + i as f32 * 28.0, 72.0, 14.0),
                11.0,
                [0.8, 0.8, 0.8, 1.0],
                TransformId::ROOT,
                None,
                EffectId::ROOT,
            );
            for run in [&r0, &r1] {
                let shaped = atlas.shape_text_run(run, scale).glyphs.clone();
                assert!(!shaped.is_empty());
                for sg in shaped {
                    let _ = atlas.placed_glyph(&queue, sg.font_id, sg.glyph_id, sg.size_px, [sg.x_px, sg.y_px], ctk_scene::Rotation::IDENTITY);
                }
            }
        }
    }
    let shapes_after = atlas.shape_count();
    let rasters_after = atlas.raster_count();
    assert!(rasters_after > 30);
    let repeat = TextRun::new(
        "Save As…",
        Rect::new(12.0, 92.0, 140.0, 15.0),
        12.0,
        [1.0; 4],
        TransformId::ROOT,
        None,
        EffectId::ROOT,
    );
    let shaped = atlas.shape_text_run(&repeat, 1.0).glyphs.clone();
    for sg in shaped {
        let _ = atlas.placed_glyph(&queue, sg.font_id, sg.glyph_id, sg.size_px, [sg.x_px, sg.y_px], ctk_scene::Rotation::IDENTITY);
    }
    assert_eq!(atlas.shape_count(), shapes_after);
    assert_eq!(atlas.raster_count(), rasters_after);
}

#[test]
fn window_corner_mask_clips_floating_corners_and_preserves_square_windows() {
    let (device, queue) = headless_device();
    let extent = [128u32, 128];
    let (tex, view) = create_target(&device, extent);
    let renderer = UiRenderer::new(
        &device,
        &queue,
        wgpu::TextureFormat::Rgba8Unorm,
        SurfaceColorSpace::Srgb,
        None,
    );
    let mut driver = CompositorDriver::new(&device, &queue, renderer);

    let make_scene = |corner_radius: f32, full_redraw: bool, dirty_rects: Vec<Rect>| {
        let mut list = DisplayList::new(Size::new(128.0, 128.0), 1.0)
            .with_corner_radius(corner_radius);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(0.0, 0.0, 128.0, 128.0),
            radii: Radii::ZERO,
            shape: ShapeKind::Squircle,
            fill: [1.0, 0.0, 0.0, 1.0],
            border_color: [0.0; 4],
            border_width: 0.0,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        SceneTransaction {
            display_list: Arc::new(list),
            transforms: TransformTree::new(),
            clips: Default::default(),
            effects: EffectTree::new(),
            scrolls: ScrollTree::new(),
            hit_regions: HitTestRegions::default(),
            dirty_rects,
            full_redraw,
        }
    };

    let at = |buf: &[u8], x: u32, y: u32| -> [u8; 4] {
        let i = ((y * extent[0] + x) * 4) as usize;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    };

    let tx_round = make_scene(12.0, true, Vec::new());
    let round_prof = driver.render(&device, &queue, &view, extent, 0, Some(&tx_round));
    let round_px = readback_rgba8(&device, &queue, &tex, extent);
    for (x, y) in [(0, 0), (127, 0), (0, 127), (127, 127)] {
        assert_eq!(at(&round_px, x, y), [0, 0, 0, 0], "corner ({x},{y}) not transparent");
    }
    for (x, y) in [(64, 0), (0, 64), (127, 64), (64, 127), (64, 64)] {
        assert_eq!(at(&round_px, x, y), [255, 0, 0, 255], "interior/edge ({x},{y}) altered");
    }
    let arc_before = at(&round_px, 3, 3);
    assert!(arc_before[3] > 0 && arc_before[3] < 255, "arc pixel not anti-aliased: {arc_before:?}");
    assert!((arc_before[0] as i32 - arc_before[3] as i32).abs() <= 1);

    let tx_mid_damage = make_scene(12.0, false, vec![Rect::new(40.0, 40.0, 48.0, 48.0)]);
    let mid_prof = driver.render(&device, &queue, &view, extent, 1, Some(&tx_mid_damage));
    let mid_px = readback_rgba8(&device, &queue, &tex, extent);
    assert_eq!(at(&mid_px, 3, 3), arc_before, "unrelated partial damage darkened corner arc");

    let tx_corner_damage = make_scene(12.0, false, vec![Rect::new(104.0, 0.0, 24.0, 24.0)]);
    let corner_prof = driver.render(&device, &queue, &view, extent, 1, Some(&tx_corner_damage));
    let corner_px = readback_rgba8(&device, &queue, &tex, extent);
    assert_eq!(at(&corner_px, 127, 0), [0, 0, 0, 0]);
    let tr_arc = at(&corner_px, 124, 3);
    assert!(tr_arc[3] > 0 && tr_arc[3] < 255, "top-right arc pixel lost on partial damage: {tr_arc:?}");
    assert_eq!(
        corner_prof.draw_calls,
        mid_prof.draw_calls + 1,
        "corner mask should run only when partial damage intersects a corner"
    );

    let tx_square = make_scene(0.0, true, Vec::new());
    let sq_prof = driver.render(&device, &queue, &view, extent, 0, Some(&tx_square));
    let sq_px = readback_rgba8(&device, &queue, &tex, extent);
    for (x, y) in [(0, 0), (127, 0), (0, 127), (127, 127)] {
        assert_eq!(at(&sq_px, x, y), [255, 0, 0, 255], "square corner ({x},{y}) clipped");
    }
    assert_eq!(
        round_prof.draw_calls,
        sq_prof.draw_calls + 1,
        "zero radius should skip corner mask pass"
    );

    driver.renderer.set_clips_window(false);
    driver.render(&device, &queue, &view, extent, 0, Some(&tx_round));
    let composed_px = readback_rgba8(&device, &queue, &tex, extent);
    for (x, y) in [(0, 0), (3, 3), (124, 3), (127, 127)] {
        assert_eq!(at(&composed_px, x, y), [255, 0, 0, 255], "the canvas clips a composed UI once, so the UI keeps corner ({x},{y})");
    }
}

fn empty_tx(list: DisplayList, clips: ClipTree) -> SceneTransaction {
    SceneTransaction {
        display_list: Arc::new(list),
        transforms: TransformTree::new(),
        clips,
        effects: EffectTree::new(),
        scrolls: ScrollTree::new(),
        hit_regions: HitTestRegions::default(),
        dirty_rects: Vec::new(),
        full_redraw: true,
    }
}

fn px_at(buf: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * width + x) * 4) as usize;
    [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
}

#[test]
fn monitor_blending_changes_one_full_frame_then_preserves_damage_and_popup_alpha() {
    use crate::ChromeWorkingSpace::{Rec2100Pq, Srgb};
    let (device, queue) = headless_device();
    let extent = [96, 32];
    let (tex, view) = create_target(&device, extent);
    let renderer = UiRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None);
    let mut driver = CompositorDriver::new(&device, &queue, renderer);
    let scene = |left: f32| {
        let mut list = DisplayList::new(Size::new(96., 32.), 1.);
        for (x, w, fill) in [
            (0., 64., [1.; 4]),
            (0., 32., [0., 0., 0., left]),
            (32., 32., [0., 0., 0., 0.25]),
            (64., 32., [0.8, 0.4, 0.2, 0.5]),
        ] {
            list.push(DrawCmd::QuadSdf { rect: Rect::new(x, 0., w, 32.), radii: Radii::uniform(0.),
                shape: ShapeKind::Squircle, fill, border_color: [0.; 4], border_width: 0.,
                transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT });
        }
        let mut tx = empty_tx(list, ClipTree::new());
        tx.full_redraw = false;
        tx.dirty_rects.push(Rect::new(0., 0., 16., 16.));
        tx
    };
    let mut check = |space, output, tx: &SceneTransaction, age, full, expected: [[u8; 4]; 3]| {
        driver.composition.set_color_policy(space, output);
        let profile = driver.render(&device, &queue, &view, extent, age, Some(tx));
        assert_eq!(profile.full_redraw, full);
        let pixels = readback_rgba8(&device, &queue, &tex, extent);
        for (x, want) in [8, 48, 80].into_iter().zip(expected) {
            let got = px_at(&pixels, extent[0], x, 8);
            assert!(got.iter().zip(want).all(|(v, w)| v.abs_diff(w) <= 2), "{space:?} at {x}: {got:?}, expected {want:?}");
        }
    };
    let transparent = [102, 51, 26, 128];
    check(Srgb, Default::default(), &scene(0.5), 0, true, [[128, 128, 128, 255], [191, 191, 191, 255], transparent]);
    check(Rec2100Pq, Default::default(), &scene(0.5), 1, true, [[59, 59, 59, 255], [133, 133, 133, 255], transparent]);
    check(Rec2100Pq, Default::default(), &scene(0.75), 1, false, [[14, 14, 14, 255], [133, 133, 133, 255], transparent]);
    check(Srgb, Default::default(), &scene(0.5), 1, true, [[128, 128, 128, 255], [191, 191, 191, 255], transparent]);
    let gamma22 = crate::ChromeOutput { primaries: crate::OutputPrimaries::Srgb, transfer: crate::OutputTransfer::Gamma22 };
    check(Rec2100Pq, gamma22, &scene(0.5), 1, true, [[61, 61, 61, 255], [132, 132, 132, 255], [101, 51, 27, 128]]);
    check(Rec2100Pq, gamma22, &scene(0.75), 1, false, [[22, 22, 22, 255], [132, 132, 132, 255], [101, 51, 27, 128]]);
    let p3 = crate::ChromeOutput { primaries: crate::OutputPrimaries::DisplayP3, transfer: crate::OutputTransfer::Gamma28 };
    check(Rec2100Pq, p3, &scene(0.5), 1, true, [[83, 83, 83, 255], [152, 152, 152, 255], [101, 65, 44, 128]]);

}

#[test]
fn a_menu_and_a_tooltip_draw_on_every_surface_format_whichever_format_the_ui_pipelines_were_built_for() {
    use wgpu::TextureFormat::{Bgra8Unorm, Bgra8UnormSrgb, Rgba8Unorm, Rgba8UnormSrgb};
    let (device, queue) = headless_device();
    let extent = [48u32, 32];
    let popup = |fill: [f32; 4]| {
        let mut list = DisplayList::new(Size::new(48., 32.), 1.);
        list.push(DrawCmd::QuadSdf { rect: Rect::new(0., 0., 48., 32.), radii: Radii::uniform(0.),
            shape: ShapeKind::Squircle, fill, border_color: [0.; 4], border_width: 0.,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT });
        empty_tx(list, ClipTree::new())
    };
    let popups = [("menu", popup([0.8, 0.4, 0.2, 1.0]), [204u8, 102, 51, 255]), ("tooltip", popup([0.1, 0.5, 0.9, 1.0]), [26, 128, 230, 255])];
    for renderer_format in [Rgba8Unorm, Bgra8Unorm, Rgba8UnormSrgb, Bgra8UnormSrgb] {
        let mut renderer = UiRenderer::new(&device, &queue, renderer_format, SurfaceColorSpace::Srgb, None);
        for surface_format in [Bgra8Unorm, Rgba8Unorm, Bgra8UnormSrgb, Rgba8UnormSrgb] {
            for (slot, scene, expected) in &popups {
                let context = format!("{slot} on {surface_format:?} with pipelines for {renderer_format:?}");
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("popup surface"), size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
                    mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: surface_format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC, view_formats: &[],
                });
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                let mut composition = crate::SurfaceComposition::new(surface_format);
                let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
                composition.select(&mut renderer, &device);
                renderer.prepare_scene(&device, &queue, scene, extent, None);
                let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
                let redraw = [ctk_scene::PixelRect::full(extent)];
                composition.encode(&renderer, &device, &mut encoder, crate::PassTarget { view: &view, redraw_rects: &redraw, is_full: true }, None);
                queue.submit([encoder.finish()]);
                let invalid = pollster::block_on(validation.pop());
                assert!(invalid.is_none(), "{context}: {invalid:?}");
                let mut pixel = px_at(&readback_rgba8(&device, &queue, &texture, extent), extent[0], 24, 16);
                if matches!(surface_format, Bgra8Unorm | Bgra8UnormSrgb) { pixel.swap(0, 2); }
                assert!(pixel.iter().zip(expected).all(|(got, want)| got.abs_diff(*want) <= 2), "{context}: drew {pixel:?}, expected {expected:?}");
            }
        }
    }
}

#[test]
fn a_rotated_surface_receives_the_logical_scene_and_its_damage_turned_into_buffer_orientation() {
    let (device, queue) = headless_device();
    let (logical, buffer) = ([96, 32], [32, 96]);
    let (tex, view) = create_target(&device, buffer);
    let renderer = UiRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None);
    let mut driver = CompositorDriver::new(&device, &queue, renderer);
    assert!(driver.composition.set_rotation(1));
    let strip = |fill: [f32; 4], full: bool| {
        let mut list = DisplayList::new(Size::new(96., 32.), 1.);
        list.push(DrawCmd::QuadSdf { rect: Rect::new(0., 0., 16., 32.), radii: Radii::uniform(0.),
            shape: ShapeKind::Squircle, fill, border_color: [0.; 4], border_width: 0.,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT });
        let mut tx = empty_tx(list, ClipTree::new());
        tx.full_redraw = full;
        tx.dirty_rects.push(Rect::new(0., 0., 16., 16.));
        tx
    };
    assert!(driver.render(&device, &queue, &view, logical, 0, Some(&strip([1., 0., 0., 1.], true))).full_redraw);
    let pixels = readback_rgba8(&device, &queue, &tex, buffer);
    assert_eq!(px_at(&pixels, buffer[0], 15, 8), [255, 0, 0, 255]);
    assert_eq!(px_at(&pixels, buffer[0], 15, 80)[3], 0);
    let profile = driver.render(&device, &queue, &view, logical, 1, Some(&strip([0., 0., 1., 1.], false)));
    assert!(!profile.full_redraw);
    let pixels = readback_rgba8(&device, &queue, &tex, buffer);
    assert_eq!(px_at(&pixels, buffer[0], 24, 8), [0, 0, 255, 255]);
    assert_eq!(px_at(&pixels, buffer[0], 7, 8), [255, 0, 0, 255]);
    assert_eq!(crate::rotate_to_buffer(ctk_scene::PixelRect::new(0, 0, 16, 16), logical, 1), ctk_scene::PixelRect::new(16, 0, 16, 16));
}

fn contrast(ink: f32, side: ctk_scene::ContrastSide, step: Option<(f32, ctk_scene::StepDirection)>) -> ctk_scene::GlassContrast {
    ctk_scene::GlassContrast { ink, side, gap: 0.32, floor: 0.32, headroom: 0.0, chroma_falloff: 0.6, chroma_cut: 0.0,
        step: step.map(|(magnitude, prefer)| ctk_scene::ContrastStep { magnitude, prefer, mode: ctk_scene::StepMode::Probed }) }
}

fn contrast_panel(rect: Rect, mode: GlassMode, tint: [f32; 4], contrast: ctk_scene::GlassContrast) -> DrawCmd {
    DrawCmd::GlassPanel { rect, radii: Radii::uniform(12.), shape: ShapeKind::Squircle, tint, border_color: [0.; 4], border_width: 0.,
        mode, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT, contrast: Some(contrast) }
}

#[test]
fn contrast_glass_classification_emits_unsnapped_probe_bounds() {
    use ctk_scene::{ContrastSide::Lighter, StepDirection::AwayFromInk};
    let mut list = DisplayList::new(Size::new(51.2, 51.2), 1.25);
    list.push(contrast_panel(Rect::new(4., 6., 40., 36.), GlassMode::CanvasBlur, [0.5, 0.5, 0.5, 1.],
        contrast(0.302748, Lighter, Some((0.0812, AwayFromInk)))));
    let out = crate::classify_glass(&empty_tx(list, ClipTree::new()), [64, 64]);
    assert_eq!(out.masks.len(), 1);
    assert_eq!(out.masks[0].probe, [5.0, 7.5, 50.0, 45.0]);
}

#[test]
fn still_contrast_glass_leaves_its_body_to_the_canvas_and_falls_back_to_its_tint() {
    let (device, queue) = headless_device();
    let extent = [64, 64];
    let (texture, view) = create_target(&device, extent);
    let renderer = UiRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None);
    let mut driver = CompositorDriver::new(&device, &queue, renderer);
    let rule = contrast(0.302748, ctk_scene::ContrastSide::Lighter, None);
    let tint = [128. / 255., 64. / 255., 32. / 255., 1.];
    let mut list = DisplayList::new(Size::new(64., 64.), 1.);
    list.push(contrast_panel(Rect::new(0., 0., 64., 64.), GlassMode::CanvasBlur, tint, rule));
    let tx = empty_tx(list, ClipTree::new());
    driver.render(&device, &queue, &view, extent, 0, Some(&tx));
    assert_eq!(px_at(&readback_rgba8(&device, &queue, &texture, extent), extent[0], 32, 32), [0; 4]);
    assert_eq!(crate::classify_glass(&tx, extent).fallbacks[0].color, tint);
}

#[test]
fn glass_over_an_opaque_screen_fades_in_the_interface_above_a_full_strength_body() {
    let (device, queue) = headless_device();
    let extent = [96, 96];
    let (texture, view) = create_target(&device, extent);
    let renderer = UiRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None);
    let mut driver = CompositorDriver::new(&device, &queue, renderer);
    let rule = contrast(0.302748, ctk_scene::ContrastSide::Lighter, None);
    let (screen, whole) = ([40. / 255., 60. / 255., 80. / 255., 1.], Rect::new(0., 0., 96., 96.));
    let scene = |cover: Option<(Rect, f32)>, opacity: f32| {
        let mut effects = EffectTree::new();
        let effect = effects.push(Some(EffectId::ROOT), opacity);
        let mut list = DisplayList::new(Size::new(96., 96.), 1.);
        if let Some((rect, alpha)) = cover {
            list.push(DrawCmd::QuadSdf {
                rect, radii: Radii::ZERO, shape: ShapeKind::Squircle, fill: [screen[0], screen[1], screen[2], alpha],
                border_color: [0.; 4], border_width: 0., transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
            });
        }
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(16., 16., 48., 48.), radii: Radii::uniform(12.), shape: ShapeKind::Squircle,
            tint: [0.8, 0.6, 0.5, 1.], border_color: [0.; 4], border_width: 0.,
            mode: GlassMode::CanvasBlur, transform: TransformId::ROOT, clip: None, effect, contrast: Some(rule),
        });
        SceneTransaction { effects, ..empty_tx(list, ClipTree::new()) }
    };
    for opacity in [0.25, 0.5, 1.0] {
        let covered = scene(Some((whole, 1.0)), opacity);
        let glass = crate::classify_glass(&covered, extent);
        assert_eq!((glass.masks[0].strength, glass.fallbacks[0].color), (1.0, [0.8, 0.6, 0.5, 1.]), "the body beneath the screen never shows the canvas through it");
        driver.render(&device, &queue, &view, extent, 0, Some(&covered));
        let px = readback_rgba8(&device, &queue, &texture, extent);
        let want = [40, 60, 80, 255].map(|v| (v as f32 * (1.0 - opacity)).round() as u8);
        assert!(px_at(&px, extent[0], 40, 40).iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 1), "{opacity}: {:?}, want {want:?}", px_at(&px, extent[0], 40, 40));
        assert_eq!(px_at(&px, extent[0], 4, 4), [40, 60, 80, 255]);
        for open in [None, Some((whole, 0.9)), Some((Rect::new(0., 0., 96., 80.), 1.0))] {
            assert_eq!(crate::classify_glass(&scene(open, opacity), extent).masks[0].strength, opacity, "{open:?}: the canvas shows beside or through it");
        }
    }
}

#[test]
fn glass_shape_circle_differs_from_squircle() {
    let (device, queue) = headless_device();
    let extent = [128u32, 128];

    let render_shape = |shape: ShapeKind, mode: GlassMode| -> Vec<u8> {
        let (tex, view) = create_target(&device, extent);
        let renderer = UiRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Rgba8Unorm,
            SurfaceColorSpace::Srgb,
            None,
        );
        let mut driver = CompositorDriver::new(&device, &queue, renderer);
        let mut list = DisplayList::new(Size::new(128.0, 128.0), 1.0);
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(14.0, 14.0, 100.0, 100.0),
            radii: Radii::uniform(50.0),
            shape,
            tint: [0.20, 0.25, 0.35, 0.65],
            border_color: [1.0, 1.0, 1.0, 0.3],
            border_width: 1.0,
            mode,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
            contrast: None,
        });
        let tx = empty_tx(list, ClipTree::new());
        driver.render(&device, &queue, &view, extent, 0, Some(&tx));
        readback_rgba8(&device, &queue, &tex, extent)
    };

    for mode in [GlassMode::ElevatedBlur, GlassMode::CanvasBlur] {
        let circle_px = render_shape(ShapeKind::Circle, mode);
        let squircle_px = render_shape(ShapeKind::Squircle, mode);

        let circle_corner = px_at(&circle_px, extent[0], 26, 26);
        let squircle_corner = px_at(&squircle_px, extent[0], 26, 26);
        assert_eq!(circle_corner[3], 0, "circle glass leaked into diagonal corner ({mode:?}): {circle_corner:?}");
        assert!(squircle_corner[3] > 150, "squircle glass missing diagonal corner ({mode:?}): {squircle_corner:?}");

        let circle_center = px_at(&circle_px, extent[0], 64, 64);
        let squircle_center = px_at(&squircle_px, extent[0], 64, 64);
        assert_eq!(circle_center, squircle_center);
    }
}

#[test]
fn fill_quad_renders_linear_radial_and_checker_with_zero_steady_allocs() {
    let (device, queue) = headless_device();
    let extent = [256u32, 160];
    let (tex, view) = create_target(&device, extent);
    let renderer = UiRenderer::new(
        &device,
        &queue,
        wgpu::TextureFormat::Rgba8Unorm,
        SurfaceColorSpace::Srgb,
        None,
    );
    let mut driver = CompositorDriver::new(&device, &queue, renderer);

    let mut list = DisplayList::new(Size::new(256.0, 160.0), 1.0);
    let lin_stops = GradientStops::from_slice(&[
        GradientStop::new(0.0, [1.0, 0.0, 0.0, 1.0]),
        GradientStop::new(0.5, [0.0, 1.0, 0.0, 1.0]),
        GradientStop::new(1.0, [0.0, 0.0, 1.0, 1.0]),
    ]);
    list.push(DrawCmd::FillQuad(Box::new(FillQuad {
        rect: Rect::new(8.0, 8.0, 100.0, 40.0),
        radii: Radii::uniform(10.0),
        shape: ShapeKind::Squircle,
        fill: FillStyle::linear([0.0, 0.5], [1.0, 0.5], lin_stops),
        border_color: Color::TRANSPARENT.to_array(),
        border_width: 0.0,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    })));

    let rad_stops = GradientStops::two([1.0, 1.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0]);
    list.push(DrawCmd::FillQuad(Box::new(FillQuad {
        rect: Rect::new(128.0, 8.0, 80.0, 80.0),
        radii: Radii::uniform(40.0),
        shape: ShapeKind::Circle,
        fill: FillStyle::radial([0.5, 0.5], 0.5, rad_stops),
        border_color: Color::TRANSPARENT.to_array(),
        border_width: 0.0,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    })));

    list.push(DrawCmd::FillQuad(Box::new(FillQuad {
        rect: Rect::new(8.0, 72.0, 64.0, 64.0),
        radii: Radii::uniform(6.0),
        shape: ShapeKind::Squircle,
        fill: FillStyle::checker(8.0, [1.0, 1.0, 1.0, 1.0], [0.2, 0.2, 0.2, 1.0]),
        border_color: Color::TRANSPARENT.to_array(),
        border_width: 0.0,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    })));

    let tx = empty_tx(list, ClipTree::new());
    let _ = driver.render(&device, &queue, &view, extent, 0, Some(&tx));
    let prof2 = driver.render(&device, &queue, &view, extent, 0, Some(&tx));
    assert_eq!(prof2.alloc_count, 0);

    let px = readback_rgba8(&device, &queue, &tex, extent);

    let lin_left = px_at(&px, extent[0], 12, 28);
    let lin_mid = px_at(&px, extent[0], 58, 28);
    let lin_right = px_at(&px, extent[0], 104, 28);
    let lin_corner = px_at(&px, extent[0], 8, 8);
    assert!(lin_left[0] > 220 && lin_left[1] < 40 && lin_left[3] == 255, "lin_left={lin_left:?}");
    assert!(lin_mid[1] > 220 && lin_mid[0] < 40 && lin_mid[2] < 40, "lin_mid={lin_mid:?}");
    assert!(lin_right[2] > 220 && lin_right[1] < 40 && lin_right[3] == 255, "lin_right={lin_right:?}");
    assert_eq!(lin_corner[3], 0, "lin_corner={lin_corner:?}");

    let rad_center = px_at(&px, extent[0], 168, 48);
    let rad_edge = px_at(&px, extent[0], 202, 48);
    let rad_out = px_at(&px, extent[0], 132, 12);
    assert!(rad_center[0] > 230 && rad_center[1] > 230 && rad_center[2] < 30, "rad_center={rad_center:?}");
    assert!(rad_edge[2] > 180 && rad_edge[0] < 80, "rad_edge={rad_edge:?}");
    assert_eq!(rad_out[3], 0, "rad_out={rad_out:?}");

    let chk_00 = px_at(&px, extent[0], 12, 76);
    let chk_10 = px_at(&px, extent[0], 20, 76);
    let chk_01 = px_at(&px, extent[0], 12, 84);
    let chk_11 = px_at(&px, extent[0], 20, 84);
    assert!(chk_00[0] > 240 && chk_11[0] > 240, "chk light: {chk_00:?} {chk_11:?}");
    assert!(chk_10[0] < 70 && chk_01[0] < 70 && chk_10[3] == 255, "chk dark: {chk_10:?} {chk_01:?}");
}

#[test]
fn strokes_render_ring_arc_caps_and_offset_alignments() {
    let (device, queue) = headless_device();
    let extent = [288u32, 192];
    let (tex, view) = create_target(&device, extent);
    let renderer = UiRenderer::new(
        &device,
        &queue,
        wgpu::TextureFormat::Rgba8Unorm,
        SurfaceColorSpace::Srgb,
        None,
    );
    let mut driver = CompositorDriver::new(&device, &queue, renderer);

    let mut list = DisplayList::new(Size::new(288.0, 192.0), 1.0);
    list.push(DrawCmd::RingArc {
        center: [48.0, 48.0],
        radius: 24.0,
        thickness: 6.0,
        start_angle: 0.0,
        sweep_angle: std::f32::consts::TAU,
        round_caps: false,
        align: StrokeAlign::Center,
        color: [1.0, 0.2, 0.2, 1.0],
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    });
    list.push(DrawCmd::RingArc {
        center: [144.0, 48.0],
        radius: 24.0,
        thickness: 8.0,
        start_angle: 0.0,
        sweep_angle: std::f32::consts::FRAC_PI_2,
        round_caps: true,
        align: StrokeAlign::Center,
        color: [0.2, 1.0, 0.2, 1.0],
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    });
    list.push(DrawCmd::RingArc {
        center: [232.0, 48.0],
        radius: 24.0,
        thickness: 8.0,
        start_angle: 0.0,
        sweep_angle: std::f32::consts::FRAC_PI_2,
        round_caps: false,
        align: StrokeAlign::Center,
        color: [0.2, 0.4, 1.0, 1.0],
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    });
    list.push(DrawCmd::StrokeQuad {
        rect: Rect::new(20.0, 116.0, 60.0, 40.0),
        radii: Radii::uniform(6.0),
        shape: ShapeKind::Squircle,
        color: [1.0, 0.8, 0.1, 1.0],
        width: 4.0,
        offset: 0.0,
        align: StrokeAlign::Inside,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    });
    list.push(DrawCmd::StrokeQuad {
        rect: Rect::new(128.0, 116.0, 60.0, 40.0),
        radii: Radii::uniform(8.0),
        shape: ShapeKind::Squircle,
        color: [0.1, 0.9, 1.0, 1.0],
        width: 4.0,
        offset: 3.0,
        align: StrokeAlign::Outside,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    });

    let tx = empty_tx(list, ClipTree::new());
    let _ = driver.render(&device, &queue, &view, extent, 0, Some(&tx));
    let prof2 = driver.render(&device, &queue, &view, extent, 0, Some(&tx));
    assert_eq!(prof2.alloc_count, 0);

    let px = readback_rgba8(&device, &queue, &tex, extent);

    assert_eq!(px_at(&px, extent[0], 48, 48)[3], 0);
    assert_eq!(px_at(&px, extent[0], 72, 48)[3], 255);
    assert_eq!(px_at(&px, extent[0], 82, 48)[3], 0);

    assert_eq!(px_at(&px, extent[0], 161, 65)[3], 255);
    assert_eq!(px_at(&px, extent[0], 120, 48)[3], 0);
    assert!(px_at(&px, extent[0], 168, 46)[3] > 200, "round cap should extend above angle 0");

    assert_eq!(px_at(&px, extent[0], 249, 65)[3], 255);
    assert_eq!(px_at(&px, extent[0], 256, 46)[3], 0, "flat cap must not extend above angle 0");

    assert_eq!(px_at(&px, extent[0], 22, 136)[3], 255);
    assert_eq!(px_at(&px, extent[0], 17, 136)[3], 0);
    assert_eq!(px_at(&px, extent[0], 50, 136)[3], 0);

    assert_eq!(px_at(&px, extent[0], 158, 136)[3], 0);
    assert_eq!(px_at(&px, extent[0], 126, 136)[3], 0);
    assert_eq!(px_at(&px, extent[0], 123, 136)[3], 255);
    assert_eq!(px_at(&px, extent[0], 116, 136)[3], 0);
}

#[test]
fn concave_fillet_renders_tab_feet_and_arc_border() {
    let (device, queue) = headless_device();
    let extent = [192u32, 96];
    let (tex, view) = create_target(&device, extent);
    let renderer = UiRenderer::new(
        &device,
        &queue,
        wgpu::TextureFormat::Rgba8Unorm,
        SurfaceColorSpace::Srgb,
        None,
    );
    let mut driver = CompositorDriver::new(&device, &queue, renderer);

    let mut list = DisplayList::new(Size::new(192.0, 96.0), 1.0);
    list.push(DrawCmd::ConcaveFillet {
        rect: Rect::new(16.0, 16.0, 24.0, 24.0),
        radii: Radii::new(24.0, 0.0, 0.0, 0.0),
        shape: ShapeKind::Squircle,
        fill: [0.2, 0.4, 0.9, 1.0],
        border_color: [1.0, 1.0, 1.0, 1.0],
        border_width: 2.0,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    });
    list.push(DrawCmd::ConcaveFillet {
        rect: Rect::new(64.0, 16.0, 80.0, 16.0),
        radii: Radii::new(16.0, 16.0, 0.0, 0.0),
        shape: ShapeKind::Squircle,
        fill: [0.15, 0.85, 0.35, 1.0],
        border_color: Color::TRANSPARENT.to_array(),
        border_width: 0.0,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    });

    let tx = empty_tx(list, ClipTree::new());
    let _ = driver.render(&device, &queue, &view, extent, 0, Some(&tx));
    let prof2 = driver.render(&device, &queue, &view, extent, 0, Some(&tx));
    assert_eq!(prof2.alloc_count, 0);

    let px = readback_rgba8(&device, &queue, &tex, extent);

    assert_eq!(px_at(&px, extent[0], 20, 20)[3], 0);
    assert_eq!(px_at(&px, extent[0], 28, 28)[3], 0);
    let foot_br = px_at(&px, extent[0], 39, 39);
    assert!(
        foot_br[2] > 180 && foot_br[0] < 90 && foot_br[3] == 255,
        "concave foot wedge fill wrong at BR: {foot_br:?}"
    );
    let foot_arc = px_at(&px, extent[0], 37, 37);
    assert!(
        foot_arc[0] > 180 && foot_arc[1] > 180 && foot_arc[2] > 180 && foot_arc[3] == 255,
        "concave foot arc border missing: {foot_arc:?}"
    );

    assert_eq!(px_at(&px, extent[0], 66, 18)[3], 0);
    assert_eq!(px_at(&px, extent[0], 141, 18)[3], 0);
    let bridge_mid = px_at(&px, extent[0], 104, 24);
    let left_tip = px_at(&px, extent[0], 78, 30);
    let right_tip = px_at(&px, extent[0], 129, 30);
    assert!(bridge_mid[1] > 180 && bridge_mid[3] == 255, "bridge_mid={bridge_mid:?}");
    assert!(left_tip[1] > 180 && left_tip[3] == 255, "left_tip={left_tip:?}");
    assert!(right_tip[1] > 180 && right_tip[3] == 255, "right_tip={right_tip:?}");
}

#[test]
fn polyline_uneven_capsule_renders_tapered_wedge_and_gradient() {
    let (device, queue) = headless_device();
    let extent = [256u32, 128];
    let (tex, view) = create_target(&device, extent);
    let renderer = UiRenderer::new(
        &device,
        &queue,
        wgpu::TextureFormat::Rgba8Unorm,
        SurfaceColorSpace::Srgb,
        None,
    );
    let mut driver = CompositorDriver::new(&device, &queue, renderer);

    let mut list = DisplayList::new(Size::new(256.0, 128.0), 1.0);
    list.push(DrawCmd::Polyline {
        vertices: Arc::from([
            PolylineVertex::new([24.0, 64.0], 24.0, [1.0, 0.0, 0.0, 1.0]),
            PolylineVertex::new([224.0, 64.0], 4.0, [0.0, 0.0, 1.0, 1.0]),
        ]),
        closed: false,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    });

    let tx = empty_tx(list, ClipTree::new());
    let _ = driver.render(&device, &queue, &view, extent, 0, Some(&tx));
    let prof2 = driver.render(&device, &queue, &view, extent, 0, Some(&tx));
    assert_eq!(prof2.alloc_count, 0);

    let px = readback_rgba8(&device, &queue, &tex, extent);

    let wide_upper = px_at(&px, extent[0], 24, 56);
    let wide_out = px_at(&px, extent[0], 24, 48);
    assert!(wide_upper[0] > 220 && wide_upper[3] == 255, "wide_upper={wide_upper:?}");
    assert_eq!(wide_out[3], 0, "wide_out={wide_out:?}");

    let mid_center = px_at(&px, extent[0], 124, 64);
    let mid_in = px_at(&px, extent[0], 124, 59);
    let mid_out = px_at(&px, extent[0], 124, 52);
    assert!(mid_center[0] > 90 && mid_center[2] > 90 && mid_center[3] == 255, "mid_center={mid_center:?}");
    assert_eq!(mid_in[3], 255, "mid_in={mid_in:?}");
    assert_eq!(mid_out[3], 0, "mid_out={mid_out:?}");

    let narrow_center = px_at(&px, extent[0], 224, 64);
    let narrow_out = px_at(&px, extent[0], 224, 56);
    assert!(narrow_center[2] > 220 && narrow_center[3] == 255, "narrow_center={narrow_center:?}");
    assert_eq!(narrow_out[3], 0, "narrow_out={narrow_out:?}");
}

#[test]
fn shadow_spread_expands_and_cutout_masks_joined_surface() {
    let (device, queue) = headless_device();
    let extent = [192u32, 192];

    let render_shadow = |spread: f32, cutout: Option<ShadowCutout>| -> Vec<u8> {
        let (tex, view) = create_target(&device, extent);
        let renderer = UiRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Rgba8Unorm,
            SurfaceColorSpace::Srgb,
            None,
        );
        let mut driver = CompositorDriver::new(&device, &queue, renderer);
        let mut list = DisplayList::new(Size::new(192.0, 192.0), 1.0);
        list.push(DrawCmd::ShadowSdf {
            rect: Rect::new(48.0, 48.0, 64.0, 64.0),
            radii: Radii::uniform(8.0),
            shape: ShapeKind::Squircle,
            color: [0.0, 0.0, 0.0, 0.8],
            offset: [0.0, 0.0],
            blur_radius: 6.0,
            spread,
            cutout,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        let tx = empty_tx(list, ClipTree::new());
        driver.render(&device, &queue, &view, extent, 0, Some(&tx));
        readback_rgba8(&device, &queue, &tex, extent)
    };

    let base_px = render_shadow(0.0, None);
    let spread_px = render_shadow(8.0, None);
    let cutout_px = render_shadow(
        8.0,
        Some(ShadowCutout {
            rect: Rect::new(112.0, 48.0, 48.0, 64.0),
            radii: Radii::ZERO,
            shape: ShapeKind::Squircle,
        }),
    );

    let left_base = px_at(&base_px, extent[0], 42, 80)[3];
    let left_spread = px_at(&spread_px, extent[0], 42, 80)[3];
    let left_cutout = px_at(&cutout_px, extent[0], 42, 80)[3];
    assert!(
        left_spread > left_base + 120,
        "spread=8 alpha {left_spread} did not expand over spread=0 alpha {left_base}"
    );
    assert_eq!(left_cutout, left_spread);

    let right_spread = px_at(&spread_px, extent[0], 116, 80)[3];
    let right_cutout = px_at(&cutout_px, extent[0], 116, 80)[3];
    assert!((177..=181).contains(&right_spread), "expected spread shadow on right edge: {right_spread}");
    assert_eq!(right_cutout, 0, "cutout failed to mask joined surface: {right_cutout}");
}

#[test]
fn animated_rounded_clip_updates_damage_and_pixels_without_rebuilding_display_list() {
    let (device, queue) = headless_device();
    let extent = [256u32, 160];
    let (tex, view) = create_target(&device, extent);
    let renderer = UiRenderer::new(
        &device,
        &queue,
        wgpu::TextureFormat::Rgba8Unorm,
        SurfaceColorSpace::Srgb,
        None,
    );
    let mut driver = CompositorDriver::new(&device, &queue, renderer);

    let mut clips = ClipTree::new();
    let clip_id = clips.push(ClipNode {
        parent: None,
        rect: Rect::new(16.0, 16.0, 96.0, 96.0),
        radii: Radii::ZERO,
        shape: ShapeKind::Squircle,
        transform: TransformId::ROOT,
    });

    let mut list = DisplayList::new(Size::new(256.0, 160.0), 1.0);
    list.push(DrawCmd::QuadSdf {
        rect: Rect::new(16.0, 16.0, 208.0, 112.0),
        radii: Radii::ZERO,
        shape: ShapeKind::Squircle,
        fill: [0.9, 0.15, 0.15, 1.0],
        border_color: Color::TRANSPARENT.to_array(),
        border_width: 0.0,
        transform: TransformId::ROOT,
        clip: Some(clip_id),
        effect: EffectId::ROOT,
    });

    let mut tx = empty_tx(list, clips);
    let shared_list = tx.display_list.clone();

    driver.render(&device, &queue, &view, extent, 0, Some(&tx));
    let px0 = readback_rgba8(&device, &queue, &tex, extent);
    assert_eq!(px_at(&px0, extent[0], 64, 64)[3], 255);
    assert_eq!(px_at(&px0, extent[0], 18, 18)[3], 255);
    assert_eq!(px_at(&px0, extent[0], 160, 64)[3], 0);

    tx.full_redraw = false;
    tx.dirty_rects.clear();
    tx.clips
        .set_bounds(clip_id, Rect::new(16.0, 16.0, 192.0, 96.0), Radii::uniform(28.0));
    assert!(Arc::ptr_eq(&tx.display_list, &shared_list));

    let p1 = driver.render(&device, &queue, &view, extent, 1, Some(&tx));
    assert!(!p1.full_redraw);
    assert!(p1.damage_px > 0);
    let px1 = readback_rgba8(&device, &queue, &tex, extent);
    assert_eq!(px_at(&px1, extent[0], 160, 64)[3], 255, "expanded clip did not reveal pixels");
    assert_eq!(px_at(&px1, extent[0], 18, 18)[3], 0, "updated rounded clip radii did not clip corner");

    let p2 = driver.render(&device, &queue, &view, extent, 1, Some(&tx));
    assert_eq!(p2.damage_px, 0);
    assert_eq!(p2.draw_calls, 0);
}

#[test]
fn rich_text_style_family_tnum_line_height_ellipsis_and_measure_cache() {
    let (device, queue) = headless_device();
    let extent = [320u32, 220];
    let (tex, view) = create_target(&device, extent);
    let renderer = UiRenderer::new(
        &device,
        &queue,
        wgpu::TextureFormat::Rgba8Unorm,
        SurfaceColorSpace::Srgb,
        None,
    );
    let mut driver = CompositorDriver::new(&device, &queue, renderer);

    let mut shaper = crate::TextShaper::default();
    let mut cache = TextMeasureCache::new();
    let mono_style = TextStyle::new(16.0)
        .with_family(FontFamilyKind::Monospace)
        .with_tabular_nums(true);
    let m_ones = cache.measure(&mut shaper, TextMeasureRequest::new("1111", mono_style));
    let m_eights = cache.measure(&mut shaper, TextMeasureRequest::new("8888", mono_style));
    assert!(
        (m_ones.width - m_eights.width).abs() < 0.5,
        "monospace tabular widths diverged: {m_ones:?} vs {m_eights:?}"
    );
    let m_cached = cache.measure(&mut shaper, TextMeasureRequest::new("1111", mono_style));
    assert_eq!(m_cached, m_ones);
    assert_eq!(cache.len(), 2);

    let tight_style = TextStyle::new(14.0).with_line_height(Some(1.1));
    let loose_style = TextStyle::new(14.0).with_line_height(Some(2.2));
    let h_tight = shaper
        .measure_styled(TextMeasureRequest::new("Alpha\nBeta", tight_style))
        .height;
    let h_loose = shaper
        .measure_styled(TextMeasureRequest::new("Alpha\nBeta", loose_style))
        .height;
    assert!(
        h_loose > h_tight * 1.5,
        "line_height scaling ineffective: tight={h_tight} loose={h_loose}"
    );

    let ellipsis_only = TextRun::new(
        "…",
        Rect::new(0.0, 0.0, 60.0, 24.0),
        14.0,
        [1.0; 4],
        TransformId::ROOT,
        None,
        EffectId::ROOT,
    );
    let ellipsis_glyph = driver
        .renderer
        .glyph_atlas
        .shape_text_run(&ellipsis_only, 1.0)
        .glyphs[0];

    let trunc_run = TextRun::new(
        "Unsharp Mask And Very Long Panel Control Label",
        Rect::new(16.0, 16.0, 88.0, 24.0),
        14.0,
        [1.0; 4],
        TransformId::ROOT,
        None,
        EffectId::ROOT,
    )
    .with_max_lines(Some(1))
    .with_truncate(TextTruncate::Ellipsis);
    let trunc_glyphs = driver
        .renderer
        .glyph_atlas
        .shape_text_run(&trunc_run, 1.0)
        .glyphs
        .clone();
    assert!(!trunc_glyphs.is_empty());
    let last_g = trunc_glyphs.last().unwrap();
    assert_eq!(
        (last_g.font_id, last_g.glyph_id),
        (ellipsis_glyph.font_id, ellipsis_glyph.glyph_id),
        "truncated text did not end with ellipsis glyph"
    );
    for g in &trunc_glyphs {
        assert!(g.x_px <= trunc_run.rect.width + 0.5);
    }

    let mono_run = TextRun::new(
        "12345 88888",
        Rect::new(16.0, 52.0, 240.0, 24.0),
        16.0,
        [0.9, 0.95, 1.0, 1.0],
        TransformId::ROOT,
        None,
        EffectId::ROOT,
    )
    .with_family(FontFamilyKind::Monospace)
    .with_tabular_nums(true);

    let spaced_run = TextRun::new(
        "Line One\nLine Two",
        Rect::new(16.0, 92.0, 200.0, 90.0),
        14.0,
        [1.0, 0.9, 0.8, 1.0],
        TransformId::ROOT,
        None,
        EffectId::ROOT,
    )
    .with_family(FontFamilyKind::Serif)
    .with_line_height(Some(2.2));

    let mut list = DisplayList::new(Size::new(320.0, 220.0), 1.0);
    list.push(DrawCmd::TextRun(trunc_run));
    list.push(DrawCmd::TextRun(mono_run));
    list.push(DrawCmd::TextRun(spaced_run));
    let tx = empty_tx(list, ClipTree::new());
    driver.render(&device, &queue, &view, extent, 0, Some(&tx));
    let px = readback_rgba8(&device, &queue, &tex, extent);
    let lit = px.as_chunks::<4>().0.iter().filter(|p| p[3] > 20).count();
    assert!(lit > 300, "rich text runs produced too few lit pixels: {lit}");
}

#[test]
fn atlas_rotation_preserves_asymmetric_glyph_symbol_and_rounded_image_ink_and_damage() {
    struct Corner;
    impl crate::IconSet for Corner {
        fn svg(&self, _: &str) -> Option<&'static str> {
            Some(r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"><path d="M1 1h5v13h13v5H1z" fill="currentColor"/></svg>"#)
        }
    }
    let (device, queue) = headless_device();
    let extent = [228, 80];
    let (texture, view) = create_target(&device, extent);
    let mut renderer = UiRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None);
    renderer.register_icons(Arc::new(Corner));
    let mut driver = CompositorDriver::new(&device, &queue, renderer);
    let boxes = [Rect::new(11., 4., 18., 66.), Rect::new(91., 7., 22., 50.), Rect::new(162., 11., 40., 52.)];
    let mut render = |degrees| {
        let mut scene = SceneTransaction::empty(Size::new(228., 80.), 1.);
        let transform = scene.transforms.push(Some(TransformId::ROOT), [4., 3.], [1.; 2]);
        scene.transforms.resolve();
        let rotation = ctk_scene::Rotation::degrees(degrees);
        let mut letter = TextRun::new("F", boxes[0], 27., [1.; 4], transform, None, EffectId::ROOT);
        letter.rotation = rotation;
        let list = Arc::make_mut(&mut scene.display_list);
        list.push(DrawCmd::TextRun(letter));
        list.push(DrawCmd::Icon { rect: boxes[1], rotation, icon: IconId::from_static("corner"),
            tint: [1.; 4], transform, clip: None, effect: EffectId::ROOT });
        list.push(DrawCmd::Image { rect: boxes[2], rotation, uv: [0., 0., 1., 1.], texture_id: ctk_scene::WHITE_TEXTURE,
            tint: [1.; 4], radii: Radii([18., 0., 0., 0.]), cutout: false, transform, clip: None, effect: EffectId::ROOT });
        let bounds: Vec<_> = list.commands.iter().map(|cmd| cmd.world_bounds(&scene.transforms)).collect();
        driver.render(&device, &queue, &view, extent, 0, Some(&scene));
        (readback_rgba8(&device, &queue, &texture, extent), bounds)
    };
    let (upright, original_bounds) = render(0.);
    let (tilted, damage) = render(37.);
    let (sin, cos) = 37_f32.to_radians().sin_cos();
    let alpha = |frame: &[u8], x: i32, y: i32| -> f32 {
        if (0..228).contains(&x) && (0..80).contains(&y) {
            f32::from(frame[4 * (y as usize * 228 + x as usize) + 3])
        } else {
            0.
        }
    };
    let upright_alpha = |x: f32, y: f32| {
        let (x, y) = (x - 0.5, y - 0.5);
        let (left, top) = (x.floor() as i32, y.floor() as i32);
        let (u, v) = (x - left as f32, y - top as f32);
        let sample_row = |row| alpha(&upright, left, row) * (1. - u) + alpha(&upright, left + 1, row) * u;
        sample_row(top) * (1. - v) + sample_row(top + 1) * v
    };
    for (i, bounds) in original_bounds.iter().enumerate() {
        let center = [bounds.x + bounds.width * 0.5, bounds.y + bounds.height * 0.5];
        let mut union = 0;
        let mut intersection = 0;
        let mut new_ink = 0;
        for y in 0..80 {
            for x in i * 76..(i + 1) * 76 {
                let point = [x as f32 + 0.5, y as f32 + 0.5];
                let dx = point[0] - center[0];
                let dy = point[1] - center[1];
                let sx = center[0] + cos * dx + sin * dy;
                let sy = center[1] - sin * dx + cos * dy;
                let expected = upright_alpha(sx, sy) >= 110.;
                let actual = alpha(&tilted, x as i32, y) >= 110.;
                intersection += usize::from(expected && actual);
                union += usize::from(expected || actual);
                if actual {
                    assert!(damage[i].expand(1.).contains(point), "rotated ink outside damage: {point:?}");
                    new_ink += usize::from(!bounds.contains(point));
                }
            }
        }
        assert!(union > 50 && intersection as f32 / union as f32 > 0.84,
            "item {i}: rotated mask overlap {intersection}/{union}");
        assert!(new_ink > 0, "no rotated ink escaped original bounds for item {i}");
    }
}

#[test]
fn interned_dynamic_icon_id_rasterizes_and_renders() {
    struct DynamicIconSet;

    impl crate::IconSet for DynamicIconSet {
        fn svg(&self, name: &str) -> Option<&'static str> {
            (name == "dynamic-badge-7").then_some(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><rect x="3" y="3" width="18" height="18" fill="currentColor"/></svg>"#,
            )
        }
    }

    let (device, queue) = headless_device();
    let extent = [64u32, 64];
    let (tex, view) = create_target(&device, extent);
    let mut renderer = UiRenderer::new(
        &device,
        &queue,
        wgpu::TextureFormat::Rgba8Unorm,
        SurfaceColorSpace::Srgb,
        None,
    );
    renderer.register_icons(Arc::new(DynamicIconSet));
    let mut driver = CompositorDriver::new(&device, &queue, renderer);

    let dynamic_name = format!("dynamic-badge-{}", 7);
    let icon = IconId::intern(&dynamic_name);
    let mut list = DisplayList::new(Size::new(64.0, 64.0), 1.0);
    list.push(DrawCmd::Icon {
        rotation: ctk_scene::Rotation::IDENTITY,
        rect: Rect::new(16.0, 16.0, 32.0, 32.0),
        icon,
        tint: [0.2, 0.9, 0.4, 1.0],
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    });
    let tx = empty_tx(list, ClipTree::new());
    driver.render(&device, &queue, &view, extent, 0, Some(&tx));
    let px = readback_rgba8(&device, &queue, &tex, extent);

    let center = px_at(&px, extent[0], 32, 32);
    let outside = px_at(&px, extent[0], 4, 4);
    assert!(center[1] > 200 && center[3] == 255, "dynamic icon center missing: {center:?}");
    assert_eq!(outside[3], 0, "dynamic icon leaked outside rect: {outside:?}");
}

#[test]
fn overlapping_glass_keeps_its_tint_along_every_soft_edge() {
    let (device, queue) = headless_device();
    let extent = [160u32, 128];
    for (mode, alpha) in [(GlassMode::ElevatedBlur, 0.8), (GlassMode::CanvasBlur, 0.8), (GlassMode::CanvasBlur, 1.0)] {
        let (tex, view) = create_target(&device, extent);
        let renderer = UiRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None);
        let mut driver = CompositorDriver::new(&device, &queue, renderer);
        let mut transforms = TransformTree::new();
        let surface = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(160.0, 128.0), 1.0);
        let pieces = [
            (Rect::new(10.0, 10.0, 140.0, 108.0), Radii::ZERO),
            (Rect::new(40.3, 20.0, 60.0, 60.0), Radii::new(18.0, 18.0, 0.0, 0.0)),
            (Rect::new(34.3, 74.0, 7.0, 7.0), Radii::new(-6.0, 0.0, 0.0, 0.0)),
        ];
        for (rect, radii) in pieces {
            list.push(DrawCmd::GlassPanel {
                rect, radii, shape: ShapeKind::Squircle, tint: [0.3, 0.3, 0.3, alpha], border_color: [0.0; 4], border_width: 0.0,
                mode, transform: surface, clip: None, effect: EffectId::ROOT, contrast: None,
            });
        }
        let tx = SceneTransaction { transforms, ..empty_tx(list, ClipTree::new()) };
        driver.render(&device, &queue, &view, extent, 0, Some(&tx));
        let px = readback_rgba8(&device, &queue, &tex, extent);
        let expected = px_at(&px, extent[0], 12, 12);
        for y in 12..116 {
            for x in 12..148 {
                let got = px_at(&px, extent[0], x, y);
                assert!((0..4).all(|c| got[c].abs_diff(expected[c]) <= 2), "{mode:?} {alpha} at {x},{y}: {got:?}, expected {expected:?}");
            }
        }
    }
}

#[test]
fn recheck7_nonuniform_and_reflected_primitives_keep_main_punch_and_split_behavior() {
    let (device, queue) = headless_device();
    let extent = [512u32, 512];

    let render_alpha = |cmd_fn: &dyn Fn(&mut TransformTree, &mut DisplayList)| -> u8 {
        let mut transforms = TransformTree::new();
        let mut list = DisplayList::new(Size::new(512.0, 512.0), 1.0);
        list.push(DrawCmd::ShadowSdf {
            rect: Rect::new(178.0, 248.0, 16.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            color: [0.0, 0.0, 0.0, 0.5], offset: [0.0, 0.0], blur_radius: 0.0, spread: 2.0, cutout: None,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        cmd_fn(&mut transforms, &mut list);
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(160.0, 160.0, 192.0, 192.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            tint: [0.2, 0.2, 0.2, 0.5], border_color: [0.0; 4], border_width: 0.0,
            mode: GlassMode::CanvasBlur, contrast: None, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        transforms.resolve();
        let tx = SceneTransaction { transforms, ..empty_tx(list, ClipTree::new()) };
        let (tex, view) = create_target(&device, extent);
        let mut driver = CompositorDriver::new(
            &device, &queue, UiRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None),
        );
        driver.render(&device, &queue, &view, extent, 0, Some(&tx));
        px_at(&readback_rgba8(&device, &queue, &tex, extent), extent[0], 176, 256)[3]
    };

    let distant_poly_alpha = render_alpha(&|transforms, list| {
        let tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 3.0]);
        list.push(DrawCmd::Polyline {
            vertices: Arc::from([ctk_scene::PolylineVertex::new([64.0, 85.0], 80.0, [1.0; 4])]),
            closed: false, transform: tx, clip: None, effect: EffectId::ROOT,
        });
    });
    let reflected_arc_alpha = render_alpha(&|transforms, list| {
        let tx = transforms.push(Some(TransformId::ROOT), [352.0, 0.0], [-1.0, 1.0]);
        list.push(DrawCmd::RingArc {
            center: [176.0, 256.0], radius: 8.0, thickness: 2.0,
            start_angle: 0.0, sweep_angle: std::f32::consts::TAU, round_caps: false, align: ctk_scene::StrokeAlign::Center,
            color: [1.0; 4], transform: tx, clip: None, effect: EffectId::ROOT,
        });
    });
    assert!(
        distant_poly_alpha >= 185 && reflected_arc_alpha >= 185,
        "distant (1,3) polyline (alpha={distant_poly_alpha}) and reflected (-1,1) ring arc (alpha={reflected_arc_alpha}) must not punch shadow under glass"
    );
}

#[test]
fn recheck7_reflected_arc_and_uniform_shadow_do_not_add_split() {
    let extent = [512u32, 512];
    let mut transforms = TransformTree::new();
    let reflected = transforms.push(Some(TransformId::ROOT), [352.0, 0.0], [-1.0, 1.0]);
    transforms.resolve();
    let mut list = DisplayList::new(Size::new(512.0, 512.0), 1.0);
    list.push(DrawCmd::QuadSdf {
        rect: Rect::new(0.0, 0.0, 512.0, 512.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
        fill: [0.1, 0.1, 0.12, 1.0], border_color: [0.0; 4], border_width: 0.0,
        transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
    });
    list.push(DrawCmd::GlassArc {
        center: [176.0, 256.0], radius: 8.0, thickness: 2.0,
        start_angle: 0.0, sweep_angle: std::f32::consts::TAU, round_caps: false, align: ctk_scene::StrokeAlign::Center,
        tint: [0.3, 0.4, 0.7, 0.55], contrast: None, mode: GlassMode::ElevatedBlur,
        transform: reflected, clip: None, effect: EffectId::ROOT,
    });
    let reflected_tx = SceneTransaction { transforms, ..empty_tx(list, ClipTree::new()) };
    let reflected_splits = crate::classify_glass(&reflected_tx, extent).elevated.len();

    let mut uniform = TransformTree::new();
    let s = 0.98_f32;
    let utx = uniform.push(Some(TransformId::ROOT), [208.0 * (1.0 - s), 206.0 * (1.0 - s)], [s, s]);
    uniform.resolve();
    let mut ulist = DisplayList::new(Size::new(512.0, 512.0), 1.0);
    ulist.push(DrawCmd::ShadowSdf {
        rect: Rect::new(120.0, 118.0, 176.0, 176.0), radii: Radii::uniform(12.0), shape: ShapeKind::Squircle,
        color: [0.0, 0.0, 0.0, 0.3], offset: [0.0, 2.0], blur_radius: 8.0, spread: 0.0, cutout: None,
        transform: utx, clip: None, effect: EffectId::ROOT,
    });
    ulist.push(DrawCmd::QuadSdf {
        rect: Rect::new(120.0, 118.0, 176.0, 176.0), radii: Radii::uniform(12.0), shape: ShapeKind::Squircle,
        fill: [0.2, 0.2, 0.24, 1.0], border_color: [0.0; 4], border_width: 0.0,
        transform: utx, clip: None, effect: EffectId::ROOT,
    });
    ulist.push(DrawCmd::GlassPanel {
        rect: Rect::new(374.0, 160.0, 64.0, 64.0), radii: Radii::uniform(12.0), shape: ShapeKind::Squircle,
        tint: [0.3, 0.4, 0.7, 0.55], border_color: [0.0; 4], border_width: 0.0,
        mode: GlassMode::ElevatedBlur, contrast: None, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
    });
    let uniform_tx = SceneTransaction { transforms: uniform, ..empty_tx(ulist, ClipTree::new()) };
    let uniform_splits = crate::classify_glass(&uniform_tx, extent).elevated.len();
    assert_eq!((reflected_splits, uniform_splits), (0, 0), "reflected GlassArc and 0.98 uniform shadow must not add splits");
}

#[test]
fn recheck8_scaled_thickness_and_border_match_main_bit_for_bit() {
    let mut t1 = TransformTree::new();
    let s08 = t1.push(Some(TransformId::ROOT), [0.0, 0.0], [0.8, 0.8]);
    let s09 = t1.push(Some(TransformId::ROOT), [0.0, 0.0], [0.9, 0.9]);
    t1.resolve();
    let got_16 = crate::compositor::scaled_thickness(&t1, s08, 6.25, 1.6);
    let main_16 = 6.25_f32 * 1.6_f32 * (0.8_f32 + 0.8_f32) * 0.5_f32;
    let got_175 = crate::compositor::scaled_thickness(&t1, s09, 1.25, 1.75);
    let main_175 = 1.25_f32 * 1.75_f32 * (0.9_f32 + 0.9_f32) * 0.5_f32;
    assert_eq!(
        (got_16.to_bits(), got_175.to_bits()),
        (main_16.to_bits(), main_175.to_bits()),
        "scaled_thickness must be bit-identical to main: 1.6x got={got_16:?} ({:#x}) vs {main_16:?} ({:#x}); 1.75x0.9 got={got_175:?} ({:#x}) vs {main_175:?} ({:#x})",
        got_16.to_bits(), main_16.to_bits(), got_175.to_bits(), main_175.to_bits(),
    );

    let (device, queue) = headless_device();
    {
        let extent = [512u32, 512];
        let mut transforms = TransformTree::new();
        let tx08 = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [0.8, 0.8]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(320.0, 320.0), 1.6);
        list.push(DrawCmd::ShadowSdf {
            rect: Rect::new(7.5, 60.0, 10.0, 10.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            color: [0.0, 0.0, 0.0, 0.5], offset: [0.0, 0.0], blur_radius: 0.0, spread: 1.25, cutout: None,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(0.0, 0.0, 200.0, 200.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [0.0; 4], border_color: [1.0; 4], border_width: 6.25,
            transform: tx08, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(5.625, 20.0, 100.0, 100.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            tint: [0.2, 0.2, 0.2, 0.5], border_color: [0.0; 4], border_width: 0.0,
            mode: GlassMode::CanvasBlur, contrast: None, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        let tx = SceneTransaction { transforms, ..empty_tx(list, ClipTree::new()) };
        let (tex, view) = create_target(&device, extent);
        let mut driver = CompositorDriver::new(
            &device, &queue, UiRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None),
        );
        driver.render(&device, &queue, &view, extent, 0, Some(&tx));
        let alpha = px_at(&readback_rgba8(&device, &queue, &tex, extent), extent[0], 10, 104)[3];
        assert!(alpha >= 185, "1.6x 0.8 border must end at 9 px and not punch glass at (10,104): alpha={alpha}");
    }
    {
        let extent = [32u32, 32];
        let mut transforms = TransformTree::new();
        let tx09 = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [0.9, 0.9]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(32.0, 32.0), 1.75);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(0.0, 0.0, 10.0, 10.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [0.0; 4], border_color: [1.0; 4], border_width: 1.25,
            transform: tx09, clip: None, effect: EffectId::ROOT,
        });
        let tx = SceneTransaction { transforms, ..empty_tx(list, ClipTree::new()) };
        let (tex, view) = create_target(&device, extent);
        let mut driver = CompositorDriver::new(
            &device, &queue, UiRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None),
        );
        driver.render(&device, &queue, &view, extent, 0, Some(&tx));
        let alpha = px_at(&readback_rgba8(&device, &queue, &tex, extent), extent[0], 1, 7)[3];
        assert_eq!(alpha, 255, "1.75x 0.9 border width 1.96875 must pack to 32/16 and keep (1,7) opaque: alpha={alpha}");
    }
}

#[test]
fn recheck8_empty_corner_polyline_transparent_vertex_and_arc_split_match_main() {
    let (device, queue) = headless_device();
    let extent = [512u32, 512];

    let render_alpha = |shadow_rect: Rect, vertex: ctk_scene::PolylineVertex, probe: (u32, u32)| -> u8 {
        let mut transforms = TransformTree::new();
        let tx13 = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 3.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(512.0, 512.0), 1.0);
        list.push(DrawCmd::ShadowSdf {
            rect: shadow_rect, radii: Radii::ZERO, shape: ShapeKind::Squircle,
            color: [0.0, 0.0, 0.0, 0.5], offset: [0.0, 0.0], blur_radius: 0.0, spread: 2.0, cutout: None,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::Polyline {
            vertices: Arc::from([vertex]), closed: false, transform: tx13, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(160.0, 160.0, 192.0, 192.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            tint: [0.2, 0.2, 0.2, 0.5], border_color: [0.0; 4], border_width: 0.0,
            mode: GlassMode::CanvasBlur, contrast: None, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        let tx = SceneTransaction { transforms, ..empty_tx(list, ClipTree::new()) };
        let (tex, view) = create_target(&device, extent);
        let mut driver = CompositorDriver::new(
            &device, &queue, UiRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None),
        );
        driver.render(&device, &queue, &view, extent, 0, Some(&tx));
        px_at(&readback_rgba8(&device, &queue, &tex, extent), extent[0], probe.0, probe.1)[3]
    };

    let empty_corner_alpha = render_alpha(
        Rect::new(178.0, 160.0, 16.0, 16.0),
        ctk_scene::PolylineVertex::new([112.0, 20.0], 80.0, [1.0; 4]),
        (176, 168),
    );
    let transparent_vertex_alpha = render_alpha(
        Rect::new(178.0, 248.0, 16.0, 16.0),
        ctk_scene::PolylineVertex::new([112.0, 85.0], 80.0, [1.0, 1.0, 1.0, 0.0]),
        (176, 256),
    );

    let mut transforms = TransformTree::new();
    let tx13 = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 3.0]);
    transforms.resolve();
    let mut list = DisplayList::new(Size::new(512.0, 512.0), 1.0);
    list.push(DrawCmd::QuadSdf {
        rect: Rect::new(224.0, 216.0, 16.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
        fill: [0.2, 0.2, 0.24, 1.0], border_color: [0.0; 4], border_width: 0.0,
        transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
    });
    list.push(DrawCmd::GlassArc {
        center: [112.0, 20.0], radius: 36.0, thickness: 8.0,
        start_angle: 0.0, sweep_angle: std::f32::consts::TAU, round_caps: false, align: ctk_scene::StrokeAlign::Center,
        tint: [0.3, 0.4, 0.7, 0.55], contrast: None, mode: GlassMode::ElevatedBlur,
        transform: tx13, clip: None, effect: EffectId::ROOT,
    });
    let arc_splits = crate::classify_glass(&SceneTransaction { transforms, ..empty_tx(list, ClipTree::new()) }, extent).elevated.len();

    assert!(
        empty_corner_alpha >= 185 && transparent_vertex_alpha >= 185 && arc_splits == 0,
        "empty corner (alpha={empty_corner_alpha}), transparent vertex (alpha={transparent_vertex_alpha}), and (1,3) GlassArc (splits={arc_splits}) must match main"
    );
}

#[test]
fn glass_panel_negative_radii_renders_concave_corners() {
    let (device, queue) = headless_device();
    let extent = [160u32, 128];

    let render_panel = |with_underlay: bool| -> Vec<u8> {
        let (tex, view) = create_target(&device, extent);
        let renderer = UiRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Rgba8Unorm,
            SurfaceColorSpace::Srgb,
            None,
        );
        let mut driver = CompositorDriver::new(&device, &queue, renderer);
        let mut list = DisplayList::new(Size::new(160.0, 128.0), 1.0);
        if with_underlay {
            list.push(DrawCmd::QuadSdf {
                rect: Rect::new(20.0, 20.0, 16.0, 16.0),
                radii: Radii::ZERO,
                shape: ShapeKind::Squircle,
                fill: [0.0, 1.0, 0.0, 1.0],
                border_color: Color::TRANSPARENT.to_array(),
                border_width: 0.0,
                transform: TransformId::ROOT,
                clip: None,
                effect: EffectId::ROOT,
            });
        }
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(20.0, 20.0, 96.0, 80.0),
            radii: Radii::new(-16.0, 16.0, 16.0, -16.0),
            shape: ShapeKind::Squircle,
            tint: [0.15, 0.25, 0.85, 0.55],
            border_color: [1.0, 1.0, 1.0, 0.4],
            border_width: 1.0,
            mode: GlassMode::CanvasBlur,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
            contrast: None,
        });
        let tx = empty_tx(list, ClipTree::new());
        let _ = driver.render(&device, &queue, &view, extent, 0, Some(&tx));
        let prof2 = driver.render(&device, &queue, &view, extent, 0, Some(&tx));
        assert_eq!(prof2.alloc_count, 0);
        readback_rgba8(&device, &queue, &tex, extent)
    };

    let still_px = render_panel(false);
    assert_eq!(px_at(&still_px, extent[0], 24, 24)[3], 0, "TL concave cutout should be empty");
    assert_eq!(px_at(&still_px, extent[0], 24, 95)[3], 0, "BL concave cutout should be empty");
    assert_eq!(px_at(&still_px, extent[0], 114, 21)[3], 0, "TR convex cutout should be empty");
    assert_eq!(px_at(&still_px, extent[0], 114, 98)[3], 0, "BR convex cutout should be empty");
    for (name, sample) in [
        ("near_tl", px_at(&still_px, extent[0], 36, 36)),
        ("near_bl", px_at(&still_px, extent[0], 36, 83)),
        ("top_edge", px_at(&still_px, extent[0], 40, 23)),
        ("interior", px_at(&still_px, extent[0], 68, 60)),
    ] {
        assert!(sample[3] > 110 && sample[3] < 170, "{name} alpha mismatch: {sample:?}");
    }

    let underlay_px = render_panel(true);
    let exposed = px_at(&underlay_px, extent[0], 24, 24);
    assert!(
        exposed[1] > 220 && exposed[0] < 20 && exposed[2] < 20 && exposed[3] == 255,
        "concave glass must not occlude underlay in cutout: {exposed:?}"
    );
}

#[test]
fn glass_arc_renders_tint_stroke_in_sweep_with_round_caps() {
    let (device, queue) = headless_device();
    let extent = [192u32, 128];

    let render_arc = |tint: [f32; 4]| -> Vec<u8> {
        let (tex, view) = create_target(&device, extent);
        let renderer = UiRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Rgba8Unorm,
            SurfaceColorSpace::Srgb,
            None,
        );
        let mut driver = CompositorDriver::new(&device, &queue, renderer);
        let mut list = DisplayList::new(Size::new(192.0, 128.0), 1.0);
        list.push(DrawCmd::GlassArc {
            center: [96.0, 64.0],
            radius: 30.0,
            thickness: 10.0,
            start_angle: 0.0,
            sweep_angle: std::f32::consts::FRAC_PI_2,
            round_caps: true,
            align: StrokeAlign::Center,
            tint,
            contrast: None,
            mode: GlassMode::CanvasBlur,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        let tx = empty_tx(list, ClipTree::new());
        let _ = driver.render(&device, &queue, &view, extent, 0, Some(&tx));
        let prof2 = driver.render(&device, &queue, &view, extent, 0, Some(&tx));
        assert_eq!(prof2.alloc_count, 0);
        readback_rgba8(&device, &queue, &tex, extent)
    };

    let still_px = render_arc([0.1, 0.2, 0.9, 0.4]);
    assert_eq!(px_at(&still_px, extent[0], 96, 64)[3], 0, "inner hole must be empty");
    assert_eq!(px_at(&still_px, extent[0], 96, 34)[3], 0, "outside sweep top must be empty");
    assert_eq!(px_at(&still_px, extent[0], 66, 64)[3], 0, "outside sweep left must be empty");
    assert_eq!(px_at(&still_px, extent[0], 136, 104)[3], 0, "beyond outer radius must be empty");

    let still_mid = px_at(&still_px, extent[0], 117, 85);
    assert!(still_mid[3] > 80 && still_mid[3] < 130, "still arc alpha mismatch: {still_mid:?}");
    assert!(still_mid[2] > still_mid[0] && still_mid[2] > still_mid[1], "still arc tint: {still_mid:?}");
    assert!(px_at(&still_px, extent[0], 126, 61)[3] > 80, "still round cap missing");
}

#[derive(Default)]
struct CountingWaker(std::sync::atomic::AtomicU32);

impl ctk_loop::LoopWaker for CountingWaker {
    fn wake(&self) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }

    fn wait_until(&self, _deadline_ns: Option<u64>) {}
}

fn held_driver(held: &HeldPipelines, waker: Option<Arc<CountingWaker>>) -> (wgpu::Device, wgpu::Queue, CompositorDriver) {
    use ctk_loop::LoopHost;
    let (device, queue) = headless_device();
    let lane = ctk_loop::ThreadLoopHost::default().job_lane("ui pipeline test").unwrap();
    let host = PipelineHost::new(Arc::new(held.clone()), Some(lane), waker.map(|waker| waker as Arc<dyn ctk_loop::LoopWaker>));
    let renderer =
        UiRenderer::with_pipeline_host(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None, host);
    let driver = CompositorDriver::new(&device, &queue, renderer);
    (device, queue, driver)
}

fn wait_for_pipelines(driver: &CompositorDriver) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while driver.renderer.pipelines_pending() {
        assert!(std::time::Instant::now() < deadline, "pipelines never finished compiling");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[test]
fn web2_a_renderer_draws_nothing_while_its_pipelines_compile_and_wakes_its_loop_once_they_are_ready() {
    let held = HeldPipelines::default();
    let waker = Arc::new(CountingWaker::default());
    let (device, queue, mut driver) = held_driver(&held, Some(waker.clone()));
    let extent = [256u32, 256u32];
    let (_tex, view) = create_target(&device, extent);
    let scene = test_damage_scene([256.0, 256.0], 1.0, [0.0, 0.0]);

    assert!(driver.renderer.pipelines_pending());
    assert_eq!(driver.render(&device, &queue, &view, extent, 0, Some(&scene)).draw_calls, 0);
    assert_eq!(waker.0.load(std::sync::atomic::Ordering::Acquire), 0);

    held.release();
    wait_for_pipelines(&driver);
    assert!(waker.0.load(std::sync::atomic::Ordering::Acquire) > 0);
    assert!(driver.render(&device, &queue, &view, extent, 0, Some(&scene)).draw_calls > 0);

    let compiled = held.requested();
    driver.composition.set_rotation(1);
    assert!(driver.render(&device, &queue, &view, extent, 0, Some(&scene)).draw_calls > 0);
    driver.capture_outgoing(&device, &queue, &scene, extent);
    assert_eq!(held.requested(), compiled + 2, "the rotation resolve and the cross-fade pipelines are created through the host");
}

#[test]
fn the_interface_keeps_drawing_while_its_extended_range_pipelines_compile() {
    use crate::ChromeWorkingSpace::ExtendedSrgb;
    let held = HeldPipelines::default();
    let waker = Arc::new(CountingWaker::default());
    let (device, queue, mut driver) = held_driver(&held, Some(waker.clone()));
    let extent = [256u32, 256u32];
    let (_tex, view) = create_target(&device, extent);
    let scene = test_damage_scene([256.0, 256.0], 1.0, [0.0, 0.0]);
    held.release();
    wait_for_pipelines(&driver);
    held.hold();

    for _ in 0..3 {
        assert!(!driver.renderer.prepare_working_space(&device, ExtendedSrgb, None));
        assert!(!driver.renderer.pipelines_pending(), "the pipelines in use are ready");
        assert!(driver.render(&device, &queue, &view, extent, 0, Some(&scene)).draw_calls > 0);
    }

    let woken = waker.0.load(std::sync::atomic::Ordering::Acquire);
    held.release();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !driver.renderer.prepare_working_space(&device, ExtendedSrgb, None) {
        assert!(std::time::Instant::now() < deadline, "the extended range pipelines never finished");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(waker.0.load(std::sync::atomic::Ordering::Acquire) > woken);
    let compiled = held.requested();
    assert!(driver.composition.set_color_policy(ExtendedSrgb, Default::default()));
    let (_tex, view) = create_target_in(&device, extent, driver.composition.target_format());
    assert!(driver.render(&device, &queue, &view, extent, 0, Some(&scene)).draw_calls > 0);
    assert_eq!(held.requested(), compiled, "the switch compiles nothing");
}

#[test]
fn an_extended_range_interface_keeps_light_above_white_and_draws_the_rest_the_same() {
    use crate::ChromeWorkingSpace::{ExtendedSrgb, Srgb};
    let (device, queue) = headless_device();
    let extent = [96, 32];
    let renderer = UiRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None);
    let mut driver = CompositorDriver::new(&device, &queue, renderer);
    let mut list = DisplayList::new(Size::new(96., 32.), 1.);
    for (x, w, fill) in [
        (0., 48., [1.; 4]),
        (0., 24., [0.1, 0.4, 0.8, 0.5]),
        (48., 24., [0.8, 0.4, 0.2, 0.5]),
        (72., 24., [1.5, 1.25, 0.5, 1.]),
    ] {
        list.push(DrawCmd::QuadSdf { rect: Rect::new(x, 0., w, 32.), radii: Radii::uniform(6.),
            shape: ShapeKind::Squircle, fill, border_color: [0.; 4], border_width: 0.,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT });
    }
    let scene = empty_tx(list, ClipTree::new());
    let mut draw = |space| {
        driver.composition.set_color_policy(space, Default::default());
        let (tex, view) = create_target_in(&device, extent, driver.composition.target_format());
        driver.render(&device, &queue, &view, extent, 0, Some(&scene));
        tex
    };
    let ordinary = readback_rgba8(&device, &queue, &draw(Srgb), extent);
    let extended = draw(ExtendedSrgb);
    let extended: Vec<_> = readback_rgba16f(&device, &queue, &extended, extent).into_iter()
        .map(|texel| texel.map(|half| f32::from_bits((u32::from(half) << 13) + (112 << 23)))).collect();
    for (at, (code, light)) in ordinary.as_chunks::<4>().0.iter().zip(&extended).enumerate() {
        for (code, light) in code.iter().zip(light) {
            assert!((f32::from(*code) / 255. - light.min(1.)).abs() <= 1.01 / 255., "{at}: {code} became {light}");
        }
    }
    let bright = extended[16 * 96 + 84];
    assert!(bright.iter().zip([1.5, 1.25, 0.5, 1.]).all(|(light, expected)| (light - expected).abs() < 0.01), "{bright:?}");
    assert_eq!(ordinary, readback_rgba8(&device, &queue, &draw(Srgb), extent), "leaving the range restores the ordinary picture");
}

#[test]
fn web2_a_pipeline_that_fails_to_compile_leaves_its_slot_empty_instead_of_stopping_the_app() {
    let held = HeldPipelines::default();
    let (device, queue, mut driver) = held_driver(&held, None);
    let extent = [256u32, 256u32];
    let (_tex, view) = create_target(&device, extent);
    let scene = test_damage_scene([256.0, 256.0], 1.0, [0.0, 0.0]);
    held.refuse();
    wait_for_pipelines(&driver);
    assert!(!driver.renderer.pipelines_ready());
    assert_eq!(driver.render(&device, &queue, &view, extent, 0, Some(&scene)).draw_calls, 0);
}

#[test]
fn uc3_icon_atlas_keeps_room_for_this_frame_after_animated_sizes_fill_it() {
    struct Dot;
    impl crate::IconSet for Dot {
        fn svg(&self, _: &str) -> Option<&'static str> {
            Some(r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><circle fill="currentColor" cx="8" cy="8" r="6"/></svg>"#)
        }
    }
    let (device, queue) = headless_device();
    let mut atlas = crate::icons::IconAtlas::new(&device);
    atlas.register(Arc::new(Dot));
    let (chevron, page) = (ctk_scene::IconId::from_static("chevron-down"), ctk_scene::IconId::from_static("page"));
    for size in 24..=200 {
        atlas.begin_frame();
        assert!(atlas.get_or_rasterize(&device, &queue, chevron, size, [1.0; 4]).is_some(), "a dialog opening at {size} px");
    }
    atlas.begin_frame();
    for size in [32, 48, 96] {
        assert!(atlas.get_or_rasterize(&device, &queue, page, size, [1.0; 4]).is_some(), "the settled dialog's {size} px icon draws nothing");
    }
}

#[test]
fn large_icons_get_their_own_texture_and_release_it_when_a_newer_size_replaces_it() {
    struct Dot;
    impl crate::IconSet for Dot {
        fn svg(&self, _: &str) -> Option<&'static str> {
            Some(r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><circle fill="currentColor" cx="8" cy="8" r="6"/></svg>"#)
        }
    }
    let (device, queue) = headless_device();
    let mut atlas = crate::icons::IconAtlas::new(&device);
    atlas.register(Arc::new(Dot));
    let dot = ctk_scene::IconId::from_static("dot");
    atlas.begin_frame();
    let (small, _) = atlas.get_or_rasterize(&device, &queue, dot, 256, [1.0; 4]).unwrap();
    let (first, _) = atlas.get_or_rasterize(&device, &queue, dot, 756, [1.0; 4]).unwrap();
    assert_eq!(small.texture_id, 0);
    assert_ne!(first.texture_id, 0);
    assert_eq!(atlas.take_created().iter().map(|(id, _)| *id).collect::<Vec<_>>(), [first.texture_id]);
    assert_eq!(atlas.get_or_rasterize(&device, &queue, dot, 756, [1.0; 4]).unwrap().0, first);
    assert!(atlas.take_created().is_empty() && atlas.take_released().is_empty());
    atlas.begin_frame();
    let (second, _) = atlas.get_or_rasterize(&device, &queue, dot, 504, [1.0; 4]).unwrap();
    assert_ne!(second.texture_id, first.texture_id);
    assert_eq!(atlas.take_released(), [first.texture_id]);
    atlas.register(Arc::new(Dot));
    assert_eq!(atlas.take_released(), [second.texture_id]);
}

fn glass_scene(scale: f32) -> SceneTransaction {
    let mut list = DisplayList::new(Size::new(600.0, 400.0), scale);
    list.push(DrawCmd::QuadSdf {
        rect: Rect::new(90.0, 70.0, 40.0, 40.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
        fill: [0.3, 0.3, 0.3, 1.0], border_color: [0.0; 4], border_width: 0.0,
        transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
    });
    for (rect, mode) in [(Rect::new(80.0, 60.0, 200.0, 220.0), GlassMode::ElevatedBlur), (Rect::new(400.0, 60.0, 150.0, 150.0), GlassMode::CanvasBlur)] {
        list.push(DrawCmd::GlassPanel {
            rect, radii: Radii::uniform(TEST_SURFACE_RADIUS), shape: ShapeKind::Squircle, tint: [0.2, 0.2, 0.2, 0.7],
            border_color: [1.0; 4], border_width: 1.0, mode, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
            contrast: None,
        });
    }
    let mut transforms = TransformTree::new();
    transforms.resolve();
    SceneTransaction { transforms, ..empty_tx(list, ClipTree::new()) }
}

#[test]
fn classify_glass_splits_elevated_layers_and_lists_contrast_fallbacks() {
    let rule = contrast(0.302748, ctk_scene::ContrastSide::Lighter, None);
    let stepped = ctk_scene::GlassContrast { step: Some(ctk_scene::ContrastStep { magnitude: 0.0438, prefer: ctk_scene::StepDirection::TowardInk, mode: ctk_scene::StepMode::Probed }), ..rule };
    let mut list = DisplayList::new(Size::new(600.0, 400.0), 2.0);
    list.push(DrawCmd::QuadSdf {
        rect: Rect::new(90.0, 70.0, 40.0, 40.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
        fill: [0.3, 0.3, 0.3, 1.0], border_color: [0.0; 4], border_width: 0.0,
        transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
    });
    list.push(contrast_panel(Rect::new(400.0, 60.0, 150.0, 150.0), GlassMode::CanvasBlur, [0.9, 0.9, 0.9, 1.0], rule));
    list.push(DrawCmd::GlassPanel { rect: Rect::new(400.0, 260.0, 100.0, 100.0), radii: Radii::uniform(12.), shape: ShapeKind::Circle,
        tint: [0.1; 4], border_color: [0.; 4], border_width: 0., mode: GlassMode::CanvasBlur, transform: TransformId::ROOT,
        clip: None, effect: EffectId::ROOT, contrast: None });
    list.push(contrast_panel(Rect::new(80.0, 60.0, 200.0, 220.0), GlassMode::ElevatedBlur, [0.2, 0.2, 0.2, 0.5], stepped));
    let mut transforms = TransformTree::new();
    transforms.resolve();
    let scene = SceneTransaction { transforms, ..empty_tx(list, ClipTree::new()) };
    let classified = crate::classify_glass(&scene, [1200, 800]);
    assert_eq!(classified.masks.len(), 2, "base layer holds the two CanvasBlur masks");
    assert_eq!(classified.elevated.len(), 1, "ElevatedBlur over base UI splits into one elevated layer");
    assert_eq!(classified.elevated[0].masks.len(), 1);
    assert_eq!(classified.fallbacks.len(), 2, "both contrast panels record fallbacks while canvas is held");
    assert_eq!(classified.fallbacks[0], crate::GlassFallback {
        shape: crate::BackdropMaskShape::Rounded { bounds: [800.0, 120.0, 300.0, 300.0], radii: [24.0; 4], circle: false },
        color: [0.9, 0.9, 0.9, 1.0]
    });
}

#[test]
fn contrast_glass_arcs_record_their_rule_and_fallback_and_leave_no_tint_ink() {
    let rule = contrast(0.302748, ctk_scene::ContrastSide::Lighter, Some((0.0199, ctk_scene::StepDirection::TowardInk)));
    let arc = |tint: [f32; 4], contrast| DrawCmd::GlassArc {
        center: [40., 40.], radius: 20., thickness: 8., start_angle: 0., sweep_angle: 2., round_caps: true, align: StrokeAlign::Center,
        tint, contrast, mode: GlassMode::CanvasBlur, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
    };
    let classify = |first: DrawCmd| {
        let mut list = DisplayList::new(Size::new(80., 80.), 1.);
        list.push(first);
        list.push(contrast_panel(Rect::new(30., 30., 40., 40.), GlassMode::CanvasBlur, [0.5; 4], rule));
        crate::classify_glass(&empty_tx(list, ClipTree::new()), [80, 80])
    };
    let plain = classify(arc([0.2, 0.2, 0.2, 0.5], None));
    assert_eq!((plain.masks[0].contrast, plain.masks[0].strength, plain.fallbacks.len()), (None, 1.0, 1));
    assert_eq!(plain.punches.iter().map(|p| p.cmd_idx).collect::<Vec<_>>(), [1], "the plain arc's tint is ink the panel above punches");
    let lens = classify(arc([0.3, 0.3, 0.3, 0.5], Some(rule)));
    assert_eq!((lens.masks[0].contrast, lens.masks[0].strength), (Some(rule), 0.5));
    assert_eq!(lens.fallbacks[0], crate::GlassFallback { shape: lens.masks[0].shape, color: [0.3, 0.3, 0.3, 0.5] });
    assert!(lens.punches.is_empty(), "a contrast arc draws its body, not its tint: {:?}", lens.punches);
    let hidden = classify(arc([0.3, 0.3, 0.3, 0.0], Some(rule)));
    assert_eq!((hidden.masks.len(), hidden.fallbacks.len()), (1, 1), "a contrast arc with no strength leaves no glass");
}

#[test]
fn popover_elevated_glass_emits_body_and_arrow_masks_keeps_own_shadow_and_skips_opaque() {
    use ctk_scene::{BackgroundClip, PopupOutline, PopupPointer};
    let pointers = [
        ("top", PopupPointer { base: [160.0, 100.0], tip: [160.0, 88.0], half_width: 12.0 }),
        ("right", PopupPointer { base: [260.0, 160.0], tip: [272.0, 160.0], half_width: 12.0 }),
        ("bottom", PopupPointer { base: [160.0, 220.0], tip: [160.0, 232.0], half_width: 12.0 }),
        ("left", PopupPointer { base: [100.0, 160.0], tip: [88.0, 160.0], half_width: 12.0 }),
    ];
    for (dir, pointer) in pointers {
        let mut list = DisplayList::new(Size::new(600.0, 400.0), 2.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(0.0, 0.0, 600.0, 400.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [0.2, 0.2, 0.2, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        let body = Rect::new(100.0, 100.0, 160.0, 120.0);
        list.push(DrawCmd::ShadowSdf {
            rect: body, radii: Radii::uniform(15.0), shape: ShapeKind::Squircle,
            color: [0.0, 0.0, 0.0, 0.24], offset: [0.0, 4.0], blur_radius: 16.0, spread: 0.0,
            cutout: None, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::Popover {
            outline: PopupOutline { rect: body, radius: 15.0, shape: ShapeKind::Squircle, pointer: Some(pointer) },
            background_clip: BackgroundClip::PaddingBox,
            fill: [0.25, 0.25, 0.25, 0.88], border_color: [0.0, 0.0, 0.0, 0.14], border_width: 1.0,
            glass: Some(GlassMode::ElevatedBlur), contrast: None,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        let mut transforms = TransformTree::new();
        transforms.resolve();
        let scene = SceneTransaction { transforms, ..empty_tx(list, ClipTree::new()) };
        let classified = crate::classify_glass(&scene, [1200, 800]);
        assert_eq!(classified.elevated.len(), 1, "{dir}: popover creates one elevated layer");
        assert_eq!(classified.elevated[0].split_idx, 1, "{dir}: own shadow stays inside elevated split");
        assert_eq!(classified.elevated[0].masks.len(), 2, "{dir}: emits body Rounded mask and arrow Triangle mask");
        assert_eq!(
            classified.elevated[0].masks[0].shape,
            crate::BackdropMaskShape::Rounded { bounds: [200.0, 200.0, 320.0, 240.0], radii: [30.0; 4], circle: false },
            "{dir}: body mask matches scaled outline rect"
        );
        let crate::BackdropMaskShape::Triangle { points, exterior } = classified.elevated[0].masks[1].shape else {
            panic!("{dir}: second mask must be Triangle");
        };
        assert_eq!(exterior, 6, "{dir}: base seam is hard edge and two slopes are antialiased");
        let signed_area2 = (points[2] - points[0]) * (points[5] - points[1]) - (points[3] - points[1]) * (points[4] - points[0]);
        assert!(signed_area2 > 0.0, "{dir}: triangle winding is clockwise in Y-down screen space: {points:?}");
    }

    let mut opaque_list = DisplayList::new(Size::new(400.0, 300.0), 1.0);
    opaque_list.push(DrawCmd::Popover {
        outline: PopupOutline::rectangular(Rect::new(40.0, 40.0, 120.0, 80.0)),
        background_clip: BackgroundClip::PaddingBox,
        fill: [0.25, 0.25, 0.25, 1.0], border_color: [0.0; 4], border_width: 1.0,
        glass: None, contrast: None,
        transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
    });
    let mut transforms = TransformTree::new();
    transforms.resolve();
    let opaque_scene = SceneTransaction { transforms, ..empty_tx(opaque_list, ClipTree::new()) };
    let opaque = crate::classify_glass(&opaque_scene, [400, 300]);
    assert!(opaque.masks.is_empty() && opaque.elevated.is_empty(), "opaque popover emits no blur masks");
}

#[test]
fn elevated_menu_glass_forces_split_through_fade_out_and_reserves_last_slot_on_overflow() {
    use ctk_scene::{BackgroundClip, EffectTree, PopupOutline};
    let make_menu = |rect: Rect, tx: TransformId, effect: EffectId| DrawCmd::Popover {
        outline: PopupOutline { rect, radius: 15.0, shape: ShapeKind::Squircle, pointer: None },
        background_clip: BackgroundClip::PaddingBox,
        fill: [0.25, 0.25, 0.25, 0.88], border_color: [0.0; 4], border_width: 1.0,
        glass: Some(GlassMode::ElevatedBlur), contrast: None,
        transform: tx, clip: None, effect,
    };
    let make_panel = |rect: Rect, tx: TransformId| DrawCmd::GlassPanel {
        rect, radii: Radii::uniform(12.0), shape: ShapeKind::Squircle,
        tint: [0.25, 0.25, 0.25, 0.85], border_color: [0.0; 4], border_width: 0.0,
        mode: GlassMode::ElevatedBlur, contrast: None, transform: tx, clip: None, effect: EffectId::ROOT,
    };

    for (opacity, want_splits) in [(1.0_f32, 1usize), (0.12_f32, 1usize), (0.0_f32, 0usize)] {
        let mut list = DisplayList::new(Size::new(600.0, 400.0), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(0.0, 0.0, 20.0, 20.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [0.1, 0.1, 0.1, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        let mut effects = EffectTree::new();
        let eff = effects.push(Some(EffectId::ROOT), opacity);
        list.push(make_menu(Rect::new(350.0, 200.0, 140.0, 100.0), TransformId::ROOT, eff));
        let mut transforms = TransformTree::new();
        transforms.resolve();
        let scene = SceneTransaction { transforms, effects, ..empty_tx(list, ClipTree::new()) };
        let classified = crate::classify_glass(&scene, [600, 400]);
        assert_eq!(classified.elevated.len(), want_splits, "opacity={opacity}: menu forces elevated split over open canvas until opacity reaches 0");
    }

    let mut list = DisplayList::new(Size::new(800.0, 600.0), 1.0);
    let mut transforms = TransformTree::new();
    let t_float = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
    let t_drawer = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
    let t_drag = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
    let t_menu = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
    let t_sub = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
    transforms.resolve();

    list.push(DrawCmd::QuadSdf {
        rect: Rect::new(0.0, 0.0, 800.0, 600.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
        fill: [0.2, 0.2, 0.2, 1.0], border_color: [0.0; 4], border_width: 0.0,
        transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
    });
    list.push(make_panel(Rect::new(60.0, 60.0, 220.0, 220.0), t_float));
    list.push(make_panel(Rect::new(100.0, 80.0, 220.0, 220.0), t_drawer));
    list.push(make_panel(Rect::new(140.0, 100.0, 220.0, 220.0), t_drag));
    let menu_idx = list.commands.len();
    list.push(make_menu(Rect::new(160.0, 120.0, 180.0, 140.0), t_menu, EffectId::ROOT));
    list.push(make_menu(Rect::new(300.0, 140.0, 160.0, 120.0), t_sub, EffectId::ROOT));

    let scene = SceneTransaction { transforms, ..empty_tx(list, ClipTree::new()) };
    let classified = crate::classify_glass(&scene, [800, 600]);
    assert_eq!(classified.elevated.len(), crate::MAX_ELEVATED_LAYERS, "total elevated layers stay capped at 3");
    assert_eq!(classified.elevated[0].split_idx, 1, "layer 0 is floating panel");
    assert_eq!(classified.elevated[0].masks.len(), 1);
    assert_eq!(classified.elevated[1].split_idx, 2, "layer 1 is drawer shared with overflow dragged panel");
    assert_eq!(classified.elevated[1].masks.len(), 2, "dragged panel shares drawer layer on overflow");
    assert_eq!(classified.elevated[2].split_idx, menu_idx, "last layer is reserved for the menu cascade");
    assert_eq!(classified.elevated[2].masks.len(), 2, "menu and submenu share the reserved menu layer");
    assert!(classified.punches.iter().any(|p| p.cmd_idx == 3), "dragged panel punches overlapping drawer in shared layer");
    assert!(classified.punches.iter().any(|p| p.cmd_idx == menu_idx + 1), "overlapping submenu punches parent menu in shared menu layer");
}

#[test]
fn reserved_elevated_layer_keeps_connector_and_shadow_over_clear_canvas_and_at_the_cap() {
    let make_panel = |rect: Rect, transform: TransformId| DrawCmd::GlassPanel {
        rect, radii: Radii::uniform(12.0), shape: ShapeKind::Squircle,
        tint: [0.15, 0.15, 0.17, 0.78], border_color: [1.0, 1.0, 1.0, 0.1], border_width: 1.0,
        mode: GlassMode::ElevatedBlur, contrast: None, transform, clip: None, effect: EffectId::ROOT,
    };
    let make_shadow = |rect: Rect| DrawCmd::ShadowSdf {
        rect, radii: Radii::uniform(12.0), shape: ShapeKind::Squircle,
        color: [0.0, 0.0, 0.0, 0.25], offset: [0.0, 4.0], blur_radius: 16.0, spread: 0.0,
        cutout: None, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
    };

    let mut clear_list = DisplayList::new(Size::new(400.0, 600.0), 1.0);
    let menu_start = clear_list.commands.len();
    clear_list.push(make_panel(Rect::new(20.0, 40.0, 32.0, 14.0), TransformId::ROOT));
    clear_list.push(make_shadow(Rect::new(12.0, 54.0, 260.0, 320.0)));
    clear_list.push(make_panel(Rect::new(12.0, 54.0, 260.0, 320.0), TransformId::ROOT));
    let menu_end = clear_list.commands.len();
    clear_list.layers.push(RetainedLayer {
        id: 7, revision: 1, start: menu_start, end: menu_end,
        transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT, reserved_elevated: true,
    });
    let clear = crate::classify_glass(&empty_tx(clear_list, ClipTree::new()), [400, 600]);
    assert_eq!(clear.elevated.len(), 1, "reserved layer elevates even over clear canvas");
    assert_eq!(clear.elevated[0].split_idx, menu_start, "split begins before connector and shadow");
    assert_eq!(clear.elevated[0].masks.len(), 2, "connector and body share the reserved elevated layer");

    let mut capped = DisplayList::new(Size::new(800.0, 600.0), 1.0);
    let mut transforms = TransformTree::new();
    let t1 = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
    let t2 = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
    let t3 = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
    transforms.resolve();
    capped.push(DrawCmd::QuadSdf {
        rect: Rect::new(0.0, 0.0, 800.0, 600.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
        fill: [0.2, 0.2, 0.2, 1.0], border_color: [0.0; 4], border_width: 0.0,
        transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
    });
    capped.push(make_panel(Rect::new(40.0, 40.0, 220.0, 220.0), t1));
    capped.push(make_panel(Rect::new(80.0, 60.0, 220.0, 220.0), t2));
    capped.push(make_panel(Rect::new(120.0, 80.0, 220.0, 220.0), t3));
    let cap_start = capped.commands.len();
    capped.push(make_panel(Rect::new(140.0, 40.0, 32.0, 14.0), TransformId::ROOT));
    capped.push(make_shadow(Rect::new(130.0, 54.0, 240.0, 300.0)));
    capped.push(make_panel(Rect::new(130.0, 54.0, 240.0, 300.0), TransformId::ROOT));
    let cap_end = capped.commands.len();
    capped.layers.push(RetainedLayer {
        id: 8, revision: 1, start: cap_start, end: cap_end,
        transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT, reserved_elevated: true,
    });
    let at_cap = crate::classify_glass(&SceneTransaction { transforms, ..empty_tx(capped, ClipTree::new()) }, [800, 600]);
    assert_eq!(at_cap.elevated.len(), crate::MAX_ELEVATED_LAYERS);
    assert_eq!(at_cap.elevated[2].split_idx, cap_start, "reserved phone menu takes the last slot at the cap");
    assert_eq!(at_cap.elevated[2].masks.len(), 2);
}

fn filled_texture(device: &wgpu::Device, queue: &wgpu::Queue, extent: [u32; 2], format: wgpu::TextureFormat, usage: wgpu::TextureUsages, texel: impl Fn(u32, u32) -> [u8; 4]) -> wgpu::Texture {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("composed test texture"), size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format, usage, view_formats: &[],
    });
    let bytes: Vec<u8> = (0..extent[1]).flat_map(|y| (0..extent[0]).map(move |x| (x, y))).flat_map(|(x, y)| texel(x, y)).collect();
    queue.write_texture(texture.as_image_copy(), &bytes,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(extent[0] * 4), rows_per_image: None },
        wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 });
    texture
}

fn counting_wake() -> (Arc<dyn crate::PresentChrome>, Arc<std::sync::atomic::AtomicUsize>) {
    let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let wake = { let wakes = wakes.clone(); Arc::new(move || { wakes.fetch_add(1, std::sync::atomic::Ordering::AcqRel); }) };
    (wake, wakes)
}

#[test]
fn a_canvas_that_cannot_open_its_gpu_wakes_the_waiting_compositor_once_with_the_reason() {
    let chrome = crate::ComposedChrome::default();
    let (wake, wakes) = counting_wake();
    assert!(matches!(chrome.canvas_gpu(&wake), Ok(None)));
    assert!(matches!(chrome.canvas_gpu(&wake), Ok(None)));
    chrome.open_canvas_gpu(Err("The window surface could not be created".into()));
    assert_eq!(wakes.load(std::sync::atomic::Ordering::Acquire), 1, "one wake however often the compositor asked");
    assert_eq!(chrome.canvas_gpu(&wake).err().as_deref(), Some("The window surface could not be created"));
    chrome.open_canvas_gpu(Err("a later failure".into()));
    assert_eq!(chrome.canvas_gpu(&wake).err().as_deref(), Some("The window surface could not be created"), "the first outcome stands");
}

#[test]
fn the_gpu_the_canvas_opens_is_the_device_the_waiting_compositor_takes() {
    let (adapter, device, queue) = headless_gpu();
    let chrome = crate::ComposedChrome::default();
    let (wake, wakes) = counting_wake();
    assert!(matches!(chrome.canvas_gpu(&wake), Ok(None)));
    chrome.open_canvas_gpu(Ok(crate::CanvasGpu { adapter, device: device.clone(), queue }));
    assert_eq!(wakes.load(std::sync::atomic::Ordering::Acquire), 1);
    assert!(chrome.canvas_gpu(&wake).unwrap().is_some_and(|gpu| gpu.device == device));
}

#[test]
fn the_canvas_frame_composites_the_retained_ui_once_over_its_own_pixels() {
    let (device, queue) = headless_device();
    let canvas_extent = [64, 32];
    let canvas_px = [40u8, 80, 160, 255];
    let canvas = filled_texture(&device, &queue, canvas_extent, wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST, |_, _| canvas_px);
    let chrome_texture = filled_texture(&device, &queue, [48, 32], crate::CHROME_FORMAT, crate::CHROME_USAGE | wgpu::TextureUsages::COPY_DST,
        |x, _| if x < 16 { [0; 4] } else { [128, 0, 0, 128] });
    let chrome = Arc::new(crate::ComposedChrome::default());
    let presents = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    chrome.present_with({ let presents = presents.clone(); Arc::new(move || { presents.fetch_add(1, std::sync::atomic::Ordering::AcqRel); }) });
    chrome.set_textures(&device, [chrome_texture.clone(), chrome_texture.clone()]);
    assert!(chrome.latest().is_none());
    let hover = ctk_scene::PixelRect { x: 20, y: 4, width: 8, height: 8 };
    chrome.publish(&chrome_texture, Vec::new(), 1, 0, [48, 32], 1.0, 0.0, None, &[], &[], Vec::new(), Vec::new(), None, false, false, None);
    assert_eq!(chrome.damage_since(0, 1, [48, 32], 0).base, vec![ctk_scene::PixelRect { x: 0, y: 0, width: 48, height: 32 }], "a new UI texture damages all of it");
    chrome.publish(&chrome_texture, Vec::new(), 2, 0, [48, 32], 1.0, 0.0, None, &[hover], &[], Vec::new(), Vec::new(), None, false, false, None);
    assert_eq!(chrome.damage_since(1, 2, [48, 32], 0).base, vec![hover], "later UI frames damage only what they redrew");
    assert!(chrome.damage_since(2, 2, [48, 32], 0).base.is_empty());
    let frame = chrome.latest().unwrap();
    assert_eq!((frame.geometry, frame.revision, presents.load(std::sync::atomic::Ordering::Acquire)), (2, 2, 2), "each UI frame asks the canvas to present");

    let mut overlay = crate::ChromeOverlay::new(&device, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, 0);
    let view = canvas.create_view(&Default::default());
    let mut encoder = device.create_command_encoder(&Default::default());
    let (pipeline, group) = overlay.bind(&device, &frame.texture).unwrap();
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("canvas frame"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &view, resolve_target: None, depth_slice: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
        })],
        ..Default::default()
    });
    pass.set_pipeline(&pipeline);
    pass.set_bind_group(0, &group, &[]);
    pass.draw(0..3, 0..1);
    drop(pass);
    queue.submit([encoder.finish()]);
    let pixels = readback_rgba8(&device, &queue, &canvas, canvas_extent);
    let over = |ui: u8, c: u8| (f32::from(ui) + f32::from(c) * (1.0 - 128.0 / 255.0)).round() as i32;
    let expected_ui = [over(128, canvas_px[0]), over(0, canvas_px[1]), over(0, canvas_px[2]), 255];
    for (x, expected) in [(4, canvas_px.map(i32::from)), (30, expected_ui), (60, canvas_px.map(i32::from))] {
        let got = px_at(&pixels, canvas_extent[0], x, 10).map(i32::from);
        assert!(got.iter().zip(expected).all(|(g, e)| (g - e).abs() <= 1), "x {x}: got {got:?}, expected {expected:?}");
    }

    for (format, space) in [
        (wgpu::TextureFormat::Bgra8Unorm, SurfaceColorSpace::DisplayP3),
        (wgpu::TextureFormat::Rgba8UnormSrgb, SurfaceColorSpace::Srgb),
        (wgpu::TextureFormat::Rgba16Float, SurfaceColorSpace::ExtendedLinearSrgb),
        (wgpu::TextureFormat::Rgba16Float, SurfaceColorSpace::ExtendedSrgb),
        (wgpu::TextureFormat::Rgba16Float, SurfaceColorSpace::WindowsScrgb),
        (wgpu::TextureFormat::Rgba16Float, SurfaceColorSpace::Bt2100Pq),
    ] {
        for turns in 0..4 {
            assert!(crate::ChromeOverlay::new(&device, format, space, turns).targets(format, space, turns));
        }
    }
}

#[test]
fn composed_chrome_overlay_reuses_compiled_pipeline_per_device_and_format() {
    let (device, _) = headless_device();
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("overlay cache chrome"),
        size: wgpu::Extent3d { width: 16, height: 16, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: crate::CHROME_FORMAT, usage: crate::CHROME_USAGE, view_formats: &[],
    });
    let chrome = crate::ComposedChrome::default();
    let mut first = chrome.overlay(&device, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, 0);
    let mut second = chrome.overlay(&device, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, 4);
    let mut other_format = chrome.overlay(&device, wgpu::TextureFormat::Bgra8Unorm, SurfaceColorSpace::Srgb, 0);
    let (p_first, _) = first.bind(&device, &texture).unwrap();
    let (p_second, _) = second.bind(&device, &texture).unwrap();
    let (p_other, _) = other_format.bind(&device, &texture).unwrap();
    assert_eq!(p_first, p_second);
    assert_ne!(p_first, p_other);
}

#[test]
fn the_ui_renders_beside_the_frame_the_canvas_holds_and_waits_while_both_are_taken() {
    let (device, _) = headless_device();
    let image = |label| device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label), size: wgpu::Extent3d { width: 48, height: 32, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: crate::CHROME_FORMAT, usage: crate::CHROME_USAGE, view_formats: &[],
    });
    let chrome = crate::ComposedChrome::default();
    let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    chrome.compose({ let wakes = wakes.clone(); Arc::new(move || { wakes.fetch_add(1, std::sync::atomic::Ordering::AcqRel); }) });
    chrome.set_textures(&device, [image("first UI image"), image("second UI image")]);
    let canvas_screen = vec![ctk_scene::PixelRect { x: 0, y: 0, width: 48, height: 16 }];
    let flight = vec![ctk_scene::PixelRect { x: 0, y: 0, width: 48, height: 32 }];

    let (first, age) = chrome.acquire().unwrap();
    assert_eq!(age, 0);
    chrome.publish(&first, Vec::new(), 1, 0, [48, 32], 1.0, 0.0, None, &[], &[], canvas_screen.clone(), Vec::new(), None, false, false, None);
    let held = chrome.latest().unwrap();
    let (second, age) = chrome.acquire().unwrap();
    assert!(second != held.texture, "the UI renders its next frame beside the one the canvas is compositing");
    assert_eq!(age, 0);
    chrome.publish(&second, Vec::new(), 1, 0, [48, 32], 1.0, 0.0, None, &flight, &[], flight.clone(), Vec::new(), None, false, true, None);
    assert!(held.texture == first && held.coverage == canvas_screen && !held.hides_content, "the held frame keeps its own image and coverage");
    assert_eq!(chrome.damage_since(held.revision, held.revision + 1, [48, 32], 0).base, flight);

    assert!(chrome.acquire().is_none(), "with the newest frame untaken and the other held, the UI waits instead of drawing into either");
    assert_eq!(wakes.load(std::sync::atomic::Ordering::Acquire), 0);
    drop(held);
    assert_eq!(wakes.load(std::sync::atomic::Ordering::Acquire), 1, "the canvas releasing its frame wakes the waiting UI");
    let (third, age) = chrome.acquire().unwrap();
    assert!(third == first && age == 2, "the UI reuses the released image and redraws what changed in the last two frames");
    let newest = chrome.latest().unwrap();
    assert!(newest.texture == second && newest.coverage == flight && newest.hides_content);
}

#[test]
fn composed_chrome_publish_reports_when_previous_frame_has_presented_and_released() {
    let (device, _) = headless_device();
    let image = |label| device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label), size: wgpu::Extent3d { width: 48, height: 32, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: crate::CHROME_FORMAT, usage: crate::CHROME_USAGE, view_formats: &[],
    });
    let chrome = crate::ComposedChrome::default();
    chrome.present_with(Arc::new(|| {}));
    chrome.set_textures(&device, [image("slot 0"), image("slot 1")]);

    let (t0, _) = chrome.acquire().unwrap();
    assert!(chrome.publish(&t0, Vec::new(), 1, 0, [48, 32], 1.0, 0.0, None, &[], &[], Vec::new(), Vec::new(), None, false, false, None), "first frame has no prior presenter backlog");
    let (t1, _) = chrome.acquire().unwrap();
    assert!(!chrome.publish(&t1, Vec::new(), 1, 0, [48, 32], 1.0, 0.0, None, &[], &[], Vec::new(), Vec::new(), None, false, false, None), "uncommitted prior frame signals presenter backlog");
    let held = chrome.latest().unwrap();
    chrome.mark_committed(held.revision);
    let (t2, _) = chrome.acquire().unwrap();
    assert!(!chrome.publish(&t2, Vec::new(), 1, 0, [48, 32], 1.0, 0.0, None, &[], &[], Vec::new(), Vec::new(), None, false, false, None), "still-leased prior frame signals presenter backlog");
    drop(held);
    let current = chrome.latest().unwrap();
    chrome.mark_committed(current.revision);
    drop(current);
    let (t3, _) = chrome.acquire().unwrap();
    assert!(chrome.publish(&t3, Vec::new(), 1, 0, [48, 32], 1.0, 0.0, None, &[], &[], Vec::new(), Vec::new(), None, false, false, None), "committed and released prior frame clears presenter backlog");
}

#[test]
fn ui_coverage_is_disjoint_tiles_around_the_ui_and_leaves_the_canvas_out() {
    let scene = glass_scene(2.0);
    let coverage = crate::chrome_coverage(&scene, [1200, 800]);
    let area = |r: &ctk_scene::PixelRect| u64::from(r.width) * u64::from(r.height);
    for (i, a) in coverage.iter().enumerate() {
        assert!(coverage[i + 1..].iter().all(|b| a.intersect(*b).is_empty()), "{a:?} overlaps another rect, so the UI would blend twice");
    }
    for panel in [ctk_scene::PixelRect { x: 160, y: 120, width: 400, height: 440 }, ctk_scene::PixelRect { x: 800, y: 120, width: 300, height: 300 }] {
        assert_eq!(coverage.iter().map(|r| area(&r.intersect(panel))).sum::<u64>(), area(&panel), "every panel pixel is covered");
    }
    assert!(coverage.iter().all(|r| r.intersect(ctk_scene::PixelRect { x: 0, y: 700, width: 1200, height: 100 }).is_empty()), "the canvas below the panels is not blended");
}

#[test]
fn scaled_dialog_surface_transforms_text_glyphs_icons_and_quads_rigidly_with_frame() {
    let (device, queue) = headless_device();
    let mut renderer = UiRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None);
    let viewport = [1200.0f32, 900.0];
    let card = Rect::new(240.0, 170.0, 720.0, 560.0);
    let pivot = [viewport[0] * 0.5, viewport[1] * 0.5];

    let build_scene = |scale: f32, zoom: f32| {
        let mut transforms = TransformTree::new();
        let tx = transforms.push(
            Some(TransformId::ROOT),
            [pivot[0] * (1.0 - zoom), pivot[1] * (1.0 - zoom)],
            [zoom, zoom],
        );
        transforms.resolve();
        let mut clips = ClipTree::new();
        let body_clip = clips.push(ClipNode {
            parent: None,
            rect: Rect::new(card.x + 12.0, card.y + 52.0, card.width - 24.0, card.height - 64.0),
            radii: Radii::uniform(12.0),
            shape: ShapeKind::Squircle,
            transform: tx,
        });
        let mut list = DisplayList::new(Size::new(viewport[0], viewport[1]), scale);
        list.push(DrawCmd::ShadowSdf {
            rect: card,
            radii: Radii::uniform(22.0),
            shape: ShapeKind::Squircle,
            color: [0.0, 0.0, 0.0, 0.25],
            offset: [0.0, 6.0],
            blur_radius: 16.0,
            spread: 0.0,
            cutout: None,
            transform: tx,
            clip: None,
            effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: card,
            radii: Radii::uniform(22.0),
            shape: ShapeKind::Squircle,
            fill: [0.16, 0.16, 0.18, 1.0],
            border_color: [1.0, 1.0, 1.0, 0.15],
            border_width: 1.0,
            transform: tx,
            clip: None,
            effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(card.x + 16.0, card.y + 8.0, 88.0, 34.0),
            radii: Radii::uniform(10.0),
            shape: ShapeKind::Squircle,
            fill: [0.25, 0.25, 0.29, 1.0],
            border_color: [1.0, 1.0, 1.0, 0.12],
            border_width: 1.0,
            transform: tx,
            clip: None,
            effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(card.x + 16.0, card.y + 49.0, card.width - 32.0, 1.0),
            radii: Radii::ZERO,
            shape: ShapeKind::Squircle,
            fill: [1.0, 1.0, 1.0, 0.10],
            border_color: [0.0; 4],
            border_width: 0.0,
            transform: tx,
            clip: None,
            effect: EffectId::ROOT,
        });
        let mut title = TextRun::new(
            "New Drawing",
            Rect::new(card.x, card.y + 8.0, card.width, 34.0),
            16.0,
            [0.95, 0.95, 0.98, 1.0],
            tx,
            None,
            EffectId::ROOT,
        );
        title.align = ctk_scene::TextAlign::Center;
        title.baseline = ctk_scene::TextBaseline::ControlCenter;
        list.push(DrawCmd::TextRun(title));

        let mut value = TextRun::new(
            "2048 px",
            Rect::new(card.x + 360.0, card.y + 80.0, 320.0, 32.0),
            14.0,
            [0.85, 0.85, 0.90, 1.0],
            tx,
            Some(body_clip),
            EffectId::ROOT,
        );
        value.align = ctk_scene::TextAlign::End;
        value.baseline = ctk_scene::TextBaseline::ControlCenter;
        list.push(DrawCmd::TextRun(value));

        let mut label = TextRun::new(
            "Resolution",
            Rect::new(card.x + 28.0, card.y + 132.0, 240.0, 28.0),
            14.0,
            [0.85, 0.85, 0.90, 1.0],
            tx,
            Some(body_clip),
            EffectId::ROOT,
        );
        label.align = ctk_scene::TextAlign::Start;
        label.baseline = ctk_scene::TextBaseline::FromTop(18.0);
        list.push(DrawCmd::TextRun(label));

        list.push(DrawCmd::Icon {
            rect: Rect::new(card.x + card.width - 44.0, card.y + 13.0, 24.0, 24.0),
            rotation: ctk_scene::Rotation::IDENTITY,
            icon: IconId::from_static("window-maximize"),
            tint: [0.9, 0.9, 0.95, 1.0],
            transform: tx,
            clip: None,
            effect: EffectId::ROOT,
        });

        SceneTransaction {
            display_list: Arc::new(list),
            transforms,
            clips,
            effects: EffectTree::new(),
            scrolls: ScrollTree::new(),
            hit_regions: HitTestRegions::default(),
            dirty_rects: Vec::new(),
            full_redraw: true,
        }
    };

    let rel = |bounds: [f32; 4], frame: [f32; 4]| [
        (bounds[0] - frame[0]) / frame[2],
        (bounds[1] - frame[1]) / frame[3],
        bounds[2] / frame[2],
        bounds[3] / frame[3],
    ];

    let quad_bounds = |q: &crate::shaders::QuadInstance| {
        if q.bounds[2] > 0.0 && q.bounds[3] > 0.0 {
            q.bounds
        } else {
            [q.draw_rect[0], q.draw_rect[1], q.draw_rect[2] - q.draw_rect[0], q.draw_rect[3] - q.draw_rect[1]]
        }
    };
    let named_quads = |renderer: &UiRenderer| {
        let find = |alpha: f32, r: f32| {
            renderer
                .prepared_quads()
                .iter()
                .find(|q| (q.fill[0] - r).abs() < 1e-3 && (q.fill[3] - alpha).abs() < 1e-3 && (q.bounds[2] > 0.0 || alpha < 0.5))
                .map(|q| (quad_bounds(q), q.params[0]))
                .expect("expected quad")
        };
        [find(1.0, 0.16), find(1.0, 0.25), find(0.10, 1.0)]
    };

    for scale in [1.0f32, 2.0] {
        let extent = [(viewport[0] * scale) as u32, (viewport[1] * scale) as u32];
        let rest_tx = build_scene(scale, 1.0);
        let probe_run = rest_tx
            .display_list
            .commands
            .iter()
            .find_map(|c| match c {
                DrawCmd::TextRun(r) => Some(r.clone()),
                _ => None,
            })
            .unwrap();
        let probe_glyphs: Vec<ctk_scene::display::PositionedGlyph> = renderer
            .glyph_atlas
            .shape_text_run(&probe_run, 1.0)
            .glyphs
            .iter()
            .map(|sg| ctk_scene::display::PositionedGlyph {
                glyph_id: sg.glyph_id,
                font_index: sg.font_id,
                x: card.x + 28.0 + sg.x_px,
                y: card.y + 220.0 + sg.y_px,
                size_px: sg.size_px,
                is_color: false,
            })
            .collect();
        let with_glyph_run = |mut scene: SceneTransaction| {
            let tx_id = scene.display_list.commands[0].transform();
            Arc::make_mut(&mut scene.display_list).push(DrawCmd::GlyphRun {
                glyphs: probe_glyphs.clone(),
                color: [0.9, 0.9, 0.95, 1.0],
                transform: tx_id,
                clip: None,
                effect: EffectId::ROOT,
            });
            scene
        };
        let rest_tx = with_glyph_run(rest_tx);
        renderer.prepare_scene(&device, &queue, &rest_tx, extent, None);
        let rest_named = named_quads(&renderer);
        let rest_card = rest_named[0].0;
        let rest_quads: Vec<_> = rest_named
            .iter()
            .map(|(b, bw)| (rel(*b, rest_card), *bw))
            .collect();
        let rest_glyphs: Vec<_> = renderer
            .prepared_glyphs()
            .iter()
            .filter(|g| g.color[0] > 0.5)
            .map(|g| rel(g.bounds, rest_card))
            .collect();
        let rest_icons: Vec<_> = renderer
            .prepared_images()
            .iter()
            .map(|i| rel(i.bounds, rest_card))
            .collect();
        assert!(!rest_glyphs.is_empty(), "expected shaped glyphs");
        assert_eq!(rest_icons.len(), 1, "expected icon image instance");

        let mut glyph_rasters_after_first_zoom = None;
        let icon_rasters_at_rest = renderer.icon_raster_count();
        for zoom in [0.80f32, 0.88, 0.96, 1.02] {
            let scaled_tx = with_glyph_run(build_scene(scale, zoom));
            renderer.prepare_scene(&device, &queue, &scaled_tx, extent, None);
            let named = named_quads(&renderer);
            let card_bounds = named[0].0;
            let expected_card = [
                (card.x * zoom + pivot[0] * (1.0 - zoom)) * scale,
                (card.y * zoom + pivot[1] * (1.0 - zoom)) * scale,
                card.width * zoom * scale,
                card.height * zoom * scale,
            ];
            for axis in 0..4 {
                assert!(
                    (card_bounds[axis] - expected_card[axis]).abs() < 1e-3,
                    "scale={scale} zoom={zoom}: card bounds snapped away from exact scaled rect: got={card_bounds:?} want={expected_card:?}"
                );
            }

            let quads: Vec<_> = named
                .iter()
                .map(|(b, bw)| (rel(*b, card_bounds), *bw))
                .collect();
            for (idx, ((got, got_bw), (want, want_bw))) in quads.iter().zip(&rest_quads).enumerate() {
                let err = got.iter().zip(want).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
                assert!(err < 1e-4, "scale={scale} zoom={zoom} quad#{idx}: relative rect drifted: got={got:?} want={want:?}");
                assert!(
                    (got_bw - want_bw * zoom).abs() < 1e-3,
                    "scale={scale} zoom={zoom} quad#{idx}: border width snapped instead of scaling: got={got_bw} want={}",
                    want_bw * zoom
                );
            }

            let glyphs: Vec<_> = renderer
                .prepared_glyphs()
                .iter()
                .filter(|g| g.color[0] > 0.5)
                .map(|g| rel(g.bounds, card_bounds))
                .collect();
            assert_eq!(glyphs.len(), rest_glyphs.len(), "scale={scale} zoom={zoom}: glyph count changed");
            let max_glyph_tol = 1.5 / (card.width.min(card.height) * scale);
            for (idx, (got, want)) in glyphs.iter().zip(&rest_glyphs).enumerate() {
                let err = got.iter().zip(want).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
                assert!(
                    err < max_glyph_tol,
                    "scale={scale} zoom={zoom} glyph#{idx}: shifted or did not scale rigidly with dialog frame: got={got:?} want={want:?} (err={err:.5}, tol={max_glyph_tol:.5})"
                );
            }

            let icons: Vec<_> = renderer
                .prepared_images()
                .iter()
                .map(|i| rel(i.bounds, card_bounds))
                .collect();
            assert_eq!(icons.len(), rest_icons.len());
            let icon_err = icons[0].iter().zip(&rest_icons[0]).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
            assert!(icon_err < 1e-4, "scale={scale} zoom={zoom}: icon shifted relative to frame");
            assert_eq!(
                renderer.icon_raster_count(),
                icon_rasters_at_rest,
                "scale={scale} zoom={zoom}: icon re-rasterized during zoom instead of reusing resting atlas entry"
            );

            match glyph_rasters_after_first_zoom {
                None => glyph_rasters_after_first_zoom = Some(renderer.glyph_atlas.raster_count()),
                Some(count) => assert_eq!(
                    renderer.glyph_atlas.raster_count(),
                    count,
                    "scale={scale} zoom={zoom}: glyph atlas re-rasterized during zoom"
                ),
            }
        }
    }

    let extent = [viewport[0] as u32, viewport[1] as u32];
    let zoom = 0.80f32;
    let scene = build_scene(1.0, zoom);
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("scaled dialog test target"),
        size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    let mut driver = CompositorDriver::new(&device, &queue, renderer);
    driver.render(&device, &queue, &view, extent, 0, Some(&scene));
    let pixels = readback_rgba8(&device, &queue, &target, extent);
    let card_x0 = (card.x * zoom + pivot[0] * (1.0 - zoom)).round() as u32;
    let card_y0 = (card.y * zoom + pivot[1] * (1.0 - zoom)).round() as u32;
    let card_x1 = (card_x0 as f32 + card.width * zoom).round() as u32;
    let header_y1 = card_y0 + (42.0 * zoom).round() as u32;
    let (mut min_x, mut max_x) = (u32::MAX, 0u32);
    for y in card_y0 + 4..header_y1 {
        for x in (card_x0 + 110)..(card_x1 - 60) {
            let px = px_at(&pixels, extent[0], x, y);
            if px[0] > 140 && px[1] > 140 && px[2] > 140 {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
            }
        }
    }
    assert!(min_x < max_x, "expected visible title ink in zoomed dialog header");
    let title_center = (min_x + max_x) as f32 * 0.5;
    let card_center = (card_x0 + card_x1) as f32 * 0.5;
    assert!(
        (title_center - card_center).abs() <= 2.0,
        "zoomed dialog title ink center {title_center} drifted from card center {card_center} (ink {min_x}..{max_x})"
    );
}

#[test]
fn composed_chrome_configure_commits_only_for_matching_generation_and_physical_size() {
    let chrome = crate::ComposedChrome::default();
    let committed = Arc::new(std::sync::Mutex::new(Vec::<(u32, [u32; 2])>::new()));
    chrome.set_configure_committer({
        let committed = Arc::clone(&committed);
        Arc::new(move |serial, logical| committed.lock().unwrap().push((serial, logical)))
    });

    chrome.queue_configure(crate::ChromeConfigure {
        generation: 2,
        serial: 11,
        logical: [1920, 1080],
        physical: [1920, 1080],
    });
    assert!(!chrome.commit_configure(1, [1440, 900]), "earlier generation must not consume newer configure");
    assert!(!chrome.commit_configure(2, [1440, 900]), "mismatched physical size must not consume configure");
    assert!(committed.lock().unwrap().is_empty());

    chrome.queue_configure(crate::ChromeConfigure {
        generation: 3,
        serial: 0,
        logical: [1920, 1080],
        physical: [2880, 1620],
    });
    assert!(!chrome.commit_configure(2, [1920, 1080]), "superseded generation must not commit");
    assert!(chrome.commit_configure(3, [2880, 1620]), "matching generation and size commits preserving non-zero serial");
    assert_eq!(*committed.lock().unwrap(), vec![(11, [1920, 1080])]);
    assert!(!chrome.commit_configure(3, [2880, 1620]), "committed configure fires only once");
}

#[test]
fn contrast_glass_path_leaves_its_body_to_the_canvas_in_light_and_dark() {
    use ctk_scene::display::{PathMask, PathSegment::*};
    use ctk_scene::{ContrastSide::*, ContrastStep, GlassContrast, StepDirection::*, StepMode};
    let (device, queue) = headless_device();
    let extent = [64, 64];
    let (texture, view) = create_target(&device, extent);
    let renderer = UiRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None);
    let mut driver = CompositorDriver::new(&device, &queue, renderer);
    let path = Arc::new(PathMask {
        fill: vec![Move([0., 0.]), Line([64., 0.]), Line([64., 64.]), Line([0., 64.]), Close],
        subtract: Vec::new(),
    });
    let light_rule = GlassContrast {
        floor: 0.583357,
        headroom: 0.04,
        chroma_cut: 0.475,
        step: Some(ContrastStep { magnitude: 0.163502, prefer: AwayFromInk, mode: StepMode::Fixed }),
        ..contrast(0.302748, Lighter, None)
    };
    let dark_rule = GlassContrast {
        floor: 0.550084,
        headroom: 0.315299,
        chroma_cut: 0.65,
        step: Some(ContrastStep { magnitude: 0.054207, prefer: TowardInk, mode: StepMode::Fixed }),
        ..contrast(0.985383, Darker, None)
    };
    for (name, rule, fallback) in [("light", light_rule, [0.93, 0.93, 0.93, 1.0]), ("dark", dark_rule, [0.25, 0.25, 0.25, 1.0])] {
        let mut list = DisplayList::new(Size::new(64., 64.), 1.);
        list.push(DrawCmd::GlassPath {
            rect: Rect::new(0., 0., 64., 64.),
            origin: [0., 0.],
            path: path.clone(),
            backdrop: None,
            tint: fallback,
            contrast: Some(rule),
            mode: GlassMode::CanvasBlur,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        driver.render(&device, &queue, &view, extent, 0, Some(&empty_tx(list, ClipTree::new())));
        assert_eq!(px_at(&readback_rgba8(&device, &queue, &texture, extent), extent[0], 32, 32), [0; 4], "{name}");
    }
}

#[test]
fn composed_chrome_carries_strong_backdrop_across_many_publishes() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (device, _) = headless_device();
    let (tex0, _) = create_target(&device, [32, 32]);
    let (tex1, _) = create_target(&device, [32, 32]);
    let chrome = crate::ComposedChrome::default();
    let ui_wakes = Arc::new(AtomicUsize::new(0));
    let presents = Arc::new(AtomicUsize::new(0));
    chrome.compose(Arc::new({
        let ui_wakes = Arc::clone(&ui_wakes);
        move || { ui_wakes.fetch_add(1, Ordering::AcqRel); }
    }));
    chrome.present_with(Arc::new({
        let presents = Arc::clone(&presents);
        move || { presents.fetch_add(1, Ordering::AcqRel); }
    }));
    chrome.set_textures(&device, [tex0.clone(), tex1.clone()]);
    let backdrop1 = Arc::new(crate::ChromeBackdrop {
        revision: 17, document: [1; 16], surround: [0.2, 0.2, 0.2, 1.0],
        blur_levels: 3, blur_offset: 2.9,
        regions: vec![crate::BackdropMask {
            shape: crate::BackdropMaskShape::Rounded { bounds: [0., 0., 16., 16.], radii: [4.; 4], circle: false },
            strength: 1.0, contrast: None, probe: [0., 0., 16., 16.], clip_rect: [0., 0., -1., -1.], clip_radii: [0.; 4], clip_shape: ctk_scene::ShapeKind::Squircle, mesh_id: 0,
        }],
        elevated: Vec::new(),
        still: None, blurs_artwork: false,
    });
    chrome.publish(&tex0, Vec::new(), 3, 0, [32, 32], 1.0, 0.0, None, &[], &[], Vec::new(), Vec::new(), Some(Arc::clone(&backdrop1)), false, false, None);
    let held = chrome.latest().expect("published chrome frame");
    assert_eq!(held.geometry, 3);
    assert_eq!(held.backdrop.as_ref().map(|b| b.revision), Some(17));
    assert_eq!(presents.load(Ordering::Acquire), 1);

    for rev in 18..55u64 {
        let next = Arc::new(crate::ChromeBackdrop {
            revision: rev, document: [2; 16], surround: [0.8, 0.8, 0.8, 1.0],
            blur_levels: 3, blur_offset: 2.9, regions: Vec::new(), elevated: Vec::new(),
            still: None, blurs_artwork: false,
        });
        chrome.publish(&tex1, Vec::new(), 3, 0, [32, 32], 1.0, 0.0, None, &[], &[], Vec::new(), Vec::new(), Some(next), false, false, None);
    }
    assert_eq!(held.backdrop.as_ref().map(|b| b.revision), Some(17), "held frame must retain its own strong backdrop after 35+ newer publishes");
    assert_eq!(held.backdrop.as_ref().unwrap().regions.len(), 1);
    let latest = chrome.latest().unwrap();
    assert_eq!(latest.backdrop.as_ref().map(|b| b.revision), Some(54));

    let before = ui_wakes.load(Ordering::Acquire);
    chrome.wake_ui();
    assert_eq!(ui_wakes.load(Ordering::Acquire), before + 1);
}

#[test]
fn glass_fallbacks_collects_still_contrast_glass_path_triangles() {
    use ctk_scene::display::{MaskTriangle, PathMask};
    let rule = contrast(0.302748, ctk_scene::ContrastSide::Lighter, None);
    let mut transforms = TransformTree::new();
    let tx = transforms.push(Some(TransformId::ROOT), [10.0, 20.0], [1.0, 1.0]);
    transforms.resolve();
    let mut list = DisplayList::new(Size::new(200.0, 200.0), 2.0);
    list.push(DrawCmd::GlassPath {
        rect: Rect::new(5.0, 6.0, 10.0, 10.0),
        origin: [5.0, 6.0],
        path: Arc::new(PathMask { fill: Vec::new(), subtract: Vec::new() }),
        backdrop: Some(Arc::from([MaskTriangle { points: [0.0, 0.0, 10.0, 0.0, 10.0, 10.0], exterior: 7 }])),
        tint: [0.8, 0.8, 0.8, 1.0],
        contrast: Some(rule),
        mode: GlassMode::CanvasBlur,
        transform: tx,
        clip: None,
        effect: EffectId::ROOT,
    });
    let scene = SceneTransaction { transforms, ..empty_tx(list, ClipTree::new()) };
    assert_eq!(
        crate::classify_glass(&scene, [400, 400]).fallbacks,
        vec![crate::GlassFallback {
            shape: crate::BackdropMaskShape::Triangle {
                points: [30.0, 52.0, 50.0, 52.0, 50.0, 72.0],
                exterior: 7,
            },
            color: [0.8, 0.8, 0.8, 1.0],
        }]
    );
}

#[test]
fn image_cutout_cuts_alpha_mask_out_of_rounded_tint_band() {
    let (device, queue) = headless_device();
    let extent = [120, 40];
    let (texture, view) = create_target(&device, extent);
    let mask = filled_texture(
        &device,
        &queue,
        extent,
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        |x, _| {
            let a = if x < 40 { 0 } else if x < 80 { 128 } else { 255 };
            [a, a, a, a]
        },
    );
    let mask_view = mask.create_view(&Default::default());
    let mut renderer = UiRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None);
    renderer.register_texture(&device, 4242, &mask_view);
    let mut driver = CompositorDriver::new(&device, &queue, renderer);
    let mut scene = SceneTransaction::empty(Size::new(extent[0] as f32, extent[1] as f32), 1.);
    Arc::make_mut(&mut scene.display_list).push(DrawCmd::Image {
        rect: Rect::new(0., 0., extent[0] as f32, extent[1] as f32),
        rotation: ctk_scene::Rotation::IDENTITY,
        uv: [0., 0., 1., 1.],
        texture_id: 4242,
        tint: [0.6, 0.6, 0.6, 1.0],
        radii: Radii::uniform(20.0),
        cutout: true,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    });
    driver.render(&device, &queue, &view, extent, 0, Some(&scene));
    let pixels = readback_rgba8(&device, &queue, &texture, extent);
    let corner = px_at(&pixels, extent[0], 1, 1);
    let intact = px_at(&pixels, extent[0], 24, 20);
    let half = px_at(&pixels, extent[0], 60, 20);
    let erased = px_at(&pixels, extent[0], 96, 20);
    assert_eq!(corner[3], 0, "rounded end clips outside corner: {corner:?}");
    assert_eq!(intact[3], 255, "transparent mask leaves full tint band: {intact:?}");
    assert!(intact[0].abs_diff(153) <= 2, "intact band matches tint color: {intact:?}");
    assert!((118..=138).contains(&half[3]), "half mask yields half alpha: {half:?}");
    assert!(half[0].abs_diff(76) <= 4, "half mask stays premultiplied: {half:?}");
    assert_eq!(erased[3], 0, "opaque mask cuts band cleanly to transparent: {erased:?}");
}

#[test]
fn review_high1_prefilled_elevated_target_clears_halo_and_age_zero_old_menu() {
    use ctk_scene::PopupOutline;

    let (device, queue) = headless_device();
    let extent = [512u32, 384];
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let make_tex = |label: &str| {
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = tex.create_view(&Default::default());
        (tex, view)
    };
    let (_, base0) = make_tex("base0");
    let (_, base1) = make_tex("base1");
    let (elev0_tex, elev0_view) = make_tex("elev0");
    let (_, elev1_view) = make_tex("elev1");
    let magenta: Vec<u8> = [255u8, 0, 255, 255].repeat((extent[0] * extent[1]) as usize);
    queue.write_texture(
        wgpu::TexelCopyTextureInfo { texture: &elev0_tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        &magenta,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(extent[0] * 4), rows_per_image: Some(extent[1]) },
        wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
    );

    let renderer = UiRenderer::new(&device, &queue, format, SurfaceColorSpace::Srgb, None);
    let mut driver = CompositorDriver::new(&device, &queue, renderer);
    let make_menu = |mr: Rect, full: bool| {
        let mut list = DisplayList::new(Size::new(extent[0] as f32, extent[1] as f32), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(0.0, 0.0, extent[0] as f32, 48.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [0.12, 0.12, 0.14, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        let start = list.commands.len();
        list.push(DrawCmd::ShadowSdf {
            rect: mr, radii: Radii::uniform(12.0), shape: ShapeKind::Squircle,
            color: [0.0, 0.0, 0.0, 0.25], offset: [0.0, 4.0], blur_radius: 16.0, spread: 0.0,
            cutout: None, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::Popover {
            outline: PopupOutline { rect: mr, radius: 12.0, shape: ShapeKind::Squircle, pointer: None },
            background_clip: ctk_scene::BackgroundClip::BorderBox,
            fill: [0.18, 0.18, 0.2, 0.85], border_color: [1.0, 1.0, 1.0, 0.12], border_width: 1.0,
            glass: Some(GlassMode::ElevatedBlur), contrast: None, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.layers.push(ctk_scene::RetainedLayer {
            id: 1, revision: 1, start, end: list.commands.len(),
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT, reserved_elevated: true,
        });
        let mut tx = empty_tx(list, ClipTree::new());
        tx.full_redraw = full;
        tx
    };

    let top = make_menu(Rect::new(24.0, 0.0, 200.0, 220.0), true);
    let _ = driver.render_layers(&device, &queue, 0, &base0, std::slice::from_ref(&elev0_view), 1, extent, 0, Some(&top));
    let px0 = readback_rgba8(&device, &queue, &elev0_tex, extent);
    let at = |buf: &[u8], x: u32, y: u32| -> [u8; 4] {
        let i = ((y * extent[0] + x) * 4) as usize;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    };
    assert_eq!(at(&px0, 480, 350), [0, 0, 0, 0], "fresh prefilled elevated target must clear halo to transparent");
    assert!(at(&px0, 40, 16)[3] > 0, "top menu initially draws at (40,16)");

    let _ = driver.render_layers(&device, &queue, 1, &base1, std::slice::from_ref(&elev1_view), 1, extent, 0, Some(&top));
    let lowered = make_menu(Rect::new(24.0, 56.0, 200.0, 220.0), true);
    let _ = driver.render_layers(&device, &queue, 0, &base0, std::slice::from_ref(&elev0_view), 0, extent, 0, Some(&lowered));
    let px1 = readback_rgba8(&device, &queue, &elev0_tex, extent);
    assert_eq!(at(&px1, 40, 16), [0, 0, 0, 0], "age-0 reuse on slot 0 must clear old menu ink over header (40,16)");
}

#[test]
fn recheck4_g_two_mip_view_handles_disjoint_damage_rects() {
    let (device, queue) = headless_device();
    let extent = [256u32, 256];
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("two mip target"),
        size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
        mip_level_count: 2, sample_count: 1, dimension: wgpu::TextureDimension::D2, format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor {
        base_mip_level: 0, mip_level_count: Some(1), ..Default::default()
    });
    let mut driver = CompositorDriver::new(
        &device, &queue, UiRenderer::new(&device, &queue, format, SurfaceColorSpace::Srgb, None),
    );
    let make = |c: [f32; 4], dirty: Vec<Rect>, full: bool| {
        let mut list = DisplayList::new(Size::new(256.0, 256.0), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(0.0, 0.0, 16.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: c, border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(240.0, 240.0, 16.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: c, border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        let mut tx = empty_tx(list, ClipTree::new());
        tx.dirty_rects = dirty;
        tx.full_redraw = full;
        tx
    };
    let _ = driver.render(&device, &queue, &view, extent, 0, Some(&make([0.9, 0.1, 0.1, 1.0], Vec::new(), true)));
    let _ = driver.render(
        &device, &queue, &view, extent, 1,
        Some(&make([0.1, 0.2, 0.9, 1.0], vec![Rect::new(0.0, 0.0, 16.0, 16.0), Rect::new(240.0, 240.0, 16.0, 16.0)], false)),
    );
    let px = readback_rgba8(&device, &queue, &tex, extent);
    assert!(px_at(&px, extent[0], 8, 8)[2] > 200);
    assert!(px_at(&px, extent[0], 248, 248)[2] > 200);
}

#[test]
fn menu_over_floating_panel_close_never_triggers_spurious_base_full_redraw() {
    let (device, queue) = headless_device();
    let extent = [640u32, 480u32];
    let format = crate::composed::CHROME_FORMAT;
    let make_tex = |label| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format,
            usage: crate::composed::CHROME_USAGE,
            view_formats: &[],
        })
    };
    let chrome = crate::ComposedChrome::default();
    chrome.set_textures(&device, [make_tex("sub base 0"), make_tex("sub base 1")]);
    let mut driver = CompositorDriver::new(
        &device, &queue, UiRenderer::new(&device, &queue, format, SurfaceColorSpace::Srgb, None),
    );
    let make = |with_float: bool, menu: Option<Rect>, full: bool| {
        let mut transforms = TransformTree::new();
        let float_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(extent[0] as f32, extent[1] as f32), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(0.0, 0.0, extent[0] as f32, 48.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [0.16, 0.16, 0.18, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        if with_float {
            list.push(DrawCmd::GlassPanel {
                rect: Rect::new(220.0, 24.0, 160.0, 160.0), radii: Radii::uniform(12.0), shape: ShapeKind::Squircle,
                tint: [0.3, 0.4, 0.7, 0.55], border_color: [0.0; 4], border_width: 0.0,
                mode: GlassMode::ElevatedBlur, contrast: None, transform: float_tx, clip: None, effect: EffectId::ROOT,
            });
        }
        if let Some(mr) = menu {
            let start = list.commands.len();
            list.push(DrawCmd::Popover {
                outline: ctk_scene::PopupOutline { rect: mr, radius: 12.0, shape: ShapeKind::Squircle, pointer: None },
                background_clip: ctk_scene::BackgroundClip::BorderBox,
                fill: [0.18, 0.18, 0.2, 0.85], border_color: [1.0, 1.0, 1.0, 0.12], border_width: 1.0,
                glass: Some(GlassMode::ElevatedBlur), contrast: None, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
            });
            list.layers.push(ctk_scene::RetainedLayer {
                id: 1, revision: 1, start, end: list.commands.len(),
                transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT, reserved_elevated: true,
            });
        }
        let mut tx = SceneTransaction { transforms, ..empty_tx(list, ClipTree::new()) };
        tx.full_redraw = full;
        tx
    };
    let mut run = |tx: &SceneTransaction| {
        let cls = crate::classify_glass(tx, extent);
        let (slot, base, elev, age, fresh) = chrome.acquire_layers(&device, cls.elevated.len()).unwrap();
        let bv = base.create_view(&Default::default());
        let ev: Vec<_> = elev.iter().map(|t| t.create_view(&Default::default())).collect();
        let out = driver.render_layers(&device, &queue, slot, &bv, &ev, fresh, extent, age, Some(tx));
        drop(ev);
        drop(bv);
        let elev_layers = elev.into_iter().map(|texture| crate::ElevatedChromeLayer { texture, coverage: Vec::new() }).collect();
        chrome.publish(&base, elev_layers, 1, 0, extent, 1.0, 0.0, None, &out.base_damage, &out.elevated_damage, Vec::new(), Vec::new(), None, false, false, None);
        out
    };
    let menu_a = Rect::new(24.0, 56.0, 180.0, 220.0);
    let _ = run(&make(true, None, true));
    let _ = run(&make(true, None, false));
    let _ = run(&make(true, None, false));
    let full = ctk_scene::PixelRect::full(extent);
    let o3 = run(&make(true, Some(menu_a), false));
    assert!(!o3.profile.full_redraw && !o3.base_damage.contains(&full), "1->2 must stay partial on base");
    let o4 = run(&make(true, Some(menu_a), false));
    assert!(!o4.profile.full_redraw && o4.base_damage.is_empty(), "2->2 unchanged base must not full-redraw base");
    let o5 = run(&make(true, None, false));
    assert!(!o5.profile.full_redraw && !o5.base_damage.contains(&full), "2->1 must stay partial on base");
    assert_eq!(o5.elevated_damage.len(), 2);
    assert!(!o5.elevated_damage[1].is_empty(), "2->1 must report closed menu damage");
    let o6 = run(&make(true, None, false));
    assert!(!o6.profile.full_redraw && o6.base_damage.is_empty(), "frame after 2->1 must not full-redraw base");
}

#[test]
fn popover_contrast_glass_matches_glass_panel_masks_and_fallback() {
    use ctk_scene::{BackgroundClip, ContrastSide, PopupOutline};

    let rect = Rect::new(40.0, 40.0, 140.0, 100.0);
    let rule = contrast(1.0, ContrastSide::Darker, None);
    let tint = [0.22, 0.24, 0.28, 0.78];

    let mut panel_list = DisplayList::new(Size::new(320.0, 240.0), 1.0);
    panel_list.push(DrawCmd::GlassPanel {
        rect,
        radii: Radii::uniform(15.0),
        shape: ShapeKind::Squircle,
        tint,
        border_color: [0.0; 4],
        border_width: 0.0,
        mode: GlassMode::CanvasBlur,
        contrast: Some(rule),
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    });
    let mut pop_list = DisplayList::new(Size::new(320.0, 240.0), 1.0);
    pop_list.push(DrawCmd::Popover {
        outline: PopupOutline { rect, radius: 15.0, shape: ShapeKind::Squircle, pointer: None },
        background_clip: BackgroundClip::PaddingBox,
        fill: tint,
        border_color: [0.0; 4],
        border_width: 0.0,
        glass: Some(GlassMode::CanvasBlur),
        contrast: Some(rule),
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    });

    let mut tf1 = TransformTree::new();
    tf1.resolve();
    let mut tf2 = TransformTree::new();
    tf2.resolve();
    let panel_cls = crate::classify_glass(&SceneTransaction { transforms: tf1, ..empty_tx(panel_list, ClipTree::new()) }, [320, 240]);
    let pop_cls = crate::classify_glass(&SceneTransaction { transforms: tf2, ..empty_tx(pop_list, ClipTree::new()) }, [320, 240]);
    assert_eq!(pop_cls.masks, panel_cls.masks);
    assert_eq!(pop_cls.fallbacks, panel_cls.fallbacks);
}

#[test]
fn classify_glass_resolves_glass_rail_transforms_opacity_and_skips_chrome_coverage() {
    let sc = 40.0 / 36.0;
    let scale = 2.0;
    let mut transforms = TransformTree::new();
    let root = transforms.push(Some(TransformId::ROOT), [28.0, 0.0], [1.0, 1.0]);
    let thumb = transforms.push(Some(root), [0.0, -60.0], [1.0, 1.0]);
    transforms.resolve();
    let mut effects = EffectTree::new();
    let half = effects.push(Some(EffectId::ROOT), 0.5);
    effects.resolve();

    let ty0 = 200.0 + 6.0 * sc;
    let ty1 = 392.0 - 6.0 * sc;
    let mut list = DisplayList::new(Size::new(390.0, 844.0), scale);
    list.push(DrawCmd::GlassRail {
        rect: Rect::new(-20.0, 200.0, 40.0, 192.0),
        center_x: 0.0,
        travel_y: [ty0, ty1],
        thumb_half_extents: [14.0, 6.0],
        scale: sc,
        tapered: true,
        thumb_transform: thumb,
        transform: root,
        clip: None,
        effect: half,
    });
    let scene = SceneTransaction { transforms, effects, ..empty_tx(list, ClipTree::new()) };
    let extent = [780, 1688];
    assert!(crate::chrome_coverage(&scene, extent).is_empty());

    let cls = crate::classify_glass(&scene, extent);
    assert!(cls.punches.is_empty());
    assert!(cls.fallbacks.is_empty());
    assert!(cls.elevated.is_empty());
    assert_eq!(cls.masks.len(), 1);
    let mask = cls.masks[0];
    assert_eq!(mask.strength, 0.5);
    assert!(mask.contrast.is_none());
    let crate::BackdropMaskShape::Rail {
        bounds,
        center_x_dp,
        travel_y_dp,
        thumb_y_dp,
        rail_scale,
        px_per_dp,
        tapered,
    } = mask.shape else {
        panic!("expected Rail mask");
    };
    assert!((center_x_dp - 28.0).abs() < 1e-4);
    assert!((travel_y_dp[0] - ty0).abs() < 1e-4);
    assert!((travel_y_dp[1] - ty1).abs() < 1e-4);
    assert!((thumb_y_dp - (ty1 - 60.0)).abs() < 1e-4);
    assert!((rail_scale - sc).abs() < 1e-4);
    assert_eq!(px_per_dp, scale);
    assert!(tapered);
    assert_eq!(bounds[0], 0.0);
    assert!(bounds[2] > (28.0 + 14.0 * sc + 20.4) * scale);
}

#[test]
fn classify_glass_clamps_docked_left_and_right_rails_to_viewport() {
    let sc = 40.0 / 36.0;
    let scale = 2.0;
    let mut list = DisplayList::new(Size::new(390.0, 844.0), scale);
    list.push(DrawCmd::GlassRail {
        rect: Rect::new(-20.0, 200.0, 40.0, 192.0),
        center_x: 0.0,
        travel_y: [206.0, 386.0],
        thumb_half_extents: [14.0, 6.0],
        scale: sc,
        tapered: true,
        thumb_transform: TransformId::ROOT,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    });
    list.push(DrawCmd::GlassRail {
        rect: Rect::new(370.0, 404.0, 40.0, 192.0),
        center_x: 390.0,
        travel_y: [410.0, 590.0],
        thumb_half_extents: [14.0, 6.0],
        scale: sc,
        tapered: false,
        thumb_transform: TransformId::ROOT,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    });
    let scene = empty_tx(list, ClipTree::new());
    let cls = crate::classify_glass(&scene, [780, 1688]);
    assert_eq!(cls.masks.len(), 2);
    let crate::BackdropMaskShape::Rail { bounds: lb, center_x_dp: lcx, .. } = cls.masks[0].shape else { panic!() };
    let crate::BackdropMaskShape::Rail { bounds: rb, center_x_dp: rcx, .. } = cls.masks[1].shape else { panic!() };
    assert_eq!(lcx, 0.0);
    assert_eq!(lb[0], 0.0);
    assert_eq!(rcx, 390.0);
    assert!((rb[0] + rb[2] - 780.0).abs() < 1e-3);
    assert!(rb[0] > 700.0);
}

#[test]
fn classify_glass_rail_emits_no_fallbacks_or_punches_over_opaque_cover() {
    let sc = 40.0 / 36.0;
    let scale = 2.0;
    for vp in [[390.0, 844.0], [800.0, 360.0]] {
        let extent = [vp[0] as u32 * 2, vp[1] as u32 * 2];
        let mut list = DisplayList::new(Size::new(vp[0], vp[1]), scale);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::from_size(vp),
            radii: Radii::ZERO,
            shape: ShapeKind::Squircle,
            fill: [0.1, 0.1, 0.1, 1.0],
            border_color: [0.0; 4],
            border_width: 0.0,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        let cx = vp[0] - 28.0;
        let top0 = 40.0;
        let top1 = 200.0;
        for (top, tapered) in [(top0, true), (top1, false)] {
            list.push(DrawCmd::GlassRail {
                rect: Rect::new(cx - 20.0, top, 40.0, 140.0),
                center_x: cx,
                travel_y: [top + 6.0 * sc, top + 140.0 - 6.0 * sc],
                thumb_half_extents: [14.0, 6.0],
                scale: sc,
                tapered,
                thumb_transform: TransformId::ROOT,
                transform: TransformId::ROOT,
                clip: None,
                effect: EffectId::ROOT,
            });
        }
        let scene = empty_tx(list, ClipTree::new());
        let cls = crate::classify_glass(&scene, extent);
        let rail_masks = cls
            .masks
            .iter()
            .filter(|m| matches!(m.shape, crate::BackdropMaskShape::Rail { .. }))
            .count();
        assert_eq!(rail_masks, 2);
        assert!(!cls.fallbacks.iter().any(|f| matches!(f.shape, crate::BackdropMaskShape::Rail { .. })));
        assert!(cls.punches.is_empty());
    }
}

#[test]
fn classify_glass_rail_bounds_follow_thumb_half_extents() {
    let classify = |half_extents: [f32; 2]| -> [f32; 4] {
        let mut list = DisplayList::new(Size::new(390.0, 844.0), 2.0);
        list.push(DrawCmd::GlassRail {
            rect: Rect::new(100.0, 200.0, 40.0, 192.0),
            center_x: 120.0,
            travel_y: [210.0, 382.0],
            thumb_half_extents: half_extents,
            scale: 1.0,
            tapered: true,
            thumb_transform: TransformId::ROOT,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        let cls = crate::classify_glass(&empty_tx(list, ClipTree::new()), [780, 1688]);
        let crate::BackdropMaskShape::Rail { bounds, .. } = cls.masks[0].shape else { panic!() };
        bounds
    };
    let narrow = classify([14.0, 6.0]);
    let wide = classify([20.0, 9.0]);
    assert!(((wide[2] - narrow[2]) - 24.0).abs() < 1e-3);
    assert!(((wide[3] - narrow[3]) - 12.0).abs() < 1e-3);
}

#[test]
fn classify_glass_emits_superellipse_mask_for_superellipse_glass_panel() {
    let mut list = DisplayList::new(Size::new(300.0, 300.0), 2.0);
    list.push(DrawCmd::GlassPanel {
        rect: Rect::new(10.0, 20.0, 28.0, 12.0),
        radii: Radii::ZERO,
        shape: ShapeKind::Superellipse,
        tint: [1.0, 1.0, 1.0, 0.5],
        border_color: [0.0; 4],
        border_width: 0.0,
        mode: GlassMode::CanvasBlur,
        contrast: None,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    });
    let cls = crate::classify_glass(&empty_tx(list, ClipTree::new()), [600, 600]);
    assert_eq!(
        cls.masks[0].shape,
        crate::BackdropMaskShape::Superellipse { bounds: [20.0, 40.0, 56.0, 24.0] },
    );
}

#[test]
fn resolve_cached_clip_encodes_explicit_clip_shape() {
    let mut clips = ClipTree::new();
    let super_clip = clips.push(ClipNode {
        parent: None,
        rect: Rect::new(20.0, 30.0, 200.0, 200.0),
        radii: Radii::ZERO,
        shape: ShapeKind::Superellipse,
        transform: TransformId::ROOT,
    });
    let squircle_clip = clips.push(ClipNode {
        parent: None,
        rect: Rect::new(20.0, 30.0, 200.0, 200.0),
        radii: Radii::uniform(12.0),
        shape: ShapeKind::Squircle,
        transform: TransformId::ROOT,
    });
    let circle_clip = clips.push(ClipNode {
        parent: None,
        rect: Rect::new(20.0, 30.0, 200.0, 200.0),
        radii: Radii::uniform(12.0),
        shape: ShapeKind::Circle,
        transform: TransformId::ROOT,
    });

    let mut list = DisplayList::new(Size::new(300.0, 300.0), 2.0);
    for clip_id in [super_clip, squircle_clip, circle_clip] {
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(20.0, 30.0, 200.0, 200.0),
            radii: Radii::ZERO,
            shape: ShapeKind::Superellipse,
            tint: [1.0, 1.0, 1.0, 0.5],
            border_color: [0.0; 4],
            border_width: 0.0,
            mode: GlassMode::CanvasBlur,
            contrast: None,
            transform: TransformId::ROOT,
            clip: Some(clip_id),
            effect: EffectId::ROOT,
        });
    }
    let tx = empty_tx(list, clips);
    let mut cached = Vec::new();
    crate::compositor::resolve_scene_clips(&tx, 2.0, Some(CornerCurve::SQUIRCLE), &mut cached);

    let inside_item = Rect::new(100.0, 120.0, 120.0, 120.0);
    let resolved_super = crate::compositor::resolve_cached_clip(&cached, Some(super_clip), inside_item);
    assert!(matches!(
        resolved_super,
        crate::compositor::ResolvedClip::Rounded(_, [0.0, 0.0, 0.0, 0.0], ShapeKind::Superellipse, None)
    ));
    let sc_super = resolved_super.to_shader_clip().expect("superellipse shader clip");
    assert_eq!(sc_super.rect, [40.0, 60.0, 400.0, 400.0]);
    assert_eq!(sc_super.radii, [0.0; 4]);
    assert_eq!(sc_super.shape, ShapeKind::Superellipse);
    assert_eq!(sc_super.shape_code(), 2);
    assert_eq!(sc_super.shape_vec(), [2, 0, 0, 0]);

    let corner_item = Rect::new(40.0, 60.0, 120.0, 120.0);
    let resolved_sq = crate::compositor::resolve_cached_clip(&cached, Some(squircle_clip), corner_item);
    let resolved_ci = crate::compositor::resolve_cached_clip(&cached, Some(circle_clip), corner_item);
    let sc_sq = resolved_sq.to_shader_clip().expect("squircle shader clip");
    let sc_ci = resolved_ci.to_shader_clip().expect("circle shader clip");
    assert_eq!((sc_ci.rect, sc_ci.radii, sc_ci.shape, sc_ci.shape_vec()), (sc_sq.rect, sc_sq.radii, ShapeKind::Circle, [1, 0, 0, 0]));
    assert_eq!(sc_sq.shape, ShapeKind::Squircle);
    assert_eq!(sc_sq.shape_code(), 0);
    assert_eq!(sc_sq.shape_vec(), [0, 0, 0, 0]);
    assert_eq!(sc_sq.radii, [24.0; 4]);
    assert!(sc_sq.radii.iter().all(|r| *r >= 0.0));
    let safe_area = |id: ctk_scene::ClipId| { let [x0, y0, x1, y1] = cached[id.index()].unwrap().safe_inner.unwrap(); (x1 - x0) * (y1 - y0) };
    assert!(safe_area(circle_clip) < safe_area(squircle_clip));

    let cls = crate::classify_glass(&tx, [600, 600]);
    assert_eq!(cls.masks[0].clip_rect, [40.0, 60.0, 400.0, 400.0]);
    assert_eq!(cls.masks[0].clip_radii, [0.0; 4]);
    assert_eq!(cls.masks[0].clip_shape, ShapeKind::Superellipse);
    assert_eq!(cls.masks[1].clip_radii, [24.0; 4]);
    assert_eq!(cls.masks[1].clip_shape, ShapeKind::Squircle);
    assert_eq!(cls.masks[2].clip_radii, [24.0; 4]);
    assert_eq!(cls.masks[2].clip_shape, ShapeKind::Circle);
}

#[test]
fn polynomial_corner_curve_renders_n4_and_n275_and_keeps_circles_unchanged() {
    let (device, queue) = headless_device();
    let render = |extent: [u32; 2], curve: CornerCurve, list: DisplayList| -> Vec<u8> {
        let (tex, view) = create_target(&device, extent);
        let renderer = UiRenderer::with_pipeline_host(
            &device,
            &queue,
            wgpu::TextureFormat::Rgba8Unorm,
            SurfaceColorSpace::Srgb,
            None,
            crate::PipelineHost::default().with_corner_curve(curve),
        );
        let mut driver = CompositorDriver::new(&device, &queue, renderer);
        let tx = SceneTransaction {
            display_list: Arc::new(list),
            transforms: TransformTree::new(),
            clips: ClipTree::new(),
            effects: EffectTree::new(),
            scrolls: ScrollTree::new(),
            hit_regions: HitTestRegions::default().with_corner_curve(curve),
            dirty_rects: Vec::new(),
            full_redraw: true,
        };
        driver.render(&device, &queue, &view, extent, 0, Some(&tx));
        readback_rgba8(&device, &queue, &tex, extent)
    };

    let c4 = CornerCurve::SQUIRCLE;
    let c275 = CornerCurve::new(2.75);
    let mut sq_renders = Vec::new();
    let mut sup_renders = Vec::new();
    let mut cir_renders = Vec::new();
    for curve in [c4, c275] {
        let mut list = DisplayList::new(Size::new(128.0, 128.0), 2.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(16.0, 16.0, 96.0, 96.0),
            radii: Radii::uniform(18.0),
            shape: ShapeKind::Squircle,
            fill: [0.9, 0.9, 0.92, 1.0],
            border_color: [0.0; 4],
            border_width: 0.0,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        let sq = render([256, 256], curve, list);
        let mut max_err = 0i32;
        for y in 0..256u32 {
            for x in 0..256u32 {
                let d = test_rect_sdf(curve, [x as f32 + 0.5, y as f32 + 0.5], [32.0, 32.0, 192.0, 192.0], [36.0; 4]);
                let expected = ((0.5 - d).clamp(0.0, 1.0) * 255.0).round() as i32;
                let actual = i32::from(sq[((y * 256 + x) * 4 + 3) as usize]);
                max_err = max_err.max((actual - expected).abs());
            }
        }
        assert!(max_err <= 1, "n={}: squircle alpha max err {max_err}/255", curve.exponent());
        sq_renders.push(sq);

        let mut list = DisplayList::new(Size::new(64.0, 32.0), 2.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(18.0, 10.0, 28.0, 12.0),
            radii: Radii::ZERO,
            shape: ShapeKind::Superellipse,
            fill: [0.9, 0.9, 0.92, 1.0],
            border_color: [0.0; 4],
            border_width: 0.0,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        let sup = render([128, 64], curve, list);
        let mut sup_err = 0i32;
        for y in 0..64u32 {
            for x in 0..128u32 {
                let d = curve.superellipse_sdf([x as f32 + 0.5 - 64.0, y as f32 + 0.5 - 32.0], [28.0, 12.0]);
                let expected = ((0.5 - d).clamp(0.0, 1.0) * 255.0).round() as i32;
                let actual = i32::from(sup[((y * 128 + x) * 4 + 3) as usize]);
                sup_err = sup_err.max((actual - expected).abs());
            }
        }
        assert!(sup_err <= 1, "n={}: superellipse alpha max err {sup_err}/255", curve.exponent());
        sup_renders.push(sup);

        let mut list = DisplayList::new(Size::new(128.0, 128.0), 2.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(16.0, 16.0, 96.0, 96.0),
            radii: Radii::uniform(24.0),
            shape: ShapeKind::Circle,
            fill: [0.7, 0.8, 0.9, 1.0],
            border_color: [0.0; 4],
            border_width: 0.0,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        cir_renders.push(render([256, 256], curve, list));
    }

    assert_ne!(sq_renders[0], sq_renders[1], "n=2.75 must visibly round squircle corners relative to n=4");
    assert_ne!(sup_renders[0], sup_renders[1], "n=2.75 must visibly round superellipse relative to n=4");
    assert_eq!(cir_renders[0], cir_renders[1], "circle shape must stay identical across corner curves");
}

#[test]
fn rounded_clip_at_2_75_leaves_corner_clear_and_keeps_safe_interior_conservative() {
    let (device, queue) = headless_device();
    let curve = CornerCurve::new(2.75);
    let extent = [200, 200];
    let render_clipped = |quad_rect: Rect| -> [u8; 4] {
        let (tex, view) = create_target(&device, extent);
        let renderer = UiRenderer::with_pipeline_host(
            &device,
            &queue,
            wgpu::TextureFormat::Rgba8Unorm,
            SurfaceColorSpace::Srgb,
            None,
            crate::PipelineHost::default().with_corner_curve(curve),
        );
        let mut driver = CompositorDriver::new(&device, &queue, renderer);
        let mut clips = ClipTree::new();
        let clip_id = clips.push(ClipNode {
            parent: None,
            rect: Rect::new(0.0, 0.0, 200.0, 200.0),
            radii: Radii::uniform(60.0),
            shape: ShapeKind::Squircle,
            transform: TransformId::ROOT,
        });
        let mut list = DisplayList::new(Size::new(200.0, 200.0), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: quad_rect,
            radii: Radii::ZERO,
            shape: ShapeKind::Squircle,
            fill: [1.0, 0.0, 0.0, 1.0],
            border_color: [0.0; 4],
            border_width: 0.0,
            transform: TransformId::ROOT,
            clip: Some(clip_id),
            effect: EffectId::ROOT,
        });
        let tx = SceneTransaction {
            display_list: Arc::new(list),
            transforms: TransformTree::new(),
            clips,
            effects: EffectTree::new(),
            scrolls: ScrollTree::new(),
            hit_regions: HitTestRegions::default().with_corner_curve(curve),
            dirty_rects: Vec::new(),
            full_redraw: true,
        };
        driver.render(&device, &queue, &view, extent, 0, Some(&tx));
        let px = readback_rgba8(&device, &queue, &tex, extent);
        let idx = ((12 * extent[0] + 12) * 4) as usize;
        [px[idx], px[idx + 1], px[idx + 2], px[idx + 3]]
    };

    assert_eq!(render_clipped(Rect::new(0.0, 0.0, 200.0, 200.0)), [0, 0, 0, 0], "200x200 quad under radius-60 n=2.75 clip must leave (12.5, 12.5) clear");
    assert_eq!(render_clipped(Rect::new(11.0, 11.0, 178.0, 178.0)), [0, 0, 0, 0], "178x178 quad inside n=4 safe interior must still be clipped at n=2.75");
}

#[test]
fn a_circle_clip_cuts_the_same_circle_the_circle_shape_draws() {
    let (device, queue) = headless_device();
    let (extent, circle) = ([128, 128], Rect::new(16.0, 16.0, 96.0, 96.0));
    let render = |shape: ShapeKind, clip: Option<ShapeKind>| {
        let (tex, view) = create_target(&device, extent);
        let renderer = UiRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None);
        let mut clips = ClipTree::new();
        let clip = clip.map(|shape| clips.push(ClipNode { parent: None, rect: circle, radii: Radii::uniform(48.0), shape, transform: TransformId::ROOT }));
        let mut list = DisplayList::new(Size::new(128.0, 128.0), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: circle, radii: if clip.is_some() { Radii::ZERO } else { Radii::uniform(48.0) }, shape, fill: [1.0; 4],
            border_color: [0.0; 4], border_width: 0.0, transform: TransformId::ROOT, clip, effect: EffectId::ROOT,
        });
        CompositorDriver::new(&device, &queue, renderer).render(&device, &queue, &view, extent, 0, Some(&empty_tx(list, clips)));
        readback_rgba8(&device, &queue, &tex, extent)
    };
    let differs = |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
    let drawn = render(ShapeKind::Circle, None);
    assert!(differs(&drawn, &render(ShapeKind::Squircle, Some(ShapeKind::Circle))) <= 2);
    assert!(differs(&drawn, &render(ShapeKind::Squircle, Some(ShapeKind::Squircle))) > 200, "a squircle clip reaches further into the corners");
}

#[test]
fn per_lease_chrome_acceptance_installs_only_accepted_lease() {
    use std::sync::Mutex;
    let (device, _) = headless_device();
    let (tex0, _) = create_target(&device, [64, 64]);
    let (tex1, _) = create_target(&device, [64, 64]);
    let chrome = crate::ComposedChrome::default();
    chrome.present_with(Arc::new(|| {}));
    chrome.set_textures(&device, [tex0.clone(), tex1.clone()]);
    let installed = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    let cb = |tag: &'static str| -> crate::ChromeAcceptance {
        let log = Arc::clone(&installed);
        Box::new(move || log.lock().unwrap().push(tag))
    };

    let partial = [ctk_scene::PixelRect { x: 4, y: 4, width: 8, height: 8 }];
    let _ = chrome.publish(&tex0, Vec::new(), 1, 0, [64, 64], 1.0, 0.0, None, &partial, &[], Vec::new(), Vec::new(), None, false, false, Some(cb("A")));
    let lease_a = chrome.latest().expect("lease A");
    let _ = chrome.publish(&tex1, Vec::new(), 2, 2, [64, 64], 1.0, 0.0, None, &partial, &[], Vec::new(), Vec::new(), None, false, false, Some(cb("B")));
    let lease_b = chrome.latest().expect("lease B");
    assert_eq!((lease_a.turned_at, lease_b.turned_at), (0, 2));

    let rev_a = lease_a.revision;
    assert!(chrome.mark_committed(rev_a));
    lease_a.commit();
    assert_eq!(*installed.lock().unwrap(), vec!["A"], "accepting leased A after B published must install A, not B");
    assert!(!chrome.mark_committed(rev_a), "repeated commit of same revision is ignored");
    drop(lease_a);
    drop(lease_b);
    assert_eq!(*installed.lock().unwrap(), vec!["A"], "dropping uncommitted B must not install B");

    let _ = chrome.publish(&tex0, Vec::new(), 3, 2, [64, 64], 1.0, 0.0, None, &partial, &[], Vec::new(), Vec::new(), None, false, false, Some(cb("C")));
    let lease_c = chrome.latest().expect("lease C");
    let partial2 = [ctk_scene::PixelRect { x: 20, y: 20, width: 8, height: 8 }];
    let _ = chrome.publish(&tex1, Vec::new(), 4, 2, [64, 64], 1.0, 0.0, None, &partial2, &[], Vec::new(), Vec::new(), None, false, false, Some(cb("D")));
    let lease_d = chrome.latest().expect("lease D");
    let combined = chrome.damage_since(rev_a, lease_d.revision, [64, 64], 0).base;
    assert!(
        combined.iter().all(|r| *r != ctk_scene::PixelRect::full([64, 64])),
        "unaccepted inset-only partial publishes must stay partial in damage_since: {combined:?}"
    );
    assert!(combined.contains(&partial[0]) && combined.contains(&partial2[0]));
    drop(lease_c);
    drop(lease_d);
    assert_eq!(*installed.lock().unwrap(), vec!["A"], "rejecting both leases installs neither");
}

#[test]
fn flat_rebuilt_dialog_redraws_only_moved_card_and_matches_full_redraw() {
    let (device, queue) = headless_device();
    let extent = [640u32, 480];
    let dialog = Rect::new(40.0, 30.0, 560.0, 420.0);
    let build = |card: Rect, dirty: Vec<Rect>, full: bool| {
        let mut transforms = TransformTree::new();
        let card_tx = transforms.push(Some(TransformId::ROOT), [card.x, card.y], [1.0, 1.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(extent[0] as f32, extent[1] as f32), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: dialog, radii: Radii::uniform(12.0), shape: ShapeKind::Squircle,
            fill: [0.94, 0.94, 0.96, 1.0], border_color: [0.0, 0.0, 0.0, 0.1], border_width: 1.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        for i in 0..4 {
            list.push(DrawCmd::QuadSdf {
                rect: Rect::new(64.0 + i as f32 * 120.0, 340.0, 96.0, 64.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
                fill: [0.82, 0.84, 0.88, 1.0], border_color: [0.0; 4], border_width: 0.0,
                transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
            });
        }
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(0.0, 0.0, card.width, card.height), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
            fill: [0.18, 0.45, 0.92, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: card_tx, clip: None, effect: EffectId::ROOT,
        });
        let mut tx = SceneTransaction { transforms, ..empty_tx(list, ClipTree::new()) };
        tx.dirty_rects = dirty;
        tx.full_redraw = full;
        tx
    };

    let (inc_tex, inc_view) = create_target(&device, extent);
    let mut driver = CompositorDriver::new(
        &device, &queue, UiRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None),
    );
    let card_a = Rect::new(80.0, 80.0, 64.0, 64.0);
    let card_b = Rect::new(240.0, 80.0, 64.0, 64.0);
    let card_c = Rect::new(240.0, 208.0, 64.0, 64.0);

    let p0 = driver.render(&device, &queue, &inc_view, extent, 0, Some(&build(card_a, Vec::new(), true)));
    assert!(p0.full_redraw);

    let p1 = driver.render(&device, &queue, &inc_view, extent, 1, Some(&build(card_b, vec![dialog], false)));
    assert!(!p1.full_redraw, "moving a small card inside a >70% rebuilt dialog must not full-redraw");
    let screen_px = u64::from(extent[0]) * u64::from(extent[1]);
    assert!(p1.damage_px < screen_px / 5, "expected only old+new card damage, got {} of {}", p1.damage_px, screen_px);
    assert!(p1.present_damage.iter().all(|r| r.intersect(ctk_scene::PixelRect::new(400, 340, 120, 80)).is_empty()));

    let (full_tex, full_view) = create_target(&device, extent);
    let mut full_driver = CompositorDriver::new(
        &device, &queue, UiRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None),
    );
    full_driver.render(&device, &queue, &full_view, extent, 0, Some(&build(card_b, Vec::new(), true)));
    assert_eq!(readback_rgba8(&device, &queue, &inc_tex, extent), readback_rgba8(&device, &queue, &full_tex, extent));

    let skipped = driver.render(&device, &queue, &inc_view, extent, 1, Some(&build(card_c, Vec::new(), false)));
    assert_eq!(skipped.damage_px, 0);
    let after_skip = driver.render(&device, &queue, &inc_view, extent, 1, Some(&build(card_c, vec![dialog], false)));
    assert!(!after_skip.full_redraw);
    assert!(after_skip.damage_px > 0 && after_skip.damage_px < screen_px / 5);
    full_driver.render(&device, &queue, &full_view, extent, 0, Some(&build(card_c, Vec::new(), true)));
    assert_eq!(readback_rgba8(&device, &queue, &inc_tex, extent), readback_rgba8(&device, &queue, &full_tex, extent));
}

#[test]
fn rebuilt_dialog_narrowing_survives_flat_layered_flat_transitions() {
    let (device, queue) = headless_device();
    let extent = [640u32, 480];
    let format = crate::composed::CHROME_FORMAT;
    let dialog = Rect::new(40.0, 30.0, 560.0, 420.0);
    let popup = Rect::new(440.0, 48.0, 140.0, 140.0);
    let make_tex = |label| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format,
            usage: crate::composed::CHROME_USAGE, view_formats: &[],
        })
    };
    let chrome = crate::ComposedChrome::default();
    chrome.set_textures(&device, [make_tex("flf base 0"), make_tex("flf base 1")]);
    let mut driver = CompositorDriver::new(
        &device, &queue, UiRenderer::new(&device, &queue, format, SurfaceColorSpace::Srgb, None),
    );
    let build = |card: Rect, elevated: bool, dirty: Vec<Rect>, full: bool| {
        let mut transforms = TransformTree::new();
        let card_tx = transforms.push(Some(TransformId::ROOT), [card.x, card.y], [1.0, 1.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(extent[0] as f32, extent[1] as f32), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: dialog, radii: Radii::uniform(12.0), shape: ShapeKind::Squircle,
            fill: [0.94, 0.94, 0.96, 1.0], border_color: [0.0, 0.0, 0.0, 0.1], border_width: 1.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(0.0, 0.0, card.width, card.height), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
            fill: [0.18, 0.45, 0.92, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: card_tx, clip: None, effect: EffectId::ROOT,
        });
        if elevated {
            let start = list.commands.len();
            list.push(DrawCmd::Popover {
                outline: ctk_scene::PopupOutline { rect: popup, radius: 12.0, shape: ShapeKind::Squircle, pointer: None },
                background_clip: ctk_scene::BackgroundClip::BorderBox,
                fill: [0.18, 0.18, 0.2, 0.85], border_color: [1.0, 1.0, 1.0, 0.12], border_width: 1.0,
                glass: Some(GlassMode::ElevatedBlur), contrast: None, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
            });
            list.layers.push(ctk_scene::RetainedLayer {
                id: 7, revision: 1, start, end: list.commands.len(),
                transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT, reserved_elevated: true,
            });
        }
        let mut tx = SceneTransaction { transforms, ..empty_tx(list, ClipTree::new()) };
        tx.dirty_rects = dirty;
        tx.full_redraw = full;
        tx
    };
    let mut present = |tx: &SceneTransaction| {
        let cls = crate::classify_glass(tx, extent);
        let (slot, base, elev, age, fresh) = chrome.acquire_layers(&device, cls.elevated.len()).unwrap();
        let bv = base.create_view(&Default::default());
        let ev: Vec<_> = elev.iter().map(|t| t.create_view(&Default::default())).collect();
        let out = driver.render_layers(&device, &queue, slot, &bv, &ev, fresh, extent, age, Some(tx));
        drop(ev);
        drop(bv);
        let elev_layers = elev.into_iter().map(|texture| crate::ElevatedChromeLayer { texture, coverage: Vec::new() }).collect();
        chrome.publish(&base, elev_layers, 1, 0, extent, 1.0, 0.0, None, &out.base_damage, &out.elevated_damage, Vec::new(), Vec::new(), None, false, false, None);
        (out, base)
    };

    let screen_px = u64::from(extent[0]) * u64::from(extent[1]);
    let c0 = Rect::new(80.0, 80.0, 64.0, 64.0);
    let c1 = Rect::new(208.0, 80.0, 64.0, 64.0);
    let c2 = Rect::new(208.0, 208.0, 64.0, 64.0);
    let c3 = Rect::new(80.0, 208.0, 64.0, 64.0);

    let _ = present(&build(c0, false, Vec::new(), true));
    let _ = present(&build(c0, false, Vec::new(), false));
    let _ = present(&build(c0, false, Vec::new(), false));
    let (o_flat1, _) = present(&build(c1, false, vec![dialog], false));
    assert!(!o_flat1.profile.full_redraw && o_flat1.profile.damage_px < screen_px / 5);

    let _ = present(&build(c1, true, vec![popup], false));
    let _ = present(&build(c1, true, Vec::new(), false));
    let (o_layered, _) = present(&build(c2, true, vec![dialog], false));
    assert!(!o_layered.profile.full_redraw && o_layered.profile.damage_px < screen_px / 5);

    let _ = present(&build(c2, false, vec![popup], false));
    let _ = present(&build(c2, false, Vec::new(), false));
    let (o_flat2, base_final) = present(&build(c3, false, vec![dialog], false));
    assert!(!o_flat2.profile.full_redraw, "returning layered -> flat must resume narrowed redraws");
    assert!(o_flat2.profile.damage_px > 0 && o_flat2.profile.damage_px < screen_px / 5);

    let (full_tex, full_view) = create_target(&device, extent);
    let mut full_driver = CompositorDriver::new(
        &device, &queue, UiRenderer::new(&device, &queue, format, SurfaceColorSpace::Srgb, None),
    );
    full_driver.render(&device, &queue, &full_view, extent, 0, Some(&build(c3, false, Vec::new(), true)));
    assert_eq!(readback_rgba8(&device, &queue, &base_final, extent), readback_rgba8(&device, &queue, &full_tex, extent));
}

#[test]
fn in_place_texture_update_still_redraws_in_flat_frame() {
    let (device, queue) = headless_device();
    let extent = [320u32, 240];
    let img_rect = Rect::new(48.0, 48.0, 64.0, 64.0);
    let dialog = Rect::new(16.0, 16.0, 288.0, 208.0);
    let img_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("in-place texture"),
        size: wgpu::Extent3d { width: 4, height: 4, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let write_color = |rgba: [u8; 4]| {
        let data: Vec<u8> = rgba.into_iter().cycle().take(4 * 4 * 4).collect();
        queue.write_texture(
            img_tex.as_image_copy(),
            &data,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(16), rows_per_image: Some(4) },
            wgpu::Extent3d { width: 4, height: 4, depth_or_array_layers: 1 },
        );
    };
    let (target_tex, target_view) = create_target(&device, extent);
    let mut driver = CompositorDriver::new(
        &device, &queue, UiRenderer::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None),
    );
    write_color([240, 20, 20, 255]);
    driver.renderer.register_texture(&device, 9001, &img_tex.create_view(&Default::default()));

    let build = |card_y: f32, dirty: Vec<Rect>, full: bool| {
        let mut list = DisplayList::new(Size::new(extent[0] as f32, extent[1] as f32), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: dialog, radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
            fill: [0.9, 0.9, 0.92, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::Image {
            rect: img_rect, rotation: Default::default(), uv: [0.0, 0.0, 1.0, 1.0],
            texture_id: 9001, tint: [1.0; 4], radii: Radii::ZERO, cutout: false,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(200.0, card_y, 48.0, 48.0), radii: Radii::uniform(6.0), shape: ShapeKind::Squircle,
            fill: [0.2, 0.7, 0.3, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        let mut tx = empty_tx(list, ClipTree::new());
        tx.dirty_rects = dirty;
        tx.full_redraw = full;
        tx
    };

    driver.render(&device, &queue, &target_view, extent, 0, Some(&build(48.0, Vec::new(), true)));
    let before = readback_rgba8(&device, &queue, &target_tex, extent);
    assert!(px_at(&before, extent[0], 80, 80)[0] > 200);

    write_color([20, 40, 240, 255]);
    driver.renderer.register_texture(&device, 9001, &img_tex.create_view(&Default::default()));
    let prof = driver.render(&device, &queue, &target_view, extent, 1, Some(&build(48.0, vec![img_rect], false)));
    assert!(!prof.full_redraw && prof.damage_px > 0);
    let after = readback_rgba8(&device, &queue, &target_tex, extent);
    let p = px_at(&after, extent[0], 80, 80);
    assert!(p[2] > 200 && p[0] < 40, "in-place texture update must repaint image: {p:?}");

    write_color([20, 220, 60, 255]);
    driver.renderer.register_texture(&device, 9001, &img_tex.create_view(&Default::default()));
    let both = driver.render(
        &device, &queue, &target_view, extent, 1,
        Some(&build(144.0, vec![img_rect, Rect::new(200.0, 48.0, 48.0, 48.0), Rect::new(200.0, 144.0, 48.0, 48.0)], false)),
    );
    assert!(!both.full_redraw);
    let after_both = readback_rgba8(&device, &queue, &target_tex, extent);
    let p2 = px_at(&after_both, extent[0], 80, 80);
    assert!(p2[1] > 200 && p2[2] < 80, "simultaneous card move must not drop in-place texture update: {p2:?}");
}
