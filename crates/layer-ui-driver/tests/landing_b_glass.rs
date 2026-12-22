use ctk_render::{
    BackdropMaskShape, CHROME_FORMAT, CHROME_USAGE, ChromeOverlay, ComposedChrome,
    CompositorDriver, SurfaceColorSpace, UiRenderer, classify_glass,
};
use ctk_scene::display::{MaskTriangle, PathMask, PathSegment::*};
use ctk_scene::{
    ClipTree, ContrastSide, DisplayList, DrawCmd, EffectId, EffectTree, GlassContrast, GlassMode,
    PixelRect, Radii, Rect, SceneTransaction, ShapeKind, Size, TransformId, TransformTree,
};
use layer_core::authored::{Artwork, PaintBase, PortableId, SceneIndex, SceneView};
use layer_core::color::source::{SourceBuilder, SourceChannels, SourceInterpretation};
use layer_core::{Occurrence, OccurrenceContent, PaintSource, ProjectLimits};
use layer_render::{CanvasRenderer, FramePacket, ViewState};
use layer_render_wgpu::{BackdropBlurStyle, BackdropRegion, ViewportPresenter, WgpuRasterizer};
use layer_ui::{CustomizationAction, Panel, UiAction};
use layer_ui_app::TargetQuery;
use layer_ui_driver::headless::{HeadlessApp, HeadlessAppConfig};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn readback_rgba8(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    tex: &wgpu::Texture,
    extent: [u32; 2],
) -> Vec<u8> {
    let bpr = (extent[0] * 4).next_multiple_of(256);
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("landing_b readback"),
        size: u64::from(bpr) * u64::from(extent[1]),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&Default::default());
    enc.copy_texture_to_buffer(
        tex.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buf,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bpr),
                rows_per_image: None,
            },
        },
        wgpu::Extent3d {
            width: extent[0],
            height: extent[1],
            depth_or_array_layers: 1,
        },
    );
    queue.submit(Some(enc.finish()));
    let slice = buf.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    rx.recv().unwrap().unwrap();
    let mapped = slice.get_mapped_range().unwrap();
    let mut out = Vec::with_capacity((extent[0] * extent[1] * 4) as usize);
    for y in 0..extent[1] {
        let off = (y * bpr) as usize;
        out.extend_from_slice(&mapped[off..off + (extent[0] * 4) as usize]);
    }
    drop(mapped);
    buf.unmap();
    out
}

fn px_at(bytes: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * w + x) * 4) as usize;
    [bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]
}

fn make_target(device: &wgpu::Device, extent: [u32; 2], label: &str) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: extent[0],
            height: extent[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = tex.create_view(&Default::default());
    (tex, view)
}

fn make_chrome_tex(device: &wgpu::Device, extent: [u32; 2], label: &str) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: extent[0],
            height: extent[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: CHROME_FORMAT,
        usage: CHROME_USAGE | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

fn mask_to_region(m: &ctk_render::BackdropMask) -> BackdropRegion {
    let r = match m.shape {
        BackdropMaskShape::Rounded { bounds, radii, circle } => BackdropRegion::rounded(
            bounds,
            radii,
            if circle { BackdropRegion::CIRCULAR } else { BackdropRegion::SQUIRCLE },
        ),
        BackdropMaskShape::Superellipse { bounds } => BackdropRegion::superellipse(bounds),
        BackdropMaskShape::Triangle { points, exterior } => BackdropRegion::triangle(points, exterior),
        BackdropMaskShape::Arc { center, radius, band, start, sweep, round_caps } => {
            BackdropRegion::arc(center, radius, band, start, sweep).with_round_caps(round_caps)
        }
        BackdropMaskShape::Rail { bounds, center_x_dp, travel_y_dp, thumb_y_dp, rail_scale, px_per_dp, tapered } => {
            BackdropRegion::rail(bounds, center_x_dp, travel_y_dp, thumb_y_dp, rail_scale, px_per_dp, tapered)
        }
    }
    .with_strength(m.strength)
    .with_probe(m.probe)
    .with_mesh_id(m.mesh_id);
    let r = if m.clip_rect[2] > 0. && m.clip_rect[3] > 0. {
        let clip_shape = match m.clip_shape {
            ctk_scene::ShapeKind::Superellipse => BackdropRegion::CLIP_SUPERELLIPSE,
            ctk_scene::ShapeKind::Squircle | ctk_scene::ShapeKind::Circle => BackdropRegion::CLIP_SQUIRCLE,
        };
        r.with_clip(m.clip_rect, m.clip_radii).with_clip_shape(clip_shape)
    } else {
        r
    };
    m.contrast.map_or(r, |c| r.with_contrast(c.rule(), c.options()))
}

fn make_artwork(extent: [u32; 2], pixel: impl Fn(u32, u32) -> [u8; 4]) -> (Artwork, Arc<SceneIndex>) {
    let mut art = Artwork::new(extent).unwrap();
    let mut builder = SourceBuilder::new(
        extent,
        SourceInterpretation {
            channels: SourceChannels::Rgba,
            depth: layer_core::color::SampleDepth::U8,
            profile: Default::default(),
            profile_assumed: false,
        },
        ProjectLimits::default().asset_bytes as usize,
    )
    .unwrap();
    let mut row = vec![0u8; (extent[0] * 4) as usize];
    for y in 0..extent[1] {
        for x in 0..extent[0] {
            row[(x * 4) as usize..(x * 4 + 4) as usize].copy_from_slice(&pixel(x, y));
        }
        builder.push_row(&row).unwrap();
    }
    let src = Arc::new(builder.finish().unwrap());
    let paint = art
        .paint
        .insert(
            PortableId::random(),
            PaintSource {
                color_mode: layer_core::color::LayerColorMode::FullColor,
                domain: extent,
                raster: Default::default(),
                base: Some(PaintBase::new(src.into())),
                operations: Arc::default(),
            },
        )
        .unwrap();
    let occ = art
        .occurrences
        .insert(
            PortableId::random(),
            Occurrence::new(OccurrenceContent::Paint(paint), "Layer"),
        )
        .unwrap();
    let root = art.compositions.get(art.root).unwrap().result;
    art.stacks.get_mut(root).unwrap().entries = vec![occ];
    let index = Arc::new(SceneIndex::build(&art).unwrap());
    (art, index)
}

fn rasterizer_with_artwork(extent: [u32; 2], pixel: impl Fn(u32, u32) -> [u8; 4]) -> WgpuRasterizer {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let (art, index) = make_artwork(extent, pixel);
    submit_artwork(&mut r, &art, &index, extent);
    r
}

fn begin_artwork_submit(r: &mut WgpuRasterizer, art: &Artwork, index: &Arc<SceneIndex>, extent: [u32; 2]) {
    let view = ViewState {
        width_px: extent[0],
        height_px: extent[1],
        document_to_surface: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    };
    let deadline = Instant::now() + Duration::from_secs(15);
    while !r.poll_startup().unwrap().complete {
        assert!(Instant::now() < deadline, "rasterizer startup timed out");
        std::thread::sleep(Duration::from_millis(2));
    }
    r.submit(FramePacket {
        restore_rasters: &[],
        stamp_publication: None,
        time_seconds: 0.0,
        view,
        document_extent: extent,
        scene: SceneView::new(art, index),
        inspect_mask: None,
        selection_overlays: None,
        dabs: &[],
        dab_batches: &[],
        reset_layers: true,
        commit_rasters: true,
        composite_all: true,
        blend_space: layer_core::BlendSpace::Linear,
    })
    .unwrap();
}

fn finish_artwork_submit(r: &mut WgpuRasterizer, art: &Artwork, index: &Arc<SceneIndex>, extent: [u32; 2]) {
    let view = ViewState {
        width_px: extent[0],
        height_px: extent[1],
        document_to_surface: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    };
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        r.poll_pending(view).unwrap();
        r.submit(FramePacket {
            restore_rasters: &[],
            stamp_publication: None,
            time_seconds: 0.0,
            view,
            document_extent: extent,
            scene: SceneView::new(art, index),
            inspect_mask: None,
            selection_overlays: None,
            dabs: &[],
            dab_batches: &[],
            reset_layers: false,
            commit_rasters: true,
            composite_all: false,
            blend_space: layer_core::BlendSpace::Linear,
        })
        .unwrap();
        r.wait_idle().unwrap();
        if r.has_presentable_frame() && r.showing_whole_drawing() {
            break;
        }
        assert!(Instant::now() < deadline, "artwork frame timed out");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn submit_artwork(r: &mut WgpuRasterizer, art: &Artwork, index: &Arc<SceneIndex>, extent: [u32; 2]) {
    begin_artwork_submit(r, art, index, extent);
    finish_artwork_submit(r, art, index, extent);
}

struct ComposedRig {
    extent: [u32; 2],
    presenter: ViewportPresenter,
    driver: CompositorDriver,
    chrome: ComposedChrome,
    overlay: ChromeOverlay,
    surface: wgpu::Texture,
    surface_view: wgpu::TextureView,
    shown_rev: u64,
}

impl ComposedRig {
    fn new(r: &WgpuRasterizer, extent: [u32; 2]) -> Self {
        let device = r.device();
        let queue = r.queue();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let presenter = ViewportPresenter::for_renderer(r, format);
        let ui = UiRenderer::with_pipeline_host(device, queue, CHROME_FORMAT, SurfaceColorSpace::Srgb, None, ctk_render::PipelineHost::default().with_corner_curve(layer_ui::CAPY_CORNER_CURVE));
        let driver = CompositorDriver::new(device, queue, ui);
        let chrome = ComposedChrome::default();
        chrome.set_textures(device, [
            make_chrome_tex(device, extent, "base 0"),
            make_chrome_tex(device, extent, "base 1"),
        ]);
        let overlay = ChromeOverlay::new(device, format, SurfaceColorSpace::Srgb, 0);
        let (surface, surface_view) = make_target(device, extent, "composed surface");
        Self {
            extent,
            presenter,
            driver,
            chrome,
            overlay,
            surface,
            surface_view,
            shown_rev: 0,
        }
    }

    fn present_scene_only(
        &mut self,
        r: &WgpuRasterizer,
        scene: &SceneTransaction,
        surround: [f32; 4],
        hold: bool,
    ) -> ctk_render::LayerRenderOutput {
        let device = r.device();
        let queue = r.queue();
        let classified = classify_glass(scene, self.extent);
        let elev_count = classified.elevated.len();
        let (slot_idx, base_tex, elev_texs, age, elev_fresh) = self
            .chrome
            .acquire_layers(device, elev_count)
            .expect("acquire chrome slot");
        let base_view = base_tex.create_view(&Default::default());
        let elev_views: Vec<wgpu::TextureView> = elev_texs
            .iter()
            .map(|t| t.create_view(&Default::default()))
            .collect();
        let out = self.driver.render_layers(
            device,
            queue,
            slot_idx,
            &base_view,
            &elev_views,
            elev_fresh,
            self.extent,
            age,
            Some(scene),
        );
        let total = scene.display_list.commands.len();
        let base_end = classified.elevated.first().map_or(total, |e| e.split_idx);
        let base_cov = ctk_render::chrome_coverage_range(scene, 0..base_end, self.extent);
        let mut elev_layers = Vec::with_capacity(elev_texs.len());
        for (k, tex) in elev_texs.into_iter().enumerate() {
            let s = classified.elevated[k].split_idx;
            let e = classified.elevated.get(k + 1).map_or(total, |n| n.split_idx);
            let cov = ctk_render::chrome_coverage_range(scene, s..e, self.extent);
            elev_layers.push(ctk_render::ElevatedChromeLayer { texture: tex, coverage: cov });
        }
        drop(elev_views);
        drop(base_view);
        self.chrome.publish(
            &base_tex,
            elev_layers,
            1,
            self.extent,
            f64::from(scene.display_list.scale.max(0.1)),
            0.0,
            None,
            &out.base_damage,
            &out.elevated_damage,
            base_cov,
            Vec::new(),
            None,
            false,
            false,
        );
        let frame = self.chrome.latest().unwrap();
        let dmg = self
            .chrome
            .damage_since(self.shown_rev, frame.revision, self.extent, frame.elevated.len());
        self.shown_rev = frame.revision;
        let to_arr = |p: PixelRect| [p.x, p.y, p.width, p.height];
        self.overlay.retain_elevated(frame.elevated.len());
        let (bp, bg) = self.overlay.bind(device, &frame.texture).unwrap();
        self.presenter.overlay(
            Some((bp, bg, frame.texture.clone(), frame.coverage.iter().copied().map(to_arr).collect())),
            dmg.base.iter().copied().map(to_arr),
        );
        let mut elev_overlays = Vec::with_capacity(frame.elevated.len());
        let mut elev_dmg = Vec::with_capacity(frame.elevated.len());
        for (k, layer) in frame.elevated.iter().enumerate() {
            let (ep, eg) = self.overlay.bind_elevated(device, k, &layer.texture).unwrap();
            elev_overlays.push((
                ep,
                eg,
                layer.texture.clone(),
                layer.coverage.iter().copied().map(to_arr).collect(),
            ));
            elev_dmg.push(
                dmg.elevated
                    .get(k)
                    .map_or_else(Vec::new, |v| v.iter().copied().map(to_arr).collect()),
            );
        }
        self.presenter.elevated_overlays(elev_overlays, elev_dmg);
        let base_regions: Vec<BackdropRegion> = classified.masks.iter().map(mask_to_region).collect();
        let elev_regions: Vec<Vec<BackdropRegion>> = classified
            .elevated
            .iter()
            .map(|e| e.masks.iter().map(mask_to_region).collect())
            .collect();
        let style = BackdropBlurStyle::default();
        self.presenter.set_backdrop(r, &base_regions, style, hold);
        self.presenter.set_elevated_backdrop(r, &elev_regions, style, hold);
        pollster::block_on(self.presenter.prepare(r)).unwrap();
        let view = ViewState {
            width_px: self.extent[0],
            height_px: self.extent[1],
            document_to_surface: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        };
        self.presenter
            .present(r, &self.surface_view, view, surround)
            .unwrap();
        out
    }

    fn present_scene(
        &mut self,
        r: &WgpuRasterizer,
        scene: &SceneTransaction,
        surround: [f32; 4],
        hold: bool,
    ) -> (ctk_render::LayerRenderOutput, Vec<u8>) {
        let out = self.present_scene_only(r, scene, surround, hold);
        let px = readback_rgba8(r.device(), r.queue(), &self.surface, self.extent);
        (out, px)
    }
}

fn empty_tx(list: DisplayList, transforms: TransformTree) -> SceneTransaction {
    SceneTransaction {
        display_list: Arc::new(list),
        transforms,
        clips: ClipTree::new(),
        effects: EffectTree::new(),
        scrolls: Default::default(),
        hit_regions: Default::default(),
        dirty_rects: Vec::new(),
        full_redraw: true,
    }
}

fn light_contrast() -> GlassContrast {
    GlassContrast {
        ink: 0.302748,
        side: ContrastSide::Lighter,
        gap: 0.32,
        floor: 0.58,
        headroom: 0.04,
        chroma_falloff: 0.6,
        chroma_cut: 0.475,
        step: None,
    }
}

fn dark_contrast() -> GlassContrast {
    GlassContrast {
        ink: 0.985383,
        side: ContrastSide::Darker,
        gap: 0.32,
        floor: 0.55,
        headroom: 0.315,
        chroma_falloff: 0.6,
        chroma_cut: 0.65,
        step: None,
    }
}

#[test]
fn elevated_drawer_blurs_ordered_lower_stack_survives_delayed_frame_and_updates_on_lower_damage() {
    let extent = [384u32, 256u32];
    let r = rasterizer_with_artwork(extent, |x, _| {
        if x < 192 { [220, 130, 40, 255] } else { [40, 110, 210, 255] }
    });

    for (name, contrast, drawer_tint, glyph_fill, control_fill) in [
        ("Light", light_contrast(), [0.95, 0.95, 0.96, 0.45], [0.05, 0.95, 0.15, 1.0], [0.1, 0.1, 0.12, 1.0]),
        ("Dark", dark_contrast(), [0.14, 0.15, 0.18, 0.45], [0.95, 0.15, 0.15, 1.0], [0.95, 0.95, 0.98, 1.0]),
    ] {
        let mut rig = ComposedRig::new(&r, extent);
    rig.presenter.set_target_retention(layer_render_wgpu::TargetRetention::Kept);
        let build = |glyph_color: [f32; 4], far_color: [f32; 4], drawer_offset: [f32; 2], with_second_panel: bool, full: bool, dirty: Vec<Rect>| {
            let mut transforms = TransformTree::new();
            let drawer_tx = transforms.push(Some(TransformId::ROOT), drawer_offset, [1.0, 1.0]);
            let float_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
            transforms.resolve();
            let mut list = DisplayList::new(Size::new(extent[0] as f32, extent[1] as f32), 1.0);
            list.push(DrawCmd::GlassPanel {
                rect: Rect::new(16.0, 16.0, 120.0, 224.0),
                radii: Radii::uniform(12.0),
                shape: ShapeKind::Squircle,
                tint: [0.5, 0.5, 0.5, 1.0],
                border_color: [0.0; 4],
                border_width: 0.0,
                mode: GlassMode::CanvasBlur,
                contrast: Some(contrast),
                transform: TransformId::ROOT,
                clip: None,
                effect: EffectId::ROOT,
            });
            let bridge_path = Arc::new(PathMask {
                fill: vec![Move([0.0, 0.0]), Line([28.0, 0.0]), Line([28.0, 28.0]), Close],
                subtract: Vec::new(),
            });
            list.push(DrawCmd::GlassPath {
                rect: Rect::new(136.0, 48.0, 28.0, 28.0),
                origin: [136.0, 48.0],
                path: bridge_path,
                backdrop: Some(Arc::from([MaskTriangle {
                    points: [0.0, 0.0, 28.0, 0.0, 28.0, 28.0],
                    exterior: 7,
                }])),
                tint: [0.5, 0.5, 0.5, 1.0],
                contrast: Some(contrast),
                mode: GlassMode::CanvasBlur,
                transform: TransformId::ROOT,
                clip: None,
                effect: EffectId::ROOT,
            });
            list.push(DrawCmd::QuadSdf {
                rect: Rect::new(72.0, 96.0, 20.0, 64.0),
                radii: Radii::ZERO,
                shape: ShapeKind::Squircle,
                fill: glyph_color,
                border_color: [0.0; 4],
                border_width: 0.0,
                transform: TransformId::ROOT,
                clip: None,
                effect: EffectId::ROOT,
            });
            list.push(DrawCmd::QuadSdf {
                rect: Rect::new(340.0, 20.0, 28.0, 28.0),
                radii: Radii::ZERO,
                shape: ShapeKind::Squircle,
                fill: far_color,
                border_color: [0.0; 4],
                border_width: 0.0,
                transform: TransformId::ROOT,
                clip: None,
                effect: EffectId::ROOT,
            });
            list.push(DrawCmd::GlassPanel {
                rect: Rect::new(36.0, 40.0, 140.0, 176.0),
                radii: Radii::uniform(12.0),
                shape: ShapeKind::Squircle,
                tint: drawer_tint,
                border_color: [0.0; 4],
                border_width: 0.0,
                mode: GlassMode::ElevatedBlur,
                contrast: None,
                transform: drawer_tx,
                clip: None,
                effect: EffectId::ROOT,
            });
            list.push(DrawCmd::QuadSdf {
                rect: Rect::new(112.0, 112.0, 32.0, 24.0),
                radii: Radii::ZERO,
                shape: ShapeKind::Squircle,
                fill: control_fill,
                border_color: [0.0; 4],
                border_width: 0.0,
                transform: drawer_tx,
                clip: None,
                effect: EffectId::ROOT,
            });
            if with_second_panel {
                list.push(DrawCmd::GlassPanel {
                    rect: Rect::new(88.0, 88.0, 120.0, 100.0),
                    radii: Radii::uniform(10.0),
                    shape: ShapeKind::Squircle,
                    tint: drawer_tint,
                    border_color: [0.0; 4],
                    border_width: 0.0,
                    mode: GlassMode::ElevatedBlur,
                    contrast: None,
                    transform: float_tx,
                    clip: None,
                    effect: EffectId::ROOT,
                });
            }
            let mut tx = empty_tx(list, transforms);
            tx.full_redraw = full;
            tx.dirty_rects = dirty;
            tx
        };

        let s0 = build(glyph_fill, [0.2, 0.2, 0.9, 1.0], [0.0, 0.0], false, true, Vec::new());
        let (_, px0) = rig.present_scene(&r, &s0, [0.1, 0.1, 0.1, 1.0], false);
        let (_, px0_b) = rig.present_scene(&r, &s0, [0.1, 0.1, 0.1, 1.0], false);
        assert_eq!(px0, px0_b);

        let over_glyph_center = px_at(&px0, extent[0], 82, 128);
        let over_glyph_adjacent = px_at(&px0, extent[0], 66, 128);
        let crisp_control = px_at(&px0, extent[0], 128, 124);
        let want_ctrl: [u8; 3] = std::array::from_fn(|c| (control_fill[c] * 255.0).round() as u8);
        assert!(
            crisp_control[..3].iter().zip(want_ctrl).all(|(a, b)| a.abs_diff(b) <= 2),
            "{name}: drawer control must stay crisp over blurred lower stack: got={crisp_control:?} want={want_ctrl:?}"
        );
        let sharp_step = (0..3)
            .map(|c| over_glyph_center[c].abs_diff(over_glyph_adjacent[c]))
            .max()
            .unwrap();
        assert!(
            sharp_step < 45,
            "{name}: lower glyph edge must be blurred rather than bleeding sharply through drawer: center={over_glyph_center:?} adj={over_glyph_adjacent:?} step={sharp_step}"
        );

        let blur_before_drag = rig.presenter.elevated_backdrop_frames()[0];
        for step in 1..=4 {
            let drag = build(
                glyph_fill,
                [0.2, 0.2, 0.9, 1.0],
                [step as f32 * 4.0, step as f32 * 2.0],
                false,
                false,
                vec![Rect::new(30.0, 34.0, 170.0, 200.0)],
            );
            let (out, _) = rig.present_scene(&r, &drag, [0.1, 0.1, 0.1, 1.0], false);
            assert!(out.base_damage.is_empty(), "{name}: drag step {step} must report 0 base_damage");
        }
        assert_eq!(
            rig.presenter.elevated_backdrop_frames()[0],
            blur_before_drag,
            "{name}: dragging elevated panel over stationary base UI must run 0 elevated blur passes"
        );

        for step in 1..=4 {
            let drag = build(
                glyph_fill,
                [0.2 + step as f32 * 0.1, 0.2, 0.9, 1.0],
                [step as f32 * 4.0, step as f32 * 2.0],
                false,
                false,
                vec![Rect::new(30.0, 34.0, 170.0, 200.0), Rect::new(338.0, 18.0, 32.0, 32.0)],
            );
            rig.present_scene(&r, &drag, [0.1, 0.1, 0.1, 1.0], false);
        }
        assert_eq!(
            rig.presenter.elevated_backdrop_frames()[0],
            blur_before_drag,
            "{name}: a panel moving while far base UI changes must run 0 elevated blur passes"
        );
        let drag_over_change = build(
            [0.5, 0.5, 0.5, 1.0],
            [0.6, 0.2, 0.9, 1.0],
            [20.0, 10.0],
            false,
            false,
            vec![Rect::new(30.0, 34.0, 170.0, 200.0), Rect::new(70.0, 94.0, 24.0, 68.0)],
        );
        rig.present_scene(&r, &drag_over_change, [0.1, 0.1, 0.1, 1.0], false);
        assert!(
            rig.presenter.elevated_backdrop_frames()[0] > blur_before_drag,
            "{name}: a panel moving while the UI under it changes must re-blur"
        );

        let rest_again = build(glyph_fill, [0.2, 0.2, 0.9, 1.0], [0.0, 0.0], false, false, vec![Rect::new(30.0, 34.0, 170.0, 200.0), Rect::new(70.0, 94.0, 24.0, 68.0), Rect::new(338.0, 18.0, 32.0, 32.0)]);
        let (_, px_rest) = rig.present_scene(&r, &rest_again, [0.1, 0.1, 0.1, 1.0], false);
        let blur_before_far = rig.presenter.elevated_backdrop_frames()[0];
        let far_edit = build(
            glyph_fill,
            [0.95, 0.9, 0.1, 1.0],
            [0.0, 0.0],
            false,
            false,
            vec![Rect::new(338.0, 18.0, 32.0, 32.0)],
        );
        let (_, _) = rig.present_scene(&r, &far_edit, [0.1, 0.1, 0.1, 1.0], false);
        assert_eq!(
            rig.presenter.elevated_backdrop_frames()[0],
            blur_before_far,
            "{name}: far base UI edit outside blur reach must run 0 elevated blur passes"
        );

        let alt_glyph = [0.1, 0.1, 0.95, 1.0];
        let near_edit = build(
            alt_glyph,
            [0.95, 0.9, 0.1, 1.0],
            [0.0, 0.0],
            false,
            false,
            vec![Rect::new(70.0, 94.0, 24.0, 68.0)],
        );
        let (_, px_near) = rig.present_scene(&r, &near_edit, [0.1, 0.1, 0.1, 1.0], false);
        assert!(
            rig.presenter.elevated_backdrop_frames()[0] > blur_before_far,
            "{name}: lower ink edit within reach must re-blur elevated drawer"
        );
        let before_px = px_at(&px_rest, extent[0], 82, 128);
        let after_px = px_at(&px_near, extent[0], 82, 128);
        let delta = (0..3).map(|c| before_px[c].abs_diff(after_px[c])).max().unwrap();
        assert!(
            delta >= 12,
            "{name}: lower ink change must visibly update drawer glass: before={before_px:?} after={after_px:?}"
        );

        let two_layers = build(alt_glyph, [0.95, 0.9, 0.1, 1.0], [0.0, 0.0], true, true, Vec::new());
        let cls2 = classify_glass(&two_layers, extent);
        assert_eq!(cls2.elevated.len(), 2, "{name}: floating panel over open drawer must form 2 elevated layers");
        let (_, px_two) = rig.present_scene(&r, &two_layers, [0.1, 0.1, 0.1, 1.0], false);
        let top_over_ctrl = px_at(&px_two, extent[0], 128, 124);
        let top_beside_ctrl = px_at(&px_two, extent[0], 160, 124);
        let top_diff = (0..3).map(|c| top_over_ctrl[c].abs_diff(top_beside_ctrl[c])).max().unwrap();
        assert!(
            (6..90).contains(&top_diff),
            "{name}: second elevated layer must blur first elevated layer's control (not skip or pass sharply): over={top_over_ctrl:?} beside={top_beside_ctrl:?}"
        );
    }

    let device = r.device();
    let queue = r.queue();
    let chrome = ComposedChrome::default();
    chrome.set_textures(device, [
        make_chrome_tex(device, extent, "lease base 0"),
        make_chrome_tex(device, extent, "lease base 1"),
    ]);
    let mut driver = CompositorDriver::new(
        device,
        queue,
        UiRenderer::new(device, queue, CHROME_FORMAT, SurfaceColorSpace::Srgb, None),
    );
    let make_color_panel = |fill: [f32; 4]| {
        let mut transforms = TransformTree::new();
        let elev_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(extent[0] as f32, extent[1] as f32), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(16.0, 16.0, 80.0, 80.0),
            radii: Radii::ZERO,
            shape: ShapeKind::Squircle,
            fill: [0.3, 0.3, 0.3, 1.0],
            border_color: [0.0; 4],
            border_width: 0.0,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(24.0, 24.0, 80.0, 80.0),
            radii: Radii::uniform(8.0),
            shape: ShapeKind::Squircle,
            tint: fill,
            border_color: [0.0; 4],
            border_width: 0.0,
            mode: GlassMode::ElevatedBlur,
            contrast: None,
            transform: elev_tx,
            clip: None,
            effect: EffectId::ROOT,
        });
        empty_tx(list, transforms)
    };
    let s_red = make_color_panel([0.9, 0.1, 0.1, 0.9]);
    let s_blue = make_color_panel([0.1, 0.1, 0.9, 0.9]);
    let (slot0, base0, elev0, age0, fresh0) = chrome.acquire_layers(device, 1).unwrap();
    let bv0 = base0.create_view(&Default::default());
    let ev0 = [elev0[0].create_view(&Default::default())];
    driver.render_layers(device, queue, slot0, &bv0, &ev0, fresh0, extent, age0, Some(&s_red));
    chrome.publish(&base0, vec![ctk_render::ElevatedChromeLayer { texture: elev0[0].clone(), coverage: vec![PixelRect::full(extent)] }], 1, extent, 1.0, 0.0, None, &[], &[], vec![PixelRect::full(extent)], Vec::new(), None, false, false);
    let leased_n = chrome.latest().unwrap();
    let before_n = readback_rgba8(device, queue, &leased_n.elevated[0].texture, extent);

    let (slot1, base1, elev1, age1, fresh1) = chrome.acquire_layers(device, 1).unwrap();
    assert_ne!(slot0, slot1);
    assert!(elev1[0] != leased_n.elevated[0].texture);
    let bv1 = base1.create_view(&Default::default());
    let ev1 = [elev1[0].create_view(&Default::default())];
    driver.render_layers(device, queue, slot1, &bv1, &ev1, fresh1, extent, age1, Some(&s_blue));
    chrome.publish(&base1, vec![ctk_render::ElevatedChromeLayer { texture: elev1[0].clone(), coverage: vec![PixelRect::full(extent)] }], 1, extent, 1.0, 0.0, None, &[], &[], vec![PixelRect::full(extent)], Vec::new(), None, false, false);
    let after_n = readback_rgba8(device, queue, &leased_n.elevated[0].texture, extent);
    assert_eq!(before_n, after_n, "publishing frame N+1 must never mutate leased frame N's elevated pixels");
    assert!(chrome.acquire_layers(device, 1).is_none(), "slot pairing must block third write while frame N is leased");
    drop(leased_n);
    assert!(chrome.acquire_layers(device, 1).is_some(), "releasing frame N lease frees slot 0");
}

