use super::*;
use crate::test_support::{submit_encoded, wait_until};

#[test]
fn correction_gather_larger_than_decoded_cache_restarts_after_discard_and_source_change() {
    correction_progress(CorrectionChange::Discard);
}

#[test]
fn correction_gather_restarts_when_input_scope_changes_without_a_revision() {
    correction_progress(CorrectionChange::Scope);
}

#[test]
fn correction_gather_restarts_when_input_opacity_changes_without_a_revision() {
    correction_progress(CorrectionChange::Opacity);
}

#[test]
fn correction_gather_finishes_with_repeated_identical_transform_damage() {
    correction_progress(CorrectionChange::RepeatedDamage);
}

#[test]
fn cold_correction_gather_finishes_resident_pages_and_requests_the_next() {
    use crate::scene::scale::tests::source_progress::{photo, EXTENT};
    use crate::tests::native_effects::{insert_effect, refresh};
    use layer_core::{EffectInstance, EffectValue};
    let mut doc = photo(0);
    let mut filter = EffectInstance::new(crate::tests::fixture("gaussian_blur").program());
    filter.set("sigma", EffectValue::Number(0.)).unwrap();
    insert_effect(&mut doc, filter);
    let root = doc.composition().result;
    doc.artwork.stacks.get_mut(root).unwrap().entries.swap(0, 1);
    refresh(&mut doc);
    let mut r = crate::memory::memory_tests::renderer_for_restore(&doc);
    let frame = layer_render::FramePacket { blend_space: layer_core::BlendSpace::Linear, ..crate::test_support::packet(doc.scene(), EXTENT) };
    crate::memory::memory_tests::declare_source_budget(&mut r, frame, 1024, 64 << 20, 1004 << 20);
    let mut scene = Scene::new(&r).unwrap();
    let full = PixelRect::full(EXTENT);
    let window = DocRect { min: [0; 2], max: EXTENT.map(i64::from) };
    let pages = page_coordinates(full).count();
    let mut attempts = 0;
    loop {
        let result = submit_encoded(&mut r, |r, encoder| {
            let frame = layer_render::FramePacket { blend_space: layer_core::BlendSpace::Linear, ..crate::test_support::packet(doc.scene(), EXTENT) };
            scene.prepare_region(r, frame, (full, window), full, false, encoder)
        });
        attempts += 1;
        match result {
            Ok(()) => break,
            Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_)) => {}
            Err(error) => panic!("{error}"),
        }
        assert!(2 * attempts < pages, "a gather attempt must finish every page whose decode arrived and request more than one page");
        crate::test_support::complete(&r);
        crate::test_support::settle_decodes(&mut r);
        pollster::block_on(scene.prepare_capture_work_async(&mut r)).unwrap();
    }
    assert!(attempts > 1, "the photo starts cold");
}

#[test]
fn an_ordered_correction_resumes_each_pending_page_with_its_own_inputs() {
    use crate::tests::native_effects::{insert_effect,refresh};
    use layer_core::{EffectInstance,EffectValue};
    let extent=[2*PAGE_SIZE,PAGE_SIZE];
    let color=|x:u32,y:u32|[if x<PAGE_SIZE {19}else {203},((x*17+y*31)%251) as u8,(y*13%239) as u8,255];
    let source=layer_core::color::source::rgba8_source(extent,color);
    let mut doc=crate::scene::scale::tests::document_at(extent);
    doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().color.depth=layer_core::color::SampleDepth::F32;
    doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().blend=layer_core::BlendSpace::Linear;
    let layer_core::SourceTarget::Paint(paint)=doc.active_target().unwrap() else {unreachable!()};
    doc.artwork.paint.get_mut(paint).unwrap().base=Some(layer_core::PaintBase::new(source.clone().into()));
    let mut filter=EffectInstance::new(crate::tests::fixture("gaussian_blur").program());
    filter.set("sigma",EffectValue::Number(0.)).unwrap();
    let effect=insert_effect(&mut doc,filter);
    let root=doc.composition().result;
    doc.artwork.stacks.get_mut(root).unwrap().entries.swap(0,1);refresh(&mut doc);
    let gate=crate::test_support::GatedStore::new(&layer_core::Editor::new(doc.clone()).retained_tiles(),false);
    let mut r=crate::memory::memory_tests::renderer_for_restore(&doc);
    let frame=layer_render::FramePacket {blend_space:layer_core::BlendSpace::Linear,..crate::test_support::packet(doc.scene(),extent)};
    crate::memory::memory_tests::declare_source_budget(&mut r,frame,8,16<<20,64<<20);
    assert!(r.source_tiles.borrow().free_slots()>=2);
    let mut scene=Scene::new(&r).unwrap();scene.ordered=true;
    compile_correction(&r,&mut scene,frame,effect);
    let full=PixelRect::full(extent);let window=DocRect::from(full);
    submit_encoded(&mut r,|r,encoder| {
        let result=scene.prepare_region(r,frame,(full,window),full,false,encoder);
        assert!(matches!(result,Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_))),"both source pages begin pending: {result:?}");
        let gather=scene.images.stages.iter().find(|stage|stage.id==effect).and_then(|stage|stage.input_gather.as_ref()).expect("the two-page effect input is being gathered");
        assert_eq!(gather.pages.iter().copied().collect::<Vec<_>>(),vec![[0,0],[1,0]],"neither page may have committed while delivery is gated");
        let queue=&r.moving_decode.as_ref().expect("both missing pages request decoding").1;
        let identity=Arc::as_ptr(&source) as usize;
        assert_eq!(queue.requested_image_tiles(),vec![(identity,[0,0]),(identity,[1,0])],"the regression requires two distinct pending input owners");
        assert!(!queue.ready(),"delivery remains gated for both pages");
    });crate::test_support::complete(&r);
    gate.gate.entered();gate.gate.release();crate::test_support::settle_decodes(&mut r);
    wait_until("both delivered correction pages must finish",|| {
        let result=submit_encoded(&mut r,|r,encoder| {
            r.drain_image_decodes(encoder).unwrap();
            scene.prepare_region(r,frame,(full,window),full,false,encoder)
        });crate::test_support::complete(&r);
        match result {Ok(())=>Ok(()),Err(pending@(GpuRasterError::NotReady|GpuRasterError::Waiting(_)))=>{crate::test_support::settle_decodes(&mut r);Err(pending)},Err(error)=>panic!("{error}")}
    });
    let stage=scene.images.stages.iter().find(|stage|stage.id==effect).unwrap();
    assert!(stage.output_valid && stage.input_gather.is_none());
    let pixels=crate::test_support::float_pixels(&r,&stage.output.as_ref().unwrap().texture);
    assert_eq!(pixels.len(),(extent[0]*extent[1]) as usize);
    for (index,pixel) in pixels.iter().enumerate() {
        let rgba=color(index as u32%extent[0],index as u32/extent[0]);
        let expected=rgba.map(|code|doc.composition().color.space.decode(f64::from(code)/255.) as f32);
        for channel in 0..4 {assert!((pixel[channel]-expected[channel]).abs()<2e-6,"pixel {index}: {pixel:?} != {expected:?}");}
    }
}

