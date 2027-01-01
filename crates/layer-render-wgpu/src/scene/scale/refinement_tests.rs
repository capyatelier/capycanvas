use super::*;

fn stroke_once(r:&mut WgpuRasterizer,frame:FramePacket<'_>,target:SourceTarget,at:[f32;2]) {
    let dab=crate::tests::test_dab(at,[0.2,0.7,0.4,1.],0.8);
    let batch=layer_render::DabBatch {stroke_start:true,stroke_end:true,..dab_batch(target,crate::layer_tests::preset_style(DefaultBrushPreset::GPen),dab.bounds())};
    crate::test_support::submit_ready(r,FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),..frame}).unwrap();
}

#[test]
fn display_level_updates_and_dirty_regions_batch_compute_passes() {
    let mut doc = document_at([2048; 2]);
    occurrence_mut(&mut doc, 0).opacity = 0.5;
    add_fill(&mut doc, layer_core::color::RgbColor::WHITE);
    let mut r = crate::memory::memory_tests::legacy_scene_renderer(doc.composition().color);
    let mut frame = packet(doc.scene(), doc.composition().size);
    frame.view.document_to_surface = [0.135, 0., 0., 0.135, 0., 0.];
    submit_published(&mut r, frame);
    crate::test_support::submit_ready(&mut r, FramePacket { composite_all: false, ..frame }).unwrap();
    let mut cache = r.scale_display.take().unwrap();
    assert!(cache.retained_ready());
    assert!(cache.pixels.root().is_some() && cache.pixels.next().is_some());
    let mut commands = RegionRecords::new(&r);
    let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
    let scene=r.scene.take().unwrap();
    cache.pixels.wrote(PixelRect::full(cache.output_plan().size));
    cache.reduce_output(&scene,&mut r,&mut encoder,&mut commands).unwrap();
    r.scene=Some(scene);
    assert_eq!(encoder.pass_count(), 1);
    r.uploads.finish(&encoder);
    encoder.submit(&r.queue);
    r.scale_display = Some(cache);
    assert_presentation_mip(&r);
    let expected = display_pixels(&r);
    let mut cache = r.scale_display.take().unwrap();
    let mut scene = r.scene.take().unwrap();
    let frame = FramePacket { composite_all: false, ..frame };
    scene.scale_sources.prepare(&r, frame, &[]);
    assert_eq!(cache.plan.level, 2);
    let cells=[[0,0],[1,1]].map(|coordinate|pages::bounds(coordinate,2,[2048;2]));
    let before=cache.window_coverage_snapshot();
    for region in cells {assert!(before.matching.covers(region));}
    evict_composite_pages(&cache,&cells);
    for region in cells {cache.evict_window(region);}
    let stale=cache.window_coverage_snapshot();
    assert!(cache.pixels.committed_root().is_some());
    for region in cells {assert!(!stale.matching.covers(region));}
    r.metrics.frame_composited_pages.clear();
    let mut commands = RegionRecords::new(&r);
    let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
    let mut work = crate::test_support::work(false);
    let mut encoding = Encoding { encoder: &mut encoder, commands: &mut commands, retained:0, budget:&mut work };
    cache.render_graph(&mut scene, &mut r, frame, &mut encoding, Destination::View).unwrap();
    let mut expected_pages: Vec<_> = cells.into_iter().flat_map(page_coordinates).map(|coordinate| (2, coordinate)).collect();
    expected_pages.sort_unstable();
    let mut actual_pages = r.metrics.frame_composited_pages.clone();
    actual_pages.sort_unstable();
    assert_eq!(actual_pages, expected_pages);
    assert_eq!(encoder.pass_count(), 2, "distant dirty pages share composition and display reduction passes");
    r.uploads.finish(&encoder);
    encoder.submit(&r.queue);
    r.scene = Some(scene);
    r.scale_display = Some(cache);
    assert!(crate::test_support::max_error(&display_pixels(&r), &expected) < 2e-5);
}

#[test]
fn strokes_and_replays_repair_only_touched_pages() {
    use layer_engine::{CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase,
        SampleFlags, ViewTransform, input_queue};
    for (enabled, preset, taper) in [(false, DefaultBrushPreset::GPen, 0.), (true, DefaultBrushPreset::GPen, 0.),
        (true, DefaultBrushPreset::CloneStamp, 0.), (true, DefaultBrushPreset::GPen, 1.)] {
        let mut doc = document_at([1537, 1025]);
        composition_mut(&mut doc).blend = layer_core::BlendSpace::Perceptual;
        occurrence_mut(&mut doc,0).reference=true;
        let stroke=paint_occurrence(&mut doc,"stroke",None);insert_occurrence(&mut doc,stroke,0);
        doc.working.occurrence=Some(stroke);doc.working.target=Some(source_at(&doc,0));
        let mut v = crate::test_support::view([256, 192]);
        v.document_to_surface = [0.125, 0., 0., 0.125, 0., 0.];
        let (mut input, consumer) = input_queue(64);
        let r = crate::memory::memory_tests::renderer(doc.composition().color,
            layer_core::DeviceMemoryFacts { budget_bytes: Some(2 << 30), ..Default::default() }).unwrap();
        let mut engine = CanvasEngine::new(r, doc, consumer, v,
            ViewTransform { revision: 0, surface_to_document: [8., 0., 0., 8., 0., 0.] }).unwrap();
        engine.set_instant_feedback(InstantFeedbackConfig { enabled, prediction_horizon_micros: 16_000, ..Default::default() }).unwrap();
        let mut brush = layer_core::default_brush(preset);
        brush.diameter = 50.;
        brush.taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [0., taper], ..Default::default() };
        brush.color_rgba_linear = [0.08, 0.015, 0.25, 1.];
        engine.set_brush(brush).unwrap();
        if preset == DefaultBrushPreset::CloneStamp {
            engine.set_retouch(Some(layer_core::RetouchSource::References));
            engine.set_clone_source(layer_core::CloneSource { point: Some(layer_core::Point { x: 90., y: 80. }), ..Default::default() });
        }
        let drain = |engine: &mut CanvasEngine<WgpuRasterizer>, settle: bool| {
            let deadline = std::time::Instant::now() + READBACK_TIMEOUT;
            loop {
                engine.render_frame().unwrap();
                engine.backend_mut().wait_idle().unwrap();
                if !engine.has_pending_input() && (!settle || !engine.has_pending_document_edits() && engine.backend().next_frame()!=layer_render::FrameDemand::Work) { break; }
                assert!(std::time::Instant::now() < deadline);
            }
        };
        drain(&mut engine, true);
        assert!(!engine.has_pending_document_edits(),"initial stroke fixture has an unsubmitted document frame");
        for stroke in 0..3 {
            for i in 0..=32 {
                let phase = if i == 0 { PenPhase::Down } else if i == 32 { PenPhase::Up } else { PenPhase::Move };
                let t = i as f32 / 32.;
                input.push(PenEvent { timestamp_ns: ((stroke * 33 + i) as u64 + 1) * 8_333_333, pressure: 0.8,
                    ..crate::test_support::pen((stroke * 33 + i) as u64 + 1, phase, [(90. + 530. * t) / 8., (80. + 310. * t) / 8.], SampleFlags::PRIMARY) }).unwrap();
                drain(&mut engine, false);
            }
            assert_eq!(engine.metrics().committed_strokes, stroke as u64 + 1);
            let work = engine.backend().metrics.composited_pixels;
            let deadline = std::time::Instant::now() + READBACK_TIMEOUT;
            while engine.backend().has_pending_submission() {
                engine.render_frame().unwrap();
                engine.backend_mut().wait_idle().unwrap();
                assert!(std::time::Instant::now() < deadline);
            }
            let backing = paint_at(engine.document(),0).raster.wait_data().unwrap();
            let pages = backing.tiles.len() as u64;
            assert!(pages > 0 && pages < 10, "sparse stroke: {pages} pages");
            drain(&mut engine, true);
            assert!(engine.backend().metrics.composited_pixels - work <= pages * u64::from(PAGE_SIZE).pow(2),
                "native publication must not expand exact repair beyond {pages} touched pages: {} pixels",
                engine.backend().metrics.composited_pixels - work);
            let mut fresh = WgpuRasterizer::new_native_headless(engine.document().composition().color).unwrap();
            let frame = FramePacket { view: v, blend_space: engine.document().composition().blend, ..packet(engine.document().scene(), [1537, 1025]) };
            submit_published(&mut fresh, frame);
            let cache = engine.backend().scale_display.as_ref().unwrap();
            assert_eq!(fresh.scale_display.as_ref().unwrap().plan, cache.plan);
            let format = cache.texture().format();
            let ordinal = |value: f32| i32::from(layer_core::color::f16::from_f32(value).to_bits() as i16);
            for (index, (actual, expected)) in display_pixels(engine.backend()).iter().zip(display_pixels(&fresh)).enumerate() {
                let close = actual.iter().zip(expected).all(|(&a, b)| if format == wgpu::TextureFormat::Rgba16Float { (ordinal(a) - ordinal(b)).abs() <= 1 } else { (a - b).abs() <= 2e-5 });
                assert!(close, "canonical stroke texel {index}: {actual:?} against {expected:?}");
            }
            assert_eq!(engine.backend_mut().readback_srgb_rgba8().unwrap(), fresh.readback_srgb_rgba8().unwrap());
            engine.undo().unwrap();
            drain(&mut engine, true);
        }
    }
}

#[test]
fn idle_refinement_presents_completion_and_never_holds_new_input() {
    let doc = document_at([1537, 1025]);
    let extent = doc.composition().size;
    for admitted in [false,true] {
        let mut r = crate::memory::memory_tests::legacy_scene_renderer(doc.composition().color);
        let mut frame = packet(doc.scene(), extent);
        frame.composite_all = false;
        frame.view.document_to_surface = [0.125, 0., 0., 0.125, 0., 0.];
        layer_render::CanvasRenderer::set_working_layer(&mut r,doc.working.occurrence);
        if admitted {r.begin_frame_memory(frame);}
        else {working_scene_frame(&mut r, frame);}
        submit_published(&mut r, frame);
        stroke_once(&mut r,frame,source_at(&doc,0),[700.,500.]);
        let cache=r.scale_display.as_ref().unwrap();
        assert!(cache.evaluation==Evaluation::Display);
        assert!(!cache.window_coverage_snapshot().written.is_empty());
        assert!(cache.pages.lock().unwrap().bytes()<=r.memory.display_owner().grant().gpu_bytes);
        assert!(r.next_frame()==layer_render::FrameDemand::Work,"the stroked display still refines");
        let mut presenter = ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba32Float,
            SdrSurfaceColor::ExtendedLinearSrgb).unwrap();
        let (_, target) = create_target(&r.device, [frame.view.width_px, frame.view.height_px],
            wgpu::TextureFormat::Rgba32Float, "refinement presentation");
        presenter.set_target_retention(crate::TargetRetention::Kept);
        pollster::block_on(presenter.prepare(&r)).unwrap();
        presenter.present(&r, &target, frame.view, [0.; 4]).unwrap();
        let mut moved = frame.view;
        moved.document_to_surface[4] += 1.;
        assert!(presenter.needs_present(&r, moved, [0.; 4]));
        presenter.set_cursor(r.device(), &[layer_render::CursorSegment {
            from: [20., 30.], to: [50., 60.], distance: 0., marker: 1., scale: 1.,
        }], crate::OutputScale::ONE);
        assert!(presenter.needs_present(&r, frame.view, [0.; 4]));
        presenter.present(&r, &target, frame.view, [0.; 4]).unwrap();
        let dab = crate::tests::test_dab([90., 80.], [0.9, 0.1, 0.3, 1.], 0.8);
        let batch = dab_batch(source_at(&doc, 0), crate::layer_tests::preset_style(DefaultBrushPreset::GPen), dab.bounds());
        crate::test_support::submit_ready(&mut r, FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), ..frame }).unwrap();
        assert!(presenter.needs_present(&r, frame.view, [0.; 4]));
        presenter.present(&r, &target, frame.view, [0.; 4]).unwrap();
        crate::test_support::submit_ready(&mut r, frame).unwrap();
        if presenter.needs_present(&r, frame.view, [0.; 4]) {
            presenter.present(&r, &target, frame.view, [0.; 4]).unwrap();
        }
        for _ in 0..64 {
            if r.next_frame()!=layer_render::FrameDemand::Work { break; }
            r.wait_idle().unwrap();
            let revision=r.composite_revision;
            crate::test_support::submit_ready(&mut r,frame).unwrap();
            assert_eq!(presenter.needs_present(&r,frame.view,[0.;4]),r.composite_revision!=revision,"only committed page damage requests artwork presentation");
            if presenter.needs_present(&r,frame.view,[0.;4]) {presenter.present(&r,&target,frame.view,[0.;4]).unwrap();}
        }
        assert!(r.next_frame()!=layer_render::FrameDemand::Work);
        let cache=r.scale_display.as_ref().unwrap();
        assert!(cache.window_coverage_snapshot().ready(cache.plan.bounds,pages::Accuracy::Display));
        presenter.present(&r, &target, frame.view, [0.; 4]).unwrap();
        assert!(!presenter.needs_present(&r, frame.view, [0.; 4]));
        let retained = crate::layer_tests::page_bytes(&r, target.texture());
        presenter.set_target_retention(crate::TargetRetention::Discarded);
        presenter.present(&r, &target, frame.view, [0.; 4]).unwrap();
        assert_eq!(retained, crate::layer_tests::page_bytes(&r, target.texture()));
        assert!(r.can_submit());
    }
}

#[test]
fn publication_stays_within_frame_grants_and_held_refinement_yields_to_new_artwork() {
    for extent in [[1537, 1025], [4609, 769]] {
        for (visible,opacity) in [(true,1.),(false,1.),(true,0.35)] {
            let mut doc = document_at(extent);
            let fill_id=add_fill(&mut doc, layer_core::color::RgbColor::WHITE);
            let fill=doc.artwork.occurrences.get_mut(fill_id).unwrap();
            fill.visible=visible;fill.opacity=opacity;
            let extent = doc.composition().size;
            let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
            let mut exact = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
            exact.test.reference = true;
            let mut frame = packet(doc.scene(), extent);
            frame.composite_all = false;
            frame.view.document_to_surface = [0.125, 0., 0., 0.125, 0., 0.];
            let frames=std::cell::Cell::new(0);
            let within_grant=|r:&WgpuRasterizer| {
                let [granted,charged]=r.test.frame_work;
                frames.set(frames.get()+usize::from(charged!=0));
                assert!(charged<=granted,"frame {} charged {charged} work units of the {granted} it was granted: fill visible={visible}, opacity={opacity}",frames.get());
            };
            submit_published(&mut exact, frame);
            crate::test_support::submit_published_observing(&mut r, frame, within_grant);
            assert!(frames.get()<=page_coordinates(PixelRect::full(extent)).count()+3,"publication took {} working frames",frames.get());
            assert_settled(&mut r, frame, &pixels(&exact, crate::test_support::document_texture(&exact)));
            let shown=r.scale_display.as_ref().unwrap();
            let finer_navigator=r.navigator.cache().filter(|navigator|navigator.plan.level<shown.plan.level);
            let area=std::iter::successors(Some(shown),|cache|cache.overview.as_deref()).chain(finer_navigator)
                .map(|cache|cache.plan.size.map(u64::from).into_iter().product::<u64>()).sum::<u64>();
            assert_eq!(r.metrics.composited_pixels, area, "the view and its Navigator compose each display texel once");
            let completed = r.background_ready.clone();
            let held = crate::submission::CommandEncoder::new(&r.device, &Default::default());
            r.hold_background(false, &held);
            completed.store(true, std::sync::atomic::Ordering::Release);
            assert!(!r.background_ready.load(std::sync::atomic::Ordering::Acquire),
                "an earlier completion cannot release the latest background work");
            r.background_ready = Arc::new(std::sync::atomic::AtomicBool::new(false));
            r.background_refinement = false;
            assert!(!r.can_submit(), "mandatory raster work retains submission backpressure");
            r.background_refinement = true;
            assert!(r.can_submit(), "fresh artwork can queue behind unfinished refinement");
            let submissions = r.metrics.submissions;
            crate::test_support::submit_ready(&mut r, frame).unwrap();
            assert_eq!(r.metrics.submissions, submissions, "unfinished refinement cannot queue another idle batch: fill visible={visible}, opacity={opacity}");
            let dab = crate::tests::test_dab([90., 80.], [0.9, 0.1, 0.3, 1.], 0.8);
            let batch = dab_batch(source_at(&doc, 0), crate::layer_tests::preset_style(DefaultBrushPreset::GPen), dab.bounds());
            let stroke = FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), ..frame };
            for renderer in [&mut r, &mut exact] { crate::test_support::submit_ready(renderer, stroke).unwrap(); }
            assert!(r.metrics.submissions>submissions,"fresh artwork still submits: fill visible={visible}, opacity={opacity}");
            r.background_ready.store(true, std::sync::atomic::Ordering::Release);
            assert_settled_with(&mut r, frame, &pixels(&exact, crate::test_support::document_texture(&exact)), |fresh| {
                submit_published(fresh, frame);
                crate::test_support::submit_ready(fresh, stroke).unwrap();
                crate::test_support::submit_settled(fresh, frame);
            });
            let mut changed=doc.clone();
            changed.artwork.occurrences.get_mut(fill_id).unwrap().visible= !visible;
            let edited=FramePacket {scene:changed.scene(),..frame};
            r.background_ready=Arc::new(std::sync::atomic::AtomicBool::new(false));
            r.background_refinement=true;
            let submissions=r.metrics.submissions;
            crate::test_support::submit_ready(&mut r, edited).unwrap();
            assert!(r.metrics.submissions>submissions,"fill visibility edits bypass unfinished idle backpressure");
            r.background_ready.store(true, std::sync::atomic::Ordering::Release);
            submit_published(&mut exact, edited);
            crate::test_support::submit_settled_observing(&mut r, edited, within_grant);
            let cache=r.scale_display.as_ref().unwrap();
            assert_reduction(&display_pixels(&r), &pixels(&exact, crate::test_support::document_texture(&exact)), cache.plan, cache.texture().format(), 2e-5,
                format_args!("settled fill visibility edit: fill visible={visible}, opacity={opacity}"));
            assert_presentation_mip(&r);
            let work=r.metrics.composited_pixels;
            crate::test_support::submit_ready(&mut r, edited).unwrap();
            assert_eq!(r.metrics.composited_pixels, work, "a settled edit has no further work");
        }
    }
}

#[test]
fn sparse_contacts_preserve_exact_pages_between_their_footprints() {
    let doc = document_at([769, 513]);
    let extent = doc.composition().size;
    let mut r = crate::memory::memory_tests::renderer(doc.composition().color,
        layer_core::DeviceMemoryFacts { budget_bytes: Some(2 << 30), ..Default::default() }).unwrap();
    let mut exact = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    exact.test.reference = true;
    let mut frame = packet(doc.scene(), extent);
    frame.composite_all = false;
    for renderer in [&mut r, &mut exact] { submit_published(renderer, frame); }
    assert_settled(&mut r, frame, &pixels(&exact, crate::test_support::document_texture(&exact)));
    let dabs = [[90., 80.], [620., 390.]].map(|position| crate::tests::test_dab(position, [0.9, 0.1, 0.3, 1.], 0.8));
    let mut batch = dab_batch(source_at(&doc, 0), crate::layer_tests::preset_style(DefaultBrushPreset::GPen), dabs[0].bounds().union(dabs[1].bounds()));
    batch.dab_count = dabs.len() as u32;
    let stroke = FramePacket { dabs: &dabs, dab_batches: std::slice::from_ref(&batch), ..frame };
    let source = &r.scene.as_ref().unwrap().scale_sources.entries[&source_at(&doc, 0)];
    let updates = source.updates;
    let levels = source_levels(r.scale_display.as_ref().unwrap(),source_at(&doc,0)).len() as u64;
    for renderer in [&mut r, &mut exact] { crate::test_support::submit_ready(renderer, stroke).unwrap(); }
    assert!(r.scene.as_ref().unwrap().scale_sources.entries[&source_at(&doc, 0)].updates - updates <= 2 * levels,
        "only touched source pages need reduction at each retained level");
    let work = r.metrics.composited_pixels;
    crate::test_support::complete(&r);
    r.metrics.frame_composited_pages.clear();
    let mut scene=r.scene.take().unwrap();
    let mut encoder=crate::submission::CommandEncoder::new(&r.device,&Default::default());
    {let mut work=crate::test_support::work(false);scene.refine_display(&mut r,frame,&mut encoder,&mut work).unwrap();}
    r.uploads.finish(&encoder);encoder.submit(&r.queue);r.scene=Some(scene);
    r.metrics.frame_composited_pages.sort_unstable();
    assert_eq!(r.metrics.frame_composited_pages,vec![(0,[0,0]),(0,[2,1])],"plain painting batches explicit regions across gaps");
    assert_settled(&mut r, frame, &pixels(&exact, crate::test_support::document_texture(&exact)));
    assert_eq!(r.metrics.composited_pixels - work, 2 * u64::from(PAGE_SIZE).pow(2), "only the two touched pages need exact repair");
}

