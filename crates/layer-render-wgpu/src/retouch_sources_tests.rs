use super::*;
use crate::test_support::{Fixture, floats, pen, submit_encoded, view, wait_until};
use layer_core::{
    BrushSnapshot, Document, CoverageSnapshot, RasterOperation, RasterOperationKind, Point, Retouch,
    Edit, authored::{CoverageHandle, Occurrence, OccurrenceContent, OccurrenceHandle,
        PaintHandle, PaintSource, PortableId, RecordChange, SourceTarget},
    RetouchSource, color::source::rgba8_source,
};
use layer_engine::{
    CanvasEngine, InputProducer, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags,
    ViewTransform, input_queue,
};
use layer_render::{RetouchPreparation, ViewState};
#[path = "clone_tests.rs"]
mod clone;
#[path = "heal_tests.rs"]
mod heal;

impl RetouchSources {
    pub(crate) fn cached_pages(&self) -> usize { self.cache.pages.len() }
    fn page_bytes(&self) -> u64 {
        self.pool.iter().chain(self.cache.slots.iter().map(|s| &s.page)).map(|p| p.pixels.storage_bytes()).sum()
    }
    fn storage_bytes(&self) -> u64 { self.page_bytes() + self.uncharged_bytes() }
}

const SIZE: [u32; 2] = [768, 512];
const TARGET: SourceTarget = SourceTarget::Paint(PaintHandle::from_index(0));
const PHOTO: SourceTarget = SourceTarget::Paint(PaintHandle::from_index(1));
const TARGET_USE: OccurrenceHandle = OccurrenceHandle::from_index(0);
const PAPER_USE: OccurrenceHandle = OccurrenceHandle::from_index(1);
const PHOTO_USE: OccurrenceHandle = OccurrenceHandle::from_index(2);
const FILL: [f32; 4] = [1., 0., 0., 0.5];

fn pattern(x: u32, y: u32) -> [u8; 4] {
    [(x % 251) as u8, (y % 241) as u8, ((x / 3 + y / 5) % 256) as u8, 255]
}

fn linear(v: u8) -> f32 {
    let c = f32::from(v) / 255.;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn reference(x: u32, y: u32) -> [f32; 4] {
    let [r, g, b, _] = pattern(x, y).map(linear);
    [r, g, b, 1.]
}

fn over(top: [f32; 4], below: [f32; 4]) -> [f32; 4] {
    std::array::from_fn(|i| top[i] + below[i] * (1. - top[3]))
}

/// `top` over `below`, premultiplied linear, combined in `space`.
fn over_in(space: layer_core::BlendSpace, top: [f32; 4], below: [f32; 4]) -> [f32; 4] {
    let convert = |p: [f32; 4], f: fn(layer_core::color::RgbSpace, f64) -> f64| -> [f32; 4] {
        if p[3] <= 0. { return p; }
        std::array::from_fn(|i| if i == 3 { p[3] } else { (f(layer_core::color::RgbSpace::Srgb, f64::from(p[i] / p[3])) * f64::from(p[3])) as f32 })
    };
    if space == layer_core::BlendSpace::Linear {
        return over(top, below);
    }
    convert(over(convert(top, layer_core::color::RgbSpace::encode), convert(below, layer_core::color::RgbSpace::encode)), layer_core::color::RgbSpace::decode)
}

fn add_photo(doc: &mut Document, pixel: impl Fn(u32, u32) -> [u8; 4]) -> OccurrenceHandle {
    let extent = doc.composition().size;
    let paint = RecordChange::insert(&doc.artwork.paint, PaintSource { color_mode: Default::default(),
        domain: extent, base: Some(layer_core::authored::PaintBase::new((rgba8_source(extent, pixel)).into())),
        raster: Default::default(), operations: Default::default(),
    });
    let mut photo = Occurrence::new(OccurrenceContent::Paint(paint.handle), "Photo");
    photo.reference = true;
    let photo = RecordChange::insert(&doc.artwork.occurrences, photo);
    let handle = photo.handle;
    let stack_handle = doc.composition().result;
    let mut stack = doc.artwork.stacks.get(stack_handle).unwrap().clone();
    stack.entries.insert(1, handle);
    let stack = RecordChange::replace(&doc.artwork.stacks, stack_handle, Some(stack)).unwrap();
    doc.apply(Edit::Batch(vec![Edit::Paint(paint), Edit::Occurrence(photo), Edit::Stack(stack)])).unwrap();
    handle
}

fn photo_document(extent: [u32; 2], pixel: impl Fn(u32, u32) -> [u8; 4]) -> Document {
    let mut doc = Document::new(PortableId::random(), extent[0], extent[1],
        layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    assert_eq!(add_photo(&mut doc, pixel), PHOTO_USE);
    assert_eq!(doc.scene().source_target(PHOTO_USE), Some(PHOTO));
    doc
}

fn document(extent: [u32; 2]) -> Document { photo_document(extent, pattern) }

#[test]
fn a_retouch_source_keeps_its_accepted_view_until_submission() {
    let document=document([PAGE_SIZE;2]);
    let mut r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    r.ensure_document_metadata(document.composition().size,document.scene()).unwrap();
    let base=document.scene().paint_base(PHOTO).unwrap();
    submit_encoded(&mut r,|r,upload| {crate::test_support::query_ready(r,upload,|r,encoder|r.paint_base_tile(base,[0,0],encoder)).unwrap();});
    crate::test_support::complete(&r);
    let mut sources=RetouchSources::new(&mut r);
    let mut encoder=submission::CommandEncoder::new(&r.device,&Default::default());
    let mut complete=true;
    let view=sources.target_page(&mut r,PHOTO,None,[0,0],&mut encoder).unwrap().unwrap().take(&mut complete);
    assert!(complete,"the live photo page is complete");
    assert_eq!([view.texture().width(),view.texture().height()],[PAGE_SIZE;2]);
    crate::test_support::evict_sources(&mut r);
    let validation=r.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let output=r.device.create_texture(&wgpu::TextureDescriptor {label:None,size:view.texture().size(),mip_level_count:1,sample_count:1,
        dimension:wgpu::TextureDimension::D2,format:view.texture().format(),usage:wgpu::TextureUsages::COPY_DST|wgpu::TextureUsages::COPY_SRC,view_formats:&[]});
    encoder.copy_texture_to_texture(view.texture().as_image_copy(),output.as_image_copy(),output.size());encoder.submit(&r.queue);
    let error=pollster::block_on(validation.pop());
    assert!(error.is_none(),"a retouch input must survive pressure before its submission: {error:?}");
    for (index,pixel) in crate::test_support::float_pixels(&r,&output).into_iter().enumerate() {
        let expected=reference(index as u32%PAGE_SIZE,index as u32/PAGE_SIZE);
        assert!(pixel.into_iter().zip(expected).all(|(actual,expected)|(actual-expected).abs()<2e-6));
    }
}

fn set_blend(doc: &mut Document, blend: layer_core::BlendSpace) {
    let mut composition = doc.composition().clone();
    composition.blend = blend;
    let change = RecordChange::replace(&doc.artwork.compositions, doc.artwork.root, Some(composition)).unwrap();
    doc.apply(Edit::Composition(change)).unwrap();
}

fn occurrence_edit(doc: &Document, handle: OccurrenceHandle, update: impl FnOnce(&mut Occurrence)) -> Edit {
    let mut occurrence = doc.artwork.occurrences.get(handle).unwrap().clone();
    update(&mut occurrence);
    Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences, handle, Some(occurrence)).unwrap())
}

fn reveal_all(extent: [u32; 2]) -> CoverageSnapshot {
    CoverageSnapshot::reveal_all(CoverageHandle::from_index(0), extent, [0, 0])
}

fn flush(engine: &mut CanvasEngine<WgpuRasterizer>) {
    wait_until("the engine must settle", || {
        engine.render_frame().unwrap();
        let pending = [engine.has_pending_input(), engine.has_pending_document_edits(), engine.backend().next_frame()==layer_render::FrameDemand::Work];
        if pending.contains(&true) { Err(pending) } else { Ok(()) }
    });
}

