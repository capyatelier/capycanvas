use super::*;
use super::effects::{PropertyControl, PropertyKind};
use super::text_letters::{LetterAdjustment, LetterField, MAX_LETTER_SCALE, MIN_LETTER_SCALE, adjust_letters};
use super::text_properties::{TextPropertiesSnapshot, is_story_text_property};
use layer_core::{
    EffectValue,
    authored::{OccurrenceHandle, text::canon_f64},
};

const LETTER_OFFSET_X: &str = "text_letter_offset_x";
const LETTER_OFFSET_Y: &str = "text_letter_offset_y";
const LETTER_SCALE_X: &str = "text_letter_scale_x";
const LETTER_SCALE_Y: &str = "text_letter_scale_y";
const LETTER_TURN: &str = "text_letter_rotation";
const LETTER_SEND_BACK: &str = "text_letter_send_back";
const LETTER_BRING_FORWARD: &str = "text_letter_bring_forward";
const LETTER_RESET: &str = "text_letter_reset";
pub(super) const PAIR_KERNING: &str = "text_pair_kerning";

pub(super) const PAIR_KERN_STEP_EM: f64 = 0.02;
pub(super) const PAIR_KERN_BIG_STEP_EM: f64 = 0.1;

fn is_letter_property(key: &str) -> bool { matches!(key, LETTER_OFFSET_X | LETTER_OFFSET_Y | LETTER_SCALE_X | LETTER_SCALE_Y | LETTER_TURN) }

