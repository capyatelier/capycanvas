use super::*;

#[test]
fn shared_ready_encode_error_discards_jobs_before_any_unit_state_commits() {
    let extent=[2*PAGE_SIZE,PAGE_SIZE];
    let mut doc=document_at(extent);
    composition_mut(&mut doc).blend=layer_core::BlendSpace::Linear;
    let sources:Vec<_>=(0..3).map(|index|rgba8_source(extent,move|_,_|[31+index*43,67,113,193])).collect();
    let owners:Vec<_>=sources.iter().map(|source|paint_occurrence(&mut doc,"Ready input",Some(source.clone()))).collect();
    let group=stack_occurrence(&mut doc,"Retained ready branch",owners[..2].to_vec());
    set_root_entries(&mut doc,vec![owners[2],group]);
    let frame=FramePacket {blend_space:layer_core::BlendSpace::Linear,composite_all:false,..packet(doc.scene(),extent)};
    let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    layer_render::CanvasRenderer::set_working_layer(&mut r,Some(owners[2]));
    r.ensure_document_metadata(extent,doc.scene()).unwrap();working_scene_frame(&mut r,frame);
    let mut required=crate::compile::Needs::capture_scene(&r,doc.scene(),false);
    required.render.extend(crate::startup::SourceKinds::for_scene(doc.scene()).pipelines(&r.scene_pipelines.source).cloned());
    required.compute.extend(r.scene_pipelines.scale_pipelines(r.display_precision(doc.scene()).format()).cloned());
    pollster::block_on(required.prepare(&r.compilation)).unwrap();
    let mut encoder=submission::CommandEncoder::new(&r.device,&Default::default());
    for source in &sources {for coordinate in [[0,0],[1,0]] {
        let prepared=crate::prepare_image_tile(source,coordinate,r.device.working_space(),&r.device.source_samples,None).unwrap();
        Scene::decode_prepared_for(&mut r,&mut encoder,source,coordinate,prepared,crate::scene::sources::SourceUse::Exact,crate::residency::Class::Visible).unwrap();
    }}
    r.uploads.finish(&encoder);encoder.submit(&r.queue);crate::test_support::complete(&r);
    let mut scene=r.scene.take().unwrap_or_else(||Scene::new(&r).unwrap());
    scene.begin_frame();scene.scale_sources.prepare(&r,frame,&[]);
    let plan=display_mips::Plan::at(extent,0);
    let mut cache=Cache::new(&r,Request {plan,evaluation:Evaluation::Display},doc.scene().order().len());
    let mut commands=RegionRecords::new(&r);commands.begin();
    crate::scene::scale::tests::prepare_fixture_frame(&r,frame,&scene);
    cache.prepare_graph(&r,frame,&scene).unwrap();
    cache.graph.prepare(&r,frame,&scene.scale_sources,plan,false).unwrap();
    let root=cache.graph.root.clone().unwrap();
    let target=doc.scene().source_target(owners[0]).unwrap();
    let mut encoder=submission::CommandEncoder::new(&r.device,&Default::default());
    for owner in &owners {
        let id=doc.scene().source_target(*owner).unwrap();
        {let mut work=crate::test_support::work(false);cache.prepare_source(&mut scene,&mut r,frame,&mut encoder,id,SourceRequest {plan,required:PixelRect::full(extent).into(),covered:PixelRect::EMPTY},Class::Prefetch,crate::frame_demand::Allowance::Fresh,&mut work).unwrap();}
    }
    let before_coverage=cache.coverage_snapshot();
    let before_branches=cache.commit_state();
    let written_state=|cache:&Cache| {
        let mut pages=cache.pages.lock().unwrap().retained_pages().into_iter().filter(|page|!page.written.is_empty())
            .map(|page|(crate::test_support::coverage_hash(&page.key),[page.written,page.current,page.exact])).collect::<Vec<_>>();
        pages.sort_by_key(|(key,_)|*key);pages
    };
    let before_written=written_state(&cache);
    let before_levels=source_chunks(&cache,target,1);
    let before_updates=scene.scale_sources.entries[&target].updates;
    assert!(scene.vectors.motion.is_none());
    let mut units=Vec::new();
    for page in 0..2 {
        let start=scene.jobs.len();let mut unit=Unit::default();
        let expected=scene.scale_pages.lock().unwrap().expected().cloned().unwrap();
        let mut accepted=cache.declare_unit(&mut scene,&mut r,frame,expected,page_rect([page,0]),plan,false,false,0,crate::residency::Class::Visible,&mut encoder,|evaluator| {
            let output=evaluator.evaluate_root(&root,Root::Store)?;evaluator.materialize(output,None).map(drop)
        }).unwrap().accept_query(&mut r,Some(&scene),crate::residency::Class::Visible,crate::frame_demand::Allowance::Fresh).unwrap();
        {
            let mut evaluator=Evaluator {class:crate::residency::Class::Visible,accepted:&mut accepted,cache:&mut cache,scene:&mut scene,packet:frame,r:&mut r,
                encoder:&mut encoder,region:page_rect([page,0]).into(),declared:page_rect([page,0]).into(),input:plan,tiled:false,
                unit:&mut unit,previous_motion:None,retained:0,approximate:false,preview:false};
            let output=evaluator.evaluate_root(&root,Root::Store).unwrap();
            evaluator.materialize(output,None).unwrap();
        }
        unit.sources.extend(accepted).unwrap();
        let source_key=scene.scale_sources.entries[&target].key(&r,target,1,[page/2,0]);
        let source_image=cache.pages.lock().unwrap().claim(&r,source_key.clone(),u64::MAX,crate::scene::scale::pages::WindowId::default(),crate::residency::Class::Visible).unwrap();
        let write=cache.pages.lock().unwrap().prepare_write(source_key.clone(),page_rect([page,0]),pages::Accuracy::Display,1).unwrap();
        scene.jobs.push(Job::Clear(source_image.view.clone(),wgpu::Color::TRANSPARENT));
        unit.reads.push(source_image);
        unit.pages.push(write);
        unit.updates.push((target,1));
        unit.motion=Some(crate::scene::vectors::MotionImage {
            key: crate::scene::vectors::MotionImageKey {
                owner: owners[0], items: crate::scene::vectors::Moving(Arc::new(BTreeSet::new())),
                layer: layer_core::authored::vector::VectorObject::default(), level: 0, offset: [0; 2], edit: None, rebuilt: None,
            },
            window:page_rect([page,0]).into(),image:Image::new(&r,plan,"staged unit motion"),revision:0,
        });
        assert!(scene.jobs_ready(&r,start));
        assert!(unit.ready(&mut scene,&mut r,&mut encoder,start,Class::Visible).unwrap());
        if page==1 {
            let source=rgba8_source([PAGE_SIZE;2],|_,_|[31,67,113,193]);
            let (_,pending)=r.source_tiles.borrow_mut().plan_exact(&r,&source,[0;2]).unwrap();
            let pending=pending.unwrap();
            pending.set_prepared(Some(crate::prepare_image_tile(&source,[0;2],r.device.working_space(),&r.device.source_samples,None).unwrap()));
            assert!(pending.ready() && !pending.recorded());
            scene.jobs.push(Job::DecodedTile(pending));
        }
        assert!(unit.pages.iter().any(|page|page.key.source==Some(target)) && unit.motion.is_some());
        units.push(unit);
    }
    assert!(units.iter().any(|unit|unit.pages.iter().any(|page|page.key.source.is_none()
        && page.key.expression!=root && Some(&page.key.expression)!=cache.graph.content.as_ref())),
        "the ready graph must stage the working layer's retained half page coverage");
    let prepared_passes=encoder.pass_count();
    let result=cache.encode_units(&mut scene,&mut r,&mut encoder,units);
    assert!(matches!(&result,Err(GpuRasterError::Invariant("a source upload reached its batch unrecorded"))),"{result:?}");
    assert!(encoder.pass_count()>prepared_passes,"the fault must follow an encoded unit prefix");
    assert!(scene.jobs.is_empty());assert!(scene.source_jobs.is_empty());
    assert_coverage_eq(&before_coverage,&cache.coverage_snapshot());
    assert_eq!(cache.commit_state(),before_branches);
    assert_eq!(written_state(&cache),before_written);
    assert_eq!(source_chunks(&cache,target,1),before_levels);
    assert_eq!(scene.scale_sources.entries[&target].updates,before_updates);
    assert!(scene.vectors.motion.is_none());
    r.uploads.finish(&encoder);drop(encoder);
}

