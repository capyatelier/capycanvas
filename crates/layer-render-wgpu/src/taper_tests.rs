use super::*;
use crate::layer_tests::placement::{occurrence_id, paint, paint_document};
use crate::test_support::{view, wait_until};
use layer_core::raster::TileKey;
use layer_core::{BrushSnapshot, BrushTaper, DefaultBrushPreset, Document, TaperMode, default_brush};
use layer_engine::{
    CanvasEngine, InputProducer, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ViewTransform, input_queue,
};
use std::collections::BTreeMap;

const EXTENT: [u32; 2] = [768, 768];

pub(crate) fn settle(engine: &mut CanvasEngine<WgpuRasterizer>) {
    wait_until("the engine must settle", || {
        engine.backend_mut().poll_startup().unwrap();
        engine.render_frame().unwrap();
        let pending = [
            engine.has_pending_input(),
            engine.has_pending_document_edits(),
            engine.backend().next_frame() == layer_render::FrameDemand::Work,
        ];
        if pending.contains(&true) { Err(pending) } else { Ok(()) }
    });
}

pub(crate) fn tiles(engine: &CanvasEngine<WgpuRasterizer>) -> BTreeMap<TileKey, Vec<u8>> {
    paint(engine.document())
        .raster
        .wait_data()
        .unwrap()
        .tiles
        .iter()
        .map(|(key, tile)| (*key, tile.wait_backing().unwrap().decode_on_worker().unwrap()))
        .collect()
}

pub(crate) fn engine(doc: Document, brush: BrushSnapshot, extent: [u32; 2], feedback: bool) -> (InputProducer<PenEvent>, CanvasEngine<WgpuRasterizer>) {
    let r = crate::memory::memory_tests::renderer(
        doc.composition().color,
        layer_core::DeviceMemoryFacts { budget_bytes: Some(2 << 30), ..Default::default() },
    )
    .unwrap();
    let (input, consumer) = input_queue(256);
    let mut engine = CanvasEngine::new(r, doc, consumer, view(extent), ViewTransform::IDENTITY).unwrap();
    engine.set_brush(brush).unwrap();
    engine
        .set_instant_feedback(InstantFeedbackConfig { enabled: feedback, use_platform_prediction: false, ..Default::default() })
        .unwrap();
    settle(&mut engine);
    (input, engine)
}

pub(crate) fn stroke(first: u64, count: usize, at: impl Fn(f32) -> ([f32; 2], f32)) -> Vec<PenEvent> {
    (0..count)
        .map(|i| {
            let phase = if i == 0 { PenPhase::Down } else if i + 1 == count { PenPhase::Up } else { PenPhase::Move };
            let (position, pressure) = at(i as f32 / (count - 1) as f32);
            let sequence = first + i as u64;
            PenEvent {
                timestamp_ns: sequence * 4_000_000,
                pressure,
                ..crate::test_support::pen(sequence, phase, position, SampleFlags::PRIMARY)
            }
        })
        .collect()
}

pub(crate) fn draw(engine: &mut CanvasEngine<WgpuRasterizer>, input: &mut InputProducer<PenEvent>, events: &[PenEvent], cadence: usize) {
    for (index, event) in events.iter().enumerate() {
        input.push(*event).unwrap();
        if index % cadence == cadence - 1 || index + 1 == events.len() {
            loop {
                engine.backend_mut().wait_idle().unwrap();
                engine.render_frame_at(event.timestamp_ns).unwrap();
                if !engine.has_pending_input() {
                    break;
                }
            }
        }
    }
    settle(engine);
}

fn estimated(events: &[PenEvent], index: usize) -> (Vec<PenEvent>, PenEvent) {
    let mut estimated = events.to_vec();
    estimated[index].flags = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0);
    estimated[index].pressure = 0.15;
    (estimated, PenEvent { flags: SampleFlags::CORRECTION, ..events[index] })
}

#[test]
fn tapered_strokes_keep_their_published_slices_when_updates_arrive_late() {
    let figure = |t: f32| {
        let angle = t * std::f32::consts::TAU * 1.1;
        ([384. + 250. * angle.sin(), 384. + 150. * (2. * angle).sin()], 0.5 + 0.4 * (3. * angle).sin())
    };
    let spiral = |t: f32| {
        let angle = t * 14.;
        ([384. + (60. + 260. * t) * angle.cos(), 384. + (60. + 260. * t) * angle.sin()], if ((t * 5_000.) as u32).is_multiple_of(2) { 0.6 } else { 0.85 })
    };
    let fixed = BrushTaper { mode: TaperMode::Fixed, fixed_widths: [2., 3.], ..Default::default() };
    let long = BrushTaper { mode: TaperMode::Proportional, proportional_shares: [0.5, 0.5], ..Default::default() };
    for (name, taper, opacity, base, events, cadence) in [
        ("fixed loop", fixed, 1., false, stroke(1, 1_200, figure), 5),
        ("forced repair", long, 1., false, stroke(1, 5_400, spiral), 32),
        ("grouped opacity", fixed, 0.6, true, stroke(100, 1_200, figure), 5),
    ] {
        let mut doc = paint_document(EXTENT, name);
        let select = doc.select_occurrence_edit(occurrence_id(&doc)).unwrap();
        doc.apply(select).unwrap();
        let mut brush = default_brush(DefaultBrushPreset::GPen);
        brush.diameter = 40.;
        brush.stabilization.strength = 0.;
        brush.opacity = opacity;
        brush.color_rgba_linear = [0.08, 0.015, 0.25, 1.];
        let underlay = stroke(1, 60, |t| ([60. + 640. * t, 384.], 0.9));
        let mut results = Vec::new();
        for late in [false, true] {
            let (mut input, mut engine) = engine(doc.clone(), BrushSnapshot { taper: BrushTaper::default(), ..brush.clone() }, EXTENT, false);
            if base {
                draw(&mut engine, &mut input, &underlay, 4);
            }
            let before = tiles(&engine);
            let mut tapered = brush.clone();
            tapered.taper = taper;
            engine.set_brush(tapered).unwrap();
            let (estimated, correction) = estimated(&events, events.len() / 2);
            draw(&mut engine, &mut input, &estimated, cadence);
            if late {
                input.push(correction).unwrap();
                settle(&mut engine);
            }
            let painted = tiles(&engine);
            assert_ne!(painted, before, "{name}: the stroke paints");
            results.push(painted);
            if !late {
                engine.undo().unwrap();
                settle(&mut engine);
                assert_eq!(tiles(&engine), before, "{name}: undo restores the layer");
            }
        }
        assert!(results[0] == results[1], "{name}: a late update changes the published slices");
    }
}

#[test]
fn a_wide_taper_over_its_last_stroke_keeps_that_stroke_on_the_gpu() {
    let extent = [4248, 2832];
    let arc = |first: u64| {
        stroke(first, 1001, |t| {
            let angle = t * 2.5 * std::f32::consts::PI;
            ([1998.6 + 759.5 * angle.cos(), 1294.8 + 759.5 * angle.sin()], 0.7 + 0.3 * (t * 30.).sin())
        })
    };
    let run = |late: bool| {
        let mut doc = paint_document(extent, "wide taper");
        let select = doc.select_occurrence_edit(occurrence_id(&doc)).unwrap();
        doc.apply(select).unwrap();
        let mut brush = default_brush(DefaultBrushPreset::GPen);
        brush.diameter = 256.;
        brush.stabilization.strength = 0.;
        brush.taper = BrushTaper { mode: TaperMode::Fixed, ..Default::default() };
        let (mut input, mut engine) = engine(doc, brush, extent, true);
        draw(&mut engine, &mut input, &arc(1000), 4);
        let before = engine.backend().source_sample_cache().stats();
        let (estimated, correction) = estimated(&arc(3000), 500);
        draw(&mut engine, &mut input, &estimated, 4);
        if late {
            input.push(correction).unwrap();
            settle(&mut engine);
        }
        let after = engine.backend().source_sample_cache().stats();
        ((after.hits + after.misses) - (before.hits + before.misses), tiles(&engine))
    };
    let (lookups, live) = run(false);
    assert_eq!(lookups, 0, "the second stroke reads its pages from the GPU, not from decoded tiles");
    assert!(live == run(true).1, "a late update leaves the live stroke as painted");
}

