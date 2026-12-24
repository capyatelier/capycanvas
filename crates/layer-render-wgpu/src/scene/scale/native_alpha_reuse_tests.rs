use super::*;
use layer_core::{EffectInstance, EffectValue};

fn prediction_color(r:&WgpuRasterizer,target:SourceTarget,coordinate:[u32;2])->crate::resident::Read<'_,crate::PageSurface> {
    let wanted=r.preview_version(target,RasterPlane::Color,coordinate,scene::PreviewStage::Final).unwrap();
    r.preview_page(target, coordinate).unwrap().active().read(wanted.version(),None).expect("declared prediction must have been submitted")
}

fn attach_filter(doc: &mut Document, name: &str) -> OccurrenceHandle {
    let filter = effect_occurrence(doc, EffectInstance::new(crate::tests::fixture(name).program()), name);
    if name == "threshold" {
        set_effect_value(doc, filter, "colors", EffectValue::Choice(1));
        set_effect_value(doc, filter, "transparency", EffectValue::Choice(1));
        set_effect_value(doc, filter, "alpha_threshold", EffectValue::Number(37.));
    }
    doc.artwork.occurrences.get_mut(filter).unwrap().attachment = Attachment::Effect;
    insert_occurrence(doc, filter, 0);
    filter
}

fn native_pixels(doc: &Document, view: layer_render::ViewState) -> Vec<[f32; 4]> {
    let mut exact = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    exact.test.reference = true;
    submit_published(&mut exact, FramePacket { view, blend_space: doc.composition().blend, ..packet(doc.scene(), doc.composition().size) });
    pixels(&exact, crate::test_support::document_texture(&exact))
}

fn committed_color(r: &WgpuRasterizer, target: SourceTarget, coordinate: [u32; 2]) -> (layer_core::raster::ContentStamp, Vec<[u32; 4]>) {
    let page = r.paint_layers.iter().find(|layer| layer.id == target).unwrap().pages.iter().find(|page| page.coordinate == coordinate).unwrap();
    let read = r.read_color_page(target, page, false, None).unwrap();
    (read.input().version().identity(), pixels(r, &read.value().texture).into_iter().map(|pixel| pixel.map(f32::to_bits)).collect())
}

fn assert_pixels_equal(actual: &[[f32; 4]], expected: &[[f32; 4]], width: u32, context: impl std::fmt::Debug) {
    assert_eq!(actual.len(), expected.len(), "{context:?} pixel count");
    let mut changed = 0;
    let mut first = None;
    for (index, (a, b)) in actual.iter().zip(expected).enumerate() {
        if a != b { changed += 1; first.get_or_insert([index as u32 % width, index as u32 / width]); }
    }
    assert_eq!(changed, 0, "{context:?}: first differing coordinate={first:?}");
}

#[test]
fn native_alpha_reuse_preserves_noops_and_forced_authored_changes() {
    let extent = [517, 259];
    for name in ["brightness_to_opacity", "threshold"] { for level in [0, 2] {
        let mut doc = document_at(extent);
        paint_mut(&mut doc, 0).base = (Some(rgba8_source(extent, |_, _| [0, 0, 0, 255]))).map(|source|layer_core::authored::PaintBase::new(source.into()));
        let target = source_at(&doc, 0);
        let owner = doc.scene().order()[0];
        let filter = attach_filter(&mut doc, name);
        let mut view = crate::test_support::view(extent);
        let scale = 1. / (1 << level) as f32;
        view.document_to_surface = [scale, 0., 0., scale, 0., 0.];
        let mut cached = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut rebuilt = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let frame = FramePacket { view, composite_all: false, ..packet(doc.scene(), extent) };
        for r in [&mut cached, &mut rebuilt] { submit_published(r, frame); }
        let initial = display_pixels(&cached);
        for (step, color) in [[0., 0., 0., 1.], [1., 1., 1., 0.], [1., 1., 1., 1.]].into_iter().enumerate() {
            let mut dab = crate::tests::test_dab([255.5, 127.5], color, 0.8);
            dab.radii = [13.25, 11.75];
            let batch = dab_batch(target, crate::layer_tests::preset_style(DefaultBrushPreset::GPen), dab.bounds());
            let contact = FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), ..frame };
            crate::test_support::submit_ready(&mut cached, contact).unwrap();
            crate::test_support::submit_ready(&mut rebuilt, FramePacket { composite_all: true, ..contact }).unwrap();
            let actual = display_pixels(&cached);
            assert!(actual == display_pixels(&rebuilt), "{name} level {level} contact {step}");
            if step < 2 { assert!(actual == initial, "{name} must preserve an unchanged native store"); }
            else { assert!(actual != initial, "{name} must publish changed native pixels"); }
        }
        cached = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        submit_published(&mut cached, frame); cached.wait_idle().unwrap(); crate::test_support::submit_ready(&mut cached, frame).unwrap();
        for state in 0..5 {
            match state {
                0 => paint_mut(&mut doc, 1).base = (Some(rgba8_source(extent, |x, y| {
                    let gray = if (x / 3 + y / 2) % 2 == 0 { 126 } else { 130 };
                    [gray, gray, gray, if (x / 13 + y / 7) % 2 == 0 { 37 } else { 193 }]
                }))).map(|source|layer_core::authored::PaintBase::new(source.into())),
                1 => doc.artwork.occurrences.get_mut(owner).unwrap().opacity = 0.43,
                2 => { coverage_mask(&mut doc, filter, [7, -3], Some(layer_core::Selection::polygon(vec![
                    layer_core::Point { x: 11., y: 23. }, layer_core::Point { x: 414., y: 23. },
                    layer_core::Point { x: 414., y: 204. }, layer_core::Point { x: 11., y: 204. },
                ]).unwrap())); },
                3 => doc.artwork.occurrences.get_mut(filter).unwrap().mask.as_mut().unwrap().inverted = true,
                4 => composition_mut(&mut doc).blend = layer_core::BlendSpace::Linear,
                _ => unreachable!(),
            }
            let changed = FramePacket { view, composite_all: false, blend_space: doc.composition().blend, ..packet(doc.scene(), extent) };
            submit_published(&mut cached, changed);
            assert_settled(&mut cached, changed, &native_pixels(&doc, view));
        }
    }}
}

#[test]
fn compact_contribution_omits_unused_paint_and_matches_bound_source() {
    let extent=[517,259];
    for preset in [DefaultBrushPreset::GPen,DefaultBrushPreset::Pencil,DefaultBrushPreset::PastelBlock,DefaultBrushPreset::Crayon] {
    for name in ["brightness_to_opacity","threshold"] {for blend in layer_core::BlendSpace::ALL {
        let mut doc=document_at(extent);
        composition_mut(&mut doc).blend=blend;
        paint_mut(&mut doc,0).base = (Some(rgba8_source(extent,|x,y|[(x%251) as u8,(y%239) as u8,173,211]))).map(|source|layer_core::authored::PaintBase::new(source.into()));
        let target=source_at(&doc,0);
        attach_filter(&mut doc,name);
        let mut frame=packet(doc.scene(),extent);
        frame.composite_all=false;frame.blend_space=blend;
        let scale=if preset==DefaultBrushPreset::GPen {0.25}else{1.};
        frame.view.document_to_surface=[scale,0.,0.,scale,0.,0.];
        let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        crate::test_support::submit_ready(&mut r, frame).unwrap();
        let mut dab=crate::tests::test_dab([125.5,126.5],[0.031,0.13,0.29,0.63],0.8);
        dab.radii=[13.25,11.75];
        let style=crate::layer_tests::preset_style(preset);
        if let Some(dry)=style.contact.and_then(|c|c.dry) {
            let relief=dry.pose(0.5).relief;
            dab.previous=[dab.radii[0],dab.radii[1],1.,0.];
            dab.motion=[4.,1.];
            dab.contact=[0.7,relief[0],relief[1],relief[2]];
            dab.previous_contact=dab.contact;
        }
        let mut persistent=dab_batch(target,style,dab.bounds());
        persistent.style.blend_space=blend;persistent.stroke_end=false;
        crate::test_support::submit_ready(&mut r, FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&persistent),..frame}).unwrap();
        dab.center=layer_core::Point {x:129.5,y:127.5};
        let mut preview=persistent.clone();preview.kind=DabBatchKind::Preview;preview.stroke_start=false;preview.damage=dab.bounds();
        crate::test_support::submit_ready(&mut r, FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&preview),..frame}).unwrap();
        r.wait_idle().unwrap();
        assert!(r.compact_preview_contribution(&preview),"{name} {blend:?} must exercise actual contribution execution");
        if preset!=DefaultBrushPreset::GPen {assert_eq!(r.preview_level,0);assert!(!r.preview_requires_base);}
        let intent=r.raster_intent(target,RasterPlane::Color,[0,0]).unwrap();
        let coverage=r.paint_layers.iter().find(|layer|layer.id==target).unwrap().coverage_pages.iter().find(|page|page.coordinate==[0,0]).map(|page| {
            let state=page.state.as_ref().filter(|state|state.matches(persistent.stroke_id,&intent)).expect("committed contact coverage must match its stroke and selection");
            page.active().read(&state.version,None).unwrap()
        });
        let key=( [r.dab_buffer.clone(),r.material_records.binding().buffer.clone()],
            std::array::from_fn(|i|if i==9 {coverage.as_ref().map_or(&r.empty_scalar_view,|read|&read.value().view).clone()}else {r.empty_view.clone()}) );
        prediction_color(&r,target,[0,0]).value().material.input.get(key,|_|panic!("{preset:?} {name} {blend:?}: actual contribution must bind empty paint"));
        let actual=crate::layer_tests::page_bytes(&r,&prediction_color(&r,target,[0,0]).value().texture);
        let mut reference=resident::Resident::unwritten(create_page_surface(&r.device,&r.float_texture_layout,&r.sampler,[PAGE_SIZE>>r.preview_level;2],r.device.working_format(),"bound paint contribution oracle",&r.raster_tiers.paint));
        let mut encoder=crate::submission::CommandEncoder::new(&r.device,&Default::default());
        let receipt=encoder.submission();let write=reference.initialize(&receipt).unwrap();
        let output=crate::test_support::dry_output(&r,&write);
        let reference_version=layer_core::raster::ContentName::fresh();
        let display=r.dry_display_gathers(&preview).then_some(0);
        if display.is_some() && r.dry_display_inputs.is_empty() {
            let inputs=crate::dry_material::DisplayInputs::new(&r.device);r.dry_display_inputs.push(inputs);
        }
        r.preview_contribution=false;
        r.brush_inputs=Some(r.prepare_brush_inputs(&std::collections::BTreeSet::from([target]),None).unwrap());
        let intent=r.raster_intent(target,RasterPlane::Color,[0,0]).unwrap();
        let sources=r.material_source_binding(&preview,0,[0,0],BrushEncodingTarget::Persistent,&intent,display,&mut encoder).unwrap();
        r.preview_contribution=true;
        let held=&write.value().material;
        let (source,display)=held.inputs(sources,|key|create_material_inputs(&r.device,&r.material_layout,r.material_records.binding().size,key));
        let display=display.map(|inputs|crate::dry_material::DisplayJob {gather:r.dry_display_inputs[0].gather(&r.device,&r.style_buffer,r.pipelines.dry_material.in_place(),r.pipelines.dry_material.gather_layout(),&write,held),inputs});
        let reference_output=write.encoded(reference_version);
        r.encode_dry_material_jobs(&mut encoder,0,&preview,&[crate::dry_material::Job {output,source,display,coordinate:[0,0],coverage:false,
                record_offset: 0,
                dabs: 0..preview.dab_count,
                dirty: PixelRect::full([PAGE_SIZE; 2]),
            }],
        );
        let actual_receipt=encoder.submission();reference_output.publish(&actual_receipt);
        r.uploads.finish(&encoder);r.last_submission=encoder.submit(&r.queue);r.wait_idle().unwrap();
        assert_eq!(actual,crate::layer_tests::page_bytes(&r,&reference.read(reference_version,None).unwrap().value().texture),"{name} {blend:?}: omitted original must preserve every prediction bit");
        if preset==DefaultBrushPreset::GPen {for (level,contribution,preset) in [(1,false,DefaultBrushPreset::GPen),(0,true,DefaultBrushPreset::GPen),(1,true,DefaultBrushPreset::CloneStamp)] {
            r.preview_level=level;r.preview_contribution=contribution;
            let mut fallback=preview.clone();fallback.style=crate::layer_tests::preset_style(preset);fallback.style.blend_space=blend;
            assert!(!r.compact_preview_contribution(&fallback));
            let mut encoder=crate::submission::CommandEncoder::new(&r.device,&Default::default());
            r.brush_inputs=Some(r.prepare_brush_inputs(&std::collections::BTreeSet::from([target]),None).unwrap());
            let intent=r.raster_intent(target,RasterPlane::Color,[0,0]).unwrap();
            let sources=r.material_source_binding(&fallback,0,[0,0],BrushEncodingTarget::Persistent,&intent,None,&mut encoder).unwrap();
            let receipt=encoder.submission();let intent=r.raster_intent(target,RasterPlane::Color,[0,0]).unwrap();
            let color=r.read_layer_color(target,[0,0],intent.version(),Some(&receipt)).unwrap();
            let layer=r.paint_layers.iter().find(|layer|layer.id==target).unwrap();
            let page=layer.coverage_pages.iter().find(|page|page.coordinate==[0,0]).unwrap();
            let state=page.state.as_ref().filter(|state|state.matches(persistent.stroke_id,&intent)).unwrap();
            let coverage=page.active().read(&state.version,Some(&receipt)).unwrap();
            let key=([r.dab_buffer.clone(),r.material_records.binding().buffer.clone()],std::array::from_fn(|i|match i {4=>color.value().view.clone(),9=>coverage.value().view.clone(),_=>r.empty_view.clone()}));
            assert!(sources.key==key,"{name} {blend:?}: fallback {level} {contribution} {preset:?} must retain paint and coverage");
            r.uploads.finish(&encoder);encoder.submit(&r.queue);r.wait_idle().unwrap();
        }}
    }}}
}