fn stream_fixture(
    extent: [u32; 2], level: u32, sources: &[Arc<SourceImage>], decoded: &[[u32; 2]], unrecorded: &[[u32; 2]],
) -> (Document, WgpuRasterizer, Box<Scene>, Cache, OccurrenceHandle) {
    let mut doc = document_at(extent);
    composition_mut(&mut doc).blend = layer_core::BlendSpace::Linear;
    let owner = paint_occurrence(&mut doc, "Streamed", Some(sources[0].clone()));
    set_root_entries(&mut doc, vec![owner]);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let frame = FramePacket { blend_space: layer_core::BlendSpace::Linear, composite_all: false, ..packet(doc.scene(), extent) };
    r.ensure_document_metadata(extent, doc.scene()).unwrap();
    working_scene_frame(&mut r, frame);
    let mut required = crate::compile::Needs::capture_scene(&r, doc.scene(), false);
    required.render.extend(crate::startup::SourceKinds::for_scene(doc.scene()).pipelines(&r.scene_pipelines.source).cloned());
    for format in [wgpu::TextureFormat::Rgba16Float, wgpu::TextureFormat::Rgba32Float] {
        required.compute.extend(r.scene_pipelines.scale_pipelines(format).cloned());
        required.compute.push(r.scene_pipelines.scale.output(format).project.clone());
    }
    pollster::block_on(required.prepare(&r.compilation)).unwrap();
    if !decoded.is_empty() {
        let mut enc = submission::CommandEncoder::new(&r.device, &Default::default());
        for source in sources {
            for &c in decoded {
                let prep = crate::prepare_image_tile(source, c, r.device.working_space(), &r.device.source_samples, None).unwrap();
                Scene::decode_prepared_for(&mut r, &mut enc, source, c, prep, crate::scene::sources::SourceUse::Exact, Class::Visible).unwrap();
            }
        }
        r.uploads.finish(&enc); enc.submit(&r.queue); crate::test_support::complete(&r);
    }
    for &c in unrecorded {
        let (_, pending) = r.source_tiles.borrow_mut().plan_exact(&r, &sources[0], c).unwrap();
        pending.unwrap().set_prepared(Some(crate::prepare_image_tile(&sources[0], c, r.device.working_space(), &r.device.source_samples, None).unwrap()));
    }
    let mut scene = r.scene.take().unwrap_or_else(|| Scene::new(&r).unwrap());
    scene.begin_frame(); scene.scale_sources.prepare(&r, frame, &[]);
    let plan = display_mips::Plan::at(extent, level as i32);
    let mut cache = Cache::new(&r, Request { plan, evaluation: Evaluation::Display }, doc.scene().order().len());
    prepare_fixture_frame(&r, frame, &scene);
    cache.prepare_graph(&r, frame, &scene).unwrap();
    cache.graph.prepare(&r, frame, &scene.scale_sources, plan, false).unwrap();
    (doc, r, scene, cache, owner)
}

fn reduce_job(r: &WgpuRasterizer, input: &wgpu::TextureView, output: &Image, extent: [u32; 2], tile: [u32; 2], level: u32, derived: bool) -> Job {
    let (valid, side) = (if derived { PixelRect::full(extent) } else { page_rect(tile).intersect(PixelRect::full(extent)) }, 1u32 << level);
    let size = [valid.width().div_ceil(side), valid.height().div_ceil(side)];
    let origin = if derived { [0, 0] } else { [tile[0] * (PAGE_SIZE >> level), tile[1] * (PAGE_SIZE >> level)] };
    let mut values = [0u32; 24];
    values[..8].copy_from_slice(&[origin[0], origin[1], size[0], size[1], valid.width(), valid.height(),
        if derived { 2 } else { side }, if derived { (1 << 8) | 8 } else { 0 }]);
    Job::Reduce { output: output.view.clone(), sources: [input.clone(), r.empty_view.clone(), r.empty_view.clone(), r.empty_view.clone()],
        values, size, kernel: Reduction::Pages, format: output.texture.format() }
}

fn accept_stream(
    cache: &mut Cache, scene: &mut Scene, r: &mut WgpuRasterizer, doc: &Document, extent: [u32; 2], owner: OccurrenceHandle, enc: &mut submission::CommandEncoder,
) -> (pages::Key, PixelRect, Vec<(SourceTarget, SourceRequest)>, pages::Accepted) {
    let frame = FramePacket { blend_space: layer_core::BlendSpace::Linear, composite_all: false, ..packet(doc.scene(), extent) };
    let (id, root, region) = (doc.scene().source_target(owner).unwrap(), cache.graph.root.clone().unwrap(), cache.plan.bounds);
    let requests = cache.region_sources(scene, r, frame, region, true);
    let key = scene.scale_sources.entries[&id].key(r, id, 1, [0, 0]);
    let handle = cache.accept_parent(scene, r, frame, region, &requests, 0, true, std::slice::from_ref(&root), Root::Store, false, Class::Visible, Class::Visible, crate::frame_demand::Allowance::Fresh, None, enc).unwrap().unwrap();
    (key, region, requests, handle)
}

