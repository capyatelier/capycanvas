use super::*;
use crate::test_support::{flush_engine,submit_settled};
use layer_render::RegionPreparation;

#[test]
fn fill_preview_matches_commit_and_swaps_without_changing_the_document() {
    let extent=[64,48];
    let mut document=paint_document(extent,"Fill preview");
    let r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    placement::set_source(&mut document,layer_core::color::source::rgba8_source(extent,|x,y|[(3*x) as u8,(4*y) as u8,151,77]));
    let target=target(&document);
    let (_producer,consumer)=layer_engine::input_queue(64);
    let mut engine=layer_engine::CanvasEngine::new(r,document,consumer,crate::test_support::view(extent),layer_engine::ViewTransform::IDENTITY).unwrap();
    flush_engine(&mut engine);
    let original=engine.backend_mut().readback_srgb_rgba8().unwrap();
    let authored=engine.document().artwork.clone();
    let mut coverage=layer_core::CoverageSnapshot::reveal_all(engine.document().artwork.coverage.next_handle(),extent,[0;2]);
    coverage.source.default_coverage=0.;coverage.selection=Some(rectangle([20,12,40,36]));
    let operation=layer_core::RasterOperation {placement:Affine::IDENTITY,coverage,
        kind:layer_core::RasterOperationKind::Fill {color:[1.,0.,0.,1.],texture:Default::default(),alpha_locked:false,
            edges: None, underfill:Some(rectangle([20,12,24,36]))}};
    engine.set_fill_preview(Some(layer_render::FillPreview {transaction:1,revision:0,target,operations:vec![operation.clone()]}));
    flush_engine(&mut engine);
    let shown=engine.backend_mut().readback_srgb_rgba8().unwrap();
    assert_ne!(shown,original);
    for y in 0..extent[1] {for x in 0..extent[0] {
        let at=(y*extent[0]+x) as usize*4;
        if !(20..40).contains(&x) || !(12..36).contains(&y) {assert_eq!(&shown[at..at+4],&original[at..at+4]);}
    }}
    let mut swapped=operation.clone();swapped.coverage.selection=Some(rectangle([28,16,36,32]));
    engine.set_fill_preview(Some(layer_render::FillPreview {transaction:1,revision:1,target,operations:vec![swapped]}));
    flush_engine(&mut engine);
    assert_ne!(engine.backend_mut().readback_srgb_rgba8().unwrap(),shown);
    engine.set_fill_preview(None);flush_engine(&mut engine);
    assert_eq!(engine.backend_mut().readback_srgb_rgba8().unwrap(),original);
    assert_eq!(engine.document().artwork,authored);assert!(!engine.can_undo());
    engine.append_raster_operation(target,operation).unwrap();flush_engine(&mut engine);
    let committed=engine.backend_mut().readback_srgb_rgba8().unwrap();
    for y in 0..extent[1] {for x in 0..extent[0] {
        let at=(y*extent[0]+x) as usize*4;
        if (20..24).contains(&x) && (12..36).contains(&y) {
            assert!(committed[at..at+4].iter().zip(&shown[at..at+4]).all(|(a,b)|a.abs_diff(*b)<=3));
        }else{assert_eq!(&committed[at..at+4],&shown[at..at+4]);}
    }}
    assert!(engine.undo().unwrap());flush_engine(&mut engine);
    assert_eq!(engine.backend_mut().readback_srgb_rgba8().unwrap(),original);
    assert!(!engine.can_undo());
}

#[test]
fn fill_tolerance_preview_and_commit_keep_the_latest_three_band_mask() {
    let extent=[384,256];
    let mut document=paint_document(extent,"Fill tolerance");
    placement::set_source(&mut document,layer_core::color::source::rgba8_source(extent,|x,_| {
        let gray=if x<128 {64}else if x<256 {80}else{160};[gray,gray,gray,255]
    }));
    let target=target(&document);
    let renderer=WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
    let mut engine=layer_engine::CanvasEngine::new(renderer,document,layer_engine::input_queue(8).1,
        crate::test_support::view(extent),layer_engine::ViewTransform::IDENTITY).unwrap();
    flush_engine(&mut engine);
    let original=engine.backend_mut().readback_srgb_rgba8().unwrap();
    let source=RegionSource::Scene {snapshot:engine.document().snapshot(),scope:layer_core::SceneScope::Raw(target)};
    let mut latest=None;let mut shown=Vec::new();
    for (revision,tolerance) in [0.1,0.8,0.2].into_iter().enumerate() {
        let mut query=request(source.clone(),rectangle([0,0,1,1]),RegionRefinement {close_gaps:true,edges:RegionEdges::LineMiddle,smooth_edges:true},tolerance);
        query.enclosure=None;query.position=[85,110];query.fill=Some(Default::default());
        let result=receive_request(engine.backend_mut(),query);
        assert_eq!(value(&result.pixels,64,128),255);
        assert_eq!(value(&result.pixels,192,128),255);
        assert_eq!(value(&result.pixels,320,128),if tolerance==0.8 {255}else{0});
        let mut coverage=layer_core::CoverageSnapshot::reveal_all(engine.document().artwork.coverage.next_handle(),extent,[0;2]);
        coverage.source.default_coverage=0.;coverage.selection=Some(Selection::pixels(result.pixels));
        let operation=layer_core::RasterOperation {placement:Affine::IDENTITY,coverage,
            kind:layer_core::RasterOperationKind::Fill {color:[1.,0.,0.,1.],texture:Default::default(),alpha_locked:false,
                edges: None, underfill:result.underfill.map(Selection::pixels)}};
        engine.set_fill_preview(Some(layer_render::FillPreview {transaction:51,revision:revision as u64,target,operations:vec![operation.clone()]}));
        flush_engine(&mut engine);
        shown=engine.backend_mut().readback_srgb_rgba8().unwrap();
        let far=(128*384+320)*4;
        assert_eq!(&shown[far..far+4],if tolerance==0.8 {&[255,0,0,255]}else{&original[far..far+4]});
        latest=Some(operation);
    }
    engine.set_fill_preview(None);
    engine.append_raster_operation(target,latest.unwrap()).unwrap();flush_engine(&mut engine);
    let committed=engine.backend_mut().readback_srgb_rgba8().unwrap();
    assert_eq!(committed,shown);
    let far=(128*384+320)*4;assert_eq!(&committed[far..far+4],&original[far..far+4]);
    assert!(engine.undo().unwrap());flush_engine(&mut engine);
    assert_eq!(engine.backend_mut().readback_srgb_rgba8().unwrap(),original);
}

#[test]
fn fill_amendment_restores_the_original_source_and_keeps_one_undo_entry() {
    let extent=[32;2];let mut document=paint_document(extent,"Seal removal");
    placement::set_source(&mut document,layer_core::color::source::rgba8_source(extent,|_,_|[0,0,255,255]));
    let target=target(&document);let SourceTarget::Paint(handle)=target else{unreachable!()};
    let original_source=document.artwork.paint.get(handle).unwrap().clone();
    let r=WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
    let mut engine=layer_engine::CanvasEngine::new(r,document,layer_engine::input_queue(8).1,crate::test_support::view(extent),layer_engine::ViewTransform::IDENTITY).unwrap();
    flush_engine(&mut engine);let original=engine.backend_mut().readback_srgb_rgba8().unwrap();
    let mut coverage=layer_core::CoverageSnapshot::reveal_all(engine.document().artwork.coverage.next_handle(),extent,[0;2]);
    coverage.source.default_coverage=0.;coverage.selection=Some(rectangle([8,8,16,24]));
    let mut operation=layer_core::RasterOperation {placement:Affine::IDENTITY,coverage,kind:layer_core::RasterOperationKind::Fill {
        color:[1.,0.,0.,1.],texture:Default::default(),alpha_locked:false,edges: None, underfill:None}};
    engine.append_raster_operation(target,operation.clone()).unwrap();flush_engine(&mut engine);
    let checkpoint=engine.checkpoint();let filled=engine.backend_mut().readback_srgb_rgba8().unwrap();
    let filled_source=engine.document().artwork.paint.get(handle).unwrap().clone();
    let replace=|engine:&layer_engine::CanvasEngine<WgpuRasterizer>,source|layer_core::Edit::Paint(layer_core::RecordChange::replace(&engine.document().artwork.paint,handle,Some(source)).unwrap());
    engine.preview_edit(replace(&engine,original_source.clone())).unwrap();flush_engine(&mut engine);
    assert_eq!(engine.backend_mut().readback_srgb_rgba8().unwrap(),original);
    engine.preview_edit(replace(&engine,filled_source.clone())).unwrap();flush_engine(&mut engine);
    assert_eq!(engine.backend_mut().readback_srgb_rgba8().unwrap(),filled);
    engine.preview_edit(replace(&engine,original_source.clone())).unwrap();flush_engine(&mut engine);
    operation.coverage.selection=Some(rectangle([8,8,24,24]));
    engine.preview_edit(replace(&engine,filled_source)).unwrap();
    engine.amend_raster_operations(vec![(target,operation)],checkpoint,(target,original_source)).unwrap();flush_engine(&mut engine);
    assert_ne!(engine.backend_mut().readback_srgb_rgba8().unwrap(),filled);
    assert!(engine.undo().unwrap());flush_engine(&mut engine);
    assert_eq!(engine.backend_mut().readback_srgb_rgba8().unwrap(),original);assert!(!engine.can_undo());
}

#[test]
fn region_cache_restore_keeps_all_pages_while_frame_time_advances() {
    fn settle(r:&mut WgpuRasterizer,document:&Document,elapsed:&mut f32) {
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(30);
        loop {
            *elapsed+=1.;
            let frame=Arc::new(artwork::Frame::new(FramePacket {time_seconds:*elapsed,..packet(document.scene(),document.composition().size)}));
            let mut encoder=crate::submission::CommandEncoder::new(&r.device,&Default::default());
            r.drain_image_decodes(&mut encoder).unwrap();
            r.prefetch_regions(&frame,&mut encoder,&mut crate::test_support::work(false)).unwrap();
            r.uploads.finish(&encoder);encoder.submit(&r.queue);
            r.wait_idle().unwrap();
            if !r.regions.as_ref().unwrap().background_pending() {break;}
            assert!(std::time::Instant::now()<deadline,"reference preparation must finish");
        }
    }
    use layer_core::raster::{RasterData,RasterPlane,RasterRevision,RasterTile,TileBlob,TileKey};
    let extent=[384,256];
    let mut document=paint_document(extent,"Restored reference");
    let paint=target(&document);
    let empty=placement::paint(&document).raster.clone();
    let bytes=[255,0,0,255].repeat((PAGE_SIZE*PAGE_SIZE) as usize);
    let tile=RasterTile::backed(TileBlob::encode(document.composition().color.paint_descriptor(),&bytes).unwrap());
    placement::paint_mut(&mut document).raster=RasterRevision::backed(RasterData {tiles:(0..2).map(|x|
        (TileKey {plane:RasterPlane::Color,coordinate:[x,0]},tile.clone())).collect(),..Default::default()});
    let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    frame(&mut r,&document,extent);
    r.startup=Some(startup::Startup::new(r.compilation.clone()).unwrap());
    r.shader_idle(true,true);
    let leaf=placement::occurrence_id(&document);
    let source=|document:&Document|RegionSource::reference(document.snapshot(),leaf).unwrap();
    r.prepare_regions(Some(&RegionPreparation {source:source(&document),reference_count:None,paper:None,tolerance:0.,refinement:Default::default(),enclosed:false}));
    let mut elapsed=0.;
    settle(&mut r,&document,&mut elapsed);
    placement::paint_mut(&mut document).raster=empty.clone();document.revision+=1;
    submit_ready(&mut r,FramePacket {restore_rasters:&[(paint,empty)],time_seconds:elapsed,..packet(document.scene(),extent)}).unwrap();
    settle(&mut r,&document,&mut elapsed);
    let (_,classified,dirty)=crate::region_requests::tests::cached_pages(&r);
    assert!(dirty.is_empty());
    let classified=pollster::block_on(crate::local_tone::read_buffer_async(&r.device,&r.queue,classified.as_ref().unwrap())).unwrap();
    assert!(classified.iter().all(|byte|*byte==255),"restored transparent pages remain eligible");
    for _ in 0..2 {
        let mut query=request(source(&document),rectangle([0,0,1,1]),Default::default(),0.);
        query.enclosure=None;query.position=[192,128];
        let result=receive_request(&mut r,query);
        assert_eq!(result.pixels.bounds(),[0,0,extent[0],extent[1]]);
        for point in [[64,128],[320,128]] {assert_eq!(value(&result.pixels,point[0],point[1]),255);}
    }
}

