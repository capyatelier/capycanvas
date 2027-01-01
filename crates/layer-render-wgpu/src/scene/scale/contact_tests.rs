use super::*;
use crate::test_support::max_error;

#[test]
fn an_area_touches_the_pages_it_overlaps() {
    let tiles=[[1,1],[2,1],[5,4],[9,9]].into_iter().collect::<std::collections::BTreeSet<_>>();
    let edges=[0,1,255,256,257,512,767,768,1281,2559,2560];
    for tiles in [Default::default(),tiles] {
        for area in edges.iter().flat_map(|x|edges.iter().map(move |y|[*x,*y])).flat_map(|[x,y]|[1,256,2000].map(|side|PixelRect::new(x,y,x+side,y+side))).chain([PixelRect::EMPTY]) {
            assert_eq!(super::super::contact::touches_any(area,&tiles),tiles.iter().any(|tile|!page_rect(*tile).intersect(area).is_empty()),"{area:?} {tiles:?}");
        }
    }
    let changed=page_coordinates(PixelRect::new(1024,0,16_384,16_384)).collect::<std::collections::BTreeSet<_>>();
    let mut probes=0;
    assert!(!super::super::contact::touches_where(PixelRect::new(3,3,200,200),&changed,|tile| {probes+=1;changed.contains(&tile)}));
    assert_eq!(probes,1);
}

fn stroke_batch(target:SourceTarget,dab:&layer_render::Dab,start:bool,end:bool)->layer_render::DabBatch {
    layer_render::DabBatch {stroke_start:start,stroke_end:end,..dab_batch(target,crate::layer_tests::preset_style(DefaultBrushPreset::GPen),dab.bounds())}
}
fn stroke_dab(x:f32,y:f32)->layer_render::Dab {let mut dab=crate::tests::test_dab([x,y],[0.9,0.1,0.3,1.],0.8);dab.radii=[40.;2];dab}

fn view_at(extent:[u32;2],divisor:u32)->layer_render::ViewState {
    let mut view=crate::test_support::view([extent[0]/divisor,extent[1]/divisor]);
    view.document_to_surface=[1./divisor as f32,0.,0.,1./divisor as f32,0.,0.];view
}
fn renderer(doc:&layer_core::Document)->WgpuRasterizer {
    let mut r=crate::memory::memory_tests::renderer(doc.composition().color,Default::default()).unwrap();
    layer_render::CanvasRenderer::set_working_layer(&mut r,doc.working.occurrence);r
}

fn submit_decoded(r:&mut WgpuRasterizer,frame:FramePacket<'_>) {
    crate::test_support::submit_ready(r,frame).unwrap();
    let idle=FramePacket {dabs:&[],dab_batches:&[],..frame};
    crate::test_support::wait_until("the tiles a stroke's first frame reads are decoded",|| {
        let terms=r.outstanding_terms();
        if !terms.iter().any(|(term,_)|*term=="decodes") {return Ok(());}
        crate::test_support::submit_ready(r,idle).unwrap();
        Err(terms)
    });
}

#[expect(clippy::too_many_arguments,reason="Each contact case names its document, view, brush, dabs and renderer")]
fn each_contact_frame_matches_a_fresh_renderer(doc:&layer_core::Document,view:layer_render::ViewState,level:u32,preset:DefaultBrushPreset,dabs:&[layer_render::Dab],
    renderer:&dyn Fn(&layer_core::Document)->WgpuRasterizer,contact:std::ops::Range<usize>,compared:Option<PixelRect>,mut before:impl FnMut(&mut WgpuRasterizer,usize),
) {
    let extent=doc.composition().size;let target=doc.active_target().unwrap();
    let style=layer_render::DabStyle {blend_space:doc.composition().blend,..crate::layer_tests::preset_style(preset)};
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view;frame.blend_space=doc.composition().blend;
    let mut r=renderer(doc);layer_render::CanvasRenderer::set_working_layer(&mut r,doc.working.occurrence);
    crate::test_support::submit_settled(&mut r,frame);
    assert_eq!(r.scale_display.as_ref().unwrap().plan.level,level as i32);
    let batch=|dabs:&[layer_render::Dab],start:bool|layer_render::DabBatch {stroke_start:start,stroke_end:false,dab_count:dabs.len() as u32,
        damage:dabs.iter().map(|dab|dab.bounds()).reduce(|a,b|a.union(b)).unwrap(),..crate::test_support::dab_batch(target,style.clone(),dabs[0].bounds())};
    let mut held=None;
    for step in 0..dabs.len() {
        before(&mut r,step);
        let time=0.01*(step+1) as f32;
        let next=batch(&dabs[step..=step],step==0);
        let counts=crate::test_support::PassCounts::snapshot();
        let stroke=FramePacket {dabs:&dabs[step..=step],dab_batches:std::slice::from_ref(&next),time_seconds:time,..frame};
        if step==0 {submit_decoded(&mut r,stroke);}else {crate::test_support::submit_ready(&mut r,stroke).unwrap();}
        let counts=crate::test_support::PassCounts::snapshot().delta(counts);
        let id=r.scale_display.as_ref().unwrap().contact_id();
        if contact.contains(&step) {assert!(counts.unit_acceptances==0 && id.is_some() && id==held,"frame {step} composes in the contact begun before it: {counts:?}");}
        held=id;
        let mut fresh=renderer(doc);layer_render::CanvasRenderer::set_working_layer(&mut fresh,doc.working.occurrence);
        crate::test_support::submit_settled(&mut fresh,frame);
        let whole=batch(&dabs[..=step],true);
        submit_decoded(&mut fresh,FramePacket {dabs:&dabs[..=step],dab_batches:std::slice::from_ref(&whole),time_seconds:time,..frame});
        let (shown,expected)=(display_pixels(&r),display_pixels(&fresh));
        let error=match compared {
            Some(region)=>texels_inside(r.scale_display.as_ref().unwrap().plan,region).into_iter().map(|(_,index)|max_error(&shown[index..=index],&expected[index..=index])).fold(0f32,f32::max),
            None=>max_error(&shown,&expected),
        };
        assert!(error<1e-4,"contact frame {step} differs from a fresh renderer by {error}");
        assert!(r.has_presentable_frame(),"contact frame {step} presents");
    }
}
fn dabs(xs:&[f32],y:f32)->Vec<layer_render::Dab> {xs.iter().map(|x|stroke_dab(*x,y)).collect()}

#[test]
fn a_stroke_entering_a_new_level_page_mid_contact_matches_a_fresh_renderer() {
    let doc=document_at([2048,1024]);
    each_contact_frame_matches_a_fresh_renderer(&doc,view_at([2048,1024],4),2,DefaultBrushPreset::GPen,&dabs(&[880.,940.,1000.,1060.,1120.],500.),&renderer,1..5,None,|_,_|{});
}

#[test]
fn a_cell_revisited_later_in_the_same_contact_recomposes_and_matches_a_fresh_renderer() {
    let doc=document_at([2048,1024]);
    each_contact_frame_matches_a_fresh_renderer(&doc,view_at([2048,1024],1),0,DefaultBrushPreset::GPen,&dabs(&[1500.,300.,700.,320.,1520.],300.),&renderer,1..5,None,|_,_|{});
}

#[test]
fn a_stroke_on_an_offset_layer_crossing_a_level_page_edge_stays_in_contact_and_matches_a_fresh_renderer() {
    let mut doc=document_at([2048,1024]);
    let working=doc.working.occurrence.unwrap();doc.artwork.occurrences.get_mut(working).unwrap().offset=[3,5];
    each_contact_frame_matches_a_fresh_renderer(&doc,view_at([2048,1024],4),2,DefaultBrushPreset::GPen,&dabs(&[900.,960.,1000.,1040.],500.),&renderer,1..4,None,|_,_|{});
}

#[test]
fn a_stamp_stroke_on_a_moved_layer_shows_in_its_place_while_zoomed_out() {
    let extent=[2048,1024];
    for (preset,offset,divisor) in [(DefaultBrushPreset::Paintbrush,[-3,-5],2),(DefaultBrushPreset::Paintbrush,[300,5],8),(DefaultBrushPreset::WetRound,[-3,-5],2)] {
        let [unmoved,moved]=[[0;2],offset].map(|offset:[i64;2]| {
            let mut doc=document_at(extent);let paint=primary_paint(&doc);doc.artwork.paint.get_mut(paint).unwrap().base=None;
            let working=doc.working.occurrence.unwrap();doc.artwork.occurrences.get_mut(working).unwrap().offset=offset;
            let style=layer_render::DabStyle {blend_space:doc.composition().blend,..crate::layer_tests::preset_style(preset)};
            let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,divisor);frame.blend_space=doc.composition().blend;
            let mut r=renderer(&doc);crate::test_support::submit_settled(&mut r,frame);
            [900.,960.,1000.,1040.].iter().enumerate().map(|(step,x)| {
                let dabs=[stroke_dab(x-offset[0] as f32,500.-offset[1] as f32)];
                let batch=layer_render::DabBatch {stroke_start:step==0,stroke_end:false,..crate::test_support::dab_batch(doc.active_target().unwrap(),style.clone(),dabs[0].bounds())};
                submit_decoded(&mut r,FramePacket {dabs:&dabs,dab_batches:std::slice::from_ref(&batch),time_seconds:0.01*(step+1) as f32,..frame});
                display_pixels(&r)
            }).collect::<Vec<_>>()
        });
        assert_ne!(unmoved[1],unmoved[2]);
        for step in 1..unmoved.len() {assert_eq!(max_error(&moved[step],&unmoved[step]),0.,"{preset:?} on a layer moved by {offset:?}, zoomed to 1/{divisor}, picture {step}");}
    }
}

#[test]
fn a_contact_picture_after_a_skipped_one_reports_the_paint_of_both() {
    let extent=[1024,512];let doc=document_at(extent);let target=primary_target(&doc);
    let style=crate::layer_tests::preset_style(DefaultBrushPreset::Paintbrush);
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,1);
    let mut r=renderer(&doc);crate::test_support::submit_settled(&mut r,frame);
    let mut revision=0;let mut owed=PixelRect::EMPTY;
    for (step,(center,commit_rasters)) in [([32.,32.],true),([224.,224.],false),([32.,96.],true),([32.,160.],true)].into_iter().enumerate() {
        let dab=layer_render::Dab {radii:[14.;2],..material_dab(center[0],center[1],&style)};
        let batch=layer_render::DabBatch {stroke_start:step==0,stroke_end:false,..crate::test_support::dab_batch(target,style.clone(),dab.bounds())};
        crate::test_support::submit_ready(&mut r,FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),commit_rasters,time_seconds:0.01*(step+1) as f32,..frame}).unwrap();
        owed=owed.union(crate::pixel_rect::pixel_rect(dab.bounds(),extent));
        if !commit_rasters {continue;}
        let damage=r.composite_damage_since(revision).unwrap_or(PixelRect::EMPTY);
        assert!(step==0 || damage.intersect(owed)==owed,"picture {step} reports {damage:?} for the paint in {owed:?}");
        assert!(step!=3 || damage.width()<PAGE_SIZE,"a picture after a shown one reports only its own paint, not {damage:?}");
        revision=r.composite_revision;owed=PixelRect::EMPTY;
    }
}

#[test]
fn a_stroke_on_a_layer_offset_off_the_page_grid_reduces_only_tiles_its_contact_declared() {
    let extent=[2048,2048];
    let mut doc=document_at(extent);
    let working=doc.working.occurrence.unwrap();doc.artwork.occurrences.get_mut(working).unwrap().offset=[-2,-1];
    let target=doc.active_target().unwrap();
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,2);
    let [mut r,mut twin]=[renderer(&doc),renderer(&doc)];
    for r in [&mut r,&mut twin] {crate::test_support::submit_settled(r,frame);}
    let xs=[1500.,1510.,1520.,1530.,1540.,1550.,1560.,1570.,1580.];
    let mut contact=false;
    for (step,x) in xs.iter().enumerate() {
        let dab=stroke_dab(*x,1200.);let batch=stroke_batch(target,&dab,step==0,step+1==xs.len());
        let next=FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),time_seconds:0.01*(step+1) as f32,..frame};
        crate::test_support::submit_ready(&mut twin,FramePacket {composite_all:true,..next}).unwrap();
        crate::test_support::submit_ready(&mut r,next).expect("a contact frame reads only tiles its contact declared");
        contact|=r.scale_display.as_ref().unwrap().contact_id().is_some();
    }
    assert!(contact,"the stroke enters contact");
    for r in [&mut r,&mut twin] {crate::test_support::submit_settled(r,frame);}
    let error=max_error(&display_pixels(&r),&display_pixels(&twin));
    assert!(error<1e-4,"the offset stroke keeps every dab: {error}");
}

#[test]
fn a_wet_stroke_ending_in_a_batch_off_its_layer_keeps_its_pages_when_the_next_preview_arrives() {
    let extent=[1024,1024];let doc=document_at(extent);let target=doc.active_target().unwrap();
    let style=crate::layer_tests::preset_style(DefaultBrushPreset::WetRound);
    let frame=FramePacket {composite_all:true,..packet(doc.scene(),extent)};
    let [mut r,mut twin]=[renderer(&doc),renderer(&doc)];
    for r in [&mut r,&mut twin] {crate::test_support::submit_settled(r,frame);}
    let wash=|x:f32,y:f32|layer_render::Dab {radii:[60.;2],material:[0.5,0.8,1.,0.8],..stroke_dab(x,y)};
    let dabs=[wash(128.,128.),wash(-4000.,-4000.),wash(900.,900.)];
    let batch=|kind,index:usize,stroke_end|layer_render::DabBatch {kind,first_dab:index as u32,stroke_start:index==0,stroke_end,
        ..crate::test_support::dab_batch(target,style.clone(),dabs[index].bounds())};
    let persistent=[batch(layer_render::DabBatchKind::Persistent,0,false),batch(layer_render::DabBatchKind::Persistent,1,true)];
    crate::test_support::submit_ready(&mut r,FramePacket {dabs:&dabs,dab_batches:&persistent,time_seconds:0.01,..frame}).unwrap();
    let single=[batch(layer_render::DabBatchKind::Persistent,0,true)];
    crate::test_support::submit_ready(&mut twin,FramePacket {dabs:&dabs,dab_batches:&single,time_seconds:0.01,..frame}).unwrap();
    let preview=[batch(layer_render::DabBatchKind::Preview,2,true)];
    for r in [&mut r,&mut twin] {
        crate::test_support::submit_ready(r,FramePacket {dabs:&dabs,dab_batches:&preview,time_seconds:0.02,..frame}).expect("the next preview keeps the committed pages");
        crate::test_support::submit_settled(r,FramePacket {time_seconds:0.03,..frame});
    }
    let error=max_error(&display_pixels(&r),&display_pixels(&twin));
    assert!(error<1e-4,"the stroke keeps the paint its first batch laid: {error}");
}

#[test]
fn store_pressure_mid_stroke_releases_the_contact_and_every_frame_matches_a_fresh_renderer() {
    let doc=document_at([1333,1000]);
    let mut view=crate::test_support::view([400,300]);view.document_to_surface=[0.29,0.,0.,0.29,0.,0.];
    let tight=|doc:&layer_core::Document|crate::memory::memory_tests::renderer(doc.composition().color,
        layer_core::DeviceMemoryFacts {budget_bytes:Some(256<<20),unified:true,..Default::default()}).unwrap();
    let mut large=dabs(&[400.,450.,500.,550.,600.,650.],500.);
    for dab in &mut large {dab.radii=[400.;2];}
    let (release,gate)=std::sync::mpsc::channel::<()>();let mut gate=Some(gate);let mut held=Vec::new();
    each_contact_frame_matches_a_fresh_renderer(&doc,view,1,DefaultBrushPreset::GPen,&large,&tight,1..3,None,|r,step| {
        let store=r.scene.as_ref().unwrap().scale_pages.clone();
        if step==3 {
            held=r.scale_display.as_ref().unwrap().gesture.as_ref().unwrap().pages.keys().cloned().collect();
            let (entered,ready)=std::sync::mpsc::channel();let gate=gate.take().unwrap();
            r.device.retirement_handle().run(move||{let _=entered.send(());let _=gate.recv_timeout(crate::READBACK_TIMEOUT);});
            ready.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
            let tier=store.lock().unwrap().tier();tier.set_limit(tier.used()/2,0);
        }
        if step==4 {
            let ended=r.scale_display.as_ref().unwrap().gesture.is_none();
            let pinned=held.iter().filter(|key|store.lock().unwrap().pinned(key)).count();
            release.send(()).unwrap();
            assert!(!held.is_empty(),"the contact holds its source pages");
            assert!(ended,"the frame that finds the Store over its limit ends the contact");
            assert_eq!(pinned,0,"that frame's completion releases every page the contact held, before the retirement actor runs");
        }
    });
}

#[test]
fn a_stroke_under_a_blur_and_a_layer_above_matches_a_fresh_renderer_in_every_contact_frame() {
    let extent=[1024,512];let mut doc=document_at(extent);let ink=doc.working.occurrence.unwrap();
    let above=paint_occurrence(&mut doc,"Above",Some(layer_core::color::source::rgba8_source(extent,|x,y|[90,(x/5) as u8,(y/3) as u8,110])));
    let blur=effect_occurrence(&mut doc,layer_core::EffectInstance::new(crate::tests::fixture("gaussian_blur").program()),"Blur");
    set_effect_value(&mut doc,blur,"sigma",layer_core::EffectValue::Number(12.));
    set_root_entries(&mut doc,vec![above,blur,ink]);
    each_contact_frame_matches_a_fresh_renderer(&doc,view_at(extent,1),0,DefaultBrushPreset::GPen,&dabs(&[200.,250.,500.,540.,580.],240.),&renderer,1..5,None,|_,_|{});
}

fn contact_frame(r:&mut WgpuRasterizer,frame:FramePacket<'_>,target:SourceTarget,x:f32,start:bool)->Option<Arc<crate::scene::SignatureFrame>> {
    let dab=stroke_dab(x,200.);let batch=stroke_batch(target,&dab,start,false);
    crate::test_support::submit_ready(r,FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),..frame}).unwrap();
    r.scene.as_ref().unwrap().scale_pages.lock().unwrap().expected().cloned()
}

#[test]
fn a_renderer_write_to_another_layer_mid_contact_ends_the_frozen_frame_and_shows_the_write() {
    let extent=[1024,512];let mut doc=document_at(extent);let ink=doc.working.occurrence.unwrap();let target=primary_target(&doc);
    let other=paint_occurrence(&mut doc,"Other",None);set_root_entries(&mut doc,vec![other,ink]);
    let other_target=doc.scene().source_target(other).unwrap();
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,1);
    let mut r=renderer(&doc);
    crate::test_support::submit_settled(&mut r,frame);
    let mut dab=stroke_dab(900.,400.);dab.radii=[60.;2];
    crate::test_support::submit_ready(&mut r,FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&stroke_batch(other_target,&dab,true,true)),..frame}).unwrap();
    crate::test_support::submit_settled(&mut r,frame);
    contact_frame(&mut r,frame,target,200.,true);
    let held=contact_frame(&mut r,frame,target,240.,false);
    assert!(Arc::ptr_eq(held.as_ref().unwrap(),contact_frame(&mut r,frame,target,280.,false).as_ref().unwrap()),"the contact holds its frame");
    let at=(300*extent[0]+800) as usize;let before=display_pixels(&r)[at];
    let bytes=(0..PAGE_SIZE*PAGE_SIZE).flat_map(|_|[0.1f32,0.8,0.2,1.]).flat_map(f32::to_le_bytes).collect::<Vec<_>>();
    crate::test_support::upload_layer_page(&mut r,doc.scene(),other_target,[3,1],&bytes);
    let after=contact_frame(&mut r,frame,target,320.,false);
    assert!(!Arc::ptr_eq(held.as_ref().unwrap(),after.as_ref().unwrap()),"a write to another layer ends the frozen frame");
    let pixel=display_pixels(&r)[at];
    assert!(pixel.iter().zip(before).any(|(after,before)|(after-before).abs()>0.05),"the view shows the other layer's write: {before:?} -> {pixel:?}");
}

#[test]
fn inspecting_a_mask_mid_contact_ends_the_frozen_frame() {
    let extent=[1024,512];let mut doc=document_at(extent);let ink=doc.working.occurrence.unwrap();let target=primary_target(&doc);
    coverage_mask(&mut doc,ink,[0,0],None);
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,1);
    let mut r=renderer(&doc);
    crate::test_support::submit_settled(&mut r,frame);
    contact_frame(&mut r,frame,target,200.,true);
    let held=contact_frame(&mut r,frame,target,240.,false);
    assert!(Arc::ptr_eq(held.as_ref().unwrap(),contact_frame(&mut r,frame,target,280.,false).as_ref().unwrap()),"the contact holds its frame");
    let inspected=contact_frame(&mut r,FramePacket {inspect_mask:Some(ink),..frame},target,320.,false);
    assert!(!Arc::ptr_eq(held.as_ref().unwrap(),inspected.as_ref().unwrap()),"inspecting the mask ends the frozen frame");
}

fn held_frame(r:&WgpuRasterizer)->Arc<crate::scene::SignatureFrame> {r.scene.as_ref().unwrap().scale_pages.lock().unwrap().expected().cloned().unwrap()}
fn stroke_frames(r:&mut WgpuRasterizer,frame:FramePacket<'_>,target:SourceTarget,dabs:&[layer_render::Dab],steps:std::ops::Range<usize>)->Vec<Arc<crate::scene::SignatureFrame>> {
    let style=crate::layer_tests::preset_style(DefaultBrushPreset::GPen);
    steps.map(|step| {
        let batch=layer_render::DabBatch {stroke_start:step==0,stroke_end:false,..crate::test_support::dab_batch(target,style.clone(),dabs[step].bounds())};
        crate::test_support::submit_ready(r,FramePacket {dabs:&dabs[step..=step],dab_batches:std::slice::from_ref(&batch),time_seconds:0.01*(step+1) as f32,..frame}).unwrap();
        held_frame(r)
    }).collect()
}
fn fresh_stroke(doc:&layer_core::Document,frame:FramePacket<'_>,target:SourceTarget,dabs:&[layer_render::Dab])->Vec<[f32;4]> {
    let mut fresh=renderer(doc);crate::test_support::submit_settled(&mut fresh,frame);
    let batch=layer_render::DabBatch {stroke_start:true,stroke_end:false,dab_count:dabs.len() as u32,damage:dabs.iter().map(|dab|dab.bounds()).reduce(|a,b|a.union(b)).unwrap(),
        ..crate::test_support::dab_batch(target,crate::layer_tests::preset_style(DefaultBrushPreset::GPen),dabs[0].bounds())};
    crate::test_support::submit_ready(&mut fresh,FramePacket {dabs,dab_batches:std::slice::from_ref(&batch),time_seconds:0.01*dabs.len() as f32,..frame}).unwrap();
    display_pixels(&fresh)
}

#[test]
fn a_mask_stroke_names_every_frame_and_each_frame_and_its_undo_match_a_fresh_renderer() {
    let extent=[1024,512];let mut doc=document_at(extent);let ink=doc.working.occurrence.unwrap();
    let mask=coverage_mask(&mut doc,ink,[0,0],None);doc.artwork.coverage.get_mut(mask).unwrap().default_coverage=0.;
    let target=SourceTarget::Coverage(mask);doc.working.target=Some(target);
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,1);
    let mut r=renderer(&doc);crate::test_support::submit_settled(&mut r,frame);
    let mut dabs=dabs(&[200.,250.,300.,350.,400.],240.);for dab in &mut dabs {dab.color_rgba_linear=[1.;4];}
    for step in 0..dabs.len() {
        let before=held_frame(&r);let named=stroke_frames(&mut r,frame,target,&dabs,step..step+1);
        assert!(!Arc::ptr_eq(&before,&named[0]),"mask frame {step} names its frame");
        let error=max_error(&display_pixels(&r),&fresh_stroke(&doc,frame,target,&dabs[..=step]));
        assert!(error<1e-4,"mask frame {step} differs from a fresh renderer by {error}");
    }
    let original=doc.artwork.coverage.get(mask).unwrap().raster.clone();
    crate::test_support::submit_settled(&mut r,FramePacket {restore_rasters:&[(target,original)],..frame});
    crate::test_support::submit_settled(&mut r,frame);
    let mut fresh=renderer(&doc);crate::test_support::submit_settled(&mut fresh,frame);
    let error=max_error(&display_pixels(&r),&display_pixels(&fresh));
    assert!(error<1e-4,"the undone mask stroke differs from a fresh renderer by {error}");
}

#[test]
fn a_retracted_prediction_recomposes_its_tiles_like_a_fresh_renderer() {
    let extent=[1024,512];let doc=document_at(extent);let target=primary_target(&doc);
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,1);
    let mut r=renderer(&doc);crate::test_support::submit_settled(&mut r,frame);
    let kept=dabs(&[200.,240.,280.],200.);let predicted=stroke_dab(900.,400.);
    let send=|r:&mut WgpuRasterizer,dab:&layer_render::Dab,kind:layer_render::DabBatchKind,start:bool,time:f32| {
        let batch=layer_render::DabBatch {kind,..stroke_batch(target,dab,start,false)};
        crate::test_support::submit_ready(r,FramePacket {dabs:std::slice::from_ref(dab),dab_batches:std::slice::from_ref(&batch),time_seconds:time,..frame}).unwrap();
        held_frame(r)
    };
    send(&mut r,&kept[0],layer_render::DabBatchKind::Persistent,true,0.01);
    let held=send(&mut r,&kept[1],layer_render::DabBatchKind::Persistent,false,0.02);
    assert!(Arc::ptr_eq(&held,&send(&mut r,&predicted,layer_render::DabBatchKind::Preview,false,0.03)),"the contact holds its frame through a prediction");
    send(&mut r,&kept[2],layer_render::DabBatchKind::Persistent,false,0.04);
    let error=max_error(&display_pixels(&r),&fresh_stroke(&doc,frame,target,&kept));
    assert!(error<1e-4,"the frame that retracts the prediction differs from a fresh renderer by {error}");
}

#[test]
fn a_contact_ended_under_a_predicted_tip_draws_the_tip_away_like_a_twin_that_composes_every_frame() {
    let extent=[2048,512];let style=crate::layer_tests::preset_style(DefaultBrushPreset::Pencil);
    let bytes=(0..PAGE_SIZE*PAGE_SIZE).flat_map(|_|[0.1f32,0.8,0.2,1.]).flat_map(f32::to_le_bytes).collect::<Vec<_>>();
    for divisor in [1u32,2] {for (offset,ink,tip) in [([0i64,0],300.,1080.),([256,0],40.,1400.),([259,-5],40.,1400.),([-130,77],300.,1080.)] {
        let case=format!("a layer offset by {offset:?} at 1/{divisor}");
        let mut doc=document_at(extent);let owner=doc.working.occurrence.unwrap();let target=primary_target(&doc);
        let other=paint_occurrence(&mut doc,"Other",None);set_root_entries(&mut doc,vec![other,owner]);
        let other_target=doc.scene().source_target(other).unwrap();
        doc.artwork.occurrences.get_mut(owner).unwrap().offset=offset;
        let at=(((200+offset[1])/i64::from(divisor))*i64::from(extent[0]/divisor)+(tip as i64+offset[0])/i64::from(divisor)) as usize;
        let inked=|step:usize|sized_dab([if step==0 {tip-24.}else {ink+12.*step as f32},200.],4.5,&style);
        let drawn=|composite_all:bool| {
            let mut frame=packet(doc.scene(),extent);frame.composite_all=composite_all;frame.view=view_at(extent,divisor);
            let mut r=renderer(&doc);crate::test_support::submit_settled(&mut r,frame);
            let mut below=stroke_dab(100.,400.);below.radii=[60.;2];
            crate::test_support::submit_ready(&mut r,FramePacket {dabs:std::slice::from_ref(&below),dab_batches:std::slice::from_ref(&stroke_batch(other_target,&below,true,true)),..frame}).unwrap();
            crate::test_support::submit_settled(&mut r,frame);
            stroke_frame(&mut r,frame,target,&style,&[inked(0)],true,0);
            for step in 1..3 {stroke_frame(&mut r,frame,target,&style,&[inked(step),sized_dab([tip,200.],4.5,&style)],true,step);}
            let (held,tipped)=(r.scale_display.as_ref().unwrap().contact_id(),display_pixels(&r)[at]);
            crate::test_support::upload_layer_page(&mut r,doc.scene(),other_target,[0,1],&bytes);
            let point=[(i64::from(tip as u32)+offset[0]) as u32,(200+offset[1]) as u32];
            super::evict_composite_pages(r.scale_display.as_ref().unwrap(),&[PixelRect::new(point[0],point[1],point[0]+1,point[1]+1)]);
            stroke_frame(&mut r,frame,target,&style,&[inked(3)],true,3);
            let next=display_pixels(&r)[at];
            for step in 4..6 {stroke_frame(&mut r,frame,target,&style,&[inked(step)],true,step);}
            let (ended,cleared)=(held.is_some() && r.scale_display.as_ref().unwrap().contact_id()!=held,display_pixels(&r)[at]);
            let last=inked(6);
            let lift=layer_render::DabBatch {stroke_start:false,stroke_end:true,..crate::test_support::dab_batch(target,style.clone(),last.bounds())};
            crate::test_support::submit_settled(&mut r,FramePacket {dabs:std::slice::from_ref(&last),dab_batches:std::slice::from_ref(&lift),time_seconds:1.,..frame});
            crate::test_support::submit_settled(&mut r,frame);
            (ended,tipped,next,cleared,display_pixels(&r))
        };
        let [(ended,tipped,next,cleared,settled),(_,_,twin_next,twin_cleared,twin)]=[false,true].map(drawn);
        assert!(max_error(&[next],&[twin_next])<1e-4,"{case}: the first frame after the contact ended, with no stored composite for its cell, the tip shows {next:?}, a twin {twin_next:?}");
        assert!(ended,"{case}: the write to another layer ends a contact that holds a tip");
        assert!(max_error(&[tipped],&[twin_cleared])>0.05,"{case}: the tip was shown: {tipped:?} against {twin_cleared:?}");
        assert!(max_error(&[cleared],&[twin_cleared])<1e-4,"{case}: three frames after the contact ended the cell that held its tip shows {cleared:?}, a twin {twin_cleared:?}");
        let error=max_error(&settled,&twin);
        assert!(error<1e-4,"{case}: the picture after pen up differs from a twin that composes every frame by {error}");
    }}
}

#[test]
fn a_contact_ended_under_a_refused_predicted_tip_labels_no_picture_current_while_the_tip_shows() {
    let extent=[2048,512];let style=crate::layer_tests::preset_style(DefaultBrushPreset::Pencil);
    let bytes=(0..PAGE_SIZE*PAGE_SIZE).flat_map(|_|[0.1f32,0.8,0.2,1.]).flat_map(f32::to_le_bytes).collect::<Vec<_>>();
    let mut doc=document_at(extent);let owner=doc.working.occurrence.unwrap();let target=primary_target(&doc);
    let other=paint_occurrence(&mut doc,"Other",None);set_root_entries(&mut doc,vec![other,owner]);
    let other_target=doc.scene().source_target(other).unwrap();
    let (ink,tip)=(300.,1080.);let at=(200*extent[0]+1080) as usize;let tipped=PixelRect::new(1080,200,1081,201);
    let inked=|step:usize|sized_dab([if step==0 {tip-24.}else {ink+12.*step as f32},200.],4.5,&style);
    let drawn=|composite_all:bool| {
        let mut frame=packet(doc.scene(),extent);frame.composite_all=composite_all;frame.view=view_at(extent,1);
        let mut r=renderer(&doc);crate::test_support::submit_settled(&mut r,frame);
        let mut below=stroke_dab(100.,400.);below.radii=[60.;2];
        crate::test_support::submit_ready(&mut r,FramePacket {dabs:std::slice::from_ref(&below),dab_batches:std::slice::from_ref(&stroke_batch(other_target,&below,true,true)),..frame}).unwrap();
        crate::test_support::submit_settled(&mut r,frame);
        stroke_frame(&mut r,frame,target,&style,&[inked(0)],true,0);
        for step in 1..3 {stroke_frame(&mut r,frame,target,&style,&[inked(step),sized_dab([tip,200.],4.5,&style)],true,step);}
        let held=r.scale_display.as_ref().unwrap().contact_id();
        if !composite_all {
            let cache=r.scale_display.as_ref().unwrap();
            let display=r.scene_tiers.display.clone();
            cache.refuse(tipped,&display.blocked(crate::residency::Class::Visible,display.limit()+1).expect("a unit larger than the display grant is refused"),crate::frame_demand::Allowance::Fresh);
            assert!(held.is_some() && cache.keyless(tipped) && cache.refused(&r,tipped),"the contact writes the tip's cell without a key, and its next composition is refused");
        }
        crate::test_support::upload_layer_page(&mut r,doc.scene(),other_target,[0,1],&bytes);
        stroke_frame(&mut r,frame,target,&style,&[inked(3)],true,3);
        let cache=r.scale_display.as_ref().unwrap();
        (held.is_some() && cache.contact_id()!=held,display_pixels(&r)[at],cache.current_picture().is_some())
    };
    let [(ended,shown,labelled),(_,twin,_)]=[false,true].map(drawn);
    assert!(ended,"the write to another layer ends the contact");
    assert!(max_error(&[shown],&[twin])>0.05,"the refused tip's cell still shows the prediction: {shown:?} against {twin:?}");
    assert!(!labelled,"the picture is labelled current while the cell under the refused tip shows {shown:?}, a twin {twin:?}");
}

#[test]
fn a_prediction_a_blur_spreads_into_the_next_cell_is_drawn_away_at_pen_up_like_a_twin_that_never_predicted_it() {
    let extent=[1024,512];let mut doc=document_at(extent);let ink=doc.working.occurrence.unwrap();let target=primary_target(&doc);
    let blur=effect_occurrence(&mut doc,layer_core::EffectInstance::new(crate::tests::fixture("gaussian_blur").program()),"Blur");
    set_effect_value(&mut doc,blur,"sigma",layer_core::EffectValue::Number(12.));
    set_root_entries(&mut doc,vec![blur,ink]);
    let style=crate::layer_tests::preset_style(DefaultBrushPreset::GPen);
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,1);
    let next=PixelRect::new(256,0,512,256);let at=(128*extent[0]+256) as usize;
    let kept=[sized_dab([100.,128.],6.,&style),sized_dab([108.,128.],6.,&style)];
    let (tip,last)=(sized_dab([246.,128.],6.,&style),sized_dab([900.,400.],6.,&style));
    let drawn=|predicted:bool| {
        let mut r=renderer(&doc);crate::test_support::submit_settled(&mut r,frame);
        batched_frame(&mut r,frame,target,&style,&kept[..1],1,0);
        let dabs=if predicted {vec![kept[1],tip]}else {vec![kept[1]]};
        batched_frame(&mut r,frame,target,&style,&dabs,1,1);
        let cache=r.scale_display.as_ref().unwrap();
        let live=(cache.contact_id().is_some() && cache.keyless(next),display_pixels(&r)[at]);
        let lift=layer_render::DabBatch {stroke_id:layer_core::StrokeId(1),stroke_start:false,stroke_end:true,..dab_batch(target,style.clone(),last.bounds())};
        crate::test_support::submit_ready(&mut r,FramePacket {dabs:std::slice::from_ref(&last),dab_batches:std::slice::from_ref(&lift),time_seconds:1.,..frame}).unwrap();
        let lifted=(r.scale_display.as_ref().unwrap().keyless(next),display_pixels(&r)[at]);
        crate::test_support::submit_settled(&mut r,frame);
        (live,lifted,display_pixels(&r))
    };
    let [((unnamed,tipped),(refused,lifted),settled),((_,twin_tipped),(_,twin_lifted),twin)]=[true,false].map(drawn);
    assert!(unnamed,"the predicted frame writes the next cell in contact without a key");
    assert!(max_error(&[tipped],&[twin_tipped])>1e-3,"the blur spreads the prediction into the next cell: {tipped:?} against {twin_tipped:?}");
    assert!(refused || max_error(&[lifted],&[twin_lifted])<1e-4,"pen-up names the next cell while it shows the prediction: {lifted:?} against {twin_lifted:?}");
    let error=max_error(&settled,&twin);
    assert!(error<1e-4,"the picture after pen up differs from a twin that never predicted the tip by {error}");
}

#[test]
fn a_cell_a_discarded_contact_left_unnamed_is_not_named_by_a_later_contact_after_the_layer_above_changes_it() {
    let extent=[2048,512];let mut doc=document_at(extent);let ink=doc.working.occurrence.unwrap();let target=primary_target(&doc);
    let other=paint_occurrence(&mut doc,"Other",None);set_root_entries(&mut doc,vec![other,ink]);
    let other_target=doc.scene().source_target(other).unwrap();
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,1);
    let cell=PixelRect::new(256,0,512,256);let at=(128*extent[0]+400) as usize;
    let blue=(0..PAGE_SIZE*PAGE_SIZE).flat_map(|_|[0.1f32,0.2,0.9,1.]).flat_map(f32::to_le_bytes).collect::<Vec<_>>();
    let dabs=[stroke_dab(100.,128.),stroke_dab(300.,128.),stroke_dab(1800.,400.),stroke_dab(1810.,400.)];
    let send=|r:&mut WgpuRasterizer,dab:Option<&layer_render::Dab>,[start,end]:[bool;2],time:f32| {
        let batch=dab.map(|dab|stroke_batch(target,dab,start,end));
        crate::test_support::submit_ready(r,FramePacket {dabs:dab.map_or(&[][..],std::slice::from_ref),dab_batches:batch.as_slice(),time_seconds:time,..frame}).unwrap();
        r.scale_display.as_ref().unwrap().contact_id()
    };
    let paged=|r:&mut WgpuRasterizer| {
        crate::test_support::submit_settled(r,frame);
        let dab=stroke_dab(400.,60.);
        crate::test_support::submit_ready(r,FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&stroke_batch(other_target,&dab,true,true)),..frame}).unwrap();
        crate::test_support::submit_settled(r,frame);
    };
    let mut r=renderer(&doc);paged(&mut r);
    send(&mut r,Some(&dabs[0]),[true,false],0.01);
    let first=send(&mut r,Some(&dabs[1]),[false,false],0.02);
    assert!(first.is_some() && r.scale_display.as_ref().unwrap().keyless(cell),"the first contact writes the cell without a key");
    r.test.discard_frame=true;
    send(&mut r,None,[false,false],0.03);
    assert!(!r.test.discard_frame,"the pause frame's encoder is dropped");
    crate::test_support::upload_layer_page(&mut r,doc.scene(),other_target,[1,0],&blue);
    evict_composite_pages(r.scale_display.as_ref().unwrap(),&[cell]);
    let repeats=1+(0..4).position(|step|send(&mut r,Some(&dabs[2]),[false,false],0.04+0.001*step as f32).is_some_and(|second|Some(second)!=first)).expect("a second contact begins");
    assert!(r.scale_display.as_ref().unwrap().keyless(cell),"the second contact begins away from the cell, which keeps the first contact's write");
    send(&mut r,Some(&dabs[3]),[false,true],0.05);
    let (named,lifted)=(!r.scale_display.as_ref().unwrap().keyless(cell),display_pixels(&r)[at]);
    crate::test_support::submit_settled(&mut r,frame);
    let stroke=dabs[..2].iter().chain(std::iter::repeat_n(&dabs[2],repeats)).chain(&dabs[3..]).cloned().collect::<Vec<_>>();
    let mut fresh=renderer(&doc);paged(&mut fresh);
    crate::test_support::upload_layer_page(&mut fresh,doc.scene(),other_target,[1,0],&blue);
    let whole=layer_render::DabBatch {stroke_start:true,stroke_end:true,dab_count:stroke.len() as u32,damage:stroke.iter().map(|dab|dab.bounds()).reduce(|a,b|a.union(b)).unwrap(),
        ..stroke_batch(target,&stroke[0],true,true)};
    crate::test_support::submit_ready(&mut fresh,FramePacket {dabs:&stroke,dab_batches:std::slice::from_ref(&whole),time_seconds:0.05,..frame}).unwrap();
    crate::test_support::submit_settled(&mut fresh,frame);
    let reference=display_pixels(&fresh);
    assert!(!named || max_error(&[lifted],&reference[at..=at])<1e-4,"the second contact's exit names the first contact's write over the changed layer: {lifted:?} against {:?}",reference[at]);
    let error=max_error(&display_pixels(&r),&reference);
    assert!(error<1e-4,"the settled picture differs from a fresh renderer by {error}");
}

#[test]
fn a_cell_a_contact_fills_over_its_current_exact_page_shows_that_page_once_the_stroke_settles() {
    let extent=[2048,512];let doc=document_at(extent);let target=primary_target(&doc);
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,1);
    let mut r=renderer(&doc);crate::test_support::submit_settled(&mut r,frame);
    let far=PixelRect::new(1792,256,2048,512);
    contact_frame(&mut r,frame,target,200.,true);
    let contact=r.scale_display.as_ref().unwrap().contact_id();
    r.scale_display.as_ref().unwrap().evict_window(far);
    let filled=(1..5).any(|step|{contact_frame(&mut r,frame,target,200.+20.*step as f32,false);r.scale_display.as_ref().unwrap().keyless(far)});
    assert!(contact.is_some() && filled && r.scale_display.as_ref().unwrap().contact_id()==contact,"the contact fills the far cell without a key");
    let lift=stroke_dab(300.,200.);
    crate::test_support::submit_ready(&mut r,FramePacket {dabs:std::slice::from_ref(&lift),dab_batches:std::slice::from_ref(&stroke_batch(target,&lift,false,true)),..frame}).unwrap();
    crate::test_support::submit_settled(&mut r,frame);
    let inexact=r.scale_display.as_ref().unwrap().exact_cells().into_iter().filter(|(_,exact)|!exact).map(|(cell,_)|cell).collect::<Vec<_>>();
    assert!(inexact.is_empty(),"the settled view shows every cell's exact page: {inexact:?}");
}

#[test]
fn a_cell_refused_at_pen_down_and_reached_later_in_the_contact_shows_every_dab_it_receives() {
    let extent=[2048,512];let doc=document_at(extent);let target=primary_target(&doc);
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,1);
    let cell=PixelRect::new(768,0,1024,256);
    let glaze=(0..PAGE_SIZE*PAGE_SIZE).flat_map(|_|[0.05f32,0.4,0.1,1.]).flat_map(f32::to_le_bytes).collect::<Vec<_>>();
    let dabs=[100.,400.,700.,800.,880.].map(|x|stroke_dab(x,128.));
    let prepared=|r:&mut WgpuRasterizer| {
        crate::test_support::submit_settled(r,frame);
        let dab=stroke_dab(900.,60.);
        crate::test_support::submit_ready(r,FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&stroke_batch(target,&dab,true,true)),..frame}).unwrap();
        crate::test_support::submit_settled(r,frame);
        crate::test_support::upload_layer_page(r,doc.scene(),target,[3,0],&glaze);
    };
    let mut r=renderer(&doc);prepared(&mut r);
    let display=r.scene_tiers.display.clone();
    let refused=display.blocked(crate::residency::Class::Visible,display.limit()+1).expect("a unit larger than the display grant is refused");
    {let cache=r.scale_display.as_ref().unwrap();cache.evict_window(cell);cache.refuse(cell,&refused,crate::frame_demand::Allowance::Fresh);}
    for (step,dab) in dabs.iter().enumerate() {
        crate::test_support::submit_ready(&mut r,FramePacket {dabs:std::slice::from_ref(dab),dab_batches:std::slice::from_ref(&stroke_batch(target,dab,step==0,false)),time_seconds:0.01*(step+1) as f32,..frame}).unwrap();
        if step==0 {
            let cache=r.scale_display.as_ref().unwrap();
            let expression=cache.page_key(cache.graph.root.clone().unwrap(),cell).expression;
            assert!(cache.contact_id().is_some(),"the stroke enters contact at pen-down");
            assert!(!super::super::signatures::tests::cached_cells(&held_frame(&r),&expression,0).contains_key(&[768,0,1024,256]),"the refused cell has no reader at admission");
        }
    }
    assert!(r.scale_display.as_ref().unwrap().contact_id().is_some(),"the stroke stays in contact");
    let mut fresh=renderer(&doc);prepared(&mut fresh);
    let whole=layer_render::DabBatch {dab_count:dabs.len() as u32,damage:dabs.iter().map(|dab|dab.bounds()).reduce(|a,b|a.union(b)).unwrap(),..stroke_batch(target,&dabs[0],true,false)};
    crate::test_support::submit_ready(&mut fresh,FramePacket {dabs:&dabs,dab_batches:std::slice::from_ref(&whole),time_seconds:0.05,..frame}).unwrap();
    let (shown,expected)=(display_pixels(&r),display_pixels(&fresh));
    let error=texels_inside(r.scale_display.as_ref().unwrap().plan,cell).into_iter().map(|(_,index)|max_error(&shown[index..=index],&expected[index..=index])).fold(0f32,f32::max);
    assert!(error<1e-4,"the cell reached after pen-down differs from a fresh renderer by {error} while the stroke is in contact");
}

#[test]
fn growth_on_both_sides_of_a_registered_cell_registers_no_second_reader_for_it() {
    let extent=[2048,512];let doc=document_at(extent);let target=primary_target(&doc);
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,1);
    let mut r=renderer(&doc);crate::test_support::submit_settled(&mut r,frame);
    let middle=PixelRect::new(512,0,768,256);let first=stroke_dab(640.,128.);
    crate::test_support::submit_ready(&mut r,FramePacket {dabs:std::slice::from_ref(&first),dab_batches:std::slice::from_ref(&stroke_batch(target,&first,true,false)),time_seconds:0.01,..frame}).unwrap();
    let cache=r.scale_display.as_ref().unwrap();
    let (contact,registered)=(cache.contact_id(),cache.contact_reader_edges(middle));
    assert!(contact.is_some() && registered>0,"the contact registers the middle cell's readers at admission");
    let fronts=[stroke_dab(100.,128.),stroke_dab(1200.,128.)];
    let batch=layer_render::DabBatch {dab_count:2,damage:fronts[0].bounds().union(fronts[1].bounds()),..stroke_batch(target,&fronts[0],false,false)};
    crate::test_support::submit_ready(&mut r,FramePacket {dabs:&fronts,dab_batches:std::slice::from_ref(&batch),time_seconds:0.02,..frame}).unwrap();
    let cache=r.scale_display.as_ref().unwrap();
    assert_eq!(cache.contact_id(),contact,"the contact grows on both sides");
    assert_eq!(cache.contact_reader_edges(middle),registered,"growth on both sides registers no second reader for the cell between them");
}

#[test]
fn a_zoom_during_a_held_contact_names_its_own_frame_and_settles_like_a_fresh_renderer() {
    let extent=[2048,1024];let doc=document_at(extent);let target=primary_target(&doc);
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,1);
    let zoomed=FramePacket {view:view_at(extent,2),..frame};
    let mut r=renderer(&doc);crate::test_support::submit_settled(&mut r,frame);
    let dabs=dabs(&[300.,340.,380.,420.],300.);
    let held=stroke_frames(&mut r,frame,target,&dabs,0..3);
    assert!(Arc::ptr_eq(&held[1],&held[2]),"the contact holds its frame");
    let zoom=stroke_frames(&mut r,zoomed,target,&dabs,3..4);
    assert!(!Arc::ptr_eq(&held[2],&zoom[0]),"the zoom frame names its own frame");
    crate::test_support::submit_settled(&mut r,zoomed);
    let error=max_error(&display_pixels(&r),&fresh_stroke(&doc,zoomed,target,&dabs));
    assert!(error<1e-4,"the zoomed stroke differs from a fresh renderer by {error}");
}

#[test]
fn a_discarded_contact_frame_is_reduced_and_composed_again_by_the_next_frame() {
    let extent=[2048,1024];let doc=document_at(extent);let target=primary_target(&doc);
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,4);
    let mut r=renderer(&doc);
    crate::test_support::submit_settled(&mut r,frame);
    let kept=dabs(&[300.,360.],300.);let predicted=stroke_dab(420.,300.);
    let send=|r:&mut WgpuRasterizer,dab:Option<&layer_render::Dab>,kind:layer_render::DabBatchKind,start:bool,time:f32| {
        let batch=dab.map(|dab|layer_render::DabBatch {kind,..stroke_batch(target,dab,start,false)});
        let counts=crate::test_support::PassCounts::snapshot();
        crate::test_support::submit_ready(r,FramePacket {dabs:dab.map_or(&[][..],std::slice::from_ref),dab_batches:batch.as_slice(),time_seconds:time,..frame}).unwrap();
        crate::test_support::PassCounts::snapshot().delta(counts)
    };
    send(&mut r,Some(&kept[0]),layer_render::DabBatchKind::Persistent,true,0.01);
    send(&mut r,Some(&kept[1]),layer_render::DabBatchKind::Persistent,false,0.02);
    send(&mut r,Some(&predicted),layer_render::DabBatchKind::Preview,false,0.03);
    r.test.discard_frame=true;
    send(&mut r,None,layer_render::DabBatchKind::Persistent,false,0.04);
    assert!(!r.test.discard_frame,"the pause frame's encoder is dropped");
    let next=send(&mut r,None,layer_render::DabBatchKind::Persistent,false,0.05);
    assert!(next.unit_acceptances>0,"the frame after a discarded contact frame reduces the stroked layer's source pages again");
    assert!(!r.metrics.frame_composited_pages.is_empty(),"the frame after a discarded contact frame composes the dropped cells again");
}

#[test]
fn a_frame_whose_commit_is_discarded_keeps_presenting_the_last_committed_root() {
    let extent=[2048,1024];let doc=document_at(extent);let target=primary_target(&doc);
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,1);
    let mut r=renderer(&doc);
    crate::test_support::submit_settled(&mut r,frame);crate::test_support::complete(&r);
    let coverage=|r:&WgpuRasterizer|{let coverage=r.presentation_page(Some(frame.view)).unwrap().storm_coverage(frame.view,false);(coverage.root,coverage.known)};
    let (settled,known)=coverage(&r);
    assert!(settled>0. && known,"the settled view presents a committed root");
    for (step,x) in [300.,1500.].into_iter().enumerate() {
        let dab=stroke_dab(x,300.);let batch=stroke_batch(target,&dab,step==0,false);
        r.test.discard_frame=true;
        crate::test_support::submit_ready(&mut r,FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),time_seconds:0.01*(step+1) as f32,..frame}).unwrap();
        assert!(!r.test.discard_frame,"the stroke frame's encoder is dropped");
        let (covered,known)=coverage(&r);
        assert!(known,"frame {step}: the presented root has a matching publication witness");
        assert!(covered>=settled,"frame {step}: a discarded commit lost presented coverage: settled {settled}, covered {covered}");
        assert!(r.scale_display.as_ref().unwrap().pixels.committed_root().is_some(),"frame {step}: the display keeps its last committed root");
    }
    crate::test_support::submit_ready(&mut r,frame).unwrap();crate::test_support::complete(&r);
    let (covered,known)=coverage(&r);
    assert!(known && covered>=settled,"the frame after the discarded commits keeps every written cell: settled {settled}, covered {covered}");
}

#[test]
fn a_zoom_after_pen_up_writes_back_pages_equal_to_a_keyed_composition_of_the_same_state() {
    let extent=[2048,1024];let doc=document_at(extent);let target=primary_target(&doc);
    let whole=layer_render::ViewState {width_px:extent[0],height_px:extent[1],document_to_surface:[1.,0.,0.,1.,0.,0.]};
    let quarter=layer_render::ViewState {width_px:extent[0]/4,height_px:extent[1]/4,document_to_surface:[0.25,0.,0.,0.25,0.,0.]};
    let part=layer_render::ViewState {width_px:512,height_px:512,document_to_surface:[1.,0.,0.,1.,-256.,-256.]};
    for (label,view,zoomed) in [("a window over the whole drawing",whole,quarter),("a window over part of the drawing, zoomed to its overview",part,quarter)] {
        let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view;
        let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        crate::test_support::submit_settled(&mut r,frame);
        let xs=[300.,360.,420.,480.];let mut touched=PixelRect::EMPTY;
        for (step,x) in xs.into_iter().enumerate() {
            let dab=stroke_dab(x,384.);let batch=stroke_batch(target,&dab,step==0,step+1==xs.len());
            touched=touched.union(crate::pixel_rect::pixel_rect(dab.bounds(),extent));
            crate::test_support::submit_ready(&mut r,FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),time_seconds:0.01*(step+1) as f32,..frame}).unwrap();
        }
        crate::test_support::submit_ready(&mut r,frame).unwrap();
        crate::test_support::complete(&r);
        let cache=r.scale_display.as_ref().unwrap();let plan=cache.plan;let root=cache.graph.root.clone().unwrap();
        let keys=pages::coordinates(touched.intersect(plan.bounds),plan.level).map(|coordinate| {
            let region=pages::bounds(coordinate,plan.level,plan.extent).intersect(plan.bounds);(region,cache.page_key(root.clone(),region))
        }).filter(|(region,key)|*region==key.plan().bounds).collect::<Vec<_>>();
        assert!(keys.len()>=2,"{label}: the stroke covers whole cells of the window");
        let before=crate::test_support::PassCounts::snapshot();
        crate::test_support::submit_ready(&mut r,FramePacket {view:zoomed,..frame}).unwrap();
        crate::test_support::complete(&r);
        assert!(crate::test_support::PassCounts::snapshot().delta(before).written_back>=keys.len() as u64,"{label}: the zoom copies each stroked cell into the Store");
        assert!(r.scale_display.as_ref().unwrap().retired.is_none(),"{label}: the displaced window is released once its cells are copied");
        let retained=r.scale_display.as_ref().unwrap().pages.lock().unwrap().retained_pages();
        let mut written=Vec::new();
        for (region,key) in keys {
            let page=retained.iter().find(|page|page.key==key && !page.written.is_empty());
            assert!(page.is_some(),"{label}: the composed cell over {region:?} is written back to the Store when the window is displaced");
            written.push((region,key.plan(),pixels(&r,&page.unwrap().texture)));
        }
        crate::test_support::submit_settled(&mut r,frame);
        let cache=r.scale_display.as_ref().unwrap();
        cache.evict_window(plan.bounds);evict_composite_pages(cache,&[plan.bounds]);
        crate::test_support::submit_published(&mut r,frame);
        let window=display_pixels(&r);let plan=r.scale_display.as_ref().unwrap().plan;
        for (region,page_plan,page) in written {
            let [x,y,width,height]=paint_transform::texel_rect(region.window_local(plan.bounds),1<<plan.level);
            let [px,py,_,_]=paint_transform::texel_rect(region.window_local(page_plan.bounds),1<<plan.level);
            for row in 0..height {
                let from=((py+row)*page_plan.size[0]+px) as usize;let to=((y+row)*plan.size[0]+x) as usize;
                let error=max_error(&page[from..from+width as usize],&window[to..to+width as usize]);
                assert!(error<1e-5,"{label}: the written-back page over {region:?} differs from a keyed composition by {error}");
            }
        }
    }
}

#[test]
fn pen_up_keeps_the_cells_shown_earlier_in_the_contact_without_composing_or_copying_them() {
    let extent=[2048,1024];let doc=document_at(extent);let target=primary_target(&doc);
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,1);
    let mut r=renderer(&doc);crate::test_support::submit_settled(&mut r,frame);
    let xs=(0..40).map(|step|300.+30.*step as f32).collect::<Vec<_>>();
    let cells=|x:f32|pages::coordinates(crate::pixel_rect::pixel_rect(stroke_dab(x,300.).bounds(),extent),0).collect::<BTreeSet<_>>();
    let mut counts=Default::default();
    for (step,x) in xs.iter().copied().enumerate() {
        let dab=stroke_dab(x,300.);let batch=stroke_batch(target,&dab,step==0,step+1==xs.len());
        let before=crate::test_support::PassCounts::snapshot();
        crate::test_support::submit_ready(&mut r,FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),time_seconds:0.01*(step+1) as f32,..frame}).unwrap();
        counts=crate::test_support::PassCounts::snapshot().delta(before);
    }
    let composed=r.metrics.frame_composited_pages.iter().map(|(_,coordinate)|*coordinate).collect::<BTreeSet<_>>();
    let last=cells(xs[39]);let earlier=xs.iter().flat_map(|x|cells(*x)).filter(|cell|!last.contains(cell)).collect::<BTreeSet<_>>();
    assert!(composed.is_subset(&last),"pen-up composes only the cells its own dab reaches: {composed:?}");
    let cache=r.scale_display.as_ref().unwrap();let plan=cache.plan;
    for coordinate in &earlier {
        let cell=pages::bounds(*coordinate,plan.level,plan.extent).intersect(plan.bounds);
        assert!(cache.displays(cell) && !cache.keyless(cell),"pen-up keeps and names the cell {coordinate:?} shown earlier in the contact");
    }
    assert!(cache.presented_matches_expected(),"every cell of the window carries a record that matches the frame after pen-up");
    let view_cells=pages::coordinates(plan.bounds,plan.level).count() as u64;
    assert_eq!(counts.written_back,0,"pen-up copies no cell into the Store: {counts:?}");
    assert!(counts.expected_keys<=6*view_cells,"pen-up keys stay bounded by the view, not the contact: {} keys for {view_cells} cells",counts.expected_keys);
}

pub(in crate::scene::scale) fn material_dab(x:f32,y:f32,style:&layer_render::DabStyle)->layer_render::Dab {
    let mut dab=stroke_dab(x,y);
    if let Some(dry)=style.contact.and_then(|contact|contact.dry) {
        let relief=dry.pose(0.5).relief;
        dab.previous=[x-10.,y,1.,0.];dab.motion=[10.,0.];dab.contact=[0.7,relief[0],relief[1],relief[2]];dab.previous_contact=dab.contact;
    }
    dab
}
fn predicted_batches(target:SourceTarget,style:&layer_render::DabStyle,stroke:u64,dabs:&[layer_render::Dab;2],start:bool)->[layer_render::DabBatch;2] {
    let batch=|kind,index:usize|layer_render::DabBatch {kind,stroke_id:layer_core::StrokeId(stroke),first_dab:index as u32,stroke_start:start && index==0,stroke_end:false,
        ..crate::test_support::dab_batch(target,style.clone(),dabs[index].bounds())};
    [batch(layer_render::DabBatchKind::Persistent,0),batch(layer_render::DabBatchKind::Preview,1)]
}
#[allow(clippy::too_many_arguments)]
fn predicted_frame_with(r:&mut WgpuRasterizer,frame:FramePacket<'_>,target:SourceTarget,style:&layer_render::DabStyle,stroke:u64,dabs:&[layer_render::Dab;2],start:bool,time:f32,
    submit:impl FnOnce(&mut WgpuRasterizer,FramePacket<'_>),
)->crate::test_support::PassCounts {
    let batches=predicted_batches(target,style,stroke,dabs,start);
    let counts=crate::test_support::PassCounts::snapshot();
    submit(r,FramePacket {dabs,dab_batches:&batches,time_seconds:time,..frame});
    crate::test_support::PassCounts::snapshot().delta(counts)
}
#[allow(clippy::too_many_arguments)]
fn predicted_frame(r:&mut WgpuRasterizer,frame:FramePacket<'_>,target:SourceTarget,style:&layer_render::DabStyle,stroke:u64,dabs:&[layer_render::Dab;2],start:bool,time:f32)
    ->crate::test_support::PassCounts {
    predicted_frame_with(r,frame,target,style,stroke,dabs,start,time,|r,frame|crate::test_support::submit_ready(r,frame).unwrap())
}
fn in_contact(counts:&crate::test_support::PassCounts)->bool {counts.unit_acceptances==0}
fn predicted_stroke(preset:DefaultBrushPreset,xs:&[f32])->Vec<crate::test_support::PassCounts> {
    stamped_stroke(preset,xs).into_iter().map(|(_,counts)|counts).collect()
}
fn stamped_stroke(preset:DefaultBrushPreset,xs:&[f32])->Vec<(Option<u64>,crate::test_support::PassCounts)> {
    let extent=[2048,1024];let doc=document_at(extent);let target=primary_target(&doc);let style=crate::layer_tests::preset_style(preset);
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,4);
    let mut r=renderer(&doc);
    crate::test_support::submit_settled(&mut r,frame);
    xs.windows(2).enumerate().map(|(step,pair)| {
        let held=r.scale_display.as_ref().unwrap().contact_id();
        (held,predicted_frame(&mut r,frame,target,&style,1,&[material_dab(pair[0],300.,&style),material_dab(pair[1],300.,&style)],step==0,0.01*(step+1) as f32))
    }).collect()
}

#[test]
fn a_contact_frame_after_the_first_accepts_no_brush_inputs_and_computes_no_preview_versions_for_held_tiles() {
    let xs=[300.,304.,308.,312.,316.,320.,324.];
    let frames=stamped_stroke(DefaultBrushPreset::Paintbrush,&xs);
    let held:Vec<_>=frames.iter().map(|(held,_)|*held).collect();
    assert!(held[0].is_none() && held[1].is_some() && held[1..].iter().all(|contact|*contact==held[1]),
        "the contact begun at pen down holds the stroke, so every frame after the first carries its stamps: {held:?}");
    for (step,(_,counts)) in frames.iter().enumerate().skip(2) {
        assert_eq!([counts.brush_acceptances,counts.preview_computations],[0;2],
            "frame {step}, after the first frame that carries the contact's stamps, accepts no brush inputs and computes no preview versions: {counts:?}");
    }
}

#[test]
fn a_stroke_started_before_its_halves_exist_enters_contact_within_its_half_units_and_keeps_its_ink() {
    let extent=[2048,1024];let mut doc=document_at(extent);
    let below=paint_occurrence(&mut doc,"Below",Some(rgba8_source(extent,|x,y|[(x/9) as u8,(y/5) as u8,140,255])));
    let working=doc.scene().position(doc.working.occurrence.unwrap()).unwrap();
    insert_occurrence(&mut doc,below,working+1);
    let target=doc.active_target().unwrap();
    let style=crate::layer_tests::preset_style(DefaultBrushPreset::Paintbrush);
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,4);
    let [mut r,mut twin]=[renderer(&doc),renderer(&doc)];
    for r in [&mut r,&mut twin] {crate::test_support::submit_settled(r,frame);}
    let cache=r.scale_display.as_ref().unwrap();
    let cell=pages::bounds([0,0],cache.plan.level,extent);
    evict_composite_pages(cache,&[cell]);
    assert!(cache.pivot_missing(cell),"the stroke starts before its cell has halves");
    let bound=cache.pivot_halves().len()*pages::coordinates(cell,0).count()+2;
    let mut entered=None;
    for step in 0..bound+4 {
        let x=300.+2.*step as f32;let dabs=[material_dab(x,300.,&style),material_dab(x+2.,300.,&style)];
        let time=0.01*(step+1) as f32;
        let counts=predicted_frame(&mut r,frame,target,&style,1,&dabs,step==0,time);
        let batches=predicted_batches(target,&style,1,&dabs,step==0);
        crate::test_support::submit_ready(&mut twin,FramePacket {dabs:&dabs,dab_batches:&batches,time_seconds:time,composite_all:true,..frame}).unwrap();
        if in_contact(&counts) {entered=Some(step);break;}
    }
    assert!(entered.is_some_and(|step|step<=bound),"under continuous predicted frames the stroke enters contact within {bound} frames: {entered:?}");
    let last=material_dab(400.,300.,&style);let end=stroke_batch(target,&last,false,true);
    for r in [&mut r,&mut twin] {
        crate::test_support::submit_ready(r,FramePacket {dabs:std::slice::from_ref(&last),dab_batches:std::slice::from_ref(&end),time_seconds:1.,..frame}).unwrap();
        crate::test_support::submit_settled(r,frame);
    }
    let error=max_error(&display_pixels(&r),&display_pixels(&twin));
    assert!(error<1e-4,"the frames before contact keep every dab's ink: {error}");
}

#[test]
fn a_stroke_after_a_settled_selection_enters_contact_on_its_first_frame() {
    let extent=[2048,1024];let mut doc=document_at(extent);
    let below=paint_occurrence(&mut doc,"Below",Some(rgba8_source(extent,|x,y|[(x/9) as u8,(y/5) as u8,140,255])));
    let working=doc.scene().position(doc.working.occurrence.unwrap()).unwrap();
    insert_occurrence(&mut doc,below,working+1);
    let style=crate::layer_tests::preset_style(DefaultBrushPreset::Paintbrush);
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,4);
    let mut r=renderer(&doc);
    crate::test_support::submit_settled(&mut r,frame);
    layer_render::CanvasRenderer::set_working_layer(&mut r,Some(below));
    crate::test_support::submit_settled(&mut r,frame);
    let target=doc.scene().source_target(below).unwrap();
    let dabs=|x:f32|[material_dab(x,300.,&style),material_dab(x+2.,300.,&style)];
    predicted_frame(&mut r,frame,target,&style,1,&dabs(300.),true,0.01);
    assert!(r.scale_display.as_ref().unwrap().gesture.is_some(),"a settled selection leaves its first stroke frame everything contact needs");
    let counts=predicted_frame(&mut r,frame,target,&style,1,&dabs(302.),false,0.02);
    assert!(in_contact(&counts),"the second frame accepts no units: acceptances {} declarations {}",counts.unit_acceptances,counts.declarations);
}

#[test]
fn a_steady_predicted_stroke_admits_raster_working_memory_only_while_its_preview_grows() {
    let xs=[300.,304.,308.,312.,316.,320.,324.];
    let counts=predicted_stroke(DefaultBrushPreset::Pencil,&xs);
    let contact:Vec<_>=counts.iter().enumerate().filter(|(_,counts)|in_contact(counts)).map(|(step,_)|step).collect();
    assert!(contact.len()>=3,"the stroke stays in contact: {contact:?}");
    for step in contact.iter().skip(1) {
        assert_eq!(counts[*step].raster_admissions,0,"contact frame {step} keeps the stroke's preview reservation: {:?}",counts[*step]);
    }
}

#[test]
fn a_contact_frame_after_the_first_releases_its_holds_with_one_callback_per_submission() {
    let xs=[300.,304.,308.,312.,316.,320.,324.];
    let counts=predicted_stroke(DefaultBrushPreset::Paintbrush,&xs);
    let contact:Vec<_>=counts.iter().enumerate().filter(|(_,counts)|in_contact(counts)).map(|(step,_)|step).collect();
    assert!(contact.len()>=3,"the stroke stays in contact: {contact:?}");
    for step in contact.iter().skip(1) {
        assert!(counts[*step].completion_callbacks<=counts[*step].submissions,"contact frame {step} adds no completion callback per held page or input: {:?}",counts[*step]);
    }
}

#[test]
fn a_contact_frame_after_the_first_names_its_preview_from_the_frame_without_hashing_dabs() {
    let extent=[2048,1024];let doc=document_at(extent);let target=primary_target(&doc);let style=crate::layer_tests::preset_style(DefaultBrushPreset::TexturedFlat);
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,4);
    let mut r=renderer(&doc);
    crate::test_support::submit_settled(&mut r,frame);
    let xs=[300.,304.,308.,312.,316.,320.,324.];
    let frames:Vec<_>=xs.windows(2).enumerate().map(|(step,pair)| {
        let counts=predicted_frame(&mut r,frame,target,&style,1,&[material_dab(pair[0],300.,&style),material_dab(pair[1],300.,&style)],step==0,0.01*(step+1) as f32);
        (counts,r.preview_declaration(target).and_then(|declaration|declaration.authored_version().ok()).map(|version|version.authored()))
    }).collect();
    let contact:Vec<_>=frames.iter().enumerate().filter(|(_,(counts,_))|in_contact(counts)).map(|(step,_)|step).collect();
    assert!(contact.len()>=3,"the stroke stays in contact: {contact:?}");
    for step in contact.iter().skip(1) {assert_eq!(frames[*step].0.preview_definitions,0,"contact frame {step} hashes no dabs: {:?}",frames[*step].0);}
    let names=contact.iter().map(|step|frames[*step].1.expect("every contact frame names its preview")).collect::<std::collections::BTreeSet<_>>();
    assert_eq!(names.len(),contact.len(),"no two contact frames name their preview alike");
}

#[test]
fn a_contact_frame_after_the_first_refreshes_the_navigator_from_the_view_window_at_most_every_fifty_milliseconds() {
    let extent=[2048,1024];let doc=document_at(extent);let target=primary_target(&doc);let style=crate::layer_tests::preset_style(DefaultBrushPreset::Paintbrush);
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,4);
    let mut r=renderer(&doc);
    crate::test_support::submit_settled(&mut r,frame);
    let xs=[300.,304.,308.,312.,316.,320.,324.,328.,332.,336.,340.,344.];
    let frames:Vec<_>=xs.windows(2).enumerate().map(|(step,pair)| {
        let revision=r.navigator.revision;let time=0.01*(step+1) as f32;
        let counts=predicted_frame_with(&mut r,frame,target,&style,1,&[material_dab(pair[0],300.,&style),material_dab(pair[1],300.,&style)],step==0,time,
            |r,frame|if step==0 {submit_decoded(r,frame);}else {crate::test_support::submit_ready(r,frame).unwrap()});
        (counts,r.navigator.revision-revision,r.navigator.pending(),time)
    }).collect();
    let contact:Vec<_>=frames.iter().enumerate().filter(|(_,(counts,..))|in_contact(counts)).map(|(step,_)|step).collect();
    assert!(contact.len()>=6,"the stroke stays in contact: {contact:?}");
    let mut refreshed_at=frame.time_seconds;let mut refreshes=0;
    for (step,(counts,refreshed,pending,time)) in frames.iter().enumerate() {
        let checked=contact.iter().skip(1).any(|contact|*contact==step);
        if checked {
            assert_eq!(counts.navigator_checks,0,"contact frame {step} refreshes the Navigator from the view window's records: {counts:?}");
            if *refreshed>0 {assert!(*time-refreshed_at>=0.05-1e-4,"contact frame {step} refreshes the Navigator {}s after the last refresh",*time-refreshed_at);refreshes+=1;}
            else {assert!(*pending,"contact frame {step} keeps a Navigator it did not refresh pending");}
        }
        if *refreshed>0 {refreshed_at = *time;}
        if checked {assert!(*time-refreshed_at<=0.06+1e-4,"contact frame {step} shows a Navigator {}s old",*time-refreshed_at);}
    }
    assert!(refreshes>=1,"the Navigator refreshes during the contact");
    let paused=refreshed_at+0.02;let dab=material_dab(348.,300.,&style);
    let persistent=predicted_batches(target,&style,1,&[dab,dab],false)[0].clone();
    crate::test_support::submit_ready(&mut r,FramePacket {dabs:&[dab],dab_batches:std::slice::from_ref(&persistent),time_seconds:paused,..frame}).unwrap();
    assert!(r.navigator.pending() && r.next_frame()==layer_render::FrameDemand::Work,"a Navigator the contact did not refresh asks for another frame");
    let revision=r.navigator.revision;
    crate::test_support::submit_ready(&mut r,FramePacket {time_seconds:paused+0.04,..frame}).unwrap();
    assert!(r.navigator.revision>revision && !r.navigator.pending(),"a pen pause flushes the Navigator without further input");
    let dab=material_dab(324.,300.,&style);
    let end=layer_render::DabBatch {stroke_end:true,..predicted_batches(target,&style,1,&[dab,dab],false)[0].clone()};
    let revision=r.navigator.revision;let counts=crate::test_support::PassCounts::snapshot();
    crate::test_support::submit_ready(&mut r,FramePacket {dabs:&[dab],dab_batches:&[end],time_seconds:paused+0.05,..frame}).unwrap();
    crate::test_support::submit_settled(&mut r,FramePacket {time_seconds:paused+0.06,..frame});
    assert!(crate::test_support::PassCounts::snapshot().delta(counts).navigator_checks>0 && r.navigator.revision>revision && !r.navigator.pending(),
        "the Navigator checks and refreshes its picture once the contact ends");
}

#[test]
fn a_contact_frame_after_the_first_prepares_no_composition_graph() {
    let xs=[300.,304.,308.,312.,316.,320.,324.];
    let counts=predicted_stroke(DefaultBrushPreset::Paintbrush,&xs);
    let contact:Vec<_>=counts.iter().enumerate().filter(|(_,counts)|in_contact(counts)).map(|(step,_)|step).collect();
    assert!(contact.len()>=3,"the stroke stays in contact: {contact:?}");
    for step in contact.iter().skip(1) {
        assert_eq!(counts[*step].graph_prepares,0,"contact frame {step} keeps the contact's graph: {:?}",counts[*step]);
    }
}

#[test]
fn a_contact_on_an_empty_layer_matches_a_twin_without_contact_while_its_graph_inputs_change() {
    let extent=[2048,1024];
    let doc=layer_core::Document::new(layer_core::authored::PortableId::random(),extent[0],extent[1],layer_core::DocumentNames {paint:"Current ink".into(),paper:"Paper".into()});
    let target=doc.working.target.unwrap();let style=crate::layer_tests::preset_style(DefaultBrushPreset::Paintbrush);
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,4);
    let [mut r,mut twin]=[renderer(&doc),renderer(&doc)];
    crate::test_support::submit_settled(&mut r,frame);crate::test_support::submit_settled(&mut twin,frame);
    let xs=[440.,470.,500.,530.,560.,590.];
    let mut contact=0;
    for (step,pair) in xs.windows(2).enumerate() {
        let time=0.01*(step+1) as f32;
        let dabs=[material_dab(pair[0],300.,&style),material_dab(pair[1],300.,&style)];
        let counts=predicted_frame(&mut r,frame,target,&style,1,&dabs,step==0,time);
        predicted_frame(&mut twin,FramePacket {composite_all:true,..frame},target,&style,1,&dabs,step==0,time);
        if in_contact(&counts) {contact+=1;}
        let error=max_error(&display_pixels(&r),&display_pixels(&twin));
        assert!(error<1e-4,"frame {step} differs from a twin without contact by {error}");
    }
    assert!(contact>=2,"the stroke enters contact");
}

#[test]
fn a_tile_entering_the_footprint_mid_contact_is_accepted_once() {
    let xs=[400.,410.,420.,430.,440.,450.,460.,470.,480.,490.];
    let counts=predicted_stroke(DefaultBrushPreset::TexturedFlat,&xs);
    let entering=xs.windows(2).position(|pair|pair[1]+40.>=512.).unwrap();
    assert!(in_contact(&counts[entering-1]) && in_contact(&counts[entering]),"the stroke is in contact before and when the tile enters");
    assert_eq!(counts[entering].brush_acceptances,1,"only the entering tile is accepted: {:?}",counts[entering]);
}

#[test]
fn a_predicted_stroke_crossing_tiles_with_an_undo_mid_stroke_matches_a_twin_without_contact() {
    for preset in [DefaultBrushPreset::TexturedFlat] {
        let extent=[2048,1024];let doc=document_at(extent);let target=primary_target(&doc);let style=crate::layer_tests::preset_style(preset);
        let original=doc.scene().raster(target).unwrap().clone();
        let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,4);
        let [mut r,mut twin]=[renderer(&doc),renderer(&doc)];
        crate::test_support::submit_settled(&mut r,frame);crate::test_support::submit_settled(&mut twin,frame);
        let strokes=[(1,vec![440.,470.,500.,530.,560.,590.]),(2,vec![600.,630.,660.,690.,720.,750.])];
        let mut time=0.;
        for (index,(stroke,xs)) in strokes.iter().enumerate() {
            if index>0 {
                time+=0.01;
                let undo=FramePacket {restore_rasters:&[(target,original.clone())],time_seconds:time,..frame};
                crate::test_support::submit_ready(&mut r,undo).unwrap();crate::test_support::submit_ready(&mut twin,FramePacket {composite_all:true,..undo}).unwrap();
            }
            let mut contact=0;
            for (step,pair) in xs.windows(2).enumerate() {
                time+=0.01;
                let dabs=[material_dab(pair[0],300.,&style),material_dab(pair[1],300.,&style)];
                let counts=predicted_frame(&mut r,frame,target,&style,*stroke,&dabs,step==0,time);
                predicted_frame(&mut twin,FramePacket {composite_all:true,..frame},target,&style,*stroke,&dabs,step==0,time);
                if step==0 {assert!(counts.brush_acceptances>0,"{preset:?} stroke {stroke} starts on the per-frame path");}
                if in_contact(&counts) {contact+=1;if contact>1 && preset==DefaultBrushPreset::TexturedFlat {assert!(counts.preview_computations==0,"{preset:?} stroke {stroke} frame {step} stamps its preview: {counts:?}");}}
                let error=max_error(&display_pixels(&r),&display_pixels(&twin));
                assert!(error<1e-4,"{preset:?} stroke {stroke} frame {step} differs from a twin without contact by {error}");
            }
            assert!(contact>=3,"{preset:?} stroke {stroke} enters contact");
        }
    }
}

struct BrushContact {engine:layer_engine::CanvasEngine<WgpuRasterizer>,frames:Vec<(Option<u64>,Arc<crate::scene::SignatureFrame>,bool,bool)>,clock:u64,before:Vec<[f32;4]>}
fn settle_engine(engine:&mut layer_engine::CanvasEngine<WgpuRasterizer>,clock:&mut u64) {
    let deadline=std::time::Instant::now()+crate::READBACK_TIMEOUT;
    loop {
        *clock+=8_333_333;
        engine.render_frame_at(*clock).unwrap();engine.backend_mut().wait_idle().unwrap();
        if !engine.has_pending_input() && !engine.has_pending_document_edits() && engine.backend().next_frame()!=layer_render::FrameDemand::Work {break;}
        assert!(std::time::Instant::now()<deadline,"the engine settles");
    }
}
fn brush_contact(preset:DefaultBrushPreset)->BrushContact {
    use layer_engine::{CanvasEngine,PenEvent,PenPhase,SampleFlags,ViewTransform,input_queue};
    let extent=[2048,1024];let frames=12;let doc=document_at(extent);
    let brush=layer_core::default_brush(preset);
    let (mut input,consumer)=input_queue(64);
    let mut engine=CanvasEngine::new(renderer(&doc),doc,consumer,crate::test_support::view(extent),ViewTransform::IDENTITY).unwrap();
    engine.set_brush(brush.clone()).unwrap();
    if preset==DefaultBrushPreset::Eraser {engine.set_tool(layer_core::StrokeTool::Eraser);}
    if matches!(brush.execution,layer_core::BrushExecution::Clone|layer_core::BrushExecution::Heal|layer_core::BrushExecution::SpotHeal) {
        engine.set_retouch(Some(layer_core::RetouchSource::Editing));
        engine.set_clone_source(layer_core::CloneSource {point:Some(layer_core::Point {x:100.,y:700.}),offset:Some([-200.,400.]),aligned:true,flip:[false;2]});
    }
    let mut clock=1_000_000_000;
    settle_engine(&mut engine,&mut clock);
    let before=display_pixels(engine.backend());
    let mut recorded=Vec::new();
    for step in 0..=frames {
        clock+=8_333_333;
        let phase=if step==0 {PenPhase::Down}else if step==frames {PenPhase::Up}else {PenPhase::Move};
        input.push(PenEvent {timestamp_ns:clock,pressure:0.8,..crate::test_support::pen(step as u64+1,phase,[300.+40.*step as f32,300.],SampleFlags::PRIMARY)}).unwrap();
        let counts=crate::test_support::PassCounts::snapshot();let dabs=engine.backend().metrics.dabs;
        let deadline=std::time::Instant::now()+crate::READBACK_TIMEOUT;
        loop {
            engine.render_frame_at(clock).unwrap();engine.backend_mut().wait_idle().unwrap();
            if !engine.has_pending_input() && !engine.has_pending_document_edits() {break;}
            assert!(std::time::Instant::now()<deadline,"{preset:?} frame {step} is consumed");
            clock+=8_333_333;
        }
        let counts=crate::test_support::PassCounts::snapshot().delta(counts);
        let r=engine.backend();
        if step<frames {recorded.push((r.scale_display.as_ref().unwrap().contact_id(),held_frame(r),in_contact(&counts),r.metrics.dabs>dabs));}
    }
    settle_engine(&mut engine,&mut clock);
    BrushContact {engine,frames:recorded,clock,before}
}
fn fresh_view(doc:&layer_core::Document)->Vec<[f32;4]> {
    let mut frame=packet(doc.scene(),doc.composition().size);frame.composite_all=false;
    let mut fresh=renderer(doc);crate::test_support::submit_settled(&mut fresh,frame);display_pixels(&fresh)
}

#[test]
fn a_reduced_pencil_stroke_on_a_perceptual_photo_changes_display_texels_outside_its_damaged_rects_only_back_to_its_paint() {
    let (extent,frames,resting)=([2400,1600],24,16);
    let photo=rgba8_source(extent,|x,y| {
        let mut h=x.wrapping_mul(0x9E37_79B1)^y.wrapping_mul(0x85EB_CA77);h^=h>>15;h=h.wrapping_mul(0x2C1B_3C6D);h^=h>>12;
        let noise=((h&255)+((h>>8)&255)+((h>>16)&255)) as i32/4-96;
        let base=[90+(x*80/extent[0]) as i32,120-(y*60/extent[1]) as i32,110+((x+y)*50/(extent[0]+extent[1])) as i32];
        let [r,g,b]=base.map(|b|(b+noise).clamp(0,255) as u8);[r,g,b,255]
    });
    let doc=layer_color::photo_project(Arc::unwrap_or_clone(photo),Default::default(),"Ink".into(),SampleDepth::U8).unwrap();
    let target=doc.active_target().unwrap();
    let mut style=crate::layer_tests::preset_style(DefaultBrushPreset::Pencil);style.blend_space=doc.composition().blend;
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,4);frame.blend_space=doc.composition().blend;
    let [mut r,mut paint]=[renderer(&doc),renderer(&doc)];
    for r in [&mut r,&mut paint] {crate::test_support::submit_settled(r,frame);}
    let plan=r.scale_display.as_ref().unwrap().plan;let side=1u32<<plan.level;
    let xs:Vec<f32>=(0..=frames+1).map(|step|300.+40.*step.min(resting) as f32).collect();
    let dab=|x:f32|layer_render::Dab {radii:[500.;2],..material_dab(x,800.,&style)};
    let mut shown=display_pixels(&r);let mut previous=Vec::new();let mut moved=Vec::new();let mut held=Vec::new();
    for step in 0..=frames {
        let dabs=[dab(xs[step]),dab(xs[step+1])];
        let [persistent,preview]=predicted_batches(target,&style,1,&dabs,step==0);
        let persistent=layer_render::DabBatch {stroke_end:step==frames,..persistent};
        let batches=if step==frames {vec![persistent.clone()]}else {vec![persistent.clone(),preview]};
        let packet=FramePacket {dabs:&dabs,dab_batches:&batches,time_seconds:0.01*(step+1) as f32,..frame};
        crate::test_support::submit_ready(&mut r,packet).unwrap();
        held.push(r.scale_display.as_ref().unwrap().contact_id());
        crate::test_support::submit_ready(&mut paint,FramePacket {dabs:&dabs[..1],dab_batches:std::slice::from_ref(&persistent),..packet}).unwrap();
        let tiles=crate::brush_tiles::plan_packet(packet,|target|r.target_extent(target)).unwrap();
        let current:Vec<_>=tiles.get(1).into_iter().flatten().map(Damage::tile_region).collect();
        let damaged:Vec<_>=tiles[0].iter().map(Damage::tile_region).chain(current.iter().copied()).chain(previous).collect();
        let (now,painted)=(display_pixels(&r),display_pixels(&paint));
        let difference=|a:&[f32;4],b:&[f32;4]|a[..3].iter().zip(&b[..3]).map(|(a,b)|(a-b).abs()).fold(0f32,f32::max);
        let outside=(0..plan.size[1]).flat_map(|y|(0..plan.size[0]).map(move |x|[x,y])).filter_map(|[x,y]| {
            let index=(y*plan.size[0]+x) as usize;
            let texel=PixelRect::new(plan.bounds.min_x()+x*side,plan.bounds.min_y()+y*side,plan.bounds.min_x()+(x+1)*side,plan.bounds.min_y()+(y+1)*side);
            (difference(&now[index],&shown[index])>2e-3 && difference(&now[index],&painted[index])>1e-4 && damaged.iter().all(|rect|rect.intersect(texel).is_empty()))
                .then_some(difference(&now[index],&shown[index]))
        }).collect::<Vec<_>>();
        if step>0 && !outside.is_empty() {moved.push((step,outside.len(),outside.into_iter().fold(0f32,f32::max)));}
        shown=now;previous=current;
    }
    for r in [&mut r,&mut paint] {crate::test_support::submit_settled(r,frame);}
    let error=max_error(&display_pixels(&r),&display_pixels(&paint));
    assert!(held[0].is_some() && held[..frames].iter().all(|contact|*contact==held[0]) && held[frames].is_none(),
        "the contact begun on the stroke's first frame composes every frame until pen up ends it: {held:?}");
    assert!(moved.is_empty(),"frames after the first changing display texels outside their damaged rects to anything but the paint (frame, texels, largest change): {moved:?}");
    assert!(error<1e-4,"after pen-up the view differs from a renderer given only the persistent dabs by {error}");
}

fn wide_photo()->layer_core::Document {
    let extent=[4096,3072];
    let photo=rgba8_source(extent,|x,y| {
        let mut h=x.wrapping_mul(0x9E37_79B1)^y.wrapping_mul(0x85EB_CA77);h^=h>>15;h=h.wrapping_mul(0x2C1B_3C6D);h^=h>>12;
        let noise=(h&31) as u8;[30+noise+(x*40/extent[0]) as u8,90+noise+(y*40/extent[1]) as u8,40+noise,255]
    });
    layer_color::photo_project(Arc::unwrap_or_clone(photo),Default::default(),"Photo".into(),SampleDepth::U8).unwrap()
}
fn wide_frame(doc:&layer_core::Document)->FramePacket<'_> {
    let mut frame=packet(doc.scene(),doc.composition().size);frame.composite_all=false;frame.blend_space=doc.composition().blend;
    frame.view=crate::test_support::view([800,600]);frame.view.document_to_surface=[0.5,0.,0.,0.5,-800.,-600.];frame
}
fn ink(x:f32,y:f32,radius:f32)->layer_render::Dab {let mut dab=crate::tests::test_dab([x,y],[0.01,0.01,0.01,1.],1.);dab.radii=[radius;2];dab}
fn texels_inside(plan:display_mips::Plan,region:PixelRect)->Vec<([u32;2],usize)> {
    let (side,span)=(1u32<<plan.level,PAGE_SIZE<<plan.level);
    (0..plan.size[1]).flat_map(|y|(0..plan.size[0]).map(move|x|[x,y])).filter_map(|[x,y]| {
        let texel=PixelRect::new(plan.bounds.min_x()+x*side,plan.bounds.min_y()+y*side,plan.bounds.min_x()+(x+1)*side,plan.bounds.min_y()+(y+1)*side);
        (region.intersect(texel)==texel).then_some(([texel.min_x()/span,texel.min_y()/span],(y*plan.size[0]+x) as usize))
    }).collect()
}

#[test]
fn a_wide_dab_centred_just_off_screen_shows_its_ink_in_every_visible_cell_it_covers_in_its_own_frame() {
    let doc=wide_photo();let target=doc.active_target().unwrap();let frame=wide_frame(&doc);
    let visible=display_mips::view_bounds(frame.view,doc.composition().size,0).unwrap();
    let style=layer_render::DabStyle {blend_space:doc.composition().blend,..crate::layer_tests::preset_style(DefaultBrushPreset::GPen)};
    let dab=ink(3400.,1800.,1000.);
    let batch=layer_render::DabBatch {stroke_start:true,stroke_end:false,..dab_batch(target,style,dab.bounds())};
    let stroke=FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),..frame};
    let (plan,shown,settled)=crate::test_support::with_pace([2*object_cache::PASS_TAPS,crate::frame_pace::IDLE_TAPS],|| {
        let mut r=renderer(&doc);
        crate::test_support::submit_settled(&mut r,frame);
        crate::test_support::submit_ready(&mut r,stroke).unwrap();
        let shown=display_pixels(&r);
        let still=layer_render::Dab {flow:0.,..dab};
        let lift=layer_render::DabBatch {stroke_start:false,stroke_end:true,..batch.clone()};
        crate::test_support::submit_settled(&mut r,FramePacket {dabs:std::slice::from_ref(&still),dab_batches:std::slice::from_ref(&lift),time_seconds:0.02,..stroke});
        (r.scale_display.as_ref().unwrap().plan,shown,display_pixels(&r))
    });
    let reach=crate::pixel_rect::pixel_rect(dab.bounds(),plan.extent).intersect(plan.bounds);
    assert!(plan.level==1 && pages::coordinates(reach,plan.level).any(|cell|pages::bounds(cell,plan.level,plan.extent).intersect(visible).is_empty()),
        "the dab covers window cells outside the view at level 1");
    let stale:BTreeSet<_>=texels_inside(plan,visible).into_iter()
        .filter(|(_,index)|shown[*index][..3].iter().zip(&settled[*index][..3]).any(|(shown,settled)|(shown-settled).abs()>0.05)).map(|(cell,_)|cell).collect();
    assert!(stale.is_empty(),"the dab's own frame leaves visible cells under it without its ink: {stale:?}");
}

#[test]
fn a_reduced_preview_paints_where_only_it_covers_beside_a_persistent_dab_in_the_same_frame() {
    let doc=wide_photo();let extent=doc.composition().size;let target=doc.active_target().unwrap();
    let style=layer_render::DabStyle {blend_space:doc.composition().blend,..crate::layer_tests::preset_style(DefaultBrushPreset::GPen)};
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,8);frame.blend_space=doc.composition().blend;
    let dabs=[ink(2068.,1044.,60.),ink(2248.,1224.,40.)];
    let shown=|kinds:[layer_render::DabBatchKind;2]| {
        let batches=kinds.iter().zip(&dabs).enumerate().map(|(index,(kind,dab))|layer_render::DabBatch {kind:*kind,stroke_id:layer_core::StrokeId(1),first_dab:index as u32,dab_count:1,
            stroke_start:index==0,stroke_end:false,damage:dab.bounds(),..crate::test_support::dab_batch(target,style.clone(),dab.bounds())}).collect::<Vec<_>>();
        let mut r=renderer(&doc);layer_render::CanvasRenderer::set_working_layer(&mut r,doc.working.occurrence);
        crate::test_support::submit_settled(&mut r,frame);
        crate::test_support::submit_ready(&mut r,FramePacket {dabs:&dabs,dab_batches:&batches,time_seconds:0.01,..frame}).unwrap();
        let (plan,pixels)=(r.scale_display.as_ref().unwrap().plan,display_pixels(&r));
        assert_eq!((plan.level,r.preview_level),(3,if kinds[1]==layer_render::DabBatchKind::Preview {2}else {0}));
        texels_inside(plan,PixelRect::new(2232,1208,2264,1240)).into_iter().map(|(_,index)|pixels[index]).collect::<Vec<_>>()
    };
    let previewed=shown([layer_render::DabBatchKind::Persistent,layer_render::DabBatchKind::Preview]);
    let painted=shown([layer_render::DabBatchKind::Persistent;2]);
    assert!(painted.iter().all(|texel|texel[1]<0.25),"the dab inks its interior: {painted:?}");
    let error=max_error(&previewed,&painted);
    assert!(error<1e-2,"a level-2 preview beside the frame's persistent dab differs from the same dab painted by {error}: {previewed:?}");
}

#[test]
fn a_wide_stroke_crossing_the_view_edge_composes_in_the_contact_it_begins_at_pen_down_as_a_fresh_renderer_shows_it() {
    let doc=wide_photo();let view=wide_frame(&doc).view;
    let visible=display_mips::view_bounds(view,doc.composition().size,0).ok();
    let dabs=(0..5).map(|step|ink(3400.-60.*step as f32,1800.,1000.)).collect::<Vec<_>>();
    crate::test_support::with_pace([2*object_cache::PASS_TAPS,crate::frame_pace::IDLE_TAPS],||
        each_contact_frame_matches_a_fresh_renderer(&doc,view,1,DefaultBrushPreset::GPen,&dabs,&renderer,1..dabs.len(),visible,|_,_|{}));
}

#[derive(PartialEq)]
enum BrushFamily {DryOrRetouching,Smudge,Watercolor,Liquify}
fn brush_family(preset:DefaultBrushPreset)->BrushFamily {
    use layer_core::BrushExecution as E;
    match layer_render::DabStyle::for_brush(&layer_core::default_brush(preset),layer_core::StrokeTool::Brush).execution {
        E::Dry|E::Clone|E::Heal|E::SpotHeal=>BrushFamily::DryOrRetouching,E::Smudge=>BrushFamily::Smudge,E::Watercolor=>BrushFamily::Watercolor,
        E::Liquify=>BrushFamily::Liquify,
    }
}
fn presets_hold_their_contact_frame_until_pen_up(family:BrushFamily) {
    let presets=layer_core::DefaultBrushPreset::ALL.into_iter().filter(|preset|brush_family(*preset)==family).collect::<Vec<_>>();
    assert!(!presets.is_empty());
    let mut failures=Vec::new();
    for preset in presets {
        let BrushContact {mut engine,frames,mut clock,before}=brush_contact(preset);
        let start=frames.iter().position(|(id,..)|id.is_some());
        if preset==DefaultBrushPreset::LiquifyReconstruct {
            assert!(start.is_none() && !engine.can_undo(),"Reconstruct on a layer that was never liquified paints nothing, so it never starts a contact");
            continue;
        }
        let Some(start)=start else {failures.push(format!("{preset:?} never starts a contact"));continue;};
        if frames.iter().position(|(..,painted)|*painted)!=Some(start) {failures.push(format!("{preset:?} starts its contact on frame {start}, not on its first painting frame"));}
        if let Some(k)=(start+1..frames.len()).find(|k|!(frames[*k].0==frames[k-1].0 && Arc::ptr_eq(&frames[*k].1,&frames[k-1].1) && frames[*k].2)) {
            failures.push(format!("{preset:?} contact frame {k} does not hold the contact's frame"));
        }
        if max_error(&display_pixels(engine.backend()),&before)==0. {failures.push(format!("{preset:?} paints nothing"));}
        failures.extend(history_errors(preset,&mut engine,&mut clock,&before));
    }
    assert!(failures.is_empty(),"{}",failures.join("\n"));
}
fn history_errors(preset:DefaultBrushPreset,engine:&mut layer_engine::CanvasEngine<WgpuRasterizer>,clock:&mut u64,before:&[[f32;4]])->Vec<String> {
    let painted=fresh_view(engine.document());
    ["pen-up","undo","redo"].into_iter().filter_map(|step| {
        if step!="pen-up" {
            assert!(if step=="redo" {engine.redo().unwrap()}else {engine.undo().unwrap()},"{preset:?} {step}");
            settle_engine(engine,clock);
        }
        let error=max_error(&display_pixels(engine.backend()),if step=="undo" {before}else {&painted});
        (error>=1e-4).then(||format!("{preset:?} after {step} differs from a fresh renderer by {error}"))
    }).collect()
}

#[test]
fn dry_and_retouching_presets_hold_their_contact_frame_until_pen_up() {presets_hold_their_contact_frame_until_pen_up(BrushFamily::DryOrRetouching);}

#[test]
fn smudge_presets_hold_their_contact_frame_until_pen_up() {presets_hold_their_contact_frame_until_pen_up(BrushFamily::Smudge);}

#[test]
fn liquify_presets_hold_their_contact_frame_until_pen_up() {presets_hold_their_contact_frame_until_pen_up(BrushFamily::Liquify);}

#[test]
fn watercolor_presets_settle_into_the_paint_a_fresh_renderer_shows_through_undo_and_redo() {
    let presets=layer_core::DefaultBrushPreset::ALL.into_iter().filter(|preset|brush_family(*preset)==BrushFamily::Watercolor).collect::<Vec<_>>();
    assert!(!presets.is_empty());
    for preset in presets {
        let BrushContact {mut engine,mut clock,before,..}=brush_contact(preset);
        let pigmented=layer_core::default_brush(preset).wet_mix.dilution<1.;
        assert_eq!(max_error(&display_pixels(engine.backend()),&before)>0.,pigmented,"{preset:?} paints a mark only with pigment");
        let deadline=std::time::Instant::now()+crate::READBACK_TIMEOUT;
        while engine.is_wet() || engine.wet_refresh_pending() {
            assert!(std::time::Instant::now()<deadline,"{preset:?} captures its settled paint before history navigation");
            std::thread::sleep(std::time::Duration::from_millis(5));
            settle_engine(&mut engine,&mut clock);
        }
        let errors=history_errors(preset,&mut engine,&mut clock,&before);
        assert!(errors.is_empty(),"{}",errors.join("\n"));
    }
}

fn fit_liquify_drag(mut observe:impl FnMut(&WgpuRasterizer,usize,&[layer_render::Dab;2],&crate::test_support::PassCounts,&[crate::test_support::Composed])) {
    let extent=[8192,1024];let doc=document_at(extent);let target=primary_target(&doc);
    let mut style=crate::layer_tests::preset_style(DefaultBrushPreset::LiquifyPush);
    style.liquify=Some(Arc::new(layer_core::liquify::Context::for_source(doc.artwork.paint.get(primary_paint(&doc)).unwrap(),false)));
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,4);
    let [mut r,mut twin]=[renderer(&doc),renderer(&doc)];
    crate::test_support::submit_settled(&mut r,frame);crate::test_support::submit_settled(&mut twin,frame);
    let push=|x:f32| {let mut dab=stroke_dab(x,512.);dab.radii=[140.;2];dab.motion=[40.,0.];dab.material[3]=1.;dab};
    let mut contact=0;
    for step in 0..18usize {
        let x=300.+300.*step as f32;let time=0.01*(step+1) as f32;
        let dabs=[push(x),push(x+45.)];
        let (counts,written)=crate::test_support::compositions(||predicted_frame(&mut r,frame,target,&style,1,&dabs,step==0,time));
        predicted_frame(&mut twin,FramePacket {composite_all:true,..frame},target,&style,1,&dabs,step==0,time);
        if in_contact(&counts) {contact+=1;}
        let error=max_error(&display_pixels(&r),&display_pixels(&twin));
        assert!(error<1e-4,"Liquify contact frame {step} differs from a twin that composes every frame by {error}");
        observe(&r,step,&dabs,&counts,&written);
    }
    assert!(contact>=16,"the drag stays in contact: {contact} frames");
}

fn window_cells(r:&WgpuRasterizer,written:&[crate::test_support::Composed])->BTreeMap<[u32;2],Vec<u64>> {
    let window=r.scale_display.as_ref().unwrap().pixels.root().unwrap();
    let (side,span)=(1<<window.plan.level,PAGE_SIZE<<window.plan.level);
    let mut cells=BTreeMap::<[u32;2],Vec<u64>>::new();
    for (_,[x,y,width,height]) in written.iter().filter(|(texture,_)|*texture==window.texture) {
        let origin=[window.plan.bounds.min_x()+x*side,window.plan.bounds.min_y()+y*side];
        cells.entry(origin.map(|value|value/span)).or_default().push(u64::from(*width)*u64::from(*height));
    }
    cells
}

#[test]
fn a_fit_liquify_drag_composes_only_near_its_brush_and_matches_a_twin_that_composes_every_frame() {
    fit_liquify_drag(|r,step,dabs,counts,_| {
        let (x,height)=(dabs[0].center.x as u32,r.document_extent[1]);
        let texels=u64::from(PAGE_SIZE>>r.scale_display.as_ref().unwrap().plan.level).pow(2);
        let near=page_coordinates(PixelRect::new(x.saturating_sub(512),0,x+557,height)).count() as u64*texels+u64::from(PAGE_SIZE).pow(2);
        assert!(step<4 || counts.composed_texels<=near,
            "Liquify contact frame {step} composes {} texels, more than the {near} of the pages within two pages of its brush and one cell it enters",counts.composed_texels);
    });
}

#[test]
fn a_carried_liquify_cell_beside_its_moving_tip_composes_no_texels_while_the_tip_cell_composes_once() {
    let mut previous:Vec<layer_render::Dab>=Vec::new();
    let mut carrying=0;
    fit_liquify_drag(|r,step,dabs,counts,written| {
        let span=PAGE_SIZE<<r.scale_display.as_ref().unwrap().plan.level;
        let cells=window_cells(r,written);
        let near=|cell:[u32;2]|dabs.iter().chain(&previous).any(|dab| {
            let (bounds,reach)=(dab.bounds(),PAGE_SIZE as f32);
            [(cell[0],bounds.min.x,bounds.max.x),(cell[1],bounds.min.y,bounds.max.y)].into_iter()
                .all(|(at,low,high)|((at*span) as f32)<high+reach && (((at+1)*span) as f32)>low-reach)
        });
        let predicted:BTreeSet<[u32;2]>=r.sole_preview_declaration().and_then(|preview|preview.contact_outputs())
            .into_iter().flatten().map(|tile|tile.map(|value|value*PAGE_SIZE/span)).collect();
        let carried:Vec<_>=predicted.iter().copied().filter(|cell|!near(*cell)).collect();
        let tip=[dabs[0].center.x as u32/span,dabs[0].center.y as u32/span];
        let context=format!("frame {step}: composed texels by cell {cells:?}, carried cells {carried:?}, tip {tip:?}");
        previous=dabs.to_vec();
        if !in_contact(counts) {return;}
        carrying+=usize::from(!carried.is_empty());
        assert!(cells.values().all(|texels|texels.len()==1),"each composed cell has one composition in {context}");
        for cell in carried {
            assert_eq!(cells.get(&cell).map_or(0,|texels|texels.iter().sum()),0,"the carried cell {cell:?} composes no texels in {context}");
        }
        let tip_texels=cells.get(&tip).map_or(0,|texels|texels.iter().sum::<u64>());
        assert!((1..=u64::from(PAGE_SIZE).pow(2)).contains(&tip_texels),"the tip cell composes its change, at most one cell, in {context}");
    });
    assert!(carrying>=10,"the drag carries unresolved cells behind its tip in {carrying} contact frames");
}

#[test]
fn a_contact_frame_decides_the_tiles_its_brush_wrote_from_its_writes_as_a_declaration_would() {
    for preset in [DefaultBrushPreset::TexturedFlat] {
        let extent=[2048,1024];let doc=document_at(extent);let target=primary_target(&doc);let style=crate::layer_tests::preset_style(preset);
        let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,4);
        let mut r=renderer(&doc);
        crate::test_support::submit_settled(&mut r,frame);
        let xs=[480.,500.,520.,540.,560.,580.];
        let mut checked=0;
        for (step,pair) in xs.windows(2).enumerate() {
            let counts=predicted_frame(&mut r,frame,target,&style,1,&[material_dab(pair[0],300.,&style),material_dab(pair[1],300.,&style)],step==0,0.01*(step+1) as f32);
            if step==0 || !in_contact(&counts) {continue;}
            let cache=r.scale_display.take().expect("a view cache");
            let compared=cache.contact_decisions_differ_from_a_declaration(&r,doc.scene());
            r.scale_display=Some(cache);
            let (declared,differing)=compared.expect("the written tiles declare");
            assert!(declared>0,"{preset:?} contact frame {step} has written tiles");
            assert!(differing.is_empty(),"{preset:?} contact frame {step} decides written tiles unlike a declaration: {}",differing.join(", "));
            assert_eq!(counts.contact_declarations,0,"{preset:?} contact frame {step} declares no tile its brush wrote: {counts:?}");
            checked+=1;
        }
        assert!(checked>=3,"{preset:?} stays in contact");
    }
}

#[test]
fn a_stroke_crossing_into_a_cell_without_its_halves_keeps_every_dab_and_shows_the_crossing_within_the_stroke() {
    let extent=[2048,1024];
    let mut doc=document_at(extent);
    let below=paint_occurrence(&mut doc,"Below",Some(rgba8_source(extent,|x,y|[(x/9) as u8,(y/5) as u8,140,255])));
    let working=doc.scene().position(doc.working.occurrence.unwrap()).unwrap();
    insert_occurrence(&mut doc,below,working+1);
    let target=doc.active_target().unwrap();
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,4);
    let [mut r,mut twin]=[renderer(&doc),renderer(&doc)];
    for r in [&mut r,&mut twin] {crate::test_support::submit_settled(r,frame);}
    let unready=PixelRect::new(1024,0,2048,1024);
    {let cache=r.scale_display.as_ref().unwrap();evict_composite_pages(cache,&[unready]);assert!(cache.pivot_missing(unready));}
    let xs=[700.,800.,900.,1000.,1100.,1200.,1300.,1400.,1400.,1400.,1400.,1400.];
    let original=display_pixels(&r);let level_side=4;
    let photo=doc.scene().source_target(below).unwrap();
    let reductions=|r:&WgpuRasterizer|r.scene.as_ref().unwrap().scale_sources.entries[&photo].updates;
    let settled=reductions(&r);
    let ink=|pixels:&[[f32;4]],x:f32|{let index=(500/level_side*(extent[0]/level_side)+x as u32/level_side) as usize;max_error(&pixels[index..=index],&original[index..=index])};
    let mut crossed=None;
    for (step,x) in xs.iter().enumerate() {
        let dab=stroke_dab(*x,500.);let batch=stroke_batch(target,&dab,step==0,step+1==xs.len());
        let next=FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),time_seconds:0.01*(step+1) as f32,..frame};
        crate::test_support::submit_ready(&mut r,next).unwrap();
        crate::test_support::submit_ready(&mut twin,FramePacket {composite_all:true,..next}).unwrap();
        if *x>=1400. && crossed.is_none() && ink(&display_pixels(&r),1400.)>0.1 {crossed=Some(step);}
        assert_eq!(reductions(&r),settled,"the stroke reduces only its own layer");
    }
    assert!(crossed.is_some_and(|step|step+1<xs.len()),"the dab in the cell without halves shows within the stroke: {crossed:?}");
    for r in [&mut r,&mut twin] {crate::test_support::submit_settled(r,frame);}
    let error=max_error(&display_pixels(&r),&display_pixels(&twin));
    assert!(error<1e-4,"every dab keeps its ink across the crossing: {error}");
}

fn over_a_photo(extent:[u32;2])->(Document,layer_core::OccurrenceHandle) {
    let mut doc=Document::new(PortableId::random(),extent[0],extent[1],layer_core::DocumentNames {paint:"Current ink".into(),paper:"Paper".into()});
    let below=paint_occurrence(&mut doc,"Below",Some(rgba8_source(extent,|x,y|[(x/17) as u8,(y/9) as u8,140,255])));
    let working=doc.scene().position(doc.working.occurrence.unwrap()).unwrap();
    insert_occurrence(&mut doc,below,working+1);
    (doc,below)
}
fn chill(r:&WgpuRasterizer,doc:&Document,lower:SourceTarget,holes:&[PixelRect])->crate::test_support::GatedStore {
    let cache=r.scale_display.as_ref().unwrap();
    evict_composite_pages(cache,holes);
    for hole in holes {
        cache.evict_window(*hole);
        for level in 0..=cache.plan.level as u32 {cache.pages.lock().unwrap().discard_source_chunks(lower,level,*hole);}
    }
    let photo=doc.scene().paint_base(lower).unwrap().image.storage().clone();
    let stored=SourceImage {tiles:photo.tiles.iter().filter(|(tile,_)|holes.iter().any(|hole|!page_rect(**tile).intersect(*hole).is_empty())).map(|(tile,blob)|(*tile,blob.clone())).collect(),..(*photo).clone()};
    let store=crate::test_support::GatedStore::new(&layer_core::raster_storage::RetainedTiles::from_sources([&stored]),false);
    r.device.source_samples.trim_to(0);
    r.source_tiles.borrow().release_ready();r.source_tiles.borrow_mut().retire_evicted();
    store
}
fn shows_cell(r:&WgpuRasterizer,coordinate:[u32;2])->bool {
    let cache=r.scale_display.as_ref().unwrap();
    let index=pages::coordinates(cache.plan.bounds,cache.plan.level).position(|cell|cell==coordinate).unwrap();
    crate::test_support::published_coverage(crate::test_support::coverage_hash(&cache.geometry)).is_some_and(|coverage|coverage.written[index/32]>>(index%32)&1==1)
}

#[test]
fn a_stroke_over_a_cold_fit_view_keeps_one_contact_from_pen_down_while_its_holes_fill() {
    let extent=[4096,2048];
    let (mut doc,below)=over_a_photo(extent);
    let above=paint_occurrence(&mut doc,"Above",Some(rgba8_source(extent,|x,y|[90,(x/13) as u8,(y/7) as u8,128])));
    coverage_mask(&mut doc,above,[0,0],Some(layer_core::Selection::polygon(vec![
        layer_core::Point {x:1800.,y:300.},layer_core::Point {x:2600.,y:300.},layer_core::Point {x:2600.,y:700.},layer_core::Point {x:1800.,y:700.},
    ]).unwrap()));
    insert_occurrence(&mut doc,above,0);
    let (ink,lower)=(doc.active_target().unwrap(),doc.scene().source_target(below).unwrap());
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,4);
    let xs=[1500.,1600.,1700.,1800.,1900.,2100.,2200.,2300.,2310.];
    let draw=|r:&mut WgpuRasterizer,step:usize,all:bool| {
        let dab=stroke_dab(xs[step],500.);let batch=stroke_batch(ink,&dab,step==0,step+1==xs.len());
        crate::test_support::submit_ready(r,FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),time_seconds:0.01*(step+1) as f32,composite_all:all,..frame}).unwrap();
        crate::test_support::complete(r);
    };
    let mut twin=renderer(&doc);
    crate::test_support::submit_settled(&mut twin,frame);
    for step in 0..xs.len() {draw(&mut twin,step,true);}
    crate::test_support::submit_settled(&mut twin,frame);
    let expected=display_pixels(&twin);
    let mut r=renderer(&doc);
    crate::test_support::submit_settled(&mut r,frame);
    let plan=r.scale_display.as_ref().unwrap().plan;
    assert!(plan.level==2 && r.scale_display.as_ref().unwrap().overview.is_none(),"the fit view is one level-2 window without an overview");
    let kept=[[0,0],[1,0],[0,1]];
    let holes=pages::coordinates(plan.bounds,plan.level).filter(|coordinate|!kept.contains(coordinate)).map(|coordinate|pages::bounds(coordinate,plan.level,plan.extent)).collect::<Vec<_>>();
    let store=chill(&r,&doc,lower,&holes);
    let complete=|r:&WgpuRasterizer|pages::coordinates(plan.bounds,plan.level).all(|coordinate|shows_cell(r,coordinate));
    let original=display_pixels(&r);
    let texel=|x:f32|(500/4*(extent[0]/4)+x as u32/4) as usize;
    let (signal,woken)=std::sync::mpsc::channel();
    r.set_preparation_wake(Arc::new(move||{let _=signal.send(());}));
    let (mut contact,mut gated)=(None,0);
    for step in 0..xs.len()-1 {
        draw(&mut r,step,false);
        let id=r.scale_display.as_ref().unwrap().contact_id();
        if step==0 {assert!(id.is_some(),"the stroke over a cold fit view begins its contact at pen down");contact=id;}
        assert_eq!(id,contact,"frame {step} keeps the contact begun at pen down");
        if step<5 {assert!(max_error(&display_pixels(&r)[texel(xs[step])..=texel(xs[step])],&original[texel(xs[step])..=texel(xs[step])])>0.1,"frame {step} shows its dab in the written cell");continue;}
        gated+=usize::from(store.gate.reads.load(std::sync::atomic::Ordering::Acquire)>0);
        assert!(!shows_cell(&r,[2,0]),"the masked hole the stroke reaches keeps its coverage while its decode is held at frame {step}");
    }
    assert!(gated>0,"the hole's decode is held while the stroke reaches it");
    store.gate.release();
    let (idle,deadline)=(FramePacket {dabs:&[],dab_batches:&[],..frame},std::time::Instant::now()+crate::test_support::WAIT_BOUND);
    while !complete(&r) {
        assert!(std::time::Instant::now()<deadline,"the contact fills every hole while the pen rests before pen up: {:?}",
            pages::coordinates(plan.bounds,plan.level).filter(|coordinate|!shows_cell(&r,*coordinate)).collect::<Vec<_>>());
        let _=woken.recv_timeout(std::time::Duration::from_millis(5));
        crate::test_support::submit_ready(&mut r,idle).unwrap();crate::test_support::complete(&r);
        assert_eq!(r.scale_display.as_ref().unwrap().contact_id(),contact,"the resting pen keeps its contact while the holes fill");
    }
    draw(&mut r,xs.len()-1,false);
    crate::test_support::submit_settled(&mut r,frame);
    let error=max_error(&display_pixels(&r),&expected);
    assert!(error<1e-4,"after pen up the cold view matches a twin that composed every frame: {error}");
}

#[test]
fn view_publishes_every_dab_of_a_contact_over_a_cold_fit_view_while_a_remote_hole_waits() {
    let extent=[4096,2048];
    let (doc,below)=over_a_photo(extent);
    let (ink,lower)=(doc.active_target().unwrap(),doc.scene().source_target(below).unwrap());
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,4);
    let mut r=renderer(&doc);
    crate::test_support::submit_settled(&mut r,frame);
    let plan=r.scale_display.as_ref().unwrap().plan;
    let _store=chill(&r,&doc,lower,&[pages::bounds([3,1],plan.level,plan.extent)]);
    let mut contact=None;
    for step in 0..8 {
        let dab=stroke_dab(1300.+60.*step as f32,500.);let batch=stroke_batch(ink,&dab,step==0,false);
        let (revision,before)=(r.composite_revision,display_pixels(&r));
        crate::test_support::submit_ready(&mut r,FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),time_seconds:0.01*(step+1) as f32,..frame}).unwrap();
        crate::test_support::complete(&r);
        let (painted,damage)=(crate::pixel_rect::pixel_rect(dab.bounds(),extent),r.composite_damage_since(revision).unwrap_or(PixelRect::EMPTY));
        assert!(damage.intersect(painted)==painted,"frame {step} publishes its dab {painted:?} from the view, not {damage:?}");
        let at=(500/4*(extent[0]/4)+dab.center.x as u32/4) as usize;
        assert!(max_error(&display_pixels(&r)[at..=at],&before[at..=at])>0.1,"frame {step} shows its dab");
        if step==0 {contact=r.scale_display.as_ref().unwrap().contact_id();}
        assert!(contact.is_some() && r.scale_display.as_ref().unwrap().contact_id()==contact,"frame {step} draws in the contact begun at pen down");
        assert!(!shows_cell(&r,[3,1]),"the remote hole still waits at frame {step}");
    }
}

#[test]
fn a_stroke_begun_over_an_all_cold_fit_view_reduces_the_pages_it_claims_only_from_inputs_it_accepted() {
    let extent=[4096,2048];
    let (doc,below)=over_a_photo(extent);
    let (ink,lower)=(doc.active_target().unwrap(),doc.scene().source_target(below).unwrap());
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,4);
    let xs=[1300.,1360.,1420.,1480.,1540.];
    let draw=|r:&mut WgpuRasterizer,step:usize,all:bool| {
        let dab=stroke_dab(xs[step],500.);let batch=stroke_batch(ink,&dab,step==0,step+1==xs.len());
        crate::test_support::submit_ready(r,FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),time_seconds:0.01*(step+1) as f32,composite_all:all,..frame}).unwrap();
        crate::test_support::complete(r);
    };
    let mut twin=renderer(&doc);
    crate::test_support::submit_settled(&mut twin,frame);
    for step in 0..xs.len() {draw(&mut twin,step,true);}
    crate::test_support::submit_settled(&mut twin,frame);
    let expected=display_pixels(&twin);
    let mut r=renderer(&doc);
    crate::test_support::submit_settled(&mut r,frame);
    let plan=r.scale_display.as_ref().unwrap().plan;
    let holes=pages::coordinates(plan.bounds,plan.level).map(|coordinate|pages::bounds(coordinate,plan.level,plan.extent)).collect::<Vec<_>>();
    let store=chill(&r,&doc,lower,&holes);
    {
        let cache=r.scale_display.as_ref().unwrap();
        for hole in &holes {for level in 0..=plan.level as u32 {cache.pages.lock().unwrap().discard_source_chunks(ink,level,*hole);}}
    }
    let original=display_pixels(&r);
    let texel=(500/4*(extent[0]/4)+xs[0] as u32/4) as usize;
    let inked=|r:&WgpuRasterizer|max_error(&display_pixels(r)[texel..=texel],&original[texel..=texel])>0.1;
    let (signal,woken)=std::sync::mpsc::channel();
    r.set_preparation_wake(Arc::new(move||{let _=signal.send(());}));
    draw(&mut r,0,false);
    let contact=r.scale_display.as_ref().unwrap().contact_id();
    assert!(contact.is_some() && !inked(&r),"the stroke begins its contact at pen down while every cell waits for its photo");
    for step in 1..3 {draw(&mut r,step,false);}
    store.gate.release();
    let (idle,deadline)=(FramePacket {dabs:&[],dab_batches:&[],..frame},std::time::Instant::now()+crate::test_support::WAIT_BOUND);
    while !inked(&r) {
        assert!(std::time::Instant::now()<deadline,"the resting pen shows the cell under its dabs once the photo arrives");
        let _=woken.recv_timeout(std::time::Duration::from_millis(5));
        crate::test_support::submit_ready(&mut r,idle).unwrap();crate::test_support::complete(&r);
    }
    assert_eq!(r.scale_display.as_ref().unwrap().contact_id(),contact,"the resting pen keeps the contact begun at pen down");
    for step in 3..xs.len() {draw(&mut r,step,false);}
    crate::test_support::submit_settled(&mut r,frame);
    let error=max_error(&display_pixels(&r),&expected);
    assert!(error<1e-4,"after pen up the cold view matches a twin that composed every frame: {error}");
}

#[test]
fn a_memory_trim_during_a_stroke_ends_the_contact_for_cells_it_did_not_declare_instead_of_stopping_the_canvas() {
    let extent=[2048,1024];
    let mut doc=Document::new(PortableId::random(),extent[0],extent[1],layer_core::DocumentNames {paint:"Current ink".into(),paper:"Paper".into()});
    let below=paint_occurrence(&mut doc,"Below",Some(rgba8_source(extent,|x,y|[(x/9) as u8,(y/5) as u8,140,255])));
    let working=doc.scene().position(doc.working.occurrence.unwrap()).unwrap();
    insert_occurrence(&mut doc,below,working+1);
    let (ink,lower)=(doc.active_target().unwrap(),doc.scene().source_target(below).unwrap());
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,2);
    let [mut r,mut twin]=[renderer(&doc),renderer(&doc)];
    let submit=|r:&mut WgpuRasterizer,target:SourceTarget,stroke:u64,[x,y]:[f32;2],[start,end]:[bool;2],time:f32| {
        let dab=stroke_dab(x,y);let batch=layer_render::DabBatch {stroke_id:layer_core::StrokeId(stroke),..stroke_batch(target,&dab,start,end)};
        crate::test_support::submit_ready(r,FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),time_seconds:time,..frame})
    };
    for r in [&mut r,&mut twin] {
        crate::test_support::submit_settled(r,frame);
        for (step,x) in [1150.,1200.,1250.,1300.,1350.].into_iter().enumerate() {submit(r,ink,1,[x,250.],[step==0,false],0.01*(step+1) as f32).unwrap();}
        submit(r,ink,1,[1800.,800.],[false,true],0.06).unwrap();
        layer_render::CanvasRenderer::set_working_layer(r,Some(below));
    }
    let mut trimmed=None;
    for step in 0..16 {
        let time=0.1+0.01*step as f32;
        submit(&mut twin,lower,2,[300.+10.*step as f32,700.],[step==0,false],time).unwrap();
        submit(&mut r,lower,2,[300.+10.*step as f32,700.],[step==0,false],time)
            .expect("a stroke frame after a memory trim ends the contact instead of stopping the canvas");
        let cache=r.scale_display.as_ref().unwrap();
        if trimmed.is_none() && cache.gesture.is_some() {
            assert!(cache.pivot_missing(cache.plan.bounds),"the contact begins without the halves of some cells it shows");
            r.scene.as_ref().unwrap().release_pages_by(u64::MAX);
            trimmed=Some(step);
        }
    }
    assert!(trimmed.is_some_and(|step|step<15),"the stroke on the selected layer enters contact before its last frame: {trimmed:?}");
    for r in [&mut r,&mut twin] {
        submit(r,lower,2,[460.,700.],[false,true],0.3).unwrap();
        crate::test_support::submit_settled(r,frame);
    }
    let error=max_error(&display_pixels(&r),&display_pixels(&twin));
    assert!(error<1e-4,"the trimmed renderer keeps every dab and recomposes the cells it released: {error}");
}

pub(crate) fn layered_fit(doc:&layer_core::Document)->(WgpuRasterizer,FramePacket<'_>) {
    let extent=doc.composition().size;let scale=1200./extent[1] as f32;
    let r=crate::memory::memory_tests::renderer(doc.composition().color,layer_core::DeviceMemoryFacts {budget_bytes:Some(8<<30),..Default::default()}).unwrap();
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;
    frame.view.width_px=1920;frame.view.height_px=1200;frame.view.document_to_surface=[scale,0.,0.,scale,(1920.-scale*extent[0] as f32)/2.,0.];
    (r,frame)
}
pub(crate) fn named(doc:&layer_core::Document,name:&str)->layer_core::OccurrenceHandle {
    doc.scene().order().iter().copied().find(|handle|doc.scene().occurrence(*handle).unwrap().name.as_ref()==name).unwrap()
}
fn pencil(x:f32,y:f32,radius:f32,style:&layer_render::DabStyle)->layer_render::Dab {
    let mut dab=material_dab(x,y,style);dab.radii=[radius;2];dab.previous=[radius,radius,1.,0.];dab.motion=[8.,0.];dab
}
pub(crate) fn pencil_frame(r:&mut WgpuRasterizer,frame:FramePacket<'_>,target:SourceTarget,stroke:u64,[x,y]:[f32;2],radius:f32,step:usize)->crate::test_support::PassCounts {
    let style=crate::layer_tests::preset_style(DefaultBrushPreset::Pencil);
    let x=x+16.*step as f32;
    let counts=predicted_frame(r,frame,target,&style,stroke,&[pencil(x,y,radius,&style),pencil(x+8.,y,radius,&style)],step==0,0.01*(step+1) as f32);
    crate::test_support::complete(r);counts
}
pub(crate) fn pencil_lift(r:&mut WgpuRasterizer,frame:FramePacket<'_>,target:SourceTarget,stroke:u64,[x,y]:[f32;2],radius:f32) {
    let style=crate::layer_tests::preset_style(DefaultBrushPreset::Pencil);
    let last=pencil(x,y,radius,&style);let end=layer_render::DabBatch {stroke_id:layer_core::StrokeId(stroke),stroke_start:false,stroke_end:true,..dab_batch(target,style,last.bounds())};
    crate::test_support::submit_ready(r,FramePacket {dabs:std::slice::from_ref(&last),dab_batches:std::slice::from_ref(&end),time_seconds:1.,..frame}).unwrap();
    crate::test_support::complete(r);
}
fn pencil_cells(r:&WgpuRasterizer,[x,y]:[f32;2],radius:f32)->usize {
    let plan=r.scale_display.as_ref().unwrap().plan;let style=crate::layer_tests::preset_style(DefaultBrushPreset::Pencil);
    [x,x+8.].into_iter().flat_map(|x|pages::coordinates(crate::pixel_rect::pixel_rect(pencil(x,y,radius,&style).bounds(),plan.extent).intersect(plan.bounds),plan.level))
        .collect::<BTreeSet<_>>().len()
}
struct MaskedExposureFixture {
    doc: Document,
    below: OccurrenceHandle,
    ink: SourceTarget,
    blocked: [u32; 2],
    masked: Arc<layer_core::raster::TileBlob>,
    photo: Arc<SourceImage>,
}

fn masked_exposure_fixture() -> MaskedExposureFixture {
    let extent = [2048, 512];
    let mut doc = Document::new(PortableId::random(), extent[0], extent[1], layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    let below = paint_occurrence(&mut doc, "Below", Some(rgba8_source(extent, |x, y| [(x / 5) as u8, (y / 3) as u8, 140, 255])));
    let working = doc.scene().position(doc.working.occurrence.unwrap()).unwrap();
    insert_occurrence(&mut doc, below, working + 1);
    let mut program = (*crate::tests::fixture("exposure").program()).clone();
    program.resolution = layer_core::EffectResolution::Display;
    let mut effect = layer_core::EffectInstance::new(Arc::new(program));
    effect.set("exposure", layer_core::EffectValue::Number(0.6)).unwrap();
    let filter = effect_occurrence(&mut doc, effect, "Filter");
    let mask = coverage_mask(&mut doc, filter, [0, 0], Some(layer_core::Selection::polygon(vec![
        layer_core::Point { x: 270., y: 20. }, layer_core::Point { x: 500., y: 20. },
        layer_core::Point { x: 500., y: 240. }, layer_core::Point { x: 270., y: 240. },
    ]).unwrap()));
    insert_occurrence(&mut doc, filter, 0);
    let ink = doc.active_target().unwrap();
    let blocked = [1, 0];
    let masked = doc.artwork.coverage.get(mask).unwrap().raster.wait_data().unwrap().tiles.iter()
        .find(|(key, _)| key.coordinate == blocked).map(|(_, tile)| tile.wait_backing().unwrap())
        .expect("the mask stores a tile under the blocked cell");
    let photo = doc.scene().paint_base(doc.scene().source_target(below).unwrap()).unwrap().image.storage().clone();
    MaskedExposureFixture { doc, below, ink, blocked, masked, photo }
}

fn masked_exposure_frame(doc: &Document) -> FramePacket<'_> {
    let mut frame = packet(doc.scene(), [2048, 512]);
    frame.composite_all = false;
    frame.view = crate::test_support::view([640, 512]);
    frame
}

fn texel_pair(r: &WgpuRasterizer, x: u32) -> [[f32; 4]; 2] {
    let display = r.scale_display.as_ref().unwrap();
    [display, display.overview.as_deref().expect("the partial view keeps an overview")].map(|cache| {
        let image = cache.pixels.root().unwrap();
        super::window_pixels(r, image, display_mips::Plan { bounds: PixelRect::new(x, 128, x + 2, 130), ..image.plan })[0]
    })
}

fn evict_unused_sources(r: &mut WgpuRasterizer, only: Option<&Arc<layer_core::raster::TileBlob>>) {
    r.device.source_samples.trim_to(0);
    match only {
        Some(blob) => r.source_tiles.borrow().release_ready_raster(blob),
        None => r.source_tiles.borrow().release_ready(),
    }
    r.source_tiles.borrow_mut().retire_evicted();
}

fn assert_raster_cold(r: &WgpuRasterizer, blob: &Arc<layer_core::raster::TileBlob>) {
    let spaces = [
        layer_core::color::RgbSpace::Srgb,
        layer_core::color::RgbSpace::DisplayP3,
        layer_core::color::RgbSpace::AdobeRgb,
        layer_core::color::RgbSpace::ProPhoto,
    ];
    assert!(!r.source_tiles.borrow().has_raster_slot(blob), "evicted tile must have no GPU slot");
    for from in spaces {
        for to in spaces {
            assert!(r.source_tiles.borrow().prepared_raster_any_view(blob, from, to).is_none(),
                "evicted tile must have no prepared view for {from:?}->{to:?}");
        }
    }
    assert!(r.device.source_samples.cached(blob).unwrap().is_none(), "evicted tile must have no cached CPU samples");
    assert!(!r.source_results.iter().any(|(_, work, _)| matches!(work, crate::object_image_mips::PreparedImageWork::Raster(tile) if Arc::ptr_eq(&tile.blob, blob))),
        "evicted tile must have no held decode result");
}

fn a_cell_blocked_on_a_decode_mid_contact_keeps_its_ink_while_its_neighbour_writes(lift:bool) {
    let MaskedExposureFixture { doc, ink, blocked, masked, photo, .. } = masked_exposure_fixture();
    let frame = masked_exposure_frame(&doc);
    let idle=FramePacket {dabs:&[],dab_batches:&[],..frame};
    let style=crate::layer_tests::preset_style(DefaultBrushPreset::Pencil);
    let xs=[380.,400.,420.,496.,500.,504.,508.];
    let draw=|r:&mut WgpuRasterizer,step:usize| {
        predicted_frame(r,frame,ink,&style,1,&[pencil(xs[step],128.,12.,&style),pencil(xs[step]+12.,128.,12.,&style)],step==0,0.01*(step+1) as f32);
        crate::test_support::complete(r);
    };
    let texels=|r:&WgpuRasterizer| texel_pair(r, 500);
    let serve=|r:&mut WgpuRasterizer| {
        let mut frames=0;
        while r.frame_demand()==layer_render::FrameDemand::Work && frames<8 {crate::test_support::submit_ready(r,idle).unwrap();crate::test_support::complete(r);frames+=1;}
        frames
    };
    let mut fresh=renderer(&doc);
    crate::test_support::submit_settled(&mut fresh,frame);
    fresh.set_preparation_wake(Arc::new(||{}));
    for step in 0..xs.len() {draw(&mut fresh,step);}
    if lift {pencil_lift(&mut fresh,frame,ink,1,[512.,128.],12.);}
    serve(&mut fresh);
    let expected=texels(&fresh);
    let mut r=renderer(&doc);
    crate::test_support::submit_settled(&mut r,frame);
    let written=|r:&WgpuRasterizer| {
        let cache=r.scale_display.as_ref().unwrap();
        let index=pages::coordinates(cache.plan.bounds,cache.plan.level).position(|cell|cell==blocked).unwrap();
        crate::test_support::published_coverage(crate::test_support::coverage_hash(&cache.geometry)).is_some_and(|coverage|coverage.written[index/32]>>(index%32)&1==1)
    };
    for step in 0..3 {draw(&mut r,step);}
    let contact=r.scale_display.as_ref().unwrap().contact_id();
    assert!(contact.is_some() && written(&r),"the stroke shows its ink in cell {blocked:?} in contact");
    let stored=SourceImage {tiles:std::collections::BTreeMap::from([(blocked,masked.clone())]),..(*photo).clone()};
    let store=crate::test_support::GatedStore::new(&layer_core::raster_storage::RetainedTiles::from_sources([&stored]),false);
    evict_unused_sources(&mut r, None);
    assert!(r.source_tiles.borrow().prepared_view(&photo, [2, 0]).is_none(), "blanket release leaves no Below [2,0] the stroke has not reached");
    assert_raster_cold(&r, &masked);
    let pending=|store:&crate::test_support::GatedStore|store.gate.reads.load(std::sync::atomic::Ordering::Acquire)>0;
    let mut held=0;
    for step in 3..xs.len() {
        draw(&mut r,step);
        if step==3 {
            assert!(r.source_tiles.borrow().has_raster_slot(&masked),"step 3 requests the cold mask tile under cell {blocked:?}");
            store.gate.entered();
            assert!(pending(&store),"step 3 enters storage I/O for the cold mask tile under cell {blocked:?}");
        }
        held+=usize::from(pending(&store));
        assert_eq!(r.scale_display.as_ref().unwrap().contact_id(),contact,"the stroke stays in its contact");
        assert!(written(&r),"cell {blocked:?} keeps the ink it showed while its decode is pending and its neighbour writes");
    }
    assert!(held>=2,"the decode of the mask tile under cell {blocked:?} stays pending across the frames its neighbour writes: {held}");
    if lift {pencil_lift(&mut r,frame,ink,1,[512.,128.],12.);}
    let (signal,woken)=std::sync::mpsc::channel();
    r.set_preparation_wake(Arc::new(move||{let _=signal.send(());}));
    let served=serve(&mut r);
    assert!(!lift || served<8,"the lifted pen leaves the renderer waiting on the decode: {:?}",r.outstanding_terms());
    assert_eq!(r.scale_display.as_ref().unwrap().contact_id(),contact.filter(|_|!lift),"the resting pen stays in its contact and the lifted one leaves it");
    assert!(written(&r),"cell {blocked:?} keeps the ink it showed {} before its decode lands",if lift {"after the pen lifts"}else {"while the pen rests"});
    let display=r.outstanding_terms().into_iter().find(|(term,_)|*term=="display").map(|(_,state)|state);
    assert!(display.is_some_and(|state|!lift || state==crate::frame_demand::Outstanding::Blocked(crate::frame_demand::Input::Decode)),
        "the view and its overview report the blocked cell's repair as outstanding: {:?}",r.outstanding_terms());
    assert!(r.scale_display.as_ref().unwrap().approximating(),"the display does not report its overview complete over the blocked cell");
    let [shown,overview]=texels(&r);
    assert!(max_error(&[shown],&[expected[0]])>1e-3 && max_error(&[overview],&[expected[1]])>1e-3,
        "after {served} demanded frames, the texel the stroke changed during the block still shows the old ink in the view and its overview: {shown:?} {overview:?} against {expected:?}");
    store.gate.release();
    let mut frames=0;
    while max_error(&texels(&r),&expected)>=1e-4 {
        assert!(frames<2,"the decode's wake repairs cell {blocked:?} and its overview within two frames: {:?} against {expected:?}",texels(&r));
        layer_render::CanvasRenderer::poll_pending(&mut r,frame.view).unwrap();
        if r.frame_demand()!=layer_render::FrameDemand::Work {
            woken.recv_timeout(crate::test_support::WAIT_BOUND).expect("the landed decode wakes the renderer");
            continue;
        }
        crate::test_support::submit_ready(&mut r,idle).unwrap();crate::test_support::complete(&r);frames+=1;
    }
    assert!(frames>0,"the repair takes frames the renderer asked for");
    assert_eq!(r.scale_display.as_ref().unwrap().contact_id(),contact.filter(|_|!lift),"the repair keeps the pen's contact state");
}

#[test]
fn a_cell_blocked_on_a_decode_mid_contact_keeps_its_ink_across_the_frames_its_neighbour_writes() {
    a_cell_blocked_on_a_decode_mid_contact_keeps_its_ink_while_its_neighbour_writes(false);
}

#[test]
fn a_cell_blocked_on_a_decode_when_its_contact_ends_keeps_its_ink() {
    a_cell_blocked_on_a_decode_mid_contact_keeps_its_ink_while_its_neighbour_writes(true);
}

#[test]
fn a_warm_contact_crossing_a_masked_cell_needs_no_storage_io() {
    let MaskedExposureFixture { doc, ink, blocked, masked, photo, .. } = masked_exposure_fixture();
    let frame = masked_exposure_frame(&doc);
    let style = crate::layer_tests::preset_style(DefaultBrushPreset::Pencil);
    let xs = [380., 400., 420., 496., 500., 504., 508.];
    let draw = |r: &mut WgpuRasterizer, step: usize| {
        predicted_frame(r, frame, ink, &style, 1, &[pencil(xs[step], 128., 12., &style), pencil(xs[step] + 12., 128., 12., &style)], step == 0, 0.01 * (step + 1) as f32);
        crate::test_support::complete(r);
    };
    let mut fresh = renderer(&doc);
    crate::test_support::submit_settled(&mut fresh, frame);
    for step in 0..xs.len() { draw(&mut fresh, step); }
    pencil_lift(&mut fresh, frame, ink, 1, [512., 128.], 12.);
    crate::test_support::submit_settled(&mut fresh, frame);
    let expected = texel_pair(&fresh, 500);

    let mut r = renderer(&doc);
    crate::test_support::submit_settled(&mut r, frame);
    for step in 0..3 { draw(&mut r, step); }
    let stored = SourceImage { tiles: std::collections::BTreeMap::from([(blocked, masked.clone())]), ..(*photo).clone() };
    let store = crate::test_support::GatedStore::new(&layer_core::raster_storage::RetainedTiles::from_sources([&stored]), false);
    for step in 3..xs.len() { draw(&mut r, step); }
    pencil_lift(&mut r, frame, ink, 1, [512., 128.], 12.);
    crate::test_support::submit_settled(&mut r, frame);
    assert_eq!(store.gate.reads.load(std::sync::atomic::Ordering::Acquire), 0, "a warm contact without eviction needs no storage I/O");
    assert!(max_error(&texel_pair(&r, 500), &expected) < 1e-4, "warm contact matches the ungated twin");
}

fn publish_inexact(r: &mut WgpuRasterizer, frame: FramePacket<'_>) {
    r.background_ready = Arc::new(std::sync::atomic::AtomicBool::new(false));
    r.background_refinement = true;
    crate::test_support::submit_published(r, frame);
    let idle = FramePacket { composite_all: false, ..frame };
    let mut done = false;
    for _ in 0..64 {
        crate::test_support::complete(r);
        done = r.scale_display.as_ref().unwrap().overview.as_deref().is_none_or(|overview| !overview.approximating() && overview.cohort.is_empty());
        if done { break; }
        crate::test_support::settle_decodes(r);
        crate::test_support::submit_ready(r, idle).unwrap();
    }
    crate::test_support::complete(r);
    assert!(done, "inexact overview setup must reach a settled overview with an empty cohort");
}

#[test]
fn a_settled_exact_cell_keeps_no_spare_overview_pair() {
    let MaskedExposureFixture { doc, masked, .. } = masked_exposure_fixture();
    let frame = masked_exposure_frame(&doc);
    let mut settled = renderer(&doc);
    crate::test_support::submit_settled(&mut settled, frame);
    assert_eq!(settled.scale_display.as_ref().unwrap().overview_paired_count(), 0, "a settled Exact view keeps no spare overview pair");
    evict_unused_sources(&mut settled, None);
    assert_raster_cold(&settled, &masked);
}

#[test]
fn replanning_a_view_releases_obsolete_overview_pairs() {
    let MaskedExposureFixture { doc, masked, .. } = masked_exposure_fixture();
    let frame = masked_exposure_frame(&doc);
    let mut replanned = renderer(&doc);
    publish_inexact(&mut replanned, frame);
    assert!(replanned.scale_display.as_ref().unwrap().overview_paired_count() > 0, "an unsettled Display view retains its overview handoffs while Exact refinement is owed");
    evict_unused_sources(&mut replanned, None);
    assert!(replanned.source_tiles.borrow().has_raster_slot(&masked), "an unsettled Display view keeps its paired handoff under eviction pressure");
    let mut panned = frame;
    panned.view.document_to_surface = [1., 0., 0., 1., -1024., 0.];
    crate::test_support::submit_ready(&mut replanned, panned).unwrap();
    crate::test_support::complete(&replanned);
    assert_eq!(replanned.scale_display.as_ref().unwrap().overview_paired_count(), 0, "replanning releases obsolete overview pairs");
    evict_unused_sources(&mut replanned, None);
    assert_raster_cold(&replanned, &masked);
}

#[test]
fn replacing_a_source_releases_its_obsolete_overview_pair() {
    let MaskedExposureFixture { mut doc, below, photo, .. } = masked_exposure_fixture();
    let frame = masked_exposure_frame(&doc);
    let mut replaced = renderer(&doc);
    publish_inexact(&mut replaced, frame);
    let below_target = doc.scene().source_target(below).unwrap();
    let before = replaced.scale_display.as_ref().unwrap().overview_paired_records();
    let old_below: Vec<_> = before.iter()
        .flat_map(|(cell, sources)| sources.iter().filter(|((id, ..), _, _)| *id == below_target).map(move |entry| (*cell, *entry)))
        .collect();
    assert!(!old_below.is_empty(), "paired overview leases hold Below before source replacement");
    assert!(replaced.source_tiles.borrow().prepared_view(&photo, [1, 0]).is_some(), "the original photo tile is resident before replacement");
    let SourceTarget::Paint(below_paint) = below_target else { unreachable!() };
    let new_photo = rgba8_source([2048, 512], |x, y| [255 - (x / 9) as u8, 200 - (y / 4) as u8, 60, 255]);
    doc.artwork.paint.get_mut(below_paint).unwrap().base = Some(layer_core::authored::PaintBase::new(new_photo.clone().into()));
    let updated = masked_exposure_frame(&doc);
    crate::test_support::submit_ready(&mut replaced, updated).unwrap();
    crate::test_support::complete(&replaced);
    let after = replaced.scale_display.as_ref().unwrap().overview_paired_records();
    for (cell, old_entry) in &old_below {
        assert!(!after.iter().any(|(region, sources)| region == cell && sources.contains(old_entry)),
            "replacing Below must drop obsolete pair {old_entry:?} at cell {cell:?}");
    }
    publish_inexact(&mut replaced, updated);
    assert!(replaced.source_tiles.borrow().prepared_view(&new_photo, [1, 0]).is_some(),
        "the replacement source takes over residency at that coordinate");
    evict_unused_sources(&mut replaced, None);
    assert!(replaced.source_tiles.borrow().prepared_view(&photo, [1, 0]).is_none(),
        "replacing a source releases its obsolete overview pair lease so the new source does not inherit it");
    replaced.background_ready.store(true, std::sync::atomic::Ordering::Release);
    replaced.background_refinement = false;
    crate::test_support::submit_settled(&mut replaced, masked_exposure_frame(&doc));
    assert_eq!(replaced.scale_display.as_ref().unwrap().overview_paired_count(), 0, "settling after source replacement leaves no spare overview pair");
}

#[test]
fn translating_a_paired_source_releases_its_obsolete_overview_pair() {
    let extent = [2048, 512];
    let mut doc = Document::new(PortableId::random(), extent[0], extent[1], layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    let photo = rgba8_source([2048, 256], |x, y| [(x / 5) as u8, (y / 3) as u8, 140, 255]);
    let below = paint_occurrence(&mut doc, "Below", Some(photo.clone()));
    let static_photo = rgba8_source([2048, 256], |x, y| [40, (x / 7) as u8, (y / 2) as u8, 255]);
    let steady = paint_occurrence(&mut doc, "Steady", Some(static_photo.clone()));
    let SourceTarget::Paint(below_paint) = doc.scene().source_target(below).unwrap() else { unreachable!() };
    let SourceTarget::Paint(steady_paint) = doc.scene().source_target(steady).unwrap() else { unreachable!() };
    doc.artwork.paint.get_mut(below_paint).unwrap().domain = [2048, 256];
    doc.artwork.paint.get_mut(steady_paint).unwrap().domain = [2048, 256];
    doc.artwork.occurrences.get_mut(steady).unwrap().offset = [0, 256];
    let working = doc.scene().position(doc.working.occurrence.unwrap()).unwrap();
    insert_occurrence(&mut doc, below, working + 1);
    insert_occurrence(&mut doc, steady, working + 2);
    let mut program = (*crate::tests::fixture("exposure").program()).clone();
    program.resolution = layer_core::EffectResolution::Display;
    let mut effect = layer_core::EffectInstance::new(Arc::new(program));
    effect.set("exposure", layer_core::EffectValue::Number(0.6)).unwrap();
    let filter = effect_occurrence(&mut doc, effect, "Filter");
    insert_occurrence(&mut doc, filter, 0);

    let below_target = doc.scene().source_target(below).unwrap();
    let steady_target = doc.scene().source_target(steady).unwrap();
    let mut r = renderer(&doc);
    let frame = masked_exposure_frame(&doc);
    publish_inexact(&mut r, frame);
    let plan = r.scale_display.as_ref().unwrap().plan;
    let before = r.scale_display.as_ref().unwrap().overview_paired_records();
    let old_below: Vec<_> = before.iter()
        .flat_map(|(cell, sources)| sources.iter().filter(|((id, ..), _, _)| *id == below_target).map(move |entry| (*cell, *entry)))
        .collect();
    let steady_cell = page_rect([1, 1]);
    let old_steady: Vec<_> = before.iter()
        .filter(|(cell, _)| *cell == steady_cell)
        .flat_map(|(cell, sources)| sources.iter().filter(|((id, ..), _, _)| *id == steady_target).map(move |entry| (*cell, *entry)))
        .collect();
    assert!(old_below.iter().any(|(cell, _)| *cell == page_rect([1, 0])), "Below has a paired overview entry at [1,0] before translation");
    assert!(old_below.iter().any(|(cell, _)| *cell == page_rect([3, 0])), "Below has a paired overview entry at [3,0] before translation");
    assert!(!old_steady.is_empty(), "unaffected Steady source has a paired overview entry at [1,1]");
    assert!(r.source_tiles.borrow().prepared_view(&photo, [3, 0]).is_some(), "Below local [3,0] is resident before translation");

    doc.artwork.occurrences.get_mut(below).unwrap().offset = [256, 0];
    doc.revision += 1;
    let updated = masked_exposure_frame(&doc);
    crate::test_support::submit_ready(&mut r, updated).unwrap();
    crate::test_support::complete(&r);
    assert_eq!(r.scale_display.as_ref().unwrap().plan, plan, "camera and plan stay unchanged");
    let after = r.scale_display.as_ref().unwrap().overview_paired_records();
    for (cell, old_entry) in &old_below {
        assert!(!after.iter().any(|(region, sources)| region == cell && sources.contains(old_entry)),
            "translating Below by +256 px must drop obsolete pair {old_entry:?} at cell {cell:?}");
    }
    assert!(!after.iter().any(|(region, sources)| *region == page_rect([0, 0]) && sources.iter().any(|((id, ..), _, _)| *id == below_target)),
        "document cell [0,0] no longer reads Below after +256 px translation");
    for (cell, steady_entry) in &old_steady {
        assert!(after.iter().any(|(region, sources)| region == cell && sources.contains(steady_entry)),
            "unaffected Steady pair at {cell:?} survives Below's translation: old={steady_entry:?}, after={after:?}");
    }
    crate::test_support::wait_until("local Below [3,0] moved outside the main window and must not remain pinned by an obsolete pair", || {
        evict_unused_sources(&mut r, None);
        if r.source_tiles.borrow().prepared_view(&photo, [3, 0]).is_none() { return Ok(()); }
        crate::test_support::submit_ready(&mut r, updated).unwrap();
        crate::test_support::complete(&r);
        Err(())
    });
    assert!(r.source_tiles.borrow().prepared_view(&static_photo, [1, 0]).is_some(),
        "unaffected Steady pair retains its resident native tile under eviction");
}

#[test]
fn a_partial_overview_source_step_makes_progress_without_installing_an_unverified_pair() {
    let extent = [2048, 512];
    let mut doc = Document::new(PortableId::random(), extent[0], extent[1], layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    let photo_a = rgba8_source(extent, |x, y| [(x / 5) as u8, (y / 3) as u8, 120, 255]);
    let photo_b = rgba8_source(extent, |x, y| [180, (x / 7) as u8, (y / 4) as u8, 200]);
    let layer_a = paint_occurrence(&mut doc, "LayerA", Some(photo_a.clone()));
    let layer_b = paint_occurrence(&mut doc, "LayerB", Some(photo_b.clone()));
    let working = doc.scene().position(doc.working.occurrence.unwrap()).unwrap();
    insert_occurrence(&mut doc, layer_a, working + 1);
    insert_occurrence(&mut doc, layer_b, working + 2);
    let mut program = (*crate::tests::fixture("exposure").program()).clone();
    program.resolution = layer_core::EffectResolution::Display;
    let mut effect = layer_core::EffectInstance::new(Arc::new(program));
    effect.set("exposure", layer_core::EffectValue::Number(0.6)).unwrap();
    let filter = effect_occurrence(&mut doc, effect, "Filter");
    insert_occurrence(&mut doc, filter, 0);

    let target_a = doc.scene().source_target(layer_a).unwrap();
    let target_b = doc.scene().source_target(layer_b).unwrap();
    let gated_tile = photo_b.tiles.get(&[1, 0]).unwrap().clone();
    let stored = SourceImage { tiles: std::collections::BTreeMap::from([([1, 0], gated_tile)]), ..(*photo_b).clone() };
    let store = crate::test_support::GatedStore::new(&layer_core::raster_storage::RetainedTiles::from_sources([&stored]), false);

    let mut r = renderer(&doc);
    let mut frame = masked_exposure_frame(&doc);
    frame.view = crate::test_support::view([384, 512]);
    r.background_ready = Arc::new(std::sync::atomic::AtomicBool::new(false));
    r.background_refinement = true;
    let idle = FramePacket { composite_all: false, ..frame };
    for step in 0..8 {
        crate::test_support::submit_ready(&mut r, if step == 0 { frame } else { idle }).unwrap();
        crate::test_support::complete(&r);
        if store.gate.reads.load(std::sync::atomic::Ordering::Acquire) > 0 { break; }
    }
    store.gate.entered();

    let (overview_plan, key_a) = {
        let cache = r.scale_display.as_ref().unwrap();
        let overview = cache.overview.as_deref().expect("partial view has an overview");
        let level = overview.plan.level as u32;
        let scene = r.scene.as_ref().unwrap();
        let key_a = scene.scale_sources.entries[&target_a].key(&r, target_a, level, [1 >> level, 0]);
        assert!(!cache.pages.lock().unwrap().has(&key_a, page_rect([1, 0]), pages::Accuracy::Display, level),
            "LayerA [1,0] is not yet committed before the partial-step hit");
        (overview.plan, key_a)
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let mut scene = r.scene.take().unwrap();
        let mut cache = r.scale_display.take().unwrap();
        let mut encoder = submission::CommandEncoder::new(&r.device, &Default::default());
        r.drain_image_decodes(&mut encoder).unwrap();
        scene.begin_frame();
        let mut budget = crate::test_support::work(false);
        let request = SourceRequest { plan: overview_plan, required: page_rect([1, 0]).into(), covered: PixelRect::EMPTY };
        let prepared = cache.overview.as_deref_mut().unwrap()
            .prepare_source(&mut scene, &mut r, frame, &mut encoder, target_a, request, Class::Visible, crate::frame_demand::Allowance::Fresh, &mut budget)
            .unwrap();
        r.uploads.finish(&encoder);
        encoder.submit(&r.queue);
        crate::test_support::complete(&r);
        let ready = cache.pages.lock().unwrap().has(&key_a, page_rect([1, 0]), pages::Accuracy::Display, overview_plan.level as u32);
        r.scene = Some(scene);
        r.scale_display = Some(cache);
        if ready { break; }
        assert!(std::time::Instant::now() < deadline, "LayerA [1,0] must become a Store hit while LayerB [1,0] is still gated: unpublished={} refusal={:?}", prepared.unpublished, prepared.refusal);
        r.poll_pending(frame.view).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }

    store.gate.release();
    publish_inexact(&mut r, idle);
    let records = r.scale_display.as_ref().unwrap().overview_paired_records();
    assert!(!records.iter().any(|(cell, _)| *cell == page_rect([1, 0])),
        "partial step [1,0] must not install an unverified overview pair: {records:?}");
    assert!(records.iter().any(|(cell, sources)| *cell == page_rect([0, 0])
        && sources.iter().any(|((id, ..), _, _)| *id == target_a)
        && sources.iter().any(|((id, ..), _, _)| *id == target_b)),
        "complete overlapping step [0,0] installs a verified pair covering both sources");

    let SourceTarget::Paint(paint_a) = target_a else { unreachable!() };
    let new_photo_a = rgba8_source(extent, |x, y| [255 - (x / 7) as u8, 120, (y / 3) as u8, 255]);
    doc.artwork.paint.get_mut(paint_a).unwrap().base = Some(layer_core::authored::PaintBase::new(new_photo_a.into()));
    let mut updated = masked_exposure_frame(&doc);
    updated.view = crate::test_support::view([384, 512]);
    crate::test_support::submit_ready(&mut r, updated).unwrap();
    crate::test_support::complete(&r);
    evict_unused_sources(&mut r, None);
    assert!(r.source_tiles.borrow().prepared_view(&photo_a, [1, 0]).is_none(),
        "replacing LayerA leaves no unverified pair pinning photo_a [1,0]");
}

#[test]
fn a_contact_interrupting_a_paired_view_keys_only_kept_cells_and_drops_written_pairs() {
    let MaskedExposureFixture { doc, ink, .. } = masked_exposure_fixture();
    let frame = masked_exposure_frame(&doc);
    let style = crate::layer_tests::preset_style(DefaultBrushPreset::Pencil);
    let mut r = renderer(&doc);
    r.navigator.set_visible(false);
    publish_inexact(&mut r, frame);
    let before = r.scale_display.as_ref().unwrap().overview_paired_records();
    assert!(before.iter().any(|(cell, _)| *cell == page_rect([1, 0])), "target cell [1,0] starts paired");
    assert!(before.iter().any(|(cell, _)| *cell == page_rect([3, 1])), "untouched cell [3,1] starts paired");
    let mut contact = None;
    let mut frozen_frames = 0usize;
    for (step, x) in [380., 392., 404., 416.].into_iter().enumerate() {
        let before_frame = held_frame(&r);
        let counts = crate::test_support::PassCounts::snapshot();
        predicted_frame(&mut r, frame, ink, &style, 1, &[pencil(x, 128., 12., &style), pencil(x + 12., 128., 12., &style)], step == 0, 0.01 * (step + 1) as f32);
        crate::test_support::complete(&r);
        let delta = crate::test_support::PassCounts::snapshot().delta(counts);
        let now_contact = r.scale_display.as_ref().unwrap().contact_id();
        if step >= 2 {
            assert!(contact.is_some() && now_contact == contact, "contact frame {step} stays in its contact");
            assert!(Arc::ptr_eq(&before_frame, &held_frame(&r)), "contact frame {step} reuses the frozen signature frame");
            assert_eq!([delta.unit_acceptances, delta.declarations, delta.store_gets], [0; 3],
                "contact frame {step} over a paired view accepts, declares and looks up nothing: {delta:?}");
            assert!(delta.expected_keys <= before.len() as u64, "contact frame {step} keys at most the overview cells it keeps: {delta:?}");
            frozen_frames += 1;
        }
        contact = now_contact;
        let after = r.scale_display.as_ref().unwrap().overview_paired_records();
        assert!(!after.iter().any(|(cell, _)| *cell == page_rect([1, 0])), "keyless contact write drops pair at [1,0]");
        assert!(after.iter().any(|(cell, _)| *cell == page_rect([3, 1])), "untouched unsettled cell [3,1] stays paired");
    }
    assert!(frozen_frames >= 2, "must exercise at least two frozen contact frames while overview pairs remain active: {frozen_frames}");
}

#[test]
fn a_cell_blocked_on_a_decode_catches_up_while_the_pen_moves_on() {
    let MaskedExposureFixture { doc, ink, blocked, masked, photo, .. } = masked_exposure_fixture();
    let frame = masked_exposure_frame(&doc);
    let style = crate::layer_tests::preset_style(DefaultBrushPreset::Pencil);
    let xs = [560., 400., 420., 496., 500., 504., 508., 560., 580., 600., 620., 640., 660.];
    let draw = |r: &mut WgpuRasterizer, step: usize| {
        predicted_frame(r, frame, ink, &style, 1, &[pencil(xs[step], 128., 12., &style), pencil(xs[step] + 12., 128., 12., &style)], step == 0, 0.01 * (step + 1) as f32);
        crate::test_support::complete(r);
    };
    let mut fresh = renderer(&doc);
    crate::test_support::submit_settled(&mut fresh, frame);
    fresh.set_preparation_wake(Arc::new(|| {}));
    let mut twin = Vec::new();
    for step in 0..xs.len() { draw(&mut fresh, step); twin.push((texel_pair(&fresh, 500), texel_pair(&fresh, 516))); }
    pencil_lift(&mut fresh, frame, ink, 1, [672., 128.], 12.);
    crate::test_support::submit_settled(&mut fresh, frame);

    let mut r = renderer(&doc);
    crate::test_support::submit_settled(&mut r, frame);
    for step in 0..3 { draw(&mut r, step); }
    let contact = r.scale_display.as_ref().unwrap().contact_id();
    assert!(contact.is_some(), "the stroke must enter a live contact before the blocked step");
    let old = texel_pair(&r, 500);
    let old_seam = texel_pair(&r, 516);
    crate::test_support::settle_decodes(&mut r);
    let stored = SourceImage { tiles: std::collections::BTreeMap::from([(blocked, masked.clone())]), ..(*photo).clone() };
    let store = crate::test_support::GatedStore::new(&layer_core::raster_storage::RetainedTiles::from_sources([&stored]), false);
    evict_unused_sources(&mut r, Some(&masked));
    assert!(r.source_tiles.borrow().prepared_view(&photo, [2, 0]).is_some(), "ready neighbour [2,0] keeps its resident Below tile");
    assert_raster_cold(&r, &masked);
    let reads = |store: &crate::test_support::GatedStore| store.gate.reads.load(std::sync::atomic::Ordering::Acquire);
    let error = |a: [[f32; 4]; 2], b: [[f32; 4]; 2]| [max_error(&[a[0]], &[b[0]]), max_error(&[a[1]], &[b[1]])];
    for (step, &(blocked_twin, seam_twin)) in twin.iter().enumerate().take(7).skip(3) {
        draw(&mut r, step);
        assert_eq!(r.scale_display.as_ref().unwrap().contact_id(), contact, "the stroke stays in its contact on blocked step {step}");
        if step == 3 {
            assert!(r.source_tiles.borrow().has_raster_slot(&masked), "step 3 requests the cold mask tile under cell {blocked:?}");
            store.gate.entered();
        }
        let shown = texel_pair(&r, 500);
        let seam = texel_pair(&r, 516);
        assert!(error(shown, old).iter().all(|e| *e < 1e-4), "blocked step {step} keeps pre-block ink in cell {blocked:?}: {:?}", error(shown, old));
        assert!(error(shown, blocked_twin).iter().all(|e| *e > 1e-3), "blocked step {step} withholds unready ink in cell {blocked:?}: {:?}", error(shown, blocked_twin));
        assert!(error(seam_twin, old_seam).iter().all(|e| *e > 1e-3), "ready neighbour [2,0] changes on step {step} so unchanged pixels cannot pass: {:?}", error(seam_twin, old_seam));
        assert!(error(seam, seam_twin).iter().all(|e| *e < 1e-4), "ready neighbour [2,0] shows its ink on step {step}: {:?}", error(seam, seam_twin));
    }
    let blocked_reads = reads(&store);
    let (signal, woken) = std::sync::mpsc::channel();
    r.set_preparation_wake(Arc::new(move || { let _ = signal.send(()); }));
    store.gate.release();
    assert!(blocked_reads > 0, "the mask decode under cell {blocked:?} is requested and held while the neighbour writes");
    assert!(woken.recv_timeout(crate::test_support::WAIT_BOUND).is_ok(), "the released mask decode wakes the renderer");
    let mut caught = None;
    for (step, &(blocked_twin, _)) in twin.iter().enumerate().skip(7) {
        draw(&mut r, step);
        assert_eq!(r.scale_display.as_ref().unwrap().contact_id(), contact, "the moving pen stays in its contact on step {step}");
        let errors = error(texel_pair(&r, 500), blocked_twin);
        if caught.is_none() && errors.iter().all(|e| *e < 1e-4) { caught = Some(step - 7 + 1); }
    }
    pencil_lift(&mut r, frame, ink, 1, [672., 128.], 12.);
    crate::test_support::submit_settled(&mut r, frame);
    let lifted = max_error(&display_pixels(&r), &display_pixels(&fresh));
    assert!(caught.is_some_and(|frames| frames <= 2), "cell {blocked:?} and its overview match the ungated twin within two moving frames after delivery: {caught:?}");
    assert!(lifted < 1e-4, "the lifted result matches the twin: {lifted}");
}

struct Switched {counts:crate::test_support::PassCounts,decodes:u64,reach:usize,contact:bool,shown:bool}
fn first_dab_after_a_switch_and_a_reaction_gap() -> Switched {
    let doc=crate::memory::memory_tests::layered_raster_document(32,16);
    let (mut r,frame)=layered_fit(&doc);
    let (drawn,selected)=(named(&doc,"Layer 31"),named(&doc,"Layer 28"));
    let at=[640.,640.];
    layer_render::CanvasRenderer::set_working_layer(&mut r,Some(drawn));
    crate::test_support::submit_settled(&mut r,frame);
    let target=doc.scene().source_target(drawn).unwrap();
    for step in 0..3 {pencil_frame(&mut r,frame,target,1,at,12.,step);}
    pencil_lift(&mut r,frame,target,1,at,12.);
    crate::test_support::submit_settled(&mut r,frame);
    layer_render::CanvasRenderer::set_working_layer(&mut r,Some(selected));
    crate::test_support::submit_settled(&mut r,frame);
    let target=doc.scene().source_target(selected).unwrap();
    let at=[at[0],at[1]+96.];
    let misses=r.metrics().source_tile_misses;
    let counts=pencil_frame(&mut r,frame,target,2,at,12.,0);
    let style=crate::layer_tests::preset_style(DefaultBrushPreset::Pencil);
    let plan=r.scale_display.as_ref().unwrap().plan;
    let reach=[at[0],at[0]+8.].into_iter().flat_map(|x|page_coordinates(crate::pixel_rect::pixel_rect(pencil(x,at[1],12.,&style).bounds(),plan.extent))).collect::<BTreeSet<_>>();
    let shown=reach.iter().all(|tile|r.metrics.frame_composited_pages.contains(&(plan.level,*tile)));
    Switched {counts,decodes:r.metrics().source_tile_misses-misses,reach:reach.len(),contact:r.scale_display.as_ref().unwrap().gesture.is_some(),shown}
}

#[test]
fn an_edited_pivot_prepares_its_next_stroke_sources_when_the_frame_budget_is_spent() {
    let doc=crate::memory::memory_tests::layered_raster_document(8,16);
    let (mut r,frame)=layered_fit(&doc);
    let layer=named(&doc,"Layer 5");let target=doc.scene().source_target(layer).unwrap();
    layer_render::CanvasRenderer::set_working_layer(&mut r,Some(layer));
    crate::test_support::submit_settled(&mut r,frame);
    let at=[1200.,1200.];
    for step in 0..3 {pencil_frame(&mut r,frame,target,1,at,12.,step);}
    pencil_lift(&mut r,frame,target,1,at,12.);
    crate::test_support::submit_settled(&mut r,frame);
    assert!(r.scale_display.as_ref().unwrap().pivot_edited(),"the stroke edits the pivot");
    let (mut cache,mut scene)=(r.scale_display.take().unwrap(),r.scene.take().unwrap());
    for level in 0..=cache.plan.level as u32 {cache.pages.lock().unwrap().remove_source_level(target,level);}
    let mut encoder=submission::CommandEncoder::new(&r.device,&Default::default());
    let admitted={
        let mut budget=crate::test_support::work(false);budget.spend(budget.remaining());
        let spent=budget.spent();
        scene.begin_frame();scene.scale_sources.prepare(&r,frame,&[]);
        cache.prepare_edit_sources(&mut scene,&mut r,frame,&mut encoder,&mut budget,crate::frame_demand::Allowance::Fresh).unwrap();
        budget.spent()-spent
    };
    r.uploads.finish(&encoder);encoder.submit(&r.queue);crate::test_support::complete(&r);
    r.scale_display=Some(cache);r.scene=Some(scene);
    assert!(admitted>=object_cache::PASS_TAPS,"a frame whose budget earlier work spent admits no unit to prepare the next stroke's sources");
}

#[test]
fn the_first_contact_frame_after_a_switch_folds_no_layers_and_declares_only_cells_near_its_dab() {
    let Switched {counts,decodes,reach,contact,..}=first_dab_after_a_switch_and_a_reaction_gap();
    assert!(contact,"the pen-down frame after a switch and a reaction gap begins its contact: {counts:?}");
    assert_eq!(counts.fold_inputs,0,"the pen-down frame builds no halves: {counts:?}");
    assert!(decodes<=reach as u64,"the pen-down frame decodes {decodes} tiles; its dabs reach {reach}");
    assert!(counts.declarations<=10+counts.unit_acceptances,"the pen-down frame declares {} times; the cells within one cell of its dab are 9, with one reduction and one declaration per unit it accepts: {counts:?}",counts.declarations);
}

#[test]
fn the_dab_after_a_switch_and_a_reaction_gap_is_composed_on_its_first_frame() {
    let Switched {counts,decodes,contact,shown,..}=first_dab_after_a_switch_and_a_reaction_gap();
    assert_eq!(decodes,0,"the pen-down after the gap decodes again {decodes} tiles the view read before it: {counts:?}");
    assert!(contact && shown,"the first frame after the gap composes the dab's cell into the view and begins its contact: shown {shown}, contact {contact}, {counts:?}");
}

#[test]
fn a_stroke_started_while_the_last_one_composes_begins_in_contact_and_commits_only_its_own_cells() {
    let doc=crate::memory::memory_tests::layered_raster_document(8,16);
    let (mut r,frame)=layered_fit(&doc);
    layer_render::CanvasRenderer::set_working_layer(&mut r,Some(named(&doc,"Layer 7")));
    crate::test_support::submit_settled(&mut r,frame);
    let layer=named(&doc,"Layer 5");let target=doc.scene().source_target(layer).unwrap();
    layer_render::CanvasRenderer::set_working_layer(&mut r,Some(layer));
    crate::test_support::submit_settled(&mut r,frame);
    for step in 0..3 {pencil_frame(&mut r,frame,target,1,[1800.,2048.],512.,step);}
    pencil_lift(&mut r,frame,target,1,[1900.,2048.],512.);
    assert!(r.scale_display.as_ref().unwrap().has_pending_work(&r),"the last stroke's cells still compose");
    let at=[2400.,2048.];
    let counts=pencil_frame(&mut r,frame,target,2,at,12.,0);
    let own=pencil_cells(&r,at,12.);
    assert!(r.scale_display.as_ref().unwrap().gesture.is_some(),"the new stroke begins in contact: {counts:?}");
    assert!(counts.composite_commits<=own as u64,"the new stroke's first frame commits {} cells; its dabs reach {own}: {counts:?}",counts.composite_commits);
}

fn sized_dab([x,y]:[f32;2],radius:f32,style:&layer_render::DabStyle)->layer_render::Dab {
    let mut dab=material_dab(x,y,style);dab.radii=[radius;2];dab.previous=[radius,radius,1.,0.];dab.motion=[3.,0.];
    dab.material[3]=f32::from(style.execution==layer_core::BrushExecution::Liquify);dab
}
fn pen_dab(x:f32,style:&layer_render::DabStyle)->layer_render::Dab {sized_dab([x,300.],4.5,style)}
fn stroked_over_a_layer(extent:[u32;2],painted:bool)->layer_core::Document {
    let mut doc=document_at(extent);
    let paint=primary_paint(&doc);
    doc.artwork.paint.get_mut(paint).unwrap().base=painted.then(||layer_core::authored::PaintBase::new(rgba8_source(extent,|x,y|[(x/3) as u8,(y/2) as u8,80,((x*7+y*13)%256) as u8]).into()));
    let below=paint_occurrence(&mut doc,"Below",Some(rgba8_source(extent,|x,y|[(x/3) as u8,(y/2) as u8,140,255])));
    let working=doc.scene().position(doc.working.occurrence.unwrap()).unwrap();
    insert_occurrence(&mut doc,below,working+1);
    doc
}
const RECORD_ROW_SIZES:[f32;1]=[2000.];
const FRAME_ROW_SIZES:[(f32,usize);1]=[(600.,4)];
fn celled(preset:DefaultBrushPreset,cell_size:u32)->layer_render::DabStyle {
    let style=crate::layer_tests::preset_style(preset);
    layer_render::DabStyle {blender:layer_core::BrushBlender {cell_size:cell_size as f32,..style.blender},..style}
}
fn sized_writers()->Vec<(String,layer_render::DabStyle,bool,usize)> {
    use DefaultBrushPreset::*;
    let style=crate::layer_tests::preset_style;
    let mut writers=vec![("a Pencil".to_string(),style(Pencil),true,1),("a Pencil stored write-only".into(),style(Pencil),false,1),
        ("a smudge".into(),style(Smudge),true,0),
        ("a clone stamp".into(),clone_stamp(),true,1),("a Liquify push".into(),style(LiquifyPush),true,0),("a Liquify twirl".into(),style(LiquifyTwirl),true,0)];
    for cell_size in [1,4,layer_core::BLENDER_CELL_SIZE_LIMIT] {
        writers.push((format!("a Dither blender with {cell_size} px cells"),celled(DitherBlender,cell_size),true,0));
        writers.push((format!("a Scatter blender with {cell_size} px cells"),celled(ScatterBlender,cell_size),true,0));
    }
    writers
}
fn swept_reach(size:f32)->f32 {(0.75*size).ceil()+1.}
fn sized_drawing(size:f32)->layer_core::Document {
    let reach=swept_reach(size) as u32;
    stroked_over_a_layer([540+reach,520+reach],true)
}
fn over_paper(mut doc:layer_core::Document,paper:bool)->layer_core::Document {
    if paper {
        let paper=doc.artwork.occurrences.iter().find(|(_,_,occurrence)|occurrence.kind()==LayerKind::Effect).unwrap().0;
        let below=doc.scene().order().len();
        insert_occurrence(&mut doc,paper,below);
    }
    doc
}
const STROKE:[(f32,f32);12]=[(480.,486.),(486.,492.),(492.,498.),(498.,504.),(504.,510.),(510.,516.),(516.,522.),(522.,516.),(522.,510.),(522.,510.),(522.,510.),(528.,534.)];
fn stroke_frame(r:&mut WgpuRasterizer,frame:FramePacket<'_>,target:SourceTarget,style:&layer_render::DabStyle,dabs:&[layer_render::Dab],inked:bool,step:usize)->crate::test_support::PassCounts {
    batched_frame(r,frame,target,style,dabs,usize::from(inked),step)
}
fn batched_frame(r:&mut WgpuRasterizer,frame:FramePacket<'_>,target:SourceTarget,style:&layer_render::DabStyle,dabs:&[layer_render::Dab],inked:usize,step:usize)->crate::test_support::PassCounts {
    let batches=dabs.iter().enumerate().map(|(index,dab)|layer_render::DabBatch {
        kind:if index<inked {layer_render::DabBatchKind::Persistent}else {layer_render::DabBatchKind::Preview},
        stroke_id:layer_core::StrokeId(1),first_dab:index as u32,stroke_start:inked>0 && step==0 && index==0,stroke_end:false,
        ..crate::test_support::dab_batch(target,style.clone(),dab.bounds())}).collect::<Vec<_>>();
    let counts=crate::test_support::PassCounts::snapshot();
    crate::test_support::submit_ready(r,FramePacket {dabs,dab_batches:&batches,time_seconds:0.1*(step+1) as f32,..frame}).unwrap();
    crate::test_support::PassCounts::snapshot().delta(counts)
}
fn clone_stamp()->layer_render::DabStyle {retouching(DefaultBrushPreset::CloneStamp)}
fn second_tip_brush()->layer_render::DabStyle {
    let style=crate::layer_tests::preset_style(DefaultBrushPreset::Paintbrush);
    layer_render::DabStyle {second_brush:Some(Box::new(layer_render::SecondBrushStyle {style:style.clone(),join:layer_core::SecondBrushJoin::Normal,strength:0.8})),..style}
}
fn wet_edged_brush()->layer_render::DabStyle {
    let mut style=crate::layer_tests::preset_style(DefaultBrushPreset::Paintbrush);style.rendering.wet_edge=0.6;style
}
fn select_retouch(r:&mut WgpuRasterizer,target:SourceTarget,style:&layer_render::DabStyle) {
    let Some(retouch)=style.retouch.clone() else {return;};
    layer_render::CanvasRenderer::prepare_retouch(r,Some(&layer_render::RetouchPreparation {execution:style.execution,target,retouch,points:vec![layer_core::Point {x:300.,y:300.}]}));
}
fn bits(r:&WgpuRasterizer)->Vec<[u32;4]> {display_pixels(r).into_iter().map(|pixel|pixel.map(f32::to_bits)).collect()}
fn redraw_whole(r:&mut WgpuRasterizer,frame:FramePacket<'_>,target:SourceTarget,style:&layer_render::DabStyle,tips:&[layer_render::Dab],cells:&[PixelRect],step:usize)->u64 {
    let cache=r.scale_display.as_ref().unwrap();
    for cell in cells {cache.evict_window(*cell);}
    stroke_frame(r,frame,target,style,tips,false,step).composed_texels
}
struct Stroked<'a> {label:String,doc:&'a layer_core::Document,style:layer_render::DabStyle,tips:usize,in_place:bool,radius:f32,shift:[f32;2],frames:usize,display:wgpu::TextureFormat}
impl<'a> Stroked<'a> {
    fn new(label:impl Into<String>,doc:&'a layer_core::Document,preset:DefaultBrushPreset,tips:usize)->Self {
        Self {label:label.into(),doc,style:crate::layer_tests::preset_style(preset),tips,in_place:true,radius:4.5,shift:[0.;2],frames:STROKE.len(),display:wgpu::TextureFormat::Rgba16Float}
    }
    fn started(&self)->(WgpuRasterizer,FramePacket<'a>,SourceTarget) {
        let extent=self.doc.composition().size;
        let mut frame=packet(self.doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,1);
        let mut r=renderer(self.doc);let target=self.doc.active_target().unwrap();
        if !self.in_place {crate::test_support::write_only_dry_material(&mut r);}
        select_retouch(&mut r,target,&self.style);
        crate::test_support::submit_settled(&mut r,frame);
        assert_eq!(r.scale_display.as_ref().unwrap().pixels.root().unwrap().texture.format(),self.display,"{}: the window's format",self.label);
        (r,frame,target)
    }
    fn dabs(&self,(ink,tip):(f32,f32))->[layer_render::Dab;3] {
        let mut dabs=[ink,tip,tip+9.].map(|x|sized_dab([x+self.shift[0],300.+self.shift[1]],self.radius,&self.style));
        if self.style.second_brush.is_some() {dabs[2]=layer_render::Dab::second_tip(dabs[2].center,[self.radius;2],[1.,0.],0,0.);}
        dabs
    }
    fn patched_and_whole_texels(&self,mut before:impl FnMut(usize,&mut WgpuRasterizer))->Vec<[u64;3]> {
        let Self {label,style,tips,frames,..}=self;
        let (mut r,frame,target)=self.started();
        let mut sequence=None;
        let texels=STROKE.into_iter().take(*frames).enumerate().map(|(step,at)| {
            before(step,&mut r);
            let dabs=self.dabs(at);
            let (counts,written)=crate::test_support::compositions(||stroke_frame(&mut r,frame,target,style,&dabs[..=*tips],true,step));
            let window=r.scale_display.as_ref().unwrap().pixels.root().unwrap().texture.clone();
            let (patched,outside)=(counts.composed_texels,written.iter().filter(|(texture,_)|*texture!=window).map(|(_,[_,_,width,height])|u64::from(*width)*u64::from(*height)).sum());
            let shown=bits(&r);
            let plan=r.scale_display.as_ref().unwrap().plan;
            let cells=r.metrics.frame_composited_pages.iter().map(|(_,coordinate)|pages::bounds(*coordinate,plan.level,plan.extent)).collect::<Vec<_>>();
            let whole=redraw_whole(&mut r,frame,target,style,&dabs[1..=*tips],&cells,step);
            let held=r.scale_display.as_ref().unwrap().contact_id();
            assert!(held.is_some() && (step==0 || held==sequence),"{label} frame {step}: the renderer keeps its stroke sequence");
            sequence=held;
            assert!(step==0 || bits(&r)==shown,"{label} frame {step}: a patched frame differs from a whole redraw of the same cells");
            [patched,whole,outside]
        }).skip(1).collect();
        let last=self.dabs(STROKE[frames-1])[0];
        let lift=layer_render::DabBatch {stroke_id:layer_core::StrokeId(1),stroke_start:false,stroke_end:true,..crate::test_support::dab_batch(target,style.clone(),last.bounds())};
        crate::test_support::submit_settled(&mut r,FramePacket {dabs:std::slice::from_ref(&last),dab_batches:std::slice::from_ref(&lift),time_seconds:0.1*(frames+1) as f32,..frame});
        assert!(r.scale_display.as_ref().unwrap().has_exact_window(),"{label}: the picture after pen up settles exact");
        let settled=bits(&r);
        evict_view(&r);
        crate::test_support::submit_settled(&mut r,frame);
        assert!(r.scale_display.as_ref().unwrap().has_exact_window(),"{label}: the whole redraw settles exact");
        assert!(bits(&r)==settled,"{label}: the picture settled after pen up differs from a whole redraw of the window");
        texels
    }
}
fn sums(texels:&[[u64;3]])->[u64;2] {[0,1].map(|renderer|texels.iter().map(|frame|frame[renderer]).sum())}

type PageReads=BTreeMap<[u32;2],(crate::resident::Input,Vec<[u32;4]>)>;
fn page_reads(r:&WgpuRasterizer,target:SourceTarget,preview:bool)->PageReads {
    let pages=if preview {r.preview_pages_for(target)}else {&r.paint_layers.iter().find(|layer|layer.id==target).unwrap().pages};
    pages.iter().filter_map(|page| {
        let read=r.read_color_page(target,page,preview,None).ok()?;
        Some((page.coordinate,(read.input(),crate::test_support::float_pixels(r,&read.value().texture).into_iter().map(|pixel|pixel.map(f32::to_bits)).collect())))
    }).collect()
}
fn differing_outside(rect:PixelRect,now:&[[u32;4]],then:&[[u32;4]])->usize {
    (0..PAGE_SIZE*PAGE_SIZE).filter(|index| {
        let [x,y]=[index%PAGE_SIZE,index/PAGE_SIZE];
        !(rect.min_x()..rect.max_x()).contains(&x) || !(rect.min_y()..rect.max_y()).contains(&y)
    }).filter(|index|now[*index as usize]!=then[*index as usize]).count()
}
struct Written {label:String,doc:layer_core::Document,style:layer_render::DabStyle,in_place:bool,tips:usize,radius:f32,at:[f32;2]}
impl Written {
    fn is_bounded_by_its_page_records(&self) {
        let Self {label,doc,style,in_place,tips,radius,at}=self;
        let extent=doc.composition().size;let target=doc.active_target().unwrap();
        let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,1);
        let mut r=renderer(doc);
        if !in_place {crate::test_support::write_only_dry_material(&mut r);}
        select_retouch(&mut r,target,style);
        crate::test_support::submit_settled(&mut r,frame);
        let dabs=|step:usize|[0.,3.,6.].map(|ahead|sized_dab([at[0]+3.*step as f32+ahead,at[1]],*radius,style));
        for step in 0..2 {stroke_frame(&mut r,frame,target,style,&dabs(step)[..=*tips],true,step);}
        let before=page_reads(&r,target,false);
        let drawn=dabs(2);
        let (ink,tips)=drawn[..=*tips].split_first().unwrap();
        stroke_frame(&mut r,frame,target,style,&drawn[..=tips.len()],true,2);
        let written=page_reads(&r,target,false);
        let grid=extent.map(|side|side.next_multiple_of(PAGE_SIZE));
        let cells=if crate::destination_material::blender(style).cells {style.blender.cell_size as u32-1}else {0};
        let reached=|dab:&layer_render::Dab,coordinate:[u32;2]| {
            let page=page_rect(coordinate);crate::pixel_rect::pixel_rect(dab.bounds(),grid).expand(cells,grid).intersect(page).window_local(page)
        };
        let past_the_edge=|coordinate:[u32;2]|page_rect(coordinate).intersect(PixelRect::full(extent))!=page_rect(coordinate);
        let mut partial=0;
        for (coordinate,(page,now)) in &written {
            let Some((earlier,then))=before.get(coordinate).filter(|(earlier,_)|!page.same(earlier)) else {continue;};
            let Some(rect)=page.changed_since(earlier).or_else(||page.seed().filter(|(from,_)|from.same(earlier)).map(|(_,rect)|rect)) else {
                assert!(style.blender.kind==layer_core::BlenderKind::Scatter && past_the_edge(*coordinate),"{label}: the stroke's write to page {coordinate:?} is recorded against the version before the frame");
                continue;
            };
            let reach=reached(ink,*coordinate);
            assert!(!rect.is_empty() && rect.union(reach)==reach,"{label}: the record of page {coordinate:?} names no more than its dab reaches: {rect:?} in {reach:?}");
            assert_eq!(differing_outside(rect,now,then),0,"{label}: page {coordinate:?} changed outside its recorded rectangle {rect:?}");
            partial+=usize::from(rect.area()<u64::from(PAGE_SIZE).pow(2));
        }
        assert!(partial>0,"{label}: a record names less than its page");
        if tips.is_empty() {return;}
        let tipped=page_reads(&r,target,true);
        assert!(!tipped.is_empty(),"{label}: the tip is drawn");
        for (coordinate,(page,shown)) in &tipped {
            let (under,now)=&written[coordinate];
            let (from,rect)=page.seed().unwrap_or_else(||panic!("{label}: the tip's write to page {coordinate:?} is recorded"));
            let reach=tips.iter().fold(PixelRect::EMPTY,|reach,tip|reach.union(reached(tip,*coordinate)));
            assert!(from.same(under) && rect.union(reach)==reach,"{label}: the tip on page {coordinate:?} is recorded as a copy of the page it was drawn over: {rect:?} in {reach:?}");
            assert_eq!(differing_outside(rect,shown,now),0,"{label}: the tip differs from page {coordinate:?} outside its recorded rectangle {rect:?}");
        }
    }
}

#[test]
fn each_page_record_bounds_what_its_stroke_frame_wrote() {
    use DefaultBrushPreset::*;
    let doc=stroked_over_a_layer([768,512],true);
    let style=crate::layer_tests::preset_style;
    let locked=layer_render::DabStyle {alpha_locked:true,..style(Pencil)};
    let erasing=layer_render::DabStyle {mode:layer_render::DabMode::Erase,..style(Pencil)};
    let mut multiply=style(Pencil);
    multiply.rendering.blend_mode=layer_core::BrushBlendMode::Multiply;
    let rows=[("a Pencil",style(Pencil),true,1),("an alpha-locked Pencil",locked,true,1),("an ink pen",style(GPen),true,1),
        ("an eraser",erasing,true,1),("a textured flat",style(TexturedFlat),true,1),("a multiply pencil",multiply,true,1),
        ("a Pencil stored write-only",style(Pencil),false,1),("an ink pen stored write-only",style(GPen),false,1),("a smudge",style(Smudge),true,0),
        ("a Dither blender",style(DitherBlender),true,0),("a Dither blender without cells",celled(DitherBlender,1),true,0),("a Scatter blender",style(ScatterBlender),true,0),
        ("a clone stamp",clone_stamp(),true,1),("a clone stamp stored write-only",clone_stamp(),false,1),("a Liquify push",style(LiquifyPush),true,0),
        ("a smudge under a tip",style(Smudge),true,1),("a smudge under two tips",style(Smudge),true,2),("a soft blender under a tip",style(SoftBlender),true,1),
        ("a Dither blender under a tip",style(DitherBlender),true,1),("a Dither blender without cells under a tip",celled(DitherBlender,1),true,1),("a Scatter blender under a tip",style(ScatterBlender),true,1),
        ("a Scatter blender under two tips",style(ScatterBlender),true,2),("a Pencil under two tips",style(Pencil),true,2),
        ("a Pencil stored write-only under two tips",style(Pencil),false,2),
        ("a Liquify push under a tip",style(LiquifyPush),true,1),("a Liquify twirl under a tip",style(LiquifyTwirl),true,1),
        ("a Liquify crystals brush under a tip",style(LiquifyCrystals),true,1)];
    for (label,style,in_place,tips) in rows {
        Written {label:label.into(),doc:doc.clone(),style,in_place,tips,radius:4.5,at:[300.;2]}.is_bounded_by_its_page_records();
    }
    for size in RECORD_ROW_SIZES {
        let doc=sized_drawing(size);
        for (label,style,in_place,tips) in sized_writers() {
            Written {label:format!("{label} of {size} px"),doc:doc.clone(),style,in_place,tips,radius:size/2.,at:[480.+swept_reach(size),300.+swept_reach(size)]}
                .is_bounded_by_its_page_records();
        }
    }
}

#[test]
fn each_page_record_bounds_what_its_frame_wrote_at_every_brush_size() {
    use DefaultBrushPreset::*;
    let extent=[768,512];let doc=stroked_over_a_layer(extent,true);let target=doc.active_target().unwrap();
    let style=crate::layer_tests::preset_style;
    let page=u64::from(PAGE_SIZE).pow(2);
    let read=|r:&WgpuRasterizer,preview:bool|page_reads(r,target,preview).remove(&[1,1]).expect("the stroke's page is stored");
    for (label,style,inked,tips) in [("a smudge under a tip",style(Smudge),1,1),("a smudge in three batches under two tips",style(Smudge),3,2),
        ("a smudge in two batches under three tips",style(Smudge),2,3),("a Dither blender under a tip",style(DitherBlender),1,1),
        ("a Scatter blender in two batches under a tip",style(ScatterBlender),2,1),("a Liquify push under a tip",style(LiquifyPush),1,1)] {
        for diameter in [5.,30.,100.,300.,600.,2000.] {
            let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,1);
            let mut r=renderer(&doc);
            crate::test_support::submit_settled(&mut r,frame);
            let reach=if diameter>600. {diameter*0.75}else {diameter/2.};
            let dabs=|step:usize|(0..inked+tips).map(|index|sized_dab([300.-reach+3.*(step*inked+index) as f32,300.],diameter/2.,&style)).collect::<Vec<_>>();
            for step in 0..2 {batched_frame(&mut r,frame,target,&style,&dabs(step),inked,step);}
            let (before,then)=read(&r,false);
            batched_frame(&mut r,frame,target,&style,&dabs(2),inked,2);
            let (written,now)=read(&r,false);
            let rect=written.changed_since(&before).unwrap_or_else(|| {
                let (from,rect)=written.seed().unwrap_or_else(||panic!("{label}, {diameter} px: the stroke's write is recorded"));
                assert!(from.same(&before),"{label}, {diameter} px: the page is recorded as a copy of the version before the frame");rect
            });
            assert!(!rect.is_empty() && rect.area()<page,"{label}, {diameter} px: the record names part of the page: {rect:?}");
            assert_eq!(differing_outside(rect,&now,&then),0,"{label}, {diameter} px: the page changed outside its recorded rectangle {rect:?}");
            let (tip,shown)=read(&r,true);
            let (from,rect)=tip.seed().unwrap_or_else(||panic!("{label}, {diameter} px: the tip's write is recorded"));
            assert!(from.same(&written) && !rect.is_empty() && rect.area()<page,"{label}, {diameter} px: the tip is recorded as a copy of the page it was drawn over outside part of it: {rect:?}");
            assert_eq!(differing_outside(rect,&shown,&now),0,"{label}, {diameter} px: the tip differs from the page outside its recorded rectangle {rect:?}");
        }
    }
}

fn patches_bit_for_bit<'a>(strokes:impl IntoIterator<Item=Stroked<'a>>) {
    for stroked in strokes {
        let texels=sums(&stroked.patched_and_whole_texels(|_,_|{}));
        assert!(texels[0]<texels[1],"{}: the patched renderer composes less than the whole one: {texels:?}",stroked.label);
    }
}
fn stays_whole<'a>(strokes:impl IntoIterator<Item=Stroked<'a>>) {
    for stroked in strokes {
        let texels=stroked.patched_and_whole_texels(|_,_|{});
        assert!(texels.iter().all(|[patched,whole,_]|patched==whole),"{}: every cell is composed whole: {texels:?}",stroked.label);
    }
}

fn patches_bit_for_bit_for_each_kind_of_page_record(paper:bool) {
    use DefaultBrushPreset::*;
    let display=wgpu::TextureFormat::Rgba16Float;
    let [painted,unpainted]=[true,false].map(|painted|over_paper(stroked_over_a_layer([768,512],painted),paper));
    patches_bit_for_bit([
        Stroked::new("a page written in place under a tip",&painted,Pencil,1),
        Stroked {in_place:false,..Stroked::new("a page copied to its other surface under a tip",&painted,Pencil,1)},
        Stroked::new("a page transported without a tip",&painted,Smudge,0),
        Stroked::new("a page transported under a tip",&painted,Smudge,1),
        Stroked::new("a page transported under two tips",&painted,Smudge,2),
        Stroked::new("a page written in place under two tips",&painted,Pencil,2),
        Stroked::new("a page a Dither blender rewrote in cells under a tip",&painted,DitherBlender,1),
        Stroked::new("a page a Scatter blender rewrote in cells under two tips",&painted,ScatterBlender,2),
        Stroked::new("a page that first exists mid-stroke",&unpainted,Pencil,1),
        Stroked::new("a page a Dither blender rewrote in cells",&painted,DitherBlender,0),
        Stroked::new("a page a Scatter blender rewrote in cells",&painted,ScatterBlender,0),
        Stroked {style:clone_stamp(),..Stroked::new("a page a clone stamp copied onto under its tip",&painted,CloneStamp,1)},
        Stroked::new("a page Liquify pushed in place without a tip",&painted,LiquifyPush,0),
        Stroked::new("a page Liquify pushed in place under a tip",&painted,LiquifyPush,1),
        Stroked::new("a page Liquify twirled in place under a tip",&painted,LiquifyTwirl,1),
    ].map(|stroked|Stroked {display,..stroked}));
    for (size,frames) in FRAME_ROW_SIZES {
        let doc=over_paper(sized_drawing(size),paper);
        patches_bit_for_bit(sized_writers().into_iter().map(|(label,style,in_place,tips)|Stroked {style,in_place,radius:size/2.,shift:[swept_reach(size);2],frames,display,
            ..Stroked::new(format!("{label} of {size} px shown as {display:?}"),&doc,Pencil,tips)}));
    }
}

#[test]
fn every_patched_frame_equals_a_whole_frame_bit_for_bit_for_each_kind_of_page_record() {
    patches_bit_for_bit_for_each_kind_of_page_record(false);
}

#[test]
fn every_patched_frame_over_paper_equals_a_whole_frame_bit_for_bit_for_each_kind_of_page_record() {
    patches_bit_for_bit_for_each_kind_of_page_record(true);
}

#[test]
fn every_patched_frame_of_a_stamp_stroke_equals_a_whole_frame_bit_for_bit() {
    use DefaultBrushPreset::*;
    let [painted,blank]=[true,false].map(|painted|stroked_over_a_layer([768,512],painted));
    let presets=[SoftEraser,Paintbrush,DualTexture,MultiplyGlaze,Spray,PaintMarker,WetRound,OpaqueGouache,MixingBrush].map(|preset|(format!("{preset:?}"),crate::layer_tests::preset_style(preset)));
    let edged=[("a wet-edged brush".to_string(),wet_edged_brush()),("a brush with a second tip".to_string(),second_tip_brush())];
    for (brush,style) in presets.into_iter().chain(edged) {
        assert!(style.is_stamp(),"{brush} is a stamp brush");
        patches_bit_for_bit([("paint",&painted),("a blank layer",&blank)].map(|(place,doc)|Stroked {style:style.clone(),radius:15.,frames:6,
            ..Stroked::new(format!("{brush} on {place}"),doc,Paintbrush,2)}));
    }
}

#[test]
fn a_second_color_in_a_stamp_stroke_shows_every_page_as_a_stroke_drawn_at_once_does() {
    let doc=stroked_over_a_layer([1024,512],false);let target=doc.active_target().unwrap();let extent=doc.composition().size;
    let style=crate::layer_tests::preset_style(DefaultBrushPreset::Paintbrush);
    for (zoom,blue_at) in [(1.,[416.5,288.5]),(1.,[900.5,288.5]),(0.5,[416.5,288.5]),(0.5,[900.5,288.5])] {
        let mut frame=packet(doc.scene(),extent);frame.composite_all=false;
        frame.view=crate::test_support::view(extent.map(|side|(side as f32*zoom) as u32));frame.view.document_to_surface=[zoom,0.,0.,zoom,0.,0.];
        let dabs=[([288.5,288.5],[0.000453,0.,0.,1.]),(blue_at,[0.,0.,1.,1.])]
            .map(|(at,color)|layer_render::Dab {color_rgba_linear:color,flow:1.,hardness:1.,..sized_dab(at,12.,&style)});
        let [apart,at_once]=[true,false].map(|apart| {
            let mut r=renderer(&doc);
            crate::test_support::submit_settled(&mut r,frame);
            if apart {for (step,dab) in dabs.iter().enumerate() {batched_frame(&mut r,frame,target,&style,std::slice::from_ref(dab),1,step);}}
            else {batched_frame(&mut r,frame,target,&style,&dabs,2,0);}
            bits(&r)
        });
        assert!(apart==at_once,"at {zoom} with the second color at {blue_at:?}: {} pixels differ",apart.iter().zip(&at_once).filter(|(a,b)|a!=b).count());
    }
}

#[test]
fn every_patched_frame_equals_a_whole_frame_bit_for_bit_for_each_layer_setup() {
    use DefaultBrushPreset::Pencil;
    let painted=stroked_over_a_layer([768,512],true);let partial=stroked_over_a_layer([540,500],true);
    let working=|doc:&layer_core::Document|doc.working.occurrence.unwrap();
    let mut float=painted.clone();composition_mut(&mut float).color.depth=SampleDepth::F32;
    let mut covered=painted.clone();
    let above=paint_occurrence(&mut covered,"Above",Some(rgba8_source([768,512],|x,y|[200,(x/4) as u8,(y/3) as u8,((x+y)%200) as u8])));
    let position=covered.scene().position(working(&covered)).unwrap();
    insert_occurrence(&mut covered,above,position);
    let mut clipped=painted.clone();
    let owner=working(&clipped);set_attachment(clipped.artwork.occurrences.get_mut(owner).unwrap(),true);reindex(&mut clipped);
    let mut grouped=painted.clone();group_working_layer(&mut grouped);
    let mut faded=painted.clone();
    let owner=working(&faded);
    let occurrence=faded.artwork.occurrences.get_mut(owner).unwrap();occurrence.opacity=0.6;occurrence.blend=layer_core::LayerBlend::Multiply;
    reindex(&mut faded);
    patches_bit_for_bit([
        Stroked::new("partial cells at the drawing's edge",&partial,Pencil,1),Stroked {display:wgpu::TextureFormat::Rgba32Float,..Stroked::new("a float drawing",&float,Pencil,1)},
        Stroked::new("a layer above",&covered,Pencil,1),Stroked::new("a clipped layer",&clipped,Pencil,1),
        Stroked::new("a faded multiply layer",&faded,Pencil,1),Stroked::new("a layer in a group",&grouped,Pencil,1),
    ]);
}

#[test]
fn a_cell_drawn_by_more_than_whole_cell_draws_composes_whole_cells_and_the_same_pixels() {
    use DefaultBrushPreset::Pencil;
    let plain=stroked_over_a_layer([768,512],true);
    let working=|doc:&layer_core::Document|doc.working.occurrence.unwrap();
    let mut offset=plain.clone();
    let owner=working(&offset);offset.artwork.occurrences.get_mut(owner).unwrap().offset=[3,5];
    let mut masked=plain.clone();
    let owner=working(&masked);
    coverage_mask(&mut masked,owner,[0,0],Some(layer_core::Selection::polygon(vec![
        layer_core::Point {x:100.,y:100.},layer_core::Point {x:700.,y:120.},layer_core::Point {x:680.,y:480.},layer_core::Point {x:120.,y:460.}]).unwrap()));
    let mut covered=plain.clone();
    let owner=working(&covered);coverage_mask(&mut covered,owner,[0,0],None);
    let above=|name:&str| {
        let mut doc=plain.clone();
        let effect=effect_occurrence(&mut doc,layer_core::EffectInstance::new(crate::tests::fixture(name).program()),name);
        insert_occurrence(&mut doc,effect,0);doc
    };
    let [blurred,inverted]=["gaussian_blur","invert"].map(above);
    stays_whole([Stroked::new("an offset layer",&offset,Pencil,1),Stroked::new("a masked layer",&masked,Pencil,1),Stroked::new("a layer under a mask that covers it",&covered,Pencil,1),
        Stroked {display:wgpu::TextureFormat::Rgba32Float,..Stroked::new("a blur above",&blurred,Pencil,1)},
        Stroked {display:wgpu::TextureFormat::Rgba32Float,..Stroked::new("an adjustment above",&inverted,Pencil,1)}]);
}

#[test]
fn a_cell_whose_cached_inputs_were_rebuilt_or_whose_record_was_dropped_is_composed_whole_once() {
    let doc=stroked_over_a_layer([768,512],true);
    let cell=PixelRect::new(256,256,512,512);
    let stroked=Stroked::new("a Pencil",&doc,DefaultBrushPreset::Pencil,1);
    let plain=stroked.patched_and_whole_texels(|_,_|{});
    assert!(plain[1][0]<plain[1][1],"the third frame patches when nothing is lost: {plain:?}");
    let composed_whole_once=|[patched,whole,outside]:[u64;3]|patched==whole+outside && outside<=cell.area();
    let rebuilt=stroked.patched_and_whole_texels(|step,r|if step==2 {evict_composite_pages(r.scale_display.as_ref().unwrap(),&[cell]);});
    assert!(composed_whole_once(rebuilt[1]),"a cell whose cached inputs were rebuilt composes the window whole once and rebuilds no more than that cell outside it: {rebuilt:?}");
    assert!(rebuilt[2][0]<rebuilt[2][1],"the cell patches again from its new baseline: {rebuilt:?}");
    let dropped=stroked.patched_and_whole_texels(|step,r|if step==2 {r.scale_display.as_ref().unwrap().evict_window(cell);});
    assert!(composed_whole_once(dropped[1]),"a cell without its record composes the window whole once and rebuilds no more than that cell outside it: {dropped:?}");
    assert!(dropped[2][0]<dropped[2][1],"the cell patches again from its new baseline: {dropped:?}");
}

#[test]
fn a_chain_of_patched_frames_ends_equal_to_a_whole_redraw_of_every_cell_the_sequence_drew() {
    let doc=stroked_over_a_layer([768,512],true);
    for in_place in [true,false] {
        let stroked=Stroked {in_place,..Stroked::new("a Pencil",&doc,DefaultBrushPreset::Pencil,1)};
        let (mut r,frame,target)=stroked.started();
        let (mut texels,mut cells)=(Vec::new(),BTreeSet::new());
        for (step,at) in STROKE.into_iter().enumerate() {
            texels.push(stroke_frame(&mut r,frame,target,&stroked.style,&stroked.dabs(at)[..=1],true,step).composed_texels);
            if step>0 {cells.extend(r.metrics.frame_composited_pages.iter().map(|(_,coordinate)|*coordinate));}
        }
        let shown=bits(&r);
        let plan=r.scale_display.as_ref().unwrap().plan;
        let cells=cells.into_iter().map(|coordinate|pages::bounds(coordinate,plan.level,plan.extent)).collect::<Vec<_>>();
        let whole=redraw_whole(&mut r,frame,target,&stroked.style,&stroked.dabs(STROKE[11])[1..=1],&cells,12);
        assert!(r.scale_display.as_ref().unwrap().contact_id().is_some() && texels[2..].iter().filter(|texels|**texels<whole/8).count()>=6,"in place {in_place}: the stroke stays one sequence and patches: {texels:?} against {whole}");
        let after=bits(&r);
        let differing=shown.iter().zip(&after).enumerate().filter(|(_,(a,b))|a!=b).map(|(index,_)|[index as u32%768,index as u32/768]).collect::<Vec<_>>();
        assert!(differing.is_empty(),"in place {in_place}: a chain of patched frames differs from a whole redraw at {} pixels, from {:?} to {:?}, cells {cells:?}",differing.len(),differing.first(),differing.last());
    }
}

#[test]
fn a_stroke_that_starts_and_ends_in_one_frame_forms_no_sequence_and_settles() {
    let doc=stroked_over_a_layer([768,512],true);let extent=doc.composition().size;let target=doc.active_target().unwrap();
    let style=crate::layer_tests::preset_style(DefaultBrushPreset::Pencil);
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,1);
    let mut r=renderer(&doc);
    crate::test_support::submit_settled(&mut r,frame);
    let dab=pen_dab(300.,&style);
    let batch=layer_render::DabBatch {stroke_start:true,stroke_end:true,..crate::test_support::dab_batch(target,style.clone(),dab.bounds())};
    let before=crate::test_support::PassCounts::snapshot();
    crate::test_support::submit_settled(&mut r,FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),time_seconds:0.1,..frame});
    assert!(r.scale_display.as_ref().unwrap().contact_id().is_none() && r.next_frame()!=layer_render::FrameDemand::Work,"a one-frame stroke leaves no sequence and no frame owed");
    assert_eq!(crate::test_support::PassCounts::snapshot().delta(before).written_back,0,"a one-frame stroke copies no cell into the Store");
}

#[test]
fn a_stroke_inside_one_cell_composes_whole_cells_once_and_then_only_its_patch() {
    let extent=[768,512];let doc=stroked_over_a_layer(extent,true);let target=doc.active_target().unwrap();
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,1);
    let cell=u64::from(PAGE_SIZE).pow(2);
    for (preset,tips) in [(DefaultBrushPreset::Pencil,1),(DefaultBrushPreset::GPen,1),(DefaultBrushPreset::Smudge,0)] {
        let style=crate::layer_tests::preset_style(preset);
        let mut r=renderer(&doc);
        crate::test_support::submit_settled(&mut r,frame);
        let mut whole=0;
        for step in 0..8 {
            let x=300.+3.*step as f32;let dabs=[pen_dab(x,&style),pen_dab(x+3.,&style)];
            let texels=stroke_frame(&mut r,frame,target,&style,&dabs[..=tips],true,step).composed_texels;
            if step==0 {
                whole=texels;
                assert!(r.scale_display.as_ref().unwrap().contact_id().is_some() && whole>=cell && whole%cell==0,"{preset:?} with {tips} tips: the first frame begins a contact and composes whole cells: {texels}");
                continue;
            }
            let reach=[pen_dab(x-3.,&style),dabs[0],dabs[1]].iter().map(|dab|crate::pixel_rect::pixel_rect(dab.bounds(),extent)).reduce(PixelRect::union).unwrap();
            assert!(texels<=whole/cell*reach.area(),"{preset:?} with {tips} tips, frame {step}: {texels} texels composed for a {reach:?} patch");
        }
    }
}

fn group_working_layer(doc:&mut Document) {
    let owner=doc.working.occurrence.unwrap();
    let mut entries=doc.artwork.stacks.get(doc.composition().result).unwrap().entries.clone();
    let group=stack_occurrence(doc,"Group",vec![owner]);
    doc.artwork.occurrences.get_mut(group).unwrap().opacity=0.7;
    for entry in &mut entries {if *entry==owner {*entry=group;}}
    set_root_entries(doc,entries);
}
const OFFSETS:[&str;3]=["a layer offset by 3 and 5","a layer offset by 259 and -5","a layer offset by -130 and 77"];
fn scene_offset(scene:&str)->[i64;2] {
    scene.split_once(" offset by ").and_then(|(_,offset)|offset.split_once(" and ")).map_or([0;2],|(x,y)|[x,y].map(|side|side.parse().unwrap()))
}
fn zoomed_scene(scene:&str,extent:[u32;2])->Document {
    let image=|seed:u32|rgba8_source(extent,move |x,y|[(x/(3+seed)) as u8,(y/2) as u8,(60*seed) as u8,((x*7+y*(13+seed))%256) as u8]);
    let mut doc=if scene.ends_with("without Paper") {document_at(extent)}else {
        Document::new(PortableId::random(),extent[0],extent[1],layer_core::DocumentNames {paint:"Current ink".into(),paper:"Paper".into()})
    };
    let owner=doc.working.occurrence.unwrap();
    let paint=primary_paint(&doc);
    doc.artwork.paint.get_mut(paint).unwrap().base=(scene!="a blank layer").then(||PaintBase::new(image(0).into()));
    let above=|doc:&mut Document,name:&str| {
        let effect=effect_occurrence(doc,layer_core::EffectInstance::new(crate::tests::fixture(name).program()),name);
        insert_occurrence(doc,effect,0);
    };
    match scene {
        "the middle layer of five"=>for (index,name) in ["Top","Upper","Lower","Bottom"].into_iter().enumerate() {
            let layer=paint_occurrence(&mut doc,name,Some(image(index as u32+1)));
            let position=doc.scene().position(owner).unwrap();
            insert_occurrence(&mut doc,layer,position+index/2);
        },
        _ if scene.starts_with("a masked layer")=>{
            let [width,height]=extent.map(|side|side as f32);
            coverage_mask(&mut doc,owner,[0,0],Some(layer_core::Selection::polygon(vec![layer_core::Point {x:width*0.1,y:height*0.1},
                layer_core::Point {x:width*0.95,y:height*0.15},layer_core::Point {x:width*0.9,y:height*0.95},layer_core::Point {x:width*0.15,y:height*0.9}]).unwrap()));
        },
        "a layer under an adjustment"=>above(&mut doc,"invert"),
        "a layer under a blur"=>above(&mut doc,"gaussian_blur"),
        "a layer in a group"=>group_working_layer(&mut doc),
        _=>{},
    }
    doc.artwork.occurrences.get_mut(owner).unwrap().offset=scene_offset(scene);
    doc
}
fn same_texel(shown:&[f32;4],other:&[f32;4],float:bool)->bool {
    let step=|value:f32|i32::from(layer_core::color::f16::from_f32(value).to_bits());
    shown.iter().zip(other).all(|(a,b)|if float {a.to_bits()==b.to_bits()}else {(step(*a)-step(*b)).abs()<=1})
}
fn differing(shown:&[[f32;4]],other:&[[f32;4]],float:bool)->usize {shown.iter().zip(other).filter(|(a,b)|!same_texel(a,b,float)).count()}
struct Zoomed<'a> {scene:&'a str,brush:String,style:layer_render::DabStyle,zoom:f32,diameter:f32,shift:[f32;2],tips:usize,frames:usize,redraws:bool,rounding:f32}
struct Redrawn {case:String,level:u32,float:bool,restarts:usize,texels:Vec<[u64;2]>}
impl Redrawn {
    fn patched(&self)->usize {self.texels[2..].iter().filter(|[patched,whole]|patched<whole).count()}
    fn steady(&self)->[u64;2] {[0,1].map(|renderer|self.texels[2..].iter().map(|frame|frame[renderer]).sum::<u64>()/(self.texels.len() as u64-2))}
    fn row(&self)->String {
        let [patched,whole]=self.steady();
        format!("| {} | {} | {} | {} of {} | {patched} | {whole} | {} |",self.case,self.level,if self.float {"float"}else {"half-float"},self.patched(),self.texels.len()-2,self.restarts)
    }
}
impl<'a> Zoomed<'a> {
    fn new(scene:&'a str,brush:&str,style:layer_render::DabStyle,tips:usize,zoom:f32)->Self {Self {scene,brush:brush.into(),style,zoom,diameter:9.,shift:[0.;2],tips,frames:STROKE.len(),redraws:true,rounding:0.}}
    fn level(&self)->u32 {(1./self.zoom).log2().floor() as u32}
    fn at(&self,x:f32)->layer_render::Dab {
        let [left,top]=scene_offset(self.scene).map(|side|side as f32);
        sized_dab([(x-256.)*(1u32<<self.level()) as f32-left+self.shift[0],257.-top+self.shift[1]],self.diameter/2.,&self.style)
    }
    fn case(&self)->String {format!("{}, {} px, {} tips, on {} at {}%",self.brush,self.diameter,self.tips,self.scene,self.zoom*100.)}
    fn document(&self)->Document {zoomed_scene(self.scene,[320<<self.level(),140<<self.level()])}
    fn frame<'d>(&self,doc:&'d Document)->FramePacket<'d> {
        let extent=doc.composition().size;
        let mut frame=packet(doc.scene(),extent);frame.composite_all=false;
        frame.view=crate::test_support::view(extent.map(|side|(side as f32*self.zoom).ceil() as u32));
        frame.view.document_to_surface=[self.zoom,0.,0.,self.zoom,0.,0.];frame
    }
    fn settled(&self,doc:&Document,frame:FramePacket<'_>)->WgpuRasterizer {
        let mut r=renderer(doc);
        select_retouch(&mut r,doc.active_target().unwrap(),&self.style);crate::test_support::submit_settled(&mut r,frame);r
    }
    fn level_pages_against_a_full_reduction(&self,frames:usize)->Option<([usize;2],f32,bool)> {
        let (doc,level)=(self.document(),self.level());let (frame,target)=(self.frame(&doc),doc.active_target().unwrap());
        let mut r=self.settled(&doc,frame);
        let mut tips=Vec::new();
        for (step,(ink,tip)) in STROKE.into_iter().take(frames).enumerate() {
            let dabs=[ink,tip,tip+9.].map(|x|self.at(x));
            stroke_frame(&mut r,frame,target,&self.style,&dabs[..=self.tips],true,step);
            tips=dabs[1..=self.tips].to_vec();
        }
        let compact=r.preview_level>0 || r.preview_contribution || self.style.is_stamp();
        let held=r.scale_display.as_ref().unwrap().gesture.as_ref()?.pages.iter().filter(|(key,_)|key.source==Some(target) && key.level==level as i32)
            .map(|(key,page)|(key.clone(),page.clone())).collect::<Vec<_>>();
        let texels=|r:&WgpuRasterizer,page:&pages::Held|pixels(r,&page.texture).into_iter().map(|texel|texel.map(f32::to_bits)).collect::<Vec<_>>();
        let reduced=held.iter().map(|(_,page)|texels(&r,page)).collect::<Vec<_>>();
        let batches=tips.iter().enumerate().map(|(index,dab)|layer_render::DabBatch {kind:layer_render::DabBatchKind::Preview,stroke_id:layer_core::StrokeId(1),
            first_dab:index as u32,stroke_start:false,stroke_end:false,..crate::test_support::dab_batch(target,self.style.clone(),dab.bounds())}).collect::<Vec<_>>();
        let whole=FramePacket {dabs:&tips,dab_batches:&batches,composite_all:true,time_seconds:3.,..frame};
        let tip=crate::brush_tiles::plan_packet(whole,|target|r.target_extent(target)).unwrap().iter().flatten().map(Damage::tile_region).collect::<Vec<_>>();
        crate::test_support::submit_ready(&mut r,whole).unwrap();
        let cache=r.scale_display.as_ref().unwrap();
        {let mut store=cache.pages.lock().unwrap();for (key,_) in &held {store.forget(key,key.plan().bounds);}}
        cache.evict_window(cache.plan.bounds);
        crate::test_support::submit_ready(&mut r,FramePacket {time_seconds:3.1,..whole}).unwrap();
        let (mut differing,mut largest,side)=([0;2],0f32,1u32<<level);
        for ((_,page),reduced) in held.iter().zip(&reduced) {
            let (again,width,bounds)=(texels(&r,page),page.texture.width(),page.plan.bounds);
            for y in 0..page.plan.size[1] {for x in 0..page.plan.size[0] {
                let index=(y*width+x) as usize;
                if reduced[index]==again[index] {continue;}
                let texel=PixelRect::new(bounds.min_x()+x*side,bounds.min_y()+y*side,bounds.min_x()+(x+1)*side,bounds.min_y()+(y+1)*side);
                differing[usize::from(tip.iter().any(|rect|!rect.intersect(texel).is_empty()))]+=1;
                largest=reduced[index].iter().zip(&again[index]).map(|(a,b)|(f32::from_bits(*a)-f32::from_bits(*b)).abs()).fold(largest,f32::max);
            }}
        }
        Some((differing,largest,compact))
    }
    fn retraces_like_a_renderer_that_never_patches(&self)->[u64;2] {
        let (case,level,doc)=(self.case(),self.level(),self.document());let (frame,target)=(self.frame(&doc),doc.active_target().unwrap());
        let [mut patched,mut whole]=[self.settled(&doc,frame),self.settled(&doc,frame)];
        let cache=patched.scale_display.as_ref().unwrap();
        let (plan,float)=(cache.plan,cache.texture().format()==wgpu::TextureFormat::Rgba32Float);
        let same=|patched:&WgpuRasterizer,whole:&WgpuRasterizer|differing(&display_pixels(patched),&display_pixels(whole),float)==0;
        let sequence=|r:&WgpuRasterizer|r.scale_display.as_ref().unwrap().contact_id();
        let composed=|r:&WgpuRasterizer|r.metrics.frame_composited_pages.iter().flat_map(|(_,tile)|pages::coordinates(page_rect(*tile),level as i32)).collect::<BTreeSet<_>>();
        let (mut held,mut drawn,mut compared,mut texels)=([None;2],BTreeSet::new(),0,[0;2]);
        for (step,(ink,tip)) in RETRACE.into_iter().enumerate() {
            let dabs=[self.at(ink),self.at(tip)];
            texels[0]+=stroke_frame(&mut patched,frame,target,&self.style,&dabs,true,step).composed_texels;
            let cache=whole.scale_display.as_ref().unwrap();
            for cell in composed(&patched).intersection(&drawn) {cache.evict_window(pages::bounds(*cell,level as i32,plan.extent));}
            texels[1]+=stroke_frame(&mut whole,frame,target,&self.style,&dabs,true,step).composed_texels;
            let now=[sequence(&patched),sequence(&whole)];
            if now[1].is_none() || now[1]!=held[1] {drawn.clear();}else {drawn.extend(composed(&whole));}
            let continued=now[0].is_some() && now[0]==held[0];
            held=now;
            if !continued {continue;}
            compared+=1;
            for _ in 0..3 {
                if same(&patched,&whole) {break;}
                stroke_frame(&mut whole,frame,target,&self.style,&dabs[1..],false,step);
            }
            assert!(same(&patched,&whole),"{case}, frame {step} of a retraced stroke: the display differs from a renderer that composes whole cells");
        }
        let last=self.at(474.);
        let lift=layer_render::DabBatch {kind:layer_render::DabBatchKind::Persistent,stroke_id:layer_core::StrokeId(1),stroke_end:true,
            ..crate::test_support::dab_batch(target,self.style.clone(),last.bounds())};
        for r in [&mut patched,&mut whole] {
            crate::test_support::submit_settled(r,FramePacket {dabs:std::slice::from_ref(&last),dab_batches:std::slice::from_ref(&lift),time_seconds:2.,..frame});
            crate::test_support::submit_settled(r,frame);
        }
        assert!(same(&patched,&whole),"{case}: after pen up the display differs from a renderer that composed whole cells");
        assert!(compared+3>=RETRACE.len(),"{case}: the stroke kept its sequence in only {compared} frames");
        println!("| {case}, retraced | {level} | {} | {compared} of {} frames compared | {} | {} |",if float {"float"}else {"half-float"},RETRACE.len(),texels[0],texels[1]);
        texels
    }
    fn reverses_like_a_twin_that_composes_every_frame(&self,lead:f32) {
        let (case,doc)=(self.case(),self.document());let (frame,target)=(self.frame(&doc),doc.active_target().unwrap());
        let whole=FramePacket {composite_all:true,..frame};
        let [mut r,mut twin]=[self.settled(&doc,frame),self.settled(&doc,frame)];
        let float=r.scale_display.as_ref().unwrap().texture().format()==wgpu::TextureFormat::Rgba32Float;
        let mut before=Vec::new();
        for step in 0..18 {
            let (ink,ahead)=if step<12 {(458.+6.*step as f32,lead)}else {(530.-6.*(step-12) as f32,-lead)};
            let dabs=[ink,ink+ahead].map(|x|self.at(x));
            stroke_frame(&mut r,frame,target,&self.style,&dabs,true,step);
            stroke_frame(&mut twin,whole,target,&self.style,&dabs,true,step);
            assert!(step==0 || r.scale_display.as_ref().unwrap().contact_id().is_some(),"{case}, frame {step}: the stroke holds a contact");
            before=display_pixels(&twin);
            let texels=differing(&display_pixels(&r),&before,float);
            assert_eq!(texels,0,"{case}, frame {step}: {texels} texels differ from a twin that composes every frame");
        }
        let last=self.at(494.);
        let lift=layer_render::DabBatch {stroke_start:false,stroke_end:true,..crate::test_support::dab_batch(target,self.style.clone(),last.bounds())};
        let up=FramePacket {dabs:std::slice::from_ref(&last),dab_batches:std::slice::from_ref(&lift),time_seconds:2.,..frame};
        crate::test_support::submit_ready(&mut r,up).unwrap();
        crate::test_support::submit_ready(&mut twin,FramePacket {composite_all:true,..up}).unwrap();
        let (shown,now)=(display_pixels(&r),display_pixels(&twin));
        let stale=shown.iter().zip(&now).zip(&before).filter(|((shown,now),before)|!same_texel(shown,now,float) && !same_texel(shown,before,float)).count();
        assert_eq!(stale,0,"{case}, pen up: {stale} texels show neither the twin's pen-up frame nor its frame before");
        println!("| {case}, reversing | 18 live frames equal | pen up shows {} texels of the frame before |",differing(&shown,&now,float));
    }
    fn redrawn(&self)->Redrawn {
        let Self {style,tips,frames,redraws,rounding,..}=self;
        let (case,level,doc)=(self.case(),self.level(),self.document());let (frame,target)=(self.frame(&doc),doc.active_target().unwrap());
        let mut r=self.settled(&doc,frame);
        let cache=r.scale_display.as_ref().unwrap();
        let (plan,float)=(cache.plan,cache.texture().format()==wgpu::TextureFormat::Rgba32Float);
        assert_eq!(plan.level,level as i32,"{case}: the view's level");
        let sequence=|r:&WgpuRasterizer|r.scale_display.as_ref().unwrap().contact_id();
        let mut restarts=0;
        let texels=STROKE.into_iter().take(*frames).enumerate().map(|(step,(ink,tip))| {
            let dabs=[ink,tip,tip+9.].map(|x|self.at(x));
            let before=sequence(&r);
            let patched=stroke_frame(&mut r,frame,target,style,&dabs[..=*tips],true,step).composed_texels;
            let (shown,held)=(bits(&r),sequence(&r));
            let tiles=r.metrics.frame_composited_pages.iter().map(|(_,tile)|*tile).collect::<BTreeSet<_>>();
            let cells=tiles.iter().flat_map(|tile|pages::coordinates(page_rect(*tile),level as i32)).collect::<BTreeSet<_>>()
                .into_iter().map(|cell|pages::bounds(cell,level as i32,plan.extent)).collect::<Vec<_>>();
            let narrowed=cells.iter().copied().filter(|cell|page_coordinates(*cell).any(|tile|!tiles.contains(&tile))).collect::<Vec<_>>();
            if !redraws {assert!(narrowed.is_empty(),"{case}, frame {step}: every cell is composed whole, not {narrowed:?}");return [patched,patched];}
            let whole=redraw_whole(&mut r,frame,target,style,&dabs[1..=*tips],&cells,step);
            if step==0 || held.is_none() || held!=before || sequence(&r)!=held {restarts+=usize::from(step>0);return [whole,whole];}
            let redrawn=bits(&r);
            assert_eq!(shown.len(),(plan.size[0]*plan.size[1]) as usize,"{case}: the display holds the window's texels");
            let differing=narrowed.iter().flat_map(|cell| {
                let [x,y,width,height]=paint_transform::texel_rect(cell.window_local(plan.bounds),1<<level);
                (y..y+height).flat_map(move |row|(x..x+width).map(move |column|(row*plan.size[0]+column) as usize))
            }).filter(|index|shown[*index]!=redrawn[*index]).count();
            assert_eq!(differing,0,"{case}, frame {step}: the cells composed in part, {narrowed:?}, differ from a whole redraw of them");
            assert!(patched<=whole,"{case}, frame {step}: {patched} texels composed where whole cells take {whole}");
            [patched,whole]
        }).collect::<Vec<_>>();
        let last=self.at(540.);
        let lift=layer_render::DabBatch {kind:layer_render::DabBatchKind::Persistent,stroke_id:layer_core::StrokeId(1),stroke_end:true,
            ..crate::test_support::dab_batch(target,style.clone(),last.bounds())};
        crate::test_support::submit_settled(&mut r,FramePacket {dabs:std::slice::from_ref(&last),dab_batches:std::slice::from_ref(&lift),time_seconds:2.,..frame});
        crate::test_support::submit_settled(&mut r,frame);
        let (shown,settled)=(bits(&r),display_pixels(&r));
        r.scale_display.as_ref().unwrap().evict_window(plan.bounds);
        crate::test_support::submit_settled(&mut r,frame);
        let after=display_pixels(&r);
        let error=max_error(&after,&settled);
        let agrees=if float {error<=*rounding} else {differing(&after,&settled,false)==0};
        let bound=if float {format!("float rounding of {rounding}")} else {"1 half-float ULP".to_string()};
        assert!(bits(&r)==shown || *rounding>0. && agrees,
            "{case}: after pen up the display differs from a whole redraw of every cell by {error}; exact routes for one key agree within {bound}");
        let redrawn=Redrawn {case,level,float,restarts,texels};
        println!("{}",redrawn.row());
        redrawn
    }
    fn patches(&self) {let redrawn=self.redrawn();assert!(redrawn.patched()*2>=redrawn.texels.len()-2,"{}: most frames compose less than whole cells: {:?}",redrawn.case,redrawn.texels);}
    fn stays_whole(self) {Self {redraws:false,..self}.redrawn();}
}
const ZOOMS:[f32;3]=[0.5,0.25,0.125];
fn retouching(preset:DefaultBrushPreset)->layer_render::DabStyle {
    layer_render::DabStyle {retouch:Some(layer_core::Retouch {source:layer_core::RetouchSource::Editing,offset:[40.,-120.],..Default::default()}),..crate::layer_tests::preset_style(preset)}
}
fn writers()->Vec<(&'static str,layer_render::DabStyle,usize)> {
    use DefaultBrushPreset::*;
    let style=crate::layer_tests::preset_style;
    vec![("a Pencil",style(Pencil),1),("a Pencil",style(Pencil),0),("an eraser",style(Eraser),1),("a paintbrush",style(Paintbrush),1),("a smudge",style(Smudge),0),("a smudge",style(Smudge),1),
        ("a mixing brush",style(WetRound),0),("a Dither blender",style(DitherBlender),0),("a Scatter blender",style(ScatterBlender),0),("a clone stamp",retouching(CloneStamp),1),
        ("a Liquify push",style(LiquifyPush),0),("a wet-edged brush",wet_edged_brush(),0)]
}

#[test]
fn below_full_size_every_patched_frame_equals_whole_cells_for_each_kind_of_brush_write() {
    for zoom in ZOOMS {for (brush,style,tips) in writers() {Zoomed::new("a photo layer",brush,style,tips,zoom).patches();}}
}

const RETRACE:[(f32,f32);12]=[(492.,498.),(498.,504.),(504.,510.),(510.,516.),(516.,522.),(522.,528.),(516.,510.),(510.,504.),(504.,498.),(498.,492.),(492.,486.),(486.,480.)];
#[test]
fn at_half_size_a_stroke_that_retraces_its_path_with_a_tip_equals_a_renderer_that_never_patches_in_each_scene() {
    use DefaultBrushPreset::{Paintbrush,Pencil};
    let style=crate::layer_tests::preset_style;
    let patching=["a blank layer","a photo layer","the middle layer of five","a layer in a group","a masked layer","a drawing without Paper","a masked layer without Paper"];
    for scene in patching {
        let [patched,whole]=Zoomed::new(scene,"a Pencil",style(Pencil),1,0.5).retraces_like_a_renderer_that_never_patches();
        assert!(patched<whole,"a Pencil on {scene}: the retraced stroke composes less than whole cells: {patched} against {whole}");
    }
    for scene in ["a layer under an adjustment","a layer under a blur","a layer offset by 3 and 5"] {
        Zoomed::new(scene,"a Pencil",style(Pencil),1,0.5).retraces_like_a_renderer_that_never_patches();
    }
    for scene in ["a photo layer","a masked layer without Paper"] {Zoomed::new(scene,"a paintbrush",style(Paintbrush),1,0.5).retraces_like_a_renderer_that_never_patches();}
}

fn level_pages_equal_a_full_reduction(zoom:f32) {
    for (brush,style,tips) in writers() {
        let stroke=Zoomed::new("a photo layer",brush,style,tips,zoom);
        for frames in [3,4,6,8,10,12] {
            let Some((differing,largest,compact))=stroke.level_pages_against_a_full_reduction(frames) else {println!("| {} | {frames} | no sequence |",stroke.case());continue;};
            println!("| {} | {frames} | {differing:?} | {largest:e} | compact {compact} |",stroke.case());
            assert!(differing==[0;2] || compact && largest<1e-6,
                "{}, after {frames} frames: {differing:?} texels of the level pages, away from the tip and under it, differ from a full reduction by up to {largest:e}",stroke.case());
        }
    }
}
#[test]
fn at_half_size_a_stroke_leaves_its_level_pages_equal_to_a_full_reduction() {level_pages_equal_a_full_reduction(0.5);}
#[test]
fn at_quarter_size_a_stroke_leaves_its_level_pages_equal_to_a_full_reduction() {level_pages_equal_a_full_reduction(0.25);}
#[test]
fn at_an_eighth_size_a_stroke_leaves_its_level_pages_equal_to_a_full_reduction() {level_pages_equal_a_full_reduction(0.125);}
#[test]
fn below_full_size_a_stroke_with_two_tips_on_an_offset_layer_leaves_its_level_pages_equal_to_a_full_reduction() {
    for zoom in ZOOMS {for scene in OFFSETS {
        let stroke=Zoomed::new(scene,"a Pencil",crate::layer_tests::preset_style(DefaultBrushPreset::Pencil),2,zoom);
        for frames in [6,9,12] {
            let (differing,largest,_)=stroke.level_pages_against_a_full_reduction(frames).unwrap_or_else(||panic!("{}, after {frames} frames: the stroke holds its sequence",stroke.case()));
            assert_eq!(differing,[0;2],"{}, after {frames} frames: texels of the level pages, away from the tips and under them, differ from a full reduction by up to {largest:e}",stroke.case());
        }
    }}
}
#[test]
fn below_full_size_a_pencil_reversing_on_an_offset_photo_layer_shows_each_frame_like_a_twin_that_composes_every_frame() {
    let pencil=crate::layer_tests::preset_style(DefaultBrushPreset::Pencil);
    for zoom in [0.25,0.14] {
        for (brush,lead) in [("a Pencil predicting its tip",6.),("a Pencil without prediction, previewing its contact's tail",3.)] {
            Zoomed::new("a photo layer offset by 5 and 7",brush,pencil.clone(),1,zoom).reverses_like_a_twin_that_composes_every_frame(lead);
        }
    }
}

fn pencil_and_smudge(scene:&str,zoom:f32)->[Zoomed<'_>;2] {
    let style=crate::layer_tests::preset_style;
    [Zoomed::new(scene,"a Pencil",style(DefaultBrushPreset::Pencil),1,zoom),Zoomed::new(scene,"a smudge",style(DefaultBrushPreset::Smudge),0,zoom)]
}

#[test]
fn below_full_size_every_patched_frame_equals_whole_cells_for_each_layer_setup() {
    for zoom in ZOOMS {
        Zoomed {rounding:1e-6,..Zoomed::new("a blank layer","a Pencil",crate::layer_tests::preset_style(DefaultBrushPreset::Pencil),1,zoom)}.patches();
        for scene in ["the middle layer of five","a layer in a group","a drawing without Paper","a masked layer"] {for stroke in pencil_and_smudge(scene,zoom) {Zoomed {rounding:1e-6,..stroke}.patches();}}
    }
    for zoom in [0.37,0.14] {for stroke in pencil_and_smudge("a photo layer",zoom) {Zoomed {rounding:1e-6,..stroke}.patches();}}
}

#[test]
fn below_full_size_a_cell_drawn_through_an_effect_or_on_an_offset_layer_composes_whole_cells_and_the_same_pixels() {
    for zoom in ZOOMS {
        for scene in ["a layer under an adjustment","a layer under a blur"].into_iter().chain(OFFSETS) {
            for stroke in pencil_and_smudge(scene,zoom) {stroke.stays_whole();}
        }
    }
}

fn keeps_its_ink_outside_the_canvas(label:&str,doc:&Document,mut r:WgpuRasterizer,frame:FramePacket<'_>,style:&layer_render::DabStyle,frames:impl Iterator<Item=Vec<layer_render::Dab>>) {
    let target=doc.active_target().unwrap();
    let canvas=DocRect::from(PixelRect::full(doc.composition().size)).translated(doc.scene().target_offset(target).map(|side|-side)).in_frame(doc.scene().target_extent(target));
    let mut first=None;
    let frames:Vec<_>=frames.collect();
    if style.is_stamp() {
        for (step,dabs) in frames.iter().enumerate() {
            let stroke_id=layer_core::StrokeId(if step==0 {1} else {2});
            let batches=dabs.iter().enumerate().map(|(index,dab)|layer_render::DabBatch {
                kind:if index==0 {layer_render::DabBatchKind::Persistent} else {layer_render::DabBatchKind::Preview},
                stroke_id,first_dab:index as u32,
                stroke_start:index==0 && (step==0 || step==1),
                stroke_end:index==0 && (step==0 || step+1==frames.len()),
                ..crate::test_support::dab_batch(target,style.clone(),dab.bounds())}).collect::<Vec<_>>();
            let packet=FramePacket {dabs,dab_batches:&batches,time_seconds:0.1*(step+1) as f32,..frame};
            if step==0 || step+1==frames.len() {crate::test_support::submit_settled(&mut r,packet);}
            else {crate::test_support::submit_ready(&mut r,packet).unwrap();}
            if step==0 {first=Some(page_reads(&r,target,false));}
        }
    } else {
        for (step,dabs) in frames.into_iter().enumerate() {
            stroke_frame(&mut r,frame,target,style,&dabs,true,step);
            first.get_or_insert_with(||page_reads(&r,target,false));
        }
    }
    let inked:usize=page_reads(&r,target,false).iter().filter_map(|(coordinate,(_,now))|Some((coordinate,now,first.as_ref()?.get(coordinate)?)))
        .map(|(coordinate,now,(_,then))|differing_outside(canvas.window_local(page_rect(*coordinate)),now,then)).sum();
    assert!(inked>0,"{label}: the layer's pages keep the ink drawn outside the canvas");
}
const PAST_THE_CANVAS:[(&str,DefaultBrushPreset,usize,bool);3]=[("a Pencil",DefaultBrushPreset::Pencil,1,true),("an eraser",DefaultBrushPreset::Eraser,1,true),
    ("a Dither blender whose dabs move no paint",DefaultBrushPreset::DitherBlender,0,false)];

#[test]
fn a_stroke_on_the_part_of_an_offset_layer_outside_the_canvas_composes_whole_cells_and_keeps_its_ink() {
    let plain=stroked_over_a_layer([768,512],true);
    let offset=|by:[i64;2],masked:bool| {
        let mut doc=plain.clone();let owner=doc.working.occurrence.unwrap();
        if masked {coverage_mask(&mut doc,owner,[0,0],None);}
        doc.artwork.occurrences.get_mut(owner).unwrap().offset=by;doc
    };
    let [right_and_up,left_and_down,masked]=[([200,-150],false),([-200,150],false),([200,-150],true)].map(|(by,masked)|offset(by,masked));
    let edges=[("past the right edge",&right_and_up,[100.,0.],3),("across the right edge",&right_and_up,[50.,0.],1),("past the top edge",&right_and_up,[0.,-200.],1),
        ("past the bottom edge",&left_and_down,[0.,130.],1),("past the left edge",&left_and_down,[-400.,0.],1),("across the left edge",&left_and_down,[-310.,0.],1),
        ("past the right edge of a masked layer",&masked,[100.,0.],1)];
    for (edge,doc,shift,brushes) in edges {for (brush,preset,tips,inks) in PAST_THE_CANVAS.into_iter().take(brushes) {
        let stroked=Stroked {shift,..Stroked::new(format!("{brush} {edge}"),doc,preset,tips)};
        if inks {
            let (r,frame,_)=stroked.started();
            keeps_its_ink_outside_the_canvas(&stroked.label,doc,r,frame,&stroked.style,STROKE.into_iter().map(|at|stroked.dabs(at)[..=tips].to_vec()));
        }
        stays_whole([stroked]);
    }}
}

#[test]
fn below_full_size_a_stroke_on_the_part_of_an_offset_layer_outside_the_canvas_composes_whole_cells_and_keeps_its_ink() {
    let edges=[("past the right edge","a layer offset by 259 and -5",[259.,-5.],0.5),("across the right edge","a layer offset by 259 and -5",[140.,0.],0.5),
        ("past the top edge","a layer offset by 40 and -160",[0.,-327.],0.5),("past the bottom edge","a layer offset by -130 and 77",[-100.,60.],0.5),
        ("past the left edge","a layer offset by -130 and 77",[-567.,0.],0.5),("across the left edge","a layer offset by -130 and 77",[-500.,0.],0.5),
        ("past the bottom edge","a layer offset by -130 and 77",[0.,317.],0.25),("past the right edge","a masked layer offset by 259 and -5",[259.,-5.],0.5)];
    for (edge,scene,shift,zoom) in edges {for (brush,preset,tips,inks) in PAST_THE_CANVAS {
        let stroke=Zoomed {shift,..Zoomed::new(scene,&format!("{brush} {edge}"),crate::layer_tests::preset_style(preset),tips,zoom)};
        if inks {
            let doc=stroke.document();let frame=stroke.frame(&doc);
            keeps_its_ink_outside_the_canvas(&stroke.case(),&doc,stroke.settled(&doc,frame),frame,&stroke.style,STROKE.into_iter().map(|(ink,tip)|[ink,tip].map(|x|stroke.at(x))[..=tips].to_vec()));
        }
        stroke.stays_whole();
    }}
}

fn every_preset(zoom:f32) {
    for preset in DefaultBrushPreset::ALL {
        let brush=layer_core::default_brush(preset);
        let class=layer_render::DabStyle::for_brush(&brush,layer_core::StrokeTool::Brush).execution;
        if class==layer_core::BrushExecution::Watercolor {continue;}
        let style=if brush.execution.retouches() {retouching(preset)}else {layer_render::DabStyle {execution:class,..crate::layer_tests::preset_style(preset)}};
        let redrawn=Zoomed {diameter:30.,frames:6,
            ..Zoomed::new("a photo layer",&format!("{preset:?} ({class:?})"),style,usize::from(class!=layer_core::BrushExecution::Liquify),zoom)}.redrawn();
        let whole=redrawn.texels.iter().all(|[_,whole]|*whole==0);
        assert_eq!(redrawn.patched()==0,whole,"{}: {:?}",redrawn.case,redrawn.texels);
    }
}
#[test]
fn at_half_size_every_brush_preset_but_watercolor_composes_less_than_whole_cells_and_the_same_pixels() {every_preset(0.5);}
#[test]
fn at_quarter_size_every_brush_preset_but_watercolor_composes_less_than_whole_cells_and_the_same_pixels() {every_preset(0.25);}
#[test]
fn at_an_eighth_size_every_brush_preset_but_watercolor_composes_less_than_whole_cells_and_the_same_pixels() {every_preset(0.125);}

#[test]
fn below_full_size_no_brush_size_composes_more_than_whole_cells_and_small_ones_compose_their_footprint() {
    for (brush,style,tips) in writers().into_iter().filter(|(_,_,tips)|*tips==0).chain([("a Pencil",crate::layer_tests::preset_style(DefaultBrushPreset::Pencil),1)]) {
        for zoom in if brush=="a Pencil" {ZOOMS.to_vec()}else {vec![0.25]} {
            for diameter in [5.,30.,100.,300.,600.,2000.] {Zoomed {diameter,frames:6,..Zoomed::new("a photo layer",brush,style.clone(),tips,zoom)}.redrawn();}
        }
    }
    let redrawn=Zoomed::new("a blank layer","a Pencil",crate::layer_tests::preset_style(DefaultBrushPreset::Pencil),0,0.25).redrawn();
    let (cell,footprint)=(u64::from(PAGE_SIZE).pow(2),(9u64.div_ceil(4)+1).pow(2));
    let inside=redrawn.texels[2..].iter().filter(|[patched,_]|*patched<cell/64).collect::<Vec<_>>();
    assert!(inside.len()>=8 && inside.iter().all(|[patched,_]|*patched<=4*footprint),"{}: a frame inside a cell composes a few times its {footprint} texel footprint: {:?}",redrawn.case,redrawn.texels);
}

#[test]
fn a_blender_prediction_over_a_rectangle_prepares_the_neighbors_of_every_page_it_writes() {
    use layer_core::color::SampleDepth;
    use layer_engine::{CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ViewTransform, input_queue};

    let extent = [4248, 2832];
    let photo = rgba8_source(extent, |x, y| [(x * 3 % 251) as u8, (y * 5 % 241) as u8, ((x + y) % 197) as u8, 255]);
    let mut project = layer_color::photo_project(Arc::unwrap_or_clone(photo), Default::default(), "Photo".into(), SampleDepth::U8).unwrap();
    crate::test_support::add_paint(&mut project.artwork, "Paint", extent);
    let mut document = layer_core::Document::from_artwork(project.artwork).unwrap();
    assert_eq!(document.composition().size, extent);
    let photo = document.scene().order().iter().copied()
        .find(|id| document.scene().occurrence(*id).unwrap().name.as_ref() == "Photo").unwrap();
    document.working.occurrence = Some(photo);
    document.working.target = document.scene().source_target(photo);
    assert!(document.scene().paint_base(document.working.target.unwrap()).is_some());

    let [zoom, x, y] = [0.33686438, 286.50006, 181.00003];
    let view = layer_render::ViewState { width_px: 1920, height_px: 1200, document_to_surface: [zoom, 0., 0., zoom, x, y] };
    let transform = ViewTransform { revision: 5, surface_to_document: [1. / zoom, 0., 0., 1. / zoom, -x / zoom, -y / zoom] };
    let mut rasterizer = renderer(&document);
    crate::test_support::write_only_dry_material(&mut rasterizer);
    let (mut input, consumer) = input_queue(2048);
    let mut engine = CanvasEngine::new(rasterizer, document, consumer, view, transform).unwrap();
    let brush = layer_core::BrushSnapshot { diameter: 512., ..layer_core::default_brush(DefaultBrushPreset::DitherBlender) };
    engine.set_brush(brush).unwrap();
    engine.set_instant_feedback(InstantFeedbackConfig {
        enabled: true, use_platform_prediction: false, prediction_horizon_micros: 16_000, ..Default::default()
    }).unwrap();
    let mut clock = 1_000_000_000;
    let mut sequence = 0;
    settle_engine(&mut engine, &mut clock);
    for (label, samples) in [("prime", 300), ("second", 25)] {
        let start = clock + 16_666_667;
        let mut next_frame = start;
        for step in 0..=samples {
            let sample_ns = start + step * 5_000_000;
            while next_frame < sample_ns {
                engine.render_frame_at(next_frame).unwrap_or_else(|error| panic!("{label}, before sample {step}: {error}"));
                engine.backend_mut().wait_idle().unwrap();
                next_frame += 16_666_667;
            }
            let angle = step as f32 * 0.005 * std::f32::consts::TAU;
            let phase = if step == 0 { PenPhase::Down } else if step == samples { PenPhase::Up } else { PenPhase::Move };
            sequence += 1;
            input.push(PenEvent {
                timestamp_ns: sample_ns, view_revision: 5, pressure: if phase == PenPhase::Up { 0. } else { 1. },
                ..crate::test_support::pen(sequence, phase, [1002. + 185. * angle.cos(), 658. + 90. * angle.sin()], SampleFlags::PRIMARY)
            }).unwrap();
        }
        clock = next_frame;
        settle_engine(&mut engine, &mut clock);
        assert!(engine.can_undo(), "{label} Dither contact should commit");
    }
}

struct Wash {
    engine:layer_engine::CanvasEngine<WgpuRasterizer>,
    input:layer_engine::InputProducer<layer_engine::PenEvent>,
    view:layer_render::ViewState,
    photo:Arc<SourceImage>,
    gated:Vec<(Arc<SourceImage>,[u32;2])>,
    clock:u64,
    events:u64,
}
#[derive(Clone,Copy,Debug)]
struct Sample {dabs:u64,composed:u64,contact:Option<u64>}
impl Wash {
    const TICK:u64=16_666_667;
    const ROW:f32=1400.;
    const NEIGHBOURS:[[u32;2];2]=[[8,3],[8,7]];
    fn path()->Vec<f32> {(0..=16).map(|step|1100.+100.*step as f32).collect()}
    fn new(preset:DefaultBrushPreset,gated:&[[u32;2]],offset:[i64;2])->(Self,Vec<crate::test_support::GatedStore>) {
        use layer_engine::{CanvasEngine,InstantFeedbackConfig,ViewTransform,input_queue};
        let (extent,zoom)=([4000,3000],0.25);
        let mut doc=document_at(extent);
        occurrence_mut(&mut doc,0).offset=offset;reindex(&mut doc);
        let photo=doc.scene().paint_base(doc.active_target().unwrap()).unwrap().image.storage().clone();
        let mut view=crate::test_support::view([512,384]);
        view.document_to_surface=[zoom,0.,0.,zoom,256.-zoom*extent[0] as f32/2.,192.-zoom*extent[1] as f32/2.];
        let [_,_,_,_,x,y]=view.document_to_surface;
        let (input,consumer)=input_queue(64);
        let mut engine=CanvasEngine::new(renderer(&doc),doc,consumer,view,ViewTransform {revision:1,surface_to_document:[1./zoom,0.,0.,1./zoom,-x/zoom,-y/zoom]}).unwrap();
        let brush=layer_core::BrushSnapshot {diameter:30.,..layer_core::default_brush(preset)};
        engine.set_brush(brush).unwrap();
        engine.set_instant_feedback(InstantFeedbackConfig {use_platform_prediction:false,..Default::default()}).unwrap();
        let mut wash=Self {engine,input,view,photo,gated:Vec::new(),clock:1_000_000_000,events:0};
        settle_engine(&mut wash.engine,&mut wash.clock);
        let stores=gated.iter().map(|tile| {
            let mut stored=(*wash.photo).clone();stored.tiles.retain(|coordinate,_|coordinate==tile);
            crate::test_support::GatedStore::new(&layer_core::raster_storage::RetainedTiles::from_sources([&stored]),false)
        }).collect();
        wash.gated=gated.iter().map(|tile|(wash.photo.clone(),*tile)).collect();
        let r=wash.engine.backend_mut();
        r.device.source_samples.trim_to(0);
        r.source_tiles.borrow().release_ready();r.source_tiles.borrow_mut().retire_evicted();
        assert!(wash.clock<600_000_000_000,"the fixture settles within its clock");
        wash.clock=600_000_000_000;
        (wash,stores)
    }
    fn release(&mut self,stores:&[crate::test_support::GatedStore]) {
        for store in stores {store.gate.release();}
        self.gated.clear();
    }
    fn awaits(&self,tile:[u32;2])->Option<Class> {self.engine.backend().moving_decode.as_ref().and_then(|(_,queue)|queue.awaits_image(&self.photo,tile))}
    fn arrive(&mut self) {
        let (r,gated)=(self.engine.backend_mut(),&self.gated);
        crate::test_support::wait_until("the requested decodes arrive",|| {
            let awaited=r.moving_decode.as_ref().map_or(0,|(_,queue)|queue.awaited()-gated.iter().filter(|(source,tile)|queue.awaits_image(source,*tile).is_some()).count());
            if awaited==0 && r.source_results.is_empty() {return Ok(());}
            crate::test_support::submit_encoded(r,|r,encoder|r.drain_image_decodes(encoder).unwrap());
            Err(awaited)
        });
    }
    fn pen(&mut self,phase:layer_engine::PenPhase,[x,y]:[f32;2])->Sample {
        use layer_engine::{PenEvent,PenPhase,SampleFlags};
        self.events+=1;self.clock+=Self::TICK;
        let [zoom,_,_,_,tx,ty]=self.view.document_to_surface;
        self.input.push(PenEvent {timestamp_ns:self.clock,view_revision:1,pressure:if phase==PenPhase::Up {0.}else {1.},
            ..crate::test_support::pen(self.events,phase,[x*zoom+tx,y*zoom+ty],SampleFlags::PRIMARY)}).unwrap();
        let (counts,dabs)=(crate::test_support::PassCounts::snapshot(),self.engine.backend().metrics.dabs);
        let deadline=std::time::Instant::now()+crate::READBACK_TIMEOUT;
        loop {
            self.engine.render_frame_at(self.clock).unwrap();self.engine.backend_mut().wait_idle().unwrap();
            if !self.engine.has_pending_input() && !self.engine.has_pending_document_edits() {break;}
            assert!(std::time::Instant::now()<deadline,"sample {} is consumed",self.events);
            if phase==PenPhase::Up {self.clock+=Self::TICK;}
        }
        let r=self.engine.backend();
        Sample {dabs:r.metrics.dabs-dabs,composed:crate::test_support::PassCounts::snapshot().delta(counts).composed_texels,contact:r.scale_display.as_ref().unwrap().contact_id()}
    }
    fn stroke(&mut self,path:&[f32],mut after:impl FnMut(&mut Self,usize,Sample))->Vec<Sample> {
        path.iter().enumerate().map(|(step,x)| {
            let sample=self.pen(if step==0 {layer_engine::PenPhase::Down}else {layer_engine::PenPhase::Move},[*x,Self::ROW]);
            after(self,step,sample);
            self.arrive();
            sample
        }).collect()
    }
    fn lift(mut self,path:&[f32]) {
        self.pen(layer_engine::PenPhase::Up,[*path.last().unwrap(),Self::ROW]);
        settle_engine(&mut self.engine,&mut self.clock);
    }
}
fn in_one_contact(samples:&[Sample])->bool {samples[1].contact.is_some() && samples[1..].iter().all(|sample|sample.contact==samples[1].contact)}

#[test]
fn a_pencil_stroke_asks_ahead_only_for_the_stored_tiles_under_its_next_dabs() {
    let path=Wash::path();
    let (mut wash,stores)=Wash::new(DefaultBrushPreset::Pencil,&Wash::NEIGHBOURS,[0;2]);
    let mut asked=BTreeSet::new();
    let samples=wash.stroke(&path,|wash,_,_|asked.extend(page_coordinates(PixelRect::full(wash.photo.extent)).filter(|tile|wash.awaits(*tile)==Some(Class::Prefetch))));
    assert!(in_one_contact(&samples) && samples[1..].iter().all(|sample|sample.dabs>0 && sample.composed>0),"every Move composes in its contact: {samples:?}");
    assert!(!asked.is_empty() && asked.iter().all(|tile|tile[1]==(Wash::ROW as u32)/PAGE_SIZE),"a Pencil asks ahead for tiles in the row it draws on: {asked:?}");
    assert!(stores.iter().all(|store|store.gate.reads.load(std::sync::atomic::Ordering::Acquire)==0),"no read reaches the tiles two rows from the stroke");
    wash.release(&stores);
    wash.lift(&path);
}

#[test]
fn predicted_pencil_strokes_on_a_photo_at_full_size_publish_only_what_their_dabs_and_tips_change_from_pen_down_to_pen_up() {
    let (extent,surface,frames)=([3072,2048],[1536,1024],24);
    let photo=rgba8_source(extent,|x,y|[(x*7%256) as u8,(y*5%256) as u8,((x+y)%256) as u8,255]);
    let doc=layer_color::photo_project(Arc::unwrap_or_clone(photo),Default::default(),"Ink".into(),SampleDepth::U8).unwrap();
    let target=doc.active_target().unwrap();
    let mut style=crate::layer_tests::preset_style(DefaultBrushPreset::Pencil);style.blend_space=doc.composition().blend;
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.blend_space=doc.composition().blend;
    frame.view=layer_render::ViewState {width_px:surface[0],height_px:surface[1],document_to_surface:[1.,0.,0.,1.,-768.,-512.]};
    let mut r=renderer(&doc);
    crate::test_support::submit_settled(&mut r,frame);
    assert_eq!(r.scale_display.as_ref().unwrap().plan.level,0);
    let format=wgpu::TextureFormat::Rgba8UnormSrgb;
    let (shown,shown_view)=crate::create_target(r.device(),surface,format,"retained stroke");
    let (whole,whole_view)=crate::create_target(r.device(),surface,format,"repainted stroke");
    let mut retained=crate::ViewportPresenter::for_surface(&r,format,crate::SdrSurfaceColor::Srgb).unwrap();
    retained.set_target_retention(crate::TargetRetention::Kept);
    let mut presents_whole=|r:&WgpuRasterizer| {
        pollster::block_on(retained.prepare(r)).unwrap();
        retained.present(r,&shown_view,frame.view,[0.2;4]).unwrap();
        let mut full=crate::ViewportPresenter::for_surface(r,format,crate::SdrSurfaceColor::Srgb).unwrap();
        pollster::block_on(full.prepare(r)).unwrap();
        full.present(r,&whole_view,frame.view,[0.2;4]).unwrap();
        crate::layer_tests::page_bytes(r,&shown)==crate::layer_tests::page_bytes(r,&whole)
    };
    assert!(presents_whole(&r),"the settled photo presents like a full repaint");
    let reach=|dab:&layer_render::Dab|crate::pixel_rect::pixel_rect(dab.bounds(),extent);
    let cells=|area:PixelRect|pages::coordinates(area,0).fold(PixelRect::EMPTY,|cells,coordinate|cells.union(pages::bounds(coordinate,0,extent)));
    let (mut wide,mut stale)=(Vec::new(),Vec::new());
    for (stroke,y,start,heading) in [(1,1020.,1000.,16.),(2,1040.,1384.,-16.)] {
        let mut tip=PixelRect::EMPTY;
        for step in 0..=frames {
            let x=start+heading*step as f32;
            let dabs=[pencil(x,y,15.,&style),pencil(x+heading/2.,y,15.,&style)];
            let [persistent,preview]=predicted_batches(target,&style,stroke,&dabs,step==0);
            let lifted=layer_render::DabBatch {stroke_end:true,..persistent.clone()};
            let batches=if step==frames {vec![lifted]}else {vec![persistent,preview]};
            let (revision,projected)=(r.composite_revision,r.scale_display.as_ref().unwrap().projected_cells());
            crate::test_support::submit_ready(&mut r,FramePacket {dabs:&dabs,dab_batches:&batches,time_seconds:0.01*(step+1) as f32,..frame}).unwrap();
            crate::test_support::complete(&r);
            let painted=reach(&dabs[0]).union(if step==frames {PixelRect::EMPTY}else {reach(&dabs[1])}).union(tip);
            tip=if step==frames {PixelRect::EMPTY}else {reach(&dabs[1])};
            let allowed=projected.into_iter().filter(|cell|!cell.intersect(cells(painted)).is_empty()).fold(painted,PixelRect::union);
            let damage=r.composite_damage_since(revision).unwrap();
            if damage.union(allowed)!=allowed {wide.push((stroke,step,damage,allowed));}
            if !presents_whole(&r) {stale.push((stroke,step));}
        }
    }
    crate::test_support::submit_settled(&mut r,frame);
    assert!(wide.is_empty(),"a frame from pen-down to pen-up published more than its dabs and tips changed and the projected cells it recomposed (stroke, frame, published, allowed): {wide:?}");
    assert!(stale.is_empty(),"the retained picture differs from a full repaint after (stroke, frame) {stale:?}");
    assert!(presents_whole(&r),"after pen-up and settling, the retained picture differs from a full repaint");
}

#[test]
fn refinement_after_a_pencil_stroke_on_a_complete_photo_view_publishes_only_the_cells_the_stroke_reached() {
    let (extent,surface)=([3072,2048],[1536,1024]);
    let photo=rgba8_source(extent,|x,y|[(x*7%256) as u8,(y*5%256) as u8,((x+y)%256) as u8,255]);
    let doc=layer_color::photo_project(Arc::unwrap_or_clone(photo),Default::default(),"Ink".into(),SampleDepth::U8).unwrap();
    let target=doc.active_target().unwrap();
    let mut style=crate::layer_tests::preset_style(DefaultBrushPreset::Pencil);style.blend_space=doc.composition().blend;
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.blend_space=doc.composition().blend;
    frame.view=layer_render::ViewState {width_px:surface[0],height_px:surface[1],document_to_surface:[1.,0.,0.,1.,-768.,-512.]};
    let mut r=renderer(&doc);
    crate::test_support::submit_settled(&mut r,frame);
    assert!(r.scale_display.as_ref().unwrap().overview.is_some(),"the photo view keeps an overview");
    let format=wgpu::TextureFormat::Rgba8UnormSrgb;
    let (shown,shown_view)=crate::create_target(r.device(),surface,format,"retained refinement");
    let (whole,whole_view)=crate::create_target(r.device(),surface,format,"repainted refinement");
    let mut retained=crate::ViewportPresenter::for_surface(&r,format,crate::SdrSurfaceColor::Srgb).unwrap();
    retained.set_target_retention(crate::TargetRetention::Kept);
    let mut presents_whole=|r:&WgpuRasterizer| {
        pollster::block_on(retained.prepare(r)).unwrap();
        retained.present(r,&shown_view,frame.view,[0.2;4]).unwrap();
        let mut full=crate::ViewportPresenter::for_surface(r,format,crate::SdrSurfaceColor::Srgb).unwrap();
        pollster::block_on(full.prepare(r)).unwrap();
        full.present(r,&whole_view,frame.view,[0.2;4]).unwrap();
        crate::layer_tests::page_bytes(r,&shown)==crate::layer_tests::page_bytes(r,&whole)
    };
    assert!(presents_whole(&r),"the settled photo presents like a full repaint");
    let mut reached=PixelRect::EMPTY;
    for step in 0..=8 {
        let x=1000.+16.*step as f32;
        let dabs=[pencil(x,1020.,15.,&style),pencil(x+8.,1020.,15.,&style)];
        let [persistent,preview]=predicted_batches(target,&style,1,&dabs,step==0);
        let batches=if step==8 {vec![layer_render::DabBatch {stroke_end:true,..persistent}]}else {vec![persistent,preview]};
        crate::test_support::submit_ready(&mut r,FramePacket {dabs:&dabs,dab_batches:&batches,time_seconds:0.01*(step+1) as f32,..frame}).unwrap();
        crate::test_support::complete(&r);
        reached=dabs.iter().fold(reached,|reached,dab|reached.union(crate::pixel_rect::pixel_rect(dab.bounds(),extent)));
        assert!(presents_whole(&r),"the stroke presents like a full repaint after frame {step}");
    }
    let cells=pages::coordinates(reached,0).fold(PixelRect::EMPTY,|cells,coordinate|cells.union(pages::bounds(coordinate,0,extent)));
    let (mut revision,mut wide,mut stale)=(r.composite_revision,Vec::new(),0);
    crate::test_support::submit_settled_observing(&mut r,frame,|r| {
        let damage=r.composite_damage_since(revision).unwrap();
        if damage.union(cells)!=cells {wide.push(damage);}
        revision=r.composite_revision;
        stale+=usize::from(!presents_whole(r));
    });
    assert!(wide.is_empty(),"refinement after pen-up published more than the cells the stroke reached {cells:?}: {wide:?}");
    assert_eq!(stale,0,"a refinement frame's retained picture differs from a full repaint");
}

#[test]
fn a_presenter_that_misses_refinement_pictures_repaints_only_what_they_changed() {
    let (extent,surface)=([3072,2048],[1536,1024]);
    let photo=rgba8_source(extent,|x,y|[(x*7%256) as u8,(y*5%256) as u8,((x+y)%256) as u8,255]);
    let doc=layer_color::photo_project(Arc::unwrap_or_clone(photo),Default::default(),"Ink".into(),SampleDepth::U8).unwrap();
    let target=doc.active_target().unwrap();
    let mut style=crate::layer_tests::preset_style(DefaultBrushPreset::Pencil);style.blend_space=doc.composition().blend;
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.blend_space=doc.composition().blend;
    frame.view=layer_render::ViewState {width_px:surface[0],height_px:surface[1],document_to_surface:[1.,0.,0.,1.,-768.,-512.]};
    let mut r=renderer(&doc);
    crate::test_support::submit_settled(&mut r,frame);
    let format=wgpu::TextureFormat::Rgba8UnormSrgb;
    let (shown,shown_view)=crate::create_target(r.device(),surface,format,"retained refinement");
    let (whole,whole_view)=crate::create_target(r.device(),surface,format,"repainted refinement");
    let retained=std::cell::RefCell::new(crate::ViewportPresenter::for_surface(&r,format,crate::SdrSurfaceColor::Srgb).unwrap());
    retained.borrow_mut().set_target_retention(crate::TargetRetention::Kept);
    let marker=[255u8,0,255,255].repeat(64);
    let present=|r:&WgpuRasterizer| {
        pollster::block_on(retained.borrow_mut().prepare(r)).unwrap();
        retained.borrow_mut().present(r,&shown_view,frame.view,[0.2;4]).unwrap();
        let mut full=crate::ViewportPresenter::for_surface(r,format,crate::SdrSurfaceColor::Srgb).unwrap();
        pollster::block_on(full.prepare(r)).unwrap();
        full.present(r,&whole_view,frame.view,[0.2;4]).unwrap();
        let (kept,repainted)=(crate::layer_tests::page_bytes(r,&shown),crate::layer_tests::page_bytes(r,&whole));
        let marked=|index:usize|index%(surface[0] as usize)<8 && index/(surface[0] as usize)<8;
        let kept_marker=kept.chunks(4).enumerate().filter(|(index,_)|marked(*index)).all(|(_,pixel)|pixel==&marker[..4]);
        (kept_marker,kept.chunks(4).zip(repainted.chunks(4)).enumerate().all(|(index,(a,b))|marked(index) || a==b))
    };
    assert!(present(&r).1,"the settled photo presents like a full repaint");
    r.queue().write_texture(wgpu::TexelCopyTextureInfo {texture:&shown,mip_level:0,origin:wgpu::Origin3d::ZERO,aspect:wgpu::TextureAspect::All},&marker,
        wgpu::TexelCopyBufferLayout {offset:0,bytes_per_row:Some(32),rows_per_image:None},wgpu::Extent3d {width:8,height:8,depth_or_array_layers:1});
    for (stroke,y) in [(1,900.),(2,1150.),(3,1400.)] {
        for step in 0..=10 {
            let x=1100.+100.*step as f32;
            let dabs=[pencil(x,y,15.,&style),pencil(x+8.,y,15.,&style)];
            let [persistent,preview]=predicted_batches(target,&style,stroke,&dabs,step==0);
            let batches=if step==10 {vec![layer_render::DabBatch {stroke_end:true,..persistent}]}else {vec![persistent,preview]};
            crate::test_support::submit_ready(&mut r,FramePacket {dabs:&dabs,dab_batches:&batches,time_seconds:0.01*(step+1) as f32,..frame}).unwrap();
            crate::test_support::complete(&r);
            assert_eq!(present(&r),(true,true),"stroke {stroke} frame {step} keeps the marked corner and presents like a full repaint");
        }
    }
    let (mut presented,mut skipped,mut failures,mut frames)=(r.composite_revision,0,Vec::new(),0);
    let mut check=|r:&WgpuRasterizer| {
        skipped+=usize::from(r.composite_revision.wrapping_sub(presented)>1);presented=r.composite_revision;
        let outcome=present(r);
        if outcome!=(true,true) {failures.push((r.composite_revision,outcome));}
    };
    crate::test_support::with_pace([crate::frame_pace::MOVING_TAPS,1<<18],||crate::test_support::submit_settled_observing(&mut r,frame,|r| {
        frames+=1;
        if frames%3==0 {check(r);}
    }));
    check(&r);
    assert!(skipped>0,"the presenter misses at least one refinement picture");
    assert!(failures.is_empty(),"a present after missed refinement pictures repainted the marked corner or differs from a full repaint (revision, (marker kept, picture equal)): {failures:?}");
}

fn forget_material_bindings(r:&WgpuRasterizer) {
    let pages=r.paint_layers.iter().flat_map(|layer|&layer.pages).chain(r.preview_layers.values().flat_map(|layer|&layer.pages));
    let coverage=r.paint_layers.iter().flat_map(|layer|&layer.coverage_pages).chain(&r.preview_coverage_pages);
    for surface in pages.flat_map(|page|std::iter::once(&page.primary).chain(&page.secondary)).chain(coverage.flat_map(|page|[&page.primary,&page.secondary])) {
        surface.clear_bindings();
    }
}

fn evict_a_spare(r:&mut WgpuRasterizer,target:SourceTarget,coordinate:[u32;2]) {
    let spare=crate::resident::Resident::unwritten(r.create_page_surface(&r.raster_tiers.paint,"evicted spare"));
    fn page(r:&mut WgpuRasterizer,target:SourceTarget,coordinate:[u32;2])->&mut LayerPage {
        r.paint_layers.iter_mut().find(|layer|layer.id==target).unwrap().pages.iter_mut().find(|page|page.coordinate==coordinate).unwrap()
    }
    page(r,target,coordinate).secondary=Some(spare);
    crate::test_support::evict_published_pages(r);
    assert!(page(r,target,coordinate).secondary.is_none(),"the budget evicts the unrelated spare");
}

fn steady_predicted_stroke_rebinds_without_new_bind_groups(evicting:bool) {
    let extent=[4096,2048];let doc=document_at(extent);let target=primary_target(&doc);let style=crate::layer_tests::preset_style(DefaultBrushPreset::GPen);
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,4);
    let [mut r,mut twin]=[renderer(&doc),renderer(&doc)];
    let far=stroke_dab(3700.,1900.);let elsewhere=layer_render::DabBatch {stroke_id:layer_core::StrokeId(2),..stroke_batch(target,&far,true,true)};
    for r in [&mut r,&mut twin] {
        crate::test_support::submit_settled(r,frame);
        crate::test_support::submit_settled(r,FramePacket {dabs:std::slice::from_ref(&far),dab_batches:std::slice::from_ref(&elsewhere),..frame});
    }
    let dabs=|x:f32|[x,x+4.].map(|x|{let mut dab=material_dab(x,1024.,&style);dab.radii=[512.;2];dab});
    for step in 0..7 {
        let (x,time)=(1100.+4.*step as f32,0.01*(step+1) as f32);
        if evicting {for r in [&mut r,&mut twin] {evict_a_spare(r,target,[14,7]);}}
        let counts=predicted_frame(&mut r,frame,target,&style,1,&dabs(x),step==0,time);
        forget_material_bindings(&twin);
        predicted_frame(&mut twin,frame,target,&style,1,&dabs(x),step==0,time);
        assert!(step<3 || counts.material_bind_groups==0,"steady frame {step} of a 1024 px G-Pen created {} material bind groups",counts.material_bind_groups);
        let error=max_error(&display_pixels(&r),&display_pixels(&twin));
        assert!(error==0.,"frame {step} with reused bindings differs from freshly bound pages by {error}");
    }
}

#[test]
fn a_steady_predicted_stroke_rebinds_its_material_pages_without_new_bind_groups() {
    steady_predicted_stroke_rebinds_without_new_bind_groups(false);
}

#[test]
fn evicting_an_unrelated_page_every_frame_keeps_a_steady_stroke_s_bindings() {
    steady_predicted_stroke_rebinds_without_new_bind_groups(true);
}

fn steady_ink_frame_passes(radius:f32)->u64 {
    let extent=[4096,2048];let doc=document_at(extent);let target=primary_target(&doc);let style=crate::layer_tests::preset_style(DefaultBrushPreset::GPen);
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,4);
    let mut r=renderer(&doc);
    crate::test_support::submit_settled(&mut r,frame);
    (0..7).map(|step| {
        let x=1100.+4.*step as f32;
        let dabs=[x,x+4.].map(|x|{let mut dab=material_dab(x,1024.,&style);dab.radii=[radius;2];dab});
        let batches=predicted_batches(target,&style,1,&dabs,step==0);
        let counts=crate::test_support::PassCounts::snapshot();
        crate::test_support::submit_ready(&mut r,FramePacket {dabs:&dabs,dab_batches:&batches,time_seconds:0.01*(step+1) as f32,..frame}).unwrap();
        crate::test_support::PassCounts::snapshot().delta(counts).total
    }).skip(3).min().unwrap()
}

#[test]
fn a_predicted_ink_frame_takes_no_more_passes_for_a_brush_over_many_pages() {
    let [large,small]=[steady_ink_frame_passes(512.),steady_ink_frame_passes(15.)];
    assert!(large<=small,"a predicted 1024 px G-Pen frame took {large} passes, a 30 px one {small}");
}

#[test]
fn a_stroke_under_a_filter_that_reads_the_whole_drawing_leaves_no_cell_more_than_one_frame_behind() {
    let mut behind=Vec::new();
    for divisor in [1,2] {
        let extent=[1280*divisor,768*divisor];let mut doc=document_at(extent);let ink=doc.working.occurrence.unwrap();
        let mirror=effect_occurrence(&mut doc,layer_core::EffectInstance::new(crate::tests::fixture("kaleidoscope").program()),"Kaleidoscope");
        set_effect_value(&mut doc,mirror,"segments",layer_core::EffectValue::Number(14.));
        set_root_entries(&mut doc,vec![mirror,ink]);
        let target=doc.active_target().unwrap();
        let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,divisor);
        let [mut r,mut twin]=[renderer(&doc),renderer(&doc)];
        for r in [&mut r,&mut twin] {crate::test_support::submit_settled(r,frame);}
        let texels=texels_inside(r.scale_display.as_ref().unwrap().plan,PixelRect::full(extent));
        let mut whole=vec![display_pixels(&twin)];
        for step in 0..5 {
            let dab=stroke_dab((1040.+20.*step as f32)*divisor as f32,384.*divisor as f32);let batch=stroke_batch(target,&dab,step==0,false);
            let next=FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),time_seconds:0.01*(step+1) as f32,..frame};
            crate::test_support::submit_ready(&mut r,next).unwrap();
            crate::test_support::submit_ready(&mut twin,FramePacket {composite_all:true,..next}).unwrap();
            assert!(r.scale_display.as_ref().unwrap().contact_id().is_some(),"at 1/{divisor} frame {step} draws in contact");
            if !twin.scale_display.as_ref().unwrap().stale_cells().is_empty() {continue;}
            whole.push(display_pixels(&twin));
            let shown=display_pixels(&r);let mut errors=BTreeMap::<[u32;2],[f32;2]>::new();
            for &(cell,index) in &texels {
                for (error,whole) in errors.entry(cell).or_default().iter_mut().zip(whole.iter().rev()) {*error=error.max(max_error(&shown[index..=index],&whole[index..=index]));}
            }
            behind.extend(errors.into_iter().filter(|(_,errors)|errors.iter().all(|error|*error>=1e-4)).map(|(cell,_)|format!("at 1/{divisor} frame {step} cell {cell:?}")));
        }
        assert!(whole.len()>3,"at 1/{divisor} the twin composes every cell in most frames");
    }
    assert!(behind.is_empty(),"each cell shows the whole picture of its frame or the one before: {behind:#?}");
}

#[test]
fn a_stroke_on_a_filter_mask_lifted_while_its_cells_still_load_settles_like_a_fresh_renderer() {
    let extent=[2048,1024];let mut doc=document_at(extent);
    let halftone=effect_occurrence(&mut doc,layer_core::EffectInstance::new(layer_core::bundled_effect_catalog().get("halftone").unwrap().program()),"Halftone");
    insert_occurrence(&mut doc,halftone,0);
    let target=SourceTarget::Coverage(coverage_mask(&mut doc,halftone,[0,0],None));
    doc.working.occurrence=Some(halftone);doc.working.target=Some(target);
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,2);
    let mut dab=stroke_dab(700.,500.);dab.radii=[150.;2];dab.color_rgba_linear=[0.,0.,0.,1.];
    let batch=stroke_batch(target,&dab,true,true);
    let [loading,loaded]=[false,true].map(|loaded| {
        let mut r=renderer(&doc);
        if loaded {crate::test_support::submit_settled(&mut r,frame);}
        crate::test_support::submit_ready(&mut r,FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),time_seconds:0.01,..frame}).unwrap();
        crate::test_support::submit_settled(&mut r,FramePacket {time_seconds:1.,..frame});
        display_pixels(&r)
    });
    let error=max_error(&loading,&loaded);
    assert!(error<1e-4,"a stroke lifted while its cells load differs from one drawn on a loaded view by {error}");
}

#[test]
fn a_filter_makes_no_pictures_before_its_input_loads_and_frees_the_ones_it_replaces() {
    let extent=[2048,1024];
    let mut doc=document_at(extent);let flats=doc.working.occurrence.unwrap();
    let source=rgba8_source(extent,|x,y|[90,60,(x/16) as u8,if (x/97+y/61)%3==0 {160}else {0}]);
    let shade=paint_occurrence(&mut doc,"Shade",Some(source.clone()));
    let halftone=effect_occurrence(&mut doc,layer_core::EffectInstance::new(layer_core::bundled_effect_catalog().get("halftone").unwrap().program()),"Halftone");
    set_root_entries(&mut doc,vec![halftone,shade,flats]);
    let [last,others]=[true,false].map(|last| {
        let mut inventory=(*source).clone();inventory.tiles.retain(|coordinate,_|(*coordinate==[1,1])==last);
        crate::test_support::GatedStore::new(&layer_core::raster_storage::RetainedTiles::from_sources([&inventory]),false)
    });
    let frame=FramePacket {composite_all:false,view:view_at(extent,2),..packet(doc.scene(),extent)};
    let mut r=renderer(&doc);let mut time=0.;
    let mut submit=|r:&mut WgpuRasterizer| {
        time+=0.016;crate::test_support::submit_ready(r,FramePacket {time_seconds:time,..frame}).unwrap();
        r.scene.as_ref().unwrap().image_textures()
    };
    for _ in 0..8 {assert!(submit(&mut r).is_empty(),"a filter whose input is still loading holds no pictures");}
    others.gate.release();
    let replaced=crate::test_support::wait_until("the loaded part of the input is drawn",|| {
        let pictures=submit(&mut r);if pictures.is_empty() {Err(())}else {Ok(pictures)}
    });
    let kept=submit(&mut r);
    for texture in replaced.iter().filter(|texture|!kept.contains(texture)) {
        let scope=r.device.push_error_scope(wgpu::ErrorFilter::Validation);
        r.queue.write_texture(texture.as_image_copy(),&[0;16],wgpu::TexelCopyBufferLayout::default(),wgpu::Extent3d {width:1,height:1,depth_or_array_layers:1});
        assert!(pollster::block_on(scope.pop()).is_some(),"a replaced filter picture of {:?} is still allocated",texture.size());
    }
    assert_ne!(kept,replaced,"a waiting filter starts over in the next frame");
    last.gate.release();
    crate::test_support::submit_settled(&mut r,FramePacket {time_seconds:1.,..frame});
}

#[test]
fn ending_stamp_contact_releases_exclusive_photo_slots_before_the_stroke_is_finished() {
    let extent=[4096,2048];
    let (mut doc,below)=over_a_photo(extent);
    doc.working.occurrence=Some(below);
    doc.working.target=doc.scene().source_target(below);
    let target=doc.active_target().unwrap();
    let base=doc.scene().paint_base(target).unwrap();
    let photo=base.image.storage().clone();
    let style=crate::layer_tests::preset_style(DefaultBrushPreset::Paintbrush);
    assert!(style.is_stamp());
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,4);
    let sweep=[[1200.,640.],[2300.,640.],[3400.,640.],[1200.,1400.],[2300.,1400.],[3400.,1400.]];
    let wide_dab=|[x,y]:[f32;2]|layer_render::Dab {radii:[520.;2],..material_dab(x,y,&style)};
    let batch_for=|dab:&layer_render::Dab,start:bool,end:bool|layer_render::DabBatch {
        stroke_id:layer_core::StrokeId(1),stroke_start:start,stroke_end:end,
        ..dab_batch(target,style.clone(),dab.bounds())
    };
    let end_dab=material_dab(64.,64.,&style);
    let end_batch=batch_for(&end_dab,false,true);
    let end_packet=FramePacket {dabs:std::slice::from_ref(&end_dab),dab_batches:std::slice::from_ref(&end_batch),time_seconds:0.08,..frame};

    let mut twin=renderer(&doc);
    crate::test_support::submit_settled(&mut twin,frame);
    for (step,at) in sweep.into_iter().enumerate() {
        let dab=wide_dab(at);let batch=batch_for(&dab,step==0,false);
        crate::test_support::submit_ready(&mut twin,FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),time_seconds:0.01*(step+1) as f32,..frame}).unwrap();
    }
    crate::test_support::submit_ready(&mut twin,end_packet).unwrap();
    crate::test_support::submit_settled(&mut twin,FramePacket {time_seconds:1.,..frame});
    let expected=display_pixels(&twin);

    let mut r=renderer(&doc);
    crate::test_support::submit_settled(&mut r,frame);
    let plan=r.scale_display.as_ref().unwrap().plan;
    let mut contact=None;
    for (step,at) in sweep.into_iter().enumerate() {
        let dab=wide_dab(at);let batch=batch_for(&dab,step==0,false);
        crate::test_support::submit_ready(&mut r,FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),time_seconds:0.01*(step+1) as f32,..frame}).unwrap();
        let id=r.scale_display.as_ref().unwrap().contact_id();
        if step==0 {assert!(id.is_some());contact=id;}
        assert_eq!(id,contact,"step {step} stays in one stamp contact");
    }
    crate::test_support::evict_sources(&mut r);
    let shared_tile=[4,2];
    let exclusive_tile=[13,5];
    assert!(!r.source_tiles.borrow().holds_base(base,[0,0]));
    assert!(r.source_tiles.borrow().holds_base(base,shared_tile));
    assert!(r.source_tiles.borrow().holds_base(base,exclusive_tile));
    let before_arrays=r.source_tiles.borrow().live_arrays();
    assert!(before_arrays>=2,"contact must pin photo tiles across multiple arrays: {before_arrays}");
    let shared_view=r.source_tiles.borrow().prepared_view(&photo,shared_tile).unwrap().clone();
    let shared_lease=r.source_tiles.borrow().lease(&shared_view).unwrap();
    let mut shared_reader=submission::CommandEncoder::new(&r.device,&Default::default());
    crate::scene::sources::Lease::track(vec![shared_lease],&mut shared_reader);
    let shown_before=display_pixels(&r);
    let visible_before:Vec<_>=pages::coordinates(plan.bounds,plan.level).map(|c|shows_cell(&r,c)).collect();

    r.raster_dependencies_ready(end_packet,None);
    assert!(!r.stamp.merge_pending());
    crate::test_support::complete(&r);
    crate::test_support::evict_sources(&mut r);
    assert!(!r.source_tiles.borrow().holds_base(base,exclusive_tile),"exclusive contact photo slot must be reusable before merge");
    assert!(r.source_tiles.borrow().live_arrays()<before_arrays,"fewer photo arrays must survive pressure: {} vs {before_arrays}",r.source_tiles.borrow().live_arrays());
    assert!(r.source_tiles.borrow().holds_base(base,shared_tile),"shared photo slot must survive pressure");
    let validation=r.device.push_error_scope(wgpu::ErrorFilter::Validation);
    shared_reader.submit(&r.queue);
    crate::test_support::complete(&r);
    assert!(pollster::block_on(validation.pop()).is_none(),"shared reader submission must remain valid");
    assert_eq!(display_pixels(&r),shown_before);
    r.test.discard_frame=true;
    crate::test_support::submit_ready(&mut r,FramePacket {dabs:&[],dab_batches:&[],time_seconds:0.1,..frame}).unwrap();
    assert!(!r.test.discard_frame);
    assert_eq!(display_pixels(&r),shown_before);
    assert_eq!(pages::coordinates(plan.bounds,plan.level).map(|c|shows_cell(&r,c)).collect::<Vec<_>>(),visible_before);

    crate::test_support::submit_ready(&mut r,end_packet).unwrap();
    crate::test_support::submit_settled(&mut r,FramePacket {time_seconds:1.,..frame});
    let error=max_error(&display_pixels(&r),&expected);
    assert!(error<1e-4,"finished stamp stroke must match twin renderer: {error}");
}

#[test]
fn ending_gpen_contact_keeps_its_contact_pins_while_restore_waits() {
    let extent=[4096,2048];
    let (mut doc,below)=over_a_photo(extent);
    doc.working.occurrence=Some(below);
    doc.working.target=doc.scene().source_target(below);
    let target=doc.active_target().unwrap();
    let base=doc.scene().paint_base(target).unwrap();
    let photo=base.image.storage().clone();
    let mut frame=packet(doc.scene(),extent);frame.composite_all=false;frame.view=view_at(extent,4);
    let mut r=renderer(&doc);
    crate::test_support::submit_settled(&mut r,frame);
    let plan=r.scale_display.as_ref().unwrap().plan;
    let cell=pages::bounds([1,0],plan.level,plan.extent);
    r.scale_display.as_ref().unwrap().pages.lock().unwrap().discard_source_chunks(target,plan.level as u32,cell);
    let dab0=stroke_dab(1600.,900.);
    let batch0=stroke_batch(target,&dab0,true,false);
    submit_decoded(&mut r,FramePacket {dabs:std::slice::from_ref(&dab0),dab_batches:std::slice::from_ref(&batch0),time_seconds:0.01,..frame});
    let dab1=stroke_dab(1620.,900.);
    let batch1=stroke_batch(target,&dab1,false,false);
    submit_decoded(&mut r,FramePacket {dabs:std::slice::from_ref(&dab1),dab_batches:std::slice::from_ref(&batch1),time_seconds:0.02,..frame});
    assert!(r.scale_display.as_ref().unwrap().contact_id().is_some());
    crate::test_support::evict_sources(&mut r);
    assert!(!r.source_tiles.borrow().holds_base(base,[0,0]));
    assert!(r.source_tiles.borrow().holds_base(base,[4,0]));

    let mut gated=(*photo).clone();
    gated.tiles.retain(|coordinate,_|*coordinate==[0,0]);
    let _store=crate::test_support::GatedStore::new(&layer_core::raster_storage::RetainedTiles::from_sources([&gated]),false);
    r.device.source_samples.trim_to(0);
    let end_dab=stroke_dab(64.,64.);
    let end_batch=stroke_batch(target,&end_dab,false,true);
    let end_packet=FramePacket {dabs:std::slice::from_ref(&end_dab),dab_batches:std::slice::from_ref(&end_batch),time_seconds:0.02,..frame};
    assert!(!r.raster_dependencies_ready(end_packet,None));
    crate::test_support::evict_sources(&mut r);
    assert!(r.source_tiles.borrow().holds_base(base,[4,0]),"G-Pen contact must keep its path while restore waits");
}

fn cold_paint(extent:[u32;2],raster:layer_core::raster::RasterRevision)->layer_core::Document {
    let mut doc=document_at(extent);
    let paint=paint_mut(&mut doc,0);paint.base=None;paint.raster=raster;
    doc
}
fn cold_frame(doc:&layer_core::Document,extent:[u32;2],divisor:u32)->FramePacket<'_> {
    FramePacket {composite_all:false,view:view_at(extent,divisor),blend_space:layer_core::BlendSpace::Perceptual,..packet(doc.scene(),extent)}
}

#[test]
fn a_cold_page_shows_its_own_paint_after_a_prediction_leaves_it() {
    let extent=[1024,512];
    let pages=page_coordinates(PixelRect::full(extent)).collect::<Vec<_>>();
    for divisor in [8,4,1] {
        let run=|tips:[f32;7]| {
            let doc=cold_paint(extent,crate::test_support::tiled_raster(document_at(extent).composition().color,&pages));
            let (target,frame)=(primary_target(&doc),cold_frame(&doc,extent,divisor));
            let style=crate::layer_tests::preset_style(DefaultBrushPreset::Paintbrush);
            let mut r=renderer(&doc);
            crate::test_support::submit_settled(&mut r,frame);
            crate::test_support::evict_decoded_sources(&mut r);
            let held=tips.into_iter().enumerate().map(|(step,tip)| {
                let dabs=[material_dab(120.+2.*step as f32,128.,&style),material_dab(tip,128.,&style)];
                predicted_frame(&mut r,frame,target,&style,1,&dabs,step==0,0.01*(step+1) as f32);
                crate::test_support::complete(&r);
                r.scale_display.as_ref().unwrap().contact_id()
            }).collect::<Vec<_>>();
            assert!(held[4].is_some() && held[4..].iter().all(|contact|*contact==held[4]),"one contact holds the stroke while its prediction leaves a page: {held:?}");
            display_pixels(&r)
        };
        let expected=run([132.;7]);
        for tips in [[640.,640.,640.,640.,640.,132.,132.],[132.,132.,132.,132.,640.,132.,132.]] {
            let error=max_error(&run(tips),&expected);
            assert!(error<=2f32.powi(-12),"at 1/{divisor} the page the prediction left shows the paint it had after {tips:?}: {error}");
        }
    }
}

fn held_over_stored_pages(tips:&[f32],divisor:u32,evict:bool,mut shown:impl FnMut(usize,&WgpuRasterizer)) {
    let extent=[1024,512];
    let pages=page_coordinates(PixelRect::full(extent)).collect::<Vec<_>>();
    let doc=cold_paint(extent,crate::test_support::tiled_raster(document_at(extent).composition().color,&pages));
    let (target,frame)=(primary_target(&doc),cold_frame(&doc,extent,divisor));
    let style=crate::layer_tests::preset_style(DefaultBrushPreset::Paintbrush);
    let mut r=renderer(&doc);
    crate::test_support::submit_settled(&mut r,frame);
    if evict {crate::test_support::evict_decoded_sources(&mut r);}
    for (step,tip) in tips.iter().enumerate() {
        let dabs=[material_dab(120.+2.*step as f32,128.,&style),material_dab(*tip,128.,&style)];
        predicted_frame(&mut r,frame,target,&style,1,&dabs,step==0,0.01*(step+1) as f32);
        shown(step,&r);
        crate::test_support::complete(&r);
    }
}

#[test]
fn a_contact_shows_the_pages_it_has_while_others_load() {
    for divisor in [8,4,1] {
        let run=|evict:bool| {
            let mut shown=Vec::new();
            held_over_stored_pages(&[132.,132.,132.,132.,640.,640.,640.],divisor,evict,|step,r|if step>2 {
                shown.push((r.scale_display.as_ref().unwrap().contact_id(),display_pixels(r)));
            });
            shown
        };
        let (cold,warm)=(run(true),run(false));
        let (width,page)=((1024/divisor) as usize,(PAGE_SIZE/divisor) as usize);
        let first=|pixels:&[[f32;4]]|pixels.chunks(width).take(page).flat_map(|row|&row[..page]).copied().collect::<Vec<_>>();
        assert!(max_error(&first(&warm[1].1),&first(&warm[0].1))>0.01,"the stroke changes its first page as it reaches another");
        assert!(max_error(&first(&cold[1].1),&first(&warm[1].1))<=2f32.powi(-12),"at 1/{divisor} the loaded page shows the stroke while the other page loads");
        assert!(max_error(&cold[3].1,&warm[3].1)<=2f32.powi(-12),"at 1/{divisor} the other page follows");
        assert!(cold[0].0.is_some() && cold.iter().all(|(contact,_)|*contact==cold[0].0),"at 1/{divisor} one contact holds the stroke");
    }
}

struct StoredPhoto {doc:layer_core::Document,target:SourceTarget,photo:Arc<SourceImage>,style:layer_render::DabStyle}
impl StoredPhoto {
    const EXTENT:[u32;2]=[2048,512];
    const TIPS:[f32;2]=[132.,1152.];
    fn new()->Self {
        let photo=rgba8_source(Self::EXTENT,|x,y|[(x/5) as u8,(y/3) as u8,140,255]);
        let mut doc=document_at(Self::EXTENT);
        let layer=paint_occurrence(&mut doc,"Photo",Some(photo.clone()));
        set_root_entries(&mut doc,vec![layer]);
        let target=doc.scene().source_target(layer).unwrap();
        doc.working.occurrence=Some(layer);doc.working.target=Some(target);
        Self {doc,target,photo,style:crate::layer_tests::preset_style(DefaultBrushPreset::Paintbrush)}
    }
    fn frame(&self,divisor:u32)->FramePacket<'_> {cold_frame(&self.doc,Self::EXTENT,divisor)}
    fn settled(&self,divisor:u32)->WgpuRasterizer {let mut r=renderer(&self.doc);crate::test_support::submit_settled(&mut r,self.frame(divisor));r}
    fn store(&self,coordinate:[u32;2])->crate::test_support::GatedStore {
        let mut stored=(*self.photo).clone();stored.tiles.retain(|tile,_|*tile==coordinate);
        crate::test_support::GatedStore::new(&layer_core::raster_storage::RetainedTiles::from_sources([&stored]),false)
    }
    fn stroke(&self,r:&mut WgpuRasterizer,divisor:u32,step:usize,tips:&[f32],lift:bool) {
        let dabs=tips.iter().map(|x|material_dab(x+2.*step as f32,128.,&self.style)).collect::<Vec<_>>();
        let bounds=dabs[1..].iter().fold(dabs[0].bounds(),|bounds,dab|bounds.union(dab.bounds()));
        let batch=layer_render::DabBatch {dab_count:dabs.len() as u32,stroke_start:step==0,stroke_end:lift,..crate::test_support::dab_batch(self.target,self.style.clone(),bounds)};
        let finished=layer_core::raster::RasterRevision::pending();
        crate::test_support::submit_ready(r,FramePacket {dabs:&dabs,dab_batches:std::slice::from_ref(&batch),time_seconds:0.01*(step+1) as f32,
            stamp_publication:lift.then_some((self.target,&finished)),..self.frame(divisor)}).unwrap();
        crate::test_support::complete(r);
    }
}

#[test]
fn a_page_still_loading_when_its_contact_ends_is_drawn_again() {
    let (canvas,divisor)=(StoredPhoto::new(),4);let view=canvas.frame(divisor).view;
    let [warm,cold]=[false,true].map(|cold| {
        let mut r=canvas.settled(divisor);
        let store=cold.then(|| {let store=canvas.store([4,0]);crate::test_support::evict_decoded_sources(&mut r);store});
        for step in 0..4 {canvas.stroke(&mut r,divisor,step,&StoredPhoto::TIPS[..2.min(step+1)],false);}
        assert!(r.scale_display.as_ref().unwrap().contact_id().is_some(),"a contact holds the stroke");
        canvas.stroke(&mut r,divisor,4,&StoredPhoto::TIPS[..1],true);
        if let Some(store)=&store {store.gate.release();}
        crate::test_support::finish_pending(&mut r,view).unwrap();
        display_pixels(&r)
    });
    let error=max_error(&cold,&warm);
    assert!(error<=2f32.powi(-12),"the page that arrived after its contact ended shows the stroke: {error}");
}

#[test]
fn a_lifted_stroke_shows_each_part_as_its_pages_arrive() {
    for divisor in [2,1] {
        let canvas=StoredPhoto::new();let view=canvas.frame(divisor).view;
        let mut warm=canvas.settled(divisor);let before=display_pixels(&warm);
        for step in 0..2 {canvas.stroke(&mut warm,divisor,step,&StoredPhoto::TIPS,step==1);}
        crate::test_support::finish_pending(&mut warm,view).unwrap();
        let after=display_pixels(&warm);
        let (width,page)=((StoredPhoto::EXTENT[0]/divisor) as usize,(PAGE_SIZE/divisor) as usize);
        let part=|pixels:&[[f32;4]],column:usize|pixels.chunks(width).take(page).flat_map(|row|&row[column*page..(column+1)*page]).copied().collect::<Vec<_>>();
        let mut r=canvas.settled(divisor);
        let [first,last]=[[0,0],[4,0]].map(|coordinate|canvas.store(coordinate));
        crate::test_support::evict_decoded_sources(&mut r);
        for step in 0..2 {canvas.stroke(&mut r,divisor,step,&StoredPhoto::TIPS,step==1);}
        first.gate.release();
        let shown=crate::test_support::wait_until(format!("at 1/{divisor} the part whose pages arrived shows the stroke"),|| {
            crate::test_support::pace(&mut r);
            layer_render::CanvasRenderer::poll_pending(&mut r,view).unwrap();crate::test_support::complete(&r);
            let shown=display_pixels(&r);let error=max_error(&part(&shown,0),&part(&after,0));
            if error<=2f32.powi(-12) {Ok(shown)}else {Err(error)}
        });
        assert_eq!(r.stamp.merging_target(),Some(canvas.target),"at 1/{divisor} the stroke is still finishing");
        assert_eq!(part(&shown,4),part(&before,4),"at 1/{divisor} the part still loading keeps its picture");
        last.gate.release();
        crate::test_support::finish_pending(&mut r,view).unwrap();
        assert!(max_error(&display_pixels(&r),&after)<=2f32.powi(-12),"at 1/{divisor} the whole stroke follows");
    }
}

#[test]
fn a_finishing_stroke_brought_back_by_redo_shows_in_one_piece() {
    let (canvas,divisor)=(StoredPhoto::new(),2);let view=canvas.frame(divisor).view;
    let mut r=canvas.settled(divisor);let before=display_pixels(&r);
    let [first,last]=[[0,0],[4,0]].map(|coordinate|canvas.store(coordinate));
    crate::test_support::evict_decoded_sources(&mut r);
    for step in 0..2 {canvas.stroke(&mut r,divisor,step,&StoredPhoto::TIPS,step==1);}
    let turns=|r:&mut WgpuRasterizer,count| for _ in 0..count {
        crate::test_support::pace(r);
        layer_render::CanvasRenderer::poll_pending(r,view).unwrap();crate::test_support::complete(r);
        assert_eq!(display_pixels(r),before,"the stroke waits for its last part");
        std::thread::sleep(std::time::Duration::from_millis(2));
    };
    for hidden in [Some(layer_core::StrokeId(1)),None] {
        layer_render::CanvasRenderer::set_stamp_display(&mut r,layer_render::StampDisplay {hidden});turns(&mut r,4);
    }
    first.gate.release();turns(&mut r,64);
    last.gate.release();
    crate::test_support::finish_pending(&mut r,view).unwrap();
    assert!(max_error(&display_pixels(&r),&before)>0.01,"the whole stroke follows");
}

#[test]
fn a_contact_ends_after_a_frame_it_could_not_compose_is_discarded() {
    let extent=[1024,512];
    let pages=page_coordinates(PixelRect::full(extent)).collect::<Vec<_>>();
    let doc=cold_paint(extent,crate::test_support::tiled_raster(document_at(extent).composition().color,&pages));
    let (target,frame)=(primary_target(&doc),cold_frame(&doc,extent,8));
    let style=crate::layer_tests::preset_style(DefaultBrushPreset::Paintbrush);
    let mut r=renderer(&doc);
    crate::test_support::submit_settled(&mut r,frame);
    crate::test_support::evict_decoded_sources(&mut r);
    let held=[132.,132.,132.,132.,640.,132.].into_iter().enumerate().map(|(step,tip)| {
        let dabs=[material_dab(120.+2.*step as f32,128.,&style),material_dab(tip,128.,&style)];
        r.test.discard_frame=step==4;
        predicted_frame(&mut r,frame,target,&style,1,&dabs,step==0,0.01*(step+1) as f32);
        crate::test_support::complete(&r);
        assert!(!r.test.discard_frame,"the encoder of the frame that reaches a cold page is dropped");
        r.scale_display.as_ref().unwrap().contact_id()
    }).collect::<Vec<_>>();
    assert!(held[3].is_some() && held[4]==held[3],"the contact outlives the frame it cannot compose: {held:?}");
    assert_ne!(held[5],held[3],"the pages that frame decoded are gone, so the next frame holds them anew: {held:?}");
}

#[test]
fn a_page_read_in_working_color_keeps_it_beside_a_stamped_page_of_the_same_content() {
    let extent=[512,256];
    let color=document_at(extent).composition().color;
    let tile=crate::test_support::tiled_raster(color,&[[0,0]]).try_data().unwrap().unwrap().tiles.values().next().unwrap().clone();
    let tiles=[[0,0],[1,0]].map(|coordinate|(layer_core::raster::TileKey {plane:layer_core::raster::RasterPlane::Color,coordinate},tile.clone())).into();
    let doc=cold_paint(extent,layer_core::raster::RasterRevision::backed(layer_core::raster::RasterData {tiles,watercolor:None}));
    let (target,scene)=(primary_target(&doc),doc.scene());
    let mut r=renderer(&doc);
    crate::test_support::submit_settled(&mut r,cold_frame(&doc,extent,1));
    crate::test_support::evict_decoded_sources(&mut r);
    let mut accept=|coordinate,native:bool| {
        let declared=crate::scene::sources::declare(Default::default(),crate::scene::sources::Declaration::current(None),|inputs| {
            if native {inputs.native_color(&r,scene,target,coordinate)}else {inputs.color(&r,scene,target,coordinate)}.map(drop)
        }).unwrap();
        let bytes=declared.additional_bytes(&r.source_tiles.borrow());
        declared.accept_overdraft(&mut r,bytes).unwrap()
    };
    let (mut held,exact)=(accept([0,0],true),accept([1,0],false));
    let mut encoder=crate::submission::CommandEncoder::new(&r.device,&Default::default());
    held.adopt(exact,&mut encoder).unwrap();
    encoder.submit(&r.queue);
    for coordinate in [[0,0],[1,0]] {
        let [read,_]=held.color(&r,scene,target,coordinate).unwrap();
        assert_eq!(read.unwrap().sampled().take(&mut true).view.texture().format(),wgpu::TextureFormat::Rgba32Float,"{coordinate:?}");
    }
}

fn pin_parent_budget(r: &mut WgpuRasterizer, leave_bytes: u64, ignore_display: bool) -> layer_core::MemoryOwner {
    r.publish_memory();
    let budget = r.factory.memory_budget().clone();
    budget.flush_reports();
    let dev = budget.snapshot().devices[0].device;
    let other = budget.register_owner(
        layer_core::MemoryOwnerKind::Other,
        layer_core::MemoryClass::Pinned,
        Some(dev),
    );
    let mut gpu_pin = 0u64;
    for _ in 0..8 {
        r.publish_memory();
        budget.flush_reports();
        let snap = budget.snapshot();
        let unified = snap.devices[0].unified;
        let display_reported: u64 = snap.rows[layer_core::MemoryOwnerKind::Scene as usize].iter().map(|row| row.gpu_bytes).sum();
        let samples: u64 = if unified {
            snap.rows[layer_core::MemoryOwnerKind::DecodedSamples as usize].iter().map(|row| row.ram_bytes).sum()
        } else {
            0
        };
        let extra = if ignore_display {
            display_reported.saturating_add(samples)
        } else {
            display_reported.saturating_sub(r.scene_tiers.display.used())
        };
        let non_self = snap.rows.iter().enumerate().filter(|(kind, _)| {
            *kind != layer_core::MemoryOwnerKind::RasterPool as usize && *kind != layer_core::MemoryOwnerKind::Other as usize
        });
        let gpu_other: u64 = non_self.clone().flat_map(|(_, rows)| rows.iter()).map(|row| row.gpu_bytes).sum();
        let ram_other: u64 = non_self.flat_map(|(_, rows)| rows.iter()).map(|row| row.gpu_bytes.saturating_add(row.ram_bytes)).sum();
        let gpu_room = snap.devices[0].limit_bytes.saturating_sub(gpu_other.saturating_sub(extra));
        let room = if unified {
            gpu_room.min(snap.ram_limit_bytes.saturating_sub(ram_other.saturating_sub(extra)))
        } else {
            gpu_room
        };
        let next_pin = room.saturating_sub(r.raster_tiers.raster.used()).saturating_sub(leave_bytes);
        if next_pin == gpu_pin {
            break;
        }
        gpu_pin = next_pin;
        other.report(layer_core::MemoryReport {
            gpu_bytes: gpu_pin,
            pinned_gpu_bytes: gpu_pin,
            ..Default::default()
        });
        budget.flush_reports();
        r.memory.invalidate_limits();
        r.refresh_memory_limits();
        crate::test_support::complete(r);
        r.device.retirement_handle().flush().unwrap();
    }
    other
}

fn assert_still_shown(r: &WgpuRasterizer, expected: &[[f32; 4]]) {
    assert!(r.has_presentable_frame(), "surrender wait must never blank the screen");
    assert_eq!(display_pixels(r), expected, "surrender wait must keep the last valid picture");
}

#[test]
fn surrender_saves_continued_stamp_stroke_after_hide_show_and_catches_up() {
    let extent = [4096, 2048];
    let (mut doc, below) = over_a_photo(extent);
    doc.working.occurrence = Some(below);
    doc.working.target = doc.scene().source_target(below);
    let target = doc.active_target().unwrap();
    let base = doc.scene().paint_base(target).unwrap();
    let photo = base.image.storage().clone();
    let style = crate::layer_tests::preset_style(DefaultBrushPreset::Paintbrush);
    assert!(style.is_stamp());
    let mut frame = packet(doc.scene(), extent);
    frame.composite_all = false;
    frame.view = view_at(extent, 4);
    let sweep = [[1200., 640.], [2300., 640.], [3400., 640.], [1200., 1400.], [2300., 1400.], [3400., 1400.]];
    let restart = sweep;
    let wide_dab = |[x, y]: [f32; 2]| layer_render::Dab { radii: [520.; 2], ..material_dab(x, y, &style) };
    let batch_for = |dab: &layer_render::Dab, start: bool, end: bool| layer_render::DabBatch {
        stroke_id: layer_core::StrokeId(1),
        stroke_start: start,
        stroke_end: end,
        ..dab_batch(target, style.clone(), dab.bounds())
    };
    let cont_dab = wide_dab([420., 640.]);
    let cont_batch = batch_for(&cont_dab, false, false);
    let cont_packet = FramePacket { dabs: std::slice::from_ref(&cont_dab), dab_batches: std::slice::from_ref(&cont_batch), time_seconds: 0.16, ..frame };
    let end_dab = material_dab(64., 64., &style);
    let end_batch = batch_for(&end_dab, false, true);
    let end_packet = FramePacket { dabs: std::slice::from_ref(&end_dab), dab_batches: std::slice::from_ref(&end_batch), time_seconds: 0.24, ..frame };

    let mut twin = renderer(&doc);
    crate::test_support::submit_settled(&mut twin, frame);
    for (step, at) in sweep.into_iter().enumerate() {
        let dab = wide_dab(at);
        let batch = batch_for(&dab, step == 0, false);
        crate::test_support::submit_ready(&mut twin, FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), time_seconds: 0.01 * (step + 1) as f32, ..frame }).unwrap();
    }
    twin.set_stamp_display(layer_render::StampDisplay { hidden: Some(layer_core::StrokeId(1)) });
    crate::test_support::submit_settled(&mut twin, FramePacket { time_seconds: 0.08, ..frame });
    twin.set_stamp_display(layer_render::StampDisplay::default());
    crate::test_support::submit_settled(&mut twin, FramePacket { time_seconds: 0.10, ..frame });
    for (step, at) in restart.into_iter().enumerate() {
        let dab = wide_dab(at);
        let batch = batch_for(&dab, false, false);
        crate::test_support::submit_ready(&mut twin, FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), time_seconds: 0.11 + 0.01 * step as f32, ..frame }).unwrap();
    }
    crate::test_support::submit_ready(&mut twin, cont_packet).unwrap();
    crate::test_support::submit_settled(&mut twin, FramePacket { time_seconds: 0.20, ..frame });
    let expected_live = display_pixels(&twin);
    crate::test_support::submit_ready(&mut twin, end_packet).unwrap();
    crate::test_support::submit_settled(&mut twin, FramePacket { time_seconds: 1.0, ..frame });
    let expected_final = display_pixels(&twin);

    let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts {
        host_default_bytes: Some(512 << 20),
        override_bytes: Some(512 << 20),
        ..Default::default()
    });
    let facts = layer_core::DeviceMemoryFacts { budget_bytes: Some(512 << 20), unified: true, ..Default::default() };
    let mut r = crate::memory::memory_tests::renderer_in_budget(doc.composition().color, facts, budget).unwrap();
    layer_render::CanvasRenderer::set_working_layer(&mut r, doc.working.occurrence);
    crate::test_support::submit_settled(&mut r, frame);
    for (step, at) in sweep.into_iter().enumerate() {
        let dab = wide_dab(at);
        let batch = batch_for(&dab, step == 0, false);
        crate::test_support::submit_ready(&mut r, FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), time_seconds: 0.01 * (step + 1) as f32, ..frame }).unwrap();
    }
    r.set_stamp_display(layer_render::StampDisplay { hidden: Some(layer_core::StrokeId(1)) });
    crate::test_support::submit_settled(&mut r, FramePacket { time_seconds: 0.08, ..frame });
    r.set_stamp_display(layer_render::StampDisplay::default());
    crate::test_support::submit_settled(&mut r, FramePacket { time_seconds: 0.10, ..frame });
    for (step, at) in restart.into_iter().enumerate() {
        let dab = wide_dab(at);
        let batch = batch_for(&dab, false, false);
        crate::test_support::submit_ready(&mut r, FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), time_seconds: 0.11 + 0.01 * step as f32, ..frame }).unwrap();
    }
    crate::test_support::complete(&r);
    assert!(r.scale_display.as_ref().unwrap().contact_id().is_some());

    let shared_tile = [4, 2];
    let exclusive_tile = [13, 5];
    assert!(r.source_tiles.borrow().holds_base(base, shared_tile));
    assert!(r.source_tiles.borrow().holds_base(base, exclusive_tile));
    let shared_view = r.source_tiles.borrow().prepared_view(&photo, shared_tile).unwrap().clone();
    let shared_lease = r.source_tiles.borrow().lease(&shared_view).unwrap();
    let mut shared_reader = submission::CommandEncoder::new(&r.device, &Default::default());
    crate::scene::sources::Lease::track(vec![shared_lease], &mut shared_reader);
    let shared_texture = r.source_tiles.borrow().prepared_texture(&photo, shared_tile).unwrap();
    let shared_pixels = crate::layer_tests::page_bytes(&r, &shared_texture);
    let read = r.device.create_texture(&wgpu::TextureDescriptor {
        label: None, size: shared_texture.size(), mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: shared_texture.format(), usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC, view_formats: &[],
    });
    shared_reader.copy_texture_to_texture(shared_texture.as_image_copy(), read.as_image_copy(), shared_texture.size());

    crate::stamp::tests::cap_active_pools(&mut r);
    let need = r.plan_stamp_extra_bytes(cont_packet);
    assert!(need > 0, "continued dab must require a new stamp block");
    let shown_before = display_pixels(&r);
    let _other = pin_parent_budget(&mut r, need / 4, false);
    assert!(r.source_tiles.borrow().holds_base(base, exclusive_tile), "exclusive contact slot must survive normal trim");
    assert!(r.source_tiles.borrow().holds_base(base, shared_tile), "shared contact slot must survive normal trim");

    crate::test_support::submit_ready_before(&mut r, cont_packet, |r| assert_still_shown(r, &shown_before)).expect("surrender must admit continued dab without StrokeMemory");
    assert!(r.take_refused_stroke().is_none());
    assert!(!r.source_tiles.borrow().holds_base(base, exclusive_tile), "surrender must evict exclusive contact photo slot");
    assert!(r.source_tiles.borrow().holds_base(base, shared_tile), "shared reader slot must survive surrender");
    let validation = r.device.push_error_scope(wgpu::ErrorFilter::Validation);
    shared_reader.submit(&r.queue);
    crate::test_support::complete(&r);
    assert!(pollster::block_on(validation.pop()).is_none(), "shared reader submission must remain valid");
    assert!(crate::layer_tests::page_bytes(&r, &read) == shared_pixels, "a reader encoded before the surrender reads the photo's own pixels");

    crate::test_support::submit_settled(&mut r, FramePacket { time_seconds: 0.20, ..frame });
    assert!(max_error(&display_pixels(&r), &expected_live) < 1e-4, "display must catch up once stroke growth stops without another pen event");

    crate::test_support::submit_ready(&mut r, end_packet).expect("stroke end must finish");
    crate::test_support::submit_settled(&mut r, FramePacket { time_seconds: 1.0, ..frame });
    assert!(max_error(&display_pixels(&r), &expected_final) < 1e-4, "finished pixels must match unlimited twin");
}

#[test]
fn surrendered_unfinished_cells_let_go_of_their_tiles_and_finish_later() {
    let extent = [4096, 2048];
    let (doc, below) = over_a_photo(extent);
    let photo_target = doc.scene().source_target(below).unwrap();
    let base = doc.scene().paint_base(photo_target).unwrap();
    let photo = base.image.storage().clone();
    let mut gated_inv = (*photo).clone();
    gated_inv.tiles.retain(|c, _| *c == [15, 7]);
    let held_tile = crate::test_support::GatedStore::new(&layer_core::raster_storage::RetainedTiles::from_sources([&gated_inv]), false);

    let mut frame = packet(doc.scene(), extent);
    frame.composite_all = false;
    frame.view = view_at(extent, 4);
    let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts {
        host_default_bytes: Some(512 << 20),
        override_bytes: Some(512 << 20),
        ..Default::default()
    });
    let facts = layer_core::DeviceMemoryFacts { budget_bytes: Some(512 << 20), unified: false, ..Default::default() };
    let mut r = crate::memory::memory_tests::renderer_in_budget(doc.composition().color, facts, budget).unwrap();
    layer_render::CanvasRenderer::set_working_layer(&mut r, doc.working.occurrence);
    let mut time = 0f32;
    let shown = crate::test_support::wait_until("unfinished display cells hold decoded photo tiles", || {
        time += 0.016;
        let _ = crate::test_support::submit_ready(&mut r, FramePacket { time_seconds: time, ..frame });
        crate::test_support::complete(&r);
        let pinned = r.source_tiles.borrow().pinned_bytes();
        let store = r.scene.as_ref().map_or(0, |s| s.retained_scale_bytes()[0]);
        if pinned >= 15 << 20 && store >= 8 << 20 { Ok(store) } else { Err((pinned, store)) }
    });
    let schedule = crate::schedule::Schedule::default();
    let unfinished = schedule.want(1, 1, crate::residency::Class::Visible, true, crate::schedule::Closure { bytes: 0, seats: 0, seat: 0 }, 0);
    let lease = r.scene_tiers.display.heap().lease(&Default::default());
    let image = std::sync::Arc::downgrade(&lease);
    let cache = r.scale_display.as_ref().unwrap();
    cache.sleep(cache.plan.bounds, vec![(lease, schedule.waiter(&unfinished))]);
    assert!(image.upgrade().is_some(), "an unfinished cell waits for the image");
    let (released, _) = r.surrender_display(0);
    assert!(released);
    crate::test_support::complete(&r);
    assert_eq!(r.source_tiles.borrow().pinned_bytes(), 0, "unfinished cells let go of their decoded tiles");
    assert!(r.scene.as_ref().unwrap().retained_scale_bytes()[0] < shown, "display pages are parked");
    assert!(image.upgrade().is_none(), "no cell waits for the image any more");
    held_tile.gate.release();
    crate::test_support::submit_settled(&mut r, FramePacket { time_seconds: 1.0, ..frame });

    let mut twin = renderer(&doc);
    crate::test_support::submit_settled(&mut twin, frame);
    let err = max_error(&display_pixels(&r), &display_pixels(&twin));
    assert!(err < 1e-4, "the settled picture differs from a fresh renderer by {err}");
}

#[test]
fn impossible_stroke_minimum_still_terminates_after_surrender() {
    let extent = [4096, 2048];
    let (mut doc, below) = over_a_photo(extent);
    doc.working.occurrence = Some(below);
    doc.working.target = doc.scene().source_target(below);
    let target = doc.active_target().unwrap();
    let base = doc.scene().paint_base(target).unwrap();
    let style = crate::layer_tests::preset_style(DefaultBrushPreset::Paintbrush);
    let mut frame = packet(doc.scene(), extent);
    frame.composite_all = false;
    frame.view = view_at(extent, 4);
    let sweep = [[1200., 640.], [2300., 640.], [3400., 640.], [1200., 1400.], [2300., 1400.], [3400., 1400.]];
    let wide_dab = |[x, y]: [f32; 2]| layer_render::Dab { radii: [520.; 2], ..material_dab(x, y, &style) };
    let batch_for = |dab: &layer_render::Dab, start: bool, end: bool| layer_render::DabBatch {
        stroke_id: layer_core::StrokeId(1),
        stroke_start: start,
        stroke_end: end,
        ..dab_batch(target, style.clone(), dab.bounds())
    };
    let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts {
        host_default_bytes: Some(512 << 20),
        override_bytes: Some(512 << 20),
        ..Default::default()
    });
    let facts = layer_core::DeviceMemoryFacts { budget_bytes: Some(512 << 20), unified: true, ..Default::default() };
    let mut r = crate::memory::memory_tests::renderer_in_budget(doc.composition().color, facts, budget).unwrap();
    layer_render::CanvasRenderer::set_working_layer(&mut r, doc.working.occurrence);
    crate::test_support::submit_settled(&mut r, frame);
    for (step, at) in sweep.into_iter().enumerate() {
        let dab = wide_dab(at);
        let batch = batch_for(&dab, step == 0, false);
        crate::test_support::submit_ready(&mut r, FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), time_seconds: 0.01 * (step + 1) as f32, ..frame }).unwrap();
    }
    crate::test_support::complete(&r);
    crate::stamp::tests::cap_active_pools(&mut r);
    let cont_dab = wide_dab([420., 640.]);
    let cont_batch = batch_for(&cont_dab, false, false);
    let cont_packet = FramePacket { dabs: std::slice::from_ref(&cont_dab), dab_batches: std::slice::from_ref(&cont_batch), time_seconds: 0.12, ..frame };
    let need = r.plan_stamp_extra_bytes(cont_packet);
    assert!(need > 0);
    let shown_before = display_pixels(&r);
    let _other = pin_parent_budget(&mut r, need / 4, true);

    let err = crate::test_support::submit_ready_before(&mut r, cont_packet, |r| assert_still_shown(r, &shown_before)).unwrap_err();
    assert!(matches!(err, GpuRasterError::StrokeMemory), "impossible minimum must terminate in StrokeMemory, got {err:?}");
    assert!(!r.source_tiles.borrow().holds_base(base, [13, 5]), "surrender must have released rebuildable display tiles before ending");
    assert!(r.has_presentable_frame(), "last valid picture must remain presentable after refusal");
    assert_eq!(display_pixels(&r), shown_before, "screen must still show the last valid picture");
}

#[test]
fn two_disjoint_slots_across_a_skipped_contact_picture_match_a_fresh_renderer() {
    let extent = [1024, 512];
    let doc = document_at(extent);
    let target = primary_target(&doc);
    let style = crate::layer_tests::preset_style(DefaultBrushPreset::Paintbrush);
    let dab_at = |x, y| layer_render::Dab { radii: [14.; 2], ..material_dab(x, y, &style) };
    let d0 = dab_at(32., 32.);
    let d1 = dab_at(224., 224.);
    let d2 = dab_at(32., 96.);
    let batch_for = |dab: &layer_render::Dab, start: bool| layer_render::DabBatch {
        stroke_id: layer_core::StrokeId(1),
        stroke_start: start,
        stroke_end: false,
        ..dab_batch(target, style.clone(), dab.bounds())
    };
    for divisor in [1, 4, 8] {
        let mut frame = packet(doc.scene(), extent);
        frame.composite_all = false;
        frame.view = view_at(extent, divisor);
        let [mut r, mut twin] = [renderer(&doc), renderer(&doc)];
        crate::test_support::submit_settled(&mut r, frame);
        crate::test_support::submit_settled(&mut twin, frame);

        let b0 = batch_for(&d0, true);
        let p0 = FramePacket { dabs: std::slice::from_ref(&d0), dab_batches: std::slice::from_ref(&b0), time_seconds: 0.01, ..frame };
        crate::test_support::submit_ready(&mut r, p0).unwrap();
        crate::test_support::submit_ready(&mut twin, FramePacket { composite_all: true, ..p0 }).unwrap();
        let held = r.scale_display.as_ref().unwrap().contact_id();
        assert!(held.is_some(), "at 1/{divisor} frame 0 enters contact");

        let b1 = batch_for(&d1, false);
        let p1 = FramePacket { dabs: std::slice::from_ref(&d1), dab_batches: std::slice::from_ref(&b1), commit_rasters: false, time_seconds: 0.02, ..frame };
        crate::test_support::submit_ready(&mut r, p1).unwrap();
        crate::test_support::submit_ready(&mut twin, FramePacket { commit_rasters: true, composite_all: true, ..p1 }).unwrap();

        let b2 = batch_for(&d2, false);
        let p2 = FramePacket { dabs: std::slice::from_ref(&d2), dab_batches: std::slice::from_ref(&b2), time_seconds: 0.03, ..frame };
        crate::test_support::submit_ready(&mut r, p2).unwrap();
        crate::test_support::submit_ready(&mut twin, FramePacket { composite_all: true, ..p2 }).unwrap();
        crate::test_support::complete(&r);
        crate::test_support::complete(&twin);

        assert_eq!(r.scale_display.as_ref().unwrap().contact_id(), held, "at 1/{divisor} the contact stays held");
        let err = max_error(&display_pixels(&r), &display_pixels(&twin));
        assert!(err < 1e-4, "at 1/{divisor} skipped picture slot differs from fresh twin by {err}");
        let d3 = dab_at(32., 160.);
        let b3 = layer_render::DabBatch { stroke_end: true, ..batch_for(&d3, false) };
        let p3 = FramePacket { dabs: std::slice::from_ref(&d3), dab_batches: std::slice::from_ref(&b3), time_seconds: 0.04, ..frame };
        crate::test_support::submit_ready(&mut r, p3).unwrap();
        crate::test_support::submit_ready(&mut twin, FramePacket { composite_all: true, ..p3 }).unwrap();
        crate::test_support::submit_settled(&mut r, FramePacket { time_seconds: 0.05, ..frame });
        crate::test_support::submit_settled(&mut twin, FramePacket { time_seconds: 0.05, ..frame });
        let exit_err = max_error(&display_pixels(&r), &display_pixels(&twin));
        assert!(exit_err < 1e-4, "at 1/{divisor} post-exit render differs from fresh twin by {exit_err}");
    }
}

#[test]
fn stamp_contact_trees_cover_double_block_tip_withdrawal_discard_eviction_and_resume() {
    let (canvas, divisor) = (StoredPhoto::new(), 4);
    let frame = canvas.frame(divisor);
    let target = canvas.target;
    let style = canvas.style.clone();
    let run = |cold: bool| {
        let mut r = canvas.settled(divisor);
        let gates = cold.then(|| {
            let g1 = canvas.store([2, 0]);
            let g2 = canvas.store([4, 0]);
            crate::test_support::evict_decoded_sources(&mut r);
            (g1, g2)
        });
        let send = |r: &mut WgpuRasterizer, step: usize, xs: &[f32], tip: Option<f32>, lift: bool| {
            let mut dabs: Vec<_> = xs.iter().map(|&x| material_dab(x, 128., &style)).collect();
            let mut batches = Vec::new();
            if !dabs.is_empty() {
                let bounds = dabs[1..].iter().fold(dabs[0].bounds(), |a, d| a.union(d.bounds()));
                batches.push(layer_render::DabBatch {
                    dab_count: dabs.len() as u32,
                    stroke_id: layer_core::StrokeId(1),
                    stroke_start: step == 0,
                    stroke_end: lift,
                    ..dab_batch(target, style.clone(), bounds)
                });
            }
            if let Some(tx) = tip {
                let first = dabs.len() as u32;
                let td = material_dab(tx, 128., &style);
                let bounds = td.bounds();
                dabs.push(td);
                batches.push(layer_render::DabBatch {
                    kind: layer_render::DabBatchKind::Preview,
                    first_dab: first,
                    dab_count: 1,
                    stroke_id: layer_core::StrokeId(1),
                    stroke_start: false,
                    stroke_end: false,
                    ..dab_batch(target, style.clone(), bounds)
                });
            }
            let finished = layer_core::raster::RasterRevision::pending();
            crate::test_support::submit_ready(r, FramePacket {
                dabs: &dabs,
                dab_batches: &batches,
                time_seconds: 0.01 * (step + 1) as f32,
                stamp_publication: lift.then_some((target, &finished)),
                ..frame
            }).unwrap();
            crate::test_support::complete(r);
        };
        send(&mut r, 0, &[120.], Some(140.), false);
        let held = r.scale_display.as_ref().unwrap().contact_id();
        assert!(held.is_some(), "stamp stroke enters contact");
        send(&mut r, 1, &[124., 640.], Some(144.), false);
        if let Some((g1, _)) = &gates { g1.gate.release(); }
        send(&mut r, 2, &[], Some(148.), false);
        send(&mut r, 3, &[128., 1152.], Some(640.), false);
        send(&mut r, 4, &[132.], Some(644.), false);
        send(&mut r, 5, &[136.], Some(140.), false);
        send(&mut r, 6, &[140.], None, false);
        if let Some((_, g2)) = &gates { g2.gate.release(); }
        send(&mut r, 7, &[], None, false);
        crate::test_support::submit_settled(&mut r, FramePacket { time_seconds: 0.08, ..frame });
        assert!(r.stamp.has_active(), "stroke must remain active before discard");
        let mut live_px = display_pixels(&r);
        if cold {
            let before_discard = r.stamp_overlay_signature(target).unwrap();
            let passes_before = r.metrics.command_passes;
            r.test.discard_frame = true;
            send(&mut r, 8, &[380.], Some(896.), false);
            assert!(!r.test.discard_frame);
            assert!(r.metrics.command_passes > passes_before, "discarded turn must encode passes before drop");
            let after_discard = r.stamp_overlay_signature(target).unwrap();
            assert_eq!(after_discard.committed.root(), before_discard.committed.root(), "discarded committed tree change must roll back");
            assert_eq!(after_discard.tip.root(), before_discard.tip.root(), "discarded tip tree change must roll back");
            assert!(!r.stamp.committed_pages(target, layer_core::StrokeId(1)).unwrap().contains(&[1, 0]));
            crate::test_support::evict_decoded_sources(&mut r);
            send(&mut r, 9, &[], None, false);
            crate::test_support::submit_settled(&mut r, FramePacket { time_seconds: 0.1, ..frame });
            assert!(r.stamp.has_active(), "stroke must remain active after discard and eviction");
            let after_resume = r.stamp_overlay_signature(target).unwrap();
            assert_eq!(after_resume.committed.root(), before_discard.committed.root());
            assert_eq!(after_resume.tip.root(), before_discard.tip.root());
            let resumed_px = display_pixels(&r);
            let live_diff = max_error(&resumed_px, &live_px);
            assert!(live_diff <= 2f32.powi(-12), "live display after discard and eviction differs from pre-discard picture by {live_diff}");
            live_px = resumed_px;
        }
        send(&mut r, 10, &[144.], None, true);
        crate::test_support::finish_pending(&mut r, frame.view).unwrap();
        crate::test_support::submit_settled(&mut r, FramePacket { time_seconds: 0.2, ..frame });
        let final_px = display_pixels(&r);
        crate::test_support::submit_settled(&mut r, FramePacket { view: view_at(StoredPhoto::EXTENT, 2), time_seconds: 0.25, ..frame });
        crate::test_support::submit_settled(&mut r, FramePacket { time_seconds: 0.3, ..frame });
        let rekeyed_px = display_pixels(&r);
        assert!(max_error(&final_px, &rekeyed_px) <= 2f32.powi(-12), "re-presented pixels must match exited contact");
        (live_px, final_px)
    };
    let ((warm_live, warm_final), (cold_live, cold_final)) = (run(false), run(true));
    let live_err = max_error(&cold_live, &warm_live);
    assert!(live_err <= 2f32.powi(-12), "live cold stamp display after discard differs from warm twin by {live_err}");
    let err = max_error(&cold_final, &warm_final);
    assert!(err <= 2f32.powi(-12), "double-blocked cold stamp contact differs from warm twin by {err}");
}

#[test]
fn stamp_contact_trees_match_fresh_with_opposite_phase_filter_late_exact_second_view_and_navigator() {
    let style = crate::layer_tests::preset_style(DefaultBrushPreset::Paintbrush);
    let extent = [2048, 512];
    for offset in [[3, 5], [253, 251]] {
        let mut doc = document_at(extent);
        let working = doc.working.occurrence.unwrap();
        doc.artwork.occurrences.get_mut(working).unwrap().offset = offset;
        let target = doc.active_target().unwrap();
        let mut frame = packet(doc.scene(), extent);
        frame.composite_all = false;
        frame.view = view_at(extent, 4);
        let [mut r, mut twin] = [renderer(&doc), renderer(&doc)];
        crate::test_support::submit_settled(&mut r, frame);
        crate::test_support::submit_settled(&mut twin, frame);
        for (step, (px, tx)) in [(240., Some(640.)), (260., Some(644.)), (280., Some(280.)), (300., None)].into_iter().enumerate() {
            let mut dabs = vec![material_dab(px, 240., &style)];
            let mut batches = vec![layer_render::DabBatch {
                stroke_id: layer_core::StrokeId(1),
                stroke_start: step == 0,
                stroke_end: step == 3,
                ..dab_batch(target, style.clone(), dabs[0].bounds())
            }];
            if let Some(tx) = tx {
                let td = material_dab(tx, 240., &style);
                let bounds = td.bounds();
                dabs.push(td);
                batches.push(layer_render::DabBatch {
                    kind: layer_render::DabBatchKind::Preview,
                    first_dab: 1,
                    stroke_id: layer_core::StrokeId(1),
                    stroke_start: false,
                    stroke_end: false,
                    ..dab_batch(target, style.clone(), bounds)
                });
            }
            let p = FramePacket { dabs: &dabs, dab_batches: &batches, time_seconds: 0.01 * (step + 1) as f32, ..frame };
            crate::test_support::submit_ready(&mut r, p).unwrap();
            crate::test_support::submit_ready(&mut twin, FramePacket { composite_all: true, ..p }).unwrap();
        }
        crate::test_support::submit_settled(&mut r, FramePacket { time_seconds: 0.1, ..frame });
        crate::test_support::submit_settled(&mut twin, FramePacket { time_seconds: 0.1, ..frame });
        let err = max_error(&display_pixels(&r), &display_pixels(&twin));
        assert!(err < 1e-4, "offset {offset:?}: stamp contact differs from fresh twin by {err}");
    }

    let mut doc = document_at(extent);
    let blur = effect_occurrence(&mut doc, layer_core::EffectInstance::new(crate::tests::fixture("gaussian_blur").program()), "Blur");
    insert_occurrence(&mut doc, blur, 1);
    let target = doc.active_target().unwrap();
    let view_q = view_at(extent, 4);
    let view_h = view_at(extent, 2);
    let mut frame = packet(doc.scene(), extent);
    frame.composite_all = false;
    frame.view = view_q;
    let [mut r, mut twin] = [renderer(&doc), renderer(&doc)];
    crate::test_support::submit_settled(&mut r, frame);
    crate::test_support::submit_settled(&mut twin, frame);
    for (step, (px, tx)) in [(200., Some(700.)), (220., Some(720.)), (240., Some(260.)), (260., None)].into_iter().enumerate() {
        let dabs = [material_dab(px, 240., &style), material_dab(tx.unwrap_or(px), 240., &style)];
        let count = if tx.is_some() { 2 } else { 1 };
        let mut batches = vec![layer_render::DabBatch {
            stroke_id: layer_core::StrokeId(1),
            stroke_start: step == 0,
            stroke_end: step == 3,
            ..dab_batch(target, style.clone(), dabs[0].bounds())
        }];
        if tx.is_some() {
            batches.push(layer_render::DabBatch {
                kind: layer_render::DabBatchKind::Preview,
                first_dab: 1,
                stroke_id: layer_core::StrokeId(1),
                stroke_start: false,
                stroke_end: false,
                ..dab_batch(target, style.clone(), dabs[1].bounds())
            });
        }
        let p = FramePacket { dabs: &dabs[..count], dab_batches: &batches, time_seconds: 0.06 * (step + 1) as f32, ..frame };
        crate::test_support::submit_ready(&mut r, p).unwrap();
        crate::test_support::submit_ready(&mut twin, FramePacket { composite_all: true, ..p }).unwrap();
    }
    crate::test_support::submit_settled(&mut r, FramePacket { time_seconds: 0.4, ..frame });
    crate::test_support::submit_settled(&mut twin, FramePacket { time_seconds: 0.4, ..frame });
    let err = max_error(&display_pixels(&r), &display_pixels(&twin));
    assert!(err < 1e-4, "filtered stamp contact differs from fresh twin by {err}");
    let nav_err = max_error(
        &crate::test_support::float_pixels(&r, r.navigator.cache().unwrap().texture()),
        &crate::test_support::float_pixels(&twin, twin.navigator.cache().unwrap().texture()),
    );
    assert!(nav_err < 1e-4, "filtered stamp navigator differs from fresh twin by {nav_err}");
    crate::test_support::submit_settled(&mut r, FramePacket { view: view_h, time_seconds: 0.5, ..frame });
    crate::test_support::submit_settled(&mut twin, FramePacket { view: view_h, time_seconds: 0.5, ..frame });
    let view2_err = max_error(&display_pixels(&r), &display_pixels(&twin));
    assert!(view2_err < 1e-4, "second view after stamp contact exit differs from fresh twin by {view2_err}");
}

#[test]
fn empty_multiply_clipped_start_and_first_dab_recompose_only_touched_cells() {
    use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey};

    let make_doc = |level_four: bool| -> (Document, SourceTarget, SourceTarget, [u32; 2], layer_render::ViewState) {
        let (extent, scale) = if level_four { ([8192u32, 8192], 16u32) } else { ([1024u32, 512], 1u32) };
        let mut doc = Document::new(
            layer_core::authored::PortableId::random(),
            extent[0],
            extent[1],
            layer_core::DocumentNames { paint: "EmptyMultiply".into(), paper: "Paper".into() },
        );
        let empty_handle = doc.scene().order()[0];
        doc.artwork.occurrences.get_mut(empty_handle).unwrap().blend = layer_core::LayerBlend::Multiply;
        let empty_target = doc.scene().source_target(empty_handle).unwrap();

        let pattern_handle = if level_four {
            let h = paint_occurrence(&mut doc, "Pattern", None);
            let SourceTarget::Paint(paint_id) = doc.scene().source_target(h).unwrap() else { unreachable!() };
            let desc = RasterPlane::Color.descriptor(doc.composition().color);
            let mut tiles = std::collections::BTreeMap::new();
            for coord in [[0u32, 0], [16, 0], [0, 16], [16, 16]] {
                let bytes: Vec<u8> = (0..PAGE_SIZE * PAGE_SIZE)
                    .flat_map(|i| {
                        let x = (i % PAGE_SIZE) as u8;
                        let y = (i / PAGE_SIZE) as u8;
                        [x.wrapping_add((coord[0] * 13) as u8), y.wrapping_add((coord[1] * 7) as u8), 180, 255]
                    })
                    .collect();
                let blob = TileBlob::encode(desc, &bytes).unwrap();
                tiles.insert(TileKey { plane: RasterPlane::Color, coordinate: coord }, RasterTile::backed(blob));
            }
            doc.artwork.paint.get_mut(paint_id).unwrap().raster =
                RasterRevision::backed(RasterData { tiles: tiles.into(), watercolor: None });
            h
        } else {
            let src = layer_core::color::source::rgba8_source(extent, |x, y| {
                [((x * 3) % 251) as u8, ((y * 5) % 241) as u8, 170, 255]
            });
            paint_occurrence(&mut doc, "Pattern", Some(src))
        };
        let pattern_target = doc.scene().source_target(pattern_handle).unwrap();
        let paper = *doc.scene().order().last().unwrap();
        set_root_entries(&mut doc, vec![empty_handle, pattern_handle, paper]);
        doc.working.occurrence = Some(empty_handle);
        doc.working.target = Some(empty_target);
        let view = view_at(extent, scale);
        (doc, empty_target, pattern_target, extent, view)
    };

    for level_four in [false, true] {
        for pooled in [false, true] {
            for force_fallback in [false, true] {
                let tag = format!("L{} pooled={pooled} fallback={force_fallback}", if level_four { 4 } else { 0 });
                let (doc, empty_target, pattern_target, extent, view) = make_doc(level_four);
                let mut style = if pooled {
                    let mut b = layer_core::default_brush(DefaultBrushPreset::GPen);
                    b.diameter = 2050.0;
                    b.stabilization.strength = 0.0;
                    b.taper.mode = layer_core::TaperMode::Off;
                    b.color_rgba_linear = [0.2, 0.35, 0.85, 1.0];
                    let mut s = layer_render::DabStyle::for_brush(&b, layer_core::StrokeTool::Brush);
                    s.pooled_contact = true;
                    s
                } else {
                    let mut b = layer_core::default_brush(DefaultBrushPreset::Paintbrush);
                    b.diameter = 96.0;
                    b.stabilization.strength = 0.0;
                    b.taper.mode = layer_core::TaperMode::Off;
                    b.color_rgba_linear = [0.2, 0.35, 0.85, 1.0];
                    layer_render::DabStyle::for_brush(&b, layer_core::StrokeTool::Brush)
                };
                style.blend_space = doc.composition().blend;

                let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
                let mut twin = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
                let mut frame = packet(doc.scene(), extent);
                frame.composite_all = false;
                frame.view = view;
                crate::test_support::submit_settled(&mut r, frame);
                crate::test_support::submit_settled(&mut twin, FramePacket { composite_all: true, ..frame });
                let total_cells = r.scale_display.as_ref().unwrap().shown_cells().len() as u64;
                assert!(total_cells >= 4, "{tag}: expected multi-cell view, got {total_cells}");

                let make_dab = |center: [f32; 2]| {
                    let radius = if pooled { 1025.0 } else { 48.0 };
                    let mut d = material_dab(center[0], center[1], &style);
                    d.radii = [radius, radius];
                    d.color_rgba_linear = [0.2, 0.35, 0.85, 1.0];
                    d
                };

                let clipped = make_dab(if pooled { [-4000.0, -4000.0] } else { [-2000.0, -2000.0] });
                let clip_batch = layer_render::DabBatch {
                    stroke_id: layer_core::StrokeId(1),
                    stroke_start: true,
                    stroke_end: force_fallback,
                    ..dab_batch(empty_target, style.clone(), clipped.bounds())
                };
                let clip_packet = FramePacket {
                    dabs: std::slice::from_ref(&clipped),
                    dab_batches: std::slice::from_ref(&clip_batch),
                    time_seconds: 0.01,
                    ..frame
                };
                let pattern_updates_before = r
                    .scene
                    .as_ref()
                    .and_then(|s| s.scale_sources.entries.get(&pattern_target))
                    .map_or(0, |s| s.updates);
                let before_clip = crate::test_support::PassCounts::snapshot();
                crate::test_support::submit_ready(&mut r, clip_packet).unwrap();
                crate::test_support::complete(&r);
                let clip_counts = crate::test_support::PassCounts::snapshot().delta(before_clip);
                crate::test_support::submit_ready(&mut twin, FramePacket { composite_all: true, ..clip_packet }).unwrap();
                crate::test_support::complete(&twin);

                assert_eq!(
                    clip_counts.destination_units, 0,
                    "{tag}: clipped start on empty Multiply must recompose zero cells (got {:?})",
                    clip_counts
                );
                assert_eq!(clip_counts.unit_acceptances, 0, "{tag}: clipped start must accept zero cells");
                assert!(!r.scale_display.as_ref().unwrap().contact_is_live(), "{tag}: clipped start must not enter contact");
                let clip_err = max_error(&display_pixels(&r), &display_pixels(&twin));
                assert!(clip_err < 1e-4, "{tag}: clipped start pixel mismatch {clip_err}");

                if force_fallback {
                    crate::test_support::submit_settled(&mut r, FramePacket { time_seconds: 0.02, ..frame });
                    crate::test_support::submit_settled(&mut twin, FramePacket { composite_all: true, time_seconds: 0.02, ..frame });
                }

                let visible_center = match (level_four, pooled) {
                    (false, false) => [128.0, 128.0],
                    (false, true) => [-900.0, 128.0],
                    (true, false) => [512.0, 512.0],
                    (true, true) => [1800.0, 1800.0],
                };
                let hit = make_dab(visible_center);
                let stroke_id = if force_fallback { layer_core::StrokeId(2) } else { layer_core::StrokeId(1) };
                let hit_batch = layer_render::DabBatch {
                    stroke_id,
                    stroke_start: force_fallback || r.stamp_active_stroke(empty_target).is_none(),
                    stroke_end: force_fallback,
                    ..dab_batch(empty_target, style.clone(), hit.bounds())
                };
                let hit_packet = FramePacket {
                    dabs: std::slice::from_ref(&hit),
                    dab_batches: std::slice::from_ref(&hit_batch),
                    time_seconds: 0.03,
                    ..frame
                };
                let before_hit = crate::test_support::PassCounts::snapshot();
                crate::test_support::submit_ready(&mut r, hit_packet).unwrap();
                crate::test_support::complete(&r);
                let hit_counts = crate::test_support::PassCounts::snapshot().delta(before_hit);
                crate::test_support::submit_ready(&mut twin, FramePacket { composite_all: true, ..hit_packet }).unwrap();
                crate::test_support::complete(&twin);

                let contact_live = r.scale_display.as_ref().unwrap().contact_is_live();
                let expected_max = if level_four || !pooled { 1 } else { total_cells - 1 };
                assert!(
                    hit_counts.destination_units > 0 && hit_counts.destination_units <= expected_max,
                    "{tag}: first visible dab must recompose only touched cells (recomposed={}, max={}, total={}, contact_live={}, unit_accepts={})",
                    hit_counts.destination_units,
                    expected_max,
                    total_cells,
                    contact_live,
                    hit_counts.unit_acceptances
                );
                assert_eq!(contact_live, !force_fallback, "{tag}: contact admission mismatch (force_fallback={force_fallback})");
                let pattern_updates_after = r
                    .scene
                    .as_ref()
                    .and_then(|s| s.scale_sources.entries.get(&pattern_target))
                    .map_or(0, |s| s.updates);
                assert_eq!(
                    pattern_updates_after, pattern_updates_before,
                    "{tag}: settled pattern layer must not re-reduce on empty Multiply start"
                );
                let hit_err = max_error(&display_pixels(&r), &display_pixels(&twin));
                assert!(hit_err < 1e-4, "{tag}: first visible dab pixel mismatch {hit_err}");
            }
        }
    }
}

#[test]
fn contact_growth_reduces_stale_region_of_held_non_target_source_page() {
    use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey};

    let tile_bytes = |rgba: [u8; 4]| -> Vec<u8> {
        (0..PAGE_SIZE * PAGE_SIZE).flat_map(|_| rgba).collect()
    };
    let max_error = |a: &[[f32; 4]], b: &[[f32; 4]]| {
        assert_eq!(a.len(), b.len());
        a.iter().zip(b).flat_map(|(p, q)| (0..4).map(move |c| (p[c] - q[c]).abs())).fold(0.0f32, f32::max)
    };

    let extent = [1024, 512];
    let mut doc = document_at(extent);
    let top_handle = paint_occurrence(&mut doc, "Top", None);
    doc.artwork.occurrences.get_mut(top_handle).unwrap().blend = layer_core::LayerBlend::Multiply;
    let top_target = doc.scene().source_target(top_handle).unwrap();
    let lower_handle = paint_occurrence(&mut doc, "Lower", None);
    doc.artwork.occurrences.get_mut(lower_handle).unwrap().offset = [256, 0];
    let SourceTarget::Paint(lower_paint_id) = doc.scene().source_target(lower_handle).unwrap() else { unreachable!() };
    let desc = RasterPlane::Color.descriptor(doc.composition().color);
    let left_tile = RasterTile::backed(TileBlob::encode(desc, &tile_bytes([40, 80, 200, 255])).unwrap());
    let right_old = RasterTile::backed(TileBlob::encode(desc, &tile_bytes([40, 180, 80, 255])).unwrap());
    let mut tiles = std::collections::BTreeMap::new();
    tiles.insert(TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, left_tile.clone());
    tiles.insert(TileKey { plane: RasterPlane::Color, coordinate: [1, 0] }, right_old);
    doc.artwork.paint.get_mut(lower_paint_id).unwrap().raster =
        RasterRevision::backed(RasterData { tiles: tiles.into(), watercolor: None });
    let lower_target = doc.scene().source_target(lower_handle).unwrap();
    let paper = *doc.scene().order().last().unwrap();
    set_root_entries(&mut doc, vec![top_handle, lower_handle, paper]);
    doc.working.occurrence = Some(top_handle);
    doc.working.target = Some(top_target);

    let mut b = layer_core::default_brush(DefaultBrushPreset::Paintbrush);
    b.diameter = 96.0;
    b.stabilization.strength = 0.0;
    b.taper.mode = layer_core::TaperMode::Off;
    b.color_rgba_linear = [0.2, 0.35, 0.85, 1.0];
    let mut style = layer_render::DabStyle::for_brush(&b, layer_core::StrokeTool::Brush);
    style.blend_space = doc.composition().blend;
    let make_dab = |center: [f32; 2]| {
        let mut d = material_dab(center[0], center[1], &style);
        d.radii = [48.0, 48.0];
        d.color_rgba_linear = [0.2, 0.35, 0.85, 1.0];
        d
    };

    let view_l1 = view_at(extent, 2);
    let view_l0 = view_at(extent, 1);
    fn make_frame(doc: &layer_core::Document, extent: [u32; 2], view: layer_render::ViewState) -> FramePacket<'_> {
        let mut f = packet(doc.scene(), extent);
        f.composite_all = false;
        f.view = view;
        f
    }
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    crate::test_support::submit_settled(&mut r, make_frame(&doc, extent, view_l1));
    assert_eq!(r.scale_display.as_ref().unwrap().plan.level, 1);

    let right_new = RasterTile::backed(TileBlob::encode(desc, &tile_bytes([220, 40, 30, 255])).unwrap());
    let mut edited_tiles = std::collections::BTreeMap::new();
    edited_tiles.insert(TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, left_tile);
    edited_tiles.insert(TileKey { plane: RasterPlane::Color, coordinate: [1, 0] }, right_new);
    doc.artwork.paint.get_mut(lower_paint_id).unwrap().raster =
        RasterRevision::backed(RasterData { tiles: edited_tiles.into(), watercolor: None });
    crate::test_support::submit_settled(&mut r, make_frame(&doc, extent, view_l0));
    assert_eq!(r.scale_display.as_ref().unwrap().plan.level, 0);

    let edited_l1 = make_frame(&doc, extent, view_l1);
    let mut fresh = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    crate::test_support::submit_settled(&mut fresh, FramePacket { composite_all: true, ..edited_l1 });

    let updates_before_stroke = r.scene.as_ref().unwrap().scale_sources.entries[&lower_target].updates;

    let dab1 = make_dab([320.0, 128.0]);
    let batch1 = layer_render::DabBatch {
        stroke_id: layer_core::StrokeId(1),
        stroke_start: true,
        stroke_end: false,
        ..dab_batch(top_target, style.clone(), dab1.bounds())
    };
    let pkt1 = FramePacket {
        dabs: std::slice::from_ref(&dab1),
        dab_batches: std::slice::from_ref(&batch1),
        time_seconds: 0.01,
        ..edited_l1
    };
    crate::test_support::submit_ready(&mut r, pkt1).unwrap();
    crate::test_support::complete(&r);
    assert_eq!(r.scale_display.as_ref().unwrap().plan.level, 1);
    assert!(r.scale_display.as_ref().unwrap().contact_is_live(), "dab 1 in left cell must start a live contact holding Lower's L1 page");

    let dab2 = make_dab([640.0, 128.0]);
    let batch2 = layer_render::DabBatch {
        stroke_id: layer_core::StrokeId(1),
        stroke_start: false,
        stroke_end: false,
        ..dab_batch(top_target, style.clone(), dab2.bounds())
    };
    let pkt2 = FramePacket {
        dabs: std::slice::from_ref(&dab2),
        dab_batches: std::slice::from_ref(&batch2),
        time_seconds: 0.02,
        ..edited_l1
    };
    crate::test_support::submit_ready(&mut r, pkt2).unwrap();
    crate::test_support::complete(&r);
    for step in 0..8u32 {
        let right_composed = r.metrics.frame_composited_pages.contains(&(1, [1, 0]));
        if right_composed { break; }
        crate::test_support::settle_decodes(&mut r);
        let hold_batch = layer_render::DabBatch {
            stroke_id: layer_core::StrokeId(1),
            stroke_start: false,
            stroke_end: false,
            dab_count: 0,
            ..dab_batch(top_target, style.clone(), layer_core::Rect::EMPTY)
        };
        crate::test_support::submit_ready(&mut r, FramePacket {
            dabs: &[],
            dab_batches: std::slice::from_ref(&hold_batch),
            time_seconds: 0.03 + 0.01 * step as f32,
            ..edited_l1
        }).unwrap();
        crate::test_support::complete(&r);
    }

    crate::test_support::submit_ready(&mut fresh, FramePacket { composite_all: true, ..pkt1 }).unwrap();
    crate::test_support::complete(&fresh);
    crate::test_support::submit_ready(&mut fresh, FramePacket { composite_all: true, ..pkt2 }).unwrap();
    crate::test_support::complete(&fresh);

    let updates_after_grow = r.scene.as_ref().unwrap().scale_sources.entries[&lower_target].updates;
    assert!(updates_after_grow > updates_before_stroke, "growing contact into right cell must reduce stale right tile of held L1 page");
    let r_pixels = display_pixels(&r);
    let fresh_pixels = display_pixels(&fresh);
    let width = 512usize;
    let right_cell_r: Vec<[f32; 4]> = r_pixels.chunks_exact(width).flat_map(|row| row[256..].iter().copied()).collect();
    let right_cell_fresh: Vec<[f32; 4]> = fresh_pixels.chunks_exact(width).flat_map(|row| row[256..].iter().copied()).collect();
    let err = max_error(&right_cell_r, &right_cell_fresh);
    assert!(err < 1e-4, "right cell composed during contact growth must reflect edited red tile, not stale green tile (err={err})");
}

#[test]
fn contact_reads_same_paint_repacked_lower_layer_without_reducing_it() {
    use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey};

    let tile_bytes = |rgba: [u8; 4]| -> Vec<u8> {
        (0..PAGE_SIZE * PAGE_SIZE).flat_map(|_| rgba).collect()
    };
    let max_error = |a: &[[f32; 4]], b: &[[f32; 4]]| {
        assert_eq!(a.len(), b.len());
        a.iter().zip(b).flat_map(|(p, q)| (0..4).map(move |c| (p[c] - q[c]).abs())).fold(0.0f32, f32::max)
    };
    fn make_frame(doc: &layer_core::Document, extent: [u32; 2], view: layer_render::ViewState) -> FramePacket<'_> {
        let mut f = packet(doc.scene(), extent);
        f.composite_all = false;
        f.view = view;
        f
    }
    let lower_updates = |r: &WgpuRasterizer, target: SourceTarget| {
        r.scene.as_ref().unwrap().scale_sources.entries[&target].updates
    };
    let make_doc = |level_four: bool, normal_split: bool| {
        let (extent, scale, level) = if level_four { ([8192u32, 8192], 16u32, 4i32) } else { ([1024u32, 512], 2u32, 1i32) };
        let mut doc = Document::new(
            layer_core::authored::PortableId::random(),
            extent[0],
            extent[1],
            layer_core::DocumentNames { paint: "Top".into(), paper: "Paper".into() },
        );
        let top_handle = doc.scene().order()[0];
        if !normal_split {
            doc.artwork.occurrences.get_mut(top_handle).unwrap().blend = layer_core::LayerBlend::Multiply;
        }
        let top_target = doc.scene().source_target(top_handle).unwrap();
        let lower_handle = paint_occurrence(&mut doc, "Lower", None);
        let SourceTarget::Paint(lower_paint_id) = doc.scene().source_target(lower_handle).unwrap() else { unreachable!() };
        let desc = RasterPlane::Color.descriptor(doc.composition().color);
        let initial_tile = RasterTile::backed(TileBlob::encode(desc, &tile_bytes([60, 80, 100, 255])).unwrap());
        let mut tiles = std::collections::BTreeMap::new();
        tiles.insert(TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, initial_tile.clone());
        doc.artwork.paint.get_mut(lower_paint_id).unwrap().raster =
            RasterRevision::backed(RasterData { tiles: tiles.into(), watercolor: None });
        let lower_target = doc.scene().source_target(lower_handle).unwrap();
        let paper = *doc.scene().order().last().unwrap();
        set_root_entries(&mut doc, vec![top_handle, lower_handle, paper]);
        doc.working.occurrence = Some(top_handle);
        doc.working.target = Some(top_target);
        let mut b = layer_core::default_brush(DefaultBrushPreset::Paintbrush);
        b.diameter = 96.0;
        b.stabilization.strength = 0.0;
        b.taper.mode = layer_core::TaperMode::Off;
        b.color_rgba_linear = [0.2, 0.35, 0.85, 1.0];
        let mut style = layer_render::DabStyle::for_brush(&b, layer_core::StrokeTool::Brush);
        style.blend_space = doc.composition().blend;
        let view = view_at(extent, scale);
        (doc, top_target, lower_paint_id, lower_target, desc, initial_tile, style, extent, view, level)
    };

    for level_four in [false, true] {
        for normal_split in [false, true] {
            for resolved in [false, true] {
                let (mut doc, top_target, lower_paint_id, lower_target, desc, initial_tile, style, extent, view, level) =
                    make_doc(level_four, normal_split);
                let tag = format!("L{level} normal_split={normal_split} resolved={resolved}");
                let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
                crate::test_support::submit_settled(&mut r, make_frame(&doc, extent, view));
                let cell0 = {
                    let cache = r.scale_display.as_ref().unwrap();
                    assert_eq!(cache.plan.level, level, "{tag}");
                    assert!(cache.graph.parts.is_none(), "{tag}: no cached lower half before stroke");
                    pages::bounds([0, 0], cache.plan.level, cache.plan.extent).intersect(cache.plan.bounds)
                };

                let (canonical, comparison) = RasterTile::pending_from_live(desc, initial_tile.content_version());
                if resolved {
                    comparison.resolve(true).unwrap();
                }
                let mut repacked_tiles = std::collections::BTreeMap::new();
                repacked_tiles.insert(TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, canonical.clone());
                doc.artwork.paint.get_mut(lower_paint_id).unwrap().raster =
                    RasterRevision::backed(RasterData { tiles: repacked_tiles.into(), watercolor: None });

                let updates_before = lower_updates(&r, lower_target);
                crate::test_support::count_source_preparations();

                let mut dab1 = material_dab(128.0, 128.0, &style);
                dab1.radii = [48.0, 48.0];
                dab1.color_rgba_linear = [0.2, 0.35, 0.85, 1.0];
                let batch1 = layer_render::DabBatch {
                    stroke_id: layer_core::StrokeId(1),
                    stroke_start: true,
                    stroke_end: false,
                    ..dab_batch(top_target, style.clone(), dab1.bounds())
                };
                let repacked_frame = make_frame(&doc, extent, view);
                let dab1_pkt = FramePacket {
                    dabs: std::slice::from_ref(&dab1),
                    dab_batches: std::slice::from_ref(&batch1),
                    time_seconds: 0.01,
                    ..repacked_frame
                };
                crate::test_support::submit_ready(&mut r, dab1_pkt).unwrap();
                crate::test_support::complete(&r);

                {
                    let cache = r.scale_display.as_ref().unwrap();
                    assert!(cache.contact_is_live(), "{tag}: first dab must start a live contact");
                    assert!(
                        r.metrics.frame_composited_pages.contains(&(level, [0, 0])),
                        "{tag}: first dab must compose cell 0 immediately using the same-paint lower page"
                    );
                    assert_eq!(
                        crate::test_support::source_preparations(),
                        [0, 0],
                        "{tag}: same-paint repacked lower layer must require zero source preparations during contact"
                    );
                    assert_eq!(
                        lower_updates(&r, lower_target),
                        updates_before,
                        "{tag}: lower layer must not re-reduce during contact"
                    );
                    if normal_split {
                        assert!(cache.graph.parts.is_some(), "{tag}: Normal target must activate split graph");
                        assert!(cache.pivot_missing(cell0), "{tag}: contact must not cache lower half from borrowed Display source");
                    }
                }
                let contact_pixels = display_pixels(&r);

                let lift_batch = layer_render::DabBatch {
                    stroke_id: layer_core::StrokeId(1),
                    stroke_start: false,
                    stroke_end: true,
                    dab_count: 0,
                    ..dab_batch(top_target, style.clone(), layer_core::Rect::EMPTY)
                };
                let lift_pkt = FramePacket {
                    dabs: &[],
                    dab_batches: std::slice::from_ref(&lift_batch),
                    time_seconds: 0.02,
                    ..repacked_frame
                };
                crate::test_support::submit_ready(&mut r, lift_pkt)
                    .unwrap_or_else(|e| panic!("{tag}: contact end must not fail: {e}"));
                crate::test_support::complete(&r);

                {
                    let cache = r.scale_display.as_ref().unwrap();
                    assert!(!cache.contact_is_live(), "{tag}: contact must end on stroke_end");
                    assert!(cache.displays(cell0), "{tag}: cell 0 must remain current after contact ends");
                    assert!(!cache.keyless(cell0), "{tag}: cell 0 must keep its record after contact ends");
                    assert!(cache.shows_reduced(cell0), "{tag}: cell 0 must stay exact=false after reading borrowed Display page");
                    assert_eq!(cache.stale_demand(&r), None, "{tag}: cell 0 must not enter stale_demand");
                }

                let packed_blob = TileBlob::encode(desc, &tile_bytes([61, 80, 100, 255])).unwrap();
                canonical.publish(Ok(packed_blob)).unwrap();

                let idle = FramePacket { dabs: &[], dab_batches: &[], time_seconds: 0.03, ..repacked_frame };
                crate::test_support::submit_ready(&mut r, idle)
                    .unwrap_or_else(|e| panic!("{tag}: first strict redraw after contact must succeed: {e}"));
                crate::test_support::complete(&r);
                crate::test_support::submit_settled(&mut r, idle);

                {
                    let cache = r.scale_display.as_ref().unwrap();
                    assert!(cache.ready_at(pages::Accuracy::Exact), "{tag}: settled cells must reach Exact");
                    assert!(lower_updates(&r, lower_target) > updates_before, "{tag}: settling must re-reduce lower layer");
                }

                let mut fresh = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
                crate::test_support::submit_settled(&mut fresh, FramePacket { composite_all: true, ..repacked_frame });
                crate::test_support::submit_ready(&mut fresh, FramePacket { composite_all: true, ..dab1_pkt }).unwrap();
                crate::test_support::complete(&fresh);
                let fresh_pixels = display_pixels(&fresh);

                let contact_err = max_error(&contact_pixels, &fresh_pixels);
                assert!(contact_err < 1.0 / 255.0, "{tag}: contact pixels must stay within 1/255 of fresh (err={contact_err})");
                let settled_err = max_error(&display_pixels(&r), &fresh_pixels);
                assert!(settled_err < 1e-4, "{tag}: settled pixels must match fresh renderer (err={settled_err})");
            }
        }
    }

    for level_four in [false, true] {
        let (mut doc, top_target, lower_paint_id, lower_target, desc, _, style, extent, view, level) =
            make_doc(level_four, false);
        let tag = format!("negative L{level}");
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        crate::test_support::submit_settled(&mut r, make_frame(&doc, extent, view));

        let red_tile = RasterTile::backed(TileBlob::encode(desc, &tile_bytes([220, 40, 20, 255])).unwrap());
        let mut edited_tiles = std::collections::BTreeMap::new();
        edited_tiles.insert(TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, red_tile);
        doc.artwork.paint.get_mut(lower_paint_id).unwrap().raster =
            RasterRevision::backed(RasterData { tiles: edited_tiles.into(), watercolor: None });

        let edited_frame = make_frame(&doc, extent, view);
        let mut dab1 = material_dab(128.0, 128.0, &style);
        dab1.radii = [48.0, 48.0];
        dab1.color_rgba_linear = [0.2, 0.35, 0.85, 1.0];
        let batch1 = layer_render::DabBatch {
            stroke_id: layer_core::StrokeId(1),
            stroke_start: true,
            stroke_end: false,
            ..dab_batch(top_target, style.clone(), dab1.bounds())
        };
        let dab1_pkt = FramePacket {
            dabs: std::slice::from_ref(&dab1),
            dab_batches: std::slice::from_ref(&batch1),
            time_seconds: 0.01,
            ..edited_frame
        };

        let updates_before = lower_updates(&r, lower_target);
        crate::test_support::count_source_preparations();
        crate::test_support::submit_ready(&mut r, dab1_pkt).unwrap();
        crate::test_support::complete(&r);

        let mut composed = false;
        for step in 0..8u32 {
            let reduced = lower_updates(&r, lower_target) > updates_before;
            if r.metrics.frame_composited_pages.contains(&(level, [0, 0])) {
                assert!(reduced, "{tag}: dab must not compose cell 0 before genuinely new lower paint reduces");
                composed = true;
                break;
            }
            crate::test_support::settle_decodes(&mut r);
            let hold_batch = layer_render::DabBatch {
                stroke_id: layer_core::StrokeId(1),
                stroke_start: false,
                stroke_end: false,
                dab_count: 0,
                ..dab_batch(top_target, style.clone(), layer_core::Rect::EMPTY)
            };
            crate::test_support::submit_ready(&mut r, FramePacket {
                dabs: &[],
                dab_batches: std::slice::from_ref(&hold_batch),
                time_seconds: 0.02 + 0.01 * step as f32,
                ..edited_frame
            }).unwrap();
            crate::test_support::complete(&r);
        }
        assert!(composed, "{tag}: dab must compose once genuinely new lower paint finishes reducing");
        assert!(crate::test_support::source_preparations()[0] > 0, "{tag}: genuinely new lower paint must trigger source preparation");

        let mut fresh = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        crate::test_support::submit_settled(&mut fresh, FramePacket { composite_all: true, ..edited_frame });
        crate::test_support::submit_ready(&mut fresh, FramePacket { composite_all: true, ..dab1_pkt }).unwrap();
        crate::test_support::complete(&fresh);
        let err = max_error(&display_pixels(&r), &display_pixels(&fresh));
        assert!(err < 1e-4, "{tag}: dab over genuinely new lower paint must match fresh renderer (err={err})");
    }
}

#[test]
fn empty_cells_skip_empty_paint_sources_and_track_first_paint_and_undo() {
    use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey};
    use layer_core::{Edit, Editor};

    let extent = [2048u32, 512];
    let view = view_at(extent, 2);
    let color_tile = |color: layer_core::color::DocumentColor, rgba: [u8; 4]| {
        let bytes: Vec<u8> = (0..PAGE_SIZE * PAGE_SIZE).flat_map(|_| rgba).collect();
        RasterTile::backed(TileBlob::encode(RasterPlane::Color.descriptor(color), &bytes).unwrap())
    };
    fn make_frame(doc: &Document, extent: [u32; 2], view: layer_render::ViewState) -> FramePacket<'_> {
        FramePacket {
            composite_all: false,
            view,
            ..packet(doc.scene(), extent)
        }
    }
    let lower_requests = |r: &WgpuRasterizer, doc: &Document, cell: PixelRect, target: SourceTarget| {
        let scene = r.scene.as_ref().unwrap();
        let cache = r.scale_display.as_ref().unwrap();
        cache.region_sources(scene, r, make_frame(doc, extent, view), cell, true)
            .into_iter()
            .filter(|(id, _)| *id == target)
            .count()
    };

    let mut doc = Document::new(
        layer_core::authored::PortableId::random(),
        extent[0],
        extent[1],
        layer_core::DocumentNames { paint: "Top".into(), paper: "Paper".into() },
    );
    let top_handle = doc.scene().order()[0];
    doc.artwork.occurrences.get_mut(top_handle).unwrap().blend = layer_core::LayerBlend::Multiply;
    let top_target = doc.scene().source_target(top_handle).unwrap();
    let lower_handle = paint_occurrence(&mut doc, "Lower", None);
    let lower_target = doc.scene().source_target(lower_handle).unwrap();
    let SourceTarget::Paint(lower_paint_id) = lower_target else { unreachable!() };
    let color = doc.composition().color;
    let left_tile = color_tile(color, [180, 60, 40, 255]);
    let initial_raster = RasterRevision::backed(RasterData {
        tiles: std::collections::BTreeMap::from([(TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, left_tile.clone())]).into(),
        watercolor: None,
    });
    doc.artwork.paint.get_mut(lower_paint_id).unwrap().raster = initial_raster;
    let paper = *doc.scene().order().last().unwrap();
    set_root_entries(&mut doc, vec![top_handle, lower_handle, paper]);
    doc.working.occurrence = Some(top_handle);
    doc.working.target = Some(top_target);

    let mut editor = Editor::new(doc);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    crate::test_support::submit_settled(&mut r, make_frame(editor.document(), extent, view));

    let right_cell = {
        let cache = r.scale_display.as_ref().unwrap();
        assert_eq!(cache.plan.level, 1);
        pages::bounds([3, 0], cache.plan.level, cache.plan.extent).intersect(cache.plan.bounds)
    };
    assert_eq!(lower_requests(&r, editor.document(), right_cell, lower_target), 0, "empty right cell must not request lower paint layer");

    let mut b = layer_core::default_brush(DefaultBrushPreset::Paintbrush);
    b.diameter = 96.0;
    b.stabilization.strength = 0.0;
    b.taper.mode = layer_core::TaperMode::Off;
    b.color_rgba_linear = [0.2, 0.35, 0.85, 1.0];
    let mut style = layer_render::DabStyle::for_brush(&b, layer_core::StrokeTool::Brush);
    style.blend_space = editor.document().composition().blend;

    let mut dab = material_dab(1792.0, 128.0, &style);
    dab.radii = [48.0, 48.0];
    dab.color_rgba_linear = [0.2, 0.35, 0.85, 1.0];
    let batch = layer_render::DabBatch {
        stroke_id: layer_core::StrokeId(1),
        stroke_start: true,
        stroke_end: false,
        ..dab_batch(top_target, style.clone(), dab.bounds())
    };
    let updates_before = r.scene.as_ref().unwrap().scale_sources.entries[&lower_target].updates;
    crate::test_support::count_source_preparations();
    let stroke_pkt = FramePacket {
        dabs: std::slice::from_ref(&dab),
        dab_batches: std::slice::from_ref(&batch),
        time_seconds: 0.01,
        ..make_frame(editor.document(), extent, view)
    };
    crate::test_support::submit_ready(&mut r, stroke_pkt).unwrap();
    crate::test_support::complete(&r);

    assert_eq!(
        r.scene.as_ref().unwrap().scale_sources.entries[&lower_target].updates,
        updates_before,
        "stroke on right must not reduce empty lower paint layer"
    );
    assert_eq!(
        lower_requests(&r, editor.document(), right_cell, lower_target),
        0,
        "empty right cell must keep zero requests for lower layer during stroke"
    );
    let mut fresh_stroke = WgpuRasterizer::new_native_headless(color).unwrap();
    crate::test_support::submit_settled(&mut fresh_stroke, FramePacket { composite_all: true, ..make_frame(editor.document(), extent, view) });
    crate::test_support::submit_ready(&mut fresh_stroke, FramePacket { composite_all: true, ..stroke_pkt }).unwrap();
    crate::test_support::complete(&fresh_stroke);
    let stroke_err = max_error(&display_pixels(&r), &display_pixels(&fresh_stroke));
    assert!(stroke_err < 1e-4, "right stroke without empty source page must match full redraw (err={stroke_err})");

    let lift = layer_render::DabBatch {
        stroke_id: layer_core::StrokeId(1),
        stroke_start: false,
        stroke_end: true,
        dab_count: 0,
        ..dab_batch(top_target, style, layer_core::Rect::EMPTY)
    };
    crate::test_support::submit_ready(&mut r, FramePacket { dabs: &[], dab_batches: std::slice::from_ref(&lift), time_seconds: 0.02, ..make_frame(editor.document(), extent, view) }).unwrap();
    crate::test_support::submit_ready(&mut r, FramePacket { reset_layers: true, time_seconds: 0.03, ..make_frame(editor.document(), extent, view) }).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { time_seconds: 0.04, ..make_frame(editor.document(), extent, view) });
    let before_first_paint = display_pixels(&r);

    let right_tile = color_tile(color, [30, 190, 90, 255]);
    let with_right_paint = RasterRevision::backed(RasterData {
        tiles: std::collections::BTreeMap::from([
            (TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, left_tile),
            (TileKey { plane: RasterPlane::Color, coordinate: [7, 0] }, right_tile),
        ]).into(),
        watercolor: None,
    });
    editor.perform(Edit::SetRaster { target: lower_target, revision: with_right_paint }).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { time_seconds: 0.05, ..make_frame(editor.document(), extent, view) });
    assert_eq!(lower_requests(&r, editor.document(), right_cell, lower_target), 1, "first paint in previously empty right cell must request lower layer");
    let painted_pixels = display_pixels(&r);
    assert!(max_error(&painted_pixels, &before_first_paint) > 0.05, "first paint in previously empty cell must appear");
    let mut fresh_painted = WgpuRasterizer::new_native_headless(color).unwrap();
    crate::test_support::submit_settled(&mut fresh_painted, FramePacket { composite_all: true, ..make_frame(editor.document(), extent, view) });
    let painted_err = max_error(&painted_pixels, &display_pixels(&fresh_painted));
    assert!(painted_err < 1e-4, "first paint must match full redraw (err={painted_err})");

    assert!(editor.undo().unwrap());
    crate::test_support::submit_settled(&mut r, FramePacket { time_seconds: 0.06, ..make_frame(editor.document(), extent, view) });
    assert_eq!(lower_requests(&r, editor.document(), right_cell, lower_target), 0, "undo back to empty must drop lower layer requests again");
    let undone_pixels = display_pixels(&r);
    let undo_err = max_error(&undone_pixels, &before_first_paint);
    assert!(undo_err < 1e-4, "undo must restore empty cell pixels (err={undo_err})");
    let mut fresh_undone = WgpuRasterizer::new_native_headless(color).unwrap();
    crate::test_support::submit_settled(&mut fresh_undone, FramePacket { composite_all: true, ..make_frame(editor.document(), extent, view) });
    let fresh_undo_err = max_error(&undone_pixels, &display_pixels(&fresh_undone));
    assert!(fresh_undo_err < 1e-4, "undo must match full redraw (err={fresh_undo_err})");
}

#[test]
fn empty_cells_keep_blur_watercolor_neighbors_and_survive_live_takeover() {
    use layer_core::color::{DocumentColor, RgbSpace, SampleDepth};
    use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, RasterWatercolor, TileBlob, TileKey};
    use layer_engine::{CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind, ViewTransform, input_queue};
    use layer_render::CanvasRenderer;
    use std::time::{Duration, Instant};

    let extent = [2048u32, 512];
    let view = view_at(extent, 2);
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let color_tile = |rgba: [u8; 4]| {
        let bytes: Vec<u8> = (0..PAGE_SIZE * PAGE_SIZE).flat_map(|_| rgba).collect();
        RasterTile::backed(TileBlob::encode(RasterPlane::Color.descriptor(color), &bytes).unwrap())
    };
    let wetness_tile = |value: u8| {
        RasterTile::backed(TileBlob::encode(RasterPlane::WatercolorWetness.descriptor(color), &vec![value; (PAGE_SIZE * PAGE_SIZE) as usize]).unwrap())
    };
    let cell_pixels = |pixels: &[[f32; 4]], cell_col: usize| -> Vec<[f32; 4]> {
        let width = (extent[0] / 2) as usize;
        let span = 256usize;
        pixels.chunks_exact(width).flat_map(|row| row[cell_col * span..(cell_col + 1) * span].iter().copied()).collect()
    };

    {
        let mut doc = document_at(extent);
        let paint_handle = paint_occurrence(&mut doc, "Paint", None);
        let paint_target = doc.scene().source_target(paint_handle).unwrap();
        let SourceTarget::Paint(paint_id) = paint_target else { unreachable!() };
        doc.artwork.paint.get_mut(paint_id).unwrap().raster = RasterRevision::backed(RasterData {
            tiles: std::collections::BTreeMap::from([(TileKey { plane: RasterPlane::Color, coordinate: [1, 0] }, color_tile([220, 40, 30, 255]))]).into(),
            watercolor: None,
        });
        let mut blur_instance = layer_core::EffectInstance::new(crate::tests::fixture("gaussian_blur").program());
        let mut program = (*blur_instance.program).clone();
        program.resolution = layer_core::EffectResolution::Display;
        blur_instance.program = Arc::new(program);
        let blur = effect_occurrence(&mut doc, blur_instance, "Blur");
        set_effect_value(&mut doc, blur, "sigma", layer_core::EffectValue::Number(16.0));
        set_root_entries(&mut doc, vec![blur, paint_handle]);

        let frame = FramePacket { composite_all: false, view, ..packet(doc.scene(), extent) };
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        crate::test_support::submit_settled(&mut r, frame);
        let mut fresh = WgpuRasterizer::new_native_headless(color).unwrap();
        crate::test_support::submit_settled(&mut fresh, FramePacket { composite_all: true, ..frame });

        let cache = r.scale_display.as_ref().unwrap();
        let scene = r.scene.as_ref().unwrap();
        let cell1 = pages::bounds([1, 0], cache.plan.level, cache.plan.extent).intersect(cache.plan.bounds);
        let cell3 = pages::bounds([3, 0], cache.plan.level, cache.plan.extent).intersect(cache.plan.bounds);
        assert!(cache.region_sources(scene, &r, frame, cell1, false).iter().any(|(id, _)| *id == paint_target), "blur neighbor cell must request paint layer");
        assert!(!cache.region_sources(scene, &r, frame, cell3, false).iter().any(|(id, _)| *id == paint_target), "far cell beyond blur radius must not request paint layer");
        let actual = display_pixels(&r);
        let expected = display_pixels(&fresh);
        let cell1_actual = cell_pixels(&actual, 1);
        assert!(cell1_actual.iter().any(|p| p[3] > 0.02), "blur must bleed paint into adjacent empty cell");
        let err = max_error(&actual, &expected);
        assert!(err < 1e-4, "blurred neighbor cell must match full redraw (err={err})");
    }

    {
        let mut doc = document_at(extent);
        let paint_handle = paint_occurrence(&mut doc, "Watercolor", None);
        let paint_target = doc.scene().source_target(paint_handle).unwrap();
        let SourceTarget::Paint(paint_id) = paint_target else { unreachable!() };
        doc.artwork.paint.get_mut(paint_id).unwrap().raster = RasterRevision::backed(RasterData {
            tiles: std::collections::BTreeMap::from([
                (TileKey { plane: RasterPlane::Color, coordinate: [1, 0] }, color_tile([200, 60, 40, 220])),
                (TileKey { plane: RasterPlane::WatercolorWetness, coordinate: [1, 0] }, wetness_tile(200)),
            ]).into(),
            watercolor: Some(RasterWatercolor { wet_edge: 0.9, burnt_edge: 0.6, edge_width: 12.0 }),
        });
        set_root_entries(&mut doc, vec![paint_handle]);

        let frame = FramePacket { composite_all: false, view, ..packet(doc.scene(), extent) };
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        crate::test_support::submit_settled(&mut r, frame);
        let mut fresh = WgpuRasterizer::new_native_headless(color).unwrap();
        crate::test_support::submit_settled(&mut fresh, FramePacket { composite_all: true, ..frame });

        let cache = r.scale_display.as_ref().unwrap();
        let scene = r.scene.as_ref().unwrap();
        let cell1 = pages::bounds([1, 0], cache.plan.level, cache.plan.extent).intersect(cache.plan.bounds);
        let cell3 = pages::bounds([3, 0], cache.plan.level, cache.plan.extent).intersect(cache.plan.bounds);
        assert!(cache.region_sources(scene, &r, frame, cell1, true).iter().any(|(id, _)| *id == paint_target), "watercolor neighbor cell must request paint layer");
        assert!(!cache.region_sources(scene, &r, frame, cell3, true).iter().any(|(id, _)| *id == paint_target), "far cell beyond watercolor radius must not request paint layer");
        let actual = display_pixels(&r);
        let expected = display_pixels(&fresh);
        let cell1_actual = cell_pixels(&actual, 1);
        assert!(cell1_actual.iter().any(|p| p[3] > 0.01), "watercolor outer edge must bleed into adjacent empty cell");
        let err = max_error(&actual, &expected);
        assert!(err < 1e-4, "watercolor neighbor cell must match full redraw (err={err})");
    }

    {
        let takeover_extent = [3072u32, 512];
        let zoom = 0.5f32;
        let engine_view = layer_render::ViewState {
            width_px: takeover_extent[0] / 2,
            height_px: takeover_extent[1] / 2,
            document_to_surface: [zoom, 0.0, 0.0, zoom, 0.0, 0.0],
        };
        let inv = ViewTransform { revision: 0, surface_to_document: [2.0, 0.0, 0.0, 2.0, 0.0, 0.0] };
        let mut artwork = layer_core::authored::Artwork::new(takeover_extent).unwrap();
        let (layer1, tid1) = crate::test_support::add_paint(&mut artwork, "paint 1", takeover_extent);
        let (layer2, tid2) = crate::test_support::add_paint(&mut artwork, "paint 2", takeover_extent);
        artwork.occurrences.get_mut(layer2).unwrap().blend = layer_core::LayerBlend::Multiply;
        let SourceTarget::Paint(p1) = tid1 else { unreachable!() };
        artwork.paint.get_mut(p1).unwrap().raster = RasterRevision::backed(RasterData {
            tiles: std::collections::BTreeMap::from([(TileKey { plane: RasterPlane::Color, coordinate: [11, 1] }, color_tile([40, 180, 70, 255]))]).into(),
            watercolor: None,
        });
        let mut doc = Document::from_artwork(artwork).unwrap();
        doc.working.occurrence = Some(layer1);
        doc.working.target = Some(tid1);

        let (mut input, consumer) = input_queue(256);
        let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts { host_default_bytes: Some(2 << 30), override_bytes: Some(2 << 30), ..Default::default() });
        let facts = layer_core::DeviceMemoryFacts { budget_bytes: Some(2 << 30), unified: true, ..Default::default() };
        let r = crate::memory::memory_tests::renderer_in_budget(color, facts, budget).unwrap();
        let mut engine = CanvasEngine::new(r, doc, consumer, engine_view, inv).unwrap();
        engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();

        let step = |engine: &mut CanvasEngine<WgpuRasterizer>, ts: &mut u64| {
            engine.backend_mut().poll_startup().unwrap();
            engine.backend_mut().wait_idle().unwrap();
            engine.render_frame_at(*ts).unwrap();
            let _ = engine.poll_stamp_publication().unwrap();
            engine.backend_mut().wait_idle().unwrap();
            *ts += 10_000_000;
        };
        let settle = |engine: &mut CanvasEngine<WgpuRasterizer>, ts: &mut u64| {
            let deadline = Instant::now() + Duration::from_secs(30);
            loop {
                step(engine, ts);
                if engine.backend().artwork_frame.is_some()
                    && !engine.has_active_stroke()
                    && !engine.has_pending_input()
                    && !engine.has_pending_document_edits()
                    && !engine.raster_backing_pending()
                    && !engine.backend().has_pending_submission()
                    && !engine.backend().stamp.merge_pending()
                    && engine.backend().next_frame() == layer_render::FrameDemand::Wait
                {
                    return;
                }
                assert!(Instant::now() < deadline, "did not settle: {:?}", engine.backend().outstanding_terms());
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let push_point = |input: &mut layer_engine::InputProducer<PenEvent>, seq: &mut u64, ts: &mut u64, phase: PenPhase, doc_x: f32, doc_y: f32| {
            input.push(PenEvent {
                device_id: 1,
                sequence: *seq,
                timestamp_ns: *ts,
                view_revision: 0,
                phase,
                tool: ToolKind::Pen,
                surface_position: layer_core::Point { x: doc_x * zoom, y: doc_y * zoom },
                pressure: if phase == PenPhase::Up { 0.0 } else { 1.0 },
                tilt_radians: [0.0; 2],
                twist_radians: 0.0,
                distance: 0.0,
                flags: SampleFlags::PRIMARY,
            }).unwrap();
            *seq += 1;
            *ts += 10_000_000;
        };
        let brush_with = |rgba: [f32; 4]| {
            let mut b = layer_core::default_brush(DefaultBrushPreset::Paintbrush);
            b.diameter = 64.0;
            b.grain = None;
            b.stabilization.strength = 0.0;
            b.taper.mode = layer_core::TaperMode::Off;
            b.color_rgba_linear = rgba;
            b
        };

        let (mut seq, mut ts) = (1u64, 10_000_000u64);
        engine.set_brush(brush_with([0.9, 0.15, 0.1, 1.0])).unwrap();
        settle(&mut engine, &mut ts);
        let rev0 = engine.document().target_raster(tid1).unwrap().clone();

        push_point(&mut input, &mut seq, &mut ts, PenPhase::Down, 128.0, 128.0);
        push_point(&mut input, &mut seq, &mut ts, PenPhase::Move, 224.0, 128.0);
        let deadline = Instant::now() + Duration::from_secs(15);
        while engine.has_pending_input()
            || engine.backend().stamp_active_stroke(tid1).is_none()
            || engine.backend().stamp_overlay_signature(tid1).is_none_or(|s| s.committed.root() == crate::raster::contents::empty_tree().root())
        {
            assert!(Instant::now() < deadline, "stroke 1 did not draw");
            step(&mut engine, &mut ts);
        }
        let stroke1_id = engine.backend().stamp_active_stroke(tid1).unwrap();

        let hold = engine.backend().prioritize_raster_presentation();
        push_point(&mut input, &mut seq, &mut ts, PenPhase::Up, 224.0, 128.0);
        while engine.has_pending_input() || engine.backend().stamp.merge_pending() { step(&mut engine, &mut ts); }
        let pub_rev1 = engine.backend().raster.as_ref().unwrap().targets[&tid1].revision.clone();
        assert_ne!(pub_rev1.identity(), rev0.identity());
        assert!(!pub_rev1.host_backed());

        engine.set_active_layer(layer2).unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            step(&mut engine, &mut ts);
            if engine.backend().scale_display.as_ref().is_some_and(|d| {
                let cells = d.shown_cells();
                !cells.is_empty() && cells.into_iter().all(|(_, exact)| exact == Some(true))
            }) {
                break;
            }
            assert!(Instant::now() < deadline, "layer switch did not settle");
        }

        let rev_before = engine.document().scene().revision();
        engine.set_brush(brush_with([0.1, 0.2, 0.95, 1.0])).unwrap();
        push_point(&mut input, &mut seq, &mut ts, PenPhase::Down, 128.0, 128.0);
        push_point(&mut input, &mut seq, &mut ts, PenPhase::Move, 180.0, 128.0);
        let deadline = Instant::now() + Duration::from_secs(15);
        while engine.has_pending_input()
            || !engine.backend().stamp_active_stroke(tid2).is_some_and(|id| id != stroke1_id)
            || engine.backend().stamp_overlay_signature(tid2).is_none_or(|s| s.committed.root() == crate::raster::contents::empty_tree().root())
            || engine.backend().scale_display.as_ref().and_then(|d| d.contact_id()).is_none()
        {
            assert!(Instant::now() < deadline, "stroke 2 did not enter contact over stroke 1");
            step(&mut engine, &mut ts);
        }
        let cid = engine.backend().scale_display.as_ref().unwrap().contact_id().unwrap();
        assert_eq!(engine.document().scene().revision(), rev_before);

        drop(hold);
        let deadline = Instant::now() + Duration::from_secs(15);
        while !pub_rev1.host_backed() {
            assert!(Instant::now() < deadline, "stroke 1 did not finish backing");
            std::thread::sleep(Duration::from_millis(1));
        }
        let _ = engine.poll_stamp_publication().unwrap();
        assert_eq!(engine.document().scene().revision(), rev_before + 1, "stroke 1 must reach layer 1 while stroke 2 runs");

        push_point(&mut input, &mut seq, &mut ts, PenPhase::Move, 224.0, 128.0);
        while engine.has_pending_input() { step(&mut engine, &mut ts); }
        assert_eq!(engine.backend().scale_display.as_ref().unwrap().contact_id(), Some(cid), "stroke 2 contact must survive takeover over same area");

        let layer1_updates_before_empty = engine.backend().scene.as_ref().unwrap().scale_sources.entries[&tid1].updates;
        push_point(&mut input, &mut seq, &mut ts, PenPhase::Move, 1200.0, 128.0);
        while engine.has_pending_input() { step(&mut engine, &mut ts); }
        assert_eq!(engine.backend().scale_display.as_ref().unwrap().contact_id(), Some(cid), "stroke 2 contact must stay alive when growing into empty cell");
        assert_eq!(
            engine.backend().scene.as_ref().unwrap().scale_sources.entries[&tid1].updates,
            layer1_updates_before_empty,
            "growing stroke 2 into empty cell after takeover must not reduce layer 1"
        );

        push_point(&mut input, &mut seq, &mut ts, PenPhase::Up, 1200.0, 128.0);
        settle(&mut engine, &mut ts);
        assert_eq!(engine.document().working.target, Some(tid2));

        let mut fresh = WgpuRasterizer::new_native_headless(color).unwrap();
        let fresh_pkt = FramePacket { composite_all: false, blend_space: engine.document().composition().blend, view: engine_view, ..packet(engine.document().scene(), takeover_extent) };
        crate::test_support::submit_settled(&mut fresh, fresh_pkt);
        let actual = display_pixels(engine.backend());
        let expected = display_pixels(&fresh);
        let err = max_error(&actual, &expected);
        assert!(err < 3e-3, "settled picture after takeover over same area must match fresh renderer (err={err})");
    }
}

#[test]
fn declare_reductions_groups_by_page_with_same_inputs_and_decisions_across_clipped_shifted_and_wet_pages() {
    use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, RasterWatercolor, TileBlob, TileKey};
    let extent = [1200u32, 700u32];
    let level = 2u32;
    let color = layer_core::color::DocumentColor::default();

    let make_color_tile = |rgba: [u8; 4]| {
        let mut bytes = Vec::with_capacity((PAGE_SIZE * PAGE_SIZE * 4) as usize);
        for _ in 0..(PAGE_SIZE * PAGE_SIZE) { bytes.extend_from_slice(&rgba); }
        RasterTile::backed(TileBlob::encode(RasterPlane::Color.descriptor(color), &bytes).unwrap())
    };
    let make_wet_tile = |v: u8| {
        RasterTile::backed(TileBlob::encode(RasterPlane::WatercolorWetness.descriptor(color), &vec![v; (PAGE_SIZE * PAGE_SIZE) as usize]).unwrap())
    };

    let ungrouped = |scene: &mut Scene, r: &mut WgpuRasterizer, pkt: FramePacket<'_>, frame: &Arc<SignatureFrame>, target: SourceTarget, level: u32, tiles: &BTreeSet<[u32; 2]>, encoder: &mut submission::CommandEncoder| {
        let handle = pkt.scene.source_owner(target).unwrap();
        let source = &scene.scale_sources.entries[&target];
        let valid = PixelRect::full(source.valid_extent(level));
        let pages: Vec<_> = tiles
            .iter()
            .filter(|tile| !page_rect(**tile).intersect(valid).is_empty())
            .map(|tile| (source.key(r, target, level, tile.map(|v| v >> level)).plan(), *tile))
            .collect();
        let wet = frame.watercolor(target);
        let placements = scene.source_placements(pkt, scene::Output::Display).unwrap();
        scene.declare(r, placements, crate::scene::sources::Declaration::scene(frame.clone(), Some(encoder.submission())), |scene, r, accepted| {
            let output = scene.reserve(r)?;
            let output = scene.pool[output].view.clone();
            for (plan, tile) in &pages {
                scene.reduce_color_pages(r, pkt, handle, *plan, &output, &[*tile], None, [0; 2], &BTreeMap::new(), None, accepted)?;
            }
            if wet { accepted.declare_watercolor_stencils(r, pkt.scene, target)?; }
            Ok(())
        }).unwrap()
    };

    for (case, offset, wet_case) in [
        ("unshifted clipped", [0i64, 0], false),
        ("shifted clipped", [3i64, 5], false),
        ("watercolor clipped", [0i64, 0], true),
    ] {
        let mut doc = document_at(extent);
        let working = doc.working.occurrence.unwrap();
        doc.artwork.occurrences.get_mut(working).unwrap().offset = offset;
        let target = doc.active_target().unwrap();
        let SourceTarget::Paint(paint_id) = target else { unreachable!() };
        let mut tiles_map = BTreeMap::new();
        for ty in 0..3u32 {
            for tx in 0..5u32 {
                tiles_map.insert(TileKey { plane: RasterPlane::Color, coordinate: [tx, ty] }, make_color_tile([200, 90, 40, 255]));
                if wet_case {
                    tiles_map.insert(TileKey { plane: RasterPlane::WatercolorWetness, coordinate: [tx, ty] }, make_wet_tile(180));
                }
            }
        }
        doc.artwork.paint.get_mut(paint_id).unwrap().raster = RasterRevision::backed(RasterData {
            tiles: tiles_map.into(),
            watercolor: wet_case.then_some(RasterWatercolor { wet_edge: 0.9, burnt_edge: 0.5, edge_width: 8.0 }),
        });

        let view = view_at(extent, 1 << level);
        let base_pkt = FramePacket { composite_all: false, view, ..packet(doc.scene(), extent) };
        let mut r = renderer(&doc);
        crate::test_support::submit_settled(&mut r, base_pkt);

        let style = crate::layer_tests::preset_style(DefaultBrushPreset::GPen);
        let dab_a = layer_render::Dab { radii: [60.; 2], ..stroke_dab(128., 128.) };
        let dab_b = layer_render::Dab { radii: [60.; 2], ..stroke_dab(384., 128.) };
        let dabs = [dab_a, dab_b];
        let persistent = layer_render::DabBatch {
            kind: layer_render::DabBatchKind::Persistent,
            stroke_id: layer_core::StrokeId(1),
            first_dab: 0,
            dab_count: 1,
            stroke_start: true,
            stroke_end: false,
            ..crate::test_support::dab_batch(target, style.clone(), dab_a.bounds())
        };
        let preview = layer_render::DabBatch {
            kind: layer_render::DabBatchKind::Preview,
            stroke_id: layer_core::StrokeId(1),
            first_dab: 1,
            dab_count: 1,
            stroke_start: false,
            stroke_end: false,
            ..crate::test_support::dab_batch(target, style, dab_b.bounds())
        };
        let batches = [persistent, preview];
        let stroke_pkt = FramePacket { dabs: &dabs, dab_batches: &batches, time_seconds: 0.02, ..base_pkt };
        crate::test_support::submit_ready(&mut r, stroke_pkt).unwrap();
        assert!(r.scale_display.as_ref().unwrap().contact_id().is_some(), "{case}: expected active contact");

        let frame = SignatureFrame::prepare_from(&r, stroke_pkt, None).unwrap();
        assert_eq!(frame.watercolor(target), wet_case, "{case}: watercolor flag mismatch");
        let mut scene = r.scene.take().unwrap();
        if offset != [0, 0] {
            assert_ne!(scene.scale_sources.entries[&target].phase, [0, 0], "{case}: expected non-zero phase");
        }

        let stroke_tiles: BTreeSet<[u32; 2]> = [[0, 0], [1, 0], [5, 0], [0, 3]].into_iter().collect();
        let refill_tiles: BTreeSet<[u32; 2]> = [[2, 0], [3, 0], [0, 1], [3, 2], [5, 3]].into_iter().collect();
        let combined_page0: BTreeSet<[u32; 2]> = stroke_tiles.union(&refill_tiles).copied().collect();
        let two_pages: BTreeSet<[u32; 2]> = combined_page0.iter().copied().chain([[4, 0], [4, 1], [4, 2]]).collect();

        for (label, set, expected_calls) in [
            ("stroke tiles", &stroke_tiles, 1u64),
            ("refill tiles", &refill_tiles, 1u64),
            ("both kinds on clipped page 0", &combined_page0, 1u64),
            ("two clipped pages", &two_pages, 2u64),
        ] {
            let mut enc_a = submission::CommandEncoder::new(&r.device, &Default::default());
            let before = crate::test_support::PassCounts::snapshot();
            let actual = Cache::declare_reductions(&mut scene, &mut r, stroke_pkt, &frame, target, level, set, &mut enc_a).unwrap();
            let calls = crate::test_support::PassCounts::snapshot().delta(before).color_page_reductions;

            let mut enc_b = submission::CommandEncoder::new(&r.device, &Default::default());
            let expected = ungrouped(&mut scene, &mut r, stroke_pkt, &frame, target, level, set, &mut enc_b);

            assert!(actual.decision_count() > 0, "{case} / {label}: expected non-empty decisions");
            assert!(actual.same_declaration(&expected), "{case} / {label}: grouped inputs or decisions differ from per-tile reference");
            assert_eq!(calls, expected_calls, "{case} / {label}: expected 1 reduce_color_pages call per reduction page");
        }
        r.scene = Some(scene);
    }
}
