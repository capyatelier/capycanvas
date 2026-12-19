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
        BackdropMaskShape::Triangle { points, exterior } => BackdropRegion::triangle(points, exterior),
        BackdropMaskShape::Arc { center, radius, band, start, sweep, round_caps } => {
            BackdropRegion::arc(center, radius, band, start, sweep).with_round_caps(round_caps)
        }
    }
    .with_strength(m.strength)
    .with_probe(m.probe)
    .with_mesh_id(m.mesh_id);
    let r = if m.clip_rect[2] > 0. && m.clip_rect[3] > 0. {
        r.with_clip(m.clip_rect, m.clip_radii)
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
        let ui = UiRenderer::new(device, queue, CHROME_FORMAT, SurfaceColorSpace::Srgb, None);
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

    fn present_scene(
        &mut self,
        r: &WgpuRasterizer,
        scene: &SceneTransaction,
        surround: [f32; 4],
        hold: bool,
    ) -> (ctk_render::LayerRenderOutput, Vec<u8>) {
        let device = r.device();
        let queue = r.queue();
        let classified = classify_glass(scene, self.extent);
        let elev_count = classified.elevated.len();
        let (slot_idx, base_tex, elev_texs, age) = self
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
            1.0,
            0.0,
            None,
            &out.base_damage,
            &out.elevated_damage,
            base_cov,
            Vec::new(),
            None,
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
        let px = readback_rgba8(device, queue, &self.surface, self.extent);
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
    let (slot0, base0, elev0, age0) = chrome.acquire_layers(device, 1).unwrap();
    let bv0 = base0.create_view(&Default::default());
    let ev0 = [elev0[0].create_view(&Default::default())];
    driver.render_layers(device, queue, slot0, &bv0, &ev0, extent, age0, Some(&s_red));
    chrome.publish(&base0, vec![ctk_render::ElevatedChromeLayer { texture: elev0[0].clone(), coverage: vec![PixelRect::full(extent)] }], 1, extent, 1.0, 0.0, None, &[], &[], vec![PixelRect::full(extent)], Vec::new(), None, false);
    let leased_n = chrome.latest().unwrap();
    let before_n = readback_rgba8(device, queue, &leased_n.elevated[0].texture, extent);

    let (slot1, base1, elev1, age1) = chrome.acquire_layers(device, 1).unwrap();
    assert_ne!(slot0, slot1);
    assert!(elev1[0] != leased_n.elevated[0].texture);
    let bv1 = base1.create_view(&Default::default());
    let ev1 = [elev1[0].create_view(&Default::default())];
    driver.render_layers(device, queue, slot1, &bv1, &ev1, extent, age1, Some(&s_blue));
    chrome.publish(&base1, vec![ctk_render::ElevatedChromeLayer { texture: elev1[0].clone(), coverage: vec![PixelRect::full(extent)] }], 1, extent, 1.0, 0.0, None, &[], &[], vec![PixelRect::full(extent)], Vec::new(), None, false);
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
        let (slot, base, elev, age) = chrome.acquire_layers(device, 1).unwrap();
        let bv = base.create_view(&Default::default());
        let ev = [elev[0].create_view(&Default::default())];
        let out = driver.render_layers(device, queue, slot, &bv, &ev, extent, age, Some(tx));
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
    fresh_label_driver.render_layers(device, queue, 0, &fbv, &fev, extent, 0, Some(&s_label_full));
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
    fresh_count_driver.render_layers(device, queue, 0, &fcbv, &fcev, extent, 0, Some(&s_count_full));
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
    let (slot0, base0, elev0, _) = chrome.acquire_layers(device, 1).unwrap();
    chrome.publish(&base0, vec![ctk_render::ElevatedChromeLayer { texture: elev0[0].clone(), coverage: vec![PixelRect::full(hi_res)] }], 1, hi_res, 1.0, 0.0, None, &[], &[], vec![PixelRect::full(hi_res)], Vec::new(), None, false);
    let (slot1, base1, elev1, _) = chrome.acquire_layers(device, 1).unwrap();
    assert_ne!(slot0, slot1);
    chrome.publish(&base1, vec![ctk_render::ElevatedChromeLayer { texture: elev1[0].clone(), coverage: vec![PixelRect::full(hi_res)] }], 1, hi_res, 1.0, 0.0, None, &[], &[], vec![PixelRect::full(hi_res)], Vec::new(), None, false);
    assert_eq!(chrome.elevated_bytes(), 2 * 2560 * 1600 * 4);
    for _ in 0..7 {
        let (_, b, e, _) = chrome.acquire_layers(device, 0).unwrap();
        assert!(e.is_empty());
        chrome.publish(&b, Vec::new(), 1, hi_res, 1.0, 0.0, None, &[], &[], vec![PixelRect::full(hi_res)], Vec::new(), None, false);
        assert_eq!(chrome.elevated_bytes(), 2 * 2560 * 1600 * 4);
    }
    let (_, b, _, _) = chrome.acquire_layers(device, 0).unwrap();
    chrome.publish(&b, Vec::new(), 1, hi_res, 1.0, 0.0, None, &[], &[], vec![PixelRect::full(hi_res)], Vec::new(), None, false);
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
