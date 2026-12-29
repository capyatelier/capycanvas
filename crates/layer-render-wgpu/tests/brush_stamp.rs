#![allow(unused_must_use)]
mod support;
use layer_core::*;
use layer_core::authored::{PaintHandle,SourceTarget};
use layer_render::{BrushStampRequest,CanvasRenderer,DabBatch,DabBatchKind,DabStyle,FramePacket,HostImage,PixelFormat,ViewState};
use layer_render_wgpu::WgpuRasterizer;
use std::{sync::Arc,time::{Duration,Instant}};

const SIZE:[u32;2]=[192;2];
fn packet(doc:&Document,extent:[u32;2])->FramePacket<'_> {
    FramePacket {commit_rasters:true,restore_rasters:&[],stamp_publication:None,time_seconds:0.,
        view:ViewState {width_px:extent[0],height_px:extent[1],document_to_surface:[1.,0.,0.,1.,0.,0.]},
        document_extent:extent,scene:doc.scene(),selection_overlays:None,inspect_mask:None,
        dabs:&[],dab_batches:&[],reset_layers:false,composite_all:true,blend_space:BlendSpace::Perceptual}
}
fn tap(brush:&BrushSnapshot)->Vec<layer_render::Dab> {
    let stroke=Stroke::new(StrokeId(1),SourceTarget::Paint(PaintHandle::from_index(1)),StrokeTool::Brush,brush.clone(),vec![StrokePoint {
        position:Point {x:96.,y:96.},pressure:1.,tilt:[std::f32::consts::FRAC_PI_4,0.],twist:0.,elapsed_micros:0,
    }]).unwrap();
    let mut dabs=Vec::new();layer_engine::DabGenerator::generate(&stroke,color::RgbSpace::Srgb,&mut dabs);dabs
}
fn preview(r:&mut WgpuRasterizer,id:u64,request:&BrushStampRequest)->Vec<u8> {
    let deadline=Instant::now()+Duration::from_secs(15);
    while !r.request_brush_stamp(id,request).unwrap() {
        assert!(Instant::now()<deadline,"stamp{id}: pipeline readiness");std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!r.request_brush_stamp(id+10_000,request).unwrap(),"only one stamp may be in flight");
    loop {
        if let Some(image)=r.take_brush_stamp() {
            let [width,height]=request.size;
            let image=image.unwrap();assert_eq!((image.request_id,image.width,image.height,image.stride),(id,width,height,width));
            assert_eq!(image.bytes.len(),(width*height) as usize);assert!(r.take_brush_stamp().is_none());return image.bytes;
        }
        assert!(Instant::now()<deadline,"stamp{id}: asynchronous completion");std::thread::sleep(Duration::from_millis(1));
    }
}
fn reference(r:&mut WgpuRasterizer,doc:&Document,extent:[u32;2],id:u64,style:DabStyle,dabs:&[layer_render::Dab])->Vec<u8> {
    let batch = DabBatch {
        preview_end: None,
        stroke_id: StrokeId(id),
        target: doc.working.target.unwrap(),
        kind: DabBatchKind::Persistent,
        stroke_start:true,stroke_end:true,held_preview:false,first_dab:0,dab_count:dabs.len() as u32,first_stroke_dab:0,style,damage:Rect::from_extent(extent)};
    support::submit_settled(r,FramePacket {reset_layers:true,dabs,dab_batches:std::slice::from_ref(&batch),..packet(doc,extent)});
    r.readback_srgb_rgba8().unwrap()
}
fn check(r:&mut WgpuRasterizer,doc:&Document,id:u64,name:&str,request:BrushStampRequest,style:DabStyle,dabs:&[layer_render::Dab]) {
    let before=reference(r,doc,SIZE,id,style,dabs);
    let stamp=preview(r,id,&request);
    let after=r.readback_srgb_rgba8().unwrap();assert_eq!(after,before,"{name}: preview must not change live artwork");
    let maximum=stamp.iter().zip(before.as_chunks::<4>().0.iter()).map(|(a,p)|a.abs_diff(p[3])).max().unwrap();
    if let Ok(path)=std::env::var("LAYER_TEST_ARTIFACTS") {
        let path=std::path::Path::new(&path);std::fs::create_dir_all(path).unwrap();
        let file=std::fs::File::create(path.join(format!("{name}.png"))).unwrap();let mut encoder=png::Encoder::new(file,192,192);
        encoder.set_color(png::ColorType::Grayscale);encoder.set_depth(png::BitDepth::Eight);encoder.write_header().unwrap().write_image_data(&stamp).unwrap();
        let alpha:Vec<u8>=before.as_chunks::<4>().0.iter().map(|p|p[3]).collect();
        let file=std::fs::File::create(path.join(format!("{name}.reference.png"))).unwrap();let mut encoder=png::Encoder::new(file,192,192);
        encoder.set_color(png::ColorType::Grayscale);encoder.set_depth(png::BitDepth::Eight);encoder.write_header().unwrap().write_image_data(&alpha).unwrap();
    }
    println!("{name}: max_alpha_error={maximum} nonzero={}",stamp.iter().filter(|a|**a>0).count());
    assert!(maximum<=2,"{name}: preview versus completed production tap differs by{maximum}U8");
}
#[test]
fn asynchronous_brush_stamp_matches_completed_production_taps_and_preserves_artwork() {
    let mut doc=support::named_document(&["Ink"],SIZE,BlendSpace::Perceptual);
    let paper=support::named_occurrence(&doc,"Paper");doc.artwork.occurrences.get_mut(paper).unwrap().visible=false;
    let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).expect("hardware GPU required");
    let bounds=Rect::from_extent(SIZE);let mut id=0;
    for preset in [DefaultBrushPreset::Pencil,DefaultBrushPreset::PointyPencil,DefaultBrushPreset::ShadingPencil,
        DefaultBrushPreset::Charcoal,DefaultBrushPreset::Chalk,DefaultBrushPreset::PastelBlock,DefaultBrushPreset::Crayon] {
        for strength in [0.,0.25,1.] {for hardness in [0.,0.5,1.] {
            let mut brush=default_brush(preset);brush.diameter=64.;brush.flow=strength;brush.opacity=0.7;
            brush.color_rgba_linear=[0.,0.,0.,1.];brush.contact.as_mut().unwrap().dry.as_mut().unwrap().loading=hardness;
            let dabs=tap(&brush);let style=DabStyle::for_brush(&brush,StrokeTool::Brush);id+=1;
            check(&mut r,&doc,id,&format!("{preset:?}-s{strength}-h{hardness}"),BrushStampRequest {style:style.clone(),dabs:dabs.clone(),bounds,shape_strength:None,size:SIZE,colored_ground:None, pad: false},style,&dabs);
        }}
    }
    for preset in [DefaultBrushPreset::Pencil,DefaultBrushPreset::PointyPencil] {
        let mut brush=default_brush(preset);brush.flow=1.;brush.opacity=0.7;brush.color_rgba_linear=[0.,0.,0.,1.];
        brush.contact.as_mut().unwrap().dry.as_mut().unwrap().loading=1.;
        let dabs=tap(&brush);let style=DabStyle::for_brush(&brush,StrokeTool::Brush);id+=1;
        check(&mut r,&doc,id,&format!("{preset:?}-default-small"),BrushStampRequest {style:style.clone(),dabs:dabs.clone(),bounds,shape_strength:None,size:SIZE,colored_ground:None, pad: false},style,&dabs);
    }
    for preset in [DefaultBrushPreset::GPen,DefaultBrushPreset::Paintbrush] {
        for strength in [0.25,1.] {
            let mut brush=default_brush(preset);brush.diameter=80.;brush.flow=strength;brush.opacity=0.6;
            brush.color_rgba_linear=[0.,0.,0.,1.];let dabs=tap(&brush);let style=DabStyle::for_brush(&brush,StrokeTool::Brush);id+=1;
            check(&mut r,&doc,id,&format!("{preset:?}-s{strength}"),BrushStampRequest {style:style.clone(),dabs:dabs.clone(),bounds,shape_strength:None,size:SIZE,colored_ground:None, pad: false},style,&dabs);
        }
    }
    let mut brush=default_brush(DefaultBrushPreset::GPen);brush.diameter=80.;brush.hardness=0.35;brush.mappings=Arc::from([]);
    brush.grain=None;brush.contact=None;brush.color_rgba_linear=[0.,0.,0.,1.];brush.opacity=1.;
    let mask=AssetId::from("test:stamp-hole");let bytes:Vec<u8>=(0..64).flat_map(|y|(0..64).map(move|x|if (24..40).contains(&x)&&(24..40).contains(&y) {0}else{255})).collect();
    r.prepare_asset(&mask,HostImage {width:64,height:64,stride:64,format:PixelFormat::R8Unorm,bytes:&bytes}).unwrap();
    brush.tip=BrushTip::Mask(mask);brush.flow=0.4;let dabs=tap(&brush);let style=DabStyle::for_brush(&brush,StrokeTool::Brush);id+=1;
    check(&mut r,&doc,id,"mask-hole",BrushStampRequest {style:style.clone(),dabs:dabs.clone(),bounds,shape_strength:None,size:SIZE,colored_ground:None, pad: false},style.clone(),&dabs);
    let hole=preview(&mut r,id+1,&BrushStampRequest {style:style.clone(),dabs:dabs.clone(),bounds,shape_strength:None,size:SIZE,colored_ground:None, pad: false});id+=1;
    assert_eq!(hole[96*192+96],0);assert!(hole.iter().any(|a|*a>0));
    let wide=Rect {min:Point {x:-96.,y:0.},max:Point {x:288.,y:192.}};
    let wide=preview(&mut r,id+1,&BrushStampRequest {style,dabs,bounds:wide,shape_strength:None,size:[384,192],colored_ground:None, pad: false});id+=1;
    assert!(wide.chunks(384).zip(hole.chunks(192)).all(|(row,square)|row[96..288].iter().zip(square).all(|(a,b)|a.abs_diff(*b)<=1)),
        "a wide stamp keeps a square stamp's pixel density");
    brush.tip=BrushTip::AnalyticEllipse;brush.flow=1.;let shape_contacts=tap(&brush);
    for execution in [BrushExecution::Dry,BrushExecution::Smudge,BrushExecution::Liquify] {for strength in [0.,0.25,1.] {
        let mut source=brush.clone();source.flow=strength;let dabs=tap(&source);let style=DabStyle::for_brush(&source,StrokeTool::Brush);
        let mut shape_style=DabStyle::for_brush(&brush,StrokeTool::Eraser);shape_style.execution=execution;id+=1;
        check(&mut r,&doc,id,&format!("shape-{execution:?}-s{strength}"),BrushStampRequest {style:shape_style,dabs:shape_contacts.clone(),bounds,shape_strength:Some(strength),size:SIZE,colored_ground:None, pad: false},style,&dabs);
    }}
    let style=DabStyle::for_brush(&brush,StrokeTool::Brush);let empty=preview(&mut r,id+1,&BrushStampRequest {style,dabs:Vec::new(),bounds,shape_strength:None,size:SIZE,colored_ground:None, pad: false});
    assert!(empty.iter().all(|a|*a==0),"zero input clears every output byte after a populated stamp");
}