fn engine(doc: Document, feedback: bool) -> (InputProducer<PenEvent>, CanvasEngine<WgpuRasterizer>) {
    let r = crate::memory::memory_tests::renderer(doc.composition().color,
        layer_core::DeviceMemoryFacts {budget_bytes: Some(2 << 30), ..Default::default()}).unwrap();
    let (input, consumer) = input_queue(256);
    let extent = doc.composition().size;
    let mut engine = CanvasEngine::new(r, doc, consumer, view(extent), ViewTransform::IDENTITY).unwrap();
    engine
        .set_brush(BrushSnapshot {
            color_rgba_linear: [0., 0., 1., 1.],
            diameter: 48.,
            hardness: 1.,
            flow: 1.,
            mappings: Arc::from([]),
            ..Default::default()
        })
        .unwrap();
    engine
        .set_instant_feedback(InstantFeedbackConfig { enabled: feedback, ..Default::default() })
        .unwrap();
    engine
        .append_raster_operation(TARGET, RasterOperation {
            placement: layer_core::Affine::IDENTITY,
            coverage: reveal_all(extent),
            kind: RasterOperationKind::Fill { edges: None, underfill: None, texture: Default::default(), color: FILL, alpha_locked: false },
        })
        .unwrap();
    flush(&mut engine);
    (input, engine)
}

fn draw(engine: &mut CanvasEngine<WgpuRasterizer>, input: &mut InputProducer<PenEvent>, event: PenEvent) {
    input.push(event).unwrap();
    let submitted=engine.backend().submitted_updates();
    wait_until("retouch input was not submitted",|| {
        engine.render_frame().unwrap();
        if engine.backend().submitted_updates()==submitted {Err(submitted)} else {Ok(())}
    });
}

fn stroke(engine: &mut CanvasEngine<WgpuRasterizer>, input: &mut InputProducer<PenEvent>, sequence: u64, from: [f32; 2], to: [f32; 2]) {
    draw(engine, input, pen(sequence, PenPhase::Down, from, SampleFlags::PRIMARY));
    for i in 1..8 {
        let t = i as f32 / 8.;
        let at = [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t];
        draw(engine, input, pen(sequence + i, PenPhase::Move, at, SampleFlags::PRIMARY));
    }
    draw(engine, input, pen(sequence + 8, PenPhase::Up, to, SampleFlags::PRIMARY));
    flush(engine);
}

fn estimated_stroke(engine: &mut CanvasEngine<WgpuRasterizer>, input: &mut InputProducer<PenEvent>,
    path: &[[f32; 2]], up: [f32; 2], updated: bool) {
    let estimated = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0);
    let corrected = |mut event: PenEvent| {
        event.pressure = 0.4;
        event.surface_position.y += 6.;
        event
    };
    let events: Vec<_> = path.iter().enumerate().map(|(i, &at)| {
        pen(1 + i as u64, if i == 0 { PenPhase::Down } else { PenPhase::Move }, at, estimated)
    }).collect();
    for (i, event) in events.iter().enumerate() {
        draw(engine, input, if !updated && i == 0 { corrected(*event) } else { *event });
        if updated && i == 1 {
            input.push(PenEvent { flags: SampleFlags(SampleFlags::CORRECTION.0 | SampleFlags::ESTIMATED.0), ..corrected(events[0]) }).unwrap();
            engine.render_frame().unwrap();
        }
    }
    draw(engine, input, pen(9, PenPhase::Up, up, SampleFlags::PRIMARY));
    flush(engine);
    if updated {
        for event in &events {
            input.push(PenEvent { flags: SampleFlags::CORRECTION, ..corrected(*event) }).unwrap();
        }
        flush(engine);
    }
}

/// What a clone reads for the target page at `page`, each pixel shifted by
/// `offset`, and whether every page it needed was ready.
fn sample(r: &mut WgpuRasterizer, page: [u32; 2], offset: [f32; 2]) -> (Vec<[f32; 4]>, bool) {
    let field = crate::test_support::page_texture(r, wgpu::TextureFormat::Rgba32Float);
    let view = field.create_view(&Default::default());
    let complete = wait_until("the clone source's pages must decode", || {
        match r.draw_retouch_source(&view, page.map(|v| v * PAGE_SIZE), [PAGE_SIZE; 2], [1.; 2], offset) {
            Err(pending @ (GpuRasterError::NotReady|GpuRasterError::Waiting(_))) => { crate::test_support::settle_decodes(r); Err(pending) },
            result => Ok(result.unwrap()),
        }
    });
    (floats(&crate::layer_tests::page_bytes(r, &field)), complete)
}

fn layer_page(r: &mut WgpuRasterizer, layer: SourceTarget, page: [u32; 2]) -> Vec<[f32; 4]> {
    let tile = submit_encoded(r, |r, encoder| crate::test_support::query_ready(r, encoder, |r, encoder| r.raw_layer_tile(layer, page, crate::residency::Class::Visible,crate::frame_demand::Allowance::Fresh, encoder).map(|tile|tile.map(crate::source_access::Sampled::uncertified))));
    tile.map_or_else(|| vec![[0.; 4]; (PAGE_SIZE * PAGE_SIZE) as usize], |tile| floats(&crate::layer_tests::page_bytes(r, &tile.texture)))
}

/// `layer`'s pixels, read back page by page.
fn pixels(r: &mut WgpuRasterizer, layer: SourceTarget) -> impl Fn(u32, u32) -> [f32; 4] + use<> {
    let pages: BTreeMap<_, _> = page_coordinates(PixelRect::full(r.target_extent(layer))).map(|c| (c, layer_page(r, layer, c))).collect();
    move |x, y| pages[&[x / PAGE_SIZE, y / PAGE_SIZE]][((y % PAGE_SIZE) * PAGE_SIZE + x % PAGE_SIZE) as usize]
}

fn target_coordinates(r: &WgpuRasterizer) -> BTreeSet<[u32; 2]> {
    let resident = r.paint_layers.iter().find(|l| l.id == TARGET).unwrap().pages.iter().map(|p| p.coordinate);
    resident.chain(r.native_color_coordinates(TARGET)).collect()
}

fn target_pages(r: &mut WgpuRasterizer) -> Vec<([u32; 2], Vec<[f32; 4]>)> {
    target_coordinates(r).into_iter().map(|c| (c, layer_page(r, TARGET, c))).collect()
}

fn close(a: [f32; 4], b: [f32; 4]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < 2e-3)
}

fn premultiplied(color: [f32; 4]) -> [f32; 4] {
    [color[0] * color[3], color[1] * color[3], color[2] * color[3], color[3]]
}

fn counts(engine: &CanvasEngine<WgpuRasterizer>) -> Counts {
    engine.backend().retouch.as_ref().unwrap().counts
}

#[test]
fn clone_reads_over_the_strokes_own_dabs_see_the_pixels_it_started_on() {
    let (mut input, mut engine) = engine(document(SIZE), false);
    engine.set_retouch(Some(RetouchSource::Editing));
    flush(&mut engine);
    let start = premultiplied(FILL);
    let blue = [0., 0., 1., 1.];
    draw(&mut engine, &mut input, pen(1, PenPhase::Down, [60., 64.], SampleFlags::PRIMARY));
    for (i, x) in [120., 180., 240., 300., 360.].into_iter().enumerate() {
        draw(&mut engine, &mut input, pen(2 + i as u64, PenPhase::Move, [x, 64.], SampleFlags::PRIMARY));
    }
    let displayed = engine.backend_mut().readback_srgb_rgba8().unwrap();
    let offset = (64 * SIZE[0] + 150) as usize * 4;
    assert_eq!(&displayed[offset..offset + 4], &[0, 0, 255, 255], "the stroke painted the live canvas");
    for page in [[0, 0], [1, 0]] {
        let (source, complete) = sample(engine.backend_mut(), page, [0.; 2]);
        assert!(complete);
        assert!(source.iter().all(|p| close(*p, start)), "page {page:?} reads the stroke's own dabs");
    }
    let (shifted, _) = sample(engine.backend_mut(), [0, 0], [37., -30.]);
    assert!(shifted[64 * 256 + 100..64 * 256 + 219].iter().all(|p| close(*p, start)));
    assert!(close(shifted[10 * 256 + 10], [0.; 4]), "above the layer reads nothing");

    draw(&mut engine, &mut input, pen(9, PenPhase::Up, [360., 64.], SampleFlags::PRIMARY));
    flush(&mut engine);
    let painted = layer_page(engine.backend_mut(), TARGET, [0, 0]);
    assert!(close(painted[64 * 256 + 150], blue), "the finished stroke painted its page: {:?}", painted[64 * 256 + 150]);
    let (after, _) = sample(engine.backend_mut(), [0, 0], [0.; 2]);
    assert!(after.iter().all(|p| close(*p, start)), "the finished stroke keeps its start");

    draw(&mut engine, &mut input, pen(10, PenPhase::Down, [60., 400.], SampleFlags::PRIMARY));
    draw(&mut engine, &mut input, pen(11, PenPhase::Move, [90., 400.], SampleFlags::PRIMARY));
    let committed = layer_page(engine.backend_mut(), TARGET, [0, 0]);
    let (second, complete) = sample(engine.backend_mut(), [0, 0], [0.; 2]);
    assert!(complete);
    assert!(close(second[64 * 256 + 150], blue), "a second stroke copies from the first");
    assert!(second.iter().zip(&committed).all(|(a, b)| close(*a, *b)));
    draw(&mut engine, &mut input, pen(12, PenPhase::Up, [90., 400.], SampleFlags::PRIMARY));
    flush(&mut engine);
}