#[test]
fn a_stroke_preview_keeps_exact_cells_it_does_not_reach() {
    use layer_engine::{CanvasEngine, InstantFeedbackConfig, PenPhase, SampleFlags, ViewTransform, input_queue};
    use layer_core::color::{ColorProfile, RgbSpace, SampleDepth, source::{SourceBuilder, SourceChannels, SourceInterpretation}};
    let extent = [2048, 1024];
    let mut photo = SourceBuilder::new(extent, SourceInterpretation {channels: SourceChannels::Rgb, depth: SampleDepth::U8,
        profile: ColorProfile::Builtin(RgbSpace::Srgb), profile_assumed: false}, 64 << 20).unwrap();
    for y in 0..extent[1] {photo.push_row(&(0..extent[0]).flat_map(|x| [(x / 7) as u8, (y / 3) as u8, (x ^ y) as u8]).collect::<Vec<_>>()).unwrap();}
    let doc = layer_color::photo_project(photo.finish().unwrap(), Default::default(), "Photo".into(), SampleDepth::U8).unwrap();
    let scale = 0.4;
    let mut view = crate::test_support::view([820, 410]);
    view.document_to_surface = [scale, 0., 0., scale, 0., 0.];
    let (mut input, consumer) = input_queue(64);
    let brush = layer_core::BrushSnapshot { diameter: 24., ..layer_core::default_brush(DefaultBrushPreset::Pencil) };
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    crate::test_support::start_up(&mut r, &doc, &brush, false);
    let mut engine = CanvasEngine::new(r, doc, consumer, view, ViewTransform { revision: 0, surface_to_document: [1. / scale, 0., 0., 1. / scale, 0., 0.] }).unwrap();
    engine.set_instant_feedback(InstantFeedbackConfig { enabled: true, use_platform_prediction: false, prediction_horizon_micros: 16_000, ..Default::default() }).unwrap();
    engine.set_brush(brush).unwrap();
    let mut clock = 1_000_000_000u64;
    let settle = |engine: &mut CanvasEngine<WgpuRasterizer>, clock: &mut u64| {
        let deadline = std::time::Instant::now() + READBACK_TIMEOUT;
        loop {
            *clock += 16_666_667;
            engine.render_frame_at(*clock).unwrap();
            engine.backend_mut().wait_idle().unwrap();
            let paints = { use layer_render::CanvasRenderer; engine.backend().paint_ready(engine.document(), engine.brush(), false) };
            if paints && engine.backend().settled() && !crate::scene::scale::tests::publication_pending(engine.backend()) && !engine.has_pending_document_edits() { return; }
            assert!(std::time::Instant::now() < deadline, "the canvas did not settle");
        }
    };
    settle(&mut engine, &mut clock);
    assert!(engine.backend().scale_display.as_ref().unwrap().exact_cells().iter().all(|(_, exact)| *exact), "the settled view is exact before the stroke");
    let revision = engine.document().scene().revision();
    engine.set_active_layer(engine.document().working.occurrence.unwrap()).unwrap();
    assert_ne!(engine.document().scene().revision(), revision, "selecting the layer is a document edit the stroke's first frame carries");
    let deadline = std::time::Instant::now() + READBACK_TIMEOUT;
    let mut drawn = None;
    for step in 0u64.. {
        if drawn.is_none() && engine.backend().metrics().dabs > 0 {drawn = Some(step);}
        if drawn.is_some_and(|first| step >= first + 6) {break;}
        assert!(std::time::Instant::now() < deadline, "the stroke never drew");
        for sample in (!engine.has_pending_input()).then_some(0..2).into_iter().flatten() {
            clock += 8_333_333;
            let mut event = crate::test_support::pen(step * 2 + sample + 1, if step + sample == 0 { PenPhase::Down } else { PenPhase::Move }, [20. + (step * 2 + sample).min(24) as f32, 30.], SampleFlags::PRIMARY);
            event.timestamp_ns = clock;
            input.push(event).unwrap();
        }
        clock += 8_333_333;
        engine.render_frame_at(clock).unwrap();
        engine.backend_mut().wait_idle().unwrap();
    }
    let preview = engine.backend().scene.as_ref().unwrap().scale_pages.lock().unwrap().expected().and_then(|frame| frame.preview_for(engine.document().working.target.unwrap()).map(|preview| preview.level()));
    assert!(preview.is_some_and(|level| level > 0), "the stroke previews at a reduced level: {preview:?}");
    let reach = PixelRect::new(0, 0, 512, 512);
    let stale: Vec<_> = engine.backend().scale_display.as_ref().unwrap().exact_cells().into_iter()
        .filter(|(cell, exact)| !exact && cell.intersect(reach).is_empty()).map(|(cell, _)| cell).collect();
    assert!(stale.is_empty(), "cells the stroke and its preview do not reach lost their exact pixels: {stale:?}");
}

#[test]
fn idle_spatial_refinement_bounds_pass_work_and_yields_between_distant_contacts() {
    let mut doc = document_at([2048;2]);
    let extent = doc.composition().size;
    let paint = source_at(&doc,0);
    let mut program = (*crate::tests::fixture("exposure").program()).clone();
    program.alpha = layer_core::EffectAlpha::Filter;
    program.entry = "idle_average".into();
    program.wgsl = "fn idle_average(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{return (fx_sample(p-vec2<f32>(16.,0.))+fx_sample(p+vec2<f32>(16.,0.)))*.5;}".into();
    program.passes = vec![layer_core::EffectPass {entry:program.entry.clone(),sampling:layer_core::EffectSampling::Neighborhood {radius:16}}].into();
    let effect = effect_occurrence(&mut doc,EffectInstance::new(Arc::new(program)),"local average");
    doc.artwork.occurrences.get_mut(effect).unwrap().attachment = layer_core::Attachment::Effect;
    insert_occurrence(&mut doc,effect,0);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut exact = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    exact.test.reference = true;
    let mut frame = packet(doc.scene(),extent);
    frame.composite_all = false;
    for renderer in [&mut r,&mut exact] {submit_published(renderer, frame);}
    assert_settled(&mut r,frame,&pixels(&exact,crate::test_support::document_texture(&exact)));
    let mut dabs = [[128.,128.],[1664.,1664.]].map(|position|crate::tests::test_dab(position,[0.9,0.1,0.3,1.],0.8));
    for dab in &mut dabs {dab.radii=[8.;2];}
    let mut batch = dab_batch(paint,crate::layer_tests::preset_style(DefaultBrushPreset::GPen),dabs[0].bounds().union(dabs[1].bounds()));
    batch.dab_count = 2;
    let stroke = FramePacket {dabs:&dabs,dab_batches:std::slice::from_ref(&batch),..frame};
    for renderer in [&mut r,&mut exact] {crate::test_support::submit_ready(renderer, stroke).unwrap();}
    crate::test_support::complete(&r);
    r.metrics.frame_composited_pages.clear();
    let mut scene=r.scene.take().unwrap();
    let mut encoder=crate::submission::CommandEncoder::new(&r.device,&Default::default());
    {let mut work=crate::test_support::work(false);scene.refine_display(&mut r,frame,&mut encoder,&mut work).unwrap();}
    r.uploads.finish(&encoder);encoder.submit(&r.queue);
    r.scene=Some(scene);
    assert_only_readers_composed(&r.metrics.frame_composited_pages,[[0,0],[6,6]],16,extent);
    let output = page_rect([0,0]);
    let scene = r.scene.as_ref().unwrap();
    assert_eq!(scene.cached_capture_window(frame.scene,output).in_frame(extent).area(),272u64.pow(2),"the document-edge page reads only its declared halo");
    let submissions = r.metrics.submissions;
    r.background_ready=Arc::new(std::sync::atomic::AtomicBool::new(false));
    r.background_refinement=true;
    let dab=crate::tests::test_dab([640.,640.],[0.1,0.7,0.3,1.],0.8);
    let batch=dab_batch(paint,crate::layer_tests::preset_style(DefaultBrushPreset::GPen),dab.bounds());
    let stroke=FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),..frame};
    for renderer in [&mut r,&mut exact] {crate::test_support::submit_ready(renderer, stroke).unwrap();}
    assert!(r.metrics.submissions>submissions,"fresh paint interrupts unfinished spatial refinement");
    r.background_ready.store(true,std::sync::atomic::Ordering::Release);
    assert_settled(&mut r,frame,&pixels(&exact,crate::test_support::document_texture(&exact)));
}

#[test]
fn cold_multilayer_idle_refinement_finishes_with_a_bounded_source_batch() {
    use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey};
    let extent = [PAGE_SIZE * 8, PAGE_SIZE * 2];
    let mut doc = document_at(extent);
    let paint = primary_paint(&doc);
    doc.artwork.paint.get_mut(paint).unwrap().base = None;
    for layer in 0..4 {
        let occurrence = if layer == 0 { doc.scene().order()[0] } else {
            let occurrence = paint_occurrence(&mut doc, "Ink", None);
            insert_occurrence(&mut doc, occurrence, 0);
            occurrence
        };
        doc.artwork.occurrences.get_mut(occurrence).unwrap().opacity = 0.72;
        let OccurrenceContent::Paint(paint) = doc.scene().occurrence(occurrence).unwrap().content else { unreachable!() };
        let mut data = RasterData::default();
        for y in 0..2 {
            for x in 0..8 {
                let pixel = [31 + layer * 41, 17 + x as u8 * 23, 37 + y as u8 * 53, 255];
                let blob = TileBlob::encode(doc.composition().color.paint_descriptor(),
                    &pixel.repeat(PAGE_SIZE.pow(2) as usize)).unwrap();
                data.tiles.insert(TileKey { plane: RasterPlane::Color, coordinate: [x, y] }, RasterTile::backed(blob));
            }
        }
        doc.artwork.paint.get_mut(paint).unwrap().raster = RasterRevision::backed(data);
    }
    let authored = doc.artwork.clone();
    let mut exact = crate::memory::memory_tests::legacy_scene_renderer(doc.composition().color);
    crate::test_support::submit_settled(&mut exact, packet(doc.scene(), extent));
    let expected = pixels(&exact, crate::test_support::document_texture(&exact));
    let mut r = crate::memory::memory_tests::renderer(doc.composition().color,
        layer_core::DeviceMemoryFacts { unified: true, ..Default::default() }).unwrap();
    let mut frame = packet(doc.scene(), extent);
    frame.composite_all = false;
    frame.view = crate::test_support::view([extent[0] / 4, extent[1] / 4]);
    frame.view.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
    submit_published(&mut r, frame);
    evict_view(&r);
    assert!(r.next_frame()==layer_render::FrameDemand::Work, "the evicted Fit view streams its exact cells again");
    crate::test_support::complete(&r);
    crate::memory::memory_tests::lower_memory_to_floor(&mut r);
    for _ in 0..(page_coordinates(PixelRect::full(extent)).count() * 4).div_ceil(SOURCE_SLOTS) + 1 {
        r.publish_memory();
        r.factory.memory_budget().flush_reports();
        r.refresh_memory_limits();
        r.shader_idle(true, true);
        r.after_present();
        crate::test_support::complete(&r);
    }
    assert!(r.source_tiles.borrow().free_slots() >= SOURCE_SLOTS + 4);
    let cache=r.scale_display.as_ref().unwrap();
    for id in doc.scene().order().iter().filter_map(|&owner|doc.scene().source_target(owner)) {
        for level in 0..=cache.plan.level as u32 {cache.pages.lock().unwrap().remove_source_level(id,level);}
    }
    let pages = page_coordinates(PixelRect::full(extent)).count();
    crate::scene::sources::Inputs::begin_accepted_reads();
    let mut completed_batches = Vec::new();
    let mut frames = 0;
    for _ in 0..pages * 4 + 8 {
        if r.next_frame()!=layer_render::FrameDemand::Work { break; }
        crate::test_support::complete(&r);
        crate::test_support::settle_decodes(&mut r);
        let before = r.scale_display.as_ref().unwrap().shown_cells().iter().filter(|(_,exact)|*exact==Some(true)).count();
        crate::test_support::submit_ready(&mut r, frame).unwrap();
        frames += 1;
        let after = r.scale_display.as_ref().unwrap().shown_cells().iter().filter(|(_,exact)|*exact==Some(true)).count();
        if after > before { completed_batches.push(after - before); }
    }
    assert!(r.next_frame()!=layer_render::FrameDemand::Work, "idle refinement must finish; frames={frames}, completed batches={completed_batches:?}");
    assert!(!completed_batches.is_empty(), "idle frames complete at least one cell at the requested level");
    let cache = r.scale_display.as_ref().unwrap();
    assert_eq!(cache.plan.level,2);
    assert!(cache.output_complete(),"every current-level cell must finish exactly");
    assert!(quality(&display_pixels(&r), &expected, cache.plan, cache.texture().format())[2] < 2e-5);
    assert_eq!(doc.artwork, authored);
    let reads=crate::scene::sources::Inputs::take_accepted_read_results();
    assert!(reads.iter().map(|(count,_)|count).sum::<usize>()>0,"cold exact refinement must consume decoded sources");
    assert!(reads.iter().all(|(_,unexpected)|unexpected.is_empty()),"{reads:?}");
}

#[test]
fn settled_photo_pages_survive_warm_zoom_and_pan() {
    use layer_core::color::{DocumentColor, RgbSpace};
    let extent = [6000, 4000];
    let mut doc = document_at(extent);
    composition_mut(&mut doc).color = DocumentColor {
        space: RgbSpace::ProPhoto, depth: SampleDepth::U16,
    };
    composition_mut(&mut doc).blend = layer_core::BlendSpace::Linear;
    for _ in 0..31 {
        let paint = paint_occurrence(&mut doc, "Empty", None);
        insert_occurrence(&mut doc, paint, 1);
    }
    for (name, key, value) in [
        ("exposure", "exposure", 0.25),
        ("white_balance", "temperature", 4.),
        ("levels", "gamma", 1.08),
        ("hue_saturation", "saturation", 5.),
        ("color_balance", "midtones_red", 2.),
    ] {
        let mut effect = layer_core::EffectInstance::new(
            layer_core::bundled_effect_catalog().get(name).unwrap().program());
        effect.set(key, layer_core::EffectValue::Number(value)).unwrap();
        let occurrence = effect_occurrence(&mut doc, effect, name);
        insert_occurrence(&mut doc, occurrence, 0);
    }
    let mut r = crate::memory::memory_tests::legacy_scene_renderer(doc.composition().color);
    let mut frame = packet(doc.scene(), extent);
    frame.composite_all = false;
    frame.view = crate::test_support::view([1500, 1000]);
    frame.view.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
    crate::test_support::submit_settled(&mut r, frame);
    let fitted = display_pixels(&r);
    assert!(fitted.iter().all(|pixel| pixel.iter().all(|value| value.is_finite())));
    assert!(fitted.iter().any(|pixel| pixel[3] > 0.99));
    assert_presentation_mip(&r);
    assert!(r.scale_display.as_ref().unwrap().retained_ready());
    let views=[(0.5,-700.,-400.),(0.5,-760.,-440.),(0.25,0.,0.)];
    for (zoom,x,y) in views {
        frame.view.document_to_surface=[zoom,0.,0.,zoom,x,y];
        crate::test_support::submit_settled(&mut r,frame);
        assert!(r.scale_display.as_ref().unwrap().retained_ready());
        assert_presentation_mip(&r);
    }
    let work=r.metrics.composited_pixels;
    let reads=r.source_cache_work();
    let overview=overview_plan(display_mips::Plan::at(extent,1),r.memory.display_limit()).size.into_iter().map(u64::from).product::<u64>();
    for (zoom,x,y) in views {
        frame.view.document_to_surface = [zoom, 0., 0., zoom, x, y];
        crate::test_support::submit_settled(&mut r, frame);
        assert!(r.metrics.composited_pixels-work<=overview,
            "unchanged navigation samples already committed photo pages and composes at most one new overview");
        assert_eq!(r.source_cache_work(),reads,"warm revisits neither read nor re-upload source pages");
        assert_presentation_mip(&r);
    }
    assert!(crate::test_support::max_error(&display_pixels(&r), &fitted) < 2e-5);
}

#[test]
fn settled_composition_reuses_every_zoom_and_refines_only_changed_pages() {
    let mut doc = document_at([769, 513]);
    composition_mut(&mut doc).color.depth = SampleDepth::F32;
    let extent = doc.composition().size;
    let mut r = crate::memory::memory_tests::legacy_scene_renderer(doc.composition().color);
    let mut exact = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    exact.test.reference = true;
    let mut frame = packet(doc.scene(), extent);
    frame.composite_all = false;
    frame.view.document_to_surface = [0.125, 0., 0., 0.125, 0., 0.];
    submit_published(&mut r, frame); submit_published(&mut exact, frame);
    let drawing_target = r.scale_display.as_ref().unwrap().texture().clone();
    assert_settled(&mut r, frame, &pixels(&exact, crate::test_support::document_texture(&exact)));
    assert_eq!(r.scale_display.as_ref().unwrap().texture(), &drawing_target, "settling repairs the drawing texture in place");
    assert!(r.scale_display.as_ref().unwrap().retained_ready());
    assert!(r.scale_display.as_ref().unwrap().exact_cells().iter().all(|(_, exact)| *exact), "the settled view is exact");
    let view=r.scale_display.as_ref().unwrap();
    let nav=r.navigator.cache().unwrap();
    let area=u64::from(view.plan.size[0])*u64::from(view.plan.size[1])
        +if nav.plan.level==view.plan.level {0}else {u64::from(nav.plan.size[0])*u64::from(nav.plan.size[1])};
    assert_eq!(r.metrics.composited_pixels,area,"publishing and settling compose each texel of the requested levels once");
    let zooms=[1.,2.,0.25,0.125,0.5];
    for zoom in zooms {
        frame.view.document_to_surface=[zoom,0.,0.,zoom,-40.,-20.];
        crate::test_support::submit_ready(&mut r,frame).unwrap();
        assert_settled(&mut r,frame,&pixels(&exact,crate::test_support::document_texture(&exact)));
    }
    let work=r.metrics.composited_pixels;
    let reads=r.source_cache_work();
    for zoom in zooms {
        frame.view.document_to_surface = [zoom, 0., 0., zoom, -40., -20.];
        crate::test_support::submit_ready(&mut r, frame).unwrap();
        assert!(r.scale_display.as_ref().unwrap().retained_ready());
        assert_eq!(r.source_cache_work(),reads,"a warmed level cannot reload sources");
        assert_eq!(r.metrics.composited_pixels, work, "camera motion only samples settled pixels");
        assert_settled(&mut r, frame, &pixels(&exact, crate::test_support::document_texture(&exact)));
        assert_presentation_mip(&r);
    }
    let drawing_target = r.scale_display.as_ref().unwrap().texture().clone();
    let target = source_at(&doc, 0);
    let dab = crate::tests::test_dab([90., 80.], [0.9, 0.1, 0.3, 1.], 0.8);
    let batch = dab_batch(target, crate::layer_tests::preset_style(DefaultBrushPreset::GPen), dab.bounds());
    let view = frame.view;
    doc.apply(layer_core::Edit::SetRaster { target, revision: layer_core::raster::RasterRevision::pending() }).unwrap();
    frame = FramePacket { view, composite_all: false, ..packet(doc.scene(), extent) };
    let work = r.metrics.composited_pixels;
    crate::test_support::submit_ready(&mut r, FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), ..frame }).unwrap();
    let drawn=r.metrics.composited_pixels-work;
    crate::test_support::finish_pending(&mut r, frame.view).unwrap();
    exact = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    exact.test.reference = true;
    submit_published(&mut exact, frame);
    assert_eq!(r.scale_display.as_ref().unwrap().texture(), &drawing_target, "drawing updates the resident level");
    assert!(drawn>0 && drawn<=u64::from(PAGE_SIZE).pow(2),"the capture frame redoes the one touched page and nothing else: {drawn} texels");
    let cells=r.scale_display.as_ref().unwrap().exact_cells();
    assert!(cells.len()>1 && cells.iter().all(|(_,exact)|*exact),"the capture frame leaves every cell exact: {cells:?}");
    let work = r.metrics.composited_pixels;
    assert_settled(&mut r, frame, &pixels(&exact, crate::test_support::document_texture(&exact)));
    assert_eq!(r.metrics.composited_pixels,work,"idle settling has nothing left to repair");
    assert_eq!(r.scale_display.as_ref().unwrap().texture(), &drawing_target, "dirty repair preserves the presentation binding");
    frame.view.document_to_surface = [1., 0., 0., 1., 0., 0.];
    crate::test_support::submit_ready(&mut r, frame).unwrap();
    assert_settled(&mut r, frame, &pixels(&exact, crate::test_support::document_texture(&exact)));
    let mut preview = layer_render::TransformPreview::single(1, true, source_at(&doc, 0),
        None, layer_core::ImageTransform::affine(Affine::translation(Point { x: 23., y: 17. })));
    frame.view.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
    for moving in [true, false] {
        preview.moving = moving;
        for renderer in [&mut r, &mut exact] { renderer.set_transform_preview(Some(&preview)).unwrap(); crate::test_support::submit_ready(renderer, frame).unwrap(); }
        if !moving {
            assert_settled_with(&mut r, frame, &pixels(&exact, crate::test_support::document_texture(&exact)), |fresh| {
                fresh.set_transform_preview(Some(&preview)).unwrap();
                crate::test_support::submit_settled(fresh, frame);
            });
        }
        crate::test_support::assert_same_canonical(&mut r, &mut exact);
    }
    for renderer in [&mut r, &mut exact] { renderer.set_transform_preview(None).unwrap(); crate::test_support::submit_ready(renderer, frame).unwrap(); }
    assert_settled(&mut r, frame, &pixels(&exact, crate::test_support::document_texture(&exact)));
    frame.view.width_px = 128;
    frame.view.height_px = 96;
    frame.view.document_to_surface = [1., 0., 0., 1., -40., -20.];
    for renderer in [&mut r, &mut exact] { crate::test_support::submit_ready(renderer, frame).unwrap(); }
    let view = frame.view;
    doc.apply(layer_core::Edit::SetRaster { target, revision: layer_core::raster::RasterRevision::pending() }).unwrap();
    frame = FramePacket { view, composite_all: false, ..packet(doc.scene(), extent) };
    crate::test_support::submit_committed(&mut r, FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), ..frame }).unwrap();
    exact = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    exact.test.reference = true;
    submit_published(&mut exact, frame);
    assert_settled(&mut r, frame, &pixels(&exact, crate::test_support::document_texture(&exact)));
    let mut program = (*crate::tests::fixture("gaussian_blur").program()).clone();
    program.resolution = layer_core::EffectResolution::Native;
    let effect=effect_occurrence(&mut doc,EffectInstance::new(Arc::new(program)),"effect");
    insert_occurrence(&mut doc,effect,0);
    frame = packet(doc.scene(), extent);
    frame.view.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
    submit_published(&mut r, frame); submit_published(&mut exact, frame);
    assert!(!r.scale_display.as_ref().unwrap().has_pending_work(&r));
    assert_settled(&mut r, frame, &pixels(&exact, crate::test_support::document_texture(&exact)));
}
use layer_core::{Affine, EffectInstance, EffectValue, Point};