#[test]
fn a_strong_edge_looks_the_same_in_a_stamp_as_in_a_tap() {
    let mut doc=support::named_document(&["Ink"],SIZE,BlendSpace::Perceptual);
    let paper=support::named_occurrence(&doc,"Paper");doc.artwork.occurrences.get_mut(paper).unwrap().visible=false;
    let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).expect("hardware GPU required");
    let round=|diameter|BrushSnapshot {diameter,hardness:1.,..Default::default()};let ink=|preset,diameter|BrushSnapshot {diameter,..default_brush(preset)};
    for (id,mut brush) in (1..).zip([ink(DefaultBrushPreset::GPen,12.),ink(DefaultBrushPreset::RoughGPen,40.),round(1.),round(5.),round(40.)]) {
        brush.color_rgba_linear=[0.,0.,0.,1.];
        let [weak,strong]=[AntiAliasingStrength::Weak,AntiAliasingStrength::Strong].map(|strength| {
            brush.rendering.anti_aliasing_strength=strength;
            let dabs=tap(&brush);let style=DabStyle::for_brush(&brush,StrokeTool::Brush);
            let request=BrushStampRequest {style:style.clone(),dabs:dabs.clone(),bounds:Rect::from_extent(SIZE),shape_strength:None,size:SIZE,colored_ground:None,pad:false};
            let name=format!("{strength:?}-{id}");
            let stamp=preview(&mut r,id+100,&request);check(&mut r,&doc,id,&name,request,style,&dabs);
            stamp.iter().map(|value|u64::from(*value)).sum::<u64>()
        });
        assert!(strong<weak,"brush {id}: {strong} {weak}");
    }
}

