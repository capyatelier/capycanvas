use super::*;
use layer_core::{EffectInstance, EffectResolution, EffectValue};

fn effect(doc: &mut Document, name: &str) -> OccurrenceHandle {
    effect_occurrence(doc,EffectInstance::new(crate::tests::fixture(name).program()),name)
}

fn effect_program_mut(doc: &mut Document, handle: OccurrenceHandle) -> &mut layer_core::EffectProgram {
    let application=effect_handle(doc,handle);
    Arc::make_mut(&mut doc.artwork.effects.get_mut(application).unwrap().program)
}
fn effect_program_at_mut(doc: &mut Document,index:usize)->&mut layer_core::EffectProgram {
    let handle=doc.scene().order()[index];effect_program_mut(doc,handle)
}
fn set_effect_at(doc: &mut Document,index:usize,key:&str,value:EffectValue){
    let handle=doc.scene().order()[index];set_effect_value(doc,handle,key,value);
}

fn exact_pixels(r: &mut WgpuRasterizer) -> Vec<u8> {
    r.readback_srgb_rgba8().unwrap()
}

fn blur_chain(doc: &mut layer_core::Document) {
    for (_, sigma) in [(80, 9.), (81, 21.), (82, 13.)] {
        let blur = effect(doc,"gaussian_blur");
        set_effect_value(doc,blur,"sigma", EffectValue::Number(sigma));
        insert_occurrence(doc,blur,0);
    }
}

fn assert_window_matches_full(window: &WgpuRasterizer, full: &WgpuRasterizer, context: impl std::fmt::Debug) {
    let plan = window.scale_display.as_ref().unwrap().plan;
    let full_plan = full.scale_display.as_ref().unwrap().plan;
    assert_eq!(plan.level, full_plan.level);
    assert_eq!(full_plan.bounds, PixelRect::full(full_plan.extent));
    let actual = display_pixels(window);
    let expected = display_pixels(full);
    let origin = [plan.bounds.min_x() >> plan.level, plan.bounds.min_y() >> plan.level];
    for (i, pixel) in actual.iter().enumerate() {
        let x = origin[0] + i as u32 % plan.size[0];
        let y = origin[1] + i as u32 / plan.size[0];
        let reference = expected[(y * full_plan.size[0] + x) as usize];
        assert!(pixel.iter().zip(reference).all(|(a, b)| (a - b).abs() < 2e-5),
            "{context:?} level={} at [{x}, {y}]: {pixel:?} != {reference:?}", plan.level);
    }
}

fn assert_spatial_storage_accounted(r: &WgpuRasterizer) {
    let cache = r.scale_display.as_ref().unwrap();
    let actual = resident_bytes_with_pool(cache, r.scene.as_ref().unwrap());
    let granted = r.memory.display_grant();
    assert!(actual <= granted, "spatial resident storage={actual}, Scene grant={granted}");
    assert!(actual <= crate::memory::CACHE_BYTES, "spatial resident storage={actual}");
}

#[test]
fn native_pointwise_alpha_runs_before_reduction_and_settles_exact_stacks() {
    let extent = [517, 259];
    for name in ["threshold", "brightness_to_opacity"] {
        for space in layer_core::BlendSpace::ALL {
            let (mut doc, owner, filter) = native_pointwise_document(name);
            let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
            let mut exact = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
            exact.test.reference = true;
            for state in 0..3 {
                if state == 1 && name == "threshold" {
                    set_effect_value(&mut doc, filter, "transparency", EffectValue::Choice(1));
                    set_effect_value(&mut doc, filter, "colors", EffectValue::Choice(2));
                }
                if state == 2 {
                    coverage_mask(&mut doc, filter, [11, -7],
                        Some(layer_core::Selection::polygon(vec![
                            layer_core::Point { x: 109., y: 37. }, layer_core::Point { x: 501., y: 91. },
                            layer_core::Point { x: 411., y: 257. }, layer_core::Point { x: 7., y: 199. },
                        ]).unwrap()));
                    doc.artwork.occurrences.get_mut(filter).unwrap().opacity = 0.61;
                    doc.artwork.occurrences.get_mut(owner).unwrap().opacity = 0.73;
                    let behind = paint_occurrence(&mut doc, "backdrop", Some(rgba8_source(extent, |_, _| [70, 120, 210, 255])));
                    insert_occurrence(&mut doc, behind, 2);
                    doc.artwork.occurrences.get_mut(owner).unwrap().blend = layer_core::LayerBlend::Multiply;
                }
                for level in [0, 1, 3] {
                    for offset in [0., -310.] {
                        let scale = 1. / (1 << level) as f32;
                        let mut frame = packet(doc.scene(), extent);
                        frame.blend_space = space;
                        frame.view.width_px = 51; frame.view.height_px = 31;
                        frame.view.document_to_surface = [scale, 0., 0., scale, offset * scale, -70. * scale];
                        submit_published(&mut r, frame); submit_published(&mut exact, frame);
                        assert!(r.scale_display.as_ref().unwrap().evaluation == Evaluation::Display);
                        let reference = pixels(&exact, crate::test_support::document_texture(&exact));
                        if state < 2 {
                            let error = quality(&display_pixels(&r), &reference, r.scale_display.as_ref().unwrap().plan, r.scale_display.as_ref().unwrap().texture().format());
                            assert!(error[2] < 2e-5, "{name} {space:?} state={state} level={level} offset={offset} must convert before reduction: {error:?}");
                        }
                        assert_settled(&mut r, frame, &reference);
                        crate::test_support::assert_same_canonical(&mut r, &mut exact);
                    }
                }
            }
        }
    }
}

fn native_pointwise_document(name: &str) -> (Document, OccurrenceHandle, OccurrenceHandle) {
    let extent = [517, 259];
    let mut doc = document_at(extent);
    paint_mut(&mut doc, 0).base = (Some(rgba8_source(extent, |x, y| {
        if x>=384 && y>=127 {return [184,53,137,111];}
        let gray = if (x / 3 + y / 2) % 2 == 0 { 126 } else { 130 };
        [gray, gray, gray, if (x / 13 + y / 7) % 2 == 0 { 37 } else { 193 }]
    }))).map(|source|layer_core::authored::PaintBase::new(source.into()));
    let owner = doc.scene().order()[0];
    let filter = effect(&mut doc, name);
    doc.artwork.occurrences.get_mut(filter).unwrap().attachment = Attachment::Effect;
    insert_occurrence(&mut doc, filter, 0);
    (doc, owner, filter)
}

#[test]
fn cells_a_frame_composes_leave_their_refinement_units_to_refinement_and_settle_exact() {
    let (doc, _, _) = native_pointwise_document("threshold");
    let mut frame = FramePacket { composite_all: false, ..packet(doc.scene(), doc.composition().size) };
    frame.view.width_px = doc.composition().size[0]; frame.view.height_px = doc.composition().size[1];
    frame.view.document_to_surface = [1., 0., 0., 1., 0., 0.];
    let mut exact = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    exact.test.reference = true;
    submit_published(&mut exact, frame);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    r.background_ready = Arc::new(std::sync::atomic::AtomicBool::new(false));
    r.background_refinement = true;
    submit_published(&mut r, frame);
    r.background_ready.store(true, std::sync::atomic::Ordering::Release);
    r.background_refinement = false;
    assert_eq!(r.scale_display.as_ref().unwrap().plan.level, 0);
    let cache=r.scale_display.as_ref().unwrap();
    let keys=pages::coordinates(cache.plan.bounds,0).map(|coordinate|cache.refinement_interest(0,pages::bounds(coordinate,0,cache.plan.extent)).key).collect::<Vec<_>>();
    assert!(keys.len()>1);
    assert!(keys.iter().all(|key|cache.shows_reduced(key.plan().bounds)));
    evict_composite_pages(cache,&[cache.plan.bounds]);
    assert!(keys.iter().all(|key|!cache.awaits_compose(key.plan().bounds) && cache.pages.lock().unwrap().get(key,key.plan().bounds,pages::Accuracy::Exact,0,Class::Refinement).is_none()));
    crate::test_support::complete(&r);
    let mut scene = r.scene.take().unwrap();
    let mut encoder = submission::CommandEncoder::new(&r.device, &Default::default());
    let mut budget = crate::test_support::work(false); let capacity = budget.capacity(); budget.spend(capacity);
    scene.refine_display(&mut r, frame, &mut encoder, &mut budget).unwrap();
    drop(budget);
    r.uploads.finish(&encoder); encoder.submit(&r.queue); r.scene = Some(scene);
    assert!(r.scale_display.as_ref().unwrap().streamed_interests(frame.view).any(|interest|keys.contains(&interest.key)), "refinement leaves the independently owed level-zero unit in flight");
    assert_settled(&mut r, frame, &pixels(&exact, crate::test_support::document_texture(&exact)));
}

#[test]
fn native_level_pointwise_writes_branch_without_materialization_and_initializes_partial_pages() {
    fn effect_node(node: &graph::Node) -> graph::Node {
        match node.as_ref() {
            graph::Expression::Effect { .. } => node.clone(),
            graph::Expression::Opacity { input, .. } => effect_node(input),
            graph::Expression::Combine { front, .. } => effect_node(front),
            _ => panic!("fixture needs an effect node"),
        }
    }
    let extent = [517, 259];
    for name in ["threshold", "brightness_to_opacity"] { for blend in layer_core::BlendSpace::ALL {
        let mut doc = document_at(extent);
        paint_mut(&mut doc, 0).base = (Some(rgba8_source(extent, |x, y|
            [(x * 17) as u8, (y * 23) as u8, 129, 37 + (x % 193) as u8]))).map(|source|layer_core::authored::PaintBase::new(source.into()));
        let filter = effect(&mut doc, name);
        doc.artwork.occurrences.get_mut(filter).unwrap().attachment = Attachment::Effect;
        insert_occurrence(&mut doc, filter, 0);
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut frame = packet(doc.scene(), extent); frame.blend_space = blend;
        crate::test_support::submit_ready(&mut r, frame).unwrap(); r.wait_idle().unwrap();
        let mut scene = r.scene.take().unwrap(); let mut cache = r.scale_display.take().unwrap();
        assert_eq!(cache.plan.level, 0); assert!(cache.evaluation == Evaluation::Display);
        let node = effect_node(cache.graph.root.as_ref().unwrap());
        let plan = input_plan(cache.plan, frame.scene,Some(cache.graph.objects()));
        let destination = Image::new(&r, plan, "native branch direct write oracle");
        let reference = Image::new(&r, plan, "native branch full reference");
        let mut encoder = submission::CommandEncoder::new(&r.device, &Default::default());
        crate::test_support::query_ready(&mut r, &mut encoder, |r, encoder|
            scene.capture_region(r, frame, &reference.texture, plan.bounds, scene::Output::EffectComposite(filter), encoder));
        r.uploads.finish(&encoder); encoder.submit(&r.queue);
        let expected = pixels(&r, &reference.texture);
        for region in [PixelRect::new(11, 17, 29, 37), PixelRect::new(13, 19, 517, 258)] {
            let mut encoder = submission::CommandEncoder::new(&r.device, &Default::default());
            let mut unit=Unit::default();
            scene.used.iter_mut().for_each(super::scratch::Usage::reset);
            let target=Target { view: destination.view.clone(), slot: None, plan };
            let held=scene.scale_pages.lock().unwrap().expected().cloned().unwrap();
            let mut accepted=cache.declare_unit(&mut scene,&mut r,frame,held,region,plan,true,false,0,crate::residency::Class::Visible,&mut encoder,
                |evaluator|evaluator.evaluate_uncached(&node,Some(target.clone())).map(drop)).unwrap().accept_query(&mut r,Some(&scene),crate::residency::Class::Visible,crate::frame_demand::Allowance::Fresh).unwrap();
            let mut evaluator = Evaluator {class:crate::residency::Class::Visible, accepted:&mut accepted, cache: &mut cache, scene: &mut scene, packet: frame,
                r: &mut r, encoder: &mut encoder, region: region.into(), declared: region.into(), input: plan, tiled: true, unit: &mut unit, previous_motion:None,retained:0, approximate:false,preview:false };
            let output = evaluator.evaluate_uncached(&node, Some(Target { view: destination.view.clone(), slot: None, plan })).unwrap();
            assert_eq!(output.view(), Some(&destination.view));
            let initialized = paint_transform::aligned(region, PAGE_SIZE, extent).intersect(plan.bounds);
            assert_eq!(scene.jobs.iter().filter(|job|matches!(job,Job::Effect {..})).count(),page_coordinates(initialized).count(),"native branch stages one effect job per covered page");
            assert!(scene.jobs.iter().all(|job|matches!(job,Job::Effect {target,..} if *target==destination.view)),"native page jobs must write the supplied destination without intermediate composition");
            assert_eq!(encoder.pass_count(),0,"effects encode only when the unit commits");
            scene.encode_jobs(&mut r,&mut encoder).unwrap();
            assert_eq!(encoder.pass_count(), 1, "one native pointwise pass must write the branch directly");
            r.uploads.finish(&encoder); encoder.submit(&r.queue);
            let actual = pixels(&r, &destination.texture);
            for y in initialized.min_y()..initialized.max_y() { for x in initialized.min_x()..initialized.max_x() {
                let i = ((y - plan.bounds.min_y()) * plan.size[0] + x - plan.bounds.min_x()) as usize;
                assert_eq!(actual[i].map(f32::to_bits), expected[i].map(f32::to_bits),
                    "{name} {blend:?} region={region:?} at [{x},{y}]: native page must initialize completely");
            }}
            let cells = r.changed_cells.as_ref().unwrap(); assert_eq!(cells.storage_bytes(), cells.disabled.size());
        }
        r.scene = Some(scene); r.scale_display = Some(cache);
    }}
}

#[test]
fn native_level_pointwise_chains_and_fusion_boundaries_match_full_native_windows() {
    let extent = [1027, 515];
    for blend in layer_core::BlendSpace::ALL {
        let mut doc = document_at(extent);
        paint_mut(&mut doc, 0).base = (Some(rgba8_source(extent, |x, y|
            [(x * 17) as u8, (y * 23) as u8, 129, 37 + (x % 193) as u8]))).map(|source|layer_core::authored::PaintBase::new(source.into()));
        let owner = doc.scene().order()[0]; let target = doc.scene().source_target(owner).unwrap();
        let first = effect(&mut doc, "brightness_to_opacity");
        doc.artwork.occurrences.get_mut(first).unwrap().attachment = Attachment::Effect;
        insert_occurrence(&mut doc, first, 0);
        let last = effect(&mut doc, "threshold");
        doc.artwork.occurrences.get_mut(last).unwrap().attachment = Attachment::Effect;
        insert_occurrence(&mut doc, last, 0);
        let photo = paint_occurrence(&mut doc, "photo", Some(rgba8_source(extent, |x, y| [(x * 29) as u8, (y * 31) as u8, 173, 255])));
        insert_occurrence(&mut doc, photo, 3);
        let mut incremental = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut exact = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap(); exact.test.reference = true;
        for state in 0..3 {
            if state == 1 {
                coverage_mask(&mut doc, last, [17, -9], Some(layer_core::Selection::polygon(vec![
                    layer_core::Point { x: 269., y: 77. }, layer_core::Point { x: 991., y: 101. },
                    layer_core::Point { x: 511., y: 501. },
                ]).unwrap()));
                doc.artwork.occurrences.get_mut(owner).unwrap().opacity = 0.73;
            }
            if state == 2 { effect_program_mut(&mut doc, last).id = "custom_native_threshold".into(); }
            let mut frame = packet(doc.scene(), extent); frame.blend_space = blend; frame.composite_all = false;
            frame.view.width_px = 63; frame.view.height_px = 57;
            frame.view.document_to_surface = [1., 0., 0., 1., -769.25, -313.75];
            submit_published(&mut incremental, frame); submit_published(&mut exact, frame);
            let plan = incremental.scale_display.as_ref().unwrap().plan;
            assert_eq!(plan.level, 0); assert!(plan.bounds.min_x() > 0);
            let reference = pixels(&exact, crate::test_support::document_texture(&exact));
            assert!(quality(&display_pixels(&incremental), &reference, plan, incremental.scale_display.as_ref().unwrap().texture().format())[2] < 2e-5, "{blend:?} state={state}");
            let mut dab = crate::tests::test_dab([771.5, 317.5], [0.2, 0.1, 0.3, 0.25], 1.); dab.radii = [13.25, 11.75];
            let batch = dab_batch(target, crate::layer_tests::preset_style(DefaultBrushPreset::GPen), dab.bounds());
            let edited = FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), ..frame };
            let work = incremental.metrics.composited_pixels;
            submit_published(&mut incremental, edited); submit_published(&mut exact, edited);
            let reference = pixels(&exact, crate::test_support::document_texture(&exact));
            assert!(quality(&display_pixels(&incremental), &reference, plan, incremental.scale_display.as_ref().unwrap().texture().format())[2] < 2e-5, "{blend:?} state={state} partial update");
            assert!(incremental.metrics.composited_pixels - work < plan.bounds.area(), "partial update stays bounded");
            assert_presentation_mip(&incremental);
        }
    }
}