#[test]
fn stream_batches_outer_clear_stall_upload_window_and_prefix_error() {
    use crate::test_support::{GatedStore, PassCounts};
    let extent = [2 * PAGE_SIZE - 3, 2 * PAGE_SIZE - 5];
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1]];
    let src = rgba8_source(extent, |x, y| [(x * 7 + y * 3) as u8, (x * 5 + 19) as u8, (y * 11 + 41) as u8, 211]);
    let (doc, mut r, mut scene, mut cache, owner) = stream_fixture(extent, 1, std::slice::from_ref(&src), &tiles[..3], &[tiles[3]]);
    let frame = FramePacket { blend_space: layer_core::BlendSpace::Linear, composite_all: false, ..packet(doc.scene(), extent) };
    let mut enc = submission::CommandEncoder::new(&r.device, &Default::default());
    let (key, region, requests, handle) = accept_stream(&mut cache, &mut scene, &mut r, &doc, extent, owner, &mut enc);
    let outer = Image::with_format(&r, display_mips::Plan::at([PAGE_SIZE; 2], 0), r.device.working_format());
    scene.jobs.push(Job::Clear(outer.view.clone(), wgpu::Color::GREEN));
    let before = PassCounts::snapshot();
    let streamed = { let mut work = crate::test_support::work(false); cache.stream_sources(&mut scene, &mut r, frame, &mut enc, &handle, &requests, Class::Visible, false, &mut work, None, None).unwrap() };
    let counts = PassCounts::snapshot().delta(before);
    assert!(matches!(streamed, sources::Streamed::Complete) && [counts.material_batches, counts.normalizations, counts.buffer_writes] == [2, 1, 4], "{counts:?}");
    assert!(scene.jobs.is_empty(), "outer clear flushes before first ready streamed step");
    r.uploads.finish(&enc); enc.submit(&r.queue); crate::test_support::complete(&r);
    assert_eq!(crate::test_support::float_pixels(&r, &outer.texture)[0], [0., 1., 0., 1.]);
    let streamed_bytes = crate::layer_tests::page_bytes(&r, &cache.pages.lock().unwrap().get(&key, region, pages::Accuracy::Display, 1, Class::Visible).unwrap().texture);
    let ordered = Image::with_format(&r, display_mips::Plan::at(extent, 1), key.format);
    let mut enc = submission::CommandEncoder::new(&r.device, &Default::default());
    for c in tiles {
        let view = r.source_tiles.borrow().prepared_view(&src, c).unwrap().clone();
        scene.jobs.push(reduce_job(&r, &view, &ordered, extent, c, 1, false));
        scene.encode_jobs_with(&mut r, &mut enc, None, &[]).unwrap();
    }
    r.uploads.finish(&enc); enc.submit(&r.queue); crate::test_support::complete(&r);
    assert_eq!(streamed_bytes, crate::layer_tests::page_bytes(&r, &ordered.texture));

    let full = [2 * PAGE_SIZE; 2];
    let gate_src = rgba8_source(full, |x, y| [(x % 251) as u8, (y % 239) as u8, 127, 255]);
    let (doc, mut r, mut scene, mut cache, owner) = stream_fixture(full, 1, std::slice::from_ref(&gate_src), &[[0, 0], [1, 0]], &[]);
    let frame = FramePacket { blend_space: layer_core::BlendSpace::Linear, composite_all: false, ..packet(doc.scene(), full) };
    let gate = GatedStore::new(&layer_core::raster_storage::RetainedTiles::from_sources([gate_src.as_ref()]), false);
    let mut enc = submission::CommandEncoder::new(&r.device, &Default::default());
    let (key, region, requests, handle) = accept_stream(&mut cache, &mut scene, &mut r, &doc, full, owner, &mut enc);
    let before = PassCounts::snapshot();
    let stalled = { let mut work = crate::test_support::work(false); cache.stream_sources(&mut scene, &mut r, frame, &mut enc, &handle, &requests, Class::Visible, false, &mut work, None, None).unwrap() };
    let counts = PassCounts::snapshot().delta(before);
    assert!(matches!(stalled, sources::Streamed::Waiting(Some(_))) && [counts.material_batches, counts.buffer_writes] == [1, 1] && cache.streaming(region).unwrap());
    r.uploads.finish(&enc); enc.submit(&r.queue); crate::test_support::complete(&r); drop(gate);
    assert!(cache.pages.lock().unwrap().has(&key, page_rect([0, 0]), pages::Accuracy::Display, 1) && !cache.pages.lock().unwrap().has(&key, page_rect([0, 1]), pages::Accuracy::Display, 1));

    let pair = [2 * PAGE_SIZE, PAGE_SIZE];
    let pair_src = rgba8_source(pair, |x, y| [(x % 233) as u8, (y % 229) as u8, 91, 255]);
    let (doc, mut r, mut scene, mut cache, owner) = stream_fixture(pair, 1, std::slice::from_ref(&pair_src), &[[0, 0]], &[[1, 0]]);
    let frame = FramePacket { blend_space: layer_core::BlendSpace::Linear, composite_all: false, ..packet(doc.scene(), pair) };
    let mut enc = submission::CommandEncoder::new(&r.device, &Default::default());
    let (key, region, requests, handle) = accept_stream(&mut cache, &mut scene, &mut r, &doc, pair, owner, &mut enc);
    scene.record_count = usize::MAX;
    let err = { let mut work = crate::test_support::work(false); cache.stream_sources(&mut scene, &mut r, frame, &mut enc, &handle, &requests, Class::Visible, false, &mut work, None, None) };
    assert!(matches!(err, Err(GpuRasterError::ExtentUnsupported)) && scene.jobs.is_empty(), "prefix flush error propagates and leaves stream steps recoverable: {:?}", err.err());
    scene.record_count = 0;
    let recovered = { let mut work = crate::test_support::work(false); cache.stream_sources(&mut scene, &mut r, frame, &mut enc, &handle, &requests, Class::Visible, false, &mut work, None, None).unwrap() };
    assert!(matches!(recovered, sources::Streamed::Complete));
    r.uploads.finish(&enc); enc.submit(&r.queue); crate::test_support::complete(&r);
    assert!(cache.pages.lock().unwrap().has(&key, region, pages::Accuracy::Display, 1));

    let (doc, mut r, mut scene, mut cache, owner) = stream_fixture(pair, 1, &[pair_src], &[], &[[0, 0], [1, 0]]);
    r.source_tiles.get_mut().admit_limits(crate::scene::sources::NORMALIZED_PAGE_BYTES);
    let frame = FramePacket { blend_space: layer_core::BlendSpace::Linear, composite_all: false, ..packet(doc.scene(), pair) };
    let mut enc = submission::CommandEncoder::new(&r.device, &Default::default());
    cache.ensure_window(&mut r, &scene, &mut enc).unwrap();
    let _ = cache.coverage_snapshot();
    let root = cache.pixels.root().unwrap().clone();
    let (before_token, _) = cache.pixels.take_root_changes(None).unwrap();
    assert!(cache.underived.region().is_empty());
    let (key, _, requests, handle) = accept_stream(&mut cache, &mut scene, &mut r, &doc, pair, owner, &mut enc);
    let outer_expr = Arc::new(graph::Expression::Color([0., 1., 0., 1.].map(f32::to_bits)));
    let outer_region = PixelRect::full(pair);
    let outer_key = cache.page_key(outer_expr.clone(), outer_region);
    let outer_image = cache.claim_page(&scene, &r, outer_key.clone(), Class::Visible).unwrap().unwrap();
    let outer_write = cache.pages.lock().unwrap().prepare_write(outer_key.clone(), outer_region, pages::Accuracy::Display, 1).unwrap();
    let root_write = cache.pages.lock().unwrap().prepare_write(outer_key.clone(), outer_region, pages::Accuracy::Display, 1).unwrap();
    let outer_handle = cache.accept_parent(&mut scene, &mut r, frame, page_rect([0, 0]), &[], 0, true, std::slice::from_ref(&outer_expr), Root::Store, false, Class::Visible, Class::Prefetch, crate::frame_demand::Allowance::Fresh, None, &mut enc).unwrap().unwrap();
    scene.jobs.push(Job::Clear(outer_image.view.clone(), wgpu::Color::GREEN));
    scene.jobs.push(Job::Clear(root.view.clone(), wgpu::Color::GREEN));
    let mut outer_units = ReadyUnits { units: vec![ReadyUnit { unit: Unit { pages: vec![outer_write], window: vec![root_write], reads: vec![outer_image.clone()], ..Default::default() }, handle: outer_handle, publish: false, lag: None }], committed: 0 };
    let first_id = enc.submission().observation_id();
    let split = { let mut work = crate::test_support::work(false); cache.stream_sources(&mut scene, &mut r, frame, &mut enc, &handle, &requests, Class::Visible, false, &mut work, None, Some(&mut outer_units)).unwrap() };
    assert_ne!(enc.submission().observation_id(), first_id, "one-tile upload window splits encoder");
    assert_eq!(outer_units.committed, outer_units.len());
    if !matches!(split, sources::Streamed::Complete) {
        crate::test_support::complete(&r);
        let mut work = crate::test_support::work(false);
        assert!(matches!(cache.stream_sources(&mut scene, &mut r, frame, &mut enc, &handle, &requests, Class::Visible, false, &mut work, None, Some(&mut outer_units)).unwrap(), sources::Streamed::Complete));
    }
    let tail = Image::with_format(&r, display_mips::Plan::at([PAGE_SIZE; 2], 0), r.device.working_format());
    scene.jobs.push(Job::Clear(tail.view.clone(), wgpu::Color::BLUE));
    let holds_before = enc.completion_count();
    cache.encode_ready_units(&mut scene, &mut r, &mut enc, &mut outer_units).unwrap();
    assert!(scene.jobs.is_empty(), "empty uncommitted suffix still encodes queued scene jobs");
    assert_eq!(enc.completion_count(), holds_before, "already-committed outer units must not re-track inputs");
    for ready in outer_units.units { cache.pages.lock().unwrap().publish_inputs(&ready.handle); }
    r.uploads.finish(&enc); drop(enc); crate::test_support::complete(&r);
    assert_eq!(crate::test_support::float_pixels(&r, &outer_image.texture)[0], [0., 1., 0., 1.]);
    assert_eq!(crate::test_support::float_pixels(&r, &root.texture)[0], [0., 1., 0., 1.]);
    assert_eq!(cache.pixels.take_root_changes(Some(before_token)).unwrap().1, outer_region);
    assert_eq!(cache.underived.region(), outer_region);
    let store = cache.pages.lock().unwrap();
    assert!(store.has(&key, page_rect([0, 0]), pages::Accuracy::Display, 1) && !store.has(&key, page_rect([1, 0]), pages::Accuracy::Display, 1));
    assert!(store.has(&outer_key, outer_region, pages::Accuracy::Display, 1), "outer Store page coverage must survive abandonment of replacement encoder");
}