#[test]
fn stroke_frames_capture_no_exact_unit_admitted_before_the_stroke_and_keep_the_reduced_preview() {
    let extent=[517,259];
    let mut doc=document_at(extent);
    paint_mut(&mut doc,0).base = (Some(rgba8_source(extent,|x,y|[(x%251) as u8,(y%239) as u8,173,211]))).map(|source|layer_core::authored::PaintBase::new(source.into()));
    let target=source_at(&doc,0);
    attach_filter(&mut doc,"threshold");
    let mut frame=packet(doc.scene(),extent);
    frame.composite_all=false;
    frame.view.document_to_surface=[0.25,0.,0.,0.25,0.,0.];
    let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    crate::test_support::submit_ready(&mut r,frame).unwrap();
    let in_flight=|r:&WgpuRasterizer|r.scale_display.as_ref().unwrap().streamed_interests(frame.view).map(|interest|interest.key).collect::<Vec<_>>();
    let admitted=in_flight(&r);
    assert!(!admitted.is_empty(),"the cold open leaves exact units in flight");
    let captured=|r:&WgpuRasterizer|r.scale_display.as_ref().unwrap().pages.lock().unwrap().retained_pages().into_iter()
        .filter(|page|admitted.contains(&page.key) && !page.exact.regions(page.key.plan().bounds).is_empty()).count();
    let mut dab=crate::tests::test_dab([125.5,126.5],[0.031,0.13,0.29,0.63],0.8);
    dab.radii=[13.25,11.75];
    let mut persistent=dab_batch(target,crate::layer_tests::preset_style(DefaultBrushPreset::GPen),dab.bounds());
    persistent.style.blend_space=frame.blend_space;persistent.stroke_end=false;
    let preview=DabBatch {kind:DabBatchKind::Preview,stroke_start:false,..persistent.clone()};
    for batch in [&persistent,&preview] {
        crate::test_support::submit_ready(&mut r,FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(batch),..frame}).unwrap();
        assert_eq!(captured(&r),0,"{:?} frames capture no exact unit admitted before the stroke",batch.kind);
        assert!(in_flight(&r).iter().all(|key|admitted.contains(key)),"{:?} frames admit no exact unit",batch.kind);
    }
    assert!(r.preview_level>0 && r.compact_preview_contribution(&preview),"the stroke keeps its reduced preview contribution");
}

#[test]
fn native_alpha_reuse_admits_warm_pages_beside_cold_output_pages() {
    let extent=[517,259];
    for name in ["brightness_to_opacity","threshold"] {
        let mut doc=document_at(extent);
        let target=source_at(&doc,0);
        attach_filter(&mut doc,name);
        let mut frame=packet(doc.scene(),extent);
        frame.composite_all=false;
        frame.view.document_to_surface=[0.25,0.,0.,0.25,0.,0.];
        let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        crate::test_support::submit_settled(&mut r, frame);
        let mut dab=crate::tests::test_dab([258.5,129.5],[0.,0.,0.,0.],1.);
        dab.radii=[260.,131.];
        let batch=dab_batch(target,crate::tests::unfed_erase_style(),dab.bounds());
        for _ in 0..2 {
            crate::test_support::submit_settled(&mut r, FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),..frame});
        }
        let flags=r.changed_cells.as_ref().unwrap().reusable(target,[0,0]).unwrap();
        let bytes=pollster::block_on(crate::local_tone::read_buffer_async(&r.device,&r.queue,flags)).unwrap();
        assert!(bytes[16..].as_chunks::<4>().0.iter().all(|v|u32::from_le_bytes(*v)==0));
        let mut cache=r.scale_display.take().unwrap();
        assert_eq!(cache.plan.level,2);
        assert!(cache.evaluation==Evaluation::Display);
        cache.pixels=Default::default();
        reset_page_store(&mut cache);
        let key=cache.page_key(cache.graph.root.clone().unwrap(),cache.plan.bounds);
        let image=(*cache.pages.lock().unwrap().claim(&r,key.clone(),u64::MAX,crate::scene::scale::pages::WindowId::default(),crate::residency::Class::Visible).unwrap()).clone();
        assert!(cache.coverage_snapshot().written.is_empty());
        let output=Target {view:image.view.clone(),slot:Some(Slot::Root),plan:image.plan};
        let scratch=Target {slot:Some(Slot::Cache({let mut used=scratch::Usage::default();used.reserve();used.lease(0)})),..output.clone()};
        let expected=cache.expected_frame().unwrap();
        assert!(cache.evaluated_from(&scratch,scratch.plan.bounds,&expected).is_none());
        let handle=doc.scene().order()[0];
        let mut scene=r.scene.take().unwrap();
        let warm=page_rect([0,0]);
        let mut encoder=crate::submission::CommandEncoder::new(&r.device,&Default::default());
        let write=cache.pages.lock().unwrap().prepare_write(key.clone(),warm,pages::Accuracy::Exact,0).unwrap();
        scene.prepare_region_in_frame(&mut r,frame,(warm,warm.into()),PixelRect::EMPTY,false,&mut encoder).unwrap();
        let mut accepted=scene.declare_capture(&mut r,frame,&image,&[warm],scene::Output::EffectComposite(handle),None,cache.evaluated_from(&output,output.plan.bounds,&expected).as_ref()).unwrap().accept_query(&mut r,Some(&scene),crate::residency::Class::Visible,crate::frame_demand::Allowance::Fresh).unwrap();
        scene.capture_prepared_regions_reuse(&mut r,frame,&image,&[warm],scene::Output::EffectComposite(handle),false,None,
            cache.evaluated_from(&output,output.plan.bounds,&expected).as_ref(),&mut encoder,&mut accepted).unwrap();
        cache.pages.lock().unwrap().commit(write,0,&mut encoder);
        r.uploads.finish(&encoder);
        encoder.submit(&r.queue);
        r.wait_idle().unwrap();
        assert!(cache.coverage_snapshot().ready(warm,pages::Accuracy::Exact));
        let candidates=r.metrics.native_effect_reuse_candidate_cells;
        let forced=r.metrics.native_effect_forced_cells;
        let full=PixelRect::full(extent);
        let mut encoder=crate::submission::CommandEncoder::new(&r.device,&Default::default());
        scene.prepare_region_in_frame(&mut r,frame,(full,full.into()),PixelRect::EMPTY,false,&mut encoder).unwrap();
        let mut accepted=scene.declare_capture(&mut r,frame,&image,&[full],scene::Output::EffectComposite(handle),None,cache.evaluated_from(&output,output.plan.bounds,&expected).as_ref()).unwrap().accept_query(&mut r,Some(&scene),crate::residency::Class::Visible,crate::frame_demand::Allowance::Fresh).unwrap();
        scene.capture_prepared_regions_reuse(&mut r,frame,&image,&[full],scene::Output::EffectComposite(handle),false,None,
            cache.evaluated_from(&output,output.plan.bounds,&expected).as_ref(),&mut encoder,&mut accepted).unwrap();
        r.uploads.finish(&encoder);
        encoder.submit(&r.queue);
        r.wait_idle().unwrap();
        assert_eq!(r.metrics.native_effect_reuse_candidate_cells-candidates,4096,"{name}: warm page must stay eligible beside cold pages");
        assert_eq!(r.metrics.native_effect_forced_cells-forced,u64::from(image.plan.size[0])*u64::from(image.plan.size[1])-4096,
            "{name}: every cold output cell must receive full evaluation");
        let reference=Image::new(&r,image.plan,"full effect capture reference");
        let mut encoder=crate::submission::CommandEncoder::new(&r.device,&Default::default());
        scene.prepare_region_in_frame(&mut r,frame,(full,full.into()),PixelRect::EMPTY,false,&mut encoder).unwrap();
        let mut accepted=scene.declare_capture(&mut r,frame,&reference,&[full],scene::Output::EffectComposite(handle),None,None).unwrap().accept_query(&mut r,Some(&scene),crate::residency::Class::Visible,crate::frame_demand::Allowance::Fresh).unwrap();
        scene.capture_prepared_regions(&mut r,frame,&reference,&[full],scene::Output::EffectComposite(handle),false,None,&mut encoder,&mut accepted).unwrap();
        r.uploads.finish(&encoder);
        encoder.submit(&r.queue);
        r.wait_idle().unwrap();
        assert_pixels_equal(&pixels(&r,&image.texture),&pixels(&r,&reference.texture),image.plan.size[0],name);
        r.scene=Some(scene);
        r.scale_display=Some(cache);
    }
}

#[test]
fn native_alpha_reuse_matches_canonical_paint_erase_and_history() {
    use layer_engine::{CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ViewTransform, input_queue};
    let extent = [517, 259];
    for name in ["brightness_to_opacity", "threshold"] { for depth in [SampleDepth::U8, SampleDepth::U16, SampleDepth::F16, SampleDepth::F32] { for blend in layer_core::BlendSpace::ALL {
        if matches!(depth, SampleDepth::F16 | SampleDepth::F32) && blend == layer_core::BlendSpace::Perceptual { continue; }
        let mut doc = document_at(extent);
        composition_mut(&mut doc).color.depth = depth;
        composition_mut(&mut doc).blend = blend;
        paint_mut(&mut doc, 0).base = (Some(rgba8_source(extent, |x, y| {
            let gray = if (x / 3 + y / 2) % 2 == 0 { 126 } else { 130 };
            [gray, gray, gray, if (x / 13 + y / 7) % 2 == 0 { 37 } else { 193 }]
        }))).map(|source|layer_core::authored::PaintBase::new(source.into()));
        let owner = doc.scene().order()[0];
        let target = source_at(&doc, 0);
        attach_filter(&mut doc, name);
        doc.working.occurrence = Some(owner); doc.working.target = Some(target);
        let mut view = crate::test_support::view([160, 90]);
        view.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
        let (mut input, consumer) = input_queue(64);
        let renderer = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut engine = CanvasEngine::new(renderer, doc, consumer, view, ViewTransform { revision: 0, surface_to_document: [4., 0., 0., 4., 0., 0.] }).unwrap();
        engine.set_instant_feedback(InstantFeedbackConfig { enabled: true, prediction_horizon_micros: 16_000, ..Default::default() }).unwrap();
        let drain = |engine: &mut CanvasEngine<WgpuRasterizer>, settle: bool| {
            let deadline = std::time::Instant::now() + READBACK_TIMEOUT;
            loop {
                engine.render_frame().unwrap(); engine.backend_mut().wait_idle().unwrap();
                if !engine.has_pending_input() && (!settle || engine.backend().next_frame()!=layer_render::FrameDemand::Work) { break; }
                assert!(std::time::Instant::now() < deadline);
            }
        };
        drain(&mut engine, true);
        let before = native_pixels(engine.document(), view);
        let candidates = engine.backend().metrics.native_effect_reuse_candidate_cells;
        let mut painted = Vec::new();
        for (stroke, tool) in [layer_core::StrokeTool::Brush, layer_core::StrokeTool::Eraser].into_iter().enumerate() {
            let mut brush = layer_core::default_brush(DefaultBrushPreset::GPen);
            brush.diameter = 31.5; brush.color_rgba_linear = [0.017, 0.031, 0.13, 0.63];
            engine.set_brush(brush).unwrap(); engine.set_tool(tool);
            for i in 0..=8 {
                let phase = if i == 0 { PenPhase::Down } else if i == 8 { PenPhase::Up } else { PenPhase::Move };
                let sequence = (stroke * 9 + i) as u64 + 1;
                input.push(PenEvent { timestamp_ns: sequence * 8_333_333, pressure: 0.8,
                    ..crate::test_support::pen(sequence, phase, [(235.5 + i as f32 * 4.) / 4., (117.5 + i as f32 * 2.) / 4.], SampleFlags::PRIMARY) }).unwrap();
                drain(&mut engine, false);
            }
            drain(&mut engine, true);
            assert_eq!(engine.metrics().committed_strokes, stroke as u64 + 1);
            let canonical = native_pixels(engine.document(), view);
            let error = quality(&display_pixels(engine.backend()), &canonical, engine.backend().scale_display.as_ref().unwrap().plan, engine.backend().scale_display.as_ref().unwrap().texture().format());
            assert!(error[2] < 2e-5, "{name} {depth:?} {blend:?} {tool:?}: {error:?}");
            if stroke == 0 { assert!(canonical != before, "{name} paint must change native pixels"); painted = canonical; }
            else { assert!(canonical != painted, "{name} erase must change native pixels"); }
        }
        assert!(engine.backend().metrics.native_effect_reuse_candidate_cells > candidates,
            "{name} {depth:?} {blend:?} real strokes must exercise eligible reuse: candidates={}, forced={}",
            engine.backend().metrics.native_effect_reuse_candidate_cells, engine.backend().metrics.native_effect_forced_cells);
        for (redo, expected) in [(false, &painted), (false, &before), (true, &painted)] {
            assert!(if redo { engine.redo().unwrap() } else { engine.undo().unwrap() });
            drain(&mut engine, true);
            assert_pixels_equal(&native_pixels(engine.document(), view), expected, extent[0], (name, depth, blend, redo));
            let error = quality(&display_pixels(engine.backend()), expected, engine.backend().scale_display.as_ref().unwrap().plan, engine.backend().scale_display.as_ref().unwrap().texture().format());
            assert!(error[2] < 2e-5, "{name} {depth:?} {blend:?} history redo={redo}: {error:?}");
        }
    }}}
}

#[test]
fn native_alpha_reuse_auxiliaries_retire_with_predictions_sources_and_scale() {
    let extent = [1029, 517];
    for name in ["brightness_to_opacity", "threshold"] { for level in [2, 3, 4] {
        let mut doc = document_at(extent);
        let owner = doc.scene().order()[0];
        let target = source_at(&doc, 0);
        let filter = attach_filter(&mut doc, name);
        let replacement = paint_occurrence(&mut doc, "replacement", Some(rgba8_source(extent, |_, _| [70, 120, 210, 255])));
        let mut view = crate::test_support::view([300, 180]);
        let scale = 1. / (1 << level) as f32;
        view.document_to_surface = [scale, 0., 0., scale, 0., 0.];
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let disabled = r.changed_cells.as_ref().unwrap().storage_bytes();
        let frame = FramePacket { view, composite_all: false, ..packet(doc.scene(), extent) };
        for _ in 0..2 { crate::test_support::submit_ready(&mut r, frame).unwrap(); r.wait_idle().unwrap(); }
        let mut seed = crate::tests::test_dab([125.5, 126.5], [0.1, 0.1, 0.1, 0.6], 0.8);
        seed.radii = [13.25, 11.75];
        let batch = dab_batch(target, crate::layer_tests::preset_style(DefaultBrushPreset::GPen), seed.bounds());
        crate::test_support::submit_ready(&mut r, FramePacket { dabs: std::slice::from_ref(&seed), dab_batches: std::slice::from_ref(&batch), ..frame }).unwrap();
        for _ in 0..2 { crate::test_support::submit_ready(&mut r, frame).unwrap(); r.wait_idle().unwrap(); }
        let warm = r.changed_cells.as_ref().unwrap().storage_bytes();
        assert!(warm > disabled, "{name} must exercise admitted reuse auxiliaries");
        for contact in 0..8 {
            let position = if contact % 2 == 0 { [125.5, 126.5] } else { [901.5, 387.5] };
            let mut dab = crate::tests::test_dab(position, [0.2, 0.1, 0.3, 0.25], 0.8);
            dab.radii = [13.25, 11.75];
            let mut batch = dab_batch(target, crate::layer_tests::preset_style(DefaultBrushPreset::GPen), dab.bounds());
            batch.kind = DabBatchKind::Preview; batch.stroke_end = false;
            crate::test_support::submit_ready(&mut r, FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), ..frame }).unwrap();
            let auxiliary = r.changed_cells.as_ref().unwrap().storage_bytes();
            assert!(auxiliary <= 32 * 1024 * 1024 + disabled, "{name} auxiliary admission: {auxiliary}");
            let total = resident_bytes_with_pool(r.scale_display.as_ref().unwrap(), r.scene.as_ref().unwrap()) + auxiliary;
            assert!(total <= crate::memory::CACHE_BYTES, "{name} admitted resident cache including auxiliaries: {total}");
        }
        for _ in 0..2 { crate::test_support::submit_ready(&mut r, frame).unwrap(); r.wait_idle().unwrap(); }
        assert_eq!(r.changed_cells.as_ref().unwrap().storage_bytes(), warm, "{name} retired prediction-only flags must release their bytes");
        doc.artwork.occurrences.get_mut(filter).unwrap().attachment = Attachment::None;
        set_root_entries(&mut doc, vec![replacement]);
        for _ in 0..2 { crate::test_support::submit_ready(&mut r, FramePacket { view, composite_all: false, ..packet(doc.scene(), extent) }).unwrap(); r.wait_idle().unwrap(); }
        assert_eq!(r.changed_cells.as_ref().unwrap().storage_bytes(), disabled, "{name} unused source auxiliaries must retire");
        set_root_entries(&mut doc, vec![filter, owner]);
        doc.artwork.occurrences.get_mut(filter).unwrap().attachment = Attachment::Effect;
        reindex(&mut doc);
        let frame = FramePacket { view, composite_all: false, ..packet(doc.scene(), extent) };
        for _ in 0..2 { crate::test_support::submit_ready(&mut r, frame).unwrap(); r.wait_idle().unwrap(); }
        crate::test_support::submit_ready(&mut r, FramePacket { dabs: std::slice::from_ref(&seed), dab_batches: std::slice::from_ref(&batch), ..frame }).unwrap();
        crate::test_support::submit_ready(&mut r, frame).unwrap(); r.wait_idle().unwrap();
        assert!(r.changed_cells.as_ref().unwrap().storage_bytes() > disabled);
        view.document_to_surface = [1., 0., 0., 1., 0., 0.];
        crate::test_support::submit_ready(&mut r, FramePacket { view, composite_all: false, ..packet(doc.scene(), extent) }).unwrap();
        assert_eq!(r.scale_display.as_ref().unwrap().plan.level, 0);
        assert_eq!(r.changed_cells.as_ref().unwrap().storage_bytes(), disabled, "{name} native presentation must release reduced-cell auxiliaries");
    }}
}