#[test]
fn native_pointwise_captures_reuse_source_bindings_across_strips() {
    let extent = [1291, 769];
    let mut doc = document_at(extent);
    paint_mut(&mut doc, 0).base = (Some(rgba8_source(extent, |x, y| [x as u8, y as u8, 70, 193]))).map(|source|layer_core::authored::PaintBase::new(source.into()));
    let filter = effect(&mut doc, "threshold");
    insert_occurrence(&mut doc, filter, 0);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut frame = packet(doc.scene(), extent);
    frame.view.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
    crate::test_support::submit_settled(&mut r, frame);
    let expected = display_pixels(&r);
    let target = doc.scene().order().iter().find_map(|handle| doc.scene().source_target(*handle)).unwrap();
    let mut dab = crate::tests::test_dab([extent[0] as f32 / 2., extent[1] as f32 / 2.], [0.; 4], 1.); dab.radii = [extent[0] as f32; 2];
    let held = layer_render::DabBatch { stroke_start: true, ..dab_batch(target, crate::tests::unfed_erase_style(), dab.bounds()) };
    let mut frames = Vec::new();
    for _ in 0..8 {
        crate::test_support::submit_ready(&mut r, FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&held), composite_all: false, ..frame }).unwrap();
        frames.push(r.scene.as_ref().unwrap().source_bindings.entries.clone());
        r.wait_idle().unwrap();
    }
    let ended = layer_render::DabBatch { stroke_end: true, ..held };
    crate::test_support::submit_published(&mut r, FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&ended), composite_all: false, ..frame });
    crate::test_support::submit_settled(&mut r, frame);
    #[expect(clippy::mutable_key_type,reason="Texture view keys use stable resource identities")]
    let sources = frames.iter().flat_map(|entries| entries.keys().flat_map(|(_, views)| views.iter().cloned())).collect::<std::collections::HashSet<_>>();
    #[expect(clippy::mutable_key_type,reason="Bind group keys use stable resource identities")]
    let created = frames.iter().flat_map(|entries| entries.values().map(|(_, binding)| binding.clone())).collect::<std::collections::HashSet<_>>();
    let reused = frames.windows(2).map(|pair| pair[0].iter().filter(|(key, (_, binding))| pair[1].get(*key).is_some_and(|(_, next)| next == binding)).count()).sum::<usize>();
    assert!(!created.is_empty() && created.len() <= sources.len(), "the streamed captures bind each source set once: {} bindings over {} sources", created.len(), sources.len());
    assert!(reused >= 1, "live captures reuse a source binding across frames");
    assert_eq!(display_pixels(&r), expected);
}

#[test]
fn attached_pointwise_alpha_filters_update_only_changed_contact_regions() {
    let extent = [2048; 2];
    for name in ["threshold", "brightness_to_opacity"] {
        let mut doc = document_at(extent);
        let paint = source_at(&doc, 0);
        let filter = effect(&mut doc, name);
        if name == "threshold" {
            set_effect_value(&mut doc, filter, "colors", EffectValue::Choice(1));
            set_effect_value(&mut doc, filter, "transparency", EffectValue::Choice(1));
        }
        doc.artwork.occurrences.get_mut(filter).unwrap().attachment = Attachment::Effect;
        insert_occurrence(&mut doc, filter, 0);
        let dabs = [[128., 128.], [1664., 1664.]].map(|position| crate::tests::test_dab(position, [0.1, 0.1, 0.1, 0.6], 0.8));
        let mut batch = dab_batch(paint, crate::layer_tests::preset_style(DefaultBrushPreset::GPen), dabs[0].bounds().union(dabs[1].bounds()));
        batch.dab_count = dabs.len() as u32;
        for level in [0, 2] {
            let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
            let scale = 1. / (1 << level) as f32;
            let mut frame = packet(doc.scene(), extent);
            frame.composite_all = false;
            frame.view.document_to_surface = [scale, 0., 0., scale, 0., 0.];
            let deadline = std::time::Instant::now() + READBACK_TIMEOUT;
            crate::test_support::submit_ready(&mut r, frame).unwrap();
            while crate::scene::scale::tests::publication_pending(&r) {
                assert!(std::time::Instant::now() < deadline, "cold composition must publish");
                r.wait_idle().unwrap();
                crate::test_support::submit_ready(&mut r, frame).unwrap();
            }
            let plan = r.scale_display.as_ref().unwrap().plan;
            assert_eq!(r.metrics.composited_pixels, plan.size.into_iter().map(u64::from).product::<u64>(), "cold output must initialize every pixel once");
            assert_eq!(r.scale_display.as_ref().unwrap().preview_level(&r, frame, paint,false), 0);
            if level > 0 { assert!(source_levels(r.scale_display.as_ref().unwrap(),paint).is_empty()); }
            let work = r.metrics.composited_pixels;
            let mut composed = Vec::new();
            crate::test_support::submit_published_observing(&mut r, FramePacket { dabs: &dabs, dab_batches: std::slice::from_ref(&batch), ..frame }, |r| {
                composed.extend(r.metrics.frame_composited_pages.iter().copied());
            });
            let work = r.metrics.composited_pixels - work;
            assert!(work > 0 && work <= 2 * u64::from(PAGE_SIZE).pow(2), "{name} level {level}: warm contacts must touch only the two changed cells, got {work}");
            let mut cells: Vec<_> = composed.iter().map(|&(page_level, coordinate)| (page_level, coordinate.map(|v| v >> page_level))).collect();
            cells.sort_unstable(); cells.dedup();
            assert_eq!(cells, vec![(level, [0, 0]), (level, [6 >> level, 6 >> level])], "separated contacts must preserve untouched page islands");
            assert_eq!(r.scene.as_ref().unwrap().images.storage_bytes(), 0, "{name} must not allocate full-image stages");
            let incremental = display_pixels(&r);
            r.scale_display = None;
            submit_published(&mut r, FramePacket { composite_all: true, ..frame });
            assert_eq!(display_pixels(&r), incremental, "{name} incremental alpha matches a complete rebuild");
        }
    }
}

fn checkered_pointwise_document(extent: [u32; 2], name: &str) -> (Document, SourceTarget) {
    let mut doc = document_at(extent);
    paint_mut(&mut doc, 0).base = (Some(rgba8_source(extent, |x, y| {
        let gray = if (x / 3 + y / 2) % 2 == 0 { 126 } else { 130 };
        [gray, gray, gray, if (x / 13 + y / 7) % 2 == 0 { 37 } else { 193 }]
    }))).map(|source|layer_core::authored::PaintBase::new(source.into()));
    let paint = source_at(&doc, 0);
    let filter = effect(&mut doc, name);
    if name == "threshold" {
        set_effect_value(&mut doc, filter, "colors", EffectValue::Choice(1));
        set_effect_value(&mut doc, filter, "transparency", EffectValue::Choice(1));
        set_effect_value(&mut doc, filter, "alpha_threshold", EffectValue::Number(37.));
    }
    doc.artwork.occurrences.get_mut(filter).unwrap().attachment = Attachment::Effect;
    insert_occurrence(&mut doc, filter, 0);
    (doc, paint)
}

#[test]
fn native_pointwise_warm_prediction_replacement_and_removal_match_full_rebuilds() {
    let extent = [517, 259];
    for name in ["threshold", "brightness_to_opacity"] { for blend in layer_core::BlendSpace::ALL { for level in [0, 2] {
        let (doc, paint) = checkered_pointwise_document(extent, name);
        let mut incremental = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut rebuilt = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut frame = packet(doc.scene(), extent);
        frame.composite_all = false; frame.blend_space = blend;
        let scale = 1. / (1 << level) as f32;
        frame.view.document_to_surface = [scale, 0., 0., scale, 0., 0.];
        submit_published(&mut incremental, frame); submit_published(&mut rebuilt, frame);
        for r in [&incremental, &rebuilt] {
            pollster::block_on(r.compilation.prepare_all(r.scene_pipelines.for_scene(r, doc.scene(), &[]))).unwrap();
        }
        for r in [&mut incremental, &mut rebuilt] {crate::test_support::prepare_scene_effects(r,frame);}
        let original = display_pixels(&incremental);
        for position in [[125.5, 126.5], [389.5, 126.5], [513.5, 255.5]] {
            let mut dab = crate::tests::test_dab(position, [0.2, 0.1, 0.3, 0.25], 1.);
            dab.radii = [13.25, 11.75];
            let mut preview = dab_batch(paint, crate::layer_tests::preset_style(DefaultBrushPreset::GPen), dab.bounds());
            preview.style.blend_space = blend; preview.kind = DabBatchKind::Preview; preview.stroke_end = false;
            let prediction = FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&preview), ..frame };
            let work = incremental.metrics.composited_pixels;
            let old_contacts = incremental.preview_layers.get(&paint).map(|layer| layer.footprint.clone()).unwrap_or_default();
            crate::test_support::submit_ready(&mut incremental, prediction).unwrap();
            crate::test_support::submit_ready(&mut rebuilt, FramePacket { composite_all: true, ..prediction }).unwrap();
            let work = incremental.metrics.composited_pixels - work;
            let actual = display_pixels(&incremental); let expected = display_pixels(&rebuilt);
            let difference = actual.iter().zip(&expected).enumerate().max_by(|(_, (a, b)), (_, (c, d))| {
                let error = |a: &[f32; 4], b: &[f32; 4]| a.iter().zip(b).map(|(a, b)| (a - b).abs()).fold(0., f32::max);
                error(a, b).total_cmp(&error(c, d))
            });
            assert!(crate::test_support::max_error(&actual, &expected) < 2e-5,
                "{name} {blend:?} replacement at {position:?} must restore the previous prediction: {difference:?}, plans {:?}/{:?}, preview levels {}/{}, work {work}", incremental.scale_display.as_ref().unwrap().plan, rebuilt.scale_display.as_ref().unwrap().plan, incremental.preview_level, rebuilt.preview_level);
            let current_contacts = incremental.preview_layers.get(&paint).map(|layer| layer.footprint.clone()).unwrap_or_default();
            let cells = old_contacts.union(&current_contacts).count() as u64;
            assert!(work > 0 && work <= cells * u64::from(PAGE_SIZE).pow(2), "{name} {blend:?} at {position:?}: warm prediction work={work} for {cells} cells");
            for &coordinate in old_contacts.symmetric_difference(&current_contacts) {
                assert!(incremental.changed_cells.as_ref().unwrap().reusable(paint,coordinate).is_none(),
                    "{name} {blend:?}: cold/removed prediction page {coordinate:?} must force full native-effect evaluation");
            }
            assert_presentation_mip(&incremental);
        }
        let work = incremental.metrics.composited_pixels;
        let old_contacts = incremental.preview_layers.get(&paint).map(|layer| layer.footprint.clone()).unwrap_or_default();
        crate::test_support::submit_ready(&mut incremental, frame).unwrap();
        assert!(incremental.metrics.composited_pixels - work <= old_contacts.len() as u64 * u64::from(PAGE_SIZE).pow(2));
        let removed = display_pixels(&incremental);
        let differing = removed.iter().zip(&original).filter(|(a, b)| a != b).count();
        let first = removed.iter().zip(&original).position(|(a, b)| a != b).map(|i| {
            let width = incremental.scale_display.as_ref().unwrap().plan.size[0] as usize;
            [i % width, i / width]
        });
        assert_eq!(differing, 0, "{name} {blend:?}: removing prediction restores native pixels immediately, first difference={first:?}");
        for coordinate in old_contacts {
            assert!(incremental.changed_cells.as_ref().unwrap().reusable(paint,coordinate).is_none(),
                "{name} {blend:?}: removed prediction page {coordinate:?} must force full native-effect evaluation");
        }
        assert_presentation_mip(&incremental);
    }}}
}

#[test]
fn native_pointwise_reuse_reevaluates_cells_painted_while_their_output_waited() {
    let extent = [2048, 1024];
    for name in ["threshold", "brightness_to_opacity"] {
        let (doc, paint) = checkered_pointwise_document(extent, name);
        let mut frame = packet(doc.scene(), extent);
        frame.composite_all = false;
        frame.view = layer_render::ViewState { width_px: 256, height_px: 256, document_to_surface: [0.25, 0., 0., 0.25, 0., 0.] };
        let mut incremental = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut rebuilt = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        for r in [&mut incremental, &mut rebuilt] { crate::test_support::submit_settled(r, frame); }
        assert_eq!(incremental.scale_display.as_ref().unwrap().plan.bounds, PixelRect::full(extent));
        let dabs = |positions: &[[f32; 2]]| positions.iter().map(|&position| {
            let mut dab = crate::tests::test_dab(position, [0.9, 0.1, 0.3, 1.], 1.);
            dab.radii = [13.25, 11.75];
            dab
        }).collect::<Vec<_>>();
        let stroke = |dabs: &[Dab]| DabBatch { dab_count: dabs.len() as u32,
            ..dab_batch(paint, crate::layer_tests::preset_style(DefaultBrushPreset::GPen), dabs.iter().skip(1).fold(dabs[0].bounds(), |bounds, dab| bounds.union(dab.bounds()))) };
        let deferred = dabs(&[[500.5, 500.5], [1100.5, 100.5]]);
        let deferred_batch = stroke(&deferred);
        let deferred_frame = FramePacket { dabs: &deferred, dab_batches: std::slice::from_ref(&deferred_batch), ..frame };
        let before = display_pixels(&incremental);
        crate::test_support::with_pace([0, crate::frame_pace::IDLE_TAPS], || crate::test_support::submit_ready(&mut incremental, deferred_frame)).unwrap();
        crate::test_support::submit_settled(&mut rebuilt, FramePacket { composite_all: true, ..deferred_frame });
        let width = incremental.scale_display.as_ref().unwrap().plan.size[0] as usize;
        let painted = |pixels: &[[f32; 4]], [x, y]: [usize; 2]| (0..5).flat_map(|dy| (0..5).map(move |dx| pixels[(y / 4 + dy - 2) * width + x / 4 + dx - 2])).collect::<Vec<_>>();
        assert_eq!(painted(&display_pixels(&incremental), [1100, 100]), painted(&before, [1100, 100]), "{name}: the off-view cell waits through the paced stroke");
        assert_ne!(painted(&display_pixels(&rebuilt), [1100, 100]), painted(&before, [1100, 100]), "{name}: the stroke changes the effect output");
        let later = dabs(&[[1200.5, 200.5]]);
        let later_batch = stroke(&later);
        let whole = layer_render::ViewState { width_px: 512, height_px: 256, ..frame.view };
        let later_frame = FramePacket { dabs: &later, dab_batches: std::slice::from_ref(&later_batch), view: whole, ..frame };
        crate::test_support::submit_ready(&mut incremental, later_frame).unwrap();
        crate::test_support::submit_settled(&mut rebuilt, FramePacket { composite_all: true, ..later_frame });
        let (actual, expected) = (display_pixels(&incremental), display_pixels(&rebuilt));
        for point in [[1100, 100], [1200, 200], [500, 500]] {
            assert!(crate::test_support::max_error(&painted(&actual, point), &painted(&expected, point)) < 2e-5,
                "{name}: the frame that brings the waiting cell into view shows its reduced effect at {point:?} like a full reduction");
        }
    }
}

