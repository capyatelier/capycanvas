//! Application delivery preferences; hosts own storage.
//! Profile bytes are retained once, independent of external profile-library files.
use crate::{ExportProfile, ExportRecipe};
use layer_core::{binary_payload, color::{ColorProfile, DocumentColor, ProfileChannels, ProfileReference}};
use serde::{Deserialize, Serialize};
use crate::ColorFeatureError;

type ProfilePayloads = Vec<std::sync::Arc<[u8]>>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Named {
    name: String,
    recipe: ExportRecipe<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportPresets<P = ColorProfile> {
    profiles: Vec<ExportProfile<P>>,
    destinations: [Option<ExportRecipe<usize>>; 4],
    #[serde(deserialize_with = "crate::lenient::vec")]
    named: Vec<Named>,
}
impl ExportPresets {
    pub const MAX_NAMES: usize = 64;
    pub const MAX_PROFILE_BYTES: usize = 16 * 1024 * 1024;
    pub const MAX_FILE_BYTES: usize = 64 * 1024 * 1024;
    pub fn replace_encoded<'a>(current: &[u8], expected: &[u8], next: &'a [u8]) -> Result<&'a [u8],ColorFeatureError> {
        if Self::restore(current) != Self::restore(expected) { return Err(ColorFeatureError::PresetChanged); }
        Self::decode(next)?;
        Ok(next)
    }
    pub const DESTINATIONS: [&'static str; 4] = [
        "Web / Share",
        "Wide-color image",
        "Further editing",
        "Custom",
    ];

    pub fn validate_profiles(&self,color:DocumentColor)->Result<(),ColorFeatureError> {
        let mut checked=Vec::new();
        for index in 0..4+self.names().count() {
            let recipe=self.recipe(index,color)?;
            if checked.contains(&recipe.profile) {continue;}
            if layer_color::profile_channels(&recipe.profile.profile)?!=recipe.profile.channels {
                return Err(ColorFeatureError::ProfileChannels);
            }
            crate::profile_library::ProfilePurpose::Output.validate(&recipe.profile,color.space)?;
            checked.push(recipe.profile);
        }
        Ok(())
    }
    pub fn localized_names(&self, color: DocumentColor, localizer: &crate::Localizer) -> Vec<String> {
        use crate::MessageId as M;
        let editing = if color.depth.is_float() {M::COLOR_FEATURES_EXPORT_FURTHER_EDITING_SDR} else {M::COLOR_FEATURES_EXPORT_FURTHER_EDITING};
        [M::COLOR_FEATURES_EXPORT_WEB_SHARE, M::COLOR_FEATURES_EXPORT_WIDE_COLOR, editing, M::COLOR_FEATURES_EXPORT_CUSTOM]
            .into_iter().map(|id| localizer.text(id).to_string()).chain(self.names().map(str::to_owned)).collect()
    }
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.named.iter().map(|v| v.name.as_str())
    }
    fn resolve(&self, recipe: &ExportRecipe<usize>) -> Result<ExportRecipe, ColorFeatureError> {
        let profile = self
            .profiles
            .get(recipe.profile)
            .ok_or(ColorFeatureError::PresetProfileMissing)?;
        let recipe = recipe.clone().with_profile(profile.clone());
        recipe.validate()?;
        Ok(recipe)
    }
    pub fn recipe(&self, index: usize, document: DocumentColor) -> Result<ExportRecipe, ColorFeatureError> {
        Ok(self.stored_recipe(index, document)?.for_color(document))
    }
    fn stored_recipe(&self, index: usize, document: DocumentColor) -> Result<ExportRecipe, ColorFeatureError> {
        if index < 4 {
            if let Some(recipe) = &self.destinations[index] {
                return self.resolve(recipe);
            }
            return Ok(match index {
                1 => ExportRecipe::wide_color(),
                2 => ExportRecipe::further_editing(document),
                _ => ExportRecipe::web_share(),
            });
        }
        self.resolve(
            &self
                .named
                .get(index - 4)
                .ok_or(ColorFeatureError::PresetSelectSaved)?
                .recipe,
        )
    }
    fn intern(&mut self, recipe: ExportRecipe) -> ExportRecipe<usize> {
        let index = self
            .profiles
            .iter()
            .position(|p| {
                p.profile == recipe.profile.profile && p.channels == recipe.profile.channels
            })
            .unwrap_or_else(|| {
                self.profiles.push(recipe.profile.clone());
                self.profiles.len() - 1
            });
        recipe.with_profile(index)
    }
    fn compact(&mut self) {
        let profiles = std::mem::take(&mut self.profiles);
        for recipe in self
            .destinations
            .iter_mut()
            .flatten()
            .chain(self.named.iter_mut().map(|v| &mut v.recipe))
        {
            let profile = &profiles[recipe.profile];
            recipe.profile = self
                .profiles
                .iter()
                .position(|p| p == profile)
                .unwrap_or_else(|| {
                    self.profiles.push(profile.clone());
                    self.profiles.len() - 1
                });
        }
    }
    fn change(&mut self, f: impl FnOnce(&mut Self) -> Result<(), ColorFeatureError>) -> Result<(), ColorFeatureError> {
        self.validate()?;
        let mut next = self.clone();
        f(&mut next)?;
        next.compact();
        next.validate()?;
        *self = next;
        Ok(())
    }
    /// Remember only after a successful delivery. Named presets require an
    /// explicit update; temporary edits to one belong to the Custom destination.
    pub fn remember(&mut self, destination: usize, recipe: ExportRecipe) -> Result<(), ColorFeatureError> {
        if destination >= 4 {
            return Err(ColorFeatureError::PresetChooseDestination);
        }
        recipe.validate()?;
        self.change(|next| {
            let recipe = next.intern(recipe);
            next.destinations[destination] = Some(recipe);
            Ok(())
        })
    }
    pub fn save(&mut self, name: &str, recipe: ExportRecipe) -> Result<usize, ColorFeatureError> {
        let name = name.trim();
        Self::validate_name(name)?;
        if self.named.len() >= Self::MAX_NAMES {
            return Err(ColorFeatureError::PresetLimit);
        }
        if Self::DESTINATIONS
            .iter()
            .copied()
            .chain(self.names())
            .any(|v| v.to_lowercase() == name.to_lowercase())
        {
            return Err(ColorFeatureError::PresetNameUsed);
        }
        recipe.validate()?;
        self.change(|next| {
            let recipe = next.intern(recipe);
            next.named.push(Named {
                name: name.into(),
                recipe,
            });
            Ok(())
        })?;
        Ok(self.named.len() + 3)
    }
    pub fn update(&mut self, index: usize, recipe: ExportRecipe) -> Result<(), ColorFeatureError> {
        let index = index
            .checked_sub(4)
            .filter(|i| *i < self.named.len())
            .ok_or(ColorFeatureError::PresetSelectSaved)?;
        recipe.validate()?;
        self.change(|next| {
            let recipe = next.intern(recipe);
            next.named[index].recipe = recipe;
            Ok(())
        })
    }
    pub fn remove(&mut self, index: usize) -> Result<(), ColorFeatureError> {
        let index = index
            .checked_sub(4)
            .filter(|i| *i < self.named.len())
            .ok_or(ColorFeatureError::PresetSelectSaved)?;
        self.change(|next| {
            next.named.remove(index);
            Ok(())
        })
    }
    pub fn reset_destination(&mut self, index: usize) -> Result<(), ColorFeatureError> {
        if index >= 4 {
            return Err(ColorFeatureError::PresetChooseDestination);
        }
        self.change(|next| {
            next.destinations[index] = None;
            Ok(())
        })
    }
    pub fn validate_name(name: &str) -> Result<(), ColorFeatureError> {
        if name.trim() != name
            || name.is_empty()
            || name.chars().count() > 80
            || name.chars().any(char::is_control)
        {
            return Err(ColorFeatureError::PresetNameInvalid);
        }
        Ok(())
    }
    pub fn validate(&self) -> Result<(), ColorFeatureError> {
        if self.named.len() > Self::MAX_NAMES || self.profiles.len() > Self::MAX_NAMES + 4 {
            return Err(ColorFeatureError::PresetEntryLimit);
        }
        let mut bytes = 0usize;
        for profile in &self.profiles {
            if profile.name.len() > 1024 {
                return Err(ColorFeatureError::PresetProfileNameLimit);
            }
            match &profile.profile {
                ColorProfile::Builtin(_) if profile.channels != ProfileChannels::Rgb => {
                    return Err(ColorFeatureError::PresetBuiltinChannels);
                }
                ColorProfile::Icc(data) => {
                    if data.is_empty() {
                        return Err(ColorFeatureError::PresetEmptyProfile);
                    }
                    bytes = bytes.saturating_add(data.len());
                }
                _ => (),
            }
        }
        if bytes > Self::MAX_PROFILE_BYTES {
            return Err(ColorFeatureError::PresetProfileBytesLimit);
        }
        let mut names: Vec<String> = Self::DESTINATIONS
            .iter()
            .map(|s| s.to_lowercase())
            .collect();
        for named in &self.named {
            Self::validate_name(&named.name)?;
            let name = named.name.to_lowercase();
            if names.contains(&name) {
                return Err(ColorFeatureError::PresetDuplicateName);
            }
            names.push(name);
        }
        for recipe in self
            .destinations
            .iter()
            .flatten()
            .chain(self.named.iter().map(|v| &v.recipe))
        {
            self.resolve(recipe)?;
        }
        Ok(())
    }
    pub fn encode(&self) -> Result<Vec<u8>, ColorFeatureError> {
        self.validate()?;
        let mut payloads = Vec::new();
        let metadata = ExportPresets {
            profiles: self.profiles.iter().map(|p| p.clone().with_profile(
                ProfileReference::detach(&p.profile, &mut payloads))).collect(),
            destinations: self.destinations.clone(), named: self.named.clone(),
        };
        binary_payload::encode(b"CAPYPRESETS\x01", &metadata, &payloads, Self::MAX_FILE_BYTES).map_err(ColorFeatureError::from)
    }
    /// Restore readable metadata fields within a validated binary envelope.
    pub fn restore(bytes: &[u8]) -> Self {
        let Ok((value, payloads)) = Self::decode_envelope::<serde_json::Value>(bytes) else { return Self::default() };
        let defaults = ExportPresets {
            profiles: serde_json::from_value(value["profiles"].clone()).unwrap_or_default(),
            destinations: Default::default(), named: Vec::new(),
        };
        let metadata = crate::saved_state::restore_fields(value, || defaults,
            |metadata| Self::decode_metadata(metadata.clone(), &payloads).is_ok());
        Self::decode_metadata(metadata, &payloads).unwrap_or_default()
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, ColorFeatureError> {
        let (metadata, payloads) = Self::decode_envelope(bytes)?;
        Self::decode_metadata(metadata, &payloads)
    }
    fn decode_envelope<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<(T, ProfilePayloads), ColorFeatureError> {
        if bytes.len() > Self::MAX_FILE_BYTES {
            return Err(ColorFeatureError::PresetFileLimit);
        }
        let (metadata, blocks) =
            binary_payload::decode(b"CAPYPRESETS\x01", bytes, Self::MAX_FILE_BYTES)?;
        if blocks.len() > Self::MAX_NAMES + 4
            || blocks.iter().map(|b| b.len()).sum::<usize>() > Self::MAX_PROFILE_BYTES {
            return Err(ColorFeatureError::PresetProfileBytesLimit);
        }
        Ok((metadata, blocks.into_iter().map(Into::into).collect()))
    }
    fn decode_metadata(metadata: ExportPresets<ProfileReference>, payloads: &[std::sync::Arc<[u8]>]) -> Result<Self, ColorFeatureError> {
        let mut used = std::collections::BTreeSet::new();
        let profiles = metadata.profiles.into_iter().map(|p| {
            if let ProfileReference::Embedded(id) = &p.profile { used.insert(*id); }
            let profile = p.profile.resolve(payloads)?;
            Ok(p.with_profile(profile))
        }).collect::<Result<_, String>>()?;
        if used.len() != payloads.len() { return Err(ColorFeatureError::PresetUnusedProfile); }
        let value = Self { profiles, destinations: metadata.destinations, named: metadata.named };
        value.validate()?;
        Ok(value)
    }
}