#[test]
fn native_alpha_reuse_real_unchanged_stores_leave_gpu_flags_clear() {
    use layer_engine::{CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ViewTransform, input_queue};
    use layer_core::raster::*;
    let extent = [517, 259];
    for name in ["brightness_to_opacity", "threshold"] { for level in [2, 3, 4] {
        let mut doc = document_at(extent);
        let bytes: Vec<_> = (0..PAGE_SIZE * PAGE_SIZE).flat_map(|_| [0, 0, 0, 255]).collect();
        let tile = RasterTile::backed(TileBlob::encode(RasterPlane::Color.descriptor(doc.composition().color), &bytes).unwrap());
        paint_mut(&mut doc, 0).base = None;
        paint_mut(&mut doc, 0).raster = RasterRevision::backed(RasterData {
            tiles: [(TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, tile)].into(), watercolor: None,
        });
        let owner = doc.scene().order()[0];
        let target = source_at(&doc, 0);
        attach_filter(&mut doc, name);
        doc.working.occurrence = Some(owner); doc.working.target = Some(target);
        let mut view = crate::test_support::view([160, 90]);
        let scale = 1. / (1 << level) as f32;
        view.document_to_surface = [scale, 0., 0., scale, 0., 0.];
        let (mut input, consumer) = input_queue(64);
        let renderer = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut engine = CanvasEngine::new(renderer, doc, consumer, view, ViewTransform { revision: 0, surface_to_document: [1. / scale, 0., 0., 1. / scale, 0., 0.] }).unwrap();
        engine.set_instant_feedback(InstantFeedbackConfig { enabled: true, prediction_horizon_micros:16_000, ..Default::default() }).unwrap();
        let mut brush = layer_core::default_brush(DefaultBrushPreset::GPen);
        brush.diameter = 31.5; brush.color_rgba_linear = [0., 0., 0., 0.];
        engine.set_brush(brush).unwrap();
        let drain = |engine: &mut CanvasEngine<WgpuRasterizer>, settle: bool| {
            let deadline = std::time::Instant::now() + READBACK_TIMEOUT;
            loop {
                engine.render_frame().unwrap(); engine.backend_mut().wait_idle().unwrap();
                if !engine.has_pending_input() && !engine.has_pending_document_edits() && (!settle || engine.backend().next_frame()!=layer_render::FrameDemand::Work) { break; }
                assert!(std::time::Instant::now() < deadline);
            }
        };
        drain(&mut engine, true);
        let before = display_pixels(engine.backend());
        let candidates = engine.backend().metrics.native_effect_reuse_candidate_cells;
        let mut cold_observed = false;
        let mut warm_checks = 0;
        for i in 0..=4 {
            let phase = if i == 0 { PenPhase::Down } else if i == 4 { PenPhase::Up } else { PenPhase::Move };
            input.push(PenEvent { timestamp_ns: (i as u64 + 1) * 8_333_333, pressure: 0.8,
                ..crate::test_support::pen(i as u64 + 1, phase, [(100. + i as f32 * 8.) * scale, 100. * scale], SampleFlags::PRIMARY) }).unwrap();
            let timestamp=(i as u64+1)*8_333_333;
            let input_events = engine.metrics().input_events;
            let deadline = std::time::Instant::now() + READBACK_TIMEOUT;
            loop {
                let frames = engine.metrics().frames;
                engine.render_frame_for(timestamp,timestamp+16_000_000).unwrap();engine.backend_mut().wait_idle().unwrap();
                let r = engine.backend();
                eprintln!("{name}/{level}/{phase:?}: frames={}, input={}, pending_edits={}, pending_submission={}, dabs={}, preview={:?}/{}/{}, page={}, reusable={}",
                    engine.metrics().frames - frames, engine.metrics().input_events - input_events,
                    engine.has_pending_document_edits(), r.has_pending_submission(), r.metrics.dabs,
                    r.preview_layers.keys().collect::<Vec<_>>(), r.preview_level, r.preview_contribution, r.preview_page(target, [0,0]).is_some(),
                    r.changed_cells.as_ref().unwrap().reusable(target,[0,0]).is_some());
                if engine.metrics().frames > frames && engine.metrics().input_events > input_events { break; }
                assert!(std::time::Instant::now() < deadline);
            }
            assert!(!engine.has_pending_input());
            assert_pixels_equal(&display_pixels(engine.backend()), &before, engine.backend().scale_display.as_ref().unwrap().plan.size[0], (name, phase));
            let r = engine.backend();
            if r.has_preview_layer(target) && r.preview_contribution {
                r.preview_page(target, [0,0]).expect("real enabled prediction must remain live");
                if !cold_observed {
                    assert!(r.changed_cells.as_ref().unwrap().reusable(target,[0,0]).is_none(),"first prediction must force cold work");
                    cold_observed = true;
                    continue;
                }
                warm_checks += 1;
                let flags = r.changed_cells.as_ref().unwrap().reusable(target, [0, 0]).expect("warm real Engine prediction must be eligible for reuse");
                let page=r.preview_page(target, [0,0]).expect("real enabled prediction must remain live");
                let read=prediction_color(r,target,[0,0]);let written=read.value();
                assert_eq!(written.preview.get(),Some((target,[0,0])));assert!(!page.active_secondary);
                written.material.output.get((r.style_buffer.clone(),written.view.clone(),None,Some(flags.clone())),
                    |_|panic!("real warm Engine prediction must execute actual tracked display output"));
                let bytes = pollster::block_on(crate::local_tone::read_buffer_async(&r.device, &r.queue, flags)).unwrap();
                let changed = bytes[16..].as_chunks::<4>().0.iter().filter(|cell| u32::from_le_bytes(**cell) != 0).count();
                assert_eq!(changed, 0, "{name} unchanged warm real stores must leave every GPU dirty-cell flag clear: candidates={}, forced={}",
                    r.metrics.native_effect_reuse_candidate_cells, r.metrics.native_effect_forced_cells);
            }
        }
        assert!(cold_observed, "real Engine contact must execute a cold prediction");
        assert!(warm_checks > 0, "real Engine contact must execute a later warm prediction");
        drain(&mut engine, true);
        assert!(engine.backend().metrics.native_effect_reuse_candidate_cells > candidates,
            "{name} unchanged real contact must execute eligible retained reuse");
        assert_pixels_equal(&display_pixels(engine.backend()), &before, engine.backend().scale_display.as_ref().unwrap().plan.size[0], name);
        let document = engine.document().clone();
        assert_settled(engine.backend_mut(), FramePacket { view, ..packet(document.scene(), extent) }, &native_pixels(&document, view));
    }}
}

#[test]
fn native_alpha_reuse_raw_mask_paint_forces_unchanged_paint_cells() {
    let extent = [517, 259];
    for name in ["brightness_to_opacity", "threshold"] { for blend in layer_core::BlendSpace::ALL {
        let mut doc = document_at(extent);
        composition_mut(&mut doc).blend = blend;
        let paint = source_at(&doc, 0);
        let filter = attach_filter(&mut doc, name);
        let mask = coverage_mask(&mut doc, filter, Default::default(), None);
        doc.artwork.coverage.get_mut(mask).unwrap().default_coverage = 0.;
        let mut frame = packet(doc.scene(), extent);
        frame.composite_all = false; frame.blend_space = blend;
        frame.view.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
        let mut cached = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut rebuilt = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        for r in [&mut cached, &mut rebuilt] { crate::test_support::submit_settled(r, frame); }
        let mut dab = crate::tests::test_dab([125.5, 126.5], [0.1, 0.1, 0.1, 0.6], 0.8);
        dab.radii = [13.25, 11.75];
        let paint_batch = dab_batch(paint, crate::layer_tests::preset_style(DefaultBrushPreset::GPen), dab.bounds());
        for r in [&mut cached, &mut rebuilt] {
            crate::test_support::submit_settled(r, FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&paint_batch), ..frame });
        }
        assert!(cached.changed_cells.as_ref().unwrap().buffer(paint, [0, 0]).is_some(), "{name} retained paint flags must be admitted before the mask write");
        let before = display_pixels(&cached);
        let candidates = cached.metrics.native_effect_reuse_candidate_cells;
        let forced = cached.metrics.native_effect_forced_cells;
        dab.color_rgba_linear = [1.; 4];
        let mask_batch = dab_batch(SourceTarget::Coverage(mask), crate::layer_tests::preset_style(DefaultBrushPreset::GPen), dab.bounds());
        let changed = FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&mask_batch), ..frame };
        crate::test_support::submit_ready(&mut cached, changed).unwrap();
        crate::test_support::submit_ready(&mut rebuilt, FramePacket { composite_all: true, ..changed }).unwrap();
        let actual = display_pixels(&cached); let expected = display_pixels(&rebuilt);
        let error = crate::test_support::max_error(&actual, &expected);
        assert!(error < 2e-5, "{name} {blend:?} raw mask painting must match full recomposition: error={error}");
        assert!(actual != before, "{name} {blend:?} mask painting must visibly change the filtered artwork");
        assert!(cached.changed_cells.as_ref().unwrap().reusable(paint, [0, 0]).is_none(), "{name} mask writes cannot reuse unchanged paint-cell flags");
        assert_eq!(cached.metrics.native_effect_reuse_candidate_cells, candidates, "{name} mask writes must force native-effect evaluation");
        assert!(cached.metrics.native_effect_forced_cells > forced, "{name} mask write must exercise forced native-effect work");
        assert_presentation_mip(&cached);
    }}
}

#[test]
fn a_mask_stroke_on_a_group_or_an_attached_filter_composes_like_the_unsplit_stack() {
    let extent = [517, 259];
    for owner in ["group", "brightness_to_opacity", "threshold"] {
        let mut doc = document_at(extent);
        let paint = source_at(&doc, 0);
        let layer = doc.scene().source_owner(paint).unwrap();
        let masked = if owner == "group" { crate::artwork_sample_tests::add_group(&mut doc, vec![layer], 0) } else { attach_filter(&mut doc, owner) };
        let mask = coverage_mask(&mut doc, masked, Default::default(), None);
        doc.artwork.coverage.get_mut(mask).unwrap().default_coverage = 0.;
        let mut frame = packet(doc.scene(), extent);
        frame.composite_all = true;
        frame.view.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        crate::test_support::submit_ready(&mut r, frame).unwrap();
        let full = &r.scene_pipelines.scale.full;
        pollster::block_on(r.compilation.prepare_all([&full.compose, &full.reduce_pair, &full.reduce, &full.reduce_phased])).unwrap();
        let mut native = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        native.test.reference = true;
        let mut raw_doc = doc.clone();
        raw_doc.artwork.occurrences.get_mut(masked).unwrap().mask = None;
        reindex(&mut raw_doc);
        let raw_frame = FramePacket { scene: raw_doc.scene(), ..frame };
        let mut raw = (owner == "group").then(|| {
            let mut raw = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
            raw.test.reference = true;
            crate::test_support::submit_settled(&mut raw, raw_frame);
            raw
        });
        let contact = |r: &mut WgpuRasterizer, frame: FramePacket<'_>, target: SourceTarget, center: [f32; 2], color: [f32; 4]| {
            let mut dab = crate::tests::test_dab(center, color, 0.8);
            dab.radii = [13.25, 11.75];
            let batch = dab_batch(target, crate::layer_tests::preset_style(DefaultBrushPreset::GPen), dab.bounds());
            crate::test_support::submit_ready(r, FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), ..frame }).unwrap();
        };
        let idle = |r: &mut WgpuRasterizer| for _ in 0..2 { crate::test_support::submit_ready(r, frame).unwrap(); r.wait_idle().unwrap(); };
        let exact = |r: &WgpuRasterizer| r.scale_display.as_ref().unwrap().exact_cells().iter().all(|(_, exact)| *exact);
        let name = |r: &WgpuRasterizer, coordinate: [u32; 2]| r.current_raster_version(paint, RasterPlane::Color, coordinate).unwrap().identity();
        let composes = |r: &WgpuRasterizer, native: &WgpuRasterizer, raw: Option<&WgpuRasterizer>, stage: &str| {
            let cache = r.scale_display.as_ref().unwrap();
            let actual = display_pixels(r);
            if let Some(raw) = raw {
                let paint = pixels(raw, crate::test_support::document_texture(raw));
                let masks = page_coordinates(PixelRect::full(extent)).map(|coordinate| {
                    let bytes = crate::test_support::mask_page_bytes(native, SourceTarget::Coverage(mask), coordinate);
                    let values = bytes.as_chunks::<4>().0.iter().map(|bytes| f32::from_le_bytes(*bytes)).collect::<Vec<_>>();
                    (coordinate, values)
                }).collect::<BTreeMap<_,_>>();
                let paint = input_average(cache.plan, |x,y| paint[(y * extent[0] + x) as usize]);
                let coverage = input_average(cache.plan, |x,y| {
                    let values = &masks[&[x / PAGE_SIZE, y / PAGE_SIZE]];
                    [values[((y % PAGE_SIZE) * PAGE_SIZE + x % PAGE_SIZE) as usize]]
                });
                let expected = paint.into_iter().zip(coverage).map(|(p,[m])| p.map(|v| v * m)).collect::<Vec<_>>();
                let format = cache.texture().format();
                let error = pixel_quality(&actual, &expected, format);
                let half_step = format == wgpu::TextureFormat::Rgba16Float && actual.iter().flatten().zip(expected.iter().flatten()).all(|(a,b)| {
                    let ordinal = |v: f32| i32::from(layer_core::color::f16::from_f32(v).to_bits());
                    (ordinal(*a)-ordinal(*b)).abs() <= 1
                });
                assert!(error[2] < 2e-5 || half_step, "{owner}: {stage}: {error:?}");
            } else {
                assert_reduction(&actual, &pixels(native, crate::test_support::document_texture(native)), cache.plan, cache.texture().format(), 2e-5, format_args!("{owner}: {stage}"));
            }
        };
        for renderer in [&mut r, &mut native] { contact(renderer, frame, SourceTarget::Coverage(mask), [125.5, 126.5], [1.; 4]); }
        crate::test_support::submit_settled(&mut native, frame);
        idle(&mut r);
        assert!(!publication_pending(&r), "{owner}: a mask stroke must publish within two idle frames");
        composes(&r, &native, raw.as_ref(), "a published mask stroke");
        crate::test_support::submit_settled(&mut r, frame);
        composes(&r, &native, raw.as_ref(), "a settled mask stroke");
        assert!(exact(&r), "{owner}: a settled mask stroke must be exact");
        let masked_settled = display_pixels(&r);
        let width = r.scale_display.as_ref().unwrap().plan.size[0];
        let names = [[0, 0], [1, 0]].map(|coordinate| name(&r, coordinate));
        let unchanged = |r: &WgpuRasterizer, stage: &str| {
            assert_pixels_equal(&display_pixels(r), &masked_settled, width, (owner, stage));
            assert!(name(r, [1, 0]) == names[1], "{owner}: a contact that feeds no paint must leave the paint page's name unchanged: {stage}");
            assert!(exact(r), "{owner}: a contact that feeds no paint must leave the masked image exact: {stage}");
        };
        contact(&mut r, frame, paint, [400.5, 200.5], [0.; 4]);
        unchanged(&r, "contact frame");
        idle(&mut r);
        unchanged(&r, "two idle frames later");
        crate::test_support::submit_settled(&mut r, frame);
        unchanged(&r, "settled");
        for renderer in [&mut r, &mut native] { contact(renderer, frame, paint, [125.5, 126.5], [1.; 4]); }
        if let Some(raw) = &mut raw {
            contact(raw, raw_frame, paint, [125.5, 126.5], [1.; 4]);
            crate::test_support::submit_settled(raw, raw_frame);
        }
        assert!(name(&r, [0, 0]) != names[0], "{owner}: a contact that feeds paint must rename the page it paints");
        assert!(display_pixels(&r) != masked_settled, "{owner}: a contact that feeds paint must show");
        let cache=r.scale_display.as_ref().unwrap();
        let cells=cache.exact_cells();
        assert_eq!(cells.len(),1);
        assert!(cache.fed_cell_current_or_owed(cells[0].0),
            "{owner}: a fed cell must have valid current exact output or owe exact work");
        for renderer in [&mut r, &mut native] { crate::test_support::submit_settled(renderer, frame); }
        assert!(display_pixels(&r) != masked_settled && exact(&r), "{owner}: a contact that feeds paint must change the settled picture");
        composes(&r, &native, raw.as_ref(), "a settled painted contact");
    }
}