#[test]
fn region_cache_reference_edits_match_fresh_masks_across_page_and_window_seams() {
    let extent=[4097,257];
    let alpha=(0..extent[0]*extent[1]).map(|i| {
        let (x,y)=(i%extent[0],i/extent[0]);
        f32::from((barrier([80,32,2100,225],x,y) && !(y==32 && (252..260).contains(&x)))
            || (barrier([3300,32,3900,225],x,y) && !(y==32 && (3596..3604).contains(&x))))
    }).collect::<Vec<_>>();
    let mut document=Document::new(layer_core::authored::PortableId::random(),extent[0],extent[1],
        layer_core::DocumentNames {paint:"Reference".into(),paper:"Paper".into()});
    placement::set_source(&mut document,layer_core::color::source::rgba8_source(extent,|x,y|
        [0,0,0,(alpha[(y*extent[0]+x) as usize]*255.) as u8]));
    assert!(document.bottom_paper().is_some());
    let reference=placement::occurrence_id(&document);
    let paint=target(&document);
    let SourceTarget::Paint(handle)=paint else {unreachable!()};
    let original=document.artwork.paint.get(handle).unwrap().raster.clone();
    let empty=paint_document(extent,"Fill target");
    let (_,stop)=placement::append_paint(&mut document,"Fill target",placement::paint(&empty).clone());
    let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    frame(&mut r,&document,extent);
    let preparation=|document:&Document| {
        let snapshot=document.snapshot();
        RegionPreparation {source:RegionSource::Intersection(vec![RegionSource::reference(snapshot.clone(),reference).unwrap(),
            RegionSource::Scene {snapshot,scope:layer_core::SceneScope::Raw(stop)}]),reference_count:Some(1),paper:None,tolerance:0.,refinement:Default::default(),enclosed:false}
    };
    r.prepare_regions(Some(&preparation(&document)));
    submit_settled(&mut r,packet(document.scene(),extent));
    for stage in 1..=4 {
        if stage%2==1 {
            document.artwork.paint.get_mut(handle).unwrap().raster=layer_core::raster::RasterRevision::pending();
            document.revision+=1;
            let mut ink=dab([0.,0.,0.,1.]);
            ink.center=Point {x:if stage==1 {256.}else{1888.},y:128.};ink.radii=[2.,112.];
            let mut stroke=batch(paint);stroke.damage=ink.bounds();
            submit_ready(&mut r,FramePacket {dabs:&[ink],dab_batches:&[stroke],..packet(document.scene(),extent)}).unwrap();
        }else{
            document.artwork.paint.get_mut(handle).unwrap().raster=original.clone();document.revision+=1;
            submit_ready(&mut r,FramePacket {restore_rasters:&[(paint,original.clone())],..packet(document.scene(),extent)}).unwrap();
        }
        submit_settled(&mut r,packet(document.scene(),extent));
        let prepared=preparation(&document);
        r.prepare_regions(Some(&prepared));
        assert!(!r.regions.as_ref().unwrap().background_pending(),"preparation must adopt the current reference without a second build, stage {stage}");
        let mut queries=Vec::new();let mut cached=Vec::new();
        for edges in [RegionEdges::Exact,RegionEdges::LineMiddle,RegionEdges::GrowShrink(2)] {
            for position in [[120,128],[3600,128]] {
                let mut query=request(prepared.source.clone(),rectangle([0,0,1,1]),RegionRefinement {edges,..Default::default()},0.);
                query.reference_count=Some(1);query.enclosure=None;query.position=position;
                cached.push(receive_request(&mut r,query.clone()));queries.push(query);
            }
        }
        r.prepare_regions(None);r.regions=None;
        for (query,cached) in queries.into_iter().zip(cached) {
            let fresh=receive_request(&mut r,query);
            assert_eq!((cached.pixels.bounds(),cached.pixels.words()),(fresh.pixels.bounds(),fresh.pixels.words()),"stage {stage}");
            assert_eq!(cached.underfill.as_deref().map(|pixels|(pixels.bounds(),pixels.words())),
                fresh.underfill.as_deref().map(|pixels|(pixels.bounds(),pixels.words())),"underfill stage {stage}");
        }
        r.prepare_regions(Some(&prepared));
        submit_settled(&mut r,packet(document.scene(),extent));
    }
}

#[test]
fn region_cache_tracks_clipping_group_children_and_topology() {
    let extent=[129;2];
    let alpha=(0..extent[0]*extent[1]).map(|i|f32::from(barrier([16,16,112,112],i%extent[0],i/extent[0]))).collect::<Vec<_>>();
    let mut document=uniform_document(extent,&alpha);
    let child=placement::occurrence_id(&document);let paint=target(&document);
    let SourceTarget::Paint(handle)=paint else {unreachable!()};
    let original=document.artwork.paint.get(handle).unwrap().raster.clone();
    document.apply(document.group_layers_edit(&[child],layer_core::LayerBlend::Normal,"Clip base").unwrap()).unwrap();
    let group=document.scene().children(None)[0];
    let opaque=uniform_document(extent,&vec![1.;(extent[0]*extent[1]) as usize]);
    let (reference,_)=placement::append_paint(&mut document,"Clipped reference",placement::paint(&opaque).clone());
    document.apply(document.drop_layers_edit(&[reference],group,layer_core::OccurrenceDropPosition::Above).unwrap().edit).unwrap();
    let mut clipped=document.scene().occurrence(reference).unwrap().clone();clipped.attachment=layer_core::Attachment::Clip;
    document.apply(layer_core::Edit::Occurrence(layer_core::authored::RecordChange::replace(&document.artwork.occurrences,reference,Some(clipped)).unwrap())).unwrap();
    assert_eq!(document.scene().clipping_base(reference),Some(group));
    let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();frame(&mut r,&document,extent);
    for stage in 0..4 {
        if stage==1 {
            document.artwork.paint.get_mut(handle).unwrap().raster=layer_core::raster::RasterRevision::pending();document.revision+=1;
            let mut ink=dab([0.,0.,0.,1.]);ink.center=Point {x:64.,y:64.};ink.radii=[2.,54.];
            let mut stroke=batch(paint);stroke.damage=ink.bounds();
            submit_ready(&mut r,FramePacket {dabs:&[ink],dab_batches:&[stroke],..packet(document.scene(),extent)}).unwrap();
        }else if stage==2 {
            document.artwork.paint.get_mut(handle).unwrap().raster=original.clone();document.revision+=1;
            submit_ready(&mut r,FramePacket {restore_rasters:&[(paint,original.clone())],..packet(document.scene(),extent)}).unwrap();
        }else if stage==3 {
            let alpha=(0..extent[0]*extent[1]).map(|i|f32::from(i%extent[0]==64 && (16..112).contains(&(i/extent[0])))).collect::<Vec<_>>();
            let added=uniform_document(extent,&alpha);
            let (added,_)=placement::append_paint(&mut document,"New clip child",placement::paint(&added).clone());
            let edit=document.drop_layers_edit(&[added],group,layer_core::OccurrenceDropPosition::Into).unwrap().edit;
            document.apply(edit).unwrap();submit_settled(&mut r,packet(document.scene(),extent));
        }
        let source=RegionSource::reference(document.snapshot(),reference).unwrap();
        let prepared=RegionPreparation {source:source.clone(),reference_count:None,paper:None,tolerance:0.,refinement:Default::default(),enclosed:false};
        r.prepare_regions(Some(&prepared));submit_settled(&mut r,packet(document.scene(),extent));
        let mut query=request(source,rectangle([0,0,1,1]),Default::default(),0.);query.enclosure=None;query.position=[40,64];
        let cached=receive_request(&mut r,query.clone());
        assert_eq!(value(&cached.pixels,80,64),if stage%2==0 {255}else{0},"stage {stage}");
        r.prepare_regions(None);r.regions=None;
        let fresh=receive_request(&mut r,query);
        assert_eq!((cached.pixels.bounds(),cached.pixels.words()),(fresh.pixels.bounds(),fresh.pixels.words()),"stage {stage}");
        r.prepare_regions(Some(&prepared));submit_settled(&mut r,packet(document.scene(),extent));
    }
}

#[test]
fn region_cache_prewarm_pauses_for_contact_resumes_idle_and_promotes_demand() {
    let extent=[64;2];
    let alpha=(0..extent[0]*extent[1]).map(|i|f32::from(barrier([12,12,52,52],i%extent[0],i/extent[0]))).collect::<Vec<_>>();
    let document=uniform_document(extent,&alpha);
    let source=RegionSource::Scene {snapshot:document.snapshot(),scope:layer_core::SceneScope::Raw(target(&document))};
    let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    submit_settled(&mut r,packet(document.scene(),extent));
    r.startup=Some(startup::Startup::new(r.compilation.clone()).unwrap());
    r.shader_idle(false,false);
    r.prepare_regions(Some(&RegionPreparation {source:source.clone(),reference_count:None,paper:None,tolerance:0.,refinement:Default::default(),enclosed:false}));
    assert!(r.regions.as_ref().unwrap().background_pending());
    assert!(r.next_frame()!=layer_render::FrameDemand::Work);
    let frame=r.artwork_frame.clone().unwrap();
    let mut encoder=crate::submission::CommandEncoder::new(&r.device,&Default::default());
    r.prefetch_regions(&frame,&mut encoder,&mut crate::test_support::work(false)).unwrap();
    assert_eq!(encoder.pass_count(),0);
    assert!(r.regions.as_ref().unwrap().raw.mask().is_none());
    r.shader_idle(true,true);
    assert!(r.next_frame()==layer_render::FrameDemand::Work);
    r.prefetch_regions(&frame,&mut encoder,&mut crate::test_support::work(false)).unwrap();
    r.shader_idle(false,false);
    assert!(r.next_frame()!=layer_render::FrameDemand::Work);
    let mut query=request(source,rectangle([0,0,1,1]),exact(),0.);
    query.enclosure=None;query.position=[32,32];
    check(&receive_request(&mut r,query),&rectangles(extent,&[[13,13,51,51]]),extent);
    assert!(crate::region_requests::tests::cache_ready(&r));
    assert!(r.regions.as_ref().unwrap().background_pending());
    assert!(r.next_frame()!=layer_render::FrameDemand::Work);
    r.shader_idle(true,true);
    submit_settled(&mut r,packet(document.scene(),extent));
    assert!(!r.regions.as_ref().unwrap().background_pending());
    r.prepare_regions(None);
}

#[test]
fn region_cache_prewarm_completes_reuses_and_schedules_changed_preparation() {
    let extent = [513, 257];
    let alpha = (0..extent[0] * extent[1]).map(|i| f32::from(barrier([40, 40, 473, 225], i % extent[0], i / extent[0]))).collect::<Vec<_>>();
    let document = uniform_document(extent, &alpha);
    let source = RegionSource::Scene { snapshot: document.snapshot(), scope: layer_core::SceneScope::Raw(target(&document)) };
    let expected = [vec![[41., 41.], [472., 41.], [472., 224.], [41., 224.]]];
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    assert!(r.regions.is_none());
    r.prepare_regions(Some(&RegionPreparation { source: source.clone(), reference_count: Some(2), paper: None, tolerance: 0., refinement:Default::default(),enclosed: false }));
    assert!(r.regions.is_none());
    frame(&mut r, &document, extent);
    r.set_refine_chunk(Some(1_048_576.));
    for enclosed in [false, true] {
        let mut preparation = RegionPreparation { source: source.clone(), reference_count: None, paper: None, tolerance: 0., refinement:Default::default(),enclosed };
        r.prepare_regions(Some(&preparation));
        assert!(r.regions.as_ref().unwrap().background_pending());
        submit_ready(&mut r, packet(document.scene(), extent)).unwrap();
        assert!(r.regions.as_ref().unwrap().background_pending());
        submit_settled(&mut r, packet(document.scene(), extent));
        assert!(!r.regions.as_ref().unwrap().background_pending());
        let mut query = request(source.clone(), rectangle([10, 10, 503, 247]), exact(), 0.);
        query.position = [100, 100];
        if !enclosed { query.enclosure = None; }
        assert!(r.request_region(query.clone().into()).unwrap());
        assert!(!r.regions.as_ref().unwrap().background_pending(), "a prepared tap must reuse its reference geometry");
        let result = crate::test_support::mask_result(crate::test_support::wait_until("prepared region readback timed out", || r.take_region().ok_or(())).unwrap());
        assert_eq!((result.request_id, result.placement, result.pixels.extent()), (91, Affine::IDENTITY, extent));
        score_geometry(&result.pixels, &expected, [0, 0], &[], "prepared region").unwrap();
        preparation.tolerance = 0.25;
        r.prepare_regions(Some(&preparation));
        assert!(r.regions.as_ref().unwrap().background_pending(), "changed preparation must schedule work immediately");
        assert!(r.next_frame()==layer_render::FrameDemand::Work);
        submit_settled(&mut r, packet(document.scene(), extent));
        assert!(!r.regions.as_ref().unwrap().background_pending());
        query.tolerance = preparation.tolerance;
        let result = receive_request(&mut r, query);
        assert_eq!((result.request_id, result.placement, result.pixels.extent()), (91, Affine::IDENTITY, extent));
        score_geometry(&result.pixels, &expected, [0, 0], &[], "changed preparation").unwrap();
    }
    r.prepare_regions(None);
    assert!(!r.regions.as_ref().unwrap().background_pending());
}

#[test]
fn region_cache_foreground_promotion_cancel_drops_the_old_request() {
    let extent = [513, 257];
    let alpha = (0..extent[0] * extent[1]).map(|i| f32::from(barrier([40, 40, 180, 225], i % extent[0], i / extent[0]))).collect::<Vec<_>>();
    let mut document = uniform_document(extent, &alpha);
    let first = target(&document);
    let alpha = (0..extent[0] * extent[1]).map(|i| f32::from(barrier([210, 60, 500, 240], i % extent[0], i / extent[0]))).collect::<Vec<_>>();
    let second = uniform_document(extent, &alpha);
    let (_, second) = placement::append_paint(&mut document, "Other reference", placement::paint(&second).clone());
    let snapshot = document.snapshot();
    let source = RegionSource::Scene { snapshot: snapshot.clone(), scope: layer_core::SceneScope::Raw(first) };
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    frame(&mut r, &document, extent);
    r.set_refine_chunk(Some(1_048_576.));
    r.prepare_regions(Some(&RegionPreparation { source: source.clone(), reference_count: None, paper: None, tolerance: 0., refinement:Default::default(),enclosed: false }));
    submit_ready(&mut r, packet(document.scene(), extent)).unwrap();
    assert!(r.regions.as_ref().unwrap().background_pending());
    let mut query = request(source, rectangle([0, 0, 1, 1]), exact(), 0.);
    query.enclosure = None; query.position = [100, 100]; query.request_id = 90;
    assert!(r.request_region(query.into()).unwrap());
    assert!(r.region_pending());
    r.prepare_regions(Some(&RegionPreparation { source: RegionSource::Composite, reference_count: Some(2), paper: None, tolerance: 0., refinement:Default::default(),enclosed: false }));
    assert!(r.region_pending());
    r.cancel_region();
    assert!(!r.region_pending());
    assert!(r.take_region().is_none());
    let source = RegionSource::Scene { snapshot, scope: layer_core::SceneScope::Raw(second) };
    r.prepare_regions(Some(&RegionPreparation { source: source.clone(), reference_count: None, paper: None, tolerance: 0., refinement:Default::default(),enclosed: false }));
    let mut query = request(source, rectangle([0, 0, 1, 1]), exact(), 0.);
    query.enclosure = None; query.position = [300, 100];
    let result = receive_request(&mut r, query);
    assert_eq!((result.request_id, result.placement, result.pixels.extent()), (91, Affine::IDENTITY, extent));
    score_geometry(&result.pixels, &[vec![[211., 61.], [499., 61.], [499., 239.], [211., 239.]]], [0, 0], &[], "request after cancellation").unwrap();
    assert!(!r.region_pending());
    assert!(r.take_region().is_none());
    r.prepare_regions(None);
}