#[derive(Clone, Copy)]
enum CorrectionChange { Discard, Scope, Opacity, RepeatedDamage }

const KEPT_PAGE: [f32; 4] = [0.125, 0.25, 0.5, 1.];

fn compile_correction(r: &WgpuRasterizer, scene: &mut Scene, frame: layer_render::FramePacket<'_>, effect: OccurrenceHandle) {
    pollster::block_on(compile::Needs::capture_scene(r, frame.scene, false).prepare(&r.compilation)).unwrap();
    pollster::block_on(r.compilation.prepare_all([r.scene_pipelines.source.for_format(wgpu::TextureFormat::Rgba8Unorm)])).unwrap();
    for pass in 0..frame.scene.effect(effect).unwrap().program.passes.len().max(1) {
        scene.effects.prepare(r, frame.scene, &[effect], effects::Execution::Image(pass), frame.time_seconds, 0, frame.blend_space).unwrap();
    }
    pollster::block_on(scene.effects.needs().prepare(&r.compilation)).unwrap();
}

fn correction_progress(change: CorrectionChange) {
    use crate::scene::scale::tests::source_progress::{photo, color, EXTENT};
    use crate::tests::native_effects::{insert_effect, refresh};
    use layer_core::{EffectInstance, EffectValue};
    let mut doc = photo(0);
    let mut filter = EffectInstance::new(crate::tests::fixture("gaussian_blur").program());
    filter.set("sigma", EffectValue::Number(0.)).unwrap();
    let effect = insert_effect(&mut doc, filter);
    let root = doc.composition().result;
    doc.artwork.stacks.get_mut(root).unwrap().entries.swap(0, 1);
    refresh(&mut doc);
    assert!(doc.scene().order().iter().all(|handle| doc.scene().object_layer(*handle).is_none()));
    let mut r = crate::memory::memory_tests::renderer_for_restore(&doc);
    assert_ne!(r.adapter.get_info().device_type, wgpu::DeviceType::Cpu);
    let frame = layer_render::FramePacket { blend_space: layer_core::BlendSpace::Linear, ..crate::test_support::packet(doc.scene(), EXTENT) };
    crate::memory::memory_tests::declare_source_budget(&mut r, frame, 64, 16 << 20, 44 << 20);
    assert!(r.source_tiles.borrow().free_slots() >= 64);
    let mut scene = Scene::new(&r).unwrap();
    compile_correction(&r, &mut scene, frame, effect);
    let full = PixelRect::full(EXTENT);
    let target = doc.active_target().unwrap();
    let layer_core::SourceTarget::Paint(paint) = target else { unreachable!() };
    if matches!(change, CorrectionChange::RepeatedDamage) {
        r.transform_damage.push((target, full));
    }
    let window = DocRect { min: [0; 2], max: EXTENT.map(i64::from) };
    let source = doc.artwork.paint.get(paint).unwrap().base.as_ref().unwrap().image.storage();
    submit_encoded(&mut r, |r, encoder| {
        let decoded = crate::prepare_image_tile(source, [0, 0], r.device.working_space(), &r.device.source_samples, None).unwrap();
        Scene::decode_prepared_for(r, encoder, source, [0, 0], decoded, crate::scene::sources::SourceUse::Exact, crate::residency::Class::Visible).unwrap();
    });
    crate::test_support::complete(&r);
    let held = crate::test_support::GatedStore::new(&layer_core::Editor::new(doc.clone()).retained_tiles(), false);
    let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
    let result = scene.prepare_region(&mut r, frame, (full, window), full, false, &mut encoder);
    assert!(matches!(result, Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_))), "{result:?}");
    r.uploads.finish(&encoder);
    let pages = page_coordinates(full).count();
    let gather = scene.images.stages.iter().find(|stage| stage.id == effect).and_then(|stage| stage.input_gather.as_ref())
        .expect("the held pages keep the correction gathering");
    assert!(gather.pages.len() == pages - 1 && !gather.pages.contains(&[0, 0]),
        "only the decoded page may commit while the others are held: {:?}", gather.pages);
    if matches!(change, CorrectionChange::Discard) {
        drop(encoder);
        assert!(!scene.valid.load(std::sync::atomic::Ordering::Acquire));
    } else {
        encoder.submit(&r.queue);
        crate::test_support::complete(&r);
        assert!(scene.valid.load(std::sync::atomic::Ordering::Acquire));
    }
    let revision = doc.revision;
    match change {
        CorrectionChange::Discard => {
            let source = layer_core::color::source::rgba8_source(EXTENT, |x, y| color(x, y, 17));
            doc.artwork.paint.get_mut(paint).unwrap().base = Some(layer_core::PaintBase::new(source.into()));
            doc.revision += 1;
        }
        CorrectionChange::Scope => {
            let source = layer_core::color::source::rgba8_source(EXTENT, |x, y| color(x, y, 17));
            let added = crate::tests::native_effects::insert_source(&mut doc, "Replacement input", source);
            let root = doc.composition().result;
            let entries = &mut doc.artwork.stacks.get_mut(root).unwrap().entries;
            entries.retain(|handle| *handle != added);
            entries.insert(1, added);
            refresh(&mut doc);
        }
        CorrectionChange::Opacity => {
            let source = doc.scene().order()[1];
            doc.artwork.occurrences.get_mut(source).unwrap().opacity = 0.5;
            refresh(&mut doc);
        }
        CorrectionChange::RepeatedDamage => {
            let committed = &scene.images.stages.iter().find(|stage| stage.id == effect).unwrap().input.as_ref().unwrap().texture;
            let texels: Vec<_> = (0..PAGE_SIZE * PAGE_SIZE).flat_map(|_| KEPT_PAGE.into_iter().flat_map(f32::to_le_bytes)).collect();
            r.queue.write_texture(committed.as_image_copy(), &texels,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(PAGE_SIZE * 16), rows_per_image: Some(PAGE_SIZE) },
                wgpu::Extent3d { width: PAGE_SIZE, height: PAGE_SIZE, depth_or_array_layers: 1 });
        }
    }
    if !matches!(change, CorrectionChange::Discard) { assert_eq!(doc.revision, revision); }
    held.gate.entered();
    held.gate.release();
    let frame = layer_render::FramePacket { blend_space: layer_core::BlendSpace::Linear, ..crate::test_support::packet(doc.scene(), EXTENT) };
    let mut remaining = if matches!(change, CorrectionChange::RepeatedDamage) { pages - 1 } else { pages };
    wait_until("the changed correction must finish its remaining input pages", || {
        let result = submit_encoded(&mut r, |r, encoder| {
            r.drain_image_decodes(encoder).unwrap();
            scene.prepare_region(r, frame, (full, window), full, false, encoder)
        });
        crate::test_support::complete(&r);
        if let Some(gather) = scene.images.stages.iter().find(|stage| stage.id == effect).and_then(|stage| stage.input_gather.as_ref()) {
            assert_eq!(gather.revision, doc.revision);
            assert!(gather.pages.len() <= remaining, "a committed input prefix was restarted: {} > {remaining}", gather.pages.len());
            remaining = gather.pages.len();
        }
        match result {
            Ok(()) => Ok(()),
            Err(GpuRasterError::NotReady|GpuRasterError::Waiting(_)) => { crate::test_support::settle_decodes(&mut r); Err(remaining) }
            Err(error) => panic!("{error}"),
        }
    });
    let stage = scene.images.stages.iter().find(|stage| stage.id == effect).unwrap();
    assert!(stage.output_valid && stage.input_gather.is_none());
    let pixels = crate::test_support::float_pixels(&r, &stage.output.as_ref().unwrap().texture);
    assert_eq!(pixels.len(), EXTENT[0] as usize * EXTENT[1] as usize);
    let seed = if matches!(change, CorrectionChange::Discard | CorrectionChange::Scope) { 17 } else { 0 };
    let alpha = if matches!(change, CorrectionChange::Opacity) { 0.5 } else { 1. };
    let mut palette: Vec<[f32; 4]> = (0..80).map(|tile| {
        let rgba = color(tile % 10 * PAGE_SIZE, tile / 10 * PAGE_SIZE, seed);
        std::array::from_fn(|c| if c == 3 { alpha } else { alpha * doc.composition().color.space.decode(f64::from(rgba[c]) / 255.) as f32 })
    }).collect();
    if matches!(change, CorrectionChange::RepeatedDamage) { palette[0] = KEPT_PAGE; }
    for (index, pixel) in pixels.iter().enumerate() {
        let x = index as u32 % EXTENT[0]; let y = index as u32 / EXTENT[0];
        let expected = palette[(x / PAGE_SIZE + 10 * (y / PAGE_SIZE)) as usize];
        for c in 0..4 { assert!((pixel[c] - expected[c]).abs() < 2e-6, "changed correction pixel {index}: {pixel:?} != {expected:?}"); }
    }
}

