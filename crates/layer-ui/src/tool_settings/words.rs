use super::*;
use crate::PenInput::{self, Pressure, Speed, Tilt, Twist};
use layer_core::{ResponseChannel as Curve, recipe::{self, Engine, table::{self, Kind, Setting, Value}}};
use std::{cell::OnceCell, collections::HashMap, sync::LazyLock};

type Word = (&'static str, MessageId, MessageId);

pub(crate) const FOLLOWS_SHARED: f32 = -1.0;

const NUMBERS: &[(SettingHome, &[Word])] = &[
    (SettingHome::Tip, &[
        ("height_jitter", MessageId::BRUSH_SETTINGS_HEIGHT_VARIATION, MessageId::TOOL_SETTING_ABOUT_HEIGHT_VARIATION),
        ("width_jitter", MessageId::BRUSH_SETTINGS_WIDTH_VARIATION, MessageId::TOOL_SETTING_ABOUT_WIDTH_VARIATION),
        ("min_size", MessageId::BRUSH_SETTINGS_MINIMUM_SIZE, MessageId::TOOL_SETTING_ABOUT_MINIMUM_SIZE),
        ("max_size", MessageId::BRUSH_SETTINGS_MAXIMUM_SIZE, MessageId::TOOL_SETTING_ABOUT_MAXIMUM_SIZE),
    ]),
    (SettingHome::Stroke, &[("run_out", MessageId::BRUSH_SETTINGS_FALL_OFF, MessageId::TOOL_SETTING_ABOUT_RUN_OUT)]),
    (SettingHome::Smoothing, &[
        ("motion_filter", MessageId::BRUSH_SETTINGS_MOTION_FILTERING, MessageId::TOOL_SETTING_ABOUT_MOTION_FILTERING),
        ("motion_filter_expression", MessageId::BRUSH_SETTINGS_MOTION_EXPRESSION, MessageId::TOOL_SETTING_ABOUT_MOTION_EXPRESSION),
        ("stabilization", MessageId::BRUSH_SETTINGS_STABILIZATION, MessageId::TOOL_SETTING_ABOUT_STABILIZATION),
        ("pen_taper_start", MessageId::TOOL_SETTING_TAPER_START, MessageId::TOOL_SETTING_ABOUT_TAPER_START),
        ("pen_taper_end", MessageId::TOOL_SETTING_TAPER_END, MessageId::TOOL_SETTING_ABOUT_TAPER_END),
        ("pen_taper_size", MessageId::BRUSH_SETTINGS_THIN_ENDS, MessageId::TOOL_SETTING_ABOUT_THIN_ENDS),
        ("pen_taper_opacity", MessageId::BRUSH_SETTINGS_FADE_ENDS, MessageId::TOOL_SETTING_ABOUT_FADE_ENDS),
        ("pen_taper_shape", MessageId::BRUSH_SETTINGS_BLUNTNESS, MessageId::TOOL_SETTING_ABOUT_BLUNTNESS),
        ("taper_pressure", MessageId::BRUSH_SETTINGS_EASE_PRESSURE, MessageId::TOOL_SETTING_ABOUT_EASE_PRESSURE),
        ("touch_taper_start", MessageId::TOOL_SETTING_TAPER_START, MessageId::TOOL_SETTING_ABOUT_TAPER_START),
        ("touch_taper_end", MessageId::TOOL_SETTING_TAPER_END, MessageId::TOOL_SETTING_ABOUT_TAPER_END),
        ("touch_taper_size", MessageId::BRUSH_SETTINGS_THIN_ENDS, MessageId::TOOL_SETTING_ABOUT_THIN_ENDS),
        ("touch_taper_opacity", MessageId::BRUSH_SETTINGS_FADE_ENDS, MessageId::TOOL_SETTING_ABOUT_FADE_ENDS),
        ("touch_taper_shape", MessageId::BRUSH_SETTINGS_BLUNTNESS, MessageId::TOOL_SETTING_ABOUT_BLUNTNESS),
    ]),
    (SettingHome::Texture, &[
        ("grain_depth_min", MessageId::BRUSH_SETTINGS_MINIMUM_TEXTURE_STRENGTH, MessageId::TOOL_SETTING_ABOUT_MINIMUM_TEXTURE_STRENGTH),
        ("grain_depth_jitter", MessageId::BRUSH_SETTINGS_TEXTURE_STRENGTH_VARIATION, MessageId::TOOL_SETTING_ABOUT_TEXTURE_STRENGTH_VARIATION),
        ("grain_movement", MessageId::BRUSH_SETTINGS_TEXTURE_MOVEMENT, MessageId::TOOL_SETTING_ABOUT_TEXTURE_MOVEMENT),
        ("grain_zoom", MessageId::BRUSH_SETTINGS_TEXTURE_GROWS, MessageId::TOOL_SETTING_ABOUT_GRAIN_GROWS),
    ]),
    (SettingHome::Blending, &[
        ("min_opacity", MessageId::BRUSH_SETTINGS_MINIMUM_OPACITY, MessageId::TOOL_SETTING_ABOUT_MINIMUM_OPACITY),
        ("max_opacity", MessageId::BRUSH_SETTINGS_MAXIMUM_OPACITY, MessageId::TOOL_SETTING_ABOUT_MAXIMUM_OPACITY),
        ("bleed_by_pressure", MessageId::BRUSH_SETTINGS_BLEED, MessageId::TOOL_SETTING_ABOUT_BLEED),
    ]),
    (SettingHome::Color, &[
        ("stamp_darkness_jitter", MessageId::BRUSH_SETTINGS_DARKNESS_VARIATION, MessageId::TOOL_SETTING_ABOUT_DARKNESS_VARIATION),
        ("stroke_darkness_jitter", MessageId::BRUSH_SETTINGS_STROKE_DARKNESS_VARIATION, MessageId::TOOL_SETTING_ABOUT_STROKE_DARKNESS_VARIATION),
    ]),
    (SettingHome::Pen, &[
        ("pressure_lag", MessageId::BRUSH_SETTINGS_PEN_DELAY_OTHERS, MessageId::TOOL_SETTING_ABOUT_PEN_DELAY_OTHERS),
        ("finger_pressure", MessageId::BRUSH_SETTINGS_FINGER_PRESSURE, MessageId::TOOL_SETTING_ABOUT_FINGER_PRESSURE),
        ("finger_pressure_erasing", MessageId::BRUSH_SETTINGS_FINGER_PRESSURE_ERASING, MessageId::TOOL_SETTING_ABOUT_FINGER_PRESSURE_ERASING),
        ("tilt_start", MessageId::BRUSH_SETTINGS_PEN_TILT_STARTS, MessageId::TOOL_SETTING_ABOUT_PEN_TILT_STARTS),
    ]),
];

macro_rules! switches {
    ($($id:literal $home:ident $label:ident $about:ident;)+) => {
        &[$((ChoiceSetting {
            id: $id, label: MessageId::$label, home: SettingHome::$home, toggle: true, options: Vec::new,
            applicable: if matches!(SettingHome::$home, SettingHome::Texture) { textured } else { BrushSnapshot::is_stamp },
            get: |b| value(b, $id) as u8, set: |b, v| set(b, $id, f32::from(v)),
        }, MessageId::$about)),+]
    };
}

const SWITCHES: &[(ChoiceSetting, MessageId)] = switches![
    "older_tip_filter" Tip BRUSH_SETTINGS_CRISP_SMALL_TIPS TOOL_SETTING_ABOUT_CRISP_SMALL_TIPS;
    "twist_from_start" Tip BRUSH_SETTINGS_PEN_FROM_FIRST_TOUCH TOOL_SETTING_ABOUT_PEN_FROM_FIRST_TOUCH;
    "tight_spacing" Stroke BRUSH_SETTINGS_TIGHT_SPACING TOOL_SETTING_ABOUT_TIGHT_SPACING;
    "count_with_tilt" Stroke BRUSH_SETTINGS_PEN_ONLY_WHEN_TILTED TOOL_SETTING_ABOUT_PEN_ONLY_WHEN_TILTED;
    "scatter_along_with_tilt" Stroke BRUSH_SETTINGS_PEN_ONLY_WHEN_TILTED TOOL_SETTING_ABOUT_PEN_ONLY_WHEN_TILTED;
    "scatter_across_with_tilt" Stroke BRUSH_SETTINGS_PEN_ONLY_WHEN_TILTED TOOL_SETTING_ABOUT_PEN_ONLY_WHEN_TILTED;
    "taper_while_drawing" Smoothing BRUSH_SETTINGS_SHOW_END_WHILE_DRAWING TOOL_SETTING_ABOUT_SHOW_END_WHILE_DRAWING;
    "grain_with_screen" Texture BRUSH_SETTINGS_TURN_WITH_VIEW TOOL_SETTING_ABOUT_TURN_WITH_VIEW;
    "sharp_grain" Texture BRUSH_SETTINGS_SHARP_TEXTURE TOOL_SETTING_ABOUT_SHARP_TEXTURE;
    "grain_depth_with_tilt" Texture BRUSH_SETTINGS_PEN_WEAKEN_WITH_TILT TOOL_SETTING_ABOUT_PEN_WEAKEN_WITH_TILT;
    "alpha_cutoff_mode" Blending BRUSH_SETTINGS_HARD_THRESHOLD TOOL_SETTING_ABOUT_HARD_THRESHOLD;
    "recursive_mixing" Blending BRUSH_SETTINGS_MIX_WITHIN_STROKE TOOL_SETTING_ABOUT_MIX_WITHIN_STROKE;
    "light_blending" Blending BRUSH_SETTINGS_BLEND_AS_LIGHT TOOL_SETTING_ABOUT_BLEND_AS_LIGHT;
    "stamp_hue_jitter_with_tilt" Color BRUSH_SETTINGS_PEN_VARY_WITH_TILT TOOL_SETTING_ABOUT_PEN_VARY_WITH_TILT;
    "stamp_saturation_jitter_with_tilt" Color BRUSH_SETTINGS_PEN_VARY_WITH_TILT TOOL_SETTING_ABOUT_PEN_VARY_WITH_TILT;
    "stamp_lightness_jitter_with_tilt" Color BRUSH_SETTINGS_PEN_VARY_WITH_TILT TOOL_SETTING_ABOUT_PEN_VARY_WITH_TILT;
    "stamp_secondary_jitter_with_tilt" Color BRUSH_SETTINGS_PEN_VARY_WITH_TILT TOOL_SETTING_ABOUT_PEN_VARY_WITH_TILT;
    "stamp_darkness_jitter_with_tilt" Color BRUSH_SETTINGS_PEN_VARY_WITH_TILT TOOL_SETTING_ABOUT_PEN_VARY_WITH_TILT;
];

const MENUS: &[(ChoiceSetting, MessageId)] = &[
    (ChoiceSetting {
        id: "taper_by_length", label: MessageId::BRUSH_SETTINGS_MEASURE_BY, home: SettingHome::Smoothing, toggle: false, applicable: BrushSnapshot::is_stamp,
        options: || vec![(0, MessageId::BRUSH_SETTINGS_MEASURE_TIME), (1, MessageId::BRUSH_SETTINGS_MEASURE_LENGTH)],
        get: |b| value(b, "taper_by_length") as u8, set: |b, v| set(b, "taper_by_length", f32::from(v)),
    }, MessageId::TOOL_SETTING_ABOUT_MEASURE_BY),
    (ChoiceSetting {
        id: "burnt_edge_blend", label: MessageId::BRUSH_SETTINGS_BURNT_EDGE_MODE, home: SettingHome::Blending, toggle: false, applicable: BrushSnapshot::is_stamp,
        options: blend_options,
        get: |b| b.options.as_ref().and_then(|options| options.burnt_edge_blend).unwrap_or(BrushBlendMode::Multiply) as u8,
        set: |b, v| BrushBlendMode::from_u8(v).map(|mode| Arc::make_mut(b.options.get_or_insert_default()).burnt_edge_blend = Some(mode)).is_some(),
    }, MessageId::TOOL_SETTING_ABOUT_BURNT_EDGE_MODE),
];

macro_rules! style {
    ($($id:literal $($field:ident).+ = $law:ident $plain:ident $procreate:ident;)+) => {
        &[$((ChoiceSetting {
            id: $id, label: MessageId::BRUSH_SETTINGS_TYPE_STAMP_PROCREATE, home: SettingHome::Tip, toggle: true, applicable: BrushSnapshot::is_stamp, options: Vec::new,
            get: |b| u8::from(b.$($field).+ == layer_core::$law::$procreate),
            set: |b, v| { b.$($field).+ = if v == 1 { layer_core::$law::$procreate } else { layer_core::$law::$plain }; true },
        }, MessageId::BRUSH_SETTINGS_TYPE_ABOUT_STAMP_PROCREATE)),+]
    };
}

const PROCREATE_STYLE: &[(ChoiceSetting, MessageId)] = style![
    "curve_evaluator" curve_evaluator = CurveEvaluator CapyResponse NaturalTable;
    "input_filter" stabilization.filter = InputFilter Causal Ordered;
    "count_law" shape.count_law = CountLaw InclusiveRange GatedExcess;
    "amplitude_law" shape.amplitude_law = AmplitudeLaw Symmetric OneSided;
    "angle_law" shape.angle_law = AngleLaw FollowRegister Simultaneous;
];

pub(crate) fn is_procreate_style(brush: &BrushSnapshot) -> bool { PROCREATE_STYLE.iter().all(|(law, _)| law.value(brush) == 1) }

pub(crate) fn set_style(brush: &mut BrushSnapshot, procreate: bool) { for (law, _) in PROCREATE_STYLE { (law.set)(brush, u8::from(procreate)); } }

pub(crate) fn style_values(procreate: bool) -> impl Iterator<Item = (String, f32)> {
    PROCREATE_STYLE.iter().map(move |(law, _)| (law.id.to_owned(), f32::from(u8::from(procreate))))
}

pub(crate) fn style_changed(brush: &BrushSnapshot, defaults: &BrushSnapshot) -> bool {
    PROCREATE_STYLE.iter().any(|(law, _)| law.value(brush) != law.value(defaults))
}

pub(crate) fn style_chosen(values: &BTreeMap<String, f32>, brush: &BrushSnapshot) -> Option<bool> {
    let chosen = values.get("curve_evaluator").map(|value| *value == 1.0)?;
    let all = PROCREATE_STYLE.iter().all(|(law, _)| values.get(law.id).map_or(law.value(brush) == 1, |value| *value == 1.0) == chosen);
    (all && brush.is_stamp() && recipe::is_procreate(brush) != chosen).then_some(chosen)
}

pub(crate) fn natural_in(values: &BTreeMap<String, f32>, saved: [bool; 2]) -> [bool; 2] {
    values.get("curve_evaluator").map_or(saved, |value| [*value == 1.0; 2])
}

const RULED_IN_BOTH: [BrushTarget; 3] = [BrushTarget::Pull, BrushTarget::Hardness, BrushTarget::Deposit];

fn same_amount(target: BrushTarget, sensor: BrushSensor) -> bool {
    use {BrushSensor as By, BrushTarget::*};
    matches!((target, sensor), (Diameter | Opacity | Flow, By::Pressure) | (Opacity, By::Random) | (Rotation, By::StrokeRandom)
        | (Hue | Saturation | Lightness | SecondaryColor, By::TiltMagnitude))
}

pub(crate) fn rule_in_both(rule: &BrushMapping) -> Option<BrushMapping> {
    if RULED_IN_BOTH.contains(&rule.target) { return Some(rule.clone()); }
    let combine = if additive_scale(rule.target).is_some() { BrushCombine::Add } else { BrushCombine::Multiply };
    let whole = (rule.input_min, rule.input_max) == rule.sensor.natural_range() && rule.when().is_empty() && rule.scale().is_none();
    (same_amount(rule.target, rule.sensor) && rule.combine == combine && whole).then(|| BrushMapping { curve: BrushCurve::LINEAR, rule: None, ..rule.clone() })
}

pub(crate) fn offered_in(procreate: bool, id: &str, value: u8) -> bool {
    procreate || match super::own_setting(id).unwrap_or(id) {
        "grain_mode" => ![GrainBlendMode::LinearBurn as u8, GrainBlendMode::Divide as u8].contains(&value),
        "overlap" => value != BrushAccumulation::Capped as u8,
        _ => true,
    }
}

pub(crate) fn stays_in(procreate: bool, id: &str) -> bool {
    if let Some(entry) = dynamic(id) { return RULED_IN_BOTH.contains(&entry.target) || entry.place == 0 && same_amount(entry.target, entry.sensor); }
    !is_style(id) && fact(id).is_none_or(|fact| if procreate { !fact.idle_on_procreate } else { !fact.word })
}

pub(super) fn choices() -> impl Iterator<Item = &'static (ChoiceSetting, MessageId)> { SWITCHES.iter().chain(MENUS).chain(PROCREATE_STYLE) }

struct PenWords {
    setting: &'static str,
    group: Option<MessageId>,
    input: Option<PenInput>,
    amount: Option<&'static str>,
    curve: Option<Curve>,
    more: &'static [&'static str],
}