#[test]
fn dry_taper_pastel_partition_and_live_replay_match_on_gpu() {
    let fixed = BrushTaper { mode: TaperMode::Fixed, fixed_widths: [5., 5.], ..Default::default() };
    let mut pastel = default_brush(DefaultBrushPreset::PastelBlock);
    pastel.stabilization.strength = 0.;
    pastel.taper = fixed;
    let render = |brush: BrushSnapshot, events: Vec<PenEvent>, cadence: usize| {
        let mut doc = paint_document(EXTENT, "dry-taper-gpu");
        let select = doc.select_occurrence_edit(occurrence_id(&doc)).unwrap();
        doc.apply(select).unwrap();
        let (mut input, mut e) = engine(doc, brush, EXTENT, false);
        draw(&mut e, &mut input, &events, cadence);
        let rgba = e.backend_mut().readback_srgb_rgba8().unwrap();
        (tiles(&e), rgba)
    };
    let len = 10. * pastel.diameter;
    let (_, a2) = render(pastel.clone(), stroke(1, 2, |t| ([120. + len * t, 384.], 1.)), 1);
    let (_, a64) = render(pastel.clone(), stroke(1, 64, |t| ([120. + len * t, 384.], 1.)), 4);
    let (mut max_diff, mut max_at, mut sum_diff, mut count) = (0u8, (0usize, 0usize, 0u8, 0u8), 0u64, 0u64);
    for y in (384 - 24)..=(384 + 24) {
        for x in 120..(120 + len as usize) {
            let i = (y * EXTENT[0] as usize + x) * 4 + 3;
            if a2[i] > 0 || a64[i] > 0 {
                let d = a2[i].abs_diff(a64[i]);
                if d > max_diff { max_diff = d; max_at = (x, y, a2[i], a64[i]); }
                sum_diff += u64::from(d);
                count += 1;
            }
        }
    }
    assert!(count > 500, "painted pastel stroke");
    let mean = sum_diff as f64 / count as f64;
    assert!(max_diff <= 48 && mean <= 1.0, "PastelBlock 2-vs-64 partition diff max={max_diff} at {max_at:?} mean={mean:.2}");

    for preset in [DefaultBrushPreset::Pencil, DefaultBrushPreset::Charcoal] {
        let mut brush = default_brush(preset);
        brush.stabilization.strength = 0.;
        brush.taper = BrushTaper { mode: TaperMode::Fixed, fixed_widths: [3., 3.], ..Default::default() };
        let events = stroke(1, 120, |t| {
            let a = t * std::f32::consts::TAU * 0.8;
            ([384. + 180. * a.cos(), 384. + 120. * a.sin()], 0.85)
        });
        let (live, _) = render(brush.clone(), events.clone(), 4);
        let (estimated, correction) = estimated(&events, 60);
        let mut doc = paint_document(EXTENT, "dry-taper-replay");
        let select = doc.select_occurrence_edit(occurrence_id(&doc)).unwrap();
        doc.apply(select).unwrap();
        let (mut input, mut e) = engine(doc, brush, EXTENT, true);
        for (index, event) in estimated.iter().enumerate() {
            input.push(*event).unwrap();
            if index == 63 {
                input.push(correction).unwrap();
            }
            if index % 4 == 3 || index + 1 == estimated.len() {
                loop {
                    e.backend_mut().wait_idle().unwrap();
                    e.render_frame_at(event.timestamp_ns).unwrap();
                    if !e.has_pending_input() { break; }
                }
            }
        }
        settle(&mut e);
        assert!(live == tiles(&e), "{preset:?}: live dry taper with unconsumed-suffix correction matches final replay");
        input.push(PenEvent { pressure: 0.15, flags: SampleFlags::CORRECTION, ..events[60] }).unwrap();
        settle(&mut e);
        assert!(live == tiles(&e), "{preset:?}: late correction after commit leaves painted tiles unchanged");
    }
}

#[test]
fn tapered_paint_materials_reduce_at_fit_without_eager_starts_and_match_replay() {
    let (extent, scale) = ([1024u32, 1024], 0.5f32);
    let mut base_brush = default_brush(DefaultBrushPreset::GPen);
    base_brush.diameter = 300.; base_brush.stabilization.strength = 0.; base_brush.color_rgba_linear = [0.25, 0.55, 0.45, 0.8];
    let to_surface = |e: PenEvent| PenEvent { surface_position: layer_core::Point { x: e.surface_position.x * scale, y: e.surface_position.y * scale }, ..e };
    let underlay: Vec<_> = stroke(1, 30, |t| ([100. + 820. * t, 512.], 1.)).into_iter().map(to_surface).collect();
    let events = stroke(100, 120, |t| ([80. + 840. * t, 512. + 60. * (t * std::f32::consts::TAU).sin()], 0.85));
    for preset in [DefaultBrushPreset::Paintbrush, DefaultBrushPreset::Airbrush, DefaultBrushPreset::TransparentGlaze] {
        let mut doc = paint_document(extent, "paint-taper-fit");
        let select = doc.select_occurrence_edit(occurrence_id(&doc)).unwrap();
        doc.apply(select).unwrap();
        let mut brush = default_brush(preset);
        let is_stamp = brush.is_stamp();
        brush.stabilization.strength = 0.;
        brush.taper = BrushTaper { mode: TaperMode::Fixed, fixed_widths: [5., 5.], ..Default::default() };
        let run = |replayed: bool| {
            let mut r = crate::memory::memory_tests::renderer(doc.composition().color, layer_core::DeviceMemoryFacts { budget_bytes: Some(2 << 30), ..Default::default() }).unwrap();
            r.startup = Some(crate::startup::Startup::new(r.compilation.clone()).unwrap());
            let (mut input, consumer) = input_queue(256);
            let mut fit = view([512, 512]); fit.document_to_surface = [scale, 0., 0., scale, 0., 0.];
            let mut e = CanvasEngine::new(r, doc.clone(), consumer, fit, ViewTransform { revision: 0, surface_to_document: [2., 0., 0., 2., 0., 0.] }).unwrap();
            e.set_brush(base_brush.clone()).unwrap();
            e.set_instant_feedback(InstantFeedbackConfig { enabled: false, use_platform_prediction: false, ..Default::default() }).unwrap();
            settle(&mut e);
            draw(&mut e, &mut input, &underlay, 4);
            e.set_brush(brush.clone()).unwrap();
            let document = e.document().clone();
            e.backend_mut().prepare_startup(&document, &brush, false).unwrap();
            wait_until("the selected brush is prepared before pen-down", || {
                e.backend().drive_shader_compilation();
                if e.backend_mut().poll_startup().unwrap().brush_ready { Ok(()) } else { Err("compiling") }
            });
            e.set_instant_feedback(InstantFeedbackConfig { enabled: true, use_platform_prediction: false, ..Default::default() }).unwrap();
            let (stream, correction) = if replayed { let (est, corr) = estimated(&events, 60); (est.into_iter().map(to_surface).collect::<Vec<_>>(), Some(to_surface(corr))) }
                else { (events.iter().copied().map(to_surface).collect(), None) };
            let (mut saw_reduced, mut saw_precommit) = (false, false);
            for (index, event) in stream.iter().enumerate() {
                input.push(*event).unwrap();
                if index == 63 && let Some(corr) = correction {
                    input.push(corr).unwrap();
                }
                if index % 4 == 3 || index + 1 == stream.len() {
                    loop {
                        e.backend_mut().wait_idle().unwrap();
                        e.render_frame_at(event.timestamp_ns).unwrap();
                        if !replayed && is_stamp && e.backend().stamp.has_preview()
                            && index < 20 {
                                saw_precommit = true;
                                assert_eq!(e.backend().paint_layers.iter().flat_map(|l| &l.pages).filter(|p| p.stroke_start.is_some()).count(), 0, "{preset:?} step={index}");
                            }
                        if !replayed && e.backend().preview_layers.values().any(|layer| !layer.pages.is_empty() && !layer.footprint.is_empty()) {
                            saw_reduced |= e.backend().preview_level > 0;
                            assert!(e.backend().preview_level > 0, "{preset:?} step={index}");
                            if index < 20 {
                                saw_precommit = true;
                                assert_eq!(e.backend().paint_layers.iter().flat_map(|l| &l.pages).filter(|p| p.stroke_start.is_some()).count(), 0, "{preset:?} step={index}");
                            }
                        }
                        if !e.has_pending_input() { break; }
                    }
                }
            }
            settle(&mut e);
            if !replayed {
                if is_stamp {
                    assert!(saw_precommit, "{preset:?}");
                } else {
                    assert!(saw_reduced && saw_precommit, "{preset:?}");
                }
            }
            let result = tiles(&e);
            if replayed {
                input.push(to_surface(PenEvent { pressure: 0.15, flags: SampleFlags::CORRECTION, ..events[60] })).unwrap();
                settle(&mut e);
                assert!(result == tiles(&e), "{preset:?}: late correction after commit leaves painted tiles unchanged");
            }
            result
        };
        assert!(run(false) == run(true), "{preset:?}: live Paint taper with unconsumed-suffix correction matches final replay");
    }
}

