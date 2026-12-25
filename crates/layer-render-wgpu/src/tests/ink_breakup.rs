use super::brush_blending::Canvas;
use super::*;
use layer_core::authored::PaintHandle;
use layer_core::color::{DocumentColor, RgbSpace, SampleDepth};
use layer_core::{
    BlendSpace, BrushCombine, BrushCurve, BrushMapping, BrushSensor,
    BrushSnapshot, BrushTarget, DefaultBrushPreset, Stroke, StrokeId, StrokePoint, StrokeTool,
    TaperMode,
};

fn generate_dabs(brush: &BrushSnapshot, points: Vec<StrokePoint>, barrel_twist: bool) -> Vec<Dab> {
    let mut stroke = Stroke::new(
        StrokeId(901),
        SourceTarget::Paint(PaintHandle::from_index(1)),
        StrokeTool::Brush,
        brush.clone(),
        points,
    )
    .unwrap();
    stroke.barrel_twist = barrel_twist;
    let mut dabs = Vec::new();
    layer_engine::DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
    dabs
}

fn render_stroke(extent: [u32; 2], stroke_id: u64, brush: &BrushSnapshot, dabs: &[Dab], packet_size: usize) -> Vec<[f64; 4]> {
    let mut canvas = Canvas::at(
        DocumentColor { depth: SampleDepth::F32, ..Default::default() },
        BlendSpace::Linear,
        None,
        extent,
    );
    canvas.stroke(stroke_id, brush, dabs, packet_size.max(1), false);
    canvas.composite()
}

fn analyze_band(
    pixels: &[[f64; 4]],
    extent: [u32; 2],
    x_range: std::ops::Range<usize>,
    y_center: usize,
    half_band: usize,
) -> (usize, usize, usize, usize, usize) {
    let w = extent[0] as usize;
    let h = extent[1] as usize;
    let y0 = y_center.saturating_sub(half_band);
    let y1 = (y_center + half_band + 1).min(h);
    let mut solid_cols = 0usize;
    let mut zero_interior_px = 0usize;
    let mut solid_interior_px = 0usize;
    let mut longest_zero_run = 0usize;
    let mut covered_rows_max = 0usize;
    for y in y0..y1 {
        let mut run = 0usize;
        for x in x_range.clone() {
            let a = pixels[y * w + x][3];
            if a <= 0.01 {
                zero_interior_px += 1;
                run += 1;
                longest_zero_run = longest_zero_run.max(run);
            } else {
                run = 0;
                if a >= 0.85 {
                    solid_interior_px += 1;
                }
            }
        }
    }
    for x in x_range {
        let mut col_solid = false;
        let mut row_count = 0usize;
        for y in y0..y1 {
            let a = pixels[y * w + x][3];
            if a >= 0.85 {
                col_solid = true;
            }
            if a > 0.05 {
                row_count += 1;
            }
        }
        if col_solid {
            solid_cols += 1;
        }
        covered_rows_max = covered_rows_max.max(row_count);
    }
    (solid_cols, zero_interior_px, solid_interior_px, longest_zero_run, covered_rows_max)
}

#[test]
fn ink_breakup_off_is_pixel_identical_and_excluded_from_non_breakup_shaders() {
    let extent = [256, 128];
    let points: Vec<StrokePoint> = (0..=24)
        .map(|i| StrokePoint {
            position: Point { x: 24.0 + 208.0 * i as f32 / 24.0, y: 64.0 },
            pressure: 0.8,
            tilt: [0.0, 0.0],
            twist: 0.0,
            elapsed_micros: i * 4_000,
        })
        .collect();

    for preset in [
        DefaultBrushPreset::RoughGPen,
        DefaultBrushPreset::Fude,
        DefaultBrushPreset::BrushedInk,
    ] {
        let mut brush = layer_core::default_brush(preset);
        brush.stabilization.strength = 0.0;
        brush.taper.mode = TaperMode::Off;
        let flags = dry_material::contact_flags(brush.contact) | 128;
        assert_eq!(flags & dry_material::BREAKUP, 0, "{preset:?} off must not set breakup bit");
        let float_sampling = crate::pipeline_device::float_sampling_wgsl(false);
        let off_source = dry_material::material_source(
            RgbSpace::Srgb,
            float_sampling,
            dry_material::Entries::Kernel(dry_material::Start::Sampled, dry_material::Blend::Normal),
            flags,
            MaterialOperation::Coverage,
        );
        assert!(
            !off_source.contains("ink_breakup_factor"),
            "{preset:?} non-breakup specialized shader must exclude breakup code"
        );
        let on_source = dry_material::material_source(
            RgbSpace::Srgb,
            float_sampling,
            dry_material::Entries::Kernel(dry_material::Start::Sampled, dry_material::Blend::Normal),
            flags | dry_material::BREAKUP,
            MaterialOperation::Coverage,
        );
        assert!(on_source.contains("ink_breakup_factor"));
        let module = naga::front::wgsl::parse_str(&on_source).unwrap();
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
            .validate(&module)
            .unwrap();

        let dabs = generate_dabs(&brush, points.clone(), false);
        let specialized = render_stroke(extent, 11, &brush, &dabs, dabs.len());

        let mut canvas_generic = Canvas::at(
            DocumentColor { depth: SampleDepth::F32, ..Default::default() },
            BlendSpace::Linear,
            None,
            extent,
        );
        Arc::make_mut(&mut canvas_generic.r.pipelines).dry_material.variants.clear();
        canvas_generic.stroke(12, &brush, &dabs, dabs.len().max(1), false);
        let generic = canvas_generic.composite();

        for (i, (a, b)) in specialized.iter().zip(&generic).enumerate() {
            for c in 0..4 {
                assert!(
                    (a[c] - b[c]).abs() < 1e-6,
                    "{preset:?} off specialized vs generic kernel mismatch at pixel {i} ch {c}: {a:?} vs {b:?}"
                );
            }
        }
        let mut alt_speed = brush.clone();
        alt_speed.contact.as_mut().unwrap().breakup_speed = 64.0;
        let alt_dabs = generate_dabs(&alt_speed, points.clone(), false);
        assert_eq!(dabs, alt_dabs, "{preset:?} breakup_speed must be a no-op when breakup is off");
        let alt_px = render_stroke(extent, 11, &alt_speed, &alt_dabs, alt_dabs.len());
        assert_eq!(specialized, alt_px, "{preset:?} off output must be bit-identical");
        assert!(specialized.iter().any(|p| p[3] > 0.9), "{preset:?} paints solid ink");
    }
}

#[test]
fn ink_breakup_slow_half_stays_solid_while_fast_half_creates_zero_coverage_runs() {
    let extent = [512, 160];
    let mut points = Vec::new();
    let mut x = 32.0_f32;
    let mut t = 0u32;
    points.push(StrokePoint { position: Point { x, y: 80.0 }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: t });
    for _ in 0..24 {
        x += 8.0;
        t += 120_000;
        points.push(StrokePoint { position: Point { x, y: 80.0 }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: t });
    }
    for _ in 0..24 {
        x += 10.5;
        t += 7_000;
        points.push(StrokePoint { position: Point { x, y: 80.0 }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: t });
    }

    for preset in [DefaultBrushPreset::Fude, DefaultBrushPreset::BrushedInk] {
        let mut brush = layer_core::default_brush(preset);
        brush.diameter = 56.0;
        brush.stabilization.strength = 0.0;
        brush.taper.mode = TaperMode::Off;
        brush.contact.as_mut().unwrap().breakup = 0.6;
        brush.contact.as_mut().unwrap().breakup_speed = 8.0;

        let dabs = generate_dabs(&brush, points.clone(), false);
        let pixels = render_stroke(extent, 11, &brush, &dabs, dabs.len());

        let (slow_solid_cols, slow_zero, slow_solid, _, _) = analyze_band(&pixels, extent, 60..200, 80, 14);
        let (_, fast_zero, fast_solid, fast_run, _) = analyze_band(&pixels, extent, 300..440, 80, 14);

        if preset == DefaultBrushPreset::Fude {
            assert_eq!(slow_zero, 0, "Fude slow half must stay completely solid without gaps");
            assert_eq!(slow_solid_cols, 140, "Fude slow half must cover every column");
        } else {
            assert!(slow_solid > fast_solid, "{preset:?} slow half has more solid ink than fast half ({slow_solid} vs {fast_solid})");
            assert!(fast_zero > slow_zero + 200, "{preset:?} fast half opens more zero-coverage gaps than slow half ({fast_zero} vs {slow_zero})");
        }
        assert!(fast_zero > 200, "{preset:?} fast half must have real zero-coverage pixels, got {fast_zero}");
        assert!(fast_run >= 8, "{preset:?} fast half must have contiguous zero-coverage runs, got {fast_run}");
        assert!(fast_solid > 400, "{preset:?} fast half must retain solid black ink islands, got {fast_solid}");

        let mut max_brush = brush.clone();
        max_brush.contact.as_mut().unwrap().breakup = 1.0;
        let max_dabs = generate_dabs(&max_brush, points.clone(), false);
        let max_pixels = render_stroke(extent, 11, &max_brush, &max_dabs, max_dabs.len());
        let (_, max_zero, max_solid, max_run, _) = analyze_band(&max_pixels, extent, 300..440, 80, 14);
        assert!(max_zero > fast_zero, "{preset:?} breakup=1.0 opens more gaps than 0.6 ({max_zero} vs {fast_zero})");
        assert!(max_run >= 10, "{preset:?} breakup=1.0 has clear dry runs: {max_run}");
        assert!(max_solid > 100, "{preset:?} breakup=1.0 must not blank the whole stroke: {max_solid}");
    }
}

