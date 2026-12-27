use super::*;
use crate::layer_tests::placement::{occurrence_id, paint_document};
use crate::taper_tests::{draw, engine, settle, stroke, tiles};
use crate::test_support::{canonical_pixels, pen, wait_until};
use layer_core::authored::PortableId;
use layer_core::{
    AlphaCutoffMode, BrushGrain, BrushOptions, BrushSecond, BrushSnapshot, BrushStabilization,
    BrushTaper, BrushTipOrder, BrushWetMix, GrainBlendMode, GrainPlacement, Ruler, RulerGeometry,
    SecondBrushJoin, Selection, SelectionPixels, SymmetryMode, TipSecondColor, WetTransparency,
};
use layer_engine::{
    CanvasEngine, LiveBrushEdit, LiveContactMetadata, LiveEditSubmitResult,
    PenEvent, PenPhase, SampleFlags,
};

fn solid_mask(r: &mut WgpuRasterizer, name: &'static str, value: u8) -> BrushTip {
    second_tip_image(r, name, |_| value)
}

fn plain_dry_brush(diameter: f32) -> BrushSnapshot {
    let mut b = default_brush(DefaultBrushPreset::Paintbrush);
    b.diameter = diameter;
    b.spacing = 0.25;
    b.hardness = 1.0;
    b.flow = 1.0;
    b.opacity = 1.0;
    b.color_rgba_linear = [0.8, 0.15, 0.1, 1.0];
    b.rendering = BrushRendering {
        accumulation: BrushAccumulation::Max,
        anti_aliasing: true,
        ..Default::default()
    };
    b.shape.follow_direction = 0.0;
    b.stabilization = BrushStabilization { strength: 0.0, ..b.stabilization };
    b.taper = BrushTaper::default();
    b.mappings = Arc::from([]);
    b.grain = None;
    b.wet_mix = BrushWetMix::default();
    b.contact = None;
    b.second_brush = None;
    b.second_color = None;
    b
}

fn second_sub_brush() -> BrushSnapshot {
    let mut s = plain_dry_brush(24.0);
    s.spacing = 0.35;
    s.path.jitter_across = 0.4;
    s
}

fn with_second(
    mut main: BrushSnapshot,
    sub: BrushSnapshot,
    join: SecondBrushJoin,
    strength: f32,
    size_ratio: f64,
    size_offset_px: f64,
) -> BrushSnapshot {
    main.second_brush = Some(BrushSecond {
        brush: Box::new(sub),
        join,
        strength,
        size_ratio,
        size_offset: size_offset_px,
        main_size: None,
        main_flow: join.paints_outside_main().then_some(main.flow),
    });
    main
}

fn doc_with_blend(extent: [u32; 2], depth: SampleDepth, blend: BlendSpace) -> Document {
    let mut doc = paint_document(extent, "second-brush");
    let comp = doc.artwork.compositions.get_mut(doc.artwork.root).unwrap();
    comp.color = DocumentColor { space: RgbSpace::Srgb, depth };
    comp.blend = blend;
    let occ = occurrence_id(&doc);
    let select = doc.select_occurrence_edit(occ).unwrap();
    doc.apply(select).unwrap();
    doc
}

fn prepare_test_textures(r: &mut WgpuRasterizer) -> (BrushTip, BrushTip, AssetId) {
    let main_tip = second_tip_image(r, "test:sb-main-tip", |d| {
        (((1.0 - d) * 4.0).clamp(0.0, 1.0) * 255.0) as u8
    });
    let sec_tip = second_tip_image(r, "test:sb-sec-tip", |d| {
        if d <= 0.95 { ((0.45 + 0.55 * (1.0 - d)).clamp(0.0, 1.0) * 255.0) as u8 } else { 0 }
    });
    let grain_id = AssetId::from("test:sb-grain");
    let grain_bytes: Vec<u8> = (0..64 * 64)
        .map(|i| {
            let (x, y) = (i % 64, i / 64);
            ((((x * 7 + y * 13) % 32) as f32 / 31.0) * 255.0) as u8
        })
        .collect();
    r.prepare_asset(
        &grain_id,
        HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes: &grain_bytes },
    )
    .unwrap();
    (main_tip, sec_tip, grain_id)
}

fn render_ready_at(engine: &mut CanvasEngine<WgpuRasterizer>, timestamp_ns: u64) {
    wait_until("live frame must render", || {
        engine.backend_mut().poll_startup().unwrap();
        engine.backend_mut().wait_idle().unwrap();
        engine.render_frame_at(timestamp_ns).unwrap();
        let terms = engine.backend().outstanding_terms();
        let blocking = terms
            .iter()
            .any(|(term, _)| matches!(*term, "startup" | "stamp display" | "held frame" | "settling"));
        let pending = (
            engine.has_pending_input(),
            engine.backend().has_pending_submission(),
            blocking,
            terms,
        );
        if pending.0 || pending.1 || pending.2 { Err(pending) } else { Ok(()) }
    });
}

fn max_pixel_diff(a: &[[f32; 4]], b: &[[f32; 4]]) -> f32 {
    a.iter()
        .zip(b)
        .flat_map(|(pa, pb)| (0..4).map(move |c| (pa[c] - pb[c]).abs()))
        .fold(0.0f32, f32::max)
}

fn settle_live(engine: &mut CanvasEngine<WgpuRasterizer>) {
    wait_until("live edit must settle", || {
        engine.backend_mut().poll_startup().unwrap();
        while let Some(job) = engine.take_live_edit_dab_job() {
            let id = job.id;
            let out = job.run();
            engine.complete_live_edit_dab_job(id, out);
        }
        engine.render_frame().unwrap();
        let _ = engine.poll_stamp_publication().unwrap();
        let pending = [
            engine.has_pending_input(),
            engine.has_pending_document_edits(),
            engine.live_edit_settle_pending(),
            engine.backend().next_frame() == layer_render::FrameDemand::Work,
        ];
        if pending.contains(&true) { Err(pending) } else { Ok(()) }
    });
}

fn retry_undo(engine: &mut CanvasEngine<WgpuRasterizer>) {
    wait_until("undo must complete", || match engine.undo() {
        Err(layer_core::DocumentError::InvalidLayerOperation("Raster backing is busy; retry the edit")) => {
            engine.render_frame().unwrap();
            engine.backend_mut().wait_idle().unwrap();
            Err(())
        }
        Ok(true) => Ok(()),
        other => panic!("unexpected undo result: {other:?}"),
    });
    settle(engine);
}

fn retry_redo(engine: &mut CanvasEngine<WgpuRasterizer>) {
    wait_until("redo must complete", || match engine.redo() {
        Err(layer_core::DocumentError::InvalidLayerOperation("Raster backing is busy; retry the edit")) => {
            engine.render_frame().unwrap();
            engine.backend_mut().wait_idle().unwrap();
            Err(())
        }
        Ok(true) => Ok(()),
        other => panic!("unexpected redo result: {other:?}"),
    });
    settle(engine);
}

fn make_pen_stroke(first: u64, points: &[([f32; 2], f32, u64)]) -> Vec<PenEvent> {
    points
        .iter()
        .enumerate()
        .map(|(i, &(pos, pressure, ts))| {
            let phase = if i == 0 {
                PenPhase::Down
            } else if i + 1 == points.len() {
                PenPhase::Up
            } else {
                PenPhase::Move
            };
            PenEvent {
                timestamp_ns: ts,
                pressure,
                ..pen(first + i as u64, phase, pos, SampleFlags::PRIMARY)
            }
        })
        .collect()
}

fn run_grouped(
    extent: [u32; 2],
    blend: BlendSpace,
    brush: &BrushSnapshot,
    events: &[PenEvent],
    cadence: usize,
) -> Vec<[f32; 4]> {
    let depth = if blend == BlendSpace::Perceptual { SampleDepth::U8 } else { SampleDepth::F32 };
    let doc = doc_with_blend(extent, depth, blend);
    let (mut input, mut eng) = engine(doc, brush.clone(), extent, false);
    prepare_test_textures(eng.backend_mut());
    eng.set_brush(brush.clone()).unwrap();
    settle(&mut eng);
    draw(&mut eng, &mut input, events, cadence);
    canonical_pixels(eng.backend_mut())
}

#[test]
fn second_brush_frame_grouping_matches_across_joins_and_engines() {
    let extent = [256, 128];
    let events = stroke(1, 18, |t| ([24.0 + 190.0 * t, 64.0 + 18.0 * (t * 6.0).sin()], 0.4 + 0.5 * t));
    let main_tip = BrushTip::Mask(AssetId::from("test:sb-main-tip"));
    let sec_tip = BrushTip::Mask(AssetId::from("test:sb-sec-tip"));
    for blend in [BlendSpace::Linear, BlendSpace::Perceptual] {
        for wet in [false, true] {
            for join in [SecondBrushJoin::Difference, SecondBrushJoin::Multiply, SecondBrushJoin::Normal] {
                let mut main = plain_dry_brush(28.0);
                main.tip = main_tip.clone();
                main.opacity = 0.85;
                if wet {
                    main.wet_mix = BrushWetMix {
                        charge: 0.7,
                        pull: 0.6,
                        dilution: 0.3,
                        ..Default::default()
                    };
                    main.color_dynamics.secondary_color_rgba_linear = [0.1, 0.7, 0.2, 1.0];
                }
                let mut sub = second_sub_brush();
                sub.tip = sec_tip.clone();
                sub.opacity = 0.8;
                let brush = with_second(main, sub, join, 0.75, 0.6, 4.0);
                let all = run_grouped(extent, blend, &brush, &events, events.len());
                let by1 = run_grouped(extent, blend, &brush, &events, 1);
                let by3 = run_grouped(extent, blend, &brush, &events, 3);
                assert!(all.iter().any(|p| p[3] > 0.1), "{blend:?} wet={wet} {join:?} must paint");
                assert_eq!(by1, all, "{blend:?} wet={wet} {join:?}: frames of 1 != all at once");
                assert_eq!(by3, all, "{blend:?} wet={wet} {join:?}: frames of 3 != all at once");
            }
        }
    }
}

#[test]
fn second_brush_live_finished_undo_redo_and_edit_last_stroke_match_with_second_only_last_frame() {
    let extent = [256, 128];
    for join in [SecondBrushJoin::Difference, SecondBrushJoin::Normal] {
        let mut main = plain_dry_brush(36.0);
        main.opacity = 0.85;
        let mut sub = second_sub_brush();
        sub.path.continuous_rate_hz = 10.0;
        sub.path.jitter_across = 0.8;
        let brush = with_second(main, sub, join, 0.85, 0.5, 4.0);
        let doc = doc_with_blend(extent, SampleDepth::F32, BlendSpace::Linear);
        let (mut input, mut eng) = engine(doc, brush.clone(), extent, false);
        eng.set_live_contact(Some(LiveContactMetadata {
            preset_id: 77,
            contact_generation: 1,
            primary_color_linear: brush.color_rgba_linear,
        }));

        let move_events = [
            PenEvent { timestamp_ns: 10_000_000, pressure: 0.8, ..pen(1, PenPhase::Down, [60.0, 64.0], SampleFlags::PRIMARY) },
            PenEvent { timestamp_ns: 20_000_000, pressure: 0.8, ..pen(2, PenPhase::Move, [150.0, 64.0], SampleFlags::PRIMARY) },
        ];
        for ev in move_events {
            input.push(ev).unwrap();
            eng.capture_queued_contact(ev);
        }
        render_ready_at(&mut eng, 20_000_000);
        let before_hold = canonical_pixels(eng.backend_mut());

        for step in 1..=6u64 {
            render_ready_at(&mut eng, 20_000_000 + step * 120_000_000);
        }
        let live_after_hold = canonical_pixels(eng.backend_mut());
        assert_ne!(live_after_hold, before_hold, "{join:?}: timed hold must change pixels");

        let up = PenEvent { timestamp_ns: 740_000_000, pressure: 0.8, ..pen(3, PenPhase::Up, [150.0, 64.0], SampleFlags::PRIMARY) };
        input.push(up).unwrap();
        eng.capture_queued_contact(up);
        render_ready_at(&mut eng, 740_000_000);
        settle_live(&mut eng);
        let finished = canonical_pixels(eng.backend_mut());
        let max_diff = max_pixel_diff(&live_after_hold, &finished);
        assert!(
            max_diff <= 1e-6,
            "{join:?}: live after second-only last frame must match finished: max_diff={max_diff}",
        );

        let mut edited = brush.clone();
        edited.second_brush.as_mut().unwrap().strength = 0.35;
        assert_eq!(eng.settle_last_stroke(LiveBrushEdit::replace(edited.clone())), LiveEditSubmitResult::Accepted);
        settle_live(&mut eng);
        let edited_px = canonical_pixels(eng.backend_mut());
        assert_ne!(edited_px, finished, "{join:?}: Edit Last Stroke must update second-only hold");
        assert_eq!(eng.settle_last_stroke(LiveBrushEdit::replace(brush.clone())), LiveEditSubmitResult::Accepted);
        settle_live(&mut eng);
        assert_eq!(canonical_pixels(eng.backend_mut()), finished, "{join:?}: restoring brush via Edit Last Stroke matches finished");

        retry_undo(&mut eng);
        let undone = canonical_pixels(eng.backend_mut());
        assert!(undone.iter().all(|p| p[3] == 0.0), "{join:?}: undo must clear canvas");
        assert!(tiles(&eng).is_empty(), "{join:?}: undo must leave no tiles");

        retry_redo(&mut eng);
        assert_eq!(canonical_pixels(eng.backend_mut()), finished, "{join:?}: redo must match finished");
    }

    let mut main = plain_dry_brush(36.0);
    main.shape.follow_direction = 1.0;
    let sub = second_sub_brush();
    let tap_brush = with_second(main, sub, SecondBrushJoin::Normal, 1.0, 0.5, 6.0);
    let doc = doc_with_blend(extent, SampleDepth::F32, BlendSpace::Linear);
    let doc_warm = doc.clone();
    let (mut input, mut eng) = engine(doc, tap_brush.clone(), extent, true);
    crate::test_support::start_up(eng.backend_mut(), &doc_warm, &tap_brush, false);
    eng.set_live_contact(Some(LiveContactMetadata {
        preset_id: 78,
        contact_generation: 1,
        primary_color_linear: tap_brush.color_rgba_linear,
    }));
    let down = PenEvent { timestamp_ns: 10_000_000, pressure: 0.8, ..pen(10, PenPhase::Down, [96.0, 64.0], SampleFlags::PRIMARY) };
    input.push(down).unwrap();
    eng.capture_queued_contact(down);
    render_ready_at(&mut eng, 10_000_000);
    let live_tap = canonical_pixels(eng.backend_mut());
    assert!(live_tap.iter().any(|p| p[3] > 0.2), "held tap preview must paint both tips on the first frame");
    let up = PenEvent { timestamp_ns: 20_000_000, pressure: 0.8, ..pen(11, PenPhase::Up, [96.0, 64.0], SampleFlags::PRIMARY) };
    input.push(up).unwrap();
    eng.capture_queued_contact(up);
    render_ready_at(&mut eng, 20_000_000);
    settle_live(&mut eng);
    let finished_tap = canonical_pixels(eng.backend_mut());
    let tap_diff = max_pixel_diff(&live_tap, &finished_tap);
    assert!(tap_diff <= 1e-6, "PenUp releases the same two-tip print the live tap previewed: diff={tap_diff}");
    assert_eq!(eng.settle_last_stroke(LiveBrushEdit::replace(tap_brush)), LiveEditSubmitResult::Accepted);
    settle_live(&mut eng);
    assert_eq!(canonical_pixels(eng.backend_mut()), finished_tap, "Edit Last Stroke on second-only tap must match");
    retry_undo(&mut eng);
    assert!(canonical_pixels(eng.backend_mut()).iter().all(|p| p[3] == 0.0));
    retry_redo(&mut eng);
    assert_eq!(canonical_pixels(eng.backend_mut()), finished_tap);
}

