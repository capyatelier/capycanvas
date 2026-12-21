//! Compare live painting with exact raster restoration after saving and reopening.
//! File workers await queue-ordered tile capture while input remains responsive.
mod support;
use layer_core::*;
use layer_engine::{
    CanvasEngine, InputProducer, PenEvent, ViewTransform,
    input_queue,
};
use layer_render::ViewState;
use layer_render_wgpu::WgpuRasterizer;
use std::sync::Arc;

type Engine = CanvasEngine<WgpuRasterizer>;
const SIZE: [u32; 2] = [384, 256]; // Crosses raster tile boundaries.

fn engine(document: &Document) -> (Engine, InputProducer<PenEvent>) {
    engine_at_scale(document, 1.)
}

fn engine_at_scale(document: &Document, scale: f32) -> (Engine, InputProducer<PenEvent>) {
    let gpu = WgpuRasterizer::new_native_headless(document.composition().color)
        .expect("physical GPU required");
    let (producer, consumer) = input_queue(64);
    let view = ViewState {
        width_px: SIZE[0],
        height_px: SIZE[1],
        document_to_surface: [scale, 0., 0., scale, 0., 0.],
        };
    let mut engine = CanvasEngine::new(
        gpu,
        document.clone(),
        consumer,
        view,
        ViewTransform { surface_to_document: [1. / scale, 0., 0., 1. / scale, 0., 0.], ..ViewTransform::IDENTITY },
    )
    .unwrap();
    engine.render_frame_at(0).unwrap();
    support::submit_raster_backing(&mut engine);
    (engine, producer)
}