#[test]
fn independent_pointwise_tiles_share_a_compute_pass() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut scene = Scene::new(&r).unwrap();
    let image = Image::new(&r, display_mips::Plan::at([PAGE_SIZE; 2], 0), "pointwise source");
    let color = [0.2_f32, 0.1, 0.05, 0.5];
    let bytes: Vec<_> = (0..PAGE_SIZE * PAGE_SIZE).flat_map(|_| color.into_iter().flat_map(f32::to_le_bytes)).collect();
    r.queue.write_texture(image.texture.as_image_copy(), &bytes,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(PAGE_SIZE * 16), rows_per_image: Some(PAGE_SIZE) }, image.texture.size());
    let outputs: Vec<_> = [Convert::None, Convert::Encode, Convert::Decode].into_iter().map(|convert| {
        let output = scene.alloc(&r, wgpu::Color::TRANSPARENT).unwrap();
        scene.draw(&r, output, image.view.clone(), None, [0., 0., PAGE_SIZE as f32, PAGE_SIZE as f32],
            [1., 1., 0., 0.], false, convert);
        (output, convert)
    }).collect();
    submit_encoded(&mut r, |r, encoder| {
        pollster::block_on(scene.prepare_capture_work_async(r)).unwrap();
        scene.encode_jobs(r, encoder).unwrap();
        assert_eq!(encoder.pass_count(), 1);
    });
    for (output, convert) in outputs {
        let result = crate::layer_tests::page_bytes(&r, &scene.pool[output].texture);
        let expected: [f64; 4] = std::array::from_fn(|i| {
            let value = f64::from(color[i]);
            if i == 3 { return value; }
            match convert {
                Convert::Encode => layer_core::color::RgbSpace::Srgb.encode(value * 2.) * 0.5,
                Convert::Decode => layer_core::color::RgbSpace::Srgb.decode(value * 2.) * 0.5,
                _ => value,
            }
        });
        for pixel in result.as_chunks::<16>().0 { for (bytes, value) in pixel.as_chunks::<4>().0.iter().zip(expected) {
            assert!((f64::from(f32::from_le_bytes(*bytes)) - value).abs() < 2e-6);
        } }
    }
}

