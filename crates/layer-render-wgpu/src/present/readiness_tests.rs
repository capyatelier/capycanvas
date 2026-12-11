use super::*;

fn picker() -> layer_render::ColorPickerOverlay {
    layer_render::ColorPickerOverlay {sample_color_only: false, center: [32.; 2], sample: [32.; 2], scale: 1., classic: false,
        layer: false, original: [0., 0., 0., 1.], candidate: [1.; 4]}
}

#[test]
fn first_ready_frame_without_a_stand_in_requires_only_its_main_viewport_entry() {
    let extent = [64; 2];
    let document = crate::scene::scale::tests::document_at(extent);
    let mut r = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
    let all = layer_core::SceneScope::All;
    crate::test_support::submit_settled(&mut r, crate::test_support::packet(document.scene().with_scope(&all), extent));
    assert!(r.presentation_page(None).is_some(), "the first ready frame must have a committed keyed projection");
    assert!(r.selected_display_cache().unwrap().presentable_pages() > 0);
    let batch = r.compilation.batch();
    let mut presenter = ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8Unorm, SdrSurfaceColor::Srgb).unwrap();
    assert!(presenter.recipes.paper.get().is_none(), "an unlit canvas needs no lit viewport recipes");
    pollster::block_on(r.compilation.prepare_all([&presenter.pipeline[0], &presenter.surround_pipeline,
        &presenter.cursor_pipeline, &presenter.recipes.transition.pipeline])).unwrap();
    let stand_in = r.presentation_page(None).is_some_and(|page| page.stand_in_scale() != 0.);
    let ready = presenter.pipelines_ready(&r);
    let stand_in_after = crate::compile::tests::requested(&r.compilation, &presenter.pipeline[1], crate::startup::OTHER)
        && !crate::compile::tests::requested(&r.compilation, &presenter.pipeline[1], crate::startup::VALIDATION);
    let (_, target) = crate::create_target(r.device(), extent, wgpu::TextureFormat::Rgba8Unorm, "first viewport variant");
    let mut encoder = r.device().create_command_encoder(&Default::default());
    presenter.encode(&r, &mut encoder, &target, crate::test_support::view(extent), [0.; 4]).unwrap();
    assert!(presenter.recipes.paper.get().is_none(), "an unlit frame must not request lit viewport recipes");
    let encoded = presenter.history.valid();
    drop(encoder);
    drop(presenter);
    drop(batch);
    drop(r);
    crate::finish_shader_compiler_shutdown();
    assert!(!stand_in, "the first ready frame presents a page without a stand-in");
    assert!(stand_in_after, "the stand-in entry compiles once input pauses, and the frame does not wait for it");
    assert!(ready && encoded, "the frame draws once its main entry compiles, while the lit variants stay cold");
}

#[test]
fn a_shown_navigator_never_holds_canvas_frames_and_appears_once_its_pipeline_compiles() {
    let extent = [64; 2];
    let document = crate::scene::scale::tests::document_at(extent);
    let mut r = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
    let all = layer_core::SceneScope::All;
    crate::test_support::submit_settled(
        &mut r,
        crate::test_support::packet(document.scene().with_scope(&all), extent),
    );
    let batch = r.compilation.batch();
    let mut presenter =
        ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8Unorm, SdrSurfaceColor::Srgb)
            .unwrap();
    presenter.set_overviews(
        &r,
        &[OverviewPlacement {
            bounds: [4., 4., 24., 16.],
            clip: None,
            work_area: [[0.; 2]; 4],
            outline_linear: [1.; 3],
            scale: 1.,
            opacity: 1.,
        }],
    );
    pollster::block_on(r.compilation.prepare_all([
        &presenter.pipeline[0],
        &presenter.surround_pipeline,
        &presenter.cursor_pipeline,
        &presenter.recipes.transition.pipeline,
    ]))
    .unwrap();
    let overview = presenter.overview_pipeline.clone().unwrap();
    let ready = presenter.pipelines_ready(&r);
    let overview_later =
        crate::compile::tests::requested(&r.compilation, &overview, crate::startup::OTHER)
            && !crate::compile::tests::requested(
                &r.compilation,
                &overview,
                crate::startup::VALIDATION,
            );
    let (_, target) = crate::create_target(
        r.device(),
        extent,
        wgpu::TextureFormat::Rgba8Unorm,
        "navigator readiness",
    );
    let view = crate::test_support::view(extent);
    let mut encoder = r.device().create_command_encoder(&Default::default());
    presenter
        .encode(&r, &mut encoder, &target, view, [0.; 4])
        .unwrap();
    let cold_drawn = presenter.history.overviews.len();
    let idle_while_cold = !presenter.needs_present(&r, view, [0.; 4]);
    pollster::block_on(r.compilation.prepare_all([&overview])).unwrap();
    let presents_when_compiled = presenter.needs_present(&r, view, [0.; 4]);
    presenter
        .encode(&r, &mut encoder, &target, view, [0.; 4])
        .unwrap();
    let compiled_drawn = presenter.history.overviews.len();
    drop(encoder);
    drop(presenter);
    drop(batch);
    drop(r);
    crate::finish_shader_compiler_shutdown();
    assert!(
        ready,
        "canvas frames present while the Navigator overview is still compiling"
    );
    assert!(
        overview_later,
        "the Navigator overview compiles once input pauses instead of competing with required work"
    );
    assert_eq!(
        cold_drawn, 0,
        "a frame without the overview pipeline records no drawn Navigator"
    );
    assert!(
        idle_while_cold,
        "a cold Navigator does not keep requesting frames"
    );
    assert!(
        presents_when_compiled,
        "the compiled overview asks for a frame that draws the Navigator"
    );
    assert_eq!(compiled_drawn, 1, "the next frame draws the Navigator");
}