#[test]
fn second_brush_strength_zero_equals_solo_bit_for_bit() {
    let extent = [128, 128];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(extent, color);
    let tid = target(&doc);
    let dabs: Vec<Dab> = (0..12)
        .map(|i| {
            let mut d = make_dab([28.0 + 6.0 * i as f32, 64.0], 18.0, [0.7, 0.2, 0.1, 1.0], 0.65, 0.75);
            d.contact = [1.0, 0.0, i as f32 * 0.25, 1.0];
            d
        })
        .collect();
    let mut with_hits = dabs.clone();
    with_hits.extend((0..12).map(|i| second_hit(28.0 + 6.0 * i as f32, 64.0, 24.0)));

    #[derive(Clone, Copy, Debug)]
    enum Kind { Dry, Wet, Ordered, Recursive }

    for kind in [Kind::Dry, Kind::Wet, Kind::Ordered, Kind::Recursive] {
        for opacity in [1.0f32, 0.5] {
            for wet_edge in [0.0f32, 0.8] {
                if matches!(kind, Kind::Recursive) && wet_edge > 0.0 {
                    continue;
                }
                let make_base = || {
                    let mut b = plain_dry_brush(36.0);
                    b.opacity = opacity;
                    b.rendering.accumulation = BrushAccumulation::Flow;
                    b.rendering.wet_edge = wet_edge;
                    match kind {
                        Kind::Dry => {}
                        Kind::Wet => {
                            b.wet_mix = BrushWetMix { charge: 0.7, pull: 0.5, dilution: 0.3, ..Default::default() };
                        }
                        Kind::Ordered => {
                            b.stabilization.filter = layer_core::InputFilter::Ordered;
                            b.rendering.accumulation = BrushAccumulation::Gradual;
                        }
                        Kind::Recursive => {
                            b.stabilization.filter = layer_core::InputFilter::Ordered;
                            b.rendering.accumulation = BrushAccumulation::Gradual;
                            b.options = Some(Arc::new(BrushOptions { recursive_mixing: true, ..Default::default() }));
                        }
                    }
                    b
                };
                let solo_style = DabStyle::for_brush(&make_base(), StrokeTool::Brush);
                let mut r_solo = WgpuRasterizer::new_native_headless(color).unwrap();
                let solo_px = paint_frames(&mut r_solo, &doc, extent, &solo_style, std::slice::from_ref(&dabs));
                assert!(solo_px.iter().any(|p| p[3] > 0.05), "{kind:?} op={opacity} we={wet_edge}");

                for join in [SecondBrushJoin::Multiply, SecondBrushJoin::Difference, SecondBrushJoin::Normal] {
                    let mut b = make_base();
                    b.second_brush = Some(BrushSecond {
                        brush: Box::new(second_sub_brush()),
                        join,
                        strength: 0.0,
                        size_ratio: 1.0,
                        size_offset: 0.0,
                        main_size: None,
                        main_flow: None,
                    });
                    let mut pair_style = DabStyle::for_brush(&b, StrokeTool::Brush);
                    let mut sec_style = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
                    sec_style.opacity = 0.8;
                    pair_style.second_brush = Some(Box::new(layer_render::SecondBrushStyle {
                        style: sec_style,
                        join,
                        strength: 0.0,
                    }));
                    let mut r_pair = WgpuRasterizer::new_native_headless(color).unwrap();
                    let batch = make_batch(tid, 7, DabBatchKind::Persistent, true, true, 0, with_hits.len() as u32, pair_style, extent);
                    submit_settled(&mut r_pair, FramePacket { dabs: &with_hits, dab_batches: &[batch], ..packet(doc.scene(), extent) });
                    let pair_px = canonical_pixels(&mut r_pair);
                    let solo_bits: Vec<[u32; 4]> = solo_px.iter().map(|p| p.map(f32::to_bits)).collect();
                    let pair_bits: Vec<[u32; 4]> = pair_px.iter().map(|p| p.map(f32::to_bits)).collect();
                    assert_eq!(pair_bits, solo_bits, "{kind:?} op={opacity} we={wet_edge} {join:?}: strength 0 must equal solo bit-for-bit");
                }
            }
        }
    }
}

#[test]
fn an_ordered_wet_edge_dims_the_main_brush_before_the_second_joins() {
    let extent = [128, 128];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(extent, color);
    for wet in [false, true] {
        let alpha = |second: Option<SecondBrushJoin>| {
            let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
            let full_tip = solid_mask(&mut r, "test:sb-edge-order", 255);
            let mut style = if wet {
                DabStyle::for_brush(
                    &wet_test_brush(BrushWetMix { charge: 1.0, pull: 0.0, dilution: 0.0, ..Default::default() }, BrushAccumulation::Max),
                    StrokeTool::Brush,
                )
            } else {
                stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal)
            };
            style.ordered_stamp = true;
            style.tip = full_tip.clone();
            style.rendering.wet_edge = 1.0;
            let mut main_dab = make_dab([64.0, 64.0], 24.0, [0.2, 0.2, 0.2, 1.0], 1.0, 1.0);
            main_dab.material[2] = 1.0;
            let mut dabs = vec![main_dab];
            if let Some(join) = second {
                let mut sec_style = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
                sec_style.tip = full_tip;
                style.second_brush = Some(Box::new(layer_render::SecondBrushStyle { style: sec_style, join, strength: 1.0 }));
                dabs.push(second_hit(64.0, 64.0, 24.0));
            }
            pixel_at(&paint_frames(&mut r, &doc, extent, &style, &[dabs]), extent[0], 64, 64)[3]
        };
        let alone = alpha(None);
        assert!((alone - 0.783).abs() < 5e-3, "wet={wet}: a full wet edge dims full coverage, got {alone}");
        assert!((alpha(Some(SecondBrushJoin::Darken)) - alone).abs() < 5e-3, "wet={wet}: Darken keeps the dimmed main brush");
        let joined = alpha(Some(SecondBrushJoin::Lighten));
        assert!(joined > 0.995, "wet={wet}: a full second brush lightens the dimmed main brush to full, got {joined}");
    }
}

#[test]
fn second_brush_normal_exact_rules_rim_and_cross_page_undo() {
    let extent = [128, 128];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(extent, color);

    for wet in [false, true] {
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        let half_tip = solid_mask(&mut r, "test:sb-half-127", 127);
        let full_tip = solid_mask(&mut r, "test:sb-full-255", 255);
        let mut style = if wet {
            DabStyle::for_brush(
                &wet_test_brush(BrushWetMix { charge: 1.0, pull: 0.0, dilution: 0.0, ..Default::default() }, BrushAccumulation::Max),
                StrokeTool::Brush,
            )
        } else {
            stamp_style(BrushAccumulation::Max, 0.5, BlendSpace::Linear, BrushBlendMode::Normal)
        };
        style.opacity = 0.5;
        style.tip = half_tip;
        style.rendering.wet_edge = 1.0;
        style.stroke_color = Some([0.0, 0.0, 1.0]);
        let mut sec_style = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        sec_style.tip = full_tip;
        style.second_brush = Some(Box::new(layer_render::SecondBrushStyle {
            style: sec_style,
            join: SecondBrushJoin::Normal,
            strength: 1.0,
        }));
        let mut main_dab = make_dab([32.0, 32.0], 14.0, [1.0, 0.0, 0.0, 1.0], 1.0, 1.0);
        main_dab.material[2] = 1.0;
        let sec_inside_tile = second_hit(32.0, 32.0, 26.0);
        let sec_outside_tile = second_hit(96.0, 32.0, 14.0);
        let pixels = paint_frames(&mut r, &doc, extent, &style, &[vec![main_dab, sec_inside_tile, sec_outside_tile]]);

        let center = pixel_at(&pixels, extent[0], 32, 32);
        assert!((center[3] - 0.9375).abs() < 2e-3, "wet={wet} center alpha={} expected 0.9375", center[3]);
        let un_r = center[0] / center[3];
        let un_b = center[2] / center[3];
        assert!((un_r - un_b).abs() < 0.02 && un_r > 0.1 && un_b > 0.1, "wet={wet} center half of each color: r={un_r} b={un_b}");

        let same_tile_untouched = pixel_at(&pixels, extent[0], 12, 32);
        assert!((same_tile_untouched[3] - 0.5).abs() < 2e-3, "wet={wet} untouched pixel inside 64px depth tile must get 0 rim: got {}", same_tile_untouched[3]);
        assert!(same_tile_untouched[0].abs() < 1e-4 && (same_tile_untouched[2] / same_tile_untouched[3] - 1.0).abs() < 2e-3, "wet={wet} same-tile untouched color={same_tile_untouched:?}");

        let other_tile_untouched = pixel_at(&pixels, extent[0], 96, 32);
        assert!((other_tile_untouched[3] - 0.5).abs() < 2e-3, "wet={wet} untouched pixel outside depth tile must get 0 rim: got {}", other_tile_untouched[3]);
        assert!(other_tile_untouched[0].abs() < 1e-4 && (other_tile_untouched[2] / other_tile_untouched[3] - 1.0).abs() < 2e-3, "wet={wet} other-tile untouched color={other_tile_untouched:?}");
    }

    for ordered in [false, true] {
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        let full_tip = solid_mask(&mut r, "test:sb-rec-full", 255);
        let mut style = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        style.ordered_stamp = ordered;
        style.recursive_mixing = true;
        style.recursive_opacity = 0.5;
        style.opacity = 1.0;
        style.tip = full_tip.clone();
        style.stroke_color = Some([0.0, 0.0, 1.0]);
        let mut sec_style = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        sec_style.tip = full_tip;
        style.second_brush = Some(Box::new(layer_render::SecondBrushStyle {
            style: sec_style,
            join: SecondBrushJoin::Normal,
            strength: 1.0,
        }));
        let dabs = vec![
            make_dab([64.0, 64.0], 24.0, [1.0, 0.0, 0.0, 1.0], 0.5, 1.0),
            second_hit(64.0, 64.0, 24.0),
        ];
        let px = paint_frames(&mut r, &doc, extent, &style, &[dabs]);
        let c = pixel_at(&px, extent[0], 64, 64);
        assert!((c[3] - 0.75).abs() < 2e-3, "ordered={ordered} recursive alpha={} expected 0.75", c[3]);
        assert!((c[0] / c[3] - (2.0 / 3.0)).abs() < 2e-3, "ordered={ordered} main share={} expected 2/3", c[0] / c[3]);
        assert!((c[2] / c[3] - (1.0 / 3.0)).abs() < 2e-3, "ordered={ordered} second share={} expected 1/3", c[2] / c[3]);
    }

    for wet in [false, true] {
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        let full_tip = solid_mask(&mut r, "test:sb-faint-full", 255);
        let mut style = if wet {
            DabStyle::for_brush(
                &wet_test_brush(BrushWetMix { charge: 1.0, pull: 0.0, dilution: 0.0, ..Default::default() }, BrushAccumulation::Max),
                StrokeTool::Brush,
            )
        } else {
            stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal)
        };
        style.opacity = 1.0;
        style.stroke_color = Some([0.2, 0.8, 0.4]);
        let mut sec_style = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        sec_style.tip = full_tip;
        style.second_brush = Some(Box::new(layer_render::SecondBrushStyle {
            style: sec_style,
            join: SecondBrushJoin::Normal,
            strength: 1.0,
        }));
        let faint = Dab { flow: 1.0 / 65535.0, ..second_hit(64.0, 64.0, 20.0) };
        let px = paint_frames(&mut r, &doc, extent, &style, &[vec![faint]]);
        let c = pixel_at(&px, extent[0], 64, 64);
        let expected_a = 1.0 / 65535.0;
        assert!((c[3] - expected_a).abs() < 1e-6, "wet={wet} faint alpha={} expected {expected_a}", c[3]);
        let rgb = [c[0] / c[3], c[1] / c[3], c[2] / c[3]];
        for ch in 0..3 {
            assert!((rgb[ch] - [0.2, 0.8, 0.4][ch]).abs() < 1e-3, "wet={wet} faint rgb={rgb:?}");
        }
    }

    let mix_colors = |blend_space: BlendSpace| {
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        let full_tip = solid_mask(&mut r, "test:sb-mix-full", 255);
        let mut style = stamp_style(BrushAccumulation::Max, 1.0, blend_space, BrushBlendMode::Normal);
        style.tip = full_tip.clone();
        style.stroke_color = Some([0.0, 1.0, 0.0]);
        let mut sec_style = stamp_style(BrushAccumulation::Max, 1.0, blend_space, BrushBlendMode::Normal);
        sec_style.tip = full_tip;
        style.second_brush = Some(Box::new(layer_render::SecondBrushStyle {
            style: sec_style,
            join: SecondBrushJoin::Normal,
            strength: 1.0,
        }));
        let dabs = vec![
            make_dab([64.0, 64.0], 24.0, [1.0, 0.0, 0.0, 1.0], 0.5, 1.0),
            second_hit(64.0, 64.0, 24.0),
        ];
        pixel_at(&paint_frames(&mut r, &doc, extent, &style, &[dabs]), extent[0], 64, 64)
    };
    let lin = mix_colors(BlendSpace::Linear);
    let perc = mix_colors(BlendSpace::Perceptual);
    assert!((lin[0] - 0.5).abs() < 2e-3 && (lin[1] - 0.5).abs() < 2e-3, "linear mix={lin:?}");
    assert!((perc[0] - 0.214).abs() < 0.01 && (perc[1] - 0.214).abs() < 0.01, "perceptual mix={perc:?}");

    for (keep, alpha_locked) in [(true, false), (false, true)] {
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        let full_tip = solid_mask(&mut r, "test:sb-lock-full", 255);
        let mut style = if keep {
            DabStyle::for_brush(
                &wet_test_brush(
                    BrushWetMix { charge: 0.8, pull: 0.2, dilution: 0.2, transparency: WetTransparency::Keep, ..Default::default() },
                    BrushAccumulation::Max,
                ),
                StrokeTool::Brush,
            )
        } else {
            stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal)
        };
        style.alpha_locked = alpha_locked;
        style.stroke_color = Some([0.0, 0.0, 1.0]);
        let mut sec_style = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        sec_style.tip = full_tip;
        style.second_brush = Some(Box::new(layer_render::SecondBrushStyle {
            style: sec_style,
            join: SecondBrushJoin::Normal,
            strength: 1.0,
        }));
        let tid = target(&doc);
        let ground_style = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        let ground_dab = make_dab([32.0, 64.0], 20.0, [0.8, 0.2, 0.1, 0.5], 1.0, 1.0);
        let gb = make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 1, ground_style, extent);
        submit_settled(&mut r, FramePacket { reset_layers: true, dabs: &[ground_dab], dab_batches: &[gb], ..packet(doc.scene(), extent) });
        let hits = vec![second_hit(32.0, 64.0, 20.0), second_hit(96.0, 64.0, 20.0)];
        let px = paint_frames(&mut r, &doc, extent, &style, &[hits]);
        assert_eq!(pixel_at(&px, extent[0], 96, 64)[3], 0.0, "keep={keep} locked={alpha_locked}: clear paper must stay empty");
        let on_paint = pixel_at(&px, extent[0], 32, 64);
        assert!((on_paint[3] - 0.5).abs() < 2e-3, "keep={keep} locked={alpha_locked}: painted alpha stays 0.5, got {}", on_paint[3]);
        assert!(on_paint[2] > 0.4, "keep={keep} locked={alpha_locked}: second color still paints on existing alpha: {on_paint:?}");
    }

    let wide = [512, 256];
    let mut main = plain_dry_brush(24.0);
    main.spacing = 0.5;
    let mut sub = second_sub_brush();
    sub.spacing = 0.5;
    sub.path.jitter_across = 0.0;
    let brush = with_second(main, sub, SecondBrushJoin::Normal, 1.0, 0.0, 220.0);
    let wide_doc = doc_with_blend(wide, SampleDepth::F32, BlendSpace::Linear);
    let (mut input, mut eng) = engine(wide_doc, brush, wide, false);
    let cross_events = make_pen_stroke(1, &[([185.0, 128.0], 0.8, 10_000_000), ([195.0, 128.0], 0.8, 20_000_000)]);
    for ev in &cross_events {
        input.push(*ev).unwrap();
    }
    eng.render_frame_at(10_000_000).unwrap();
    eng.render_frame_at(20_000_000).unwrap();
    settle(&mut eng);
    let cross_px = canonical_pixels(eng.backend_mut());
    assert!(pixel_at(&cross_px, wide[0], 280, 128)[3] > 0.5, "Normal second brush must paint page [1, 0]");
    assert!(tiles(&eng).keys().any(|k| k.coordinate[0] == 1), "page [1, 0] must be stored in document tiles");
    retry_undo(&mut eng);
    assert!(canonical_pixels(eng.backend_mut()).iter().all(|p| p[3] == 0.0), "undo must clear cross-page Normal stroke");
    assert!(tiles(&eng).is_empty(), "undo must remove page [1, 0] tile");
}