#[test]
fn moving_bridge_entering_drawer_reach_over_gradient_keeps_lower_cache_immutable() {
    let extent = [320u32, 224u32];
    let r = rasterizer_with_artwork(extent, |x, y| {
        let rx = ((x * 220) / extent[0]) as u8 + 20;
        let gy = ((y * 200) / extent[1]) as u8 + 30;
        [rx, gy, 150, 255]
    });
    let contrast = light_contrast();
    let build = |bridge_x: f32| {
        let mut transforms = TransformTree::new();
        let bridge_tx = transforms.push(Some(TransformId::ROOT), [bridge_x, 0.0], [1.0, 1.0]);
        let drawer_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(extent[0] as f32, extent[1] as f32), 1.0);
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(16.0, 16.0, 80.0, 192.0),
            radii: Radii::uniform(10.0),
            shape: ShapeKind::Squircle,
            tint: [0.85, 0.85, 0.85, 1.0],
            border_color: [0.0; 4],
            border_width: 0.0,
            mode: GlassMode::CanvasBlur,
            contrast: Some(contrast),
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        let bridge = Arc::new(PathMask {
            fill: vec![Move([0.0, 0.0]), Line([40.0, 0.0]), Line([40.0, 80.0]), Close],
            subtract: Vec::new(),
        });
        list.push(DrawCmd::GlassPath {
            rect: Rect::new(0.0, 64.0, 40.0, 80.0),
            origin: [0.0, 64.0],
            path: bridge,
            backdrop: Some(Arc::from([MaskTriangle {
                points: [0.0, 0.0, 40.0, 0.0, 40.0, 80.0],
                exterior: 7,
            }])),
            tint: [0.85, 0.85, 0.85, 1.0],
            contrast: Some(contrast),
            mode: GlassMode::CanvasBlur,
            transform: bridge_tx,
            clip: None,
            effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(100.0, 80.0, 20.0, 64.0),
            radii: Radii::ZERO,
            shape: ShapeKind::Squircle,
            fill: [0.1, 0.1, 0.1, 1.0],
            border_color: [0.0; 4],
            border_width: 0.0,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(112.0, 40.0, 144.0, 144.0),
            radii: Radii::uniform(12.0),
            shape: ShapeKind::Squircle,
            tint: [0.9, 0.9, 0.92, 0.45],
            border_color: [0.0; 4],
            border_width: 0.0,
            mode: GlassMode::ElevatedBlur,
            contrast: None,
            transform: drawer_tx,
            clip: None,
            effect: EffectId::ROOT,
        });
        empty_tx(list, transforms)
    };

    let mut rig = ComposedRig::new(&r, extent);
    rig.presenter.set_target_retention(layer_render_wgpu::TargetRetention::Kept);
    let (_, px_far) = rig.present_scene(&r, &build(240.0), [0.1, 0.1, 0.1, 1.0], false);
    let mut px_near = Vec::new();
    for x in [200.0, 160.0, 128.0, 112.0] {
        let (_, px) = rig.present_scene(&r, &build(x), [0.1, 0.1, 0.1, 1.0], false);
        px_near = px;
    }

    let mut fresh = ComposedRig::new(&r, extent);
    let (_, px_fresh) = fresh.present_scene(&r, &build(112.0), [0.1, 0.1, 0.1, 1.0], false);

    for y in 24..200u32 {
        for x in 24..88u32 {
            assert_eq!(
                px_at(&px_far, extent[0], x, y),
                px_at(&px_near, extent[0], x, y),
                "lower backdrop glass outside bridge/drawer at ({x},{y}) must remain bit-identical"
            );
        }
    }
    let mut worst_drawer = 0u8;
    for y in 48..176u32 {
        for x in 120..248u32 {
            let a = px_at(&px_near, extent[0], x, y);
            let b = px_at(&px_fresh, extent[0], x, y);
            worst_drawer = worst_drawer.max((0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap());
        }
    }
    assert!(
        worst_drawer <= 1,
        "moving bridge entering drawer reach differed from fresh single-pass ordered blur by {worst_drawer} > 1"
    );
}

#[test]
fn same_size_document_switch_refreshes_backdrop_even_under_hold_in_both_orders() {
    let extent = [256u32, 160u32];
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let (art_a, idx_a) = make_artwork(extent, |_, _| [235, 130, 25, 255]);
    let (art_b, idx_b) = make_artwork(extent, |_, _| [30, 110, 235, 255]);
    let (art_c, idx_c) = make_artwork([320, 192], |_, _| [40, 210, 80, 255]);

    let make_scene = |ext: [u32; 2], with_elevated: bool| {
        let mut transforms = TransformTree::new();
        let elev_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(ext[0] as f32, ext[1] as f32), 1.0);
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(12.0, 16.0, 96.0, 120.0),
            radii: Radii::uniform(10.0),
            shape: ShapeKind::Squircle,
            tint: [0.5, 0.5, 0.5, 0.2],
            border_color: [0.0; 4],
            border_width: 0.0,
            mode: GlassMode::CanvasBlur,
            contrast: None,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(132.0, 20.0, 12.0, 12.0),
            radii: Radii::ZERO,
            shape: ShapeKind::Squircle,
            fill: [0.2, 0.2, 0.2, 1.0],
            border_color: [0.0; 4],
            border_width: 0.0,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        if with_elevated {
            list.push(DrawCmd::GlassPanel {
                rect: Rect::new(128.0, 16.0, 108.0, 120.0),
                radii: Radii::uniform(10.0),
                shape: ShapeKind::Squircle,
                tint: [0.5, 0.5, 0.5, 0.2],
                border_color: [0.0; 4],
                border_width: 0.0,
                mode: GlassMode::ElevatedBlur,
                contrast: None,
                transform: elev_tx,
                clip: None,
                effect: EffectId::ROOT,
            });
        }
        empty_tx(list, transforms)
    };

    let mut rig = ComposedRig::new(&r, extent);
    rig.presenter.set_target_retention(layer_render_wgpu::TargetRetention::Kept);
    let scene_elev = make_scene(extent, true);
    let scene_base = make_scene(extent, false);

    let (_, px_empty) = rig.present_scene(&r, &scene_elev, [0.1, 0.1, 0.1, 1.0], true);
    let empty_base = px_at(&px_empty, extent[0], 60, 76);
    assert!(
        empty_base[0].abs_diff(empty_base[2]) <= 2 && empty_base[0] < 110,
        "startup without art starts from neutral surround: {empty_base:?}"
    );

    submit_artwork(&mut r, &art_a, &idx_a, extent);
    let (_, px_a) = rig.present_scene(&r, &scene_elev, [0.1, 0.1, 0.1, 1.0], true);
    let base_a = px_at(&px_a, extent[0], 60, 76);
    let elev_a = px_at(&px_a, extent[0], 188, 96);
    assert!(i32::from(base_a[0]) > i32::from(base_a[2]) + 60, "doc A base glass must be orange: {base_a:?}");
    assert!(i32::from(elev_a[0]) > i32::from(elev_a[2]) + 60, "doc A elevated glass must be orange: {elev_a:?}");

    let (_, _) = rig.present_scene(&r, &scene_base, [0.1, 0.1, 0.1, 1.0], true);

    begin_artwork_submit(&mut r, &art_b, &idx_b, extent);
    let (_, _) = rig.present_scene(&r, &scene_elev, [0.1, 0.1, 0.1, 1.0], true);
    finish_artwork_submit(&mut r, &art_b, &idx_b, extent);
    let (_, px_b) = rig.present_scene(&r, &scene_elev, [0.1, 0.1, 0.1, 1.0], true);
    let base_b = px_at(&px_b, extent[0], 60, 76);
    let elev_b = px_at(&px_b, extent[0], 188, 96);
    assert!(i32::from(base_b[2]) > i32::from(base_b[0]) + 60, "A->B under hold must refresh base glass to blue: {base_b:?}");
    assert!(i32::from(elev_b[2]) > i32::from(elev_b[0]) + 60, "A->B under hold must refresh reopened elevated glass to blue: {elev_b:?}");

    begin_artwork_submit(&mut r, &art_a, &idx_a, extent);
    let (_, _) = rig.present_scene(&r, &scene_elev, [0.1, 0.1, 0.1, 1.0], true);
    finish_artwork_submit(&mut r, &art_a, &idx_a, extent);
    let (_, px_a2) = rig.present_scene(&r, &scene_elev, [0.1, 0.1, 0.1, 1.0], true);
    let base_a2 = px_at(&px_a2, extent[0], 60, 76);
    let elev_a2 = px_at(&px_a2, extent[0], 188, 96);
    assert!(i32::from(base_a2[0]) > i32::from(base_a2[2]) + 60, "B->A under hold must refresh base glass to orange: {base_a2:?}");
    assert!(i32::from(elev_a2[0]) > i32::from(elev_a2[2]) + 60, "B->A under hold must refresh elevated glass to orange: {elev_a2:?}");

    let resized = [320u32, 192u32];
    submit_artwork(&mut r, &art_c, &idx_c, resized);
    let mut rig_c = ComposedRig::new(&r, resized);
    let (_, px_c) = rig_c.present_scene(&r, &make_scene(resized, true), [0.1, 0.1, 0.1, 1.0], true);
    let base_c = px_at(&px_c, resized[0], 60, 76);
    let elev_c = px_at(&px_c, resized[0], 188, 96);
    assert!(i32::from(base_c[1]) > i32::from(base_c[0]) + 50, "resize mid-switch must show green doc C in base glass: {base_c:?}");
    assert!(i32::from(elev_c[1]) > i32::from(elev_c[0]) + 50, "resize mid-switch must show green doc C in elevated glass: {elev_c:?}");
}

#[test]
fn ui_backdrop_blur_stays_continuous_when_content_crosses_window_edges() {
    let extent = [256u32, 256u32];
    let r = rasterizer_with_artwork(extent, |_, _| [38, 38, 38, 255]);
    let mut rig = ComposedRig::new(&r, extent);
    rig.presenter.set_target_retention(layer_render_wgpu::TargetRetention::Kept);

    let sample_box = |bytes: &[u8], [x0, y0, w, h]: [u32; 4]| -> f32 {
        let mut sum = 0.0f32;
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                sum += px_at(bytes, extent[0], x, y)[0] as f32;
            }
        }
        sum / (w * h) as f32
    };

    for (axis, panel, sample_rect) in [
        ("top", Rect::new(48.0, 4.0, 160.0, 32.0), [64, 6, 128, 4]),
        ("left", Rect::new(4.0, 48.0, 32.0, 160.0), [6, 64, 4, 128]),
    ] {
        let mut prev: Option<(i32, f32)> = None;
        let mut worst_edge = (0.0f32, 0i32, 0i32);
        let mut worst_in = (0.0f32, 0i32, 0i32);
        let mut first_val = 0.0f32;
        let mut last_val = 0.0f32;
        for step in -4i32..=36 {
            let card = if axis == "top" {
                Rect::new(0.0, step as f32, extent[0] as f32, extent[1] as f32)
            } else {
                Rect::new(step as f32, 0.0, extent[0] as f32, extent[1] as f32)
            };
            let mut transforms = TransformTree::new();
            let panel_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
            transforms.resolve();
            let mut list = DisplayList::new(Size::new(extent[0] as f32, extent[1] as f32), 1.0);
            list.push(DrawCmd::QuadSdf {
                rect: Rect::new(0.0, 0.0, extent[0] as f32, extent[1] as f32),
                radii: Radii::ZERO,
                shape: ShapeKind::Squircle,
                fill: [0.15, 0.15, 0.15, 1.0],
                border_color: [0.0; 4],
                border_width: 0.0,
                transform: TransformId::ROOT,
                clip: None,
                effect: EffectId::ROOT,
            });
            list.push(DrawCmd::QuadSdf {
                rect: card,
                radii: Radii::ZERO,
                shape: ShapeKind::Squircle,
                fill: [1.0, 1.0, 1.0, 1.0],
                border_color: [0.0; 4],
                border_width: 0.0,
                transform: TransformId::ROOT,
                clip: None,
                effect: EffectId::ROOT,
            });
            list.push(DrawCmd::GlassPanel {
                rect: panel,
                radii: Radii::uniform(10.0),
                shape: ShapeKind::Squircle,
                tint: [0.15, 0.15, 0.15, 0.15],
                border_color: [0.0; 4],
                border_width: 0.0,
                mode: GlassMode::ElevatedBlur,
                contrast: None,
                transform: panel_tx,
                clip: None,
                effect: EffectId::ROOT,
            });
            let (_, px) = rig.present_scene(&r, &empty_tx(list, transforms), [0.15, 0.15, 0.15, 1.0], false);
            let val = sample_box(&px, sample_rect);
            if step == -4 {
                first_val = val;
            }
            last_val = val;
            if let Some((ps, pv)) = prev {
                let d = (val - pv).abs();
                if ps <= 2 && d > worst_edge.0 {
                    worst_edge = (d, ps, step);
                }
                if ps >= 4 && d > worst_in.0 {
                    worst_in = (d, ps, step);
                }
            }
            prev = Some((step, val));
        }
        assert!(
            (first_val - last_val).abs() > 80.0,
            "{axis}: test card must traverse glass: first={first_val:.1} last={last_val:.1}"
        );
        assert!(
            worst_edge.0 <= worst_in.0 * 1.25 && worst_edge.0 <= 20.0,
            "{axis}: presenter elevated blur spiked at window edge: edge={:.1}({}->{}) vs in-window={:.1}({}->{})",
            worst_edge.0,
            worst_edge.1,
            worst_edge.2,
            worst_in.0,
            worst_in.1,
            worst_in.2,
        );
    }
}

#[test]
fn active_split_keeps_docked_label_and_command_count_edits_incremental() {
    let extent = [512u32, 384u32];
    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let device = r.device();
    let queue = r.queue();

    let chrome = ComposedChrome::default();
    chrome.set_textures(device, [
        make_chrome_tex(device, extent, "split base 0"),
        make_chrome_tex(device, extent, "split base 1"),
    ]);
    let mut driver = CompositorDriver::new(
        device,
        queue,
        UiRenderer::new(device, queue, CHROME_FORMAT, SurfaceColorSpace::Srgb, None),
    );

    let build_scene = |label_fill: [f32; 4], extra_docked: bool, dirty: Vec<Rect>, full: bool| {
        let mut transforms = TransformTree::new();
        if extra_docked {
            let _ = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        }
        let float_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(extent[0] as f32, extent[1] as f32), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(16.0, 16.0, 160.0, 320.0),
            radii: Radii::uniform(8.0),
            shape: ShapeKind::Squircle,
            fill: [0.22, 0.22, 0.25, 1.0],
            border_color: [0.0; 4],
            border_width: 0.0,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(32.0, 40.0, 48.0, 16.0),
            radii: Radii::ZERO,
            shape: ShapeKind::Squircle,
            fill: label_fill,
            border_color: [0.0; 4],
            border_width: 0.0,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        if extra_docked {
            list.push(DrawCmd::QuadSdf {
                rect: Rect::new(32.0, 64.0, 48.0, 16.0),
                radii: Radii::ZERO,
                shape: ShapeKind::Squircle,
                fill: [0.2, 0.85, 0.35, 1.0],
                border_color: [0.0; 4],
                border_width: 0.0,
                transform: TransformId::ROOT,
                clip: None,
                effect: EffectId::ROOT,
            });
        }
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(112.0, 112.0, 160.0, 144.0),
            radii: Radii::uniform(12.0),
            shape: ShapeKind::Squircle,
            tint: [0.3, 0.4, 0.7, 0.55],
            border_color: [0.0; 4],
            border_width: 0.0,
            mode: GlassMode::ElevatedBlur,
            contrast: None,
            transform: float_tx,
            clip: None,
            effect: EffectId::ROOT,
        });
        let mut tx = empty_tx(list, transforms);
        tx.dirty_rects = dirty;
        tx.full_redraw = full;
        tx
    };

    let render_slot = |driver: &mut CompositorDriver, chrome: &ComposedChrome, tx: &SceneTransaction| {
        let cls = classify_glass(tx, extent);
        assert_eq!(cls.elevated.len(), 1);
        let (slot, base, elev, age, fresh) = chrome.acquire_layers(device, 1).unwrap();
        let bv = base.create_view(&Default::default());
        let ev = [elev[0].create_view(&Default::default())];
        let out = driver.render_layers(device, queue, slot, &bv, &ev, fresh, extent, age, Some(tx));
        drop(ev);
        drop(bv);
        chrome.publish(
            &base,
            vec![ctk_render::ElevatedChromeLayer {
                texture: elev[0].clone(),
                coverage: vec![PixelRect::full(extent)],
            }],
            1,
            extent,
            1.0,
            0.0,
            None,
            &out.base_damage,
            &out.elevated_damage,
            vec![PixelRect::full(extent)],
            Vec::new(),
            None,
            false,
            false,
        );
        (out, base, elev[0].clone())
    };

    let warm = build_scene([0.85, 0.25, 0.25, 1.0], false, Vec::new(), true);
    let _ = render_slot(&mut driver, &chrome, &warm);
    let warm_inc = build_scene([0.85, 0.25, 0.25, 1.0], false, Vec::new(), false);
    let _ = render_slot(&mut driver, &chrome, &warm_inc);

    let label_rect = Rect::new(32.0, 40.0, 48.0, 16.0);
    let s_label = build_scene([0.2, 0.4, 0.95, 1.0], false, vec![label_rect], false);
    let (out_label, base_label, elev_label) = render_slot(&mut driver, &chrome, &s_label);
    assert!(!out_label.profile.full_redraw, "docked label edit while split is active must stay incremental");
    assert!(
        out_label.profile.damage_px > 0 && out_label.profile.damage_px <= 64 * 32,
        "docked label edit damage_px={} must stay near label area",
        out_label.profile.damage_px
    );
    assert!(out_label.elevated_damage[0].is_empty(), "unchanged floating panel must not redraw on docked label edit");

    let mut fresh_label_driver = CompositorDriver::new(
        device,
        queue,
        UiRenderer::new(device, queue, CHROME_FORMAT, SurfaceColorSpace::Srgb, None),
    );
    let fresh_base_tex = make_chrome_tex(device, extent, "fresh base label");
    let fresh_elev_tex = make_chrome_tex(device, extent, "fresh elev label");
    let s_label_full = build_scene([0.2, 0.4, 0.95, 1.0], false, Vec::new(), true);
    let fbv = fresh_base_tex.create_view(&Default::default());
    let fev = [fresh_elev_tex.create_view(&Default::default())];
    fresh_label_driver.render_layers(device, queue, 0, &fbv, &fev, 1, extent, 0, Some(&s_label_full));
    assert_eq!(
        readback_rgba8(device, queue, &base_label, extent),
        readback_rgba8(device, queue, &fresh_base_tex, extent),
        "incremental docked label edit must match fresh full base render"
    );
    assert_eq!(
        readback_rgba8(device, queue, &elev_label, extent),
        readback_rgba8(device, queue, &fresh_elev_tex, extent),
        "floating panel pixels must match fresh full render"
    );

    let extra_rect = Rect::new(32.0, 64.0, 48.0, 16.0);
    let s_count = build_scene([0.2, 0.4, 0.95, 1.0], true, vec![extra_rect], false);
    let (out_count, base_count, elev_count) = render_slot(&mut driver, &chrome, &s_count);
    assert!(!out_count.profile.full_redraw, "docked command-count change must stay incremental instead of resetting split");
    assert!(
        out_count.profile.damage_px > 0 && out_count.profile.damage_px <= 64 * 64,
        "docked command-count change damage_px={} must stay near edited docked rects",
        out_count.profile.damage_px
    );
    assert!(out_count.elevated_damage[0].is_empty(), "floating panel must not redraw when docked command count & transform ids shift");

    let mut fresh_count_driver = CompositorDriver::new(
        device,
        queue,
        UiRenderer::new(device, queue, CHROME_FORMAT, SurfaceColorSpace::Srgb, None),
    );
    let fc_base = make_chrome_tex(device, extent, "fresh base count");
    let fc_elev = make_chrome_tex(device, extent, "fresh elev count");
    let s_count_full = build_scene([0.2, 0.4, 0.95, 1.0], true, Vec::new(), true);
    let fcbv = fc_base.create_view(&Default::default());
    let fcev = [fc_elev.create_view(&Default::default())];
    fresh_count_driver.render_layers(device, queue, 0, &fcbv, &fcev, 1, extent, 0, Some(&s_count_full));
    assert_eq!(
        readback_rgba8(device, queue, &base_count, extent),
        readback_rgba8(device, queue, &fc_base, extent),
        "incremental docked command-count edit must match fresh full base render"
    );
    assert_eq!(
        readback_rgba8(device, queue, &elev_count, extent),
        readback_rgba8(device, queue, &fc_elev, extent),
        "floating panel pixels must match fresh full render after command-count shift"
    );
}

#[test]
fn a_window_growing_into_place_blurs_the_interface_once_for_its_resting_size() {
    let extent = [1400u32, 900u32];
    let r = rasterizer_with_artwork(extent, |x, _| if x < 700 { [220, 130, 40, 255] } else { [40, 110, 210, 255] });
    let mut rig = ComposedRig::new(&r, extent);
    rig.presenter.set_target_retention(layer_render_wgpu::TargetRetention::Kept);
    let window = Rect::new(150.0, 100.0, 1100.0, 700.0);
    let mut shown: Option<Rect> = None;
    for scale in [0.8f32, 0.86, 0.93, 1.0, 1.02, 1.0] {
        let mut transforms = TransformTree::new();
        let centre = [window.x + window.width * 0.5, window.y + window.height * 0.5];
        let grow = transforms.push(Some(TransformId::ROOT), centre.map(|c| c * (1.0 - scale)), [scale, scale]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(extent[0] as f32, extent[1] as f32), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(0.0, 0.0, 100.0, 900.0), radii: Radii::ZERO, shape: ShapeKind::Squircle, fill: [0.2, 0.2, 0.2, 1.0],
            border_color: [0.0; 4], border_width: 0.0, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::GlassPanel {
            rect: window, radii: Radii::uniform(12.0), shape: ShapeKind::Squircle, tint: [0.95, 0.95, 0.96, 1.0],
            border_color: [0.0; 4], border_width: 0.0, mode: GlassMode::ElevatedBlur, transform: grow, clip: None, effect: EffectId::ROOT,
            contrast: Some(light_contrast()),
        });
        let drawn = transforms.transform_rect(grow, window).expand(2.0);
        let scene = SceneTransaction {
            full_redraw: shown.is_none(),
            dirty_rects: shown.iter().map(|shown| shown.union(drawn)).collect(),
            ..empty_tx(list, transforms)
        };
        shown = Some(drawn);
        assert_eq!(classify_glass(&scene, extent).elevated.len(), 1, "the window has its own layer from the first frame, at {scale}");
        rig.present_scene(&r, &scene, [0.1, 0.1, 0.1, 1.0], false);
        assert_eq!(rig.presenter.elevated_backdrop_frames()[0], 1, "growing to {scale} reuses the first blur");
    }
}

