use layer_core::color::{ColorProfile, RgbSpace};
use layer_ui::{ColorFeatureError, ExportProfile, profile_library::ProfilePurpose};
use std::{io::Read, path::Path};
pub mod library;

pub fn preserve_replaced_proof(
    directory: Option<&Path>,
    previous: Option<&layer_core::color::ProofRecipe>,
    next: &layer_core::color::ProofRecipe,
) -> Result<(), ColorFeatureError> {
    let Some(previous) = previous.filter(|p| p.profile != next.profile) else {
        return Ok(());
    };
    let ColorProfile::Icc(bytes) = &previous.profile else {
        return Ok(());
    };
    directory.map_or(Ok(()), |directory| library::store(directory, bytes, &previous.name).map(|_| ()))
}

pub fn describe(profile: ColorProfile) -> Result<ExportProfile, ColorFeatureError> {
    let channels = layer_color::profile_channels(&profile)?;
    let name = layer_color::profile_description_optional(&profile)?.unwrap_or_default();
    Ok(ExportProfile {
        profile,
        channels,
        name,
    })
}

pub fn read_from(reader: impl Read, file_name: &str) -> Result<ExportProfile, ColorFeatureError> {
    let mut bytes = Vec::new();
    reader
        .take(layer_color::MAX_ICC_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > layer_color::MAX_ICC_BYTES {
        return Err(ColorFeatureError::ProfileReadLimit);
    }
    let profile = ColorProfile::Icc(bytes.into());
    let channels = layer_color::profile_channels(&profile)?;
    let fallback: String = file_name.chars().take(128).collect();
    let name = layer_color::profile_description_optional(&profile)?.unwrap_or(fallback);
    Ok(ExportProfile {
        profile,
        channels,
        name,
    })
}

pub fn read(
    path: &Path,
    working: RgbSpace,
    purpose: &ProfilePurpose,
) -> Result<ExportProfile, ColorFeatureError> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let result = read_from(file, &path.file_name().unwrap_or_default().to_string_lossy())?;
    purpose.validate(&result, working)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_core::color::ProfileChannels;
    #[test]
    fn profile_loading_keeps_bytes_and_rejects_corrupt_or_oversized_files() {
        let dir = std::env::temp_dir().join(format!("capy-output-profile-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, profile, channels) in [
            (
                "RGB.icc",
                ColorProfile::Builtin(RgbSpace::AdobeRgb),
                ProfileChannels::Rgb,
            ),
            (
                "Gray.icc",
                layer_color::gray_profile(RgbSpace::ProPhoto).unwrap(),
                ProfileChannels::Gray,
            ),
        ] {
            let bytes = layer_color::profile_bytes(&profile).unwrap();
            let path = dir.join(name);
            std::fs::write(&path, &bytes).unwrap();
            let loaded = read(&path, RgbSpace::DisplayP3, &ProfilePurpose::Output).unwrap();
            assert_eq!(
                loaded.name,
                layer_color::profile_description(&profile).unwrap()
            );
            assert_eq!(loaded.channels, channels);
            assert_eq!(loaded.profile, ColorProfile::Icc(bytes.into()));
        }
        let path = dir.join("invalid.icc");
        std::fs::write(&path, b"not a profile").unwrap();
        assert!(read(&path, RgbSpace::Srgb, &ProfilePurpose::Output).is_err());
        std::fs::File::create(&path)
            .unwrap()
            .set_len(layer_color::MAX_ICC_BYTES as u64 + 1)
            .unwrap();
        assert_eq!(read(&path, RgbSpace::Srgb, &ProfilePurpose::Output).unwrap_err(), ColorFeatureError::ProfileReadLimit);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod source_tests {
    use super::*;
    use layer_core::color::{SampleDepth, source::{SourceChannels, SourceInterpretation}};
    #[test]
    fn source_roles_validate_actual_channels_without_requiring_delivery() {
        let path =
            std::env::temp_dir().join(format!("capy-source-profile-{}.icc", std::process::id()));
        let rgb = ColorProfile::Builtin(RgbSpace::DisplayP3);
        let gray = layer_color::gray_profile(RgbSpace::Srgb).unwrap();
        for (channels, profile, valid) in [
            (SourceChannels::Rgba, &rgb, true),
            (SourceChannels::Rgba, &gray, false),
            (SourceChannels::GrayAlpha, &gray, true),
            (SourceChannels::GrayAlpha, &rgb, false),
            (SourceChannels::Cmyk, &rgb, false),
        ] {
            let bytes = layer_color::profile_bytes(profile).unwrap();
            std::fs::write(&path, &bytes).unwrap();
            let purpose = ProfilePurpose::Source(SourceInterpretation {
                channels,
                depth: SampleDepth::U16,
                profile: rgb.clone(),
                profile_assumed: false,
            });
            let result = read(&path, RgbSpace::ProPhoto, &purpose);
            assert_eq!(result.is_ok(), valid, "{channels:?}: {result:?}");
            if let Ok(loaded) = result {
                assert_eq!(loaded.profile, ColorProfile::Icc(bytes.into()));
            }
        }
        std::fs::remove_file(path).unwrap();
    }
}
