use crate::localization::{Localizer, MessageId};
use crate::{tool_settings, NumericOperation, ToolOption, ToolSetting};
use fluent_bundle::FluentArgs;
use layer_core::{BrushSensor, BrushSnapshot, BrushTarget};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushSettingsSection {
    #[default]
    Tip,
    Stroke,
    Texture,
    Material,
    Bristles,
    Blender,
    Mixing,
    Watercolor,
    Liquify,
    Blending,
    Smoothing,
}

impl BrushSettingsSection {
    pub const ALL: [Self; 11] = [
        Self::Tip, Self::Stroke, Self::Texture, Self::Material, Self::Bristles, Self::Blender,
        Self::Mixing, Self::Watercolor, Self::Liquify, Self::Blending, Self::Smoothing,
    ];

    fn label(self) -> MessageId {
        match self {
            Self::Tip => MessageId::TOOL_SETTING_GROUP_TIP,
            Self::Stroke => MessageId::BRUSH_SETTINGS_SECTION_STROKE,
            Self::Texture => MessageId::TOOL_SETTING_GROUP_TEXTURE,
            Self::Material => MessageId::TOOL_SETTING_GROUP_MATERIAL,
            Self::Bristles => MessageId::TOOL_SETTING_GROUP_BRISTLES,
            Self::Blender => MessageId::TOOL_SETTING_GROUP_BLENDER,
            Self::Mixing => MessageId::TOOL_SETTING_GROUP_MIXING,
            Self::Watercolor => MessageId::TOOL_SETTING_GROUP_WATERCOLOR,
            Self::Liquify => MessageId::TOOL_SETTING_GROUP_LIQUIFY,
            Self::Blending => MessageId::TOOL_SETTING_GROUP_BLENDING,
            Self::Smoothing => MessageId::BRUSH_SETTINGS_SECTION_SMOOTHING,
        }
    }

