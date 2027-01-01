use super::*;
use layer_core::{BrushCombine, BrushCurve};

fn point(x: f32) -> StrokePoint {
    crate::test_support::point(x, 16., 1., (x * 1000.) as u32)
}
fn adjusted_brush(space: RgbSpace, rgb: [f64; 3], delta: [f32; 3]) -> BrushSnapshot {
    let linear = rgb.map(|v| space.decode(v) as f32);
    BrushSnapshot {
        color_rgba_linear: [linear[0], linear[1], linear[2], 1. / 65535.],
        opacity: 0.37,
        mappings: [
            BrushTarget::Hue,
            BrushTarget::Saturation,
            BrushTarget::Lightness,
        ]
        .into_iter()
        .zip(delta)
        .map(|(target, output_bias)| BrushMapping {
            sensor: BrushSensor::Pressure,
            target,
            combine: BrushCombine::Replace,
            input_min: 0.,
            input_max: 1.,
            output_scale: 0.,
            output_bias,
            curve: BrushCurve::LINEAR, rule: None,
        })
        .collect(),
        ..Default::default()
    }
}
fn emit(generator: &mut DabGenerator, brush: &BrushSnapshot) -> Vec<Dab> {
    generator.reset_for_stroke(StrokeId(91), brush);
    let mut dabs = Vec::new();
    generator.append(point(8.), brush, &mut dabs);
    dabs
}

#[test]
fn document_hsl_dynamics_match_independent_encoded_reference_vectors() {
    // Python colorsys.rgb_to_hls/hls_to_rgb references, independently evaluated
    // in Float64. The coordinate algorithm also matches CSS Color 4 §7 for
    // bounded sRGB; applying it in other encoded document spaces is our policy.
    let fixtures = [
        (
            [0.8, 0.2, 0.1],
            [0.15, 0.1, -0.1],
            [0.6308888888888887, 0.6572222222222222, 0.0427777777777778],
        ),
        (
            [0.01, 0.31, 0.97],
            [-0.4, -0.2, 0.07],
            [0.7057836734693879, 0.9030204081632653, 0.21697959183673476],
        ),
        ([0.5, 0.5, 0.5], [0.7, 0.3, 0.1], [0.6, 0.6, 0.6]),
        (
            [0.1, 0.8, 0.8],
            [0.4, -0.2, 0.3],
            [0.8944444444444444, 0.6055555555555556, 0.7788888888888889],
        ),
        (
            [0.92, 0.01, 0.2],
            [-0.9, 0.15, -0.3],
            [0.33, 0.1290989010989011, 0.0],
        ),
    ];
    for space in RgbSpace::ALL {
        for (input, delta, expected) in fixtures {
            let brush = adjusted_brush(space, input, delta);
            brush.validate().unwrap();
            for mode in 0..2 {
                let mut generator = DabGenerator::new(space);
                let dabs = if mode == 0 {
                    emit(&mut generator, &brush)
                } else {
                    generator.cursor_seed(StrokeId(91), &brush);
                    generator.cursor_contacts(point(8.), &brush)
                };
                assert!(!dabs.is_empty());
                for dab in dabs {
                    for c in 0..3 {
                        let linear = f64::from(dab.color_rgba_linear[c]);
                        assert!(
                            (linear - space.decode(expected[c])).abs() <= 2e-6,
                            "{space:?}, input {input:?}, delta {delta:?}, {c}: {linear}"
                        );
                        let code = (space.encode(linear) * 65535.).round();
                        assert!((code - (expected[c] * 65535.).round()).abs() <= 1.);
                    }
                    assert_eq!(
                        dab.color_rgba_linear[3],
                        brush.color_rgba_linear[3]
                    );
                    assert_eq!(layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush).opacity, brush.opacity);
                }
            }
        }
    }
}