#[test]
fn retouch_source_preserves_unmixed_perceptual_pixels() {
    for opacity in [0., 1.] {
        let mut doc = document(SIZE);
        set_blend(&mut doc, layer_core::BlendSpace::Perceptual);
        let edit = occurrence_edit(&doc, PAPER_USE, |o| o.reference = true);
        doc.apply(edit).unwrap();
        let (mut input, mut engine) = engine(doc, false);
        engine.append_raster_operation(TARGET, RasterOperation {
            placement: layer_core::Affine::IDENTITY,
            coverage: reveal_all(SIZE),
            kind: RasterOperationKind::Fill { edges: None, underfill: None, texture: Default::default(), color: [0.1433, 0.27534, 0.423, 1.], alpha_locked: false },
        }).unwrap();
        engine.set_layer_opacity(TARGET_USE, opacity).unwrap();
        engine.set_retouch(Some(RetouchSource::References));
        engine.set_retouch_points(&[Point { x: 40., y: 40. }]);
        flush(&mut engine);
        draw(&mut engine, &mut input, pen(1, PenPhase::Down, [600., 400.], SampleFlags::PRIMARY));
        let (actual, complete) = sample(engine.backend_mut(), [0, 0], [0.; 2]);
        assert!(complete);
        let expected = if opacity == 0. {
            let r = engine.backend();
            let cache = &r.retouch.as_ref().unwrap().cache;
            let (slot,expected)=&cache.pages[&[0,0]];
            let read=cache.slots[*slot].page.read(expected,None).unwrap();
            let texture=&read.value().texture;
            floats(&crate::layer_tests::page_bytes(r, texture))
        } else { layer_page(engine.backend_mut(), TARGET, [0, 0]) };
        let error = actual.iter().flatten().zip(expected.iter().flatten()).map(|(a,b)| (a-b).abs()).fold(0., f32::max);
        assert_eq!(error, 0., "opacity {opacity}: an unmixed source must keep its exact pixels");
    }
}

#[test]
fn current_and_below_lays_the_target_at_its_opacity_over_the_references() {
    for space in layer_core::BlendSpace::ALL {
        current_and_below_in(space);
    }
}
fn current_and_below_in(space: layer_core::BlendSpace) {
    let mut doc = document(SIZE);
    set_blend(&mut doc, space);
    let (mut input, mut engine) = engine(doc, false);
    engine.set_layer_opacity(TARGET_USE, 0.5).unwrap();
    engine.set_retouch(Some(RetouchSource::References));
    engine.set_retouch_points(&[Point { x: 40., y: 40. }]);
    flush(&mut engine);
    draw(&mut engine, &mut input, pen(1, PenPhase::Down, [600., 400.], SampleFlags::PRIMARY));
    let top = premultiplied(FILL).map(|v| v * 0.5);
    for offset in [[0., 0.], [13., 7.]] {
        let (source, complete) = sample(engine.backend_mut(), [0, 0], offset);
        assert!(complete);
        for (x, y) in [(20u32, 30u32), (100, 200), (230, 17)] {
            let expected = over_in(space, top, reference(x + offset[0] as u32, y + offset[1] as u32));
            let got = source[(y * 256 + x) as usize];
            assert!(close(got, expected), "{space:?} {offset:?} ({x},{y}): {got:?} != {expected:?}");
        }
    }
    let (half, _) = sample(engine.backend_mut(), [0, 0], [-5.5, 0.]);
    let [left, right] = [reference(94, 40), reference(95, 40)];
    let expected = over_in(space, top, std::array::from_fn(|i| (left[i] + right[i]) / 2.));
    assert!(close(half[40 * 256 + 100], expected), "a half-pixel shift blends neighbors in linear light");
    draw(&mut engine, &mut input, pen(2, PenPhase::Up, [600., 400.], SampleFlags::PRIMARY));
    flush(&mut engine);

    let edit = occurrence_edit(engine.document(), PHOTO_USE, |o| o.reference = false);
    engine.apply_edit(edit).unwrap();
    flush(&mut engine);
    draw(&mut engine, &mut input, pen(3, PenPhase::Down, [600., 400.], SampleFlags::PRIMARY));
    let (alone, _) = sample(engine.backend_mut(), [0, 0], [0.; 2]);
    assert!(alone.iter().all(|p| close(*p, premultiplied(FILL))), "with nothing marked the target alone is the source");
    draw(&mut engine, &mut input, pen(4, PenPhase::Up, [600., 400.], SampleFlags::PRIMARY));
    flush(&mut engine);
}

fn settle(r: &mut WgpuRasterizer, doc: &Document) {
    let mut frame = crate::test_support::packet(doc.scene(), [2560, 2560]);
    frame.composite_all = false;
    crate::test_support::submit_settled(r, frame);
}

#[test]
fn the_reference_cache_follows_its_frame_and_evicts_the_least_recent_page() {
    let mut doc = document([2560, 2560]);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    r.prepare_retouch(Some(&RetouchPreparation {execution:layer_core::BrushExecution::Clone,
        target: TARGET,
        retouch: Retouch { source: RetouchSource::References, references: Arc::new([PHOTO_USE].into()), ..Retouch::default() },
        points: vec![Point { x: 10., y: 10. }],
    }));
    settle(&mut r, &doc);
    let retouch = |r: &WgpuRasterizer| r.retouch.as_ref().unwrap().counts;
    let cached = |r: &WgpuRasterizer| r.retouch.as_ref().unwrap().cached_pages();
    assert_eq!(retouch(&r).captures, 9, "the ring around the focus point, clipped to the canvas");
    assert_eq!(cached(&r), 9);
    let (source, complete) = sample(&mut r, [1, 1], [0.; 2]);
    assert!(complete);
    assert!(close(source[5 * 256 + 7], reference(263, 261)));
    assert_eq!(retouch(&r).captures, 9, "cached pages are reused");

    let edit = occurrence_edit(&doc, TARGET_USE, |o| o.opacity = 0.25);
    doc.apply(edit).unwrap();
    settle(&mut r, &doc);
    assert_eq!(retouch(&r).captures, 9, "changing the target keeps the cache");

    let edit = occurrence_edit(&doc, PHOTO_USE, |o| o.opacity = 0.5);
    doc.apply(edit).unwrap();
    settle(&mut r, &doc);
    assert_eq!(retouch(&r).captures, 18, "changing a reference captures again");
    let (dimmed, _) = sample(&mut r, [1, 1], [0.; 2]);
    assert!(close(dimmed[5 * 256 + 7], reference(263, 261).map(|v| v * 0.5)));

    let SourceTarget::Paint(photo) = PHOTO else { unreachable!() };
    let mut source = doc.artwork.paint.get(photo).unwrap().clone();
    source.base = Some(layer_core::authored::PaintBase::new((rgba8_source([2560, 2560], |x, y| pattern(y, x))).into()));
    let change = RecordChange::replace(&doc.artwork.paint, photo, Some(source)).unwrap();
    doc.apply(Edit::Paint(change)).unwrap();
    settle(&mut r, &doc);
    let (swapped, _) = sample(&mut r, [1, 1], [0.; 2]);
    assert!(close(swapped[5 * 256 + 7], reference(261, 263).map(|v| v * 0.5)), "a replaced photo is a new frame");

    for y in 0..10 {
        for x in 0..10 {
            assert!(sample(&mut r, [x, y], [0.; 2]).1);
        }
    }
    assert!(cached(&r) <= REFERENCE_PAGES);
    let captures = retouch(&r).captures;
    let (first, _) = sample(&mut r, [0, 0], [0.; 2]);
    assert!(retouch(&r).captures > captures, "the least recently used page was evicted");
    assert!(close(first[3 * 256 + 3], reference(3, 3).map(|v| v * 0.5)), "an evicted page is captured again");
    settle(&mut r, &doc);
    let bytes = r.retouch.as_ref().unwrap().storage_bytes();
    let page = u64::from(PAGE_SIZE * PAGE_SIZE) * 16;
    assert_eq!(bytes, (16 + REFERENCE_PAGES as u64) * page + PARAMETER_BYTES, "idle sources keep only their pages");
    r.set_telemetry_enabled(true);
    assert!(r.telemetry().resident_bytes >= bytes);
    r.prepare_retouch(None);
    r.submit(crate::test_support::packet(doc.scene(), [2560, 2560])).unwrap();
    assert_eq!(r.retouch.as_ref().map_or(0, |retouch| retouch.storage_bytes()), 0);
}

