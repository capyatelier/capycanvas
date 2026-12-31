use super::*;
#[path="transform_cancel_tests.rs"]
mod transform_cancel;
use layer_core::{Document, authored::PortableId};
use crate::layer_tests::placement::{paint_document, target, paint, paint_mut, occurrence_id, set_mask, reveal_all};

fn mask_target(document: &Document) -> SourceTarget {
    SourceTarget::Coverage(document.scene().occurrence(occurrence_id(document)).unwrap().mask.as_ref().unwrap().source)
}
fn mask_raster(document: &Document) -> &RasterRevision {
    document.target_raster(mask_target(document)).unwrap()
}
fn set_color(document: &mut Document, color: DocumentColor) {
    let root = document.artwork.root;
    document.artwork.compositions.get_mut(root).unwrap().color = color;
}
fn write_capture(capture: &layer_core::ArtworkCapture, bytes: &mut Vec<u8>) -> Result<(),String> {
    let cancelled = std::sync::atomic::AtomicBool::new(false);
    layer_core::package::codec::PreparedPackage::prepare(capture,None,&cancelled)?.write(bytes,&cancelled)
}
fn read_document(bytes: Vec<u8>) -> Document {
    let cancelled = std::sync::atomic::AtomicBool::new(false);
    let source = layer_core::package::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes))).unwrap();
    let layer_core::package::codec::OpenOutcome::Candidate {artwork,..} =
        layer_core::package::codec::open(source,Default::default(),&cancelled).unwrap() else {panic!("Expected editable native raster package")};
    let document = Document::from_artwork(artwork).unwrap();
    document.validate(Default::default()).unwrap();
    document
}
use layer_core::color::{SampleDepth, RgbSpace};
use layer_engine::{
    CanvasEngine, InputProducer, PenEvent, PenPhase, SampleFlags, ViewTransform,
    input_queue,
};
use layer_render::ViewState;
use crate::test_support::{flush_engine as flush, submit_encoded, view, wait_until};

impl NativeEdit {
    fn with_mode(r: &WgpuRasterizer, transfer: NativeTransfer, in_place: bool) -> Self {Self::with_admission(r,transfer,in_place)}
    pub(crate) fn pipelines(&self) -> impl Iterator<Item = &Deferred<wgpu::ComputePipeline>> {
        self.color.pipelines.iter().chain(&self.scalar.pipelines).chain(self.promoter.iter().flat_map(|p| p.pipelines.iter()))
    }
}
impl WgpuRasterizer {
    pub(crate) fn native_capture_on_gpu(adapter: wgpu::Adapter, device: PipelineDevice, queue: wgpu::Queue, color: DocumentColor) -> Result<Self, GpuRasterError> {
        Self::native_capture_on_factory(RendererFactory::with_device(adapter, &device, queue), device, color)
    }
}
fn stroke(
    engine: &mut CanvasEngine<WgpuRasterizer>,
    input: &mut InputProducer<PenEvent>,
    sequence: u64,
    x: f32,
) {
    for (i, phase) in [PenPhase::Down, PenPhase::Move, PenPhase::Up]
        .into_iter()
        .enumerate()
    {
        input
            .push(PenEvent { timestamp_ns: (sequence + i as u64) * 10_000_000, pressure: 0.37,
                    ..crate::test_support::pen(sequence + i as u64, phase, [x + i as f32 * 9., 80.], SampleFlags::PRIMARY) })
            .unwrap();
        flush(engine);
    }
}
fn layer_bytes(r: &mut WgpuRasterizer, id: SourceTarget) -> Vec<u8> {
    crate::test_support::layer_tile_bytes(r, id, [0; 2]).unwrap()
}
fn working(r: &WgpuRasterizer, id: SourceTarget) -> BTreeMap<TileKey, Vec<u8>> {
    r.raster_inputs(id,None,|_|true).unwrap()
        .0
        .into_iter()
        .map(|(key,pixels)| {
            let expected=r.current_raster_version(id,key.plane,key.coordinate).unwrap();
            let read=pixels.read(expected,None).unwrap();
            (key,crate::layer_tests::page_bytes(r,&read.value().texture))
        })
        .collect()
}
fn backing(root: &RasterRevision) -> BTreeMap<TileKey, Vec<u8>> {
    root.wait_data()
        .unwrap()
        .tiles
        .iter()
        .map(|(key, tile)| (*key, tile.wait_backing().unwrap().decode_on_worker().unwrap()))
        .collect()
}
fn engine(document: layer_core::Document) -> (InputProducer<PenEvent>, CanvasEngine<WgpuRasterizer>) {
    let r = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
    engine_on(document, r)
}
fn engine_on(mut document: layer_core::Document, r: WgpuRasterizer) -> (InputProducer<PenEvent>, CanvasEngine<WgpuRasterizer>) {
    if document.active_target().is_none() {
        document.working.occurrence = Some(occurrence_id(&document));
        document.working.target = Some(target(&document));
    }
    let (input, consumer) = input_queue(64);
    let mut engine =
        CanvasEngine::new(r, document, consumer, view([256; 2]), ViewTransform::IDENTITY).unwrap();
    let brush = layer_core::BrushSnapshot {
        color_rgba_linear: [0.012345, 0.234567, 0.678901, 0.12345],
        color_dynamics: layer_core::BrushColorDynamics {
            secondary_color_rgba_linear: [0.4, 0.18, 0.76, 0.23],
            stamp_hue_jitter: 0.17,
            stroke_saturation_jitter: 0.12,
            stamp_secondary_jitter: 0.37,
            ..Default::default()
        },
        ..Default::default()
    };
    engine.set_brush(brush).unwrap();
    flush(&mut engine);
    (input, engine)
}

#[test]
fn native_stroke_publication_keeps_prepared_reference_pages_and_matches_fresh_masks() {
    use layer_render::{CanvasRenderer, RegionEdges, RegionPreparation, RegionRefinement, RegionRequest, RegionSource};
    use crate::region_requests::tests::cached_pages;
    use crate::test_support::{receive_request, submit_settled};
    let extent=[4097,257];
    let mut document=Document::new(PortableId::random(),extent[0],extent[1],
        layer_core::DocumentNames {paint:"Reference".into(),paper:"Paper".into()});
    crate::layer_tests::placement::set_source(&mut document,layer_core::color::source::rgba8_source(extent,|x,y| {
        let outline=|[left,top,right,bottom]:[u32;4]|(left..right).contains(&x) && (top..bottom).contains(&y)
            && (x==left || x+1==right || y==top || y+1==bottom);
        let ink=(outline([80,32,2100,225]) && !(y==32 && (252..260).contains(&x)))
            || (outline([3300,32,3900,225]) && !(y==32 && (3596..3604).contains(&x)));
        [0,0,0,if ink {255}else{0}]
    }));
    let reference=occurrence_id(&document);
    let id=target(&document);
    let (mut input,mut live)=engine(document);
    live.set_view(view(extent),ViewTransform::IDENTITY);
    live.set_brush(layer_core::BrushSnapshot {diameter:16.,hardness:1.,opacity:1.,flow:1.,
        color_rgba_linear:[0.,0.,0.,1.],mappings:Arc::from([]),..layer_core::default_brush(layer_core::DefaultBrushPreset::GPen)}).unwrap();
    flush(&mut live);
    let prepare=|document:&Document|RegionPreparation {source:RegionSource::reference(document.snapshot(),reference).unwrap(),
        reference_count:None,paper:None,tolerance:0.,refinement:Default::default(),enclosed:false};
    let snapshot=live.document().snapshot();
    let preparation=prepare(live.document());
    let r=live.backend_mut();
    r.startup=Some(crate::startup::Startup::new(r.compilation.clone()).unwrap());
    r.shader_idle(true,true);
    r.prepare_regions(Some(&preparation));
    submit_settled(r,crate::test_support::packet(snapshot.view(),extent));
    let (seeds,classified,empty)=cached_pages(r);
    assert!(classified.is_some() && empty.is_empty());
    for (phase,(compacted,a,b)) in [(false,248.,2040.),(true,504.,1784.)].into_iter().enumerate() {
        let sequence=phase as u64*20+1;
        let before=live.document().target_raster(id).unwrap().clone();
        live.backend().shader_idle(false,false);
        stroke(&mut live,&mut input,sequence,a);
        let published=live.document().target_raster(id).unwrap();
        assert_ne!(*published,before);
        let pixels=published.wait_data().unwrap();
        let a_pages=[[(a as u32)/PAGE_SIZE,0],[(a as u32+18)/PAGE_SIZE,0]];
        for coordinate in a_pages {assert!(pixels.tiles.keys().any(|key|key.coordinate==coordinate));}
        let (retained_seeds,retained_classified,a_dirty)=cached_pages(live.backend());
        assert_eq!(retained_seeds,seeds);
        assert_eq!(retained_classified,classified);
        for coordinate in a_pages {assert!(a_dirty.contains(&coordinate));}
        let snapshot=live.document().snapshot();
        let preparation=prepare(live.document());
        let r=live.backend_mut();
        r.set_refine_chunk(Some(1_048_576.));
        r.prepare_regions(Some(&preparation));
        r.shader_idle(true,true);
        wait_until(format_args!("incremental compaction stage {compacted}"),|| {
            crate::test_support::submit_ready(r,crate::test_support::packet(snapshot.view(),extent)).unwrap();
            r.wait_idle().unwrap();
            let flood=&r.regions.as_ref().unwrap().flood;
            if flood.compaction_pending()!=Some(!compacted) {return Err(flood.compaction_pending());}
            Ok(())
        });
        r.shader_idle(false,false);
        let before=live.document().target_raster(id).unwrap().clone();
        stroke(&mut live,&mut input,sequence+10,b);
        let published=live.document().target_raster(id).unwrap();
        assert_ne!(*published,before);
        let pixels=published.wait_data().unwrap();
        let b_pages=[[(b as u32)/PAGE_SIZE,0],[(b as u32+18)/PAGE_SIZE,0]];
        for coordinate in b_pages {assert!(pixels.tiles.keys().any(|key|key.coordinate==coordinate));}
        assert_eq!(live.backend().regions.as_ref().unwrap().flood.compaction_pending(),Some(!compacted),
            "second stroke must preserve the incremental build, compacted={compacted}");
        let (retained_seeds,retained_classified,dirty)=cached_pages(live.backend());
        assert_eq!(retained_seeds,seeds);
        assert_eq!(retained_classified,classified);
        assert!(dirty.is_superset(&a_dirty));
        for coordinate in b_pages {assert!(dirty.contains(&coordinate));}
        assert!(dirty.len()<(extent[0].div_ceil(PAGE_SIZE)*extent[1].div_ceil(PAGE_SIZE)) as usize);
        let snapshot=live.document().snapshot();
        let preparation=prepare(live.document());
        let r=live.backend_mut();
        r.set_refine_chunk(None);
        r.prepare_regions(Some(&preparation));
        r.shader_idle(true,true);
        submit_settled(r,crate::test_support::packet(snapshot.view(),extent));
        let (retained_seeds,retained_classified,dirty)=cached_pages(r);
        assert_eq!(retained_seeds,seeds);
        assert_eq!(retained_classified,classified);
        assert!(dirty.is_empty());
        let mut fresh=WgpuRasterizer::new_native_headless(live.document().composition().color).unwrap();
        submit_settled(&mut fresh,crate::test_support::packet(snapshot.view(),extent));
        for edges in [RegionEdges::Exact,RegionEdges::LineMiddle,RegionEdges::GrowShrink(2)] {
            for position in [[120,128],[3600,128]] {
                let query=RegionRequest { trail: None, fill_areas: None, colour_mode: Default::default(), fill: None,source:preparation.source.clone(),reference_count:None,paper:None,enclosure:None,
                    contiguous:true,selection:None,request_id:91,position,tolerance:0.,
                    refinement:RegionRefinement {edges,..Default::default()},limit:None};
                let cached=receive_request(live.backend_mut(),query.clone());
                let rebuilt=receive_request(&mut fresh,query);
                assert_eq!((cached.pixels.bounds(),cached.pixels.words()),(rebuilt.pixels.bounds(),rebuilt.pixels.words()),"{edges:?} {position:?}");
                assert_eq!(cached.underfill.as_deref().map(|pixels|(pixels.bounds(),pixels.words())),
                    rebuilt.underfill.as_deref().map(|pixels|(pixels.bounds(),pixels.words())),"underfill {edges:?} {position:?}");
            }
        }
    }
}

#[test]
fn native_cache_limits_use_renderer_grants_without_a_synthetic_image_reserve() {
    let document=paint_document([256;2],"Cache grants");
    let mut r=crate::memory::memory_tests::legacy_scene_renderer(document.composition().color);
    crate::test_support::submit_published(&mut r,crate::test_support::packet(document.scene(),[256;2]));
    let grant=r.memory.display_grant();
    for resident in [0,grant/2,grant,grant.saturating_add(1)] {
        assert_eq!(r.image_pixel_budget(resident),grant.saturating_sub(resident));
    }
}

#[test]
fn native_half_float_multiply_brush_saturates_finite_output() {
    let mut document=paint_document([256;2],"Half float Multiply");
    set_color(&mut document,DocumentColor {space:RgbSpace::Srgb,depth:SampleDepth::F16});
    document.artwork.compositions.get_mut(document.artwork.root).unwrap().blend=layer_core::BlendSpace::Linear;
    let id=target(&document);
    let (mut input,mut live)=engine(document);
    live.append_raster_operation(id,layer_core::RasterOperation {placement:layer_core::Affine::IDENTITY,coverage:reveal_all([256;2],[0,0]),
        kind:layer_core::RasterOperationKind::Fill { edges: None, underfill: None, texture: Default::default(),color:[40000.,40000.,40000.,1.],alpha_locked:false}}).unwrap();
    flush(&mut live);
    let mut brush=layer_core::BrushSnapshot {color_rgba_linear:[2.,2.,2.,1.],diameter:64.,hardness:1.,opacity:1.,flow:1.,mappings:Arc::from([]),..Default::default()};
    brush.rendering.blend_mode=layer_core::BrushBlendMode::Multiply;
    live.set_brush(brush).unwrap();
    stroke(&mut live,&mut input,1,64.);
    flush(&mut live);
    let data=backing(&paint(live.document()).raster);
    assert!(data.values().any(|bytes|bytes.as_chunks::<8>().0.iter().any(|p|layer_core::color::hdr::decode_samples(SampleDepth::F16,p).unwrap()[0]==65504.)));
}

#[test]
fn native_half_float_exposure_bake_saturates_finite_output() {
    use crate::tests::native_effects::{empty_document,insert_effect};
    use layer_core::{Affine,EffectInstance,EffectValue,RasterOperation,RasterOperationKind,SceneScope,Point};
    let color=DocumentColor {space:RgbSpace::Srgb,depth:SampleDepth::F16};
    let mut document=paint_document([256;2],"Half float exposure");
    set_color(&mut document,color);
    document.artwork.compositions.get_mut(document.artwork.root).unwrap().blend=layer_core::BlendSpace::Linear;
    let id=target(&document);
    let (_,mut live)=engine(document);
    let mut members=empty_document([256;2],color);
    members.artwork.compositions.get_mut(members.artwork.root).unwrap().blend=layer_core::BlendSpace::Linear;
    let catalog=layer_core::bundled_effect_catalog();
    let mut exposure=EffectInstance::new(catalog.get("exposure").unwrap().program());
    exposure.set("exposure",EffectValue::Number(16.)).unwrap();
    insert_effect(&mut members,exposure);
    let mut white=EffectInstance::new(catalog.get("solid_color").unwrap().program());
    white.set("color",EffectValue::Color(layer_core::color::RgbColor::from_linear(color.space,[1.;4]).unwrap())).unwrap();
    insert_effect(&mut members,white);
    live.append_raster_operation(id,RasterOperation {placement:Affine::IDENTITY,coverage:reveal_all([256;2],[0,0]),
        kind:RasterOperationKind::Bake {scene:members.snapshot(),scope:SceneScope::Members(members.scene().order().to_vec().into()),offset:Point::default()}}).unwrap();
    flush(&mut live);
    let data=backing(&paint(live.document()).raster);
    assert!(!data.is_empty());
    for bytes in data.values() {
        for pixel in bytes.as_chunks::<8>().0 {assert_eq!(layer_core::color::hdr::decode_samples(SampleDepth::F16,pixel).unwrap(),[65504.,65504.,65504.,1.]);}
    }
}

#[test]
fn exposure_beyond_the_float_range_bakes_saturated_and_painting_continues() {
    use crate::tests::native_effects::{empty_document,insert_effect};
    use layer_core::{Affine,EffectInstance,EffectValue,RasterOperation,RasterOperationKind,SceneScope,Point};
    for (depth,largest) in [(SampleDepth::F16,65504.),(SampleDepth::F32,f32::MAX)] {
        let color=DocumentColor {space:RgbSpace::Srgb,depth};
        let mut document=paint_document([256;2],"Exposure overflow");
        set_color(&mut document,color);
        document.artwork.compositions.get_mut(document.artwork.root).unwrap().blend=layer_core::BlendSpace::Linear;
        let id=target(&document);
        let (mut input,mut live)=engine(document);
        let mut members=empty_document([256;2],color);
        members.artwork.compositions.get_mut(members.artwork.root).unwrap().blend=layer_core::BlendSpace::Linear;
        let catalog=layer_core::bundled_effect_catalog();
        let mut exposure=EffectInstance::new(catalog.get("exposure").unwrap().program());
        exposure.set("exposure",EffectValue::Number(10.)).unwrap();
        exposure.set("gamma",EffectValue::Number(0.1)).unwrap();
        insert_effect(&mut members,exposure);
        let mut bright=EffectInstance::new(catalog.get("solid_color").unwrap().program());
        bright.set("color",EffectValue::Color(layer_core::color::RgbColor::from_linear(color.space,[8.,8.,8.,1.]).unwrap())).unwrap();
        insert_effect(&mut members,bright);
        live.append_raster_operation(id,RasterOperation {placement:Affine::IDENTITY,coverage:reveal_all([256;2],[0,0]),
            kind:RasterOperationKind::Bake {scene:members.snapshot(),scope:SceneScope::Members(members.scene().order().to_vec().into()),offset:Point::default()}}).unwrap();
        flush(&mut live);
        let data=backing(&paint(live.document()).raster);
        assert!(!data.is_empty(),"{depth:?}");
        for bytes in data.values() {
            for pixel in bytes.chunks(if depth==SampleDepth::F16 {8} else {16}) {assert_eq!(layer_core::color::hdr::decode_samples(depth,pixel).unwrap(),[largest,largest,largest,1.],"{depth:?}");}
        }
        let baked=live.document().revision;
        stroke(&mut live,&mut input,1,64.);
        flush(&mut live);
        assert!(live.document().revision>baked,"{depth:?}: painting continues after the saturated bake");
    }
}