#[test]
fn ink_breakup_split_and_unsplit_spans_join_without_rings_or_gaps() {
    let extent = [256, 128];
    for preset in [DefaultBrushPreset::Fude, DefaultBrushPreset::BrushedInk] {
        let mut brush = layer_core::default_brush(preset);
        brush.diameter = 48.0;
        brush.stabilization.strength = 0.0;
        brush.taper.mode = TaperMode::Off;
        brush.contact.as_mut().unwrap().breakup = 0.6;
        brush.contact.as_mut().unwrap().breakup_speed = 8.0;

        let build_dabs = |segments: usize, breakup_start: f32, breakup_end: f32, unstranded_open: bool| {
            let x0 = 36.0_f32;
            let x1 = 220.0_f32;
            let y = 64.0_f32;
            let base_dist = if unstranded_open { 0.0_f32 } else { 1.5_f32 };
            let mut dabs = Vec::with_capacity(segments + 1);
            for i in 0..=segments {
                let u = i as f32 / segments as f32;
                let x = x0 + (x1 - x0) * u;
                let dist = base_dist + (x - x0) / brush.diameter;
                let b = breakup_start + (breakup_end - breakup_start) * u;
                let prev_x = if i == 0 { x } else { x0 + (x1 - x0) * (i - 1) as f32 / segments as f32 };
                let prev_dist = if i == 0 { dist } else { base_dist + (prev_x - x0) / brush.diameter };
                let prev_b = if i == 0 { b } else { breakup_start + (breakup_end - breakup_start) * (i - 1) as f32 / segments as f32 };
                let motion = [x - prev_x, 0.0];
                let incoming = if i <= 1 { [0.0, 0.0] } else { [1.0, 0.0] };
                dabs.push(Dab {
                    center: Point { x, y },
                    radii: [brush.diameter * 0.5, brush.diameter * 0.5],
                    rotation: [1.0, 0.0],
                    motion,
                    color_rgba_linear: [0.006, 0.006, 0.006, 1.0],
                    flow: 1.0,
                    hardness: brush.hardness,
                    texture_sign: [1.0, 1.0],
                    material: [0.0, b, prev_b, 0.0],
                    previous: [brush.diameter * 0.5, brush.diameter * 0.5, 1.0, 0.0],
                    contact: [0.85, 0.0, dist, 42.0],
                    previous_contact: [0.85, incoming[0], prev_dist, incoming[1]],
                });
            }
            dabs
        };

        let unsplit_dabs = build_dabs(1, 0.6, 0.6, false);
        let split_dabs = build_dabs(16, 0.6, 0.6, false);
        let unsplit = render_stroke(extent, 11, &brush, &unsplit_dabs, unsplit_dabs.len());
        let split = render_stroke(extent, 11, &brush, &split_dabs, split_dabs.len());
        let mut max_diff = 0.0_f64;
        for y in 40..88 {
            for x in 56..200 {
                let idx = y * extent[0] as usize + x;
                max_diff = max_diff.max((unsplit[idx][3] - split[idx][3]).abs());
            }
        }
        assert!(max_diff < 0.01, "{preset:?} constant_fast split vs unsplit diff {max_diff}");

        let opening_cap = build_dabs(1, 0.0, 0.6, true);
        let cap_only = render_stroke(extent, 11, &brush, &opening_cap[..1], 1);
        let cap_with_span = render_stroke(extent, 11, &brush, &opening_cap, opening_cap.len());
        let mut cap_diff = 0.0_f64;
        for y in 40..88 {
            for x in 12..36 {
                let idx = y * extent[0] as usize + x;
                cap_diff = cap_diff.max((cap_only[idx][3] - cap_with_span[idx][3]).abs());
            }
        }
        assert!(cap_diff < 1e-4, "{preset:?} unstranded opening cap must not ring under following breakup span: {cap_diff}");

        let steady_extent = [560, 128];
        let mut steady_brush = brush.clone();
        steady_brush.contact.as_mut().unwrap().depletion = 0.0;
        let engine_constant = |tail_segments: u32| {
            let mut pts = Vec::new();
            for i in 0..=84u32 {
                pts.push(StrokePoint {
                    position: Point { x: 24.0 + 4.0 * i as f32, y: 64.0 },
                    pressure: 0.85,
                    tilt: [0.0, 0.0],
                    twist: 0.0,
                    elapsed_micros: i * 3_000,
                });
            }
            for i in 1..=tail_segments {
                let u = i as f32 / tail_segments as f32;
                pts.push(StrokePoint {
                    position: Point { x: 360.0 + 160.0 * u, y: 64.0 },
                    pressure: 0.85,
                    tilt: [0.0, 0.0],
                    twist: 0.0,
                    elapsed_micros: 252_000 + (u64::from(i) * 120_000 / u64::from(tail_segments)) as u32,
                });
            }
            let dabs = generate_dabs(&steady_brush, pts, false);
            (dabs.len(), render_stroke(steady_extent, 11, &steady_brush, &dabs, dabs.len()))
        };
        let (coarse_len, coarse_px) = engine_constant(1);
        let (fine_len, fine_px) = engine_constant(40);
        assert!(fine_len > coarse_len, "{preset:?} split has more spans ({fine_len} vs {coarse_len})");
        let mut steady_max_diff = 0.0_f64;
        for y in 40..88 {
            for x in 368..504 {
                let idx = y * steady_extent[0] as usize + x;
                steady_max_diff = steady_max_diff.max((coarse_px[idx][3] - fine_px[idx][3]).abs());
            }
        }
        assert!(steady_max_diff < 0.02, "{preset:?} engine split vs unsplit steady max diff: {steady_max_diff}");

        let engine_ramp = |inputs: u32, fast_first: bool| {
            let mut pts = Vec::with_capacity(inputs as usize + 1);
            let mut t_us = 0.0_f64;
            for i in 0..=inputs {
                let u = i as f64 / f64::from(inputs);
                if i > 0 {
                    let prev_u = (i - 1) as f64 / f64::from(inputs);
                    let mid = 0.5 * (u + prev_u);
                    let speed = if fast_first { 1400.0 * (1.0 - mid) + 60.0 * mid } else { 60.0 * (1.0 - mid) + 1400.0 * mid };
                    t_us += (208.0 / f64::from(inputs)) / speed * 1_000_000.0;
                }
                pts.push(StrokePoint {
                    position: Point { x: 24.0 + (208.0 * u) as f32, y: 64.0 },
                    pressure: 0.85,
                    tilt: [0.0, 0.0],
                    twist: 0.0,
                    elapsed_micros: t_us.round() as u32,
                });
            }
            let dabs = generate_dabs(&brush, pts, false);
            render_stroke(extent, 11, &brush, &dabs, dabs.len())
        };
        for (name, fast_first) in [("fast_to_slow", true), ("slow_to_fast", false)] {
            let a = engine_ramp(24, fast_first);
            let b = engine_ramp(64, fast_first);
            let mut diff_sum = 0.0_f64;
            let mut count = 0usize;
            for y in 40..88 {
                for x in 48..208 {
                    let idx = y * extent[0] as usize + x;
                    diff_sum += (a[idx][3] - b[idx][3]).abs();
                    count += 1;
                }
            }
            let mean_diff = diff_sum / count as f64;
            assert!(mean_diff < 0.02, "{preset:?} {name} split vs unsplit mean alpha diff {mean_diff}");
        }
    }
}

#[test]
fn ink_breakup_handles_tilt_sweep_mouse_no_tilt_and_twist() {
    use layer_core::{Document, authored::Artwork};
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind, ViewTransform, input_queue,
    };
    use crate::test_support::{view, wait_until};

    let extent = [512, 160];
    let tilt_mapping = |target: BrushTarget, scale: f32, bias: f32, combine: BrushCombine| BrushMapping {
        sensor: BrushSensor::TiltMagnitude,
        target,
        combine,
        input_min: 0.0,
        input_max: 1.0,
        output_scale: scale,
        output_bias: bias,
        curve: BrushCurve::LINEAR,
    };

    let render_events = |brush: &BrushSnapshot, tool: ToolKind, flags: SampleFlags, tilt: [f32; 2], twist_rate: f32| {
        let mut artwork = Artwork::new(extent).unwrap();
        let composition = artwork.compositions.get_mut(artwork.root).unwrap();
        composition.color = DocumentColor { depth: SampleDepth::F32, ..Default::default() };
        composition.blend = BlendSpace::Linear;
        let (occ, target) = crate::test_support::add_paint(&mut artwork, "Paint", extent);
        let mut doc = Document::from_artwork(artwork).unwrap();
        doc.working.occurrence = Some(occ);
        doc.working.target = Some(target);
        doc.working.layer_selection.insert(occ);
        doc.working.layer_anchor = Some(occ);
        let renderer = crate::WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let (mut input, consumer) = input_queue(4096);
        let mut engine = CanvasEngine::new(renderer, doc, consumer, view(extent), ViewTransform::IDENTITY).unwrap();
        engine.set_brush(brush.clone()).unwrap();
        engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();

        let mut clock = 1_000_000_000u64;
        wait_until("initial frame", || {
            clock += 16_666_667;
            engine.render_frame_for(clock, clock + 16_666_667).unwrap();
            engine.backend_mut().wait_idle().unwrap();
            if engine.has_pending_input() || engine.has_pending_document_edits() { Err(()) } else { Ok(()) }
        });
        let mut x = 32.0_f32;
        let mut seq = 0u64;
        let push_ev = |input: &mut layer_engine::InputProducer<PenEvent>, seq: &mut u64, phase: PenPhase, x: f32, twist: f32, ts: u64| {
            *seq += 1;
            input
                .push(PenEvent {
                    device_id: 1,
                    sequence: *seq,
                    timestamp_ns: ts,
                    view_revision: 0,
                    surface_position: Point { x, y: 80.0 },
                    pressure: if tool == ToolKind::Mouse { 1.0 } else { 0.85 },
                    tilt_radians: tilt,
                    twist_radians: twist,
                    distance: 0.0,
                    phase,
                    tool,
                    flags,
                })
                .unwrap();
        };
        push_ev(&mut input, &mut seq, PenPhase::Down, x, 0.0, clock);
        for i in 1..=20 {
            x += 8.0;
            clock += 120_000_000;
            push_ev(&mut input, &mut seq, PenPhase::Move, x, twist_rate * i as f32, clock);
        }
        for i in 1..=24 {
            x += 11.0;
            clock += 7_000_000;
            let phase = if i == 24 { PenPhase::Up } else { PenPhase::Move };
            push_ev(&mut input, &mut seq, phase, x, twist_rate * (20 + i) as f32, clock);
        }
        wait_until("tilt/mouse stroke settles", || {
            clock += 16_666_667;
            engine.render_frame_for(clock, clock + 16_666_667).unwrap();
            engine.backend_mut().wait_idle().unwrap();
            if engine.has_pending_input() || engine.has_pending_document_edits() { Err(()) } else { Ok(()) }
        });
        engine.backend_mut().readback_srgb_rgba8().unwrap()
    };

    let count_new_holes = |off: &[u8], on: &[u8], x_range: std::ops::Range<usize>| -> (usize, usize, usize, usize) {
        let w = extent[0] as usize;
        let h = extent[1] as usize;
        let mut new_holes = 0usize;
        let mut retained_solid = 0usize;
        let mut longest_hole_run = 0usize;
        let mut max_rows = 0usize;
        for y in 0..h {
            let mut run = 0usize;
            for x in x_range.clone() {
                let off_a = off[(y * w + x) * 4 + 3];
                let on_a = on[(y * w + x) * 4 + 3];
                if off_a >= 217 && on_a <= 3 {
                    new_holes += 1;
                    run += 1;
                    longest_hole_run = longest_hole_run.max(run);
                } else {
                    run = 0;
                    if off_a >= 217 && on_a >= 217 {
                        retained_solid += 1;
                    }
                }
            }
        }
        for x in x_range {
            let rows = (0..h).filter(|&y| off[(y * w + x) * 4 + 3] > 12).count();
            max_rows = max_rows.max(rows);
        }
        (new_holes, retained_solid, longest_hole_run, max_rows)
    };

    for preset in [DefaultBrushPreset::Fude, DefaultBrushPreset::BrushedInk] {
        let mut brush = layer_core::default_brush(preset);
        brush.diameter = 48.0;
        brush.stabilization.strength = 0.0;
        brush.taper.mode = TaperMode::Off;
        brush.contact.as_mut().unwrap().breakup = 0.6;
        brush.contact.as_mut().unwrap().breakup_speed = 8.0;
        let mut mappings = brush.mappings.to_vec();
        mappings.push(tilt_mapping(BrushTarget::Aspect, -0.5, 1.0, BrushCombine::Multiply));
        mappings.push(tilt_mapping(BrushTarget::Diameter, 0.6, 1.0, BrushCombine::Multiply));
        mappings.push(tilt_mapping(BrushTarget::Rotation, 0.4, 0.0, BrushCombine::Add));
        brush.mappings = mappings.into();

        let mut off_brush = brush.clone();
        off_brush.contact.as_mut().unwrap().breakup = 0.0;

        let no_tilt_pen = render_events(&brush, ToolKind::Pen, SampleFlags::PRIMARY, [0.0, 0.0], 0.0);
        let no_tilt_off = render_events(&off_brush, ToolKind::Pen, SampleFlags::PRIMARY, [0.0, 0.0], 0.0);
        let upright_pen = render_events(
            &brush,
            ToolKind::Pen,
            SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::MEASURED_TILT.0),
            [0.0, 0.0],
            0.0,
        );
        assert_eq!(no_tilt_pen, upright_pen, "{preset:?} no-tilt pen matches upright pen exactly");

        let mouse_on = render_events(&brush, ToolKind::Mouse, SampleFlags::PRIMARY, [0.0, 0.0], 0.0);
        let mouse_off = render_events(&off_brush, ToolKind::Mouse, SampleFlags::PRIMARY, [0.0, 0.0], 0.0);
        let (mouse_holes, mouse_solid, mouse_run, _) = count_new_holes(&mouse_off, &mouse_on, 310..450);
        assert!(
            mouse_holes > 120 && mouse_run >= 6 && mouse_solid > 300,
            "{preset:?} mouse breakup: holes={mouse_holes} run={mouse_run} solid={mouse_solid}"
        );

        let (_, _, _, upright_height) = count_new_holes(&no_tilt_off, &no_tilt_pen, 60..180);
        let tilt_45 = [0.0, 45.0_f32.to_radians()];
        let tilt_70 = [0.0, 70.0_f32.to_radians()];
        let tilt_flags = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::MEASURED_TILT.0);
        let mut tilted_heights = Vec::new();

        for (label, tilt) in [("45deg", tilt_45), ("70deg", tilt_70)] {
            let on = render_events(&brush, ToolKind::Pen, tilt_flags, tilt, 0.0);
            let off = render_events(&off_brush, ToolKind::Pen, tilt_flags, tilt, 0.0);
            let (_, _, _, height) = count_new_holes(&off, &on, 60..180);
            let (holes, solid, run, _) = count_new_holes(&off, &on, 310..450);
            tilted_heights.push(height);
            assert!(holes > 120, "{preset:?} {label} new holes inside solid ink ({holes})");
            assert!(run >= 6, "{preset:?} {label} dry run inside solid ink ({run})");
            assert!(solid > 300, "{preset:?} {label} retained solid ink ({solid})");
        }
        assert!(
            tilted_heights[0] > upright_height + 4 && tilted_heights[1] > tilted_heights[0] + 4,
            "{preset:?} tilt patch widens from upright ({upright_height}) -> 45deg ({}) -> 70deg ({})",
            tilted_heights[0],
            tilted_heights[1]
        );

        let mut twist_brush = brush.clone();
        twist_brush.aspect = 2.2;
        twist_brush.shape.follow_twist = 1.0;
        let mut twist_off_brush = twist_brush.clone();
        twist_off_brush.contact.as_mut().unwrap().breakup = 0.0;
        let twist_flags = SampleFlags(
            SampleFlags::PRIMARY.0 | SampleFlags::MEASURED_TILT.0 | SampleFlags::BARREL_TWIST.0,
        );
        let twist_on = render_events(&twist_brush, ToolKind::Pen, twist_flags, tilt_45, 0.08);
        let twist_off = render_events(&twist_off_brush, ToolKind::Pen, twist_flags, tilt_45, 0.08);
        let (twist_holes, twist_solid, twist_run, _) = count_new_holes(&twist_off, &twist_on, 310..450);
        assert!(
            twist_holes > 80 && twist_run >= 6 && twist_solid > 180,
            "{preset:?} twisted pen breakup inside solid ink: holes={twist_holes} run={twist_run} solid={twist_solid}"
        );
    }
}