#[test]
fn tapered_stamp_with_a_wet_edge_matches_whole_stroke_and_replay() {
    let extent = [1024u32, 512];
    let events = stroke(100, 180, |t| ([80. + 860. * t, 256. + 30. * (t * std::f32::consts::TAU).sin()], 0.85));
    for accumulation in [layer_core::BrushAccumulation::Flow, layer_core::BrushAccumulation::Uniform] {
        let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
        assert!(brush.is_stamp());
        brush.diameter = 48.;
        brush.opacity = 0.7;
        brush.stabilization.strength = 0.;
        brush.rendering.accumulation = accumulation;
        brush.rendering.wet_edge = 0.6;
        brush.color_rgba_linear = [0.2, 0.45, 0.75, 1.];
        brush.taper = BrushTaper { mode: TaperMode::Fixed, fixed_widths: [3., 3.], ..Default::default() };
        assert!(layer_engine::can_taper(&brush));

        let run = |candidate: BrushSnapshot, cadence: usize, with_correction: bool| {
            let mut doc = paint_document(extent, "stamp-edge-taper");
            let select = doc.select_occurrence_edit(occurrence_id(&doc)).unwrap();
            doc.apply(select).unwrap();
            let (mut input, mut e) = engine(doc, candidate, extent, true);
            let mut saw_mid_stroke_slice = false;
            let (stream, correction) = if with_correction {
                let (est, corr) = estimated(&events, 90);
                (est, Some(corr))
            } else {
                (events.clone(), None)
            };
            for (index, event) in stream.iter().enumerate() {
                input.push(*event).unwrap();
                if index == 93 && let Some(corr) = correction {
                    input.push(corr).unwrap();
                }
                if index % cadence == cadence - 1 || index + 1 == stream.len() {
                    loop {
                        e.backend_mut().wait_idle().unwrap();
                        e.render_frame_at(event.timestamp_ns).unwrap();
                        if index + 20 < stream.len() && e.backend().stamp.has_preview() {
                            saw_mid_stroke_slice = true;
                        }
                        if !e.has_pending_input() { break; }
                    }
                }
            }
            settle(&mut e);
            (tiles(&e), saw_mid_stroke_slice)
        };

        let mut plain = brush.clone();
        plain.rendering.wet_edge = 0.;
        let (no_edge, _) = run(plain, events.len(), false);
        let (whole, _) = run(brush.clone(), events.len(), false);
        let (live, saw_mid) = run(brush.clone(), 4, false);
        let (replayed, _) = run(brush, 4, true);
        assert!(saw_mid, "{accumulation:?}: taper must hold a live preview slice mid-stroke");
        assert!(whole != no_edge, "{accumulation:?}: the wet edge must change the stroke");
        assert!(live == replayed, "{accumulation:?}: live stamp edge taper matches unconsumed-suffix replay");
        let one_rounding = |(a, b): (&u8, &u8)| a.abs_diff(*b) <= 1;
        let no_seam = live.keys().eq(whole.keys()) && live.values().zip(whole.values()).all(|(live, whole)| live.iter().zip(whole).all(one_rounding));
        assert!(no_seam, "{accumulation:?}: sliced live stamp edge taper has no slice boundary seam vs whole stroke");
    }
}