#[test]
fn material_pass_table_and_55_pass_preload() {
    use crate::test_support::PassCounts;
    let extent = [2 * PAGE_SIZE; 2];
    let src = rgba8_source(extent, |x, y| [if x < PAGE_SIZE { 200 } else { 40 }, if y < PAGE_SIZE { 180 } else { 60 }, 100, 255]);
    let (doc, mut r, mut scene, _cache, _owner) = stream_fixture(extent, 1, std::slice::from_ref(&src), &[[0, 0], [1, 0]], &[]);
    let format = r.display_precision(doc.scene()).format();
    let [v0, v1] = [[0, 0], [1, 0]].map(|c| r.source_tiles.borrow().prepared_view(&src, c).unwrap().clone());
    let [a, b, l2] = [Image::with_format(&r, display_mips::Plan::at(extent, 1), format), Image::with_format(&r, display_mips::Plan::at(extent, 1), format), Image::with_format(&r, display_mips::Plan::at(extent, 2), format)];
    let mut enc = submission::CommandEncoder::new(&r.device, &Default::default());
    let cases: [(&str, Vec<Job>, &[usize], u64); 5] = [
        ("disjoint", vec![reduce_job(&r, &v0, &a, extent, [0, 0], 1, false), reduce_job(&r, &v1, &a, extent, [1, 0], 1, false)], &[1, 2], 1),
        ("raw", vec![reduce_job(&r, &v0, &a, extent, [0, 0], 1, false), reduce_job(&r, &a.view, &l2, extent, [0, 0], 2, true)], &[1, 2], 2),
        ("war", vec![reduce_job(&r, &a.view, &l2, extent, [0, 0], 2, true), reduce_job(&r, &v0, &a, extent, [0, 0], 1, false)], &[1, 2], 2),
        ("overlap_waw", vec![reduce_job(&r, &v0, &a, extent, [0, 0], 1, false), reduce_job(&r, &v1, &a, extent, [0, 0], 1, false)], &[1, 2], 2),
        ("stock_intra_unit", vec![reduce_job(&r, &v0, &a, extent, [0, 0], 1, false), reduce_job(&r, &a.view, &l2, extent, [0, 0], 2, true)], &[], 1),
    ];
    for (name, jobs, ends, expected) in cases {
        scene.jobs = jobs;
        let before = PassCounts::snapshot();
        scene.encode_jobs_with(&mut r, &mut enc, None, ends).unwrap();
        let counts = PassCounts::snapshot().delta(before);
        assert_eq!([counts.material_batches, counts.buffer_writes], [expected, 1], "{name}: {counts:?}");
    }
    let s0 = scene.reserve(&r).unwrap();
    let sv0 = scene.pool[s0].view.clone();
    scene.jobs = vec![reduce_job(&r, &v0, &b, extent, [0, 0], 1, false), reduce_job(&r, &sv0, &a, extent, [0, 0], 1, false)];
    scene.free(s0);
    let s1 = scene.reserve(&r).unwrap();
    assert_eq!(s0, s1, "ordinary free reuses the same scratch slot");
    scene.jobs.push(Job::Resample { values: [0; resample::UNIFORM_BYTES as usize], views: [v1.clone(), scene.pool[s1].view.clone()], size: [8; 2] });
    scene.jobs.push(reduce_job(&r, &scene.pool[s1].view.clone(), &b, extent, [1, 0], 1, false));
    scene.free(s1);
    let before = PassCounts::snapshot();
    scene.encode_jobs_with(&mut r, &mut enc, None, &[2, 4]).unwrap();
    assert_eq!(PassCounts::snapshot().delta(before).material_batches, 2, "same-scratch reuse splits via cross-unit WAR");
    r.uploads.finish(&enc); enc.submit(&r.queue); crate::test_support::complete(&r);

    let mut enc = submission::CommandEncoder::new(&r.device, &Default::default());
    enc.reserve_passes(submission::CommandEncoder::PASSES_PER_SUBMISSION - 1);
    scene.jobs = vec![reduce_job(&r, &v0, &a, extent, [0, 0], 1, false), reduce_job(&r, &a.view, &l2, extent, [0, 0], 2, true)];
    scene.encode_jobs_with(&mut r, &mut enc, None, &[1, 2]).unwrap();
    assert_eq!(enc.pass_count(), submission::CommandEncoder::PASSES_PER_SUBMISSION as u64 + 1);
    let callbacks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = callbacks.clone();
    enc.on_submitted_work_done(move || { count.fetch_add(1, std::sync::atomic::Ordering::AcqRel); });
    let receipt = enc.submission();
    r.uploads.finish(&enc); enc.submit(&r.queue); crate::test_support::complete(&r);
    assert_eq!((callbacks.load(std::sync::atomic::Ordering::Acquire), receipt.complete()), (1, true));
}

