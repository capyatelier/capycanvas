use super::*;
use crate::test_support::{packet, float_pixels, max_error, submit_encoded};
use layer_core::authored::vector::*;
use layer_core::color::RgbColor;
use crate::scene::Output;

const HALF_FLOAT_ROUNDING: f32 = 1. / 1024.;

impl Vectors {
    pub fn storage_bytes(&self) -> u64 {
        self.pool.as_ref().map_or(0, Pool::storage_bytes) + self.batches.storage_bytes()
            + self.motion.as_ref().map_or(0, |motion| motion.image.bytes()) + self.spare_motion.as_ref().map_or(0, crate::scene::Image::bytes)
    }
    pub(crate) fn replacement_count(&self) -> usize { self.replacements.len() }
}

fn paint(rgba: [f32; 4]) -> Paint { Paint::color(RgbColor::new(Default::default(), rgba).unwrap()) }
fn stroke(id: u64, points: &[[f64; 2]], width: f64, rgba: [f32; 4]) -> Record {
    let anchors: Vec<_> = points.iter().map(|p| Anchor::corner(*p)).collect();
    let mut stroke = Stroke::new(paint(rgba), width);
    stroke.cap = Cap::Round; stroke.join = Join::Round;
    Record::Path(PathItem::new(ItemId(id), Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, false)]).unwrap()), Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)]))))
}
fn shape(id: u64, rect: [f64; 4], rgba: [f32; 4]) -> Record {
    let [x0, y0, x1, y1] = rect;
    let anchors = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]].map(Anchor::corner);
    Record::Path(PathItem::new(ItemId(id), Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, true)]).unwrap()),
        Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: paint(rgba), unknown: None })]))))
}
fn document(extent: [u32; 2], records: Vec<Record>) -> (layer_core::Editor, OccurrenceHandle) {
    let artwork = layer_core::authored::Artwork::new(extent).unwrap();
    let mut editor = layer_core::Editor::new(layer_core::Document::from_artwork(artwork).unwrap());
    let (layer, edit) = editor.document().create_vector_layer_edit("Ink", VectorObject::from_records(records), None, 0).unwrap();
    editor.perform(edit).unwrap();
    (editor, layer)
}
fn records() -> Vec<Record> {
    let mut list: Vec<Record> = (0..40).map(|i| stroke(i + 1, &[[10. + i as f64 * 7., 20.], [60. + i as f64 * 5., 150.], [20. + i as f64 * 6., 190.]], 2. + (i % 4) as f64, [0.05, 0.1, 0.3, 1.])).collect();
    list.push(shape(100, [40., 60., 260., 120.], [0.9, 0.5, 0.2, 0.8]));
    list
}
fn submit_ready(r: &mut WgpuRasterizer, frame: FramePacket<'_>) {
    crate::test_support::submit_ready(r, frame).unwrap();
    for _ in 0..200 {
        r.wait_idle().unwrap();
        if r.next_frame()!=layer_render::FrameDemand::Work { return; }
        crate::test_support::submit_ready(r, FramePacket { composite_all: false, reset_layers: false, ..frame }).unwrap();
    }
    panic!("vector display must settle: {:?}", r.outstanding_terms());
}
fn submit_ready_images(r: &mut WgpuRasterizer, frame: FramePacket<'_>) {
    let (wake, wakes) = std::sync::mpsc::channel();
    r.set_preparation_wake(Arc::new(move || { let _ = wake.send(()); }));
    crate::test_support::submit_ready(r, frame).unwrap();
    let deadline = std::time::Instant::now() + crate::READBACK_TIMEOUT;
    for _ in 0..2000 {
        r.wait_idle().unwrap();
        if !crate::scene::scale::tests::frame_demanded(r, frame.view, &wakes, deadline, "vector image work") {
            assert!(r.display_published(), "vector image display must publish");
            return;
        }
        crate::test_support::submit_ready(r, FramePacket { composite_all: false, reset_layers: false, ..frame }).unwrap();
    }
    panic!("vector image display must settle: {:?}", r.outstanding_terms());
}
fn native(r: &mut WgpuRasterizer, doc: &layer_core::Document) -> Vec<[f32; 4]> {
    let extent = doc.composition().size;
    let (texture, _) = create_color_target(&r.device, extent, "vector native reference");
    let mut scene = r.scene.take().unwrap_or_else(|| Scene::new(r).unwrap());
    pollster::block_on(crate::compile::Needs::capture_scene(r, doc.scene(), false).prepare(&r.compilation)).unwrap();
    submit_encoded(r, |r, encoder| crate::test_support::query_ready(r, encoder, |r, encoder|
        scene.capture_region_prepared(r, packet(doc.scene(), extent), &texture, PixelRect::full(extent), Output::Artwork(None), encoder)));
    r.scene = Some(scene);
    float_pixels(r, &texture)
}
fn translation(offset: [f64; 2]) -> layer_core::authored::Affine64 { layer_core::authored::Affine64([1., 0., 0., 1., offset[0], offset[1]]) }
fn display(r: &WgpuRasterizer) -> Vec<[f32; 4]> { float_pixels(r, r.scale_display.as_ref().unwrap().texture()) }
fn engine_for(doc: layer_core::Document) -> layer_engine::CanvasEngine<WgpuRasterizer> {
    let r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let view = crate::test_support::view(doc.composition().size);
    layer_engine::CanvasEngine::new(r, doc, layer_engine::input_queue(16).1, view, layer_engine::ViewTransform::IDENTITY).unwrap()
}
fn settle(engine: &mut layer_engine::CanvasEngine<WgpuRasterizer>) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        engine.render_frame().unwrap();
        if !engine.has_pending_document_edits() && engine.backend().next_frame()!=layer_render::FrameDemand::Work { return; }
        assert!(std::time::Instant::now() < deadline, "the bake must finish");
        std::thread::yield_now();
    }
}

#[test]
fn pressure_peaks_and_small_eraser_gaps_survive_gpu_rendering() {
    for cap in [Cap::Round, Cap::Butt, Cap::Square] {
        let Record::Path(mut path) = stroke(1, &[[30., 70.], [250., 70.]], 40., [0., 0., 0., 1.]) else { unreachable!() };
        if let PaintEntry::Stroke(stroke) = &mut Arc::make_mut(&mut path.style).entries[0] {
            stroke.cap = cap;
            stroke.profile = Some(Arc::new(WidthProfile::new(vec![WidthKnot::new(0, 0., 0.1, 0.1), WidthKnot::new(0, 0.5, 1., 1.), WidthKnot::new(0, 1., 0.1, 0.1)]).unwrap()));
        }
        let (editor, _) = document([280, 140], vec![Record::Path(path.clone())]);
        let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
        let pixels = native(&mut r, editor.document());
        assert!(pixels[85 * 280 + 140][3] > 0.95, "{cap:?}: the pressure peak remains visible: {:?}", pixels[85 * 280 + 140]);
        assert!(pixels[85 * 280 + 35][3] < 0.01, "{cap:?}: the thin end remains thin");
        let pieces = path.erased(&Eraser { from: [140., 70.], to: [140., 70.], radius: 4. }, None).unwrap();
        let (cut, _) = document([280, 140], pieces.into_iter().enumerate().map(|(i, p)| Record::Path(PathItem { id: ItemId(i as u64 + 1), ..p })).collect());
        let pixels = native(&mut r, cut.document());
        assert!(pixels[70 * 280 + 140][3] < 0.01, "{cap:?}: a small eraser clears visible ink");
        assert!(pixels[70 * 280 + 70][3] > 0.95 && pixels[70 * 280 + 210][3] > 0.95);
        submit_ready(&mut r, packet(cut.document().scene(), [280, 140]));
        assert!(max_error(&pixels, &display(&r)) < HALF_FLOAT_ROUNDING);
        if let PaintEntry::Stroke(stroke) = &mut Arc::make_mut(&mut path.style).entries[0] { stroke.profile = None; }
        let pieces = path.erased(&Eraser { from: [140., 85.], to: [140., 85.], radius: 4. }, None).unwrap();
        let (cut, _) = document([280, 140], pieces.into_iter().enumerate().map(|(i, p)| Record::Path(PathItem { id: ItemId(i as u64 + 1), ..p })).collect());
        let pixels = native(&mut r, cut.document());
        assert!(pixels[85 * 280 + 140][3] < 0.01, "{cap:?}: erasing near the edge clears the rendered cap");
        for x in [132, 148] { assert!(pixels[85 * 280 + x][3] > 0.95, "{cap:?}: nearby ink at {x} remains"); }
    }
    let Record::Path(mut taper) = stroke(1, &[[140., 70.], [150., 70.]], 100., [0., 0., 0., 1.]) else { unreachable!() };
    if let PaintEntry::Stroke(stroke) = &mut Arc::make_mut(&mut taper.style).entries[0] {
        stroke.profile = Some(Arc::new(WidthProfile::new(vec![WidthKnot::new(0, 0., 0., 0.), WidthKnot::new(0, 1., 1., 1.)]).unwrap()));
    }
    let (editor, _) = document([280, 140], vec![Record::Path(taper)]);
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    assert!(native(&mut r, editor.document())[70 * 280 + 115][3] > 0.95);
}

#[test]
fn vector_layers_render_the_same_through_display_and_native_paths() {
    let (editor, _) = document([300, 200], records());
    let doc = editor.document();
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    submit_ready(&mut r, packet(doc.scene(), doc.composition().size));
    let shown = display(&r);
    let exact = native(&mut r, doc);
    let covered = exact.iter().filter(|p| p[3] > 0.5).count();
    eprintln!("covered {covered}, display vs native {}", max_error(&shown, &exact));
    assert!(covered > 5000, "vector content must be visible");
    assert!(max_error(&shown, &exact) < HALF_FLOAT_ROUNDING);
}

#[test]
fn raw_object_captures_of_vector_layers_match_their_render() {
    let (editor, layer) = document([300, 200], records());
    let doc = editor.document();
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let exact = native(&mut r, doc);
    let (texture, _) = create_color_target(&r.device, [300, 200], "vector raw capture");
    let mut scene = r.scene.take().unwrap_or_else(|| Scene::new(&r).unwrap());
    let scope = layer_core::SceneScope::RawObjects(layer);
    submit_encoded(&mut r, |r, encoder| scene.capture_region_prepared(r, FramePacket { scene: doc.scene().with_scope(&scope), ..packet(doc.scene(), [300, 200]) }, &texture, PixelRect::full([300, 200]), Output::Objects(layer), encoder)).unwrap();
    r.scene = Some(scene);
    let raw = float_pixels(&r, &texture);
    assert!(raw.iter().filter(|p| p[3] > 0.5).count() > 5000);
    assert!(max_error(&raw, &exact) < 1e-5, "Rasterize Layer bakes what the layer shows: {}", max_error(&raw, &exact));
}

#[test]
fn vector_edits_damage_only_changed_items_and_match_a_fresh_render() {
    let (mut editor, layer) = document([300, 200], records());
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready(&mut r, packet(editor.document().scene(), editor.document().composition().size));
    let before = editor.document().clone();
    let object = editor.document().scene().vector_layer(layer).unwrap().clone();
    let drawn = object.insert_front(vec![stroke(500, &[[250., 10.], [290., 40.]], 4., [1., 0., 0., 1.])]);
    editor.perform(editor.document().vector_object_edit(layer, drawn).unwrap()).unwrap();
    let damage = objects::edited_damage(before.scene(), editor.document().scene(), [300, 200]).expect("vector edits must not composite everything");
    let area: u64 = damage.regions.iter().map(|r| u64::from(r.width()) * u64::from(r.height())).sum();
    eprintln!("drawing damage {area} px over {:?}", damage.regions);
    assert!(area < 300 * 200 / 4, "a new stroke damages only its own bounds");
    submit_ready(&mut r, FramePacket { composite_all: true, ..packet(editor.document().scene(), [300, 200]) });
    let incremental = display(&r);
    let mut fresh = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready(&mut fresh, packet(editor.document().scene(), [300, 200]));
    assert!(max_error(&incremental, &display(&fresh)) < 1e-5);
    let target = editor.document().scene().vector_layer(layer).unwrap().find(ItemId(7)).unwrap();
    let recolored = editor.document().scene().vector_layer(layer).unwrap().replace([(target, Some(stroke(7, &[[59., 20.], [95., 150.], [62., 190.]], 5., [0., 0.8, 0., 1.])))]);
    let before = editor.document().clone();
    editor.perform(editor.document().vector_object_edit(layer, recolored).unwrap()).unwrap();
    assert!(objects::edited_damage(before.scene(), editor.document().scene(), [300, 200]).is_some());
    submit_ready(&mut r, FramePacket { composite_all: true, ..packet(editor.document().scene(), [300, 200]) });
    let mut fresh = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready(&mut fresh, packet(editor.document().scene(), [300, 200]));
    assert!(max_error(&display(&r), &display(&fresh)) < 1e-5);
}

#[test]
fn provisional_strokes_draw_over_the_cached_layer_and_hand_off_without_change() {
    use layer_render::CanvasRenderer;
    let (mut editor, layer) = document([300, 200], records());
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready(&mut r, packet(editor.document().scene(), [300, 200]));
    let before = display(&r);
    let paths = [stroke(900, &[[30., 30.], [150., 90.], [280., 40.]], 6., [0.9, 0.1, 0.1, 0.5]), stroke(901, &[[270., 30.], [150., 90.], [20., 150.]], 6., [0.9, 0.1, 0.1, 0.5])]
        .map(|record| match record { Record::Path(path) => path, _ => unreachable!() });
    let mut show = |revision, paths: &[PathItem]| {
        r.set_vector_preview(Some(layer_render::VectorPreview { owner: layer, paths: paths.into(), revision }));
        submit_ready(&mut r, FramePacket { composite_all: false, ..packet(editor.document().scene(), [300, 200]) });
        display(&r)
    };
    let drawn = show(1, &paths);
    let one = show(2, &paths[..1]);
    assert!(one.iter().zip(&drawn).filter(|(a, b)| (a[0] - b[0]).abs() > 0.01).count() > 250, "a copy that goes leaves nothing behind");
    assert!(max_error(&show(3, &paths), &drawn) < HALF_FLOAT_ROUNDING);
    let changed = drawn.iter().zip(&before).filter(|(a, b)| (a[0] - b[0]).abs() > 0.01).count();
    eprintln!("preview changed {changed} pixels");
    assert!(changed > 500, "the provisional stroke must show");
    let object = editor.document().scene().vector_layer(layer).unwrap().insert_front(paths.map(Record::Path).into());
    editor.perform(editor.document().vector_object_edit(layer, object).unwrap()).unwrap();
    r.set_vector_preview(None);
    submit_ready(&mut r, FramePacket { composite_all: true, ..packet(editor.document().scene(), [300, 200]) });
    assert!(max_error(&display(&r), &drawn) < HALF_FLOAT_ROUNDING, "committing the stroke must look the same as its preview");
}

fn timed(r: &mut WgpuRasterizer, frame: FramePacket<'_>) -> (f64, f64) {
    let start = std::time::Instant::now();
    r.submit(frame).unwrap();
    let cpu = start.elapsed().as_secs_f64() * 1e3;
    r.wait_idle().unwrap();
    (cpu, start.elapsed().as_secs_f64() * 1e3)
}
fn percentile(values: &mut [f64], p: f64) -> f64 { values.sort_by(f64::total_cmp); values[((values.len() - 1) as f64 * p) as usize] }

#[test]
#[ignore = "crowded vector layer drawing benchmark"]
fn crowded_vector_layer_drawing_frames() {
    use layer_render::CanvasRenderer;
    let extent = [4000u32, 3000u32];
    let zoom: f32 = std::env::var("VECTOR_ZOOM").ok().and_then(|v| v.parse().ok()).unwrap_or(0.4);
    let view = layer_render::ViewState { width_px: 1920, height_px: 1200, document_to_surface: [zoom, 0., 0., zoom, 160. - 1200. * (zoom - 0.4).max(0.), -1300. * (zoom - 0.4).max(0.)] };
    for count in [10_000u64, 50_000] {
        let records: Vec<Record> = crate::vector::bench::scene_b([4000., 3000.], count).into_iter().map(Record::Path).collect();
        let (mut editor, layer) = document(extent, records);
        let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
        let start = std::time::Instant::now();
        let mut opening = vec![timed(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) }).1];
        while r.next_frame()==layer_render::FrameDemand::Work { opening.push(timed(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) }).1); }
        let open = start.elapsed().as_secs_f64() * 1e3;
        eprintln!("open over {} frames, longest wall {:.1} ms", opening.len(), opening.iter().copied().fold(0., f64::max));
        let initial = display(&r);
        let mut frames = Vec::new();
        let mut points = Vec::new();
        let loop_start = std::time::Instant::now();
        for i in 0..120u64 {
            points.push([1200. + i as f64 * 9., 1400. + (i as f64 * 0.1).sin() * 300.]);
            let anchors: Vec<_> = points.iter().map(|p| Anchor::corner(*p)).collect();
            let mut stroke = Stroke::new(paint([0.8, 0.1, 0.1, 1.]), 6.);
            stroke.cap = Cap::Round; stroke.join = Join::Round;
            let path = PathItem::new(ItemId(u64::MAX - 1), Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, false)]).unwrap()), Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)])));
            r.set_vector_preview(Some(layer_render::VectorPreview { owner: layer, paths: [path].into(), revision: i + 1 }));
            frames.push(timed(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) }));
            let mut extra = 0;
            while r.next_frame()==layer_render::FrameDemand::Work && extra < 50 { r.submit(FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) }).unwrap(); r.wait_idle().unwrap(); extra += 1; }
            assert!(extra < 50, "drawing frames settle");
        }
        eprintln!("120 drawing frames took {:.1} ms; changed {} pixels", loop_start.elapsed().as_secs_f64() * 1e3, display(&r).iter().zip(&initial).filter(|(a, b)| (a[0] - b[0]).abs() > 0.05).count());
        let Some(layer_render::VectorPreview { paths, .. }) = r.vector_preview.clone() else { unreachable!() };
        let object = editor.document().scene().vector_layer(layer).unwrap().insert_front(vec![Record::Path(PathItem { id: ItemId(u64::MAX - 2), ..paths[0].clone() })]);
        let start = std::time::Instant::now();
        editor.perform(editor.document().vector_object_edit(layer, object).unwrap()).unwrap();
        let perform = start.elapsed().as_secs_f64() * 1e3;
        r.set_vector_preview(None);
        let commit = timed(&mut r, FramePacket { view, composite_all: true, ..packet(editor.document().scene(), extent) });
        let start = std::time::Instant::now();
        editor.undo().unwrap();
        let undo_perform = start.elapsed().as_secs_f64() * 1e3;
        let undo = timed(&mut r, FramePacket { view, composite_all: true, ..packet(editor.document().scene(), extent) });
        let mut small = Vec::new();
        for k in 0..5u64 {
            let object = editor.document().scene().vector_layer(layer).unwrap().insert_front(vec![stroke(70_000 + k, &[[1500. + k as f64 * 40., 1500.], [1510. + k as f64 * 40., 1505.]], 4., [0.2, 0.7, 0.2, 1.])]);
            editor.perform(editor.document().vector_object_edit(layer, object).unwrap()).unwrap();
            small.push(timed(&mut r, FramePacket { view, composite_all: true, ..packet(editor.document().scene(), extent) }).1);
        }
        eprintln!("small commits wall {:?}", small.iter().map(|v| format!("{v:.2}")).collect::<Vec<_>>());
        let (mut cpu, mut wall): (Vec<f64>, Vec<f64>) = frames.into_iter().unzip();
        eprintln!("{count} strokes: open {open:.0} ms; drawing frame cpu p50 {:.2} p95 {:.2} ms, wall p50 {:.2} p95 {:.2} ms; commit perform {perform:.2} ms frame cpu {:.2} wall {:.2} ms; undo perform {undo_perform:.2} ms frame cpu {:.2} wall {:.2} ms",
            percentile(&mut cpu, 0.5), percentile(&mut cpu, 0.95), percentile(&mut wall, 0.5), percentile(&mut wall, 0.95), commit.0, commit.1, undo.0, undo.1);
    }
}

#[test]
fn crowded_layers_derive_across_frames_and_settle_to_the_exact_render() {
    let extent = [2000u32, 1500u32];
    let records: Vec<Record> = crate::vector::bench::scene_b([2000., 1500.], 20_000).into_iter().map(Record::Path).collect();
    let (editor, _) = document(extent, records);
    let doc = editor.document();
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    pollster::block_on(crate::compile::Needs::capture_scene(&r,doc.scene(),false).prepare(&r.compilation)).unwrap();
    pollster::block_on(r.compilation.prepare_all(r.scene_pipelines.vector.pipelines())).unwrap();
    r.submit(packet(doc.scene(), extent)).unwrap();
    r.wait_idle().unwrap();
    let derived = |r: &WgpuRasterizer| r.scene.as_ref().unwrap().vectors.layers.values().flat_map(|layer| layer.items.iter().flatten()).filter(|item| !item.derived.is_empty()).count();
    let first = derived(&r);
    assert!(r.next_frame()==layer_render::FrameDemand::Work && first < 20_000, "one frame derived {first} of 20000 paths");
    submit_ready(&mut r, FramePacket { composite_all: false, ..packet(doc.scene(), extent) });
    let window = r.scale_display.as_ref().unwrap().plan.size.into_iter().map(u64::from).product::<u64>();
    assert!(r.metrics.composited_pixels <= window, "frames that only derive composite nothing, and the window composites once: {} of {window}", r.metrics.composited_pixels);
    let shown = display(&r);
    let exact = native(&mut r, doc);
    assert!(max_error(&shown, &exact) < HALF_FLOAT_ROUNDING, "the settled display must match the exact render: {}", max_error(&shown, &exact));
}

#[test]
fn moved_and_removed_items_repaint_only_damaged_tiles_and_match_a_fresh_render() {
    use std::collections::BTreeSet;
    let extent = [1200u32, 900u32];
    for zoom in [1f32, 0.5] {
        let view = layer_render::ViewState { width_px: 600, height_px: 450, document_to_surface: [zoom, 0., 0., zoom, 0., 0.] };
        let records: Vec<Record> = crate::vector::bench::scene_b([1200., 900.], 2000).into_iter().map(Record::Path).collect();
        let (mut editor, layer) = document(extent, records);
        let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
        submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
        let matches = |r: &WgpuRasterizer, editor: &layer_core::Editor, step: &str| {
            let mut fresh = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
            submit_ready(&mut fresh, FramePacket { view, ..packet(editor.document().scene(), extent) });
            let error = max_error(&display(r), &display(&fresh));
            assert!(error < 1e-5, "{step} at zoom {zoom} must match a fresh render: {error}");
        };
        let object = editor.document().scene().vector_layer(layer).unwrap().clone();
        let moving: BTreeSet<ItemId> = object.paths().step_by(97).map(|(_, p)| p.id).collect();
        let moved = object.transform_items(&moving, layer_core::authored::Affine64([1., 0., 0., 1., 37., -21.]), true).unwrap();
        editor.perform(editor.document().vector_object_edit(layer, moved).unwrap()).unwrap();
        submit_ready(&mut r, FramePacket { view, composite_all: true, ..packet(editor.document().scene(), extent) });
        matches(&r, &editor, "moving items");
        let object = editor.document().scene().vector_layer(layer).unwrap().clone();
        let removed = object.replace(object.paths().step_by(131).map(|(position, _)| (position, None)).collect::<Vec<_>>());
        editor.perform(editor.document().vector_object_edit(layer, removed).unwrap()).unwrap();
        submit_ready(&mut r, FramePacket { view, composite_all: true, ..packet(editor.document().scene(), extent) });
        matches(&r, &editor, "removing items");
        let object = editor.document().scene().vector_layer(layer).unwrap().insert_front(vec![stroke(9100, &[[100., 300.], [1100., 500.]], 9., [0.9, 0.2, 0.1, 0.5])]);
        editor.perform(editor.document().vector_object_edit(layer, object).unwrap()).unwrap();
        submit_ready(&mut r, FramePacket { view, composite_all: true, ..packet(editor.document().scene(), extent) });
        submit_ready(&mut r, FramePacket { view, composite_all: true, ..packet(editor.document().scene(), extent) });
        matches(&r, &editor, "an append followed by an unchanged frame");
    }
}

fn derivation_work(r: &WgpuRasterizer, since: u64, derived: u64) -> (u64, usize) {
    let vectors = &r.scene.as_ref().unwrap().vectors;
    let batched = vectors.layers.values().flat_map(|layer| layer.items.iter().flatten())
        .filter(|item| item.derived.iter().any(|d| d.used > since)).count();
    (vectors.derived_paths() - derived, batched)
}

#[test]
fn a_background_picture_is_held_only_while_preparation_is_pending_within_one_settle_interval() {
    let extent = [1200u32, 900u32];
    let records: Vec<Record> = crate::vector::bench::scene_b([1200., 900.], 50).into_iter().map(Record::Path).collect();
    let (editor, _) = document(extent, records);
    let view = layer_render::ViewState { width_px: 600, height_px: 450, document_to_surface: [0.5, 0., 0., 0.5, 0., 0.] };
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut presenter = crate::ViewportPresenter::for_surface(&r, format, crate::SdrSurfaceColor::Srgb).unwrap();
    crate::test_support::prepare_lit_presenter(&r, &mut presenter);
    let (_texture, target) = create_target(&r.device, [600, 450], format, "settling presentation");
    presenter.present(&r, &target, view, [0.; 4]).unwrap();
    r.wait_idle().unwrap();
    assert!(!presenter.needs_present(&r, view, [0.; 4]), "the settled picture is presented");
    let changed = |r: &mut WgpuRasterizer, background: bool, preparation_pending: bool, released: std::time::Duration| {
        r.presentation_released = web_time::Instant::now().checked_sub(released);
        r.composite_revision = r.composite_revision.wrapping_add(1);
        r.background_frame = background;
        r.release_presentation(|_| preparation_pending);
        r.presentable_revision != r.composite_revision
    };
    let within = std::time::Duration::ZERO;
    assert!(changed(&mut r, true, true, within), "a background picture with preparation pending waits for the settle presentation");
    assert!(!presenter.needs_present(&r, view, [0.; 4]), "a held picture is not presented");
    assert!(r.presentation_due().is_some_and(|due| due > web_time::Instant::now()), "a held picture names the settle deadline");
    assert_ne!(r.next_frame(), layer_render::FrameDemand::Wait, "a held picture keeps a frame due");
    assert!(changed(&mut r, true, true, within), "later background pictures inside the interval are held too");
    assert!(!changed(&mut r, true, false, within), "the picture that finishes preparation is presented at once");
    assert!(presenter.needs_present(&r, view, [0.; 4]), "a released picture is presented");
    assert!(!changed(&mut r, true, true, crate::frame_pace::SETTLE_PRESENTATION), "a background picture is presented once the settle interval has passed");
    assert!(!changed(&mut r, false, true, within), "a foreground picture is never held");
    assert_eq!(r.presentation_due(), None, "nothing is due once the picture is released");
}

#[test]
fn crossing_a_level_shows_the_previous_one_resampled_and_refines_a_few_pages_a_frame() {
    let extent = [1200u32, 900u32];
    let records: Vec<Record> = crate::vector::bench::scene_b([1200., 900.], 5000).into_iter().map(Record::Path).collect();
    let (editor, _) = document(extent, records);
    let at = |zoom: f32| layer_render::ViewState { width_px: 600, height_px: 450, document_to_surface: [zoom, 0., 0., zoom, 300. - 600. * zoom, 225. - 450. * zoom] };
    for (from, to) in [(0.4f32, 0.6f32), (0.9, 0.45)] {
        let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
        submit_ready(&mut r, FramePacket { view: at(from), ..packet(editor.document().scene(), extent) });
        crate::test_support::warm_presentation(&r, wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb, at(from));
        let level = r.scale_display.as_ref().unwrap().plan.level;
        let mut fresh = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
        submit_ready(&mut fresh, FramePacket { view: at(to), ..packet(editor.document().scene(), extent) });
        let expected = presented(&fresh, at(to));
        let composed = r.metrics.composited_pixels;
        crate::test_support::pace(&mut r);
        r.submit(FramePacket { view: at(to), composite_all: false, ..packet(editor.document().scene(), extent) }).unwrap();
        r.wait_idle().unwrap();
        assert_ne!(r.scale_display.as_ref().unwrap().plan.level, level, "the zoom from {from} to {to} crosses a level");
        let texels = r.metrics.composited_pixels - composed;
        assert!(texels <= r.test.frame_work[0], "the first frame at {to} composes {texels} texels, beyond a moving view's work budget");
        let resampled = presented(&r, at(to));
        let error = resampled.iter().zip(&expected).map(|(a, b)| f64::from(a.abs_diff(*b))).sum::<f64>() / expected.len() as f64;
        assert!(error < 16., "the level at {from} stands in for the one at {to}: mean byte error {error}");
        let mut frames = 0;
        while r.next_frame()==layer_render::FrameDemand::Work {
            let composed = r.metrics.composited_pixels;
            crate::test_support::pace(&mut r);
            r.submit(FramePacket { view: at(to), composite_all: false, ..packet(editor.document().scene(), extent) }).unwrap();
            r.wait_idle().unwrap();
            assert!(r.metrics.composited_pixels - composed <= r.test.frame_work[0], "refinement stays within its budget");
            frames += 1;
            assert!(frames < 500, "refinement finishes");
        }
        assert!(max_error(&display(&r), &display(&fresh)) < 1e-5, "the refined level at {to} matches a fresh render");
    }
}

fn grid_at(columns: u64, i: u64) -> [f64; 2] { [(i % columns) as f64 * 12. + 4., (i / columns) as f64 * 12. + 4.] }
fn grid(count: u64) -> (layer_core::Editor, OccurrenceHandle, [u32; 2], u64) {
    let columns = (count as f64).sqrt().ceil() as u64;
    let records = (0..count).map(|i| { let [x, y] = grid_at(columns, i); stroke(i + 1, &[[x, y], [x + 7., y + 9.]], 2., [0.1, 0.1, 0.1, 1.]) }).collect();
    let side = (columns * 12 + 16) as u32;
    let (editor, layer) = document([side, side], records);
    (editor, layer, [side, side], columns)
}
fn recolor(editor: &mut layer_core::Editor, layer: OccurrenceHandle, target: ItemId) {
    let object = editor.document().scene().vector_layer(layer).unwrap().clone();
    let position = object.find(target).unwrap();
    let Some(Record::Path(path)) = object.record(position).cloned() else { unreachable!() };
    let mut ink = Stroke::new(paint([0.9, 0.1, 0.1, 1.]), 2.);
    (ink.cap, ink.join) = (Cap::Round, Join::Round);
    let recolored = path.with_style(Arc::new(Style::new(vec![PaintEntry::Stroke(ink)])));
    editor.perform(editor.document().vector_object_edit(layer, object.replace([(position, Some(Record::Path(recolored)))])).unwrap()).unwrap();
}

#[test]
fn a_navigator_that_took_its_window_from_the_display_composes_again_after_undo_and_redo() {
    let (mut editor, layer, extent, columns) = grid(10_000);
    let view = layer_render::ViewState { width_px: 800, height_px: 600, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    fn frame(editor: &layer_core::Editor, view: layer_render::ViewState, extent: [u32; 2]) -> FramePacket<'_> { FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) } }
    submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
    recolor(&mut editor, layer, ItemId(5 * columns + 6));
    submit_ready(&mut r, frame(&editor, view, extent));
    editor.undo().unwrap();
    submit_ready(&mut r, frame(&editor, view, extent));
    editor.redo().unwrap();
    submit_ready(&mut r, frame(&editor, view, extent));
    assert!(!r.navigator.pending(), "the Navigator shows the redone edit");
}

#[test]
fn frame_work_after_small_edits_and_drags_stays_flat_from_ten_to_fifty_thousand_paths() {
    use std::collections::BTreeSet;
    let view = layer_render::ViewState { width_px: 800, height_px: 600, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let rows: Vec<Vec<(&str, u64, usize)>> = [10_000u64, 50_000].into_iter().map(|count| {
        let extent = [16_384; 2];
        let columns = 100;
        let records = (0..count).map(|i| {
            let (at, offset) = if i < 10_000 { (i, 0.) } else { (i - 10_000, 10_000.) };
            let [x, y] = grid_at(columns, at).map(|value| value + offset);
            stroke(i + 1, &[[x, y], [x + 7., y + 9.]], 2., [0.1, 0.1, 0.1, 1.])
        }).collect();
        let (mut editor, layer) = document(extent, records);
        let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
        submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
        assert_eq!(r.scale_display.as_ref().unwrap().plan.level, 0);
        assert_eq!(r.navigator.scale(), 32.);
        let levels = r.scene.as_ref().unwrap().vectors.layers.values().flat_map(|layer| layer.items.iter().flatten())
            .flat_map(|item| item.derived.iter().map(|derived| derived.level)).collect::<BTreeSet<_>>();
        assert_eq!(levels, BTreeSet::from([0, 4]));
        assert!(10_000 > PAGE_SIZE * r.navigator.scale() as u32 + r.navigator.scale() as u32,
            "extra paths must be beyond every coarse page and its edge support touched by the near edits");
        let mut rows = Vec::new();
        let mut step = |r: &mut WgpuRasterizer, editor: &layer_core::Editor, name: &'static str| {
            let vectors = &r.scene.as_ref().unwrap().vectors;
            let (since, before) = (vectors.frame, vectors.derived_paths());
            submit_ready(r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
            let (derived, batched) = derivation_work(r, since, before);
            rows.push((name, derived, batched));
        };
        step(&mut r, &editor, "idle frame");
        let target = ItemId(5 * columns + 6);
        recolor(&mut editor, layer, target);
        step(&mut r, &editor, "recolor one path");
        editor.undo().unwrap();
        step(&mut r, &editor, "undo");
        editor.redo().unwrap();
        step(&mut r, &editor, "redo");
        let near: Vec<ItemId> = (0..10_000).filter(|i| { let [x, y] = grid_at(columns, *i); x < 400. && y < 300. }).map(|i| ItemId(i + 1)).collect();
        for (name, moving) in [("drag one path", vec![target]), ("drag 500 paths", near[..500].to_vec())] {
            let items: Arc<BTreeSet<ItemId>> = Arc::new(moving.into_iter().collect());
            for offset in [[3., 4.], [9., 7.]] {
                r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: translation(offset) }));
                step(&mut r, &editor, name);
            }
            r.set_vector_motion(None);
            step(&mut r, &editor, "drag cancelled");
        }
        eprintln!("{count} paths: {rows:?}");
        rows
    }).collect();
    assert_eq!(rows[0], rows[1], "frame work must not grow with paths outside the view");
}

#[test]
fn frames_over_the_derived_budget_rescan_only_after_growth_or_a_stale_level() {
    let (mut editor, layer) = document([300, 200], records());
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    let at = |zoom: f32, editor: &layer_core::Editor, r: &mut WgpuRasterizer| submit_ready(r, FramePacket {
        view: layer_render::ViewState { width_px: 300, height_px: 200, document_to_surface: [zoom, 0., 0., zoom, 0., 0.] }, composite_all: false, ..packet(editor.document().scene(), [300, 200]) });
    let entries = |r: &WgpuRasterizer, level: i32| -> usize { r.scene.as_ref().unwrap().vectors.layers.values().flat_map(|layer| layer.items.iter().flatten()).map(|item| item.derived.iter().filter(|d| d.level == level).count()).sum() };
    at(0.5, &editor, &mut r);
    assert_eq!(r.scale_display.as_ref().unwrap().plan.level, 1);
    assert_eq!(r.scale_display.as_ref().unwrap().plan.bounds, PixelRect::full([300, 200]));
    assert_eq!(r.navigator.scale(), 1.);
    assert!(entries(&r, 0) > 0);
    let drawn = entries(&r, 1);
    assert!(drawn > 0);
    for layer in r.scene.as_mut().unwrap().vectors.layers.values_mut() { layer.derived_bytes += DERIVED_BYTES; }
    let draw = |i: u64, zoom: f32, editor: &mut layer_core::Editor, r: &mut WgpuRasterizer| {
        let object = editor.document().scene().vector_layer(layer).unwrap().insert_front(vec![stroke(1000 + i, &[[10. + i as f64 * 9., 5.], [14. + i as f64 * 9., 9.]], 2., [0.9, 0.1, 0.1, 1.])]);
        editor.perform(editor.document().vector_object_edit(layer, object).unwrap()).unwrap();
        at(zoom, editor, r);
    };
    draw(0, 0.5, &mut editor, &mut r);
    let trimmed = r.scene.as_ref().unwrap().vectors.trimmed;
    for i in 1..4 {
        draw(i, 0.5, &mut editor, &mut r);
        assert_eq!(r.scene.as_ref().unwrap().vectors.trimmed, trimmed, "small edits at active levels do not rescan retained geometry");
    }
    assert_eq!(entries(&r, 1), drawn + 4, "frames that derive little keep the unused entries of the level in use");
    let last_used = r.scene.as_ref().unwrap().vectors.levels.iter().filter(|((_, level), _)| *level == 1)
        .map(|(_, used)| *used).max().unwrap();
    for i in 4..8 { draw(i, 1., &mut editor, &mut r); }
    assert_eq!(r.scale_display.as_ref().unwrap().plan.level, 0);
    assert_eq!(r.scale_display.as_ref().unwrap().plan.bounds, PixelRect::full([300, 200]));
    assert_eq!(r.navigator.scale(), 1.);
    assert!(last_used + 2 < r.scene.as_ref().unwrap().vectors.frame);
    assert!(entries(&r, 0) > 0);
    assert_eq!(entries(&r, 1), 0, "a level no longer drawn is evicted");
}

#[test]
fn removing_or_dragging_a_lone_path_clears_tiles_no_other_path_covers() {
    use std::collections::BTreeSet;
    let records = vec![stroke(1, &[[40., 40.], [120., 60.]], 6., [0.9, 0.2, 0.1, 1.]), stroke(2, &[[200., 150.], [280., 170.]], 6., [0.1, 0.2, 0.9, 1.])];
    let (mut editor, layer) = document([300, 200], records);
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready(&mut r, packet(editor.document().scene(), [300, 200]));
    let fresh = |editor: &layer_core::Editor| {
        let mut fresh = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
        submit_ready(&mut fresh, packet(editor.document().scene(), [300, 200]));
        display(&fresh)
    };
    let items: Arc<BTreeSet<ItemId>> = Arc::new([ItemId(1)].into());
    r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: translation([30., 20.]) }));
    submit_ready(&mut r, FramePacket { composite_all: false, ..packet(editor.document().scene(), [300, 200]) });
    r.set_vector_motion(None);
    submit_ready(&mut r, FramePacket { composite_all: false, ..packet(editor.document().scene(), [300, 200]) });
    assert!(max_error(&display(&r), &fresh(&editor)) < 1e-5, "a cancelled drag restores the lone path");
    let object = editor.document().scene().vector_layer(layer).unwrap().clone();
    editor.perform(editor.document().vector_object_edit(layer, object.replace([(object.find(ItemId(1)).unwrap(), None)])).unwrap()).unwrap();
    submit_ready(&mut r, FramePacket { composite_all: true, ..packet(editor.document().scene(), [300, 200]) });
    assert!(max_error(&display(&r), &fresh(&editor)) < 1e-5, "removing the lone path clears its tiles");
}

#[test]
fn vector_layer_thumbnails_show_their_paths() {
    let (editor, layer) = document([2048, 1536], vec![stroke(1, &[[200., 700.], [1800., 760.]], 24., [0.2, 0.6, 0.2, 1.])]);
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready(&mut r, packet(editor.document().scene(), [2048, 1536]));
    let inked = |r: &mut WgpuRasterizer| {
        crate::test_support::thumbnail(r, 1, layer_render::ThumbnailTarget::Occurrence(layer)).bytes
            .as_chunks::<4>().0.iter().filter(|p| p[3] > 128).count()
    };
    let shown = inked(&mut r);
    assert!(shown > 20, "the thumbnail shows the line: {shown} pixels");
    r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: Arc::new([ItemId(1)].into()), transform: translation([40., 30.]) }));
    submit_ready(&mut r, FramePacket { composite_all: false, ..packet(editor.document().scene(), [2048, 1536]) });
    assert_eq!(inked(&mut r), shown, "a drag in progress keeps its paths in the thumbnail");
    let mut editor = editor;
    let moved = editor.document().scene().vector_layer(layer).unwrap().transform_items(&[ItemId(1)].into(), layer_core::authored::Affine64([1., 0., 0., 1., 40., 30.]), true).unwrap();
    editor.perform(editor.document().vector_object_edit(layer, moved).unwrap()).unwrap();
    r.set_vector_motion(None);
    r.submit(FramePacket { composite_all: true, ..packet(editor.document().scene(), [2048, 1536]) }).unwrap();
    assert!(inked(&mut r) > 20, "the thumbnail after the move shows the line");
}

fn presented(r: &WgpuRasterizer, view: layer_render::ViewState) -> Vec<u8> {
    let (texture, target) = crate::create_target(r.device(), [view.width_px, view.height_px], wgpu::TextureFormat::Rgba8UnormSrgb, "vector motion presentation");
    let mut presenter = crate::present::ViewportPresenter::for_surface(r, wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb).unwrap();
    pollster::block_on(presenter.prepare(r)).unwrap();
    presenter.present(r, &target, view, [1.; 4]).unwrap();
    crate::layer_tests::page_bytes(r, &texture)
}
fn motion_fixture(blend: layer_core::LayerBlend, opacity: f32) -> (layer_core::Editor, OccurrenceHandle, Arc<std::collections::BTreeSet<ItemId>>) {
    let mut records: Vec<Record> = (0..6).map(|i| stroke(9000 + i, &[[200. + i as f64 * 60., 300.], [400. + i as f64 * 50., 500.]], 9., [0.9, 0.2, 0.1, 0.6])).collect();
    records.extend(crate::vector::bench::scene_b([1200., 900.], 1500).into_iter().map(Record::Path));
    let (mut editor, layer) = document([1200, 900], records);
    let mut occurrence = editor.document().scene().occurrence(layer).unwrap().clone();
    occurrence.opacity = opacity;
    editor.perform(layer_core::Edit::Occurrence(layer_core::RecordChange::replace(&editor.document().artwork.occurrences, layer, Some(occurrence)).unwrap())).unwrap();
    let cover = VectorObject::from_records(vec![shape(1, [150., 350., 700., 520.], [0.1, 0.3, 0.9, 0.5])]);
    let (upper, edit) = editor.document().create_vector_layer_edit("Above", cover, None, 0).unwrap();
    editor.perform(edit).unwrap();
    let mut occurrence = editor.document().scene().occurrence(upper).unwrap().clone();
    occurrence.blend = blend;
    editor.perform(layer_core::Edit::Occurrence(layer_core::RecordChange::replace(&editor.document().artwork.occurrences, upper, Some(occurrence)).unwrap())).unwrap();
    (editor, layer, Arc::new((9000..9006).map(ItemId).collect()))
}
fn committed(editor: &layer_core::Editor, layer: OccurrenceHandle, items: &std::collections::BTreeSet<ItemId>, transform: layer_core::authored::Affine64) -> layer_core::Editor {
    let moved_object = editor.document().scene().vector_layer(layer).unwrap().transform_items(items, transform, true).unwrap();
    let mut moved = layer_core::Editor::new(editor.document().clone());
    moved.perform(moved.document().vector_object_edit(layer, moved_object).unwrap()).unwrap();
    moved
}
#[test]
fn moving_paths_show_at_their_offset_under_other_layers_and_hand_off_to_the_committed_move() {
    let extent = [1200u32, 900u32];
    for (zoom, blend, opacity) in [(1f32, layer_core::LayerBlend::Normal, 1f32), (0.5, layer_core::LayerBlend::Normal, 1.), (1., layer_core::LayerBlend::Multiply, 1.), (0.5, layer_core::LayerBlend::Normal, 0.8)] {
        let view = layer_render::ViewState { width_px: 600, height_px: 450, document_to_surface: [zoom, 0., 0., zoom, 0., 0.] };
        let (mut editor, layer, items) = motion_fixture(blend, opacity);
        let split = blend == layer_core::LayerBlend::Normal && opacity == 1.;
        let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
        submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
        let shown = |r: &WgpuRasterizer| if split { presented(r, view).into_iter().map(f32::from).collect::<Vec<_>>() } else { display(r).into_iter().flatten().collect() };
        let tolerance = if split { 1.5 } else { 1e-5 };
        let close = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0., f32::max);
        let original = shown(&r);
        let moved = committed(&editor, layer, &items, translation([38., -22.]));
        let mut fresh = WgpuRasterizer::new_native_headless(moved.document().composition().color).unwrap();
        submit_ready(&mut fresh, FramePacket { view, ..packet(moved.document().scene(), extent) });
        let expected = shown(&fresh);
        for offset in [[10., 6.], [24., -12.], [38., -22.]] {
            r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: translation(offset) }));
            submit_ready(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
        }
        let error = close(&shown(&r), &expected);
        assert!(error < if split { tolerance } else { HALF_FLOAT_ROUNDING }, "moving paths at zoom {zoom} under a {blend:?} layer must show where the move puts them: {error}");
        assert_eq!(max_error(&display(&r), &display(&fresh)) > 0.1, split, "drags under normal layers present moving paths without recompositing them");
        r.set_vector_motion(None);
        submit_ready(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
        assert!(close(&shown(&r), &original) < tolerance, "cancelling a move restores the layer at zoom {zoom} under a {blend:?} layer");
        r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: translation([38., -22.]) }));
        submit_ready(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
        editor.perform(editor.document().vector_object_edit(layer, moved.document().scene().vector_layer(layer).unwrap().clone()).unwrap()).unwrap();
        r.set_vector_motion(None);
        submit_ready(&mut r, FramePacket { view, composite_all: true, ..packet(editor.document().scene(), extent) });
        let error = close(&shown(&r), &expected);
        assert!(error < tolerance, "committing the move looks like its preview at zoom {zoom} under a {blend:?} layer: {error}");
    }
}

#[test]
fn pressing_selected_paths_draws_nothing_their_selection_prepared_and_deselecting_releases_it() {
    let extent = [1200u32, 900u32];
    for zoom in [1f32, 0.5] {
        let view = layer_render::ViewState { width_px: 600, height_px: 450, document_to_surface: [zoom, 0., 0., zoom, 0., 0.] };
        let (editor, layer, items) = motion_fixture(layer_core::LayerBlend::Normal, 1.);
        let selection = layer_core::authored::VectorItemSelection { layer, items: items.clone() };
        let frame = FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) };
        let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
        submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
        let idle = layer_render::CanvasRenderer::telemetry(&r).resident_bytes;
        r.set_vector_selection(Some(&selection));
        submit_ready(&mut r, frame);
        assert!(r.scene.as_ref().unwrap().vectors.motion.is_some(), "selecting paths prepares their moving image at zoom {zoom}");
        let shown = presented(&r, view);
        let (tiles, composited) = (r.metrics.vector_tiles, r.metrics.composited_pixels);
        r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: translation([0.; 2]) }));
        submit_ready(&mut r, frame);
        assert_eq!(r.metrics.vector_tiles, tiles, "pressing prepared paths at zoom {zoom} draws no vector tiles");
        let bounds = super::motion_bounds(editor.document().scene(), layer, &items).in_frame(extent);
        assert!(r.metrics.composited_pixels - composited <= page_coordinates(bounds).count() as u64 * u64::from(PAGE_SIZE * PAGE_SIZE),
            "pressing recomposites only the pages the paths leave");
        assert!(presented(&r, view).iter().zip(&shown).all(|(a, b)| a.abs_diff(*b) <= 1), "pressing changes nothing on screen");
        let moved = committed(&editor, layer, &items, translation([38., -22.]));
        let mut fresh = WgpuRasterizer::new_native_headless(moved.document().composition().color).unwrap();
        submit_ready(&mut fresh, FramePacket { view, ..packet(moved.document().scene(), extent) });
        r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: translation([38., -22.]) }));
        submit_ready(&mut r, frame);
        assert_eq!(r.metrics.vector_tiles, tiles, "dragging prepared paths draws no vector tiles");
        assert!(presented(&r, view).iter().zip(presented(&fresh, view)).all(|(a, b)| a.abs_diff(b) <= 1), "the prepared drag shows where the move puts the paths at zoom {zoom}");
        r.set_vector_motion(None);
        r.set_vector_selection(None);
        submit_ready(&mut r, frame);
        let vectors = &r.scene.as_ref().unwrap().vectors;
        assert!(vectors.motion.is_none(), "deselecting drops the moving image");
        let retained = vectors.spare_motion.as_ref().map(|image| image.texture.clone()).expect("the moving image's texture is kept for the next selection");
        let kept = idle + texture_bytes(&retained);
        r.scene.as_ref().unwrap().release_pages_by(layer_render::CanvasRenderer::telemetry(&r).resident_bytes.saturating_sub(kept));
        submit_ready(&mut r, frame);
        let resident = layer_render::CanvasRenderer::telemetry(&r).resident_bytes;
        assert!(resident <= kept, "deselecting retains, beyond idle storage and the moving image, only pages memory pressure releases: {resident} after {idle}");
        assert!(presented(&r, view).iter().zip(&shown).all(|(a, b)| a.abs_diff(*b) <= 1), "the cancelled drag restores the paths at zoom {zoom}");
        let fewer = Arc::new(items.iter().take(2).copied().collect::<std::collections::BTreeSet<_>>());
        r.set_vector_selection(Some(&layer_core::authored::VectorItemSelection { layer, items: fewer }));
        submit_ready(&mut r, frame);
        assert_eq!(r.scene.as_ref().unwrap().vectors.motion.as_ref().map(|motion| motion.image.texture.clone()), Some(retained),
            "selecting other paths draws their moving image into the kept texture instead of allocating one at zoom {zoom}");
    }
}

#[test]
fn crossing_a_level_with_selected_paths_prepares_a_few_pages_a_frame_and_keeps_the_moving_image() {
    use std::collections::BTreeSet;
    let extent = [1200u32, 900u32];
    let (editor, layer, _) = motion_fixture(layer_core::LayerBlend::Normal, 1.);
    let items: Arc<BTreeSet<ItemId>> = Arc::new(editor.document().scene().vector_layer(layer).unwrap().paths().map(|(_, path)| path.id).collect());
    let at = |zoom: f32| layer_render::ViewState { width_px: 600, height_px: 450, document_to_surface: [zoom, 0., 0., zoom, 0., 0.] };
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready(&mut r, FramePacket { view: at(1.), ..packet(editor.document().scene(), extent) });
    r.set_vector_selection(Some(&layer_core::authored::VectorItemSelection { layer, items: items.clone() }));
    submit_ready(&mut r, FramePacket { view: at(1.), composite_all: false, ..packet(editor.document().scene(), extent) });
    let texture = |r: &WgpuRasterizer| r.scene.as_ref().unwrap().vectors.motion.as_ref().map(|motion| (motion.image.texture.clone(), motion.key.level));
    let (prepared, level) = texture(&r).expect("selecting prepares the moving image");
    let mut frames = 0;
    loop {
        let (pages, before) = (r.scale_display.as_ref().unwrap().prepared_pages(), texture(&r).unwrap());
        r.submit(FramePacket { view: at(0.5), composite_all: false, ..packet(editor.document().scene(), extent) }).unwrap();
        r.wait_idle().unwrap();
        let cache = r.scale_display.as_ref().unwrap();
        let (now, image) = (cache.prepared_pages(), texture(&r).unwrap());
        assert!(now.saturating_sub(pages) <= scale::APPROXIMATE_PAGES * 2, "frame {frames} prepares {} pages of the selection's halves", now.saturating_sub(pages));
        assert!(image.1 == level && image.0 == prepared || image.1 != level, "the moving image stays until its new level is ready");
        if image.1 != before.1 { assert_ne!(image.1, level); }
        frames += 1;
        if r.next_frame()!=layer_render::FrameDemand::Work { break; }
        assert!(frames < 400, "preparation finishes");
    }
    assert!(frames > 2, "a level crossing spreads the selection's preparation over frames: {frames}");
    assert_ne!(texture(&r).unwrap().1, level, "the moving image reaches the new level");
    let extent = [4000u32, 3000u32];
    let (editor, layer) = crowded(extent, 2000);
    let items: Arc<BTreeSet<ItemId>> = Arc::new(editor.document().scene().vector_layer(layer).unwrap().paths().step_by(10).map(|(_, path)| path.id).collect());
    let view = layer_render::ViewState { width_px: 4000, height_px: 3000, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    r.set_vector_selection(Some(&layer_core::authored::VectorItemSelection { layer, items }));
    submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
    let passes = r.metrics.command_passes;
    for _ in 0..3 { submit_ready(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) }); }
    assert_eq!(r.metrics.command_passes, passes, "selected paths whose halves the display cannot keep prepare nothing in later frames");
}

fn widened(paths: Vec<PathItem>, width: f64) -> Arc<[PathItem]> {
    paths.into_iter().map(|path| {
        let entries = path.style.entries.iter().map(|entry| match entry { PaintEntry::Stroke(stroke) => PaintEntry::Stroke(Stroke { width, ..stroke.clone() }), entry => entry.clone() }).collect();
        path.with_style(Arc::new(Style::new(entries)))
    }).collect()
}
#[test]
fn replacement_paths_redraw_only_the_moving_image_and_match_the_applied_edit() {
    let extent = [1200u32, 900u32];
    for (zoom, opacity) in [(1f32, 1f32), (0.5, 1.), (0.5, 0.8)] {
        let split = opacity == 1.;
        let view = layer_render::ViewState { width_px: 600, height_px: 450, document_to_surface: [zoom, 0., 0., zoom, 0., 0.] };
        let (mut editor, layer, items) = motion_fixture(layer_core::LayerBlend::Normal, opacity);
        let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
        fn frame(editor: &layer_core::Editor, view: layer_render::ViewState, extent: [u32; 2]) -> FramePacket<'_> { FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) } }
        submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
        r.set_vector_selection(Some(&layer_core::authored::VectorItemSelection { layer, items: items.clone() }));
        submit_ready(&mut r, frame(&editor, view, extent));
        r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: translation([0., 0.]) }));
        submit_ready(&mut r, frame(&editor, view, extent));
        let layer_display = display(&r);
        let object = editor.document().scene().vector_layer(layer).unwrap().clone();
        let shown = |r: &WgpuRasterizer| -> Vec<f32> { if split { presented(r, view).into_iter().map(|v| f32::from(v) / 255.).collect() } else { display(r).into_iter().flatten().collect() } };
        let close = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0., f32::max);
        let tolerance = if split { 2.5 / 255. } else { 1e-5 };
        let preview = if split { tolerance } else { HALF_FLOAT_ROUNDING };
        for width in [12., 3., 16.] {
            let paths = widened(object.selected(&items), width);
            r.set_vector_motion_paths(Some(paths.clone()));
            let tiles = r.metrics.vector_tiles;
            r.submit(frame(&editor, view, extent)).unwrap();
            r.wait_idle().unwrap();
            assert!(r.metrics.vector_tiles > tiles, "a {width} px width preview redraws the moving image");
            if split {
                assert!(r.metrics.frame_composited_pages.is_empty(), "a {width} px width preview at zoom {zoom} recomposites no layer pages: {:?}", r.metrics.frame_composited_pages);
                assert!(r.next_frame()!=layer_render::FrameDemand::Work, "a {width} px width preview is complete in its frame");
            }
            submit_ready(&mut r, frame(&editor, view, extent));
            let edited = object.with_paths(object.selected_paths(&items).into_iter().map(|(position, _)| position).zip(paths.iter().cloned())).unwrap();
            let mut applied = layer_core::Editor::new(editor.document().clone());
            applied.perform(applied.document().vector_object_edit(layer, edited).unwrap()).unwrap();
            let mut fresh = WgpuRasterizer::new_native_headless(applied.document().composition().color).unwrap();
            submit_ready(&mut fresh, FramePacket { view, ..packet(applied.document().scene(), extent) });
            let error = close(&shown(&r), &shown(&fresh));
            assert!(error <= preview, "a {width} px width preview at zoom {zoom}, opacity {opacity} shows what applying it draws: {error}");
        }
        assert!(!split || max_error(&display(&r), &layer_display) == 0., "the layer keeps its own paths until the edit is applied");
        let paths = widened(object.selected(&items), 16.);
        let edited = object.with_paths(object.selected_paths(&items).into_iter().map(|(position, _)| position).zip(paths.iter().cloned())).unwrap();
        editor.perform(editor.document().vector_object_edit(layer, edited).unwrap()).unwrap();
        r.set_vector_motion_paths(None);
        r.set_vector_motion(None);
        submit_ready(&mut r, FramePacket { view, composite_all: true, ..packet(editor.document().scene(), extent) });
        let mut fresh = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
        submit_ready(&mut fresh, FramePacket { view, ..packet(editor.document().scene(), extent) });
        assert!(close(&shown(&r), &shown(&fresh)) <= tolerance, "applying the edit at zoom {zoom}, opacity {opacity} hands off without change");
        assert!(r.scene.as_ref().unwrap().vectors.replacement_count() == 0, "applying the edit releases the replacement derivations");
    }
}

#[test]
fn replacement_paths_derive_only_changed_outlines_once() {
    let extent = [1200u32, 900u32];
    let view = layer_render::ViewState { width_px: 600, height_px: 450, document_to_surface: [0.5, 0., 0., 0.5, 0., 0.] };
    let (editor, layer, items) = motion_fixture(layer_core::LayerBlend::Normal, 1.);
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    let frame = FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) };
    submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
    r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: translation([0.; 2]) }));
    submit_ready(&mut r, frame);
    let object = editor.document().scene().vector_layer(layer).unwrap().clone();
    let recolored = |paths: &[PathItem], rgba: [f32; 4]| -> Arc<[PathItem]> { paths.iter().map(|path| {
        let entries = path.style.entries.iter().map(|entry| match entry { PaintEntry::Stroke(stroke) => PaintEntry::Stroke(Stroke { paint: paint(rgba), ..stroke.clone() }), entry => entry.clone() }).collect();
        path.with_style(Arc::new(Style::new(entries)))
    }).collect() };
    let derived = |r: &WgpuRasterizer| r.scene.as_ref().unwrap().vectors.derived_paths();
    let wide = widened(object.selected(&items), 14.);
    for (paths, expected, change) in [(wide.clone(), items.len(), "a width"), (recolored(&wide, [0.1, 0.8, 0.2, 1.]), 0, "a color"),
        (recolored(&wide, [0.1, 0.8, 0.2, 1.]).iter().cloned().collect(), 0, "the same color again"), (widened(wide.to_vec(), 5.), items.len(), "another width")] {
        let (before, tiles) = (derived(&r), r.metrics.vector_tiles);
        r.set_vector_motion_paths(Some(paths));
        submit_ready(&mut r, frame);
        assert_eq!(derived(&r) - before, expected as u64, "{change} change derives only the paths whose outline changed, once");
        assert!(r.metrics.vector_tiles > tiles, "{change} change redraws the moving image");
    }
}

#[test]
fn replacement_previews_present_only_the_moving_images_bounds() {
    let extent = [1200u32, 900u32];
    let view = layer_render::ViewState { width_px: 600, height_px: 450, document_to_surface: [0.5, 0., 0., 0.5, 0., 0.] };
    let (editor, layer, items) = motion_fixture(layer_core::LayerBlend::Normal, 1.);
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    let frame = FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) };
    submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
    r.set_vector_selection(Some(&layer_core::authored::VectorItemSelection { layer, items: items.clone() }));
    submit_ready(&mut r, frame);
    r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: translation([0.; 2]) }));
    submit_ready(&mut r, frame);
    let (texture, target) = crate::create_target(r.device(), [view.width_px, view.height_px], wgpu::TextureFormat::Rgba8UnormSrgb, "replacement presentation");
    let mut presenter = crate::present::ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb).unwrap();
    presenter.set_target_retention(crate::TargetRetention::Kept);
    pollster::block_on(presenter.prepare(&r)).unwrap();
    presenter.present(&r, &target, view, [1.; 4]).unwrap();
    let object = editor.document().scene().vector_layer(layer).unwrap().clone();
    for width in [14., 4., 20.] {
        let before = r.display_motion().unwrap().2;
        r.set_vector_motion_paths(Some(widened(object.selected(&items), width)));
        submit_ready(&mut r, frame);
        let after = r.display_motion().unwrap().2;
        pollster::block_on(presenter.prepare(&r)).unwrap();
        presenter.present(&r, &target, view, [1.; 4]).unwrap();
        let mut expected = Vec::new();
        for moved in [before, after] { crate::present_damage::add_region(&mut expected, crate::present_damage::damage(moved.in_frame(extent), view, 0)); }
        let expected: u64 = expected.iter().map(|area| area.intersect(PixelRect::full([view.width_px, view.height_px])).area()).sum();
        assert_eq!(presenter.damage_area_pixels(), expected, "a {width} px preview presents the moving image's old and new bounds");
        assert!(expected * 4 < u64::from(view.width_px * view.height_px), "the moving bounds are a small part of the view: {expected}");
        let error = crate::layer_tests::page_bytes(&r, &texture).iter().zip(presented(&r, view)).map(|(a, b)| a.abs_diff(b)).max().unwrap();
        assert!(error <= 1, "the {width} px preview's partial presentation matches a full one: {error}");
    }
}

#[test]
fn a_split_drag_presents_through_the_full_viewport() {
    let extent = [1200u32, 900u32];
    let view = layer_render::ViewState { width_px: 600, height_px: 450, document_to_surface: [0.5, 0., 0., 0.5, 0., 0.] };
    let (editor, layer, items) = motion_fixture(layer_core::LayerBlend::Normal, 1.);
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    let frame = FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) };
    submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
    let mut presenter = crate::present::plain_tests::plain_ready(&r, wgpu::TextureFormat::Rgba8UnormSrgb);
    assert!(crate::present::plain_tests::present(&mut presenter, &r, view).used_plain, "a still drawing presents through the plain viewport");
    r.set_vector_selection(Some(&layer_core::authored::VectorItemSelection { layer, items: items.clone() }));
    submit_ready(&mut r, frame);
    r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items, transform: translation([24., -12.]) }));
    submit_ready(&mut r, frame);
    assert!(r.display_motion().is_some(), "the drag presents through the split");
    let drawn = crate::present::plain_tests::present(&mut presenter, &r, view);
    let failure = crate::present::plain_tests::full_viewport_failure(&drawn, "a split drag");
    assert!(failure.is_none(), "{failure:?}");
}

#[test]
fn a_vector_drawing_opened_zoomed_out_presents_what_it_composed() {
    let extent = [1200u32, 900u32];
    let view = layer_render::ViewState { width_px: 600, height_px: 450, document_to_surface: [0.5, 0., 0., 0.5, 0., 0.] };
    let (editor, ..) = motion_fixture(layer_core::LayerBlend::Normal, 1.);
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
    assert!(r.scale_display.as_ref().is_some_and(|cache| cache.plan.level == 1));
    let shown = presented(&r, view).chunks(4).filter(|pixel| pixel[..3] != [255; 3]).count();
    assert!(shown * 2 > view.width_px as usize * view.height_px as usize, "the opened drawing presents its paths and transparency, not a blank page: {shown} pixels");
}

#[test]
fn turning_prepared_paths_composes_no_pages() {
    let extent = [1200u32, 900u32];
    let view = layer_render::ViewState { width_px: 600, height_px: 450, document_to_surface: [0.5, 0., 0., 0.5, 0., 0.] };
    let (editor, layer, items) = motion_fixture(layer_core::LayerBlend::Normal, 1.);
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    let frame = FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) };
    submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
    r.set_vector_selection(Some(&layer_core::authored::VectorItemSelection { layer, items: items.clone() }));
    submit_ready(&mut r, frame);
    let [x0, y0, x1, y1] = editor.document().scene().vector_layer(layer).unwrap().items_bounds(&items).unwrap();
    let center = [(x0 + x1) * 0.5, (y0 + y1) * 0.5];
    r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: translation([0.; 2]) }));
    submit_ready(&mut r, frame);
    for degrees in [10f64, 25., 40., 60., 90.] {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let transform = layer_core::authored::Affine64([cos, sin, -sin, cos, center[0] - cos * center[0] + sin * center[1], center[1] - sin * center[0] - cos * center[1]]);
        r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform }));
        r.submit(frame).unwrap();
        r.wait_idle().unwrap();
        assert!(r.display_motion().is_some(), "a {degrees}° turn presents through the split");
        assert!(r.metrics.frame_composited_pages.is_empty(), "a {degrees}° turn of prepared paths composes {:?}", r.metrics.frame_composited_pages);
    }
}

#[test]
fn scaled_and_rotated_paths_preview_from_their_moving_image_near_the_committed_transform() {
    let extent = [1200u32, 900u32];
    let view = layer_render::ViewState { width_px: 600, height_px: 450, document_to_surface: [0.5, 0., 0., 0.5, 0., 0.] };
    let turn = |degrees: f64, scale: f64| {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let [a, b, c, d] = [cos * scale, sin * scale, -sin * scale, cos * scale];
        let center = [450., 400.];
        layer_core::authored::Affine64([a, b, c, d, center[0] - a * center[0] - c * center[1], center[1] - b * center[0] - d * center[1]])
    };
    for (blend, opacity) in [(layer_core::LayerBlend::Normal, 1f32), (layer_core::LayerBlend::Normal, 0.8)] {
        let (editor, layer, items) = motion_fixture(blend, opacity);
        let split = opacity == 1.;
        let shown = |r: &WgpuRasterizer| -> Vec<f32> { if split { presented(r, view).into_iter().map(|v| f32::from(v) / 255.).collect() } else { display(r).into_iter().flatten().collect() } };
        let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
        submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
        let frame = FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) };
        r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: turn(15., 1.2) }));
        submit_ready(&mut r, frame);
        let tiles = r.metrics.vector_tiles;
        for (degrees, scale) in [(20., 1.25), (25., 1.3)] {
            let transform = turn(degrees, scale);
            r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform }));
            submit_ready(&mut r, frame);
            assert_eq!(r.metrics.vector_tiles, tiles, "a {degrees}° turn scaled by {scale} resamples the moving image without drawing paths");
            let moved = committed(&editor, layer, &items, transform);
            let mut fresh = WgpuRasterizer::new_native_headless(moved.document().composition().color).unwrap();
            submit_ready(&mut fresh, FramePacket { view, ..packet(moved.document().scene(), extent) });
            let (actual, expected, before) = (shown(&r), shown(&fresh), { let mut plain = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap(); submit_ready(&mut plain, FramePacket { view, ..packet(editor.document().scene(), extent) }); shown(&plain) });
            let differing = |a: &[f32], b: &[f32]| a.iter().zip(b).filter(|(x, y)| (*x - *y).abs() > 0.15).count();
            let (error, moved_by) = (differing(&actual, &expected), differing(&before, &expected));
            assert!(moved_by > 500 && error * 10 < moved_by, "split {split}: the preview shows the turned paths where committing puts them: {error} differing values against {moved_by} for the unmoved layer");
        }
        r.set_vector_motion(None);
        submit_ready(&mut r, frame);
    }
}

#[test]
#[ignore = "crowded vector layer editing benchmark"]
fn crowded_vector_layer_edit_frames() {
    use std::collections::BTreeSet;
    let extent = [4000u32, 3000u32];
    let zoom: f32 = std::env::var("VECTOR_ZOOM").ok().and_then(|v| v.parse().ok()).unwrap_or(0.4);
    let view = layer_render::ViewState { width_px: 1920, height_px: 1200, document_to_surface: [zoom, 0., 0., zoom, 160. - 1200. * (zoom - 0.4).max(0.), -1300. * (zoom - 0.4).max(0.)] };
    let count = 50_000u64;
    let records: Vec<Record> = crate::vector::bench::scene_b([4000., 3000.], count).into_iter().map(Record::Path).collect();
    let (mut editor, layer) = document(extent, records);
    let tones = VectorObject::from_records((0..12).map(|i| shape(i + 1, [300. * i as f64, 200., 300. * i as f64 + 220., 2900.], [0.2, 0.4, 0.9, 0.3])).collect());
    let (_, edit) = editor.document().create_vector_layer_edit("Tones", tones, None, 0).unwrap();
    editor.perform(edit).unwrap();
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
    let object = editor.document().scene().vector_layer(layer).unwrap().clone();
    let mut index = layer_core::authored::vector::VectorIndex::default();
    let start = std::time::Instant::now();
    index.hit(&object, [0.; 2], 4.);
    let build = start.elapsed().as_secs_f64() * 1e3;
    let start = std::time::Instant::now();
    let probes: Vec<_> = (0..100).map(|i| index.hit(&object, [1200. + i as f64 * 13., 1400. + (i % 7) as f64 * 31.], 4.)).collect();
    let hit = start.elapsed().as_secs_f64() * 1e3 / 100.;
    eprintln!("hit index build {build:.2} ms, then {hit:.4} ms per probe, {} hits of 100", probes.iter().flatten().count());
    let [a, _, _, d, tx, ty] = view.document_to_surface.map(f64::from);
    let center = [(f64::from(view.width_px) * 0.5 - tx) / a, (f64::from(view.height_px) * 0.5 - ty) / d];
    let mut nearest: Vec<(f64, ItemId)> = object.paths().map(|(_, p)| { let b = p.bounds(); ((b[0] + b[2] - 2. * center[0]).hypot(b[1] + b[3] - 2. * center[1]), p.id) }).collect();
    nearest.sort_by(|x, y| x.0.total_cmp(&y.0));
    let ids: Vec<ItemId> = nearest.into_iter().map(|(_, id)| id).collect();
    let (_texture, target) = crate::create_target(r.device(), [view.width_px, view.height_px], wgpu::TextureFormat::Rgba8UnormSrgb, "vector motion presentation");
    let mut presenter = crate::present::ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb).unwrap();
    presenter.set_target_retention(crate::TargetRetention::Kept);
    {
        let points: Vec<_> = (0..400).map(|i| Anchor::corner([1200. + (i % 40) as f64 * 70., 1300. + (i / 40) as f64 * 170. + (i % 2) as f64 * 60.])).collect();
        let mut stroke = Stroke::new(paint([0.1, 0.2, 0.9, 1.]), 3.);
        stroke.cap = Cap::Round; stroke.join = Join::Round;
        let path = PathItem::new(ItemId(u64::MAX - 9), Arc::new(PathGeometry::new(vec![Subpath::new(&points, false)]).unwrap()), Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)])));
        r.set_vector_preview(Some(layer_render::VectorPreview { owner: layer, paths: [path].into(), revision: 1 }));
        timed(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
        r.set_vector_preview(None);
        let hidden = timed(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
        eprintln!("recompositing without vector work over {} pages: frame cpu {:.2} wall {:.2} ms", r.metrics.frame_composited_pages.len(), hidden.0, hidden.1);
        submit_ready(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
        pollster::block_on(presenter.prepare(&r)).unwrap();
        presenter.present(&r, &target, view, [1.; 4]).unwrap();
        r.wait_idle().unwrap();
    }
    for k in [1usize, 100, 5000] {
        let selected: BTreeSet<ItemId> = ids.iter().copied().take(k).collect();
        let items = Arc::new(selected.clone());
        let start = std::time::Instant::now();
        r.set_vector_selection(Some(&layer_core::authored::VectorItemSelection { layer, items: items.clone() }));
        submit_ready(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
        eprintln!("select {k} of {count}: prepared in {:.2} ms", start.elapsed().as_secs_f64() * 1e3);
        let mut drags = Vec::new();
        for i in 0..60 {
            r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: translation([i as f64 * 0.7, i as f64 * -0.4]) }));
            let start = std::time::Instant::now();
            r.submit(FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) }).unwrap();
            pollster::block_on(presenter.prepare(&r)).unwrap();
            presenter.present(&r, &target, view, [1.; 4]).unwrap();
            let cpu = start.elapsed().as_secs_f64() * 1e3;
            r.wait_idle().unwrap();
            drags.push((cpu, start.elapsed().as_secs_f64() * 1e3));
        }
        let first = drags[0];
        let (mut cpu, mut wall): (Vec<f64>, Vec<f64>) = drags[1..].iter().copied().unzip();
        eprintln!("drag {k} of {count}: first frame cpu {:.2} wall {:.2} ms; frame cpu p50 {:.2} p95 {:.2} ms, wall p50 {:.2} p95 {:.2} ms", first.0, first.1,
            percentile(&mut cpu, 0.5), percentile(&mut cpu, 0.95), percentile(&mut wall, 0.5), percentile(&mut wall, 0.95));
        let object = editor.document().scene().vector_layer(layer).unwrap().clone();
        let [x0, y0, x1, y1] = object.items_bounds(&selected).unwrap();
        let turn = |i: usize| {
            let (sin, cos) = (i as f64 * 0.01).sin_cos();
            let scale = 1. + i as f64 * 0.005;
            let [a, b, c, d] = [cos * scale, sin * scale, -sin * scale, cos * scale];
            let center = [(x0 + x1) * 0.5, (y0 + y1) * 0.5];
            layer_core::authored::Affine64([a, b, c, d, center[0] - a * center[0] - c * center[1], center[1] - b * center[0] - d * center[1]])
        };
        let mut turns = Vec::new();
        for i in 1..=30 {
            r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: turn(i) }));
            let start = std::time::Instant::now();
            r.submit(FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) }).unwrap();
            pollster::block_on(presenter.prepare(&r)).unwrap();
            presenter.present(&r, &target, view, [1.; 4]).unwrap();
            let cpu = start.elapsed().as_secs_f64() * 1e3;
            r.wait_idle().unwrap();
            turns.push((cpu, start.elapsed().as_secs_f64() * 1e3));
        }
        r.set_vector_motion(None);
        submit_ready(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
        let mut previewed = Vec::new();
        let mut preview = layer_core::Editor::new(editor.document().clone());
        for i in 1..=10 {
            let start = std::time::Instant::now();
            let turned = object.transform_items(&selected, turn(i), true).unwrap();
            preview.perform(preview.document().vector_object_edit(layer, turned).unwrap()).unwrap();
            r.submit(FramePacket { view, composite_all: false, ..packet(preview.document().scene(), extent) }).unwrap();
            pollster::block_on(presenter.prepare(&r)).unwrap();
            presenter.present(&r, &target, view, [1.; 4]).unwrap();
            let cpu = start.elapsed().as_secs_f64() * 1e3;
            r.wait_idle().unwrap();
            previewed.push((cpu, start.elapsed().as_secs_f64() * 1e3));
        }
        submit_ready(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
        report(&format!("turn {k} of {count} through the moving image"), &mut turns);
        report(&format!("turn {k} of {count} by re-deriving the paths"), &mut previewed);
        r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: translation([0., 0.]) }));
        submit_ready(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
        let mut scrubbed = Vec::new();
        let mut damage = 0;
        for i in 1..=30 {
            let start = std::time::Instant::now();
            r.set_vector_motion_paths(Some(widened(object.selected(&selected), 1. + i as f64 * 0.2)));
            r.submit(FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) }).unwrap();
            pollster::block_on(presenter.prepare(&r)).unwrap();
            presenter.present(&r, &target, view, [1.; 4]).unwrap();
            let cpu = start.elapsed().as_secs_f64() * 1e3;
            r.wait_idle().unwrap();
            scrubbed.push((cpu, start.elapsed().as_secs_f64() * 1e3));
            damage += presenter.damage_area_pixels();
        }
        eprintln!("width scrub {k}: presented {} pixels a frame of {}", damage / 30, view.width_px * view.height_px);
        r.set_vector_motion_paths(None);
        r.set_vector_motion(None);
        submit_ready(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
        let mut edited = Vec::new();
        let mut preview = layer_core::Editor::new(editor.document().clone());
        let positions: Vec<_> = object.selected_paths(&selected).into_iter().map(|(position, _)| position).collect();
        for i in 1..=10 {
            let start = std::time::Instant::now();
            let widths = object.with_paths(positions.iter().copied().zip(widened(object.selected(&selected), 1. + i as f64 * 0.2).iter().cloned())).unwrap();
            preview.perform(preview.document().vector_object_edit(layer, widths).unwrap()).unwrap();
            r.submit(FramePacket { view, composite_all: false, ..packet(preview.document().scene(), extent) }).unwrap();
            pollster::block_on(presenter.prepare(&r)).unwrap();
            presenter.present(&r, &target, view, [1.; 4]).unwrap();
            let cpu = start.elapsed().as_secs_f64() * 1e3;
            r.wait_idle().unwrap();
            edited.push((cpu, start.elapsed().as_secs_f64() * 1e3));
        }
        submit_ready(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
        report(&format!("width scrub {k} of {count} through the moving image"), &mut scrubbed);
        report(&format!("width scrub {k} of {count} by editing the layer"), &mut edited);
        r.set_vector_selection(None);
        submit_ready(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
        let start = std::time::Instant::now();
        let moved = object.transform_items(&selected, layer_core::authored::Affine64([1., 0., 0., 1., 37., -21.]), true).unwrap();
        let transform = start.elapsed().as_secs_f64() * 1e3;
        let start = std::time::Instant::now();
        editor.perform(editor.document().vector_object_edit(layer, moved).unwrap()).unwrap();
        let perform = start.elapsed().as_secs_f64() * 1e3;
        let commit = timed(&mut r, FramePacket { view, composite_all: true, ..packet(editor.document().scene(), extent) });
        let pages = r.metrics.frame_composited_pages.len();
        let start = std::time::Instant::now();
        editor.undo().unwrap();
        let undo_perform = start.elapsed().as_secs_f64() * 1e3;
        let undo = timed(&mut r, FramePacket { view, composite_all: true, ..packet(editor.document().scene(), extent) });
        submit_ready(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
        eprintln!("move {k} of {count}: transform {transform:.2} ms, perform {perform:.2} ms, frame over {pages} pages cpu {:.2} wall {:.2} ms; undo perform {undo_perform:.2} ms, frame cpu {:.2} wall {:.2} ms",
            commit.0, commit.1, undo.0, undo.1);
    }
}

#[test]
fn split_drags_redraw_neither_the_overview_nor_the_navigator() {
    use std::collections::BTreeSet;
    let extent = [2400u32, 1800u32];
    let view = layer_render::ViewState { width_px: 600, height_px: 450, document_to_surface: [1., 0., 0., 1., -300., -200.] };
    let mut records: Vec<Record> = (0..4).map(|i| stroke(9000 + i, &[[400. + i as f64 * 40., 300.], [600. + i as f64 * 30., 500.]], 9., [0.9, 0.2, 0.1, 0.8])).collect();
    records.extend(crate::vector::bench::scene_b([2400., 1800.], 1500).into_iter().map(Record::Path));
    let (mut editor, layer) = document(extent, records);
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    fn frame(editor: &layer_core::Editor, view: layer_render::ViewState, extent: [u32; 2], time_seconds: f32) -> FramePacket<'_> {
        FramePacket { view, time_seconds, composite_all: false, ..packet(editor.document().scene(), extent) }
    }
    submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
    let navigator = r.navigator.revision;
    let items: Arc<BTreeSet<ItemId>> = Arc::new((9000..9004).map(ItemId).collect());
    let mut filled = BTreeSet::new();
    for i in 1..=12u32 {
        r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: translation([f64::from(i) * 3., f64::from(i) * -2.]) }));
        r.submit(frame(&editor, view, extent, i as f32 * 0.03)).unwrap();
        r.wait_idle().unwrap();
        assert!(r.display_motion().is_some(), "a top vector layer drags through the split preview");
        let region = r.vector_motion_region(extent).unwrap();
        for &(level, page) in &r.metrics.frame_composited_pages {
            assert!(level == 0 && !page_rect(page).intersect(region).is_empty() && filled.insert(page), "drag frame {i} recomposited {:?} outside {region:?} or again", (level, page));
        }
    }
    assert_eq!(r.navigator.revision, navigator, "the Navigator keeps the layer as it was until the move commits");
    let moved = editor.document().scene().vector_layer(layer).unwrap().transform_items(&items, layer_core::authored::Affine64([1., 0., 0., 1., 36., -24.]), true).unwrap();
    editor.perform(editor.document().vector_object_edit(layer, moved).unwrap()).unwrap();
    r.set_vector_motion(None);
    r.submit(FramePacket { composite_all: true, ..frame(&editor, view, extent, 1.) }).unwrap();
    r.wait_idle().unwrap();
    assert_ne!(r.navigator.revision, navigator, "the committed move refreshes the Navigator");
}

#[test]
fn a_split_recomposes_only_the_cells_its_moving_paths_leave() {
    use std::collections::BTreeSet;
    let extent = [2400u32, 1800u32];
    let view = layer_render::ViewState { width_px: 600, height_px: 450, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let mut records: Vec<Record> = (0..4).map(|i| stroke(9000 + i, &[[60. + i as f64 * 20., 60.], [120. + i as f64 * 20., 160.]], 6., [0.9, 0.2, 0.1, 0.8])).collect();
    records.extend((0..4).map(|i| stroke(9100 + i, &[[2200. + i as f64 * 20., 1600.], [2260. + i as f64 * 20., 1700.]], 6., [0.2, 0.2, 0.9, 0.8])));
    records.extend(crate::vector::bench::scene_b([2400., 1800.], 1500).into_iter().map(Record::Path));
    let (editor, layer) = document(extent, records);
    let frame = FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) };
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
    for (first, reached) in [(9000u64, true), (9100, false)] {
        let items: Arc<BTreeSet<ItemId>> = Arc::new((first..first + 4).map(ItemId).collect());
        let leaving = super::motion_bounds(editor.document().scene(), layer, &items).in_frame(extent);
        r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items, transform: translation([3., -2.]) }));
        let mut composed = Vec::new();
        for _ in 0..200 {
            r.submit(frame).unwrap();
            r.wait_idle().unwrap();
            let level = r.scale_display.as_ref().unwrap().plan.level;
            composed.extend(r.metrics.frame_composited_pages.iter().copied().filter(|(composed, _)| *composed == level));
            if r.next_frame() != layer_render::FrameDemand::Work { break; }
        }
        assert!(composed.iter().all(|(_, page)| !page_rect(*page).intersect(leaving).is_empty()), "a split recomposes only the view cells its moving paths leave: {composed:?} outside {leaving:?}");
        assert!(!reached || !composed.is_empty(), "a split recomposes the visible cells its moving paths leave");
        r.set_vector_motion(None);
        submit_ready(&mut r, frame);
    }
}

#[test]
fn a_settled_frame_names_no_vector_page_again() {
    let (editor, _, extent, _) = grid(10_000);
    let view = layer_render::ViewState { width_px: 800, height_px: 600, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
    let before = crate::test_support::PassCounts::snapshot();
    submit_ready(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
    assert_eq!(crate::test_support::PassCounts::snapshot().delta(before).vector_names, 0, "an unchanged frame reads the paths reaching no page again");
}

#[test]
fn appended_strokes_at_zoomed_out_levels_match_a_fresh_render() {
    let extent = [1200u32, 900u32];
    let view = layer_render::ViewState { width_px: 600, height_px: 450, document_to_surface: [0.5, 0., 0., 0.5, 0., 0.] };
    let records: Vec<Record> = crate::vector::bench::scene_b([1200., 900.], 2000).into_iter().map(Record::Path).collect();
    let (mut editor, layer) = document(extent, records);
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
    for (i, id) in [9001u64, 9002, 9003].into_iter().enumerate() {
        let y = 200. + i as f64 * 180.;
        let object = editor.document().scene().vector_layer(layer).unwrap().insert_front(vec![stroke(id, &[[100., y], [600., y + 90.], [1100., y]], 7., [0.9, 0.2, 0.1, 0.7])]);
        editor.perform(editor.document().vector_object_edit(layer, object).unwrap()).unwrap();
        submit_ready(&mut r, FramePacket { view, composite_all: true, ..packet(editor.document().scene(), extent) });
    }
    let mut fresh = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready(&mut fresh, FramePacket { view, ..packet(editor.document().scene(), extent) });
    let (a, b) = (display(&r), display(&fresh));
    let error = max_error(&a, &b);
    let width = r.scale_display.as_ref().unwrap().texture().width() as usize;
    let bad: Vec<usize> = a.iter().zip(&b).enumerate().filter(|(_, (x, y))| (0..4).any(|k| (x[k] - y[k]).abs() > 1e-3)).map(|(i, _)| i).collect();
    if !bad.is_empty() {
        let (xs, ys): (Vec<usize>, Vec<usize>) = bad.iter().map(|i| (i % width, i / width)).unzip();
        eprintln!("differing {} texels in x {}..{} y {}..{} (texture width {width})", bad.len(), xs.iter().min().unwrap(), xs.iter().max().unwrap(), ys.iter().min().unwrap(), ys.iter().max().unwrap());
    }
    assert!(error < 1e-5, "appended strokes must match a full render: {error}");
}

#[test]
fn merging_trimmed_crossings_preserves_ink_across_raster_pages() {
    let extent = [2133, 1600];
    let mut artwork = layer_core::authored::Artwork::new(extent).unwrap();
    crate::test_support::add_paint(&mut artwork, "Below", extent);
    let mut doc = layer_core::Document::from_artwork(artwork).unwrap();
    let ink = VectorObject::from_records(vec![
        stroke(3, &[[900.703125, 850.171875], [900.703125, 1149.859375]], 17.453125, [0., 0., 0., 1.]),
        stroke(2, &[[500.62890625, 850.171875], [500.62890625, 1149.859375]], 17.453125, [0., 0., 0., 1.]),
        stroke(1, &[[299.859375, 999.28125], [1100.00390625, 999.28125]], 17.453125, [0., 0., 0., 1.]),
    ]);
    let (layer, edit) = doc.create_vector_layer_edit("Ink", ink, None, 0).unwrap();
    doc.apply(edit).unwrap();
    doc.working.occurrence = Some(layer);
    let r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let view = layer_render::ViewState { width_px: 1067, height_px: 800, document_to_surface: [0.5, 0., 0., 0.5, 0., 0.] };
    let mut engine = layer_engine::CanvasEngine::new(r, doc, layer_engine::input_queue(16).1, view, layer_engine::ViewTransform::IDENTITY).unwrap();
    settle(&mut engine);
    let object = engine.document().scene().vector_layer(layer).unwrap();
    let trimmed = object.erase(&mut VectorIndex::default(), &Eraser { from: [700., 980.], to: [700., 1020.], radius: 32. }, EraseMode::ToIntersection).unwrap();
    engine.apply_edit(engine.document().vector_object_edit(layer, trimmed).unwrap()).unwrap();
    settle(&mut engine);
    let document = engine.document().clone();
    let mut reference = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
    let shown = native(&mut reference, &document);
    let plan = engine.document().merge_plan(layer_core::MergeKind::Down).unwrap();
    engine.insert_with_operations(plan.edits, vec![(plan.target, plan.operation)], None).unwrap();
    settle(&mut engine);
    let document = engine.document().clone();
    let baked = native(engine.backend_mut(), &document);
    for [x, y] in [[400, 1000], [1000, 1000], [500, 900], [900, 900]] {
        let at = y * extent[0] as usize + x;
        assert!(shown[at][3] > 0.99, "native capture loses ink at {x},{y}: {:?}", shown[at]);
        assert!(baked[at][3] > 0.99, "Merge Down loses ink at {x},{y}: {:?}", baked[at]);
    }
    assert!(max_error(&baked, &shown) < 2. / 255.);
}

#[test]
fn rasterizing_a_vector_layer_bakes_what_it_shows() {
    let (editor, layer) = document([300, 200], records());
    let doc = editor.document().clone();
    let mut engine = engine_for(doc.clone());
    let shown = native(engine.backend_mut(), &doc);
    let plan = engine.document().rasterize_plan(layer, false).unwrap();
    engine.insert_with_operations(plan.edits, vec![(plan.target, plan.operation)], None).unwrap();
    settle(&mut engine);
    assert!(engine.document().scene().vector_layer(layer).is_none());
    let document = engine.document().clone();
    let rasterized = native(engine.backend_mut(), &document);
    assert!(rasterized.iter().filter(|p| p[3] > 0.5).count() > 5000, "the paint layer holds the paths' pixels");
    assert!(max_error(&rasterized, &shown) < 2. / 255., "Rasterize Layer keeps the picture: {}", max_error(&rasterized, &shown));
}

#[test]
fn baking_a_window_of_paths_records_a_few_passes_not_several_per_page() {
    let extent = [2048u32, 2048u32];
    let (editor, layer) = crowded(extent, 3000);
    let view = layer_render::ViewState { width_px: 1024, height_px: 1024, document_to_surface: [0.5, 0., 0., 0.5, 0., 0.] };
    let r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    let mut engine = layer_engine::CanvasEngine::new(r, editor.document().clone(), layer_engine::input_queue(16).1, view, layer_engine::ViewTransform::IDENTITY).unwrap();
    settle(&mut engine);
    let plan = engine.document().rasterize_plan(layer, false).unwrap();
    engine.insert_with_operations(plan.edits, vec![(plan.target, plan.operation)], None).unwrap();
    let mut windows = 0;
    for _ in 0..2000 {
        let passes = engine.backend().metrics.command_passes;
        engine.render_frame().unwrap();
        engine.backend_mut().wait_idle().unwrap();
        let recorded = engine.backend().metrics.command_passes - passes;
        if !engine.has_pending_document_edits() { break; }
        if recorded > 0 {
            windows += 1;
            assert!(recorded <= 4, "baking a 1024-pixel window of 16 pages records {recorded} passes");
        }
    }
    assert!(windows >= 3, "Rasterize bakes the layer a window a frame: {windows} windows");
}

#[test]
fn baking_crowded_paths_derives_them_off_the_canvas_thread_and_keeps_the_picture() {
    let extent = [1200u32, 900u32];
    let (editor, layer) = document(extent, crate::vector::bench::scene_b([1200., 900.], 3000).into_iter().map(Record::Path).collect());
    let doc = editor.document().clone();
    let mut reference = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let shown = native(&mut reference, &doc);
    let view = layer_render::ViewState { width_px: 300, height_px: 225, document_to_surface: [0.25, 0., 0., 0.25, 0., 0.] };
    let r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut engine = layer_engine::CanvasEngine::new(r, doc.clone(), layer_engine::input_queue(16).1, view, layer_engine::ViewTransform::IDENTITY).unwrap();
    settle(&mut engine);
    let derived = |engine: &layer_engine::CanvasEngine<WgpuRasterizer>| engine.backend().scene.as_ref().unwrap().vectors.derived_paths();
    let before = derived(&engine);
    let plan = engine.document().rasterize_plan(layer, false).unwrap();
    engine.insert_with_operations(plan.edits, vec![(plan.target, plan.operation)], None).unwrap();
    settle(&mut engine);
    assert_eq!(derived(&engine), before, "the bake derives no path on the canvas thread");
    let document = engine.document().clone();
    let rasterized = native(engine.backend_mut(), &document);
    assert!(rasterized.iter().filter(|p| p[3] > 0.5).count() > 20_000, "the paint layer holds the paths' pixels");
    assert!(max_error(&rasterized, &shown) < 2. / 255., "Rasterize Layer keeps the picture: {}", max_error(&rasterized, &shown));
}

#[test]
fn paths_painted_onto_paint_layers_match_the_path_drawn_above_them() {
    let (editor, base) = document([300, 200], vec![shape(1, [30., 40., 200., 150.], [0.2, 0.6, 0.3, 0.7])]);
    let mut engine = engine_for(editor.document().clone());
    let plan = engine.document().rasterize_plan(base, false).unwrap();
    engine.insert_with_operations(plan.edits, vec![(plan.target, plan.operation)], None).unwrap();
    settle(&mut engine);
    let target = plan.target;
    assert_eq!(engine.document().target_offset(target), [0, 0]);
    let Record::Path(ink) = stroke(9, &[[20., 30.], [150., 180.], [280., 20.]], 12., [0.8, 0.1, 0.1, 0.9]) else { unreachable!() };
    for alpha_locked in [false, true] {
        let mut doc = engine.document().clone();
        if alpha_locked {
            let mut occurrence = doc.scene().occurrence(base).unwrap().clone();
            occurrence.alpha_locked = true;
            engine.apply_edit(layer_core::Edit::Occurrence(layer_core::RecordChange::replace(&doc.artwork.occurrences, base, Some(occurrence)).unwrap())).unwrap();
            settle(&mut engine);
            doc = engine.document().clone();
        }
        let (above, edit) = doc.create_vector_layer_edit("Ink", VectorObject::from_records(vec![Record::Path(ink.clone())]), None, 0).unwrap();
        let mut expected = doc.clone();
        expected.apply(edit).unwrap();
        if alpha_locked {
            let mut occurrence = expected.scene().occurrence(above).unwrap().clone();
            occurrence.attachment = layer_core::Attachment::Clip;
            expected.apply(layer_core::Edit::Occurrence(layer_core::RecordChange::replace(&expected.artwork.occurrences, above, Some(occurrence)).unwrap())).unwrap();
        }
        let shown = native(engine.backend_mut(), &expected);
        let (edits, operation) = engine.document().paint_path_plan(target, ink.clone()).unwrap();
        engine.insert_with_operations(edits, vec![(target, operation)], None).unwrap();
        settle(&mut engine);
        let document = engine.document().clone();
        let painted = native(engine.backend_mut(), &document);
        assert!(max_error(&painted, &shown) < 2. / 255., "alpha lock {alpha_locked}: {}", max_error(&painted, &shown));
        assert_eq!(document.scene().order().len(), doc.scene().order().len(), "no layer is added");
    }
}

#[test]
fn masks_hide_vector_layers_on_screen_and_once_rasterized_or_merged() {
    use layer_core::{Edit, RecordChange};
    let extent = [300u32, 200u32];
    let mut artwork = layer_core::authored::Artwork::new(extent).unwrap();
    crate::test_support::add_paint(&mut artwork, "Paint", extent);
    let mut doc = layer_core::Document::from_artwork(artwork).unwrap();
    let (layer, edit) = doc.create_vector_layer_edit("Ink", VectorObject::from_records(vec![stroke(1, &[[20., 100.], [280., 100.]], 12., [0.1, 0.1, 0.1, 1.])]), None, 0).unwrap();
    doc.apply(edit).unwrap();
    let mut engine = engine_for(doc);
    settle(&mut engine);
    let coverage = layer_core::CoverageSnapshot::reveal_all(engine.document().artwork.coverage.next_handle(), extent, [0, 0]);
    let mask = SourceTarget::Coverage(coverage.target);
    let mut occurrence = engine.document().scene().occurrence(layer).unwrap().clone();
    occurrence.mask = Some(coverage.use_);
    let mut working = engine.document().working.clone();
    working.occurrence = Some(layer);
    working.target = Some(mask);
    engine.apply_edit(Edit::Batch(vec![Edit::Coverage(RecordChange::insert(&engine.document().artwork.coverage, coverage.source)),
        Edit::Occurrence(RecordChange::replace(&engine.document().artwork.occurrences, layer, Some(occurrence)).unwrap()), Edit::Working(working)])).unwrap();
    settle(&mut engine);
    let mut hidden = layer_core::CoverageSnapshot::reveal_all(engine.document().artwork.coverage.next_handle(), extent, [0, 0]);
    hidden.source.default_coverage = 0.;
    hidden.selection = Some(layer_core::Selection::polygon(layer_core::Rect::from_extent([150, 200]).corners().to_vec()).unwrap());
    engine.append_raster_operation(mask, layer_core::RasterOperation {
        placement: layer_core::Affine::IDENTITY, coverage: hidden, kind: layer_core::RasterOperationKind::Erase { alpha_locked: false },
    }).unwrap();
    settle(&mut engine);
    let masked = engine.document().clone();
    let shown = display(engine.backend());
    let exact = native(engine.backend_mut(), &masked);
    let alpha = |pixels: &[[f32; 4]], x: usize| pixels[100 * extent[0] as usize + x][3];
    for pixels in [&shown, &exact] {
        assert!(alpha(pixels, 80) < 1e-3 && alpha(pixels, 220) > 0.99, "the mask hides the left of the line only: {} {}", alpha(pixels, 80), alpha(pixels, 220));
    }
    assert!(max_error(&shown, &exact) < HALF_FLOAT_ROUNDING);
    for (bake, apply_mask) in [("Rasterize Layer", Some(false)), ("Apply Mask", Some(true)), ("Merge Down", None)] {
        let mut engine = engine_for(masked.clone());
        settle(&mut engine);
        let plan = apply_mask.map_or_else(|| engine.document().merge_plan(layer_core::MergeKind::Down).unwrap(), |apply| engine.document().rasterize_plan(layer, apply).unwrap());
        engine.insert_with_operations(plan.edits, vec![(plan.target, plan.operation)], None).unwrap();
        settle(&mut engine);
        let document = engine.document().clone();
        assert!(document.scene().vector_layer(layer).is_none());
        let baked = native(engine.backend_mut(), &document);
        assert!(max_error(&baked, &exact) < 2. / 255., "{bake} keeps the masked picture: {}", max_error(&baked, &exact));
    }
}

struct Filtered { engine: Box<layer_engine::CanvasEngine<WgpuRasterizer>>, application: layer_core::authored::EffectHandle }
impl Filtered {
    fn new(doc: &layer_core::Document, layer: OccurrenceHandle, filter: &str) -> Self {
        use layer_core::{Attachment, Occurrence, OccurrenceContent, PortableId};
        let mut artwork = doc.artwork.clone();
        let application = artwork.effects.insert(PortableId::random(), Self::application(doc, filter)).unwrap();
        let mut effect = Occurrence::new(OccurrenceContent::Effect(application), "Filter");
        effect.attachment = Attachment::Effect;
        let effect = artwork.occurrences.insert(PortableId::random(), effect).unwrap();
        let entries = &mut artwork.stacks.get_mut(doc.scene().stack(layer).unwrap()).unwrap().entries;
        entries.insert(entries.iter().position(|entry| *entry == layer).unwrap(), effect);
        let mut engine = Box::new(engine_for(layer_core::Document::from_artwork(artwork).unwrap()));
        settle(&mut engine);
        Self { engine, application }
    }
    fn application(doc: &layer_core::Document, filter: &str) -> layer_core::EffectApplication {
        let instance = layer_core::EffectInstance::new(crate::tests::fixture(filter).program());
        layer_core::EffectApplication::new(instance.program, instance.values, doc.composition().size)
    }
    fn change_filter(&mut self, filter: &str) {
        let doc = self.engine.document();
        let change = layer_core::RecordChange::replace(&doc.artwork.effects, self.application, Some(Self::application(doc, filter))).unwrap();
        self.engine.apply_edit(layer_core::Edit::Effect(change)).unwrap();
        settle(&mut self.engine);
    }
    fn bake(&mut self, plan: layer_core::MergePlan) {
        let extent = plan.edits.iter().find_map(|edit| match edit {
            layer_core::Edit::Paint(change) => change.value.as_ref().map(|paint| paint.domain),
            _ => None,
        }).unwrap();
        let (edits, operations) = if let Some(capture) = plan.image_capture(extent, None) {
            let image = pollster::block_on(self.engine.backend().snapshot_gpu().image_capture(capture, Default::default())).unwrap();
            (plan.with_image(image.map(|(source, origin)| (layer_core::authored::Image::new(source), origin))).unwrap(), Vec::new())
        } else {
            (plan.edits, vec![(plan.target, plan.operation)])
        };
        self.engine.insert_with_operations(edits, operations, None).unwrap();
        settle(&mut self.engine);
    }
    fn activate(&mut self, occurrence: OccurrenceHandle) {
        let working = layer_core::WorkingState { occurrence: Some(occurrence), ..self.engine.document().working.clone() };
        self.engine.apply_edit(layer_core::Edit::Working(working)).unwrap();
    }
    fn exact(&mut self) -> Vec<[f32; 4]> {
        let doc = self.engine.document().clone();
        native(self.engine.backend_mut(), &doc)
    }
    fn saved_picture(&self) -> Vec<[f32; 4]> {
        let doc = self.engine.document();
        let checkpoint = layer_core::authored::CaptureCheckpoint { document: doc.artwork.id, owner: doc.owner, session_generation: 0, artwork_generation: 0, working_generation: 0, edit_checkpoint: 0 };
        let picture = self.engine.backend().snapshot_gpu().package_preview(&doc.artwork.capture(checkpoint).unwrap(), &std::sync::atomic::AtomicBool::new(false)).unwrap();
        picture.preview.pixels().as_chunks::<4>().0.iter().map(|pixel| pixel.map(|v| f32::from(v) / 255.)).collect()
    }
}

#[test]
fn filters_on_vector_layers_read_past_tile_borders_like_on_painted_ink() {
    let (editor, layer) = document([600; 2], vec![shape(1, [160., 180., 420., 330.], [0.1, 0.1, 0.4, 1.])]);
    let mut baked = engine_for(editor.document().clone());
    settle(&mut baked);
    let plan = baked.document().rasterize_plan(layer, false).unwrap();
    baked.insert_with_operations(plan.edits, vec![(plan.target, plan.operation)], None).unwrap();
    settle(&mut baked);
    let filters = ["swirl", "unsharp_mask", "bloom", "gaussian_blur"];
    let [mut vector, mut painted] = [editor.document(), baked.document()].map(|doc| Filtered::new(doc, layer, filters[0]));
    let mut errors = Vec::new();
    for filter in filters {
        for filtered in [&mut vector, &mut painted] { filtered.change_filter(filter); }
        errors.push((filter, "on screen", max_error(&display(vector.engine.backend()), &display(painted.engine.backend()))));
        errors.push((filter, "exact", max_error(&vector.exact(), &painted.exact())));
    }
    errors.push(("gaussian_blur", "saved picture", max_error(&vector.saved_picture(), &painted.saved_picture())));
    assert!(errors.iter().all(|(.., error)| *error < 2. / 255.), "{errors:?}");
}

#[test]
fn merging_a_filtered_layer_keeps_its_picture() {
    use layer_core::{Document, Edit, MergeKind, authored::{Artwork, ImageObject}};
    let filters = ["gaussian_blur", "swirl"];
    let filtered = |content: &dyn Fn(&Document) -> (OccurrenceHandle, Edit)| {
        let mut artwork = Artwork::new([600; 2]).unwrap();
        let (paint, _) = crate::test_support::add_paint(&mut artwork, "Paint", [600; 2]);
        let mut doc = Document::from_artwork(artwork).unwrap();
        let (layer, edit) = content(&doc);
        doc.apply(edit).unwrap();
        let group = crate::artwork_sample_tests::add_group(&mut doc, vec![layer, paint], 0);
        (Filtered::new(&doc, layer, filters[0]), layer, group)
    };
    let ink = |bottom| move |doc: &Document| {
        doc.create_vector_layer_edit("Ink", VectorObject::from_records(vec![shape(1, [160., 180., 420., bottom], [0.1, 0.1, 0.4, 1.])]), None, 0).unwrap()
    };
    let shapes = filtered(&ink(330.));
    let pictures = filtered(&|doc| {
        let mut picture = ImageObject::new(layer_core::color::source::rgba8_source([260, 150], |_, _| [26, 26, 102, 255]).into());
        picture.affine = Affine64([1., 0., 0., 1., 160., 180.]);
        doc.create_object_layer_edit("Placed", picture, None, 0).unwrap()
    });
    let mut painted = filtered(&ink(250.));
    let before = painted.0.exact();
    painted.0.bake(painted.0.engine.document().rasterize_plan(painted.1, false).unwrap());
    let mut errors = vec![("shape", filters[0], None, max_error(&painted.0.exact(), &before))];
    for (content, (mut filtered, layer, group)) in [("shape", shapes), ("placed picture", pictures), ("painted ink", painted)] {
        let merges = [(MergeKind::Down, layer), (MergeKind::Visible, layer), (MergeKind::Group, group)];
        for filter in filters {
            filtered.change_filter(filter);
            let before = filtered.exact();
            for &(kind, active) in if content == "shape" { &merges[..] } else { &merges[..1] } {
                filtered.activate(active);
                filtered.bake(filtered.engine.document().merge_plan(kind).unwrap());
                errors.push((content, filter, Some(kind), max_error(&filtered.exact(), &before)));
                filtered.engine.undo().unwrap();
                settle(&mut filtered.engine);
            }
        }
    }
    assert!(errors.iter().all(|(.., error)| *error < 2. / 255.), "{errors:?}");
}

fn crowded(extent: [u32; 2], count: u64) -> (layer_core::Editor, OccurrenceHandle) {
    let records: Vec<Record> = crate::vector::bench::scene_b(extent.map(f64::from), count).into_iter().map(Record::Path).collect();
    let mut artwork = layer_core::authored::Artwork::new(extent).unwrap();
    crate::test_support::add_paint(&mut artwork, "Base", extent);
    let mut editor = layer_core::Editor::new(layer_core::Document::from_artwork(artwork).unwrap());
    let (layer, edit) = editor.document().create_vector_layer_edit("Ink", VectorObject::from_records(records), None, 0).unwrap();
    editor.perform(edit).unwrap();
    let tones = VectorObject::from_records((0..12).map(|i| shape(i + 1, [300. * i as f64, 200., 300. * i as f64 + 220., 2900.], [0.2, 0.4, 0.9, 0.3])).collect());
    let (_, edit) = editor.document().create_vector_layer_edit("Tones", tones, None, 0).unwrap();
    editor.perform(edit).unwrap();
    (editor, layer)
}
fn report(name: &str, frames: &mut [(f64, f64)]) {
    let worst = frames.iter().copied().enumerate().max_by(|a, b| a.1.1.total_cmp(&b.1.1)).unwrap();
    let (mut cpu, mut wall): (Vec<f64>, Vec<f64>) = frames.iter().copied().unzip();
    eprintln!("{name}: {} frames, total wall {:.1} ms; cpu p50 {:.2} p95 {:.2} max {:.2} ms; wall p50 {:.2} p95 {:.2} max {:.2} ms (frame {})", frames.len(), wall.iter().sum::<f64>(),
        percentile(&mut cpu, 0.5), percentile(&mut cpu, 0.95), percentile(&mut cpu, 1.), percentile(&mut wall, 0.5), percentile(&mut wall, 0.95), percentile(&mut wall, 1.), worst.0);
}

#[test]
#[ignore = "crowded vector layer zoom benchmark"]
fn crowded_vector_layer_zoom_frames() {
    let extent = [4000u32, 3000u32];
    let (editor, layer) = crowded(extent, 50_000);
    let at = |zoom: f32| layer_render::ViewState { width_px: 1920, height_px: 1200, document_to_surface: [zoom, 0., 0., zoom, 960. - 2000. * zoom, 600. - 1500. * zoom] };
    let selected: Arc<std::collections::BTreeSet<ItemId>> = Arc::new(editor.document().scene().vector_layer(layer).unwrap().paths().step_by(10).map(|(_, path)| path.id).collect());
    for (from, to, selection) in [(0.4f32, 0.8f32, false), (0.2, 0.4, false), (0.4, 0.8, true), (0.8, 0.4, false), (0.8, 0.4, true), (0.4, 0.2, true)] {
        let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
        if selection { r.set_vector_selection(Some(&layer_core::authored::VectorItemSelection { layer, items: selected.clone() })); }
        let (_texture, target) = crate::create_target(r.device(), [1920, 1200], wgpu::TextureFormat::Rgba8UnormSrgb, "vector zoom presentation");
        let mut presenter = crate::present::ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb).unwrap();
        presenter.set_target_retention(crate::TargetRetention::Kept);
        submit_ready(&mut r, FramePacket { view: at(from), ..packet(editor.document().scene(), extent) });
        pollster::block_on(presenter.prepare(&r)).unwrap();
        presenter.present(&r, &target, at(from), [1.; 4]).unwrap();
        r.wait_idle().unwrap();
        let mut frames = Vec::new();
        let mut passes = Vec::new();
        for i in 0..=60 {
            let view = at(from * (to / from).powf(i as f32 / 60.));
            let (start, recorded) = (std::time::Instant::now(), r.metrics.command_passes);
            r.submit(FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) }).unwrap();
            pollster::block_on(presenter.prepare(&r)).unwrap();
            presenter.present(&r, &target, view, [1.; 4]).unwrap();
            let cpu = start.elapsed().as_secs_f64() * 1e3;
            r.wait_idle().unwrap();
            frames.push((cpu, start.elapsed().as_secs_f64() * 1e3));
            passes.push(r.metrics.command_passes - recorded);
        }
        eprintln!("  passes per frame: max {} at frame {:?}", passes.iter().max().unwrap(), passes.iter().position(|p| p == passes.iter().max().unwrap()));
        let start = std::time::Instant::now();
        let mut settling = 0;
        while r.next_frame()==layer_render::FrameDemand::Work && settling < 2000 {
            r.submit(FramePacket { view: at(to), composite_all: false, ..packet(editor.document().scene(), extent) }).unwrap();
            pollster::block_on(presenter.prepare(&r)).unwrap();
            presenter.present(&r, &target, at(to), [1.; 4]).unwrap();
            r.wait_idle().unwrap();
            settling += 1;
        }
        eprintln!("  frame walls {:?}", frames.iter().map(|f| f.1.round() as u64).collect::<Vec<_>>());
        report(&format!("zoom {from}->{to} over 50000 paths, {} selected", if selection { selected.len() } else { 0 }), &mut frames);
        eprintln!("  settled after {settling} more frames, {:.1} ms", start.elapsed().as_secs_f64() * 1e3);
    }
}

#[test]
#[ignore = "crowded vector layer high-zoom pan and zoom benchmark"]
fn crowded_vector_layer_high_zoom_frames() {
    let extent = [4000u32, 3000u32];
    let (editor, _) = crowded(extent, 50_000);
    let at = |zoom: f32, cx: f32, cy: f32| layer_render::ViewState {
        width_px: 1920,
        height_px: 1200,
        document_to_surface: [zoom, 0., 0., zoom, 960. - cx * zoom, 600. - cy * zoom],
    };
    for (label, from, to, pan_from, pan_to) in [
        ("zoom 1.0->4.0", 1.0f32, 4.0f32, [2000., 1500.], [2000., 1500.]),
        ("zoom 4.0->16.0", 4.0, 16.0, [2000., 1500.], [2000., 1500.]),
        ("pan at 4.0", 4.0, 4.0, [1700., 1500.], [2300., 1500.]),
        ("pan at 16.0", 16.0, 16.0, [1900., 1500.], [2100., 1500.]),
    ] {
        let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
        let (_texture, target) = crate::create_target(r.device(), [1920, 1200], wgpu::TextureFormat::Rgba8UnormSrgb, "high zoom presentation");
        let mut presenter = crate::present::ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb).unwrap();
        presenter.set_target_retention(crate::TargetRetention::Kept);
        let start_view = at(from, pan_from[0], pan_from[1]);
        submit_ready(&mut r, FramePacket { view: start_view, ..packet(editor.document().scene(), extent) });
        pollster::block_on(presenter.prepare(&r)).unwrap();
        presenter.present(&r, &target, start_view, [1.; 4]).unwrap();
        r.wait_idle().unwrap();
        let mut frames = Vec::new();
        for i in 0..=60 {
            let t = i as f32 / 60.;
            let zoom = from * (to / from).powf(t);
            let cx = pan_from[0] + (pan_to[0] - pan_from[0]) * t;
            let cy = pan_from[1] + (pan_to[1] - pan_from[1]) * t;
            let view = at(zoom, cx, cy);
            let start = std::time::Instant::now();
            r.submit(FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) }).unwrap();
            pollster::block_on(presenter.prepare(&r)).unwrap();
            presenter.present(&r, &target, view, [1.; 4]).unwrap();
            let cpu = start.elapsed().as_secs_f64() * 1e3;
            r.wait_idle().unwrap();
            frames.push((cpu, start.elapsed().as_secs_f64() * 1e3));
        }
        let end_view = at(to, pan_to[0], pan_to[1]);
        let start = std::time::Instant::now();
        let mut settling = 0;
        while r.next_frame() == layer_render::FrameDemand::Work && settling < 2000 {
            r.submit(FramePacket { view: end_view, composite_all: false, ..packet(editor.document().scene(), extent) }).unwrap();
            pollster::block_on(presenter.prepare(&r)).unwrap();
            presenter.present(&r, &target, end_view, [1.; 4]).unwrap();
            r.wait_idle().unwrap();
            settling += 1;
        }
        report(&format!("{label} over 50000 paths (level {})", r.scale_display.as_ref().unwrap().plan.level), &mut frames);
        eprintln!("  settled after {settling} more frames, {:.1} ms", start.elapsed().as_secs_f64() * 1e3);
    }
}

#[test]
fn a_navigator_finer_than_the_display_derives_its_paths_in_frames_that_compose_nothing_else() {
    let extent = [4096u32, 4096u32];
    let (editor, _) = crowded(extent, 3000);
    let view = layer_render::ViewState { width_px: 128, height_px: 128, document_to_surface: [1. / 32., 0., 0., 1. / 32., 0., 0.] };
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
    assert!(r.navigator.view().is_some() && !r.navigator.pending(), "the Navigator must present the paths it derives");
}

#[test]
fn filling_outside_paths_classifies_captured_pages_in_batches() {
    let extent = [4096u32, 4096u32];
    let (editor, layer) = crowded(extent, 3000);
    let view = layer_render::ViewState { width_px: 128, height_px: 128, document_to_surface: [1. / 32., 0., 0., 1. / 32., 0., 0.] };
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
    let request = layer_render::RegionRequest { trail: None, fill_areas: None, colour_mode: Default::default(), fill: None, reference_count: None, paper: None,
        enclosure: None, contiguous: true, selection: None, request_id: 7,
        source: layer_render::RegionSource::Scene { snapshot: editor.document().snapshot(), scope: layer_core::authored::SceneScope::RawObjects(layer) },
        position: [extent[0] - 2, extent[1] - 2], tolerance: 0.1, refinement: Default::default(), limit: None,
    };
    let passes = r.metrics.command_passes;
    let result = crate::test_support::receive_request(&mut r, request);
    let pages = page_coordinates(PixelRect::full(extent)).count() as u64;
    let recorded = r.metrics.command_passes - passes;
    assert!(recorded <= pages + pages / 4, "classifying {pages} captured pages records {recorded} passes");
    assert_eq!(result.pixels.extent(), extent);
}

fn hatching(extent: [f64; 2], count: u64) -> Vec<Record> {
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = || { state ^= state << 13; state ^= state >> 7; state ^= state << 17; (state >> 11) as f64 / (1u64 << 53) as f64 };
    (0..count).map(|i| {
        let start = [next() * extent[0], next() * extent[1]];
        let (angle, length, bend) = (0.4 + 0.5 * next(), 40. + 180. * next(), 40. * next() - 20.);
        let anchors: Vec<Anchor> = (0..4).map(|k| { let t = f64::from(k) / 3.; Anchor::corner([start[0] + angle.cos() * length * t - angle.sin() * bend * t * (1. - t) * 4., start[1] + angle.sin() * length * t + angle.cos() * bend * t * (1. - t) * 4.]) }).collect();
        let mut stroke = Stroke::new(paint([next() as f32 * 0.3, next() as f32 * 0.3, next() as f32 * 0.3, 1.]), 2. + 4. * next());
        (stroke.cap, stroke.join) = (Cap::Round, Join::Round);
        stroke.profile = Some(Arc::new(WidthProfile::new(vec![WidthKnot::new(0, 0., 0.1, 0.1), WidthKnot::new(1, 0.5, 1., 1.), WidthKnot::new(2, 1., 0.05, 0.05)]).unwrap()));
        Record::Path(PathItem::new(ItemId(i + 1), Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, false)]).unwrap()), Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)]))))
    }).collect()
}
#[cfg(target_os = "linux")]
fn thread_cpu_ms(clock: libc::clockid_t) -> f64 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    assert_eq!(unsafe { libc::clock_gettime(clock, &mut time) }, 0);
    time.tv_sec as f64 * 1e3 + time.tv_nsec as f64 * 1e-6
}

/// `records` on "Ink" under translucent "Tones" columns, and Ink's paths
/// nearest the center first.
fn hatched(extent: [u32; 2], records: Vec<Record>) -> (layer_core::Editor, OccurrenceHandle, Vec<ItemId>) {
    let (mut editor, layer) = document(extent, records);
    let tones = VectorObject::from_records((0..12u64).map(|i| {
        let x = f64::from(extent[0]) * i as f64 / 12.;
        shape(i + 1, [x, 0., x + f64::from(extent[0]) / 20., f64::from(extent[1])], [0.2, 0.4, 0.9, 0.25])
    }).collect());
    let (_, edit) = editor.document().create_vector_layer_edit("Tones", tones, None, 0).unwrap();
    editor.perform(edit).unwrap();
    let center = extent.map(|v| f64::from(v) * 0.5);
    let mut nearest: Vec<(f64, ItemId)> = editor.document().scene().vector_layer(layer).unwrap().paths()
        .map(|(_, p)| { let b = p.bounds(); ((b[0] + b[2] - 2. * center[0]).hypot(b[1] + b[3] - 2. * center[1]), p.id) }).collect();
    nearest.sort_by(|x, y| x.0.total_cmp(&y.0));
    (editor, layer, nearest.into_iter().map(|(_, id)| id).collect())
}
fn centered(extent: [u32; 2], size: [u32; 2], zoom: f32) -> layer_render::ViewState {
    layer_render::ViewState { width_px: size[0], height_px: size[1],
        document_to_surface: [zoom, 0., 0., zoom, (size[0] as f32 - extent[0] as f32 * zoom) / 2., (size[1] as f32 - extent[1] as f32 * zoom) / 2.] }
}

#[test]
fn width_previews_on_a_display_level_that_keeps_one_layer_image_show_the_paths_and_compose_no_pages() {
    let extent = [9504u32, 6336u32];
    let mut records: Vec<Record> = (0..60u64).map(|i| stroke(9000 + i, &[[4200. + (i % 10) as f64 * 110., 2700. + (i / 10) as f64 * 160.], [4300. + (i % 10) as f64 * 100., 2850. + (i / 10) as f64 * 150.]], 6., [0.8, 0.3, 0.1, 0.9])).collect();
    records.extend(hatching(extent.map(f64::from), 2000));
    let (editor, layer, _) = hatched(extent, records);
    let view = centered(extent, [2880, 1800], 0.3);
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    let frame = FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) };
    for frame in [FramePacket { view: centered(extent, [2880, 1800], 0.2), ..frame }, frame] {
        r.submit(frame).unwrap();
        for frames in 0.. {
            r.wait_idle().unwrap();
            if r.next_frame()!=layer_render::FrameDemand::Work { break; }
            assert!(frames < 1000, "the display settles at a new level");
            r.submit(frame).unwrap();
        }
    }
    let items: Arc<std::collections::BTreeSet<ItemId>> = Arc::new((9000..9060).map(ItemId).collect());
    r.set_vector_selection(Some(&layer_core::authored::VectorItemSelection { layer, items: items.clone() }));
    r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: translation([0., 0.]) }));
    submit_ready(&mut r, frame);
    let object = editor.document().scene().vector_layer(layer).unwrap().clone();
    for width in [12., 3.] {
        let paths = widened(object.selected(&items), width);
        r.set_vector_motion_paths(Some(paths.clone()));
        r.submit(frame).unwrap();
        r.wait_idle().unwrap();
        assert!(r.metrics.frame_composited_pages.is_empty(), "a {width} px width preview recomposites no layer pages: {}", r.metrics.frame_composited_pages.len());
        assert!(r.display_motion().is_some(), "the presenter draws the {width} px preview");
        submit_ready(&mut r, frame);
        let edited = object.with_paths(object.selected_paths(&items).into_iter().map(|(position, _)| position).zip(paths.iter().cloned())).unwrap();
        let mut applied = layer_core::Editor::new(editor.document().clone());
        applied.perform(applied.document().vector_object_edit(layer, edited).unwrap()).unwrap();
        let mut fresh = WgpuRasterizer::new_native_headless(applied.document().composition().color).unwrap();
        submit_ready(&mut fresh, FramePacket { view, ..packet(applied.document().scene(), extent) });
        let (shown, expected) = (presented(&r, view), presented(&fresh, view));
        let differing = shown.as_chunks::<4>().0.iter().zip(expected.as_chunks::<4>().0.iter()).filter(|(a, b)| a.iter().zip(b.iter()).any(|(x, y)| x.abs_diff(*y) > 8)).count();
        assert!(differing <= 64, "the {width} px preview shows what applying it draws, but for {differing} pixels");
    }
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "crowded vector layer width scrub benchmark"]
fn crowded_vector_layer_width_scrub_frames() {
    let extent = [9504u32, 6336u32];
    let (editor, layer, nearest) = hatched(extent, hatching(extent.map(f64::from), 50_000));
    let view = centered(extent, [2880, 1800], (2880. / extent[0] as f32).min(1800. / extent[1] as f32));
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    let frame = || FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) };
    submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
    let (_texture, target) = crate::create_target(r.device(), [view.width_px, view.height_px], wgpu::TextureFormat::Rgba8UnormSrgb, "width scrub presentation");
    let mut presenter = crate::present::ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb).unwrap();
    presenter.set_target_retention(crate::TargetRetention::Kept);
    let object = editor.document().scene().vector_layer(layer).unwrap().clone();
    for count in [100usize, 5000] {
        let selected: std::collections::BTreeSet<ItemId> = nearest.iter().take(count).copied().collect();
        let items = Arc::new(selected.clone());
        r.set_vector_selection(Some(&layer_core::authored::VectorItemSelection { layer, items: items.clone() }));
        r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: translation([0., 0.]) }));
        submit_ready(&mut r, frame());
        pollster::block_on(presenter.prepare(&r)).unwrap();
        presenter.present(&r, &target, view, [1.; 4]).unwrap();
        r.wait_idle().unwrap();
        let paths = object.selected(&selected);
        let (mut canvas, mut process, mut frames, mut pages) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for i in 0..120 {
            let widened = widened(paths.clone(), 4. + 3. * (i as f64 * 0.05).sin());
            let (thread, all, start) = (thread_cpu_ms(libc::CLOCK_THREAD_CPUTIME_ID), thread_cpu_ms(libc::CLOCK_PROCESS_CPUTIME_ID), std::time::Instant::now());
            r.set_vector_motion_paths(Some(widened));
            r.submit(frame()).unwrap();
            pages.push(r.metrics.frame_composited_pages.len() as f64);
            pollster::block_on(presenter.prepare(&r)).unwrap();
            presenter.present(&r, &target, view, [1.; 4]).unwrap();
            let cpu = start.elapsed().as_secs_f64() * 1e3;
            canvas.push(thread_cpu_ms(libc::CLOCK_THREAD_CPUTIME_ID) - thread);
            process.push(thread_cpu_ms(libc::CLOCK_PROCESS_CPUTIME_ID) - all);
            r.wait_idle().unwrap();
            frames.push((cpu, start.elapsed().as_secs_f64() * 1e3));
        }
        report(&format!("width scrub {count} of 50000 on 61 MP"), &mut frames);
        eprintln!("  canvas thread cpu p50 {:.2} p95 {:.2} max {:.2} ms; process cpu p50 {:.2} p95 {:.2} max {:.2} ms; composited pages p50 {} max {}",
            percentile(&mut canvas, 0.5), percentile(&mut canvas, 0.95), percentile(&mut canvas, 1.), percentile(&mut process, 0.5), percentile(&mut process, 0.95), percentile(&mut process, 1.),
            percentile(&mut pages, 0.5), percentile(&mut pages, 1.));
        r.set_vector_motion_paths(None);
        r.set_vector_motion(None);
        r.set_vector_selection(None);
        submit_ready(&mut r, frame());
    }
}

#[test]
#[ignore = "crowded vector layer drag start benchmark"]
fn crowded_vector_layer_press_frames() {
    let extent = [9504u32, 6336u32];
    let (editor, layer) = crowded(extent, 10_000);
    let view = layer_render::ViewState { width_px: 2880, height_px: 1800, document_to_surface: [0.2, 0., 0., 0.2, 490., 266.] };
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
    let (_texture, target) = crate::create_target(r.device(), [view.width_px, view.height_px], wgpu::TextureFormat::Rgba8UnormSrgb, "press presentation");
    let mut presenter = crate::present::ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb).unwrap();
    presenter.set_target_retention(crate::TargetRetention::Kept);
    let ids: Vec<ItemId> = editor.document().scene().vector_layer(layer).unwrap().paths().map(|(_, path)| path.id).collect();
    for (press, id) in ids.iter().step_by(997).take(4).enumerate() {
        let items = Arc::new(std::collections::BTreeSet::from([*id]));
        let start = std::time::Instant::now();
        r.set_vector_selection(Some(&layer_core::authored::VectorItemSelection { layer, items: items.clone() }));
        r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: translation([4., 3.]) }));
        r.submit(FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) }).unwrap();
        pollster::block_on(presenter.prepare(&r)).unwrap();
        presenter.present(&r, &target, view, [1.; 4]).unwrap();
        let cpu = start.elapsed().as_secs_f64() * 1e3;
        r.wait_idle().unwrap();
        eprintln!("press {press}: first frame cpu {cpu:.2} wall {:.2} ms", start.elapsed().as_secs_f64() * 1e3);
        submit_ready(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
        r.set_vector_motion(None);
        r.set_vector_selection(None);
        submit_ready(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
    }
}

#[test]
#[ignore = "crowded vector layer fill benchmark"]
fn crowded_vector_layer_fill_outside_frames() {
    for (extent, count, zoom) in [([4248u32, 2832u32], 10_000u64, 0.344f32), ([9504, 6336], 10_000, 0.2)] {
        let (editor, layer) = crowded(extent, count);
        let view = layer_render::ViewState { width_px: 1920, height_px: 1200, document_to_surface: [zoom, 0., 0., zoom, 0., 0.] };
        let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
        submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
        let request = layer_render::RegionRequest { trail: None, fill_areas: None, colour_mode: Default::default(), fill: None, reference_count: None, paper: None,
            enclosure: None, contiguous: true, selection: None, request_id: 1,
            source: layer_render::RegionSource::Scene { snapshot: editor.document().snapshot(), scope: layer_core::authored::SceneScope::RawObjects(layer) },
            position: [extent[0] - 2, extent[1] - 2], tolerance: 0.1, refinement: Default::default(), limit: None,
        };
        let (start, passes) = (std::time::Instant::now(), r.metrics.command_passes);
        assert!(r.request_region(request.into()).unwrap());
        let requested = start.elapsed().as_secs_f64() * 1e3;
        let passes = r.metrics.command_passes - passes;
        let mut frames = Vec::new();
        let result = loop {
            let frame = std::time::Instant::now();
            r.submit(FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) }).unwrap();
            let polled = r.take_region();
            frames.push((frame.elapsed().as_secs_f64() * 1e3, frame.elapsed().as_secs_f64() * 1e3));
            if let Some(result) = polled { break crate::test_support::mask_result(result.unwrap()); }
            assert!(start.elapsed() < std::time::Duration::from_secs(60), "the region must finish");
        };
        let total = start.elapsed().as_secs_f64() * 1e3;
        eprintln!("fill outside {count} paths over {extent:?}: request {requested:.1} ms recording {passes} passes, result after {total:.1} ms and {} frames, {} pixels wide", frames.len(), result.pixels.extent()[0]);
        report("  frames until the result", &mut frames);
    }
}

#[test]
#[ignore = "crowded vector layer bake benchmark"]
fn crowded_vector_layer_bake_frames() {
    for ((extent, count, zoom), merge) in [([4000u32, 3000u32], 50_000u64, 0.4f32), ([9504, 6336], 10_000, 0.2)].into_iter().flat_map(|size| [(size, false), (size, true)]) {
        let view = layer_render::ViewState { width_px: 1920, height_px: 1200, document_to_surface: [zoom, 0., 0., zoom, 0., 0.] };
        let (editor, layer) = crowded(extent, count);
        let r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
        let mut engine = layer_engine::CanvasEngine::new(r, editor.document().clone(), layer_engine::input_queue(16).1, view, layer_engine::ViewTransform::IDENTITY).unwrap();
        settle(&mut engine);
        let plan = if merge {
            let mut working = engine.document().working.clone();
            working.occurrence = Some(layer);
            engine.apply_edit(layer_core::Edit::Working(working)).unwrap();
            settle(&mut engine);
            engine.document().merge_plan(layer_core::MergeKind::Down).unwrap()
        } else { engine.document().rasterize_plan(layer, false).unwrap() };
        let mut frames = Vec::new();
        let start = std::time::Instant::now();
        engine.insert_with_operations(plan.edits, vec![(plan.target, plan.operation)], None).unwrap();
        let mut work = Vec::new();
        loop {
            let frame = std::time::Instant::now();
            let (passes, submissions) = (engine.backend().metrics.command_passes, engine.backend().metrics.submissions);
            engine.render_frame().unwrap();
            let cpu = frame.elapsed().as_secs_f64() * 1e3;
            engine.backend_mut().wait_idle().unwrap();
            frames.push((cpu, frame.elapsed().as_secs_f64() * 1e3));
            work.push((engine.backend().metrics.command_passes - passes, engine.backend().metrics.submissions - submissions));
            if !engine.has_pending_document_edits() && engine.backend().next_frame()!=layer_render::FrameDemand::Work { break; }
            assert!(start.elapsed() < std::time::Duration::from_secs(60), "the bake must finish");
        }
        let total = start.elapsed().as_secs_f64() * 1e3;
        eprintln!("  frame walls {:?}", frames.iter().map(|f| f.1.round() as u64).collect::<Vec<_>>());
        eprintln!("  passes and submissions per frame {work:?}");
        report(&format!("{} of {count} paths over {extent:?}", if merge { "Merge Down onto paint" } else { "Rasterize Layer" }), &mut frames);
        eprintln!("  complete after {total:.1} ms");
    }
}

#[test]
fn vector_reference_line_middle_tracks_pressure_stroke_centrelines() {
    use layer_core::{CoverageSnapshot, FillEdges, FillLine, Point, RasterOperation, RasterOperationKind, Selection};
    use layer_render::{RegionEdges, RegionRefinement, RegionRequest, RegionSource};
    let extent = [336, 336];
    let mut maximum = 0_f64;
    let mut failures = Vec::new();
    for (i, width) in [2., 4., 6., 8., 10., 12.].into_iter().enumerate() {
        let angle: f64 = [0., 17., -31.][i % 3];
        let (sin, cos) = angle.to_radians().sin_cos();
        let center = [168., 168.];
        let corners = [[-70., -70.], [70., -70.], [70., 70.], [-70., 70.]].map(|p| Anchor::corner([center[0] + cos * p[0] - sin * p[1], center[1] + sin * p[0] + cos * p[1]]).point());
        let profile = Arc::new(WidthProfile::new((0..4).flat_map(|segment| [WidthKnot::new(segment, 0., 2. / width, 2. / width),
            WidthKnot::new(segment, 0.5, 1., 1.), WidthKnot::new(segment, 1., 2. / width, 2. / width)]).collect()).unwrap());
        let mut line = Stroke::new(paint([0., 0., 0., 1.]), width);
        line.cap = Cap::Round; line.join = Join::Round; line.profile = Some(profile.clone());
        let path = PathItem::new(ItemId(1), Arc::new(PathGeometry::new(vec![Subpath::new(&corners.map(Anchor::corner), true)]).unwrap()),
            Arc::new(Style::new(vec![PaintEntry::Stroke(line)])));
        let mut artwork = layer_core::authored::Artwork::new(extent).unwrap();
        let (destination_layer, destination) = crate::test_support::add_paint(&mut artwork, "Raster flats", extent);
        let mut editor = layer_core::Editor::new(layer_core::Document::from_artwork(artwork).unwrap());
        let (reference, edit) = editor.document().create_vector_layer_edit("Vector reference", VectorObject::from_records(vec![Record::Path(path)]), None, 0).unwrap();
        editor.perform(edit).unwrap();
        let order = editor.document().scene().order();
        assert!(order.iter().position(|id| *id == reference).unwrap() < order.iter().position(|id| *id == destination_layer).unwrap());
        let mut engine = engine_for(editor.document().clone());
        crate::test_support::flush_engine(&mut engine);
        let snapshot = engine.document().snapshot();
        let source = RegionSource::reference(snapshot.clone(), reference).unwrap();
        let RegionSource::Scene { snapshot: line_snapshot, scope } = source.clone() else { unreachable!() };
        let position = [center[0] as u32, center[1] as u32];
        let result = crate::test_support::receive_request(engine.backend_mut(), layer_render::RegionTask::Fill {request:RegionRequest { trail: None,
            request_id: width as u64, source, position, contiguous: true, tolerance: 0.1,
            refinement: RegionRefinement { close_gaps: false, edges: RegionEdges::LineMiddle, smooth_edges: true },
            limit: None, enclosure: None, selection: None, fill: Some(layer_render::RegionFillQuery { reach: Some(0), ..Default::default() }), reference_count: Some(1),
            paper: None, fill_areas: None, colour_mode: Default::default(),
        },target:destination,position:Point{x:position[0] as f32,y:position[1] as f32}});
        let mut coverage = CoverageSnapshot::reveal_all(engine.allocate_coverage_handle(), extent, [0; 2]);
        coverage.selection = Some(Selection::pixels(result.pixels.clone()));
        engine.append_raster_operation(destination, RasterOperation {
            placement: result.placement, coverage, kind: RasterOperationKind::Fill {
                color: [0.1, 0.7, 0.2, 1.], texture: Default::default(), alpha_locked: false,
                edges: Some(Box::new(FillEdges { translucent_seed: result.translucent_seed, snapshot, position: Point { x: center[0] as f32, y: center[1] as f32 }, tolerance: 0.1,
                    colour_on_solid: result.colour_on_solid, lines: vec![FillLine { snapshot: line_snapshot, scope, fill_above: false }] })),
                underfill: result.underfill.map(Selection::pixels),
            },
        }).unwrap();
        crate::test_support::flush_engine(&mut engine);
        let pixels = engine.backend().snapshot_gpu().capture_scene(engine.document().snapshot(), layer_core::SceneScope::Raw(destination), Default::default()).unwrap()
            .read_region([0, 0, extent[0], extent[1]]).unwrap();
        let alpha = |p: [f64; 2]| {
            let [x, y] = p.map(|v| v - 0.5);
            let [ix, iy] = [x.floor() as usize, y.floor() as usize];
            let [fx, fy] = [x.fract(), y.fract()];
            let at = |x: usize, y: usize| f64::from(pixels[y * extent[0] as usize + x][3]);
            (at(ix, iy) * (1. - fx) + at(ix + 1, iy) * fx) * (1. - fy)
                + (at(ix, iy + 1) * (1. - fx) + at(ix + 1, iy + 1) * fx) * fy
        };
        for side in 0..4 {
            let (a, b) = (corners[side], corners[(side + 1) % 4]);
            let d = [b[0] - a[0], b[1] - a[1]];
            let length = d[0].hypot(d[1]);
            let point = [(a[0] + b[0]) * 0.5 + d[1] / length * 6., (a[1] + b[1]) * 0.5 - d[0] / length * 6.];
            let outside = alpha(point);
            assert!(outside < 0.1, "closed reference leaked for width{width} angle{angle} side{side}: alpha{outside}");
        }
        let mut errors = Vec::new();
        let mut missing = 0;
        for side in 0..4 {
            let (a, b) = (corners[side], corners[(side + 1) % 4]);
            let d = [b[0] - a[0], b[1] - a[1]];
            let length = d[0].hypot(d[1]);
            let normal = [-d[1] / length, d[0] / length];
            for sample in 0..25 {
                let t = 0.2 + f64::from(sample) * 0.025;
                let point = [a[0] + d[0] * t, a[1] + d[1] * t];
                let along = |s: f64| alpha([point[0] + normal[0] * s, point[1] + normal[1] * s]);
                let reach = width * 0.5 + 4.;
                let count = (reach * 8.).ceil() as usize;
                let mut brackets = Vec::new();
                for step in 0..count {
                    let low = -reach + 2. * reach * step as f64 / count as f64;
                    let high = -reach + 2. * reach * (step + 1) as f64 / count as f64;
                    if along(low) < 0.5 && along(high) >= 0.5 { brackets.push((low, high)); }
                }
                let crossing = if brackets.len() == 1 && along(-reach) < 0.1 && along(reach) > 0.9 {
                    let (mut low, mut high) = brackets[0];
                    for _ in 0..40 { let middle = (low + high) * 0.5; if along(middle) >= 0.5 { high = middle; } else { low = middle; } }
                    Some((low + high) * 0.5)
                } else { None };
                let (mut low, mut high) = (0., 1.);
                for _ in 0..40 { let middle = (low + high) * 0.5; if middle * middle * (3. - 2. * middle) < t { low = middle; } else { high = middle; } }
                let parameter = (low + high) * 0.5;
                let actual_width = width * profile.at(side as u32, parameter)[0];
                let limit = (actual_width / 8.).max(0.25);
                if let Some(crossing) = crossing { errors.push(crossing.abs()); maximum = maximum.max(crossing.abs()); } else { missing += 1; }
                if crossing.is_none_or(|crossing| crossing.abs() > limit) && failures.len() < 16 {
                    failures.push(format!("peak_width={width} angle_degrees={angle} side={side} t={t} parameter={parameter} width={actual_width} limit={limit} centreline={point:?} normal={normal:?} crossing_offset={crossing:?} error={:?} crossings={} outside_alpha={} inside_alpha={}", crossing.map(f64::abs), brackets.len(), along(-reach), along(reach)));
                }
            }
        }
        errors.sort_by(f64::total_cmp);
        eprintln!("vector_reference_line_middle_summary peak_width={width} angle_degrees={angle} samples={} missing={missing} maximum={:?} p95={:?}", errors.len(), errors.last(), errors.get((errors.len()*95).div_ceil(100).saturating_sub(1)));
    }
    assert!(failures.is_empty(), "vector reference centreline maximum {maximum} exceeds the local width gate or has missing crossings: {failures:#?}");
}

#[test]
fn paths_derived_off_the_canvas_thread_wake_the_held_bake_after_their_last_chunk() {
    let Record::Path(path) = stroke(1, &[[4., 4.], [60., 60.]], 4., [1.; 4]) else { unreachable!() };
    let (woken, wake) = std::sync::mpsc::channel();
    let results = derive_off_thread((0..600).map(|slot| (slot, 0, ItemSource::Path(path.clone()))).collect(), level_frame([0.; 2], Affine64::default(), 0, [64; 2]), Some(Arc::new(move || { let _ = woken.send(()); })));
    wake.recv_timeout(std::time::Duration::from_secs(30)).expect("the derivation wakes the frame it holds");
    assert_eq!(results.try_iter().map(|baked| baked.len()).sum::<usize>(), 600, "every derived path is delivered before the wake");
    assert!(matches!(results.try_recv(), Err(std::sync::mpsc::TryRecvError::Disconnected)), "the woken frame sees the derivation finished");
}

#[test]
fn canvas_pixels_become_flat_squares_when_enlarged_with_or_without_vector_layers() {
    let extent = [64u32, 64u32];
    let dark = |x: u32, y: u32| (x + y).is_multiple_of(2);
    for vectors in [false, true] {
        let mut artwork = layer_core::authored::Artwork::new(extent).unwrap();
        let (layer, _) = crate::test_support::add_paint(&mut artwork, "Paint", extent);
        let layer_core::authored::OccurrenceContent::Paint(paint) = artwork.occurrences.get(layer).unwrap().content else { unreachable!() };
        let source = layer_core::color::source::rgba8_source(extent, |x, y| if dark(x, y) { [0, 0, 0, 255] } else { [255; 4] });
        artwork.paint.get_mut(paint).unwrap().base = Some(layer_core::authored::PaintBase::new(source.into()));
        let mut editor = layer_core::Editor::new(layer_core::Document::from_artwork(artwork).unwrap());
        if vectors {
            let line = VectorObject::from_records(vec![stroke(1, &[[1., 1.], [4., 1.]], 1., [1., 0., 0., 1.])]);
            let (_, edit) = editor.document().create_vector_layer_edit("Ink", line, None, 0).unwrap();
            editor.perform(edit).unwrap();
        }
        let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
        let (texture, target) = create_color_target(&r.device, [256, 256], "enlarged pixels");
        let mut presenter = crate::test_support::float_presenter(&r);
        presenter.set_target_retention(crate::TargetRetention::Kept);
        let mut mixed = |zoom: f32| {
            let view = layer_render::ViewState { width_px: 256, height_px: 256, document_to_surface: [zoom, 0., 0., zoom, 128. - 32. * zoom, 128. - 32. * zoom] };
            submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
            pollster::block_on(presenter.prepare(&r)).unwrap();
            presenter.present(&r, &target, view, [1.; 4]).unwrap();
            r.wait_idle().unwrap();
            let shown = float_pixels(&r, &texture);
            shown.iter().filter(|pixel| (0.02..0.98).contains(&pixel[0])).count() as f32 / shown.len() as f32
        };
        assert!(mixed(4.) > 0.6, "vectors {vectors}: 400% stays smooth");
        for zoom in [16., 32., 128.] {
            let share = mixed(zoom);
            assert!(share < 5. / zoom, "vectors {vectors}: {share} of the view is blended at {zoom}x");
        }
    }
}

#[test]
fn a_close_zoom_composes_only_the_visible_area_of_a_large_canvas() {
    let extent = [4000u32, 3000u32];
    let records = vec![
        shape(1, [0., 0., 4000., 3000.], [0.9, 0.85, 0.8, 1.]),
        stroke(2, &[[0., 0.], [2000., 1500.], [4000., 3000.]], 8., [0.1, 0.1, 0.1, 1.]),
        stroke(3, &[[0., 3000.], [2000., 1500.], [4000., 0.]], 6., [0.8, 0.1, 0.2, 1.]),
    ];
    let (editor, _) = document(extent, records);
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    let zoom = 16.0f32;
    let view_at = |cx: f32, cy: f32| layer_render::ViewState {
        width_px: 1024,
        height_px: 768,
        document_to_surface: [zoom, 0., 0., zoom, 512. - cx * zoom, 384. - cy * zoom],
    };
    submit_ready(&mut r, FramePacket { view: view_at(2000., 1500.), ..packet(editor.document().scene(), extent) });
    let cache = r.scale_display.as_ref().unwrap();
    assert_eq!(cache.plan.level, 0);
    assert!(cache.plan.size[0] <= 768 && cache.plan.size[1] <= 768, "1600% window {:?} must stay bounded to visible area", cache.plan.size);

    let panned = view_at(3000., 2250.);
    submit_ready(&mut r, FramePacket { view: panned, composite_all: false, ..packet(editor.document().scene(), extent) });
    let mut fresh = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready(&mut fresh, FramePacket { view: panned, ..packet(editor.document().scene(), extent) });
    assert_eq!(r.scale_display.as_ref().unwrap().plan, fresh.scale_display.as_ref().unwrap().plan);
    assert!(max_error(&display(&r), &display(&fresh)) < HALF_FLOAT_ROUNDING);
}

#[test]
fn moving_a_path_in_a_close_view_settles_to_the_exact_render() {
    let extent = [2048u32, 1536u32];
    let (mut editor, layer) = document(extent, vec![
        stroke(1, &[[880., 680.], [1120., 840.]], 4., [0.1, 0.2, 0.8, 1.]),
        shape(2, [920., 700., 1060., 820.], [0.9, 0.4, 0.1, 0.9]),
    ]);
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    let close = layer_render::ViewState { width_px: 1280, height_px: 960, document_to_surface: [4., 0., 0., 4., 640. - 1000. * 4., 480. - 760. * 4.] };
    submit_ready(&mut r, FramePacket { view: close, ..packet(editor.document().scene(), extent) });

    let items: Arc<std::collections::BTreeSet<ItemId>> = Arc::new(std::collections::BTreeSet::from([ItemId(1)]));
    let offset = [12., -8.];
    r.set_vector_selection(Some(&layer_core::authored::VectorItemSelection { layer, items: items.clone() }));
    r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: translation(offset) }));
    submit_ready(&mut r, FramePacket { view: close, composite_all: false, ..packet(editor.document().scene(), extent) });

    let object = editor.document().scene().vector_layer(layer).unwrap();
    let moved = object.transform_items(&items, translation(offset), false).unwrap();
    editor.perform(editor.document().vector_object_edit(layer, moved).unwrap()).unwrap();
    r.set_vector_motion(None);
    r.set_vector_selection(None);
    submit_ready(&mut r, FramePacket { view: close, composite_all: true, ..packet(editor.document().scene(), extent) });
    let mut fresh = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready(&mut fresh, FramePacket { view: close, ..packet(editor.document().scene(), extent) });
    assert!(max_error(&display(&r), &display(&fresh)) < HALF_FLOAT_ROUNDING);
}

fn stacked_shapes_fixture(upper_blend: Option<layer_core::LayerBlend>) -> (layer_core::Editor, OccurrenceHandle, Arc<std::collections::BTreeSet<ItemId>>) {
    let extent = [600u32, 450u32];
    let records = vec![
        shape(1, [220., 160., 340., 280.], [0.1, 0.4, 0.95, 1.]),
        shape(2, [140., 100., 420., 340.], [0.95, 0.2, 0.15, 1.]),
        shape(3, [80., 60., 500., 390.], [0.15, 0.75, 0.25, 1.]),
    ];
    let (mut editor, layer) = document(extent, records);
    if let Some(blend) = upper_blend {
        let cover = VectorObject::from_records(vec![shape(10, [100., 80., 480., 360.], [0.85, 0.75, 0.55, 0.6])]);
        let (upper, edit) = editor.document().create_vector_layer_edit("Upper", cover, None, 0).unwrap();
        editor.perform(edit).unwrap();
        let mut occurrence = editor.document().scene().occurrence(upper).unwrap().clone();
        occurrence.blend = blend;
        editor.perform(layer_core::Edit::Occurrence(layer_core::RecordChange::replace(&editor.document().artwork.occurrences, upper, Some(occurrence)).unwrap())).unwrap();
    }
    (editor, layer, Arc::new(std::collections::BTreeSet::from([ItemId(2)])))
}

type GlassScreen = (crate::present::ViewportPresenter, (wgpu::Texture, wgpu::TextureView));

fn glass_screen(r: &WgpuRasterizer, glass: &[crate::BackdropRegion]) -> GlassScreen {
    let mut presenter = crate::present::ViewportPresenter::for_surface(r, wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb).unwrap();
    presenter.set_backdrop(r, glass, Default::default(), false);
    (presenter, crate::create_target(r.device(), [600, 450], wgpu::TextureFormat::Rgba8UnormSrgb, "glass over a drag"))
}

fn show_glass(r: &WgpuRasterizer, (presenter, (texture, target)): &mut GlassScreen, view: layer_render::ViewState) -> Vec<u8> {
    pollster::block_on(presenter.prepare(r)).unwrap();
    presenter.present(r, target, view, [1.; 4]).unwrap();
    crate::layer_tests::page_bytes(r, &*texture)
}

fn most_apart(a: &[u8], b: &[u8]) -> u8 { a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap() }

#[test]
fn glass_over_a_text_shows_each_step_while_a_value_is_dragged() {
    let extent = [600u32, 450u32];
    let view = layer_render::ViewState { width_px: 600, height_px: 450, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let words = |side: f64| {
        let (story, frame, result) = block_letter(side, [0.9, 0.15, 0.1, 1.]);
        VectorObject::default().with_text(&story, &frame, &result, &[], layer_core::authored::Affine64([1., 0., 0., 1., 120., 90.])).unwrap()
    };
    let (resting, text) = words(100.);
    let artwork = layer_core::authored::Artwork::new(extent).unwrap();
    let mut editor = layer_core::Editor::new(layer_core::Document::from_artwork(artwork).unwrap());
    let (layer, edit) = editor.document().create_vector_layer_edit("Words", resting, None, 0).unwrap();
    editor.perform(edit).unwrap();
    let items = Arc::new(std::collections::BTreeSet::from([text]));
    let glass = [crate::BackdropRegion::rounded([60., 40., 480., 370.], [12.; 4], crate::BackdropRegion::SQUIRCLE)];
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
    let mut screen = glass_screen(&r, &glass);
    let mut before = show_glass(&r, &mut screen, view);
    for step in 1..=4 {
        r.set_edited_layer(Some(layer_render::EditedLayer { owner: layer, items: items.clone(), layer: words(100. + 40. * f64::from(step)).0 }));
        submit_ready(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
        let shown = show_glass(&r, &mut screen, view);
        let expected = show_glass(&r, &mut glass_screen(&r, &glass), view);
        assert!(most_apart(&expected, &before) > 20, "step {step} changes the picture behind the glass");
        let error = most_apart(&shown, &expected);
        assert!(error <= 2, "step {step}: the glass differs by {error} from a full redraw");
        before = shown;
    }
}

#[test]
fn held_glass_waits_for_a_dragged_shape_and_catches_up_after_the_hold() {
    let extent = [600u32, 450u32];
    let view = layer_render::ViewState { width_px: 600, height_px: 450, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let (editor, layer, items) = stacked_shapes_fixture(None);
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
    let glass = [
        crate::BackdropRegion::rounded([60., 40., 480., 370.], [12.; 4], crate::BackdropRegion::SQUIRCLE),
        crate::BackdropRegion::rail([545., 120., 50., 200.], 570., [140., 300.], 220., 1., 1., false),
    ];
    let mut screen = glass_screen(&r, &glass);
    let resting = show_glass(&r, &mut screen, view);
    let step = |r: &mut WgpuRasterizer, screen: &mut GlassScreen, step: u32| {
        r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: translation([f64::from(step) * 24., f64::from(step) * -12.]) }));
        submit_ready(r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
        show_glass(r, screen, view)
    };
    screen.0.set_backdrop_hold(true);
    for later in 1..=3 {
        let error = most_apart(&step(&mut r, &mut screen, later), &resting);
        assert!(error <= 2, "step {later}: held glass changes by {error} under a dragged shape");
    }
    screen.0.set_backdrop_hold(false);
    let shown = step(&mut r, &mut screen, 4);
    let expected = show_glass(&r, &mut glass_screen(&r, &glass), view);
    assert!(most_apart(&expected, &resting) > 20, "the shape moved behind the glass");
    let error = most_apart(&shown, &expected);
    assert!(error <= 2, "after the hold the glass differs by {error} from a full redraw");
}

#[test]
fn moving_shape_keeps_same_layer_shapes_above_and_below_in_stack_order() {
    let extent = [600u32, 450u32];
    let view = layer_render::ViewState { width_px: 600, height_px: 450, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    fn frame(doc: &layer_core::Document, view: layer_render::ViewState, extent: [u32; 2]) -> FramePacket<'_> {
        FramePacket { view, composite_all: false, ..packet(doc.scene(), extent) }
    }
    for (label, upper_blend, split) in [
        ("presented lone layer", None, true),
        ("presented under normal layer", Some(layer_core::LayerBlend::Normal), true),
        ("composed under multiply layer", Some(layer_core::LayerBlend::Multiply), false),
    ] {
        let (mut editor, layer, items) = stacked_shapes_fixture(upper_blend);
        let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
        submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
        let shown = |r: &WgpuRasterizer| -> Vec<f32> {
            if split { presented(r, view).into_iter().map(|v| f32::from(v) / 255.).collect() } else { display(r).into_iter().flatten().collect() }
        };
        let close = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0., f32::max);
        let tolerance = if split { 2.5 / 255. } else { HALF_FLOAT_ROUNDING };
        r.set_vector_selection(Some(&layer_core::authored::VectorItemSelection { layer, items: items.clone() }));
        submit_ready(&mut r, frame(editor.document(), view, extent));
        let offset = translation([36., -24.]);
        r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: offset }));
        submit_ready(&mut r, frame(editor.document(), view, extent));
        assert_eq!(r.display_motion().is_some(), split, "{label}: route selection");
        let during_drag = shown(&r);
        let moved = editor.document().scene().vector_layer(layer).unwrap().transform_items(&items, offset, true).unwrap();
        editor.perform(editor.document().vector_object_edit(layer, moved).unwrap()).unwrap();
        r.set_vector_motion(None);
        r.set_vector_selection(None);
        submit_ready(&mut r, FramePacket { view, composite_all: true, ..packet(editor.document().scene(), extent) });
        let after_release = shown(&r);
        let error = close(&during_drag, &after_release);
        assert!(error <= tolerance, "{label}: move drag differs from after release by {error}");
    }
}

#[test]
fn property_edit_shows_every_other_shape_of_the_layer_in_its_place() {
    let extent = [600u32, 450u32];
    let view = layer_render::ViewState { width_px: 600, height_px: 450, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    fn frame(doc: &layer_core::Document, view: layer_render::ViewState, extent: [u32; 2]) -> FramePacket<'_> {
        FramePacket { view, composite_all: false, ..packet(doc.scene(), extent) }
    }
    let routes = [("presented lone layer", None, true), ("presented under normal layer", Some(layer_core::LayerBlend::Normal), true), ("composed under multiply layer", Some(layer_core::LayerBlend::Multiply), false)];
    let arrangements = [("no group", false), ("a see-through group", true), ("a turned group", false), ("a selected shape that stays the same", true)];
    for ((route, upper_blend, split), (arrangement, redraws_layer)) in routes.into_iter().flat_map(|route| arrangements.map(|arrangement| (route, arrangement))) {
        let label = format!("{route}, {arrangement}");
        let (mut editor, layer, mut items) = stacked_shapes_fixture(upper_blend);
        let mut edited_shapes = vec![shape(2, [110., 80., 460., 360.], [0.95, 0.2, 0.15, 1.])];
        if arrangement != "no group" {
            let object = editor.document().scene().vector_layer(layer).unwrap();
            let (object, group) = object.insert_back(vec![shape(4, [50., 40., 540., 420.], [0.8, 0.7, 0.2, 1.])]).group_items(&[ItemId(1), ItemId(2)].into()).unwrap();
            let mut object = object.transform_items(&[group].into(), layer_core::authored::Affine64([1.1, 0.3, -0.3, 1.1, 40., -90.]), true).unwrap();
            edited_shapes = vec![stroke(1, &[[200., 150.], [330., 290.], [240., 310.]], 18., [0.9, 0.1, 0.8, 1.])];
            items = Arc::new([ItemId(1)].into());
            if arrangement == "a see-through group" {
                object = object.set_group_opacity(group, 0.5).unwrap();
                edited_shapes.push(shape(4, [40., 30., 560., 430.], [0.1, 0.6, 0.6, 1.]));
                items = Arc::new([ItemId(1), ItemId(4)].into());
            } else if redraws_layer {
                items = Arc::new([ItemId(1), ItemId(2)].into());
            }
            editor.perform(editor.document().vector_object_edit(layer, object).unwrap()).unwrap();
        }
        let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
        submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
        let shown = |r: &WgpuRasterizer| -> Vec<f32> {
            if split { presented(r, view).into_iter().map(|v| f32::from(v) / 255.).collect() } else { display(r).into_iter().flatten().collect() }
        };
        let close = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0., f32::max);
        let tolerance = if split { 2.5 / 255. } else { HALF_FLOAT_ROUNDING };
        r.set_vector_selection(Some(&layer_core::authored::VectorItemSelection { layer, items: items.clone() }));
        submit_ready(&mut r, frame(editor.document(), view, extent));
        r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: translation([0., 0.]) }));
        let paths: Arc<[PathItem]> = edited_shapes.iter().filter_map(Record::path).cloned().collect();
        let nudged = paths.iter().map(|path| path.transformed(translation([-30., 20.]), true).unwrap()).collect();
        for paths in [nudged, paths.clone()] {
            r.set_vector_motion_paths(Some(paths));
            submit_ready(&mut r, frame(editor.document(), view, extent));
        }
        assert_eq!(r.display_motion().is_some(), split, "{label}: route selection");
        assert_eq!(r.vector_motion_rebuilt.is_some(), redraws_layer, "{label}: the layer is drawn again only when it has to be");
        let during_edit = shown(&r);
        let object = editor.document().scene().vector_layer(layer).unwrap().clone();
        editor.perform(editor.document().vector_object_edit(layer, object.replace_paths(&paths).unwrap()).unwrap()).unwrap();
        r.set_vector_motion_paths(None);
        r.set_vector_motion(None);
        r.set_vector_selection(None);
        submit_ready(&mut r, FramePacket { view, composite_all: true, ..packet(editor.document().scene(), extent) });
        let after_release = shown(&r);
        let error = close(&during_edit, &after_release);
        assert!(error <= tolerance, "{label}: property edit differs from after release by {error}");
    }
}

#[test]
fn an_edited_text_layer_shows_its_final_picture_while_dragged_and_never_steps_back_on_release() {
    use layer_core::authored::{Affine64, vector::ItemId};
    let labelled = |side: f64| {
        let (story, frame, result) = block_letter(side, [0.9, 0.15, 0.1, 1.]);
        let (object, text) = VectorObject::default().with_text(&story, &frame, &result, &[], Affine64([1., 0., 0., 1., 120., 90.])).unwrap();
        let object = object.insert_back(vec![shape(20, [100., 70., 140. + side, 110. + side], [1., 1., 0.9, 1.]), shape(30, [30., 30., 300., 260.], [0.2, 0.6, 0.3, 1.])]);
        (object, text)
    };
    let (resting, text) = labelled(32.);
    let items = Arc::new(std::collections::BTreeSet::from([ItemId(20), text]));
    for (label, opacity, above, split) in [
        ("lone layer", 1., None, true),
        ("under a normal layer", 1., Some(layer_core::LayerBlend::Normal), true),
        ("under a multiply layer", 1., Some(layer_core::LayerBlend::Multiply), false),
        ("see-through layer", 0.5, None, false),
    ] {
        let artwork = layer_core::authored::Artwork::new([600, 450]).unwrap();
        let mut editor = layer_core::Editor::new(layer_core::Document::from_artwork(artwork).unwrap());
        let (layer, edit) = editor.document().create_vector_layer_edit("Words", resting.clone(), None, 0).unwrap();
        editor.perform(edit).unwrap();
        let restyle = |editor: &mut layer_core::Editor, layer: OccurrenceHandle, opacity: f32, blend: layer_core::LayerBlend| {
            let mut occurrence = editor.document().scene().occurrence(layer).unwrap().clone();
            (occurrence.opacity, occurrence.blend) = (opacity, blend);
            editor.perform(layer_core::Edit::Occurrence(layer_core::RecordChange::replace(&editor.document().artwork.occurrences, layer, Some(occurrence)).unwrap())).unwrap();
        };
        restyle(&mut editor, layer, opacity, layer_core::LayerBlend::Normal);
        if let Some(blend) = above {
            let cover = VectorObject::from_records(vec![shape(10, [150., 60., 260., 300.], [0.85, 0.75, 0.55, 0.6])]);
            let (upper, edit) = editor.document().create_vector_layer_edit("Upper", cover, None, 0).unwrap();
            editor.perform(edit).unwrap();
            restyle(&mut editor, upper, 1., blend);
        }
        let mut document = editor.document().clone();
        document.working.vector_items = Some(layer_core::authored::VectorItemSelection { layer, items: items.clone() });
        let mut engine = engine_for(document.clone());
        settle(&mut engine);
        let view = engine.view();
        let final_picture = |document: &layer_core::Document| { let mut fresh = engine_for(document.clone()); settle(&mut fresh); presented(fresh.backend(), view) };
        let apart = |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        let at_rest = |document: &layer_core::Document| {
            let mut scene = document.scene().snapshot();
            let handle = scene.view().vector_handle(layer).unwrap();
            *scene.artwork.vectors.get_mut(handle).unwrap() = resting.clone();
            Some(layer_engine::ScenePreview { above: layer, scene: Arc::new(scene), full_replace: false })
        };
        let mut shapes = engine_for(document);
        settle(&mut shapes);
        let composed = shapes.backend().metrics.composited_pixels;
        shapes.backend_mut().set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: Affine64([1., 0., 0., 1., 9., 9.]) }));
        settle(&mut shapes);
        let picked_up = shapes.backend().metrics.composited_pixels - composed;
        let mut last = Vec::new();
        for (step, side) in [60., 110., 80.].into_iter().enumerate() {
            let (edited, _) = labelled(side);
            engine.preview_edit(engine.document().vector_object_edit(layer, edited.clone()).unwrap()).unwrap();
            if step == 0 { let scene = at_rest(engine.document()); engine.set_scene_preview(scene); }
            engine.backend_mut().set_edited_layer(Some(layer_render::EditedLayer { owner: layer, items: items.clone(), layer: edited }));
            let composed = engine.backend().metrics.composited_pixels;
            settle(&mut engine);
            assert_eq!(engine.backend().display_motion().is_some(), split, "{label}: route");
            let composed = engine.backend().metrics.composited_pixels - composed;
            assert!(!split || composed == if step == 0 { picked_up } else { 0 }, "{label}: step {step} composes as much as a drag of the same shapes, {composed}");
            last = final_picture(engine.document());
            let difference = apart(&presented(engine.backend(), view), &last);
            assert!(difference <= 2, "{label}: step {step} differs from the finished drawing by {difference}");
        }
        engine.backend_mut().set_edited_layer(None);
        engine.set_scene_preview(None);
        for frame in 0..12 {
            engine.render_frame().unwrap();
            engine.backend_mut().wait_idle().unwrap();
            let difference = apart(&presented(engine.backend(), view), &last);
            assert!(difference <= 2, "{label}: frame {frame} after release differs by {difference}");
        }
        settle(&mut engine);
        assert!(engine.backend().display_motion().is_none(), "{label}: the moving picture ends with the drag");
    }
}

#[test]
fn fixed_shape_above_topmost_moving_shape_stays_on_top_with_interleaved_selection() {
    let extent = [600u32, 450u32];
    let view = layer_render::ViewState { width_px: 600, height_px: 450, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    for (label, upper_blend, split) in [
        ("presented", None, true),
        ("composed", Some(layer_core::LayerBlend::Multiply), false),
    ] {
        let records = vec![
            shape(1, [240., 180., 320., 260.], [0.1, 0.3, 0.95, 1.]),
            shape(2, [160., 120., 400., 320.], [0.95, 0.2, 0.15, 1.]),
            shape(3, [140., 100., 420., 340.], [0.9, 0.85, 0.1, 1.]),
            shape(4, [120., 90., 440., 350.], [0.7, 0.2, 0.8, 1.]),
            shape(5, [80., 60., 500., 390.], [0.15, 0.75, 0.25, 1.]),
        ];
        let (mut editor, layer) = document(extent, records);
        if let Some(blend) = upper_blend {
            let cover = VectorObject::from_records(vec![shape(10, [100., 80., 480., 360.], [0.85, 0.75, 0.55, 0.6])]);
            let (upper, edit) = editor.document().create_vector_layer_edit("Upper", cover, None, 0).unwrap();
            editor.perform(edit).unwrap();
            let mut occurrence = editor.document().scene().occurrence(upper).unwrap().clone();
            occurrence.blend = blend;
            editor.perform(layer_core::Edit::Occurrence(layer_core::RecordChange::replace(&editor.document().artwork.occurrences, upper, Some(occurrence)).unwrap())).unwrap();
        }
        let items = Arc::new(std::collections::BTreeSet::from([ItemId(2), ItemId(4)]));
        let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
        submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
        r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: translation([20., -10.]) }));
        submit_ready(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
        assert_eq!(r.display_motion().is_some(), split, "{label}: route selection");
        let center = 220 * 600 + 280;
        if split {
            let pixels = presented(&r, view);
            let p = &pixels[center * 4..center * 4 + 4];
            assert!(p[2] > 200 && p[0] < 100, "{label}: shape above topmost moving shape must stay visible over moving shapes, got {p:?}");
        } else {
            let p = display(&r)[center];
            assert!(p[2] > p[0] && p[2] > 0.3, "{label}: shape above topmost moving shape must stay visible over moving shapes, got {p:?}");
        }
    }
}

#[test]
fn moving_shape_across_page_boundary_and_topmost_shape_above_policy() {
    let extent = [600u32, 300u32];
    let view = layer_render::ViewState { width_px: 600, height_px: 300, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let records = vec![
        shape(1, [340., 80., 460., 200.], [0.1, 0.4, 0.95, 1.]),
        shape(2, [40., 60., 180., 220.], [0.95, 0.2, 0.15, 1.]),
        shape(3, [300., 40., 520., 240.], [0.15, 0.75, 0.25, 1.]),
    ];
    let (mut editor, layer) = document(extent, records);
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
    let top_only = Arc::new(std::collections::BTreeSet::from([ItemId(1)]));
    r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: top_only, transform: translation([-16., 0.]) }));
    submit_ready(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
    assert!(r.scale_display.as_ref().unwrap().motion_above(PixelRect::full(extent)).is_some_and(|(view, _)| view.is_none()),
        "moving the topmost shape on a lone layer must not allocate an above image");
    r.set_vector_motion(None);
    submit_ready(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });

    let lower = Arc::new(std::collections::BTreeSet::from([ItemId(2)]));
    let shift = translation([300., 0.]);
    r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: lower.clone(), transform: shift }));
    submit_ready(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
    assert!(r.display_motion().is_some());
    let during_drag = presented(&r, view);
    let moved = editor.document().scene().vector_layer(layer).unwrap().transform_items(&lower, shift, true).unwrap();
    editor.perform(editor.document().vector_object_edit(layer, moved).unwrap()).unwrap();
    r.set_vector_motion(None);
    submit_ready(&mut r, FramePacket { view, composite_all: true, ..packet(editor.document().scene(), extent) });
    let after_release = presented(&r, view);
    let error = during_drag.iter().zip(&after_release).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
    assert!(error <= 2, "cross-page move drag differs from after release by {error}");
}

#[test]
fn k11_fallback_1_1_3_round_trip_matches_direct_route_and_keeps_w() {
    use layer_core::package::{ImmutableBacking, archive::Directory, codec::{OpenOutcome, PreparedPackage}};
    use std::sync::atomic::AtomicBool;

    let cancel = AtomicBool::new(false);
    let circle_shape = LiveShape { kind: ShapeKind::Ellipse, center: [80., 96.], size: [80., 80.], rotation: 0. };
    let mut ring_stroke = Stroke::new(paint([0.9, 0.15, 0.1, 1.]), 10.);
    ring_stroke.cap = Cap::Round;
    ring_stroke.join = Join::Round;
    let ring = PathItem::new(ItemId(1), Arc::new(circle_shape.geometry().unwrap()), Arc::new(Style::new(vec![PaintEntry::Stroke(ring_stroke.clone())])));
    let l_points = [[150., 30.], [210., 30.], [210., 55.], [175., 55.], [175., 140.], [150., 140.]].map(Anchor::corner);
    let l_shape = PathItem::new(ItemId(2), Arc::new(PathGeometry::new(vec![Subpath::new(&l_points, true)]).unwrap()),
        Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: paint([0.1, 0.35, 0.85, 1.]), unknown: None })])));
    let initial = VectorObject::from_records(vec![Record::Path(ring.clone()), Record::Path(l_shape.clone())]);

    let extent = [256u32, 192u32];
    let (mut editor, layer) = document(extent, vec![Record::Path(ring.clone()), Record::Path(l_shape.clone())]);
    let r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    let gpu = r.snapshot_gpu();

    let shifted = initial.with_transform(Affine64([1., 0., 0., 1., 1., 0.])).unwrap();
    editor.perform(editor.document().vector_object_edit(layer, shifted).unwrap()).unwrap();
    let mut capture = editor.capture(1, Default::default()).unwrap();
    assert_eq!(gpu.capture_vector_fallbacks(&mut capture, &cancel), crate::snapshot::VectorFallbackCapture::CarryOn);
    let mut saved_v1 = Vec::new();
    PreparedPackage::prepare(&capture, None, &cancel).unwrap().write(&mut saved_v1, &cancel).unwrap();

    let crc32 = |data: &[u8]| -> u32 {
        let mut crc = 0xffff_ffffu32;
        for &byte in data {
            crc ^= u32::from(byte);
            for _ in 0..8 { crc = (crc >> 1) ^ (0xedb8_8320 & (0u32.wrapping_sub(crc & 1))); }
        }
        !crc
    };
    let rewrite_as_1_1_3 = |bytes: &[u8], new_size: [u32; 2], step_map: Affine64| -> Vec<u8> {
        use layer_core::package::archive::{InputMember, MIMETYPE, write_archive};
        let mut cursor = std::io::Cursor::new(bytes);
        let dir = Directory::read(&mut cursor, 16, 1 << 20).unwrap();
        let manifest_raw = dir.read_member(&mut cursor, dir.member("manifest.json").unwrap(), 1 << 20).unwrap();
        let pack = dir.read_member(&mut cursor, dir.member("data/tiles-1.bin").unwrap(), 1 << 24).unwrap();
        let mut manifest: serde_json::Value = serde_json::from_slice(&manifest_raw).unwrap();
        for obj in manifest["objects"].as_array_mut().unwrap() {
            if obj["type"] == "capy.composition/2" {
                obj["data"]["size"] = serde_json::json!(new_size);
            } else if obj["type"] == "capy.vector-object/1" {
                let fb = obj["data"]["fallback"].as_object_mut().unwrap();
                let current = fb.get("affine").map(|v| {
                    let a = v.as_array().unwrap();
                    Affine64(std::array::from_fn(|i| a[i].as_f64().unwrap()))
                }).unwrap_or_default();
                let next = step_map.compose(current).canonical();
                fb.insert("affine".into(), serde_json::json!(next.0));
            }
        }
        let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
        let mut mime_in = std::io::Cursor::new(MIMETYPE);
        let mut manifest_in = std::io::Cursor::new(&manifest_bytes);
        let mut pack_in = std::io::Cursor::new(&pack);
        let mut members = [
            InputMember { name: "mimetype", length: MIMETYPE.len() as u64, crc32: crc32(MIMETYPE), input: &mut mime_in },
            InputMember { name: "manifest.json", length: manifest_bytes.len() as u64, crc32: crc32(&manifest_bytes), input: &mut manifest_in },
            InputMember { name: "data/tiles-1.bin", length: pack.len() as u64, crc32: crc32(&pack), input: &mut pack_in },
        ];
        let mut out = Vec::new();
        write_archive(&mut out, &mut members, 1 << 20).unwrap();
        out
    };

    let m_un_shift = Affine64([1., 0., 0., 1., -1., 0.]);
    let m_flip = Affine64([-1., 0., 0., 1., 256., 0.]);
    let m_rot = Affine64([0., 1., -1., 0., 192., 0.]);
    let m_resize = Affine64([2., 0., 0., 1., 0., 0.]);
    let after_flip = rewrite_as_1_1_3(&saved_v1, [256, 192], m_flip.compose(m_un_shift));
    let after_rot = rewrite_as_1_1_3(&after_flip, [192, 256], m_rot);
    let after_resize = rewrite_as_1_1_3(&after_rot, [384, 256], m_resize);

    let open = |bytes: Vec<u8>| -> layer_core::Artwork {
        let backing = ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes))).unwrap();
        match layer_core::package::codec::open(backing, Default::default(), &cancel).unwrap() {
            OpenOutcome::Candidate { artwork, .. } => artwork,
            other => panic!("{other:?}"),
        }
    };
    let expected_w = m_resize.compose(m_rot).compose(m_flip).canonical();
    let reopened = open(after_resize);
    let reopened_vec = reopened.vectors.iter().next().unwrap().2;
    assert_eq!(reopened_vec.transform(), expected_w);
    let stored_paths: Vec<_> = reopened_vec.paths().map(|(_, p)| p.clone()).collect();
    assert_eq!(stored_paths, vec![ring.clone(), l_shape.clone()]);

    let outline_rings = ring.stroke_outline(&ring_stroke, 0.1);
    let outline_subpaths: Vec<Subpath> = outline_rings.into_iter().map(|pts| {
        Subpath::new(&pts.into_iter().map(|p| Anchor::corner(expected_w.map(p))).collect::<Vec<_>>(), true)
    }).collect();
    let direct_ring = PathItem::new(ItemId(1), Arc::new(PathGeometry::new(outline_subpaths).unwrap()),
        Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: paint([0.9, 0.15, 0.1, 1.]), unknown: None })])));
    let direct_l = l_shape.transformed(expected_w, false).unwrap();
    let (direct_editor, _) = document([384, 256], vec![Record::Path(direct_ring), Record::Path(direct_l)]);

    let mut r = r;
    let reopened_doc = layer_core::Document::from_artwork(reopened).unwrap();
    let actual_pixels = native(&mut r, &reopened_doc);
    let direct_pixels = native(&mut r, direct_editor.document());
    let mut mismatched = 0usize;
    for (a, b) in actual_pixels.iter().zip(&direct_pixels) {
        let diff = (0..4).map(|c| (a[c] - b[c]).abs()).fold(0f32, f32::max);
        if diff > 0.05 { mismatched += 1; }
    }
    assert!(mismatched * 200 < actual_pixels.len(), "too many mismatched pixels vs direct route: {mismatched} / {}", actual_pixels.len());

    let center = expected_w.map([80., 96.]);
    let cx = center[0].round() as usize;
    let cy = center[1].round() as usize;
    let is_red = |x: usize, y: usize| actual_pixels[y * 384 + x][0] > 0.5 && actual_pixels[y * 384 + x][3] > 0.5;
    let horiz_thick = (0..384).filter(|&x| x < cx && is_red(x, cy)).count();
    let vert_thick = (0..256).filter(|&y| y < cy && is_red(cx, y)).count();
    assert!((18..=22).contains(&horiz_thick), "2x horizontal scale must stretch 10px stroke to ~20px on sides, got {horiz_thick}");
    assert!((8..=12).contains(&vert_thick), "1x vertical scale must keep 10px stroke at ~10px on top/bottom, got {vert_thick}");

    let mut scene = r.scene.take().unwrap_or_else(|| Scene::new(&r).unwrap());
    let reopened_layer = *reopened_doc.scene().order().iter().find(|h| reopened_doc.scene().vector_layer(**h).is_some()).unwrap();
    let thumb_plan = display_mips::Plan::at([384, 256], 1);
    let mut thumb_tex = None;
    submit_encoded(&mut r, |r, encoder| {
        thumb_tex = Some(scene.vector_thumbnail(r, packet(reopened_doc.scene(), [384, 256]), reopened_layer, thumb_plan, encoder).unwrap().unwrap().0);
    });
    r.scene = Some(scene);
    let thumb_pixels = float_pixels(&r, thumb_tex.as_ref().unwrap());
    assert!(thumb_pixels.iter().any(|p| p[0] > 0.3 && p[3] > 0.3) && thumb_pixels.iter().any(|p| p[2] > 0.3 && p[3] > 0.3));

    let mut reopened_editor = layer_core::Editor::new(reopened_doc);
    let edited_vec = reopened_editor.document().scene().vector_layer(reopened_layer).unwrap()
        .insert_front(vec![shape(3, [10., 10., 25., 25.], [0.2, 0.8, 0.2, 1.])]);
    assert!(edited_vec.needs_fallback_capture());
    reopened_editor.perform(reopened_editor.document().vector_object_edit(reopened_layer, edited_vec).unwrap()).unwrap();
    let mut capture2 = reopened_editor.capture(2, Default::default()).unwrap();
    assert_eq!(gpu.capture_vector_fallbacks(&mut capture2, &cancel), crate::snapshot::VectorFallbackCapture::CarryOn);
    let fb2 = capture2.artwork.vectors.iter().next().unwrap().2.fallback().unwrap();
    assert_eq!(fb2.affine, expected_w.compose(fb2.anchor).canonical());
    let mut saved_v2 = Vec::new();
    PreparedPackage::prepare(&capture2, None, &cancel).unwrap().write(&mut saved_v2, &cancel).unwrap();
    let dir2 = Directory::read(&mut std::io::Cursor::new(&saved_v2), 16, 1 << 20).unwrap();
    let manifest2: serde_json::Value = serde_json::from_slice(&dir2.read_member(&mut std::io::Cursor::new(&saved_v2), dir2.member("manifest.json").unwrap(), 1 << 20).unwrap()).unwrap();
    let vo2 = manifest2["objects"].as_array().unwrap().iter().find(|r| r["type"] == "capy.vector-object/1").unwrap();
    assert!(vo2["data"].get("fallback").is_some());
    let reopened2 = open(saved_v2);
    assert_eq!(reopened2.vectors.iter().next().unwrap().2.transform(), expected_w);
    let second_pixels = native(&mut r, &layer_core::Document::from_artwork(reopened2).unwrap());
    let green_at = expected_w.map([17., 17.]);
    let gp = second_pixels[green_at[1].round() as usize * 384 + green_at[0].round() as usize];
    assert!(gp[1] > 0.5 && gp[3] > 0.9, "edited path must render at W(17,17): {gp:?}");
}

#[test]
fn vector_fallback_cache_captures_once_across_saves_and_drops_with_object() {
    use crate::snapshot::VectorFallbackCapture;
    use std::sync::atomic::AtomicBool;

    let cancel = AtomicBool::new(false);
    let w = Affine64([2., 0., 0., 1., 12., 8.]);
    let (mut editor, layer) = document([128, 96], vec![shape(1, [10., 10., 30., 30.], [0.8, 0.2, 0.2, 1.])]);
    let anchored = editor.document().scene().vector_layer(layer).unwrap().with_transform(w).unwrap();
    editor.perform(editor.document().vector_object_edit(layer, anchored).unwrap()).unwrap();

    let r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();

    let mut save1 = editor.capture(1, Default::default()).unwrap();
    assert_eq!(r.snapshot_gpu().capture_vector_fallbacks(&mut save1, &cancel), VectorFallbackCapture::CarryOn);
    assert_eq!(r.snapshot_gpu().vector_fallback_renders(), 1);
    assert_eq!(r.snapshot_gpu().vector_fallback_cache_len(), 1);
    let image1 = save1.artwork.vectors.iter().next().unwrap().2.fallback().unwrap().image.clone();

    let mut save2 = editor.capture(1, Default::default()).unwrap();
    assert_eq!(r.snapshot_gpu().capture_vector_fallbacks(&mut save2, &cancel), VectorFallbackCapture::CarryOn);
    assert_eq!(r.snapshot_gpu().vector_fallback_renders(), 1);
    let image2 = save2.artwork.vectors.iter().next().unwrap().2.fallback().unwrap().image.clone();
    assert!(image1.same_owner(&image2));

    let edited = editor.document().scene().vector_layer(layer).unwrap()
        .insert_front(vec![shape(2, [35., 15., 50., 30.], [0.2, 0.7, 0.3, 1.])]);
    let (mut editor2, layer2) = document([128, 96], Vec::new());
    editor2.perform(editor2.document().vector_object_edit(layer2, edited).unwrap()).unwrap();
    drop((editor, save1, save2));

    let mut save3 = editor2.capture(1, Default::default()).unwrap();
    assert_eq!(r.snapshot_gpu().capture_vector_fallbacks(&mut save3, &cancel), VectorFallbackCapture::CarryOn);
    assert_eq!(r.snapshot_gpu().vector_fallback_renders(), 2);
    assert_eq!(r.snapshot_gpu().vector_fallback_cache_len(), 1);
    let image3 = save3.artwork.vectors.iter().next().unwrap().2.fallback().unwrap().image.clone();
    assert!(!image1.same_owner(&image3));

    drop((editor2, save3));
    assert_eq!(r.snapshot_gpu().vector_fallback_cache_len(), 0);

    let (mut editor3, layer3) = document([128, 96], vec![shape(1, [10., 10., 25., 25.], [0.1, 0.3, 0.9, 1.])]);
    let anchored3 = editor3.document().scene().vector_layer(layer3).unwrap().with_transform(w).unwrap();
    editor3.perform(editor3.document().vector_object_edit(layer3, anchored3).unwrap()).unwrap();
    let mut cancelled_capture = editor3.capture(1, Default::default()).unwrap();
    assert_eq!(r.snapshot_gpu().capture_vector_fallbacks(&mut cancelled_capture, &AtomicBool::new(true)), VectorFallbackCapture::Cancelled);

    r.renderer_factory().on_device_lost()("simulated device loss".into());
    let mut lost_capture = editor3.capture(1, Default::default()).unwrap();
    assert_eq!(r.snapshot_gpu().capture_vector_fallbacks(&mut lost_capture, &cancel), VectorFallbackCapture::CarryOn);
    assert!(lost_capture.artwork.vectors.iter().next().unwrap().2.fallback().is_none());

    let r_ink = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let gpu_ink = r_ink.snapshot_gpu();
    let mk_ink = |mid_flow: f32| {
        let mut st = Stroke::new(paint([1., 0., 0., 1.]), 16.);
        st.cap = Cap::Round;
        st.join = Join::Round;
        st.ink_profile = Some(Arc::new(InkProfile::new(vec![
            InkStop { segment: 0, t: 0., rgba: [1., 0., 0., 1.], flow: 1. },
            InkStop { segment: 0, t: 0.5, rgba: [0.5, 0., 0.5, 1.], flow: mid_flow },
            InkStop { segment: 0, t: 1., rgba: [0., 0., 1., 1.], flow: 1. },
        ]).unwrap()));
        Record::Path(PathItem::new(
            ItemId(1),
            Arc::new(PathGeometry::new(vec![Subpath::new(&[[16., 32.], [64., 32.]].map(Anchor::corner), false)]).unwrap()),
            Arc::new(Style::new(vec![PaintEntry::Stroke(st)])),
        ))
    };
    let read_px = |image: &layer_core::Image, x: u32, y: u32| -> [u8; 4] {
        let mut row = vec![0u8; image.row_bytes()];
        image.rows().read(y, &mut row).unwrap();
        row.as_chunks::<4>().0[x as usize]
    };
    let mut expected_renders = 0u64;
    for (label, w_opt) in [("identity", None), ("transformed", Some(w))] {
        let (mut ed, lyr) = document([160, 96], vec![mk_ink(1.0)]);
        if let Some(tr) = w_opt {
            let obj = ed.document().scene().vector_layer(lyr).unwrap().with_transform(tr).unwrap();
            ed.perform(ed.document().vector_object_edit(lyr, obj).unwrap()).unwrap();
        }
        assert!(ed.document().scene().vector_layer(lyr).unwrap().needs_fallback_capture(), "{label}: initial needs capture");
        let mut c1 = ed.capture(1, Default::default()).unwrap();
        assert_eq!(gpu_ink.capture_vector_fallbacks(&mut c1, &cancel), VectorFallbackCapture::CarryOn);
        expected_renders += 1;
        assert_eq!(gpu_ink.vector_fallback_renders(), expected_renders, "{label}: one render on first capture");
        let obj1 = c1.artwork.vectors.iter().next().unwrap().2.clone();
        let fb1 = obj1.fallback().unwrap();
        assert!(!fb1.stale, "{label}: fresh capture not stale");
        let mid_doc = w_opt.unwrap_or_default().map([40., 32.]);
        let anchor_to_doc = obj1.transform().compose(fb1.anchor);
        let fb_mid = anchor_to_doc.inverse().unwrap().map(mid_doc);
        let p1 = read_px(&fb1.image, fb_mid[0].floor() as u32, fb_mid[1].floor() as u32);
        assert!(p1[3] > 240, "{label}: full middle flow alpha > 240, got {p1:?}");

        let mut c1_again = ed.capture(1, Default::default()).unwrap();
        assert_eq!(gpu_ink.capture_vector_fallbacks(&mut c1_again, &cancel), VectorFallbackCapture::CarryOn);
        assert_eq!(gpu_ink.vector_fallback_renders(), expected_renders, "{label}: reuse without re-render");
        assert!(fb1.image.same_owner(&c1_again.artwork.vectors.iter().next().unwrap().2.fallback().unwrap().image));

        ed.perform(ed.document().vector_object_edit(lyr, obj1.clone()).unwrap()).unwrap();
        let Record::Path(eq_path) = mk_ink(1.0) else { unreachable!() };
        let equal_obj = ed.document().scene().vector_layer(lyr).unwrap().replace_paths(&[eq_path]).unwrap();
        assert!(equal_obj.fallback().is_some_and(|fb| !fb.stale) && !equal_obj.needs_fallback_capture(), "{label}: equal edit keeps fresh fallback");
        ed.perform(ed.document().vector_object_edit(lyr, equal_obj).unwrap()).unwrap();
        let mut c_eq = ed.capture(1, Default::default()).unwrap();
        assert_eq!(gpu_ink.capture_vector_fallbacks(&mut c_eq, &cancel), VectorFallbackCapture::CarryOn);
        assert_eq!(gpu_ink.vector_fallback_renders(), expected_renders, "{label}: equal edit reuses fallback");

        let Record::Path(flow_path) = mk_ink(0.2) else { unreachable!() };
        let flow_obj = ed.document().scene().vector_layer(lyr).unwrap().replace_paths(&[flow_path]).unwrap();
        assert!(flow_obj.fallback().is_none() && flow_obj.needs_fallback_capture(), "{label}: middle flow edit invalidates fallback");
        ed.perform(ed.document().vector_object_edit(lyr, flow_obj).unwrap()).unwrap();
        let mut c2 = ed.capture(1, Default::default()).unwrap();
        assert_eq!(gpu_ink.capture_vector_fallbacks(&mut c2, &cancel), VectorFallbackCapture::CarryOn);
        expected_renders += 1;
        assert_eq!(gpu_ink.vector_fallback_renders(), expected_renders, "{label}: middle flow edit renders once");
        let obj2 = c2.artwork.vectors.iter().next().unwrap().2;
        let fb2 = obj2.fallback().unwrap();
        assert!(!fb2.stale && !fb1.image.same_owner(&fb2.image));
        assert_eq!(fb2.anchor.0, fb1.anchor.0, "{label}: anchor stays identical on middle flow edit");
        let p2 = read_px(&fb2.image, fb_mid[0].floor() as u32, fb_mid[1].floor() as u32);
        assert!((35..=70).contains(&p2[3]), "{label}: 0.2 middle flow alpha ~51, got {p2:?}");

        ed.undo().unwrap();
        let mut c_undo = ed.capture(1, Default::default()).unwrap();
        assert_eq!(gpu_ink.capture_vector_fallbacks(&mut c_undo, &cancel), VectorFallbackCapture::CarryOn);
        assert_eq!(gpu_ink.vector_fallback_renders(), expected_renders, "{label}: Undo reuses fallback without re-render");
        let fb_u = c_undo.artwork.vectors.iter().next().unwrap().2.fallback().unwrap();
        assert!(!fb_u.stale);
        let pu = read_px(&fb_u.image, fb_mid[0].floor() as u32, fb_mid[1].floor() as u32);
        assert!(pu[3] > 240, "{label}: Undo restores full middle flow alpha, got {pu:?}");
    }
    r_ink.renderer_factory().on_device_lost()("simulated device loss".into());
    let (ed_lost, _) = document([160, 96], vec![mk_ink(0.4)]);
    let mut c_lost = ed_lost.capture(1, Default::default()).unwrap();
    assert_eq!(gpu_ink.capture_vector_fallbacks(&mut c_lost, &cancel), VectorFallbackCapture::CarryOn);
    assert!(c_lost.artwork.vectors.iter().next().unwrap().2.fallback().is_none());
}

#[test]
fn vector_fallback_sizes_grid_from_w_space_ink_for_tiny_and_wide_layers() {
    use crate::snapshot::VectorFallbackCapture;
    use layer_core::package::{ImmutableBacking, codec::{OpenOutcome, PreparedPackage, open}};
    use std::sync::atomic::AtomicBool;
    let cancel = AtomicBool::new(false);
    let peak_alpha = |image: &layer_core::Image| -> u8 {
        let mut row = vec![0u8; image.row_bytes()];
        let mut rows = image.rows();
        let mut peak = 0u8;
        for y in 0..image.extent[1] {
            rows.read(y, &mut row).unwrap();
            peak = peak.max(row.as_chunks::<4>().0.iter().map(|p| p[3]).max().unwrap_or(0));
        }
        peak
    };

    let cases = [
        ("tiny", [0., 0.], [0.125, 0.], 1. / 256., Affine64([1024., 0., 0., 1024., 56., 48.])),
        ("wide", [10., 15.], [8_000_000., 15.], 10., Affine64([1. / 65536., 0., 0., 1., 15., 7.])),
    ];
    let r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let gpu = r.snapshot_gpu();
    for (label, a, b, width, w) in cases {
        for (kind, marked) in [("plain", false), ("marked", true)] {
            let line = if marked {
                let mut st = Stroke::new(paint([1., 0., 0., 1.]), width);
                st.cap = Cap::Round;
                st.join = Join::Round;
                st.ink_profile = Some(Arc::new(InkProfile::new(vec![
                    InkStop { segment: 0, t: 0., rgba: [1., 0., 0., 1.], flow: 1. },
                    InkStop { segment: 0, t: 0.1, rgba: [1., 0., 0., 1.], flow: 1. },
                    InkStop { segment: 0, t: 0.5, rgba: [0.5, 0., 0.5, 1.], flow: 0.2 },
                    InkStop { segment: 0, t: 0.9, rgba: [0., 0., 1., 1.], flow: 1. },
                    InkStop { segment: 0, t: 1., rgba: [0., 0., 1., 1.], flow: 1. },
                ]).unwrap()));
                Record::Path(PathItem::new(
                    ItemId(1),
                    Arc::new(PathGeometry::new(vec![Subpath::new(&[a, b].map(Anchor::corner), false)]).unwrap()),
                    Arc::new(Style::new(vec![PaintEntry::Stroke(st)])),
                ))
            } else {
                stroke(1, &[a, b], width, [0., 0., 0., 1.])
            };
            let (mut editor, layer) = document([256, 192], vec![line]);
            let anchored = editor.document().scene().vector_layer(layer).unwrap().with_transform(w).unwrap();
            editor.perform(editor.document().vector_object_edit(layer, anchored).unwrap()).unwrap();
            let mut cap = editor.capture(1, Default::default()).unwrap();
            assert_eq!(gpu.capture_vector_fallbacks(&mut cap, &cancel), VectorFallbackCapture::CarryOn);
            let fb = cap.artwork.vectors.iter().next().unwrap().2.fallback().expect(label);
            assert!(!fb.stale);
            assert!(fb.image.extent[0] <= 4096 && fb.image.extent[1] <= 4096, "{label}/{kind}: {:?}", fb.image.extent);
            let peak = peak_alpha(&fb.image);
            assert!(peak > 200, "{label}/{kind}: expected visible fallback pixels, got peak alpha {peak}");
            if marked {
                let obj = cap.artwork.vectors.iter().next().unwrap().2;
                let to_fb = obj.transform().compose(fb.anchor).inverse().unwrap();
                let mut row = vec![0u8; fb.image.row_bytes()];
                let sample = |p: [f64; 2], row: &mut [u8]| -> [u8; 4] {
                    let q = to_fb.map(w.map(p));
                    fb.image.rows().read(q[1].floor().clamp(0., fb.image.extent[1] as f64 - 1.) as u32, row).unwrap();
                    row.as_chunks::<4>().0[q[0].floor().clamp(0., fb.image.extent[0] as f64 - 1.) as usize]
                };
                let p_start = sample([a[0] + (b[0] - a[0]) * 0.02, a[1]], &mut row);
                let p_mid = sample([(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5], &mut row);
                let p_end = sample([a[0] + (b[0] - a[0]) * 0.98, b[1]], &mut row);
                assert!(p_start[0] > 200 && p_start[2] < 30 && p_start[3] > 200, "{label}: start red {p_start:?}");
                assert!((30..=80).contains(&p_mid[3]), "{label}: middle flow 0.2 alpha ~51, got {p_mid:?}");
                assert!(p_end[2] > 200 && p_end[0] < 30 && p_end[3] > 200, "{label}: end blue {p_end:?}");
            }

            let mut saved = Vec::new();
            PreparedPackage::prepare(&cap, None, &cancel).unwrap().write(&mut saved, &cancel).unwrap();
            let backing = ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(saved))).unwrap();
            let reopened = match open(backing, Default::default(), &cancel).unwrap() {
                OpenOutcome::Candidate { artwork, .. } => artwork,
                other => panic!("{label}/{kind}: {other:?}"),
            };
            let rw = reopened.vectors.iter().next().unwrap().2.transform();
            for i in 0..6 {
                assert!((rw.0[i] - w.0[i]).abs() <= 1e-9, "{label}/{kind}: W[{i}] drifted {} vs {}", rw.0[i], w.0[i]);
            }
        }
    }
}

#[test]
fn plain_solid_text_renders_live_updates_and_captures_fallback() {
    use crate::snapshot::VectorFallbackCapture;
    use layer_core::authored::text::*;
    use layer_core::package::{ImmutableBacking, codec::{OpenOutcome, PreparedPackage, open}};
    use std::sync::atomic::AtomicBool;

    let make_text = |rgba: [f32; 4]| {
        let story = Story::plain(
            "Hi",
            FontDescriptor::new(vec!["Sans".into()]),
            CharStyle::default(),
            ParagraphStyle::default(),
            WritingMode::HorizontalTb,
        )
        .unwrap();
        let frame = Frame::point();
        let glyph = TextOutline {
            rule: FillRule::NonZero,
            contours: vec![OutlineContour {
                start: [0., 0.],
                segments: vec![
                    OutlineSegment::Line([28., 0.]),
                    OutlineSegment::Line([28., 36.]),
                    OutlineSegment::Line([0., 36.]),
                    OutlineSegment::Line([0., 0.]),
                ]
                .into(),
            }]
            .into(),
        };
        let result = TextResult {
            consumed: TextRange { start: 0, len: 2 },
            faces: vec![ActualFace {
                descriptor: story.fonts[0].clone(),
                axes: Box::default(),
                synthesis: 0,
                reason: MatchReason::Exact,
            }]
            .into(),
            fragments: vec![ResultFragment {
                source: ResultRef { base: TextRange { start: 0, len: 2 }, aux: None },
                origin: [0., 36.],
                tangent: [1., 0.],
                ascent: 36.,
                descent: 0.,
                row: 0,
                region: 0,
            }]
            .into(),
            clusters: vec![ResultCluster {
                fragment: 0,
                source: ResultRef { base: TextRange { start: 0, len: 2 }, aux: None },
                primary_face: Some(0),
                bidi_level: 0,
                origin: [0., 36.],
                advance: [28., 0.],
                stops: vec![
                    CaretStop { offset: 0, caret: [0., 36.], affinity: CaretAffinity::Downstream },
                    CaretStop { offset: 2, caret: [28., 36.], affinity: CaretAffinity::Upstream },
                ]
                .into(),
            }]
            .into(),
            playback: TextPlayback {
                stamp: ResultStamp {
                    mode: ResultMode::Native,
                    composer: "test".into(),
                    shaper: "test".into(),
                    unicode: "15.1".into(),
                    data_hash: None,
                },
                outlines: vec![glyph].into(),
                instances: vec![ResultInstance {
                    outline: 0,
                    transform: Affine64([1., 0., 0., 1., 4., 2.]),
                    cluster: Some(0),
                    glyph: None,
                }]
                .into(),
                ink: vec![ResultDraw::Shape {
                    coverage: vec![CoverageRef::Instance(0)].into(),
                    paints: Arc::new(Style::new(vec![PaintEntry::Fill(Fill {
                        paint: paint(rgba),
                        unknown: None,
                    })])),
                }]
                .into(),
                silhouette: vec![CoverageRef::Instance(0)].into(),
            },
            fit: 1.,
            hints: Box::default(),
            unknown_ignorable: Box::default(),
        };
        (story, frame, result)
    };

    let (story1, frame1, result1) = make_text([0.9, 0.1, 0.1, 1.]);
    let (obj1, text_id) = VectorObject::default()
        .with_text(&story1, &frame1, &result1, &[], Affine64([1., 0., 0., 1., 60., 40.]))
        .unwrap();
    let obj1 = obj1.with_transform(Affine64([1., 0., 0., 1., 10., 8.])).unwrap();
    let artwork = layer_core::authored::Artwork::new([256, 192]).unwrap();
    let mut editor = layer_core::Editor::new(layer_core::Document::from_artwork(artwork).unwrap());
    let (layer, edit) = editor.document().create_vector_layer_edit("Text", obj1, None, 0).unwrap();
    editor.perform(edit).unwrap();

    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready(&mut r, packet(editor.document().scene(), [256, 192]));
    let shown = display(&r);
    let exact = native(&mut r, editor.document());
    assert!(max_error(&shown, &exact) < HALF_FLOAT_ROUNDING);
    let at = |buf: &[[f32; 4]], x: usize, y: usize| buf[y * 256 + x];
    let p_in = at(&exact, 88, 68);
    assert!(p_in[0] > 0.75 && p_in[1] < 0.05 && p_in[3] > 0.95, "placed letter pixel: {p_in:?}");
    assert!(at(&exact, 14, 18)[3] < 0.01, "unplaced origin stays clear");

    let before = editor.document().clone();
    let (story2, frame2, result2) = make_text([0.1, 0.2, 0.9, 1.]);
    let obj2 = editor
        .document()
        .scene()
        .vector_layer(layer)
        .unwrap()
        .replace_text(text_id, &story2, &frame2, &result2, &[], Affine64([1., 0., 0., 1., 150., 90.]))
        .unwrap();
    editor.perform(editor.document().vector_object_edit(layer, obj2).unwrap()).unwrap();
    assert!(objects::edited_damage(before.scene(), editor.document().scene(), [256, 192]).is_some());

    submit_ready(&mut r, FramePacket { composite_all: true, ..packet(editor.document().scene(), [256, 192]) });
    let moved = display(&r);
    let mut fresh = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready(&mut fresh, packet(editor.document().scene(), [256, 192]));
    assert!(max_error(&moved, &display(&fresh)) < HALF_FLOAT_ROUNDING);
    assert!(at(&moved, 88, 68)[3] < 0.01, "old text position must clear");
    let p_new = at(&moved, 178, 118);
    assert!(p_new[2] > 0.75 && p_new[0] < 0.05 && p_new[3] > 0.95, "moved blue letter pixel: {p_new:?}");

    let cancel = AtomicBool::new(false);
    let mut cap = editor.capture(1, Default::default()).unwrap();
    assert_eq!(r.snapshot_gpu().capture_vector_fallbacks(&mut cap, &cancel), VectorFallbackCapture::CarryOn);
    let fb = cap.artwork.vectors.iter().next().unwrap().2.fallback().expect("text fallback captured");
    assert!(!fb.stale);
    let mut row = vec![0u8; fb.image.row_bytes()];
    let mut rows = fb.image.rows();
    let mut blue_pixels = 0usize;
    for y in 0..fb.image.extent[1] {
        rows.read(y, &mut row).unwrap();
        for p in row.as_chunks::<4>().0 {
            if p[2] > 180 && p[0] < 60 && p[3] > 200 {
                blue_pixels += 1;
            }
        }
    }
    assert!(blue_pixels >= 800, "fallback must contain the placed blue letter, got {blue_pixels} px");

    let mut saved = Vec::new();
    PreparedPackage::prepare(&cap, None, &cancel).unwrap().write(&mut saved, &cancel).unwrap();
    let backing = ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(saved))).unwrap();
    let reopened = match open(backing, Default::default(), &cancel).unwrap() {
        OpenOutcome::Candidate { artwork, .. } => artwork,
        other => panic!("unexpected open outcome: {other:?}"),
    };
    let reopened_doc = layer_core::Document::from_artwork(reopened).unwrap();
    let reopened_pixels = native(&mut r, &reopened_doc);
    assert!(max_error(&reopened_pixels, &moved) < HALF_FLOAT_ROUNDING);
}

#[test]
fn r8_image_102_alpha_title_forward_ref_and_opacity_isolation() {
    use crate::snapshot::VectorFallbackCapture;
    use layer_core::authored::text::*;
    use std::sync::atomic::AtomicBool;

    let make_result = |mode: ResultMode, ink: Vec<ResultDraw>, silhouette: Vec<CoverageRef>| {
        let story = Story::plain(
            "Hi",
            FontDescriptor::new(vec!["Sans".into()]),
            CharStyle::default(),
            ParagraphStyle::default(),
            WritingMode::HorizontalTb,
        )
        .unwrap();
        let frame = Frame::point();
        let result = TextResult {
            consumed: TextRange { start: 0, len: 2 },
            faces: vec![ActualFace {
                descriptor: story.fonts[0].clone(),
                axes: Box::default(),
                synthesis: 0,
                reason: MatchReason::Exact,
            }]
            .into(),
            fragments: vec![ResultFragment {
                source: ResultRef { base: TextRange { start: 0, len: 2 }, aux: None },
                origin: [0., 32.],
                tangent: [1., 0.],
                ascent: 32.,
                descent: 0.,
                row: 0,
                region: 0,
            }]
            .into(),
            clusters: vec![ResultCluster {
                fragment: 0,
                source: ResultRef { base: TextRange { start: 0, len: 2 }, aux: None },
                primary_face: Some(0),
                bidi_level: 0,
                origin: [0., 32.],
                advance: [32., 0.],
                stops: vec![
                    CaretStop { offset: 0, caret: [0., 32.], affinity: CaretAffinity::Downstream },
                    CaretStop { offset: 2, caret: [32., 32.], affinity: CaretAffinity::Upstream },
                ]
                .into(),
            }]
            .into(),
            playback: TextPlayback {
                stamp: ResultStamp {
                    mode,
                    composer: "test".into(),
                    shaper: "test".into(),
                    unicode: "15.1".into(),
                    data_hash: None,
                },
                outlines: Box::default(),
                instances: Box::default(),
                ink: ink.into(),
                silhouette: silhouette.into(),
            },
            fit: 1.,
            hints: Box::default(),
            unknown_ignorable: Box::default(),
        };
        (story, frame, result)
    };

    let title_src = layer_core::color::source::rgba8_source([64, 64], |x, y| {
        if (16..48).contains(&x) && (16..48).contains(&y) { [0, 0, 255, 102] } else { [0, 0, 0, 0] }
    });
    let title_img = layer_core::authored::Image::new(title_src);
    let (story, frame, result) = make_result(
        ResultMode::SourcePixels,
        vec![ResultDraw::Image {
            media_key: 0,
            transform: Affine64::default(),
            sampling: ImageSampling::Linear,
            cluster: None,
            glyph: None,
        }],
        vec![CoverageRef::Image(0)],
    );
    let (obj, tid) = VectorObject::default()
        .with_text(&story, &frame, &result, &[title_img], Affine64([1., 0., 0., 1., 32., 24.]))
        .unwrap();
    let (obj, gid) = obj.group_items(&std::collections::BTreeSet::from([tid])).unwrap();
    let mut red_stroke = Stroke::new(paint([1., 0., 0., 1.]), 8.);
    red_stroke.join = Join::Miter;
    let obj = obj
        .set_item_steps(
            gid,
            Some(Arc::new(StepList::new(vec![
                StepEntry::Paint(PaintEntry::Stroke(red_stroke)),
                StepEntry::Contents { unknown: None },
            ]))),
        )
        .unwrap();
    let artwork = layer_core::authored::Artwork::new([160, 128]).unwrap();
    let mut editor = layer_core::Editor::new(layer_core::Document::from_artwork(artwork).unwrap());
    let (_, edit) = editor.document().create_vector_layer_edit("Title", obj, None, 0).unwrap();
    editor.perform(edit).unwrap();

    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready_images(&mut r, packet(editor.document().scene(), [160, 128]));
    let shown = display(&r);
    let exact = native(&mut r, editor.document());
    assert!(max_error(&shown, &exact) < HALF_FLOAT_ROUNDING);
    let at = |buf: &[[f32; 4]], w: usize, x: usize, y: usize| buf[y * w + x];
    let inside = at(&exact, 160, 64, 56);
    assert!((inside[3] - 102. / 255.).abs() < 0.02, "102/255 title interior alpha: {inside:?}");
    assert!(inside[2] > 0.35 && inside[0] < 0.02, "102/255 title interior blue: {inside:?}");
    let border = at(&exact, 160, 46, 56);
    assert!(border[0] > 0.75 && border[3] > 0.95, "102/255 title red outline must survive: {border:?}");
    assert!(at(&exact, 160, 10, 10)[3] < 0.01);

    let cancel = AtomicBool::new(false);
    let mut cap = editor.capture(1, Default::default()).unwrap();
    assert_eq!(r.snapshot_gpu().capture_vector_fallbacks(&mut cap, &cancel), VectorFallbackCapture::CarryOn);
    let fb = cap.artwork.vectors.iter().next().unwrap().2.fallback().expect("title fallback");
    assert!(!fb.stale);
    let mut row = vec![0u8; fb.image.row_bytes()];
    let mut rows = fb.image.rows();
    let (mut red_px, mut blue_40_px) = (0usize, 0usize);
    for y in 0..fb.image.extent[1] {
        rows.read(y, &mut row).unwrap();
        for p in row.as_chunks::<4>().0 {
            if p[0] > 180 && p[2] < 40 && p[3] > 200 { red_px += 1; }
            if p[2] > 180 && p[0] < 40 && (90..=115).contains(&p[3]) { blue_40_px += 1; }
        }
    }
    assert!(red_px >= 200 && blue_40_px >= 400, "fallback red={red_px} blue40={blue_40_px}");

    let step_src = layer_core::color::source::rgba8_source([64, 48], |x, y| {
        if !(10..38).contains(&y) { return [0, 0, 0, 0]; }
        if (8..20).contains(&x) { [0, 255, 0, 127] }
        else if (20..36).contains(&x) { [0, 255, 0, 128] }
        else if (36..52).contains(&x) { [0, 255, 0, 255] }
        else { [0, 0, 0, 0] }
    });
    let step_img = layer_core::authored::Image::new(step_src);
    let mut fwd_stroke = Stroke::new(paint([1., 0., 0., 1.]), 8.);
    fwd_stroke.join = Join::Miter;
    let (story2, frame2, result2) = make_result(
        ResultMode::SourceOutlines,
        vec![
            ResultDraw::Shape {
                coverage: vec![CoverageRef::Image(2)].into(),
                paints: Arc::new(Style::new(vec![PaintEntry::Stroke(fwd_stroke)])),
            },
            ResultDraw::Group {
                opacity: 0.5,
                children: vec![ResultDraw::Image {
                    media_key: 0,
                    transform: Affine64([1., 0., 0., 1., 20., 20.]),
                    sampling: ImageSampling::Nearest,
                    cluster: None,
                    glyph: None,
                }]
                .into(),
            },
        ],
        vec![CoverageRef::Image(2)],
    );
    let (obj2, _) = VectorObject::default()
        .with_text(&story2, &frame2, &result2, &[step_img], Affine64::default())
        .unwrap();
    let artwork2 = layer_core::authored::Artwork::new([160, 120]).unwrap();
    let mut editor2 = layer_core::Editor::new(layer_core::Document::from_artwork(artwork2).unwrap());
    let (_, edit2) = editor2.document().create_vector_layer_edit("Fwd", obj2, None, 0).unwrap();
    editor2.perform(edit2).unwrap();

    let mut r2 = WgpuRasterizer::new_native_headless(editor2.document().composition().color).unwrap();
    submit_ready_images(&mut r2, packet(editor2.document().scene(), [160, 120]));
    let shown2 = display(&r2);
    let exact2 = native(&mut r2, editor2.document());
    assert!(max_error(&shown2, &exact2) < HALF_FLOAT_ROUNDING);
    let green_in = at(&exact2, 160, 64, 44);
    assert!((green_in[3] - 0.5).abs() < 0.02 && green_in[1] > 0.45 && green_in[0] < 0.02, "no duplicate color under 0.5 group: {green_in:?}");
    let red_out = at(&exact2, 160, 74, 44);
    assert!(red_out[0] > 0.75 && red_out[3] > 0.95, "forward ref stroke stays full opacity: {red_out:?}");
    let left_127 = at(&exact2, 160, 26, 44);
    assert!(left_127[3] < 0.02, "127/255 strip must not be outlined: {left_127:?}");
    let seam_128 = at(&exact2, 160, 38, 44);
    assert!(seam_128[0] > 0.5 && seam_128[3] > 0.9, "128/255 strip must carry the stroke: {seam_128:?}");
}

#[test]
fn r8_image_page_seam_linear_fractional_nearest_and_cold_residency() {
    use layer_core::authored::text::*;

    let seam_src = layer_core::color::source::rgba8_source([300, 32], |x, _| {
        if x < 256 { [255, 0, 0, 255] } else { [0, 255, 0, 255] }
    });
    let seam_img = layer_core::authored::Image::new(seam_src);
    let story = Story::plain(
        "Se",
        FontDescriptor::new(vec!["Sans".into()]),
        CharStyle::default(),
        ParagraphStyle::default(),
        WritingMode::HorizontalTb,
    )
    .unwrap();
    let frame = Frame::point();
    let result = TextResult {
        consumed: TextRange { start: 0, len: 2 },
        faces: vec![ActualFace {
            descriptor: story.fonts[0].clone(),
            axes: Box::default(),
            synthesis: 0,
            reason: MatchReason::Exact,
        }]
        .into(),
        fragments: vec![ResultFragment {
            source: ResultRef { base: TextRange { start: 0, len: 2 }, aux: None },
            origin: [0., 32.],
            tangent: [1., 0.],
            ascent: 32.,
            descent: 0.,
            row: 0,
            region: 0,
        }]
        .into(),
        clusters: vec![ResultCluster {
            fragment: 0,
            source: ResultRef { base: TextRange { start: 0, len: 2 }, aux: None },
            primary_face: Some(0),
            bidi_level: 0,
            origin: [0., 32.],
            advance: [32., 0.],
            stops: vec![
                CaretStop { offset: 0, caret: [0., 32.], affinity: CaretAffinity::Downstream },
                CaretStop { offset: 2, caret: [32., 32.], affinity: CaretAffinity::Upstream },
            ]
            .into(),
        }]
        .into(),
        playback: TextPlayback {
            stamp: ResultStamp {
                mode: ResultMode::SourcePixels,
                composer: "test".into(),
                shaper: "test".into(),
                unicode: "15.1".into(),
                data_hash: None,
            },
            outlines: Box::default(),
            instances: Box::default(),
            ink: vec![
                ResultDraw::Image {
                    media_key: 0,
                    transform: Affine64([1., 0., 0., 1., -236.5, 16.]),
                    sampling: ImageSampling::Linear,
                    cluster: None,
                    glyph: None,
                },
                ResultDraw::Image {
                    media_key: 0,
                    transform: Affine64([1., 0., 0., 1., -236.25, 80.]),
                    sampling: ImageSampling::Nearest,
                    cluster: None,
                    glyph: None,
                },
            ]
            .into(),
            silhouette: vec![CoverageRef::Image(0), CoverageRef::Image(1)].into(),
        },
        fit: 1.,
        hints: Box::default(),
        unknown_ignorable: Box::default(),
    };
    let (obj, _) = VectorObject::default()
        .with_text(&story, &frame, &result, &[seam_img], Affine64::default())
        .unwrap();
    let artwork = layer_core::authored::Artwork::new([96, 128]).unwrap();
    let mut editor = layer_core::Editor::new(layer_core::Document::from_artwork(artwork).unwrap());
    let (layer, edit) = editor.document().create_vector_layer_edit("Seam", obj, None, 0).unwrap();
    editor.perform(edit).unwrap();

    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready_images(&mut r, packet(editor.document().scene(), [96, 128]));
    let shown = display(&r);
    let exact = native(&mut r, editor.document());
    assert!(max_error(&shown, &exact) < HALF_FLOAT_ROUNDING);
    let at = |buf: &[[f32; 4]], x: usize, y: usize| buf[y * 96 + x];

    let lin_mid = at(&exact, 19, 32);
    assert!((lin_mid[0] - 0.5).abs() < 0.03 && (lin_mid[1] - 0.5).abs() < 0.03 && lin_mid[3] > 0.99, "linear seam blend: {lin_mid:?}");
    let lin_left = at(&exact, 16, 32);
    assert!(lin_left[0] > 0.95 && lin_left[1] < 0.02, "linear left of seam: {lin_left:?}");
    let lin_right = at(&exact, 22, 32);
    assert!(lin_right[1] > 0.95 && lin_right[0] < 0.02, "linear right of seam: {lin_right:?}");

    let near_left = at(&exact, 19, 96);
    assert!(near_left[0] > 0.95 && near_left[1] < 0.02, "fractional nearest left: {near_left:?}");
    let near_right = at(&exact, 20, 96);
    assert!(near_right[1] > 0.95 && near_right[0] < 0.02, "fractional nearest right: {near_right:?}");

    let mut scene = r.scene.take().unwrap();
    let grid = display_mips::Plan::at([96, 128], 0);
    let (thumb_tex, _) = submit_encoded(&mut r, |r, encoder| {
        crate::test_support::query_ready(r, encoder, |r, encoder| {
            scene
                .vector_thumbnail(r, packet(editor.document().scene(), [96, 128]), layer, grid, encoder)?
                .ok_or(GpuRasterError::NotReady)
        })
    });
    r.scene = Some(scene);
    let thumb_px = float_pixels(&r, &thumb_tex);
    assert!(thumb_px[32 * 256 + 19][0] > 0.4 && thumb_px[32 * 256 + 19][1] > 0.4, "vector thumbnail seam blend: {:?}", thumb_px[32 * 256 + 19]);
}

#[test]
fn cache_damage_capture_zoom_shear_flip_bands_and_undo() {
    use crate::snapshot::{CaptureControl, VectorFallbackCapture};
    use layer_core::authored::text::*;
    use std::sync::atomic::AtomicBool;

    let (mut editor_late, layer_late) = document([128, 128], vec![stroke(1, &[[10., 10.], [90., 10.]], 4., [1., 0., 0., 1.])]);
    let mut vecs = Vectors::default();
    let palette = (layer_core::color::RgbSpace::Srgb, layer_core::BlendSpace::Linear);
    let handle_late = editor_late.document().scene().vector_handle(layer_late).unwrap();
    let obj_a = editor_late.document().scene().vector_layer(layer_late).unwrap().clone();
    let pool = vecs.pool.get_or_insert_with(|| Pool::charged(POOL_BYTES, &vecs.tier));
    vecs.layers.entry(handle_late).or_default().update(&obj_a, palette, pool);
    let slot_a = vecs.layers[&handle_late].ids[&ItemId(1)];
    let gen_a = vecs.layers[&handle_late].items[slot_a as usize].as_ref().unwrap().generation;
    let key_a = vecs.layers[&handle_late].items[slot_a as usize].as_ref().unwrap().source.bake_key();

    let Record::Path(path_a) = obj_a.records().next().unwrap().1.clone() else { unreachable!() };
    let mut wide_stroke = Stroke::new(paint([1., 0., 0., 1.]), 16.);
    wide_stroke.cap = Cap::Round;
    wide_stroke.join = Join::Round;
    let same_geo_wide = PathItem::new(
        ItemId(1),
        path_a.geometry.clone(),
        Arc::new(Style::new(vec![PaintEntry::Stroke(wide_stroke)])),
    );
    let obj_b = obj_a.with_paths([(obj_a.find(ItemId(1)).unwrap(), same_geo_wide)]).unwrap();
    editor_late.perform(editor_late.document().vector_object_edit(layer_late, obj_b).unwrap()).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let bogus = LevelGeometry {
        tiles: vec![tiles::ItemTile { tile: [0, 0], entry: 0, kind: tiles::SOLID, backdrop: 99, start: 0, count: 0 }],
        ..Default::default()
    };
    tx.send(vec![(slot_a, gen_a, key_a.clone(), bogus.clone())]).unwrap();
    drop(tx);
    vecs.baking.push(Baking { key: (handle_late, [0, 0], [128, 128], Affine64::default().0.map(f64::to_bits)), results: rx });
    assert!(!vecs.bake_ready(editor_late.document().scene(), layer_late, [128, 128], palette, None));
    let item_b = vecs.layers[&handle_late].items[slot_a as usize].as_ref().unwrap();
    assert_ne!(item_b.generation, gen_a);
    assert!(!item_b.source.matches_bake(&key_a));
    assert!(item_b.derived(0, [0, 0]).is_none(), "stale bake for same geometry with changed stroke must be rejected");

    editor_late.perform(editor_late.document().vector_object_edit(layer_late, VectorObject::default()).unwrap()).unwrap();
    let _ = vecs.bake_ready(editor_late.document().scene(), layer_late, [128, 128], palette, None);
    let obj_reused = VectorObject::from_records(vec![stroke(2, &[[20., 40.], [100., 40.]], 4., [0., 1., 0., 1.])]);
    editor_late.perform(editor_late.document().vector_object_edit(layer_late, obj_reused).unwrap()).unwrap();
    let (tx2, rx2) = std::sync::mpsc::channel();
    tx2.send(vec![(slot_a, gen_a, key_a, bogus)]).unwrap();
    drop(tx2);
    vecs.baking.clear();
    vecs.baking.push(Baking { key: (handle_late, [0, 0], [128, 128], Affine64::default().0.map(f64::to_bits)), results: rx2 });
    let _ = vecs.bake_ready(editor_late.document().scene(), layer_late, [128, 128], palette, None);
    let slot_reused = vecs.layers[&handle_late].ids[&ItemId(2)];
    assert_eq!(slot_reused, slot_a);
    assert!(vecs.layers[&handle_late].items[slot_reused as usize].as_ref().unwrap().derived(0, [0, 0]).is_none(),
        "stale bake after slot reuse must be rejected");

    let c1 = shape(1, [10., 10., 40., 40.], [0.1, 0.2, 0.9, 1.]);
    let c2_off = shape(2, [500., 10., 540., 40.], [0.2, 0.8, 0.2, 1.]);
    let s1 = shape(3, [80., 80., 110., 110.], [0.9, 0.5, 0.1, 1.]);
    let obj_tree = VectorObject::from_records(vec![c1, c2_off, s1]);
    let (obj_tree, gid) = obj_tree.group_items(&std::collections::BTreeSet::from([ItemId(1), ItemId(2)])).unwrap();
    let obj_tree = obj_tree.set_group_opacity(gid, 0.75).unwrap();
    let obj_tree = obj_tree
        .set_item_steps(
            gid,
            Some(Arc::new(StepList::new(vec![
                StepEntry::Paint(PaintEntry::Stroke(Stroke::new(paint([1., 0., 0., 1.]), 4.))),
                StepEntry::Contents { unknown: None },
            ]))),
        )
        .unwrap();

    let obj_edit_sib = obj_tree
        .transform_items(&std::collections::BTreeSet::from([ItemId(3)]), translation([5., 0.]), false)
        .unwrap();
    let sib_damage = edit_damage(&obj_tree, &obj_edit_sib);
    assert!(!sib_damage.is_empty());
    assert!(sib_damage.iter().all(|b| !overlaps(*b, [10., 10., 40., 40.])),
        "editing an unrelated sibling must not damage untouched group: {sib_damage:?}");

    let obj_edit_off = obj_tree
        .transform_items(&std::collections::BTreeSet::from([ItemId(2)]), translation([20., 0.]), false)
        .unwrap();
    let off_damage = edit_damage(&obj_tree, &obj_edit_off);
    assert!(off_damage.iter().any(|b| overlaps(*b, [10., 10., 40., 40.])),
        "editing an off-window child inside a stepped group must damage the visible group: {off_damage:?}");

    let img_src = layer_core::color::source::rgba8_source([32, 32], |x, y| {
        if (6..26).contains(&x) && (6..26).contains(&y) { [0, 80, 240, 255] } else { [0, 0, 0, 0] }
    });
    let story = Story::plain(
        "Z",
        FontDescriptor::new(vec!["Sans".into()]),
        CharStyle::default(),
        ParagraphStyle::default(),
        WritingMode::HorizontalTb,
    )
    .unwrap();
    let frame = Frame::point();
    let result = TextResult {
        consumed: TextRange { start: 0, len: 1 },
        faces: vec![ActualFace {
            descriptor: story.fonts[0].clone(),
            axes: Box::default(),
            synthesis: 0,
            reason: MatchReason::Exact,
        }]
        .into(),
        fragments: vec![ResultFragment {
            source: ResultRef { base: TextRange { start: 0, len: 1 }, aux: None },
            origin: [0., 32.],
            tangent: [1., 0.],
            ascent: 32.,
            descent: 0.,
            row: 0,
            region: 0,
        }]
        .into(),
        clusters: vec![ResultCluster {
            fragment: 0,
            source: ResultRef { base: TextRange { start: 0, len: 1 }, aux: None },
            primary_face: Some(0),
            bidi_level: 0,
            origin: [0., 32.],
            advance: [32., 0.],
            stops: vec![
                CaretStop { offset: 0, caret: [0., 32.], affinity: CaretAffinity::Downstream },
                CaretStop { offset: 1, caret: [32., 32.], affinity: CaretAffinity::Upstream },
            ]
            .into(),
        }]
        .into(),
        playback: TextPlayback {
            stamp: ResultStamp {
                mode: ResultMode::SourcePixels,
                composer: "test".into(),
                shaper: "test".into(),
                unicode: "15.1".into(),
                data_hash: None,
            },
            outlines: Box::default(),
            instances: Box::default(),
            ink: vec![ResultDraw::Image {
                media_key: 0,
                transform: Affine64([1., 0., 0., 1., 16., 16.]),
                sampling: ImageSampling::Linear,
                cluster: None,
                glyph: None,
            }]
            .into(),
            silhouette: vec![CoverageRef::Image(0)].into(),
        },
        fit: 1.,
        hints: Box::default(),
        unknown_ignorable: Box::default(),
    };
    let (obj_wf, tid) = VectorObject::default()
        .with_text(&story, &frame, &result, &[layer_core::authored::Image::new(img_src)], Affine64::default())
        .unwrap();
    let (obj_wf, gid_wf) = obj_wf.group_items(&std::collections::BTreeSet::from([tid])).unwrap();
    let obj_wf = obj_wf
        .set_group_opacity(gid_wf, 0.8)
        .unwrap()
        .set_item_steps(
            gid_wf,
            Some(Arc::new(StepList::new(vec![
                StepEntry::Paint(PaintEntry::Stroke(Stroke::new(paint([0.9, 0.15, 0.1, 1.]), 6.))),
                StepEntry::Contents { unknown: None },
            ]))),
        )
        .unwrap()
        .with_transform(Affine64([-1.0, 0.25, 0.15, 0.9, 130., 12.]))
        .unwrap();
    let extent = [160u32, 128u32];
    let artwork = layer_core::authored::Artwork::new(extent).unwrap();
    let mut editor = layer_core::Editor::new(layer_core::Document::from_artwork(artwork).unwrap());
    let (layer, edit) = editor.document().create_vector_layer_edit("ShearFlip", obj_wf, None, 0).unwrap();
    editor.perform(edit).unwrap();

    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready_images(&mut r, packet(editor.document().scene(), extent));
    let shown_1x = display(&r);
    let exact_1x = native(&mut r, editor.document());
    assert!(max_error(&shown_1x, &exact_1x) < HALF_FLOAT_ROUNDING);
    assert!(exact_1x.iter().any(|p| p[0] > 0.5 && p[3] > 0.7), "sheared/flipped red stroke visible");
    assert!(exact_1x.iter().any(|p| p[2] > 0.5 && p[0] < 0.1 && p[3] > 0.7), "sheared/flipped blue image visible");

    for zoom in [0.5f32, 4.0f32] {
        let view = layer_render::ViewState {
            width_px: 160,
            height_px: 128,
            document_to_surface: [zoom, 0., 0., zoom, 80. - 80. * zoom, 64. - 64. * zoom],
        };
        submit_ready_images(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
        assert!(r.display_published(), "zoom {zoom} must publish");
    }

    let snap_gpu = r.snapshot_gpu();
    let scene_snap = Arc::new(editor.document().scene().snapshot());
    let mut snapshot = snap_gpu
        .capture_scene(scene_snap, layer_core::SceneScope::All, CaptureControl::default())
        .unwrap();
    let mut banded: Vec<[f32; 4]> = Vec::with_capacity((extent[0] * extent[1]) as usize);
    let mut row = 0u32;
    while row < extent[1] {
        let (count, pixels) = pollster::block_on(snapshot.read_window_band_async([0, 0, extent[0], extent[1]], row)).unwrap();
        assert!(count > 0);
        banded.extend_from_slice(&pixels);
        row += count;
    }
    assert_eq!(banded.len(), exact_1x.len());
    assert!(max_error(&banded, &exact_1x) < HALF_FLOAT_ROUNDING, "banded snapshot must match whole native capture");

    let cancel = AtomicBool::new(false);
    let mut cap1 = editor.capture(1, Default::default()).unwrap();
    assert_eq!(snap_gpu.capture_vector_fallbacks(&mut cap1, &cancel), VectorFallbackCapture::CarryOn);
    let renders1 = snap_gpu.vector_fallback_renders();
    let mut cap1_again = editor.capture(1, Default::default()).unwrap();
    assert_eq!(snap_gpu.capture_vector_fallbacks(&mut cap1_again, &cancel), VectorFallbackCapture::CarryOn);
    assert_eq!(snap_gpu.vector_fallback_renders(), renders1, "fallback cache must hit on identical object");

    let shifted = editor
        .document()
        .scene()
        .vector_layer(layer)
        .unwrap()
        .with_transform(Affine64([-1.0, 0.25, 0.15, 0.9, 100., 28.]))
        .unwrap();
    editor.perform(editor.document().vector_object_edit(layer, shifted).unwrap()).unwrap();
    let mut cap2 = editor.capture(2, Default::default()).unwrap();
    assert_eq!(snap_gpu.capture_vector_fallbacks(&mut cap2, &cancel), VectorFallbackCapture::CarryOn);
    assert_eq!(snap_gpu.vector_fallback_renders(), renders1 + 1, "changing W must miss fallback cache");

    editor.undo().unwrap();
    let after_undo = native(&mut r, editor.document());
    assert!(max_error(&after_undo, &exact_1x) < HALF_FLOAT_ROUNDING, "undo must restore exact rendering");
}

fn block_letter(side: f64, rgba: [f32; 4]) -> (layer_core::authored::text::Story, layer_core::authored::text::Frame, layer_core::authored::text::TextResult) {
    use layer_core::authored::text::*;
    let story = Story::plain(
        "T",
        FontDescriptor::new(vec!["Sans".into()]),
        CharStyle::default(),
        ParagraphStyle::default(),
        WritingMode::HorizontalTb,
    )
    .unwrap();
    let frame = Frame::point();
    let glyph = TextOutline {
        rule: FillRule::NonZero,
        contours: vec![OutlineContour {
            start: [0., 0.],
            segments: vec![
                OutlineSegment::Line([side as f32, 0.]),
                OutlineSegment::Line([side as f32; 2]),
                OutlineSegment::Line([0., side as f32]),
                OutlineSegment::Line([0., 0.]),
            ]
            .into(),
        }]
        .into(),
    };
    let result = TextResult {
        consumed: TextRange { start: 0, len: 1 },
        faces: vec![ActualFace {
            descriptor: story.fonts[0].clone(),
            axes: Box::default(),
            synthesis: 0,
            reason: MatchReason::Exact,
        }]
        .into(),
        fragments: vec![ResultFragment {
            source: ResultRef { base: TextRange { start: 0, len: 1 }, aux: None },
            origin: [0., side],
            tangent: [1., 0.],
            ascent: side,
            descent: 0.,
            row: 0,
            region: 0,
        }]
        .into(),
        clusters: vec![ResultCluster {
            fragment: 0,
            source: ResultRef { base: TextRange { start: 0, len: 1 }, aux: None },
            primary_face: Some(0),
            bidi_level: 0,
            origin: [0., side],
            advance: [side, 0.],
            stops: vec![
                CaretStop { offset: 0, caret: [0., side], affinity: CaretAffinity::Downstream },
                CaretStop { offset: 1, caret: [side, side], affinity: CaretAffinity::Upstream },
            ]
            .into(),
        }]
        .into(),
        playback: TextPlayback {
            stamp: ResultStamp {
                mode: ResultMode::Native,
                composer: "test".into(),
                shaper: "test".into(),
                unicode: "15.1".into(),
                data_hash: None,
            },
            outlines: vec![glyph].into(),
            instances: vec![ResultInstance {
                outline: 0,
                transform: Affine64::default(),
                cluster: Some(0),
                glyph: None,
            }]
            .into(),
            ink: vec![ResultDraw::Shape {
                coverage: vec![CoverageRef::Instance(0)].into(),
                paints: Arc::new(Style::new(vec![PaintEntry::Fill(Fill {
                    paint: paint(rgba),
                    unknown: None,
                })])),
            }]
            .into(),
            silhouette: vec![CoverageRef::Instance(0)].into(),
        },
        fit: 1.,
        hints: Box::default(),
        unknown_ignorable: Box::default(),
    };
    (story, frame, result)
}

#[test]
fn live_motion_whole_text_group_and_child_under_cut_opacity_and_interleaved() {

    let extent = [256u32, 256u32];
    let view = layer_render::ViewState { width_px: 256, height_px: 256, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let (st, fr, res) = block_letter(32., [0.9, 0.15, 0.1, 1.]);
    let (obj_t, tid) = VectorObject::default()
        .with_text(&st, &fr, &res, &[], Affine64([1., 0., 0., 1., 30., 30.]))
        .unwrap();
    let obj_t = obj_t.insert_back(vec![shape(10, [10., 10., 220., 220.], [0.2, 0.7, 0.2, 1.])]);
    let artwork_t = layer_core::authored::Artwork::new(extent).unwrap();
    let mut editor_t = layer_core::Editor::new(layer_core::Document::from_artwork(artwork_t).unwrap());
    let (layer_t, edit_t) = editor_t.document().create_vector_layer_edit("TextDrag", obj_t, None, 0).unwrap();
    editor_t.perform(edit_t).unwrap();
    let mut rt = WgpuRasterizer::new_native_headless(editor_t.document().composition().color).unwrap();
    submit_ready(&mut rt, FramePacket { view, ..packet(editor_t.document().scene(), extent) });
    let sel_t = Arc::new(std::collections::BTreeSet::from([tid]));
    rt.set_vector_selection(Some(&layer_core::authored::VectorItemSelection { layer: layer_t, items: sel_t.clone() }));
    submit_ready(&mut rt, FramePacket { view, composite_all: false, ..packet(editor_t.document().scene(), extent) });
    let off1 = translation([40., 20.]);
    rt.set_vector_motion(Some(layer_render::VectorMotion { owner: layer_t, items: sel_t.clone(), transform: off1 }));
    submit_ready(&mut rt, FramePacket { view, composite_all: false, ..packet(editor_t.document().scene(), extent) });
    let rev1 = rt.display_motion().expect("whole text drag uses split presentation").3;
    let off2 = translation([80., 50.]);
    rt.set_vector_motion(Some(layer_render::VectorMotion { owner: layer_t, items: sel_t.clone(), transform: off2 }));
    submit_ready(&mut rt, FramePacket { view, composite_all: false, ..packet(editor_t.document().scene(), extent) });
    let rev2 = rt.display_motion().unwrap().3;
    assert_eq!(rev1, rev2, "whole text drag must reuse the baked picture without re-deriving");
    let during_text = presented(&rt, view);
    let moved_t = editor_t.document().scene().vector_layer(layer_t).unwrap().transform_items(&sel_t, off2, false).unwrap();
    editor_t.perform(editor_t.document().vector_object_edit(layer_t, moved_t).unwrap()).unwrap();
    rt.set_vector_motion(None);
    rt.set_vector_selection(None);
    submit_ready(&mut rt, FramePacket { view, composite_all: true, ..packet(editor_t.document().scene(), extent) });
    let after_text = presented(&rt, view);
    let err_t = during_text.iter().zip(&after_text).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
    assert!(err_t <= 2, "whole text drag differs from after release by {err_t}");

    for (label, upper_blend, split) in [
        ("presented", None, true),
        ("composed", Some(layer_core::LayerBlend::Multiply), false),
    ] {
        let top_static = shape(1, [110., 70., 130., 100.], [0.1, 0.2, 0.95, 1.]);
        let child_move = shape(2, [40., 60., 90., 110.], [1., 0., 0., 0.5]);
        let child_stay = shape(3, [85., 60., 135., 110.], [1., 0., 0., 0.5]);
        let back_static = shape(4, [20., 40., 220., 180.], [0.0, 0.0, 0.0, 0.0]);
        let base_obj = VectorObject::from_records(vec![top_static, child_move, child_stay, back_static]);
        let (base_obj, gid) = base_obj.group_items(&std::collections::BTreeSet::from([ItemId(2), ItemId(3)])).unwrap();
        let cut_geo = PathGeometry::new(vec![Subpath::new(
            &[[40., 40.], [140., 40.], [140., 140.], [40., 140.]].map(Anchor::corner),
            true,
        )])
        .unwrap();
        let base_obj = base_obj
            .set_group_opacity(gid, 0.5)
            .unwrap()
            .set_item_clip(gid, Some(Arc::new((cut_geo, FillRule::NonZero))))
            .unwrap();

        let artwork = layer_core::authored::Artwork::new(extent).unwrap();
        let mut editor = layer_core::Editor::new(layer_core::Document::from_artwork(artwork).unwrap());
        let (layer, edit) = editor.document().create_vector_layer_edit("ChildInGroup", base_obj, None, 0).unwrap();
        editor.perform(edit).unwrap();
        if let Some(blend) = upper_blend {
            let cover = VectorObject::from_records(vec![shape(20, [200., 200., 220., 220.], [0.85, 0.85, 0.85, 1.])]);
            let (upper, edit_u) = editor.document().create_vector_layer_edit("Upper", cover, None, 0).unwrap();
            editor.perform(edit_u).unwrap();
            let mut occ = editor.document().scene().occurrence(upper).unwrap().clone();
            occ.blend = blend;
            editor.perform(layer_core::Edit::Occurrence(
                layer_core::RecordChange::replace(&editor.document().artwork.occurrences, upper, Some(occ)).unwrap(),
            ))
            .unwrap();
        }
        let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
        submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
        let before_px = if split {
            presented(&r, view).into_iter().map(|v| f32::from(v) / 255.).collect::<Vec<_>>()
        } else {
            display(&r).into_iter().flatten().collect::<Vec<_>>()
        };

        let child_sel = Arc::new(std::collections::BTreeSet::from([ItemId(2)]));
        r.set_vector_selection(Some(&layer_core::authored::VectorItemSelection { layer, items: child_sel.clone() }));
        submit_ready(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
        let shift = translation([65., 0.]);
        r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: child_sel.clone(), transform: shift }));
        submit_ready(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
        assert_eq!(r.display_motion().is_some(), split, "{label}: route selection");

        if !split {
            let disp = display(&r);
            let overlap = disp[85 * 256 + 107];
            assert!((overlap[3] - 0.375).abs() < 0.02, "{label}: child overlap under 0.5 group must stay 0.375 not 0.4375: {overlap:?}");
            let outside_cut = disp[85 * 256 + 148];
            assert!(outside_cut[0] < 0.02, "{label}: fixed parent cut must clip moved child at x=140: {outside_cut:?}");
            let above_px = disp[85 * 256 + 120];
            assert!(above_px[2] > 0.5, "{label}: static shape above group stays on top: {above_px:?}");
        }

        let during_drag = if split {
            presented(&r, view).into_iter().map(|v| f32::from(v) / 255.).collect::<Vec<_>>()
        } else {
            display(&r).into_iter().flatten().collect::<Vec<_>>()
        };

        r.set_vector_motion(None);
        submit_ready(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
        let after_cancel = if split {
            presented(&r, view).into_iter().map(|v| f32::from(v) / 255.).collect::<Vec<_>>()
        } else {
            display(&r).into_iter().flatten().collect::<Vec<_>>()
        };
        let cancel_err = before_px.iter().zip(&after_cancel).map(|(a, b)| (a - b).abs()).fold(0., f32::max);
        assert!(cancel_err <= 2.5 / 255., "{label}: cancel must restore pre-drag pixels (err {cancel_err})");

        let committed = editor.document().scene().vector_layer(layer).unwrap().transform_items(&child_sel, shift, false).unwrap();
        editor.perform(editor.document().vector_object_edit(layer, committed).unwrap()).unwrap();
        r.set_vector_selection(None);
        submit_ready(&mut r, FramePacket { view, composite_all: true, ..packet(editor.document().scene(), extent) });
        let after_release = if split {
            presented(&r, view).into_iter().map(|v| f32::from(v) / 255.).collect::<Vec<_>>()
        } else {
            display(&r).into_iter().flatten().collect::<Vec<_>>()
        };
        let tol = if split { 2.5 / 255. } else { HALF_FLOAT_ROUNDING };
        let err = during_drag.iter().zip(&after_release).map(|(a, b)| (a - b).abs()).fold(0., f32::max);
        assert!(err <= tol, "{label}: child drag in cut+opacity group differs from commit by {err}");
    }

    let turned = |x: f64, y: f64| Affine64([0.96, 0.28, -0.28, 0.96, x, y]);
    for ((label, upper_blend, split), (arrangement, copies_layer)) in [("presented", None, true), ("composed", Some(layer_core::LayerBlend::Multiply), false)].into_iter().flat_map(|route| {
        [("loose", false), ("turned layer", false), ("in a turned group", false), ("in a see-through group", true), ("beside a see-through group", false)].map(|arrangement| (route, arrangement))
    }) {
        let label = format!("{label}, {arrangement}");
        let mut object = VectorObject::from_records(vec![shape(40, [50., 70., 190., 130.], [0.1, 0.2, 0.9, 1.])]);
        let mut texts = Vec::new();
        for (at, color) in [([60., 80.], [0.9, 0.1, 0.1, 1.]), ([84., 88.], [0.1, 0.8, 0.1, 1.]), ([106., 76.], [0.9, 0.8, 0.1, 0.6])] {
            let (story, frame, result) = block_letter(32., color);
            let (next, id) = object.with_text(&story, &frame, &result, &[], translation(at)).unwrap();
            object = next;
            texts.push(id);
        }
        let mut items = std::collections::BTreeSet::from([texts[0], texts[2]]);
        if arrangement == "turned layer" {
            object = object.with_transform(turned(30., -20.)).unwrap();
        } else if arrangement != "loose" {
            let beside = arrangement == "beside a see-through group";
            let (grouped, group) = object.group_items(&texts[if beside { 1 } else { 0 }..].iter().copied().collect()).unwrap();
            object = grouped.transform_items(&[group].into(), turned(30., -20.), true).unwrap();
            if arrangement != "in a turned group" { object = object.set_group_opacity(group, 0.5).unwrap(); }
            if beside { items = [group, ItemId(40)].into(); }
        }
        let artwork = layer_core::authored::Artwork::new(extent).unwrap();
        let mut editor = layer_core::Editor::new(layer_core::Document::from_artwork(artwork).unwrap());
        let (layer, edit) = editor.document().create_vector_layer_edit("Scattered", object.clone(), None, 0).unwrap();
        editor.perform(edit).unwrap();
        if let Some(blend) = upper_blend {
            let cover = VectorObject::from_records(vec![shape(50, [20., 20., 230., 210.], [0.85, 0.75, 0.55, 0.6])]);
            let (upper, edit) = editor.document().create_vector_layer_edit("Upper", cover, None, 0).unwrap();
            editor.perform(edit).unwrap();
            let mut occurrence = editor.document().scene().occurrence(upper).unwrap().clone();
            occurrence.blend = blend;
            editor.perform(layer_core::Edit::Occurrence(layer_core::RecordChange::replace(&editor.document().artwork.occurrences, upper, Some(occurrence)).unwrap())).unwrap();
        }
        let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
        let shown = |r: &WgpuRasterizer| -> Vec<f32> {
            if split { presented(r, view).into_iter().map(|v| f32::from(v) / 255.).collect() } else { display(r).into_iter().flatten().collect() }
        };
        let items = Arc::new(items);
        submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
        r.set_vector_selection(Some(&layer_core::authored::VectorItemSelection { layer, items: items.clone() }));
        let shift = translation([40.3, 12.6]);
        for transform in [translation([9., -7.5]), shift] {
            r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform }));
            submit_ready(&mut r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
        }
        assert_eq!(r.display_motion().is_some(), split, "{label}: route selection");
        let drawn = r.vector_motion_rebuilt.as_ref().and_then(|motion| motion.layer.as_ref()).expect("scattered shapes are drawn again");
        assert_eq!(!drawn.same_root(&object), copies_layer, "{label}: a plain shift draws from the layer as it is");
        let during_drag = shown(&r);
        let moved = object.transform_items(&items, object.layer_to_local_delta(shift), false).unwrap();
        editor.perform(editor.document().vector_object_edit(layer, moved).unwrap()).unwrap();
        r.set_vector_motion(None);
        r.set_vector_selection(None);
        submit_ready(&mut r, FramePacket { view, composite_all: true, ..packet(editor.document().scene(), extent) });
        let error = during_drag.iter().zip(shown(&r)).map(|(a, b)| (a - b).abs()).fold(0., f32::max);
        assert!(error <= if split { 2.5 / 255. } else { HALF_FLOAT_ROUNDING }, "{label}: scattered shapes differ from the finished move by {error}");
    }
}

fn make_image_text_object(
    image: layer_core::authored::Image,
    sampling: layer_core::authored::text::ImageSampling,
) -> (VectorObject, ItemId) {
    use layer_core::authored::text::*;
    let story = Story::plain(
        "P",
        FontDescriptor::new(vec!["Sans".into()]),
        CharStyle::default(),
        ParagraphStyle::default(),
        WritingMode::HorizontalTb,
    )
    .unwrap();
    let frame = Frame::point();
    let result = TextResult {
        consumed: TextRange { start: 0, len: 1 },
        faces: vec![ActualFace {
            descriptor: story.fonts[0].clone(),
            axes: Box::default(),
            synthesis: 0,
            reason: MatchReason::Exact,
        }]
        .into(),
        fragments: vec![ResultFragment {
            source: ResultRef { base: TextRange { start: 0, len: 1 }, aux: None },
            origin: [0., 32.],
            tangent: [1., 0.],
            ascent: 32.,
            descent: 0.,
            row: 0,
            region: 0,
        }]
        .into(),
        clusters: vec![ResultCluster {
            fragment: 0,
            source: ResultRef { base: TextRange { start: 0, len: 1 }, aux: None },
            primary_face: Some(0),
            bidi_level: 0,
            origin: [0., 32.],
            advance: [32., 0.],
            stops: vec![
                CaretStop { offset: 0, caret: [0., 32.], affinity: CaretAffinity::Downstream },
                CaretStop { offset: 1, caret: [32., 32.], affinity: CaretAffinity::Upstream },
            ]
            .into(),
        }]
        .into(),
        playback: TextPlayback {
            stamp: ResultStamp {
                mode: ResultMode::SourcePixels,
                composer: "test".into(),
                shaper: "test".into(),
                unicode: "15.1".into(),
                data_hash: None,
            },
            outlines: Box::default(),
            instances: Box::default(),
            ink: vec![ResultDraw::Image {
                media_key: 0,
                transform: Affine64::default(),
                sampling,
                cluster: None,
                glyph: None,
            }]
            .into(),
            silhouette: vec![CoverageRef::Image(0)].into(),
        },
        fit: 1.,
        hints: Box::default(),
        unknown_ignorable: Box::default(),
    };
    VectorObject::default()
        .with_text(&story, &frame, &result, &[image], Affine64::default())
        .unwrap()
}

#[test]
fn large_6000x8000_picture_in_text_renders_thumbnail_10pct_and_drag_within_16mb() {
    use layer_core::authored::{Image, text::ImageSampling};
    use layer_core::color::source::{SourceImage, rgba8_source};
    use layer_render::ThumbnailTarget;

    let extent = [6000u32, 8000u32];
    let tile_of = |rgba: [u8; 4]| {
        let one = rgba8_source([PAGE_SIZE, PAGE_SIZE], move |_, _| rgba);
        (one.interpretation.clone(), one.tiles[&[0, 0]].clone())
    };
    let (interp, red_blob) = tile_of([240, 20, 20, 255]);
    let (_, green_blob) = tile_of([20, 230, 20, 255]);
    let (_, blue_blob) = tile_of([20, 40, 240, 255]);
    let (_, white_blob) = tile_of([245, 245, 245, 255]);
    let cols = extent[0].div_ceil(PAGE_SIZE);
    let rows = extent[1].div_ceil(PAGE_SIZE);
    let mut tiles = std::collections::BTreeMap::new();
    for py in 0..rows {
        for px in 0..cols {
            let blob = match (px < cols / 2, py < rows / 2) {
                (true, true) => red_blob.clone(),
                (false, true) => green_blob.clone(),
                (true, false) => blue_blob.clone(),
                (false, false) => white_blob.clone(),
            };
            tiles.insert([px, py], blob);
        }
    }
    let big_image = Image::new(Arc::new(SourceImage {
        extent,
        resolution: None,
        interpretation: interp,
        tiles,
    }));

    let (obj, tid) = make_image_text_object(big_image, ImageSampling::Linear);

    let artwork = layer_core::authored::Artwork::new(extent).unwrap();
    let mut editor = layer_core::Editor::new(layer_core::Document::from_artwork(artwork).unwrap());
    let (layer, edit) = editor.document().create_vector_layer_edit("BigPicText", obj, None, 0).unwrap();
    editor.perform(edit).unwrap();

    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    let view_10 = layer_render::ViewState {
        width_px: 600,
        height_px: 800,
        document_to_surface: [0.1, 0., 0., 0.1, 0., 0.],
    };
    submit_ready_images(&mut r, FramePacket { view: view_10, ..packet(editor.document().scene(), extent) });
    assert!(
        r.scene.as_ref().unwrap().vectors.source_array_bytes() <= 16 * 1024 * 1024,
        "source array memory must stay <= 16 MiB at 10%, got {}",
        r.scene.as_ref().unwrap().vectors.source_array_bytes()
    );
    let shown_10 = presented(&r, view_10);
    let px_at = |buf: &[u8], w: usize, x: usize, y: usize| -> [u8; 4] {
        let i = (y * w + x) * 4;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    };
    let tl = px_at(&shown_10, 600, 150, 200);
    let tr = px_at(&shown_10, 600, 450, 200);
    let bl = px_at(&shown_10, 600, 150, 600);
    let br = px_at(&shown_10, 600, 450, 600);
    assert!(tl[0] > 200 && tl[1] < 50 && tl[3] > 250, "10% top-left red: {tl:?}");
    assert!(tr[1] > 190 && tr[0] < 50 && tr[3] > 250, "10% top-right green: {tr:?}");
    assert!(bl[2] > 200 && bl[0] < 50 && bl[3] > 250, "10% bottom-left blue: {bl:?}");
    assert!(br[0] > 210 && br[1] > 210 && br[2] > 210 && br[3] > 250, "10% bottom-right white: {br:?}");

    let mut thumb_ready = false;
    for _ in 0..500 {
        if r.prepare_thumbnail_batch(ThumbnailTarget::Occurrence(layer)).unwrap().is_ready() {
            thumb_ready = true;
            break;
        }
        r.wait_idle().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(thumb_ready, "6000x8000 text thumbnail must succeed without SizeOverflow");
    r.request_thumbnail(77, ThumbnailTarget::Occurrence(layer)).unwrap();
    crate::test_support::complete(&r);
    let thumb = r.take_thumbnail().unwrap().unwrap();
    assert_eq!(thumb.request_id, 77);
    let thumb_px = |x: u32, y: u32| -> [u8; 4] {
        let o = (y * thumb.stride + x * 4) as usize;
        [thumb.bytes[o], thumb.bytes[o + 1], thumb.bytes[o + 2], thumb.bytes[o + 3]]
    };
    let ttl = thumb_px(10, 8);
    let tbr = thumb_px(22, 24);
    assert!(ttl[0] > 180 && ttl[1] < 80, "thumbnail top-left red: {ttl:?}");
    assert!(tbr[0] > 180 && tbr[1] > 180 && tbr[2] > 180, "thumbnail bottom-right white: {tbr:?}");

    let sel = Arc::new(std::collections::BTreeSet::from([tid]));
    r.set_vector_selection(Some(&layer_core::authored::VectorItemSelection { layer, items: sel.clone() }));
    submit_ready_images(&mut r, FramePacket { view: view_10, composite_all: false, ..packet(editor.document().scene(), extent) });
    r.set_vector_motion(Some(layer_render::VectorMotion {
        owner: layer,
        items: sel.clone(),
        transform: translation([1000., 1000.]),
    }));
    submit_ready_images(&mut r, FramePacket { view: view_10, composite_all: false, ..packet(editor.document().scene(), extent) });
    assert!(
        r.scene.as_ref().unwrap().vectors.source_array_bytes() <= 16 * 1024 * 1024,
        "source array memory must stay <= 16 MiB while dragged, got {}",
        r.scene.as_ref().unwrap().vectors.source_array_bytes()
    );
    let dragged = presented(&r, view_10);
    let moved_tl = px_at(&dragged, 600, 150, 200);
    assert!(moved_tl[0] > 200 && moved_tl[1] < 50 && moved_tl[3] > 250, "dragged 6000x8000 red quadrant: {moved_tl:?}");
    let vacated = px_at(&dragged, 600, 20, 20);
    assert!(vacated[0] > 240 && vacated[1] > 240 && vacated[2] > 240, "dragged away from top-left corner reveals paper: {vacated:?}");

    let view_25 = layer_render::ViewState {
        width_px: 1500,
        height_px: 2000,
        document_to_surface: [0.25, 0., 0., 0.25, 0., 0.],
    };
    r.set_vector_motion(None);
    r.set_vector_selection(None);
    submit_ready_images(&mut r, FramePacket { view: view_25, composite_all: true, ..packet(editor.document().scene(), extent) });
    assert!(
        r.scene.as_ref().unwrap().vectors.source_array_bytes() <= 16 * 1024 * 1024,
        "source array memory must stay <= 16 MiB even with >16 level-2 pages, got {}",
        r.scene.as_ref().unwrap().vectors.source_array_bytes()
    );
}

#[test]
fn thin_letters_picture_at_25pct_matches_image_layer() {
    use layer_core::authored::{Image, ImageObject, text::ImageSampling};
    use layer_core::color::source::rgba8_source;

    let extent = [1024u32, 1024u32];
    let src = rgba8_source(extent, |x, y| {
        let on_v = (x % 32 == 3) && (128..896).contains(&y);
        let on_h = (y % 48 == 7) && (128..896).contains(&x);
        if on_v || on_h {
            [255, 255, 255, 255]
        } else {
            [16, 16, 20, 255]
        }
    });
    let image = Image::new(src);

    let view_25 = layer_render::ViewState {
        width_px: 256,
        height_px: 256,
        document_to_surface: [0.25, 0., 0., 0.25, 0., 0.],
    };

    let artwork_img = layer_core::authored::Artwork::new(extent).unwrap();
    let mut editor_img = layer_core::Editor::new(layer_core::Document::from_artwork(artwork_img).unwrap());
    let (img_layer, edit_img) = editor_img
        .document()
        .create_object_layer_edit("ImgRef", ImageObject::new(image.clone()), None, 0)
        .unwrap();
    editor_img.perform(edit_img).unwrap();
    let mut r_img = WgpuRasterizer::new_native_headless(editor_img.document().composition().color).unwrap();
    submit_ready_images(&mut r_img, FramePacket { view: view_25, ..packet(editor_img.document().scene(), extent) });
    let img_exact_px = presented(&r_img, view_25);
    r_img.moving_layer = Some(img_layer);
    submit_ready_images(&mut r_img, FramePacket { view: view_25, composite_all: true, ..packet(editor_img.document().scene(), extent) });
    let img_mip_px = presented(&r_img, view_25);

    let (obj, _) = make_image_text_object(image, ImageSampling::Linear);
    let artwork_vec = layer_core::authored::Artwork::new(extent).unwrap();
    let mut editor_vec = layer_core::Editor::new(layer_core::Document::from_artwork(artwork_vec).unwrap());
    let (_, edit_vec) = editor_vec.document().create_vector_layer_edit("VecThin", obj, None, 0).unwrap();
    editor_vec.perform(edit_vec).unwrap();
    let mut r_vec = WgpuRasterizer::new_native_headless(editor_vec.document().composition().color).unwrap();
    submit_ready_images(&mut r_vec, FramePacket { view: view_25, ..packet(editor_vec.document().scene(), extent) });
    let vec_px = presented(&r_vec, view_25);

    assert!(
        r_vec.scene.as_ref().unwrap().vectors.source_array_bytes() <= 16 * 1024 * 1024,
        "source array must stay <= 16 MiB, got {}",
        r_vec.scene.as_ref().unwrap().vectors.source_array_bytes()
    );
    let line_col = 32usize;
    let mut unbroken_v = 0usize;
    for y in 40..216 {
        let i = (y * 256 + line_col) * 4;
        if vec_px[i] > 60 && vec_px[i] < 220 {
            unbroken_v += 1;
        }
    }
    assert!(unbroken_v > 150, "thin 1px vertical letter stroke at 25% must survive smoothly without breaking: {unbroken_v}/176");
    let line_row = 37usize;
    let mut unbroken_h = 0usize;
    for x in 40..216 {
        let i = (line_row * 256 + x) * 4;
        if vec_px[i] > 60 && vec_px[i] < 220 {
            unbroken_h += 1;
        }
    }
    assert!(unbroken_h > 150, "thin 1px horizontal letter stroke at 25% must survive smoothly without breaking: {unbroken_h}/176");
    let max_mip_diff = img_mip_px.iter().zip(&vec_px).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
    assert!(max_mip_diff <= 2, "25% thin letters in text must match image layer reduced pages (max={max_mip_diff})");
    let avg_linear = |buf: &[u8]| {
        buf.as_chunks::<4>()
            .0
            .iter()
            .map(|p| f64::from(layer_core::color::srgb_decode(f32::from(p[0]) / 255.)))
            .sum::<f64>()
            / (buf.len() / 4) as f64
    };
    assert!(
        (avg_linear(&img_exact_px) - avg_linear(&vec_px)).abs() < 0.01,
        "overall linear brightness matches stationary image layer: img={} vec={}",
        avg_linear(&img_exact_px),
        avg_linear(&vec_px)
    );
}

#[test]
fn only_a_gradient_waits_for_the_rich_pipeline_behind_the_earlier_picture() {
    use layer_core::authored::text::*;
    let (extent, rect) = ([1024, 64], [776., 8., 824., 56.]);
    let (mut editor, layer) = document(extent, vec![shape(1, rect, [0., 1., 0., 1.])]);
    let plain = editor.document().clone();
    let Record::Path(mut path) = shape(1, rect, [1.; 4]) else { unreachable!() };
    let stops = [(0., [1., 0., 0., 1.]), (1., [0., 0., 1., 1.])].map(|(at, rgba)| (at, RgbColor::new(Default::default(), rgba).unwrap()));
    let gradient = Gradient { kind: GradientKind::Linear { start: [0.; 2], end: [1., 0.] }, box_mode: GradientBox::Item, spread: GradientSpread::Pad,
        mix: GradientMix::Linear, transform: Default::default(), stops: stops.into() };
    path.style = Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::Gradient { gradient: Arc::new(gradient), unknown: None }, unknown: None })]));
    editor.perform(plain.vector_object_edit(layer, VectorObject::from_records(vec![Record::Path(path)])).unwrap()).unwrap();
    let rich_grad = editor.document().clone();

    let mut ink_stroke = Stroke::new(paint([1., 0., 0., 1.]), 48.);
    ink_stroke.cap = Cap::Round;
    ink_stroke.join = Join::Round;
    ink_stroke.ink_profile = Some(Arc::new(InkProfile::new(vec![
        InkStop { segment: 0, t: 0., rgba: [1., 0., 0., 1.], flow: 1. },
        InkStop { segment: 0, t: 1., rgba: [0., 0., 1., 1.], flow: 1. },
    ]).unwrap()));
    let marked_path = PathItem::new(
        ItemId(1),
        Arc::new(PathGeometry::new(vec![Subpath::new(&[[776., 32.], [824., 32.]].map(Anchor::corner), false)]).unwrap()),
        Arc::new(Style::new(vec![PaintEntry::Stroke(ink_stroke)])),
    );
    editor.perform(editor.document().vector_object_edit(layer, VectorObject::from_records(vec![Record::Path(marked_path.clone())])).unwrap()).unwrap();
    let rich_ink = editor.document().clone();

    let mut bent_group = GroupItem::new(ItemId(2));
    bent_group.steps = Some(Arc::new(StepList::new(vec![
        StepEntry::Map { op: Arc::new(StepOp::Bend { style: 1, vertical: false, bend: 0.15, hd: 0., vd: 0., rect: [760., 8., 80., 48.] }), unknown: None },
        StepEntry::Contents { unknown: None },
    ])));
    editor.perform(editor.document().vector_object_edit(layer, VectorObject::from_records(vec![Record::Group(bent_group), Record::Path(marked_path.clone()), Record::End])).unwrap()).unwrap();
    let rich_bent_ink = editor.document().clone();

    let reference = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    for rich in [&rich_grad, &rich_ink, &rich_bent_ink] {
        for first in [&plain, rich] {
            let mut r = crate::test_support::staged_renderer(&reference, Default::default());
            r.shader_idle(true, false);
            crate::test_support::start_up(&mut r, first, &layer_core::default_brush(layer_core::DefaultBrushPreset::GPen), false);
            let earlier = std::ptr::eq(first, &plain).then(|| { submit_ready(&mut r, packet(plain.scene(), extent)); display(&r) });
            assert!(!r.scene_pipelines.vector.pipeline_for(true).ready(), "plain paths and an opening drawing never require the rich pipeline");
            let frame = packet(rich.scene(), extent);
            let held = r.compilation.batch();
            for _ in 0..20 {
                r.poll_pending(frame.view).unwrap();
                if let std::task::Poll::Ready(result) = r.submit_when_ready(frame, None) { result.unwrap(); }
                r.wait_idle().unwrap();
                assert_eq!(r.presentation.showing.then(|| display(&r)), earlier);
            }
            assert_eq!(crate::compile::tests::demands(&r.compilation, startup::DOCUMENT), [r.scene_pipelines.vector.pipeline_for(true).identity()].into());
            drop(held);
            submit_ready(&mut r, frame);
            let pixels = display(&r);
            assert!(r.showing_whole_drawing() && pixels[32 * 1024 + 780][0] > 0.7 && pixels[32 * 1024 + 820][2] > 0.7,
                "showing={} left={:?} right={:?}", r.showing_whole_drawing(), pixels[32 * 1024 + 780], pixels[32 * 1024 + 820]);
        }
    }

    let mut r = crate::test_support::staged_renderer(&reference, Default::default());
    r.shader_idle(true, false);
    crate::test_support::start_up(&mut r, &plain, &layer_core::default_brush(layer_core::DefaultBrushPreset::GPen), false);
    let frame = FramePacket { composite_all: false, ..packet(plain.scene(), extent) };
    submit_ready(&mut r, packet(plain.scene(), extent));
    let items: Arc<std::collections::BTreeSet<ItemId>> = Arc::new([ItemId(1)].into_iter().collect());
    r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items, transform: translation([0.; 2]) }));
    submit_ready(&mut r, frame);
    assert!(!r.scene_pipelines.vector.pipeline_for(true).ready());
    r.set_vector_motion_paths(Some(Arc::from([marked_path])));
    let held = r.compilation.batch();
    for _ in 0..20 {
        r.poll_pending(frame.view).unwrap();
        if let std::task::Poll::Ready(result) = r.submit_when_ready(frame, None) { result.unwrap(); }
        r.wait_idle().unwrap();
        assert!(!r.scene_pipelines.vector.pipeline_for(true).ready());
    }
    assert_eq!(crate::compile::tests::demands(&r.compilation, startup::DOCUMENT), [r.scene_pipelines.vector.pipeline_for(true).identity()].into());
    drop(held);
    submit_ready(&mut r, frame);
    let shown = presented(&r, frame.view);
    let px = |x: usize| &shown[(32 * 1024 + x) * 4..(32 * 1024 + x) * 4 + 4];
    assert!(px(775)[0] > 240 && px(775)[2] < 20 && px(825)[2] > 240 && px(825)[0] < 20);
}

#[test]
fn gradients_boxes_hard_stops_spreads_radial_roots_and_wide_gamut() {
    use layer_core::authored::text::*;
    use layer_core::color::{RgbColor, RgbSpace};

    let srgb = |r, g, b, a| RgbColor::new(RgbSpace::Srgb, [r, g, b, a]).unwrap();
    let grad_paint = |g: Gradient| Paint::Gradient { gradient: Arc::new(g), unknown: None };
    let rect_geo = |x0: f64, y0: f64, x1: f64, y1: f64| {
        Arc::new(
            PathGeometry::new(vec![Subpath::new(
                &[[x0, y0], [x1, y0], [x1, y1], [x0, y1]].map(Anchor::corner),
                true,
            )])
            .unwrap(),
        )
    };
    let rect_outline = |x0: f32, y0: f32, x1: f32, y1: f32| TextOutline {
        rule: FillRule::NonZero,
        contours: vec![OutlineContour {
            start: [x0, y0],
            segments: vec![
                OutlineSegment::Line([x1, y0]),
                OutlineSegment::Line([x1, y1]),
                OutlineSegment::Line([x0, y1]),
                OutlineSegment::Line([x0, y0]),
            ]
            .into(),
        }]
        .into(),
    };

    let extent = [256u32, 256u32];
    let g_hard = Gradient {
        kind: GradientKind::Linear { start: [0., 0.], end: [1., 0.] },
        box_mode: GradientBox::Item,
        spread: GradientSpread::Pad,
        mix: GradientMix::Linear,
        transform: Affine64::default(),
        stops: vec![
            (0.2, srgb(1., 0., 0., 1.)),
            (0.5, srgb(1., 0., 0., 1.)),
            (0.5, srgb(0., 0., 1., 1.)),
            (0.8, srgb(0., 0., 1., 1.)),
        ]
        .into(),
    };
    let p_hard = Record::Path(PathItem::new(
        ItemId(1),
        rect_geo(0., 0., 100., 30.),
        Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: grad_paint(g_hard), unknown: None })])),
    ));

    let g_repeat = Gradient {
        kind: GradientKind::Linear { start: [40., 0.], end: [80., 0.] },
        box_mode: GradientBox::Absolute,
        spread: GradientSpread::Repeat,
        mix: GradientMix::Linear,
        transform: Affine64::default(),
        stops: vec![(0., srgb(0., 0., 0., 1.)), (1., srgb(1., 1., 1., 1.))].into(),
    };
    let p_repeat = Record::Path(PathItem::new(
        ItemId(2),
        rect_geo(0., 32., 120., 60.),
        Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: grad_paint(g_repeat), unknown: None })])),
    ));

    let g_reflect = Gradient {
        kind: GradientKind::Linear { start: [40., 0.], end: [80., 0.] },
        box_mode: GradientBox::Absolute,
        spread: GradientSpread::Reflect,
        mix: GradientMix::Linear,
        transform: Affine64::default(),
        stops: vec![(0., srgb(0., 0., 0., 1.)), (1., srgb(1., 1., 1., 1.))].into(),
    };
    let p_reflect = Record::Path(PathItem::new(
        ItemId(3),
        rect_geo(0., 62., 120., 90.),
        Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: grad_paint(g_reflect), unknown: None })])),
    ));

    let g_srgb_mix = Gradient {
        kind: GradientKind::Linear { start: [0., 0.], end: [1., 0.] },
        box_mode: GradientBox::Item,
        spread: GradientSpread::Pad,
        mix: GradientMix::Srgb,
        transform: Affine64::default(),
        stops: vec![(0., srgb(0., 0., 0., 1.)), (1., srgb(1., 1., 1., 1.))].into(),
    };
    let p_srgb_mix = Record::Path(PathItem::new(
        ItemId(4),
        rect_geo(0., 92., 100., 120.),
        Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: grad_paint(g_srgb_mix), unknown: None })])),
    ));

    let g_trans = Gradient {
        kind: GradientKind::Linear { start: [0., 0.], end: [1., 0.] },
        box_mode: GradientBox::Item,
        spread: GradientSpread::Pad,
        mix: GradientMix::Linear,
        transform: Affine64::default(),
        stops: vec![(0., srgb(1., 0., 0., 1.)), (1., srgb(0., 0., 1., 0.))].into(),
    };
    let p_trans = Record::Path(PathItem::new(
        ItemId(5),
        rect_geo(0., 122., 100., 150.),
        Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: grad_paint(g_trans), unknown: None })])),
    ));

    let zero_line_geo = Arc::new(
        PathGeometry::new(vec![Subpath::new(&[[10., 165.], [90., 165.]].map(Anchor::corner), false)]).unwrap(),
    );
    let g_zero = Gradient {
        kind: GradientKind::Linear { start: [0., 0.], end: [0., 1.] },
        box_mode: GradientBox::Item,
        spread: GradientSpread::Pad,
        mix: GradientMix::Linear,
        transform: Affine64::default(),
        stops: vec![(0., srgb(0., 1., 0., 1.)), (1., srgb(0., 0., 1., 1.))].into(),
    };
    let p_zero = Record::Path(PathItem::new(
        ItemId(6),
        zero_line_geo,
        Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke::new(grad_paint(g_zero), 10.))])),
    ));

    let g_cone = Gradient {
        kind: GradientKind::Radial { center0: [160., 60.], radius0: 0., center1: [220., 60.], radius1: 30. },
        box_mode: GradientBox::Absolute,
        spread: GradientSpread::Pad,
        mix: GradientMix::Linear,
        transform: Affine64::default(),
        stops: vec![(0., srgb(1., 0., 0., 1.)), (1., srgb(0., 1., 0., 1.))].into(),
    };
    let p_cone = Record::Path(PathItem::new(
        ItemId(7),
        rect_geo(128., 0., 256., 120.),
        Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: grad_paint(g_cone), unknown: None })])),
    ));

    let g_zero_poly = Gradient {
        kind: GradientKind::Radial { center0: [200., 180.], radius0: 40., center1: [170., 180.], radius1: 10. },
        box_mode: GradientBox::Absolute,
        spread: GradientSpread::Repeat,
        mix: GradientMix::Linear,
        transform: Affine64::default(),
        stops: vec![(0., srgb(0., 0., 0., 1.)), (1., srgb(1., 1., 1., 1.))].into(),
    };
    let p_zero_poly = Record::Path(PathItem::new(
        ItemId(8),
        rect_geo(128., 128., 256., 240.),
        Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: grad_paint(g_zero_poly), unknown: None })])),
    ));

    let g_r8_item = Gradient {
        kind: GradientKind::Linear { start: [0., 0.], end: [1., 0.] },
        box_mode: GradientBox::Item,
        spread: GradientSpread::Pad,
        mix: GradientMix::Linear,
        transform: Affine64::default(),
        stops: vec![(0., srgb(1., 0., 0., 1.)), (1., srgb(0., 0., 1., 1.))].into(),
    };
    let story = Story::plain(
        "AB",
        FontDescriptor::new(vec!["Sans".into()]),
        CharStyle::default(),
        ParagraphStyle::default(),
        WritingMode::HorizontalTb,
    )
    .unwrap();
    let frame = Frame::point();
    let result = TextResult {
        consumed: TextRange { start: 0, len: 2 },
        faces: vec![ActualFace {
            descriptor: story.fonts[0].clone(),
            axes: Box::default(),
            synthesis: 0,
            reason: MatchReason::Exact,
        }]
        .into(),
        fragments: vec![ResultFragment {
            source: ResultRef { base: TextRange { start: 0, len: 2 }, aux: None },
            origin: [0., 220.],
            tangent: [1., 0.],
            ascent: 20.,
            descent: 0.,
            row: 0,
            region: 0,
        }]
        .into(),
        clusters: vec![ResultCluster {
            fragment: 0,
            source: ResultRef { base: TextRange { start: 0, len: 2 }, aux: None },
            primary_face: Some(0),
            bidi_level: 0,
            origin: [0., 220.],
            advance: [120., 0.],
            stops: vec![
                CaretStop { offset: 0, caret: [0., 220.], affinity: CaretAffinity::Downstream },
                CaretStop { offset: 2, caret: [120., 220.], affinity: CaretAffinity::Upstream },
            ]
            .into(),
        }]
        .into(),
        playback: TextPlayback {
            stamp: ResultStamp {
                mode: ResultMode::Native,
                composer: "test".into(),
                shaper: "test".into(),
                unicode: "15.1".into(),
                data_hash: None,
            },
            outlines: vec![rect_outline(0., 190., 40., 240.), rect_outline(80., 190., 120., 240.)].into(),
            instances: vec![
                ResultInstance { outline: 0, glyph: None, cluster: Some(0), transform: Affine64::default() },
                ResultInstance { outline: 1, glyph: None, cluster: Some(0), transform: Affine64::default() },
            ]
            .into(),
            ink: vec![ResultDraw::Shape {
                coverage: vec![CoverageRef::Instance(0)].into(),
                paints: Arc::new(Style::new(vec![PaintEntry::Fill(Fill {
                    paint: grad_paint(g_r8_item),
                    unknown: None,
                })])),
            }]
            .into(),
            silhouette: vec![CoverageRef::Instance(0), CoverageRef::Instance(1)].into(),
        },
        fit: 1.,
        hints: Box::default(),
        unknown_ignorable: Box::default(),
    };

    let obj = VectorObject::from_records(vec![p_hard, p_repeat, p_reflect, p_srgb_mix, p_trans, p_zero, p_cone, p_zero_poly]);
    let (obj, _) = obj.with_text(&story, &frame, &result, &[], Affine64::default()).unwrap();
    let artwork = layer_core::authored::Artwork::new(extent).unwrap();
    let mut editor = layer_core::Editor::new(layer_core::Document::from_artwork(artwork).unwrap());
    let (_, edit) = editor.document().create_vector_layer_edit("Grads", obj, None, 0).unwrap();
    editor.perform(edit).unwrap();

    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready_images(&mut r, packet(editor.document().scene(), extent));
    let exact = native(&mut r, editor.document());
    let px = |x: usize, y: usize| exact[y * 256 + x];

    assert!(px(5, 15)[0] > 0.99 && px(5, 15)[2] < 0.01, "pad before first stop: {:?}", px(5, 15));
    assert!(px(49, 15)[0] > 0.99 && px(49, 15)[2] < 0.01, "left of hard equal stop: {:?}", px(49, 15));
    assert!(px(50, 15)[2] > 0.99 && px(50, 15)[0] < 0.01, "right of hard equal stop takes last: {:?}", px(50, 15));
    assert!(px(95, 15)[2] > 0.99 && px(95, 15)[0] < 0.01, "pad after last stop: {:?}", px(95, 15));

    assert!((px(30, 45)[0] - 0.7625).abs() < 0.02, "negative repeat at x=30.5 (t=-0.2375 -> 0.7625): {:?}", px(30, 45));
    assert!((px(90, 45)[0] - 0.2625).abs() < 0.02, "positive repeat at x=90.5 (t=1.2625 -> 0.2625): {:?}", px(90, 45));

    assert!((px(30, 75)[0] - 0.2375).abs() < 0.02, "negative reflect at x=30.5 (t=-0.2375 -> 0.2375): {:?}", px(30, 75));
    assert!((px(90, 75)[0] - 0.7375).abs() < 0.02, "positive reflect at x=90.5 (t=1.2625 -> 0.7375): {:?}", px(90, 75));

    let srgb_mid = px(50, 105);
    assert!((srgb_mid[0] - 0.214).abs() < 0.02, "sRGB mix midpoint must decode 0.5 -> ~0.214 linear: {srgb_mid:?}");

    let trans_mid = px(50, 135);
    assert!((trans_mid[3] - 0.495).abs() < 0.02 && (trans_mid[0] - 0.495).abs() < 0.02 && trans_mid[2] < 0.01, "premultiplied transparent endpoint keeps pure red hue: {trans_mid:?}");

    let zero_px = px(50, 165);
    assert!(zero_px[3] > 0.99 && zero_px[1] > 0.3 && zero_px[2] > 0.3, "zero-height box extends +1px vertically: {zero_px:?}");

    assert!(px(140, 60)[3] < 0.01, "behind radial cone apex must be transparent: {:?}", px(140, 60));
    assert!(px(190, 15)[3] < 0.01, "outside radial cone must be transparent: {:?}", px(190, 15));
    let cone_in = px(190, 60);
    assert!(cone_in[3] > 0.99 && cone_in[1] > 0.95, "inside radial cone picks greatest root (t>=1 -> green): {cone_in:?}");

    let zp_apex = px(160, 180);
    assert!((zp_apex[0] - (1.0 / 3.0)).abs() < 0.04, "zero-polynomial radial with s<0 uses -r0/s=4/3 -> repeat 1/3: {zp_apex:?}");

    let r8_right = px(35, 215);
    assert!((r8_right[0] - 0.704).abs() < 0.03 && (r8_right[2] - 0.296).abs() < 0.03, "R8 Item box must span all R9 [0..120], not just draw 0 [0..40]: {r8_right:?}");

    let mut p3_art = layer_core::authored::Artwork::new([64, 64]).unwrap();
    p3_art.compositions.get_mut(p3_art.root).unwrap().color.space = RgbSpace::DisplayP3;
    p3_art.compositions.get_mut(p3_art.root).unwrap().color.depth = layer_core::color::SampleDepth::F32;
    let p3_red = RgbColor::new(RgbSpace::DisplayP3, [1., 0., 0., 1.]).unwrap();
    let p3_green = RgbColor::new(RgbSpace::DisplayP3, [0., 1., 0., 1.]).unwrap();
    let g_p3 = Gradient {
        kind: GradientKind::Linear { start: [0., 0.], end: [1., 0.] },
        box_mode: GradientBox::Item,
        spread: GradientSpread::Pad,
        mix: GradientMix::Srgb,
        transform: Affine64::default(),
        stops: vec![(0.1, p3_red), (0.9, p3_green)].into(),
    };
    let mut p3_ed = layer_core::Editor::new(layer_core::Document::from_artwork(p3_art).unwrap());
    let p3_obj = VectorObject::from_records(vec![Record::Path(PathItem::new(
        ItemId(1),
        rect_geo(0., 0., 64., 64.),
        Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: grad_paint(g_p3), unknown: None })])),
    ))]);
    let (_, p3_edit) = p3_ed.document().create_vector_layer_edit("P3Grad", p3_obj, None, 0).unwrap();
    p3_ed.perform(p3_edit).unwrap();
    let mut r_p3 = WgpuRasterizer::new_native_headless(p3_ed.document().composition().color).unwrap();
    submit_ready_images(&mut r_p3, packet(p3_ed.document().scene(), [64, 64]));
    let p3_px = native(&mut r_p3, p3_ed.document());
    let left_p3 = p3_px[32 * 64];
    let right_p3 = p3_px[32 * 64 + 63];
    assert!(left_p3[0] > 0.999 && left_p3[1].abs() < 0.002 && left_p3[2].abs() < 0.002, "DisplayP3 sRGB-mix gradient must preserve out-of-sRGB P3 red: {left_p3:?}");
    assert!(right_p3[1] > 0.999 && right_p3[0].abs() < 0.002 && right_p3[2].abs() < 0.002, "DisplayP3 sRGB-mix gradient must preserve out-of-sRGB P3 green: {right_p3:?}");
}

#[test]
fn bent_gradients_keep_the_colors_of_the_straight_shapes() {
    use layer_core::authored::text::*;
    use std::collections::BTreeSet;

    const CELL: [f64; 2] = [300., 300.];
    let gradient = |kind, colors: [[f32; 4]; 2]| Paint::Gradient {
        gradient: Arc::new(Gradient {
            kind,
            box_mode: GradientBox::Absolute,
            spread: GradientSpread::Pad,
            mix: GradientMix::Linear,
            transform: Affine64::default(),
            stops: [0., 1.].into_iter().zip(colors.map(|rgba| RgbColor::new(Default::default(), rgba).unwrap())).collect(),
        }),
        unknown: None,
    };
    let bend = |style, vertical, bend| move |rect| StepOp::Bend { style, vertical, bend, hd: 0., vd: 0., rect };
    let mut ops: Vec<Box<dyn Fn([f64; 4]) -> StepOp>> = Vec::new();
    for style in 1..=BEND_STYLES {
        ops.push(Box::new(bend(style, false, 0.3)));
    }
    ops.push(Box::new(bend(1, true, 0.3)));
    ops.push(Box::new(|[x, y, w, h]| StepOp::Perspective { rect: [x, y, w, h], corners: [[x + 20., y - 30.], [x + w, y], [x + w, y + h], [x - 20., y + h + 30.]] }));
    ops.push(Box::new(|[x, y, w, h]| StepOp::Grid {
        rect: [x, y, w, h],
        u: vec![0., 0.5, 1.].into(),
        v: vec![0., 1.].into(),
        controls: (0..4).flat_map(|j| [0., -9., -9., 0., 9., 9., 0.].into_iter().enumerate().map(move |(i, by)| [x + w * i as f64 / 6., y + h * f64::from(j) / 3. + by])).collect(),
    }));

    let (mut records, mut cases) = (Vec::new(), Vec::new());
    for (index, op) in ops.iter().enumerate() {
        let corner = [(index % 5) as f64 * CELL[0] + 30., (index / 5) as f64 * CELL[1] + 50.];
        let at = |x: f64, y: f64| [corner[0] + x, corner[1] + y];
        let style = Arc::new(Style::new(vec![
            PaintEntry::Fill(Fill { paint: gradient(GradientKind::Linear { start: at(40., 60.), end: at(200., 140.) }, [[1., 0., 0., 1.], [0., 0., 1., 1.]]), unknown: None }),
            PaintEntry::Stroke(Stroke::new(gradient(GradientKind::Radial { center0: at(120., 100.), radius0: 0., center1: at(120., 100.), radius1: 110. }, [[0., 1., 0., 1.], [0.2, 0., 0.2, 1.]]), 9.)),
        ]));
        let ids = [index as u64 * 2 + 1, index as u64 * 2 + 2].map(ItemId);
        let block = |id, [x0, y0, x1, y1]: [f64; 4]| {
            let outline = Subpath::new(&[at(x0, y0), at(x1, y0), at(x1, y1), at(x0, y1)].map(Anchor::corner), true);
            Record::Path(PathItem::new(id, Arc::new(PathGeometry::new(vec![outline]).unwrap()), style.clone()))
        };
        records.extend([block(ids[0], [45., 65., 110., 135.]), block(ids[1], [125., 65., 195., 135.])]);
        let cut = PathGeometry::new(vec![Subpath::new(&[at(30., 50.), at(100., 50.), at(70., 150.), at(30., 150.)].map(Anchor::corner), true)]).unwrap();
        cases.push((corner, ids, cut, op([corner[0] + 40., corner[1] + 60., 160., 80.])));
    }
    let straight = cases.iter().fold(VectorObject::from_records(records), |object, (_, ids, cut, _)| {
        object.set_item_clip(ids[0], Some(Arc::new((cut.clone(), FillRule::NonZero)))).unwrap()
    });
    let bent = cases.iter().fold(straight.clone(), |object, (_, ids, _, op)| {
        let (object, group) = object.group_items(&BTreeSet::from(*ids)).unwrap();
        let steps = StepList::new(vec![StepEntry::Map { op: Arc::new(op.clone()), unknown: None }, StepEntry::Contents { unknown: None }]);
        object.set_item_steps(group, Some(Arc::new(steps))).unwrap()
    });

    let extent = [(CELL[0] * 5.) as u32, (CELL[1] * 4.) as u32];
    let draw = |object| {
        let artwork = layer_core::authored::Artwork::new(extent).unwrap();
        let mut editor = layer_core::Editor::new(layer_core::Document::from_artwork(artwork).unwrap());
        let (_, edit) = editor.document().create_vector_layer_edit("Bends", object, None, 0).unwrap();
        editor.perform(edit).unwrap();
        let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
        submit_ready_images(&mut r, packet(editor.document().scene(), extent));
        native(&mut r, editor.document())
    };
    let (straight, bent) = (draw(straight), draw(bent));
    let pixel = |picture: &[[f32; 4]], x: usize, y: usize| picture[y * extent[0] as usize + x];
    for (corner, _, _, op) in cases {
        let map = map::PlaneMap::new(&op).unwrap();
        let (mut compared, mut worst) = (0, 0f32);
        for y in 52..148 {
            for x in 32..208 {
                let (x, y) = (corner[0] as usize + x, corner[1] as usize + y);
                let expected = pixel(&straight, x, y);
                let even = (y - 2..=y + 2).flat_map(|v| (x - 2..=x + 2).map(move |u| (u, v))).all(|(u, v)| (0..4).all(|i| (pixel(&straight, u, v)[i] - expected[i]).abs() < 0.06));
                if !even || expected[3] < 1. {
                    continue;
                }
                let [u, v] = map.map([x as f64 + 0.5, y as f64 + 0.5]).unwrap().map(|v| v - 0.5);
                let (left, top) = (u.floor() as usize, v.floor() as usize);
                let (across, down) = ((u - u.floor()) as f32, (v - v.floor()) as f32);
                let mix = |i: usize| {
                    let row = |y| pixel(&bent, left, y)[i] * (1. - across) + pixel(&bent, left + 1, y)[i] * across;
                    row(top) * (1. - down) + row(top + 1) * down
                };
                compared += 1;
                worst = (0..4).map(|i| (mix(i) - expected[i]).abs()).fold(worst, f32::max);
            }
        }
        assert!(compared > 3000, "{op:?} compared only {compared} pixels");
        assert!(worst < 0.012, "{op:?} moves a gradient by {worst}");
    }

    use layer_core::authored::vector::{WidthKnot, WidthProfile};
    use layer_core::color::RgbSpace;
    let s = |segment, t, rgba, flow| InkStop { segment, t, rgba, flow };
    let ink_ext = [480u32, 260u32];
    let p3_red = RgbColor::new(RgbSpace::DisplayP3, [1., 0., 0., 1.]).unwrap();
    let mut compound_st = Stroke::new(Paint::color(p3_red), 20.);
    compound_st.cap = Cap::Round;
    compound_st.join = Join::Round;
    compound_st.profile = Some(Arc::new(WidthProfile::new(vec![
        WidthKnot::new(0, 0., 0.7, 1.1),
        WidthKnot::new(0, 0.5, 1.3, 0.9),
        WidthKnot::new(0, 1., 0.8, 0.8),
        WidthKnot::new(1, 0., 0.9, 0.9),
        WidthKnot::new(3, 1., 0.9, 0.9),
    ]).unwrap()));
    compound_st.ink_profile = Some(Arc::new(InkProfile::new(vec![
        s(0, 0., [1., 0., 0., 1.], 1.),
        s(0, 0.5, [0., 0., 1., 1.], 1.),
        s(0, 0.65, [0., 0., 1., 1.], 1.),
        s(0, 0.72, [0., 0., 1., 1.], 0.),
        s(0, 0.80, [0., 0., 1., 1.], 0.),
        s(0, 0.86, [0., 1., 0., 1.], 1.),
        s(0, 1., [0., 1., 0., 1.], 1.),
        s(1, 0., [1., 1., 0., 1.], 1.),
        s(1, 1., [0., 1., 1., 1.], 1.),
        s(2, 0., [0., 1., 1., 1.], 1.),
        s(2, 1., [1., 0., 1., 1.], 1.),
        s(3, 0., [1., 0., 1., 1.], 1.),
        s(3, 1., [1., 1., 0., 1.], 1.),
    ]).unwrap()));
    let compound_geo = Arc::new(PathGeometry::new(vec![
        Subpath::new(&[[40., 88.], [160., 88.]].map(Anchor::corner), false),
        Subpath::new(&[[60., 136.], [140., 136.], [100., 184.]].map(Anchor::corner), true),
    ]).unwrap());
    let mut compound_item = PathItem::new(ItemId(101), compound_geo, Arc::new(Style::new(vec![PaintEntry::Stroke(compound_st)])));
    compound_item.clip = Some(Arc::new((
        PathGeometry::new(vec![Subpath::new(&[[24., 40.], [148., 40.], [148., 210.], [24., 210.]].map(Anchor::corner), true)]).unwrap(),
        FillRule::NonZero,
    )));
    let neighbor_grad = PathItem::new(
        ItemId(102),
        Arc::new(PathGeometry::new(vec![Subpath::new(&[[165., 60.], [215., 60.], [215., 180.], [165., 180.]].map(Anchor::corner), true)]).unwrap()),
        Arc::new(Style::new(vec![PaintEntry::Fill(Fill {
            paint: gradient(GradientKind::Linear { start: [165., 60.], end: [215., 180.] }, [[0., 1., 0., 1.], [1., 0., 1., 1.]]),
            unknown: None,
        })])),
    );
    let base_obj = VectorObject::from_records(vec![Record::Path(compound_item), Record::Path(neighbor_grad)]);
    let p3_draw = |object: VectorObject, blend: layer_core::BlendSpace| -> Vec<[f32; 4]> {
        let mut artwork = layer_core::authored::Artwork::new(ink_ext).unwrap();
        let root = artwork.compositions.get_mut(artwork.root).unwrap();
        root.color.space = RgbSpace::DisplayP3;
        if blend == layer_core::BlendSpace::Linear { root.color.depth = layer_core::color::SampleDepth::F32; }
        root.blend = blend;
        let mut editor = layer_core::Editor::new(layer_core::Document::from_artwork(artwork).unwrap());
        let (_, edit) = editor.document().create_vector_layer_edit("MappedInk", object, None, 0).unwrap();
        editor.perform(edit).unwrap();
        let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
        submit_ready_images(&mut r, FramePacket { blend_space: blend, ..packet(editor.document().scene(), ink_ext) });
        native(&mut r, editor.document())
    };
    let sample_bi = |pic: &[[f32; 4]], [x, y]: [f64; 2]| -> [f32; 4] {
        let (u, v) = (x - 0.5, y - 0.5);
        let (x0, y0) = (u.floor().clamp(0., ink_ext[0] as f64 - 2.) as usize, v.floor().clamp(0., ink_ext[1] as f64 - 2.) as usize);
        let (ax, ay) = ((u - x0 as f64).clamp(0., 1.) as f32, (v - y0 as f64).clamp(0., 1.) as f32);
        std::array::from_fn(|i| {
            let r0 = pic[y0 * ink_ext[0] as usize + x0][i] * (1. - ax) + pic[y0 * ink_ext[0] as usize + x0 + 1][i] * ax;
            let r1 = pic[(y0 + 1) * ink_ext[0] as usize + x0][i] * (1. - ax) + pic[(y0 + 1) * ink_ext[0] as usize + x0 + 1][i] * ax;
            r0 * (1. - ay) + r1 * ay
        })
    };
    let rect = [30., 50., 190., 150.];
    let bend_cases: [(&str, Option<StepOp>, Affine64); 5] = [
        ("bow", Some(StepOp::Bend { style: 1, vertical: false, bend: 0.25, hd: 0., vd: 0., rect }), Affine64::default()),
        ("perspective", Some(StepOp::Perspective { rect, corners: [[45., 35.], [215., 55.], [210., 195.], [30., 215.]] }), Affine64::default()),
        ("grid", Some(StepOp::Grid {
            rect,
            u: vec![0., 0.5, 1.].into(),
            v: vec![0., 1.].into(),
            controls: (0..4).flat_map(|j| [0., -7., -7., 0., 7., 7., 0.].into_iter().enumerate().map(move |(i, by)| [rect[0] + rect[2] * i as f64 / 6., rect[1] + rect[3] * f64::from(j) / 3. + by])).collect(),
        }), Affine64::default()),
        ("mirror", None, Affine64([-1., 0., 0., 1., 300., 0.])),
        ("2x horizontal stretch", None, Affine64([2., 0., 0., 1., 0., 0.])),
    ];
    let probes: [(&str, [f64; 2]); 9] = [
        ("straight t=.25 top flank", [40. + 120. * 0.15625, 84.]),
        ("straight t=.25 bottom flank", [40. + 120. * 0.15625, 92.]),
        ("varying width top flank", [92., 81.]),
        ("varying width bottom flank", [92., 94.]),
        ("zero flow dip", [40. + 120. * (0.76 * 0.76 * (3. - 2. * 0.76)), 88.]),
        ("clipped out", [154., 88.]),
        ("seam top", [64., 136.]),
        ("seam flank", [62., 141.]),
        ("neighbor plain gradient", [190., 120.]),
    ];
    for blend in [layer_core::BlendSpace::Linear, layer_core::BlendSpace::Perceptual] {
        let straight_p3 = p3_draw(base_obj.clone(), blend);
        for (label, op, w_tr) in &bend_cases {
            let mut obj = base_obj.clone();
            let pm = op.as_ref().map(|o| map::PlaneMap::new(o).unwrap());
            if let Some(o) = op {
                let (grouped, gid) = obj.group_items(&BTreeSet::from([ItemId(101), ItemId(102)])).unwrap();
                let steps = StepList::new(vec![StepEntry::Map { op: Arc::new(o.clone()), unknown: None }, StepEntry::Contents { unknown: None }]);
                obj = grouped.set_item_steps(gid, Some(Arc::new(steps))).unwrap();
            }
            if *w_tr != Affine64::default() { obj = obj.with_transform(*w_tr).unwrap(); }
            let mapped_p3 = p3_draw(obj, blend);
            for (pname, src) in probes {
                let expected = sample_bi(&straight_p3, src);
                let dst = w_tr.map(pm.as_ref().map_or(src, |m| m.map(src).unwrap()));
                let got = sample_bi(&mapped_p3, dst);
                if pname == "zero flow dip" || pname == "clipped out" {
                    assert!(got[3] < 0.02 && expected[3] < 0.02, "{blend:?} {label} {pname}: got {got:?}, expected {expected:?}");
                } else {
                    for i in 0..4 {
                        assert!((got[i] - expected[i]).abs() < 0.035, "{blend:?} {label} {pname}[{i}]: got {got:?}, expected {expected:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn mapped_contours_15_bends_strokes_folds_horizon_overhang_and_child_cut() {
    use layer_core::authored::text::*;

    let rect_outline = |x0: f32, y0: f32, x1: f32, y1: f32| TextOutline {
        rule: FillRule::NonZero,
        contours: vec![OutlineContour {
            start: [x0, y0],
            segments: vec![
                OutlineSegment::Line([x1, y0]),
                OutlineSegment::Line([x1, y1]),
                OutlineSegment::Line([x0, y1]),
                OutlineSegment::Line([x0, y0]),
            ]
            .into(),
        }]
        .into(),
    };
    let make_text = |outlines: Vec<TextOutline>, ink: Vec<ResultDraw>, silhouette: Vec<CoverageRef>| {
        let story = Story::plain(
            "A",
            FontDescriptor::new(vec!["Sans".into()]),
            CharStyle::default(),
            ParagraphStyle::default(),
            WritingMode::HorizontalTb,
        )
        .unwrap();
        let frame = Frame::point();
        let instances: Vec<ResultInstance> = (0..outlines.len())
            .map(|i| ResultInstance { outline: i as u64, glyph: None, cluster: Some(0), transform: Affine64::default() })
            .collect();
        let result = TextResult {
            consumed: TextRange { start: 0, len: 1 },
            faces: vec![ActualFace {
                descriptor: story.fonts[0].clone(),
                axes: Box::default(),
                synthesis: 0,
                reason: MatchReason::Exact,
            }]
            .into(),
            fragments: vec![ResultFragment {
                source: ResultRef { base: TextRange { start: 0, len: 1 }, aux: None },
                origin: [0., 40.],
                tangent: [1., 0.],
                ascent: 40.,
                descent: 0.,
                row: 0,
                region: 0,
            }]
            .into(),
            clusters: vec![ResultCluster {
                fragment: 0,
                source: ResultRef { base: TextRange { start: 0, len: 1 }, aux: None },
                primary_face: Some(0),
                bidi_level: 0,
                origin: [0., 40.],
                advance: [100., 0.],
                stops: vec![
                    CaretStop { offset: 0, caret: [0., 40.], affinity: CaretAffinity::Downstream },
                    CaretStop { offset: 1, caret: [100., 40.], affinity: CaretAffinity::Upstream },
                ]
                .into(),
            }]
            .into(),
            playback: TextPlayback {
                stamp: ResultStamp {
                    mode: ResultMode::Native,
                    composer: "test".into(),
                    shaper: "test".into(),
                    unicode: "15.1".into(),
                    data_hash: None,
                },
                outlines: outlines.into(),
                instances: instances.into(),
                ink: ink.into(),
                silhouette: silhouette.into(),
            },
            fit: 1.,
            hints: Box::default(),
            unknown_ignorable: Box::default(),
        };
        (story, frame, result)
    };
    let render_obj = |extent: [u32; 2], obj: VectorObject| -> Vec<[f32; 4]> {
        let artwork = layer_core::authored::Artwork::new(extent).unwrap();
        let mut editor = layer_core::Editor::new(layer_core::Document::from_artwork(artwork).unwrap());
        let (_, edit) = editor.document().create_vector_layer_edit("MapTest", obj, None, 0).unwrap();
        editor.perform(edit).unwrap();
        let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
        submit_ready_images(&mut r, packet(editor.document().scene(), extent));
        native(&mut r, editor.document())
    };

    let (st, fr, res) = make_text(
        vec![rect_outline(20., 40., 140., 80.)],
        vec![ResultDraw::Shape {
            coverage: vec![CoverageRef::Instance(0)].into(),
            paints: Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: paint([1., 0.2, 0.1, 1.]), unknown: None })])),
        }],
        vec![CoverageRef::Instance(0)],
    );
    let base_plan_frame = tiles::Frame { scale: 1.0, origin: [0., 0.], transform: Affine64::default(), clip: [0, 0, 16, 16] };
    for style in 1..=15u8 {
        for vertical in [false, true] {
            let bend = Arc::new(StepOp::Bend {
                style,
                vertical,
                bend: 0.35,
                hd: 0.1,
                vd: -0.1,
                rect: [20., 40., 120., 40.],
            });
            let (obj, tid) = VectorObject::default().with_text(&st, &fr, &res, &[], Affine64::default()).unwrap();
            let obj = obj
                .set_item_steps(
                    tid,
                    Some(Arc::new(StepList::new(vec![
                        StepEntry::Map { op: bend, unknown: None },
                        StepEntry::Contents { unknown: None },
                    ]))),
                )
                .unwrap();
            let plan = obj.draw_plan();
            let entry = plan.item(tid).unwrap();
            assert!(entry.bounds.is_some(), "preset {style} vertical={vertical} must have mapped bounds");
            let geo = tiles::derive_plan_range(&plan, entry.op_range.clone(), &base_plan_frame);
            assert!(!geo.tiles.is_empty(), "preset {style} vertical={vertical} must emit tiles");
        }
    }

    let arch_op = Arc::new(StepOp::Bend {
        style: 4,
        vertical: false,
        bend: 0.4,
        hd: 0.0,
        vd: 0.0,
        rect: [40., 80., 120., 40.],
    });
    let (st_k6, fr_k6, res_k6) = make_text(
        vec![rect_outline(40., 80., 160., 120.)],
        vec![ResultDraw::Shape {
            coverage: vec![CoverageRef::Instance(0)].into(),
            paints: Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: paint([0.1, 0.7, 0.9, 1.]), unknown: None })])),
        }],
        vec![CoverageRef::Instance(0)],
    );
    let (obj_a, ta) = VectorObject::default().with_text(&st_k6, &fr_k6, &res_k6, &[], Affine64::default()).unwrap();
    let obj_a = obj_a
        .set_item_steps(
            ta,
            Some(Arc::new(StepList::new(vec![
                StepEntry::Map { op: arch_op.clone(), unknown: None },
                StepEntry::Contents { unknown: None },
            ]))),
        )
        .unwrap();
    let (obj_b, tb) = VectorObject::default().with_text(&st_k6, &fr_k6, &res_k6, &[], Affine64::default()).unwrap();
    let obj_b = obj_b
        .set_item_steps(
            tb,
            Some(Arc::new(StepList::new(vec![
                StepEntry::Contents { unknown: None },
                StepEntry::Map { op: arch_op.clone(), unknown: None },
            ]))),
        )
        .unwrap();
    let px_a = render_obj([200, 160], obj_a);
    let px_b = render_obj([200, 160], obj_b);
    assert!(max_error(&px_a, &px_b) < 1e-4, "K6 before vs after single Map must render identically");
    assert!(px_a[68 * 200 + 100][3] > 0.95, "Arch bend raises center upward into y=68");
    assert!(px_a[116 * 200 + 100][3] < 0.05, "Arch bend lifts bottom center off y=116");

    let stretch_op = Arc::new(StepOp::Perspective {
        rect: [40., 60., 80., 40.],
        corners: [[40., 60.], [200., 60.], [200., 100.], [40., 100.]],
    });
    let mut white_stroke = Stroke::new(paint([1., 1., 1., 1.]), 10.);
    white_stroke.join = Join::Miter;
    let (st_s, fr_s, res_s) = make_text(
        vec![rect_outline(40., 60., 120., 100.)],
        vec![ResultDraw::Shape {
            coverage: vec![CoverageRef::Instance(0)].into(),
            paints: Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: paint([0., 0., 1., 1.]), unknown: None })])),
        }],
        vec![CoverageRef::Instance(0)],
    );
    let (obj_pre, tpre) = VectorObject::default().with_text(&st_s, &fr_s, &res_s, &[], Affine64::default()).unwrap();
    let obj_pre = obj_pre
        .set_item_steps(
            tpre,
            Some(Arc::new(StepList::new(vec![
                StepEntry::Paint(PaintEntry::Stroke(white_stroke.clone())),
                StepEntry::Map { op: stretch_op.clone(), unknown: None },
                StepEntry::Contents { unknown: None },
            ]))),
        )
        .unwrap();
    let (obj_post, tpost) = VectorObject::default().with_text(&st_s, &fr_s, &res_s, &[], Affine64::default()).unwrap();
    let obj_post = obj_post
        .set_item_steps(
            tpost,
            Some(Arc::new(StepList::new(vec![
                StepEntry::Map { op: stretch_op, unknown: None },
                StepEntry::Paint(PaintEntry::Stroke(white_stroke)),
                StepEntry::Contents { unknown: None },
            ]))),
        )
        .unwrap();
    let px_pre = render_obj([240, 140], obj_pre);
    let px_post = render_obj([240, 140], obj_post);
    assert!(px_pre[80 * 240 + 207][0] > 0.9, "pre-map 10px stroke stretches 2x horizontally to x=207: {:?}", px_pre[80 * 240 + 207]);
    assert!(px_post[80 * 240 + 207][3] < 0.05, "post-map 10px stroke keeps even 5px outer half-width, clear at x=207: {:?}", px_post[80 * 240 + 207]);
    assert!(px_post[80 * 240 + 203][0] > 0.9, "post-map stroke covers x=203: {:?}", px_post[80 * 240 + 203]);

    let fold_controls: Vec<[f64; 2]> = (0..4)
        .flat_map(|j| {
            let y = 20.0 + (j as f64 / 3.0) * 80.0;
            [20.0, 20.0 + 400.0 / 3.0, 20.0 + 400.0 / 3.0, 20.0].into_iter().map(move |x| [x, y])
        })
        .collect();
    let fold_op = Arc::new(StepOp::Grid {
        rect: [20., 20., 100., 80.],
        u: vec![0., 1.].into(),
        v: vec![0., 1.].into(),
        controls: fold_controls.into(),
    });
    let (st_f1, fr_f1, res_f1) = make_text(
        vec![rect_outline(20., 20., 120., 100.)],
        vec![ResultDraw::Shape {
            coverage: vec![CoverageRef::Instance(0)].into(),
            paints: Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: paint([1., 0., 0., 1.]), unknown: None })])),
        }],
        vec![CoverageRef::Instance(0)],
    );
    let (obj_f1, tf1) = VectorObject::default().with_text(&st_f1, &fr_f1, &res_f1, &[], Affine64::default()).unwrap();
    let obj_f1 = obj_f1
        .set_item_steps(
            tf1,
            Some(Arc::new(StepList::new(vec![
                StepEntry::Map { op: fold_op.clone(), unknown: None },
                StepEntry::Contents { unknown: None },
            ]))),
        )
        .unwrap();
    let px_f1 = render_obj([160, 128], obj_f1);
    assert!(px_f1[60 * 160 + 95][3] < 0.02, "same-path fold must cancel to zero: {:?}", px_f1[60 * 160 + 95]);

    let (st_f2, fr_f2, res_f2) = make_text(
        vec![rect_outline(20., 20., 68., 100.), rect_outline(72., 20., 120., 100.)],
        vec![ResultDraw::Shape {
            coverage: vec![CoverageRef::Instance(0), CoverageRef::Instance(1)].into(),
            paints: Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: paint([1., 0., 0., 1.]), unknown: None })])),
        }],
        vec![CoverageRef::Instance(0), CoverageRef::Instance(1)],
    );
    let (obj_f2, tf2) = VectorObject::default().with_text(&st_f2, &fr_f2, &res_f2, &[], Affine64::default()).unwrap();
    let obj_f2 = obj_f2
        .set_item_steps(
            tf2,
            Some(Arc::new(StepList::new(vec![
                StepEntry::Map { op: fold_op, unknown: None },
                StepEntry::Contents { unknown: None },
            ]))),
        )
        .unwrap();
    let px_f2 = render_obj([160, 128], obj_f2);
    assert!(px_f2[60 * 160 + 95][0] > 0.95 && px_f2[60 * 160 + 95][3] > 0.95, "distinct instances folding over each other must survive by union: {:?}", px_f2[60 * 160 + 95]);

    let horizon_op = Arc::new(StepOp::Perspective {
        rect: [20., 40., 60., 60.],
        corners: [[20., 40.], [100., 55.], [100., 85.], [20., 100.]],
    });
    let (st_h, fr_h, res_h) = make_text(
        vec![rect_outline(20., 40., 220., 100.)],
        vec![ResultDraw::Shape {
            coverage: vec![CoverageRef::Instance(0)].into(),
            paints: Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: paint([0.2, 0.9, 0.3, 1.]), unknown: None })])),
        }],
        vec![CoverageRef::Instance(0)],
    );
    let (obj_h, th) = VectorObject::default().with_text(&st_h, &fr_h, &res_h, &[], Affine64::default()).unwrap();
    let obj_h = obj_h
        .set_item_steps(
            th,
            Some(Arc::new(StepList::new(vec![
                StepEntry::Map { op: horizon_op, unknown: None },
                StepEntry::Contents { unknown: None },
            ]))),
        )
        .unwrap();
    let px_h = render_obj([256, 140], obj_h);
    assert!(px_h[70 * 256 + 60][1] > 0.75, "perspective visible side renders cleanly: {:?}", px_h[70 * 256 + 60]);
    assert!(px_h[70 * 256 + 245][3] < 0.02, "perspective clips cleanly before horizon without wraparound: {:?}", px_h[70 * 256 + 245]);

    let child_path = shape(10, [40., 60., 160., 110.], [0.9, 0.1, 0.2, 1.]);
    let child_cut = PathGeometry::new(vec![Subpath::new(
        &[[80., 50.], [120., 50.], [120., 120.], [80., 120.]].map(Anchor::corner),
        true,
    )])
    .unwrap();
    let gobj = VectorObject::from_records(vec![child_path])
        .set_item_clip(ItemId(10), Some(Arc::new((child_cut, FillRule::NonZero))))
        .unwrap();
    let (gobj, gid) = gobj.group_items(&std::collections::BTreeSet::from([ItemId(10)])).unwrap();
    let gobj = gobj
        .set_item_steps(
            gid,
            Some(Arc::new(StepList::new(vec![
                StepEntry::Map { op: arch_op, unknown: None },
                StepEntry::Contents { unknown: None },
            ]))),
        )
        .unwrap();
    let px_cut = render_obj([200, 160], gobj);
    assert!(px_cut[72 * 200 + 100][0] > 0.75, "child cut bends with parent Arch group at center: {:?}", px_cut[72 * 200 + 100]);
    assert!(px_cut[90 * 200 + 55][3] < 0.02, "child cut removes left wing before Arch bend: {:?}", px_cut[90 * 200 + 55]);

    let counter_outline = TextOutline {
        rule: FillRule::EvenOdd,
        contours: vec![
            OutlineContour {
                start: [30., 30.],
                segments: vec![
                    OutlineSegment::Line([100., 30.]),
                    OutlineSegment::Line([100., 100.]),
                    OutlineSegment::Line([30., 100.]),
                    OutlineSegment::Line([30., 30.]),
                ]
                .into(),
            },
            OutlineContour {
                start: [50., 50.],
                segments: vec![
                    OutlineSegment::Line([80., 50.]),
                    OutlineSegment::Line([80., 80.]),
                    OutlineSegment::Line([50., 80.]),
                    OutlineSegment::Line([50., 50.]),
                ]
                .into(),
            },
        ]
        .into(),
    };
    let mut miter_white = Stroke::new(paint([1., 1., 1., 1.]), 10.);
    miter_white.join = Join::Miter;
    let (st_o, fr_o, res_o) = make_text(
        vec![counter_outline],
        vec![ResultDraw::Shape {
            coverage: vec![CoverageRef::Instance(0)].into(),
            paints: Arc::new(Style::new(vec![
                PaintEntry::Stroke(miter_white),
                PaintEntry::Fill(Fill { paint: paint([0., 0., 0., 1.]), unknown: None }),
            ])),
        }],
        vec![CoverageRef::Instance(0)],
    );
    let (obj_o, _) = VectorObject::default().with_text(&st_o, &fr_o, &res_o, &[], Affine64::default()).unwrap();
    let px_o = render_obj([140, 140], obj_o);
    assert!(px_o[27 * 140 + 27][0] > 0.95 && px_o[27 * 140 + 27][3] > 0.95, "opaque unjoined miter outer corner fills solidly: {:?}", px_o[27 * 140 + 27]);
    assert!(px_o[52 * 140 + 52][0] > 0.95 && px_o[52 * 140 + 52][3] > 0.95, "opaque unjoined counter inner outline fills solidly: {:?}", px_o[52 * 140 + 52]);
    assert!(px_o[65 * 140 + 65][3] < 0.05, "counter center stays clear: {:?}", px_o[65 * 140 + 65]);

    let make_circle_outline = |cx: f32, cy: f32, rx: f32, ry: f32, sides: usize| -> TextOutline {
        let mut segs = Vec::with_capacity(sides);
        let mut prev = [cx + rx, cy];
        let start = prev;
        for i in 1..=sides {
            let a = (i as f32 / sides as f32) * std::f32::consts::TAU;
            let pt = if i == sides { start } else { [cx + a.cos() * rx, cy + a.sin() * ry] };
            segs.push(OutlineSegment::Line(pt));
            prev = pt;
        }
        let _ = prev;
        TextOutline {
            rule: FillRule::NonZero,
            contours: vec![OutlineContour { start, segments: segs.into() }].into(),
        }
    };
    let mut balloon_outlines = Vec::new();
    let mut balloon_cov = Vec::new();
    for line in 0..4usize {
        for word in 0..8usize {
            let wx = 12.0 + word as f32 * 36.0;
            let wy = 16.0 + line as f32 * 28.0;
            for ch in 0..5usize {
                let idx = balloon_outlines.len() as u64;
                let rx = 2.6 + ((word * 7 + ch * 3) % 5) as f32 * 0.15;
                let ry = 4.2 + ((line * 5 + ch * 11) % 5) as f32 * 0.15;
                balloon_outlines.push(make_circle_outline(wx + ch as f32 * 6.0, wy, rx, ry, 24));
                balloon_cov.push(CoverageRef::Instance(idx));
            }
        }
    }
    let build_translucent_balloon = |width: f64| -> VectorObject {
        let mut st = Stroke::new(paint([0.2, 0.4, 0.9, 0.5]), width);
        st.join = Join::Round;
        let (story, frame, res) = make_text(
            balloon_outlines.clone(),
            vec![ResultDraw::Shape {
                coverage: balloon_cov.clone().into(),
                paints: Arc::new(Style::new(vec![PaintEntry::Stroke(st)])),
            }],
            balloon_cov.clone(),
        );
        VectorObject::default().with_text(&story, &frame, &res, &[], Affine64::default()).unwrap().0
    };
    let extent = [320u32, 160u32];
    let artwork = layer_core::authored::Artwork::new(extent).unwrap();
    let mut editor = layer_core::Editor::new(layer_core::Document::from_artwork(artwork).unwrap());
    let (vlayer, edit) = editor.document().create_vector_layer_edit("Translucent", build_translucent_balloon(5.0), None, 0).unwrap();
    editor.perform(edit).unwrap();
    let palette = (layer_core::color::RgbSpace::Srgb, layer_core::BlendSpace::Linear);
    let mut vecs = Vectors::default();
    vecs.begin_frame();
    let _ = vecs.batch(editor.document().scene(), vlayer, &VectorItems::All, [0, 0], 0, extent, extent, palette);
    assert!(vecs.last_incomplete(), "translucent heavy outline must stay within 4 ms budget and refine off-thread");
    let edit2 = editor.document().vector_object_edit(vlayer, build_translucent_balloon(5.5)).unwrap();
    editor.perform(edit2).unwrap();
    let edit3 = editor.document().vector_object_edit(vlayer, build_translucent_balloon(6.0)).unwrap();
    editor.perform(edit3).unwrap();
    vecs.begin_frame();
    vecs.advance(editor.document().scene(), palette);
    let _ = vecs.batch(editor.document().scene(), vlayer, &VectorItems::All, [0, 0], 0, extent, extent, palette);
    let start_wait = std::time::Instant::now();
    loop {
        vecs.begin_frame();
        vecs.deferred = false;
        vecs.advance(editor.document().scene(), palette);
        let _ = vecs.batch(editor.document().scene(), vlayer, &VectorItems::All, [0, 0], 0, extent, extent, palette);
        if !vecs.last_incomplete() && !vecs.deferred {
            break;
        }
        assert!(start_wait.elapsed() < std::time::Duration::from_secs(10), "off-thread outline refinement did not settle");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn inline_outlines_finish_progressively_without_threads_and_stop_deferring() {
    use layer_core::authored::{
        Affine64,
        text::{
            ActualFace, CaretAffinity, CaretStop, CharStyle, CoverageRef, FontDescriptor,
            Frame as TextFrame, MatchReason, OutlineContour, OutlineSegment, ParagraphStyle,
            ResultCluster, ResultDraw, ResultFragment, ResultInstance, ResultMode, ResultRef,
            ResultStamp, Story, TextOutline, TextPlayback, TextRange, TextResult, WritingMode,
        },
        vector::{FillRule, Join, Paint, PaintEntry, Stroke, Style, VectorObject},
    };

    let make_circle_outline = |cx: f32, cy: f32, rx: f32, ry: f32, sides: usize| -> TextOutline {
        let mut segs = Vec::with_capacity(sides);
        let start = [cx + rx, cy];
        for i in 1..=sides {
            let a = (i as f32 / sides as f32) * std::f32::consts::TAU;
            let pt = if i == sides { start } else { [cx + a.cos() * rx, cy + a.sin() * ry] };
            segs.push(OutlineSegment::Line(pt));
        }
        TextOutline {
            rule: FillRule::NonZero,
            contours: vec![OutlineContour { start, segments: segs.into() }].into(),
        }
    };
    let mut outlines = Vec::new();
    let mut cov = Vec::new();
    for line in 0..3usize {
        for word in 0..6usize {
            let wx = 12.0 + word as f32 * 44.0;
            let wy = 16.0 + line as f32 * 32.0;
            for ch in 0..4usize {
                let idx = outlines.len() as u64;
                let rx = 2.9 + ((word * 11 + ch * 5) % 7) as f32 * 0.14;
                let ry = 4.4 + ((line * 7 + ch * 13) % 7) as f32 * 0.14;
                outlines.push(make_circle_outline(wx + ch as f32 * 6.5, wy, rx, ry, 28));
                cov.push(CoverageRef::Instance(idx));
            }
        }
    }
    let build_text = |width: f64| -> VectorObject {
        let paint = Paint::color(
            layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.15, 0.5, 0.85, 0.5]).unwrap(),
        );
        let mut st = Stroke::new(paint, width);
        st.join = Join::Round;
        let story = Story::plain(
            "A",
            FontDescriptor::new(vec!["Sans".into()]),
            CharStyle::default(),
            ParagraphStyle::default(),
            WritingMode::HorizontalTb,
        )
        .unwrap();
        let frame = TextFrame::point();
        let instances: Vec<ResultInstance> = (0..outlines.len())
            .map(|i| ResultInstance { outline: i as u64, glyph: None, cluster: Some(0), transform: Affine64::default() })
            .collect();
        let res = TextResult {
            consumed: TextRange { start: 0, len: 1 },
            faces: vec![ActualFace {
                descriptor: story.fonts[0].clone(),
                axes: Box::default(),
                synthesis: 0,
                reason: MatchReason::Exact,
            }]
            .into(),
            fragments: vec![ResultFragment {
                source: ResultRef { base: TextRange { start: 0, len: 1 }, aux: None },
                origin: [0., 40.],
                tangent: [1., 0.],
                ascent: 40.,
                descent: 0.,
                row: 0,
                region: 0,
            }]
            .into(),
            clusters: vec![ResultCluster {
                fragment: 0,
                source: ResultRef { base: TextRange { start: 0, len: 1 }, aux: None },
                primary_face: Some(0),
                bidi_level: 0,
                origin: [0., 40.],
                advance: [100., 0.],
                stops: vec![
                    CaretStop { offset: 0, caret: [0., 40.], affinity: CaretAffinity::Downstream },
                    CaretStop { offset: 1, caret: [100., 40.], affinity: CaretAffinity::Upstream },
                ]
                .into(),
            }]
            .into(),
            playback: TextPlayback {
                stamp: ResultStamp {
                    mode: ResultMode::Native,
                    composer: "test".into(),
                    shaper: "test".into(),
                    unicode: "15.1".into(),
                    data_hash: None,
                },
                outlines: outlines.clone().into(),
                instances: instances.into(),
                ink: vec![ResultDraw::Shape {
                    coverage: cov.clone().into(),
                    paints: Arc::new(Style::new(vec![PaintEntry::Stroke(st)])),
                }]
                .into(),
                silhouette: cov.clone().into(),
            },
            fit: 1.0,
            hints: Box::default(),
            unknown_ignorable: Default::default(),
        };
        VectorObject::default().with_text(&story, &frame, &res, &[], Affine64::default()).unwrap().0
    };

    let extent = [320u32, 140u32];
    let artwork = layer_core::authored::Artwork::new(extent).unwrap();
    let mut editor = layer_core::Editor::new(layer_core::Document::from_artwork(artwork).unwrap());
    let (vlayer, edit) = editor.document().create_vector_layer_edit("Inline", build_text(4.75), None, 0).unwrap();
    editor.perform(edit).unwrap();
    let palette = (layer_core::color::RgbSpace::Srgb, layer_core::BlendSpace::Linear);
    let handle = editor.document().scene().vector_handle(vlayer).unwrap();
    let mut vecs = Vectors::default();
    let pool = vecs.pool.get_or_insert_with(|| Pool::charged(POOL_BYTES, &vecs.tier));
    let layer = vecs.layers.entry(handle).or_default();
    layer.update(editor.document().scene().vector_layer(vlayer).unwrap(), palette, pool);
    let slot = 0u32;
    let item = layer.items[slot as usize].as_mut().unwrap();
    let frame = level_frame([0.0, 0.0], Affine64::default(), 0, extent);
    let provisional_at = item.derived_at(
        0,
        [0, 0],
        &frame,
        Some(web_time::Instant::now() + OUTLINE_TIME),
        &mut layer.derived_bytes,
        &mut layer.derived_paths,
    );
    assert!(item.derived[provisional_at].geometry.incomplete_outline, "initial 4 ms frame should defer heavy translucent outline");
    let stale_job = OutlineJob {
        key: (handle, slot, item.generation, 0, [0, 0]),
        source: item.source.clone(),
        frame,
    };
    vecs.outlines.enqueue_pending(stale_job);
    assert!(!vecs.outlines.is_running() && vecs.outlines.has_work());

    let edit2 = editor.document().vector_object_edit(vlayer, build_text(5.25)).unwrap();
    editor.perform(edit2).unwrap();
    let pool = vecs.pool.get_or_insert_with(|| Pool::charged(POOL_BYTES, &vecs.tier));
    let layer = vecs.layers.entry(handle).or_default();
    layer.update(editor.document().scene().vector_layer(vlayer).unwrap(), palette, pool);
    let item = layer.items[slot as usize].as_mut().unwrap();
    let at2 = item.derived_at(
        0,
        [0, 0],
        &frame,
        Some(web_time::Instant::now() + OUTLINE_TIME),
        &mut layer.derived_bytes,
        &mut layer.derived_paths,
    );
    assert!(item.derived[at2].geometry.incomplete_outline);
    let newest_job = OutlineJob {
        key: (handle, slot, item.generation, 0, [0, 0]),
        source: item.source.clone(),
        frame,
    };
    vecs.outlines.enqueue_pending(newest_job);
    assert_eq!(vecs.outlines.state.lock().unwrap().pending.len(), 1, "newer step must drop stale waiting job");

    let mut steps = 0usize;
    let mut saw_pending = false;
    loop {
        steps += 1;
        vecs.begin_frame();
        vecs.deferred = false;
        vecs.advance(editor.document().scene(), palette);
        if vecs.deferred {
            saw_pending = true;
            assert!(vecs.outlines.has_work());
        } else {
            break;
        }
        assert!(steps < 500, "single-threaded outline refinement did not settle after {steps} frames");
    }
    assert!(saw_pending, "heavy translucent outline should take multiple 4 ms inline frames");
    assert!(!vecs.outlines.has_work(), "finished inline queue must be empty");
    let finished_item = vecs.layers[&handle].items[slot as usize].as_ref().unwrap();
    let expected = finished_item.source.derive(&frame, None);
    let finished = &finished_item.derived[0].geometry;
    assert!(!finished.incomplete_outline, "finished geometry must be exact");
    assert_eq!(finished.tiles, expected.tiles, "inline progressive refinement must match exact full derivation");

    vecs.begin_frame();
    vecs.deferred = false;
    vecs.advance(editor.document().scene(), palette);
    assert!(!vecs.deferred, "idle frame after completion must not keep requesting frames");
}

#[test]
fn balloon_all_bodies_tails_and_panel_cut_render_cleanly() {
    use layer_core::authored::text::{BalloonBodyKind, BalloonRecipe, BalloonTailKind};
    let mut stroke = Stroke::new(paint([0.08, 0.08, 0.1, 1.0]), 3.5);
    (stroke.cap, stroke.join) = (Cap::Round, Join::Round);
    let style = Arc::new(Style::new(vec![
        PaintEntry::Fill(Fill { paint: paint([1.0, 0.99, 0.96, 1.0]), unknown: None }),
        PaintEntry::Stroke(stroke),
    ]));
    let open = |p0: [f64; 2], p1: [f64; 2]| Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner(p0), Anchor::corner(p1)], false)]).unwrap());
    let curved = |p0: [f64; 2], mid: [f64; 2], p1: [f64; 2]| {
        let c0 = [(mid[0] - p0[0]) * (2.0 / 3.0), (mid[1] - p0[1]) * (2.0 / 3.0)];
        let c1 = [(mid[0] - p1[0]) * (2.0 / 3.0), (mid[1] - p1[1]) * (2.0 / 3.0)];
        Arc::new(PathGeometry::new(vec![Subpath::new(&[
            Anchor::new(p0, [0.0; 2], c0, AnchorKind::CORNER),
            Anchor::new(p1, c1, [0.0; 2], AnchorKind::CORNER),
        ], false)]).unwrap())
    };
    let drawn_hole = |ox: f64, oy: f64, w: f64| {
        let outer = [[ox, oy], [ox + w, oy], [ox + w, oy + 90.0], [ox, oy + 90.0]].map(Anchor::corner);
        let hole = [[ox + w * 0.3, oy + 25.0], [ox + w * 0.7, oy + 25.0], [ox + w * 0.7, oy + 65.0], [ox + w * 0.3, oy + 65.0]].map(Anchor::corner);
        (Arc::new(PathGeometry::new(vec![Subpath::new(&outer, true), Subpath::new(&hole, true)]).unwrap()), FillRule::EvenOdd)
    };
    let (cols, rows, cw, ch) = (6u32, 7u32, 260.0f64, 195.0f64);
    let extent = [cols * cw as u32, rows * ch as u32 + 490];
    let mut records: Vec<Record> = Vec::new();
    let mut next_id = 2u64;
    for r in 0..6usize {
        for c in 0..6usize {
            let (ox, oy) = (c as f64 * cw + 22.0, r as f64 * ch + 18.0);
            let frame = [ox, oy, if c == 5 { 115.0 } else { 150.0 }, 90.0];
            let kind = match r {
                0 => BalloonBodyKind::Ellipse,
                1 => BalloonBodyKind::RoundedRect([18.0; 4]),
                2 => BalloonBodyKind::Burst { reps: 12, depth: 0.25, phase: 0.0 },
                3 => BalloonBodyKind::Cloud { reps: 10, depth: 0.9, phase: 0.0 },
                4 => BalloonBodyKind::Wavy { reps: 8, depth: 0.15, phase: 0.0 },
                _ => { let (g, rl) = drawn_hole(ox, oy, frame[2]); BalloonBodyKind::Drawn { geometry: g, rule: rl } }
            };
            let base = BalloonRecipe::single(kind, frame, 0.0, None).unwrap();
            let a_bot = base.body(1).unwrap().attachment(0.5).unwrap().point;
            let recipe = match c {
                0 => base.add_tail(1, 0.5, open(a_bot, [a_bot[0] + 40.0, a_bot[1] + 62.0]), 22.0, BalloonTailKind::Pointed).unwrap().0,
                1 => base.add_tail(1, 0.5, curved(a_bot, [a_bot[0] + 45.0, a_bot[1] + 28.0], [a_bot[0] + 10.0, a_bot[1] + 68.0]), 22.0, BalloonTailKind::Pointed).unwrap().0,
                2 => base.add_tail(1, 0.5, open(a_bot, [a_bot[0] + 35.0, a_bot[1] + 55.0]), 16.0, BalloonTailKind::Round).unwrap().0,
                3 => base.add_tail(1, 0.5, curved(a_bot, [a_bot[0] + 40.0, a_bot[1] + 25.0], [a_bot[0] + 55.0, a_bot[1] + 58.0]), 16.0, BalloonTailKind::Round).unwrap().0,
                4 => base.add_tail(1, 0.5, curved(a_bot, [a_bot[0] + 25.0, a_bot[1] + 32.0], [a_bot[0] + 5.0, a_bot[1] + 72.0]), 20.0, BalloonTailKind::Bubbles { count: 3, last_fraction: 0.4 }).unwrap().0,
                _ => {
                    let (with2, b2) = base.add_body(BalloonBodyKind::Ellipse, [ox + 148.0, oy + 22.0, 82.0, 68.0], 0.0, None, 1.0).unwrap();
                    let (a_frac, a_r) = with2.body(1).unwrap().nearest_attachment([ox + 189.0, oy + 56.0]).unwrap();
                    let (b_frac, b_l) = with2.body(b2).unwrap().nearest_attachment([ox + 58.0, oy + 45.0]).unwrap();
                    with2.add_tail(1, a_frac, open(a_r.point, b_l.point), 20.0, BalloonTailKind::Link { other_body: b2, other_attach: b_frac, other_width: 14.0 }).unwrap().0
                }
            };
            records.push(Record::Path(PathItem::new_balloon(ItemId(next_id), recipe, style.clone()).unwrap()));
            next_id += 1;
        }
    }
    let oy = 6.0 * ch + 18.0;
    let overlap = BalloonRecipe::single(BalloonBodyKind::Ellipse, [22.0, oy, 130.0, 82.0], 0.0, None).unwrap()
        .add_body(BalloonBodyKind::Cloud { reps: 10, depth: 0.9, phase: 0.0 }, [112.0, oy + 35.0, 120.0, 82.0], 0.0, None, 1.0).unwrap().0;
    records.push(Record::Path(PathItem::new_balloon(ItemId(next_id), overlap, style.clone()).unwrap()));
    next_id += 1;

    let grown = BalloonRecipe::single(BalloonBodyKind::Ellipse, [282.0, oy, 110.0, 70.0], 0.0, Some([282.0, oy])).unwrap()
        .add_tail(1, 0.5, open([337.0, oy + 70.0], [337.0, oy + 145.0]), 20.0, BalloonTailKind::Pointed).unwrap().0
        .with_body_scales(&[(1, 1.35)]).unwrap();
    records.push(Record::Path(PathItem::new_balloon(ItemId(next_id), grown, style.clone()).unwrap()));
    next_id += 1;

    let cut_rect = [585.0, oy - 10.0, 180.0, 165.0];
    let cut_recipe = BalloonRecipe::single(BalloonBodyKind::Cloud { reps: 10, depth: 0.9, phase: 0.0 }, [542.0, oy, 160.0, 95.0], 0.0, None).unwrap()
        .add_tail(1, 0.5, open([622.0, oy + 95.0], [650.0, oy + 150.0]), 22.0, BalloonTailKind::Pointed).unwrap().0;
    let mut cut_path = PathItem::new_balloon(ItemId(next_id), cut_recipe, style.clone()).unwrap();
    cut_path.clip = Some(Arc::new(rect_clip(cut_rect).unwrap()));
    records.push(Record::Path(cut_path));
    next_id += 1;

    let aligned = BalloonRecipe::single(BalloonBodyKind::RoundedRect([14.0; 4]), [802.0, oy + 10.0, 120.0, 80.0], 0.0, None).unwrap()
        .add_body(BalloonBodyKind::RoundedRect([14.0; 4]), [862.0, oy + 10.0, 120.0, 80.0], 0.0, None, 1.0).unwrap().0;
    records.push(Record::Path(PathItem::new_balloon(ItemId(next_id), aligned, style.clone()).unwrap()));
    next_id += 1;

    let multi = BalloonRecipe::single(BalloonBodyKind::Ellipse, [1062.0, oy, 110.0, 68.0], 0.0, None).unwrap();
    let (multi, mb2) = multi.add_body(BalloonBodyKind::Cloud { reps: 9, depth: 0.9, phase: 0.0 }, [1175.0, oy + 18.0, 110.0, 68.0], 0.1, None, 1.0).unwrap();
    let (multi, mb3) = multi.add_body(BalloonBodyKind::Burst { reps: 10, depth: 0.25, phase: 0.0 }, [1305.0, oy + 2.0, 110.0, 72.0], -0.1, None, 1.0).unwrap();
    let (multi, mb4) = multi.add_body(BalloonBodyKind::Wavy { reps: 8, depth: 0.15, phase: 0.0 }, [1155.0, oy + 95.0, 130.0, 62.0], 0.0, None, 1.0).unwrap();
    let (multi, _) = multi.add_tail(1, 0.5, open([1117.0, oy + 68.0], [1085.0, oy + 145.0]), 18.0, BalloonTailKind::Pointed).unwrap();
    let (multi, _) = multi.add_tail(mb2, 0.25, open([1285.0, oy + 52.0], [1305.0, oy + 38.0]), 16.0, BalloonTailKind::Link { other_body: mb3, other_attach: 0.75, other_width: 14.0 }).unwrap();
    let (multi, _) = multi.add_tail(mb4, 0.25, curved([1285.0, oy + 126.0], [1355.0, oy + 135.0], [1425.0, oy + 145.0]), 16.0, BalloonTailKind::Bubbles { count: 3, last_fraction: 0.4 }).unwrap();
    records.push(Record::Path(PathItem::new_balloon(ItemId(next_id), multi, style.clone()).unwrap()));
    next_id += 1;

    let oy8 = 7.0 * ch + 22.0;
    for (i, kind) in [
        BalloonBodyKind::Cloud { reps: 14, depth: 0.9, phase: 0.0 },
        BalloonBodyKind::Burst { reps: 16, depth: 0.25, phase: 0.0 },
        BalloonBodyKind::Wavy { reps: 14, depth: 0.15, phase: 0.0 },
    ].into_iter().enumerate() {
        let wide = BalloonRecipe::single(kind.clone(), [40.0 + i as f64 * 490.0, oy8, 360.0, 120.0], 0.0, None).unwrap();
        records.push(Record::Path(PathItem::new_balloon(ItemId(next_id), wide, style.clone()).unwrap()));
        next_id += 1;
        let tall = BalloonRecipe::single(kind, [175.0 + i as f64 * 490.0, oy8 + 165.0, 90.0, 270.0], 0.0, None).unwrap();
        records.push(Record::Path(PathItem::new_balloon(ItemId(next_id), tall, style.clone()).unwrap()));
        next_id += 1;
    }
    records.push(shape(1, [0.0, 0.0, extent[0] as f64, extent[1] as f64], [0.85, 0.89, 0.94, 1.0]));

    let (editor, _) = document(extent, records);
    let doc = editor.document();
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let pixels = native(&mut r, doc);
    let w = extent[0] as usize;
    let bg = pixels[0];
    let cut_y = (oy + 45.0) as usize;
    let px_out = pixels[cut_y * w + 560];
    let px_edge = pixels[cut_y * w + 585];
    let px_in = pixels[cut_y * w + 620];
    assert!((px_out[0] - bg[0]).abs() < 0.02, "outside panel cut must show background {bg:?}, got {px_out:?}");
    assert!(px_in[0] > 0.95 && px_in[1] > 0.95, "inside panel cut must show white fill, got {px_in:?}");
    assert!(px_edge[0] > bg[0] - 0.05, "panel cut edge must not draw a dark stroke, got {px_edge:?}");
}

#[test]
fn edited_selection_drag_previews_current_content_not_stale_image() {
    use layer_core::authored::text::{BalloonBodyKind, BalloonRecipe, Frame, Operand, Padding, Region};
    let extent = [512u32, 450u32];
    let full_view = layer_render::ViewState { width_px: 512, height_px: 450, document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let half_view = layer_render::ViewState { width_px: 256, height_px: 225, document_to_surface: [0.5, 0., 0., 0.5, 0., 0.] };
    let around = |center: [f64; 2], degrees: f64, scale: f64| {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let [a, b, c, d] = [cos * scale, sin * scale, -sin * scale, cos * scale];
        layer_core::authored::Affine64([a, b, c, d, center[0] - a * center[0] - c * center[1], center[1] - b * center[0] - d * center[1]])
    };
    let place = |x: f64, y: f64| layer_core::authored::Affine64([1., 0., 0., 1., x, y]);
    let differing = |a: &[f32], b: &[f32]| a.iter().zip(b).filter(|(x, y)| (*x - *y).abs() > 0.15).count();
    let new_presenter = |r: &WgpuRasterizer| {
        crate::present::ViewportPresenter::for_surface(r, wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb).unwrap()
    };
    let shown = |r: &WgpuRasterizer, presenter: &mut crate::present::ViewportPresenter, view: layer_render::ViewState, split: bool| -> Vec<f32> {
        if !split { return display(r).into_iter().flatten().collect(); }
        let (tex, target) = crate::create_target(r.device(), [view.width_px, view.height_px], wgpu::TextureFormat::Rgba8UnormSrgb, "motion preview");
        pollster::block_on(presenter.prepare(r)).unwrap();
        presenter.present(r, &target, view, [1.; 4]).unwrap();
        crate::layer_tests::page_bytes(r, &tex).into_iter().map(|v| f32::from(v) / 255.).collect()
    };
    let mut fresh = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut fresh_presenter = new_presenter(&fresh);
    let (mut ref_editor, ref_layer) = document(extent, Vec::new());
    let mut fresh_shown = |doc: &layer_core::Document, layer: OccurrenceHandle, view: layer_render::ViewState, split: bool| {
        let obj = doc.scene().vector_layer(layer).unwrap().clone();
        ref_editor.perform(ref_editor.document().vector_object_edit(ref_layer, obj).unwrap()).unwrap();
        let mut occ = ref_editor.document().scene().occurrence(ref_layer).unwrap().clone();
        occ.opacity = doc.scene().occurrence(layer).unwrap().opacity;
        ref_editor.perform(layer_core::Edit::Occurrence(layer_core::RecordChange::replace(&ref_editor.document().artwork.occurrences, ref_layer, Some(occ)).unwrap())).unwrap();
        submit_ready(&mut fresh, FramePacket { view, ..packet(ref_editor.document().scene(), extent) });
        shown(&fresh, &mut fresh_presenter, view, split)
    };
    let mut check_drags = |r: &mut WgpuRasterizer, presenter: &mut crate::present::ViewportPresenter, editor: &layer_core::Editor, layer: OccurrenceHandle, items: &Arc<std::collections::BTreeSet<ItemId>>, view: layer_render::ViewState, split: bool, label: &str| {
        submit_ready(r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
        let bounds = editor.document().scene().vector_layer(layer).unwrap().items_bounds(items).unwrap();
        let center = [(bounds[0] + bounds[2]) * 0.5, (bounds[1] + bounds[3]) * 0.5];
        let resting = fresh_shown(editor.document(), layer, view, split);
        for (kind, transform) in [("move", translation([48., -30.])), ("scale", around(center, 0., 1.25)), ("turn", around(center, 25., 1.0))] {
            r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform }));
            submit_ready(r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
            assert_eq!(r.display_motion().is_some(), split, "{label} {kind}: route");
            let actual = shown(r, presenter, view, split);
            let moved = committed(editor, layer, items, transform);
            let expected = fresh_shown(moved.document(), layer, view, split);
            let (error, moved_by) = (differing(&actual, &expected), differing(&resting, &expected));
            assert!(moved_by > 200 && error * 10 < moved_by, "{label} {kind}: preview differs from committed ({error} vs {moved_by})");
        }
        r.set_vector_motion(None);
        submit_ready(r, FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) });
    };
    let commit = |editor: &mut layer_core::Editor, layer: OccurrenceHandle, object: VectorObject| {
        let edit = editor.document().vector_object_edit(layer, object).unwrap();
        editor.perform(edit).unwrap();
    };
    let neighbor_toggle = |editor: &mut layer_core::Editor, layer: OccurrenceHandle, neighbor: ItemId, rgba: [f32; 4]| {
        let object = editor.document().scene().vector_layer(layer).unwrap().clone();
        let Record::Path(path) = shape(neighbor.0, [20., 20., 95., 95.], rgba) else { unreachable!() };
        commit(editor, layer, object.replace_paths(&[path]).unwrap());
    };
    let distort_box = |object: &VectorObject, tid: ItemId| {
        let [x0, y0, x1, y1] = object.text_room(tid).unwrap();
        let (w, h) = (x1 - x0, y1 - y0);
        object.distort_text(tid, Some([[x0, y0], [x1, y0 + h * 0.25], [x1 + w * 0.15, y1 + h * 0.2], [x0 - w * 0.1, y1 - h * 0.1]])).unwrap()
    };
    let revs = |r: &WgpuRasterizer| r.scene.as_ref().map_or(0, |s| s.vectors.motion_revision);

    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut p = new_presenter(&r);
    for (route, opacity) in [("presented", 1f32), ("composed", 0.85f32)] {
        let split = opacity == 1.;
        let (story, frame, result) = block_letter(70., [0.9, 0.15, 0.1, 1.]);
        let base = VectorObject::from_records(vec![shape(90, [20., 20., 95., 95.], [0.2, 0.3, 0.8, 1.])]);
        let (object, tid) = base.with_text(&story, &frame, &result, &[], place(180., 160.)).unwrap();
        let (mut editor, layer) = document(extent, Vec::new());
        commit(&mut editor, layer, object);
        let mut occ = editor.document().scene().occurrence(layer).unwrap().clone();
        occ.opacity = opacity;
        editor.perform(layer_core::Edit::Occurrence(layer_core::RecordChange::replace(&editor.document().artwork.occurrences, layer, Some(occ)).unwrap())).unwrap();
        let items = Arc::new(std::collections::BTreeSet::from([tid]));
        r.set_vector_selection(Some(&layer_core::authored::VectorItemSelection { layer, items: items.clone() }));
        submit_ready(&mut r, FramePacket { view: full_view, ..packet(editor.document().scene(), extent) });
        check_drags(&mut r, &mut p, &editor, layer, &items, full_view, split, &format!("text/{route}/initial"));
        let cur = editor.document().scene().vector_layer(layer).unwrap().clone();
        commit(&mut editor, layer, cur.transform_items(&items, around([215., 195.], 0., 1.8), true).unwrap());
        check_drags(&mut r, &mut p, &editor, layer, &items, full_view, split, &format!("text/{route}/scale"));
        let cur = editor.document().scene().vector_layer(layer).unwrap().clone();
        if split {
            let before_drag = revs(&r);
            for step in 1..=5 {
                let bent = cur.bend_text(tid, Some((1, false, 0.09 * f64::from(step)))).unwrap();
                commit(&mut editor, layer, bent);
                r.submit(FramePacket { view: full_view, composite_all: false, ..packet(editor.document().scene(), extent) }).unwrap();
                r.wait_idle().unwrap();
            }
            assert_eq!(revs(&r) - before_drag, 0, "continuous bend steps defer speculative motion preparation");
            submit_ready(&mut r, FramePacket { view: full_view, composite_all: false, ..packet(editor.document().scene(), extent) });
            assert_eq!(revs(&r) - before_drag, 1, "resting after bend prepares the moving image once");
        } else {
            commit(&mut editor, layer, cur.bend_text(tid, Some((1, false, 0.45))).unwrap());
        }
        check_drags(&mut r, &mut p, &editor, layer, &items, full_view, split, &format!("text/{route}/bend"));
        let cur = editor.document().scene().vector_layer(layer).unwrap().clone();
        commit(&mut editor, layer, distort_box(&cur, tid));
        check_drags(&mut r, &mut p, &editor, layer, &items, full_view, split, &format!("text/{route}/distort"));
        let cur = editor.document().scene().vector_layer(layer).unwrap().clone();
        let (cs, cf, cr) = block_letter(70., [0.1, 0.85, 0.2, 1.]);
        commit(&mut editor, layer, cur.replace_text(tid, &cs, &cf, &cr, &[], place(180., 160.)).unwrap());
        check_drags(&mut r, &mut p, &editor, layer, &items, full_view, split, &format!("text/{route}/color"));
        let cur = editor.document().scene().vector_layer(layer).unwrap().clone();
        let (fs, ff, fr) = block_letter(130., [0.1, 0.85, 0.2, 1.]);
        commit(&mut editor, layer, cur.replace_text(tid, &fs, &ff, &fr, &[], place(180., 160.)).unwrap());
        check_drags(&mut r, &mut p, &editor, layer, &items, full_view, split, &format!("text/{route}/font-size"));
        editor.undo().unwrap();
        check_drags(&mut r, &mut p, &editor, layer, &items, full_view, split, &format!("text/{route}/undo"));
        editor.redo().unwrap();
        check_drags(&mut r, &mut p, &editor, layer, &items, full_view, split, &format!("text/{route}/redo"));
        neighbor_toggle(&mut editor, layer, ItemId(90), [0.95, 0.8, 0.1, 1.]);
        check_drags(&mut r, &mut p, &editor, layer, &items, full_view, split, &format!("text/{route}/other-item"));
        submit_ready(&mut r, FramePacket { view: half_view, composite_all: false, ..packet(editor.document().scene(), extent) });
        let cur = editor.document().scene().vector_layer(layer).unwrap().clone();
        commit(&mut editor, layer, cur.bend_text(tid, Some((1, false, -0.45))).unwrap());
        check_drags(&mut r, &mut p, &editor, layer, &items, half_view, split, &format!("text/{route}/zoom-change"));
    }

    let (mut editor, layer) = document(extent, vec![shape(1, [170., 150., 260., 220.], [0.9, 0.2, 0.15, 1.]), shape(90, [20., 20., 95., 95.], [0.2, 0.3, 0.8, 1.])]);
    let items = Arc::new(std::collections::BTreeSet::from([ItemId(1)]));
    r.set_vector_selection(Some(&layer_core::authored::VectorItemSelection { layer, items: items.clone() }));
    submit_ready(&mut r, FramePacket { view: full_view, ..packet(editor.document().scene(), extent) });
    check_drags(&mut r, &mut p, &editor, layer, &items, full_view, true, "shape/initial");
    let cur = editor.document().scene().vector_layer(layer).unwrap().clone();
    commit(&mut editor, layer, cur.transform_items(&items, around([215., 185.], 0., 1.8), true).unwrap());
    check_drags(&mut r, &mut p, &editor, layer, &items, full_view, true, "shape/scale");
    let cur = editor.document().scene().vector_layer(layer).unwrap().clone();
    let Record::Path(recolored) = shape(1, [150., 130., 310., 250.], [0.1, 0.8, 0.25, 1.]) else { unreachable!() };
    commit(&mut editor, layer, cur.replace_paths(&[recolored]).unwrap());
    check_drags(&mut r, &mut p, &editor, layer, &items, full_view, true, "shape/color");
    editor.undo().unwrap();
    check_drags(&mut r, &mut p, &editor, layer, &items, full_view, true, "shape/undo");
    editor.redo().unwrap();
    check_drags(&mut r, &mut p, &editor, layer, &items, full_view, true, "shape/redo");
    neighbor_toggle(&mut editor, layer, ItemId(90), [0.95, 0.8, 0.1, 1.]);
    check_drags(&mut r, &mut p, &editor, layer, &items, full_view, true, "shape/other-item");
    submit_ready(&mut r, FramePacket { view: half_view, composite_all: false, ..packet(editor.document().scene(), extent) });
    let cur = editor.document().scene().vector_layer(layer).unwrap().clone();
    commit(&mut editor, layer, cur.transform_items(&items, around([230., 190.], 0., 0.75), true).unwrap());
    check_drags(&mut r, &mut p, &editor, layer, &items, half_view, true, "shape/zoom-change");

    let balloon_style = |rgba: [f32; 4]| Arc::new(Style::new(vec![
        PaintEntry::Fill(Fill { paint: paint(rgba), unknown: None }),
        PaintEntry::Stroke(Stroke::new(paint([0.05, 0.05, 0.08, 1.]), 4.)),
    ]));
    let linked_frame = Frame::area(vec![Region { operands: Box::from([Operand::Linked { link: 0, part_key: 1 }]), padding: Padding::Disk(8.) }]);
    let recipe = BalloonRecipe::single(BalloonBodyKind::Ellipse, [140., 120., 200., 130.], 0., None).unwrap();
    let (bs, _, br) = block_letter(55., [0.9, 0.15, 0.1, 1.]);
    let base = VectorObject::from_records(vec![shape(90, [20., 20., 95., 95.], [0.2, 0.3, 0.8, 1.])]);
    let (object, bid, tid) = base.with_balloon_and_text(recipe, balloon_style([1., 0.88, 0.68, 1.]), &bs, &linked_frame, &br, &[], place(210., 155.)).unwrap();
    let (mut editor, layer) = document(extent, Vec::new());
    commit(&mut editor, layer, object);
    let items = Arc::new(std::collections::BTreeSet::from([bid, tid]));
    r.set_vector_selection(Some(&layer_core::authored::VectorItemSelection { layer, items: items.clone() }));
    submit_ready(&mut r, FramePacket { view: full_view, ..packet(editor.document().scene(), extent) });
    check_drags(&mut r, &mut p, &editor, layer, &items, full_view, true, "balloon/initial");
    let cur = editor.document().scene().vector_layer(layer).unwrap().clone();
    commit(&mut editor, layer, cur.transform_items(&items, around([240., 185.], 0., 1.4), true).unwrap());
    check_drags(&mut r, &mut p, &editor, layer, &items, full_view, true, "balloon/scale");
    let cur = editor.document().scene().vector_layer(layer).unwrap().clone();
    commit(&mut editor, layer, cur.bend_text(tid, Some((1, false, 0.45))).unwrap());
    check_drags(&mut r, &mut p, &editor, layer, &items, full_view, true, "balloon/bend");
    let cur = editor.document().scene().vector_layer(layer).unwrap().clone();
    commit(&mut editor, layer, distort_box(&cur, tid));
    check_drags(&mut r, &mut p, &editor, layer, &items, full_view, true, "balloon/distort");
    let cur = editor.document().scene().vector_layer(layer).unwrap().clone();
    let mut bpath = cur.path_item(bid).unwrap().clone();
    bpath.style = balloon_style([0.25, 0.75, 0.45, 1.]);
    let (cs, _, cr) = block_letter(55., [0.1, 0.2, 0.9, 1.]);
    let cur = cur.replace_paths(&[bpath]).unwrap();
    commit(&mut editor, layer, cur.replace_text(tid, &cs, &linked_frame, &cr, &[], place(210., 155.)).unwrap());
    check_drags(&mut r, &mut p, &editor, layer, &items, full_view, true, "balloon/color");
    let cur = editor.document().scene().vector_layer(layer).unwrap().clone();
    let (fs, _, fr) = block_letter(105., [0.1, 0.2, 0.9, 1.]);
    commit(&mut editor, layer, cur.replace_text(tid, &fs, &linked_frame, &fr, &[], place(185., 135.)).unwrap());
    check_drags(&mut r, &mut p, &editor, layer, &items, full_view, true, "balloon/font-size");
    editor.undo().unwrap();
    check_drags(&mut r, &mut p, &editor, layer, &items, full_view, true, "balloon/undo");
    editor.redo().unwrap();
    check_drags(&mut r, &mut p, &editor, layer, &items, full_view, true, "balloon/redo");
    neighbor_toggle(&mut editor, layer, ItemId(90), [0.95, 0.8, 0.1, 1.]);
    check_drags(&mut r, &mut p, &editor, layer, &items, full_view, true, "balloon/other-item");
    submit_ready(&mut r, FramePacket { view: half_view, composite_all: false, ..packet(editor.document().scene(), extent) });
    let cur = editor.document().scene().vector_layer(layer).unwrap().clone();
    commit(&mut editor, layer, cur.bend_text(tid, Some((1, false, -0.45))).unwrap());
    check_drags(&mut r, &mut p, &editor, layer, &items, half_view, true, "balloon/zoom-change");
    let cur = editor.document().scene().vector_layer(layer).unwrap().clone();
    commit(&mut editor, layer, cur.bend_text(tid, Some((1, false, 0.35))).unwrap());
    r.submit(FramePacket { view: half_view, composite_all: false, ..packet(editor.document().scene(), extent) }).unwrap();
    r.wait_idle().unwrap();
    let immediate = translation([40., -24.]);
    r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: immediate }));
    submit_ready(&mut r, FramePacket { view: half_view, composite_all: false, ..packet(editor.document().scene(), extent) });
    let actual = shown(&r, &mut p, half_view, true);
    let resting = fresh_shown(editor.document(), layer, half_view, true);
    let moved = committed(&editor, layer, &items, immediate);
    let expected = fresh_shown(moved.document(), layer, half_view, true);
    let (error, moved_by) = (differing(&actual, &expected), differing(&resting, &expected));
    assert!(moved_by > 200 && error * 10 < moved_by, "balloon/immediate-drag: preview differs from committed ({error} vs {moved_by})");

    let wide_extent = [768u32, 576u32];
    let (mut wide_ref, wide_ref_layer) = document(wide_extent, Vec::new());
    p.set_target_retention(crate::TargetRetention::Kept);
    let draw = |rt: &mut WgpuRasterizer, pres: &mut crate::present::ViewportPresenter, target: &wgpu::TextureView, scene: SceneView<'_>, view: layer_render::ViewState, composite_all: bool| {
        submit_ready(rt, FramePacket { view, composite_all, ..packet(scene, wide_extent) });
        pollster::block_on(pres.prepare(rt)).unwrap();
        pres.present(rt, target, view, [1.; 4]).unwrap();
    };
    let (ws, wf, wr) = block_letter(50., [0.05, 0.05, 0.05, 1.]);
    let (wide_obj, wide_id) = VectorObject::from_records(Vec::new())
        .with_text(&ws, &wf, &wr, &[], layer_core::authored::Affine64([9.6, 0., 0., 1., 140., 160.]))
        .unwrap();
    for (zoom, scale) in [("100%", 1.0f32), ("50%", 0.5), ("200%", 2.0)] {
        let view = layer_render::ViewState { width_px: (wide_extent[0] as f32 * scale) as u32, height_px: (wide_extent[1] as f32 * scale) as u32, document_to_surface: [scale, 0., 0., scale, 0., 0.] };
        let (target_tex, target_view) = crate::create_target(r.device(), [view.width_px, view.height_px], wgpu::TextureFormat::Rgba8UnormSrgb, "kept wide");
        let (fresh_tex, fresh_view) = crate::create_target(fresh.device(), [view.width_px, view.height_px], wgpu::TextureFormat::Rgba8UnormSrgb, "fresh wide");
        let (mut editor, layer) = document(wide_extent, Vec::new());
        commit(&mut editor, layer, wide_obj.clone());
        let wide_items = Arc::new(std::collections::BTreeSet::from([wide_id]));
        r.set_vector_motion(None);
        r.set_vector_selection(Some(&layer_core::authored::VectorItemSelection { layer, items: wide_items.clone() }));
        draw(&mut r, &mut p, &target_view, editor.document().scene(), view, true);
        let move_t = translation([-120., 120.]);
        r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: wide_items.clone(), transform: move_t }));
        draw(&mut r, &mut p, &target_view, editor.document().scene(), view, false);
        let moved_obj = editor.document().scene().vector_layer(layer).unwrap().transform_items(&wide_items, move_t, true).unwrap();
        commit(&mut editor, layer, moved_obj);
        r.set_vector_motion(None);
        draw(&mut r, &mut p, &target_view, editor.document().scene(), view, false);
        let bounds = editor.document().scene().vector_layer(layer).unwrap().items_bounds(&wide_items).unwrap();
        let center = [(bounds[0] + bounds[2]) * 0.5, (bounds[1] + bounds[3]) * 0.5];
        for (phase, apply) in [("cancel", false), ("release", true)] {
            for step in 1..=15 {
                r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: wide_items.clone(), transform: around(center, f64::from(step) * 3., 1.) }));
                draw(&mut r, &mut p, &target_view, editor.document().scene(), view, false);
            }
            if apply {
                let turned = editor.document().scene().vector_layer(layer).unwrap().transform_items(&wide_items, around(center, 45., 1.), true).unwrap();
                commit(&mut editor, layer, turned);
            }
            r.set_vector_motion(None);
            draw(&mut r, &mut p, &target_view, editor.document().scene(), view, false);
            commit(&mut wide_ref, wide_ref_layer, editor.document().scene().vector_layer(layer).unwrap().clone());
            draw(&mut fresh, &mut fresh_presenter, &fresh_view, wide_ref.document().scene(), view, true);
            let (actual, expected) = (crate::layer_tests::page_bytes(&r, &target_tex), crate::layer_tests::page_bytes(&fresh, &fresh_tex));
            if actual != expected {
                let bad = actual.as_chunks::<4>().0.iter().zip(expected.as_chunks::<4>().0).filter(|(a, e)| a != e).count();
                panic!("wide-text/{zoom}/{phase}: kept target had {bad} differing pixels");
            }
        }
    }
}

#[test]
fn editing_a_vector_layer_and_zooming_out_settles_with_exact_cells() {
    let extent = [1200u32, 900u32];
    let view_at = |zoom: f32| layer_render::ViewState {
        width_px: (extent[0] as f32 * zoom) as u32,
        height_px: (extent[1] as f32 * zoom) as u32,
        document_to_surface: [zoom, 0., 0., zoom, 0., 0.],
    };
    let mut recs: Vec<Record> = (0..64).map(|i| {
        let x = 40. + (i % 8) as f64 * 45.;
        let y = 40. + (i / 8) as f64 * 45.;
        shape(i + 1, [x, y, x + 36., y + 36.], [0.9, 0.15, 0.1, 1.])
    }).collect();
    recs.extend((0..64).map(|i| {
        let x = 580. + (i % 8) as f64 * 45.;
        let y = 40. + (i / 8) as f64 * 45.;
        shape(100 + i, [x, y, x + 36., y + 36.], [0.1, 0.55, 0.9, 1.])
    }));
    recs.extend((0..64).map(|i| {
        let x = 1040. + (i % 4) as f64 * 32.;
        let y = 40. + (i / 4) as f64 * 24.;
        shape(200 + i, [x, y, x + 24., y + 18.], [0.15, 0.75, 0.25, 1.])
    }));
    let (mut editor, layer) = document(extent, recs);
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    let mut fresh = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    let (mut ref_editor, ref_layer) = document(extent, Vec::new());
    let settle_and_check = |r: &mut WgpuRasterizer, fresh: &mut WgpuRasterizer, ref_editor: &mut layer_core::Editor, editor: &layer_core::Editor, zoom: f32, expected_level: i32, label: &str| {
        let view = view_at(zoom);
        let frame = FramePacket { view, composite_all: false, ..packet(editor.document().scene(), extent) };
        crate::test_support::submit_ready(r, frame).unwrap();
        let mut frames = 1;
        while r.next_frame() == layer_render::FrameDemand::Work {
            assert!(frames < 40, "{label}: display never settled after {frames} frames: {:?}", r.outstanding_terms());
            r.wait_idle().unwrap();
            crate::test_support::submit_ready(r, FramePacket { reset_layers: false, ..frame }).unwrap();
            frames += 1;
        }
        r.wait_idle().unwrap();
        let cache = r.scale_display.as_ref().unwrap();
        assert_eq!(cache.plan.level, expected_level, "{label}: level");
        let cells = cache.exact_cells();
        assert!(cells.len() > 1, "{label}: expected multiple cells, got {cells:?}");
        assert!(cells.iter().all(|(_, exact)| *exact), "{label}: edited and untouched cells must all end exact: {cells:?}");
        let obj = editor.document().scene().vector_layer(layer).unwrap().clone();
        ref_editor.perform(ref_editor.document().vector_object_edit(ref_layer, obj).unwrap()).unwrap();
        submit_ready(fresh, FramePacket { view, ..packet(ref_editor.document().scene(), extent) });
        assert!(max_error(&display(r), &display(fresh)) < 1e-5, "{label}: display must match a fresh render");
    };
    let edit_first = |editor: &mut layer_core::Editor, rgba: [f32; 4]| {
        let object = editor.document().scene().vector_layer(layer).unwrap().clone();
        let Record::Path(path) = shape(1, [40., 40., 180., 160.], rgba) else { unreachable!() };
        editor.perform(editor.document().vector_object_edit(layer, object.replace_paths(&[path]).unwrap()).unwrap()).unwrap();
    };

    submit_ready(&mut r, FramePacket { view: view_at(1.), ..packet(editor.document().scene(), extent) });
    edit_first(&mut editor, [0.95, 0.75, 0.1, 1.]);
    settle_and_check(&mut r, &mut fresh, &mut ref_editor, &editor, 1., 0, "edit at 100%");
    settle_and_check(&mut r, &mut fresh, &mut ref_editor, &editor, 0.5, 1, "zoom out 100% -> 50%");
    settle_and_check(&mut r, &mut fresh, &mut ref_editor, &editor, 0.25, 2, "zoom out 50% -> 25%");
    settle_and_check(&mut r, &mut fresh, &mut ref_editor, &editor, 1., 0, "zoom back in 25% -> 100%");

    edit_first(&mut editor, [0.55, 0.15, 0.85, 1.]);
    settle_and_check(&mut r, &mut fresh, &mut ref_editor, &editor, 1., 0, "second edit at 100%");
    settle_and_check(&mut r, &mut fresh, &mut ref_editor, &editor, 0.25, 2, "zoom out 100% -> 25%");
    settle_and_check(&mut r, &mut fresh, &mut ref_editor, &editor, 0.5, 1, "zoom in 25% -> 50%");

    edit_first(&mut editor, [0.1, 0.8, 0.7, 1.]);
    settle_and_check(&mut r, &mut fresh, &mut ref_editor, &editor, 1., 0, "third edit at 100%");
    crate::test_support::submit_ready(&mut r, FramePacket { view: view_at(0.5), composite_all: false, ..packet(editor.document().scene(), extent) }).unwrap();
    r.wait_idle().unwrap();
    for step in 1..=3 {
        let x = 40. + f64::from(step) * 20.;
        let object = editor.document().scene().vector_layer(layer).unwrap().clone();
        let Record::Path(path) = shape(1, [x, 40., x + 36., 76.], [0.1, 0.8, 0.7, 1.]) else { unreachable!() };
        editor.perform(editor.document().vector_object_edit(layer, object.replace_paths(&[path]).unwrap()).unwrap()).unwrap();
        crate::test_support::submit_ready(&mut r, FramePacket { view: view_at(0.5), composite_all: false, ..packet(editor.document().scene(), extent) }).unwrap();
        r.wait_idle().unwrap();
    }
    settle_and_check(&mut r, &mut fresh, &mut ref_editor, &editor, 0.5, 1, "drag on coarse 50% then rest");
    let object = editor.document().scene().vector_layer(layer).unwrap().clone();
    let Record::Path(path) = shape(1, [40., 40., 76., 76.], [0.85, 0.25, 0.5, 1.]) else { unreachable!() };
    editor.perform(editor.document().vector_object_edit(layer, object.replace_paths(&[path]).unwrap()).unwrap()).unwrap();
    let counts = crate::test_support::PassCounts::snapshot();
    let (since, before) = (r.scene.as_ref().unwrap().vectors.frame, r.scene.as_ref().unwrap().vectors.derived_paths());
    crate::test_support::submit_ready(&mut r, FramePacket { view: view_at(0.5), composite_all: false, ..packet(editor.document().scene(), extent) }).unwrap();
    r.wait_idle().unwrap();
    assert!(crate::test_support::PassCounts::snapshot().delta(counts).destination_units <= 2, "settled 50% edit evaluates only the touched cell");
    assert!(derivation_work(&r, since, before).1 < 64, "settled 50% edit keeps partial tile repaint");
    assert!(r.scale_display.as_ref().unwrap().exact_cells().iter().all(|(_, exact)| *exact), "settled 50% edit ends exact on its own frame");
    let rest_counts = crate::test_support::PassCounts::snapshot();
    submit_ready(&mut r, FramePacket { view: view_at(0.5), composite_all: false, ..packet(editor.document().scene(), extent) });
    assert_eq!(crate::test_support::PassCounts::snapshot().delta(rest_counts).destination_units, 0, "settled 50% edit evaluates no extra cells at rest");
}

#[test]
fn a_zoomed_view_is_composed_alike_with_text_shown_or_hidden() {
    let extent = [1366u32, 904u32];
    let text = || VectorObject::from_records((0..12u64).map(|i| shape(i + 1, [200. + i as f64 * 60., 300., 240. + i as f64 * 60., 380.], [0.1, 0.1, 0.1, 1.])).collect());
    let walk = |layers: usize, shown: bool| {
        let mut artwork = layer_core::authored::Artwork::new(extent).unwrap();
        let (photo, _) = crate::test_support::add_paint(&mut artwork, "Photo", extent);
        let layer_core::authored::OccurrenceContent::Paint(paint) = artwork.occurrences.get(photo).unwrap().content else { unreachable!() };
        artwork.paint.get_mut(paint).unwrap().base = Some(layer_core::authored::PaintBase::new(layer_core::color::source::rgba8_source(extent, |x, y| [x as u8, y as u8, (x ^ y) as u8, 255]).into()));
        let mut editor = layer_core::Editor::new(layer_core::Document::from_artwork(artwork).unwrap());
        for _ in 0..layers {
            let (handle, edit) = editor.document().create_vector_layer_edit("Text", text(), None, 0).unwrap();
            editor.perform(edit).unwrap();
            let mut occurrence = editor.document().artwork.occurrences.get(handle).unwrap().clone();
            occurrence.visible = shown;
            let edit = layer_core::Edit::Occurrence(layer_core::authored::RecordChange::replace(&editor.document().artwork.occurrences, handle, Some(occurrence)).unwrap());
            editor.perform(edit).unwrap();
        }
        let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
        [0.82f32, 3.4, 1.2, 4.5, 0.4, 2.2, 16., 1., 0.8].map(|zoom| {
            let view = layer_render::ViewState { width_px: 1180, height_px: 820, document_to_surface: [zoom, 0., 0., zoom, 590. - 683. * zoom, 410. - 452. * zoom] };
            submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
            let cache = r.scale_display.as_ref().unwrap();
            assert!(cache.plan.level >= 0, "{layers} text layers, shown {shown}: {zoom}x is composed finer than the canvas at level {}", cache.plan.level);
            assert!(r.presentation_page(Some(view)).unwrap().is_whole(), "{layers} text layers, shown {shown}: {zoom}x settles without a gap");
            cache.plan
        })
    };
    for layers in [1, 8] {assert!(walk(layers, true) == walk(layers, false), "{layers} text layers change the composed window");}
}

#[test]
fn ink_profile_invalidates_outline_reuse_and_preview_damage() {
    use layer_core::authored::vector::{InkProfile, InkStop};
    use layer_core::color::{RgbColor, RgbSpace};
    let s = |segment, t, rgba, flow| InkStop { segment, t, rgba, flow };
    let geo = Arc::new(PathGeometry::new(vec![Subpath::new(&[[10., 20.], [120., 20.], [240., 20.]].map(Anchor::corner), false)]).unwrap());
    let mk = |space: RgbSpace, base: [f32; 4], stops: Option<Vec<InkStop>>| {
        let mut st = Stroke::new(Paint::color(RgbColor::new(space, base).unwrap()), 10.);
        st.cap = Cap::Round;
        st.join = Join::Round;
        st.ink_profile = stops.map(|v| Arc::new(InkProfile::new(v).unwrap()));
        PathItem::new(ItemId(7), geo.clone(), Arc::new(Style::new(vec![PaintEntry::Stroke(st)])))
    };
    let plain_r = mk(RgbSpace::Srgb, [1., 0., 0., 1.], None);
    let plain_b = mk(RgbSpace::Srgb, [0., 0., 1., 1.], None);
    let base_stops = vec![s(0, 0., [1., 0., 0., 1.], 1.), s(0, 0.5, [0.5, 0.5, 0., 1.], 0.8), s(0, 1., [0., 1., 0., 1.], 1.)];
    let marked = mk(RgbSpace::Srgb, [1., 0., 0., 1.], Some(base_stops.clone()));
    let marked_same = mk(RgbSpace::Srgb, [1., 0., 0., 1.], Some(base_stops.clone()));
    let marked_p3 = mk(RgbSpace::DisplayP3, [1., 0., 0., 1.], Some(base_stops.clone()));
    let marked_base = mk(RgbSpace::Srgb, [0., 1., 0., 1.], Some(base_stops.clone()));
    let mut flow_stops = base_stops;
    flow_stops[1].flow = 0.2;
    let marked_flow = mk(RgbSpace::Srgb, [1., 0., 0., 1.], Some(flow_stops));

    assert!(same_outline(&plain_r.style, &plain_b.style));
    assert!(same_outline(&marked.style, &marked_same.style));
    assert!(!same_outline(&plain_r.style, &marked.style));
    assert!(!same_outline(&marked.style, &marked_flow.style));
    assert!(!same_outline(&marked.style, &marked_p3.style));
    assert!(!same_outline(&marked.style, &marked_base.style));

    assert!(path_damage([0.; 2], Affine64::default(), &plain_r, &marked).is_none());
    assert!(path_damage([0.; 2], Affine64::default(), &marked, &marked_flow).is_none());
    assert!(path_damage([0.; 2], Affine64::default(), &marked, &marked_same).is_some());
}

#[test]
fn marked_vector_ink_invalidates_incremental_previews_replacements_and_undo() {
    use layer_core::color::RgbSpace;
    let extent = [640u32, 160u32];
    let s = |segment, t, rgba, flow| InkStop { segment, t, rgba, flow };
    let geo = Arc::new(PathGeometry::new(vec![Subpath::new(&[[24., 80.], [200., 80.], [380., 80.], [600., 80.]].map(Anchor::corner), false)]).unwrap());
    let mk_path = |space: RgbSpace, base: [f32; 4], width: f64, stops: Option<Vec<InkStop>>| {
        let mut st = Stroke::new(Paint::color(RgbColor::new(space, base).unwrap()), width);
        st.cap = Cap::Round;
        st.join = Join::Round;
        st.ink_profile = stops.map(|v| Arc::new(InkProfile::new(v).unwrap()));
        PathItem::new(ItemId(1), geo.clone(), Arc::new(Style::new(vec![PaintEntry::Stroke(st)])))
    };

    let plain_p = mk_path(RgbSpace::Srgb, [0.9, 0.1, 0.1, 1.], 24., None);
    let base_stops = vec![
        s(0, 0., [1., 0., 0., 1.], 1.),
        s(0, 0.5, [0.5, 0.5, 0., 1.], 1.),
        s(0, 1., [0., 1., 0., 1.], 1.),
        s(1, 0., [0., 0., 1., 1.], 1.),
        s(1, 1., [0., 0., 1., 1.], 1.),
    ];
    let marked_p = mk_path(RgbSpace::Srgb, [0.9, 0.1, 0.1, 1.], 24., Some(base_stops.clone()));
    let distant_p = mk_path(RgbSpace::Srgb, [0.9, 0.1, 0.1, 1.], 24., Some([base_stops.as_slice(), &[s(2, 1., [1., 1., 0., 1.], 0.4)]].concat()));
    let mut arriving_stops = base_stops.clone();
    arriving_stops[2] = s(0, 1., [1., 0., 1., 1.], 1.);
    let arriving_p = mk_path(RgbSpace::Srgb, [0.9, 0.1, 0.1, 1.], 24., Some(arriving_stops));
    let mut flow_stops = base_stops.clone();
    flow_stops[1] = s(0, 0.5, [0.5, 0.5, 0., 1.], 0.15);
    let flow_p = mk_path(RgbSpace::Srgb, [0.9, 0.1, 0.1, 1.], 24., Some(flow_stops));

    let (mut editor, layer) = document(extent, vec![Record::Path(plain_p.clone())]);
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    fn inc_frame(doc: &layer_core::Document, extent: [u32; 2]) -> FramePacket<'_> {
        FramePacket { composite_all: false, ..packet(doc.scene(), extent) }
    }
    submit_ready(&mut r, packet(editor.document().scene(), extent));
    let check_matches_fresh = |r: &mut WgpuRasterizer, doc: &layer_core::Document, label: &str| {
        submit_ready(r, inc_frame(doc, extent));
        let inc = display(r);
        let mut fresh = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        submit_ready(&mut fresh, packet(doc.scene(), extent));
        let err = crate::test_support::max_error(&inc, &display(&fresh));
        assert!(err < 1e-4, "{label}: incremental vs fresh max_error={err}");
        inc
    };

    let apply_path = |editor: &mut layer_core::Editor, p: &PathItem| {
        editor.perform(editor.document().vector_object_edit(layer, VectorObject::from_records(vec![Record::Path(p.clone())])).unwrap()).unwrap();
    };
    let px_plain = check_matches_fresh(&mut r, editor.document(), "initial plain");
    for (rev, (label, next_p)) in (1u64..).zip([
        ("None -> Some", &marked_p),
        ("distant stop", &distant_p),
        ("arriving-only", &arriving_p),
        ("middle flow alone", &flow_p),
        ("Some -> None", &plain_p),
    ]) {
        let before_px = display(&r);
        r.set_vector_preview(Some(layer_render::VectorPreview { owner: layer, paths: Arc::from([next_p.clone()]), revision: rev }));
        submit_ready(&mut r, inc_frame(editor.document(), extent));
        let preview_px = display(&r);
        assert!(crate::test_support::max_error(&preview_px, &before_px) > 0.05, "{label}: preview changes displayed pixels");
        r.set_vector_preview(None);
        submit_ready(&mut r, inc_frame(editor.document(), extent));
        assert!(crate::test_support::max_error(&display(&r), &before_px) < 1e-4, "{label}: withdrawing preview restores pixels");

        apply_path(&mut editor, next_p);
        let after_px = check_matches_fresh(&mut r, editor.document(), label);
        assert!(crate::test_support::max_error(&after_px, &before_px) > 0.05, "{label}: committed edit changes pixels");
        editor.undo().unwrap();
        let undone_px = check_matches_fresh(&mut r, editor.document(), &format!("{label} undo"));
        assert!(crate::test_support::max_error(&undone_px, &before_px) < 1e-4, "{label}: undo restores pixels");
        editor.redo().unwrap();
        check_matches_fresh(&mut r, editor.document(), &format!("{label} redo"));
    }
    assert!(crate::test_support::max_error(&display(&r), &px_plain) < 1e-4);

    let p3_path = mk_path(RgbSpace::DisplayP3, [1., 0., 0., 1.], 24., Some(vec![
        s(0, 0., [1., 0., 0., 1.], 1.),
        s(2, 1., [0., 1., 0., 1.], 0.5),
    ]));
    apply_path(&mut editor, &marked_p);
    submit_ready(&mut r, inc_frame(editor.document(), extent));
    let items: Arc<std::collections::BTreeSet<ItemId>> = Arc::new([ItemId(1)].into_iter().collect());
    r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: translation([0.; 2]) }));
    submit_ready(&mut r, inc_frame(editor.document(), extent));
    let derived = |r: &WgpuRasterizer| r.scene.as_ref().unwrap().vectors.derived_paths();
    let d0 = derived(&r);
    r.set_vector_motion_paths(Some(Arc::from([flow_p.clone()])));
    submit_ready(&mut r, inc_frame(editor.document(), extent));
    assert!(derived(&r) > d0, "ink_profile replacement re-derives");
    let d1 = derived(&r);
    r.set_vector_motion_paths(Some(Arc::from([p3_path.clone()])));
    submit_ready(&mut r, inc_frame(editor.document(), extent));
    assert!(derived(&r) > d1, "marked RgbSpace replacement re-derives");
    let d2 = derived(&r);
    r.set_vector_motion_paths(Some(Arc::from([p3_path.clone()])));
    submit_ready(&mut r, inc_frame(editor.document(), extent));
    assert_eq!(derived(&r), d2, "identical marked replacement reuses derived geometry");
    let rep_px = display(&r);
    r.set_vector_motion_paths(None);
    r.set_vector_motion(None);
    submit_ready(&mut r, inc_frame(editor.document(), extent));
    assert!(crate::test_support::max_error(&rep_px, &display(&r)) > 0.05, "withdrawing marked replacement restores committed line");

    let mut p3_doc = layer_core::Document::from_artwork(layer_core::authored::Artwork::new(extent).unwrap()).unwrap();
    let mut p3_color = p3_doc.composition().color;
    p3_color.space = RgbSpace::DisplayP3;
    p3_doc.artwork.compositions.get_mut(p3_doc.artwork.root).unwrap().color = p3_color;
    p3_doc.artwork.compositions.get_mut(p3_doc.artwork.root).unwrap().blend = layer_core::BlendSpace::Perceptual;
    let mut p3_editor = layer_core::Editor::new(p3_doc);
    let (p3_layer, create) = p3_editor.document().create_vector_layer_edit("V", VectorObject::default(), None, 0).unwrap();
    p3_editor.perform(create).unwrap();
    let mut pr = WgpuRasterizer::new_native_headless(p3_editor.document().composition().color).unwrap();
    let p3_frame = FramePacket { blend_space: layer_core::BlendSpace::Perceptual, ..packet(p3_editor.document().scene(), extent) };
    submit_ready(&mut pr, p3_frame);
    let srgb_ink = mk_path(RgbSpace::Srgb, [1., 0., 0., 1.], 24., Some(vec![
        s(0, 0., [1., 0., 0., 1.], 1.),
        s(2, 1., [0., 0., 1., 0.5], 0.5),
    ]));
    pr.set_vector_preview(Some(layer_render::VectorPreview { owner: p3_layer, paths: Arc::from([srgb_ink.clone()]), revision: 1 }));
    submit_ready(&mut pr, FramePacket { composite_all: false, ..p3_frame });
    let preview_p3 = display(&pr);
    pr.set_vector_preview(None);
    p3_editor.perform(p3_editor.document().vector_object_edit(p3_layer, VectorObject::from_records(vec![Record::Path(srgb_ink.clone())])).unwrap()).unwrap();
    let mut fresh_p3 = WgpuRasterizer::new_native_headless(p3_editor.document().composition().color).unwrap();
    let fresh_p3_frame = FramePacket { blend_space: layer_core::BlendSpace::Perceptual, ..packet(p3_editor.document().scene(), extent) };
    submit_ready(&mut fresh_p3, fresh_p3_frame);
    assert!(crate::test_support::max_error(&preview_p3, &display(&fresh_p3)) < 1e-3, "P3 perceptual ink preview matches committed render");
    let expected_shown = presented(&fresh_p3, fresh_p3_frame.view);
    let mut rep_editor = layer_core::Editor::new(p3_editor.document().clone());
    rep_editor.perform(rep_editor.document().vector_object_edit(p3_layer, VectorObject::from_records(vec![Record::Path(plain_p)])).unwrap()).unwrap();
    let mut rr = WgpuRasterizer::new_native_headless(rep_editor.document().composition().color).unwrap();
    let rep_frame = FramePacket { blend_space: layer_core::BlendSpace::Perceptual, ..packet(rep_editor.document().scene(), extent) };
    submit_ready(&mut rr, rep_frame);
    rr.set_vector_motion(Some(layer_render::VectorMotion { owner: p3_layer, items, transform: translation([0.; 2]) }));
    rr.set_vector_motion_paths(Some(Arc::from([srgb_ink])));
    submit_ready(&mut rr, FramePacket { composite_all: false, ..rep_frame });
    let rep_shown = presented(&rr, rep_frame.view);
    let max_diff = expected_shown.iter().zip(&rep_shown).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
    assert!(max_diff <= 1, "P3 perceptual ink replacement matches committed render: max_diff={max_diff}");
}