#[test]
fn a_hard_ink_stamp_shows_the_whole_pixels_a_tap_paints() {
    let mut doc=support::named_document(&["Ink"],SIZE,BlendSpace::Perceptual);
    let paper=support::named_occurrence(&doc,"Paper");doc.artwork.occurrences.get_mut(paper).unwrap().visible=false;
    let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).expect("hardware GPU required");
    for (id,(preset,diameter)) in (1..).zip([(DefaultBrushPreset::GPen,1.),(DefaultBrushPreset::GPen,80.),(DefaultBrushPreset::RoughGPen,40.)]) {
        let mut brush=default_brush(preset);brush.diameter=diameter;brush.color_rgba_linear=[0.,0.,0.,1.];brush.rendering.anti_aliasing=false;
        let dabs=tap(&brush);let style=DabStyle::for_brush(&brush,StrokeTool::Brush);
        let request=BrushStampRequest {style:style.clone(),dabs:dabs.clone(),bounds:Rect::from_extent(SIZE),shape_strength:None,size:SIZE,colored_ground:None,pad:false};
        let stamp=preview(&mut r,id+100,&request);
        assert!(stamp.contains(&255) && stamp.iter().all(|a|matches!(a,0|255)),"{preset:?} {diameter}");
        check(&mut r,&doc,id,&format!("hard-{preset:?}-{diameter}"),request,style,&dabs);
    }
}