#[test]
fn partial_bakes_back_tiles_without_publishing_the_layer() {
    let mut document = layer_core::Document::new(PortableId::random(), 1280, 768, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    let root = document.artwork.root;
    document.artwork.compositions.get_mut(root).unwrap().blend = layer_core::BlendSpace::Perceptual;
    paint_mut(&mut document).base = Some(layer_core::authored::PaintBase::new((layer_core::color::source::rgba8_source([1280, 768], |x, y| {
        [(x % 256) as u8, (y % 256) as u8, ((x ^ y) % 256) as u8, 255]
    })).into()));
    let photo = occurrence_id(&document);
    let (_, mut engine) = engine(document);
    let pixels = |engine: &mut CanvasEngine<WgpuRasterizer>| {
        engine.backend_mut().readback_srgb_rgba8().unwrap()
    };
    let original = pixels(&mut engine);
    let filters = layer_core::SeparationFilters::new(layer_core::bundled_effect_catalog(), 8.).unwrap();
    let plan = engine.document().separation_plan(photo, &filters, ["Frequency Separation", "Low", "High"].map(std::sync::Arc::from)).unwrap();
    let low = plan.operations[0].0;
    engine.insert_with_operations(plan.edits, plan.operations, None).unwrap();
    wait_until("the low layer's bake must reach native backing", || {
        engine.render_frame().unwrap();
        if engine.backend().native_edit.as_ref().unwrap().backing.contains_key(&low) { Ok(()) } else { Err(()) }
    });
    let root = engine.document().target_raster(low).unwrap().clone();
    assert!(root.try_data().is_none());
    let r = engine.backend();
    let data = &r.native_edit.as_ref().unwrap().backing[&low];
    assert!(!data.tiles.is_empty() && data.tiles.len() < 15, "the first region has backing while the layer is incomplete");
    let (&key, tile) = data.tiles.iter().next().unwrap();
    let first = tile.wait_backing().unwrap().decode_on_worker().unwrap();
    flush(&mut engine);
    let data = root.wait_data().unwrap();
    assert_eq!(data.tiles.len(), 15);
    assert_eq!(data.tiles[&key].wait_backing().unwrap().decode_on_worker().unwrap(), first);
    let actual = pixels(&mut engine);
    assert!(actual.iter().zip(&original).all(|(a, b)| a.abs_diff(*b) <= 1), "High must use Low after its working pages are evicted");
    assert!(engine.undo().unwrap());
    flush(&mut engine);
    assert!(engine.redo().unwrap());
    flush(&mut engine);
    assert_eq!(engine.document().target_raster(low).unwrap().wait_data().unwrap().tiles.len(), 15);
    assert_eq!(pixels(&mut engine), actual);
}

#[test]
fn native_extended_fill_gradient_and_figure_pixels_survive_history_and_save() {
    use layer_core::{Affine, Figure, FigurePaint, FigureShape, RasterOperation, RasterOperationKind, Point};
    use layer_core::color::{RgbColor, f16};
    for space in RgbSpace::ALL {
        for depth in [SampleDepth::U8, SampleDepth::U16, SampleDepth::F16] {
            let color = DocumentColor { space, depth };
            let mut document = layer_core::Document::new(PortableId::random(), 384, 128, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
            set_color(&mut document,color);
            let id = target(&document);
            let (_, mut live) = engine(document);
            let empty = backing(&paint(live.document()).raster);
            let colors = if depth.is_float() {
                [[8., -0.125, 2., 0.625], [-0.25, 3., 0.5, 0.375]]
            } else {
                [[1., 0., 0., 0.625], [0., 1., 0.5, 0.375]].map(|p|
                    RgbColor::new(RgbSpace::DisplayP3, p).unwrap().linear_in(space).unwrap())
            };
            let start = Point { x: 64., y: 32. };
            let end = Point { x: 320., y: 96. };
            let mut kinds = vec![RasterOperationKind::Fill { edges: None, underfill: None, texture: Default::default(), color: colors[0], alpha_locked: false }];
            for (shape, reverse) in layer_core::GradientShape::ALL.into_iter().flat_map(|shape| [false, true].map(move |reverse| (shape, reverse))) {
                for transparent in [false, true] {
                    let mut colors = colors;
                    if transparent { colors[1][3] = 0.; }
                    kinds.push(RasterOperationKind::Gradient { texture: Default::default(), start, end, gradient: layer_core::GradientDefinition { stops: colors.into_iter().enumerate().map(|(i, rgba)| layer_core::GradientStop { position: i as f32, color: layer_core::color::RgbColor::from_linear(space, rgba).unwrap() }).collect(), interpolation: layer_core::ColorMixSpace::LinearRgb }, shape, reverse, opacity: 1., alpha_locked: false });
                }
            }
            kinds.push(RasterOperationKind::Figure(Figure {
                shape: FigureShape::Rectangle, paint: FigurePaint::Fill,
                start, end, width: 4., colors, alpha_locked: false, erase: false, symmetry: None,
            }));
            kinds.push(RasterOperationKind::Figure(Figure {
                shape: FigureShape::Rectangle, paint: FigurePaint::Both,
                start, end, width: 4., colors, alpha_locked: false, erase: false, symmetry: None,
            }));
            for kind in kinds {
                live.append_raster_operation(id, RasterOperation {
                    placement: Affine::IDENTITY,
                    coverage: reveal_all(live.document().composition().size, [0, 0]),
                    kind: kind.clone(),
                }).unwrap();
                flush(&mut live);
                let pixels = backing(&paint(live.document()).raster);
                assert_ne!(pixels, empty, "{color:?} {kind:?}");
                // Independent straight-linear reference, including both sides
                // of the 256px page boundary and outside the figure.
                for (x, y) in [(16, 64), (128, 64), (300, 64), (368, 64)] {
                    let expected = match &kind {
                        RasterOperationKind::Fill { color, .. } => *color,
                        RasterOperationKind::Gradient { gradient, shape, reverse, .. } => {
                            let a = gradient.stops[0].color.linear_in(space).unwrap();
                            let b = gradient.stops[1].color.linear_in(space).unwrap();
                            let p = [x as f64 + 0.5 - 64., y as f64 + 0.5 - 32.];
                            let projected = (p[0]*256. + p[1]*64.) / (256.*256. + 64.*64.);
                            let t = match shape {
                                layer_core::GradientShape::Radial => p[0].hypot(p[1]) / 256f64.hypot(64.),
                                layer_core::GradientShape::Reflected => projected.abs(),
                                layer_core::GradientShape::Linear => projected,
                            }.clamp(0.,1.);
                            let t = if *reverse {1.-t} else {t};
                            let alpha = (1.-t)*f64::from(a[3]) + t*f64::from(b[3]);
                            std::array::from_fn(|i| if i == 3 { alpha as f32 } else if alpha == 0. { 0. }
                                else { (((1.-t)*f64::from(a[i])*f64::from(a[3]) + t*f64::from(b[i])*f64::from(b[3])) / alpha) as f32 })
                        },
                        RasterOperationKind::Figure(f) => if (64..320).contains(&x) {
                            colors[usize::from(f.paint == FigurePaint::Both)]
                        } else { [0.; 4] },
                        _ => unreachable!(),
                    };
                    let key = TileKey { plane: layer_core::raster::RasterPlane::Color, coordinate: [x / 256, y / 256] };
                    let bpp = depth.bytes() * 4;
                    let offset = ((y % 256 * 256 + x % 256) as usize) * bpp;
                    let absent = vec![0; bpp];
                    let bytes = pixels.get(&key).map_or(absent.as_slice(), |p| &p[offset..offset+bpp]);
                    for i in 0..4 {
                        if depth == SampleDepth::F16 {
                            let actual = f16::from_bits(u16::from_le_bytes(bytes[2*i..2*i+2].try_into().unwrap()));
                            let reference = f16::from_f32(expected[i]);
                            assert_eq!(actual, reference, "{color:?} {kind:?} at {x},{y}/{i}");
                        } else {
                            let max = if depth == SampleDepth::U8 { 255. } else { 65535. };
                            let encoded = if i == 3 { f64::from(expected[i]) } else { space.encode(f64::from(expected[i])) };
                            let reference = (encoded.clamp(0., 1.)*max).round() as u16;
                            let actual = if depth == SampleDepth::U8 { u16::from(bytes[i]) }
                                else { u16::from_le_bytes(bytes[2*i..2*i+2].try_into().unwrap()) };
                            assert!(actual.abs_diff(reference) <= 1, "{color:?} {kind:?} at {x},{y}/{i}: {actual} vs {reference}");
                        }
                    }
                }
                assert!(live.undo().unwrap()); flush(&mut live);
                assert_eq!(backing(&paint(live.document()).raster), empty);
                assert!(live.redo().unwrap()); flush(&mut live);
                assert_eq!(backing(&paint(live.document()).raster), pixels);
                let capture = live.capture_artwork(0).unwrap();
                let mut bytes = Vec::new(); write_capture(&capture,&mut bytes).unwrap();
                let loaded = read_document(bytes);
                assert_eq!(loaded.composition().color, color);
                assert_eq!(backing(&paint(&loaded).raster), pixels);
                assert!(live.undo().unwrap()); flush(&mut live);
            }
        }
    }
}

#[test]
fn native_engine_paint_undo_save_reopen_and_device_replacement_share_canonical_samples() {
    for space in RgbSpace::ALL {
        for depth in [SampleDepth::U8, SampleDepth::U16, SampleDepth::F16, SampleDepth::F32] {
            let color = DocumentColor { space, depth };
            let mut document = layer_core::Document::new(PortableId::random(), 256, 256, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
            set_color(&mut document,color);
            let id = target(&document);
            let (mut input, mut live) = engine(document);
            stroke(&mut live, &mut input, 1, 60.);
            let first = paint(live.document()).raster.clone();
            let native_first = backing(&first);
            assert!(!native_first.is_empty(), "{color:?}");
            let working_first = layer_bytes(live.backend_mut(), id);
            stroke(&mut live, &mut input, 10, 68.);
            let second = paint(live.document()).raster.clone();
            let native_second = backing(&second);
            let working_second = layer_bytes(live.backend_mut(), id);
            assert_ne!(native_first, native_second, "{color:?}");
            assert!(live.undo().unwrap());
            flush(&mut live);
            assert_eq!(backing(&paint(live.document()).raster), native_first);
            assert_eq!(layer_bytes(live.backend_mut(), id), working_first, "undo {color:?}");
            assert!(live.redo().unwrap());
            flush(&mut live);
            assert_eq!(
                layer_bytes(live.backend_mut(), id),
                working_second,
                "redo {color:?}"
            );
            let capture = live.capture_artwork(0).unwrap();
            let mut bytes = Vec::new();
            write_capture(&capture,&mut bytes).unwrap();
            let loaded = read_document(bytes);
            assert_eq!(loaded.composition().color, color);
            let (mut reopened_input, mut reopened) = engine(loaded);
            let reopened_id = target(reopened.document());
            assert_eq!(
                backing(&paint(reopened.document()).raster),
                native_second
            );
            assert_eq!(
                layer_bytes(reopened.backend_mut(), reopened_id),
                working_second,
                "reopen {color:?}"
            );
            let next = live.document().next_stroke_id();
            for _ in reopened.document().next_stroke_id().0..next.0 { reopened.allocate_stroke_id(); }
            assert_eq!(reopened.document().next_stroke_id(), next);
            stroke(&mut live, &mut input, 20, 73.);
            stroke(&mut reopened, &mut reopened_input, 20, 73.);
            let third = backing(&paint(live.document()).raster);
            assert_eq!(
                third,
                backing(&paint(reopened.document()).raster),
                "continue {color:?}"
            );
            assert_eq!(layer_bytes(live.backend_mut(), id), layer_bytes(reopened.backend_mut(), reopened_id));
            let checkpoint = live.checkpoint();
            let before_recovery = layer_bytes(live.backend_mut(), id);
            let replacement = WgpuRasterizer::new_native_headless(color).unwrap();
            let retired = live.replace_backend(replacement).unwrap();
            retired.device.destroy();
            drop(retired);
            flush(&mut live);
            assert_eq!(live.checkpoint(), checkpoint);
            assert_eq!(backing(&paint(live.document()).raster), third);
            assert_eq!(
                layer_bytes(live.backend_mut(), id),
                before_recovery,
                "replacement {color:?}"
            );
            assert!(live.undo().unwrap());
            flush(&mut live);
            assert_eq!(backing(&paint(live.document()).raster), native_second);
        }
    }
}

#[test]
fn native_gpen_keeps_original_photo_pixels_in_touched_tiles() {
    use layer_core::color::{ColorProfile, source::*};
    for depth in [SampleDepth::U8, SampleDepth::U16] {
        for in_place in [false, true] {
            let mut document = layer_core::Document::new(PortableId::random(), 4353, 769, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
            set_color(&mut document,DocumentColor {space:RgbSpace::Srgb,depth});
            let paper = document.scene().order()[1];
            document.artwork.occurrences.get_mut(paper).unwrap().visible = false;
            let mut source = SourceBuilder::new(
                [4353, 769],
                SourceInterpretation {
                    channels: SourceChannels::Rgb,
                    depth: SampleDepth::U8,
                    profile: ColorProfile::Builtin(RgbSpace::Srgb),
                    profile_assumed: false,
                },
                32 * 1024 * 1024,
            )
            .unwrap();
            for _ in 0..769 {
                source.push_row(&[70, 140, 210].repeat(4353)).unwrap();
            }
            paint_mut(&mut document).base = Some(layer_core::authored::PaintBase::new((Arc::new(source.finish().unwrap())).into()));
            let (mut input, mut live) = engine(document);
            let r = live.backend_mut();
            let transfer = r.prepare_native_transfer(RgbSpace::Srgb).unwrap();
            r.native_edit = Some(NativeEdit::with_mode(r, transfer, in_place));
            pollster::block_on(r.compilation.prepare_all(r.native_edit.as_ref().unwrap().required_pipelines(r.document_color.depth))).unwrap();
            let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
            brush.color_rgba_linear = [1., 0., 0.7, 1. / 3.];
            live.set_brush(brush).unwrap();
            stroke(&mut live, &mut input, 1, 60.);
            let stored = backing(&paint(live.document()).raster);
            let tile = &stored[&TileKey {
                plane: RasterPlane::Color,
                coordinate: [0, 0],
            }];
            let stride = usize::from(depth.bits() / 8) * 4;
            let expected: Vec<u8> = match depth {
                SampleDepth::F16 | SampleDepth::F32 => unreachable!("SDR-only fixture"),
                SampleDepth::U8 => vec![70, 140, 210, 255],
                SampleDepth::U16 => [70u16, 140, 210, 255]
                    .into_iter()
                    .flat_map(|v| (v * 257).to_le_bytes())
                    .collect(),
            };
            assert_eq!(
                &tile[..stride],
                expected,
                "untouched corner {depth:?} in_place={in_place}"
            );
            for (i, pixel) in tile.chunks_exact(stride).enumerate() {
                assert!(
                    pixel[stride * 3 / 4..].iter().all(|v| *v == 255),
                    "photo alpha lost at pixel {i}: {depth:?} in_place={in_place}"
                );
            }
        }
    }
}

fn packet<'a>(layers: &'a Document, reset: bool) -> FramePacket<'a> {
    FramePacket { view: view([256; 2]), reset_layers: reset, ..crate::test_support::packet(layers.scene(), layers.composition().size) }
}
fn restored_fixture(r: &mut WgpuRasterizer) -> Document {
    let color = r.document_color();
    let mut layers = paint_document([256 * 17, 256], "many tiles");
    set_color(&mut layers,color);
    let mut data = RasterData { watercolor: Some(layer_core::raster::RasterWatercolor { wet_edge: 0.5, burnt_edge: 0.5, edge_width: 2. }), ..Default::default() };
    for plane in [
        RasterPlane::Color,
        RasterPlane::WatercolorWetness,
    ] {
        for x in 0..17 {
            let bytes: Vec<_> = (0..65536u32)
                .flat_map(|pixel| {
                    (0..plane.descriptor(color).channels).flat_map(move |channel| {
                        let value = if channel == 3 {
                            17
                        } else {
                            pixel.wrapping_mul(11 + x + channel as u32)
                        };
                        (value as u16)
                            .to_le_bytes()
                            .into_iter()
                            .take(color.depth.bytes())
                    })
                })
                .collect();
            data.tiles.insert(
                TileKey {
                    plane,
                    coordinate: [x, 0],
                },
                RasterTile::backed(TileBlob::encode(plane.descriptor(color), &bytes).unwrap()),
            );
        }
    }
    let mask_data = RasterData {
        tiles: data
            .tiles
            .iter()
            .filter(|(key, _)| key.plane == RasterPlane::WatercolorWetness)
            .map(|(key, tile)| {
                (
                    TileKey {
                        plane: RasterPlane::Mask,
                        coordinate: key.coordinate,
                    },
                    tile.clone(),
                )
            })
            .collect(),
        watercolor: None,
    };
    let mut mask = reveal_all(layers.composition().size, Default::default());
    mask.source.raster = RasterRevision::backed(mask_data);
    set_mask(&mut layers,mask);
    paint_mut(&mut layers).raster = RasterRevision::backed(data);
    crate::test_support::submit_ready(r, packet(&layers, true)).unwrap();
    r.wait_idle().unwrap();
    restore_working_pages(r, &layers);
    r.frame_pace.pin_finish_cost(crate::frame_pace::FinishKind::StampMerge, 0.01);
    r.frame_pace.pin_finish_cost(crate::frame_pace::FinishKind::NativeCapture, 0.01);
    layers
}
fn rewrite_native_inputs(r:&mut WgpuRasterizer,id:SourceTarget) {
    let (inputs,_)=r.raster_inputs(id,None,|_|true).unwrap();
    let mut commands=submission::CommandEncoder::new(&r.device,&Default::default());
    let receipt=commands.submission();
    let mut scratch=std::collections::HashMap::new();
    let mut allocations=Vec::new();
    for (key,mut pixels) in inputs {
        let intent=r.raster_intent(id,key.plane,key.coordinate).unwrap();
        let source=pixels.read(intent.version(),Some(&receipt)).unwrap().value().texture.clone();
        let format=source.format();
        let temporary=scratch.entry(format).or_insert_with(|| {
            let bytes=u64::from(format.block_copy_size(None).unwrap())*u64::from(PAGE_SIZE).pow(2);
            allocations.push(r.admit_raster_working(bytes,crate::frame_demand::Allowance::Fresh).unwrap());
            r.device.create_texture(&wgpu::TextureDescriptor {
                label:Some("native publication fixture rewrite"),size:source.size(),mip_level_count:1,sample_count:1,
                dimension:wgpu::TextureDimension::D2,format,
                usage:wgpu::TextureUsages::COPY_SRC|wgpu::TextureUsages::COPY_DST,view_formats:&[],
            })
        });
        commands.copy_texture_to_texture(source.as_image_copy(),temporary.as_image_copy(),source.size());
        let write=pixels.write(&intent,&receipt).unwrap();
        commands.copy_texture_to_texture(temporary.as_image_copy(),write.value().texture.as_image_copy(),source.size());
        let written=write.publish(layer_core::raster::ContentName::fresh());
        r.record_raster_write(id,written).unwrap();
    }
    commands.retain_resources();
    commands.on_submitted_work_done(move||drop(allocations));
    commands.submit(&r.queue);
}
fn rewrite_working(r:&mut WgpuRasterizer,layers:&mut Document) {
    for id in [target(layers),mask_target(layers)] {rewrite_native_inputs(r,id);}
    paint_mut(layers).raster=RasterRevision::pending();
    let mask=mask_target(layers);*layers.target_raster_mut(mask).unwrap()=RasterRevision::pending();
}
fn reconcile(r:&mut WgpuRasterizer,frame:FramePacket<'_>,plans:&[Vec<BrushTile>]) {
    crate::test_support::prepare_raster(r,|r| {
        if !r.prepare_raster_outputs(frame,plans) {return Err(GpuRasterError::NotReady);}
        r.reconcile_rasters(frame,false,plans).map(drop)
    }).unwrap();
}
fn contact_style() -> layer_render::DabStyle {
    layer_render::DabStyle { contact: Some(Default::default()), ..crate::tests::test_style(BrushExecution::Dry) }
}
fn contact_batch(target: SourceTarget) -> layer_render::DabBatch {
    layer_render::DabBatch { style: contact_style(), ..crate::layer_tests::batch(target) }
}
fn restore_working_pages(r:&mut WgpuRasterizer,layers:&Document) {
    let extent=layers.composition().size;
    let dabs:Vec<_>=page_coordinates(PixelRect::full(extent)).map(|coordinate| {
        let [x,y]=coordinate.map(|at|(at*PAGE_SIZE+PAGE_SIZE/2) as f32);
        layer_render::Dab {center:layer_core::Point {x,y},..crate::layer_tests::dab([1.;4])}
    }).collect();
    let damage=dabs.iter().copied().map(layer_render::Dab::bounds).fold(layer_core::Rect::EMPTY,layer_core::Rect::union);
    let batches=[target(layers),mask_target(layers)].map(|id|layer_render::DabBatch {dab_count:dabs.len() as u32,damage,..contact_batch(id)});
    let frame=FramePacket {dabs:&dabs,dab_batches:&batches,..packet(layers,false)};
    let plans=brush_tiles::plan_packet(frame,|id|frame.scene.target_extent(id)).unwrap();
    reconcile(r,frame,&plans);
}

#[test]
fn native_commit_reuses_scratch_across_color_and_coverage_chunks_without_changing_codes() {
    let color = DocumentColor {
        space: RgbSpace::ProPhoto,
        depth: SampleDepth::U16,
    };
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut layers = restored_fixture(&mut r);
    let before = backing(&paint(&layers).raster);
    let mask_before = backing(mask_raster(&layers));
    let scratch = r.native_edit.as_ref().unwrap().storage_bytes();
    for _ in 0..3 {
        rewrite_working(&mut r, &mut layers);
        wait_until("the raster must become ready", || r.raster_ready().then_some(()).ok_or(()));
        crate::test_support::submit_ready(&mut r, packet(&layers, false)).unwrap();
        assert_eq!(backing(&paint(&layers).raster), before);
        assert_eq!(
            backing(mask_raster(&layers)),
            mask_before
        );
        assert_eq!(r.native_edit.as_ref().unwrap().storage_bytes(), scratch);
    }
    // An unchanged pending revision reuses every backing ticket, with no copies.
    let previous = paint(&layers).raster.wait_data().unwrap();
    paint_mut(&mut layers).raster = RasterRevision::pending();
    wait_until("the raster must become ready", || r.raster_ready().then_some(()).ok_or(()));
    crate::test_support::submit_ready(&mut r, packet(&layers, false)).unwrap();
    let current = paint(&layers).raster.wait_data().unwrap();
    assert!(
        current
            .tiles
            .iter()
            .all(|(key, tile)| tile.same_capture(&previous.tiles[key]))
    );
}

fn set_pixel(r: &WgpuRasterizer, texture: &wgpu::Texture, values: &[f32]) {
    r.queue.write_texture(
        texture.as_image_copy(),
        &values
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>(),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: None,
            rows_per_image: None,
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
}

fn assert_native_bytes(actual:&[u8],expected:&[u8],context:&str) {
    assert_eq!(actual.len(),expected.len(),"{context} byte length");
    let differing=actual.iter().zip(expected).filter(|(a,b)|a!=b).count();
    let first=actual.iter().zip(expected).position(|(a,b)|a!=b);
    assert_eq!(differing,0,"{context} differing bytes={differing} first={first:?}");
}

#[test]
fn publication_matches_independent_native_encoding_at_every_depth() {
    use crate::native_tiles::NativeTileEncoder;
    use crate::test_support::{page_texture,upload_page};
    for depth in [SampleDepth::U8,SampleDepth::U16,SampleDepth::F16,SampleDepth::F32] {
        for space in RgbSpace::ALL {
            let color=DocumentColor {space,depth};
            let mut r=WgpuRasterizer::new_native_headless(color).unwrap();
            let image=page_texture(&r,wgpu::TextureFormat::Rgba32Float);
            let canonical=page_texture(&r,wgpu::TextureFormat::Rgba32Float);
            let output=page_texture(&r,match depth {SampleDepth::U8=>wgpu::TextureFormat::Rgba8Uint,
                SampleDepth::F32=>wgpu::TextureFormat::Rgba32Uint,_=>wgpu::TextureFormat::Rgba16Uint});
            let pixels=(0..65536).map(|i| {
                let alpha=[0.,1e-30,1e-8,1./65536.,0.37,0.5,1.][i%7];
                if alpha==0. {[1e30,-1e20,3e10,0.]}
                else {let rgb=if depth==SampleDepth::F16 {[-65536.,65536.,f32::MAX]} else if depth.is_float() {[-2.00001,3.012345,10000.125]} else {[-1.,0.1234567,3.]};
                    [rgb[0]*alpha,rgb[1]*alpha,rgb[2]*alpha,alpha]}
            }).flat_map(|pixel|pixel.into_iter().flat_map(f32::to_le_bytes)).collect::<Vec<_>>();
            upload_page(&r,&image,&pixels);
            let transfer=r.prepare_native_transfer(space).unwrap();
            let independent=NativeTileEncoder::with_device(&r.device);
            pollster::block_on(r.compilation.prepare_all(&independent.pipelines)).unwrap();
            let batch=independent.prepare(&r.device,&[NativeTileRequest {working:&image,canonical:&canonical,
                encoded:&output,transfer:&transfer,
                depth,alpha:color.paint_descriptor().alpha,region:[0,0,256,256]}],&mut Default::default()).unwrap();
            let mut commands=r.device.create_command_encoder(&Default::default());
            {let mut pass=commands.begin_compute_pass(&Default::default());independent.encode(&mut pass,&batch);}
            r.queue.submit([commands.finish()]);
            let expected=crate::layer_tests::page_bytes(&r,&output);
            let expected_working=crate::layer_tests::page_bytes(&r,&canonical);
            for in_place in [false,true] {
                upload_page(&r,&image,&pixels);
                let transfer=r.prepare_native_transfer(space).unwrap();
                r.native_edit=Some(NativeEdit::with_mode(&r,transfer,in_place));
                pollster::block_on(r.compilation.prepare_all(r.native_edit.as_ref().unwrap().required_pipelines(r.document_color.depth))).unwrap();
                let tile=RasterTile::pending(color.paint_descriptor());
                let capture=submit_encoded(&mut r,|r,commands|r.encode_private_tiles(vec![(image.clone(),tile.clone())],commands).unwrap());
                capture.finish().unwrap();
                let context=format!("{depth:?} {space:?} in_place={in_place}");
                assert_native_bytes(&tile.wait_backing().unwrap().decode_on_worker().unwrap(),&expected,&context);
                assert_native_bytes(&crate::layer_tests::page_bytes(&r,&image),&expected_working,&context);
            }
        }
    }
}

#[test]
fn snapshot_capture_keeps_private_samples_and_allocates_only_its_batch() {
    use crate::test_support::page_texture;
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    r.snapshot_worker = true;
    let transfer = r.prepare_native_transfer(r.document_color().space).unwrap();
    r.native_edit = Some(NativeEdit::with_mode(&r, transfer, false));
    let pipelines=r.native_edit.as_ref().unwrap().private_pipelines(r.document_color.depth,
        &[RasterPlane::Color,RasterPlane::WatercolorWetness,RasterPlane::Mask]);
    pollster::block_on(r.compilation.prepare_all(&pipelines)).unwrap();
    let mut inputs = Vec::new();
    for plane in [RasterPlane::Color, RasterPlane::WatercolorWetness, RasterPlane::Mask] {
        let texture = page_texture(&r, if plane == RasterPlane::Color { wgpu::TextureFormat::Rgba32Float } else { wgpu::TextureFormat::R32Float });
        set_pixel(&r, &texture, if plane == RasterPlane::Color { &[0.01234567, 0.2345678, 0.7890123, 1.] } else { &[0.1234567] });
        inputs.push((texture, RasterTile::pending(plane.descriptor(r.document_color()))));
    }
    let before = inputs.iter().map(|(texture, _)| crate::layer_tests::page_bytes(&r, texture)).collect::<Vec<_>>();
    let scratch = |r: &WgpuRasterizer| r.native_edit.as_ref().unwrap().colors.iter().chain(&r.native_edit.as_ref().unwrap().scalars).cloned().collect::<Vec<_>>();
    assert!(scratch(&r).is_empty());
    for repetition in 0..2 {
        let capture = submit_encoded(&mut r, |r, commands| r.encode_private_tiles(inputs.iter().map(|(texture, tile)| (texture.clone(), RasterTile::pending(tile.descriptor()))).collect(), commands).unwrap());
        capture.finish().unwrap();
        for ((texture, _), expected) in inputs.iter().zip(&before) { assert_native_bytes(&crate::layer_tests::page_bytes(&r, texture), expected, "private snapshot samples"); }
        assert_eq!(scratch(&r).len(), 3, "capture {repetition} needs one color and two scalar candidates");
        assert!(r.native_edit.as_ref().unwrap().promoter.as_ref().unwrap().pipelines.iter().all(|p| !p.ready()), "private snapshots do not compile promotion");
    }
}

#[test]
fn late_invalid_color_or_scalar_publishes_defined_values_with_its_siblings() {
    use crate::test_support::page_texture;
    for depth in [SampleDepth::U8,SampleDepth::U16,SampleDepth::F16,SampleDepth::F32] {
        for in_place in [false,true] {for scalar_failure in [false,true] {
            let color=DocumentColor {space:RgbSpace::DisplayP3,depth};
            let mut r=WgpuRasterizer::new_native_headless(color).unwrap();
            let transfer=r.prepare_native_transfer(color.space).unwrap();
            r.native_edit=Some(NativeEdit::with_mode(&r,transfer,in_place));
            pollster::block_on(r.compilation.prepare_all(r.native_edit.as_ref().unwrap().required_pipelines(r.document_color.depth))).unwrap();
            let mut inputs=(0..17).map(|_|(page_texture(&r,wgpu::TextureFormat::Rgba32Float),
                RasterTile::pending(color.paint_descriptor()))).collect::<Vec<_>>();
            set_pixel(&r,&inputs[0].0,&[0.01234567,0.2345678,0.7890123,1.]);
            if scalar_failure {
                let scalar=page_texture(&r,wgpu::TextureFormat::R32Float);
                set_pixel(&r,&scalar,&[-0.25]);
                inputs.push((scalar,RasterTile::pending(color.coverage_descriptor())));
            } else {set_pixel(&r,&inputs[16].0,&[f32::NAN,0.,0.,1.]);}
            let bad=inputs.last().unwrap().0.clone();
            let tickets=inputs.iter().map(|(_,tile)|tile.clone()).collect::<Vec<_>>();
            let capture=submit_encoded(&mut r,|r,commands|r.encode_private_tiles(inputs,commands).unwrap());
            let context=format!("{depth:?} in_place={in_place} scalar_failure={scalar_failure}");
            capture.finish().unwrap();
            assert!(tickets.iter().all(|tile|tile.wait_backing().is_ok()),"{context}: every sibling publishes");
            let stored=tickets.last().unwrap().wait_backing().unwrap().decode_on_worker().unwrap().to_vec();
            assert!(stored[..if scalar_failure {2} else {depth.bytes()*3}].iter().all(|byte|*byte==0),"{context}: invalid sample stores as zero");
            assert!(crate::layer_tests::page_bytes(&r,&bad).as_chunks::<4>().0.iter().all(|v|f32::from_le_bytes(*v).is_finite()),"{context}: invalid working page");
        }}
    }
}

#[test]
fn mixed_tracking_marks_only_actual_canonical_changes() {
    use crate::test_support::page_texture;
    for in_place in [false,true] {
        let color=DocumentColor {depth:SampleDepth::U16,..Default::default()};
        let mut r=WgpuRasterizer::new_native_headless(color).unwrap();
        let transfer=r.prepare_native_transfer(color.space).unwrap();
        r.native_edit=Some(NativeEdit::with_mode(&r,transfer,in_place));
        pollster::block_on(r.compilation.prepare_all(r.native_edit.as_ref().unwrap().required_pipelines(r.document_color.depth))).unwrap();
        let pages=(0..2).map(|_|page_texture(&r,wgpu::TextureFormat::Rgba32Float)).collect::<Vec<_>>();
        for page in &pages {set_pixel(&r,page,&[0.01234567,0.2345678,0.7890123,1.]);}
        let side=4u32;
        let flags=r.device.create_buffer(&wgpu::BufferDescriptor {label:Some("native canonical changed cells"),
            size:16+u64::from(256/side).pow(2)*4,usage:wgpu::BufferUsages::STORAGE|wgpu::BufferUsages::COPY_SRC|wgpu::BufferUsages::COPY_DST,mapped_at_creation:false});
        r.queue.write_buffer(&flags,0,[side,1,0,0].map(u32::to_le_bytes).as_flattened());
        for expected in [1u32,0u32] {
            let pending:std::collections::VecDeque<_>=pages.iter().enumerate()
                .map(|(index,page)|NativeInput::Private {texture:page.clone(),tile:RasterTile::pending(color.paint_descriptor()),canonical:None,changes:(index==1).then(||flags.clone())}).collect();
            let mut job=r.native_capture_job(NativeFrame {capture:None,publications:Vec::new(),canonical_pages:Vec::new()},pending,None).unwrap();
            submit_encoded(&mut r,|r,commands| {
                commands.clear_buffer(&flags,16,None);
                while r.step_native_rasters(&mut job,commands,MAX_BATCH_TILES).unwrap().is_some() {}
            });
            job.frame.capture.take().unwrap().finish().unwrap();
            let bytes=pollster::block_on(crate::local_tone::read_buffer_async(&r.device,&r.queue,&flags)).unwrap();
            let values=bytes[16..].as_chunks::<4>().0;
            assert_eq!(u32::from_le_bytes(values[0]),expected,"in_place={in_place} canonical flag");
            assert!(values[1..].iter().all(|cell|*cell==[0;4]),"only the changed native cell is marked");
        }
    }
}

#[test]
fn invalid_late_color_or_mask_publishes_defined_values_and_painting_continues() {
    for mask_failure in [false, true] {
        let color = DocumentColor {
            space: RgbSpace::DisplayP3,
            depth: SampleDepth::U16,
        };
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut layers = restored_fixture(&mut r);
        let (id, plane, bad) = if mask_failure {
            (mask_target(&layers), RasterPlane::Mask, crate::test_support::mask_texture(&r,mask_target(&layers),[16,0]).clone())
        } else {
            (target(&layers), RasterPlane::Color, r.read_layer_color(target(&layers),[16,0],&r.current_raster_version(target(&layers),RasterPlane::Color,[16,0]).unwrap(),None).unwrap().value().texture.clone())
        };
        set_pixel(&r, &bad, if mask_failure { &[-0.25] } else { &[f32::NAN, 0., 0., 1.] });
        rewrite_working(&mut r, &mut layers);
        while !r.raster_ready() {
            std::thread::yield_now();
        }
        crate::test_support::submit_ready(&mut r, packet(&layers, false)).unwrap();
        for root in [&paint(&layers).raster, mask_raster(&layers)] {
            for tile in root.wait_data().unwrap().tiles.values() {
                assert!(tile.wait_backing().is_ok(), "every capture chunk publishes");
            }
        }
        let stored = working(&r, id).into_iter().find(|(key, _)| key.plane == plane && key.coordinate == [16, 0]).unwrap().1;
        let expected: &[f32] = if mask_failure { &[0.] } else { &[0., 0., 0., 1.] };
        assert_eq!(stored[..expected.len() * 4], expected.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>(), "mask_failure={mask_failure}");
        rewrite_working(&mut r, &mut layers);
        while !r.raster_ready() {
            std::thread::yield_now();
        }
        crate::test_support::submit_ready(&mut r, packet(&layers, false)).unwrap();
        assert!(paint(&layers).raster.wait_data().unwrap().tiles.values().all(|tile| tile.wait_backing().is_ok()), "the following frame publishes");
    }
}

#[test]
fn native_capture_pass_budget_keeps_mixed_plane_jobs_in_one_encoder() {
    let color = DocumentColor { space: RgbSpace::ProPhoto, depth: SampleDepth::U16 };
    for in_place in [false, true] {
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        assert!(r.native_edit.as_ref().unwrap().promoter.is_none());
        let mut layers = restored_fixture(&mut r);
        let transfer = r.prepare_native_transfer(color.space).unwrap();
        r.native_edit = Some(NativeEdit::with_mode(&r, transfer, in_place));
        pollster::block_on(r.compilation.prepare_all(r.native_edit.as_ref().unwrap().required_pipelines(r.document_color.depth))).unwrap();
        rewrite_working(&mut r, &mut layers);
        while !r.raster_ready() { std::thread::yield_now(); }
        reconcile(&mut r, packet(&layers, false), &[]);
        let mut job = r.prepare_native_rasters(layers.scene(), None, None).unwrap().unwrap();
        assert!(job.pending.len() > MAX_BATCH_TILES);
        assert!(job.pending.iter().any(|input| input.tile().descriptor().channels != 1));
        assert!(job.pending.iter().any(|input| input.tile().descriptor().channels == 1));
        let passes = job.pass_count(r.native_edit.as_ref().unwrap());
        let markers = NativeJob::TIMING_PASSES;
        let mut encoder = submission::CommandEncoder::new(&r.device, &Default::default());
        encoder.reserve_passes(submission::CommandEncoder::PASSES_PER_SUBMISSION - passes - markers);
        assert!(encoder.can_fit_passes(passes + markers));
        assert!(!encoder.can_fit_passes(passes + markers + 1));
        let mut insufficient = submission::CommandEncoder::new(&r.device, &Default::default());
        insufficient.reserve_passes(submission::CommandEncoder::PASSES_PER_SUBMISSION - passes - markers + 1);
        assert!(insufficient.can_fit_passes(passes));
        assert!(!insufficient.can_fit_passes(passes + markers));
        let before = encoder.pass_count();
        encoder.reserve_passes(markers);
        let mut timers = [0,1].map(|_| crate::frame_timing::GpuFrameTimer::new(&r));
        for timer in &timers {pollster::block_on(timer.prepare()).unwrap();}
        assert!(timers[0].begin_encoded(&mut encoder, 42));
        assert!(timers[1].begin_encoded(&mut encoder, 42));
        while r.step_native_rasters(&mut job, &mut encoder, MAX_BATCH_TILES).unwrap().is_some() {}
        timers[1].end_encoded(&mut encoder);
        timers[0].end_encoded(&mut encoder);
        assert_eq!(encoder.pass_count() - before, (passes + markers) as u64);
        assert!(!encoder.can_fit_passes(1), "native capture rotated away from its starting encoder");
        encoder.submit(&r.queue);
        for timer in &mut timers { timer.submitted(&r.queue); }
        for _ in 0..2 {
            crate::test_support::complete(&r);
            for timer in &mut timers { timer.poll(&r.device, &r.queue); }
        }
        let samples = timers.each_mut().map(|timer| {
            let mut sample = [crate::frame_timing::GpuFrameSample::default()];
            assert_eq!(timer.take_into(&mut sample), 1);
            assert_eq!(sample[0].status, 1);
            assert_eq!(sample[0].frame, 42);
            sample[0].elapsed_ns
        });
        assert!(samples[0] >= samples[1], "the encoding phase is inside the ordinary native total");

    }
}

#[test]
fn abandoned_native_frame_fails_roots_and_tile_waiters_without_submitting_edits() {
    let color = DocumentColor {
        space: RgbSpace::AdobeRgb,
        depth: SampleDepth::U16,
    };
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut layers = restored_fixture(&mut r);
    let before = working(&r, target(&layers));
    rewrite_working(&mut r, &mut layers);
    while !r.raster_ready() {
        std::thread::yield_now();
    }
    reconcile(&mut r, packet(&layers, false), &[]);
    let mut encoder = submission::CommandEncoder::new(&r.device, &Default::default());
    let frame = r
        .encode_native_rasters(layers.scene(), None, &mut encoder)
        .unwrap()
        .unwrap();
    let tickets: Vec<_> = frame
        .publications
        .iter()
        .flat_map(|p| p.data.tiles.values().cloned())
        .collect();
    drop(frame);
    drop(encoder);
    assert!(paint(&layers).raster.wait_data().is_err());
    assert!(mask_raster(&layers).wait_data().is_err());
    assert!(
        tickets
            .iter()
            .all(|tile| matches!(tile.try_backing(), Some(Err(_))))
    );
    assert_eq!(working(&r, target(&layers)), before);
}

#[test]
fn a_settlement_keeps_its_completed_capture_until_its_frame_restores_and_then_publishes_once() {
    settle_completed_capture(true);
}

#[test]
fn a_settlement_whose_preview_cannot_fit_publishes_its_completed_capture_without_the_preview() {
    settle_completed_capture(false);
}

fn settle_completed_capture(preview_fits: bool) {
    let color = DocumentColor { space: RgbSpace::ProPhoto, depth: SampleDepth::U16 };
    let mut r = crate::memory::memory_tests::renderer(color, layer_core::DeviceMemoryFacts { budget_bytes: Some(1 << 30), ..Default::default() }).unwrap();
    let mut layers = paint_document([PAGE_SIZE * 4, PAGE_SIZE], "settled capture");
    set_color(&mut layers, color);
    let mut unplaced = reveal_all(layers.composition().size, Default::default()).source;
    unplaced.raster = RasterRevision::pending();
    let other = unplaced.raster.clone();
    let inserted = layer_core::authored::RecordChange::insert(&layers.artwork.coverage, unplaced);
    layers.apply(layer_core::Edit::Coverage(inserted)).unwrap();
    let id = target(&layers);
    let descriptor = RasterPlane::Color.descriptor(color);
    let tiles = (0..4u32).map(|x| {
        let bytes: Vec<u8> = (0..PAGE_SIZE.pow(2)).flat_map(|pixel| (0..descriptor.channels).flat_map(move |channel|
            (if channel == 3 { 17 } else { pixel.wrapping_mul(11 + x + channel as u32) } as u16).to_le_bytes())).collect();
        (TileKey { plane: RasterPlane::Color, coordinate: [x, 0] }, RasterTile::backed(TileBlob::encode(descriptor, &bytes).unwrap()))
    }).collect();
    paint_mut(&mut layers).raster = RasterRevision::backed(RasterData { tiles, watercolor: None });
    let before = backing(&paint(&layers).raster);
    crate::test_support::submit_ready(&mut r, packet(&layers, true)).unwrap();
    let dab = |page: u32| layer_render::Dab { center: layer_core::Point { x: (page * PAGE_SIZE + PAGE_SIZE / 2) as f32, y: (PAGE_SIZE / 2) as f32 },
        ..crate::layer_tests::dab([0.25, 0.5, 0.75, 1.]) };
    let preview = |dab: &layer_render::Dab| DabBatch { kind: DabBatchKind::Preview, stroke_id: layer_core::StrokeId(2), stroke_end: false,
        ..crate::test_support::dab_batch(id, crate::tests::test_style(BrushExecution::Smudge), dab.bounds()) };
    let near = [dab(0)];
    let near_preview = [preview(&near[0])];
    crate::test_support::submit_ready(&mut r, FramePacket { dabs: &near, dab_batches: &near_preview, ..packet(&layers, false) }).unwrap();
    rewrite_native_inputs(&mut r, id);
    paint_mut(&mut layers).raster = RasterRevision::pending();
    let root = paint(&layers).raster.clone();
    while !r.raster_ready() { std::thread::yield_now(); }
    reconcile(&mut r, packet(&layers, false), &[]);
    let far = [dab(3)];
    let far_preview = [preview(&far[0])];
    let frame = FramePacket { dabs: &far, dab_batches: &far_preview, ..packet(&layers, false) };
    let (entered, entered_rx) = std::sync::mpsc::channel();
    let (release, release_rx) = std::sync::mpsc::channel::<()>();
    r.compilation.enqueue(crate::startup::DOCUMENT, move || { entered.send(()).unwrap(); let _ = release_rx.recv(); Ok(()) });
    entered_rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
    r.scene_pipelines.source = crate::scene::Pipelines::new(&r.device).source;
    r.set_preparation_wake(Arc::new(|| {}));
    r.wait_idle().unwrap();
    r.settling = Some(crate::artwork::PendingFrame::new(
        Arc::new(crate::artwork::Frame::new(frame)),
        frame.view,
        layer_core::StrokeId(1),
        None,
    ));
    let submissions = r.metrics.submissions;
    let captured = |r: &WgpuRasterizer| r.settling.as_ref().and_then(|pending| pending.capture.as_ref()).is_some_and(|capture| capture.complete());
    wait_until("the settlement completes its capture", || {
        r.poll_pending(frame.view).unwrap();
        r.wait_idle().unwrap();
        if captured(&r) { Ok(()) } else { Err(()) }
    });
    for _ in 0..3 {
        r.poll_pending(frame.view).unwrap();
        r.wait_idle().unwrap();
        assert!(captured(&r), "the waiting settlement keeps its completed capture");
        assert_eq!(r.metrics.submissions, submissions, "the waiting settlement submits nothing");
        assert!(root.try_data().is_none(), "the waiting settlement keeps its authored root pending");
    }
    assert_eq!(r.restore_preparation(), Some(crate::frame_demand::Outstanding::Blocked(crate::frame_demand::Input::Compile)),
        "the settlement waits on its frame's restore");
    assert_ne!(r.next_frame(), layer_render::FrameDemand::Work, "the waiting settlement sleeps on its restore instead of asking for frames");
    let pinned = (!preview_fits).then(|| crate::memory::memory_tests::pin_every_free_byte(&mut r));
    release.send(()).unwrap();
    wait_until("the settlement publishes", || {
        r.poll_pending(frame.view).expect("the settlement refuses nothing");
        r.wait_idle().unwrap();
        if r.settling.is_none() { Ok(()) } else { Err(()) }
    });
    assert_eq!(r.metrics.submissions, submissions + 1, "the settlement publishes once");
    assert!(r.restore_preflight.as_ref().is_some_and(|restore| restore.native.is_none()), "the completed capture is admitted instead of a second one");
    assert!(r.take_refused_stroke().is_none(), "the settlement refuses no stroke");
    assert_eq!(backing(&root), before, "the published root keeps every authored tile");
    assert!(other.try_data().is_none(), "a root the settlement does not capture is left to its own producer");
    assert_eq!(r.artwork_frame.as_ref().map(|shown| shown.previews.len()), Some(usize::from(preview_fits)), "the settlement shows its preview only when it fits");
    drop(pinned);
}

#[test]
fn srgb8_codes_and_coverage_are_independent_through_native_publication() {
    use layer_core::color::{AlphaAssociation, TransferEncoding};
    let color = DocumentColor::default();
    let descriptor = color.paint_descriptor();
    assert_eq!(descriptor.alpha, AlphaAssociation::Straight);
    assert_eq!(descriptor.encoding, TransferEncoding::Profile);
    // Every 8-bit RGB code at every nonzero alpha. Paint canonicalizes unused
    // alpha-zero RGB, while retained image sources preserve their hidden codes.
    let bytes: Vec<u8> = (0..256u32)
        .flat_map(|a| {
            (0..256u32).flat_map(move |x| {
                if a == 0 {
                    [0; 4]
                } else {
                    [x as u8, (255 - x) as u8, (x * 71) as u8, a as u8]
                }
            })
        })
        .collect();
    let key = TileKey {
        plane: RasterPlane::Color,
        coordinate: [0, 0],
    };
    let mut layers = paint_document([256; 2], "sRGB code/coverage grid");
    paint_mut(&mut layers).raster = RasterRevision::backed(RasterData {
        tiles: [(
            key,
            RasterTile::backed(TileBlob::encode(descriptor, &bytes).unwrap()),
        )]
        .into(),
        watercolor: None,
    });
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let submit = |r: &mut WgpuRasterizer, layers: &Document, reset| {
        crate::test_support::submit_ready(r, FramePacket {
            document_extent: [256, 256],
            ..packet(layers, reset)
        })
        .unwrap();
    };
    submit(&mut r, &layers, true);
    let samples = layer_bytes(&mut r, target(&layers));
    for (i, (encoded, actual)) in bytes
        .as_chunks::<4>().0.iter()
        .zip(samples.as_chunks::<16>().0.iter())
        .enumerate()
    {
        let alpha = encoded[3] as f64 / 255.;
        for c in 0..4 {
            let v = encoded[c] as f64 / 255.;
            let expected = if c == 3 {
                alpha
            } else {
                let linear = if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                };
                linear * alpha
            };
            let actual = f32::from_ne_bytes(actual[c * 4..c * 4 + 4].try_into().unwrap()) as f64;
            assert!(
                (actual - expected).abs() < 2e-7,
                "pixel {i} channel {c}: {actual} vs {expected}"
            );
        }
    }
    for _ in 0..16 {
        rewrite_native_inputs(&mut r,target(&layers));
        paint_mut(&mut layers).raster = RasterRevision::pending();
        while !r.raster_ready() {
            std::thread::yield_now();
        }
        submit(&mut r, &layers, false);
        assert_eq!(backing(&paint(&layers).raster)[&key], bytes);
    }
}

#[test]
fn deferred_native_outputs_preserve_versions_during_following_frames() {
    let color = DocumentColor { space: RgbSpace::ProPhoto, depth: SampleDepth::U16 };
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut layers = restored_fixture(&mut r);
    let before = backing(&paint(&layers).raster);
    let mask_before = backing(mask_raster(&layers));
    while !r.raster_ready() { std::thread::yield_now(); }
    let presentation = r.prioritize_raster_presentation();
    rewrite_working(&mut r, &mut layers);
    crate::test_support::submit_ready(&mut r, packet(&layers, false)).unwrap();
    let outputs = r.raster_buffers.transfer.used();
    let first = layers.clone();
    let page=r.read_layer_color(target(&layers),[0;2],&r.current_raster_version(target(&layers),RasterPlane::Color,[0;2]).unwrap(),None).unwrap().value().texture.clone();
    set_pixel(&r, &page, &[0.; 4]);
    let mask = crate::test_support::mask_texture(&r,mask_target(&layers),[0,0]).clone();
    set_pixel(&r, &mask, &[0.5]);
    rewrite_working(&mut r, &mut layers);
    crate::test_support::submit_ready(&mut r, packet(&layers, false)).unwrap();
    let second = layers.clone();
    set_pixel(&r, &page, &[f32::NAN, 0., 0., 1.]);
    rewrite_working(&mut r, &mut layers);
    crate::test_support::submit_ready(&mut r, packet(&layers, false)).unwrap();
    r.device.poll(wgpu::PollType::Wait { submission_index: r.last_submission.clone(), timeout: Some(READBACK_TIMEOUT) }).unwrap();
    for snapshot in [&first, &second, &layers] {
        for root in [&paint(snapshot).raster, mask_raster(snapshot)] {
            assert!(root.wait_data().unwrap().tiles.values().all(|t| t.try_backing().is_none()));
        }
    }
    assert_eq!(r.raster_buffers.transfer.used(), 3 * outputs, "three waiting versions hold their outputs and no readback memory");
    drop(presentation);
    assert_eq!(backing(&paint(&first).raster), before);
    assert_eq!(backing(mask_raster(&first)), mask_before);
    let mut expected = before;
    expected.get_mut(&TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }).unwrap()[..8].fill(0);
    let mut mask_expected = mask_before;
    mask_expected.get_mut(&TileKey { plane: RasterPlane::Mask, coordinate: [0, 0] }).unwrap()[..2].copy_from_slice(&32768u16.to_le_bytes());
    assert_eq!(backing(&paint(&second).raster), expected);
    assert_eq!(backing(mask_raster(&second)), mask_expected);
    expected.get_mut(&TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }).unwrap()[..8].copy_from_slice(&[0, 0, 0, 0, 0, 0, 255, 255]);
    assert_eq!(backing(&paint(&layers).raster), expected);
    assert_eq!(backing(mask_raster(&layers)), mask_expected);
}