#[test]
fn second_brush_mirror_symmetry_and_selection_run_once_after_accumulation() {
    let extent = [512, 256];
    for join in [SecondBrushJoin::Multiply, SecondBrushJoin::Normal] {
        let mut main = plain_dry_brush(40.0);
        main.flow = 0.5;
        main.spacing = 0.5;
        let mut sub = second_sub_brush();
        sub.flow = 0.5;
        sub.spacing = 0.5;
        sub.path.jitter_across = 0.0;
        let brush = with_second(main, sub, join, 1.0, 1.0, 0.0);
        let doc = doc_with_blend(extent, SampleDepth::F32, BlendSpace::Linear);
        let (mut input, mut eng) = engine(doc, brush.clone(), extent, false);
        let ruler = Ruler::new(
            PortableId::random(),
            RulerGeometry::Symmetry {
                center: Point { x: 256.0, y: 128.0 },
                end: Point { x: 256.0, y: 0.0 },
                mode: SymmetryMode::Mirror,
                sections: 2,
            },
        );
        let edit = eng.document().ruler_edit(vec![ruler]).unwrap();
        eng.apply_edit(edit).unwrap();
        settle(&mut eng);

        let evs = make_pen_stroke(1, &[([248.0, 128.0], 1.0, 10_000_000), ([248.0, 128.0], 1.0, 20_000_000)]);
        draw(&mut eng, &mut input, &evs, 1);
        let px = canonical_pixels(eng.backend_mut());
        let expected = join.combine(0.5, 0.5, 1.0);
        let on_axis = pixel_at(&px, extent[0], 256, 128)[3];
        assert!(
            (on_axis - expected).abs() < 3e-3,
            "{join:?}: overlapping mirrored halves under Max must stay 0.5 before one join: got {on_axis}, expected {expected}"
        );
        for x in 210..256u32 {
            let l = pixel_at(&px, extent[0], x, 128)[3];
            let r = pixel_at(&px, extent[0], 511 - x, 128)[3];
            assert!((l - r).abs() < 1e-2, "{join:?}: mirror asymmetry at x={x}: {l} vs {r}");
        }
    }

    let sel_extent = [128, 128];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(sel_extent, color);
    let half_word = u32::from_le_bytes([128, 128, 128, 128]);
    let sel_pixels = Arc::new(SelectionPixels::bytes(sel_extent, [0, 0, 128, 128], vec![half_word; (128 / 4) * 128]).unwrap());
    let sel = Arc::new(Selection::pixels(sel_pixels));
    for ordered in [false, true] {
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        let full_tip = solid_mask(&mut r, "test:sb-sel-full", 255);
        let mut style = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        style.ordered_stamp = ordered;
        style.tip = full_tip.clone();
        style.selection = Some(sel.clone());
        let mut sec_style = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        sec_style.tip = full_tip;
        style.second_brush = Some(Box::new(layer_render::SecondBrushStyle {
            style: sec_style,
            join: SecondBrushJoin::Multiply,
            strength: 1.0,
        }));
        let dabs = vec![
            make_dab([64.0, 64.0], 24.0, [0.5, 0.2, 0.8, 1.0], 0.8, 1.0),
            Dab { flow: 0.6, ..second_hit(64.0, 64.0, 24.0) },
        ];
        let px = paint_frames(&mut r, &doc, sel_extent, &style, &[dabs]);
        let expected = 0.8 * 0.6 * (128.0 / 255.0);
        let got = pixel_at(&px, sel_extent[0], 64, 64)[3];
        assert!((got - expected).abs() < 3e-3, "ordered={ordered} selection once after join: got {got} expected {expected}");
    }
}

#[test]
fn second_brush_every_join_finish_second_and_two_colors() {
    use SecondBrushJoin::*;
    let extent = [128, 128];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(extent, color);

    let eval_gpu = |join: SecondBrushJoin, m: f32, s: f32, k: f32| -> f32 {
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        let full_tip = solid_mask(&mut r, "test:sb-join-full", 255);
        let mut style = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        style.tip = full_tip.clone();
        let mut sec_style = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        sec_style.tip = full_tip;
        style.second_brush = Some(Box::new(layer_render::SecondBrushStyle { style: sec_style, join, strength: k }));
        let mut dabs = Vec::new();
        if m > 0.0 {
            dabs.push(make_dab([64.0, 64.0], 24.0, [0.3, 0.5, 0.7, 1.0], m, 1.0));
        }
        if s > 0.0 {
            dabs.push(Dab { flow: s, ..second_hit(64.0, 64.0, 24.0) });
        }
        pixel_at(&paint_frames(&mut r, &doc, extent, &style, &[dabs]), extent[0], 64, 64)[3]
    };

    for join in SecondBrushJoin::ACTIVE {
        for (m, s, k) in [(0.6, 0.4, 1.0), (0.3, 0.75, 0.7)] {
            let got = eval_gpu(join, m, s, k);
            let exp = join.combine(m, s, k);
            assert!((got - exp).abs() < 3e-3, "{join:?} m={m} s={s} k={k}: got {got} expected {exp}");
        }
    }

    for (m, s, k, want) in [
        (0.0, 0.0, 1.0, 0.0),
        (0.0, 1.0, 1.0, 0.0),
        (2.0 / 255.0, 0.0, 1.0, 4.0 / 255.0),
        (0.5, 0.0, 1.0, 1.0),
        (0.5, 0.5, 1.0, 0.75),
        (0.5, 1.0, 1.0, 0.5),
        (0.8, 0.2, 1.0, 1.0),
        (0.4, 0.0, 0.5, 0.6),
        (0.7, 0.0, 0.5, 0.85),
    ] {
        let got = eval_gpu(LinearHeight, m, s, k);
        assert!((got - want).abs() < 1e-3, "LinearHeight m={m} s={s} k={k}: got {got} expected {want}");
    }
    for (m, s, k, want) in [
        (0.0, 0.0, 1.0, 0.0),
        (0.0, 1.0, 1.0, 0.0),
        (1.0, 0.25, 1.0, 0.5),
        (0.6, 0.5, 1.0, 0.6),
        (0.4, 0.75, 1.0, 0.9),
        (0.8, 0.9, 1.0, 1.0),
        (0.5, 0.0, 1.0, 0.0),
        (0.5, 0.0, 0.5, 0.25),
        (0.4, 0.8, 0.5, 0.7),
    ] {
        let got = eval_gpu(LinearLight, m, s, k);
        assert!((got - want).abs() < 1e-3, "LinearLight m={m} s={s} k={k}: got {got} expected {want}");
    }
    assert_eq!(eval_gpu(Wash, 0.5, 0.0, 1.0), 0.0, "Wash keeps zero on empty second mask");

    assert_eq!(eval_gpu(ColorBurn, 65534.0 / 65535.0, 0.0, 1.0), 0.0, "ColorBurn at s=0, m<1 must be 0");
    assert_eq!(eval_gpu(ColorBurn, 1.0, 0.0, 1.0), 1.0, "ColorBurn at s=0, m=1 must jump to 1");
    assert_eq!(eval_gpu(HardMix, 65534.0 / 65535.0, 0.0, 1.0), 0.0, "HardMix m+s<1 must be 0");
    assert!((eval_gpu(HardMix, 0.5, 0.5, 1.0) - 1.0).abs() < 1e-4, "HardMix m+s==1 must be 1");

    let faint_m = 2.0 / 255.0;
    for starred in [Lighten, ColorDodge, HardMix, Difference, Divide, LinearLight] {
        let got_inc = eval_gpu(starred, faint_m, 1.0, 1.0);
        let exp_inc = starred.combine(faint_m, 1.0, 1.0);
        assert!((got_inc - exp_inc).abs() < 2e-3, "starred {starred:?} damped increase: got {got_inc} expected {exp_inc}");
    }
    let got_dec = eval_gpu(HardMix, faint_m, 0.0, 1.0);
    assert_eq!(got_dec, 0.0, "starred decrease must not be damped");

    {
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        let full_tip = solid_mask(&mut r, "test:sb-fin-full", 255);
        let grain_id = AssetId::from("test:sb-fin-grain");
        r.prepare_asset(
            &grain_id,
            HostImage { width: 16, height: 16, stride: 16, format: PixelFormat::R8Unorm, bytes: &vec![128u8; 256] },
        )
        .unwrap();
        let mut style = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        style.tip = full_tip.clone();
        let mut sec_style = stamp_style(BrushAccumulation::Max, 0.5, BlendSpace::Linear, BrushBlendMode::Normal);
        sec_style.ordered_stamp = true;
        sec_style.tip = full_tip;
        sec_style.rendering.wet_edge = 0.6;
        sec_style.rendering.alpha_threshold = 0.1;
        sec_style.rendering.alpha_cutoff_mode = AlphaCutoffMode::Hard;
        sec_style.grain = Some(BrushGrain {
            texture: Some(grain_id),
            depth: 0.5,
            placement: GrainPlacement::PerStroke,
            mode: GrainBlendMode::Multiply,
            ..Default::default()
        });
        style.second_brush = Some(Box::new(layer_render::SecondBrushStyle {
            style: sec_style,
            join: Multiply,
            strength: 1.0,
        }));
        let dabs = vec![
            make_dab([64.0, 64.0], 24.0, [0.4, 0.4, 0.8, 1.0], 1.0, 1.0),
            Dab { flow: 0.6, ..second_hit(64.0, 64.0, 24.0) },
        ];
        let px = paint_frames(&mut r, &doc, extent, &style, &[dabs]);
        assert!((pixel_at(&px, extent[0], 64, 64)[3] - 0.5).abs() < 3e-3, "finish_second hard-cut + 0.5 opacity must yield s=0.5");
    }

    {
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        let full_tip = solid_mask(&mut r, "test:sb-tc-full", 255);
        let split_tip = second_tip_image(&mut r, "test:sb-tc-split", |d| if d < 0.5 { 255 } else { 0 });
        let mut b = plain_dry_brush(48.0);
        b.tip = full_tip.clone();
        b.color_rgba_linear = [0.9, 0.1, 0.1, 1.0];
        b.color_dynamics.secondary_color_rgba_linear = [0.1, 0.9, 0.1, 1.0];
        b.wet_mix = BrushWetMix { charge: 1.0, pull: 0.1, dilution: 0.0, ..Default::default() };
        b.second_color = Some(TipSecondColor { tip: split_tip, strength: 1.0 });
        let mut sub = second_sub_brush();
        sub.tip = full_tip;
        sub.opacity = 0.5;
        let b = with_second(b, sub, Multiply, 1.0, 1.0, 0.0);
        let style = DabStyle::for_brush(&b, StrokeTool::Brush);
        assert!(style.second_color_tip.is_some() && style.second_brush.is_some());
        let mut main_dab = make_dab([64.0, 64.0], 24.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0);
        main_dab.material[2] = 1.0;
        let px = paint_frames(&mut r, &doc, extent, &style, &[vec![main_dab, second_hit(64.0, 64.0, 24.0)]]);
        let center = pixel_at(&px, extent[0], 64, 64);
        assert!((center[3] - 0.5).abs() < 3e-3, "two colors + second brush Multiply opacity: got {}", center[3]);
        assert!(center[1] > center[0] * 2.0, "two colors must paint green secondary in center alongside second brush: {center:?}");
    }
}