pub(super) fn is_text_property(key: &str) -> bool {
    key == PAIR_KERNING || is_letter_property(key) || is_story_text_property(key)
        || super::text_balloon_properties::is_balloon_property(key)
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct PairKernSnapshot {
    pub(super) layer: OccurrenceHandle,
    pub(super) left_start: u64,
    pub(super) seam_abs: u64,
    pub(super) right_end: u64,
    pub(super) kern_em: f64,
    pub(super) explicit: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum TextPropertySnapshot {
    Text(Box<TextPropertiesSnapshot>),
    Balloon(Box<super::text_balloon_properties::BalloonPropertiesSnapshot>),
}

pub(super) fn mixed_label(label: MessageId, mixed: bool, l: &Localizer) -> String {
    if mixed {
        let mut args = FluentArgs::new();
        args.set("label", l.text(label).to_string());
        l.format(MessageId::RESOURCES_PATH_MIXED, &args)
    } else {
        l.text(label).to_string()
    }
}

pub(super) fn controls(snapshot: &TextPropertySnapshot, l: &Localizer) -> Vec<PropertyControl> {
    match snapshot {
        TextPropertySnapshot::Text(tp) => super::text_properties::controls(tp, l),
        TextPropertySnapshot::Balloon(bp) => super::text_balloon_properties::balloon_property_controls(bp, l),
    }
}

pub(super) type LetterRow = (&'static str, MessageId, PropertyKind, EffectValue, EffectValue, bool);

pub(super) fn letter_rows(letters: Option<&LetterAdjustment>) -> Vec<LetterRow> {
    let offset = NumericControl {
        min: -5.0, max: 5.0, soft_min: -1.5, soft_max: 1.5, step: 0.05, resolution: 0.001, digits: 0, scale: 100.0, unit: "%".into(), default_value: Some(0.0),
        ..NumericControl::percent()
    };
    let scale = NumericControl {
        min: MIN_LETTER_SCALE, max: MAX_LETTER_SCALE, soft_min: 0.25, soft_max: 3.0, step: 0.05, resolution: 0.001, digits: 0, scale: 100.0, unit: "%".into(), default_value: Some(1.0),
        ..NumericControl::percent()
    };
    let turn = NumericControl { resolution: 0.1, unit: "°".into(), default_value: Some(0.0), ..NumericControl::number(-180.0, 180.0, 1.0, 1) };
    let number = |key, label, numeric: &NumericControl, value: Option<f64>, rest: f32| -> LetterRow {
        (key, label, PropertyKind::Number { numeric: numeric.clone() }, EffectValue::Number(value.map_or(rest, |value| value as f32)), EffectValue::Number(rest), letters.is_none())
    };
    let button = |key, label, action, enabled: bool| -> LetterRow {
        (key, label, PropertyKind::Action { action: Box::new(UiAction::Text { action }) }, EffectValue::Toggle(false), EffectValue::Toggle(false), !enabled)
    };
    vec![
        number(LETTER_OFFSET_X, MessageId::RESOURCES_TEXT_LETTER_OFFSET_X, &offset, letters.map(|shown| shown.offset_em[0]), 0.0),
        number(LETTER_OFFSET_Y, MessageId::RESOURCES_TEXT_LETTER_OFFSET_Y, &offset, letters.map(|shown| shown.offset_em[1]), 0.0),
        number(LETTER_SCALE_X, MessageId::RESOURCES_TEXT_LETTER_SCALE_X, &scale, letters.map(|shown| shown.transform.scale_inline), 1.0),
        number(LETTER_SCALE_Y, MessageId::RESOURCES_TEXT_LETTER_SCALE_Y, &scale, letters.map(|shown| shown.transform.scale_descent), 1.0),
        number(LETTER_TURN, MessageId::RESOURCES_TEXT_LETTER_ROTATION, &turn, letters.map(|shown| canon_f64(shown.transform.turn.to_degrees())), 0.0),
        button(LETTER_SEND_BACK, MessageId::TEXT_LETTERS_SEND_BACK, TextAction::SendLetterBack, letters.is_some()),
        button(LETTER_BRING_FORWARD, MessageId::TEXT_LETTERS_BRING_FORWARD, TextAction::BringLetterForward, letters.is_some()),
        button(LETTER_RESET, MessageId::TEXT_LETTERS_RESET_LETTER, TextAction::ResetLetter, letters.is_some_and(|shown| shown.resettable)),
    ]
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn text_properties(&self) -> Option<TextPropertySnapshot> {
        let active = self.engine.document().working.occurrence?;
        self.story_text_properties(active).map(|text| TextPropertySnapshot::Text(Box::new(text)))
            .or_else(|| Some(TextPropertySnapshot::Balloon(Box::new(self.empty_balloon_properties(active)?))))
    }

    pub(super) fn set_text_property(&mut self, layer: OccurrenceHandle, key: &str, value: &EffectValue) -> Result<(), String> {
        if self.engine.document().is_locked(layer) {
            return Err(self.state.localization.text(MessageId::RESOURCES_ERROR_LAYER_LOCKED).to_string());
        }
        if key == PAIR_KERNING {
            let EffectValue::Number(em) = *value else {
                return Err(self.state.localization.text(MessageId::RESOURCES_ERROR_INVALID_LAYER_PROPERTY).to_string());
            };
            if !em.is_finite() {
                return Err(self.state.localization.text(MessageId::RESOURCES_ERROR_INVALID_LAYER_PROPERTY).to_string());
            }
            let rounded = (f64::from(em) * 1000.0).round() / 1000.0;
            return self.set_typing_pair_kern(Some(rounded));
        }
        if super::text_balloon_properties::is_balloon_property(key) {
            return self.set_balloon_property(layer, key, value);
        }
        if is_story_text_property(key) {
            return self.set_story_text_property(layer, key, value);
        }
        self.set_letter_property(layer, key, value).ok_or_else(|| self.localization().text(MessageId::RESOURCES_ERROR_INVALID_LAYER_PROPERTY).to_string())
    }

    fn set_letter_property(&mut self, layer: OccurrenceHandle, key: &str, value: &EffectValue) -> Option<()> {
        let EffectValue::Number(value) = *value else { return None };
        let value = canon_f64(f64::from(value));
        if !value.is_finite() || !is_letter_property(key) { return None; }
        let preview = self.effect_gesture.is_some();
        if !preview { self.settle_letters_for_edit(); }
        let typed = self.typing_property_target().filter(|typed| typed.layer == layer)?;
        let (letters, picked) = self.highlighted_letters()?;
        let field = match key {
            LETTER_OFFSET_X => LetterField::OffsetX(value),
            LETTER_OFFSET_Y => LetterField::OffsetY(value),
            LETTER_SCALE_X => LetterField::ScaleX(value),
            LETTER_SCALE_Y => LetterField::ScaleY(value),
            _ => LetterField::TurnDeg(value),
        };
        let next = adjust_letters(&typed.story, letters, picked, field)?;
        if next == *typed.story { return Some(()); }
        self.apply_typing_property_edit(next, (*typed.frame).clone(), preview);
        Some(())
    }

    pub(super) fn reset_text_property(&mut self, layer: OccurrenceHandle, key: &str) -> Result<bool, String> {
        if key == PAIR_KERNING {
            if self.engine.document().is_locked(layer) {
                return Err(self.state.localization.text(MessageId::RESOURCES_ERROR_LAYER_LOCKED).to_string());
            }
            self.set_typing_pair_kern(None)?;
            return Ok(true);
        }
        if super::text_balloon_properties::is_balloon_property(key) {
            if self.engine.document().is_locked(layer) {
                return Err(self.state.localization.text(MessageId::RESOURCES_ERROR_LAYER_LOCKED).to_string());
            }
            return self.reset_balloon_property(layer, key);
        }
        if is_story_text_property(key) {
            if self.engine.document().is_locked(layer) {
                return Err(self.state.localization.text(MessageId::RESOURCES_ERROR_LAYER_LOCKED).to_string());
            }
            return self.reset_story_text_property(layer, key);
        }
        Ok(false)
    }
}
