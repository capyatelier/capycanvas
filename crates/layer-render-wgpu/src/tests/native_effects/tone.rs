use super::super::curve_reference::evaluate as curve_reference;
use super::*;
use layer_core::{GradientDefinition, ColorMixSpace};

#[test]
fn native_tagged_effect_and_gradient_colors_match_document_rgb_in_both_depths() {
    use layer_core::{GradientStop, color::RgbColor};
    let color = RgbColor::new(RgbSpace::DisplayP3, [0.9, 0.2, 0.15, 0.37]).unwrap();
    for space in RgbSpace::ALL {
        for depth in [SampleDepth::U8, SampleDepth::U16] {
            let mut r = WgpuRasterizer::new_native_headless(DocumentColor { space, depth }).unwrap();
            for image in [false, true] {
                for alpha in [0., 1. / 65535., 0.37, 1.] {
                    let mut ink = effect(2, "halftone", image);
                    set(&mut ink, "ink", EffectValue::Color(color));
                    // Halftone's opaque ink/paper semantics retain input coverage.
                    let expected = color.linear_in(space).unwrap();
                    close(frame(&mut r, &[ink, source([0.; 3], alpha)]),
                        expected[..3].try_into().unwrap(), alpha, &format!("ink {space:?} {depth:?} {image}"));
                    let mut gradient = effect(3, "gradient_map", image);
                    set(&mut gradient, "gradient", EffectValue::Gradient(GradientDefinition { stops: vec![
                        GradientStop { position: 0., color }, GradientStop { position: 1., color },
                    ], interpolation: ColorMixSpace::Classic }));
                    // Gradient alpha is mapping strength; RGB interpolation occurs
                    // before document decoding, as declared by the table shader.
                    let encoded = color.encoded_in(space).unwrap();
                    let expected = std::array::from_fn(|c| space.decode(f64::from(encoded[c] * color.rgba[3])) as f32);
                    close(frame(&mut r, &[gradient, source([0.; 3], alpha)]), expected, alpha,
                        &format!("gradient {space:?} {depth:?} {image}"));
                }
            }
        }
    }
}

#[test]
fn native_neutral_tone_chains_preserve_extended_rgb_and_low_alpha_exactly() {
    for space in RgbSpace::ALL {
        for depth in [SampleDepth::U8, SampleDepth::U16] {
            let mut r =
                WgpuRasterizer::new_native_headless(DocumentColor { space, depth }).unwrap();
            for image in [false, true] {
                for alpha in [0., 0.00000008, 1. / 65535., 0.37, 1.] {
                    let source = source([-0.125, 0.234567, 1.5], alpha);
                    let expected = frame(&mut r, std::slice::from_ref(&source));
                    let mut layers = vec![source];
                    for i in 0..24 {
                        let mut e = effect(
                            2 + i,
                            [
                                "levels",
                                "curves",
                                "hue_saturation",
                                "color_balance",
                                "brightness_contrast",
                                "vibrance",
                                "gradient_map",
                            ][i as usize % 7],
                            image,
                        );
                        if e.program.id.as_ref() == "gradient_map" {
                            set(&mut e, "amount", EffectValue::Number(0.));
                        }
                        layers.insert(0, e);
                    }
                    assert_eq!(
                        frame(&mut r, &layers),
                        expected,
                        "{space:?} {depth:?} image={image}, alpha={alpha}"
                    );
                }
            }
        }
    }
}

#[test]
fn native_levels_clipping_is_explicit_and_matches_profiled_signed_gamma_reference() {
    for space in RgbSpace::ALL {
        let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
            space,
            depth: SampleDepth::U16,
        })
        .unwrap();
        let encoded: [f64; 3] = [-0.125, 0.41, 1.125];
        let rgb = encoded.map(|v| space.decode(v) as f32);
        for image in [false, true] {
            for gamma in [1., 1.7] {
                for clamp_input in [false, true] {
                    for clamp_output in [false, true] {
                        let mut fx = effect(2, "levels", image);
                        for (key, value) in [
                            ("black", 0.125),
                            ("white", 0.875),
                            ("gamma", gamma),
                            ("output_black", 0.1),
                            ("output_white", 0.9),
                        ] {
                            set(&mut fx, key, EffectValue::Number(value));
                        }
                        set(&mut fx, "clamp_input", EffectValue::Toggle(clamp_input));
                        set(&mut fx, "clamp_output", EffectValue::Toggle(clamp_output));
                        let expected = encoded.map(|v| {
                            let v = if clamp_input || clamp_output { v.clamp(0., 1.) } else { v };
                            let mut x = (v - 0.125) / 0.75;
                            if clamp_input {
                                x = x.clamp(0., 1.);
                            }
                            x = x.signum() * x.abs().powf(1. / f64::from(gamma));
                            x = 0.1 + 0.8 * x;
                            if clamp_output {
                                x = x.clamp(0., 1.);
                            }
                            space.decode(x) as f32
                        });
                        for alpha in [0., 0.00000008, 1. / 65535., 0.37, 1.] {
                            close(
                                frame(&mut r, &[fx.clone(), source(rgb, alpha)]),
                                expected,
                                alpha,
                                &format!(
                                    "levels {space:?}, image={image}, gamma={gamma}, clamps={clamp_input}/{clamp_output}"
                                ),
                            );
                        }
                    }
                }
            }
        }
    }
}