impl PenWords {
    fn parts(&self) -> impl Iterator<Item = &'static str> + use<> { self.amount.into_iter().chain(self.more.iter().copied()) }
    fn fixed(&self) -> Option<&'static FixedChange> { self.input.is_none().then(|| fixed_change(self.more[0]))? }
    fn paints(&self, brush: &BrushSnapshot) -> bool {
        if let Some(change) = self.fixed() { return offers_fixed(brush, change.target); }
        if self.setting == POINT_SHAPE { return point_corner(brush).is_some(); }
        recipe::is_procreate(brush) || brush.options.is_some() && self.parts().any(|part| in_effect(part, brush))
    }
}

#[derive(Clone, Copy)]
pub(crate) struct PenPart {
    tip: crate::TipTarget,
    words: &'static PenWords,
}

impl PenPart {
    pub fn input(self) -> Option<PenInput> { self.words.input }
    pub fn heading(self, localizer: &Localizer) -> Option<Arc<str>> {
        let name = localizer.text(self.words.input?.label());
        Some(self.words.group.map_or_else(|| name.clone(), |group| grouped(&localizer.text(group), &name, localizer)))
    }
    pub fn curve(self) -> Option<crate::BrushCurveKey> { crate::BrushCurveKey::of_channel(self.tip, self.words.curve?) }
    pub fn more(self) -> impl Iterator<Item = &'static str> { self.words.more.iter().filter_map(move |id| on_tip(self.tip, id)) }
    pub fn parts(self) -> impl Iterator<Item = &'static str> { self.words.amount.and_then(|id| on_tip(self.tip, id)).into_iter().chain(self.more()) }
    pub fn curve_blocked(self, brush: &BrushSnapshot) -> Option<Blocked> {
        let (words, brush) = (self.words, part(brush, self.tip)?);
        let through = words.curve.is_some_and(Curve::is_through) || words.group == Some(MessageId::BRUSH_SETTINGS_SECTION_COLOR);
        if through { return (!answers_to(words, brush)).then(|| self.by_pen()).flatten(); }
        (!varies(words.setting, brush)).then(|| above_least(words.setting)).flatten()
    }
    pub fn blocked(self, id: &str, brush: &BrushSnapshot) -> Option<Blocked> {
        let (words, brush) = (self.words, part(brush, self.tip)?);
        if let Some(change) = words.fixed() { return fixed_blocked(change, tip_of(id).1, brush); }
        match tip_of(id).1 {
            "roundness_upright" => None,
            "twist_from_start" => (brush.shape.follow_twist <= 0.5).then_some(Blocked::Above(label("follow_twist")?, "50 %")),
            id if id.ends_with(WITH_TILT) => (!varies(words.setting, brush)).then(|| above_least(words.setting)).flatten(),
            id if words.amount == Some(id) => None,
            _ => (!answers_to(words, brush)).then(|| self.by_pen()).flatten(),
        }
    }
    fn by_pen(self) -> Option<Blocked> { Some(Blocked::ByPen(self.words.input?, label(on_tip(self.tip, self.words.setting)?)?)) }
}