#[test]
fn normal_composition_converts_in_its_final_destination() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut scene = Scene::new(&r).unwrap();
    let color = [0.2_f32, 0.1, 0.05, 0.5];
    let image = Image::new(&r, display_mips::Plan::at([PAGE_SIZE; 2], 0), "normal source");
    let bytes: Vec<_> = (0..PAGE_SIZE * PAGE_SIZE).flat_map(|_| color.into_iter().flat_map(f32::to_le_bytes)).collect();
    r.queue.write_texture(image.texture.as_image_copy(), &bytes,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(PAGE_SIZE * 16), rows_per_image: Some(PAGE_SIZE) }, image.texture.size());
    for count in [1, 2] {
        scene.begin_frame();
        let output = scene.alloc(&r, wgpu::Color::TRANSPARENT).unwrap();
        let mut output = scene.own(output);
        for _ in 0..count {
            scene.fold(&r, &mut output, fold::Layer { base: Some(image.view.clone()), overlay: None, mask: None, opacity: 0.7, coverage: 1., source: Default::default() }, Convert::Encode).unwrap();
        }
        let output = scene.keep(output);
        let output = scene.converted(&r, output, Convert::DecodeStore).unwrap();
        assert_eq!(scene.jobs.iter().filter(|j| matches!(j, Job::Draw { .. } | Job::Fold(_))).count(), 1,
            "normal layers and their output conversion require one destination write");
        submit_encoded(&mut r, |r, encoder| {
            pollster::block_on(scene.prepare_capture_work_async(r)).unwrap();
            scene.encode_jobs(r, encoder).unwrap();
        });
        let alpha = 1. - (1. - f64::from(color[3]) * 0.7).powi(count);
        let expected = [f64::from(color[0]) * 2. * alpha, f64::from(color[1]) * 2. * alpha, f64::from(color[2]) * 2. * alpha, alpha];
        let result = crate::layer_tests::page_bytes(&r, &scene.pool[output].texture);
        for pixel in result.as_chunks::<16>().0 { for (bytes, value) in pixel.as_chunks::<4>().0.iter().zip(expected) {
            assert!((f64::from(f32::from_le_bytes(*bytes)) - value).abs() < 2e-6);
        } }
        scene.free(output);
    }
}

#[test]
fn complete_compute_composition_replaces_the_clear_but_partial_writes_preserve_it() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut scene = Scene::new(&r).unwrap();
    let image = Image::new(&r, display_mips::Plan::at([PAGE_SIZE; 2], 0), "composition source");
    let color = [0.2_f32, 0.1, 0.05, 0.5];
    let bytes: Vec<_> = (0..PAGE_SIZE * PAGE_SIZE).flat_map(|_| color.into_iter().flat_map(f32::to_le_bytes)).collect();
    r.queue.write_texture(image.texture.as_image_copy(), &bytes,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(PAGE_SIZE * 16), rows_per_image: Some(PAGE_SIZE) },
        image.texture.size());
    for width in [PAGE_SIZE, PAGE_SIZE / 2] {
        scene.begin_frame();
        let output = scene.alloc(&r, wgpu::Color { r: 0.3, g: 0.4, b: 0.6, a: 1. }).unwrap();
        let region = PixelRect::new(0, 0, width, PAGE_SIZE);
        scene.draw(&r, output, image.view.clone(), None, [0., 0., width as f32, PAGE_SIZE as f32],
            [1., 1., 0., 0.], true, Convert::None);
        let Some(Job::Draw { clip, .. }) = scene.jobs.last_mut() else { unreachable!() };
        *clip = Some(region);
        let passes = submit_encoded(&mut r, |r, encoder| {
            pollster::block_on(scene.prepare_capture_work_async(r)).unwrap();
            scene.encode_jobs(r, encoder).unwrap();
            encoder.pass_count()
        });
        let result = crate::layer_tests::page_bytes(&r, &scene.pool[output].texture);
        for (i, bytes) in result.as_chunks::<16>().0.iter().enumerate() {
            let expected = if i as u32 % PAGE_SIZE < width { [0.35, 0.3, 0.35, 1.] } else { [0.3, 0.4, 0.6, 1.] };
            for (bytes, value) in bytes.as_chunks::<4>().0.iter().zip(expected) {
                assert!((f32::from_le_bytes(*bytes) - value).abs() < 1e-6);
            }
        }
        assert_eq!(passes, 1, "width {width}: the clear and the composition share one compute pass");
        scene.free(output);
    }
}

#[test]
fn a_clear_fills_its_page_after_a_fold_used_its_record() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut scene = Scene::new(&r).unwrap();
    let transfer = r.source_tiles.borrow_mut().prepare_transfer(&r.device, r.document_color().space).unwrap().table;
    let page = scene.reserve(&r).unwrap();
    for job in [Job::Fold(Box::new(fold::Fold::constant(scene.pool[page].view.clone(), transfer, Convert::None, wgpu::Color::GREEN))),
        Job::Clear(scene.pool[page].view.clone(), wgpu::Color::RED)] {
        scene.jobs.push(job);
        submit_encoded(&mut r, |r, encoder| {
            pollster::block_on(scene.prepare_capture_work_async(r)).unwrap();
            scene.encode_jobs(r, encoder).unwrap();
        });
    }
    let result = crate::layer_tests::page_bytes(&r, &scene.pool[page].texture);
    for (pixel, bytes) in result.as_chunks::<16>().0.iter().enumerate() {
        let color: [f32; 4] = std::array::from_fn(|channel| f32::from_le_bytes(bytes.as_chunks::<4>().0[channel]));
        assert_eq!(color, [1., 0., 0., 1.], "pixel {pixel}");
    }
}