#[test]
fn black_gray_and_white_paint_stays_neutral_when_a_brush_changes_its_color() {
    use layer_core::{AmplitudeLaw, BrushColorDynamics};
    for law in [AmplitudeLaw::Symmetric, AmplitudeLaw::OneSided] {
        for gray in [0., 0.2, 0.75, 1.] {
            let mut brush = adjusted_brush(RgbSpace::Srgb, [gray; 3], [0.3, 0.4, -0.1]);
            brush.shape.amplitude_law = law;
            brush.color_dynamics = BrushColorDynamics {
                stamp_hue_jitter: 0.2, stamp_saturation_jitter: 0.5, stamp_lightness_jitter: 0.3,
                stroke_hue_jitter: 0.1, stroke_saturation_jitter: 0.3, stroke_lightness_jitter: 0.2,
                ..Default::default()
            };
            let mut generator = DabGenerator::new(RgbSpace::Srgb);
            let mut dabs = emit(&mut generator, &brush);
            generator.append(point(300.), &brush, &mut dabs);
            assert!(dabs.len() > 4);
            for [r, g, b, _] in dabs.iter().map(|dab| dab.color_rgba_linear) { assert_eq!((r, g), (g, b), "{law:?} {gray}"); }
        }
    }
}

#[test]
fn document_hue_rotation_preserves_extended_channels_and_dark_chroma() {
    for space in RgbSpace::ALL {
        for input in [
            [-0.2, 1.2, 0.4],
            [-2., -1., -0.5],
            [4., 2., 3.],
            [1e-12, 3e-12, 2e-12],
            [0., 1., 0.],
        ] {
            let brush = adjusted_brush(space, input, [0.5, 0., 0.]);
            let dabs = emit(&mut DabGenerator::new(space), &brush);
            let low = input.into_iter().fold(f64::INFINITY, f64::min);
            let high = input.into_iter().fold(f64::NEG_INFINITY, f64::max);
            let expected = input.map(|v| space.decode(low + high - v));
            for c in 0..3 {
                let actual = f64::from(dabs[0].color_rgba_linear[c]);
                let tolerance = 2e-6 * expected[c].abs().max(1e-20);
                assert!(
                    (actual - expected[c]).abs() <= tolerance,
                    "{space:?}, {input:?}, {c}: {actual} vs {}",
                    expected[c]
                );
            }
        }
    }
}

#[test]
fn color_dynamics_identity_preserves_all_integer16_codes_and_secondary_endpoints() {
    let brush = BrushSnapshot::default();
    let mut generator = DabGenerator::default();
    let point = generator.characterize(point(8.));
    let mut values = generator.evaluate(point, &brush).values;
    values.opacity = 1.;
    for space in RgbSpace::ALL {
        for code in 0..=65535 {
            let v = space.decode(f64::from(code) / 65535.) as f32;
            let color = [
                v,
                1. - v,
                -v,
                [0., 1. / 65535., 0.37, 1.][code as usize % 4],
            ];
            let actual = resolve_color(space, [color, brush.color_dynamics.secondary_color_rgba_linear], &values, values.opacity, &brush, 321, 123);
            assert_eq!(actual.map(f32::to_bits), color.map(f32::to_bits));
        }
        let mut brush = brush.clone();
        brush.color_rgba_linear = [1e20, -1e20, 0.5, 0.37];
        brush.color_dynamics.secondary_color_rgba_linear = [0.4, -0.7, 1.3, 1. / 65535.];
        brush.validate().unwrap();
        values.secondary_color = 1.;
        assert_eq!(
            resolve_color(space, [brush.color_rgba_linear, brush.color_dynamics.secondary_color_rgba_linear], &values, values.opacity, &brush, 321, 123),
            brush.color_dynamics.secondary_color_rgba_linear
        );
        values.secondary_color = 0.5;
        let actual = resolve_color(space, [brush.color_rgba_linear, brush.color_dynamics.secondary_color_rgba_linear], &values, values.opacity, &brush, 321, 123);
        for c in 0..4 {
            let expected = ((f64::from(brush.color_rgba_linear[c])
                + f64::from(brush.color_dynamics.secondary_color_rgba_linear[c]))
                * 0.5) as f32;
            assert_eq!(actual[c], expected);
        }
        values.secondary_color = 0.;
    }
}

