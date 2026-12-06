use crate::{DocumentColorOperation, Localizer, color_feature_copy::{DocumentColorCopy, ExportCopy}};
use layer_color::DocumentColorChange;
use layer_core::color::{ConversionOptions, DocumentColor, RenderingIntent, RgbSpace, SampleDepth};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const DEPTHS: [SampleDepth; 4] = [SampleDepth::U8, SampleDepth::U16, SampleDepth::F16, SampleDepth::F32];
const INTENTS: [RenderingIntent; 4] = [RenderingIntent::RelativeColorimetric, RenderingIntent::Perceptual, RenderingIntent::Saturation,
    RenderingIntent::AbsoluteColorimetric];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ColorChangeDialogAction { Space { index: usize }, Depth { index: usize }, Result { index: usize }, Intent { index: usize }, Dither { enabled: bool }, Apply, Cancel }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorChangeChoice {
    pub change: DocumentColorChange,
    pub flattened: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorChangeDecision {
    Prepare { revision: u64, choice: Option<ColorChangeChoice> },
    Apply,
    Cancel,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Comparison { Preparing, Unchanged, Ready { clipped: bool }, Failed(String) }

pub(crate) struct ColorChangeDialog {
    request: u32,
    operation: DocumentColorOperation,
    original: DocumentColor,
    extent: [u32; 2],
    space: usize,
    depth: usize,
    flattened: bool,
    intent: usize,
    dither: bool,
    revision: u64,
    comparison: Comparison,
    decision: Option<ColorChangeDecision>,
}

#[derive(Debug)]
pub struct ColorChangeChoices {
    pub label: Arc<str>,
    pub choices: Vec<String>,
    pub selected: usize,
}

#[derive(Debug)]
pub struct ColorChangeDialogView {
    pub id: u32,
    pub dialog: crate::DialogIntent,
    pub title: Arc<str>,
    pub body: Arc<str>,
    pub space: Option<ColorChangeChoices>,
    pub depth: Option<ColorChangeChoices>,
    pub result: Option<ColorChangeChoices>,
    pub intent: Option<ColorChangeChoices>,
    pub dither: Option<(Arc<str>, Arc<str>, bool, bool)>,
    pub detail: Arc<str>,
    pub status: Option<String>,
    pub labels: [Arc<str>; 2],
    pub extent: [u32; 2],
    pub ready: bool,
    pub apply: Arc<str>,
    pub cancel: Arc<str>,
}

impl ColorChangeDialog {
    pub(crate) fn new(request: u32, operation: DocumentColorOperation, original: DocumentColor, extent: [u32; 2]) -> Self {
        let depth = crate::document_color_suggested_depth(original.depth);
        let mut dialog = Self { request, operation, original, extent, space: RgbSpace::ALL.iter().position(|space| *space == original.space).unwrap_or(0),
            depth: DEPTHS.iter().position(|value| *value == depth).unwrap_or(0), flattened: false, intent: 0, dither: false, revision: 0,
            comparison: Comparison::Preparing, decision: None };
        dialog.prepare();
        dialog
    }

    pub(crate) fn request(&self) -> u32 { self.request }

    pub(crate) fn decided(&self) -> bool { matches!(self.decision, Some(ColorChangeDecision::Apply | ColorChangeDecision::Cancel)) }

    pub(crate) fn take_decision(&mut self) -> Option<ColorChangeDecision> { self.decision.take() }

    fn choice(&self) -> ColorChangeChoice {
        let space = RgbSpace::ALL[self.space];
        let depth = DEPTHS[self.depth];
        ColorChangeChoice {
            flattened: self.operation == DocumentColorOperation::Convert && self.flattened,
            change: match self.operation {
                DocumentColorOperation::Assign => DocumentColorChange::Assign(space),
                DocumentColorOperation::Convert => DocumentColorChange::Convert { space,
                    options: ConversionOptions { intent: INTENTS[self.intent], black_point_compensation: false } },
                DocumentColorOperation::Depth => DocumentColorChange::Depth { depth, dither: crate::document_color_dither(depth, self.dither).value },
            },
        }
    }

    fn prepare(&mut self) {
        self.revision += 1;
        let choice = self.choice();
        let needed = crate::color_comparison_needed(self.original, choice.change, choice.flattened);
        self.comparison = if needed { Comparison::Preparing } else { Comparison::Unchanged };
        self.decision = Some(ColorChangeDecision::Prepare { revision: self.revision, choice: needed.then_some(choice) });
    }

    pub(crate) fn prepared(&mut self, revision: u64, result: Result<bool, String>) {
        if revision != self.revision || self.comparison != Comparison::Preparing { return; }
        self.comparison = match result { Ok(clipped) => Comparison::Ready { clipped }, Err(error) => Comparison::Failed(error) };
    }

    pub(crate) fn act(&mut self, action: ColorChangeDialogAction) -> Result<(), String> {
        use ColorChangeDialogAction as A;
        use DocumentColorOperation as O;
        match (self.operation, action) {
            (O::Assign | O::Convert, A::Space { index }) if index < RgbSpace::ALL.len() => self.space = index,
            (O::Depth, A::Depth { index }) if index < DEPTHS.len() => self.depth = index,
            (O::Convert, A::Result { index }) if index < 2 => self.flattened = index == 1,
            (O::Convert, A::Intent { index }) if index < INTENTS.len() => self.intent = index,
            (O::Depth, A::Dither { enabled }) if crate::document_color_dither(DEPTHS[self.depth], true).available => self.dither = enabled,
            (_, A::Apply) if matches!(self.comparison, Comparison::Ready { .. }) => {
                self.decision = Some(ColorChangeDecision::Apply);
                return Ok(());
            }
            (_, A::Cancel) => {
                self.decision = Some(ColorChangeDecision::Cancel);
                return Ok(());
            }
            _ => return Err("This choice is not available".into()),
        }
        self.prepare();
        Ok(())
    }

    pub(crate) fn view(&self, localizer: &Localizer) -> ColorChangeDialogView {
        use DocumentColorOperation as O;
        let copy = DocumentColorCopy::new(localizer);
        let export = ExportCopy::new(localizer);
        let choices = |label: &Arc<str>, choices: Vec<String>, selected: usize| ColorChangeChoices { label: label.clone(), choices, selected };
        let depth = DEPTHS[self.depth];
        let dither = crate::document_color_dither(depth, self.dither);
        let detail = match &self.comparison {
            Comparison::Ready { clipped: true } => &copy.clipped_comparison,
            Comparison::Ready { .. } if self.flattened => &copy.layered_open,
            Comparison::Ready { .. } => &copy.compare_before_apply,
            _ => &copy.choose_destination,
        };
        let status = match &self.comparison {
            Comparison::Preparing => Some(copy.preparing_comparison.to_string()),
            Comparison::Unchanged => Some(copy.choose_different.to_string()),
            Comparison::Failed(error) => Some(error.clone()),
            Comparison::Ready { .. } => None,
        };
        ColorChangeDialogView {
            id: self.request, dialog: copy.dialog,
            title: crate::DocumentRequest::ChangeColor { operation: self.operation }.title(localizer),
            body: match self.operation { O::Assign => copy.assign_native_help.clone(), O::Convert => copy.convert_native_help.clone(), O::Depth => copy.depth_native_help.clone() },
            space: (self.operation != O::Depth).then(|| choices(&export.profile, RgbSpace::ALL.iter().map(|space| space.name().to_owned()).collect(), self.space)),
            depth: (self.operation == O::Depth).then(|| choices(&export.depth, [&copy.depth_8, &copy.depth_16, &copy.depth_float16, &copy.depth_float32]
                .map(|label| label.to_string()).into(), self.depth)),
            result: (self.operation == O::Convert).then(|| choices(&copy.result, vec![copy.convert_layers.to_string(), copy.create_flattened.to_string()],
                usize::from(self.flattened))),
            intent: (self.operation == O::Convert).then(|| choices(&export.intent, [&export.relative, &export.perceptual, &export.saturation, &export.absolute]
                .map(|label| label.to_string()).into(), self.intent)),
            dither: (self.operation == O::Depth).then(|| (export.reduce_banding.clone(), export.dither_gradients.clone(), self.dither && dither.available, dither.available)),
            detail: detail.clone(), status, labels: [copy.before.clone(), copy.after.clone()], extent: self.extent,
            ready: matches!(self.comparison, Comparison::Ready { .. }),
            apply: if self.choice().flattened { copy.create_copy.clone() } else { copy.common.apply.clone() }, cancel: copy.common.cancel.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_prepare_again_and_apply_waits_for_the_current_comparison() {
        let localizer = Localizer::shared(crate::UiLanguage::English);
        let original = DocumentColor::default();
        let mut dialog = ColorChangeDialog::new(4, DocumentColorOperation::Convert, original, [8, 6]);
        assert_eq!(dialog.take_decision(), Some(ColorChangeDecision::Prepare { revision: 1, choice: None }), "the drawing's own space has nothing to compare");
        assert!(dialog.act(ColorChangeDialogAction::Apply).is_err());
        let p3 = RgbSpace::ALL.iter().position(|space| *space == RgbSpace::DisplayP3).unwrap();
        dialog.act(ColorChangeDialogAction::Space { index: p3 }).unwrap();
        let Some(ColorChangeDecision::Prepare { revision, choice: Some(choice) }) = dialog.take_decision() else { panic!("a new space prepares") };
        assert!(matches!(choice.change, DocumentColorChange::Convert { space: RgbSpace::DisplayP3, .. }) && !choice.flattened);
        dialog.act(ColorChangeDialogAction::Result { index: 1 }).unwrap();
        dialog.prepared(revision, Ok(false));
        assert!(!dialog.view(&localizer).ready, "a superseded comparison is ignored");
        let Some(ColorChangeDecision::Prepare { revision, choice: Some(choice) }) = dialog.take_decision() else { panic!("the copy prepares") };
        assert!(choice.flattened);
        dialog.prepared(revision, Ok(true));
        let view = dialog.view(&localizer);
        assert!(view.ready && view.status.is_none());
        assert_eq!(view.apply, DocumentColorCopy::new(&localizer).create_copy);
        assert!(view.depth.is_none() && view.dither.is_none() && view.intent.is_some());
        dialog.act(ColorChangeDialogAction::Apply).unwrap();
        assert!(dialog.decided());
        assert_eq!(dialog.take_decision(), Some(ColorChangeDecision::Apply));
    }

    #[test]
    fn depth_offers_banding_only_for_eight_bit_results() {
        let localizer = Localizer::shared(crate::UiLanguage::English);
        let original = DocumentColor { depth: SampleDepth::U16, ..Default::default() };
        let mut dialog = ColorChangeDialog::new(2, DocumentColorOperation::Depth, original, [4, 4]);
        let view = dialog.view(&localizer);
        assert!(view.space.is_none() && view.result.is_none());
        assert!(view.dither.unwrap().3, "the suggested 8-bit result offers banding");
        dialog.act(ColorChangeDialogAction::Depth { index: 1 }).unwrap();
        assert_eq!(dialog.take_decision(), Some(ColorChangeDecision::Prepare { revision: 2, choice: None }));
        assert!(dialog.act(ColorChangeDialogAction::Dither { enabled: true }).is_err());
        dialog.act(ColorChangeDialogAction::Depth { index: 0 }).unwrap();
        dialog.act(ColorChangeDialogAction::Dither { enabled: true }).unwrap();
        let Some(ColorChangeDecision::Prepare { choice: Some(choice), .. }) = dialog.take_decision() else { panic!("depth prepares") };
        assert_eq!(choice.change, DocumentColorChange::Depth { depth: SampleDepth::U8, dither: layer_core::color::OutputDither::Stochastic8 });
    }
}