fn recipe_asset(checksum: &str) -> Option<AssetId> {
    let id = match checksum {
        "3fb8582495e1a34fa9dfd4ec1f06b4d93025a8ffe058de75b10920f9b2eaaf60" => "builtin:brush-tip/dry-ink-sweep-v1",
        "fdb9fb27879d121c154e6f2047e80fe3fe87e699144f2bd0d04550ddb830b9df" => "builtin:brush-tip/ink-hairs-v1",
        "82c12834701f20311aedcf78bb4ec4cf30180eeabc763fd83c21b20961e56a3d" => "builtin:brush-tip/loaded-bristles-v1",
        "96865678ac884eb01b3eb2bd522e2f9a64316c521589d285d37ec2083c59a7fb" => "builtin:stroke-texture/dry-ink-v1",
        "ff2ce5ec0c160053a7f04bd979eea89e713a70cd15fde06bce24b746f3717411" => "builtin:brush-tip/ink-splash-natural-01-v1",
        "cbd8c34f3125b5ffdf61d88a29542450969f9c6c81113376c17893438cbfffc4" => "builtin:brush-tip/flicks-flecks-natural-01-v1",
        "304db51eef9cde3199ea831d74336fb5ad735048a3360962fed7d9f019d5a0df" => "builtin:brush-tip/flicks-flecks-natural-02-v1",
        "b605fcb289bc4ad26fc3840172a389f08f0b3f5053f01e51ecbb2288056719c7" => "builtin:brush-tip/dry-ink-tufts-v1",
        "ffc8b5005873a5580bd022711c479637992f3e32505197e32bebe646e1c9b7c3" => "builtin:stroke-texture/gouache-v1",
        "e936a6680d5d47dc6996d52d174ad8ad5d8df7cd36453b1f0802e1aefc191615" => "builtin:brush-tip/wax-stick-natural-v1",
        "2ecaa4c06330dfd506ce08498c253b8e4ef733ac3b2dd6ecdee59fc660cc4cb0" => "builtin:brush-tip/toothbrush-natural-01-v1",
        "80eff7d26f0e577e5faf74eae00358885df69935d9e7eb75d8e79bba78001132" => "builtin:brush-tip/toothbrush-natural-02-v1",
        _ => return None,
    };
    Some(AssetId::from(id))
}

fn compile_hand_recipe(text: &str) -> BrushSnapshot {
    let recipe = match layer_core::recipe::read(text.as_bytes()) {
        layer_core::recipe::Reading::Recipe(recipe) => *recipe,
        other => panic!("strict reader refused hand recipe: {other:?}"),
    };
    layer_core::recipe::compile(&recipe, &|_, id| recipe_asset(id)).expect("hand recipe compiles").brush
}

fn fnv_key(ids: &[&str]) -> u32 {
    ids.iter()
        .flat_map(|id| id.bytes().chain([0]))
        .fold(0x811c_9dc5, |hash, byte| (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193))
}

fn hand_built_rain_ink() -> BrushSnapshot {
    use layer_core::{
        BrushCombine, BrushCondition, BrushCurve, BrushMapping, BrushRule, BrushSensor,
        BrushTarget, BrushTipImage, ColorMixSpace,
    };
    let mut main = BrushSnapshot {
        diameter: 40.0,
        spacing: 0.125,
        flow: 0.8,
        tip: BrushTip::Masks {
            assets: Arc::from([
                AssetId::from("builtin:brush-tip/dry-ink-sweep-v1"),
                AssetId::from("builtin:brush-tip/ink-hairs-v1"),
            ]),
            order: BrushTipOrder::Once,
        },
        tip_images: Arc::from([
            BrushTipImage {
                when: vec![BrushCondition { sensor: BrushSensor::FadeSteps, range: [Some(1.0), Some(2.0)] }],
                weight: 1.0,
                rules: Arc::from([]),
            },
            BrushTipImage {
                when: vec![BrushCondition { sensor: BrushSensor::FadeSteps, range: [Some(3.0), None] }],
                weight: 1.0,
                rules: Arc::from([]),
            },
        ]),
        tip_ids: Arc::from([Arc::from("split"), Arc::from("hairs")]),
        mappings: Arc::from([
            BrushMapping {
                sensor: BrushSensor::Pressure,
                target: BrushTarget::Diameter,
                combine: BrushCombine::Multiply,
                input_min: 0.0,
                input_max: 1.0,
                output_scale: 0.8,
                output_bias: 0.2,
                curve: BrushCurve::LINEAR,
                rule: None,
            },
            BrushMapping {
                sensor: BrushSensor::StrokeRandom,
                target: BrushTarget::Rotation,
                combine: BrushCombine::Add,
                input_min: 0.0,
                input_max: 1.0,
                output_scale: (6.0_f64.to_radians() - (-6.0_f64).to_radians()) as f32,
                output_bias: (-6.0_f64).to_radians() as f32,
                curve: BrushCurve::LINEAR,
                rule: Some(Arc::new(BrushRule {
                    key: fnv_key(&["reed", "turn"]),
                    curve: None,
                    when: Vec::new(),
                    scale: None,
                })),
            },
            BrushMapping {
                sensor: BrushSensor::StrokeDiameters,
                target: BrushTarget::Dilution,
                combine: BrushCombine::Replace,
                input_min: 0.0,
                input_max: 5.0,
                output_scale: 0.75,
                output_bias: 0.25,
                curve: BrushCurve::LINEAR,
                rule: None,
            },
        ]),
        grain: Some(BrushGrain {
            texture: Some(AssetId::from("builtin:stroke-texture/dry-ink-v1")),
            placement: GrainPlacement::FollowsStroke,
            mode: GrainBlendMode::Contact,
            contact_fill: 1.4,
            paper_tooth: 0.25,
            start_at_stroke_start: true,
            ..Default::default()
        }),
        wet_mix: BrushWetMix {
            charge: 0.7,
            pull: 0.6,
            mix_space: ColorMixSpace::Paint,
            driven: true,
            ..Default::default()
        },
        second_color: Some(TipSecondColor {
            tip: BrushTip::Mask(AssetId::from("builtin:brush-tip/loaded-bristles-v1")),
            strength: 0.7,
        }),
        ..Default::default()
    };
    main.shape.follow_direction = 1.0;
    main.rendering.wet_edge = 0.4;
    main.path.fade_steps = 1;
    main.stabilization.strength = 0.1;

    let mut flick = BrushSnapshot {
        diameter: 24.0,
        spacing: 0.5,
        opacity: 0.8,
        seed: fnv_key(&["flick"]),
        tip: BrushTip::Masks {
            assets: Arc::from([
                AssetId::from("builtin:brush-tip/ink-splash-natural-01-v1"),
                AssetId::from("builtin:brush-tip/flicks-flecks-natural-01-v1"),
            ]),
            order: BrushTipOrder::Repeat,
        },
        tip_images: Arc::from([
            BrushTipImage {
                when: vec![BrushCondition { sensor: BrushSensor::FadeSteps, range: [Some(0.0), Some(0.0)] }],
                weight: 1.0,
                rules: Arc::from([]),
            },
            BrushTipImage {
                when: vec![
                    BrushCondition { sensor: BrushSensor::Pressure, range: [Some(0.5), None] },
                    BrushCondition { sensor: BrushSensor::FadeSteps, range: [Some(1.0), None] },
                ],
                weight: 1.0,
                rules: Arc::from([BrushMapping {
                    sensor: BrushSensor::Random,
                    target: BrushTarget::ShiftAcross,
                    combine: BrushCombine::Add,
                    input_min: 0.0,
                    input_max: 1.0,
                    output_scale: 1.0,
                    output_bias: -0.5,
                    curve: BrushCurve::LINEAR,
                    rule: Some(Arc::new(BrushRule {
                        key: fnv_key(&["flick", "drops", "drift"]),
                        curve: None,
                        when: Vec::new(),
                        scale: None,
                    })),
                }]),
            },
        ]),
        tip_ids: Arc::from([Arc::from("landing"), Arc::from("drops")]),
        mappings: Arc::from([
            BrushMapping {
                sensor: BrushSensor::Pressure,
                target: BrushTarget::Diameter,
                combine: BrushCombine::Multiply,
                input_min: 0.0,
                input_max: 1.0,
                output_scale: 0.5,
                output_bias: 0.5,
                curve: BrushCurve::LINEAR,
                rule: None,
            },
            BrushMapping {
                sensor: BrushSensor::StrokeDiameters,
                target: BrushTarget::Flow,
                combine: BrushCombine::Multiply,
                input_min: 0.0,
                input_max: 12.0,
                output_scale: -1.0,
                output_bias: 1.0,
                curve: BrushCurve::LINEAR,
                rule: None,
            },
            BrushMapping {
                sensor: BrushSensor::StrokeRandom,
                target: BrushTarget::Rotation,
                combine: BrushCombine::Add,
                input_min: 0.0,
                input_max: 1.0,
                output_scale: (80.0_f64.to_radians() - (-80.0_f64).to_radians()) as f32,
                output_bias: (-80.0_f64).to_radians() as f32,
                curve: BrushCurve::LINEAR,
                rule: Some(Arc::new(BrushRule {
                    key: fnv_key(&["flick", "turn"]),
                    curve: None,
                    when: Vec::new(),
                    scale: None,
                })),
            },
        ]),
        ..Default::default()
    };
    flick.path.jitter_across = 0.6;
    flick.path.fade_steps = 1;
    flick.shape.count = 2;
    flick.stabilization.strength = 0.1;
    flick.wet_mix.mix_space = ColorMixSpace::Paint;
    with_second(main, flick, SecondBrushJoin::Normal, 0.75, 0.5, 4.0)
}