#[test]
fn ink_breakup_speed_step_ramps_over_distance_and_refills_without_cap() {
    let extent = [1024, 160];
    let mut full_points = Vec::new();
    let mut x = 40.0_f32;
    let mut t = 0u32;
    full_points.push(StrokePoint { position: Point { x, y: 80.0 }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: t });
    for _ in 0..25 {
        x += 8.0;
        t += 120_000;
        full_points.push(StrokePoint { position: Point { x, y: 80.0 }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: t });
    }
    let x_accel = x;
    for _ in 0..45 {
        x += 10.0;
        t += 7_000;
        full_points.push(StrokePoint { position: Point { x, y: 80.0 }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: t });
    }
    let fast_end_idx = full_points.len();
    let x_decel = x;
    for _ in 0..32 {
        x += 8.0;
        t += 120_000;
        full_points.push(StrokePoint { position: Point { x, y: 80.0 }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: t });
    }

    for preset in [DefaultBrushPreset::Fude, DefaultBrushPreset::BrushedInk] {
        let mut brush = layer_core::default_brush(preset);
        brush.diameter = 56.0;
        brush.stabilization.strength = 0.0;
        brush.taper.mode = TaperMode::Off;
        brush.contact.as_mut().unwrap().breakup = 0.6;
        brush.contact.as_mut().unwrap().breakup_speed = 8.0;

        let mut off_brush = brush.clone();
        off_brush.contact.as_mut().unwrap().breakup = 0.0;

        let off_dabs = generate_dabs(&off_brush, full_points.clone(), false);
        let full_dabs = generate_dabs(&brush, full_points.clone(), false);
        let fast_only_dabs = generate_dabs(&brush, full_points[..fast_end_idx].to_vec(), false);

        if preset == DefaultBrushPreset::Fude {
            let slow_links: Vec<f32> = full_dabs
                .iter()
                .filter(|d| d.center.x > x_decel && d.center.x <= x_decel + 40.0)
                .map(|d| d.motion[0].hypot(d.motion[1]))
                .collect();
            assert!(
                slow_links.iter().any(|&step| (step - 1.0).abs() < 0.05)
                    && slow_links.iter().any(|&step| (step - 7.0).abs() < 0.05),
                "expected 7 px + 1 px remainder sequence in Fude slowdown: {slow_links:?}"
            );
        }

        let off_px = render_stroke(extent, 11, &off_brush, &off_dabs, off_dabs.len());
        let full_px = render_stroke(extent, 11, &brush, &full_dabs, full_dabs.len());
        let fast_only_px = render_stroke(extent, 11, &brush, &fast_only_dabs, fast_only_dabs.len());

        let w = extent[0] as usize;
        if preset == DefaultBrushPreset::Fude {
            let off_901 = render_stroke(extent, 901, &off_brush, &off_dabs, off_dabs.len());
            let fast_901 = render_stroke(extent, 901, &brush, &fast_only_dabs, fast_only_dabs.len());
            let full_901 = render_stroke(extent, 901, &brush, &full_dabs, full_dabs.len());
            let idx = 72 * w + 687;
            assert!(off_901[idx][3] >= 0.999, "Fude amount-zero control at (687, 72): {}", off_901[idx][3]);
            assert!(fast_901[idx][3] <= 0.01, "Fude fast prefix hole at (687, 72): {}", fast_901[idx][3]);
            assert!(
                full_901[idx][3] <= 0.01,
                "Fude slowdown filled remainder pixel (687, 72): prefix={} full={}",
                fast_901[idx][3],
                full_901[idx][3]
            );
        }
        let col_broken = |x: usize| -> f64 {
            let mut solid_on_off = 0usize;
            let mut broken = 0usize;
            for y in 40..120 {
                let idx = y * w + x;
                if off_px[idx][3] >= 0.85 {
                    solid_on_off += 1;
                    if full_px[idx][3] <= 0.1 {
                        broken += 1;
                    }
                }
            }
            if solid_on_off == 0 { 0.0 } else { broken as f64 / solid_on_off as f64 }
        };

        let steady_cols = (420..620usize).map(col_broken).collect::<Vec<_>>();
        let steady = steady_cols.iter().sum::<f64>() / steady_cols.len() as f64;
        assert!(steady > 0.18, "{preset:?} steady fast broken fraction too low: {steady}");

        let start_scan = x_accel as usize;
        let first_break = (start_scan..500usize).find(|&cx| col_broken(cx) > 0.0).expect("onset begins");
        let full_break = (first_break..600usize)
            .find(|&cx| {
                let win = (cx..cx + 12).map(col_broken).sum::<f64>() / 12.0;
                win >= 0.8 * steady
            })
            .expect("onset reaches steady breakup");
        assert!(
            full_break.saturating_sub(first_break) >= (brush.diameter * 0.5) as usize,
            "{preset:?} onset ramp too abrupt: first_break={first_break} full_break={full_break} (< 0.5*D={})",
            brush.diameter * 0.5
        );
        for cx in start_scan..500usize {
            let prev = col_broken(cx.saturating_sub(1));
            let curr = col_broken(cx);
            assert!(
                !(prev <= 0.001 && curr >= 0.8 * steady),
                "{preset:?} single-column wall jump at x={cx}: {prev:.3} -> {curr:.3} (steady={steady:.3})"
            );
        }

        let mut eligible_holes = 0usize;
        let mut backward_cap_fills = 0usize;
        let cap_end = (x_decel as usize).saturating_sub(2);
        let cap_start = cap_end.saturating_sub(brush.diameter as usize);
        for y in 40..120 {
            for cx in cap_start..cap_end {
                let idx = y * w + cx;
                if off_px[idx][3] >= 0.95 && fast_only_px[idx][3] <= 0.01 {
                    eligible_holes += 1;
                    if full_px[idx][3] >= 0.5 {
                        backward_cap_fills += 1;
                    }
                }
            }
        }
        assert!(
            eligible_holes >= 100,
            "{preset:?} expected nonempty eligible dry-hole sample behind decel: {eligible_holes}"
        );
        assert_eq!(
            backward_cap_fills, 0,
            "{preset:?} slowdown stamped {backward_cap_fills}/{eligible_holes} solid cap pixels backward over fast dry gaps"
        );
    }
}

#[test]
fn ink_breakup_curved_landing_preview_matches_commit_without_interior_flips() {
    use layer_core::{Document, authored::Artwork};
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind, ViewTransform, input_queue,
    };
    use crate::test_support::{view, wait_until};

    let extent = [1024u32, 512u32];
    let mut brush = layer_core::default_brush(DefaultBrushPreset::Fude);
    brush.diameter = 72.0;
    brush.stabilization.strength = 0.25;
    brush.taper.mode = TaperMode::Fixed;
    brush.taper.fixed_widths = [6.0, 6.0];
    brush.contact.as_mut().unwrap().breakup = 0.6;
    brush.contact.as_mut().unwrap().breakup_speed = 8.0;

    let run_curve = |active_brush: &BrushSnapshot| -> (Vec<u8>, Vec<u8>, usize) {
        let mut artwork = Artwork::new(extent).unwrap();
        let composition = artwork.compositions.get_mut(artwork.root).unwrap();
        composition.color = DocumentColor { depth: SampleDepth::F32, ..Default::default() };
        composition.blend = BlendSpace::Linear;
        let (occ, target) = crate::test_support::add_paint(&mut artwork, "Paint", extent);
        let mut doc = Document::from_artwork(artwork).unwrap();
        doc.working.occurrence = Some(occ);
        doc.working.target = Some(target);
        doc.working.layer_selection.insert(occ);
        doc.working.layer_anchor = Some(occ);
        let renderer = crate::WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let (mut input, consumer) = input_queue(4096);
        let mut engine = CanvasEngine::new(renderer, doc, consumer, view(extent), ViewTransform::IDENTITY).unwrap();
        engine.set_brush(active_brush.clone()).unwrap();
        engine
            .set_instant_feedback(InstantFeedbackConfig {
                enabled: true,
                use_platform_prediction: false,
                ..Default::default()
            })
            .unwrap();

        let mut clock = 1_000_000_000u64;
        wait_until("curved initial frame", || {
            clock += 16_666_667;
            engine.render_frame_for(clock, clock + 16_666_667).unwrap();
            engine.backend_mut().wait_idle().unwrap();
            if engine.has_pending_input() || engine.has_pending_document_edits() { Err(()) } else { Ok(()) }
        });
        for i in 0..=80usize {
            let t = i as f32 / 80.0;
            let pos = [80.0 + 480.0 * t, 256.0 + 40.0 * (std::f32::consts::TAU * t).sin()];
            let pressure = 0.35 + 0.65 * (std::f32::consts::PI * t).sin().max(0.0);
            if i > 0 {
                clock += if i < 20 { 80_000_000 } else { 5_000_000 };
            }
            let phase = if i == 0 {
                PenPhase::Down
            } else if i == 80 {
                PenPhase::Up
            } else {
                PenPhase::Move
            };
            input
                .push(PenEvent {
                    device_id: 1,
                    sequence: i as u64 + 1,
                    timestamp_ns: clock,
                    view_revision: 0,
                    surface_position: Point { x: pos[0], y: pos[1] },
                    pressure,
                    tilt_radians: [0.0, 0.0],
                    twist_radians: 0.0,
                    distance: 0.0,
                    phase,
                    tool: ToolKind::Pen,
                    flags: SampleFlags::PRIMARY,
                })
                .unwrap();
            if i % 4 == 3 {
                engine.render_frame_for(clock, clock + 5_000_000).unwrap();
                engine.backend_mut().wait_idle().unwrap();
            }
        }

        let mut last_preview: Option<Vec<u8>> = None;
        let mut preview_frames = 0usize;
        wait_until("curved breakup landing settles", || {
            clock += 5_000_000;
            engine.render_frame_for(clock, clock + 5_000_000).unwrap();
            engine.backend_mut().wait_idle().unwrap();
            let has_preview = engine
                .backend()
                .preview_layers
                .values()
                .any(|layer| !layer.pages.is_empty());
            if has_preview {
                last_preview = Some(engine.backend_mut().readback_srgb_rgba8().unwrap());
                preview_frames += 1;
            }
            if engine.has_pending_input() || engine.has_pending_document_edits() || has_preview {
                Err(())
            } else {
                Ok(())
            }
        });
        let committed = engine.backend_mut().readback_srgb_rgba8().unwrap();
        (last_preview.expect("expected nonempty preview batch frame"), committed, preview_frames)
    };

    let (preview, committed, preview_frames) = run_curve(&brush);
    assert!(preview_frames > 0, "expected at least one landing preview frame before commit");

    let mut off_brush = brush.clone();
    off_brush.contact.as_mut().unwrap().breakup = 0.0;
    let (_, off_committed, _) = run_curve(&off_brush);

    let w = extent[0] as usize;
    let mut interior_solid = 0usize;
    let mut interior_broken = 0usize;
    let mut high_contrast_flips = 0usize;
    for y in 186..320usize {
        for x in 263..420usize {
            let idx = (y * w + x) * 4 + 3;
            if off_committed[idx] >= 250 {
                interior_solid += 1;
                if committed[idx] <= 5 {
                    interior_broken += 1;
                }
                if (i32::from(preview[idx]) - i32::from(committed[idx])).abs() > 128 {
                    high_contrast_flips += 1;
                }
            }
        }
    }
    assert!(interior_solid > 5000, "expected solid control band ({interior_solid})");
    assert!(interior_broken > 200, "expected active breakup inside curved band ({interior_broken})");
    assert_eq!(
        high_contrast_flips, 0,
        "revealed landing preview and committed curved stroke must not flip interior pixels ({high_contrast_flips})"
    );
}