#[test]
fn native_pointwise_prediction_keeps_native_source_detail_and_retires_without_authored_changes() {
    let extent=[517,259];
    for name in ["threshold","brightness_to_opacity"] {for blend in layer_core::BlendSpace::ALL {
        let mut doc=document_at(extent);
        paint_mut(&mut doc,0).base = (Some(rgba8_source(extent,|x,y| {
            let gray=if (x/3+y/2)%2==0 {126} else {130};
            [gray,gray,gray,if (x/13+y/7)%2==0 {37} else {193}]
        }))).map(|source|layer_core::authored::PaintBase::new(source.into()));
        let paint=source_at(&doc,0);
        let filter=effect(&mut doc,name);
        if name=="threshold" {set_effect_value(&mut doc,filter,"transparency",EffectValue::Choice(1));set_effect_value(&mut doc,filter,"alpha_threshold",EffectValue::Number(37.));}
        doc.artwork.occurrences.get_mut(filter).unwrap().attachment=Attachment::Effect;
        insert_occurrence(&mut doc,filter,0);
        let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut exact=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();exact.test.reference=true;
        let mut frame=packet(doc.scene(),extent);frame.blend_space=blend;
        frame.view.document_to_surface=[0.25,0.,0.,0.25,0.,0.];
        submit_published(&mut r, frame);submit_published(&mut exact, frame);
        let initial=pixels(&exact,crate::test_support::document_texture(&exact));
        let gray=layer_core::color::RgbSpace::Srgb.decode(0.5) as f32;
        let mut dab=crate::tests::test_dab([193.,127.],[gray,gray,gray,0.25],1.);dab.radii=[90.;2];
        let mut preview=dab_batch(paint,crate::layer_tests::preset_style(DefaultBrushPreset::GPen),dab.bounds());
        preview.style.blend_space=blend;
        preview.kind=DabBatchKind::Preview;preview.stroke_end=false;
        crate::test_support::submit_published(&mut r, FramePacket {composite_all:false,dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&preview),..frame});
        assert!(r.preview_contribution && r.preview_level>0);
        let committed=dab_batch(paint,preview.style.clone(),preview.damage);
        crate::test_support::submit_published(&mut exact, FramePacket {composite_all:false,dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&committed),..frame});
        let expected=pixels(&exact,crate::test_support::document_texture(&exact));
        let plan=r.scale_display.as_ref().unwrap().plan;
        let actual=display_pixels(&r);
        let error=quality(&actual,&expected,plan, r.scale_display.as_ref().unwrap().texture().format());
        assert!(error[0]<0.005 && error[1]<0.03,"{name} {blend:?}: {error:?}");
        let side=1<<plan.level;
        for y in 23..40 {for x in 40..55 {
            let mut average=[0.;4];
            for yy in y*side..(y+1)*side {for xx in x*side..(x+1)*side {
                for c in 0..4 {average[c]+=expected[(yy*extent[0]+xx) as usize][c]/(side*side) as f32;}
            }}
            let a=actual[(y*plan.size[0]+x) as usize];
            assert!(a.into_iter().zip(average).all(|(a,b)|(a-b).abs()<2e-5),"{name} {blend:?} body at {x},{y}: {a:?} vs {average:?}");
        }}
        let captured=r.readback_srgb_rgba8().unwrap();
        let expected=exact.readback_srgb_rgba8().unwrap();
        let difference=captured.iter().zip(&expected).enumerate().find(|(_, (a,b))|a!=b);
        assert!(difference.is_none(),"{name} {blend:?}: exact prediction query differs at {difference:?}");
        crate::test_support::submit_published(&mut r, FramePacket {composite_all:false,..frame});
        assert_settled(&mut r,frame,&initial);
    }}
}

#[test]
fn attached_finite_support_preserves_two_distant_contact_pages() {
    let extent = [2048; 2];
    let mut doc = document_at(extent);
    let paint = source_at(&doc, 0);
    let blur = effect(&mut doc, "gaussian_blur");
    set_effect_value(&mut doc, blur, "sigma", EffectValue::Number(2.));
    let program = effect_program_mut(&mut doc, blur);
    let count = program.passes.len() as u32;
    assert_eq!(16 % count, 0);
    for pass in Arc::make_mut(&mut program.passes) {
        pass.sampling = layer_core::EffectSampling::Neighborhood { radius: 16 / count };
    }
    doc.artwork.occurrences.get_mut(blur).unwrap().attachment = Attachment::Effect;
    insert_occurrence(&mut doc, blur, 0);
    assert_eq!(crate::effects::damage_radius(doc.scene().effect(blur).unwrap(), 0), Some(16));
    let dabs = [[128., 128.], [1664., 1664.]].map(|position| crate::tests::test_dab(position, [0.9, 0.1, 0.3, 1.], 0.8));
    let mut batch = dab_batch(paint, crate::layer_tests::preset_style(DefaultBrushPreset::GPen), dabs[0].bounds().union(dabs[1].bounds()));
    batch.dab_count = dabs.len() as u32;
    for level in [0, 2] {
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let scale = 1. / (1 << level) as f32;
        let mut frame = packet(doc.scene(), extent);
        frame.composite_all = false;
        frame.view.width_px = extent[0]; frame.view.height_px = extent[1];
        frame.view.document_to_surface = [scale, 0., 0., scale, 0., 0.];
        crate::test_support::submit_settled(&mut r, frame);
        crate::test_support::submit_ready(&mut r, FramePacket { dabs: &dabs, dab_batches: std::slice::from_ref(&batch), ..frame }).unwrap();
        assert_only_readers_composed(&r.metrics.frame_composited_pages, [[0, 0], [6, 6]], 16, extent);
        let incremental = display_pixels(&r);
        r.scale_display = None;
        crate::test_support::submit_ready(&mut r, FramePacket { composite_all: true, ..frame }).unwrap();
        assert_eq!(display_pixels(&r), incremental, "sparse spatial output matches a full rebuild at level {level}");
    }
}

#[test]
fn finite_radius_default_tablet_view_admits_reduced_composition_with_reserved_scratch() {
    let mut doc = document_at([6000, 4000]);
    let ink=paint_occurrence(&mut doc,"empty ink",None);insert_occurrence(&mut doc,ink,0);
    let blur = effect(&mut doc,"gaussian_blur");
    set_effect_value(&mut doc,blur,"sigma", EffectValue::Number(3.));
    insert_occurrence(&mut doc,blur,0);
    assert_eq!(doc.scene().order().len(), 3);
    let mut r = crate::memory::memory_tests::legacy_scene_renderer(doc.composition().color);
    let mut frame = packet(doc.scene(), doc.composition().size);
    frame.view.width_px = 2200;
    frame.view.height_px = 1440;
    frame.view.document_to_surface = [0.5, 0., 0., 0.5, -341., -207.];
    crate::memory::memory_tests::legacy_scene_frame(&mut r, frame);
    let request = request(&r, frame).unwrap();
    assert!(request.evaluation == Evaluation::Display);
    assert_eq!(request.plan.level, 1);
    crate::test_support::submit_ready(&mut r, frame).unwrap();
    assert!(r.scale_display.as_ref().unwrap().evaluation == Evaluation::Display);
    assert_spatial_storage_accounted(&r);
}

#[test]
fn global_filter_keeps_its_scale_cache_across_consecutive_frames() {
    let extent=[6000,4000];
    let mut doc=document_at(extent);
    let mut adjustment=EffectInstance::new(crate::tests::fixture("exposure").program());
    adjustment.set("exposure",EffectValue::Number(0.25)).unwrap();
    let program=Arc::make_mut(&mut adjustment.program);
    program.resolution=EffectResolution::Native;
    program.passes=vec![layer_core::EffectPass {entry:program.entry.clone(),sampling:layer_core::EffectSampling::Document}].into();
    let filter=effect_occurrence(&mut doc,adjustment,"global exposure");
    insert_occurrence(&mut doc,filter,0);
    assert!(scene::stack::support(doc.scene(),0).is_none());
    assert!(Scene::capture_image_bound(doc.scene(),PixelRect::full(extent))>crate::memory::CACHE_BYTES);
    let budget=layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts {
        host_default_bytes:Some(1<<40),override_bytes:Some(1<<40),..Default::default()
    });
    let mut r=crate::memory::memory_tests::renderer_in_budget(doc.composition().color,
        layer_core::DeviceMemoryFacts {budget_bytes:Some(1<<40),..Default::default()},budget).unwrap();
    let mut frame=packet(doc.scene(),extent);
    frame.composite_all=false;
    frame.view=crate::test_support::view([1500,1000]);
    frame.view.document_to_surface=[0.25,0.,0.,0.25,0.,0.];
    crate::test_support::submit_settled(&mut r,frame);
    let cache=r.scale_display.as_ref().unwrap();
    assert!(cache.retained_ready());
    let shown=cache.texture().clone();
    assert!(matches!(Scene::window_plan(doc.scene(),extent,
        r.image_pixel_budget(cache.pages.lock().unwrap().bytes()),
        r.device.limits().max_texture_dimension_2d,r.scene.as_deref()),Ok(None)));
    let geometry=cache.geometry.clone();
    let work=r.metrics.composited_pixels;
    let source_work=r.source_cache_work();
    for _ in 0..2 {
        crate::test_support::submit_ready(&mut r,frame).unwrap();
        let cache=r.scale_display.as_ref().unwrap();
        assert_eq!(cache.geometry,geometry);
        assert_eq!(*cache.texture(),shown);
        assert_eq!(r.metrics.composited_pixels,work);
        assert_eq!(r.source_cache_work(),source_work);
        let display=display_pixels(&r);
        assert!(!display.is_empty());
        assert!(display.iter().any(|pixel|pixel[3]>0.99));
    }
}

#[test]
fn a_filtered_drawing_beyond_the_display_budget_renders_and_settles_at_a_coarser_level() {
    let extent = [9504, 6336];
    let mut doc = Document::new(PortableId::random(), extent[0], extent[1], layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
    let blur = effect(&mut doc, "gaussian_blur");
    set_effect_value(&mut doc, blur, "sigma", EffectValue::Number(3.));
    insert_occurrence(&mut doc, blur, 0);
    let mut r = crate::memory::memory_tests::renderer(doc.composition().color,
        layer_core::DeviceMemoryFacts { budget_bytes: Some(512 << 20), ..Default::default() }).unwrap();
    let mut frame = packet(doc.scene(), extent);
    let size = [5132, 3421];
    [frame.view.width_px, frame.view.height_px] = size;
    frame.view.document_to_surface = [0.54, 0., 0., 0.54, 0., 0.];
    crate::memory::memory_tests::legacy_scene_frame(&mut r, frame);
    let mut ample = crate::memory::memory_tests::legacy_scene_renderer(doc.composition().color);
    crate::memory::memory_tests::legacy_scene_frame(&mut ample, frame);
    assert_eq!(request(&ample, frame).unwrap().plan.level, 0);
    let chosen = request(&r, frame).unwrap();
    assert!(chosen.plan.level >= 1);
    submit_published(&mut r, frame);
    assert_eq!(r.scale_display.as_ref().unwrap().plan.level, chosen.plan.level);
    let revision = r.artwork_revision;
    let idle = FramePacket { composite_all: false, reset_layers: false, ..frame };
    let pages = page_coordinates(PixelRect::full(extent)).count();
    for step in 0..=pages {
        if r.next_frame()!=layer_render::FrameDemand::Work { break; }
        assert!(step < pages, "coarser display did not settle within one visit per native page");
        r.wait_idle().unwrap();
        crate::test_support::submit_ready(&mut r, idle).unwrap();
        assert_eq!(r.artwork_revision, revision);
    }
    assert!(r.next_frame()!=layer_render::FrameDemand::Work);
    let source_plan = r.scale_display.as_ref().unwrap().plan;
    let source = display_pixels(&r);
    assert_eq!(source.len(), source_plan.size[0] as usize * source_plan.size[1] as usize);
    assert!(source.iter().flatten().all(|value| value.is_finite()));
    drop(source);
    let (texture, target) = create_target(&r.device, size, wgpu::TextureFormat::Rgba8UnormSrgb, "coarser budget frame");
    let mut presenter = ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb).unwrap();
    pollster::block_on(presenter.prepare(&r)).unwrap();
    presenter.present(&r, &target, frame.view, [1., 0., 1., 1.]).unwrap();
    let shown = crate::layer_tests::page_bytes(&r, &texture);
    assert_eq!(shown.len(), size.iter().map(|side| *side as usize).product::<usize>() * 4);
    assert!(shown.as_chunks::<4>().0.iter().all(|pixel| *pixel == [255; 4]), "the complete view shows the opaque white field through the blur, not the magenta surround");
    let composed = r.metrics.composited_pixels;
    crate::test_support::submit_ready(&mut r, idle).unwrap();
    assert_eq!(r.metrics.composited_pixels, composed);
    assert!(r.next_frame()!=layer_render::FrameDemand::Work);
}