fn table_probe(name: &str, image: bool, component: usize) -> EffectInstance {
    let mut l = effect(1, name, false);
    let p = Arc::make_mut(&mut l.program);
    p.kind = EffectKind::Generator;
    p.entry = "table_probe".into();
    p.wgsl = format!(
        "fn table_probe(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{{
        let code=u32(p.y)*256u+u32(p.x);let x=f32(code)/65535.;
        let v=fx_lut(b,0u,x)[{component}u];return vec4<f32>(v,v,v,1.);}} "
    )
    .into();
    if image {
        p.passes = vec![EffectPass {
            entry: p.entry.clone(),
            sampling: EffectSampling::Neighborhood { radius: 0 },
        }]
        .into();
    }
    l
}
fn samples(r: &mut WgpuRasterizer, layer: &EffectInstance) -> Vec<f32> {
    frame(r, std::slice::from_ref(layer));
    crate::layer_tests::page_bytes(r, crate::test_support::document_texture(r))
        .as_chunks::<16>().0.iter()
        .map(|p| f32::from_le_bytes(p[..4].try_into().unwrap()))
        .collect()
}

#[test]
fn native_analytic_curve_and_gradient_tables_resolve_every_code_and_narrow_knots() {
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::ProPhoto,
        depth: SampleDepth::U16,
    })
    .unwrap();
    for image in [false, true] {
        for points in [
            vec![[0., 0.], [1., 1.]],
            vec![[0., 0.], [0.213, 0.73], [0.617, 0.19], [1., 1.]],
            vec![[0., 0.], [0.40003, 0.1], [0.40007, 0.9], [1., 1.]],
            (0..32)
                .map(|i| [i as f32 / 31., if i % 2 == 0 { 0.1 } else { 0.9 }])
                .collect(),
        ] {
            let mut probe = table_probe("curves", image, 0);
            set(&mut probe, "rgb", EffectValue::Curve(points.clone()));
            for (code, actual) in samples(&mut r, &probe).into_iter().enumerate() {
                let x = code as f32 / 65535.;
                let expected = curve_reference(&points, f64::from(x));
                assert!(
                    (f64::from(actual) - expected).abs() <= 1. / 65535.,
                    "curve {points:?}, image={image}, {code}: {actual} vs {expected}"
                );
                assert!(
                    ((f64::from(actual) * 65535.).round() - (expected * 65535.).round()).abs()
                        <= 1.
                );
            }
        }
        let stops: Vec<_> = [0., 0.40003, 0.40007, 1.]
            .into_iter()
            .enumerate()
            .map(|(i, position)| layer_core::GradientStop {
                position,
                color: layer_core::color::RgbColor::new(layer_core::color::RgbSpace::ProPhoto, [0.1, 0.3, 0.7, 0.9].map(|v| if i % 2 == 0 { v } else { 1. - v })).unwrap(),
            })
            .collect();
        for component in 0..4 {
            let mut probe = table_probe("gradient_map", image, component);
            set(&mut probe, "gradient", EffectValue::Gradient(GradientDefinition { stops: stops.clone(), interpolation: ColorMixSpace::Classic }));
            for (code, actual) in samples(&mut r, &probe).into_iter().enumerate() {
                let x = f64::from(code as f32 / 65535.);
                let i = stops
                    .partition_point(|s| f64::from(s.position) < x)
                    .saturating_sub(1)
                    .min(stops.len() - 2);
                let t = (x - f64::from(stops[i].position))
                    / (f64::from(stops[i + 1].position) - f64::from(stops[i].position));
                let aa = f64::from(stops[i].color.rgba[3]);
                let ab = f64::from(stops[i + 1].color.rgba[3]);
                let alpha = aa * (1. - t) + ab * t;
                let expected = if component == 3 { alpha } else {
                    RgbSpace::ProPhoto.decode((f64::from(stops[i].color.rgba[component]) * aa * (1. - t)
                        + f64::from(stops[i + 1].color.rgba[component]) * ab * t) / alpha)
                };
                assert!(
                    (f64::from(actual) - expected).abs() <= 1. / 65535.,
                    "gradient image={image}, {component}, {code}: {actual} vs {expected}"
                );
                assert!(
                    ((f64::from(actual) * 65535.).round() - (expected * 65535.).round()).abs()
                        <= 1.
                );
            }
        }
    }
}

#[test]
fn native_hue_vibrance_and_balance_preserve_extended_color_with_document_tone_coordinates() {
    for space in RgbSpace::ALL {
        let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
            space,
            depth: SampleDepth::U16,
        })
        .unwrap();
        for image in [false, true] {
            let encoded = [-0.2, 1.2, 0.4];
            let rgb = encoded.map(|v| space.decode(v) as f32);
            let mut hue = effect(2, "hue_saturation", image);
            set(&mut hue, "hue", EffectValue::Number(180.));
            let expected = [1.2, -0.2, 0.6].map(|v| space.decode(v) as f32);
            close(
                frame(&mut r, &[hue, source(rgb, 1. / 65535.)]),
                expected,
                1. / 65535.,
                "extended hue",
            );
            let mut vib = effect(2, "vibrance", image);
            set(&mut vib, "saturation", EffectValue::Number(-100.));
            close(
                frame(&mut r, &[vib, source(rgb, 0.37)]),
                [space.decode(0.5) as f32; 3],
                0.37,
                "extended desaturation",
            );
            let mut balance = effect(2, "color_balance", image);
            for key in ["shadows_red", "midtones_red", "highlights_red"] {
                set(&mut balance, key, EffectValue::Number(20.));
            }
            let expected = color_balance_reference(encoded, [[20., 0., 0.]; 3], true).map(|v| space.decode(v) as f32);
            close(
                frame(&mut r, &[balance, source(rgb, 0.37)]),
                expected,
                0.37,
                "extended color balance",
            );
        }
    }
}

