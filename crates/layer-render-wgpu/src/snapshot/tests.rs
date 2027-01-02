use super::*;
use crate::test_support::packet;
use layer_core::color::{ColorProfile, DocumentColor, SampleDepth, RgbSpace, source::SourceBuilder};
use layer_core::raster::{RasterRevision, RasterTile, RasterWatercolor, TileBlob, TileKey};
use layer_core::{Affine, Document, EffectInstance, Point, Selection, SelectionPixels};
use std::io::Cursor;
use layer_core::authored::*;
use crate::artwork_sample_tests::{paint_id,paint_mut,paint_occurrence,refresh,insert_effect,effect_draft,set_effect,add_group};

mod placement;
mod local_adjustments;
mod objects;

fn gpu() -> SnapshotGpu {
    static GPU: std::sync::OnceLock<SnapshotGpu> = std::sync::OnceLock::new();
    GPU.get_or_init(|| WgpuRasterizer::new_native_headless(Default::default()).unwrap().snapshot_gpu()).clone()
}
fn capture(document: Document) -> Result<SnapshotRenderer, GpuRasterError> {
    gpu().capture_scene(document.snapshot(),SceneScope::All,Default::default())
}

#[test]
fn terminal_raw_capture_errors_discard_their_unsubmitted_prefix() {
    for pending in [false,true] {
        let document=Document::new(PortableId::random(),16,16,
            layer_core::DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
        let target=document.active_target().unwrap();
        let control=CaptureControl::default();
        let mut snapshot=gpu().capture_scene(document.snapshot(),SceneScope::Raw(target),control.clone()).unwrap();
        let result:Result<(),GpuRasterError>=pollster::block_on(snapshot.with_region_gpu([0,0,16,16],0,|r,_,_,_| {
            let mut scene=r.scene.take().map(Ok).unwrap_or_else(||scene::Scene::new(r))?;
            scene::scale::tests::queue_unencoded_clear(&mut scene,r)?;
            r.scene=Some(scene);
            if pending {control.cancel();Err(GpuRasterError::NotReady)}
            else {Err(GpuRasterError::Invariant("raw capture rejected its plan"))}
        }));
        if pending {assert!(matches!(result,Err(GpuRasterError::Color(ref message)) if message=="Snapshot capture cancelled"));}
        else {assert!(matches!(result,Err(GpuRasterError::Invariant("raw capture rejected its plan"))));}
        let scene=snapshot.renderer.scene.as_ref().unwrap();
        assert_eq!(scene::scale::tests::unencoded_job_counts(scene),[0;2],
            "terminal pending={pending} retained raw jobs after the caller's accepted record ended");
    }
}

#[test]
fn snapshot_captures_end_a_refusal_nothing_will_release() {
    let document=Document::new(PortableId::random(),16,16,layer_core::DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
    for refusal in [GpuRasterError::NotReady,GpuRasterError::SourceWorkingSetExceeded] {
        let control=CaptureControl::default();
        let mut snapshot=gpu().capture_scene(document.snapshot(),SceneScope::All,control.clone()).unwrap();
        let mut rounds=0;
        let result:Result<(),GpuRasterError>=pollster::block_on(snapshot.with_region_gpu([0,0,16,16],0,|_,_,_,_| {
            rounds+=1;
            if rounds==64 {control.cancel();}
            Err(refusal.clone())
        }));
        assert!(rounds<=2 && result==Err(refusal.clone()),"{refusal:?} was retried {rounds} times and ended with {result:?}");
    }
}

#[test]
fn cold_raster_snapshots_prepare_the_normalizer_for_their_stored_depth() {
    for depth in [SampleDepth::U8,SampleDepth::U16,SampleDepth::F16,SampleDepth::F32] {
        let color=DocumentColor {depth,..Default::default()};
        let mut document=Document::new(PortableId::random(),16,16,
            layer_core::DocumentNames {paint:"Paint".into(),paper:"Paper".into()});
        document.artwork.compositions.get_mut(document.artwork.root).unwrap().color=color;
        let descriptor=color.paint_descriptor();
        let blob=TileBlob::encode(descriptor,&vec![0;descriptor.byte_len([PAGE_SIZE;2]).unwrap()]).unwrap();
        paint_mut(&mut document).raster=RasterRevision::backed(RasterData {tiles:[(TileKey {
            plane:RasterPlane::Color,coordinate:[0;2]},RasterTile::backed(blob))].into(),..Default::default()});
        refresh(&mut document);
        let reference=WgpuRasterizer::new_native_headless(color).unwrap();
        let mut snapshot=reference.snapshot_gpu().capture_scene(document.snapshot(),SceneScope::All,Default::default()).unwrap();
        let source=&snapshot.renderer.scene_pipelines.source;
        assert!(!source.pipeline.ready()&&!source.integer.ready());
        pollster::block_on(snapshot.prepare_pipelines()).unwrap();
        let source=&snapshot.renderer.scene_pipelines.source;
        assert_eq!(source.pipeline.ready(),depth==SampleDepth::U8,"{depth:?}");
        assert_eq!(source.integer.ready(),depth!=SampleDepth::U8,"{depth:?}");
    }
}

#[test]
fn scene_captures_reject_nonfinite_effect_phases_before_preparing_pixels() {
    let document=Document::new(PortableId::random(),16,16,layer_core::DocumentNames {paint:"Layer".into(),paper:"Paper".into()});
    let effect=document.artwork.effects.iter().next().unwrap().0;
    for phase in [f32::NAN,f32::INFINITY,f32::NEG_INFINITY] {
        let context=EvaluationContext {elapsed:1.,phases:vec![(effect,phase)].into()};
        assert!(matches!(gpu().capture_scene(document.snapshot_with_context(context),SceneScope::All,Default::default()),Err(GpuRasterError::Color(message)) if message=="Invalid snapshot viewing state"));
    }
}

#[cfg(not(target_arch="wasm32"))]
fn assert_constant_capture_prepared(snapshot:&mut SnapshotRenderer,paper:OccurrenceHandle) {
    let scene=snapshot.scene.clone();let scope=snapshot.scope.clone();
    let view=scene.view().with_scope(&scope).with_offset(snapshot.offset);
    assert!(snapshot.renderer.startup.is_some(),"the capture must start with native staged recipes");
    assert!(!snapshot.scene_pipelines_ready);
    let mut display=snapshot.renderer.scene_pipelines.effects(&snapshot.renderer);
    for (layers,execution) in scene::effect_chains(view,scene::EffectPreparation::Display) {
        display.prepare(&snapshot.renderer,view,&layers,execution,snapshot.time,0,snapshot.blend_space).unwrap();
    }
    pollster::block_on(display.needs().prepare(&snapshot.renderer.compilation)).unwrap();
    assert!(!display.chain_ready(view,&[paper],effects::Execution::Fused,snapshot.blend_space),
        "the old display-only policy must omit this constant fallback recipe");
    pollster::block_on(snapshot.prepare_scene_pipelines()).unwrap();
    assert!(snapshot.renderer.scene.as_ref().unwrap().effects.chain_ready(view,&[paper],effects::Execution::Fused,snapshot.blend_space),
        "constant Paper Fused must be ready before capture encoding");
}

#[cfg(not(target_arch="wasm32"))]
#[test]
fn staged_off_canvas_captures_prepare_constant_paper_and_keep_its_frame_extent() {
    use layer_core::{ContentBoundsRequest,ContentScope,Rect};
    let extent=[129,97];
    let reference=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    assert_ne!(reference.adapter().get_info().device_type,wgpu::DeviceType::Cpu);
    for (origin,paint_offset) in [([-17,-13],[-17,-13]),([0,0],[17,13])] {
        let mut document=Document::new(PortableId::random(),extent[0],extent[1],
            layer_core::DocumentNames {paint:"Empty off-canvas paint".into(),paper:"Paper".into()});
        let paper=document.scene().order().iter().copied().find(|&handle|document.scene().effect(handle)
            .is_some_and(|effect|layer_core::paper::is_paper(effect.program))).unwrap();
        let color=document.scene().effect(paper).unwrap().constant_color().unwrap().linear_in(document.composition().color.space).unwrap();
        let descriptor=document.composition().color.paint_descriptor();
        paint_mut(&mut document).raster=RasterRevision::backed(RasterData {tiles:[(TileKey {plane:RasterPlane::Color,coordinate:[0;2]},
            RasterTile::backed(TileBlob::encode(descriptor,&vec![0;descriptor.byte_len([PAGE_SIZE;2]).unwrap()]).unwrap()))].into(),..Default::default()});
        let paint=paint_occurrence(&document);document.artwork.occurrences.get_mut(paint).unwrap().offset=paint_offset;
        refresh(&mut document);
        let staged=crate::test_support::staged_renderer(&reference,document.composition().color);
        let gpu=staged.snapshot_gpu();
        let mut capture=gpu.capture_scene(document.snapshot(),SceneScope::All,Default::default()).unwrap();
        capture.renderer=staged;
        let output=[173,139];capture.capture_window(origin,output).unwrap();
        assert_constant_capture_prepared(&mut capture,paper);
        assert_eq!(capture.extent(),output);
        let pixels=capture.read_region([0,0,output[0],output[1]]).unwrap();
        assert_eq!(pixels.len(),(output[0]*output[1]) as usize);
        for (index,actual) in pixels.iter().enumerate() {
            let point=[origin[0]+(index as u32%output[0]) as i64,origin[1]+(index as u32/output[0]) as i64];
            let inside=(0..2).all(|axis|point[axis]>=0&&point[axis]<i64::from(extent[axis]));
            let expected=if inside {color}else{[0.;4]};
            for channel in 0..4 {assert!((actual[channel]-expected[channel]).abs()<1e-6,
                "origin={origin:?}, point={point:?}, actual={actual:?}, expected={expected:?}");}
        }
        let request=ContentBoundsRequest::new(&document,ContentScope::Visible);
        assert_eq!(request.known_bounds(),None);
        assert_eq!(pollster::block_on(gpu.content_bounds(request,Default::default())).unwrap(),Rect::from_extent(extent));
    }
}

#[test]
fn a_window_capture_lights_its_paper_where_the_whole_capture_does() {
    use crate::layer_tests::paper_shade::{rough_gray_paper,set_paper,turned_paper,TURNS};
    let mut rough=rough_gray_paper();
    set_paper(&mut rough,&[(layer_core::paper::RELIEF,layer_core::EffectValue::Number(150.))]);
    for document in [rough,turned_paper(TURNS[1])] {
        let size=document.composition().size;
        let whole=capture(document.clone()).unwrap().read_region([0,0,size[0],size[1]]).unwrap();
        let (origin,extent)=([37,21],[64,72]);
        let mut window=capture(document).unwrap();
        window.capture_window(origin,extent).unwrap();
        let pixels=window.read_region([0,0,extent[0],extent[1]]).unwrap();
        for y in 0..extent[1] {for x in 0..extent[0] {
            let actual=pixels[(y*extent[0]+x) as usize];
            let expected=whole[((y+origin[1] as u32)*size[0]+x+origin[0] as u32) as usize];
            for channel in 0..4 {assert!((actual[channel]-expected[channel]).abs()<1e-5,
                "window pixel ({x},{y}) lights the paper of another place: {actual:?} vs {expected:?}");}
        }}
    }
}

#[test]
fn a_turned_paper_lights_the_same_tooth_one_true_period_away_in_either_direction() {
    use crate::layer_tests::paper_shade::{TURNS,turned_paper,periods,worst_shift};
    for turn in TURNS {
        let pixels=capture(turned_paper(turn)).unwrap().read_region([0,0,256,256]).unwrap().iter().map(|pixel|pixel[1]).collect::<Vec<_>>();
        let spread=pixels.iter().fold(0f32,|a,b|a.max(*b))-pixels.iter().fold(1f32,|a,b|a.min(*b));
        assert!(spread>0.02,"paper turned by {turn:?} must show its relief: {spread}");
        for shift in periods(turn,1.) {
            let worst=worst_shift(&pixels,256,shift);
            assert!(worst<1e-3,"paper turned by {turn:?} must light the same tooth one period {shift:?} away: {worst}");
        }
    }
}

fn hide_paper(document:&mut Document) {
    let paper=document.scene().children(None)[1];document.artwork.occurrences.get_mut(paper).unwrap().visible=false;
}
fn roundtrip(document:&Document)->Document {
    use layer_core::package::{codec::{PreparedPackage,OpenOutcome,open},ImmutableBacking};
    let cancelled=std::sync::atomic::AtomicBool::new(false);
    let checkpoint=CaptureCheckpoint {document:document.artwork.id,owner:document.owner,session_generation:0,artwork_generation:0,working_generation:0,edit_checkpoint:0};
    let capture=document.artwork.capture(checkpoint).unwrap();let mut bytes=Vec::new();
    PreparedPackage::prepare(&capture,None,&cancelled).unwrap().write(&mut bytes,&cancelled).unwrap();
    let backing=ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes))).unwrap();
    let OpenOutcome::Candidate {artwork,..}=open(backing,Default::default(),&cancelled).unwrap() else {panic!("editable snapshot");};
    Document::from_artwork(artwork).unwrap()
}

#[test]
fn hdr_previews_do_not_jump_where_a_channel_turns_negative() {
    for space in RgbSpace::ALL { for depth in [SampleDepth::F16, SampleDepth::F32] { for channel in 0..3 {
        let [inside, outside] = [1e-3, -1e-3].map(|edge| {
            let mut document = Document::new(PortableId::random(), 2048, 8, layer_core::DocumentNames {paint:"Paint".into(),paper:"Paper".into()});
            document.artwork.compositions.get_mut(document.artwork.root).unwrap().color = DocumentColor {space,depth};
            hide_paper(&mut document);
            let mut rgb = [0.45,0.45,0.45,1.]; rgb[channel] = edge;
            let mut fill = EffectInstance::new(crate::tests::fixture("solid_color").program());
            fill.set("color", layer_core::EffectValue::Color(layer_core::color::RgbColor::from_linear(space,rgb).unwrap())).unwrap();
            insert_effect(&mut document, fill, 0);
            refresh(&mut document);
            capture(document).unwrap().preview_document([512;2],RgbSpace::Srgb).unwrap().srgb_bytes().unwrap()
        });
        let step = inside.iter().zip(&outside).map(|(a,b)| a.abs_diff(*b)).max().unwrap();
        assert!(step<=8, "{space:?} {depth:?} channel {channel}: {:?} beside {:?}", &inside[..4], &outside[..4]);
    } } }
}

#[test]
fn package_previews_preserve_capture_color_alpha_sdr_and_source_only_fallback() {
    use layer_core::package::{codec::{PreparedPackage, PreviewStatus, OpenOutcome, open}, ImmutableBacking, preview::MAX_PREVIEW_DIMENSION};
    let cancelled = AtomicBool::new(false);
    for depth in [SampleDepth::U8, SampleDepth::F32] {
        let extent = [2048, 8];
        let mut document = Document::new(PortableId::random(), extent[0], extent[1], layer_core::DocumentNames {paint:"Paint".into(),paper:"Paper".into()});
        document.artwork.compositions.get_mut(document.artwork.root).unwrap().color = DocumentColor {space:RgbSpace::DisplayP3,depth};
        hide_paper(&mut document);
        let mut fill = EffectInstance::new(crate::tests::fixture("solid_color").program());
        let red = if depth.is_float() {4.} else {0.25};
        fill.set("color", layer_core::EffectValue::Color(layer_core::color::RgbColor::from_linear(RgbSpace::DisplayP3,[red,0.125,0.5,0.5]).unwrap())).unwrap();
        insert_effect(&mut document, fill, 0);
        document.artwork.outputs.get_mut(document.artwork.default_output).unwrap().sdr.exposure = -1.;
        refresh(&mut document);
        let checkpoint = CaptureCheckpoint {document:document.artwork.id,owner:document.owner,session_generation:1,artwork_generation:2,working_generation:3,edit_checkpoint:4};
        let saved = document.artwork.capture(checkpoint).unwrap();
        let expected = capture(document).unwrap().preview_document([MAX_PREVIEW_DIMENSION;2],RgbSpace::Srgb).unwrap().srgb_bytes().unwrap();
        let preview = gpu().package_preview(&saved, &cancelled).unwrap();
        assert_eq!(preview.checkpoint, checkpoint);
        assert_eq!(preview.preview.size(), [512,2]);
        assert!(preview.preview.pixels().iter().zip(&expected).all(|(a,b)| a.abs_diff(*b)<=1));
        assert!(preview.preview.pixels().as_chunks::<4>().0.iter().all(|p| p[3].abs_diff(128)<=1));
        let package = PreparedPackage::prepare(&saved, Some(preview), &cancelled).unwrap();
        assert_eq!(package.preview_status, PreviewStatus::Included);
        let mut bytes = Vec::new(); package.write(&mut bytes, &cancelled).unwrap();
        let source = ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes))).unwrap();
        let OpenOutcome::Candidate {artwork, preview:Some(reopened),..} = open(source,Default::default(),&cancelled).unwrap() else {panic!("Expected editable artwork with preview")};
        assert_eq!(reopened.size(),[512,2]);
        assert_eq!(artwork.outputs.get(artwork.default_output).unwrap().sdr.exposure,-1.);
        assert!(gpu().package_preview(&saved,&AtomicBool::new(true)).is_none());
        assert_eq!(PreparedPackage::prepare(&saved,None,&cancelled).unwrap().preview_status,PreviewStatus::Unavailable);
    }
}