#[test]
fn a_masked_stroke_settles_to_the_same_pixels_however_its_frames_split_the_work() {
    let extent = [517, 259];
    let compose = |owner: &str, taps: [u64; 2]| crate::test_support::with_pace(taps, || {
        let mut doc = document_at(extent);
        let paint = source_at(&doc, 0);
        let layer = doc.scene().source_owner(paint).unwrap();
        let masked = if owner == "group" { crate::artwork_sample_tests::add_group(&mut doc, vec![layer], 0) } else { attach_filter(&mut doc, owner) };
        let mask = coverage_mask(&mut doc, masked, Default::default(), None);
        doc.artwork.coverage.get_mut(mask).unwrap().default_coverage = 0.;
        let mut frame = packet(doc.scene(), extent);
        frame.composite_all = true;
        frame.view.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        crate::test_support::submit_ready(&mut r, frame).unwrap();
        for (target, center, color) in [(SourceTarget::Coverage(mask), [125.5, 126.5], [1.; 4]), (paint, [400.5, 200.5], [0.; 4])] {
            let mut dab = crate::tests::test_dab(center, color, 0.8);
            dab.radii = [13.25, 11.75];
            let batch = dab_batch(target, crate::layer_tests::preset_style(DefaultBrushPreset::GPen), dab.bounds());
            crate::test_support::submit_ready(&mut r, FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), ..frame }).unwrap();
            for _ in 0..2 { crate::test_support::submit_ready(&mut r, frame).unwrap(); r.wait_idle().unwrap(); }
        }
        crate::test_support::submit_settled(&mut r, frame);
        display_pixels(&r)
    });
    for owner in ["group", "brightness_to_opacity", "threshold"] {
        let [slow, fast] = [compose(owner, [crate::scene::PASS_TAPS; 2]), compose(owner, [crate::frame_pace::MOVING_TAPS, crate::frame_pace::IDLE_TAPS])];
        assert_eq!(crate::test_support::max_error(&slow, &fast), 0., "{owner}: one frame and many frames settle to different pixels");
    }
}

#[test]
fn native_alpha_reuse_captured_phase_change_forces_same_elapsed_recomposition() {
    let extent = [517, 259];
    let mut doc = document_at(extent);
    let paint = source_at(&doc, 0);
    let mut program = (*crate::tests::fixture("brightness_to_opacity").program()).clone();
    program.id = "captured_native_alpha".into();
    program.entry = "captured_phase_alpha".into();
    program.wgsl = "fn captured_phase_alpha(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{return vec4<f32>(c.rgb,c.a*fx_time(b));}".into();
    let filter = effect_occurrence(&mut doc, EffectInstance::new(Arc::new(program)), "Captured native alpha");
    doc.artwork.occurrences.get_mut(filter).unwrap().attachment = Attachment::Effect;
    insert_occurrence(&mut doc, filter, 0);
    let effect = effect_handle(&doc, filter);
    let previous = EvaluationContext { elapsed: 8., phases: vec![(effect, 0.25)].into() };
    let changed = EvaluationContext { elapsed: 8., phases: vec![(effect, 0.75)].into() };
    let mut frame = packet(doc.scene().with_context(&previous), extent);
    frame.time_seconds = 8.; frame.composite_all = false;
    frame.view.document_to_surface = [0.125, 0., 0., 0.125, 0., 0.];
    let mut cached = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut exact = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    exact.test.reference = true;
    let mut dab = crate::tests::test_dab([125.5, 126.5], [0.1, 0.1, 0.1, 0.6], 0.8);
    dab.radii = [13.25, 11.75];
    let batch = dab_batch(paint, crate::layer_tests::preset_style(DefaultBrushPreset::GPen), dab.bounds());
    for r in [&mut cached, &mut exact] {
        crate::test_support::submit_ready(r, frame).unwrap();
        crate::test_support::submit_ready(r, FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), ..frame }).unwrap();
        for _ in 0..2 { crate::test_support::submit_ready(r, frame).unwrap(); r.wait_idle().unwrap(); }
    }
    assert!(scene::same_metadata(&cached, frame));
    assert!(cached.changed_cells.as_ref().unwrap().reusable(paint, [0, 0]).is_some());
    let before = display_pixels(&cached);
    let candidates = cached.metrics.native_effect_reuse_candidate_cells;
    let changed = FramePacket { scene: doc.scene().with_context(&changed), ..frame };
    assert!(!scene::same_metadata(&cached, changed), "a captured phase change at the same elapsed time changes effect inputs");
    crate::test_support::submit_ready(&mut cached, changed).unwrap();
    crate::test_support::submit_ready(&mut exact, FramePacket { composite_all: true, ..changed }).unwrap();
    let native = pixels(&exact, crate::test_support::document_texture(&exact));
    let error = quality(&display_pixels(&cached), &native, cached.scale_display.as_ref().unwrap().plan, cached.scale_display.as_ref().unwrap().texture().format());
    assert!(error[2] < 2e-5, "changed captured phase must match native recomposition: {error:?}");
    assert!(display_pixels(&cached) != before, "captured phase must change native alpha");
    assert_eq!(cached.metrics.native_effect_reuse_candidate_cells, candidates);
    assert!(cached.changed_cells.as_ref().unwrap().reusable(paint, [0, 0]).is_none());
}

#[test]
fn native_alpha_reuse_only_read_write_dry_kernels_bind_writable_cells() {
    use crate::dry_material::Start;
    let r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let (_texture, output) = create_color_target(&r.device, [PAGE_SIZE; 2], "material binding output");
    let writable = |source: &str| {
        let module = naga::front::wgsl::parse_str(source).unwrap();
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).unwrap();
        module.global_variables.iter().filter_map(|(_, variable)| {
            matches!(variable.space, naga::AddressSpace::Storage { access } if access.contains(naga::StorageAccess::STORE))
                .then_some((variable.name.clone(), variable.binding.as_ref().map(|binding| (binding.group, binding.binding))))
        }).collect::<Vec<_>>()
    };
    for taps in [crate::destination_material::Taps::Near, crate::destination_material::Taps::Far] {
        let transport = crate::dry_material::material_source(r.device.working_space(), r.device.float_sampling_wgsl(), crate::dry_material::Entries::Transport(false, taps, false), u32::MAX, MaterialOperation::Wet);
        assert_eq!(writable(&transport), vec![], "{taps:?} transported material writes no cell flags");
    }
    for start in [Start::Stored, Start::Sampled] {
        let kernel = crate::dry_material::material_source(r.device.working_space(), r.device.float_sampling_wgsl(), crate::dry_material::Entries::Kernel(start, crate::dry_material::Blend::Normal), u32::MAX, MaterialOperation::Deposit);
        let expected = if start == Start::Stored { vec![(Some("changed_cells".into()), Some((0, 3)))] } else { vec![] };
        assert_eq!(writable(&kernel), expected, "{start:?} dry kernel cell flags");
    }
    let pipeline = r.compilation.blocking(||r.pipelines.dry_material.kernels.get(MaterialOperation::Deposit, false).compile());
    r.device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("material cell binding contract"), layout: &pipeline.get_bind_group_layout(0), entries: &[
        wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: &r.style_buffer, offset: 0, size: NonZeroU64::new(mem::size_of::<StyleGpu>() as u64),
        }) },
        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&output) },
        wgpu::BindGroupEntry { binding: 3, resource: r.changed_cells.as_ref().unwrap().disabled.as_entire_binding() },
    ] });
}

#[test]
fn native_alpha_reuse_idle_preparation_preserves_flags_until_the_next_contact() {
    let extent = [517, 259];
    for name in ["brightness_to_opacity", "threshold"] {
        let mut doc = document_at(extent);
        let target = source_at(&doc, 0);
        attach_filter(&mut doc, name);
        let mut frame = packet(doc.scene(), extent);
        frame.composite_all = false;
        frame.view.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        submit_published(&mut r, frame);
        let mut dab = crate::tests::test_dab([125.5, 126.5], [0.1, 0.1, 0.1, 0.6], 0.8);
        dab.radii = [13.25, 11.75];
        let batch = dab_batch(target, crate::layer_tests::preset_style(DefaultBrushPreset::GPen), dab.bounds());
        crate::test_support::submit_ready(&mut r, FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), ..frame }).unwrap();
        let flags = r.changed_cells.as_ref().unwrap().buffer(target, [0, 0]).unwrap().clone();
        let read = |r: &WgpuRasterizer| pollster::block_on(crate::local_tone::read_buffer_async(&r.device, &r.queue, &flags)).unwrap();
        let prior = read(&r);
        assert!(prior[16..].as_chunks::<4>().0.iter().any(|cell| u32::from_le_bytes(*cell) != 0), "{name} actual tracked stores must mark changed cells");
        crate::test_support::submit_settled(&mut r, frame);
        let before = display_pixels(&r);
        let mut cells = r.changed_cells.take().unwrap();
        r.document_damage.clear(); r.transform_damage.clear();
        let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
        cells.prepare(&r, frame, &[], false, &mut encoder);
        encoder.submit(&r.queue);
        r.queue.write_buffer(&flags, 16, &prior[16..]);
        cells.force(target, PixelRect::new(100, 100, 150, 150));
        let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
        cells.prepare(&r, frame, &[], true, &mut encoder);
        encoder.submit(&r.queue);
        assert_eq!(cells.buffer(target, [0, 0]), Some(&flags), "{name} idle preparation must preserve the admitted buffer");
        assert!(cells.reusable(target, [0, 0]).is_none(), "{name} background work must retain forced cells");
        assert_eq!(read(&r), prior, "{name} background work must retain tracked GPU flags");
        r.changed_cells = Some(cells);
        let exact = |r: &WgpuRasterizer| { let cache = r.scale_display.as_ref().unwrap(); cache.coverage_snapshot().ready(cache.plan.bounds, pages::Accuracy::Exact) };
        let cleared = |r: &WgpuRasterizer| read(r)[16..].as_chunks::<4>().0.iter().all(|cell| u32::from_le_bytes(*cell) == 0);
        assert!(exact(&r), "{name} the settled stroke must be exact before the next contact");
        let committed = committed_color(&r, target, [0, 0]);
        let width = r.scale_display.as_ref().unwrap().plan.size[0];
        let (work, candidates) = (r.metrics.composited_pixels, r.metrics.native_effect_reuse_candidate_cells);
        let unfed = Dab { color_rgba_linear: [0.; 4], ..dab };
        crate::test_support::submit_ready(&mut r, FramePacket { dabs: std::slice::from_ref(&unfed), dab_batches: std::slice::from_ref(&batch), ..frame }).unwrap();
        assert!(r.changed_cells.as_ref().unwrap().reusable(target, [0, 0]).is_some(), "{name} next contact must restore eligible reuse");
        assert!(cleared(&r), "{name} next unchanged contact must clear prior flags before stores");
        assert!(committed_color(&r, target, [0, 0]) == committed, "{name} a contact that feeds no paint must leave the committed page and its name unchanged");
        assert!(exact(&r), "{name} a contact that feeds no paint must leave its footprint exact");
        assert_pixels_equal(&display_pixels(&r), &before, width, name);
        crate::test_support::submit_settled(&mut r, frame);
        assert_eq!([r.metrics.composited_pixels, r.metrics.native_effect_reuse_candidate_cells], [work, candidates], "{name} a contact that feeds no paint must recompose nothing");
        assert_pixels_equal(&display_pixels(&r), &before, width, name);
        crate::test_support::submit_ready(&mut r, FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), ..frame }).unwrap();
        assert!(r.metrics.native_effect_reuse_candidate_cells > candidates, "{name} a painted contact must recompose through eligible reuse");
        assert!(r.changed_cells.as_ref().unwrap().reusable(target, [0, 0]).is_some() && !cleared(&r), "{name} a painted contact must mark the cells it changed");
        let painted = committed_color(&r, target, [0, 0]);
        assert!(painted.0 != committed.0 && painted.1 != committed.1, "{name} a painted page must be renamed");
        assert!(!exact(&r), "{name} a painted page must invalidate its footprint");
        crate::test_support::submit_settled(&mut r, frame);
        assert!(exact(&r) && r.metrics.composited_pixels > work, "{name} a painted page must be repainted");
        let shown = display_pixels(&r);
        let before_format = r.scale_display.as_ref().unwrap().texture().format();
        let plan = r.scale_display.as_ref().unwrap().plan;
        crate::test_support::submit_ready(&mut r, FramePacket { view: crate::test_support::view(extent), composite_all: true, ..frame }).unwrap();
        let native = pixels(&r, crate::test_support::document_texture(&r));
        let error = quality(&shown, &native, plan, before_format);
        assert!(error[2] < 2e-5, "{name} preserved idle flags must retain native paint output: {error:?}");
    }
}

