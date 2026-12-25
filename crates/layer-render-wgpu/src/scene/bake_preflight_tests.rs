use super::*;
use layer_engine::{CanvasEngine, ViewTransform, input_queue};

impl Scene {
    pub(crate) fn image_work(&self) -> [u64; 2] { [self.images.input_updates, self.images.pass_updates] }
}

#[test]
fn a_bake_within_its_image_budget_filters_each_step_once() {
    let extent = [1100, 700];
    let (doc, _) = crate::tests::image_windows::blurred_photo(extent, layer_core::color::DocumentColor::default(), layer_core::BlendSpace::Perceptual);
    let passes = doc.scene().effect(doc.working.occurrence.unwrap()).unwrap().program.passes.len() as u64;
    let gpu = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut engine = CanvasEngine::new(gpu, doc, input_queue(8).1, crate::test_support::view([128; 2]), ViewTransform::IDENTITY).unwrap();
    engine.render_frame_at(0).unwrap();
    crate::test_support::wait_until("initial document edits must finish", || {
        if !engine.has_pending_document_edits() { return Ok(()); }
        engine.render_frame_at(0).unwrap();
        Err(())
    });
    engine.backend_mut().native_edit.as_mut().unwrap().image_pixel_bytes = Some(u64::MAX);
    crate::scene::sources::Inputs::begin_accepted_reads();
    let plan = engine.document().merge_plan(layer_core::MergeKind::Down).unwrap();
    engine.insert_with_operations(plan.edits, vec![(plan.target, plan.operation)], None).unwrap();
    let mut shared = 0;
    crate::test_support::wait_until("baked document edits must finish", || {
        engine.render_frame_at(0).unwrap();
        if let Some(state) = &engine.backend().bake_preflight && let Some(scene) = &state.scene {
            let pages = state.pages.iter().filter(|(input, _, _)| *input == state.next).count();
            let [inputs, evaluated] = scene.image_work();
            assert!(!state.windowed);
            assert!(inputs <= 1 && evaluated <= passes, "{pages} prepared pages of one step ran {inputs} filter inputs and {evaluated} passes");
            if evaluated == passes { shared = shared.max(pages); }
        }
        if engine.has_pending_document_edits() { Err(()) } else { Ok(()) }
    });
    assert!(shared > 1, "a step's filter evaluation served at most {shared} page");
    let reads=crate::scene::sources::Inputs::take_accepted_read_results();
    assert!(reads.iter().map(|(count,_)|count).sum::<usize>()>0,"effect-input preparation must consume decoded sources");
    assert!(reads.iter().all(|(_,unexpected)|unexpected.is_empty()),"{reads:?}");
}

fn merge_visible(document: &mut layer_core::Document) -> (SourceTarget, DabBatch) {
    let plan = document.merge_plan(layer_core::MergeKind::Visible).unwrap();
    let SourceTarget::Paint(handle) = plan.target else { unreachable!() };
    document.apply(layer_core::Edit::Batch(plan.edits)).unwrap();
    let mut source = document.artwork.paint.get(handle).unwrap().clone();
    source.operations = Arc::new(vec![plan.operation]);
    document.apply(layer_core::Edit::Paint(layer_core::authored::RecordChange::replace(&document.artwork.paint, handle, Some(source)).unwrap())).unwrap();
    (plan.target, DabBatch { kind: DabBatchKind::RasterOperation(0), dab_count: 0,
        ..crate::test_support::dab_batch(plan.target, crate::tests::test_style(BrushExecution::Dry), layer_core::Rect::from_extent(document.composition().size)) })
}

