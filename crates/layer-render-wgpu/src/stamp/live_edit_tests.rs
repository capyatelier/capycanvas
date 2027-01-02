use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use layer_core::color::{DocumentColor, RgbSpace, SampleDepth};
use layer_core::raster::{RasterPlane, TileKey};
use layer_core::{
    AssetId, BrushAccumulation, BrushGrain, BrushRendering, BrushShape, BrushSnapshot,
    BrushTip, DefaultBrushPreset, Document, DocumentNames, GrainBlendMode, GrainPlacement, Point,
    SourceTarget, StrokeTool, default_brush,
};
use layer_engine::{
    CanvasEngine, InputProducer, LiveBrushEdit, LiveContactMetadata, LiveEditStatus,
    LiveEditSubmitResult, PenEvent, PenPhase, SampleFlags, ToolKind, ViewTransform, input_queue,
};
use layer_render::{CanvasRenderer, DabStyle, HostImage, PixelFormat};

use crate::WgpuRasterizer;
use crate::test_support::view;

const EXTENT: [u32; 2] = [768, 512];

fn dry_brush(diameter: f32, hardness: f32, opacity: f32) -> BrushSnapshot {
    BrushSnapshot {
        color_rgba_linear: [0.72, 0.18, 0.08, 1.0],
        diameter,
        hardness,
        opacity,
        flow: 0.9,
        spacing: 0.2,
        aspect: 0.75,
        rendering: BrushRendering {
            accumulation: BrushAccumulation::Max,
            anti_aliasing: true,
            ..Default::default()
        },
        shape: BrushShape {
            follow_direction: 1.0,
            ..BrushShape::default()
        },
        mappings: Arc::from([]),
        grain: None,
        wet_mix: Default::default(),
        contact: None,
        second_brush: None,
        second_color: None,
        ..default_brush(DefaultBrushPreset::Paintbrush)
    }
}

fn empty_document(depth: SampleDepth) -> Document {
    let mut doc = Document::new(
        layer_core::authored::PortableId::random(),
        EXTENT[0],
        EXTENT[1],
        DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
    );
    doc.artwork
        .compositions
        .get_mut(doc.artwork.root)
        .unwrap()
        .color = DocumentColor { space: RgbSpace::Srgb, depth };
    doc
}

fn make_engine(doc: Document) -> (InputProducer<PenEvent>, CanvasEngine<WgpuRasterizer>) {
    let color = doc.composition().color;
    let renderer = WgpuRasterizer::new_native_headless(color).unwrap();
    let (producer, consumer) = input_queue(256);
    let engine =
        CanvasEngine::new(renderer, doc, consumer, view(EXTENT), ViewTransform::IDENTITY).unwrap();
    (producer, engine)
}

fn set_brush_with_contact(engine: &mut CanvasEngine<WgpuRasterizer>, brush: BrushSnapshot, preset_id: u32) {
    let meta = LiveContactMetadata {
        preset_id,
        contact_generation: 1,
        primary_color_linear: brush.color_rgba_linear,
    };
    engine.set_brush(brush).unwrap();
    engine.set_live_contact(Some(meta));
}

fn push_captured_stroke(
    producer: &mut InputProducer<PenEvent>,
    engine: &mut CanvasEngine<WgpuRasterizer>,
    seq_base: u64,
    points: &[[f32; 2]],
) {
    let last = points.len() - 1;
    for (idx, pos) in points.iter().enumerate() {
        let phase = if idx == 0 {
            PenPhase::Down
        } else if idx == last {
            PenPhase::Up
        } else {
            PenPhase::Move
        };
        let ts = (seq_base + idx as u64) * 10_000_000;
        let ev = PenEvent {
            device_id: 1,
            sequence: seq_base + idx as u64,
            timestamp_ns: ts,
            view_revision: 0,
            surface_position: Point { x: pos[0], y: pos[1] },
            pressure: 0.75,
            tilt_radians: [0.0; 2],
            twist_radians: 0.0,
            distance: 0.0,
            phase,
            tool: ToolKind::Pen,
            flags: SampleFlags::PRIMARY,
        };
        producer.push(ev).unwrap();
        engine.capture_queued_contact(ev);
    }
}

fn push_stroke(
    producer: &mut InputProducer<PenEvent>,
    seq_base: u64,
    points: &[[f32; 2]],
) {
    let last = points.len() - 1;
    for (idx, pos) in points.iter().enumerate() {
        let phase = if idx == 0 {
            PenPhase::Down
        } else if idx == last {
            PenPhase::Up
        } else {
            PenPhase::Move
        };
        let ts = (seq_base + idx as u64) * 10_000_000;
        producer
            .push(PenEvent {
                device_id: 1,
                sequence: seq_base + idx as u64,
                timestamp_ns: ts,
                view_revision: 0,
                surface_position: Point { x: pos[0], y: pos[1] },
                pressure: 0.75,
                tilt_radians: [0.0; 2],
                twist_radians: 0.0,
                distance: 0.0,
                phase,
                tool: ToolKind::Pen,
                flags: SampleFlags::PRIMARY,
            })
            .unwrap();
    }
}

fn pump_live_dabs(engine: &mut CanvasEngine<WgpuRasterizer>) {
    while let Some(job) = engine.take_live_edit_dab_job() {
        let id = job.id;
        let out = job.run();
        engine.complete_live_edit_dab_job(id, out);
    }
}

fn render_live_frame(engine: &mut CanvasEngine<WgpuRasterizer>, now: u64) {
    pump_live_dabs(engine);
    engine.render_frame_at(now).unwrap();
    pump_live_dabs(engine);
}

fn drive_until_settled(engine: &mut CanvasEngine<WgpuRasterizer>, start_ns: u64) -> u64 {
    let mut now = start_ns;
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while std::time::Instant::now() < deadline {
        render_live_frame(engine, now);
        let _ = engine.poll_stamp_publication().unwrap();
        pump_live_dabs(engine);
        now += 16_000_000;
        let idle = !engine.has_active_stroke()
            && !engine.has_pending_input()
            && !engine.has_pending_document_edits()
            && !engine.raster_backing_pending()
            && !engine.live_edit_settle_pending()
            && !engine.backend().has_pending_submission()
            && layer_render::CanvasRenderer::next_frame(engine.backend()) != layer_render::FrameDemand::Work
            && !matches!(engine.live_edit_status(), LiveEditStatus::PendingPublication);
        if idle {
            return now;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!(
        "GPU engine did not settle within 15s: active={} pending_input={} pending_doc={} backing={} settle_pending={} pending_sub={} status={:?} next_frame={:?}",
        engine.has_active_stroke(),
        engine.has_pending_input(),
        engine.has_pending_document_edits(),
        engine.raster_backing_pending(),
        engine.live_edit_settle_pending(),
        engine.backend().has_pending_submission(),
        engine.live_edit_status(),
        engine.backend().next_frame(),
    );
}

fn settled_tiles(
    engine: &CanvasEngine<WgpuRasterizer>,
    target: SourceTarget,
) -> BTreeMap<TileKey, Vec<u8>> {
    let rev = engine.document().target_raster(target).unwrap();
    let data = rev.try_data().unwrap().unwrap();
    let mut out = BTreeMap::new();
    for (&key, tile) in &data.tiles {
        let bytes = tile.try_backing().unwrap().unwrap().decode_on_worker().unwrap();
        if bytes.iter().any(|&b| b != 0) {
            out.insert(key, bytes);
        }
    }
    out
}

fn assert_tiles_eq(
    actual: &BTreeMap<TileKey, Vec<u8>>,
    expected: &BTreeMap<TileKey, Vec<u8>>,
    label: &str,
) {
    let actual_keys: Vec<_> = actual.keys().copied().collect();
    let expected_keys: Vec<_> = expected.keys().copied().collect();
    assert_eq!(actual_keys, expected_keys, "{label}: tile keys differ");
    for (key, exp) in expected {
        let got = &actual[key];
        assert_eq!(got.len(), exp.len(), "{label}: tile {key:?} byte len differs");
        if got != exp {
            let diff = got.iter().zip(exp).position(|(a, b)| a != b).unwrap();
            panic!(
                "{label}: tile {key:?} differs at byte {diff} (got {} expected {})",
                got[diff], exp[diff]
            );
        }
    }
}

fn base_document_with_underpaint(depth: SampleDepth) -> (Document, SourceTarget) {
    let doc = empty_document(depth);
    let target = doc.working.target.unwrap();
    let (mut producer, mut engine) = make_engine(doc);
    let underpaint = BrushSnapshot {
        color_rgba_linear: [0.1, 0.35, 0.7, 1.0],
        ..dry_brush(40.0, 0.85, 0.9)
    };
    set_brush_with_contact(&mut engine, underpaint, 10);
    push_stroke(&mut producer, 1, &[[180.0, 200.0], [320.0, 220.0], [420.0, 260.0]]);
    drive_until_settled(&mut engine, 100_000_000);
    (engine.document().clone(), target)
}

fn reference_tiles(
    base_doc: &Document,
    target: SourceTarget,
    brush: BrushSnapshot,
    points: &[[f32; 2]],
    seq_base: u64,
    asset: Option<(AssetId, u32, u32, Vec<u8>)>,
) -> BTreeMap<TileKey, Vec<u8>> {
    let (mut producer, mut engine) = make_engine(base_doc.clone());
    let now = drive_until_settled(&mut engine, 100_000_000);
    if let Some((id, width, height, bytes)) = asset {
        engine
            .backend_mut()
            .prepare_asset(
                &id,
                HostImage { width, height, stride: width, format: PixelFormat::R8Unorm, bytes: &bytes },
            )
            .unwrap();
    }
    set_brush_with_contact(&mut engine, brush, 42);
    push_stroke(&mut producer, seq_base, points);
    drive_until_settled(&mut engine, now.max(1_000_000_000));
    settled_tiles(&engine, target)
}

#[test]
fn live_edit_settled_tile_parity_rgba8_and_f16() {
    let stroke_points = [[190.0, 210.0], [260.0, 250.0], [340.0, 275.0]];
    for depth in [SampleDepth::U8, SampleDepth::F16] {
        let (base_doc, target) = base_document_with_underpaint(depth);
        let (mut producer, mut engine) = make_engine(base_doc.clone());
        let before_tiles = settled_tiles(&engine, target);

        let brush_a = dry_brush(36.0, 0.7, 0.85);
        let brush_big = dry_brush(78.0, 0.5, 0.92);
        let brush_small = dry_brush(14.0, 0.95, 0.8);
        let brush_zero = dry_brush(36.0, 0.7, 0.0);

        let ref_a = reference_tiles(&base_doc, target, brush_a.clone(), &stroke_points, 100, None);
        let ref_big = reference_tiles(&base_doc, target, brush_big.clone(), &stroke_points, 100, None);
        let ref_small = reference_tiles(&base_doc, target, brush_small.clone(), &stroke_points, 100, None);

        set_brush_with_contact(&mut engine, brush_a.clone(), 42);
        push_stroke(&mut producer, 100, &stroke_points);
        let mut now = drive_until_settled(&mut engine, 1_000_000_000);
        assert_tiles_eq(&settled_tiles(&engine, target), &ref_a, &format!("{depth:?}: initial stroke matches reference"));

        assert_eq!(
            engine.settle_last_stroke(LiveBrushEdit::replace(brush_a.clone())),
            LiveEditSubmitResult::Accepted
        );
        now = drive_until_settled(&mut engine, now);
        assert_tiles_eq(&settled_tiles(&engine, target), &ref_a, &format!("{depth:?}: unchanged settle"));

        assert_eq!(
            engine.settle_last_stroke(LiveBrushEdit::replace(brush_big.clone())),
            LiveEditSubmitResult::Accepted
        );
        now = drive_until_settled(&mut engine, now);
        assert_tiles_eq(&settled_tiles(&engine, target), &ref_big, &format!("{depth:?}: grow settle"));

        assert_eq!(
            engine.settle_last_stroke(LiveBrushEdit::replace(brush_small.clone())),
            LiveEditSubmitResult::Accepted
        );
        now = drive_until_settled(&mut engine, now);
        assert_tiles_eq(&settled_tiles(&engine, target), &ref_small, &format!("{depth:?}: shrink settle"));

        assert_eq!(
            engine.settle_last_stroke(LiveBrushEdit::replace(brush_a.clone())),
            LiveEditSubmitResult::Accepted
        );
        now = drive_until_settled(&mut engine, now);
        assert_tiles_eq(&settled_tiles(&engine, target), &ref_a, &format!("{depth:?}: A -> B -> A parity"));

        assert_eq!(
            engine.settle_last_stroke(LiveBrushEdit::replace(brush_zero.clone())),
            LiveEditSubmitResult::Accepted
        );
        now = drive_until_settled(&mut engine, now);
        assert_tiles_eq(&settled_tiles(&engine, target), &before_tiles, &format!("{depth:?}: zero output matches before"));

        assert_eq!(
            engine.settle_last_stroke(LiveBrushEdit::replace(brush_big.clone())),
            LiveEditSubmitResult::Accepted
        );
        now = drive_until_settled(&mut engine, now);
        assert_tiles_eq(&settled_tiles(&engine, target), &ref_big, &format!("{depth:?}: zero -> nonzero"));

        let mut refused_brush = brush_big.clone();
        refused_brush.diameter = 1.0;
        refused_brush.spacing = 0.01;
        refused_brush.shape.count = 250;
        assert_eq!(
            engine.settle_last_stroke(LiveBrushEdit::replace(refused_brush)),
            LiveEditSubmitResult::Accepted
        );
        now = drive_until_settled(&mut engine, now);
        assert!(
            engine
                .take_live_edit_notices()
                .contains(&layer_engine::LiveEditNotice::TooManyDabs),
            "{depth:?}: refused edit must emit TooManyDabs"
        );
        assert_tiles_eq(&settled_tiles(&engine, target), &ref_big, &format!("{depth:?}: refused edit keeps last good tiles"));
        assert_eq!(engine.live_edit_accepted_brush().unwrap().diameter, brush_big.diameter);

        let stroke_id_before_preview = engine.document().next_stroke_id();
        assert_eq!(
            engine.preview_last_stroke(7, LiveBrushEdit::replace(brush_small.clone())),
            LiveEditSubmitResult::Accepted
        );
        render_live_frame(&mut engine, now);
        now += 16_000_000;
        engine.cancel_live_edit_preview(Some(7));
        let _ = drive_until_settled(&mut engine, now);
        assert_tiles_eq(&settled_tiles(&engine, target), &ref_big, &format!("{depth:?}: cancel preserves settled tiles"));
        assert_eq!(engine.document().next_stroke_id(), stroke_id_before_preview);
    }
}

#[test]
fn live_edit_immediate_drag_consecutive_settles_and_gated_cancel() {
    let stroke_points = [[180.0, 220.0], [270.0, 260.0], [360.0, 240.0]];
    let (base_doc, target) = base_document_with_underpaint(SampleDepth::U8);
    let (mut producer, mut engine) = make_engine(base_doc.clone());

    let brush_a = dry_brush(32.0, 0.75, 0.85);
    let mut brush_bc = brush_a.clone();
    brush_bc.diameter = 64.0;
    brush_bc.hardness = 0.25;
    let mut brush_b2 = brush_bc.clone();
    brush_b2.diameter = 48.0;
    let ref_bc = reference_tiles(&base_doc, target, brush_bc.clone(), &stroke_points, 200, None);
    let ref_b2 = reference_tiles(&base_doc, target, brush_b2.clone(), &stroke_points, 200, None);

    set_brush_with_contact(&mut engine, brush_a.clone(), 42);
    push_captured_stroke(&mut producer, &mut engine, 200, &stroke_points);
    assert_eq!(engine.live_edit_status(), LiveEditStatus::PendingPublication);

    assert_eq!(
        engine.settle_last_stroke(LiveBrushEdit::Apply(Box::new(|accepted| {
            let mut next = accepted.clone();
            next.diameter = 64.0;
            Some(next)
        }))),
        LiveEditSubmitResult::Accepted
    );
    assert_eq!(
        engine.settle_last_stroke(LiveBrushEdit::Apply(Box::new(|accepted| {
            let mut next = accepted.clone();
            next.hardness = 0.25;
            Some(next)
        }))),
        LiveEditSubmitResult::Accepted
    );
    let mut now = drive_until_settled(&mut engine, 1_000_000_000);
    assert_tiles_eq(
        &settled_tiles(&engine, target),
        &ref_bc,
        "pre-render incremental settles B (diameter) + C (hardness) must match fresh B+C",
    );

    assert_eq!(
        engine.settle_last_stroke(LiveBrushEdit::Apply(Box::new(|accepted| {
            let mut next = accepted.clone();
            next.diameter = 48.0;
            Some(next)
        }))),
        LiveEditSubmitResult::Accepted
    );
    assert_eq!(
        engine.settle_last_stroke(LiveBrushEdit::Apply(Box::new(|accepted| {
            let mut next = accepted.clone();
            next.diameter = 1.0;
            next.spacing = 0.01;
            next.shape.count = 250;
            Some(next)
        }))),
        LiveEditSubmitResult::Accepted
    );
    now = drive_until_settled(&mut engine, now);
    assert!(
        engine
            .take_live_edit_notices()
            .contains(&layer_engine::LiveEditNotice::TooManyDabs)
    );
    assert_tiles_eq(
        &settled_tiles(&engine, target),
        &ref_b2,
        "when consecutive C2 is refused, settled pixels must preserve accepted B2",
    );

    assert_eq!(
        engine.preview_last_stroke(12, LiveBrushEdit::replace(brush_a)),
        LiveEditSubmitResult::Accepted
    );
    render_live_frame(&mut engine, now);
    now += 16_000_000;
    engine.cancel_live_edit_preview(Some(12));
    let _ = drive_until_settled(&mut engine, now);
    assert_tiles_eq(&settled_tiles(&engine, target), &ref_b2, "cancel restores last settled B2");
}

#[test]
fn live_edit_to_a_softer_edge_matches_a_fresh_stroke_at_any_zoom() {
    let points = [[180.0, 210.0], [280.0, 260.0], [380.0, 230.0]];
    let round = |diameter: f32| BrushSnapshot { aspect: 1.0, spacing: 0.08, ..dry_brush(diameter, 1.0, 0.85) };
    let mut ink = BrushSnapshot { diameter: 24.0, ..default_brush(DefaultBrushPreset::GPen) };
    ink.stabilization.strength = 0.0;
    ink.taper.mode = layer_core::TaperMode::Off;
    let (base_doc, target) = base_document_with_underpaint(SampleDepth::U8);
    for (name, weak) in [("hairline", round(1.4)), ("round", round(36.0)), ("ink", ink)] {
        let strong = BrushSnapshot {
            rendering: BrushRendering { anti_aliasing_strength: layer_core::AntiAliasingStrength::Strong, ..weak.rendering },
            ..weak.clone()
        };
        let [as_weak, as_strong] = [&weak, &strong].map(|brush| reference_tiles(&base_doc, target, brush.clone(), &points, 100, None));
        assert!(as_weak != as_strong, "{name}");
        for zoom in [0.25, 1.0, 4.0] {
            let label = format!("{name} at zoom {zoom}");
            let (mut producer, mut engine) = make_engine(base_doc.clone());
            let now = drive_until_settled(&mut engine, 100_000_000);
            set_brush_with_contact(&mut engine, weak.clone(), 42);
            push_captured_stroke(&mut producer, &mut engine, 100, &points);
            let mut now = drive_until_settled(&mut engine, now.max(500_000_000));
            let mut zoomed = view(EXTENT);
            zoomed.document_to_surface = [zoom, 0.0, 0.0, zoom, 0.0, 0.0];
            engine.set_view(zoomed, ViewTransform { revision: 1, surface_to_document: [1.0 / zoom, 0.0, 0.0, 1.0 / zoom, 0.0, 0.0] });
            now = drive_until_settled(&mut engine, now);
            let drawn = crate::test_support::canonical_pixels(engine.backend_mut());

            assert_eq!(engine.preview_last_stroke(21, LiveBrushEdit::replace(strong.clone())), LiveEditSubmitResult::Accepted);
            now = drive_until_settled(&mut engine, now);
            let shown = crate::test_support::canonical_pixels(engine.backend_mut());
            engine.cancel_live_edit_preview(Some(21));
            now = drive_until_settled(&mut engine, now);
            assert!(crate::test_support::canonical_pixels(engine.backend_mut()) == drawn, "{label}: cancelled");
            assert_tiles_eq(&settled_tiles(&engine, target), &as_weak, &format!("{label}: cancelled"));

            assert_eq!(engine.settle_last_stroke(LiveBrushEdit::replace(strong.clone())), LiveEditSubmitResult::Accepted);
            now = drive_until_settled(&mut engine, now);
            assert_tiles_eq(&settled_tiles(&engine, target), &as_strong, &format!("{label}: applied"));
            let settled = crate::test_support::canonical_pixels(engine.backend_mut());
            let apart = shown.iter().flatten().zip(settled.iter().flatten()).map(|(shown, settled)| (shown - settled).abs()).fold(0.0, f32::max);
            assert!(apart < 1.0 / 255.0, "{label}: the preview is {apart} off");
            assert!(engine.undo().unwrap());
            now = drive_until_settled(&mut engine, now);
            assert!(engine.redo().unwrap());
            drive_until_settled(&mut engine, now);
            assert_tiles_eq(&settled_tiles(&engine, target), &as_strong, &format!("{label}: undone and redone"));
        }
    }
}

#[test]
fn live_edit_per_stroke_grain_seed_locks_across_zoomed_preview_and_settle() {
    let stroke_points = [[180.0, 210.0], [280.0, 260.0], [380.0, 230.0]];
    let grain_id = AssetId::from("test:live-edit-per-stroke-grain");
    let mut grain_bytes = vec![0u8; 64 * 64];
    for y in 0..64u32 {
        for x in 0..64u32 {
            grain_bytes[(y * 64 + x) as usize] = (((x * 17 + y * 31) ^ (x * y)) & 0xff) as u8;
        }
    }

    let make_grain_brush = |diameter: f32| BrushSnapshot {
        grain: Some(BrushGrain {
            texture: Some(grain_id.clone()),
            depth: 0.75,
            scale: 1.0,
            mode: GrainBlendMode::Multiply,
            placement: GrainPlacement::PerStroke,
            ..BrushGrain::paper(0.75)
        }),
        ..dry_brush(diameter, 0.7, 0.9)
    };

    let (base_doc, target) = base_document_with_underpaint(SampleDepth::U8);
    let brush_a = make_grain_brush(36.0);
    let brush_b = make_grain_brush(58.0);
    let ref_b = reference_tiles(
        &base_doc,
        target,
        brush_b.clone(),
        &stroke_points,
        300,
        Some((grain_id.clone(), 64, 64, grain_bytes.clone())),
    );
    let ref_a = reference_tiles(
        &base_doc,
        target,
        brush_a.clone(),
        &stroke_points,
        300,
        Some((grain_id.clone(), 64, 64, grain_bytes.clone())),
    );

    let (mut producer, mut engine) = make_engine(base_doc);
    engine
        .backend_mut()
        .prepare_asset(
            &grain_id,
            HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes: &grain_bytes },
        )
        .unwrap();
    set_brush_with_contact(&mut engine, brush_a.clone(), 42);
    push_stroke(&mut producer, 300, &stroke_points);
    let mut now = drive_until_settled(&mut engine, 1_000_000_000);

    let mut zoomed = view(EXTENT);
    zoomed.document_to_surface = [0.25, 0.0, 0.0, 0.25, 0.0, 0.0];
    engine.set_view(
        zoomed,
        ViewTransform {
            revision: 1,
            surface_to_document: [4.0, 0.0, 0.0, 4.0, 0.0, 0.0],
        },
    );
    assert_eq!(
        engine.preview_last_stroke(21, LiveBrushEdit::replace(brush_b.clone())),
        LiveEditSubmitResult::Accepted
    );
    render_live_frame(&mut engine, now);
    let preview_pixels_zoomed = crate::test_support::canonical_pixels(engine.backend_mut());
    now += 16_000_000;
    assert_eq!(
        engine.settle_last_stroke(LiveBrushEdit::replace(brush_b.clone())),
        LiveEditSubmitResult::Accepted
    );
    now = drive_until_settled(&mut engine, now);
    let settled_pixels_zoomed = crate::test_support::canonical_pixels(engine.backend_mut());
    assert_eq!(
        preview_pixels_zoomed, settled_pixels_zoomed,
        "PerStroke grain zoomed preview pixels must match settled B pixels"
    );
    assert_eq!(settled_tiles(&engine, target), ref_b, "PerStroke grain matches fresh stroke at B");

    assert_eq!(
        engine.settle_last_stroke(LiveBrushEdit::replace(brush_a)),
        LiveEditSubmitResult::Accepted
    );
    let _ = drive_until_settled(&mut engine, now);
    assert_eq!(settled_tiles(&engine, target), ref_a, "PerStroke grain matches fresh stroke back at A");
}

#[test]
fn live_edit_rotated_image_tip_halo_pages_cover_renderer_written_pages() {
    let tip_id = AssetId::from("test:live-edit-rotated-tip");
    let tip_bytes = vec![255u8; 64 * 32];
    let doc = empty_document(SampleDepth::U8);
    let target = doc.working.target.unwrap();
    let (mut producer, mut engine) = make_engine(doc);
    engine
        .backend_mut()
        .prepare_asset(
            &tip_id,
            HostImage { width: 64, height: 32, stride: 64, format: PixelFormat::R8Unorm, bytes: &tip_bytes },
        )
        .unwrap();

    let mut brush = dry_brush(96.0, 0.5, 0.9);
    brush.tip = BrushTip::Mask(tip_id);
    brush.aspect = 0.5;
    brush.angle_radians = 0.65;
    brush.shape.follow_direction = 1.0;

    let points = [[230.0, 240.0], [275.0, 265.0], [320.0, 290.0]];
    set_brush_with_contact(&mut engine, brush.clone(), 42);
    push_stroke(&mut producer, 400, &points);
    let now = drive_until_settled(&mut engine, 1_000_000_000);

    let mut bigger = brush.clone();
    bigger.diameter = 140.0;
    let style = DabStyle::for_brush(&bigger, StrokeTool::Brush);
    let mut generator = layer_engine::DabGenerator::new(RgbSpace::Srgb);
    generator.reset_for_stroke(layer_core::StrokeId(1), &bigger);
    let mut dabs = Vec::new();
    for (i, p) in points.iter().enumerate() {
        generator.append(
            layer_core::StrokePoint {
                position: Point { x: p[0], y: p[1] },
                pressure: 0.75,
                tilt: [0.0; 2],
                twist: 0.0,
                elapsed_micros: (i as u32) * 10_000,
            },
            &bigger,
            &mut dabs,
        );
    }
    let predicted_pages = layer_render::stamp_touched_pages(&style, &dabs, EXTENT, 0);

    assert_eq!(
        engine.settle_last_stroke(LiveBrushEdit::replace(bigger)),
        LiveEditSubmitResult::Accepted
    );
    let _ = drive_until_settled(&mut engine, now);
    let written_pages: BTreeSet<[u32; 2]> = settled_tiles(&engine, target)
        .keys()
        .filter(|k| k.plane == RasterPlane::Color)
        .map(|k| k.coordinate)
        .collect();
    assert!(!written_pages.is_empty());
    for page in &written_pages {
        assert!(
            predicted_pages.contains(page),
            "written page {page:?} missing from stamp_touched_pages {predicted_pages:?}"
        );
    }
}

#[test]
fn live_edit_preview_displays_intentional_empty_shows_before_and_cancel_restores_pixels() {
    let stroke_points = [[190.0, 210.0], [270.0, 250.0], [350.0, 270.0]];
    let (base_doc, target) = base_document_with_underpaint(SampleDepth::U8);
    let (mut producer, mut engine) = make_engine(base_doc);
    let mut now = drive_until_settled(&mut engine, 500_000_000);
    let before_stroke_pixels = crate::test_support::canonical_pixels(engine.backend_mut());

    let brush_a = dry_brush(30.0, 0.8, 0.9);
    let brush_big = dry_brush(84.0, 0.6, 0.95);
    let brush_zero = dry_brush(30.0, 0.8, 0.0);

    set_brush_with_contact(&mut engine, brush_a.clone(), 42);
    push_stroke(&mut producer, 500, &stroke_points);
    now = drive_until_settled(&mut engine, now);
    let original_pixels = crate::test_support::canonical_pixels(engine.backend_mut());
    let original_tiles = settled_tiles(&engine, target);
    assert_ne!(original_pixels, before_stroke_pixels);
    let stroke_id_after_draw = engine.document().next_stroke_id();

    assert_eq!(
        engine.preview_last_stroke(31, LiveBrushEdit::replace(brush_big)),
        LiveEditSubmitResult::Accepted
    );
    render_live_frame(&mut engine, now);
    now += 16_000_000;
    let preview_pixels = crate::test_support::canonical_pixels(engine.backend_mut());
    assert_ne!(preview_pixels, original_pixels, "live preview visibly updates canvas");
    assert_ne!(preview_pixels, before_stroke_pixels, "live preview draws new brush over before");

    assert_eq!(
        engine.preview_last_stroke(31, LiveBrushEdit::replace(brush_zero)),
        LiveEditSubmitResult::Accepted
    );
    render_live_frame(&mut engine, now);
    now += 16_000_000;
    let empty_pixels = crate::test_support::canonical_pixels(engine.backend_mut());
    assert_eq!(empty_pixels, before_stroke_pixels, "intentional empty preview shows before revision");

    engine.cancel_live_edit_preview(Some(31));
    let _ = drive_until_settled(&mut engine, now);
    let restored_pixels = crate::test_support::canonical_pixels(engine.backend_mut());
    assert_eq!(restored_pixels, original_pixels, "cancel restores exact canvas pixels");
    assert_eq!(settled_tiles(&engine, target), original_tiles);
    assert_eq!(engine.document().next_stroke_id(), stroke_id_after_draw);
}

#[test]
fn live_edit_preview_refusal_on_first_move_preserves_displayed_stroke() {
    let mut doc = Document::new(
        layer_core::authored::PortableId::random(),
        4096,
        4096,
        DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
    );
    doc.artwork
        .compositions
        .get_mut(doc.artwork.root)
        .unwrap()
        .color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let renderer = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let (mut producer, consumer) = input_queue(256);
    let view_state = layer_render::ViewState {
        width_px: 512,
        height_px: 512,
        document_to_surface: [1.0, 0.0, 0.0, 1.0, -1792.0, -1792.0],
    };
    let transform = ViewTransform {
        revision: 0,
        surface_to_document: [1.0, 0.0, 0.0, 1.0, 1792.0, 1792.0],
    };
    let mut engine = CanvasEngine::new(renderer, doc, consumer, view_state, transform).unwrap();
    let mut now = drive_until_settled(&mut engine, 500_000_000);
    let before_stroke_pixels = crate::test_support::canonical_pixels(engine.backend_mut());

    let mut small = dry_brush(48.0, 0.9, 1.0);
    small.aspect = 1.0;
    small.shape.follow_direction = 0.0;
    set_brush_with_contact(&mut engine, small.clone(), 42);
    push_stroke(&mut producer, 600, &[[256.0, 256.0], [256.0, 256.0]]);
    now = drive_until_settled(&mut engine, now);
    let original_pixels = crate::test_support::canonical_pixels(engine.backend_mut());
    assert_ne!(original_pixels, before_stroke_pixels);

    let mut giant = small;
    giant.diameter = 2048.0;
    assert_eq!(
        engine.preview_last_stroke(41, LiveBrushEdit::replace(giant)),
        LiveEditSubmitResult::Accepted
    );
    render_live_frame(&mut engine, now);
    now += 16_000_000;
    let after_refusal_pixels = crate::test_support::canonical_pixels(engine.backend_mut());
    assert_eq!(
        after_refusal_pixels, original_pixels,
        "first-move slot refusal must keep the original stroke displayed"
    );
    render_live_frame(&mut engine, now);
    let after_ack_pixels = crate::test_support::canonical_pixels(engine.backend_mut());
    assert_eq!(
        after_ack_pixels, original_pixels,
        "subsequent frame after refusal must keep the original stroke displayed"
    );
    assert!(matches!(
        engine.live_edit_status(),
        LiveEditStatus::FallbackOnRelease { .. }
    ));
}

#[test]
fn live_edit_delayed_pan_during_oversized_preview_preserves_displayed_stroke() {
    let mut doc = Document::new(
        layer_core::authored::PortableId::random(),
        4096,
        4096,
        DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
    );
    doc.artwork
        .compositions
        .get_mut(doc.artwork.root)
        .unwrap()
        .color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let before_doc = doc.clone();
    let target = doc.working.target.unwrap();
    let renderer = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let (mut producer, consumer) = input_queue(256);
    let view_state = layer_render::ViewState {
        width_px: 512,
        height_px: 512,
        document_to_surface: [1.0, 0.0, 0.0, 1.0, -1792.0, -1792.0],
    };
    let transform = ViewTransform {
        revision: 0,
        surface_to_document: [1.0, 0.0, 0.0, 1.0, 1792.0, 1792.0],
    };
    let mut engine = CanvasEngine::new(renderer, doc, consumer, view_state, transform).unwrap();
    let mut now = drive_until_settled(&mut engine, 500_000_000);
    let before_stroke_pixels = crate::test_support::canonical_pixels(engine.backend_mut());

    let mut small = dry_brush(48.0, 0.9, 1.0);
    small.aspect = 1.0;
    small.shape.follow_direction = 0.0;
    set_brush_with_contact(&mut engine, small.clone(), 42);
    push_stroke(&mut producer, 610, &[[256.0, 256.0], [256.0, 256.0]]);
    now = drive_until_settled(&mut engine, now);
    render_live_frame(&mut engine, now);
    now += 16_000_000;
    let original_pixels = crate::test_support::canonical_pixels(engine.backend_mut());
    assert_ne!(original_pixels, before_stroke_pixels);

    let mut giant = small;
    giant.diameter = 2048.0;
    let giant_style = DabStyle::for_brush(&giant, StrokeTool::Brush);
    let dabs = [layer_render::Dab {
        center: Point { x: 2048.0, y: 2048.0 },
        radii: [1024.0, 1024.0],
        rotation: [1.0, 0.0],
        dilution: 0.0, motion: [0.0, 0.0],
        color_rgba_linear: giant.color_rgba_linear,
        flow: 0.9,
        hardness: 0.9,
        texture_sign: [1.0, 1.0],
        material: [0.0; 4],
        previous: [0.0; 4],
        contact: [1.0, 0.0, 0.0, 0.0],
        previous_contact: [0.0; 4],
        live: Default::default(),
    }];
    let attempt = layer_core::StrokeId::transient(77);
    let live_frame = layer_render::LiveEditFrame {
        attempt,
        candidate: 77, scene: 0, ordinal: 0, carried_before: false,
        target,
        mode: layer_render::LiveEditFrameMode::Preview,
        sub_range: None,
        tile_size: None,
        step_work: 197_120,
    };
    let batch = layer_render::DabBatch {
        preview_end: None,
        stroke_id: attempt,
        target,
        kind: layer_render::DabBatchKind::Preview,
        stroke_start: true,
        stroke_end: false,
        held_preview: false,
        first_dab: 0,
        dab_count: 1,
        first_stroke_dab: 0,
        style: giant_style,
        damage: layer_core::Rect {
            min: Point { x: 1024.0, y: 1024.0 },
            max: Point { x: 3072.0, y: 3072.0 },
        },
    };
    let before_rev = before_doc.target_raster(target).unwrap().clone();
    let restore = [(target, before_rev)];
    let renderer = engine.backend_mut();
    renderer.set_live_edit_frame(Some(live_frame));
    let packet1 = layer_render::FramePacket {
        time_seconds: now as f32 * 1e-9,
        view: view_state,
        document_extent: [4096, 4096],
        scene: before_doc.scene(),
        inspect_mask: None,
        selection_overlays: None,
        dabs: &dabs,
        dab_batches: std::slice::from_ref(&batch),
        restore_rasters: &restore,
        stamp_publication: None,
        reset_layers: false,
        commit_rasters: true,
        composite_all: true,
        blend_space: layer_core::BlendSpace::Linear,
    };
    let ready1 = match renderer.submission_turn(packet1, None) {
        layer_render::SubmissionTurn::Ready(ready) => ready,
        _ => panic!("expected Ready submission"),
    };
    renderer.submit_ready(ready1, packet1).unwrap();
    assert!(renderer.take_live_edit_outcome().is_some_and(|o| o.kind == layer_render::LiveEditOutcomeKind::Refused));
    renderer.wait_idle().unwrap();
    assert_eq!(renderer.take_paint_timing(), None, "a refused preview step must not feed the paint timer");

    renderer.set_live_edit_frame(Some(live_frame));
    let packet2 = layer_render::FramePacket {
        time_seconds: (now + 16_000_000) as f32 * 1e-9,
        view: view_state,
        document_extent: [4096, 4096],
        scene: before_doc.scene(),
        inspect_mask: None,
        selection_overlays: None,
        dabs: &[],
        dab_batches: &[],
        restore_rasters: &[],
        stamp_publication: None,
        reset_layers: false,
        commit_rasters: true,
        composite_all: true,
        blend_space: layer_core::BlendSpace::Linear,
    };
    let ready2 = match renderer.submission_turn(packet2, None) {
        layer_render::SubmissionTurn::Ready(ready) => ready,
        _ => panic!("expected Ready submission"),
    };
    renderer.submit_ready(ready2, packet2).unwrap();
    let after_pan_pixels = crate::test_support::canonical_pixels(renderer);
    assert!(
        after_pan_pixels == original_pixels,
        "repeat/pan frame carrying pre-stroke scene before Refused reply must preserve displayed stroke"
    );
}

#[test]
fn live_edit_failures_undo_redo_and_save_reopen_parity() {
    let stroke_points = [[180.0, 210.0], [280.0, 250.0], [380.0, 230.0]];
    let (base_doc, target) = base_document_with_underpaint(SampleDepth::U8);
    let brush_a = dry_brush(30.0, 0.8, 0.9);
    let mut brush_b = dry_brush(66.0, 0.55, 0.95);
    brush_b.rendering.wet_edge = 0.5;
    let ref_b = reference_tiles(&base_doc, target, brush_b.clone(), &stroke_points, 700, None);

    let (mut producer, mut engine) = make_engine(base_doc);
    let mut now = drive_until_settled(&mut engine, 500_000_000);
    let underpaint_pixels = crate::test_support::canonical_pixels(engine.backend_mut());
    let underpaint_tiles = settled_tiles(&engine, target);

    set_brush_with_contact(&mut engine, brush_a, 42);
    push_captured_stroke(&mut producer, &mut engine, 700, &stroke_points);
    now = drive_until_settled(&mut engine, now);

    assert_eq!(
        engine.settle_last_stroke(LiveBrushEdit::replace(brush_b)),
        LiveEditSubmitResult::Accepted
    );
    now = drive_until_settled(&mut engine, now);
    let settled_b_pixels = crate::test_support::canonical_pixels(engine.backend_mut());
    let settled_b_tiles = settled_tiles(&engine, target);
    assert_tiles_eq(&settled_b_tiles, &ref_b, "settled B matches fresh reference");

    let doc = engine.document();
    let capture = doc
        .artwork
        .capture(layer_core::authored::CaptureCheckpoint {
            document: doc.artwork.id,
            owner: doc.owner,
            session_generation: 0,
            artwork_generation: doc.revision,
            working_generation: doc.working.generation,
            edit_checkpoint: 0,
        })
        .unwrap();
    let cancelled = std::sync::atomic::AtomicBool::new(false);
    let prepared = layer_core::package::codec::PreparedPackage::prepare(&capture, None, &cancelled).unwrap();
    let mut bytes = Vec::new();
    prepared.write(&mut bytes, &cancelled).unwrap();
    let chunks = bytes
        .chunks(layer_core::package::MAX_RANGE_BYTES)
        .map(Arc::<[u8]>::from)
        .collect();
    let source = layer_core::package::ImmutableBacking::new(Arc::new(
        layer_core::package::transport::ChunkedBytes::new(chunks).unwrap(),
    ))
    .unwrap();
    let layer_core::package::codec::OpenOutcome::Candidate { artwork, .. } =
        layer_core::package::codec::open(source, Default::default(), &cancelled).unwrap()
    else {
        panic!("expected editable artwork on reopen");
    };
    let reopened = Document::from_artwork(artwork).unwrap();
    let reopened_target = SourceTarget::Paint(reopened.artwork.paint.iter().next().unwrap().0);
    let reopened_data = reopened
        .target_raster(reopened_target)
        .unwrap()
        .try_data()
        .unwrap()
        .unwrap();
    let mut reopened_tiles = BTreeMap::new();
    for (&key, blob) in &reopened_data.tiles {
        let decoded = blob.try_backing().unwrap().unwrap().decode_on_worker().unwrap();
        if decoded.iter().any(|&b| b != 0) {
            reopened_tiles.insert(key, decoded);
        }
    }
    assert_tiles_eq(&reopened_tiles, &ref_b, "save and reopen preserves exact settled B tiles");

    assert!(engine.undo().unwrap());
    now = drive_until_settled(&mut engine, now);
    assert_eq!(
        crate::test_support::canonical_pixels(engine.backend_mut()),
        underpaint_pixels,
        "Document Undo after live settle restores exact before pixels"
    );
    assert_tiles_eq(&settled_tiles(&engine, target), &underpaint_tiles, "Document Undo tiles");

    assert!(engine.redo().unwrap());
    let _ = drive_until_settled(&mut engine, now);
    assert_eq!(
        crate::test_support::canonical_pixels(engine.backend_mut()),
        settled_b_pixels,
        "Document Redo after live settle restores exact settled B pixels"
    );
    assert_tiles_eq(&settled_tiles(&engine, target), &ref_b, "Document Redo tiles");
}

#[test]
fn live_edit_phase2_contact_dry_media_settled_parity_and_cancel() {
    let stroke_points = [[180.0, 220.0], [260.0, 250.0], [340.0, 230.0]];
    let (base_doc, target) = base_document_with_underpaint(SampleDepth::U8);

    let make_preset = |preset: DefaultBrushPreset, diameter: f32, opacity: f32| {
        let mut b = default_brush(preset);
        b.color_rgba_linear = [0.85, 0.2, 0.15, 1.0];
        b.diameter = diameter;
        b.opacity = opacity;
        b.stabilization.strength = 0.0;
        b.taper.mode = layer_core::TaperMode::Off;
        b
    };

    let cases = [
        ("Pencil", make_preset(DefaultBrushPreset::Pencil, 14.0, 1.0), make_preset(DefaultBrushPreset::Pencil, 28.0, 1.0)),
        ("Charcoal", make_preset(DefaultBrushPreset::Charcoal, 24.0, 1.0), make_preset(DefaultBrushPreset::Charcoal, 42.0, 1.0)),
        ("PastelBlock", make_preset(DefaultBrushPreset::PastelBlock, 30.0, 1.0), make_preset(DefaultBrushPreset::PastelBlock, 48.0, 1.0)),
        ("Chalk", make_preset(DefaultBrushPreset::Chalk, 24.0, 1.0), make_preset(DefaultBrushPreset::Chalk, 40.0, 1.0)),
        ("Crayon", make_preset(DefaultBrushPreset::Crayon, 20.0, 1.0), make_preset(DefaultBrushPreset::Crayon, 36.0, 1.0)),
        ("GPen", make_preset(DefaultBrushPreset::GPen, 16.0, 1.0), make_preset(DefaultBrushPreset::GPen, 32.0, 1.0)),
        ("Monoline", make_preset(DefaultBrushPreset::Monoline, 18.0, 1.0), make_preset(DefaultBrushPreset::Monoline, 34.0, 1.0)),
        ("WetInk", make_preset(DefaultBrushPreset::WetInk, 24.0, 1.0), make_preset(DefaultBrushPreset::WetInk, 44.0, 1.0)),
    ];

    for (index, (name, brush_a, brush_b)) in cases.into_iter().enumerate() {
        let ref_a = reference_tiles(&base_doc, target, brush_a.clone(), &stroke_points, 100, None);
        let ref_b = reference_tiles(&base_doc, target, brush_b.clone(), &stroke_points, 100, None);
        assert_ne!(ref_a, ref_b, "{name}: A and B reference tiles must differ");

        let (mut producer, mut engine) = make_engine(base_doc.clone());
        let mut now = drive_until_settled(&mut engine, 100_000_000);
        set_brush_with_contact(&mut engine, brush_a.clone(), 60 + index as u32);
        push_captured_stroke(&mut producer, &mut engine, 100, &stroke_points);
        now = drive_until_settled(&mut engine, now.max(500_000_000));
        assert!(
            matches!(engine.live_edit_status(), LiveEditStatus::Ready { .. }),
            "{name}: must become Ready after backing"
        );
        assert_tiles_eq(&settled_tiles(&engine, target), &ref_a, &format!("{name}: initial A"));
        let pixels_a = crate::test_support::canonical_pixels(engine.backend_mut());

        assert_eq!(
            engine.preview_last_stroke(1, LiveBrushEdit::replace(brush_b.clone())),
            LiveEditSubmitResult::Accepted
        );
        now = drive_until_settled(&mut engine, now);
        let preview_pixels = crate::test_support::canonical_pixels(engine.backend_mut());
        assert_ne!(preview_pixels, pixels_a, "{name}: live preview B must visibly change display");

        render_live_frame(&mut engine, now);
        now += 16_000_000;
        assert_eq!(
            crate::test_support::canonical_pixels(engine.backend_mut()),
            preview_pixels,
            "{name}: live preview B must persist across subsequent repaint frames"
        );

        engine.cancel_live_edit_preview(Some(1));
        now = drive_until_settled(&mut engine, now);
        assert_eq!(
            crate::test_support::canonical_pixels(engine.backend_mut()),
            pixels_a,
            "{name}: cancel must restore exact A pixels"
        );
        assert_tiles_eq(&settled_tiles(&engine, target), &ref_a, &format!("{name}: cancel tiles"));

        assert_eq!(
            engine.settle_last_stroke(LiveBrushEdit::replace(brush_b)),
            LiveEditSubmitResult::Accepted
        );
        now = drive_until_settled(&mut engine, now);
        assert_tiles_eq(&settled_tiles(&engine, target), &ref_b, &format!("{name}: settle B parity"));

        assert_eq!(
            engine.settle_last_stroke(LiveBrushEdit::replace(brush_a)),
            LiveEditSubmitResult::Accepted
        );
        let _ = drive_until_settled(&mut engine, now);
        assert_tiles_eq(&settled_tiles(&engine, target), &ref_a, &format!("{name}: A->B->A parity"));
    }
}

#[allow(clippy::too_many_arguments)]
fn drive_timed_stroke(
    producer: &mut InputProducer<PenEvent>,
    engine: &mut CanvasEngine<WgpuRasterizer>,
    seq_base: u64,
    start_ns: u64,
    hold_steps: u64,
    start_pos: [f32; 2],
    move_pos: [f32; 2],
    end_pos: [f32; 2],
) -> u64 {
    let down = PenEvent {
        device_id: 1,
        sequence: seq_base,
        timestamp_ns: start_ns,
        view_revision: 0,
        surface_position: Point { x: start_pos[0], y: start_pos[1] },
        pressure: 0.75,
        tilt_radians: [0.0; 2],
        twist_radians: 0.0,
        distance: 0.0,
        phase: PenPhase::Down,
        tool: ToolKind::Pen,
        flags: SampleFlags::PRIMARY,
    };
    let flush_step = |engine: &mut CanvasEngine<WgpuRasterizer>, ts: u64| {
        render_live_frame(engine, ts);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while (engine.raster_backing_pending() || !engine.backend().can_submit())
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(1));
            render_live_frame(engine, ts);
        }
    };
    producer.push(down).unwrap();
    engine.capture_queued_contact(down);
    flush_step(engine, start_ns);
    let mut now = start_ns;
    for _ in 0..hold_steps {
        now += 50_000_000;
        flush_step(engine, now);
    }
    now += 30_000_000;
    let moved = PenEvent {
        sequence: seq_base + 1,
        timestamp_ns: now,
        surface_position: Point { x: move_pos[0], y: move_pos[1] },
        phase: PenPhase::Move,
        ..down
    };
    producer.push(moved).unwrap();
    now += 30_000_000;
    let up = PenEvent {
        sequence: seq_base + 2,
        timestamp_ns: now,
        surface_position: Point { x: end_pos[0], y: end_pos[1] },
        pressure: 0.0,
        phase: PenPhase::Up,
        ..down
    };
    producer.push(up).unwrap();
    engine.capture_queued_contact(up);
    drive_until_settled(engine, now)
}