#[test]
fn document_color_survives_generator_reset_clone_and_stroke_correction() {
    for space in RgbSpace::ALL {
        let mut brush = adjusted_brush(space, [0.8, 0.15, 0.31], [0.07, 0.11, -0.03]);
        brush.color_dynamics.stamp_hue_jitter = 0.13;
        brush.color_dynamics.stroke_lightness_jitter = 0.09;
        brush.shape.count = 3;
        let mut generator = DabGenerator::new(space);
        let expected = emit(&mut generator, &brush);
        generator.reset();
        assert_eq!(emit(&mut generator, &brush), expected);
        let mut copy = generator.clone();
        let mut a = Vec::new();
        let mut b = Vec::new();
        generator.append(point(24.), &brush, &mut a);
        copy.append(point(24.), &brush, &mut b);
        generator.finish(&brush, &mut a);
        copy.finish(&brush, &mut b);
        assert_eq!(a, b);
        let stroke = Stroke::new(
            StrokeId(91),
            layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
            layer_core::StrokeTool::Brush,
            brush.clone(),
            vec![point(8.), point(24.)],
        )
        .unwrap();
        let mut corrected = Vec::new();
        DabGenerator::generate(&stroke, space, &mut corrected);
        assert_eq!(corrected, expected.into_iter().chain(a).collect::<Vec<_>>());
    }
}

#[test]
fn colored_tip_dabs_isolate_picture_alpha_from_swatches_and_drop_on_eraser_or_mask() {
    use layer_core::{AssetId, BrushTip, BrushTipOrder, PictureColor, StrokeTool};

    let target = layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1));
    let mut base = BrushSnapshot {
        diameter: 20.0,
        spacing: 0.5,
        flow: 1.0,
        stamp_opacity: 0.6,
        color_rgba_linear: [0.2, 0.5, 0.9, 0.0],
        tip: BrushTip::Masks {
            assets: Arc::from([AssetId::from("test:pic"), AssetId::from("test:two"), AssetId::from("test:main")]),
            order: BrushTipOrder::Repeat,
        },
        tip_colors: Arc::from([
            Some(PictureColor::Picture),
            Some(PictureColor::SecondColor),
            Some(PictureColor::Main),
        ]),
        ..Default::default()
    };
    base.color_dynamics.secondary_color_rgba_linear = [0.9, 0.7, 0.1, 0.25];
    base.color_dynamics.stamp_hue_jitter = 0.4;
    base.color_dynamics.stamp_secondary_jitter = 0.8;

    let pts = vec![point(0.0), point(20.0), point(40.0)];
    let stroke = Stroke::new(StrokeId(7), target, StrokeTool::Brush, base.clone(), pts.clone()).unwrap();
    let mut dabs = Vec::new();
    DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
    assert!(dabs.len() >= 3);
    assert_eq!(dabs[0].previous[3], 0.0);
    assert_eq!(dabs[0].color_rgba_linear, [1.0, 1.0, 1.0, 0.6]);
    assert_eq!(dabs[1].previous[3], 1.0);
    assert_eq!(dabs[1].color_rgba_linear[3], 0.0);

    let mut solid_main = base.clone();
    solid_main.color_rgba_linear[3] = 0.5;
    let stroke_two = Stroke::new(StrokeId(8), target, StrokeTool::Brush, solid_main.clone(), pts.clone()).unwrap();
    let mut dabs_two = Vec::new();
    DabGenerator::generate(&stroke_two, RgbSpace::Srgb, &mut dabs_two);
    assert_eq!(dabs_two[0].color_rgba_linear, [1.0, 1.0, 1.0, 0.6]);
    assert!((dabs_two[1].color_rgba_linear[3] - 0.3).abs() < 1e-6);

    let eraser_stroke = Stroke::new(StrokeId(9), target, StrokeTool::Eraser, base.clone(), pts.clone()).unwrap();
    let mut eraser_dabs = Vec::new();
    DabGenerator::generate(&eraser_stroke, RgbSpace::Srgb, &mut eraser_dabs);
    assert_ne!(eraser_dabs[0].color_rgba_linear, [1.0, 1.0, 1.0, 0.6]);

    let mask_brush = base.normalized_for_mask();
    assert!(!mask_brush.active_tip_colors() && mask_brush.tip_colors.is_empty());
}