#[cfg(test)]
mod localized_name_tests {
    use super::*;
    #[test]
    fn builtin_presentation_preserves_default_looking_literal_preset_names() {
        let mut presets = ExportPresets::default();
        for name in ["Further editing (SDR)", "カスタム", "自分の色", "내 프리셋"] { presets.save(name, ExportRecipe::web_share()).unwrap(); }
        let saved = presets.encode().unwrap();
        for language in [crate::UiLanguage::English, crate::UiLanguage::Japanese, crate::UiLanguage::Korean] {
            let context = crate::Localizer::shared(language);
            let color = DocumentColor {depth: layer_core::color::SampleDepth::F32, ..DocumentColor::default()};
            let names = presets.localized_names(color, &context);
            let mut copied: Vec<_> = ExportPresets::DESTINATIONS.iter().map(|name| (*name).to_string()).chain(presets.names().map(str::to_string)).collect();
            ExportPresetView::localize_names_in(&mut copied,color,&context);
            assert_eq!(copied,names);
            assert_eq!(&names[4..], &["Further editing (SDR)", "カスタム", "自分の色", "내 프리셋"]);
            assert_eq!(presets.encode().unwrap(), saved);
            assert_eq!(ExportPresets::restore(&saved).localized_names(color, &context), names);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_core::color::{SampleDepth, RgbSpace};
    #[test]
    fn export_dialog_preset_profiles_validate_embedded_bytes_and_channel_metadata() {
        let mut library=ExportPresets::default();
        let mut recipe=ExportRecipe::web_share();
        recipe.profile.profile=ColorProfile::Icc(layer_color::profile_bytes(&recipe.profile.profile).unwrap().into());
        library.save("Delivery",recipe).unwrap();
        library.validate_profiles(DocumentColor::default()).unwrap();
        let mut corrupt=library.clone();corrupt.profiles[0].profile=ColorProfile::Icc(vec![0;128].into());
        assert!(corrupt.validate_profiles(DocumentColor::default()).is_err());
        library.profiles[0].channels=ProfileChannels::Gray;
        assert!(library.validate_profiles(DocumentColor::default()).is_err());
    }
    #[test]
    fn saved_documents_tolerate_missing_and_unknown_fields() {
        let input=include_bytes!("../../layer-workspace/tests/compat/1.0.15/export-presets");
        let baseline=ExportPresets::restore(input);
        let (value,blocks):(serde_json::Value,_)=binary_payload::decode(b"CAPYPRESETS\x01",input,ExportPresets::MAX_FILE_BYTES).unwrap();
        let restore=|value:&serde_json::Value|ExportPresets::restore(&binary_payload::encode(b"CAPYPRESETS\x01",value,&blocks,ExportPresets::MAX_FILE_BYTES).unwrap());
        let mut unknown=value.clone();
        unknown["future"]=true.into();unknown["named"][0]["future"]=true.into();unknown["named"][0]["recipe"]["future"]=true.into();
        unknown["profiles"][0]["future"]=true.into();
        assert_eq!(restore(&unknown),baseline);
        for field in ["profiles","destinations","named"] {
            let mut missing=value.clone();missing.as_object_mut().unwrap().remove(field);
            let restored=restore(&missing);restored.validate().unwrap();
            match field {
                "profiles"=>assert_eq!(restored,ExportPresets::default()),
                "destinations"=>assert_eq!(restored.named,baseline.named),
                _=>assert_eq!(restored.destinations,baseline.destinations),
            }
        }
    }
    #[test]
    fn unreadable_preset_metadata_keeps_independent_fields_and_profile_references() {
        let mut saved = ExportPresets::default();
        saved.save("Delivery",ExportRecipe::wide_color()).unwrap();
        saved.remember(0,ExportRecipe::web_share()).unwrap();
        let bytes = saved.encode().unwrap();
        let (value,blocks): (serde_json::Value,_) = binary_payload::decode(b"CAPYPRESETS\x01",&bytes,ExportPresets::MAX_FILE_BYTES).unwrap();
        for field in ["profiles","destinations","named"] {
            let mut damaged = value.clone();
            damaged[field] = true.into();
            damaged["future_option"] = true.into();
            let restored = ExportPresets::restore(&binary_payload::encode(b"CAPYPRESETS\x01",&damaged,&blocks,ExportPresets::MAX_FILE_BYTES).unwrap());
            restored.validate().unwrap();
            match field {
                "profiles" => assert_eq!(restored,ExportPresets::default()),
                "destinations" => { assert_eq!(restored.named,saved.named); assert_eq!(restored.destinations,[None,None,None,None]); },
                _ => { assert_eq!(restored.destinations,saved.destinations); assert!(restored.named.is_empty()); },
            }
        }
        let mut entry = value.clone();
        entry["named"].as_array_mut().unwrap().push("future".into());
        assert_eq!(ExportPresets::restore(&binary_payload::encode(b"CAPYPRESETS\x01",&entry,&blocks,ExportPresets::MAX_FILE_BYTES).unwrap()),saved);
    }
    #[test]
    fn binary_profiles_are_compact_and_lossless() {
        let mut library = ExportPresets::default();
        let mut recipe = ExportRecipe::web_share();
        recipe.profile.profile = ColorProfile::Icc((0..2 * 1024 * 1024).map(|n| n as u8).collect::<Vec<_>>().into());
        library.save("Embedded", recipe.clone()).unwrap();
        library.remember(3, recipe).unwrap();
        let bytes = library.encode().unwrap();
        assert_eq!(ExportPresets::decode(&bytes).unwrap(), library);
        assert!(bytes.len() < 2 * 1024 * 1024 + 4096);
        for end in [0, 12, 40, bytes.len() - 1] {
            assert!(ExportPresets::decode(&bytes[..end]).is_err());
        }
        let mut corrupt = bytes; corrupt[100] ^= 1;
        assert!(ExportPresets::decode(&corrupt).is_err());
        for stale in [&corrupt[..], b"{\"destinations\":[]}", b""] {
            assert_eq!(ExportPresets::restore(stale), ExportPresets::default());
        }
    }
    #[test]
    fn named_and_remembered_recipes_retain_profiles_independently_and_retire_unused_bytes() {
        let mut library = ExportPresets::default();
        let document = DocumentColor {
            space: RgbSpace::ProPhoto,
            depth: SampleDepth::U16,
        };
        let mut recipe = ExportRecipe::further_editing(document);
        recipe.profile.profile = ColorProfile::Icc(vec![1, 2, 3, 4].into()); // host validates CMM support
        let first = library.save("Lab A", recipe.clone()).unwrap();
        let second = library.save("Lab B", recipe.clone()).unwrap();
        library.remember(2, recipe.clone()).unwrap();
        assert_eq!(library.profiles.len(), 1);
        let bytes = library.encode().unwrap();
        library = ExportPresets::decode(&bytes).unwrap();
        for index in [first, second, 2] {
            assert_eq!(library.recipe(index, document).unwrap(), recipe);
        }
        assert_eq!(
            library.recipe(0, document).unwrap(),
            ExportRecipe::web_share()
        );
        library.update(first, ExportRecipe::wide_color()).unwrap();
        library.remove(second).unwrap();
        assert_eq!(library.profiles.len(), 2);
        library.reset_destination(2).unwrap();
        assert_eq!(library.profiles.len(), 1);
        library.remove(first).unwrap();
        assert!(library.profiles.is_empty());
        assert_eq!(
            library.recipe(2, document).unwrap(),
            ExportRecipe::further_editing(document)
        );
    }
    #[test]
    fn metadata_choices_round_trip_through_presets_and_older_presets_read_the_default() {
        use crate::{ExportMetadata, MetadataKeep};
        let document = DocumentColor::default();
        let mut library = ExportPresets::default();
        let mut rights = ExportRecipe::web_share();
        rights.metadata = ExportMetadata { keep: MetadataKeep::CopyrightContact, remove_location: false };
        let mut located = ExportRecipe::wide_color();
        located.metadata.remove_location = false;
        let named = library.save("Client proofs", rights.clone()).unwrap();
        library.remember(1, located.clone()).unwrap();
        let bytes = library.encode().unwrap();
        let restored = ExportPresets::decode(&bytes).unwrap();
        assert_eq!(restored, library);
        assert_eq!(restored.recipe(named, document).unwrap().metadata, rights.metadata);
        assert_eq!(restored.recipe(1, document).unwrap().metadata, located.metadata);
        assert_eq!(restored.recipe(0, document).unwrap().metadata, ExportMetadata::default());

        let (mut metadata, blocks): (serde_json::Value, _) =
            binary_payload::decode(b"CAPYPRESETS\x01", &bytes, ExportPresets::MAX_FILE_BYTES).unwrap();
        metadata["named"][0]["recipe"].as_object_mut().unwrap().remove("metadata");
        let older = binary_payload::encode(b"CAPYPRESETS\x01", &metadata, &blocks, ExportPresets::MAX_FILE_BYTES).unwrap();
        let older = ExportPresets::decode(&older).unwrap();
        assert_eq!(older.recipe(named, document).unwrap().metadata, ExportMetadata::default());
        let hdr = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F16 };
        let mut hdr_jpeg = ExportRecipe::web_share().draft_canonical(crate::ExportDraftAction::Format(crate::ExportFormat::JpegHdr)).recipe;
        hdr_jpeg.metadata = rights.metadata;
        library.remember(0, hdr_jpeg).unwrap();
        assert_eq!(library.recipe(0, document).unwrap().metadata, rights.metadata, "the SDR fallback of an HDR preset keeps its metadata");
        assert_eq!(library.recipe(0, hdr).unwrap().metadata, rights.metadata);
    }
    #[test]
    fn hdr_recipes_resolve_to_sdr_delivery_for_sdr_documents() {
        use crate::{ExportBackground, ExportDraftAction, ExportFormat, ExportSize};
        let hdr = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F16 };
        let sdr = DocumentColor { space: RgbSpace::DisplayP3, depth: SampleDepth::U8 };
        let mut jpeg = ExportRecipe::web_share().draft_canonical(ExportDraftAction::Format(ExportFormat::JpegHdr)).recipe;
        jpeg.jpeg_quality = 75;
        jpeg.size = ExportSize::Fit { bounds: [640, 480], enlarge: false };
        let exr = ExportRecipe::further_editing(hdr);
        let avif = ExportRecipe::web_share().draft_canonical(ExportDraftAction::Format(ExportFormat::AvifHdrMapped)).recipe;
        let mut library = ExportPresets::default();
        library.remember(0, jpeg.clone()).unwrap();
        library.remember(2, exr.clone()).unwrap();
        let named = library.save("HDR share", avif.clone()).unwrap();
        assert_eq!(library.recipe(0, hdr).unwrap(), jpeg);
        assert_eq!(library.recipe(2, hdr).unwrap(), exr);
        assert_eq!(library.recipe(named, hdr).unwrap(), avif);
        let share = library.recipe(0, sdr).unwrap();
        assert_eq!((share.format, share.depth, share.background), (ExportFormat::Jpeg, SampleDepth::U8, ExportBackground::White));
        assert_eq!((share.jpeg_quality, &share.size), (75, &jpeg.size));
        let editing = library.recipe(2, sdr).unwrap();
        assert_eq!(editing, ExportRecipe::further_editing(sdr));
        let named = library.recipe(named, sdr).unwrap();
        assert_eq!((named.format, named.background), (ExportFormat::Png, ExportBackground::Preserve));
        for recipe in [share, editing, named] {
            assert!(!recipe.format.is_hdr());
            recipe.validate().unwrap();
        }
    }
    #[test]
    fn invalid_or_oversized_changes_are_atomic_and_corrupt_profiles_never_fallback() {
        let mut library = ExportPresets::default();
        library.save("Lab", ExportRecipe::web_share()).unwrap();
        let before = library.clone();
        for name in ["", "  ", "LAB", "Web / Share", "bad\nname"] {
            assert!(library.save(name, ExportRecipe::web_share()).is_err());
            assert_eq!(library, before);
        }
        let mut recipe = ExportRecipe::web_share();
        recipe.profile.profile =
            ColorProfile::Icc(vec![0; ExportPresets::MAX_PROFILE_BYTES + 1].into());
        assert!(library.update(4, recipe).is_err());
        assert_eq!(library, before);
        let mut malformed = before.clone();
        malformed.named[0].recipe.profile = 100;
        let bytes = binary_payload::encode(b"CAPYPRESETS\x01", &malformed, &[] as &[&[u8]], ExportPresets::MAX_FILE_BYTES).unwrap();
        assert_eq!(ExportPresets::decode(&bytes).unwrap_err(), ColorFeatureError::PresetProfileMissing);
        let mut bad = ExportRecipe::web_share();
        bad.jpeg_quality = 0;
        assert!(library.remember(0, bad).is_err());
        assert!(library.remove(3).is_err());
        assert_eq!(library, before);
    }
}

