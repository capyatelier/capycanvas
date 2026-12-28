use super::*;
use super::effects::{PropertyControl, PropertyKind};
use super::text_layout_queue::TextEditMode;
use super::text_letters::{build_letter_geometry, center_pivot, char_style_at, fill_style_for_color, letter_paint_color, treatment_offset_em};
use super::text_properties::{TextPropertiesSnapshot, is_story_text_property};
use layer_core::{
    EffectValue,
    authored::{
        OccurrenceHandle,
        text::{Length, TextRange, canon_f64},
        vector::ItemId,
    },
    color::RgbColor,
};

const LETTER_SIZE: &str = "text_letter_size";
const LETTER_COLOR: &str = "text_letter_color";
const LETTER_OFFSET_X: &str = "text_letter_offset_x";
const LETTER_OFFSET_Y: &str = "text_letter_offset_y";
const LETTER_SCALE_X: &str = "text_letter_scale_x";
const LETTER_SCALE_Y: &str = "text_letter_scale_y";
const LETTER_TURN: &str = "text_letter_rotation";
const LETTER_ORDER: &str = "text_letter_order";
pub(super) const PAIR_KERNING: &str = "text_pair_kerning";

pub(super) const PAIR_KERN_STEP_EM: f64 = 0.02;
pub(super) const PAIR_KERN_BIG_STEP_EM: f64 = 0.1;

