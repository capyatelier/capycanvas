use crate::WgpuRasterizer;
use crate::residency::Class;
use layer_core::color::{DocumentColor, RgbSpace};
use layer_core::raster::TileBlob;
use std::sync::Arc;

#[test]
fn web10_a_tile_whose_preparation_failed_waits_instead_of_failing_the_canvas_frame() {
    let mut renderer = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let color = DocumentColor::default();
    let blob = Arc::new(TileBlob::encode(color.paint_descriptor(), &vec![0; 256 * 256 * 4 * color.depth.bytes()]).unwrap());
    renderer.failed_raster_tiles.push((Arc::downgrade(&blob), RgbSpace::Srgb, RgbSpace::Srgb, "the tile failed to decode".into()));
    assert!(!renderer.request_raster_decode_to(blob.clone(), RgbSpace::Srgb, RgbSpace::Srgb, Class::Authored).unwrap(),
        "a tile that failed to prepare stays unprepared, and the request is not an error that ends the canvas worker");
    assert_eq!(renderer.failed_raster_tiles.len(), 1, "the failure is not resubmitted on every request");
}

#[test]
fn failed_stored_tile_rejects_stamp_stroke_once_and_does_not_stay_runnable() {
    use crate::layer_tests::placement::{paint_document, target};
    use layer_core::{DefaultBrushPreset, Point, default_brush};
    use layer_core::raster::{RasterPlane, TileKey};
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind,
        ViewTransform, input_queue,
    };
    use layer_render::CanvasRenderer;
    use std::time::{Duration, Instant};

    let extent = [512u32, 256];
    let mut doc = paint_document(extent, "Paint");
    let working = doc.scene().order()[0];
    let tid = target(&doc);
    doc.working.occurrence = Some(working);
    doc.working.target = Some(tid);
    let view = crate::test_support::view(extent);
    let inv = ViewTransform { revision: 0, surface_to_document: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] };
    let (mut input, consumer) = input_queue(64);
    let r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut engine = CanvasEngine::new(r, doc, consumer, view, inv).unwrap();
    engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();
    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 40.0;
    brush.grain = None;
    engine.set_brush(brush).unwrap();

    let mut ts = 16_000_000u64;
    let mut seq = 1u64;
    let step = |engine: &mut CanvasEngine<WgpuRasterizer>, ts: &mut u64| {
        engine.backend_mut().poll_startup().unwrap();
        engine.backend_mut().wait_idle().unwrap();
        engine.render_frame_at(*ts).unwrap();
        let _ = engine.poll_stamp_publication().unwrap();
        engine.backend_mut().wait_idle().unwrap();
        *ts += 16_000_000;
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
    let pen = |seq: &mut u64, phase, x, y, t| {
        let s = *seq;
        *seq += 1;
        PenEvent {
            device_id: 1,
            sequence: s,
            timestamp_ns: t,
            view_revision: 0,
            phase,
            tool: ToolKind::Pen,
            surface_position: Point { x, y },
            pressure: if phase == PenPhase::Up { 0.0 } else { 1.0 },
            tilt_radians: [0.0; 2],
            twist_radians: 0.0,
            distance: 0.0,
            flags: SampleFlags::PRIMARY,
        }
    };

    settle(&mut engine, &mut ts);
    for (phase, x) in [(PenPhase::Down, 96.0), (PenPhase::Move, 144.0), (PenPhase::Up, 144.0)] {
        input.push(pen(&mut seq, phase, x, 128.0, ts)).unwrap();
        ts += 16_000_000;
    }
    settle(&mut engine, &mut ts);
    let rev1 = engine.document().target_raster(tid).unwrap().clone();
    let blob = rev1.try_data().unwrap().unwrap().tiles[&TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }]
        .wait_backing().unwrap();

    engine.backend_mut().paint_layers.iter_mut().find(|l| l.id == tid).unwrap().pages.retain(|p| p.coordinate != [0, 0]);
    let space = engine.document().composition().color.space;
    let display = engine.backend().scene_tiers.display.clone();
    engine.backend_mut().source_tiles = std::cell::RefCell::new(crate::scene::sources::DecodedTiles::within(&display, space));
    engine.backend_mut().memory.invalidate_limits();
    engine.backend_mut().refresh_memory_limits();
    engine.backend_mut().set_preparation_wake(Arc::new(|| {}));
    engine.backend_mut().failed_raster_tiles.push((Arc::downgrade(&blob), space, space, "the tile failed to decode".into()));

    for (phase, x) in [(PenPhase::Down, 100.0), (PenPhase::Move, 150.0), (PenPhase::Up, 150.0)] {
        input.push(pen(&mut seq, phase, x, 128.0, ts)).unwrap();
        step(&mut engine, &mut ts);
    }
    let mut rejected = Vec::new();
    for _ in 0..40 {
        rejected.extend(engine.take_stamp_failures());
        if !rejected.is_empty() && !engine.has_pending_document_edits() && !engine.backend().has_pending_submission() && !engine.backend().stamp.merge_pending() && engine.backend().next_frame() == layer_render::FrameDemand::Wait {
            break;
        }
        step(&mut engine, &mut ts);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(rejected.len(), 1, "failed stored tile must reject the stroke once, got {rejected:?}; terms={:?}", engine.backend().outstanding_terms());
    assert_eq!(engine.document().target_raster(tid).unwrap().identity(), rev1.identity());
    assert!(!engine.backend().has_stamp_overlay(tid));
    assert!(!engine.backend().stamp.merge_pending());
    assert!(!engine.backend().has_pending_submission());
    assert!(engine.backend().restore_preparation().is_none(), "restore must not stay runnable: {:?}", engine.backend().outstanding_terms());
    assert_eq!(engine.backend().next_frame(), layer_render::FrameDemand::Wait, "canvas must not stay busy: {:?}", engine.backend().outstanding_terms());
    for _ in 0..3 {
        step(&mut engine, &mut ts);
        assert!(engine.take_stamp_failures().is_empty(), "failure notice must only fire once");
        assert_eq!(engine.backend().next_frame(), layer_render::FrameDemand::Wait, "canvas must remain idle: {:?}", engine.backend().outstanding_terms());
    }

    for (phase, x) in [(PenPhase::Down, 360.0), (PenPhase::Move, 400.0), (PenPhase::Up, 400.0)] {
        input.push(pen(&mut seq, phase, x, 128.0, ts)).unwrap();
        ts += 16_000_000;
    }
    settle(&mut engine, &mut ts);
    assert!(engine.take_stamp_failures().is_empty());
    assert_ne!(engine.document().target_raster(tid).unwrap().identity(), rev1.identity());
}