#[test]
fn global_filters_evict_optional_levels_before_rejecting_the_document() {
    let mut doc = document_at([65, 33]);
    composition_mut(&mut doc).size=[2561;2];
    paint_mut(&mut doc,0).domain = [2561;2];
    let front=copy_paint(&mut doc,0);
    doc.artwork.occurrences.get_mut(front).unwrap().opacity=0.5;
    insert_occurrence(&mut doc,front,0);
    let extent = doc.composition().size;
    let mut r = crate::memory::memory_tests::legacy_scene_renderer(doc.composition().color);
    let mut frame = packet(doc.scene(), extent);
    frame.composite_all = false;
    frame.view.width_px=extent[0];frame.view.height_px=extent[1];
    frame.view.document_to_surface=[1.,0.,0.,1.,0.,0.];
    r.begin_frame_memory(frame);
    submit_published(&mut r, frame);
    for _ in 0..=page_coordinates(PixelRect::full(extent)).count() {
        if r.next_frame()!=layer_render::FrameDemand::Work { break; }
        r.wait_idle().unwrap();
        crate::test_support::submit_ready(&mut r, frame).unwrap();
    }
    crate::test_support::complete(&r);
    assert!(r.next_frame()!=layer_render::FrameDemand::Work);
    let cache=r.scale_display.as_ref().unwrap();
    let old_root=cache.graph.root.clone().unwrap();
    let resident=cache.pages.lock().unwrap().bytes();
    assert!(resident>0);
    let mut program = (*crate::tests::fixture("gaussian_blur").program()).clone();
    program.resolution = layer_core::EffectResolution::Native;
    program.passes = vec![layer_core::EffectPass { entry: program.entry.clone(), sampling: layer_core::EffectSampling::Document }].into();
    let effect=effect_occurrence(&mut doc,EffectInstance::new(Arc::new(program)),"effect");
    insert_occurrence(&mut doc,effect,0);
    frame = packet(doc.scene(), extent);
    frame.view.document_to_surface = [0.125, 0., 0., 0.125, 0., 0.];
    let _budget = crate::memory::memory_tests::display_frame_with_budget(&mut r, frame, 256 << 20);
    assert_eq!(r.image_pixel_budget(0),256 << 20);
    assert!(windows::Plan::new(doc.scene(), extent, r.image_pixel_budget(resident), r.device.limits().max_texture_dimension_2d).is_err());
    assert!(windows::Plan::new(doc.scene(), extent, r.image_pixel_budget(0), r.device.limits().max_texture_dimension_2d).is_ok());
    submit_published(&mut r,frame);
    let kept=r.scale_display.as_ref().unwrap().pages.lock().unwrap().retained_pages().into_iter().filter(|page|page.key.expression==old_root).count();
    let bytes=r.scale_display.as_ref().unwrap().pages.lock().unwrap().bytes();
    assert!(bytes<=256<<20,"global work keeps {kept} old-content pages only beside the drawing within its budget: {bytes}");
    assert!(!r.scale_display.as_ref().unwrap().has_pending_work(&r));
    let mut exact = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    exact.test.reference = true;
    submit_published(&mut exact, frame);
    assert_settled(&mut r, frame, &pixels(&exact, crate::test_support::document_texture(&exact)));
}

fn visible_pixels(r:&WgpuRasterizer,view:layer_render::ViewState)->Vec<[f32;4]> {
    let cache=r.scale_display.as_ref().unwrap();let plan=cache.plan;
    let area=paint_transform::aligned(display_mips::view_bounds(view,plan.extent,0).unwrap(),1<<plan.level,plan.extent).intersect(plan.bounds);
    window_pixels(r,cache.pixels.root().unwrap(),display_mips::Plan::window(plan.extent,plan.level,area))
}

fn finish_exact_refinement(r:&mut WgpuRasterizer,frame:FramePacket<'_>,woken:&std::sync::mpsc::Receiver<()>,bound:u64,context:&str) {
    let units=|counts:crate::test_support::PassCounts|crate::test_support::PassCounts::snapshot().delta(counts).destination_units;
    let (counts,deadline)=(crate::test_support::PassCounts::snapshot(),std::time::Instant::now()+READBACK_TIMEOUT);
    let mut audit=crate::frame_demand::DemandAudit::default();
    while woken.try_recv().is_ok() {}
    while frame_demanded(r,frame.view,woken,deadline,context) {
        assert!(std::time::Instant::now()<deadline,"{context}: exact refinement keeps demanding frames: {:?}",r.outstanding_terms());
        audit.begin(r);
        crate::test_support::submit_ready(r,frame).unwrap();r.wait_idle().unwrap();
        audit.end(r,format_args!("{context}"));
        assert!(units(counts)<=bound,"{context}: exact refinement attempted {} units, more than one for each of its {bound} native pages and window cells",units(counts));
    }
    for _ in 0..3 {
        let (counts,before)=(crate::test_support::PassCounts::snapshot(),(r.metrics.composited_pixels,r.composite_revision,r.navigator.revision));
        crate::test_support::submit_ready(r,frame).unwrap();r.wait_idle().unwrap();
        assert_eq!((units(counts),(r.metrics.composited_pixels,r.composite_revision,r.navigator.revision)),(0,before),"{context}: a frame after exact refinement does work");
        assert!(r.settled() && r.next_frame()!=layer_render::FrameDemand::Work,"{context}: a frame after exact refinement leaves demand: {:?}",r.outstanding_terms());
    }
}

#[test]
fn native_filter_windows_share_display_storage_and_preserve_halos_during_navigation() {
    for space in layer_core::BlendSpace::ALL {
        let mut doc = document_at([1541, 771]);
        let extent = doc.composition().size;
        let mut program = (*crate::tests::fixture("gaussian_blur").program()).clone();
        program.resolution = layer_core::EffectResolution::Native;
        let mut instance = EffectInstance::new(Arc::new(program));
        instance.set("sigma", EffectValue::Number(7.)).unwrap();
        let effect=effect_occurrence(&mut doc,instance,"effect");
        insert_occurrence(&mut doc,effect,0);
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        r.native_edit.as_mut().unwrap().image_pixel_bytes = Some(8 * 1024 * 1024);
        let (wake, woken) = std::sync::mpsc::channel();
        r.set_preparation_wake(Arc::new(move || { let _ = wake.send(()); }));
        let mut exact = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        exact.test.reference = true;
        let cells = |cache: &Cache| pages::coordinates(cache.plan.bounds, cache.plan.level).count();
        let mut camera = None;
        for (zoom, x, opacity) in [(0.5, -192., 0.8), (0.5, -384., 0.8), (1., -512., 0.8), (1., -512., 0.4), (0.125, 0., 0.4)] {
            occurrence_mut(&mut doc,1).opacity = opacity;
            let mut frame = packet(doc.scene(), extent);
            frame.blend_space = space;
            frame.view.width_px = 96;
            frame.view.height_px = 64;
            frame.view.document_to_surface = [zoom, 0., 0., zoom, x, -32.];
            submit_published(&mut r, frame); submit_published(&mut exact, frame);
            let cache = r.scale_display.as_ref().unwrap();
            cache.assert_native_effect_scope(frame.scene);
            let context = format!("{space:?}, zoom {zoom}, x {x}, opacity {opacity}");
            let units = page_coordinates(PixelRect::full(extent)).count() + cells(cache) + cache.overview.as_deref().map_or(0, cells) + r.navigator.cache().map_or(0, cells);
            let published = visible_pixels(&r, frame.view);
            finish_exact_refinement(&mut r, FramePacket { composite_all: false, ..frame }, &woken, units as u64, &context);
            if camera.replace(frame.view) == Some(frame.view) {
                assert!(visible_pixels(&r, frame.view) == published, "{context}: exact refinement changed the picture the opacity change had published");
            }
            assert_settled(&mut r, frame, &pixels(&exact, crate::test_support::document_texture(&exact)));
        }
    }
}

#[test]
fn idle_display_refines_an_overview_created_during_transform_motion() {
    let doc = document_at([1541, 771]);
    let extent = doc.composition().size;
    let mut preview = layer_render::TransformPreview::single(1, true, source_at(&doc, 0),
        None, layer_core::ImageTransform::affine(
            Affine::around(Point { x: 770., y: 385. }, [0.8, 0.9], 0.15, Point::default())));
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut exact = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    exact.test.reference = true;
    let mut frame = packet(doc.scene(), extent);
    frame.composite_all = false;
    frame.view.width_px = 96;
    frame.view.height_px = 64;
    frame.view.document_to_surface = [0.25, 0., 0., 0.25, -96., -32.];
    r.set_transform_preview(Some(&preview)).unwrap(); submit_published(&mut r, frame);
    assert!(r.next_frame()!=layer_render::FrameDemand::Work);
    preview.moving = false;
    r.set_transform_preview(Some(&preview)).unwrap(); submit_published(&mut r, frame);
    exact.set_transform_preview(Some(&preview)).unwrap(); crate::test_support::submit_settled(&mut exact, frame);
    assert_settled(&mut r, frame, &pixels(&exact, crate::test_support::document_texture(&exact)));
}

#[test]
fn animated_display_invalidates_retained_pixels_when_time_changes() {
    let mut doc = document();
    let extent = doc.composition().size;
    let mut program = crate::tests::with_time_controls((*crate::tests::fixture("exposure").program()).clone());
    program.id = "time_probe".into();
    program.entry = "time_probe".into();
    program.wgsl = "fn time_probe(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{return vec4(c.rgb*(.5+.1*fx_time(b)),c.a);}".into();
    let effect=effect_occurrence(&mut doc,EffectInstance::new(Arc::new(program)),"effect");
    insert_occurrence(&mut doc,effect,0);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut exact = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    exact.test.reference = true;
    let mut frame = packet(doc.scene(), extent);
    frame.view.document_to_surface = [0.125, 0., 0., 0.125, 0., 0.];
    submit_published(&mut r, frame); submit_published(&mut exact, frame);
    let original = display_pixels(&r);
    frame.composite_all = false;
    frame.time_seconds = 2.;
    crate::test_support::submit_ready(&mut r, frame).unwrap(); submit_published(&mut exact, frame);
    let animated = display_pixels(&r);
    assert!(original != animated, "animation changes retained display output");
    let error = quality(&animated, &pixels(&exact, crate::test_support::document_texture(&exact)), r.scale_display.as_ref().unwrap().plan, r.scale_display.as_ref().unwrap().texture().format());
    assert!(error[2] < 0.002, "animated display {error:?}");
    let dab = crate::tests::test_dab([30., 30.], [0.9, 0.1, 0.3, 1.], 0.8);
    let batch = dab_batch(source_at(&doc, 1), crate::layer_tests::preset_style(DefaultBrushPreset::GPen), dab.bounds());
    frame.time_seconds = 3.;
    let painting = FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), ..frame };
    crate::test_support::submit_ready(&mut r, painting).unwrap(); submit_published(&mut exact, painting);
    let error = quality(&display_pixels(&r), &pixels(&exact, crate::test_support::document_texture(&exact)), r.scale_display.as_ref().unwrap().plan, r.scale_display.as_ref().unwrap().texture().format());
    assert!(error[2] < 0.002, "animation advances outside the simultaneous paint contact {error:?}");
}

#[test]
fn idle_display_refines_paused_transform_windows() {
    for space in layer_core::BlendSpace::ALL {
        let doc = document_at([1541, 771]);
        let extent = doc.composition().size;
        let preview = layer_render::TransformPreview::single(1, false, source_at(&doc, 0), None,
            layer_core::ImageTransform::affine(Affine::around(Point { x: 770., y: 385. }, [0.9, 0.8], 0.17, Point::default())));
        let mut r = crate::memory::memory_tests::legacy_scene_renderer(doc.composition().color);
        let mut exact = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        exact.test.reference = true;
        for renderer in [&mut r, &mut exact] { renderer.set_transform_preview(Some(&preview)).unwrap(); }
        let mut frame = packet(doc.scene(), extent);
        frame.blend_space = space;
        frame.composite_all = false;
        frame.view.width_px = 96;
        frame.view.height_px = 64;
        for (x, y) in [(0., 0.), (-180., -60.), (-290., -120.), (0., 0.)] {
            frame.view.document_to_surface = [0.25, 0., 0., 0.25, x, y];
            working_scene_frame(&mut r, frame);
            submit_published(&mut r, frame); crate::test_support::submit_settled(&mut exact, FramePacket { composite_all: true, ..frame });
            assert_settled(&mut r, frame, &pixels(&exact, crate::test_support::document_texture(&exact)));
        }
        frame.view.width_px = extent[0];
        frame.view.height_px = extent[1];
        working_scene_frame(&mut r, frame);
        assert_settled(&mut r, frame, &pixels(&exact, crate::test_support::document_texture(&exact)));
    }
}

#[test]
fn idle_display_reuses_global_effect_dependencies_until_the_next_edit() {
    let mut doc = document();
    let extent = doc.composition().size;
    let mut program = (*crate::tests::fixture("gaussian_blur").program()).clone();
    program.id = "global_probe".into();
    program.entry = "global_probe".into();
    program.wgsl = "fn global_probe(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{return fx_sample(fx_extent()-p)*.6+fx_original(p)*.4;}".into();
    program.lookups = Arc::new([]);
    program.passes = vec![layer_core::EffectPass { entry: program.entry.clone(), sampling: layer_core::EffectSampling::Document }].into();
    let effect=effect_occurrence(&mut doc,EffectInstance::new(Arc::new(program)),"effect");
    insert_occurrence(&mut doc,effect,0);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut exact = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    exact.test.reference = true;
    for opacity in [0.7, 0.4] {
        occurrence_mut(&mut doc,1).opacity = opacity;
        let frame = packet(doc.scene(), extent);
        let earlier = r.scene.as_ref().map_or(0, |scene| scene.image_pass_pixels());
        submit_published(&mut r, frame); submit_published(&mut exact, frame);
        let deadline=std::time::Instant::now()+READBACK_TIMEOUT;
        while r.scene.as_ref().unwrap().image_pass_pixels()==earlier {
            crate::test_support::submit_ready(&mut r, FramePacket { composite_all: false, ..frame }).unwrap();
            r.wait_idle().unwrap();
            assert!(std::time::Instant::now()<deadline,"global effect work must start");
        }
        assert_settled(&mut r, frame, &pixels(&exact, crate::test_support::document_texture(&exact)));
        assert_eq!(r.scene.as_ref().unwrap().image_pass_pixels() - earlier, u64::from(extent[0]) * u64::from(extent[1]), "unchanged global dependencies execute once across all requested pages");
        let work = r.scene.as_ref().unwrap().image_pass_pixels();
        crate::test_support::submit_ready(&mut r, FramePacket { composite_all: false, ..frame }).unwrap();
        assert_eq!(r.scene.as_ref().unwrap().image_pass_pixels(), work, "unchanged global dependencies execute once");
    }
}

#[test]
fn idle_display_refines_spatial_effects_and_invalidates_committed_paint() {
    for space in layer_core::BlendSpace::ALL {
        let mut doc = document();
        let extent = doc.composition().size;
        let paint = source_at(&doc, 0);
        let effect=effect_occurrence(&mut doc,EffectInstance::new(crate::tests::fixture("gaussian_blur").program()),"blur");
        set_effect_value(&mut doc,effect,"sigma",EffectValue::Number(7.));
        let mask=coverage_mask(&mut doc,effect,[0, 0],None);
        doc.artwork.coverage.get_mut(mask).unwrap().default_coverage=0.7;
        insert_occurrence(&mut doc,effect,0);
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut exact = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        exact.test.reference = true;
        let mut frame = packet(doc.scene(), extent);
        frame.blend_space = space;
        frame.view.document_to_surface = [0.125, 0., 0., 0.125, 0., 0.];
        submit_published(&mut r, frame); submit_published(&mut exact, frame);
        assert_settled(&mut r, frame, &pixels(&exact, crate::test_support::document_texture(&exact)));
        let dab = crate::tests::test_dab([254., 128.], [0.9, 0.1, 0.3, 1.], 0.8);
        let batch = dab_batch(paint, crate::layer_tests::preset_style(DefaultBrushPreset::GPen), dab.bounds());
        let stroke = FramePacket { composite_all: false, dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), ..frame };
        crate::test_support::submit_ready(&mut r, stroke).unwrap(); submit_published(&mut exact, stroke);
        assert_settled_with(&mut r, frame, &pixels(&exact, crate::test_support::document_texture(&exact)), |fresh| {
            crate::test_support::submit_settled(fresh, frame);
            crate::test_support::submit_settled(fresh, stroke);
        });
    }
}