#[test]
fn a_stroke_mixing_fed_and_unfed_dabs_writes_only_the_pages_it_feeds() {
    let extent = [1029, 259];
    for preset in [DefaultBrushPreset::GPen, DefaultBrushPreset::Pencil, DefaultBrushPreset::Airbrush] {
        let doc = document_at(extent);
        let target = source_at(&doc, 0);
        let mut frame = packet(doc.scene(), extent);
        frame.composite_all = false;
        frame.view.document_to_surface = [0.5, 0., 0., 0.5, 0., 0.];
        let style = crate::layer_tests::preset_style(preset);
        let at = |center: [f32; 2], alpha: f32| {
            let mut dab = crate::tests::test_dab(center, [0.1, 0.1, 0.1, alpha], 0.8);
            dab.radii = [13.25, 11.75];
            if let Some(dry) = style.contact.and_then(|contact| contact.dry) {
                let relief = dry.pose(0.5).relief;
                dab.previous = [dab.radii[0], dab.radii[1], 1., 0.];
                dab.motion = [4., 1.];
                dab.contact = [0.7, relief[0], relief[1], relief[2]];
                dab.previous_contact = dab.contact;
            }
            dab
        };
        let stroke = |id: u64, dabs: &[Dab], [start, end]: [bool; 2]| DabBatch { stroke_id: layer_core::StrokeId(id), dab_count: dabs.len() as u32, stroke_start: start, stroke_end: end,
            ..dab_batch(target, style.clone(), dabs.iter().fold(layer_core::Rect::EMPTY, |damage, dab| damage.union(dab.bounds()))) };
        let seeds = [at([125.5, 126.5], 0.6), at([700.5, 126.5], 0.6)];
        let unfed = [at([125.5, 126.5], 0.), Dab { flow: 0., ..at([700.5, 126.5], 0.6) }];
        let mixed = [at([700.5, 126.5], 0.6), Dab { flow: 0., ..at([704.5, 127.5], 0.6) }, at([708.5, 128.5], 0.6), at([712.5, 129.5], 0.)];
        let fed = [mixed[0], mixed[2]];
        let mut mixing = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut feeding = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        for r in [&mut mixing, &mut feeding] {
            submit_published(r, frame);
            crate::test_support::submit_settled(r, FramePacket { dabs: &seeds, dab_batches: &[stroke(1, &seeds, [true; 2])], ..frame });
        }
        let cells = |r: &WgpuRasterizer| r.scale_display.as_ref().unwrap().exact_cells();
        assert!(cells(&mixing).len() > 1 && cells(&mixing).iter().all(|(_, exact)| *exact), "{preset:?} the seeded view must be exact");
        let unfed_page = committed_color(&mixing, target, [0, 0]);
        let fed_page = committed_color(&mixing, target, [2, 0]);
        crate::test_support::submit_ready(&mut mixing, FramePacket { dabs: &unfed, dab_batches: &[stroke(2, &unfed, [true, false])], ..frame }).unwrap();
        assert!(cells(&mixing).iter().all(|(_, exact)| *exact), "{preset:?} a stroke start that feeds no paint must leave every cell exact");
        crate::test_support::submit_ready(&mut mixing, FramePacket { dabs: &mixed, dab_batches: &[stroke(2, &mixed, [false, true])], ..frame }).unwrap();
        crate::test_support::submit_ready(&mut feeding, FramePacket { dabs: &fed, dab_batches: &[stroke(2, &fed, [true; 2])], ..frame }).unwrap();
        let reached = crate::pixel_rect::pixel_rect(fed[0].bounds().union(fed[1].bounds()), extent);
        for (cell, exact) in cells(&mixing) {
            if cell.intersect(reached).is_empty() {
                assert!(exact, "{preset:?} only the cell under the fed dabs may lose exactness: {cell:?}");
            } else {
                assert!(mixing.scale_display.as_ref().unwrap().fed_cell_current_or_owed(cell), "{preset:?} a fed cell must be current exact or owe exact work: {cell:?}");
            }
        }
        for r in [&mut mixing, &mut feeding] {
            crate::test_support::submit_settled(r, frame);
            assert!(r.scale_display.as_ref().unwrap().published() && cells(r).iter().all(|(_, exact)| *exact), "{preset:?} any remaining exact work must settle");
        }
        assert!(committed_color(&mixing, target, [0, 0]) == unfed_page, "{preset:?} a page under only unfed dabs must keep its name and pixels");
        let painted = committed_color(&mixing, target, [2, 0]);
        assert!(painted.0 != fed_page.0 && painted.1 != fed_page.1, "{preset:?} the fed page must be renamed and repainted");
        assert!(painted.1 == committed_color(&feeding, target, [2, 0]).1, "{preset:?} unfed dabs among fed ones must change no texel");
        assert_pixels_equal(&display_pixels(&mixing), &display_pixels(&feeding), mixing.scale_display.as_ref().unwrap().plan.size[0], preset);
    }
}

#[test]
fn a_stroke_that_feeds_no_paint_is_one_history_step_that_stores_no_page() {
    use layer_engine::{CanvasEngine, PenEvent, PenPhase, SampleFlags, ViewTransform, input_queue};
    let extent = [517, 259];
    let mut doc = document_at(extent);
    let owner = doc.scene().order()[0];
    let target = source_at(&doc, 0);
    doc.working.occurrence = Some(owner); doc.working.target = Some(target);
    let mut view = crate::test_support::view([160, 90]);
    view.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
    let (mut input, consumer) = input_queue(64);
    let renderer = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut engine = CanvasEngine::new(renderer, doc, consumer, view, ViewTransform { revision: 0, surface_to_document: [4., 0., 0., 4., 0., 0.] }).unwrap();
    let drain = |engine: &mut CanvasEngine<WgpuRasterizer>, settle: bool| {
        let deadline = std::time::Instant::now() + READBACK_TIMEOUT;
        loop {
            engine.render_frame().unwrap(); engine.backend_mut().wait_idle().unwrap();
            if !engine.has_pending_input() && (!settle || !engine.has_pending_document_edits() && engine.backend().next_frame() != layer_render::FrameDemand::Work) { break; }
            assert!(std::time::Instant::now() < deadline);
        }
    };
    let mut sequence = 0;
    let mut stroke = |engine: &mut CanvasEngine<WgpuRasterizer>, alpha: f32| {
        let mut brush = layer_core::default_brush(DefaultBrushPreset::GPen);
        brush.diameter = 31.5; brush.color_rgba_linear = [0.017, 0.031, 0.13, alpha];
        engine.set_brush(brush).unwrap();
        for i in 0..=8 {
            let phase = if i == 0 { PenPhase::Down } else if i == 8 { PenPhase::Up } else { PenPhase::Move };
            sequence += 1;
            input.push(PenEvent { timestamp_ns: sequence * 8_333_333, pressure: 0.8,
                ..crate::test_support::pen(sequence, phase, [(235.5 + i as f32 * 4.) / 4., (117.5 + i as f32 * 2.) / 4.], SampleFlags::PRIMARY) }).unwrap();
            drain(engine, false);
        }
        drain(engine, true);
    };
    let stored = |engine: &CanvasEngine<WgpuRasterizer>| paint_at(engine.document(), 0).raster.wait_data().unwrap().tiles.iter()
        .map(|(key, tile)| (*key, tile.content_version().identity())).collect::<Vec<_>>();
    drain(&mut engine, true);
    let blank = native_pixels(engine.document(), view);
    stroke(&mut engine, 0.);
    assert_eq!(engine.metrics().committed_strokes, 1, "a stroke that feeds no paint is still a committed stroke");
    assert!(stored(&engine).is_empty(), "a stroke that feeds no paint must store no page");
    stroke(&mut engine, 0.63);
    let painted = native_pixels(engine.document(), view);
    let pages = stored(&engine);
    assert!(painted != blank && !pages.is_empty(), "a painted stroke must store its pages");
    stroke(&mut engine, 0.);
    assert_eq!(engine.metrics().committed_strokes, 3);
    assert!(stored(&engine) == pages, "a stroke that feeds no paint must leave the stored pages unchanged");
    for (redo, expected) in [(false, &painted), (false, &blank), (false, &blank), (true, &blank), (true, &painted), (true, &painted)] {
        assert!(if redo { engine.redo().unwrap() } else { engine.undo().unwrap() }, "each stroke is one history step");
        drain(&mut engine, true);
        assert_pixels_equal(&native_pixels(engine.document(), view), expected, extent[0], redo);
    }
    assert!(!engine.redo().unwrap(), "three strokes are three history steps");
    assert!(stored(&engine) == pages, "redoing a stroke that feeds no paint must restore the stored pages unchanged");
}

#[test]
fn native_alpha_reuse_stamp_edged_flow_contacts_force_native_alpha_recomposition() {
    let extent = [517, 259];
    for name in ["brightness_to_opacity", "threshold"] { for burnt in [false, true] {
        let mut doc = document_at(extent);
        composition_mut(&mut doc).color.depth = SampleDepth::F32;
        composition_mut(&mut doc).blend = layer_core::BlendSpace::Linear;
        let target = source_at(&doc, 0);
        attach_filter(&mut doc, name);
        let mut frame = packet(doc.scene(), extent);
        frame.composite_all = false; frame.blend_space = layer_core::BlendSpace::Linear;
        frame.view.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
        let mut cached = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut native = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        native.test.reference = true;
        let mut dab = crate::tests::test_dab([125.5, 126.5], [0.1, 0.1, 0.1, 0.6], 0.8);
        dab.radii = [21.25, 19.5];
        let mut seed_style = crate::layer_tests::preset_style(DefaultBrushPreset::GPen);
        seed_style.blend_space = frame.blend_space;
        let seed = dab_batch(target, seed_style, dab.bounds());
        for r in [&mut cached, &mut native] {
            crate::test_support::submit_settled(r, frame);
            crate::test_support::submit_settled(r, FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&seed), ..frame });
        }
        assert!(cached.changed_cells.as_ref().unwrap().buffer(target, [0, 0]).is_some());
        let before = display_pixels(&cached);
        let candidates = cached.metrics.native_effect_reuse_candidate_cells;
        let forced = cached.metrics.native_effect_forced_cells;
        let mut style = crate::layer_tests::preset_style(DefaultBrushPreset::Airbrush);
        style.blend_space = frame.blend_space;
        style.rendering.accumulation = BrushAccumulation::Flow;
        style.rendering.edge_after_stroke = false;
        style.rendering.wet_edge = if burnt { 0. } else { 0.8 };
        style.rendering.burnt_edge = if burnt { 0.8 } else { 0. };
        assert!(style.is_stamp());
        dab.color_rgba_linear = [0.8, 0.9, 0.4, 0.9];
        let batch = dab_batch(target, style, dab.bounds());
        let contact = FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), ..frame };
        crate::test_support::submit_ready(&mut cached, contact).unwrap(); crate::test_support::submit_ready(&mut native, contact).unwrap();
        let actual = display_pixels(&cached);
        assert!(actual != before, "{name} burnt={burnt} stamp edged paint must visibly change native alpha output");
        let expected = pixels(&native, crate::test_support::document_texture(&native));
        let error = quality(&actual, &expected, cached.scale_display.as_ref().unwrap().plan, cached.scale_display.as_ref().unwrap().texture().format());
        assert!(error[2] < 2e-5, "{name} burnt={burnt} stamp edged paint must match native recomposition: {error:?}");
        assert!(cached.changed_cells.as_ref().unwrap().reusable(target, [0, 0]).is_none());
        assert_eq!(cached.metrics.native_effect_reuse_candidate_cells, candidates);
        assert!(cached.metrics.native_effect_forced_cells > forced);
    }}
}

#[test]
fn native_alpha_reuse_zero_dab_terminal_edges_force_every_earlier_stroke_page() {
    let extent = [1029, 517];
    for name in ["brightness_to_opacity", "threshold"] {
        let mut doc = document_at(extent);
        composition_mut(&mut doc).color.depth = SampleDepth::F32;
        composition_mut(&mut doc).blend = layer_core::BlendSpace::Linear;
        let target = source_at(&doc, 0);
        let filter = attach_filter(&mut doc, name);
        if name == "threshold" { set_effect_value(&mut doc, filter, "transparency", EffectValue::Choice(0)); }
        let mut frame = packet(doc.scene(), extent);
        frame.composite_all = false; frame.blend_space = layer_core::BlendSpace::Linear;
        frame.view.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
        let mut cached = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut native = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        native.test.reference = true;
        for r in [&mut cached, &mut native] { crate::test_support::submit_ready(r, frame).unwrap(); }
        let mut style = crate::layer_tests::preset_style(DefaultBrushPreset::GPen);
        style.blend_space = frame.blend_space;
        let mut dab = crate::tests::test_dab([125.5, 126.5], [0.1, 0.2, 0.8, 0.7], 0.6);
        dab.radii = [24., 20.]; dab.motion = [13.25, -24.5]; dab.material = [0., 0.8, 0.9, 0.7];
        for position in [[125.5, 126.5], [901.5, 387.5]] {
            dab.center = layer_core::Point { x: position[0], y: position[1] };
            let batch = dab_batch(target, style.clone(), dab.bounds());
            for r in [&mut cached, &mut native] {
                crate::test_support::submit_ready(r, FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), ..frame }).unwrap();
            }
        }
        for r in [&mut cached, &mut native] { for _ in 0..2 { crate::test_support::submit_ready(r, frame).unwrap(); r.wait_idle().unwrap(); } }
        for coordinate in [[0, 0], [3, 1]] { assert!(cached.changed_cells.as_ref().unwrap().buffer(target, coordinate).is_some()); }
        style.rendering.edge_after_stroke = true;
        style.rendering.wet_edge = 0.8; style.rendering.burnt_edge = 0.4; style.rendering.edge_width = 4.;
        let mut batch = dab_batch(target, style, dab.bounds());
        batch.stroke_id = layer_core::StrokeId(17); batch.stroke_end = false;
        for (step, position) in [[125.5, 126.5], [901.5, 387.5]].into_iter().enumerate() {
            dab.center = layer_core::Point { x: position[0], y: position[1] };
            batch.damage = dab.bounds(); batch.stroke_start = step == 0;
            for r in [&mut cached, &mut native] {
                crate::test_support::submit_ready(r, FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), ..frame }).unwrap();
            }
        }
        let before = display_pixels(&cached);
        let earlier_source = |r: &WgpuRasterizer| {
            let selected=r.current_raster_version(target,RasterPlane::Color,[0,0]).unwrap();
            let read=r.read_layer_color(target,[0,0],&selected,None).unwrap();
            pixels(r, &read.value().texture)
        };
        let source_before = earlier_source(&cached);
        batch.stroke_start = false; batch.stroke_end = true; batch.dab_count = 0;
        batch.damage = Default::default();
        let terminal = FramePacket { dab_batches: std::slice::from_ref(&batch), ..frame };
        crate::test_support::submit_ready(&mut cached, terminal).unwrap(); crate::test_support::submit_ready(&mut native, terminal).unwrap();
        let actual = display_pixels(&cached);
        let plan = cached.scale_display.as_ref().unwrap().plan;
        let first_page_changed = actual.iter().zip(&before).enumerate().any(|(i, (a, b))| {
            i as u32 % plan.size[0] < PAGE_SIZE / 4 && i as u32 / plan.size[0] < PAGE_SIZE / 4 && a != b
        });
        assert!(earlier_source(&cached) != source_before, "{name} zero-dab terminal edge pass must change authored pixels on an earlier distant stroke page");
        if name == "brightness_to_opacity" { assert!(first_page_changed, "zero-dab terminal edge pass must visibly change earlier native alpha output"); }
        let expected = pixels(&native, crate::test_support::document_texture(&native));
        let error = quality(&actual, &expected, plan, cached.scale_display.as_ref().unwrap().texture().format());
        assert!(error[2] < 2e-5, "{name} terminal edge output must match native recomposition: {error:?}");
        for coordinate in [[0, 0], [3, 1]] {
            assert!(cached.changed_cells.as_ref().unwrap().reusable(target, coordinate).is_none(), "{name} zero-dab terminal must force earlier page {coordinate:?}");
        }
    }
}