pub(super) fn color_balance_reference(encoded: [f64; 3], tones: [[f64; 3]; 3], preserve: bool) -> [f64; 3] {
    let [shadows, midtones, highlights] = tones;
    let most = |v: [f64; 3]| v.into_iter().fold(f64::NEG_INFINITY, f64::max);
    let least = |v: [f64; 3]| v.into_iter().fold(f64::INFINITY, f64::min);
    let center = if preserve { (most(midtones) + least(midtones)) / 2. } else { 0. };
    std::array::from_fn(|c| {
        let black = (most(shadows) - shadows[c]) / 255.;
        let white = 1. + (least(highlights) - highlights[c]) / 255.;
        let u = (encoded[c] - black) / (white - black);
        u.signum() * u.abs().powf(((center - midtones[c]) / 100.).exp2())
    })
}

#[test]
fn native_profiled_curves_match_integer16_reference_through_fused_and_physical_passes() {
    let points = vec![[0., 0.05], [0.213, 0.31], [0.617, 0.73], [1., 0.95]];
    for space in RgbSpace::ALL {
        let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
            space,
            depth: SampleDepth::U16,
        })
        .unwrap();
        for image in [false, true] {
            let alpha = 1. / 65535.;
            let mut input = source([0.; 3], alpha);
            let p = Arc::make_mut(&mut input.program);
            p.wgsl = format!(
                "fn fixture(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{{
                let code=u32(p.y)*256u+u32(p.x);let x=f32(code)/65535.;
                return vec4<f32>(sdr_decode(vec3<f32>(x),FX_SPACE)*{alpha:?},{alpha:?});}}"
            )
            .into();
            let mut curves = effect(2, "curves", image);
            set(&mut curves, "rgb", EffectValue::Curve(points.clone()));
            frame(&mut r, &[curves, input]);
            let bytes = crate::layer_tests::page_bytes(&r, crate::test_support::document_texture(&r));
            for (code, pixel) in bytes.as_chunks::<16>().0.iter().enumerate() {
                let value = f32::from_le_bytes(pixel[..4].try_into().unwrap());
                let coverage = f32::from_le_bytes(pixel[12..].try_into().unwrap());
                assert_eq!(coverage, alpha);
                let actual = f64::from(value) / f64::from(alpha);
                let expected = curve_reference(&points, f64::from(code as f32 / 65535.));
                assert!(
                    (actual - space.decode(expected)).abs() <= 2e-6,
                    "{space:?} image={image} {code}: {actual} vs {}",
                    space.decode(expected)
                );
                let encoded = space.encode(actual);
                assert!(
                    ((encoded * 65535.).round() - (expected * 65535.).round()).abs() <= 1.,
                    "encoded {space:?} image={image} {code}: {encoded} vs {expected}"
                );
            }
        }
    }
}

#[test]
fn hdr_log_curves_and_exposure_retain_range_across_physical_passes() {
    use std::f64::consts::{E, LN_2, LOG2_E};
    let points=vec![[0.,0.05],[0.25,0.2],[0.75,0.85],[1.,0.95]];
    let floor=f64::from(layer_core::LOG_CURVE_FLOOR_STOPS);
    let span=4.-floor;
    let toe=floor.exp2()*E;
    let reference=|v:f64| {
        let x=if v<=toe {v/(toe*LN_2*span)} else {(v.log2()-floor)/span};
        let y=curve_reference(&points,x);
        if y<=LOG2_E/span {y*toe*LN_2*span} else {(y*span+floor).exp2()}
    };
    for (space, depth) in RgbSpace::ALL.into_iter().flat_map(|space| [SampleDepth::F16, SampleDepth::F32].map(|depth| (space, depth))) {
        let mut r=WgpuRasterizer::new_native_headless(DocumentColor{space,depth}).unwrap();
        for image in [false,true] {
            for alpha in [0.,1./16777216.,0.5,1.] {
                let rgb=[-0.25,4.,if depth == SampleDepth::F32 { f32::from_bits(0x4974_2402) } else { 32768. }];
                let mut curve=effect(2,"curves",image);
                set(&mut curve,"domain",EffectValue::Choice(1));set(&mut curve,"hdr_stops",EffectValue::Number(4.));
                set(&mut curve,"rgb",EffectValue::Curve(points.clone()));
                let mut exposure=effect(3,"exposure",image);set(&mut exposure,"exposure",EffectValue::Number(1.));
                let actual=frame(&mut r,&[exposure,curve,source(rgb,alpha)]);
                assert_eq!(actual[3],alpha);
                for c in 0..3 {let expected=if alpha==0.{0.}else{reference(f64::from(rgb[c]))*2.};
                    let actual=if alpha==0.{actual[c]}else{actual[c]/alpha} as f64;
                    assert!((actual-expected).abs()<=2e-6+expected.abs()*2e-5,"HDR curve {space:?}, physical={image}, alpha={alpha}: {actual} != {expected}");
                }
            }
        }
    }
}