#[test]
fn a_contact_on_published_clipped_paint_composes_only_the_cell_under_it() {
    fn frame(doc: &Document) -> FramePacket<'_> {
        let mut frame = packet(doc.scene(), doc.composition().size);
        frame.composite_all = false;
        frame.blend_space = layer_core::BlendSpace::Perceptual;
        frame.view.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
        frame
    }
    fn settle(r: &mut WgpuRasterizer, doc: &Document) {
        for step in 0..=65 {
            if r.next_frame()!=layer_render::FrameDemand::Work { break; }
            assert!(step < 65);
            r.wait_idle().unwrap();
            crate::test_support::submit_ready(r, frame(doc)).unwrap();
        }
        r.wait_idle().unwrap();
    }
    fn verify(r: &mut WgpuRasterizer, doc: &Document) {
        for tile in doc.scene().raster(source_at(doc, 0)).unwrap().wait_data().unwrap().tiles.values() { tile.wait_backing().unwrap(); }
        let mut exact = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        exact.test.reference = true;
        submit_published(&mut exact, frame(doc));
        assert_settled(r, frame(doc), &pixels(&exact, crate::test_support::document_texture(&exact)));
    }
    let mut doc = document_at([2048; 2]);
    let paint = paint_occurrence(&mut doc, "clipped paint", None);
    insert_occurrence(&mut doc, paint, 0);
    occurrence_mut(&mut doc, 0).opacity = 0.35;
    set_attachment_at(&mut doc, 0, true);
    let target = source_at(&doc, 0);
    doc.working.occurrence = Some(paint);
    doc.working.target = Some(target);
    let mut r = crate::memory::memory_tests::renderer(doc.composition().color,
        layer_core::DeviceMemoryFacts { budget_bytes: Some(2 << 30), ..Default::default() }).unwrap();
    submit_published(&mut r, frame(&doc));
    settle(&mut r, &doc);
    let mut checkpoint = None;
    for (contact, position) in [[128., 128.], [1664., 1664.]].into_iter().enumerate() {
        doc.apply(layer_core::Edit::SetRaster { target, revision: layer_core::raster::RasterRevision::pending() }).unwrap();
        let mut dab = crate::tests::test_dab(position, [0.9, 0.1, 0.3, 1.], 0.8);
        dab.radii = [8.; 2];
        let mut batch = dab_batch(target, crate::layer_tests::preset_style(DefaultBrushPreset::GPen), dab.bounds());
        batch.stroke_id = layer_core::StrokeId(contact as u64 + 1);
        r.metrics.frame_composited_pages.clear();
        crate::test_support::submit_committed(&mut r, FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), ..frame(&doc) }).unwrap();
        let cell = pages::bounds([contact as u32; 2], 2, [2048; 2]);
        let composed = &r.metrics.frame_composited_pages;
        assert!(contact == 0 || !composed.is_empty() && composed.iter().all(|(level, page)| *level == 2 && page_rect(*page).intersect(cell) == page_rect(*page)),
            "a contact on published paint composes only the cell under it: {composed:?}");
        assert_eq!(doc.scene().raster(target).unwrap().wait_data().unwrap().tiles.len(), contact + 1);
        if contact == 0 { checkpoint = Some(doc.scene().raster(target).unwrap().clone()); }
        settle(&mut r, &doc);
    }
    verify(&mut r, &doc);
    let checkpoint = checkpoint.unwrap();
    doc.apply(layer_core::Edit::SetRaster { target, revision: checkpoint.clone() }).unwrap();
    r.metrics.frame_composited_pages.clear();
    crate::test_support::submit_ready(&mut r, FramePacket { restore_rasters: &[(target, checkpoint)], ..frame(&doc) }).unwrap();
    assert!(r.metrics.frame_composited_pages.contains(&(2, [6, 6])), "restoration repairs the removed page");
    verify(&mut r, &doc);
}


#[test]
fn fit_refinement_accepts_native_input_quality_and_reaches_exact() {
    let extent=[256;2];let mut doc=crate::layer_tests::placement::paint_document(extent,"Fit native quality");
    crate::layer_tests::placement::set_source(&mut doc,rgba8_source(extent,|_,_|[31,71,113,255]));
    let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let view=layer_render::ViewState {width_px:64,height_px:64,document_to_surface:[0.25,0.,0.,0.25,0.,0.]};
    let frame=FramePacket {view,..packet(doc.scene(),extent)};
    for index in 0..32 {
        crate::test_support::submit_ready(&mut r,FramePacket {composite_all:index==0,..frame}).unwrap();
        crate::test_support::complete(&r);
        if r.scale_display.as_ref().is_some_and(Cache::output_complete) && r.next_frame()!=layer_render::FrameDemand::Work {break;}
    }
    let cache=r.scale_display.as_ref().unwrap();assert_eq!(cache.plan.level,2);
    assert!(cache.output_complete() && r.next_frame()!=layer_render::FrameDemand::Work,"a Fit request must finish its current-level exact producers");
    let mut exact=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();exact.test.reference=true;
    submit_published(&mut exact,packet(doc.scene(),extent));
    let expected=pixels(&exact,crate::test_support::document_texture(&exact));
    assert_eq!(cache.shown_cells(),vec![([0,0],Some(true))],"the current Fit cell is exact for the current signature");
    let actual=display_pixels(&r);let error=quality(&actual,&expected,cache.plan,cache.texture().format());
    assert!(error[2]<2e-5,"{error:?}: actual={:?}, expected={:?}",actual[0],expected[0]);
}

#[cfg(not(target_arch="wasm32"))]
#[test]
fn a_refused_refinement_takes_no_idle_frames_and_one_release_wakes_it() {
    let mut doc=document_at([1537,1025]);let extent=doc.composition().size;
    let mut r=crate::memory::memory_tests::legacy_scene_renderer(doc.composition().color);
    let (send,woken)=std::sync::mpsc::channel();
    r.set_preparation_wake(Arc::new(move||{let _=send.send(());}));
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;
    frame.view.document_to_surface=[0.125,0.,0.,0.125,0.,0.];
    let needs_exact=|r:&WgpuRasterizer|r.scale_display.as_ref().is_some_and(|cache|!cache.coverage_snapshot().ready(cache.plan.bounds,pages::Accuracy::Exact));
    r.begin_frame_memory(frame);
    crate::test_support::submit_settled(&mut r,frame);
    crate::test_support::complete(&r);r.device.retirement_handle().flush().unwrap();
    let display=r.scene_tiers.display.clone();
    let pages={
        let mut store=r.scale_display.as_ref().unwrap().pages.lock().unwrap();
        store.retained_pages().into_iter().map(|page|store.allocated(&page.key,crate::residency::Class::Visible).unwrap()).collect::<Vec<_>>()
    };
    let sources={
        let cache=r.source_tiles.borrow();let source=paint_at(&doc,0).base.as_ref().unwrap().image.storage();
        page_coordinates(PixelRect::full(extent)).filter_map(|coordinate|cache.prepared_view(source,coordinate).and_then(|view|cache.lease(view))).collect::<Vec<_>>()
    };
    assert!(!pages.is_empty() && !sources.is_empty(),"the fixture pins existing composite pages and decoded inputs");
    let held=(display.charge(display.grant().saturating_sub(display.used())),pages,sources);
    let owner=doc.scene().order()[0];
    let mut occurrence=doc.scene().occurrence(owner).unwrap().clone();occurrence.opacity=0.5;
    doc.apply(layer_core::Edit::Occurrence(layer_core::RecordChange::replace(&doc.artwork.occurrences,owner,Some(occurrence)).unwrap())).unwrap();
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;
    frame.view.document_to_surface=[0.125,0.,0.,0.125,0.,0.];
    crate::test_support::submit_ready(&mut r,frame).unwrap();crate::test_support::complete(&r);
    for _ in 0..16 {
        if r.next_frame()!=layer_render::FrameDemand::Work {break;}
        crate::test_support::submit_ready(&mut r,frame).unwrap();crate::test_support::complete(&r);
    }
    assert!(needs_exact(&r),"refinement is refused while the grant is held");
    while woken.try_recv().is_ok() {}
    assert_ne!(r.next_frame(),layer_render::FrameDemand::Work,"a refused refinement requests no idle frame");
    assert!(woken.recv_timeout(std::time::Duration::from_millis(200)).is_err(),"a refused refinement is not woken before a release");
    drop(held);
    woken.recv_timeout(std::time::Duration::from_secs(1)).expect("the release wakes the refused refinement");
    assert!(woken.recv_timeout(std::time::Duration::from_millis(200)).is_err(),"one release wakes it once");
    assert_eq!(r.next_frame(),layer_render::FrameDemand::Work,"the woken refinement runs");
    for _ in 0..64 {
        if !needs_exact(&r) {break;}
        crate::test_support::submit_ready(&mut r,frame).unwrap();crate::test_support::complete(&r);
    }
    assert!(!needs_exact(&r),"the woken refinement reaches exact");
}

#[cfg(not(target_arch="wasm32"))]
#[test]
fn an_overview_refused_before_it_shows_a_cell_waits_for_the_release_instead_of_requesting_frames() {
    let extent=[2304;2];let doc=document_at(extent);
    let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;
    frame.view.width_px=512;frame.view.height_px=512;
    frame.view.document_to_surface=[1.,0.,0.,1.,-896.,-896.];
    crate::test_support::submit_settled(&mut r,frame);
    let (send,woken)=std::sync::mpsc::channel();
    r.set_preparation_wake(Arc::new(move||{let _=send.send(());}));
    let objects=Arc::new(crate::residency::Tier::default());
    let refusal=objects.blocked(crate::residency::Class::Prefetch,1).expect("a full tier refuses a prefetch unit");
    let overview=r.scale_display.as_mut().unwrap().overview.as_mut().expect("the zoomed view keeps an overview");
    overview.pixels.take();overview.evict_window(overview.plan.bounds);overview.refuse(overview.plan.bounds,&refusal,crate::frame_demand::Allowance::Fresh);
    let committed=|r:&WgpuRasterizer|r.scale_display.as_ref().unwrap().overview.as_ref().unwrap().pixels.committed_root().is_some();
    let mut audit=crate::frame_demand::DemandAudit::default();
    for step in 0..4 {
        audit.begin(&r);
        crate::test_support::submit_ready(&mut r,frame).unwrap();crate::test_support::complete(&r);
        audit.end(&r,format_args!("refused step={step}"));
    }
    assert!(!committed(&r),"an overview whose every cell is refused shows no cell and commits no window");
    while woken.try_recv().is_ok() {}
    assert_ne!(r.next_frame(),layer_render::FrameDemand::Work,"an overview with only parked cells requests no frame");
    objects.update_limit(u64::MAX);
    woken.recv_timeout(std::time::Duration::from_secs(1)).expect("the release wakes the parked overview");
    crate::test_support::submit_settled(&mut r,frame);
    assert!(committed(&r),"the woken overview shows its cells and commits its window");
}

#[cfg(not(target_arch="wasm32"))]
fn owe_the_overview_its_compose_behind_a_full_store(r:&mut WgpuRasterizer,frame:FramePacket<'_>,source:SourceTarget)->Arc<crate::residency::Tier> {
    crate::test_support::submit_settled(r,frame);
    let cache=r.scale_display.as_ref().unwrap();
    let overview=cache.overview.as_deref().expect("the zoomed view keeps an overview");
    pages::evict_composite_pages_where(overview,&[overview.plan.bounds],|key|key.level==overview.plan.level);
    overview.evict_window(overview.plan.bounds);
    let mut store=cache.pages.lock().unwrap();
    for level in 0..=overview.plan.level as u32 {store.remove_source_level(source,level);}
    let tier=store.tier();tier.update_limit(0);
    tier
}

#[cfg(not(target_arch="wasm32"))]
#[test]
fn an_overview_cell_whose_source_is_refused_waits_on_that_refusal_instead_of_requesting_frames() {
    let extent=[2304;2];let doc=document_at(extent);
    let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;
    frame.view.width_px=512;frame.view.height_px=512;
    frame.view.document_to_surface=[1.,0.,0.,1.,-896.,-896.];
    let store=owe_the_overview_its_compose_behind_a_full_store(&mut r,frame,source_at(&doc,0));
    let (send,woken)=std::sync::mpsc::channel();
    r.set_preparation_wake(Arc::new(move||{let _=send.send(());}));
    for _ in 0..32 {
        crate::test_support::submit_ready(&mut r,frame).unwrap();crate::test_support::complete(&r);r.device.retirement_handle().flush().unwrap();
        if r.next_frame()!=layer_render::FrameDemand::Work {break;}
    }
    assert_ne!(r.next_frame(),layer_render::FrameDemand::Work,"an overview whose sources are refused asks for frames: {:?}",r.outstanding_terms());
    let cache=r.scale_display.as_ref().unwrap().overview.as_deref().unwrap();
    assert!(cache.refused(&r,cache.plan.bounds),"an overview cell whose source is refused waits on that refusal");
    while woken.try_recv().is_ok() {}
    store.update_limit(u64::MAX);
    woken.recv_timeout(std::time::Duration::from_secs(1)).expect("the release wakes the refused overview");
    crate::test_support::submit_settled(&mut r,frame);
    let cache=r.scale_display.as_ref().unwrap().overview.as_deref().unwrap();
    assert!(cache.displays(cache.plan.bounds),"the woken overview composes its cells");
}

#[cfg(not(target_arch="wasm32"))]
#[test]
fn refinement_makes_no_search_for_a_cell_still_owed_its_compose() {
    let extent=[2304;2];let doc=document_at(extent);
    let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;
    frame.view.width_px=512;frame.view.height_px=512;
    frame.view.document_to_surface=[1.,0.,0.,1.,-896.,-896.];
    let _store=owe_the_overview_its_compose_behind_a_full_store(&mut r,frame,source_at(&doc,0));
    let counts=crate::test_support::PassCounts::snapshot();
    let mut scene=r.scene.take().unwrap();
    let mut encoder=crate::submission::CommandEncoder::new(&r.device,&Default::default());
    {let mut work=crate::test_support::work(false);scene.refine_display(&mut r,frame,&mut encoder,&mut work).unwrap();}
    r.uploads.finish(&encoder);encoder.submit(&r.queue);r.scene=Some(scene);
    let delta=crate::test_support::PassCounts::snapshot().delta(counts);
    assert_eq!([delta.destination_units,delta.room_scans],[0,0],"refinement searched for overview cells whose compose is still owed");
}

#[test]
fn a_cell_waits_for_its_own_shaders_after_another_cell_finds_its_shaders_ready() {
    use crate::frame_demand::{Allowance,Input,Turn};
    let r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut scene=Scene::new(&r).unwrap();
    let pipeline=r.scene_pipelines.scale.output(wgpu::TextureFormat::Rgba16Float).reduce_phased.clone();
    let paused=r.hold_compiles();
    assert!(!r.compilation.require([&pipeline],crate::startup::DOCUMENT));
    scene.pending_pipelines.compute.push(pipeline.clone());
    let wait=waiting_on(&scene,&r,0,&GpuRasterError::NotReady).unwrap();
    scene.pending_pipelines=Default::default();
    assert_eq!(wait.observe(&r),Turn::Sleep(Input::Compile));
    drop(paused);
    pollster::block_on(r.compilation.prepare_all([&pipeline])).unwrap();
    assert_eq!(wait.observe(&r),Turn::Enter(Allowance::Fresh));
}

#[test]
fn a_zoomed_view_asks_for_no_frames_while_its_photo_waits_for_a_shader() {
    use crate::frame_demand::{Input,Outstanding};
    let photographed=|extent| {
        let mut doc=document_at(extent);let ink=doc.scene().order()[0];
        let photo=ImageObject::new(layer_core::authored::Image::new(rgba8_source(extent,|x,y|[(y%251) as u8,90,(x%239) as u8,160])));
        let object=doc.artwork.objects.insert(PortableId::random(),photo).unwrap();
        let above=doc.artwork.occurrences.insert(PortableId::random(),Occurrence::new(OccurrenceContent::Objects(object),"Photo")).unwrap();
        set_root_entries(&mut doc,vec![ink,above]);
        (doc,ink)
    };
    let view=layer_render::ViewState {width_px:512,height_px:384,document_to_surface:[1.,0.,0.,1.,-256.,-128.]};
    let ((warm,warm_ink),(doc,ink))=(photographed([1281,1281]),photographed([1537,1025]));
    let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let (signal,woken)=std::sync::mpsc::channel();
    r.set_preparation_wake(Arc::new(move||{let _=signal.send(());}));
    let submit=|r:&mut WgpuRasterizer,doc:&Document,first:bool| {
        crate::test_support::submit_ready(r,FramePacket {view,composite_all:first,reset_layers:first,..packet(doc.scene(),doc.composition().size)}).unwrap();
        crate::test_support::complete(r);
    };
    let settle=|r:&mut WgpuRasterizer,doc:&Document| {
        let deadline=std::time::Instant::now()+READBACK_TIMEOUT;
        while frame_demanded(r,view,&woken,deadline,"a zoomed view of a photo") {submit(r,doc,false);}
    };
    layer_render::CanvasRenderer::set_working_layer(&mut r,Some(warm_ink));
    submit(&mut r,&warm,true);settle(&mut r,&warm);
    let paused=r.hold_compiles();
    r.scene_pipelines.objects.preview=crate::object_sampling::ObjectSampler::new(&r.device).preview;
    layer_render::CanvasRenderer::set_working_layer(&mut r,Some(ink));
    submit(&mut r,&doc,true);
    let mut frames=1;
    loop {
        r.poll_startup().unwrap();r.poll_pending(view).unwrap();
        if r.next_frame()==layer_render::FrameDemand::Work {
            submit(&mut r,&doc,false);frames+=1;
            assert!(frames<=32,"the view asks for frames that wait for a shader: {:?}",r.outstanding_terms());
        } else if r.outstanding_terms().iter().all(|(_,state)|*state==Outstanding::Blocked(Input::Compile)) {break;}
        else {woken.recv_timeout(READBACK_TIMEOUT).expect("the photo's decodes wake the view");}
    }
    assert!(!r.settled(),"the photo is still waiting for its shader");
    drop(paused);settle(&mut r,&doc);
    assert!(r.display_published(),"the photo appears once its shader is compiled");
}

#[test]
fn a_pasted_photo_is_drawn_whole_while_it_waits_to_be_moved() {
    let (extent,size)=([2560,1440],[2400,1400]);
    for (zoom,window) in [(0.75,[1920,1080]),(1.,[1280,720])] {
        let mut doc=document_at(extent);let ink=doc.scene().order()[0];
        let [x,y]=std::array::from_fn(|axis|(window[axis] as f32-extent[axis] as f32*zoom)/2.);
        let view=layer_render::ViewState {width_px:window[0],height_px:window[1],document_to_surface:[zoom,0.,0.,zoom,x,y]};
        let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let (signal,woken)=std::sync::mpsc::channel();
        r.set_preparation_wake(Arc::new(move||{let _=signal.send(());}));
        let settle=|r:&mut WgpuRasterizer,doc:&Document,first:bool| {
            let deadline=std::time::Instant::now()+READBACK_TIMEOUT;
            let mut frame=FramePacket {view,composite_all:first,reset_layers:first,..packet(doc.scene(),extent)};
            loop {
                crate::test_support::submit_ready(r,frame).unwrap();crate::test_support::complete(r);
                (frame.composite_all,frame.reset_layers)=(false,false);
                if !frame_demanded(r,view,&woken,deadline,"a pasted photo") {break;}
            }
        };
        settle(&mut r,&doc,true);
        let photo=ImageObject::new(layer_core::authored::Image::new(rgba8_source(size,|x,y|[(y%251) as u8,90,(x%239) as u8,160])));
        let object=doc.artwork.objects.insert(PortableId::random(),photo).unwrap();
        let placed=Occurrence {offset:[80,20],..Occurrence::new(OccurrenceContent::Objects(object),"Photo")};
        let above=doc.artwork.occurrences.insert(PortableId::random(),placed).unwrap();
        set_root_entries(&mut doc,vec![ink,above]);
        layer_render::CanvasRenderer::prepare_moving_layer(&mut r,Some(above));
        settle(&mut r,&doc,false);
        assert!(r.display_published(),"zoom {zoom}: the view shows the whole photo");
        let overview=r.scale_display.as_ref().unwrap().overview.as_deref();
        assert_eq!(overview.map(|overview|overview.current_picture().is_some()),(zoom==1.).then_some(true),
            "zoom {zoom}: the picture that fills in while the view scrolls shows the photo too");
    }
}

#[test]
fn the_overview_is_as_fine_as_the_widest_view_while_it_stays_small() {
    let level_in=|extent:[u32;2],view:i32,limit:u64|overview_plan(display_mips::Plan::at(extent,view),limit).level;
    let level=|extent,view|level_in(extent,view,u64::MAX);
    for (extent,expected) in [([1,1],0),([2048,1536],2),([4248,2832],4),([8192,8192],4),([16384,16384],4),([35690,28030],4),([65536,65536],5),([65536,16384],4),([layer_core::MAX_EXTENT,16],5),([layer_core::MAX_EXTENT;2],6)] {
        assert_eq!(level(extent,0),expected.max(1),"{extent:?}");
        assert_eq!(level(extent,expected),expected+1,"{extent:?}: the overview is coarser than its view");
    }
    for (limit,expected) in [(256<<20,4),(200<<20,5),(16<<20,6),(8<<20,7)] {assert_eq!(level_in([35690,28030],0,limit),expected,"{limit} bytes for the display");}
}

