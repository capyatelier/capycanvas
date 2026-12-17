use super::*;
use super::ordered_tip::{close, ordered, sample};

fn hit(rgb: [f32; 3], w: f32, t: f32) -> Dab {
    let [r, g, b] = rgb;
    make_dab([32.5; 2], 12., [r, g, b, t], w, 1.)
}

fn direct() -> DabStyle {
    let mut b = layer_core::BrushSnapshot {
        curve_evaluator: layer_core::CurveEvaluator::NaturalTable,
        options: Some(Arc::new(layer_core::BrushOptions {
            recursive_mixing: true, spacing_caps_size: true, ..Default::default()
        })),
        ..Default::default()
    };
    b.stabilization.filter = layer_core::InputFilter::Ordered;
    b.rendering.accumulation = BrushAccumulation::Gradual;
    b.rendering.blend_mode = BrushBlendMode::Normal;
    b.opacity = 1.;
    let mut style = DabStyle::for_brush(&b, StrokeTool::Brush);
    style.blend_space = BlendSpace::Linear;
    style
}

fn center(rule: BrushAccumulation, dabs: &[Dab], expected: [f32; 4]) {
    let mut style = ordered(rule);
    style.blend_space = BlendSpace::Linear;
    let pixels = sample(style, dabs, None);
    let actual = pixel_at(&pixels, 64, 32, 32);
    for (a, b) in actual.into_iter().zip(expected) {
        close(a, b);
    }
}

#[test]
fn component_maximum_keeps_both_pigments() {
    let a = hit([1., 0., 0.], 0.75, 1.);
    let b = hit([0., 0., 1.], 0.25, 1.);
    center(BrushAccumulation::Max, &[a, b], [0.75, 0., 0.25, 0.75]);
    center(BrushAccumulation::Max, &[b, a], [0.75, 0., 0.25, 0.75]);
}

#[test]
fn capped_resolves_against_prior_alpha() {
    let a = hit([1., 0., 0.], 0.5, 0.75);
    let b = hit([0., 0., 1.], 0.5, 0.9);
    let c = hit([0., 1., 0.], 1., 0.5);
    center(BrushAccumulation::Capped, &[a, b, c], [0.2175, 0., 0.42, 0.6375]);
}

#[test]
fn isolated_flow_and_gradual_have_different_residuals() {
    let a = hit([1., 0., 0.], 0.5, 1.);
    let b = hit([0., 0., 1.], 0.5, 1.);
    center(BrushAccumulation::Flow, &[a, b], [0.25, 0., 0.5, 0.75]);
    center(BrushAccumulation::Gradual, &[a, b], [0.375, 0., 0.25, 0.625]);
    center(BrushAccumulation::Gradual, &[b, a], [0.25, 0., 0.375, 0.625]);
}

#[test]
fn mapped_uniform_keeps_its_ceiling() {
    let style = stamp_style(BrushAccumulation::Uniform, 1., BlendSpace::Linear, BrushBlendMode::Normal);
    let a = hit([1., 0., 0.], 0.5, 0.75);
    let pixels = sample(style, &[a, a], None);
    close(pixel_at(&pixels, 64, 32, 32)[3], 0.5625);
}

#[test]
fn live_slot_formats_stay_compact() {
    for (mode, bytes) in [
        (StorageMode::Scalar, 8192), (StorageMode::ColorSdr, 32768),
        (StorageMode::ColorHdr16, 32768), (StorageMode::ColorF32, 65536),
        (StorageMode::ReducedSingle, 2048), (StorageMode::ReducedAnchor4, 8192),
    ] {
        assert!(mode.slot_bytes() <= bytes, "{mode:?}");
    }
}

#[test]
fn invalid_or_empty_marks_do_not_affect_neighbors() {
    let valid = hit([1.; 3], 0.4, 1.);
    let mut nan = valid;
    nan.center.x = f32::NAN;
    let mut bad = valid;
    bad.flow = f32::NAN;
    let mut empty = valid;
    empty.flow = 0.;
    center(BrushAccumulation::Flow, &[nan, valid, bad, empty], [0.4; 4]);
}

