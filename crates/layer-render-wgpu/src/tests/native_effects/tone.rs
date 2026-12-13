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