#[test]
fn zooming_out_fills_in_with_pixels_no_smaller_than_the_screens() {
    let extent=[65536,1024];
    let doc=Document::new(PortableId::random(),extent[0],extent[1],layer_core::DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
    let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;
    for (step,expected) in [(8,4),(16,5),(32,5),(64,6)] {
        let zoom=1./step as f32;
        frame.view=layer_render::ViewState {width_px:512,height_px:16,document_to_surface:[zoom,0.,0.,zoom,256.-32768.*zoom,8.-512.*zoom]};
        crate::test_support::submit_settled(&mut r,frame);
        let filled_in=r.scale_display.as_ref().unwrap().stand_in(PixelRect::full(extent)).unwrap().image().plan.level;
        assert_eq!(filled_in,expected,"at 1/{step}");
    }
}

#[test]
fn zooming_from_the_whole_picture_to_full_size_fills_in_with_the_widest_views_pixels() {
    let extent=[16384,1024];
    let mut doc=document_at(extent);let paint=primary_paint(&doc);
    doc.artwork.paint.get_mut(paint).unwrap().base=Some(layer_core::authored::PaintBase::new(rgba8_source(extent,|x,y|[(x%251) as u8,(y%239) as u8,((x/64+y/64)%2*200) as u8,255]).into()));
    let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;
    for level in (0..=4).rev() {
        let zoom=1./(1u32<<level) as f32;
        frame.view=layer_render::ViewState {width_px:1024,height_px:64,document_to_surface:[zoom,0.,0.,zoom,512.-8192.*zoom,32.-512.*zoom]};
        if level==4 {crate::test_support::submit_settled(&mut r,frame);continue;}
        crate::test_support::submit_ready(&mut r,frame).unwrap();
        let cache=r.scale_display.as_ref().unwrap();
        assert_eq!(cache.plan.level,level);
        let filled_in=cache.stand_in(display_mips::view_bounds(frame.view,extent,0).unwrap()).expect("a zoomed view has a picture behind it").image().plan.level;
        assert!(filled_in<=4,"at level {level} the gaps show level {filled_in}");
    }
}

#[test]
fn a_selected_layer_leaves_no_display_demand_that_its_frames_never_attempt() {
    for objects in [false,true] {
        let mut doc=document_at([1537,1025]);let extent=doc.composition().size;
        let ink=doc.scene().order()[0];
        let pixels=|x:u32,y:u32|[(y%251) as u8,90,(x%239) as u8,160];
        let above=if objects {
            let object=doc.artwork.objects.insert(PortableId::random(),ImageObject::new(layer_core::authored::Image::new(rgba8_source(extent,pixels)))).unwrap();
            doc.artwork.occurrences.insert(PortableId::random(),Occurrence::new(OccurrenceContent::Objects(object),"Photo")).unwrap()
        } else {paint_occurrence(&mut doc,"Above",Some(rgba8_source(extent,pixels)))};
        set_root_entries(&mut doc,vec![ink,above]);
        let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        layer_render::CanvasRenderer::set_working_layer(&mut r,Some(ink));
        let mut frame=packet(doc.scene(),extent);frame.composite_all=false;
        frame.view=layer_render::ViewState {width_px:512,height_px:384,document_to_surface:[1.,0.,0.,1.,-256.,-128.]};
        let (signal,woken)=std::sync::mpsc::channel();
        r.set_preparation_wake(Arc::new(move||{let _=signal.send(());}));
        let mut audit=crate::frame_demand::DemandAudit::default();
        for evicted in [false,true] {
            if evicted {let cache=r.scale_display.as_ref().unwrap();evict_composite_pages(cache,&[cache.plan.bounds]);}
            let deadline=std::time::Instant::now()+READBACK_TIMEOUT;
            let settled=(0..256).any(|step| {
                let context=format!("objects={objects}, evicted={evicted}, step={step}");
                audit.begin(&r);
                crate::test_support::submit_ready(&mut r,FramePacket {composite_all:step==0,..frame}).unwrap();
                crate::test_support::complete(&r);
                audit.end(&r,format_args!("{context}"));
                !frame_demanded(&mut r,frame.view,&woken,deadline,context)
            });
            assert!(r.scale_display.as_ref().is_some_and(|cache|cache.overview.is_some()),"the zoomed view keeps an overview");
            assert!(settled,"objects={objects}, evicted={evicted}: the display settles with a selected layer between other layers: {:?}",r.outstanding_terms());
        }
    }
}

#[cfg(not(target_arch="wasm32"))]
#[test]
fn exact_refinement_keeps_its_source_until_the_consuming_submission() {
    let extent=[PAGE_SIZE;2];
    let mut document=crate::layer_tests::placement::paint_document(extent,"Refinement source lifetime");
    let source=rgba8_source(extent,|_,_|[31,71,113,255]);
    crate::layer_tests::placement::set_source(&mut document,source.clone());
    let mut r=WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
    let view=layer_render::ViewState {width_px:PAGE_SIZE,height_px:PAGE_SIZE,document_to_surface:[1.,0.,0.,1.,0.,0.]};
    let frame=FramePacket {view,..packet(document.scene(),extent)};
    r.background_ready=Arc::new(std::sync::atomic::AtomicBool::new(false));
    r.background_refinement=true;
    submit_published(&mut r,frame);
    r.background_ready.store(true,std::sync::atomic::Ordering::Release);
    r.background_refinement=false;
    crate::test_support::complete(&r);
    let cache=r.scale_display.as_ref().unwrap();
    assert_eq!(cache.plan.level,0);
    assert!(cache.shows_reduced(PixelRect::full(extent)) && !cache.awaits_compose(PixelRect::full(extent)));
    let key=cache.refinement_interest(cache.plan.level,PixelRect::full(extent)).key;
    let color=[31.,71.,113.].map(|channel|layer_core::color::srgb_decode(channel/255.));
    let expected=vec![[color[0],color[1],color[2],1.];key.plan().size.into_iter().product::<u32>() as usize];
    assert!(r.source_tiles.borrow().prepared_view(&source,[0;2]).is_some());
    evict_composite_pages(cache,&[PixelRect::full(extent)]);
    let validation=r.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut encoder=submission::CommandEncoder::new(&r.device,&Default::default());
    let mut scene=r.scene.take().unwrap();
    scene.begin_frame();r.metrics.frame_composited_pages.clear();
    {let mut work=crate::test_support::work(false);scene.refine_display(&mut r,FramePacket {composite_all:false,..frame},&mut encoder,&mut work).unwrap();}
    r.scene=Some(scene);
    assert!(r.metrics.frame_composited_pages.contains(&(0,[0;2])),"the real refinement path must encode a new native page");
    assert!(encoder.has_work());
    r.uploads.finish(&encoder);
    let image=r.scale_display.as_ref().unwrap().pages.lock().unwrap().get(&key,key.plan().bounds,pages::Accuracy::Exact,0,crate::residency::Class::Visible)
        .expect("refinement must commit the replacement page before source pressure");
    crate::test_support::evict_sources(&mut r);
    encoder.submit(&r.queue);crate::test_support::complete(&r);
    let error=pollster::block_on(validation.pop());
    assert!(error.is_none(),"source pressure invalidated an encoded refinement before submission: {error:?}");
    assert!(crate::test_support::max_error(&pixels(&r,&image.texture),&expected)<2e-5);
}

fn settle_refinement(r:&mut WgpuRasterizer,doc:&Document,extent:[u32;2],context:&str) {
    let frame=FramePacket {composite_all:false,..packet(doc.scene(),extent)};
    let mut idle=0;
    for step in 0..256 {
        let before=crate::test_support::PassCounts::snapshot();
        crate::test_support::submit_ready(r,FramePacket {composite_all:step==0,..frame}).unwrap();crate::test_support::complete(r);
        if r.next_frame()!=layer_render::FrameDemand::Work {return;}
        let committed=crate::test_support::PassCounts::snapshot().delta(before).composite_commits!=0;
        if !committed && r.image_decode_waiting() {crate::test_support::settle_decodes(r);continue;}
        idle=if committed {0}else {idle+1};
        assert!(idle<16,"{context}: {idle} Work frames in a row committed nothing: {:?}",r.outstanding_terms());
    }
    panic!("{context}: the display never settled: {:?}",r.outstanding_terms());
}

fn refine_frame(r:&mut WgpuRasterizer,frame:FramePacket<'_>,spent:bool) {
    let mut cache=r.scale_display.take().unwrap();let mut scene=r.scene.take().unwrap();
    let mut commands=scene.scale_commands.take().unwrap_or_else(||RegionRecords::new(r));
    scene.begin_frame();commands.begin();
    let mut encoder=submission::CommandEncoder::new(&r.device,&Default::default());
    let write=scene.begin_write(r,&mut encoder).unwrap();cache.submission_valid=Some(scene.valid.clone());
    let mut budget=crate::test_support::work(false);if spent {budget.spend(budget.remaining());}
    cache.refine(&mut scene,r,frame,&mut encoder,&mut commands,&mut budget).unwrap();
    write.track(&encoder);
    scene.scale_commands=Some(commands);r.scale_display=Some(cache);r.scene=Some(scene);
    r.uploads.finish(&encoder);encoder.submit(&r.queue);crate::test_support::complete(r);
}

fn fold_in_flight(r:&mut WgpuRasterizer,frame:FramePacket<'_>)->Vec<pages::Key> {
    (0..8).find_map(|_| {
        refine_frame(r,frame,true);
        let cache=r.scale_display.as_ref().unwrap();
        let folds:Vec<_>=cache.streamed_interests(frame.view).map(|interest|interest.key).filter(|key|cache.graph.content.as_ref()==Some(&key.expression)).collect();
        if folds.is_empty() {crate::test_support::settle_decodes(r);r.wait_idle().unwrap();None}else {Some(folds)}
    }).expect("a spent frame leaves a fold unit in flight once its inputs are decoded")
}

fn translucent_layers(doc:&mut Document,extent:[u32;2],count:u32)->Vec<OccurrenceHandle> {
    (0..count).map(|index| {
        let handle=paint_occurrence(doc,"Layer",Some(rgba8_source(extent,move|x,y|[((x+index*7)%251) as u8,((y+index*13)%241) as u8,(index*11) as u8,255])));
        doc.artwork.occurrences.get_mut(handle).unwrap().opacity=0.2+index as f32*0.03;handle
    }).collect()
}

fn edited_pivot_with_evicted_cells(doc:&mut Document,extent:[u32;2],pivot:OccurrenceHandle)->(WgpuRasterizer,Vec<PixelRect>) {
    let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    layer_render::CanvasRenderer::set_working_layer(&mut r,Some(pivot));
    settle_refinement(&mut r,doc,extent,"open");
    let index=doc.scene().order().iter().position(|&handle|handle==pivot).unwrap();
    paint_mut(doc,index).base=Some(layer_core::authored::PaintBase::new(rgba8_source(extent,|x,y|[(x%233) as u8,(y%229) as u8,40,200]).into()));
    r.background_ready=Arc::new(std::sync::atomic::AtomicBool::new(false));
    r.background_refinement=true;
    submit_published(&mut r,FramePacket {composite_all:false,..packet(doc.scene(),extent)});
    r.background_ready.store(true,std::sync::atomic::Ordering::Release);
    r.background_refinement=false;
    let cells:Vec<_>={let cache=r.scale_display.as_ref().unwrap();pages::coordinates(cache.plan.bounds,cache.plan.level).map(|coordinate|pages::bounds(coordinate,cache.plan.level,cache.plan.extent)).collect()};
    let cache=r.scale_display.as_ref().unwrap();
    assert!(cells.len()>=2 && cache.plan.level==0,"the fixture refines two cells at level 0");
    assert!(cache.pivot_edited() && cells.iter().all(|cell|cache.shows_reduced(*cell) && !cache.awaits_compose(*cell)),"edited cells are Display-shown and owe Exact refinement");
    evict_composite_pages(cache,&cells);
    (r,cells)
}

#[test]
fn a_fold_unit_in_flight_whose_half_is_gone_admits_the_half_and_settles() {
    let extent=[512,256];let mut doc=document_at(extent);
    let below=translucent_layers(&mut doc,extent,18);
    let top=paint_occurrence(&mut doc,"Top",Some(rgba8_source(extent,|x,y|[(y%251) as u8,90,(x%239) as u8,160])));
    set_root_entries(&mut doc,std::iter::once(top).chain(below).collect());
    let (mut r,cells)=edited_pivot_with_evicted_cells(&mut doc,extent,top);
    let frame=FramePacket {composite_all:false,..packet(doc.scene(),extent)};
    let folds=fold_in_flight(&mut r,frame);
    let cache=r.scale_display.as_ref().unwrap();let halves=cache.pivot_halves();
    cache.pages.lock().unwrap().trim(0,crate::residency::Class::Fallback);
    for half in folds.iter().flat_map(|key|halves.iter().map(move|half|pages::Key {expression:half.clone(),..key.clone()})) {
        assert!(cache.pages.lock().unwrap().get(&half,half.plan().bounds,pages::Accuracy::Exact,0,crate::residency::Class::Refinement).is_some(),"a trim keeps the halves of a fold in flight");
    }
    pages::evict_composite_pages_where(cache,&cells,|key|halves.contains(&key.expression));
    settle_refinement(&mut r,&doc,extent,"half evicted under a unit in flight");
}

#[test]
fn selecting_another_layer_releases_the_units_admitted_for_the_previous_pivot() {
    let extent=[512,256];let mut doc=document_at(extent);
    let mut entries=translucent_layers(&mut doc,extent,18);
    let pivot=paint_occurrence(&mut doc,"Pivot",Some(rgba8_source(extent,|x,y|[(y%251) as u8,90,(x%239) as u8,160])));
    entries.insert(entries.len()/2,pivot);
    set_root_entries(&mut doc,entries.clone());
    let (mut r,_)=edited_pivot_with_evicted_cells(&mut doc,extent,pivot);
    let frame=FramePacket {composite_all:false,..packet(doc.scene(),extent)};
    refine_frame(&mut r,frame,true);
    let (halves,admitted)={
        let cache=r.scale_display.as_ref().unwrap();let halves=cache.pivot_halves();
        let admitted:Vec<_>=cache.streamed_interests(frame.view).map(|interest|interest.key).filter(|key|halves.contains(&key.expression)).collect();
        (halves,admitted)
    };
    assert!(halves.len()==2 && !admitted.is_empty(),"the spent frame leaves a half of the edited pivot admitted");
    layer_render::CanvasRenderer::set_working_layer(&mut r,Some(entries[0]));
    settle_refinement(&mut r,&doc,extent,"another layer selected");
    {
        let cache=r.scale_display.as_ref().unwrap();
        assert!(cache.pivot_halves().iter().all(|half|!halves.contains(half)),"the selection moves the pivot");
        let flying:Vec<_>=cache.streamed_interests(frame.view).map(|interest|interest.key).collect();
        assert!(admitted.iter().all(|key|!flying.contains(key)),"a unit admitted for the previous pivot is still in flight: {:?}",flying.iter().map(|key|key.coordinate).collect::<Vec<_>>());
    }
    crate::test_support::submit_ready(&mut r,FramePacket {composite_all:false,..packet(doc.scene(),extent)}).unwrap();crate::test_support::complete(&r);
    let pages=r.scale_display.as_ref().unwrap().pages.lock().unwrap();
    assert!(admitted.iter().all(|key|!pages.accepted(key,key.plan().bounds,0)),"the next frame releases the inputs of the dropped unit");
}

#[test]
fn a_unit_in_flight_reserves_no_ancestor_above_the_level_it_reduces_into() {
    let extent=[2048,1024];let mut doc=document_at(extent);
    let below=translucent_layers(&mut doc,extent,18);
    let top=paint_occurrence(&mut doc,"Top",Some(rgba8_source(extent,|x,y|[(y%251) as u8,90,(x%239) as u8,160])));
    set_root_entries(&mut doc,std::iter::once(top).chain(below).collect());
    let (mut r,_)=edited_pivot_with_evicted_cells(&mut doc,extent,top);
    let frame=FramePacket {composite_all:false,..packet(doc.scene(),extent)};
    refine_frame(&mut r,frame,true);
    let reduced=|cache:&Cache|cache.plan.level.max(cache.overview.as_ref().map_or(0,|overview|overview.plan.level));
    let navigator=r.navigator.cache().map_or(0,reduced);
    let cache=r.scale_display.as_ref().unwrap();let level=reduced(cache);
    assert!(navigator>level,"the Navigator reduces to level {navigator}, deeper than the view's {level}");
    assert!(cache.streamed_interests(frame.view).next().is_some(),"the spent frame leaves a unit in flight");
    let reserved:Vec<_>={let store=cache.pages.lock().unwrap();store.retained_pages().into_iter().filter(|page|page.key.source.is_none() && page.key.level>level && page.written.is_empty() && store.pinned(&page.key))
        .map(|page|(page.key.level,page.key.coordinate)).collect()};
    assert!(reserved.is_empty(),"a view unit in flight holds unwritten ancestor pages above the level {level} it reduces into: {reserved:?}");
}

#[test]
fn selecting_another_layer_lets_the_previous_pivots_halves_yield() {
    let extent=[512,256];let mut doc=document_at(extent);
    let mut entries=translucent_layers(&mut doc,extent,18);
    let pivot=paint_occurrence(&mut doc,"Pivot",Some(rgba8_source(extent,|x,y|[(y%251) as u8,90,(x%239) as u8,160])));
    entries.insert(entries.len()/2,pivot);
    set_root_entries(&mut doc,entries.clone());
    let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    layer_render::CanvasRenderer::set_working_layer(&mut r,Some(pivot));
    settle_refinement(&mut r,&doc,extent,"open");
    let index=doc.scene().order().iter().position(|&handle|handle==pivot).unwrap();
    paint_mut(&mut doc,index).base=Some(layer_core::authored::PaintBase::new(rgba8_source(extent,|x,y|[(x%233) as u8,(y%229) as u8,40,200]).into()));
    settle_refinement(&mut r,&doc,extent,"edit");
    let halves=r.scale_display.as_ref().unwrap().pivot_halves();
    let built:Vec<_>={let store=r.scale_display.as_ref().unwrap().pages.lock().unwrap();
        store.retained_pages().into_iter().filter(|page|page.key.source.is_none() && halves.contains(&page.key.expression) && !page.written.is_empty()).map(|page|page.key).collect()};
    assert!(halves.len()==2 && !built.is_empty(),"the edited pivot's halves are built");
    layer_render::CanvasRenderer::set_working_layer(&mut r,Some(entries[0]));
    settle_refinement(&mut r,&doc,extent,"another layer selected");
    let cache=r.scale_display.as_ref().unwrap();
    assert!(cache.pivot_halves().iter().all(|half|!halves.contains(half)),"the selection moves the pivot");
    let (stale,yielding)={let store=cache.pages.lock().unwrap();
        (store.retained_pages().into_iter().filter(|page|built.contains(&page.key) && !store.pinned(&page.key)).map(|page|page.key.bytes()).sum::<u64>(),store.tier().yielding())};
    assert!(stale>0,"the previous pivot's halves are still retained");
    pages::evict_composite_pages_where(cache,&[cache.plan.bounds],|key|built.contains(key));
    let released=yielding-cache.pages.lock().unwrap().tier().yielding();
    assert_eq!(released,stale,"the previous pivot's halves yield their {stale} bytes to a refusal once the selection moves");
}

#[test]
fn a_fold_unit_whose_half_is_refused_holds_only_its_committed_halves() {
    let extent=[512,256];let mut doc=document_at(extent);
    let below=translucent_layers(&mut doc,extent,18);
    let top=paint_occurrence(&mut doc,"Top",Some(rgba8_source(extent,|x,y|[(y%251) as u8,90,(x%239) as u8,160])));
    set_root_entries(&mut doc,std::iter::once(top).chain(below).collect());
    let (mut r,cells)=edited_pivot_with_evicted_cells(&mut doc,extent,top);
    let frame=FramePacket {composite_all:false,..packet(doc.scene(),extent)};
    let folds=fold_in_flight(&mut r,frame);
    let cache=r.scale_display.as_ref().unwrap();let halves=cache.pivot_halves();
    let lost:Vec<_>=folds.iter().flat_map(|key|halves.iter().map(move|half|pages::Key {expression:half.clone(),..key.clone()})).collect();
    pages::evict_composite_pages_where(cache,&cells,|key|lost.contains(key));
    let display=r.scene_tiers.display.clone();
    let pages={let mut store=cache.pages.lock().unwrap();
        store.retained_pages().into_iter().filter(|page|!folds.contains(&page.key)).map(|page|store.allocated(&page.key,crate::residency::Class::Visible).unwrap()).collect::<Vec<_>>()};
    let pivot=doc.scene().order().iter().position(|&handle|handle==top).unwrap();
    let sources={let tiles=r.source_tiles.borrow();(0..doc.scene().order().len()).filter(|index|*index!=pivot).flat_map(|index|{let source=paint_at(&doc,index).base.as_ref().unwrap().image.storage();
        page_coordinates(PixelRect::full(extent)).filter_map(|coordinate|tiles.prepared_view(source,coordinate).and_then(|view|tiles.lease(view))).collect::<Vec<_>>()}).collect::<Vec<_>>()};
    let held=(display.charge(display.headroom(crate::residency::Class::Refinement)),pages,sources);
    assert_eq!(display.headroom(crate::residency::Class::Refinement),0,"only the fold's own closure leaves room for its lost half");
    for step in 0..64 {
        refine_frame(&mut r,frame,false);
        let cache=r.scale_display.as_ref().unwrap();
        let committed=lost.iter().all(|half|cache.pages.lock().unwrap().get(half,half.plan().bounds,pages::Accuracy::Exact,0,crate::residency::Class::Refinement).is_some());
        let flying=cache.streamed_interests(frame.view).any(|interest|folds.contains(&interest.key));
        if committed || !flying {drop(held);return;}
        assert!(step<63,"a fold in flight holds its closure while its lost half is refused for memory");
        crate::test_support::settle_decodes(&mut r);r.wait_idle().unwrap();
    }
}

#[cfg(not(target_arch="wasm32"))]
fn moved_selection_builds_the_new_halves_after_the_previous_release(extent:[u32;2],zoom:f32,level:u32,room:u64) {
    let mut doc=document_at(extent);
    let mut entries=translucent_layers(&mut doc,extent,18);
    let pivot=paint_occurrence(&mut doc,"Pivot",Some(rgba8_source(extent,|x,y|[(y%251) as u8,90,(x%239) as u8,160])));
    entries.insert(entries.len()/2,pivot);
    set_root_entries(&mut doc,entries.clone());
    let mut r=crate::memory::memory_tests::legacy_scene_renderer(doc.composition().color);
    fn zoomed(doc:&Document,extent:[u32;2],zoom:f32)->FramePacket<'_> {let mut frame=packet(doc.scene(),extent);frame.view.document_to_surface=[zoom,0.,0.,zoom,0.,0.];frame}
    layer_render::CanvasRenderer::set_working_layer(&mut r,Some(pivot));
    crate::test_support::submit_settled(&mut r,zoomed(&doc,extent,zoom));
    let index=doc.scene().order().iter().position(|&handle|handle==pivot).unwrap();
    paint_mut(&mut doc,index).base=Some(layer_core::authored::PaintBase::new(rgba8_source(extent,|x,y|[(x%233) as u8,(y%229) as u8,40,200]).into()));
    crate::test_support::submit_settled(&mut r,zoomed(&doc,extent,zoom));
    let frame=FramePacket {composite_all:false,..zoomed(&doc,extent,zoom)};
    let previous=r.scale_display.as_ref().unwrap().pivot_halves();
    assert_eq!(r.scale_display.as_ref().unwrap().plan.level,level as i32);
    pages::evict_composite_pages_where(r.scale_display.as_ref().unwrap(),&[PixelRect::full(extent)],|key|key.level>=level as i32 || key.coordinate==[0,0]);
    refine_frame(&mut r,frame,true);
    let (in_flight,pinned_below,unpinned)={
        let cache=r.scale_display.as_ref().unwrap();let store=cache.pages.lock().unwrap();
        let halves:Vec<_>=store.retained_pages().into_iter().filter(|page|page.key.source.is_none() && previous.contains(&page.key.expression)).collect();
        (cache.streamed_interests(frame.view).any(|interest|previous.contains(&interest.key.expression)),
            halves.iter().any(|page|page.key.level<level as i32 && !page.written.is_empty() && store.pinned(&page.key)),
            halves.iter().filter(|page|!store.pinned(&page.key)).map(|page|page.key.bytes()).sum::<u64>())
    };
    assert!(in_flight,"the spent frame leaves a half of the edited pivot in flight");
    assert!(level==0 || pinned_below,"the cells in flight pin the previous pivot's lower-level halves");
    let display=r.scene_tiers.display.clone();
    let held=display.charge((display.headroom(crate::residency::Class::Refinement)+display.yielding()+unpinned).saturating_sub(room));
    let (send,woken)=std::sync::mpsc::channel();
    r.set_preparation_wake(Arc::new(move||{let _=send.send(());}));
    layer_render::CanvasRenderer::set_working_layer(&mut r,Some(entries[0]));
    crate::test_support::submit_ready(&mut r,frame).unwrap();crate::test_support::complete(&r);
    assert!(r.scale_display.as_ref().unwrap().pivot_refusal.is_some(),"the new pivot's halves are refused while the previous halves are in flight");
    let built=|r:&WgpuRasterizer|{let cache=r.scale_display.as_ref().unwrap();!cache.pivot_halves().is_empty() && !cache.pivot_missing(cache.plan.bounds)};
    for _ in 0..16 {
        if built(&r) {break;}
        if r.next_frame()!=layer_render::FrameDemand::Work {
            assert!(woken.recv_timeout(std::time::Duration::from_secs(1)).is_ok(),"the new pivot's refused halves are never woken: {:?}",r.outstanding_terms());
        }
        crate::test_support::submit_ready(&mut r,frame).unwrap();crate::test_support::complete(&r);
    }
    let cache=r.scale_display.as_ref().unwrap();
    assert!(cache.pivot_halves().iter().all(|half|!previous.contains(half)),"the selection moves the pivot");
    assert!(built(&r),"with {room} more bytes of room the new pivot's halves are built without a pen-down: {:?}",r.outstanding_terms());
    drop(held);
}

#[cfg(not(target_arch="wasm32"))]
#[test]
fn a_selection_that_moves_while_the_previous_halves_are_in_flight_builds_the_new_halves_once_they_release() {
    moved_selection_builds_the_new_halves_after_the_previous_release([512,256],1.,0,0);
}

#[cfg(not(target_arch="wasm32"))]
#[test]
fn a_half_unit_in_flight_is_driven_to_its_commit_while_a_sibling_refusal_is_parked() {
    let extent=[512,256];let mut doc=document_at(extent);
    let mut entries=translucent_layers(&mut doc,extent,18);
    let pivot=paint_occurrence(&mut doc,"Pivot",Some(rgba8_source(extent,|x,y|[(y%251) as u8,90,(x%239) as u8,160])));
    entries.insert(entries.len()/2,pivot);
    set_root_entries(&mut doc,entries);
    let mut r=crate::memory::memory_tests::legacy_scene_renderer(doc.composition().color);
    layer_render::CanvasRenderer::set_working_layer(&mut r,Some(pivot));
    settle_refinement(&mut r,&doc,extent,"open");
    let index=doc.scene().order().iter().position(|&handle|handle==pivot).unwrap();
    paint_mut(&mut doc,index).base=Some(layer_core::authored::PaintBase::new(rgba8_source(extent,|x,y|[(x%233) as u8,(y%229) as u8,40,200]).into()));
    settle_refinement(&mut r,&doc,extent,"edit");
    let frame=FramePacket {composite_all:false,..packet(doc.scene(),extent)};
    let halves=r.scale_display.as_ref().unwrap().pivot_halves();
    pages::evict_composite_pages_where(r.scale_display.as_ref().unwrap(),&[PixelRect::full(extent)],|key|halves.contains(&key.expression));
    refine_frame(&mut r,frame,true);
    let flying=|r:&WgpuRasterizer|r.scale_display.as_ref().unwrap().streamed_interests(frame.view).map(|interest|interest.key).filter(|key|halves.contains(&key.expression)).collect::<Vec<_>>();
    let admitted=flying(&r);
    assert!(!admitted.is_empty(),"the spent frame leaves a half unit in flight");
    let display=r.scene_tiers.display.clone();
    let refusal=display.blocked(crate::residency::Class::Refinement,u64::MAX/2).expect("a sibling's refusal that cannot fit");
    r.scale_display.as_mut().unwrap().pivot_refusal=Some(crate::frame_demand::UnitWait::parked(refusal,crate::frame_demand::Allowance::Fresh));
    assert!(r.scale_display.as_ref().unwrap().outstanding(&r).is_some(),"a parked refusal hides the half unit in flight: {:?}",r.outstanding_terms());
    let (send,woken)=std::sync::mpsc::channel();
    r.set_preparation_wake(Arc::new(move||{let _=send.send(());}));
    for _ in 0..16 {
        if flying(&r).is_empty() {break;}
        if r.next_frame()!=layer_render::FrameDemand::Work {
            assert!(woken.recv_timeout(std::time::Duration::from_secs(5)).is_ok(),"the half unit in flight is never driven: {:?}",r.outstanding_terms());
        }
        crate::test_support::submit_ready(&mut r,frame).unwrap();crate::test_support::complete(&r);
    }
    let store=r.scale_display.as_ref().unwrap().pages.lock().unwrap();
    assert!(admitted.iter().all(|key|store.retained_pages().into_iter().any(|page|page.key==*key && !page.written.is_empty())),"the admitted half units commit");
}

#[cfg(not(target_arch="wasm32"))]
#[test]
fn a_stroked_fit_photo_whose_pivot_was_refused_after_its_reclaim_parks_and_an_unrelated_decode_wakes_it_once() {
    use crate::frame_demand::{Allowance,UnitWait};
    let extent=[4096,2732];let doc=document_at(extent);
    let ram=1<<30;
    let budget=layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts {host_default_bytes:Some(ram),override_bytes:Some(ram),..Default::default()});
    let mut r=crate::memory::memory_tests::renderer_in_budget(doc.composition().color,layer_core::DeviceMemoryFacts {budget_bytes:Some(1<<30),unified:true,..Default::default()},budget).unwrap();
    layer_render::CanvasRenderer::set_working_layer(&mut r,Some(doc.scene().order()[0]));
    let zoom=0.2f32;
    let view=layer_render::ViewState {width_px:(extent[0] as f32*zoom).ceil() as u32,height_px:(extent[1] as f32*zoom).ceil() as u32,document_to_surface:[zoom,0.,0.,zoom,0.,0.]};
    let frame=FramePacket {view,..packet(doc.scene(),extent)};
    let _pressure=crate::memory::memory_tests::display_frame_with_budget(&mut r,frame,40<<20);
    crate::test_support::submit_settled(&mut r,frame);
    assert_eq!(r.scale_display.as_ref().unwrap().plan.level,2,"the photo settles at Fit on level 2");
    let (send,woken)=std::sync::mpsc::channel();
    r.set_preparation_wake(Arc::new(move||{let _=send.send(());}));
    let idle=FramePacket {composite_all:false,..frame};
    let drive=|r:&mut WgpuRasterizer|{
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(3);
        let mut frames=0;
        while std::time::Instant::now()<deadline {
            r.poll_pending(view).unwrap();
            if r.next_frame()==layer_render::FrameDemand::Work {
                crate::test_support::submit_ready(r,idle).unwrap();crate::test_support::complete(r);frames+=1;continue;
            }
            if woken.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())).is_err() {break;}
        }
        frames
    };
    stroke_once(&mut r,frame,source_at(&doc,0),[2048.,1366.]);
    crate::test_support::complete(&r);
    drive(&mut r);
    {
        let cache=r.scale_display.as_ref().unwrap();let mut store=cache.pages.lock().unwrap();
        for level in 0..=cache.plan.level as u32 {store.remove_source_level(source_at(&doc,0),level);}
    }
    crate::test_support::complete(&r);r.device.retirement_handle().flush().unwrap();
    let display=r.scene_tiers.display.clone();
    let pages={
        let mut store=r.scale_display.as_ref().unwrap().pages.lock().unwrap();
        store.retained_pages().into_iter().map(|page|store.allocated(&page.key,crate::residency::Class::Visible).unwrap()).collect::<Vec<_>>()
    };
    let _held=(display.charge(display.headroom(crate::residency::Class::Refinement)),pages);
    let reclaimed=display.wanting(crate::residency::Class::Refinement,1<<20).reclaiming(Some(crate::residency::Search::open([]).seal()));
    let cache=r.scale_display.as_mut().unwrap();
    cache.pivot_pending=true;cache.pivot_refusal=Some(UnitWait::Reclaim(reclaimed,Allowance::Spent));
    let target=Arc::new(std::sync::Mutex::new(crate::object_image_mips::CoordinateSlot::new(&Default::default())));
    assert!(r.request_nearest_coordinates([1.,0.,0.,1.,0.,0.],[PAGE_SIZE;2],0,1,Arc::downgrade(&target)).unwrap());
    let frames=drive(&mut r);
    assert!(frames<=3,"a pivot refused after its reclaim and an unrelated decode asked for {frames} frames: {:?}",r.outstanding_terms());
    assert!(matches!(r.scale_display.as_ref().unwrap().pivot_refusal,Some(UnitWait::Parked(_))),"the refused pivot parks on room: {:?}",r.scale_display.as_ref().unwrap().pivot_refusal);
    assert_ne!(r.next_frame(),layer_render::FrameDemand::Work,"the renderer goes idle: {:?}",r.outstanding_terms());
    assert!(!r.moving_decode.as_ref().is_some_and(|(_,queue)|queue.pending()),"the refused pivot keeps no decode owed");
}