#[test]
fn a_bake_waiting_for_memory_is_not_ready_and_completes_once_room_is_made() {
    let (mut document, mut r, _) = crate::memory::memory_tests::durable_color_renderer();
    let extent = document.composition().size;
    let (target, batch) = merge_visible(&mut document);
    let frame = FramePacket { dab_batches: std::slice::from_ref(&batch), view: crate::test_support::view([512; 2]), ..crate::test_support::packet(document.scene(), extent) };
    r.ensure_document_metadata(extent, document.scene()).unwrap();
    let budget = r.factory.memory_budget().clone();
    budget.set_ram_override(Some(384 << 20));
    r.publish_memory();
    budget.flush_reports();
    let pressure = budget.admit_import(budget.import_headroom_bytes()).unwrap();
    budget.flush_reports();
    assert!(2 * r.color_memory_bytes() > r.memory.display_grant() + r.memory.raster_grant(), "the bake must not fit beside the resident color it reads");
    assert!(!r.prepare_bakes(frame), "a bake that waits for memory is not ready");
    assert!(r.take_bake_failure().is_none(), "a wait for memory is not a failure");
    assert_eq!(r.color_memory_bytes(), 0, "the wait makes room by releasing backed color");
    crate::test_support::prepare_raster(&mut r, |r| if r.prepare_bakes(frame) { Ok(()) } else { Err(GpuRasterError::NotReady) }).unwrap();
    assert!(r.take_bake_failure().is_none());
    assert!(page_coordinates(PixelRect::full(extent)).all(|coordinate| r.prepared_bake(target, 0, coordinate).is_some()));
    drop(pressure);
}

#[test]
fn a_bake_waiting_on_a_decode_is_woken_when_it_lands() {
    let (mut document, mut r, _) = crate::memory::memory_tests::durable_color_renderer();
    let extent = document.composition().size;
    let (target, batch) = merge_visible(&mut document);
    let frame = FramePacket { dab_batches: std::slice::from_ref(&batch), view: crate::test_support::view([512; 2]), ..crate::test_support::packet(document.scene(), extent) };
    r.ensure_document_metadata(extent, document.scene()).unwrap();
    let (signal, woken) = std::sync::mpsc::channel();
    r.set_preparation_wake(Arc::new(move || { let _ = signal.send(()); }));
    let mut waits = 0;
    loop {
        while woken.try_recv().is_ok() {}
        if r.prepare_bakes(frame) { break; }
        if r.bake_preflight.as_ref().unwrap().waiting() {
            waits += 1;
            woken.recv_timeout(std::time::Duration::from_secs(10)).expect("a landed decode wakes the canvas that holds the bake's frame");
        }
    }
    assert!(waits > 0, "the bake reads stored pixels");
    assert!(r.take_bake_failure().is_none());
    assert!(page_coordinates(PixelRect::full(extent)).all(|coordinate| r.prepared_bake(target, 0, coordinate).is_some()));
}

#[test]
fn a_bake_larger_than_the_memory_limit_stays_a_failure() {
    let extent = [PAGE_SIZE * 12; 2];
    let mut document = layer_core::Document::new(layer_core::PortableId::random(), extent[0], extent[1],
        layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
    let mut r = crate::memory::memory_tests::renderer(document.composition().color,
        layer_core::DeviceMemoryFacts { unified: true, ..Default::default() }).unwrap();
    let view = crate::test_support::view([512; 2]);
    crate::test_support::submit_ready(&mut r, FramePacket { reset_layers: true, view, ..crate::test_support::packet(document.scene(), extent) }).unwrap();
    let (_, batch) = merge_visible(&mut document);
    let frame = FramePacket { dab_batches: std::slice::from_ref(&batch), view, ..crate::test_support::packet(document.scene(), extent) };
    r.ensure_document_metadata(extent, document.scene()).unwrap();
    let budget = r.factory.memory_budget().clone();
    budget.set_ram_override(Some(384 << 20));
    r.publish_memory();
    budget.flush_reports();
    r.refresh_memory_limits();
    let pressure = budget.admit_import(budget.import_headroom_bytes()).unwrap();
    r.refresh_memory_limits();
    let claimant = r.memory.claim(Some(layer_core::StrokeId(0)));
    r.begin_frame_memory(frame);
    assert!(r.prepare_bakes(frame));
    r.memory.claim(claimant);
    r.end_frame_memory();
    assert!(matches!(r.take_bake_failure(), Some(GpuRasterError::SourceWorkingSetExceeded)), "a Merge-style bake that has shown nothing is refused in its commit frame, not overcommitted");
    drop(pressure);
}