const WIDE: [u32; 2] = [2560, 2560];

fn page_tone(x: u32, y: u32) -> [u8; 4] {
    [(x / PAGE_SIZE * 25) as u8, (y / PAGE_SIZE * 25) as u8, 200, 255]
}

fn wide_references() -> (Fixture, Retouch) {
    let mut doc = photo_document(WIDE, page_tone);
    let edit = occurrence_edit(&doc, PAPER_USE, |o| o.reference = true);
    doc.apply(edit).unwrap();
    let mut fixture = Fixture::new(doc);
    let retouch = Retouch { source: RetouchSource::References, references: Arc::new([PHOTO_USE, PAPER_USE].into()), ..Retouch::default() };
    let (r, packet) = fixture.frame();
    r.prepare_retouch(Some(&RetouchPreparation { execution: layer_core::BrushExecution::Clone, target: TARGET, retouch: retouch.clone(), points: Vec::new() }));
    crate::test_support::submit_settled(r, packet);
    (fixture, retouch)
}

#[test]
fn a_clone_batch_wider_than_the_reference_cache_copies_every_page_it_captured() {
    let (mut fixture, retouch) = wide_references();
    let (r, packet) = fixture.frame();
    let mut style = crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::CloneStamp);
    style.retouch = Some(retouch);
    let mut dab = crate::layer_tests::dab([0., 0., 0., 1.]);
    dab.center = Point { x: 1280., y: 1280. };
    dab.radii = [1920.; 2];
    let batch = crate::test_support::dab_batch(TARGET, style, dab.bounds());
    crate::test_support::submit_ready(r, FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), composite_all: false, ..packet }).unwrap();
    assert!(r.retouch.as_ref().unwrap().counts.captures > REFERENCE_PAGES as u64, "the batch reuses a reference page");
    let pixel = pixels(r, TARGET);
    for coordinate in page_coordinates(PixelRect::full(WIDE)) {
        let [x, y] = coordinate.map(|v| v * PAGE_SIZE + PAGE_SIZE / 2);
        let (got, expected) = (pixel(x, y), page_tone(x, y).map(linear));
        assert!(close(got, expected), "page {coordinate:?}: {got:?} != {expected:?}");
    }
}

#[test]
fn a_reference_page_bound_to_a_queued_draw_survives_an_internal_submission() {
    let (mut fixture, _) = wide_references();
    let r = &mut fixture.r;
    let mut sources = r.retouch_sources();
    let mapping = sources.mapping(r, &Gather { region: PixelRect::new(128, 128, 129, 129), scale: [1.; 2], offset: [0.; 2], stroke: None }).unwrap();
    let mut bound = submission::CommandEncoder::new(&r.device, &Default::default());
    let (views, complete) = sources.pages(r, &mapping, &mut bound).unwrap();
    assert!(complete);
    let donor = views[4].clone().unwrap();
    r.uploads.finish(&bound);
    bound.submit(&r.queue);
    let mut encoder = submission::CommandEncoder::new(&r.device, &Default::default());
    for coordinate in page_coordinates(PixelRect::full(WIDE)).filter(|c| c[0] > 1 || c[1] > 1) {
        sources.capture_reference(r, coordinate, true, &mut encoder).unwrap();
    }
    assert!(sources.counts.captures > REFERENCE_PAGES as u64, "the captures reuse reference pages");
    let output = r.device.create_texture(&wgpu::TextureDescriptor {label:None,size:donor.texture().size(),mip_level_count:1,sample_count:1,
        dimension:wgpu::TextureDimension::D2,format:donor.texture().format(),usage:wgpu::TextureUsages::COPY_DST|wgpu::TextureUsages::COPY_SRC,view_formats:&[]});
    encoder.copy_texture_to_texture(donor.texture().as_image_copy(), output.as_image_copy(), output.size());
    r.uploads.finish(&encoder);
    encoder.submit(&r.queue);
    let (got, expected) = (crate::test_support::float_pixels(r, &output)[128 * 256 + 128], page_tone(128, 128).map(linear));
    assert!(close(got, expected), "the queued draw reads its donor: {got:?} != {expected:?}");
}

#[test]
fn a_reference_page_without_room_waits_within_the_limit_and_its_stroke_hears_of_it_once() {
    let (mut fixture, _) = wide_references();
    let r = &mut fixture.r;
    let tier = r.raster_tiers.retouch.clone();
    tier.update_limit(tier.used());
    let mut sources = r.retouch_sources();
    sources.live = Some(StrokeId(7));
    let mut encoder = submission::CommandEncoder::new(&r.device, &Default::default());
    for coordinate in [[0, 0], [1, 0], [0, 0]] {
        assert!(sources.reference_page(r, coordinate, None, &mut encoder).unwrap().is_none(), "a reference page without room is a miss");
        assert!(tier.used() <= tier.limit(), "a refused reference page took {} bytes past its {} byte limit", tier.used(), tier.limit());
    }
    assert_eq!(sources.take_miss(), Some(StrokeId(7)), "the stroke hears of the references it could not read");
    assert_eq!(sources.take_miss(), None, "and hears of them once");
    drop(encoder);
    r.retouch = Some(sources);
    assert!(!r.outstanding_terms().contains(&("retouch sources", crate::frame_demand::Outstanding::Runnable)),
        "a reference page without room waits for room instead of asking for frames: {:?}", r.outstanding_terms());
}

fn scribble(
    engine: &mut CanvasEngine<WgpuRasterizer>,
    input: &mut InputProducer<PenEvent>,
    during: &mut dyn FnMut(&mut CanvasEngine<WgpuRasterizer>),
) {
    draw(engine, input, pen(1, PenPhase::Down, [120., 120.], SampleFlags::PRIMARY));
    for (i, x) in [150., 180., 210.].into_iter().enumerate() {
        draw(engine, input, pen(2 + i as u64, PenPhase::Move, [x, 130.], SampleFlags::PRIMARY));
    }
    during(engine);
    draw(engine, input, pen(8, PenPhase::Up, [220., 130.], SampleFlags::PRIMARY));
    flush(engine);
}