#[test]
fn every_job_stages_the_record_an_unused_slot_would_hold() {
    use super::Image;
    let r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut reused = Scene::new(&r).unwrap();
    let unused = Scene::new(&r).unwrap();
    let image = Image::new(&r, display_mips::Plan::at([PAGE_SIZE; 2], 0), "record target");
    let view = || image.view.clone();
    let sources = || [view(), view(), r.empty_view.clone(), r.empty_paper_view.clone()];
    let transfer = r.source_tiles.borrow_mut().prepare_transfer(&r.device, r.document_color().space).unwrap().table;
    let mut document = layer_core::Document::new(layer_core::authored::PortableId::random(), 64, 64,
        layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() });
    let effect = crate::tests::native_effects::insert_effect(&mut document, layer_core::EffectInstance::new(crate::tests::fixture("exposure").program()));
    let prepared = reused.effects.prepare(&r, document.scene(), &[effect], effects::Execution::Image(0), 0., 0, Default::default()).unwrap();
    let data = std::array::from_fn(|index| 1. + index as f32);
    let values = std::array::from_fn(|index| 1 + index as u32);
    let resample = |byte| Job::Resample { values: [byte; resample::UNIFORM_BYTES as usize], views: [view(), view()], size: [8; 2] };
    let jobs = [
        ("clear", Job::Clear(view(), wgpu::Color::RED)),
        ("draw", Job::Draw { paper: [0.; 4], target: view(), sources: sources(), data, over: false, clip: None, source_target: None, edges: None, pipeline: None }),
        ("effect", Job::Effect { target: view(), sources: sources(), data, prepared, masks: Box::new(std::array::from_fn(|_| r.empty_view.clone())),
            source_target: None, changed_cells: None }),
        ("reduce", Job::Reduce { output: view(), sources: sources(), values, size: [8; 2], kernel: Reduction::Pages, format: wgpu::TextureFormat::Rgba32Float }),
        ("compose", Job::Compose { format: wgpu::TextureFormat::Rgba32Float, values, output: view(), sources: sources(), _leases: Vec::new() }),
        ("resample", resample(0x11)),
        ("fold", Job::Fold(Box::new(fold::Fold::constant(view(), transfer, Convert::None, wgpu::Color::GREEN)))),
        ("vector resample", Job::VectorResample { source: view(), origin: [0; 2], target: view(), target_origin: [0; 2], side: PAGE_SIZE as f32, size: [8; 2], inverse: Default::default() }),
        ("watercolor", Job::Watercolor { coordinates: (reused.material_coordinates.clone(), 0), target: view(), views: vec![view()], record: 0 }),
        ("copy", Job::Copy { source: image.texture.clone(), source_origin: [0; 2], destination: image.texture.clone(), origin: [0; 2], width: 8, height: 8 }),
    ];
    let (kinds, jobs): (Vec<_>, Vec<_>) = jobs.into_iter().unzip();
    let grid = |_| Some([3, 5, 700, 900]);
    let (mut reused_bytes, mut unused_bytes) = (vec![0u8; jobs.len() * reused.stride], vec![0u8; jobs.len() * unused.stride]);
    let float_depth = r.document_color().depth.is_float();
    reused.pack_records(&vec![resample(0xff); jobs.len()], float_depth, grid, |o, rec| reused_bytes[o..o + RECORD_BYTES].copy_from_slice(rec));
    reused.pack_records(&jobs, float_depth, grid, |o, rec| reused_bytes[o..o + RECORD_BYTES].copy_from_slice(rec));
    unused.pack_records(&jobs, float_depth, grid, |o, rec| unused_bytes[o..o + RECORD_BYTES].copy_from_slice(rec));
    for ((kind, reused), unused) in kinds.into_iter().zip(reused_bytes.chunks(reused.stride)).zip(unused_bytes.chunks(unused.stride)) {
        let kept = reused.iter().zip(unused).position(|(reused, unused)| reused != unused);
        assert_eq!(kept, None, "{kind}: the first byte kept from the record staged before");
    }
}

#[test]
fn effect_grids_preserve_document_coordinates_and_partial_edge_centers() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let extent = [1091, 613];
    let mut scene = Scene::new(&r).unwrap();
    let mut program = (*crate::tests::fixture("exposure").program()).clone();
    program.kind = layer_core::EffectKind::Generator;
    program.entry = "grid_probe".into();
    program.wgsl = "fn grid_probe(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{
        let extent=fx_extent();return vec4(fx_sample(p+vec2(7.25,0.)).r,
            fx_original(p-vec2(0.,5.5)).g,(p.x/extent.x+p.y/extent.y)*.25,1.);}".into();
    program.passes = vec![layer_core::EffectPass {
        entry: program.entry.clone(), sampling: layer_core::EffectSampling::Neighborhood { radius: 8 },
    }].into();
    use layer_core::authored::*;
    use super::Image;
    let mut artwork = Artwork::new(extent).unwrap();
    let program = Arc::new(program);
    let values = layer_core::EffectInstance::new(program.clone()).values;
    let application = EffectApplication::new(program, values, extent);
    let effect = artwork.effects.insert(PortableId::random(), application).unwrap();
    let handle = artwork.occurrences.insert(PortableId::random(), Occurrence::new(OccurrenceContent::Effect(effect), "Grid probe")).unwrap();
    let stack = artwork.compositions.get(artwork.root).unwrap().result;
    artwork.stacks.get_mut(stack).unwrap().entries.push(handle);
    let document = layer_core::Document::from_artwork(artwork).unwrap();
    let center = |index: u32, origin: u32, end: u32, level: i32| {
        let start = origin + (index << level as u32);
        (start as f32 + (start + (1 << level as u32)).min(end) as f32) * 0.5
    };
    let grids = [(0, 0, 0), (2, 1, 3), (3, 3, 1), (1, 3, 2)];
    let cases = [(1., 0.), (131072., -65536.)].into_iter().flat_map(|(scale, offset)|
        grids.map(|(output, front, original)| (scale, offset, output, front, original)));
    for (scale, offset, output_level, front_level, original_level) in cases {
        let output = display_mips::Plan::window(extent, output_level, PixelRect::new(40, 24, extent[0], extent[1]));
        let front = display_mips::Plan::window(extent, front_level, PixelRect::new(16, 8, extent[0], extent[1]));
        let original = display_mips::Plan::at(extent, original_level);
        let upload = |plan: display_mips::Plan| {
            let image = Image::new(&r, plan, "effect grid input");
            let bytes: Vec<_> = (0..plan.size[1]).flat_map(|y| (0..plan.size[0]).flat_map(move |x| {
                [center(x, plan.bounds.min_x(), plan.bounds.max_x(), plan.level) / extent[0] as f32 * scale + offset,
                    center(y, plan.bounds.min_y(), plan.bounds.max_y(), plan.level) / extent[1] as f32 * scale + offset, 0.2, 1.]
                    .into_iter().flat_map(f32::to_le_bytes)
            })).collect();
            r.queue.write_texture(image.texture.as_image_copy(), &bytes,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(plan.size[0] * 16), rows_per_image: Some(plan.size[1]) },
                image.texture.size());
            image
        };
        let front_image = upload(front);
        let original_image = upload(original);
        for execution in [effects::Execution::Image(0), effects::Execution::Preview] {
            let result = Image::new(&r, output, "effect grid result");
            let prepared = scene.effects.prepare(&r, document.scene(), &[handle], execution, 0., 0, Default::default()).unwrap();
            submit_encoded(&mut r, |r, encoder| {
                scene.begin_frame();
                scene.jobs.push(Job::Effect {
                    target: result.view.clone(), sources: [front_image.view.clone(), original_image.view.clone(), r.empty_view.clone(), r.empty_paper_view.clone()],
                    data: effects::image_grid(output, front, original), prepared,
                    masks: Box::new(std::array::from_fn(|_| r.empty_view.clone())),
                    source_target: None, changed_cells: None,
                });
                pollster::block_on(scene.prepare_capture_work_async(r)).unwrap();
                scene.encode_jobs(r, encoder).unwrap();
            });
            let bytes = crate::layer_tests::page_bytes(&r, &result.texture);
            for (index, pixel) in bytes.as_chunks::<16>().0.iter().enumerate() {
                let [x, y] = [index as u32 % output.size[0], index as u32 / output.size[0]];
                let px = center(x, output.bounds.min_x(), output.bounds.max_x(), output.level);
                let py = center(y, output.bounds.min_y(), output.bounds.max_y(), output.level);
                let expected = [
                    (px + 7.25).clamp(center(0, front.bounds.min_x(), extent[0], front.level),
                        center(front.size[0] - 1, front.bounds.min_x(), extent[0], front.level)) / extent[0] as f32 * scale + offset,
                    (py - 5.5).clamp(center(0, 0, extent[1], original.level),
                        center(original.size[1] - 1, 0, extent[1], original.level)) / extent[1] as f32 * scale + offset,
                    (px / extent[0] as f32 + py / extent[1] as f32) * 0.25, 1.,
                ];
                let sampling_error = |level: i32, extent: u32| if level == 0 { 0. } else { (1 << level as u32) as f32 / (16. * extent as f32) };
                let tolerance = [(2e-6 + sampling_error(front_level, extent[0])) * scale,
                    (2e-6 + sampling_error(original_level, extent[1])) * scale, 2e-6, 2e-6];
                for channel in 0..4 {
                    let actual = f32::from_le_bytes(pixel[channel * 4..channel * 4 + 4].try_into().unwrap());
                    assert!((actual - expected[channel]).abs() < tolerance[channel],
                        "scale={scale}, levels={output_level}/{front_level}/{original_level}, pixel={x}/{y}/{channel}: {actual} != {}", expected[channel]);
                }
            }
        }
    }
}