#[test]
fn fused_prediction_tracks_actual_warm_primary_and_forces_relocated_pages() {
    for preset in [DefaultBrushPreset::GPen,DefaultBrushPreset::Pencil,DefaultBrushPreset::PastelBlock] {
    for name in ["brightness_to_opacity","threshold"] {for blend in [layer_core::BlendSpace::Perceptual,layer_core::BlendSpace::Linear] {for level in [2,3] {
        let extent=[1029,517];let mut doc=document_at(extent);composition_mut(&mut doc).blend=blend;
        let target=source_at(&doc,0);attach_filter(&mut doc,name);
        let mut view=crate::test_support::view(extent);let scale=1./(1<<level) as f32;
        view.document_to_surface=[scale,0.,0.,scale,0.,0.];
        let frame=FramePacket {view,blend_space:blend,composite_all:false,..packet(doc.scene(),extent)};
        let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut reference=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        for backend in [&mut r,&mut reference] {crate::test_support::prepare_scene_effects(backend,frame);}
        for backend in [&mut r,&mut reference] {crate::test_support::submit_ready(backend, frame).unwrap();}
        let mut dab=crate::tests::test_dab([125.5,127.5],[0.,0.,0.,1.],0.8);dab.radii=[24.,21.];
        let mut style=crate::layer_tests::preset_style(preset);style.blend_space=blend;
        if let Some(dry)=style.contact.and_then(|c|c.dry) {
            let relief=dry.pose(0.5).relief;
            dab.previous=[dab.radii[0],dab.radii[1],1.,0.];dab.motion=[4.,1.];
            dab.contact=[0.7,relief[0],relief[1],relief[2]];dab.previous_contact=dab.contact;
        }
        let mut batch=dab_batch(target,style,dab.bounds());
        for backend in [&mut r,&mut reference] {crate::test_support::submit_ready(backend, FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),..frame}).unwrap();}
        batch.kind=DabBatchKind::Preview;batch.stroke_start=false;
        let mut previous=None;
        for (step,position) in [[133.5,127.5],[133.5,127.5],[143.5,133.5],[143.5,133.5],[1023.5,513.5],[143.5,133.5]].into_iter().enumerate() {
            dab.center=layer_core::Point {x:position[0],y:position[1]};
            if step==3 {dab.radii=[12.,10.];dab.previous[..2].copy_from_slice(&dab.radii);}
            batch.damage=dab.bounds();
            if step==1 {
                let old=prediction_color(&r,target,[0,0]).value().view.clone();
                let stamp=prediction_color(&r,target,[0,0]).value().preview.get();let contacts=r.preview_layers.get(&target).unwrap().footprint.clone();
                crate::test_support::submit_ready(&mut r, FramePacket {commit_rasters:false,..frame}).unwrap();
                assert_eq!(prediction_color(&r,target,[0,0]).value().view,old);
                assert_eq!(prediction_color(&r,target,[0,0]).value().preview.get(),stamp);
                assert_eq!(r.preview_layers.get(&target).unwrap().footprint,contacts);assert!(r.has_preview_layer(target));assert!(r.preview_contribution);
            }
            let current=FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),..frame};
            crate::test_support::submit_ready(&mut r, current).unwrap();crate::test_support::submit_ready(&mut reference, FramePacket {composite_all:true,..current}).unwrap();r.wait_idle().unwrap();reference.wait_idle().unwrap();
            assert!(r.compact_preview_contribution(&batch));
            let coordinate=[position[0] as u32/PAGE_SIZE,position[1] as u32/PAGE_SIZE];
            let page=r.preview_page(target, coordinate).unwrap();assert!(!page.active_secondary);
            let prediction=prediction_color(&r,target,coordinate);let written=prediction.value();
            assert_eq!(written.preview.get(),Some((target,coordinate)));
            let cells=r.changed_cells.as_ref().unwrap();
            let flags=cells.buffer(target,coordinate).unwrap();
            let tracked=step==1 || step==2 || step==3;
            let expected=if tracked {flags.clone()} else {cells.disabled.clone()};
            written.material.output.get((r.style_buffer.clone(),written.view.clone(),None,Some(expected)),
                |_|panic!("{name} {blend:?} level{level} step{step}: actual kernel/output binding must have expected tracking"));
            let data=pollster::block_on(crate::local_tone::read_buffer_async(&r.device,&r.queue,flags)).unwrap();
            let dirty=data[16..].as_chunks::<4>().0.iter().filter(|v|u32::from_le_bytes(**v)!=0).count();
            if step==1 {assert_eq!(dirty,0,"identical retained prediction must leave every cell clear");assert_eq!(Some(written.view.clone()),previous);}
            if step==2 || step==3 {assert!(dirty>0,"changed retained prediction must mark actual cells");}
            if !tracked {assert!(cells.reusable(target,coordinate).is_none(),"cold/rebound output must force full native effect work");}
            let oracle=prediction_color(&reference,target,coordinate);
            assert_eq!(crate::layer_tests::page_bytes(&r,&written.texture),crate::layer_tests::page_bytes(&reference,&oracle.value().texture));
            assert_pixels_equal(&display_pixels(&r),&display_pixels(&reference),r.scale_display.as_ref().unwrap().plan.size[0],(name,blend,level,step));
            previous=Some(written.view.clone());
        }
        crate::test_support::submit_ready(&mut r, frame).unwrap();crate::test_support::submit_ready(&mut reference, FramePacket {composite_all:true,..frame}).unwrap();
        assert!(r.preview_layers.is_empty());
        crate::test_support::submit_settled(&mut r, frame);crate::test_support::submit_settled(&mut reference, FramePacket {composite_all:true,..frame});
        assert_pixels_equal(&display_pixels(&r),&display_pixels(&reference),r.scale_display.as_ref().unwrap().plan.size[0],(name,blend,level,"removed"));
    }}}}
}

#[test]
fn fused_prediction_one_pixel_compares_signed_zero_and_tiny_alpha_bits() {
    use wgpu::util::DeviceExt;
    let r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let (texture,view)=create_color_target(&r.device,[1,1],"tracked one-pixel contribution");
    let flags=r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {label:Some("one-cell comparison flags"),
        contents:[256u32,1,0,0,0].map(u32::to_le_bytes).as_flattened(),usage:wgpu::BufferUsages::STORAGE|wgpu::BufferUsages::COPY_DST|wgpu::BufferUsages::COPY_SRC});
    let doc=document_at([256;2]);let target=source_at(&doc,0);
    let dab=crate::tests::test_dab([0.,0.],[0.,0.,0.,1.],0.8);
    let batch=dab_batch(target,crate::layer_tests::preset_style(DefaultBrushPreset::GPen),dab.bounds());
    let record=StyleGpu::brush([256;2],&batch,PAGE_SIZE,&r.device,(crate::paper::Grain::FLAT,1.));
    r.queue.write_buffer(&r.style_buffer,0,style_bytes(&record));
    let normal=[0.125f32,0.25,0.5,0.75];let tiny=[0.,0.,0.,1e-30];
    for (old,new,dirty) in [(normal,normal,0),([0.,0.,0.,1.],[-0.,0.,0.,1.],1),([-0.,0.,0.,1.],[0.,0.,0.,1.],1),([0.;4],tiny,1),(tiny,[0.;4],1)] {
        let bytes:Vec<_>=old.into_iter().flat_map(f32::to_le_bytes).collect();
        r.queue.write_texture(texture.as_image_copy(),&bytes,wgpu::TexelCopyBufferLayout {offset:0,bytes_per_row:Some(16),rows_per_image:Some(1)},texture.size());
        let components=new.map(|v|format!("bitcast<f32>({}u)",v.to_bits())).join(",");
        let source=format!("{}\n@compute @workgroup_size(1) fn comparison_test() {{load_dry_destination(vec2<u32>(0u));store_dry_color(vec2<u32>(0u),vec4<f32>({components}));}}",
            crate::dry_material::material_source(r.device.working_space(),r.device.float_sampling_wgsl(),crate::dry_material::Entries::Kernel(crate::dry_material::Start::Stored,crate::dry_material::Blend::Normal),u32::MAX,MaterialOperation::Deposit));
        let shader=r.device.create_shader_module(wgpu::ShaderModuleDescriptor {label:Some("actual in-place store compare helper"),
            source:wgpu::ShaderSource::Wgsl(source.into())});
        let pipeline=r.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {label:Some("tracked one-pixel bit compare"),layout:None,module:&shader,entry_point:Some("comparison_test"),compilation_options:Default::default(),cache:None});
        let binding=r.device.create_bind_group(&wgpu::BindGroupDescriptor {label:Some("tracked one-pixel actual output"),layout:&pipeline.get_bind_group_layout(0),entries:&[
            wgpu::BindGroupEntry {binding:0,resource:wgpu::BindingResource::Buffer(wgpu::BufferBinding {buffer:&r.style_buffer,offset:0,size:NonZeroU64::new(mem::size_of::<StyleGpu>() as u64)})},
            wgpu::BindGroupEntry {binding:1,resource:wgpu::BindingResource::TextureView(&view)},
            wgpu::BindGroupEntry {binding:3,resource:flags.as_entire_binding()},
        ]});
        let mut encoder=submission::CommandEncoder::new(&r.device,&Default::default());encoder.clear_buffer(&flags,16,None);
        {let mut pass=encoder.begin_compute_pass(&Default::default());pass.set_pipeline(&pipeline);pass.set_bind_group(0,&binding,&[]);pass.dispatch_workgroups(1,1,1);}
        encoder.submit(&r.queue);
        let actual=pollster::block_on(crate::local_tone::read_buffer_async(&r.device,&r.queue,&flags)).unwrap();
        assert_eq!(u32::from_le_bytes(actual[16..20].try_into().unwrap()),dirty,"{old:?}â†’{new:?} must compare exact bits");
        let bytes=crate::layer_tests::page_bytes(&r,&texture);
        assert_eq!(&bytes[..16],new.into_iter().flat_map(f32::to_le_bytes).collect::<Vec<_>>(),"tracked store must preserve exact RGBA32F");
    }
}

#[test]
fn source_only_dry_updates_reach_the_next_prediction_and_display() {
    let extent=[517,259];
    for preset in [DefaultBrushPreset::Pencil,DefaultBrushPreset::PointyPencil,DefaultBrushPreset::ShadingPencil,DefaultBrushPreset::Charcoal,DefaultBrushPreset::Chalk,DefaultBrushPreset::PastelBlock,DefaultBrushPreset::Crayon] {for mode in [DabMode::Paint,DabMode::Erase] {for readonly in [false,true] {for opacity in [1.,0.5] {
        let mut doc=document_at(extent);composition_mut(&mut doc).blend=layer_core::BlendSpace::Perceptual;
        let target=source_at(&doc,0);
        let mut view=crate::test_support::view(extent);view.document_to_surface=[0.25,0.,0.,0.25,0.,0.];
        let frame=FramePacket {view,blend_space:layer_core::BlendSpace::Perceptual,composite_all:false,..packet(doc.scene(),extent)};
        let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut reference=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        if readonly {crate::test_support::write_only_dry_material(&mut r);crate::test_support::write_only_dry_material(&mut reference);}
        for backend in [&mut r,&mut reference] {crate::test_support::submit_ready(backend, frame).unwrap();}
        let mut style=crate::layer_tests::preset_style(preset);style.mode=mode;style.blend_space=frame.blend_space;style.opacity=opacity;
        let dry=style.contact.unwrap().dry.unwrap();let relief=dry.pose(0.85).relief;
        let mut dab=crate::tests::test_dab([125.5,127.5],[0.031,0.13,0.29,0.63],0.8);
        dab.radii=[32.,21.];dab.previous=[32.,21.,1.,0.];dab.motion=[4.,1.];
        dab.contact=[0.7,relief[0],relief[1],relief[2]];dab.previous_contact=dab.contact;
        let mut batch=dab_batch(target,style,dab.bounds());batch.stroke_end=false;
        for backend in [&mut r,&mut reference] {crate::test_support::submit_ready(backend, FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),..frame}).unwrap();}
        batch.kind=DabBatchKind::Preview;batch.stroke_start=false;
        for (step,position) in [[133.5,127.5],[133.5,127.5],[143.5,133.5],[143.5,133.5],[256.5,131.5],[143.5,133.5]].into_iter().enumerate() {
            dab.center=layer_core::Point {x:position[0],y:position[1]};
            if step==2 {dab.radii=[12.,10.];dab.previous[..2].copy_from_slice(&dab.radii);}
            if step==3 {dab.radii=[40.,28.];dab.previous[..2].copy_from_slice(&dab.radii);dab.contact[0]=0.35;dab.previous_contact=dab.contact;}
            batch.damage=dab.bounds();
            if step==2 {
                let mut committed=dab;committed.center=layer_core::Point {x:210.5,y:60.5};
                let mut persistent=batch.clone();persistent.kind=DabBatchKind::Persistent;persistent.damage=committed.bounds();
                for backend in [&mut r,&mut reference] {crate::test_support::submit_ready(backend, FramePacket {dabs:std::slice::from_ref(&committed),dab_batches:std::slice::from_ref(&persistent),commit_rasters:false,..frame}).unwrap();}
            }
            if step==3 {
                let mut committed=dab;committed.center=layer_core::Point {x:211.5,y:61.5};
                let mut persistent=batch.clone();persistent.kind=DabBatchKind::Persistent;persistent.first_dab=0;persistent.damage=committed.bounds();
                let mut prediction=batch.clone();prediction.first_dab=1;
                for (backend,cold) in [(&mut r,false),(&mut reference,true)] {
                    crate::test_support::submit_ready(backend, FramePacket {dabs:&[committed,dab],dab_batches:&[persistent.clone(),prediction.clone()],composite_all:cold,..frame}).unwrap();
                }
            } else {
                let current=FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),..frame};
                crate::test_support::submit_ready(&mut r, current).unwrap();crate::test_support::submit_ready(&mut reference, FramePacket {composite_all:true,..current}).unwrap();
            }
            r.wait_idle().unwrap();reference.wait_idle().unwrap();
            assert!(r.preview_level > 0, "dry relief keeps a reduced prediction at full and partial opacity");assert!(!r.preview_contribution);
            let footprint = &r.preview_layers.get(&target).unwrap().footprint;
            for page in r.preview_pages_for(target) {
                if !footprint.contains(&page.coordinate) {continue;}
                let prediction=prediction_color(&r,target,page.coordinate);let oracle=prediction_color(&reference,target,page.coordinate);
                assert_eq!(crate::layer_tests::page_bytes(&r,&prediction.value().texture),crate::layer_tests::page_bytes(&reference,&oracle.value().texture),"{preset:?} {mode:?} readonly={readonly} step{step} page{:?}",page.coordinate);
            }
            assert_pixels_equal(&display_pixels(&r),&display_pixels(&reference),r.scale_display.as_ref().unwrap().plan.size[0],(preset,mode,readonly,opacity,step));
        }
    }}}}
}