#[cfg(not(target_arch="wasm32"))]
#[test]
fn a_level_one_pivot_half_keeps_its_sibling_and_parks_under_tight_room() {
    const HALF: u64 = 1 << 20;
    let extent = [1024, 512];
    let mut doc = document_at(extent);
    composition_mut(&mut doc).color.depth = layer_core::color::SampleDepth::F32;
    let below = translucent_layers(&mut doc, extent, 18);
    let top = paint_occurrence(&mut doc, "Top", Some(rgba8_source(extent, |x, y| [(y % 251) as u8, 90, (x % 239) as u8, 160])));
    set_root_entries(&mut doc, std::iter::once(top).chain(below).collect());
    let zoom = 0.5f32;
    let view = layer_render::ViewState { width_px: 512, height_px: 256, document_to_surface: [zoom, 0., 0., zoom, 0., 0.] };
    fn zoomed(doc: &Document, extent: [u32; 2], view: layer_render::ViewState) -> FramePacket<'_> { FramePacket { view, ..packet(doc.scene(), extent) } }
    let mut r = crate::memory::memory_tests::legacy_scene_renderer(doc.composition().color);
    layer_render::CanvasRenderer::set_working_layer(&mut r, Some(top));
    crate::test_support::submit_settled(&mut r, zoomed(&doc, extent, view));
    let index = doc.scene().order().iter().position(|&handle| handle == top).unwrap();
    paint_mut(&mut doc, index).base = Some(layer_core::authored::PaintBase::new(
        rgba8_source(extent, |x, y| [(x % 233) as u8, (y % 229) as u8, 40, 200]).into()));
    crate::test_support::submit_settled(&mut r, zoomed(&doc, extent, view));
    let bits = |pixels: &[[f32; 4]]| pixels.iter().map(|pixel| pixel.map(f32::to_bits)).collect::<Vec<_>>();
    let expected = bits(&display_pixels(&r));
    let (cells, halves) = {
        let cache = r.scale_display.as_ref().unwrap();
        assert_eq!(cache.plan.level, 1);
        assert_eq!(r.display_precision(doc.scene()).format(), wgpu::TextureFormat::Rgba32Float);
        let cells: Vec<_> = pages::coordinates(cache.plan.bounds, cache.plan.level)
            .map(|coordinate| pages::bounds(coordinate, cache.plan.level, cache.plan.extent)).collect();
        let halves = cache.pivot_halves();
        assert_eq!(cells.len(), 2);
        assert_eq!(halves.len(), 1);
        (cells, halves)
    };
    pages::evict_composite_pages_where(r.scale_display.as_ref().unwrap(), &cells, |key| halves.contains(&key.expression));
    crate::test_support::complete(&r);
    r.device.retirement_handle().flush().unwrap();
    let _pins = {
        let mut store = r.scale_display.as_ref().unwrap().pages.lock().unwrap();
        let pages: Vec<_> = store.retained_pages().into_iter()
            .map(|page| store.allocated(&page.key, crate::residency::Class::Visible).unwrap()).collect();
        let tiles = r.source_tiles.borrow();
        let sources: Vec<_> = doc.scene().order().iter().filter_map(|owner| doc.scene().paint_source(*owner))
            .filter_map(|paint| paint.base.as_ref()).flat_map(|base| {
                let storage = base.image.storage();
                page_coordinates(PixelRect::full(extent))
                    .filter_map(|coordinate| tiles.prepared_view(storage, coordinate).and_then(|view| tiles.lease(view)))
                    .collect::<Vec<_>>()
            }).collect();
        (pages, sources)
    };
    let idle = FramePacket { composite_all: false, ..zoomed(&doc, extent, view) };
    r.scene_tiers.display.heap().evict(u64::MAX, crate::residency::Class::Authored);
    {
        let mut encoder = submission::CommandEncoder::new(&r.device, &Default::default());
        r.apply_frame_grants(&mut encoder);
        if encoder.has_work() { encoder.submit(&r.queue); }
    }
    crate::test_support::complete(&r);
    r.device.retirement_handle().flush().unwrap();
    crate::memory::memory_tests::legacy_scene_frame(&mut r, idle);
    let display = r.scene_tiers.display.clone();
    let headroom = display.headroom(crate::residency::Class::Refinement);
    assert!(headroom >= 3 * HALF, "warm fixture headroom {headroom} must hold two 1 MiB halves");
    let extra = display.charge(HALF);
    let _rest = display.charge(headroom.saturating_sub(2 * HALF + HALF / 2));
    assert_eq!(display.headroom(crate::residency::Class::Refinement), HALF + HALF / 2);
    let (send, woken) = std::sync::mpsc::channel();
    r.set_preparation_wake(Arc::new(move || { let _ = send.send(()); }));
    let drive = |r: &mut WgpuRasterizer| {
        let mut turns = 0;
        while turns < 16 {
            r.poll_pending(view).unwrap();
            if r.next_frame() != layer_render::FrameDemand::Work { break; }
            crate::test_support::submit_ready(r, idle).unwrap();
            crate::test_support::complete(r);
            turns += 1;
        }
        turns
    };
    let built_halves = |r: &WgpuRasterizer| {
        let cache = r.scale_display.as_ref().unwrap();
        cache.half_cells(cache.plan.bounds)
    };
    assert_eq!(built_halves(&r).len(), 0, "evicting both level-1 halves must clear half_cells");
    let turns = drive(&mut r);
    assert!(turns < 16, "a level-1 pivot half build must park instead of livelocking: {:?}", r.outstanding_terms());
    assert_eq!(built_halves(&r).len(), 1, "the first built level-1 half must survive when the sibling cannot fit");
    assert_eq!(bits(&display_pixels(&r)), expected, "fallback pixels must remain bit-identical");
    assert!(r.settled(), "renderer must report settled when the sibling half is parked: {:?}", r.outstanding_terms());
    assert_eq!(r.next_frame(), layer_render::FrameDemand::Wait, "demand must be Wait once the sibling half parks: {:?}", r.outstanding_terms());
    while woken.try_recv().is_ok() {}
    drop(extra);
    assert!(woken.recv_timeout(std::time::Duration::from_secs(1)).is_ok(), "releasing one half's charge must wake the parked pivot");
    let turns = drive(&mut r);
    assert!(turns < 16, "the woken pivot half must settle: {:?}", r.outstanding_terms());
    assert_eq!(built_halves(&r).len(), 2, "both level-1 halves must land after releasing one page's charge");
    assert!(r.settled(), "renderer must settle once both halves land: {:?}", r.outstanding_terms());
    assert_eq!(r.next_frame(), layer_render::FrameDemand::Wait, "demand must be Wait once both halves land: {:?}", r.outstanding_terms());
    assert_eq!(bits(&display_pixels(&r)), expected, "settled pixels must remain bit-identical");
    {
        let cache = r.scale_display.as_ref().unwrap();
        let half_keys: Vec<_> = cells.iter().map(|cell| (cache.page_key(halves[0].clone(), *cell), *cell)).collect();
        let mut panned = Cache::new(&r, Request { plan: display_mips::Plan::window(extent, 1, cells[1]), evaluation: cache.evaluation }, doc.scene().order().len());
        panned.pages = cache.pages.clone();
        panned.prepare_graph(&r, idle, r.scene.as_ref().unwrap()).unwrap();
        let siblings = panned.siblings(&[half_keys[1].clone()]);
        assert!(siblings.area(&half_keys[1].0).is_some() && siblings.area(&half_keys[0].0).is_none(),
            "sibling protection stays within the current window bounds");
        cache.pages.lock().unwrap().release_undemanded(0);
    }
    assert_eq!(built_halves(&r).len(), 0, "forced grant shrink must trim refinement halves");
}