#[test]
fn region_cache_prewarm_rebuilds_for_an_opaque_seed() {
    let extent=[64;2];
    let mut document=paint_document(extent,"Opaque reference");
    placement::set_source(&mut document,layer_core::color::source::rgba8_source(extent,|x,y| {
        let wall=(16..48).contains(&x) && (16..48).contains(&y)
            && (!(20..44).contains(&x) || !(20..44).contains(&y))
            && !((31..33).contains(&x) && y<20);
        if wall {[0,0,0,255]}else{[255;4]}
    }));
    let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    frame(&mut r,&document,extent);
    r.prepare_regions(Some(&RegionPreparation {source:RegionSource::Composite,reference_count:None,paper:None,tolerance:0.,refinement:Default::default(),enclosed:false}));
    submit_settled(&mut r,packet(document.scene(),extent));
    for close_gaps in [false,true] {
        let mut query=request(RegionSource::Composite,rectangle([0,0,1,1]),RegionRefinement {close_gaps,..exact()},0.);
        query.enclosure=None;query.position=[32,32];
        let result=receive_request(&mut r,query);
        assert_eq!(value(&result.pixels,32,32),255);
        assert_eq!(value(&result.pixels,0,0),if close_gaps{0}else{255});
        if close_gaps {score_geometry(&result.pixels,&[vec![[20.,20.],[44.,20.],[44.,44.],[20.,44.]]],[0;2],&[],"opaque seed").unwrap();}
    }
}

#[test]
fn region_cache_reference_parent_offset_moves_warm_geometry() {
    let extent = [192, 160];
    let alpha = (0..extent[0] * extent[1]).map(|i| f32::from(barrier([20, 20, 80, 100], i % extent[0], i / extent[0]))).collect::<Vec<_>>();
    let mut document = uniform_document(extent, &alpha);
    let leaf = placement::occurrence_id(&document);
    let target = target(&document);
    document.apply(document.group_layers_edit(&[leaf], layer_core::LayerBlend::Normal, "Reference group").unwrap()).unwrap();
    let group = document.scene().children(None)[0];
    let source = RegionSource::Scene { snapshot: document.snapshot(), scope: layer_core::SceneScope::Raw(target) };
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    frame(&mut r, &document, extent);
    r.prepare_regions(Some(&RegionPreparation { source: source.clone(), reference_count: None, paper: None, tolerance: 0., refinement:Default::default(),enclosed: false }));
    submit_settled(&mut r, packet(document.scene(), extent));
    assert!(!r.regions.as_ref().unwrap().background_pending());
    let mut query = request(source, rectangle([0, 0, 1, 1]), exact(), 0.);
    query.enclosure = None; query.position = [40, 60];
    let before = receive_request(&mut r, query);
    assert_eq!((before.request_id, before.placement, before.pixels.extent()), (91, Affine::IDENTITY, extent));
    score_geometry(&before.pixels, &[vec![[21., 21.], [79., 21.], [79., 99.], [21., 99.]]], [0, 0], &[], "original reference position").unwrap();
    let mut owner = document.scene().occurrence(group).unwrap().clone();
    owner.offset = [40, 10];
    let change = layer_core::authored::RecordChange::replace(&document.artwork.occurrences, group, Some(owner)).unwrap();
    document.apply(layer_core::Edit::Occurrence(change)).unwrap();
    let source = RegionSource::Scene { snapshot: document.snapshot(), scope: layer_core::SceneScope::Raw(target) };
    r.prepare_regions(Some(&RegionPreparation { source: source.clone(), reference_count: None, paper: None, tolerance: 0., refinement:Default::default(),enclosed: false }));
    assert!(r.regions.as_ref().unwrap().background_pending());
    submit_settled(&mut r, packet(document.scene(), extent));
    assert!(!r.regions.as_ref().unwrap().background_pending());
    let mut query = request(source, rectangle([0, 0, 1, 1]), exact(), 0.);
    query.enclosure = None; query.position = [90, 70];
    let after = receive_request(&mut r, query);
    assert_eq!((after.request_id, after.placement, after.pixels.extent()), (91, Affine::IDENTITY, extent));
    score_geometry(&after.pixels, &[vec![[61., 31.], [119., 31.], [119., 109.], [61., 109.]]], [0, 0], &[], "moved reference parent").unwrap();
    assert_eq!(value(&after.pixels, 90, 70), 255);
    assert_eq!(value(&after.pixels, 40, 60), 0);
    assert_eq!(value(&after.pixels, 0, 0), 0);
    assert_eq!(value(&before.pixels, 40, 60), 255);
    assert_eq!(value(&before.pixels, 90, 70), 0);
    r.prepare_regions(None);
}

#[test]
fn region_cache_stop_target_dab_and_restore_keep_reference_geometry_ready() {
    let extent = [192, 160];
    let alpha = (0..extent[0] * extent[1]).map(|i| f32::from(barrier([20, 20, 160, 140], i % extent[0], i / extent[0]))).collect::<Vec<_>>();
    let mut document = uniform_document(extent, &alpha);
    let leaf = placement::occurrence_id(&document);
    let empty = paint_document(extent, "Stop target");
    let (_, stop) = placement::append_paint(&mut document, "Stop target", placement::paint(&empty).clone());
    let SourceTarget::Paint(handle) = stop else { unreachable!() };
    let original = document.artwork.paint.get(handle).unwrap().raster.clone();
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    frame(&mut r, &document, extent);
    for stage in 0..3 {
        if stage == 1 {
            document.artwork.paint.get_mut(handle).unwrap().raster = layer_core::raster::RasterRevision::pending();
            document.revision += 1;
            let mut ink = dab([1., 0., 0., 1.]);
            ink.center = Point { x: 96., y: 80. }; ink.radii = [400.; 2];
            let mut stroke = batch(stop);
            stroke.damage = ink.bounds(); stroke.style.selection = Some(Arc::new(rectangle([90, 0, 110, 160])));
            crate::test_support::submit_committed(&mut r, FramePacket { dabs: &[ink], dab_batches: &[stroke], ..packet(document.scene(), extent) }).unwrap();
            assert!(!r.regions.as_ref().unwrap().background_pending(), "painting only Stop must preserve the reference cache");
        } else if stage == 2 {
            document.artwork.paint.get_mut(handle).unwrap().raster = original.clone();
            document.revision += 1;
            submit_ready(&mut r, FramePacket { restore_rasters: &[(stop, original.clone())], ..packet(document.scene(), extent) }).unwrap();
            assert!(!r.regions.as_ref().unwrap().background_pending(), "restoring only Stop must preserve the reference cache");
        }
        let snapshot = document.snapshot();
        let source = RegionSource::Intersection(vec![RegionSource::reference(snapshot.clone(), leaf).unwrap(),
            RegionSource::Scene { snapshot, scope: layer_core::SceneScope::Raw(stop) }]);
        r.prepare_regions(Some(&RegionPreparation { source: source.clone(), reference_count: Some(1), paper: None, tolerance: 0., refinement:Default::default(),enclosed: false }));
        if stage == 0 { submit_settled(&mut r, packet(document.scene(), extent)); }
        assert!(!r.regions.as_ref().unwrap().background_pending(), "Stop changes must not reclassify references");
        let mut query = request(source, rectangle([0, 0, 1, 1]), exact(), 0.);
        query.reference_count = Some(1); query.enclosure = None; query.position = [40, 80];
        let result = receive_request(&mut r, query);
        assert_eq!((result.request_id, result.placement, result.pixels.extent()), (91, Affine::IDENTITY, extent));
        let right = if stage == 1 { 90. } else { 159. };
        score_geometry(&result.pixels, &[vec![[21., 21.], [right, 21.], [right, 139.], [21., 139.]]], [0, 0], &[], "Stop target history").unwrap();
        assert_eq!(value(&result.pixels, 40, 80), 255);
        assert_eq!(value(&result.pixels, 120, 80), if stage == 1 { 0 } else { 255 });
        assert_eq!(value(&result.pixels, 0, 0), 0);
        assert!(!r.regions.as_ref().unwrap().background_pending());
    }
    r.prepare_regions(None);
}

#[test]
fn fill_keeps_the_tapped_thin_region_between_target_colours() {
    let extent=[64;2];
    let mut document=uniform_document(extent,&vec![0.;4096]);let reference=placement::occurrence_id(&document);
    let mut colours=paint_document(extent,"Target colours");
    placement::set_source(&mut colours,layer_core::color::source::rgba8_source(extent,|x,y|
        if x==21 && (20..44).contains(&y){[0;4]}else{[220,40,20,255]}));
    let (_,stop)=placement::append_paint(&mut document,"Target colours",placement::paint(&colours).clone());
    let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();frame(&mut r,&document,extent);
    let snapshot=document.snapshot();
    let source=RegionSource::Intersection(vec![RegionSource::reference(snapshot.clone(),reference).unwrap(),
        RegionSource::Scene {snapshot,scope:layer_core::SceneScope::Raw(stop)}]);
    let mut query=request(source,rectangle([0,0,1,1]),exact(),0.);
    query.position=[21,30];query.enclosure=None;query.reference_count=Some(1);
    check(&receive_request(&mut r,query),&rectangles(extent,&[[21,20,22,44]]),extent);
}

#[test]
fn fill_drag_accumulates_each_crossed_region_without_filling_the_dividing_ink() {
    let extent=[160,120];
    let alpha=(0..extent[0]*extent[1]).map(|i| {let (x,y)=(i%extent[0],i/extent[0]);
        f32::from(barrier([24,20,136,100],x,y) || x==70 && (20..100).contains(&y))}).collect::<Vec<_>>();
    let document=uniform_document(extent,&alpha);
    let source=RegionSource::Scene {snapshot:document.snapshot(),scope:layer_core::SceneScope::Raw(target(&document))};
    let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();frame(&mut r,&document,extent);
    let mut query=request(source,rectangle([0,0,1,1]),exact(),0.);query.enclosure=None;query.position=[40,60];
    query.fill=Some(Default::default());
    let first=receive_request(&mut r,query.clone());assert_eq!(first.next,None);
    query.trail=Some(layer_render::RegionTrail {segments:vec![[[40.,60.],[110.,60.]]].into(),continued:false,joined:true});
    let path=receive_request(&mut r,query.clone());let next=path.next.unwrap();
    assert!((71..135).contains(&next[0]),"{next:?}");query.continue_at(next);
    let complete=receive_request(&mut r,query.clone());assert_eq!(complete.next,None);
    check(&complete,&rectangles(extent,&[[25,21,70,99],[71,21,135,99]]),extent);
    query.restart();assert_eq!(query.position,[40,60]);
    let reset=receive_request(&mut r,query);assert!(reset.next.is_some());
}

#[test]
fn fill_drag_reaches_second_region_inside_paged_selection() {
    let extent = [512u32, 256];
    let alpha = (0..extent[0] * extent[1])
        .map(|i| {
            let (x, y) = (i % extent[0], i / extent[0]);
            f32::from(barrier([260, 40, 480, 180], x, y) || (x == 320 && (40..180).contains(&y)))
        })
        .collect::<Vec<_>>();
    let document = uniform_document(extent, &alpha);
    let source = RegionSource::Scene {
        snapshot: document.snapshot(),
        scope: layer_core::SceneScope::Raw(target(&document)),
    };
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    frame(&mut r, &document, extent);

    let mut page1 = vec![0u32; layer_core::SELECTION_PAGE_WORDS];
    for y in 96..104u32 {
        for x in 290..350u32 {
            let lx = x - 256;
            page1[(y * 64 + lx / 4) as usize] |= 0xffu32 << ((lx % 4) * 8);
        }
    }
    let page1_arc: std::sync::Arc<[u32]> = page1.into();
    let mut flat_words = vec![0u32; (extent[0] / 4 * extent[1]) as usize];
    for y in 96..104u32 {
        for x in 290..350u32 {
            flat_words[(y * (extent[0] / 4) + x / 4) as usize] |= 0xffu32 << ((x % 4) * 8);
        }
    }
    let flat_sel = Selection::pixels(std::sync::Arc::new(
        layer_core::SelectionPixels::bytes(extent, [290, 96, 350, 104], flat_words).unwrap(),
    ));
    let paged_zero = Selection::pixels(std::sync::Arc::new(
        layer_core::SelectionPixels::from_pages(
            extent,
            layer_core::SelectionPageBase::Uniform(0),
            std::collections::BTreeMap::from([([1, 0], (page1_arc.clone(), [290, 96, 350, 104]))]),
        )
        .unwrap(),
    ));
    let zero_page: std::sync::Arc<[u32]> = vec![0u32; layer_core::SELECTION_PAGE_WORDS].into();
    let paged_full = Selection::pixels(std::sync::Arc::new(
        layer_core::SelectionPixels::from_pages(
            extent,
            layer_core::SelectionPageBase::Uniform(255),
            std::collections::BTreeMap::from([
                ([0, 0], (zero_page, [0; 4])),
                ([1, 0], (page1_arc, [290, 96, 350, 104])),
            ]),
        )
        .unwrap(),
    ));

    let run = |r: &mut WgpuRasterizer, limit: Selection| {
        let mut query = request(source.clone(), rectangle([0, 0, 1, 1]), exact(), 0.);
        query.enclosure = None;
        query.limit = Some(std::sync::Arc::new(limit));
        query.position = [300, 100];
        query.fill = Some(Default::default());
        query.trail = Some(layer_render::RegionTrail {
            segments: vec![[[300., 100.], [340., 100.]]].into(),
            continued: false,
            joined: true,
        });
        let first = receive_request(r, query.clone());
        let next = first.next.expect("drag Fill must cross into the second selected region");
        assert!((321..350).contains(&next[0]), "unexpected second seed {next:?}");
        query.continue_at(next);
        let complete = receive_request(r, query);
        assert_eq!(complete.next, None);
        complete.pixels.words().to_vec()
    };

    let expected = run(&mut r, flat_sel);
    r.selection_clip.reset();
    assert_eq!(run(&mut r, paged_zero), expected, "paged format 3 must match flat drag Fill");
    r.selection_clip.reset();
    assert_eq!(run(&mut r, paged_full), expected, "paged format 4 must match flat drag Fill");
}

