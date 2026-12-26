use crate::{ExportProfile, Localizer, PackageAction, PackageView, PackageViewSummary, profile_library::ProfilePickerPurpose};
use layer_core::color::{ColorProfile, ProfileChannels, source::{SourceChannels, SourceImage, SourceInterpretation}};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub(crate) enum ImportPrompt {
    Interpret { request: u32, source: SourceInterpretation, choices: Vec<ExportProfile>, selected: usize, decision: Option<ImportDecision> },
    Package { request: u32, view: PackageView, decision: Option<ImportDecision> },
    ChooseFile { request: u32, title: Arc<str>, name: String, decision: Option<ImportDecision> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ImportPromptAction {
    Pick { index: usize },
    Use,
    Cancel,
    Package { action: PackageAction },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportDecision {
    Interpret(ColorProfile),
    Cancel,
    Package(PackageAction),
    ChooseFile,
}

#[derive(Debug)]
pub enum ImportPromptView {
    Interpret {
        id: u32,
        dialog: crate::DialogIntent,
        title: Arc<str>,
        help: Arc<str>,
        label: Arc<str>,
        choices: Vec<String>,
        selected: usize,
        purpose: ProfilePickerPurpose,
        confirm: Arc<str>,
        cancel: Arc<str>,
    },
    Package { id: u32, summary: PackageViewSummary, preview: Option<[u32; 2]> },
    ChooseFile { id: u32, dialog: crate::DialogIntent, title: Arc<str>, name: String, confirm: Arc<str>, cancel: Arc<str> },
}

impl ImportPromptView {
    pub fn id(&self) -> u32 {
        match self { Self::Interpret { id, .. } | Self::Package { id, .. } | Self::ChooseFile { id, .. } => *id }
    }
}

pub(crate) fn profile_channels(channels: SourceChannels) -> ProfileChannels {
    match channels {
        SourceChannels::Rgb | SourceChannels::Rgba => ProfileChannels::Rgb,
        SourceChannels::Gray | SourceChannels::GrayAlpha => ProfileChannels::Gray,
        SourceChannels::Cmyk => ProfileChannels::Cmyk,
    }
}

impl ImportPrompt {
    pub(crate) fn interpret(request: u32, source: &SourceImage, localizer: &Localizer) -> Self {
        let current = &source.interpretation.profile;
        let assumed = match current {
            ColorProfile::Builtin(space) => ExportProfile::builtin(*space),
            profile => ExportProfile {
                profile: profile.clone(),
                channels: profile_channels(source.interpretation.channels),
                name: crate::profile_library::profile_description_name(
                    layer_color::profile_description_optional(profile).ok().flatten(),
                    localizer,
                ),
            },
        };
        let mut choices = vec![assumed];
        for profile in ProfilePickerPurpose::Source(source.interpretation.channels).standard() {
            if !choices.contains(&profile) { choices.push(profile); }
        }
        Self::Interpret { request, source: source.interpretation.clone(), choices, selected: 0, decision: None }
    }

    pub(crate) fn request(&self) -> u32 {
        match self { Self::Interpret { request, .. } | Self::Package { request, .. } | Self::ChooseFile { request, .. } => *request }
    }

    pub(crate) fn source(&self) -> Option<&SourceInterpretation> {
        match self { Self::Interpret { source, decision: None, .. } => Some(source), _ => None }
    }

    pub(crate) fn choose(&mut self, profile: ExportProfile) -> Result<(), String> {
        let Self::Interpret { choices, selected, decision: None, .. } = self else { return Err("No import choice is open".into()) };
        *selected = choices.iter().position(|choice| *choice == profile).unwrap_or_else(|| {
            choices.push(profile);
            choices.len() - 1
        });
        Ok(())
    }

    pub(crate) fn decided(&self) -> bool {
        matches!(self, Self::Interpret { decision: Some(_), .. } | Self::Package { decision: Some(_), .. } | Self::ChooseFile { decision: Some(_), .. })
    }

    pub(crate) fn take_decision(&mut self) -> Option<ImportDecision> {
        match self { Self::Interpret { decision, .. } | Self::Package { decision, .. } | Self::ChooseFile { decision, .. } => decision.take() }
    }

    pub(crate) fn act(&mut self, action: ImportPromptAction) -> Result<(), String> {
        match (self, action) {
            (Self::Interpret { choices, selected, .. }, ImportPromptAction::Pick { index }) if index < choices.len() => *selected = index,
            (Self::Interpret { choices, selected, decision, .. }, ImportPromptAction::Use) =>
                *decision = Some(ImportDecision::Interpret(choices[*selected].profile.clone())),
            (Self::Interpret { decision, .. }, ImportPromptAction::Cancel) => *decision = Some(ImportDecision::Cancel),
            (Self::Package { view, decision, .. }, ImportPromptAction::Package { action }) => {
                if action == PackageAction::ExportPreview && !view.capabilities().export { return Err("No preview image is available".into()); }
                *decision = Some(ImportDecision::Package(action));
            }
            (Self::Package { decision, .. }, ImportPromptAction::Cancel) => *decision = Some(ImportDecision::Package(PackageAction::Close)),
            (Self::ChooseFile { decision, .. }, ImportPromptAction::Use) => *decision = Some(ImportDecision::ChooseFile),
            (Self::ChooseFile { decision, .. }, ImportPromptAction::Cancel) => *decision = Some(ImportDecision::Cancel),
            _ => return Err("This choice is not available".into()),
        }
        Ok(())
    }

    pub(crate) fn view(&self, localizer: &Localizer) -> ImportPromptView {
        match self {
            Self::Interpret { request, source, choices, selected, .. } => {
                let copy = crate::color_feature_copy::ProfileCopy::new(localizer);
                ImportPromptView::Interpret {
                    id: *request, dialog: copy.dialog, title: copy.interpret_title, help: copy.interpret_help, label: copy.interpret_as,
                    choices: choices.iter().map(|profile| profile.display_name(localizer)).collect(), selected: *selected,
                    purpose: ProfilePickerPurpose::Source(source.channels),
                    confirm: copy.use_profile, cancel: copy.common.cancel,
                }
            }
            Self::Package { request, view, .. } => ImportPromptView::Package {
                id: *request, summary: view.summary(localizer), preview: view.preview().map(|preview| preview.size()),
            },
            Self::ChooseFile { request, title, name, .. } => ImportPromptView::ChooseFile {
                id: *request, dialog: crate::DialogIntent::alert(), title: title.clone(), name: name.clone(),
                confirm: localizer.text(crate::MessageId::COMMON_CHOOSE_FILE), cancel: localizer.text(crate::MessageId::COMMON_CANCEL),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_core::color::{SampleDepth, source::SourceInterpretation};

    #[test]
    fn interpretation_offers_the_assumed_profile_first_and_decides_once() {
        let localizer = Localizer::shared(crate::UiLanguage::English);
        let interpretation = SourceInterpretation { channels: SourceChannels::Rgb, depth: SampleDepth::U8, profile: ColorProfile::default(), profile_assumed: true };
        let source = layer_core::color::source::SourceBuilder::new([1, 1], interpretation, 1024).unwrap();
        let mut source = source;
        source.push_row(&[10, 20, 30]).unwrap();
        let mut prompt = ImportPrompt::interpret(7, &source.finish().unwrap(), &localizer);
        let ImportPromptView::Interpret { choices, selected, .. } = prompt.view(&localizer) else { panic!("interpret prompt") };
        assert_eq!(selected, 0);
        let p3 = choices.iter().position(|name| name.contains("Display P3")).unwrap();
        prompt.act(ImportPromptAction::Pick { index: p3 }).unwrap();
        assert!(!prompt.decided());
        prompt.act(ImportPromptAction::Use).unwrap();
        assert_eq!(prompt.take_decision(), Some(ImportDecision::Interpret(ColorProfile::Builtin(layer_core::color::RgbSpace::DisplayP3))));
        assert_eq!(prompt.take_decision(), None);
        assert!(prompt.act(ImportPromptAction::Package { action: PackageAction::Close }).is_err());
    }

    #[test]
    fn cmyk_interpretation_offers_bundled_default_profile_first() {
        let localizer = Localizer::shared(crate::UiLanguage::English);
        let interpretation = SourceInterpretation {
            channels: SourceChannels::Cmyk,
            depth: SampleDepth::U8,
            profile: layer_color::default_cmyk_profile(),
            profile_assumed: true,
        };
        let mut source = layer_core::color::source::SourceBuilder::new([1, 1], interpretation, 1024 * 1024).unwrap();
        source.push_row(&[0, 128, 255, 0]).unwrap();
        let mut prompt = ImportPrompt::interpret(8, &source.finish().unwrap(), &localizer);
        let ImportPromptView::Interpret { choices, selected, purpose, .. } = prompt.view(&localizer) else {
            panic!("interpret prompt")
        };
        assert_eq!(selected, 0);
        assert_eq!(choices, vec![layer_color::DEFAULT_CMYK_PROFILE_NAME.to_string()]);
        assert!(matches!(purpose, ProfilePickerPurpose::Source(SourceChannels::Cmyk)));
        prompt.act(ImportPromptAction::Use).unwrap();
        assert_eq!(prompt.take_decision(), Some(ImportDecision::Interpret(layer_color::default_cmyk_profile())));
    }
}
