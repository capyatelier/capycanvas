use super::*;
use layer_core::color::{
    SampleDepth,
    lab::{delta_e_2000, xyz_to_lab},
    rgb::apply,
    source::SourceInterpretation,
};

/// A display label only. Never use it as a profile identity or to skip a CMM
/// conversion. Embedded bytes remain authoritative even for familiar names.
pub fn profile_description(profile: &ColorProfile) -> Result<String, String> {
    Ok(profile_description_optional(profile)?.unwrap_or_else(|| "Embedded ICC profile".into()))
}
pub fn profile_description_optional(profile: &ColorProfile) -> Result<Option<String>, String> {
    if let ColorProfile::Builtin(space) = profile { return Ok(Some(space.name().into())); }
    if is_default_cmyk_profile(profile) { return Ok(Some(DEFAULT_CMYK_PROFILE_NAME.into())); }
    let opened = open(profile)?;
    let Some(label) = label(&opened) else { return Ok(None); };
    let label = label.chars().filter(|c| !c.is_control()).take(256).collect::<String>().trim().to_owned();
    Ok((!label.is_empty()).then_some(label))
}

const GAMUT_TOLERANCE: f64 = 2.;

/// The first space in `RgbSpace::ALL` that holds the profile's gamut: every
/// colour sampled on the surface of its device cube, converted with the
/// `options` the caller decodes with, moves at most ΔE2000 2 when clipped into
/// the space. Matrix and table profiles are measured alike. This chooses a
/// working gamut, NOT an equivalence: source samples still pass through the
/// whole profile.
pub fn suggested_working_space(profile: &ColorProfile, options: ConversionOptions) -> Result<Option<RgbSpace>, String> {
    if let ColorProfile::Builtin(space) = profile {
        return Ok(Some(*space));
    }
    let device = match channels(&open(profile)?)? {
        ProfileChannels::Rgb => SourceChannels::Rgb,
        ProfileChannels::Cmyk => SourceChannels::Cmyk,
        ProfileChannels::Gray => return Ok(None),
    };
    let source = SourceInterpretation { channels: device, depth: SampleDepth::U16, profile: profile.clone(), profile_assumed: false };
    let decoder = WorkingDecoder::new(&source, RgbSpace::ProPhoto, options)?;
    let count = device.count() as u32;
    let steps: u32 = if count == 3 { 17 } else { 9 };
    let codes: Vec<u8> = (0..steps.pow(count))
        .map(|index| (0..count).map(|c| index / steps.pow(c) % steps).collect::<Vec<_>>())
        .filter(|sample| sample.iter().any(|&v| v == 0 || v == steps - 1))
        .flat_map(|sample| sample.into_iter().flat_map(|v| ((v * 65535 / (steps - 1)) as u16).to_le_bytes()))
        .collect();
    let mut linear = vec![[0f32; 4]; codes.len() / (2 * count as usize)];
    decoder.decode_pixels(&codes, &mut linear)?;
    let to_xyz = RgbSpace::ProPhoto.to_xyz();
    let colors: Vec<_> = linear
        .iter()
        .map(|p| {
            let rgb = [p[0], p[1], p[2]].map(f64::from);
            (rgb, xyz_to_lab(apply(to_xyz, rgb)))
        })
        .collect();
    Ok(RgbSpace::ALL.into_iter().find(|space| {
        let (into, back) = (RgbSpace::ProPhoto.linear_transform(*space), space.linear_transform(RgbSpace::ProPhoto));
        colors.iter().all(|&(rgb, lab)| {
            let clipped = apply(back, apply(into, rgb).map(|v| v.clamp(0., 1.)));
            delta_e_2000(lab, xyz_to_lab(apply(to_xyz, clipped))) <= GAMUT_TOLERANCE
        })
    }))
}