#[test]
fn projection_batch_overlap_and_geometry_sentinels_across_growth() {
    use crate::test_support::PassCounts;
    let extent = [2 * PAGE_SIZE, PAGE_SIZE];
    let red = rgba8_source([PAGE_SIZE; 2], |_, _| [220, 40, 30, 255]);
    let blue = rgba8_source([PAGE_SIZE; 2], |_, _| [30, 60, 230, 255]);
    let (doc, mut r, mut scene, mut cache, owner) = stream_fixture(extent, 0, &[red.clone(), blue.clone()], &[[0, 0]], &[]);
    let (id, root, format) = (doc.scene().source_target(owner).unwrap(), cache.graph.root.clone().unwrap(), r.display_precision(doc.scene()).format());
    let [red_v, blue_v] = [&red, &blue].map(|s| r.source_tiles.borrow().prepared_view(s, [0, 0]).unwrap().clone());
    let key_a = pages::Key { source: None, expression: root.clone(), extent, color: doc.composition().color, blend_space: layer_core::BlendSpace::Linear, level: 1, coordinate: [0, 0], format: wgpu::TextureFormat::Rgba32Float };
    let key_b = pages::Key { source: Some(id), ..key_a.clone() };
    let key_d = pages::Key { level: 2, format, ..key_a.clone() };
    let (src_a, src_b, src_d) = { let mut s = cache.pages.lock().unwrap(); (s.claim(&r, key_a.clone(), u64::MAX, pages::WindowId::default(), Class::Visible).unwrap(), s.claim(&r, key_b.clone(), u64::MAX, pages::WindowId::default(), Class::Visible).unwrap(), s.claim(&r, key_d.clone(), u64::MAX, pages::WindowId::default(), Class::Visible).unwrap()) };
    let [proj_b, proj_o] = [Image::with_format(&r, display_mips::Plan::at(extent, 2), format), Image::with_format(&r, display_mips::Plan::at(extent, 2), format)];
    let mut enc = submission::CommandEncoder::new(&r.device, &Default::default());
    scene.jobs = vec![reduce_job(&r, &red_v, &src_a, [PAGE_SIZE; 2], [0, 0], 1, false), reduce_job(&r, &blue_v, &src_b, [PAGE_SIZE; 2], [0, 0], 1, false), reduce_job(&r, &blue_v, &src_d, [PAGE_SIZE; 2], [0, 0], 2, false)];
    scene.encode_jobs_with(&mut r, &mut enc, None, &[]).unwrap();
    let [r0, r1] = [page_rect([0, 0]), page_rect([1, 0])];
    let (p0, p1, p2) = (pages::Projection::keyless(r0, src_a, key_a), pages::Projection::keyless(r0, src_b, key_b), pages::Projection::keyless(r1, src_d, key_d));
    let tier = Arc::new(crate::residency::Tier::default());
    let mut commands = RegionRecords::charged(&r, &tier);
    commands.begin();
    let before = PassCounts::snapshot();
    commands.project_batch(&mut r, &mut enc, &[(&p0, &proj_b), (&p1, &proj_b), (&p2, &proj_b)], doc.composition().color, layer_core::BlendSpace::Linear, || {}).unwrap();
    assert_eq!([PassCounts::snapshot().delta(before).buffer_writes, PassCounts::snapshot().delta(before).total], [1, 2]);
    for item in [&p0, &p1, &p2] { commands.project_batch(&mut r, &mut enc, &[(item, &proj_o)], doc.composition().color, layer_core::BlendSpace::Linear, || {}).unwrap(); }
    r.uploads.finish(&enc); enc.submit(&r.queue); crate::test_support::complete(&r);
    assert_eq!(crate::layer_tests::page_bytes(&r, &proj_b.texture), crate::layer_tests::page_bytes(&r, &proj_o.texture));

    let [out_a, out_b] = [Image::with_format(&r, display_mips::Plan::at([PAGE_SIZE; 2], 0), format), Image::with_format(&r, display_mips::Plan::at([PAGE_SIZE; 2], 0), format)];
    let mut vals = [0u32; 24]; vals[..8].copy_from_slice(&[0, 0, PAGE_SIZE, PAGE_SIZE, PAGE_SIZE, PAGE_SIZE, 1, 0]);
    let [ka, kb] = [[0, 0], [1, 0]].map(|c| cache.page_key(root.clone(), page_rect(c)));
    { let mut s = cache.pages.lock().unwrap(); let _ = s.claim(&r, ka.clone(), u64::MAX, pages::WindowId::default(), Class::Visible).unwrap(); let _ = s.claim(&r, kb.clone(), u64::MAX, pages::WindowId::default(), Class::Visible).unwrap(); }
    cache.pixels.ensure_root(&r, display_mips::Plan::at(extent, 0), format, "root", tier.charge(0));
    let _ = cache.coverage_snapshot();
    let commit_cell = |cache: &mut Cache, r: &mut WgpuRasterizer, enc: &mut submission::CommandEncoder, key: &pages::Key, rect: PixelRect| {
        let show = { let mut s = cache.pages.lock().unwrap(); let w = s.prepare_write(key.clone(), rect, pages::Accuracy::Display, 0).unwrap(); s.commit(w, 0, enc); s.prepare_write(key.clone(), rect, pages::Accuracy::Display, 0).unwrap() };
        cache.show(show, enc.submission()); cache.commit_window(r, enc).unwrap();
    };
    let mut enc1 = submission::CommandEncoder::new(&r.device, &Default::default());
    commands.begin();
    let bind_r = RegionRecords::binding(&r, &red_v, &r.empty_view, &out_a.view);
    commands.reduce(&mut r, &mut enc1, vals, &bind_r, "red", format).unwrap();
    commit_cell(&mut cache, &mut r, &mut enc1, &ka, r0);
    r.uploads.finish(&enc1);
    let mut dropped = submission::CommandEncoder::new(&r.device, &Default::default());
    commands.begin();
    let init_bytes = commands.storage_bytes();
    commands.write_batch(&mut r, &mut dropped, 128, |m, st| { for i in 0..128 { m.slice(i * st..i * st + 4).copy_from_slice(&(i as u32).to_le_bytes()); } }).unwrap();
    assert!(commands.storage_bytes() > init_bytes && tier.used() == commands.storage_bytes());
    commit_cell(&mut cache, &mut r, &mut dropped, &kb, r1);
    r.uploads.finish(&dropped);
    let mut enc2 = submission::CommandEncoder::new(&r.device, &Default::default());
    commands.begin();
    commands.write_batch(&mut r, &mut enc2, 256, |m, st| { for i in 0..256 { m.slice(i * st..i * st + 4).copy_from_slice(&(i as u32).to_le_bytes()); } }).unwrap();
    commands.begin();
    let bind_b = RegionRecords::binding(&r, &blue_v, &r.empty_view, &out_b.view);
    commands.reduce(&mut r, &mut enc2, vals, &bind_b, "blue", format).unwrap();
    r.uploads.finish(&enc2);
    enc1.submit(&r.queue); enc2.submit(&r.queue); drop(dropped); crate::test_support::complete(&r);
    let (px_a, px_b) = (pixels(&r, &out_a.texture)[0], pixels(&r, &out_b.texture)[0]);
    assert!(px_a[0] > 0.5 && px_a[2] < 0.1 && px_b[2] > 0.5 && px_b[0] < 0.1, "both sentinels survive growth and abandonment: {px_a:?} {px_b:?}");
    let cov = cache.coverage_snapshot();
    assert!(cov.ready(r0, pages::Accuracy::Display) && !cov.ready(r1, pages::Accuracy::Display) && cache.pixels.committed_root().is_some());
    drop(commands); assert_eq!(tier.used(), 0);
}