#[test]
fn authored_spatial_references_preserve_builtin_windows_and_orientation() {
    use layer_core::{EffectInstance, EffectValue, authored::*};
    use super::Image;
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut scene = Scene::new(&r).unwrap();
    let extent = [64, 48];
    let cases: &[(&str, &[(&str, f32)])] = &[
        ("gaussian_blur", &[("sigma", 2.75)]),
        ("motion_blur", &[("distance", 7.5), ("angle", 31.)]),
        ("denoise", &[("strength", 67.)]),
        ("vignette", &[("center_x", 23.), ("center_y", 71.), ("radius", 42.)]),
        ("film_grain", &[("amount", 37.), ("size", 2.75)]),
        ("pixel_mosaic", &[("size", 7.25)]),
        ("vhs", &[("distance", 6.75), ("lines", 47.)]),
        ("crt", &[("curvature", 3.25), ("mask", 57.), ("separation", 2.5)]),
        ("ripple", &[("distance", 7.25), ("wavelength", 23.), ("center_x", 31.)]),
    ];
    for &(id, values) in cases {
        let mut draft = EffectInstance::new(crate::tests::fixture(id).program());
        for &(key, value) in values { draft.set(key, EffectValue::Number(value)).unwrap(); }
        let render = |r: &mut WgpuRasterizer, scene: &mut Scene, orientation: u8, window: bool, dense: bool| {
            let size = match orientation {1=>[extent[1],extent[0]],3=>[38,26],4=>[extent[0]*3,extent[1]*5],_=>extent};
            let mut artwork = Artwork::new(size).unwrap();
            let mut application = EffectApplication::new(draft.program.clone(), draft.values.clone(), extent);
            let reference = application.spatial.as_mut().unwrap();
            reference.extent = [101., 79.];
            reference.mapping = Affine64(match orientation {
                1 => [0., 1., -1., 0., 38.5, -13.25],
                2 => [-1., 0., 0., 1., 77.25, 9.5],
                3 => [1., 0., 0., 1., -26.25, -1.5],
                4 => [3., 0., 0., 5., -39.75, 47.5],
                _ => [1., 0., 0., 1., -13.25, 9.5],
            });
            let effect = artwork.effects.insert(PortableId::random(), application).unwrap();
            let handle = artwork.occurrences.insert(PortableId::random(), Occurrence::new(OccurrenceContent::Effect(effect), id)).unwrap();
            let stack = artwork.compositions.get(artwork.root).unwrap().result;
            artwork.stacks.get_mut(stack).unwrap().entries.push(handle);
            let document = layer_core::Document::from_artwork(artwork).unwrap();
            let mut input_plan = display_mips::Plan::at(if orientation==3 {extent}else{size}, 0);
            if orientation==3 {
                input_plan.doc_bounds=DocRect {min:[-13,-11],max:[51,37]};
                input_plan.support=input_plan.doc_bounds;
            }
            if dense { input_plan.size = size.map(|v| v*2); }
            let input = Image::new(r, input_plan, "spatial reference source");
            let base = |x: u32, y: u32| {
                let checker = ((x/3 + y/5) % 2) as f32;
                [0.03+x as f32*0.006, 0.07+y as f32*0.007, 0.05+checker*0.23, 1.]
            };
            let source: Vec<_> = (0..input_plan.size[1]).flat_map(|y| (0..input_plan.size[0]).flat_map(move |x| {
                let [x,y] = match orientation { 1=>[y,extent[1]-1-x], 2=>[extent[0]-1-x,y], _=>[x,y] };
                let pixel = if orientation==4 {
                    let p=[(x as f32+0.5)/3.-0.5,(y as f32+0.5)/5.-0.5];
                    let lo=p.map(|v|v.floor().max(0.) as u32);
                    let hi=std::array::from_fn::<_,2,_>(|i|(p[i].floor()+1.).max(0.).min((extent[i]-1) as f32) as u32);
                    let f=p.map(|v|v-v.floor());
                    let a=base(lo[0].min(extent[0]-1),lo[1].min(extent[1]-1));let b=base(hi[0],lo[1].min(extent[1]-1));
                    let c=base(lo[0].min(extent[0]-1),hi[1]);let d=base(hi[0],hi[1]);
                    std::array::from_fn(|i|(a[i]*(1.-f[0])+b[i]*f[0])*(1.-f[1])+(c[i]*(1.-f[0])+d[i]*f[0])*f[1])
                } else if dense {
                    let a=base(x/2,y/2);let b=base((x/2+1).min(size[0]-1),y/2);
                    let c=base(x/2,(y/2+1).min(size[1]-1));let d=base((x/2+1).min(size[0]-1),(y/2+1).min(size[1]-1));
                    let fx=(x%2) as f32*0.5;let fy=(y%2) as f32*0.5;
                    std::array::from_fn(|i| (a[i]*(1.-fx)+b[i]*fx)*(1.-fy)+(c[i]*(1.-fx)+d[i]*fx)*fy)
                } else { base(x,y) };
                pixel.into_iter().flat_map(f32::to_le_bytes)
            })).collect();
            r.queue.write_texture(input.texture.as_image_copy(), &source,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(input_plan.size[0]*16), rows_per_image: Some(input_plan.size[1]) }, input.texture.size());
            let mut previous = input;
            let original = previous.view.clone();
            let passes = draft.program.passes.len().max(1);
            for pass in 0..passes {
                let bounds = if window && pass+1 == passes { PixelRect::new(13, 11, 51, 37) } else { PixelRect::full(size) };
                let mut plan = display_mips::Plan::window(size, 0, bounds);
                if orientation==3 && pass+1<passes {plan=input_plan;}
                if dense { plan.size = plan.size.map(|v| v*2); }
                let output = Image::new(r, plan, "spatial reference result");
                let execution = if draft.program.image_boundary() { effects::Execution::Image(pass) } else { effects::Execution::Preview };
                let prepared = scene.effects.prepare(r, document.scene(), &[handle], execution, 0., 0, Default::default()).unwrap();
                let mut data = effects::image_grid(plan, previous.plan, input_plan);
                if dense {
                    data[12]+=0.25;data[13]+=0.25;data[16]+=0.25;data[17]+=0.25;data[20]+=0.25;data[21]+=0.25;
                    data[24..27].fill(0.5);
                }
                scene.begin_frame();
                scene.jobs.push(Job::Effect { target: output.view.clone(), sources: [previous.view.clone(), original.clone(), r.empty_view.clone(), r.empty_paper_view.clone()],
                    data, prepared, masks: Box::new(std::array::from_fn(|_| r.empty_view.clone())), source_target:None, changed_cells:None });
                submit_encoded(r, |r, encoder| {
                    pollster::block_on(scene.prepare_capture_work_async(r)).unwrap();
                    scene.encode_jobs(r, encoder).unwrap();
                });
                previous = output;
            }
            crate::layer_tests::page_bytes(r, &previous.texture).as_chunks::<16>().0.iter()
                .map(|pixel| std::array::from_fn::<_,4,_>(|i| f32::from_le_bytes(pixel[i*4..i*4+4].try_into().unwrap())))
                .collect::<Vec<_>>()
        };
        let full = render(&mut r, &mut scene, 0, false, false);
        let window = render(&mut r, &mut scene, 0, true, false);
        for y in 0..26 {for x in 0..38 {for channel in 0..4 {
            assert!((window[y*38+x][channel]-full[(y+11)*64+x+13][channel]).abs()<3e-5, "{id}: window {x}/{y}/{channel}");
        }}}
        let cropped = render(&mut r, &mut scene, 3, false, false);
        for y in 0..26 {for x in 0..38 {for channel in 0..4 {
            assert!((cropped[y*38+x][channel]-full[(y+11)*64+x+13][channel]).abs()<3e-5, "{id}: crop {x}/{y}/{channel}");
        }}}
        let dense = render(&mut r, &mut scene, 0, false, true);
        for y in 16..32 {for x in 16..48 {for channel in 0..4 {
            assert!((dense[(y*2)*128+x*2][channel]-full[y*64+x][channel]).abs()<3e-5, "{id}: 2x density {x}/{y}/{channel}");
        }}}
        let resized = render(&mut r, &mut scene, 4, false, false);
        for y in 16..32 {for x in 16..48 {for channel in 0..4 {
            let actual=resized[(y*5+2)*192+x*3+1][channel];let expected=full[y*64+x][channel];
            assert!((actual-expected).abs()<3e-5, "{id}: anisotropic size {x}/{y}/{channel}: {actual} != {expected}");
        }}}
        let reflected = render(&mut r, &mut scene, 2, false, false);
        for y in 0..48 {for x in 0..64 {for channel in 0..4 {
            assert!((reflected[y*64+x][channel]-full[y*64+63-x][channel]).abs()<3e-5, "{id}: reflection {x}/{y}/{channel}");
        }}}
        let oriented = render(&mut r, &mut scene, 1, false, false);
        for y in 0..64 {for x in 0..48 {for channel in 0..4 {
            assert!((oriented[y*48+x][channel]-full[(47-x)*64+y][channel]).abs()<3e-5, "{id}: orientation {x}/{y}/{channel}");
        }}}
    }
}