#[test]
fn an_area_repeated_at_other_points_joins_the_selection_it_adds_to() {
    let extent=[160,120];
    let alpha=(0..extent[0]*extent[1]).map(|i| {let (x,y)=(i%extent[0],i/extent[0]);
        f32::from(barrier([24,20,136,100],x,y) || (x==60 || x==99) && (20..100).contains(&y))}).collect::<Vec<_>>();
    let document=uniform_document(extent,&alpha);
    let source=RegionSource::Scene {snapshot:document.snapshot(),scope:layer_core::SceneScope::Raw(target(&document))};
    let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();frame(&mut r,&document,extent);
    let mut query=request(source,rectangle([0,0,1,1]),exact(),0.);query.enclosure=None;query.position=[40,60];
    query.selection=Some(layer_render::SelectionRefinement {resize:0,mode:layer_core::SelectionMode::Add,antialias:true,feather:0.,
        previous:Some(std::sync::Arc::new(rectangle([2,2,10,10]))),source_to_document:Affine::IDENTITY,keep_canvas_edges:false});
    query.trail=Some(layer_render::RegionTrail {segments:[[40.,60.],[119.,60.],[400.,60.]].map(|p|[p;2]).into(),continued:false,joined:true});
    let first=receive_request(&mut r,query.clone());
    assert_eq!([40,119].map(|x|value(&first.pixels,x,60)),[255,0]);
    query.continue_at(first.next.unwrap());assert_eq!(query.position,[119,60]);
    let both=receive_request(&mut r,query);assert_eq!(both.next,None);
    assert_eq!([5,40,80,119].map(|x|value(&both.pixels,x,if x==5 {5}else{60})),[255,255,0,255]);
}

fn ink_document(extent:[u32;2],ink:impl Fn(u32,u32)->bool)->Document {
    let mut document=paint_document(extent,"Ink on white");
    placement::set_source(&mut document,layer_core::color::source::rgba8_source(extent,|x,y|if ink(x,y) {[0,0,0,255]}else{[255;4]}));
    document
}

#[test]
fn a_fill_dragged_onto_another_color_leaves_areas_beside_it_alone() {
    let extent=[160,120];
    let document=ink_document(extent,|x,y|barrier([24,20,136,100],x,y) || (60..63).contains(&x) && (20..100).contains(&y) || (66..136).contains(&x) && (58..100).contains(&y) || (63..66).contains(&x) && y>58);
    let source=RegionSource::Scene {snapshot:document.snapshot(),scope:layer_core::SceneScope::Raw(target(&document))};
    let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();frame(&mut r,&document,extent);
    let mut query=request(source,rectangle([0,0,1,1]),exact(),0.1);query.enclosure=None;query.position=[40,60];query.fill=Some(Default::default());
    query.trail=Some(layer_render::RegionTrail {segments:vec![[[40.,60.],[90.,60.]]].into(),continued:false,joined:true});
    let mut result=receive_request(&mut r,query.clone());let mut passes=1;
    while let Some(next)=result.next {query.continue_at(next);result=receive_request(&mut r,query.clone());passes+=1;}
    assert_eq!(passes,2);
    assert_eq!([[40,60],[90,60],[100,40]].map(|[x,y]|value(&result.pixels,x,y)),[255,255,0],"the area above the block was never touched");
}

#[test]
fn several_taps_match_each_tap_alone_joined_or_apart() {
    let extent=[320,120];
    let eye=|x:u32,y:u32,at:[i32;2]|(x as i32-at[0]).pow(2)+(y as i32-at[1]).pow(2)<400;
    let eyes=ink_document(extent,|x,y|eye(x,y,[80,60]) || eye(x,y,[232,60]));
    let boxes=ink_document(extent,|x,y|barrier([40,20,120,100],x,y) || barrier([200,20,280,100],x,y) || barrier([41,21,119,99],x,y) || barrier([201,21,279,99],x,y));
    let blank=ink_document(extent,|_,_|false);
    let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    for (name,document,taps) in [("eyes",&eyes,[[75,60],[255,60]]),("thin ink",&boxes,[[42,60],[200,60]]),("one area",&blank,[[75,60],[255,60]])] {
        frame(&mut r,document,extent);
        let source=RegionSource::Scene {snapshot:document.snapshot(),scope:layer_core::SceneScope::Raw(target(document))};
        for fill in [Some(layer_render::RegionFillQuery::default()),None] {
            let mut tap=request(source.clone(),rectangle([0,0,1,1]),exact(),0.1);tap.enclosure=None;tap.fill=fill;
            let alone=taps.map(|position|receive_request(&mut r,RegionRequest {position,..tap.clone()}));
            let seen=|parts:&[&RegionResult]|(0..extent[0]*extent[1]).map(|i|parts.iter().map(|part|value(&part.pixels,i%extent[0],i/extent[0])).max().unwrap()).collect::<Vec<_>>();
            for (order,joined) in [([0,1],true),([1,0],true),([0,1],false),([1,0],false)] {
                let at=order.map(|tap|taps[tap]);
                let mut query=RegionRequest {position:at[0],trail:Some(layer_render::RegionTrail {segments:at.map(|p|[p.map(|v|v as f32);2]).into(),continued:false,joined}),..tap.clone()};
                let first=receive_request(&mut r,query.clone());
                check(&first,&seen(&[&alone[order[0]]]),extent);
                query.continue_at(first.next.unwrap());assert_eq!(query.position,at[1],"{name}");
                let second=receive_request(&mut r,query);assert_eq!(second.next,None,"{name}");
                if joined {check(&second,&seen(&[&alone[0],&alone[1]]),extent);}
                else if name=="one area" {assert_eq!(second.pixels.bounds(),[0;4],"an area already filled is not filled again");}
                else {check(&second,&seen(&[&alone[order[1]]]),extent);}
            }
        }
    }
}

#[test]
fn fill_gap_64_stop_closes_a_gap_that_auto_leaves_open() {
    let extent=[160,120];
    let alpha=(0..extent[0]*extent[1]).map(|i| {let (x,y)=(i%extent[0],i/extent[0]);
        f32::from(barrier([24,20,136,100],x,y) && !(y==20 && (52..108).contains(&x)))}).collect::<Vec<_>>();
    let document=uniform_document(extent,&alpha);let source=RegionSource::Scene {snapshot:document.snapshot(),scope:layer_core::SceneScope::Raw(target(&document))};
    let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();frame(&mut r,&document,extent);
    let mut query=request(source,rectangle([0,0,1,1]),RegionRefinement {close_gaps:true,edges:RegionEdges::Exact,..exact()},0.);
    query.enclosure=None;query.position=[80,60];let auto=receive_request(&mut r,query.clone());
    assert_eq!(auto.pixels.bounds(),[0,0,160,120]);
    query.fill=Some(layer_render::RegionFillQuery {reach:Some(48),..Default::default()});
    let previous=receive_request(&mut r,query.clone());
    assert_eq!((&previous.pixels,&previous.underfill),(&auto.pixels,&auto.underfill));
    query.fill.as_mut().unwrap().reach=Some(64);
    let selected=receive_request(&mut r,query);let masks=selected.gaps.as_ref().unwrap();assert_eq!(masks.active,4);
    score_geometry(&selected.pixels,&[vec![[25.,21.],[135.,21.],[135.,99.],[25.,99.]]],[0,0],&[],"64 px gap stop").unwrap();
}

#[test]
fn fill_gap_requests_match_off_and_auto() {
    let extent=[160,120];
    let expected=[vec![[25.,21.],[135.,21.],[135.,99.],[25.,99.]]];
    let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    for thin in [true,false] {
        let alpha=(0..extent[0]*extent[1]).map(|i| {
            let (x,y)=(i%extent[0],i/extent[0]);
            f32::from(if thin {barrier([24,20,136,100],x,y) && !(y==20 && (76..84).contains(&x))}
                else{!(25..135).contains(&x) || !(21..99).contains(&y)})
        }).collect::<Vec<_>>();
        let document=uniform_document(extent,&alpha);
        let source=RegionSource::Scene {snapshot:document.snapshot(),scope:layer_core::SceneScope::Raw(target(&document))};
        frame(&mut r,&document,extent);
        for edges in [RegionEdges::Exact,RegionEdges::LineMiddle] {
            let mut query=request(source.clone(),rectangle([0,0,1,1]),RegionRefinement {close_gaps:true,edges,..exact()},0.);
            query.enclosure=None;query.position=[80,60];
            let auto=receive_request(&mut r,query.clone());
            let mut off=query.clone();off.refinement.close_gaps=false;
            let off=receive_request(&mut r,off);
            query.fill=Some(Default::default());
            let result=receive_request(&mut r,query.clone());
            assert_eq!((&result.pixels,&result.underfill),(&auto.pixels,&auto.underfill));
            let masks=result.gaps.unwrap();
            assert_eq!((masks.active,masks.line_bounded),(1,thin));
            for reach in [0,16,64] {
                query.fill.as_mut().unwrap().reach=Some(reach);
                let selected=receive_request(&mut r,query.clone());
                let slot=(reach/16) as usize;
                if reach==0 {assert_eq!((&selected.pixels,&selected.underfill),(&off.pixels,&off.underfill));}
                else if reach==16 {assert_eq!((&selected.pixels,&selected.underfill),(&auto.pixels,&auto.underfill));}
                if thin && reach>0 {score_geometry(&selected.pixels,&expected,[0,0],&[],"requested gap stop").unwrap();}
                assert_eq!(selected.gaps.unwrap().active,slot);
            }
            if thin {
                let ids=masks.seals.iter().map(|seal|seal.id).collect::<std::collections::BTreeSet<_>>();
                assert!(!ids.is_empty());
                query.fill.as_mut().unwrap().reach=None;
                query.fill.as_mut().unwrap().excluded_seals=ids.into_iter().collect::<Vec<_>>().into();
                let opened=receive_request(&mut r,query.clone());
                assert_eq!((&opened.pixels,&opened.underfill),(&off.pixels,&off.underfill));
                query.fill=None;
                let restored=receive_request(&mut r,query);
                assert_eq!((&restored.pixels,&restored.underfill),(&auto.pixels,&auto.underfill));
            }
        }
    }
}

#[test]
fn region_cache_overflow_matches_off_for_all_edges_and_warm_requests() {
    let extent = [1280, 1152];
    let expected = [vec![[1061., 129.], [1239., 129.], [1239., 299.], [1061., 299.]]];
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    for dense in [false, true] {
        let alpha = (0..extent[0] * extent[1]).map(|i| {
            let (x, y) = (i % extent[0], i / extent[0]);
            f32::from((barrier([1060, 128, 1240, 300], x, y) && !(y == 128 && (1148..1156).contains(&x)))
                || (dense && x < 1024 && x % 4 < 2 && y % 4 == 0))
        }).collect::<Vec<_>>();
        let document = uniform_document(extent, &alpha);
        let source = RegionSource::Scene { snapshot: document.snapshot(), scope: layer_core::SceneScope::Raw(target(&document)) };
        frame(&mut r, &document, extent);
        r.prepare_regions(Some(&RegionPreparation { source: source.clone(), reference_count: None, paper: None, tolerance: 0., refinement:Default::default(),enclosed: false }));
        submit_settled(&mut r, packet(document.scene(), extent));
        assert!(!r.regions.as_ref().unwrap().background_pending());
        for edges in [RegionEdges::Exact,RegionEdges::LineMiddle,RegionEdges::GrowShrink(2)] {
            let mut off=None;
            for close_gaps in [false,true,true] {
                let mut query = request(source.clone(), rectangle([0, 0, 1, 1]), RegionRefinement { close_gaps,edges,..exact() }, 0.);
                query.enclosure = None;
                query.position = [1150, 210];
                let result = receive_request(&mut r, query);
                assert_eq!((result.request_id, result.placement, result.pixels.extent()), (91, Affine::IDENTITY, extent));
                assert!(!r.regions.as_ref().unwrap().background_pending());
                assert_eq!(value(&result.pixels, 1150, 210), 255);
                assert_eq!(value(&result.pixels, 1270, 400), if close_gaps && !dense {0}else{255});
                let actual=(result.pixels.bounds(),result.pixels.words().to_vec(),
                    result.underfill.as_ref().map(|pixels|(pixels.bounds(),pixels.words().to_vec())));
                if !close_gaps {off=Some(actual);}
                else if dense {assert_eq!(&actual,off.as_ref().unwrap(),"overflow Auto must equal Off for {edges:?}");}
                else if !matches!(edges,RegionEdges::GrowShrink(_)) {
                    score_geometry(&result.pixels, &expected, [0, 0], &[], "sparse contour").unwrap();
                }
            }
        }
        r.prepare_regions(None);
    }
}