fn label(profile: &Profile) -> Option<&str> {
    use moxcms::ProfileText;
    match &profile.description {
        Some(ProfileText::PlainString(s)) => Some(s.as_str()),
        Some(ProfileText::Localizable(strings)) => strings
            .iter()
            .find(|s| s.language == "en")
            .or(strings.first())
            .map(|s| s.value.as_str()),
        Some(ProfileText::Description(s)) => Some(if s.unicode_string.is_empty() {
            s.ascii_string.as_str()
        } else {
            s.unicode_string.as_str()
        }),
        None => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "independent colord ICC fixtures"]
    fn installed_working_profile_suggestions() {
        let directory = std::env::var("LAYER_TEST_WORKING_PROFILES")
            .expect("Set the colord ICC fixture directory");
        for (name, space) in [
            ("sRGB.icc", RgbSpace::Srgb),
            ("AdobeRGB1998.icc", RgbSpace::AdobeRgb),
            ("ProPhotoRGB.icc", RgbSpace::ProPhoto),
        ] {
            let profile = ColorProfile::Icc(
                std::fs::read(std::path::Path::new(&directory).join(name))
                    .unwrap()
                    .into(),
            );
            let suggested = suggested_working_space(&profile, ConversionOptions::default()).unwrap();
            eprintln!(
                "{name}: {} -> {suggested:?}",
                profile_description(&profile).unwrap()
            );
            assert_eq!(suggested, Some(space));
        }
    }
    #[test]
    fn absent_profile_description_is_distinct_from_literal_default_looking_name() {
        let mut profile = builtin(RgbSpace::Srgb).unwrap();
        profile.description = None;
        let unnamed = ColorProfile::Icc(profile.encode().unwrap().into());
        assert_eq!(profile_description_optional(&unnamed).unwrap(), None);
        for name in ["Embedded ICC profile", "埋め込みICCプロファイル", "내 프로파일"] {
            describe(&mut profile, name);
            assert_eq!(label(&profile), Some(name));
            if name.is_ascii() {
                let definition = ColorProfile::Icc(profile.encode().unwrap().into());
                assert_eq!(profile_description_optional(&definition).unwrap().as_deref(), Some(name));
            }
        }
    }
    #[test]
    fn working_suggestions_ignore_names_and_keep_original_profile() {
        for space in RgbSpace::ALL {
            let mut profile = builtin(space).unwrap();
            describe(&mut profile, "Pretend sRGB");
            let definition = ColorProfile::Icc(profile.encode().unwrap().into());
            let before = definition.clone();
            assert_eq!(suggested_working_space(&definition, ConversionOptions::default()).unwrap(), Some(space));
            assert_eq!(profile_description(&definition).unwrap(), "Pretend sRGB");
            assert_eq!(definition, before);
        }
        let profile = linear_profile(RgbSpace::DisplayP3).unwrap();
        assert_eq!(
            suggested_working_space(&ColorProfile::Icc(profile.encode().unwrap().into()), ConversionOptions::default()).unwrap(),
            Some(RgbSpace::DisplayP3)
        );
        let gray = gray_profile(RgbSpace::AdobeRgb).unwrap();
        assert_eq!(suggested_working_space(&gray, ConversionOptions::default()).unwrap(), None);
    }
    #[test]
    fn working_suggestion_is_the_first_space_holding_the_gamut_within_two_delta_e() {
        let [red, green, _] = RgbSpace::DisplayP3.primaries();
        for (blue, expected) in [
            ([0.15, 0.06], RgbSpace::DisplayP3),
            ([0.15, 0.057], RgbSpace::DisplayP3),
            ([0.1484, 0.0469], RgbSpace::ProPhoto),
        ] {
            for gamma in [None, Some(1. / 1.8)] {
                let profile = matrix_profile(RgbSpace::DisplayP3.white(), [red, green, blue], gamma, false).unwrap();
                assert_eq!(suggested_working_space(&profile, ConversionOptions::default()).unwrap(), Some(expected), "{blue:?} {gamma:?}");
            }
        }
        let srgb_primaries_gamma_22 = matrix_profile(RgbSpace::AdobeRgb.white(), RgbSpace::Srgb.primaries(), Some(1. / 2.2), false).unwrap();
        assert_eq!(suggested_working_space(&srgb_primaries_gamma_22, ConversionOptions::default()).unwrap(), Some(RgbSpace::Srgb));
    }
    #[test]
    fn default_cmyk_profile_decodes_with_painter_name_and_refuses_output_or_proof() {
        let profile = default_cmyk_profile();
        assert_eq!(profile_description(&profile).unwrap(), DEFAULT_CMYK_PROFILE_NAME);
        assert_eq!(profile_description_optional(&profile).unwrap().as_deref(), Some(DEFAULT_CMYK_PROFILE_NAME));
        assert_ne!(profile_description(&profile).unwrap(), "uCMY");
        assert_eq!(profile_channels(&profile).unwrap(), ProfileChannels::Cmyk);

        let copied = ColorProfile::Icc(profiles::DEFAULT_CMYK_ICC.to_vec().into());
        assert!(is_default_cmyk_profile(&copied));
        assert_eq!(profile_description(&copied).unwrap(), DEFAULT_CMYK_PROFILE_NAME);

        let source = SourceInterpretation {
            channels: SourceChannels::Cmyk,
            depth: SampleDepth::U8,
            profile: copied.clone(),
            profile_assumed: true,
        };
        let decoder = WorkingDecoder::new(&source, RgbSpace::ProPhoto, ConversionOptions::default()).unwrap();
        let mut out = [[0f32; 4]; 3];
        decoder.decode_pixels(&[0, 0, 0, 0, 255, 0, 0, 0, 0, 0, 0, 255], &mut out).unwrap();
        assert!(out[0][0] > 0.9 && out[0][1] > 0.9 && out[0][2] > 0.9);
        assert!(out[1][2] > out[1][0] && out[1][1] > out[1][0]);
        assert!(out[2][0] < 0.05 && out[2][1] < 0.05 && out[2][2] < 0.05);

        assert!(WorkingEncoder::new(RgbSpace::ProPhoto, &source, layer_core::color::OutputEncoding::default()).is_err());
        let recipe = layer_core::color::ProofRecipe::new(DEFAULT_CMYK_PROFILE_NAME.into(), copied);
        assert!(ProofTransform::new(RgbSpace::ProPhoto, &recipe).is_err());
    }
}