#[test]
fn a_stamp_coarser_than_the_canvas_keeps_the_canvas_ink_in_each_column() {
    let (extent,size)=([1600,320],[400,80]);
    let mut doc=support::named_document(&["Ink"],extent,BlendSpace::Perceptual);
    let paper=support::named_occurrence(&doc,"Paper");doc.artwork.occurrences.get_mut(paper).unwrap().visible=false;
    let mut r=WgpuRasterizer::new_native_headless(doc.composition().color).expect("hardware GPU required");
    let surface=Arc::new(doc.paper(doc.working.target));
    for (id,preset,every_column) in [(1,DefaultBrushPreset::GPen,true),(2,DefaultBrushPreset::Charcoal,false)] {
        let mut brush=default_brush(preset);brush.color_rgba_linear=[0.,0.,0.,1.];
        let events=layer_ui::swatch_stroke(&layer_ui::BrushPreview::for_diameter(brush.diameter),&mut brush,extent.map(|side|side as f32));
        let points:Vec<StrokePoint>=events.iter().map(|e|StrokePoint {position:e.surface_position,pressure:e.pressure,
            tilt:e.tilt_radians,twist:e.twist_radians,elapsed_micros:(e.timestamp_ns/1000) as u32}).collect();
        let stroke=Stroke::new(StrokeId(id),doc.working.target.unwrap(),StrokeTool::Brush,brush,points).unwrap();
        let mut dabs=Vec::new();layer_engine::DabGenerator::generate(&stroke,color::RgbSpace::Srgb,&mut dabs);
        let mut style=DabStyle::for_brush(&stroke.brush,StrokeTool::Brush);
        style.paper=stroke.brush.grain.is_some().then(||layer_core::paper::PaperBinding {surface:surface.clone(),target_offset:[0;2]});
        let canvas=reference(&mut r,&doc,extent,id,style.clone(),&dabs);
        let stamp=preview(&mut r,id,&BrushStampRequest {style,dabs,bounds:Rect::from_extent(extent),shape_strength:None,size,colored_ground:None, pad: false});
        let (side,[width,height])=((extent[0]/size[0]) as usize,size.map(|v|v as usize));
        let stamped:Vec<f32>=(0..width).map(|x|(0..height).map(|y|f32::from(stamp[y*width+x])).sum::<f32>()/255.).collect();
        let painted:Vec<f32>=(0..width).map(|x|(0..height*side).flat_map(|y|(0..side).map(move|dx|(y,x*side+dx)))
            .map(|(y,x)|f32::from(canvas[(y*extent[0] as usize+x)*4+3])).sum::<f32>()/(255.*(side*side) as f32)).collect();
        let total=stamped.iter().sum::<f32>()/painted.iter().sum::<f32>();
        assert!((0.9..=1.1).contains(&total),"{preset:?}: a stamp at a quarter of the canvas resolution holds {total:.3} times the canvas ink");
        let uneven:Vec<usize>=(0..width).filter(|&x|every_column && painted[x]>=0.25 && !(0.5..=2.).contains(&(stamped[x]/painted[x]))).collect();
        assert!(uneven.is_empty(),"{preset:?}: stamp columns {uneven:?} hold less than half or more than twice the canvas ink");
    }
}

#[test]
fn toolbar_stamp_keeps_default_pencil_coverage_on_the_current_paper() {
    let mut doc=support::named_document(&["Ink"],[640;2],BlendSpace::Perceptual);
    let paper=layer_core::paper::built_in_paper("cold_press").unwrap().texture.clone();
    doc.set_paper_texture(paper.clone());
    assert_eq!(Some(doc.paper(doc.working.target).texture),paper);
    let r=WgpuRasterizer::new_native_headless(doc.composition().color).expect("hardware GPU required");
    let mut session=layer_ui::UiSession::new(r,doc,SIZE,layer_ui::Platform::Android).unwrap();
    assert_eq!(session.state().brush.preset,DefaultBrushPreset::Pencil as u32);
    let mut frame=0;
    for size in [40.,400.] {
        session.dispatch(layer_ui::UiAction::SetBrushSize {value:size}).unwrap();
        let deadline=Instant::now()+Duration::from_secs(60);
        let stamp=loop {
            frame+=16_666_667;
            session.frame(frame,frame+16_666_667).unwrap();
            if let Some(stamp)=session.toolbar_stamp(session.state().toolbar_context(),None).unwrap()
                && !stamp.pending && !stamp.alpha.is_empty() {break stamp;}
            assert!(Instant::now()<deadline,"Size{size}: final toolbar stamp completes");
            std::thread::sleep(Duration::from_millis(1));
        };
        assert!(stamp.alpha.iter().any(|a|*a>0),"Size{size}: the default Pencil stamp retains its paper contact");
    }
}
