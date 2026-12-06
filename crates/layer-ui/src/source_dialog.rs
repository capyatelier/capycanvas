use crate::{ExportProfile, Localizer, color_feature_copy::DocumentColorCopy, profile_library::ProfilePickerPurpose};
use layer_core::color::{ColorProfile, DocumentColor, source::SourceInterpretation};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub(crate) struct SourceDialog {
    request: u32,
    rasterize: bool,
    baked: bool,
    color: DocumentColor,
    current: Option<(Option<String>, bool)>,
    choices: Vec<ExportProfile>,
    selected: usize,
    extent: [u32; 2],
    clipped: Option<bool>,
    ready: bool,
    error: Option<String>,
    decision: Option<SourceDecision>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SourceDialogAction { Pick { index: usize }, Apply, Cancel }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceDecision { Profile(ColorProfile), Apply, Cancel }

#[derive(Debug)]
pub struct SourceDialogView {
    pub id: u32,
    pub dialog: crate::DialogIntent,
    pub title: Arc<str>,
    pub body: String,
    pub explanation: Option<Arc<str>>,
    pub current: Option<(Arc<str>, String)>,
    pub profile: Option<(Arc<str>, Vec<String>, usize)>,
    pub labels: [Arc<str>; 2],
    pub extent: [u32; 2],
    pub ready: bool,
    pub error: Option<String>,
    pub apply: Arc<str>,
    pub cancel: Arc<str>,
}

impl SourceDialog {
    pub(crate) fn new(request: u32, rasterize: bool, baked: bool, (color, extent): (DocumentColor, [u32; 2]), source: &SourceInterpretation, description: Option<String>,
        localizer: &Localizer,
    ) -> Self {
        let current = &source.profile;
        let mut choices: Vec<ExportProfile> = match current {
            ColorProfile::Builtin(space) => vec![ExportProfile::builtin(*space)],
            profile => vec![ExportProfile { profile: profile.clone(), channels: crate::import_prompt::profile_channels(source.channels),
                name: crate::profile_library::profile_description_name(description.clone(), localizer) }],
        };
        for profile in ProfilePickerPurpose::Source(source.channels).standard() {
            if !choices.contains(&profile) { choices.push(profile); }
        }
        Self { request, rasterize, baked, color, extent, current: (!rasterize).then_some((description, source.profile_assumed)), choices, selected: 0,
            clipped: None, ready: false, error: None, decision: None }
    }

    pub(crate) fn request(&self) -> u32 { self.request }

    pub(crate) fn prepared(&mut self, clipped: Option<bool>, error: Option<String>) {
        self.ready = error.is_none();
        self.clipped = clipped;
        self.error = error;
    }

    pub(crate) fn take_decision(&mut self) -> Option<SourceDecision> { self.decision.take() }

    pub(crate) fn decided(&self) -> bool { matches!(self.decision, Some(SourceDecision::Apply | SourceDecision::Cancel)) }

    pub(crate) fn act(&mut self, action: SourceDialogAction) -> Result<(), String> {
        self.decision = Some(match action {
            SourceDialogAction::Pick { index } if !self.rasterize && index < self.choices.len() => {
                self.selected = index;
                self.ready = false;
                self.error = None;
                SourceDecision::Profile(self.choices[index].profile.clone())
            }
            SourceDialogAction::Apply if self.ready => SourceDecision::Apply,
            SourceDialogAction::Cancel => SourceDecision::Cancel,
            _ => return Err("This choice is not available".into()),
        });
        Ok(())
    }

    pub(crate) fn view(&self, localizer: &Localizer) -> SourceDialogView {
        let copy = DocumentColorCopy::new(localizer);
        let (title, body, apply) = if self.rasterize {
            (copy.rasterize_title.clone(), crate::color_feature_copy::rasterize_details(localizer, self.color), copy.rasterize.clone())
        } else if self.baked {
            (copy.repair_title.clone(), copy.source_baked_help.to_string(), copy.add_source.clone())
        } else {
            (copy.repair_title.clone(), copy.source_native_help.to_string(), copy.apply_profile.clone())
        };
        let explanation = self.rasterize.then(|| match self.clipped {
            Some(true) => copy.source_clipped.clone(),
            Some(false) => copy.rasterize_compare.clone(),
            None => copy.rasterize_comparison.clone(),
        });
        SourceDialogView {
            id: self.request, dialog: copy.dialog, title, body, explanation,
            current: self.current.as_ref().map(|(name, assumed)| (copy.current_source.clone(),
                crate::color_feature_copy::source_description(localizer, name.clone(), *assumed))),
            profile: (!self.rasterize).then(|| (copy.correct_profile.clone(),
                self.choices.iter().map(|profile| profile.display_name(localizer)).collect(), self.selected)),
            labels: [copy.before.clone(), copy.after.clone()], extent: self.extent, ready: self.ready, error: self.error.clone(),
            apply, cancel: copy.common.cancel.clone(),
        }
    }
}