#[test]
fn a_lit_canvas_requests_its_viewport_entry_with_startup_before_any_frame_shows() {
    let mut document = crate::layer_tests::paper_shade::rough_gray_paper();
    crate::layer_tests::paper_shade::set_paper(
        &mut document,
        &[(
            layer_core::paper::RELIEF,
            layer_core::EffectValue::Number(150.),
        )],
    );
    let reference = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
    let mut renderer =
        crate::test_support::staged_renderer(&reference, document.composition().color);
    let batch = renderer.compilation.batch();
    renderer
        .prepare_startup(
            &document,
            &layer_core::default_brush(layer_core::DefaultBrushPreset::GPen),
            false,
        )
        .unwrap();
    let presenter = ViewportPresenter::for_surface(
        &renderer,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        SdrSurfaceColor::Srgb,
    )
    .unwrap();
    assert!(!renderer.presentation.showing);
    assert!(!presenter.pipelines_ready(&renderer));
    let paper = presenter
        .recipes
        .paper
        .get()
        .expect("startup knows the canvas is lit before its first frame");
    let requested =
        crate::compile::tests::requested(&renderer.compilation, &paper[0], crate::startup::DOCUMENT);
    let unlit = presenter.pipeline.iter().any(|pipeline| {
        crate::compile::tests::requested(&renderer.compilation, pipeline, crate::startup::DOCUMENT)
    });
    let unlit_warm = presenter.pipeline.iter().all(|pipeline| {
        crate::compile::tests::requested(&renderer.compilation, pipeline, crate::startup::ANTICIPATED)
    });
    drop(batch);
    drop(presenter);
    drop(renderer);
    crate::finish_shader_compiler_shutdown();
    assert!(
        requested,
        "the lit main entry compiles with the startup set, not after the first frame discovers it"
    );
    assert!(!unlit, "the unlit pair is not requested for a lit canvas");
    assert!(unlit_warm, "a hidden lit canvas warms the unlit pair, so opening an unlit drawing from the gallery finds it compiled");
}