#[test]
fn final_effect_covers_partial_document_tiles_without_overwriting_neighbors() {
    for depth in [SampleDepth::U8,SampleDepth::U16,SampleDepth::F16,SampleDepth::F32] {
        let mut r=WgpuRasterizer::new_native_headless(DocumentColor{space:RgbSpace::Srgb,depth}).unwrap();
        let layers=[effect(2,"exposure",false),source([0.25,2.,-0.125],1.)];
        for extent in [[512,384],[513,385],[385,513]] {
            let document=effect_document(&layers,extent,r.document_color);
            crate::test_support::submit_published(&mut r,FramePacket{ commit_rasters: true,view:ViewState{width_px:extent[0],height_px:extent[1],..test_view()},document_extent:extent,scene:document.scene().with_owner(0,0),selection_overlays:None,inspect_mask:None,dabs:&[],dab_batches:&[],restore_rasters:&[],stamp_publication:None,reset_layers:true,composite_all:true,time_seconds:0.,blend_space:Default::default()});
            let pixels=crate::layer_tests::page_bytes(&r,crate::test_support::document_texture(&r));
            for (i,p) in pixels.as_chunks::<16>().0.iter().enumerate() {
                let actual: [f32;4]=std::array::from_fn(|c| f32::from_le_bytes(p[c*4..c*4+4].try_into().unwrap()));
                assert_eq!(actual,[0.25,2.,-0.125,1.],"{depth:?} {extent:?} {},{}",i%extent[0] as usize,i/extent[0] as usize);
            }
        }
    }
}

#[test]
fn native_gradient_normalized_alpha_keeps_subnormal_coordinate_weights() {
    use layer_core::{GradientStop, color::RgbColor};
    let mut r=WgpuRasterizer::new_native_headless(DocumentColor {space:RgbSpace::Srgb,depth:SampleDepth::F32}).unwrap();
    for alpha in [f32::from_bits(1),f32::MIN_POSITIVE,0.5] {
        let mut layer=table_probe("gradient_map",false,0);
        let p=Arc::make_mut(&mut layer.program);
        p.wgsl="fn table_probe(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{let v=fx_lut(b,0u,.5);return vec4(v.rgb,1.);}".into();
        set(&mut layer,"gradient",EffectValue::Gradient(GradientDefinition {
            stops:vec![
                GradientStop {position:0.,color:RgbColor::from_linear(RgbSpace::Srgb,[1.,0.,0.,alpha]).unwrap()},
                GradientStop {position:1.,color:RgbColor::from_linear(RgbSpace::Srgb,[0.,1.,0.,alpha]).unwrap()},
            ],interpolation:ColorMixSpace::LinearRgb,
        }));
        close(frame(&mut r,&[layer]),[0.5,0.5,0.],1.,&format!("alpha bits {}",alpha.to_bits()));
    }
}

#[test]
fn native_gradient_equal_opaque_stops_keep_unit_coverage() {
    use layer_core::{GradientStop,color::RgbColor};
    let space=RgbSpace::Srgb;
    let mut r=WgpuRasterizer::new_native_headless(DocumentColor {space,depth:SampleDepth::F32}).unwrap();
    let mut layer=table_probe("gradient_map",false,0);
    Arc::make_mut(&mut layer.program).wgsl="fn table_probe(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{let alpha=fx_lut(b,0u,.02).a;return vec4(alpha,alpha,alpha,1.);}".into();
    set(&mut layer,"gradient",EffectValue::Gradient(GradientDefinition {stops:[
        (0.,[1.,0.,0.,1.]),(0.01,[1.,0.,0.,1.]),(0.14,[0.,1.,0.,1.]),(1.,[0.,1.,0.,1.]),
    ].into_iter().map(|(position,color)|GradientStop {position,color:RgbColor::from_linear(space,color).unwrap()}).collect(),interpolation:ColorMixSpace::LinearRgb}));
    let actual=frame(&mut r,&[layer]);
    assert_eq!(actual,[1.;4],"equal opaque gradient coverage: {actual:?}");
}

#[test]
fn native_gradient_rounded_transparent_endpoint_keeps_finite_color() {
    use layer_core::{GradientStop,color::RgbColor};
    let space=RgbSpace::Srgb;
    let a=f32::from_bits(0x3e477da6);let b=f32::from_bits(0x3f4386bc);let x=f32::from_bits(0x3f4386bb);
    assert!(x<b);assert_eq!((x-a)/(b-a),1.);
    let gradient=GradientDefinition {stops:vec![
        GradientStop {position:0.,color:RgbColor::from_linear(space,[1.,0.,0.,1.]).unwrap()},
        GradientStop {position:a,color:RgbColor::from_linear(space,[1.,0.,0.,1.]).unwrap()},
        GradientStop {position:b,color:RgbColor::from_linear(space,[0.,1.,0.,0.]).unwrap()},
        GradientStop {position:1.,color:RgbColor::from_linear(space,[0.,1.,0.,0.]).unwrap()},
    ],interpolation:ColorMixSpace::LinearRgb};
    let expected=gradient.sample(x,space).unwrap().linear_in(space).unwrap();
    let mut layer=table_probe("gradient_map",false,0);
    Arc::make_mut(&mut layer.program).wgsl="fn table_probe(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{let v=fx_lut(b,0u,bitcast<f32>(0x3f4386bbu));return vec4(v.rgb,1.);}".into();
    set(&mut layer,"gradient",EffectValue::Gradient(gradient));
    let mut r=WgpuRasterizer::new_native_headless(DocumentColor {space,depth:SampleDepth::F32}).unwrap();
    let actual=frame(&mut r,&[layer]);
    eprintln!("ROUNDED_GRADIENT actual={actual:?} cpu={expected:?}");
    assert!(actual.iter().all(|v|v.is_finite()),"rounded transparent gradient: {actual:?}");
    close(actual,[expected[0],expected[1],expected[2]],1.,"rounded transparent gradient");
}