#[test]
fn multipass_opacity_reads_original_finite_support_independently_of_intermediate_support() {
    use layer_core::authored::{Artwork, EffectApplication, Occurrence, OccurrenceContent, PortableId};
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut scene = Scene::new(&r).unwrap();
    let size = [80, 64];
    let allocation = DocRect { min: [-17, -15], max: [63, 49] };
    let support = DocRect { min: [-9, -7], max: [55, 41] };
    let pixel = |x: i64, y: i64| {
        let alpha = 0.4 + (y + 7) as f32 * 0.004;
        [(0.25 + (x + 9) as f32 * 0.005) * alpha, 0.13 * alpha, 0.07 * alpha, alpha]
    };
    let mut input_plan = display_mips::Plan::at(size, 0);
    input_plan.doc_bounds = allocation;
    input_plan.support = support;
    let input = Image::new(&r, input_plan, "finite original reference");
    let bytes: Vec<_> = (0..size[1]).flat_map(|y| (0..size[0]).flat_map(move |x| {
        let x = allocation.min[0] + i64::from(x);
        let y = allocation.min[1] + i64::from(y);
        let value = if x >= support.min[0] && x < support.max[0] && y >= support.min[1] && y < support.max[1] { pixel(x, y) } else { [0.; 4] };
        value.into_iter().flat_map(f32::to_le_bytes)
    })).collect();
    r.queue.write_texture(input.texture.as_image_copy(), &bytes,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size[0] * 16), rows_per_image: Some(size[1]) }, input.texture.size());
    let render = |r: &mut WgpuRasterizer, scene: &mut Scene, opacity| {
        let mut artwork = Artwork::new([64, 48]).unwrap();
        let mut effect = layer_core::EffectInstance::new(crate::tests::fixture("gaussian_blur").program());
        effect.set("sigma", layer_core::EffectValue::Number(2.)).unwrap();
        let application = artwork.effects.insert(PortableId::random(), EffectApplication::new(effect.program, effect.values, [64, 48])).unwrap();
        let mut occurrence = Occurrence::new(OccurrenceContent::Effect(application), "finite support opacity");
        occurrence.opacity = opacity;
        let handle = artwork.occurrences.insert(PortableId::random(), occurrence).unwrap();
        let stack = artwork.compositions.get(artwork.root).unwrap().result;
        artwork.stacks.get_mut(stack).unwrap().entries.push(handle);
        let document = layer_core::Document::from_artwork(artwork).unwrap();
        let effect = document.scene().effect(handle).unwrap();
        let mut previous = input.view.clone();
        let mut result = None;
        for pass in 0..effect.program.passes.len() {
            let mut front = input_plan;
            front.support = effects::pass_input_support(effect, pass, support, 0).unwrap();
            let output = Image::new(r, input_plan, "finite support opacity result");
            let prepared = scene.effects.prepare(r, document.scene(), &[handle], effects::Execution::Image(pass), 0., 0, layer_core::BlendSpace::Linear).unwrap();
            scene.begin_frame();
            scene.jobs.push(Job::Effect { target: output.view.clone(), sources: [previous, input.view.clone(), r.empty_view.clone(), r.empty_paper_view.clone()],
                data: effects::image_grid(input_plan, front, input_plan), prepared,
                masks: Box::new(std::array::from_fn(|_| r.empty_view.clone())), source_target:None, changed_cells:None });
            submit_encoded(r, |r, encoder| {
                pollster::block_on(scene.prepare_capture_work_async(r)).unwrap();
                scene.encode_jobs(r, encoder).unwrap();
            });
            previous = output.view.clone();
            result = Some(output);
        }
        crate::layer_tests::page_bytes(r, &result.unwrap().texture).as_chunks::<16>().0.iter()
            .map(|bytes| std::array::from_fn::<_, 4, _>(|i| f32::from_le_bytes(bytes[i*4..i*4+4].try_into().unwrap())))
            .collect::<Vec<_>>()
    };
    let blurred = render(&mut r, &mut scene, 1.);
    let opacity = 0.37;
    let mixed = render(&mut r, &mut scene, opacity);
    for y in 12..52 { for x in 2..78 {
        let document = [allocation.min[0] + x as i64, allocation.min[1] + y as i64];
        let original = pixel(document[0].clamp(support.min[0], support.max[0]-1), document[1].clamp(support.min[1], support.max[1]-1));
        for channel in 0..4 {
            let expected = original[channel] * (1.-opacity) + blurred[y*80+x][channel] * opacity;
            assert!((mixed[y*80+x][channel]-expected).abs()<2e-6, "document={document:?} channel={channel}: {} != {expected}", mixed[y*80+x][channel]);
        }
    }}
}

