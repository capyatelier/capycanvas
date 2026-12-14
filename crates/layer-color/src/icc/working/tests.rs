use super::*;
use layer_core::color::SampleDepth;

fn interpretation(space: RgbSpace, depth: SampleDepth) -> SourceInterpretation {
    SourceInterpretation {
        channels: SourceChannels::Rgba,
        depth,
        profile: ColorProfile::Builtin(space),
        profile_assumed: false,
    }
}

#[test]
fn integer_matrix_curves_match_the_float_transform_at_every_code() {
    let mut profile = open(&ColorProfile::Builtin(RgbSpace::DisplayP3)).unwrap();
    profile.green_trc = Some(ToneReprCurve::Parametric(vec![1.8]));
    profile.blue_trc = Some(ToneReprCurve::Lut(vec![0, 1800, 12000, 32000, 65535]));
    let bytes = profile.encode().unwrap();
    for depth in [SampleDepth::U8, SampleDepth::U16] {
        for intent in [RenderingIntent::RelativeColorimetric, RenderingIntent::AbsoluteColorimetric] {
            let mut source = interpretation(RgbSpace::Srgb, depth);
            source.profile = ColorProfile::Icc(bytes.clone().into());
            let options = ConversionOptions { intent, ..Default::default() };
            let decoder = WorkingDecoder::new(&source, RgbSpace::ProPhoto, options).unwrap();
            let reference = CompiledTransform::<4, 4>::new(&open(&source.profile).unwrap(),
                &linear_profile(RgbSpace::ProPhoto).unwrap(), options).unwrap();
            let max = depth.maximum();
            let codes: Vec<_> = (0..=max).map(|c| [c, (c * 173 + 19) & max, max - c, c]).collect();
            let input: Vec<_> = codes.iter().map(|p| p.map(|c| c as f32 / max as f32)).collect();
            let encoded: Vec<_> = codes.iter().flatten().flat_map(|c| c.to_le_bytes()[..depth.bytes()].to_vec()).collect();
            let mut expected = vec![[0.; 4]; codes.len()];
            let mut actual = expected.clone();
            reference.transform_pixels(&input, &mut expected);
            decoder.decode_pixels(&encoded, &mut actual).unwrap();
            assert_eq!(actual, expected, "{depth:?} {intent:?}");
        }
    }
}

#[test]
fn wide_gamut_working_conversion_retains_negative_and_above_one_values() {
    let options = ConversionOptions {
        black_point_compensation: false,
        ..Default::default()
    };
    for from in RgbSpace::ALL {
        for to in RgbSpace::ALL {
            for embedded in [false, true] {
                let mut source = interpretation(from, SampleDepth::U16);
                if embedded {
                    source.profile =
                        ColorProfile::Icc(profile_bytes(&source.profile).unwrap().into());
                }
                let decoder = WorkingDecoder::new(&source, to, options).unwrap();
                let values = [
                    [65535u16, 0, 0, 1],
                    [0, 65535, 0, 257],
                    [0, 0, 65535, 65535],
                    [65535; 4],
                ];
                let bytes: Vec<_> = values
                    .iter()
                    .flatten()
                    .flat_map(|v| v.to_le_bytes())
                    .collect();
                let mut output = [[0.; 4]; 4];
                decoder.decode_pixels(&bytes, &mut output).unwrap();
                for (original, actual) in values.into_iter().zip(output) {
                    let input = [original[0], original[1], original[2]]
                        .map(|v| from.decode(f64::from(v) / 65535.));
                    let expected = layer_core::color::rgb::apply(from.linear_transform(to), input);
                    for (a, b) in actual[..3].iter().zip(expected) {
                        // Serialized ICC XYZ tags have s15Fixed16 precision;
                        // builtin analytical primary matrices retain Float64.
                        let tolerance = if embedded { 0.0003 } else { 0.000002 };
                        assert!(
                            (f64::from(*a) - b).abs() <= tolerance,
                            "{from:?}->{to:?}, embedded={embedded}, actual={actual:?}, expected={expected:?}"
                        );
                    }
                    assert_eq!(actual[3], original[3] as f32 / 65535.);
                }
                if from == RgbSpace::DisplayP3 && to == RgbSpace::Srgb {
                    assert!(output[0][0] > 1.2 && output[0][1] < -0.04 && output[0][2] < -0.01);
                }
            }
        }
    }
}

#[test]
fn gray_profiles_alpha_and_source_edge_padding_are_independent() {
    let mut source = interpretation(RgbSpace::Srgb, SampleDepth::U16);
    source.channels = SourceChannels::GrayAlpha;
    source.profile = matrix_profile(
        RgbSpace::Srgb.white(),
        RgbSpace::Srgb.primaries(),
        Some(0.5),
        true,
    )
    .unwrap();
    let decoder = WorkingDecoder::new(&source, RgbSpace::Srgb, Default::default()).unwrap();
    let mut builder = SourceBuilder::new([1, 1], source, 1024 * 1024).unwrap();
    let bytes: Vec<_> = [32768u16, 257]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect();
    builder.push_row(&bytes).unwrap();
    let image = builder.finish().unwrap();
    let mut output = vec![[0.; 4]; (TILE_SIZE * TILE_SIZE) as usize];
    let cache = layer_core::raster::DecodedTileCache::new(0);
    decoder
        .decode_tile_cached(&image, [0, 0], &mut output, &cache)
        .unwrap();
    for value in &output[0][..3] {
        assert!((*value - (32768. / 65535f32).powi(2)).abs() < 0.00003);
    }
    assert_eq!(output[0][3], 257. / 65535.);
    assert!(output[1..].iter().all(|p| *p == [0.; 4]));
    assert!(
        decoder
            .decode_tile_cached(&image, [1, 0], &mut output, &cache)
            .is_err()
    );
    assert!(
        decoder
            .decode_pixels(&bytes[..3], &mut output[..1])
            .is_err()
    );
    let mut changed = image.clone();
    changed.interpretation.profile = ColorProfile::default();
    assert!(
        decoder
            .decode_tile_cached(&changed, [0, 0], &mut output, &cache)
            .is_err()
    );
}