fn hand_built_pastel_salt() -> BrushSnapshot {
    use layer_core::{
        BrushCombine, BrushCondition, BrushCurve, BrushMapping, BrushRule, BrushRuleScale,
        BrushSensor, BrushTarget, BrushTipImage, ColorMixSpace,
    };
    let mut main = BrushSnapshot {
        diameter: 80.0,
        spacing: 0.125,
        flow: 1.0,
        opacity: 0.6,
        tip: BrushTip::Mask(AssetId::from("builtin:brush-tip/wax-stick-natural-v1")),
        tip_ids: Arc::from([Arc::from("flat")]),
        mappings: Arc::from([
            BrushMapping {
                sensor: BrushSensor::Pressure,
                target: BrushTarget::Diameter,
                combine: BrushCombine::Multiply,
                input_min: 0.0,
                input_max: 1.0,
                output_scale: 0.5,
                output_bias: 0.5,
                curve: BrushCurve::LINEAR,
                rule: None,
            },
            BrushMapping {
                sensor: BrushSensor::TiltMagnitude,
                target: BrushTarget::Aspect,
                combine: BrushCombine::Replace,
                input_min: 15.0_f64.to_radians() as f32,
                input_max: 65.0_f64.to_radians() as f32,
                output_scale: 2.0,
                output_bias: 1.0,
                curve: BrushCurve::LINEAR,
                rule: None,
            },
        ]),
        grain: Some(BrushGrain {
            texture: Some(AssetId::from(layer_core::paper::paper_asset_id("pastel_paper").as_str())),
            depth: 0.5,
            placement: GrainPlacement::PerStroke,
            mode: GrainBlendMode::Multiply,
            ..Default::default()
        }),
        ..Default::default()
    };
    main.rendering.accumulation = BrushAccumulation::Max;
    main.rendering.alpha_threshold = 0.3;
    main.rendering.anti_aliasing = false;
    main.shape.follow_tilt = 1.0;
    main.stabilization.strength = 0.1;
    main.wet_mix.mix_space = ColorMixSpace::Paint;

    let mut salt = BrushSnapshot {
        diameter: 16.0,
        spacing: 0.5,
        flow: 1.0,
        seed: fnv_key(&["salt"]),
        tip: BrushTip::Masks {
            assets: Arc::from([
                AssetId::from("builtin:brush-tip/toothbrush-natural-01-v1"),
                AssetId::from("builtin:brush-tip/toothbrush-natural-02-v1"),
            ]),
            order: BrushTipOrder::Random,
        },
        tip_images: Arc::from([
            BrushTipImage {
                when: vec![BrushCondition { sensor: BrushSensor::FadeSteps, range: [Some(1.0), None] }],
                weight: 3.0,
                rules: Arc::from([BrushMapping {
                    sensor: BrushSensor::Random,
                    target: BrushTarget::Diameter,
                    combine: BrushCombine::Multiply,
                    input_min: 0.0,
                    input_max: 1.0,
                    output_scale: 1.0,
                    output_bias: 1.0,
                    curve: BrushCurve::LINEAR,
                    rule: Some(Arc::new(BrushRule {
                        key: fnv_key(&["salt", "coarse", "bloom"]),
                        curve: None,
                        when: Vec::new(),
                        scale: None,
                    })),
                }]),
            },
            BrushTipImage {
                when: vec![
                    BrushCondition { sensor: BrushSensor::Pressure, range: [Some(0.4), None] },
                    BrushCondition { sensor: BrushSensor::FadeSteps, range: [Some(1.0), None] },
                ],
                weight: 1.0,
                rules: Arc::from([]),
            },
        ]),
        tip_ids: Arc::from([Arc::from("coarse"), Arc::from("fine")]),
        mappings: Arc::from([
            BrushMapping {
                sensor: BrushSensor::Pressure,
                target: BrushTarget::Diameter,
                combine: BrushCombine::Multiply,
                input_min: 0.0,
                input_max: 1.0,
                output_scale: 0.5,
                output_bias: 0.5,
                curve: BrushCurve::LINEAR,
                rule: None,
            },
            BrushMapping {
                sensor: BrushSensor::StrokeDistance,
                target: BrushTarget::Spacing,
                combine: BrushCombine::Multiply,
                input_min: 0.0,
                input_max: 1.0,
                output_scale: 0.0,
                output_bias: 0.5,
                curve: BrushCurve::LINEAR,
                rule: Some(Arc::new(BrushRule {
                    key: fnv_key(&["salt", "open"]),
                    curve: None,
                    when: vec![BrushCondition { sensor: BrushSensor::FadeSteps, range: [Some(0.0), Some(1.0)] }],
                    scale: None,
                })),
            },
            BrushMapping {
                sensor: BrushSensor::Speed,
                target: BrushTarget::ScatterAcross,
                combine: BrushCombine::Add,
                input_min: 0.0,
                input_max: 500.0,
                output_scale: 1.0,
                output_bias: 0.0,
                curve: BrushCurve::LINEAR,
                rule: Some(Arc::new(BrushRule {
                    key: fnv_key(&["salt", "spread"]),
                    curve: None,
                    when: Vec::new(),
                    scale: Some(BrushRuleScale {
                        sensor: BrushSensor::StrokeDiameters,
                        input_min: 0.0,
                        input_max: 5.0,
                        curve: None,
                    }),
                })),
            },
        ]),
        ..Default::default()
    };
    salt.shape.count = 3;
    salt.shape.rotation_jitter = 0.5;
    salt.path.continuous_rate_hz = 8.0;
    salt.path.jitter_across = 1.5;
    salt.path.fade_steps = 1;
    salt.rendering.accumulation = BrushAccumulation::Max;
    salt.stabilization.strength = 0.1;
    salt.wet_mix.mix_space = ColorMixSpace::Paint;
    with_second(main, salt, SecondBrushJoin::Difference, 0.8, 0.0, 16.0)
}

fn crossing_events(low_first: bool) -> Vec<PenEvent> {
    (0..=28)
        .map(|i| {
            let t = i as f32 / 28.0;
            let pressure = if low_first {
                if t < 0.3 { 0.25 } else if t < 0.68 { 0.85 } else { 0.25 }
            } else {
                if t < 0.3 { 0.85 } else if t < 0.68 { 0.25 } else { 0.85 }
            };
            let phase = if i == 0 { PenPhase::Down } else if i == 28 { PenPhase::Up } else { PenPhase::Move };
            let lean = 0.2 + 0.9 * t;
            PenEvent {
                timestamp_ns: 10_000_000 + i as u64 * 12_000_000,
                pressure,
                tilt_radians: [lean * 0.7, lean * 0.7],
                ..pen(1 + i as u64, phase, [36.0 + 240.0 * t, 96.0 + 24.0 * (t * 5.0).sin()], SampleFlags::PRIMARY)
            }
        })
        .collect()
}

fn paint_recipe_grouped(
    extent: [u32; 2],
    blend: BlendSpace,
    brush: &BrushSnapshot,
    events: &[PenEvent],
    cadence: usize,
) -> Vec<[f32; 4]> {
    let depth = if blend == BlendSpace::Perceptual { SampleDepth::U8 } else { SampleDepth::F32 };
    let doc = doc_with_blend(extent, depth, blend);
    let (mut input, mut eng) = engine(doc, brush.clone(), extent, false);
    settle(&mut eng);
    draw(&mut eng, &mut input, events, cadence);
    canonical_pixels(eng.backend_mut())
}

#[test]
fn second_brush_hand_pairs_from_files_equal_hand_built_bit_for_bit() {
    let extent = [320, 192];
    let path = crossing_events(true);
    let pairs = [
        (
            "Rain ink",
            compile_hand_recipe(include_str!("../../../../layer-engine/tests/fixtures/ink.json")),
            hand_built_rain_ink(),
        ),
        (
            "Pastel and salt",
            compile_hand_recipe(include_str!("../../../../layer-engine/tests/fixtures/pastel.json")),
            hand_built_pastel_salt(),
        ),
    ];
    for (name, mut compiled, mut built) in pairs {
        assert_eq!(compiled, built, "{name}: compiled recipe snapshot must equal hand-built snapshot");
        compiled.color_rgba_linear = [0.12, 0.14, 0.35, 1.0];
        compiled.color_dynamics.secondary_color_rgba_linear = [0.55, 0.25, 0.1, 1.0];
        built.color_rgba_linear = compiled.color_rgba_linear;
        built.color_dynamics.secondary_color_rgba_linear = compiled.color_dynamics.secondary_color_rgba_linear;

        for scale in [1.0_f32, 2.0_f32] {
            let mut c = compiled.clone();
            let mut b = built.clone();
            c.diameter *= scale;
            b.diameter *= scale;
            let px_compiled = paint_recipe_grouped(extent, BlendSpace::Perceptual, &c, &path, path.len());
            let px_built = paint_recipe_grouped(extent, BlendSpace::Perceptual, &b, &path, path.len());
            assert!(px_compiled.iter().any(|p| p[3] > 0.1), "{name} x{scale} must paint");
            let c_bits: Vec<[u32; 4]> = px_compiled.iter().map(|p| p.map(f32::to_bits)).collect();
            let b_bits: Vec<[u32; 4]> = px_built.iter().map(|p| p.map(f32::to_bits)).collect();
            assert_eq!(c_bits, b_bits, "{name} x{scale}: compiled file pixels must equal hand-built to the last bit");
            if scale == 1.0 {
                let by1 = paint_recipe_grouped(extent, BlendSpace::Perceptual, &c, &path, 1);
                let by3 = paint_recipe_grouped(extent, BlendSpace::Perceptual, &c, &path, 3);
                assert_eq!(by1, px_compiled, "{name}: frames of 1 != all at once");
                assert_eq!(by3, px_compiled, "{name}: frames of 3 != all at once");
            }
        }
    }
}

#[test]
fn second_brush_dual_complete_and_two_colors_painted_grouped_and_mirrored() {
    let extent = [320, 192];
    let recipes = [
        ("dual-complete", include_str!("../../../../layer-engine/tests/fixtures/dual-complete.json")),
        ("two-colors-and-second", include_str!("../../../../layer-engine/tests/fixtures/two-colors-and-second.json")),
    ];
    for (name, text) in recipes {
        let mut base = compile_hand_recipe(text);
        base.color_rgba_linear = [0.75, 0.18, 0.12, 1.0];
        base.color_dynamics.secondary_color_rgba_linear = [0.12, 0.55, 0.72, 1.0];
        for low_first in [true, false] {
            let path = crossing_events(low_first);
            let px_1x = paint_recipe_grouped(extent, BlendSpace::Linear, &base, &path, path.len());
            let by1 = paint_recipe_grouped(extent, BlendSpace::Linear, &base, &path, 1);
            let by3 = paint_recipe_grouped(extent, BlendSpace::Linear, &base, &path, 3);
            assert!(px_1x.iter().any(|p| p[3] > 0.1), "{name} low_first={low_first} must paint");
            let d1 = max_pixel_diff(&by1, &px_1x);
            let d3 = max_pixel_diff(&by3, &px_1x);
            assert!(d1 < 1e-4, "{name} low_first={low_first} F32: frames of 1 diff {d1}");
            assert!(d3 < 1e-4, "{name} low_first={low_first} F32: frames of 3 diff {d3}");

            let mut big = base.clone();
            big.diameter *= 2.0;
            let px_2x = paint_recipe_grouped(extent, BlendSpace::Linear, &big, &path, path.len());
            assert_ne!(px_1x, px_2x, "{name} low_first={low_first}: 2x size must change pixels");
        }

        let mirror_extent = [512, 256];
        let mut sym_brush = base.clone();
        sym_brush.grain = None;
        sym_brush.second_brush.as_mut().unwrap().brush.grain = None;
        let doc = doc_with_blend(mirror_extent, SampleDepth::F32, BlendSpace::Linear);
        let (mut input, mut eng) = engine(doc, sym_brush.clone(), mirror_extent, false);
        let ruler = Ruler::new(
            PortableId::random(),
            RulerGeometry::Symmetry {
                center: Point { x: 256.0, y: 128.0 },
                end: Point { x: 256.0, y: 0.0 },
                mode: SymmetryMode::Mirror,
                sections: 2,
            },
        );
        let edit = eng.document().ruler_edit(vec![ruler]).unwrap();
        eng.apply_edit(edit).unwrap();
        settle(&mut eng);
        let evs: Vec<PenEvent> = (0..=16)
            .map(|i| {
                let t = i as f32 / 16.0;
                let phase = if i == 0 { PenPhase::Down } else if i == 16 { PenPhase::Up } else { PenPhase::Move };
                PenEvent {
                    timestamp_ns: 10_000_000 + i as u64 * 12_000_000,
                    pressure: if t < 0.4 { 0.3 } else { 0.85 },
                    ..pen(1 + i as u64, phase, [90.0 + 110.0 * t, 128.0 + 20.0 * (t * 4.0).sin()], SampleFlags::PRIMARY)
                }
            })
            .collect();
        draw(&mut eng, &mut input, &evs, 1);
        let px = canonical_pixels(eng.backend_mut());
        let mut painted = 0usize;
        for y in 0..mirror_extent[1] {
            for x in 0..(mirror_extent[0] / 2) {
                let l = pixel_at(&px, mirror_extent[0], x, y);
                let r = pixel_at(&px, mirror_extent[0], mirror_extent[0] - 1 - x, y);
                if l[3] > 0.1 { painted += 1; }
                for c in 0..4 {
                    assert!(
                        (l[c] - r[c]).abs() < 2e-2,
                        "{name} mirror asymmetry at ({x},{y}) ch={c}: left={l:?} right={r:?}"
                    );
                }
            }
        }
        assert!(painted > 200, "{name}: mirrored stroke must paint both halves ({painted})");
    }
}

#[test]
fn second_brush_edit_last_stroke_doubles_size_for_zero_ratio_and_negative_offset() {
    let extent = [320, 192];
    let path = crossing_events(true);

    let mut pastel = compile_hand_recipe(include_str!("../../../../layer-engine/tests/fixtures/pastel.json"));
    pastel.color_rgba_linear = [0.22, 0.28, 0.48, 1.0];
    let mut pastel_2x = pastel.clone();
    pastel_2x.diameter *= 2.0;
    assert_eq!(pastel_2x.second_brush.as_ref().unwrap().resolved_diameter(pastel_2x.resolved_diameter()), 16.0);

    let mut neg = compile_hand_recipe(include_str!("../../../../layer-engine/tests/fixtures/dual-complete.json"));
    neg.color_rgba_linear = [0.65, 0.2, 0.15, 1.0];
    neg.diameter = 40.0;
    neg.second_brush.as_mut().unwrap().size_offset = -20.0;
    assert_eq!(neg.second_brush.as_ref().unwrap().resolved_diameter(neg.resolved_diameter()), 36.0);
    let mut neg_2x = neg.clone();
    neg_2x.diameter = 80.0;
    assert_eq!(neg_2x.second_brush.as_ref().unwrap().resolved_diameter(neg_2x.resolved_diameter()), 92.0);
    let mut neg_naive_double = neg_2x.clone();
    neg_naive_double.second_brush.as_mut().unwrap().size_ratio = 0.0;
    neg_naive_double.second_brush.as_mut().unwrap().size_offset = 72.0;

    for (label, before, after, naive) in [
        ("ratio 0 (pastel)", pastel, pastel_2x, None),
        ("negative offset (-20)", neg, neg_2x, Some(neg_naive_double)),
    ] {
        let ref_before = paint_recipe_grouped(extent, BlendSpace::Perceptual, &before, &path, path.len());
        let ref_after = paint_recipe_grouped(extent, BlendSpace::Perceptual, &after, &path, path.len());
        assert_ne!(ref_before, ref_after, "{label}: doubling size must change pixels");
        if let Some(naive_brush) = naive {
            let ref_naive = paint_recipe_grouped(extent, BlendSpace::Perceptual, &naive_brush, &path, path.len());
            assert_ne!(ref_after, ref_naive, "{label}: formula size (92 px) must differ from naive 2x (72 px)");
        }

        let doc = doc_with_blend(extent, SampleDepth::U8, BlendSpace::Perceptual);
        let (mut input, mut eng) = engine(doc, before.clone(), extent, false);
        eng.set_live_contact(Some(LiveContactMetadata {
            preset_id: 95,
            contact_generation: 1,
            primary_color_linear: before.color_rgba_linear,
        }));
        settle(&mut eng);
        for &ev in &path {
            input.push(ev).unwrap();
            eng.capture_queued_contact(ev);
        }
        render_ready_at(&mut eng, path.last().unwrap().timestamp_ns);
        settle_live(&mut eng);
        assert_eq!(canonical_pixels(eng.backend_mut()), ref_before, "{label}: initial captured stroke matches");
        assert_eq!(eng.settle_last_stroke(LiveBrushEdit::replace(after.clone())), LiveEditSubmitResult::Accepted);
        settle_live(&mut eng);
        assert_eq!(canonical_pixels(eng.backend_mut()), ref_after, "{label}: Edit Last Stroke to 2x matches fresh 2x stroke");
        retry_undo(&mut eng);
        assert!(canonical_pixels(eng.backend_mut()).iter().all(|p| p[3] == 0.0), "{label}: undo clears canvas");
        retry_redo(&mut eng);
        assert_eq!(canonical_pixels(eng.backend_mut()), ref_after, "{label}: redo restores 2x stroke");
    }
}