macro_rules! maybe {
    () => { None };
    ($value:expr) => { Some($value) };
}

macro_rules! pen_words {
    ($($setting:literal $input:ident $(= $amount:literal)? $(~ $curve:ident)? [$($more:literal),*];)+) => {
        &[$(PenWords { setting: $setting, group: None, input: Some($input), amount: maybe!($($amount)?), curve: maybe!($(Curve::$curve)?), more: &[$($more),*] }),+]
    };
}

macro_rules! color_words {
    ($($color:literal $setting:literal $shift:ident $jitter:ident;)+) => {
        &[$(
            PenWords { setting: $setting, group: Some(MessageId::BRUSH_SETTINGS_SECTION_COLOR), input: Some(Pressure), amount: None, curve: Some(Curve::$shift), more: &[] },
            PenWords { setting: $setting, group: Some(MessageId::BRUSH_SETTINGS_SECTION_COLOR), input: Some(Tilt), amount: None, curve: None, more: &[concat!($color, "_tilt_start")] },
            PenWords { setting: $setting, group: Some(MessageId::RESOURCES_PARAMETER_VARIATION), input: Some(Pressure), amount: None, curve: Some(Curve::$jitter), more: &[] },
            PenWords { setting: $setting, group: Some(MessageId::RESOURCES_PARAMETER_VARIATION), input: Some(Tilt), amount: None, curve: None,
                more: &[concat!($setting, "_with_tilt"), concat!($setting, "_tilt_start")] },
        )+]
    };
}