#[test]
fn live_edit_phase2_timed_emission_airbrush_parity_rate_taper_and_post_hold_motion() {
    let (base_doc, target) = base_document_with_underpaint(SampleDepth::U8);

    let mut airbrush_a = default_brush(DefaultBrushPreset::Airbrush);
    airbrush_a.color_rgba_linear = [0.85, 0.2, 0.15, 1.0];
    airbrush_a.diameter = 34.0;
    airbrush_a.spacing = 0.4;
    airbrush_a.path.continuous_rate_hz = 10.0;
    airbrush_a.stabilization.strength = 0.0;
    airbrush_a.taper.mode = layer_core::TaperMode::Off;

    let mut airbrush_b = airbrush_a.clone();
    airbrush_b.path.continuous_rate_hz = 60.0;
    airbrush_b.diameter = 46.0;

    let mut airbrush_preview = airbrush_b.clone();
    airbrush_preview.path.continuous_rate_hz = 80.0;
    airbrush_preview.diameter = 64.0;

    let reference = |brush: BrushSnapshot| {
        let (mut p, mut eng) = make_engine(base_doc.clone());
        let now = drive_until_settled(&mut eng, 50_000_000);
        eng.set_instant_feedback(layer_engine::InstantFeedbackConfig {
            enabled: false,
            use_platform_prediction: false,
            ..Default::default()
        })
        .unwrap();
        set_brush_with_contact(&mut eng, brush, 50);
        drive_timed_stroke(&mut p, &mut eng, 50, now.max(100_000_000), 6, [180.0, 220.0], [270.0, 240.0], [340.0, 230.0]);
        settled_tiles(&eng, target)
    };
    let ref_a = reference(airbrush_a.clone());
    let ref_b = reference(airbrush_b.clone());
    assert_ne!(ref_a, ref_b, "rate increase + diameter change must alter settled tiles");

    let (mut producer, mut engine) = make_engine(base_doc.clone());
    let init_now = drive_until_settled(&mut engine, 50_000_000);
    engine
        .set_instant_feedback(layer_engine::InstantFeedbackConfig {
            enabled: false,
            use_platform_prediction: false,
            ..Default::default()
        })
        .unwrap();
    set_brush_with_contact(&mut engine, airbrush_a.clone(), 50);
    let mut now = drive_timed_stroke(&mut producer, &mut engine, 50, init_now.max(100_000_000), 6, [180.0, 220.0], [270.0, 240.0], [340.0, 230.0]);
    assert!(matches!(engine.live_edit_status(), LiveEditStatus::Ready { .. }));
    assert_tiles_eq(&settled_tiles(&engine, target), &ref_a, "Airbrush original A");

    let assert_tiles_within_1_lsb = |actual: &BTreeMap<TileKey, Vec<u8>>, expected: &BTreeMap<TileKey, Vec<u8>>, label: &str| {
        let actual_keys: Vec<_> = actual.keys().copied().collect();
        let expected_keys: Vec<_> = expected.keys().copied().collect();
        assert_eq!(actual_keys, expected_keys, "{label}: tile keys differ");
        for (key, exp) in expected {
            let got = &actual[key];
            assert_eq!(got.len(), exp.len(), "{label}: tile {key:?} byte len differs");
            for (idx, (&a, &b)) in got.iter().zip(exp).enumerate() {
                assert!(
                    a.abs_diff(b) <= 1,
                    "{label}: tile {key:?} differs at byte {idx} by more than 1 LSB (got {a} expected {b})"
                );
            }
        }
    };

    assert_eq!(
        engine.settle_last_stroke(LiveBrushEdit::replace(airbrush_b.clone())),
        LiveEditSubmitResult::Accepted
    );
    now = drive_until_settled(&mut engine, now);
    let settled_b = settled_tiles(&engine, target);
    assert_tiles_within_1_lsb(&settled_b, &ref_b, "Airbrush rate increase 10->60 Hz + post-hold motion");
    let pixels_b = crate::test_support::canonical_pixels(engine.backend_mut());

    assert_eq!(
        engine.preview_last_stroke(1, LiveBrushEdit::replace(airbrush_preview)),
        LiveEditSubmitResult::Accepted
    );
    now = drive_until_settled(&mut engine, now);
    assert_ne!(
        crate::test_support::canonical_pixels(engine.backend_mut()),
        pixels_b,
        "Airbrush preview must visibly update display"
    );
    engine.cancel_live_edit_preview(Some(1));
    now = drive_until_settled(&mut engine, now);
    assert_eq!(crate::test_support::canonical_pixels(engine.backend_mut()), pixels_b, "Airbrush preview cancel preserves B");
    assert_tiles_eq(&settled_tiles(&engine, target), &settled_b, "Airbrush cancel tiles");

    assert_eq!(
        engine.settle_last_stroke(LiveBrushEdit::replace(airbrush_a.clone())),
        LiveEditSubmitResult::Accepted
    );
    let _ = drive_until_settled(&mut engine, now);
    assert_tiles_within_1_lsb(&settled_tiles(&engine, target), &ref_a, "Airbrush A->B->A");

    let mut tapered_a = airbrush_b.clone();
    tapered_a.taper.mode = layer_core::TaperMode::Fixed;
    tapered_a.taper.fixed_widths = [0.0, 40.0];
    let ref_tapered = reference(tapered_a.clone());
    assert_ne!(ref_tapered, ref_b);

    let (mut producer2, mut engine2) = make_engine(base_doc);
    let init_now2 = drive_until_settled(&mut engine2, 50_000_000);
    engine2
        .set_instant_feedback(layer_engine::InstantFeedbackConfig {
            enabled: false,
            use_platform_prediction: false,
            ..Default::default()
        })
        .unwrap();
    set_brush_with_contact(&mut engine2, tapered_a.clone(), 51);
    let mut now2 = drive_timed_stroke(&mut producer2, &mut engine2, 50, init_now2.max(100_000_000), 6, [180.0, 220.0], [270.0, 240.0], [340.0, 230.0]);
    assert_tiles_eq(&settled_tiles(&engine2, target), &ref_tapered, "Airbrush tapered original");

    assert_eq!(
        engine2.settle_last_stroke(LiveBrushEdit::replace(airbrush_b)),
        LiveEditSubmitResult::Accepted
    );
    now2 = drive_until_settled(&mut engine2, now2);
    assert_tiles_eq(
        &settled_tiles(&engine2, target),
        &settled_b,
        "Airbrush taper ON -> OFF matches rate-edited 60 Hz settle bit-for-bit",
    );
    assert_tiles_within_1_lsb(&settled_tiles(&engine2, target), &ref_b, "Airbrush taper ON -> OFF vs live multi-frame");

    assert_eq!(
        engine2.settle_last_stroke(LiveBrushEdit::replace(tapered_a)),
        LiveEditSubmitResult::Accepted
    );
    let _ = drive_until_settled(&mut engine2, now2);
    assert_tiles_eq(&settled_tiles(&engine2, target), &ref_tapered, "Airbrush taper A->B->A");
}

#[test]
fn live_edit_phase2_second_tip_settled_parity_preview_and_cancel() {
    let stroke_points = [[180.0, 220.0], [270.0, 255.0], [360.0, 235.0]];
    let (base_doc, target) = base_document_with_underpaint(SampleDepth::U8);
    let tip_id = AssetId::from("test:live-edit-second-tip");
    let mut tip_bytes = vec![0u8; 32 * 32];
    for y in 0..32u32 {
        for x in 0..32u32 {
            let dx = x as f32 - 15.5;
            let dy = y as f32 - 15.5;
            let r = (dx * dx + dy * dy).sqrt() / 15.0;
            let stripe = if ((x / 4) + (y / 4)) % 2 == 0 { 1.0 } else { 0.35 };
            tip_bytes[(y * 32 + x) as usize] = ((1.0 - r).clamp(0.0, 1.0) * stripe * 255.0) as u8;
        }
    }
    let asset = Some((tip_id.clone(), 32, 32, tip_bytes.clone()));

    for (mode_name, join) in [
        ("Multiply", layer_core::SecondBrushJoin::Multiply),
        ("Wash", layer_core::SecondBrushJoin::Wash),
    ] {
        let mut brush_a = dry_brush(36.0, 0.85, 0.9);
        let mut sec_a = layer_core::BrushSecond {
            join,
            strength: 0.75,
            size_ratio: 0.45,
            ..Default::default()
        };
        sec_a.brush.tip = BrushTip::Mask(tip_id.clone());
        sec_a.brush.spacing = 0.35;
        sec_a.brush.shape.count = 2;
        brush_a.second_brush = Some(sec_a);
        let mut brush_b = brush_a.clone();
        brush_b.diameter = 52.0;
        brush_b.second_brush.as_mut().unwrap().strength = 1.0;
        brush_b.second_brush.as_mut().unwrap().size_ratio = 0.7;
        let mut brush_no_second = brush_b.clone();
        brush_no_second.second_brush = None;

        let ref_a = reference_tiles(&base_doc, target, brush_a.clone(), &stroke_points, 120, asset.clone());
        let ref_b = reference_tiles(&base_doc, target, brush_b.clone(), &stroke_points, 120, asset.clone());
        let ref_none = reference_tiles(&base_doc, target, brush_no_second.clone(), &stroke_points, 120, None);
        assert_ne!(ref_a, ref_b, "{mode_name}: A and B must differ");
        assert_ne!(ref_b, ref_none, "{mode_name}: second tip must visibly affect settled tiles");

        let (mut producer, mut engine) = make_engine(base_doc.clone());
        let init_now = drive_until_settled(&mut engine, 50_000_000);
        engine
            .backend_mut()
            .prepare_asset(
                &tip_id,
                HostImage { width: 32, height: 32, stride: 32, format: PixelFormat::R8Unorm, bytes: &tip_bytes },
            )
            .unwrap();
        set_brush_with_contact(&mut engine, brush_a.clone(), 80);
        push_captured_stroke(&mut producer, &mut engine, 120, &stroke_points);
        let mut now = drive_until_settled(&mut engine, init_now.max(500_000_000));
        assert_tiles_eq(&settled_tiles(&engine, target), &ref_a, &format!("{mode_name}: initial A"));
        let pixels_a = crate::test_support::canonical_pixels(engine.backend_mut());

        assert_eq!(
            engine.preview_last_stroke(1, LiveBrushEdit::replace(brush_b.clone())),
            LiveEditSubmitResult::Accepted
        );
        now = drive_until_settled(&mut engine, now);
        assert_ne!(
            crate::test_support::canonical_pixels(engine.backend_mut()),
            pixels_a,
            "{mode_name}: second-tip preview must update display"
        );

        engine.cancel_live_edit_preview(Some(1));
        now = drive_until_settled(&mut engine, now);
        assert_eq!(
            crate::test_support::canonical_pixels(engine.backend_mut()),
            pixels_a,
            "{mode_name}: cancel restores exact A pixels"
        );
        assert_tiles_eq(&settled_tiles(&engine, target), &ref_a, &format!("{mode_name}: cancel tiles"));

        assert_eq!(
            engine.settle_last_stroke(LiveBrushEdit::replace(brush_b)),
            LiveEditSubmitResult::Accepted
        );
        now = drive_until_settled(&mut engine, now);
        assert_tiles_eq(&settled_tiles(&engine, target), &ref_b, &format!("{mode_name}: settle B parity"));

        assert_eq!(
            engine.settle_last_stroke(LiveBrushEdit::replace(brush_no_second)),
            LiveEditSubmitResult::Accepted
        );
        now = drive_until_settled(&mut engine, now);
        assert_tiles_eq(&settled_tiles(&engine, target), &ref_none, &format!("{mode_name}: disable second tip parity"));

        assert_eq!(
            engine.settle_last_stroke(LiveBrushEdit::replace(brush_a)),
            LiveEditSubmitResult::Accepted
        );
        let _ = drive_until_settled(&mut engine, now);
        assert_tiles_eq(&settled_tiles(&engine, target), &ref_a, &format!("{mode_name}: A->B->A parity"));
    }

    let plain = dry_brush(36.0, 0.85, 0.9);
    let mut with_second = plain.clone();
    let mut sec = layer_core::BrushSecond {
        join: layer_core::SecondBrushJoin::Wash,
        strength: 0.9,
        size_ratio: 0.65,
        ..Default::default()
    };
    sec.brush.tip = BrushTip::Mask(tip_id.clone());
    sec.brush.spacing = 0.35;
    sec.brush.shape.count = 2;
    with_second.second_brush = Some(sec);
    let ref_second = reference_tiles(&base_doc, target, with_second.clone(), &stroke_points, 140, asset);
    let (mut p_plain, mut eng_plain) = make_engine(base_doc);
    let init_plain = drive_until_settled(&mut eng_plain, 50_000_000);
    eng_plain
        .backend_mut()
        .prepare_asset(
            &tip_id,
            HostImage { width: 32, height: 32, stride: 32, format: PixelFormat::R8Unorm, bytes: &tip_bytes },
        )
        .unwrap();
    set_brush_with_contact(&mut eng_plain, plain, 81);
    push_captured_stroke(&mut p_plain, &mut eng_plain, 140, &stroke_points);
    let mut now_plain = drive_until_settled(&mut eng_plain, init_plain.max(500_000_000));
    let plain_pixels = crate::test_support::canonical_pixels(eng_plain.backend_mut());
    assert_eq!(
        eng_plain.preview_last_stroke(2, LiveBrushEdit::replace(with_second.clone())),
        LiveEditSubmitResult::Accepted
    );
    now_plain = drive_until_settled(&mut eng_plain, now_plain);
    assert_ne!(
        crate::test_support::canonical_pixels(eng_plain.backend_mut()),
        plain_pixels,
        "enabling a second tip in live preview must compile and display"
    );
    assert_eq!(
        eng_plain.settle_last_stroke(LiveBrushEdit::replace(with_second)),
        LiveEditSubmitResult::Accepted
    );
    let _ = drive_until_settled(&mut eng_plain, now_plain);
    assert_tiles_eq(&settled_tiles(&eng_plain, target), &ref_second, "plain -> second tip settle");
}

#[test]
fn live_edit_phase2_layer_mask_dry_stamp_and_contact_parity() {
    let stroke_points = [[180.0, 220.0], [270.0, 250.0], [350.0, 230.0]];
    let (mut base_doc, _) = base_document_with_underpaint(SampleDepth::U8);
    let mut mask = layer_core::CoverageSnapshot::reveal_all(
        base_doc.artwork.coverage.next_handle(),
        EXTENT,
        [0; 2],
    );
    mask.source.default_coverage = 0.0;
    crate::layer_tests::placement::set_mask(&mut base_doc, mask);
    let mask_target = SourceTarget::Coverage(crate::layer_tests::placement::mask_snapshot(&base_doc).target);
    base_doc.working.target = Some(mask_target);

    let mut stamp_a = dry_brush(30.0, 0.8, 0.9);
    stamp_a.color_rgba_linear = [0.2, 0.9, 0.3, 1.0];
    let mut stamp_b = stamp_a.clone();
    stamp_b.diameter = 54.0;
    stamp_b.hardness = 0.25;

    let mut pencil_a = layer_core::default_brush(DefaultBrushPreset::Pencil);
    pencil_a.diameter = 16.0;
    pencil_a.stabilization.strength = 0.0;
    pencil_a.taper.mode = layer_core::TaperMode::Off;
    let mut pencil_b = pencil_a.clone();
    pencil_b.diameter = 32.0;

    for (name, brush_a, brush_b) in [
        ("Mask-DryStamp", stamp_a.clone(), stamp_b.clone()),
        ("Mask-ContactPencil", pencil_a, pencil_b),
    ] {
        let ref_a = reference_tiles(&base_doc, mask_target, brush_a.clone(), &stroke_points, 140, None);
        let ref_b = reference_tiles(&base_doc, mask_target, brush_b.clone(), &stroke_points, 140, None);
        assert_ne!(ref_a, ref_b, "{name}: A and B mask tiles must differ");

        let (mut producer, mut engine) = make_engine(base_doc.clone());
        let init_now = drive_until_settled(&mut engine, 50_000_000);
        set_brush_with_contact(&mut engine, brush_a.clone(), 90);
        push_captured_stroke(&mut producer, &mut engine, 140, &stroke_points);
        let mut now = drive_until_settled(&mut engine, init_now.max(500_000_000));
        assert!(matches!(engine.live_edit_status(), LiveEditStatus::Ready { .. }), "{name}: must be Ready");
        assert_tiles_eq(&settled_tiles(&engine, mask_target), &ref_a, &format!("{name}: initial A"));
        let pixels_a = crate::test_support::canonical_pixels(engine.backend_mut());

        assert_eq!(
            engine.preview_last_stroke(1, LiveBrushEdit::replace(brush_b.clone())),
            LiveEditSubmitResult::Accepted
        );
        now = drive_until_settled(&mut engine, now);
        assert_ne!(
            crate::test_support::canonical_pixels(engine.backend_mut()),
            pixels_a,
            "{name}: mask preview B must update displayed pixels"
        );

        engine.cancel_live_edit_preview(Some(1));
        now = drive_until_settled(&mut engine, now);
        assert!(
            crate::test_support::max_error(&crate::test_support::canonical_pixels(engine.backend_mut()), &pixels_a) <= 1e-6,
            "{name}: mask cancel must restore A's pixels"
        );
        assert_tiles_eq(&settled_tiles(&engine, mask_target), &ref_a, &format!("{name}: cancel tiles"));

        assert_eq!(
            engine.settle_last_stroke(LiveBrushEdit::replace(brush_b)),
            LiveEditSubmitResult::Accepted
        );
        now = drive_until_settled(&mut engine, now);
        assert_tiles_eq(&settled_tiles(&engine, mask_target), &ref_b, &format!("{name}: settle B parity"));

        assert_eq!(
            engine.settle_last_stroke(LiveBrushEdit::replace(brush_a)),
            LiveEditSubmitResult::Accepted
        );
        let _ = drive_until_settled(&mut engine, now);
        assert_tiles_eq(&settled_tiles(&engine, mask_target), &ref_a, &format!("{name}: A->B->A parity"));
    }

    let mut inverted_doc = base_doc.clone();
    let owner = inverted_doc.working.occurrence.unwrap();
    inverted_doc.artwork.occurrences.get_mut(owner).unwrap().mask.as_mut().unwrap().inverted = true;
    if let SourceTarget::Coverage(h) = mask_target {
        inverted_doc.artwork.coverage.get_mut(h).unwrap().default_coverage = 1.0;
    }
    let ref_inv_b = reference_tiles(&inverted_doc, mask_target, stamp_b.clone(), &stroke_points, 150, None);
    let (mut p_inv, mut eng_inv) = make_engine(inverted_doc);
    let init_inv = drive_until_settled(&mut eng_inv, 50_000_000);
    set_brush_with_contact(&mut eng_inv, stamp_a, 91);
    push_captured_stroke(&mut p_inv, &mut eng_inv, 150, &stroke_points);
    let now_inv = drive_until_settled(&mut eng_inv, init_inv.max(500_000_000));
    assert!(matches!(eng_inv.live_edit_status(), LiveEditStatus::Ready { .. }));
    assert_eq!(
        eng_inv.settle_last_stroke(LiveBrushEdit::replace(stamp_b)),
        LiveEditSubmitResult::Accepted
    );
    let _ = drive_until_settled(&mut eng_inv, now_inv);
    assert_tiles_eq(&settled_tiles(&eng_inv, mask_target), &ref_inv_b, "Mask-InvertedStamp settle B parity");

    let (mut producer_non_dry, mut engine_non_dry) = make_engine(base_doc);
    let init_nd = drive_until_settled(&mut engine_non_dry, 50_000_000);
    let smudge = layer_core::default_brush(DefaultBrushPreset::Smudge);
    set_brush_with_contact(&mut engine_non_dry, smudge, 95);
    push_captured_stroke(&mut producer_non_dry, &mut engine_non_dry, 160, &stroke_points);
    drive_until_settled(&mut engine_non_dry, init_nd.max(500_000_000));
    assert_eq!(
        engine_non_dry.live_edit_status(),
        LiveEditStatus::NoStroke,
        "non-dry brush on layer mask must stay excluded"
    );
}