#[test]
fn second_brush_half_canvas_soft_edge_selection_stamp_and_procreate() {
    let extent = [128, 128];
    let mut words = vec![0u32; (extent[0] as usize / 8) * extent[1] as usize];
    for y in 0..extent[1] as usize {
        for x in 0..extent[0] as usize {
            let v: u32 = if x < 56 {
                4
            } else if x < 60 {
                3
            } else if x < 68 {
                2
            } else if x < 72 {
                1
            } else {
                0
            };
            words[y * (extent[0] as usize / 8) + (x / 8)] |= v << ((x % 8) * 4);
        }
    }
    let sel_pixels = Arc::new(SelectionPixels::new(extent, [0, 0, extent[0], extent[1]], words).unwrap());
    let selection = Selection::pixels(sel_pixels);

    let events = stroke(1, 14, |t| ([20.0 + 88.0 * t, 64.0], 0.85));
    let live_count = events.len() - 1;

    let run = |brush: &BrushSnapshot, with_sel: bool| -> (Vec<[f32; 4]>, Vec<[f32; 4]>) {
        let doc = doc_with_blend(extent, SampleDepth::F32, BlendSpace::Linear);
        let (mut input, mut eng) = engine(doc, brush.clone(), extent, false);
        let full_tip = solid_mask(eng.backend_mut(), "test:sb-half-sel-tip", 255);
        let mut b = brush.clone();
        b.tip = full_tip.clone();
        b.second_brush.as_mut().unwrap().brush.tip = full_tip;
        eng.set_brush(b).unwrap();
        if with_sel {
            let edit = eng
                .document()
                .selection_edit(layer_core::SelectionTarget::Current, selection.clone())
                .unwrap();
            eng.apply_edit(edit).unwrap();
        }
        settle(&mut eng);
        for &ev in &events[..live_count] {
            input.push(ev).unwrap();
        }
        render_ready_at(&mut eng, events[live_count - 1].timestamp_ns);
        let live = canonical_pixels(eng.backend_mut());
        input.push(events[live_count]).unwrap();
        render_ready_at(&mut eng, events[live_count].timestamp_ns);
        settle(&mut eng);
        let finished = canonical_pixels(eng.backend_mut());
        (live, finished)
    };

    let cases = [
        ("stamp-normal", false, false, false, false, SecondBrushJoin::Normal),
        ("stamp-multiply", false, false, false, false, SecondBrushJoin::Multiply),
        ("procreate-normal", true, false, false, false, SecondBrushJoin::Normal),
        ("procreate-multiply", true, false, false, true, SecondBrushJoin::Multiply),
        ("procreate-recursive-normal", true, true, false, true, SecondBrushJoin::Normal),
        ("procreate-wet-normal", true, false, true, false, SecondBrushJoin::Normal),
    ];

    for (label, ordered, recursive, wet, color_vary, join) in cases {
        let mut main = plain_dry_brush(28.0);
        main.spacing = 0.25;
        main.flow = 0.65;
        main.opacity = 0.8;
        main.color_rgba_linear = [0.9, 0.2, 0.1, 1.0];
        if color_vary {
            main.color_dynamics.stamp_hue_jitter = 0.35;
        }
        if ordered {
            main.stabilization.filter = layer_core::InputFilter::Ordered;
            main.rendering.accumulation = BrushAccumulation::Gradual;
            if recursive {
                main.options = Some(Arc::new(BrushOptions { recursive_mixing: true, ..Default::default() }));
            }
        }
        if wet {
            main.wet_mix = BrushWetMix { charge: 1.0, pull: 0.0, dilution: 0.0, ..Default::default() };
        }
        let mut sub = plain_dry_brush(28.0);
        sub.spacing = 0.25;
        sub.flow = 0.7;
        sub.opacity = 0.85;
        sub.path.jitter_across = 0.0;
        if ordered {
            sub.stabilization.filter = layer_core::InputFilter::Ordered;
            sub.rendering.accumulation = BrushAccumulation::Gradual;
        }
        let brush = with_second(main, sub, join, 0.85, 1.0, 0.0);

        let (no_sel_live, no_sel_fin) = run(&brush, false);
        let (sel_live, sel_fin) = run(&brush, true);

        for (stage, base, masked) in [("live", &no_sel_live, &sel_live), ("finished", &no_sel_fin, &sel_fin)] {
            let mut inside_hits = 0usize;
            let mut edge50_hits = 0usize;
            let mut outside_base_hits = 0usize;
            for y in 0..extent[1] {
                for x in 0..extent[0] {
                    let b = pixel_at(base, extent[0], x, y);
                    let m = pixel_at(masked, extent[0], x, y);
                    if x >= 72 {
                        if b[3] > 0.2 {
                            outside_base_hits += 1;
                        }
                        assert_eq!(m[3], 0.0, "{label} {stage} ({x},{y}): must paint nothing outside selection, got {m:?}");
                    } else if x < 56 {
                        if b[3] > 0.2 {
                            inside_hits += 1;
                        }
                        for c in 0..4 {
                            assert!(
                                (m[c] - b[c]).abs() < 1e-3,
                                "{label} {stage} ({x},{y}) inside ch={c}: got {} expected {}",
                                m[c], b[c],
                            );
                        }
                    } else {
                        let factor = if x < 60 { 0.75 } else if x < 68 { 0.5 } else { 0.25 };
                        if (60..68).contains(&x) && b[3] > 0.2 {
                            edge50_hits += 1;
                        }
                        for c in 0..4 {
                            let exp = b[c] * factor;
                            assert!(
                                (m[c] - exp).abs() < 2e-3,
                                "{label} {stage} ({x},{y}) factor={factor} ch={c}: got {} expected {} (base={b:?} masked={m:?})",
                                m[c], exp,
                            );
                        }
                    }
                }
            }
            assert!(inside_hits > 100, "{label} {stage}: expected painted pixels inside selection ({inside_hits})");
            assert!(edge50_hits > 40, "{label} {stage}: expected painted pixels on 50% edge ({edge50_hits})");
            assert!(outside_base_hits > 100, "{label} {stage}: expected base stroke to cross outside selection ({outside_base_hits})");
        }
    }
}

#[derive(Default)]
struct DabRecorder {
    color: DocumentColor,
    dabs: Vec<layer_render::Dab>,
}