#[test]
fn a_picture_converted_row_by_row_has_the_bytes_of_the_whole_picture() {
    for (space, depth) in [(RgbSpace::Srgb, SampleDepth::U8), (RgbSpace::ProPhoto, SampleDepth::U16), (RgbSpace::DisplayP3, SampleDepth::F32)] {
        let extent = [1500, 1170];
        let mut document = Document::new(PortableId::random(), extent[0], extent[1], layer_core::DocumentNames {paint:"Photo".into(),paper:"Paper".into()});
        document.artwork.compositions.get_mut(document.artwork.root).unwrap().color = DocumentColor {space,depth};
        hide_paper(&mut document);
        let bright = if depth.is_float() {6.} else {1.};
        let source = crate::test_support::depth_source(extent, depth, space, 64 << 20,
            |x, y| [(x % 97) as f32 / 96. * bright, y as f32 / 1169., ((x + y) % 71) as f32 / 70., (x / 3 % 256) as f32 / 255.]);
        paint_mut(&mut document).base = Some(layer_core::authored::PaintBase::new(source.into()));
        refresh(&mut document);
        let checkpoint = CaptureCheckpoint {document:document.artwork.id,owner:document.owner,session_generation:0,artwork_generation:0,working_generation:0,edit_checkpoint:0};
        let saved = document.artwork.capture(checkpoint).unwrap();
        let mut renderer = gpu().capture(saved.clone(), Default::default()).unwrap();
        let (mut pixels, mut rows) = (Vec::new(), Vec::new());
        let size = pollster::block_on(renderer.area_preview(|| Ok(()), |reduced| {
            pixels.extend(reduced.finished(pixels.len()));
            rows.push(pixels.len() / reduced.extent()[0] as usize);
            Ok(())
        })).unwrap();
        assert_eq!((size, rows), ([512, 399], vec![87, 174, 261, 349, 399]), "each row of pages completes its own part");
        let converted = match renderer.sdr_rendition {
            Some(rendition) => {
                let (mapper, guide) = (rendition.mapper(space, RgbSpace::Srgb), renderer.local_tone_guide().unwrap());
                for (index, pixel) in pixels.iter_mut().enumerate() {
                    let position = [index as u32 % size[0], index as u32 / size[0]];
                    *pixel = mapper.map_local_premultiplied(*pixel, std::array::from_fn(|i| (position[i] as f32 + 0.5) * extent[i] as f32 / size[i] as f32), &guide);
                }
                RgbSpace::Srgb
            }
            None => space,
        };
        assert_eq!(converted != space, depth.is_float());
        let whole = SnapshotPreview {extent:size,space:converted,pixels}.srgb_bytes().unwrap();
        let (picture_size, picture) = pollster::block_on(gpu().picture_async(&saved, &AtomicBool::new(false))).unwrap();
        assert_eq!(picture_size, size);
        assert!(picture == whole, "{space:?} {depth:?}");
        let preview = gpu().package_preview(&saved, &AtomicBool::new(false)).unwrap().preview;
        assert!(preview.pixels()[..] == whole[..] && preview.size() == size);
    }
}

fn layered_pixel(layer: u32, [x, y]: [u32; 2]) -> [u8; 4] {
    let on = |v: u32| if v.is_multiple_of(2) { 0 } else { 255 };
    [on(x + layer), on(y + layer), on(x + y + layer / 2), if layer == 0 { 255 } else { (40 + (layer * 7 + x * 3 + y * 5) % 60) as u8 }]
}
fn layered_painting(extent: [u32; 2], layers: u32, mixed: bool) -> Document {
    let mut document = Document::new(PortableId::random(), extent[0], extent[1], layer_core::DocumentNames {paint:"Paint 0".into(),paper:"Paper".into()});
    document.artwork.compositions.get_mut(document.artwork.root).unwrap().color = DocumentColor {space:RgbSpace::Srgb,depth:SampleDepth::U8};
    hide_paper(&mut document);
    let color = document.composition().color;
    let stack = document.composition().result;
    let bottom = paint_id(&document);
    let scalar = |value: u32| RasterTile::backed(TileBlob::encode(color.coverage_descriptor(), &[value as u8].repeat(65536)).unwrap());
    for layer in 0..layers {
        let kind = if mixed { layer % 4 } else { 0 };
        if kind == 3 {
            let image = layer_core::color::source::rgba8_source(extent.map(|v| v / 2), |x, y| [(x * 7 % 256) as u8, (y * 5 % 256) as u8, ((x ^ y) % 256) as u8, 160 + (layer % 64) as u8]);
            let mut object = ImageObject::new(layer_core::authored::Image::new(image));
            object.affine = Affine64([2., 0., 0., 2., 0., 0.]);
            let handle = document.artwork.objects.insert(PortableId::random(), object).unwrap();
            let occurrence = document.artwork.occurrences.insert(PortableId::random(), Occurrence::new(OccurrenceContent::Objects(handle), format!("Image {layer}"))).unwrap();
            document.artwork.stacks.get_mut(stack).unwrap().entries.insert(0, occurrence);
            continue;
        }
        let paint = if layer == 0 { bottom } else {
            let paint = document.artwork.paint.insert(PortableId::random(), PaintSource {domain:extent,raster:Default::default(),base:None,operations:Default::default()}).unwrap();
            let occurrence = document.artwork.occurrences.insert(PortableId::random(), Occurrence::new(OccurrenceContent::Paint(paint), format!("Paint {layer}"))).unwrap();
            document.artwork.stacks.get_mut(stack).unwrap().entries.insert(0, occurrence);
            paint
        };
        let mut tiles: std::collections::BTreeMap<_, _> = page_coordinates(PixelRect::full(extent)).map(|c| (TileKey {plane:RasterPlane::Color,coordinate:c},
            RasterTile::backed(TileBlob::encode(color.paint_descriptor(), &layered_pixel(layer, c).repeat(65536)).unwrap()))).collect();
        let watercolor = (kind == 2).then_some(RasterWatercolor {wet_edge:0.5,burnt_edge:0.2,edge_width:4.});
        if kind == 2 {
            tiles.extend(page_coordinates(PixelRect::full(extent)).map(|c| (TileKey {plane:RasterPlane::WatercolorWetness,coordinate:c}, scalar(if (c[0] + c[1] + layer).is_multiple_of(3) { 2 } else { 177 }))));
        }
        document.artwork.paint.get_mut(paint).unwrap().raster = RasterRevision::backed(RasterData {tiles:tiles.into(),watercolor});
        if kind == 1 {
            let coverage = document.artwork.coverage.next_handle();
            let mut mask = layer_core::CoverageSnapshot::reveal_all(coverage, extent, if layer % 8 == 1 { [0, 0] } else { [13, -7] });
            mask.source.default_coverage = 0.;
            mask.source.raster = RasterRevision::backed(RasterData {watercolor:None,tiles:page_coordinates(PixelRect::full(extent))
                .map(|c| (TileKey {plane:RasterPlane::Mask,coordinate:c}, scalar(55 + (layer * 7 + c[0] * 3 + c[1] * 5) % 200))).collect()});
            assert_eq!(document.artwork.coverage.insert(PortableId::random(), mask.source).unwrap(), coverage);
            refresh(&mut document);
            let owner = document.scene().source_owner(SourceTarget::Paint(paint)).unwrap();
            document.artwork.occurrences.get_mut(owner).unwrap().mask = Some(mask.use_);
        }
    }
    refresh(&mut document);
    document
}

#[test]
fn package_previews_of_many_full_layers_match_their_composite() {
    let (extent, layers) = ([4096, 3072], 20);
    let document = layered_painting(extent, layers, false);
    let checkpoint = CaptureCheckpoint {document:document.artwork.id,owner:document.owner,session_generation:0,artwork_generation:0,working_generation:0,edit_checkpoint:0};
    let preview = gpu().package_preview(&document.artwork.capture(checkpoint).unwrap(), &AtomicBool::new(false)).expect("a preview within its memory budget");
    assert_eq!(preview.preview.size(), [512, 384]);
    let composite = |tile: [u32; 2]| (0..layers).fold([0.; 4], |below, layer| {
        let pixel = layered_pixel(layer, tile).map(|code| f32::from(code) / 255.);
        std::array::from_fn(|c| if c == 3 { pixel[3] } else { pixel[c] * pixel[3] } + below[c] * (1. - pixel[3]))
    });
    let pixels = (0..384u32).flat_map(|y| (0..512u32).map(move |x| [x / 32, y / 32])).map(composite).collect();
    let expected = SnapshotPreview {extent:[512,384],space:RgbSpace::Srgb,pixels}.srgb_bytes().unwrap();
    for (index, (actual, expected)) in preview.preview.pixels().as_chunks::<4>().0.iter().zip(expected.as_chunks::<4>().0).enumerate() {
        assert!(actual.iter().zip(expected).all(|(a, b)| a.abs_diff(*b) <= 1), "preview pixel {index}: {actual:?} != {expected:?}");
    }
}

#[test]
fn package_previews_of_masked_wet_and_object_layers_match_their_export() {
    assert_preview_matches_export(layered_painting([2048, 1536], 48, true), [512, 384]);
}

#[test]
fn package_previews_of_layers_that_end_inside_a_page_match_their_export() {
    assert_preview_matches_export(layered_painting([3072, 1926], 8, true), [512, 321]);
}

#[test]
fn package_previews_of_watercolor_draw_one_row_at_a_time_to_fit_their_memory() {
    for (tiles, painted_rows) in [(&[0][..], 2), (&[0, 4], 4)] {
        let mut document = layered_painting([1920, 1080], 1, false);
        let color = document.composition().color;
        let tile = |plane, descriptor, texel: &[u8], coordinate| (TileKey {plane, coordinate}, RasterTile::backed(TileBlob::encode(descriptor, &texel.repeat(65536)).unwrap()));
        let tiles: std::collections::BTreeMap<_, _> = tiles.iter().map(|&row| [row; 2]).flat_map(|at| [
            tile(RasterPlane::Color, color.paint_descriptor(), &layered_pixel(0, at), at), tile(RasterPlane::WatercolorWetness, color.coverage_descriptor(), &[177], at)]).collect();
        paint_mut(&mut document).raster = RasterRevision::backed(RasterData {tiles: tiles.into(), watercolor: Some(RasterWatercolor {wet_edge: 0.5, burnt_edge: 0.2, edge_width: 4.})});
        refresh(&mut document);
        assert_eq!(assert_preview_matches_export(document, [512, 288]), 1 + painted_rows, "the backdrop and each painted row are read back before more is drawn");
    }
}

fn assert_preview_matches_export(document: Document, size: [u32; 2]) -> u64 {
    let checkpoint = CaptureCheckpoint {document:document.artwork.id,owner:document.owner,session_generation:0,artwork_generation:0,working_generation:0,edit_checkpoint:0};
    let before = crate::test_support::PassCounts::snapshot();
    let preview = gpu().package_preview(&document.artwork.capture(checkpoint).unwrap(), &AtomicBool::new(false)).expect("a preview within its memory budget");
    let waits = crate::test_support::PassCounts::snapshot().delta(before).gpu_waits;
    assert_eq!(preview.preview.size(), size);
    let expected = capture(document).unwrap().preview_document([512; 2], RgbSpace::Srgb).unwrap().srgb_bytes().unwrap();
    for (index, (actual, expected)) in preview.preview.pixels().as_chunks::<4>().0.iter().zip(expected.as_chunks::<4>().0).enumerate() {
        assert!(actual.iter().zip(expected).all(|(a, b)| a.abs_diff(*b) <= 1), "preview pixel {index}: {actual:?} != {expected:?}");
    }
    waits
}

#[test]
fn package_previews_cost_what_is_painted_not_the_size_of_the_canvas() {
    let render = |side: u32, paper: bool, mark: &[[u32; 2]]| {
        let mut document = Document::new(PortableId::random(), side, side, layer_core::DocumentNames {paint:"Paint".into(),paper:"Paper".into()});
        if !paper { hide_paper(&mut document); }
        let color = document.composition().color;
        let ink = [200, 30, 60, 255].repeat(65536);
        let tiles = mark.iter().map(|page| (TileKey {plane:RasterPlane::Color,coordinate:*page},
            RasterTile::backed(TileBlob::encode(color.paint_descriptor(), &ink).unwrap()))).collect();
        paint_mut(&mut document).raster = RasterRevision::backed(RasterData {watercolor:None,tiles});
        refresh(&mut document);
        let checkpoint = CaptureCheckpoint {document:document.artwork.id,owner:document.owner,session_generation:0,artwork_generation:0,working_generation:0,edit_checkpoint:0};
        let saved = document.artwork.capture(checkpoint).unwrap();
        let gpu = gpu();
        let before = crate::test_support::PassCounts::snapshot();
        let preview = gpu.package_preview(&saved, &AtomicBool::new(false)).unwrap();
        (preview.preview, crate::test_support::PassCounts::snapshot().delta(before).submissions)
    };
    for paper in [true, false] {
        let mut costs = Vec::new();
        for side in [8192, 32000, layer_core::MAX_EXTENT] {
            let last = side / PAGE_SIZE - 1;
            let (preview, submissions) = render(side, paper, &[[0, 0], [last, last]]);
            assert_eq!(preview.size(), [512; 2]);
            let pixels = preview.pixels().as_chunks::<4>().0;
            let backdrop = if paper { pixels[256 * 512 + 256] } else { [0; 4] };
            for corner in [0, 512 * 512 - 1] { assert_eq!(pixels[corner], [200, 30, 60, 255], "a mark on {side} px"); }
            for (index, pixel) in pixels.iter().enumerate() {
                let pages = [index as u32 % 512, index as u32 / 512].map(|v| v * side / 512 / PAGE_SIZE..((v + 1) * side).div_ceil(512).div_ceil(PAGE_SIZE));
                if [0, last].iter().all(|mark| !pages.iter().all(|pages| pages.contains(mark))) { assert_eq!(*pixel, backdrop, "pixel {index} of {side} px"); }
            }
            assert_eq!(paper, backdrop[3] == 255);
            costs.push(submissions);
        }
        assert!(costs.iter().all(|cost| *cost == costs[0] && *cost <= 16), "submissions by canvas size: {costs:?}");
    }
}

#[test]
fn package_previews_draw_the_next_row_while_a_row_is_read_back() {
    let document = layered_painting([2048; 2], 1, false);
    let checkpoint = CaptureCheckpoint {document:document.artwork.id,owner:document.owner,session_generation:0,artwork_generation:0,working_generation:0,edit_checkpoint:0};
    let saved = document.artwork.capture(checkpoint).unwrap();
    let gpu = gpu();
    let before = crate::test_support::PassCounts::snapshot();
    gpu.package_preview(&saved, &AtomicBool::new(false)).unwrap();
    assert_eq!(crate::test_support::PassCounts::snapshot().delta(before).gpu_waits, 1, "only the last of 8 rows has nothing left to draw meanwhile");
}

#[test]
fn the_first_saved_picture_needs_no_pipeline_the_idle_canvas_has_not_compiled() {
    let document = lit_paper_document(layer_core::paper::built_in_paper("rough").unwrap().texture.clone(), 150.);
    let reference = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
    let mut canvas = crate::test_support::staged_renderer(&reference, document.composition().color);
    crate::test_support::start_up(&mut canvas, &document, &layer_core::default_brush(layer_core::DefaultBrushPreset::GPen), false);
    canvas.shader_idle(true, true);
    crate::test_support::wait_until("idle warming ends", || {
        canvas.poll_startup().unwrap();
        match crate::compile::tests::queued_recipes(&canvas.context_compilation) { 0 => Ok(()), queued => Err(queued) }
    });
    let checkpoint = CaptureCheckpoint {document:document.artwork.id,owner:document.owner,session_generation:0,artwork_generation:0,working_generation:0,edit_checkpoint:0};
    let saved = document.artwork.capture(checkpoint).unwrap();
    let before = crate::test_support::PassCounts::snapshot();
    canvas.snapshot_gpu().package_preview(&saved, &AtomicBool::new(false)).unwrap();
    assert_eq!(crate::test_support::PassCounts::snapshot().delta(before).compiled, 0);
}

fn bake_canvas_paper(canvas: &mut WgpuRasterizer, document: &Document) -> layer_core::AssetId {
    let binding = paper_binding(document);
    let id = paper::PaperTile::id_for(&binding).unwrap();
    canvas.require_paper_slope(&binding, startup::OTHER).unwrap();
    crate::test_support::wait_until("the canvas bakes its paper", || {
        canvas.advance_papers(true, None).unwrap();
        canvas.papers.slope(&id).map(|_| ()).ok_or(&id)
    });
    id
}

fn exported(gpu: &SnapshotGpu, document: &Document, prepared: impl FnOnce(&SnapshotRenderer)) -> Vec<[f32; 4]> {
    let mut snapshot = gpu.capture_scene(document.snapshot(), SceneScope::All, CaptureControl::default()).unwrap();
    pollster::block_on(snapshot.prepare_scene_pipelines()).unwrap();
    prepared(&snapshot);
    let mut pixels = Vec::new();
    pollster::block_on(snapshot.read_back_async(|(_, band)| pixels.extend(band))).unwrap();
    pixels
}

#[test]
fn a_capture_uses_the_paper_the_canvas_baked() {
    for texture in [layer_core::paper::built_in_paper("rough").unwrap().texture.clone().unwrap(), sample_image_paper()] {
        let document = lit_paper_document(Some(texture), 150.);
        let mut canvas = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
        let alone = exported(&canvas.snapshot_gpu(), &document, |_| {});
        let id = bake_canvas_paper(&mut canvas, &document);
        assert_eq!(exported(&canvas.snapshot_gpu(), &document, |snapshot| {
            assert_eq!(snapshot.renderer.papers.view(&id), canvas.papers.view(&id), "the capture baked its own paper");
            assert_eq!(snapshot.renderer.papers.slope(&id), canvas.papers.slope(&id));
        }), alone);
    }
}

#[test]
fn an_export_of_another_drawing_bakes_its_own_image_of_the_same_id() {
    let image = PortableId::random();
    let [upright, level] = [[63, 0], [0, 63]].map(|steps| lit_paper_document(Some(image_paper(image, |x, y| (x * steps[0] + y * steps[1]) % 251)), 150.));
    let mut canvas = WgpuRasterizer::new_native_headless(level.composition().color).unwrap();
    let alone = exported(&canvas.snapshot_gpu(), &level, |_| {});
    let id = bake_canvas_paper(&mut canvas, &upright);
    assert_eq!(paper::PaperTile::id_for(&paper_binding(&level)), Some(id));
    assert_ne!(exported(&canvas.snapshot_gpu(), &upright, |_| {}), alone);
    assert!(exported(&canvas.snapshot_gpu(), &level, |_| {}) == alone, "the export is lit by the grain of the drawing on the canvas");
}