#[test]
fn contacts_neither_upload_nor_wait_and_a_miss_replays_after_pen_up() {
    let mut warm = None;
    let mut live_copies = 0;
    for miss in [false, true] {
        let mut doc = document([4608, 1024]);
        let edit = occurrence_edit(&doc, PAPER_USE, |o| o.reference = true);
        doc.apply(edit).unwrap();
        let (mut input, mut engine) = engine(doc, false);
        engine.set_retouch(Some(RetouchSource::References));
        engine.set_retouch_points(&[Point { x: 100., y: 100. }]);
        flush(&mut engine);
        {
            let r = engine.backend_mut();
            let color = r.document_color();
            let pressure: Vec<_> = (0..4u64).map(|seed| {
                let pixel = [seed as u8, (seed >> 8) as u8, (seed >> 16) as u8, 255];
                Arc::new(layer_core::raster::TileBlob::encode(color.paint_descriptor(), &pixel.repeat((PAGE_SIZE * PAGE_SIZE) as usize)).unwrap())
            }).collect();
            let scratch = create_color_target(&r.device, [PAGE_SIZE; 2], "unrelated restored tile").0;
            for blob in &pressure {
                crate::test_support::prepare_raster(r, |r| r.restore_native_tiles(&[crate::native_tiles::NativeTileRestore {
                    blob, working: &scratch, space: color.space, destination: color.space,
                }])).unwrap();
            }
            crate::test_support::evict_sources(r);
            let references = r.retouch.as_ref().unwrap();
            let frame = references.cache.frame.as_ref().unwrap();
            assert!(references.capture.would_block(r, frame.packet(r.document_extent), page_rect([3, 0])), "unrelated restoration evicts the far reference source");
        }
        let metrics = engine.backend().metrics();
        let before = counts(&engine);
        scribble(&mut engine, &mut input, &mut |engine| {
            let (_, complete) = sample(engine.backend_mut(), [0, 0], [30., 40.]);
            assert!(complete, "prefetched pages are ready during contact");
            if miss {
                let (source, complete) = sample(engine.backend_mut(), [0, 0], [1000., 200.]);
                assert!(!complete, "a page that would upload is a miss");
                assert!(close(source[0], premultiplied(FILL)), "a missed reference stays transparent");
            }
            let during = counts(engine);
            let now = engine.backend().metrics();
            assert_eq!(during.blocking, before.blocking, "no capture uploads or waits during contact");
            assert_eq!(during.misses > before.misses, miss);
            assert_eq!(now.source_upload_submissions, metrics.source_upload_submissions);
            assert_eq!(now.source_tile_misses, metrics.source_tile_misses);
            assert_eq!(now.native_restore_submissions, metrics.native_restore_submissions);
        });
        let copies = counts(&engine).copies - before.copies;
        let pages = target_pages(engine.backend_mut());
        if miss {
            assert_eq!(copies, 2 * live_copies, "the replay copied the restored pages again");
            sample(engine.backend_mut(), [0, 0], [1000., 200.]);
            flush(&mut engine);
            let (source, complete) = sample(engine.backend_mut(), [0, 0], [1000., 200.]);
            assert!(complete, "after contact the source can wait");
            assert!(close(source[10 * 256 + 10], over(premultiplied(FILL), reference(1010, 210))));
            assert_eq!(Some(pages), warm.take(), "the replay paints what a stroke without a miss painted");
            engine.undo().unwrap();
            flush(&mut engine);
            assert!(
                target_pages(engine.backend_mut()).iter().all(|(_, page)| page.iter().all(|p| close(*p, premultiplied(FILL)))),
                "the replayed stroke is one undo step"
            );
        } else {
            assert!(copies > 0);
            live_copies = copies;
            warm = Some(pages);
        }
    }
}

#[test]
fn stroke_start_pages_survive_estimated_samples_and_corrections() {
    let path = [[80., 90.], [130., 110.], [190., 100.], [250., 140.]];
    let mut results = Vec::new();
    for updated in [false, true] {
        let (mut input, mut engine) = engine(document(SIZE), true);
        engine.set_retouch(Some(RetouchSource::Editing));
        flush(&mut engine);
        estimated_stroke(&mut engine, &mut input, &path, [260., 140.], updated);
        let (source, complete) = sample(engine.backend_mut(), [0, 0], [0.; 2]);
        assert!(complete);
        assert!(source.iter().all(|p| close(*p, premultiplied(FILL))), "updated={updated}: the stroke keeps its start pages");
        results.push(target_pages(engine.backend_mut()));
    }
    assert_eq!(results[0], results[1], "the stroke paints the values its ink accepted");
}

#[test]
fn a_clone_reads_a_lone_watercolor_reference_as_it_is_composed_not_as_its_raw_pigment() {
    use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, RasterWatercolor, TileBlob, TileKey};
    let island=|x:u32,y:u32|(103..106).contains(&x) && (99..102).contains(&y);
    let wash=|x:u32,y:u32|(80..128).contains(&x) && (180..220).contains(&y) && x!=104;
    let texels=||(0..PAGE_SIZE*PAGE_SIZE).map(|index|(index%PAGE_SIZE,index/PAGE_SIZE));
    let color:Vec<u8>=texels().flat_map(|(x,y)|if island(x,y) {[255,0,0,255]}else if wash(x,y) {[0,0,255,128]}else {[0;4]}).collect();
    let wetness:Vec<u8>=texels().map(|(x,y)|if island(x,y) || wash(x,y) {255}else {0}).collect();
    let mut data=RasterData {watercolor:Some(RasterWatercolor {wet_edge:1.,burnt_edge:0.6,edge_width:4.}),..Default::default()};
    for (plane,bytes) in [(RasterPlane::Color,color),(RasterPlane::WatercolorWetness,wetness)] {
        data.tiles.insert(TileKey {plane,coordinate:[0,0]},RasterTile::backed(TileBlob::encode(plane.descriptor(Default::default()),&bytes).unwrap()));
    }
    let mut doc=document(SIZE);
    let SourceTarget::Paint(photo)=PHOTO else {unreachable!()};
    let paint=doc.artwork.paint.get_mut(photo).unwrap();paint.base=None;paint.raster=RasterRevision::backed(data);
    let mut fixture=Fixture::new(doc);let (r,frame)=fixture.frame();
    r.prepare_retouch(Some(&RetouchPreparation {execution:layer_core::BrushExecution::Clone,target:TARGET,retouch:Retouch {source:RetouchSource::References,references:Arc::new([PHOTO_USE].into()),..Default::default()},points:vec![Point {x:100.,y:200.}]}));
    crate::test_support::submit_settled(r,frame);
    let (pixels,complete)=sample(r,[0,0],[0.;2]);assert!(complete);
    let density=128./255.*1.65;let rim=pixels[(200*256+100) as usize];
    assert!((rim[3]-density).abs()<0.01,"the clone reads the wet rim at its composed density {density}, not the raw pigment: {rim:?}");
}

#[test]
fn a_reference_prefetch_waits_for_the_pipelines_it_captures_with() {
    let mut fixture=Fixture::new(document([256;2]));let (r,frame)=fixture.frame();
    crate::test_support::submit_settled(r,frame);
    let paused=r.compilation.batch();
    r.prepare_retouch(Some(&RetouchPreparation {execution:layer_core::BrushExecution::Clone,target:TARGET,retouch:Retouch {source:RetouchSource::References,references:Arc::new([PHOTO_USE].into()),..Default::default()},points:vec![Point {x:100.,y:100.}]}));
    for _ in 0..4 { crate::test_support::submit_ready(r,FramePacket {composite_all:false,..frame}).unwrap(); }
    assert!(r.outstanding_terms().contains(&("retouch sources",crate::frame_demand::Outstanding::Blocked(crate::frame_demand::Input::Compile))),
        "the prefetch sleeps on the pipelines it captures with: {:?}",r.outstanding_terms());
    drop(paused);
    crate::test_support::submit_settled(r,frame);
    let (_,complete)=sample(r,[0,0],[0.;2]);
    assert!(complete,"the reference is captured once its pipelines compile");
}

#[test]
fn retouch_reference_reads_arbitrary_base_offset_and_transparent_tile_override() {
    use layer_core::authored::{PaintBase, PaintBasePolicy};
    use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey};
    let mut doc=document([600,520]);
    let SourceTarget::Paint(photo)=PHOTO else {unreachable!()};
    let paint=doc.artwork.paint.get_mut(photo).unwrap();
    paint.base=Some(PaintBase {image:rgba8_source([300,270],pattern).into(),offset:[17,31],policy:PaintBasePolicy::SourceProfile});
    paint.raster=RasterRevision::backed(RasterData {tiles:[(TileKey {plane:RasterPlane::Color,coordinate:[1,1]},RasterTile::backed(TileBlob::encode(layer_core::color::DocumentColor::default().paint_descriptor(),&vec![0;256*256*4]).unwrap()))].into(),..Default::default()});
    let mut fixture=Fixture::new(doc);let (r,frame)=fixture.frame();
    r.prepare_retouch(Some(&RetouchPreparation {execution:layer_core::BrushExecution::Clone,target:TARGET,retouch:Retouch {source:RetouchSource::References,references:Arc::new([PHOTO_USE].into()),..Default::default()},points:vec![Point {x:250.,y:250.}]}));
    crate::test_support::submit_settled(r,frame);
    let (pixels,complete)=sample(r,[0,0],[0.;2]);assert!(complete);
    for (x,y) in [(0,0),(17,31),(250,250),(255,255)] {
        let expected=if x>=17&&y>=31 {reference(x-17,y-31)}else{[0.;4]};
        assert!(close(pixels[(y*256+x) as usize],expected),"{x},{y}");
    }
    let (pixels,complete)=sample(r,[1,1],[0.;2]);assert!(complete);
    assert!(pixels.iter().all(|p|*p==[0.;4]));
}