impl CanvasRenderer for DabRecorder {
    type Error = layer_render::BackendError;
    fn wet_status(&mut self) -> layer_render::WetStatus { layer_render::WetStatus::default() }
    fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
    fn set_display_rate(&mut self, _: u32) {}
    fn document_color(&self) -> DocumentColor { self.color }
    fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
    fn prepare_asset(&mut self, _: &AssetId, _: HostImage<'_>) -> Result<(), Self::Error> { Ok(()) }
    fn release_asset(&mut self, _: &AssetId) {}
    fn submit(&mut self, packet: FramePacket<'_>) -> Result<(), Self::Error> {
        for batch in packet.dab_batches.iter().filter(|b| b.kind == DabBatchKind::Persistent) {
            let start = batch.first_dab as usize;
            let end = start + batch.dab_count as usize;
            self.dabs.extend_from_slice(&packet.dabs[start..end]);
        }
        Ok(())
    }
}

fn generate_grouped_dabs(extent: [u32; 2], blend: BlendSpace, brush: &BrushSnapshot, events: &[PenEvent], cadence: usize) -> Vec<layer_render::Dab> {
    let depth = if blend == BlendSpace::Perceptual { SampleDepth::U8 } else { SampleDepth::F32 };
    let doc = doc_with_blend(extent, depth, blend);
    let recorder = DabRecorder { color: doc.composition().color, dabs: Vec::new() };
    let (mut input, consumer) = layer_engine::input_queue(256);
    let mut eng = CanvasEngine::new(recorder, doc, consumer, crate::test_support::view(extent), layer_engine::ViewTransform::IDENTITY).unwrap();
    eng.set_brush(brush.clone()).unwrap();
    eng.set_instant_feedback(layer_engine::InstantFeedbackConfig { enabled: false, use_platform_prediction: false, ..Default::default() }).unwrap();
    eng.render_frame().unwrap();
    for (index, event) in events.iter().enumerate() {
        input.push(*event).unwrap();
        if index % cadence == cadence - 1 || index + 1 == events.len() {
            while {
                eng.render_frame_at(event.timestamp_ns).unwrap();
                eng.has_pending_input()
            } {}
        }
    }
    eng.render_frame_at(events.last().map_or(0, |e| e.timestamp_ns) + 16_000_000).unwrap();
    eng.backend().dabs.clone()
}

fn dab_bits(dab: &layer_render::Dab) -> [u32; 34] {
    [
        dab.center.x.to_bits(),
        dab.center.y.to_bits(),
        dab.radii[0].to_bits(),
        dab.radii[1].to_bits(),
        dab.rotation[0].to_bits(),
        dab.rotation[1].to_bits(),
        dab.motion[0].to_bits(),
        dab.motion[1].to_bits(),
        dab.color_rgba_linear[0].to_bits(),
        dab.color_rgba_linear[1].to_bits(),
        dab.color_rgba_linear[2].to_bits(),
        dab.color_rgba_linear[3].to_bits(),
        dab.flow.to_bits(),
        dab.hardness.to_bits(),
        dab.texture_sign[0].to_bits(),
        dab.texture_sign[1].to_bits(),
        dab.material[0].to_bits(),
        dab.material[1].to_bits(),
        dab.material[2].to_bits(),
        dab.material[3].to_bits(),
        dab.previous[0].to_bits(),
        dab.previous[1].to_bits(),
        dab.previous[2].to_bits(),
        dab.previous[3].to_bits(),
        dab.contact[0].to_bits(),
        dab.contact[1].to_bits(),
        dab.contact[2].to_bits(),
        dab.contact[3].to_bits(),
        dab.previous_contact[0].to_bits(),
        dab.previous_contact[1].to_bits(),
        dab.previous_contact[2].to_bits(),
        dab.previous_contact[3].to_bits(),
        dab.dilution.to_bits(),
        u32::from(dab.is_second_tip()),
    ]
}

fn reset_reused_engine(eng: &mut CanvasEngine<WgpuRasterizer>, extent: [u32; 2], depth: SampleDepth, blend: BlendSpace) {
    let doc = doc_with_blend(extent, depth, blend);
    eng.replace_document_idle(doc.clone());
    let reset = FramePacket {
        restore_rasters: &[],
        stamp_publication: None,
        time_seconds: 0.0,
        view: crate::test_support::view(extent),
        document_extent: extent,
        scene: doc.scene(),
        inspect_mask: None,
        selection_overlays: None,
        dabs: &[],
        dab_batches: &[],
        reset_layers: true,
        commit_rasters: false,
        composite_all: true,
        blend_space: blend,
    };
    wait_until("reused engine reset", || {
        eng.backend_mut().poll_startup().unwrap();
        eng.backend_mut().poll_pending(reset.view).unwrap();
        match eng.backend_mut().submit_when_ready(reset, None) {
            std::task::Poll::Ready(Ok(())) => {
                eng.backend_mut().wait_idle().unwrap();
                Ok(())
            }
            std::task::Poll::Pending | std::task::Poll::Ready(Err(GpuRasterError::NotReady)) => {
                eng.backend_mut().wait_idle().unwrap();
                Err("pending")
            }
            std::task::Poll::Ready(Err(err)) => panic!("reset failed: {err:?}"),
        }
    });
}

#[test]
fn hand_pairs_through_library_store_match_file_stamps_and_pixels_at_two_sizes() {
    use layer_ui::brush_recipes::picture_asset;
    use layer_ui::{EditingState, Localizer, UiLanguage};
    let l = Localizer::shared(UiLanguage::English);
    let extent = [320, 192];
    let fixtures: [(&str, &str, BlendSpace); 4] = [
        ("ink", include_str!("../../../../layer-engine/tests/fixtures/ink.json"), BlendSpace::Perceptual),
        ("pastel", include_str!("../../../../layer-engine/tests/fixtures/pastel.json"), BlendSpace::Perceptual),
        ("dual-complete", include_str!("../../../../layer-engine/tests/fixtures/dual-complete.json"), BlendSpace::Linear),
        ("two-colors-and-second", include_str!("../../../../layer-engine/tests/fixtures/two-colors-and-second.json"), BlendSpace::Linear),
    ];

    let mut brushes_json = serde_json::Map::new();
    let mut ids = Vec::new();
    for (idx, &(name, text, _)) in fixtures.iter().enumerate() {
        let recipe = match layer_core::recipe::read(text.as_bytes()) {
            layer_core::recipe::Reading::Recipe(recipe) => *recipe,
            other => panic!("{name}: strict reader refused fixture: {other:?}"),
        };
        let id = layer_ui::OWN_BRUSH_FIRST + idx as u32;
        let saved_recipe = layer_core::recipe::SavedRecipe::try_from(&recipe).unwrap();
        brushes_json.insert(
            id.to_string(),
            serde_json::json!({
                "base": DefaultBrushPreset::Paintbrush as u32,
                "name": recipe.name,
                "recipe": saved_recipe,
            }),
        );
        ids.push((id, name, text, recipe));
    }
    let editing = EditingState::restore(&serde_json::json!({ "tools": { "brushes": brushes_json } }).to_string(), &l);
    let saved = serde_json::to_string(&editing).unwrap();
    let reopened = EditingState::restore(&saved, &l);

    let (mut input_p, mut eng_p) = engine(doc_with_blend(extent, SampleDepth::U8, BlendSpace::Perceptual), plain_dry_brush(12.0), extent, false);
    let (mut input_l, mut eng_l) = engine(doc_with_blend(extent, SampleDepth::F32, BlendSpace::Linear), plain_dry_brush(12.0), extent, false);
    let mut paint_on = |blend: BlendSpace, brush: &BrushSnapshot, events: &[PenEvent], cadence: usize| -> Vec<[f32; 4]> {
        let (depth, input, eng) = if blend == BlendSpace::Perceptual {
            (SampleDepth::U8, &mut input_p, &mut eng_p)
        } else {
            (SampleDepth::F32, &mut input_l, &mut eng_l)
        };
        reset_reused_engine(eng, extent, depth, blend);
        eng.set_brush(brush.clone()).unwrap();
        settle(eng);
        draw(eng, input, events, cadence);
        canonical_pixels(eng.backend_mut())
    };

    for ((id, name, _text, recipe), (_, _, blend)) in ids.into_iter().zip(fixtures) {
        let from_file = layer_core::recipe::compile(&recipe, &picture_asset).unwrap().brush;
        let base_size = from_file.diameter;
        for scale in [1.0_f32, 1.75_f32] {
            let target_size = base_size * scale;
            let mut file_brush = from_file.clone();
            file_brush.diameter = target_size;
            file_brush.color_rgba_linear = [0.68, 0.19, 0.15, 1.0];
            if file_brush.color_dynamics.secondary_color_source != layer_core::SecondColorSource::Brush {
                file_brush.color_dynamics.secondary_color_rgba_linear = [0.14, 0.52, 0.74, 1.0];
            }

            let mut tools = reopened.tools.clone();
            if scale != 1.0 {
                tools.set_override(id, "size", target_size, &l).unwrap();
            }
            let mut store_brush = tools.brush(id).unwrap();
            store_brush.color_rgba_linear = file_brush.color_rgba_linear;
            if store_brush.color_dynamics.secondary_color_source != layer_core::SecondColorSource::Brush {
                store_brush.color_dynamics.secondary_color_rgba_linear = file_brush.color_dynamics.secondary_color_rgba_linear;
            }
            assert_eq!(store_brush, file_brush, "{name} x{scale}: reopened snapshot differs from file");

            for low_first in [true, false] {
                let events = crossing_events(low_first);
                let ref_dabs = generate_grouped_dabs(extent, blend, &file_brush, &events, 1);
                let ref_bits: Vec<_> = ref_dabs.iter().map(dab_bits).collect();
                let main_count = ref_dabs.iter().filter(|d| !d.is_second_tip()).count();
                let second_count = ref_dabs.iter().filter(|d| d.is_second_tip()).count();
                assert!(main_count > 5 && second_count > 5, "{name} x{scale} low_first={low_first}: main={main_count} second={second_count}");

                let ref_pixels = paint_on(blend, &file_brush, &events, 1);
                assert!(ref_pixels.iter().any(|p| p[3] > 0.1), "{name} x{scale} low_first={low_first} must paint");
                let ref_px_bits: Vec<[u32; 4]> = ref_pixels.iter().map(|p| p.map(f32::to_bits)).collect();

                for cadence in [1usize, 3usize] {
                    let file_dabs: Vec<_> = generate_grouped_dabs(extent, blend, &file_brush, &events, cadence).iter().map(dab_bits).collect();
                    let store_dabs: Vec<_> = generate_grouped_dabs(extent, blend, &store_brush, &events, cadence).iter().map(dab_bits).collect();
                    assert_eq!(file_dabs, ref_bits, "{name} x{scale} low_first={low_first} cadence={cadence}: file stamps differ");
                    assert_eq!(store_dabs, ref_bits, "{name} x{scale} low_first={low_first} cadence={cadence}: store stamps differ");

                    let file_px = if cadence == 1 { ref_pixels.clone() } else { paint_on(blend, &file_brush, &events, cadence) };
                    let store_px = paint_on(blend, &store_brush, &events, cadence);
                    let file_px_bits: Vec<[u32; 4]> = file_px.iter().map(|p| p.map(f32::to_bits)).collect();
                    let store_px_bits: Vec<[u32; 4]> = store_px.iter().map(|p| p.map(f32::to_bits)).collect();
                    assert_eq!(store_px_bits, file_px_bits, "{name} x{scale} low_first={low_first} cadence={cadence}: store pixels differ from file");
                    if blend == BlendSpace::Perceptual {
                        assert_eq!(store_px_bits, ref_px_bits, "{name} x{scale} low_first={low_first} cadence={cadence}: grouped pixels differ");
                    } else {
                        let diff = max_pixel_diff(&store_px, &ref_pixels);
                        assert!(diff < 1e-4, "{name} x{scale} low_first={low_first} cadence={cadence}: grouped diff {diff}");
                    }
                }
            }
        }
    }
}

#[test]
fn beta_library_second_tip_brushes_paint_identically_through_store_save_and_reopen() {
    use layer_ui::brush_recipes::adopt_recipes;
    use layer_ui::{EditingState, Localizer, UiLanguage};
    use serde_json::Value;
    use std::collections::BTreeMap;

    #[derive(serde::Deserialize)]
    #[serde(default)]
    struct TestBetaSecond {
        tip: BrushTip,
        mode: String,
        strength: f32,
        size: f32,
        spacing: f32,
        roundness: f32,
        angle: f32,
        follow: f32,
        rotation_jitter: f32,
        scatter_along: f32,
        scatter_across: f32,
        count: u8,
    }
    impl Default for TestBetaSecond {
        fn default() -> Self {
            Self {
                tip: BrushTip::AnalyticEllipse, mode: "Off".into(), strength: 1.0, size: 1.0, spacing: 0.25,
                roundness: 1.0, angle: 0.0, follow: 0.0, rotation_jitter: 0.0, scatter_along: 0.0, scatter_across: 0.0, count: 1,
            }
        }
    }
    #[derive(serde::Deserialize)]
    struct TestBetaBrush {
        #[serde(flatten)]
        brush: BrushSnapshot,
        #[serde(default)]
        second_tip: Option<TestBetaSecond>,
    }

    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let beta_dir = root.join("../layer-host/tests/compat/1.2.0-beta");
    let raw_library = std::fs::read_to_string(beta_dir.join("library.json")).unwrap();
    let raw_json: Value = serde_json::from_str(&raw_library).unwrap();
    let painted: BTreeMap<u32, BTreeMap<String, BTreeMap<String, Value>>> =
        serde_json::from_str(&std::fs::read_to_string(beta_dir.join("painted.json")).unwrap()).unwrap();
    let frozen_lines: BTreeMap<u32, Value> = include_str!("../../../../../assets/brushes/beta-built-ins.jsonl")
        .lines()
        .filter_map(|line| {
            let v: Value = serde_json::from_str(line).ok()?;
            if v["stamp"].as_bool()? { return None; }
            Some((v["base"].as_u64()? as u32, v["brush"].clone()))
        })
        .collect();

    let l = Localizer::shared(UiLanguage::English);
    let own_ids: Vec<u32> = raw_json["tools"]["brushes"]
        .as_object()
        .unwrap()
        .keys()
        .map(|k| k.parse::<u32>().unwrap())
        .collect();
    let strip_unsaved = |mut json: Value| -> EditingState {
        if let Some(tools) = json["tools"].as_object_mut() {
            for field in ["overrides", "eraser_values", "colors", "curves", "tips", "second_tips", "textures", "brush_types"] {
                tools.remove(field);
            }
        }
        EditingState::restore(&json.to_string(), &l)
    };
    let opened = EditingState::restore(&raw_library, &l);
    let opened_saved = strip_unsaved(raw_json.clone());
    let saved_json: Value = serde_json::from_str(&serde_json::to_string(&opened).unwrap()).unwrap();
    let saved_reopened = EditingState::restore(&saved_json.to_string(), &l);
    let saved_reopened_clean = strip_unsaved(saved_json);
    let mut adopted_json = raw_json.clone();
    adopt_recipes(&mut adopted_json["tools"], own_ids.iter().copied());
    let adopted_reopened = EditingState::restore(&adopted_json.to_string(), &l);
    let adopted_reopened_clean = strip_unsaved(adopted_json);

    let custom_tips = [
        ("273edbda3e4994c085968b862075a0eb6ae965177f8041a508f79dae7b8b3cf5", 190u8),
        ("91e552c6ce86506f312c08c7ddabecdd8fcdadcf339e5c1eb6debe9d2f67c9c4", 145u8),
    ];
    let extent = [256, 128];
    let events = stroke(1, 14, |t| ([24.0 + 208.0 * t, 64.0 + 14.0 * (t * 4.0).sin()], 0.25 + 0.65 * t));

    let (mut input, mut eng) = engine(doc_with_blend(extent, SampleDepth::U8, BlendSpace::Perceptual), plain_dry_brush(12.0), extent, false);
    for (id, shade) in custom_tips {
        let asset = layer_core::tip_masks::tip_asset_id(id);
        let pixels = vec![shade; 24 * 24];
        eng.backend_mut()
            .prepare_asset(
                &AssetId::from(asset.as_str()),
                layer_render::HostImage { width: 24, height: 24, stride: 24, format: layer_render::PixelFormat::R8Unorm, bytes: &pixels },
            )
            .unwrap();
    }
    let custom_paper = layer_core::paper::paper_asset_id("f09c162d92608101ce7b4115effad4e402141cca846feb3c6e3717bb1379c418");
    let paper_pixels: Vec<u8> = (0..32 * 32).map(|i| (((i * 19 + i / 32 * 7) % 180) + 60) as u8).collect();
    eng.backend_mut()
        .prepare_asset(
            &AssetId::from(custom_paper.as_str()),
            layer_render::HostImage { width: 32, height: 32, stride: 32, format: layer_render::PixelFormat::R8Unorm, bytes: &paper_pixels },
        )
        .unwrap();
    let mut paint_beta = |mut brush: BrushSnapshot| -> Vec<[u32; 4]> {
        brush.color_rgba_linear = [0.7, 0.2, 0.15, 1.0];
        if brush.color_dynamics.secondary_color_source != layer_core::SecondColorSource::Brush {
            brush.color_dynamics.secondary_color_rgba_linear = [0.15, 0.45, 0.8, 1.0];
        }
        reset_reused_engine(&mut eng, extent, SampleDepth::U8, BlendSpace::Perceptual);
        eng.set_brush(brush).unwrap();
        settle(&mut eng);
        draw(&mut eng, &mut input, &events, events.len());
        canonical_pixels(eng.backend_mut()).iter().map(|p| p.map(f32::to_bits)).collect()
    };

    let second_tip_ids = [16777232u32, 16777233, 16777234, 16777235, 16777236, 16777237, 16777238, 4];
    for id in second_tip_ids {
        let base = raw_json["tools"]["brushes"]
            .get(id.to_string())
            .and_then(|own| own["base"].as_u64())
            .map_or(id, |b| b as u32);
        let looks = &painted[&id];
        for (look, changes) in looks {
            let mut expected_json = frozen_lines[&base].clone();
            for (place, value) in changes {
                let (parent, member) = place.rsplit_once('/').unwrap();
                match expected_json.pointer_mut(parent).unwrap() {
                    Value::Array(items) => items[member.parse::<usize>().unwrap()] = value.clone(),
                    Value::Object(members) if value.is_null() => { members.remove(member); }
                    parent => parent[member] = value.clone(),
                }
            }
            let parsed: TestBetaBrush = serde_json::from_value(expected_json).unwrap();
            let mut expected_brush = parsed.brush;
            if let Some(st) = parsed.second_tip {
                match st.mode.as_str() {
                    "Color" => {
                        expected_brush.second_color = Some(layer_core::TipSecondColor { tip: st.tip, strength: st.strength });
                    }
                    "Multiply" | "LinearHeight" => {
                        let join = if st.mode == "LinearHeight" { SecondBrushJoin::Wash } else { SecondBrushJoin::Multiply };
                        let mut sb = BrushSecond { join, strength: st.strength, size_ratio: f64::from(st.size), ..BrushSecond::default() };
                        sb.brush.tip = st.tip;
                        sb.brush.diameter = BrushSecond::diameter_for(f64::from(expected_brush.diameter), f64::from(st.size), 0.0);
                        sb.brush.spacing = st.spacing;
                        sb.brush.aspect = (1.0 / st.roundness).clamp(0.02, 50.0);
                        sb.brush.angle_radians = st.angle;
                        sb.brush.shape.follow_direction = st.follow;
                        sb.brush.shape.rotation_jitter = st.rotation_jitter * 0.5;
                        sb.brush.path.jitter_along = st.scatter_along;
                        sb.brush.path.jitter_across = st.scatter_across;
                        sb.brush.shape.count = st.count;
                        sb.brush.rendering.anti_aliasing = expected_brush.rendering.anti_aliasing;
                        expected_brush.second_brush = Some(sb);
                    }
                    _ => {}
                }
            }
            let expected_via_recipe = {
                let recipe = layer_core::recipe::from_snapshot(
                    &expected_brush,
                    "beta-check",
                    "Beta",
                    layer_core::recipe::Tool::Brush,
                    &layer_ui::brush_recipes::picture_name,
                ).recipe;
                layer_core::recipe::compile(&recipe, &layer_ui::brush_recipes::picture_asset).unwrap().brush
            };
            let expected_px = if id >= layer_ui::OWN_BRUSH_FIRST {
                paint_beta(expected_via_recipe)
            } else {
                paint_beta(expected_brush.clone())
            };
            if !matches!(id, 16777233 | 16777237) && id >= layer_ui::OWN_BRUSH_FIRST {
                assert_eq!(expected_px, paint_beta(expected_brush.clone()), "beta brush {id} ({look}) raw vs recipe");
            }
            let stages = if look == "saved" {
                [("opened", &opened_saved), ("saved_reopened", &saved_reopened_clean), ("adopted_reopened", &adopted_reopened_clean)]
            } else {
                [("opened", &opened), ("saved_reopened", &saved_reopened), ("adopted_reopened", &adopted_reopened)]
            };
            let mut first_stage_px = None;
            for (stage, state) in stages {
                let actual_brush = state.tools.brush(id).unwrap();
                let actual_px = paint_beta(actual_brush.clone());
                if let Some(prev) = &first_stage_px {
                    assert_eq!(&actual_px, prev, "beta brush {id} ({look}, {stage}) changed across save/reopen");
                } else {
                    first_stage_px = Some(actual_px.clone());
                }
                if actual_px != expected_px {
                    panic!(
                        "beta brush {id} ({look}, {stage}) pixels differ from painted.json\nactual.second_brush = {:#?}\nexpected.second_brush = {:#?}\nactual.second_color = {:#?}\nexpected.second_color = {:#?}",
                        actual_brush.second_brush, expected_brush.second_brush, actual_brush.second_color, expected_brush.second_color,
                    );
                }
            }
        }
    }
}

#[test]
fn second_brush_normal_multipage_merge_keeps_second_marks_without_missing_pages() {
    let extent = [512, 512];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(extent, color);
    let tid = target(&doc);

    for (wet, join) in [
        (false, SecondBrushJoin::Normal),
        (true, SecondBrushJoin::Normal),
        (false, SecondBrushJoin::Multiply),
    ] {
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut style = if wet {
            DabStyle::for_brush(
                &wet_test_brush(
                    BrushWetMix { charge: 0.9, pull: 0.2, dilution: 0.1, ..Default::default() },
                    BrushAccumulation::Max,
                ),
                StrokeTool::Brush,
            )
        } else {
            stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal)
        };
        style.stroke_color = Some([0.1, 0.2, 0.9]);
        let sec_style = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        style.second_brush = Some(Box::new(layer_render::SecondBrushStyle {
            style: sec_style,
            join,
            strength: 1.0,
        }));
        let mut main_dab = make_dab([48.0, 48.0], 24.0, [0.9, 0.15, 0.1, 1.0], 1.0, 1.0);
        main_dab.material[2] = 1.0;
        let dabs = vec![
            main_dab,
            second_hit(48.0, 48.0, 24.0),
            second_hit(464.0, 464.0, 24.0),
        ];
        let batch = make_batch(tid, 41, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, style, extent);
        submit_settled(&mut r, FramePacket { reset_layers: true, dabs: &dabs, dab_batches: &[batch], ..packet(doc.scene(), extent) });
        let px = canonical_pixels(&mut r);

        assert!(pixel_at(&px, extent[0], 48, 48)[3] > 0.5, "wet={wet} {join:?}: page [0,0] must paint");
        let far = pixel_at(&px, extent[0], 464, 464);
        if join.paints_outside_main() {
            assert!(far[3] > 0.5, "wet={wet} {join:?}: second-only page [1,1] must keep second brush marks, got {far:?}");
            assert!(far[2] > 0.4, "wet={wet} {join:?}: second-only page [1,1] must use stroke color, got {far:?}");
        } else {
            assert_eq!(far[3], 0.0, "wet={wet} {join:?}: non-Normal join must not paint outside main");
        }
        assert_eq!(pixel_at(&px, extent[0], 464, 48)[3], 0.0, "wet={wet} {join:?}: untouched corner page [1,0] must stay empty");
        assert_eq!(pixel_at(&px, extent[0], 48, 464)[3], 0.0, "wet={wet} {join:?}: untouched corner page [0,1] must stay empty");
    }