#[test]
fn region_cache_paper_deletion_rebuilds_reference_without_resetting_layers() {
    let extent = [64, 64];
    let mut document = Document::new(layer_core::authored::PortableId::random(), extent[0], extent[1],
        layer_core::DocumentNames { paint: "Reference".into(), paper: "Paper".into() });
    placement::set_source(&mut document, layer_core::color::source::rgba8_source(extent, |x, y|
        [0, 0, 0, if barrier([12, 12, 52, 52], x, y) { 255 } else { 0 }]));
    let target = target(&document);
    let mut preparation = RegionPreparation { source: RegionSource::Scene { snapshot: document.snapshot(), scope: layer_core::SceneScope::Raw(target) },
        reference_count: None, paper: document.nearest_paper_binding(document.drawing_content()), tolerance: 0., refinement:Default::default(),enclosed: false };
    assert!(preparation.paper.is_some());
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    frame(&mut r, &document, extent);
    r.set_refine_chunk(Some(1_048_576.));
    r.prepare_regions(Some(&preparation));
    submit_settled(&mut r, packet(document.scene(), extent));
    assert!(!r.regions.as_ref().unwrap().background_pending());
    let paper = document.bottom_paper().unwrap();
    let edit = document.delete_layers_edit(&[paper]).unwrap();
    document.apply(edit).unwrap();
    preparation.source = RegionSource::Scene { snapshot: document.snapshot(), scope: layer_core::SceneScope::Raw(target) };
    preparation.paper = document.nearest_paper_binding(document.drawing_content());
    assert!(preparation.paper.is_none());
    r.prepare_regions(Some(&preparation));
    submit_settled(&mut r, packet(document.scene(), extent));
    let mut query = request(preparation.source, rectangle([0, 0, 1, 1]), exact(), 0.);
    query.enclosure = None;
    query.position = [32, 32];
    check(&receive_request(&mut r, query), &rectangles(extent, &[[13, 13, 51, 51]]), extent);
    assert!(!r.regions.as_ref().unwrap().background_pending());
    r.prepare_regions(None);
}

fn varying_reach_document() -> Document {
    let extent=[304,136];
    let mut document=paint_document(extent,"Different gap reaches");
    placement::set_source(&mut document,layer_core::color::source::rgba8_source(extent,|x,y| {
        let ink=(barrier([24,20,280,112],x,y) && !(y==20 && ((72..80).contains(&x)||(190..230).contains(&x))))
            || x==152 && (20..112).contains(&y);
        if ink {[51,77,102,255]}else{[0;4]}
    }));
    document
}

#[test]
fn fill_drag_with_different_auto_reaches_commits_and_reopens_the_second_seal_in_one_undo() {
    use layer_ui::{UiSession,UiAction,CommandId,Platform};
    use layer_engine::{PenEvent,PenPhase,SampleFlags,ToolKind};
    let extent=[304,136];let mut document=varying_reach_document();
    document.working.occurrence=Some(placement::occurrence_id(&document));
    let reference=target(&document);
    let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();frame(&mut r,&document,extent);
    let source=RegionSource::Scene {snapshot:document.snapshot(),scope:SceneScope::Raw(reference)};
    for (position,active) in [([80,70],1),([220,70],3)] {
        let mut query=request(source.clone(),rectangle([0,0,1,1]),Default::default(),0.);
        query.enclosure=None;query.position=position;query.fill=Some(Default::default());
        assert_eq!(receive_request(&mut r,query).gaps.unwrap().active,active);
    }
    let mut s=UiSession::new(r,document,[1200,900],Platform::Gtk).unwrap();
    s.dispatch(UiAction::Invoke {command:CommandId::Fill}).unwrap();
    s.dispatch(UiAction::SetColor {rgba:[1.,0.,0.,1.]}).unwrap();
    let clock=std::time::Instant::now();
    let settle=|s:&mut UiSession<WgpuRasterizer>|crate::test_support::wait_until("fill must settle",|| {
        let now=clock.elapsed().as_nanos() as u64;
        s.frame(now,now).unwrap();
        crate::test_support::complete(s.renderer_mut());
        if s.paint_ready() && !s.holding_input() && !s.engine().has_pending_input() && s.require_document_idle().is_ok() && !s.engine().raster_backing_pending() && !s.engine().has_pending_document_edits() && s.renderer_mut().next_frame()!=layer_render::FrameDemand::Work {Ok(())} else {Err(())}
    });
    let pen=|s:&mut UiSession<WgpuRasterizer>,sequence,phase,point:[f32;2]| {
        let [a,b,c,d,x,y]=s.camera().document_to_surface();
        s.pen(PenEvent {device_id:1,sequence,timestamp_ns:clock.elapsed().as_nanos() as u64,view_revision:s.camera().revision,
            surface_position:Point {x:a*point[0]+c*point[1]+x,y:b*point[0]+d*point[1]+y},
            pressure:1.,tilt_radians:[0.;2],twist_radians:0.,distance:0.,phase,tool:ToolKind::Pen,flags:SampleFlags::PRIMARY});
    };
    settle(&mut s);
    let before=s.renderer_mut().readback_srgb_rgba8().unwrap();
    pen(&mut s,1,PenPhase::Down,[80.,70.]);
    let now=clock.elapsed().as_nanos() as u64;s.frame(now,now).unwrap();
    pen(&mut s,2,PenPhase::Move,[220.,70.]);pen(&mut s,3,PenPhase::Up,[220.,70.]);settle(&mut s);
    let filled=s.renderer_mut().readback_srgb_rgba8().unwrap();
    let pixel=|bytes:&[u8],x,y|bytes[((y*304+x)*4) as usize..][..4].to_vec();
    for [x,y] in [[80,70],[220,70]] {assert_eq!(pixel(&filled,x,y),[255,0,0,255],"filled {x},{y}");}
    for [x,y] in [[8,70],[152,70],[24,70],[280,70]] {assert_eq!(pixel(&filled,x,y),pixel(&before,x,y));}
    pen(&mut s,4,PenPhase::Down,[210.,20.]);pen(&mut s,5,PenPhase::Up,[210.,20.]);settle(&mut s);
    let reopened=s.renderer_mut().readback_srgb_rgba8().unwrap();
    assert_eq!(pixel(&filled,210,20),[0;4]);
    assert_eq!(pixel(&reopened,210,20),[255,0,0,255]);
    assert_eq!(pixel(&reopened,8,70),pixel(&before,8,70));
    for (index,ink) in before.as_chunks::<4>().0.iter().enumerate().filter(|(_,pixel)|pixel[3]!=0) {
        assert_eq!(&filled[index*4..][..4],ink,"committed ink {index}");
        assert_eq!(&reopened[index*4..][..4],ink,"reopened ink {index}");
    }
    s.dispatch(UiAction::Invoke {command:CommandId::Undo}).unwrap();
    assert!(!s.engine().can_undo());
    settle(&mut s);
    assert_eq!(s.renderer_mut().readback_srgb_rgba8().unwrap(),before);
}

fn open_rings(extent:[u32;2])->Document {
    uniform_document(extent,&(0..extent[0]*extent[1]).map(|i| {
        let (x,y)=((i%extent[0]) as i32,(i/extent[0]) as i32);
        let centre=[x/256*256+128,y/256*256+128];let gap=6+(x/256*7+y/256*5)%5*6;
        let radius=(((x-centre[0]).pow(2)+(y-centre[1]).pow(2)) as f32).sqrt();
        f32::from((96.0..102.0).contains(&radius) && !(y>centre[1] && (x-centre[0]).abs()<gap/2) || (x+2*y)%611<3)
    }).collect::<Vec<_>>())
}

#[test]
fn background_line_chunks_pause_for_a_contact_and_fit_the_frame_grant() {
    let extent=[768,512];
    let document=open_rings(extent);
    let source=RegionSource::Scene {snapshot:document.snapshot(),scope:layer_core::SceneScope::Raw(target(&document))};
    let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    submit_settled(&mut r,packet(document.scene(),extent));
    r.startup=Some(startup::Startup::new(r.compilation.clone()).unwrap());
    r.shader_idle(true,true);
    r.prepare_regions(Some(&RegionPreparation {source,reference_count:None,paper:None,tolerance:0.,refinement:Default::default(),enclosed:false}));
    let frame=r.artwork_frame.clone().unwrap();
    let step=|r:&mut WgpuRasterizer| {
        let mut work=crate::scene::Scene::begin_paced(false,16<<20);
        let mut encoder=crate::submission::CommandEncoder::new(&r.device,&Default::default());
        r.prefetch_regions(&frame,&mut encoder,&mut work).unwrap();
        let passes=encoder.pass_count();
        r.uploads.finish(&encoder);encoder.submit(&r.queue);r.wait_idle().unwrap();
        let [capacity,used]=work.counts();
        assert!(used<=capacity,"a background line chunk planned {used} taps in a {capacity} tap frame grant");
        (passes,used>0)
    };
    let deadline=std::time::Instant::now()+std::time::Duration::from_secs(60);
    let mut charged=0;
    while charged==0 {
        charged+=usize::from(step(&mut r).1);
        assert!(std::time::Instant::now()<deadline,"background line preparation must start");
    }
    r.shader_idle(false,false);
    assert!(r.regions.as_ref().unwrap().background_pending() && r.next_frame()!=layer_render::FrameDemand::Work);
    for _ in 0..4 {assert_eq!(step(&mut r),(0,false),"background region work ran during a contact");}
    r.shader_idle(true,true);
    while r.regions.as_ref().unwrap().background_pending() {
        charged+=usize::from(step(&mut r).1);
        assert!(std::time::Instant::now()<deadline,"background line preparation must finish");
    }
    assert!(charged>2,"background line chunks were charged to {charged} frame grants");
}

#[test]
fn taps_with_lines_built_around_their_region_match_taps_with_lines_built_everywhere() {
    let extent=[2304,1536];
    let document=open_rings(extent);
    let source=RegionSource::Scene {snapshot:document.snapshot(),scope:layer_core::SceneScope::Raw(target(&document))};
    let mut scoped=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut whole=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    for r in [&mut scoped,&mut whole] {frame(r,&document,extent);}
    let mut query=request(source,rectangle([0,0,1,1]),RegionRefinement {close_gaps:true,edges:RegionEdges::LineMiddle,..exact()},0.);
    query.enclosure=None;
    receive_request(&mut whole,RegionRequest {contiguous:false,..query.clone()});
    let blocks=extent.map(|n|n.div_ceil(128) as usize);
    for (id,position) in [[128,128],[1152,640],[2176,1408],[640,1152],[1300,700],[200,1500]].into_iter().enumerate() {
        for (tool,fill) in [("wand",None),("fill",Some(Default::default()))] {
            let query=RegionRequest {request_id:id as u64,position,fill,..query.clone()};
            let expected=receive_request(&mut whole,query.clone());
            let result=receive_request(&mut scoped,query);
            let built=crate::region_requests::tests::built_line_blocks(&scoped);
            assert!(built.is_some_and(|built|built<blocks[0]*blocks[1]),"{position:?} built lines for {built:?} of {} blocks",blocks[0]*blocks[1]);
            let gaps=|result:&layer_render::RegionResult|result.gaps.as_ref().map(|gaps|(gaps.active,gaps.line_bounded,gaps.seals.iter().map(|seal|(seal.id,seal.start,seal.end,seal.bend)).collect::<std::collections::BTreeSet<_>>()));
            assert_eq!((&result.pixels,&result.underfill,gaps(&result)),(&expected.pixels,&expected.underfill,gaps(&expected)),"{tool} at {position:?}");
        }
    }
}

fn patch_photo(extent:[u32;2])->Document {
    let pixels:Vec<u8>=(0..extent[1]).flat_map(|y|(0..extent[0]).flat_map(move |x| {
        let patch=x/256*7+y/256*13;let grain=(x.wrapping_mul(2654435761)^y.wrapping_mul(40503))>>27;
        [patch*37%200+grain,patch*91%200+grain,patch*53%200+grain].map(|channel|channel as u8)
    })).collect();
    let mut png=Vec::new();
    let mut encoder=png::Encoder::new(&mut png,extent[0],extent[1]);
    encoder.set_color(png::ColorType::Rgb);encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header().unwrap().write_image_data(&pixels).unwrap();
    let photo=layer_color::photo::read_photo_detailed_with_cancel(std::io::Cursor::new(png),
        layer_color::photo::DecodeLimits {source_bytes:1<<30,codec_bytes:1<<30,dimension:8192},&std::sync::atomic::AtomicBool::new(false)).unwrap();
    let depth=photo.source.interpretation.depth;
    layer_color::photo_project(photo.source,photo.metadata,"Photo".into(),depth).unwrap()
}