#[test]
fn pending_native_save_and_immediate_undo_finish_after_presentation_releases_backing() {
    let mut document = layer_core::Document::new(PortableId::random(), 256, 256, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    set_color(&mut document,DocumentColor { space: RgbSpace::DisplayP3, depth: SampleDepth::U16 });
    let (mut input, mut live) = engine(document);
    live.set_brush(layer_core::BrushSnapshot { contact: Some(layer_core::BrushContact::default()), ..Default::default() }).unwrap();
    flush(&mut live);
    wait_until("the raster must become ready", || live.backend().raster_ready().then_some(()).ok_or(()));
    let presentation = live.backend().prioritize_raster_presentation();
    stroke(&mut live, &mut input, 1, 60.);
    let first = paint(live.document()).raster.clone();
    stroke(&mut live, &mut input, 10, 75.);
    let second = paint(live.document()).raster.clone();
    assert!(!first.host_backed());
    assert!(!second.host_backed());
    let capture = live.capture_artwork(0).unwrap();
    let (started, ready) = mpsc::channel();
    let save = std::thread::spawn(move || {
        started.send(()).unwrap();
        let mut bytes = Vec::new();
        write_capture(&capture,&mut bytes).unwrap();
        read_document(bytes)
    });
    ready.recv_timeout(READBACK_TIMEOUT).unwrap();
    assert!(live.undo().unwrap());
    // Restore cannot yet read the pending first version. It yields without
    // blocking the renderer or replacing the immutable save snapshot.
    live.render_frame().unwrap();
    drop(presentation);
    flush(&mut live);
    let first_bytes = backing(&first);
    let second_bytes = backing(&second);
    assert_ne!(first_bytes, second_bytes);
    assert_eq!(backing(&paint(live.document()).raster), first_bytes);
    let saved = save.join().unwrap();
    assert_eq!(backing(&paint(&saved).raster), second_bytes);
    assert!(live.redo().unwrap());
    flush(&mut live);
    assert_eq!(backing(&paint(live.document()).raster), second_bytes);
}

#[test]
fn device_loss_before_deferred_native_backing_keeps_the_last_checkpoint() {
    let color = DocumentColor { space: RgbSpace::ProPhoto, depth: SampleDepth::U16 };
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut layers = restored_fixture(&mut r);
    let checkpoint = layers.clone();
    let expected = backing(&paint(&checkpoint).raster);
    while !r.raster_ready() { std::thread::yield_now(); }
    let presentation = r.prioritize_raster_presentation();
    rewrite_working(&mut r, &mut layers);
    crate::test_support::submit_ready(&mut r, packet(&layers, false)).unwrap();
    r.device.poll(wgpu::PollType::Wait { submission_index: r.last_submission.clone(), timeout: Some(READBACK_TIMEOUT) }).unwrap();
    assert!(!paint(&layers).raster.host_backed());
    let snapshot = r.snapshot_gpu();
    r.device.destroy();
    assert!(match snapshot.capture_scene(checkpoint.snapshot(), layer_core::SceneScope::All, Default::default()) {
        Ok(mut capture) => pollster::block_on(capture.read_band_async(0)).is_err(),
        Err(_) => true,
    });
    drop(presentation);
    for root in [&paint(&layers).raster, mask_raster(&layers)] {
        assert!(root.wait_data().unwrap().tiles.values().all(|tile| tile.wait_backing().is_err()));
    }
    assert!(paint(&checkpoint).raster.host_backed());
    let mut replacement = WgpuRasterizer::new_native_headless(color).unwrap();
    crate::test_support::submit_ready(&mut replacement, packet(&checkpoint, true)).unwrap();
    assert_eq!(backing(&paint(&checkpoint).raster), expected);
}

#[test]
fn native_in_place_runtime_matches_candidate_fallback_for_mixed_planes() {
    for depth in [SampleDepth::U8, SampleDepth::U16] {
        let color = DocumentColor { space: RgbSpace::ProPhoto, depth };
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        assert!(r.native_edit.as_ref().unwrap().promoter.is_none(), "in-place feature must be active for this comparison");
        let mut layers = restored_fixture(&mut r);
        let expected = backing(&paint(&layers).raster);
        let mask_expected = backing(mask_raster(&layers));
        for in_place in [false, true] {
            let transfer = r.prepare_native_transfer(color.space).unwrap();
            r.native_edit = Some(NativeEdit::with_mode(&r, transfer, in_place));
            pollster::block_on(r.compilation.prepare_all(r.native_edit.as_ref().unwrap().required_pipelines(r.document_color.depth))).unwrap();
            rewrite_working(&mut r, &mut layers);
            wait_until("the raster must become ready", || r.raster_ready().then_some(()).ok_or(()));
            crate::test_support::submit_ready(&mut r, packet(&layers, false)).unwrap();
            assert_eq!(backing(&paint(&layers).raster), expected);
            assert_eq!(backing(mask_raster(&layers)), mask_expected);
        }
    }
}

#[test]
fn native_gradient_dither_changes_integer_code_boundaries_without_bias() {
    use layer_core::{Affine,GradientDefinition,GradientShape,GradientStop,ColorMixSpace,RasterOperation,RasterOperationKind,Point,SceneScope};
    use layer_core::color::RgbColor;
    use crate::tests::native_effects::{empty_document,insert_effect,insert_source};
    for route in ["tool","fill","map"] {for space in RgbSpace::ALL {for depth in [SampleDepth::U8,SampleDepth::U16,SampleDepth::F32] {
        let maximum=if depth==SampleDepth::U16 {65535u16}else{255u16};
        let first=if depth==SampleDepth::U16 {25000.}else{100.};
        let mut document=layer_core::Document::new(PortableId::random(),1024,128,layer_core::DocumentNames {paint:"Paint".into(),paper:"Paper".into()});
        set_color(&mut document,DocumentColor {space,depth});let id=target(&document);
        let (_,mut live)=engine(document);
        let gradient=GradientDefinition {stops:[first,first+8.].into_iter().enumerate().map(|(i,code)|GradientStop {position:i as f32,color:RgbColor::new(space,[(code/f64::from(maximum)) as f32,(code/f64::from(maximum)) as f32,(code/f64::from(maximum)) as f32,1.]).unwrap()}).collect(),interpolation:ColorMixSpace::Classic};
        let kind=if route=="tool" {RasterOperationKind::Gradient { texture: Default::default(),gradient:gradient.clone(),shape:GradientShape::Linear,reverse:false,opacity:1.,start:Point::default(),end:Point {x:1024.,y:0.},alpha_locked:false}} else {
            let definition=layer_core::bundled_effect_catalog().get(if route=="fill" {"gradient_fill"}else{"gradient_map"}).unwrap();
            let mut instance=layer_core::EffectInstance::new(definition.program());instance.set("gradient",layer_core::EffectValue::Gradient(gradient)).unwrap();
            if route=="fill" {instance.set("angle",layer_core::EffectValue::Number(0.)).unwrap();}
            let mut members=empty_document([1024,128],DocumentColor {space,depth});
            insert_effect(&mut members,instance);
            if route=="map" {
                let interpretation=layer_core::color::source::SourceInterpretation {channels:layer_core::color::source::SourceChannels::Rgba,depth:SampleDepth::U8,profile:layer_core::color::ColorProfile::Builtin(space),profile_assumed:false};
                let mut builder=layer_core::color::source::SourceBuilder::new([1024,128],interpretation,16*1024*1024).unwrap();
                let row:Vec<u8>=(0..1024).flat_map(|x|{let code=(x*255/1023) as u8;[code,code,code,255]}).collect();
                for _ in 0..128 {builder.push_row(&row).unwrap();}
                insert_source(&mut members,"Gray input",Arc::new(builder.finish().unwrap()));
            }
            RasterOperationKind::Bake {scene:members.snapshot(),scope:SceneScope::Members(members.scene().order().to_vec().into()),offset:Point::default()}
        };
        let mut exported=None;
        let mut float_pixels=None;
        let mut tiles=None;
        if route=="map" {
            let RasterOperationKind::Bake {scene,scope,..}=&kind else {unreachable!()};
            let mut capture=live.backend().snapshot_gpu().capture_scene(scene.clone(),scope.clone(),Default::default()).unwrap();
            if depth==SampleDepth::F32 {float_pixels=Some(capture.read_region([0,0,1024,128]).unwrap());}
            else {
                let interpretation=layer_core::color::source::SourceInterpretation {channels:layer_core::color::source::SourceChannels::Rgba,depth,profile:layer_core::color::ColorProfile::Builtin(space),profile_assumed:false};
                let mut png=Vec::new();capture.output().write_png(&mut png,&interpretation,Default::default(),None).unwrap();
                let source=layer_color::photo::read_photo(std::io::Cursor::new(png),crate::test_support::photo_limits()).unwrap();
                let mut reader=source.rows();let mut row=vec![0;1024*depth.bytes()*4];let mut bytes=Vec::new();
                for y in 0..128 {reader.read(y,&mut row).unwrap();bytes.extend_from_slice(&row);}
                exported=Some(bytes);
            }
        } else {
            live.append_raster_operation(id,RasterOperation {placement:Affine::IDENTITY,coverage:reveal_all([1024,128], [0, 0]),kind}).unwrap();flush(&mut live);
            tiles=Some(backing(&paint(live.document()).raster));
        }
        let mut actual=Vec::new();let mut plain=Vec::new();
        for y in 0..128u32 {for x in 0..1024u32 {
            let key=TileKey {plane:layer_core::raster::RasterPlane::Color,coordinate:[x/256,0]};
            let (bytes,offset)=if let Some(bytes)=&exported {(bytes.as_slice(),((y*1024+x) as usize)*depth.bytes()*4)}
                else if let Some(tiles)=&tiles {(tiles[&key].as_slice(),((y*256+x%256) as usize)*depth.bytes()*4)}
                else {(&[][..],0)};
            let t=if route=="map" {f64::from(x*255/1023)/255.} else {(f64::from(x)+0.5)/1024.};
            if depth==SampleDepth::F32 {
                let linear=if let Some(pixels)=&float_pixels {pixels[(y*1024+x) as usize][0]}else{f32::from_le_bytes(bytes[offset..offset+4].try_into().unwrap())};
                let encoded=space.encode(f64::from(linear))*f64::from(maximum);
                assert!((encoded-(first+8.*t)).abs()<0.0005,"{route} {space:?} {x},{y}: {encoded}");
                continue;
            }
            let code=if depth==SampleDepth::U8 {u16::from(bytes[offset])}else{u16::from_le_bytes(bytes[offset..offset+2].try_into().unwrap())};actual.push(code);
            plain.push((first+8.*t).round() as u16);
        }}
        if depth==SampleDepth::F32 {continue; }
        let changed=plain.iter().zip(&actual).filter(|(a,b)|a!=b).count();
        let mean=plain.iter().zip(&actual).map(|(a,b)|f64::from(*b)-f64::from(*a)).sum::<f64>()/plain.len() as f64;
        let varied=(0..1024).filter(|&x|(1..128).any(|y|actual[y*1024+x]!=actual[x])).count();
        let runs=|image:&Vec<u16>| {let mut count=0usize;for row in image.as_chunks::<1024>().0{count+=1+row.windows(2).filter(|pair|pair[0]!=pair[1]).count();}image.len() as f64/count as f64};
        let plain_band=runs(&plain);let dither_band=runs(&actual);
        let range=actual.iter().fold([u16::MAX,0],|[a,b],&v|[a.min(v),b.max(v)]);
        println!("DITHER_CODES {route} {space:?} {depth:?} changed={changed}/{} row_varied_columns={varied}/1024 mean_delta={mean} band_px={plain_band}->{dither_band} range={range:?}",plain.len());
        assert!(dither_band<plain_band/8.);
        assert!(changed>plain.len()/8);assert!(varied>512);assert!(mean.abs()<0.02);
        assert!(plain.iter().zip(&actual).all(|(a,b)|a.abs_diff(*b)<=1));
    }}}
}

#[test]
fn blend_pickup_of_excess_alpha_commits_bounded_color() {
    for texel in [[0.2f32, 0.4, 0.1, 1.5], [0.1, 0.1, 0.1, 1e-39]] {
        let mut document = layer_core::Document::new(PortableId::random(), 512, 256, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        let root = document.artwork.root;
        document.artwork.compositions.get_mut(root).unwrap().blend = layer_core::BlendSpace::Perceptual;
        document.working.occurrence = Some(occurrence_id(&document));
        document.working.target = Some(target(&document));
        let r = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
        let (mut input, consumer) = input_queue(64);
        let mut engine = CanvasEngine::new(r, document, consumer, view([512, 256]), ViewTransform::IDENTITY).unwrap();
        let mut sequence = 0;
        let mut drag = |engine: &mut CanvasEngine<WgpuRasterizer>, xs: &[f32]| {
            for (i, &x) in xs.iter().enumerate() {
                let phase = if i == 0 { PenPhase::Down } else if i + 1 == xs.len() { PenPhase::Up } else { PenPhase::Move };
                sequence += 1;
                input.push(crate::test_support::pen(sequence, phase, [x, 128.], SampleFlags::PRIMARY)).unwrap();
                flush(engine);
            }
        };
        engine.set_brush(layer_core::BrushSnapshot { diameter: 60., ..layer_core::default_brush(layer_core::DefaultBrushPreset::GPen) }).unwrap();
        flush(&mut engine);
        drag(&mut engine, &[40., 140., 240., 340., 440.]);
        let id = engine.document().active_target().unwrap();
        let (pixels,_)=engine.backend().raster_inputs(id,None,|key|key.coordinate==[0;2] && key.plane==RasterPlane::Color).unwrap();
        let key=TileKey {plane:RasterPlane::Color,coordinate:[0;2]};
        let expected=engine.backend().current_raster_version(id,key.plane,key.coordinate).unwrap();
        let read=pixels[&key].read(expected,None).unwrap();let page=&read.value().texture;
        engine.backend().queue.write_texture(
            wgpu::TexelCopyTextureInfo { origin: wgpu::Origin3d { x: 120, y: 120, z: 0 }, ..page.as_image_copy() },
            &texel.repeat(64).iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>(),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(8 * 16), rows_per_image: None },
            wgpu::Extent3d { width: 8, height: 8, depth_or_array_layers: 1 },
        );
        engine.set_brush(layer_core::BrushSnapshot { diameter: 120., ..layer_core::default_brush(layer_core::DefaultBrushPreset::NaturalBlender) }).unwrap();
        flush(&mut engine);
        drag(&mut engine, &[60., 100., 140., 180., 220.]);
        for (key, bytes) in working(engine.backend(), id) {
            for stored in bytes.chunks(16) {
                let [r, g, b, a] = std::array::from_fn(|i| f32::from_le_bytes(stored[i * 4..][..4].try_into().unwrap()));
                assert!([r, g, b, a].iter().all(|v| v.is_finite()) && (a == 0. || (f32::MIN_POSITIVE..=1.).contains(&a)), "{texel:?}: {key:?} holds {:?}", [r, g, b, a]);
            }
        }
    }
}

fn fill_contact_pixels(binding: layer_core::paper::PaperBinding, strength: f32, color: DocumentColor, extent: [u32; 2]) -> BTreeMap<TileKey, Vec<u8>> {
    let mut doc = paint_document(extent, "Flat contact");
    set_color(&mut doc, color);
    paint_mut(&mut doc).raster = RasterRevision::pending();
    let mut style = crate::tests::test_style(BrushExecution::Dry);
    style.grain = Some(layer_core::BrushGrain::paper(strength));
    style.paper = Some(binding);
    style.rendering.accumulation = layer_core::BrushAccumulation::Flow;
    style.contact = Some(layer_core::BrushContact { paper: 1., pressure_gain: 1., dry: Some(layer_core::BrushDryMedia {
        poses: [layer_core::BrushDryPose { radii: [1.; 2], relief: [0.; 3] }; 3],
        softness: 0.05, loading: 0., corner: 0., relief_offset: 0.,
    }), ..Default::default() });
    let mut dab = crate::layer_tests::dab([1.; 4]);
    dab.center = layer_core::Point { x: 192., y: 64. };
    dab.radii = [1000.; 2]; dab.previous = [1000., 1000., 1., 0.];
    dab.contact = [0.5, 0., 0., 0.]; dab.previous_contact = dab.contact;
    let batch = crate::test_support::dab_batch(target(&doc), style, layer_core::Rect::from_extent(extent));
    let omitted = if color.depth == SampleDepth::F16 { wgpu::Features::FLOAT32_FILTERABLE } else { wgpu::Features::empty() };
    let mut r = WgpuRasterizer::native_headless_without(color, omitted).unwrap();
    crate::test_support::submit_settled(&mut r, layer_render::FramePacket { dabs: &[dab], dab_batches: &[batch], reset_layers: true,
        ..crate::test_support::packet(doc.scene(), extent) });
    backing(&paint(&doc).raster)
}

#[test]
fn a_turned_paper_gives_brushes_and_fills_the_same_tooth_one_true_period_away() {
    use layer_core::{Affine, FillTexture, RasterOperation, RasterOperationKind};
    use crate::layer_tests::paper_shade::{TURNS, turned_surface, periods, worst_shift};
    let extent = [256; 2];
    let key = TileKey { plane: layer_core::raster::RasterPlane::Color, coordinate: [0; 2] };
    let alpha = |pixels: &BTreeMap<TileKey, Vec<u8>>| pixels[&key].as_chunks::<4>().0.iter().map(|pixel| f32::from(pixel[3]) / 255.).collect::<Vec<_>>();
    for turn in TURNS {
        let painted = |target_offset: [i64; 2]| {
            let binding = layer_core::paper::PaperBinding { surface: Arc::new(turned_surface(turn)), target_offset };
            let stroke = alpha(&fill_contact_pixels(binding.clone(), 1., DocumentColor::default(), extent));
            let doc = paint_document(extent, "Turned fill");
            let id = target(&doc);
            let (_, mut live) = engine(doc);
            live.append_raster_operation(id, RasterOperation { placement: Affine::IDENTITY, coverage: reveal_all(extent, [0; 2]),
                kind: RasterOperationKind::Fill { edges: None, underfill: None, texture: FillTexture { strength: 1., paper: Some(binding) },
                    color: [0.2, 0.4, 0.8, 1.], alpha_locked: false } }).unwrap();
            flush(&mut live);
            [stroke, alpha(&backing(&paint(live.document()).raster))]
        };
        let ([stroke, fill], moved) = (painted([0, 0]), painted([1, 0]));
        for ((name, values), moved) in [("stroke", &stroke), ("fill", &fill)].into_iter().zip(&moved) {
            let worst = (0..256 * 255).map(|i| (moved[i / 255 * 256 + i % 255] - values[i / 255 * 256 + i % 255 + 1]).abs()).fold(0f32, f32::max);
            assert!(worst <= 2. / 255., "the {name} on a moved layer must find the tooth of paper turned by {turn:?} at the same document point: {worst}");
            assert!(values.iter().any(|v| *v < 0.5) && values.iter().any(|v| *v > 0.5), "the {name} must show the tooth of paper turned by {turn:?}");
            for shift in periods(turn, 1.) {
                let worst = worst_shift(values, 256, shift);
                assert!(worst <= 2. / 255., "the {name} on paper turned by {turn:?} must find the same tooth one period {shift:?} away: {worst}");
            }
        }
    }
}

#[test]
fn native_fill_texture_matches_contact_and_flat_pixels_through_history() {
    use layer_core::{Affine, FillTexture, RasterOperation, RasterOperationKind, Point};
    use layer_core::color::source::{SourceBuilder, SourceChannels, SourceInterpretation};
    let extent = [384, 128];
    let interpretation = SourceInterpretation { channels: SourceChannels::Gray, depth: SampleDepth::U8,
        profile: Default::default(), profile_assumed: false };
    let mut builder = SourceBuilder::new([128; 2], interpretation, 1 << 20).unwrap();
    let levels = [0u8, 64, 128, 255];
    let row: Vec<_> = (0..128).map(|x| levels[x / 32]).collect();
    for _ in 0..128 { builder.push_row(&row).unwrap(); }
    let mut image = builder.finish().unwrap();
    image.resolution = Some(layer_core::ImageResolution::ppi(300));
    let surface = Arc::new(layer_core::paper::PaperSurface { texture: layer_core::TextureSource::Image(Arc::new(image).into()),
        mapping: layer_core::Affine64([300. / 25.4, 0., 0., 300. / 25.4, 0.37, -0.23]) });
    for depth in [SampleDepth::U8, SampleDepth::F16] {
        let mut doc = paint_document(extent, "Fill texture");
        set_color(&mut doc, DocumentColor { depth, ..Default::default() });
        let id = target(&doc);
        let omitted = if depth == SampleDepth::F16 { wgpu::Features::FLOAT32_FILTERABLE } else { wgpu::Features::empty() };
        let r = WgpuRasterizer::native_headless_without(doc.composition().color, omitted).unwrap();
        let (_, mut live) = engine_on(doc, r);
        let empty = backing(&paint(live.document()).raster);
        let color = [0.2, 0.4, 0.8, 0.625];
        for gradient in [false, true] {
            let mut flat = None;
            for (strength, paper) in [(0., None), (0., Some([19, -7])), (2., None), (0.2, Some([19, -7])), (1., Some([19, -7])), (2., Some([19, -7]))] {
                let texture = FillTexture { strength, paper: paper.map(|target_offset| layer_core::paper::PaperBinding { surface: surface.clone(), target_offset }) };
                let kind = if gradient { RasterOperationKind::Gradient { texture, start: Point::default(), end: Point { x: 128., y: 0. },
                    gradient: layer_core::GradientDefinition::new([0., 1.].map(|position| layer_core::GradientStop { position,
                        color: layer_core::color::RgbColor::from_linear(RgbSpace::Srgb, color).unwrap() }).to_vec()),
                    shape: layer_core::GradientShape::Linear, reverse: false, opacity: 1., alpha_locked: false }
                } else { RasterOperationKind::Fill { edges: None, underfill: None, texture, color, alpha_locked: false } };
                let mut coverage = reveal_all(extent, [0; 2]);
                coverage.source.default_coverage = 0.4;
                live.append_raster_operation(id, RasterOperation { placement: Affine::IDENTITY, coverage, kind }).unwrap();
                flush(&mut live);
                let pixels = backing(&paint(live.document()).raster);
                if strength < 0.5 || paper.is_none() {
                    if let Some(flat) = &flat { assert!(&pixels == flat, "{depth:?} gradient={gradient} flat must be bit exact"); }
                    else { flat = Some(pixels.clone()); }
                } else {
                    assert!(&pixels != flat.as_ref().unwrap());
                    for x in [16u32, 48, 80, 112, 272, 304, 336, 368] {
                        let height = f32::from(levels[((x + 19) % 128 / 32) as usize]) / 255.;
                        let h = (0.5 + strength * (height - 0.5)).clamp(0., 1.);
                        let t = ((0.25 - (0.5 - h)) / 0.05).clamp(0., 1.);
                        let contact = t * t * (3. - 2. * t);
                        let alpha = (1. - (-6. * contact).exp()) / (1. - (-6f32).exp()) * color[3] * 0.4;
                        let key = TileKey { plane: layer_core::raster::RasterPlane::Color, coordinate: [x / 256, 0] };
                        let offset = ((64 * 256 + x % 256) as usize) * depth.bytes() * 4;
                        let bytes = &pixels[&key][offset..];
                        let actual = if depth == SampleDepth::U8 { f32::from(bytes[3]) / 255. }
                            else { layer_core::color::f16::from_bits(u16::from_le_bytes(bytes[6..8].try_into().unwrap())).to_f32() };
                        assert!((actual - alpha).abs() <= 2. / 255., "{depth:?} gradient={gradient} strength={strength} x={x}: {actual} vs {alpha}");
                    }
                }
                if !gradient && strength > 0. && let Some(target_offset) = paper {
                    let stroke = fill_contact_pixels(layer_core::paper::PaperBinding { surface: surface.clone(), target_offset }, strength,
                        live.document().composition().color, extent);
                    let bpp = depth.bytes() * 4;
                    let mut empty = 0;
                    for (key, fill) in &pixels {
                        for (pixel, (fill, ink)) in fill.chunks_exact(bpp).zip(stroke[key].chunks_exact(bpp)).enumerate() {
                            if key.coordinate[0] * 256 + pixel as u32 % 256 >= extent[0] || key.coordinate[1] * 256 + pixel as u32 / 256 >= extent[1] { continue; }
                            let fill_empty = fill[3 * depth.bytes()..].iter().all(|byte| *byte == 0);
                            let ink_empty = ink[3 * depth.bytes()..].iter().all(|byte| *byte == 0);
                            if strength < 0.5 { assert!(!fill_empty && !ink_empty, "full engagement covers the same texels"); }
                            if ink_empty { empty += 1; assert!(fill_empty, "fill covered a grain the dry contact left empty"); }
                        }
                    }
                    if strength >= 0.5 { assert!(empty > 0 && empty < extent[0] * extent[1]); }
                }
                assert!(live.undo().unwrap()); flush(&mut live);
                assert_eq!(backing(&paint(live.document()).raster), empty);
                assert!(live.redo().unwrap()); flush(&mut live);
                assert_eq!(backing(&paint(live.document()).raster), pixels);
                let mut bytes = Vec::new(); write_capture(&live.capture_artwork(0).unwrap(), &mut bytes).unwrap();
                assert_eq!(backing(&paint(&read_document(bytes)).raster), pixels);
                assert!(live.undo().unwrap()); flush(&mut live);
            }
        }
    }
    let extent = [64; 2];
    let mut document = paint_document(extent, "Underfill history");
    crate::layer_tests::placement::set_source(&mut document, crate::test_support::depth_source(
        extent, SampleDepth::U8, RgbSpace::Srgb, 1 << 20, |_, _| [0., 0., 1., 128. / 255.]));
    let id = target(&document);
    let (_, mut live) = engine(document);
    flush(&mut live);
    let original = backing(&paint(live.document()).raster);
    let before = live.backend_mut().readback_srgb_rgba8().unwrap();
    let band = layer_core::Selection::polygon([[0., 0.], [32., 0.], [32., 64.], [0., 64.]]
        .map(|[x, y]| Point { x, y }).to_vec()).unwrap();
    live.append_raster_operation(id, RasterOperation { placement: Affine::IDENTITY,
        coverage: reveal_all(extent, [0; 2]), kind: RasterOperationKind::Fill {
            texture: Default::default(), color: [1., 0., 0., 0.5], alpha_locked: false, edges: None, underfill: Some(band) } }).unwrap();
    flush(&mut live);
    let pixels = backing(&paint(live.document()).raster);
    let composite = live.backend_mut().readback_srgb_rgba8().unwrap();
    let alpha = 128. / 255.;
    let output_alpha = alpha + 0.5 * (1. - alpha);
    let key = TileKey { plane: layer_core::raster::RasterPlane::Color, coordinate: [0; 2] };
    for x in [16usize, 48] {
        let linear = if x < 32 { [0.5 * (1. - alpha) / output_alpha, 0., alpha / output_alpha] }
            else { [0.5 / output_alpha, 0., alpha * 0.5 / output_alpha] };
        let expected = [RgbSpace::Srgb.encode(linear[0]), 0., RgbSpace::Srgb.encode(linear[2]), output_alpha];
        let offset = (32 * 256 + x) * 4;
        for (actual, expected) in pixels[&key][offset..offset + 4].iter().zip(expected) {
            assert!(actual.abs_diff((expected * 255.).round() as u8) <= 1, "underfill history x={x}");
        }
    }
    assert!(live.undo().unwrap()); flush(&mut live);
    assert_eq!(backing(&paint(live.document()).raster), original);
    assert_eq!(live.backend_mut().readback_srgb_rgba8().unwrap(), before);
    assert!(live.redo().unwrap()); flush(&mut live);
    assert_eq!(backing(&paint(live.document()).raster), pixels);
    assert_eq!(live.backend_mut().readback_srgb_rgba8().unwrap(), composite);
    let mut bytes = Vec::new(); write_capture(&live.capture_artwork(0).unwrap(), &mut bytes).unwrap();
    let (_, mut reopened) = engine(read_document(bytes)); flush(&mut reopened);
    assert_eq!(backing(&paint(reopened.document()).raster), pixels);
    assert_eq!(reopened.backend_mut().readback_srgb_rgba8().unwrap(), composite);
    let session=live.capture_session(0).unwrap();
    let mut store=crate::test_support::StoredTiles::new(&session.retained_tiles(),crate::test_support::tile_read_cache());
    let restored=store.restore_session(&session);
    let (_, mut recovered) = engine(restored.editor.document().clone()); flush(&mut recovered);
    recovered.restore_editor(restored.editor).unwrap();
    assert_eq!(backing(&paint(recovered.document()).raster), pixels);
    assert_eq!(recovered.backend_mut().readback_srgb_rgba8().unwrap(), composite);
    assert!(recovered.undo().unwrap()); flush(&mut recovered);
    assert_eq!(backing(&paint(recovered.document()).raster), original);
    assert_eq!(recovered.backend_mut().readback_srgb_rgba8().unwrap(), before);
    assert!(recovered.redo().unwrap()); flush(&mut recovered);
    assert_eq!(backing(&paint(recovered.document()).raster), pixels);
    assert_eq!(recovered.backend_mut().readback_srgb_rgba8().unwrap(), composite);
}

#[test]
fn a_capture_without_room_still_publishes_the_painted_revision() {
    let color = DocumentColor { space: RgbSpace::ProPhoto, depth: SampleDepth::U16 };
    let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts {
        host_default_bytes: Some(2 << 30), override_bytes: Some(2 << 30), ..Default::default()
    });
    let mut r = crate::memory::memory_tests::renderer_in_budget(color,
        layer_core::DeviceMemoryFacts { unified: true, ..Default::default() }, budget.clone()).unwrap();
    let mut doc = restored_fixture(&mut r);
    crate::test_support::complete(&r);
    let original = backing(&paint(&doc).raster);
    let mask = mask_target(&doc);
    rewrite_native_inputs(&mut r, mask);
    *doc.target_raster_mut(mask).unwrap() = RasterRevision::pending();
    paint_mut(&mut doc).raster = RasterRevision::pending();
    let revision = paint(&doc).raster.clone();
    let mut dab = crate::layer_tests::dab([0.2, 0.4, 0.6, 0.5]);
    dab.center = layer_core::Point { x: 80., y: 80. };
    let batch = crate::test_support::dab_batch(target(&doc), crate::tests::test_style(BrushExecution::Dry),
        layer_core::Rect::from_extent(doc.composition().size));
    let dabs = [dab];
    let batches = [batch];
    let frame = FramePacket { dabs: &dabs, dab_batches: &batches, ..packet(&doc, false) };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !r.raster_dependencies_ready(frame, None) {
        assert!(std::time::Instant::now() < deadline);
        r.wait_idle().unwrap();
        std::thread::yield_now();
    }
    let before = r.metrics().dabs;
    let pressure = budget.admit_import(budget.import_headroom_bytes()).unwrap();
    assert_eq!(budget.import_headroom_bytes(), 0);
    crate::test_support::submit_settled(&mut r, frame);
    assert!(revision.try_data().is_some_and(|data| data.is_ok()), "a capture without room still publishes the painted revision");
    assert_eq!(r.metrics().dabs, before + 1, "capture settlement must not replay persistent dabs");
    drop(pressure);
    let stored = backing(&revision);
    assert!(!stored.is_empty());
    assert_ne!(stored, original, "the accepted persistent dab must reach authored backing");
}