#[test]
fn reduced_output_windows_keep_global_dependencies_in_the_input_plan() {
    let mut doc = document_at([65, 33]);
    let paint = primary_paint(&doc);
    blur_chain(&mut doc);
    let mut r = crate::memory::memory_tests::legacy_scene_renderer(doc.composition().color);
    for extent in [[6000, 4000], [9504, 6336]] {
        composition_mut(&mut doc).size=extent;
        doc.artwork.paint.get_mut(paint).unwrap().domain=extent;
        let mut frame = packet(doc.scene(), extent);
        frame.view.width_px = 960;
        frame.view.height_px = 640;
        frame.view.document_to_surface = [0.5, 0., 0., 0.5, -1200., -800.];
        let plan = view_plan(frame, 1).unwrap();
        assert!(plan.bounds.area() < PixelRect::full(extent).area() / 2);
        crate::memory::memory_tests::legacy_scene_frame(&mut r, frame);
        let request = request(&r, frame).unwrap();
        assert_eq!(request.plan.level, 1);
        assert!(request.evaluation == Evaluation::Display, "{extent:?} finite-radius windows stay reduced");
        crate::test_support::submit_ready(&mut r, frame).unwrap();
        let cache = r.scale_display.as_ref().unwrap();
        assert!(cache.evaluation == Evaluation::Display);
        let bytes = resident_bytes_with_pool(cache, r.scene.as_ref().unwrap());
        assert!(bytes <= crate::memory::CACHE_BYTES, "{extent:?} resident storage={bytes}");
        assert_spatial_storage_accounted(&r);
    }
    let mut frame = packet(doc.scene(), doc.composition().size);
    frame.view.width_px = 512;
    frame.view.height_px = 384;
    frame.view.document_to_surface = [0.25, 0., 0., 0.25, -1200., -800.];
    let plan = view_plan(frame, 2).unwrap();
    assert!(plan.bounds.area() < PixelRect::full(plan.extent).area() / 2);
    let request = request(&r, frame).unwrap();
    assert_eq!(request.plan.level, 2);
    assert!(request.evaluation == Evaluation::Display);
    let view = frame.view;

    let program = effect_program_at_mut(&mut doc,0);
    program.passes = vec![layer_core::EffectPass {
        entry: program.entry.clone(), sampling: layer_core::EffectSampling::Document,
    }].into();
    let frame = FramePacket { view, ..packet(doc.scene(), doc.composition().size) };
    let global=view_plan(frame,2).unwrap();
    assert_eq!(global.bounds,plan.bounds);
    let dependency=input_plan(global,frame.scene,None);
    assert_eq!(dependency.doc_bounds.in_frame(plan.extent),PixelRect::full(plan.extent));
    assert!(dependency.doc_bounds.min.into_iter().all(|value|value>=-i64::from(PAGE_SIZE)));
    assert!(dependency.doc_bounds.max.into_iter().zip(plan.extent).all(|(value,extent)|value<=i64::from(extent.div_ceil(PAGE_SIZE)+1)*i64::from(PAGE_SIZE)));
    occurrence_mut(&mut doc,0).visible = false;
    let frame = FramePacket { view, ..packet(doc.scene(), doc.composition().size) };
    assert!(view_plan(frame, 2).unwrap().bounds.area() < PixelRect::full(plan.extent).area() / 2);
}

#[test]
fn finite_radius_windows_match_full_chains_through_navigation_damage_and_support_changes() {
    for space in layer_core::BlendSpace::ALL {
        let mut doc = document_at([2053, 1541]);
        let extent = doc.composition().size;
        let paint = source_at(&doc, 0);
        blur_chain(&mut doc);
        occurrence_mut(&mut doc, 2).attachment = Attachment::Effect;
        let masked=doc.scene().order()[1];
        coverage_mask(&mut doc,masked,[17, -9],Some(layer_core::Selection::polygon(vec![
            layer_core::Point { x: 270., y: 170. }, layer_core::Point { x: 1700., y: 270. },
            layer_core::Point { x: 1600., y: 1290. }, layer_core::Point { x: 310., y: 1250. },
        ]).unwrap()));
        occurrence_mut(&mut doc,1).opacity = 0.7;
        set_attachment_at(&mut doc, 1, true);
        let mut window = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut full = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut strokes = Vec::new();
        for (step, (origin, sigma)) in [
            ([1110., 1090.], 13.), ([1610., 1090.], 13.), ([1110., 1090.], 13.),
            ([1110., 1090.], 21.), ([1610., 1090.], 0.), ([1110., 1090.], 7.),
        ].into_iter().enumerate() {
            set_effect_at(&mut doc,0,"sigma", EffectValue::Number(sigma));
            doc.revision += 1;
            let scale = 0.5;
            let mut frame = packet(doc.scene(), extent);
            frame.blend_space = space;
            frame.composite_all = false;
            frame.view.width_px = 192;
            frame.view.height_px = 128;
            frame.view.document_to_surface = [scale, 0., 0., scale, -origin[0] * scale, -origin[1] * scale];
            let whole = FramePacket { view: layer_render::ViewState { width_px: extent[0], height_px: extent[1],
                document_to_surface: [scale, 0., 0., scale, 0., 0.] }, ..frame };
            crate::test_support::submit_settled(&mut window, frame);
            crate::test_support::submit_settled(&mut full, whole);
            let plan = window.scale_display.as_ref().unwrap().plan;
            assert_eq!(plan.level, 1);
            assert!(plan.bounds.min_x() > 0 && plan.bounds.min_y() > 0);
            assert!(plan.bounds.area() < PixelRect::full(extent).area());
            assert_window_matches_full(&window, &full, (space, step, "navigation"));
            assert_spatial_storage_accounted(&window);
            if step == 0 || step == 3 {
                for center in [[plan.bounds.min_x() as f32 - 7., origin[1] + 70.],
                    [768., 512.], [plan.bounds.max_x() as f32 + 7., origin[1] + 70.]] {
                    let mut dab = crate::tests::test_dab(center, [0.9, 0.1, 0.2, 1.], 1.);
                    dab.radii = [11.; 2];
                    let batch = dab_batch(paint, crate::layer_tests::preset_style(DefaultBrushPreset::GPen), dab.bounds());
                    crate::test_support::submit_settled(&mut window, FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), ..frame });
                    crate::test_support::submit_settled(&mut full, FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), ..whole });
                    assert_window_matches_full(&window, &full, (space, step, center));
                    assert_spatial_storage_accounted(&window);
                    strokes.push((dab, batch));
                }
            }
            assert_presentation_mip(&window);
        }
        assert_eq!(exact_pixels(&mut window), exact_pixels(&mut full));
        full.test.reference = true;
        crate::test_support::submit_settled(&mut full, FramePacket { blend_space: space, ..packet(doc.scene(), extent) });
        let reference = pixels(&full, crate::test_support::document_texture(&full));
        let mut frame = packet(doc.scene(), extent);
        frame.blend_space = space;
        frame.view.width_px = 192;
        frame.view.height_px = 128;
        frame.view.document_to_surface = [0.25, 0., 0., 0.25, -152.5, -152.5];
        crate::test_support::submit_ready(&mut window, frame).unwrap();
        assert!(window.next_frame()==layer_render::FrameDemand::Work);
        let mut scene = window.scene.take().unwrap();
        let mut encoder = crate::submission::CommandEncoder::new(&window.device, &Default::default());
        {let mut work=crate::test_support::work(false);scene.refine_display(&mut window, frame, &mut encoder,&mut work).unwrap();}
        drop(encoder);
        window.scene = Some(scene);
        crate::test_support::submit_ready(&mut window, FramePacket { composite_all: false, ..frame }).unwrap();
        assert_settled_with(&mut window, frame, &reference, |fresh| {
            for (dab, batch) in &strokes {
                crate::test_support::submit_settled(fresh, FramePacket { dabs: std::slice::from_ref(dab), dab_batches: std::slice::from_ref(batch), ..frame });
            }
            crate::test_support::submit_settled(fresh, frame);
        });
    }
}

#[test]
fn pointwise_graph_keeps_document_coordinates_masks_clipping_and_exact_queries() {
    for space in layer_core::BlendSpace::ALL {
    let mut doc = document();
    let extent = doc.composition().size;
    let paint = source_at(&doc, 0);
    let adjustment = effect(&mut doc,"exposure");
    let program = effect_program_mut(&mut doc,adjustment);
    program.id = "position_adjustment".into();
    program.entry = "position_adjustment".into();
    program.wgsl = "fn position_adjustment(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{return vec4(c.rgb*.7+vec3(p/fx_extent(),0.)*.1*c.a,c.a);}".into();
    let application=effect_handle(&doc,adjustment);
    let authored=doc.artwork.effects.get_mut(application).unwrap();
    *authored=layer_core::EffectApplication::new(authored.program.clone(),authored.values.clone(),extent);
    coverage_mask(&mut doc,adjustment,[0, 0],Some(layer_core::Selection::polygon(vec![
        layer_core::Point { x: 63., y: 37. }, layer_core::Point { x: 410., y: 37. },
        layer_core::Point { x: 410., y: 206. }, layer_core::Point { x: 63., y: 206. },
    ]).unwrap()));
    let next = effect(&mut doc,"exposure");
    set_effect_value(&mut doc,next,"exposure", EffectValue::Number(0.3));
    insert_occurrence(&mut doc,adjustment,0);
    insert_occurrence(&mut doc,next,0);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut exact = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    exact.test.reference = true;
    for level in [0, 1, 2, 3] {
        let mut updates = None;
        for state in 0..4 {
            set_effect_at(&mut doc,0,"exposure", EffectValue::Number(state as f32 * 0.1));
            set_attachment_at(&mut doc, 1, state % 2 == 0);
            occurrence_mut(&mut doc,1).mask.as_mut().unwrap().inverted = state >= 2;
            occurrence_mut(&mut doc,1).mask.as_mut().unwrap().offset[0] = if state == 3 { 17 } else { 0 };
            let mut frame = packet(doc.scene(), extent);
        frame.blend_space = space;
            let scale = 1. / (1 << level) as f32;
            frame.view.document_to_surface = [scale, 0., 0., scale, 0., 0.];
            crate::test_support::submit_published(&mut r, frame); crate::test_support::submit_published(&mut exact, frame);
            let work = r.scene.as_ref().unwrap().scale_sources.entries[&paint].updates;
            if let Some(previous) = updates { assert_eq!(work, previous, "filter edits reuse unchanged sources"); }
            updates = Some(work);
            let plan = r.scale_display.as_ref().expect("qualified effects use graph composition").plan;
            assert_eq!(plan.level, level);

            assert_eq!(r.scene.as_ref().unwrap().image_cache_bytes(), 0);
            let error = quality(&display_pixels(&r), &pixels(&exact, crate::test_support::document_texture(&exact)), plan, r.scale_display.as_ref().unwrap().texture().format());
            assert!(error[0] < 0.002 && error[1] < 0.015, "level={level} state={state} error={error:?}");
            assert_eq!(exact_pixels(&mut r), exact_pixels(&mut exact));
            crate::test_support::submit_published(&mut r, FramePacket { composite_all: false, ..frame });
            assert_eq!(work, r.scene.as_ref().unwrap().scale_sources.entries[&paint].updates);
            assert_presentation_mip(&r);
        }
    }
    let dab = crate::tests::test_dab([400., 210.], [0.8, 0.2, 0.1, 1.], 0.6);
    let batch = dab_batch(paint, crate::layer_tests::preset_style(DefaultBrushPreset::GPen), dab.bounds());
    let mut frame = packet(doc.scene(), extent);
        frame.blend_space = space;
    frame.view.document_to_surface = [0.125, 0., 0., 0.125, 0., 0.];
    frame.composite_all = false;
    frame.dabs = std::slice::from_ref(&dab);
    frame.dab_batches = std::slice::from_ref(&batch);
    crate::test_support::submit_published(&mut r, frame); crate::test_support::submit_published(&mut exact, frame);
    let plan = r.scale_display.as_ref().unwrap().plan;
    let error = quality(&display_pixels(&r), &pixels(&exact, crate::test_support::document_texture(&exact)), plan, r.scale_display.as_ref().unwrap().texture().format());
    assert!(error[0] < 0.002 && error[1] < 0.015, "partial paint error={error:?}");
    assert_eq!(exact_pixels(&mut r), exact_pixels(&mut exact));
    }
}

#[test]
fn window_effects_preserve_document_coordinates_and_shifted_masks() {
    let mut doc = document_at([9733, 1027]);
    let extent = doc.composition().size;
    let adjustment = effect(&mut doc,"exposure");
    let program = effect_program_mut(&mut doc,adjustment);
    program.id = "window_position".into();
    program.entry = "window_position".into();
    program.wgsl = "fn window_position(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{return vec4(c.rgb*.7+vec3(p/fx_extent(),0.)*.1*c.a,c.a);}".into();
    let application=effect_handle(&doc,adjustment);
    let authored=doc.artwork.effects.get_mut(application).unwrap();
    *authored=layer_core::EffectApplication::new(authored.program.clone(),authored.values.clone(),extent);
    coverage_mask(&mut doc,adjustment,[17, -9],Some(layer_core::Selection::polygon(vec![
        layer_core::Point { x: 260., y: 130. }, layer_core::Point { x: 9400., y: 170. },
        layer_core::Point { x: 9300., y: 920. }, layer_core::Point { x: 310., y: 850. },
    ]).unwrap()));
    insert_occurrence(&mut doc,adjustment,0);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut exact = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    exact.test.reference = true;
    let mut whole = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut frame = packet(doc.scene(), extent);
    submit_published(&mut exact, frame);
    let oracle = pixels(&exact, crate::test_support::document_texture(&exact));
    frame.view.width_px = 192;
    frame.view.height_px = 128;
    frame.composite_all = false;
    for level in [0, 1, 2, 4] {
        let scale = 1. / (1 << level) as f32;
        let mut full = packet(doc.scene(), extent);
        full.view.width_px = extent[0];
        full.view.height_px = extent[1];
        full.view.document_to_surface = [scale, 0., 0., scale, 0., 0.];
        submit_published(&mut whole, full);
        let full_plan = whole.scale_display.as_ref().unwrap().plan;
        assert_eq!(full_plan.bounds, PixelRect::full(extent));
        let complete = display_pixels(&whole);
        let base_x = (2 * display_mips::cell_span(level)) as f32;
        for [dx, y] in [[98., -390.], [298., -490.], [698., -810.], [98., -390.]] {
            let x = -(base_x + dx);
            frame.view.document_to_surface = [scale, 0., 0., scale, x * scale, y * scale];
            submit_published(&mut r, frame);
            let cache = r.scale_display.as_ref().unwrap();
            assert_eq!(cache.plan.level, level);
            assert!(cache.graph.root.is_some());
            assert!(cache.plan.bounds.min_x() > 0);
            let actual = display_pixels(&r);
            let error = quality(&actual, &oracle, cache.plan, cache.texture().format());
            let limit = if level == 0 { [1e-6, 1e-5] } else { [0.002, 0.015] };
            assert!(error[0] < limit[0] && error[1] < limit[1], "level={level} window [{x}, {y}]: {error:?}");
            let origin = [cache.plan.bounds.min_x() >> level, cache.plan.bounds.min_y() >> level];
            for (i, pixel) in actual.iter().enumerate() {
                let x = origin[0] + i as u32 % cache.plan.size[0];
                let y = origin[1] + i as u32 / cache.plan.size[0];
                let expected = complete[(y * full_plan.size[0] + x) as usize];
                assert!(pixel.iter().zip(expected).all(|(a, b)| (a - b).abs() < 2e-5),
                    "window and full effects level={level} at [{x}, {y}]: {pixel:?} != {expected:?}");
            }
            assert_presentation_mip(&r);
        }
    }
    assert_eq!(exact_pixels(&mut r), exact_pixels(&mut exact));
}

#[test]
fn qualified_pointwise_catalog_uses_display_graph_and_keeps_native_output() {
    let mut doc = document_at([65, 33]);
    let extent = doc.composition().size;
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut exact = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    exact.test.reference = true;
    let base_entries=doc.scene().order().to_vec();
    for fixture in crate::tests::fixtures().iter().filter(|f| {
        f.program().resolution == EffectResolution::Display && !f.program().image_boundary()
    }) {
        set_root_entries(&mut doc,base_entries.clone());
        let current=effect(&mut doc,&fixture.program().id);
        if layer_core::paper::is_paper(&fixture.program()) {set_root_entries(&mut doc,vec![current]);} else {insert_occurrence(&mut doc,current,0);}
        let mut frame = packet(doc.scene(), extent);
        frame.view.document_to_surface = [0.125, 0., 0., 0.125, 0., 0.];
        submit_published(&mut r, frame); submit_published(&mut exact, frame);
        assert_eq!(r.scale_display.as_ref().unwrap().plan.level, 3, "{}", fixture.program().id);
        assert_eq!(exact_pixels(&mut r), exact_pixels(&mut exact), "{}", fixture.program().id);
        assert!(display_pixels(&r).iter().flatten().all(|v| v.is_finite()));
    }
}