#[test]
fn stream_flushes_outer_material_placement_before_shifted_wet_step() {
    use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, RasterWatercolor, TileBlob, TileKey};
    let extent = [2 * PAGE_SIZE; 2];
    let offset = [17i64, 23];
    let src = rgba8_source(extent, |x, y| [(x * 3 + 91) as u8, (y * 5 + 63) as u8, 137, 220]);
    let mut doc = document_at(extent);
    composition_mut(&mut doc).blend = layer_core::BlendSpace::Linear;
    let owner = doc.scene().order()[0];
    doc.artwork.occurrences.get_mut(owner).unwrap().offset = offset;
    paint_mut(&mut doc, 0).base = Some(layer_core::authored::PaintBase::new(src.clone().into()));
    let mut data = RasterData { watercolor: Some(RasterWatercolor { wet_edge: 0.9, burnt_edge: 0.6, edge_width: 8. }), ..Default::default() };
    let plane = RasterPlane::WatercolorWetness;
    let tile = RasterTile::backed(TileBlob::encode(plane.descriptor(doc.composition().color), &vec![127; (PAGE_SIZE * PAGE_SIZE) as usize]).unwrap());
    for y in 0..2 { for x in 0..2 { data.tiles.insert(TileKey { plane, coordinate: [x, y] }, tile.clone()); } }
    paint_mut(&mut doc, 0).raster = RasterRevision::backed(data);
    let run = |flush_first: bool| {
        let id = doc.scene().source_target(owner).unwrap();
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let frame = FramePacket { blend_space: layer_core::BlendSpace::Linear, composite_all: false, ..packet(doc.scene(), extent) };
        r.ensure_document_metadata(extent, doc.scene()).unwrap();
        r.publish_cold_raster(id, &doc.scene().paint_source(owner).unwrap().raster.wait_data().unwrap()).unwrap();
        working_scene_frame(&mut r, frame);
        let mut required = crate::compile::Needs::capture_scene(&r, doc.scene(), true);
        required.render.extend(crate::startup::SourceKinds::for_scene(doc.scene()).pipelines(&r.scene_pipelines.source).cloned());
        for format in [wgpu::TextureFormat::Rgba16Float, wgpu::TextureFormat::Rgba32Float] {
            required.compute.extend(r.scene_pipelines.scale_pipelines(format).cloned());
        }
        pollster::block_on(required.prepare(&r.compilation)).unwrap();
        let mut enc = submission::CommandEncoder::new(&r.device, &Default::default());
        for c in [[0, 0], [1, 0], [0, 1], [1, 1]] {
            let prep = crate::prepare_image_tile(&src, c, r.device.working_space(), &r.device.source_samples, None).unwrap();
            Scene::decode_prepared_for(&mut r, &mut enc, &src, c, prep, crate::scene::sources::SourceUse::Exact, Class::Visible).unwrap();
        }
        r.prepare_uploads(frame, &mut [], &mut enc).unwrap();
        r.uploads.finish(&enc); enc.submit(&r.queue); crate::test_support::complete(&r);
        let mut scene = r.scene.take().unwrap_or_else(|| Scene::new(&r).unwrap());
        scene.begin_frame(); scene.scale_sources.prepare(&r, frame, &[]);
        let plan = display_mips::Plan::at(extent, 1);
        let mut cache = Cache::new(&r, Request { plan, evaluation: Evaluation::Display }, doc.scene().order().len());
        prepare_fixture_frame(&r, frame, &scene);
        cache.prepare_graph(&r, frame, &scene).unwrap();
        cache.graph.prepare(&r, frame, &scene.scale_sources, plan, false).unwrap();
        let mut enc = submission::CommandEncoder::new(&r.device, &Default::default());
        let phase = scene.scale_sources.entries[&id].phase;
        let placement = scene.reduced_placement(frame, id, phase);
        let phased = placement.packet(frame);
        let expected = scene.scale_pages.lock().unwrap().expected().cloned().unwrap();
        let mut native = crate::scene::sources::Inputs::default();
        native.source_placement(id, placement.clone()).unwrap();
        let declared = scene.declare(&mut r, native, crate::scene::sources::Declaration::scene(expected, Some(enc.submission())), |scene, r, accepted| {
            for c in [[0, 0], [1, 0], [0, 1], [1, 1]] { scene.placed_material_tile(r, phased, owner, &placement, c, accepted)?; }
            Ok(())
        }).unwrap();
        let mut outer = crate::test_support::prepare_raster(&mut r, |r| declared.acquire(r, Class::Visible)).unwrap();
        while !outer.prepare(&mut r).unwrap() { crate::test_support::settle_decodes(&mut r); }
        {
            let _record = crate::scene::sources::record_reads(&outer);
            for c in [[0, 0], [1, 0], [0, 1], [1, 1]] { scene.placed_material_tile(&r, phased, owner, &placement, c, &mut outer).unwrap(); }
        }
        assert!(Unit::default().ready(&mut scene, &mut r, &mut enc, 0, Class::Visible).unwrap());
        scene.discard_unencoded_jobs();
        scene.clear_material_pages();
        r.uploads.finish(&enc); enc.submit(&r.queue); crate::test_support::complete(&r);
        let mut enc = submission::CommandEncoder::new(&r.device, &Default::default());
        let (key, region, requests, handle) = accept_stream(&mut cache, &mut scene, &mut r, &doc, extent, owner, &mut enc);
        {
            let _record = crate::scene::sources::record_reads(&outer);
            scene.placed_material_tile(&r, phased, owner, &placement, [0, 0], &mut outer).unwrap();
        }
        assert!(!scene.jobs.is_empty() && !scene.material_pages.is_empty());
        if flush_first { scene.encode_jobs_inner(&mut r, &mut enc, None).unwrap(); }
        let streamed = { let mut work = crate::test_support::work(false); cache.stream_sources(&mut scene, &mut r, frame, &mut enc, &handle, &requests, Class::Visible, false, &mut work, None, None).unwrap() };
        assert!(matches!(streamed, sources::Streamed::Complete) && scene.jobs.is_empty(), "stream_sources did not complete: jobs={}", scene.jobs.len());
        outer.track(&mut enc); r.uploads.finish(&enc); enc.submit(&r.queue); crate::test_support::complete(&r);
        crate::layer_tests::page_bytes(&r, &cache.pages.lock().unwrap().get(&key, region, pages::Accuracy::Display, 1, Class::Visible).unwrap().texture)
    };
    let (streamed, oracle) = (run(false), run(true));
    assert!(streamed.iter().any(|&byte| byte != 0), "streamed shifted wet layer must not read blank unplaced scratch");
    assert_eq!(streamed, oracle, "streamed shifted wet layer must equal producer-first result");
}