#[test]
fn native_gradient_signed_hdr_interpolation_keeps_finite_interior_values() {
    use layer_core::{GradientStop,color::RgbColor};
    let mut r=WgpuRasterizer::new_native_headless(DocumentColor {space:RgbSpace::Srgb,depth:SampleDepth::F32}).unwrap();
    let magnitude=2.8e38f32;
    for (mix,expected) in [(ColorMixSpace::LinearRgb,0.75),(ColorMixSpace::Oklab,0.421875)] {
        let mut layer=table_probe("gradient_map",false,0);
        set(&mut layer,"gradient",EffectValue::Gradient(GradientDefinition {
            stops:[magnitude,-magnitude].into_iter().enumerate().map(|(i,v)|GradientStop {
                position:i as f32,color:RgbColor::from_linear(RgbSpace::Srgb,[v,v,v,1.]).unwrap(),
            }).collect(),interpolation:mix,
        }));
        let mut bits=[0u32;3];
        for shift in [0u32,16] {
            Arc::make_mut(&mut layer.program).wgsl=format!("fn table_probe(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{{let bits=bitcast<vec3<u32>>(fx_lut(b,0u,.125).rgb);return vec4<f32>(vec3<f32>((bits>>vec3<u32>({shift}u))&vec3<u32>(65535u)),1.);}}").into();
            let words=frame(&mut r,&[layer.clone()]);
            assert_eq!(words[3],1.);
            for c in 0..3 {
                assert!(words[c].is_finite()&&(0. ..=65535.).contains(&words[c])&&words[c]==words[c].trunc(),"{mix:?} shift={shift}: {words:?}");
                bits[c]|=(words[c] as u32)<<shift;
            }
        }
        let raw=bits.map(f32::from_bits);
        assert!(raw.iter().all(|v|v.is_finite()),"{mix:?}: {raw:?}");
        let actual=std::array::from_fn(|c|if c==3 {1.}else{(f64::from(raw[c])/2f64.powi(127)) as f32});
        close(actual,[(f64::from(magnitude)/2f64.powi(127)*expected) as f32;3],1.,&format!("signed HDR {mix:?}"));
    }
}

#[test]
fn screentone_shapes_match_gray_ramp_and_alpha_semantics() {
    use layer_core::color::RgbColor;
    let black = RgbColor::new(RgbSpace::Srgb, [0., 0., 0., 1.]).unwrap();
    let white = RgbColor::new(RgbSpace::Srgb, [1., 1., 1., 1.]).unwrap();
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let r = WgpuRasterizer::new_native_headless(color).unwrap();
    let gpu = r.snapshot_gpu();
    let extent = [256, 256];
    let make_screentone = |shape: &str, density: f32, clear_paper: bool| {
        let mut fx = EffectInstance::new(fixture("screentone").program());
        fx.set_choice("shape", shape).unwrap();
        fx.set("size", EffectValue::Number(10.)).unwrap();
        fx.set("angle", EffectValue::Number(45.)).unwrap();
        fx.set("density", EffectValue::Number(density)).unwrap();
        fx.set("ink", EffectValue::Color(black)).unwrap();
        fx.set("paper", EffectValue::Color(white)).unwrap();
        fx.set("clear_paper", EffectValue::Toggle(clear_paper)).unwrap();
        fx
    };
    let solid_doc = |rgb_srgb: [f32; 3], alpha: f32, fx: EffectInstance| {
        let mut doc = empty_document(extent, color);
        let src = crate::test_support::depth_source(extent, SampleDepth::U8, RgbSpace::Srgb, 1 << 22, |_, _| [rgb_srgb[0], rgb_srgb[1], rgb_srgb[2], alpha]);
        let paint = insert_source(&mut doc, "Gray", src);
        let fx_h = insert_effect(&mut doc, fx);
        let root = doc.composition().result;
        doc.artwork.occurrences.get_mut(fx_h).unwrap().attachment = layer_core::Attachment::Effect;
        doc.artwork.stacks.get_mut(root).unwrap().entries = vec![fx_h, paint];
        refresh(&mut doc);
        doc
    };
    let read_all = |doc: &Document| {
        let mut cap = gpu.capture_scene(doc.snapshot(), layer_core::SceneScope::All, Default::default()).unwrap();
        cap.read_region([0, 0, extent[0], extent[1]]).unwrap()
    };

    for shape in ["dots", "lines", "noise"] {
        for gray in [0.10f32, 0.25, 0.50, 0.70, 0.90] {
            let pixels = read_all(&solid_doc([gray; 3], 1.0, make_screentone(shape, 100., false)));
            let mut ink = 0usize;
            for p in &pixels {
                assert!(p[3] > 0.99, "{shape} gray={gray}: opaque pixel expected, got {p:?}");
                if p[0] < 0.01 {
                    ink += 1;
                } else {
                    assert!(p[0] > 0.99, "{shape} gray={gray}: hard ink or paper expected, got {p:?}");
                }
            }
            let actual = ink as f64 / pixels.len() as f64;
            let expected = 1.0 - f64::from(gray);
            assert!((actual - expected).abs() <= 0.02, "{shape} gray={gray}: ink={actual:.4} expected={expected:.4}");
        }
    }

    for (clear_paper, expected_paper) in [(false, 0.30f64), (true, 0.0)] {
        let pixels = read_all(&solid_doc([0.6; 3], 0.5, make_screentone("dots", 100., clear_paper)));
        let (mut ink, mut paper, mut clear) = (0usize, 0usize, 0usize);
        for p in &pixels {
            if p[3] < 0.01 { clear += 1; }
            else if p[0] < 0.01 { ink += 1; }
            else if p[0] > 0.99 { paper += 1; }
            else { panic!("clear_paper={clear_paper}: hard pixel expected, got {p:?}"); }
        }
        let n = pixels.len() as f64;
        assert!((ink as f64 / n - 0.20).abs() <= 0.02, "clear_paper={clear_paper} ink={}", ink as f64 / n);
        assert!((paper as f64 / n - expected_paper).abs() <= 0.02, "clear_paper={clear_paper} paper={}", paper as f64 / n);
        assert!((clear as f64 / n - (1.0 - 0.20 - expected_paper)).abs() <= 0.02, "clear_paper={clear_paper} clear={}", clear as f64 / n);
    }

    let density_pixels = read_all(&solid_doc([0.0; 3], 1.0, make_screentone("dots", 30., false)));
    let ink_share = density_pixels.iter().filter(|p| p[3] > 0.99 && p[0] < 0.01).count() as f64 / density_pixels.len() as f64;
    let clear_share = density_pixels.iter().filter(|p| p[3] < 0.01).count() as f64 / density_pixels.len() as f64;
    assert!((ink_share - 0.30).abs() <= 0.02 && (clear_share - 0.70).abs() <= 0.02, "density 30%: ink={ink_share:.4} clear={clear_share:.4}");

    let mut hidden_doc = solid_doc([0.7; 3], 1.0, make_screentone("dots", 100., false));
    let root = hidden_doc.composition().result;
    let owner = hidden_doc.artwork.stacks.get(root).unwrap().entries[1];
    hidden_doc.artwork.occurrences.get_mut(owner).unwrap().visible = false;
    refresh(&mut hidden_doc);
    assert!(read_all(&hidden_doc).iter().all(|p| p[3] < 0.01));
    hidden_doc.artwork.occurrences.get_mut(owner).unwrap().visible = true;
    refresh(&mut hidden_doc);
    let shown = read_all(&hidden_doc);
    let shown_ink = shown.iter().filter(|p| p[3] > 0.99 && p[0] < 0.01).count() as f64 / shown.len() as f64;
    assert!((shown_ink - 0.30).abs() <= 0.02, "re-shown hidden toned layer ink={shown_ink:.4}");
}