#[test]
fn pass_through_graph_matches_ungrouping_and_fades_its_backdrop() {
    for space in layer_core::BlendSpace::ALL {
    let mut doc = document();
    let extent = doc.composition().size;
    let backdrop=doc.scene().order().to_vec();
    let adjustment=effect(&mut doc,"exposure");
    set_effect_value(&mut doc,adjustment,"exposure",EffectValue::Number(-1.));
    let paint=copy_paint(&mut doc,0);
    doc.artwork.occurrences.get_mut(paint).unwrap().opacity=0.6;
    doc.artwork.occurrences.get_mut(paint).unwrap().blend=layer_core::LayerBlend::Multiply;
    let nested=stack_occurrence(&mut doc,"nested",vec![adjustment,paint]);
    doc.artwork.occurrences.get_mut(nested).unwrap().blend=layer_core::LayerBlend::PassThrough;
    let group=stack_occurrence(&mut doc,"pass through",vec![nested]);
    doc.artwork.occurrences.get_mut(group).unwrap().blend=layer_core::LayerBlend::PassThrough;
    set_root_entries(&mut doc,[vec![group],backdrop.clone()].concat());
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    for level in [1, 2, 3] {
        let mut draw = |doc: &Document| {
            let mut frame = packet(doc.scene(), extent);
        frame.blend_space = space;
            let scale = 1. / (1 << level) as f32;
            frame.view.document_to_surface = [scale, 0., 0., scale, 0., 0.];
            submit_published(&mut r, frame);
            assert_eq!(r.scale_display.as_ref().unwrap().plan.level, level);

            display_pixels(&r)
        };
        let mut flat=doc.clone();
        for handle in [group,nested] {
            let OccurrenceContent::Stack(stack)=flat.artwork.occurrences.remove(handle).unwrap().content else {unreachable!()};
            flat.artwork.stacks.remove(stack);
        }
        set_root_entries(&mut flat,[vec![adjustment,paint],backdrop.clone()].concat());
        let expected = draw(&flat);
        let full = draw(&doc);
        let error = crate::test_support::max_error;
        assert!(error(&full, &expected) < 2e-5, "nested pass through equals ungrouping");
        let mut hidden=doc.clone();occurrence_mut(&mut hidden,0).visible=false;
        let backdrop = draw(&hidden);
        for masked in [false, true] {
            let mut faded=doc.clone();occurrence_mut(&mut faded,0).opacity=0.4;
            if masked {
                let mask=coverage_mask(&mut faded,group,[0, 0],None);
                faded.artwork.coverage.get_mut(mask).unwrap().default_coverage=0.3;
            }
            let amount = if masked { 0.12 } else { 0.4 };
            let expected: Vec<[f32; 4]> = backdrop.iter().zip(&full)
                .map(|(back, front)| std::array::from_fn(|i| back[i] + (front[i] - back[i]) * amount)).collect();
            assert!(error(&draw(&faded), &expected) < 2e-5, "level={level} masked={masked}");
        }
    }
    }
}

#[test]
fn spatial_graph_updates_dependency_halos_and_preserves_exact_output() {
    for space in layer_core::BlendSpace::ALL {
    let mut doc = document_at([1027, 773]);
    let extent = doc.composition().size;
    let paint = source_at(&doc, 0);
    for (_, sigma) in [(80, 9.), (81, 15.)] {
        let blur = effect(&mut doc,"gaussian_blur");
        effect_program_mut(&mut doc,blur).resolution=EffectResolution::Display;
        set_effect_value(&mut doc,blur,"sigma",EffectValue::Number(sigma));
        insert_occurrence(&mut doc,blur,0);
    }
    let exposure=effect(&mut doc,"exposure");insert_occurrence(&mut doc,exposure,0);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut exact = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    exact.test.reference = true;
    let mut frame = packet(doc.scene(), extent);
        frame.blend_space = space;
    frame.view.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
    for renderer in [&mut r, &mut exact] { submit_published(renderer, frame); }
    assert!(r.scale_display.is_some(), "spatial programs execute in the shared graph");

    assert_eq!(r.scene.as_ref().unwrap().image_cache_bytes(), 0);
    for center in [[510., 255.], [765., 510.], [1020., 769.]] {
        let mut dab = crate::tests::test_dab(center, [0.9, 0.1, 0.2, 1.], 1.);
        dab.radii = [7.; 2];
        let batch = dab_batch(paint, crate::layer_tests::preset_style(DefaultBrushPreset::GPen), dab.bounds());
        let stroke = FramePacket { composite_all: false, dabs: std::slice::from_ref(&dab),
            dab_batches: std::slice::from_ref(&batch), ..frame };
        for renderer in [&mut r, &mut exact] { crate::test_support::submit_ready(renderer, stroke).unwrap(); }
        let incremental = display_pixels(&r);
        r.scale_display.as_mut().unwrap().graph = Default::default();
        crate::test_support::submit_ready(&mut r, frame).unwrap();
        let full = display_pixels(&r);
        let difference = crate::test_support::max_error(&incremental, &full);
        assert!(difference < 1e-5, "halo at {center:?}: {difference}");
        let error = quality(&full, &pixels(&exact, crate::test_support::document_texture(&exact)), r.scale_display.as_ref().unwrap().plan, r.scale_display.as_ref().unwrap().texture().format());
        assert!(error[0] < 0.003 && error[1] < 0.03, "spatial quality at {center:?}: {error:?}");
        assert_eq!(exact_pixels(&mut r), exact_pixels(&mut exact));
    }
    }
}

#[test]
fn spatial_graph_keeps_masks_clipping_global_dependencies_and_scale_preparation() {
    for space in layer_core::BlendSpace::ALL {
    let mut doc = document();
    let extent = doc.composition().size;
    let blur = effect(&mut doc,"gaussian_blur");
    let mask=coverage_mask(&mut doc,blur,[0, 0],None);
    doc.artwork.coverage.get_mut(mask).unwrap().default_coverage=0.4;
    doc.artwork.occurrences.get_mut(blur).unwrap().opacity=0.7;
    insert_occurrence(&mut doc,blur,0);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut exact = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    exact.test.reference = true;
    for (level, sigma, clipped) in [(1, 0., false), (2, 0.5, false), (3, 3., true), (4, 21., false), (1, 21., true)] {
        set_effect_at(&mut doc,0,"sigma", EffectValue::Number(sigma));
        set_attachment_at(&mut doc, 0, clipped);
        let mut frame = packet(doc.scene(), extent);
        frame.blend_space = space;
        let scale = 1. / (1 << level) as f32;
        frame.view.document_to_surface = [scale, 0., 0., scale, 0., 0.];
        for renderer in [&mut r, &mut exact] { submit_published(renderer, frame); }
        let plan = r.scale_display.as_ref().unwrap().plan;
        let error = quality(&display_pixels(&r), &pixels(&exact, crate::test_support::document_texture(&exact)), plan, r.scale_display.as_ref().unwrap().texture().format());
        assert!(error[0] < 0.004 && error[1] < 0.04, "level={level} sigma={sigma} clipped={clipped}: {error:?}");
        assert_eq!(exact_pixels(&mut r), exact_pixels(&mut exact));
        assert_settled(&mut r, frame, &pixels(&exact, crate::test_support::document_texture(&exact)));
        let preparations = r.scene.as_ref().unwrap().effects.preparation_count();
        let work = r.metrics.composited_pixels;
        crate::test_support::submit_ready(&mut r, FramePacket { composite_all: false, ..frame }).unwrap();
        assert_eq!(preparations, r.scene.as_ref().unwrap().effects.preparation_count());
        assert_eq!(work, r.metrics.composited_pixels);
    }
    let program=effect_program_at_mut(&mut doc,0);
    program.id = "global_probe".into();
    program.wgsl = "fn global_probe(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{return fx_sample(fx_extent()-p)*.6+fx_original(p)*.4;}".into();
    program.entry = "global_probe".into();
    program.lookups = Arc::new([]);
    program.passes = vec![layer_core::EffectPass { entry: program.entry.clone(), sampling: layer_core::EffectSampling::Document }].into();
    let mut frame = packet(doc.scene(), extent);
        frame.blend_space = space;
    frame.view.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
    for renderer in [&mut r, &mut exact] { submit_published(renderer, frame); }
    let dab = crate::tests::test_dab([73., 81.], [0.8, 0.1, 0.2, 1.], 1.);
    let batch = dab_batch(source_at(&doc, 1), crate::layer_tests::preset_style(DefaultBrushPreset::GPen), dab.bounds());
    crate::test_support::submit_ready(&mut r, FramePacket { composite_all: false, dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), ..frame }).unwrap();
    let incremental = display_pixels(&r);
    r.scale_display.as_mut().unwrap().graph = Default::default();
    crate::test_support::submit_ready(&mut r, frame).unwrap();
    assert_eq!(incremental, display_pixels(&r), "global dependencies update pixels far from paint damage");
    }
}

#[test]
fn a_stroke_beyond_the_declared_radius_refreshes_a_cell_its_stretched_reduced_gaussian_reads() {
    let extent = [2048, 512];
    let mut doc = document_at(extent);
    composition_mut(&mut doc).blend = layer_core::BlendSpace::Linear;
    paint_mut(&mut doc, 0).base = Some(layer_core::authored::PaintBase::new(rgba8_source(extent, |_, _| [0, 0, 0, 255]).into()));
    let paint = source_at(&doc, 0);
    let blur = effect(&mut doc, "gaussian_blur");
    let sigma = 17f32 / 3.;
    set_effect_value(&mut doc, blur, "sigma", EffectValue::Number(sigma));
    let stretch = 8.;
    let application = effect_handle(&doc, blur);
    doc.artwork.effects.get_mut(application).unwrap().spatial.as_mut().unwrap().mapping = layer_core::authored::Affine64([stretch, 0., 0., 1., 0., 0.]);
    insert_occurrence(&mut doc, blur, 0);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut frame = packet(doc.scene(), extent);
    frame.blend_space = layer_core::BlendSpace::Linear;
    frame.view.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
    submit_published(&mut r, frame);
    let plan = r.scale_display.as_ref().unwrap().plan;
    assert_eq!((plan.level, plan.bounds), (2, PixelRect::full(extent)));
    let side = 4.;
    let scaled = f64::from(sigma / 4.);
    let radius = (scaled * 3.).ceil() as usize;
    let weights: Vec<f64> = (0..=radius).map(|i| (-0.5 * (i as f64 / scaled).powi(2)).exp()).collect();
    let total = 1. + 2. * weights[1..].iter().sum::<f64>();
    let taps: Vec<(f64, f64)> = (1..=radius).step_by(2).map(|j| {
        let (a, b) = (weights[j], if j < radius { weights[j + 1] } else { 0. });
        ((j as f64 + b / (a + b)) * side * stretch, (a + b) / total)
    }).collect();
    let stripe = 295.;
    let column = 255u32;
    let center = (f64::from(column) + 0.5) * side;
    let level_value = |q: f64| {
        let t = q / side - 0.5;
        let k = t.floor();
        let lit = |k: f64| if k == stripe { 1. } else { 0. };
        lit(k) * (1. - (t - k)) + lit(k + 1.) * (t - k)
    };
    let expected = level_value(center) / total + taps.iter().map(|(offset, weight)| weight * (level_value(center - offset) + level_value(center + offset))).sum::<f64>();
    assert!(expected > 1e-4, "the outermost reduced tap must reach the stroke: {expected}");
    let width = plan.size[0];
    let mut dab = crate::tests::test_dab([((stripe + 0.5) * side) as f32, 256.], [1.; 4], 1.);
    dab.radii = [6., 200.];
    let batch = dab_batch(paint, crate::layer_tests::preset_style(DefaultBrushPreset::GPen), dab.bounds());
    crate::test_support::submit_ready(&mut r, FramePacket { composite_all: false, dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), ..frame }).unwrap();
    let display = display_pixels(&r);
    for row in 48..80 {
        let pixel = display[(row * width + column) as usize];
        assert!((f64::from(pixel[0]) - expected).abs() <= expected * 2e-3 && (pixel[3] - 1.).abs() < 1e-5, "row {row}: {pixel:?} != {expected}");
    }
}

#[test]
fn pointwise_curve_edits_reuse_sources_and_bound_window_passes_with_masked_coordinates() {
    for space in layer_core::BlendSpace::ALL {
        let mut doc=document_at([2053,1541]);
        let paint=source_at(&doc, 0);
        let curves=effect(&mut doc,"curves");
        doc.artwork.occurrences.get_mut(curves).unwrap().opacity=0.7;
        coverage_mask(&mut doc,curves,[17, -9],Some(layer_core::Selection::polygon(vec![
            layer_core::Point{x:230.,y:140.},layer_core::Point{x:1750.,y:220.},
            layer_core::Point{x:1680.,y:1310.},layer_core::Point{x:270.,y:1240.},
        ]).unwrap()));
        insert_occurrence(&mut doc,curves,0);
        let mut window=crate::memory::memory_tests::legacy_scene_renderer(doc.composition().color);
        let mut full=crate::memory::memory_tests::legacy_scene_renderer(doc.composition().color);
        let extent=doc.composition().size;
        for (step,y) in [0.2,0.7,0.4].into_iter().enumerate() {
            set_effect_at(&mut doc,0,"rgb",EffectValue::Curve(vec![[0.,0.],[0.4,y],[1.,1.]]));
            let mut frame=packet(doc.scene(),extent);frame.blend_space=space;frame.composite_all=false;
            frame.view.width_px=640;frame.view.height_px=480;
            frame.view.document_to_surface=[0.5,0.,0.,0.5,-190.,-130.];
            let whole=FramePacket{view:layer_render::ViewState{width_px:extent[0],height_px:extent[1],document_to_surface:[0.5,0.,0.,0.5,0.,0.]},..frame};
            let updates=window.scene.as_ref().and_then(|scene|scene.scale_sources.entries.get(&paint)).map(|source|source.updates);
            let mut passes=0;
            let before=crate::test_support::PassCounts::snapshot();
            crate::test_support::submit_published_observing(&mut window,frame,|r|passes+=r.scene.as_ref().unwrap().effect_passes);
            let commits=crate::test_support::PassCounts::snapshot().delta(before).composite_commits;
            submit_published(&mut full, whole);
            assert_window_matches_full(&window,&full, (space, step, "curves"));
            assert_spatial_storage_accounted(&window);
            if step>0 {
                assert_eq!(window.scene.as_ref().unwrap().scale_sources.entries[&paint].updates,updates.unwrap(),"curve edits must not rebuild photo source levels");
                let cache=window.scale_display.as_ref().unwrap();
                let main=cache.view_cells();
                let overview=cache.overview.as_ref().map_or(0,|overview|overview.plan.bounds.subtract(cache.plan.bounds).into_iter()
                    .flat_map(|region|pages::coordinates(region,overview.plan.level)).collect::<BTreeSet<_>>().len() as u64);
                let cells=main+overview;
                assert!(passes>0 && passes<=cells,"pointwise effect work is bounded by the funded main/overview cells: {passes} passes for {cells} cells");
                assert!(commits<=cells,"each output cell has one composite writer: {commits} commits for {cells} cells");
            }
        }
        full.test.reference=true;
        submit_published(&mut full, FramePacket{blend_space:space,..packet(doc.scene(),extent)});
        assert_eq!(exact_pixels(&mut window),exact_pixels(&mut full),"masked coordinates preserve the independent native reference");
    }
}