#[test]
fn first_lit_frame_gates_its_variant_without_idle_frames_from_any_warm_class() {
    use std::{sync::{Arc, atomic::{AtomicUsize, Ordering}}, time::{Duration, Instant}};
    let mut document = crate::layer_tests::paper_shade::rough_gray_paper();
    crate::layer_tests::paper_shade::set_paper(&mut document, &[(layer_core::paper::RELIEF, layer_core::EffectValue::Number(150.))]);
    let reference = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
    let mut renderer = crate::test_support::staged_renderer(&reference, document.composition().color);
    let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
    renderer.shader_idle(false, false);
    renderer.prepare_startup(&document, &brush, false).unwrap();
    crate::test_support::submit_settled(&mut renderer, crate::test_support::packet(document.scene(), [128; 2]));
    let deadline = Instant::now() + Duration::from_secs(60);
    crate::test_support::wait_until("paper startup must complete", || {
        if renderer.poll_startup().unwrap().complete && renderer.paper_shade().is_some() { Ok(()) } else { Err(()) }
    });
    renderer.prepare_context(&document, &brush, layer_render::PreparationContext {
        next: layer_render::PreparationUses {selection_paint: true, ..Default::default()},
        brushes: vec![layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush)],
        ..Default::default()
    });
    for class in [crate::startup::ANTICIPATED, crate::startup::BACKGROUND] {
        assert!(!crate::compile::tests::ordered_demands(&renderer.context_compilation, class).is_empty());
    }
    let batch = renderer.compilation.batch();
    let mut presenter = ViewportPresenter::for_surface(&renderer, wgpu::TextureFormat::Rgba8UnormSrgb, SdrSurfaceColor::Srgb).unwrap();
    presenter.prepare_paper_lighting(&renderer);
    let paper = presenter.recipes.paper.get().unwrap().clone();
    assert!(presenter.viewport_pipelines(&renderer).0, "configured lighting selects the lit recipe before it is ready");
    assert!(!presenter.pipelines_ready(&renderer));
    assert!(crate::compile::tests::requested(&renderer.compilation, &paper[0], crate::startup::DOCUMENT), "the lit main entry is required before the lit canvas presents");
    assert!(!crate::compile::tests::requested(&renderer.compilation, &paper[1], crate::startup::DOCUMENT), "a canvas without a stand-in page does not wait for the stand-in entry");
    assert!(presenter.pipeline.iter().all(|pipeline| !crate::compile::tests::requested(&renderer.compilation, pipeline, crate::startup::DOCUMENT)));
    pollster::block_on(renderer.compilation.prepare_all([&paper[0], &presenter.surround_pipeline,
        &presenter.cursor_pipeline, &presenter.recipes.transition.pipeline])).unwrap();
    assert!(presenter.pipelines_ready(&renderer), "the lit canvas presents without its stand-in entry");
    pollster::block_on(renderer.compilation.prepare_all([&paper[1]])).unwrap();
    drop(batch);
    crate::test_support::wait_startup(&mut renderer,deadline,|progress|progress.complete,format_args!("required viewport requests retire"));
    let batch=renderer.compilation.batch();
    let wakes = Arc::new(AtomicUsize::new(0));
    let count = wakes.clone();
    let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || { count.fetch_add(1, Ordering::Relaxed); });
    renderer.compilation.set_wake(wake.clone());
    renderer.context_compilation.set_wake(wake);
    wakes.store(0,Ordering::Relaxed);
    let (_, target) = crate::create_target(renderer.device(), [128; 2], wgpu::TextureFormat::Rgba8UnormSrgb, "first lit viewport variant");
    let mut encoder = renderer.device.create_command_encoder(&Default::default());
    presenter.encode(&renderer, &mut encoder, &target, crate::test_support::view([128; 2]), [0.; 4]).unwrap();
    assert!(presenter.paper_lighting_drawn());
    assert_eq!(presenter.last_artwork_pipeline.as_ref(), Some(paper[0].compile()));
    assert!(presenter.pipeline.iter().all(|pipeline| crate::compile::tests::requested(&renderer.compilation, pipeline, crate::startup::ANTICIPATED)
        && !crate::compile::tests::requested(&renderer.compilation, pipeline, crate::startup::OTHER)), "the unlit pair warms as anticipated work behind a lit canvas");
    assert!(renderer.poll_startup().unwrap().complete, "unused warming must not reopen startup readiness");
    assert!(!crate::compile::tests::ordered_demands(&renderer.compilation, crate::startup::OTHER).is_empty());
    renderer.queue.submit([encoder.finish()]);
    renderer.shader_idle(true, true);
    assert_eq!(wakes.load(Ordering::Relaxed), 2, "turning idle wakes both compile scopes once");
    wakes.store(0, Ordering::Relaxed);
    drop(batch);
    crate::test_support::wait_until("every idle family must finish warming", || {
        let queued = crate::compile::tests::queued_recipes(&renderer.compilation)
            + crate::compile::tests::queued_recipes(&renderer.context_compilation);
        if queued == 0 { return Ok(()); }
        renderer.compilation.check().unwrap();
        renderer.context_compilation.check().unwrap();
        assert!(renderer.poll_startup().unwrap().complete, "warming must keep startup complete");
        assert!(renderer.frame_demand()!=layer_render::FrameDemand::Work,"unused warming must not demand an idle frame");
        Err(queued)
    });
    assert!(paper.iter().all(crate::Deferred::ready));
    assert!(presenter.pipeline[1..].iter().all(crate::Deferred::ready));
    assert!(renderer.poll_startup().unwrap().complete);
    assert!(renderer.frame_demand() != layer_render::FrameDemand::Work);
    assert!(!presenter.needs_present(&renderer, crate::test_support::view([128; 2]), [0.; 4]));
    assert_eq!(wakes.load(Ordering::Relaxed), 0, "unused warm completions must request no idle frames");
    drop(presenter);
    drop(renderer);
    drop(reference);
    crate::finish_shader_compiler_shutdown();
}

