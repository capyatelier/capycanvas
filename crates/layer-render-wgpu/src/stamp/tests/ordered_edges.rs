use super::*;
use super::ordered_tip::{close, ordered, sample};

fn one(weight: f32, color: [f32; 3]) -> Dab {
    let [r, g, b] = color;
    make_dab([32.5; 2], 16., [r, g, b, 1.], weight, 1.)
}

fn layer(style: DabStyle, backdrop: Dab, paint: Dab) -> [f32; 4] {
    layers(style, backdrop, &[paint])
}

fn layers(mut style: DabStyle, backdrop: Dab, paint: &[Dab]) -> [f32; 4] {
    let extent = [64, 64];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(extent, color);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    style.blend_space = BlendSpace::Linear;
    let base = stamp_style(BrushAccumulation::Flow, 1., BlendSpace::Linear, BrushBlendMode::Normal);
    let paint: Vec<_> = paint.iter().map(|dab| Dab { dilution: style.wet_mix.dilution, ..*dab }).collect();
    for (n, dabs, s) in [(1, &[backdrop][..], base), (2, &paint, style)] {
        let batch = make_batch(target(&doc), n, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, s, extent);
        submit_settled(&mut r, FramePacket {
            dabs, dab_batches: &[batch], ..packet(doc.scene(), extent)
        });
    }
    pixel_at(&canonical_pixels(&mut r), 64, 32, 32)
}

fn same(a: [f32; 4], b: [f32; 4]) {
    for (v, expected) in a.into_iter().zip(b) {
        close(v, expected);
    }
}

fn hard(s: &mut DabStyle, cutoff: f32) {
    s.rendering.alpha_cutoff_mode = layer_core::AlphaCutoffMode::Hard;
    s.rendering.alpha_threshold = cutoff;
}

#[test]
fn equality_and_zero_are_strict_before_style_opacity() {
    let mut s = ordered(BrushAccumulation::Flow);
    s.opacity = 0.25;
    for (cut, a, result) in [(0.5, 0.5, 0.), (0., 0.01, 0.25), (0.5, 0.75, 0.25)] {
        hard(&mut s, cut);
        let pixels = sample(s.clone(), &[one(a, [1.; 3])], None);
        same(pixel_at(&pixels, 64, 32, 32), [result; 4]);
    }
}

#[test]
fn pooling_includes_a_uniform_interior() {
    let mut s = ordered(BrushAccumulation::Flow);
    s.rendering.wet_edge = 1.;
    for a in [0.0625, 0.25, 0.5] {
        let pixels = sample(s.clone(), &[one(a, [1.; 3])], None);
        let x = 4.5 * a;
        same(pixel_at(&pixels, 64, 32, 32), [1. - (x.sin()/x).abs(); 4]);
    }
}

#[test]
fn pool_before_threshold() {
    let mut s = ordered(BrushAccumulation::Flow);
    hard(&mut s, 0.6);
    s.rendering.wet_edge = 1.;
    let pixels = sample(s, &[one(0.5, [1.; 3])], None);
    close(pixel_at(&pixels, 64, 32, 32)[3], 1.);
}

#[test]
fn per_hit_selection_precedes_overlap() {
    let words = vec![u32::from_le_bytes([128; 4]); 1024];
    let mask = layer_core::SelectionPixels::bytes([64, 64], [0, 0, 64, 64], words).unwrap();
    let mut s = ordered(BrushAccumulation::Flow);
    s.selection = Some(Arc::new(Selection::pixels(Arc::new(mask))));
    let d = one(0.5, [1.; 3]);
    let pixels = sample(s, &[d, d], None);
    let a = 64. / 255.;
    close(pixel_at(&pixels, 64, 32, 32)[3], a + (1. - a) * a);
}

#[test]
fn burn_uses_shown_alpha_before_cut() {
    let mut s = ordered(BrushAccumulation::Flow);
    s.rendering.burnt_edge = 1.;
    hard(&mut s, 0.25);
    let p = layer(s, one(1., [1., 0., 0.]), one(0.5, [1.; 3]));
    same(p, [1., 0.5, 0.5, 1.]);
}