#[test]
fn decoded_gaussian_display_refinement_finishes_with_bounded_chunks() {
    let extent=[2049,1281];
    let mut doc=document_at(extent);
    paint_mut(&mut doc,0).base=Some(layer_core::authored::PaintBase::new((crate::test_support::depth_source(extent,SampleDepth::U8,
        layer_core::color::RgbSpace::Srgb,16<<20,|x,y| {
            if x<1024 {[0.08,0.4,0.9,1.]}else{[0.8,0.12+0.2*(y%257) as f32/256.,0.25,1.]}
        })).into()));
    let blur=effect(&mut doc,"gaussian_blur");
    set_effect_value(&mut doc,blur,"sigma",EffectValue::Number(85.));
    insert_occurrence(&mut doc,blur,0);
    for cap in [256u64<<20,96<<20] {
    let mut r = crate::memory::memory_tests::legacy_scene_renderer(doc.composition().color);
    r.native_edit.as_mut().unwrap().image_pixel_bytes=Some(cap);
    r.source_tiles.get_mut().admit_limits(16 << 20);
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;
    frame.view.width_px=512;frame.view.height_px=320;
    frame.view.document_to_surface=[0.25,0.,0.,0.25,0.,0.];
    submit_published(&mut r, frame);
    assert!(r.scale_display.as_ref().unwrap().evaluation==Evaluation::Display);
    let pages=page_coordinates(PixelRect::full(extent)).count();
    let revision=r.artwork_revision;
    let mut records=Vec::new();
    for step in 0..=pages {
        if r.next_frame()!=layer_render::FrameDemand::Work{break;}
        assert!(step<pages,"Gaussian display refinement did not finish within one visit per native page");
        r.wait_idle().unwrap();
        let composed=r.metrics.composited_pixels;
        let passes=r.metrics.command_passes;
        let image_before=r.scene.as_ref().unwrap().image_pass_pixels();
        crate::test_support::submit_ready(&mut r, frame).unwrap();
        let image_after=r.scene.as_ref().unwrap().image_pass_pixels();
        assert!(r.scene.as_ref().unwrap().image_cache_bytes()<=cap,"refinement images exceed {cap} bytes");
        let produced=r.metrics.composited_pixels-composed;
        assert!(produced<=4*u64::from(PAGE_SIZE).pow(2),"refinement exceeded the input-yield chunk");
        assert_eq!(r.artwork_revision,revision);
        records.push((step,produced,r.metrics.command_passes-passes,image_after-image_before));
    }
    assert!(r.next_frame()!=layer_render::FrameDemand::Work);
    assert!(r.scale_display.as_ref().unwrap().resident_bytes()>0);
    let image_pixels=records.iter().map(|r|r.3).sum::<u64>();
    let single_page_pixels=page_coordinates(PixelRect::full(extent)).map(|c| {
        let page=page_rect(c).intersect(PixelRect::full(extent));
        Scene::capture_window(doc.scene(),page,extent).area()*2
    }).sum::<u64>();
    println!("decoded Gaussian sigma85 cap={cap} refinement image_pixels={image_pixels} single_page_pixels={single_page_pixels} chunks={records:?}");
    assert!(image_pixels*4<=single_page_pixels*3,"batched refinement must avoid rebuilding each page's complete blur halo");
    let mut native_frame=frame;
    native_frame.view=crate::test_support::view(extent);
    crate::test_support::submit_settled(&mut r,native_frame);
    let native=display_pixels(&r);
    assert_presentation_mip(&r);
    let mut exact=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();exact.test.reference=true;
    submit_published(&mut exact, packet(doc.scene(),extent));
    let reference=pixels(&exact,crate::test_support::document_texture(&exact));
    assert_eq!(native.len(),reference.len());
    let maximum=crate::test_support::max_error(&native,&reference);
    assert!(maximum<=2e-5,"completed native refinement pixels differ from full source reference: {maximum}");
    let work=r.metrics.composited_pixels;crate::test_support::submit_ready(&mut r, frame).unwrap();
    assert_eq!(r.metrics.composited_pixels,work,"settled Gaussian composition must not restart");
    }
}