#[test]
fn wand_and_fill_taps_on_a_photo_build_lines_only_around_the_tapped_patch() {
    use layer_ui::{UiSession,UiAction,CommandId,Platform};
    use layer_engine::{PenEvent,PenPhase,SampleFlags,ToolKind};
    use layer_render::FrameDemand;
    let extent=[2560u32,1920];
    let document=patch_photo(extent);
    let r=WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
    let mut s=UiSession::new(r,document,[1200,900],Platform::Gtk).unwrap();
    let clock=std::time::Instant::now();
    let idle=|s:&mut UiSession<WgpuRasterizer>|matches!(s.frame_demand(),FrameDemand::Wait|FrameDemand::WaitUntil(_))
        && matches!(s.renderer_mut().next_frame(),FrameDemand::Wait|FrameDemand::WaitUntil(_));
    let step=|s:&mut UiSession<WgpuRasterizer>| {
        let now=clock.elapsed().as_nanos() as u64;s.frame(now,now).unwrap();crate::test_support::complete(s.renderer_mut());
    };
    let settle=|s:&mut UiSession<WgpuRasterizer>,before:u64|{
        let mut most=Some(0);
        crate::test_support::wait_until("the photo must publish and settle",|| {
            step(s);
            most=most.zip(crate::region_requests::tests::built_line_blocks(s.renderer_mut())).map(|(most,built)|most.max(built));
            if s.engine().document().revision!=before && s.paint_ready() && s.require_document_idle().is_ok() && idle(s) {Ok(())}else{Err(())}
        });
        most
    };
    let pen=|s:&mut UiSession<WgpuRasterizer>,sequence,phase,point:[f32;2]| {
        let [a,b,c,d,x,y]=s.camera().document_to_surface();
        s.pen(PenEvent {device_id:1,sequence,timestamp_ns:clock.elapsed().as_nanos() as u64,view_revision:s.camera().revision,
            surface_position:Point {x:a*point[0]+c*point[1]+x,y:b*point[0]+d*point[1]+y},
            pressure:1.,tilt_radians:[0.;2],twist_radians:0.,distance:0.,phase,tool:ToolKind::Pen,flags:SampleFlags::PRIMARY});
    };
    let revision=s.engine().document().revision;
    s.dispatch(UiAction::Invoke {command:CommandId::AddLayer}).unwrap();
    s.dispatch(UiAction::SetColor {rgba:[1.,0.,0.,1.]}).unwrap();
    settle(&mut s,revision);
    let blocks=extent.map(|n|n.div_ceil(128) as usize);
    for (sequence,(tool,point)) in [(CommandId::AutoSelect,[700.,600.]),(CommandId::Fill,[1850.,1350.])].into_iter().enumerate() {
        if s.engine().document().working.selection.is_some() {s.dispatch(UiAction::Invoke {command:CommandId::Deselect}).unwrap();}
        s.dispatch(UiAction::Invoke {command:tool}).unwrap();
        let revision=s.engine().document().revision;
        for _ in 0..8 {step(&mut s);}
        if sequence==0 {assert_eq!(crate::region_requests::tests::built_line_blocks(s.renderer_mut()),Some(0),"an opaque photo has no open pixels to prepare lines for");}
        pen(&mut s,2*sequence as u64,PenPhase::Down,point);step(&mut s);
        pen(&mut s,2*sequence as u64+1,PenPhase::Up,point);
        let built=settle(&mut s,revision);
        assert!(built.is_some_and(|built|built>0 && built<blocks[0]*blocks[1]/2),"{tool:?} built lines for {built:?} of {} blocks",blocks[0]*blocks[1]);
    }
}

#[test]
fn drawings_opened_after_fill_taps_on_a_photo_finish_their_region_preparation_and_go_idle() {
    use layer_ui::{UiSession,UiAction,CommandId,Platform};
    use layer_engine::{PenEvent,PenPhase,SampleFlags,ToolKind};
    use layer_core::authored::vector::*;
    use layer_render::FrameDemand;
    let clock=std::time::Instant::now();
    let step=|s:&mut UiSession<WgpuRasterizer>| {let now=clock.elapsed().as_nanos() as u64;s.frame(now,now).unwrap();crate::test_support::complete(s.renderer_mut());};
    let idle=|s:&mut UiSession<WgpuRasterizer>|s.paint_ready() && s.require_document_idle().is_ok() && s.renderer_mut().settled()
        && matches!(s.frame_demand(),FrameDemand::Wait|FrameDemand::WaitUntil(_));
    let settle=|s:&mut UiSession<WgpuRasterizer>,label:&str| crate::test_support::wait_until(format!("{label} kept the renderer busy"),
        || if idle(s) {Ok(())} else {step(s);Err(s.renderer_mut().outstanding_terms())});
    let tap=|s:&mut UiSession<WgpuRasterizer>,sequence:u64,point:[f32;2]| for (offset,phase) in [PenPhase::Down,PenPhase::Up].into_iter().enumerate() {
        let [a,b,c,d,x,y]=s.camera().document_to_surface();
        s.pen(PenEvent {device_id:1,sequence:sequence+offset as u64,timestamp_ns:clock.elapsed().as_nanos() as u64,view_revision:s.camera().revision,
            surface_position:Point {x:a*point[0]+c*point[1]+x,y:b*point[0]+d*point[1]+y},
            pressure:1.,tilt_radians:[0.;2],twist_radians:0.,distance:0.,phase,tool:ToolKind::Pen,flags:SampleFlags::PRIMARY});
        step(s);
    };
    let photo=patch_photo([1024,768]);
    let mut first=UiSession::new(WgpuRasterizer::new_native_headless(photo.composition().color).unwrap(),photo,[1200,900],Platform::Gtk).unwrap();
    first.dispatch(UiAction::Invoke {command:CommandId::AddLayer}).unwrap();
    settle(&mut first,"the photo");
    first.dispatch(UiAction::Invoke {command:CommandId::AutoSelect}).unwrap();
    tap(&mut first,0,[300.,300.]);settle(&mut first,"the wand tap");
    first.dispatch(UiAction::Invoke {command:CommandId::Deselect}).unwrap();
    first.dispatch(UiAction::Invoke {command:CommandId::Fill}).unwrap();
    tap(&mut first,2,[700.,500.]);settle(&mut first,"the fill tap");
    let extent=[1024,768];
    let mut filtered=crate::artwork_sample_tests::document_in(extent,layer_core::color::RgbSpace::Srgb,|x,y|[x as f32/256.,y as f32/256.,0.5,1.]);
    let mut blur=layer_core::EffectInstance::new(crate::tests::fixture("gaussian_blur").program());
    blur.set("sigma",layer_core::EffectValue::Number(4.)).unwrap();
    crate::artwork_sample_tests::insert_effect(&mut filtered,blur,0);
    let mut editor=layer_core::Editor::new(Document::from_artwork(layer_core::authored::Artwork::new(extent).unwrap()).unwrap());
    let strokes=(0..40).map(|i| {
        let mut stroke=Stroke::new(Paint::color(layer_core::color::RgbColor::new(Default::default(),[0.1,0.1,0.3,1.]).unwrap()),3.);stroke.cap=Cap::Round;
        let anchors:Vec<_>=[[20.+i as f64*24.,40.],[60.+i as f64*20.,700.]].into_iter().map(Anchor::corner).collect();
        Record::Path(PathItem::new(ItemId(i+1),Arc::new(PathGeometry::new(vec![Subpath::new(&anchors,false)]).unwrap()),Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)]))))
    }).collect();
    let (_,edit)=editor.document().create_vector_layer_edit("Ink",VectorObject::from_records(strokes),None,0).unwrap();
    editor.perform(edit).unwrap();
    for (name,document) in [("a filtered drawing",filtered),("a vector drawing",editor.document().clone())] {
        let mut second=UiSession::new(WgpuRasterizer::new_native_headless(document.composition().color).unwrap(),document,[1200,900],Platform::Gtk).unwrap();
        second.inherit_window_state(&first).unwrap();
        settle(&mut second,name);
    }
}

fn startup_ring_session()->layer_ui::UiSession<WgpuRasterizer> {
    startup_session([1440,1080],|x,y| {
        let radius=(x as f32+0.5-720.).hypot(y as f32+0.5-540.);
        [0,0,0,((3.5-(radius-150.).abs()).clamp(0.,1.)*255.).round() as u8]
    })
}

fn startup_session(extent:[u32;2],pixel:impl Fn(u32,u32)->[u8;4]+Sync)->layer_ui::UiSession<WgpuRasterizer> {
    use layer_ui::{Localizer,UiLanguage,ScreenInfo,UiSession,Platform};
    let mut doc=layer_ui::startup_drawing(Some(ScreenInfo {extent,ppi:None}),&Localizer::new(UiLanguage::English),layer_core::MemoryBudget::process());
    let SourceTarget::Paint(handle)=doc.drawing_content().unwrap() else {unreachable!()};
    let image=layer_core::color::source::rgba8_source(extent,pixel);
    let paint=doc.artwork.paint.get_mut(handle).unwrap();
    paint.domain=image.extent;
    paint.base=Some(layer_core::authored::PaintBase::new(image.into()));
    assert_eq!(doc.composition().size,extent);
    let r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    UiSession::new(r,doc,[1200,900],Platform::Gtk).unwrap()
}

fn settle_ring_session(s:&mut layer_ui::UiSession<WgpuRasterizer>,clock:&std::time::Instant) {
    crate::test_support::wait_until("region tool must settle",|| {
        let now=clock.elapsed().as_nanos() as u64;
        s.frame(now,now).unwrap();
        crate::test_support::complete(s.renderer_mut());
        if s.paint_ready() && !s.holding_input() && !s.engine().has_pending_input() && s.require_document_idle().is_ok() && !s.engine().raster_backing_pending() && !s.engine().has_pending_document_edits() && s.renderer_mut().next_frame()!=layer_render::FrameDemand::Work {Ok(())} else {Err(())}
    });
}

#[test]
fn enclose_fill_all_visible_layers_fills_a_closed_ring_on_paper() {
    use layer_ui::{UiAction,CommandId};
    use layer_engine::{PenEvent,PenPhase,SampleFlags,ToolKind};
    let mut s=startup_ring_session();
    let clock=std::time::Instant::now();
    settle_ring_session(&mut s,&clock);
    let before=s.renderer_mut().readback_srgb_rgba8().unwrap();
    s.dispatch(UiAction::Invoke {command:CommandId::EncloseFill}).unwrap();
    s.dispatch(UiAction::SetColor {rgba:[1.,0.,0.,1.]}).unwrap();
    settle_ring_session(&mut s,&clock);
    for i in 0..=49 {
        let angle=std::f32::consts::TAU*i.min(48) as f32/48.;
        let point=[720.+250.*angle.cos(),540.+250.*angle.sin()];
        let [a,b,c,d,x,y]=s.camera().document_to_surface();
        let now=clock.elapsed().as_nanos() as u64;
        s.pen(PenEvent {device_id:1,sequence:i+1,timestamp_ns:now,view_revision:s.camera().revision,
            surface_position:Point {x:a*point[0]+c*point[1]+x,y:b*point[0]+d*point[1]+y},
            pressure:1.,tilt_radians:[0.;2],twist_radians:0.,distance:0.,
            phase:if i==0 {PenPhase::Down}else if i==49 {PenPhase::Up}else{PenPhase::Move},
            tool:ToolKind::Pen,flags:SampleFlags::PRIMARY});
        s.frame(now,now).unwrap();
    }
    settle_ring_session(&mut s,&clock);
    let filled=s.renderer_mut().readback_srgb_rgba8().unwrap();
    let pixel=|bytes:&[u8],x,y|bytes[((y*1440+x)*4) as usize..][..4].to_vec();
    assert_eq!(pixel(&filled,720,540),[255,0,0,255]);
    assert_eq!(pixel(&filled,920,540),pixel(&before,920,540));
}

#[test]
fn flat_all_areas_all_visible_layers_fills_a_closed_ring_on_paper() {
    use layer_ui::{UiAction,CommandId};
    let mut s=startup_ring_session();
    let clock=std::time::Instant::now();
    settle_ring_session(&mut s,&clock);
    let original=s.engine().document().drawing_content().unwrap();
    s.dispatch(UiAction::Invoke {command:CommandId::Fill}).unwrap();
    s.dispatch(UiAction::Invoke {command:CommandId::SelectionVisible}).unwrap();
    settle_ring_session(&mut s,&clock);
    s.dispatch(UiAction::Invoke {command:CommandId::FlatAllAreas}).unwrap();
    settle_ring_session(&mut s,&clock);
    let doc=s.engine().document();
    let flats=doc.drawing_content().unwrap();
    assert_ne!(flats,original);
    let mut capture=s.engine().backend().snapshot_gpu().capture_scene(doc.snapshot(),SceneScope::Raw(flats),Default::default()).unwrap();
    assert_eq!(capture.read_region([720,540,1,1]).unwrap()[0][3],1.);
    assert_eq!(capture.read_region([920,540,1,1]).unwrap()[0][3],0.);
}