#[test]
fn encoded_effect_jobs_retain_distinct_spatial_mappings_and_parameters_before_submission() {
    use layer_core::authored::{Affine64, Artwork, EffectApplication, Occurrence, OccurrenceContent, PortableId};
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut scene = Scene::new(&r).unwrap();
    let size = [32, 24];
    let plan = display_mips::Plan::at(size, 0);
    let input = Image::new(&r, plan, "immutable effect reference");
    let bytes: Vec<_> = (0..size[0]*size[1]).flat_map(|_| [0.7_f32, 0.4, 0.2, 1.].into_iter().flat_map(f32::to_le_bytes)).collect();
    r.queue.write_texture(input.texture.as_image_copy(), &bytes,
        wgpu::TexelCopyBufferLayout {offset:0, bytes_per_row:Some(size[0]*16), rows_per_image:Some(size[1])}, input.texture.size());
    let mut effect = layer_core::EffectInstance::new(crate::tests::fixture("vignette").program());
    effect.set("center_x", layer_core::EffectValue::Number(23.)).unwrap();
    effect.set("center_y", layer_core::EffectValue::Number(71.)).unwrap();
    effect.set("radius", layer_core::EffectValue::Number(42.)).unwrap();
    let mut artwork = Artwork::new(size).unwrap();
    let application = artwork.effects.insert(PortableId::random(), EffectApplication::new(effect.program, effect.values, size)).unwrap();
    let handle = artwork.occurrences.insert(PortableId::random(), Occurrence::new(OccurrenceContent::Effect(application), "immutable spatial reference")).unwrap();
    let stack = artwork.compositions.get(artwork.root).unwrap().result;
    artwork.stacks.get_mut(stack).unwrap().entries.push(handle);
    let first = layer_core::Document::from_artwork(artwork.clone()).unwrap();
    artwork.effects.get_mut(application).unwrap().spatial.as_mut().unwrap().mapping = Affine64([0., -1., 1., 0., 3.25, 29.5]);
    let second = layer_core::Document::from_artwork(artwork.clone()).unwrap();
    let application = artwork.effects.get_mut(application).unwrap();
    let radius = application.program.parameters.iter().position(|parameter| parameter.key.as_ref()=="radius").unwrap();
    application.values[radius] = layer_core::EffectValue::Number(63.);
    let third = layer_core::Document::from_artwork(artwork).unwrap();
    let render = |r:&mut WgpuRasterizer, scene:&mut Scene, documents:&[&layer_core::Document]| {
        scene.begin_frame();
        let outputs: Vec<_> = documents.iter().map(|document| {
            let output = Image::new(r, plan, "immutable spatial result");
            let prepared = scene.effects.prepare(r, document.scene(), &[handle], effects::Execution::Preview, 0., 0, layer_core::BlendSpace::Linear).unwrap();
            scene.jobs.push(Job::Effect {target:output.view.clone(), sources:[input.view.clone(), input.view.clone(), r.empty_view.clone(), r.empty_paper_view.clone()],
                data:effects::image_grid(plan, plan, plan), prepared, masks:Box::new(std::array::from_fn(|_| r.empty_view.clone())), source_target:None, changed_cells:None});
            output
        }).collect();
        submit_encoded(r, |r, encoder| {
            pollster::block_on(scene.prepare_capture_work_async(r)).unwrap();
            scene.encode_jobs(r, encoder).unwrap();
        });
        outputs.into_iter().map(|output| crate::layer_tests::page_bytes(r, &output.texture)).collect::<Vec<_>>()
    };
    let documents = [&first, &second, &third];
    let expected: Vec<_> = documents.iter().map(|document| render(&mut r, &mut scene, &[*document]).pop().unwrap()).collect();
    assert_ne!(expected[0], expected[1]);
    assert_ne!(expected[1], expected[2]);
    assert_eq!(render(&mut r, &mut scene, &documents), expected);
}