fn raised_black_lookup_profile(lift: f64, colorimetric: bool) -> ColorProfile {
    use moxcms::{LutDataType, LutStore, LutType, LutWarehouse, Matrix3d};
    let colorants = builtin(RgbSpace::Srgb).unwrap().colorant_matrix().v;
    let white = layer_core::color::rgb::apply(colorants, [1.; 3]);
    let clut = (0..8u8)
        .flat_map(|corner| {
            let rgb = [corner >> 2 & 1, corner >> 1 & 1, corner & 1].map(f64::from);
            let xyz = layer_core::color::rgb::apply(colorants, rgb);
            std::array::from_fn::<_, 3, _>(|i| {
                ((lift * white[i] + (1. - lift) * xyz[i]) * 32768.).round() as u16
            })
        })
        .collect();
    let mut profile = builtin(RgbSpace::Srgb).unwrap();
    (profile.red_trc, profile.green_trc, profile.blue_trc) = (None, None, None);
    let table = Some(LutWarehouse::Lut(LutDataType {
        num_input_channels: 3,
        num_output_channels: 3,
        num_clut_grid_points: 2,
        matrix: Matrix3d::IDENTITY,
        num_input_table_entries: 2,
        num_output_table_entries: 2,
        input_table: LutStore::Store16([0, 65535].repeat(3)),
        clut_table: LutStore::Store16(clut),
        output_table: LutStore::Store16([0, 65535].repeat(3)),
        lut_type: LutType::Lut16,
    }));
    if colorimetric {
        profile.lut_a_to_b_colorimetric = table;
    } else {
        profile.lut_a_to_b_perceptual = table;
    }
    let mut bytes = profile.encode().unwrap();
    bytes[8..12].copy_from_slice(&0x0440_0000u32.to_be_bytes());
    ColorProfile::Icc(bytes.into())
}

fn decode_with_and_without_compensation(source: &SourceInterpretation, codes: &[u16]) -> [Vec<[f32; 4]>; 2] {
    let pixels: Vec<u8> = codes.iter().flat_map(|code| code.to_le_bytes()).collect();
    [false, true].map(|black_point_compensation| {
        let options = ConversionOptions { black_point_compensation, ..Default::default() };
        let mut output = vec![[0.; 4]; pixels.len() / source.pixel_bytes()];
        WorkingDecoder::new(source, RgbSpace::Srgb, options)
            .unwrap()
            .decode_pixels(&pixels, &mut output)
            .unwrap();
        output
    })
}

#[test]
fn black_point_compensation_takes_a_v4_lookup_profiles_raised_black_to_zero_and_keeps_white() {
    let lift = 0.05;
    let mut source = interpretation(RgbSpace::Srgb, SampleDepth::U16);
    source.profile = raised_black_lookup_profile(lift, true);
    let codes = [[0, 0, 0, 65535], [65535; 4], [32768, 32768, 32768, 65535]].concat();
    let [raised, compensated] = decode_with_and_without_compensation(&source, &codes);
    let near = |actual: [f32; 4], expected: f32| {
        actual[..3].iter().all(|v| (v - expected).abs() < 0.002)
    };
    assert!(near(raised[0], lift as f32), "{:?}", raised[0]);
    assert!(near(compensated[0], 0.), "{:?}", compensated[0]);
    assert!(near(raised[1], 1.) && near(compensated[1], 1.), "{raised:?} {compensated:?}");
    assert!(near(compensated[2], 32768. / 65535.), "{:?}", compensated[2]);
}

#[test]
fn black_point_compensation_leaves_a_black_it_cannot_detect_or_that_lies_above_l_star_50() {
    let mut perceptual_only = interpretation(RgbSpace::Srgb, SampleDepth::U16);
    perceptual_only.profile = raised_black_lookup_profile(0.05, false);
    let mut light_gray = interpretation(RgbSpace::Srgb, SampleDepth::U16);
    light_gray.channels = SourceChannels::Gray;
    let mut gray = moxcms::ColorProfile::new_gray_with_gamma(1.);
    gray.gray_trc = Some(moxcms::ToneReprCurve::Lut(vec![13107, 65535]));
    light_gray.profile = ColorProfile::Icc(gray.encode().unwrap().into());
    for (source, codes) in [(perceptual_only, vec![0, 0, 0, 65535]), (light_gray, vec![0])] {
        let [plain, compensated] = decode_with_and_without_compensation(&source, &codes);
        assert!(plain[0][0] > 0.04, "{plain:?}");
        assert_eq!(plain, compensated, "{:?}", source.channels);
    }
}