#[test]
fn screentone_lines_up_across_tiles_zoom_and_spatial_move_crop() {
    use layer_core::{
        Editor, authored::{Affine64, EffectSpatialReference}, color::RgbColor,
    };
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let gpu = r.snapshot_gpu();
    let extent = [512, 256];
    let make_doc = |shape: &str, origin: [f64; 2]| {
        let mut doc = empty_document(extent, color);
        let src = crate::test_support::depth_source(extent, SampleDepth::U8, RgbSpace::Srgb, 1 << 24, |_, _| [0.7, 0.7, 0.7, 1.0]);
        let paint = insert_source(&mut doc, "Gray", src);
        let mut fx = EffectInstance::new(fixture("screentone").program());
        fx.set_choice("shape", shape).unwrap();
        fx.set("size", EffectValue::Number(10.)).unwrap();
        fx.set("angle", EffectValue::Number(45.)).unwrap();
        fx.set("density", EffectValue::Number(100.)).unwrap();
        fx.set("ink", EffectValue::Color(RgbColor::new(RgbSpace::Srgb, [0., 0., 0., 1.]).unwrap())).unwrap();
        fx.set("paper", EffectValue::Color(RgbColor::new(RgbSpace::Srgb, [1., 1., 1., 1.]).unwrap())).unwrap();
        fx.set("clear_paper", EffectValue::Toggle(false)).unwrap();
        let fx_h = insert_effect(&mut doc, fx);
        let app_h = doc.scene().effect_handle(fx_h).unwrap();
        doc.artwork.effects.get_mut(app_h).unwrap().spatial = Some(EffectSpatialReference {
            mapping: Affine64([1., 0., 0., 1., origin[0], origin[1]]),
            extent: extent.map(f64::from),
        });
        doc.artwork.occurrences.get_mut(fx_h).unwrap().attachment = layer_core::Attachment::Effect;
        let root = doc.composition().result;
        doc.artwork.stacks.get_mut(root).unwrap().entries = vec![fx_h, paint];
        refresh(&mut doc);
        (doc, paint)
    };

    for shape in ["dots", "lines", "noise"] {
        let (doc, _) = make_doc(shape, [8., -3.]);
        let mut cap = gpu.capture_scene(doc.snapshot(), layer_core::SceneScope::All, Default::default()).unwrap();
        let full = cap.read_region([0, 0, extent[0], extent[1]]).unwrap();
        let seam = cap.read_region([240, 0, 32, 64]).unwrap();
        for y in 0..64usize {
            for x in 0..32usize {
                assert_eq!(seam[y * 32 + x], full[y * 512 + (240 + x)], "{shape} tile seam ({x}, {y})");
            }
        }
    }

    let (doc, paint) = make_doc("dots", [8., -3.]);
    let full_before = gpu.capture_scene(doc.snapshot(), layer_core::SceneScope::All, Default::default()).unwrap()
        .read_region([0, 0, extent[0], extent[1]]).unwrap();

    let mut moved_editor = Editor::new(doc.clone());
    let move_edit = moved_editor.document().move_layers_edit(&[(paint, [17, 11])]).unwrap();
    moved_editor.perform(move_edit).unwrap();
    let moved_px = gpu.capture_scene(moved_editor.document().snapshot(), layer_core::SceneScope::All, Default::default()).unwrap()
        .read_region([32, 32, 64, 64]).unwrap();
    for y in 0..64usize {
        for x in 0..64usize {
            assert_eq!(moved_px[y * 64 + x], full_before[(32 + y) * 512 + (32 + x)], "move keeps dots anchored ({x}, {y})");
        }
    }

    let mut cropped_editor = Editor::new(doc.clone());
    let plan = cropped_editor
        .document()
        .canvas_geometry_plan(
            &layer_core::CanvasGeometry::crop(layer_core::CanvasRect { origin: [23, 17], size: [128, 128] }),
            Default::default(),
        )
        .unwrap();
    cropped_editor.perform(layer_core::Edit::Batch(plan.edits)).unwrap();
    let cropped_px = gpu.capture_scene(cropped_editor.document().snapshot(), layer_core::SceneScope::All, Default::default()).unwrap()
        .read_region([0, 0, 128, 128]).unwrap();
    for y in 0..128usize {
        for x in 0..128usize {
            assert_eq!(cropped_px[y * 128 + x], full_before[(17 + y) * 512 + (23 + x)], "crop keeps dots aligned ({x}, {y})");
        }
    }

    let mut view = crate::tests::test_view();
    view.width_px = 64;
    view.height_px = 32;
    view.document_to_surface = [0.125, 0.0, 0.0, 0.125, 0.0, 0.0];
    let mut pkt = crate::test_support::packet(doc.scene(), extent);
    pkt.view = view;
    pkt.composite_all = false;
    crate::test_support::submit_settled(&mut r, pkt);
    let disp = crate::scene::scale::tests::display_pixels(&r);
    let disp_slice = disp.as_slice();
    let interior: Vec<f32> = (8..24).flat_map(|y| (8..56).map(move |x| disp_slice[y * 64 + x][0])).collect();
    let min_v = interior.iter().copied().fold(f32::INFINITY, f32::min);
    let max_v = interior.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    assert!(max_v - min_v < 0.05 && (min_v - 0.7).abs() < 0.15, "zoomed-out Fit should blend smoothly without moire: min={min_v} max={max_v}");
}