#[test]
fn standalone_overview_of_lit_paper_requires_no_lit_viewport_variant() {
    let mut document = crate::layer_tests::paper_shade::rough_gray_paper();
    crate::layer_tests::paper_shade::set_paper(&mut document, &[(layer_core::paper::RELIEF, layer_core::EffectValue::Number(150.))]);
    let mut renderer = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
    crate::test_support::submit_settled(&mut renderer, crate::test_support::packet(document.scene(), [128; 2]));
    assert!(renderer.paper_shade().is_some());
    renderer.shader_idle(false, false);
    let _batch = renderer.compilation.batch();
    let presenter = ViewportPresenter::for_overview_surface(&renderer, wgpu::TextureFormat::Rgba8UnormSrgb, SdrSurfaceColor::Srgb).unwrap();
    assert!(presenter.recipes.paper.get().is_none());
    assert!(!presenter.viewport_pipelines(&renderer).0);
    pollster::block_on(renderer.compilation.prepare_all([&presenter.surround_pipeline,
        &presenter.cursor_pipeline, &presenter.recipes.transition.pipeline].into_iter().chain(presenter.overview_pipeline.iter()))).unwrap();
    assert!(presenter.pipelines_ready(&renderer));
    assert!(presenter.recipes.paper.get().is_none());
}

#[test]
fn presenter_creation_declares_each_output_before_first_presentation() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let batch = r.compilation.batch();
    for format in [wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureFormat::Bgra8UnormSrgb, wgpu::TextureFormat::Rgba16Float] {
        let before = r.compilation.pending();
        let presenter = ViewportPresenter::for_surface(&r, format, SdrSurfaceColor::Srgb).unwrap();
        assert!(r.compilation.pending() > before, "{format:?}: creation must declare its recipes");
        assert!(presenter.pipeline.iter().all(|pipeline| !pipeline.ready()));
        let queued = r.compilation.pending();
        for _ in 0..20 { assert!(!presenter.pipelines_ready(&r)); }
        assert_eq!(r.compilation.pending(), queued, "repeated declarations share one queue entry per recipe");
    }
    drop(batch);
}

#[test]
fn unused_picker_is_prepared_after_construction_when_idle() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let batch = r.compilation.batch();
    let presenter = ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8Unorm, SdrSurfaceColor::Srgb).unwrap();
    assert!(!presenter.picker.pipeline.ready());
    assert!(presenter.picker.bounds().is_none());
    r.shader_idle(true, true);
    drop(batch);
    crate::test_support::wait_until("constructor-declared optional picker must run while idle", || {
        if presenter.picker.pipeline.ready() { return Ok(()); }
        r.compilation.check().unwrap();
        Err(())
    });
    assert!(presenter.picker.bounds().is_none());
}

#[test]
fn hidden_overview_and_picker_stay_optional() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let _batch = r.compilation.batch();
    let mut presenter = ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8Unorm, SdrSurfaceColor::Srgb).unwrap();
    presenter.prepare_overviews(&r);
    presenter.set_color_picker(Some(picker()));
    pollster::block_on(r.compilation.prepare_all(presenter.pipeline.iter()
        .chain([&presenter.surround_pipeline, &presenter.cursor_pipeline, &presenter.recipes.transition.pipeline]))).unwrap();
    assert!(!presenter.overview_pipeline.as_ref().unwrap().ready());
    assert!(!presenter.picker.pipeline.ready());
    assert!(presenter.pipelines_ready(&r), "hidden overview and picker must not hold the canvas gate");
    let queued = crate::compile::tests::queued_recipes(&r.compilation);
    for _ in 0..20 { assert!(presenter.pipelines_ready(&r)); }
    assert_eq!(crate::compile::tests::queued_recipes(&r.compilation), queued);
    assert!(!presenter.picker.pipeline.ready());
}