#[test]
fn source_backed_save_reopen_preserves_original_and_edited_tiles() {
    use layer_core::color::{SampleDepth, source::*};
    let mut builder = SourceBuilder::new(SIZE, SourceInterpretation {
        channels: SourceChannels::Rgba, depth: SampleDepth::U16,
        profile: Default::default(), profile_assumed: false,
    }, 16 * 1024 * 1024).unwrap();
    for y in 0..SIZE[1] {
        let row: Vec<_> = (0..SIZE[0]).flat_map(|x| {
            [x.wrapping_mul(617) as u16, y.wrapping_mul(251) as u16, (x ^ y) as u16, 65535]
                .into_iter().flat_map(u16::to_le_bytes)
        }).collect();
        builder.push_row(&row).unwrap();
    }
    let source = Arc::new(builder.finish().unwrap());
    let mut document = Document::new(PortableId::random(), SIZE[0], SIZE[1], layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    let photo = document.working.occurrence.unwrap();
    support::paint_mut(&mut document, photo).base = Some(layer_core::authored::PaintBase::new((source.clone()).into()));
    let project = document;
    let (mut live, mut input) = engine_at_scale(&project, 0.125);
    let original = image(&mut live, 0);
    let mut brush = default_brush(DefaultBrushPreset::GPen);
    brush.stabilization.strength = 0.;
    draw(&mut live, &mut input, brush.clone(), [1., 0., 0., 0.5], 100., 1_000_000);
    let painted = image(&mut live, 100_000_000);
    assert!(painted != original);
    let archive = support::package_bytes(live.document());
    let loaded = support::reopen(&archive);
    let reopened_photo = support::named_occurrence(&loaded, "Current ink");
    assert_eq!(support::paint(&loaded, reopened_photo).base.as_ref().unwrap().image.storage(), &source);
    let (mut reopened, _) = engine(&loaded);
    let actual = image(&mut reopened, 0);
    assert_eq!(actual.iter().zip(&painted).enumerate().find(|(_, (a,b))| a != b), None);
    live.undo().unwrap();
    let restored = image(&mut live, 200_000_000);
    assert_eq!(restored.iter().zip(&original).enumerate().find(|(_, (a,b))| a != b), None);
    live.redo().unwrap();
    let restored = image(&mut live, 300_000_000);
    assert_eq!(restored.iter().zip(&painted).enumerate().find(|(_, (a,b))| a != b), None);
    // Exact paint is independent of the display level used while drawing.
    let (mut fine, mut input) = engine(&project);
    draw(&mut fine, &mut input, brush, [1., 0., 0., 0.5], 100., 1_000_000);
    assert_eq!(image(&mut fine, 100_000_000), painted);
}
fn image(engine: &mut Engine, time: u64) -> Vec<u8> {
    support::settle(engine, time);
    engine.backend_mut().readback_srgb_rgba8().unwrap()
}
fn draw(
    engine: &mut Engine,
    input: &mut InputProducer<PenEvent>,
    mut brush: BrushSnapshot,
    color: [f32; 4],
    y: f32,
    start: u64,
) {
    brush.diameter = 56.;
    brush.color_rgba_linear = color;
    engine.set_brush(brush).unwrap();
    let scale = engine.view().document_to_surface[0];
    for i in 0..10 {
        let timestamp_ns = start + i * 8_000_000;
        let mut event = support::pen_sample(i, 9, timestamp_ns, Point {
            x: (40. + i as f32 * 32.) * scale,
            y: (y + (i as f32 * 0.8).sin() * 20.) * scale,
        });
        event.pressure = 0.3 + i as f32 * 0.07;
        event.tilt_radians = [0.2, -0.1];
        event.twist_radians = 0.3;
        input.push(event).unwrap();
        support::drain_input(engine, timestamp_ns, false);
    }
}

fn fixture() -> Document {
    let mut doc = Document::new(PortableId::random(), SIZE[0], SIZE[1], layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    let paper = support::named_occurrence(&doc, "Paper");
    doc.artwork.occurrences.get_mut(paper).unwrap().visible = false;
    let ink = doc.working.occurrence.unwrap();
    support::paint_mut(&mut doc, ink).base = Some(layer_core::authored::PaintBase::new((color::source::rgba8_source(SIZE, |x, y| {
        [
            (x % 256) as u8,
            (y % 256) as u8,
            118,
            if x < 16 || y < 16 { 0 } else { 140 },
        ]
    })).into()));
    doc
}

#[test]
fn every_brush_preset_paints_survives_save_reopen_and_exact_undo_redo() {
    for masked in [false, true] {
        preset_history(masked);
    }
}

fn preset_rows() -> Vec<f32> {
    const FIRST: f32 = 40.;
    const STEP: f32 = 52.;
    let count = ((SIZE[1] as f32 - FIRST) / STEP) as usize;
    (0..count).map(|row| FIRST + row as f32 * STEP).collect()
}

fn dried(engine: &mut Engine, mut time: u64) -> u64 {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    support::settle(engine, time);
    while engine.is_wet() || engine.wet_refresh_pending() {
        assert!(std::time::Instant::now() < deadline, "the wash settles into stored paint");
        std::thread::sleep(std::time::Duration::from_millis(5));
        time += 16_000_000;
        support::settle(engine, time);
    }
    time
}

fn navigate(engine: &mut Engine, redo: bool, mut time: u64) -> u64 {
    let handoff = engine.history_handoff(redo);
    if !handoff.is_empty() && let Some(capture) = engine.request_ending_capture(Some(&handoff), &[]).unwrap() {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while engine.wet_capture(capture).is_none() {
            assert!(std::time::Instant::now() < deadline, "the history handoff completes");
            support::settle(engine, time);
            time += 16_000_000;
        }
        engine.take_wet_capture(capture).unwrap().unwrap();
    }
    assert!(if redo { engine.redo() } else { engine.undo() }.unwrap());
    time
}

fn preset_history(masked: bool) {
    let mut initial = fixture();
    if masked {
        let ink = initial.working.occurrence.unwrap();
        let mut mask = CoverageSnapshot::reveal_all(initial.artwork.coverage.next_handle(), SIZE, [0, 0]);
        mask.source.default_coverage = 0.;
        let edit = support::mask_edit(&initial, ink, mask);
        initial.apply(edit).unwrap();
    }
    use DefaultBrushPreset::*;
    let presets: Vec<_> = CONTACT_BRUSH_PRESETS.into_iter().chain([
        Paintbrush, Eraser, Airbrush, Marker, Spray, DualTexture, WetRound, MultiplyGlaze, OpaqueGouache, WatercolorWash, WetWatercolor,
        LoadedOil, PaletteKnife, Smudge, NaturalBlender, LiquifyPush, LiquifyTwirl,
        LiquifyTwirlClockwise, LiquifyPinch, LiquifyExpand, LiquifyCrystals,
    ]).collect();
    let rows = preset_rows();
    for page in presets.chunks(rows.len()) {
        let (mut live, mut input) = engine(&initial);
        if masked {
            let mut working = live.document().working.clone();
            let mask = live.document().scene().occurrence(working.occurrence.unwrap()).unwrap().mask.as_ref().unwrap().source;
            working.target = Some(SourceTarget::Coverage(mask));
            live.apply_edit(Edit::Working(working)).unwrap();
        }
        let mut before = image(&mut live, 0);
        let mut time = 0;
        for (&preset, &y) in page.iter().zip(&rows) {
            time += 100_000_000;
            draw(
                &mut live,
                &mut input,
                default_brush(preset),
                [0.03, 0.02, 0.01, 0.8],
                y,
                time,
            );
            time = dried(&mut live, time + 80_000_000);
            let expected = image(&mut live, time);
            assert!(before != expected, "{preset:?} must leave a visible mark, masked={masked}");
            let archive = support::package_bytes(live.document());
            let decoded = support::reopen(&archive);
            let (mut reopened, _) = engine(&decoded);
            assert_eq!(
                image(&mut reopened, time),
                expected,
                "{preset:?}: archive roundtrip"
            );
            let undone = navigate(&mut live, false, time + 81_000_000);
            assert_eq!(
                image(&mut live, undone),
                before,
                "{preset:?}: undo"
            );
            let redone = navigate(&mut live, true, undone + 1_000_000);
            assert_eq!(
                image(&mut live, redone),
                expected,
                "{preset:?}: redo"
            );
            before = expected;
        }
    }
}