mod gaussian {
use super::*;
use layer_core::{EffectInstance, EffectKind, EffectResolution, EffectSpace, EffectValue};
use std::sync::Arc;

const SIGMAS:[f32;9]=[0.,0.1,1.,3.,21.,21.1,64.,85.,120.];
const CONSUMERS:[&str;6]=["gaussian_blur","unsharp_mask","high_pass","bloom","soft_focus","pencil"];

fn gaussian_fixture(id:&str,sigma:f32,resolution:EffectResolution)->EffectInstance {
    let mut program=(*crate::tests::fixture(id).program()).clone();
    program.resolution=resolution;
    let mut effect=EffectInstance::new(Arc::new(program));
    set(&mut effect,"sigma",sigma);
    effect
}

fn set(effect:&mut EffectInstance,key:&str,value:f32) {
    effect.set(key,EffectValue::Number(value)).unwrap();
}

fn gaussian_document(extent:[u32;2],color:layer_core::color::DocumentColor,effects:impl IntoIterator<Item=EffectInstance>)->Document {
    let mut artwork=Artwork::new(extent).unwrap();
    artwork.compositions.get_mut(artwork.root).unwrap().color=color;
    let mut doc=Document::from_artwork(artwork).unwrap();
    let entries=effects.into_iter().map(|effect|effect_occurrence(&mut doc,effect,"Gaussian fixture")).collect();
    set_root_entries(&mut doc,entries);doc
}

#[derive(Clone,Copy,Debug)]
enum Field { Constant([f32;4]), Impulse([i32;2],[f32;4]), Step(i32,[f32;4],[f32;4]) }

fn original(field:Field)->EffectInstance {
    let literal=|c:[f32;4]|format!("vec4<f32>({:?},{:?},{:?},{:?})",c[0],c[1],c[2],c[3]);
    let expression=match field {
        Field::Constant(c)=>literal(c),
        Field::Impulse(p,c)=>format!("select(vec4<f32>(0.),{},all(vec2<i32>(floor(p))==vec2<i32>({},{})))",literal(c),p[0],p[1]),
        Field::Step(x,left,right)=>format!("select({},{},p.x>=f32({}))",literal(left),literal(right),x),
    };
    let mut program=(*crate::tests::fixture("exposure").program()).clone();
    program.kind=EffectKind::Generator;program.space=EffectSpace::Linear;
    program.entry="gaussian_original_field".into();
    program.wgsl=format!("fn gaussian_original_field(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{{return {expression};}}").into();
    EffectInstance::new(Arc::new(program))
}

fn kernel(sigma:f32)->Vec<f64> {
    if sigma==0. {return vec![1.];}
    let sigma=f64::from(sigma);let radius=(3.*sigma).ceil() as usize;
    let mut weights=(0..=radius).map(|i|(-0.5*(i as f64/sigma).powi(2)).exp()).collect::<Vec<_>>();
    let total=weights[0]+2.*weights[1..].iter().sum::<f64>();
    for weight in &mut weights{*weight/=total;}weights
}

fn weight(weights:&[f64],distance:i32)->f64 {
    weights.get(distance.unsigned_abs() as usize).copied().unwrap_or(0.)
}

fn expected(field:Field,p:[i32;2],extent:[u32;2],weights:&[f64])->[f64;4] {
    let radius=weights.len() as i32-1;
    let mass=|axis:usize,predicate:&dyn Fn(i32)->bool|(-radius..=radius)
        .filter(|k|predicate((p[axis]+k).clamp(0,extent[axis] as i32-1)))
        .map(|k|weight(weights,k)).sum::<f64>();
    match field {
        Field::Impulse(center,c)=>c.map(|v|f64::from(v)*mass(0,&|x|x==center[0])*mass(1,&|y|y==center[1])),
        Field::Constant(c)=>{let total=mass(0,&|_|true)*mass(1,&|_|true);c.map(|v|f64::from(v)*total)},
        Field::Step(edge,left,right)=>{
            let vertical=mass(1,&|_|true);let a=mass(0,&|x|x<edge);let b=mass(0,&|x|x>=edge);
            std::array::from_fn(|i|(a*f64::from(left[i])+b*f64::from(right[i]))*vertical)
        }
    }
}

fn assert_points(image:&[[f32;4]],extent:[u32;2],field:Field,sigma:f32,points:&[[i32;2]]) {
    let weights=kernel(sigma);let mut maximum=0_f64;
    for &p in points {
        let actual=image[(p[1] as u32*extent[0]+p[0] as u32) as usize];let target=expected(field,p,extent,&weights);
        for i in 0..4 {
            let error=(f64::from(actual[i])-target[i]).abs();maximum=maximum.max(error);
            let tolerance=match field {Field::Impulse(..)=>target[i].abs()*0.003+if sigma>85. {f64::from(layer_core::color::f16::from_bits(1).to_f32())}else{2e-10},_=>2e-5*target[i].abs().max(1.)};
            assert!(actual[i].is_finite()&&error<=tolerance,"{field:?} sigma={sigma} at={p:?} actual={actual:?} expected={target:?}");
        }
    }
    println!("Gaussian {field:?} sigma={sigma} maximum selected component error={maximum}");
}

#[test]
fn gaussian_support_edges_and_seams_match_unpaired_f64_kernel() {
    let extent=[1029,517];let color=layer_core::color::DocumentColor{depth:SampleDepth::F32,..Default::default()};
    let mut r=WgpuRasterizer::new_native_headless(color).unwrap();r.test.reference=true;
    let center=[256,258];
    let fields=[Field::Constant([1.5,-0.25,2.,0.5]),Field::Impulse(center,[0.25,0.5,1.,1.]),Field::Step(1024,[0.1,0.2,0.3,0.5],[0.8,0.4,0.2,1.])];
    for field in fields {
        for sigma in SIGMAS {
            let doc=gaussian_document(extent,color,[gaussian_fixture("gaussian_blur",sigma,EffectResolution::Native),original(field)]);
            crate::test_support::submit_published(&mut r, packet(doc.scene(),extent));
            let image=pixels(&r,crate::test_support::document_texture(&r));
            let mut points=vec![[0,0],[0,258],[255,258],[256,258],[257,258],[1023,258],[1024,258],[1028,516]];
            points.extend([0,1,63,64,127,128,200,254,255,256].into_iter().map(|d|[center[0]+d,center[1]]));
            assert_points(&image,extent,field,sigma,&points);
            if sigma==0. {
                for p in [[0,0],center,[1028,516]] {assert_eq!(image[(p[1] as u32*extent[0]+p[0] as u32) as usize],expected(field,p,extent,&[1.]).map(|v|v as f32));}
            }
        }
    }
}

#[test]
fn saved_large_sigmas_preserve_gaussian_width_and_edge_mass() {
    let extent=[257,9];let color=layer_core::color::DocumentColor {depth:SampleDepth::F32,..Default::default()};
    let mut r=WgpuRasterizer::new_native_headless(color).unwrap();r.test.reference=true;
    let fields=[Field::Constant([1.5,-0.25,2.,0.5]),Field::Impulse([128,4],[0.25,0.5,1.,1.]),
        Field::Step(128,[0.1,0.2,0.3,0.5],[0.8,0.4,0.2,1.])];
    for sigma in [85.01,120.,512.,65536.] {
        for field in fields {
            let doc=gaussian_document(extent,color,[gaussian_fixture("gaussian_blur",sigma,EffectResolution::Native),original(field)]);
            crate::test_support::submit_published(&mut r, packet(doc.scene(),extent));
            let image=pixels(&r,crate::test_support::document_texture(&r));
            assert_points(&image,extent,field,sigma,&[[0,0],[1,4],[64,4],[127,4],[128,4],[129,4],[192,4],[255,4],[256,8]]);
        }
    }
}

#[test]
fn saved_spatial_lengths_keep_their_scale_beyond_editor_bounds() {
    let extent=[129,3];let color=layer_core::color::DocumentColor {depth:SampleDepth::F32,..Default::default()};
    let mut r=WgpuRasterizer::new_native_headless(color).unwrap();r.test.reference=true;
    let sample=|x:f64| {let x=(x-0.5).clamp(0.,128.);let a=if x.floor()<64. {0.1}else{0.8};
        let b=if x.floor()+1.<64. {0.1}else{0.8};a+(b-a)*x.fract()};
    for (id,key) in [("motion_blur","distance"),("pixel_mosaic","size")] {
        for value in [0.25,120.,65536.] {
            let mut effect=EffectInstance::new(crate::tests::fixture(id).program());set(&mut effect,key,value);
            if id=="motion_blur" {set(&mut effect,"angle",0.);}
            let doc=gaussian_document(extent,color,[effect,original(Field::Step(64,[0.1;4],[0.8;4]))]);
            crate::test_support::submit_published(&mut r, packet(doc.scene(),extent));let image=pixels(&r,crate::test_support::document_texture(&r));
            for x in [0,32,63,64,65,96,128] {
                let value=f64::from(value);let p=f64::from(x)+0.5;
                let expected=if id=="pixel_mosaic" {sample(((p/value).floor()+0.5)*value)}else {
                    let count=(value.ceil() as usize+1).max(2);
                    (0..count).map(|i|sample(p+value*(i as f64/(count-1) as f64-0.5))).sum::<f64>()/count as f64
                };
                let actual=image[129+x as usize];
                assert!(actual.iter().all(|v|v.is_finite()&&(f64::from(*v)-expected).abs()<2e-5),"{id} {value} at {x}: {actual:?} != {expected}");
            }
        }
    }
}

#[test]
fn gaussian_consumers_share_preparation_and_reuse_it_for_amount_changes() {
    let extent=[517,517];let color=layer_core::color::DocumentColor{depth:SampleDepth::F32,..Default::default()};
    let field=Field::Constant([0.1,0.4,0.9,1.]);
    for id in CONSUMERS {
        let mut r=WgpuRasterizer::new_native_headless(color).unwrap();r.test.reference=true;
        let mut doc=gaussian_document(extent,color,[gaussian_fixture(id,85.,EffectResolution::Native),original(field)]);
        if id=="bloom" {set_effect_at(&mut doc,0,"threshold",EffectValue::Number(0.));}
        crate::test_support::submit_published(&mut r, packet(doc.scene(),extent));
        let count=r.scene.as_ref().unwrap().effects.preparation_count();assert_eq!(count,1,"{id}");
        let image=pixels(&r,crate::test_support::document_texture(&r));let actual=image[(258*extent[0]+258) as usize];
        let target=match id {
            "gaussian_blur"|"unsharp_mask"|"soft_focus"=>[0.1,0.4,0.9,1.],
            "high_pass"=>{let v=layer_core::color::RgbSpace::Srgb.decode(0.5);[v,v,v,1.]},
            "bloom"=>{let amount=match doc.scene().effect(doc.scene().order()[0]).unwrap().value("amount").unwrap(){EffectValue::Number(v)=>f64::from(*v)/100.,_=>panic!("amount")};[0.1*(1.+amount),0.4*(1.+amount),0.9*(1.+amount),1.]},
            "pencil"=>{let c=[0.97,0.95,0.9].map(|v|layer_core::color::RgbSpace::Srgb.decode(v));[c[0],c[1],c[2],1.]},_=>unreachable!(),
        };
        for i in 0..4 {assert!((f64::from(actual[i])-target[i]).abs()<2e-5,"{id} constant actual={actual:?} expected={target:?}");}
        let independent_key=if id=="pencil"{"contrast"}else{"amount"};
        if doc.scene().effect(doc.scene().order()[0]).unwrap().value(independent_key).is_some(){set_effect_at(&mut doc,0,independent_key,EffectValue::Number(61.));}else{occurrence_mut(&mut doc,0).opacity=0.61;}
        crate::test_support::submit_published(&mut r, packet(doc.scene(),extent));assert_eq!(r.scene.as_ref().unwrap().effects.preparation_count(),count,"{id} amount-only");
        set_effect_at(&mut doc,0,"sigma",EffectValue::Number(64.));crate::test_support::submit_published(&mut r, packet(doc.scene(),extent));assert_eq!(r.scene.as_ref().unwrap().effects.preparation_count(),count+1,"{id} sigma edit");
        crate::test_support::submit_published(&mut r, FramePacket{composite_all:false,..packet(doc.scene(),extent)});assert_eq!(r.scene.as_ref().unwrap().effects.preparation_count(),count+1,"{id} frozen");
    }
}

#[test]
fn sigma_zero_preserves_tiny_alpha_signed_hdr_and_transparent_pixels_exactly() {
    let extent=[259,257];let color=layer_core::color::DocumentColor{depth:SampleDepth::F32,..Default::default()};
    let mut r=WgpuRasterizer::new_native_headless(color).unwrap();r.test.reference=true;
    for c in [[2e-7,-8e-8,4e-7,8e-8],[4.,-2.,8.,1.],[0.;4]] {
        let doc=gaussian_document(extent,color,[gaussian_fixture("gaussian_blur",0.,EffectResolution::Native),original(Field::Constant(c))]);
        crate::test_support::submit_published(&mut r, packet(doc.scene(),extent));
        let image=pixels(&r,crate::test_support::document_texture(&r));
        assert!(image.iter().all(|actual|*actual==c),"sigma zero must preserve original {c:?}");
    }
}

#[test]
fn gaussian_normalized_fields_have_valid_coverage_before_output_encoding() {
    let extent=[33,17];let color=layer_core::color::DocumentColor{depth:SampleDepth::F32,..Default::default()};
    let mut r=WgpuRasterizer::new_native_headless(color).unwrap();r.test.reference=true;
    for sigma in [0.,0.1,1.,3.,21.,21.1,64.,85.] {
        for c in [[0.25,0.5,0.75,1.],[4.,-2.,8.,1.],[0.1,0.2,0.4,0.5],
            [f32::MIN_POSITIVE,-f32::MIN_POSITIVE,2.*f32::MIN_POSITIVE,1.],
            [2e-7,-8e-8,4e-7,8e-8]] {
            let source=original(Field::Constant(c));
            let unfiltered=if sigma<=0.1 {
                let doc=gaussian_document(extent,color,[source.clone()]);
                crate::test_support::submit_published(&mut r, packet(doc.scene(),extent));Some(pixels(&r,crate::test_support::document_texture(&r)))
            }else{None};
            let doc=gaussian_document(extent,color,[gaussian_fixture("gaussian_blur",sigma,EffectResolution::Native),source]);
            crate::test_support::submit_published(&mut r, packet(doc.scene(),extent));
            let image=pixels(&r,crate::test_support::document_texture(&r));
            for actual in &image {
                assert!(actual.iter().all(|v|v.is_finite())&&(0. ..=1.).contains(&actual[3]),"sigma={sigma} original={c:?} normalized={actual:?}");
                if c[3]<1e-6 {for i in 0..4 {
                    assert!((f64::from(actual[i])-f64::from(c[i])).abs()<=2e-5*f64::from(c[i]).abs(),"small normal alpha sigma={sigma} original={c:?} normalized={actual:?}");
                }}
            }
            if let Some(unfiltered)=unfiltered {for (index,(actual,original)) in image.iter().zip(&unfiltered).enumerate() {
                assert_eq!(actual,original,"degenerate kernel sigma={sigma} must preserve actual unfiltered field {c:?} at pixel {index}");
            }}
            if c[0]==f32::MIN_POSITIVE {println!("minimum-normal RGB sigma={sigma} input={c:?} output={:?}",image[0]);}
        }
    }
}

#[test]
fn gaussian_convex_filter_preserves_finite_extreme_and_opposite_signed_fields() {
    let extent=[129,65];let color=layer_core::color::DocumentColor{depth:SampleDepth::F32,..Default::default()};
    let mut r=WgpuRasterizer::new_native_headless(color).unwrap();r.test.reference=true;
    for limit in [f32::MAX*0.75,f32::MAX] {
        for field in [Field::Constant([limit,-limit,limit,1.]),
            Field::Step(64,[limit,-limit,limit,1.],[-limit,limit,-limit,1.])] {
            for sigma in SIGMAS {
                let doc=gaussian_document(extent,color,[gaussian_fixture("gaussian_blur",sigma,EffectResolution::Native),original(field)]);
                crate::test_support::submit_published(&mut r, packet(doc.scene(),extent));
                let image=pixels(&r,crate::test_support::document_texture(&r));let weights=kernel(sigma);
                for x in [0,1,32,63,64,96,128] {
                    let target=expected(field,[x,32],extent,&weights);let actual=image[(32*extent[0]+x as u32) as usize];
                    assert!(actual.iter().all(|v|v.is_finite())&&(0. ..=1.).contains(&actual[3]),"{field:?} sigma={sigma} x={x}: {actual:?}");
                    for i in 0..3 {assert!((f64::from(actual[i])-target[i]).abs()/f64::from(limit)<2e-5,"{field:?} sigma={sigma} x={x}: {actual:?} expected={target:?}");}
                }
            }
        }
    }
}

#[test]
fn native_bilinear_sampling_is_convex_at_finite_rgb_extremes_on_both_axes() {
    let extent=[8,8];let color=layer_core::color::DocumentColor{depth:SampleDepth::F32,..Default::default()};
    let mut r=WgpuRasterizer::new_native_headless(color).unwrap();r.test.reference=true;
    for limit in [32.,f32::MAX*0.75,f32::MAX] {
        let mut source=original(Field::Constant([limit,-limit,limit,1.]));
        Arc::make_mut(&mut source.program).wgsl=format!(
            "fn gaussian_original_field(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{{let sign=select(-1.,1.,(u32(floor(p.x))+u32(floor(p.y)))%2u==0u);return vec4<f32>(sign*{limit:?},-sign*{limit:?},sign*{limit:?},1.);}}").into();
        for [dx,dy] in [[0f64,0.],[-0.25,0.],[0.,-0.25],[-0.25,-0.25],[0.5,0.5]] {
            let mut sampled=gaussian_fixture("gaussian_blur",0.,EffectResolution::Native);
            let program=Arc::make_mut(&mut sampled.program);
            program.entry="bilinear_probe".into();
            program.wgsl=format!("fn bilinear_probe(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{{return fx_sample(p+vec2<f32>({dx:?},{dy:?}));}}").into();
            program.passes=vec![layer_core::EffectPass {entry:program.entry.clone(),sampling:layer_core::EffectSampling::Document}].into();
            let doc=gaussian_document(extent,color,[sampled,source.clone()]);
            crate::test_support::submit_published(&mut r, packet(doc.scene(),extent));
            let actual=pixels(&r,crate::test_support::document_texture(&r))[3*8+3];
            let x=3.+dx;let y=3.+dy;let fx=x-x.floor();let fy=y-y.floor();
            let mut expected=0.;for j in 0..2 {for i in 0..2 {
                let sign=if (x.floor() as i32+i+y.floor() as i32+j)%2==0 {1.}else{-1.};
                expected+=sign*f64::from(limit)*if i==0 {1.-fx}else{fx}*if j==0 {1.-fy}else{fy};
            }}
            assert!(actual.iter().all(|v|v.is_finite()),"limit={limit} offset={dx},{dy}: {actual:?}");
            for (component,target) in actual[..3].iter().zip([expected,-expected,expected]) {
                assert!((f64::from(*component)-target).abs()/f64::from(limit)<=4.*f64::from(f32::EPSILON),"limit={limit} offset={dx},{dy}: {actual:?} expected={expected}");
            }
            assert_eq!(actual[3],1.);
        }
    }
}

#[test]
fn native_gaussian_masks_and_clipping_match_full_rebuild() {
    let extent=[1541,771];let color=layer_core::color::DocumentColor{depth:SampleDepth::F32,..Default::default()};
    let field=Field::Step(1024,[0.1,0.4,0.9,1.],[0.8,0.2,0.3,1.]);
    let mut doc=gaussian_document(extent,color,[gaussian_fixture("gaussian_blur",85.,EffectResolution::Native),original(field)]);
    let blur=doc.scene().order()[0];let content=doc.scene().order()[1];
    let owner=stack_occurrence(&mut doc,"Gaussian input",vec![content]);set_root_entries(&mut doc,vec![blur,owner]);
    let mut window=WgpuRasterizer::new_native_headless(color).unwrap();
    let mut exact=WgpuRasterizer::new_native_headless(color).unwrap();exact.test.reference=true;
    for (step,(zoom,x,clipped)) in [(0.5,-384.,false),(1.,-1000.,false),(0.125,0.,true)].into_iter().enumerate() {
        let handle=doc.scene().order()[0];
        let mask=coverage_mask(&mut doc,handle,[0, 0],None);doc.artwork.coverage.get_mut(mask).unwrap().default_coverage=0.25;
        occurrence_mut(&mut doc,0).opacity=0.6;set_attachment_at(&mut doc, 0, clipped);doc.revision+=1;
        let mut frame=packet(doc.scene(),extent);frame.view.width_px=96;frame.view.height_px=64;frame.view.document_to_surface=[zoom,0.,0.,zoom,x,-32.];
        crate::test_support::submit_published(&mut window, frame);crate::test_support::submit_published(&mut exact, frame);
        let reference=pixels(&exact,crate::test_support::document_texture(&exact));
        crate::test_support::submit_settled(&mut window, frame);
        assert_settled_pixels(&window, &reference, |fresh| crate::test_support::submit_settled(fresh, frame));
        if step==0 {let p=[1024,385];let raw=expected(field,p,extent,&kernel(85.));let original=[0.8,0.2,0.3,1.];let actual=reference[(p[1] as u32*extent[0]+p[0] as u32) as usize];for i in 0..4{let target=original[i]+0.15*(raw[i]-original[i]);assert!((f64::from(actual[i])-target).abs()<2e-5,"mask mix {actual:?} expected={target}");}}
    }
}

#[test]
fn native_gaussian_displays_bound_decoded_sources_across_support_changes() {
    let extent=[4101,1029];let color=layer_core::color::DocumentColor{depth:SampleDepth::F32,..Default::default()};
    let codes=[[26u8,102,230,255],[204,51,77,255]];
    let source=crate::test_support::depth_source(extent,SampleDepth::U8,layer_core::color::RgbSpace::Srgb,
        32<<20,|x,_|codes[usize::from(x>=2048)].map(|v|f32::from(v)/255.));
    let mut base=gaussian_document(extent,color,[]);
    let paint=paint_occurrence(&mut base,"immutable step source",Some(source));set_root_entries(&mut base,vec![paint]);
    let decoded=codes.map(|c|[0,1,2,3].map(|i|if i==3 {1.}else{layer_core::color::RgbSpace::Srgb.decode(f64::from(c[i])/255.) as f32}));
    let field=Field::Step(2048,decoded[0],decoded[1]);
    for sigma in [21.,85.] {
        let mut doc=base.clone();
        let handle=effect_occurrence(&mut doc,gaussian_fixture("gaussian_blur",sigma,EffectResolution::Native),"gaussian_blur");insert_occurrence(&mut doc,handle,0);
        let mask=coverage_mask(&mut doc,handle,[0, 0],None);doc.artwork.coverage.get_mut(mask).unwrap().default_coverage=0.25;
        let occurrence=doc.artwork.occurrences.get_mut(handle).unwrap();occurrence.opacity=0.6;set_attachment(occurrence, true);reindex(&mut doc);
        let mut exact=WgpuRasterizer::new_native_headless(color).unwrap();exact.test.reference=true;
        let mut frame=packet(doc.scene(),extent);frame.view.width_px=extent[0];frame.view.height_px=extent[1];
        submit_published(&mut exact, frame);let reference=pixels(&exact,crate::test_support::document_texture(&exact));
        let mut window=crate::memory::memory_tests::renderer_for_restore(&doc);
        crate::memory::memory_tests::declare_source_budget(&mut window, frame, 64, 16 << 20, 44 << 20);
        let uploads=window.source_tiles.borrow().upload_limit();
        submit_published(&mut window, frame);
        let actual=display_pixels(&window);assert_eq!(actual.len(),reference.len());
        let maximum=crate::test_support::max_error(&actual,&reference);
        assert!(maximum<=2e-5,"sigma={sigma} pixel error={maximum}");
        let metrics=window.metrics();
        assert!(metrics.source_upload_peak_bytes>0&&metrics.source_upload_peak_bytes<=uploads);
        assert!(metrics.source_tile_misses>=85,"all85 imported tiles must actually be decoded");
        assert!(window.scene_tiers.display.used()<=window.scene_tiers.display.limit(),"decoded sources stay within the display tier");
        for x in [2047,2048,2049,3071,3072,4099] {
            let expected=expected(field,[x,514],extent,&kernel(sigma));let input=if x<2048 {decoded[0]}else{decoded[1]};
            let actual=actual[(514*extent[0]+x as u32) as usize];
            for i in 0..4 {let target=f64::from(input[i])+0.15*(expected[i]-f64::from(input[i]));
                assert!((f64::from(actual[i])-target).abs()<=2e-5,"independent seam[{x}] sigma={sigma} actual={actual:?} expected={target}");}
        }
    }
}

#[test]
fn native_and_reduced_gaussian_preparation_variants_do_not_overwrite_each_other() {
    let extent=[1029,517];let color=layer_core::color::DocumentColor{depth:SampleDepth::F32,..Default::default()};
    let mut doc=gaussian_document(extent,color,[gaussian_fixture("gaussian_blur",85.,EffectResolution::Display),original(Field::Step(256,[0.1,0.2,0.3,1.],[0.8,0.4,0.2,1.]))]);
    let mut reused=WgpuRasterizer::new_native_headless(color).unwrap();
    for (sigma,level) in [(85.,0),(85.,1),(85.,2),(85.,3),(64.,3),(64.,0),(120.,0),(120.,1),(512.,2),(85.,2),(85.,0)] {
        set_effect_at(&mut doc,0,"sigma",EffectValue::Number(sigma));let side=(1<<level) as f32;
        reused.scale_display=None;
        let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view.document_to_surface=[1./side,0.,0.,1./side,0.,0.];
        crate::test_support::submit_published(&mut reused, frame);let mut fresh=WgpuRasterizer::new_native_headless(color).unwrap();crate::test_support::submit_published(&mut fresh, frame);
        let error=crate::test_support::max_error(&display_pixels(&reused),&display_pixels(&fresh));
        assert!(error<2e-5,"Gaussian prepared variant sigma={sigma} level={level} differs from fresh {error}");
        let size=reused.scale_display.as_ref().unwrap().plan.size;let step=1<<level;
        assert_points(&display_pixels(&reused),size,Field::Step(256/step,[0.1,0.2,0.3,1.],[0.8,0.4,0.2,1.]),
            sigma/side,&[[256/step-1,258/step],[256/step,258/step],[512/step,258/step]]);
    }
}


#[test]
fn every_gaussian_consumer_matches_discrete_step_reference_across_the_admitted_range() {
    let extent=[517,517];let left=[0.1,0.1,0.1,1.];let right=[0.8,0.8,0.8,1.];
    let field=Field::Step(256,left,right);
    let encode=|v:f64|if v<=0.0031308 {12.92*v}else{1.055*v.powf(1./2.4)-0.055};
    let decode=|v:f64|if v<=0.04045 {v/12.92}else{((v+0.055)/1.055).powf(2.4)};
    let color=layer_core::color::DocumentColor{depth:SampleDepth::F32,..Default::default()};
    let mut r=WgpuRasterizer::new_native_headless(color).unwrap();r.test.reference=true;
    for id in CONSUMERS {
        let mut maximum=0_f64;
        for sigma in SIGMAS {
            let mut doc=gaussian_document(extent,color,[gaussian_fixture(id,sigma,EffectResolution::Native),original(field)]);
            if id!="gaussian_blur" && id!="pencil" {set_effect_at(&mut doc,0,"amount",EffectValue::Number(61.));}
            if id=="bloom" || id=="unsharp_mask" {set_effect_at(&mut doc,0,"threshold",EffectValue::Number(0.));}
            if id=="pencil" {set_effect_at(&mut doc,0,"contrast",EffectValue::Number(23.));}
            crate::test_support::submit_published(&mut r, packet(doc.scene(),extent));
            let image=pixels(&r,crate::test_support::document_texture(&r));
            let weights=kernel(sigma);
            for x in [1,128,255,256,384,515] {
                let p=[x,258];let input=f64::from(if x<256{left[0]}else{right[0]});
                let blurred=expected(field,p,extent,&weights)[0];
                let target=match id {
                    "gaussian_blur"=>blurred,
                    "unsharp_mask"=>{let detail=input-blurred;let t=(detail.abs()*3_f64.sqrt()/0.02).clamp(0.,1.);input+detail*0.61*t*t*(3.-2.*t)},
                    "high_pass"=>decode(0.5+0.61*(encode(input)-encode(blurred))),
                    "bloom"=>input+0.61*blurred,
                    "soft_focus"=>input+0.61*(blurred-input).max(0.),
                    "pencil"=>{let ratio=((encode(input)+0.01)/(encode(blurred)+0.01)).clamp(0.,1.);let ink=1.-ratio.powf(1.+23.*0.12);decode(0.97+(0.07-0.97)*ink)},
                    _=>unreachable!(),
                };
                let actual=image[(p[1] as u32*extent[0]+x as u32) as usize];
                let error=(f64::from(actual[0])-target).abs();maximum=maximum.max(error);
                assert!(error<2e-5,"{id} sigma={sigma} x={x} actual={actual:?} expected red={target}");
                if id=="gaussian_blur" {assert!((actual[3]-1.).abs()<2e-5,"normalized Gaussian coverage");}
                else {assert_eq!(actual[3],1.,"{id} opaque input coverage");}
            }
        }
        println!("Gaussian consumer {id} maximum selected red error={maximum}");
    }
}

}