#[test]
fn colored_strip_dabs_separate_picture_opacity_keep_fallback_rgb_and_drop_on_mixing_rules() {
    use layer_core::{
        AssetId, BrushCombine, BrushGrain, BrushMapping, BrushSensor, BrushTarget, BrushTip,
        GrainBlendMode, GrainPlacement, PictureColor, StrokeTool, TipSecondColor,
    };

    let target = layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1));
    let mut base = BrushSnapshot {
        diameter: 24.0,
        spacing: 0.25,
        flow: 1.0,
        stamp_opacity: 0.6,
        color_rgba_linear: [0.2, 0.5, 0.9, 0.0],
        tip: BrushTip::Mask(AssetId::from("test:bar")),
        grain: Some(BrushGrain {
            depth: 1.0,
            texture: Some(AssetId::from("paper://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")),
            placement: GrainPlacement::FollowsStroke,
            mode: GrainBlendMode::Multiply,
            color: Some(PictureColor::Picture),
            ..Default::default()
        }),
        ..Default::default()
    };
    base.color_dynamics.secondary_color_rgba_linear = [0.9, 0.7, 0.1, 0.25];
    base.color_dynamics.stamp_hue_jitter = 0.2;

    assert_eq!(base.active_ribbon_color(), Some(PictureColor::Picture));
    assert!(base.active_picture_colors());

    let pts = vec![point(0.0), point(20.0), point(40.0)];
    let stroke = Stroke::new(StrokeId(11), target, StrokeTool::Brush, base.clone(), pts.clone()).unwrap();
    let mut dabs = Vec::new();
    DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
    assert!(!dabs.is_empty());
    assert!((dabs[0].color_rgba_linear[3] - 0.6).abs() < 1e-6);
    assert_ne!(&dabs[0].color_rgba_linear[..3], &[1.0, 1.0, 1.0]);

    let mut two_ink = base.clone();
    two_ink.grain.as_mut().unwrap().color = Some(PictureColor::SecondColor);
    let mut dabs_two = Vec::new();
    DabGenerator::generate(
        &Stroke::new(StrokeId(12), target, StrokeTool::Brush, two_ink.clone(), pts.clone()).unwrap(),
        RgbSpace::Srgb,
        &mut dabs_two,
    );
    assert_eq!(dabs_two[0].color_rgba_linear[3], 0.0);
    two_ink.color_rgba_linear[3] = 0.5;
    dabs_two.clear();
    DabGenerator::generate(
        &Stroke::new(StrokeId(13), target, StrokeTool::Brush, two_ink, pts.clone()).unwrap(),
        RgbSpace::Srgb,
        &mut dabs_two,
    );
    assert!((dabs_two[0].color_rgba_linear[3] - 0.3).abs() < 1e-6);

    for mix_target in [BrushTarget::Pull, BrushTarget::Deposit, BrushTarget::Dilution] {
        let mut by_rule = base.clone();
        by_rule.mappings = Arc::from([BrushMapping {
            sensor: BrushSensor::Pressure,
            target: mix_target,
            combine: BrushCombine::Replace,
            input_min: 0.0,
            input_max: 1.0,
            output_scale: 0.5,
            output_bias: 0.1,
            curve: layer_core::BrushCurve::LINEAR,
            rule: None,
        }]);
        assert_eq!(by_rule.active_ribbon_color(), None, "{mix_target:?}");
    }

    let mut zero_second = base.clone();
    zero_second.second_color = Some(TipSecondColor { strength: 0.0, ..Default::default() });
    assert_eq!(zero_second.active_ribbon_color(), None);

    let mut moving = base.clone();
    moving.grain.as_mut().unwrap().placement = GrainPlacement::Moving;
    assert_eq!(moving.active_ribbon_color(), None);

    let mut named_paper = base.clone();
    named_paper.grain.as_mut().unwrap().texture = Some(AssetId::from("paper://handmade_paper"));
    assert_eq!(named_paper.active_ribbon_color(), None);
    let mut doc_paper = base.clone();
    doc_paper.grain.as_mut().unwrap().texture = Some(AssetId::from(layer_core::paper::DOCUMENT_PAPER_ASSET));
    assert_eq!(doc_paper.active_ribbon_color(), None);

    let mut eraser_brush = base.clone();
    eraser_brush.color_rgba_linear[3] = 0.5;
    let mut eraser_dabs = Vec::new();
    DabGenerator::generate(
        &Stroke::new(StrokeId(14), target, StrokeTool::Eraser, eraser_brush.clone(), pts.clone()).unwrap(),
        RgbSpace::Srgb,
        &mut eraser_dabs,
    );
    assert!((eraser_dabs[0].color_rgba_linear[3] - 0.3).abs() < 1e-6);
    let mut live_eraser = eraser_brush;
    let style = crate::canvas::prepare_stroke_style(
        &crate::canvas::RecordingRenderer::default(),
        &mut live_eraser,
        StrokeTool::Eraser,
    );
    assert!(style.active_ribbon_color().is_none());
    assert!(live_eraser.grain.as_ref().unwrap().color.is_none());

    let mask_brush = base.normalized_for_mask();
    assert_eq!(mask_brush.active_ribbon_color(), None);
    assert!(mask_brush.grain.as_ref().is_some_and(|g| g.texture.is_some() && g.color.is_none()));
}