#[test]
fn recursive_cut_uses_the_mixed_pigment() {
    let mut b = layer_core::BrushSnapshot {
        curve_evaluator: layer_core::CurveEvaluator::NaturalTable,
        options: Some(Arc::new(layer_core::BrushOptions {
            recursive_mixing: true, spacing_caps_size: true, ..Default::default()
        })),
        ..Default::default()
    };
    b.stabilization.filter = layer_core::InputFilter::Ordered;
    b.rendering.accumulation = BrushAccumulation::Flow;
    b.opacity = 1.;
    let mut s = DabStyle::for_brush(&b, StrokeTool::Brush);
    hard(&mut s, 0.3);
    let p = layer(s, one(0.5, [0., 0., 1.]), one(0.5, [1., 0., 0.]));
    same(p, [2./3., 0., 1./3., 1.]);
}

#[test]
fn behind_is_composed_before_lock() {
    let mut s = ordered(BrushAccumulation::Flow);
    s.alpha_locked = true;
    s.rendering.blend_mode = BrushBlendMode::Behind;
    let p = layer(s, one(0.5, [0., 0., 1.]), one(0.5, [1., 0., 0.]));
    same(p, [1./6., 0., 1./3., 0.5]);
}

#[test]
fn paint_lock_does_not_disable_erase() {
    let mut s = ordered(BrushAccumulation::Flow);
    s.mode = DabMode::Erase;
    s.alpha_locked = true;
    let p = layer(s, one(0.5, [0., 0., 1.]), one(0.5, [1., 0., 0.]));
    same(p, [0., 0., 0.25, 0.25]);
}

#[test]
fn blend_endpoints_and_luminance_weights() {
    use BrushBlendMode::*;
    for (mode, a, b, expected) in [
        (ColorDodge, 0., 1., 0.), (ColorBurn, 1., 0., 1.), (Divide, 0., 0., 0.),
        (Divide, 1., 0., 1.), (Overlay, 0.75, 0.125, 0.5625),
        (HardLight, 0.125, 0.75, 0.5625), (HardMix, 0.5, 0.5, 1.),
        (VividLight, 0., 1., 0.), (SoftLight, 0.125, 1., 0.34375),
    ] {
        let mut s = ordered(BrushAccumulation::Flow);
        s.rendering.blend_mode = mode;
        let p = layer(s, one(1., [a; 3]), one(1., [b; 3]));
        assert!((p[0] - expected).abs() < 0.002, "{mode:?} {p:?}");
    }
    let mut s = ordered(BrushAccumulation::Flow);
    s.rendering.blend_mode = Color;
    same(layer(s, one(1., [1., 0., 0.]), one(1., [0.5; 3])), [0.3, 0.3, 0.3, 1.]);
}

fn direct_style() -> DabStyle {
    let mut style = ordered(BrushAccumulation::Gradual);
    style.recursive_mixing = true;
    style.blend_space = BlendSpace::Linear;
    style.rendering.blend_mode = BrushBlendMode::Normal;
    style.rendering.wet_edge = 1.;
    assert!(style.stamp_direct_feedback(false) && style.stamp_direct_separate());
    style
}

#[test]
fn partial_pool_then_burn() {
    for mode in [BrushBlendMode::Multiply, BrushBlendMode::Screen] {
        for built in [0.0625_f32, 0.375, 0.875] {
            let mut s = direct_style();
            s.rendering.wet_edge = 0.75;
            s.rendering.burnt_edge = 0.625;
            s.burnt_edge_blend = mode;
            let got = layer(s, one(1., [0., 0., 1.]), one(built, [1., 0., 0.]));
            let x = 4.5 * built;
            let a = 0.25 * built + 0.75 * (1. - (x.sin() / x).abs());
            let w = (1. - a) * 0.625;
            let expected = if mode == BrushBlendMode::Multiply {
                [a * (1. - w), 0., 1. - a, 1.]
            } else {
                [a, 0., 1. - a + a * w, 1.]
            };
            eprintln!("{mode:?} {built} expected {expected:?} got {got:?}");
            for (v, want) in got.into_iter().zip(expected) {
                assert!((v - want).abs() < 1.01 / 255.);
            }
        }
    }
}