#[test]
fn animated_filters_move_on_the_reduced_grid_and_match_native_reduction() {
    let extent = [1024, 768];
    let detail = |v: &[[f32; 4]], width: usize| (width + 1..v.len() - width - 1).flat_map(|i| (0..3).map(move |c|
        (4. * v[i][c] - v[i - 1][c] - v[i + 1][c] - v[i - width][c] - v[i + width][c]).powi(2))).sum::<f32>().sqrt();
    for id in ["film_grain", "ripple", "rainy_glass", "vhs", "crt", "heat_haze", "iridescence", "domain_warp"] {
        let mut doc = document_at(extent);
        paint_mut(&mut doc, 0).base = Some(layer_core::authored::PaintBase::new((rgba8_source(extent, |x, y| {
            let check = ((x / 24 + y / 24) % 2) as u8;
            [(x / 4) as u8 / (1 + check), (y / 3) as u8, 200 - 120 * check, 255]
        })).into()));
        let current = effect(&mut doc, id); insert_occurrence(&mut doc, current, 0);
        if id == "film_grain" { set_effect_value(&mut doc, current, "animate", EffectValue::Toggle(true)); }
        let mut reduced = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut native = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        native.test.exact_display = true;
        let mut frames = Vec::new();
        for time in [1.25, 1.6] {
            let mut frame = packet(doc.scene(), extent);
            frame.time_seconds = time;
            frame.view.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
            submit_published(&mut reduced, frame); submit_published(&mut native, frame);
            let plan = reduced.scale_display.as_ref().unwrap().plan;
            assert_eq!(plan.level, 2, "{id}");
            let (a, b) = (display_pixels(&reduced), display_pixels(&native));
            let error = a.iter().zip(&b).map(|(x, y)| (0..3).map(|c| (x[c] - y[c]).abs()).sum::<f32>()).sum::<f32>() / (3 * a.len()) as f32;
            let ratio = detail(&a, plan.size[0] as usize) / detail(&b, plan.size[0] as usize);
            assert!(error < 0.01 && (0.8..1.25).contains(&ratio), "{id} on the reduced grid: error {error}, detail ratio {ratio}");
            frames.push(a);
        }
        assert_ne!(frames[0], frames[1], "{id} moves on the reduced grid");
    }
}

#[test]
fn a_playing_filter_redraws_its_pages_instead_of_adding_new_ones() {
    let extent = [1024, 768];
    for id in ["vhs", "ripple"] {
        let mut doc = document_at(extent);
        paint_mut(&mut doc, 0).base = Some(layer_core::authored::PaintBase::new((rgba8_source(extent, |x, y| [(x / 4) as u8, (y / 3) as u8, 90, 255])).into()));
        let current = effect(&mut doc, id); insert_occurrence(&mut doc, current, 0);
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut frame = packet(doc.scene(), extent);
        let mut shown = Vec::new();
        for time in [0.5, 0.75, 1., 1.25] {
            frame.time_seconds = time;
            submit_published(&mut r, frame);
            let pages = r.scale_display.as_ref().unwrap().pages.lock().unwrap().bytes();
            shown.push((display_pixels(&r), pages));
        }
        for pair in shown[1..].windows(2) {
            assert!(pair[0].0 != pair[1].0, "{id} plays");
            assert_eq!(pair[0].1, pair[1].1, "{id} keeps its page memory while it plays");
        }
    }
}

#[test]
fn a_playing_filter_reuses_the_window_textures_of_the_filters_below_it() {
    let extent = [960, 540];
    let mut doc = document_at(extent);
    paint_mut(&mut doc, 0).base = Some(layer_core::authored::PaintBase::new((rgba8_source(extent, |x, y| [(x / 8) as u8, (y / 5) as u8, 90, if x < 500 { 255 } else { 0 }])).into()));
    for (id, key, value) in [("gaussian_blur", "sigma", 24.), ("motion_blur", "distance", 32.)] {
        let blur = effect(&mut doc, id);
        set_effect_value(&mut doc, blur, key, EffectValue::Number(value));
        insert_occurrence(&mut doc, blur, 0);
        doc.artwork.occurrences.get_mut(blur).unwrap().attachment = layer_core::Attachment::Effect;
    }
    let playing = effect(&mut doc, "vhs"); insert_occurrence(&mut doc, playing, 0);
    let color = doc.composition().color;
    let mut frame = packet(doc.scene(), extent);
    frame.view.document_to_surface = [0.45, 0., 0., 0.45, 0., 0.];
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let textures = |r: &WgpuRasterizer| r.scene.as_ref().unwrap().images.textures().into_iter().collect::<std::collections::HashSet<_>>();
    let mut held = Vec::new();
    for step in 0..6 {
        frame.time_seconds = step as f32 / 30.;
        submit_published(&mut r, frame);
        held.push(textures(&r));
    }
    assert!(!held[1].is_empty(), "the window textures of the blurs are gone after a frame");
    assert!(held[2..].iter().all(|now| *now == held[1]), "each frame replaces window textures: {:?}", held.iter().map(|now| now.difference(&held[1]).count()).collect::<Vec<_>>());
    let mut fresh = WgpuRasterizer::new_native_headless(color).unwrap();
    submit_published(&mut fresh, frame);
    assert_eq!(display_pixels(&r), display_pixels(&fresh), "reused window textures keep the picture");
}

#[test]
fn a_drawing_comes_to_rest_while_its_filter_stands_still() {
    let extent = [700, 500];
    for id in ["vhs", "ripple"] {
        let mut doc = document_at(extent);
        paint_mut(&mut doc, 0).base = Some(layer_core::authored::PaintBase::new((rgba8_source(extent, |x, y| [(x / 8) as u8, (y / 5) as u8, 90, 255])).into()));
        let current = effect(&mut doc, id); insert_occurrence(&mut doc, current, 0);
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        crate::test_support::pace(&mut r);
        let mut frame = packet(doc.scene(), extent);
        let mut submit = |r: &mut WgpuRasterizer, step: usize| {
            frame.time_seconds = step as f32 / 30.;
            frame.composite_all = step == 0;
            crate::test_support::submit_ready(r, frame).unwrap();
        };
        for step in 0..4 { submit(&mut r, step); }
        let rests = (0..64).any(|_| {
            submit(&mut r, 3);
            !r.outstanding_terms().iter().any(|(_, state)| *state == crate::frame_demand::Outstanding::Runnable)
        });
        assert!(rests, "{id} stands still, but the drawing keeps asking for frames: {:?}", r.outstanding_terms());
    }
}

#[test]
fn an_opened_drawing_shows_while_a_filter_plays_in_a_view_of_its_corner() {
    let extent = [1536, 768];
    let mut doc = document_at(extent);
    paint_mut(&mut doc, 0).base = Some(layer_core::authored::PaintBase::new((rgba8_source(extent, |x, y| [(x / 8) as u8, (y / 5) as u8, 90, 255])).into()));
    let current = effect(&mut doc, "vhs"); insert_occurrence(&mut doc, current, 0);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    crate::test_support::pace(&mut r);
    let mut frame = packet(doc.scene(), extent);
    frame.view.width_px = 700; frame.view.height_px = 700;
    frame.view.document_to_surface = [1., 0., 0., 1., 0., 0.];
    let shown = (0..64).any(|step| {
        frame.time_seconds = step as f32 / 30.;
        frame.composite_all = step == 0;
        crate::test_support::submit_ready(&mut r, frame).unwrap();
        r.showing_drawing()
    });
    assert!(shown && r.showing_whole_drawing(), "the filter's steps cover the view, but the drawing never counts as shown");
}

fn walked_scratch(cache: &Cache) -> u64 {
    cache.output.iter().chain(&cache.exact_tile).map(|image| texture_bytes(&image.texture)).sum::<u64>()
        + cache.overview.iter().chain(&cache.previous).map(|cache| walked_scratch(cache)).sum::<u64>()
}

#[test]
fn scene_counters_match_a_structure_walk_after_seeded_allocations_and_frees() {
    let extent = [517, 259];
    let mut doc = document_at(extent);
    paint_mut(&mut doc, 0).base = Some(layer_core::authored::PaintBase::new(rgba8_source(extent, |x, y| [(x % 251) as u8, (y % 241) as u8, 90, 200]).into()));
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut blurs = Vec::new();
    let mut seed = 0x9e37_79b9_u32;
    for step in 0..24 {
        seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5;
        match seed % 5 {
            0 | 1 => { let blur = effect(&mut doc, "gaussian_blur"); set_effect_value(&mut doc, blur, "sigma", EffectValue::Number((seed % 23 + 1) as f32)); insert_occurrence(&mut doc, blur, 0); blurs.push(blur); }
            2 if !blurs.is_empty() => { let blur = blurs.swap_remove(seed as usize % blurs.len()); remove_occurrence(&mut doc, blur); }
            3 => { if let Some(&blur) = blurs.first() { set_effect_value(&mut doc, blur, "sigma", EffectValue::Number((seed % 31 + 1) as f32)); } }
            _ => { if let Some(scene) = r.scene.as_ref() { scene.valid.store(false, std::sync::atomic::Ordering::Release); } }
        }
        let mut frame = packet(doc.scene(), extent);
        let scale = 1. / (1 << ((seed >> 8) % 3)) as f32;
        frame.view.document_to_surface = [scale, 0., 0., scale, 0., 0.];
        frame.composite_all = seed & 64 != 0;
        if seed & 128 != 0 { crate::memory::memory_tests::legacy_scene_frame(&mut r, frame); } else { submit_published(&mut r, frame); }
        let scene = r.scene.as_ref().unwrap();
        let [counted, walked] = [scene.usage(), scene.walked_usage()];
        let [objects, walked_objects] = scene.object_gpu();
        let display_scratch = r.scale_display.as_ref().map_or(0, walked_scratch);
        assert_eq!([counted.working, counted.ram, counted.pinned, objects], [walked.working + display_scratch, walked.ram, walked.pinned, walked_objects], "step {step}");
    }
}

#[test]
fn admissions_count_every_live_scene_of_the_renderer() {
    let extent = [517, 259];
    let doc = document_at(extent);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    submit_published(&mut r, packet(doc.scene(), extent));
    let working = |r: &WgpuRasterizer| r.scene.as_ref().unwrap().usage().working;
    let before = working(&r);
    let preview = crate::scene::Scene::new(&r).unwrap();
    assert_eq!(working(&r), before + preview.walked_usage().working, "a live secondary Scene counts against the renderer");
    drop(preview);
    assert_eq!(working(&r), before);
    let report = r.current_display_memory_report().gpu_bytes;
    let taken = r.scene.take();
    assert_eq!(r.current_display_memory_report().gpu_bytes, report, "a Scene taken out of the renderer still counts");
    r.scene = taken;
}

#[test]
fn an_analysis_guide_that_lands_without_an_edit_repaints_the_display_like_a_renderer_that_had_it_first() {
    use layer_core::{ArtworkQuery,ArtworkSource};
    for (id,key) in [("shadows_highlights","shadows"),("clarity","amount"),("dehaze","amount")] {
        let mut doc=crate::artwork_sample_tests::document_in([256,256],layer_core::color::RgbSpace::Srgb,
            |x,y|if (x/32+y/32)%2==0 {[0.9,0.85,0.8,1.]}else {[0.05,0.08,0.1,1.]});
        let mut adjustment=EffectInstance::new(crate::tests::fixture(id).program());adjustment.set(key,EffectValue::Number(80.)).unwrap();
        let target=crate::artwork_sample_tests::insert_effect(&mut doc,adjustment,0);
        let frame=FramePacket {composite_all:false,..packet(doc.scene(),doc.composition().size)};
        let guided=|r:&mut WgpuRasterizer| {
            let query=ArtworkQuery::new(&doc,ArtworkSource::EffectInput(target));
            let candidate=pollster::block_on(r.snapshot_gpu().effect_analysis(query,crate::snapshot::CaptureControl::default())).unwrap();
            r.apply_effect_analysis(candidate);
        };
        let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        crate::test_support::submit_settled(&mut r,frame);
        let fallback=display_pixels(&r);
        guided(&mut r);
        crate::test_support::submit_settled(&mut r,frame);
        let mut cold=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        guided(&mut cold);
        crate::test_support::submit_settled(&mut cold,frame);
        let expected=display_pixels(&cold);
        assert!(crate::test_support::max_error(&fallback,&expected)>1e-3,"{id}: the guide changes the picture");
        let error=crate::test_support::max_error(&display_pixels(&r),&expected);
        assert!(error<1e-4,"{id}: the display after its guide lands differs from a renderer that had the guide first by {error}");
    }
}