#[test]
fn package_previews_of_many_layers_finish_under_a_tight_shared_ledger() {
    let extent = [2048, 1536];
    let document = layered_painting(extent, 32, true);
    let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts {host_default_bytes: Some(2 << 30), override_bytes: Some(2 << 30), ..Default::default()});
    let mut live = WgpuRasterizer::new_native_headless_in(document.composition().color,
        layer_core::DeviceMemoryFacts {budget_bytes: Some(1 << 30), unified: true, ..Default::default()}, budget.clone()).unwrap();
    crate::test_support::submit_settled(&mut live, FramePacket {view: crate::test_support::view([1024; 2]), ..packet(document.scene(), extent)});
    let _pressure = budget.admit_import(budget.import_headroom_bytes()).unwrap();
    let checkpoint = CaptureCheckpoint {document:document.artwork.id,owner:document.owner,session_generation:0,artwork_generation:0,working_generation:0,edit_checkpoint:0};
    let saved = document.artwork.capture(checkpoint).unwrap();
    let gpu = live.snapshot_gpu();
    let control = CaptureControl::default();
    let (finished, finishing) = std::sync::mpsc::channel::<()>();
    let watchdog = {let control = control.clone(); std::thread::spawn(move || if finishing.recv_timeout(std::time::Duration::from_secs(60)).is_err() { control.cancel(); })};
    let mut bands = gpu.capture(saved.clone(), control.clone()).unwrap();
    bands.planned_pixel_bytes = super::package_preview::PREVIEW_PIXEL_BYTES;
    let mut y = 0;
    let read = loop {
        if y >= extent[1] { break Ok(()); }
        match bands.read_band(y) { Ok((rows, _)) => y += rows, Err(error) => break Err(error) }
    };
    let _ = finished.send(());
    watchdog.join().unwrap();
    assert!(!control.is_cancelled(), "the preview bands were still capturing row {y} after 60 s: {read:?}");
    drop(bands);
    let preview = gpu.package_preview(&saved, &AtomicBool::new(false));
    assert_eq!(preview.is_some(), read.is_ok(), "{read:?}");
    if let Some(preview) = &preview {
        let expected = capture(document).unwrap().preview_document([512; 2], RgbSpace::Srgb).unwrap().srgb_bytes().unwrap();
        for (index, (actual, expected)) in preview.preview.pixels().as_chunks::<4>().0.iter().zip(expected.as_chunks::<4>().0).enumerate() {
            assert!(actual.iter().zip(expected).all(|(a, b)| a.abs_diff(*b) <= 1), "preview pixel {index}: {actual:?} != {expected:?}");
        }
    }
    layer_core::package::codec::PreparedPackage::prepare(&saved, preview, &AtomicBool::new(false)).unwrap();
}

#[test]
fn captures_release_the_source_pages_of_finished_regions_under_a_tight_shared_ledger() {
    let extent = [4096, 2048];
    let mut document = Document::new(PortableId::random(), extent[0], extent[1], layer_core::DocumentNames {paint:"Photo".into(),paper:"Paper".into()});
    hide_paper(&mut document);
    let source = crate::test_support::depth_source(extent, SampleDepth::U8, RgbSpace::Srgb, 64 << 20,
        |x, y| [(x % 97) as f32 / 97., (y % 89) as f32 / 89., ((x + y) % 71) as f32 / 71., 1.]);
    paint_mut(&mut document).base = Some(layer_core::authored::PaintBase::new(source.into()));
    let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts {host_default_bytes: Some(2 << 30), override_bytes: Some(2 << 30), ..Default::default()});
    let live = WgpuRasterizer::new_native_headless_in(document.composition().color,
        layer_core::DeviceMemoryFacts {budget_bytes: Some(1 << 30), unified: true, ..Default::default()}, budget.clone()).unwrap();
    let _pressure = budget.admit_import(budget.import_headroom_bytes()).unwrap();
    let gpu = live.snapshot_gpu();
    let mut capture = gpu.capture_scene(document.snapshot(), SceneScope::All, Default::default()).unwrap();
    let mut y = 0;
    while y < extent[1] {
        y += capture.read_band(y).unwrap_or_else(|error| panic!("the band at row {y} was refused: {error:?}")).0;
    }
    let request = layer_core::ArtworkStatisticsRequest {waveform: false, query: layer_core::ArtworkQuery::new(&document, layer_core::ArtworkSource::Visible), preview: false, selection: false};
    let histogram = pollster::block_on(gpu.artwork_statistics(request, CaptureControl::default())).expect("the histogram was refused");
    assert_eq!(histogram.pixels, u64::from(extent[0] * extent[1]));
}

#[test]
fn snapshot_regions_plan_and_hold_the_same_memory_for_any_layer_count() {
    let extent = [1024, 768];
    let measure = |layers| {
        let mut capture = capture(layered_painting(extent, layers, true)).unwrap();
        let budget = capture.planned_pixel_bytes;
        capture.planned_pixel_bytes = 0;
        let Err(GpuRasterError::CaptureBudget {required, ..}) = capture.read_region([256, 256, 512, 256]) else { panic!("an unbudgeted region") };
        capture.planned_pixel_bytes = budget;
        let mut y = 0;
        while y < extent[1] { y += capture.read_band(y).unwrap().0; }
        let r = &capture.renderer;
        assert!(r.scene_tiers.display.used() <= r.scene_tiers.display.limit());
        assert_eq!(r.paint_layers.iter().map(|layer| layer.pages.len() + layer.watercolor_wetness_pages.len()).sum::<usize>() + r.layer_masks.pages.len(), 0);
        let scene = r.scene.as_ref().unwrap();
        (required, scene.pool_bytes(), {let usage=scene.usage();usage.working+scene.object_gpu()[0]+usage.ram})
    };
    let ((required, pool, scratch), (many_required, many_pool, many_scratch)) = (measure(8), measure(48));
    assert_eq!(required, many_required);
    assert!(required <= super::package_preview::PREVIEW_PIXEL_BYTES, "{required} planned bytes");
    assert_eq!(pool, many_pool);
    assert!(many_scratch - scratch < 40 * 64 * 1024, "{scratch} -> {many_scratch} scratch bytes");
}

#[test]
fn gaussian_all_sigmas_export_png_with_valid_opaque_and_partial_coverage() {
    let extent=[33,17];
    let input=SourceInterpretation{channels:SourceChannels::Rgba,depth:SampleDepth::F32,
        profile:ColorProfile::Builtin(RgbSpace::Srgb),profile_assumed:false};
    let target=SourceInterpretation{depth:SampleDepth::U16,..input.clone()};
    for depth in [SampleDepth::U16,SampleDepth::F32] {
    for c in [[0.25_f32,0.5,0.75,1.],[4.,-2.,8.,1.],[0.1,0.2,0.4,0.5]] {
        let mut document=Document::new(PortableId::random(),extent[0],extent[1],
            layer_core::DocumentNames{paint:"Original".into(),paper:"Paper".into()});
        let root=document.artwork.root;
        document.artwork.compositions.get_mut(root).unwrap().color.depth=depth;hide_paper(&mut document);
        let mut source=SourceBuilder::new(extent,input.clone(),1<<20).unwrap();
        let row=(0..extent[0]).flat_map(|_|c).flat_map(f32::to_le_bytes).collect::<Vec<_>>();
        for _ in 0..extent[1]{source.push_row(&row).unwrap();}
        paint_mut(&mut document).base=Some(layer_core::authored::PaintBase::new((Arc::new(source.finish().unwrap())).into()));
        let filter=insert_effect(&mut document,EffectInstance::new(crate::tests::fixture("gaussian_blur").program()),0);
        for sigma in [0.,0.1,1.,3.,21.,21.1,64.,85.] {
            let mut draft=effect_draft(&document,filter);
            draft.set("sigma",layer_core::EffectValue::Number(sigma)).unwrap();set_effect(&mut document,filter,draft);
            let mut reader=capture(document.clone()).unwrap();let mut png=Vec::new();
            reader.output().write_png(&mut png,&target,Default::default(),None)
                .unwrap_or_else(|error|panic!("depth={depth:?} sigma={sigma} original={c:?}: {error}"));
            let decoded=layer_color::photo::read_photo(Cursor::new(png),crate::test_support::photo_limits()).unwrap();
            assert_eq!(decoded.extent,extent);assert_eq!(decoded.interpretation.depth,SampleDepth::U16);
            let mut bytes=vec![0;decoded.row_bytes()];decoded.rows().read(0,&mut bytes).unwrap();
            let alpha=(c[3]*65535.).round() as u16;
            assert!(bytes.as_chunks::<8>().0.iter().all(|p|u16::from_le_bytes(p[6..8].try_into().unwrap()).abs_diff(alpha)<=1));
        }
    }
    }
}

