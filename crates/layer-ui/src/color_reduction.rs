use super::*;
use super::effects::{PropertyControl, PropertyKind};
use layer_core::EffectValue;
use std::sync::Arc;
use layer_core::color::{ColorReduction, TwoTone, TwoToneColors};

const COLORS: [(TwoToneColors, MessageId); 3] = [
    (TwoToneColors::BlackWhite, MessageId::RESOURCES_FILTER_BLACK_WHITE),
    (TwoToneColors::Black, MessageId::RESOURCES_ILLUSTRATION_BLACK),
    (TwoToneColors::White, MessageId::RESOURCES_ILLUSTRATION_WHITE),
];

pub(super) fn label(reduction: Option<ColorReduction>, l: &Localizer) -> Arc<str> {
    l.text(match reduction {
        None => MessageId::RESOURCES_LAYER_COLOR_FULL,
        Some(ColorReduction::Grayscale) => MessageId::RESOURCES_LAYER_COLOR_GRAY,
        Some(ColorReduction::TwoTone(_)) => MessageId::RESOURCES_LAYER_COLOR_TWO_TONE,
    })
}

pub(super) fn controls(reduction: Option<ColorReduction>, l: &Localizer) -> Vec<PropertyControl> {
    let default = TwoTone::default();
    let modes = [None, Some(ColorReduction::Grayscale), Some(ColorReduction::TwoTone(default))];
    let choice = |key, name, options: Vec<Arc<str>>, value| PropertyControl::new(key, &l.text(name), PropertyKind::Choice { options: options.into() }, EffectValue::Choice(value), EffectValue::Choice(0));
    let mode = match reduction { None => 0, Some(ColorReduction::Grayscale) => 1, Some(ColorReduction::TwoTone(_)) => 2 };
    let mut controls = vec![choice("color_mode", MessageId::RESOURCES_LAYER_COLOR_MODE, modes.map(|mode| label(mode, l)).into(), mode)];
    if let Some(ColorReduction::TwoTone(tones)) = reduction {
        for (key, name, value, default) in [
            ("color_threshold", MessageId::RESOURCES_LAYER_COLOR_THRESHOLD, tones.threshold, default.threshold),
            ("alpha_threshold", MessageId::RESOURCES_ILLUSTRATION_ALPHA_THRESHOLD, tones.alpha_threshold, default.alpha_threshold),
        ] {
            let numeric = NumericControl { default_value: Some(default.into()), ..NumericControl::percent() };
            controls.push(PropertyControl::new(key, &l.text(name), PropertyKind::Number { numeric }, EffectValue::Number(value), EffectValue::Number(default)));
        }
        controls.push(choice("two_tone_colors", MessageId::RESOURCES_ILLUSTRATION_COLORS, COLORS.map(|(_, name)| l.text(name)).into(),
            COLORS.iter().position(|(colors, _)| *colors == tones.colors).unwrap() as u32));
    }
    controls
}

pub(super) fn edited(reduction: Option<ColorReduction>, key: &str, value: &EffectValue) -> Option<Option<ColorReduction>> {
    let edited = match (key, value, reduction) {
        ("color_mode", EffectValue::Choice(0), _) => return Some(None),
        ("color_mode", EffectValue::Choice(1), _) => ColorReduction::Grayscale,
        ("color_mode", EffectValue::Choice(2), Some(ColorReduction::TwoTone(tones))) => ColorReduction::TwoTone(tones),
        ("color_mode", EffectValue::Choice(2), _) => ColorReduction::TwoTone(TwoTone::default()),
        ("color_threshold", EffectValue::Number(threshold), Some(ColorReduction::TwoTone(tones))) => ColorReduction::TwoTone(TwoTone { threshold: *threshold, ..tones }),
        ("alpha_threshold", EffectValue::Number(alpha_threshold), Some(ColorReduction::TwoTone(tones))) => ColorReduction::TwoTone(TwoTone { alpha_threshold: *alpha_threshold, ..tones }),
        ("two_tone_colors", EffectValue::Choice(index), Some(ColorReduction::TwoTone(tones))) => ColorReduction::TwoTone(TwoTone { colors: COLORS.get(*index as usize)?.0, ..tones }),
        _ => return None,
    };
    edited.validate().ok()?;
    Some(Some(edited))
}