#[test]
fn screentone_zoomed_out_display_matches_downsampled_reference() {
    use layer_core::color::RgbColor;
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let gpu = r.snapshot_gpu();
    let mut presenter = crate::ViewportPresenter::for_surface(
        &r,
        wgpu::TextureFormat::Rgba32Float,
        crate::SdrSurfaceColor::ExtendedLinearSrgb,
    ).unwrap();
    pollster::block_on(presenter.prepare(&r)).unwrap();
    let extent = [512u32, 128u32];
    let ramp = crate::test_support::depth_source(extent, SampleDepth::U8, RgbSpace::Srgb, 1 << 24, |x, _| {
        let g = 0.08 + 0.84 * (x as f32 / (extent[0] - 1) as f32);
        [g, g, g, 1.0]
    });
    for (shape, limit) in [("dots", 0.115), ("lines", 0.105), ("noise", 0.115)] {
        let mut doc = empty_document(extent, color);
        let paint = insert_source(&mut doc, "Ramp", ramp.clone());
        let mut fx = EffectInstance::new(fixture("screentone").program());
        fx.set_choice("shape", shape).unwrap();
        fx.set("size", EffectValue::Number(10.)).unwrap();
        fx.set("angle", EffectValue::Number(45.)).unwrap();
        fx.set("density", EffectValue::Number(100.)).unwrap();
        fx.set("ink", EffectValue::Color(RgbColor::new(RgbSpace::Srgb, [0., 0., 0., 1.]).unwrap())).unwrap();
        fx.set("paper", EffectValue::Color(RgbColor::new(RgbSpace::Srgb, [1., 1., 1., 1.]).unwrap())).unwrap();
        fx.set("clear_paper", EffectValue::Toggle(false)).unwrap();
        let fx_h = insert_effect(&mut doc, fx);
        doc.artwork.occurrences.get_mut(fx_h).unwrap().attachment = layer_core::Attachment::Effect;
        let root = doc.composition().result;
        doc.artwork.stacks.get_mut(root).unwrap().entries = vec![fx_h, paint];
        refresh(&mut doc);

        let full = gpu.capture_scene(doc.snapshot(), layer_core::SceneScope::All, Default::default()).unwrap()
            .read_region([0, 0, extent[0], extent[1]]).unwrap();

        for &ratio in &[2.0f32, 2.3, 4.0] {
            let scale = 1.0 / ratio;
            let dw = (extent[0] as f32 * scale).floor() as u32;
            let dh = (extent[1] as f32 * scale).floor() as u32;
            let mut view = crate::tests::test_view();
            view.width_px = dw;
            view.height_px = dh;
            view.document_to_surface = [scale, 0.0, 0.0, scale, 0.0, 0.0];
            let mut pkt = crate::test_support::packet(doc.scene(), extent);
            pkt.view = view;
            pkt.composite_all = false;
            crate::test_support::submit_settled(&mut r, pkt);
            let (tex, target) = crate::create_target(&r.device, [dw, dh], wgpu::TextureFormat::Rgba32Float, "screentone zoom");
            presenter.present(&r, &target, view, [0.; 4]).unwrap();
            let raw = crate::layer_tests::page_bytes(&r, &tex);
            let disp: Vec<f32> = raw.as_chunks::<16>().0.iter().map(|p| f32::from_le_bytes(p[..4].try_into().unwrap())).collect();
            let mut sq = 0.0f64;
            let mut n = 0usize;
            let pad = if dh <= 16 { 2 } else { 4 };
            for j in pad..dh.saturating_sub(pad) {
                for i in pad..dw.saturating_sub(pad) {
                    let x0 = i as f64 * f64::from(ratio);
                    let x1 = (i + 1) as f64 * f64::from(ratio);
                    let y0 = j as f64 * f64::from(ratio);
                    let y1 = (j + 1) as f64 * f64::from(ratio);
                    let mut acc = 0.0f64;
                    let mut wsum = 0.0f64;
                    for yy in (y0.floor() as u32)..(y1.ceil() as u32).min(extent[1]) {
                        let wy = (f64::from(yy) + 1.0).min(y1) - f64::from(yy).max(y0);
                        for xx in (x0.floor() as u32)..(x1.ceil() as u32).min(extent[0]) {
                            let wx = (f64::from(xx) + 1.0).min(x1) - f64::from(xx).max(x0);
                            acc += f64::from(full[yy as usize * extent[0] as usize + xx as usize][0]) * wx * wy;
                            wsum += wx * wy;
                        }
                    }
                    let expected = acc / wsum;
                    let actual = f64::from(disp[j as usize * dw as usize + i as usize]);
                    sq += (actual - expected) * (actual - expected);
                    n += 1;
                }
            }
            let rms = (sq / n as f64).sqrt();
            assert!(rms <= limit, "{shape} at 1:{ratio}: rms={rms:.4} exceeds {limit}");
        }
    }
}