/// Portable worker protocol. Hosts persist the resulting library atomically;
/// listing names never expands every preset's embedded ICC bytes into UI state.
#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExportPresetAction {
    List,
    Get { index: usize },
    Save { name: String, recipe: ExportRecipe },
    Update { index: usize, recipe: ExportRecipe },
    Remove { index: usize },
    Reset { index: usize },
    Remember { index: usize, recipe: ExportRecipe },
}
#[derive(Serialize, Deserialize)]
pub struct ExportPresetView {
    pub dialog: crate::DialogIntent,
    pub names: Vec<String>,
    pub index: Option<usize>,
    pub recipe: Option<ExportRecipe>,
    pub changed: bool,
}
impl ExportPresetView {
    pub fn localize_names_in(names: &mut [String], color: DocumentColor, localizer: &crate::Localizer) {
        use crate::MessageId as M;
        let editing = if color.depth.is_float() {M::COLOR_FEATURES_EXPORT_FURTHER_EDITING_SDR} else {M::COLOR_FEATURES_EXPORT_FURTHER_EDITING};
        for (name,id) in names.iter_mut().take(4).zip([M::COLOR_FEATURES_EXPORT_WEB_SHARE,M::COLOR_FEATURES_EXPORT_WIDE_COLOR,editing,M::COLOR_FEATURES_EXPORT_CUSTOM]) {
            *name = localizer.text(id).to_string();
        }
    }
}
impl ExportPresets {
    pub fn operate(
        &mut self,
        action: ExportPresetAction,
        color: DocumentColor,
    ) -> Result<ExportPresetView, ColorFeatureError> {
        match &action {
            ExportPresetAction::Save { recipe, .. }
            | ExportPresetAction::Update { recipe, .. }
            | ExportPresetAction::Remember { recipe, .. } => recipe.validate_for_color(color)?,
            _ => (),
        }
        let mut changed = true;
        let index = match action {
            ExportPresetAction::List => {
                changed = false;
                None
            }
            ExportPresetAction::Get { index } => {
                changed = false;
                Some(index)
            }
            ExportPresetAction::Save { name, recipe } => Some(self.save(&name, recipe)?),
            ExportPresetAction::Update { index, recipe } => {
                self.update(index, recipe)?;
                Some(index)
            }
            ExportPresetAction::Remove { index } => {
                self.remove(index)?;
                Some(0)
            }
            ExportPresetAction::Reset { index } => {
                self.reset_destination(index)?;
                Some(index)
            }
            ExportPresetAction::Remember { index, recipe } => {
                self.remember(index, recipe)?;
                None
            }
        };
        let recipe = index.map(|index| self.recipe(index, color)).transpose()?;
        if let Some(recipe) = &recipe {
            recipe.validate_for_color(color)?;
        }
        Ok(ExportPresetView {
            dialog: crate::DialogIntent::editor(Some(crate::DialogPrimary::Action)),
            names: Self::DESTINATIONS
                .iter()
                .map(|s| (*s).to_string())
                .chain(self.names().map(str::to_string))
                .collect(),
            index,
            recipe,
            changed,
        })
    }
}