const PEN_WORDS: &[PenWords] = pen_words![
    "size" Pressure ~ PressureSize ["size_pressure_lag"];
    "size" Tilt = "size_by_tilt" ["size_tilt_start", "tilt_compression"];
    "size_jitter" Pressure ~ SizeJitter [];
    "roundness" Pressure = "roundness_by_pressure" ~ ShapeRoundness ["roundness_pressure_lag"];
    "roundness" Tilt = "roundness_by_tilt" ["roundness_upright", "roundness_tilt_start"];
    "height_jitter" Pressure ~ ShapeRoundnessVerticalJitter [];
    "width_jitter" Pressure ~ ShapeRoundnessHorizontalJitter [];
    "angle" Twist ["twist_from_start"];
    "rotation_jitter" Pressure ~ ShapeScatter [];
    "tilt_gradation" Tilt ["tilt_gradation_tilt_start"];
    "flow" Pressure ~ TransferModulation [];
    "spacing" Speed = "spacing_by_speed" [];
    "spacing_jitter" Pressure ~ PlotSpacingJitter [];
    "scatter_across" Pressure ~ PlotJitter [];
    "scatter_across" Tilt ["scatter_across_with_tilt", "scatter_across_tilt_start"];
    "scatter_along" Pressure ~ PlotJitterLongitudinal [];
    "scatter_along" Tilt ["scatter_along_with_tilt", "scatter_along_tilt_start"];
    "count" Pressure ~ StampCount [];
    "count" Tilt ["count_with_tilt", "count_tilt_start"];
    "count_jitter" Pressure ~ StampCountJitter [];
    "grain_depth" Pressure ~ GrainDepth [];
    "grain_depth" Tilt ["grain_depth_with_tilt", "grain_depth_tilt_start"];
    "grain_depth_jitter" Pressure ~ GrainDepthJitter [];
    "grain_scale" Pressure ~ GrainScale [];
    "grain_movement" Pressure ~ GrainMovement [];
    "grain_zoom" Pressure ~ GrainZoom [];
    "opacity" Pressure ~ PressureOpacity ["opacity_pressure_lag"];
    "opacity" Tilt ["opacity_tilt_start"];
    "opacity@random" Pressure ~ OpacityJitter [];
    "bleed_by_pressure" Pressure ~ Bleed ["bleed_pressure_lag"];
    "bleed_by_pressure" Tilt = "bleed_by_tilt" ["bleed_tilt_start"];
    "pull" Pressure ~ WetPull [];
    "stamp_darkness_jitter" Pressure ~ DarknessJitter [];
    "stamp_darkness_jitter" Tilt ["stamp_darkness_jitter_with_tilt", "stamp_darkness_jitter_tilt_start"];
];