#[test]
fn a_native_capture_larger_than_the_raster_room_rolls_over_onto_the_window_its_worker_returns() {
    let extent = [8192; 2];
    let mut doc = Document::new(PortableId::random(), extent[0], extent[1], layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
    set_mask(&mut doc, reveal_all(extent, [0; 2]));
    let target = doc.active_target().unwrap();
    let mask = mask_target(&doc);
    let SourceTarget::Paint(paint) = target else { unreachable!() };
    let color_dabs = (0..64).map(|n| crate::tests::test_dab([(n % 32 * PAGE_SIZE + 128) as f32, (n / 32 * PAGE_SIZE + 128) as f32], [1., 0., 1., 1.], 1.)).collect::<Vec<_>>();
    let mask_dabs = (0..32).map(|n| crate::tests::test_dab([(n % 32 * PAGE_SIZE + 128) as f32, (n / 32 * PAGE_SIZE + 128) as f32], [0., 0., 0., 1.], 0.4)).collect::<Vec<_>>();
    let color_damage = color_dabs.iter().copied().map(layer_render::Dab::bounds).fold(layer_core::Rect::EMPTY, layer_core::Rect::union);
    let mask_damage = mask_dabs.iter().copied().map(layer_render::Dab::bounds).fold(layer_core::Rect::EMPTY, layer_core::Rect::union);
    let mut dabs = color_dabs.clone();
    dabs.extend(mask_dabs.iter().copied());
    let batches = [
        layer_render::DabBatch { first_dab: 0, dab_count: color_dabs.len() as u32, ..crate::test_support::dab_batch(target, contact_style(), color_damage) },
        layer_render::DabBatch { first_dab: color_dabs.len() as u32, dab_count: mask_dabs.len() as u32, stroke_id: layer_core::StrokeId(2), ..crate::test_support::dab_batch(mask, contact_style(), mask_damage) },
    ];
    let pending_doc = |base: &Document| {
        let mut copy = base.clone();
        copy.artwork.paint.get_mut(paint).unwrap().raster = RasterRevision::pending();
        *copy.target_raster_mut(mask).unwrap() = RasterRevision::pending();
        copy
    };
    let whole_doc = pending_doc(&doc);
    let whole_frame = FramePacket { dabs: &dabs, dab_batches: &batches, view: view([256; 2]), ..crate::test_support::packet(whole_doc.scene(), extent) };
    let renderer = || crate::memory::memory_tests::renderer(doc.composition().color, layer_core::DeviceMemoryFacts { budget_bytes: Some(4 << 30), ..Default::default() }).unwrap();
    let ready = |r: &mut WgpuRasterizer, packet: FramePacket<'_>| wait_until("the frame becomes ready", || r.raster_dependencies_ready(packet, None).then_some(()).ok_or(()));
    let mut whole = renderer();
    let base = whole.raster_tiers.raster.used();
    ready(&mut whole, whole_frame);
    let admission = whole.restore_preflight.as_ref().unwrap().native.as_ref().unwrap();
    let (outputs, readback, full, held) = (admission.bytes, admission.readback, admission.allocation.bytes(), whole.raster_tiers.raster.used());
    let whole_comparisons = admission.comparisons.as_ref().unwrap().len() as u64 * crate::native_tiles::comparison::STRIDE;
    assert!(admission.whole() && outputs >= readback, "the unconstrained fixture admits a whole capture of many outputs: outputs {outputs}, readback {readback}");
    let largest = 256 * 1024;
    let window = outputs / 2 + capture_readback(largest, largest, 0);
    crate::test_support::submit_settled(&mut whole, whole_frame);
    let expected_color = backing(&whole_doc.artwork.paint.get(paint).unwrap().raster);
    let expected_mask = backing(mask_raster(&whole_doc));
    drop(whole);

    let run_doc = pending_doc(&doc);
    let frame = FramePacket { dabs: &dabs, dab_batches: &batches, view: view([256; 2]), ..crate::test_support::packet(run_doc.scene(), extent) };
    let mut r = renderer();
    let (wake_tx, wake_rx) = mpsc::channel();
    r.set_raster_preparation_wake(Arc::new(move || { let _ = wake_tx.send(()); }));
    let budget = r.factory.memory_budget().clone();
    let other = budget.register_owner(layer_core::MemoryOwnerKind::Other, layer_core::MemoryClass::Pinned, Some(budget.snapshot().devices[0].device));
    let limit = |r: &WgpuRasterizer| r.memory.raster_owner().gpu_working_limit();
    let room = (held - base - full).saturating_add(window);
    let pin = limit(&r).saturating_sub(r.raster_tiers.raster.used()).saturating_sub(room);
    other.report(layer_core::MemoryReport { gpu_bytes: pin, pinned_gpu_bytes: pin, ..Default::default() });
    budget.flush_reports();
    let revision = run_doc.artwork.paint.get(paint).unwrap().raster.clone();
    let mask_revision = mask_raster(&run_doc).clone();
    let worker_holds_window = |r: &WgpuRasterizer| r.raster.as_ref().and_then(|runtime| runtime.worker.as_ref()).is_some_and(|worker| worker.pending.used() != 0);
    let settle_sleeps = ("settling", crate::frame_demand::Outstanding::Blocked(crate::frame_demand::Input::Gpu));
    let mut presentation = Some(r.prioritize_raster_presentation());
    let (mut submitted, mut held_rollover, mut window_admissions, mut settling_use, mut max_comparisons) = (false, false, 0, None, 0u64);
    wait_until(format_args!("a capture of {outputs} bytes never published within a {room} byte raster room (submitted, settling, terms)"), || {
        if revision.try_data().is_some() && mask_revision.try_data().is_some() { return Ok(()); }
        let (before, settling) = (crate::test_support::PassCounts::snapshot(), r.settling.is_some());
        r.poll_pending(frame.view).unwrap();
        if settling && r.settling.is_some() { window_admissions += crate::test_support::PassCounts::snapshot().delta(before).raster_admissions; }
        if r.can_submit() && let std::task::Poll::Ready(result) = r.submit_when_ready(if submitted { FramePacket { dabs: &[], dab_batches: &[], ..frame } } else { frame }, None) { result.unwrap(); submitted = true; }
        let physical = r.telemetry().resident_bytes;
        let device = budget.snapshot().devices[0].limit_bytes;
        assert!(physical.saturating_add(pin) <= device, "the capture exceeded the device limit: physical {physical} beside a {pin} byte pin, limit {device}");
        if let Some(pending) = r.settling.as_ref() {
            let comparison_bytes = pending.capture.as_ref().and_then(|job| job.frame.capture.as_ref()?.comparisons.as_ref())
                .or_else(|| pending.native_admission.as_ref()?.comparisons.as_ref())
                .map_or(0, |comparisons| comparisons.len() as u64 * crate::native_tiles::comparison::RESULT_BYTES);
            max_comparisons = max_comparisons.max(comparison_bytes);
            if pending.capture.is_some() {
                let used = r.raster_tiers.raster.used();
                let started = *settling_use.get_or_insert(used);
                assert!(used <= started, "a capture window was held beside its predecessor: raster storage grew from {started} to {used} while settling");
            }
        }
        if presentation.is_some() && worker_holds_window(&r) && r.outstanding_terms().contains(&settle_sleeps) {
            held_rollover = true;
            while wake_rx.try_recv().is_ok() {}
            let returned = r.settling.as_ref().and_then(|pending| pending.capture.as_ref()).unwrap().returned.clone();
            returned.lock().unwrap().merge(r.raster_tiers.admitted.wanting(crate::residency::Class::Authored, 1).overcommit());
            r.poll_pending(frame.view).unwrap();
            assert_eq!(returned.lock().unwrap().bytes(), 1, "a forced poll admits no window that demand holds asleep on its worker");
            drop(returned.lock().unwrap().split(1));
            presentation = None;
            wake_rx.recv_timeout(READBACK_TIMEOUT).expect("worker returning a window must wake the settling renderer");
        }
        r.wait_idle().unwrap();
        Err((submitted, r.settling.is_some(), r.outstanding_terms()))
    });
    drop(presentation);
    assert_eq!(window_admissions, 0, "a capture window rolls over onto the storage its predecessor returned, never a fresh raster admission");
    assert!(held_rollover, "the rollover never slept on the worker while it held the previous window");
    assert!(max_comparisons > 0 && max_comparisons < whole_comparisons, "comparison storage must stay bounded by the window, not the whole stroke: max {max_comparisons}, whole {whole_comparisons}");
    let data = revision.wait_data().unwrap();
    assert_eq!(data.tiles.keys().filter(|key| key.plane == RasterPlane::Color).count(), 64, "the windowed capture published every painted tile");
    let failures = data.tiles.values().filter_map(|tile| tile.wait_backing().err()).collect::<BTreeSet<_>>();
    assert!(failures.is_empty(), "every windowed output reached its backing: {failures:?}");
    assert_eq!(backing(&revision), expected_color, "windowed color pixels must match whole capture");
    assert_eq!(backing(&mask_revision), expected_mask, "windowed mask pixels must match whole capture");
    drop(other);
}

#[test]
fn a_stroke_over_more_native_output_than_one_publication_commits_in_bounded_windows() {
    let extent = [8192, 8448];
    let mut doc = paint_document(extent, "Wide stroke");
    set_color(&mut doc, DocumentColor { depth: SampleDepth::F32, ..Default::default() });
    let id = target(&doc);
    let mut dab = crate::layer_tests::dab([0.2, 0.4, 0.6, 1.]);
    dab.center = layer_core::Point { x: 4096., y: 4224. };
    dab.radii = [8192.; 2];
    let style = layer_render::DabStyle { contact: Some(Default::default()), ..crate::tests::test_style(BrushExecution::Dry) };
    let batch = crate::test_support::dab_batch(id, style, layer_core::Rect::from_extent(extent));
    let window = |r: &WgpuRasterizer| {
        let open = r.settling.as_ref().and_then(|pending| pending.capture.as_ref()?.frame.capture.as_ref())
            .map_or(0, |capture| capture.outputs.iter().map(|output| tile_output_bytes(&output.tile)).sum::<u64>());
        let staged = r.raster.as_ref().and_then(|rt| rt.worker.as_ref()).map_or(0, |w| w.staging.used());
        open.max(staged)
    };
    let memory = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts { override_bytes: Some(32 << 30), ..Default::default() });
    let device = layer_core::DeviceMemoryFacts { budget_bytes: Some(32 << 30), ..Default::default() };
    let mut r = crate::memory::memory_tests::renderer_in_budget(doc.composition().color, device, memory).unwrap();
    crate::test_support::submit_ready(&mut r, FramePacket { view: view([256; 2]), reset_layers: true, ..crate::test_support::packet(doc.scene(), extent) }).unwrap();
    let mut stroke = doc.clone();
    paint_mut(&mut stroke).raster = RasterRevision::pending();
    let revision = paint(&stroke).raster.clone();
    let mut widest = 0;
    crate::test_support::submit_settled_with(&mut r, FramePacket { dabs: &[dab], dab_batches: std::slice::from_ref(&batch), view: view([256; 2]),
        ..crate::test_support::packet(stroke.scene(), extent) }, |r| widest = widest.max(window(r)), |_| {});
    let data = revision.try_data().expect("the stroke's revision is published").unwrap();
    let tiles = data.tiles.iter().filter(|(key, _)| key.plane == RasterPlane::Color).collect::<Vec<_>>();
    assert_eq!(tiles.len(), 32 * 33);
    assert!(tiles.iter().map(|(_, tile)| tile_output_bytes(tile)).sum::<u64>() > layer_core::raster::MAX_PUBLICATION_BYTES);
    for (key, tile) in tiles { tile.wait_backing().unwrap_or_else(|error| panic!("{key:?}: {error}")); }
    assert!((1..=layer_core::raster::MAX_PUBLICATION_BYTES).contains(&widest), "one capture window held {widest} bytes of native output");
}