#[test]
fn screentone_layers_and_folder_stay_bounded_and_dabs_redraw_own_tiles() {
    let extent = [2048u32; 2];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let mut doc = empty_document(extent, color);
    let make_paint = |doc: &mut Document, name: &str, gray: f32| {
        let base = crate::test_support::depth_source(extent, SampleDepth::U8, RgbSpace::Srgb, 1 << 26, |x, y| {
            let v = if x < 1024 && y < 1024 { gray } else { 0.85 };
            [v, v, v, 1.0]
        });
        let src = doc.artwork.paint.insert(PortableId::random(), PaintSource {
            domain: extent,
            base: Some(layer_core::authored::PaintBase::new(base.into())),
            raster: Default::default(),
            operations: Default::default(),
        }).unwrap();
        doc.artwork.occurrences.insert(PortableId::random(), Occurrence::new(OccurrenceContent::Paint(src), name)).unwrap()
    };
    let make_tone = |doc: &mut Document, shape: &str| {
        let mut fx = EffectInstance::new(fixture("screentone").program());
        fx.set_choice("shape", shape).unwrap();
        let app = EffectApplication::new(fx.program, fx.values, extent);
        let eff = doc.artwork.effects.insert(PortableId::random(), app).unwrap();
        let mut occ = Occurrence::new(OccurrenceContent::Effect(eff), "Screentone");
        occ.attachment = layer_core::Attachment::Effect;
        doc.artwork.occurrences.insert(PortableId::random(), occ).unwrap()
    };

    let mut entries = Vec::new();
    let mut first_paint = None;
    for (i, shape) in ["dots", "lines", "noise", "dots", "lines"].into_iter().enumerate() {
        let paint = make_paint(&mut doc, &format!("Tone {i}"), 0.4 + 0.1 * i as f32);
        if first_paint.is_none() { first_paint = Some(paint); }
        let tone = make_tone(&mut doc, shape);
        entries.push(tone);
        entries.push(paint);
    }
    let child = make_paint(&mut doc, "Folder child", 0.65);
    let folder_stack = doc.artwork.stacks.insert(PortableId::random(), layer_core::authored::Stack { entries: vec![child] }).unwrap();
    let folder = doc.artwork.occurrences.insert(PortableId::random(), Occurrence::new(OccurrenceContent::Stack(folder_stack), "Toned folder")).unwrap();
    let folder_tone = make_tone(&mut doc, "dots");
    entries.push(folder_tone);
    entries.push(folder);
    let root = doc.composition().result;
    doc.artwork.stacks.get_mut(root).unwrap().entries = entries;
    refresh(&mut doc);

    assert!(crate::scene::scale::is_bounded(doc.scene()), "five toned layers and a toned folder stay bounded");

    let target = doc.scene().source_target(first_paint.unwrap()).unwrap();
    let dab = crate::tests::test_dab([128., 128.], [0.1, 0.1, 0.1, 0.9], 0.9);
    let batch = crate::test_support::dab_batch(target, crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen), dab.bounds());
    for level in [0, 2] {
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        let scale = 1. / (1 << level) as f32;
        let mut frame = crate::test_support::packet(doc.scene(), extent);
        frame.composite_all = false;
        frame.view.document_to_surface = [scale, 0., 0., scale, 0., 0.];
        crate::test_support::submit_settled(&mut r, frame);
        assert_eq!(r.scene.as_ref().unwrap().image_cache_bytes(), 0, "level {level}: screentone allocates no full-image stages");
        let work = r.metrics.composited_pixels;
        let mut composed = Vec::new();
        crate::test_support::submit_published_observing(
            &mut r,
            FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), ..frame },
            |r| composed.extend(r.metrics.frame_composited_pages.iter().copied()),
        );
        let redrawn = r.metrics.composited_pixels - work;
        assert!(
            redrawn > 0 && redrawn <= u64::from(PAGE_SIZE).pow(2),
            "level {level}: dab on toned layer must redraw only its own tile, got {redrawn}"
        );
        let mut cells: Vec<_> = composed.iter().map(|&(page_level, coord)| (page_level, coord.map(|v| v >> page_level))).collect();
        cells.sort_unstable();
        cells.dedup();
        assert_eq!(cells, vec![(level, [0, 0])], "level {level}: dab must touch only cell [0, 0]");
        assert_eq!(r.scene.as_ref().unwrap().image_cache_bytes(), 0, "level {level}: warm dab allocates no full-image stages");
        let incremental = crate::scene::scale::tests::display_pixels(&r);
        r.scale_display = None;
        crate::test_support::submit_published(&mut r, FramePacket { composite_all: true, ..frame });
        assert_eq!(crate::scene::scale::tests::display_pixels(&r), incremental, "level {level}: incremental dab matches full rebuild");
    }
}