fn trail() -> Vec<Dab> {
    vec![hit([1.; 3], 1. / 64., 1.); 145]
}

#[test]
fn recursive_gradual_carries_bytes_across_runs() {
    let dabs = trail();
    let pixels = sample(direct(), &dabs, None);
    for (x, y, byte) in [(32, 32, 177), (31, 32, 168), (33, 32, 168), (32, 31, 168), (32, 33, 168)] {
        let actual = pixel_at(&pixels, 64, x, y);
        assert_eq!(actual.map(|v| (v * 255.).round() as u8), [byte; 4]);
    }
}

#[test]
fn feedback_lift_with_prediction_matches_one_packet() {
    let extent = [64, 64];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(extent, color, LayerColorMode::FullColor);
    let mut renderer = WgpuRasterizer::new_native_headless(color).unwrap();
    let dabs = trail();
    let expected = sample(direct(), &dabs, None);
    for (lo, hi) in [(0, 64), (64, 65), (65, 145)] {
        let mut batch = make_batch(target(&doc), 1, DabBatchKind::Persistent, lo == 0,
            hi == dabs.len(), 0, (hi - lo) as u32, direct(), extent);
        batch.first_stroke_dab = lo as u64;
        let batches = [batch];
        let frame = FramePacket {
            dabs: &dabs[lo..hi], dab_batches: &batches, ..packet(doc.scene(), extent)
        };
        if hi == dabs.len() {
            submit_settled(&mut renderer, frame);
        } else {
            submit_ready(&mut renderer, frame).unwrap();
            let mut guess = hit([0., 1., 0.], 1., 1.);
            guess.center.x = 6.5;
            let mut preview = make_batch(target(&doc), 1, DabBatchKind::Preview, false,
                false, 0, 1, direct(), extent);
            preview.first_stroke_dab = hi as u64;
            submit_ready(&mut renderer, FramePacket {
                dabs: &[guess], dab_batches: &[preview], ..packet(doc.scene(), extent)
            }).unwrap();
        }
    }
    let pixels = canonical_pixels(&mut renderer);
    close(pixel_at(&pixels, 64, 6, 32)[3], 0.);
    assert!(crate::test_support::max_error(&pixels, &expected) < 0.00001);
    complete(&renderer);
    renderer.stamp.reclaim_completed();
    assert_eq!(renderer.stamp.active_slots(), 0);
}

#[test]
fn feedback_cancel_restores_a_nonempty_target() {
    let extent = [64, 64];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(extent, color, LayerColorMode::FullColor);
    let mut renderer = WgpuRasterizer::new_native_headless(color).unwrap();
    let id = target(&doc);
    let base = hit([0., 0., 1.], 0.25, 1.);
    let ordinary = ordered(BrushAccumulation::Flow);
    submit_settled(&mut renderer, FramePacket {
        dabs: &[base],
        dab_batches: &[make_batch(id, 1, DabBatchKind::Persistent, true, true, 0, 1, ordinary, extent)],
        ..packet(doc.scene(), extent)
    });
    let before = canonical_pixels(&mut renderer);
    let dabs = trail();
    submit_ready(&mut renderer, FramePacket {
        dabs: &dabs, dab_batches: &[make_batch(id, 2, DabBatchKind::Persistent, true, false,
            0, dabs.len() as u32, direct(), extent)], ..packet(doc.scene(), extent)
    }).unwrap();
    let active = canonical_pixels(&mut renderer);
    assert!(crate::test_support::max_error(&active, &before) > 0.1);
    renderer.cancel_active_stamp(id, StrokeId(2));
    submit_settled(&mut renderer, packet(doc.scene(), extent));
    let after = canonical_pixels(&mut renderer);
    assert_eq!(crate::test_support::max_error(&before, &after), 0.);
}