    let wide = [768, 512];
    let mut main = plain_dry_brush(28.0);
    main.spacing = 0.25;
    let mut sub = second_sub_brush();
    sub.spacing = 0.25;
    sub.path.jitter_across = 0.0;
    let brush = with_second(main, sub, SecondBrushJoin::Normal, 1.0, 1.4, 0.0);
    let curve = stroke(1, 24, |t| {
        let x = 40.0 + 680.0 * t;
        let y = 72.0 + 360.0 * t * t;
        ([x, y], 0.85)
    });
    let doc_single = doc_with_blend(wide, SampleDepth::U8, BlendSpace::Perceptual);
    let (mut input_s, mut eng_s) = engine(doc_single, brush.clone(), wide, false);
    settle(&mut eng_s);
    draw(&mut eng_s, &mut input_s, &curve, curve.len());
    let single_px = canonical_pixels(eng_s.backend_mut());
    assert!(pixel_at(&single_px, wide[0], 40, 72)[3] > 0.5);
    assert!(pixel_at(&single_px, wide[0], 720, 432)[3] > 0.5);
    assert_eq!(pixel_at(&single_px, wide[0], 40, 432)[3], 0.0);
    assert!(
        !tiles(&eng_s).keys().any(|k| k.coordinate == [0, 1]),
        "untouched corner page [0, 1] must not be stored in document tiles",
    );

    let doc_multi = doc_with_blend(wide, SampleDepth::U8, BlendSpace::Perceptual);
    let (mut input_m, mut eng_m) = engine(doc_multi, brush, wide, false);
    settle(&mut eng_m);
    draw(&mut eng_m, &mut input_m, &curve, 6);
    assert_eq!(canonical_pixels(eng_m.backend_mut()), single_px);

    let mut r_hl = WgpuRasterizer::new_native_headless(color).unwrap();
    let tip = solid_mask(&mut r_hl, "test:sb-hl-square", 255);
    let mut hl_style = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    hl_style.tip = tip.clone();
    hl_style.rendering.anti_aliasing = false;
    hl_style.stroke_color = Some([0.2, 0.7, 0.3]);
    let mut hl_sec = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    hl_sec.tip = tip;
    hl_sec.rendering.anti_aliasing = false;
    hl_style.second_brush = Some(Box::new(layer_render::SecondBrushStyle {
        style: hl_sec,
        join: SecondBrushJoin::Normal,
        strength: 1.0,
    }));
    let diag = std::f32::consts::FRAC_1_SQRT_2;
    let main_hl = Dab {
        center: Point { x: 258.9, y: 128.0 },
        radii: [1.5, 0.2],
        rotation: [diag, diag],
        ..make_dab([258.9, 128.0], 1.5, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0)
    };
    let sec_hl = Dab::second_tip(Point { x: 258.9, y: 384.0 }, [1.5, 0.2], [diag, diag], 0, 0.0);
    let hl_dabs = [main_hl, sec_hl];
    let hl_batch = make_batch(tid, 42, DabBatchKind::Persistent, true, true, 0, hl_dabs.len() as u32, hl_style, extent);
    submit_settled(&mut r_hl, FramePacket { reset_layers: true, dabs: &hl_dabs, dab_batches: &[hl_batch], ..packet(doc.scene(), extent) });
}

#[test]
fn second_brush_at_tiny_strength_keeps_whole_stroke_height_texture_on_mixing_brush() {
    let extent = [128, 128];
    let events = stroke(1, 10, |t| ([24.0 + 80.0 * t, 64.0], 0.5));
    let mut base = plain_dry_brush(32.0);
    base.flow = 0.25;
    base.spacing = 0.25;
    base.rendering.accumulation = BrushAccumulation::Flow;
    base.wet_mix = BrushWetMix { charge: 1.0, pull: 0.5, dilution: 0.0, ..Default::default() };
    base.grain = Some(BrushGrain {
        texture: Some(AssetId::from("test:sb-grain")),
        placement: GrainPlacement::PerStroke,
        mode: GrainBlendMode::Height,
        depth: 0.65,
        contrast: 0.4,
        ..Default::default()
    });

    let solo = run_grouped(extent, BlendSpace::Linear, &base, &events, events.len());
    assert!(solo.iter().any(|p| p[3] > 0.15 && p[3] < 0.85), "solo stroke must have mid-coverage pixels");

    let mut sub = second_sub_brush();
    sub.spacing = 0.15;
    sub.flow = 1.0;
    sub.path.jitter_across = 0.0;

    for join in [SecondBrushJoin::Multiply, SecondBrushJoin::LinearHeight] {
        let pair = with_second(base.clone(), sub.clone(), join, 0.01, 1.0, 0.0);
        let got = run_grouped(extent, BlendSpace::Linear, &pair, &events, events.len());
        let max_diff = solo.iter().zip(&got).flat_map(|(a, b)| (0..4).map(move |c| (a[c] - b[c]).abs())).fold(0.0f32, f32::max);
        assert!(
            max_diff <= 3.0 / 255.0,
            "{join:?} at strength 0.01 changed whole-stroke height mixing brush by {:.4} (> 3/255)",
            max_diff,
        );
    }

    let mut plain_mix = base;
    plain_mix.grain = None;
    let solo_plain = run_grouped(extent, BlendSpace::Linear, &plain_mix, &events, events.len());
    let mut empty_sub = sub;
    empty_sub.flow = 0.0;
    let boosted = with_second(plain_mix, empty_sub, SecondBrushJoin::LinearHeight, 1.0, 1.0, 0.0);
    let boosted_px = run_grouped(extent, BlendSpace::Linear, &boosted, &events, events.len());
    let solo_mid = pixel_at(&solo_plain, extent[0], 64, 64)[3];
    let boosted_mid = pixel_at(&boosted_px, extent[0], 64, 64)[3];
    assert!(
        boosted_mid > solo_mid + 0.15,
        "LinearHeight on mixing brush without whole-stroke texture must still coat up: solo={solo_mid} boosted={boosted_mid}",
    );
}

fn breaks_along_a_rake_stroke(diameter: f32, pressure: f32) -> f32 {
    let extent = [640, 160];
    let mut brush = stamp_brush(DefaultBrushPreset::Rake);
    brush.diameter = diameter;
    let events = stroke(1, 80, |t| ([20.0 + 600.0 * t, 60.0 + 27.0 * t], pressure));
    let pixels = paint_recipe_grouped(extent, BlendSpace::Perceptual, &brush, &events, 8);
    let along: Vec<f32> = (90..590).map(|x| (0..extent[1]).map(|y| pixel_at(&pixels, extent[0], x, y)[3]).sum()).collect();
    let (paint, breaks) = (12..along.len() - 12).map(|i| (along[i], along[i - 12..=i + 12].iter().sum::<f32>() / 25.0))
        .fold((0.0, 0.0), |(paint, breaks), (here, around)| (paint + around, breaks + (here - around).abs()));
    breaks / paint
}

#[test]
fn the_hairs_of_rake_stay_unbroken_when_the_pen_lifts() {
    for diameter in [24.0, 60.0] {
        for touch in [0.0, 0.02, 0.04] {
            let pressure = layer_core::PressureResponse::default().map(touch);
            let breaks = breaks_along_a_rake_stroke(diameter, pressure);
            assert!(breaks < 0.2, "the hairs of a {diameter} px stroke break by {breaks} at a touch of {touch}");
        }
    }
}

#[test]
fn second_tip_paper_waits_until_loaded_before_first_stroke() {
    let extent = [128, 128];
    let color = DocumentColor::default();
    let reference = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut r = crate::test_support::staged_renderer(&reference, color);
    let mut doc = Document::new(
        PortableId::random(),
        extent[0],
        extent[1],
        layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() },
    );
    doc.set_paper_texture(layer_core::paper::built_in_paper("bristol").unwrap().texture.clone());
    let tid = target(&doc);

    let mut sub = second_sub_brush();
    sub.grain = Some(BrushGrain {
        texture: Some(AssetId::from("builtin:stroke-texture/dry-ink-v1")),
        mode: GrainBlendMode::Contact,
        placement: GrainPlacement::CanvasFixed,
        depth: 1.0,
        paper_tooth: 0.6,
        ..Default::default()
    });
    let brush = with_second(plain_dry_brush(32.0), sub, SecondBrushJoin::Multiply, 1.0, 1.0, 0.0);

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    r.prepare_startup(&doc, &brush, false).unwrap();
    crate::test_support::wait_startup(&mut r, deadline, |p| p.brush_ready, format_args!("second-tip startup"));
    submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });

    doc.set_paper_texture(layer_core::paper::built_in_paper("rough").unwrap().texture.clone());
    let rough = doc.paper_binding(tid);
    let rough_id = crate::paper::PaperTile::id_for(&rough).unwrap();
    assert!(r.papers.view(&rough_id).is_none(), "switched paper must start unloaded");

    let mut style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    style.paper = Some(rough);

    let primary = make_dab([64.0, 64.0], 16.0, brush.color_rgba_linear, 1.0, 1.0);
    let mut secondary = Dab::second_tip(Point { x: 64.0, y: 64.0 }, [12.0, 12.0], [1.0, 0.0], 0, 0.0);
    secondary.material[0] = 1.0;
    secondary.contact[1] = 0.15;
    let dabs = [primary, secondary];
    let batch = make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, style.clone(), extent);
    let pkt = FramePacket { dabs: &dabs, dab_batches: &[batch], ..packet(doc.scene(), extent) };

    assert!(
        matches!(r.submit_when_ready(pkt, None), std::task::Poll::Pending),
        "first stroke must wait while the second tip's paper is not loaded",
    );
    assert!(!r.paper_ready(&style, crate::startup::BRUSH).unwrap() || r.papers.view(&rough_id).is_some());

    let mut submitted = false;
    while std::time::Instant::now() < deadline {
        r.poll_startup().unwrap();
        r.poll_pending(pkt.view).unwrap();
        if let std::task::Poll::Ready(res) = r.submit_when_ready(pkt, None) {
            res.unwrap();
            submitted = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(submitted, "stroke did not submit after second tip paper loaded");
    assert!(r.papers.view(&rough_id).is_some());

    let mut shared = style.clone();
    shared.grain = Some(BrushGrain {
        texture: None,
        mode: GrainBlendMode::Contact,
        placement: GrainPlacement::CanvasFixed,
        depth: 1.0,
        paper_tooth: 0.5,
        ..Default::default()
    });
    let ids: Vec<_> = WgpuRasterizer::style_paper_bindings(&shared)
        .filter_map(|b| crate::paper::PaperTile::id_for(&b))
        .collect();
    assert_eq!(ids, vec![rough_id.clone()], "shared paper between first and second tip is yielded once");

    let mut r2 = crate::test_support::staged_renderer(&reference, color);
    r2.prepare_startup(&doc, &brush, false).unwrap();
    assert!(
        r2.startup.as_ref().unwrap().papers.iter().any(|(_, id)| *id == rough_id),
        "startup prepares the second tip's tooth paper",
    );
    drop(r2);
    drop(r);
    drop(reference);
    crate::startup::finish_shader_compiler_shutdown();
}