#[test]
fn multi_diameter_and_multiply_contact_brushes_taper_with_slice_and_replay_parity() {
    use layer_core::{BrushBlendMode, BrushCombine, BrushCurve, BrushMapping, BrushSensor, BrushTarget};
    let extent = [1024u32, 512];
    let input_stroke = |tool: layer_engine::ToolKind, first: u64, count: usize| -> Vec<PenEvent> {
        (0..count)
            .map(|i| {
                let phase = if i == 0 { PenPhase::Down } else if i + 1 == count { PenPhase::Up } else { PenPhase::Move };
                let t = i as f32 / (count - 1) as f32;
                let sequence = first + i as u64;
                PenEvent {
                    tool,
                    timestamp_ns: sequence * 4_000_000,
                    pressure: 0.85,
                    ..crate::test_support::pen(sequence, phase, [80. + 860. * t, 256. + 24. * (t * std::f32::consts::TAU).sin()], SampleFlags::PRIMARY)
                }
            })
            .collect()
    };
    let mouse_events = input_stroke(layer_engine::ToolKind::Mouse, 200, 180);
    let finger_events = input_stroke(layer_engine::ToolKind::Finger, 200, 180);
    let underlay = stroke(1, 60, |t| ([40. + 940. * t, 256.], 0.9));

    let mut marker_130 = default_brush(DefaultBrushPreset::Monoline);
    marker_130.diameter = 18.;
    marker_130.flow = 0.98;
    marker_130.hardness = 0.96;
    marker_130.spacing = 0.18;
    marker_130.stabilization.strength = 0.;
    marker_130.rendering.blend_mode = BrushBlendMode::Multiply;
    marker_130.color_rgba_linear = [0.72, 0.14, 0.22, 1.];
    marker_130.taper = BrushTaper { mode: TaperMode::Auto, ..Default::default() };
    marker_130.mappings = std::sync::Arc::from([
        BrushMapping {
            sensor: BrushSensor::Pressure,
            target: BrushTarget::Diameter,
            combine: BrushCombine::Multiply,
            input_min: 0.,
            input_max: 1.,
            output_scale: 0.,
            output_bias: 1.,
            curve: BrushCurve::LINEAR, rule: None,
        },
        BrushMapping {
            sensor: BrushSensor::Speed,
            target: BrushTarget::Diameter,
            combine: BrushCombine::Multiply,
            input_min: 0.,
            input_max: 85.,
            output_scale: -0.16,
            output_bias: 1.16,
            curve: BrushCurve::LINEAR, rule: None,
        },
    ]);
    let mut marker_130_grouped = marker_130.clone();
    marker_130_grouped.opacity = 0.6;

    let mut dagger_138 = default_brush(DefaultBrushPreset::GPen);
    dagger_138.diameter = 62.;
    dagger_138.hardness = 0.23;
    dagger_138.flow = 0.91;
    dagger_138.opacity = 0.96;
    dagger_138.spacing = 0.1;
    dagger_138.stabilization.strength = 0.;
    dagger_138.color_rgba_linear = [0.06, 0.12, 0.35, 1.];
    dagger_138.taper = BrushTaper { mode: TaperMode::Auto, ..Default::default() };
    dagger_138.mappings = std::sync::Arc::from([
        BrushMapping {
            sensor: BrushSensor::Pressure,
            target: BrushTarget::Diameter,
            combine: BrushCombine::Multiply,
            input_min: 0.,
            input_max: 1.,
            output_scale: 0.965,
            output_bias: 0.035,
            curve: BrushCurve::LINEAR, rule: None,
        },
        BrushMapping {
            sensor: BrushSensor::Speed,
            target: BrushTarget::Diameter,
            combine: BrushCombine::Multiply,
            input_min: 110.,
            input_max: 600.,
            output_scale: -0.42,
            output_bias: 1.,
            curve: BrushCurve::LINEAR, rule: None,
        },
    ]);

    let mut blotty_139 = default_brush(DefaultBrushPreset::BlottyInk);
    blotty_139.diameter = 54.;
    blotty_139.hardness = 0.93;
    blotty_139.flow = 1.;
    blotty_139.opacity = 1.;
    blotty_139.spacing = 0.1;
    blotty_139.shape.size_jitter = 0.1;
    blotty_139.stabilization.strength = 0.;
    blotty_139.color_rgba_linear = [0.04, 0.05, 0.12, 1.];
    let contact = blotty_139.contact.as_mut().unwrap();
    contact.edge_roughness = 1.;
    contact.edge_scale = 8.91;
    contact.edge_relative = 0.165;
    blotty_139.taper = BrushTaper { mode: TaperMode::Auto, ..Default::default() };
    blotty_139.mappings = std::sync::Arc::from([
        BrushMapping {
            sensor: BrushSensor::Pressure,
            target: BrushTarget::Diameter,
            combine: BrushCombine::Multiply,
            input_min: 0.,
            input_max: 1.,
            output_scale: 0.94,
            output_bias: 0.06,
            curve: BrushCurve::LINEAR, rule: None,
        },
        BrushMapping {
            sensor: BrushSensor::Speed,
            target: BrushTarget::Diameter,
            combine: BrushCombine::Multiply,
            input_min: 125.,
            input_max: 680.,
            output_scale: -0.35,
            output_bias: 1.,
            curve: BrushCurve::LINEAR, rule: None,
        },
        BrushMapping {
            sensor: BrushSensor::TiltMagnitude,
            target: BrushTarget::Diameter,
            combine: BrushCombine::Multiply,
            input_min: 0.2,
            input_max: 1.,
            output_scale: 0.52,
            output_bias: 1.,
            curve: BrushCurve::LINEAR, rule: None,
        },
        BrushMapping {
            sensor: BrushSensor::StrokeDistance,
            target: BrushTarget::Diameter,
            combine: BrushCombine::Multiply,
            input_min: 0.,
            input_max: 720.,
            output_scale: -0.33,
            output_bias: 1.,
            curve: BrushCurve::LINEAR, rule: None,
        },
    ]);

    for (name, brush, with_underlay) in [
        ("#130 Multiply opaque", marker_130, true),
        ("#130 Multiply grouped", marker_130_grouped, true),
        ("#138 Fine Dagger Airbrush", dagger_138, false),
        ("#139 Blotty Ink", blotty_139, false),
    ] {
        assert!(layer_engine::can_taper(&brush), "{name}");
        let mut base_brush = default_brush(DefaultBrushPreset::GPen);
        base_brush.diameter = 90.;
        base_brush.stabilization.strength = 0.;
        base_brush.taper.mode = TaperMode::Off;
        base_brush.color_rgba_linear = [0.25, 0.78, 0.65, 1.];

        let run = |candidate: BrushSnapshot, events: &[PenEvent], cadence: usize, with_correction: bool| {
            let mut doc = paint_document(extent, name);
            let select = doc.select_occurrence_edit(occurrence_id(&doc)).unwrap();
            doc.apply(select).unwrap();
            let (mut input, mut e) = engine(doc, base_brush.clone(), extent, true);
            if with_underlay {
                draw(&mut e, &mut input, &underlay, 4);
            }
            e.set_brush(candidate).unwrap();
            let (stream, correction) = if with_correction {
                let (est, corr) = estimated(events, 90);
                (est, Some(corr))
            } else {
                (events.to_vec(), None)
            };
            for (index, event) in stream.iter().enumerate() {
                input.push(*event).unwrap();
                if index == 93 && let Some(corr) = correction {
                    input.push(corr).unwrap();
                }
                if index % cadence == cadence - 1 || index + 1 == stream.len() {
                    loop {
                        e.backend_mut().wait_idle().unwrap();
                        e.render_frame_at(event.timestamp_ns).unwrap();
                        if !e.has_pending_input() { break; }
                    }
                }
            }
            settle(&mut e);
            tiles(&e)
        };

        let mut off = brush.clone();
        off.taper.mode = TaperMode::Off;
        let untapered = run(off, &mouse_events, mouse_events.len(), false);
        let whole = run(brush.clone(), &mouse_events, mouse_events.len(), false);
        let live = run(brush.clone(), &mouse_events, 4, false);
        let replayed = run(brush.clone(), &mouse_events, 4, true);
        let finger = run(brush, &finger_events, 4, false);

        assert!(whole != untapered, "{name}: Auto taper must visibly taper mouse stroke vs Off");
        assert!(live == whole, "{name}: live sliced stroke must match whole stroke with zero seam");
        assert!(live == replayed, "{name}: live stroke must match unconsumed-suffix replay");
        assert!(finger == whole, "{name}: finger Auto taper matches mouse Auto taper");
    }
}