#[test]
fn textured_pen_effect_scene_preview_contribution_reduces_cancels_and_matches_commit() {
    let (extent, blend) = ([517, 259], layer_core::BlendSpace::Perceptual);
    fn send(r: &mut WgpuRasterizer, d: &Document, dabs: &[Dab], batches: &[DabBatch]) {
        let mut f = FramePacket { composite_all: false, blend_space: layer_core::BlendSpace::Perceptual, dabs, dab_batches: batches, ..packet(d.scene(), [517, 259]) };
        f.view = layer_render::ViewState { width_px: 130, height_px: 65, document_to_surface: [0.25, 0., 0., 0.25, 0., 0.] };
        submit_published(r, f);
    }
    let make = || {
        let mut doc = document_at(extent);
        composition_mut(&mut doc).blend = blend;
        paint_mut(&mut doc, 0).base = Some(layer_core::authored::PaintBase::new(rgba8_source(extent, |x, y| [(x % 251) as u8, (y % 239) as u8, 173, 211]).into()));
        let target = source_at(&doc, 0);
        attach_filter(&mut doc, "threshold");
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        send(&mut r, &doc, &[], &[]);
        (doc, target, r)
    };
    let ((doc, target, mut r), (ref_doc, ref_target, mut reference)) = (make(), make());
    let mut style = crate::layer_tests::preset_style(DefaultBrushPreset::BrushedInk); style.blend_space = blend;
    let dab_at = |c: [f32; 2], m: [f32; 2], t: f32| {
        let mut d = crate::tests::test_dab(c, [0.05, 0.12, 0.35, 1.], 1.);
        d.radii = [26., 19.]; d.previous = [26., 19., 1., 0.]; d.motion = m;
        d.contact = [0.8, 0., t, 7.]; d.previous_contact = [0.8, 0., (t - m[0].hypot(m[1])).max(0.), 7.]; d
    };
    let (first, last) = (dab_at([140.5, 128.5], [16., 4.], 20.), dab_at([176.5, 136.5], [18., 4.], 40.));
    let batch = |t, kind, d: &Dab, [s, e]: [bool; 2]| DabBatch { kind, stroke_id: StrokeId(9), dab_count: 1, stroke_start: s, stroke_end: e, ..dab_batch(t, style.clone(), d.bounds()) };
    send(&mut r, &doc, &[first], &[batch(target, DabBatchKind::Persistent, &first, [true, false])]);
    send(&mut reference, &ref_doc, &[first], &[batch(ref_target, DabBatchKind::Persistent, &first, [true, false])]);
    let (committed, display_before) = (r.readback_srgb_rgba8().unwrap(), display_pixels(&r));
    let preview = batch(target, DabBatchKind::Preview, &last, [false, false]);
    send(&mut r, &doc, &[last], std::slice::from_ref(&preview));
    assert!(r.preview_level > 0 && r.preview_contribution && r.compact_preview_contribution(&preview));
    assert!(r.preview_pages_for(target).iter().all(|p| p.active().size().width < PAGE_SIZE) && display_pixels(&r) != display_before);
    let exact = r.readback_srgb_rgba8().unwrap();
    send(&mut r, &doc, &[], &[]);
    assert_eq!((r.readback_srgb_rgba8().unwrap(), display_pixels(&r)), (committed, display_before));
    send(&mut r, &doc, &[last], &[batch(target, DabBatchKind::Persistent, &last, [false, true])]);
    send(&mut reference, &ref_doc, &[last], &[batch(ref_target, DabBatchKind::Persistent, &last, [false, true])]);
    let accepted = r.readback_srgb_rgba8().unwrap();
    assert_eq!((&accepted, &accepted), (&exact, &reference.readback_srgb_rgba8().unwrap()));
}

#[test]
fn partial_opacity_dry_relief_under_native_effect_keeps_native_prediction() {
    let (extent, blend) = ([517, 259], layer_core::BlendSpace::Perceptual);
    let send = |r: &mut WgpuRasterizer, d: &Document, dabs: &[Dab], batches: &[DabBatch], cold: bool| {
        let mut f = FramePacket { composite_all: cold, blend_space: blend, dabs, dab_batches: batches, ..packet(d.scene(), extent) };
        f.view = layer_render::ViewState { width_px: 130, height_px: 65, document_to_surface: [0.25, 0., 0., 0.25, 0., 0.] };
        submit_published(r, f);
    };
    let make = || {
        let mut doc = document_at(extent);
        composition_mut(&mut doc).blend = blend;
        paint_mut(&mut doc, 0).base = Some(layer_core::authored::PaintBase::new(rgba8_source(extent, |x, y| [(x % 251) as u8, (y % 239) as u8, 173, 211]).into()));
        let target = source_at(&doc, 0);
        attach_filter(&mut doc, "threshold");
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        send(&mut r, &doc, &[], &[], false);
        (doc, target, r)
    };
    let ((doc, target, mut r), (ref_doc, ref_target, mut reference)) = (make(), make());
    let mut style = crate::layer_tests::preset_style(DefaultBrushPreset::Pencil);
    style.opacity = 0.64;
    style.blend_space = blend;
    let relief = style.contact.unwrap().dry.unwrap().pose(0.85).relief;
    let dab_at = |c: [f32; 2], m: [f32; 2]| {
        let mut d = crate::tests::test_dab(c, [0.05, 0.12, 0.35, 1.], 1.);
        d.radii = [26., 19.];
        d.previous = [26., 19., 1., 0.];
        d.motion = m;
        d.flow = 0.76;
        d.contact = [0.7, relief[0], relief[1], relief[2]];
        d.previous_contact = d.contact;
        d
    };
    let (first, last) = (dab_at([140.5, 128.5], [16., 4.]), dab_at([176.5, 136.5], [18., 4.]));
    let batch = |t, kind, d: &Dab, [s, e]: [bool; 2]| DabBatch {
        kind,
        stroke_id: StrokeId(9),
        dab_count: 1,
        stroke_start: s,
        stroke_end: e,
        ..dab_batch(t, style.clone(), d.bounds())
    };
    send(&mut r, &doc, &[first], &[batch(target, DabBatchKind::Persistent, &first, [true, false])], false);
    send(&mut reference, &ref_doc, &[first], &[batch(ref_target, DabBatchKind::Persistent, &first, [true, false])], true);
    let preview = batch(target, DabBatchKind::Preview, &last, [false, false]);
    send(&mut r, &doc, &[last], std::slice::from_ref(&preview), false);
    send(&mut reference, &ref_doc, &[last], &[batch(ref_target, DabBatchKind::Preview, &last, [false, false])], true);
    assert_eq!(r.preview_level, 0);
    assert!(!r.preview_contribution);
    assert_pixels_equal(&display_pixels(&r), &display_pixels(&reference), r.scale_display.as_ref().unwrap().plan.size[0], "partial dry relief under native effect");
}

#[test]
fn multiply_and_edged_analytic_contacts_predict_at_reduced_level_and_preserve_committed_stroke_edges() {
    use layer_core::DefaultBrushPreset::{DryChiselMarker, FloodedReedPen, PermanentFineMarker};

    let extent = [1024, 1024];
    let view = layer_render::ViewState { width_px: 256, height_px: 256, document_to_surface: [0.25, 0., 0., 0.25, 0., 0.] };
    let send = |r: &mut WgpuRasterizer, d: &Document, dabs: &[Dab], batches: &[DabBatch], cold: bool| {
        let mut f = FramePacket { composite_all: cold, blend_space: layer_core::BlendSpace::Perceptual, dabs, dab_batches: batches, ..packet(d.scene(), extent) };
        f.view = view;
        submit_published(r, f);
    };

    for preset in [FloodedReedPen, PermanentFineMarker, DryChiselMarker] {
        let make = || {
            let mut doc = document_at(extent);
            composition_mut(&mut doc).blend = layer_core::BlendSpace::Perceptual;
            paint_mut(&mut doc, 0).base = Some(layer_core::authored::PaintBase::new(
                rgba8_source(extent, |x, y| [((x * 3 + 120) % 240) as u8, ((y * 5 + 90) % 240) as u8, 210, 255]).into(),
            ));
            let target = source_at(&doc, 0);
            let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
            send(&mut r, &doc, &[], &[], false);
            (doc, target, r)
        };
        let ((doc, target, mut r), (ref_doc, ref_target, mut reference)) = (make(), make());
        reference.test.reference = true;
        send(&mut reference, &ref_doc, &[], &[], true);

        let mut style = crate::layer_tests::preset_style(preset);
        style.blend_space = layer_core::BlendSpace::Perceptual;
        let angle = -0.6f32;
        let (sin, cos) = angle.sin_cos();
        let make_dab = |x: f32, y: f32, motion: [f32; 2], dist: f32| Dab {
            center: layer_core::Point { x, y },
            radii: [220., 80.],
            rotation: [cos, sin],
            motion,
            previous: [220., 80., cos, sin],
            contact: [0.85, 0., dist, 0.],
            previous_contact: [0.85, 0., (dist - motion[0].hypot(motion[1])).max(0.), 0.],
            ..crate::tests::test_dab([x, y], [0.18, 0.34, 0.62, 1.], 0.95)
        };
        let first = make_dab(260.5, 260.5, [40., -30.], 40.);
        let pred_a = make_dab(780.5, 630.5, [60., -50.], 240.);
        let pred_b = make_dab(840.5, 580.5, [60., -50.], 300.);

        let persistent_first = DabBatch {
            kind: DabBatchKind::Persistent,
            stroke_id: StrokeId(31),
            dab_count: 1,
            stroke_start: true,
            stroke_end: false,
            ..dab_batch(target, style.clone(), first.bounds())
        };
        send(&mut r, &doc, &[first], std::slice::from_ref(&persistent_first), false);
        send(&mut reference, &ref_doc, &[first], &[DabBatch { target: ref_target, ..persistent_first }], true);

        let before_preview_display = display_pixels(&r);
        let before_preview_rgba = r.readback_srgb_rgba8().unwrap();
        let preview_dabs = [pred_a, pred_b];
        let preview_damage = pred_a.bounds().union(pred_b.bounds());
        let preview_batch = DabBatch {
            kind: DabBatchKind::Preview,
            stroke_id: StrokeId(31),
            dab_count: preview_dabs.len() as u32,
            stroke_start: false,
            stroke_end: false,
            ..dab_batch(target, style.clone(), preview_damage)
        };
        send(&mut r, &doc, &preview_dabs, &[preview_batch], false);
        assert!(r.preview_level > 0, "{preset:?} must predict at reduced display level");
        assert!(!r.preview_contribution, "{preset:?} must not use normal preview contribution");
        let preview_pages = r.preview_pages_for(target);
        assert!(!preview_pages.is_empty());
        assert!(preview_pages.iter().all(|p| p.active().size().width < PAGE_SIZE), "{preset:?} preview pages are reduced");
        if preset == FloodedReedPen {
            let rect_pages = crate::page_coordinates(crate::pixel_rect(preview_damage, extent)).count();
            assert!(r.preview_layers[&target].footprint.len() < rect_pages, "edged preview stays sparse ({} < {rect_pages})", r.preview_layers[&target].footprint.len());
        }
        assert_ne!(display_pixels(&r), before_preview_display, "{preset:?} reduced preview is visible");

        send(&mut r, &doc, &[], &[], false);
        assert_eq!(display_pixels(&r), before_preview_display, "{preset:?} cancel restores display");
        assert_eq!(r.readback_srgb_rgba8().unwrap(), before_preview_rgba, "{preset:?} cancel restores exact pixels");

        let before_end_rgba = r.readback_srgb_rgba8().unwrap();
        let commit_tail = DabBatch {
            kind: DabBatchKind::Persistent,
            stroke_id: StrokeId(31),
            dab_count: preview_dabs.len() as u32,
            stroke_start: false,
            stroke_end: false,
            ..dab_batch(target, style.clone(), preview_damage)
        };
        send(&mut r, &doc, &preview_dabs, std::slice::from_ref(&commit_tail), false);
        send(&mut reference, &ref_doc, &preview_dabs, &[DabBatch { target: ref_target, ..commit_tail }], true);
        let pre_edge_rgba = r.readback_srgb_rgba8().unwrap();
        assert_eq!(pre_edge_rgba, reference.readback_srgb_rgba8().unwrap(), "{preset:?} accepted tail matches native reference before edge");

        let zero_dab_end = DabBatch {
            kind: DabBatchKind::Persistent,
            stroke_id: StrokeId(31),
            dab_count: 0,
            stroke_start: false,
            stroke_end: true,
            ..dab_batch(target, style.clone(), layer_core::Rect::EMPTY)
        };
        send(&mut r, &doc, &[], std::slice::from_ref(&zero_dab_end), false);
        send(&mut reference, &ref_doc, &[], &[DabBatch { target: ref_target, ..zero_dab_end }], true);
        let committed_rgba = r.readback_srgb_rgba8().unwrap();
        assert_eq!(committed_rgba, reference.readback_srgb_rgba8().unwrap(), "{preset:?} committed paint matches native reference");
        if preset == FloodedReedPen {
            let earlier_changed = (0..512usize).any(|y| (0..512usize).any(|x| {
                let i = (y * 1024 + x) * 4;
                committed_rgba[i..i + 4] != pre_edge_rgba[i..i + 4]
            }));
            assert!(earlier_changed && pre_edge_rgba != before_end_rgba, "FloodedReedPen zero-dab stroke_end isolates post-stroke edge on earlier pages");
        }
    }

    let make_effect = || {
        let mut doc = document_at(extent);
        composition_mut(&mut doc).blend = layer_core::BlendSpace::Perceptual;
        let target = source_at(&doc, 0);
        attach_filter(&mut doc, "threshold");
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        send(&mut r, &doc, &[], &[], false);
        (doc, target, r)
    };
    let ((doc, target, mut r), (ref_doc, ref_target, mut reference)) = (make_effect(), make_effect());
    let mut style = crate::layer_tests::preset_style(FloodedReedPen);
    style.blend_space = layer_core::BlendSpace::Perceptual;
    let d = crate::tests::test_dab([300.5, 300.5], [0.1, 0.2, 0.4, 1.], 0.9);
    let preview = DabBatch {
        kind: DabBatchKind::Preview,
        stroke_id: StrokeId(32),
        dab_count: 1,
        stroke_start: true,
        stroke_end: false,
        ..dab_batch(target, style.clone(), d.bounds())
    };
    send(&mut r, &doc, &[d], std::slice::from_ref(&preview), false);
    send(&mut reference, &ref_doc, &[d], &[DabBatch { target: ref_target, ..preview }], true);
    assert_eq!(r.preview_level, 0);
    assert!(!r.preview_contribution);
    assert_pixels_equal(&display_pixels(&r), &display_pixels(&reference), r.scale_display.as_ref().unwrap().plan.size[0], "FloodedReedPen under native effect");
}