#[test]
fn ink_breakup_off_and_slow_flow_opaque_passes_fill_to_alpha_one() {
    let extent = [256u32, 256u32];
    let pixel_alpha = |pixels: &[[f64; 4]], x: usize, y: usize| pixels[y * extent[0] as usize + x][3];

    let mut dry_ink = layer_core::default_brush(DefaultBrushPreset::BrushedInk);
    dry_ink.diameter = 70.0;
    dry_ink.hardness = 0.88;
    dry_ink.aspect = 0.8;
    let model = dry_ink.contact.as_mut().unwrap();
    (model.fibers, model.fiber_strength, model.depletion, model.edge_roughness) = (36.0, 1.0, 0.03, 0.06);
    let dry_points: Vec<StrokePoint> = [
        (56.5_f32, 64.5_f32),
        (96.5, 64.5),
        (136.5, 64.5),
        (136.5, 104.5),
        (136.5, 144.5),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (x, y))| StrokePoint {
        position: Point { x, y },
        pressure: 1.0,
        tilt: [0.0, 0.0],
        twist: 0.0,
        elapsed_micros: i as u32 * 40_000,
    })
    .collect();
    let dry_dabs = generate_dabs(&dry_ink, dry_points, false);
    for chunk in [dry_dabs.len(), 1] {
        let pixels = render_stroke(extent, 11, &dry_ink, &dry_dabs, chunk);
        let alpha = pixel_alpha(&pixels, 150, 91);
        assert!(
            alpha >= 0.999,
            "dry bristles (chunk={chunk}) left translucent pixel at (150.5, 91.5): alpha={alpha}"
        );
    }

    let make_flow_fude = |breakup: f32| {
        let mut brush = layer_core::default_brush(DefaultBrushPreset::Fude);
        brush.diameter = 64.0;
        brush.stabilization.strength = 0.0;
        brush.taper.mode = TaperMode::Off;
        brush.mappings = vec![BrushMapping {
            sensor: BrushSensor::Pressure,
            target: BrushTarget::Flow,
            combine: BrushCombine::Multiply,
            input_min: 0.0,
            input_max: 1.0,
            output_scale: 1.0,
            output_bias: 0.0,
            curve: BrushCurve::LINEAR,
        }]
        .into();
        brush.contact.as_mut().unwrap().breakup = breakup;
        brush.contact.as_mut().unwrap().breakup_speed = 8.0;
        brush
    };
    let flow_points = |step_us: u32, pressures: [f32; 4]| -> Vec<StrokePoint> {
        [56.5_f32, 68.5, 80.5, 92.5]
            .into_iter()
            .zip(pressures)
            .enumerate()
            .map(|(i, (x, pressure))| StrokePoint {
                position: Point { x, y: 64.5 },
                pressure,
                tilt: [0.0, 0.0],
                twist: 0.0,
                elapsed_micros: i as u32 * step_us,
            })
            .collect()
    };

    let fude_off = make_flow_fude(0.0);
    let fude_off_dabs = generate_dabs(&fude_off, flow_points(50_000, [0.25, 1.0, 1.0, 1.0]), false);
    for chunk in [fude_off_dabs.len(), 1] {
        let pixels = render_stroke(extent, 11, &fude_off, &fude_off_dabs, chunk);
        let alpha = pixel_alpha(&pixels, 64, 64);
        assert!(
            alpha >= 0.999,
            "Brush Pen Pressure->Flow breakup off (chunk={chunk}) left translucent pixel at (64.5, 64.5): alpha={alpha}"
        );
    }

    let fude_on = make_flow_fude(0.6);
    for (label, step_us, pressures) in [
        ("240px/s jump", 50_000, [0.25, 1.0, 1.0, 1.0]),
        ("40px/s slow jump", 300_000, [0.25, 0.25, 1.0, 1.0]),
    ] {
        let dabs = generate_dabs(&fude_on, flow_points(step_us, pressures), false);
        for chunk in [dabs.len(), 1] {
            let pixels = render_stroke(extent, 11, &fude_on, &dabs, chunk);
            let alpha = pixel_alpha(&pixels, 64, 64);
            assert!(
                alpha >= 0.999,
                "Brush Pen Pressure->Flow breakup on {label} (chunk={chunk}) left translucent pixel at (64.5, 64.5): alpha={alpha}"
            );
        }
    }

    let falling_points = vec![
        StrokePoint { position: Point { x: 56.5, y: 64.5 }, pressure: 0.25, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: 0 },
        StrokePoint { position: Point { x: 62.5, y: 64.5 }, pressure: 0.25, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: 6_000 },
        StrokePoint { position: Point { x: 68.5, y: 64.5 }, pressure: 1.0, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: 156_000 },
        StrokePoint { position: Point { x: 68.5, y: 64.5 }, pressure: 1.0, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: 156_000 },
    ];
    let fude_falling = make_flow_fude(0.06);
    let falling_dabs = generate_dabs(&fude_falling, falling_points.clone(), false);
    let last_dab = falling_dabs.last().expect("falling breakup emits dabs");
    assert!(
        last_dab.flow >= 0.999
            && last_dab.material[2] > last_dab.material[1]
            && last_dab.material[1] > 0.0
            && last_dab.material[2] < 0.01,
        "expected sub-onset falling opaque breakup link: flow={} incoming={} outgoing={}",
        last_dab.flow,
        last_dab.material[2],
        last_dab.material[1]
    );
    let off_falling_dabs = generate_dabs(&fude_off, falling_points, false);
    let off_falling_px = render_stroke(extent, 901, &fude_off, &off_falling_dabs, off_falling_dabs.len());
    for (px, py) in [(64usize, 64usize), (60usize, 64usize)] {
        let expected_alpha = pixel_alpha(&off_falling_px, px, py);
        assert!(expected_alpha >= 0.999, "amount 0 control at ({px}, {py}): alpha={expected_alpha}");
        for chunk in [falling_dabs.len(), 1] {
            let pixels = render_stroke(extent, 901, &fude_falling, &falling_dabs, chunk);
            let alpha = pixel_alpha(&pixels, px, py);
            assert!(
                (alpha - expected_alpha).abs() <= 1e-4,
                "falling un-attenuated breakup (chunk={chunk}) diverged from amount 0 at ({px}, {py}): got={alpha} expected={expected_alpha}"
            );
        }
    }

    let r5_prefix: Vec<StrokePoint> = (0..=9u32)
        .map(|i| StrokePoint {
            position: Point { x: 32.5 + 8.0 * i as f32, y: 64.5 },
            pressure: 0.25,
            tilt: [0.0, 0.0],
            twist: 0.0,
            elapsed_micros: 8_000 * i,
        })
        .collect();
    let mut r5_slow = r5_prefix.clone();
    r5_slow.push(StrokePoint {
        position: Point { x: 110.5, y: 64.5 },
        pressure: 1.0,
        tilt: [0.0, 0.0],
        twist: 0.0,
        elapsed_micros: 222_000,
    });
    r5_slow.push(*r5_slow.last().unwrap());
    let mut r5_fast = r5_prefix.clone();
    r5_fast.push(StrokePoint {
        position: Point { x: 110.5, y: 64.5 },
        pressure: 1.0,
        tilt: [0.0, 0.0],
        twist: 0.0,
        elapsed_micros: 78_000,
    });
    r5_fast.push(*r5_fast.last().unwrap());

    let fude_27 = make_flow_fude(0.27);
    let r5_prefix_dabs = generate_dabs(&fude_27, r5_prefix, false);
    let r5_slow_dabs = generate_dabs(&fude_27, r5_slow.clone(), false);
    let r5_fast_dabs = generate_dabs(&fude_27, r5_fast, false);
    let r5_off_dabs = generate_dabs(&fude_off, r5_slow, false);
    let last_moving = r5_slow_dabs
        .iter()
        .rev()
        .find(|d| d.motion[0].hypot(d.motion[1]) > 0.01)
        .expect("r5 slow press emits moving link");
    assert!(
        (last_moving.motion[0] - 6.0).abs() < 1e-3
            && last_moving.motion[1].abs() < 1e-3
            && last_moving.flow >= 0.999
            && (last_moving.material[2] - 0.177520).abs() < 0.002
            && (last_moving.material[1] - 0.162357).abs() < 0.002,
        "unexpected r5 last moving link: motion={:?} flow={} in={} out={}",
        last_moving.motion,
        last_moving.flow,
        last_moving.material[2],
        last_moving.material[1]
    );
    for (label, brush, dabs, expected) in [
        ("r5 prefix", &fude_27, &r5_prefix_dabs, 0.25_f64),
        ("r5 amount 0 slow press", &fude_off, &r5_off_dabs, 1.0_f64),
        ("r5 amount 0.27 fast press", &fude_27, &r5_fast_dabs, 1.0_f64),
        ("r5 amount 0.27 slow press", &fude_27, &r5_slow_dabs, 1.0_f64),
    ] {
        for chunk in [dabs.len(), 1] {
            let alpha = pixel_alpha(&render_stroke(extent, 901, brush, dabs, chunk), 80, 64);
            assert!(
                (alpha - expected).abs() <= 1e-3,
                "{label} (chunk={chunk}) at (80, 64): got={alpha} expected={expected}"
            );
        }
    }

    let mut solid_strand_points = Vec::new();
    let mut x = 32.5_f32;
    let mut t = 0u32;
    solid_strand_points.push(StrokePoint {
        position: Point { x, y: 128.5 },
        pressure: 0.25,
        tilt: [0.0, 0.0],
        twist: 0.0,
        elapsed_micros: t,
    });
    for _ in 0..28 {
        x += 10.0;
        t += 6_000;
        solid_strand_points.push(StrokePoint {
            position: Point { x, y: 128.5 },
            pressure: 0.25,
            tilt: [0.0, 0.0],
            twist: 0.0,
            elapsed_micros: t,
        });
    }
    let decel_x = x;
    let fast_only_count = solid_strand_points.len();
    for _ in 0..3 {
        x += 6.0;
        t += 150_000;
        solid_strand_points.push(StrokePoint {
            position: Point { x, y: 128.5 },
            pressure: 1.0,
            tilt: [0.0, 0.0],
            twist: 0.0,
            elapsed_micros: t,
        });
    }
    solid_strand_points.push(*solid_strand_points.last().unwrap());
    let strand_extent = [512u32, 256u32];
    let wide_alpha = |pixels: &[[f64; 4]], x: usize, y: usize| pixels[y * strand_extent[0] as usize + x][3];
    let fast_only_dabs = generate_dabs(&fude_on, solid_strand_points[..fast_only_count].to_vec(), false);
    let full_dabs = generate_dabs(&fude_on, solid_strand_points.clone(), false);
    let off_strand_dabs = generate_dabs(&fude_off, solid_strand_points, false);
    let off_strand_px = render_stroke(strand_extent, 901, &fude_off, &off_strand_dabs, off_strand_dabs.len());
    for chunk in [full_dabs.len(), 1] {
        let fast_only_px = render_stroke(strand_extent, 901, &fude_on, &fast_only_dabs, chunk.min(fast_only_dabs.len()));
        let full_px = render_stroke(strand_extent, 901, &fude_on, &full_dabs, chunk);
        let mut solid_strands_filled = 0usize;
        let mut solid_strands_stuck = 0usize;
        let mut rear_solid_filled = 0usize;
        let mut rear_solid_stuck = 0usize;
        let mut eligible_dry_gaps = 0usize;
        let mut dry_gap_backfills = 0usize;
        for y in 108..148usize {
            for cx in (decel_x as usize + 2)..(decel_x as usize + 16) {
                let before = wide_alpha(&fast_only_px, cx, y);
                let after = wide_alpha(&full_px, cx, y);
                if (before - 0.25).abs() < 1e-4 {
                    if after >= 0.999 {
                        solid_strands_filled += 1;
                    } else {
                        solid_strands_stuck += 1;
                    }
                }
            }
            for cx in (decel_x as usize - 28)..(decel_x as usize - 2) {
                let off_a = wide_alpha(&off_strand_px, cx, y);
                let before = wide_alpha(&fast_only_px, cx, y);
                let after = wide_alpha(&full_px, cx, y);
                if off_a >= 0.999 && before <= 0.01 {
                    eligible_dry_gaps += 1;
                    if after >= 0.5 {
                        dry_gap_backfills += 1;
                    }
                } else if off_a >= 0.999 && (before - 0.25).abs() < 1e-4 {
                    if after >= 0.999 {
                        rear_solid_filled += 1;
                    } else {
                        rear_solid_stuck += 1;
                    }
                }
            }
        }
        assert!(solid_strands_filled > 100, "chunk={chunk}: expected solid strands ahead: {solid_strands_filled}");
        assert_eq!(solid_strands_stuck, 0, "chunk={chunk}: ahead solid strands stuck below 1.0: {solid_strands_stuck}");
        assert!(rear_solid_filled > 50, "chunk={chunk}: expected rear solid strands upgraded: {rear_solid_filled}");
        assert_eq!(rear_solid_stuck, 0, "chunk={chunk}: rear solid strands stuck below 1.0: {rear_solid_stuck}");
        assert!(eligible_dry_gaps > 100, "chunk={chunk}: expected nonempty rear dry-gap sample: {eligible_dry_gaps}");
        assert_eq!(dry_gap_backfills, 0, "chunk={chunk}: backfilled {dry_gap_backfills}/{eligible_dry_gaps} rear dry gaps");
    }
}

