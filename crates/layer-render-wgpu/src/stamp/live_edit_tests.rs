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
        second_tip: None,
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
        secondary_color_linear: brush
            .contact
            .and_then(|c| c.bristles)
            .map_or(brush.color_dynamics.secondary_color_rgba_linear, |b| b.streak_rgba_linear),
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
        motion: [0.0, 0.0],
        color_rgba_linear: giant.color_rgba_linear,
        flow: 0.9,
        hardness: 0.9,
        texture_sign: [1.0, 1.0],
        material: [0.0; 4],
        previous: [0.0; 4],
        contact: [1.0, 0.0, 0.0, 0.0],
        previous_contact: [0.0; 4],
    }];
    let attempt = layer_core::StrokeId::transient(77);
    let live_frame = layer_render::LiveEditFrame {
        attempt,
        candidate: 77,
        target,
        mode: layer_render::LiveEditFrameMode::Preview,
    };
    let batch = layer_render::DabBatch {
        preview_end: None,
        stroke_id: attempt,
        target,
        kind: layer_render::DabBatchKind::Preview,
        stroke_start: true,
        stroke_end: false,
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
    assert!(matches!(
        renderer.take_live_edit_outcome(),
        Some(layer_render::LiveEditOutcome::Refused { .. })
    ));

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
    let brush_b = dry_brush(66.0, 0.55, 0.95);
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

    let make_preset = |preset: DefaultBrushPreset, diameter: f32, opacity: f32, accum: Option<BrushAccumulation>| {
        let mut b = default_brush(preset);
        b.color_rgba_linear = [0.85, 0.2, 0.15, 1.0];
        if let Some(bristles) = b.contact.as_mut().and_then(|c| c.bristles.as_mut()) {
            bristles.streak_rgba_linear = [0.15, 0.75, 0.3, 1.0];
        }
        b.diameter = diameter;
        b.opacity = opacity;
        b.stabilization.strength = 0.0;
        b.taper.mode = layer_core::TaperMode::Off;
        if let Some(acc) = accum {
            b.rendering.accumulation = acc;
        }
        b
    };

    let cases = [
        ("Pencil-Flow", make_preset(DefaultBrushPreset::Pencil, 14.0, 1.0, None), make_preset(DefaultBrushPreset::Pencil, 28.0, 1.0, None)),
        ("Pencil-Uniform-NonReduced", make_preset(DefaultBrushPreset::Pencil, 14.0, 0.7, Some(BrushAccumulation::Uniform)), make_preset(DefaultBrushPreset::Pencil, 26.0, 0.7, Some(BrushAccumulation::Uniform))),
        ("Charcoal", make_preset(DefaultBrushPreset::Charcoal, 24.0, 1.0, None), make_preset(DefaultBrushPreset::Charcoal, 42.0, 1.0, None)),
        ("PastelBlock", make_preset(DefaultBrushPreset::PastelBlock, 30.0, 1.0, None), make_preset(DefaultBrushPreset::PastelBlock, 48.0, 1.0, None)),
        ("Chalk", make_preset(DefaultBrushPreset::Chalk, 24.0, 1.0, None), make_preset(DefaultBrushPreset::Chalk, 40.0, 1.0, None)),
        ("Crayon", make_preset(DefaultBrushPreset::Crayon, 20.0, 1.0, None), make_preset(DefaultBrushPreset::Crayon, 36.0, 1.0, None)),
        ("GPen", make_preset(DefaultBrushPreset::GPen, 16.0, 1.0, None), make_preset(DefaultBrushPreset::GPen, 32.0, 1.0, None)),
        ("Monoline", make_preset(DefaultBrushPreset::Monoline, 18.0, 1.0, None), make_preset(DefaultBrushPreset::Monoline, 34.0, 1.0, None)),
        ("WetInk", make_preset(DefaultBrushPreset::WetInk, 24.0, 1.0, None), make_preset(DefaultBrushPreset::WetInk, 44.0, 1.0, None)),
        ("BristlePaintbrush", make_preset(DefaultBrushPreset::BristlePaintbrush, 28.0, 1.0, None), make_preset(DefaultBrushPreset::BristlePaintbrush, 46.0, 1.0, None)),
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

    for (mode_name, mode) in [
        ("Multiply", layer_core::SecondTipMode::Multiply),
        ("Height", layer_core::SecondTipMode::Height),
        ("Lightness", layer_core::SecondTipMode::Lightness),
    ] {
        let mut brush_a = dry_brush(36.0, 0.85, 0.9);
        brush_a.second_tip = Some(layer_core::BrushSecondTip {
            tip: BrushTip::Mask(tip_id.clone()),
            mode,
            strength: 0.75,
            size: 0.45,
            spacing: 0.35,
            count: 2,
            ..Default::default()
        });
        let mut brush_b = brush_a.clone();
        brush_b.diameter = 52.0;
        brush_b.second_tip.as_mut().unwrap().strength = 1.0;
        brush_b.second_tip.as_mut().unwrap().size = 0.7;
        let mut brush_no_second = brush_b.clone();
        brush_no_second.second_tip = None;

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
    let mut with_lightness = plain.clone();
    with_lightness.second_tip = Some(layer_core::BrushSecondTip {
        tip: BrushTip::Mask(tip_id.clone()),
        mode: layer_core::SecondTipMode::Lightness,
        strength: 0.9,
        size: 0.65,
        spacing: 0.35,
        count: 2,
        ..Default::default()
    });
    let ref_lightness = reference_tiles(&base_doc, target, with_lightness.clone(), &stroke_points, 140, asset);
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
        eng_plain.preview_last_stroke(2, LiveBrushEdit::replace(with_lightness.clone())),
        LiveEditSubmitResult::Accepted
    );
    now_plain = drive_until_settled(&mut eng_plain, now_plain);
    assert_ne!(
        crate::test_support::canonical_pixels(eng_plain.backend_mut()),
        plain_pixels,
        "enabling Lightness second tip in live preview must compile and display"
    );
    assert_eq!(
        eng_plain.settle_last_stroke(LiveBrushEdit::replace(with_lightness)),
        LiveEditSubmitResult::Accepted
    );
    let _ = drive_until_settled(&mut eng_plain, now_plain);
    assert_tiles_eq(&settled_tiles(&eng_plain, target), &ref_lightness, "plain -> Lightness second tip settle");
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
        assert_eq!(
            crate::test_support::canonical_pixels(engine.backend_mut()),
            pixels_a,
            "{name}: mask cancel must restore exact A pixels"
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
        let mut frame = |engine: &mut CanvasEngine<WgpuRasterizer>| {
            engine.render_frame_at(now).unwrap();
            now += 16_000_000;
            crate::test_support::canonical_pixels(engine.backend_mut())
        };

        let mut shown = original.clone();
        for diameter in [first, last] {
            engine.preview_last_stroke(1, LiveBrushEdit::replace(brush(diameter)));
            let job = engine.take_live_edit_dab_job().unwrap();
            for _ in 0..2 {
                assert!(frame(&mut engine) == shown, "{name}: the drag keeps what it shows until {diameter} is ready");
            }
            let id = job.id;
            engine.complete_live_edit_dab_job(id, job.run());
            while engine.live_edit_work_pending() {
                frame(&mut engine);
            }
            let preview = frame(&mut engine);
            assert!(preview != shown, "{name}: {diameter} is previewed");
            shown = preview;
        }

        engine.settle_last_stroke(LiveBrushEdit::replace(brush(last)));
        let job = engine.take_live_edit_dab_job().unwrap();
        for _ in 0..3 {
            assert!(frame(&mut engine) == shown, "{name}: the lifted preview stays until the stroke settles");
        }
        let id = job.id;
        engine.complete_live_edit_dab_job(id, job.run());
        let settled = frame(&mut engine);
        assert!(settled != original, "{name}: the settled stroke replaces the preview");
        while engine.live_edit_settle_pending() {
            assert!(frame(&mut engine) == settled, "{name}: the settled stroke stays");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(frame(&mut engine) == settled, "{name}: the accepted stroke stays");

        engine.preview_last_stroke(2, LiveBrushEdit::replace(brush(first)));
        pump_live_dabs(&mut engine);
        while engine.live_edit_work_pending() {
            frame(&mut engine);
        }
        assert!(frame(&mut engine) != settled, "{name}: the next drag previews");
        engine.cancel_live_edit_preview(Some(2));
        frame(&mut engine);
        assert!(frame(&mut engine) == settled, "{name}: cancelling restores the accepted stroke");
    }
}