const COLOR_WORDS: &[PenWords] = color_words![
    "hue" "stamp_hue_jitter" Hue HueJitter;
    "saturation" "stamp_saturation_jitter" Saturation SaturationJitter;
    "lightness" "stamp_lightness_jitter" Brightness LightnessJitter;
    "second_color" "stamp_secondary_jitter" SecondaryColor SecondaryColorJitter;
];

static FIXED_WORDS: LazyLock<Vec<PenWords>> = LazyLock::new(|| {
    static POINT_IDS: LazyLock<Vec<&str>> = LazyLock::new(|| POINT_DEFINITIONS.iter().map(|own| own.id).collect());
    FIXED_CHANGES.iter().map(|change| (change.setting, &change.parts[..])).chain([(POINT_SHAPE, &POINT_IDS[..])])
        .map(|(setting, more)| PenWords { setting, group: None, input: None, amount: None, curve: None, more }).collect()
});

fn pen_words() -> impl Iterator<Item = &'static PenWords> { FIXED_WORDS.iter().chain(PEN_WORDS).chain(COLOR_WORDS) }

fn part_text(id: &str, input: PenInput) -> (MessageId, MessageId) {
    match id {
        "tilt_compression" => (MessageId::BRUSH_SETTINGS_PEN_TILT_COMPRESSION, MessageId::TOOL_SETTING_ABOUT_PEN_TILT_COMPRESSION),
        "roundness_upright" => (MessageId::BRUSH_SETTINGS_PEN_UPRIGHT, MessageId::TOOL_SETTING_ABOUT_PEN_UPRIGHT),
        id if id.ends_with("_pressure_lag") => (MessageId::BRUSH_SETTINGS_PEN_DELAY, MessageId::TOOL_SETTING_ABOUT_PEN_DELAY),
        id if id.ends_with(TILT_START) => (MessageId::BRUSH_SETTINGS_PEN_TILT_STARTS, MessageId::TOOL_SETTING_ABOUT_PEN_TILT_STARTS),
        _ => (input.label(), input.about()),
    }
}