#[test]
fn a_pivot_cell_whose_exact_halves_are_current_but_not_held_stays_runnable() {
    use crate::frame_demand::Outstanding;
    let extent=[512,256];let mut doc=document_at(extent);
    let below=translucent_layers(&mut doc,extent,18);
    let top=paint_occurrence(&mut doc,"Top",Some(rgba8_source(extent,|x,y|[(y%251) as u8,90,(x%239) as u8,160])));
    set_root_entries(&mut doc,std::iter::once(top).chain(below).collect());
    let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    layer_render::CanvasRenderer::set_working_layer(&mut r,Some(top));
    settle_refinement(&mut r,&doc,extent,"open");
    let index=doc.scene().order().iter().position(|&handle|handle==top).unwrap();
    paint_mut(&mut doc,index).base=Some(layer_core::authored::PaintBase::new(rgba8_source(extent,|x,y|[(x%233) as u8,(y%229) as u8,40,200]).into()));
    settle_refinement(&mut r,&doc,extent,"edit");
    r.scale_display.as_mut().unwrap().pivot_pending=true;
    let cache=r.scale_display.as_ref().unwrap();
    let cell=pages::bounds([0,0],cache.plan.level,cache.plan.extent).intersect(cache.plan.bounds);
    let half=cache.pivot_halves()[0].clone();
    let exact=pages::Key {expression:half.clone(),..cache.refinement_interest(cache.plan.level,cell).key};
    assert!(cache.pivot_edited() && cache.half_cells(cell)==[cell] && cache.pages.lock().unwrap().get(&exact,cell,pages::Accuracy::Exact,0,crate::residency::Class::Refinement).is_some());
    assert_eq!(cache.outstanding(&r),Some(Outstanding::Runnable),"the pivot's pending input is runnable");
    pages::unproven_exact_page(cache,&cache.page_key(half,cell));
    assert!(cache.half_cells(cell).is_empty(),"the display half no longer holds the cell");
    assert_eq!(cache.outstanding(&r),Some(Outstanding::Runnable),"a cell whose exact halves are current waits for no name");
}

#[test]
fn evicting_an_exact_cells_composite_triggers_zero_fresh_captures_while_a_due_cell_refines() {
    let extent=[512,256];
    let mut doc=document_at(extent);
    let paint=primary_paint(&doc);
    doc.artwork.paint.get_mut(paint).unwrap().base=Some(layer_core::authored::PaintBase::new(
        rgba8_source(extent,|x,y|[((x*3)%251) as u8,((y*5)%241) as u8,90,255]).into()));
    let frame=FramePacket {composite_all:false,..packet(doc.scene(),extent)};
    let mut exact=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    exact.test.reference=true;
    let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    crate::test_support::submit_settled(&mut r,frame);
    let cache=r.scale_display.as_ref().unwrap();
    assert_eq!(cache.plan.level,0);
    assert!(cache.has_exact_window());

    let dab=crate::tests::test_dab([384.,128.],[0.9,0.2,0.1,1.],1.);
    let batch=dab_batch(doc.working.target.unwrap(),crate::layer_tests::preset_style(DefaultBrushPreset::GPen),dab.bounds());
    let stroke=FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),..frame};
    submit_published(&mut exact,stroke);
    r.background_ready=Arc::new(std::sync::atomic::AtomicBool::new(false));
    r.background_refinement=true;
    submit_published(&mut r,stroke);
    r.background_ready.store(true,std::sync::atomic::Ordering::Release);
    r.background_refinement=false;
    crate::test_support::complete(&r);

    let cache=r.scale_display.as_ref().unwrap();
    let [cell_a,cell_b]=[pages::bounds([0,0],0,extent),pages::bounds([1,0],0,extent)];
    assert!(!cache.shows_reduced(cell_a),"cell A stays Exact");
    assert!(cache.shows_reduced(cell_b) && !cache.awaits_compose(cell_b),"cell B is Display-shown and owes Exact");
    evict_composite_pages(cache,&[cell_a,cell_b]);
    r.metrics.frame_composited_pages.clear();
    let mut composed=Vec::new();
    for _ in 0..8 {
        if r.scale_display.as_ref().unwrap().has_exact_window() {break;}
        refine_frame(&mut r,frame,false);
        composed.append(&mut r.metrics.frame_composited_pages);
    }
    assert!(composed.contains(&(0,[1,0])),"due cell B must refine");
    assert!(!composed.contains(&(0,[0,0])),"already-exact cell A must trigger zero fresh captures after composite eviction: {composed:?}");
    assert_settled(&mut r,frame,&pixels(&exact,crate::test_support::document_texture(&exact)));
}

#[test]
fn admitted_exact_stream_runs_first_even_with_zero_new_candidates() {
    let extent=[512,256];
    let mut doc=document_at(extent);
    let paint=primary_paint(&doc);
    doc.artwork.paint.get_mut(paint).unwrap().base=Some(layer_core::authored::PaintBase::new(
        rgba8_source(extent,|x,y|[((x*7)%251) as u8,((y*11)%241) as u8,120,255]).into()));
    let frame=FramePacket {composite_all:false,..packet(doc.scene(),extent)};
    let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    r.background_ready=Arc::new(std::sync::atomic::AtomicBool::new(false));
    r.background_refinement=true;
    submit_published(&mut r,frame);
    r.background_ready.store(true,std::sync::atomic::Ordering::Release);
    r.background_refinement=false;
    crate::test_support::complete(&r);
    evict_composite_pages(r.scale_display.as_ref().unwrap(),&[PixelRect::full(extent)]);

    refine_frame(&mut r,frame,true);
    let admitted:Vec<_>=r.scale_display.as_ref().unwrap().streamed_interests(frame.view).map(|interest|interest.key).collect();
    assert!(!admitted.is_empty(),"spent refinement leaves an admitted level-0 stream");
    let target_key=admitted[0].clone();

    let cache=r.scale_display.as_ref().unwrap();
    let mut encoder=submission::CommandEncoder::new(&r.device,&Default::default());
    for coordinate in pages::coordinates(cache.plan.bounds,cache.plan.level) {
        let area=pages::bounds(coordinate,cache.plan.level,extent);
        let key=cache.page_key(cache.graph.root.clone().unwrap(),area);
        let write=cache.pages.lock().unwrap().prepare_write(key,area,pages::Accuracy::Exact,cache.required_input_level()).unwrap();
        cache.show(write,encoder.submission());
    }
    r.uploads.finish(&encoder);encoder.submit(&r.queue);crate::test_support::complete(&r);

    let cache=r.scale_display.as_ref().unwrap();
    assert!(cache.exact_refinement_coordinates().is_empty(),"zero new exact candidates remain");
    assert!(!cache.pivot_edited());
    assert!(cache.pages.lock().unwrap().get(&target_key,target_key.plan().bounds,pages::Accuracy::Exact,0,Class::Refinement).is_none());

    refine_frame(&mut r,frame,false);
    let cache=r.scale_display.as_ref().unwrap();
    assert!(cache.pages.lock().unwrap().get(&target_key,target_key.plan().bounds,pages::Accuracy::Exact,0,Class::Refinement).is_some(),
        "already-admitted stream must still run and commit when new candidate list is empty");
    assert!(cache.streamed_interests(frame.view).all(|interest|interest.key!=target_key));
}

#[test]
fn post_prepare_pivot_rechecks_readiness_live_after_preparation() {
    let extent=[1024,512];
    let mut doc=document_at(extent);
    let below=translucent_layers(&mut doc,extent,18);
    let top=paint_occurrence(&mut doc,"Top",Some(rgba8_source(extent,|x,y|[(y%251) as u8,90,(x%239) as u8,160])));
    set_root_entries(&mut doc,std::iter::once(top).chain(below).collect());
    let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    layer_render::CanvasRenderer::set_working_layer(&mut r,Some(top));
    let mut frame=FramePacket {composite_all:false,..packet(doc.scene(),extent)};
    frame.view.width_px=extent[0]/2;frame.view.height_px=extent[1]/2;frame.view.document_to_surface=[0.5,0.,0.,0.5,0.,0.];
    crate::test_support::submit_settled(&mut r,frame);
    let index=doc.scene().order().iter().position(|&handle|handle==top).unwrap();
    paint_mut(&mut doc,index).base=Some(layer_core::authored::PaintBase::new(rgba8_source(extent,|x,y|[(x%233) as u8,(y%229) as u8,40,200]).into()));
    let mut frame=FramePacket {composite_all:false,..packet(doc.scene(),extent)};
    frame.view.width_px=extent[0]/2;frame.view.height_px=extent[1]/2;frame.view.document_to_surface=[0.5,0.,0.,0.5,0.,0.];
    crate::test_support::submit_settled(&mut r,frame);
    let cache=r.scale_display.as_ref().unwrap();
    assert_eq!(cache.plan.level,1);
    assert!(!cache.pivot_missing(cache.plan.bounds));

    let target=doc.scene().source_target(top).unwrap();
    let request_key=|requests:Vec<(SourceTarget,SourceRequest)>|requests.into_iter()
        .map(|(id,req)|(id,req.plan,req.required.regions,req.covered)).collect::<Vec<_>>();
    let check_live=|r:&WgpuRasterizer,context:&str| {
        let cache=r.scale_display.as_ref().unwrap();
        let scene=r.scene.as_ref().unwrap();
        let tiled=use_tiles(r,cache.plan,frame,Some(scene)) && !(cache.plan.level>0 && cache.graph.fused_transform(r,cache.graph.root.as_ref().unwrap()));
        let before=crate::test_support::PassCounts::snapshot();
        let fast=cache.pivot_requests(scene,r,frame,cache.plan.bounds);
        let counts=crate::test_support::PassCounts::snapshot().delta(before);
        let mut half_keys=cache.pivot_half_keys();
        let cold_missing=!half_keys.iter().all(Option::is_none)
            && cache.pivot_missing_locked(&cache.pages.lock().unwrap(),&mut half_keys,cache.plan.bounds,cache.required_input_level());
        let cold=if cold_missing {Vec::new()}else {cache.region_sources(scene,r,frame,cache.plan.bounds,tiled)};
        let expected_pending=!cold.is_empty() && !cache.sources_ready(scene,r,&cold);
        assert_eq!(request_key(fast),request_key(cold),"{context}: fast pivot requests match cold planner");
        assert_eq!(counts.footprint_builds,0,"{context}: stable pivot geometry skips scene-walking planner");
        assert!(counts.source_target_visits<=1,"{context}: pivot skips unrelated occurrences ({})",counts.source_target_visits);
        assert_eq!(cache.pivot_pending,expected_pending,"{context}: pivot_pending matches cold live readiness");
    };
    cache.pages.lock().unwrap().remove_source_level(target,1);
    assert!(cache.pivot_inputs_pending(r.scene.as_ref().unwrap(),&r,frame),"removing pivot source level makes pivot inputs pending");
    refine_frame(&mut r,frame,true);
    assert!(r.scale_display.as_ref().unwrap().pivot_pending,"spent budget keeps pivot_pending true when preparation cannot commit");
    check_live(&r,"spent refine");
    for _ in 0..8 {
        if !r.scale_display.as_ref().unwrap().pivot_pending {break;}
        refine_frame(&mut r,frame,false);
        check_live(&r,"successful refine");
        crate::test_support::settle_decodes(&mut r);r.wait_idle().unwrap();
    }
    assert!(!r.scale_display.as_ref().unwrap().pivot_pending,"post-prepare_pivot live recheck clears pivot_pending once prepared");
    let cache=r.scale_display.as_ref().unwrap();
    assert!(!cache.pivot_inputs_pending(r.scene.as_ref().unwrap(),&r,frame));
    cache.pages.lock().unwrap().remove_source_level(target,1);
    assert!(cache.pivot_inputs_pending(r.scene.as_ref().unwrap(),&r,frame),"evicting a pivot source misses that turn");
    evict_composite_pages(cache,&[pages::bounds([0,0],1,extent)]);
    assert!(cache.pivot_missing(cache.plan.bounds),"evicting a half reports missing that turn");
}

#[test]
fn unused_next_mip_is_skipped_and_reduces_on_blend_band_zoom_and_abandonment() {
    let doc = document_at([2048; 2]);
    let target = source_at(&doc, 0);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut fit = packet(doc.scene(), doc.composition().size);
    fit.view = layer_render::ViewState { width_px: 1024, height_px: 1024, document_to_surface: [0.5, 0., 0., 0.5, 0., 0.] };
    submit_published(&mut r, fit);
    let cache = r.scale_display.as_ref().unwrap();
    assert_eq!(cache.plan.level, 1);
    assert!(!cache.samples_next);
    assert!(cache.pixels.next().is_none(), "non-blend zoom allocates no unused next mip");
    assert!(!cache.pixels.unreduced().is_empty(), "dirty root coverage is retained for later zoom");
    assert_eq!(cache.presentation().unwrap().next_scale(), (1 << cache.plan.level) as f32, "root scale binds when next mip is absent");
    assert_ne!(r.next_frame(), layer_render::FrameDemand::Work, "unused next mip emits no reduction demand");

    let style = crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen);
    let mut red = crate::tests::test_dab([320., 320.], [0.95, 0.05, 0.05, 1.], 1.);
    red.radii = [180.; 2];
    let mut blue = crate::tests::test_dab([1520., 1480.], [0.05, 0.15, 0.95, 1.], 1.);
    blue.radii = [220.; 2];
    let b0 = DabBatch { first_dab: 0, first_stroke_dab: 1, stroke_start: true, stroke_end: false, ..dab_batch(target, style.clone(), red.bounds()) };
    let b1 = DabBatch { first_dab: 1, first_stroke_dab: 2, stroke_start: false, stroke_end: true, ..dab_batch(target, style.clone(), blue.bounds()) };
    crate::test_support::submit_ready(&mut r, FramePacket { composite_all: false, dabs: &[red, blue], dab_batches: &[b0, b1], ..fit }).unwrap();
    let cache = r.scale_display.as_ref().unwrap();
    assert!(cache.pixels.next().is_none());
    assert!(!cache.pixels.unreduced().is_empty());

    let mut blend = FramePacket { composite_all: false, ..fit };
    blend.view = layer_render::ViewState { width_px: 600, height_px: 600, document_to_surface: [0.27, 0., 0., 0.27, 0., 0.] };
    r.test.discard_frame = true;
    crate::test_support::submit_ready(&mut r, blend).unwrap();
    assert!(!r.test.discard_frame);
    let cache = r.scale_display.as_ref().unwrap();
    assert!(cache.samples_next);
    assert!(cache.pixels.committed_next().is_none(), "abandoned reduction leaves committed next absent");
    assert!(!cache.pixels.unreduced().is_empty(), "abandoned reduction preserves unreduced dirty area");
    assert_eq!(cache.presentation().unwrap().next_scale(), (1 << cache.plan.level) as f32, "abandoned reduction keeps root scale");

    crate::test_support::submit_settled(&mut r, blend);
    let cache = r.scale_display.as_ref().unwrap();
    assert!(cache.pixels.committed_next().is_some(), "zoom into blend band reduces retained dirty area");
    assert_eq!(cache.presentation().unwrap().next_scale(), (1 << (cache.plan.level + 1)) as f32);
    assert_presentation_mip(&r);

    let read_blend = |r: &WgpuRasterizer| {
        let mut presenter = crate::ViewportPresenter::for_surface(r, wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb).unwrap();
        pollster::block_on(presenter.readback_rgba8(r, blend.view, [0., 0., 0., 1.])).unwrap().bytes.to_vec()
    };
    let expected = read_blend(&r);

    let mut edit = crate::tests::test_dab([1024., 1024.], [0.1, 0.9, 0.1, 1.], 1.);
    edit.radii = [120.; 2];
    let edit_batch = DabBatch { stroke_start: true, stroke_end: true, ..dab_batch(target, style, edit.bounds()) };
    r.test.discard_frame = true;
    crate::test_support::submit_ready(&mut r, FramePacket { composite_all: false, dabs: &[edit], dab_batches: &[edit_batch], ..fit }).unwrap();
    assert!(!r.test.discard_frame);
    let cache = r.scale_display.as_ref().unwrap();
    assert!(cache.pixels.committed_next().is_none(), "abandoned Fit edit retired the level-2 mip");
    assert_eq!(cache.presentation().unwrap().next_scale(), (1 << cache.plan.level) as f32);

    let actual = read_blend(&r);
    let max_diff = actual.iter().zip(&expected).map(|(&a, &b)| a.abs_diff(b)).max().unwrap();
    assert!(max_diff <= 1, "re-presenting previous blend view after abandoned mip retirement must match pre-abandonment pixels: max_diff={max_diff}");
}

#[test]
fn orphaned_parent_stream_does_not_keep_pivot_refinement_spinning() {
    let extent = [1024, 512];
    let mut doc = document_at(extent);
    let below = paint_occurrence(&mut doc, "Below", Some(rgba8_source(extent, |x, y| [(x % 241) as u8, (y % 233) as u8, 120, 255])));
    let top = paint_occurrence(&mut doc, "Top", Some(rgba8_source(extent, |x, y| [(y % 251) as u8, 90, (x % 239) as u8, 160])));
    set_root_entries(&mut doc, vec![top, below]);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    layer_render::CanvasRenderer::set_working_layer(&mut r, Some(top));
    let mut frame = FramePacket { composite_all: false, ..packet(doc.scene(), extent) };
    frame.view.width_px = extent[0] / 2;
    frame.view.height_px = extent[1] / 2;
    frame.view.document_to_surface = [0.5, 0., 0., 0.5, 0., 0.];
    crate::test_support::submit_settled(&mut r, frame);
    let top_index = doc.scene().order().iter().position(|&handle| handle == top).unwrap();
    paint_mut(&mut doc, top_index).base = Some(layer_core::authored::PaintBase::new(
        rgba8_source(extent, |x, y| [(x % 233) as u8, (y % 229) as u8, 40, 200]).into(),
    ));
    let mut frame = FramePacket { composite_all: false, ..packet(doc.scene(), extent) };
    frame.view.width_px = extent[0] / 2;
    frame.view.height_px = extent[1] / 2;
    frame.view.document_to_surface = [0.5, 0., 0., 0.5, 0., 0.];
    crate::test_support::submit_settled(&mut r, frame);

    let region = pages::bounds([0, 0], 1, extent);
    let below_target = doc.scene().source_target(below).unwrap();
    {
        let mut scene = r.scene.take().unwrap();
        let mut cache = r.scale_display.take().unwrap();
        assert_eq!(cache.plan.level, 1);
        assert!(cache.pivot_edited());
        assert!(!cache.pivot_missing(region));
        evict_composite_pages(&cache, &[region]);
        cache.pages.lock().unwrap().remove_source_level(below_target, 1);
        let root = cache.graph.root.clone().unwrap();
        let tiled = use_tiles(&r, cache.plan, frame, Some(&scene));
        let requests = cache.region_sources(&scene, &r, frame, region, tiled);
        let mut encoder = submission::CommandEncoder::new(&r.device, &Default::default());
        let accepted = cache
            .accept_parent(
                &mut scene,
                &mut r,
                frame,
                region,
                &requests,
                0,
                tiled,
                std::slice::from_ref(&root),
                Root::Window,
                false,
                Class::Visible,
                Class::Visible,
                crate::frame_demand::Allowance::Fresh,
                None,
                &mut encoder,
            )
            .unwrap();
        assert!(accepted.is_ok(), "orphan stream fixture must be accepted");
        assert!(cache.streaming(region).unwrap(), "orphan stream must have pending steps");
        assert!(cache.pivot_missing(region), "pivot half must be missing");
        assert!(cache.cells_demand(&r, true).is_none(), "no display cell demands this region");
        r.scale_display = Some(cache);
        r.scene = Some(scene);
        drop(encoder);
    }
    assert_eq!(r.next_frame(), layer_render::FrameDemand::Work);

    for _ in 0..8 {
        if r.next_frame() != layer_render::FrameDemand::Work {
            break;
        }
        crate::test_support::submit_ready(&mut r, frame).unwrap();
        crate::test_support::settle_decodes(&mut r);
        r.wait_idle().unwrap();
    }
    let cache = r.scale_display.as_ref().unwrap();
    assert!(!cache.streaming(region).unwrap(), "orphaned parent stream was never pruned");
    assert!(!cache.pivot_missing(region), "missing pivot half was never rebuilt");
    assert_ne!(r.next_frame(), layer_render::FrameDemand::Work, "renderer kept demanding work after rest");
}