#[test]
fn closed_drawer_evicts_elevated_textures_and_backdrops_to_zero_without_extra_input() {
    let hi_res = [2560u32, 1600u32];
    let r = rasterizer_with_artwork([128, 128], |_, _| [180, 120, 60, 255]);
    let device = r.device();
    let chrome = ComposedChrome::default();
    chrome.set_textures(device, [
        make_chrome_tex(device, hi_res, "2560 base 0"),
        make_chrome_tex(device, hi_res, "2560 base 1"),
    ]);
    assert_eq!(chrome.elevated_bytes(), 0);
    let (slot0, base0, elev0, _, _) = chrome.acquire_layers(device, 1).unwrap();
    chrome.publish(&base0, vec![ctk_render::ElevatedChromeLayer { texture: elev0[0].clone(), coverage: vec![PixelRect::full(hi_res)] }], 1, hi_res, 1.0, 0.0, None, &[], &[], vec![PixelRect::full(hi_res)], Vec::new(), None, false, false);
    let (slot1, base1, elev1, _, _) = chrome.acquire_layers(device, 1).unwrap();
    assert_ne!(slot0, slot1);
    chrome.publish(&base1, vec![ctk_render::ElevatedChromeLayer { texture: elev1[0].clone(), coverage: vec![PixelRect::full(hi_res)] }], 1, hi_res, 1.0, 0.0, None, &[], &[], vec![PixelRect::full(hi_res)], Vec::new(), None, false, false);
    assert_eq!(chrome.elevated_bytes(), 2 * 2560 * 1600 * 4);
    for _ in 0..7 {
        let (_, b, e, _, _) = chrome.acquire_layers(device, 0).unwrap();
        assert!(e.is_empty());
        chrome.publish(&b, Vec::new(), 1, hi_res, 1.0, 0.0, None, &[], &[], vec![PixelRect::full(hi_res)], Vec::new(), None, false, false);
        assert_eq!(chrome.elevated_bytes(), 2 * 2560 * 1600 * 4);
    }
    let (_, b, _, _, _) = chrome.acquire_layers(device, 0).unwrap();
    chrome.publish(&b, Vec::new(), 1, hi_res, 1.0, 0.0, None, &[], &[], vec![PixelRect::full(hi_res)], Vec::new(), None, false, false);
    assert_eq!(chrome.elevated_bytes(), 0, "8 idle frames must evict elevated chrome textures to 0 bytes");

    let mut presenter = ViewportPresenter::for_renderer(&r, wgpu::TextureFormat::Rgba8Unorm);
    let (surf_2k, surf_2k_view) = make_target(device, hi_res, "2560 presenter target");
    let view_2k = ViewState { width_px: hi_res[0], height_px: hi_res[1], document_to_surface: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] };
    assert_eq!(presenter.elevated_backdrop_bytes(), 0);
    let region = BackdropRegion::rounded([32.0, 32.0, 360.0, 640.0], [12.0; 4], BackdropRegion::SQUIRCLE);
    presenter.set_elevated_backdrop(&r, &[vec![region]], BackdropBlurStyle::default(), false);
    pollster::block_on(presenter.prepare(&r)).unwrap();
    presenter.present(&r, &surf_2k_view, view_2k, [0.1, 0.1, 0.1, 1.0]).unwrap();
    let elev_bd_bytes_2k = presenter.elevated_backdrop_bytes();
    assert!(
        elev_bd_bytes_2k > 4 * 1024 * 1024 && elev_bd_bytes_2k < 8 * 1024 * 1024,
        "2560x1600 elevated BackdropBlur expected ~5.2 MiB, got {elev_bd_bytes_2k} bytes"
    );
    presenter.set_elevated_backdrop(&r, &[], BackdropBlurStyle::default(), false);
    for _ in 0..7 {
        presenter.present(&r, &surf_2k_view, view_2k, [0.1, 0.1, 0.1, 1.0]).unwrap();
        assert_eq!(presenter.elevated_backdrop_bytes(), elev_bd_bytes_2k);
    }
    presenter.present(&r, &surf_2k_view, view_2k, [0.1, 0.1, 0.1, 1.0]).unwrap();
    assert_eq!(presenter.elevated_backdrop_bytes(), 0, "8 idle frames must evict elevated BackdropBlur textures to 0 bytes");
    drop((surf_2k_view, surf_2k, presenter, chrome, r));

    let headless = HeadlessApp::launch(HeadlessAppConfig::default().with_initial_size([1400, 900])).unwrap();
    headless.wait_ready(Duration::from_secs(30)).expect("ready");
    let app = headless.app();
    let layout = app.shared.model.snapshot.load_full().as_ref().clone().unwrap().layout.workspace.layout.clone();
    let column = layout.column_for_group(layout.panel_group(Panel::Layers).unwrap()).unwrap();
    for action in [
        CustomizationAction::SetColumnDrawers { column, drawers: true },
        CustomizationAction::SetColumnCollapsed { group: column, collapsed: true },
    ] {
        app.dispatch(UiAction::Customize { action }).unwrap();
    }
    headless.wait_settled(Duration::from_secs(15)).expect("settled at rest");
    let gpu = app.shared.composed_chrome.gpu().expect("shared canvas gpu");
    let allocated_bytes = || {
        let _ = gpu.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(Duration::from_secs(5)),
        });
        gpu.device.generate_allocator_report().map(|rep| rep.total_allocated_bytes)
    };
    assert_eq!(app.shared.composed_chrome.elevated_bytes(), 0, "at rest before opening drawer: 0 elevated bytes");
    let before_bytes = allocated_bytes().expect("allocator report on native GPU");

    let icon = app.target_rect(TargetQuery::Collapsed(Panel::Layers)).expect("collapsed Layers icon");
    let icon_pt = [icon[0] + icon[2] * 0.5, icon[1] + icon[3] * 0.5];
    headless.pointer_click(icon_pt);
    headless.wait_settled(Duration::from_secs(15)).expect("drawer open settled");
    assert!(app.target_rect(TargetQuery::Tab(Panel::Layers)).is_some(), "drawer must be open");
    let during_elev = app.shared.composed_chrome.elevated_bytes();
    assert!(during_elev >= 1400 * 900 * 4, "open drawer over docked rail must allocate elevated chrome texture: got {during_elev}");
    let during_bytes = allocated_bytes().unwrap();
    assert!(
        during_bytes >= before_bytes + 4 * 1024 * 1024,
        "open drawer must allocate real GPU memory: before={before_bytes} during={during_bytes}"
    );

    headless.pointer_click(icon_pt);
    headless.wait_settled(Duration::from_secs(15)).expect("drawer close settled");
    assert!(app.target_rect(TargetQuery::Tab(Panel::Layers)).is_none(), "drawer must be closed");
    let closed_elev_len = app.shared.composed_chrome.latest().map_or(0, |f| f.elevated.len());
    assert_eq!(closed_elev_len, 0, "closed drawer frame must have 0 elevated layers");

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut after_bytes = allocated_bytes().unwrap();
    while (app.shared.composed_chrome.elevated_bytes() != 0 || after_bytes > before_bytes + 512 * 1024)
        && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(20));
        after_bytes = allocated_bytes().unwrap();
    }
    assert_eq!(
        app.shared.composed_chrome.elevated_bytes(),
        0,
        "closing drawer and going idle with zero extra input must evict elevated chrome textures"
    );
    assert!(
        after_bytes <= before_bytes + 512 * 1024,
        "closing drawer and going idle with zero extra input must free real elevated GPU memory (chrome + ChromeOverlay + BackdropBlur): before={before_bytes} during={during_bytes} after={after_bytes}"
    );
    headless.close();
}