fn drawn_pixels(engine: &mut CanvasEngine<WgpuRasterizer>, now: &mut u64) -> Vec<[f32; 4]> {
    engine.render_frame_at(*now).unwrap();
    *now += 16_000_000;
    crate::test_support::canonical_pixels(engine.backend_mut())
}

#[test]
fn live_edit_keeps_the_preview_on_screen_until_its_replacement_is_drawn() {
    let stroke_points = [[180.0, 220.0], [270.0, 250.0], [350.0, 230.0]];
    let stamp = |diameter| dry_brush(diameter, 0.8, 0.9);
    let contact = |diameter| {
        let mut brush = BrushSnapshot { diameter, ..default_brush(DefaultBrushPreset::GPen) };
        brush.stabilization.strength = 0.0;
        brush.taper.mode = layer_core::TaperMode::Off;
        brush
    };
    let (paint_doc, _) = base_document_with_underpaint(SampleDepth::U8);
    let mut mask_doc = paint_doc.clone();
    let mut mask = layer_core::CoverageSnapshot::reveal_all(mask_doc.artwork.coverage.next_handle(), EXTENT, [0; 2]);
    mask.source.default_coverage = 0.0;
    crate::layer_tests::placement::set_mask(&mut mask_doc, mask);
    mask_doc.working.target =
        Some(SourceTarget::Coverage(crate::layer_tests::placement::mask_snapshot(&mask_doc).target));

    type Brush<'a> = &'a dyn Fn(f32) -> BrushSnapshot;
    let cases: [(&str, &Document, Brush<'_>, [f32; 3]); 5] = [
        ("stamp", &paint_doc, &stamp, [18.0, 24.0, 44.0]),
        ("wide stamp", &paint_doc, &stamp, [60.0, 120.0, 300.0]),
        ("contact", &paint_doc, &contact, [18.0, 24.0, 44.0]),
        ("mask stamp", &mask_doc, &stamp, [18.0, 24.0, 44.0]),
        ("mask contact", &mask_doc, &contact, [18.0, 24.0, 44.0]),
    ];
    for (name, doc, brush, [drawn, first, last]) in cases {
        let (mut producer, mut engine) = make_engine(doc.clone());
        let mut now = drive_until_settled(&mut engine, 100_000_000);
        set_brush_with_contact(&mut engine, brush(drawn), 42);
        push_captured_stroke(&mut producer, &mut engine, 200, &stroke_points);
        now = drive_until_settled(&mut engine, now.max(1_000_000_000));
        let original = crate::test_support::canonical_pixels(engine.backend_mut());
        let mut shown = original.clone();
        for diameter in [first, last] {
            engine.preview_last_stroke(1, LiveBrushEdit::replace(brush(diameter)));
            let job = engine.take_live_edit_dab_job().unwrap();
            for _ in 0..2 {
                assert!(drawn_pixels(&mut engine, &mut now) == shown, "{name}: the drag keeps what it shows until {diameter} is ready");
            }
            let id = job.id;
            engine.complete_live_edit_dab_job(id, job.run());
            while engine.live_edit_work_pending() {
                drawn_pixels(&mut engine, &mut now);
            }
            let preview = drawn_pixels(&mut engine, &mut now);
            assert!(preview != shown, "{name}: {diameter} is previewed");
            shown = preview;
        }

        engine.settle_last_stroke(LiveBrushEdit::replace(brush(last)));
        let job = engine.take_live_edit_dab_job().unwrap();
        for _ in 0..3 {
            assert!(drawn_pixels(&mut engine, &mut now) == shown, "{name}: the lifted preview stays until the stroke settles");
        }
        let id = job.id;
        engine.complete_live_edit_dab_job(id, job.run());
        let renderer = engine.backend_mut();
        renderer.background_refinement = false;
        let ready = std::mem::take(&mut renderer.background_ready);
        assert!(drawn_pixels(&mut engine, &mut now) == shown, "{name}: the preview stays while the graphics card is busy");
        engine.backend_mut().background_ready = ready;
        let mut settled = drawn_pixels(&mut engine, &mut now);
        while settled == shown && engine.live_edit_settle_pending() {
            settled = drawn_pixels(&mut engine, &mut now);
        }
        assert!(settled != original, "{name}: the settled stroke replaces the preview");
        while engine.live_edit_settle_pending() {
            assert!(drawn_pixels(&mut engine, &mut now) == settled, "{name}: the settled stroke stays");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(drawn_pixels(&mut engine, &mut now) == settled, "{name}: the accepted stroke stays");

        engine.preview_last_stroke(2, LiveBrushEdit::replace(brush(first)));
        pump_live_dabs(&mut engine);
        while engine.live_edit_work_pending() {
            drawn_pixels(&mut engine, &mut now);
        }
        assert!(drawn_pixels(&mut engine, &mut now) != settled, "{name}: the next drag previews");
        now = drive_until_settled(&mut engine, now);
        engine.cancel_live_edit_preview(Some(2));
        assert_eq!(engine.frame_demand(), layer_render::FrameDemand::Work, "{name}: cancelling asks for the frame that restores the stroke");
        drawn_pixels(&mut engine, &mut now);
        assert!(crate::test_support::max_error(&drawn_pixels(&mut engine, &mut now), &settled) <= 1e-6, "{name}: cancelling restores the accepted stroke");
    }
}

#[test]
fn mask_stamp_stroke_finishes_in_steps_and_matches_inline_through_undo_and_second_stroke() {
    let first_points = [[180.0, 200.0], [270.0, 215.0], [320.0, 220.0]];
    let second_points = [[320.0, 220.0], [370.0, 240.0], [420.0, 260.0]];
    let (mut base_doc, _) = base_document_with_underpaint(SampleDepth::U8);
    let mut mask = layer_core::CoverageSnapshot::reveal_all(
        base_doc.artwork.coverage.next_handle(),
        EXTENT,
        [0; 2],
    );
    mask.source.default_coverage = 0.0;
    crate::layer_tests::placement::set_mask(&mut base_doc, mask);
    let mask_target = SourceTarget::Coverage(crate::layer_tests::placement::mask_snapshot(&base_doc).target);
    base_doc.working.target = Some(mask_target);

    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    (brush.diameter, brush.stabilization.strength, brush.taper.mode) = (48.0, 0.0, layer_core::TaperMode::Off);
    let (mut producer, mut engine) = make_engine(base_doc);
    let mut now = drive_until_settled(&mut engine, 100_000_000);
    engine.set_brush(brush).unwrap();
    let before = crate::test_support::canonical_pixels(engine.backend_mut());

    let finish = |engine: &mut CanvasEngine<WgpuRasterizer>, mut frames: Option<&mut Vec<Vec<[f32; 4]>>>| {
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        while engine.backend().settling.is_some() || engine.raster_backing_pending() {
            assert!(std::time::Instant::now() < deadline, "mask stamp stroke did not settle");
            engine.backend_mut().poll_pending(view(EXTENT)).unwrap();
            engine.backend_mut().wait_idle().unwrap();
            let _ = engine.poll_stamp_publication().unwrap();
            engine.poll_completed_stroke();
            if let Some(out) = frames.as_deref_mut() {
                out.push(crate::test_support::canonical_pixels(engine.backend_mut()));
            }
        }
    };

    let paint = |producer: &mut InputProducer<PenEvent>, engine: &mut CanvasEngine<WgpuRasterizer>, now: &mut u64, seq: u64, points: &[[f32; 2]], expect_steps: bool| {
        if !expect_steps {
            engine.backend_mut().frame_pace.pin_finish_cost(crate::frame_pace::FinishKind::StampMerge, 0.001);
            engine.backend_mut().frame_pace.pin_finish_cost(crate::frame_pace::FinishKind::NativeCapture, 0.001);
        }
        push_stroke(producer, seq, points);
        *now = (*now).max((seq + points.len() as u64) * 10_000_000 + 16_000_000);
        let before_sub = engine.backend().metrics().submissions;
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        while engine.backend().metrics().submissions == before_sub || engine.has_active_stroke() {
            assert!(std::time::Instant::now() < deadline, "mask stamp stroke did not submit");
            if !expect_steps {
                engine.backend_mut().wait_idle().unwrap();
            }
            engine.render_frame_at(*now).unwrap();
            *now += 16_000_000;
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(engine.backend().settling.is_some(), expect_steps, "mask settling={expect_steps}");
        let mut frames = vec![crate::test_support::canonical_pixels(engine.backend_mut())];
        finish(engine, Some(&mut frames));
        (frames, settled_tiles(engine, mask_target))
    };

    let (stepped_frames, stepped_tiles) = paint(&mut producer, &mut engine, &mut now, 100, &first_points, true);
    let stepped_pixels = stepped_frames.last().unwrap().clone();
    assert!(stepped_pixels != before, "first stepped mask stroke must change picture");
    assert!(!stepped_tiles.is_empty(), "first stepped mask stroke must write mask tiles");
    assert!(stepped_frames.len() >= 2, "unknown-cost mask stamp stroke must settle in steps");
    for (idx, frame) in stepped_frames.iter().enumerate() {
        let err = crate::test_support::max_error(frame, &stepped_pixels);
        assert!(err <= 0.004, "mask step {idx} max linear diff {err:.6} > 0.004");
    }

    assert!(engine.undo().unwrap());
    now = drive_until_settled(&mut engine, now);
    assert!(crate::test_support::canonical_pixels(engine.backend_mut()) == before, "undo must restore picture");
    assert!(settled_tiles(&engine, mask_target).is_empty(), "undo must clear mask tiles");

    let (inline_frames, inline_tiles) = paint(&mut producer, &mut engine, &mut now, 200, &first_points, false);
    let inline_pixels = inline_frames.last().unwrap().clone();
    assert_tiles_eq(&stepped_tiles, &inline_tiles, "mask stepped vs inline tiles");
    assert!(stepped_pixels == inline_pixels, "mask stepped vs inline pixels");

    let (second_frames, second_tiles) = paint(&mut producer, &mut engine, &mut now, 300, &second_points, false);
    let second_pixels = second_frames.last().unwrap().clone();
    assert!(second_pixels != inline_pixels, "second mask stroke must change picture");
    assert!(second_tiles != inline_tiles, "second mask stroke must update mask tiles");

    let mut fresh = WgpuRasterizer::new_native_headless(engine.document().composition().color).unwrap();
    crate::test_support::submit_settled(
        &mut fresh,
        layer_render::FramePacket {
            composite_all: true,
            view: view(EXTENT),
            blend_space: engine.document().composition().blend,
            ..crate::test_support::packet(engine.document().scene(), EXTENT)
        },
    );
    assert!(
        crate::test_support::canonical_pixels(&mut fresh) == second_pixels,
        "second mask stroke must match a fresh renderer"
    );

    assert!(engine.undo().unwrap());
    drive_until_settled(&mut engine, now);
    assert!(crate::test_support::canonical_pixels(engine.backend_mut()) == inline_pixels, "undo second mask stroke must restore first");
    assert_tiles_eq(&settled_tiles(&engine, mask_target), &inline_tiles, "undo second mask stroke tiles");
}

fn display_bytes(
    engine: &CanvasEngine<WgpuRasterizer>,
    presenter: &mut crate::ViewportPresenter,
    extent: [u32; 2],
) -> Vec<u8> {
    pollster::block_on(presenter.readback_rgba8(engine.backend(), view(extent), [1.0; 4]))
        .unwrap()
        .bytes
        .to_vec()
}

fn assert_display_eq(actual: &[u8], expected: &[u8], label: &str) {
    assert_eq!(actual.len(), expected.len(), "{label}: display byte len differs");
    if let Some(diff) = actual.iter().zip(expected).position(|(a, b)| a.abs_diff(*b) > 1) {
        let px = diff / 4;
        panic!(
            "{label}: display differs at pixel {px} channel {} (got {} expected {})",
            diff % 4,
            actual[diff],
            expected[diff]
        );
    }
}

fn multi_color_ground(extent: [u32; 2]) -> (Document, SourceTarget) {
    let mut doc = Document::new(
        layer_core::authored::PortableId::random(),
        extent[0],
        extent[1],
        DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
    );
    doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().color =
        DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let target = doc.working.target.unwrap();
    let renderer = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let (mut producer, consumer) = input_queue(256);
    let mut engine = CanvasEngine::new(renderer, doc, consumer, view(extent), ViewTransform::IDENTITY).unwrap();
    let mut now = drive_until_settled(&mut engine, 50_000_000);
    for (seq, color, y) in [
        (1u64, [0.9, 0.78, 0.05, 1.0], extent[1] as f32 * 0.42),
        (20u64, [0.06, 0.35, 0.85, 1.0], extent[1] as f32 * 0.58),
    ] {
        let mut stripe = dry_brush(140.0, 0.9, 1.0);
        stripe.color_rgba_linear = color;
        set_brush_with_contact(&mut engine, stripe, 10 + seq as u32);
        push_stroke(
            &mut producer,
            seq,
            &[[60.0, y], [extent[0] as f32 * 0.5, y], [extent[0] as f32 - 60.0, y]],
        );
        now = drive_until_settled(&mut engine, now.max(200_000_000));
    }
    (engine.document().clone(), target)
}

#[test]
fn live_edit_wet_and_smudge_stamp_preview_matches_settle_and_fresh_stroke() {
    let (base_doc, target) = multi_color_ground(EXTENT);
    let points = [[110.0, 220.0], [260.0, 265.0], [420.0, 240.0], [610.0, 275.0]];

    let mut oil_a = default_brush(DefaultBrushPreset::HogFlat);
    oil_a.diameter = 72.0;
    oil_a.flow = 0.75;
    oil_a.stabilization.strength = 0.0;
    oil_a.color_rgba_linear = [0.85, 0.14, 0.08, 1.0];

    let mut oil_b = oil_a.clone();
    oil_b.diameter = 128.0;
    oil_b.flow = 0.45;
    oil_b.wet_mix.pull = 0.55;

    let mut oil_recolored = oil_b.clone();
    oil_recolored.color_rgba_linear = [0.05, 0.9, 0.1, 1.0];

    let mut smear_a = default_brush(DefaultBrushPreset::TexturedSmear);
    smear_a.diameter = 84.0;
    smear_a.flow = 0.5;
    smear_a.wet_mix.pull = 0.25;
    smear_a.stabilization.strength = 0.0;

    let mut smear_b = smear_a.clone();
    smear_b.diameter = 136.0;
    smear_b.flow = 0.85;
    smear_b.wet_mix.pull = 0.65;

    for (name, brush_a, brush_b, brush_recolored, preset_id) in [
        ("Oil Paint", oil_a, oil_b, oil_recolored, DefaultBrushPreset::HogFlat as u32),
        ("Textured Blender", smear_a, smear_b.clone(), smear_b, DefaultBrushPreset::TexturedSmear as u32),
    ] {
        let ref_a = reference_tiles(&base_doc, target, brush_a.clone(), &points, 100, None);
        let ref_b = reference_tiles(&base_doc, target, brush_b.clone(), &points, 100, None);
        assert!(ref_a != ref_b, "{name}: edited settings must visibly change settled tiles");

        let (mut producer, mut engine) = make_engine(base_doc.clone());
        let mut now = drive_until_settled(&mut engine, 50_000_000);
        let before_tiles = settled_tiles(&engine, target);
        let mut presenter = crate::ViewportPresenter::for_surface(
            engine.backend(),
            wgpu::TextureFormat::Rgba8UnormSrgb,
            crate::SdrSurfaceColor::Srgb,
        )
        .unwrap();

        set_brush_with_contact(&mut engine, brush_a.clone(), preset_id);
        push_captured_stroke(&mut producer, &mut engine, 100, &points);
        now = drive_until_settled(&mut engine, now.max(1_000_000_000));
        assert!(
            matches!(engine.live_edit_status(), LiveEditStatus::Ready { .. }),
            "{name}: must be Ready after stroke, got {:?}",
            engine.live_edit_status()
        );
        assert_tiles_eq(&settled_tiles(&engine, target), &ref_a, &format!("{name} original"));
        let orig_display = display_bytes(&engine, &mut presenter, EXTENT);

        assert_eq!(
            engine.preview_last_stroke(1, LiveBrushEdit::replace(brush_recolored.clone())),
            LiveEditSubmitResult::Accepted
        );
        pump_live_dabs(&mut engine);
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        while engine.live_edit_work_pending() || engine.backend().has_pending_submission() {
            assert!(std::time::Instant::now() < deadline, "{name}: preview did not finish");
            render_live_frame(&mut engine, now);
            engine.backend_mut().wait_idle().unwrap();
            now += 16_000_000;
        }
        render_live_frame(&mut engine, now);
        engine.backend_mut().wait_idle().unwrap();
        now += 16_000_000;
        assert!(
            matches!(engine.live_edit_status(), LiveEditStatus::Ready { .. }),
            "{name}: preview must stay Ready (not FallbackOnRelease), got {:?}",
            engine.live_edit_status()
        );
        let preview_display = display_bytes(&engine, &mut presenter, EXTENT);
        assert_ne!(preview_display, orig_display, "{name}: preview must visually differ from original");

        engine.cancel_live_edit_preview(Some(1));
        now = drive_until_settled(&mut engine, now);
        let cancelled_display = display_bytes(&engine, &mut presenter, EXTENT);
        assert_display_eq(&cancelled_display, &orig_display, &format!("{name} cancel restore"));

        assert_eq!(
            engine.settle_last_stroke(LiveBrushEdit::replace(brush_recolored)),
            LiveEditSubmitResult::Accepted
        );
        now = drive_until_settled(&mut engine, now);
        assert_tiles_eq(&settled_tiles(&engine, target), &ref_b, &format!("{name} settled parity & color kept"));
        let settled_display = display_bytes(&engine, &mut presenter, EXTENT);
        assert_display_eq(&preview_display, &settled_display, &format!("{name} preview equals settled display"));

        assert!(engine.undo().unwrap());
        now = drive_until_settled(&mut engine, now);
        assert_tiles_eq(&settled_tiles(&engine, target), &before_tiles, &format!("{name} undo"));
        assert_eq!(engine.live_edit_status(), LiveEditStatus::NoStroke);

        assert!(engine.redo().unwrap());
        let _ = drive_until_settled(&mut engine, now);
        assert_tiles_eq(&settled_tiles(&engine, target), &ref_b, &format!("{name} redo"));
    }

    let (mut producer, mut engine) = make_engine(base_doc);
    let mut now = drive_until_settled(&mut engine, 50_000_000);
    let mut oil_mask = default_brush(DefaultBrushPreset::HogFlat);
    oil_mask.diameter = 64.0;
    oil_mask.stabilization.strength = 0.0;
    set_brush_with_contact(&mut engine, oil_mask, DefaultBrushPreset::HogFlat as u32);
    push_captured_stroke(&mut producer, &mut engine, 200, &points);
    now = drive_until_settled(&mut engine, now.max(1_000_000_000));
    assert!(matches!(engine.live_edit_status(), LiveEditStatus::Ready { .. }));
    engine.invalidate_live_edit_generation(2);
    render_live_frame(&mut engine, now);
    assert_eq!(engine.live_edit_status(), LiveEditStatus::NoStroke);
}

#[test]
fn live_edit_long_wet_stroke_splits_preview_and_settle_within_pair_budget_and_logs_cost() {
    let extent = [2304u32, 512];
    let (base_doc, target) = multi_color_ground(extent);
    let points: Vec<[f32; 2]> = (0..=40)
        .map(|i| {
            let t = i as f32 / 40.0;
            [150.0 + 2000.0 * t, 256.0 + 24.0 * (t * std::f32::consts::TAU).sin()]
        })
        .collect();

    let mut oil_a = default_brush(DefaultBrushPreset::HogFlat);
    oil_a.diameter = 110.0;
    oil_a.stabilization.strength = 0.0;
    oil_a.color_rgba_linear = [0.78, 0.12, 0.06, 1.0];

    let mut oil_b = oil_a.clone();
    oil_b.diameter = 140.0;
    oil_b.flow = 0.6;

    let make_long_engine = |doc: Document| {
        let color = doc.composition().color;
        let renderer = WgpuRasterizer::new_native_headless(color).unwrap();
        let (producer, consumer) = input_queue(256);
        let engine = CanvasEngine::new(renderer, doc, consumer, view(extent), ViewTransform::IDENTITY).unwrap();
        (producer, engine)
    };

    let ref_b = {
        let (mut p, mut e) = make_long_engine(base_doc.clone());
        let now = drive_until_settled(&mut e, 50_000_000);
        set_brush_with_contact(&mut e, oil_b.clone(), DefaultBrushPreset::HogFlat as u32);
        push_stroke(&mut p, 100, &points);
        drive_until_settled(&mut e, now.max(1_000_000_000));
        settled_tiles(&e, target)
    };

    let (mut producer, mut engine) = make_long_engine(base_doc);
    engine.backend_mut().set_telemetry_enabled(true);
    let mut now = drive_until_settled(&mut engine, 50_000_000);
    let mut presenter = crate::ViewportPresenter::for_surface(
        engine.backend(),
        wgpu::TextureFormat::Rgba8UnormSrgb,
        crate::SdrSurfaceColor::Srgb,
    )
    .unwrap();

    set_brush_with_contact(&mut engine, oil_a.clone(), DefaultBrushPreset::HogFlat as u32);
    push_captured_stroke(&mut producer, &mut engine, 100, &points);
    now = drive_until_settled(&mut engine, now.max(1_000_000_000));
    assert!(matches!(engine.live_edit_status(), LiveEditStatus::Ready { .. }));
    let orig_display = display_bytes(&engine, &mut presenter, extent);

    let sum_new_gpu = |engine: &CanvasEngine<WgpuRasterizer>, before_count: u64| -> (f64, f32, usize) {
        let t = engine.backend().telemetry();
        let added = t.gpu.count.saturating_sub(before_count) as usize;
        let samples = t.gpu.ordered();
        let slice = &samples[samples.len().saturating_sub(added)..];
        let sum: f64 = slice.iter().map(|&v| f64::from(v)).sum();
        let max = slice.iter().copied().fold(0.0f32, f32::max);
        (sum, max, slice.len())
    };

    let mut oil_stock_edit = oil_a.clone();
    oil_stock_edit.flow = 0.6;
    crate::test_support::take_stamp_submission_pairs();
    assert_eq!(
        engine.preview_last_stroke(10, LiveBrushEdit::replace(oil_stock_edit.clone())),
        LiveEditSubmitResult::Accepted
    );
    pump_live_dabs(&mut engine);
    let subs_before_110 = engine.backend().metrics.submissions;
    let gpu_before_110 = engine.backend().telemetry().gpu.count;
    let start_110 = std::time::Instant::now();
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while engine.live_edit_work_pending() || engine.backend().has_pending_submission() {
        assert!(std::time::Instant::now() < deadline, "110px Oil Paint preview did not finish");
        engine.render_frame_at(now).unwrap();
        engine.backend_mut().wait_idle().unwrap();
        now += 16_000_000;
    }
    let wall_110_ms = start_110.elapsed().as_secs_f64() * 1000.0;
    let subs_110 = engine.backend().metrics.submissions - subs_before_110;
    let (gpu_110_ms, max_gpu_110_ms, samples_110) = sum_new_gpu(&engine, gpu_before_110);
    let pairs_110 = crate::test_support::take_stamp_submission_pairs();
    assert!(!pairs_110.is_empty());
    for &p in &pairs_110 {
        assert!(p <= layer_render::LIVE_EDIT_PREVIEW_PAIRS, "110px preview submission pairs {p}");
    }
    eprintln!(
        "EDIT-LAST-STAMP 2000px Oil Paint 110px stock-size redraw cost: preview gpu={gpu_110_ms:.2} ms (max {max_gpu_110_ms:.2} ms/sub, {samples_110} samples) wall={wall_110_ms:.2} ms ({subs_110} submissions, max_pairs={})",
        pairs_110.iter().copied().max().unwrap_or(0)
    );
    engine.cancel_live_edit_preview(Some(10));
    now = drive_until_settled(&mut engine, now);

    crate::test_support::take_stamp_submission_pairs();
    assert_eq!(
        engine.preview_last_stroke(1, LiveBrushEdit::replace(oil_b.clone())),
        LiveEditSubmitResult::Accepted
    );
    pump_live_dabs(&mut engine);
    let subs_before_preview = engine.backend().metrics.submissions;
    let gpu_before_preview = engine.backend().telemetry().gpu.count;
    let preview_start = std::time::Instant::now();
    let mut mid_checked = false;
    let mut readback_time = Duration::ZERO;
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while engine.live_edit_work_pending() || engine.backend().has_pending_submission() {
        assert!(std::time::Instant::now() < deadline, "long wet preview did not finish");
        engine.render_frame_at(now).unwrap();
        engine.backend_mut().wait_idle().unwrap();
        now += 16_000_000;
        if !mid_checked && engine.live_edit_work_pending() {
            let rb_start = std::time::Instant::now();
            let mid_display = display_bytes(&engine, &mut presenter, extent);
            readback_time += rb_start.elapsed();
            assert_display_eq(&mid_display, &orig_display, "previous display stays intact during split wet preview");
            mid_checked = true;
        }
    }
    let preview_ms = preview_start.elapsed().saturating_sub(readback_time).as_secs_f64() * 1000.0;
    let preview_submissions = engine.backend().metrics.submissions - subs_before_preview;
    let (preview_gpu_ms, preview_max_gpu_ms, preview_gpu_samples) = sum_new_gpu(&engine, gpu_before_preview);
    let preview_pairs = crate::test_support::take_stamp_submission_pairs();
    assert!(!preview_pairs.is_empty());
    for &p in &preview_pairs {
        assert!(p <= layer_render::LIVE_EDIT_PREVIEW_PAIRS, "140px preview submission pairs {p}");
    }
    assert!(
        matches!(engine.live_edit_status(), LiveEditStatus::Ready { .. }),
        "2000 px 140px Oil Paint preview must split instead of refusing: {:?}",
        engine.live_edit_status()
    );
    assert!(preview_submissions > 1, "expected multi-submission split wet preview, got {preview_submissions}");
    assert!(mid_checked, "must observe intermediate split frame holding previous display");
    let preview_display = display_bytes(&engine, &mut presenter, extent);
    assert_ne!(preview_display, orig_display);

    let subs_before_settle = engine.backend().metrics.submissions;
    let gpu_before_settle = engine.backend().telemetry().gpu.count;
    let settle_start = std::time::Instant::now();
    assert_eq!(
        engine.settle_last_stroke(LiveBrushEdit::replace(oil_b)),
        LiveEditSubmitResult::Accepted
    );
    now = drive_until_settled(&mut engine, now);
    let settle_ms = settle_start.elapsed().as_secs_f64() * 1000.0;
    let settle_submissions = engine.backend().metrics.submissions - subs_before_settle;
    let (settle_gpu_ms, settle_max_gpu_ms, settle_gpu_samples) = sum_new_gpu(&engine, gpu_before_settle);
    let settle_pairs = crate::test_support::take_stamp_submission_pairs();
    assert!(!settle_pairs.is_empty());
    for &p in &settle_pairs {
        assert!(p <= layer_render::MAX_STAMP_PAIRS_PER_SUBMISSION, "140px settle submission pairs {p}");
    }
    eprintln!(
        "EDIT-LAST-STAMP 2000px Oil Paint 140px (flow 0.6) redraw cost: preview gpu={preview_gpu_ms:.2} ms (max {preview_max_gpu_ms:.2} ms/sub, {preview_gpu_samples} samples) wall={preview_ms:.2} ms ({preview_submissions} submissions), settle gpu={settle_gpu_ms:.2} ms (max {settle_max_gpu_ms:.2} ms/sub, {settle_gpu_samples} samples) wall={settle_ms:.2} ms ({settle_submissions} submissions)"
    );
    assert_tiles_eq(&settled_tiles(&engine, target), &ref_b, "long 2000px Oil Paint settle parity");
    let settled_display = display_bytes(&engine, &mut presenter, extent);
    assert_display_eq(&preview_display, &settled_display, "long 2000px Oil Paint preview equals settled display");

    let mut oil_giant = oil_a;
    oil_giant.diameter = 1024.0;
    assert_eq!(
        engine.preview_last_stroke(2, LiveBrushEdit::replace(oil_giant.clone())),
        LiveEditSubmitResult::Accepted
    );
    pump_live_dabs(&mut engine);
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while engine.live_edit_work_pending() || engine.backend().has_pending_submission() {
        assert!(std::time::Instant::now() < deadline);
        render_live_frame(&mut engine, now);
        engine.backend_mut().wait_idle().unwrap();
        now += 16_000_000;
    }
    render_live_frame(&mut engine, now);
    assert!(
        matches!(engine.live_edit_status(), LiveEditStatus::FallbackOnRelease { .. }),
        "preview exceeding preview_max_slots must fall back on release: {:?}",
        engine.live_edit_status()
    );
    let fallback_display = display_bytes(&engine, &mut presenter, extent);
    assert_display_eq(&fallback_display, &settled_display, "fallback keeps last settled display");
    engine.cancel_live_edit_preview(Some(2));
    let _ = drive_until_settled(&mut engine, now);
}

#[test]
fn live_edit_wet_512_slider_burst_newest_value_wins_and_mask_plus_two_color_match() {
    let extent = [1280u32, 768];
    let (base_doc, target) = multi_color_ground(extent);
    let points: Vec<[f32; 2]> = (0..=20)
        .map(|i| {
            let t = i as f32 / 20.0;
            [300.0 + 680.0 * t, 384.0 + 18.0 * (t * std::f32::consts::TAU).sin()]
        })
        .collect();

    let make_brush = |diameter: f32, flow: f32| {
        let mut brush = default_brush(DefaultBrushPreset::HogFlat);
        brush.diameter = diameter;
        brush.flow = flow;
        brush.stabilization.strength = 0.0;
        brush.color_rgba_linear = [0.82, 0.14, 0.07, 1.0];
        brush
    };
    let oil_start = make_brush(280.0, 0.8);
    let oil_first = make_brush(360.0, 0.7);
    let oil_final = make_brush(512.0, 0.55);

    let make_big_engine = |doc: Document| {
        let color = doc.composition().color;
        let renderer = WgpuRasterizer::new_native_headless(color).unwrap();
        let (producer, consumer) = input_queue(256);
        let engine = CanvasEngine::new(renderer, doc, consumer, view(extent), ViewTransform::IDENTITY).unwrap();
        (producer, engine)
    };

    let ref_final = {
        let (mut p, mut e) = make_big_engine(base_doc.clone());
        let now = drive_until_settled(&mut e, 50_000_000);
        set_brush_with_contact(&mut e, oil_final.clone(), DefaultBrushPreset::HogFlat as u32);
        push_stroke(&mut p, 100, &points);
        drive_until_settled(&mut e, now.max(1_000_000_000));
        settled_tiles(&e, target)
    };

    let (mut producer, mut engine) = make_big_engine(base_doc.clone());
    let mut now = drive_until_settled(&mut engine, 50_000_000);
    let mut presenter = crate::ViewportPresenter::for_surface(
        engine.backend(),
        wgpu::TextureFormat::Rgba8UnormSrgb,
        crate::SdrSurfaceColor::Srgb,
    )
    .unwrap();

    set_brush_with_contact(&mut engine, oil_start, DefaultBrushPreset::HogFlat as u32);
    push_captured_stroke(&mut producer, &mut engine, 100, &points);
    now = drive_until_settled(&mut engine, now.max(1_000_000_000));
    assert!(matches!(engine.live_edit_status(), LiveEditStatus::Ready { .. }));
    let orig_display = display_bytes(&engine, &mut presenter, extent);

    crate::test_support::take_stamp_submission_pairs();
    assert_eq!(engine.preview_last_stroke(1, LiveBrushEdit::replace(oil_first)), LiveEditSubmitResult::Accepted);
    pump_live_dabs(&mut engine);
    engine.render_frame_at(now).unwrap();
    engine.backend_mut().wait_idle().unwrap();
    now += 16_000_000;
    assert!(engine.live_edit_work_pending());
    let mid_display = display_bytes(&engine, &mut presenter, extent);
    assert_display_eq(&mid_display, &orig_display, "intermediate chunk keeps last complete display");

    for &(d, flow) in &[(420.0f32, 0.7f32), (470.0, 0.7), (512.0, 0.55)] {
        assert_eq!(
            engine.preview_last_stroke(1, LiveBrushEdit::replace(make_brush(d, flow))),
            LiveEditSubmitResult::Accepted
        );
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while engine.live_edit_work_pending() || engine.backend().has_pending_submission() {
        assert!(std::time::Instant::now() < deadline, "512px preview burst did not catch up");
        render_live_frame(&mut engine, now);
        engine.backend_mut().wait_idle().unwrap();
        now += 16_000_000;
    }
    render_live_frame(&mut engine, now);
    engine.backend_mut().wait_idle().unwrap();
    now += 16_000_000;
    let burst_pairs = crate::test_support::take_stamp_submission_pairs();
    assert!(!burst_pairs.is_empty());
    for &p in &burst_pairs {
        assert!(p <= layer_render::LIVE_EDIT_PREVIEW_PAIRS, "512px preview burst GPU pairs {p}");
    }
    let preview_display = display_bytes(&engine, &mut presenter, extent);
    assert_ne!(preview_display, orig_display);

    crate::test_support::take_stamp_submission_pairs();
    assert_eq!(engine.settle_last_stroke(LiveBrushEdit::replace(oil_final)), LiveEditSubmitResult::Accepted);
    now = drive_until_settled(&mut engine, now);
    let settle_pairs = crate::test_support::take_stamp_submission_pairs();
    assert!(!settle_pairs.is_empty());
    for &p in &settle_pairs {
        assert!(p <= layer_render::MAX_STAMP_PAIRS_PER_SUBMISSION, "512px settle GPU pairs {p}");
    }
    assert_tiles_eq(&settled_tiles(&engine, target), &ref_final, "512px Oil Paint burst settled parity");
    let settled_display = display_bytes(&engine, &mut presenter, extent);
    assert_display_eq(&preview_display, &settled_display, "512px Oil Paint preview equals settled display");

    let (small_doc, small_target) = multi_color_ground(EXTENT);
    let small_points = [[120.0, 220.0], [320.0, 260.0], [540.0, 240.0]];

    let mut mask_doc = small_doc.clone();
    let mut mask = layer_core::CoverageSnapshot::reveal_all(
        mask_doc.artwork.coverage.next_handle(),
        EXTENT,
        [0; 2],
    );
    mask.source.default_coverage = 0.0;
    crate::layer_tests::placement::set_mask(&mut mask_doc, mask);
    let mask_target = SourceTarget::Coverage(crate::layer_tests::placement::mask_snapshot(&mask_doc).target);
    mask_doc.working.target = Some(mask_target);
    let mut wet_mask_a = default_brush(DefaultBrushPreset::HogFlat);
    wet_mask_a.diameter = 56.0;
    wet_mask_a.stabilization.strength = 0.0;
    let mut wet_mask_b = wet_mask_a.clone();
    wet_mask_b.diameter = 96.0;
    wet_mask_b.flow = 0.5;
    let ref_mask_b = reference_tiles(&mask_doc, mask_target, wet_mask_b.clone(), &small_points, 120, None);
    let (mut mp, mut me) = make_engine(mask_doc);
    let mut mnow = drive_until_settled(&mut me, 50_000_000);
    let mut mpres = crate::ViewportPresenter::for_surface(
        me.backend(), wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb,
    ).unwrap();
    set_brush_with_contact(&mut me, wet_mask_a, DefaultBrushPreset::HogFlat as u32);
    push_captured_stroke(&mut mp, &mut me, 120, &small_points);
    mnow = drive_until_settled(&mut me, mnow.max(1_000_000_000));
    assert!(matches!(me.live_edit_status(), LiveEditStatus::Ready { .. }));
    crate::test_support::take_stamp_submission_pairs();
    assert_eq!(me.preview_last_stroke(1, LiveBrushEdit::replace(wet_mask_b.clone())), LiveEditSubmitResult::Accepted);
    pump_live_dabs(&mut me);
    mnow = drive_until_settled(&mut me, mnow);
    for &p in &crate::test_support::take_stamp_submission_pairs() {
        assert!(p <= layer_render::LIVE_EDIT_PREVIEW_PAIRS, "mask preview GPU pairs {p}");
    }
    let mask_preview_display = display_bytes(&me, &mut mpres, EXTENT);
    assert_eq!(me.settle_last_stroke(LiveBrushEdit::replace(wet_mask_b)), LiveEditSubmitResult::Accepted);
    let _ = drive_until_settled(&mut me, mnow);
    for &p in &crate::test_support::take_stamp_submission_pairs() {
        assert!(p <= layer_render::MAX_STAMP_PAIRS_PER_SUBMISSION, "mask settle GPU pairs {p}");
    }
    assert_tiles_eq(&settled_tiles(&me, mask_target), &ref_mask_b, "wet stamp on coverage mask settle parity");
    let mask_settled_display = display_bytes(&me, &mut mpres, EXTENT);
    assert_display_eq(&mask_preview_display, &mask_settled_display, "wet mask preview equals settled display");

    let second_tip_id = AssetId(Arc::from("live-edit-test-second-tip"));
    let second_tip_bytes: Vec<u8> = (0..64 * 64)
        .map(|idx| {
            let (x, y) = ((idx % 64) as f32 - 31.5, (idx / 64) as f32 - 31.5);
            if x * x + y * y <= 24.0 * 24.0 && x >= -8.0 { 255 } else { 0 }
        })
        .collect();
    let second_color = layer_core::TipSecondColor {
        tip: BrushTip::Mask(second_tip_id.clone()),
        strength: 0.75,
    };
    let mut two_a = default_brush(DefaultBrushPreset::AllaPrima);
    two_a.diameter = 68.0;
    two_a.stabilization.strength = 0.0;
    two_a.color_rgba_linear = [0.85, 0.15, 0.1, 1.0];
    two_a.color_dynamics.secondary_color_rgba_linear = [0.05, 0.75, 0.95, 1.0];
    two_a.second_color = Some(second_color);
    let mut two_b = two_a.clone();
    two_b.diameter = 104.0;
    two_b.flow = 0.55;
    let two_b_style = DabStyle::for_brush(&two_b, StrokeTool::Brush);
    assert_ne!(super::wet_variant(false, &two_b_style) & 2, 0, "two-color wet brush must set second-tip variant bit");
    let asset_arg = Some((second_tip_id.clone(), 64, 64, second_tip_bytes.clone()));
    let ref_two_b = reference_tiles(&small_doc, small_target, two_b.clone(), &small_points, 130, asset_arg.clone());
    let mut two_alt = two_b.clone();
    two_alt.color_dynamics.secondary_color_rgba_linear = [0.95, 0.85, 0.05, 1.0];
    let ref_two_alt = reference_tiles(&small_doc, small_target, two_alt, &small_points, 130, asset_arg);
    assert_ne!(ref_two_b, ref_two_alt, "changing only secondary color must alter wet two-color output");

    let (mut tp, mut te) = make_engine(small_doc);
    let mut tnow = drive_until_settled(&mut te, 50_000_000);
    te.backend_mut()
        .prepare_asset(
            &second_tip_id,
            HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes: &second_tip_bytes },
        )
        .unwrap();
    let mut tpres = crate::ViewportPresenter::for_surface(
        te.backend(), wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb,
    ).unwrap();
    set_brush_with_contact(&mut te, two_a, DefaultBrushPreset::AllaPrima as u32);
    push_captured_stroke(&mut tp, &mut te, 130, &small_points);
    tnow = drive_until_settled(&mut te, tnow.max(1_000_000_000));
    assert!(matches!(te.live_edit_status(), LiveEditStatus::Ready { .. }));
    crate::test_support::take_stamp_submission_pairs();
    assert_eq!(te.preview_last_stroke(1, LiveBrushEdit::replace(two_b.clone())), LiveEditSubmitResult::Accepted);
    pump_live_dabs(&mut te);
    tnow = drive_until_settled(&mut te, tnow);
    for &p in &crate::test_support::take_stamp_submission_pairs() {
        assert!(p <= layer_render::LIVE_EDIT_PREVIEW_PAIRS, "two-color preview GPU pairs {p}");
    }
    let two_preview_display = display_bytes(&te, &mut tpres, EXTENT);
    assert_eq!(te.settle_last_stroke(LiveBrushEdit::replace(two_b)), LiveEditSubmitResult::Accepted);
    let _ = drive_until_settled(&mut te, tnow);
    for &p in &crate::test_support::take_stamp_submission_pairs() {
        assert!(p <= layer_render::MAX_STAMP_PAIRS_PER_SUBMISSION, "two-color settle GPU pairs {p}");
    }
    assert_tiles_eq(&settled_tiles(&te, small_target), &ref_two_b, "two-color AllaPrima wet stamp settle parity");
    let two_settled_display = display_bytes(&te, &mut tpres, EXTENT);
    assert_display_eq(&two_preview_display, &two_settled_display, "two-color wet preview equals settled display");
    let _ = now;
}

fn pixel_rgba8(tiles: &BTreeMap<TileKey, Vec<u8>>, x: u32, y: u32) -> [u8; 4] {
    let s = layer_core::raster::TILE_SIZE;
    let key = TileKey { plane: RasterPlane::Color, coordinate: [x / s, y / s] };
    let Some(bytes) = tiles.get(&key) else { return [0; 4]; };
    let off = ((y % s) * s + (x % s)) as usize * 4;
    [bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]
}

#[test]
fn live_edit_rework_oversize_wet_tiny_flow_edge_on_lift_and_512_mask() {
    let extent = [2048u32, 1024];
    let make_doc = || {
        let mut doc = Document::new(
            layer_core::authored::PortableId::random(),
            extent[0],
            extent[1],
            DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
        );
        doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().color =
            DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
        let target = doc.working.target.unwrap();
        (doc, target)
    };
    let make_eng = |doc: Document| {
        let color = doc.composition().color;
        let renderer = WgpuRasterizer::new_native_headless(color).unwrap();
        let (producer, consumer) = input_queue(256);
        let engine = CanvasEngine::new(renderer, doc, consumer, view(extent), ViewTransform::IDENTITY).unwrap();
        (producer, Box::new(engine))
    };
    let common_events = |pressures: &[f32]| -> Vec<PenEvent> {
        let last = pressures.len() - 1;
        pressures
            .iter()
            .enumerate()
            .map(|(i, &pressure)| PenEvent {
                device_id: 1,
                sequence: 100 + i as u64,
                timestamp_ns: (100 + i as u64) * 10_000_000,
                view_revision: 0,
                surface_position: Point { x: 700.0 + i as f32 * 30.0, y: 512.0 },
                pressure,
                tilt_radians: [0.0; 2],
                twist_radians: 0.0,
                distance: 0.0,
                phase: if i == 0 { PenPhase::Down } else if i == last { PenPhase::Up } else { PenPhase::Move },
                tool: ToolKind::Pen,
                flags: SampleFlags::PRIMARY,
            })
            .collect()
    };

    let (blank_doc, target) = make_doc();
    let tiny_pressures: Vec<f32> = (0..=16).map(|i| if i <= 9 { 1.0 } else { 0.1 }).collect();
    let tiny_events = common_events(&tiny_pressures);
    let mut tiny_a = default_brush(DefaultBrushPreset::HogFlat);
    (tiny_a.grain, tiny_a.second_brush) = (None, None);
    tiny_a.shape = BrushShape { follow_direction: 1.0, ..BrushShape::default() };
    tiny_a.path = Default::default();
    tiny_a.tip = BrushTip::AnalyticEllipse;
    tiny_a.hardness = 1.0;
    tiny_a.opacity = 1.0;
    tiny_a.diameter = 180.0;
    tiny_a.flow = 0.5;
    tiny_a.spacing = 0.03;
    tiny_a.stabilization.strength = 0.0;
    tiny_a.rendering.accumulation = BrushAccumulation::Flow;
    tiny_a.wet_mix = layer_core::BrushWetMix { pull: 0.3, ..Default::default() };
    tiny_a.mappings = Arc::from([layer_core::BrushMapping {
        sensor: layer_core::BrushSensor::Pressure,
        target: layer_core::BrushTarget::Flow,
        combine: layer_core::BrushCombine::Multiply,
        input_min: 0.4,
        input_max: 0.6,
        output_scale: 0.99999,
        output_bias: 0.00001,
        curve: layer_core::BrushCurve::LINEAR, rule: None,
    }]);
    let mut tiny_b = tiny_a.clone();
    tiny_b.diameter = 256.0;
    tiny_b.flow = 0.120463364;

    let ref_single = {
        let (mut p, mut e) = make_eng(blank_doc.clone());
        let now = drive_until_settled(&mut e, 50_000_000);
        set_brush_with_contact(&mut e, tiny_b.clone(), 1);
        for &ev in &tiny_events { p.push(ev).unwrap(); }
        drive_until_settled(&mut e, now.max(2_000_000_000));
        settled_tiles(&e, target)
    };
    let ref_multi = {
        let (mut p, mut e) = make_eng(blank_doc.clone());
        let mut now = drive_until_settled(&mut e, 50_000_000);
        set_brush_with_contact(&mut e, tiny_b.clone(), 1);
        for &ev in &tiny_events[..=9] { p.push(ev).unwrap(); }
        now = now.max(1_150_000_000);
        for _ in 0..4 {
            e.render_frame_at(now).unwrap();
            e.backend_mut().wait_idle().unwrap();
            now += 16_000_000;
        }
        for &ev in &tiny_events[10..] { p.push(ev).unwrap(); }
        drive_until_settled(&mut e, now.max(2_000_000_000));
        settled_tiles(&e, target)
    };
    assert_eq!(pixel_rgba8(&ref_single, 591, 512)[3], 81, "one-packet fresh tiny-flow wet must match 03b99d42e8 parent readback (81)");
    assert_eq!(pixel_rgba8(&ref_multi, 591, 512)[3], 82, "paced fresh tiny-flow wet must preserve 03b99d42e8 parent readback (82)");

    {
        let (mut p, mut e) = make_eng(blank_doc.clone());
        let mut now = drive_until_settled(&mut e, 50_000_000);
        let mut pres = crate::ViewportPresenter::for_surface(
            e.backend(), wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb,
        ).unwrap();
        set_brush_with_contact(&mut e, tiny_a, 1);
        for &ev in &tiny_events {
            p.push(ev).unwrap();
            e.capture_queued_contact(ev);
        }
        now = drive_until_settled(&mut e, now.max(2_000_000_000));
        assert_eq!(e.preview_last_stroke(1, LiveBrushEdit::replace(tiny_b.clone())), LiveEditSubmitResult::Accepted);
        pump_live_dabs(&mut e);
        now = drive_until_settled(&mut e, now);
        let preview_disp = display_bytes(&e, &mut pres, extent);
        assert_eq!(e.settle_last_stroke(LiveBrushEdit::replace(tiny_b)), LiveEditSubmitResult::Accepted);
        let _ = drive_until_settled(&mut e, now);
        let settled = settled_tiles(&e, target);
        assert_eq!(pixel_rgba8(&settled, 591, 512), pixel_rgba8(&ref_single, 591, 512));
        assert_tiles_eq(&settled, &ref_single, "tiny-flow U8 wet split settle matches fresh stroke");
        assert_display_eq(&preview_disp, &display_bytes(&e, &mut pres, extent), "tiny-flow wet preview matches settled");
    }

    {
        let mut sub_eps = default_brush(DefaultBrushPreset::HogFlat);
        sub_eps.tip = BrushTip::AnalyticEllipse;
        sub_eps.aspect = 1.0;
        sub_eps.angle_radians = 0.0;
        sub_eps.hardness = 1.0;
        sub_eps.opacity = 1.0;
        (sub_eps.grain, sub_eps.second_brush) = (None, None);
        sub_eps.diameter = 48.0;
        sub_eps.spacing = 0.005;
        sub_eps.flow = 0.0000024;
        sub_eps.stabilization.strength = 0.0;
        sub_eps.mappings = Arc::from([]);
        sub_eps.rendering = BrushRendering::default();
        sub_eps.wet_mix = layer_core::BrushWetMix { pull: 0.3, ..Default::default() };
        let sub_events: Vec<PenEvent> = (0..49usize).map(|i| PenEvent {
            device_id: 1,
            sequence: i as u64 + 1,
            phase: if i == 0 { PenPhase::Down } else if i == 48 { PenPhase::Up } else { PenPhase::Move },
            tool: ToolKind::Pen,
            surface_position: Point { x: 29.0 + 6.0 * (i % 2) as f32, y: 32.0 },
            pressure: 1.0,
            tilt_radians: [0.0; 2],
            twist_radians: 0.0,
            distance: 0.0,
            timestamp_ns: 100_000_000 + i as u64 * 10_000_000,
            flags: SampleFlags::PRIMARY,
            view_revision: 0,
        }).collect();
        let ref_sub = {
            let (mut p, mut e) = make_eng(blank_doc.clone());
            let now = drive_until_settled(&mut e, 50_000_000);
            set_brush_with_contact(&mut e, sub_eps.clone(), 1);
            for &ev in &sub_events { p.push(ev).unwrap(); }
            drive_until_settled(&mut e, now.max(2_000_000_000));
            settled_tiles(&e, target)
        };
        assert_eq!(pixel_rgba8(&ref_sub, 32, 32)[3], 1, "49-sample flow=2.4e-6 U8 wet fresh must match 03b99d42e8 parent readback (1)");
        let (mut p, mut e) = make_eng(blank_doc.clone());
        let mut now = drive_until_settled(&mut e, 50_000_000);
        let mut pres = crate::ViewportPresenter::for_surface(
            e.backend(), wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb,
        ).unwrap();
        set_brush_with_contact(&mut e, sub_eps.clone(), 1);
        for &ev in &sub_events {
            p.push(ev).unwrap();
            e.capture_queued_contact(ev);
        }
        now = drive_until_settled(&mut e, now.max(2_000_000_000));
        assert_eq!(e.preview_last_stroke(1, LiveBrushEdit::replace(sub_eps.clone())), LiveEditSubmitResult::Accepted);
        pump_live_dabs(&mut e);
        now = drive_until_settled(&mut e, now);
        let preview_disp = display_bytes(&e, &mut pres, extent);
        assert_eq!(e.settle_last_stroke(LiveBrushEdit::replace(sub_eps)), LiveEditSubmitResult::Accepted);
        let _ = drive_until_settled(&mut e, now);
        let settled = settled_tiles(&e, target);
        assert_eq!(pixel_rgba8(&settled, 32, 32)[3], 1);
        assert_tiles_eq(&settled, &ref_sub, "sub-UNORM16 tiny-flow wet settle matches fresh");
        assert_display_eq(&preview_disp, &display_bytes(&e, &mut pres, extent), "sub-UNORM16 tiny-flow wet preview matches settled");
    }

    {
        let const_events = common_events(&[1.0f32; 17]);
        let mut edge_a = default_brush(DefaultBrushPreset::HogFlat);
        edge_a.tip = BrushTip::AnalyticEllipse;
        edge_a.hardness = 1.0;
        edge_a.opacity = 1.0;
        edge_a.diameter = 180.0;
        edge_a.flow = 0.5;
        edge_a.spacing = 0.03;
        edge_a.stabilization.strength = 0.0;
        edge_a.mappings = Arc::from([]);
        edge_a.wet_mix = layer_core::BrushWetMix { pull: 0.3, ..Default::default() };
        edge_a.rendering.accumulation = BrushAccumulation::Flow;
        edge_a.rendering.wet_edge = 0.8;
        let mut edge_b = edge_a.clone();
        edge_b.diameter = 256.0;

        let (mut p, mut e) = make_eng(blank_doc.clone());
        let mut now = drive_until_settled(&mut e, 50_000_000);
        let mut pres = crate::ViewportPresenter::for_surface(
            e.backend(), wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb,
        ).unwrap();
        set_brush_with_contact(&mut e, edge_a, 1);
        for &ev in &const_events {
            p.push(ev).unwrap();
            e.capture_queued_contact(ev);
        }
        now = drive_until_settled(&mut e, now.max(2_000_000_000));
        assert_eq!(e.preview_last_stroke(1, LiveBrushEdit::replace(edge_b.clone())), LiveEditSubmitResult::Accepted);
        pump_live_dabs(&mut e);
        now = drive_until_settled(&mut e, now);
        let preview_disp = display_bytes(&e, &mut pres, extent);
        assert_eq!(e.settle_last_stroke(LiveBrushEdit::replace(edge_b)), LiveEditSubmitResult::Accepted);
        let _ = drive_until_settled(&mut e, now);
        let settled_disp = display_bytes(&e, &mut pres, extent);
        assert_display_eq(&preview_disp, &settled_disp, "the wet edge must match between completed preview and settled");
    }

    let (ground_doc, ground_target) = multi_color_ground(extent);
    let big_events = common_events(&[0.85f32; 7]);
    let tap_events = common_events(&[0.85f32, 0.85]);
    for (label, diameter, events) in [("640px-triple", 640.0f32, &big_events), ("1024px-single", 1024.0f32, &tap_events)] {
        let mut oil_a = default_brush(DefaultBrushPreset::HogFlat);
        oil_a.diameter = 200.0;
        oil_a.stabilization.strength = 0.0;
        let mut oil_b = oil_a.clone();
        oil_b.diameter = diameter;
        oil_b.flow = 0.55;
        let ref_tiles = {
            let (mut p, mut e) = make_eng(ground_doc.clone());
            let now = drive_until_settled(&mut e, 50_000_000);
            set_brush_with_contact(&mut e, oil_b.clone(), DefaultBrushPreset::HogFlat as u32);
            for &ev in events { p.push(ev).unwrap(); }
            drive_until_settled(&mut e, now.max(2_000_000_000));
            settled_tiles(&e, ground_target)
        };
        let (mut p, mut e) = make_eng(ground_doc.clone());
        let mut now = drive_until_settled(&mut e, 50_000_000);
        set_brush_with_contact(&mut e, oil_a, DefaultBrushPreset::HogFlat as u32);
        for &ev in events {
            p.push(ev).unwrap();
            e.capture_queued_contact(ev);
        }
        now = drive_until_settled(&mut e, now.max(2_000_000_000));
        crate::test_support::take_stamp_submission_pairs();
        assert_eq!(e.preview_last_stroke(1, LiveBrushEdit::replace(oil_b.clone())), LiveEditSubmitResult::Accepted);
        pump_live_dabs(&mut e);
        now = drive_until_settled(&mut e, now);
        for &pairs in &crate::test_support::take_stamp_submission_pairs() {
            assert!(pairs <= layer_render::LIVE_EDIT_PREVIEW_PAIRS, "{label} preview GPU pairs {pairs}");
        }
        assert_eq!(e.settle_last_stroke(LiveBrushEdit::replace(oil_b)), LiveEditSubmitResult::Accepted);
        let _ = drive_until_settled(&mut e, now);
        let sp = crate::test_support::take_stamp_submission_pairs();
        assert!(!sp.is_empty());
        for &pairs in &sp {
            assert!(pairs <= layer_render::MAX_STAMP_PAIRS_PER_SUBMISSION, "{label} settle GPU pairs {pairs}");
        }
        assert_tiles_eq(&settled_tiles(&e, ground_target), &ref_tiles, label);
    }

    {
        let mut mask_doc = ground_doc;
        let mut mask = layer_core::CoverageSnapshot::reveal_all(mask_doc.artwork.coverage.next_handle(), extent, [0; 2]);
        mask.source.default_coverage = 0.0;
        crate::layer_tests::placement::set_mask(&mut mask_doc, mask);
        let mtarget = SourceTarget::Coverage(crate::layer_tests::placement::mask_snapshot(&mask_doc).target);
        mask_doc.working.target = Some(mtarget);
        let mask_events = common_events(&[0.85f32; 17]);
        let mut ma = default_brush(DefaultBrushPreset::HogFlat);
        ma.diameter = 120.0;
        ma.stabilization.strength = 0.0;
        let mut mb = ma.clone();
        mb.diameter = 512.0;
        let ref_m = {
            let (mut p, mut e) = make_eng(mask_doc.clone());
            let now = drive_until_settled(&mut e, 50_000_000);
            set_brush_with_contact(&mut e, mb.clone(), DefaultBrushPreset::HogFlat as u32);
            for &ev in &mask_events { p.push(ev).unwrap(); }
            drive_until_settled(&mut e, now.max(2_000_000_000));
            settled_tiles(&e, mtarget)
        };
        let (mut p, mut e) = make_eng(mask_doc);
        let mut now = drive_until_settled(&mut e, 50_000_000);
        set_brush_with_contact(&mut e, ma, DefaultBrushPreset::HogFlat as u32);
        for &ev in &mask_events {
            p.push(ev).unwrap();
            e.capture_queued_contact(ev);
        }
        now = drive_until_settled(&mut e, now.max(2_000_000_000));
        crate::test_support::take_stamp_submission_pairs();
        assert_eq!(e.preview_last_stroke(1, LiveBrushEdit::replace(mb.clone())), LiveEditSubmitResult::Accepted);
        pump_live_dabs(&mut e);
        now = drive_until_settled(&mut e, now);
        let pp = crate::test_support::take_stamp_submission_pairs();
        assert!(pp.len() > 1, "512px mask preview must split on GPU");
        for &pairs in &pp {
            assert!(pairs <= layer_render::LIVE_EDIT_PREVIEW_PAIRS, "512px mask preview GPU pairs {pairs}");
        }
        assert_eq!(e.settle_last_stroke(LiveBrushEdit::replace(mb)), LiveEditSubmitResult::Accepted);
        let _ = drive_until_settled(&mut e, now);
        let sp = crate::test_support::take_stamp_submission_pairs();
        assert!(sp.len() > 1, "512px mask settle must split on GPU");
        for &pairs in &sp {
            assert!(pairs <= layer_render::MAX_STAMP_PAIRS_PER_SUBMISSION, "512px mask settle GPU pairs {pairs}");
        }
        assert_tiles_eq(&settled_tiles(&e, mtarget), &ref_m, "512px coverage mask settle matches fresh");
    }
}

#[test]
fn live_edit_pan_during_split_and_cancelled_burst_matches_never_edited_control() {
    let extent = [1280u32, 768];
    let (base_doc, target) = multi_color_ground(extent);
    let points: Vec<[f32; 2]> = (0..=16)
        .map(|i| [320.0 + i as f32 * 30.0, 384.0])
        .collect();
    let make_eng = |doc: Document| {
        let color = doc.composition().color;
        let renderer = WgpuRasterizer::new_native_headless(color).unwrap();
        let (producer, consumer) = input_queue(256);
        let engine = CanvasEngine::new(renderer, doc, consumer, view(extent), ViewTransform::IDENTITY).unwrap();
        (producer, engine)
    };
    let panned_view = |dx: f32| layer_render::ViewState {
        width_px: extent[0],
        height_px: extent[1],
        document_to_surface: [1.0, 0.0, 0.0, 1.0, -dx, 0.0],
    };
    let display_at = |e: &CanvasEngine<WgpuRasterizer>, pres: &mut crate::ViewportPresenter, v: layer_render::ViewState| {
        pollster::block_on(pres.readback_rgba8(e.backend(), v, [1.0; 4])).unwrap().bytes.to_vec()
    };

    let mut oil_orig = default_brush(DefaultBrushPreset::HogFlat);
    oil_orig.diameter = 240.0;
    oil_orig.stabilization.strength = 0.0;
    let mut oil_a0 = oil_orig.clone();
    oil_a0.diameter = 340.0;
    let mut oil_a1 = oil_orig.clone();
    oil_a1.diameter = 512.0;

    let (mut cp, mut ctrl) = make_eng(base_doc.clone());
    let mut cnow = drive_until_settled(&mut ctrl, 50_000_000);
    let mut cpres = crate::ViewportPresenter::for_surface(
        ctrl.backend(), wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb,
    ).unwrap();
    set_brush_with_contact(&mut ctrl, oil_orig.clone(), DefaultBrushPreset::HogFlat as u32);
    push_captured_stroke(&mut cp, &mut ctrl, 100, &points);
    cnow = drive_until_settled(&mut ctrl, cnow.max(1_000_000_000));
    let ctrl_orig_tiles = settled_tiles(&ctrl, target);
    let ctrl_orig_pan11 = display_at(&ctrl, &mut cpres, panned_view(11.0));

    let (mut ep, mut ed) = make_eng(base_doc);
    let mut enow = drive_until_settled(&mut ed, 50_000_000);
    let mut epres = crate::ViewportPresenter::for_surface(
        ed.backend(), wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb,
    ).unwrap();
    set_brush_with_contact(&mut ed, oil_orig.clone(), DefaultBrushPreset::HogFlat as u32);
    push_captured_stroke(&mut ep, &mut ed, 100, &points);
    enow = drive_until_settled(&mut ed, enow.max(1_000_000_000));

    assert_eq!(ed.preview_last_stroke(1, LiveBrushEdit::replace(oil_a1.clone())), LiveEditSubmitResult::Accepted);
    pump_live_dabs(&mut ed);
    ed.render_frame_at(enow).unwrap();
    ed.backend_mut().wait_idle().unwrap();
    enow += 16_000_000;
    assert!(ed.live_edit_work_pending());
    ed.set_view(panned_view(11.0), ViewTransform::IDENTITY);
    ed.render_frame_at(enow).unwrap();
    ed.backend_mut().wait_idle().unwrap();
    enow += 16_000_000;
    assert_display_eq(&display_at(&ed, &mut epres, panned_view(11.0)), &ctrl_orig_pan11, "pan during first split preview keeps original stroke");

    ed.cancel_live_edit_preview(Some(1));
    ed.set_view(view(extent), ViewTransform::IDENTITY);
    enow = drive_until_settled(&mut ed, enow);

    assert_eq!(ed.preview_last_stroke(2, LiveBrushEdit::replace(oil_a0.clone())), LiveEditSubmitResult::Accepted);
    pump_live_dabs(&mut ed);
    enow = drive_until_settled(&mut ed, enow);
    let a0_pan11 = display_at(&ed, &mut epres, panned_view(11.0));

    assert_eq!(ed.preview_last_stroke(2, LiveBrushEdit::replace(oil_a1.clone())), LiveEditSubmitResult::Accepted);
    pump_live_dabs(&mut ed);
    ed.render_frame_at(enow).unwrap();
    ed.backend_mut().wait_idle().unwrap();
    enow += 16_000_000;
    assert!(ed.live_edit_work_pending());
    assert_eq!(ed.preview_last_stroke(2, LiveBrushEdit::replace(oil_a0)), LiveEditSubmitResult::Accepted);
    ed.set_view(panned_view(11.0), ViewTransform::IDENTITY);
    ed.render_frame_at(enow).unwrap();
    ed.backend_mut().wait_idle().unwrap();
    enow += 16_000_000;
    assert_display_eq(&display_at(&ed, &mut epres, panned_view(11.0)), &a0_pan11, "pan during second split preview keeps prior complete preview");

    ed.cancel_live_edit_preview(Some(2));
    ed.set_view(view(extent), ViewTransform::IDENTITY);
    enow = drive_until_settled(&mut ed, enow);

    let mut oil_refuse = oil_orig.clone();
    oil_refuse.diameter = 1024.0;
    assert_eq!(ed.preview_last_stroke(3, LiveBrushEdit::replace(oil_refuse)), LiveEditSubmitResult::Accepted);
    pump_live_dabs(&mut ed);
    enow = drive_until_settled(&mut ed, enow);
    ed.cancel_live_edit_preview(Some(3));
    enow = drive_until_settled(&mut ed, enow);

    assert_tiles_eq(&settled_tiles(&ed, target), &ctrl_orig_tiles, "cancelled burst raster bytes match never-edited control");
    assert_display_eq(&display_bytes(&ed, &mut epres, extent), &display_bytes(&ctrl, &mut cpres, extent), "cancelled burst display matches control");

    let next_points: Vec<[f32; 2]> = (0..=8).map(|i| [280.0 + i as f32 * 50.0, 440.0]).collect();
    let mut next_oil = default_brush(DefaultBrushPreset::HogFlat);
    next_oil.diameter = 96.0;
    next_oil.stabilization.strength = 0.0;
    next_oil.color_rgba_linear = [0.1, 0.72, 0.28, 1.0];
    set_brush_with_contact(&mut ctrl, next_oil.clone(), DefaultBrushPreset::HogFlat as u32);
    push_captured_stroke(&mut cp, &mut ctrl, 300, &next_points);
    cnow = drive_until_settled(&mut ctrl, cnow.max(3_000_000_000));
    set_brush_with_contact(&mut ed, next_oil, DefaultBrushPreset::HogFlat as u32);
    push_captured_stroke(&mut ep, &mut ed, 300, &next_points);
    enow = drive_until_settled(&mut ed, enow.max(3_000_000_000));
    assert_tiles_eq(&settled_tiles(&ed, target), &settled_tiles(&ctrl, target), "next wet stroke after cancelled burst matches control");

    ed.undo().unwrap();
    enow = drive_until_settled(&mut ed, enow);
    assert_tiles_eq(&settled_tiles(&ed, target), &ctrl_orig_tiles, "undo after cancelled burst restores original stroke");
    ed.redo().unwrap();
    let _ = drive_until_settled(&mut ed, enow);
    assert_tiles_eq(&settled_tiles(&ed, target), &settled_tiles(&ctrl, target), "redo after cancelled burst matches control");

    ed.backend_mut().wait_idle().unwrap();
    let stamp = &mut ed.backend_mut().stamp;
    for pool in stamp.pools.iter_mut().flatten() {
        assert!(
            pool.is_idle(),
            "retired stamp block pool leaked live slots: active={} blocks={}",
            pool.active_slots(),
            pool.block_count(),
        );
    }
    for pool in stamp.preview_pools.iter_mut().flatten() {
        assert!(
            pool.is_idle(),
            "retired stamp preview pool leaked live slots: next_fresh={} free={} retired={}",
            pool.next_fresh,
            pool.free.len(),
            pool.retired.len()
        );
    }
    let _ = cnow;
}

#[test]
fn live_edit_five_second_continuous_oil_paint_drag_publishes_steadily() {
    let extent = [2304u32, 512];
    let (base_doc, target) = multi_color_ground(extent);
    let points: Vec<[f32; 2]> = (0..=40)
        .map(|i| {
            let t = i as f32 / 40.0;
            [150.0 + 2000.0 * t, 256.0 + 24.0 * (t * std::f32::consts::TAU).sin()]
        })
        .collect();
    let make_eng = |doc: Document| {
        let color = doc.composition().color;
        let renderer = WgpuRasterizer::new_native_headless(color).unwrap();
        let (producer, consumer) = input_queue(256);
        let engine = CanvasEngine::new(renderer, doc, consumer, view(extent), ViewTransform::IDENTITY).unwrap();
        (producer, engine)
    };
    let mut oil_a = default_brush(DefaultBrushPreset::HogFlat);
    oil_a.diameter = 110.0;
    oil_a.stabilization.strength = 0.0;
    oil_a.color_rgba_linear = [0.78, 0.12, 0.06, 1.0];

    let (mut p, mut engine) = make_eng(base_doc.clone());
    engine.backend_mut().set_telemetry_enabled(true);
    let mut now = drive_until_settled(&mut engine, 50_000_000);
    set_brush_with_contact(&mut engine, oil_a.clone(), DefaultBrushPreset::HogFlat as u32);
    push_captured_stroke(&mut p, &mut engine, 100, &points);
    now = drive_until_settled(&mut engine, now.max(1_000_000_000));
    assert!(matches!(engine.live_edit_status(), LiveEditStatus::Ready { .. }));

    crate::test_support::take_stamp_submission_pairs();
    let drag_start = std::time::Instant::now();
    let drag_duration = Duration::from_secs(5);
    let mut last_move = drag_start - Duration::from_millis(10);
    let mut move_idx = 0usize;
    let mut completed_previews = 0usize;
    let mut redraw_times_ms = Vec::new();
    let mut attempt_start = drag_start;
    let mut last_final_brush = oil_a.clone();
    let mut in_attempt = false;

    while drag_start.elapsed() < drag_duration {
        if last_move.elapsed() >= Duration::from_micros(8_333) {
            last_move = std::time::Instant::now();
            let phase = (move_idx as f32 / 55.0) * std::f32::consts::PI;
            let scale = 1.0 + 0.3 * phase.sin();
            let mut next_brush = oil_a.clone();
            next_brush.diameter = 110.0 * scale;
            last_final_brush = next_brush.clone();
            assert_eq!(engine.preview_last_stroke(1, LiveBrushEdit::replace(next_brush)), LiveEditSubmitResult::Accepted);
            move_idx += 1;
        }
        let before_rev = engine.backend().composite_revision;
        if !in_attempt && (engine.live_edit_work_pending() || engine.backend().has_pending_submission()) {
            attempt_start = std::time::Instant::now();
            in_attempt = true;
        }
        render_live_frame(&mut engine, now);
        engine.backend_mut().wait_idle().unwrap();
        now += 8_333_333;
        if engine.backend().composite_revision != before_rev {
            completed_previews += 1;
            redraw_times_ms.push(attempt_start.elapsed().as_secs_f64() * 1000.0);
            in_attempt = false;
        }
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while engine.live_edit_work_pending() || engine.backend().has_pending_submission() {
        assert!(std::time::Instant::now() < deadline);
        render_live_frame(&mut engine, now);
        engine.backend_mut().wait_idle().unwrap();
        now += 8_333_333;
    }
    let drag_pairs = crate::test_support::take_stamp_submission_pairs();
    for &pairs in &drag_pairs {
        assert!(pairs <= layer_render::LIVE_EDIT_PREVIEW_PAIRS, "5s drag preview GPU pairs {pairs}");
    }
    let avg_ms = if redraw_times_ms.is_empty() { 0.0 } else { redraw_times_ms.iter().sum::<f64>() / redraw_times_ms.len() as f64 };
    let max_ms = redraw_times_ms.iter().copied().fold(0.0f64, f64::max);
    eprintln!(
        "EDIT-LAST-STAMP 5s continuous Oil Paint 110px drag: moves={move_idx}, completed_previews={completed_previews}, redraw_ms avg={avg_ms:.2} max={max_ms:.2}, submissions={}, max_pairs={}",
        drag_pairs.len(),
        drag_pairs.iter().copied().max().unwrap_or(0)
    );
    assert!(completed_previews >= 5, "expected steady published previews during 5s continuous drag, got {completed_previews}");

    let ref_last = {
        let (mut rp, mut re) = make_eng(base_doc);
        let rnow = drive_until_settled(&mut re, 50_000_000);
        set_brush_with_contact(&mut re, last_final_brush.clone(), DefaultBrushPreset::HogFlat as u32);
        push_stroke(&mut rp, 100, &points);
        drive_until_settled(&mut re, rnow.max(1_000_000_000));
        settled_tiles(&re, target)
    };
    assert_eq!(engine.settle_last_stroke(LiveBrushEdit::replace(last_final_brush)), LiveEditSubmitResult::Accepted);
    let _ = drive_until_settled(&mut engine, now);
    assert_tiles_eq(&settled_tiles(&engine, target), &ref_last, "5s drag final settled stroke matches fresh");
}

fn dense_r3_brush(flow: f32) -> BrushSnapshot {
    let mut b = default_brush(DefaultBrushPreset::HogFlat);
    b.wet_mix = Default::default();
    b.rendering = BrushRendering::default();
    b.grain = None;
    b.shape = BrushShape { follow_direction: 1.0, ..BrushShape::default() };
    b.path = Default::default();
    b.tip = BrushTip::AnalyticEllipse;
    b.aspect = 1.0;
    b.angle_radians = 0.0;
    b.hardness = 1.0;
    b.opacity = 1.0;
    b.spacing = 0.005;
    b.diameter = 48.0;
    b.flow = flow;
    b.stabilization.strength = 0.0;
    b.mappings = Arc::from([]);
    b.second_brush = None;
    b.second_color = None;
    b
}

fn dense_r3_events(samples: usize, y: f32, pressure_at: impl Fn(usize) -> f32) -> Vec<PenEvent> {
    (0..samples).map(|i| PenEvent {
        device_id: 1,
        sequence: i as u64 + 1,
        phase: if i == 0 { PenPhase::Down } else if i + 1 == samples { PenPhase::Up } else { PenPhase::Move },
        tool: ToolKind::Pen,
        surface_position: Point { x: 29.0 + 6.0 * (i % 2) as f32, y },
        pressure: pressure_at(i),
        tilt_radians: [0.0; 2],
        twist_radians: 0.0,
        distance: 0.0,
        timestamp_ns: 100_000_000 + i as u64 * 10_000_000,
        flags: SampleFlags::PRIMARY,
        view_revision: 0,
    }).collect()
}

struct LiveBinStep {
    pairs: u64,
    encoded: u64,
    cost: layer_render::StampStepCost,
    grant: u64,
}

fn live_bin_batch(brush: &BrushSnapshot, target: layer_core::SourceTarget, dab_count: usize) -> layer_render::DabBatch {
    layer_render::DabBatch {
        preview_end: None, stroke_id: layer_core::StrokeId::transient(1), target, kind: layer_render::DabBatchKind::Preview,
        stroke_start: true, stroke_end: false, held_preview: false, first_dab: 0, dab_count: dab_count as u32, first_stroke_dab: 0,
        style: DabStyle::for_brush(brush, StrokeTool::Brush), damage: layer_core::Rect::from_extent([1, 1]),
    }
}

fn bin_live_steps(
    batch: &layer_render::DabBatch, dabs: &[layer_render::Dab], extent: [u32; 2], pair_limit: u64,
    grant_at: impl Fn(usize) -> u64, mut visit: impl FnMut(bool, &super::binning::BinnedBatch),
) -> Vec<LiveBinStep> {
    let style = &batch.style;
    let second = super::second_field(style, false).map(|s| super::second_accum_style(style, s));
    let (mut steps, mut offset, mut resume) = (Vec::new(), 0usize, None);
    while offset < dabs.len() {
        let grant = grant_at(steps.len());
        let plan = layer_render::stamp_step_plan(batch, &dabs[offset..], extent, offset as u32, resume, grant, pair_limit);
        let slice = &dabs[offset + plan.dabs[0]..offset + plan.dabs[1]];
        let clip = plan.tile_size.map(|ts| (plan.sub_range.map_or([0, 0, u32::MAX, u32::MAX], |r| r.tile_clip), ts));
        let (hits, primaries): (Vec<layer_render::Dab>, Vec<layer_render::Dab>) = slice.iter().partition(|d| d.is_second_tip());
        let mut step = LiveBinStep { pairs: 0, encoded: 0, cost: plan.cost, grant };
        let primary = (false, style.clone(), primaries.iter().map(|d| layer_render::stamp_hairline(*d, style, 0)).collect::<Vec<_>>());
        let hit = second.as_ref().map(|s| (true, s.clone(), hits.iter().map(|d| layer_render::stamp_hairline(super::second_hit_dab(d), s, 0)).collect()));
        for (is_hit, s, stream) in std::iter::once(primary).chain(hit).filter(|(_, _, stream)| !stream.is_empty()) {
            let tip = super::binning::TipMetrics { side: if s.tip.is_mask() { 64 } else { 0 }, ..Default::default() };
            let binned = super::binning::bin_dabs_shifted(
                &s, &stream, extent, tip, RgbSpace::Srgb, super::StorageMode::Scalar,
                0.0, [0.0; 4], [0.0; 4], [1, 1], None, 0, None, 0, clip, None,
            );
            let ts = u64::from(binned.tile_size);
            step.pairs += binned.sub_tiles.iter().map(|(_, _, r)| u64::from(r.end - r.start) * ts * ts).sum::<u64>();
            step.encoded += binned.radii.len() as u64;
            visit(is_hit, &binned);
        }
        steps.push(step);
        match plan.next_cursor {
            Some(cursor) => resume = Some((plan.tile_size.unwrap(), cursor)),
            None => (offset, resume) = (offset + plan.dabs[1], None),
        }
        assert!(steps.len() < 8192);
    }
    steps
}

fn assert_live_bin_steps_fit(label: &str, steps: &[LiveBinStep], pair_limit: u64) {
    for (i, step) in steps.iter().enumerate() {
        assert_eq!(step.pairs, step.cost.pairs, "{label} step {i}: binned pairs must equal planned pairs");
        assert!(step.pairs <= pair_limit, "{label} step {i}: {} pairs over the {pair_limit} cap", step.pairs);
        assert!(step.cost.work <= step.grant, "{label} step {i}: work {} over grant {}", step.cost.work, step.grant);
        assert!(step.encoded * 256 <= step.cost.work - step.cost.pairs, "{label} step {i}: {} encoded dabs, charged {}", step.encoded, step.cost.work - step.cost.pairs);
    }
}

fn r4_dabs(brush: &BrushSnapshot, target: layer_core::SourceTarget, points: impl Iterator<Item = Point>) -> Vec<layer_render::Dab> {
    let points: Vec<_> = points.enumerate().map(|(i, position)| layer_core::StrokePoint {
        position, pressure: 1.0, tilt: [0.0; 2], twist: 0.0, elapsed_micros: i as u32 * 10_000,
    }).collect();
    let stroke = layer_core::Stroke::new(layer_core::StrokeId::transient(1), target, StrokeTool::Brush, brush.clone(), Arc::from(points)).unwrap();
    let mut dabs = Vec::new();
    layer_engine::DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
    dabs
}

#[test]
fn live_edit_previews_a_wide_mixing_brush_with_a_second_tip() {
    let extent = [2048u32, 1024];
    let doc = Document::new(layer_core::authored::PortableId::random(), extent[0], extent[1], DocumentNames { paint: "Paint".into(), paper: "Paper".into() });
    let renderer = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let (mut producer, consumer) = input_queue(256);
    let mut engine = CanvasEngine::new(renderer, doc, consumer, view(extent), ViewTransform::IDENTITY).unwrap();
    let mut now = drive_until_settled(&mut engine, 50_000_000);

    let mut brush = default_brush(DefaultBrushPreset::HogFlat);
    brush.diameter = 110.0;
    brush.stabilization.strength = 0.0;
    let mut second = layer_core::BrushSecond { join: layer_core::SecondBrushJoin::Multiply, ..Default::default() };
    second.brush.tip = BrushTip::AnalyticEllipse;
    brush.second_brush = Some(second);
    set_brush_with_contact(&mut engine, brush.clone(), DefaultBrushPreset::HogFlat as u32);
    let points: Vec<[f32; 2]> = (0..=16).map(|i| [500.0 + i as f32 * 60.0, 512.0]).collect();
    push_captured_stroke(&mut producer, &mut engine, 100, &points);
    now = drive_until_settled(&mut engine, now.max(1_000_000_000));

    brush.diameter = 512.0;
    assert_eq!(engine.preview_last_stroke(1, LiveBrushEdit::replace(brush)), LiveEditSubmitResult::Accepted);
    pump_live_dabs(&mut engine);
    drive_until_settled(&mut engine, now);
    assert!(engine.backend().stamp.has_preview(), "the wider stroke is on screen before the edit is let go");
}

#[test]
fn live_edit_r4_second_tip_streams_share_the_grid_within_both_limits() {
    let extent = [256u32, 256];
    let target = Document::new(layer_core::authored::PortableId::random(), extent[0], extent[1], DocumentNames { paint: "Paint".into(), paper: "Paper".into() })
        .working.target.unwrap();
    let mut height = dense_r3_brush(0.01);
    let mut height_sec = layer_core::BrushSecond {
        join: layer_core::SecondBrushJoin::Wash,
        size_ratio: 0.5,
        ..Default::default()
    };
    height_sec.brush.tip = BrushTip::Mask(layer_core::AssetId::from("r4-height-64"));
    height_sec.brush.spacing = 0.01;
    height_sec.brush.angle_radians = std::f32::consts::FRAC_PI_4;
    height.second_brush = Some(height_sec);
    let dabs = r4_dabs(&height, target, (0..33).map(|i| Point { x: 29.0 + 6.0 * (i % 2) as f32, y: 32.0 }));
    assert_eq!(dabs.iter().filter(|d| d.is_second_tip()).count(), 769);
    let batch = live_bin_batch(&height, target, dabs.len());
    for (label, grant, cap) in [("height preview", 256u64 << 10, layer_render::LIVE_EDIT_PREVIEW_PAIRS), ("height settle", 4u64 << 20, layer_render::MAX_STAMP_PAIRS_PER_SUBMISSION)] {
        assert_live_bin_steps_fit(label, &bin_live_steps(&batch, &dabs, extent, cap, |_| grant, |_, _| ()), cap);
    }

    let mut multiply = dense_r3_brush(0.01);
    multiply.diameter = 28.0;
    let mut mul_sec = layer_core::BrushSecond {
        join: layer_core::SecondBrushJoin::Multiply,
        size_ratio: 0.05,
        ..Default::default()
    };
    mul_sec.brush.tip = BrushTip::AnalyticEllipse;
    mul_sec.brush.spacing = 0.1;
    mul_sec.brush.shape.count = 2;
    multiply.second_brush = Some(mul_sec);
    for (label, samples, grant, cap) in [("multiply preview", 4, 256u64 << 10, layer_render::LIVE_EDIT_PREVIEW_PAIRS), ("multiply settle", 11, 4u64 << 20, layer_render::MAX_STAMP_PAIRS_PER_SUBMISSION)] {
        let dabs = r4_dabs(&multiply, target, (0..samples).map(|i| Point { x: 20.0 + 6.0 * (i % 2) as f32, y: 24.0 }));
        let batch = live_bin_batch(&multiply, target, dabs.len());
        assert_live_bin_steps_fit(label, &bin_live_steps(&batch, &dabs, extent, cap, |_| grant, |_, _| ()), cap);
    }
}

#[test]
fn live_edit_r4_resumed_tiles_recheck_the_grant_and_encode_only_touching_dabs() {
    let target = Document::new(layer_core::authored::PortableId::random(), 2048, 1024, DocumentNames { paint: "Paint".into(), paper: "Paper".into() })
        .working.target.unwrap();
    let cap = layer_render::LIVE_EDIT_PREVIEW_PAIRS;
    let control = dense_r3_brush(160.0 / 65535.0);
    let dabs = r4_dabs(&control, target, (0..17).map(|i| Point { x: 29.0 + 6.0 * (i % 2) as f32, y: 32.0 }));
    assert_eq!(dabs.len(), 385);
    let batch = live_bin_batch(&control, target, dabs.len());
    let steps = bin_live_steps(&batch, &dabs, [2048, 1024], cap, |i| if i == 0 { 256 << 10 } else { 64 << 10 }, |_, _| ());
    assert!(steps.len() > 3);
    assert_live_bin_steps_fit("slow step", &steps, cap);

    let mut line = dense_r3_brush(0.01);
    line.diameter = 20.0;
    let dabs = r4_dabs(&line, target, (0..33).map(|i| Point { x: 64.0 + 30.0 * i as f32, y: 512.0 }));
    let batch = live_bin_batch(&line, target, dabs.len());
    let steps = bin_live_steps(&batch, &dabs, [2048, 1024], cap, |_| 256 << 10, |_, _| ());
    assert!(steps.len() > 1);
    assert_live_bin_steps_fit("line", &steps, cap);
    assert!(steps[0].encoded < 400, "the first clip encodes {} of {} dabs", steps[0].encoded, dabs.len());
}

#[test]
fn live_edit_split_visits_each_stream_dab_and_pixel_once_in_order_on_one_grid_per_batch() {
    let extent = [256u32, 256];
    let mut brush = dense_r3_brush(0.01);
    let mut sec = layer_core::BrushSecond {
        join: layer_core::SecondBrushJoin::Multiply,
        size_ratio: 0.05,
        ..Default::default()
    };
    sec.brush.tip = BrushTip::AnalyticEllipse;
    sec.brush.spacing = 0.1;
    brush.second_brush = Some(sec);
    let events = dense_r3_events(17, 29.0, |_| 1.0);
    let mut doc = Document::new(
        layer_core::authored::PortableId::random(),
        extent[0],
        extent[1],
        DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
    );
    doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().color =
        DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let target = doc.working.target.unwrap();
    let all_dabs = r4_dabs(&brush, target, events.iter().map(|e| e.surface_position));
    let primary_count = all_dabs.iter().filter(|d| !d.is_second_tip()).count();
    let second_count = all_dabs.iter().filter(|d| d.is_second_tip()).count();
    assert_eq!((primary_count, second_count), (385, 385));

    let batch = live_bin_batch(&brush, target, all_dabs.len());
    fn collect(out: &mut BTreeMap<(bool, u32, u32), Vec<[u32; 8]>>, extent: [u32; 2], is_sec: bool, binned: &super::binning::BinnedBatch) {
        let ts = binned.tile_size;
        for &(_, [ox, oy], ref range) in &binned.sub_tiles {
            for cd in &binned.dabs[range.start as usize..range.end as usize] {
                let word = [
                    cd.c_ax[0].to_bits(), cd.c_ax[1].to_bits(), cd.c_ax[2].to_bits(), cd.c_ax[3].to_bits(),
                    cd.ay_packed[0], cd.ay_packed[1], cd.ay_packed[2], cd.ay_packed[3],
                ];
                let rad = 1.0 / cd.c_ax[2].hypot(cd.c_ax[3]).max(1e-6);
                let x0 = ((cd.c_ax[0] - rad).floor().max(0.0) as u32).max(ox);
                let y0 = ((cd.c_ax[1] - rad).floor().max(0.0) as u32).max(oy);
                let x1 = ((cd.c_ax[0] + rad).ceil().max(0.0) as u32).min(ox + ts).min(extent[0]);
                let y1 = ((cd.c_ax[1] + rad).ceil().max(0.0) as u32).min(oy + ts).min(extent[1]);
                for py in y0..y1 {
                    for px in x0..x1 {
                        out.entry((is_sec, px, py)).or_default().push(word);
                    }
                }
            }
        }
    }

    let mut unsplit: BTreeMap<(bool, u32, u32), Vec<[u32; 8]>> = BTreeMap::new();
    bin_live_steps(&batch, &all_dabs, extent, u64::MAX, |_| u64::MAX, |h, b| collect(&mut unsplit, extent, h, b));
    assert!(!unsplit.is_empty());

    for (label, grant, pair_limit) in [
        ("preview", 256u64 << 10, layer_render::LIVE_EDIT_PREVIEW_PAIRS),
        ("settle", 4u64 << 20, layer_render::MAX_STAMP_PAIRS_PER_SUBMISSION),
    ] {
        let mut visited: BTreeMap<(bool, u32, u32), Vec<[u32; 8]>> = BTreeMap::new();
        let steps = bin_live_steps(&batch, &all_dabs, extent, pair_limit, |_| grant, |h, b| collect(&mut visited, extent, h, b));
        assert!(steps.len() > 1, "{label}: the dense two-tip edit must split");
        assert_eq!(visited.len(), unsplit.len(), "{label}: two-tip clipped pixel coverage mismatch");
        for (key, want) in &unsplit {
            let got = visited.get(key).unwrap_or_else(|| panic!("{label}: missing pixel {key:?}"));
            assert_eq!(got.len(), want.len(), "{label}: pixel {key:?} visited {} times instead of {}", got.len(), want.len());
            assert_eq!(got, want, "{label}: pixel {key:?} dab sequence mismatch");
        }
    }

    let make_eng = |d: Document| {
        let renderer = WgpuRasterizer::new_native_headless(d.composition().color).unwrap();
        let (p, c) = input_queue(256);
        let e = CanvasEngine::new(renderer, d, c, view(extent), ViewTransform::IDENTITY).unwrap();
        (p, e)
    };
    let ref_tiles = {
        let (mut p, mut e) = make_eng(doc.clone());
        let now = drive_until_settled(&mut e, 50_000_000);
        set_brush_with_contact(&mut e, brush.clone(), 1);
        for &ev in &events { p.push(ev).unwrap(); }
        drive_until_settled(&mut e, now.max(1_000_000_000));
        settled_tiles(&e, target)
    };
    let (mut p, mut e) = make_eng(doc);
    let mut now = drive_until_settled(&mut e, 50_000_000);
    let mut pres = crate::ViewportPresenter::for_surface(
        e.backend(), wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb,
    ).unwrap();
    set_brush_with_contact(&mut e, brush.clone(), 1);
    for &ev in &events {
        p.push(ev).unwrap();
        e.capture_queued_contact(ev);
    }
    now = drive_until_settled(&mut e, now.max(1_000_000_000));
    assert_eq!(e.preview_last_stroke(1, LiveBrushEdit::replace(brush.clone())), LiveEditSubmitResult::Accepted);
    pump_live_dabs(&mut e);
    now = drive_until_settled(&mut e, now);
    let preview_disp = display_bytes(&e, &mut pres, extent);
    assert_eq!(e.settle_last_stroke(LiveBrushEdit::replace(brush)), LiveEditSubmitResult::Accepted);
    let _ = drive_until_settled(&mut e, now);
    assert_tiles_eq(&settled_tiles(&e, target), &ref_tiles, "two-tip dense edit settle must match fresh");
    assert_display_eq(&preview_disp, &display_bytes(&e, &mut pres, extent), "two-tip dense edit preview must match settled");
}

#[test]
fn live_edit_split_keeps_one_storage_per_edit_and_may_round_only_at_added_store_boundaries() {
    let extent = [256u32, 256];
    let make_doc = || {
        let mut doc = Document::new(
            layer_core::authored::PortableId::random(),
            extent[0],
            extent[1],
            DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
        );
        doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().color =
            DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
        let t = doc.working.target.unwrap();
        (doc, t)
    };
    let make_eng = |d: Document| {
        let renderer = WgpuRasterizer::new_native_headless(d.composition().color).unwrap();
        let (p, c) = input_queue(256);
        let e = CanvasEngine::new(renderer, d, c, view(extent), ViewTransform::IDENTITY).unwrap();
        (p, e)
    };

    {
        let (doc, target) = make_doc();
        let brush = dense_r3_brush(160.0 / 65535.0);
        let events = dense_r3_events(17, 32.0, |_| 1.0);
        let ref_tiles = {
            let (mut p, mut e) = make_eng(doc.clone());
            let now = drive_until_settled(&mut e, 50_000_000);
            set_brush_with_contact(&mut e, brush.clone(), 1);
            for &ev in &events { p.push(ev).unwrap(); }
            drive_until_settled(&mut e, now.max(1_000_000_000));
            settled_tiles(&e, target)
        };
        assert_eq!(pixel_rgba8(&ref_tiles, 32, 32)[3], 155);

        let (mut p, mut e) = make_eng(doc);
        let mut now = drive_until_settled(&mut e, 50_000_000);
        let mut pres = crate::ViewportPresenter::for_surface(
            e.backend(), wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb,
        ).unwrap();
        set_brush_with_contact(&mut e, brush.clone(), 1);
        for &ev in &events {
            p.push(ev).unwrap();
            e.capture_queued_contact(ev);
        }
        now = drive_until_settled(&mut e, now.max(1_000_000_000));
        assert_eq!(e.preview_last_stroke(1, LiveBrushEdit::replace(brush.clone())), LiveEditSubmitResult::Accepted);
        pump_live_dabs(&mut e);
        now = drive_until_settled(&mut e, now);
        let preview_disp = display_bytes(&e, &mut pres, extent);
        assert_eq!(e.settle_last_stroke(LiveBrushEdit::replace(brush)), LiveEditSubmitResult::Accepted);
        let _ = drive_until_settled(&mut e, now);
        let settled = settled_tiles(&e, target);
        assert_eq!(pixel_rgba8(&settled, 32, 32)[3], 155, "spatial ts=16 subdivision must keep exact 155");
        assert_tiles_eq(&settled, &ref_tiles, "385-dab dense spatial-only edit settle matches fresh byte-for-byte");
        assert_display_eq(&preview_disp, &display_bytes(&e, &mut pres, extent), "385-dab dense spatial-only preview matches settled");
    }

    {
        let (doc, target) = make_doc();
        let brush = dense_r3_brush(160.0 / 65535.0);
        let events = dense_r3_events(45, 32.0, |_| 1.0);
        let ref_tiles = {
            let (mut p, mut e) = make_eng(doc.clone());
            let now = drive_until_settled(&mut e, 50_000_000);
            set_brush_with_contact(&mut e, brush.clone(), 1);
            for &ev in &events { p.push(ev).unwrap(); }
            drive_until_settled(&mut e, now.max(2_000_000_000));
            settled_tiles(&e, target)
        };
        let (mut p, mut e) = make_eng(doc);
        let mut now = drive_until_settled(&mut e, 50_000_000);
        let mut pres = crate::ViewportPresenter::for_surface(
            e.backend(), wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb,
        ).unwrap();
        set_brush_with_contact(&mut e, brush.clone(), 1);
        for &ev in &events {
            p.push(ev).unwrap();
            e.capture_queued_contact(ev);
        }
        now = drive_until_settled(&mut e, now.max(2_000_000_000));
        assert_eq!(e.preview_last_stroke(1, LiveBrushEdit::replace(brush.clone())), LiveEditSubmitResult::Accepted);
        pump_live_dabs(&mut e);
        now = drive_until_settled(&mut e, now);
        let preview_disp = display_bytes(&e, &mut pres, extent);
        assert_eq!(e.settle_last_stroke(LiveBrushEdit::replace(brush)), LiveEditSubmitResult::Accepted);
        let _ = drive_until_settled(&mut e, now);
        let settled_disp = display_bytes(&e, &mut pres, extent);
        let settled = settled_tiles(&e, target);
        assert_tiles_eq(&settled, &ref_tiles, "stacked-tile dab-range-split settle matches fresh");
        let max_diff = preview_disp.iter().zip(&settled_disp).map(|(&a, &b)| a.abs_diff(b)).max().unwrap_or(0);
        assert!(max_diff <= 1, "stacked-16x16-tile dab-range-split preview must stay within <=1 code/channel, got {max_diff}");
    }

    {
        let (doc, target) = make_doc();
        let mut brush = dense_r3_brush(3.0 / 65535.0);
        brush.mappings = Arc::from([layer_core::BrushMapping {
            sensor: layer_core::BrushSensor::Pressure,
            target: layer_core::BrushTarget::Flow,
            combine: layer_core::BrushCombine::Multiply,
            input_min: 0.2,
            input_max: 0.8,
            output_scale: 0.9,
            output_bias: 0.1,
            curve: layer_core::BrushCurve::LINEAR, rule: None,
        }]);
        let events = dense_r3_events(86, 32.0, |i| if i <= 16 { 1.0 } else { 0.1 });
        let ref_tiles = {
            let (mut p, mut e) = make_eng(doc.clone());
            let now = drive_until_settled(&mut e, 50_000_000);
            set_brush_with_contact(&mut e, brush.clone(), 1);
            for &ev in &events { p.push(ev).unwrap(); }
            drive_until_settled(&mut e, now.max(2_000_000_000));
            settled_tiles(&e, target)
        };
        let (mut p, mut e) = make_eng(doc);
        let mut now = drive_until_settled(&mut e, 50_000_000);
        let mut pres = crate::ViewportPresenter::for_surface(
            e.backend(), wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb,
        ).unwrap();
        set_brush_with_contact(&mut e, brush.clone(), 1);
        for &ev in &events {
            p.push(ev).unwrap();
            e.capture_queued_contact(ev);
        }
        now = drive_until_settled(&mut e, now.max(2_000_000_000));
        assert_eq!(e.preview_last_stroke(1, LiveBrushEdit::replace(brush.clone())), LiveEditSubmitResult::Accepted);
        pump_live_dabs(&mut e);
        now = drive_until_settled(&mut e, now);
        let preview_disp = display_bytes(&e, &mut pres, extent);
        assert_eq!(e.settle_last_stroke(LiveBrushEdit::replace(brush.clone())), LiveEditSubmitResult::Accepted);
        let _ = drive_until_settled(&mut e, now);
        let settled = settled_tiles(&e, target);
        assert_eq!(pixel_rgba8(&settled, 32, 32), pixel_rgba8(&ref_tiles, 32, 32));
        assert_tiles_eq(&settled, &ref_tiles, "2041-dab tiny-flow tail settle must match fresh");
        assert_display_eq(&preview_disp, &display_bytes(&e, &mut pres, extent), "2041-dab tiny-flow tail preview must match settled (not packed to zero)");

        let tiny_dab = layer_render::Dab {
            center: Point { x: 32.0, y: 32.0 },
            radii: [24.0, 24.0],
            rotation: [1.0, 0.0],
            dilution: 0.0, motion: [0.0; 2],
            color_rgba_linear: [1.0, 0.0, 0.0, 1.0],
            flow: 0.3 / 65535.0,
            hardness: 1.0,
            texture_sign: [1.0, 1.0],
            material: [0.0; 4],
            previous: [0.0; 4],
            contact: [1.0, 0.0, 0.0, 0.0],
            previous_contact: [0.0; 4],
            live: Default::default(),
        };
        let (doc2, target2) = make_doc();
        let (mut p2, mut e2) = make_eng(doc2);
        let mut now2 = drive_until_settled(&mut e2, 50_000_000);
        let scalar_brush = dense_r3_brush(0.25);
        set_brush_with_contact(&mut e2, scalar_brush.clone(), 1);
        for &ev in &dense_r3_events(3, 32.0, |_| 1.0) {
            p2.push(ev).unwrap();
            e2.capture_queued_contact(ev);
        }
        now2 = drive_until_settled(&mut e2, now2.max(1_000_000_000));
        assert_eq!(e2.preview_last_stroke(1, LiveBrushEdit::replace(scalar_brush)), LiveEditSubmitResult::Accepted);
        pump_live_dabs(&mut e2);
        let _ = drive_until_settled(&mut e2, now2);
        let (active_id, active_style) = {
            let active = e2.backend().stamp.active.as_ref().expect("active live preview stroke");
            assert!(active.committed_slots.is_empty());
            assert!(!active.preview_slots.is_empty() || !active.display_preview_slots.is_empty());
            (active.stroke_id, active.style.clone())
        };
        let (mode, promote) = e2.backend().stamp.required_storage(
            target2, active_id, &active_style, &[tiny_dab], false, RgbSpace::Srgb, SampleDepth::U8,
        );
        assert_eq!((mode, promote), (super::StorageMode::ColorF32, true), "preview slots must participate in storage promotion");
    }
}

#[test]
fn live_edit_r3_release_during_split_pan_and_timing_feedback() {
    let extent = [2048u32, 1024];
    let make_doc = || {
        let mut doc = Document::new(
            layer_core::authored::PortableId::random(),
            extent[0],
            extent[1],
            DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
        );
        doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().color =
            DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
        let t = doc.working.target.unwrap();
        (doc, t)
    };
    let make_eng = |d: Document| {
        let renderer = WgpuRasterizer::new_native_headless(d.composition().color).unwrap();
        let (p, c) = input_queue(256);
        let e = CanvasEngine::new(renderer, d, c, view(extent), ViewTransform::IDENTITY).unwrap();
        (p, e)
    };
    let panned_view = |dx: f32| {
        let mut v = view(extent);
        v.document_to_surface[4] = dx;
        v
    };
    let display_at = |eng: &CanvasEngine<WgpuRasterizer>, pres: &mut crate::ViewportPresenter, v: layer_render::ViewState| -> Vec<u8> {
        pollster::block_on(pres.readback_rgba8(eng.backend(), v, [1.0; 4])).unwrap().bytes.to_vec()
    };

    let mut oil_orig = default_brush(DefaultBrushPreset::HogFlat);
    oil_orig.diameter = 260.0;
    oil_orig.flow = 0.8;
    oil_orig.stabilization.strength = 0.0;
    let mut oil_a = oil_orig.clone();
    oil_a.diameter = 110.0;
    oil_a.flow = 0.55;
    let mut oil_b = oil_orig.clone();
    oil_b.diameter = 512.0;
    oil_b.flow = 0.55;
    let points: Vec<[f32; 2]> = (0..=16).map(|i| [700.0 + i as f32 * 30.0, 512.0]).collect();

    let (base_doc, _) = make_doc();
    let ctrl_orig_pan11 = {
        let (mut p, mut e) = make_eng(base_doc.clone());
        let now = drive_until_settled(&mut e, 50_000_000);
        let mut pres = crate::ViewportPresenter::for_surface(
            e.backend(), wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb,
        ).unwrap();
        set_brush_with_contact(&mut e, oil_orig.clone(), DefaultBrushPreset::HogFlat as u32);
        push_stroke(&mut p, 100, &points);
        drive_until_settled(&mut e, now.max(1_000_000_000));
        display_at(&e, &mut pres, panned_view(11.0))
    };

    for with_a in [true, false] {
        let (mut p, mut e) = make_eng(base_doc.clone());
        let mut now = drive_until_settled(&mut e, 50_000_000);
        let mut pres = crate::ViewportPresenter::for_surface(
            e.backend(), wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb,
        ).unwrap();
        set_brush_with_contact(&mut e, oil_orig.clone(), DefaultBrushPreset::HogFlat as u32);
        push_captured_stroke(&mut p, &mut e, 100, &points);
        now = drive_until_settled(&mut e, now.max(1_000_000_000));

        if with_a {
            assert_eq!(e.preview_last_stroke(1, LiveBrushEdit::replace(oil_a.clone())), LiveEditSubmitResult::Accepted);
            pump_live_dabs(&mut e);
            now = drive_until_settled(&mut e, now);
        }
        assert_eq!(e.preview_last_stroke(1, LiveBrushEdit::replace(oil_b.clone())), LiveEditSubmitResult::Accepted);
        pump_live_dabs(&mut e);
        e.render_frame_at(now).unwrap();
        e.backend_mut().wait_idle().unwrap();
        now += 16_000_000;
        assert!(e.live_edit_work_pending());

        assert_eq!(e.settle_last_stroke(LiveBrushEdit::replace(oil_b.clone())), LiveEditSubmitResult::Accepted);
        let held_settle_job = e.take_live_edit_dab_job().expect("held settle dab job");
        assert!(held_settle_job.is_settle);

        e.set_view(panned_view(11.0), ViewTransform::IDENTITY);
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        loop {
            e.render_frame_at(now).unwrap();
            e.backend_mut().wait_idle().unwrap();
            now += 16_000_000;
            if !e.backend().frame_preparation_pending() { break; }
            assert!(std::time::Instant::now() < deadline, "the panned picture was not drawn within 15s");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_display_eq(
            &display_at(&e, &mut pres, panned_view(11.0)),
            &ctrl_orig_pan11,
            &format!("with_a={with_a}: pan while settle job held after cancelling split preview must show accepted stroke"),
        );

        let id = held_settle_job.id;
        assert!(e.complete_live_edit_dab_job(id, held_settle_job.run()));
        let mut settle_timings = Vec::new();
        for _ in 0..128 {
            now += 16_000_000;
            e.render_frame_at(now).unwrap();
            e.backend_mut().wait_idle().unwrap();
            let _ = e.backend_mut().poll_pending(panned_view(11.0));
            if let Some((cells, _, is_live)) = e.backend().take_paint_timing() {
                settle_timings.push((cells, is_live));
            }
            if !e.live_edit_settle_pending() && !e.live_edit_work_pending() && !e.backend().has_pending_submission() {
                break;
            }
        }
        if !with_a {
            assert!(settle_timings.len() > 1, "spatially split 512px wet settle must report timing on multiple steps: {settle_timings:?}");
            assert!(settle_timings.iter().all(|&(cells, is_live)| cells > 0 && !is_live), "settle timings must be non-zero ordinary work: {settle_timings:?}");
            assert!(
                settle_timings.iter().map(|&(c, _)| c).min().unwrap() < settle_timings[0].0,
                "deposit-only continuation step must report less work than pickup step: {settle_timings:?}"
            );
        }
    }

    {
        let mask_extent = [256u32, 256];
        let mut doc = Document::new(
            layer_core::authored::PortableId::random(),
            mask_extent[0],
            mask_extent[1],
            DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
        );
        let mut mask = layer_core::CoverageSnapshot::reveal_all(
            doc.artwork.coverage.next_handle(),
            mask_extent,
            [0; 2],
        );
        mask.source.default_coverage = 0.0;
        crate::layer_tests::placement::set_mask(&mut doc, mask);
        let mask_target = SourceTarget::Coverage(crate::layer_tests::placement::mask_snapshot(&doc).target);
        doc.working.target = Some(mask_target);

        let renderer = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let (mut p, c) = input_queue(256);
        let mut e = CanvasEngine::new(renderer, doc, c, view(mask_extent), ViewTransform::IDENTITY).unwrap();
        let mut now = drive_until_settled(&mut e, 50_000_000);
        let brush = dense_r3_brush(0.01);
        set_brush_with_contact(&mut e, brush.clone(), 1);
        let events = dense_r3_events(17, 32.0, |_| 1.0);
        for &ev in &events {
            p.push(ev).unwrap();
            e.capture_queued_contact(ev);
        }
        now = drive_until_settled(&mut e, now.max(1_000_000_000));
        let _ = e.backend().take_paint_timing();

        assert_eq!(e.preview_last_stroke(1, LiveBrushEdit::replace(brush)), LiveEditSubmitResult::Accepted);
        pump_live_dabs(&mut e);
        let mut mask_timings = Vec::new();
        for _ in 0..64 {
            now += 16_000_000;
            e.render_frame_at(now).unwrap();
            e.backend_mut().wait_idle().unwrap();
            let _ = e.backend_mut().poll_pending(view(mask_extent));
            if let Some((cells, _, is_live)) = e.backend().take_paint_timing() {
                mask_timings.push((cells, is_live));
            }
            if !e.live_edit_work_pending() && !e.backend().has_pending_submission() {
                break;
            }
        }
        assert!(!mask_timings.is_empty(), "filtered coverage mask preview must report adaptive timing");
        assert!(
            mask_timings.iter().all(|&(cells, is_live)| cells > 0 && is_live),
            "every filtered coverage mask preview step must report non-zero live work: {mask_timings:?}"
        );
    }
}

fn r5_doc(extent: [u32; 2]) -> (Document, SourceTarget) {
    let mut doc = Document::new(
        layer_core::authored::PortableId::random(),
        extent[0],
        extent[1],
        DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
    );
    doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let target = doc.working.target.unwrap();
    (doc, target)
}

fn r5_stroke(
    doc: &Document, brush: &BrushSnapshot, events: &[PenEvent], tip: Option<(&AssetId, &[u8])>, capture: bool,
) -> (InputProducer<PenEvent>, CanvasEngine<WgpuRasterizer>, u64) {
    let extent = doc.composition().size;
    let renderer = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let (mut producer, consumer) = input_queue(512);
    let mut engine = CanvasEngine::new(renderer, doc.clone(), consumer, view(extent), ViewTransform::IDENTITY).unwrap();
    if let Some((id, bytes)) = tip {
        let side = (bytes.len() as f32).sqrt() as u32;
        let image = HostImage { width: side, height: side, stride: side, format: PixelFormat::R8Unorm, bytes };
        engine.backend_mut().prepare_asset(id, image).unwrap();
    }
    let now = drive_until_settled(&mut engine, 50_000_000);
    set_brush_with_contact(&mut engine, brush.clone(), 1);
    for &ev in events {
        producer.push(ev).unwrap();
        if capture { engine.capture_queued_contact(ev); }
    }
    let now = drive_until_settled(&mut engine, now.max(1_000_000_000));
    (producer, engine, now)
}

fn r5_events(samples: usize, at: impl Fn(usize) -> ([f32; 2], f32, [f32; 2])) -> Vec<PenEvent> {
    dense_r3_events(samples, 0.0, |_| 1.0).into_iter().enumerate().map(|(i, mut ev)| {
        let ([x, y], pressure, tilt) = at(i);
        (ev.surface_position, ev.pressure, ev.tilt_radians) = (Point { x, y }, pressure, tilt);
        ev
    }).collect()
}

fn r5_live_pairs(engine: &mut CanvasEngine<WgpuRasterizer>, now: u64, edit: BrushSnapshot, settle: bool) -> (Vec<u64>, u64) {
    crate::test_support::take_stamp_submission_pairs();
    let accepted = if settle {
        engine.settle_last_stroke(LiveBrushEdit::replace(edit))
    } else {
        engine.preview_last_stroke(1, LiveBrushEdit::replace(edit))
    };
    assert_eq!(accepted, LiveEditSubmitResult::Accepted);
    let now = drive_until_settled(engine, now);
    (crate::test_support::take_stamp_submission_pairs(), now)
}

#[test]
fn live_edit_ordered_wet_split_keeps_each_wet_group_on_its_own_grid_and_slots_through_every_clip() {
    let (doc, target) = r5_doc([2048, 1024]);
    let mut oil = default_brush(DefaultBrushPreset::HogFlat);
    (oil.diameter, oil.flow, oil.hardness, oil.aspect) = (260.0, 0.55, 0.5, 1.0);
    oil.stabilization.strength = 0.0;
    oil.stabilization.filter = layer_core::InputFilter::Ordered;
    oil.tip = BrushTip::AnalyticEllipse;
    oil.wet_mix.blur = 0.3;
    oil.mappings = Arc::from([]);
    let sized = |diameter: f32| BrushSnapshot { diameter, ..oil.clone() };
    let events = r5_events(17, |i| ([700.0 + 30.0 * i as f32, 512.0], 0.85, [0.0; 2]));
    let (_fresh_input, fresh, _) = r5_stroke(&doc, &sized(1024.0), &events, None, false);
    let (_input, mut engine, now) = r5_stroke(&doc, &oil, &events, None, true);
    crate::test_support::take_stamp_submission_pairs();
    assert_eq!(engine.preview_last_stroke(1, LiveBrushEdit::replace(sized(512.0))), LiveEditSubmitResult::Accepted);
    render_live_frame(&mut engine, now);
    assert_eq!(engine.backend().stamp_frame_slot_mask(target, [3, 1]), Some(0xffff), "the first clip's pages cover the opening dab's ordered bounds");
    let now = drive_until_settled(&mut engine, now + 16_000_000);
    let preview = crate::test_support::take_stamp_submission_pairs();
    assert!(matches!(engine.live_edit_status(), LiveEditStatus::Ready { .. }), "{:?}", engine.live_edit_status());
    assert!(preview.len() > 1 && preview.iter().all(|&p| p <= layer_render::LIVE_EDIT_PREVIEW_PAIRS), "512 px clips {preview:?}");
    let (settle, _) = r5_live_pairs(&mut engine, now, sized(1024.0), true);
    assert!(settle.len() > 1 && settle.iter().all(|&p| p <= layer_render::MAX_STAMP_PAIRS_PER_SUBMISSION), "1024 px clips {settle:?}");
    assert_tiles_eq(&settled_tiles(&engine, target), &settled_tiles(&fresh, target), "1,024 px ordered wet settle matches a fresh stroke");
}

#[test]
fn live_edit_split_over_multiple_blocks_matches_single_block() {
    let (doc, target) = r5_doc([2048, 1024]);
    let mut oil = default_brush(DefaultBrushPreset::HogFlat);
    (oil.diameter, oil.flow, oil.hardness, oil.aspect) = (260.0, 0.55, 0.5, 1.0);
    oil.stabilization.strength = 0.0;
    oil.stabilization.filter = layer_core::InputFilter::Ordered;
    oil.tip = BrushTip::AnalyticEllipse;
    oil.wet_mix.blur = 0.3;
    oil.mappings = Arc::from([]);
    let sized = |diameter: f32| BrushSnapshot { diameter, ..oil.clone() };
    let events = r5_events(17, |i| ([700.0 + 30.0 * i as f32, 512.0], 0.85, [0.0; 2]));
    let (_fresh_input, fresh, _) = r5_stroke(&doc, &sized(1024.0), &events, None, false);
    let (_input, mut engine, now) = r5_stroke(&doc, &oil, &events, None, true);
    for mode in [
        super::pool::StorageMode::ColorHdr16,
        super::pool::StorageMode::ColorF32,
        super::pool::StorageMode::Scalar,
    ] {
        let b = engine.backend_mut();
        b.stamp.pools[mode.index()] = Some(super::pool::BlockPool::with_max_slots(
            &b.device,
            &b.raster_tiers.paint,
            mode,
            128,
        ));
    }
    crate::test_support::take_stamp_submission_pairs();
    assert_eq!(
        engine.settle_last_stroke(LiveBrushEdit::replace(sized(1024.0))),
        LiveEditSubmitResult::Accepted
    );
    let mut now = now;
    let mut max_blocks = 0usize;
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        render_live_frame(&mut engine, now);
        let blocks = engine
            .backend()
            .stamp
            .pools
            .iter()
            .flatten()
            .map(super::pool::BlockPool::block_count)
            .max()
            .unwrap_or(0);
        max_blocks = max_blocks.max(blocks);
        let _ = engine.poll_stamp_publication().unwrap();
        pump_live_dabs(&mut engine);
        now += 16_000_000;
        let idle = !engine.has_active_stroke()
            && !engine.has_pending_input()
            && !engine.has_pending_document_edits()
            && !engine.raster_backing_pending()
            && !engine.live_edit_settle_pending()
            && !engine.backend().has_pending_submission()
            && layer_render::CanvasRenderer::next_frame(engine.backend()) != layer_render::FrameDemand::Work
            && !matches!(engine.live_edit_status(), LiveEditStatus::PendingPublication);
        if idle {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let settle = crate::test_support::take_stamp_submission_pairs();
    assert!(settle.len() > 1, "expected split live edit settle, got {settle:?}");
    assert!(max_blocks >= 2, "expected split live edit across >= 2 blocks, got {max_blocks}");
    assert_tiles_eq(
        &settled_tiles(&engine, target),
        &settled_tiles(&fresh, target),
        "split live edit over multiple blocks matches single-block fresh stroke",
    );
}

#[test]
fn live_edit_ordered_wet_whole_group_steps_record_damage_from_the_ordered_bounds() {
    let (doc, target) = r5_doc([2048, 1024]);
    let mut oil = default_brush(DefaultBrushPreset::HogFlat);
    (oil.diameter, oil.flow, oil.hardness, oil.aspect) = (260.0, 0.8, 0.5, 1.0);
    oil.stabilization.strength = 0.0;
    oil.stabilization.filter = layer_core::InputFilter::Ordered;
    oil.tip = BrushTip::AnalyticEllipse;
    oil.wet_mix.blur = 0.3;
    oil.mappings = Arc::from([]);
    let events = r5_events(17, |i| ([700.0 + 30.0 * i as f32, 512.0], 0.85, [0.0; 2]));
    let (_input, mut engine, now) = r5_stroke(&doc, &oil, &events, None, true);
    let edit = BrushSnapshot { diameter: 116.0, flow: 0.7, ..oil.clone() };
    assert_eq!(engine.preview_last_stroke(1, LiveBrushEdit::replace(edit)), LiveEditSubmitResult::Accepted);
    render_live_frame(&mut engine, now);
    let mask = engine.backend().stamp_frame_slot_mask(target, [2, 1]).unwrap_or(0);
    assert_eq!(mask & 0xee00, 0xee00, "a whole wet group's pages cover the opening dab's ordered bounds: {mask:#06x}");
}

#[test]
fn live_edit_split_packs_dabs_once_per_edit_so_every_clip_rounds_like_a_fresh_stroke() {
    let (doc, target) = r5_doc([256, 256]);
    let mut brush = dense_r3_brush(0.001546);
    brush.rendering.anti_aliasing = false;
    brush.rendering.alpha_threshold = 0.5;
    brush.shape.tilt_gradation = 0.75;
    let events = r5_events(24, |i| {
        let tilt = if i >= 20 { [0.75, 0.0] } else { [0.0; 2] };
        ([29.0 + 6.0 * (i.min(16) % 2) as f32, 32.0 + 30.0 * i.saturating_sub(16) as f32], 1.0, tilt)
    });
    let (_fresh_input, fresh, _) = r5_stroke(&doc, &brush, &events, None, false);
    let fresh = settled_tiles(&fresh, target);
    assert_eq!(pixel_rgba8(&fresh, 32, 24)[3], 128);
    let (_input, mut engine, now) = r5_stroke(&doc, &brush, &events, None, true);
    let (settle, _) = r5_live_pairs(&mut engine, now, brush, true);
    assert!(settle.len() > 1, "the settle must split: {settle:?}");
    let edited = settled_tiles(&engine, target);
    assert_eq!(pixel_rgba8(&edited, 32, 24)[3], 128, "the first clip keeps the tilted stroke's flow precision");
    assert_tiles_eq(&edited, &fresh, "tilt-faded split settle matches a fresh stroke");
}

#[test]
fn live_edit_takes_the_planned_full_resolution_path_within_both_pair_limits() {
    let (doc, target) = r5_doc([256, 256]);
    let tip_id = AssetId::from("test:r5-pitch-two-mask");
    let mut mask = [0u8; 16];
    for i in [5, 6, 9, 10] { mask[i] = 255; }
    let mut masked = dense_r3_brush(0.001);
    masked.diameter = 8.0;
    masked.tip = BrushTip::Mask(tip_id.clone());
    masked.rendering.accumulation = BrushAccumulation::Max;
    masked.rendering.anti_aliasing = true;
    for (samples, settle) in [(53, false), (113, true)] {
        let events = r5_events(samples, |i| ([57.0 + (i % 2) as f32, 58.0], 1.0, [0.0; 2]));
        let (_fresh_input, fresh, _) = r5_stroke(&doc, &masked, &events, Some((&tip_id, &mask)), false);
        let (_input, mut engine, now) = r5_stroke(&doc, &masked, &events, Some((&tip_id, &mask)), true);
        let (pairs, _) = r5_live_pairs(&mut engine, now, masked.clone(), settle);
        let limit = if settle { layer_render::MAX_STAMP_PAIRS_PER_SUBMISSION } else { layer_render::LIVE_EDIT_PREVIEW_PAIRS };
        assert!(!pairs.is_empty() && pairs.iter().all(|&p| p <= limit), "pitch-two mask, {samples} samples: {pairs:?}");
        if settle {
            assert_tiles_eq(&settled_tiles(&engine, target), &settled_tiles(&fresh, target), "pitch-two mask settle matches a fresh stroke");
        }
    }

    let mut hairline = dense_r3_brush(0.3);
    hairline.diameter = 256.0;
    hairline.rendering.anti_aliasing = true;
    hairline.mappings = Arc::from([layer_core::BrushMapping { output_scale: 1.0, output_bias: 0.0, ..layer_core::BrushMapping::pressure_size() }]);
    let events = r5_events(241, |i| ([29.0 + (i % 2) as f32, 29.0], 1.0 / 128.0, [0.0; 2]));
    let (_input, mut engine, now) = r5_stroke(&doc, &hairline, &events, None, true);
    let mut half = view([256, 256]);
    half.document_to_surface = [0.5, 0.0, 0.0, 0.5, 0.0, 0.0];
    engine.set_view(half, ViewTransform { revision: 1, surface_to_document: [2.0, 0.0, 0.0, 2.0, 0.0, 0.0] });
    let (_, now) = r5_live_pairs(&mut engine, now, BrushSnapshot { diameter: 240.0, ..hairline.clone() }, false);
    let (pairs, _) = r5_live_pairs(&mut engine, now, hairline, false);
    assert!(!pairs.is_empty() && pairs.iter().all(|&p| p <= layer_render::LIVE_EDIT_PREVIEW_PAIRS), "50% zoom hairlines: {pairs:?}");
}

#[test]
fn astra_decision_check_follows_stroke_contact_replay_and_live_edit() {
    let grain_id = AssetId::from("test:astra-decision-follows-contact");
    let mut grain_bytes = vec![0u8; 64 * 64];
    for y in 0..64u32 {
        for x in 0..64u32 {
            let ridge = (x * 5 + y * 13) % 64;
            let blot = ((x ^ y.wrapping_mul(3)) & 15) == 0;
            grain_bytes[(y * 64 + x) as usize] = if blot { 0 } else { ((ridge * 4).min(255)) as u8 };
        }
    }

    let mut path = Vec::new();
    for i in 0..24 {
        let t = i as f32 / 23.0;
        let x = 140.0 + 220.0 * t;
        let y = 240.0 + 55.0 * (std::f32::consts::TAU * t).sin();
        path.push(([x, y], 0.25 + 0.7 * t));
    }
    for _ in 0..4 {
        path.push(([360.0, 240.0], 0.85));
    }
    for i in 1..=16 {
        let t = i as f32 / 16.0;
        let x = 360.0 - 150.0 * t;
        let y = 240.0 - 50.0 * (std::f32::consts::PI * t).sin();
        path.push(([x, y], 0.85 - 0.5 * t));
    }
    for i in 1..=12 {
        let t = i as f32 / 12.0;
        let x = 210.0 + 90.0 * t;
        let y = 240.0 + 60.0 * (t - 0.5);
        path.push(([x, y], 0.4 + 0.45 * t));
    }

    let make_events = |seq_base: u64| -> Vec<PenEvent> {
        let last = path.len() - 1;
        path.iter().enumerate().map(|(idx, &(pos, pressure))| PenEvent {
            device_id: 1,
            sequence: seq_base + idx as u64,
            timestamp_ns: (seq_base + idx as u64) * 8_000_000,
            view_revision: 0,
            surface_position: Point { x: pos[0], y: pos[1] },
            pressure,
            tilt_radians: [0.0; 2],
            twist_radians: 0.0,
            distance: 0.0,
            phase: if idx == 0 { PenPhase::Down } else if idx == last { PenPhase::Up } else { PenPhase::Move },
            tool: ToolKind::Pen,
            flags: SampleFlags::PRIMARY,
        }).collect()
    };

    let prepare = |engine: &mut CanvasEngine<WgpuRasterizer>| {
        engine.backend_mut().prepare_asset(
            &grain_id,
            HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes: &grain_bytes },
        ).unwrap();
    };

    let tile_max_diff = |a: &BTreeMap<TileKey, Vec<u8>>, b: &BTreeMap<TileKey, Vec<u8>>| -> u8 {
        assert_eq!(a.keys().collect::<Vec<_>>(), b.keys().collect::<Vec<_>>(), "touched tile keys must match");
        a.iter().map(|(k, va)| {
            va.iter().zip(&b[k]).map(|(&x, &y)| x.abs_diff(y)).max().unwrap_or(0)
        }).max().unwrap_or(0)
    };

    for (wet, paper_tooth) in [(false, 0.0_f32), (true, 0.0), (false, 0.65), (true, 0.65)] {
        let mut brush = if wet {
            default_brush(DefaultBrushPreset::Spotter)
        } else {
            dry_brush(48.0, 0.82, 1.0)
        };
        brush.diameter = 48.0;
        brush.flow = 0.85;
        brush.opacity = 1.0;
        brush.spacing = 0.08;
        brush.stabilization.strength = 0.0;
        brush.taper.mode = layer_core::TaperMode::Off;
        brush.rendering.accumulation = BrushAccumulation::Flow;
        brush.shape.follow_direction = 1.0;
        brush.shape.size_jitter = 0.12;
        brush.path.jitter_across = 0.08;
        brush.grain = Some(BrushGrain {
            texture: Some(grain_id.clone()),
            placement: GrainPlacement::FollowsStroke,
            mode: GrainBlendMode::Contact,
            contact_fill: 1.0,
            interior_streaks: 0.12,
            edge_softness: 0.1,
            texture_width: 1.4,
            spread_with_pressure: 0.8,
            repeat_length: 8.0,
            start_at_stroke_start: false,
            repeat_across: false,
            gaps_stay_empty: false,
            contact_gain: 1.4,
            contact_contrast: 1.2,
            contact_rim_relief: 0.25,
            contact_rim_fade: 0.15,
            paper_tooth,
            ..BrushGrain::default()
        });
        brush.mappings = Arc::from([
            layer_core::BrushMapping {
                sensor: layer_core::BrushSensor::Pressure,
                target: layer_core::BrushTarget::Diameter,
                combine: layer_core::BrushCombine::Multiply,
                input_min: 0.0,
                input_max: 1.0,
                output_scale: 0.6,
                output_bias: 0.5,
                curve: layer_core::BrushCurve::LINEAR, rule: None,
            },
            layer_core::BrushMapping {
                sensor: layer_core::BrushSensor::StrokeDiameters,
                target: layer_core::BrushTarget::GrainFillGaps,
                combine: layer_core::BrushCombine::Multiply,
                input_min: 0.0,
                input_max: 10.0,
                output_scale: -0.5,
                output_bias: 1.0,
                curve: layer_core::BrushCurve::LINEAR, rule: None,
            },
        ]);

        let events = make_events(500);
        let (base_doc, target) = base_document_with_underpaint(SampleDepth::U8);

        let (mut p_whole, mut e_whole) = make_engine(base_doc.clone());
        prepare(&mut e_whole);
        set_brush_with_contact(&mut e_whole, brush.clone(), 42);
        for &ev in &events {
            p_whole.push(ev).unwrap();
            e_whole.capture_queued_contact(ev);
        }
        let now = drive_until_settled(&mut e_whole, 5_000_000_000);
        let whole_tiles = settled_tiles(&e_whole, target);

        let (mut p_split, mut e_split) = make_engine(base_doc.clone());
        prepare(&mut e_split);
        set_brush_with_contact(&mut e_split, brush.clone(), 42);
        let mut t_ns = 5_000_000_000u64;
        for chunk in events.chunks(5) {
            for &ev in chunk {
                p_split.push(ev).unwrap();
            }
            render_live_frame(&mut e_split, t_ns);
            t_ns += 16_000_000;
        }
        let _ = drive_until_settled(&mut e_split, t_ns);
        let split_tiles = settled_tiles(&e_split, target);
        assert!(tile_max_diff(&whole_tiles, &split_tiles) <= 1, "wet={wet} pt={paper_tooth}: whole vs split exceeded 1 LSB");

        assert_eq!(e_whole.preview_last_stroke(1, LiveBrushEdit::replace(brush.clone())), LiveEditSubmitResult::Accepted);
        let now = drive_until_settled(&mut e_whole, now);
        let preview_px = crate::test_support::canonical_pixels(e_whole.backend_mut());
        assert_eq!(e_whole.settle_last_stroke(LiveBrushEdit::replace(brush.clone())), LiveEditSubmitResult::Accepted);
        let _ = drive_until_settled(&mut e_whole, now);
        let settled_px = crate::test_support::canonical_pixels(e_whole.backend_mut());
        let live_edit_tiles = settled_tiles(&e_whole, target);
        assert!(tile_max_diff(&whole_tiles, &live_edit_tiles) <= 1, "wet={wet} pt={paper_tooth}: unchanged Update last stroke drifted");
        let max_prev_diff = preview_px.iter().zip(&settled_px)
            .flat_map(|(a, b)| a.iter().zip(b).map(|(x, y)| (x - y).abs()))
            .fold(0.0_f32, f32::max);
        assert!(max_prev_diff <= 0.02, "wet={wet} pt={paper_tooth}: preview vs commit max diff {max_prev_diff}");

        let (mut p_rec, mut e_rec) = make_engine(base_doc.clone());
        prepare(&mut e_rec);
        set_brush_with_contact(&mut e_rec, brush.clone(), 42);
        let mut r_ns = 5_000_000_000u64;
        let split_at = events.len() / 2;
        for (i, &ev) in events.iter().enumerate() {
            p_rec.push(ev).unwrap();
            if i == split_at {
                render_live_frame(&mut e_rec, r_ns);
                r_ns += 16_000_000;
                e_rec.recover_failed_rasters().unwrap();
            } else if i % 6 == 5 {
                render_live_frame(&mut e_rec, r_ns);
                r_ns += 16_000_000;
            }
        }
        let _ = drive_until_settled(&mut e_rec, r_ns);
        let recovered_tiles = settled_tiles(&e_rec, target);
        assert!(tile_max_diff(&whole_tiles, &recovered_tiles) <= 1, "wet={wet} pt={paper_tooth}: recovered prefix replay drifted");
    }
}

#[test]
fn live_edit_wet_multiply_new_strength_matches_fresh_stroke() {
    use layer_core::{BrushBlendMode, BrushWetMix, ColorMixSpace};

    let (base_doc, target) = base_document_with_underpaint(SampleDepth::U8);
    let mut initial = dry_brush(48.0, 1.0, 1.0);
    initial.color_rgba_linear = [0.2, 0.45, 0.85, 1.0];
    initial.flow = 0.8;
    initial.spacing = 0.15;
    initial.rendering.accumulation = BrushAccumulation::Flow;
    initial.rendering.blend_mode = BrushBlendMode::Multiply;
    initial.wet_mix = BrushWetMix {
        dilution: 0.5,
        pull: 0.7,
        attack: 1.0,
        charge: 1.0,
        mix_space: ColorMixSpace::LinearRgb,
        ..Default::default()
    };
    let mut edited = initial.clone();
    edited.opacity = 0.4;

    let points = [[180.0, 210.0], [260.0, 220.0], [340.0, 235.0], [420.0, 255.0]];

    let (mut p_edit, mut e_edit) = make_engine(base_doc.clone());
    set_brush_with_contact(&mut e_edit, initial.clone(), 77);
    push_captured_stroke(&mut p_edit, &mut e_edit, 100, &points);
    let now = drive_until_settled(&mut e_edit, 5_000_000_000);
    assert_eq!(
        e_edit.preview_last_stroke(1, LiveBrushEdit::replace(edited.clone())),
        LiveEditSubmitResult::Accepted
    );
    let now = drive_until_settled(&mut e_edit, now);
    let preview_px = crate::test_support::canonical_pixels(e_edit.backend_mut());
    assert_eq!(
        e_edit.settle_last_stroke(LiveBrushEdit::replace(edited.clone())),
        LiveEditSubmitResult::Accepted
    );
    let _ = drive_until_settled(&mut e_edit, now);
    let settled_px = crate::test_support::canonical_pixels(e_edit.backend_mut());
    let edited_tiles = settled_tiles(&e_edit, target);

    let (mut p_fresh, mut e_fresh) = make_engine(base_doc);
    set_brush_with_contact(&mut e_fresh, edited, 77);
    push_captured_stroke(&mut p_fresh, &mut e_fresh, 100, &points);
    let _ = drive_until_settled(&mut e_fresh, 5_000_000_000);
    let fresh_tiles = settled_tiles(&e_fresh, target);

    assert_tiles_eq(
        &edited_tiles,
        &fresh_tiles,
        "live-edited wet Multiply stroke at new Strength",
    );
    let prev_diff = preview_px
        .iter()
        .zip(&settled_px)
        .flat_map(|(a, b)| a.iter().zip(b).map(|(x, y)| (x - y).abs()))
        .fold(0.0_f32, f32::max);
    assert!(
        prev_diff <= 0.01,
        "live-edit preview vs settled wet Multiply mismatch: {prev_diff}"
    );
}

#[test]
fn live_edit_mix_as_one_matches_fresh_stroke() {
    use layer_core::{BrushWetMix, ColorMixSpace};

    let (base_doc, target) = base_document_with_underpaint(SampleDepth::U8);
    let mut initial = dry_brush(48.0, 1.0, 1.0);
    initial.color_rgba_linear = [0.05, 0.2, 0.8, 1.0];
    initial.flow = 1.0;
    initial.spacing = 0.08;
    initial.rendering.accumulation = BrushAccumulation::Flow;
    initial.wet_mix = BrushWetMix {
        charge: 0.25,
        dilution: 0.5,
        pull: 0.75,
        mix_space: ColorMixSpace::Classic,
        mix_as_one: true,
        ..Default::default()
    };
    let mut edited = initial.clone();
    edited.diameter = 64.0;
    edited.wet_mix.charge = 0.6;
    edited.wet_mix.dilution = 0.25;
    edited.wet_mix.pull = 0.5;
    edited.opacity = 0.85;

    let points = [[180.0, 210.0], [260.0, 220.0], [340.0, 235.0], [420.0, 255.0]];

    let (mut p_edit, mut e_edit) = make_engine(base_doc.clone());
    set_brush_with_contact(&mut e_edit, initial, 78);
    push_captured_stroke(&mut p_edit, &mut e_edit, 100, &points);
    let now = drive_until_settled(&mut e_edit, 5_000_000_000);
    assert_eq!(
        e_edit.preview_last_stroke(1, LiveBrushEdit::replace(edited.clone())),
        LiveEditSubmitResult::Accepted
    );
    let now = drive_until_settled(&mut e_edit, now);
    let preview_px = crate::test_support::canonical_pixels(e_edit.backend_mut());
    assert_eq!(
        e_edit.settle_last_stroke(LiveBrushEdit::replace(edited.clone())),
        LiveEditSubmitResult::Accepted
    );
    let _ = drive_until_settled(&mut e_edit, now);
    let settled_px = crate::test_support::canonical_pixels(e_edit.backend_mut());
    let edited_tiles = settled_tiles(&e_edit, target);

    let (mut p_fresh, mut e_fresh) = make_engine(base_doc);
    set_brush_with_contact(&mut e_fresh, edited, 78);
    push_captured_stroke(&mut p_fresh, &mut e_fresh, 100, &points);
    let _ = drive_until_settled(&mut e_fresh, 5_000_000_000);
    let fresh_tiles = settled_tiles(&e_fresh, target);

    assert_tiles_eq(&edited_tiles, &fresh_tiles, "live-edited mix_as_one stroke");
    let prev_diff = preview_px
        .iter()
        .zip(&settled_px)
        .flat_map(|(a, b)| a.iter().zip(b).map(|(x, y)| (x - y).abs()))
        .fold(0.0_f32, f32::max);
    assert!(prev_diff <= 0.01, "live-edit preview vs settled mix_as_one mismatch: {prev_diff}");
}

#[test]
fn live_edit_mix_as_one_narrow_picture_tip_uses_sub_range_and_matches_fresh_stroke() {
    use layer_core::{AssetId, BrushTip, BrushWetMix, ColorMixSpace};

    let (base_doc, target) = base_document_with_underpaint(SampleDepth::U8);
    let tip_id = AssetId::from("test:mix-one-narrow-300");
    let mut mask = vec![0u8; 256 * 256];
    for y in 0..256 {
        for x in 112..144 {
            mask[y * 256 + x] = 240;
        }
    }
    let mut initial = dry_brush(300.0, 1.0, 1.0);
    initial.tip = BrushTip::Mask(tip_id.clone());
    initial.color_rgba_linear = [0.05, 0.25, 0.85, 1.0];
    initial.flow = 0.65;
    initial.spacing = 0.005;
    initial.rendering.accumulation = BrushAccumulation::Flow;
    initial.wet_mix = BrushWetMix {
        charge: 0.35,
        dilution: 0.45,
        pull: 0.85,
        mix_space: ColorMixSpace::Classic,
        mix_as_one: true,
        ..Default::default()
    };
    let mut edited = initial.clone();
    edited.wet_mix.charge = 0.55;
    edited.wet_mix.dilution = 0.3;

    let points = [[220.0, 220.0], [240.0, 220.0], [260.0, 220.0], [280.0, 220.0]];

    let (mut p_edit, mut e_edit) = make_engine(base_doc.clone());
    e_edit.backend_mut().upload_mask(&tip_id, 256, 256, 256, &mask).unwrap();
    set_brush_with_contact(&mut e_edit, initial, 79);
    push_captured_stroke(&mut p_edit, &mut e_edit, 100, &points);
    let now = drive_until_settled(&mut e_edit, 5_000_000_000);

    let mut check_style = DabStyle::for_brush(&edited, StrokeTool::Brush);
    check_style.tip_bounds = check_style.ink_bounds(|id| e_edit.backend().tip_bounds(id));
    assert_eq!(check_style.tip_bounds.len(), 1);
    let extent = EXTENT;
    let sample_dabs: Vec<layer_render::Dab> = (0..32)
        .map(|i| layer_render::Dab {
            dilution: edited.wet_mix.dilution,
            material: [0.0, edited.wet_mix.pull, edited.wet_mix.charge, 0.0],
            contact: [1.0, 0.0, i as f32 * 0.005, 1.0],
            ..super::tests::make_dab([220.0 + i as f32 * 1.5, 220.0], 150.0, edited.color_rgba_linear, edited.flow, 1.0)
        })
        .collect();
    let check_batch = layer_render::DabBatch {
        preview_end: None, stroke_id: layer_core::StrokeId::transient(1), target, kind: layer_render::DabBatchKind::Preview,
        stroke_start: true, stroke_end: true, held_preview: false, first_dab: 0, dab_count: sample_dabs.len() as u32,
        first_stroke_dab: 0, style: check_style, damage: layer_core::Rect::from_extent(extent),
    };
    let plan = layer_render::stamp_step_plan(
        &check_batch, &sample_dabs, extent, 0, None,
        layer_render::LIVE_EDIT_PREVIEW_PAIRS, layer_render::LIVE_EDIT_PREVIEW_PAIRS,
    );
    assert!(plan.sub_range.is_some(), "narrow 300px picture tip must trigger sub_range under LIVE_EDIT_PREVIEW_PAIRS");

    assert_eq!(
        e_edit.preview_last_stroke(1, LiveBrushEdit::replace(edited.clone())),
        LiveEditSubmitResult::Accepted
    );
    let now = drive_until_settled(&mut e_edit, now);
    let preview_px = crate::test_support::canonical_pixels(e_edit.backend_mut());
    assert_eq!(
        e_edit.settle_last_stroke(LiveBrushEdit::replace(edited.clone())),
        LiveEditSubmitResult::Accepted
    );
    let _ = drive_until_settled(&mut e_edit, now);
    let settled_px = crate::test_support::canonical_pixels(e_edit.backend_mut());

    let (mut p_fresh, mut e_fresh) = make_engine(base_doc);
    e_fresh.backend_mut().upload_mask(&tip_id, 256, 256, 256, &mask).unwrap();
    set_brush_with_contact(&mut e_fresh, edited, 79);
    push_captured_stroke(&mut p_fresh, &mut e_fresh, 100, &points);
    let _ = drive_until_settled(&mut e_fresh, 5_000_000_000);
    let fresh_px = crate::test_support::canonical_pixels(e_fresh.backend_mut());

    let max_u8 = |a: &[[f32; 4]], b: &[[f32; 4]]| {
        a.iter().zip(b).map(|(&p, &q)| {
            let (pu, qu) = (super::tests::premul_srgb_u8(p), super::tests::premul_srgb_u8(q));
            (0..4).map(|c| pu[c].abs_diff(qu[c])).max().unwrap_or(0)
        }).max().unwrap_or(0)
    };
    let settled_diff = max_u8(&settled_px, &fresh_px);
    let preview_diff = max_u8(&preview_px, &fresh_px);
    assert!(
        settled_diff <= 1 && preview_diff <= 1,
        "narrow 300px live-edit mismatch: settled={settled_diff}/255 preview={preview_diff}/255"
    );
}

#[test]
fn live_edit_mix_as_one_pairs_match_frame_cuts_and_committed_at_512_px() {
    use layer_core::{AssetId, BrushTip, BrushWetMix, ColorMixSpace};

    let (base_doc, target) = base_document_with_underpaint(SampleDepth::U8);
    let tip_id = AssetId::from("test:mix-one-pairs-512");
    let mut mask = vec![0u8; 128 * 128];
    for y in 4..124 {
        for x in 32..96 {
            mask[y * 128 + x] = 230;
        }
    }
    let mut brush = dry_brush(512.0, 1.0, 1.0);
    brush.tip = BrushTip::Mask(tip_id.clone());
    brush.color_rgba_linear = [0.05, 0.25, 0.85, 1.0];
    brush.flow = 0.85;
    brush.spacing = 0.005;
    brush.shape.follow_direction = 1.0;
    brush.rendering.accumulation = BrushAccumulation::Flow;
    brush.wet_mix = BrushWetMix {
        charge: 0.09, dilution: 0.67, pull: 0.8333, mix_space: ColorMixSpace::Classic, mix_as_one: true, ..Default::default()
    };
    let points = [[140.0, 260.0], [180.0, 260.0], [220.0, 260.0], [260.0, 260.0], [285.0, 300.0], [310.0, 340.0]];

    let run_cut = |cuts: &[usize]| {
        let (mut p, mut e) = make_engine(base_doc.clone());
        e.backend_mut().upload_mask(&tip_id, 128, 128, 128, &mask).unwrap();
        set_brush_with_contact(&mut e, brush.clone(), 80);
        let mut cursor = 0usize;
        let last = points.len() - 1;
        for &count in cuts {
            let end = (cursor + count).min(points.len());
            for (idx, pos) in points[cursor..end].iter().enumerate() {
                let gi = cursor + idx;
                let phase = if gi == 0 { PenPhase::Down } else if gi == last { PenPhase::Up } else { PenPhase::Move };
                let ts = (100 + gi as u64) * 10_000_000;
                let ev = PenEvent {
                    device_id: 1, sequence: 100 + gi as u64, timestamp_ns: ts, view_revision: 0,
                    surface_position: Point { x: pos[0], y: pos[1] }, pressure: 1.0,
                    tilt_radians: [0.0; 2], twist_radians: 0.0, distance: 0.0,
                    phase, tool: ToolKind::Pen, flags: SampleFlags::PRIMARY,
                };
                p.push(ev).unwrap();
                e.capture_queued_contact(ev);
            }
            cursor = end;
            render_live_frame(&mut e, (100 + cursor as u64) * 10_000_000);
        }
        let now = drive_until_settled(&mut e, 5_000_000_000);
        let live_tiles = settled_tiles(&e, target);
        assert_eq!(e.settle_last_stroke(LiveBrushEdit::replace(brush.clone())), LiveEditSubmitResult::Accepted);
        let _ = drive_until_settled(&mut e, now);
        let committed_tiles = settled_tiles(&e, target);
        (live_tiles, committed_tiles)
    };

    let (live_a, committed_a) = run_cut(&[1, 1, 1, 1, 1, 1]);
    let (live_b, committed_b) = run_cut(&[2, 3, 1]);
    let (live_whole, _) = run_cut(&[6]);
    assert_tiles_eq(&committed_a, &committed_b, "512px K01 committed cuts");
    let max_tile_diff = |a: &BTreeMap<TileKey, Vec<u8>>, b: &BTreeMap<TileKey, Vec<u8>>| {
        assert_eq!(a.keys().collect::<Vec<_>>(), b.keys().collect::<Vec<_>>());
        a.iter().map(|(k, va)| va.iter().zip(&b[k]).map(|(&x, &y)| x.abs_diff(y)).max().unwrap_or(0)).max().unwrap_or(0)
    };
    assert!(max_tile_diff(&live_a, &committed_a) <= 1, "512px K01 live vs committed");
    assert!(max_tile_diff(&live_a, &live_b) <= 1, "512px K01 uneven frame cuts");
    assert!(max_tile_diff(&live_a, &live_whole) <= 1, "512px K01 frame-by-frame vs whole");
}

#[test]
fn pen_wet_and_stamp_strokes_match_inline_and_in_steps() {
    let points = [[180.0, 220.0], [270.0, 250.0], [350.0, 230.0]];
    let (base_doc, target) = base_document_with_underpaint(SampleDepth::U8);
    for (name, preset) in [("pen", DefaultBrushPreset::GPen), ("wet", DefaultBrushPreset::WatercolorWash), ("stamp", DefaultBrushPreset::Paintbrush), ("mix_as_one", DefaultBrushPreset::Paintbrush)] {
        let mut brush = default_brush(preset);
        (brush.diameter, brush.color_rgba_linear) = (40.0, [0.05, 0.85, 0.15, 1.0]);
        (brush.stabilization.strength, brush.taper.mode) = (0.0, layer_core::TaperMode::Off);
        if name == "mix_as_one" {
            (brush.diameter, brush.spacing, brush.grain, brush.rendering.accumulation) = (280.0, 0.01, None, BrushAccumulation::Flow);
            brush.wet_mix = layer_core::BrushWetMix { charge: 0.4, dilution: 0.4, pull: 0.75, mix_as_one: true, ..Default::default() };
        }
        let (mut producer, mut engine) = make_engine(base_doc.clone());
        let mut now = drive_until_settled(&mut engine, 100_000_000);
        engine.set_brush(brush).unwrap();
        let before = crate::test_support::canonical_pixels(engine.backend_mut());

        let finish = |engine: &mut CanvasEngine<WgpuRasterizer>, mut frames: Option<&mut Vec<Vec<[f32; 4]>>>| {
            let deadline = std::time::Instant::now() + Duration::from_secs(15);
            while engine.backend().settling.is_some() || engine.raster_backing_pending() {
                assert!(std::time::Instant::now() < deadline, "{name}: stroke did not settle");
                engine.backend_mut().poll_pending(view(EXTENT)).unwrap();
                engine.backend_mut().wait_idle().unwrap();
                let _ = engine.poll_stamp_publication().unwrap();
                engine.poll_completed_stroke();
                if let Some(out) = frames.as_deref_mut() { out.push(crate::test_support::canonical_pixels(engine.backend_mut())); }
            }
        };

        let paint = |producer: &mut InputProducer<PenEvent>, engine: &mut CanvasEngine<WgpuRasterizer>, now: &mut u64, seq: u64, expect_steps: bool| {
            if !expect_steps {
                engine.backend_mut().frame_pace.pin_finish_cost(crate::frame_pace::FinishKind::StampMerge, 0.001);
                engine.backend_mut().frame_pace.pin_finish_cost(crate::frame_pace::FinishKind::NativeCapture, 0.001);
            }
            push_captured_stroke(producer, engine, seq, &points);
            *now = (*now).max((seq + points.len() as u64) * 10_000_000 + 16_000_000);
            let before_sub = engine.backend().metrics().submissions;
            let deadline = std::time::Instant::now() + Duration::from_secs(15);
            while engine.backend().metrics().submissions == before_sub || engine.has_active_stroke() {
                assert!(std::time::Instant::now() < deadline, "{name}: stroke did not submit");
                if !expect_steps {
                    engine.backend_mut().wait_idle().unwrap();
                }
                engine.render_frame_at(*now).unwrap();
                *now += 16_000_000;
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(engine.backend().settling.is_some(), expect_steps, "{name}: settling={expect_steps}");
            let mut frames = vec![crate::test_support::canonical_pixels(engine.backend_mut())];
            finish(engine, Some(&mut frames));
            (frames, settled_tiles(engine, target))
        };

        let (stepped_frames, stepped_tiles) = paint(&mut producer, &mut engine, &mut now, 100, true);
        loop {
            match engine.undo() {
                Ok(true) => break,
                Err(layer_core::DocumentError::InvalidLayerOperation(_)) => {
                    engine.render_frame_at(now).unwrap();
                    now += 16_000_000;
                    finish(&mut engine, None);
                    engine.settle_wet().unwrap();
                }
                other => panic!("{name}: undo failed: {other:?}"),
            }
        }
        now = drive_until_settled(&mut engine, now);
        assert!(crate::test_support::canonical_pixels(engine.backend_mut()) == before, "{name}: undo restores picture");

        let (inline_frames, inline_tiles) = paint(&mut producer, &mut engine, &mut now, 200, false);
        let final_picture = inline_frames.last().unwrap();
        assert!(final_picture != &before, "{name}: stroke painted");
        assert_tiles_eq(&stepped_tiles, &inline_tiles, name);
        assert!(stepped_frames.last().unwrap() == final_picture, "{name}: final picture differs");
        assert!(stepped_frames.len() >= 2, "{name}: stepped run needs intermediate pictures");
        for (idx, frame) in stepped_frames.iter().enumerate() {
            let err = crate::test_support::max_error(frame, final_picture);
            assert!(err <= 0.004, "{name}: step {idx} max linear diff {err:.6} > 0.004");
        }
    }
}

#[test]
fn live_edit_profiled_dry_color_split_full_tiled_reduced_restyle_undo_redo_reopen() {
    let extent = [768u32, 512];
    let red = [0.9, 0.15, 0.1, 1.0];
    let blue = [0.1, 0.25, 0.9, 1.0];
    let green = [0.1, 0.85, 0.2, 1.0];
    let make_doc = || {
        let mut doc = Document::new(
            layer_core::authored::PortableId::random(),
            extent[0],
            extent[1],
            DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
        );
        doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().color =
            DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
        let t = doc.working.target.unwrap();
        (doc, t)
    };
    let make_eng = |d: Document| {
        let renderer = WgpuRasterizer::new_native_headless(d.composition().color).unwrap();
        let (p, c) = input_queue(256);
        let e = CanvasEngine::new(renderer, d, c, view(extent), ViewTransform::IDENTITY).unwrap();
        (p, e)
    };

    let mut brush = dry_brush(24.0, 0.8, 1.0);
    brush.color_rgba_linear = red;
    brush.flow = 0.8;
    brush.spacing = 0.25;
    brush.rendering.accumulation = BrushAccumulation::Flow;
    brush.stabilization.strength = 0.0;
    brush.taper.mode = layer_core::TaperMode::Off;

    let stroke_events = || {
        let pts = [
            (PenPhase::Down, 48.0f32, 96.0, None),
            (PenPhase::Move, 180.0, 96.0, None),
            (PenPhase::Move, 240.0, 96.0, None),
            (PenPhase::Move, 280.0, 96.0, Some(blue)),
            (PenPhase::Move, 600.0, 96.0, None),
            (PenPhase::Move, 120.0, 96.0, None),
            (PenPhase::Up, 96.0, 96.0, None),
        ];
        pts.into_iter().enumerate().map(|(i, (phase, x, y, col))| {
            let ev = PenEvent {
                device_id: 1,
                sequence: i as u64 + 1,
                timestamp_ns: (i as u64 + 1) * 16_000_000,
                view_revision: 0,
                surface_position: Point { x, y },
                pressure: 0.9,
                tilt_radians: [0.0; 2],
                twist_radians: 0.0,
                distance: 0.0,
                phase,
                tool: ToolKind::Pen,
                flags: SampleFlags::PRIMARY,
            };
            (ev, col)
        }).collect::<Vec<_>>()
    };

    let (doc, target) = make_doc();
    let (mut p, mut e) = make_eng(doc);
    let mut now = drive_until_settled(&mut e, 50_000_000);
    let mut pres = crate::ViewportPresenter::for_surface(
        e.backend(), wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb,
    ).unwrap();
    set_brush_with_contact(&mut e, brush.clone(), 1);
    for (ev, col) in stroke_events() {
        p.push(ev).unwrap();
        e.capture_queued_contact(ev);
        if let Some(c) = col {
            e.queue_ink_change(ev, layer_core::StrokeInk { color: c, ..layer_core::StrokeInk::from_brush(&brush) });
        }
    }
    now = drive_until_settled(&mut e, now.max(1_000_000_000));
    let live_tiles = settled_tiles(&e, target);
    let live_disp = display_bytes(&e, &mut pres, extent);

    let accepted = e.live_edit_accepted_brush().unwrap().clone();
    assert_eq!(accepted.color_rgba_linear, blue);
    assert_eq!(e.preview_last_stroke(1, LiveBrushEdit::replace(accepted.clone())), LiveEditSubmitResult::Accepted);
    pump_live_dabs(&mut e);
    now = drive_until_settled(&mut e, now);
    let preview_disp = display_bytes(&e, &mut pres, extent);
    let prev_diff = preview_disp.iter().zip(&live_disp).map(|(&a, &b)| a.abs_diff(b)).max().unwrap_or(0);
    assert!(prev_diff <= 1, "profiled transient preview within <=1 code of live, got {prev_diff}");

    assert_eq!(e.settle_last_stroke(LiveBrushEdit::replace(accepted.clone())), LiveEditSubmitResult::Accepted);
    pump_live_dabs(&mut e);
    now = drive_until_settled(&mut e, now);
    let identity_tiles = settled_tiles(&e, target);
    let id_max_diff = live_tiles.iter().map(|(k, va)| {
        va.iter().zip(&identity_tiles[k]).map(|(&a, &b)| a.abs_diff(b)).max().unwrap_or(0)
    }).max().unwrap_or(0);
    assert!(id_max_diff <= 1, "identity settlement matches live within <=1 code on converted pages, got {id_max_diff}");

    assert_eq!(e.settle_last_stroke(LiveBrushEdit::ink_color(false, [green[0], green[1], green[2]])), LiveEditSubmitResult::Accepted);
    pump_live_dabs(&mut e);
    now = drive_until_settled(&mut e, now);
    let shifted_tiles = settled_tiles(&e, target);
    assert_ne!(shifted_tiles, identity_tiles, "color shift repaints stroke");

    assert!(e.undo().unwrap());
    now = drive_until_settled(&mut e, now);
    assert!(settled_tiles(&e, target).is_empty(), "single undo clears profiled stroke");
    assert!(e.redo().unwrap());
    let _ = drive_until_settled(&mut e, now);
    assert_tiles_eq(&settled_tiles(&e, target), &shifted_tiles, "redo restores shifted profiled stroke");

    let cancelled = std::sync::atomic::AtomicBool::new(false);
    let capture = e.capture_artwork(1).unwrap();
    let prepared = layer_core::package::codec::PreparedPackage::prepare(&capture, None, &cancelled).unwrap();
    let mut saved = Vec::new();
    prepared.write(&mut saved, &cancelled).unwrap();
    let backing = layer_core::package::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(saved))).unwrap();
    let layer_core::package::codec::OpenOutcome::Candidate { artwork, .. } = layer_core::package::codec::open(backing, layer_core::ProjectLimits::default(), &cancelled).unwrap() else {
        panic!("expected editable package");
    };
    let reopened = Document::from_artwork(artwork).unwrap();
    let re_target = reopened.scene().order().iter().copied().find_map(|h| reopened.scene().source_target(h)).unwrap();
    let (_, mut re_eng) = make_eng(reopened);
    let _ = drive_until_settled(&mut re_eng, 50_000_000);
    assert_tiles_eq(&settled_tiles(&re_eng, re_target), &shifted_tiles, "reopened document preserves profiled stroke");

    let (doc_r, target_r) = make_doc();
    let tip_id = AssetId::from("test:live-edit-reduced-tip");
    let tip_side = 32u32;
    let tip_bytes: Vec<u8> = (0..tip_side * tip_side).map(|i| {
        let x = ((i % tip_side) as f32 + 0.5) / tip_side as f32 * 2.0 - 1.0;
        let y = ((i / tip_side) as f32 + 0.5) / tip_side as f32 * 2.0 - 1.0;
        let t = 1.0 - (x * x + y * y).min(1.0);
        ((t * t * t).clamp(0.0, 1.0) * 255.0).round() as u8
    }).collect();
    let prepare_tip = |r: &mut WgpuRasterizer| {
        r.prepare_asset(&tip_id, HostImage { width: tip_side, height: tip_side, stride: tip_side, format: PixelFormat::R8Unorm, bytes: &tip_bytes }).unwrap();
    };
    let mut r_render = WgpuRasterizer::new_native_headless(doc_r.composition().color).unwrap();
    prepare_tip(&mut r_render);
    let mut r_brush = dry_brush(192.0, 0.0, 1.0);
    r_brush.tip = BrushTip::Mask(tip_id.clone());
    r_brush.rendering.accumulation = BrushAccumulation::Flow;
    let r_style = DabStyle::for_brush(&r_brush, StrokeTool::Brush);
    let make_b = |id: u64, start: bool, st: DabStyle| layer_render::DabBatch {
        stroke_id: layer_core::StrokeId(id),
        target: target_r,
        kind: layer_render::DabBatchKind::Persistent,
        stroke_start: start,
        stroke_end: false,
        held_preview: false,
        preview_end: None,
        first_dab: 0,
        dab_count: 2,
        first_stroke_dab: 0,
        style: st,
        damage: layer_core::Rect::from_extent(extent),
    };
    let red_d = super::tests::make_dab([128.0, 128.0], 96.0, red, 0.025, 0.8);
    let mut blue_d = super::tests::make_dab([640.0, 128.0], 96.0, blue, 0.5, 0.8);
    blue_d.live = blue_d.live.with_base_colors(Some([blue, blue]));
    let two_dabs = [red_d, blue_d];
    let live_full = layer_render::LiveEditFrame::new(layer_core::StrokeId(5), 1, target_r, layer_render::LiveEditFrameMode::Settle);
    r_render.set_live_edit_frame(Some(live_full));
    let b_full = make_b(5, true, r_style.clone());
    crate::test_support::submit_ready(&mut r_render, layer_render::FramePacket {
        reset_layers: true,
        dabs: &two_dabs,
        dab_batches: &[b_full],
        ..crate::test_support::packet(doc_r.scene(), extent)
    }).unwrap();
    {
        let a = r_render.stamp.active.as_ref().unwrap();
        assert_eq!(a.storage, super::StorageMode::ColorSdr);
        assert!(a.mixed_primaries);
        assert!(a.page_primary_mode([0, 0]).unwrap().is_reduced(), "unclipped profiled settle qualifies prefix for reduced storage");
        assert_eq!(a.page_primary_mode([2, 0]), Some(super::StorageMode::ColorSdr));
    }
    let full_live_px = crate::test_support::canonical_pixels(&mut r_render);
    let small_red = super::tests::make_dab([128.0, 128.0], 8.0, red, 0.025, 0.8);
    let mut small_blue = super::tests::make_dab([640.0, 128.0], 8.0, blue, 0.5, 0.8);
    small_blue.live = small_blue.live.with_base_colors(Some([blue, blue]));
    let small_dabs = [small_red, small_blue];
    let live_small = layer_render::LiveEditFrame::new(layer_core::StrokeId(7), 2, target_r, layer_render::LiveEditFrameMode::Settle);
    r_render.set_live_edit_frame(Some(live_small));
    crate::test_support::submit_ready(&mut r_render, layer_render::FramePacket {
        reset_layers: true,
        dabs: &small_dabs,
        dab_batches: &[make_b(7, true, r_style.clone())],
        ..crate::test_support::packet(doc_r.scene(), extent)
    }).unwrap();
    assert_eq!(
        r_render.stamp.active.as_ref().unwrap().page_primary_mode([0, 0]),
        Some(super::StorageMode::Scalar),
        "restyled smaller diameter re-evaluates reduced qualification to Scalar",
    );
    r_render.set_live_edit_frame(None);

    let mut r_tiled = WgpuRasterizer::new_native_headless(doc_r.composition().color).unwrap();
    prepare_tip(&mut r_tiled);
    let clip_right = layer_render::LiveEditFrame {
        sub_range: Some(layer_render::StampSubRange { tile_clip: [512, 0, 768, 256], is_first: true, is_last: false }),
        tile_size: Some(64),
        ..layer_render::LiveEditFrame::new(layer_core::StrokeId(6), 1, target_r, layer_render::LiveEditFrameMode::Settle)
    };
    r_tiled.set_live_edit_frame(Some(clip_right));
    let b_right = make_b(6, true, r_style.clone());
    crate::test_support::submit_ready(&mut r_tiled, layer_render::FramePacket {
        reset_layers: true,
        dabs: &two_dabs,
        dab_batches: &[b_right],
        ..crate::test_support::packet(doc_r.scene(), extent)
    }).unwrap();
    assert_eq!(
        r_tiled.stamp.active.as_ref().unwrap().constant_rgb,
        [red[0], red[1], red[2]],
        "clip with no prefix pixels must keep red starting constant, not blue",
    );
    let clip_left = layer_render::LiveEditFrame {
        sub_range: Some(layer_render::StampSubRange { tile_clip: [0, 0, 256, 256], is_first: false, is_last: true }),
        tile_size: Some(64),
        ..layer_render::LiveEditFrame::new(layer_core::StrokeId(6), 1, target_r, layer_render::LiveEditFrameMode::Settle)
    };
    r_tiled.set_live_edit_frame(Some(clip_left));
    let b_left = make_b(6, false, r_style);
    crate::test_support::submit_ready(&mut r_tiled, layer_render::FramePacket {
        dabs: &two_dabs,
        dab_batches: &[b_left],
        ..crate::test_support::packet(doc_r.scene(), extent)
    }).unwrap();
    let tiled_px = crate::test_support::canonical_pixels(&mut r_tiled);
    assert!(crate::test_support::max_error(&full_live_px, &tiled_px) <= 1.0 / 255.0 + 1e-4, "tiled profiled settle matches full");
    r_tiled.set_live_edit_frame(None);

    let (doc_n, target_n) = make_doc();
    let (mut pn, mut en) = make_eng(doc_n);
    let mut n_now = drive_until_settled(&mut en, 50_000_000);
    let mut normal_b = brush.clone();
    normal_b.second_brush = Some(layer_core::BrushSecond {
        brush: Box::new(brush.clone()),
        join: layer_core::SecondBrushJoin::Normal,
        strength: 1.0,
        size_ratio: 1.0,
        size_offset: 0.0,
        main_size: None,
        main_flow: None,
    });
    set_brush_with_contact(&mut en, normal_b.clone(), 2);
    for (ev, col) in stroke_events().into_iter().take(6) {
        pn.push(ev).unwrap();
        en.capture_queued_contact(ev);
        if let Some(c) = col {
            en.queue_ink_change(ev, layer_core::StrokeInk { color: c, ..layer_core::StrokeInk::from_brush(&normal_b) });
        }
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while en.backend().stamp.active.is_none() {
        assert!(std::time::Instant::now() < deadline, "active normal stroke did not appear");
        en.render_frame_at(n_now + 200_000_000).unwrap();
        n_now += 16_000_000;
        en.backend_mut().poll_pending(view(extent)).unwrap();
        std::thread::sleep(Duration::from_millis(2));
    }
    {
        let a = en.backend().stamp.active.as_ref().expect("active normal stroke");
        assert_eq!(a.storage, super::StorageMode::Scalar, "Normal exclusion causes no color-only promotion");
        assert!(!a.mixed_primaries);
    }
    let up = stroke_events().into_iter().last().unwrap().0;
    pn.push(up).unwrap();
    en.capture_queued_contact(up);
    n_now = drive_until_settled(&mut en, n_now + 400_000_000);
    let normal_red = settled_tiles(&en, target_n);
    let mut normal_blue = normal_b;
    normal_blue.color_rgba_linear = blue;
    set_brush_with_contact(&mut en, normal_blue, 2);
    for (ev, _) in stroke_events() {
        let mut ev2 = ev;
        ev2.sequence += 20;
        ev2.timestamp_ns += 500_000_000;
        pn.push(ev2).unwrap();
        en.capture_queued_contact(ev2);
    }
    let _ = drive_until_settled(&mut en, n_now + 1_000_000_000);
    assert_ne!(settled_tiles(&en, target_n), normal_red, "next stroke with Normal paints blue");
}

#[test]
fn wet_stamp_live_size_strength_pigment_pickup_smear_secondary_frame_cut_mirror_and_history() {
    let extent = [768u32, 512u32];
    let red = [0.9, 0.1, 0.1, 1.0];
    let blue = [0.1, 0.2, 0.9, 1.0];
    let yellow = [0.95, 0.85, 0.05, 1.0];
    let green = [0.1, 0.85, 0.2, 1.0];
    let px = |tiles: &BTreeMap<TileKey, Vec<u8>>, x: u32, y: u32| -> [u8; 4] {
        let key = TileKey { plane: RasterPlane::Color, coordinate: [x / 256, y / 256] };
        let Some(bytes) = tiles.get(&key) else { return [0; 4]; };
        let off = (((y % 256) * 256 + (x % 256)) * 4) as usize;
        [bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]
    };
    let ev_at = |seq: u64, phase: PenPhase, x: f32, y: f32, ts_ms: u64| PenEvent {
        device_id: 1, sequence: seq, timestamp_ns: ts_ms * 1_000_000, view_revision: 0,
        surface_position: Point { x, y }, pressure: 0.95,
        tilt_radians: [0.0; 2], twist_radians: 0.0, distance: 0.0, phase,
        tool: ToolKind::Pen, flags: SampleFlags::PRIMARY,
    };
    let make_painted_half = |name: &str| -> (Document, SourceTarget) {
        let mut doc = Document::new(
            layer_core::authored::PortableId::random(),
            extent[0],
            extent[1],
            DocumentNames { paint: name.into(), paper: "Paper".into() },
        );
        doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().color =
            DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
        let tid = doc.working.target.unwrap();
        let (mut p, mut e) = make_engine(doc);
        let mut fill = dry_brush(200.0, 1.0, 1.0);
        fill.color_rgba_linear = yellow;
        fill.spacing = 0.25;
        fill.stabilization.strength = 0.0;
        set_brush_with_contact(&mut e, fill, 1);
        push_captured_stroke(&mut p, &mut e, 1, &[[80.0, 384.0], [680.0, 384.0]]);
        drive_until_settled(&mut e, 100_000_000);
        (e.document().clone(), tid)
    };

    let (base_doc, target) = make_painted_half("wet-grow-zero-pickup");
    let mut oil = default_brush(DefaultBrushPreset::Paintbrush);
    oil.diameter = 16.0;
    oil.spacing = 0.25;
    oil.aspect = 1.0;
    oil.flow = 0.9;
    oil.hardness = 1.0;
    oil.grain = None;
    oil.color_rgba_linear = red;
    oil.stabilization.strength = 0.0;
    oil.mappings = Arc::from([]);
    oil.wet_mix = layer_core::BrushWetMix {
        pull: 0.65, charge: 0.85, dilution: 0.05, attack: 1.0, ..Default::default()
    };
    let oil_down = layer_core::StrokeInk::from_brush(&oil);

    let (mut p, mut e) = make_engine(base_doc.clone());
    let now = drive_until_settled(&mut e, 50_000_000);
    set_brush_with_contact(&mut e, oil.clone(), 10);
    let seam_pts: Vec<(PenPhase, f32, f32, Option<layer_core::StrokeInk>)> = vec![
        (PenPhase::Down, 80.0, 128.0, None),
        (PenPhase::Move, 220.0, 128.0, None),
        (PenPhase::Move, 256.0, 128.0, Some(layer_core::StrokeInk { diameter: 128.0, ..oil_down })),
        (PenPhase::Move, 360.0, 128.0, Some(layer_core::StrokeInk { diameter: 128.0, ..oil_down })),
        (PenPhase::Move, 460.0, 128.0, Some(layer_core::StrokeInk { diameter: 20.0, ..oil_down })),
        (PenPhase::Up, 600.0, 128.0, Some(layer_core::StrokeInk { diameter: 20.0, ..oil_down })),
    ];
    for (i, (ph, x, y, ink)) in seam_pts.into_iter().enumerate() {
        let ev = ev_at(100 + i as u64, ph, x, y, 100 + i as u64 * 16);
        p.push(ev).unwrap();
        e.capture_queued_contact(ev);
        if let Some(ink) = ink { e.queue_ink_change(ev, ink); }
    }
    let _ = drive_until_settled(&mut e, now + 200_000_000);
    let seam_tiles = settled_tiles(&e, target);
    let open_c = px(&seam_tiles, 140, 128);
    let open_out = px(&seam_tiles, 140, 152);
    let grown_out = px(&seam_tiles, 340, 128 + 44);
    let tail_c = px(&seam_tiles, 580, 128);
    let tail_out = px(&seam_tiles, 580, 128 + 32);
    assert!(open_c[3] > 150 && open_out[3] == 0, "16px opening stays narrow: center={open_c:?} out={open_out:?}");
    assert!(grown_out[3] > 150, "grown 128px stroke widens across tile seam: {grown_out:?}");
    assert!(tail_c[3] > 150 && tail_out[3] == 0, "shrunk 20px tail narrows again: center={tail_c:?} out={tail_out:?}");

    let mut pickup_brush = oil.clone();
    pickup_brush.diameter = 48.0;
    pickup_brush.spacing = 0.2;
    pickup_brush.wet_mix = layer_core::BrushWetMix {
        pull: 0.92, charge: 0.05, dilution: 0.15, attack: 1.0, ..Default::default()
    };
    let pb_down = layer_core::StrokeInk::from_brush(&pickup_brush);
    let (mut pp, mut pe) = make_engine(base_doc.clone());
    let pnow = drive_until_settled(&mut pe, 50_000_000);
    set_brush_with_contact(&mut pe, pickup_brush.clone(), 11);
    let dip_pts = [
        (PenPhase::Down, 160.0, 360.0, None),
        (PenPhase::Move, 220.0, 360.0, None),
        (PenPhase::Move, 222.0, 360.0, Some(layer_core::StrokeInk { flow: 0.0, ..pb_down })),
        (PenPhase::Move, 222.0, 140.0, Some(layer_core::StrokeInk { flow: 0.0, ..pb_down })),
        (PenPhase::Move, 224.0, 100.0, Some(layer_core::StrokeInk { flow: 0.9, ..pb_down })),
        (PenPhase::Up, 320.0, 100.0, Some(layer_core::StrokeInk { flow: 0.9, ..pb_down })),
    ];
    for (i, (ph, x, y, ink)) in dip_pts.into_iter().enumerate() {
        let ev = ev_at(200 + i as u64, ph, x, y, 100 + i as u64 * 16);
        pp.push(ev).unwrap();
        pe.capture_queued_contact(ev);
        if let Some(ink) = ink { pe.queue_ink_change(ev, ink); }
    }
    let _ = drive_until_settled(&mut pe, pnow + 200_000_000);
    let dip_tiles = settled_tiles(&pe, target);
    assert_eq!(px(&dip_tiles, 222, 230)[3], 0, "no wet bridge across zero-strength gap: {:?}", px(&dip_tiles, 222, 230));
    let resumed_px = px(&dip_tiles, 244, 100);
    assert!(
        resumed_px[3] > 40 && resumed_px[0] > 180 && resumed_px[1] > 180 && resumed_px[2] < 120,
        "retained yellow pickup carries across zero gap: {resumed_px:?}"
    );

    let (mut cp, mut ce) = make_engine(base_doc.clone());
    let mut cnow = drive_until_settled(&mut ce, 50_000_000);
    let mut pig = oil.clone();
    pig.diameter = 48.0;
    pig.wet_mix = layer_core::BrushWetMix { pull: 0.7, charge: 0.8, dilution: 0.1, attack: 1.0, ..Default::default() };
    let pig_down = layer_core::StrokeInk::from_brush(&pig);
    set_brush_with_contact(&mut ce, pig.clone(), 12);
    for (row_idx, y) in [(0u64, 128.0f32), (1, 384.0)] {
        let pts = [
            (PenPhase::Down, 120.0, y, None),
            (PenPhase::Move, 220.0, y, None),
            (PenPhase::Move, 320.0, y, Some(layer_core::StrokeInk { color: blue, ..pig_down })),
            (PenPhase::Move, 440.0, y, Some(layer_core::StrokeInk { color: blue, ..pig_down })),
            (PenPhase::Move, 540.0, y, Some(pig_down)),
            (PenPhase::Up, 640.0, y, Some(pig_down)),
        ];
        for (i, (ph, x, y, ink)) in pts.into_iter().enumerate() {
            let ev = ev_at(300 + row_idx * 20 + i as u64, ph, x, y, 200 + row_idx * 400 + i as u64 * 16);
            cp.push(ev).unwrap();
            ce.capture_queued_contact(ev);
            if let Some(ink) = ink { ce.queue_ink_change(ev, ink); }
        }
        cnow = drive_until_settled(&mut ce, cnow + 500_000_000);
    }
    let pig_tiles = settled_tiles(&ce, target);
    let clean_r = px(&pig_tiles, 160, 128);
    let clean_b = px(&pig_tiles, 400, 128);
    let clean_back = px(&pig_tiles, 620, 128);
    assert!(clean_r[0] > clean_r[2] + 80, "clean opening paints red: {clean_r:?}");
    assert!(clean_b[2] > clean_b[0] + 80, "clean middle shifts to blue: {clean_b:?}");
    assert!(clean_back[0] > clean_back[2] + 60, "clean tail returns to Down red: {clean_back:?}");
    let painted_b = px(&pig_tiles, 400, 384);
    assert!(painted_b[1] > clean_b[1] + 20 && painted_b[2] > 60, "painted half mixes yellow pickup with live blue: {painted_b:?}");

    let (mut smp, mut sme) = make_engine(base_doc.clone());
    let smnow = drive_until_settled(&mut sme, 50_000_000);
    let mut smear = default_brush(DefaultBrushPreset::TexturedSmear);
    smear.diameter = 48.0;
    smear.flow = 0.85;
    smear.color_rgba_linear = blue;
    smear.stabilization.strength = 0.0;
    set_brush_with_contact(&mut sme, smear.clone(), 13);
    for (i, (ph, y, ink)) in [
        (PenPhase::Down, 360.0, None),
        (PenPhase::Move, 260.0, Some(layer_core::StrokeInk { diameter: 64.0, flow: 0.9, color: red, secondary: green, tip: Default::default(), linked: Default::default() })),
        (PenPhase::Up, 180.0, None),
    ].into_iter().enumerate() {
        let ev = ev_at(400 + i as u64, ph, 384.0, y, 100 + i as u64 * 16);
        smp.push(ev).unwrap();
        sme.capture_queued_contact(ev);
        if let Some(ink) = ink { sme.queue_ink_change(ev, ink); }
    }
    let _ = drive_until_settled(&mut sme, smnow + 200_000_000);
    let sm_tiles = settled_tiles(&sme, target);
    let dragged = px(&sm_tiles, 384, 240);
    assert!(dragged[3] > 30 && dragged[0] > 80 && dragged[1] > 80 && dragged[2] < 80, "pure smear drags yellow without laying blue or red: {dragged:?}");

    let mut sec_brush = default_brush(DefaultBrushPreset::HogFlat);
    sec_brush.diameter = 48.0;
    sec_brush.flow = 0.8;
    sec_brush.color_rgba_linear = red;
    sec_brush.color_dynamics.secondary_color_source = layer_core::SecondColorSource::Brush;
    sec_brush.color_dynamics.secondary_color_rgba_linear = green;
    sec_brush.color_dynamics.stamp_secondary_jitter = 0.5;
    sec_brush.stabilization.strength = 0.0;
    let run_sec = |source: layer_core::SecondColorSource, chg_sec: [f32; 4]| {
        let mut b = sec_brush.clone();
        b.color_dynamics.secondary_color_source = source;
        let down = layer_core::StrokeInk::from_brush(&b);
        let (mut sp, mut se) = make_engine(empty_document(SampleDepth::U8));
        let tid = se.document().working.target.unwrap();
        let sn = drive_until_settled(&mut se, 50_000_000);
        set_brush_with_contact(&mut se, b, 14);
        for (i, (ph, x, ink)) in [
            (PenPhase::Down, 120.0, None),
            (PenPhase::Move, 260.0, Some(layer_core::StrokeInk { color: blue, secondary: chg_sec, ..down })),
            (PenPhase::Up, 420.0, None),
        ].into_iter().enumerate() {
            let ev = ev_at(500 + i as u64, ph, x, 256.0, 100 + i as u64 * 16);
            sp.push(ev).unwrap();
            se.capture_queued_contact(ev);
            if let Some(ink) = ink { se.queue_ink_change(ev, ink); }
        }
        let _ = drive_until_settled(&mut se, sn + 200_000_000);
        settled_tiles(&se, tid)
    };
    assert_tiles_eq(
        &run_sec(layer_core::SecondColorSource::Brush, yellow),
        &run_sec(layer_core::SecondColorSource::Brush, green),
        "brush-defined secondary stays frozen at Down on wet stamp",
    );
    assert_ne!(
        run_sec(layer_core::SecondColorSource::ColorPanel, yellow),
        run_sec(layer_core::SecondColorSource::ColorPanel, green),
        "panel secondary updates on wet stamp with jitter",
    );

    let mut mask_sec = default_brush(DefaultBrushPreset::DoubleLoadedAcrylicFlat);
    mask_sec.diameter = 56.0;
    mask_sec.flow = 0.9;
    mask_sec.color_rgba_linear = red;
    mask_sec.color_dynamics.stamp_secondary_jitter = 0.0;
    mask_sec.color_dynamics.stroke_secondary_jitter = 0.0;
    mask_sec.color_dynamics.secondary_color_rgba_linear = green;
    mask_sec.stabilization.strength = 0.0;
    let run_mask_sec = |source: layer_core::SecondColorSource, chg_sec: [f32; 4]| {
        let mut b = mask_sec.clone();
        b.color_dynamics.secondary_color_source = source;
        let down = layer_core::StrokeInk::from_brush(&b);
        let (mut sp, mut se) = make_engine(empty_document(SampleDepth::U8));
        let tid = se.document().working.target.unwrap();
        let sn = drive_until_settled(&mut se, 50_000_000);
        set_brush_with_contact(&mut se, b, 15);
        for (i, (ph, x, ink)) in [
            (PenPhase::Down, 120.0, None),
            (PenPhase::Move, 260.0, Some(layer_core::StrokeInk { secondary: chg_sec, ..down })),
            (PenPhase::Up, 420.0, None),
        ].into_iter().enumerate() {
            let ev = ev_at(550 + i as u64, ph, x, 256.0, 100 + i as u64 * 16);
            sp.push(ev).unwrap();
            se.capture_queued_contact(ev);
            if let Some(ink) = ink { se.queue_ink_change(ev, ink); }
        }
        let _ = drive_until_settled(&mut se, sn + 200_000_000);
        settled_tiles(&se, tid)
    };
    assert_tiles_eq(
        &run_mask_sec(layer_core::SecondColorSource::Brush, yellow),
        &run_mask_sec(layer_core::SecondColorSource::Brush, green),
        "brush-defined masked secondary stays frozen at Down with jitter off",
    );
    assert_ne!(
        run_mask_sec(layer_core::SecondColorSource::ColorPanel, yellow),
        run_mask_sec(layer_core::SecondColorSource::ColorPanel, green),
        "panel masked secondary updates with jitter off",
    );

    let mut hog = default_brush(DefaultBrushPreset::HogFlat);
    hog.grain = None;
    hog.second_brush = None;
    hog.diameter = 300.0;
    hog.spacing = 0.005;
    hog.flow = 0.7;
    hog.color_rgba_linear = red;
    hog.stabilization.strength = 0.0;
    hog.mappings = Arc::from([]);
    let hog_down = layer_core::StrokeInk::from_brush(&hog);
    let run_hog = |split_frames: bool| {
        let (mut hp, mut he) = make_engine(empty_document(SampleDepth::U8));
        let tid = he.document().working.target.unwrap();
        let mut hn = drive_until_settled(&mut he, 50_000_000);
        set_brush_with_contact(&mut he, hog.clone(), 15);
        for (i, (ph, x, ink)) in [
            (PenPhase::Down, 200.0, None),
            (PenPhase::Move, 202.0, None),
            (PenPhase::Move, 204.0, Some(layer_core::StrokeInk { color: blue, ..hog_down })),
            (PenPhase::Up, 206.0, Some(layer_core::StrokeInk { color: blue, ..hog_down })),
        ].into_iter().enumerate() {
            let ev = ev_at(600 + i as u64, ph, x, 256.0, 100 + i as u64 * 16);
            hp.push(ev).unwrap();
            he.capture_queued_contact(ev);
            if let Some(ink) = ink { he.queue_ink_change(ev, ink); }
            if split_frames && ph == PenPhase::Move {
                he.render_frame_at(hn).unwrap();
                hn += 16_000_000;
            }
        }
        let _ = drive_until_settled(&mut he, hn + 200_000_000);
        settled_tiles(&he, tid)
    };
    assert_tiles_eq(&run_hog(true), &run_hog(false), "wet pairing across frame cut with base change matches single drain");

    let mirror_doc = empty_document(SampleDepth::U8);
    let mirror_target = mirror_doc.working.target.unwrap();
    let mirror_id = layer_core::authored::PortableId::random();
    let mirror_ruler = layer_core::Ruler::new(
        mirror_id,
        layer_core::RulerGeometry::Symmetry {
            center: Point { x: 384.0, y: 256.0 },
            end: Point { x: 384.0, y: 0.0 },
            mode: layer_core::SymmetryMode::Mirror,
            sections: 2,
        },
    );
    let (mut mp, mut me) = make_engine(mirror_doc);
    let guide_edit = layer_core::Edit::Guides(layer_core::RecordChange::insert(
        &me.document().artwork.guides,
        layer_core::authored::Guides { rulers: vec![mirror_ruler] },
    ));
    me.apply_edit(guide_edit).unwrap();
    let mnow = drive_until_settled(&mut me, 50_000_000);
    me.set_ruler_snapping(Some(12.0));
    me.set_active_guide(layer_core::ActiveGuide::Guide(mirror_id));
    set_brush_with_contact(&mut me, pig.clone(), 16);
    for (i, (ph, x, ink)) in [
        (PenPhase::Down, 120.0, None),
        (PenPhase::Move, 220.0, Some(layer_core::StrokeInk { diameter: 72.0, color: blue, ..pig_down })),
        (PenPhase::Up, 300.0, Some(layer_core::StrokeInk { diameter: 72.0, color: blue, ..pig_down })),
    ].into_iter().enumerate() {
        let ev = ev_at(700 + i as u64, ph, x, 256.0, 100 + i as u64 * 16);
        mp.push(ev).unwrap();
        me.capture_queued_contact(ev);
        if let Some(ink) = ink { me.queue_ink_change(ev, ink); }
    }
    let mnow = drive_until_settled(&mut me, mnow + 200_000_000);
    let m_tiles = settled_tiles(&me, mirror_target);
    let left_b = px(&m_tiles, 280, 256);
    let right_b = px(&m_tiles, 768 - 280, 256);
    assert!(left_b[2] > left_b[0] + 60 && right_b[2] > right_b[0] + 60, "mirrored copy follows live size and blue: L={left_b:?} R={right_b:?}");

    let before_cancel = settled_tiles(&me, mirror_target);
    assert_eq!(me.preview_last_stroke(1, LiveBrushEdit::ink_color(false, [green[0], green[1], green[2]])), LiveEditSubmitResult::Accepted);
    let mnow = drive_until_settled(&mut me, mnow + 100_000_000);
    me.cancel_live_edit_preview(None);
    let mnow = drive_until_settled(&mut me, mnow + 100_000_000);
    assert_tiles_eq(&settled_tiles(&me, mirror_target), &before_cancel, "Cancel restores wet stroke pixels");

    let mut settled_b = me.live_edit_accepted_brush().unwrap().clone();
    settled_b.diameter = 96.0;
    assert_eq!(me.settle_last_stroke(LiveBrushEdit::replace(settled_b)), LiveEditSubmitResult::Accepted);
    let mnow = drive_until_settled(&mut me, mnow + 100_000_000);
    let after_settle = settled_tiles(&me, mirror_target);
    assert_ne!(after_settle, before_cancel);
    assert!(me.undo().unwrap());
    let mnow = drive_until_settled(&mut me, mnow + 100_000_000);
    assert!(settled_tiles(&me, mirror_target).is_empty(), "Undo clears settled wet stroke");
    assert!(me.redo().unwrap());
    let _ = drive_until_settled(&mut me, mnow + 100_000_000);
    assert_tiles_eq(&settled_tiles(&me, mirror_target), &after_settle, "Redo restores settled wet stroke");
    let cap = me.capture_session(1).unwrap();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let mut pkg_bytes = Vec::new();
    layer_core::package::codec::PreparedPackage::prepare(cap.artwork(), None, &cancel)
        .unwrap()
        .write(&mut pkg_bytes, &cancel)
        .unwrap();
    let backing = layer_core::package::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(pkg_bytes))).unwrap();
    let layer_core::package::codec::OpenOutcome::Candidate { artwork, .. } =
        layer_core::package::codec::open(backing, Default::default(), &cancel).unwrap()
    else { panic!("expected candidate package") };
    let reopened = Document::from_artwork(artwork).unwrap();
    let re_target = SourceTarget::Paint(reopened.artwork.paint.iter().next().unwrap().0);
    let (_, re_eng) = make_engine(reopened);
    assert_tiles_eq(&settled_tiles(&re_eng, re_target), &after_settle, "Reopen preserves wet stroke pixels");
}

#[test]
fn wet_second_live_split_tail_rebuild_worker_amendment_identity_cancel_undo_redo_and_reopen() {
    let extent = [768u32, 512u32];
    let red = [0.9, 0.1, 0.1, 1.0];
    let green = [0.1, 0.85, 0.2, 1.0];
    let blue = [0.1, 0.2, 0.9, 1.0];
    let yellow = [0.95, 0.85, 0.05, 1.0];
    let cyan = [0.05, 0.85, 0.9, 1.0];
    let ev_at = |seq: u64, phase: PenPhase, x: f32, y: f32, ts_ms: u64| PenEvent {
        device_id: 1, sequence: seq, timestamp_ns: ts_ms * 1_000_000, view_revision: 0,
        surface_position: Point { x, y }, pressure: 0.9,
        tilt_radians: [0.0; 2], twist_radians: 0.0, distance: 0.0, phase,
        tool: ToolKind::Pen, flags: SampleFlags::PRIMARY,
    };

    let mut base_doc = Document::new(
        layer_core::authored::PortableId::random(),
        extent[0],
        extent[1],
        DocumentNames { paint: "wet-sec-e2e".into(), paper: "Paper".into() },
    );
    base_doc.artwork.compositions.get_mut(base_doc.artwork.root).unwrap().color =
        DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let target = base_doc.working.target.unwrap();
    let (mut bp, mut be) = make_engine(base_doc);
    let mut fill = dry_brush(200.0, 1.0, 1.0);
    fill.color_rgba_linear = [0.8, 0.55, 0.15, 1.0];
    fill.spacing = 0.25;
    fill.stabilization.strength = 0.0;
    set_brush_with_contact(&mut be, fill, 1);
    push_captured_stroke(&mut bp, &mut be, 1, &[[420.0, 256.0], [680.0, 256.0]]);
    drive_until_settled(&mut be, 100_000_000);
    let painted_doc = be.document().clone();

    for preset in [DefaultBrushPreset::BristlePaintbrush, DefaultBrushPreset::DoubleLoadedAcrylicFlat] {
        let mut brush = default_brush(preset);
        brush.diameter = 56.0;
        brush.spacing = 0.2;
        brush.flow = 0.9;
        brush.color_rgba_linear = red;
        brush.color_dynamics.secondary_color_source = layer_core::SecondColorSource::ColorPanel;
        brush.color_dynamics.secondary_color_rgba_linear = green;
        brush.stabilization.strength = 0.0;
        brush.mappings = Arc::from([]);
        let down = layer_core::StrokeInk::from_brush(&brush);
        let pts: Vec<(PenPhase, f32, Option<layer_core::StrokeInk>)> = vec![
            (PenPhase::Down, 120.0, None),
            (PenPhase::Move, 200.0, None),
            (PenPhase::Move, 280.0, Some(layer_core::StrokeInk { secondary: blue, ..down })),
            (PenPhase::Move, 360.0, Some(layer_core::StrokeInk { secondary: yellow, ..down })),
            (PenPhase::Move, 440.0, Some(down)),
            (PenPhase::Move, 520.0, Some(layer_core::StrokeInk { secondary: blue, ..down })),
            (PenPhase::Up, 600.0, Some(layer_core::StrokeInk { secondary: blue, ..down })),
        ];

        let run_stroke = |split_frames: bool, mid_rebuild: bool| {
            let (mut p, mut e) = make_engine(painted_doc.clone());
            let mut now = drive_until_settled(&mut e, 50_000_000);
            set_brush_with_contact(&mut e, brush.clone(), 20);
            for (i, &(ph, x, ink)) in pts.iter().enumerate() {
                let ev = ev_at(100 + i as u64, ph, x, 256.0, 100 + i as u64 * 16);
                p.push(ev).unwrap();
                e.capture_queued_contact(ev);
                if let Some(ink) = ink { e.queue_ink_change(ev, ink); }
                if split_frames && matches!(i, 1..=4) {
                    e.render_frame_at(now).unwrap();
                    now += 16_000_000;
                    if mid_rebuild && i == 3 {
                        let fresh = WgpuRasterizer::new_native_headless(painted_doc.composition().color).unwrap();
                        e.replace_backend(fresh);
                        e.render_frame_at(now).unwrap();
                        now += 16_000_000;
                    }
                }
            }
            now = drive_until_settled(&mut e, now + 200_000_000);
            (Box::new(e), now)
        };
        let drive_worker_settled = |e: &mut CanvasEngine<WgpuRasterizer>, start_ns: u64| -> u64 {
            let mut t = start_ns;
            let deadline = std::time::Instant::now() + Duration::from_secs(15);
            while std::time::Instant::now() < deadline {
                while let Some(job) = e.take_live_edit_dab_job() {
                    let id = job.id;
                    let wire = layer_engine::LiveEditDabJob::decode_reply(
                        layer_engine::live_edit_dabs_worker_job(job.encode_request().unwrap()),
                    );
                    e.complete_live_edit_dab_job(id, wire);
                }
                e.render_frame_at(t).unwrap();
                let _ = e.poll_stamp_publication().unwrap();
                t += 16_000_000;
                if !e.has_active_stroke()
                    && !e.has_pending_input()
                    && !e.has_pending_document_edits()
                    && !e.raster_backing_pending()
                    && !e.live_edit_settle_pending()
                    && !e.backend().has_pending_submission()
                    && layer_render::CanvasRenderer::next_frame(e.backend()) != layer_render::FrameDemand::Work
                    && !matches!(e.live_edit_status(), LiveEditStatus::PendingPublication)
                {
                    return t;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            panic!("worker live edit did not settle");
        };

        let (mut eng_split, mut now) = run_stroke(true, false);
        let (eng_whole, _) = run_stroke(false, false);
        let (eng_rebuild, _) = run_stroke(true, true);
        let live_split = settled_tiles(&eng_split, target);
        let live_whole = settled_tiles(&eng_whole, target);
        assert_tiles_eq(&live_split, &live_whole, &format!("{preset:?}: split before/after edit and held partial tail match single drain"));
        assert_tiles_eq(&settled_tiles(&eng_rebuild, target), &live_whole, &format!("{preset:?}: mid-stroke rebuild matches live"));

        assert_eq!(eng_split.preview_last_stroke(1, LiveBrushEdit::ink_color(true, [cyan[0], cyan[1], cyan[2]])), LiveEditSubmitResult::Accepted);
        now = drive_worker_settled(&mut eng_split, now + 100_000_000);
        eng_split.cancel_live_edit_preview(None);
        now = drive_worker_settled(&mut eng_split, now + 100_000_000);
        assert_tiles_eq(&settled_tiles(&eng_split, target), &live_whole, &format!("{preset:?}: Cancel restores original"));

        assert_eq!(eng_split.settle_last_stroke(LiveBrushEdit::ink_color(true, [blue[0], blue[1], blue[2]])), LiveEditSubmitResult::Accepted);
        now = drive_worker_settled(&mut eng_split, now + 100_000_000);
        assert_tiles_eq(&settled_tiles(&eng_split, target), &live_whole, &format!("{preset:?}: identity secondary worker settle matches bitwise"));

        assert_eq!(eng_split.settle_last_stroke(LiveBrushEdit::ink_color(true, [green[0], green[1], green[2]])), LiveEditSubmitResult::Accepted);
        now = drive_worker_settled(&mut eng_split, now + 100_000_000);
        let shifted_onto_down = settled_tiles(&eng_split, target);
        assert_ne!(shifted_onto_down, live_whole, "{preset:?}: fresh secondary amendment onto unshifted Down changes pixels");

        assert_eq!(eng_split.settle_last_stroke(LiveBrushEdit::ink_color(true, [cyan[0], cyan[1], cyan[2]])), LiveEditSubmitResult::Accepted);
        now = drive_worker_settled(&mut eng_split, now + 100_000_000);
        let amended = settled_tiles(&eng_split, target);
        assert_ne!(amended, shifted_onto_down);

        assert!(eng_split.undo().unwrap());
        now = drive_until_settled(&mut eng_split, now + 100_000_000);
        assert_tiles_eq(&settled_tiles(&eng_split, target), &settled_tiles(&be, target), &format!("{preset:?}: Undo restores painted half"));
        assert!(eng_split.redo().unwrap());
        let _ = drive_until_settled(&mut eng_split, now + 100_000_000);
        assert_tiles_eq(&settled_tiles(&eng_split, target), &amended, &format!("{preset:?}: Redo restores amended secondary stroke"));

        let cap = eng_split.capture_session(1).unwrap();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let mut pkg_bytes = Vec::new();
        layer_core::package::codec::PreparedPackage::prepare(cap.artwork(), None, &cancel)
            .unwrap()
            .write(&mut pkg_bytes, &cancel)
            .unwrap();
        let backing = layer_core::package::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(pkg_bytes))).unwrap();
        let layer_core::package::codec::OpenOutcome::Candidate { artwork, .. } =
            layer_core::package::codec::open(backing, Default::default(), &cancel).unwrap()
        else { panic!("expected candidate package") };
        let reopened = Document::from_artwork(artwork).unwrap();
        let re_target = SourceTarget::Paint(reopened.artwork.paint.iter().next().unwrap().0);
        let (_, re_eng) = make_engine(reopened);
        assert_tiles_eq(&settled_tiles(&re_eng, re_target), &amended, &format!("{preset:?}: reopen preserves amended secondary stroke"));
    }

    let mut gy_brush = default_brush(DefaultBrushPreset::DoubleLoadedAcrylicFlat);
    gy_brush.diameter = 56.0;
    gy_brush.spacing = 0.25;
    gy_brush.flow = 1.0;
    gy_brush.grain = None;
    gy_brush.color_rgba_linear = red;
    gy_brush.color_dynamics.secondary_color_source = layer_core::SecondColorSource::ColorPanel;
    gy_brush.color_dynamics.secondary_color_rgba_linear = green;
    gy_brush.stabilization.strength = 0.0;
    gy_brush.mappings = Arc::from([]);
    let gy_down = layer_core::StrokeInk::from_brush(&gy_brush);
    let (mut gp, mut ge) = make_engine(empty_document(SampleDepth::U8));
    let gtid = ge.document().working.target.unwrap();
    let mut gnow = drive_until_settled(&mut ge, 50_000_000);
    set_brush_with_contact(&mut ge, gy_brush.clone(), 40);
    for (i, (ph, x, ink)) in [
        (PenPhase::Down, 120.0, None),
        (PenPhase::Move, 220.0, None),
        (PenPhase::Move, 360.0, Some(layer_core::StrokeInk { secondary: yellow, ..gy_down })),
        (PenPhase::Up, 500.0, Some(layer_core::StrokeInk { secondary: yellow, ..gy_down })),
    ].into_iter().enumerate() {
        let ev = ev_at(800 + i as u64, ph, x, 256.0, 100 + i as u64 * 16);
        gp.push(ev).unwrap();
        ge.capture_queued_contact(ev);
        if let Some(ink) = ink { ge.queue_ink_change(ev, ink); }
    }
    gnow = drive_until_settled(&mut ge, gnow + 200_000_000);
    let before_gy = settled_tiles(&ge, gtid);
    assert_eq!(ge.settle_last_stroke(LiveBrushEdit::ink_color(true, [green[0], green[1], green[2]])), LiveEditSubmitResult::Accepted);
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while std::time::Instant::now() < deadline {
        while let Some(job) = ge.take_live_edit_dab_job() {
            let id = job.id;
            let wire = layer_engine::LiveEditDabJob::decode_reply(
                layer_engine::live_edit_dabs_worker_job(job.encode_request().unwrap()),
            );
            ge.complete_live_edit_dab_job(id, wire);
        }
        ge.render_frame_at(gnow).unwrap();
        let _ = ge.poll_stamp_publication().unwrap();
        gnow += 16_000_000;
        if !ge.live_edit_settle_pending() && !ge.raster_backing_pending() && !ge.backend().has_pending_submission() { break; }
        std::thread::sleep(Duration::from_millis(2));
    }
    let after_gy = settled_tiles(&ge, gtid);
    let tile_px = |tiles: &BTreeMap<TileKey, Vec<u8>>, x: u32| -> [u8; 4] {
        let key = TileKey { plane: RasterPlane::Color, coordinate: [x / 256, 1] };
        let Some(bytes) = tiles.get(&key) else { return [0; 4]; };
        let off = ((x % 256) * 4) as usize;
        [bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]
    };
    let start_diff: u32 = (120..220).map(|x| {
        let (a, b) = (tile_px(&before_gy, x), tile_px(&after_gy, x));
        (0..3).map(|c| a[c].abs_diff(b[c]) as u32).sum::<u32>()
    }).sum();
    let end_diff: u32 = (400..500).map(|x| {
        let (a, b) = (tile_px(&before_gy, x), tile_px(&after_gy, x));
        (0..3).map(|c| a[c].abs_diff(b[c]) as u32).sum::<u32>()
    }).sum();
    assert!(start_diff > 500 && end_diff > 500, "amending green->yellow last secondary to green shifts start ({start_diff}) and updates end ({end_diff})");
    let mut ctrl_g = gy_brush.clone();
    ctrl_g.color_dynamics.secondary_color_rgba_linear = green;
    let (mut cp, mut ce) = make_engine(empty_document(SampleDepth::U8));
    let ctid = ce.document().working.target.unwrap();
    let cnow = drive_until_settled(&mut ce, 50_000_000);
    set_brush_with_contact(&mut ce, ctrl_g, 41);
    for (i, (ph, x)) in [(PenPhase::Down, 120.0), (PenPhase::Move, 220.0), (PenPhase::Move, 360.0), (PenPhase::Up, 500.0)].into_iter().enumerate() {
        let ev = ev_at(850 + i as u64, ph, x, 256.0, 100 + i as u64 * 16);
        cp.push(ev).unwrap();
        ce.capture_queued_contact(ev);
    }
    let _ = drive_until_settled(&mut ce, cnow + 200_000_000);
    let ctrl_tiles = settled_tiles(&ce, ctid);
    let end_err_vs_green: u32 = (440..490).map(|x| {
        let (a, b) = (tile_px(&after_gy, x), tile_px(&ctrl_tiles, x));
        (0..3).map(|c| a[c].abs_diff(b[c]) as u32).max().unwrap()
    }).max().unwrap();
    let start_err_vs_green: u32 = (140..190).map(|x| {
        let (a, b) = (tile_px(&after_gy, x), tile_px(&ctrl_tiles, x));
        (0..3).map(|c| a[c].abs_diff(b[c]) as u32).max().unwrap()
    }).max().unwrap();
    assert!(end_err_vs_green <= 8 && start_err_vs_green > 20, "end matches green ({end_err_vs_green}) while start is shifted ({start_err_vs_green})");

    let cap = ge.capture_session(1).unwrap();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let mut pkg_bytes = Vec::new();
    layer_core::package::codec::PreparedPackage::prepare(cap.artwork(), None, &cancel).unwrap().write(&mut pkg_bytes, &cancel).unwrap();
    let backing = layer_core::package::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(pkg_bytes))).unwrap();
    let layer_core::package::codec::OpenOutcome::Candidate { artwork, .. } = layer_core::package::codec::open(backing, Default::default(), &cancel).unwrap() else { panic!("expected candidate") };
    let reopened = Document::from_artwork(artwork).unwrap();
    let re_target = SourceTarget::Paint(reopened.artwork.paint.iter().next().unwrap().0);
    let (_, re_eng) = make_engine(reopened);
    assert_tiles_eq(&settled_tiles(&re_eng, re_target), &after_gy, "reopen preserves shifted-onto-Down amendment");
}

#[test]
fn live_hardness_gpen_and_selection_match_fixed_controls_across_tile_edge() {
    use layer_core::{StrokeInk, StrokeInkTip};

    let ev_at = |seq: u64, phase: PenPhase, x: f32, y: f32, ms: u64| PenEvent {
        device_id: 1,
        sequence: seq,
        timestamp_ns: ms * 1_000_000,
        view_revision: 0,
        surface_position: Point { x, y },
        pressure: 1.0,
        tilt_radians: [0.0; 2],
        twist_radians: 0.0,
        distance: 0.0,
        phase,
        tool: ToolKind::Pen,
        flags: SampleFlags::PRIMARY,
    };

    let mut gpen = default_brush(DefaultBrushPreset::GPen);
    gpen.diameter = 48.0;
    gpen.hardness = 1.0;
    gpen.flow = 1.0;
    gpen.stabilization.strength = 0.0;
    gpen.taper.mode = layer_core::TaperMode::Off;
    gpen.mappings = Arc::from([]);
    gpen.color_rgba_linear = [0.0, 0.0, 0.0, 1.0];

    let run_gpen = |hardness_mid: Option<f32>, base_h: f32| {
        let mut b = gpen.clone();
        b.hardness = base_h;
        let down = StrokeInk::from_brush(&b);
        let (mut prod, mut eng) = make_engine(empty_document(SampleDepth::U8));
        let tid = eng.document().working.target.unwrap();
        let now = drive_until_settled(&mut eng, 50_000_000);
        set_brush_with_contact(&mut eng, b, 51);
        for (i, (ph, x, tip)) in [
            (PenPhase::Down, 100.0, None),
            (PenPhase::Move, 180.0, None),
            (PenPhase::Move, 210.0, hardness_mid.map(StrokeInkTip::with_hardness)),
            (PenPhase::Move, 330.0, hardness_mid.map(StrokeInkTip::with_hardness)),
            (PenPhase::Move, 380.0, hardness_mid.map(|_| StrokeInkTip::with_hardness(base_h))),
            (PenPhase::Up, 480.0, hardness_mid.map(|_| StrokeInkTip::with_hardness(base_h))),
        ].into_iter().enumerate() {
            let ev = ev_at(900 + i as u64, ph, x, 256.0, 100 + i as u64 * 16);
            prod.push(ev).unwrap();
            eng.capture_queued_contact(ev);
            if let Some(t) = tip { eng.queue_ink_change(ev, StrokeInk { tip: t, ..down }); }
        }
        let _ = drive_until_settled(&mut eng, now + 200_000_000);
        settled_tiles(&eng, tid)
    };
    let varied = run_gpen(Some(0.0), 1.0);
    let fixed_hard = run_gpen(None, 1.0);
    let fixed_soft = run_gpen(None, 0.0);
    let alpha_at = |tiles: &BTreeMap<TileKey, Vec<u8>>, x: u32, y: u32| -> u8 {
        let key = TileKey { plane: RasterPlane::Color, coordinate: [x / 256, y / 256] };
        tiles.get(&key).map_or(0, |b| b[(((y % 256) * 256 + (x % 256)) * 4 + 3) as usize])
    };
    let rim_diff = |a: &BTreeMap<TileKey, Vec<u8>>, b: &BTreeMap<TileKey, Vec<u8>>, x: u32| -> u32 {
        (220..292).map(|y| alpha_at(a, x, y).abs_diff(alpha_at(b, x, y)) as u32).sum()
    };
    assert!(rim_diff(&varied, &fixed_hard, 130) <= 4, "hard start matches fixed hard control");
    assert!(rim_diff(&varied, &fixed_soft, 255) <= 4, "soft middle left of tile edge matches fixed soft control");
    assert!(rim_diff(&varied, &fixed_soft, 256) <= 4, "soft middle right of tile edge matches fixed soft control");
    assert!(rim_diff(&varied, &fixed_hard, 256) > 200, "soft middle differs clearly from fixed hard");
    assert!(rim_diff(&varied, &fixed_hard, 430) <= 4, "returned hard end matches fixed hard control");

    let run_sel = |mid_h: Option<f32>, base_h: f32| {
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let doc = empty_document(SampleDepth::U8);
        crate::test_support::submit_settled(
            &mut r,
            layer_render::FramePacket {
                reset_layers: true,
                ..crate::test_support::packet(doc.scene(), EXTENT)
            },
        );
        let mut sb = layer_core::BrushSnapshot { diameter: 48.0, hardness: base_h, flow: 1.0, spacing: 0.15, ..Default::default() };
        sb.stabilization.strength = 0.0;
        let sdown = StrokeInk::from_brush(&sb);
        let mut stroke = layer_engine::SelectionStroke::new(51, sb, ViewTransform::IDENTITY, layer_engine::PressureCurve::default(), None, None);
        let mut dabs = Vec::new();
        for (i, (ph, x, tip)) in [
            (PenPhase::Down, 100.0, None),
            (PenPhase::Move, 180.0, None),
            (PenPhase::Move, 210.0, mid_h.map(StrokeInkTip::with_hardness)),
            (PenPhase::Move, 330.0, mid_h.map(StrokeInkTip::with_hardness)),
            (PenPhase::Move, 380.0, mid_h.map(|_| StrokeInkTip::with_hardness(base_h))),
            (PenPhase::Up, 480.0, mid_h.map(|_| StrokeInkTip::with_hardness(base_h))),
        ].into_iter().enumerate() {
            let ev = ev_at(950 + i as u64, ph, x, 256.0, 100 + i as u64 * 16);
            stroke.push_with_ink(ev, &mut dabs, tip.map(|t| StrokeInk { tip: t, ..sdown }));
        }
        let req = layer_render::SelectionPaint {
            id: 51,
            before: Arc::new(layer_core::Selection::empty()),
            mode: layer_render::SelectionPaintMode::Add,
            opacity: 1.0,
            gray: 1.0,
            gradient: None,
            style: stroke.style(),
            dabs,
            enclosed: None,
            area: None,
            finish: false,
            restart: false,
        };
        assert!(crate::layer_tests::selection_painting::paint(&mut r, &req).unwrap());
        crate::layer_tests::selection_painting::receive(&mut r, req)
    };
    let s_var = run_sel(Some(0.0), 1.0);
    let s_hard = run_sel(None, 1.0);
    let s_soft = run_sel(None, 0.0);
    let sel_diff = |a: &layer_core::Selection, b: &layer_core::Selection, x: u32| -> u32 {
        (220..292).map(|y| crate::layer_tests::selection_painting::value(a, x, y).abs_diff(crate::layer_tests::selection_painting::value(b, x, y)) as u32).sum()
    };
    assert!(sel_diff(&s_var, &s_hard, 130) <= 4, "selection hard start matches fixed hard");
    assert!(sel_diff(&s_var, &s_soft, 255) <= 4, "selection soft middle left of tile edge matches fixed soft");
    assert!(sel_diff(&s_var, &s_soft, 256) <= 4, "selection soft middle right of tile edge matches fixed soft");
    assert!(sel_diff(&s_var, &s_hard, 256) > 200, "selection soft middle differs from fixed hard");
    assert!(sel_diff(&s_var, &s_hard, 430) <= 4, "selection returned end matches fixed hard");
}