pub(crate) fn grouped(group: &str, name: &str, localizer: &Localizer) -> Arc<str> {
    let mut args = crate::localization::FluentArgs::new();
    args.set("group", group.to_string());
    args.set("name", name.to_string());
    localizer.format(MessageId::BRUSH_SETTINGS_GROUPED, &args).into()
}

pub(super) fn own_label(id: &str, name: &str, localizer: &Localizer) -> Option<Arc<str>> {
    let (id, groups) = (tip_of(id).1, [("pen_taper_", MessageId::BRUSH_SETTINGS_TAPER_PEN), ("touch_taper_", MessageId::BRUSH_SETTINGS_TAPER_TOUCH)]);
    groups.into_iter().find(|(ends, _)| id.starts_with(ends)).map(|(_, group)| grouped(&localizer.text(group), name, localizer))
}

fn answers_to(words: &PenWords, brush: &BrushSnapshot) -> bool {
    let changes = |id: &str| super::value(brush, id).is_some_and(|value| value != 0.0);
    match (words.setting, words.input) {
        ("tilt_gradation", _) | ("bleed_by_pressure", Some(Pressure)) => changes(words.setting),
        ("roundness", Some(Tilt)) if value(brush, "roundness_upright") != 1.0 => true,
        (setting, Some(input)) => match words.more.iter().find(|id| id.ends_with(WITH_TILT)) {
            Some(gate) => choice(gate).is_some_and(|gate| gate.value(brush) == 1),
            None => words.amount.is_some_and(changes) || dynamics_by(setting, input).any(|entry| changes(entry.id)),
        },
        (_, None) => true,
    }
}

fn varies(setting: &str, brush: &BrushSnapshot) -> bool {
    let least = if setting == "count" { 1.0 } else { 0.0 };
    super::value(brush, setting).is_some_and(|value| value > least)
}

fn label(setting: &str) -> Option<MessageId> { super::definition(setting).map(|d| d.label) }

fn above_least(setting: &str) -> Option<Blocked> { Some(Blocked::Above(label(setting)?, if setting == "count" { "1" } else { "0 %" })) }

const TILT_START: &str = "_tilt_start";
const WITH_TILT: &str = "_with_tilt";

static WORDS: LazyLock<Vec<(Definition, MessageId)>> = LazyLock::new(|| {
    let defined = |id, label, home: SettingHome, about| {
        let word = table::procreate_setting(id)?;
        let Value::Number(neutral) = word.default else { return (word.kind() == Kind::Number).then(|| (definition(word, label, home, FOLLOWS_SHARED), about)) };
        Some((definition(word, label, home, if id == INVERTED { 1.0 - neutral as f32 } else { neutral as f32 }), about))
    };
    let rows = NUMBERS.iter().flat_map(|&(home, words)| words.iter().map(move |&(id, label, about)| (id, label, home, about)));
    let parts = pen_words().filter_map(|words| Some((words, words.input?))).flat_map(|(words, input)| words.amount.iter().chain(words.more).map(move |&id| {
        let (label, about) = part_text(id, input);
        let row = NUMBERS.iter().find(|(_, rows)| rows.iter().any(|row| row.0 == words.setting)).map(|(home, _)| *home);
        let home = row.or_else(|| OWN_DEFINITIONS.iter().find(|d| d.id == words.setting).map(|d| d.home)).unwrap_or(SettingHome::Pen);
        (id, label, home, about)
    }));
    rows.chain(parts).filter_map(|(id, label, home, about)| defined(id, label, home, about)).collect()
});

pub(crate) const SHARED_TILT_START: &str = "tilt_start";
const INVERTED: &str = "grain_zoom";

fn definition(word: &'static Setting, label: MessageId, home: SettingHome, neutral: f32) -> Definition {
    Definition { id: word.id, label, home, heading: Some(home.heading()), numeric: NumericControl::percent, access: Access::Word(word), editor_only: true, neutral: Some(neutral) }
}

pub(super) fn definitions() -> impl Iterator<Item = &'static Definition> { WORDS.iter().map(|(definition, _)| definition) }

pub(super) fn about(id: &str) -> Option<MessageId> {
    WORDS.iter().map(|(word, about)| (word.id, *about)).chain(choices().map(|(choice, about)| (choice.id, *about))).find(|word| word.0 == id).map(|word| word.1)
}

pub(super) fn read(probe: &mut BrushSnapshot, word: &Setting) -> f32 {
    match word.read(probe) {
        Some(Value::Number(value)) if word.id == INVERTED => (1.0 - value) as f32,
        Some(Value::Number(value)) => value as f32,
        Some(Value::Switch(on)) => f32::from(u8::from(on)),
        _ => FOLLOWS_SHARED,
    }
}

pub(super) fn write(brush: &mut BrushSnapshot, word: &Setting, value: f32) {
    if read(&mut brush.clone(), word) == value { return; }
    word.write(brush, match word.kind() {
        Kind::Switch => Value::Switch(value == 1.0),
        _ if follows_shared(word.id, value) => table::FOLLOWS_TILT_START,
        _ if word.id == INVERTED => Value::Number(1.0 - f64::from(value)),
        _ => Value::Number(f64::from(value)),
    });
}

fn word(id: &str) -> Option<&'static Setting> { table::procreate_setting(if id == "alpha_cutoff_mode" { "hard_threshold" } else { id }) }