#[test]
fn worker_protocol_validates_before_mutation_and_lists_only_names() {
    let mut library = ExportPresets::default();
    let recipe = ExportRecipe::wide_color();
    let hdr = ExportRecipe::web_share()
        .draft_canonical(crate::ExportDraftAction::Format(crate::ExportFormat::Exr))
        .recipe;
    assert!(
        library
            .operate(
                ExportPresetAction::Save {
                    name: "Rejected".into(),
                    recipe: hdr
                },
                Default::default(),
            )
            .is_err()
    );
    assert_eq!(library, ExportPresets::default());
    let view = library
        .operate(
            ExportPresetAction::Save {
                name: "Exact output".into(),
                recipe: recipe.clone(),
            },
            Default::default(),
        )
        .unwrap();
    assert_eq!(view.dialog, crate::DialogIntent::editor(Some(crate::DialogPrimary::Action)));
    assert_eq!(view.index, Some(4));
    assert!(view.changed);
    let mut restored = ExportPresets::decode(&library.encode().unwrap()).unwrap();
    let view = restored
        .operate(ExportPresetAction::List, Default::default())
        .unwrap();
    assert_eq!(view.names.len(), 5);
    assert!(view.recipe.is_none());
    assert!(!view.changed);
    let view = restored
        .operate(
            ExportPresetAction::Get { index: 4 },
            Default::default(),
        )
        .unwrap();
    assert_eq!(view.recipe, Some(recipe));
    assert!(!view.changed);
}