#[test]
fn a_mirrored_fill_looks_like_tapping_each_place_in_turn() {
    use layer_ui::{CommandId,LayerAction,LayerCanvasTool,UiAction};
    use layer_core::RulerKind;
    use layer_engine::{PenEvent,PenPhase,SampleFlags,ToolKind};
    let mix=|a:[f32;4],b:[f32;4],t:f32| {
        let alpha=a[3]+(b[3]-a[3])*t;
        std::array::from_fn(|c|if c==3 {alpha as u8}else if alpha==0. {0}else{((a[c]*a[3]+(b[c]*b[3]-a[c]*a[3])*t)/alpha).round() as u8})
    };
    let step=|radius:f32,at:f32,soft:f32|((radius-at)/soft+0.5).clamp(0.,1.);
    let [eye,paper,white,blue]=[[46.,46.,46.,255.],[0.;4],[250.,250.,250.,255.],[60.,110.,220.,255.]];
    type Shade<'a>=Box<dyn Fn(f32)->[u8;4]+Sync+'a>;
    let pages:[(&str,Shade);6]=[
        ("a crisp eye",Box::new(|d|mix(eye,paper,step(d,40.,1.)))),
        ("a soft eye",Box::new(|d|mix(eye,paper,step(d,34.,8.)))),
        ("a crisp flat",Box::new(|d|mix(eye,white,step(d,40.,1.)))),
        ("a soft flat",Box::new(|d|mix(eye,white,step(d,34.,8.)))),
        ("an outlined flat",Box::new(|d|if d<43. {mix(white,eye,step(d,40.,1.))}else{mix(eye,paper,step(d,46.,1.))})),
        ("a strip between flats",Box::new(|d|if d<26. {mix(eye,blue,step(d,22.,1.))}else if d<36. {mix(blue,white,step(d,30.,1.))}
            else if d<44. {mix(white,eye,step(d,42.,1.))}else{mix(eye,white,step(d,46.,1.))})),
    ];
    let fill=|rows:std::ops::Range<usize>,from:f32,above:bool,mirrored:bool| {
        let mut s=startup_session([480,640],|x,y|if y%106<4 {[200,0,0,255]}else{pages[(y/106).min(5) as usize].1((x as f32+0.5-120.).hypot((y%106) as f32+0.5-55.))});
        let clock=std::time::Instant::now();
        settle_ring_session(&mut s,&clock);
        if mirrored {s.dispatch(UiAction::Layer {action:LayerAction::Tool {tool:LayerCanvasTool::Ruler {kind:RulerKind::Symmetry}}}).unwrap();}
        if above {s.dispatch(UiAction::Invoke {command:CommandId::AddLayer}).unwrap();}
        s.dispatch(UiAction::Invoke {command:CommandId::Fill}).unwrap();
        s.dispatch(UiAction::Invoke {command:CommandId::SelectionVisible}).unwrap();
        s.dispatch(UiAction::SetColor {rgba:[0.9,0.4,0.3,1.]}).unwrap();
        settle_ring_session(&mut s,&clock);
        let before=s.renderer_mut().readback_srgb_rgba8().unwrap();let (mut sequence,mut held)=(0,Vec::new());
        for row in rows.clone() {
            for at in if mirrored {vec![from]}else{vec![from,480.-from]} {
                for phase in [PenPhase::Down,PenPhase::Up] {
                    let [a,b,c,d,x,y]=s.camera().document_to_surface();
                    let now=clock.elapsed().as_nanos() as u64;let down=row as f32*106.+55.;sequence+=1;
                    s.pen(PenEvent {device_id:1,sequence,timestamp_ns:now,view_revision:s.camera().revision,
                        surface_position:Point {x:a*at+c*down+x,y:b*at+d*down+y},
                        pressure:1.,tilt_radians:[0.;2],twist_radians:0.,distance:0.,phase,tool:ToolKind::Pen,flags:SampleFlags::PRIMARY});
                    s.frame(now,now).unwrap();
                    settle_ring_session(&mut s,&clock);
                    held.push(s.renderer_mut().readback_srgb_rgba8().unwrap());
                }
                let [shown,kept]=[held.remove(0),held.remove(0)];
                assert!(shown.iter().zip(&kept).all(|(a,b)|a.abs_diff(*b)<=1),"{} from {at}, layer above {above}: the held fill must look like the one it leaves",pages[row].0);
            }
        }
        let filled=s.renderer_mut().readback_srgb_rgba8().unwrap();
        if mirrored {
            for _ in rows {s.dispatch(UiAction::Invoke {command:CommandId::Undo}).unwrap();settle_ring_session(&mut s,&clock);}
            assert_eq!(s.renderer_mut().readback_srgb_rgba8().unwrap(),before,"each mirrored fill is one step");
        }
        filled
    };
    for (rows,from,above) in [(0..6,120.,false),(4..6,360.,false),(4..5,77.,false),(0..6,360.,true)] {
        let [mirrored,tapped]=[true,false].map(|mirrored|fill(rows.clone(),from,above,mirrored));
        for row in rows {
            let band=(row*106+4)*1920..(row+1)*106*1920;
            let stray=mirrored[band.clone()].chunks(4).zip(tapped[band].chunks(4)).filter(|(a,b)|a.iter().zip(*b).any(|(a,b)|a.abs_diff(*b)>32)).count();
            assert!(stray<=24,"{} from {from}, layer above {above}: {stray} pixels differ from separate taps",pages[row].0);
        }
    }
}

struct RawRegionFixture {
    r: WgpuRasterizer,
    document: Document,
    target: SourceTarget,
    extent: [u32; 2],
    before: Arc<SelectionPixels>,
}

impl RawRegionFixture {
    fn new(document: Document, extent: [u32; 2], view: layer_render::ViewState) -> Self {
        let target = target(&document);
        let r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let before = Self::fresh_selection(&document, target, extent);
        let mut fixture = Self { r, document, target, extent, before };
        fixture.prepare(view);
        fixture
    }

    fn source_for(document: &Document, target: SourceTarget) -> (RegionSource, RegionPreparation) {
        let source = RegionSource::Scene {
            snapshot: document.snapshot(),
            scope: layer_core::SceneScope::Raw(target),
        };
        let prep = RegionPreparation {
            source: source.clone(),
            reference_count: None,
            paper: None,
            tolerance: 0.,
            refinement: Default::default(),
            enclosed: false,
        };
        (source, prep)
    }

    fn query_on(r: &mut WgpuRasterizer, source: RegionSource) -> Arc<SelectionPixels> {
        let mut query = request(source, rectangle([0, 0, 1, 1]), exact(), 0.);
        query.enclosure = None;
        query.position = [40, 128];
        receive_request(r, query).pixels
    }

    fn fresh_selection(document: &Document, target: SourceTarget, extent: [u32; 2]) -> Arc<SelectionPixels> {
        let mut fresh = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        submit_settled(&mut fresh, FramePacket { reset_layers: true, ..packet(document.scene(), extent) });
        let (source, _) = Self::source_for(document, target);
        Self::query_on(&mut fresh, source)
    }

    fn prepare(&mut self, view: layer_render::ViewState) {
        submit_settled(&mut self.r, FramePacket { view, reset_layers: true, ..packet(self.document.scene(), self.extent) });
        let (_, prep) = Self::source_for(&self.document, self.target);
        self.r.prepare_regions(Some(&prep));
        submit_settled(&mut self.r, FramePacket { view, ..packet(self.document.scene(), self.extent) });
        assert!(!self.r.regions.as_ref().unwrap().background_pending());
    }

    fn drain_prewarm_via_frame_demand(&mut self, label: &str) {
        let deadline = std::time::Instant::now() + READBACK_TIMEOUT;
        while self.r.regions.as_ref().unwrap().background_pending() {
            assert_eq!(self.r.frame_demand(), layer_render::FrameDemand::Work, "{label}: frame_demand must wake prewarm");
            submit_ready(&mut self.r, packet(self.document.scene(), self.extent)).unwrap();
            self.r.wait_idle().unwrap();
            assert!(std::time::Instant::now() < deadline, "{label}: prewarm must finish after commit");
        }
    }

    fn verify_after_commit(
        &mut self,
        pub_rev: Option<layer_core::raster::RasterRevision>,
        prewarm_first: bool,
        label: &str,
    ) {
        if let Some(rev) = pub_rev {
            self.document.apply(layer_core::Edit::SetRaster { target: self.target, revision: rev }).unwrap();
        }
        let (updated, prep) = Self::source_for(&self.document, self.target);
        self.r.prepare_regions(Some(&prep));
        submit_ready(&mut self.r, packet(self.document.scene(), self.extent)).unwrap();
        self.r.wait_idle().unwrap();
        if prewarm_first {
            assert!(self.r.regions.as_ref().unwrap().background_pending(), "{label}: SetRaster still needs prewarm frames");
            self.drain_prewarm_via_frame_demand(label);
        }
        let prepared = Self::query_on(&mut self.r, updated);
        let reference = Self::fresh_selection(&self.document, self.target, self.extent);
        assert!(reference != self.before, "{label}: stroke must change the selection (right before={}, after={})", value(&self.before, 200, 128), value(&reference, 200, 128));
        assert!(prepared == reference, "{label}: prepared region cache must match a fresh renderer (right prepared={}, reference={})", value(&prepared, 200, 128), value(&reference, 200, 128));
        if !prewarm_first {
            self.drain_prewarm_via_frame_demand(label);
        }
        self.r.prepare_regions(None);
    }
}

fn assert_multi_frame_stamp_wall_stops_selection_after_set_raster(inline: bool) {
    let extent = [256, 512];
    let mut f = RawRegionFixture::new(paint_document(extent, "wall"), extent, crate::test_support::view(extent));
    let paint_target = f.target;

    f.r.frame_pace.pin_finish_cost(
        crate::frame_pace::FinishKind::StampMerge,
        if inline { 0.001 } else { 1000.0 },
    );
    let wall_dab = |y: f32| Dab {
        center: Point { x: 128., y },
        radii: [12., 12.],
        ..dab([0., 0., 0., 1.])
    };
    let wall_batch = |dabs: &[Dab], start: bool, end: bool| {
        let mut b = batch(paint_target);
        b.stroke_id = layer_core::StrokeId(9);
        b.stroke_start = start;
        b.stroke_end = end;
        b.dab_count = dabs.len() as u32;
        b.damage = b.style.damage(dabs);
        b
    };

    let first: Vec<_> = (0..=33).map(|i| wall_dab(i as f32 * 8.)).collect();
    let first_batch = wall_batch(&first, true, false);
    submit_ready(&mut f.r, FramePacket {
        dabs: &first,
        dab_batches: &[first_batch],
        ..packet(f.document.scene(), extent)
    }).unwrap();
    submit_settled(&mut f.r, packet(f.document.scene(), extent));

    let tail: Vec<_> = (34..=64).map(|i| wall_dab(i as f32 * 8.)).collect();
    let tail_batch = wall_batch(&tail, false, true);
    assert!(tail_batch.damage.min.y >= PAGE_SIZE as f32);
    let pub_rev = layer_core::raster::RasterRevision::pending();
    submit_ready(&mut f.r, FramePacket {
        dabs: &tail,
        dab_batches: &[tail_batch],
        stamp_publication: Some((paint_target, &pub_rev)),
        ..packet(f.document.scene(), extent)
    }).unwrap();
    f.r.wait_idle().unwrap();
    if inline {
        assert!(!f.r.stamp.merge_pending(), "inline case must finish in the pen-up frame");
    } else {
        assert!(f.r.stamp.merge_pending(), "stepped case must defer finish out of the pen-up frame");
        let view = packet(f.document.scene(), extent).view;
        crate::test_support::finish_pending(&mut f.r, view).unwrap();
    }
    pub_rev.wait_data().unwrap();
    f.verify_after_commit(Some(pub_rev), !inline, if inline { "stamp inline" } else { "stamp stepped" });
}

#[test]
fn region_cache_multi_frame_stamp_wall_stops_selection_inline_finish() {
    assert_multi_frame_stamp_wall_stops_selection_after_set_raster(true);
}

#[test]
fn region_cache_multi_frame_stamp_wall_stops_selection_stepped_finish() {
    assert_multi_frame_stamp_wall_stops_selection_after_set_raster(false);
}

#[test]
fn region_cache_zoomed_out_liquify_wall_stops_selection_after_commit() {
    let extent = [256, 512];
    let mut document = paint_document(extent, "liquify wall");
    placement::set_source(&mut document, layer_core::color::source::rgba8_source(extent, |x, y| {
        if (112..144).contains(&x) && !(118..138).contains(&y) { [0, 0, 0, 255] } else { [0; 4] }
    }));
    let fit = layer_render::ViewState {
        width_px: 32,
        height_px: 64,
        document_to_surface: [0.125, 0., 0., 0.125, 0., 0.],
    };
    let mut f = RawRegionFixture::new(document, extent, fit);

    let mut style = preset_style(layer_core::DefaultBrushPreset::LiquifyPush);
    style.liquify = Some(Arc::new(layer_core::liquify::Context::for_source(placement::paint(&f.document), false)));
    let push_dab = |y: f32, dy: f32| {
        let mut d = dab([0.; 4]);
        d.center = Point { x: 128., y };
        d.radii = [36., 36.];
        d.material[3] = 1.;
        d.motion = [0., dy];
        d
    };
    let real = [push_dab(96., 28.), push_dab(110., 28.), push_dab(124., 28.), push_dab(138., 28.)];
    let pred = push_dab(146., 8.);
    let dabs = [real[0], real[1], real[2], real[3], pred];
    let real_damage = real.iter().fold(Rect::EMPTY, |acc, d| acc.union(d.bounds()));
    let mut persistent = crate::test_support::dab_batch(f.target, style.clone(), real_damage);
    persistent.stroke_id = StrokeId(11);
    persistent.dab_count = 4;
    persistent.stroke_end = false;
    let mut preview = crate::test_support::dab_batch(f.target, style.clone(), pred.bounds());
    preview.stroke_id = StrokeId(11);
    preview.kind = DabBatchKind::Preview;
    preview.first_dab = 4;
    preview.dab_count = 1;
    preview.stroke_start = false;
    preview.stroke_end = false;
    submit_ready(&mut f.r, FramePacket {
        view: fit,
        dabs: &dabs,
        dab_batches: &[persistent, preview],
        ..packet(f.document.scene(), extent)
    }).unwrap();
    assert!(f.r.preview_level > 0, "zoomed-out liquify must defer full-resolution reconstruction");
    submit_settled(&mut f.r, FramePacket { view: fit, ..packet(f.document.scene(), extent) });

    let tail_dab = push_dab(384., 1.);
    let mut tail = crate::test_support::dab_batch(f.target, style, tail_dab.bounds());
    tail.stroke_id = StrokeId(11);
    tail.stroke_start = false;
    tail.stroke_end = true;
    assert!(tail.damage.min.y >= PAGE_SIZE as f32);
    let pub_rev = layer_core::raster::RasterRevision::pending();
    *f.document.target_raster_mut(f.target).unwrap() = pub_rev.clone();
    f.document.revision += 1;
    submit_ready(&mut f.r, FramePacket {
        view: fit,
        dabs: &[tail_dab],
        dab_batches: &[tail],
        ..packet(f.document.scene(), extent)
    }).unwrap();
    crate::test_support::finish_pending(&mut f.r, fit).unwrap();
    pub_rev.wait_data().unwrap();
    f.verify_after_commit(None, false, "liquify zoomed out");
}