fn value(brush: &BrushSnapshot, id: &str) -> f32 { word(id).map_or(0.0, |word| read(&mut brush.clone(), word)) }

fn set(brush: &mut BrushSnapshot, id: &str, value: f32) -> bool { word(id).map(|word| write(brush, word, value)).is_some() }

pub(crate) fn can_follow_shared(id: &str) -> bool { id.ends_with(TILT_START) }

pub(crate) fn follows_shared(id: &str, value: f32) -> bool { value == FOLLOWS_SHARED && can_follow_shared(id) }

pub(super) fn numeric(word: &Setting, brush: &BrushSnapshot) -> NumericControl {
    let range = |control: NumericControl| NumericControl { min: word.min, soft_min: word.min.max(control.soft_min.min(word.min)), max: word.max, ..control };
    match word.id {
        "min_size" | "max_size" => NumericControl { min: word.min, max: word.max, ..NumericControl::brush_size() },
        id if id.ends_with("_taper_start") || id.ends_with("_taper_end") => {
            let (scale, unit) = if value(brush, "taper_by_length") == 1.0 { (512.0, "px") } else { (250.0 / 3.0, "ms") };
            NumericControl { scale, unit: unit.into(), digits: 0, ..NumericControl::percent() }
        }
        _ => range(NumericControl::percent()),
    }
}

struct Fact {
    part: Option<&'static PenWords>,
    parts: Vec<&'static PenWords>,
    style: bool,
    word: bool,
    plain: Option<f32>,
    idle_on_procreate: bool,
}

static FACTS: LazyLock<HashMap<&'static str, Fact>> = LazyLock::new(|| {
    let plain = BrushSnapshot::default();
    let fact = |id| {
        let (definition, choice) = (definitions().find(|word| word.id == id), choices().find(|(choice, _)| choice.id == id).map(|(choice, _)| choice));
        let style = PROCREATE_STYLE.iter().any(|(law, _)| law.id == id);
        let stored = if id == "grain_spread_with_pressure" { "grain_texture_width" } else { id };
        let own = definition.is_some() || choice.is_some();
        Fact {
            part: pen_words().find(|words| words.parts().any(|part| part == id)),
            parts: pen_words().filter(|words| words.setting == id).collect(),
            style, word: own && !style,
            plain: definition.and_then(|word| word.get(&plain)).or_else(|| choice.map(|choice| f32::from((choice.get)(&plain)))),
            idle_on_procreate: !own && match dynamic(id) {
                Some(entry) => !table::procreate_takes(entry.target, entry.sensor),
                None => fixed_change(id).is_some() || table::setting_on(Engine::Stamp, stored).is_some() && table::setting_on(Engine::Procreate, stored).is_none(),
            },
        }
    };
    every_id().filter(|id| own_setting(id).is_none()).map(|id| (id, fact(id))).collect()
});

fn fact(id: &str) -> Option<&'static Fact> { FACTS.get(tip_of(id).1) }

pub(crate) fn part_of(id: &str) -> Option<PenPart> { Some(PenPart { tip: tip_of(id).0, words: fact(id)?.part? }) }

pub(crate) fn is_style(id: &str) -> bool { fact(id).is_some_and(|fact| fact.style) }

pub(crate) fn is_row(id: &str) -> bool { fact(id).is_none_or(|fact| fact.part.is_none() && !fact.style) }

pub(super) fn part_base(id: &str) -> Option<&'static str> { part_of(id).and_then(|part| on_tip(part.tip, part.words.setting)) }

pub(crate) fn parts_of(setting: &str) -> impl Iterator<Item = PenPart> + use<> {
    let tip = tip_of(setting).0;
    fact(setting).into_iter().flat_map(|fact| &fact.parts).map(move |&words| PenPart { tip, words })
}

pub(crate) fn pen_parts(brush: &BrushSnapshot, setting: &str) -> impl Iterator<Item = PenPart> {
    parts_of(setting).filter(|part| super::part(brush, part.tip).is_some_and(|brush| part.words.paints(brush)))
}

pub(crate) fn amount_by(brush: &BrushSnapshot, setting: &str, input: PenInput) -> Option<&'static str> {
    static AMOUNTS: LazyLock<Vec<&PenWords>> = LazyLock::new(|| pen_words().filter(|words| words.amount.is_some()).collect());
    let ((tip, setting), brush) = (tip_of(setting), part(brush, tip_of(setting).0)?);
    let words = AMOUNTS.iter().find(|words| words.input == Some(input) && (words.amount == Some(setting) || words.setting == setting && words.paints(brush)))?;
    on_tip(tip, words.amount?)
}

pub(crate) fn curve_of(id: &'static str) -> Option<crate::BrushCurveKey> {
    part_of(id).map_or(Some(crate::BrushCurveKey::Setting(id)), PenPart::curve)
}

pub(crate) fn curve_by(id: &str) -> Option<(PenInput, crate::BrushCurveKey)> {
    let own = part_of(id).and_then(|part| Some((part.input()?, part.curve().filter(|_| part.words.amount.is_some())?)));
    own.or_else(|| dynamic(id).map(|entry| (PenInput::of(entry.sensor), crate::BrushCurveKey::Setting(entry.id))))
}

pub(crate) fn answers(brush: &BrushSnapshot, entry: &Dynamic) -> bool {
    !rule_of(brush, entry).is_some_and(is_held)
        && (!part(brush, entry.tip).is_some_and(recipe::is_procreate) || FACTS.get(entry.id).is_none_or(|fact| !fact.idle_on_procreate))
}