pub(super) fn is_text_property(key: &str) -> bool {
    matches!(
        key,
        LETTER_SIZE
            | LETTER_COLOR
            | LETTER_OFFSET_X
            | LETTER_OFFSET_Y
            | LETTER_SCALE_X
            | LETTER_SCALE_Y
            | LETTER_TURN
            | LETTER_ORDER
            | PAIR_KERNING
    ) || is_story_text_property(key)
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
pub(super) struct LetterPropertySnapshot {
    pub(super) layer: OccurrenceHandle,
    pub(super) item: ItemId,
    pub(super) picked: TextRange,
    pub(super) size: f64,
    pub(super) size_mixed: bool,
    pub(super) color: RgbColor,
    pub(super) color_mixed: bool,
    pub(super) offset_em: [f64; 2],
    pub(super) scale: [f64; 2],
    pub(super) turn_deg: f64,
    pub(super) order: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum TextPropertySnapshot {
    Letters(LetterPropertySnapshot),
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
        TextPropertySnapshot::Letters(lp) => {
            let size_control = NumericControl {
                min: 1.0,
                max: 4096.0,
                soft_min: 4.0,
                soft_max: 400.0,
                ..NumericControl::outline_width()
            };
            let offset_control = NumericControl {
                min: -5.0,
                max: 5.0,
                soft_min: -1.5,
                soft_max: 1.5,
                step: 0.05,
                resolution: 0.001,
                digits: 0,
                scale: 100.0,
                unit: "%".into(),
                default_value: Some(0.0),
                ..NumericControl::percent()
            };
            let scale_control = NumericControl {
                min: 0.05,
                max: 20.0,
                soft_min: 0.25,
                soft_max: 3.0,
                step: 0.05,
                resolution: 0.001,
                digits: 0,
                scale: 100.0,
                unit: "%".into(),
                default_value: Some(1.0),
                ..NumericControl::percent()
            };
            let turn_control = NumericControl {
                min: -180.0,
                max: 180.0,
                soft_min: -180.0,
                soft_max: 180.0,
                step: 1.0,
                resolution: 0.1,
                digits: 1,
                scale: 1.0,
                unit: "°".into(),
                default_value: Some(0.0),
                ..NumericControl::number(-180.0, 180.0, 1.0, 1)
            };
            let order_control = NumericControl {
                min: -100.0,
                max: 100.0,
                soft_min: -20.0,
                soft_max: 20.0,
                step: 1.0,
                resolution: 1.0,
                digits: 0,
                scale: 1.0,
                unit: String::new(),
                default_value: Some(0.0),
                ..NumericControl::number(-100.0, 100.0, 1.0, 0)
            };
            vec![
                PropertyControl::new(
                    LETTER_SIZE,
                    &mixed_label(MessageId::TEXT_SIZE, lp.size_mixed, l),
                    PropertyKind::Number { numeric: size_control },
                    EffectValue::Number(lp.size as f32),
                    EffectValue::Number(lp.size as f32),
                ),
                PropertyControl::new(
                    LETTER_COLOR,
                    &mixed_label(MessageId::RESOURCES_TEXT_LETTER_COLOR, lp.color_mixed, l),
                    PropertyKind::Color { opaque: false },
                    EffectValue::Color(lp.color),
                    EffectValue::Color(lp.color),
                ),
                PropertyControl::new(
                    LETTER_OFFSET_X,
                    &l.text(MessageId::RESOURCES_TEXT_LETTER_OFFSET_X),
                    PropertyKind::Number { numeric: offset_control.clone() },
                    EffectValue::Number(lp.offset_em[0] as f32),
                    EffectValue::Number(0.0),
                ),
                PropertyControl::new(
                    LETTER_OFFSET_Y,
                    &l.text(MessageId::RESOURCES_TEXT_LETTER_OFFSET_Y),
                    PropertyKind::Number { numeric: offset_control },
                    EffectValue::Number(lp.offset_em[1] as f32),
                    EffectValue::Number(0.0),
                ),
                PropertyControl::new(
                    LETTER_SCALE_X,
                    &l.text(MessageId::RESOURCES_TEXT_LETTER_SCALE_X),
                    PropertyKind::Number { numeric: scale_control.clone() },
                    EffectValue::Number(lp.scale[0] as f32),
                    EffectValue::Number(1.0),
                ),
                PropertyControl::new(
                    LETTER_SCALE_Y,
                    &l.text(MessageId::RESOURCES_TEXT_LETTER_SCALE_Y),
                    PropertyKind::Number { numeric: scale_control },
                    EffectValue::Number(lp.scale[1] as f32),
                    EffectValue::Number(1.0),
                ),
                PropertyControl::new(
                    LETTER_TURN,
                    &l.text(MessageId::RESOURCES_TEXT_LETTER_ROTATION),
                    PropertyKind::Number { numeric: turn_control },
                    EffectValue::Number(lp.turn_deg as f32),
                    EffectValue::Number(0.0),
                ),
                PropertyControl::new(
                    LETTER_ORDER,
                    &l.text(MessageId::RESOURCES_TEXT_LETTER_ORDER),
                    PropertyKind::Number { numeric: order_control },
                    EffectValue::Number(lp.order as f32),
                    EffectValue::Number(0.0),
                ),
            ]
        }
        TextPropertySnapshot::Text(tp) => super::text_properties::controls(tp, l),
        TextPropertySnapshot::Balloon(bp) => super::text_balloon_properties::balloon_property_controls(bp, l),
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn text_properties(&self) -> Option<TextPropertySnapshot> {
        let active = self.engine.document().working.occurrence?;
        if let Some((layer, item)) = self.letters.target_ids()
            && layer == active
            && let Some(picked) = self.letters.picked()
            && let Some(ed) = self.editable_text_with_transforms(layer, item)
        {
            let (story, result) = (&ed.story, &ed.result);
            let a = picked.start as usize;
            let b = a.saturating_add(picked.len as usize);
            if b <= story.text.len()
                && story.text.is_char_boundary(a)
                && story.text.is_char_boundary(b)
            {
                let first_style = char_style_at(story, a);
                let size = first_style.size.unwrap_or(16.0);
                let color = letter_paint_color(first_style);
                let mut size_mixed = false;
                let mut color_mixed = false;
                let mut pos = 0usize;
                for &(len, ci) in story.runs.iter() {
                    let next = pos + len as usize;
                    if next > a && pos < b {
                        let st = &story.chars[ci as usize];
                        if (st.size.unwrap_or(16.0) - size).abs() > 1e-6 {
                            size_mixed = true;
                        }
                        if letter_paint_color(st) != color {
                            color_mixed = true;
                        }
                    }
                    pos = next;
                }
                let geom = build_letter_geometry(story, result);
                let (offset_em, transform, order) = treatment_offset_em(story, &geom, picked);
                return Some(TextPropertySnapshot::Letters(LetterPropertySnapshot {
                    layer,
                    item,
                    picked,
                    size,
                    size_mixed,
                    color,
                    color_mixed,
                    offset_em,
                    scale: [transform.scale_inline, transform.scale_descent],
                    turn_deg: canon_f64(transform.turn.to_degrees()),
                    order,
                }));
            }
        }
        if !self.letters.open() {
            if let Some(tp) = self.story_text_properties(active) {
                return Some(TextPropertySnapshot::Text(Box::new(tp)));
            }
            if let Some(bp) = self.empty_balloon_properties(active) {
                return Some(TextPropertySnapshot::Balloon(Box::new(bp)));
            }
        }
        None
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
        let Some((target_layer, item)) = self.letters.target_ids().filter(|(l, _)| *l == layer) else {
            return Err(self.state.localization.text(MessageId::RESOURCES_ERROR_INVALID_LAYER_PROPERTY).to_string());
        };
        let Some(picked) = self.letters.picked() else {
            return Err(self.state.localization.text(MessageId::RESOURCES_ERROR_INVALID_LAYER_PROPERTY).to_string());
        };
        let Some(ed) = self.editable_text_with_transforms(target_layer, item) else {
            return Err(self.state.localization.text(MessageId::RESOURCES_ERROR_INVALID_LAYER_PROPERTY).to_string());
        };
        let mode = if self.effect_gesture.is_some() { TextEditMode::Preview } else { TextEditMode::Commit };
        let (a, b) = (picked.start as usize, (picked.start + picked.len) as usize);
        let invalid = || self.state.localization.text(MessageId::RESOURCES_ERROR_INVALID_LAYER_PROPERTY).to_string();
        let next = match (key, value) {
            (LETTER_SIZE, EffectValue::Number(size)) if size.is_finite() && *size > 0.0 => {
                ed.story.restyle_chars(a, b, |c, _| c.size = Some(f64::from(*size))).map_err(|_| invalid())?
            }
            (LETTER_COLOR, EffectValue::Color(color)) => {
                let style = fill_style_for_color(*color);
                ed.story.restyle_chars(a, b, |c, _| c.paint = Some(style.clone())).map_err(|_| invalid())?
            }
            (LETTER_OFFSET_X | LETTER_OFFSET_Y | LETTER_SCALE_X | LETTER_SCALE_Y | LETTER_TURN | LETTER_ORDER, EffectValue::Number(num))
                if num.is_finite() =>
            {
                let geom = build_letter_geometry(&ed.story, &ed.result);
                let (mut offset_em, mut transform, mut order) = treatment_offset_em(&ed.story, &geom, picked);
                match key {
                    LETTER_OFFSET_X => offset_em[0] = canon_f64(f64::from(*num)),
                    LETTER_OFFSET_Y => offset_em[1] = canon_f64(f64::from(*num)),
                    LETTER_SCALE_X => transform.scale_inline = canon_f64(f64::from(*num).clamp(0.05, 20.0)),
                    LETTER_SCALE_Y => transform.scale_descent = canon_f64(f64::from(*num).clamp(0.05, 20.0)),
                    LETTER_TURN => transform.turn = canon_f64(f64::from(*num).to_radians()),
                    LETTER_ORDER => order = num.round().clamp(-100.0, 100.0) as i64,
                    _ => unreachable!(),
                }
                ed.story.upsert_treatment(picked, |tr| {
                    tr.pivot = Some(center_pivot());
                    tr.offset = Some([Length::em(offset_em[0]), Length::em(offset_em[1])]);
                    tr.transform = Some(transform);
                    tr.order = Some(order);
                }).map_err(|_| invalid())?
            }
            _ => return Err(invalid()),
        };
        let _ = self.queue_text_edit((target_layer, item), next, ed.frame, ed.placement, mode, true)?;
        Ok(())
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