#[test]
fn encoded_replacement_refuses_changed_or_invalid_libraries() {
    let original=ExportPresets::default().encode().unwrap();
    let mut changed=ExportPresets::default();
    changed.save("Delivery",ExportRecipe::web_share()).unwrap();
    let next=changed.encode().unwrap();
    assert_eq!(ExportPresets::replace_encoded(&original,&original,&next).unwrap(),next);
    assert_eq!(ExportPresets::replace_encoded(&next,&original,&next),Err(ColorFeatureError::PresetChanged));
    assert!(ExportPresets::replace_encoded(&original,&original,b"invalid").is_err());
}

#[test]
fn saved_presets_default_missing_or_unknown_svg_text_and_roundtrip_as_shapes() {
    let mut library = ExportPresets::default();
    let svg_keep = ExportRecipe::web_share()
        .draft_canonical(crate::ExportDraftAction::Format(crate::ExportFormat::Svg))
        .recipe;
    let mut svg_shapes = svg_keep.clone();
    svg_shapes.svg_text = crate::SvgTextMode::AsShapes;
    library.save("Vector Text", svg_keep.clone()).unwrap();
    library.save("Vector Outlines", svg_shapes.clone()).unwrap();
    let encoded = library.encode().unwrap();
    let decoded = ExportPresets::decode(&encoded).unwrap();
    assert_eq!(decoded.recipe(4, Default::default()).unwrap(), svg_keep);
    assert_eq!(decoded.recipe(5, Default::default()).unwrap(), svg_shapes);

    let (mut value, payloads) = ExportPresets::decode_envelope::<serde_json::Value>(&encoded).unwrap();
    assert!(value["named"][0]["recipe"].get("svg_text").is_none());
    assert_eq!(value["named"][1]["recipe"]["svg_text"], serde_json::json!("as_shapes"));

    value["named"][1]["recipe"].as_object_mut().unwrap().remove("svg_text");
    let legacy_bytes = binary_payload::encode(b"CAPYPRESETS\x01", &value, &payloads, ExportPresets::MAX_FILE_BYTES).unwrap();
    let legacy = ExportPresets::decode(&legacy_bytes).unwrap();
    assert_eq!(legacy.recipe(5, Default::default()).unwrap().svg_text, crate::SvgTextMode::KeepText);

    value["named"][1]["recipe"]["svg_text"] = serde_json::json!("future_mode");
    let future_bytes = binary_payload::encode(b"CAPYPRESETS\x01", &value, &payloads, ExportPresets::MAX_FILE_BYTES).unwrap();
    let future = ExportPresets::decode(&future_bytes).unwrap();
    assert_eq!(future.recipe(5, Default::default()).unwrap().svg_text, crate::SvgTextMode::KeepText);
    let restored_future = ExportPresets::restore(&future_bytes);
    assert_eq!(restored_future.recipe(5, Default::default()).unwrap().svg_text, crate::SvgTextMode::KeepText);
}
