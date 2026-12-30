use ctk_render::{BackdropMaskShape, CompositorDriver, SurfaceColorSpace, UiRenderer, classify_glass};
use ctk_scene::{
    ClipTree, ContrastSide, DisplayList, DrawCmd, EffectId, EffectTree, GlassContrast, GlassMode,
    Radii, Rect, SceneTransaction, ShapeKind, Size, StrokeAlign, TransformId, TransformTree,
};
use layer_core::authored::{Artwork, SceneIndex, SceneView};
use layer_render::{CanvasRenderer, FramePacket, ViewState};
use layer_render_wgpu::{BackdropBlurStyle, BackdropRegion, ViewportPresenter, WgpuRasterizer};
use layer_ui::{
    BubbleAction, BubbleGrab, ContactPhase, Localizer, Platform, PreparedWorkspace,
    ToolVariant, UiAction, UiChange, UiLanguage, UiSession, UiSnapshot, WorkspaceCapture,
    WorkspacePreset, regions,
};
use layer_ui_app::{TargetQuery, WorkspaceHost};
use std::sync::Arc;

fn snap_from<R: CanvasRenderer>(session: &mut UiSession<R>, prev: Option<&UiSnapshot>, seq: u64) -> Arc<UiSnapshot> {
    let change = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
    let next = match prev {
        Some(p) => p.publish_session(session, change, seq),
        None => UiSnapshot::from_state(session.state(), change, 0).publish_session(session, change, seq),
    };
    Arc::new(next)
}

fn readback_rgba8(device: &wgpu::Device, queue: &wgpu::Queue, tex: &wgpu::Texture, extent: [u32; 2]) -> Vec<u8> {
    let bpr = (extent[0] * 4).next_multiple_of(256);
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("landing_a readback"),
        size: u64::from(bpr) * u64::from(extent[1]),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&Default::default());
    enc.copy_texture_to_buffer(
        tex.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buf,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bpr), rows_per_image: None },
        },
        wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
    );
    queue.submit(Some(enc.finish()));
    let slice = buf.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| { let _ = tx.send(r); });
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

fn make_tex(device: &wgpu::Device, extent: [u32; 2], label: &str) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = tex.create_view(&Default::default());
    (tex, view)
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