#[test]
fn ink_breakup_turns_and_reversals_keep_outgoing_leg_clean_and_old_leg_intact() {
    let extent = [512u32, 512u32];
    let mut brush = layer_core::default_brush(DefaultBrushPreset::Fude);
    brush.diameter = 56.0;
    brush.stabilization.strength = 0.0;
    brush.taper.mode = TaperMode::Off;
    brush.contact.as_mut().unwrap().breakup = 0.6;
    brush.contact.as_mut().unwrap().breakup_speed = 8.0;
    let mut off_brush = brush.clone();
    off_brush.contact.as_mut().unwrap().breakup = 0.0;

    let w = extent[0] as usize;
    let alpha_at = |px: &[[f64; 4]], x: usize, y: usize| px[y * w + x][3];

    let mut fast_leg = Vec::new();
    let mut x = 60.0_f32;
    let mut t = 0u32;
    let y0 = 256.0_f32;
    fast_leg.push(StrokePoint { position: Point { x, y: y0 }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: t });
    for _ in 0..24 {
        x += 10.0;
        t += 7_000;
        fast_leg.push(StrokePoint { position: Point { x, y: y0 }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: t });
    }
    let corner_x = x;
    let fast_dabs = generate_dabs(&brush, fast_leg.clone(), false);
    let fast_px = render_stroke(extent, 901, &brush, &fast_dabs, fast_dabs.len());

    for sign in [1.0_f32, -1.0_f32] {
        let mut pts = fast_leg.clone();
        let mut y = y0;
        let mut tt = t;
        let mut fresh_out = vec![StrokePoint { position: Point { x: corner_x, y: y0 }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: 0 }];
        let mut ft = 0u32;
        for step in [32.0_f32, 8.0, 8.0, 8.0, 12.0, 16.0, 20.0, 20.0, 20.0] {
            y += sign * step;
            tt += 160_000;
            ft += 160_000;
            pts.push(StrokePoint { position: Point { x: corner_x, y }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: tt });
            fresh_out.push(StrokePoint { position: Point { x: corner_x, y }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: ft });
        }
        let full_dabs = generate_dabs(&brush, pts.clone(), false);
        let off_dabs = generate_dabs(&off_brush, pts, false);
        let fresh_dabs = generate_dabs(&brush, fresh_out, false);
        let off_px = render_stroke(extent, 901, &off_brush, &off_dabs, off_dabs.len());
        let full_px = render_stroke(extent, 901, &brush, &full_dabs, full_dabs.len());
        let fresh_px = render_stroke(extent, 901, &brush, &fresh_dabs, fresh_dabs.len());

        let mut old_holes = 0usize;
        let mut old_backfills = 0usize;
        for py in 236..276usize {
            if (sign > 0.0 && py >= 256) || (sign < 0.0 && py <= 256) { continue; }
            for px in (corner_x as usize - 52)..(corner_x as usize - 1) {
                if alpha_at(&off_px, px, py) >= 0.95 && alpha_at(&fast_px, px, py) <= 0.01 {
                    old_holes += 1;
                    if alpha_at(&full_px, px, py) >= 0.5 {
                        old_backfills += 1;
                    }
                }
            }
        }
        assert!(old_holes >= 40, "turn sign={sign}: expected old-leg holes ({old_holes})");
        assert_eq!(old_backfills, 0, "turn sign={sign}: old-leg dry holes backfilled ({old_backfills})");

        let y_range = if sign > 0.0 { 300..356usize } else { 156..212usize };
        let (mut left_fresh, mut right_fresh, mut left_solid, mut right_solid) = (0usize, 0usize, 0usize, 0usize);
        for py in y_range {
            for px in (corner_x as usize - 18)..(corner_x as usize - 2) {
                if alpha_at(&fresh_px, px, py) >= 0.95 {
                    left_fresh += 1;
                    if alpha_at(&full_px, px, py) >= 0.95 { left_solid += 1; }
                }
            }
            for px in (corner_x as usize + 2)..(corner_x as usize + 18) {
                if alpha_at(&fresh_px, px, py) >= 0.95 {
                    right_fresh += 1;
                    if alpha_at(&full_px, px, py) >= 0.95 { right_solid += 1; }
                }
            }
        }
        assert!(left_fresh > 300 && right_fresh > 300);
        assert!(
            left_solid * 10 >= left_fresh * 8 && right_solid * 10 >= right_fresh * 8,
            "turn sign={sign}: outgoing halves diverged from fresh outgoing control: left={left_solid}/{left_fresh} right={right_solid}/{right_fresh}"
        );
    }

    let mut rev_pts = fast_leg.clone();
    let mut rx = corner_x;
    let mut rt = t;
    for step in [24.0_f32, 8.0, 8.0, 12.0, 16.0, 16.0] {
        rx -= step;
        rt += 160_000;
        rev_pts.push(StrokePoint { position: Point { x: rx, y: y0 }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: rt });
    }
    let rev_dabs = generate_dabs(&brush, rev_pts.clone(), false);
    let rev_off_dabs = generate_dabs(&off_brush, rev_pts, false);
    let rev_px = render_stroke(extent, 901, &brush, &rev_dabs, rev_dabs.len());
    let rev_off_px = render_stroke(extent, 901, &off_brush, &rev_off_dabs, rev_off_dabs.len());
    let mut mid_solid = 0usize;
    let mut mid_painted = 0usize;
    for py in 240..272usize {
        for px in (corner_x as usize - 64)..(corner_x as usize - 10) {
            if alpha_at(&rev_off_px, px, py) >= 0.95 {
                mid_solid += 1;
                if alpha_at(&rev_px, px, py) >= 0.95 {
                    mid_painted += 1;
                }
            }
        }
    }
    assert!(
        mid_solid > 500 && mid_painted * 10 >= mid_solid * 7,
        "180-degree slow reversal pinched or dropped outgoing paint: painted={mid_painted}/{mid_solid}"
    );

    let mut fast_rev_pts = fast_leg.clone();
    let mut frx = corner_x;
    let mut frt = t;
    for step in [24.0_f32, 16.0, 16.0, 16.0] {
        frx -= step;
        frt += 12_000;
        fast_rev_pts.push(StrokePoint { position: Point { x: frx, y: y0 }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: frt });
    }
    let fast_rev_dabs = generate_dabs(&brush, fast_rev_pts, false);
    let fast_rev_px = render_stroke(extent, 901, &brush, &fast_rev_dabs, fast_rev_dabs.len());
    let mut rev_mid_distinct_y = 0usize;
    let mid_x = corner_x as usize - 12;
    let mut prev_solid = alpha_at(&fast_rev_px, mid_x, 238) >= 0.5;
    for py in 239..274usize {
        let cur_solid = alpha_at(&fast_rev_px, mid_x, py) >= 0.5;
        if cur_solid != prev_solid {
            rev_mid_distinct_y += 1;
            prev_solid = cur_solid;
        }
    }
    assert!(
        rev_mid_distinct_y >= 1,
        "fast 180-degree reversal collapsed lateral strand variation at midpoint x={mid_x}"
    );
}