#[test]
fn orphaned_parent_stream_in_prefetch_margin_does_not_keep_display_spinning() {
    let extent = [2048, 512];
    let doc = document_at(extent);
    let target = source_at(&doc, 0);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut frame = FramePacket { composite_all: false, ..packet(doc.scene(), extent) };
    frame.view.width_px = 256;
    frame.view.height_px = 256;
    frame.view.document_to_surface = [0.5, 0., 0., 0.5, 0., 0.];
    crate::test_support::submit_settled(&mut r, frame);

    let offscreen = pages::bounds([1, 0], 1, extent);
    let visible = display_mips::view_bounds(frame.view, extent, 0).unwrap();
    assert!(offscreen.intersect(visible).is_empty(), "target cell must lie in the offscreen prefetch margin");
    {
        let mut scene = r.scene.take().unwrap();
        let mut cache = r.scale_display.take().unwrap();
        assert_eq!(cache.plan.level, 1);
        assert_eq!(cache.plan.bounds.intersect(offscreen), offscreen, "offscreen cell must lie inside plan.bounds");
        evict_composite_pages(&cache, &[offscreen]);
        cache.evict_window(offscreen);
        cache.pages.lock().unwrap().remove_source_level(target, 1);
        let root = cache.graph.root.clone().unwrap();
        let tiled = use_tiles(&r, cache.plan, frame, Some(&scene));
        let requests = cache.region_sources(&scene, &r, frame, offscreen, tiled);
        let mut encoder = submission::CommandEncoder::new(&r.device, &Default::default());
        let accepted = cache
            .accept_parent(
                &mut scene,
                &mut r,
                frame,
                offscreen,
                &requests,
                0,
                tiled,
                std::slice::from_ref(&root),
                Root::Store,
                false,
                Class::Visible,
                Class::Visible,
                crate::frame_demand::Allowance::Fresh,
                None,
                &mut encoder,
            )
            .unwrap();
        assert!(accepted.is_ok(), "orphan prefetch stream fixture must be accepted");
        assert!(cache.streaming(offscreen).unwrap(), "orphan prefetch stream must have pending steps");
        r.scale_display = Some(cache);
        r.scene = Some(scene);
        drop(encoder);
    }
    assert_eq!(r.next_frame(), layer_render::FrameDemand::Work);

    for _ in 0..8 {
        if r.next_frame() != layer_render::FrameDemand::Work {
            break;
        }
        crate::test_support::submit_ready(&mut r, frame).unwrap();
        crate::test_support::settle_decodes(&mut r);
        r.wait_idle().unwrap();
    }
    let cache = r.scale_display.as_ref().unwrap();
    assert!(!cache.streaming(offscreen).unwrap(), "orphaned prefetch-margin stream was never pruned");
    assert!(cache.displays(offscreen), "offscreen prefetch cell was never recomposed");
    assert_ne!(r.next_frame(), layer_render::FrameDemand::Work, "renderer kept demanding work after prefetch margin settled");
}

#[test]
fn sleeping_cell_keeps_its_stream_and_held_sources_across_a_frame() {
    let extent = [1024, 512];
    let doc = document_at(extent);
    let target = source_at(&doc, 0);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut frame = FramePacket { composite_all: false, ..packet(doc.scene(), extent) };
    frame.view.width_px = extent[0] / 2;
    frame.view.height_px = extent[1] / 2;
    frame.view.document_to_surface = [0.5, 0., 0., 0.5, 0., 0.];
    crate::test_support::submit_settled(&mut r, frame);

    let region = pages::bounds([0, 0], 1, extent);
    let schedule = crate::schedule::Schedule::default();
    let group = schedule.want(1, 1, Class::Visible, true, crate::schedule::Closure { bytes: 0, seats: 0, seat: 0 }, 0);
    let lease = r.scene_tiers.display.heap().lease(&Arc::new(std::sync::atomic::AtomicBool::new(false)));
    let handle = {
        let mut scene = r.scene.take().unwrap();
        let mut cache = r.scale_display.take().unwrap();
        assert_eq!(cache.plan.level, 1);
        evict_composite_pages(&cache, &[region]);
        cache.evict_window(region);
        cache.pages.lock().unwrap().remove_source_level(target, 1);
        let root = cache.graph.root.clone().unwrap();
        let tiled = use_tiles(&r, cache.plan, frame, Some(&scene));
        let requests = cache.region_sources(&scene, &r, frame, region, tiled);
        let mut encoder = submission::CommandEncoder::new(&r.device, &Default::default());
        let accepted = cache
            .accept_parent(
                &mut scene,
                &mut r,
                frame,
                region,
                &requests,
                0,
                tiled,
                std::slice::from_ref(&root),
                Root::Store,
                false,
                Class::Visible,
                Class::Visible,
                crate::frame_demand::Allowance::Fresh,
                None,
                &mut encoder,
            )
            .unwrap()
            .expect("sleeping cell stream fixture must be accepted");
        assert!(cache.streaming(region).unwrap(), "sleeping cell stream must have pending steps");
        cache.sleep(region, vec![(lease, schedule.waiter(&group))]);
        assert!(cache.cells_demand(&r, true).is_none(), "sleeping cell must not be runnable");
        r.scale_display = Some(cache);
        r.scene = Some(scene);
        drop(encoder);
        accepted
    };

    crate::test_support::submit_ready(&mut r, frame).unwrap();
    r.wait_idle().unwrap();
    {
        let cache = r.scale_display.as_ref().unwrap();
        assert!(cache.streaming(region).unwrap(), "sleeping cell must keep its stream across a frame");
        let held = cache
            .pages
            .lock()
            .unwrap()
            .take_inputs(&handle)
            .expect("sleeping cell must keep its held sources across a frame");
        cache.pages.lock().unwrap().hold_inputs(&handle, held).unwrap();
    }

    drop(group);
    crate::test_support::submit_settled(&mut r, frame);
    let cache = r.scale_display.as_ref().unwrap();
    assert!(!cache.streaming(region).unwrap(), "woken cell must finish its stream");
    assert!(cache.displays(region), "woken cell must compose after waking");
}

#[test]
fn yield_stops_queued_sharpening_draws_and_restores_exact_pixels() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let extent = [1024, 512];
    let mut doc = document_at(extent);
    let paint = primary_paint(&doc);
    doc.artwork.paint.get_mut(paint).unwrap().base = Some(layer_core::authored::PaintBase::new(
        rgba8_source(extent, |x, y| [((x * 5) % 251) as u8, ((y * 7) % 241) as u8, ((x + y) % 239) as u8, 255]).into(),
    ));
    let frame = FramePacket { composite_all: false, ..packet(doc.scene(), extent) };

    let mut undisturbed = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    crate::test_support::submit_settled(&mut undisturbed, frame);
    assert!(undisturbed.scale_display.as_ref().unwrap().has_exact_window());
    let expected = display_pixels(&undisturbed);

    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    r.background_ready = Arc::new(std::sync::atomic::AtomicBool::new(false));
    r.background_refinement = true;
    submit_published(&mut r, frame);
    r.background_ready.store(true, Ordering::Release);
    r.background_refinement = false;
    crate::test_support::complete(&r);
    evict_composite_pages(r.scale_display.as_ref().unwrap(), &[PixelRect::full(extent)]);

    refine_frame(&mut r, frame, true);
    let admitted: Vec<_> = r.scale_display.as_ref().unwrap().streamed_interests(frame.view).map(|i| i.key).collect();
    assert!(!admitted.is_empty());
    assert!(!r.scale_display.as_ref().unwrap().has_exact_window());

    let cutoff = Arc::new(AtomicU64::new(2));
    r.set_yield_cutoff(cutoff);
    for draw in [1u64, 2] {
        r.set_yield_draw(draw);
        let before = crate::test_support::PassCounts::snapshot();
        crate::test_support::submit_ready(&mut r, frame).unwrap();
        r.set_yield_draw(0);
        r.wait_idle().unwrap();
        let counts = crate::test_support::PassCounts::snapshot().delta(before);
        assert!(counts.destination_units <= 1, "yielding draw {draw} ran {} units", counts.destination_units);
        assert_eq!(counts.destination_admissions, 0, "yielding draw {draw} admitted exact capture");
        let cache = r.scale_display.as_ref().unwrap();
        assert!(!cache.has_exact_window(), "yielding draw {draw} finished exact window");
        assert!(cache.streamed_interests(frame.view).any(|i| i.key == admitted[0]), "yielding draw {draw} dropped admitted unit");
    }
    assert_eq!(r.next_frame(), layer_render::FrameDemand::Work);

    for draw in 3u64..32 {
        if r.next_frame() != layer_render::FrameDemand::Work { break; }
        r.set_yield_draw(draw);
        crate::test_support::submit_ready(&mut r, frame).unwrap();
        r.set_yield_draw(0);
        crate::test_support::settle_decodes(&mut r);
        r.wait_idle().unwrap();
    }
    assert_ne!(r.next_frame(), layer_render::FrameDemand::Work);
    assert!(r.scale_display.as_ref().unwrap().has_exact_window());
    assert!(crate::test_support::max_error(&display_pixels(&r), &expected) < 2e-5);
}

#[test]
fn yield_skips_current_middle_cell_and_finishes_stale_edge_cell() {
    use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey};
    use std::sync::atomic::AtomicU64;
    let extent = [1536, 512];
    let mut doc = document_at(extent);
    let mover = paint_occurrence(&mut doc, "Mover", None);
    let mut program = (*crate::tests::fixture("gaussian_blur").program()).clone();
    program.resolution = layer_core::EffectResolution::Native;
    let effect = effect_occurrence(&mut doc, EffectInstance::new(Arc::new(program)), "effect");
    let base_layer = doc.scene().order()[0];
    set_root_entries(&mut doc, vec![mover, effect, base_layer]);
    occurrence_mut(&mut doc, 0).visible = false;
    let descriptor = doc.composition().color.paint_descriptor();
    let tile_bytes = |rgba: [u8; 4]| rgba.repeat((PAGE_SIZE * PAGE_SIZE) as usize);
    let mut tiles = std::collections::BTreeMap::new();
    for ty in 0..2u32 {
        for tx in 0..6u32 {
            tiles.insert(
                TileKey { plane: RasterPlane::Color, coordinate: [tx, ty] },
                RasterTile::backed(TileBlob::encode(descriptor, &tile_bytes([(tx * 35 + 20) as u8, (ty * 90 + 40) as u8, 120, 255])).unwrap()),
            );
        }
    }
    paint_mut(&mut doc, 2).raster = RasterRevision::backed(RasterData { tiles: tiles.clone().into(), ..Default::default() });

    let view = layer_render::ViewState { width_px: 768, height_px: 256, document_to_surface: [0.5, 0., 0., 0.5, 0., 0.] };
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    r.moving_layer = Some(mover);
    let frame = FramePacket { view, composite_all: false, ..packet(doc.scene(), extent) };
    crate::test_support::submit_settled(&mut r, frame);
    r.moving_layer = None;

    let middle = pages::bounds([1, 0], 1, extent);
    let edge = pages::bounds([2, 0], 1, extent);
    {
        let cache = r.scale_display.as_ref().unwrap();
        assert_eq!(cache.plan.level, 1);
        assert!(cache.displays(middle));
        assert!(cache.displays(edge));
        assert!(!cache.window_coverage_snapshot().exact.covers(middle));
        evict_composite_pages(cache, &[edge]);
        cache.evict_window(edge);
        assert!(!cache.displays(edge));
    }

    let mut undisturbed = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    crate::test_support::submit_settled(&mut undisturbed, frame);
    assert!(undisturbed.scale_display.as_ref().unwrap().has_exact_window());
    let expected = display_pixels(&undisturbed);

    let cutoff = Arc::new(AtomicU64::new(4));
    r.set_yield_cutoff(cutoff.clone());
    for draw in 1u64..=4 {
        r.set_yield_draw(draw);
        crate::test_support::submit_ready(&mut r, frame).unwrap();
        r.set_yield_draw(0);
        crate::test_support::settle_decodes(&mut r);
        r.wait_idle().unwrap();
        let cache = r.scale_display.as_ref().unwrap();
        let snap = cache.window_coverage_snapshot();
        assert!(cache.displays(middle), "current middle cell keeps its display picture");
        assert!(!snap.exact.covers(middle), "current middle cell must yield on draw {draw}");
        if cache.displays(edge) && snap.matching.covers(edge) { break; }
    }
    {
        let cache = r.scale_display.as_ref().unwrap();
        let snap = cache.window_coverage_snapshot();
        assert!(cache.displays(edge) && snap.matching.covers(edge), "stale edge cell must finish during yielding draw");
        assert!(!snap.exact.covers(middle), "current middle cell must yield instead of upgrading to exact");
        assert!(!cache.has_exact_window());
    }
    {
        let mut scene = r.scene.take().unwrap();
        let mut cache = r.scale_display.take().unwrap();
        let mut encoder = submission::CommandEncoder::new(&r.device, &Default::default());
        let mut budget = Scene::begin_paced(false, crate::frame_pace::IDLE_TAPS).with_yield(1, Some(cutoff.clone()));
        let tier = cache.pages.lock().unwrap().tier();
        let parked = crate::frame_demand::UnitWait::parked(tier.wanting(Class::Refinement, 1), crate::frame_demand::Allowance::Spent);
        cache.pivot_refusal = Some(parked);
        let mut commands = RegionRecords::new(&r);
        let _ = cache.refine(&mut scene, &mut r, frame, &mut encoder, &mut commands, &mut budget).unwrap();
        assert!(cache.pivot_refusal.is_some(), "yielding refine must not clear an earlier pivot refusal");
        cache.pivot_refusal = None;
        r.uploads.finish(&encoder);
        encoder.submit(&r.queue);
        r.scale_display = Some(cache);
        r.scene = Some(scene);
        r.wait_idle().unwrap();
    }
    {
        let s_extent = [1024, 512];
        let s_doc = document_at(s_extent);
        let s_target = source_at(&s_doc, 0);
        let mut s_r = WgpuRasterizer::new_native_headless(s_doc.composition().color).unwrap();
        let mut s_frame = FramePacket { composite_all: false, ..packet(s_doc.scene(), s_extent) };
        s_frame.view.width_px = 512;
        s_frame.view.height_px = 256;
        s_frame.view.document_to_surface = [0.5, 0., 0., 0.5, 0., 0.];
        crate::test_support::submit_settled(&mut s_r, s_frame);
        let s_cell = pages::bounds([0, 0], 1, s_extent);
        let mut scene = s_r.scene.take().unwrap();
        let mut cache = s_r.scale_display.take().unwrap();
        evict_composite_pages(&cache, &[s_cell]);
        cache.pages.lock().unwrap().remove_source_level(s_target, 1);
        let root = cache.graph.root.clone().unwrap();
        let tiled = use_tiles(&s_r, cache.plan, s_frame, Some(&scene));
        let requests = cache.region_sources(&scene, &s_r, s_frame, s_cell, tiled);
        let mut encoder = submission::CommandEncoder::new(&s_r.device, &Default::default());
        let handle = cache
            .accept_parent(
                &mut scene,
                &mut s_r,
                s_frame,
                s_cell,
                &requests,
                0,
                tiled,
                std::slice::from_ref(&root),
                Root::Window,
                false,
                Class::Visible,
                Class::Visible,
                crate::frame_demand::Allowance::Fresh,
                None,
                &mut encoder,
            )
            .unwrap()
            .unwrap();
        assert!(cache.streaming(s_cell).unwrap());
        let mut budget = Scene::begin_paced(false, crate::frame_pace::IDLE_TAPS).with_yield(1, Some(cutoff.clone()));
        let streamed = cache.stream_sources(&mut scene, &mut s_r, s_frame, &mut encoder, &handle, &requests, Class::Visible, true, &mut budget, None, None).unwrap();
        assert!(matches!(streamed, sources::Streamed::Waiting(None)), "yielding stream must end as Waiting(None), never Paired");
        assert!(cache.streaming(s_cell).unwrap(), "yielding demanded stream must keep its stream held");
        s_r.uploads.finish(&encoder);
        encoder.submit(&s_r.queue);
        s_r.scale_display = Some(cache);
        s_r.scene = Some(scene);
        s_r.wait_idle().unwrap();
    }
    assert_eq!(r.next_frame(), layer_render::FrameDemand::Work);

    for draw in 5u64..32 {
        if r.next_frame() != layer_render::FrameDemand::Work { break; }
        r.set_yield_draw(draw);
        crate::test_support::submit_ready(&mut r, frame).unwrap();
        r.set_yield_draw(0);
        crate::test_support::settle_decodes(&mut r);
        r.wait_idle().unwrap();
    }
    assert_ne!(r.next_frame(), layer_render::FrameDemand::Work);
    assert!(r.scale_display.as_ref().unwrap().has_exact_window());
    assert!(crate::test_support::max_error(&display_pixels(&r), &expected) < 2e-5);

    let old_extent = [768, 256];
    let mut old_doc = document_at(old_extent);
    let old_desc = old_doc.composition().color.paint_descriptor();
    let mut old_tiles: std::collections::BTreeMap<TileKey, RasterTile> = (0..3u32)
        .map(|tx| (
            TileKey { plane: RasterPlane::Color, coordinate: [tx, 0] },
            RasterTile::backed(TileBlob::encode(old_desc, &tile_bytes([(tx * 60 + 30) as u8, 80, 140, 255])).unwrap()),
        ))
        .collect();
    paint_mut(&mut old_doc, 0).raster = RasterRevision::backed(RasterData { tiles: old_tiles.clone().into(), ..Default::default() });
    let old_v1 = FramePacket { composite_all: false, ..packet(old_doc.scene(), old_extent) };
    let mut r_old = WgpuRasterizer::new_native_headless(old_doc.composition().color).unwrap();
    r_old.background_ready = Arc::new(std::sync::atomic::AtomicBool::new(false));
    r_old.background_refinement = true;
    submit_published(&mut r_old, old_v1);
    r_old.background_ready.store(true, std::sync::atomic::Ordering::Release);
    r_old.background_refinement = false;
    crate::test_support::complete(&r_old);
    evict_composite_pages(r_old.scale_display.as_ref().unwrap(), &[PixelRect::full(old_extent)]);

    old_tiles.insert(
        TileKey { plane: RasterPlane::Color, coordinate: [2, 0] },
        RasterTile::backed(TileBlob::encode(old_desc, &tile_bytes([245, 25, 30, 255])).unwrap()),
    );
    paint_mut(&mut old_doc, 0).raster = RasterRevision::backed(RasterData { tiles: old_tiles.into(), ..Default::default() });
    let old_v2 = FramePacket { composite_all: false, ..packet(old_doc.scene(), old_extent) };
    let mut ref_old = WgpuRasterizer::new_native_headless(old_doc.composition().color).unwrap();
    crate::test_support::submit_settled(&mut ref_old, old_v2);
    let expected_old = display_pixels(&ref_old);

    let old_middle = pages::bounds([1, 0], 0, old_extent);
    let old_edge = pages::bounds([2, 0], 0, old_extent);
    let old_cutoff = Arc::new(AtomicU64::new(4));
    r_old.set_yield_cutoff(old_cutoff);
    for draw in 1u64..=4 {
        r_old.set_yield_draw(draw);
        crate::test_support::submit_ready(&mut r_old, old_v2).unwrap();
        r_old.set_yield_draw(0);
        crate::test_support::settle_decodes(&mut r_old);
        r_old.wait_idle().unwrap();
        let cache = r_old.scale_display.as_ref().unwrap();
        let snap = cache.window_coverage_snapshot();
        assert!(!snap.exact.covers(old_middle), "current middle cell must stay unsharpened during yielding draw {draw}");
        if cache.displays(old_edge) && snap.matching.covers(old_edge) { break; }
    }
    {
        let cache = r_old.scale_display.as_ref().unwrap();
        let snap = cache.window_coverage_snapshot();
        assert!(cache.displays(old_edge) && snap.matching.covers(old_edge), "old-paint cell must finish during yielding draw");
        assert!(!snap.exact.covers(old_middle));
        assert!(!cache.has_exact_window());
    }
    assert_eq!(r_old.next_frame(), layer_render::FrameDemand::Work);
    for draw in 5u64..32 {
        if r_old.next_frame() != layer_render::FrameDemand::Work { break; }
        r_old.set_yield_draw(draw);
        crate::test_support::submit_ready(&mut r_old, old_v2).unwrap();
        r_old.set_yield_draw(0);
        crate::test_support::settle_decodes(&mut r_old);
        r_old.wait_idle().unwrap();
    }
    assert_ne!(r_old.next_frame(), layer_render::FrameDemand::Work);
    assert!(r_old.scale_display.as_ref().unwrap().has_exact_window());
    assert!(crate::test_support::max_error(&display_pixels(&r_old), &expected_old) < 2e-5);
}