#[test]
fn read_only_capture_does_not_compile_paint_publication_pipelines() {
    let mut document = Document::new(PortableId::random(), 33, 17, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    let fill_color=layer_core::color::RgbColor::from_linear(RgbSpace::Srgb,[0.25,0.5,0.75,1.]).unwrap();
    let color=fill_color.linear_in(RgbSpace::Srgb).unwrap();
    hide_paper(&mut document);
    let mut fill=EffectInstance::new(crate::tests::fixture("solid_color").program());
    fill.set("color",layer_core::EffectValue::Color(fill_color)).unwrap();
    insert_effect(&mut document,fill,1);
    let mut private_gpu = gpu();
    private_gpu.device.native_publication = Default::default();
    let mut capture = private_gpu.capture_scene(document.snapshot(),SceneScope::All,Default::default()).unwrap();
    assert!(capture.renderer.native_edit.as_ref().unwrap().pipelines().all(|p| !p.ready()));
    assert!(capture.read_region([0, 0, 33, 17]).unwrap().iter().all(|p| *p == color));
    assert!(capture.renderer.native_edit.as_ref().unwrap().pipelines().all(|p| !p.ready()));
}

#[test]
fn animated_speed_edits_keep_canvas_exact_queries_and_export_in_phase() {
    let mut doc = Document::new(PortableId::random(), 32, 32, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    let program = crate::tests::fixture("domain_warp").program();
    let mut program = (*program).clone();
    // A uniform time signal makes this independent of the filter's appearance.
    program.wgsl = "fn phase(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{return vec4<f32>(fract(fx_time(b)/10.),.25,.5,1.);}".into();
    program.entry = "phase".into();
    program.passes = Arc::new([]);
    let mut effect = EffectInstance::new(Arc::new(program));
    effect.set("animate", layer_core::EffectValue::Toggle(true)).unwrap();
    effect.set("speed", layer_core::EffectValue::Number(1.)).unwrap();
    let filter = insert_effect(&mut doc, effect, 0);
    let filter_handle = doc.scene().effect_handle(filter).unwrap();
    let mut clocks = layer_core::EffectClocks::new(&doc.artwork);
    let mut accepted = 0.;
    let mut live = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut before = None;
    for (elapsed, speed, phase) in [(2.,1.,2.),(2.,2.,2.),(3.,2.,4.),(3.,0.,4.),(8.,0.,4.),(8.,2.,4.),(9.,2.,6.)] {
        let mut effect = effect_draft(&doc, filter);
        effect.set("speed", layer_core::EffectValue::Number(speed)).unwrap();
        set_effect(&mut doc, filter, effect);
        let ctx = clocks.context(&doc.artwork, accepted, elapsed);
        live.submit(FramePacket {
            view: layer_render::ViewState { width_px: 32, height_px: 32, document_to_surface: [1., 0., 0., 1., 0., 0.] },
            time_seconds: elapsed,
            reset_layers: before.is_none(),
            ..packet(doc.scene().with_context(&ctx), [32, 32])
        }).unwrap();
        clocks.accept(&doc.artwork, &ctx);
        accepted = elapsed;
        assert_eq!(ctx.phases.as_slice(), &[(filter_handle, phase)]);
        let pixels = live.readback_srgb_rgba8().unwrap();
        if let Some((previous_time, previous_pixels)) = &before {
            if *previous_time == elapsed || speed == 0. { assert_eq!(&pixels, previous_pixels, "rate changes do not seek"); }
            else { assert_ne!(&pixels, previous_pixels, "playback advances"); }
        }
        let mut capture = live.snapshot_gpu().capture_scene(doc.snapshot_with_context(ctx.clone()), SceneScope::All, Default::default()).unwrap();
        let sample = capture.preview_linear_document([32, 32]).unwrap().pixels[0];
        assert!((sample[0] - phase / 10.).abs() < 0.01, "export phase {sample:?}");
        let mut artwork = doc.artwork.clone();
        artwork.outputs.get_mut(artwork.default_output).unwrap().context = ctx;
        let checkpoint = CaptureCheckpoint { document: artwork.id, owner: doc.owner, session_generation: 0, artwork_generation: doc.revision, working_generation: 0, edit_checkpoint: 0 };
        let preview = live.snapshot_gpu().package_preview(&ArtworkCapture::new(Arc::new(artwork), checkpoint), &AtomicBool::new(false)).unwrap();
        let expected = (RgbSpace::Srgb.encode(f64::from(phase / 10.)) * 255.).round() as u8;
        assert!(preview.preview.pixels()[0].abs_diff(expected) <= 1);
        before = Some((elapsed, pixels));
    }
}

#[test]
fn clock_owner_6_color_canvas_and_query_use_stopped_warp_phase_2_5_under_levels() {
    use layer_core::authored::{OccurrenceContent, PaintBase, RecordChange};
    let extent = [32, 32];
    let mut doc = Document::new(PortableId::random(), extent[0], extent[1], layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    let paint_occ = doc.working.occurrence.unwrap();
    let OccurrenceContent::Paint(paint_h) = doc.scene().occurrence(paint_occ).unwrap().content else { unreachable!() };
    let source = layer_core::color::source::rgba8_source(extent, |x, y| {
        if x < 12 && y < 20 { [230, 30, 40, 255] } else { [(x * 7) as u8, (y * 8) as u8, 220, 255] }
    });
    doc.artwork.paint.get_mut(paint_h).unwrap().base = Some(PaintBase::new(source.into()));
    let warp_prog = crate::tests::fixture("domain_warp").program();
    let mut warp_inst = EffectInstance::new(warp_prog);
    warp_inst.set("animate", layer_core::EffectValue::Toggle(true)).unwrap();
    warp_inst.set("time", layer_core::EffectValue::Number(0.)).unwrap();
    warp_inst.set("speed", layer_core::EffectValue::Number(1.)).unwrap();
    let warp_occ = insert_effect(&mut doc, warp_inst, 0);
    let warp_h = doc.scene().effect_handle(warp_occ).unwrap();
    let levels_prog = crate::tests::fixture("levels").program();
    let levels_occ = insert_effect(&mut doc, EffectInstance::new(levels_prog), 0);
    let doc = Document::from_artwork(doc.artwork).unwrap();

    let renderer = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let (_input, consumer) = layer_engine::input_queue(8);
    let mut engine = layer_engine::CanvasEngine::new(renderer, doc, consumer, crate::test_support::view(extent), layer_engine::ViewTransform::IDENTITY).unwrap();
    let render_ready = |engine: &mut layer_engine::CanvasEngine<WgpuRasterizer>, ts: u64| {
        let before = engine.metrics().frames;
        let deadline = std::time::Instant::now() + READBACK_TIMEOUT;
        while engine.metrics().frames == before {
            engine.render_frame_at(ts).unwrap();
            assert!(std::time::Instant::now() < deadline, "frame at {ts} did not submit");
            if engine.metrics().frames == before {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        engine.backend_mut().wait_idle().unwrap();
    };
    render_ready(&mut engine, 1_000_000_000);
    render_ready(&mut engine, 3_500_000_000);
    let mut stopped_app = engine.document().artwork.effects.get(warp_h).unwrap().clone();
    let mut stopped_inst = EffectInstance { program: stopped_app.program.clone(), values: stopped_app.values.clone() };
    stopped_inst.set("speed", layer_core::EffectValue::Number(0.)).unwrap();
    stopped_app.values = stopped_inst.values;
    let edit = layer_core::Edit::Effect(RecordChange::replace(&engine.document().artwork.effects, warp_h, Some(stopped_app)).unwrap());
    engine.apply_edit(edit).unwrap();
    render_ready(&mut engine, 3_500_000_000);
    render_ready(&mut engine, 6_000_000_000);

    let live_pixels = engine.backend_mut().readback_srgb_rgba8().unwrap();
    let doc = engine.document().clone();
    let ctx = engine.evaluation_context(&doc.artwork);
    assert_eq!(ctx.elapsed, 5.0);
    assert_eq!(ctx.phases.as_slice(), &[(warp_h, 2.5)]);

    let gpu = engine.backend().snapshot_gpu();
    let run_color = |context: EvaluationContext| -> Vec<u8> {
        let mut candidate = gpu.color_canvas(doc.clone(), context, &Default::default(), crate::test_support::view(extent), Default::default()).unwrap();
        crate::test_support::wait_until("color canvas did not finish", || if candidate.poll().unwrap() { Ok(()) } else { Err(()) });
        candidate.take_ready().unwrap().readback_srgb_rgba8().unwrap()
    };
    let authored_ctx = EvaluationContext { elapsed: 5.0, phases: Arc::default() };
    let color_at_2_5 = run_color(ctx.clone());
    let color_at_authored = run_color(authored_ctx.clone());
    assert_eq!(color_at_2_5, live_pixels, "ColorCanvas must render stopped warp at phase 2.5");
    assert_ne!(color_at_2_5, color_at_authored, "phase 2.5 must differ from authored time 0.0");

    let diff_pixel = (0..extent[0] * extent[1])
        .find(|&i| {
            let o = i as usize * 4;
            color_at_2_5[o..o + 4] != color_at_authored[o..o + 4]
        })
        .expect("at least one pixel differs between phase 2.5 and 0.0");
    let pos = [(diff_pixel % extent[0]) as f32 + 0.5, (diff_pixel / extent[0]) as f32 + 0.5];

    let mut q_2_5 = layer_core::ArtworkSampleRequest::new(&doc, layer_core::ArtworkSource::EffectInput(levels_occ), pos, 1);
    q_2_5.set_context(ctx.clone());
    let mut q_authored = layer_core::ArtworkSampleRequest::new(&doc, layer_core::ArtworkSource::EffectInput(levels_occ), pos, 1);
    q_authored.set_context(authored_ctx.clone());
    let s_2_5 = pollster::block_on(gpu.artwork_sample(q_2_5, Default::default())).unwrap();
    let s_authored = pollster::block_on(gpu.artwork_sample(q_authored, Default::default())).unwrap();
    assert_ne!(s_2_5, s_authored, "GPU query under Levels must evaluate warp at 2.5 rather than authored 0.0");

    let mut lv_2_5 = layer_core::ArtworkQuery::new(&doc, layer_core::ArtworkSource::EffectInput(levels_occ));
    lv_2_5.set_context(ctx.clone());
    let mut lv_authored = layer_core::ArtworkQuery::new(&doc, layer_core::ArtworkSource::EffectInput(levels_occ));
    lv_authored.set_context(authored_ctx);
    let mut job = engine.backend().start_snapshot(layer_render::SnapshotRequest::LevelsStatistics(lv_2_5)).unwrap();
    let stats_2_5 = crate::test_support::wait_until("start_snapshot levels timed out", || job.take().ok_or(())).unwrap();
    let layer_render::SnapshotResult::LevelsStatistics(stats_2_5) = stats_2_5 else { panic!("expected LevelsStatistics") };
    let stats_authored = pollster::block_on(gpu.levels_statistics(lv_authored, Default::default())).unwrap();
    assert_ne!(
        (stats_2_5.minimum, stats_2_5.maximum, stats_2_5.bins),
        (stats_authored.minimum, stats_authored.maximum, stats_authored.bins),
        "LevelsStatistics under Levels must reflect stopped warp phase 2.5"
    );

    let mut bare_renderer = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    crate::test_support::submit_ready(&mut bare_renderer, FramePacket {
        view: crate::test_support::view(extent),
        time_seconds: 5.0,
        reset_layers: true,
        composite_all: true,
        ..packet(doc.scene().with_context(&ctx), extent)
    }).unwrap();
    let with_ctx_pixels = bare_renderer.readback_srgb_rgba8().unwrap();
    assert_eq!(with_ctx_pixels, live_pixels);
    crate::test_support::submit_ready(&mut bare_renderer, FramePacket {
        view: crate::test_support::view(extent),
        time_seconds: 5.0,
        reset_layers: false,
        composite_all: false,
        ..packet(doc.scene(), extent)
    }).unwrap();
    let bare_pixels = bare_renderer.readback_srgb_rgba8().unwrap();
    assert_eq!(bare_pixels, color_at_authored, "a bare scene after an explicit phase must redraw at authored time");
}

#[test]
fn clock_owner_2_detach_to_none_and_reattach_preserves_clock() {
    let extent = [16, 16];
    let mut doc = Document::new(PortableId::random(), extent[0], extent[1], layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    let mut program = (*crate::tests::fixture("domain_warp").program()).clone();
    program.wgsl = "fn phase(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{return vec4<f32>(fract(fx_time(b)/10.),.25,.5,1.);}".into();
    program.entry = "phase".into();
    program.passes = Arc::new([]);
    let mut effect = EffectInstance::new(Arc::new(program));
    effect.set("animate", layer_core::EffectValue::Toggle(true)).unwrap();
    effect.set("speed", layer_core::EffectValue::Number(1.)).unwrap();
    let occ = insert_effect(&mut doc, effect, 0);
    let effect_h = doc.scene().effect_handle(occ).unwrap();
    doc.artwork.outputs.get_mut(doc.artwork.default_output).unwrap().context =
        EvaluationContext { elapsed: 0., phases: vec![(effect_h, 2.5)].into() };
    let doc = Document::from_artwork(doc.artwork).unwrap();

    let render_ready = |engine: &mut layer_engine::CanvasEngine<crate::AttachedRenderer>, ts: u64| {
        let before = engine.metrics().frames;
        let deadline = std::time::Instant::now() + READBACK_TIMEOUT;
        while engine.metrics().frames == before {
            engine.render_frame_at(ts).unwrap();
            assert!(std::time::Instant::now() < deadline, "frame at {ts} did not submit");
            if engine.metrics().frames == before {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        if let Some(gpu) = engine.backend_mut().0.as_deref_mut() {
            gpu.wait_idle().unwrap();
        }
    };

    let gpu1 = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let (_input, consumer) = layer_engine::input_queue(8);
    let mut engine = layer_engine::CanvasEngine::new(
        crate::AttachedRenderer(Some(Box::new(gpu1))),
        doc.clone(),
        consumer,
        crate::test_support::view(extent),
        layer_engine::ViewTransform::IDENTITY,
    ).unwrap();
    render_ready(&mut engine, 1_000_000_000);
    render_ready(&mut engine, 1_750_000_000);
    assert_eq!(engine.capture_session(1).unwrap().artwork().output().context.phases.as_slice(), &[(effect_h, 3.25)]);

    engine.replace_backend(crate::AttachedRenderer(None)).unwrap();
    assert_eq!(engine.capture_session(2).unwrap().artwork().output().context.phases.as_slice(), &[(effect_h, 3.25)]);
    assert_eq!(engine.scene_snapshot().context.phases.as_slice(), &[(effect_h, 3.25)]);

    let gpu2 = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    engine.replace_backend(crate::AttachedRenderer(Some(Box::new(gpu2)))).unwrap();
    render_ready(&mut engine, 2_750_000_000);
    assert_eq!(engine.capture_session(3).unwrap().artwork().output().context.phases.as_slice(), &[(effect_h, 4.25)]);
    let px = engine.backend_mut().0.as_deref_mut().unwrap().readback_srgb_rgba8().unwrap();
    let expected = (RgbSpace::Srgb.encode(4.25 / 10.) * 255.).round() as u8;
    assert!(px[0].abs_diff(expected) <= 1, "reattached canvas drew phase 4.25: got {} expected {}", px[0], expected);

    let mut opened_none_doc = doc;
    opened_none_doc.artwork.outputs.get_mut(opened_none_doc.artwork.default_output).unwrap().context =
        EvaluationContext { elapsed: 0.75, phases: vec![(effect_h, 3.25)].into() };
    let opened_none_doc = Document::from_artwork(opened_none_doc.artwork).unwrap();
    let (_input2, consumer2) = layer_engine::input_queue(8);
    let mut headless = layer_engine::CanvasEngine::new(
        crate::AttachedRenderer(None),
        opened_none_doc.clone(),
        consumer2,
        crate::test_support::view(extent),
        layer_engine::ViewTransform::IDENTITY,
    ).unwrap();
    assert_eq!(headless.capture_session(1).unwrap().artwork().output().context.phases.as_slice(), &[(effect_h, 3.25)]);
    let gpu3 = WgpuRasterizer::new_native_headless(opened_none_doc.composition().color).unwrap();
    headless.replace_backend(crate::AttachedRenderer(Some(Box::new(gpu3)))).unwrap();
    render_ready(&mut headless, 1_000_000_000);
    render_ready(&mut headless, 2_000_000_000);
    assert_eq!(headless.capture_session(2).unwrap().artwork().output().context.phases.as_slice(), &[(effect_h, 4.25)]);
}

#[test]
fn clock_owner_8a_merge_down_and_flatten_keep_live_phase_through_undo_redo() {
    use layer_core::authored::{OccurrenceContent, PaintBase, RecordChange};
    let extent = [64, 64];
    let render_ready = |engine: &mut layer_engine::CanvasEngine<WgpuRasterizer>, ts: u64| {
        let before = engine.metrics().frames;
        let deadline = std::time::Instant::now() + READBACK_TIMEOUT;
        while engine.metrics().frames == before {
            engine.render_frame_at(ts).unwrap();
            assert!(std::time::Instant::now() < deadline, "frame at {ts} did not submit");
            if engine.metrics().frames == before {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        engine.backend_mut().wait_idle().unwrap();
    };
    let build = |saved_phase: Option<f32>| {
        let mut doc = Document::new(PortableId::random(), extent[0], extent[1], layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        let paint_occ = doc.working.occurrence.unwrap();
        let OccurrenceContent::Paint(paint_h) = doc.scene().occurrence(paint_occ).unwrap().content else { unreachable!() };
        let source = layer_core::color::source::rgba8_source(extent, |x, y| {
            if ((x / 8) + (y / 8)).is_multiple_of(2) { [255, 255, 255, 255] } else { [0, 0, 0, 255] }
        });
        doc.artwork.paint.get_mut(paint_h).unwrap().base = Some(PaintBase::new(source.into()));
        let warp_prog = crate::tests::fixture("domain_warp").program();
        let mut warp_inst = EffectInstance::new(warp_prog);
        warp_inst.set("animate", layer_core::EffectValue::Toggle(true)).unwrap();
        warp_inst.set("time", layer_core::EffectValue::Number(0.)).unwrap();
        warp_inst.set("speed", layer_core::EffectValue::Number(1.)).unwrap();
        let warp_occ = insert_effect(&mut doc, warp_inst, 0);
        let warp_h = doc.scene().effect_handle(warp_occ).unwrap();
        if let Some(phase) = saved_phase {
            doc.artwork.outputs.get_mut(doc.artwork.default_output).unwrap().context =
                EvaluationContext { elapsed: 0., phases: vec![(warp_h, phase)].into() };
        }
        let doc = Document::from_artwork(doc.artwork).unwrap();
        let renderer = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let (_input, consumer) = layer_engine::input_queue(8);
        let mut engine = layer_engine::CanvasEngine::new(renderer, doc, consumer, crate::test_support::view(extent), layer_engine::ViewTransform::IDENTITY).unwrap();
        render_ready(&mut engine, 1_000_000_000);
        let initial_px = engine.backend_mut().readback_srgb_rgba8().unwrap();
        let run_ns = if let Some(phase) = saved_phase {
            1_000_000_000 + ((2.5 - phase) * 1e9) as u64
        } else {
            3_500_000_000
        };
        render_ready(&mut engine, run_ns);
        let mut stopped_app = engine.document().artwork.effects.get(warp_h).unwrap().clone();
        let mut stopped_inst = EffectInstance { program: stopped_app.program.clone(), values: stopped_app.values.clone() };
        stopped_inst.set("speed", layer_core::EffectValue::Number(0.)).unwrap();
        stopped_app.values = stopped_inst.values;
        let edit = layer_core::Edit::Effect(RecordChange::replace(&engine.document().artwork.effects, warp_h, Some(stopped_app)).unwrap());
        engine.apply_edit(edit).unwrap();
        render_ready(&mut engine, run_ns);
        render_ready(&mut engine, 6_000_000_000);
        let live_px = engine.backend_mut().readback_srgb_rgba8().unwrap();
        assert_eq!(engine.evaluation_context(&engine.document().artwork).phases.as_slice(), &[(warp_h, 2.5)]);
        (engine, warp_occ, initial_px, live_px)
    };
    let settle = |engine: &mut layer_engine::CanvasEngine<WgpuRasterizer>, mut ts: u64| {
        for _ in 0..16 {
            ts += 16_000_000;
            render_ready(engine, ts);
            if !engine.has_pending_document_edits() && !engine.raster_backing_pending() {
                render_ready(engine, ts + 16_000_000);
                return engine.backend_mut().readback_srgb_rgba8().unwrap();
            }
        }
        panic!("merge bake did not settle");
    };
    let check_pixels = |label: &str, actual: &[u8], expected: &[u8], wrong: &[u8]| {
        let diff_indices: Vec<usize> = (0..extent[0] as usize * extent[1] as usize)
            .filter(|&i| expected[i * 4].abs_diff(wrong[i * 4]) >= 180)
            .collect();
        assert!(diff_indices.len() >= 64, "{label}: need >=64 differing pixels, got {}", diff_indices.len());
        let max_err = actual.iter().zip(expected).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
        assert!(max_err <= 2, "{label}: max channel error {max_err} against live phase 2.5");
        let wrong_matches = diff_indices.iter().filter(|&&i| actual[i * 4].abs_diff(expected[i * 4]) > 2).count();
        assert_eq!(wrong_matches, 0, "{label}: {wrong_matches} differing pixels diverged from live phase 2.5");
    };

    for saved_phase in [None, Some(0.5)] {
        for kind in [layer_core::MergeKind::Down, layer_core::MergeKind::Flatten] {
            let (mut engine, warp_occ, wrong_px, live_px) = build(saved_phase);
            engine.set_active_layer(warp_occ).unwrap();
            let plan = engine.document().merge_plan(kind).unwrap();
            engine.insert_with_operations(plan.edits, vec![(plan.target, plan.operation)], None).unwrap();
            let merged_px = settle(&mut engine, 6_000_000_000);
            let label = format!("saved={saved_phase:?} kind={kind:?}");
            check_pixels(&format!("{label} after merge"), &merged_px, &live_px, &wrong_px);
            engine.undo().unwrap();
            let undo_px = settle(&mut engine, 7_000_000_000);
            check_pixels(&format!("{label} after undo"), &undo_px, &live_px, &wrong_px);
            engine.redo().unwrap();
            let redo_px = settle(&mut engine, 8_000_000_000);
            check_pixels(&format!("{label} after redo"), &redo_px, &live_px, &wrong_px);
        }
    }

    let (mut engine, warp_occ, ref_0_px, live_px) = build(None);
    engine.set_active_layer(warp_occ).unwrap();
    let mut plan = engine.document().merge_plan(layer_core::MergeKind::Down).unwrap();
    let op = plan.operation;
    for edit in &mut plan.edits {
        if let layer_core::Edit::Paint(change) = edit
            && layer_core::SourceTarget::Paint(change.handle) == plan.target
        {
            change.value.as_mut().unwrap().operations = Arc::new(vec![op.clone()]);
        }
    }
    engine.apply_edit(layer_core::Edit::Batch(plan.edits)).unwrap();
    let apply_px = settle(&mut engine, 6_000_000_000);
    check_pixels("apply_edit bake", &apply_px, &live_px, &ref_0_px);
}

#[test]
fn float32_exr_and_deliberate_pq_sdr_delivery_leave_master_unchanged() {
    let mut document = Document::new(PortableId::random(), 3, 1, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth = SampleDepth::F32;
    hide_paper(&mut document);
    let target = SourceInterpretation { channels: SourceChannels::Rgba,
        depth: SampleDepth::F32, profile: ColorProfile::Builtin(RgbSpace::Srgb), profile_assumed: false };
    let input = [[100000.125f32, -0.125, 2., 0.5], [4., 2., 1., 1.], [1e-20, -1., 4., 1. / 65536.]];
    let mut builder = SourceBuilder::new([3, 1], target.clone(), 1024 * 1024).unwrap();
    builder.push_row(&input.into_iter().flatten().flat_map(f32::to_le_bytes).collect::<Vec<_>>()).unwrap();
    paint_mut(&mut document).base = Some(layer_core::authored::PaintBase::new((Arc::new(builder.finish().unwrap())).into()));
    let project = document;
    let mut renderer = capture(project.clone()).unwrap();
    let before = renderer.preview_linear_document([3, 1]).unwrap().pixels;
    let mut output = Cursor::new(Vec::new());
    renderer.output().write_exr(&mut output).unwrap();
    let image = layer_color::photo::read_photo(Cursor::new(output.into_inner()), crate::test_support::photo_limits()).unwrap();
    assert_eq!(image.interpretation, target);
    let mut bytes = vec![0; image.row_bytes()];
    image.rows().read(0, &mut bytes).unwrap();
    for (encoded, expected) in bytes.as_chunks::<16>().0.iter().zip(input) {
        assert_eq!(layer_core::color::hdr::decode_samples(SampleDepth::F32, encoded).unwrap().map(f32::to_bits), expected.map(f32::to_bits));
    }
    let mut pq = Vec::new();
    assert!(renderer.output().write_hdr_png(&mut pq, false).is_err());
    pq.clear();
    assert!(renderer.output().write_hdr_png(&mut pq, true).unwrap().clipped_channels > 0);
    assert!(layer_color::photo::read_photo(Cursor::new(pq), crate::test_support::photo_limits()).unwrap().interpretation.depth.is_float());
    let mut sdr = Vec::new();
    renderer.output().write_png(&mut sdr, &SourceInterpretation { depth: SampleDepth::U16, ..target }, Default::default(), None).unwrap();
    assert_eq!(layer_color::photo::read_photo(Cursor::new(sdr), crate::test_support::photo_limits()).unwrap().interpretation.depth, SampleDepth::U16);
    assert_eq!(renderer.preview_linear_document([3, 1]).unwrap().pixels, before);
}

#[test]
fn shared_float32_bands_and_exr_preserve_samples_across_column_boundaries() {
    let extent = [1027, 33];
    let mut document = Document::new(PortableId::random(), extent[0], extent[1], layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    document.artwork.compositions.get_mut(document.artwork.root).unwrap().color = DocumentColor { space: RgbSpace::DisplayP3, depth: SampleDepth::F32 };
    hide_paper(&mut document);
    let target = SourceInterpretation {
        channels: SourceChannels::Rgba,
        depth: SampleDepth::F32,
        profile: ColorProfile::Builtin(RgbSpace::DisplayP3),
        profile_assumed: false,
    };
    let mut source = SourceBuilder::new(extent, target.clone(), 1024 * 1024).unwrap();
    let mut straight = Vec::new();
    let mut expected = Vec::new();
    for y in 0..extent[1] {
        let mut row = Vec::new();
        for x in 0..extent[0] {
            let alpha = [1., 0.5, 1. / 65536.][x as usize % 3];
            let pixel = [100000.125 + x as f32 / 32., -0.125 - y as f32 / 64., 1e-20, alpha];
            row.extend(pixel.into_iter().flat_map(f32::to_le_bytes));
            expected.push([pixel[0] * alpha, pixel[1] * alpha, pixel[2] * alpha, alpha]);
        }
        source.push_row(&row).unwrap();
        straight.extend(row);
    }
    paint_mut(&mut document).base = Some(layer_core::authored::PaintBase::new((Arc::new(source.finish().unwrap())).into()));
    let project = document;
    let (live, rendered) = frame(&project);
    assert_eq!(rendered, expected);
    let mut capture = live.snapshot_gpu().capture_scene(project.snapshot(),SceneScope::All,Default::default()).unwrap();
    let (rows, pixels) = capture.read_band(0).unwrap();
    assert_eq!(rows, extent[1]);
    assert_eq!(pixels, expected, "shared capture must retain signed, low-alpha and above-half-range samples");
    let mut exr = Cursor::new(Vec::new());
    capture.output().write_exr(&mut exr).unwrap();
    let decoded = decode(exr.into_inner());
    assert_eq!(decoded.interpretation, target);
    assert_eq!(raw_rows(&decoded), straight);
    let budget = capture.planned_pixel_bytes;
    capture.planned_pixel_bytes = 1;
    assert!(matches!(capture.read_band(0), Err(GpuRasterError::CaptureBudget { .. })));
    capture.planned_pixel_bytes = budget;
    capture.control().cancel();
    assert!(capture.read_band(0).is_err());
}

#[test]
fn hdr_flattened_storage_ignores_sdr_rendition() {
    use layer_core::color::hdr;
    let mut document = Document::new(PortableId::random(), 3, 1, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth = SampleDepth::F16;
    hide_paper(&mut document);
    let target = SourceInterpretation { channels: SourceChannels::Rgba,
        depth: SampleDepth::F16, profile: ColorProfile::Builtin(RgbSpace::Srgb), profile_assumed: false };
    let input = [[8., -0.125, 2., 0.5], [4., 2., 1., 1.], [1. / 65536., -1., 4., 1. / 65536.]];
    let mut builder = SourceBuilder::new([3, 1], target.clone(), 1024 * 1024).unwrap();
    builder.push_row(&input.into_iter().flat_map(|p| hdr::encode_pixel(p).unwrap()).flat_map(u16::to_le_bytes).collect::<Vec<_>>()).unwrap();
    paint_mut(&mut document).base = Some(layer_core::authored::PaintBase::new((Arc::new(builder.finish().unwrap())).into()));
    let mut effect = EffectInstance::new(layer_core::bundled_effect_catalog().get("exposure").unwrap().program());
    effect.set("exposure", layer_core::EffectValue::Number(1.)).unwrap();
    insert_effect(&mut document,effect,0);
    document.artwork.outputs.get_mut(document.artwork.default_output).unwrap().sdr = hdr::SdrRendition { exposure: -4., contrast: 2., headroom: 4., ..Default::default() };
    let mut renderer = capture(document).unwrap();
    let mut bytes = vec![0; 24];
    renderer.output().write_rows(&target, Default::default(), None, |_, _, read| read(0, &mut bytes)).unwrap();
    let expected: Vec<_> = input.into_iter().flat_map(|p| hdr::encode_pixel([2. * p[0], 2. * p[1], 2. * p[2], p[3]]).unwrap()).flat_map(u16::to_le_bytes).collect();
    assert_eq!(bytes, expected, "flattening a floating master must retain HDR values");
    let master = renderer.preview_document_with_coverage([3, 1], RgbSpace::Srgb, 49.).unwrap().0;
    let linear = renderer.preview_linear_document([3, 1]).unwrap();
    assert_eq!(linear.pixels, master.pixels, "Proof control cache must not bake SDR mapping into HDR samples");
    let reduced = renderer.preview_linear_document([1, 1]).unwrap();
    for c in 0..4 {
        let mean = linear.pixels.iter().map(|p| p[c]).sum::<f32>() / 3.;
        assert!((reduced.pixels[0][c] - mean).abs() < 1e-6, "linear alpha-aware reduction {c}");
    }
    assert!(renderer.preview_linear_document([0, 128]).is_err());
    assert!(renderer.preview_linear_document([1025, 128]).is_err());
    for (actual, p) in master.pixels.iter().zip(input) {
        for c in 0..3 { assert!((actual[c] - 2. * p[c] * p[3]).abs() < 1e-6, "HDR preview changed the master: {actual:?}"); }
        assert_eq!(actual[3], p[3]);
    }
    let sdr = renderer.preview_document([3, 1], RgbSpace::Srgb).unwrap();
    assert!(sdr.pixels[0][0] < 1.);
    assert!(master.pixels[0][0] > 1.);
    renderer.sdr_rendition = Some(hdr::SdrRendition::default());
    assert_eq!(renderer.preview_document_with_coverage([3, 1], RgbSpace::Srgb, 49.).unwrap().0.pixels, master.pixels,
        "saved SDR appearance must not affect the HDR master preview");
    assert!(renderer.preview_document_with_coverage([3, 1], RgbSpace::Srgb, f32::NAN).is_err());
}

fn source_document(color: DocumentColor, extent: [u32; 2]) -> Document {
    let mut document = Document::new(PortableId::random(), extent[0], extent[1], layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    document.artwork.compositions.get_mut(document.artwork.root).unwrap().color = color;
    hide_paper(&mut document);
    let mut builder = SourceBuilder::new(
        extent,
        SourceInterpretation {
            channels: SourceChannels::Rgba,
            depth: color.depth,
            profile: ColorProfile::Builtin(color.space),
            profile_assumed: false,
        },
        16 * 1024 * 1024,
    )
    .unwrap();
    for y in 0..extent[1] {
        let mut row = Vec::new();
        for x in 0..extent[0] {
            let max = color.depth.maximum();
            let code = (x + y * extent[0]) % (max + 1);
            let values = [
                code,
                max - code,
                (code * 17) % (max + 1),
                match x % 17 {
                    0 => 0,
                    1 => 1,
                    2 => max / 3,
                    _ => max,
                },
            ];
            for value in values {
                match color.depth {
                SampleDepth::F16 | SampleDepth::F32 => unreachable!("SDR-only fixture"),
                    SampleDepth::U8 => row.push(value as u8),
                    SampleDepth::U16 => row.extend((value as u16).to_le_bytes()),
                }
            }
        }
        builder.push_row(&row).unwrap();
    }
    paint_mut(&mut document).base = Some(layer_core::authored::PaintBase::new((Arc::new(builder.finish().unwrap())).into()));
    document
}
fn decode(bytes: Vec<u8>) -> layer_core::color::source::SourceImage {
    layer_color::photo::read_photo(Cursor::new(bytes), crate::test_support::photo_limits()).unwrap()
}
fn raw_rows(source: &layer_core::color::source::SourceImage) -> Vec<u8> {
    let mut reader = source.rows();
    let mut all = Vec::new();
    let mut row = vec![0; source.extent[0] as usize * source.interpretation.pixel_bytes()];
    for y in 0..source.extent[1] {
        reader.read(y, &mut row).unwrap();
        all.extend_from_slice(&row);
    }
    all
}
fn frame(document: &Document) -> (WgpuRasterizer, Vec<[f32; 4]>) {
    let mut r = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
    let extent = document.composition().size;
    crate::test_support::submit_settled(&mut r, FramePacket {
        reset_layers: true,
        ..packet(document.scene(), extent)
    });
    let bytes = crate::layer_tests::page_bytes(&r, crate::test_support::document_texture(&r));
    let pixels = bytes
        .as_chunks::<16>().0.iter()
        .map(|p| {
            std::array::from_fn(|c| f32::from_le_bytes(p[c * 4..c * 4 + 4].try_into().unwrap()))
        })
        .collect();
    (r, pixels)
}

#[test]
fn snapshot_identity_png_tiff_preserve_every_code_and_hidden_rgb() {
    for space in RgbSpace::ALL {
        for depth in [SampleDepth::U8, SampleDepth::U16] {
            let project = source_document(DocumentColor { space, depth }, [257, 256]);
            let source = project.scene().paint(paint_id(&project)).unwrap().base.as_ref().unwrap().image.storage().clone();
            let expected = raw_rows(&source);
            let target = source.interpretation.clone();
            let mut reader =
                capture(project).unwrap();
            for tiff in [false, true] {
                let mut output = Cursor::new(Vec::new());
                let stats = if tiff {
                    reader.output().write_tiff(&mut output, &target, Default::default(), None)
                } else {
                    reader.output().write_png(&mut output, &target, Default::default(), None)
                }
                .unwrap();
                assert_eq!(stats.clipped_channels, 0);
                assert_eq!(reader.control().output_rows(), 256);
                let decoded = decode(output.into_inner());
                assert_eq!(decoded.interpretation.depth, depth);
                assert_eq!(
                    raw_rows(&decoded),
                    expected,
                    "{space:?} {depth:?} tiff={tiff}"
                );
                assert!(reader.renderer.scale_display.is_none());
                assert!(
                    reader
                        .renderer
                        .paint_layers
                        .iter()
                        .all(|l| l.pages.is_empty())
                );
            }
        }
    }
}

#[test]
fn snapshot_gray_identity_and_explicit_matte_keep_their_output_contracts() {
    let mut project = source_document(
        DocumentColor {
            space: RgbSpace::ProPhoto,
            depth: SampleDepth::U16,
        },
        [257, 256],
    );
    let original = project.scene().paint(paint_id(&project)).unwrap().base.as_ref().unwrap().image.storage().clone();
    let target = SourceInterpretation {
        channels: SourceChannels::GrayAlpha,
        ..original.interpretation.clone()
    };
    let mut builder = SourceBuilder::new(original.extent, target.clone(), 4 * 1024 * 1024).unwrap();
    let mut input = original.rows();
    let mut row = vec![0; 257 * 8];
    for y in 0..256 {
        input.read(y, &mut row).unwrap();
        let gray = row
            .as_chunks::<8>().0.iter()
            .flat_map(|p| [p[0], p[1], p[6], p[7]])
            .collect::<Vec<_>>();
        builder.push_row(&gray).unwrap();
    }
    let gray = Arc::new(builder.finish().unwrap());
    let expected = raw_rows(&gray);
    paint_mut(&mut project).base = Some(layer_core::authored::PaintBase::new((gray).into()));
    let mut reader = capture(project).unwrap();
    for tiff in [false, true] {
        let mut file = Cursor::new(Vec::new());
        if tiff {
            reader.output().write_tiff(&mut file, &target, Default::default(), None)
        } else {
            reader.output().write_png(&mut file, &target, Default::default(), None)
        }
        .unwrap();
        let decoded = decode(file.into_inner());
        assert_eq!(raw_rows(&decoded), expected);
        assert_eq!(
            layer_color::profile_channels(&decoded.interpretation.profile).unwrap(),
            layer_color::ProfileChannels::Gray
        );
    }
    // An explicit matte defeats the raw-source shortcut even when profile,
    // channels and depth are unchanged. Transparent samples become opaque.
    let project = source_document(
        DocumentColor {
            space: RgbSpace::DisplayP3,
            depth: SampleDepth::U16,
        },
        [33, 17],
    );
    let target = project.scene().paint(paint_id(&project)).unwrap()
        .base
        .as_ref()
        .unwrap().image.storage()
        .interpretation
        .clone();
    let mut reader = capture(project).unwrap();
    let matte = [0.2, 0.4, 0.6];
    let mut output = Vec::new();
    reader
        .output().write_png(&mut output, &target, Default::default(), Some(matte))
        .unwrap();
    let pixels = raw_rows(&decode(output));
    assert!(pixels.as_chunks::<8>().0.iter().all(|p| p[6..8] == [255, 255]));
    for c in 0..3 {
        let actual = u16::from_le_bytes(pixels[c * 2..c * 2 + 2].try_into().unwrap());
        let expected = (RgbSpace::DisplayP3.encode(matte[c] as f64) * 65535.).round() as u16;
        assert_eq!(actual, expected);
    }
}

fn rich_document(color: DocumentColor, mask_kind: u32) -> Document {
    let mut project = source_document(color, [641, 389]);
    let doc = &mut project;
    let coverage=doc.artwork.coverage.next_handle();
    let mut mask=layer_core::CoverageSnapshot::reveal_all(coverage,[641,389], [13, -7]);
    mask.source.default_coverage = 0.;
    let mut selection = if mask_kind == 0 {
        Selection::polygon(vec![
            Point { x: 10., y: 8. },
            Point { x: 631., y: 45. },
            Point { x: 387., y: 382. },
        ])
        .unwrap()
    } else {
        let words = (0..389)
            .flat_map(|y| {
                (0..641u32.div_ceil(8)).map(move |word| {
                    (0..8).filter(|n| word * 8 + n < 641).fold(0u32, |v, n| {
                        v | (((word * 8 + n) / 17 + y / 11) % 5) << (n * 4)
                    })
                })
            })
            .collect::<Vec<_>>();
        Selection::pixels(Arc::new(
            SelectionPixels::new([641, 389], [0, 0, 641, 389], words).unwrap(),
        ))
        .transformed(if mask_kind == 1 {
            Affine([1., 0., 0., 1., 0.25, -0.3])
        } else {
            Affine([1.1, 0.16, -0.08, 0.94, -5., 8.])
        })
        .unwrap()
    };
    selection.inverted = mask_kind == 2;
    crate::test_support::materialize_mask(&mut mask.source, selection, color);
    let scalar = match color.depth {
                SampleDepth::F16 | SampleDepth::F32 => unreachable!("SDR-only fixture"),
        SampleDepth::U8 => vec![123; 65536],
        SampleDepth::U16 => 32001u16.to_le_bytes().repeat(65536),
    };
    let mut mask_data = RasterData::default();
    mask_data.tiles.insert(
        TileKey {
            plane: RasterPlane::Mask,
            coordinate: [1, 0],
        },
        RasterTile::backed(TileBlob::encode(color.coverage_descriptor(), &scalar).unwrap()),
    );
    mask.source.raster = RasterRevision::backed(mask_data);
    let mut data = RasterData {
        watercolor: Some(RasterWatercolor {
            wet_edge: 0.6,
            burnt_edge: 0.3,
            edge_width: 7.,
        }),
        ..Default::default()
    };
    let paint = match color.depth {
                SampleDepth::F16 | SampleDepth::F32 => unreachable!("SDR-only fixture"),
        SampleDepth::U8 => [92u8, 41, 71, 123].repeat(65536),
        SampleDepth::U16 => [30001u16, 17003, 49117, 32768]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>()
            .repeat(65536),
    };
    data.tiles.insert(
        TileKey {
            plane: RasterPlane::Color,
            coordinate: [1, 0],
        },
        RasterTile::backed(TileBlob::encode(color.paint_descriptor(), &paint).unwrap()),
    );
    for coordinate in [[1, 0], [2, 0]] {
        data.tiles.insert(
            TileKey {
                plane: RasterPlane::WatercolorWetness,
                coordinate,
            },
            RasterTile::backed(TileBlob::encode(color.coverage_descriptor(), &scalar).unwrap()),
        );
    }
    paint_mut(doc).raster = RasterRevision::backed(data);
    assert_eq!(doc.artwork.coverage.insert(PortableId::random(),mask.source).unwrap(),coverage);
    let paint=paint_occurrence(doc);
    let occurrence=doc.artwork.occurrences.get_mut(paint).unwrap();
    occurrence.mask=Some(mask.use_);
    occurrence.offset= [-11, 9];
    let mut program = (*crate::tests::fixture("exposure").program()).clone();
    program.id = "snapshot_material_blur".into();
    program.label = "Snapshot blur".into();
    for parameter in Arc::make_mut(&mut program.parameters) { parameter.label=layer_core::ResourceLabel::Literal(parameter.key.clone()); }
    program.entry = "blur".into();
    program.wgsl="fn blur(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{return (fx_sample(p+vec2<f32>(3.,0.))+c+fx_sample(p-vec2<f32>(3.,0.)))/3.;}".into();
    program.passes = vec![layer_core::EffectPass {
        entry: "blur".into(),
        sampling: layer_core::EffectSampling::Neighborhood { radius: 3 },
    }]
    .into();
    let effect=insert_effect(doc,EffectInstance::new(Arc::new(program)),0);
    let group=add_group(doc,vec![effect,paint],0);
    let occurrence=doc.artwork.occurrences.get_mut(group).unwrap();
    occurrence.offset= [3, 5];occurrence.opacity=0.73;
    project
}

#[test]
fn shared_capture_keeps_private_pixels_during_live_frames_and_after_canvas_close() {
    for color in [
        DocumentColor::default(),
        DocumentColor {
            space: RgbSpace::ProPhoto,
            depth: SampleDepth::U16,
        },
    ] {
        let project = rich_document(color, 1);
        let (mut live, expected) = frame(&project);
        let cached_before = live.source_sample_cache_stats();
        let expected = Arc::new(expected);
        let [width, height] = project.composition().size;
        let mut capture = live
            .snapshot_gpu()
            .capture_scene(project.clone().snapshot(),SceneScope::All,Default::default())
            .unwrap();
        assert!(
            Arc::ptr_eq(
                &live.device.source_samples,
                &capture.renderer.device.source_samples
            ),
            "file workers must share the live canvas's sample budget"
        );
        let check = |actual: &[[f32; 4]], expected: &[[f32; 4]]| {
            assert_eq!(actual.len(), expected.len());
            for (a, b) in actual.iter().flatten().zip(expected.iter().flatten()) {
                assert!((a - b).abs() <= 2e-6, "shared capture changed: {a} != {b}");
            }
        };
        let saved = expected.clone();
        let worker = std::thread::spawn(move || {
            for _ in 0..4 {
                let pixels = capture.read_region([0, 0, width, height]).unwrap();
                check(&pixels, &saved);
            }
            capture
        });
        let mut changed = project.clone();
        let group=changed.scene().children(None)[0];
        for i in 0..16 {
            changed.artwork.occurrences.get_mut(group).unwrap().opacity=if i%2==0 {0.2}else{0.9};
            crate::test_support::submit_ready(&mut live, FramePacket {
                ..packet(changed.scene(),[width,height])
            })
            .unwrap();
            live.wait_idle().unwrap();
        }
        let mut capture = worker.join().unwrap();
        let cached_after = live.source_sample_cache_stats();
        assert!(
            cached_after.hits > cached_before.hits,
            "private GPU captures reuse exact source samples"
        );
        assert!(cached_after.peak_bytes <= cached_after.limit_bytes);
        drop(live);
        // Closing a canvas releases its resources, not the device still owned
        // by an immutable file worker. The snapshot remains exactly its own.
        check(
            &capture.read_region([0, 0, width, height]).unwrap(),
            &expected,
        );
        capture.control().cancel();
        assert!(capture.read_region([0, 0, 1, 1]).is_err());
    }
}

#[test]
fn snapshot_bands_preserve_masked_pixels_and_shrink_before_exceeding_budget() {
    let color = DocumentColor {
        space: RgbSpace::ProPhoto,
        depth: SampleDepth::U16,
    };
    let project = rich_document(color, 1);
    let control = CaptureControl::with_allocation_tracking();
    let mut reader =
        gpu().capture_scene(project.snapshot(),SceneScope::All,control.clone())
            .unwrap();
    let [width, height] = reader.extent();
    let mut reference = Vec::new();
    for y in (0..height).step_by(16) {
        reference.extend(
            reader
                .read_region([0, y, width, 16.min(height - y)])
                .unwrap(),
        );
    }
    let mut actual = Vec::new();
    let mut y = 0;
    let mut bands = 0;
    while y < height {
        let (rows, pixels) = reader.read_band(y).unwrap();
        assert!(pixels.len() * 16 <= 32 * 1024 * 1024);
        actual.extend(pixels);
        y += rows;
        bands += 1;
    }
    assert_eq!(bands, 2);
    assert_eq!(
        actual, reference,
        "band boundaries must not change exact capture pixels"
    );
    let mut expected = layer_core::color::histogram::Histogram::new(color);
    expected.add(&reference).unwrap();
    assert_eq!(reader.histogram().unwrap(), expected);
    let peaks = control.allocation_peaks().unwrap();
    let allocation_reports = reader.renderer.device.generate_allocator_report().is_some();
    assert_eq!(peaks.observations > 0, allocation_reports);
    assert!(peaks.reserved_bytes >= peaks.allocated_bytes);
    if !allocation_reports {
        // Metal does not expose wgpu allocator reports. Absence must not be
        // represented as an observed zero-byte allocation.
        assert_eq!((peaks.allocated_bytes, peaks.reserved_bytes), (0, 0));
    }

    // Budget rejections happen during dependency planning. Let exactly the
    // original 16-row request fit and require the wider band to shrink to it.
    reader.planned_pixel_bytes = 0;
    let required = |error| match error {
        GpuRasterError::CaptureBudget { required, .. } => required,
        other => panic!("unexpected capture error: {other}"),
    };
    let small = required(reader.read_region([0, 0, width, 16]).unwrap_err());
    let large = required(reader.read_region([0, 0, width, 256]).unwrap_err());
    assert!(large > small);
    reader.planned_pixel_bytes = small + u64::from(width) * 16 * 16;
    let observations = control.allocation_peaks().unwrap().observations;
    let (rows, pixels) = reader.read_band(0).unwrap();
    assert_eq!(rows, 16);
    assert_eq!(pixels, reference[..width as usize * 16]);
    assert_eq!(
        control.allocation_peaks().unwrap().observations,
        observations + u64::from(allocation_reports) * u64::from(width.div_ceil(512))
    );
    reader.control().cancel();
    assert!(reader.read_band(0).is_err());
}

#[test]
fn shared_snapshot_chunks_preserve_masked_effect_pixels_across_column_boundaries() {
    let mut project = rich_document(DocumentColor { space: RgbSpace::ProPhoto, depth: SampleDepth::U16 }, 1);
    project.artwork.compositions.get_mut(project.artwork.root).unwrap().size[0]=2053;
    let paint=paint_occurrence(&project);
    project.artwork.occurrences.get_mut(paint).unwrap().offset[0]+=800;
    let (live, expected) = frame(&project);
    let mut capture = live.snapshot_gpu().capture_scene(project.snapshot(),SceneScope::All,Default::default()).unwrap();
    let mut actual = Vec::new();
    let mut y = 0;
    while y < capture.extent()[1] {
        let (rows, pixels) = capture.read_band(y).unwrap();
        actual.extend(pixels); y += rows;
    }
    assert_eq!(actual.len(), expected.len());
    for (a, b) in actual.iter().flatten().zip(expected.iter().flatten()) {
        assert!((a-b).abs() <= 2e-6, "shared snapshot column seam: {a} != {b}");
    }
}

#[test]
fn gpu_tone_snapshot_matches_composited_masked_filtered_document() {
    let color = DocumentColor { space: RgbSpace::ProPhoto, depth: SampleDepth::U16 };
    let mut project = rich_document(color,1);
    project.artwork.compositions.get_mut(project.artwork.root).unwrap().size[0]=2053;
    let paint=paint_occurrence(&project);
    project.artwork.occurrences.get_mut(paint).unwrap().offset[0]+=800;
    let extent = project.composition().size;
    let (live,pixels) = frame(&project);
    let mut cpu = layer_core::color::hdr::LocalToneBuilder::new(extent,color.space).unwrap();
    for row in pixels.chunks_exact(extent[0] as usize) { cpu.push(row).unwrap(); }
    let expected = cpu.finish(||false).unwrap();
    let mut capture = live.snapshot_gpu().capture_scene(project.snapshot(),SceneScope::All,Default::default()).unwrap();
    let gpu = capture.gpu_local_tone_guide().unwrap();
    assert!(Arc::ptr_eq(&gpu,&capture.gpu_local_tone_guide().unwrap()));
    let actual = capture.local_tone_guide().unwrap();
    assert_eq!(actual.extent,expected.extent);
    for (a,b) in actual.samples.iter().zip(&expected.samples) {
        for c in 0..2 { assert!((a[c]-b[c]).abs() < 0.0003,"masked/filter guide: {a:?} != {b:?}"); }
        let coverage = |p: &[f32; 4]| f64::from(p[2]) * 2f64.powi(p[3] as i32);
        assert!((coverage(a)-coverage(b)).abs() < 0.0003,"masked/filter coverage: {a:?} != {b:?}");
    }
    capture.control().cancel();
    assert!(capture.gpu_local_tone_guide().is_err(),"cancellation also rejects cached output");
    assert!(capture.local_tone_guide().is_err(),"CPU delivery observes the same cancellation");
    capture.control = Default::default();
    capture.gpu_local_tone = None;
    capture.planned_pixel_bytes = 1;
    assert!(capture.gpu_local_tone_guide().unwrap_err().contains("limit is 1"));
}

#[test]
fn gaussian_snapshots_preserve_paired_tap_phase_across_grid_origins() {
    for translation in [[0.,0.],[0.25,-0.3]] {
    let mut project=rich_document(DocumentColor::default(),2);
    let custom=project.scene().order().iter().copied().find(|handle|project.scene().effect(*handle)
        .is_some_and(|effect|effect.program.id.as_ref()=="snapshot_material_blur")).unwrap();
    let mut blur=EffectInstance::new(crate::tests::fixture("gaussian_blur").program());
    blur.set("sigma",layer_core::EffectValue::Number(1.)).unwrap();
    set_effect(&mut project,custom,blur);
    let application=project.scene().effect_handle(custom).unwrap();
    project.artwork.effects.get_mut(application).unwrap().spatial=Some(EffectSpatialReference {
        mapping:Affine64([1.,0.,0.,1.,translation[0],translation[1]]),extent:[641.,389.],
    });
    let (_before_renderer,before)=frame(&project);
    let reopened=roundtrip(&project);
    let (_after_renderer,after)=frame(&reopened);
    assert_eq!(before,after,"Gaussian package roundtrip translation={translation:?}");
    let mut native=WgpuRasterizer::new_native_headless(reopened.composition().color).unwrap();
    native.test.reference=true;
    crate::test_support::submit_settled(&mut native, FramePacket {reset_layers:true,..packet(reopened.scene(),reopened.composition().size)});
    let native=crate::layer_tests::page_bytes(&native,crate::test_support::document_texture(&native));
    let native:Vec<[f32;4]>=native.as_chunks::<16>().0.iter().map(|p|std::array::from_fn(|c|f32::from_le_bytes(p[c*4..c*4+4].try_into().unwrap()))).collect();
    let delta=native.iter().zip(&after).enumerate().flat_map(|(i,(a,b))|(0..4).map(move|c|((a[c]-b[c]).abs(),i,c,a[c],b[c])))
        .max_by(|a,b|a.0.total_cmp(&b.0)).unwrap();
    assert!(delta.0<=2e-6,"Gaussian native whole versus graph translation={translation:?}: {delta:?}");
    for (name,document) in [("original",project),("reopened",reopened)] {
        let mut reader=capture(document).unwrap();
        for rect in [[241,241,53,49],[0,0,31,33],[257,19,31,33]] {
        let pixels=reader.read_region(rect).unwrap();
        let delta=pixels.iter().enumerate().flat_map(|(i,a)| {let b=after[((i as u32/rect[2]+rect[1])*641+i as u32%rect[2]+rect[0]) as usize];
            (0..4).map(move|c|((a[c]-b[c]).abs(),i,c,a[c],b[c]))})
            .max_by(|a,b|a.0.total_cmp(&b.0)).unwrap();
        assert!(delta.0<=2e-6,"Gaussian {name} crop versus graph translation={translation:?} rect={rect:?}: {delta:?}");
        let delta=pixels.iter().enumerate().flat_map(|(i,a)| {let b=native[((i as u32/rect[2]+rect[1])*641+i as u32%rect[2]+rect[0]) as usize];
            (0..4).map(move|c|((a[c]-b[c]).abs(),i,c,a[c],b[c]))})
            .max_by(|a,b|a.0.total_cmp(&b.0)).unwrap();
        assert!(delta.0<=2e-6,"Gaussian {name} crop versus native whole translation={translation:?} rect={rect:?}: {delta:?}");
        }
    }
    }
}

#[test]
fn snapshot_crops_restore_masked_native_material_and_selection_windows() {
    for color in [
        DocumentColor::default(),
        DocumentColor {
            space: RgbSpace::DisplayP3,
            depth: SampleDepth::U16,
        },
        DocumentColor {
            space: RgbSpace::ProPhoto,
            depth: SampleDepth::U16,
        },
    ] {
        for mask in 0..3 {
            let mut project = rich_document(color, mask);
            if mask==2 {
                let custom=project.scene().order().iter().copied().find(|handle|project.scene().effect(*handle)
                    .is_some_and(|effect|effect.program.id.as_ref()=="snapshot_material_blur")).unwrap();
                let mut blur=EffectInstance::new(crate::tests::fixture("gaussian_blur").program());
                blur.set("sigma",layer_core::EffectValue::Number(1.)).unwrap();
                set_effect(&mut project,custom,blur);
            }
            let (_full_renderer, full) = frame(&project);
            let mut project = if mask == 2 {
                roundtrip(&project)
            } else {
                project
            };
            // Viewing the mask area must not change snapshot artwork.
            project.working.inspect_mask=Some(paint_occurrence(&project));
            let mut reader =
                capture(project).unwrap();
            assert!(reader.renderer.scale_display.is_none());
            for rect in [
                [257, 19, 31, 33],
                [0, 0, 97, 79],
                [577, 325, 64, 64],
                [241, 241, 53, 49],
                [17, 300, 65, 33],
                [257, 19, 31, 33],
            ] {
                let pixels = reader.read_region(rect).unwrap();
                for y in 0..rect[3] {
                    for x in 0..rect[2] {
                        for c in 0..4 {
                            let actual = pixels[(y * rect[2] + x) as usize][c];
                            let expected = full[((y + rect[1]) * 641 + x + rect[0]) as usize][c];
                            assert!(
                                (actual - expected).abs() <= 2e-6,
                                "{color:?} mask={mask} rect={rect:?} ({x},{y}) c={c}: {actual} vs {expected}"
                            );
                        }
                    }
                }
                assert!(reader.renderer.scale_display.is_none());
                assert_eq!(reader.renderer.scene.as_ref().map_or(0, |scene| scene.retained_scale_bytes()[0]), 0);
                assert!(reader.renderer.selection_clip.storage_bytes() < 641 * 389 / 2);
            }
        }
    }
}

#[test]
fn snapshot_profiled_composite_rows_match_full_render_and_honor_budget_and_cancel() {
    let project = rich_document(
        DocumentColor {
            space: RgbSpace::ProPhoto,
            depth: SampleDepth::U16,
        },
        2,
    );
    let (_r, full) = frame(&project);
    let before = project.artwork.paint.iter().map(|(_,_,source)|source.raster.identity())
        .collect::<Vec<_>>();
    let mut reader =
        capture(project.clone()).unwrap();
    for depth in [SampleDepth::U8, SampleDepth::U16] {
        for space in [RgbSpace::Srgb, RgbSpace::DisplayP3] {
            for tiff in [false, true] {
                let target = SourceInterpretation {
                    channels: SourceChannels::Rgba,
                    depth,
                    profile: ColorProfile::Builtin(space),
                    profile_assumed: false,
                };
                let encoder = layer_color::WorkingEncoder::new(
                    reader.color().space,
                    &target,
                    Default::default(),
                )
                .unwrap();
                let mut expected = vec![0; full.len() * target.pixel_bytes()];
                encoder
                    .encode_premultiplied(&full, &mut expected, None, [0, 0])
                    .unwrap();
                let mut output = Cursor::new(Vec::new());
                if tiff {
                    reader.output().write_tiff(&mut output, &target, Default::default(), None)
                } else {
                    reader.output().write_png(&mut output, &target, Default::default(), None)
                }
                .unwrap();
                let result = decode(output.into_inner());
                assert_eq!(result.interpretation.depth, depth);
                let actual = raw_rows(&result);
                for (a, b) in actual
                    .chunks_exact(depth.bytes())
                    .zip(expected.chunks_exact(depth.bytes()))
                {
                    let sample = |v: &[u8]| {
                        if depth == SampleDepth::U8 {
                            v[0] as u16
                        } else {
                            u16::from_le_bytes(v.try_into().unwrap())
                        }
                    };
                    assert!(
                        sample(a).abs_diff(sample(b)) <= 1,
                        "profiled row mismatch {space:?} {depth:?} tiff={tiff}"
                    );
                }
            }
        }
    }
    assert_eq!(
        before,
        project.artwork.paint.iter().map(|(_,_,source)|source.raster.identity())
            .collect::<Vec<_>>()
    );
    reader.planned_pixel_bytes = 1;
    assert!(reader.read_region([0, 0, 17, 17]).is_err());
    assert!(reader.renderer.scale_display.is_none());
    reader.control().cancel();
    let mut out = Vec::new();
    assert!(
        reader
            .output().write_png(
                &mut out,
                &SourceInterpretation {
                    channels: SourceChannels::Rgba,
                    depth: SampleDepth::U16,
                    profile: Default::default(),
                    profile_assumed: false
                },
                Default::default(),
                None
            )
            .is_err()
    );
    assert!(out.is_empty());
}

#[test]
fn cancelled_snapshot_does_not_initialize_a_device_or_resolve_backing() {
    let control = CaptureControl::default();
    control.cancel();
    let result = gpu().capture_scene(source_document(DocumentColor::default(),[8,8]).snapshot(),SceneScope::All,control.clone());
    assert!(matches!(result, Err(GpuRasterError::Color(e)) if e.contains("cancelled")));
    assert_eq!(control.output_rows(), 0);
}

#[test]
fn snapshot_jpeg_applies_profile_and_linear_matte_before_lossy_encoding() {
    let project = source_document(
        DocumentColor {
            space: RgbSpace::ProPhoto,
            depth: SampleDepth::U16,
        },
        [33, 17],
    );
    let mut reader = capture(project).unwrap();
    for space in RgbSpace::ALL {
        let target = SourceInterpretation {
            channels: SourceChannels::Rgb,
            depth: SampleDepth::U8,
            profile: ColorProfile::Builtin(space),
            profile_assumed: false,
        };
        let matte = [0.25, 0.5, 0.75];
        let mut png = Vec::new();
        let expected_stats = reader
            .output().write_png(&mut png, &target, Default::default(), Some(matte))
            .unwrap();
        let mut jpeg = Vec::new();
        let actual_stats = reader
            .output().write_jpeg(&mut jpeg, &target, Default::default(), matte, 100)
            .unwrap();
        assert_eq!(expected_stats, actual_stats);
        let expected = decode(png);
        let actual = decode(jpeg);
        assert_eq!(actual.interpretation.channels, SourceChannels::Rgb);
        assert_eq!(actual.interpretation.depth, SampleDepth::U8);
        assert_eq!(
            layer_color::profile_bytes(&actual.interpretation.profile).unwrap(),
            layer_color::profile_bytes(&target.profile).unwrap()
        );
        let a = raw_rows(&expected);
        let b = raw_rows(&actual);
        let max = a.iter().zip(&b).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(
            max <= 4,
            "{space:?} JPEG quality 100 differs by {max} codes"
        );
    }
}

#[test]
fn snapshot_dither_is_repeatable_across_formats_and_keeps_master_and_identity_samples() {
    use layer_core::color::{OutputDither, OutputEncoding};
    let color = DocumentColor {
        space: RgbSpace::ProPhoto,
        depth: SampleDepth::U16,
    };
    let project = source_document(color, [513, 35]);
    let original = project.clone();
    let mut reader =
        capture(project.clone()).unwrap();
    let target = SourceInterpretation {
        channels: SourceChannels::Rgba,
        depth: SampleDepth::U8,
        profile: ColorProfile::Builtin(color.space),
        profile_assumed: false,
    };
    let options = OutputEncoding {
        dither: OutputDither::Stochastic8,
        ..Default::default()
    };
    let mut png = Vec::new();
    let mut repeated = Vec::new();
    let mut tiff = Cursor::new(Vec::new());
    let mut normal = Vec::new();
    let stats = reader.output().write_png(&mut png, &target, options, None).unwrap();
    assert_eq!(
        stats,
        reader
            .output().write_tiff(&mut tiff, &target, options, None)
            .unwrap()
    );
    assert_eq!(
        stats,
        reader
            .output().write_png(&mut repeated, &target, options, None)
            .unwrap()
    );
    assert_eq!(png, repeated);
    reader
        .output().write_png(&mut normal, &target, Default::default(), None)
        .unwrap();
    let dithered = raw_rows(&decode(png));
    let rounded = raw_rows(&decode(normal));
    assert_eq!(dithered, raw_rows(&decode(tiff.into_inner())));
    assert_ne!(dithered, rounded);
    for (a, b) in dithered.as_chunks::<4>().0.iter().zip(rounded.as_chunks::<4>().0.iter()) {
        assert_eq!(a[3], b[3]);
        assert!(a[..3].iter().zip(&b[..3]).all(|(a, b)| a.abs_diff(*b) <= 1));
    }
    assert_eq!(project, original);
    // Dithering never bypasses exact same-depth/source delivery to make noise.
    let project = source_document(
        DocumentColor {
            depth: SampleDepth::U8,
            ..color
        },
        [513, 35],
    );
    let source = project.scene().paint(paint_id(&project)).unwrap().base.as_ref().unwrap().image.storage().clone();
    let mut reader = capture(project).unwrap();
    let mut bytes = Vec::new();
    reader
        .output().write_png(&mut bytes, &source.interpretation, options, None)
        .unwrap();
    assert_eq!(raw_rows(&decode(bytes)), raw_rows(&source));
}

mod resized;

#[test]
fn flattened_copy_preserves_complete_composition_precision_extent_and_resolution() {
    let mut original = rich_document(
        DocumentColor {
            space: RgbSpace::ProPhoto,
            depth: SampleDepth::U16,
        },
        2,
    );
    original.artwork.compositions.get_mut(original.artwork.root).unwrap().resolution = Some(layer_core::ImageResolution::ppi(300));
    let (_, full) = frame(&original);
    let mut reader =
        capture(original.clone()).unwrap();
    let color = DocumentColor {
        space: RgbSpace::DisplayP3,
        depth: SampleDepth::U16,
    };
    let result = reader
        .flattened_document(color, Default::default(), 64 * 1024 * 1024)
        .unwrap();
    let copy = result.document;
    assert_eq!(copy.composition().color, color);
    assert_eq!(
        copy.composition().size,
        original.composition().size
    );
    assert_eq!(copy.composition().resolution, original.composition().resolution);
    assert_eq!(copy.scene().order().len(), 1);
    let source = copy.scene().paint(paint_id(&copy)).unwrap().base.as_ref().unwrap().image.storage();
    assert_eq!(copy.scene().paint(paint_id(&copy)).unwrap().base.as_ref().unwrap().policy, layer_core::authored::PaintBasePolicy::WorkingPixels);
    assert_eq!(source.resolution, original.composition().resolution);
    let encoder = layer_color::WorkingEncoder::new(
        original.composition().color.space,
        &source.interpretation,
        Default::default(),
    )
    .unwrap();
    let mut expected = vec![0; full.len() * 8];
    encoder
        .encode_premultiplied(&full, &mut expected, None, [0, 0])
        .unwrap();
    let actual = raw_rows(source);
    for (a, b) in actual.as_chunks::<2>().0.iter().zip(expected.as_chunks::<2>().0.iter()) {
        assert!(
            u16::from_le_bytes(*a)
                .abs_diff(u16::from_le_bytes(*b))
                <= 1
        );
    }
    let reopened = roundtrip(&copy);
    assert_eq!(
        raw_rows(reopened.scene().paint(paint_id(&reopened)).unwrap().base.as_ref().unwrap().image.storage()),
        actual
    );
    assert_eq!(reopened.composition().resolution, original.composition().resolution);
    reader.control().cancel();
    assert!(
        reader
            .flattened_document(color, Default::default(), 64 * 1024 * 1024)
            .is_err()
    );
}

#[test]
fn a_perspective_folding_beyond_the_stroke_resamples_only_the_stroke() {
    let mut document = Document::new(PortableId::random(), 2000, 1500, layer_core::DocumentNames {
        paint: "Stroke".into(), paper: "Paper".into(),
    });
    document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth = SampleDepth::F32;
    let paint = paint_id(&document);
    let color = document.composition().color;
    let rgba = [0.375_f32, 0.125, 0.0625, 1.];
    let mut data = RasterData::default();
    data.tiles.insert(TileKey { plane: RasterPlane::Color, coordinate: [0; 2] },
        RasterTile::backed(TileBlob::encode(color.paint_descriptor(), &rgba.into_iter().flat_map(f32::to_le_bytes).collect::<Vec<_>>().repeat(65536)).unwrap()));
    document.artwork.paint.get_mut(paint).unwrap().raster = RasterRevision::backed(data);
    refresh(&mut document);
    let stroke = layer_core::Rect { min: Point { x: 100., y: 100. }, max: Point { x: 160., y: 140. } };
    let map = layer_core::LayerPlacement::from_projective(layer_core::Projective::rect_to_quad(stroke,
        [[100., 100.], [160., 119.], [160., 121.], [100., 140.]].map(|[x, y]| Point { x, y })).unwrap());
    assert!(document.layer_transform_plan(SourceTarget::Paint(paint), &map, None, Default::default()).is_err());
    let plan = document.layer_transform_plan(SourceTarget::Paint(paint), &map, Some(stroke), Default::default()).unwrap();
    let origin = plan.targets[0].origin;
    let output = pollster::block_on(gpu().transform_pixels(plan, Default::default())).unwrap();
    document.apply(output).unwrap();
    let data = document.target_raster(SourceTarget::Paint(paint)).unwrap().wait_data().unwrap();
    let [x, y] = [110 - origin[0], 120 - origin[1]].map(|v| v as usize);
    let tile = data.tiles[&TileKey { plane: RasterPlane::Color, coordinate: [(x / 256) as u32, (y / 256) as u32] }].wait_backing().unwrap().decode_on_worker().unwrap();
    let start = ((y % 256) * 256 + x % 256) * 16;
    let pixel: [f32; 4] = std::array::from_fn(|channel| f32::from_le_bytes(tile[start + channel * 4..start + channel * 4 + 4].try_into().unwrap()));
    assert_eq!(pixel, rgba, "the stroke lands where the perspective puts it");
}

#[test]
fn projective_layer_transforms_keep_linked_coverage_paired_with_paint_and_source_handles() {
    let extent = [33, 17];
    let mut document = Document::new(PortableId::random(), extent[0], extent[1], layer_core::DocumentNames {
        paint: "Paired paint".into(), paper: "Paper".into(),
    });
    document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.depth = SampleDepth::F32;
    let paint = paint_id(&document);
    let owner = paint_occurrence(&document);
    let color = document.composition().color;
    let rgba = [0.375_f32, 0.125, 0.0625, 1.];
    let mut data = RasterData::default();
    data.tiles.insert(TileKey { plane: RasterPlane::Color, coordinate: [0; 2] },
        RasterTile::backed(TileBlob::encode(color.paint_descriptor(), &rgba.into_iter().flat_map(f32::to_le_bytes).collect::<Vec<_>>().repeat(65536)).unwrap()));
    document.artwork.paint.get_mut(paint).unwrap().raster = RasterRevision::backed(data);
    let coverage = document.artwork.coverage.next_handle();
    let mut mask = layer_core::CoverageSnapshot::reveal_all(coverage, extent, [0, 0]);
    mask.source.default_coverage = 0.;
    let mut data = RasterData::default();
    data.tiles.insert(TileKey { plane: RasterPlane::Mask, coordinate: [0; 2] },
        RasterTile::backed(TileBlob::encode(color.coverage_descriptor(), &16384_u16.to_le_bytes().repeat(65536)).unwrap()));
    mask.source.raster = RasterRevision::backed(data);
    assert_eq!(document.artwork.coverage.insert(PortableId::random(), mask.source).unwrap(), coverage);
    let occurrence = document.artwork.occurrences.get_mut(owner).unwrap();
    occurrence.mask = Some(mask.use_);
    refresh(&mut document);
    let mut map = layer_core::LayerPlacement::from_projective(layer_core::Projective::rect_to_quad(
        layer_core::Rect::from_extent(extent), [[4., 3.], [30., 5.], [29., 15.], [2., 14.]].map(|[x, y]| Point { x, y }),
    ).unwrap());
    map.interpolation = layer_core::Interpolation::Nearest;
    let plan = document.layer_transform_plan(SourceTarget::Paint(paint), &map, None, Default::default()).unwrap();
    assert_eq!(plan.targets[0].target, SourceTarget::Paint(paint));
    assert_eq!(plan.targets[0].paint, Some(paint));
    assert_eq!(plan.targets[0].coverage, Some(coverage));
    let output = pollster::block_on(gpu().transform_pixels(plan, Default::default())).unwrap();
    document.apply(output).unwrap();
    let bytes = |target, plane| {
        let data = document.target_raster(target).unwrap().wait_data().unwrap();
        data.tiles[&TileKey { plane, coordinate: [0; 2] }].wait_backing().unwrap().decode_on_worker().unwrap()
    };
    let offset = (8 * 256 + 10) as usize;
    let paint_bytes = bytes(SourceTarget::Paint(paint), RasterPlane::Color);
    let pixel: [f32; 4] = std::array::from_fn(|channel| {
        let start = offset * 16 + channel * 4;
        f32::from_le_bytes(paint_bytes[start..start + 4].try_into().unwrap())
    });
    assert_eq!(pixel, rgba);
    let mask_bytes = bytes(SourceTarget::Coverage(coverage), RasterPlane::Mask);
    assert_eq!(u16::from_le_bytes(mask_bytes[offset * 2..offset * 2 + 2].try_into().unwrap()), 16384);
    assert_eq!(document.scene().source_target(owner), Some(SourceTarget::Paint(paint)));
    assert_eq!(document.scene().mask(owner).unwrap().0.source, coverage);
}

#[test]
fn sparse_transform_capture_keeps_filter_edges_and_watercolor_metadata_without_empty_planes() {
    let mut document = Document::new(PortableId::random(), 1025, 769, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
    let paint = paint_id(&document);
    let color = document.composition().color;
    let mut data = RasterData { watercolor: Some(RasterWatercolor { wet_edge: 0.5, burnt_edge: 0.2, edge_width: 2. }), ..Default::default() };
    data.tiles.insert(TileKey { plane: RasterPlane::Color, coordinate: [1, 1] },
        RasterTile::backed(TileBlob::encode(color.paint_descriptor(), &[255, 0, 0, 255].repeat(65536)).unwrap()));
    document.artwork.paint.get_mut(paint).unwrap().raster = RasterRevision::backed(data.clone());
    refresh(&mut document);
    let maps = [Affine::translation(Point { x: 0.25, y: 0.25 }), Affine([0.55, 0.3, -0.2, 0.65, -180., -147.])];
    for (affine, interpolation) in maps.into_iter().flat_map(|affine|
        [layer_core::Interpolation::Nearest, layer_core::Interpolation::Linear, layer_core::Interpolation::Bicubic, layer_core::Interpolation::Lanczos].map(move |interpolation| (affine, interpolation))) {
        let map = layer_core::LayerPlacement { interpolation, ..layer_core::LayerPlacement::from_affine(affine) };
        let plan = document.layer_transform_plan(SourceTarget::Paint(paint), &map, None, Default::default()).unwrap();
        let entry = &plan.targets[0];
        let mut snapshot = gpu().capture_scene(plan.scene.clone(), SceneScope::Raw(entry.target), Default::default()).unwrap();
        snapshot.set_raw_plan(entry.clone());
        snapshot.extent = entry.extent;
        snapshot.offset = layer_core::offsets::point(entry.origin.map(|v| -v));
        snapshot.renderer.ensure_document_metadata(entry.extent, snapshot.scene.view().with_scope(&snapshot.scope).with_offset(snapshot.offset)).unwrap();
        assert_eq!(snapshot.raw_plan.as_ref().unwrap().planes(), [RasterPlane::Color]);
        assert_eq!(snapshot.renderer.native_edit.as_ref().unwrap().private_pipelines(color.depth, &snapshot.raw_plan.as_ref().unwrap().planes()).len(), 1);
        let coordinates = snapshot.raw_coordinates().unwrap();
        assert!(coordinates.len() < page_coordinates(PixelRect::full(entry.extent)).count() / 2, "{interpolation:?}: {coordinates:?}");
        let mut transformed = document.clone();
        transformed.apply(pollster::block_on(gpu().transform_pixels(plan.clone(), Default::default())).unwrap()).unwrap();
        let output = transformed.target_raster(SourceTarget::Paint(paint)).unwrap().wait_data().unwrap();
        assert_eq!(output.watercolor, data.watercolor);
        assert!(output.tiles.keys().all(|key| key.plane == RasterPlane::Color));
        for coordinate in page_coordinates(PixelRect::full(entry.extent)) {
            let region = page_rect(coordinate).intersect(PixelRect::full(entry.extent));
            let placements = snapshot.raw_plan.as_ref().unwrap().sources.clone();
            let mut accepted=None;
            let (tiles, capture) = pollster::block_on(snapshot.with_region_gpu([region.min_x(), region.min_y(), region.width(), region.height()], 8 * 1024 * 1024,
                |r, packet, _, encoder| {
                    let mut scene = r.scene.take().unwrap_or_else(|| scene::Scene::new(r).unwrap());
                    let result=(|| {
                        if accepted.is_none() {accepted=Some(scene.declare_raw_capture(r,packet,entry.capture_target(),&placements,coordinate)?.accept_query(r,Some(&scene),crate::residency::Class::Visible,crate::frame_demand::Allowance::Fresh)?);}
                        accepted.as_ref().unwrap().clone().track(encoder);
                        scene.capture_raw_tile(r,packet,coordinate,entry,&placements,encoder,accepted.as_mut().unwrap())
                    })();
                    r.scene = Some(scene); result
                })).unwrap();
            capture.finish().unwrap();
            let expected = tiles[0].1.wait_backing().unwrap().decode_on_worker().unwrap();
            let actual = output.tiles.get(&TileKey { plane: RasterPlane::Color, coordinate }).map(|tile| tile.wait_backing().unwrap().decode_on_worker().unwrap())
                .unwrap_or_else(|| vec![0; expected.len()]);
            assert!(actual == expected, "{interpolation:?}: {coordinate:?}, first difference {:?}", actual.iter().zip(&expected).position(|(a,b)| a != b));
        }
    }
}

#[test]
fn default_one_masks_keep_zero_tiles_and_skip_no_authored_coverage() {
    let gpu = WgpuRasterizer::new_native_headless(Default::default()).unwrap().snapshot_gpu();
    let mut document = Document::new(PortableId::random(), 769, 513, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
    let owner = paint_occurrence(&document);
    let handle = document.artwork.coverage.next_handle();
    let mut mask = layer_core::CoverageSnapshot::reveal_all(handle, [769, 513], [0; 2]);
    let mut data = RasterData::default();
    data.tiles.insert(TileKey { plane: RasterPlane::Mask, coordinate: [1, 1] },
        RasterTile::backed(TileBlob::encode(document.composition().color.coverage_descriptor(), &vec![0; document.composition().color.coverage_descriptor().byte_len([PAGE_SIZE; 2]).unwrap()]).unwrap()));
    mask.source.raster = RasterRevision::backed(data);
    document.artwork.coverage.insert(PortableId::random(), mask.source).unwrap();
    document.artwork.occurrences.get_mut(owner).unwrap().mask = Some(mask.use_);
    refresh(&mut document);
    let map = layer_core::LayerPlacement { interpolation: layer_core::Interpolation::Nearest, ..layer_core::LayerPlacement::from_affine(Affine::translation(Point { x: 256., y: 0. })) };
    let plan = document.layer_transform_plan(SourceTarget::Coverage(handle), &map, None, Default::default()).unwrap();
    let entry = &plan.targets[0];
    let mut snapshot = gpu.capture_scene(plan.scene.clone(), SceneScope::Raw(entry.target), Default::default()).unwrap();
    snapshot.set_raw_plan(entry.clone());
    snapshot.extent = entry.extent;
    snapshot.offset = layer_core::offsets::point(entry.origin.map(|v| -v));
    snapshot.renderer.ensure_document_metadata(entry.extent, snapshot.scene.view().with_scope(&snapshot.scope).with_offset(snapshot.offset)).unwrap();
    assert_eq!(snapshot.raw_plan.as_ref().unwrap().planes(), [RasterPlane::Mask]);
    assert_eq!(snapshot.raw_coordinates().unwrap().len(), page_coordinates(PixelRect::full(entry.extent)).count());
    assert_eq!(snapshot.renderer.native_edit.as_ref().unwrap().private_pipelines(document.composition().color.depth, &snapshot.raw_plan.as_ref().unwrap().planes()).len(), 1);
    let placements=snapshot.raw_plan.as_ref().unwrap().sources.clone();
    for coordinate in [[0, 0], [2, 1]] {
        let mut accepted=None;
        let region = page_rect(coordinate).intersect(PixelRect::full(entry.extent));
        let (tiles, capture) = pollster::block_on(snapshot.with_region_gpu([region.min_x(), region.min_y(), region.width(), region.height()], 8 * 1024 * 1024,
            |r, packet, _, encoder| {
                let mut scene = r.scene.take().unwrap_or_else(|| scene::Scene::new(r).unwrap());
                let result=(|| {
                        if accepted.is_none() {accepted=Some(scene.declare_raw_capture(r,packet,entry.capture_target(),&placements,coordinate)?.accept_query(r,Some(&scene),crate::residency::Class::Visible,crate::frame_demand::Allowance::Fresh)?);}
                        accepted.as_ref().unwrap().clone().track(encoder);
                        scene.capture_raw_tile(r,packet,coordinate,entry,&placements,encoder,accepted.as_mut().unwrap())
                    })();
                r.scene = Some(scene); result
            })).unwrap();
        capture.finish().unwrap();
        let bytes = tiles[0].1.wait_backing().unwrap().decode_on_worker().unwrap();
        assert!(bytes.iter().all(|&byte| byte == if coordinate == [0, 0] { 255 } else { 0 }), "default coverage and authored zeros stay distinct");
        assert!(snapshot.renderer.scene_pipelines.pipeline.iter().all(|p| !p.ready()), "raw mask sampling never uses composition pipelines");
    }
    document.apply(pollster::block_on(gpu.transform_pixels(plan, Default::default())).unwrap()).unwrap();
    let output = document.target_raster(SourceTarget::Coverage(handle)).unwrap().wait_data().unwrap();
    assert!(output.tiles.values().any(|tile| tile.wait_backing().unwrap().decode_on_worker().unwrap().iter().all(|&byte| byte == 0)));
}

#[test]
fn native_publication_recipes_are_reused_across_compatible_captures() {
    let mut gpu = gpu(); gpu.device.native_publication = Default::default();
    let mut document = Document::new(PortableId::random(), 33, 17, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
    let first = gpu.capture_scene(document.snapshot(), SceneScope::All, Default::default()).unwrap();
    let second = gpu.capture_scene(document.snapshot(), SceneScope::All, Default::default()).unwrap();
    assert_eq!(gpu.device.native_publication.lock().unwrap().len(), 1);
    document.artwork.compositions.get_mut(document.artwork.root).unwrap().color.space = RgbSpace::DisplayP3;
    let third = gpu.capture_scene(document.snapshot(), SceneScope::All, Default::default()).unwrap();
    assert_eq!(gpu.device.native_publication.lock().unwrap().len(), 1);
    first.control.cancel();
    assert!(!second.control.is_cancelled() && !third.control.is_cancelled());
}

#[test]
fn raw_paint_regions_restore_only_the_unfiltered_page() {
    let color = DocumentColor { depth: SampleDepth::F32, ..Default::default() };
    let mut document = Document::new(PortableId::random(), 3 * PAGE_SIZE, 3 * PAGE_SIZE,
        layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    document.artwork.compositions.get_mut(document.artwork.root).unwrap().color = color;
    hide_paper(&mut document);
    let paint = paint_id(&document);
    let target = SourceTarget::Paint(paint);
    let pixel = [0.25f32, 0.5, 0.75, 1.];
    let bytes: Vec<_> = pixel.into_iter().flat_map(f32::to_le_bytes).collect();
    let blob = Arc::new(TileBlob::encode(color.paint_descriptor(), &bytes.repeat((PAGE_SIZE * PAGE_SIZE) as usize)).unwrap());
    let mut data = RasterData::default();
    for y in 0..3 { for x in 0..3 {
        data.tiles.insert(TileKey { plane: RasterPlane::Color, coordinate: [x, y] }, RasterTile::backed_shared(blob.clone()));
    }}
    paint_mut(&mut document).base = None;
    paint_mut(&mut document).raster = RasterRevision::backed(data);
    refresh(&mut document);
    let mut reader = gpu().capture_scene(document.snapshot(), SceneScope::Raw(target), Default::default()).unwrap();
    let pixels = reader.read_region([PAGE_SIZE, PAGE_SIZE, PAGE_SIZE, PAGE_SIZE]).unwrap();
    assert_eq!(reader.resident[&target].tiles.len(), 1, "an unfiltered raw read must not restore its eight neighbors");
    assert_eq!(pixels.len(), (PAGE_SIZE * PAGE_SIZE) as usize);
    assert!(pixels.into_iter().all(|actual| actual == pixel));
    let mut composed = gpu().capture_scene(document.snapshot(), SceneScope::All, Default::default()).unwrap();
    let pixels = composed.read_region([PAGE_SIZE, PAGE_SIZE, PAGE_SIZE, PAGE_SIZE]).unwrap();
    assert_eq!(composed.resident[&target].tiles.len(), 9, "composition retains its existing page halo");
    assert!(pixels.into_iter().all(|actual| actual == pixel));
    let mut shifted = (*document.snapshot()).clone();
    shifted.offset = [0.5, 0.];
    let mut shifted = gpu().capture_scene(Arc::new(shifted), SceneScope::Raw(target), Default::default()).unwrap();
    let pixels = shifted.read_region([PAGE_SIZE, PAGE_SIZE, PAGE_SIZE, PAGE_SIZE]).unwrap();
    assert_eq!(shifted.resident[&target].tiles.len(), 9, "fractional evaluation offsets retain the existing halo");
    assert!(pixels.into_iter().all(|actual| actual == pixel));
    let request = layer_core::ContentBoundsRequest::new(&document, layer_core::ContentScope::Target(target));
    assert_eq!(pollster::block_on(gpu().content_bounds(request, Default::default())).unwrap(),
        layer_core::Rect::from_extent([3 * PAGE_SIZE; 2]));
}

fn gray_rough_paper(extent: [u32; 2]) -> Document {
    let mut document = Document::new(PortableId::random(), extent[0], extent[1], layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
    set_paper(&mut document, &[("texture", layer_core::EffectValue::Texture(layer_core::paper::built_in_paper("rough").unwrap().texture.clone())),
        ("color", layer_core::EffectValue::Color(layer_core::color::RgbColor::new(RgbSpace::Srgb, [0.6, 0.6, 0.6, 1.]).unwrap()))]);
    document
}
fn set_paper(document: &mut Document, values: &[(&str, layer_core::EffectValue)]) {
    let handle = document.scene().effect_handle(document.bottom_paper().unwrap()).unwrap();
    let application = document.artwork.effects.get(handle).unwrap();
    let mut draft = EffectInstance { program: application.program.clone(), values: application.values.clone() };
    for (key, value) in values { draft.set(key, value.clone()).unwrap(); }
    document.artwork.effects.get_mut(handle).unwrap().values = draft.values;
}
fn exported_green(document: &Document) -> Vec<i32> {
    let target = SourceInterpretation { channels: SourceChannels::Rgba, depth: SampleDepth::U8, profile: ColorProfile::Builtin(RgbSpace::Srgb), profile_assumed: false };
    let mut png = Vec::new();
    capture(roundtrip(document)).unwrap().output().write_png(&mut png, &target, Default::default(), None).unwrap();
    raw_rows(&layer_color::photo::read_photo(Cursor::new(png), crate::test_support::photo_limits()).unwrap()).as_chunks::<4>().0.iter().map(|p| i32::from(p[1])).collect()
}
fn presented_green(document: &Document) -> Vec<i32> {
    let document = &roundtrip(document);
    let [width, height] = document.composition().size;
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let view = layer_render::ViewState { width_px: width, height_px: height, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    crate::test_support::submit_settled(&mut r, layer_render::FramePacket { view, blend_space: document.composition().blend, ..packet(document.scene(), [width, height]) });
    let (texture, surface) = crate::create_target(&r.device, [width, height], wgpu::TextureFormat::Rgba8UnormSrgb, "relief canvas");
    let mut presenter = crate::ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb).unwrap();
    crate::test_support::prepare_lit_presenter(&r, &mut presenter);
    presenter.present(&r, &surface, view, [0., 0., 0., 1.]).unwrap();
    crate::layer_tests::page_bytes(&r, &texture).as_chunks::<4>().0.iter().map(|p| i32::from(p[1])).collect()
}
fn assert_canvas_matches_export(document: &Document, export: &[i32], label: &str) {
    let canvas = presented_green(document);
    let differing = canvas.iter().zip(export).filter(|(a, b)| a.abs_diff(**b) > 2).count();
    assert!(differing * 100 < export.len(), "{label}: the export matches the canvas, {differing} pixels differ");
}

#[test]
fn exports_light_the_paper_like_the_canvas_and_paint_hides_what_does_not_show_through() {
    use layer_core::{EffectValue::Number, paper::{RELIEF, THROUGH_PAINT}};
    let extent = [96, 64];
    for blend in layer_core::BlendSpace::ALL {
        let mut document = gray_rough_paper(extent);
        document.artwork.compositions.get_mut(document.artwork.root).unwrap().blend = blend;
        let mut builder = SourceBuilder::new(extent, SourceInterpretation { channels: SourceChannels::Rgba, depth: SampleDepth::U8,
            profile: ColorProfile::Builtin(RgbSpace::Srgb), profile_assumed: false }, 16 * 1024 * 1024).unwrap();
        for _ in 0..extent[1] {
            builder.push_row(&(0..extent[0]).flat_map(|x| [200, 60, 40, if x < 32 { 255 } else if x < 64 { 128 } else { 0 }]).collect::<Vec<u8>>()).unwrap();
        }
        paint_mut(&mut document).base = Some(layer_core::authored::PaintBase::new(Arc::new(builder.finish().unwrap()).into()));
        let flat = exported_green(&document);
        set_paper(&mut document, &[(RELIEF, Number(150.))]);
        let through = exported_green(&document);
        assert_canvas_matches_export(&document, &through, &format!("{blend:?} 100%"));
        set_paper(&mut document, &[(THROUGH_PAINT, Number(0.))]);
        let covered = exported_green(&document);
        let deviation = |pixels: &[i32], columns: std::ops::Range<usize>| {
            let rows = pixels.chunks_exact(extent[0] as usize).zip(flat.chunks_exact(extent[0] as usize));
            rows.flat_map(|(row, plain)| row[columns.clone()].iter().zip(&plain[columns.clone()]).map(|(a, b)| a.abs_diff(*b) as f32)).sum::<f32>()
                / (columns.len() * extent[1] as usize) as f32
        };
        assert!(deviation(&through, 0..32) > 1. && deviation(&through, 64..96) > 1., "{blend:?}: paint and paper show the relief at 100%");
        let tone = |pixels: &[i32]| pixels.chunks_exact(extent[0] as usize).flat_map(|row| &row[64..96]).sum::<i32>() as f32 / (32 * extent[1]) as f32;
        assert!((tone(&through) - tone(&flat)).abs() < 2., "{blend:?}: the relief keeps the paper's tone");
        assert!(deviation(&covered, 0..32) < 0.1, "{blend:?}: opaque paint hides it at 0%");
        assert!((deviation(&covered, 64..96) - deviation(&through, 64..96)).abs() < 0.1, "{blend:?}: bare paper keeps its relief");
        let half = deviation(&covered, 32..64) / deviation(&through, 32..64);
        assert!((0.3..0.7).contains(&half), "{blend:?}: half-covered paper shows half the relief: {half}");
        assert_canvas_matches_export(&document, &covered, &format!("{blend:?} 0%"));
        set_paper(&mut document, &[(THROUGH_PAINT, Number(40.))]);
        assert_canvas_matches_export(&document, &exported_green(&document), &format!("{blend:?} 40%"));
    }
}

#[test]
fn cancelling_a_native_snapshot_wakes_its_registered_decode_future() {
    struct Count(std::sync::atomic::AtomicUsize);
    impl std::task::Wake for Count {fn wake(self:Arc<Self>) {self.0.fetch_add(1,Ordering::Relaxed);}}
    let control=CaptureControl::default();let count=Arc::new(Count(Default::default()));
    *control.decode_wake.lock().unwrap()=Some(std::task::Waker::from(count.clone()));
    control.cancel();assert!(control.is_cancelled());
    assert_eq!(count.0.load(Ordering::Relaxed),1);
    control.cancel();assert_eq!(count.0.load(Ordering::Relaxed),1);
}

#[test]
fn cancelling_shared_capture_control_wakes_every_pending_snapshot_query() {
    use layer_core::{ArtworkQuery, ArtworkSource, ArtworkStatisticsRequest};
    use std::future::Future;
    use std::sync::atomic::AtomicUsize;
    use std::task::{Context, Poll, Wake, Waker};

    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) { self.0.fetch_add(1, Ordering::AcqRel); }
        fn wake_by_ref(self: &Arc<Self>) { self.0.fetch_add(1, Ordering::AcqRel); }
    }

    let reference = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let gpu = reference.snapshot_gpu();
    let make_pending_doc = || {
        let mut doc = Document::new(
            PortableId::random(),
            64,
            64,
            layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
        );
        let handles: Vec<_> = doc.artwork.paint.iter().map(|(h, _, _)| h).collect();
        for handle in handles {
            doc.artwork.paint.get_mut(handle).unwrap().raster = layer_core::raster::RasterRevision::pending();
        }
        Document::from_artwork(doc.artwork).unwrap()
    };
    let doc_a = make_pending_doc();
    let doc_b = make_pending_doc();
    let ready_root = layer_core::raster::RasterRevision::backed(Default::default());

    let control = CaptureControl::default();
    let decode_count = Arc::new(Count(AtomicUsize::new(0)));
    *control.decode_wake.lock().unwrap() = Some(Waker::from(decode_count.clone()));

    let wake_a = Arc::new(Count(AtomicUsize::new(0)));
    let waker_a = Waker::from(wake_a.clone());
    let mut cx_a = Context::from_waker(&waker_a);
    let wake_b = Arc::new(Count(AtomicUsize::new(0)));
    let waker_b = Waker::from(wake_b.clone());
    let mut cx_b = Context::from_waker(&waker_b);
    let wake_ready = Arc::new(Count(AtomicUsize::new(0)));
    let waker_ready = Waker::from(wake_ready);
    let mut cx_ready = Context::from_waker(&waker_ready);

    let req_a = ArtworkStatisticsRequest {
        query: ArtworkQuery::new(&doc_a, ArtworkSource::Visible),
        preview: false,
        selection: false,
        waveform: true,
    };
    let req_b = ArtworkStatisticsRequest {
        query: ArtworkQuery::new(&doc_b, ArtworkSource::Visible),
        preview: false,
        selection: false,
        waveform: true,
    };
    let mut fut_a = std::pin::pin!(gpu.artwork_statistics(req_a, control.clone()));
    let mut fut_b = std::pin::pin!(gpu.artwork_statistics(req_b, control.clone()));
    assert!(matches!(fut_a.as_mut().poll(&mut cx_a), Poll::Pending));
    assert!(matches!(fut_b.as_mut().poll(&mut cx_b), Poll::Pending));

    let ready_control = control.clone();
    let mut ready_fut = std::pin::pin!(ready_control.await_raster(&ready_root));
    assert!(matches!(ready_fut.as_mut().poll(&mut cx_ready), Poll::Ready(Ok(_))));

    control.cancel();
    assert_eq!(wake_a.0.load(Ordering::Acquire), 1, "first pending query must wake on shared control cancel");
    assert_eq!(wake_b.0.load(Ordering::Acquire), 1, "second pending query must wake on shared control cancel");
    assert_eq!(decode_count.0.load(Ordering::Acquire), 1, "decode_wake must remain intact for decoding");
    assert!(matches!(fut_a.as_mut().poll(&mut cx_a), Poll::Ready(Err(_))));
    assert!(matches!(fut_b.as_mut().poll(&mut cx_b), Poll::Ready(Err(_))));
}

#[cfg(not(target_arch="wasm32"))]
#[test]
fn a_retired_snapshot_returns_an_error_with_already_prepared_selection_pipelines() {
    let reference=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    assert_ne!(reference.adapter().get_info().device_type,wgpu::DeviceType::Cpu);
    let gpu=reference.snapshot_gpu();
    let document=Document::new(PortableId::random(),16,16,
        layer_core::DocumentNames {paint:"Paint".into(),paper:"Paper".into()});
    let mut snapshot=gpu.capture_scene(document.snapshot(),SceneScope::All,Default::default()).unwrap();
    pollster::block_on(snapshot.renderer.compilation.prepare_all(snapshot.renderer.selection_clip.pipelines())).unwrap();
    assert!(snapshot.renderer.selection_clip.pipelines().iter().all(|pipeline|pipeline.ready()));
    let selection=Arc::new(Selection::polygon(vec![Point{x:1.,y:1.},Point{x:15.,y:1.},Point{x:1.,y:15.}]).unwrap());
    reference.renderer_factory().retire_device_services().unwrap();
    crate::finish_shader_compiler_shutdown();
    let result=pollster::block_on(snapshot.selection_coverage_async(&selection,[0,0,16,16]));
    assert!(result.is_err(),"a terminally retired snapshot must return an error");
}

fn lit_paper_document(texture: Option<layer_core::TextureSource>, relief: f32) -> Document {
    let mut document = Document::new(PortableId::random(), 64, 64,
        layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() });
    let paper_occ = document.bottom_paper().unwrap();
    let paper_eh = document.scene().effect_handle(paper_occ).unwrap();
    let app = document.artwork.effects.get_mut(paper_eh).unwrap();
    let mut inst = EffectInstance { program: app.program.clone(), values: app.values.clone() };
    inst.set("texture", layer_core::EffectValue::Texture(texture)).unwrap();
    inst.set(layer_core::paper::RELIEF, layer_core::EffectValue::Number(relief)).unwrap();
    inst.set(layer_core::paper::THROUGH_PAINT, layer_core::EffectValue::Number(100.)).unwrap();
    app.values = inst.values;
    refresh(&mut document);
    document
}

fn sample_image_paper() -> layer_core::TextureSource { image_paper(PortableId::random(), |x, y| (x * 29 + y * 67) % 251) }

fn image_paper(id: PortableId, sample: impl Fn(u32, u32) -> u32) -> layer_core::TextureSource {
    let interpretation = SourceInterpretation {
        channels: SourceChannels::Gray,
        depth: SampleDepth::U8,
        profile: Default::default(),
        profile_assumed: false,
    };
    let mut builder = SourceBuilder::new([32, 32], interpretation, 1 << 20).unwrap();
    for y in 0..32 {
        builder.push_row(&(0..32).map(|x| sample(x, y) as u8).collect::<Vec<_>>()).unwrap();
    }
    let mut source = builder.finish().unwrap();
    source.resolution = Some(layer_core::ImageResolution::ppi(300));
    layer_core::TextureSource::Image(layer_core::Image::with_id(id, Arc::new(source)))
}

fn paper_binding(doc: &Document) -> layer_core::paper::PaperBinding {
    let view = doc.scene();
    let (sheet, _) = layer_core::paper::lit_paper(view).unwrap();
    let surface = layer_core::paper::surface(view, sheet).unwrap();
    layer_core::paper::PaperBinding { surface: Arc::new(surface), target_offset: [0; 2] }
}

#[test]
fn async_export_shades_lit_program_and_image_paper_matching_native() {
    let gpu = gpu();
    let cases = [
        ("program", layer_core::paper::built_in_paper("rough").unwrap().texture.clone()),
        ("image", Some(sample_image_paper())),
    ];
    for (label, texture) in cases {
        let lit_doc = lit_paper_document(texture.clone(), 150.);
        let flat_doc = lit_paper_document(texture, 0.);
        let binding = paper_binding(&lit_doc);
        let tile_id = paper::PaperTile::new(&binding.surface).unwrap().id(&binding.surface);

        let mut async_snap = pollster::block_on(SnapshotRenderer::construct_async(
            lit_doc.snapshot(), SceneScope::All, CaptureControl::default(), &gpu,
        )).unwrap();
        let mut async_pixels = Vec::new();
        pollster::block_on(async_snap.read_back_async(|(_, pixels)| async_pixels.extend(pixels))).unwrap();
        assert!(async_snap.renderer.papers.slope(&tile_id).is_some(), "{label}: async export must prepare paper slope");
        drop(async_snap);

        let mut native_snap = gpu.capture_scene(lit_doc.snapshot(), SceneScope::All, CaptureControl::default()).unwrap();
        native_snap.renderer.require_paper_slope(&binding, startup::OTHER).unwrap();
        let native_pixels = native_snap.read_band(0).unwrap().1;
        assert_eq!(async_pixels, native_pixels, "{label}: async export must match native shaded export");

        let mut flat_snap = pollster::block_on(SnapshotRenderer::construct_async(
            flat_doc.snapshot(), SceneScope::All, CaptureControl::default(), &gpu,
        )).unwrap();
        let mut flat_pixels = Vec::new();
        pollster::block_on(flat_snap.read_back_async(|(_, pixels)| flat_pixels.extend(pixels))).unwrap();
        assert_ne!(async_pixels, flat_pixels, "{label}: lit paper export must not flatten to unlit paper");
        assert!(!flat_snap.renderer.papers.requested(&tile_id), "{label}: unlit paper must not prepare slope");
        let (lo, hi) = async_pixels.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), p| (a.min(p[0]), b.max(p[0])));
        assert!(hi - lo > 0.01, "{label}: shaded paper must have visible tonal variation, got {lo}..{hi}");

        let mut unshaded = pollster::block_on(SnapshotRenderer::construct_async(
            lit_doc.snapshot(), SceneScope::All, CaptureControl::default(), &gpu,
        )).unwrap();
        unshaded.set_shade_paper(false);
        pollster::block_on(unshaded.prepare_scene_pipelines()).unwrap();
        assert!(!unshaded.renderer.papers.requested(&tile_id), "{label}: set_shade_paper(false) must skip paper bake");
    }
}

#[test]
fn shade_paper_export_errors_when_paper_slope_is_not_prepared() {
    let doc = lit_paper_document(layer_core::paper::built_in_paper("rough").unwrap().texture.clone(), 150.);
    let mut snapshot = capture(doc).unwrap();
    let view = snapshot.scene.view();
    let (source, _) = create_color_target(&snapshot.renderer.device, [16, 16], "unprepared paper source");
    let mut encoder = snapshot.renderer.device.create_command_encoder(&Default::default());
    let err = snapshot.renderer.shade_paper_export(view, &source, None, [0, 0], &mut encoder).unwrap_err();
    assert!(matches!(err, GpuRasterError::Effect(_)), "expected error when paper slope is missing, got {err:?}");
}

#[test]
fn async_paper_preparation_yields_in_small_steps_and_respects_cancel() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Poll, Wake, Waker};
    struct Count(AtomicUsize);
    impl Wake for Count { fn wake(self: Arc<Self>) { self.0.fetch_add(1, Ordering::AcqRel); } }

    let doc = lit_paper_document(layer_core::paper::built_in_paper("rough").unwrap().texture.clone(), 150.);
    let binding = paper_binding(&doc);
    let control = CaptureControl::default();
    let gpu = WgpuRasterizer::new_native_headless(Default::default()).unwrap().snapshot_gpu();
    let mut snapshot = gpu.capture_scene(doc.snapshot(), SceneScope::All, control.clone()).unwrap();
    let id = snapshot.renderer.papers.require(&snapshot.renderer.device, Some(&snapshot.renderer.compilation), &binding, startup::OTHER).unwrap();
    snapshot.renderer.papers.require_slope(&snapshot.renderer.device, Some(&snapshot.renderer.compilation), &id, startup::OTHER);
    let pipelines = snapshot.renderer.papers.slope_pipelines(&id);
    pollster::block_on(snapshot.renderer.compilation.prepare_all(pipelines.iter())).unwrap();

    let count = Arc::new(Count(AtomicUsize::new(0)));
    let waker = Waker::from(count.clone());
    let mut cx = Context::from_waker(&waker);
    let mut fut = std::pin::pin!(snapshot.renderer.prepare_paper_slope_async(&id, &control));
    assert!(matches!(fut.as_mut().poll(&mut cx), Poll::Pending), "paper preparation must yield instead of blocking synchronously");
    let before = count.0.load(Ordering::Acquire);
    control.cancel();
    assert!(count.0.load(Ordering::Acquire) > before, "cancel must wake pending paper preparation");
    assert!(matches!(
        fut.as_mut().poll(&mut cx),
        Poll::Ready(Err(GpuRasterError::Color(message))) if message == "Snapshot capture cancelled"
    ));
}