#[test]
fn ink_breakup_rear_history_handles_plateau_rests_and_wide_nib() {
    let extent = [1024u32, 256u32];
    let w = extent[0] as usize;
    let alpha_at = |px: &[[f64; 4]], x: usize, y: usize| px[y * w + x][3];
    let make_flow_fude = |breakup: f32| {
        let mut brush = layer_core::default_brush(DefaultBrushPreset::Fude);
        brush.diameter = 60.0;
        brush.stabilization.strength = 0.0;
        brush.taper.mode = TaperMode::Off;
        brush.mappings = vec![BrushMapping {
            sensor: BrushSensor::Pressure,
            target: BrushTarget::Flow,
            combine: BrushCombine::Multiply,
            input_min: 0.0,
            input_max: 1.0,
            output_scale: 1.0,
            output_bias: 0.0,
            curve: BrushCurve::LINEAR,
        }]
        .into();
        brush.contact.as_mut().unwrap().breakup = breakup;
        brush.contact.as_mut().unwrap().breakup_speed = 8.0;
        brush
    };

    let fude_on = make_flow_fude(0.6);
    let fude_off = make_flow_fude(0.0);

    let mut plateau_pts = Vec::new();
    let mut x = 40.5_f32;
    let mut t = 0u32;
    plateau_pts.push(StrokePoint { position: Point { x, y: 128.5 }, pressure: 0.25, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: t });
    for _ in 0..28 {
        x += 10.0;
        t += 7_000;
        plateau_pts.push(StrokePoint { position: Point { x, y: 128.5 }, pressure: 0.25, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: t });
    }
    let decel_x = x;
    let fast_prefix_len = plateau_pts.len();
    for i in 1..=16u32 {
        let f = i as f32 / 16.0;
        let speed = 1400.0 * (1.0 - f) + 280.0 * f;
        x += 8.0;
        t += (8.0 / speed * 1_000_000.0).round() as u32;
        plateau_pts.push(StrokePoint { position: Point { x, y: 128.5 }, pressure: 0.25, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: t });
    }
    let plateau_start_len = plateau_pts.len();
    let plateau_x = x;
    for _ in 0..10 {
        x += 6.0;
        t += (6.0_f32 / 280.0 * 1_000_000.0).round() as u32;
        plateau_pts.push(StrokePoint { position: Point { x, y: 128.5 }, pressure: 1.0, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: t });
    }
    plateau_pts.push(*plateau_pts.last().unwrap());

    let p_fast_dabs = generate_dabs(&fude_on, plateau_pts[..fast_prefix_len].to_vec(), false);
    let p_mid_dabs = generate_dabs(&fude_on, plateau_pts[..plateau_start_len].to_vec(), false);
    let p_full_dabs = generate_dabs(&fude_on, plateau_pts.clone(), false);
    let p_off_dabs = generate_dabs(&fude_off, plateau_pts, false);
    let p_off_px = render_stroke(extent, 901, &fude_off, &p_off_dabs, p_off_dabs.len());
    for chunk in [p_full_dabs.len(), 1] {
        let fast_px = render_stroke(extent, 901, &fude_on, &p_fast_dabs, chunk.min(p_fast_dabs.len()));
        let mid_px = render_stroke(extent, 901, &fude_on, &p_mid_dabs, chunk.min(p_mid_dabs.len()));
        let full_px = render_stroke(extent, 901, &fude_on, &p_full_dabs, chunk);
        let mut dry_gaps = 0usize;
        let mut dry_backfills = 0usize;
        for y in 108..148usize {
            for cx in (decel_x as usize - 28)..(decel_x as usize - 2) {
                if alpha_at(&p_off_px, cx, y) >= 0.20 && alpha_at(&fast_px, cx, y) <= 0.01 {
                    dry_gaps += 1;
                    if alpha_at(&full_px, cx, y) >= 0.15 {
                        dry_backfills += 1;
                    }
                }
            }
        }
        let mut plateau_solid_upgraded = 0usize;
        let mut plateau_solid_stuck = 0usize;
        for y in 108..148usize {
            for cx in (plateau_x as usize - 24)..(plateau_x as usize - 2) {
                let before = alpha_at(&mid_px, cx, y);
                let after = alpha_at(&full_px, cx, y);
                if alpha_at(&p_off_px, cx, y) >= 0.999 && (before - 0.25).abs() < 1e-4 {
                    if after >= 0.999 {
                        plateau_solid_upgraded += 1;
                    } else {
                        plateau_solid_stuck += 1;
                    }
                }
            }
        }
        assert!(dry_gaps >= 80, "plateau chunk={chunk}: expected nonempty dry gaps ({dry_gaps})");
        assert_eq!(dry_backfills, 0, "plateau chunk={chunk}: backfilled {dry_backfills}/{dry_gaps} dry gaps");
        assert!(plateau_solid_upgraded >= 80, "plateau chunk={chunk}: expected solid upgrades ({plateau_solid_upgraded})");
        assert_eq!(plateau_solid_stuck, 0, "plateau chunk={chunk}: rear solid strands stuck ({plateau_solid_stuck})");
    }

    let mut acc_pts = Vec::new();
    let mut ax = 40.5_f32;
    let mut at = 0u32;
    acc_pts.push(StrokePoint { position: Point { x: ax, y: 128.5 }, pressure: 0.25, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: at });
    for i in 1..=12u32 {
        let speed = 100.0 + 1100.0 * (i as f32 / 12.0);
        ax += 8.0;
        at += (8.0 / speed * 1_000_000.0).round() as u32;
        acc_pts.push(StrokePoint { position: Point { x: ax, y: 128.5 }, pressure: 0.25, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: at });
    }
    let acc_end_x = ax;
    let acc_pre_len = acc_pts.len();
    let mut acc_fast_pts = acc_pts.clone();
    let mut afx = ax;
    let mut aft = at;
    for _ in 0..3 {
        afx += 6.0;
        aft += 5_000;
        acc_fast_pts.push(StrokePoint { position: Point { x: afx, y: 128.5 }, pressure: 1.0, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: aft });
    }
    acc_fast_pts.push(*acc_fast_pts.last().unwrap());
    for _ in 0..3 {
        ax += 6.0;
        at += 150_000;
        acc_pts.push(StrokePoint { position: Point { x: ax, y: 128.5 }, pressure: 1.0, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: at });
    }
    acc_pts.push(*acc_pts.last().unwrap());
    let fude_27 = make_flow_fude(0.27);
    let acc_pre_dabs = generate_dabs(&fude_27, acc_pts[..acc_pre_len].to_vec(), false);
    let acc_fast_dabs = generate_dabs(&fude_27, acc_fast_pts, false);
    let acc_full_dabs = generate_dabs(&fude_27, acc_pts, false);
    let acc_pre_px = render_stroke(extent, 901, &fude_27, &acc_pre_dabs, acc_pre_dabs.len());
    let acc_fast_px = render_stroke(extent, 901, &fude_27, &acc_fast_dabs, acc_fast_dabs.len());
    let acc_full_px = render_stroke(extent, 901, &fude_27, &acc_full_dabs, acc_full_dabs.len());
    let mut acc_upgraded = 0usize;
    let mut acc_stuck = 0usize;
    for y in 110..146usize {
        for cx in (acc_end_x as usize - 24)..(acc_end_x as usize - 2) {
            if alpha_at(&acc_fast_px, cx, y) >= 0.999 && (alpha_at(&acc_pre_px, cx, y) - 0.25).abs() < 1e-4 {
                if alpha_at(&acc_full_px, cx, y) >= 0.999 {
                    acc_upgraded += 1;
                } else {
                    acc_stuck += 1;
                }
            }
        }
    }
    assert!(acc_upgraded >= 400, "accel->slow press: expected solid upgrades ({acc_upgraded})");
    assert_eq!(acc_stuck, 0, "accel->slow press: solid strands stuck ({acc_stuck})");

    for rest_us in [200_000u32, 800_000u32] {
        let mut rest_pts = Vec::new();
        let mut rx = 40.5_f32;
        let mut rt = 0u32;
        rest_pts.push(StrokePoint { position: Point { x: rx, y: 128.5 }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: rt });
        for _ in 0..32 {
            rx += 10.0;
            rt += 7_000;
            rest_pts.push(StrokePoint { position: Point { x: rx, y: 128.5 }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: rt });
        }
        let rest_x = rx;
        let pre_len = rest_pts.len();
        rt += rest_us;
        rest_pts.push(StrokePoint { position: Point { x: rx, y: 128.5 }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: rt });
        for _ in 0..10 {
            rx += 8.0;
            rt += 120_000;
            rest_pts.push(StrokePoint { position: Point { x: rx, y: 128.5 }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: rt });
        }
        let mut brush = layer_core::default_brush(DefaultBrushPreset::Fude);
        brush.diameter = 56.0;
        brush.stabilization.strength = 0.0;
        brush.taper.mode = TaperMode::Off;
        brush.contact.as_mut().unwrap().breakup = 0.6;
        brush.contact.as_mut().unwrap().breakup_speed = 8.0;
        let mut off = brush.clone();
        off.contact.as_mut().unwrap().breakup = 0.0;

        let pre_dabs = generate_dabs(&brush, rest_pts[..pre_len].to_vec(), false);
        let full_dabs = generate_dabs(&brush, rest_pts.clone(), false);
        let off_dabs = generate_dabs(&off, rest_pts, false);
        let pre_px = render_stroke(extent, 901, &brush, &pre_dabs, pre_dabs.len());
        let full_px = render_stroke(extent, 901, &brush, &full_dabs, full_dabs.len());
        let off_px = render_stroke(extent, 901, &off, &off_dabs, off_dabs.len());
        let mut holes = 0usize;
        let mut backfills = 0usize;
        for y in 106..150usize {
            for cx in (rest_x as usize - 26)..(rest_x as usize - 2) {
                if alpha_at(&off_px, cx, y) >= 0.95 && alpha_at(&pre_px, cx, y) <= 0.01 {
                    holes += 1;
                    if alpha_at(&full_px, cx, y) >= 0.5 {
                        backfills += 1;
                    }
                }
            }
        }
        assert!(holes >= 80, "rest={rest_us}: expected nonempty pre-rest holes ({holes})");
        assert_eq!(backfills, 0, "rest={rest_us}: post-rest pull backfilled {backfills}/{holes} pre-rest dry holes");
    }

    let mut wide = layer_core::default_brush(DefaultBrushPreset::Fude);
    wide.diameter = 24.0;
    wide.aspect = 0.16;
    wide.angle_radians = std::f32::consts::FRAC_PI_2;
    wide.stabilization.strength = 0.0;
    wide.taper.mode = TaperMode::Off;
    wide.contact.as_mut().unwrap().breakup = 0.6;
    wide.contact.as_mut().unwrap().breakup_speed = 8.0;
    wide.contact.as_mut().unwrap().depletion = 0.015;
    let mut wide_off = wide.clone();
    wide_off.contact.as_mut().unwrap().breakup = 0.0;

    let mut wide_pts = Vec::new();
    let mut wx = 120.5_f32;
    let mut wt = 0u32;
    wide_pts.push(StrokePoint { position: Point { x: wx, y: 128.5 }, pressure: 0.75, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: wt });
    for i in 0..36u32 {
        wx += 12.0;
        wt += 8_000;
        let pr = 0.72 + 0.18 * (i as f32 * 0.2).sin();
        wide_pts.push(StrokePoint { position: Point { x: wx, y: 128.5 }, pressure: pr, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: wt });
    }
    let wide_decel_x = wx;
    let wide_pre_len = wide_pts.len();
    for _ in 0..16 {
        wx += 6.0;
        wt += 150_000;
        wide_pts.push(StrokePoint { position: Point { x: wx, y: 128.5 }, pressure: 0.90, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: wt });
    }
    let wide_pre_dabs = generate_dabs(&wide, wide_pts[..wide_pre_len].to_vec(), false);
    let wide_full_dabs = generate_dabs(&wide, wide_pts.clone(), false);
    let wide_off_dabs = generate_dabs(&wide_off, wide_pts, false);
    let wide_pre_px = render_stroke(extent, 901, &wide, &wide_pre_dabs, wide_pre_dabs.len());
    let wide_full_px = render_stroke(extent, 901, &wide, &wide_full_dabs, wide_full_dabs.len());
    let wide_off_px = render_stroke(extent, 901, &wide_off, &wide_off_dabs, wide_off_dabs.len());
    let mut wide_holes = 0usize;
    let mut wide_backfills = 0usize;
    for y in 120..138usize {
        for cx in (wide_decel_x as usize - 60)..(wide_decel_x as usize - 2) {
            if alpha_at(&wide_off_px, cx, y) >= 0.75 && alpha_at(&wide_pre_px, cx, y) <= 0.01 {
                wide_holes += 1;
                if alpha_at(&wide_full_px, cx, y) >= 0.5 {
                    wide_backfills += 1;
                }
            }
        }
    }
    assert!(wide_holes >= 40, "wide rotated nib: expected nonempty holes ({wide_holes})");
    assert_eq!(wide_backfills, 0, "wide rotated nib backfilled {wide_backfills}/{wide_holes} holes");
}

#[test]
fn ink_breakup_held_cut_preview_landing_commit_and_edit_last_stroke_parity() {
    use layer_core::{Document, authored::Artwork};
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, LiveBrushEdit, LiveContactMetadata, LiveEditStatus,
        LiveEditSubmitResult, PenEvent, PenPhase, SampleFlags, ToolKind, ViewTransform, input_queue,
    };
    use crate::test_support::{view, wait_until};

    let pump_jobs = |engine: &mut CanvasEngine<crate::WgpuRasterizer>| {
        while let Some(job) = engine.take_live_edit_dab_job() {
            let id = job.id;
            let out = job.run();
            engine.complete_live_edit_dab_job(id, out);
        }
    };

    let extent = [1024u32, 256u32];
    for taper_mode in [TaperMode::Off, TaperMode::Fixed] {
        let mut brush = layer_core::default_brush(DefaultBrushPreset::Fude);
        brush.diameter = 56.0;
        brush.stabilization.strength = 0.0;
        brush.taper.mode = taper_mode;
        brush.taper.fixed_widths = [3.0, 3.0];
        brush.contact.as_mut().unwrap().breakup = 0.6;
        brush.contact.as_mut().unwrap().breakup_speed = 8.0;

        let run_fresh_commit = |b: &BrushSnapshot, pts: &[StrokePoint], cut_at: Option<usize>| -> (CanvasEngine<crate::WgpuRasterizer>, u64, Vec<u8>) {
            let mut artwork = Artwork::new(extent).unwrap();
            let composition = artwork.compositions.get_mut(artwork.root).unwrap();
            composition.color = DocumentColor { depth: SampleDepth::F32, ..Default::default() };
            composition.blend = BlendSpace::Linear;
            let (occ, target) = crate::test_support::add_paint(&mut artwork, "Paint", extent);
            let mut doc = Document::from_artwork(artwork).unwrap();
            doc.working.occurrence = Some(occ);
            doc.working.target = Some(target);
            doc.working.layer_selection.insert(occ);
            doc.working.layer_anchor = Some(occ);
            let renderer = crate::WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
            let (mut input, consumer) = input_queue(4096);
            let mut engine = CanvasEngine::new(renderer, doc, consumer, view(extent), ViewTransform::IDENTITY).unwrap();
            engine.set_brush(b.clone()).unwrap();
            engine.set_live_contact(Some(LiveContactMetadata {
                preset_id: DefaultBrushPreset::Fude as u32,
                contact_generation: 1,
                primary_color_linear: b.color_rgba_linear,
                secondary_color_linear: b.color_dynamics.secondary_color_rgba_linear,
            }));
            engine.set_instant_feedback(InstantFeedbackConfig { enabled: true, use_platform_prediction: false, ..Default::default() }).unwrap();
            let mut clock = 1_000_000_000u64;
            wait_until("breakup parity initial frame", || {
                clock += 16_666_667;
                engine.render_frame_for(clock, clock + 16_666_667).unwrap();
                engine.backend_mut().wait_idle().unwrap();
                if engine.has_pending_input() || engine.has_pending_document_edits() { Err(()) } else { Ok(()) }
            });
            let base = clock;
            for (i, pt) in pts.iter().enumerate() {
                let ts = base + u64::from(pt.elapsed_micros) * 1_000;
                clock = ts;
                let phase = if i == 0 { PenPhase::Down } else if i + 1 == pts.len() { PenPhase::Up } else { PenPhase::Move };
                let ev = PenEvent {
                    device_id: 1, sequence: i as u64 + 1, timestamp_ns: ts, view_revision: 0,
                    surface_position: pt.position, pressure: pt.pressure,
                    tilt_radians: pt.tilt, twist_radians: pt.twist, distance: 0.0,
                    phase, tool: ToolKind::Pen, flags: SampleFlags::PRIMARY,
                };
                input.push(ev).unwrap();
                engine.capture_queued_contact(ev);
                if cut_at == Some(i) || i % 6 == 5 {
                    engine.render_frame_for(clock, clock + 5_000_000).unwrap();
                    engine.backend_mut().wait_idle().unwrap();
                }
            }
            wait_until("breakup parity commit settles", || {
                clock += 16_000_000;
                pump_jobs(&mut engine);
                engine.render_frame_for(clock, clock + 5_000_000).unwrap();
                let _ = engine.poll_stamp_publication().unwrap();
                pump_jobs(&mut engine);
                engine.backend_mut().wait_idle().unwrap();
                let has_preview = engine.backend().preview_layers.values().any(|l| !l.pages.is_empty());
                let ready = matches!(engine.live_edit_status(), LiveEditStatus::Ready { .. });
                if engine.has_active_stroke() || engine.has_pending_input() || engine.has_pending_document_edits()
                    || engine.raster_backing_pending() || engine.live_edit_settle_pending() || has_preview || !ready
                { Err(()) } else { Ok(()) }
            });
            let pixels = engine.backend_mut().readback_srgb_rgba8().unwrap();
            (engine, clock, pixels)
        };
        let wait_settle = |engine: &mut CanvasEngine<crate::WgpuRasterizer>, clock: &mut u64, label: &str| -> Vec<u8> {
            wait_until(label, || {
                *clock += 16_000_000;
                pump_jobs(engine);
                engine.render_frame_for(*clock, *clock + 5_000_000).unwrap();
                let _ = engine.poll_stamp_publication().unwrap();
                pump_jobs(engine);
                engine.backend_mut().wait_idle().unwrap();
                if engine.has_pending_document_edits() || engine.raster_backing_pending()
                    || engine.live_edit_settle_pending() || engine.backend().has_pending_submission()
                { Err(()) } else { Ok(()) }
            });
            engine.backend_mut().readback_srgb_rgba8().unwrap()
        };

        let mut pts = Vec::new();
        let (mut x, mut t_us) = (60.0_f32, 0u32);
        for i in 0..56usize {
            if i > 0 {
                if i <= 32 { x += 12.0; t_us += 7_000; } else { x += 8.0; t_us += 120_000; }
            }
            pts.push(StrokePoint { position: Point { x, y: 128.0 }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: t_us });
        }

        let (mut engine, mut clock, committed) = run_fresh_commit(&brush, &pts, None);
        let mut edited = brush.clone();
        edited.contact.as_mut().unwrap().breakup = 0.25;
        let (_, _, fresh_25) = run_fresh_commit(&edited, &pts, None);

        assert_eq!(engine.preview_last_stroke(1, LiveBrushEdit::replace(edited.clone())), LiveEditSubmitResult::Accepted);
        wait_until("breakup edit-last-stroke preview", || {
            clock += 16_000_000;
            pump_jobs(&mut engine);
            engine.render_frame_for(clock, clock + 5_000_000).unwrap();
            pump_jobs(&mut engine);
            engine.backend_mut().wait_idle().unwrap();
            if engine.has_pending_document_edits() || engine.backend().has_pending_submission() { Err(()) } else { Ok(()) }
        });
        let previewed = engine.backend_mut().readback_srgb_rgba8().unwrap();
        assert_ne!(previewed, committed, "Edit Last Stroke preview must change display (taper={taper_mode:?})");
        assert_eq!(previewed, fresh_25, "Edit Last Stroke .25 preview diverged from fresh .25 commit (taper={taper_mode:?})");

        assert_eq!(engine.settle_last_stroke(LiveBrushEdit::replace(edited)), LiveEditSubmitResult::Accepted);
        let settled_25 = wait_settle(&mut engine, &mut clock, "breakup edit-last-stroke .25 settle");
        assert_eq!(settled_25, fresh_25, "Edit Last Stroke .25 settle diverged from fresh .25 commit (taper={taper_mode:?})");

        assert_eq!(engine.settle_last_stroke(LiveBrushEdit::replace(brush.clone())), LiveEditSubmitResult::Accepted);
        let replayed = wait_settle(&mut engine, &mut clock, "breakup edit-last-stroke restore");
        assert_eq!(committed, replayed, "Edit Last Stroke replay diverged from live commit (taper={taper_mode:?})");
    }
}