#[test]
fn in_window_menu_hover_and_scroll_reuse_lower_layer_and_blur_until_nearby_lower_ink_changes() {
    let extent = [384u32, 256u32];
    let r = rasterizer_with_artwork(extent, |x, _| {
        if x < 192 { [220, 130, 40, 255] } else { [40, 110, 210, 255] }
    });
    let mut rig = ComposedRig::new(&r, extent);
    rig.presenter.set_target_retention(layer_render_wgpu::TargetRetention::Kept);
    let menu_rect = Rect::new(40.0, 32.0, 156.0, 168.0);
    let lower_ink = Rect::new(80.0, 88.0, 48.0, 48.0);
    let menu_layer_id = ctk::hash_key("popup-menu-cascade");

    let build = |ink: [f32; 4], hover_row: usize, scroll_y: f32, rev: u64, full: bool, dirty: Vec<Rect>| {
        let mut transforms = TransformTree::new();
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(extent[0] as f32, extent[1] as f32), 1.0);
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(16.0, 16.0, 140.0, 224.0),
            radii: Radii::uniform(12.0),
            shape: ShapeKind::Squircle,
            tint: [0.5, 0.5, 0.5, 1.0],
            border_color: [0.0; 4],
            border_width: 0.0,
            mode: GlassMode::CanvasBlur,
            contrast: Some(dark_contrast()),
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: lower_ink,
            radii: Radii::ZERO,
            shape: ShapeKind::Squircle,
            fill: ink,
            border_color: [0.0; 4],
            border_width: 0.0,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        let menu_start = list.commands.len();
        list.push(DrawCmd::GlassPanel {
            rect: menu_rect,
            radii: Radii::uniform(12.0),
            shape: ShapeKind::Squircle,
            tint: [0.14, 0.15, 0.18, 0.45],
            border_color: [0.0; 4],
            border_width: 0.0,
            mode: GlassMode::ElevatedBlur,
            contrast: None,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        let row_y = menu_rect.y + 8.0 + hover_row as f32 * 28.0 - scroll_y;
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(menu_rect.x + 6.0, row_y, menu_rect.width - 12.0, 24.0),
            radii: Radii::uniform(6.0),
            shape: ShapeKind::Squircle,
            fill: [1.0, 1.0, 1.0, 0.16],
            border_color: [0.0; 4],
            border_width: 0.0,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        let menu_end = list.commands.len();
        list.layers.push(ctk_scene::RetainedLayer {
            id: menu_layer_id,
            revision: rev,
            start: menu_start,
            end: menu_end,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
            reserved_elevated: true,
        });
        let mut tx = empty_tx(list, transforms);
        tx.full_redraw = full;
        tx.dirty_rects = dirty;
        tx
    };

    let s0 = build([0.95, 0.1, 0.1, 1.0], 0, 0.0, 1, true, Vec::new());
    let (_, px_warm) = rig.present_scene(&r, &s0, [0.1, 0.1, 0.1, 1.0], false);
    let blur_warm = rig.presenter.elevated_backdrop_frames()[0];
    assert!(blur_warm >= 1, "initial menu frame must warm elevated backdrop blur");

    for (step, (row, scroll_y)) in [(1usize, 0.0f32), (2, 0.0), (2, 24.0), (3, 48.0)].into_iter().enumerate() {
        let next = build([0.95, 0.1, 0.1, 1.0], row, scroll_y, 2 + step as u64, false, vec![menu_rect]);
        let (out, _) = rig.present_scene(&r, &next, [0.1, 0.1, 0.1, 1.0], false);
        assert!(out.base_damage.is_empty(), "menu hover/scroll step {step} must leave base layer undamaged");
        assert_eq!(
            rig.presenter.elevated_backdrop_frames()[0],
            blur_warm,
            "menu hover/scroll step {step} must reuse cached elevated blur"
        );
    }

    let ink_changed = build([0.1, 0.95, 0.2, 1.0], 3, 48.0, 10, false, vec![lower_ink]);
    let (out_changed, px_changed) = rig.present_scene(&r, &ink_changed, [0.1, 0.1, 0.1, 1.0], false);
    assert!(!out_changed.base_damage.is_empty(), "nearby lower ink change must damage base layer");
    assert!(
        rig.presenter.elevated_backdrop_frames()[0] > blur_warm,
        "nearby lower ink change must refresh elevated blur"
    );
    let before = px_at(&px_warm, extent[0], 104, 112);
    let after = px_at(&px_changed, extent[0], 104, 112);
    assert!(
        (0..3).map(|c| before[c].abs_diff(after[c])).max().unwrap() > 12,
        "refreshed elevated blur must reflect updated nearby lower ink: before={before:?} after={after:?}"
    );
}

#[test]
fn skipped_elevated_close_clears_old_shadow_on_retained_target() {
    let extent = [1024u32, 640u32];
    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let mut rig = ComposedRig::new(&r, extent);
    rig.presenter.set_target_retention(layer_render_wgpu::TargetRetention::Kept);
    let make_scene = |menus: &[Rect], with_float: bool, full: bool| {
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
        for (i, &mr) in menus.iter().enumerate() {
            let start = list.commands.len();
            list.push(DrawCmd::ShadowSdf {
                rect: mr, radii: Radii::uniform(12.0), shape: ShapeKind::Squircle,
                color: [0.0, 0.0, 0.0, 0.4], offset: [0.0, 4.0], blur_radius: 16.0, spread: 0.0,
                cutout: None, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
            });
            list.push(DrawCmd::Popover {
                outline: ctk_scene::PopupOutline { rect: mr, radius: 12.0, shape: ShapeKind::Squircle, pointer: None },
                background_clip: ctk_scene::BackgroundClip::BorderBox,
                fill: [0.18, 0.18, 0.2, 0.85], border_color: [1.0, 1.0, 1.0, 0.12], border_width: 1.0,
                glass: Some(GlassMode::ElevatedBlur), contrast: None, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
            });
            list.layers.push(ctk_scene::RetainedLayer {
                id: i as u64 + 1, revision: 1, start, end: list.commands.len(),
                transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT, reserved_elevated: true,
            });
        }
        let mut tx = empty_tx(list, transforms);
        tx.full_redraw = full;
        tx
    };

    let menu_a = Rect::new(24.0, 56.0, 200.0, 260.0);
    let menu_b = Rect::new(400.0, 220.0, 200.0, 220.0);
    let device = r.device();
    let queue = r.queue();

    let publish_only = |rig: &mut ComposedRig, tx: &SceneTransaction| {
        let cls = classify_glass(tx, extent);
        let (slot, base, elevated, age, fresh) = rig.chrome.acquire_layers(device, cls.elevated.len()).expect("slot");
        let base_view = base.create_view(&Default::default());
        let elev_views: Vec<_> = elevated.iter().map(|t| t.create_view(&Default::default())).collect();
        let out = rig.driver.render_layers(device, queue, slot, &base_view, &elev_views, fresh, extent, age, Some(tx));
        let total = tx.display_list.commands.len();
        let base_end = cls.elevated.first().map_or(total, |e| e.split_idx);
        let base_cov = ctk_render::chrome_coverage_range(tx, 0..base_end, extent);
        let elev_layers: Vec<_> = elevated.into_iter().enumerate().map(|(k, texture)| {
            let start = cls.elevated[k].split_idx;
            let end = cls.elevated.get(k + 1).map_or(total, |n| n.split_idx);
            ctk_render::ElevatedChromeLayer { texture, coverage: ctk_render::chrome_coverage_range(tx, start..end, extent) }
        }).collect();
        drop(elev_views);
        drop(base_view);
        rig.chrome.publish(&base, elev_layers, 1, extent, 1.0, 0.0, None, &out.base_damage, &out.elevated_damage, base_cov, Vec::new(), None, false, false);
    };

    let full_area = u64::from(extent[0]) * u64::from(extent[1]);
    for with_float in [false, true] {
        let sa_full = make_scene(&[menu_a], with_float, true);
        let sa_steady = make_scene(&[menu_a], with_float, false);
        let _ = rig.present_scene(&r, &sa_full, [0.85, 0.85, 0.85, 1.0], false);
        let _ = rig.present_scene(&r, &sa_steady, [0.85, 0.85, 0.85, 1.0], false);
        let (_, px_a) = rig.present_scene(&r, &sa_steady, [0.85, 0.85, 0.85, 1.0], false);
        let s_closed = make_scene(&[], with_float, false);
        publish_only(&mut rig, &s_closed);
        let mut sb = make_scene(&[menu_b], with_float, false);
        sb.dirty_rects.push(menu_b);
        let (_, px_retained) = rig.present_scene(&r, &sb, [0.85, 0.85, 0.85, 1.0], false);
        let b_area = rig.presenter.damage_area_pixels();
        assert!(b_area > 0 && b_area < full_area, "with_float={with_float}: B presentation must stay partial on Kept target, got {b_area}/{full_area}");
        let mut clean_rig = ComposedRig::new(&r, extent);
        let (_, px_clean) = clean_rig.present_scene(&r, &make_scene(&[menu_b], with_float, true), [0.85, 0.85, 0.85, 1.0], false);
        let shadow_a = px_at(&px_a, extent[0], 120, 322);
        let old_shadow = px_at(&px_retained, extent[0], 120, 322);
        let clean_px = px_at(&px_clean, extent[0], 120, 322);
        assert!(
            shadow_a[0] + 6 < clean_px[0],
            "with_float={with_float}: menu A must visibly darken (120,322) first: a={shadow_a:?} clean={clean_px:?}"
        );
        assert!(
            (0..3).all(|c| old_shadow[c].abs_diff(clean_px[c]) <= 2),
            "with_float={with_float}: skipped close must clear A shadow at (120,322): retained={old_shadow:?} clean={clean_px:?}"
        );
    }
}

#[test]
fn recheck2_high1_half_label_split_preserves_undamaged_half_with_panel_and_menu() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let device = r.device();
    let queue = r.queue();
    let extent = [320u32, 360];

    let build_scene = |mode: u8, label_fill: [f32; 4], dirty: Vec<Rect>, full: bool| {
        let mut transforms = TransformTree::new();
        let float_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(extent[0] as f32, extent[1] as f32), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(16.0, 16.0, 160.0, 320.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
            fill: [0.22, 0.22, 0.25, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(32.0, 40.0, 48.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: label_fill, border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        match mode {
            0 => list.push(DrawCmd::GlassPanel {
                rect: Rect::new(112.0, 112.0, 160.0, 144.0), radii: Radii::uniform(12.0), shape: ShapeKind::Squircle,
                tint: [0.3, 0.4, 0.7, 0.55], border_color: [0.0; 4], border_width: 0.0,
                mode: GlassMode::ElevatedBlur, contrast: None, transform: float_tx, clip: None, effect: EffectId::ROOT,
            }),
            1 | 2 => {
                let start = list.commands.len();
                list.push(DrawCmd::Popover {
                    outline: ctk_scene::PopupOutline { rect: Rect::new(112.0, 112.0, 160.0, 144.0), radius: 12.0, shape: ShapeKind::Squircle, pointer: None },
                    background_clip: ctk_scene::BackgroundClip::BorderBox,
                    fill: [0.2, 0.22, 0.28, 0.85], border_color: [0.0; 4], border_width: 0.0,
                    glass: (mode == 1).then_some(GlassMode::ElevatedBlur), contrast: None,
                    transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
                });
                list.layers.push(ctk_scene::RetainedLayer {
                    id: 1, revision: 1, start, end: list.commands.len(),
                    transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT, reserved_elevated: true,
                });
            }
            _ => unreachable!(),
        }
        let mut tx = empty_tx(list, transforms);
        tx.dirty_rects = dirty;
        tx.full_redraw = full;
        tx
    };

    for mode in [0u8, 1, 2] {
        let chrome = ComposedChrome::default();
        chrome.set_textures(device, [
            make_chrome_tex(device, extent, "half label base 0"),
            make_chrome_tex(device, extent, "half label base 1"),
        ]);
        let mut driver = CompositorDriver::new(
            device, queue, UiRenderer::new(device, queue, CHROME_FORMAT, SurfaceColorSpace::Srgb, None),
        );
        let render_slot = |driver: &mut CompositorDriver, tx: &SceneTransaction| {
            let cls = classify_glass(tx, extent);
            let (slot, base, elev, age, fresh) = chrome.acquire_layers(device, cls.elevated.len()).unwrap();
            let bv = base.create_view(&Default::default());
            let ev: Vec<_> = elev.iter().map(|t| t.create_view(&Default::default())).collect();
            let out = driver.render_layers(device, queue, slot, &bv, &ev, fresh, extent, age, Some(tx));
            drop(ev);
            drop(bv);
            let elev_layers = elev.into_iter().map(|texture| ctk_render::ElevatedChromeLayer {
                texture, coverage: vec![PixelRect::full(extent)],
            }).collect();
            chrome.publish(
                &base, elev_layers, 1, extent, 1.0, 0.0, None, &out.base_damage, &out.elevated_damage,
                vec![PixelRect::full(extent)], Vec::new(), None, false, false,
            );
            base
        };
        let _ = render_slot(&mut driver, &build_scene(mode, [0.85, 0.25, 0.25, 1.0], Vec::new(), true));
        let _ = render_slot(&mut driver, &build_scene(mode, [0.85, 0.25, 0.25, 1.0], Vec::new(), false));
        if mode == 2 {
            let _ = render_slot(&mut driver, &build_scene(mode, [0.85, 0.25, 0.25, 1.0], Vec::new(), false));
        }
        let base = render_slot(
            &mut driver,
            &build_scene(mode, [0.2, 0.4, 0.95, 1.0], vec![Rect::new(32.0, 40.0, 48.0, 8.0)], false),
        );
        let px = readback_rgba8(device, queue, &base, extent);
        let top = px_at(&px, extent[0], 48, 44);
        let bot = px_at(&px, extent[0], 48, 52);
        assert!(u16::from(top[2]) > u16::from(top[0]) + 80, "mode={mode}: damaged top half (48,44) must turn blue, got {top:?}");
        assert!(u16::from(bot[0]) > u16::from(bot[2]) + 80, "mode={mode}: undamaged bottom half (48,52) must retain red, got {bot:?}");
    }
}

#[test]
fn recheck2_high2_removing_concave_panel_punch_matches_clean_render() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let device = r.device();
    let queue = r.queue();
    let extent = [512u32, 512];

    let build_scene = |quad_alpha: f32, dirty: Vec<Rect>, full: bool| {
        let mut transforms = TransformTree::new();
        let float_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(512.0, 512.0), 1.0);
        list.push(DrawCmd::ShadowSdf {
            rect: Rect::new(338.0, 248.0, 16.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            color: [0.0, 0.0, 0.0, 0.5], offset: [0.0, 0.0], blur_radius: 0.0, spread: 2.0, cutout: None,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(168.0, 248.0, 16.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [0.8, 0.2, 0.2, quad_alpha], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(160.0, 160.0, 192.0, 192.0), radii: Radii([-16.0, 16.0, 16.0, -16.0]), shape: ShapeKind::Squircle,
            tint: [0.2, 0.2, 0.2, 0.5], border_color: [0.0; 4], border_width: 0.0,
            mode: GlassMode::CanvasBlur, contrast: None, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(300.0, 320.0, 140.0, 140.0), radii: Radii::uniform(12.0), shape: ShapeKind::Squircle,
            tint: [0.3, 0.4, 0.7, 0.55], border_color: [0.0; 4], border_width: 0.0,
            mode: GlassMode::ElevatedBlur, contrast: None, transform: float_tx, clip: None, effect: EffectId::ROOT,
        });
        let mut tx = empty_tx(list, transforms);
        tx.dirty_rects = dirty;
        tx.full_redraw = full;
        tx
    };

    let chrome = ComposedChrome::default();
    chrome.set_textures(device, [
        make_chrome_tex(device, extent, "concave base 0"),
        make_chrome_tex(device, extent, "concave base 1"),
    ]);
    let mut driver = CompositorDriver::new(
        device, queue, UiRenderer::new(device, queue, CHROME_FORMAT, SurfaceColorSpace::Srgb, None),
    );
    let render_slot = |driver: &mut CompositorDriver, tx: &SceneTransaction| {
        let cls = classify_glass(tx, extent);
        let (slot, base, elev, age, fresh) = chrome.acquire_layers(device, cls.elevated.len()).unwrap();
        let bv = base.create_view(&Default::default());
        let ev: Vec<_> = elev.iter().map(|t| t.create_view(&Default::default())).collect();
        let out = driver.render_layers(device, queue, slot, &bv, &ev, fresh, extent, age, Some(tx));
        drop(ev);
        drop(bv);
        let elev_layers = elev.into_iter().map(|texture| ctk_render::ElevatedChromeLayer {
            texture, coverage: vec![PixelRect::full(extent)],
        }).collect();
        chrome.publish(
            &base, elev_layers, 1, extent, 1.0, 0.0, None, &out.base_damage, &out.elevated_damage,
            vec![PixelRect::full(extent)], Vec::new(), None, false, false,
        );
        base
    };
    let _ = render_slot(&mut driver, &build_scene(1.0, Vec::new(), true));
    let _ = render_slot(&mut driver, &build_scene(1.0, Vec::new(), false));
    let inc_base = render_slot(&mut driver, &build_scene(0.0, vec![Rect::new(160.0, 160.0, 192.0, 192.0)], false));

    let mut clean_driver = CompositorDriver::new(
        device, queue, UiRenderer::new(device, queue, CHROME_FORMAT, SurfaceColorSpace::Srgb, None),
    );
    let clean_base = make_chrome_tex(device, extent, "clean concave punch");
    let clean_elev = make_chrome_tex(device, extent, "clean concave elev");
    let cbv = clean_base.create_view(&Default::default());
    let cev = [clean_elev.create_view(&Default::default())];
    clean_driver.render_layers(device, queue, 0, &cbv, &cev, 1, extent, 0, Some(&build_scene(0.0, Vec::new(), true)));

    let inc_px = readback_rgba8(device, queue, &inc_base, extent);
    let clean_px = readback_rgba8(device, queue, &clean_base, extent);
    let inc_probe = px_at(&inc_px, extent[0], 336, 256);
    let clean_probe = px_at(&clean_px, extent[0], 336, 256);
    assert!(clean_probe[3] >= 180, "clean concave render should have combined shadow+tint alpha (~191), got {clean_probe:?}");
    assert!(
        (0..4).all(|c| inc_probe[c].abs_diff(clean_probe[c]) <= 2),
        "removing concave panel punch left stale alpha at (336,256): inc={inc_probe:?} clean={clean_probe:?}"
    );
}

#[test]
fn recheck2_high3_nonuniform_scaled_stroke_and_polyline_cover_and_recolor_at_60_160() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let extent = [256u32, 256];

    let build_scene = |polyline: bool, color: [f32; 4], with_bg: bool, with_split: bool, full: bool| {
        let mut transforms = TransformTree::new();
        let scaled_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 2.0]);
        let float_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(256.0, 256.0), 1.0);
        if with_bg {
            list.push(DrawCmd::QuadSdf {
                rect: Rect::new(0.0, 0.0, 256.0, 256.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
                fill: [0.1, 0.1, 0.12, 1.0], border_color: [0.0; 4], border_width: 0.0,
                transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
            });
        }
        if polyline {
            list.push(DrawCmd::Polyline {
                vertices: std::sync::Arc::from([ctk_scene::PolylineVertex::new([82.0, 80.0], 32.0, color)]),
                closed: false, transform: scaled_tx, clip: None, effect: EffectId::ROOT,
            });
        } else {
            list.push(DrawCmd::StrokeQuad {
                rect: Rect::new(82.0, 64.0, 32.0, 32.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
                color, width: 16.0, offset: 0.0, align: ctk_scene::StrokeAlign::Outside,
                transform: scaled_tx, clip: None, effect: EffectId::ROOT,
            });
        }
        if with_split {
            list.push(DrawCmd::GlassPanel {
                rect: Rect::new(160.0, 160.0, 80.0, 80.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
                tint: [0.3, 0.4, 0.7, 0.55], border_color: [0.0; 4], border_width: 0.0,
                mode: GlassMode::ElevatedBlur, contrast: None, transform: float_tx, clip: None, effect: EffectId::ROOT,
            });
        }
        let mut tx = empty_tx(list, transforms);
        tx.full_redraw = full;
        tx
    };

    for polyline in [false, true] {
        let solo = build_scene(polyline, [1.0; 4], false, false, true);
        let cov = ctk_render::chrome_coverage(&solo, extent);
        assert!(
            cov.iter().any(|r| r.x <= 60 && 60 < r.max_x() && r.y <= 160 && 160 < r.max_y()),
            "polyline={polyline}: chrome_coverage must cover (60,160): {cov:?}"
        );
        let mut rig = ComposedRig::new(&r, extent);
        let (_, px_white) = rig.present_scene(&r, &solo, [0.0, 0.0, 0.0, 1.0], false);
        let p_white = px_at(&px_white, extent[0], 60, 160);
        assert!(p_white[0] >= 240 && p_white[1] >= 240 && p_white[2] >= 240, "polyline={polyline}: presented (60,160) must show white ink: {p_white:?}");

        let mut split_rig = ComposedRig::new(&r, extent);
        let _ = split_rig.present_scene(&r, &build_scene(polyline, [1.0; 4], true, true, true), [0.0, 0.0, 0.0, 1.0], false);
        let _ = split_rig.present_scene(&r, &build_scene(polyline, [1.0; 4], true, true, false), [0.0, 0.0, 0.0, 1.0], false);
        let (_, px_blue) = split_rig.present_scene(&r, &build_scene(polyline, [0.1, 0.2, 1.0, 1.0], true, false, false), [0.0, 0.0, 0.0, 1.0], false);
        let p_blue = px_at(&px_blue, extent[0], 60, 160);
        assert!(p_blue[2] >= 230 && p_blue[0] <= 40, "polyline={polyline}: recolored (60,160) must update to blue without stale white ink: {p_blue:?}");
    }
}

#[test]
fn recheck3_high1_closing_panel_scale_1_3_stroke_and_polyline_recolors_60_160() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let extent = [256u32, 256];

    let build_scene = |polyline: bool, color: [f32; 4], with_split: bool, dirty: Vec<Rect>, full: bool| {
        let mut transforms = TransformTree::new();
        let scaled_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 3.0]);
        let float_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(256.0, 256.0), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(0.0, 0.0, 256.0, 256.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [0.1, 0.1, 0.12, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        if polyline {
            list.push(DrawCmd::Polyline {
                vertices: std::sync::Arc::from([ctk_scene::PolylineVertex::new([136.0, 52.0], 80.0, color)]),
                closed: false, transform: scaled_tx, clip: None, effect: EffectId::ROOT,
            });
        } else {
            list.push(DrawCmd::StrokeQuad {
                rect: Rect::new(136.0, 36.0, 32.0, 32.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
                color, width: 40.0, offset: 0.0, align: ctk_scene::StrokeAlign::Outside,
                transform: scaled_tx, clip: None, effect: EffectId::ROOT,
            });
        }
        if with_split {
            list.push(DrawCmd::GlassPanel {
                rect: Rect::new(160.0, 160.0, 80.0, 80.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
                tint: [0.3, 0.4, 0.7, 0.55], border_color: [0.0; 4], border_width: 0.0,
                mode: GlassMode::ElevatedBlur, contrast: None, transform: float_tx, clip: None, effect: EffectId::ROOT,
            });
        }
        let mut tx = empty_tx(list, transforms);
        tx.dirty_rects = dirty;
        tx.full_redraw = full;
        tx
    };

    for polyline in [false, true] {
        let mut rig = ComposedRig::new(&r, extent);
        let _ = rig.present_scene(&r, &build_scene(polyline, [1.0; 4], true, Vec::new(), true), [0.0, 0.0, 0.0, 1.0], false);
        let _ = rig.present_scene(&r, &build_scene(polyline, [1.0; 4], true, Vec::new(), false), [0.0, 0.0, 0.0, 1.0], false);
        let (_, px_blue) = rig.present_scene(
            &r,
            &build_scene(polyline, [0.1, 0.2, 1.0, 1.0], false, vec![Rect::new(48.0, 16.0, 208.0, 240.0)], false),
            [0.0, 0.0, 0.0, 1.0],
            false,
        );
        let p_blue = px_at(&px_blue, extent[0], 60, 160);
        assert!(p_blue[2] >= 230 && p_blue[0] <= 40, "polyline={polyline}: closing panel with (1,3) scale must recolor (60,160) blue: {p_blue:?}");
    }
}

#[test]
fn recheck3_high2_high3_high4_half_label_pixel_preservation_and_image_fallback() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let device = r.device();
    let queue = r.queue();
    let extent = [320u32, 360];

    let render_slot = |driver: &mut CompositorDriver, chrome: &ComposedChrome, tx: &SceneTransaction| {
        let cls = classify_glass(tx, extent);
        let (slot, base, elev, age, fresh) = chrome.acquire_layers(device, cls.elevated.len()).unwrap();
        let bv = base.create_view(&Default::default());
        let ev: Vec<_> = elev.iter().map(|t| t.create_view(&Default::default())).collect();
        let out = driver.render_layers(device, queue, slot, &bv, &ev, fresh, extent, age, Some(tx));
        drop(ev);
        drop(bv);
        let elev_layers = elev.into_iter().map(|texture| ctk_render::ElevatedChromeLayer {
            texture, coverage: vec![PixelRect::full(extent)],
        }).collect();
        chrome.publish(
            &base, elev_layers, 1, extent, 1.0, 0.0, None, &out.base_damage, &out.elevated_damage,
            vec![PixelRect::full(extent)], Vec::new(), None, false, false,
        );
        (out, base)
    };
    let make_driver_chrome = || {
        let chrome = ComposedChrome::default();
        chrome.set_textures(device, [
            make_chrome_tex(device, extent, "r3 base 0"),
            make_chrome_tex(device, extent, "r3 base 1"),
        ]);
        let driver = CompositorDriver::new(
            device, queue, UiRenderer::new(device, queue, CHROME_FORMAT, SurfaceColorSpace::Srgb, None),
        );
        (driver, chrome)
    };

    let build_clipped = |label: [f32; 4], hidden: [f32; 4], tint: [f32; 4], dirty: Vec<Rect>, full: bool| {
        let mut transforms = TransformTree::new();
        let float_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        transforms.resolve();
        let mut clips = ctk_scene::ClipTree::new();
        let hidden_clip = clips.push(ctk_scene::ClipNode { parent: None, rect: Rect::new(32.0, 224.0, 48.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle, transform: TransformId::ROOT });
        let mut list = DisplayList::new(Size::new(320.0, 360.0), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(16.0, 16.0, 160.0, 320.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
            fill: [0.22, 0.22, 0.25, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(32.0, 40.0, 48.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: label, border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(32.0, 184.0, 48.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: hidden, border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: Some(hidden_clip), effect: EffectId::ROOT,
        });
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(112.0, 112.0, 160.0, 144.0), radii: Radii::uniform(12.0), shape: ShapeKind::Squircle,
            tint, border_color: [0.0; 4], border_width: 0.0,
            mode: GlassMode::ElevatedBlur, contrast: None, transform: float_tx, clip: None, effect: EffectId::ROOT,
        });
        let mut tx = empty_tx(list, transforms);
        tx.clips = clips;
        tx.dirty_rects = dirty;
        tx.full_redraw = full;
        tx
    };
    {
        let (mut driver, chrome) = make_driver_chrome();
        let _ = render_slot(&mut driver, &chrome, &build_clipped([0.85, 0.25, 0.25, 1.0], [0.2, 0.6, 0.2, 1.0], [0.3, 0.4, 0.7, 0.55], Vec::new(), true));
        let _ = render_slot(&mut driver, &chrome, &build_clipped([0.85, 0.25, 0.25, 1.0], [0.2, 0.6, 0.2, 1.0], [0.3, 0.4, 0.7, 0.55], Vec::new(), false));
        let _ = render_slot(&mut driver, &chrome, &build_clipped([0.2, 0.4, 0.95, 1.0], [0.2, 0.6, 0.2, 1.0], [0.3, 0.4, 0.7, 0.55], vec![Rect::new(32.0, 40.0, 48.0, 8.0)], false));
        let (o2, _) = render_slot(&mut driver, &chrome, &build_clipped([0.2, 0.4, 0.95, 1.0], [0.9, 0.6, 0.2, 1.0], [0.3, 0.4, 0.7, 0.55], vec![Rect::new(32.0, 184.0, 48.0, 16.0)], false));
        assert!(!o2.profile.full_redraw, "high2: clipped edit must not full-redraw");
        let (o3, base3) = render_slot(&mut driver, &chrome, &build_clipped([0.2, 0.4, 0.95, 1.0], [0.9, 0.6, 0.2, 1.0], [0.6, 0.3, 0.7, 0.55], vec![Rect::new(112.0, 112.0, 160.0, 144.0)], false));
        assert!(!o3.profile.full_redraw, "high2: follow-up must not full-redraw");
        let px = readback_rgba8(device, queue, &base3, extent);
        let top = px_at(&px, extent[0], 48, 44);
        let bot = px_at(&px, extent[0], 48, 52);
        assert!(u16::from(top[2]) > u16::from(top[0]) + 80, "high2: top half must be blue: {top:?}");
        assert!(u16::from(bot[0]) > u16::from(bot[2]) + 80, "high2: bottom half must retain red: {bot:?}");
    }

    let make_img_tex = |rgba: [u8; 4]| {
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("r3 img"), size: wgpu::Extent3d { width: 4, height: 4, depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb, usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let data: Vec<u8> = rgba.into_iter().cycle().take(4 * 4 * 4).collect();
        queue.write_texture(tex.as_image_copy(), &data, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(16), rows_per_image: Some(4) }, wgpu::Extent3d { width: 4, height: 4, depth_or_array_layers: 1 });
        tex.create_view(&Default::default())
    };
    let build_img = |img_y: f32, label: [f32; 4], dirty: Vec<Rect>, full: bool| {
        let mut transforms = TransformTree::new();
        let float_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(320.0, 360.0), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(16.0, 16.0, 160.0, 320.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
            fill: [0.22, 0.22, 0.25, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(32.0, 40.0, 48.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: label, border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::Image {
            rect: Rect::new(32.0, img_y, 48.0, 16.0), texture_id: 7, uv: [0.0, 0.0, 1.0, 1.0],
            radii: Radii::ZERO, tint: [1.0; 4], rotation: Default::default(), cutout: false,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(112.0, 112.0, 160.0, 144.0), radii: Radii::uniform(12.0), shape: ShapeKind::Squircle,
            tint: [0.3, 0.4, 0.7, 0.55], border_color: [0.0; 4], border_width: 0.0,
            mode: GlassMode::ElevatedBlur, contrast: None, transform: float_tx, clip: None, effect: EffectId::ROOT,
        });
        let mut tx = empty_tx(list, transforms);
        tx.dirty_rects = dirty;
        tx.full_redraw = full;
        tx
    };
    {
        let (mut driver, chrome) = make_driver_chrome();
        driver.renderer.register_texture(device, 7, &make_img_tex([30, 200, 40, 255]));
        let _ = render_slot(&mut driver, &chrome, &build_img(80.0, [0.85, 0.25, 0.25, 1.0], Vec::new(), true));
        let _ = render_slot(&mut driver, &chrome, &build_img(80.0, [0.85, 0.25, 0.25, 1.0], Vec::new(), false));
        driver.renderer.register_texture(device, 7, &make_img_tex([220, 200, 30, 255]));
        let (_, base) = render_slot(&mut driver, &chrome, &build_img(80.0, [0.2, 0.4, 0.95, 1.0], vec![Rect::new(32.0, 40.0, 48.0, 8.0), Rect::new(31.0, 79.0, 50.0, 18.0)], false));
        let px = readback_rgba8(device, queue, &base, extent);
        let bot = px_at(&px, extent[0], 48, 52);
        assert!(u16::from(bot[0]) > u16::from(bot[2]) + 80, "high3a: simultaneous image revision must not widen half-label over (48,52): {bot:?}");
    }
    {
        let (mut driver, chrome) = make_driver_chrome();
        driver.renderer.register_texture(device, 7, &make_img_tex([30, 200, 40, 255]));
        let _ = render_slot(&mut driver, &chrome, &build_img(240.0, [0.85, 0.25, 0.25, 1.0], Vec::new(), true));
        let _ = render_slot(&mut driver, &chrome, &build_img(240.0, [0.85, 0.25, 0.25, 1.0], Vec::new(), false));
        driver.renderer.register_texture(device, 7, &make_img_tex([220, 200, 30, 255]));
        let (_, base) = render_slot(&mut driver, &chrome, &build_img(240.0, [0.2, 0.4, 0.95, 1.0], Vec::new(), false));
        let px = readback_rgba8(device, queue, &base, extent);
        let top = px_at(&px, extent[0], 48, 44);
        assert!(u16::from(top[2]) > u16::from(top[0]) + 80, "high3b: empty dirty_rects with image revision must not lose blue label edit: {top:?}");
    }

    let build_punch = |label: [f32; 4], insert_mid: bool, dirty: Vec<Rect>, full: bool| {
        let mut transforms = TransformTree::new();
        let float_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(320.0, 360.0), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(16.0, 16.0, 160.0, 320.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
            fill: [0.22, 0.22, 0.25, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(32.0, 40.0, 48.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: label, border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(112.0, 112.0, 160.0, 144.0), radii: Radii::uniform(12.0), shape: ShapeKind::Squircle,
            tint: [0.3, 0.4, 0.7, 0.55], border_color: [0.0; 4], border_width: 0.0,
            mode: GlassMode::ElevatedBlur, contrast: None, transform: float_tx, clip: None, effect: EffectId::ROOT,
        });
        if insert_mid {
            list.push(DrawCmd::QuadSdf {
                rect: Rect::new(128.0, 128.0, 16.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
                fill: [0.9, 0.8, 0.2, 1.0], border_color: [0.0; 4], border_width: 0.0,
                transform: float_tx, clip: None, effect: EffectId::ROOT,
            });
        }
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(160.0, 160.0, 48.0, 48.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
            tint: [0.2, 0.2, 0.2, 0.5], border_color: [0.0; 4], border_width: 0.0,
            mode: GlassMode::CanvasBlur, contrast: None, transform: float_tx, clip: None, effect: EffectId::ROOT,
        });
        let mut tx = empty_tx(list, transforms);
        tx.dirty_rects = dirty;
        tx.full_redraw = full;
        tx
    };
    {
        let (mut driver, chrome) = make_driver_chrome();
        let _ = render_slot(&mut driver, &chrome, &build_punch([0.85, 0.25, 0.25, 1.0], false, Vec::new(), true));
        let _ = render_slot(&mut driver, &chrome, &build_punch([0.85, 0.25, 0.25, 1.0], false, Vec::new(), false));
        let (_, base) = render_slot(&mut driver, &chrome, &build_punch([0.2, 0.4, 0.95, 1.0], true, vec![Rect::new(32.0, 40.0, 48.0, 8.0), Rect::new(128.0, 128.0, 16.0, 16.0)], false));
        let px = readback_rgba8(device, queue, &base, extent);
        let bot = px_at(&px, extent[0], 48, 52);
        assert!(u16::from(bot[0]) > u16::from(bot[2]) + 80, "high4: renumbering elevated punch must preserve (48,52) red: {bot:?}");
    }
}

#[test]
fn recheck4_a_split_strip_dirty_rects_recolor_60_160() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let extent = [256u32, 256];
    let build = |polyline: bool, color: [f32; 4], with_split: bool, dirty: Vec<Rect>, full: bool| {
        let mut transforms = TransformTree::new();
        let scaled_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 3.0]);
        let float_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(256.0, 256.0), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(0.0, 0.0, 256.0, 256.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [0.1, 0.1, 0.12, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        if polyline {
            list.push(DrawCmd::Polyline {
                vertices: std::sync::Arc::from([ctk_scene::PolylineVertex::new([136.0, 52.0], 80.0, color)]),
                closed: false, transform: scaled_tx, clip: None, effect: EffectId::ROOT,
            });
        } else {
            list.push(DrawCmd::StrokeQuad {
                rect: Rect::new(136.0, 36.0, 32.0, 32.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
                color, width: 40.0, offset: 0.0, align: ctk_scene::StrokeAlign::Outside,
                transform: scaled_tx, clip: None, effect: EffectId::ROOT,
            });
        }
        if with_split {
            list.push(DrawCmd::GlassPanel {
                rect: Rect::new(160.0, 160.0, 80.0, 80.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
                tint: [0.3, 0.4, 0.7, 0.55], border_color: [0.0; 4], border_width: 0.0,
                mode: GlassMode::ElevatedBlur, contrast: None, transform: float_tx, clip: None, effect: EffectId::ROOT,
            });
        }
        let mut tx = empty_tx(list, transforms);
        tx.dirty_rects = dirty;
        tx.full_redraw = full;
        tx
    };
    let strips = vec![
        Rect::new(48.0, 16.0, 16.0, 240.0),
        Rect::new(64.0, 16.0, 176.0, 240.0),
        Rect::new(240.0, 16.0, 16.0, 240.0),
    ];
    for polyline in [false, true] {
        let mut rig = ComposedRig::new(&r, extent);
        let _ = rig.present_scene(&r, &build(polyline, [1.0; 4], true, Vec::new(), true), [0.0, 0.0, 0.0, 1.0], false);
        let _ = rig.present_scene(&r, &build(polyline, [1.0; 4], true, Vec::new(), false), [0.0, 0.0, 0.0, 1.0], false);
        let (_, px_blue) = rig.present_scene(&r, &build(polyline, [0.1, 0.2, 1.0, 1.0], false, strips.clone(), false), [0.0, 0.0, 0.0, 1.0], false);
        let p = px_at(&px_blue, extent[0], 60, 160);
        assert!(p[2] >= 230 && p[0] <= 40, "polyline={polyline}: three-strip transition dirty list must recolor (60,160) blue: {p:?}");
    }
}

#[test]
fn recheck4_b_surviving_label_and_requested_lower_half_on_panel_close() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let extent = [320u32, 360];

    let build_surviving = |with_panel: bool, dirty: Vec<Rect>, full: bool| {
        let mut transforms = TransformTree::new();
        let float_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(320.0, 360.0), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(0.0, 0.0, 320.0, 360.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [0.1, 0.1, 0.12, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        if with_panel {
            list.push(DrawCmd::GlassPanel {
                rect: Rect::new(160.0, 160.0, 80.0, 80.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
                tint: [0.3, 0.4, 0.7, 0.55], border_color: [0.0; 4], border_width: 0.0,
                mode: GlassMode::ElevatedBlur, contrast: None, transform: float_tx, clip: None, effect: EffectId::ROOT,
            });
        }
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(96.0, 176.0, 48.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [1.0, 1.0, 1.0, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        let mut tx = empty_tx(list, transforms);
        tx.dirty_rects = dirty;
        tx.full_redraw = full;
        tx
    };
    {
        let mut rig = ComposedRig::new(&r, extent);
        let _ = rig.present_scene(&r, &build_surviving(true, Vec::new(), true), [0.0, 0.0, 0.0, 1.0], false);
        let _ = rig.present_scene(&r, &build_surviving(true, Vec::new(), false), [0.0, 0.0, 0.0, 1.0], false);
        let (_, px) = rig.present_scene(&r, &build_surviving(false, vec![Rect::new(128.0, 128.0, 144.0, 144.0)], false), [0.0, 0.0, 0.0, 1.0], false);
        let p = px_at(&px, extent[0], 112, 184);
        assert!(p[0] >= 240 && p[1] >= 240 && p[2] >= 240, "B1: surviving root quad moving from elevated to base must render white at (112,184): {p:?}");
    }

    let build_half = |label: [f32; 4], with_panel: bool, dirty: Vec<Rect>, full: bool| {
        let mut transforms = TransformTree::new();
        let float_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(320.0, 360.0), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(16.0, 16.0, 160.0, 320.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
            fill: [0.22, 0.22, 0.25, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(32.0, 40.0, 48.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: label, border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        if with_panel {
            list.push(DrawCmd::GlassPanel {
                rect: Rect::new(112.0, 112.0, 160.0, 144.0), radii: Radii::uniform(12.0), shape: ShapeKind::Squircle,
                tint: [0.3, 0.4, 0.7, 0.55], border_color: [0.0; 4], border_width: 0.0,
                mode: GlassMode::ElevatedBlur, contrast: None, transform: float_tx, clip: None, effect: EffectId::ROOT,
            });
        }
        let mut tx = empty_tx(list, transforms);
        tx.dirty_rects = dirty;
        tx.full_redraw = full;
        tx
    };
    {
        let mut rig = ComposedRig::new(&r, extent);
        let _ = rig.present_scene(&r, &build_half([0.85, 0.25, 0.25, 1.0], true, Vec::new(), true), [0.0, 0.0, 0.0, 1.0], false);
        let _ = rig.present_scene(&r, &build_half([0.85, 0.25, 0.25, 1.0], true, Vec::new(), false), [0.0, 0.0, 0.0, 1.0], false);
        let _ = rig.present_scene(&r, &build_half([0.2, 0.4, 0.95, 1.0], true, vec![Rect::new(32.0, 40.0, 48.0, 8.0)], false), [0.0, 0.0, 0.0, 1.0], false);
        let (_, px) = rig.present_scene(
            &r,
            &build_half([0.2, 0.4, 0.95, 1.0], false, vec![Rect::new(32.0, 48.0, 48.0, 8.0), Rect::new(112.0, 112.0, 160.0, 144.0)], false),
            [0.0, 0.0, 0.0, 1.0],
            false,
        );
        let bot = px_at(&px, extent[0], 48, 52);
        assert!(u16::from(bot[2]) > u16::from(bot[0]) + 80, "B2: closing panel with requested lower-half dirty rect must turn (48,52) blue: {bot:?}");
    }
}

#[test]
fn recheck5_2a_surviving_label_persists_on_2_to_1_reused_split_index() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let device = r.device();
    let queue = r.queue();
    let extent = [640u32, 480];
    let format = CHROME_FORMAT;
    let base = [make_chrome_tex(device, extent, "2a base 0"), make_chrome_tex(device, extent, "2a base 1")];
    let elev0 = [make_chrome_tex(device, extent, "2a e0 0"), make_chrome_tex(device, extent, "2a e0 1")];
    let elev1 = [make_chrome_tex(device, extent, "2a e1 0"), make_chrome_tex(device, extent, "2a e1 1")];
    let bv = [base[0].create_view(&Default::default()), base[1].create_view(&Default::default())];
    let e0v = [elev0[0].create_view(&Default::default()), elev0[1].create_view(&Default::default())];
    let e1v = [elev1[0].create_view(&Default::default()), elev1[1].create_view(&Default::default())];
    let mut driver = CompositorDriver::new(
        device, queue, UiRenderer::new(device, queue, format, SurfaceColorSpace::Srgb, None),
    );

    let make = |with_qa: bool, dirty: Vec<Rect>, full: bool| {
        let mut transforms = TransformTree::new();
        let tx_a = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        let tx_b = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(extent[0] as f32, extent[1] as f32), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(0.0, 0.0, extent[0] as f32, extent[1] as f32), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [0.1, 0.1, 0.12, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        if with_qa {
            list.push(DrawCmd::QuadSdf {
                rect: Rect::new(320.0, 112.0, 16.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
                fill: [0.4, 0.4, 0.4, 1.0], border_color: [0.0; 4], border_width: 0.0,
                transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
            });
            list.push(DrawCmd::GlassPanel {
                rect: Rect::new(320.0, 144.0, 96.0, 80.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
                tint: [0.3, 0.4, 0.7, 0.55], border_color: [0.0; 4], border_width: 0.0,
                mode: GlassMode::ElevatedBlur, contrast: None, transform: tx_a, clip: None, effect: EffectId::ROOT,
            });
        }
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(32.0, 40.0, 48.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [1.0, 1.0, 1.0, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(352.0, 160.0, 96.0, 80.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
            tint: [0.5, 0.3, 0.6, 0.55], border_color: [0.0; 4], border_width: 0.0,
            mode: GlassMode::ElevatedBlur, contrast: None, transform: tx_b, clip: None, effect: EffectId::ROOT,
        });
        let mut tx = empty_tx(list, transforms);
        tx.dirty_rects = dirty;
        tx.full_redraw = full;
        tx
    };

    let s0 = make(true, Vec::new(), true);
    let s1 = make(true, Vec::new(), false);
    assert_eq!(classify_glass(&s0, extent).elevated.iter().map(|e| e.split_idx).collect::<Vec<_>>(), vec![2, 4]);
    let _ = driver.render_layers(device, queue, 0, &bv[0], &[e0v[0].clone(), e1v[0].clone()], 0b11, extent, 0, Some(&s0));
    let _ = driver.render_layers(device, queue, 1, &bv[1], &[e0v[1].clone(), e1v[1].clone()], 0b11, extent, 0, Some(&s1));

    let s2 = make(false, vec![Rect::new(288.0, 80.0, 160.0, 176.0)], false);
    assert_eq!(classify_glass(&s2, extent).elevated.iter().map(|e| e.split_idx).collect::<Vec<_>>(), vec![2]);
    let _ = driver.render_layers(device, queue, 0, &bv[0], &[e0v[0].clone()], 0, extent, 2, Some(&s2));

    let px_base = readback_rgba8(device, queue, &base[0], extent);
    let px = px_at(&px_base, extent[0], 48, 44);
    assert!(px[0] > 200 && px[1] > 200 && px[2] > 200, "2a: surviving label L moving to base on 2->1 must render white at (48,44): {px:?}");
}

#[test]
fn recheck5_2b_matching_base_honors_supplied_damage_on_1_to_2_and_2_to_1() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let device = r.device();
    let queue = r.queue();
    let extent = [320u32, 360];
    let format = CHROME_FORMAT;

    let make = |label: [f32; 4], panels: usize, dirty: Vec<Rect>, full: bool| {
        let mut transforms = TransformTree::new();
        let tx1 = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        let tx2 = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(extent[0] as f32, extent[1] as f32), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(0.0, 0.0, extent[0] as f32, extent[1] as f32), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [0.1, 0.1, 0.12, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(32.0, 40.0, 48.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: label, border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        if panels >= 1 {
            list.push(DrawCmd::GlassPanel {
                rect: Rect::new(112.0, 112.0, 160.0, 144.0), radii: Radii::uniform(12.0), shape: ShapeKind::Squircle,
                tint: [0.3, 0.4, 0.7, 0.55], border_color: [0.0; 4], border_width: 0.0,
                mode: GlassMode::ElevatedBlur, contrast: None, transform: tx1, clip: None, effect: EffectId::ROOT,
            });
        }
        if panels >= 2 {
            list.push(DrawCmd::GlassPanel {
                rect: Rect::new(160.0, 160.0, 80.0, 80.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
                tint: [0.5, 0.3, 0.6, 0.55], border_color: [0.0; 4], border_width: 0.0,
                mode: GlassMode::ElevatedBlur, contrast: None, transform: tx2, clip: None, effect: EffectId::ROOT,
            });
        }
        let mut tx = empty_tx(list, transforms);
        tx.dirty_rects = dirty;
        tx.full_redraw = full;
        tx
    };

    for (start_panels, end_panels) in [(1usize, 2usize), (2, 1)] {
        let base = [make_chrome_tex(device, extent, "2b base 0"), make_chrome_tex(device, extent, "2b base 1")];
        let elev0 = [make_chrome_tex(device, extent, "2b e0 0"), make_chrome_tex(device, extent, "2b e0 1")];
        let elev1 = [make_chrome_tex(device, extent, "2b e1 0"), make_chrome_tex(device, extent, "2b e1 1")];
        let bv = [base[0].create_view(&Default::default()), base[1].create_view(&Default::default())];
        let e0v = [elev0[0].create_view(&Default::default()), elev0[1].create_view(&Default::default())];
        let e1v = [elev1[0].create_view(&Default::default()), elev1[1].create_view(&Default::default())];
        let mut driver = CompositorDriver::new(
            device, queue, UiRenderer::new(device, queue, format, SurfaceColorSpace::Srgb, None),
        );
        let views = |slot: usize, count: usize| -> Vec<wgpu::TextureView> {
            match count {
                1 => vec![e0v[slot].clone()],
                2 => vec![e0v[slot].clone(), e1v[slot].clone()],
                _ => Vec::new(),
            }
        };
        let red = [0.9, 0.15, 0.15, 1.0];
        let blue = [0.15, 0.25, 0.9, 1.0];
        let fresh0 = (1u8 << start_panels) - 1;
        let _ = driver.render_layers(device, queue, 0, &bv[0], &views(0, start_panels), fresh0, extent, 0, Some(&make(red, start_panels, Vec::new(), true)));
        let _ = driver.render_layers(device, queue, 1, &bv[1], &views(1, start_panels), fresh0, extent, 0, Some(&make(red, start_panels, Vec::new(), false)));
        let _ = driver.render_layers(device, queue, 0, &bv[0], &views(0, start_panels), 0, extent, 2, Some(&make(blue, start_panels, vec![Rect::new(32.0, 40.0, 48.0, 8.0)], false)));
        let next_fresh = if end_panels > start_panels { 1u8 << 1 } else { 0 };
        let _ = driver.render_layers(
            device, queue, 1, &bv[1], &views(1, end_panels), next_fresh, extent, 2,
            Some(&make(blue, end_panels, vec![Rect::new(160.0, 160.0, 80.0, 80.0), Rect::new(32.0, 48.0, 48.0, 8.0)], false)),
        );
        let px_base = readback_rgba8(device, queue, &base[1], extent);
        let px = px_at(&px_base, extent[0], 48, 52);
        assert!(
            u16::from(px[2]) > u16::from(px[0]) + 80,
            "2b ({start_panels}->{end_panels}): matching base must honor supplied lower-half damage at (48,52): {px:?}"
        );
    }
}

#[test]
fn recheck5_2c_missing_supplied_damage_falls_back_to_full_on_close_with_clip_and_open() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let device = r.device();
    let queue = r.queue();
    let extent = [320u32, 360];
    let format = CHROME_FORMAT;
    let red = [0.9, 0.15, 0.15, 1.0];
    let blue = [0.15, 0.25, 0.9, 1.0];

    let make = |label: [f32; 4], with_panel: bool, with_clip: bool, full: bool| {
        let mut transforms = TransformTree::new();
        let tx1 = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        transforms.resolve();
        let mut clips = ClipTree::new();
        let panel_clip = with_clip.then(|| clips.push(ctk_scene::ClipNode {
            parent: None, rect: Rect::new(112.0, 112.0, 160.0, 144.0), radii: Radii::ZERO, shape: ShapeKind::Squircle, transform: TransformId::ROOT,
        }));
        let mut list = DisplayList::new(Size::new(extent[0] as f32, extent[1] as f32), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(0.0, 0.0, extent[0] as f32, extent[1] as f32), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [0.1, 0.1, 0.12, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(32.0, 40.0, 48.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: label, border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        if with_panel {
            list.push(DrawCmd::GlassPanel {
                rect: Rect::new(112.0, 112.0, 160.0, 144.0), radii: Radii::uniform(12.0), shape: ShapeKind::Squircle,
                tint: [0.3, 0.4, 0.7, 0.55], border_color: [0.0; 4], border_width: 0.0,
                mode: GlassMode::ElevatedBlur, contrast: None, transform: tx1, clip: panel_clip, effect: EffectId::ROOT,
            });
        }
        let mut tx = SceneTransaction { clips, ..empty_tx(list, transforms) };
        tx.full_redraw = full;
        tx
    };

    {
        let base = [make_chrome_tex(device, extent, "2c close b0"), make_chrome_tex(device, extent, "2c close b1")];
        let elev = [make_chrome_tex(device, extent, "2c close e0"), make_chrome_tex(device, extent, "2c close e1")];
        let bv = [base[0].create_view(&Default::default()), base[1].create_view(&Default::default())];
        let ev = [elev[0].create_view(&Default::default()), elev[1].create_view(&Default::default())];
        let mut driver = CompositorDriver::new(
            device, queue, UiRenderer::new(device, queue, format, SurfaceColorSpace::Srgb, None),
        );
        let _ = driver.render_layers(device, queue, 0, &bv[0], &[ev[0].clone()], 1, extent, 0, Some(&make(red, true, true, true)));
        let _ = driver.render_layers(device, queue, 1, &bv[1], &[ev[1].clone()], 1, extent, 0, Some(&make(red, true, true, false)));
        let _ = driver.render_layers(device, queue, 0, &bv[0], &[], 0, extent, 2, Some(&make(blue, false, false, false)));
        let px = px_at(&readback_rgba8(device, queue, &base[0], extent), extent[0], 48, 52);
        assert!(u16::from(px[2]) > u16::from(px[0]) + 80, "2c close: diff_clips must not suppress empty-supplied fallback at (48,52): {px:?}");
    }

    {
        let base = [make_chrome_tex(device, extent, "2c open b0"), make_chrome_tex(device, extent, "2c open b1")];
        let elev = [make_chrome_tex(device, extent, "2c open e0"), make_chrome_tex(device, extent, "2c open e1")];
        let bv = [base[0].create_view(&Default::default()), base[1].create_view(&Default::default())];
        let ev = [elev[0].create_view(&Default::default()), elev[1].create_view(&Default::default())];
        let mut driver = CompositorDriver::new(
            device, queue, UiRenderer::new(device, queue, format, SurfaceColorSpace::Srgb, None),
        );
        let _ = driver.render_layers(device, queue, 0, &bv[0], &[], 0, extent, 0, Some(&make(red, false, false, true)));
        let _ = driver.render_layers(device, queue, 1, &bv[1], &[], 0, extent, 0, Some(&make(red, false, false, false)));
        let _ = driver.render_layers(device, queue, 0, &bv[0], &[], 0, extent, 2, Some(&make(red, false, false, false)));
        let _ = driver.render_layers(device, queue, 1, &bv[1], &[ev[1].clone()], 1, extent, 2, Some(&make(blue, true, false, false)));
        let px = px_at(&readback_rgba8(device, queue, &base[1], extent), extent[0], 48, 52);
        assert!(u16::from(px[2]) > u16::from(px[0]) + 80, "2c open: elevated coverage must not suppress empty-supplied fallback at (48,52): {px:?}");
    }
}

#[test]
fn recheck5_2d_full_base_redraw_on_transition_carries_to_next_slot() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let device = r.device();
    let queue = r.queue();
    let extent = [320u32, 360];
    let format = CHROME_FORMAT;
    let red = [0.9, 0.15, 0.15, 1.0];
    let blue = [0.15, 0.25, 0.9, 1.0];
    let panel_rect = Rect::new(112.0, 112.0, 160.0, 144.0);

    let make = |label: [f32; 4], with_panel: bool, dirty: Vec<Rect>, full: bool| {
        let mut transforms = TransformTree::new();
        let tx1 = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(extent[0] as f32, extent[1] as f32), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(0.0, 0.0, extent[0] as f32, extent[1] as f32), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [0.1, 0.1, 0.12, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(32.0, 40.0, 48.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: label, border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        if with_panel {
            list.push(DrawCmd::GlassPanel {
                rect: panel_rect, radii: Radii::uniform(12.0), shape: ShapeKind::Squircle,
                tint: [0.3, 0.4, 0.7, 0.55], border_color: [0.0; 4], border_width: 0.0,
                mode: GlassMode::ElevatedBlur, contrast: None, transform: tx1, clip: None, effect: EffectId::ROOT,
            });
        }
        let mut tx = empty_tx(list, transforms);
        tx.dirty_rects = dirty;
        tx.full_redraw = full;
        tx
    };

    {
        let base = [make_chrome_tex(device, extent, "2d1 b0"), make_chrome_tex(device, extent, "2d1 b1")];
        let elev = [make_chrome_tex(device, extent, "2d1 e0"), make_chrome_tex(device, extent, "2d1 e1")];
        let bv = [base[0].create_view(&Default::default()), base[1].create_view(&Default::default())];
        let ev = [elev[0].create_view(&Default::default()), elev[1].create_view(&Default::default())];
        let mut driver = CompositorDriver::new(
            device, queue, UiRenderer::new(device, queue, format, SurfaceColorSpace::Srgb, None),
        );
        let _ = driver.render_layers(device, queue, 0, &bv[0], &[], 0, extent, 0, Some(&make(red, false, Vec::new(), true)));
        let o1 = driver.render_layers(
            device, queue, 1, &bv[1], &[ev[1].clone()], 1, extent, 0,
            Some(&make(blue, true, vec![Rect::new(32.0, 40.0, 48.0, 8.0), panel_rect], false)),
        );
        assert!(o1.base_damage.contains(&PixelRect::full(extent)), "2d-1: cold open must publish full base_damage");
        let _ = driver.render_layers(device, queue, 0, &bv[0], &[ev[0].clone()], 1, extent, 2, Some(&make(blue, true, Vec::new(), false)));
        let px = px_at(&readback_rgba8(device, queue, &base[0], extent), extent[0], 48, 52);
        assert!(u16::from(px[2]) > u16::from(px[0]) + 80, "2d-1: slot 0 must inherit cold open full redraw at (48,52): {px:?}");
    }

    {
        let base = [make_chrome_tex(device, extent, "2d2 b0"), make_chrome_tex(device, extent, "2d2 b1")];
        let elev = [make_chrome_tex(device, extent, "2d2 e0"), make_chrome_tex(device, extent, "2d2 e1")];
        let bv = [base[0].create_view(&Default::default()), base[1].create_view(&Default::default())];
        let ev = [elev[0].create_view(&Default::default()), elev[1].create_view(&Default::default())];
        let mut driver = CompositorDriver::new(
            device, queue, UiRenderer::new(device, queue, format, SurfaceColorSpace::Srgb, None),
        );
        let _ = driver.render_layers(device, queue, 0, &bv[0], &[ev[0].clone()], 1, extent, 0, Some(&make(red, true, Vec::new(), true)));
        let _ = driver.render_layers(device, queue, 1, &bv[1], &[ev[1].clone()], 1, extent, 0, Some(&make(red, true, Vec::new(), false)));
        let _ = driver.render_layers(device, queue, 0, &bv[0], &[ev[0].clone()], 0, extent, 2, Some(&make(blue, true, vec![Rect::new(32.0, 40.0, 48.0, 8.0)], false)));
        let o3 = driver.render_layers(device, queue, 1, &bv[1], &[], 0, extent, 0, Some(&make(blue, false, vec![panel_rect], false)));
        assert!(o3.base_damage.contains(&PixelRect::full(extent)), "2d-2: age-0 matching close must publish full base_damage");
        let _ = driver.render_layers(device, queue, 0, &bv[0], &[], 0, extent, 2, Some(&make(blue, false, vec![Rect::new(224.0, 224.0, 16.0, 16.0)], false)));
        let px = px_at(&readback_rgba8(device, queue, &base[0], extent), extent[0], 48, 52);
        assert!(u16::from(px[2]) > u16::from(px[0]) + 80, "2d-2: slot 0 must stay blue after age-0 matching close at (48,52): {px:?}");
    }

    {
        let base = [make_chrome_tex(device, extent, "2d3 b0"), make_chrome_tex(device, extent, "2d3 b1")];
        let elev = [make_chrome_tex(device, extent, "2d3 e0"), make_chrome_tex(device, extent, "2d3 e1")];
        let bv = [base[0].create_view(&Default::default()), base[1].create_view(&Default::default())];
        let ev = [elev[0].create_view(&Default::default()), elev[1].create_view(&Default::default())];
        let mut driver = CompositorDriver::new(
            device, queue, UiRenderer::new(device, queue, format, SurfaceColorSpace::Srgb, None),
        );
        let _ = driver.render_layers(device, queue, 0, &bv[0], &[ev[0].clone()], 1, extent, 0, Some(&make(red, true, Vec::new(), true)));
        let _ = driver.render_layers(device, queue, 1, &bv[1], &[ev[1].clone()], 1, extent, 0, Some(&make(red, true, Vec::new(), false)));
        let _ = driver.render_layers(device, queue, 0, &bv[0], &[ev[0].clone()], 0, extent, 2, Some(&make(blue, true, vec![Rect::new(0.0, 0.0, 320.0, 48.0)], false)));
        let o3 = driver.render_layers(device, queue, 1, &bv[1], &[], 0, extent, 2, Some(&make(blue, false, vec![Rect::new(0.0, 112.0, 320.0, 240.0)], false)));
        assert!(o3.base_damage.contains(&PixelRect::full(extent)), "2d-3: threshold-full warm close must publish full base_damage");
        let _ = driver.render_layers(device, queue, 0, &bv[0], &[], 0, extent, 2, Some(&make(blue, false, vec![Rect::new(224.0, 224.0, 16.0, 16.0)], false)));
        let px = px_at(&readback_rgba8(device, queue, &base[0], extent), extent[0], 48, 52);
        assert!(u16::from(px[2]) > u16::from(px[0]) + 80, "2d-3: slot 0 must stay blue after threshold-full warm close at (48,52): {px:?}");
    }
}

#[test]
fn recheck5_2e_reopening_elevated_layer_clears_old_outside_stroke_ink() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let device = r.device();
    let queue = r.queue();
    let extent = [320u32, 360];
    let format = CHROME_FORMAT;

    let make = |with_lower: bool, with_stroke: bool, with_upper: bool, dirty: Vec<Rect>, full: bool| {
        let mut transforms = TransformTree::new();
        let tx_lower = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        let tx_stroke = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 5.0]);
        let tx_upper = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(extent[0] as f32, extent[1] as f32), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(0.0, 0.0, extent[0] as f32, extent[1] as f32), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [0.1, 0.1, 0.12, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        if with_lower {
            list.push(DrawCmd::GlassPanel {
                rect: Rect::new(160.0, 160.0, 80.0, 80.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
                tint: [0.3, 0.4, 0.7, 0.55], border_color: [0.0; 4], border_width: 0.0,
                mode: GlassMode::ElevatedBlur, contrast: None, transform: tx_lower, clip: None, effect: EffectId::ROOT,
            });
        }
        if with_stroke {
            list.push(DrawCmd::StrokeQuad {
                rect: Rect::new(208.0, 16.0, 16.0, 32.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
                color: [1.0, 1.0, 1.0, 1.0], width: 48.0, offset: 0.0, align: ctk_scene::StrokeAlign::Outside,
                transform: tx_stroke, clip: None, effect: EffectId::ROOT,
            });
        }
        if with_upper {
            list.push(DrawCmd::GlassPanel {
                rect: Rect::new(32.0, 80.0, 176.0, 160.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
                tint: [0.5, 0.3, 0.6, 0.55], border_color: [0.0; 4], border_width: 0.0,
                mode: GlassMode::ElevatedBlur, contrast: None, transform: tx_upper, clip: None, effect: EffectId::ROOT,
            });
        }
        let mut tx = empty_tx(list, transforms);
        tx.dirty_rects = dirty;
        tx.full_redraw = full;
        tx
    };

    for age_zero_reuse in [false, true] {
        let base = [make_chrome_tex(device, extent, "2e b0"), make_chrome_tex(device, extent, "2e b1")];
        let elev0 = [make_chrome_tex(device, extent, "2e e0 0"), make_chrome_tex(device, extent, "2e e0 1")];
        let elev1 = [make_chrome_tex(device, extent, "2e e1 0"), make_chrome_tex(device, extent, "2e e1 1")];
        let bv = [base[0].create_view(&Default::default()), base[1].create_view(&Default::default())];
        let e0v = [elev0[0].create_view(&Default::default()), elev0[1].create_view(&Default::default())];
        let e1v = [elev1[0].create_view(&Default::default()), elev1[1].create_view(&Default::default())];
        let mut driver = CompositorDriver::new(
            device, queue, UiRenderer::new(device, queue, format, SurfaceColorSpace::Srgb, None),
        );
        let _ = driver.render_layers(device, queue, 0, &bv[0], &[e0v[0].clone()], 1, extent, 0, Some(&make(true, true, false, Vec::new(), true)));
        let _ = driver.render_layers(device, queue, 1, &bv[1], &[e0v[1].clone()], 1, extent, 0, Some(&make(true, true, false, Vec::new(), false)));
        let warm_px = px_at(&readback_rgba8(device, queue, &elev0[1], extent), extent[0], 96, 160);
        assert!(warm_px[0] > 200 && warm_px[3] > 200, "2e setup: outside stroke must paint white at (96,160): {warm_px:?}");

        let target_slot = if age_zero_reuse {
            let _ = driver.render_layers(
                device, queue, 0, &bv[0], &[e0v[0].clone(), e1v[0].clone()], 0b10, extent, 0,
                Some(&make(true, false, true, vec![Rect::new(32.0, 80.0, 208.0, 160.0)], false)),
            );
            0usize
        } else {
            let _ = driver.render_layers(device, queue, 0, &bv[0], &[], 0, extent, 2, Some(&make(false, false, false, Vec::new(), true)));
            let _ = driver.render_layers(
                device, queue, 1, &bv[1], &[e0v[1].clone(), e1v[1].clone()], 0b10, extent, 2,
                Some(&make(true, false, true, vec![Rect::new(32.0, 80.0, 208.0, 160.0)], false)),
            );
            1usize
        };
        let px = px_at(&readback_rgba8(device, queue, &elev0[target_slot], extent), extent[0], 96, 160);
        assert_eq!(px, [0, 0, 0, 0], "2e (age_zero_reuse={age_zero_reuse}): reactivated lower elevated texture must clear (96,160) transparent: {px:?}");
    }
}

#[test]
fn recheck6_closing_floating_panel_preserves_stationary_concave_glass_punch_alpha() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let device = r.device();
    let queue = r.queue();
    let extent = [512u32, 512];

    let build_scene = |with_float: bool, dirty: Vec<Rect>, full: bool| {
        let mut transforms = TransformTree::new();
        let float_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(512.0, 512.0), 1.0);
        list.push(DrawCmd::ShadowSdf {
            rect: Rect::new(338.0, 248.0, 16.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            color: [0.0, 0.0, 0.0, 0.5], offset: [0.0, 0.0], blur_radius: 0.0, spread: 2.0, cutout: None,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(168.0, 248.0, 16.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [0.8, 0.2, 0.2, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(160.0, 160.0, 192.0, 192.0), radii: Radii([-16.0, 16.0, 16.0, -16.0]), shape: ShapeKind::Squircle,
            tint: [0.2, 0.2, 0.2, 0.5], border_color: [0.0; 4], border_width: 0.0,
            mode: GlassMode::CanvasBlur, contrast: None, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        if with_float {
            list.push(DrawCmd::GlassPanel {
                rect: Rect::new(300.0, 320.0, 140.0, 140.0), radii: Radii::uniform(12.0), shape: ShapeKind::Squircle,
                tint: [0.3, 0.4, 0.7, 0.55], border_color: [0.0; 4], border_width: 0.0,
                mode: GlassMode::ElevatedBlur, contrast: None, transform: float_tx, clip: None, effect: EffectId::ROOT,
            });
        }
        let mut tx = empty_tx(list, transforms);
        tx.dirty_rects = dirty;
        tx.full_redraw = full;
        tx
    };

    let base = [make_chrome_tex(device, extent, "r6 punch b0"), make_chrome_tex(device, extent, "r6 punch b1")];
    let elev = [make_chrome_tex(device, extent, "r6 punch e0"), make_chrome_tex(device, extent, "r6 punch e1")];
    let bv = [base[0].create_view(&Default::default()), base[1].create_view(&Default::default())];
    let ev = [elev[0].create_view(&Default::default()), elev[1].create_view(&Default::default())];
    let mut driver = CompositorDriver::new(
        device, queue, UiRenderer::new(device, queue, CHROME_FORMAT, SurfaceColorSpace::Srgb, None),
    );
    let _ = driver.render_layers(device, queue, 0, &bv[0], &[ev[0].clone()], 1, extent, 0, Some(&build_scene(true, Vec::new(), true)));
    let _ = driver.render_layers(device, queue, 1, &bv[1], &[ev[1].clone()], 1, extent, 0, Some(&build_scene(true, Vec::new(), false)));
    let _ = driver.render_layers(device, queue, 0, &bv[0], &[], 0, extent, 2, Some(&build_scene(false, vec![Rect::new(300.0, 320.0, 140.0, 140.0)], false)));

    let mut clean_driver = CompositorDriver::new(
        device, queue, UiRenderer::new(device, queue, CHROME_FORMAT, SurfaceColorSpace::Srgb, None),
    );
    let clean_base = make_chrome_tex(device, extent, "r6 punch clean");
    let cbv = clean_base.create_view(&Default::default());
    clean_driver.render_layers(device, queue, 0, &cbv, &[], 0, extent, 0, Some(&build_scene(false, Vec::new(), true)));

    let inc_probe = px_at(&readback_rgba8(device, queue, &base[0], extent), extent[0], 336, 256);
    let clean_probe = px_at(&readback_rgba8(device, queue, &clean_base, extent), extent[0], 336, 256);
    assert!(clean_probe[3] <= 136, "clean full close must clear shadow under concave punch (~128): {clean_probe:?}");
    assert!(
        inc_probe[3].abs_diff(clean_probe[3]) <= 4,
        "recheck6 punch: closing floating panel must keep concave punch alpha matching clean ({clean_probe:?}), got {inc_probe:?}"
    );
}

#[test]
fn recheck6_scaled_stroke_clears_on_1_to_2_at_age_two() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let device = r.device();
    let queue = r.queue();
    let extent = [320u32, 360];
    let format = CHROME_FORMAT;

    let make = |with_lower: bool, with_stroke: bool, with_upper: bool, dirty: Vec<Rect>, full: bool| {
        let mut transforms = TransformTree::new();
        let tx_lower = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        let tx_stroke = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 5.0]);
        let tx_upper = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(extent[0] as f32, extent[1] as f32), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(0.0, 0.0, extent[0] as f32, extent[1] as f32), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [0.1, 0.1, 0.12, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        if with_lower {
            list.push(DrawCmd::GlassPanel {
                rect: Rect::new(160.0, 160.0, 80.0, 80.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
                tint: [0.3, 0.4, 0.7, 0.55], border_color: [0.0; 4], border_width: 0.0,
                mode: GlassMode::ElevatedBlur, contrast: None, transform: tx_lower, clip: None, effect: EffectId::ROOT,
            });
        }
        if with_stroke {
            list.push(DrawCmd::StrokeQuad {
                rect: Rect::new(208.0, 16.0, 16.0, 32.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
                color: [1.0, 1.0, 1.0, 1.0], width: 48.0, offset: 0.0, align: ctk_scene::StrokeAlign::Outside,
                transform: tx_stroke, clip: None, effect: EffectId::ROOT,
            });
        }
        if with_upper {
            list.push(DrawCmd::GlassPanel {
                rect: Rect::new(32.0, 80.0, 176.0, 160.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
                tint: [0.5, 0.3, 0.6, 0.55], border_color: [0.0; 4], border_width: 0.0,
                mode: GlassMode::ElevatedBlur, contrast: None, transform: tx_upper, clip: None, effect: EffectId::ROOT,
            });
        }
        let mut tx = empty_tx(list, transforms);
        tx.dirty_rects = dirty;
        tx.full_redraw = full;
        tx
    };

    let base = [make_chrome_tex(device, extent, "r6 s1 b0"), make_chrome_tex(device, extent, "r6 s1 b1")];
    let elev0 = [make_chrome_tex(device, extent, "r6 s1 e0 0"), make_chrome_tex(device, extent, "r6 s1 e0 1")];
    let elev1 = [make_chrome_tex(device, extent, "r6 s1 e1 0"), make_chrome_tex(device, extent, "r6 s1 e1 1")];
    let bv = [base[0].create_view(&Default::default()), base[1].create_view(&Default::default())];
    let e0v = [elev0[0].create_view(&Default::default()), elev0[1].create_view(&Default::default())];
    let e1v = [elev1[0].create_view(&Default::default()), elev1[1].create_view(&Default::default())];
    let mut driver = CompositorDriver::new(
        device, queue, UiRenderer::new(device, queue, format, SurfaceColorSpace::Srgb, None),
    );
    let _ = driver.render_layers(device, queue, 0, &bv[0], &[e0v[0].clone()], 1, extent, 0, Some(&make(true, true, false, Vec::new(), true)));
    let _ = driver.render_layers(device, queue, 1, &bv[1], &[e0v[1].clone()], 1, extent, 0, Some(&make(true, true, false, Vec::new(), false)));
    let _ = driver.render_layers(
        device, queue, 0, &bv[0], &[e0v[0].clone(), e1v[0].clone()], 0b10, extent, 2,
        Some(&make(true, false, true, vec![Rect::new(32.0, 80.0, 208.0, 160.0)], false)),
    );
    let px = px_at(&readback_rgba8(device, queue, &elev0[0], extent), extent[0], 96, 160);
    assert_eq!(px, [0, 0, 0, 0], "recheck6 stroke 1->2 at age 2 must clear (96,160) transparent: {px:?}");
}

#[test]
fn recheck6_scaled_stroke_transfers_to_base_on_close() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let device = r.device();
    let queue = r.queue();
    let extent = [320u32, 360];
    let format = CHROME_FORMAT;

    let make = |with_lower: bool, with_stroke: bool, dirty: Vec<Rect>, full: bool| {
        let mut transforms = TransformTree::new();
        let tx_lower = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        let tx_stroke = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 5.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(extent[0] as f32, extent[1] as f32), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(0.0, 0.0, extent[0] as f32, extent[1] as f32), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [0.1, 0.1, 0.12, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        if with_lower {
            list.push(DrawCmd::GlassPanel {
                rect: Rect::new(160.0, 160.0, 80.0, 80.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
                tint: [0.3, 0.4, 0.7, 0.55], border_color: [0.0; 4], border_width: 0.0,
                mode: GlassMode::ElevatedBlur, contrast: None, transform: tx_lower, clip: None, effect: EffectId::ROOT,
            });
        }
        if with_stroke {
            list.push(DrawCmd::StrokeQuad {
                rect: Rect::new(208.0, 16.0, 16.0, 32.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
                color: [1.0, 1.0, 1.0, 1.0], width: 48.0, offset: 0.0, align: ctk_scene::StrokeAlign::Outside,
                transform: tx_stroke, clip: None, effect: EffectId::ROOT,
            });
        }
        let mut tx = empty_tx(list, transforms);
        tx.dirty_rects = dirty;
        tx.full_redraw = full;
        tx
    };

    let base = [make_chrome_tex(device, extent, "r6 s2 b0"), make_chrome_tex(device, extent, "r6 s2 b1")];
    let elev0 = [make_chrome_tex(device, extent, "r6 s2 e0 0"), make_chrome_tex(device, extent, "r6 s2 e0 1")];
    let bv = [base[0].create_view(&Default::default()), base[1].create_view(&Default::default())];
    let e0v = [elev0[0].create_view(&Default::default()), elev0[1].create_view(&Default::default())];
    let mut driver = CompositorDriver::new(
        device, queue, UiRenderer::new(device, queue, format, SurfaceColorSpace::Srgb, None),
    );
    let _ = driver.render_layers(device, queue, 0, &bv[0], &[e0v[0].clone()], 1, extent, 0, Some(&make(true, true, Vec::new(), true)));
    let _ = driver.render_layers(device, queue, 1, &bv[1], &[e0v[1].clone()], 1, extent, 0, Some(&make(true, true, Vec::new(), false)));
    let _ = driver.render_layers(
        device, queue, 0, &bv[0], &[], 0, extent, 2,
        Some(&make(false, true, vec![Rect::new(160.0, 160.0, 80.0, 80.0)], false)),
    );
    let px = px_at(&readback_rgba8(device, queue, &base[0], extent), extent[0], 96, 160);
    assert!(px[0] > 200 && px[1] > 200 && px[2] > 200, "recheck6 stroke 1->0 close must draw transferred stroke white at (96,160): {px:?}");
}

#[test]
fn recheck7_hiding_covered_quad_restores_opposite_shadow_under_concave_glass() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let device = r.device();
    let queue = r.queue();
    let extent = [512u32, 512];

    let build_scene = |quad_alpha: f32, cover_rgb: [f32; 3], dirty: Vec<Rect>, full: bool| {
        let mut transforms = TransformTree::new();
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(512.0, 512.0), 1.0);
        list.push(DrawCmd::ShadowSdf {
            rect: Rect::new(338.0, 248.0, 16.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            color: [0.0, 0.0, 0.0, 0.5], offset: [0.0, 0.0], blur_radius: 0.0, spread: 2.0, cutout: None,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(168.0, 248.0, 16.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [0.8, 0.2, 0.2, quad_alpha], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(160.0, 160.0, 192.0, 192.0), radii: Radii([-16.0, 16.0, 16.0, -16.0]), shape: ShapeKind::Squircle,
            tint: [0.2, 0.2, 0.2, 0.5], border_color: [0.0; 4], border_width: 0.0,
            mode: GlassMode::CanvasBlur, contrast: None, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(160.0, 240.0, 32.0, 32.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [cover_rgb[0], cover_rgb[1], cover_rgb[2], 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        let mut tx = empty_tx(list, transforms);
        tx.dirty_rects = dirty;
        tx.full_redraw = full;
        tx
    };

    let base = [make_chrome_tex(device, extent, "r7 cov b0"), make_chrome_tex(device, extent, "r7 cov b1")];
    let bv = [base[0].create_view(&Default::default()), base[1].create_view(&Default::default())];
    let mut driver = CompositorDriver::new(
        device, queue, UiRenderer::new(device, queue, CHROME_FORMAT, SurfaceColorSpace::Srgb, None),
    );
    let _ = driver.render_layers(device, queue, 0, &bv[0], &[], 0, extent, 0, Some(&build_scene(1.0, [0.3, 0.3, 0.3], Vec::new(), true)));
    let _ = driver.render_layers(device, queue, 1, &bv[1], &[], 0, extent, 0, Some(&build_scene(1.0, [0.3, 0.3, 0.3], Vec::new(), false)));
    let _ = driver.render_layers(device, queue, 0, &bv[0], &[], 0, extent, 2, Some(&build_scene(1.0, [0.2, 0.6, 0.2], vec![Rect::new(160.0, 240.0, 32.0, 32.0)], false)));
    let _ = driver.render_layers(device, queue, 1, &bv[1], &[], 0, extent, 2, Some(&build_scene(0.0, [0.2, 0.6, 0.2], vec![Rect::new(168.0, 248.0, 16.0, 16.0)], false)));

    let clean_base = make_chrome_tex(device, extent, "r7 cov clean");
    let cbv = clean_base.create_view(&Default::default());
    let mut clean_driver = CompositorDriver::new(
        device, queue, UiRenderer::new(device, queue, CHROME_FORMAT, SurfaceColorSpace::Srgb, None),
    );
    let _ = clean_driver.render_layers(device, queue, 0, &cbv, &[], 0, extent, 0, Some(&build_scene(0.0, [0.2, 0.6, 0.2], Vec::new(), true)));

    let inc_probe = px_at(&readback_rgba8(device, queue, &base[1], extent), extent[0], 336, 256);
    let clean_probe = px_at(&readback_rgba8(device, queue, &clean_base, extent), extent[0], 336, 256);
    assert!(clean_probe[3] >= 185, "clean final draw must keep shadow+tint (~191): {clean_probe:?}");
    assert!(
        inc_probe[3].abs_diff(clean_probe[3]) <= 4,
        "recheck7 covered quad: hiding punch must restore shadow at (336,256) matching clean ({clean_probe:?}), got {inc_probe:?}"
    );
}

#[test]
fn recheck8_losing_one_of_two_overlapping_glass_arc_punches_restores_shadow() {
    use ctk_scene::StrokeAlign;

    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let device = r.device();
    let queue = r.queue();
    let extent = [512u32, 512];

    let build_scene = |quad_alpha: f32, top_rgb: [f32; 3], dirty: Vec<Rect>, full: bool| {
        let mut transforms = TransformTree::new();
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(512.0, 512.0), 1.0);
        list.push(DrawCmd::ShadowSdf {
            rect: Rect::new(170.0, 248.0, 16.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            color: [0.0, 0.0, 0.0, 0.5], offset: [0.0, 0.0], blur_radius: 0.0, spread: 2.0, cutout: None,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(168.0, 216.0, 16.0, 8.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [top_rgb[0], top_rgb[1], top_rgb[2], quad_alpha], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(168.0, 288.0, 16.0, 8.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [0.8, 0.2, 0.2, quad_alpha], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::GlassArc {
            center: [256.0, 256.0], radius: 88.0, thickness: 16.0,
            start_angle: 0.0, sweep_angle: std::f32::consts::TAU, round_caps: false, align: StrokeAlign::Center,
            tint: [0.2, 0.2, 0.2, 0.5], contrast: None, mode: GlassMode::CanvasBlur,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::GlassArc {
            center: [256.0, 256.0], radius: 88.0, thickness: 16.0,
            start_angle: -std::f32::consts::FRAC_PI_2, sweep_angle: std::f32::consts::PI, round_caps: false, align: StrokeAlign::Center,
            tint: [0.2, 0.2, 0.2, 0.5], contrast: None, mode: GlassMode::CanvasBlur,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        let mut tx = empty_tx(list, transforms);
        tx.dirty_rects = dirty;
        tx.full_redraw = full;
        tx
    };

    let base = [make_chrome_tex(device, extent, "r8 arc b0"), make_chrome_tex(device, extent, "r8 arc b1")];
    let bv = [base[0].create_view(&Default::default()), base[1].create_view(&Default::default())];
    let mut driver = CompositorDriver::new(
        device, queue, UiRenderer::new(device, queue, CHROME_FORMAT, SurfaceColorSpace::Srgb, None),
    );
    let _ = driver.render_layers(device, queue, 0, &bv[0], &[], 0, extent, 0, Some(&build_scene(1.0, [0.8, 0.2, 0.2], Vec::new(), true)));
    let _ = driver.render_layers(device, queue, 1, &bv[1], &[], 0, extent, 0, Some(&build_scene(1.0, [0.8, 0.2, 0.2], Vec::new(), false)));
    let _ = driver.render_layers(device, queue, 0, &bv[0], &[], 0, extent, 2, Some(&build_scene(1.0, [0.2, 0.7, 0.2], vec![Rect::new(168.0, 216.0, 16.0, 8.0)], false)));
    let _ = driver.render_layers(
        device, queue, 1, &bv[1], &[], 0, extent, 2,
        Some(&build_scene(0.0, [0.2, 0.7, 0.2], vec![Rect::new(168.0, 216.0, 16.0, 8.0), Rect::new(168.0, 288.0, 16.0, 8.0)], false)),
    );

    let clean_base = make_chrome_tex(device, extent, "r8 arc clean");
    let cbv = clean_base.create_view(&Default::default());
    let mut clean_driver = CompositorDriver::new(
        device, queue, UiRenderer::new(device, queue, CHROME_FORMAT, SurfaceColorSpace::Srgb, None),
    );
    let _ = clean_driver.render_layers(device, queue, 0, &cbv, &[], 0, extent, 0, Some(&build_scene(0.0, [0.2, 0.7, 0.2], Vec::new(), true)));

    let inc_probe = px_at(&readback_rgba8(device, queue, &base[1], extent), extent[0], 168, 256);
    let clean_probe = px_at(&readback_rgba8(device, queue, &clean_base, extent), extent[0], 168, 256);
    assert!(clean_probe[3] >= 185, "clean final draw must keep shadow+tint (~191): {clean_probe:?}");
    assert!(
        inc_probe[3].abs_diff(clean_probe[3]) <= 4,
        "recheck8 two arcs: losing first arc punch must restore shadow at (168,256) matching clean ({clean_probe:?}), got {inc_probe:?}"
    );
}

#[test]
fn recheck9_single_layer_insertion_keeps_stationary_punch_out_of_damage() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let device = r.device();
    let queue = r.queue();
    let extent = [320u32, 360];
    let tex = make_chrome_tex(device, extent, "r9 single");
    let view = tex.create_view(&Default::default());
    let mut driver = CompositorDriver::new(
        device, queue, UiRenderer::new(device, queue, CHROME_FORMAT, SurfaceColorSpace::Srgb, None),
    );
    let build = |with_insert: bool, dirty: Vec<Rect>, full: bool| {
        let mut list = DisplayList::new(Size::new(320.0, 360.0), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(96.0, 96.0, 16.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [0.8, 0.2, 0.2, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        if with_insert {
            list.push(DrawCmd::QuadSdf {
                rect: Rect::new(0.0, 0.0, 8.0, 8.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
                fill: [0.2, 0.8, 0.2, 1.0], border_color: [0.0; 4], border_width: 0.0,
                transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
            });
        }
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(16.0, 16.0, 288.0, 328.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            tint: [0.2, 0.2, 0.2, 0.5], border_color: [0.0; 4], border_width: 0.0,
            mode: GlassMode::CanvasBlur, contrast: None, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        let mut tx = empty_tx(list, TransformTree::new());
        tx.dirty_rects = dirty;
        tx.full_redraw = full;
        tx
    };
    let _ = driver.render(device, queue, &view, extent, 0, Some(&build(false, Vec::new(), true)));
    let prof = driver.render(device, queue, &view, extent, 1, Some(&build(true, vec![Rect::new(0.0, 0.0, 8.0, 8.0)], false)));
    assert_eq!(prof.damage_px, 256, "recheck9 single-layer insertion must stay at 256 px, got {}", prof.damage_px);
}

#[test]
fn recheck9_two_control_insertion_with_stationary_punches_stays_under_budget() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let device = r.device();
    let queue = r.queue();
    let extent = [640u32, 480];
    let chrome = ComposedChrome::default();
    chrome.set_textures(device, [make_chrome_tex(device, extent, "r9 tc0"), make_chrome_tex(device, extent, "r9 tc1")]);
    let mut driver = CompositorDriver::new(
        device, queue, UiRenderer::new(device, queue, CHROME_FORMAT, SurfaceColorSpace::Srgb, None),
    );
    let build = |label_fill: [f32; 4], extra_docked: bool, dirty: Vec<Rect>, full: bool| {
        let mut transforms = TransformTree::new();
        let float_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(640.0, 480.0), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(0.0, 0.0, 140.0, 480.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [0.16, 0.16, 0.19, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(32.0, 40.0, 48.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: label_fill, border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        if extra_docked {
            list.push(DrawCmd::QuadSdf {
                rect: Rect::new(32.0, 64.0, 48.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
                fill: [0.2, 0.85, 0.35, 1.0], border_color: [0.0; 4], border_width: 0.0,
                transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
            });
        }
        for y in [176.0, 272.0] {
            list.push(DrawCmd::GlassPanel {
                rect: Rect::new(48.0, y, 28.0, 12.0), radii: Radii::uniform(4.0), shape: ShapeKind::Squircle,
                tint: [0.2, 0.2, 0.2, 0.5], border_color: [0.0; 4], border_width: 0.0,
                mode: GlassMode::CanvasBlur, contrast: None, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
            });
        }
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(112.0, 112.0, 160.0, 144.0), radii: Radii::uniform(12.0), shape: ShapeKind::Squircle,
            tint: [0.3, 0.4, 0.7, 0.55], border_color: [0.0; 4], border_width: 0.0,
            mode: GlassMode::ElevatedBlur, contrast: None, transform: float_tx, clip: None, effect: EffectId::ROOT,
        });
        let mut tx = empty_tx(list, transforms);
        tx.dirty_rects = dirty;
        tx.full_redraw = full;
        tx
    };
    let render_slot = |driver: &mut CompositorDriver, tx: &SceneTransaction| {
        let (slot, base, elev, age, fresh) = chrome.acquire_layers(device, 1).unwrap();
        let bv = base.create_view(&Default::default());
        let ev = [elev[0].create_view(&Default::default())];
        let out = driver.render_layers(device, queue, slot, &bv, &ev, fresh, extent, age, Some(tx));
        drop(ev);
        drop(bv);
        chrome.publish(
            &base,
            vec![ctk_render::ElevatedChromeLayer { texture: elev[0].clone(), coverage: vec![PixelRect::full(extent)] }],
            1, extent, 1.0, 0.0, None, &out.base_damage, &out.elevated_damage,
            vec![PixelRect::full(extent)], Vec::new(), None, false, false,
        );
        out
    };
    let _ = render_slot(&mut driver, &build([0.85, 0.25, 0.25, 1.0], false, Vec::new(), true));
    let _ = render_slot(&mut driver, &build([0.85, 0.25, 0.25, 1.0], false, Vec::new(), false));
    let _ = render_slot(&mut driver, &build([0.2, 0.4, 0.95, 1.0], false, vec![Rect::new(32.0, 40.0, 48.0, 16.0)], false));
    let out_count = render_slot(&mut driver, &build([0.2, 0.4, 0.95, 1.0], true, vec![Rect::new(32.0, 64.0, 48.0, 16.0)], false));
    assert!(
        out_count.profile.damage_px <= 4096,
        "recheck9 two-control insertion with stationary punches must stay <= 4096 px, got {}",
        out_count.profile.damage_px
    );
}

#[test]
fn recheck9_sketch_header_hover_leaves_frosted_slider_knobs_out_of_base_damage() {
    use std::sync::Arc;
    use layer_ui::{CommandId, Platform, PreparedWorkspace, UiAction, UiChange, UiLanguage, UiSession, UiSnapshot, WorkspaceCapture, WorkspacePreset, regions};
    use layer_ui_app::{
        TargetQuery, WorkspaceHost, measure_column_drawers_action, measure_header_action, measure_panel_batch,
    };

    struct DummyRenderer;
    impl layer_render::CanvasRenderer for DummyRenderer {
        type Error = std::io::Error;
        fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
        fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
        fn set_display_rate(&mut self, _: u32) {}
        fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
        fn prepare_asset(&mut self, _: &layer_core::AssetId, _: layer_render::HostImage<'_>) -> Result<(), Self::Error> { Ok(()) }
        fn release_asset(&mut self, _: &layer_core::AssetId) {}
        fn submit(&mut self, _: layer_render::FramePacket<'_>) -> Result<(), Self::Error> { Ok(()) }
    }

    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let device = r.device();
    let queue = r.queue();
    let vp = [1440.0_f32, 900.0];
    let extent = [1440u32, 900];
    let scale = 1.0_f32;
    let frame_ns = 16_666_667u64;

    let mut session = UiSession::blank_localized(
        DummyRenderer, [1440, 900], Platform::Gtk, layer_ui::Localizer::shared(UiLanguage::English),
    ).unwrap();
    let _ = session.set_host_attention(true);
    let layout = WorkspacePreset::Painter.layout(Platform::Gtk);
    let prepared = PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap();
    let _ = session.adopt_workspace(prepared).unwrap();
    let _ = session.finish_workspace_startup();
    let _ = session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    let _ = session.set_viewport(vp, extent);
    let all_change = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
    let mut snap_seq = 1u64;
    let mut snap = UiSnapshot::from_state(session.state(), all_change, 0).publish_session(&mut session, all_change, snap_seq);
    let dispatch_snap = |session: &mut UiSession<DummyRenderer>, snap: &mut UiSnapshot, seq: &mut u64, action: UiAction| {
        if let Ok(c) = session.dispatch(action) {
            *seq += 1;
            *snap = snap.clone().publish_session(session, c, *seq);
        }
    };
    let header = measure_header_action(&snap, scale);
    dispatch_snap(&mut session, &mut snap, &mut snap_seq, header);
    let panels = UiAction::MeasurePanels { measurements: measure_panel_batch(&snap, vp, scale, true, 1) };
    dispatch_snap(&mut session, &mut snap, &mut snap_seq, panels);
    let drawers = measure_column_drawers_action(&snap, vp);
    dispatch_snap(&mut session, &mut snap, &mut snap_seq, drawers);

    let mut host = WorkspaceHost::with_platform(Platform::Gtk);
    host.set_window_chrome(ctk::WindowChromeState { outline: true, ..Default::default() });
    host.update_snapshot(Arc::new(snap.clone()), 0);

    let chrome = ComposedChrome::default();
    chrome.set_textures(device, [make_chrome_tex(device, extent, "r9 sk0"), make_chrome_tex(device, extent, "r9 sk1")]);
    let mut driver = CompositorDriver::new(
        device, queue, UiRenderer::with_pipeline_host(device, queue, CHROME_FORMAT, SurfaceColorSpace::Srgb, None, ctk_render::PipelineHost::default().with_corner_curve(layer_ui::CAPY_CORNER_CURVE)),
    );
    let mut now_ns = frame_ns;
    let mut scene_seq = 0u64;

    let step = |host: &mut WorkspaceHost, driver: &mut CompositorDriver, scene_seq: &mut u64, now_ns: u64| {
        let built = host.build_scene(vp, scale, Some(true), now_ns);
        *scene_seq += 1;
        host.record_submitted_scene(*scene_seq);
        let cls = classify_glass(&built.scene, extent);
        let (slot, base, elev, age, fresh) = chrome.acquire_layers(device, cls.elevated.len()).unwrap();
        let bv = base.create_view(&Default::default());
        let ev: Vec<_> = elev.iter().map(|t| t.create_view(&Default::default())).collect();
        let out = driver.render_layers(device, queue, slot, &bv, &ev, fresh, extent, age, Some(&built.scene));
        drop(ev);
        drop(bv);
        let elev_layers = elev.into_iter().map(|texture| ctk_render::ElevatedChromeLayer { texture, coverage: Vec::new() }).collect();
        chrome.publish(&base, elev_layers, 1, extent, f64::from(scale), 0.0, None, &out.base_damage, &out.elevated_damage, Vec::new(), Vec::new(), None, false, false);
        host.ack_scene_presented(*scene_seq);
        (built.actions, built.scene.full_redraw, out, cls)
    };

    for _ in 0..4 {
        let (actions, _, _, _) = step(&mut host, &mut driver, &mut scene_seq, now_ns);
        let mut changed = false;
        for action in actions {
            if matches!(action, UiAction::MeasureCanvasBar { .. } | UiAction::MeasureHeader { .. }) {
                dispatch_snap(&mut session, &mut snap, &mut snap_seq, action);
                changed = true;
            }
        }
        if changed { host.update_snapshot(Arc::new(snap.clone()), now_ns); }
        now_ns += frame_ns;
    }
    now_ns += 2_000_000_000;
    let _ = host.tick_timers(now_ns);
    let mut knob_punches = Vec::new();
    let mut knob_indices = Vec::new();
    for _ in 0..4 {
        let (_, _, _, cls) = step(&mut host, &mut driver, &mut scene_seq, now_ns);
        knob_punches = cls.punches.iter()
            .filter(|p| p.painted.y >= 100.0)
            .map(|p| p.painted.to_pixel_rect(1.0, extent))
            .collect();
        knob_indices = cls.punches.iter().filter(|p| p.painted.y >= 100.0).map(|p| p.cmd_idx).collect();
        now_ns += frame_ns;
    }
    assert!(knob_punches.len() >= 2, "Sketch left toolbar must have both frosted brush slider knob punches: {knob_punches:?}");
    let menu_rect = host.target_rect(TargetQuery::MainMenu).expect("header Main Menu button");
    let menu_pt = [menu_rect.x + menu_rect.width * 0.5, menu_rect.y + menu_rect.height * 0.5];
    let close_rect = host.target_rect(TargetQuery::WindowControl(ctk::WindowControlButton::Close)).expect("header close disc");
    let close_pt = [close_rect.x + close_rect.width * 0.5, close_rect.y + close_rect.height * 0.5];
    let blank_pt = [720.0, 450.0];

    let _ = host.pointer_hover_with(Some(blank_pt), None, Default::default(), now_ns);
    let (_, sfb0, b0, _) = step(&mut host, &mut driver, &mut scene_seq, now_ns);
    now_ns += frame_ns;
    let (_, sfb1, b1, _) = step(&mut host, &mut driver, &mut scene_seq, now_ns);
    assert!(!sfb0 && !sfb1 && !b0.profile.full_redraw && !b1.profile.full_redraw, "warm frames must stay incremental");
    now_ns += frame_ns;

    let _ = host.pointer_hover_with(Some(menu_pt), None, Default::default(), now_ns);
    let mut shifted_enter = false;
    for _ in 0..8 {
        let (_, sf, out, cls) = step(&mut host, &mut driver, &mut scene_seq, now_ns);
        let cur: Vec<_> = cls.punches.iter().filter(|p| p.painted.y >= 100.0).map(|p| p.cmd_idx).collect();
        assert!(!sf && !out.profile.full_redraw, "header hover enter must stay incremental");
        if cur != knob_indices { shifted_enter = true; }
        for knob in &knob_punches {
            assert!(
                !out.base_damage.iter().any(|d| !d.intersect(*knob).is_empty()),
                "header hover enter must leave slider knob {knob:?} out of base_damage: {:?}",
                out.base_damage
            );
        }
        now_ns += frame_ns;
    }
    assert!(shifted_enter, "header Main Menu hover must insert a header glass command before slider knobs");

    let _ = host.pointer_hover_with(Some(blank_pt), None, Default::default(), now_ns);
    let mut restored_leave = false;
    for _ in 0..24 {
        let (_, sf, out, cls) = step(&mut host, &mut driver, &mut scene_seq, now_ns);
        let cur: Vec<_> = cls.punches.iter().filter(|p| p.painted.y >= 100.0).map(|p| p.cmd_idx).collect();
        assert!(!sf && !out.profile.full_redraw, "header hover leave must stay incremental");
        for knob in &knob_punches {
            assert!(
                !out.base_damage.iter().any(|d| !d.intersect(*knob).is_empty()),
                "header hover leave must leave slider knob {knob:?} out of base_damage: {:?}",
                out.base_damage
            );
        }
        if cur == knob_indices { restored_leave = true; break; }
        now_ns += frame_ns;
    }
    assert!(restored_leave, "leaving header Main Menu must restore slider knob command indices");

    let _ = host.pointer_hover_with(Some(close_pt), None, Default::default(), now_ns);
    for _ in 0..12 {
        let _ = step(&mut host, &mut driver, &mut scene_seq, now_ns);
        now_ns += frame_ns;
    }
    let (_, _, _, close_cls) = step(&mut host, &mut driver, &mut scene_seq, now_ns);
    let close_indices: Vec<_> = close_cls.punches.iter().filter(|p| p.painted.y >= 100.0).map(|p| p.cmd_idx).collect();
    assert_ne!(close_indices, knob_indices, "header Close disc hover must shift slider knob command indices");
    now_ns += frame_ns;

    let _ = host.pointer_hover_with(Some(blank_pt), None, Default::default(), now_ns);
    let mut close_restored = false;
    for _ in 0..24 {
        let (_, _, out, cls) = step(&mut host, &mut driver, &mut scene_seq, now_ns);
        let cur: Vec<_> = cls.punches.iter().filter(|p| p.painted.y >= 100.0).map(|p| p.cmd_idx).collect();
        if cur == knob_indices {
            assert!(!out.profile.full_redraw, "Close disc fade-out completion must stay incremental");
            for knob in &knob_punches {
                assert!(
                    !out.base_damage.iter().any(|d| !d.intersect(*knob).is_empty()),
                    "Close disc hover leave must leave slider knob {knob:?} out of base_damage: {:?}",
                    out.base_damage
                );
            }
            close_restored = true;
            break;
        }
        now_ns += frame_ns;
    }
    assert!(close_restored, "leaving Close disc must restore slider knob command indices");
}

#[test]
fn recheck4_c_d_e_f_h_main_planner_invariants() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let device = r.device();
    let queue = r.queue();

    let render_slot = |driver: &mut CompositorDriver, chrome: &ComposedChrome, extent: [u32; 2], tx: &SceneTransaction| {
        let cls = classify_glass(tx, extent);
        let (slot, base, elev, age, fresh) = chrome.acquire_layers(device, cls.elevated.len()).unwrap();
        let bv = base.create_view(&Default::default());
        let ev: Vec<_> = elev.iter().map(|t| t.create_view(&Default::default())).collect();
        let out = driver.render_layers(device, queue, slot, &bv, &ev, fresh, extent, age, Some(tx));
        drop(ev);
        drop(bv);
        let elev_layers = elev.into_iter().map(|texture| ctk_render::ElevatedChromeLayer {
            texture, coverage: vec![PixelRect::full(extent)],
        }).collect();
        chrome.publish(
            &base, elev_layers, 1, extent, 1.0, 0.0, None, &out.base_damage, &out.elevated_damage,
            vec![PixelRect::full(extent)], Vec::new(), None, false, false,
        );
        (out, base)
    };
    let make_dc = |extent: [u32; 2]| {
        let chrome = ComposedChrome::default();
        chrome.set_textures(device, [
            make_chrome_tex(device, extent, "r4 base 0"),
            make_chrome_tex(device, extent, "r4 base 1"),
        ]);
        let driver = CompositorDriver::new(
            device, queue, UiRenderer::new(device, queue, CHROME_FORMAT, SurfaceColorSpace::Srgb, None),
        );
        (driver, chrome)
    };

    {
        let extent = [320u32, 360];
        let (mut driver, chrome) = make_dc(extent);
        let make = |label: [f32; 4], dirty: Vec<Rect>, full: bool| {
            let mut list = DisplayList::new(Size::new(320.0, 360.0), 1.0);
            list.push(DrawCmd::QuadSdf {
                rect: Rect::new(16.0, 16.0, 160.0, 320.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
                fill: [0.22, 0.22, 0.25, 1.0], border_color: [0.0; 4], border_width: 0.0,
                transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
            });
            list.push(DrawCmd::QuadSdf {
                rect: Rect::new(32.0, 40.0, 48.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
                fill: label, border_color: [0.0; 4], border_width: 0.0,
                transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
            });
            let mut tx = empty_tx(list, TransformTree::new());
            tx.dirty_rects = dirty;
            tx.full_redraw = full;
            tx
        };
        let _ = render_slot(&mut driver, &chrome, extent, &make([0.85, 0.25, 0.25, 1.0], Vec::new(), true));
        let _ = render_slot(&mut driver, &chrome, extent, &make([0.2, 0.4, 0.95, 1.0], vec![Rect::new(32.0, 40.0, 48.0, 8.0)], false));
        let (_, base0) = render_slot(&mut driver, &chrome, extent, &make([0.2, 0.4, 0.95, 1.0], vec![Rect::new(224.0, 224.0, 16.0, 16.0)], false));
        let px = readback_rgba8(device, queue, &base0, extent);
        let bot = px_at(&px, extent[0], 48, 52);
        assert!(u16::from(bot[2]) > u16::from(bot[0]) + 80, "C: slot 0 after cold slot 1 age-0 redraw must keep (48,52) blue: {bot:?}");
    }

    {
        let extent = [320u32, 360];
        let tex = make_chrome_tex(device, extent, "r4 D single");
        let view = tex.create_view(&Default::default());
        let mut driver = CompositorDriver::new(
            device, queue, UiRenderer::new(device, queue, CHROME_FORMAT, SurfaceColorSpace::Srgb, None),
        );
        let make = |label: [f32; 4], tint: [f32; 4], dirty: Vec<Rect>, full: bool| {
            let mut list = DisplayList::new(Size::new(320.0, 360.0), 1.0);
            list.push(DrawCmd::QuadSdf {
                rect: Rect::new(16.0, 16.0, 160.0, 320.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
                fill: [0.22, 0.22, 0.25, 1.0], border_color: [0.0; 4], border_width: 0.0,
                transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
            });
            list.push(DrawCmd::QuadSdf {
                rect: Rect::new(32.0, 40.0, 48.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
                fill: label, border_color: [0.0; 4], border_width: 0.0,
                transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
            });
            list.push(DrawCmd::GlassPanel {
                rect: Rect::new(32.0, 80.0, 96.0, 48.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
                tint, border_color: [0.0; 4], border_width: 0.0,
                mode: GlassMode::CanvasBlur, contrast: None, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
            });
            let mut tx = empty_tx(list, TransformTree::new());
            tx.dirty_rects = dirty;
            tx.full_redraw = full;
            tx
        };
        let _ = driver.render(device, queue, &view, extent, 0, Some(&make([0.85, 0.25, 0.25, 1.0], [0.2, 0.2, 0.2, 0.5], Vec::new(), true)));
        let _ = driver.render(device, queue, &view, extent, 1, Some(&make([0.2, 0.4, 0.95, 1.0], [0.5, 0.3, 0.2, 0.5], vec![Rect::new(32.0, 40.0, 48.0, 8.0), Rect::new(32.0, 80.0, 96.0, 48.0)], false)));
        let px = readback_rgba8(device, queue, &tex, extent);
        let bot = px_at(&px, extent[0], 48, 52);
        assert!(u16::from(bot[0]) > u16::from(bot[2]) + 80, "D: tint RGB change on CanvasBlur panel must preserve (48,52) red: {bot:?}");
    }

    {
        let extent = [256u32, 256];
        let build = |color: [f32; 4], dirty: Vec<Rect>, full: bool| {
            let mut transforms = TransformTree::new();
            let float_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
            let scaled_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 3.0]);
            transforms.resolve();
            let mut list = DisplayList::new(Size::new(256.0, 256.0), 1.0);
            list.push(DrawCmd::QuadSdf {
                rect: Rect::new(0.0, 0.0, 256.0, 256.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
                fill: [0.1, 0.1, 0.12, 1.0], border_color: [0.0; 4], border_width: 0.0,
                transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
            });
            list.push(DrawCmd::GlassPanel {
                rect: Rect::new(160.0, 160.0, 80.0, 80.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
                tint: [0.3, 0.4, 0.7, 0.55], border_color: [0.0; 4], border_width: 0.0,
                mode: GlassMode::ElevatedBlur, contrast: None, transform: float_tx, clip: None, effect: EffectId::ROOT,
            });
            list.push(DrawCmd::StrokeQuad {
                rect: Rect::new(152.0, 36.0, 32.0, 32.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
                color, width: 40.0, offset: 0.0, align: ctk_scene::StrokeAlign::Outside,
                transform: scaled_tx, clip: None, effect: EffectId::ROOT,
            });
            let mut tx = empty_tx(list, transforms);
            tx.dirty_rects = dirty;
            tx.full_redraw = full;
            tx
        };
        let mut rig = ComposedRig::new(&r, extent);
        let _ = rig.present_scene(&r, &build([1.0; 4], Vec::new(), true), [0.0, 0.0, 0.0, 1.0], false);
        let _ = rig.present_scene(&r, &build([1.0; 4], Vec::new(), false), [0.0, 0.0, 0.0, 1.0], false);
        let (_, px) = rig.present_scene(&r, &build([0.1, 0.2, 1.0, 1.0], vec![Rect::new(64.0, 16.0, 192.0, 240.0)], false), [0.0, 0.0, 0.0, 1.0], false);
        let p = px_at(&px, extent[0], 76, 160);
        assert!(p[2] >= 230 && p[0] <= 40, "E: warm elevated scaled stroke must recolor (76,160) blue: {p:?}");
    }

    {
        let extent = [320u32, 360];
        let (mut driver, chrome) = make_dc(extent);
        let build = |label: [f32; 4], sh_a: f32, corner_r: f32, dirty: Vec<Rect>, full: bool| {
            let mut transforms = TransformTree::new();
            let float_tx = transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0, 1.0]);
            transforms.resolve();
            let mut clips = ctk_scene::ClipTree::new();
            let hidden_clip = clips.push(ctk_scene::ClipNode { parent: None, rect: Rect::new(32.0, 224.0, 48.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle, transform: TransformId::ROOT });
            let mut list = DisplayList::new(Size::new(320.0, 360.0), 1.0);
            list.corner_radius = corner_r;
            list.push(DrawCmd::QuadSdf {
                rect: Rect::new(16.0, 16.0, 160.0, 320.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
                fill: [0.22, 0.22, 0.25, 1.0], border_color: [0.0; 4], border_width: 0.0,
                transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
            });
            list.push(DrawCmd::QuadSdf {
                rect: Rect::new(32.0, 40.0, 48.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
                fill: label, border_color: [0.0; 4], border_width: 0.0,
                transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
            });
            list.push(DrawCmd::ShadowSdf {
                rect: Rect::new(32.0, 184.0, 48.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
                color: [0.0, 0.0, 0.0, sh_a], offset: [0.0, 0.0], blur_radius: 0.0, spread: 0.0, cutout: None,
                transform: TransformId::ROOT, clip: Some(hidden_clip), effect: EffectId::ROOT,
            });
            list.push(DrawCmd::GlassPanel {
                rect: Rect::new(112.0, 112.0, 160.0, 144.0), radii: Radii::uniform(12.0), shape: ShapeKind::Squircle,
                tint: [0.3, 0.4, 0.7, 0.55], border_color: [0.0; 4], border_width: 0.0,
                mode: GlassMode::ElevatedBlur, contrast: None, transform: float_tx, clip: None, effect: EffectId::ROOT,
            });
            let mut tx = empty_tx(list, transforms);
            tx.clips = clips;
            tx.dirty_rects = dirty;
            tx.full_redraw = full;
            tx
        };
        driver.renderer.set_clips_window(false);
        let _ = render_slot(&mut driver, &chrome, extent, &build([0.85, 0.25, 0.25, 1.0], 0.001, 0.0, Vec::new(), true));
        let _ = render_slot(&mut driver, &chrome, extent, &build([0.85, 0.25, 0.25, 1.0], 0.001, 0.0, Vec::new(), false));
        let (_, base_h) = render_slot(&mut driver, &chrome, extent, &build([0.2, 0.4, 0.95, 1.0], 0.001, 8.0, vec![Rect::new(32.0, 40.0, 48.0, 8.0)], false));
        let px_h = readback_rgba8(device, queue, &base_h, extent);
        let bot_h = px_at(&px_h, extent[0], 48, 52);
        assert!(u16::from(bot_h[0]) > u16::from(bot_h[2]) + 80, "H: corner_radius change with clips_window=false must preserve (48,52) red: {bot_h:?}");
        let (out_f, base_f) = render_slot(&mut driver, &chrome, extent, &build([0.2, 0.4, 0.95, 1.0], 0.0015, 8.0, vec![Rect::new(32.0, 184.0, 48.0, 16.0)], false));
        assert!(!out_f.profile.full_redraw, "F: sub-cutoff shadow edit must not force full redraw");
        let px_f = readback_rgba8(device, queue, &base_f, extent);
        let bot_f = px_at(&px_f, extent[0], 48, 52);
        assert!(u16::from(bot_f[0]) > u16::from(bot_f[2]) + 80, "F: sub-cutoff shadow edit must preserve (48,52) red: {bot_f:?}");
    }
}

#[test]
fn round12_base_damage_clips_to_changed_commands_and_punches() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let extent = [480u32, 400];
    let mut rig = ComposedRig::new(&r, extent);
    let build = |header_punch: bool, left_fill: [f32; 4], right_fill: [f32; 4], menu_y: f32, dirty: Vec<Rect>, full: bool| {
        let mut transforms = TransformTree::new();
        let menu_tx = transforms.push(Some(TransformId::ROOT), [0.0, menu_y], [1.0, 1.0]);
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(480.0, 400.0), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(0.0, 0.0, 480.0, 400.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [0.1, 0.1, 0.12, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        if header_punch {
            list.push(DrawCmd::GlassPanel {
                rect: Rect::new(16.0, 16.0, 48.0, 32.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
                tint: [0.9, 0.9, 0.95, 0.25], border_color: [0.0; 4], border_width: 0.0,
                mode: GlassMode::CanvasBlur, contrast: None, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
            });
        }
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(112.0, 340.0, 48.0, 32.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
            fill: left_fill, border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(280.0, 336.0, 64.0, 36.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
            tint: [0.3, 0.35, 0.4, 0.3], border_color: [0.0; 4], border_width: 0.0,
            mode: GlassMode::CanvasBlur, contrast: None, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(280.0, 340.0, 32.0, 32.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
            fill: right_fill, border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(240.0, 48.0, 200.0, 272.0), radii: Radii::uniform(12.0), shape: ShapeKind::Squircle,
            tint: [0.25, 0.3, 0.4, 0.55], border_color: [0.0; 4], border_width: 0.0,
            mode: GlassMode::ElevatedBlur, contrast: None, transform: menu_tx, clip: None, effect: EffectId::ROOT,
        });
        let mut tx = empty_tx(list, transforms);
        tx.dirty_rects = dirty;
        tx.full_redraw = full;
        tx
    };

    let surround = [0.1, 0.1, 0.12, 1.0];
    let base_a = [0.2, 0.3, 0.4, 1.0];
    let base_b = [0.6, 0.3, 0.2, 1.0];
    let _ = rig.present_scene(&r, &build(false, base_a, base_a, 0.0, Vec::new(), true), surround, false);
    let _ = rig.present_scene(&r, &build(false, base_a, base_a, 0.0, Vec::new(), false), surround, false);

    let (out_clip, _) = rig.present_scene(&r, &build(
        false, base_a, base_b, 4.0,
        vec![Rect::new(240.0, 48.0, 200.0, 328.0)],
        false,
    ), surround, false);
    assert!(!out_clip.base_damage.is_empty(), "changed right base quad must damage its own box");
    for rect in &out_clip.base_damage {
        assert!(rect.y >= 336 && rect.max_x() <= 320, "base_damage must clip out elevated rect above y=336: {rect:?}");
    }

    let blur_before_punch = rig.presenter.elevated_backdrop_frames()[0];
    let (out_punch, _) = rig.present_scene(&r, &build(
        true, base_a, base_b, 8.0,
        vec![Rect::new(0.0, 0.0, 80.0, 64.0), Rect::new(240.0, 48.0, 200.0, 336.0)],
        false,
    ), surround, false);
    assert!(!out_punch.base_damage.is_empty(), "new header glass punch must damage header");
    for rect in &out_punch.base_damage {
        assert!(rect.max_y() <= 64, "header punch change must neither leak elevated rect nor shifted downstream punch: {rect:?}");
    }
    assert_eq!(rig.presenter.elevated_backdrop_frames()[0], blur_before_punch, "distant header punch must not re-blur elevated glass");

    let blur_before_left = rig.presenter.elevated_backdrop_frames()[0];
    let (out_quad, _) = rig.present_scene(&r, &build(
        true, base_b, base_b, 12.0,
        vec![Rect::new(80.0, 336.0, 200.0, 48.0)],
        false,
    ), surround, false);
    assert!(!out_quad.base_damage.is_empty(), "changed left base quad must damage its own box");
    for rect in &out_quad.base_damage {
        assert!(rect.max_x() <= 176, "QuadSdf bounds must not inflate by SHADOW_REACH beyond x=176: {rect:?}");
    }
    assert_eq!(rig.presenter.elevated_backdrop_frames()[0], blur_before_left, "left quad outside blur reach must not re-blur elevated glass");
}

#[test]
fn owner_main_menu_and_more_open_close_have_zero_full_window_base_passes() {
    use std::sync::Arc;
    use ctk::{PointerEvent, PointerPhase, PointerSource};
    use layer_ui::{CommandId, Platform, PreparedWorkspace, UiAction, UiChange, UiLanguage, UiSession, UiSnapshot, WorkspaceCapture, WorkspacePreset, regions};
    use layer_ui_app::{
        TargetQuery, WorkspaceHost, measure_column_drawers_action, measure_header_action, measure_panel_batch,
    };

    struct DummyRenderer;
    impl layer_render::CanvasRenderer for DummyRenderer {
        type Error = std::io::Error;
        fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
        fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
        fn set_display_rate(&mut self, _: u32) {}
        fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
        fn prepare_asset(&mut self, _: &layer_core::AssetId, _: layer_render::HostImage<'_>) -> Result<(), Self::Error> { Ok(()) }
        fn release_asset(&mut self, _: &layer_core::AssetId) {}
        fn submit(&mut self, _: layer_render::FramePacket<'_>) -> Result<(), Self::Error> { Ok(()) }
    }

    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let device = r.device();
    let queue = r.queue();
    let frame_ns = 11_111_111u64;
    let cases = [
        ("movinkpad11", Platform::Android, [2000. / 1.5, 1200. / 1.5], 1.5f32, [2000u32, 1200], false),
        ("desktop", Platform::Gtk, [1440., 900.], 1.0, [1440, 900], true),
    ];

    for (host_label, platform, vp, scale, extent, outline) in cases {
        let mut session = UiSession::blank_localized(
            DummyRenderer,
            [vp[0] as u32, vp[1] as u32],
            platform,
            layer_ui::Localizer::shared(UiLanguage::English),
        ).unwrap();
        let _ = session.set_host_attention(true);
        let layout = WorkspacePreset::Painter.layout(platform);
        let prepared = PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap();
        let _ = session.adopt_workspace(prepared).unwrap();
        let _ = session.finish_workspace_startup();
        let _ = session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
        let _ = session.set_viewport(vp, extent);
        let all_change = UiChange {
            revision: session.state().revision,
            regions: regions::ALL,
            ..Default::default()
        };
        let mut snap_seq = 1u64;
        let mut snap = UiSnapshot::from_state(session.state(), all_change, 0)
            .publish_session(&mut session, all_change, snap_seq);
        let dispatch_snap = |session: &mut UiSession<DummyRenderer>, snap: &mut UiSnapshot, seq: &mut u64, action: UiAction| {
            if let Ok(c) = session.dispatch(action) {
                *seq += 1;
                *snap = snap.clone().publish_session(session, c, *seq);
            }
        };
        let header = measure_header_action(&snap, scale);
        dispatch_snap(&mut session, &mut snap, &mut snap_seq, header);
        let panels = UiAction::MeasurePanels {
            measurements: measure_panel_batch(&snap, vp, scale, true, 1),
        };
        dispatch_snap(&mut session, &mut snap, &mut snap_seq, panels);
        let drawers = measure_column_drawers_action(&snap, vp);
        dispatch_snap(&mut session, &mut snap, &mut snap_seq, drawers);

        let mut host = WorkspaceHost::with_platform(platform);
        host.set_window_chrome(ctk::WindowChromeState { outline, ..Default::default() });
        host.set_accessibility_active(true);
        host.update_snapshot(Arc::new(snap.clone()), 0);

        let chrome = ComposedChrome::default();
        chrome.set_textures(device, [
            make_chrome_tex(device, extent, "owner base 0"),
            make_chrome_tex(device, extent, "owner base 1"),
        ]);
        let mut driver = CompositorDriver::new(
            device, queue, UiRenderer::with_pipeline_host(device, queue, CHROME_FORMAT, SurfaceColorSpace::Srgb, None, ctk_render::PipelineHost::default().with_corner_curve(layer_ui::CAPY_CORNER_CURVE)),
        );
        let mut now_ns = frame_ns;
        let mut scene_seq = 0u64;

        let step = |host: &mut WorkspaceHost, driver: &mut CompositorDriver, scene_seq: &mut u64, now_ns: u64| {
            let built = host.build_scene(vp, scale, Some(true), now_ns);
            *scene_seq += 1;
            host.record_submitted_scene(*scene_seq);
            let cls = classify_glass(&built.scene, extent);
            let (slot, base, elev, age, fresh) = chrome.acquire_layers(device, cls.elevated.len()).unwrap();
            let bv = base.create_view(&Default::default());
            let ev: Vec<_> = elev.iter().map(|t| t.create_view(&Default::default())).collect();
            let out = driver.render_layers(device, queue, slot, &bv, &ev, fresh, extent, age, Some(&built.scene));
            drop(ev);
            drop(bv);
            let total = built.scene.display_list.commands.len();
            let base_end = cls.elevated.first().map_or(total, |e| e.split_idx);
            let base_cov = ctk_render::chrome_coverage_range(&built.scene, 0..base_end, extent);
            let elev_layers = elev.into_iter().enumerate().map(|(k, texture)| {
                let start = cls.elevated[k].split_idx;
                let end = cls.elevated.get(k + 1).map_or(total, |n| n.split_idx);
                ctk_render::ElevatedChromeLayer { texture, coverage: ctk_render::chrome_coverage_range(&built.scene, start..end, extent) }
            }).collect();
            chrome.publish(
                &base, elev_layers, 1, extent, f64::from(scale), 0.0, None, &out.base_damage, &out.elevated_damage,
                base_cov, Vec::new(), None, false, false,
            );
            host.ack_scene_presented(*scene_seq);
            (built.scene, built.actions, built.animating, cls, out)
        };

        for _ in 0..4 {
            let (_, actions, _, _, _) = step(&mut host, &mut driver, &mut scene_seq, now_ns);
            let mut changed = false;
            for action in actions {
                if matches!(action, UiAction::MeasureCanvasBar { .. } | UiAction::MeasureHeader { .. }) {
                    dispatch_snap(&mut session, &mut snap, &mut snap_seq, action);
                    changed = true;
                }
            }
            if changed { host.update_snapshot(Arc::new(snap.clone()), now_ns); }
            now_ns += frame_ns;
        }
        now_ns += 500_000_000;
        for _ in 0..4 {
            let _ = step(&mut host, &mut driver, &mut scene_seq, now_ns);
            now_ns += frame_ns;
        }

        let tap = |host: &mut WorkspaceHost, pos: [f32; 2], t: u64| {
            let source = if platform == Platform::Android {
                PointerSource::Touch { id: 1 }
            } else {
                PointerSource::Mouse { button: ctk::MouseButton::Primary }
            };
            for (phase, at) in [(PointerPhase::Down, t), (PointerPhase::Up, t + 1_000_000)] {
                let ev = PointerEvent::from_source(source, phase, pos, vp, at);
                let _ = host.dispatch_pointer(ev);
            }
        };

        let check_motion = |motion_name: &str, expect_open: bool, host: &mut WorkspaceHost, driver: &mut CompositorDriver, scene_seq: &mut u64, now_ns: &mut u64| {
            let mut full_base_passes = 0u32;
            let mut saw_open_pub = false;
            let mut saw_close_removal = false;
            for f in 0..30 {
                let (_, _, animating, cls, out) = step(host, driver, scene_seq, *now_ns);
                *now_ns += frame_ns;
                if out.profile.full_redraw {
                    full_base_passes += 1;
                }
                assert!(
                    !out.base_damage.contains(&PixelRect::full(extent)),
                    "{host_label}:{motion_name} f={f} published full-window base_damage"
                );
                if expect_open && !cls.elevated.is_empty() && out.elevated_damage.iter().flatten().any(|r| !r.is_empty()) {
                    saw_open_pub = true;
                }
                if !expect_open && cls.elevated.is_empty() && out.elevated_damage.iter().flatten().any(|r| !r.is_empty()) {
                    saw_close_removal = true;
                }
                if !animating && f >= 2 { break; }
            }
            assert_eq!(full_base_passes, 0, "{host_label}:{motion_name} must have zero full-window base passes");
            if expect_open {
                assert!(saw_open_pub, "{host_label}:{motion_name} must publish elevated menu damage");
            } else {
                assert!(saw_close_removal, "{host_label}:{motion_name} must publish elevated removal damage on close");
            }
        };

        let main_btn = host.target_rect(TargetQuery::MainMenu).expect("Main Menu button");
        tap(&mut host, [main_btn.x + main_btn.width * 0.5, main_btn.y + main_btn.height * 0.5], now_ns);
        now_ns += 2_000_000;
        check_motion("main.open", true, &mut host, &mut driver, &mut scene_seq, &mut now_ns);

        let open_menu = host.build_scene(vp, scale, Some(true), now_ns).scene.hit_regions.menu().expect("open Main Menu").clone();
        let _ = host.dismiss_menu(open_menu.generation);
        now_ns += frame_ns;
        check_motion("main.close", false, &mut host, &mut driver, &mut scene_seq, &mut now_ns);

        let tree = host.build_accessibility_tree();
        let more_bounds = tree.nodes.iter()
            .find(|(_, n)| n.author_id() == Some("settings-bar-more"))
            .and_then(|(_, n)| n.bounds())
            .expect("settings-bar-more button");
        let more_pos = [((more_bounds.x0 + more_bounds.x1) * 0.5) as f32, ((more_bounds.y0 + more_bounds.y1) * 0.5) as f32];
        tap(&mut host, more_pos, now_ns);
        now_ns += 2_000_000;
        check_motion("more.open", true, &mut host, &mut driver, &mut scene_seq, &mut now_ns);

        let more_gen = host.build_scene(vp, scale, Some(true), now_ns).scene.hit_regions.1.expect("open more popover").generation;
        let _ = host.dismiss_transient(Some(more_gen));
        now_ns += frame_ns;
        check_motion("more.close", false, &mut host, &mut driver, &mut scene_seq, &mut now_ns);
    }
}

#[test]
fn recheck5_medium_two_retired_menu_layers_keep_distinct_colors() {
    use ctk::{BuildInputs, Component, Components, MotionTokens, PaintCtx, Presence, SceneAssembly};

    struct Ctx {
        open: bool,
        txs: [TransformId; 2],
    }
    struct Parent {
        idx: usize,
        origin: [f32; 2],
        color: [f32; 4],
    }
    impl Component for Parent {
        type Key = usize;
        type BuildCtx<'a> = Ctx;
        type EventCtx<'a> = ();
        type Target = ();
        type Msg = ();
        fn key(&self) -> usize { self.idx }
        fn presence(&self, _: &Ctx) -> Presence { Presence::Live }
        fn translation(&self, _: &Ctx) -> [f32; 2] { self.origin }
        fn build(&mut self, inputs: &mut BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, (), usize>) {
            let open = inputs.read(|c| c.open);
            let tx = inputs.read(|c| c.txs)[self.idx];
            out.set_root_transform(tx);
            if open {
                out.with_transform(tx, |out| {
                    out.with_menu_layer(|out| {
                        out.surface(("retired-menu", self.idx), MotionTokens::DEFAULT.menu(), tx, [0.0, 0.0], |out| {
                            out.declare(Rect::new(0.0, 0.0, 32.0, 32.0)).fill(ctk_scene::Color(self.color)).finish();
                        });
                    });
                });
            }
        }
    }

    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let device = r.device();
    let queue = r.queue();
    let extent = [256u32, 128];
    let vp = [extent[0] as f32, extent[1] as f32];
    let tex = make_chrome_tex(device, extent, "medium retired");
    let view = tex.create_view(&Default::default());
    let mut driver = CompositorDriver::new(
        device, queue, UiRenderer::new(device, queue, CHROME_FORMAT, SurfaceColorSpace::Srgb, None),
    );
    let mut host = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    host.push(Parent { idx: 0, origin: [16.0, 16.0], color: [1.0, 0.0, 0.0, 1.0] });
    host.push(Parent { idx: 1, origin: [112.0, 16.0], color: [0.0, 0.0, 1.0, 1.0] });
    let mut damage = ctk::PodDamageTracker::new();
    let mut motion = ctk::CompositorMotionState::default();

    let mut build = |open: bool, now_ns: u64| {
        let mut transforms = TransformTree::new();
        let tx0 = transforms.push(Some(TransformId::ROOT), [16.0, 16.0], [1.0, 1.0]);
        let tx1 = transforms.push(Some(TransformId::ROOT), [112.0, 16.0], [1.0, 1.0]);
        let ctx = Ctx { open, txs: [tx0, tx1] };
        let mut assembly = SceneAssembly::new(transforms, vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        let mut target = assembly.splice_target();
        host.build_selected(&ctx, (vp, 1.0), now_ns, &mut target, |_| true, |_, _, _| {});
        assembly.finalize(vp, 1, true, now_ns, &mut damage, &mut motion).0
    };

    let s_open = build(true, 0);
    let _ = driver.render(device, queue, &view, extent, 0, Some(&s_open));
    let s_settled = build(true, 500_000_000);
    let _ = driver.render(device, queue, &view, extent, 0, Some(&s_settled));
    let s_exit1 = build(false, 516_000_000);
    let _ = driver.render(device, queue, &view, extent, 0, Some(&s_exit1));
    let s_exit2 = build(false, 532_000_000);
    assert_eq!(s_exit2.display_list.layers.len(), 2, "both retired menu surfaces must emit positive-opacity exit layers");
    let _ = driver.render(device, queue, &view, extent, 0, Some(&s_exit2));

    let px = readback_rgba8(device, queue, &tex, extent);
    let first = px_at(&px, extent[0], 32, 32);
    let second = px_at(&px, extent[0], 128, 32);
    assert!(u16::from(first[0]) > u16::from(first[2]) + 40, "medium: first retired surface at (32,32) must fade red: {first:?}");
    assert!(u16::from(second[2]) > u16::from(second[0]) + 40, "medium: second retired surface at (128,32) must fade blue, not reused red: {second:?}");
}

#[test]
fn recheck6_same_local_key_retired_under_two_owners_never_aliases_later_layer_texture() {
    use ctk::{BuildInputs, Component, Components, MotionTokens, PaintCtx, Presence, SceneAssembly};

    struct Ctx {
        open: [bool; 2],
        origins: [[f32; 2]; 2],
        txs: [TransformId; 2],
    }
    struct Parent {
        idx: usize,
    }
    impl Component for Parent {
        type Key = usize;
        type BuildCtx<'a> = Ctx;
        type EventCtx<'a> = ();
        type Target = ();
        type Msg = ();
        fn key(&self) -> usize { self.idx }
        fn presence(&self, _: &Ctx) -> Presence { Presence::Live }
        fn translation(&self, ctx: &Ctx) -> [f32; 2] { ctx.origins[self.idx] }
        fn build(&mut self, inputs: &mut BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, (), usize>) {
            let idx = self.idx;
            let open = inputs.read(move |c| c.open[idx]);
            let tx = inputs.read(move |c| c.txs[idx]);
            out.set_root_transform(tx);
            if open {
                out.with_transform(tx, |out| {
                    out.with_menu_layer(|out| {
                        out.surface("shared-local-menu", MotionTokens::DEFAULT.menu(), tx, [0.0, 0.0], |out| {
                            out.declare(Rect::new(0.0, 0.0, 32.0, 32.0)).fill(ctk_scene::Color([1.0, 0.0, 0.0, 1.0])).finish();
                        });
                    });
                });
            }
        }
    }

    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let device = r.device();
    let queue = r.queue();
    let extent = [256u32, 128];
    let vp = [extent[0] as f32, extent[1] as f32];
    let tex = make_chrome_tex(device, extent, "r6 same-key retired");
    let view = tex.create_view(&Default::default());
    let mut driver = CompositorDriver::new(
        device, queue, UiRenderer::new(device, queue, CHROME_FORMAT, SurfaceColorSpace::Srgb, None),
    );
    let mut host = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    host.push(Parent { idx: 0 });
    host.push(Parent { idx: 1 });
    let mut damage = ctk::PodDamageTracker::new();
    let mut motion = ctk::CompositorMotionState::default();

    let mut build = |open: [bool; 2], a_x: f32, c_x: Option<f32>, now_ns: u64| {
        let mut transforms = TransformTree::new();
        let tx0 = transforms.push(Some(TransformId::ROOT), [a_x, 16.0], [1.0, 1.0]);
        let tx1 = transforms.push(Some(TransformId::ROOT), [112.0, 16.0], [1.0, 1.0]);
        let tx_c = c_x.map(|x| transforms.push(Some(TransformId::ROOT), [x, 16.0], [1.0, 1.0]));
        let ctx = Ctx { open, origins: [[a_x, 16.0], [112.0, 16.0]], txs: [tx0, tx1] };
        let mut assembly = SceneAssembly::new(transforms, vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        {
            let mut target = assembly.splice_target();
            host.build_selected(&ctx, (vp, 1.0), now_ns, &mut target, |_| true, |_, _, _| {});
        }
        if let Some(tc) = tx_c {
            let start = assembly.list.commands.len();
            assembly.list.push(DrawCmd::QuadSdf {
                rect: Rect::new(0.0, 0.0, 32.0, 32.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
                fill: [0.0, 1.0, 0.0, 1.0], border_color: [0.0; 4], border_width: 0.0,
                transform: tc, clip: None, effect: EffectId::ROOT,
            });
            assembly.list.layers.push(ctk_scene::RetainedLayer {
                id: 999, revision: 1, start, end: assembly.list.commands.len(),
                transform: tc, clip: None, effect: EffectId::ROOT, reserved_elevated: false,
            });
        }
        assembly.finalize(vp, 1, true, now_ns, &mut damage, &mut motion).0
    };

    let _ = driver.render(device, queue, &view, extent, 0, Some(&build([true, true], 16.0, None, 0)));
    let _ = driver.render(device, queue, &view, extent, 0, Some(&build([true, true], 16.0, None, 500_000_000)));
    let _ = driver.render(device, queue, &view, extent, 0, Some(&build([false, true], 16.0, Some(176.0), 516_000_000)));
    let _ = driver.render(device, queue, &view, extent, 0, Some(&build([false, true], 20.0, Some(180.0), 532_000_000)));
    let _ = driver.render(device, queue, &view, extent, 0, Some(&build([false, false], 24.0, Some(184.0), 548_000_000)));

    let px = readback_rgba8(device, queue, &tex, extent);
    let a_px = px_at(&px, extent[0], 40, 32);
    assert!(
        u16::from(a_px[0]) > u16::from(a_px[1]) + 40,
        "recheck6 medium: owner A's retired exit at (40,32) must fade red, not C's green texture: {a_px:?}"
    );
}

#[test]
fn round12_more_popover_limits_base_damage_to_changed_commands_and_avoids_spurious_reblur() {
    use std::sync::Arc;
    use ctk::{PointerEvent, PointerPhase, PointerSource};
    use layer_ui::{CommandId, Platform, PreparedWorkspace, UiAction, UiChange, UiLanguage, UiSession, UiSnapshot, WorkspaceCapture, WorkspacePreset, regions};
    use layer_ui_app::{
        WorkspaceHost, measure_column_drawers_action, measure_header_action, measure_panel_batch,
    };

    struct DummyRenderer;
    impl layer_render::CanvasRenderer for DummyRenderer {
        type Error = std::io::Error;
        fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
        fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
        fn set_display_rate(&mut self, _: u32) {}
        fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
        fn prepare_asset(&mut self, _: &layer_core::AssetId, _: layer_render::HostImage<'_>) -> Result<(), Self::Error> { Ok(()) }
        fn release_asset(&mut self, _: &layer_core::AssetId) {}
        fn submit(&mut self, _: layer_render::FramePacket<'_>) -> Result<(), Self::Error> { Ok(()) }
    }

    let extent = [2200u32, 1440];
    let scale = 1.5f32;
    let vp = [extent[0] as f32 / scale, extent[1] as f32 / scale];
    let frame_ns = 11_111_111u64;
    let r = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let mut rig = ComposedRig::new(&r, extent);
    rig.presenter.set_target_retention(layer_render_wgpu::TargetRetention::Kept);

    let mut session = UiSession::blank_localized(
        DummyRenderer, [vp[0] as u32, vp[1] as u32], Platform::Android, layer_ui::Localizer::shared(UiLanguage::English),
    ).unwrap();
    let _ = session.set_host_attention(true);
    let layout = WorkspacePreset::Painter.layout(Platform::Android);
    let prepared = PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap();
    let _ = session.adopt_workspace(prepared).unwrap();
    let _ = session.finish_workspace_startup();
    let _ = session.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
    let _ = session.set_viewport(vp, extent);
    let all_change = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
    let mut snap_seq = 1u64;
    let mut snap = UiSnapshot::from_state(session.state(), all_change, 0).publish_session(&mut session, all_change, snap_seq);
    let dispatch_snap = |session: &mut UiSession<DummyRenderer>, snap: &mut UiSnapshot, seq: &mut u64, action: UiAction| {
        if let Ok(c) = session.dispatch(action) {
            *seq += 1;
            *snap = snap.clone().publish_session(session, c, *seq);
        }
    };
    let header = measure_header_action(&snap, scale);
    dispatch_snap(&mut session, &mut snap, &mut snap_seq, header);
    let panels = UiAction::MeasurePanels { measurements: measure_panel_batch(&snap, vp, scale, true, 1) };
    dispatch_snap(&mut session, &mut snap, &mut snap_seq, panels);
    let drawers = measure_column_drawers_action(&snap, vp);
    dispatch_snap(&mut session, &mut snap, &mut snap_seq, drawers);

    let mut host = WorkspaceHost::with_platform(Platform::Android);
    host.set_window_chrome(ctk::WindowChromeState::default());
    host.set_accessibility_active(true);
    host.update_snapshot(Arc::new(snap.clone()), 0);

    let mut now_ns = frame_ns;
    let mut scene_seq = 0u64;
    let surround = [0.12, 0.12, 0.14, 1.0];

    let step = |host: &mut WorkspaceHost, rig: &mut ComposedRig, scene_seq: &mut u64, now_ns: u64| {
        let built = host.build_scene(vp, scale, Some(true), now_ns);
        *scene_seq += 1;
        host.record_submitted_scene(*scene_seq);
        let cls = classify_glass(&built.scene, extent);
        let out = rig.present_scene_only(&r, &built.scene, surround, false);
        host.ack_scene_presented(*scene_seq);
        (built.scene, built.actions, built.animating, cls, out)
    };

    for _ in 0..4 {
        let (_, actions, _, _, _) = step(&mut host, &mut rig, &mut scene_seq, now_ns);
        let mut changed = false;
        for action in actions {
            if matches!(action, UiAction::MeasureCanvasBar { .. } | UiAction::MeasureHeader { .. }) {
                dispatch_snap(&mut session, &mut snap, &mut snap_seq, action);
                changed = true;
            }
        }
        if changed { host.update_snapshot(Arc::new(snap.clone()), now_ns); }
        now_ns += frame_ns;
    }
    now_ns += 500_000_000;
    for _ in 0..4 {
        let _ = step(&mut host, &mut rig, &mut scene_seq, now_ns);
        now_ns += frame_ns;
    }

    let tree = host.build_accessibility_tree();
    let more_bounds = tree.nodes.iter()
        .find(|(_, n)| n.author_id() == Some("settings-bar-more"))
        .and_then(|(_, n)| n.bounds())
        .expect("settings-bar-more button");
    let more_pos = [((more_bounds.x0 + more_bounds.x1) * 0.5) as f32, ((more_bounds.y0 + more_bounds.y1) * 0.5) as f32];
    let more_px = Rect::new(
        more_bounds.x0 as f32, more_bounds.y0 as f32,
        (more_bounds.x1 - more_bounds.x0) as f32, (more_bounds.y1 - more_bounds.y0) as f32,
    ).expand(2.0).to_pixel_rect(scale, extent).align_16(extent);

    let touch = PointerSource::Touch { id: 1 };
    let _ = host.dispatch_pointer(PointerEvent::from_source(touch, PointerPhase::Down, more_pos, vp, now_ns));
    for _ in 0..5 {
        let _ = step(&mut host, &mut rig, &mut scene_seq, now_ns);
        now_ns += frame_ns;
    }
    let _ = host.dispatch_pointer(PointerEvent::from_source(touch, PointerPhase::Up, more_pos, vp, now_ns));
    for f in 0..25 {
        let (_, _, animating, cls, out) = step(&mut host, &mut rig, &mut scene_seq, now_ns);
        now_ns += frame_ns;
        if f >= 2 && !cls.elevated.is_empty() {
            for rect in &out.base_damage {
                assert_eq!(
                    more_px.intersect(*rect), *rect,
                    "more.open f={f}: base_damage {rect:?} must stay within changed More button bounds {more_px:?} (all={:?})",
                    out.base_damage
                );
            }
        }
        if !animating && f >= 2 { break; }
    }

    now_ns += 500_000_000;
    let _ = step(&mut host, &mut rig, &mut scene_seq, now_ns);
    now_ns += frame_ns;
    let _ = host.dispatch_pointer(PointerEvent::from_source(touch, PointerPhase::Down, more_pos, vp, now_ns));
    for f in 0..5 {
        let (_, _, _, cls, out) = step(&mut host, &mut rig, &mut scene_seq, now_ns);
        now_ns += frame_ns;
        if f >= 1 && !cls.elevated.is_empty() {
            for rect in &out.base_damage {
                assert_eq!(
                    more_px.intersect(*rect), *rect,
                    "more.close.down f={f}: base_damage {rect:?} must stay within changed More button bounds {more_px:?} (all={:?})",
                    out.base_damage
                );
            }
        }
    }
    let _ = host.dispatch_pointer(PointerEvent::from_source(touch, PointerPhase::Up, more_pos, vp, now_ns));
    for f in 0..25 {
        let (_, _, animating, cls, out) = step(&mut host, &mut rig, &mut scene_seq, now_ns);
        now_ns += frame_ns;
        if !cls.elevated.is_empty() {
            for rect in &out.base_damage {
                assert_eq!(
                    more_px.intersect(*rect), *rect,
                    "more.close.up f={f}: base_damage {rect:?} must stay within changed More button bounds {more_px:?} (all={:?})",
                    out.base_damage
                );
            }
        }
        if !animating && f >= 2 { break; }
    }

    now_ns += 500_000_000;
    let _ = step(&mut host, &mut rig, &mut scene_seq, now_ns);
    now_ns += frame_ns;

    let _ = host.dispatch_pointer(PointerEvent::from_source(touch, PointerPhase::Down, more_pos, vp, now_ns));
    let _ = host.dispatch_pointer(PointerEvent::from_source(touch, PointerPhase::Up, more_pos, vp, now_ns + 1_000_000));
    now_ns += 2_000_000;
    let _ = step(&mut host, &mut rig, &mut scene_seq, now_ns);
    now_ns += frame_ns;
    let (_, _, _, cls1, _) = step(&mut host, &mut rig, &mut scene_seq, now_ns);
    assert!(!cls1.elevated.is_empty(), "More popover must be elevated on frame 1");
    let blur_after_open_warm = rig.presenter.elevated_backdrop_frames()[0];
    assert!(blur_after_open_warm >= 1, "initial More open must warm elevated blur");
    now_ns += frame_ns;

    let pop_min_x = cls1.elevated[0].masks.iter().filter_map(|m| match m.shape {
        ctk_render::BackdropMaskShape::Rounded { bounds, .. } => Some(bounds[0].floor() as u32),
        _ => None,
    }).min().expect("popover mask");
    let main_btn = host.target_rect(layer_ui_app::TargetQuery::MainMenu).expect("Main Menu button");
    let header_pt = [main_btn.x + main_btn.width * 0.5, main_btn.y + main_btn.height * 0.5];
    let mouse = Some(PointerSource::Mouse { button: ctk::MouseButton::Primary });
    let mut saw_header_change = false;
    for f in 2..16 {
        if f == 4 {
            let _ = host.pointer_hover_with(Some(header_pt), mouse, Default::default(), now_ns);
        }
        let (_, _, animating, cls, out) = step(&mut host, &mut rig, &mut scene_seq, now_ns);
        now_ns += frame_ns;
        if !cls.elevated.is_empty() {
            if !out.base_damage.is_empty() {
                saw_header_change = true;
                for rect in &out.base_damage {
                    assert!(
                        rect.max_y() < 120,
                        "More open f={f} with only distant header hover must keep base_damage in header: {rect:?}"
                    );
                }
            }
            assert_eq!(
                rig.presenter.elevated_backdrop_frames()[0], blur_after_open_warm,
                "More open f={f} with no base change within reach must not re-blur elevated glass: base_dmg={:?}",
                out.base_damage
            );
        }
        if !animating && f >= 6 { break; }
    }
    assert!(saw_header_change, "hovering distant header button must exercise base filtering during More open");

    now_ns += 500_000_000;
    let _ = step(&mut host, &mut rig, &mut scene_seq, now_ns);
    now_ns += frame_ns;
    let blur_after_settle = rig.presenter.elevated_backdrop_frames()[0];
    let left_bar_pt = [520.0f32, more_pos[1]];
    let _ = host.pointer_hover_with(Some(left_bar_pt), mouse, Default::default(), now_ns);
    let mut saw_left_bar_change = false;
    for f in 0..8 {
        let (_, _, animating, cls, out) = step(&mut host, &mut rig, &mut scene_seq, now_ns);
        now_ns += frame_ns;
        if !cls.elevated.is_empty() {
            if !out.base_damage.is_empty() {
                saw_left_bar_change = true;
                for rect in &out.base_damage {
                    assert!(
                        rect.max_x() + 58 < pop_min_x,
                        "settled left-bar hover f={f} must keep base_damage outside popover blur reach (pop_min_x={pop_min_x}): {rect:?}"
                    );
                }
            }
            assert_eq!(
                rig.presenter.elevated_backdrop_frames()[0], blur_after_settle,
                "settled left-bar hover f={f} outside blur reach must not re-blur elevated glass: base_dmg={:?}",
                out.base_damage
            );
        }
        if !animating && f >= 2 { break; }
    }
    assert!(saw_left_bar_change, "hovering far-left Settings Bar slider must exercise QuadSdf bounds without SHADOW_REACH");
}

#[test]
fn header_glass_tile_press_holds_hover_glass_without_dips_across_extremes_midtones_and_reduced_motion() {
    use layer_ui_kit::components::controls::ControlGlyph;
    use layer_ui_kit::components::header::{HeaderToolTileSpec, paint_header_tool_tile};
    use layer_ui_kit::components::surface::header_pill;
    use layer_ui_kit::{CapySurface, CapyTheme};

    let extent = [240u32, 100];
    let vp = [extent[0] as f32, extent[1] as f32];
    let tile_rect = Rect::new(32.0, 26.0, 48.0, 48.0);
    let neighbor_rect = Rect::new(136.0, 26.0, 48.0, 48.0);
    let tile_sample = [40u32, 50];
    let neighbor_sample = [144u32, 50];
    let luma = |px: [u8; 4]| 0.2126 * f32::from(px[0]) + 0.7152 * f32::from(px[1]) + 0.0722 * f32::from(px[2]);

    struct TileRig {
        tile: Rect,
        neighbor: Rect,
    }
    impl ctk::Component for TileRig {
        type Key = u8;
        type BuildCtx<'a> = CapyTheme;
        type EventCtx<'a> = ();
        type Target = u8;
        type Msg = ();
        fn key(&self) -> u8 { 1 }
        fn build(&mut self, inputs: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut ctk::PaintCtx<'_, u8, u8>) {
            let theme = *inputs.current_frame();
            let st = out.interaction_for_owned(&1u8, &1u8, None);
            out.press_surface("tile", self.tile, st, theme.press(), |out, st| {
                header_pill(out, &theme, CapySurface::HeaderBar, self.tile, Radii::capsule(self.tile));
                paint_header_tool_tile(out, &theme, &HeaderToolTileSpec {
                    rect: self.tile,
                    glyph: ControlGlyph::static_symbol("settings"),
                    icon_size: 16.0,
                    state: st,
                    drawer_source: None,
                    group_marker_content: None,
                    on_title_bar: true,
                });
            });
            out.hit_unconditional(self.tile, 1u8);
            let nb = out.interaction_for_owned(&1u8, &2u8, None);
            header_pill(out, &theme, CapySurface::HeaderBar, self.neighbor, Radii::capsule(self.neighbor));
            paint_header_tool_tile(out, &theme, &HeaderToolTileSpec {
                rect: self.neighbor,
                glyph: ControlGlyph::static_symbol("settings"),
                icon_size: 16.0,
                state: nb,
                drawer_source: None,
                group_marker_content: None,
                on_title_bar: true,
            });
            out.hit_unconditional(self.neighbor, 2u8);
        }
        fn handle(
            &mut self, _: &mut (), _: Option<&ctk::RoutedHit<u8, u8>>, _: Rect,
            input: ctk::ComponentInput<'_, u8, u8>,
        ) -> ctk::Update<()> {
            match input {
                ctk::ComponentInput::Pointer(ev, _) if ev.phase == ctk::PointerPhase::Down => ctk::Update::consumed().with_capture(),
                ctk::ComponentInput::Pointer(ev, _) if ev.phase == ctk::PointerPhase::Up => ctk::Update::consumed().with_release(),
                _ => ctk::Update::ignored(),
            }
        }
    }

    let center = [tile_rect.x + tile_rect.width * 0.5, tile_rect.y + tile_rect.height * 0.5];
    let backdrops: [(&str, [u8; 4]); 5] = [
        ("white", [255, 255, 255, 255]),
        ("black", [0, 0, 0, 255]),
        ("near-black", [24, 24, 24, 255]),
        ("dark-surround", [51, 51, 51, 255]),
        ("midtone-depth38", [129, 129, 129, 255]),
    ];

    for (bg_name, bg_rgba) in backdrops {
        let r = rasterizer_with_artwork(extent, |_, _| bg_rgba);
        let mut rig = ComposedRig::new(&r, extent);
        let surround = [
            f32::from(bg_rgba[0]) / 255.0,
            f32::from(bg_rgba[1]) / 255.0,
            f32::from(bg_rgba[2]) / 255.0,
            1.0,
        ];
        for (theme_name, theme) in [("light", CapyTheme::light_default()), ("dark", CapyTheme::dark_default())] {
            for reduced in [false, true] {
                let mut comps = ctk::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
                comps.set_reduced_motion(reduced);
                comps.push(TileRig { tile: tile_rect, neighbor: neighbor_rect });
                let mut damage = ctk::PodDamageTracker::default();
                let mut motion = ctk::CompositorMotionState::new();
                let mut render = |comps: &mut ctk::Components<TileRig>, now_ns: u64| {
                    let mut asm = ctk::SceneAssembly::new(TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
                    comps.build_selected(&theme, (vp, 1.0), now_ns, &mut asm.splice_target(), |_| true, |_, _, _| {});
                    let scales = asm.declared_scales.len();
                    let (scene, hits) = asm.finalize(vp, 0, true, now_ns, &mut damage, &mut motion);
                    let (_, bytes) = rig.present_scene(&r, &scene, surround, false);
                    let t_luma = luma(px_at(&bytes, extent[0], tile_sample[0], tile_sample[1]));
                    let n_luma = luma(px_at(&bytes, extent[0], neighbor_sample[0], neighbor_sample[1]));
                    (t_luma, n_luma, scales, hits)
                };

                let (rest_l, nb_rest, _, _) = render(&mut comps, 0);
                comps.set_hover(Some((1, 1)));
                let _ = render(&mut comps, 100_000_000);
                let (hover_l, nb_hover, _, hits) = render(&mut comps, 400_000_000);
                assert!((nb_hover - nb_rest).abs() <= 1.0, "{theme_name}/{bg_name} reduced={reduced}: neighbor shifted on hover");
                let delta_h = hover_l - rest_l;
                let near_zero_black = theme_name == "dark" && bg_name == "black";
                let min_hover = if near_zero_black { 0.5 } else { 3.0 };
                assert!(delta_h.abs() >= min_hover, "{theme_name}/{bg_name} reduced={reduced}: hover must change luminance ({rest_l:.1} -> {hover_l:.1})");

                let down = ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Down, center, vp, 410_000_000);
                let _ = comps.route_pointer(&mut (), &hits, down);
                let mut press_l = hover_l;
                let mut saw_press_scale = false;
                for ms in [410u64, 445, 485, 525, 650] {
                    let (cur, nb, scales, _) = render(&mut comps, ms * 1_000_000);
                    saw_press_scale |= scales > 0;
                    assert!((nb - nb_rest).abs() <= 1.0, "{theme_name}/{bg_name} reduced={reduced} t={ms}: neighbor shifted during press");
                    assert!(
                        (cur - hover_l).abs() <= 1.5,
                        "{theme_name}/{bg_name} reduced={reduced} t={ms}: press dipped or reversed away from held hover (rest={rest_l:.1}, hover={hover_l:.1}, cur={cur:.1})"
                    );
                    press_l = cur;
                }
                assert_eq!(saw_press_scale, !reduced, "{theme_name}/{bg_name} reduced={reduced}: shrink-on-press emphasis");
                assert!(
                    (press_l - rest_l).abs() >= min_hover,
                    "{theme_name}/{bg_name} reduced={reduced}: press keeps visible feedback from rest ({rest_l:.1} -> {press_l:.1})"
                );

                let up = ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Up, center, vp, 700_000_000);
                let _ = comps.route_pointer(&mut (), &hits, up);
                let _ = render(&mut comps, 700_000_000);
                for ms in [760u64, 950] {
                    let (cur, nb, _, _) = render(&mut comps, ms * 1_000_000);
                    assert!((nb - nb_rest).abs() <= 1.0, "{theme_name}/{bg_name} reduced={reduced} t={ms}: neighbor shifted on release");
                    assert!(
                        (cur - hover_l).abs() <= 1.5,
                        "{theme_name}/{bg_name} reduced={reduced} t={ms}: release dipped away from hover (hover={hover_l:.1}, cur={cur:.1})"
                    );
                }

                let re_down = ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Down, center, vp, 1_000_000_000);
                let _ = comps.route_pointer(&mut (), &hits, re_down);
                let _ = render(&mut comps, 1_000_000_000);
                let (re_press, nb_re, _, _) = render(&mut comps, 1_250_000_000);
                assert!((nb_re - nb_rest).abs() <= 1.0);
                assert!(
                    (re_press - hover_l).abs() <= 1.5,
                    "{theme_name}/{bg_name} reduced={reduced}: re-entry press mismatch ({re_press:.1} vs {hover_l:.1})"
                );
            }
        }
    }
}