#[test]
fn moving_panel_bridge_hover_bubble_and_crossfade_emit_presenter_masks_without_ui_glass_draws() {
    let vp = [1400.0f32, 900.0];
    let extent = [1400u32, 900u32];
    let mut session = UiSession::blank_localized(
        WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU"),
        [1400, 900],
        Platform::Gtk,
        Localizer::shared(UiLanguage::English),
    )
    .unwrap();
    let layout = WorkspacePreset::Illustrator.layout(Platform::Gtk);
    let prepared = PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap();
    let _ = session.adopt_workspace(prepared).unwrap();
    let _ = session.finish_workspace_startup();
    let _ = session.set_host_attention(true);
    let _ = session.dispatch(UiAction::Bubble {
        action: BubbleAction::Drag {
            grab: BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: 1 } },
            phase: ContactPhase::Down,
            position: [120.0, 200.0],
            viewport: vp,
            velocity: None,
            drop_under: layer_ui::DropSurface::Canvas,
        },
    });
    let _ = session.dispatch(UiAction::Bubble {
        action: BubbleAction::Drag {
            grab: BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: 1 } },
            phase: ContactPhase::Move,
            position: [480.0, 360.0],
            viewport: vp,
            velocity: None,
            drop_under: layer_ui::DropSurface::Canvas,
        },
    });
    let _ = session.dispatch(UiAction::Bubble {
        action: BubbleAction::Drag {
            grab: BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: 1 } },
            phase: ContactPhase::Up,
            position: [480.0, 360.0],
            viewport: vp,
            velocity: None,
            drop_under: layer_ui::DropSurface::Canvas,
        },
    });

    let mut host = WorkspaceHost::new();
    let s0 = snap_from(&mut session, None, 1);
    host.update_snapshot(s0.clone(), 0);
    let rest = host.build_scene(vp, 1.0, Some(true), 0);
    let rest_cls = classify_glass(&rest.scene, extent);
    assert!(rest_cls.elevated.is_empty(), "resting Illustrator has 0 elevated layers");
    assert!(rest_cls.masks.iter().any(|m| matches!(m.shape, BackdropMaskShape::Triangle { .. })), "bridge emits presenter triangle masks");
    assert!(rest_cls.masks.iter().any(|m| matches!(m.shape, BackdropMaskShape::Arc { .. })), "bubble emits presenter arc masks");

    let edge = host.target_rect(TargetQuery::RightColumnEdge).expect("right column edge");
    let start = [edge.x + edge.width * 0.5, edge.y + edge.height * 0.5];
    let _ = host.dispatch_pointer(ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Down, start, vp, 10_000_000));
    let _ = host.dispatch_pointer(ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Move, [start[0] - 48.0, start[1]], vp, 26_000_000));
    let moving_col = host.build_scene(vp, 1.0, Some(true), 26_000_000);
    let moving_cls = classify_glass(&moving_col.scene, extent);
    assert!(moving_cls.elevated.is_empty(), "moving column + bridge emit 0 elevated layers");
    assert!(moving_cls.masks.iter().any(|m| matches!(m.shape, BackdropMaskShape::Triangle { .. })), "moving bridge stays presenter-owned");
    let _ = host.dispatch_pointer(ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Up, [start[0] - 48.0, start[1]], vp, 42_000_000));
    let _ = host.build_scene(vp, 1.0, Some(true), 42_000_000);

    let close = host.target_rect(TargetQuery::WindowControl(ctk::WindowControlButton::Close)).expect("close control");
    let _ = host.pointer_hover_with(Some([close.x + close.width * 0.5, close.y + close.height * 0.5]), None, Default::default(), 60_000_000);
    let hovered = host.build_scene(vp, 1.0, Some(true), 60_000_000);
    let hover_cls = classify_glass(&hovered.scene, extent);
    assert!(hover_cls.elevated.is_empty(), "header hover stays in base layer");
    assert!(
        hover_cls.masks.iter().any(|m| m.contrast.is_some_and(|c| c.step.is_some()) && m.strength > 0.0),
        "header hover emits stepped contrast presenter mask"
    );

    let mut plain_and_hover = DisplayList::new(Size::new(128.0, 64.0), 1.0);
    let mut effects = EffectTree::new();
    let half_eff = effects.push(Some(EffectId::ROOT), 0.6);
    let rule = GlassContrast {
        ink: 0.302748, side: ContrastSide::Lighter, gap: 0.32, floor: 0.32,
        headroom: 0.0, chroma_falloff: 0.6, chroma_cut: 0.0, step: None,
    };
    plain_and_hover.push(DrawCmd::GlassArc {
        center: [32.0, 32.0], radius: 16.0, thickness: 8.0, start_angle: 0.0, sweep_angle: 2.0,
        round_caps: true, align: StrokeAlign::Center, tint: [0.2, 0.2, 0.2, 0.15], contrast: None,
        mode: GlassMode::CanvasBlur, transform: TransformId::ROOT, clip: None, effect: half_eff,
    });
    plain_and_hover.push(DrawCmd::GlassPanel {
        rect: Rect::new(64.0, 12.0, 48.0, 40.0), radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
        tint: [0.9, 0.9, 0.9, 0.5], border_color: [0.0; 4], border_width: 0.0,
        mode: GlassMode::CanvasBlur, contrast: Some(rule), transform: TransformId::ROOT, clip: None, effect: half_eff,
    });
    let mut transforms = TransformTree::new();
    transforms.resolve();
    let strength_tx = SceneTransaction {
        display_list: Arc::new(plain_and_hover), transforms, clips: ClipTree::new(), effects,
        scrolls: Default::default(), hit_regions: Default::default(), dirty_rects: Vec::new(), full_redraw: true,
    };
    let strength_cls = classify_glass(&strength_tx, [128, 64]);
    assert_eq!(strength_cls.masks.len(), 2);
    assert!((strength_cls.masks[0].strength - 0.6).abs() < 1e-4, "plain glass strength equals opacity, not opacity*tint.a: {}", strength_cls.masks[0].strength);
    assert!((strength_cls.masks[1].strength - 0.3).abs() < 1e-4, "contrast glass strength equals opacity*tint.a: {}", strength_cls.masks[1].strength);

    let mut rasterizer = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let small = [128u32, 64u32];
    let mut art = Artwork::new(small).unwrap();
    let mut builder = layer_core::color::source::SourceBuilder::new(
        small,
        layer_core::color::source::SourceInterpretation {
            channels: layer_core::color::source::SourceChannels::Rgba,
            depth: layer_core::color::SampleDepth::U8,
            profile: Default::default(),
            profile_assumed: false,
        },
        layer_core::ProjectLimits::default().asset_bytes as usize,
    ).unwrap();
    let white_row: Vec<u8> = std::iter::repeat_n([255u8, 255, 255, 255], small[0] as usize).flatten().collect();
    for _ in 0..small[1] {
        builder.push_row(&white_row).unwrap();
    }
    let white_src = Arc::new(builder.finish().unwrap());
    let paint = art.paint.insert(
        layer_core::PortableId::random(),
        layer_core::PaintSource {
            domain: small,
            raster: Default::default(),
            base: Some(layer_core::PaintBase::new(white_src.into())),
            operations: Arc::default(),
        },
    ).unwrap();
    let occ = art.occurrences.insert(
        layer_core::PortableId::random(),
        layer_core::Occurrence::new(layer_core::OccurrenceContent::Paint(paint), "White"),
    ).unwrap();
    let root = art.compositions.get(art.root).unwrap().result;
    art.stacks.get_mut(root).unwrap().entries = vec![occ];
    let index = Arc::new(SceneIndex::build(&art).unwrap());
    let mut presenter = ViewportPresenter::for_renderer(&rasterizer, wgpu::TextureFormat::Rgba8Unorm);
    let mut driver = CompositorDriver::new(
        rasterizer.device(),
        rasterizer.queue(),
        UiRenderer::with_pipeline_host(rasterizer.device(), rasterizer.queue(), wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None, ctk_render::PipelineHost::default().with_corner_curve(layer_ui::CAPY_CORNER_CURVE)),
    );
    let (chrome_tex, chrome_view) = make_tex(rasterizer.device(), small, "zero_glass_chrome");
    driver.render(rasterizer.device(), rasterizer.queue(), &chrome_view, small, 0, Some(&strength_tx));
    let chrome_px = readback_rgba8(rasterizer.device(), rasterizer.queue(), &chrome_tex, small);
    let contrast_center = &chrome_px[((32 * small[0] + 88) * 4) as usize..][..4];
    assert_eq!(contrast_center, [0, 0, 0, 0], "presenter-owned contrast hover leaves chrome transparent (0 UI GLASS_WGSL draws)");

    let dark_rule = GlassContrast {
        ink: 0.985383, side: ContrastSide::Darker, gap: 0.32, floor: 0.32,
        headroom: 0.0, chroma_falloff: 0.6, chroma_cut: 0.0, step: None,
    };
    let clipped_region = BackdropRegion::rounded([8., 8., 112., 48.], [4.; 4], BackdropRegion::SQUIRCLE)
        .with_contrast(dark_rule.rule(), dark_rule.options())
        .with_clip([8., 8., 48., 48.], [0.; 4]);
    let (surf_tex, surf_view) = make_tex(rasterizer.device(), small, "clipped_solid_surf");
    let view = ViewState { width_px: small[0], height_px: small[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let packet = FramePacket {
        restore_rasters: &[],
        stamp_publication: None,
        time_seconds: 0.0,
        view,
        document_extent: small,
        scene: SceneView::new(&art, &index),
        inspect_mask: None,
        selection_overlays: None,
        dabs: &[],
        dab_batches: &[],
        reset_layers: true,
        commit_rasters: true,
        composite_all: true,
        blend_space: layer_core::BlendSpace::Linear,
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while !rasterizer.poll_startup().unwrap().complete {
        assert!(std::time::Instant::now() < deadline, "rasterizer startup timed out");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    rasterizer.submit(packet).unwrap();
    loop {
        rasterizer.poll_pending(view).unwrap();
        let idle = FramePacket {
            restore_rasters: &[],
            stamp_publication: None,
            time_seconds: 0.0,
            view,
            document_extent: small,
            scene: SceneView::new(&art, &index),
            inspect_mask: None,
            selection_overlays: None,
            dabs: &[],
            dab_batches: &[],
            reset_layers: false,
            commit_rasters: true,
            composite_all: false,
            blend_space: layer_core::BlendSpace::Linear,
        };
        rasterizer.submit(idle).unwrap();
        rasterizer.wait_idle().unwrap();
        if rasterizer.has_presentable_frame() {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "white paper frame timed out");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    presenter.set_backdrop(&rasterizer, &[clipped_region], BackdropBlurStyle::default(), false);
    pollster::block_on(presenter.prepare(&rasterizer)).unwrap();
    presenter.present(&rasterizer, &surf_view, view, [0., 0., 0., 1.]).unwrap();
    let surf_px = readback_rgba8(rasterizer.device(), rasterizer.queue(), &surf_tex, small);
    let unclipped_art = &surf_px[((32 * small[0] + 96) * 4) as usize..][..4];
    assert!(unclipped_art[0] > 250 && unclipped_art[1] > 250 && unclipped_art[2] > 250, "clipped solid() must not skip white paper artwork outside clip: {unclipped_art:?}");
    let inside_glass = &surf_px[((32 * small[0] + 28) * 4) as usize..][..4];
    assert!(inside_glass[0] > 100 && inside_glass[0] < 200, "inside clip renders dark contrast glass over white paper: {inside_glass:?}");

    use ctk_headless::{HeadlessRuntimePlatform, HeadlessWindowConfig, PresentationMode};
    use ctk_runtime::app::CtkAppHost;
    use ctk_runtime::pacing::NullPresentationClock;
    use ctk_runtime::platform::ShellLaunchConfig;
    use ctk_runtime::state::ActionSink;
    use ctk_runtime::ui::{AppEvent, AppInput, BuiltAppScene, CtkApp, InputOutcome, NotifyOutcome};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    struct CrossFadeApp(Arc<AtomicBool>, GlassContrast);
    impl CtkApp for CrossFadeApp {
        type Snapshot = ();
        type Query = ();
        type Action = ();
        fn initial_accessibility_tree(&self) -> accesskit::TreeUpdate {
            accesskit::TreeUpdate {
                nodes: vec![(accesskit::NodeId(1), accesskit::Node::new(accesskit::Role::Window))],
                tree: Some(accesskit::TreeInfo::new(accesskit::NodeId(1))),
                tree_id: accesskit::TreeId::ROOT,
                focus: accesskit::NodeId(1),
            }
        }
        fn handle_input(&mut self, _: AppInput) -> InputOutcome<Self::Action> { InputOutcome::default() }
        fn notify(&mut self, event: AppEvent<Self::Snapshot, Self::Query>) -> NotifyOutcome<Self::Action> {
            let rebuild = matches!(event, AppEvent::Snapshot { .. });
            NotifyOutcome { dirty: ctk_runtime::ui::AppDirty { rebuild, ..Default::default() }, ..Default::default() }
        }
        fn build_a11y_tree(&mut self) -> accesskit::TreeUpdate { self.initial_accessibility_tree() }
        fn build_scene(&mut self, viewport: [f32; 2], scale: f32, _now_ns: u64) -> BuiltAppScene<Self::Action> {
            let switched = self.0.load(Ordering::Acquire);
            let mut list = DisplayList::new(Size::new(viewport[0], viewport[1]), scale);
            let rect = if switched { Rect::new(140., 20., 60., 60.) } else { Rect::new(20., 20., 60., 60.) };
            list.push(DrawCmd::GlassPanel {
                rect, radii: Radii::uniform(8.), shape: ShapeKind::Squircle, tint: [0.9, 0.9, 0.9, 1.],
                border_color: [0.; 4], border_width: 0., mode: GlassMode::CanvasBlur, contrast: Some(self.1),
                transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
            });
            let mut transforms = TransformTree::new();
            transforms.resolve();
            let mut motion = ctk::CompositorMotionState::default();
            if switched {
                motion.request_cross_fade(ctk::MotionTokens::DEFAULT.cross_fade(), 1);
            }
            BuiltAppScene {
                content_gesture: None,
                scene: SceneTransaction {
                    display_list: Arc::new(list), transforms, clips: ClipTree::new(), effects: EffectTree::new(),
                    scrolls: Default::default(), hit_regions: Default::default(), dirty_rects: Vec::new(), full_redraw: true,
                },
                motion,
                animating: false,
                chrome_backdrop: Some(Arc::new(ctk_render::ChromeBackdrop {
                    revision: 1, document: [1; 16], surround: [0.; 4], blur_levels: 3, blur_offset: 2.9, regions: Vec::new(), elevated: Vec::new(),
                    still: None, blurs_artwork: false,
                })),
                glass_still: None,
                hides_content: false,
                covers_canvas: false,
                effects: Vec::new(),
                ime_active: false,
                a11y_changed: false,
                direct_scroll_targets: Vec::new(),
                actions: Vec::new(),
            }
        }
    }
    struct NoopSink;
    impl ActionSink<()> for NoopSink {
        fn send_action(&self, _: ()) {}
        fn on_request_close(&self) {}
    }
    struct NoopContentSink;
    impl ctk_runtime::router::ContentEventSink for NoopContentSink {
        fn on_content_event(&self, _: ctk_runtime::router::RoutedContentEvent) {}
    }
    let switched = Arc::new(AtomicBool::new(false));
    let (platform, ctrl_rx) = HeadlessRuntimePlatform::new(
        HeadlessWindowConfig::default()
            .with_initial_size([240, 120])
            .with_refresh_hz(60.0)
            .with_presentation_mode(PresentationMode::Auto),
    );
    let canvas_platform = layer_canvas_host::platform::CanvasPlatform::test();
    let localization = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let gpu = pollster::block_on(layer_host::gpu::process_gpu_headless(
        &canvas_platform.create_instance(),
        &localization,
        layer_host::gpu::AdapterChoice::Request(wgpu::PowerPreference::HighPerformance),
    )).unwrap();
    let (mut runtime_host, _) = CtkAppHost::launch(
        ShellLaunchConfig { app_id: "test".into(), title: "test".into(), initial_size: [240, 120], min_size: [240, 120] },
        CrossFadeApp(Arc::clone(&switched), rule),
        Arc::new(NoopSink),
        Arc::new(layer_ui_owner::CapyGpuFactory(canvas_platform)),
        Arc::new(NullPresentationClock),
        Arc::new(|| 0.0),
        platform,
    ).unwrap();
    runtime_host.bind_content_sink(Arc::new(NoopContentSink));
    let ctrl = ctrl_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let published = Arc::new(std::sync::Mutex::new(Vec::<(u64, Vec<f32>)>::new()));
    let published_cb = Arc::clone(&published);
    let chrome_for_present = Arc::clone(&runtime_host.shared.composed_chrome);
    runtime_host.shared.composed_chrome.present_with(Arc::new(move || {
        if let Some(f) = chrome_for_present.latest() {
            if let Some(b) = f.backdrop.as_ref() {
                published_cb.lock().unwrap().push((f.revision, b.regions.iter().map(|r| r.strength).collect()));
            }
            chrome_for_present.commit_configure(f.geometry, f.physical);
            chrome_for_present.request_feedback(f.feedback);
        }
    }));
    runtime_host.shared.composed_chrome.open_canvas_gpu(Ok(ctk_render::CanvasGpu {
        adapter: gpu.factory.adapter().clone(), device: gpu.factory.device().clone(), queue: gpu.factory.queue().clone(),
    }));
    type PublishedFrame = (u64, Vec<f32>);
    let wait_until = |pred: &dyn Fn(&[PublishedFrame]) -> bool, msg: &str| {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            ctrl.wake_wakers();
            ctrl.sync_shell();
            if pred(&published.lock().unwrap()) { return; }
            assert!(std::time::Instant::now() < deadline, "{msg}: published={:?}", *published.lock().unwrap());
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    wait_until(&|p| !p.is_empty(), "initial frame timed out");
    assert_eq!(published.lock().unwrap()[0].1.len(), 1);
    let before_switch = published.lock().unwrap().len();
    switched.store(true, Ordering::Release);
    let _ = runtime_host.ui_tx.send(ctk_runtime::state::UiMsg::Snapshot(Arc::new(())));
    wait_until(
        &|p| {
            let tail = &p[before_switch..];
            tail.iter().any(|(_, s)| s.len() == 2) && tail.last().is_some_and(|(_, s)| s.len() == 1)
        },
        "cross-fade did not start and settle",
    );
    let tail: Vec<_> = published.lock().unwrap()[before_switch..].to_vec();
    assert!(
        tail.first().is_some_and(|(_, s)| s.len() == 2 && s[0] > 0.0 && s[0] < 1.0),
        "first cross-fade frame must step past 1.0 outgoing opacity: tail={tail:?}"
    );
    assert_eq!(tail.last().unwrap().1.len(), 1, "outgoing masks clear once cross-fade ends");
    drop(ctrl);
    runtime_host.finish_shutdown();
}

#[test]
fn selective_punch_measures_edge_error_on_fractional_tab_concave_foot_and_hover_over_border() {
    let rasterizer = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let device = rasterizer.device();
    let queue = rasterizer.queue();
    let extent = [128u32, 64u32];
    let rule = GlassContrast {
        ink: 0.302748, side: ContrastSide::Lighter, gap: 0.58, floor: 0.58,
        headroom: 0.0, chroma_falloff: 0.6, chroma_cut: 0.0, step: None,
    };
    let mut driver = CompositorDriver::new(
        device,
        queue,
        UiRenderer::with_pipeline_host(device, queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None, ctk_render::PipelineHost::default().with_corner_curve(layer_ui::CAPY_CORNER_CURVE)),
    );
    let mut presenter = ViewportPresenter::for_renderer(&rasterizer, wgpu::TextureFormat::Rgba8Unorm);

    struct PunchCase {
        label: &'static str, tab_rect: Rect, tab_radii: Radii, ink_rect: Rect,
        ink_color: [f32; 4], tab_alpha: f32, ink_bw: f32, unsnapped: bool, max_cols_over_4: usize,
    }
    let cases = [
        PunchCase { label: "snapped straight edge x=40.5 over black text", tab_rect: Rect::new(40.5, 10.0, 60.0, 28.0), tab_radii: Radii::uniform(8.0), ink_rect: Rect::new(20.0, 18.0, 60.0, 12.0), ink_color: [0.0, 0.0, 0.0, 1.0], tab_alpha: 1.0, ink_bw: 0.0, unsnapped: false, max_cols_over_4: 0 },
        PunchCase { label: "snapped tab corner x=40.5 over black text", tab_rect: Rect::new(40.5, 10.0, 60.0, 28.0), tab_radii: Radii::uniform(8.0), ink_rect: Rect::new(20.0, 14.0, 60.0, 20.0), ink_color: [0.0, 0.0, 0.0, 1.0], tab_alpha: 1.0, ink_bw: 0.0, unsnapped: false, max_cols_over_4: 1 },
        PunchCase { label: "unsnapped fractional tab x=40.5 over black text", tab_rect: Rect::new(40.5, 10.0, 60.0, 28.0), tab_radii: Radii::uniform(8.0), ink_rect: Rect::new(20.0, 14.0, 60.0, 20.0), ink_color: [0.0, 0.0, 0.0, 1.0], tab_alpha: 1.0, ink_bw: 0.0, unsnapped: true, max_cols_over_4: 1 },
        PunchCase { label: "unsnapped fractional tab x=40.25 over black text", tab_rect: Rect::new(40.25, 10.0, 60.0, 28.0), tab_radii: Radii::uniform(8.0), ink_rect: Rect::new(20.0, 14.0, 60.0, 20.0), ink_color: [0.0, 0.0, 0.0, 1.0], tab_alpha: 1.0, ink_bw: 0.0, unsnapped: true, max_cols_over_4: 1 },
        PunchCase { label: "concave foot r=-10 over black text", tab_rect: Rect::new(40.0, 10.0, 60.0, 28.0), tab_radii: Radii::new(8.0, 8.0, -10.0, -10.0), ink_rect: Rect::new(20.0, 24.0, 88.0, 16.0), ink_color: [0.0, 0.0, 0.0, 1.0], tab_alpha: 1.0, ink_bw: 0.0, unsnapped: false, max_cols_over_4: 16 },
        PunchCase { label: "hover over theme border (a=0.14)", tab_rect: Rect::new(40.5, 10.0, 60.0, 28.0), tab_radii: Radii::uniform(8.0), ink_rect: Rect::new(20.0, 10.0, 80.0, 28.0), ink_color: [0.0, 0.0, 0.0, 0.14], tab_alpha: 1.0, ink_bw: 1.0, unsnapped: false, max_cols_over_4: 8 },
        PunchCase { label: "hover translucent (ta=0.5) over theme border (a=0.14)", tab_rect: Rect::new(40.0, 10.0, 60.0, 28.0), tab_radii: Radii::uniform(8.0), ink_rect: Rect::new(20.0, 10.0, 80.0, 28.0), ink_color: [0.0, 0.0, 0.0, 0.14], tab_alpha: 0.5, ink_bw: 1.0, unsnapped: false, max_cols_over_4: 8 },
        PunchCase { label: "intervening border between stacked glass", tab_rect: Rect::new(40.0, 10.0, 60.0, 28.0), tab_radii: Radii::uniform(8.0), ink_rect: Rect::new(20.0, 10.0, 80.0, 28.0), ink_color: [0.0, 0.0, 0.0, 1.0], tab_alpha: 1.0, ink_bw: 1.0, unsnapped: false, max_cols_over_4: 14 },
    ];

    for PunchCase { label, tab_rect, tab_radii, ink_rect, ink_color, tab_alpha, ink_bw, unsnapped, max_cols_over_4 } in cases {
        let mut transforms = TransformTree::new();
        let tab_tx = if unsnapped {
            transforms.push(Some(TransformId::ROOT), [0.0, 0.0], [1.0001, 1.0])
        } else {
            TransformId::ROOT
        };
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(extent[0] as f32, extent[1] as f32), 1.0);
        if ink_bw > 0.0 {
            list.push(DrawCmd::QuadSdf {
                rect: ink_rect, radii: Radii::ZERO, shape: ShapeKind::Squircle,
                fill: [0.0; 4], border_color: ink_color, border_width: ink_bw,
                transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
            });
        } else {
            list.push(DrawCmd::QuadSdf {
                rect: ink_rect, radii: Radii::ZERO, shape: ShapeKind::Squircle,
                fill: ink_color, border_color: [0.0; 4], border_width: 0.0,
                transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
            });
        }
        list.push(DrawCmd::GlassPanel {
            rect: tab_rect, radii: tab_radii, shape: ShapeKind::Squircle,
            tint: [0.9, 0.9, 0.9, tab_alpha], border_color: [0.0; 4], border_width: 0.0,
            mode: GlassMode::CanvasBlur, contrast: Some(rule),
            transform: tab_tx, clip: None, effect: EffectId::ROOT,
        });
        let tx = SceneTransaction {
            display_list: Arc::new(list), transforms, clips: ClipTree::new(), effects: EffectTree::new(),
            scrolls: Default::default(), hit_regions: Default::default(), dirty_rects: Vec::new(), full_redraw: true,
        };

        let cls = classify_glass(&tx, extent);
        assert_eq!(cls.punches.len(), 1, "{label}: expected punch");
        let regions: Vec<BackdropRegion> = cls.masks.iter().map(mask_to_region).collect();
        presenter.set_backdrop(&rasterizer, &regions, BackdropBlurStyle::default(), false);
        pollster::block_on(presenter.prepare(&rasterizer)).unwrap();
        let (pres_tex, pres_view) = make_tex(device, extent, "pres");
        presenter.present(
            &rasterizer, &pres_view,
            ViewState { width_px: extent[0], height_px: extent[1], document_to_surface: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] },
            [0.0, 0.0, 0.0, 1.0],
        ).unwrap();
        let pres_px = readback_rgba8(device, queue, &pres_tex, extent);

        let (chrome_tex, chrome_view) = make_tex(device, extent, "chrome");
        driver.render(device, queue, &chrome_view, extent, 0, Some(&tx));
        let chrome_px = readback_rgba8(device, queue, &chrome_tex, extent);

        let mut ink_list = DisplayList::new(Size::new(extent[0] as f32, extent[1] as f32), 1.0);
        ink_list.push(tx.display_list.commands[0].clone());
        let ink_tx = SceneTransaction { display_list: Arc::new(ink_list), ..tx.clone() };
        let (ink_tex, ink_view) = make_tex(device, extent, "ink");
        driver.render(device, queue, &ink_view, extent, 0, Some(&ink_tx));
        let ink_px = readback_rgba8(device, queue, &ink_tex, extent);

        let g_ref = (pres_px[((24 * extent[0] + 70) * 4) as usize] as f32 / 255.0) / tab_alpha;
        let mut max_interior_diff = 0u8;
        let mut max_edge_diff = 0u8;
        let mut cols_over_4 = std::collections::BTreeSet::new();
        for y in 0..extent[1] {
            for x in 0..extent[0] {
                let i = ((y * extent[0] + x) * 4) as usize;
                let p_r = pres_px[i] as f32 / 255.0;
                let c_est = if g_ref > 1e-4 { (p_r / g_ref).clamp(0.0, 1.0) } else { 0.0 };
                let ch_r = chrome_px[i] as f32 / 255.0;
                let ch_a = chrome_px[i + 3] as f32 / 255.0;
                let composed = (ch_r + (1.0 - ch_a) * p_r).clamp(0.0, 1.0);
                let ink_r = ink_px[i] as f32 / 255.0;
                let ordered = (p_r + (1.0 - c_est) * ink_r).clamp(0.0, 1.0);
                let diff = ((composed - ordered).abs() * 255.0).round() as u8;
                max_edge_diff = max_edge_diff.max(diff);
                let inside = (x as f32) >= tab_rect.x + 12.0 && (x as f32) <= tab_rect.max_x() - 12.0
                    && (y as f32) >= tab_rect.y + 4.0 && (y as f32) <= tab_rect.max_y() - 4.0;
                if inside && tab_alpha >= 0.999 {
                    max_interior_diff = max_interior_diff.max(diff);
                }
                if diff > 4 {
                    cols_over_4.insert(x);
                }
            }
        }
        if tab_alpha >= 0.999 {
            assert!(max_interior_diff <= 1, "{label}: interior diff {max_interior_diff} > 1");
            assert!(cols_over_4.len() <= max_cols_over_4, "{label}: cols_over_4={} > {max_cols_over_4} ({cols_over_4:?})", cols_over_4.len());
        }
        let max_aa = ((ink_color[3] * 0.26 * g_ref * 255.0).ceil() as u8).saturating_add(4);
        assert!(max_edge_diff <= max_aa, "{label}: edge diff {max_edge_diff} > a*c(1-c) bound {max_aa}");
    }

    let mut shadow_list = DisplayList::new(Size::new(extent[0] as f32, extent[1] as f32), 1.0);
    let panel = Rect::new(32.0, 16.0, 64.0, 32.0);
    shadow_list.push(DrawCmd::ShadowSdf {
        rect: panel, radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
        color: [0.0, 0.0, 0.0, 0.5], offset: [0.0, 4.0], blur_radius: 6.0, spread: 0.0, cutout: None,
        transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
    });
    shadow_list.push(DrawCmd::GlassPanel {
        rect: panel, radii: Radii::uniform(8.0), shape: ShapeKind::Squircle,
        tint: [0.9, 0.9, 0.9, 1.0], border_color: [0.0; 4], border_width: 0.0,
        mode: GlassMode::CanvasBlur, contrast: Some(rule), transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
    });
    let mut st = TransformTree::new();
    st.resolve();
    let shadow_tx = SceneTransaction {
        display_list: Arc::new(shadow_list), transforms: st, clips: ClipTree::new(), effects: EffectTree::new(),
        scrolls: Default::default(), hit_regions: Default::default(), dirty_rects: Vec::new(), full_redraw: true,
    };
    assert!(classify_glass(&shadow_tx, extent).punches.is_empty(), "own ShadowSdf must not trigger a punch");
    let (sh_tex, sh_view) = make_tex(device, extent, "shadow_preserve");
    driver.render(device, queue, &sh_view, extent, 0, Some(&shadow_tx));
    let sh_px = readback_rgba8(device, queue, &sh_tex, extent);
    assert!(sh_px[((52 * extent[0] + 64) * 4 + 3) as usize] > 15, "1-outer shadow below glass preserved");
    assert_eq!(sh_px[((32 * extent[0] + 64) * 4 + 3) as usize], 0, "interior of shadow-only contrast glass stays transparent");

    let inc_extent = [256u32, 256u32];
    let build_move = |x: f32, full: bool| {
        let mut transforms = TransformTree::new();
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(inc_extent[0] as f32, inc_extent[1] as f32), 1.0);
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(16.0, 32.0, 224.0, 64.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [1.0, 0.2, 0.1, 1.0], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::GlassPanel {
            rect: Rect::new(x, 48.0, 32.0, 32.0), radii: Radii::uniform(6.0), shape: ShapeKind::Squircle,
            tint: [0.9, 0.9, 0.9, 1.0], border_color: [0.0; 4], border_width: 0.0,
            mode: GlassMode::CanvasBlur, contrast: Some(rule), transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        SceneTransaction {
            display_list: Arc::new(list), transforms, clips: ClipTree::new(), effects: EffectTree::new(),
            scrolls: Default::default(), hit_regions: Default::default(), dirty_rects: Vec::new(), full_redraw: full,
        }
    };
    let (inc_tex, inc_view) = make_tex(device, inc_extent, "punch_inc");
    let (full_tex, full_view) = make_tex(device, inc_extent, "punch_full");
    let mut inc_driver = CompositorDriver::new(
        device, queue, UiRenderer::new(device, queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None),
    );
    let mut full_driver = CompositorDriver::new(
        device, queue, UiRenderer::new(device, queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None),
    );
    inc_driver.render(device, queue, &inc_view, inc_extent, 0, Some(&build_move(32.0, true)));
    let prof = inc_driver.render(device, queue, &inc_view, inc_extent, 1, Some(&build_move(160.0, false)));
    assert!(!prof.full_redraw, "punch move uses incremental damage");
    full_driver.render(device, queue, &full_view, inc_extent, 0, Some(&build_move(160.0, true)));
    assert_eq!(
        readback_rgba8(device, queue, &inc_tex, inc_extent),
        readback_rgba8(device, queue, &full_tex, inc_extent),
        "incremental old+new punch-hole repaint must restore vacated ink and punch new overlap identically to full redraw"
    );
}

#[test]
fn plain_bubble_face_and_arc_punch_earlier_panel_ink_in_light_and_dark() {
    use ctk::{SurfaceCatalog, SurfaceTone};
    use ctk_scene::StrokeAlign;
    use layer_ui_kit::theme::{CapySurface, CapyTheme};

    let rasterizer = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let device = rasterizer.device();
    let queue = rasterizer.queue();
    let extent = [256u32, 128u32];
    let mut presenter = ViewportPresenter::for_renderer(&rasterizer, wgpu::TextureFormat::Rgba8Unorm);

    for (name, theme, surround) in [
        ("Light", CapyTheme::light_default(), [0.78f32, 0.80, 0.84, 1.0]),
        ("Dark", CapyTheme::dark_default(), [0.16f32, 0.17, 0.19, 1.0]),
    ] {
        let face_style = theme.surface_style(CapySurface::Panel, SurfaceTone::default());
        let halo_style = theme.surface_style(CapySurface::BubbleHalo, SurfaceTone::default());
        let text_color = theme.palette.text.0;
        let face_rect = Rect::new(24.0, 24.0, 64.0, 64.0);
        let arc_center = [160.0f32, 64.0];
        let arc_radius = 34.0f32;
        let arc_thickness = 20.0f32;

        let build = |with_ink: bool| {
            let mut transforms = TransformTree::new();
            transforms.resolve();
            let mut list = DisplayList::new(Size::new(extent[0] as f32, extent[1] as f32), 1.0);
            if with_ink {
                list.push(DrawCmd::QuadSdf {
                    rect: Rect::new(4.0, 44.0, 248.0, 40.0),
                    radii: Radii::ZERO,
                    shape: ShapeKind::Squircle,
                    fill: [text_color[0], text_color[1], text_color[2], 1.0],
                    border_color: [0.0; 4],
                    border_width: 0.0,
                    transform: TransformId::ROOT,
                    clip: None,
                    effect: EffectId::ROOT,
                });
            }
            list.push(DrawCmd::GlassPanel {
                rect: face_rect,
                radii: Radii::uniform(32.0),
                shape: ShapeKind::Circle,
                tint: face_style.tint.0,
                border_color: face_style.border.color.0,
                border_width: 1.0,
                mode: GlassMode::CanvasBlur,
                contrast: None,
                transform: TransformId::ROOT,
                clip: None,
                effect: EffectId::ROOT,
            });
            list.push(DrawCmd::GlassArc {
                center: arc_center,
                radius: arc_radius,
                thickness: arc_thickness,
                start_angle: -0.9,
                sweep_angle: 1.8,
                round_caps: true,
                align: StrokeAlign::Center,
                tint: halo_style.tint.0,
                contrast: None,
                mode: GlassMode::CanvasBlur,
                transform: TransformId::ROOT,
                clip: None,
                effect: EffectId::ROOT,
            });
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
        };

        let tx_with = build(true);
        let tx_without = build(false);
        let cls = classify_glass(&tx_with, extent);
        assert_eq!(cls.punches.len(), 2, "{name}: plain bubble face and bubble arc must both record punches");
        let regions: Vec<BackdropRegion> = cls.masks.iter().map(mask_to_region).collect();
        presenter.set_backdrop(&rasterizer, &regions, BackdropBlurStyle::default(), false);
        pollster::block_on(presenter.prepare(&rasterizer)).unwrap();
        let (pres_tex, pres_view) = make_tex(device, extent, "plain_pres");
        presenter.present(
            &rasterizer, &pres_view,
            ViewState { width_px: extent[0], height_px: extent[1], document_to_surface: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] },
            surround,
        ).unwrap();
        let pres_px = readback_rgba8(device, queue, &pres_tex, extent);

        let mut driver = CompositorDriver::new(
            device, queue, UiRenderer::with_pipeline_host(device, queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None, ctk_render::PipelineHost::default().with_corner_curve(layer_ui::CAPY_CORNER_CURVE)),
        );
        let (ch_with_tex, ch_with_view) = make_tex(device, extent, "plain_ch_with");
        driver.render(device, queue, &ch_with_view, extent, 0, Some(&tx_with));
        let ch_with = readback_rgba8(device, queue, &ch_with_tex, extent);

        let (ch_ref_tex, ch_ref_view) = make_tex(device, extent, "plain_ch_ref");
        driver.render(device, queue, &ch_ref_view, extent, 0, Some(&tx_without));
        let ch_ref = readback_rgba8(device, queue, &ch_ref_tex, extent);

        let compose_px = |ch: &[u8], i: usize| -> [u8; 3] {
            let a = ch[i + 3] as f32 / 255.0;
            std::array::from_fn(|c| {
                let v = (ch[i + c] as f32 / 255.0) + (1.0 - a) * (pres_px[i + c] as f32 / 255.0);
                (v.clamp(0.0, 1.0) * 255.0).round() as u8
            })
        };

        let mut worst_face = 0u8;
        let mut worst_arc = 0u8;
        for y in 0..extent[1] {
            for x in 0..extent[0] {
                let i = ((y * extent[0] + x) * 4) as usize;
                let fx = x as f32 + 0.5 - 56.0;
                let fy = y as f32 + 0.5 - 56.0;
                if fx * fx + fy * fy <= 26.0 * 26.0 {
                    let got = compose_px(&ch_with, i);
                    let want = compose_px(&ch_ref, i);
                    worst_face = worst_face.max((0..3).map(|c| got[c].abs_diff(want[c])).max().unwrap());
                }
                let ax = x as f32 + 0.5 - arc_center[0];
                let ay = y as f32 + 0.5 - arc_center[1];
                let r = ax.hypot(ay);
                let ang = ay.atan2(ax);
                if (r - arc_radius).abs() <= 6.0 && ang.abs() <= 0.6 {
                    let got = compose_px(&ch_with, i);
                    let want = compose_px(&ch_ref, i);
                    worst_arc = worst_arc.max((0..3).map(|c| got[c].abs_diff(want[c])).max().unwrap());
                }
            }
        }
        assert!(worst_face <= 1, "{name}: plain bubble face interior must hide earlier ink (worst_face={worst_face})");
        assert!(worst_arc <= 1, "{name}: plain bubble arc interior must hide earlier ink (worst_arc={worst_arc})");

        let outside_i = ((64 * extent[0] + 10) * 4) as usize;
        let outside_got = compose_px(&ch_with, outside_i);
        let outside_ref = compose_px(&ch_ref, outside_i);
        let outside_diff = (0..3).map(|c| outside_got[c].abs_diff(outside_ref[c])).max().unwrap();
        assert!(outside_diff > 40, "{name}: panel ink outside bubble face and arc must remain visible (diff={outside_diff})");

        let inc_extent = [320u32, 240u32];
        let build_inc = |shift_x: f32, full: bool| {
            let mut transforms = TransformTree::new();
            transforms.resolve();
            let mut list = DisplayList::new(Size::new(inc_extent[0] as f32, inc_extent[1] as f32), 1.0);
            list.push(DrawCmd::QuadSdf {
                rect: Rect::new(4.0, 16.0, 312.0, 120.0),
                radii: Radii::ZERO,
                shape: ShapeKind::Squircle,
                fill: [text_color[0], text_color[1], text_color[2], 1.0],
                border_color: [0.0; 4],
                border_width: 0.0,
                transform: TransformId::ROOT,
                clip: None,
                effect: EffectId::ROOT,
            });
            list.push(DrawCmd::GlassPanel {
                rect: Rect::new(24.0 + shift_x, 40.0, 32.0, 32.0),
                radii: Radii::uniform(16.0),
                shape: ShapeKind::Circle,
                tint: face_style.tint.0,
                border_color: face_style.border.color.0,
                border_width: 1.0,
                mode: GlassMode::CanvasBlur,
                contrast: None,
                transform: TransformId::ROOT,
                clip: None,
                effect: EffectId::ROOT,
            });
            list.push(DrawCmd::GlassArc {
                center: [128.0 + shift_x, 64.0],
                radius: 20.0,
                thickness: 12.0,
                start_angle: -0.9,
                sweep_angle: 1.8,
                round_caps: true,
                align: StrokeAlign::Center,
                tint: halo_style.tint.0,
                contrast: None,
                mode: GlassMode::CanvasBlur,
                transform: TransformId::ROOT,
                clip: None,
                effect: EffectId::ROOT,
            });
            SceneTransaction {
                display_list: Arc::new(list),
                transforms,
                clips: ClipTree::new(),
                effects: EffectTree::new(),
                scrolls: Default::default(),
                hit_regions: Default::default(),
                dirty_rects: Vec::new(),
                full_redraw: full,
            }
        };
        let (inc_tex, inc_view) = make_tex(device, inc_extent, "plain_inc");
        let (full_tex, full_view) = make_tex(device, inc_extent, "plain_full");
        let mut inc_driver = CompositorDriver::new(
            device, queue, UiRenderer::new(device, queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None),
        );
        let mut full_driver = CompositorDriver::new(
            device, queue, UiRenderer::new(device, queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None),
        );
        inc_driver.render(device, queue, &inc_view, inc_extent, 0, Some(&build_inc(0.0, true)));
        let prof = inc_driver.render(device, queue, &inc_view, inc_extent, 1, Some(&build_inc(96.0, false)));
        assert!(!prof.full_redraw, "{name}: moving plain bubble face + arc must use incremental damage");
        full_driver.render(device, queue, &full_view, inc_extent, 0, Some(&build_inc(96.0, true)));
        assert_eq!(
            readback_rgba8(device, queue, &inc_tex, inc_extent),
            readback_rgba8(device, queue, &full_tex, inc_extent),
            "{name}: moving plain bubble face + arc must match full redraw incrementally"
        );
    }
}

#[test]
fn stationary_glass_arc_punch_removal_restores_opposite_shadow() {
    use ctk_scene::StrokeAlign;

    let rasterizer = WgpuRasterizer::new_native_headless(Default::default()).expect("headless GPU");
    let device = rasterizer.device();
    let queue = rasterizer.queue();
    let extent = [512u32, 512u32];

    let build = |quad_alpha: f32, full: bool| {
        let mut transforms = TransformTree::new();
        transforms.resolve();
        let mut list = DisplayList::new(Size::new(512.0, 512.0), 1.0);
        list.push(DrawCmd::ShadowSdf {
            rect: Rect::new(338.0, 248.0, 16.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            color: [0.0, 0.0, 0.0, 0.5], offset: [0.0, 0.0], blur_radius: 8.0, spread: 0.0,
            cutout: None, transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(168.0, 248.0, 16.0, 16.0), radii: Radii::ZERO, shape: ShapeKind::Squircle,
            fill: [1.0, 0.2, 0.2, quad_alpha], border_color: [0.0; 4], border_width: 0.0,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        list.push(DrawCmd::GlassArc {
            center: [256.0, 256.0], radius: 80.0, thickness: 16.0,
            start_angle: 0.0, sweep_angle: std::f32::consts::TAU, round_caps: false, align: StrokeAlign::Center,
            tint: [0.2, 0.4, 0.8, 0.3], contrast: None, mode: GlassMode::CanvasBlur,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        SceneTransaction {
            display_list: Arc::new(list), transforms, clips: ClipTree::new(), effects: EffectTree::new(),
            scrolls: ctk_scene::ScrollTree::new(), hit_regions: ctk_scene::HitTestRegions::default(),
            dirty_rects: if full { Vec::new() } else { vec![Rect::new(160.0, 160.0, 192.0, 192.0)] },
            full_redraw: full,
        }
    };

    let (inc_tex, inc_view) = make_tex(device, extent, "arc_punch_inc");
    let (full_tex, full_view) = make_tex(device, extent, "arc_punch_full");
    let mut inc_driver = CompositorDriver::new(
        device, queue, UiRenderer::new(device, queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None),
    );
    let mut full_driver = CompositorDriver::new(
        device, queue, UiRenderer::new(device, queue, wgpu::TextureFormat::Rgba8Unorm, SurfaceColorSpace::Srgb, None),
    );
    inc_driver.render(device, queue, &inc_view, extent, 0, Some(&build(1.0, true)));
    let prof = inc_driver.render(device, queue, &inc_view, extent, 1, Some(&build(0.0, false)));
    assert!(!prof.full_redraw);
    full_driver.render(device, queue, &full_view, extent, 0, Some(&build(0.0, true)));
    assert_eq!(
        readback_rgba8(device, queue, &inc_tex, extent),
        readback_rgba8(device, queue, &full_tex, extent),
        "removing a stationary glass arc punch must restore shadow ink on the opposite side"
    );
}