#[test]
fn region_cache_multi_frame_heal_closes_wall_for_selection_after_commit() {
    let extent = [256, 512];
    let mut document = paint_document(extent, "heal wall");
    placement::set_source(&mut document, layer_core::color::source::rgba8_source(extent, |x, y| {
        if (120..136).contains(&x) && !(118..138).contains(&y) { [0, 0, 0, 255] } else { [0; 4] }
    }));
    let paint_target = target(&document);
    let retouch = layer_core::Retouch { source: layer_core::RetouchSource::Editing, offset: [-80., 0.], ..Default::default() };
    let mut f = RawRegionFixture::new(document, extent, crate::test_support::view(extent));
    f.r.prepare_retouch(Some(&layer_render::RetouchPreparation {
        execution: layer_core::BrushExecution::Heal,
        target: paint_target,
        retouch: retouch.clone(),
        points: Vec::new(),
    }));
    submit_settled(&mut f.r, packet(f.document.scene(), extent));

    let mut style = preset_style(layer_core::DefaultBrushPreset::HealingBrush);
    style.retouch = Some(retouch);
    let heal_dab = |x: f32, y: f32| {
        let mut d = dab([1.; 4]);
        d.center = Point { x, y };
        d.radii = [16., 16.];
        d.previous = [16., 16., 1., 0.];
        d.contact = [1., 0., 0., 0.];
        d.previous_contact = [1., 0., 0., 0.];
        d
    };
    let first_dab = heal_dab(128., 128.);
    let mut first = crate::test_support::dab_batch(paint_target, style.clone(), first_dab.bounds());
    first.stroke_id = StrokeId(12);
    first.stroke_end = false;
    submit_ready(&mut f.r, FramePacket {
        dabs: &[first_dab],
        dab_batches: &[first],
        ..packet(f.document.scene(), extent)
    }).unwrap();
    submit_settled(&mut f.r, packet(f.document.scene(), extent));

    let tail_dab = heal_dab(200., 384.);
    let mut tail = crate::test_support::dab_batch(paint_target, style, tail_dab.bounds());
    tail.stroke_id = StrokeId(12);
    tail.stroke_start = false;
    tail.stroke_end = true;
    assert!(tail.damage.min.y >= PAGE_SIZE as f32);
    let pub_rev = layer_core::raster::RasterRevision::pending();
    *f.document.target_raster_mut(paint_target).unwrap() = pub_rev.clone();
    f.document.revision += 1;
    submit_ready(&mut f.r, FramePacket {
        dabs: &[tail_dab],
        dab_batches: &[tail],
        ..packet(f.document.scene(), extent)
    }).unwrap();
    let view = packet(f.document.scene(), extent).view;
    let deadline = std::time::Instant::now() + READBACK_TIMEOUT;
    while f.r.has_pending_submission() {
        f.r.poll_pending(view).unwrap();
        f.r.wait_idle().unwrap();
        assert!(std::time::Instant::now() < deadline, "cooperative heal must settle");
    }
    pub_rev.wait_data().unwrap();
    f.verify_after_commit(None, false, "multi-frame heal");
}

#[test]
fn region_cache_reference_transform_preview_cancel_restores_wand_wall() {
    use layer_ui::{CommandId, LayerAction, LayerCanvasTool, UiAction};
    use layer_engine::{PenEvent, PenPhase, SampleFlags, ToolKind};
    let extent = [1536, 256];
    let mut s = startup_session(extent, |x, _| {
        if (1144..1160).contains(&x) { [0, 0, 0, 255] } else { [0; 4] }
    });
    let clock = std::time::Instant::now();
    settle_ring_session(&mut s, &clock);

    s.dispatch(UiAction::Layer { action: LayerAction::ReferenceSelection }).unwrap();
    s.dispatch(UiAction::Invoke { command: CommandId::ScaleRotate }).unwrap();
    crate::test_support::wait_until("transform must open", || {
        let now = clock.elapsed().as_nanos() as u64;
        s.frame(now, now).unwrap();
        crate::test_support::complete(s.renderer_mut());
        if s.state().layer_tools.tool == LayerCanvasTool::Transform { Ok(()) } else { Err(()) }
    });
    assert!(s.renderer_mut().regions.as_ref().unwrap().background_pending());
    s.dispatch(UiAction::SetToolSetting { id: "transform_x".into(), value: 1312.0 }).unwrap();
    assert!(s.engine().transform_preview().is_some());
    let now = clock.elapsed().as_nanos() as u64;
    s.frame(now, now).unwrap();
    crate::test_support::complete(s.renderer_mut());
    crate::test_support::wait_until("open transform must settle", || {
        if s.renderer_mut().next_frame() != layer_render::FrameDemand::Work { return Ok(()); }
        let now = clock.elapsed().as_nanos() as u64;
        s.frame(now, now).unwrap();
        crate::test_support::complete(s.renderer_mut());
        Err(())
    });

    s.dispatch(UiAction::Invoke { command: CommandId::CancelTransform }).unwrap();
    assert!(s.engine().transform_preview().is_none());
    settle_ring_session(&mut s, &clock);
    assert!(!s.renderer_mut().regions.as_ref().unwrap().background_pending());

    s.dispatch(UiAction::Invoke { command: CommandId::AutoSelect }).unwrap();
    for (sequence, phase) in [PenPhase::Down, PenPhase::Up].into_iter().enumerate() {
        let [a, b, c, d, x, y] = s.camera().document_to_surface();
        let now = clock.elapsed().as_nanos() as u64;
        s.pen(PenEvent {
            device_id: 1,
            sequence: sequence as u64 + 1,
            timestamp_ns: now,
            view_revision: s.camera().revision,
            surface_position: Point { x: a * 1060. + c * 128. + x, y: b * 1060. + d * 128. + y },
            pressure: 1.,
            tilt_radians: [0.; 2],
            twist_radians: 0.,
            distance: 0.,
            phase,
            tool: ToolKind::Pen,
            flags: SampleFlags::PRIMARY,
        });
        s.frame(now, now).unwrap();
        crate::test_support::complete(s.renderer_mut());
    }
    settle_ring_session(&mut s, &clock);

    let selection = s.engine().document().working.selection.as_ref().expect("wand tap selects");
    let layer_core::SelectionShape::Pixels(pixels) = &selection.shape else {
        panic!("expected pixel selection from wand tap");
    };
    assert_eq!(value(pixels, 1060, 128), 255);
    assert_eq!(value(pixels, 1220, 128), 0);
}

fn moved_transform(dx: f32) -> layer_core::ImageTransform {
    layer_core::ImageTransform {
        placement: layer_core::LayerPlacement::from_affine(Affine::translation(Point { x: dx, y: 0. })),
        ..Default::default()
    }
}

fn reference_wall(
    extent: [u32; 2],
    xs: std::ops::Range<u32>,
    name: &str,
) -> (Document, layer_core::authored::OccurrenceHandle, SourceTarget) {
    let mut doc = paint_document(extent, name);
    placement::set_source(&mut doc, layer_core::color::source::rgba8_source(extent, |x, _| {
        if xs.contains(&x) { [0, 0, 0, 255] } else { [0; 4] }
    }));
    let leaf = placement::occurrence_id(&doc);
    let paint_target = target(&doc);
    (doc, leaf, paint_target)
}

fn reference_preparation(
    doc: &Document,
    leaf: layer_core::authored::OccurrenceHandle,
) -> (RegionSource, RegionPreparation) {
    let source = RegionSource::reference(doc.snapshot(), leaf).unwrap();
    let prep = RegionPreparation {
        source: source.clone(),
        reference_count: Some(1),
        paper: None,
        tolerance: 0.,
        refinement: Default::default(),
        enclosed: false,
    };
    (source, prep)
}

fn reference_tap(r: &mut WgpuRasterizer, source: RegionSource, position: [u32; 2]) -> Arc<SelectionPixels> {
    let mut query = request(source, rectangle([0, 0, 1, 1]), exact(), 0.);
    query.enclosure = None;
    query.reference_count = Some(1);
    query.position = position;
    receive_request(r, query).pixels
}

fn fit_view(extent: [u32; 2]) -> layer_render::ViewState {
    layer_render::ViewState {
        width_px: extent[0] / 8,
        height_px: extent[1] / 8,
        document_to_surface: [0.125, 0., 0., 0.125, 0., 0.],
    }
}

#[test]
fn region_cache_transform_preview_zoomed_cancel_restores_wall() {
    let extent = [512, 256];
    let (doc, leaf, paint_target) = reference_wall(extent, 120..136, "zoomed cancel");
    let fit = fit_view(extent);
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    submit_settled(&mut r, FramePacket { view: fit, reset_layers: true, ..packet(doc.scene(), extent) });
    let (source, prep) = reference_preparation(&doc, leaf);
    r.prepare_regions(Some(&prep));
    let preview = layer_render::TransformPreview::single(1, false, paint_target, None, moved_transform(160.));
    r.set_transform_preview(Some(&preview)).unwrap();
    submit_settled(&mut r, FramePacket { view: fit, ..packet(doc.scene(), extent) });

    r.set_transform_preview(None).unwrap();
    submit_settled(&mut r, FramePacket { view: fit, ..packet(doc.scene(), extent) });

    let prepared = reference_tap(&mut r, source, [40, 128]);
    assert_eq!(value(&prepared, 40, 128), 255);
    assert_eq!(value(&prepared, 200, 128), 0);
    r.prepare_regions(None);
}

#[test]
fn region_cache_transform_preview_moved_apply_clears_previous_position() {
    let extent = [512, 256];
    let (mut doc, leaf, paint_target) = reference_wall(extent, 80..96, "moved apply");
    let view = crate::test_support::view(extent);
    let selection = rectangle([64, 0, 112, 256]);
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    submit_settled(&mut r, FramePacket { view, reset_layers: true, ..packet(doc.scene(), extent) });
    let (_, prep) = reference_preparation(&doc, leaf);
    r.prepare_regions(Some(&prep));

    let pos_a = layer_render::TransformPreview::single(2, false, paint_target, Some(selection.clone()), moved_transform(260.));
    r.set_transform_preview(Some(&pos_a)).unwrap();
    submit_settled(&mut r, FramePacket { view, ..packet(doc.scene(), extent) });

    let pos_b = layer_render::TransformPreview::single(2, false, paint_target, Some(selection.clone()), moved_transform(32.));
    r.set_transform_preview(Some(&pos_b)).unwrap();
    submit_ready(&mut r, FramePacket { view, ..packet(doc.scene(), extent) }).unwrap();
    r.wait_idle().unwrap();

    let mut coverage = layer_core::CoverageSnapshot::reveal_all(doc.artwork.coverage.next_handle(), extent, [0; 2]);
    coverage.source.default_coverage = 0.;
    coverage.selection = Some(selection);
    let op = layer_core::RasterOperation {
        placement: Affine::IDENTITY,
        coverage,
        kind: layer_core::RasterOperationKind::Transform(moved_transform(32.)),
    };
    let SourceTarget::Paint(handle) = paint_target else { unreachable!() };
    let mut source_data = doc.artwork.paint.get(handle).unwrap().clone();
    let pub_rev = layer_core::raster::RasterRevision::pending();
    source_data.raster = pub_rev.clone();
    let mut ops = source_data.operations.to_vec();
    let op_index = ops.len() as u32;
    ops.push(op.clone());
    source_data.operations = ops.into();
    doc.apply(layer_core::Edit::Paint(
        layer_core::authored::RecordChange::replace(&doc.artwork.paint, handle, Some(source_data)).unwrap(),
    )).unwrap();
    r.set_transform_preview(None).unwrap();
    let mut op_batch = batch(paint_target);
    op_batch.kind = DabBatchKind::RasterOperation(op_index);
    op_batch.dab_count = 0;
    op_batch.damage = op.bounds(extent);
    crate::test_support::submit_committed(&mut r, FramePacket {
        view,
        dab_batches: &[op_batch],
        ..packet(doc.scene(), extent)
    }).unwrap();
    pub_rev.wait_data().unwrap();

    let (updated_source, updated_prep) = reference_preparation(&doc, leaf);
    r.prepare_regions(Some(&updated_prep));
    submit_settled(&mut r, FramePacket { view, ..packet(doc.scene(), extent) });

    let prepared = reference_tap(&mut r, updated_source.clone(), [200, 128]);
    let mut fresh = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    submit_settled(&mut fresh, FramePacket { view, reset_layers: true, ..packet(doc.scene(), extent) });
    let reference = reference_tap(&mut fresh, updated_source, [200, 128]);
    assert_eq!(value(&reference, 450, 128), 255);
    assert_eq!(value(&prepared, 450, 128), 255);
    assert!(prepared == reference);
    r.prepare_regions(None);
}

#[test]
fn region_cache_transform_drag_does_no_preparation_work() {
    let extent = [512, 256];
    let (doc, leaf, paint_target) = reference_wall(extent, 120..136, "drag preparation");
    let fit = fit_view(extent);
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    submit_settled(&mut r, FramePacket { view: fit, reset_layers: true, ..packet(doc.scene(), extent) });
    let (_, prep) = reference_preparation(&doc, leaf);
    r.prepare_regions(Some(&prep));
    crate::test_support::wait_until("region shaders must compile", || {
        if r.compilation.is_idle() { Ok(()) } else { Err(()) }
    });
    let committed_before = r.regions.as_ref().unwrap().raw.committed();

    for step in 1..=5 {
        let drag = layer_render::TransformPreview::single(1, true, paint_target, None, moved_transform(16. * step as f32));
        r.set_transform_preview(Some(&drag)).unwrap();
        submit_ready(&mut r, FramePacket { view: fit, ..packet(doc.scene(), extent) }).unwrap();
        r.wait_idle().unwrap();
        assert_eq!(r.regions.as_ref().unwrap().raw.committed(), committed_before);
        assert!(r.regions.as_ref().unwrap().background_pending());
    }
    submit_settled(&mut r, FramePacket { view: fit, ..packet(doc.scene(), extent) });
    assert_eq!(r.regions.as_ref().unwrap().raw.committed(), committed_before);
    assert!(r.regions.as_ref().unwrap().background_pending());

    r.set_transform_preview(None).unwrap();
    assert_eq!(r.next_frame(), layer_render::FrameDemand::Work);
    submit_settled(&mut r, FramePacket { view: fit, ..packet(doc.scene(), extent) });
    assert!(!r.regions.as_ref().unwrap().background_pending());
    assert!(r.regions.as_ref().unwrap().raw.committed() > committed_before);
    r.prepare_regions(None);
}