#[test]
fn fixed_rise_anchors_to_unpooled_shown() {
    let mut s = direct_style();
    let id = AssetId::from("test:direct-rise");
    s.grain = Some(layer_core::BrushGrain {
        texture: Some(id.clone()), depth: 1., scale: 1.,
        placement: layer_core::GrainPlacement::PerStroke,
        mode: layer_core::GrainBlendMode::Screen, ..Default::default()
    });
    let built = 2. / 255.;
    let mut d = one(built, [1.; 3]);
    d.material[0] = 1.;
    let pixels = sample(s, &[d], Some((&id, 256, &vec![255; 65536])));
    let actual = pixel_at(&pixels, 64, 32, 32)[3];
    let rise = built + (built / 0.015686275) * (1. - built);
    let expected = (rise * 255. - 0.45553702 + 0.5).floor();
    eprintln!("center expected byte {expected}, got {}", actual * 255.);
    assert_eq!((actual * 255.).round(), expected);
}

#[test]
fn isolated_fixed_rise_uses_laid_before_pool() {
    let mut s = ordered(BrushAccumulation::Flow);
    s.blend_space = BlendSpace::Linear;
    s.rendering.wet_edge = 1.;
    let id = AssetId::from("test:isolated-rise");
    s.grain = Some(layer_core::BrushGrain {
        texture: Some(id.clone()), depth: 1., scale: 1.,
        placement: layer_core::GrainPlacement::PerStroke,
        mode: layer_core::GrainBlendMode::Screen, ..Default::default()
    });
    let laid = 2. / 255.;
    let mut d = one(laid, [1.; 3]);
    d.material[0] = 1.;
    let pixels = sample(s, &[d], Some((&id, 256, &vec![255; 65536])));
    let actual = pixel_at(&pixels, 64, 32, 32)[3];
    let rise = laid + (laid / 0.015686275) * (1. - laid);
    close(actual, rise);
}

fn recursive_flow(cut: f32) -> DabStyle {
    let mut s = ordered(BrushAccumulation::Flow);
    s.recursive_mixing = true;
    hard(&mut s, cut);
    assert!(!s.stamp_direct_feedback(false));
    s
}

#[test]
fn recursive_cut_also_tests_shown() {
    let s = recursive_flow(0.5);
    let p = layer(s, one(0.75, [0., 0., 1.]), one(0.25, [1., 0., 0.]));
    eprintln!("expected unchanged blue, got {p:?}");
    same(p, [0., 0., 0.75, 0.75]);
}

#[test]
fn recursive_mix_uses_first_before_pooling() {
    let mut s = recursive_flow(0.6);
    s.rendering.wet_edge = 1.;
    let p = layer(s, one(0.5, [0., 0., 1.]), one(0.5, [1., 0., 0.]));
    eprintln!("expected two thirds red, got {p:?}");
    same(p, [2./3., 0., 1./3., 1.]);
}

#[test]
fn recursive_burn_uses_shown_before_cut() {
    let mut s = recursive_flow(0.25);
    s.rendering.burnt_edge = 1.;
    let p = layer(s, one(1., [1., 0., 0.]), one(0.5, [1.; 3]));
    eprintln!("expected .25 green and blue after mixing then burn, got {p:?}");
    same(p, [1., 0.25, 0.25, 1.]);
}

#[test]
fn burn_survives_a_rejected_ordinary_cut() {
    let mut s = ordered(BrushAccumulation::Flow);
    s.rendering.burnt_edge = 1.;
    s.burnt_edge_blend = BrushBlendMode::Multiply;
    hard(&mut s, 0.5);
    let p = layer(s, one(1., [0.5; 3]), one(0.25, [1.; 3]));
    eprintln!("expected burn-only gray .3125, got {p:?}");
    same(p, [0.3125, 0.3125, 0.3125, 1.]);
}