fn astra_r6_brush(breakup: f32, taper: TaperMode) -> BrushSnapshot {
    let mut brush = layer_core::default_brush(DefaultBrushPreset::Fude);
    brush.diameter = 56.0;
    brush.stabilization.strength = 0.0;
    brush.stabilization.pressure_smoothing = 0.0;
    brush.taper.mode = taper;
    if taper == TaperMode::Fixed {
        brush.taper.fixed_widths = [3.0, 0.0];
    }
    brush.contact.as_mut().unwrap().breakup = breakup;
    brush.contact.as_mut().unwrap().breakup_speed = 8.0;
    brush
}

fn astra_r6_prefix() -> Vec<StrokePoint> {
    let mut pts: Vec<StrokePoint> = (0..=21u32)
        .map(|i| StrokePoint {
            position: Point { x: 40.0 + 30.0 * i as f32, y: 80.0 },
            pressure: 0.85,
            tilt: [0.0, 0.0],
            twist: 0.0,
            elapsed_micros: 20_000 * i,
        })
        .collect();
    pts.push(StrokePoint {
        position: Point { x: 690.0, y: 80.0 },
        pressure: 0.85,
        tilt: [0.0, 0.0],
        twist: 0.0,
        elapsed_micros: 434_000,
    });
    pts
}

fn run_live_edit_roundtrip(extent: [u32; 2], brush: &BrushSnapshot, pts: &[StrokePoint], cut_idx: usize) -> (Vec<u8>, Vec<u8>) {
    use layer_core::{Document, authored::Artwork};
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, LiveBrushEdit, LiveContactMetadata, LiveEditStatus,
        LiveEditSubmitResult, PenEvent, PenPhase, SampleFlags, ToolKind, ViewTransform, input_queue,
    };
    use crate::test_support::{view, wait_until};

    let pump_jobs = |engine: &mut CanvasEngine<crate::WgpuRasterizer>| {
        while let Some(job) = engine.take_live_edit_dab_job() {
            let id = job.id;
            let out = job.run();
            engine.complete_live_edit_dab_job(id, out);
        }
    };
    let mut artwork = Artwork::new(extent).unwrap();
    let composition = artwork.compositions.get_mut(artwork.root).unwrap();
    composition.color = DocumentColor { depth: SampleDepth::F32, ..Default::default() };
    composition.blend = BlendSpace::Linear;
    let (occ, target) = crate::test_support::add_paint(&mut artwork, "Paint", extent);
    let mut doc = Document::from_artwork(artwork).unwrap();
    doc.working.occurrence = Some(occ);
    doc.working.target = Some(target);
    doc.working.layer_selection.insert(occ);
    doc.working.layer_anchor = Some(occ);
    let renderer = crate::WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let (mut input, consumer) = input_queue(4096);
    let mut engine = CanvasEngine::new(renderer, doc, consumer, view(extent), ViewTransform::IDENTITY).unwrap();
    engine.set_brush(brush.clone()).unwrap();
    engine.set_live_contact(Some(LiveContactMetadata {
        preset_id: DefaultBrushPreset::Fude as u32,
        contact_generation: 1,
        primary_color_linear: brush.color_rgba_linear,
        secondary_color_linear: brush.color_dynamics.secondary_color_rgba_linear,
    }));
    engine.set_instant_feedback(InstantFeedbackConfig { enabled: true, use_platform_prediction: false, ..Default::default() }).unwrap();
    let mut clock = 1_000_000_000u64;
    wait_until("r6 initial frame", || {
        clock += 16_666_667;
        engine.render_frame_for(clock, clock + 16_666_667).unwrap();
        engine.backend_mut().wait_idle().unwrap();
        if engine.has_pending_input() || engine.has_pending_document_edits() { Err(()) } else { Ok(()) }
    });
    let base = clock;
    for (i, pt) in pts.iter().enumerate() {
        let ts = base + u64::from(pt.elapsed_micros) * 1_000;
        clock = ts;
        let phase = if i == 0 { PenPhase::Down } else if i + 1 == pts.len() { PenPhase::Up } else { PenPhase::Move };
        let ev = PenEvent {
            device_id: 1, sequence: i as u64 + 1, timestamp_ns: ts, view_revision: 0,
            surface_position: pt.position, pressure: pt.pressure,
            tilt_radians: pt.tilt, twist_radians: pt.twist, distance: 0.0,
            phase, tool: ToolKind::Pen, flags: SampleFlags::PRIMARY,
        };
        input.push(ev).unwrap();
        engine.capture_queued_contact(ev);
        if i == cut_idx || i % 6 == 5 {
            engine.render_frame_for(clock, clock + 5_000_000).unwrap();
            engine.backend_mut().wait_idle().unwrap();
        }
    }
    wait_until("r6 commit settles", || {
        clock += 16_000_000;
        pump_jobs(&mut engine);
        engine.render_frame_for(clock, clock + 5_000_000).unwrap();
        let _ = engine.poll_stamp_publication().unwrap();
        pump_jobs(&mut engine);
        engine.backend_mut().wait_idle().unwrap();
        let has_preview = engine.backend().preview_layers.values().any(|l| !l.pages.is_empty());
        let ready = matches!(engine.live_edit_status(), LiveEditStatus::Ready { .. });
        if engine.has_active_stroke() || engine.has_pending_input() || engine.has_pending_document_edits()
            || engine.raster_backing_pending() || engine.live_edit_settle_pending() || has_preview || !ready
        { Err(()) } else { Ok(()) }
    });
    let committed = engine.backend_mut().readback_srgb_rgba8().unwrap();
    assert_eq!(engine.settle_last_stroke(LiveBrushEdit::replace(brush.clone())), LiveEditSubmitResult::Accepted);
    wait_until("r6 edit replay settles", || {
        clock += 16_000_000;
        pump_jobs(&mut engine);
        engine.render_frame_for(clock, clock + 5_000_000).unwrap();
        let _ = engine.poll_stamp_publication().unwrap();
        pump_jobs(&mut engine);
        engine.backend_mut().wait_idle().unwrap();
        if engine.has_pending_document_edits() || engine.raster_backing_pending()
            || engine.live_edit_settle_pending() || engine.backend().has_pending_submission()
        { Err(()) } else { Ok(()) }
    });
    let replayed = engine.backend_mut().readback_srgb_rgba8().unwrap();
    (committed, replayed)
}

#[test]
fn ink_breakup_rest_does_not_repaint_pending_moving_span() {
    let extent = [1024, 160];
    let w = extent[0] as usize;
    let idx = 72 * w + 687;

    for taper in [TaperMode::Off, TaperMode::Fixed] {
        let brush = astra_r6_brush(0.6, taper);
        let off_brush = astra_r6_brush(0.0, taper);
        let mut prefix_pts = astra_r6_prefix();
        prefix_pts.push(*prefix_pts.last().unwrap());
        let prefix_dabs = generate_dabs(&brush, prefix_pts.clone(), false);
        let off_dabs = generate_dabs(&off_brush, prefix_pts, false);
        let off_px = render_stroke(extent, 901, &off_brush, &off_dabs, off_dabs.len());
        let prefix_px = render_stroke(extent, 901, &brush, &prefix_dabs, prefix_dabs.len());
        assert!(off_px[idx][3] >= 0.999, "taper={taper:?} amount-zero control at (687,72): {}", off_px[idx][3]);
        assert!(prefix_px[idx][3] <= 0.01, "taper={taper:?} prefix hole at (687,72): {}", prefix_px[idx][3]);

        let old_holes: Vec<usize> = (55..105usize)
            .flat_map(|y| (668..690usize).map(move |x| y * w + x))
            .filter(|&k| off_px[k][3] >= 0.99 && prefix_px[k][3] <= 0.01)
            .collect();
        assert!(!old_holes.is_empty(), "expected non-empty dry hole sample in overlap");

        for rest_us in [200_000u32, 800_000u32] {
            let mut resume_pts = astra_r6_prefix();
            resume_pts.push(StrokePoint { position: Point { x: 690.0, y: 80.0 }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: 434_000 + rest_us });
            resume_pts.push(StrokePoint { position: Point { x: 698.0, y: 80.0 }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: 434_000 + rest_us + 120_000 });
            resume_pts.push(*resume_pts.last().unwrap());
            let resume_dabs = generate_dabs(&brush, resume_pts.clone(), false);

            let mut lift_pts = astra_r6_prefix();
            lift_pts.push(StrokePoint { position: Point { x: 690.0, y: 80.0 }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: 434_000 + rest_us });
            lift_pts.push(*lift_pts.last().unwrap());
            let lift_dabs = generate_dabs(&brush, lift_pts, false);

            for pkt in [resume_dabs.len(), 1] {
                let resume_px = render_stroke(extent, 901, &brush, &resume_dabs, pkt);
                assert!(
                    resume_px[idx][3] <= 0.01,
                    "taper={taper:?} rest {rest_us} us + resume repainted (687,72) (pkt={pkt}): {}",
                    resume_px[idx][3]
                );
                let filled = old_holes.iter().filter(|&&k| resume_px[k][3] > 0.05).count();
                assert_eq!(filled, 0, "taper={taper:?} rest {rest_us} us + resume filled {filled}/{} old holes (pkt={pkt})", old_holes.len());
                assert!(
                    resume_px[80 * w + 716][3] >= 0.95,
                    "taper={taper:?} rest {rest_us} us outgoing forward paint at (716,80) must refill: {}",
                    resume_px[80 * w + 716][3]
                );

                let lift_px = render_stroke(extent, 901, &brush, &lift_dabs, pkt.min(lift_dabs.len()));
                assert!(
                    lift_px[idx][3] <= 0.01,
                    "taper={taper:?} lift at {rest_us} us rest repainted (687,72) (pkt={pkt}): {}",
                    lift_px[idx][3]
                );
            }
            if rest_us == 200_000 {
                let (committed, replayed) = run_live_edit_roundtrip(extent, &brush, &resume_pts, astra_r6_prefix().len());
                assert_eq!(committed, replayed, "taper={taper:?} cut at pause + Edit Last Stroke replay must match");
            }
        }
    }

    let brush = astra_r6_brush(0.6, TaperMode::Off);
    let mut emitted_prefix: Vec<StrokePoint> = (0..=22u32)
        .map(|i| StrokePoint { position: Point { x: 30.0 + 30.0 * i as f32, y: 80.0 }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: 20_000 * i })
        .collect();
    let mut em_no_rest = emitted_prefix.clone();
    em_no_rest.push(*emitted_prefix.last().unwrap());
    let em_base_px = render_stroke(extent, 901, &brush, &generate_dabs(&brush, em_no_rest, false), 1);
    emitted_prefix.push(StrokePoint { position: Point { x: 690.0, y: 80.0 }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: 640_000 });
    emitted_prefix.push(*emitted_prefix.last().unwrap());
    let em_lift_px = render_stroke(extent, 901, &brush, &generate_dabs(&brush, emitted_prefix, false), 1);
    assert_eq!(em_base_px, em_lift_px, "already-emitted approach + rest lift must be pixel-identical to no-rest flush");
}