fn check_linear_preview_matches_acceptance(
    reduction: Option<layer_core::color::ColorReduction>,
    base: impl Fn(u32, u32) -> [u8; 4],
    style: layer_render::DabStyle,
    dab: Dab,
    label: &str,
) -> [Vec<[f32; 4]>; 3] {
    let extent = [1024, 1024];
    let view = layer_render::ViewState { width_px: 256, height_px: 256, document_to_surface: [0.25, 0., 0., 0.25, 0., 0.] };
    let mut doc = document_at(extent);
    composition_mut(&mut doc).blend = layer_core::BlendSpace::Linear;
    let occurrence = doc.working.occurrence.unwrap();
    doc.artwork.occurrences.get_mut(occurrence).unwrap().color_reduction = reduction;
    paint_mut(&mut doc, 0).base = Some(layer_core::authored::PaintBase::new(rgba8_source(extent, base).into()));
    let target = source_at(&doc, 0);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let send = |r: &mut WgpuRasterizer, dabs: &[Dab], batches: &[DabBatch]| {
        let mut f = FramePacket { composite_all: false, blend_space: layer_core::BlendSpace::Linear, dabs, dab_batches: batches, ..packet(doc.scene(), extent) };
        f.view = view;
        submit_published(r, f);
    };
    send(&mut r, &[], &[]);
    let initial = display_pixels(&r);
    let preview = DabBatch {
        kind: DabBatchKind::Preview,
        stroke_id: StrokeId(51),
        dab_count: 1,
        stroke_start: true,
        stroke_end: false,
        ..dab_batch(target, style.clone(), dab.bounds())
    };
    send(&mut r, std::slice::from_ref(&dab), std::slice::from_ref(&preview));
    let previewed = display_pixels(&r);
    let preview_level = r.preview_level;
    let commit = DabBatch {
        kind: DabBatchKind::Persistent,
        stroke_id: StrokeId(51),
        dab_count: 1,
        stroke_start: true,
        stroke_end: true,
        ..dab_batch(target, style, dab.bounds())
    };
    send(&mut r, std::slice::from_ref(&dab), std::slice::from_ref(&commit));
    let accepted = display_pixels(&r);
    assert_pixels_equal(&previewed, &accepted, r.scale_display.as_ref().unwrap().plan.size[0], label);
    assert_eq!(preview_level, 0, "{label}: preview must stay native");
    [initial, previewed, accepted]
}

fn checker_case_inputs(blend_mode: BrushBlendMode, color: [f32; 4]) -> (layer_render::DabStyle, Dab) {
    let mut style = crate::layer_tests::preset_style(DefaultBrushPreset::GPen);
    style.blend_space = layer_core::BlendSpace::Linear;
    style.opacity = 1.0;
    style.rendering.blend_mode = blend_mode;
    style.rendering.accumulation = BrushAccumulation::Uniform;
    style.rendering.edge_after_stroke = false;
    let dab = Dab {
        center: layer_core::Point { x: 512.5, y: 512.5 },
        radii: [96., 96.],
        rotation: [1., 0.],
        previous: [96., 96., 1., 0.],
        hardness: 1.0,
        contact: [1., 0., 0., 0.],
        previous_contact: [1., 0., 0., 0.],
        ..crate::tests::test_dab([512.5, 512.5], color, 1.0)
    };
    (style, dab)
}

#[test]
fn checker_difference_keeps_native_preview_matching_acceptance() {
    let checker = |x: u32, y: u32| if (x + y).is_multiple_of(2) { [0, 0, 0, 255] } else { [255, 255, 255, 255] };
    let (style, dab) = checker_case_inputs(BrushBlendMode::Difference, [0.5, 0.5, 0.5, 1.0]);
    let [_, preview_diff, accepted_diff] = check_linear_preview_matches_acceptance(
        None,
        checker,
        style,
        dab,
        "FullColor Difference 0.5 gray over 1px checker",
    );
    let center = preview_diff[128 * 256 + 128];
    assert!((center[0] - 0.5).abs() < 0.05 && (accepted_diff[128 * 256 + 128][0] - 0.5).abs() < 0.05, "Difference center stays ~0.5: {center:?}");
}

#[test]
fn two_tone_multiply_keeps_native_preview_matching_acceptance() {
    let checker = |x: u32, y: u32| if (x + y).is_multiple_of(2) { [0, 0, 0, 255] } else { [255, 255, 255, 255] };
    let (style, dab) = checker_case_inputs(BrushBlendMode::Multiply, [1.0, 1.0, 1.0, 1.0]);
    let [initial_tt, preview_tt, _] = check_linear_preview_matches_acceptance(
        Some(layer_core::color::ColorReduction::TwoTone(Default::default())),
        checker,
        style,
        dab,
        "TwoTone Multiply white over 1px checker",
    );
    assert_pixels_equal(&preview_tt, &initial_tt, 256, "TwoTone white Multiply must not flash");
}

#[test]
fn sub_block_thin_multiply_span_keeps_native_preview_without_acceptance_jump() {
    let mut style = crate::layer_tests::preset_style(DefaultBrushPreset::GPen);
    style.contact = Some(layer_core::BrushContact::default());
    style.blend_space = layer_core::BlendSpace::Linear;
    style.opacity = 1.0;
    style.rendering.blend_mode = BrushBlendMode::Multiply;
    style.rendering.accumulation = BrushAccumulation::Uniform;
    style.rendering.edge_after_stroke = false;
    let dab = Dab {
        center: layer_core::Point { x: 764.5, y: 512.5 },
        radii: [0.5, 0.5],
        rotation: [1., 0.],
        motion: [504., 0.],
        previous: [0.5, 0.5, 1., 0.],
        hardness: 1.0,
        contact: [1., 0., 0., 0.],
        previous_contact: [1., 0., 0., 0.],
        ..crate::tests::test_dab([764.5, 512.5], [0., 0., 0., 1.], 1.0)
    };
    let [_, previewed, accepted] = check_linear_preview_matches_acceptance(
        None,
        |_, _| [255, 255, 255, 255],
        style,
        dab,
        "thin Multiply radius 0.5 span at y=4k+0.5",
    );
    let mid = previewed[128 * 256 + 128];
    assert!(mid[0] < 0.85 && accepted[128 * 256 + 128][0] < 0.85, "thin span darkens preview and commit alike: {mid:?}");
}

#[test]
fn split_persistent_edged_packet_reserves_earlier_companions_and_matches_merged_and_separate() {
    let extent = [1024, 1024];
    let make = || {
        let mut doc = document_at(extent);
        composition_mut(&mut doc).blend = layer_core::BlendSpace::Perceptual;
        let target = source_at(&doc, 0);
        let r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        assert!(r.pipelines.dry_material.in_place());
        (doc, target, r)
    };
    let mut style = crate::layer_tests::preset_style(DefaultBrushPreset::FloodedReedPen);
    style.blend_space = layer_core::BlendSpace::Perceptual;
    let swept = |from: [f32; 2], to: [f32; 2], steps: usize| -> Vec<Dab> {
        let mut prev = from;
        (1..=steps).map(|i| {
            let t = i as f32 / steps as f32;
            let cur = [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t];
            let motion = [cur[0] - prev[0], cur[1] - prev[1]];
            prev = cur;
            Dab {
                center: layer_core::Point { x: cur[0], y: cur[1] },
                radii: [8., 8.],
                rotation: [1., 0.],
                motion,
                previous: [8., 8., 1., 0.],
                contact: [0.9, 0., 0., 0.],
                previous_contact: [0.9, 0., 0., 0.],
                ..crate::tests::test_dab(cur, [0.18, 0.34, 0.62, 1.], 0.95)
            }
        }).collect()
    };
    let leg1 = swept([64., 832.], [64., 64.], 12);
    let leg2 = swept([64., 64.], [832., 832.], 12);
    let union = |dabs: &[Dab]| dabs.iter().fold(layer_core::Rect::EMPTY, |r, d| r.union(d.bounds()));
    let all_dabs: Vec<Dab> = leg1.iter().chain(&leg2).copied().collect();

    let read_pages = |r: &WgpuRasterizer, target: SourceTarget| {
        let layer = r.paint_layers.iter().find(|l| l.id == target).unwrap();
        let mut pages: Vec<_> = layer.pages.iter().map(|p| {
            let expected = r.current_raster_version(target, RasterPlane::Color, p.coordinate).unwrap();
            (p.coordinate, crate::layer_tests::page_bytes(r, &p.active().read(expected, None).unwrap().value().texture))
        }).collect();
        pages.sort_by_key(|(c, _)| *c);
        pages
    };
    let submit = |r: &mut WgpuRasterizer, doc: &Document, dabs: &[Dab], batches: &[DabBatch]| {
        crate::test_support::submit_ready(r, FramePacket {
            blend_space: layer_core::BlendSpace::Perceptual,
            dabs,
            dab_batches: batches,
            ..packet(doc.scene(), extent)
        }).unwrap();
    };

    let (split_doc, split_target, mut split_r) = make();
    let b1 = DabBatch {
        kind: DabBatchKind::Persistent,
        stroke_id: StrokeId(41),
        first_dab: 0,
        dab_count: leg1.len() as u32,
        stroke_start: true,
        stroke_end: false,
        ..dab_batch(split_target, style.clone(), union(&leg1))
    };
    let b2 = DabBatch {
        kind: DabBatchKind::Persistent,
        stroke_id: StrokeId(41),
        first_dab: leg1.len() as u32,
        dab_count: leg2.len() as u32,
        stroke_start: false,
        stroke_end: true,
        ..dab_batch(split_target, style.clone(), union(&leg2))
    };
    let before = crate::test_support::PassCounts::snapshot();
    submit(&mut split_r, &split_doc, &all_dabs, &[b1.clone(), b2.clone()]);
    let delta = crate::test_support::PassCounts::snapshot().delta(before);
    assert_eq!(delta.raster_output_misses, 0, "split persistent edged packet must have zero output misses");
    let split_pages = read_pages(&split_r, split_target);
    let split_rgba = split_r.readback_srgb_rgba8().unwrap();

    let (merged_doc, merged_target, mut merged_r) = make();
    let merged_batch = DabBatch {
        kind: DabBatchKind::Persistent,
        stroke_id: StrokeId(41),
        first_dab: 0,
        dab_count: all_dabs.len() as u32,
        stroke_start: true,
        stroke_end: true,
        ..dab_batch(merged_target, style.clone(), union(&all_dabs))
    };
    submit(&mut merged_r, &merged_doc, &all_dabs, std::slice::from_ref(&merged_batch));
    let merged_pages = read_pages(&merged_r, merged_target);
    let merged_rgba = merged_r.readback_srgb_rgba8().unwrap();

    let (sep_doc, sep_target, mut sep_r) = make();
    let sep_b1 = DabBatch { target: sep_target, ..b1 };
    let sep_b2 = DabBatch { target: sep_target, first_dab: 0, ..b2 };
    submit(&mut sep_r, &sep_doc, &leg1, std::slice::from_ref(&sep_b1));
    submit(&mut sep_r, &sep_doc, &leg2, std::slice::from_ref(&sep_b2));
    let sep_pages = read_pages(&sep_r, sep_target);
    let sep_rgba = sep_r.readback_srgb_rgba8().unwrap();

    let coords = |pages: &[([u32; 2], Vec<u8>)]| pages.iter().map(|(c, _)| *c).collect::<Vec<_>>();
    assert_eq!(coords(&split_pages), coords(&merged_pages), "split and merged must touch the same pages");
    assert_eq!(coords(&split_pages), coords(&sep_pages), "split and separate must touch the same pages");
    let max_diff = |a: &[([u32; 2], Vec<u8>)], b: &[([u32; 2], Vec<u8>)]| -> ([u32; 2], f32) {
        let mut worst = ([0, 0], 0.0f32);
        for ((c, pa), (_, pb)) in a.iter().zip(b) {
            for (fa, fb) in pa.as_chunks::<4>().0.iter().zip(pb.as_chunks::<4>().0) {
                let d = (f32::from_le_bytes(*fa) - f32::from_le_bytes(*fb)).abs();
                if d > worst.1 { worst = (*c, d); }
            }
        }
        worst
    };
    assert_eq!(split_pages, sep_pages, "split packet must match separate raw pages bit for bit: worst={:?}", max_diff(&split_pages, &sep_pages));
    assert_eq!(split_rgba, sep_rgba, "split packet must match separate RGBA");
    let worst_merged = max_diff(&split_pages, &merged_pages);
    assert!(worst_merged.1 <= 1e-5, "split packet must match merged raw pages: worst={worst_merged:?}");
    assert_eq!(split_rgba, merged_rgba, "split packet must match merged RGBA");

    let (unedged_doc, unedged_target, mut unedged_r) = make();
    let mut unedged_style = style;
    unedged_style.rendering.edge_after_stroke = false;
    let unedged_batch = DabBatch { target: unedged_target, style: unedged_style, ..merged_batch };
    submit(&mut unedged_r, &unedged_doc, &all_dabs, std::slice::from_ref(&unedged_batch));
    let unedged_pages = read_pages(&unedged_r, unedged_target);
    fn page_at(pages: &[([u32; 2], Vec<u8>)], coord: [u32; 2]) -> &[u8] {
        &pages.iter().find(|(c, _)| *c == coord).unwrap().1
    }
    assert_ne!(page_at(&split_pages, [0, 3]), page_at(&unedged_pages, [0, 3]), "post-stroke edge must run on earlier leg page [0, 3]");
    assert_ne!(page_at(&split_pages, [1, 1]), page_at(&unedged_pages, [1, 1]), "post-stroke edge must run across x/y=256 onto [1, 1]");
}