#[test]
fn a_clone_preview_from_persistent_accepts_the_captured_inputs_before_submit() {
    let mut fixture=Fixture::new(document([256;2]));
    let (r,packet)=fixture.frame();
    let retouch=Retouch {source:RetouchSource::Editing,offset:[64.,0.],..Default::default()};
    r.prepare_retouch(Some(&RetouchPreparation {execution:layer_core::BrushExecution::Clone,
        target:PHOTO,retouch:retouch.clone(),points:vec![Point {x:160.,y:96.}]}));
    crate::test_support::submit_settled(r,packet);
    let (source,complete)=sample(r,[0;2],retouch.offset);
    assert!(complete);
    let before=r.current_raster_versions(PHOTO).unwrap();
    let mut style=crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::CloneStamp);
    style.retouch=Some(retouch);
    let mut dab=crate::layer_tests::dab([0.,0.,0.,1.]);
    dab.center=Point {x:96.,y:96.};dab.radii=[24.;2];
    let batch=crate::test_support::dab_batch(PHOTO,style,dab.bounds());
    for kind in [DabBatchKind::Preview,DabBatchKind::Persistent] {
        let batch=DabBatch {kind,..batch.clone()};
        let batches=std::slice::from_ref(&batch);
        let frame=FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:batches,composite_all:false,..packet};
        if kind==DabBatchKind::Preview {assert!(r.preview_from_persistent(batches));}
        crate::test_support::submit_ready(r,frame).unwrap_or_else(|error|panic!("{kind:?} clone batch after readiness: {error:?}"));
        if kind==DabBatchKind::Preview {
            let page=r.preview_pages_for(PHOTO).iter().find(|page|page.coordinate==[0;2]).unwrap();
            let read=r.read_color_page(PHOTO,page,true,None).unwrap();
            let pixels=crate::test_support::float_pixels(r,&read.value().texture);
            assert!(close(pixels[96*256+96],source[96*256+96]),"the preview must use its captured clone source");
            assert_eq!(before.root(layer_core::raster::RasterPlane::Color).matches(&r.current_raster_versions(PHOTO).unwrap().root(layer_core::raster::RasterPlane::Color)),Some(true),"preview must preserve authored pixels");
        }else {
            assert!(close(pixels(r,PHOTO)(96,96),source[96*256+96]),"the committed clone must use the same captured source");
        }
    }
}

#[test]
fn a_live_clone_preview_never_certifies_a_cold_donor_and_its_first_ready_frame_matches_the_warm_donor() {
    let retouch=Retouch {source:RetouchSource::References,references:Arc::new([PHOTO_USE].into()),offset:[384.,0.],..Default::default()};
    let mut style=crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::CloneStamp);
    style.retouch=Some(retouch.clone());
    let mut dab=crate::layer_tests::dab([0.,0.,0.,1.]);
    dab.center=Point {x:96.,y:96.};dab.radii=[24.;2];
    let batch=DabBatch {kind:DabBatchKind::Preview,stroke_end:false,..crate::test_support::dab_batch(TARGET,style,dab.bounds())};
    let shown=|cold:bool| {
        let mut fixture=Fixture::new(document(SIZE));
        let (r,packet)=fixture.frame();
        r.prepare_retouch(Some(&RetouchPreparation {execution:layer_core::BrushExecution::Clone,target:TARGET,retouch:retouch.clone(),points:Vec::new()}));
        crate::test_support::submit_settled(r,packet);
        if cold {crate::test_support::evict_sources(r);}
        let frame=FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),composite_all:false,..packet};
        let misses=r.retouch.as_ref().unwrap().counts.misses;
        crate::test_support::submit_ready(r,frame).unwrap();
        let missed=r.retouch.as_ref().unwrap().counts.misses>misses;
        assert_eq!(missed,cold,"only the evicted donor is cold under the live preview");
        if cold {
            let page=r.preview_page(TARGET,[0,0]).unwrap();
            assert!(r.read_color_page(TARGET,page,true,None).is_err(),"a preview drawn over a cold donor is not readable as the prediction's final page");
            crate::test_support::settle_decodes(r);
            let misses=r.retouch.as_ref().unwrap().counts.misses;
            crate::test_support::submit_ready(r,frame).unwrap();
            assert_eq!(r.retouch.as_ref().unwrap().counts.misses,misses,"the released donor is ready");
        }
        let page=r.preview_page(TARGET,[0,0]).unwrap();
        crate::test_support::float_pixels(r,&r.read_color_page(TARGET,page,true,None).expect("the ready prediction is readable as its final page").value().texture)
    };
    let warm=shown(false);
    let released=shown(true);
    let error=crate::test_support::max_error(&released,&warm);
    assert!(error<1e-4,"the first frame after the donor is released shows the warm donor: maximum error {error}");
}

fn cold_clone(offset:[f32;2])->(Fixture,layer_render::DabStyle) {
    let retouch=Retouch {source:RetouchSource::References,references:Arc::new([PHOTO_USE].into()),offset,..Default::default()};
    let mut style=crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::CloneStamp);
    style.retouch=Some(retouch.clone());
    let mut fixture=Fixture::new(document(SIZE));
    let (r,packet)=fixture.frame();
    r.prepare_retouch(Some(&RetouchPreparation {execution:layer_core::BrushExecution::Clone,target:TARGET,retouch,points:Vec::new()}));
    crate::test_support::submit_settled(r,packet);
    crate::test_support::evict_sources(r);
    (fixture,style)
}

fn clone_dab(x:f32,y:f32)->Dab {
    let mut dab=crate::layer_tests::dab([0.,0.,0.,1.]);
    dab.center=Point {x,y};dab.radii=[24.;2];dab
}

#[test]
fn a_cold_clone_donor_withholds_only_the_preview_page_that_read_it() {
    let (mut fixture,style)=cold_clone([0.,256.]);
    let (r,packet)=fixture.frame();
    let (_,complete)=sample(r,[1,0],[0.,256.]);
    assert!(complete,"the donor below the second page is warm");
    let dabs=[clone_dab(128.,128.),clone_dab(384.,128.)];
    let batch=DabBatch {kind:DabBatchKind::Preview,stroke_end:false,damage:dabs[0].bounds().union(dabs[1].bounds()),dab_count:2,
        ..crate::test_support::dab_batch(TARGET,style,dabs[0].bounds())};
    let misses=r.retouch.as_ref().unwrap().counts.misses;
    crate::test_support::submit_ready(r,FramePacket {dabs:&dabs,dab_batches:std::slice::from_ref(&batch),composite_all:false,..packet}).unwrap();
    assert!(r.retouch.as_ref().unwrap().counts.misses>misses,"the donor below the first page is cold");
    assert!(!final_preview(r,[0,0]),"the page drawn over the cold donor is not readable as the prediction's final page");
    assert!(final_preview(r,[1,0]),"the page drawn over the warm donor stays the prediction's final page");
}

fn committed_miss(fixture:&mut Fixture,style:&layer_render::DabStyle) {
    let (r,packet)=fixture.frame();
    let dab=clone_dab(96.,96.);
    let persistent=DabBatch {kind:DabBatchKind::Persistent,stroke_start:true,stroke_end:false,..crate::test_support::dab_batch(TARGET,style.clone(),dab.bounds())};
    let misses=r.retouch.as_ref().unwrap().counts.misses;
    crate::test_support::submit_ready(r,FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&persistent),composite_all:false,..packet}).unwrap();
    assert!(r.retouch.as_ref().unwrap().counts.misses>misses,"the committed dab reads a cold donor");
    crate::test_support::settle_decodes(r);
}

fn final_preview(r:&WgpuRasterizer,coordinate:[u32;2])->bool {r.read_color_page(TARGET,r.preview_page(TARGET,coordinate).unwrap(),true,None).is_ok()}