    fn of_setting(id: &str, group_id: &str) -> Self {
        match id {
            "size" | "hardness" | "angle" | "size_jitter" | "rotation_jitter" => return Self::Tip,
            "flow" | "strength" | "spacing" => return Self::Stroke,
            "smoothing_strength" => return Self::Smoothing,
            tool_settings::TAPER => return Self::Smoothing,
            tool_settings::COLOR_MIXING => return Self::Mixing,
            _ => {}
        }
        let group = if group_id.is_empty() { tool_settings::home_group(id).map_or("", MessageId::key) } else { group_id };
        [
            (MessageId::TOOL_SETTING_GROUP_TAPER, Self::Smoothing),
            (MessageId::TOOL_SETTING_GROUP_TIP, Self::Tip),
            (MessageId::TOOL_SETTING_GROUP_TEXTURE, Self::Texture),
            (MessageId::TOOL_SETTING_GROUP_MATERIAL, Self::Material),
            (MessageId::TOOL_SETTING_GROUP_BRISTLES, Self::Bristles),
            (MessageId::TOOL_SETTING_GROUP_BLENDER, Self::Blender),
            (MessageId::TOOL_SETTING_GROUP_MIXING, Self::Mixing),
            (MessageId::TOOL_SETTING_GROUP_WATERCOLOR, Self::Watercolor),
            (MessageId::TOOL_SETTING_GROUP_BLEED, Self::Watercolor),
            (MessageId::TOOL_SETTING_GROUP_LIQUIFY, Self::Liquify),
            (MessageId::TOOL_SETTING_GROUP_BLENDING, Self::Blending),
        ]
        .into_iter()
        .find_map(|(message, section)| (message.key() == group).then_some(section))
        .unwrap_or(Self::Stroke)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BrushSettingsAction {
    Open,
    Close,
    Section { section: BrushSettingsSection },
    Search { query: String },
    PadStroke { points: Vec<[f32; 3]> },
    ResetSetting { id: String },
    Undo,
    Redo,
    Sections,
    ResetAll,
    ShowInToolPanel { setting: String },
    Duplicate,
    SaveAsNew,
    BeginRename,
    CancelRename,
    Rename { name: String },
    Delete,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct BrushSettingsSession {
    pub section: BrushSettingsSection,
    pub query: String,
    pub pad: Option<crate::toolbar_preview::PadStroke>,
    pub history: BrushEdits,
    pub section_requested: bool,
    pub naming: bool,
}

pub(crate) type Overrides = std::collections::BTreeMap<String, f32>;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct BrushEdits {
    preset: Option<u32>,
    seen: Overrides,
    last: Option<String>,
    undo: Vec<Overrides>,
    redo: Vec<Overrides>,
}

impl BrushEdits {
    pub fn observe(&mut self, preset: u32, current: &Overrides) {
        if self.preset != Some(preset) {
            *self = Self { preset: Some(preset), seen: current.clone(), ..Self::default() };
            return;
        }
        if *current == self.seen { return; }
        let keys = current.keys().chain(self.seen.keys()).filter(|key| current.get(*key) != self.seen.get(*key))
            .collect::<std::collections::BTreeSet<_>>();
        let single = (keys.len() == 1).then(|| keys.first().map(|key| (*key).clone())).flatten();
        if single.is_none() || single != self.last || self.undo.is_empty() {
            self.undo.push(std::mem::replace(&mut self.seen, current.clone()));
        } else {
            self.seen = current.clone();
        }
        self.last = single;
        self.redo.clear();
    }
    pub fn step(&mut self, redo: bool) -> Option<Overrides> {
        let (from, to) = if redo { (&mut self.redo, &mut self.undo) } else { (&mut self.undo, &mut self.redo) };
        let target = from.pop()?;
        to.push(std::mem::replace(&mut self.seen, target.clone()));
        self.last = None;
        Some(target)
    }
    pub fn can(&self, redo: bool) -> bool { if redo { !self.redo.is_empty() } else { !self.undo.is_empty() } }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushSettingRow {
    pub setting: ToolSetting,
    pub default: f32,
    pub default_tooltip: Arc<str>,
    pub changed: bool,
    pub in_tool_panel: Option<bool>,
    pub inputs: Vec<PenInput>,
    pub pen_tooltip: Arc<str>,
    pub pen_range: Option<[f32; 2]>,
    pub dynamics: Vec<BrushSettingDynamic>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushSettingDynamic {
    pub input: PenInput,
    pub setting: ToolSetting,
    pub changed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PenInput {
    Pressure,
    Tilt,
    Twist,
    Speed,
    Direction,
    Random,
    Fade,
}

impl PenInput {
    pub(crate) fn of(sensor: BrushSensor) -> Self {
        match sensor {
            BrushSensor::Pressure => Self::Pressure,
            BrushSensor::TiltMagnitude | BrushSensor::TiltDirection => Self::Tilt,
            BrushSensor::Twist => Self::Twist,
            BrushSensor::Speed => Self::Speed,
            BrushSensor::Direction => Self::Direction,
            BrushSensor::Random | BrushSensor::StrokeRandom => Self::Random,
            BrushSensor::StrokeDistance | BrushSensor::StrokeTime | BrushSensor::FadeSteps => Self::Fade,
        }
    }
    pub fn icon(self) -> &'static str {
        match self {
            Self::Pressure => "layer-pen-pressure-symbolic",
            Self::Tilt => "layer-pen-tilt-symbolic",
            Self::Twist => "layer-pen-twist-symbolic",
            Self::Speed => "layer-pen-speed-symbolic",
            Self::Direction => "layer-pen-direction-symbolic",
            Self::Random => "layer-pen-random-symbolic",
            Self::Fade => "layer-pen-fade-symbolic",
        }
    }
    pub(crate) fn label(self) -> MessageId {
        match self {
            Self::Pressure => MessageId::BRUSH_SETTINGS_INPUT_PRESSURE,
            Self::Tilt => MessageId::BRUSH_SETTINGS_INPUT_TILT,
            Self::Twist => MessageId::BRUSH_SETTINGS_INPUT_TWIST,
            Self::Speed => MessageId::BRUSH_SETTINGS_INPUT_SPEED,
            Self::Direction => MessageId::BRUSH_SETTINGS_INPUT_DIRECTION,
            Self::Random => MessageId::BRUSH_SETTINGS_INPUT_RANDOM,
            Self::Fade => MessageId::BRUSH_SETTINGS_INPUT_FADE,
        }
    }
}

fn target_setting(target: BrushTarget) -> Option<&'static str> {
    Some(match target {
        BrushTarget::Diameter => "size",
        BrushTarget::Opacity => "opacity",
        BrushTarget::Flow => "flow",
        BrushTarget::Hardness => "hardness",
        BrushTarget::Spacing => "spacing",
        BrushTarget::Rotation => "angle",
        BrushTarget::GrainDepth => "grain_depth",
        BrushTarget::Pull => "pull",
        BrushTarget::DeformStrength => "strength",
        _ => return None,
    })
}

fn pen_dynamics(brush: &BrushSnapshot, setting: &ToolSetting) -> (Vec<PenInput>, Option<[f32; 2]>) {
    let mappings = brush.mappings.iter().filter(|mapping| target_setting(mapping.target) == Some(setting.id)).collect::<Vec<_>>();
    let mut inputs = mappings.iter().map(|mapping| PenInput::of(mapping.sensor)).collect::<Vec<_>>();
    inputs.sort_unstable();
    inputs.dedup();
    let range = mappings.first().map(|mapping| brush.target_range(mapping.target))
        .filter(|(low, high)| low.is_finite() && high.is_finite())
        .map(|(low, high)| [low.max(setting.numeric.min as f32), high.min(setting.numeric.max as f32)]);
    (inputs, range)
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushSettingsChoice {
    pub option: ToolOption,
    pub changed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushSettingsGroup {
    pub section: BrushSettingsSection,
    pub label: Arc<str>,
    pub changed: bool,
    pub choices: Vec<BrushSettingsChoice>,
    pub rows: Vec<BrushSettingRow>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushSettingsView {
    pub dialog: crate::DialogIntent,
    pub preset: u32,
    pub title: Arc<str>,
    pub own: bool,
    pub changes: usize,
    pub changes_text: Arc<str>,
    pub section: BrushSettingsSection,
    pub query: String,
    pub sections: Vec<BrushSettingsGroup>,
    pub shown: Vec<BrushSettingsGroup>,
    pub menu: crate::ContextMenu,
    pub naming: bool,
    pub pad_drawn: bool,
    pub pad_aspect: f32,
    pub pad_color: [f32; 4],
    pub can_undo: bool,
    pub can_redo: bool,
    pub section_requested: bool,
}

impl BrushSettingsView {
    pub fn group(&self, section: BrushSettingsSection) -> Option<&BrushSettingsGroup> {
        self.sections.iter().find(|group| group.section == section)
    }
    pub(crate) fn shows(&self, id: &str) -> bool {
        self.sections.iter().any(|group| {
            group.rows.iter().any(|row| row.setting.id == id || row.dynamics.iter().any(|dynamic| dynamic.setting.id == id))
                || group.choices.iter().any(|choice| matches!(&choice.option, ToolOption::Choice { id: shown, .. } | ToolOption::Checklist { id: shown, .. } if *shown == id))
        })
    }
}

pub(crate) struct BrushSettingsInput<'a> {
    pub preset: u32,
    pub title: Arc<str>,
    pub own: bool,
    pub brush: &'a BrushSnapshot,
    pub defaults: &'a BrushSnapshot,
    pub controls: &'a [ToolSetting],
    pub choices: &'a [ToolOption],
    pub panel: &'a [&'a str],
    pub pad_color: [f32; 4],
}

pub(crate) fn view(input: BrushSettingsInput<'_>, session: &BrushSettingsSession, localizer: &Localizer) -> BrushSettingsView {
    let changed = |id: &str| tool_settings::value(input.brush, id) != tool_settings::value(input.defaults, id);
    let mut sections: Vec<BrushSettingsGroup> = Vec::new();
    fn group<'a>(sections: &'a mut Vec<BrushSettingsGroup>, section: BrushSettingsSection, localizer: &Localizer) -> &'a mut BrushSettingsGroup {
        let index = sections.iter().position(|group| group.section == section).unwrap_or_else(|| {
            sections.push(BrushSettingsGroup { section, label: localizer.text(section.label()), changed: false, choices: Vec::new(), rows: Vec::new() });
            sections.len() - 1
        });
        &mut sections[index]
    }
    for option in input.choices {
        let (ToolOption::Choice { id, .. } | ToolOption::Checklist { id, .. }) = option else { continue };
        let changed = changed(id);
        let target = group(&mut sections, BrushSettingsSection::of_setting(id, ""), localizer);
        target.changed |= changed;
        target.choices.push(BrushSettingsChoice { option: option.clone(), changed });
    }
    for setting in input.controls {
        let stored = tool_settings::stored(setting.id, input.brush);
        let default = tool_settings::value(input.defaults, stored);
        let changed = default != Some(setting.value);
        let default = default.unwrap_or(setting.value);
        let mut args = FluentArgs::new();
        args.set("value", setting.numeric.resolve(f64::from(default), NumericOperation::Format).map_or_else(|_| String::new(), |value| value.text));
        let (inputs, pen_range) = pen_dynamics(input.brush, setting);
        let dynamics = tool_settings::dynamics_of(setting.id).filter_map(|(id, sensor)| {
            let value = tool_settings::value(input.brush, id)?;
            let pen = PenInput::of(sensor);
            Some(BrushSettingDynamic {
                input: pen,
                setting: ToolSetting { preview: false, id, label: localizer.text(pen.label()), label_id: pen.label(), group_id: "", group: Arc::from(""),
                    numeric: crate::NumericControl::percent(), value },
                changed: value != tool_settings::value(input.defaults, id).unwrap_or(0.),
            })
        }).collect::<Vec<_>>();
        let changed = changed || dynamics.iter().any(|dynamic| dynamic.changed);
        let pen_tooltip = if inputs.is_empty() { localizer.text(MessageId::BRUSH_SETTINGS_PEN_DYNAMICS) }
            else { inputs.iter().map(|input| localizer.text(input.label()).to_string()).collect::<Vec<_>>().join(", ").into() };
        let target = group(&mut sections, BrushSettingsSection::of_setting(setting.id, setting.group_id), localizer);
        target.changed |= changed;
        target.rows.push(BrushSettingRow {
            setting: setting.clone().ungrouped(),
            default,
            default_tooltip: localizer.format(MessageId::BRUSH_SETTINGS_DEFAULT, &args).into(),
            changed,
            in_tool_panel: (!tool_settings::always_in_panel(setting.id)).then(|| input.panel.contains(&setting.id)),
            inputs,
            pen_tooltip,
            pen_range,
            dynamics,
        });
    }
    sections.sort_by_key(|group| BrushSettingsSection::ALL.iter().position(|section| *section == group.section));
    let changes = sections.iter().map(|group| group.rows.iter().filter(|row| row.changed).count()
        + group.choices.iter().filter(|choice| choice.changed).count()).sum::<usize>();
    let changes_text: Arc<str> = if changes == 0 { Arc::from("") } else {
        let mut args = FluentArgs::new();
        args.set("count", changes);
        Arc::from(localizer.format(MessageId::BRUSH_SETTINGS_CHANGES, &args))
    };
    let section = if sections.iter().any(|group| group.section == session.section) { session.section }
        else { sections.first().map_or_else(BrushSettingsSection::default, |group| group.section) };
    let query = crate::search::normalize(&session.query);
    let words = query.split_whitespace().collect::<Vec<_>>();
    let shown = if words.is_empty() { sections.iter().filter(|group| group.section == section).cloned().collect() } else {
        sections.iter().filter_map(|group| group.matching(&words)).collect()
    };
    let item = |label, action, enabled| crate::ContextMenuItem { enabled, ..crate::ContextMenuItem::command(localizer.text(label).to_string(), crate::UiAction::BrushSettings { action }) };
    let own = input.own.then(|| [item(MessageId::BRUSH_SETTINGS_RENAME, BrushSettingsAction::BeginRename, true), item(MessageId::BRUSH_SETTINGS_DELETE, BrushSettingsAction::Delete, true)]);
    let menu = crate::ContextMenu { title: String::new(), sections: vec![[item(MessageId::BRUSH_SETTINGS_DUPLICATE, BrushSettingsAction::Duplicate, true),
        item(MessageId::BRUSH_SETTINGS_SAVE_AS_NEW, BrushSettingsAction::SaveAsNew, changes > 0)].into_iter().chain(own.into_iter().flatten())
        .chain([item(MessageId::BRUSH_SETTINGS_RESET_ALL, BrushSettingsAction::ResetAll, changes > 0)]).collect()] };
    BrushSettingsView { dialog: crate::DialogIntent::editor(Some(crate::DialogPrimary::Close)), preset: input.preset, title: input.title, own: input.own, changes, changes_text, section, query: session.query.clone(), sections, shown,
        menu, naming: session.naming, pad_drawn: session.pad.is_some(), pad_aspect: crate::toolbar_preview::BRUSH_PAD_ASPECT, pad_color: input.pad_color,
        can_undo: session.history.can(false), can_redo: session.history.can(true),
        section_requested: session.section_requested || !session.query.trim().is_empty() }
}

fn aliases(id: &str) -> &'static [&'static str] {
    match id {
        "spacing" => &["gap", "interval"],
        "size_jitter" => &["jitter", "random size"],
        "rotation_jitter" => &["jitter", "random angle", "angle jitter"],
        "flow" => &["density", "flow"],
        "grain_depth" => &["grain", "texture", "paper"],
        "hardness" => &["softness", "edge"],
        "opacity" => &["transparency"],
        "angle" => &["rotation", "direction"],
        "smoothing_strength" => &["stabilizer", "stabilization", "streamline"],
        _ => &[],
    }
}

fn found<'a>(words: &[&str], texts: impl IntoIterator<Item = &'a str>) -> bool {
    let text = crate::search::normalize(&texts.into_iter().collect::<Vec<_>>().join("\n"));
    words.iter().all(|word| text.contains(word))
}

impl BrushSettingsGroup {
    fn matching(&self, words: &[&str]) -> Option<Self> {
        let english = Localizer::shared(crate::UiLanguage::English);
        let whole = found(words, [&*self.label, &*english.text(self.section.label())]);
        let rows = self.rows.iter().filter(|row| whole || found(words, [&*row.setting.label, &*english.text(row.setting.label_id)]
            .into_iter().chain(aliases(row.setting.id).iter().copied()))).cloned().collect::<Vec<_>>();
        let choices = self.choices.iter().filter(|choice| whole || {
            let (ToolOption::Choice { id, label, items, .. } | ToolOption::Checklist { id, label, items, .. }) = &choice.option else { return false };
            let translated = tool_settings::choice(id).map_or_else(Vec::new, |choice| std::iter::once(choice.label)
                .chain((choice.options)().into_iter().map(|(_, label)| label)).map(|label| english.text(label)).collect());
            found(words, std::iter::once(&**label).chain(items.iter().map(|item| &*item.label)).chain(translated.iter().map(|text| &**text)))
        }).cloned().collect::<Vec<_>>();
        (!rows.is_empty() || !choices.is_empty()).then(|| Self { section: self.section, label: self.label.clone(), changed: self.changed, choices, rows })
    }
}