pub(crate) fn is_word(id: &str) -> bool { fact(id).is_some_and(|fact| fact.word) }

pub(super) fn plain(id: &str) -> Option<f32> { FACTS.get(id)?.plain }

pub(super) fn neutral(word: &Definition, brush: &BrushSnapshot) -> Option<f32> {
    let plain = plain(word.id);
    if matches!(word.access, Access::Word(_)) && (!recipe::is_procreate(brush) || word.get(brush) == plain) { plain } else { word.neutral }
}

fn in_effect(id: &str, brush: &BrushSnapshot) -> bool { if choice(id).is_some() { choice_in_use(id, brush) } else { is_in_use(id, brush) } }

enum Source {
    Word(&'static Setting),
    Choice(&'static ChoiceSetting),
}

impl Source {
    fn read(&self, brush: &BrushSnapshot, probe: &mut BrushSnapshot) -> f32 {
        match self {
            Self::Word(word) => read(probe, word),
            Self::Choice(choice) => f32::from(choice.value(brush)),
        }
    }
}

static ROWS: LazyLock<Vec<(&'static str, Source, f32)>> = LazyLock::new(|| {
    let plain = BrushSnapshot::default();
    definitions().map(|word| (word.id, None)).chain(choices().map(|(choice, _)| (choice.id, Some(choice)))).filter(|(id, _)| is_row(id)).filter_map(|(id, choice)| {
        let source = word(id).filter(|word| word.kind() != Kind::Choice).map(Source::Word).or(choice.map(Source::Choice))?;
        let value = source.read(&plain, &mut plain.clone());
        Some((id, source, value))
    }).collect()
});

pub(super) struct Shown<'a> {
    brush: &'a BrushSnapshot,
    procreate: bool,
    set: OnceCell<Vec<&'static str>>,
}

impl<'a> Shown<'a> {
    pub fn on(brush: &'a BrushSnapshot) -> Self { Self { brush, procreate: recipe::is_procreate(brush), set: OnceCell::new() } }

    pub fn has(&self, id: &str) -> Option<bool> {
        let fact = FACTS.get(id)?;
        if fact.part.is_some() || fact.style { return Some(false); }
        fact.word.then(|| self.procreate || self.set.get_or_init(|| set_on(self.brush)).contains(&id))
    }

    pub fn leaves_idle(&self, id: &str) -> bool { self.procreate && FACTS.get(id).is_some_and(|fact| fact.idle_on_procreate) }
}

fn set_on(brush: &BrushSnapshot) -> Vec<&'static str> {
    if !brush.is_stamp() { return Vec::new(); }
    let mut probe = brush.clone();
    ROWS.iter().filter(|(_, source, plain)| source.read(brush, &mut probe) != *plain).map(|(id, ..)| *id).collect()
}

pub(super) fn blocked(id: &str, brush: &BrushSnapshot) -> Option<Blocked> {
    use Blocked::*;
    let zero = |id: &str| value(brush, id) <= 0.0;
    let placement = |allowed: &[GrainPlacement], shown| brush.grain.as_ref().is_some_and(|grain| !allowed.contains(&grain.placement)).then_some(shown);
    let moving = || placement(&[GrainPlacement::Moving], Is(MessageId::BRUSH_SETTINGS_TEXTURE_APPLY, MessageId::BRUSH_SETTINGS_TEXTURE_MOVING));
    let ends = |start: &str, end: &str| (zero(start) && zero(end)).then_some(EitherAbove(MessageId::TOOL_SETTING_TAPER_START, MessageId::TOOL_SETTING_TAPER_END));
    match id {
        "motion_filter_expression" => zero("motion_filter").then_some(Above(MessageId::BRUSH_SETTINGS_MOTION_FILTERING, "0 %")),
        "pen_taper_size" | "pen_taper_opacity" | "pen_taper_shape" | "taper_pressure" => ends("pen_taper_start", "pen_taper_end"),
        "touch_taper_size" | "touch_taper_opacity" | "touch_taper_shape" => ends("touch_taper_start", "touch_taper_end"),
        "taper_while_drawing" => (zero("pen_taper_end") && zero("touch_taper_end")).then_some(Above(MessageId::TOOL_SETTING_TAPER_END, "0 ms")),
        "older_tip_filter" => (brush.tip == BrushTip::AnalyticEllipse).then_some(IsNot(MessageId::BRUSH_SETTINGS_TIP_SHAPE, MessageId::BRUSH_SETTINGS_TIP_SHAPE_ROUND)),
        "grain_movement" | "grain_zoom" => moving(),
        "grain_with_screen" => moving().or_else(|| zero("grain_movement").then_some(Above(MessageId::BRUSH_SETTINGS_TEXTURE_MOVEMENT, "0 %"))),
        "grain_depth_min" | "grain_depth_jitter" => placement(&[GrainPlacement::Moving, GrainPlacement::CanvasFixed],
            IsNot(MessageId::BRUSH_SETTINGS_TEXTURE_APPLY, MessageId::BRUSH_SETTINGS_TEXTURE_WHOLE_STROKE)),
        "burnt_edge_blend" => (brush.rendering.burnt_edge <= 0.0).then_some(Above(MessageId::TOOL_SETTING_BURNT_EDGE, "0 %")),
        _ => None,
    }
}