#[test]
fn native_mask_capture_consumes_preflight_and_preserves_unchanged_working_names() {
    use layer_core::raster::ContentName;
    for in_place in [false,true] {
        for changed in [false,true] {
            let color=DocumentColor {space:RgbSpace::Srgb,depth:SampleDepth::U8};
            let mut document=paint_document([256;2],"native semantic names");set_color(&mut document,color);
            let descriptor=RasterPlane::Mask.descriptor(color);
            let mut mask=reveal_all([256;2],[0;2]);
            mask.source.raster=RasterRevision::backed(RasterData {tiles:[(TileKey {plane:RasterPlane::Mask,coordinate:[0;2]},
                RasterTile::backed(TileBlob::encode(descriptor,&vec![0;65536]).unwrap()))].into(),watercolor:None});
            set_mask(&mut document,mask);
            let target=mask_target(&document);
            let mut r=WgpuRasterizer::new_native_headless(color).unwrap();
            let transfer=r.prepare_native_transfer(color.space).unwrap();
            r.native_edit=Some(NativeEdit::with_mode(&r,transfer,in_place));
            crate::test_support::submit_ready(&mut r,packet(&document,true)).unwrap();
            let dabs=[crate::layer_tests::dab([0.,0.,0.,1.])];
            let batches=[contact_batch(target)];let plans=[Vec::<BrushTile>::new()];
            let required=FramePacket {dabs:&dabs,dab_batches:&batches,..packet(&document,false)};
            reconcile(&mut r,required,&plans);
            let live=ContentName::fresh();
            let mut authored=submission::CommandEncoder::new(&r.device,&Default::default());
            let receipt=authored.submission();let intent=r.raster_intent(target,RasterPlane::Mask,[0;2]).unwrap();
            let write=r.layer_masks.pages.get_mut(&(target,[0;2])).unwrap().write(&intent,&receipt).unwrap();
            drop(authored.color_pass("authored mask fixture",&write.value().view,wgpu::LoadOp::Clear(wgpu::Color {
                r:if changed {0.25}else {0.},g:0.,b:0.,a:1.})));
            let written=write.publish(live);r.record_raster_write(target,written).unwrap();authored.submit(&r.queue);
            *document.target_raster_mut(target).unwrap()=RasterRevision::pending();
            assert!(r.prepare_raster_outputs(packet(&document,false),&[]));
            assert!(r.restore_preflight.as_ref().unwrap().native.as_ref().unwrap().readback>65536);
            r.reconcile_rasters(packet(&document,false),false,&[]).unwrap();
            let reserved=r.restore_preflight.as_ref().unwrap().native.as_ref().unwrap().comparisons.as_ref().unwrap().buffer().clone();
            let mut commands=submission::CommandEncoder::new(&r.device,&Default::default());
            let receipt=commands.submission();
            r.layer_masks.prepare(&r.device,&mut commands,(document.scene(),&[],None),[256;2],false,&mut r.selection_clip).unwrap();
            let mut job=r.prepare_native_rasters(document.scene(),None,Some(&receipt)).unwrap().unwrap();
            assert_eq!(job.frame.capture.as_ref().unwrap().comparisons.as_ref().unwrap().buffer(),&reserved,"capture must consume the pre-authored admission");
            let tile=job.pending[0].tile().clone();assert_eq!(tile.content_version().resolved(),None);
            while r.step_native_rasters(&mut job,&mut commands,MAX_BATCH_TILES).unwrap().is_some() {}
            assert_eq!(tile.content_version().resolved(),None);
            assert!(job.frame.capture.as_ref().unwrap().outputs[0].comparison.is_some());
            commands.submit(&r.queue);
            job.frame.capture.take().unwrap().finish().unwrap();
            r.finish_native_rasters(job.frame,true).unwrap();
            assert_eq!(tile.content_version().matches(&live.into()),Some(!changed),"in_place={in_place} changed={changed}");
            let selected=r.raster_intent(target,RasterPlane::Mask,[0;2]).unwrap();
            assert_eq!(selected.version().matches(&tile.content_version()),Some(true));
            assert!(r.layer_masks.pages[&(target,[0;2])].read(selected.version().clone(),None).is_ok());
            assert_eq!(&*tile.wait_backing().unwrap().decode_on_worker().unwrap(),&vec![if changed {64}else {0};65536]);
        }
    }
}