#[test]
fn a_heal_waits_for_its_kernels_to_compile() {
    let mut fixture=Fixture::new(document(SIZE));
    let retouch=Retouch {source:RetouchSource::References,references:Arc::new([PHOTO_USE].into()),..Default::default()};
    let prepared=|execution|RetouchPreparation {execution,target:TARGET,retouch:retouch.clone(),points:vec![Point {x:96.,y:96.}]};
    let mut heal=crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::HealingBrush);
    heal.retouch=Some(retouch.clone());
    let dab=clone_dab(96.,96.);
    let stroke=crate::test_support::dab_batch(TARGET,heal.clone(),dab.bounds());
    let (r,packet)=fixture.frame();
    r.prepare_retouch(Some(&prepared(layer_core::BrushExecution::Clone)));
    let mut needs=crate::compile::Needs::default();
    needs.style(r,&heal,crate::dry_material::Reach::of_dabs(std::slice::from_ref(&dab)),false,false);
    needs.render.extend(r.retouch_pipelines().required(layer_core::BrushExecution::Clone).0);
    pollster::block_on(r.compilation.prepare_all(&needs.compute)).unwrap();
    pollster::block_on(r.compilation.prepare_all(&needs.render)).unwrap();
    crate::test_support::submit_settled(r,packet);
    let paused=r.compilation.batch();
    r.prepare_retouch(Some(&prepared(layer_core::BrushExecution::Heal)));
    let frame=FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&stroke),composite_all:false,..packet};
    let started=std::time::Instant::now();
    let mut submitted=false;
    while started.elapsed()<std::time::Duration::from_millis(500) {
        r.poll_pending(frame.view).unwrap();
        let next=if submitted {packet} else {frame};
        submitted|=r.submit_when_ready(next,None).is_ready();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(!submitted,"a heal waits for its kernels to compile");
    drop(paused);
    crate::test_support::submit_settled(r,frame);
    assert_eq!(r.retouch.as_ref().unwrap().counts.heals,1,"the heal runs once its kernels compile");
}

#[test]
fn a_preview_over_pixels_a_cold_donor_left_behind_is_not_final() {
    let (mut fixture,style)=cold_clone([384.,0.]);
    committed_miss(&mut fixture,&style);
    let (r,packet)=fixture.frame();
    let dab=clone_dab(160.,96.);
    let preview=DabBatch {kind:DabBatchKind::Preview,stroke_start:false,stroke_end:false,..crate::test_support::dab_batch(TARGET,style,dab.bounds())};
    let misses=r.retouch.as_ref().unwrap().counts.misses;
    crate::test_support::submit_ready(r,FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&preview),composite_all:false,..packet}).unwrap();
    assert_eq!(r.retouch.as_ref().unwrap().counts.misses,misses,"the predicted dab reads a warm donor");
    assert!(!final_preview(r,[0,0]),"a prediction that carries the committed dab's missing pixels forward is not readable as its final page");
}

#[test]
fn a_clone_preview_from_pixels_a_cold_donor_left_behind_is_not_final() {
    let (mut fixture,style)=cold_clone([384.,0.]);
    committed_miss(&mut fixture,&style);
    let (r,packet)=fixture.frame();
    let retouch=Retouch {source:RetouchSource::Editing,offset:[-256.,0.],..Default::default()};
    r.prepare_retouch(Some(&RetouchPreparation {execution:layer_core::BrushExecution::Clone,target:TARGET,retouch:retouch.clone(),points:Vec::new()}));
    let style=layer_render::DabStyle {retouch:Some(retouch),..style};
    let dab=clone_dab(352.,96.);
    let preview=DabBatch {kind:DabBatchKind::Preview,stroke_id:layer_core::StrokeId(2),stroke_end:false,..crate::test_support::dab_batch(TARGET,style,dab.bounds())};
    crate::test_support::submit_ready(r,FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&preview),composite_all:false,..packet}).unwrap();
    assert!(!final_preview(r,[1,0]),"a clean page cloned from the committed dab's missing pixels is not readable as the prediction's final page");
}

#[test]
fn a_liquify_preview_over_pixels_a_cold_donor_left_behind_is_not_final() {
    let (mut fixture,style)=cold_clone([384.,0.]);
    committed_miss(&mut fixture,&style);
    let (r,packet)=fixture.frame();
    let mut deform=crate::layer_tests::dab([0.;4]);
    deform.center=Point {x:96.,y:96.};deform.radii=[24.;2];deform.material=[0.,0.,0.,0.6];
    let liquify=crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::LiquifyPush);
    let preview=DabBatch {kind:DabBatchKind::Preview,stroke_id:layer_core::StrokeId(2),stroke_end:false,..crate::test_support::dab_batch(TARGET,liquify,deform.bounds())};
    crate::test_support::submit_ready(r,FramePacket {dabs:std::slice::from_ref(&deform),dab_batches:std::slice::from_ref(&preview),composite_all:false,..packet}).unwrap();
    assert!(!final_preview(r,[0,0]),"a Liquify prediction over the committed dab's missing pixels is not readable as its final page");
}

fn committed_complete(r:&WgpuRasterizer,layer:SourceTarget,coordinate:[u32;2])->bool {
    let page=r.paint_layers.iter().find(|l|l.id==layer).and_then(|l|l.pages.iter().find(|p|p.coordinate==coordinate)).expect("the page is resident");
    r.read_color_page(layer,page,false,None).expect("the committed page is readable").complete()
}

#[test]
fn a_reference_composed_from_pixels_a_cold_donor_left_behind_is_not_final() {
    let (mut fixture,style)=cold_clone([384.,0.]);
    committed_miss(&mut fixture,&style);
    let edit=occurrence_edit(&fixture.document,TARGET_USE,|occurrence|occurrence.opacity=0.5);
    fixture.document.apply(edit).unwrap();
    let (r,packet)=fixture.frame();
    assert!(!committed_complete(r,TARGET,[0,0]),"the committed dab left its page incomplete");
    let retouch=Retouch {source:RetouchSource::References,references:Arc::new([TARGET_USE].into()),..Default::default()};
    r.prepare_retouch(Some(&RetouchPreparation {execution:layer_core::BrushExecution::Clone,target:PHOTO,retouch:retouch.clone(),points:Vec::new()}));
    let style=layer_render::DabStyle {retouch:Some(retouch),..style};
    let dab=clone_dab(96.,96.);
    let preview=DabBatch {kind:DabBatchKind::Preview,stroke_id:layer_core::StrokeId(2),stroke_end:false,..crate::test_support::dab_batch(PHOTO,style,dab.bounds())};
    crate::test_support::submit_ready(r,FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&preview),composite_all:false,..packet}).unwrap();
    assert!(r.read_color_page(PHOTO,r.preview_page(PHOTO,[0,0]).unwrap(),true,None).is_err(),
        "a clone of a half-opaque reference composed from the committed dab's missing pixels is not readable as the prediction's final page");
}

#[test]
fn a_fill_whose_edge_band_reads_pixels_a_cold_donor_left_behind_is_not_complete() {
    let (mut fixture,style)=cold_clone([384.,0.]);
    committed_miss(&mut fixture,&style);
    fixture.r.retouch.as_mut().unwrap().take_miss();
    assert!(!committed_complete(&fixture.r,TARGET,[0,0]),"the committed dab left its page incomplete");
    let band=layer_core::Selection::polygon(vec![Point {x:200.,y:64.},Point {x:320.,y:64.},Point {x:320.,y:128.},Point {x:200.,y:128.}]).unwrap();
    let edges=layer_core::FillEdges {translucent_seed:false,snapshot:fixture.document.snapshot(),position:Point {x:300.,y:96.},tolerance:0.,colour_on_solid:false,lines:Vec::new()};
    let fill=RasterOperation {placement:layer_core::Affine::IDENTITY,coverage:reveal_all(SIZE),
        kind:RasterOperationKind::Fill {edges:Some(Box::new(edges)),underfill:Some(band),texture:Default::default(),color:FILL,alpha_locked:false}};
    let SourceTarget::Paint(handle)=TARGET else {unreachable!()};
    let paint=fixture.document.artwork.paint.get_mut(handle).unwrap();
    paint.operations=Arc::new(vec![fill]);paint.raster=layer_core::raster::RasterRevision::pending();
    let (r,packet)=fixture.frame();
    let command=DabBatch {kind:DabBatchKind::RasterOperation(0),dab_count:0,damage:layer_core::Rect::from_extent(SIZE),
        ..crate::test_support::dab_batch(TARGET,crate::tests::test_style(layer_core::BrushExecution::Dry),layer_core::Rect::from_extent(SIZE))};
    crate::test_support::submit_settled(r,FramePacket {dab_batches:std::slice::from_ref(&command),..packet});
    assert!(!committed_complete(r,TARGET,[1,0]),"a filled page whose edge band reads the committed dab's missing pixels is not complete");
}