#[test]
fn pending_level_4_stamp_group_survives_blocked_step_and_encode_failure() {
    use crate::test_support::{GatedStore, PassCounts};
    use layer_core::{BlendSpace, BrushAccumulation, BrushBlendMode, BrushRendering, BrushTip, Point, Rect, StrokeId};
    use layer_render::{Dab, DabBatch, DabBatchKind, DabMode, DabStyle};

    let extent = [4 * PAGE_SIZE, PAGE_SIZE];
    let tiles = [[0u32, 0], [1, 0], [2, 0], [3, 0]];
    let src = rgba8_source(extent, |x, y| [((x * 7 + y * 3) % 251) as u8, ((x * 5 + 19) % 239) as u8, ((y * 11 + 41) % 233) as u8, 220]);
    let style = DabStyle {
        second_brush: None, second_color_tip: None, stroke_color: None, recursive_opacity: 1.0, second_color: [0.; 3],
        random_turn: 0., grain_seed: None, mode: DabMode::Paint, execution: layer_core::BrushExecution::Dry,
        blend_space: BlendSpace::Linear, tip: BrushTip::AnalyticEllipse, tip_colors: Default::default(), tip_bounds: Default::default(),
        watercolor_tip: layer_core::WatercolorTip::Round, follow_direction: 0., diameter: 48.0, spacing: 0.25,
        opacity: 0.85, alpha_locked: false, grain: None, paper: None,
        rendering: BrushRendering { blend_mode: BrushBlendMode::Normal, accumulation: BrushAccumulation::Flow, anti_aliasing: true, ..Default::default() },
        wet_mix: Default::default(), transport: None, deform: Default::default(), blender: Default::default(),
        contact: None, full_contacts_cover_end_pose: false, liquify: None, retouch: None, selection: None,
        ordered_stamp: false, classic_tip_lod: false, sharp_grain: false, recursive_mixing: false, wide_on_screen: false, pooled_contact: false,
        burnt_edge_blend: BrushBlendMode::Multiply, gamma_blend: false, native_grain: true, grain_ceiling_mapped: false, symmetry: None,
    };
    let setup = |decoded: &[[u32; 2]]| {
        let mut doc = document_at(extent);
        composition_mut(&mut doc).blend = BlendSpace::Linear;
        let owner = paint_occurrence(&mut doc, "L4 Stamp", None);
        set_root_entries(&mut doc, vec![owner]);
        let id = doc.scene().source_target(owner).unwrap();
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        layer_render::CanvasRenderer::set_navigator_visible(&mut r, false);
        let view_l0 = crate::test_support::view([PAGE_SIZE, PAGE_SIZE]);
        crate::test_support::submit_settled(&mut r, FramePacket { view: view_l0, blend_space: BlendSpace::Linear, composite_all: true, ..packet(doc.scene(), extent) });
        let dabs: Vec<_> = tiles.iter().enumerate().map(|(i, &[px, py])| Dab {
            center: Point { x: (px * PAGE_SIZE + 128) as f32, y: (py * PAGE_SIZE + 128) as f32 },
            radii: [36.0, 36.0], rotation: [1.0, 0.0], dilution: 0.0, motion: [1.0, 0.0],
            color_rgba_linear: [0.85, 0.2 + 0.1 * i as f32, 0.15, 1.0],
            flow: 0.8, hardness: 0.8, texture_sign: [1.0, 1.0], material: [0.0, 0.0, 1.0, 0.0],
            previous: [0.0; 4], contact: [0.0; 4], previous_contact: [0.0; 4], live: Default::default(),
        }).collect();
        let batches = [DabBatch {
            preview_end: None, stroke_id: StrokeId(1), target: id, kind: DabBatchKind::Persistent,
            stroke_start: true, stroke_end: false, held_preview: false, first_dab: 0,
            dab_count: dabs.len() as u32, first_stroke_dab: 0, style: style.clone(), damage: Rect::from_extent(extent),
        }];
        crate::test_support::submit_ready(&mut r, FramePacket {
            view: view_l0, blend_space: BlendSpace::Linear, dabs: &dabs, dab_batches: &batches, ..packet(doc.scene(), extent)
        }).unwrap();
        crate::test_support::complete(&r);
        let layer_core::authored::OccurrenceContent::Paint(paint_id) = doc.artwork.occurrences.get(owner).unwrap().content else { unreachable!() };
        doc.artwork.paint.get_mut(paint_id).unwrap().base = Some(layer_core::authored::PaintBase::new(src.clone().into()));
        let mut required = crate::compile::Needs::capture_scene(&r, doc.scene(), false);
        required.render.extend(crate::startup::SourceKinds::for_scene(doc.scene()).pipelines(&r.scene_pipelines.source).cloned());
        for format in [wgpu::TextureFormat::Rgba16Float, wgpu::TextureFormat::Rgba32Float] {
            required.compute.extend(r.scene_pipelines.scale_pipelines(format).cloned());
            required.compute.push(r.scene_pipelines.scale.output(format).project.clone());
        }
        pollster::block_on(required.prepare(&r.compilation)).unwrap();
        let mut enc = submission::CommandEncoder::new(&r.device, &Default::default());
        for &c in decoded {
            let prep = crate::prepare_image_tile(&src, c, r.device.working_space(), &r.device.source_samples, None).unwrap();
            Scene::decode_prepared_for(&mut r, &mut enc, &src, c, prep, crate::scene::sources::SourceUse::Exact, Class::Visible).unwrap();
        }
        r.uploads.finish(&enc); enc.submit(&r.queue); crate::test_support::complete(&r);
        let frame = FramePacket { blend_space: BlendSpace::Linear, composite_all: false, ..packet(doc.scene(), extent) };
        r.ensure_document_metadata(extent, doc.scene()).unwrap();
        working_scene_frame(&mut r, frame);
        let mut scene = r.scene.take().unwrap_or_else(|| Scene::new(&r).unwrap());
        scene.begin_frame();
        scene.scale_sources.prepare(&r, frame, &[]);
        let plan = display_mips::Plan::at(extent, 4);
        let mut cache = Cache::new(&r, Request { plan, evaluation: Evaluation::Display }, doc.scene().order().len());
        prepare_fixture_frame(&r, frame, &scene);
        cache.prepare_graph(&r, frame, &scene).unwrap();
        cache.graph.prepare(&r, frame, &scene.scale_sources, plan, false).unwrap();
        let region = cache.plan.bounds;
        let root = cache.graph.root.clone().unwrap();
        let requests = cache.region_sources(&scene, &r, frame, region, true);
        let key = scene.scale_sources.entries[&id].key(&r, id, 4, [0, 0]);
        (doc, r, scene, cache, key, region, root, requests)
    };

    let (doc, mut r, mut scene, mut cache, key, region, root, requests) = setup(&tiles[..3]);
    assert!(r.source_tiles.borrow().prepared_view(&src, tiles[3]).is_none());
    let frame = FramePacket { blend_space: BlendSpace::Linear, composite_all: false, ..packet(doc.scene(), extent) };
    let gate = GatedStore::new(&layer_core::raster_storage::RetainedTiles::from_sources([src.as_ref()]), false);
    let mut enc = submission::CommandEncoder::new(&r.device, &Default::default());
    let handle = cache.accept_parent(&mut scene, &mut r, frame, region, &requests, 0, true, std::slice::from_ref(&root), Root::Store, false, Class::Visible, Class::Visible, crate::frame_demand::Allowance::Fresh, None, &mut enc).unwrap().unwrap();
    let before = PassCounts::snapshot();
    let stalled = {
        let mut work = crate::test_support::work(false);
        cache.stream_sources(&mut scene, &mut r, frame, &mut enc, &handle, &requests, Class::Visible, false, &mut work, None, None).unwrap()
    };
    let counts = PassCounts::snapshot().delta(before);
    assert!(matches!(stalled, sources::Streamed::Waiting(Some(_))));
    assert_eq!(counts.material_batches, 1, "3 pending L4 stamp reductions must share one compute pass: {counts:?}");
    assert!(!scene.any_scratch_occupied(), "blocked step must release all pending stamp scratch leases");
    r.uploads.finish(&enc); enc.submit(&r.queue); crate::test_support::complete(&r);
    drop(gate);
    {
        let store = cache.pages.lock().unwrap();
        for &c in &tiles[..3] { assert!(store.has(&key, page_rect(c), pages::Accuracy::Display, 4), "prefix tile {c:?} must publish"); }
        assert!(!store.has(&key, page_rect(tiles[3]), pages::Accuracy::Display, 4), "blocked tile must not publish");
    }
    let mut enc = submission::CommandEncoder::new(&r.device, &Default::default());
    let prep = crate::prepare_image_tile(&src, tiles[3], r.device.working_space(), &r.device.source_samples, None).unwrap();
    Scene::decode_prepared_for(&mut r, &mut enc, &src, tiles[3], prep, crate::scene::sources::SourceUse::Exact, Class::Visible).unwrap();
    r.uploads.finish(&enc); enc.submit(&r.queue); crate::test_support::complete(&r);
    let mut enc = submission::CommandEncoder::new(&r.device, &Default::default());
    let finished = { let mut work = crate::test_support::work(false); cache.stream_sources(&mut scene, &mut r, frame, &mut enc, &handle, &requests, Class::Visible, false, &mut work, None, None).unwrap() };
    assert!(matches!(finished, sources::Streamed::Complete));
    r.uploads.finish(&enc); enc.submit(&r.queue); crate::test_support::complete(&r);
    let blocked_bytes = crate::layer_tests::page_bytes(&r, &cache.pages.lock().unwrap().get(&key, region, pages::Accuracy::Display, 4, Class::Visible).unwrap().texture);

    let (doc, mut r, mut scene, mut cache, key, region, root, requests) = setup(&tiles);
    let frame = FramePacket { blend_space: BlendSpace::Linear, composite_all: false, ..packet(doc.scene(), extent) };
    let mut enc = submission::CommandEncoder::new(&r.device, &Default::default());
    let handle = cache.accept_parent(&mut scene, &mut r, frame, region, &requests, 0, true, std::slice::from_ref(&root), Root::Store, false, Class::Visible, Class::Visible, crate::frame_demand::Allowance::Fresh, None, &mut enc).unwrap().unwrap();
    scene.record_count = usize::MAX;
    let err = { let mut work = crate::test_support::work(false); cache.stream_sources(&mut scene, &mut r, frame, &mut enc, &handle, &requests, Class::Visible, false, &mut work, None, None) };
    assert!(matches!(err, Err(GpuRasterError::ExtentUnsupported)), "{:?}", err.err());
    assert!(scene.jobs.is_empty() && !scene.any_scratch_occupied(), "encode failure must clear jobs and release all pending stamp scratch leases");
    drop(scene.trim_scratch(0));
    assert_eq!(scene.pool_bytes(), 0, "all scratch pages must be trimmable after encode failure");
    for &c in &tiles { assert!(!cache.pages.lock().unwrap().has(&key, page_rect(c), pages::Accuracy::Display, 4), "failed batch must not publish {c:?}"); }
    scene.record_count = 0;
    let recovered = { let mut work = crate::test_support::work(false); cache.stream_sources(&mut scene, &mut r, frame, &mut enc, &handle, &requests, Class::Visible, false, &mut work, None, None).unwrap() };
    assert!(matches!(recovered, sources::Streamed::Complete));
    r.uploads.finish(&enc); enc.submit(&r.queue); crate::test_support::complete(&r);
    let recovered_bytes = crate::layer_tests::page_bytes(&r, &cache.pages.lock().unwrap().get(&key, region, pages::Accuracy::Display, 4, Class::Visible).unwrap().texture);
    assert_eq!(recovered_bytes, blocked_bytes);
}