#[test]
fn evicting_all_color_between_capture_windows_preserves_active_secondary_and_resolved_unchanged_inputs() {
    use layer_core::raster::ContentName;
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let extent = [4 * PAGE_SIZE, PAGE_SIZE];
    let mut doc = paint_document(extent, "evict between capture windows");
    set_color(&mut doc, color);
    let tid = target(&doc);
    let u8_tile = |rgba: [u8; 4]| RasterTile::backed(TileBlob::encode(color.paint_descriptor(), &rgba.repeat(65536)).unwrap());
    let initial = RasterData {
        tiles: [
            (TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, u8_tile([10, 20, 30, 255])),
            (TileKey { plane: RasterPlane::Color, coordinate: [1, 0] }, u8_tile([40, 50, 60, 255])),
            (TileKey { plane: RasterPlane::Color, coordinate: [2, 0] }, u8_tile([64, 128, 192, 255])),
            (TileKey { plane: RasterPlane::Color, coordinate: [3, 0] }, u8_tile([70, 80, 90, 255])),
        ].into(),
        watercolor: None,
    };
    *doc.target_raster_mut(tid).unwrap() = RasterRevision::backed(initial);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    pollster::block_on(r.compilation.prepare_all(r.native_edit.as_ref().unwrap().required_pipelines(color.depth))).unwrap();
    crate::test_support::submit_ready(&mut r, packet(&doc, true)).unwrap();

    let dabs: Vec<_> = (0..4).map(|x| crate::tests::test_dab([(x * PAGE_SIZE + 128) as f32, 128.], [1.; 4], 1.)).collect();
    let damage = dabs.iter().copied().map(layer_render::Dab::bounds).fold(layer_core::Rect::EMPTY, layer_core::Rect::union);
    let batch = layer_render::DabBatch { dab_count: dabs.len() as u32, damage, ..contact_batch(tid) };
    let required = FramePacket { dabs: &dabs, dab_batches: std::slice::from_ref(&batch), ..packet(&doc, false) };
    let plans = brush_tiles::plan_packet(required, |id| required.scene.target_extent(id)).unwrap();
    reconcile(&mut r, required, &plans);
    assert_eq!(r.paint_layers[0].pages.len(), 4);
    for page in &mut r.paint_layers[0].pages { page.secondary = None; }

    let mut authored = submission::CommandEncoder::new(&r.device, &Default::default());
    let receipt = authored.submission();
    let intent0 = r.raster_intent(tid, RasterPlane::Color, [0, 0]).unwrap();
    let write0 = r.paint_layers[0].pages.iter_mut().find(|p| p.coordinate == [0, 0]).unwrap().write(false, &intent0, &receipt).unwrap();
    drop(authored.color_pass("window 0 tile", &write0.value().view, wgpu::LoadOp::Clear(wgpu::Color { r: 0.5, g: 0.25, b: 0.125, a: 1. })));
    let written0 = write0.publish(ContentName::fresh());
    r.record_raster_write(tid, written0).unwrap();

    let intent1 = r.raster_intent(tid, RasterPlane::Color, [1, 0]).unwrap();
    let spare = resident::Resident::unwritten(r.create_page_surface(&r.raster_tiers.paint, "active secondary fixture"));
    let page1 = r.paint_layers[0].pages.iter_mut().find(|p| p.coordinate == [1, 0]).unwrap();
    page1.secondary = Some(spare);
    let write1 = page1.write(true, &intent1, &receipt).unwrap();
    drop(authored.color_pass("active secondary tile", &write1.value().view, wgpu::LoadOp::Clear(wgpu::Color { r: 0.125, g: 0.5, b: 0.75, a: 1. })));
    let written1 = write1.publish(ContentName::fresh());
    page1.active_secondary = true;
    r.record_raster_write(tid, written1).unwrap();

    let intent2 = r.raster_intent(tid, RasterPlane::Color, [2, 0]).unwrap();
    let (pending_tile2, pending_writer2) = RasterTile::pending_from_live(color.paint_descriptor(), intent2.version().clone());
    let write2 = r.paint_layers[0].pages.iter_mut().find(|p| p.coordinate == [2, 0]).unwrap().write(false, &intent2, &receipt).unwrap();
    let written2 = write2.publish(pending_tile2.content_version());
    r.record_raster_write(tid, written2).unwrap();

    authored.submit(&r.queue);
    crate::test_support::complete(&r);
    assert!(r.raster.as_ref().unwrap().targets[&tid].contents.modified([2, 0]));
    assert!(r.paint_layers[0].pages.iter().find(|p| p.coordinate == [1, 0]).unwrap().active_secondary);

    *doc.target_raster_mut(tid).unwrap() = RasterRevision::pending();
    assert!(r.prepare_raster_outputs(packet(&doc, false), &[]));
    r.reconcile_rasters(packet(&doc, false), false, &[]).unwrap();
    let abandoned = r.prepare_native_rasters(doc.scene(), None, None).unwrap().unwrap();
    assert!(r.raster.as_ref().unwrap().targets[&tid].contents.capturing().is_some());
    drop(abandoned);
    assert!(r.raster.as_ref().unwrap().targets[&tid].contents.capturing().is_none(), "dropping a capture job must release its page pins");

    *doc.target_raster_mut(tid).unwrap() = RasterRevision::pending();
    assert!(r.prepare_raster_outputs(packet(&doc, false), &[]));
    r.reconcile_rasters(packet(&doc, false), false, &[]).unwrap();
    let mut job = r.prepare_native_rasters(doc.scene(), None, None).unwrap().unwrap();
    r.restore_preflight = None;
    assert!(r.settling.is_none());
    assert_eq!(job.pending.len(), 3);

    let tile_bytes = tile_output_bytes(job.pending[0].tile());
    let held_room = {
        let alloc = &mut job.frame.capture.as_mut().unwrap().allocation;
        let extra = alloc.bytes().saturating_sub(tile_bytes);
        alloc.split(extra).unwrap()
    };
    let mut enc0 = submission::CommandEncoder::new(&r.device, &Default::default());
    assert!(r.step_native_rasters(&mut job, &mut enc0, MAX_BATCH_TILES).unwrap().is_some());
    enc0.submit(&r.queue);
    assert_eq!(job.pending.len(), 2);

    pending_writer2.resolve(false).unwrap();
    assert!(!r.raster.as_ref().unwrap().targets[&tid].contents.modified([2, 0]), "resolving an earlier comparison clears modified mid-capture");
    assert_eq!(r.pinned_paint_bytes(), r.walked_pinned_paint_bytes());
    let (evicted, _leases) = r.evict_color(u64::MAX, &[], &[]);
    assert_eq!(evicted.len(), 2, "eviction between windows drops only the unrelated page and the inactive spare");
    assert!(r.paint_layers[0].pages.iter().all(|p| p.coordinate != [3, 0]), "unrelated backed page must be evicted");
    let page1 = r.paint_layers[0].pages.iter().find(|p| p.coordinate == [1, 0]).expect("active secondary page must survive spare eviction");
    assert!(page1.secondary.is_none() && !page1.active_secondary, "take_spare must promote the active secondary surface into primary");
    assert!(r.paint_layers[0].pages.iter().any(|p| p.coordinate == [2, 0]), "resolved-unchanged capture page must stay resident without self.settling");

    job.frame.capture.as_mut().unwrap().allocation.merge(held_room);
    let mut enc1 = submission::CommandEncoder::new(&r.device, &Default::default());
    while r.step_native_rasters(&mut job, &mut enc1, MAX_BATCH_TILES).unwrap().is_some() {}
    enc1.submit(&r.queue);
    job.frame.capture.take().unwrap().finish().unwrap();
    r.finish_native_rasters(job.frame, true).unwrap();

    let published = doc.target_raster(tid).unwrap().wait_data().unwrap();
    for coord in [[0, 0], [1, 0], [2, 0]] {
        let tile = &published.tiles[&TileKey { plane: RasterPlane::Color, coordinate: coord }];
        assert_eq!(tile.descriptor(), color.paint_descriptor());
        assert!(tile.wait_backing().is_ok());
    }
    let tile2 = published.tiles[&TileKey { plane: RasterPlane::Color, coordinate: [2, 0] }].wait_backing().unwrap().decode_on_worker().unwrap();
    assert_eq!(&tile2[..4], &[64, 128, 192, 255], "resolved-unchanged tile preserved its exact pixels across eviction");
    let tile1 = published.tiles[&TileKey { plane: RasterPlane::Color, coordinate: [1, 0] }].wait_backing().unwrap().decode_on_worker().unwrap();
    assert_ne!(&tile1[..4], &[40, 50, 60, 255], "promoted active secondary page captured its new paint rather than the evicted spare");

    let (post, _) = r.evict_color(u64::MAX, &[], &[]);
    assert_eq!(post.len(), 3, "every captured page becomes evictable once published");
    assert!(r.paint_layers[0].pages.is_empty());
}