#[test]
fn a_fill_region_classified_from_pixels_a_cold_donor_left_behind_waits_for_them() {
    let (mut fixture,style)=cold_clone([384.,0.]);
    committed_miss(&mut fixture,&style);
    fixture.r.retouch.as_mut().unwrap().take_miss();
    assert!(!committed_complete(&fixture.r,TARGET,[0,0]),"the committed dab left its page incomplete");
    let request=layer_render::RegionRequest {fill_areas:None,colour_mode:Default::default(),fill:None,reference_count:None,paper:None,request_id:1,
        source:layer_render::RegionSource::Source(TARGET),position:[400,96],tolerance:0.,contiguous:true,selection:None,refinement:Default::default(),limit:None,enclosure:None};
    assert!(fixture.r.request_region(request.into()).unwrap());
    let deadline=std::time::Instant::now()+std::time::Duration::from_millis(500);
    while std::time::Instant::now()<deadline {
        assert!(fixture.r.take_region().is_none(),"a region classified from the committed dab's missing pixels is not answered");
        std::thread::yield_now();
    }
}

#[test]
fn a_frequency_detail_over_a_low_page_a_cold_donor_left_behind_is_not_complete() {
    let (mut fixture,style)=cold_clone([384.,0.]);
    committed_miss(&mut fixture,&style);
    fixture.r.retouch.as_mut().unwrap().take_miss();
    assert!(!committed_complete(&fixture.r,TARGET,[0,0]),"the committed dab left its page incomplete");
    let SourceTarget::Paint(low)=TARGET else {unreachable!()};
    let detail=RasterOperation {placement:layer_core::Affine::IDENTITY,coverage:reveal_all(SIZE),
        kind:RasterOperationKind::FrequencyDetail {scene:fixture.document.snapshot(),scope:layer_core::SceneScope::Members(vec![PHOTO_USE].into()),offset:Point::default(),low}};
    let SourceTarget::Paint(high)=PHOTO else {unreachable!()};
    let paint=fixture.document.artwork.paint.get_mut(high).unwrap();
    paint.operations=Arc::new(vec![detail]);paint.raster=layer_core::raster::RasterRevision::pending();
    let (r,packet)=fixture.frame();
    let command=DabBatch {kind:DabBatchKind::RasterOperation(0),dab_count:0,damage:layer_core::Rect::from_extent(SIZE),
        ..crate::test_support::dab_batch(PHOTO,crate::tests::test_style(layer_core::BrushExecution::Dry),layer_core::Rect::from_extent(SIZE))};
    crate::test_support::submit_settled(r,FramePacket {dab_batches:std::slice::from_ref(&command),..packet});
    assert!(!committed_complete(r,PHOTO,[0,0]),"a detail page that subtracts the committed dab's missing pixels is not complete");
}

#[test]
fn a_transform_that_moves_pixels_a_cold_donor_left_behind_onto_a_clean_page_is_not_complete() {
    let (mut fixture,style)=cold_clone([384.,0.]);
    committed_miss(&mut fixture,&style);
    fixture.r.retouch.as_mut().unwrap().take_miss();
    assert!(!committed_complete(&fixture.r,TARGET,[0,0]),"the committed dab left its page incomplete");
    let preview=layer_render::TransformPreview::single(1,false,TARGET,None,
        layer_core::ImageTransform::affine(layer_core::Affine::translation(Point {x:256.,y:0.})));
    fixture.r.set_transform_preview(Some(&preview)).unwrap();
    let (r,packet)=fixture.frame();
    crate::test_support::submit_settled(r,packet);
    let transforms=r.transforms.as_ref().unwrap();
    let desired=r.transform_preview.as_ref().unwrap();
    let capture=transforms.declared_capture(r,packet.scene,desired.moving,&desired.targets[0]).unwrap();
    let expected=transforms.requested_version_for_capture(r,&capture,layer_core::raster::RasterPlane::Color,[1,0]).unwrap();
    let page=r.paint_layers.iter().find(|l|l.id==TARGET).and_then(|l|l.pages.iter().find(|p|p.coordinate==[1,0])).expect("the moved pixels land on a resident page");
    assert!(!page.active().read(expected,None).expect("the moved page is readable").complete(),
        "a clean page the transform moved the committed dab's missing pixels onto is not complete");
}

#[test]
fn retiring_a_clone_stroke_returns_its_grown_pool_to_the_resting_size() {
    let (mut input, mut engine) = engine(document([1536, 1536]), false);
    engine.set_retouch(Some(RetouchSource::Editing));
    flush(&mut engine);
    let mut sequence = 1;
    draw(&mut engine, &mut input, pen(sequence, PenPhase::Down, [40., 40.], SampleFlags::PRIMARY));
    for (row, y) in [40., 300., 560., 820., 1080.].into_iter().enumerate() {
        let [from, to] = if row % 2 == 0 { [40., 1500.] } else { [1500., 40.] };
        for step in 0..=12 {
            sequence += 1;
            draw(&mut engine, &mut input, pen(sequence, PenPhase::Move, [from + (to - from) * step as f32 / 12., y], SampleFlags::PRIMARY));
        }
    }
    draw(&mut engine, &mut input, pen(sequence + 1, PenPhase::Up, [40., 1080.], SampleFlags::PRIMARY));
    flush(&mut engine);
    let pool = |engine: &CanvasEngine<WgpuRasterizer>| engine.backend().retouch.as_ref().unwrap().pool.len();
    assert!(pool(&engine) > POOL_PAGES, "a stroke over more pages than the resting pool grows it: {}", pool(&engine));
    engine.backend_mut().retire_stroke_sources();
    assert_eq!(pool(&engine), POOL_PAGES, "retirement returns the pool to its resting size");
    let retouch = engine.backend().retouch.as_ref().unwrap();
    assert_eq!(retouch.free.len(), POOL_PAGES);
    stroke(&mut engine, &mut input, 1000, [80., 90.], [700., 400.]);
    assert!(pool(&engine) >= POOL_PAGES, "the next stroke draws from the resting pool");
}

#[test]
fn a_clone_stroke_over_more_pages_than_its_room_keeps_its_retouch_pages_charged_and_admitted() {
    let (mut input, mut engine) = engine(document([1536, 1536]), false);
    engine.set_retouch(Some(RetouchSource::Editing));
    flush(&mut engine);
    let tier = engine.backend().raster_tiers.retouch.clone();
    let page = u64::from(PAGE_SIZE).pow(2) * u64::from(engine.backend().device.working_format().block_copy_size(None).unwrap());
    assert_eq!(tier.used(), POOL_PAGES as u64 * page, "the resting pool is charged");
    let room = tier.used() + 4 * page;
    tier.update_limit(room);
    let admitted = |engine: &CanvasEngine<WgpuRasterizer>| {
        assert_eq!(tier.used(), engine.backend().retouch.as_ref().unwrap().page_bytes(), "every retouch page is charged");
        assert!(tier.used() <= room, "retouch pages stay within their admitted room: {} > {room}", tier.used());
    };
    let mut sequence = 1;
    draw(&mut engine, &mut input, pen(sequence, PenPhase::Down, [40., 40.], SampleFlags::PRIMARY));
    for (row, y) in [40., 300., 560., 820., 1080.].into_iter().enumerate() {
        let [from, to] = if row % 2 == 0 { [40., 1500.] } else { [1500., 40.] };
        for step in 0..=12 {
            sequence += 1;
            draw(&mut engine, &mut input, pen(sequence, PenPhase::Move, [from + (to - from) * step as f32 / 12., y], SampleFlags::PRIMARY));
            admitted(&engine);
        }
    }
    draw(&mut engine, &mut input, pen(sequence + 1, PenPhase::Up, [40., 1080.], SampleFlags::PRIMARY));
    flush(&mut engine);
    admitted(&engine);
    assert!(counts(&engine).misses > 0, "a stroke-start page without room is a miss the stroke replays");
}
