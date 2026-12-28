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
    panic!("vector display must settle");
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
        assert_eq!(levels, BTreeSet::from([0, 5]));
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
    let texture = |r: &WgpuRasterizer| r.scene.as_ref().unwrap().vectors.motion.as_ref().map(|motion| (motion.image.texture.clone(), motion.key.2));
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

struct Filtered { engine: layer_engine::CanvasEngine<WgpuRasterizer>, application: layer_core::authored::EffectHandle }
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
        let mut engine = engine_for(layer_core::Document::from_artwork(artwork).unwrap());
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
    let results = derive_off_thread((0..600).map(|slot| (slot, path.clone())).collect(), level_frame([0.; 2], 0, [64; 2]), Some(Arc::new(move || { let _ = woken.send(()); })));
    wake.recv_timeout(std::time::Duration::from_secs(30)).expect("the derivation wakes the frame it holds");
    assert_eq!(results.try_iter().map(|baked| baked.len()).sum::<usize>(), 600, "every derived path is delivered before the wake");
    assert!(matches!(results.try_recv(), Err(std::sync::mpsc::TryRecvError::Disconnected)), "the woken frame sees the derivation finished");
}

#[test]
fn vector_layers_render_sharp_past_one_hundred_percent_zoom() {
    let extent = [400u32, 300u32];
    let diag = stroke(1, &[[100., 100.], [200., 200.]], 2., [0., 0., 0., 1.]);
    let (editor, _) = document(extent, vec![diag]);
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    let (tex, target) = create_color_target(&r.device, [256, 256], "sharp zoom present");
    let mut presenter = crate::test_support::float_presenter(&r);
    presenter.set_target_retention(crate::TargetRetention::Kept);

    for (zoom, expected_level) in [(4.0f32, -2), (8.0f32, -3), (16.0f32, -4)] {
        let view = layer_render::ViewState {
            width_px: 256,
            height_px: 256,
            document_to_surface: [zoom, 0., 0., zoom, 128. - 150. * zoom, 128. - 150. * zoom],
        };
        submit_ready(&mut r, FramePacket { view, ..packet(editor.document().scene(), extent) });
        assert_eq!(r.scale_display.as_ref().unwrap().plan.level, expected_level, "zoom {zoom}");
        pollster::block_on(presenter.prepare(&r)).unwrap();
        presenter.present(&r, &target, view, [1., 1., 1., 1.]).unwrap();
        r.wait_idle().unwrap();
        let shown = float_pixels(&r, &tex);
        let center_row = 128usize;
        let transitions: usize = (0..255)
            .filter(|&x| (shown[center_row * 256 + x][0] - shown[center_row * 256 + x + 1][0]).abs() > 0.05)
            .count();
        assert!(transitions >= 2, "zoom {zoom}: diagonal stroke must be visible across viewport center");
        if zoom == 8.0 {
            let inside = shown[120 * 256 + 130][0];
            let outside = shown[120 * 256 + 133][0];
            assert!(inside < 0.1 && outside > 0.9, "800% diagonal edge must transition within 3 surface pixels (0.375 doc px), got inside={inside} outside={outside}");
            let shifted_inside = shown[124 * 256 + 134][0];
            let shifted_outside = shown[124 * 256 + 137][0];
            assert!(shifted_inside < 0.1 && shifted_outside > 0.9, "800% diagonal edge must step smoothly at sub-doc y+4, got inside={shifted_inside} outside={shifted_outside}");
        }
    }

    let mut raster_art = layer_core::authored::Artwork::new(extent).unwrap();
    crate::test_support::add_paint(&mut raster_art, "Paint", extent);
    let raster_doc = layer_core::Document::from_artwork(raster_art).unwrap();
    let mut rr = WgpuRasterizer::new_native_headless(raster_doc.composition().color).unwrap();
    let view = layer_render::ViewState { width_px: 256, height_px: 256, document_to_surface: [4., 0., 0., 4., -400., -400.] };
    submit_ready(&mut rr, FramePacket { view, ..packet(raster_doc.scene(), extent) });
    assert_eq!(rr.scale_display.as_ref().unwrap().plan.level, 0, "raster-only drawings stay at level 0");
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
fn sharp_zoom_bounds_memory_to_visible_area_on_large_canvas() {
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
    assert_eq!(cache.plan.level, -4);
    assert!(cache.plan.size[0] <= 2048 && cache.plan.size[1] <= 2048, "1600% window {:?} must stay bounded to visible area", cache.plan.size);
    let derived_bytes: usize = r.scene.as_ref().unwrap().vectors.layers.values().map(|l| l.derived_bytes).sum();
    assert!(derived_bytes < 8 << 20, "1600% derived geometry {derived_bytes} bytes must stay bounded to visible chunks");
    assert!(r.scene.as_ref().unwrap().vectors.storage_bytes() < 32 << 20);

    let panned = view_at(2120., 1590.);
    submit_ready(&mut r, FramePacket { view: panned, composite_all: false, ..packet(editor.document().scene(), extent) });
    let mut fresh = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready(&mut fresh, FramePacket { view: panned, ..packet(editor.document().scene(), extent) });
    assert_eq!(r.scale_display.as_ref().unwrap().plan, fresh.scale_display.as_ref().unwrap().plan);
    assert!(max_error(&display(&r), &display(&fresh)) < HALF_FLOAT_ROUNDING);
}

#[test]
fn mixed_raster_and_vector_at_high_zoom_has_no_border_halo_or_tile_seam() {
    let extent = [512u32, 256u32];
    let mut artwork = layer_core::authored::Artwork::new(extent).unwrap();
    let (paint_layer, _) = crate::test_support::add_paint(&mut artwork, "Paint", extent);
    let source = layer_core::color::source::rgba8_source(extent, |_, _| [220, 40, 40, 255]);
    let paint_id = match artwork.occurrences.get(paint_layer).unwrap().content {
        layer_core::authored::OccurrenceContent::Paint(id) => id,
        _ => unreachable!(),
    };
    artwork.paint.get_mut(paint_id).unwrap().base = Some(layer_core::authored::PaintBase::new(source.into()));
    let mut editor = layer_core::Editor::new(layer_core::Document::from_artwork(artwork).unwrap());
    let (_, edit) = editor.document().create_vector_layer_edit(
        "Ink",
        VectorObject::from_records(vec![stroke(1, &[[10., 180.], [500., 220.]], 4., [0., 0., 0., 1.])]),
        None,
        0,
    ).unwrap();
    editor.perform(edit).unwrap();

    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    let edge_view = layer_render::ViewState { width_px: 256, height_px: 256, document_to_surface: [4., 0., 0., 4., 0., 0.] };
    submit_ready(&mut r, FramePacket { view: edge_view, ..packet(editor.document().scene(), extent) });
    let cache = r.scale_display.as_ref().unwrap();
    assert_eq!(cache.plan.level, -2);
    let pixels = display(&r);
    let w = cache.plan.size[0] as usize;
    for y in 0..16 {
        for x in 0..8 {
            let p = pixels[y * w + x];
            assert!(p[3] > 0.99, "border texel ({x},{y}) must not have transparent halo: {p:?}");
            assert!(p[0] > 0.5 && p[1] < 0.1, "border texel ({x},{y}) keeps solid red: {p:?}");
        }
    }

    let seam_view = layer_render::ViewState { width_px: 256, height_px: 256, document_to_surface: [4., 0., 0., 4., 128. - 256. * 4., 0.] };
    submit_ready(&mut r, FramePacket { view: seam_view, composite_all: false, ..packet(editor.document().scene(), extent) });
    let cache = r.scale_display.as_ref().unwrap();
    assert_eq!(cache.plan.level, -2);
    let pixels = display(&r);
    let w = cache.plan.size[0] as usize;
    let bx = ((256 - cache.plan.bounds.min_x()) * 4) as usize;
    for y in 0..16 {
        for x in (bx - 4)..(bx + 4) {
            let p = pixels[y * w + x];
            assert!(p[3] > 0.99, "tile seam texel ({x},{y}) must stay opaque: {p:?}");
            assert!(p[0] > 0.5 && p[1] < 0.1, "tile seam texel ({x},{y}) must stay uniform red: {p:?}");
        }
    }
}

#[test]
fn zooming_past_one_hundred_percent_keeps_finer_stand_in_and_sharp_vector_motion() {
    let extent = [2048u32, 1536u32];
    let (mut editor, layer) = document(extent, vec![
        stroke(1, &[[880., 680.], [1120., 840.]], 4., [0.1, 0.2, 0.8, 1.]),
        shape(2, [920., 700., 1060., 820.], [0.9, 0.4, 0.1, 0.9]),
    ]);
    let mut r = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    let v1 = layer_render::ViewState { width_px: 1280, height_px: 960, document_to_surface: [1., 0., 0., 1., 640. - 1000., 480. - 760.] };
    let v4 = layer_render::ViewState { width_px: 1280, height_px: 960, document_to_surface: [4., 0., 0., 4., 640. - 1000. * 4., 480. - 760. * 4.] };
    submit_ready(&mut r, FramePacket { view: v1, ..packet(editor.document().scene(), extent) });
    assert_eq!(r.scale_display.as_ref().unwrap().plan.level, 0);

    let deadline = std::time::Instant::now() + crate::READBACK_TIMEOUT;
    r.frame_pace.pin(0., [crate::scene::PASS_TAPS; 2]);
    loop {
        r.submit(FramePacket { view: v4, composite_all: false, ..packet(editor.document().scene(), extent) }).unwrap();
        r.wait_idle().unwrap();
        assert_eq!(r.scale_display.as_ref().unwrap().plan.level, -2);
        let page = r.presentation_page(Some(v4)).expect("zoomed transition must remain presentable");
        if page.is_whole() { break; }
        assert!(page.covers_view(), "a gap in the finer view shows nothing");
        let (stand_in, whole_picture) = (page.stand_in_scale(), page.next_scale() / 2.);
        assert!(if stand_in != 0. { stand_in == 1. } else { whole_picture <= 1. }, "zooming 1x->4x must keep the level-0 picture while finer cells refine: stand-in {stand_in}, whole picture {whole_picture}");
        assert!(std::time::Instant::now() < deadline, "level -2 must finish refining within timeout");
    }
    crate::test_support::pace(&mut r);
    submit_ready(&mut r, FramePacket { view: v4, composite_all: false, ..packet(editor.document().scene(), extent) });

    let items: Arc<std::collections::BTreeSet<ItemId>> = Arc::new(std::collections::BTreeSet::from([ItemId(1)]));
    let offset = [12., -8.];
    r.set_vector_selection(Some(&layer_core::authored::VectorItemSelection { layer, items: items.clone() }));
    r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: translation(offset) }));
    submit_ready(&mut r, FramePacket { view: v4, composite_all: false, ..packet(editor.document().scene(), extent) });
    assert_eq!(r.scale_display.as_ref().unwrap().plan.level, -2);

    let object = editor.document().scene().vector_layer(layer).unwrap();
    let moved = object.transform_items(&items, translation(offset), false).unwrap();
    editor.perform(editor.document().vector_object_edit(layer, moved).unwrap()).unwrap();
    r.set_vector_motion(None);
    r.set_vector_selection(None);
    submit_ready(&mut r, FramePacket { view: v4, composite_all: true, ..packet(editor.document().scene(), extent) });
    let mut fresh = WgpuRasterizer::new_native_headless(editor.document().composition().color).unwrap();
    submit_ready(&mut fresh, FramePacket { view: v4, ..packet(editor.document().scene(), extent) });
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
fn property_edit_keeps_same_layer_shapes_above_and_below_in_stack_order() {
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
        r.set_vector_motion(Some(layer_render::VectorMotion { owner: layer, items: items.clone(), transform: translation([0., 0.]) }));
        let Record::Path(edited_path) = shape(2, [110., 80., 460., 360.], [0.95, 0.2, 0.15, 1.]) else { unreachable!() };
        let paths: Arc<[PathItem]> = Arc::from([edited_path.clone()]);
        r.set_vector_motion_paths(Some(paths));
        submit_ready(&mut r, frame(editor.document(), view, extent));
        assert_eq!(r.display_motion().is_some(), split, "{label}: route selection");
        let during_edit = shown(&r);
        let object = editor.document().scene().vector_layer(layer).unwrap().clone();
        let edited = object.with_paths([(object.find(ItemId(2)).unwrap(), edited_path)]).unwrap();
        editor.perform(editor.document().vector_object_edit(layer, edited).unwrap()).unwrap();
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