#[test]
fn queued_ink_then_stamp_stroke_saves_both_strokes_intact() {
    use layer_core::{BrushStabilization, BrushTaper, DefaultBrushPreset, default_brush};
    use layer_engine::InstantFeedbackConfig;
    let extent = [1024u32, 512];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let mut doc = Document::new(
        PortableId::random(),
        extent[0],
        extent[1],
        layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
    );
    set_color(&mut doc, color);
    let tid = target(&doc);

    let mut ink = default_brush(DefaultBrushPreset::GPen);
    ink.diameter = 48.0;
    ink.color_rgba_linear = [0.9, 0.1, 0.1, 1.0];
    ink.mappings = Arc::from([]);
    ink.taper = BrushTaper::default();
    ink.stabilization = BrushStabilization { strength: 0.0, ..ink.stabilization };
    assert!(!ink.is_stamp());

    let mut stamp = default_brush(DefaultBrushPreset::Paintbrush);
    stamp.diameter = 48.0;
    stamp.color_rgba_linear = [0.1, 0.2, 0.9, 1.0];
    stamp.mappings = Arc::from([]);
    stamp.taper = BrushTaper::default();
    stamp.stabilization = BrushStabilization { strength: 0.0, ..stamp.stabilization };
    assert!(stamp.is_stamp());

    let ev = |seq: u64, phase: PenPhase, pos: [f32; 2]| PenEvent {
        timestamp_ns: seq * 10_000_000,
        pressure: 1.0,
        ..crate::test_support::pen(seq, phase, pos, SampleFlags::PRIMARY)
    };
    let ink_events = [
        ev(1, PenPhase::Down, [128.0, 64.0]),
        ev(2, PenPhase::Move, [128.0, 192.0]),
        ev(3, PenPhase::Move, [128.0, 384.0]),
        ev(4, PenPhase::Up, [128.0, 384.0]),
    ];
    let stamp_events = [
        ev(5, PenPhase::Down, [128.0, 384.0]),
        ev(6, PenPhase::Move, [384.0, 384.0]),
        ev(7, PenPhase::Move, [640.0, 384.0]),
        ev(8, PenPhase::Move, [896.0, 384.0]),
        ev(9, PenPhase::Up, [896.0, 384.0]),
    ];

    let (mut ref_input, mut ref_engine) = engine(doc.clone());
    ref_engine.set_view(view(extent), ViewTransform::IDENTITY);
    ref_engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();
    ref_engine.set_brush(ink.clone()).unwrap();
    for e in ink_events {
        ref_input.push(e).unwrap();
        ref_engine.capture_queued_contact(e);
    }
    flush(&mut ref_engine);
    assert_eq!(ref_engine.undo_len(), 1);
    ref_engine.set_brush(stamp.clone()).unwrap();
    for e in stamp_events {
        ref_input.push(e).unwrap();
        ref_engine.capture_queued_contact(e);
    }
    flush(&mut ref_engine);
    assert_eq!(ref_engine.undo_len(), 2);
    let ref_tiles = backing(&paint(ref_engine.document()).raster);
    for coord in [[0, 0], [0, 1], [1, 1], [2, 1], [3, 1]] {
        assert!(
            ref_tiles.contains_key(&TileKey { plane: RasterPlane::Color, coordinate: coord }),
            "reference must cover tile {coord:?}"
        );
    }
    let ref_pixels = crate::test_support::canonical_pixels(ref_engine.backend_mut());

    for (hold_worker, multi_window) in [(false, false), (true, false), (true, true)] {
        let (mut input, mut live) = engine(doc.clone());
        live.set_view(view(extent), ViewTransform::IDENTITY);
        live.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();

        live.set_brush(ink.clone()).unwrap();
        for e in ink_events {
            input.push(e).unwrap();
            live.capture_queued_contact(e);
        }
        live.set_brush(stamp.clone()).unwrap();
        let queued_stamp = if multi_window { &stamp_events[..stamp_events.len() - 1] } else { &stamp_events[..] };
        for &e in queued_stamp {
            input.push(e).unwrap();
            live.capture_queued_contact(e);
        }

        let mut hold = hold_worker.then(|| live.backend_mut().prioritize_raster_presentation());
        let saved_limit = live.backend().raster_tiers.raster.limit();
        let mut pushed_up = !multi_window;
        let mut saw_multi_window = false;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let mut idle_held = 0u32;
        loop {
            live.render_frame().unwrap();
            crate::test_support::complete(live.backend());
            if live.raster_edit_pending() {
                assert!(
                    live.capture_artwork(0).is_err(),
                    "hold={hold_worker} multi={multi_window}: save must wait while strokes are settling"
                );
            }
            if !pushed_up && !live.has_pending_input() && live.backend().stamp.has_active() {
                let extra = live.backend().stamp_dest_bytes(false);
                let limit = live.backend().raster_tiers.raster.used().saturating_add(extra);
                live.backend_mut().raster_tiers.raster.set_limit(limit, 0);
                let up = *stamp_events.last().unwrap();
                input.push(up).unwrap();
                live.capture_queued_contact(up);
                pushed_up = true;
            }
            let cap = live.backend().stamp.merging_window_cap();
            if cap > 0 && cap < 4 {
                saw_multi_window = true;
            }
            if hold.is_some() && pushed_up && !live.has_pending_input() {
                idle_held += 1;
                if idle_held >= 2 {
                    hold = None;
                }
            }
            if pushed_up && !live.has_pending_input() && !live.raster_edit_pending() && live.undo_len() == 2 {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "hold={hold_worker} multi={multi_window}: strokes did not settle (undo={}, pending={})",
                live.undo_len(),
                live.raster_edit_pending()
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        drop(hold);
        live.backend_mut().raster_tiers.raster.set_limit(saved_limit, 0);
        if multi_window {
            assert!(saw_multi_window, "multi-window case must finish across multiple windows");
        }

        let capture = live.capture_artwork(0).unwrap();
        let mut bytes = Vec::new();
        write_capture(&capture, &mut bytes).unwrap();
        let loaded = read_document(bytes);
        let saved_tiles = backing(&paint(&loaded).raster);
        assert_eq!(
            saved_tiles, ref_tiles,
            "hold={hold_worker} multi={multi_window}: saved file tiles must preserve both ink A and stamp B"
        );

        let (_, mut reopened) = engine(loaded);
        reopened.set_view(view(extent), ViewTransform::IDENTITY);
        flush(&mut reopened);
        assert!(
            crate::test_support::max_error(&crate::test_support::canonical_pixels(reopened.backend_mut()), &ref_pixels) < 1e-3,
            "hold={hold_worker} multi={multi_window}: reopened saved drawing must match both strokes"
        );

        live.backend_mut().paint_layers.iter_mut().find(|l| l.id == tid).unwrap().pages.clear();
        {
            let mut enc = submission::CommandEncoder::new(&live.backend().device, &Default::default());
            live.backend_mut().evict_raster(u64::MAX, &[], &[], &mut enc);
        }
        assert!(
            crate::test_support::max_error(&crate::test_support::canonical_pixels(live.backend_mut()), &ref_pixels) < 1e-3,
            "hold={hold_worker} multi={multi_window}: live pixels after eviction must match both strokes"
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn large_inline_capture_streams_parts_with_overlap_and_recycles_within_worker_cap() {
    let extent = [4096, 4096];
    let mut doc = paint_document(extent, "Stream overlap");
    set_color(&mut doc, DocumentColor { depth: SampleDepth::F32, ..Default::default() });
    let id = target(&doc);
    let mut dab = crate::layer_tests::dab([0.3, 0.6, 0.2, 1.]);
    dab.center = layer_core::Point { x: 2048., y: 2048. };
    dab.radii = [4096.; 2];
    let style = layer_render::DabStyle { contact: Some(Default::default()), ..crate::tests::test_style(BrushExecution::Dry) };
    let batch = crate::test_support::dab_batch(id, style, layer_core::Rect::from_extent(extent));
    let memory = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts { override_bytes: Some(8 << 30), ..Default::default() });
    let device = layer_core::DeviceMemoryFacts { budget_bytes: Some(8 << 30), ..Default::default() };
    let mut r = crate::memory::memory_tests::renderer_in_budget(doc.composition().color, device, memory).unwrap();
    let v = view([256; 2]);
    crate::test_support::submit_ready(&mut r, FramePacket { view: v, reset_layers: true, ..crate::test_support::packet(doc.scene(), extent) }).unwrap();

    let mut stroke = doc.clone();
    paint_mut(&mut stroke).raster = RasterRevision::pending();
    let revision = paint(&stroke).raster.clone();
    let frame = FramePacket { dabs: &[dab], dab_batches: std::slice::from_ref(&batch), view: v, ..crate::test_support::packet(stroke.scene(), extent) };

    let mut presentation = Some(r.prioritize_raster_presentation());
    let (mut saw_part_while_recording, mut saw_overlap, mut max_staging, mut window_admissions) = (false, false, 0u64, 0u64);
    crate::test_support::submit_ready(&mut r, frame).unwrap();
    assert!(r.settling.is_some(), "256 MiB stroke must stream across parts instead of blocking inline");

    wait_until("streaming 256 MiB stroke finishes", || {
        if revision.try_data().is_some() {
            return Ok(());
        }
        let before = crate::test_support::PassCounts::snapshot();
        r.poll_pending(v).unwrap();
        if r.settling.is_some() {
            window_admissions += crate::test_support::PassCounts::snapshot().delta(before).raster_admissions;
        }
        if let Some(worker) = r.raster.as_ref().and_then(|rt| rt.worker.as_ref()) {
            let pending_batches = worker.pending.used();
            let staging = worker.staging.used();
            max_staging = max_staging.max(staging);
            if let Some(job) = r.settling.as_ref().and_then(|p| p.capture.as_ref()) {
                if pending_batches >= 1 && !job.pending.is_empty() {
                    saw_part_while_recording = true;
                }
                if pending_batches >= 2 && presentation.is_some() {
                    saw_overlap = true;
                }
            }
        }
        if presentation.is_some() && saw_overlap && !r.settling_ready() {
            presentation = None;
        }
        r.wait_idle().unwrap();
        Err((saw_part_while_recording, saw_overlap, max_staging, r.settling.is_some()))
    });
    drop(presentation);

    assert!(saw_part_while_recording, "worker must receive finished part while remaining tiles are still recording");
    assert!(saw_overlap, "second part must encode and hand off while first part is still on the worker");
    assert!(max_staging <= MAX_CAPTURE_BYTES - CAPTURE_CHUNK, "worker staging exceeded ceiling: {max_staging}");
    assert_eq!(window_admissions, 0, "later parts must recycle earlier parts without fresh raster admissions");

    let actual = backing(&revision);
    assert_eq!(actual.len(), 256);

    let mut reference = crate::memory::memory_tests::renderer_in_budget(
        doc.composition().color,
        layer_core::DeviceMemoryFacts { budget_bytes: Some(8 << 30), ..Default::default() },
        layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts { override_bytes: Some(8 << 30), ..Default::default() }),
    ).unwrap();
    crate::test_support::submit_ready(&mut reference, FramePacket { view: v, reset_layers: true, ..crate::test_support::packet(doc.scene(), extent) }).unwrap();
    let mut ref_stroke = doc.clone();
    paint_mut(&mut ref_stroke).raster = RasterRevision::pending();
    let ref_rev = paint(&ref_stroke).raster.clone();
    crate::test_support::submit_settled(
        &mut reference,
        FramePacket { dabs: &[dab], dab_batches: std::slice::from_ref(&batch), view: v, ..crate::test_support::packet(ref_stroke.scene(), extent) },
    );
    assert_eq!(actual, backing(&ref_rev));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn short_tablet_strokes_stay_single_part_and_long_canvas_strokes_stream_cleanly() {
    let style = layer_render::DabStyle { contact: Some(Default::default()), ..crate::tests::test_style(BrushExecution::Dry) };
    let v = view([256; 2]);
    for depth in [SampleDepth::U8, SampleDepth::F32] {
        let extent = [2048, 2048];
        for diameter in [512.0_f32, 1024.0, 2048.0] {
            let mut doc = paint_document(extent, "Short stroke");
            set_color(&mut doc, DocumentColor { depth, ..Default::default() });
            let id = target(&doc);
            let mut r = crate::memory::memory_tests::renderer(
                doc.composition().color,
                layer_core::DeviceMemoryFacts { unified: true, budget_bytes: Some(2 << 30), ..Default::default() },
            ).unwrap();
            crate::test_support::submit_ready(&mut r, FramePacket { view: v, reset_layers: true, ..crate::test_support::packet(doc.scene(), extent) }).unwrap();
            r.wait_idle().unwrap();
            r.frame_pace.pin_finish_cost(crate::frame_pace::FinishKind::StampMerge, 0.05);
            r.frame_pace.pin_finish_cost(crate::frame_pace::FinishKind::NativeCapture, 0.05);
            let mut stroke = doc.clone();
            paint_mut(&mut stroke).raster = RasterRevision::pending();
            let revision = paint(&stroke).raster.clone();
            let dab = crate::tests::test_dab([1024., 1024.], [0.8, 0.2, 0.1, 1.], diameter / 2.);
            let batch = crate::test_support::dab_batch(id, style.clone(), dab.bounds());
            let subs_before = r.metrics.submissions;
            let hold = r.prioritize_raster_presentation();
            crate::test_support::submit_ready(
                &mut r,
                FramePacket { dabs: &[dab], dab_batches: std::slice::from_ref(&batch), view: v, ..crate::test_support::packet(stroke.scene(), extent) },
            ).unwrap();
            assert!(r.settling.is_none(), "{depth:?} {diameter} px must stay inline single-part");
            assert_eq!(r.metrics.submissions - subs_before, 1, "{depth:?} {diameter} px must stay 1 submission");
            assert_eq!(r.raster.as_ref().unwrap().worker.as_ref().unwrap().pending.used(), 1, "{depth:?} {diameter} px must send 1 worker batch");
            drop(hold);
            let data = revision.wait_data().unwrap();
            for tile in data.tiles.values() {
                tile.wait_backing().unwrap();
            }
        }
    }

    for (extent, depth, expected_parts) in [
        ([6000, 4000], SampleDepth::U8, 2usize),
        ([6000, 4000], SampleDepth::F32, 7usize),
        ([9504, 6336], SampleDepth::U8, 4usize),
    ] {
        let mut doc = paint_document(extent, "Long canvas stroke");
        set_color(&mut doc, DocumentColor { depth, ..Default::default() });
        let id = target(&doc);
        let memory = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts { override_bytes: Some(8 << 30), ..Default::default() });
        let device = layer_core::DeviceMemoryFacts { budget_bytes: Some(8 << 30), ..Default::default() };
        let mut r = crate::memory::memory_tests::renderer_in_budget(doc.composition().color, device, memory).unwrap();
        crate::test_support::submit_ready(&mut r, FramePacket { view: v, reset_layers: true, ..crate::test_support::packet(doc.scene(), extent) }).unwrap();
        let mut stroke = doc.clone();
        paint_mut(&mut stroke).raster = RasterRevision::pending();
        let revision = paint(&stroke).raster.clone();
        let mut dab = crate::layer_tests::dab([0.4, 0.2, 0.7, 1.]);
        dab.center = layer_core::Point { x: extent[0] as f32 / 2., y: extent[1] as f32 / 2. };
        dab.radii = [extent[0] as f32, extent[1] as f32];
        let batch = crate::test_support::dab_batch(id, style.clone(), layer_core::Rect::from_extent(extent));
        let subs_before = r.metrics.submissions;
        let mut turns = 0usize;
        let mut max_staging = 0u64;
        crate::test_support::submit_ready(
            &mut r,
            FramePacket { dabs: &[dab], dab_batches: std::slice::from_ref(&batch), view: v, ..crate::test_support::packet(stroke.scene(), extent) },
        ).unwrap();
        assert!(r.settling.is_some());
        let expected_tiles = extent[0].div_ceil(PAGE_SIZE) as usize * extent[1].div_ceil(PAGE_SIZE) as usize;
        let mut parts = 0usize;
        let mut prev_pending_tiles = expected_tiles;
        wait_until("long canvas stroke finishes", || {
            if revision.try_data().is_some() {
                return Ok(());
            }
            let prev_outputs = r.settling.as_ref().and_then(|p| p.capture.as_ref()).map_or(0, |j| j.frame.capture.as_ref().map_or(0, |c| c.outputs.len()));
            r.poll_pending(v).unwrap();
            turns += 1;
            if let Some(worker) = r.raster.as_ref().and_then(|rt| rt.worker.as_ref()) {
                max_staging = max_staging.max(worker.staging.used());
            }
            if let Some(job) = r.settling.as_ref().and_then(|p| p.capture.as_ref()) {
                let cur_outputs = job.frame.capture.as_ref().map_or(0, |c| c.outputs.len());
                if (prev_outputs > 0 && cur_outputs == 0) || (job.pending.len() < prev_pending_tiles && cur_outputs == 0) {
                    parts += 1;
                }
                prev_pending_tiles = job.pending.len();
            } else if prev_outputs > 0 {
                parts += 1;
            }
            r.wait_idle().unwrap();
            Err((turns, parts))
        });
        let data = revision.wait_data().unwrap();
        assert_eq!(data.tiles.len(), expected_tiles);
        for tile in data.tiles.values() {
            tile.wait_backing().unwrap();
        }
        assert_eq!(parts, expected_parts, "{extent:?} {depth:?} expected {expected_parts} parts");
        assert!(max_staging <= MAX_CAPTURE_BYTES - CAPTURE_CHUNK, "{extent:?} {depth:?} staging={max_staging}");
        assert!(r.metrics.submissions > subs_before);
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_mid_stream_worker_failure_fails_the_whole_stroke_with_no_half_saved_revision() {
    let extent = [4096, 4096];
    let mut doc = paint_document(extent, "Mid-stream failure");
    set_color(&mut doc, DocumentColor { depth: SampleDepth::F32, ..Default::default() });
    let id = target(&doc);
    let style = layer_render::DabStyle { contact: Some(Default::default()), ..crate::tests::test_style(BrushExecution::Dry) };
    let v = view([256; 2]);
    let memory = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts { override_bytes: Some(8 << 30), ..Default::default() });
    let device = layer_core::DeviceMemoryFacts { budget_bytes: Some(8 << 30), ..Default::default() };
    let mut r = crate::memory::memory_tests::renderer_in_budget(doc.composition().color, device, memory).unwrap();
    crate::test_support::submit_ready(&mut r, FramePacket { view: v, reset_layers: true, ..crate::test_support::packet(doc.scene(), extent) }).unwrap();

    let mut base_doc = doc.clone();
    paint_mut(&mut base_doc).raster = RasterRevision::pending();
    let base_dab = crate::tests::test_dab([128., 128.], [0.1, 0.8, 0.2, 1.], 64.);
    let base_batch = crate::test_support::dab_batch(id, style.clone(), base_dab.bounds());
    crate::test_support::submit_settled(
        &mut r,
        FramePacket { dabs: &[base_dab], dab_batches: std::slice::from_ref(&base_batch), view: v, ..crate::test_support::packet(base_doc.scene(), extent) },
    );
    let pre_data = r.native_edit.as_ref().unwrap().backing[&id].clone();

    let mut stroke = base_doc.clone();
    paint_mut(&mut stroke).raster = RasterRevision::pending();
    let revision = paint(&stroke).raster.clone();
    let mut dab = crate::layer_tests::dab([0.9, 0.1, 0.2, 1.]);
    dab.center = layer_core::Point { x: 2048., y: 2048. };
    dab.radii = [4096.; 2];
    let batch = crate::test_support::dab_batch(id, style, layer_core::Rect::from_extent(extent));
    crate::test_support::submit_ready(
        &mut r,
        FramePacket { dabs: &[dab], dab_batches: std::slice::from_ref(&batch), view: v, ..crate::test_support::packet(stroke.scene(), extent) },
    ).unwrap();
    assert!(r.settling.is_some());

    let mut handed_first = false;
    let hold = r.prioritize_raster_presentation();
    wait_until("first part hands off to worker while more tiles remain", || {
        r.poll_pending(v).unwrap();
        r.wait_idle().unwrap();
        let worker_busy = r.raster.as_ref().and_then(|rt| rt.worker.as_ref()).is_some_and(|w| w.pending.used() >= 1);
        let more = r.settling.as_ref().and_then(|p| p.capture.as_ref()).is_some_and(|j| !j.pending.is_empty());
        if worker_busy && more {
            handed_first = true;
            return Ok(());
        }
        Err((worker_busy, more))
    });
    assert!(handed_first);
    drop(hold);

    wait_until("first part finishes saving on worker", || {
        if r.raster.as_ref().and_then(|rt| rt.worker.as_ref()).is_some_and(|w| w.pending.used() == 0) {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
        Err(())
    });
    assert!(r.settling.as_ref().and_then(|p| p.capture.as_ref()).is_some_and(|j| !j.pending.is_empty()));

    r.raster.as_ref().unwrap().set_backing_error(Some("mid-stream save error".into()));
    let err = r.poll_pending(v).expect_err("mid-stream worker error must fail the stroke");
    assert!(matches!(err, GpuRasterError::Effect(_)), "unexpected error: {err:?}");
    assert!(r.settling.is_none(), "failed mid-stream stroke must clear settling");
    assert!(matches!(revision.try_data(), Some(Err(_))), "failed mid-stream stroke must not publish a half-saved revision");
    assert!(r.raster.as_ref().unwrap().targets[&id].revision.failed(), "failed mid-stream stroke must mark target revision failed");
    assert!(Arc::ptr_eq(&r.native_edit.as_ref().unwrap().backing[&id], &pre_data), "backing must stay on pre-stroke revision with no half-saved tiles");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_unsubmitted_frame_with_parked_capture_stops_its_pending_revision() {
    let extent = [256, 256];
    let mut doc = paint_document(extent, "Abandoned parked capture");
    let id = target(&doc);
    let style = layer_render::DabStyle { contact: Some(Default::default()), ..crate::tests::test_style(BrushExecution::Dry) };
    let v = view(extent);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { view: v, reset_layers: true, ..crate::test_support::packet(doc.scene(), extent) });

    let dab = crate::tests::test_dab([128., 128.], [0.8, 0.2, 0.1, 1.], 32.);
    let batch = crate::test_support::dab_batch(id, style.clone(), dab.bounds());
    let discarded = RasterRevision::pending();
    paint_mut(&mut doc).raster = discarded.clone();
    r.test.discard_frame = true;
    crate::test_support::submit_ready(
        &mut r,
        FramePacket { dabs: &[dab], dab_batches: std::slice::from_ref(&batch), view: v, ..crate::test_support::packet(doc.scene(), extent) },
    ).unwrap();
    assert!(!r.test.discard_frame);
    assert!(r.settling.is_none());

    let retired = RasterRevision::pending();
    paint_mut(&mut doc).raster = retired.clone();
    let batch = layer_render::DabBatch { stroke_id: layer_core::StrokeId(2), ..crate::test_support::dab_batch(id, style, dab.bounds()) };
    let frame = FramePacket { dabs: &[dab], dab_batches: std::slice::from_ref(&batch), view: v, ..crate::test_support::packet(doc.scene(), extent) };
    let ready = wait_until("frame becomes ready before queue retirement", || {
        r.poll_pending(v).unwrap();
        crate::test_support::pace(&mut r);
        match r.submission_turn(frame, None) {
            layer_render::SubmissionTurn::Ready(ready) => Ok(ready),
            layer_render::SubmissionTurn::Held => Err(()),
            layer_render::SubmissionTurn::Refused(_, error) => panic!("unexpected refusal: {error}"),
        }
    });
    r.device.poll_binding().retire_lost(|| {});
    let err = r.submit_ready(ready, frame).expect_err("retired queue submission must fail");
    assert!(matches!(err, GpuRasterError::WaitFailed(_)), "unexpected error: {err:?}");
    assert!(r.settling.is_none());
    assert!(matches!(retired.failures().as_slice(), [layer_core::raster::RasterFailure::Stopped(_)]),
        "failed frame with parked capture must stop its pending revision: {:?}", retired.try_data());
    assert!(matches!(discarded.failures().as_slice(), [layer_core::raster::RasterFailure::Stopped(_)]),
        "discarded frame with parked capture must stop its pending revision: {:?}", discarded.try_data());
}