#[test]
fn an_eraser_stroke_is_as_soft_as_a_tap_and_removes_its_strength_once() {
    let radius = 90.;
    let [middle_x, middle_y] = EXTENT.map(|side| side / 2);
    let center = [middle_x, middle_y].map(|v| v as f32);
    let tap = vec![(center, 1.); 3];
    let line: Vec<_> = (0..=60).map(|i| ([center[0] - 240. + 8. * i as f32, center[1]], 1.)).collect();
    let back_and_forth: Vec<_> = line.iter().chain(line.iter().rev()).copied().collect();
    let kept = |hardness: f32, strength: f32, path: &[([f32; 2], f32)]| {
        let mut doc = paint_document(EXTENT, "eraser");
        crate::layer_tests::placement::set_source(&mut doc, layer_core::color::source::rgba8_source(EXTENT, |_, _| [40, 40, 40, 255]));
        let select = doc.select_occurrence_edit(occurrence_id(&doc)).unwrap();
        doc.apply(select).unwrap();
        let brush = BrushSnapshot { diameter: 2. * radius, hardness, opacity: strength, ..default_brush(DefaultBrushPreset::Eraser) };
        let (mut input, mut e) = engine(doc, brush, EXTENT, true);
        e.set_tool(layer_core::StrokeTool::Eraser);
        settle(&mut e);
        draw(&mut e, &mut input, &stroke(1, path.len(), |t| path[(t * (path.len() - 1) as f32).round() as usize]), 4);
        let rgba = e.backend_mut().readback_srgb_rgba8().unwrap();
        (0..=radius as u32 + 2).map(|off| f32::from(rgba[(((middle_y + off) * EXTENT[0] + middle_x) * 4 + 3) as usize]) / 255.).collect::<Vec<_>>()
    };
    let soft_edge = |kept: &[f32]| {
        let reach = |level: f32| kept.iter().position(|alpha| *alpha > level).unwrap() as f32;
        reach(0.9) - reach(0.1)
    };
    for hardness in [0., 0.5] {
        let [tapped, stroked] = [&tap, &line].map(|path| soft_edge(&kept(hardness, 1., path)));
        assert!(tapped > (1. - hardness) * 0.55 * radius, "{hardness}: a tap fades over {tapped} px");
        assert!(stroked > 0.7 * tapped, "{hardness}: a stroke fades over {stroked} px, a tap over {tapped} px");
    }
    for path in [&tap, &line, &back_and_forth] {
        let middle = kept(0.88, 0.5, path)[0];
        assert!((middle - 0.5).abs() < 0.02, "half strength keeps {middle} after {} samples", path.len());
    }
}