#[test]
fn standalone_navigator_declares_its_output_recipe_at_creation() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let _batch = r.compilation.batch();
    let presenter = ViewportPresenter::for_overview_surface(&r, wgpu::TextureFormat::Rgba8Unorm, SdrSurfaceColor::Srgb).unwrap();
    assert_eq!(presenter.overview_pipeline.as_ref().unwrap().identity(), presenter.recipes.overviews[1].get().unwrap().identity());
    assert!(!presenter.pipelines_ready(&r));
    pollster::block_on(r.compilation.prepare_all(presenter.pipeline.iter()
        .chain([&presenter.surround_pipeline, &presenter.cursor_pipeline, &presenter.recipes.transition.pipeline])
        .chain(presenter.overview_pipeline.iter()))).unwrap();
    assert!(presenter.pipelines_ready(&r));
    assert!(!presenter.recipes.overviews[0].get().unwrap().ready());
}

#[test]
fn warm_document_capture_warms_standalone_navigator_overview_pipeline() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let _batch = r.compilation.batch();
    let mut capture = ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8Unorm, SdrSurfaceColor::Srgb).unwrap();
    r.compilation.advance();
    let standalone = capture.recipes.overviews[1].get().expect("standalone overview recipe exists").clone();
    assert!(!crate::compile::tests::requested(&r.compilation, &standalone, crate::startup::OTHER));
    capture.warm_document_capture(&r);
    assert!(crate::compile::tests::requested(&r.compilation, &standalone, crate::startup::OTHER));
    r.shader_idle(true, true);
}

#[test]
fn optional_picker_completion_repaints_without_parking_the_canvas() {
    use std::{sync::{Arc, atomic::{AtomicUsize, Ordering}}, time::{Duration, Instant}};
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let batch = r.compilation.batch();
    let mut presenter = ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8Unorm, SdrSurfaceColor::Srgb).unwrap();
    presenter.set_target_retention(crate::TargetRetention::Kept);
    presenter.set_color_picker(Some(picker()));
    pollster::block_on(r.compilation.prepare_all(presenter.pipeline.iter()
        .chain([&presenter.surround_pipeline, &presenter.cursor_pipeline, &presenter.recipes.transition.pipeline]))).unwrap();
    drop(batch);
    let compiler=r.compilation.clone();
    crate::test_support::wait_startup(&mut r,deadline,|_|compiler.pending()==0,format_args!("required viewport requests retire"));
    let batch=r.compilation.batch();
    let wakes = Arc::new(AtomicUsize::new(0));
    let count = wakes.clone();
    r.compilation.set_wake(Arc::new(move || { count.fetch_add(1, Ordering::Relaxed); }));
    wakes.store(0,Ordering::Relaxed);
    let (_, target) = crate::create_target(&r.device, [64; 2], wgpu::TextureFormat::Rgba8Unorm, "optional picker");
    let view = crate::test_support::view([64; 2]);
    let mut encoder = r.device.create_command_encoder(&Default::default());
    presenter.encode(&r, &mut encoder, &target, view, [0.; 4]).unwrap();
    assert!(presenter.history.valid());
    assert!(!presenter.picker.pipeline.ready());
    assert!(!presenter.needs_present(&r, view, [0.; 4]), "a cold optional picker must allow an idle canvas");
    pollster::block_on(r.compilation.prepare_all(presenter.overview_pipeline.iter())).unwrap();
    assert!(!presenter.needs_present(&r, view, [0.; 4]), "a hidden overview does not invalidate presentation");
    drop(batch);
    crate::test_support::wait_until("the waiting picker must wake when its recipe completes", || {
        if presenter.picker.pipeline.ready() && wakes.load(Ordering::Relaxed) != 0 { return Ok(()); }
        r.compilation.check().unwrap();
        Err(())
    });
    assert_eq!(wakes.load(Ordering::Relaxed), 1);
    assert!(presenter.needs_present(&r, view, [0.; 4]), "the newly ready picker must repaint");
    presenter.encode(&r, &mut encoder, &target, view, [0.; 4]).unwrap();
    assert!(!presenter.needs_present(&r, view, [0.; 4]));
    r.queue.submit([encoder.finish()]);
}