#[test]
fn simple_ordered_keeps_fast_resolve_and_display_shift() {
    let mut view = crate::test_support::view([512, 512]);
    view.document_to_surface = [0.5, 0., 0., 0.5, 0., 0.];
    let doc_color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let mut s = ordered(BrushAccumulation::Flow);
    s.rendering.blend_mode = BrushBlendMode::Normal;
    s.rendering.alpha_threshold = 0.;
    s.rendering.alpha_cutoff_mode = layer_core::AlphaCutoffMode::Smooth;
    s.rendering.wet_edge = 0.;
    s.rendering.burnt_edge = 0.;
    s.diameter = 512.;
    s.grain = None;
    assert!(s.ordered_stamp && !s.stamp_direct_feedback(false));
    let check = |s: &DabStyle| {
        let code = resolve_blend_code(s, doc_color);
        let fast = is_fast_resolve_style(s, false, doc_color, false, Some(true), code);
        let shift = choose_preview_display_shift_for(view, s, s, &[], [1024; 2],
            StorageMode::Scalar, false, 0., false, 0, doc_color, true, 1024);
        (fast, shift)
    };
    let mut control = s.clone();
    control.ordered_stamp = false;
    let mapped = check(&control);
    let ordered = check(&s);
    eprintln!("mapped {mapped:?}, ordered {ordered:?}");
    assert_eq!(mapped, (true, 1));
    assert_eq!(ordered, mapped);
}

fn mixing(dilution: f32) -> DabStyle {
    let mut s = ordered(BrushAccumulation::Flow);
    s.wet_mix = layer_core::BrushWetMix { dilution, ..Default::default() };
    assert!(s.stamp_wet_mix());
    s
}

fn mixing_dab(weight: f32, color: [f32; 3]) -> Dab {
    Dab { contact: [1., 0., 0., 1.], ..one(weight, color) }
}

#[test]
fn a_mixing_brush_pools_the_paint_it_lays() {
    let clear = one(0., [1.; 3]);
    let mut s = mixing(0.4);
    let load = 1. - 0.75 * 0.4;
    close(layer(s.clone(), clear, mixing_dab(0.9, [1.; 3]))[3], 0.9 * load);
    s.rendering.wet_edge = 1.;
    for weight in [0.2, 0.5, 0.9] {
        let x = 4.5 * weight * load;
        let pooled = 1. - (x.sin() / x).abs();
        assert_eq!(pooled > weight * load, weight > 0.4);
        same(layer(s.clone(), clear, mixing_dab(weight, [0.2, 0.4, 0.8])), [0.2 * pooled, 0.4 * pooled, 0.8 * pooled, pooled]);
    }
}

#[test]
fn a_mixing_brush_at_full_dilution_has_no_edge() {
    let edge_shows = |dilution| {
        let mut s = mixing(dilution);
        let (canvas, dab) = (one(1., [0.6, 0.1, 0.3]), mixing_dab(0.5, [0.2, 0.3, 0.7]));
        let plain = layer(s.clone(), canvas, dab);
        (s.rendering.wet_edge, s.rendering.burnt_edge) = (1., 1.);
        plain != layer(s, canvas, dab)
    };
    assert!(edge_shows(0.99) && !edge_shows(1.));
}

#[test]
fn a_pooled_edge_stays_between_the_canvas_and_the_paint() {
    let (canvas, paint) = ([0.6, 0.1, 0.3], [0.2, 0.3, 0.7]);
    let mut s = mixing(0.4);
    let dabs = |count| vec![mixing_dab(0.5, paint); count];
    for count in [1, 2, 8] {
        s.rendering.wet_edge = 0.;
        let laid = layers(s.clone(), one(1., canvas), &dabs(count));
        s.rendering.wet_edge = 1.;
        let pooled = layers(s.clone(), one(1., canvas), &dabs(count));
        for c in 0..3 {
            let share = |p: [f32; 4]| (p[c] - canvas[c]) / (paint[c] - canvas[c]);
            assert!(share(pooled) > share(laid) && share(pooled) < 1.002, "{count} dabs, channel {c}: {laid:?} -> {pooled:?}");
        }
    }
}

#[test]
fn a_mixing_brush_burns_its_edge() {
    let mut s = mixing(0.4);
    s.burnt_edge_blend = BrushBlendMode::Multiply;
    let (canvas, paint) = (one(1., [0.5; 3]), mixing_dab(0.5, [0.8; 3]));
    let plain = layer(s.clone(), canvas, paint)[0];
    s.rendering.burnt_edge = 1.;
    let weight = 1. - 0.5 * (1. - 0.75 * 0.4);
    let burnt = layer(s.clone(), canvas, paint)[0];
    close(burnt, plain * (1. - weight) + plain * 0.5 * weight);
    let trace = layer(s, canvas, mixing_dab(0.0005, [0.8; 3]))[0];
    assert!((0.48..0.5).contains(&trace), "a trace of paint must not burn the canvas: {trace}");
}