#[test]
fn ink_breakup_short_turn_keeps_prior_leg_strand_in_rear_overlap() {
    let extent = [1024, 160];
    let w = extent[0] as usize;

    for taper in [TaperMode::Off, TaperMode::Fixed] {
        let brush = astra_r6_brush(0.6, taper);
        let off_brush = astra_r6_brush(0.0, taper);

        for (label, target_y, check_y, out_y) in [
            ("down", 88.0_f32, 72usize, 104usize),
            ("up", 72.0_f32, 87usize, 55usize),
        ] {
            let mut pts = astra_r6_prefix();
            pts.push(StrokePoint {
                position: Point { x: 690.0, y: target_y },
                pressure: 0.85,
                tilt: [0.0, 0.0],
                twist: 0.0,
                elapsed_micros: 554_000,
            });
            pts.push(*pts.last().unwrap());
            let dabs = generate_dabs(&brush, pts.clone(), false);
            let n = dabs.len();
            assert!(n >= 3);
            let dy1 = (target_y - 80.0).signum() * 7.0;
            let dy2 = (target_y - 80.0).signum() * 1.0;
            assert!(
                (dabs[n - 2].motion[0]).abs() < 1e-3 && (dabs[n - 2].motion[1] - dy1).abs() < 0.05,
                "taper={taper:?} {label}: expected (0, {dy1}) link, got {:?}",
                dabs[n - 2].motion
            );
            assert!(
                (dabs[n - 1].motion[0]).abs() < 1e-3 && (dabs[n - 1].motion[1] - dy2).abs() < 0.05,
                "taper={taper:?} {label}: expected (0, {dy2}) link, got {:?}",
                dabs[n - 1].motion
            );

            let off_dabs = generate_dabs(&off_brush, pts.clone(), false);
            let off_px = render_stroke(extent, 901, &off_brush, &off_dabs, off_dabs.len());
            let mut prefix_pts = astra_r6_prefix();
            prefix_pts.push(*prefix_pts.last().unwrap());
            let prefix_dabs = generate_dabs(&brush, prefix_pts, false);
            let prefix_px = render_stroke(extent, 901, &brush, &prefix_dabs, prefix_dabs.len());

            let idx = check_y * w + 687;
            assert!(off_px[idx][3] >= 0.999, "taper={taper:?} {label} off control at (687,{check_y}): {}", off_px[idx][3]);
            if label == "down" {
                assert!(prefix_px[idx][3] <= 0.01, "taper={taper:?} {label} prefix hole at (687,{check_y}): {}", prefix_px[idx][3]);
            }

            let old_holes: Vec<usize> = (55..105usize)
                .filter(|&y| if target_y > 80.0 { y < 80 } else { y > 80 })
                .flat_map(|y| (668..690usize).map(move |x| y * w + x))
                .filter(|&k| off_px[k][3] >= 0.99 && prefix_px[k][3] <= 0.01)
                .collect();
            assert!(!old_holes.is_empty(), "{label}: expected non-empty rear holes");

            for pkt in [dabs.len(), 1] {
                let before_last = render_stroke(extent, 901, &brush, &dabs[..n - 1], pkt.min(n - 1));
                let after_last = render_stroke(extent, 901, &brush, &dabs, pkt);
                if label == "down" {
                    assert!(before_last[idx][3] <= 0.01, "taper={taper:?} {label} before 1px link pkt={pkt}: {}", before_last[idx][3]);
                    assert!(after_last[idx][3] <= 0.01, "taper={taper:?} {label} after 1px link repainted (687,{check_y}) pkt={pkt}: {}", after_last[idx][3]);
                }
                let filled = old_holes.iter().filter(|&&k| after_last[k][3] > 0.05).count();
                assert_eq!(filled, 0, "taper={taper:?} {label}: short turn filled {filled}/{} old rear holes (pkt={pkt})", old_holes.len());
                assert!(
                    after_last[out_y * w + 690][3] >= 0.95,
                    "taper={taper:?} {label}: outgoing forward paint at (690,{out_y}) must stay solid: {}",
                    after_last[out_y * w + 690][3]
                );
            }
            if label == "down" {
                let (committed, replayed) = run_live_edit_roundtrip(extent, &brush, &pts, astra_r6_prefix().len());
                assert_eq!(committed, replayed, "taper={taper:?} cut at turn + Edit Last Stroke replay must match");
            }
        }
    }

    let brush = astra_r6_brush(0.6, TaperMode::Off);
    let mut rev_pts = astra_r6_prefix();
    rev_pts.push(StrokePoint { position: Point { x: 678.0, y: 80.0 }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: 554_000 });
    rev_pts.push(*rev_pts.last().unwrap());
    let rev_dabs = generate_dabs(&brush, rev_pts, false);
    let rev_px = render_stroke(extent, 901, &brush, &rev_dabs, rev_dabs.len());
    assert!(rev_px[72 * w + 687][3] >= 0.5, "short reversal over (687,72) must not be pinned to old dry hole: {}", rev_px[72 * w + 687][3]);
    let mut long_rev = astra_r6_prefix();
    for i in 1..=8u32 {
        long_rev.push(StrokePoint { position: Point { x: 690.0 - 12.0 * i as f32, y: 80.0 }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: 434_000 + 160_000 * i });
    }
    long_rev.push(*long_rev.last().unwrap());
    let long_rev_dabs = generate_dabs(&brush, long_rev, false);
    let long_rev_px = render_stroke(extent, 901, &brush, &long_rev_dabs, long_rev_dabs.len());
    assert!(long_rev_px[80 * w + 620][3] >= 0.99, "continued slow reversal must paint opaque freely: {}", long_rev_px[80 * w + 620][3]);

    let mut wide_pts: Vec<StrokePoint> = astra_r6_prefix().into_iter().map(|mut p| { p.pressure = 0.45; p }).collect();
    let mut wide_pre = wide_pts.clone();
    wide_pre.push(*wide_pre.last().unwrap());
    wide_pts.push(StrokePoint { position: Point { x: 690.0, y: 86.0 }, pressure: 1.0, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: 554_000 });
    wide_pts.push(StrokePoint { position: Point { x: 690.0, y: 87.0 }, pressure: 1.0, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: 574_000 });
    wide_pts.push(*wide_pts.last().unwrap());
    let wide_pre_dabs = generate_dabs(&brush, wide_pre, false);
    let wide_full_dabs = generate_dabs(&brush, wide_pts, false);
    let wide_pre_px = render_stroke(extent, 901, &brush, &wide_pre_dabs, wide_pre_dabs.len());
    let wide_full_px = render_stroke(extent, 901, &brush, &wide_full_dabs, wide_full_dabs.len());
    let widened_painted = (57..65usize)
        .filter(|&y| wide_pre_px[y * w + 690][3] <= 0.01 && wide_full_px[y * w + 690][3] >= 0.5)
        .count();
    assert!(widened_painted >= 2, "genuinely widened coverage outside old footprint behind turn must paint freely: {widened_painted}");
}

#[test]
fn ink_breakup_prediction_taper_keeps_packed_corner_and_rear_holes_intact() {
    let extent = [1024, 160];
    let w = extent[0] as usize;
    let idx = 72 * w + 687;
    let brush = astra_r6_brush(0.6, TaperMode::Off);
    let off_brush = astra_r6_brush(0.0, TaperMode::Off);

    let mut prefix_pts = astra_r6_prefix();
    prefix_pts.push(*prefix_pts.last().unwrap());
    let prefix_dabs = generate_dabs(&brush, prefix_pts.clone(), false);
    let off_dabs = generate_dabs(&off_brush, prefix_pts, false);
    let off_px = render_stroke(extent, 901, &off_brush, &off_dabs, off_dabs.len());
    let prefix_px = render_stroke(extent, 901, &brush, &prefix_dabs, prefix_dabs.len());
    assert!(off_px[idx][3] >= 0.999, "amount-zero control at (687,72): {}", off_px[idx][3]);
    assert!(prefix_px[idx][3] <= 0.01, "prefix hole at (687,72): {}", prefix_px[idx][3]);

    let old_holes: Vec<usize> = (55..80usize)
        .flat_map(|y| (668..690usize).map(move |x| y * w + x))
        .filter(|&k| off_px[k][3] >= 0.99 && prefix_px[k][3] <= 0.01)
        .collect();
    assert!(!old_holes.is_empty(), "expected non-empty rear holes");

    let mut real_pts = astra_r6_prefix();
    real_pts.push(StrokePoint { position: Point { x: 690.0, y: 87.0 }, pressure: 0.85, tilt: [0.1, 0.0], twist: 0.0, elapsed_micros: 438_000 });
    real_pts.push(StrokePoint { position: Point { x: 690.0, y: 88.0 }, pressure: 0.85, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: 442_000 });
    real_pts.push(*real_pts.last().unwrap());
    let real_dabs = generate_dabs(&brush, real_pts, false);
    let n = real_dabs.len();
    assert!(n >= 3);
    assert!((real_dabs[n - 2].motion[0]).abs() < 1e-3 && (real_dabs[n - 2].motion[1] - 7.0).abs() < 0.05, "got {:?}", real_dabs[n - 2].motion);
    assert!((real_dabs[n - 1].motion[0]).abs() < 1e-3 && (real_dabs[n - 1].motion[1] - 1.0).abs() < 0.05, "got {:?}", real_dabs[n - 1].motion);

    let mid_scale = 779.0 / 1024.0;
    let mut preview_dabs = real_dabs.clone();
    preview_dabs[n - 2].radii[0] *= mid_scale;
    preview_dabs[n - 2].radii[1] *= mid_scale;
    preview_dabs[n - 1].previous[0] *= mid_scale;
    preview_dabs[n - 1].previous[1] *= mid_scale;
    preview_dabs[n - 1].radii[0] *= 0.75;
    preview_dabs[n - 1].radii[1] *= 0.75;

    for pkt in [real_dabs.len(), 1] {
        let real_px = render_stroke(extent, 901, &brush, &real_dabs, pkt);
        let prev_px = render_stroke(extent, 901, &brush, &preview_dabs, pkt);
        assert!(real_px[idx][3] <= 0.01, "accepted real repainted (687,72) pkt={pkt}: {}", real_px[idx][3]);
        assert!(prev_px[idx][3] <= 0.01, "tapered preview repainted (687,72) pkt={pkt}: {}", prev_px[idx][3]);
        let real_filled = old_holes.iter().filter(|&&k| real_px[k][3] > 0.05).count();
        let prev_filled = old_holes.iter().filter(|&&k| prev_px[k][3] > 0.05).count();
        assert_eq!(real_filled, 0, "accepted real filled {real_filled}/{} old rear holes pkt={pkt}", old_holes.len());
        assert_eq!(prev_filled, 0, "tapered preview filled {prev_filled}/{} old rear holes pkt={pkt}", old_holes.len());
    }
}