#[test]
fn a_block_eraser_stroke_clears_what_its_rectangle_passes_over() {
    let radius = 60.;
    let center = EXTENT.map(|side| side as f32 * 0.5);
    let pressure = |t: f32| 0.3 + 0.7 * (t / 0.9).min(1.);
    let at = |t: f32| [center[0] - 110. + 220. * t, center[1] - 45. + 90. * t];
    for (aspect, angle, hardness, resized) in [(1., 0., 1., false), (2.4, 0., 1., false), (12., 0.4, 1., false), (2.4, -0.5, 0.3, false), (2.4, 0.3, 0.6, true)] {
        let mut brush = BrushSnapshot { diameter: 2. * radius, aspect, angle_radians: angle, hardness, ..default_brush(DefaultBrushPreset::BlockEraser) };
        brush.stabilization.strength = 0.;
        if resized {
            brush.mappings = std::sync::Arc::from([layer_core::BrushMapping::pressure_size()]);
        }
        let mut doc = paint_document(EXTENT, "block");
        crate::layer_tests::placement::set_source(&mut doc, layer_core::color::source::rgba8_source(EXTENT, |_, _| [40, 40, 40, 255]));
        let select = doc.select_occurrence_edit(occurrence_id(&doc)).unwrap();
        doc.apply(select).unwrap();
        let (mut input, mut e) = engine(doc, brush, EXTENT, true);
        e.set_tool(layer_core::StrokeTool::Eraser);
        settle(&mut e);
        draw(&mut e, &mut input, &stroke(1, 41, |t| (at(t), if resized { pressure(t) } else { 1. })), 4);
        let rgba = e.backend_mut().readback_srgb_rgba8().unwrap();
        let erased = |x: f32, y: f32, t: f32| {
            let scale = if resized { 0.15 + 0.85 * pressure(t) } else { 1. };
            let half = [radius * scale, radius * scale / aspect];
            let [dx, dy] = [x - at(t)[0], y - at(t)[1]];
            let (sin, cos) = angle.sin_cos();
            let gap = ((dx * cos + dy * sin).abs() - half[0]).max((dy * cos - dx * sin).abs() - half[1]);
            (0.5 - gap) / (0.5 + ((1. - hardness) * half[1]).max(1.))
        };
        let most_erased = |x: f32, y: f32| {
            let (mut from, mut to) = (0., 1.);
            for _ in 0..30 {
                let third = (to - from) / 3.;
                if erased(x, y, from + third) < erased(x, y, to - third) { from += third; } else { to -= third; }
            }
            let depth = erased(x, y, (from + to) * 0.5).clamp(0., 1.);
            depth * depth * (3. - 2. * depth)
        };
        for y in (0..EXTENT[1]).step_by(4) {
            for x in (0..EXTENT[0]).step_by(4) {
                let kept = f32::from(rgba[((y * EXTENT[0] + x) * 4 + 3) as usize]) / 255.;
                let expected = 1. - most_erased(x as f32 + 0.5, y as f32 + 0.5);
                assert!((kept - expected).abs() < 0.08, "proportion {aspect}, angle {angle}, hardness {hardness}, resized {resized}: ({x}, {y}) keeps {kept}, expected {expected}");
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn hard_eraser_mouse_held_preview_stays_visible_with_frame_in_flight() {
    let extent = [3508u32, 2480];
    let scale = 0.21f32;
    let inv = 1.0 / scale;
    let fit = layer_render::ViewState {
        document_to_surface: [scale, 0., 0., scale, 353., 230.],
        ..view([1400, 900])
    };
    let xform = ViewTransform {
        revision: 0,
        surface_to_document: [inv, 0., 0., inv, -353. * inv, -230. * inv],
    };
    let mut eraser = layer_core::stamp_baseline(DefaultBrushPreset::Eraser).unwrap();
    eraser.stabilization.strength = 0.1;
    eraser.taper.mode = TaperMode::Auto;

    let setup_eraser = |name: &str| {
        let mut doc = paint_document(extent, name);
        crate::layer_tests::placement::set_source(
            &mut doc,
            layer_core::color::source::rgba8_source(extent, |_, _| [40, 40, 40, 255]),
        );
        let select = doc.select_occurrence_edit(occurrence_id(&doc)).unwrap();
        doc.apply(select).unwrap();
        let mut r = crate::memory::memory_tests::renderer(
            doc.composition().color,
            layer_core::DeviceMemoryFacts { budget_bytes: Some(2 << 30), ..Default::default() },
        )
        .unwrap();
        r.startup = Some(crate::startup::Startup::new(r.compilation.clone()).unwrap());
        let (input, consumer) = input_queue(512);
        let mut e = CanvasEngine::new(r, doc, consumer, fit, xform).unwrap();
        e.set_tool(layer_core::StrokeTool::Eraser);
        e.set_brush(eraser.clone()).unwrap();
        let document = e.document().clone();
        e.backend_mut().prepare_startup(&document, &eraser, false).unwrap();
        wait_until("eraser pipelines ready before pen-down", || {
            e.backend().drive_shader_compilation();
            if e.backend_mut().poll_startup().unwrap().brush_ready { Ok(()) } else { Err("compiling") }
        });
        e.set_instant_feedback(InstantFeedbackConfig {
            enabled: true,
            use_platform_prediction: false,
            ..Default::default()
        })
        .unwrap();
        settle(&mut e);
        (input, e)
    };

    let hold_in_flight = |r: &mut WgpuRasterizer| {
        r.wait_idle().unwrap();
        r.frame_pace.pin(
            crate::frame_pace::FASTEST_INTERVAL_MS,
            [crate::frame_pace::MOVING_TAPS, crate::frame_pace::IDLE_TAPS],
        );
        let pending = submission::CommandEncoder::new(&r.device, &Default::default());
        r.frame_pace.start(&r.device, &r.queue);
        r.frame_pace.begin(true);
        r.frame_pace.submitted(&pending, web_time::Instant::now(), 0, false);
        assert!(!r.frame_pace.allow_stamp_preview());
        pending
    };

    let push_sample = |input: &mut InputProducer<PenEvent>,
                       seq: &mut u64,
                       tool: layer_engine::ToolKind,
                       pressure: f32,
                       phase: PenPhase,
                       timestamp_ns: u64,
                       pos: layer_core::Point| {
        input
            .push(PenEvent {
                device_id: if tool == layer_engine::ToolKind::Mouse { 1 } else { 2 },
                timestamp_ns,
                pressure,
                tool,
                ..crate::test_support::pen(*seq, phase, [pos.x, pos.y], SampleFlags::PRIMARY)
            })
            .unwrap();
        *seq += 1;
    };

    let to_doc = |p: layer_core::Point| [(p.x - 353.) * inv, (p.y - 230.) * inv];

    for (curve, y0) in [(false, 310.0f32), (true, 430.0f32)] {
        let (mut input, mut e) = setup_eraser("eraser-in-flight");
        let (x0, x1) = (430.0f32, 1010.0f32);
        let len = if curve { (x1 - x0) * 1.12 } else { x1 - x0 };
        let total_ms = (len / 150.0 * 1000.0).ceil() as u64;
        let at = |s: f32| {
            let x = x0 + (x1 - x0) * s;
            let y = if curve { y0 + 38.0 * (s * 1.5 * std::f32::consts::TAU).sin() } else { y0 };
            layer_core::Point { x, y }
        };
        let start_ns = 1_000_000_000u64;
        let mut seq = 1u64;

        push_sample(&mut input, &mut seq, layer_engine::ToolKind::Mouse, 0.5, PenPhase::Down, start_ns, at(0.0));
        let mut checked_pre_settle = false;
        let mut checked_post_settle = false;
        let mut next_frame_ms = 20u64;
        let mut skip_until_ms = 0u64;
        for t_ms in (10..=total_ms).step_by(10) {
            if t_ms <= skip_until_ms {
                continue;
            }
            let s = (t_ms as f32 / total_ms as f32).min(1.0);
            let pos = at(s);
            let now = start_ns + t_ms * 1_000_000;
            push_sample(&mut input, &mut seq, layer_engine::ToolKind::Mouse, 0.5, PenPhase::Move, now, pos);
            if t_ms < next_frame_ms {
                continue;
            }
            let check_pre = !checked_pre_settle && pos.x >= 610.0;
            let check_post = !checked_post_settle && pos.x >= 852.0;
            if check_pre || check_post {
                e.backend_mut().wait_idle().unwrap();
                e.render_frame_for(now, now + 16_000_000).unwrap();
                assert!(e.backend().stamp.has_preview(), "curve={curve} x={:.0}: baseline preview must exist before in-flight check", pos.x);
                let pending = hold_in_flight(e.backend_mut());
                let mut pos2 = pos;
                for dt in [10u64, 20, 30, 40] {
                    let t2 = (t_ms + dt).min(total_ms);
                    pos2 = at((t2 as f32 / total_ms as f32).min(1.0));
                    push_sample(&mut input, &mut seq, layer_engine::ToolKind::Mouse, 0.5, PenPhase::Move, start_ns + t2 * 1_000_000, pos2);
                }
                skip_until_ms = t_ms + 40;
                let now2 = start_ns + skip_until_ms * 1_000_000;
                e.render_frame_for(now2, now2 + 16_000_000).unwrap();
                assert!(!e.backend().frame_pace.allow_stamp_preview(), "curve={curve}: in-flight gate must stay closed across frame");
                drop(pending);
                e.backend_mut().wait_idle().unwrap();
                e.backend_mut().frame_pace.pin(
                    crate::frame_pace::FASTEST_INTERVAL_MS,
                    [crate::frame_pace::MOVING_TAPS, crate::frame_pace::IDLE_TAPS],
                );

                assert!(
                    e.backend().stamp.has_preview(),
                    "curve={curve} x={:.0} (pre={check_pre}): held stamp preview must remain active while a prior frame is in flight",
                    pos2.x
                );
                let rgba = e.backend_mut().readback_srgb_rgba8().unwrap();
                let (mut covered, mut total) = (0usize, 0usize);
                let (mut tail_covered, mut tail_total) = (0usize, 0usize);
                let limit_x = pos2.x - 38.0;
                let tail_start = (pos2.x - 150.0).max(x0 + 10.0);
                let mut sx = x0 + 10.0;
                while sx < limit_x {
                    let sp = (sx - x0) / (x1 - x0);
                    let [dx, dy] = to_doc(at(sp));
                    let px = (dx.round() as u32).min(extent[0] - 1);
                    let py = (dy.round() as u32).min(extent[1] - 1);
                    let erased = rgba[((py * extent[0] + px) * 4 + 3) as usize] < 64;
                    total += 1;
                    covered += usize::from(erased);
                    if sx >= tail_start {
                        tail_total += 1;
                        tail_covered += usize::from(erased);
                    }
                    sx += 6.0;
                }
                assert!(total > 10 && covered * 10 >= total * 9, "curve={curve} x={:.0} (pre={check_pre}): full path coverage {covered}/{total}", pos2.x);
                assert!(tail_total > 5 && tail_covered * 10 >= tail_total * 9, "curve={curve} x={:.0} (pre={check_pre}): held tail coverage {tail_covered}/{tail_total}", pos2.x);
                checked_pre_settle |= check_pre;
                checked_post_settle |= check_post;
                next_frame_ms = skip_until_ms + 20;
            } else {
                e.backend_mut().wait_idle().unwrap();
                e.render_frame_for(now, now + 16_000_000).unwrap();
                next_frame_ms = t_ms + 20;
            }
        }
        assert!(checked_pre_settle && checked_post_settle, "curve={curve}: both pre-settle and post-settle checkpoints ran");
    }

    let (mut input, mut e) = setup_eraser("eraser-pen-control");
    let start_ns = 2_000_000_000u64;
    let mut seq = 1u64;
    for i in 0..=40u64 {
        let phase = if i == 0 { PenPhase::Down } else { PenPhase::Move };
        let t_ns = start_ns + i * 10_000_000;
        push_sample(&mut input, &mut seq, layer_engine::ToolKind::Pen, 0.6, phase, t_ns, layer_core::Point { x: 430. + 6. * i as f32, y: 310. });
        if i % 2 == 1 && i < 38 {
            e.backend_mut().wait_idle().unwrap();
            e.render_frame_for(t_ns, t_ns + 16_000_000).unwrap();
        }
    }
    e.backend_mut().wait_idle().unwrap();
    e.render_frame_for(start_ns + 400_000_000, start_ns + 416_000_000).unwrap();
    assert!(e.backend().stamp.has_preview(), "untapered pen stroke renders speculative preview when gate is open");
    let pending = hold_in_flight(e.backend_mut());
    push_sample(&mut input, &mut seq, layer_engine::ToolKind::Pen, 0.6, PenPhase::Move, start_ns + 410_000_000, layer_core::Point { x: 676., y: 310. });
    e.render_frame_for(start_ns + 416_000_000, start_ns + 432_000_000).unwrap();
    assert!(!e.backend().frame_pace.allow_stamp_preview());
    drop(pending);
    e.backend_mut().wait_idle().unwrap();
    assert!(
        !e.backend().stamp.has_preview(),
        "untapered pen stroke keeps dropping speculative stamp preview under frame_pace pressure"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn waiting_pen_up_paintbrush_keeps_end_dab_visible_with_frame_in_flight() {
    use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob};
    use layer_render::{CanvasRenderer, FrameDemand, FramePacket, HostImage, ReadySubmission, SubmissionTurn};

    struct HeldStampPublication {
        inner: WgpuRasterizer,
        hold_next: bool,
        held: Option<(RasterRevision, RasterRevision, Option<RasterTile>)>,
    }

    impl HeldStampPublication {
        fn sync_held(&mut self) {
            let color = self.inner.document_color();
            if let Some((engine_rev, private_rev, pending_tile)) = &mut self.held
                && pending_tile.is_none()
                && private_rev.try_data().is_some()
            {
                let tile = RasterTile::pending(RasterPlane::Color.descriptor(color));
                let mut tiles = BTreeMap::new();
                tiles.insert(TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, tile.clone());
                engine_rev.publish(Ok(RasterData { tiles: tiles.into(), watercolor: None })).unwrap();
                *pending_tile = Some(tile);
            }
        }

        fn release_held(&mut self) {
            if let Some((_, _, Some(tile))) = self.held.take() {
                let desc = tile.descriptor();
                let blob = TileBlob::encode(desc, &vec![0; desc.byte_len([layer_core::raster::TILE_SIZE; 2]).unwrap()]).unwrap();
                tile.publish(Ok(blob)).unwrap();
            }
        }

        fn map_stamp_publication(
            &mut self,
            stamp_publication: Option<(layer_core::SourceTarget, &RasterRevision)>,
        ) -> Option<(layer_core::SourceTarget, RasterRevision)> {
            let (target, rev) = stamp_publication?;
            if let Some((engine_rev, private_rev, _)) = &self.held
                && engine_rev.identity() == rev.identity()
            {
                return Some((target, private_rev.clone()));
            }
            if self.hold_next {
                self.hold_next = false;
                let private_rev = RasterRevision::pending();
                self.held = Some((rev.clone(), private_rev.clone(), None));
                return Some((target, private_rev));
            }
            Some((target, rev.clone()))
        }
    }

    impl CanvasRenderer for HeldStampPublication {
        type Error = GpuRasterError;
        fn wet_status(&mut self) -> layer_render::WetStatus { self.inner.wet_status() }
        fn end_wash(&mut self, target: layer_core::SourceTarget, pending: layer_core::raster::RasterIdentity) { self.inner.end_wash(target, pending); }
        fn set_display_rate(&mut self, hertz: u32) { self.inner.set_display_rate(hertz); }
        fn is_preparation_pending(error: &Self::Error) -> bool { WgpuRasterizer::is_preparation_pending(error) }
        fn is_memory_refusal(error: &Self::Error) -> bool { WgpuRasterizer::is_memory_refusal(error) }
        fn document_color(&self) -> layer_core::color::DocumentColor { self.inner.document_color() }
        fn supports_tiled_sources(&self) -> bool { self.inner.supports_tiled_sources() }
        fn supports_raster_damage(&self) -> bool { self.inner.supports_raster_damage() }
        fn take_paint_timing(&self) -> Option<(u64, f64, bool)> { self.inner.take_paint_timing() }
        fn evaluation_context(&self) -> layer_core::authored::EvaluationContext { self.inner.evaluation_context() }
        fn seed_evaluation_context(&mut self, context: layer_core::authored::EvaluationContext) { self.inner.seed_evaluation_context(context); }
        fn poll_pending(&mut self, view: layer_render::ViewState) -> Result<(), Self::Error> {
            let result = self.inner.poll_pending(view);
            self.sync_held();
            result
        }
        fn has_pending_submission(&self) -> bool { self.inner.has_pending_submission() }
        fn set_stamp_display(&mut self, display: layer_render::StampDisplay) { self.inner.set_stamp_display(display); }
        fn set_live_edit_frame(&mut self, frame: Option<layer_render::LiveEditFrame>) { self.inner.set_live_edit_frame(frame); }
        fn set_scene_preview_active(&mut self, active: bool) { self.inner.set_scene_preview_active(active); }
        fn set_shared_dabs(&mut self, dabs: Option<Arc<[layer_render::Dab]>>) { self.inner.set_shared_dabs(dabs); }
        fn set_ink(&mut self, ink: layer_render::InkFrame) { self.inner.set_ink(ink); }
        fn expedite_pending_merge(&mut self) { self.inner.expedite_pending_merge(); }
        fn cancel_active_stamp(&mut self, target: layer_core::SourceTarget, stroke_id: layer_core::StrokeId) { self.inner.cancel_active_stamp(target, stroke_id); }
        fn next_frame(&self) -> FrameDemand { self.inner.next_frame() }
        fn waits_for_frame_slot(&self) -> bool { self.inner.waits_for_frame_slot() }
        fn can_submit(&self) -> bool { self.inner.can_submit() }
        fn can_capture_raster(&self) -> bool { self.inner.can_capture_raster() }
        fn submission_turn(&mut self, packet: FramePacket<'_>, preview: Option<&layer_render::TransformPreview>) -> SubmissionTurn<Self::Error> {
            let mapped = self.map_stamp_publication(packet.stamp_publication);
            let mapped_packet = FramePacket {
                stamp_publication: mapped.as_ref().map(|(target, rev)| (*target, rev)),
                ..packet
            };
            self.inner.submission_turn(mapped_packet, preview)
        }
        fn submit_ready(&mut self, ready: ReadySubmission, packet: FramePacket<'_>) -> Result<(), Self::Error> {
            let mapped = self.map_stamp_publication(packet.stamp_publication);
            let mapped_packet = FramePacket {
                stamp_publication: mapped.as_ref().map(|(target, rev)| (*target, rev)),
                ..packet
            };
            let result = self.inner.submit_ready(ready, mapped_packet);
            self.sync_held();
            result
        }
        fn set_selection_outline(&mut self, selection: Option<&layer_core::Selection>) -> Result<(), Self::Error> { self.inner.set_selection_outline(selection) }
        fn set_transform_preview(&mut self, preview: Option<&layer_render::TransformPreview>) -> Result<(), Self::Error> { self.inner.set_transform_preview(preview) }
        fn set_vector_selection(&mut self, selection: Option<&layer_core::authored::VectorItemSelection>) { self.inner.set_vector_selection(selection); }
        fn set_working_layer(&mut self, layer: Option<layer_core::authored::OccurrenceHandle>) { self.inner.set_working_layer(layer); }
        fn prepare_liquify(&mut self, targets: Vec<layer_core::SourceTarget>) { self.inner.prepare_liquify(targets); }
        fn resize_surface(&mut self, width: u32, height: u32) -> Result<(), Self::Error> { self.inner.resize_surface(width, height) }
        fn prepare_asset(&mut self, asset: &layer_core::AssetId, image: HostImage<'_>) -> Result<(), Self::Error> { self.inner.prepare_asset(asset, image) }
        fn prepare_project_asset(&mut self, asset: &layer_core::AssetId, source: layer_core::ProjectAsset) -> Result<(), Self::Error> { self.inner.prepare_project_asset(asset, source) }
        fn release_asset(&mut self, asset: &layer_core::AssetId) { self.inner.release_asset(asset); }
        fn submit(&mut self, packet: FramePacket<'_>) -> Result<(), Self::Error> { self.inner.submit(packet) }
    }

    let extent = [1024u32, 768];
    let mut doc = paint_document(extent, "waiting-pen-up-paintbrush");
    let select = doc.select_occurrence_edit(occurrence_id(&doc)).unwrap();
    doc.apply(select).unwrap();
    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 160.0;
    brush.taper.mode = TaperMode::Off;
    brush.color_rgba_linear = [0.1, 0.25, 0.9, 1.0];

    let mut r = crate::memory::memory_tests::renderer(
        doc.composition().color,
        layer_core::DeviceMemoryFacts { budget_bytes: Some(2 << 30), ..Default::default() },
    )
    .unwrap();
    r.startup = Some(crate::startup::Startup::new(r.compilation.clone()).unwrap());
    r.set_preparation_wake(Arc::new(|| {}));
    let (mut input, consumer) = input_queue(512);
    let mut e = CanvasEngine::new(
        HeldStampPublication { inner: r, hold_next: false, held: None },
        doc,
        consumer,
        view(extent),
        ViewTransform::IDENTITY,
    )
    .unwrap();
    e.set_brush(brush.clone()).unwrap();
    let document = e.document().clone();
    e.backend_mut().inner.prepare_startup(&document, &brush, false).unwrap();
    wait_until("paintbrush pipelines ready", || {
        e.backend().inner.drive_shader_compilation();
        if e.backend_mut().inner.poll_startup().unwrap().brush_ready { Ok(()) } else { Err("compiling") }
    });
    e.set_instant_feedback(InstantFeedbackConfig { enabled: true, use_platform_prediction: false, ..Default::default() }).unwrap();
    wait_until("engine initial settle", || {
        e.render_frame().unwrap();
        e.backend_mut().inner.wait_idle().unwrap();
        if e.frame_demand() == FrameDemand::Wait { Ok(()) } else { Err(e.frame_demand()) }
    });

    let push_sample = |input: &mut InputProducer<PenEvent>, seq: &mut u64, phase: PenPhase, timestamp_ns: u64, pos: [f32; 2], pressure: f32| {
        input
            .push(PenEvent {
                device_id: 2,
                timestamp_ns,
                pressure,
                tool: layer_engine::ToolKind::Pen,
                ..crate::test_support::pen(*seq, phase, pos, SampleFlags::PRIMARY)
            })
            .unwrap();
        *seq += 1;
    };

    let mut seq = 1u64;
    let mut t_ns = 1_000_000_000u64;
    e.backend_mut().hold_next = true;
    push_sample(&mut input, &mut seq, PenPhase::Down, t_ns, [120., 160.], 0.8);
    t_ns += 8_000_000;
    push_sample(&mut input, &mut seq, PenPhase::Move, t_ns, [240., 160.], 0.8);
    t_ns += 8_000_000;
    push_sample(&mut input, &mut seq, PenPhase::Up, t_ns, [360., 160.], 0.1);
    wait_until("stroke 1 merges and waits unbacked", || {
        t_ns += 16_000_000;
        e.render_frame_for(t_ns, t_ns + 16_000_000).unwrap();
        e.backend_mut().inner.wait_idle().unwrap();
        if e.backend().held.as_ref().is_some_and(|(_, private_rev, tile)| tile.is_some() && private_rev.host_backed())
            && !e.has_active_stroke()
        {
            Ok(())
        } else {
            Err("merging")
        }
    });

    t_ns += 500_000_000;
    for i in 0..=20u64 {
        let phase = if i == 0 { PenPhase::Down } else { PenPhase::Move };
        t_ns += 4_000_000;
        let x = 160. + 28. * i as f32;
        let p = if i < 16 { 0.85 } else { 0.85 - 0.12 * (i - 15) as f32 };
        push_sample(&mut input, &mut seq, phase, t_ns, [x, 420.], p);
        if i % 3 == 2 {
            e.backend_mut().inner.wait_idle().unwrap();
            e.render_frame_for(t_ns, t_ns + 16_000_000).unwrap();
        }
    }
    t_ns += 4_000_000;
    push_sample(&mut input, &mut seq, PenPhase::Up, t_ns, [720., 420.], 0.0);
    assert_eq!(e.frame_demand(), FrameDemand::Animate, "one frame with held_preview is due after Up reaches head");
    e.backend_mut().inner.wait_idle().unwrap();
    e.render_frame_for(t_ns, t_ns + 16_000_000).unwrap();
    e.backend_mut().inner.wait_idle().unwrap();
    assert_ne!(e.frame_demand(), FrameDemand::Animate, "engine stops animating once the waiting pen-up frame is drawn");
    wait_until("backend settles to Wait while pen-up waits", || {
        let demand = e.frame_demand();
        assert_ne!(demand, FrameDemand::Animate, "waiting pen-up must stay off Animate");
        if demand == FrameDemand::Wait {
            return Ok(());
        }
        t_ns += 16_000_000;
        e.render_frame_for(t_ns, t_ns + 16_000_000).unwrap();
        e.backend_mut().inner.wait_idle().unwrap();
        Err(e.backend().inner.outstanding_terms())
    });
    assert!(e.backend().inner.stamp.has_preview(), "waiting pen-up draws the unfinalized end dab");
    let expected = e.backend_mut().inner.readback_srgb_rgba8().unwrap();

    let inner = &mut e.backend_mut().inner;
    inner.wait_idle().unwrap();
    inner.frame_pace.pin(
        crate::frame_pace::FASTEST_INTERVAL_MS,
        [crate::frame_pace::MOVING_TAPS, crate::frame_pace::IDLE_TAPS],
    );
    let pending = submission::CommandEncoder::new(&inner.device, &Default::default());
    inner.frame_pace.start(&inner.device, &inner.queue);
    inner.frame_pace.begin(true);
    inner.frame_pace.submitted(&pending, web_time::Instant::now(), 0, false);
    assert!(!inner.frame_pace.allow_stamp_preview());

    t_ns += 16_666_667;
    e.render_frame_for(t_ns, t_ns + 16_666_667).unwrap();
    assert!(!e.backend().inner.frame_pace.allow_stamp_preview());
    drop(pending);
    e.backend_mut().inner.wait_idle().unwrap();
    assert!(e.backend().inner.stamp.has_preview(), "waiting pen-up end dab must stay visible while a frame is in flight");
    let during = e.backend_mut().inner.readback_srgb_rgba8().unwrap();
    assert_eq!(during, expected, "waiting pen-up pixels stay identical when frame_pace closes speculative previews");
    wait_until("backend returns to Wait after in-flight redraw", || {
        let demand = e.frame_demand();
        assert_ne!(demand, FrameDemand::Animate, "waiting pen-up stays off Animate after redraw");
        if demand == FrameDemand::Wait {
            return Ok(());
        }
        t_ns += 16_666_667;
        e.render_frame_for(t_ns, t_ns + 16_666_667).unwrap();
        e.backend_mut().inner.wait_idle().unwrap();
        Err(e.backend().inner.outstanding_terms())
    });

    e.backend_mut().release_held();
    assert_eq!(e.frame_demand(), FrameDemand::Work, "publishing stroke 1 wakes the waiting pen-up without new input");
    wait_until("stroke 2 commits on wake", || {
        t_ns += 16_666_667;
        e.render_frame_for(t_ns, t_ns + 16_666_667).unwrap();
        e.backend_mut().inner.wait_idle().unwrap();
        if !e.has_active_stroke() && !e.has_pending_input() { Ok(()) } else { Err("waiting") }
    });
}