#[test]
fn non_restore_color_failure_with_stamp_publication_returns_err() {
    use crate::layer_tests::placement::{paint_document, target};
    use layer_core::authored::RecordChange;
    use layer_core::{Affine, BlendSpace, BrushExecution, CoverageSnapshot, Edit, RasterOperation, RasterOperationKind, Rect, SceneScope};
    use layer_core::raster::RasterRevision;
    use layer_render::{DabBatch, DabBatchKind, FramePacket};

    let extent = [256u32, 256];
    let (blurred, _) = crate::tests::image_windows::blurred_photo(extent, DocumentColor::default(), BlendSpace::Perceptual);
    let mut doc = paint_document(extent, "Paint");
    let tid = target(&doc);
    let layer_core::SourceTarget::Paint(handle) = tid else { unreachable!() };
    let mut source = doc.artwork.paint.get(handle).unwrap().clone();
    let coverage = CoverageSnapshot::reveal_all(doc.artwork.coverage.next_handle(), extent, [0; 2]);
    source.operations = Arc::new(vec![RasterOperation {
        placement: Affine::IDENTITY,
        coverage,
        kind: RasterOperationKind::Bake { scene: blurred.snapshot(), scope: SceneScope::All, offset: layer_core::Point { x: 0.0, y: 0.0 } },
    }]);
    doc.apply(Edit::Paint(RecordChange::replace(&doc.artwork.paint, handle, Some(source)).unwrap())).unwrap();

    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    crate::test_support::submit_ready(&mut r, FramePacket {
        reset_layers: true,
        ..crate::test_support::packet(doc.scene(), extent)
    }).unwrap();
    r.native_edit.as_mut().unwrap().image_pixel_bytes = Some(1);

    let batch = DabBatch {
        kind: DabBatchKind::RasterOperation(0),
        dab_count: 0,
        ..crate::test_support::dab_batch(tid, crate::tests::test_style(BrushExecution::Dry), Rect::from_extent(extent))
    };
    let pub_rev = RasterRevision::pending();
    let frame = FramePacket {
        dab_batches: std::slice::from_ref(&batch),
        stamp_publication: Some((tid, &pub_rev)),
        ..crate::test_support::packet(doc.scene(), extent)
    };
    let res = crate::test_support::submit_ready(&mut r, frame);
    assert!(matches!(res, Err(crate::GpuRasterError::Color(_))), "bake color failure must return Err, got {res:?}");
    assert!(pub_rev.try_data().is_none(), "bake failure must not publish to stamp_publication");
}