#[test]
fn classic_second_color_mix_interpolates_encoded_rgb_before_the_shifts() {
    let hex = |v: u32| [v >> 16, v >> 8, v].map(|c| f64::from(c & 255) / 255.);
    for space in RgbSpace::ALL {
        for (first, second) in [(0x000000, 0xffffff), (0xffffff, 0x000000), (0x208040, 0xffdf40)] {
            let (first, second) = (hex(first), hex(second));
            let mut brush = adjusted_brush(space, first, [0.; 3]);
            let [r, g, b] = second.map(|v| space.decode(v) as f32);
            brush.color_dynamics.secondary_color_rgba_linear = [r, g, b, 1.];
            for share in [0.025_f32, 0.075, 0.5] {
                let resolved = |brush: &BrushSnapshot, hue: f32| {
                    let values = Registers { secondary_color: share, hue, ..Registers::default() };
                    resolve_color(space, [brush.color_rgba_linear, brush.color_dynamics.secondary_color_rgba_linear], &values, 1., brush, 321, 123)
                };
                brush.color_dynamics.classic_second_color_mix = false;
                let light = resolved(&brush, 0.);
                let expected_light: [f32; 4] = std::array::from_fn(|c| {
                    let [a, b] = [brush.color_rgba_linear[c], brush.color_dynamics.secondary_color_rgba_linear[c]].map(f64::from);
                    (a + (b - a) * f64::from(share)) as f32
                });
                assert_eq!(light.map(f32::to_bits), expected_light.map(f32::to_bits));

                brush.color_dynamics.classic_second_color_mix = true;
                let classic = resolved(&brush, 0.);
                assert_eq!(classic[3], light[3]);
                let mixed: [f64; 3] = std::array::from_fn(|c| first[c] + (second[c] - first[c]) * f64::from(share));
                for c in 0..3 {
                    let actual = space.encode(f64::from(classic[c]));
                    assert!((actual - mixed[c]).abs() < 1. / 255., "{space:?} {share} {c}: {actual} vs {}", mixed[c]);
                }
                let turned = resolved(&brush, 0.25);
                let (h, s, l) = rgb_to_hsl(mixed);
                for (c, expected) in hsl_to_rgb((h + 0.25).rem_euclid(1.), s, l).into_iter().enumerate() {
                    let actual = space.encode(f64::from(turned[c]));
                    assert!((actual - expected).abs() < 1. / 255., "{space:?} {share} {c}: {actual} vs {expected}");
                }
            }
        }
    }
}

#[test]
fn classic_second_color_mix_takes_one_share_from_target_and_both_jitters() {
    let mut brush = adjusted_brush(RgbSpace::Srgb, [0.; 3], [0.; 3]);
    brush.color_dynamics.secondary_color_rgba_linear = [1.; 4];
    brush.color_dynamics.stamp_secondary_jitter = 0.15;
    brush.color_dynamics.stroke_secondary_jitter = 0.2;
    let values = Registers { secondary_color: 0.1, ..Registers::default() };
    for (stamp, stroke) in [(3, 5), (321, 123), (77, 9)] {
        let mut resolved = |classic| {
            brush.color_dynamics.classic_second_color_mix = classic;
            f64::from(resolve_color(RgbSpace::Srgb, [brush.color_rgba_linear, brush.color_dynamics.secondary_color_rgba_linear], &values, 1., &brush, stamp, stroke)[0])
        };
        let share = resolved(false);
        assert!(share > 0.1 && share < 0.45);
        assert!((RgbSpace::Srgb.encode(resolved(true)) - share).abs() < 1e-6);
    }
}
