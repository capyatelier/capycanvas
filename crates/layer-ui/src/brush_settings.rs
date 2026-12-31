use crate::search::found;
use crate::localization::{Localizer, MessageId};
use crate::{tool_settings, tool_settings::words, NumericOperation, ToolOption, ToolSetting};
use fluent_bundle::FluentArgs;
use layer_core::{BrushSensor, BrushSnapshot, BrushTarget};
use crate::brush_pictures::{BrushPictureGroup, BrushPictureLibrary, BrushPictureTile, BrushPictures, BrushPicturesView};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushSettingsSection {
    #[default]
    Main,
    Tip,
    Stroke,
    Texture,
    Color,
    Material,
    Blender,
    Mixing,
    Watercolor,
    Liquify,
    Blending,
    Smoothing,
    Pen,
    SecondTip,
}

impl BrushSettingsSection {
    pub const ALL: [Self; 14] = [
        Self::Main, Self::Stroke, Self::Tip, Self::Texture, Self::SecondTip, Self::Material, Self::Watercolor,
        Self::Liquify, Self::Blender, Self::Color, Self::Blending, Self::Mixing, Self::Smoothing, Self::Pen,
    ];

    pub fn icon(self) -> &'static str {
        match self {
            Self::Main => "layer-tool-settings-symbolic",
            Self::Tip => "layer-brush-symbolic",
            Self::Stroke => "layer-brush-stroke-symbolic",
            Self::Texture => "layer-grain-symbolic",
            Self::SecondTip => "layer-second-tip-symbolic",
            Self::Color => "layer-palette-symbolic",
            Self::Material => "layer-material-hardness-symbolic",
            Self::Blender => "layer-blend-symbolic",
            Self::Mixing => "layer-color-pickup-symbolic",
            Self::Watercolor => "layer-watercolor-symbolic",
            Self::Liquify => "layer-liquify-symbolic",
            Self::Blending => "layer-blending-symbolic",
            Self::Smoothing => "layer-edge-smooth-symbolic",
            Self::Pen => "layer-pen-pressure-symbolic",
        }
    }

    const fn label(self) -> MessageId {
        match self {
            Self::Main => MessageId::BRUSH_SETTINGS_SECTION_MAIN,
            Self::Tip => MessageId::TOOL_SETTING_GROUP_TIP,
            Self::Stroke => MessageId::BRUSH_SETTINGS_SECTION_STROKE,
            Self::Texture => MessageId::TOOL_SETTING_GROUP_TEXTURE,
            Self::SecondTip => MessageId::BRUSH_SETTINGS_SECOND_TIP,
            Self::Color => MessageId::BRUSH_SETTINGS_SECTION_COLOR,
            Self::Material => MessageId::TOOL_SETTING_GROUP_MATERIAL,
            Self::Blender => MessageId::TOOL_SETTING_GROUP_BLENDER,
            Self::Mixing => MessageId::TOOL_SETTING_GROUP_MIXING,
            Self::Watercolor => MessageId::TOOL_SETTING_GROUP_WATERCOLOR,
            Self::Liquify => MessageId::TOOL_SETTING_GROUP_LIQUIFY,
            Self::Blending => MessageId::TOOL_SETTING_GROUP_BLENDING,
            Self::Smoothing => MessageId::BRUSH_SETTINGS_SECTION_SMOOTHING,
            Self::Pen => MessageId::BRUSH_SETTINGS_SECTION_PEN,
        }
    }

    fn about(self) -> MessageId {
        match self {
            Self::Main => MessageId::BRUSH_SETTINGS_ABOUT_MAIN,
            Self::Tip => MessageId::BRUSH_SETTINGS_ABOUT_TIP,
            Self::Stroke => MessageId::BRUSH_SETTINGS_ABOUT_STROKE,
            Self::Texture => MessageId::BRUSH_SETTINGS_ABOUT_TEXTURE,
            Self::SecondTip => MessageId::BRUSH_SETTINGS_ABOUT_SECOND_TIP,
            Self::Color => MessageId::BRUSH_SETTINGS_ABOUT_COLOR,
            Self::Material => MessageId::BRUSH_SETTINGS_ABOUT_MATERIAL,
            Self::Blender => MessageId::BRUSH_SETTINGS_ABOUT_BLENDER,
            Self::Mixing => MessageId::BRUSH_SETTINGS_ABOUT_MIXING,
            Self::Watercolor => MessageId::BRUSH_SETTINGS_ABOUT_WATERCOLOR,
            Self::Liquify => MessageId::BRUSH_SETTINGS_ABOUT_LIQUIFY,
            Self::Blending => MessageId::BRUSH_SETTINGS_ABOUT_BLENDING,
            Self::Smoothing => MessageId::BRUSH_SETTINGS_ABOUT_SMOOTHING,
            Self::Pen => MessageId::BRUSH_SETTINGS_ABOUT_PEN,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SettingHome { Tip, Stroke, Texture, SecondTip, Color, Material, Blender, Mixing, Watercolor, Liquify, Blending, Smoothing, Pen }

impl SettingHome {
    pub(crate) const fn section(self) -> BrushSettingsSection {
        match self {
            Self::Tip => BrushSettingsSection::Tip,
            Self::Stroke => BrushSettingsSection::Stroke,
            Self::Texture => BrushSettingsSection::Texture,
            Self::SecondTip => BrushSettingsSection::SecondTip,
            Self::Color => BrushSettingsSection::Color,
            Self::Material => BrushSettingsSection::Material,
            Self::Blender => BrushSettingsSection::Blender,
            Self::Mixing => BrushSettingsSection::Mixing,
            Self::Watercolor => BrushSettingsSection::Watercolor,
            Self::Liquify => BrushSettingsSection::Liquify,
            Self::Blending => BrushSettingsSection::Blending,
            Self::Smoothing => BrushSettingsSection::Smoothing,
            Self::Pen => BrushSettingsSection::Pen,
        }
    }

    pub(crate) const fn heading(self) -> MessageId {
        match self {
            Self::SecondTip => MessageId::TOOL_SETTING_GROUP_TIP,
            Self::Smoothing => MessageId::TOOL_SETTING_GROUP_TAPER,
            Self::Pen => MessageId::BRUSH_SETTINGS_SECTION_STROKE,
            home => home.section().label(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushSettingsFold { #[default] More, Paint, Picture, Texture, Blending, Taper }

impl BrushSettingsFold {
    pub const ALL: [Self; 6] = [Self::Texture, Self::Paint, Self::Picture, Self::Blending, Self::Taper, Self::More];

    fn of_setting(section: BrushSettingsSection, id: &str) -> Self {
        let own = tool_settings::own_texture_setting(id);
        if section == BrushSettingsSection::SecondTip && own.is_some_and(tool_settings::choice_basic) { return Self::Texture; }
        if section != BrushSettingsSection::Texture && own.is_none() {
            return match tool_settings::own_setting(id).and_then(tool_settings::home) {
                Some(SettingHome::Blending) => Self::Blending,
                Some(SettingHome::Smoothing) => Self::Taper,
                _ => Self::More,
            };
        }
        let id = own.unwrap_or(id);
        match id {
            "grain_depth" | "grain_depth@random" | "grain_fill_gaps" | "grain_interior_streaks" | "grain_edge_softness" | "grain_paper_tooth" | "paper_pressure"
            | "blend_pressure" | "blend_contact_softness" | "blend_rim"
            | "grain_gaps_stay_empty" | "grain_depth_min" | "grain_depth_jitter" | "grain_contact_gain" | "grain_contact_contrast" | "grain_contact_rim_relief" | "grain_contact_rim_fade" => Self::Paint,
            _ => Self::Picture,
        }
    }
}

pub const DOCUMENT_PAPER_TEXTURE: &str = layer_core::paper::DOCUMENT_PAPER_ASSET;
pub const NO_TEXTURE: &str = "none";
pub const BRUSH_SETTINGS_WIDTH: f32 = 560.0;
pub const BRUSH_SETTINGS_MIN_WIDTH: f32 = 520.0;
pub const BRUSH_SETTINGS_SIDEBAR_WIDTH: f32 = 176.0;
pub const BRUSH_SETTINGS_COLUMN_WIDTH: f32 = 384.0;
pub const BRUSH_SETTINGS_HEIGHT: f32 = 620.0;
pub const BRUSH_SETTINGS_STRIP_HEIGHT: f32 = 64.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BrushSettingsAction {
    Open,
    Close,
    Section { section: BrushSettingsSection },
    More {
        section: BrushSettingsSection,
        #[serde(default)]
        fold: BrushSettingsFold,
    },
    PointTilt { tilt: usize },
    Search { query: String },
    PadSize { size: [f32; 2], scale: f32, text: [[f32; 4]; 2] },
    Drag { phase: crate::ContactPhase, position: [f32; 2], viewport: [f32; 2] },
    Measure { extent: [f32; 2], viewport: [f32; 2] },
    Focus { focused: bool },
    ResetSetting { id: String },
    Undo,
    Redo,
    ResetAll,
    ShowInToolPanel { setting: String },
    Duplicate,
    SaveAsNew,
    BeginRename,
    CancelRename,
    Rename { id: u32, name: String },
    Delete,
    UpdateDefault,
    SetColor { id: String, color: layer_core::color::RgbColor },
    SetPenCurve { key: BrushCurveKey, points: Vec<[f32; 2]> },
    ChooseCurve { input: PenInput, key: BrushCurveKey },
    UseSharedCurve { key: BrushCurveKey },
    SetPenAmount { setting: String, input: PenInput, amount: f32 },
    EditPenCurve { setting: String },
    AddPenBinding { setting: String, input: PenInput },
    RemovePenBinding { setting: String, input: PenInput },
    OpenPenInput { input: PenInput },
    TogglePenInput { input: PenInput },
    OpenPenDynamics { setting: String },
    SetTipShape {
        #[serde(default)]
        target: TipTarget,
        shape: BrushTipShape,
    },
    SelectTipImage {
        #[serde(default)]
        target: TipTarget,
        asset: String,
    },
    ToggleTipImage {
        #[serde(default)]
        target: TipTarget,
        asset: String,
    },
    SetTipOrder {
        #[serde(default)]
        target: TipTarget,
        order: layer_core::BrushTipOrder,
    },
    ImportTip {
        #[serde(default)]
        target: TipTarget,
    },
    SelectTextureImage {
        #[serde(default)]
        target: TipTarget,
        asset: Option<String>,
    },
    ClearTexture {
        #[serde(default)]
        target: TipTarget,
    },
    ImportTexture {
        #[serde(default)]
        target: TipTarget,
    },
    SetPictureColors {
        target: PictureColorTarget,
        enabled: bool,
    },
    Pictures { library: BrushPictureLibrary },
    PictureGroup { group: Option<BrushPictureGroup> },
    SetStampStyle { procreate: bool },
    SetType { brush_type: BrushType },
    Menu { id: u32, action: BrushMenuAction },
}

impl BrushSettingsAction {
    pub(crate) fn lookup_key(&self) -> (std::mem::Discriminant<Self>, Option<&str>) {
        let target = match self {
            Self::ResetSetting { id } | Self::SetColor { id, .. } => Some(id.as_str()),
            Self::ShowInToolPanel { setting } | Self::SetPenAmount { setting, .. }
            | Self::EditPenCurve { setting } | Self::AddPenBinding { setting, .. }
            | Self::RemovePenBinding { setting, .. } | Self::OpenPenDynamics { setting } => Some(setting.as_str()),
            Self::SelectTipImage { asset, .. } | Self::ToggleTipImage { asset, .. } => Some(asset.as_str()),
            Self::SelectTextureImage { asset, .. } => asset.as_deref(),
            Self::ChooseCurve { key, .. } | Self::UseSharedCurve { key } | Self::SetPenCurve { key, .. } => Some(key.as_str()),
            _ => None,
        };
        (std::mem::discriminant(self), target)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushMenuAction {
    Edit,
    Duplicate,
    SaveAsNew,
    Rename,
    Reset,
    Delete,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BrushCurveDrag {
    pub preset: u32,
    pub key: BrushCurveKey,
    pub baseline: Vec<[f32; 2]>,
    pub live_points: Vec<[f32; 2]>,
    pub index: Option<usize>,
    pub press: [f32; 2],
    pub extent: [f32; 2],
    pub moved: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct BrushSettingsSession {
    pub page: crate::brush_library::LibraryPage,
    pub source: crate::brush_library::LibrarySource,
    pub search_return_source: Option<crate::brush_library::LibrarySource>,
    pub search_order: Vec<crate::SetKey>,
    pub browsing_tool: crate::Tool,
    pub family: Option<crate::brush_library::BrushSetFamily>,
    pub picker: Option<crate::DrawerPicker>,
    pub anchored: bool,
    pub renaming: Option<crate::brush_library::LibraryRename>,
    pub name_before: Arc<str>,
    pub sprung: Vec<crate::LibraryKey>,
    pub group: Option<(crate::row_group::LibraryGroup, crate::row_group::ShownList)>,
    pub clicked: Option<crate::row_group::GroupRow>,
    pub library_sheet: Option<crate::brush_library::BrushLibrarySheet>,
    pub section: BrushSettingsSection,
    pub query: String,
    pub point_tilt: usize,
    pub more: Vec<(BrushSettingsSection, BrushSettingsFold)>,
    pub naming: bool,
    pub open_inputs: std::collections::BTreeSet<PenInput>,
    pub expanded_inputs: std::collections::BTreeSet<PenInput>,
    pub curve_epoch: u64,
    pub curve_selected: std::collections::BTreeMap<BrushCurveKey, usize>,
    pub curve_choice: std::collections::BTreeMap<PenInput, BrushCurveKey>,
    pub held_responses: std::collections::BTreeSet<&'static str>,
    pub curve_drag: Option<BrushCurveDrag>,
    pub frame: crate::session::response_calibration::FloatingFrame,
    pub last_viewport: Option<[f32; 2]>,
    pub collapsed_height: Option<f32>,
    pub narrow: bool,
    pub phone: bool,
    pub focused: bool,
    pub undo_focus: bool,
    pub settled: Option<(u32, std::collections::BTreeSet<&'static str>)>,
    pub pictures: BrushPictures,
}

impl BrushSettingsSession {
    pub(crate) fn lists_brushes(&self) -> bool { self.picker.is_none_or(|picker| !picker.is_tool_picker()) }
}

pub(crate) type Overrides = std::collections::BTreeMap<String, f32>;
pub(crate) type ColorOverrides = std::collections::BTreeMap<String, layer_core::color::RgbColor>;
pub type CurveOverrides = std::collections::BTreeMap<BrushCurveKey, CurveChoice>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BrushCurveKey {
    Input(PenInput),
    Setting(&'static str),
    Channel(TipTarget, layer_core::ResponseChannel),
}

static SECOND_CHANNELS: std::sync::LazyLock<Vec<(layer_core::ResponseChannel, String)>> = std::sync::LazyLock::new(|| {
    let curves = layer_core::recipe::table::CURVES.iter().filter(|curve| curve.main_only.is_none());
    curves.map(|curve| (curve.channel, format!("second_{}", curve.channel.saved_key()))).collect()
});

impl BrushCurveKey {
    pub fn parse(key: &str) -> Option<Self> {
        PenInput::ALL.into_iter().find(|input| input.key() == key).map(Self::Input)
            .or_else(|| tool_settings::dynamic(key).map(|entry| Self::Setting(entry.id)))
            .or_else(|| layer_core::ResponseChannel::from_saved_key(key).map(|channel| Self::Channel(TipTarget::Primary, channel)))
            .or_else(|| SECOND_CHANNELS.iter().find(|(_, second)| second == key).map(|&(channel, _)| Self::Channel(TipTarget::Second, channel)))
    }

    pub fn of_rule(tip: TipTarget, rules: &[layer_core::BrushMapping], index: usize) -> Option<Self> {
        tool_settings::dynamic_of_rule(tip, rules, index).map(Self::Setting)
    }
    pub(crate) fn drives(self, tip: TipTarget, rules: &[layer_core::BrushMapping], index: usize, has_own_curve: impl Fn(Self) -> bool) -> bool {
        let own = Self::of_rule(tip, rules, index);
        match self {
            Self::Setting(_) => own == Some(self),
            Self::Channel(..) => false,
            Self::Input(input) => tip == TipTarget::Primary && PenInput::of(rules[index].sensor) == input && own.is_none_or(|key| !has_own_curve(key)),
        }
    }
    pub(crate) fn tip(self) -> TipTarget {
        match self {
            Self::Input(_) => TipTarget::Primary,
            Self::Setting(id) => tool_settings::dynamic(id).map_or(TipTarget::Primary, |entry| entry.tip),
            Self::Channel(tip, _) => tip,
        }
    }
    pub(crate) fn shares_curves(self) -> bool { self.tip() == TipTarget::Primary }

    pub(crate) fn first(self) -> Self {
        match self {
            Self::Setting(key) => Self::Setting(tool_settings::first_place(key)),
            key => key,
        }
    }

    pub fn from_response_channel(channel: layer_core::ResponseChannel) -> Self {
        Self::parse(channel.saved_key()).unwrap_or(Self::Channel(TipTarget::Primary, channel))
    }

    pub fn of_channel(tip: TipTarget, channel: layer_core::ResponseChannel) -> Option<Self> {
        match tip {
            TipTarget::Primary => Some(Self::from_response_channel(channel)),
            TipTarget::Second => SECOND_CHANNELS.iter().find(|second| second.0 == channel).and_then(|(_, key)| Self::parse(key)),
        }
    }

    pub(crate) fn response_channel_on(self, tip: TipTarget) -> Option<layer_core::ResponseChannel> {
        match tip {
            _ if self.tip() != tip => None,
            TipTarget::Primary => layer_core::ResponseChannel::from_saved_key(self.as_str()),
            TipTarget::Second => SECOND_CHANNELS.iter().find(|(_, second)| *second == self.as_str()).map(|&(channel, _)| channel),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Input(input) => input.key(),
            Self::Setting(key) => key,
            Self::Channel(TipTarget::Primary, channel) => channel.saved_key(),
            Self::Channel(TipTarget::Second, channel) => SECOND_CHANNELS.iter().find(|second| second.0 == channel).map_or("", |(_, key)| key),
        }
    }

    pub fn input(self) -> PenInput {
        match self {
            Self::Input(input) => input,
            Self::Setting(key) => tool_settings::dynamic(key).map_or(PenInput::Pressure, |entry| PenInput::of(entry.sensor)),
            Self::Channel(..) => PenInput::Pressure,
        }
    }

    pub fn is_setting(self) -> bool {
        matches!(self, Self::Setting(_))
    }

    pub fn is_channel(self) -> bool {
        matches!(self, Self::Channel(..))
    }
}

impl From<PenInput> for BrushCurveKey {
    fn from(input: PenInput) -> Self {
        Self::Input(input)
    }
}

impl Serialize for BrushCurveKey {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for BrushCurveKey {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let key = std::borrow::Cow::<str>::deserialize(deserializer)?;
        Self::parse(&key).ok_or_else(|| serde::de::Error::custom(format!("unknown brush curve {key}")))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum CurveChoice {
    Points(Vec<[f32; 2]>),
    Shared,
}

const SHARED_CURVE: &str = "shared";

impl CurveChoice {
    pub fn points(&self) -> Option<&[[f32; 2]]> {
        match self {
            Self::Points(points) => Some(points),
            Self::Shared => None,
        }
    }
}

impl Serialize for CurveChoice {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Points(points) => points.serialize(serializer),
            Self::Shared => serializer.serialize_str(SHARED_CURVE),
        }
    }
}

impl<'de> Deserialize<'de> for CurveChoice {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Saved<'a> {
            Points(Vec<[f32; 2]>),
            Marker(std::borrow::Cow<'a, str>),
        }
        match Saved::deserialize(deserializer)? {
            Saved::Points(points) => Ok(Self::Points(points)),
            Saved::Marker(marker) if marker == SHARED_CURVE => Ok(Self::Shared),
            Saved::Marker(marker) => Err(serde::de::Error::custom(format!("unknown brush curve value {marker}"))),
        }
    }
}

pub(crate) fn natural_parts(brush: &BrushSnapshot) -> [bool; 2] {
    let natural = |tip| tool_settings::part(brush, tip).is_some_and(|part| part.curve_evaluator == layer_core::CurveEvaluator::NaturalTable);
    let main = natural(TipTarget::Primary);
    [main, main || natural(TipTarget::Second)]
}

pub(crate) fn valid_curve_choice(key: BrushCurveKey, choice: &CurveChoice, live: bool, natural: [bool; 2]) -> bool {
    let natural = natural[key.tip() as usize];
    match choice {
        CurveChoice::Points(points) => {
            if natural {
                layer_core::valid_natural_knots(points)
            } else {
                !key.is_channel() && valid_curve_points(points)
            }
        }
        CurveChoice::Shared => live && (key.is_setting() || (natural && key.is_channel())),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BrushFields {
    #[serde(default, deserialize_with = "crate::lenient::map", skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub settings: Overrides,
    #[serde(default, deserialize_with = "crate::lenient::map", skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub colors: ColorOverrides,
    #[serde(default, deserialize_with = "crate::lenient::map", skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub curves: CurveOverrides,
    #[serde(default, deserialize_with = "saved_tip", skip_serializing_if = "Option::is_none")]
    pub tip: Option<SavedBrushTip>,
    #[serde(default, deserialize_with = "saved_tip", skip_serializing_if = "Option::is_none")]
    pub second_tip: Option<SavedBrushTip>,
    #[serde(default, deserialize_with = "saved_texture", skip_serializing_if = "Option::is_none")]
    pub texture: Option<SavedBrushTexture>,
    #[serde(default, deserialize_with = "saved_texture", skip_serializing_if = "Option::is_none")]
    pub second_texture: Option<SavedBrushTexture>,
    #[serde(default, deserialize_with = "crate::lenient::or_default", skip_serializing_if = "Option::is_none")]
    pub brush_type: Option<BrushType>,
}

impl BrushFields {
    pub(crate) fn images(&self) -> SavedBrushImages<'_> {
        SavedBrushImages {
            tip: self.tip.as_ref(), second_tip: self.second_tip.as_ref(),
            texture: self.texture.as_ref(), second_texture: self.second_texture.as_ref(),
        }
    }

    pub(crate) fn uses_picture_color(&self) -> bool {
        self.tip.as_ref().is_some_and(SavedBrushTip::has_color)
            || self.texture.as_ref().is_some_and(SavedBrushTexture::has_color)
    }

    pub(crate) fn rename_pictures(&mut self, names: &std::collections::BTreeMap<String, String>) {
        for tip in [&mut self.tip, &mut self.second_tip].into_iter().flatten() {
            let assets = match tip {
                SavedBrushTip::Round => &mut [],
                SavedBrushTip::Image { asset, .. } => std::slice::from_mut(asset),
                SavedBrushTip::Images { assets, .. } => assets.as_mut_slice(),
            };
            for asset in assets {
                if let Some(name) = layer_core::tip_masks::tip_id_from_asset(asset).and_then(|id| names.get(id)) { *asset = layer_core::tip_masks::tip_asset_id(name); }
            }
        }
        for texture in [&mut self.texture, &mut self.second_texture].into_iter().flatten() {
            if let SavedBrushTexture::Image { asset, .. } = texture
                && let Some(name) = layer_core::paper::paper_id_from_asset(asset).and_then(|id| names.get(id))
            { *asset = layer_core::paper::paper_asset_id(name); }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SavedBrushImages<'a> {
    pub tip: Option<&'a SavedBrushTip>,
    pub second_tip: Option<&'a SavedBrushTip>,
    pub texture: Option<&'a SavedBrushTexture>,
    pub second_texture: Option<&'a SavedBrushTexture>,
}

impl<'a> SavedBrushImages<'a> {
    pub(crate) fn with_texture(self, target: TipTarget, texture: &'a SavedBrushTexture) -> Self {
        match target {
            TipTarget::Primary => Self { texture: Some(texture), ..self },
            TipTarget::Second => Self { second_texture: Some(texture), ..self },
        }
    }

    pub fn is_empty(&self) -> bool {
        self.tip.is_none() && self.second_tip.is_none() && self.texture.is_none() && self.second_texture.is_none()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BrushValues {
    #[serde(default)]
    pub recipe: Option<layer_core::recipe::SavedRecipe>,
    #[serde(default)]
    pub generation: Option<u64>,
    pub overrides: BrushFields,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub eraser_values: std::collections::BTreeMap<String, f32>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushSettingRow {
    pub setting: ToolSetting,
    pub default: f32,
    pub default_tooltip: Arc<str>,
    pub changed: bool,
    pub basic: bool,
    pub in_use: bool,
    pub enabled: bool,
    pub pen_sets: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub only_opens: bool,
    pub in_tool_panel: Option<bool>,
    pub panel_tooltip: Arc<str>,
    pub menu: Vec<BrushRowMenuItem>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pen: Vec<BrushPenPart>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BrushPenPart {
    Heading { label: Arc<str> },
    Number { row: BrushSettingRow, use_shared: Option<Arc<str>> },
    Choice { choice: BrushSettingsChoice },
    Curve { key: BrushCurveKey, target: crate::CurveEditorTarget, curve: crate::CurveEditorView, blocked: Arc<str> },
}

impl BrushSettingRow {
    fn shorten(&mut self, localizer: &Localizer) { self.setting.label = tool_settings::own_label(self.setting.id, self.setting.label_id, localizer); }
    pub fn has_pen_settings(&self) -> bool { !self.setting.details.dynamics.is_empty() || !self.pen.is_empty() }
    pub fn pen_rows(&self) -> impl Iterator<Item = &Self> { self.pen.iter().filter_map(|part| if let BrushPenPart::Number { row, .. } = part { Some(row) } else { None }) }
}

impl BrushPenPart {
    pub fn is_setting(&self) -> bool { matches!(self, Self::Number { .. } | Self::Choice { .. }) }

    pub fn in_use(&self) -> bool {
        match self {
            Self::Heading { .. } | Self::Curve { .. } => false,
            Self::Number { row, .. } => row.in_use,
            Self::Choice { choice } => choice.in_use,
        }
    }

    fn changed(&self) -> bool {
        match self {
            Self::Heading { .. } => false,
            Self::Number { row, .. } => row.changed,
            Self::Choice { choice } => choice.changed,
            Self::Curve { key, curve, .. } => key.is_channel() && curve.modified,
        }
    }

    fn label(&self) -> Option<&str> {
        match self {
            Self::Number { row, .. } => Some(&row.setting.label),
            Self::Choice { choice } => choice.name(),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushSettingsColor {
    pub id: &'static str,
    pub label: Arc<str>,
    pub description: Arc<str>,
    pub color: layer_core::color::RgbColor,
    pub default: layer_core::color::RgbColor,
    pub default_tooltip: Arc<str>,
    pub changed: bool,
    pub basic: bool,
    pub in_use: bool,
    pub menu: Vec<BrushRowMenuItem>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushType {
    #[serde(alias = "bristle")]
    Stamp,
    DryMedia,
    Ink,
    WetPaint,
    Watercolor,
    Blender,
    Liquify,
}

impl BrushType {
    pub const ALL: [Self; 6] = [
        Self::Stamp,
        Self::DryMedia,
        Self::Ink,
        Self::Watercolor,
        Self::Blender,
        Self::Liquify,
    ];

    pub fn of(brush: &BrushSnapshot) -> Option<Self> {
        Some(match brush.execution {
            layer_core::BrushExecution::Dry => match brush.contact {
                None => Self::Stamp,
                Some(contact) if contact.dry.is_some() => Self::DryMedia,
                Some(_) => Self::Ink,
            },
            layer_core::BrushExecution::Watercolor => Self::Watercolor,
            layer_core::BrushExecution::Smudge => Self::Blender,
            layer_core::BrushExecution::Liquify => Self::Liquify,
            layer_core::BrushExecution::Clone
            | layer_core::BrushExecution::Heal
            | layer_core::BrushExecution::SpotHeal => return None,
        })
    }

    pub(crate) fn label(self) -> MessageId {
        match self {
            Self::Stamp | Self::WetPaint => MessageId::BRUSH_SETTINGS_TYPE_STAMP,
            Self::DryMedia => MessageId::BRUSH_SETTINGS_TYPE_DRY_MEDIA,
            Self::Ink => MessageId::BRUSH_SETTINGS_TYPE_INK,
            Self::Watercolor => MessageId::BRUSH_SETTINGS_TYPE_WATERCOLOR,
            Self::Blender => MessageId::BRUSH_SETTINGS_TYPE_BLENDER,
            Self::Liquify => MessageId::BRUSH_SETTINGS_TYPE_LIQUIFY,
        }
    }

    pub(crate) fn about(self) -> MessageId {
        match self {
            Self::Stamp | Self::WetPaint => MessageId::BRUSH_SETTINGS_TYPE_ABOUT_STAMP,
            Self::DryMedia => MessageId::BRUSH_SETTINGS_TYPE_ABOUT_DRY_MEDIA,
            Self::Ink => MessageId::BRUSH_SETTINGS_TYPE_ABOUT_INK,
            Self::Watercolor => MessageId::BRUSH_SETTINGS_TYPE_ABOUT_WATERCOLOR,
            Self::Blender => MessageId::BRUSH_SETTINGS_TYPE_ABOUT_BLENDER,
            Self::Liquify => MessageId::BRUSH_SETTINGS_TYPE_ABOUT_LIQUIFY,
        }
    }

    pub(crate) fn template_preset(self) -> layer_core::DefaultBrushPreset {
        use layer_core::DefaultBrushPreset::*;
        match self {
            Self::Stamp => Paintbrush,
            Self::DryMedia => Pencil,
            Self::Ink => GPen,
            Self::WetPaint => WetRound,
            Self::Watercolor => WatercolorWash,
            Self::Blender => Smudge,
            Self::Liquify => LiquifyPush,
        }
    }
}

pub(crate) fn rebase_brush_for_type(source: &BrushSnapshot, target: BrushType) -> BrushSnapshot {
    rebase_brush_onto(source, target, || crate::tools::defaults(target.template_preset()))
}

pub(crate) fn rebase_brush_onto(source: &BrushSnapshot, target: BrushType, template: impl FnOnce() -> BrushSnapshot) -> BrushSnapshot {
    if BrushType::of(source) == Some(target) && !(source.is_stamp() && source.wet_mix.is_active()) {
        return source.clone();
    }
    let template = template();
    let mut out = template.clone();
    let (lo, hi) = out.resolved_size_bounds();
    out.diameter = source.diameter.clamp(lo, hi);
    if target != BrushType::Liquify {
        out.opacity = source.opacity.clamp(0.0, 1.0);
        out.flow = source.flow.clamp(0.0, 1.0);
    }
    if tool_settings::supports(&out, "hardness") {
        out.hardness = source.hardness.clamp(0.0, 1.0);
    }
    if tool_settings::supports(&out, tool_settings::ANTI_ALIASING) {
        out.rendering.anti_aliasing = source.rendering.anti_aliasing;
        out.rendering.anti_aliasing_strength = source.rendering.anti_aliasing_strength;
    }
    if source.sizes_on_screen() && out.can_size_on_screen() {
        std::sync::Arc::make_mut(out.options.get_or_insert_default()).screen_size = true;
    }
    if tool_settings::supports(&out, "spacing") {
        out.spacing = source.spacing.clamp(0.005, 10.0);
    }
    if tool_settings::supports(&out, "roundness") {
        out.aspect = source.aspect.clamp(0.02, 50.0);
        out.shape.follow_direction = source.shape.follow_direction;
        out.shape.follow_tilt = source.shape.follow_tilt;
        out.shape.follow_twist = source.shape.follow_twist;
    }
    out.angle_radians = source.angle_radians;
    out.seed = source.seed;
    out.stabilization = source.stabilization;
    out.color_rgba_linear = source.color_rgba_linear;
    out.path.fade_steps = source.path.fade_steps;
    if tool_settings::paints_color(&out) && tool_settings::paints_color(source) {
        out.color_dynamics = source.color_dynamics;
        out.color_dynamics.classic_second_color_mix &= target == BrushType::Stamp;
    }
    if target == BrushType::Stamp {
        out.shape = source.shape;
        out.shape.watercolor_tip = layer_core::WatercolorTip::Round;
        out.path = source.path;
        if source.is_stamp() {
            out.tip = source.tip.clone();
            out.tip_colors = source.tip_colors.clone();
            out.tip_ids = source.tip_ids.clone();
            out.second_brush = source.second_brush.clone();
            out.second_color = source.second_color.clone();
        }
    } else {
        if tool_settings::supports(&out, "size_jitter") {
            out.shape.size_jitter = source.shape.size_jitter;
            out.shape.rotation_jitter = source.shape.rotation_jitter;
        }
        if tool_settings::supports(&out, "timed_emission") {
            out.path.continuous_rate_hz = source.path.continuous_rate_hz;
        }
    }
    if let Some(grain) = &source.grain
        && (out.grain.is_some() || target == BrushType::Stamp)
    {
        let mut grain = grain.clone();
        if target != BrushType::Stamp {
            grain.color = None;
        }
        out.grain = Some(grain);
    }
    if out.contact.is_some_and(|c| c.paper > 0.0) && out.grain.is_none() {
        out.grain = template.grain.clone();
    }
    if out.is_stamp() && source.is_stamp() {
        (out.rendering.blend_mode, out.rendering.accumulation) = (source.rendering.blend_mode, source.rendering.accumulation);
    }
    if tool_settings::supports(&out, "wet_transparency") && tool_settings::supports(source, "wet_transparency") {
        out.wet_mix.transparency = source.wet_mix.transparency;
    }
    if tool_settings::color_mixing_visible(&out) && tool_settings::color_mixing_visible(source) {
        out.wet_mix.mix_space = source.wet_mix.mix_space;
    }
    let mappings: Vec<_> = source
        .mappings
        .iter()
        .filter(|m| target_setting(m.target).is_some_and(|id| tool_settings::supports_dynamic(&out, id)))
        .take(layer_core::MAX_BRUSH_MAPPINGS)
        .cloned()
        .collect();
    out.mappings = mappings.into();
    if layer_engine::can_taper(&out) {
        out.taper = source.taper;
    } else {
        out.taper.mode = layer_core::TaperMode::Off;
    }
    if layer_engine::can_sharpen(&out) {
        out.corner_sharpness = source.corner_sharpness;
    }
    if tool_settings::validate_settled(&out).is_err() {
        out.rendering = template.rendering;
        out.taper = template.taper;
        out.grain = template.grain;
        out.tip = template.tip;
    }
    out
}

pub(crate) fn dropped_settings_for_type(
    base_preset: u32,
    before: &BrushSnapshot,
    after: &BrushSnapshot,
    localizer: &Localizer,
) -> Vec<Arc<str>> {
    let mut dropped: Vec<Arc<str>> = Vec::new();
    let mut push = |label: Arc<str>| {
        if !dropped.iter().any(|existing| existing.as_ref() == label.as_ref()) {
            dropped.push(label);
        }
    };
    if before.is_stamp() && before.tip.is_mask() && !after.is_stamp() {
        push(localizer.text(MessageId::BRUSH_SETTINGS_TIP_SHAPE));
    }
    if tool_settings::reads_texture(before)
        && !tool_settings::reads_texture(after)
        && before.grain.as_ref().is_some_and(|grain| grain.texture.is_some())
    {
        push(localizer.text(MessageId::BRUSH_SETTINGS_TEXTURE_IMAGE));
    }
    for control in tool_settings::controls(base_preset, before, localizer) {
        let kept = tool_settings::supports(after, control.id) && tool_settings::is_in_use(control.id, after)
            && (!tool_settings::is_color_setting(control.id)
                || tool_settings::paints_color_for(base_preset, after));
        if !kept && tool_settings::is_in_use(control.id, before) {
            push(tool_settings::named(control.id, control.label_id, localizer));
        }
    }
    for choice in tool_settings::CHOICES.iter() {
        if tool_settings::supports(before, choice.id) && tool_settings::choice_in_use(choice.id, before)
            && !(tool_settings::supports(after, choice.id) && tool_settings::choice_in_use(choice.id, after))
        {
            let label = if matches!(tool_settings::tip_of(choice.id).1, tool_settings::TAPER | tool_settings::EVEN_ENDS) { MessageId::TOOL_SETTING_GROUP_TAPER } else { choice.label };
            push(tool_settings::named(choice.id, label, localizer));
        }
    }
    if tool_settings::color_mixing_visible(before)
        && !tool_settings::color_mixing_visible(after)
        && tool_settings::choice_in_use(tool_settings::COLOR_MIXING, before)
    {
        push(localizer.text(MessageId::TOOL_ACTION_GROUP_COLOR_MIXING));
    }
    if tool_settings::paints_color_for(base_preset, before)
        && !tool_settings::paints_color_for(base_preset, after)
    {
        let color_active = before.color_dynamics.stamp_hue_jitter > 0.0
            || before.color_dynamics.stamp_saturation_jitter > 0.0
            || before.color_dynamics.stamp_lightness_jitter > 0.0
            || before.color_dynamics.stamp_secondary_jitter > 0.0
            || before.color_dynamics.stroke_hue_jitter > 0.0
            || before.color_dynamics.stroke_saturation_jitter > 0.0
            || before.color_dynamics.stroke_lightness_jitter > 0.0
            || before.color_dynamics.stroke_secondary_jitter > 0.0;
        if color_active {
            push(localizer.text(MessageId::BRUSH_SETTINGS_SECTION_COLOR));
        }
    }
    let responds = |brush, id| tool_settings::value(brush, id).is_some_and(|amount| amount != 0.0);
    for entry in tool_settings::dynamics().filter(|entry| responds(before, entry.id) && !responds(after, entry.id)) {
        let Some(setting) = tool_settings::label_for(entry.id, localizer).filter(|setting| !dropped.contains(setting)) else { continue };
        let response = tool_settings::words::grouped(&setting, &localizer.text(PenInput::of(entry.sensor).label()), localizer);
        if !dropped.contains(&response) { dropped.push(response); }
    }
    dropped
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushTypeView {
    pub label: Arc<str>,
    pub description: Arc<str>,
    pub current: BrushType,
    pub default: BrushType,
    pub changed: bool,
    pub default_tooltip: Arc<str>,
    pub options: Vec<BrushTypeOption>,
    pub menu: Vec<BrushRowMenuItem>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushTypeOption {
    pub kind: BrushType,
    pub label: Arc<str>,
    pub description: Arc<str>,
    pub selected: bool,
    pub action: crate::UiAction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PictureColorTarget { Tip, Texture }

impl PictureColorTarget {
    pub const fn setting_id(self) -> &'static str {
        match self { Self::Tip => "tip_picture_colors", Self::Texture => "texture_picture_colors" }
    }

    pub(crate) fn for_setting(id: &str) -> Option<Self> {
        match id {
            "tip_picture_colors" => Some(Self::Tip),
            "texture_picture_colors" => Some(Self::Texture),
            _ => None,
        }
    }
}

fn resolve_picture_kind(
    loaded: Option<layer_core::tip_masks::PictureKind>,
    current: Option<layer_core::PictureColor>,
    default: Option<layer_core::PictureColor>,
) -> Option<layer_core::tip_masks::PictureKind> {
    if let Some(kind) = loaded { return kind.default_color().map(|_| kind); }
    match current.filter(|color| color.is_active()).or(default.filter(|color| color.is_active()))? {
        layer_core::PictureColor::Picture => Some(layer_core::tip_masks::PictureKind::Rgba),
        layer_core::PictureColor::SecondColor => Some(layer_core::tip_masks::PictureKind::GrayAlpha),
        layer_core::PictureColor::Main => None,
    }
}

pub(crate) fn tip_picture_kind(
    papers: &crate::paper_library::PaperLibrary,
    asset: &str,
    current: Option<layer_core::PictureColor>,
    default: Option<layer_core::PictureColor>,
) -> Option<layer_core::tip_masks::PictureKind> {
    let raw = layer_core::tip_masks::tip_id_from_asset(asset)?;
    resolve_picture_kind(papers.tip_kind(raw), current, default)
}

pub(crate) fn texture_picture_kind(
    papers: &crate::paper_library::PaperLibrary,
    asset: &str,
    current: Option<layer_core::PictureColor>,
    default: Option<layer_core::PictureColor>,
) -> Option<layer_core::tip_masks::PictureKind> {
    if !SavedBrushTexture::custom_file_asset(asset) { return None; }
    let raw = layer_core::paper::paper_id_from_asset(asset)?;
    resolve_picture_kind(papers.texture_kind(raw), current, default)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TipTarget {
    #[default]
    Primary,
    Second,
}

impl TipTarget {
    fn labels(self, on_its_page: bool) -> [MessageId; 3] {
        if self == Self::Primary || on_its_page {
            [MessageId::BRUSH_SETTINGS_TIP_SHAPE, MessageId::BRUSH_SETTINGS_TIP_IMAGES, MessageId::BRUSH_SETTINGS_TIP_ORDER]
        } else {
            [MessageId::BRUSH_SETTINGS_SECOND_TIP_SHAPE, MessageId::BRUSH_SETTINGS_SECOND_TIP_IMAGES, MessageId::BRUSH_SETTINGS_SECOND_TIP_ORDER]
        }
    }

    pub fn setting_id(self) -> &'static str {
        match self {
            Self::Primary => "tip",
            Self::Second => "second_tip",
        }
    }

    pub fn texture_id(self) -> &'static str {
        match self {
            Self::Primary => "texture",
            Self::Second => "second_texture",
        }
    }

    pub(crate) fn order_id(self) -> &'static str {
        match self {
            Self::Primary => "tip_order",
            Self::Second => "second_tip_order",
        }
    }

    pub(crate) fn for_setting(id: &str) -> Option<(Self, bool)> {
        [Self::Primary, Self::Second].into_iter().find_map(|target| {
            if id == target.setting_id() {
                Some((target, false))
            } else {
                (id == target.order_id()).then_some((target, true))
            }
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushTipShape {
    #[default]
    Round,
    Image,
    Images,
}

fn lenient_picture_color<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<layer_core::PictureColor>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value.as_str().and_then(layer_core::PictureColor::from_id))
}

fn lenient_picture_colors<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<Option<layer_core::PictureColor>>, D::Error> {
    let Ok(serde_json::Value::Array(items)) = serde_json::Value::deserialize(deserializer) else {
        return Ok(Vec::new());
    };
    let colors: Vec<_> = items.iter().map(|v| v.as_str().and_then(layer_core::PictureColor::from_id)).collect();
    Ok(if colors.iter().any(Option::is_some) { colors } else { Vec::new() })
}

fn valid_slot_id(text: &str) -> bool {
    (1..=64).contains(&text.len()) && text.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SavedBrushTip {
    Round,
    Image {
        asset: String,
        #[serde(default, deserialize_with = "lenient_picture_color", skip_serializing_if = "Option::is_none")]
        color: Option<layer_core::PictureColor>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        slot_id: Option<String>,
    },
    Images {
        assets: Vec<String>,
        #[serde(default)]
        order: layer_core::BrushTipOrder,
        #[serde(default, deserialize_with = "crate::lenient::or_default", skip_serializing_if = "Vec::is_empty")]
        weights: Vec<Option<f32>>,
        #[serde(default, deserialize_with = "lenient_picture_colors", skip_serializing_if = "Vec::is_empty")]
        colors: Vec<Option<layer_core::PictureColor>>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        slot_ids: Vec<Option<String>>,
    },
}

fn valid_weight(weight: f32) -> bool { (layer_core::recipe::table::WEIGHT[0]..=layer_core::recipe::table::WEIGHT[1]).contains(&f64::from(weight)) }

pub(crate) fn saved_tip<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<SavedBrushTip>, D::Error> {
    Ok(SavedBrushTip::from_saved(&serde_json::Value::deserialize(deserializer)?))
}

pub(crate) fn saved_tips<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<std::collections::BTreeMap<u32, SavedBrushTip>, D::Error> {
    Ok(match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::Object(entries) => entries.iter()
            .filter_map(|(id, tip)| Some((id.parse().ok()?, SavedBrushTip::from_saved(tip)?)))
            .collect(),
        _ => std::collections::BTreeMap::new(),
    })
}

impl SavedBrushTip {
    pub fn image(asset: String) -> Self {
        Self::Image { asset, color: None, slot_id: None }
    }

    pub fn images(assets: Vec<String>, order: layer_core::BrushTipOrder) -> Self {
        Self::Images { assets, order, weights: Vec::new(), colors: Vec::new(), slot_ids: Vec::new() }
    }

    pub(crate) fn weight_at(&self, index: usize) -> Option<f32> {
        match self {
            Self::Images { weights, .. } => weights.get(index).copied().flatten().filter(|weight| valid_weight(*weight)),
            _ => None,
        }
    }

    pub(crate) fn weight(&self, index: usize) -> f32 { self.weight_at(index).unwrap_or(1.0) }

    pub(crate) fn weighed(self, weight: impl Fn(usize) -> f32) -> Self {
        match self {
            Self::Images { assets, order, colors, slot_ids, .. } => {
                let weights = (0..assets.len()).map(|index| Some(weight(index))).collect();
                Self::canonical_images(assets, order, weights, colors, slot_ids)
            }
            single => single,
        }
    }

    pub(crate) fn in_order(self, order: layer_core::BrushTipOrder) -> Self {
        match self {
            Self::Round => Self::images(vec![layer_core::ROUGH_BLOB_TIP_ASSET.into()], order),
            Self::Image { asset, color, slot_id } => Self::canonical_images(vec![asset], order, Vec::new(), vec![color], vec![slot_id]),
            Self::Images { assets, weights, colors, slot_ids, .. } => Self::canonical_images(assets, order, weights, colors, slot_ids),
        }
    }

    pub(crate) fn with_first_image(self, asset: String) -> Self {
        match self {
            Self::Images { mut assets, order, mut weights, mut colors, mut slot_ids } if !assets.is_empty() => {
                match assets.iter().position(|existing| *existing == asset) {
                    Some(index) => {
                        assets.swap(0, index);
                        if weights.len() == assets.len() { weights.swap(0, index); }
                        if colors.len() == assets.len() { colors.swap(0, index); }
                        if slot_ids.len() == assets.len() { slot_ids.swap(0, index); }
                    }
                    None => {
                        assets[0] = asset;
                        if let Some(first) = weights.first_mut() { *first = None; }
                        if let Some(first) = colors.first_mut() { *first = None; }
                        if let Some(first) = slot_ids.first_mut() { *first = None; }
                    }
                }
                Self::canonical_images(assets, order, weights, colors, slot_ids)
            }
            _ => Self::image(asset),
        }
    }

    pub(crate) fn canonical_images(
        assets: Vec<String>,
        order: layer_core::BrushTipOrder,
        mut weights: Vec<Option<f32>>,
        mut colors: Vec<Option<layer_core::PictureColor>>,
        mut slot_ids: Vec<Option<String>>,
    ) -> Self {
        if weights.len() != assets.len() || !weights.iter().any(Option::is_some) {
            weights.clear();
        }
        if colors.len() != assets.len() || !colors.iter().any(Option::is_some) {
            colors.clear();
        }
        if slot_ids.len() != assets.len() || !slot_ids.iter().any(Option::is_some) {
            slot_ids.clear();
        }
        Self::Images { assets, order, weights, colors, slot_ids }
    }

    fn from_saved(value: &serde_json::Value) -> Option<Self> {
        let color_for = |asset: &str, raw: Option<&serde_json::Value>| -> Option<layer_core::PictureColor> {
            layer_core::tip_masks::tip_id_from_asset(asset)?;
            raw.and_then(serde_json::Value::as_str).and_then(layer_core::PictureColor::from_id)
        };
        let slot_for = |raw: Option<&serde_json::Value>| -> Option<String> {
            raw.and_then(serde_json::Value::as_str).filter(|s| valid_slot_id(s)).map(str::to_owned)
        };
        let tip = match value.get("kind")?.as_str()? {
            "round" => Self::Round,
            "image" => {
                let asset: String = value.get("asset")?.as_str()?.into();
                Self::Image {
                    color: color_for(&asset, value.get("color")),
                    slot_id: slot_for(value.get("slot_id")),
                    asset,
                }
            }
            "images" => {
                let raw_assets = value.get("assets")?.as_array()?;
                let raw_weights: Vec<f32> = value.get("weights").and_then(|weights| serde_json::from_value(weights.clone()).ok())
                    .filter(|weights: &Vec<f32>| weights.len() == raw_assets.len() && weights.iter().copied().all(valid_weight)).unwrap_or_default();
                let raw_colors = value.get("colors").and_then(serde_json::Value::as_array);
                let raw_ids = value.get("slot_ids").and_then(serde_json::Value::as_array);
                let (mut assets, mut weights, mut colors, mut slot_ids) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
                for (i, item) in raw_assets.iter().enumerate() {
                    let Some(asset) = item.as_str().filter(|asset| Self::valid_asset(asset)) else { continue };
                    assets.push(asset.to_owned());
                    weights.push(raw_weights.get(i).copied());
                    colors.push(color_for(asset, raw_colors.and_then(|c| c.get(i))));
                    slot_ids.push(slot_for(raw_ids.and_then(|ids| ids.get(i))));
                }
                let order = value.get("order").and_then(|order| serde_json::from_value(order.clone()).ok()).unwrap_or_default();
                Self::canonical_images(assets, order, weights, colors, slot_ids)
            }
            _ => return None,
        };
        tip.is_valid().then_some(tip)
    }

    pub(crate) fn valid_asset(asset: &str) -> bool {
        layer_core::tip_masks::is_builtin_tip(asset)
            || layer_core::tip_masks::tip_id_from_asset(asset)
                .is_some_and(crate::paper_library::valid_paper_id)
    }

    pub(crate) fn of_brush(brush: &BrushSnapshot, target: TipTarget) -> Self {
        let (tip, images) = match (target, &brush.second_brush) {
            (TipTarget::Primary, _) => (Self::from_brush_primary(brush), &brush.tip_images),
            (TipTarget::Second, Some(second)) => (Self::from_tip(&second.brush.tip), &second.brush.tip_images),
            (TipTarget::Second, None) => return tool_settings::second_tip_image(brush).map_or(Self::Round, Self::from_tip),
        };
        if images.iter().all(|image| image.weight == 1.0) { tip } else { tip.weighed(|index| images.get(index).map_or(1.0, |image| image.weight)) }
    }

    pub(crate) fn from_tip(tip: &layer_core::BrushTip) -> Self {
        match tip {
            layer_core::BrushTip::AnalyticEllipse => Self::Round,
            layer_core::BrushTip::Mask(asset) => Self::image(asset.0.to_string()),
            layer_core::BrushTip::Masks { assets, order } => Self::images(
                assets.iter().map(|a| a.0.to_string()).collect(),
                *order,
            ),
        }
    }

    fn from_brush_primary(brush: &layer_core::BrushSnapshot) -> Self {
        let keep_ids = brush.tip_ids.len() == brush.tip.assets().len()
            && (brush.has_colored_tip() || !brush.tip_images.is_empty());
        let id_at = |i: usize| -> Option<String> {
            keep_ids
                .then(|| brush.tip_ids.get(i).map(AsRef::as_ref))
                .flatten()
                .filter(|id| valid_slot_id(id))
                .map(str::to_owned)
        };
        match &brush.tip {
            layer_core::BrushTip::AnalyticEllipse => Self::Round,
            layer_core::BrushTip::Mask(asset) => Self::Image {
                asset: asset.0.to_string(),
                color: brush.tip_color(0),
                slot_id: id_at(0),
            },
            layer_core::BrushTip::Masks { assets, order } => {
                let colors: Vec<_> = (0..assets.len()).map(|i| brush.tip_color(i)).collect();
                let slot_ids: Vec<_> = (0..assets.len()).map(id_at).collect();
                Self::canonical_images(assets.iter().map(|a| a.0.to_string()).collect(), *order, Vec::new(), colors, slot_ids)
            }
        }
    }

    pub(crate) fn match_default_slots(self, default: &Self) -> Self {
        let default_assets = default.assets();
        let match_slots = |assets: &[String], weights: &mut [Option<f32>], colors: &mut [Option<layer_core::PictureColor>], slot_ids: &mut [Option<String>]| {
            let mut used = vec![false; default_assets.len()];
            for (i, asset) in assets.iter().enumerate() {
                if let Some(id) = slot_ids[i].as_deref()
                    && let Some(j) = (0..default_assets.len()).find(|&j| {
                        !used[j] && default_assets[j] == *asset && default.slot_id_at(j) == Some(id)
                    })
                {
                    used[j] = true;
                    weights[i] = weights[i].or(Some(default.weight(j)));
                }
            }
            for (i, asset) in assets.iter().enumerate() {
                if slot_ids[i].is_some() {
                    continue;
                }
                if let Some(j) = (0..default_assets.len()).find(|&j| !used[j] && default_assets[j] == *asset) {
                    used[j] = true;
                    weights[i] = weights[i].or(Some(default.weight(j)));
                    slot_ids[i] = default.slot_id_at(j).map(str::to_owned);
                    if colors[i].is_none() {
                        colors[i] = default.color_at(j);
                    }
                }
            }
        };
        match self {
            Self::Round => Self::Round,
            Self::Image { asset, color, slot_id } => {
                let mut colors = [color];
                let mut slot_ids = [slot_id];
                match_slots(std::slice::from_ref(&asset), &mut [None], &mut colors, &mut slot_ids);
                Self::Image { asset, color: colors[0], slot_id: slot_ids[0].take() }
            }
            Self::Images { assets, order, weights, colors, slot_ids } => {
                let mut weights: Vec<_> = (0..assets.len()).map(|i| weights.get(i).copied().flatten()).collect();
                let mut colors: Vec<_> = (0..assets.len()).map(|i| colors.get(i).copied().flatten()).collect();
                let mut slot_ids: Vec<_> = (0..assets.len()).map(|i| slot_ids.get(i).cloned().flatten()).collect();
                match_slots(&assets, &mut weights, &mut colors, &mut slot_ids);
                if (0..default_assets.len()).all(|j| default.weight(j) == 1.0) && weights.iter().all(|weight| weight.unwrap_or(1.0) == 1.0) {
                    weights.clear();
                } else {
                    for weight in &mut weights { *weight = Some(weight.unwrap_or(1.0)); }
                }
                Self::canonical_images(assets, order, weights, colors, slot_ids)
            }
        }
    }

    pub(crate) fn without_colors(self) -> Self {
        match self {
            Self::Round => Self::Round,
            Self::Image { asset, slot_id, .. } => Self::Image { asset, color: None, slot_id },
            Self::Images { assets, order, weights, slot_ids, .. } => Self::Images { assets, order, weights, colors: Vec::new(), slot_ids },
        }
    }

    pub(crate) fn has_color(&self) -> bool {
        match self {
            Self::Round => false,
            Self::Image { color, .. } => color.is_some(),
            Self::Images { colors, .. } => colors.iter().any(Option::is_some),
        }
    }

    pub(crate) fn has_active_color(&self) -> bool {
        match self {
            Self::Round => false,
            Self::Image { color, .. } => color.is_some_and(layer_core::PictureColor::is_active),
            Self::Images { colors, .. } => colors.iter().any(|color| color.is_some_and(layer_core::PictureColor::is_active)),
        }
    }

    pub(crate) fn default_color_for(&self, asset: &str, slot_id: Option<&str>, index: usize) -> Option<layer_core::PictureColor> {
        let assets = self.assets();
        if let Some(id) = slot_id
            && let Some(j) = (0..assets.len()).find(|&j| assets[j] == asset && self.slot_id_at(j) == Some(id))
        {
            return self.color_at(j);
        }
        if assets.get(index).map(String::as_str) == Some(asset) {
            return self.color_at(index);
        }
        assets.iter().position(|existing| existing == asset).and_then(|j| self.color_at(j))
    }

    pub(crate) fn default_picture_colors_on(&self, papers: &crate::paper_library::PaperLibrary) -> bool {
        let capable = self.has_color()
            || self.assets().iter().enumerate().any(|(i, asset)| tip_picture_kind(papers, asset, self.color_at(i), self.color_at(i)).is_some());
        !capable || self.has_active_color()
    }

    pub(crate) fn with_picture_colors(
        &self,
        enabled: bool,
        mut kind_at: impl FnMut(usize, &str) -> Option<layer_core::tip_masks::PictureKind>,
    ) -> Self {
        let mut pick = |i: usize, asset: &str, existing: Option<layer_core::PictureColor>| match kind_at(i, asset).and_then(layer_core::tip_masks::PictureKind::default_color) {
            Some(default) => Some(if enabled { default } else { layer_core::PictureColor::Main }),
            None => existing,
        };
        match self {
            Self::Round => Self::Round,
            Self::Image { asset, color, slot_id } => Self::Image { asset: asset.clone(), color: pick(0, asset, *color), slot_id: slot_id.clone() },
            Self::Images { assets, order, weights, colors, slot_ids } => {
                let next_colors = assets.iter().enumerate().map(|(i, asset)| pick(i, asset, colors.get(i).copied().flatten())).collect();
                Self::canonical_images(assets.clone(), *order, weights.clone(), next_colors, slot_ids.clone())
            }
        }
    }

    pub(crate) fn color_at(&self, index: usize) -> Option<layer_core::PictureColor> {
        match self {
            Self::Round => None,
            Self::Image { color, .. } => (index == 0).then_some(*color).flatten(),
            Self::Images { colors, .. } => colors.get(index).copied().flatten(),
        }
    }

    pub(crate) fn slot_id_at(&self, index: usize) -> Option<&str> {
        match self {
            Self::Round => None,
            Self::Image { slot_id, .. } => (index == 0).then_some(slot_id.as_deref()).flatten(),
            Self::Images { slot_ids, .. } => slot_ids.get(index).and_then(Option::as_deref),
        }
    }

    pub(crate) fn is_valid(&self) -> bool {
        let color_ok = |asset: &str, color: Option<layer_core::PictureColor>| {
            color.is_none() || layer_core::tip_masks::tip_id_from_asset(asset).is_some()
        };
        match self {
            Self::Round => true,
            Self::Image { asset, color, slot_id } => {
                Self::valid_asset(asset)
                    && color_ok(asset, *color)
                    && slot_id.as_deref().is_none_or(valid_slot_id)
            }
            Self::Images { assets, colors, slot_ids, .. } => {
                (1..=layer_core::MAX_BRUSH_TIP_IMAGES).contains(&assets.len())
                    && assets.iter().all(|a| Self::valid_asset(a))
                    && (colors.is_empty() || colors.len() == assets.len())
                    && (slot_ids.is_empty() || slot_ids.len() == assets.len())
                    && colors.iter().enumerate().all(|(i, c)| color_ok(&assets[i], *c))
                    && slot_ids.iter().all(|id| id.as_deref().is_none_or(valid_slot_id))
            }
        }
    }

    pub(crate) fn to_brush_tip(&self) -> layer_core::BrushTip {
        match self {
            Self::Round => layer_core::BrushTip::AnalyticEllipse,
            Self::Image { asset, .. } => layer_core::BrushTip::Mask(layer_core::AssetId::from(asset.as_str())),
            Self::Images { assets, order, .. } => layer_core::BrushTip::Masks {
                assets: assets.iter().map(|a| layer_core::AssetId::from(a.as_str())).collect(),
                order: *order,
            },
        }
    }

    pub(crate) fn apply_primary(&self, brush: &mut BrushSnapshot) {
        let tip = self.to_brush_tip();
        let ids: Vec<Arc<str>> = match self {
            Self::Round => Vec::new(),
            Self::Image { slot_id: Some(id), .. } => vec![Arc::from(id.as_str())],
            Self::Images { slot_ids, .. } if !slot_ids.is_empty() => {
                slot_ids.iter().map(|id| Arc::from(id.as_deref().unwrap_or(""))).collect()
            }
            _ => Vec::new(),
        };
        crate::tool_settings::set_tip_image_with_ids(brush, tip, &ids);
        crate::tool_settings::weigh_tip_images(brush, TipTarget::Primary, |index| self.weight_at(index));
        let len = brush.tip.assets().len();
        brush.tip_colors = if self.has_color() && len > 0 {
            (0..len).map(|i| self.color_at(i)).collect()
        } else {
            Default::default()
        };
        if !ids.is_empty() {
            brush.tip_ids = ids.into();
        }
    }

    pub(crate) fn shape(&self) -> BrushTipShape {
        match self {
            Self::Round => BrushTipShape::Round,
            Self::Image { .. } => BrushTipShape::Image,
            Self::Images { .. } => BrushTipShape::Images,
        }
    }

    pub(crate) fn assets(&self) -> &[String] {
        match self {
            Self::Round => &[],
            Self::Image { asset, .. } => std::slice::from_ref(asset),
            Self::Images { assets, .. } => assets,
        }
    }

    pub(crate) fn order(&self) -> Option<layer_core::BrushTipOrder> {
        match self {
            Self::Images { order, .. } => Some(*order),
            _ => None,
        }
    }
}

pub(crate) const BUILTIN_TIP_CATALOG: [(&str, MessageId); 300] = [
    (layer_core::ROUGH_BLOB_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_ROUGH_BLOB),
    (layer_core::SPLATTER_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_SPLATTER),
    (layer_core::BRISTLE_LINES_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_BRISTLE_LINES),
    (layer_core::NARROW_ELLIPSE_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_NARROW_ELLIPSE),
    (layer_core::LEAF_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_LEAF),
    (layer_core::SCATTERED_DOTS_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_SCATTERED_DOTS),
    (layer_core::WATERCOLOR_TIP_TEXTURE_ASSET, MessageId::BRUSH_SETTINGS_TIP_WATERCOLOR),
    (layer_core::tip_masks::SPLIT_LEAD_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_SPLIT_LEAD),
    (layer_core::tip_masks::CHISEL_FELT_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_CHISEL_FELT),
    (layer_core::tip_masks::BULLET_FELT_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_BULLET_FELT),
    (layer_core::tip_masks::INK_HAIRS_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_INK_HAIRS),
    (layer_core::tip_masks::PAINT_FELT_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_PAINT_FELT),
    (layer_core::tip_masks::SOOT_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_SOOT),
    (layer_core::tip_masks::POWDER_CAKE_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_POWDER_CAKE),
    (layer_core::tip_masks::WAX_STICK_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_WAX_STICK),
    (layer_core::tip_masks::SCUMBLE_RAG_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_SCUMBLE_RAG),
    (layer_core::tip_masks::SPRAY_MIST_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_SPRAY_MIST),
    (layer_core::tip_masks::PAINT_DROPS_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_PAINT_DROPS),
    (layer_core::tip_masks::BRIGHT_BRISTLES_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_BRIGHT_BRISTLES),
    (layer_core::tip_masks::GOUACHE_FLAT_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_GOUACHE_FLAT),
    (layer_core::tip_masks::HOG_BRISTLES_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_HOG_BRISTLES),
    (layer_core::tip_masks::SOFT_FLAT_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_SOFT_FLAT),
    (layer_core::tip_masks::ROUND_BRISTLES_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_ROUND_BRISTLES),
    (layer_core::tip_masks::KNIFE_EDGE_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_KNIFE_EDGE),
    (layer_core::tip_masks::SMALL_DAB_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_SMALL_DAB),
    (layer_core::tip_masks::CLOTH_PAD_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_CLOTH_PAD),
    (layer_core::tip_masks::DRY_BRISTLES_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_DRY_BRISTLES),
    (layer_core::tip_masks::LOADED_BRISTLES_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_LOADED_BRISTLES),
    (layer_core::tip_masks::SMEAR_COMB_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_SMEAR_COMB),
    (layer_core::tip_masks::SPLIT_LEAD_NATURAL_TIP_ASSET, MessageId::BRUSH_PRESET_SKETCHER),
    (layer_core::tip_masks::INK_SPLASH_NATURAL_01_TIP_ASSET, MessageId::BRUSH_PRESET_INK_SPLASH),
    (layer_core::tip_masks::INK_SPLASH_NATURAL_02_TIP_ASSET, MessageId::BRUSH_PRESET_INK_SPLASH),
    (layer_core::tip_masks::INK_SPLASH_NATURAL_03_TIP_ASSET, MessageId::BRUSH_PRESET_INK_SPLASH),
    (layer_core::tip_masks::INK_SPLASH_NATURAL_04_TIP_ASSET, MessageId::BRUSH_PRESET_INK_SPLASH),
    (layer_core::tip_masks::INK_SPLASH_NATURAL_05_TIP_ASSET, MessageId::BRUSH_PRESET_INK_SPLASH),
    (layer_core::tip_masks::INK_SPLASH_NATURAL_06_TIP_ASSET, MessageId::BRUSH_PRESET_INK_SPLASH),
    (layer_core::tip_masks::CHISEL_FELT_NATURAL_TIP_ASSET, MessageId::BRUSH_PRESET_CHISEL),
    (layer_core::tip_masks::BULLET_FELT_NATURAL_TIP_ASSET, MessageId::BRUSH_PRESET_BULLET_TIP),
    (layer_core::tip_masks::PAINT_FELT_NATURAL_TIP_ASSET, MessageId::BRUSH_PRESET_PAINT_MARKER),
    (layer_core::tip_masks::SOOT_NATURAL_TIP_ASSET, MessageId::BRUSH_PRESET_SMOKY),
    (layer_core::tip_masks::WAX_STICK_NATURAL_TIP_ASSET, MessageId::BRUSH_PRESET_OIL_STICK),
    (layer_core::tip_masks::GOUACHE_FLAT_NATURAL_TIP_ASSET, MessageId::BRUSH_PRESET_GOUACHE_FLAT),
    (layer_core::tip_masks::SMALL_DAB_NATURAL_TIP_ASSET, MessageId::BRUSH_PRESET_SPOTTER),
    (layer_core::tip_masks::GOUACHE_FILBERT_FULL_01_TIP_ASSET, MessageId::BRUSH_PRESET_TEA_GOUACHE_WASH),
    (layer_core::tip_masks::GOUACHE_FILBERT_FULL_02_TIP_ASSET, MessageId::BRUSH_PRESET_TEA_GOUACHE_WASH),
    (layer_core::tip_masks::GOUACHE_FILBERT_FULL_03_TIP_ASSET, MessageId::BRUSH_PRESET_TEA_GOUACHE_WASH),
    (layer_core::tip_masks::GOUACHE_FILBERT_FULL_04_TIP_ASSET, MessageId::BRUSH_PRESET_TEA_GOUACHE_WASH),
    (layer_core::tip_masks::GOUACHE_SOFT_ORGANIC_01_TIP_ASSET, MessageId::BRUSH_PRESET_SOFT_LAYERED_GOUACHE),
    (layer_core::tip_masks::GOUACHE_SOFT_ORGANIC_02_TIP_ASSET, MessageId::BRUSH_PRESET_SOFT_LAYERED_GOUACHE),
    (layer_core::tip_masks::GOUACHE_SOFT_ORGANIC_03_TIP_ASSET, MessageId::BRUSH_PRESET_SOFT_LAYERED_GOUACHE),
    (layer_core::tip_masks::GOUACHE_SOFT_ORGANIC_04_TIP_ASSET, MessageId::BRUSH_PRESET_SOFT_LAYERED_GOUACHE),
    (layer_core::tip_masks::ACRYLIC_R2_PRESSED_FLAT_01_TIP_ASSET, MessageId::BRUSH_PRESET_DOUBLE_LOADED_ACRYLIC_FLAT),
    (layer_core::tip_masks::ACRYLIC_R2_PRESSED_FLAT_02_TIP_ASSET, MessageId::BRUSH_PRESET_DOUBLE_LOADED_ACRYLIC_FLAT),
    (layer_core::tip_masks::ACRYLIC_R2_PRESSED_FLAT_03_TIP_ASSET, MessageId::BRUSH_PRESET_DOUBLE_LOADED_ACRYLIC_FLAT),
    (layer_core::tip_masks::ACRYLIC_R2_PRESSED_FLAT_04_TIP_ASSET, MessageId::BRUSH_PRESET_DOUBLE_LOADED_ACRYLIC_FLAT),
    (layer_core::tip_masks::ACRYLIC_R2_TWO_COLOR_SOFT_THREADS_01_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_TWO_COLOR_STREAKS),
    (layer_core::tip_masks::GOUACHE_R3_UNEQUAL_TUFT_1_01_TIP_ASSET, MessageId::BRUSH_PRESET_SCATTERED_GOUACHE),
    (layer_core::tip_masks::GOUACHE_R3_UNEQUAL_TUFT_2_01_TIP_ASSET, MessageId::BRUSH_PRESET_SCATTERED_GOUACHE),
    (layer_core::tip_masks::GOUACHE_R3_UNEQUAL_TUFT_3_01_TIP_ASSET, MessageId::BRUSH_PRESET_SCATTERED_GOUACHE),
    (layer_core::tip_masks::GOUACHE_R3_UNEQUAL_TUFT_4_01_TIP_ASSET, MessageId::BRUSH_PRESET_SCATTERED_GOUACHE),
    (layer_core::tip_masks::ACRYLIC_FAN_NATURAL_01_TIP_ASSET, MessageId::BRUSH_PRESET_ACRYLIC_FAN),
    (layer_core::tip_masks::ACRYLIC_FAN_NATURAL_02_TIP_ASSET, MessageId::BRUSH_PRESET_ACRYLIC_FAN),
    (layer_core::tip_masks::FAN_PHYSICAL_R2_01_TIP_ASSET, MessageId::BRUSH_PRESET_ACRYLIC_FAN),
    (layer_core::tip_masks::FAN_PHYSICAL_R2_02_TIP_ASSET, MessageId::BRUSH_PRESET_ACRYLIC_FAN),
    (layer_core::tip_masks::SOFT_FLAT_NATURAL_TIP_ASSET, MessageId::BRUSH_PRESET_MONGOOSE),
    (layer_core::tip_masks::LOADED_BRISTLES_NATURAL_TIP_ASSET, MessageId::BRUSH_PRESET_ALLA_PRIMA),
    (layer_core::tip_masks::OIL_R3_ROSETTE_RADIAL_IMPRESSIONS_01_TIP_ASSET, MessageId::BRUSH_PRESET_BRISTLE_DAB),
    (layer_core::tip_masks::OIL_R3_ROSETTE_RADIAL_IMPRESSIONS_02_TIP_ASSET, MessageId::BRUSH_PRESET_BRISTLE_DAB),
    (layer_core::tip_masks::OIL_R3_ROSETTE_RADIAL_IMPRESSIONS_03_TIP_ASSET, MessageId::BRUSH_PRESET_BRISTLE_DAB),
    (layer_core::tip_masks::OIL_R3_ROSETTE_RADIAL_IMPRESSIONS_04_TIP_ASSET, MessageId::BRUSH_PRESET_BRISTLE_DAB),
    (layer_core::tip_masks::OIL_FINE_ROUND_NATURAL_01_TIP_ASSET, MessageId::BRUSH_PRESET_OIL_FINE_ROUND),
    (layer_core::tip_masks::OIL_FINE_ROUND_NATURAL_02_TIP_ASSET, MessageId::BRUSH_PRESET_OIL_FINE_ROUND),
    (layer_core::tip_masks::OIL_GLAZE_NATURAL_01_TIP_ASSET, MessageId::BRUSH_PRESET_OIL_GLAZE),
    (layer_core::tip_masks::OIL_GLAZE_NATURAL_02_TIP_ASSET, MessageId::BRUSH_PRESET_OIL_GLAZE),
    (layer_core::tip_masks::SPRAY_CLOUD_01_TIP_ASSET, MessageId::BRUSH_PRESET_SPRAY_CAN),
    (layer_core::tip_masks::SPRAY_CLOUD_02_TIP_ASSET, MessageId::BRUSH_PRESET_SPRAY_CAN),
    (layer_core::tip_masks::SPRAY_CLOUD_03_TIP_ASSET, MessageId::BRUSH_PRESET_SPRAY_CAN),
    (layer_core::tip_masks::SPRAY_CLOUD_04_TIP_ASSET, MessageId::BRUSH_PRESET_SPRAY_CAN),
    (layer_core::tip_masks::SPRAY_CLOUD_05_TIP_ASSET, MessageId::BRUSH_PRESET_SPRAY_CAN),
    (layer_core::tip_masks::SPRAY_CLOUD_06_TIP_ASSET, MessageId::BRUSH_PRESET_SPRAY_CAN),
    (layer_core::tip_masks::SPRAY_CLOUD_07_TIP_ASSET, MessageId::BRUSH_PRESET_SPRAY_CAN),
    (layer_core::tip_masks::SPRAY_CLOUD_08_TIP_ASSET, MessageId::BRUSH_PRESET_SPRAY_CAN),
    (layer_core::tip_masks::HEAVY_SPLASH_NATURAL_01_TIP_ASSET, MessageId::BRUSH_PRESET_HEAVY_SPLASH),
    (layer_core::tip_masks::HEAVY_SPLASH_NATURAL_02_TIP_ASSET, MessageId::BRUSH_PRESET_HEAVY_SPLASH),
    (layer_core::tip_masks::HEAVY_SPLASH_NATURAL_03_TIP_ASSET, MessageId::BRUSH_PRESET_HEAVY_SPLASH),
    (layer_core::tip_masks::HEAVY_SPLASH_NATURAL_04_TIP_ASSET, MessageId::BRUSH_PRESET_HEAVY_SPLASH),
    (layer_core::tip_masks::HEAVY_SPLASH_NATURAL_05_TIP_ASSET, MessageId::BRUSH_PRESET_HEAVY_SPLASH),
    (layer_core::tip_masks::HEAVY_SPLASH_NATURAL_06_TIP_ASSET, MessageId::BRUSH_PRESET_HEAVY_SPLASH),
    (layer_core::tip_masks::HEAVY_SPLASH_NATURAL_07_TIP_ASSET, MessageId::BRUSH_PRESET_HEAVY_SPLASH),
    (layer_core::tip_masks::FLICKS_FLECKS_NATURAL_01_TIP_ASSET, MessageId::BRUSH_PRESET_FLICKS_FLECKS),
    (layer_core::tip_masks::FLICKS_FLECKS_NATURAL_02_TIP_ASSET, MessageId::BRUSH_PRESET_FLICKS_FLECKS),
    (layer_core::tip_masks::FLICKS_FLECKS_NATURAL_03_TIP_ASSET, MessageId::BRUSH_PRESET_FLICKS_FLECKS),
    (layer_core::tip_masks::FLICKS_FLECKS_NATURAL_04_TIP_ASSET, MessageId::BRUSH_PRESET_FLICKS_FLECKS),
    (layer_core::tip_masks::FLICKS_FLECKS_NATURAL_05_TIP_ASSET, MessageId::BRUSH_PRESET_FLICKS_FLECKS),
    (layer_core::tip_masks::FLICKS_FLECKS_NATURAL_06_TIP_ASSET, MessageId::BRUSH_PRESET_FLICKS_FLECKS),
    (layer_core::tip_masks::FLICKS_FLECKS_NATURAL_07_TIP_ASSET, MessageId::BRUSH_PRESET_FLICKS_FLECKS),
    (layer_core::tip_masks::FLICKS_FLECKS_NATURAL_08_TIP_ASSET, MessageId::BRUSH_PRESET_FLICKS_FLECKS),
    (layer_core::tip_masks::SEA_SPONGE_NATURAL_01_TIP_ASSET, MessageId::BRUSH_PRESET_SEA_SPONGE),
    (layer_core::tip_masks::SEA_SPONGE_NATURAL_02_TIP_ASSET, MessageId::BRUSH_PRESET_SEA_SPONGE),
    (layer_core::tip_masks::SEA_SPONGE_NATURAL_03_TIP_ASSET, MessageId::BRUSH_PRESET_SEA_SPONGE),
    (layer_core::tip_masks::SEA_SPONGE_NATURAL_04_TIP_ASSET, MessageId::BRUSH_PRESET_SEA_SPONGE),
    (layer_core::tip_masks::SEA_SPONGE_NATURAL_05_TIP_ASSET, MessageId::BRUSH_PRESET_SEA_SPONGE),
    (layer_core::tip_masks::SEA_SPONGE_NATURAL_06_TIP_ASSET, MessageId::BRUSH_PRESET_SEA_SPONGE),
    (layer_core::tip_masks::SEA_SPONGE_NATURAL_07_TIP_ASSET, MessageId::BRUSH_PRESET_SEA_SPONGE),
    (layer_core::tip_masks::SEA_SPONGE_NATURAL_08_TIP_ASSET, MessageId::BRUSH_PRESET_SEA_SPONGE),
    (layer_core::tip_masks::TOOTHBRUSH_NATURAL_01_TIP_ASSET, MessageId::BRUSH_PRESET_TOOTHBRUSH_SPRAY),
    (layer_core::tip_masks::TOOTHBRUSH_NATURAL_02_TIP_ASSET, MessageId::BRUSH_PRESET_TOOTHBRUSH_SPRAY),
    (layer_core::tip_masks::TOOTHBRUSH_NATURAL_03_TIP_ASSET, MessageId::BRUSH_PRESET_TOOTHBRUSH_SPRAY),
    (layer_core::tip_masks::TOOTHBRUSH_NATURAL_04_TIP_ASSET, MessageId::BRUSH_PRESET_TOOTHBRUSH_SPRAY),
    (layer_core::tip_masks::TOOTHBRUSH_NATURAL_05_TIP_ASSET, MessageId::BRUSH_PRESET_TOOTHBRUSH_SPRAY),
    (layer_core::tip_masks::TOOTHBRUSH_NATURAL_06_TIP_ASSET, MessageId::BRUSH_PRESET_TOOTHBRUSH_SPRAY),
    (layer_core::tip_masks::TOOTHBRUSH_NATURAL_07_TIP_ASSET, MessageId::BRUSH_PRESET_TOOTHBRUSH_SPRAY),
    (layer_core::tip_masks::TOOTHBRUSH_NATURAL_08_TIP_ASSET, MessageId::BRUSH_PRESET_TOOTHBRUSH_SPRAY),
    (layer_core::tip_masks::AIRBRUSH_MISTY_GRAIN_01_TIP_ASSET, MessageId::BRUSH_PRESET_MISTY_GRAIN),
    (layer_core::tip_masks::AIRBRUSH_MISTY_GRAIN_02_TIP_ASSET, MessageId::BRUSH_PRESET_MISTY_GRAIN),
    (layer_core::tip_masks::AIRBRUSH_MISTY_GRAIN_03_TIP_ASSET, MessageId::BRUSH_PRESET_MISTY_GRAIN),
    (layer_core::tip_masks::AIRBRUSH_MISTY_GRAIN_04_TIP_ASSET, MessageId::BRUSH_PRESET_MISTY_GRAIN),
    (layer_core::tip_masks::CLOTH_PAD_NATURAL_TIP_ASSET, MessageId::BRUSH_PRESET_TEXTURED_SMEAR),
    (layer_core::tip_masks::SMEAR_COMB_NATURAL_TIP_ASSET, MessageId::BRUSH_PRESET_STREAKY_SMEAR),
    (layer_core::tip_masks::MIX_SPLIT_NATURAL_01_TIP_ASSET, MessageId::BRUSH_PRESET_SPLIT_PICKUP),
    (layer_core::tip_masks::C5_NATURAL_GRAIN_01_TIP_ASSET, MessageId::BRUSH_PRESET_CHARCOAL_DUST),
    (layer_core::tip_masks::C5_NATURAL_GRAIN_02_TIP_ASSET, MessageId::BRUSH_PRESET_CHARCOAL_DUST),
    (layer_core::tip_masks::C5_NATURAL_GRAIN_03_TIP_ASSET, MessageId::BRUSH_PRESET_CHARCOAL_DUST),
    (layer_core::tip_masks::C5_NATURAL_GRAIN_04_TIP_ASSET, MessageId::BRUSH_PRESET_CHARCOAL_DUST),
    (layer_core::tip_masks::C5_NATURAL_GRAIN_05_TIP_ASSET, MessageId::BRUSH_PRESET_CHARCOAL_DUST),
    (layer_core::tip_masks::PA5_NATURAL_GRAIN_01_TIP_ASSET, MessageId::BRUSH_PRESET_PASTEL_STIPPLE),
    (layer_core::tip_masks::PA5_NATURAL_GRAIN_02_TIP_ASSET, MessageId::BRUSH_PRESET_PASTEL_STIPPLE),
    (layer_core::tip_masks::PA5_NATURAL_GRAIN_03_TIP_ASSET, MessageId::BRUSH_PRESET_PASTEL_STIPPLE),
    (layer_core::tip_masks::PA5_NATURAL_GRAIN_04_TIP_ASSET, MessageId::BRUSH_PRESET_PASTEL_STIPPLE),
    (layer_core::tip_masks::PA5_NATURAL_GRAIN_05_TIP_ASSET, MessageId::BRUSH_PRESET_PASTEL_STIPPLE),
    (layer_core::tip_masks::PA5_NATURAL_GRAIN_06_TIP_ASSET, MessageId::BRUSH_PRESET_PASTEL_STIPPLE),
    (layer_core::tip_masks::PA5_NATURAL_GRAIN_07_TIP_ASSET, MessageId::BRUSH_PRESET_PASTEL_STIPPLE),
    (layer_core::tip_masks::SMARDEN_CRUMB_01_TIP_ASSET, MessageId::BRUSH_PRESET_SMOKY),
    (layer_core::tip_masks::SMARDEN_CRUMB_02_TIP_ASSET, MessageId::BRUSH_PRESET_SMOKY),
    (layer_core::tip_masks::SMARDEN_CRUMB_03_TIP_ASSET, MessageId::BRUSH_PRESET_SMOKY),
    (layer_core::tip_masks::SMARDEN_CRUMB_04_TIP_ASSET, MessageId::BRUSH_PRESET_SMOKY),
    (layer_core::tip_masks::GOUACHE_R3V2_01_TIP_ASSET, MessageId::BRUSH_PRESET_GOUACHE_FLAT),
    (layer_core::tip_masks::GOUACHE_R3V2_02_TIP_ASSET, MessageId::BRUSH_PRESET_GOUACHE_FLAT),
    (layer_core::tip_masks::GOUACHE_R3V2_03_TIP_ASSET, MessageId::BRUSH_PRESET_GOUACHE_FLAT),
    (layer_core::tip_masks::GOUACHE_R3V2_04_TIP_ASSET, MessageId::BRUSH_PRESET_GOUACHE_FLAT),
    (layer_core::tip_masks::ACRYLIC_ROUND_R3V1_01_TIP_ASSET, MessageId::BRUSH_PRESET_ACRYLIC_ROUND),
    (layer_core::tip_masks::ACRYLIC_ROUND_R3V1_02_TIP_ASSET, MessageId::BRUSH_PRESET_ACRYLIC_ROUND),
    (layer_core::tip_masks::ACRYLIC_ROUND_R3V1_03_TIP_ASSET, MessageId::BRUSH_PRESET_ACRYLIC_ROUND),
    (layer_core::tip_masks::ACRYLIC_ROUND_R3V1_04_TIP_ASSET, MessageId::BRUSH_PRESET_ACRYLIC_ROUND),
    (layer_core::tip_masks::THICK_OIL_PAINT_R3V2_01_TIP_ASSET, MessageId::BRUSH_PRESET_ALLA_PRIMA),
    (layer_core::tip_masks::THICK_OIL_PAINT_R3V2_02_TIP_ASSET, MessageId::BRUSH_PRESET_ALLA_PRIMA),
    (layer_core::tip_masks::THICK_OIL_PAINT_R3V2_03_TIP_ASSET, MessageId::BRUSH_PRESET_ALLA_PRIMA),
    (layer_core::tip_masks::THICK_OIL_PAINT_R3V2_04_TIP_ASSET, MessageId::BRUSH_PRESET_ALLA_PRIMA),
    (layer_core::tip_masks::OIL_PAINT_R3V1_01_TIP_ASSET, MessageId::BRUSH_PRESET_HOG_FLAT),
    (layer_core::tip_masks::OIL_PAINT_R3V1_02_TIP_ASSET, MessageId::BRUSH_PRESET_HOG_FLAT),
    (layer_core::tip_masks::OIL_PAINT_R3V1_03_TIP_ASSET, MessageId::BRUSH_PRESET_HOG_FLAT),
    (layer_core::tip_masks::OIL_PAINT_R3V1_04_TIP_ASSET, MessageId::BRUSH_PRESET_HOG_FLAT),
    (layer_core::tip_masks::MUNGRISDALE_R3V1_01_TIP_ASSET, MessageId::BRUSH_PRESET_MONGOOSE),
    (layer_core::tip_masks::MUNGRISDALE_R3V1_02_TIP_ASSET, MessageId::BRUSH_PRESET_MONGOOSE),
    (layer_core::tip_masks::MUNGRISDALE_R3V1_03_TIP_ASSET, MessageId::BRUSH_PRESET_MONGOOSE),
    (layer_core::tip_masks::MUNGRISDALE_R3V1_04_TIP_ASSET, MessageId::BRUSH_PRESET_MONGOOSE),
    (layer_core::tip_masks::PAINTING_KNIFE_R3V2_01_TIP_ASSET, MessageId::BRUSH_PRESET_PAINTING_KNIFE),
    (layer_core::tip_masks::PAINTING_KNIFE_R3V2_02_TIP_ASSET, MessageId::BRUSH_PRESET_PAINTING_KNIFE),
    (layer_core::tip_masks::PAINTING_KNIFE_R3V2_03_TIP_ASSET, MessageId::BRUSH_PRESET_PAINTING_KNIFE),
    (layer_core::tip_masks::PAINTING_KNIFE_R3V2_04_TIP_ASSET, MessageId::BRUSH_PRESET_PAINTING_KNIFE),
    (layer_core::tip_masks::SOFT_LAYERED_GOUACHE_R3V2_01_TIP_ASSET, MessageId::BRUSH_PRESET_SOFT_LAYERED_GOUACHE),
    (layer_core::tip_masks::SOFT_LAYERED_GOUACHE_R3V2_02_TIP_ASSET, MessageId::BRUSH_PRESET_SOFT_LAYERED_GOUACHE),
    (layer_core::tip_masks::SOFT_LAYERED_GOUACHE_R3V2_03_TIP_ASSET, MessageId::BRUSH_PRESET_SOFT_LAYERED_GOUACHE),
    (layer_core::tip_masks::SOFT_LAYERED_GOUACHE_R3V2_04_TIP_ASSET, MessageId::BRUSH_PRESET_SOFT_LAYERED_GOUACHE),
    (layer_core::tip_masks::DOUBLE_LOADED_ACRYLIC_FLAT_R3V2_01_TIP_ASSET, MessageId::BRUSH_PRESET_DOUBLE_LOADED_ACRYLIC_FLAT),
    (layer_core::tip_masks::DOUBLE_LOADED_ACRYLIC_FLAT_R3V2_02_TIP_ASSET, MessageId::BRUSH_PRESET_DOUBLE_LOADED_ACRYLIC_FLAT),
    (layer_core::tip_masks::DOUBLE_LOADED_ACRYLIC_FLAT_R3V2_03_TIP_ASSET, MessageId::BRUSH_PRESET_DOUBLE_LOADED_ACRYLIC_FLAT),
    (layer_core::tip_masks::DOUBLE_LOADED_ACRYLIC_FLAT_R3V2_04_TIP_ASSET, MessageId::BRUSH_PRESET_DOUBLE_LOADED_ACRYLIC_FLAT),
    (layer_core::tip_masks::DOUBLE_LOADED_ACRYLIC_FLAT_R3V2_COLOR_01_TIP_ASSET, MessageId::BRUSH_PRESET_DOUBLE_LOADED_ACRYLIC_FLAT),
    (layer_core::tip_masks::THRUMPTON_R2_01_TIP_ASSET, MessageId::BRUSH_PRESET_SCUMBLE),
    (layer_core::tip_masks::THRUMPTON_R2_02_TIP_ASSET, MessageId::BRUSH_PRESET_SCUMBLE),
    (layer_core::tip_masks::THRUMPTON_R2_03_TIP_ASSET, MessageId::BRUSH_PRESET_SCUMBLE),
    (layer_core::tip_masks::THRUMPTON_R2_04_TIP_ASSET, MessageId::BRUSH_PRESET_SCUMBLE),
    (layer_core::tip_masks::BRIGHTLING_R3V1_01_TIP_ASSET, MessageId::BRUSH_PRESET_BRIGHT),
    (layer_core::tip_masks::BRIGHTLING_R3V1_02_TIP_ASSET, MessageId::BRUSH_PRESET_BRIGHT),
    (layer_core::tip_masks::BRIGHTLING_R3V1_03_TIP_ASSET, MessageId::BRUSH_PRESET_BRIGHT),
    (layer_core::tip_masks::BRIGHTLING_R3V1_04_TIP_ASSET, MessageId::BRUSH_PRESET_BRIGHT),
    (layer_core::tip_masks::SPOTT_BLOT_01_TIP_ASSET, MessageId::BRUSH_PRESET_SPOTTER),
    (layer_core::tip_masks::SPOTT_BLOT_02_TIP_ASSET, MessageId::BRUSH_PRESET_SPOTTER),
    (layer_core::tip_masks::SPOTT_BLOT_03_TIP_ASSET, MessageId::BRUSH_PRESET_SPOTTER),
    (layer_core::tip_masks::SPOTT_BLOT_04_TIP_ASSET, MessageId::BRUSH_PRESET_SPOTTER),
    (layer_core::tip_masks::KNEADED_ERASER_TIP_ASSET, MessageId::BRUSH_PRESET_KNEADED_ERASER),
    (layer_core::tip_masks::CHAMOIS_TIP_ASSET, MessageId::BRUSH_PRESET_CHAMOIS),
    (layer_core::tip_masks::SCRAPE_TIP_ASSET, MessageId::BRUSH_PRESET_SCRAPE),
    (layer_core::tip_masks::TORN_PAPER_TIP_ASSET, MessageId::BRUSH_PRESET_TORN_PAPER),
    (layer_core::tip_masks::PAPER_TOWEL_TIP_ASSET, MessageId::BRUSH_PRESET_PAPER_TOWEL),
    (layer_core::tip_masks::SUMI_01_TIP_ASSET, MessageId::BRUSH_PRESET_SUMI),
    (layer_core::tip_masks::SUMI_02_TIP_ASSET, MessageId::BRUSH_PRESET_SUMI),
    (layer_core::tip_masks::SUMI_03_TIP_ASSET, MessageId::BRUSH_PRESET_SUMI),
    (layer_core::tip_masks::SUMI_04_TIP_ASSET, MessageId::BRUSH_PRESET_SUMI),
    (layer_core::tip_masks::SUMI_05_TIP_ASSET, MessageId::BRUSH_PRESET_SUMI),
    (layer_core::tip_masks::SUMI_06_TIP_ASSET, MessageId::BRUSH_PRESET_SUMI),
    (layer_core::tip_masks::SUMI_07_TIP_ASSET, MessageId::BRUSH_PRESET_SUMI),
    (layer_core::tip_masks::SUMI_08_TIP_ASSET, MessageId::BRUSH_PRESET_SUMI),
    (layer_core::tip_masks::SUMI_09_TIP_ASSET, MessageId::BRUSH_PRESET_SUMI),
    (layer_core::tip_masks::SUMI_10_TIP_ASSET, MessageId::BRUSH_PRESET_SUMI),
    (layer_core::tip_masks::SUMI_11_TIP_ASSET, MessageId::BRUSH_PRESET_SUMI),
    (layer_core::tip_masks::SUMI_12_TIP_ASSET, MessageId::BRUSH_PRESET_SUMI),
    (layer_core::tip_masks::SUMI_13_TIP_ASSET, MessageId::BRUSH_PRESET_SUMI),
    (layer_core::tip_masks::SUMI_14_TIP_ASSET, MessageId::BRUSH_PRESET_SUMI),
    (layer_core::tip_masks::SUMI_15_TIP_ASSET, MessageId::BRUSH_PRESET_SUMI),
    (layer_core::tip_masks::SUMI_16_TIP_ASSET, MessageId::BRUSH_PRESET_SUMI),
    (layer_core::tip_masks::DRY_INK_TUFTS_TIP_ASSET, MessageId::BRUSH_PRESET_FLYING_WHITE),
    (layer_core::tip_masks::DRY_INK_SWEEP_TIP_ASSET, MessageId::BRUSH_PRESET_FLYING_WHITE),
    (layer_core::tip_masks::WET_SUMI_TIP_ASSET, MessageId::BRUSH_PRESET_WET_SUMI),
    (layer_core::tip_masks::SPLIT_EDGE_SUMI_TIP_ASSET, MessageId::BRUSH_PRESET_SPLIT_EDGE_SUMI),
    (layer_core::tip_masks::GRAINY_SUMI_TIP_ASSET, MessageId::BRUSH_PRESET_GRAINY_SUMI),
    (layer_core::tip_masks::SPLINTER_SUMI_TOUCH_TIP_ASSET, MessageId::BRUSH_PRESET_SPLINTER_SUMI),
    (layer_core::tip_masks::SPLINTER_SUMI_TIP_ASSET, MessageId::BRUSH_PRESET_SPLINTER_SUMI),
    (layer_core::tip_masks::SPLAYED_SUMI_TIP_ASSET, MessageId::BRUSH_PRESET_SPLAYED_SUMI),
    (layer_core::tip_masks::FADING_WASH_TIP_ASSET, MessageId::BRUSH_PRESET_FADING_WASH),
    (layer_core::tip_masks::SPLIT_LINER_TIP_ASSET, MessageId::BRUSH_PRESET_SPLIT_LINER),
    (layer_core::tip_masks::BANDED_INK_TOUCH_TIP_ASSET, MessageId::BRUSH_PRESET_BANDED_INK),
    (layer_core::tip_masks::BANDED_INK_TIP_ASSET, MessageId::BRUSH_PRESET_BANDED_INK),
    (layer_core::tip_masks::SPATTER_01_TIP_ASSET, MessageId::BRUSH_PRESET_SPATTER),
    (layer_core::tip_masks::SPATTER_02_TIP_ASSET, MessageId::BRUSH_PRESET_SPATTER),
    (layer_core::tip_masks::SPATTER_03_TIP_ASSET, MessageId::BRUSH_PRESET_SPATTER),
    (layer_core::tip_masks::SPATTER_04_TIP_ASSET, MessageId::BRUSH_PRESET_SPATTER),
    (layer_core::tip_masks::SPATTER_05_TIP_ASSET, MessageId::BRUSH_PRESET_SPATTER),
    (layer_core::tip_masks::SPATTER_06_TIP_ASSET, MessageId::BRUSH_PRESET_SPATTER),
    (layer_core::tip_masks::TOOTHBRUSH_01_TIP_ASSET, MessageId::BRUSH_PRESET_TOOTHBRUSH_SPRAY),
    (layer_core::tip_masks::TOOTHBRUSH_02_TIP_ASSET, MessageId::BRUSH_PRESET_TOOTHBRUSH_SPRAY),
    (layer_core::tip_masks::TOOTHBRUSH_03_TIP_ASSET, MessageId::BRUSH_PRESET_TOOTHBRUSH_SPRAY),
    (layer_core::tip_masks::TOOTHBRUSH_04_TIP_ASSET, MessageId::BRUSH_PRESET_TOOTHBRUSH_SPRAY),
    (layer_core::tip_masks::TOOTHBRUSH_05_TIP_ASSET, MessageId::BRUSH_PRESET_TOOTHBRUSH_SPRAY),
    (layer_core::tip_masks::TOOTHBRUSH_06_TIP_ASSET, MessageId::BRUSH_PRESET_TOOTHBRUSH_SPRAY),
    (layer_core::tip_masks::SPRAY_DROP_01_TIP_ASSET, MessageId::BRUSH_PRESET_SPRAY),
    (layer_core::tip_masks::SPRAY_DROP_02_TIP_ASSET, MessageId::BRUSH_PRESET_SPRAY),
    (layer_core::tip_masks::SPRAY_DROP_03_TIP_ASSET, MessageId::BRUSH_PRESET_SPRAY),
    (layer_core::tip_masks::SPRAY_DROP_04_TIP_ASSET, MessageId::BRUSH_PRESET_SPRAY),
    (layer_core::tip_masks::CHISEL_BRISTLES_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_BRISTLE_LINES),
    (layer_core::tip_masks::ROUNDED_MARKER_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_CHISEL_FELT),
    (layer_core::tip_masks::CHARCOAL_FLAKES_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_SOOT),
    (layer_core::tip_masks::FLAT_CHARCOAL_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_POWDER_CAKE),
    (layer_core::tip_masks::FLAT_WEAVE_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_CLOTH_PAD),
    (layer_core::tip_masks::PASTEL_CRUMBS_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_SPRAY_MIST),
    (layer_core::tip_masks::STREAKED_INK_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_INK_HAIRS),
    (layer_core::tip_masks::TORN_PIGMENT_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_ROUGH_BLOB),
    (layer_core::tip_masks::INK_CRUMBS_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_SCATTERED_DOTS),
    (layer_core::tip_masks::DUSTY_CORE_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_SOOT),
    (layer_core::tip_masks::FLYING_INK_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_PAINT_DROPS),
    (layer_core::tip_masks::SPLIT_SUMI_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_INK_HAIRS),
    (layer_core::tip_masks::FRAYED_FLAT_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_CLOTH_PAD),
    (layer_core::tip_masks::TORN_BLOOM_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_ROUGH_BLOB),
    (layer_core::tip_masks::SPLIT_FELT_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_CHISEL_FELT),
    (layer_core::tip_masks::CHALK_RIM_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_POWDER_CAKE),
    (layer_core::tip_masks::DRY_SPECKS_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_SCATTERED_DOTS),
    (layer_core::tip_masks::CHALK_DUST_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_POWDER_CAKE),
    (layer_core::tip_masks::POROUS_GOUACHE_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_ROUGH_BLOB),
    (layer_core::tip_masks::CRUMBLED_DISC_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_SCATTERED_DOTS),
    (layer_core::tip_masks::UNEVEN_TUFTS_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_BRISTLE_LINES),
    (layer_core::tip_masks::SOFT_CHARCOAL_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_POWDER_CAKE),
    (layer_core::tip_masks::CHALK_END_01_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_POWDER_CAKE),
    (layer_core::tip_masks::CHALK_END_02_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_POWDER_CAKE),
    (layer_core::tip_masks::INK_SPIT_01_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_PAINT_DROPS),
    (layer_core::tip_masks::INK_SPIT_02_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_PAINT_DROPS),
    (layer_core::tip_masks::INK_SPIT_03_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_PAINT_DROPS),
    (layer_core::tip_masks::PEN_STROKE_01_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_BRISTLE_LINES),
    (layer_core::tip_masks::PEN_STROKE_02_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_BRISTLE_LINES),
    (layer_core::tip_masks::ROLLER_PRINT_01_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_CLOTH_PAD),
    (layer_core::tip_masks::ROLLER_PRINT_02_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_CLOTH_PAD),
    (layer_core::tip_masks::LEAF_01_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_LEAF),
    (layer_core::tip_masks::LEAF_02_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_LEAF),
    (layer_core::tip_masks::LEAF_03_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_LEAF),
    (layer_core::tip_masks::RAKE_LOCK_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_BRISTLE_LINES),
    (layer_core::tip_masks::RAKE_MARKS_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_BRISTLE_LINES),
    (layer_core::tip_masks::GOUACHE_DAB_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_SMALL_DAB),
    (layer_core::tip_masks::SMOKE_CURL_01_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_SPRAY_MIST),
    (layer_core::tip_masks::SMOKE_CURL_02_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_SPRAY_MIST),
    (layer_core::tip_masks::SMOKE_CURL_03_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_SPRAY_MIST),
    (layer_core::tip_masks::CHARCOAL_SIDE_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_SOOT),
    (layer_core::tip_masks::WORN_NIB_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_PAINT_FELT),
    (layer_core::tip_masks::LONG_SLAB_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_CHISEL_FELT),
    (layer_core::tip_masks::RAGGED_DAB_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_SMALL_DAB),
    (layer_core::tip_masks::SOFT_SLAB_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_CHISEL_FELT),
    (layer_core::tip_masks::SPLAYED_TUFTS_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_DRY_BRISTLES),
    (layer_core::tip_masks::SLAB_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_CHISEL_FELT),
    (layer_core::tip_masks::VINE_STICK_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_SOOT),
    (layer_core::tip_masks::SEA_SPONGE_HEIGHT_01_TIP_ASSET, MessageId::BRUSH_PRESET_SEA_SPONGE),
    (layer_core::tip_masks::SEA_SPONGE_HEIGHT_02_TIP_ASSET, MessageId::BRUSH_PRESET_SEA_SPONGE),
    (layer_core::tip_masks::SEA_SPONGE_HEIGHT_03_TIP_ASSET, MessageId::BRUSH_PRESET_SEA_SPONGE),
    (layer_core::tip_masks::SEA_SPONGE_HEIGHT_04_TIP_ASSET, MessageId::BRUSH_PRESET_SEA_SPONGE),
    (layer_core::tip_masks::SEA_SPONGE_HEIGHT_05_TIP_ASSET, MessageId::BRUSH_PRESET_SEA_SPONGE),
    (layer_core::tip_masks::SEA_SPONGE_HEIGHT_06_TIP_ASSET, MessageId::BRUSH_PRESET_SEA_SPONGE),
    (layer_core::tip_masks::SEA_SPONGE_HEIGHT_07_TIP_ASSET, MessageId::BRUSH_PRESET_SEA_SPONGE),
    (layer_core::tip_masks::SEA_SPONGE_HEIGHT_08B_TIP_ASSET, MessageId::BRUSH_PRESET_SEA_SPONGE),
    (layer_core::tip_masks::TOOTHBRUSH_MIST_01_TIP_ASSET, MessageId::BRUSH_PRESET_TOOTHBRUSH_SPRAY),
    (layer_core::tip_masks::TOOTHBRUSH_MIST_02_TIP_ASSET, MessageId::BRUSH_PRESET_TOOTHBRUSH_SPRAY),
    (layer_core::tip_masks::TOOTHBRUSH_MIST_03_TIP_ASSET, MessageId::BRUSH_PRESET_TOOTHBRUSH_SPRAY),
    (layer_core::tip_masks::TOOTHBRUSH_MIST_04_TIP_ASSET, MessageId::BRUSH_PRESET_TOOTHBRUSH_SPRAY),
    (layer_core::tip_masks::TOOTHBRUSH_MIST_05_TIP_ASSET, MessageId::BRUSH_PRESET_TOOTHBRUSH_SPRAY),
    (layer_core::tip_masks::TOOTHBRUSH_MIST_06_TIP_ASSET, MessageId::BRUSH_PRESET_TOOTHBRUSH_SPRAY),
    (layer_core::tip_masks::TOOTHBRUSH_MIST_DROPS_01_TIP_ASSET, MessageId::BRUSH_PRESET_TOOTHBRUSH_SPRAY),
    (layer_core::tip_masks::TOOTHBRUSH_MIST_DROPS_02_TIP_ASSET, MessageId::BRUSH_PRESET_TOOTHBRUSH_SPRAY),
    (layer_core::tip_masks::TOOTHBRUSH_MIST_DROPS_03_TIP_ASSET, MessageId::BRUSH_PRESET_TOOTHBRUSH_SPRAY),
    (layer_core::tip_masks::TOOTHBRUSH_MIST_DROPS_04_TIP_ASSET, MessageId::BRUSH_PRESET_TOOTHBRUSH_SPRAY),
    (layer_core::tip_masks::TOOTHBRUSH_MIST_DROPS_05_TIP_ASSET, MessageId::BRUSH_PRESET_TOOTHBRUSH_SPRAY),
    (layer_core::tip_masks::WORN_STICK_2_TIP_ASSET, MessageId::BRUSH_PRESET_DRAGGED_CHARCOAL),
    (layer_core::tip_masks::WASH_PUDDLE_2_TIP_ASSET, MessageId::BRUSH_PRESET_GRANULATING_WASH),
    (layer_core::tip_masks::POROUS_FELT_TIP_ASSET, MessageId::BRUSH_SETTINGS_TIP_CHISEL_FELT),
];

fn builtin_tip_label(index: usize, localizer: &Localizer) -> Arc<str> {
    let label = BUILTIN_TIP_CATALOG[index].1;
    let siblings = |tips: &[(&str, MessageId)]| tips.iter().filter(|(_, other)| *other == label).count();
    if siblings(&BUILTIN_TIP_CATALOG) < 2 {
        return localizer.text(label);
    }
    let mut args = FluentArgs::new();
    args.set("name", localizer.text(label).to_string());
    args.set("number", siblings(&BUILTIN_TIP_CATALOG[..=index]));
    Arc::from(localizer.format(MessageId::BRUSH_SETTINGS_TIP_NUMBERED, &args))
}

fn tip_order_label(order: layer_core::BrushTipOrder) -> MessageId {
    match order {
        layer_core::BrushTipOrder::Repeat => MessageId::BRUSH_SETTINGS_TIP_ORDER_REPEAT,
        layer_core::BrushTipOrder::Reverse => MessageId::BRUSH_SETTINGS_TIP_ORDER_REVERSE,
        layer_core::BrushTipOrder::Random => MessageId::BRUSH_SETTINGS_TIP_ORDER_RANDOM,
        layer_core::BrushTipOrder::Once => MessageId::BRUSH_SETTINGS_TIP_ORDER_ONCE,
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushTipWellView {
    pub shape: BrushTipShape,
    pub shape_label: Arc<str>,
    pub shape_description: Arc<str>,
    pub shape_options: Vec<BrushTipShapeOption>,
    pub shape_changed: bool,
    pub shape_default_tooltip: Arc<str>,
    pub order: Option<BrushSettingsChoice>,
    pub images_label: Arc<str>,
    pub images_description: Arc<str>,
    pub pictures: Option<Box<BrushPicturesView>>,
    pub changed: bool,
    pub on: bool,
    pub menu: Vec<BrushRowMenuItem>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushTipShapeOption {
    pub shape: BrushTipShape,
    pub label: Arc<str>,
    pub tooltip: Arc<str>,
    pub selected: bool,
    pub enabled: bool,
    pub action: crate::UiAction,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SavedBrushTexture {
    #[default]
    DocumentPaper,
    Image {
        asset: String,
        #[serde(default, deserialize_with = "lenient_picture_color", skip_serializing_if = "Option::is_none")]
        color: Option<layer_core::PictureColor>,
    },
    Off,
}

pub(crate) fn saved_texture<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<SavedBrushTexture>, D::Error> {
    Ok(SavedBrushTexture::from_saved(&serde_json::Value::deserialize(deserializer)?))
}

pub(crate) fn saved_textures<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<std::collections::BTreeMap<u32, SavedBrushTexture>, D::Error> {
    Ok(match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::Object(entries) => entries.iter()
            .filter_map(|(id, texture)| Some((id.parse().ok()?, SavedBrushTexture::from_saved(texture)?)))
            .collect(),
        _ => std::collections::BTreeMap::new(),
    })
}

impl SavedBrushTexture {
    pub fn image(asset: String) -> Self {
        Self::Image { asset, color: None }
    }

    fn custom_file_asset(asset: &str) -> bool {
        !layer_core::paper::is_builtin_paper_asset(asset)
            && !layer_core::tip_masks::is_builtin_stroke_texture(asset)
            && layer_core::paper::paper_id_from_asset(asset)
                .is_some_and(crate::paper_library::valid_paper_id)
    }

    fn from_saved(value: &serde_json::Value) -> Option<Self> {
        let texture = match value.get("kind")?.as_str()? {
            "document_paper" => Self::DocumentPaper,
            "off" => Self::Off,
            "image" => {
                let asset: String = value.get("asset")?.as_str()?.into();
                let color = Self::custom_file_asset(&asset)
                    .then(|| value.get("color").and_then(serde_json::Value::as_str).and_then(layer_core::PictureColor::from_id))
                    .flatten();
                Self::Image { asset, color }
            }
            _ => return None,
        };
        texture.is_valid().then_some(texture)
    }

    pub(crate) fn valid_asset(asset: &str) -> bool {
        layer_core::paper::is_builtin_paper_asset(asset)
            || layer_core::tip_masks::is_builtin_stroke_texture(asset)
            || layer_core::paper::paper_id_from_asset(asset)
                .is_some_and(crate::paper_library::valid_paper_id)
    }

    pub(crate) fn from_grain(grain: Option<&layer_core::BrushGrain>) -> Self {
        match grain.map(|g| (g.texture.as_ref(), g.color)) {
            Some((Some(asset), color)) => Self::Image {
                asset: asset.0.to_string(),
                color: color.filter(|_| Self::custom_file_asset(&asset.0)),
            },
            Some((None, _)) => Self::DocumentPaper,
            None => Self::Off,
        }
    }

    pub(crate) fn tile_id(&self) -> &str {
        match self {
            Self::DocumentPaper => DOCUMENT_PAPER_TEXTURE,
            Self::Off => NO_TEXTURE,
            Self::Image { asset, .. } => asset,
        }
    }

    pub(crate) fn waking(self) -> Self {
        if self == Self::Off { Self::DocumentPaper } else { self }
    }

    pub(crate) fn from_asset(asset: Option<String>) -> Self {
        match asset {
            Some(asset) => Self::image(asset),
            None => Self::DocumentPaper,
        }
    }

    pub(crate) fn is_valid(&self) -> bool {
        match self {
            Self::DocumentPaper | Self::Off => true,
            Self::Image { asset, color } => Self::valid_asset(asset) && (color.is_none() || Self::custom_file_asset(asset)),
        }
    }

    pub(crate) fn asset(&self) -> Option<&str> {
        match self {
            Self::DocumentPaper | Self::Off => None,
            Self::Image { asset, .. } => Some(asset.as_str()),
        }
    }

    pub(crate) fn color(&self) -> Option<layer_core::PictureColor> {
        match self {
            Self::Image { color, .. } => *color,
            Self::DocumentPaper | Self::Off => None,
        }
    }

    pub(crate) fn has_color(&self) -> bool {
        self.color().is_some()
    }

    pub(crate) fn has_active_color(&self) -> bool {
        self.color().is_some_and(layer_core::PictureColor::is_active)
    }

    pub(crate) fn default_picture_colors_on(&self, papers: &crate::paper_library::PaperLibrary) -> bool {
        let capable = self.has_color()
            || self.asset().is_some_and(|asset| texture_picture_kind(papers, asset, self.color(), self.color()).is_some());
        !capable || self.has_active_color()
    }

    pub(crate) fn without_color(self) -> Self {
        match self {
            Self::Image { asset, .. } => Self::Image { asset, color: None },
            other => other,
        }
    }

    pub(crate) fn with_picture_color(&self, enabled: bool, kind: Option<layer_core::tip_masks::PictureKind>) -> Self {
        match (self, kind.and_then(layer_core::tip_masks::PictureKind::default_color)) {
            (Self::Image { asset, .. }, Some(default)) => Self::Image {
                asset: asset.clone(),
                color: Some(if enabled { default } else { layer_core::PictureColor::Main }),
            },
            _ => self.clone(),
        }
    }

    pub(crate) fn apply(&self, brush: &mut BrushSnapshot) {
        if tool_settings::can_go_without_texture(brush) {
            let (stamps, textured) = (brush.is_stamp(), *self != Self::Off);
            brush.grain = textured.then(|| layer_core::BrushGrain {
                texture: self.to_asset_id(),
                color: self.color().filter(|_| stamps),
                ..brush.grain.take().unwrap_or_default()
            });
            if let Some(contact) = &mut brush.contact { contact.paper = if !textured { 0.0 } else if contact.paper > 0.0 { contact.paper } else { 1.0 }; }
        } else if *self != Self::Off && let Some(grain) = &mut brush.grain {
            grain.texture = self.to_asset_id();
            grain.color = None;
        }
    }

    pub(crate) fn to_asset_id(&self) -> Option<layer_core::AssetId> {
        self.asset().map(layer_core::AssetId::from)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushTextureWellView {
    pub label: Arc<str>,
    pub description: Arc<str>,
    pub pictures: Box<BrushPicturesView>,
    pub changed: bool,
    pub default_tooltip: Arc<str>,
    pub menu: Vec<BrushRowMenuItem>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct BrushPenSectionView {
    pub note: Arc<str>,
    pub add_setting_label: Arc<str>,
    pub more_inputs_label: Arc<str>,
    pub active: Vec<BrushPenInputView>,
    pub unused: Vec<BrushPenUnusedInput>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushPenInputView {
    pub input: PenInput,
    pub label: Arc<str>,
    pub description: Arc<str>,
    pub add_tooltip: Arc<str>,
    pub icon: &'static str,
    pub expanded: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub summary: Vec<Arc<str>>,
    pub curve_target: crate::CurveEditorTarget,
    pub curve: crate::CurveEditorView,
    pub curve_changed: bool,
    pub curve_menu: Option<BrushPenCurveMenu>,
    pub bindings: Vec<BrushPenBindingView>,
    pub addable: Vec<BrushPenAddableSetting>,
    pub changed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushPenBindingView {
    pub setting_id: &'static str,
    pub dynamic_id: &'static str,
    pub name: Arc<str>,
    pub label: Arc<str>,
    pub amount: ToolSetting,
    pub changed: bool,
    pub remove: crate::UiAction,
    pub remove_tooltip: Arc<str>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushPenCurveMenu {
    pub label: Arc<str>,
    pub selected: Arc<str>,
    pub choices: Vec<BrushPenCurveChoice>,
    pub use_shared: Option<BrushPenCurveChoice>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushPenCurveChoice {
    pub label: Arc<str>,
    pub selected: bool,
    pub action: crate::UiAction,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushPenAddableSetting {
    pub setting_id: &'static str,
    pub label: Arc<str>,
    pub action: crate::UiAction,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushPenUnusedInput {
    pub input: PenInput,
    pub label: Arc<str>,
    pub description: Arc<str>,
    pub icon: &'static str,
    pub action: crate::UiAction,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BrushRowMenuItem {
    Action { label: Arc<str>, action: crate::UiAction },
    PenDynamics { label: Arc<str> },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushSettingDynamic {
    pub input: PenInput,
    pub setting: ToolSetting,
    pub name: Arc<str>,
    #[serde(skip_serializing_if = "str::is_empty")]
    pub range: Arc<str>,
    pub changed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PenInput {
    Pressure,
    Tilt,
    Twist,
    Speed,
    Direction,
    Random,
    Fade,
    StrokeRandom,
    Distance,
}

impl PenInput {
    pub const ALL: [Self; 9] = [
        Self::Pressure,
        Self::Tilt,
        Self::Twist,
        Self::Speed,
        Self::Direction,
        Self::Random,
        Self::Fade,
        Self::StrokeRandom,
        Self::Distance,
    ];

    pub(crate) fn of(sensor: BrushSensor) -> Self {
        match sensor {
            BrushSensor::Pressure => Self::Pressure,
            BrushSensor::TiltMagnitude | BrushSensor::TiltDirection => Self::Tilt,
            BrushSensor::Twist => Self::Twist,
            BrushSensor::Speed => Self::Speed,
            BrushSensor::Direction => Self::Direction,
            BrushSensor::Random => Self::Random,
            BrushSensor::StrokeDistance | BrushSensor::StrokeTime | BrushSensor::FadeSteps => Self::Fade,
            BrushSensor::StrokeRandom => Self::StrokeRandom,
            BrushSensor::StrokeDiameters => Self::Distance,
        }
    }

    pub fn sensor(self) -> BrushSensor {
        match self {
            Self::Pressure => BrushSensor::Pressure,
            Self::Tilt => BrushSensor::TiltMagnitude,
            Self::Twist => BrushSensor::Twist,
            Self::Speed => BrushSensor::Speed,
            Self::Direction => BrushSensor::Direction,
            Self::Random => BrushSensor::Random,
            Self::Fade => BrushSensor::FadeSteps,
            Self::StrokeRandom => BrushSensor::StrokeRandom,
            Self::Distance => BrushSensor::StrokeDiameters,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Pressure => "pressure",
            Self::Tilt => "tilt",
            Self::Twist => "twist",
            Self::Speed => "speed",
            Self::Direction => "direction",
            Self::Random => "random",
            Self::Fade => "fade",
            Self::StrokeRandom => "stroke_random",
            Self::Distance => "distance",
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
            Self::StrokeRandom => "layer-pen-stroke-random-symbolic",
            Self::Distance => "layer-pen-distance-symbolic",
        }
    }
    pub(crate) fn about(self) -> MessageId {
        match self {
            Self::Pressure => MessageId::BRUSH_SETTINGS_ABOUT_PRESSURE,
            Self::Tilt => MessageId::BRUSH_SETTINGS_ABOUT_TILT,
            Self::Twist => MessageId::BRUSH_SETTINGS_ABOUT_TWIST,
            Self::Speed => MessageId::BRUSH_SETTINGS_ABOUT_SPEED,
            Self::Direction => MessageId::BRUSH_SETTINGS_ABOUT_DIRECTION,
            Self::Random => MessageId::BRUSH_SETTINGS_ABOUT_RANDOM,
            Self::Fade => MessageId::BRUSH_SETTINGS_ABOUT_FADE,
            Self::StrokeRandom => MessageId::BRUSH_SETTINGS_ABOUT_STROKE_RANDOM,
            Self::Distance => MessageId::BRUSH_SETTINGS_ABOUT_DISTANCE,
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
            Self::StrokeRandom => MessageId::BRUSH_SETTINGS_INPUT_STROKE_RANDOM,
            Self::Distance => MessageId::BRUSH_SETTINGS_INPUT_DISTANCE,
        }
    }
}

pub(crate) fn target_setting(target: BrushTarget) -> Option<&'static str> {
    Some(match target {
        BrushTarget::Diameter => "size",
        BrushTarget::Opacity => "opacity",
        BrushTarget::Flow => "flow",
        BrushTarget::Hardness => "hardness",
        BrushTarget::Spacing => "spacing",
        BrushTarget::Aspect => "roundness",
        BrushTarget::Rotation => "angle",
        BrushTarget::ScatterAlong => "scatter_along",
        BrushTarget::ScatterAcross => "scatter_across",
        BrushTarget::Hue => "stamp_hue_jitter",
        BrushTarget::Saturation => "stamp_saturation_jitter",
        BrushTarget::Lightness => "stamp_lightness_jitter",
        BrushTarget::SecondaryColor => "stamp_secondary_jitter",
        BrushTarget::GrainDepth => "grain_depth",
        BrushTarget::GrainFillGaps => "grain_fill_gaps",
        BrushTarget::GrainInteriorStreaks => "grain_interior_streaks",
        BrushTarget::GrainEdgeSoftness => "grain_edge_softness",
        BrushTarget::GrainTextureWidth => "grain_texture_width",
        BrushTarget::Pull => "pull",
        BrushTarget::DeformStrength => "strength",
        BrushTarget::Count => "count",
        BrushTarget::ShiftAlong => "shift_along",
        BrushTarget::ShiftAcross => "shift_across",
        BrushTarget::Deposit | BrushTarget::Dilution => return None,
    })
}

pub(crate) fn pen_inputs(brush: &BrushSnapshot, id: &str) -> Vec<PenInput> {
    let mut inputs = tool_settings::answers(brush).filter(|(setting, rule)| *setting == id && rule.output_scale != 0.0)
        .map(|(_, rule)| PenInput::of(rule.sensor)).collect::<Vec<_>>();
    inputs.sort_unstable();
    inputs.dedup();
    inputs
}

struct Response {
    id: &'static str,
    rule: Option<tool_settings::Dynamic>,
    range: Arc<str>,
}

impl Response {
    fn value(&self, brush: &BrushSnapshot) -> Option<f32> {
        self.rule.map_or_else(|| tool_settings::value(brush, self.id), |rule| tool_settings::dynamic_amount(brush, &rule))
    }
    fn numeric(&self, brush: &BrushSnapshot) -> Option<crate::NumericControl> {
        self.rule.map(|rule| tool_settings::dynamic_numeric(brush, &rule)).or_else(|| tool_settings::numeric_of(brush, self.id))
    }
}

fn responses(brush: &BrushSnapshot, defaults: &BrushSnapshot, setting: &str, input: PenInput, localizer: &Localizer) -> Vec<Response> {
    let responds = |entry: &tool_settings::Dynamic| [brush, defaults].iter().any(|brush| tool_settings::dynamic_amount(brush, entry).is_some_and(|amount| amount != 0.0));
    let exists = |entry: &tool_settings::Dynamic| entry.place == 0 || [brush, defaults].iter().any(|brush| tool_settings::rule_of(brush, entry).is_some());
    let mut entries = tool_settings::dynamics_by(setting, input).take_while(exists).filter(responds).collect::<Vec<_>>();
    let amount = words::amount_by(brush, setting, input);
    if entries.is_empty() && amount.is_none() { entries.extend(tool_settings::dynamics_by(setting, input).next().filter(|entry| words::answers(brush, entry))); }
    let range = |entry| tool_settings::rule_of(brush, entry).map_or_else(String::new, |rule|
        dab_range(brush, rule, localizer).unwrap_or_else(|| range_text(brush, input, [rule.input_min, rule.input_max], localizer)));
    let ranges = if entries.len() > 1 { entries.iter().map(range).collect() } else { Vec::new() };
    let alike = |range: &String| ranges.iter().filter(|other| *other == range).count() > 1;
    let text = |index: usize| ranges.get(index).map_or_else(|| "".into(), |range| if alike(range) { format!("{range}, {}", index + 1).into() } else { range.as_str().into() });
    amount.map(|id| Response { id, rule: None, range: "".into() }).into_iter()
        .chain(entries.iter().enumerate().map(|(index, entry)| Response { id: entry.id, rule: Some(*entry), range: text(index) })).collect()
}

fn part_label(name: &Arc<str>, range: &Arc<str>, localizer: &Localizer) -> Arc<str> {
    if range.is_empty() { return name.clone(); }
    let mut args = FluentArgs::new();
    args.set("name", name.to_string());
    args.set("range", range.to_string());
    localizer.format(MessageId::BRUSH_SETTINGS_PEN_PART, &args).into()
}

pub(crate) fn special_setting_default(id: &str) -> Option<f32> {
    match id {
        "drying_time" => Some(crate::WatercolorDrying::DEFAULT_SECONDS),
        "liquify_amount" => Some(1.0),
        crate::session::SIMPLIFY_AMOUNT => Some(crate::session::SIMPLIFY_OPENING_AMOUNT),
        crate::session::TEXT_BEND => Some(0.),
        _ => None,
    }
}

pub(crate) fn setting_details(
    brush: &BrushSnapshot,
    defaults: &BrushSnapshot,
    setting: &ToolSetting,
    localizer: &Localizer,
) -> crate::ToolSettingDetails {
    let id = setting.id;
    let inputs = pen_inputs(brush, id);
    let dynamics = if tool_settings::supports_dynamic(brush, id) {
        PenInput::ALL.into_iter().flat_map(|pen| responses(brush, defaults, id, pen, localizer).into_iter().map(move |response| (pen, response))).filter_map(|(pen, response)| {
            let value = response.value(brush)?;
            if pen == PenInput::Fade && !tool_settings::offers_fade(brush) { return None; }
            if pen == PenInput::Random && (tool_settings::has_variation_row(id) || matches!(id, "size" | "angle" | "spacing") && value == 0.0) {
                return None;
            }
            let name = localizer.text(pen.label());
            Some(BrushSettingDynamic {
                input: pen,
                setting: ToolSetting { preview: false, id: response.id, label: part_label(&name, &response.range, localizer), label_id: pen.label(), group_id: "", group: Arc::from(""),
                    numeric: response.numeric(brush)?, value,
                    details: crate::ToolSettingDetails {
                        description: localizer.text(pen.about()), ..Default::default()
                    } },
                name,
                changed: value != response.value(defaults).unwrap_or(0.),
                range: response.range,
            })
        }).collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let pen_tooltip = if !inputs.is_empty() {
        inputs.iter().map(|input| localizer.text(input.label()).to_string()).collect::<Vec<_>>().join(", ").into()
    } else if dynamics.is_empty() && words::pen_parts(brush, id).next().is_none() {
        Arc::from("")
    } else {
        localizer.text(MessageId::BRUSH_SETTINGS_PEN_DYNAMICS)
    };
    let default = special_setting_default(id)
        .or_else(|| tool_settings::default_value(id, brush, defaults));
    let changed = !tool_settings::is_working_setting(id) && default.is_some_and(|default| default != setting.value)
        || dynamics.iter().any(|dynamic| dynamic.changed);
    let mut args = FluentArgs::new();
    args.set("value", setting.numeric.resolve(f64::from(default.unwrap_or(setting.value)), NumericOperation::Format).map_or_else(|_| String::new(), |value| value.text));
    let blocked = tool_settings::blocked(id, brush);
    crate::ToolSettingDetails {
        home: setting.details.home,
        description: blocked.map(|reason| reason.text(localizer))
            .or_else(|| tool_settings::about(id).map(|about| localizer.text(about)))
            .unwrap_or_else(|| Arc::from("")),
        inputs,
        pen_tooltip,
        dynamics,
        changed,
        disabled: blocked.is_some(),
        default_tooltip: localizer.format(MessageId::BRUSH_SETTINGS_DEFAULT, &args).into(),
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushSettingsChoice {
    pub option: ToolOption,
    pub description: Arc<str>,
    #[serde(default, skip_serializing_if = "str::is_empty")]
    pub note: Arc<str>,
    pub changed: bool,
    pub basic: bool,
    pub in_use: bool,
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_tool_panel: Option<bool>,
    #[serde(default, skip_serializing_if = "str::is_empty")]
    pub panel_tooltip: Arc<str>,
    pub default_tooltip: Arc<str>,
    pub menu: Vec<BrushRowMenuItem>,
}

fn point_tilts(shown: usize, enabled: bool, localizer: &Localizer) -> BrushSettingsChoice {
    let items = tool_settings::POINT_TILTS.into_iter().enumerate().map(|(tilt, label)| crate::ToolSetItem {
        enabled: true, disabled_reason: None, tooltip: None, label: localizer.text(label), icon: "", action: crate::UiAction::BrushSettings { action: BrushSettingsAction::PointTilt { tilt } },
        tap_action: None, selected: tilt == shown, preview: None, changed: false,
    }).collect();
    let label = localizer.text(MessageId::BRUSH_SETTINGS_INPUT_TILT);
    BrushSettingsChoice {
        option: ToolOption::Choice { id: "point_tilt", label, segmented: false, labeled: true, columns: None, beside: None, before: None, heading: None, reset: None, items },
        description: "".into(), note: "".into(), changed: false, basic: true, in_use: false, enabled, in_tool_panel: None, panel_tooltip: "".into(), default_tooltip: "".into(), menu: Vec::new(),
    }
}

fn choice_value(action: &crate::UiAction) -> Option<f32> {
    match action {
        crate::UiAction::SetToolSetting { value, .. } => Some(*value),
        crate::UiAction::Invoke { command } => tool_settings::taper(*command).map(|mode| f32::from(mode as u8))
            .or_else(|| tool_settings::color_mixing(*command).map(|space| f32::from(space as u8))),
        _ => None,
    }
}

pub(crate) fn choice_default(option: &ToolOption, brush: &BrushSnapshot, defaults: &BrushSnapshot, overrides: Option<&Overrides>, localizer: &Localizer) -> Option<(&'static str, bool, Arc<str>)> {
    let (ToolOption::Choice { id, .. } | ToolOption::Checklist { id, .. }) = option else { return None };
    let changed = if let Some(follow) = tool_settings::angle_follow(id) {
        follow.amounts.iter().any(|id| tool_settings::value(brush, id) != tool_settings::value(defaults, id))
    } else if tool_settings::is_second_tip_setting(id) {
        overrides.is_some_and(|values| values.contains_key(*id))
    } else if *id == tool_settings::TAPER {
        brush.taper.mode != defaults.taper.mode
    } else {
        tool_settings::value(brush, id) != tool_settings::default_value(id, brush, defaults)
    };
    let tooltip = default_choice(option, defaults, localizer).map_or_else(|| Arc::from(""), |value| {
        let mut args = FluentArgs::new();
        args.set("value", value.to_string());
        localizer.format(MessageId::BRUSH_SETTINGS_DEFAULT, &args).into()
    });
    Some((id, changed, tooltip))
}

pub(crate) fn choice_setting_id(id: &str) -> &str {
    if id == crate::ToolActionGroup::ColorMixing.id() { tool_settings::COLOR_MIXING } else { id }
}

pub(crate) fn default_item<'a>(option: &'a ToolOption, defaults: &BrushSnapshot) -> Option<&'a crate::ToolSetItem> {
    let (ToolOption::Choice { id, items, .. } | ToolOption::Checklist { id, items, .. }) = option else { return None };
    let default = tool_settings::value(defaults, choice_setting_id(id))?;
    items.iter().find(|item| choice_value(&item.action) == Some(default))
}

fn default_choice(option: &ToolOption, defaults: &BrushSnapshot, localizer: &Localizer) -> Option<Arc<str>> {
    match option {
        ToolOption::Checklist { id, .. } => Some(localizer.text(if tool_settings::switched_on(id, tool_settings::value(defaults, id)? == 1.) { MessageId::SETTINGS_ON } else { MessageId::SETTINGS_OFF })),
        ToolOption::Choice { id, .. } if tool_settings::angle_follow(id).is_some() => Some(tool_settings::follow_label(id, defaults, localizer)),
        _ => default_item(option, defaults).map(|item| item.label.clone()),
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushNameCheck {
    pub limit: usize,
    pub taken: Vec<String>,
    pub missing: Arc<str>,
    pub too_long: Arc<str>,
    pub taken_message: Arc<str>,
}

impl BrushNameCheck {
    pub fn error(&self, raw: &str) -> Option<&str> {
        let name = raw.trim();
        if name.is_empty() { return Some(&self.missing); }
        if name.chars().count() > self.limit { return Some(&self.too_long); }
        let lower = name.to_lowercase();
        self.taken.contains(&lower).then_some(&self.taken_message)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushSettingsToolAction {
    pub command: crate::CommandId,
    pub label: Arc<str>,
    pub description: Arc<str>,
    pub checkable: bool,
    pub selected: bool,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushSettingsGroup {
    pub section: BrushSettingsSection,
    pub icon: &'static str,
    pub label: Arc<str>,
    pub description: Arc<str>,
    pub changed: bool,
    pub show_well: bool,
    pub choices: Vec<BrushSettingsChoice>,
    pub rows: Vec<BrushSettingRow>,
    pub colors: Vec<BrushSettingsColor>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<BrushSettingsToolAction>,
}

#[derive(Clone, Copy, Debug)]
pub enum BrushSettingsItem<'a> {
    Row(&'a BrushSettingRow),
    Choice(&'a BrushSettingsChoice),
    Color(&'a BrushSettingsColor),
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct EditLastStrokeBar {
    pub active: bool,
    pub label: Arc<str>,
    pub status: Option<Arc<str>>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushSettingsView {
    pub dialog: crate::DialogIntent,
    pub bounds: crate::Bounds,
    pub narrow: bool,
    pub phone: bool,
    pub anchored: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tile_scale: Option<f32>,
    pub family: Option<crate::brush_library::BrushSetFamily>,
    pub available: bool,
    pub empty_message: Arc<str>,
    pub close_tooltip: Arc<str>,
    pub has_changes: bool,
    pub reset_label: Arc<str>,
    pub preset: u32,
    pub title: Arc<str>,
    pub name_tooltip: Arc<str>,
    pub name_check: Option<BrushNameCheck>,
    pub own: bool,
    pub changes: usize,
    pub changes_text: Arc<str>,
    pub brush_type: Option<BrushTypeView>,
    pub tip_well: Option<BrushTipWellView>,
    pub second_tip_well: Option<BrushTipWellView>,
    pub texture_well: Option<BrushTextureWellView>,
    pub second_texture_well: Option<BrushTextureWellView>,
    pub pen: BrushPenSectionView,
    pub section: BrushSettingsSection,
    pub query: String,
    pub sections: Vec<BrushSettingsGroup>,
    pub shown: Vec<BrushSettingsGroup>,
    pub more: Vec<BrushSettingsMore>,
    pub menu: crate::ContextMenu,
    pub naming: bool,
    pub pad_in_color: bool,
    pub pad_ground: bool,
    pub pad_hint: Arc<str>,
    pub can_undo: bool,
    pub can_redo: bool,
    pub undo_tooltip: String,
    pub redo_tooltip: String,
    pub page: crate::brush_library::LibraryPage,
    pub can_back: bool,
    pub back_tooltip: Arc<str>,
    pub set_label: Arc<str>,
    pub about: Vec<crate::brush_library::AboutBrushField>,
    pub library: Option<Arc<crate::brush_library::BrushLibraryView>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawer_picker: Option<Arc<crate::DrawerPickerView>>,
    pub edit_last_stroke: Option<EditLastStrokeBar>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushSettingsMore {
    pub fold: BrushSettingsFold,
    pub label: Arc<str>,
    pub set: Arc<str>,
    pub tooltip: Arc<str>,
    pub open: bool,
    pub action: BrushSettingsAction,
    pub page: BrushSettingsGroup,
}

impl BrushSettingsView {
    pub fn group(&self, section: BrushSettingsSection) -> Option<&BrushSettingsGroup> {
        self.sections.iter().find(|group| group.section == section)
    }
    pub fn row(&self, id: &str) -> Option<&BrushSettingRow> {
        self.rows().find(|row| row.setting.id == id).or_else(|| self.rows().flat_map(|row| &row.pen).find_map(|part| match part {
            BrushPenPart::Number { row, .. } if row.setting.id == id => Some(row),
            _ => None,
        }))
    }
    pub fn setting(&self, id: &str) -> Option<&ToolSetting> {
        self.row(id).map(|row| &row.setting)
            .or_else(|| self.rows().flat_map(|row| &row.setting.details.dynamics).map(|dynamic| &dynamic.setting).find(|setting| setting.id == id))
    }
    fn rows(&self) -> impl Iterator<Item = &BrushSettingRow> { self.sections.iter().flat_map(|group| &group.rows) }
    pub fn choice(&self, id: &str) -> Option<&BrushSettingsChoice> {
        self.sections.iter().flat_map(|group| &group.choices).chain(self.rows().flat_map(|row| &row.pen).filter_map(|part| match part {
            BrushPenPart::Choice { choice } => Some(choice),
            _ => None,
        })).find(|choice| choice.id() == Some(id))
    }
    pub fn use_shared(&self, id: &str) -> Option<(&Arc<str>, crate::UiAction)> {
        self.rows().flat_map(|row| &row.pen).find_map(|part| match part {
            BrushPenPart::Number { row, use_shared: Some(label) } if row.setting.id == id => Some((label, crate::UiAction::SetToolSetting { id: row.setting.id.into(), value: words::FOLLOWS_SHARED })),
            _ => None,
        })
    }
    pub fn curve(&self, key: BrushCurveKey) -> Option<(&crate::CurveEditorTarget, &crate::CurveEditorView)> {
        self.rows().flat_map(|row| &row.pen).find_map(|part| match part {
            BrushPenPart::Curve { key: own, target, curve, .. } if *own == key => Some((target, curve)),
            _ => None,
        })
    }
    pub fn choice_or_order(&self, id: &str) -> Option<&BrushSettingsChoice> {
        self.choice(id).or_else(|| [&self.tip_well, &self.second_tip_well].into_iter().flatten()
            .find_map(|well| well.order.as_ref().filter(|order| order.id() == Some(id))))
    }
    pub fn well(&self, target: TipTarget) -> Option<&BrushTipWellView> {
        match target {
            TipTarget::Primary => self.tip_well.as_ref(),
            TipTarget::Second => self.second_tip_well.as_ref(),
        }
    }
    pub fn pictures(&self, library: BrushPictureLibrary) -> Option<&BrushPicturesView> {
        match library {
            BrushPictureLibrary::Tip => self.tip_well.as_ref()?.pictures.as_deref(),
            BrushPictureLibrary::SecondTip => self.second_tip_well.as_ref()?.pictures.as_deref(),
            BrushPictureLibrary::Texture => self.texture_well.as_ref().map(|well| &*well.pictures),
            BrushPictureLibrary::SecondTexture => self.second_texture_well.as_ref().map(|well| &*well.pictures),
        }
    }
    pub fn color(&self, id: &str) -> Option<&BrushSettingsColor> {
        self.sections.iter().flat_map(|group| &group.colors).find(|color| color.id == id)
    }
    pub fn drawer_scale(&self) -> Option<crate::DrawerScale> {
        self.tile_scale.map(crate::DrawerScale::from_factor)
    }
    pub fn closes_from_header(&self) -> bool {
        !self.phone && (!self.anchored || self.tile_scale.is_none())
    }
}

impl BrushSettingsChoice {
    pub fn id(&self) -> Option<&'static str> {
        match &self.option {
            ToolOption::Choice { id, .. } | ToolOption::Checklist { id, .. } => Some(*id),
            _ => None,
        }
    }
    pub fn name(&self) -> Option<&str> {
        match &self.option {
            ToolOption::Choice { label, .. } => Some(label),
            ToolOption::Checklist { items, .. } => items.first().map(|item| &*item.label),
            _ => None,
        }
    }
    fn shorten(&mut self, localizer: &Localizer) {
        let Some(short) = self.id().and_then(tool_settings::choice).map(|choice| localizer.text(choice.label)) else { return };
        match &mut self.option {
            ToolOption::Choice { label, .. } => *label = short,
            ToolOption::Checklist { items, .. } => if let Some(item) = items.first_mut() { item.label = short; },
            _ => {}
        }
    }
}

impl crate::ToolSetView {
    pub fn tap(&self, action: &crate::UiAction) -> crate::UiAction {
        if self.edit.is_none() {
            return action.clone();
        }
        self.subtools
            .iter()
            .find(|item| item.selected && item.action == *action)
            .map_or_else(|| action.clone(), |item| item.tap_action().clone())
    }
}

pub fn tool_action_label(command: &crate::CommandState, localizer: &Localizer) -> Arc<str> {
    if command.id == crate::CommandId::ResetBrush { localizer.text(MessageId::BRUSH_SETTINGS_RESET) }
    else if crate::ToolActionGroup::EdgeView.commands().contains(&command.id) { crate::short_label(command.id, localizer) }
    else { command.label.clone() }
}

pub(crate) fn valid_curve_points(points: &[[f32; 2]]) -> bool {
    (2..=32).contains(&points.len())
        && points.iter().flatten().all(|v| v.is_finite() && (0.0..=1.0).contains(v))
        && points[0][0] == 0.0
        && points[points.len() - 1][0] == 1.0
        && points.windows(2).all(|pair| pair[0][0] < pair[1][0])
}

pub fn same_curve_points(a: &[[f32; 2]], b: &[[f32; 2]]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(p, q)| (p[0] - q[0]).abs() < 1e-5 && (p[1] - q[1]).abs() < 1e-5)
}

pub(crate) fn sample_brush_curve(mut eval: impl FnMut(f32) -> f32) -> layer_core::BrushCurve {
    layer_core::BrushCurve {
        samples: std::array::from_fn(|i| eval(i as f32 / (layer_core::BRUSH_CURVE_SAMPLES - 1) as f32)),
    }
}

pub(crate) fn compile_brush_curve(points: &[[f32; 2]]) -> layer_core::BrushCurve {
    sample_brush_curve(|x| layer_core::curve_value(points, x).clamp(0.0, 1.0))
}

pub(crate) fn curve_points_from_brush_curve(curve: layer_core::BrushCurve) -> Vec<[f32; 2]> {
    if curve == layer_core::BrushCurve::LINEAR {
        return vec![[0.0, 0.0], [1.0, 1.0]];
    }
    let first = curve.samples[0].clamp(0.0, 1.0);
    if curve.samples.iter().all(|s| (*s - first).abs() < 1e-5) {
        return vec![[0.0, first], [1.0, first]];
    }
    [0, 3, 7, 11, 15]
        .into_iter()
        .map(|i| [i as f32 / 15.0, curve.samples[i].clamp(0.0, 1.0)])
        .collect()
}

pub(crate) fn curve_choice_in(curves: &CurveOverrides, key: BrushCurveKey) -> Option<&CurveChoice> {
    curves.get(&key).or_else(|| curves.get(&key.first()))
}

pub(crate) fn curve_points_in(curves: &CurveOverrides, key: BrushCurveKey) -> Option<&[[f32; 2]]> {
    curve_choice_in(curves, key).and_then(CurveChoice::points)
}

pub(crate) fn follows_shared_curve(live: Option<&CurveOverrides>, saved: Option<&CurveOverrides>, key: BrushCurveKey) -> bool {
    match live.and_then(|live| curve_choice_in(live, key)) {
        _ if !key.shares_curves() => false,
        Some(choice) => *choice == CurveChoice::Shared,
        None => saved.and_then(|saved| curve_points_in(saved, key)).is_none(),
    }
}

pub(crate) fn curve_edited(live: &CurveOverrides, saved: &CurveOverrides, key: BrushCurveKey) -> bool {
    let saved = curve_points_in(saved, key);
    live.get(&key).is_some_and(|choice| match choice {
        CurveChoice::Points(points) => saved.is_none_or(|saved| !same_curve_points(points, saved)),
        CurveChoice::Shared => saved.is_some(),
    })
}

pub(crate) struct CurveSources<'a> {
    pub base: u32,
    pub live: &'a CurveOverrides,
    pub saved: &'a CurveOverrides,
    pub defaults: &'a BrushSnapshot,
    pub natural: [bool; 2],
}

impl CurveSources<'_> {
    fn untouched_channel(&self, key: BrushCurveKey) -> Option<Vec<[f32; 2]>> {
        let channel = key.response_channel_on(key.tip()).filter(|_| self.natural[key.tip() as usize] && !matches!(key, BrushCurveKey::Input(_)))?;
        Some(vec![[0.0, if channel.is_through() { 0.0 } else { 1.0 }], [1.0, 1.0]])
    }

    pub(crate) fn default_points(&self, key: BrushCurveKey) -> Vec<[f32; 2]> {
        if let Some(points) = curve_points_in(self.saved, key) {
            return points.to_vec();
        }
        if let Some(points) = self.untouched_channel(key) { return points; }
        let input = key.input();
        if let BrushCurveKey::Setting(id) = key {
            let own = || tool_settings::dynamic(id).and_then(|entry| tool_settings::rule_of(self.defaults, &entry));
            let shared = BrushCurveKey::Input(input);
            return match own().filter(|_| !key.shares_curves() || curve_points_in(self.saved, shared).is_none()) {
                Some(rule) => curve_points_from_brush_curve(rule.curve),
                None if !key.shares_curves() => vec![[0.0, 0.0], [1.0, 1.0]],
                None => self.default_points(shared),
            };
        }
        let native = || crate::tools::preset(self.base).map(crate::tools::defaults).ok()
            .and_then(|native| native.mappings.iter().find(|m| PenInput::of(m.sensor) == input).map(|m| m.curve));
        let rules = &self.defaults.mappings;
        (0..rules.len())
            .find(|&index| PenInput::of(rules[index].sensor) == input && BrushCurveKey::of_rule(TipTarget::Primary, rules, index).is_none_or(|own| curve_points_in(self.saved, own).is_none()))
            .map(|index| rules[index].curve)
            .or_else(native)
            .map_or_else(|| vec![[0.0, 0.0], [1.0, 1.0]], curve_points_from_brush_curve)
    }

    pub(crate) fn points(&self, key: BrushCurveKey) -> Vec<[f32; 2]> {
        let shared = BrushCurveKey::Input(key.input());
        match curve_choice_in(self.live, key) {
            Some(CurveChoice::Points(points)) => points.clone(),
            choice if let Some(points) = self.untouched_channel(key) => if choice.is_some() { points } else { self.default_points(key) },
            _ if key.is_setting() && self.follows_shared(key) && (self.live.contains_key(&shared) || curve_points_in(self.saved, key).is_some()) => self.points(shared),
            _ => self.default_points(key),
        }
    }

    pub(crate) fn edited(&self, key: BrushCurveKey) -> bool {
        curve_edited(self.live, self.saved, key)
    }

    pub(crate) fn follows_shared(&self, key: BrushCurveKey) -> bool {
        follows_shared_curve(Some(self.live), Some(self.saved), key)
    }
}

pub(crate) fn shared_curve_changed(
    base: u32,
    live: &CurveOverrides,
    saved: &CurveOverrides,
    defaults: &BrushSnapshot,
    input: PenInput,
) -> bool {
    let sources = CurveSources { base, live, saved, defaults, natural: [false; 2] };
    let key = BrushCurveKey::Input(input);
    !same_curve_points(&sources.points(key), &sources.default_points(key))
}

fn pen_input_summary(
    expanded: bool,
    bindings: &[BrushPenBindingView],
    has_curve_edits: bool,
    localizer: &Localizer,
) -> Vec<Arc<str>> {
    if bindings.is_empty() && !has_curve_edits { return vec![localizer.text(MessageId::BRUSH_SETTINGS_PEN_NOT_USED)]; }
    if expanded { return Vec::new(); }
    if bindings.is_empty() { return vec![localizer.text(MessageId::BRUSH_SETTINGS_PEN_CURVE)]; }
    bindings.chunk_by(|a, b| a.setting_id == b.setting_id).map(|responses| {
        let amounts = responses.iter().map(|binding| binding.amount.numeric.compact_text(f64::from(binding.amount.value))).collect::<Vec<_>>();
        format!("{} {}", responses[0].amount.label, amounts.join(" / ")).into()
    }).collect()
}

fn curve_range(brush: &BrushSnapshot, input: PenInput, key: BrushCurveKey, bound: &[BrushCurveKey], localizer: &Localizer) -> [String; 2] {
    let ranges = bound.iter().filter(|own| !key.is_setting() || **own == key).filter_map(|own| {
        let BrushCurveKey::Setting(id) = own else { return None };
        tool_settings::rule_of(brush, &tool_settings::dynamic(id)?).map(|rule| [rule.input_min, rule.input_max])
    }).collect::<Vec<_>>();
    let natural = input.sensor().natural_range();
    let range = ranges.first().copied().unwrap_or(natural.into());
    if ranges.iter().any(|other| *other != range) {
        return [0.0, 1.0].map(|end| crate::CurveDomain::Percent.axis_text(end));
    }
    let [from, to] = range.map(|end| range_text(brush, input, [end, end], localizer));
    [if input == PenInput::Distance { short_number(range[0], 2) } else { from }, to]
}

fn dab_range(brush: &BrushSnapshot, rule: &layer_core::BrushMapping, localizer: &Localizer) -> Option<String> {
    let [from, to] = rule.when().iter().find(|condition| condition.sensor == layer_core::BrushSensor::FadeSteps)?.range;
    let (dab, from) = (|share: f32| short_number(share * brush.path.fade_steps.max(1) as f32 + 1.0, 0), from.unwrap_or(0.0));
    let mut args = FluentArgs::new();
    args.set("dabs", match to {
        Some(to) if to == from => dab(from),
        Some(to) => format!("{}–{}", dab(from), dab(to)),
        None => format!("{}+", dab(from)),
    });
    Some(localizer.format(MessageId::BRUSH_SETTINGS_PEN_DABS, &args))
}

fn short_number(value: f32, digits: usize) -> String {
    let text = format!("{value:.digits$}");
    if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.').to_owned() } else { text }
}

fn range_text(brush: &BrushSnapshot, input: PenInput, [from, to]: [f32; 2], localizer: &Localizer) -> String {
    let (scale, digits) = match input {
        PenInput::Pressure | PenInput::Random | PenInput::StrokeRandom => (100.0, 0),
        PenInput::Tilt => (1f32.to_degrees(), 0),
        PenInput::Twist | PenInput::Direction => (360.0, 0),
        PenInput::Speed => (1.0, 0),
        PenInput::Fade => (brush.path.fade_steps.max(1) as f32, 0),
        PenInput::Distance => (1.0, 2),
    };
    let shown = |end: f32| short_number(end * scale, digits);
    let ends = if from == to { shown(from) } else { format!("{}–{}", shown(from), shown(to)) };
    match input {
        PenInput::Pressure | PenInput::Random | PenInput::StrokeRandom => format!("{ends}%"),
        PenInput::Tilt | PenInput::Twist | PenInput::Direction => format!("{ends}°"),
        PenInput::Speed => format!("{ends} px/s"),
        PenInput::Fade => ends,
        PenInput::Distance => {
            let mut args = FluentArgs::new();
            args.set("widths", ends);
            localizer.format(MessageId::BRUSH_SETTINGS_PEN_WIDTHS, &args)
        }
    }
}

fn brush_curve_view(
    points: Vec<[f32; 2]>,
    modified: bool,
    selected: Option<usize>,
    epoch: u64,
    [from, to]: [String; 2],
    localizer: &Localizer,
) -> crate::CurveEditorView {
    let domain = crate::CurveDomain::Percent;
    let axis = |id, minimum, maximum| crate::CurveAxisView { label: localizer.text(id).to_string(), minimum, maximum, white: None };
    let plot = (0..=128)
        .map(|i| {
            let x = i as f32 / 128.0;
            [x, layer_core::curve_value(&points, x).clamp(0.0, 1.0)]
        })
        .collect();
    crate::CurveEditorView {
        controls: crate::CurveControls {
            control_polygon: true,
            coordinate_readouts: false,
            inset: 8.0,
            epoch,
            numeric: domain.numeric(),
            selected: selected.filter(|&i| i < points.len()),
            input: None,
            output: None,
            axes: [axis(MessageId::RESOURCES_SECTION_LEVELS_INPUT, from, to),
                axis(MessageId::RESOURCES_SECTION_LEVELS_OUTPUT, domain.axis_text(0.0), domain.axis_text(1.0))],
            domain,
            help: localizer.text(MessageId::PRESSURE_CURVE_HELP).to_string(),
            reset_label: localizer.text(MessageId::COMMON_RESET).to_string(),
        },
        points,
        plot,
        marker: None,
        modified,
    }
}

pub(crate) struct BrushSettingsInput<'a> {
    pub preset: u32,
    pub base_preset: u32,
    pub title: Arc<str>,
    pub set_label: Arc<str>,
    pub name_check: Option<BrushNameCheck>,
    pub own: bool,
    pub share_preferred: bool,
    pub space: layer_core::color::RgbSpace,
    pub paints_color: bool,
    pub stroke: tool_settings::StrokeUse,
    pub overrides: Option<&'a Overrides>,
    pub has_color_override: bool,
    pub has_changes: bool,
    pub brush: &'a BrushSnapshot,
    pub defaults: &'a BrushSnapshot,
    pub controls: &'a [ToolSetting],
    pub choices: &'a [(SettingHome, ToolOption)],
    pub dormant: DormantSettings<'a>,
    pub actions: Vec<BrushSettingsToolAction>,
    pub panel: &'a [&'a str],
    pub curves: &'a CurveOverrides,
    pub default_curves: &'a CurveOverrides,
    pub tip_override: Option<&'a SavedBrushTip>,
    pub second_tip_override: Option<&'a SavedBrushTip>,
    pub texture_overrides: [Option<&'a SavedBrushTexture>; 2],
    pub default_textures: &'a [SavedBrushTexture; 2],
    pub default_brush_type: Option<BrushType>,
    pub default_style: &'a BrushSnapshot,
    pub default_kinds: &'a BrushSnapshot,
    pub offers: &'a tool_settings::Offers<'a>,
    pub tip_library: &'a [crate::paper_library::PaperEntry],
    pub paper_library: &'a [crate::paper_library::PaperEntry],
    pub papers: &'a crate::paper_library::PaperLibrary,
    pub document_paper_key: String,
    pub paper_tooth_fallback: bool,
    pub pad_in_color: bool,
    pub pad_ground: bool,
    pub meta: Option<&'a crate::brush_library::BrushMeta>,
    pub bounds: crate::Bounds,
    pub viewport: Option<[f32; 2]>,
}

pub(crate) fn pad_hint(bounds: crate::Bounds, viewport: Option<[f32; 2]>, phone: bool, localizer: &Localizer) -> Arc<str> {
    let text = localizer.text(MessageId::BRUSH_EDIT_LAST_STROKE_HINT);
    let (left, right) = (bounds.x, viewport.map_or(0., |[width, _]| width - bounds.x - bounds.width));
    if phone && bounds.y > left.max(right) {
        format!("↑ {text}")
    } else if right > left {
        format!("{text} →")
    } else {
        format!("← {text}")
    }.into()
}

pub(crate) struct DormantSettings<'a> {
    pub brush: &'a BrushSnapshot,
    pub defaults: &'a BrushSnapshot,
    pub controls: &'a [ToolSetting],
    pub choices: &'a [(SettingHome, ToolOption)],
}

pub(crate) fn unavailable_view(
    bounds: crate::Bounds,
    narrow: bool,
    phone: bool,
    localizer: &Localizer,
) -> BrushSettingsView {
    let empty_message = localizer.text(MessageId::BRUSH_SETTINGS_CHOOSE_BRUSH_TO_EDIT);
    BrushSettingsView {
        dialog: crate::DialogIntent::canvas_panel(false),
        bounds,
        narrow,
        phone,
        anchored: false,
        tile_scale: None,
        family: None,
        available: false,
        title: empty_message.clone(),
        empty_message,
        close_tooltip: localizer.text(MessageId::COMMON_CLOSE),
        has_changes: false,
        reset_label: localizer.text(MessageId::BRUSH_SETTINGS_RESET),
        preset: 0,
        name_tooltip: Arc::from(""),
        name_check: None,
        own: false,
        changes: 0,
        changes_text: Arc::from(""),
        brush_type: None,
        tip_well: None,
        second_tip_well: None,
        texture_well: None,
        second_texture_well: None,
        pen: BrushPenSectionView {
            note: Arc::from(""),
            add_setting_label: Arc::from(""),
            more_inputs_label: Arc::from(""),
            active: Vec::new(),
            unused: Vec::new(),
        },
        section: BrushSettingsSection::Main,
        query: String::new(),
        sections: Vec::new(),
        shown: Vec::new(),
        more: Vec::new(),
        menu: crate::ContextMenu::default(),
        naming: false,
        pad_in_color: false,
        pad_ground: false,
        pad_hint: Arc::from(""),
        can_undo: false,
        can_redo: false,
        undo_tooltip: localizer.text(MessageId::BRUSH_SETTINGS_UNDO).to_string(),
        redo_tooltip: localizer.text(MessageId::BRUSH_SETTINGS_REDO).to_string(),
        page: crate::brush_library::LibraryPage::Brush,
        can_back: true,
        back_tooltip: localizer.text(MessageId::BRUSH_LIBRARY_BACK),
        set_label: Arc::from(""),
        about: Vec::new(),
        library: None,
        drawer_picker: None,
        edit_last_stroke: None,
    }
}

pub(crate) fn tip_shapes(target: TipTarget, mode: u8) -> &'static [BrushTipShape] {
    use BrushTipShape::*;
    match target {
        TipTarget::Second if tool_settings::is_two_colors_mode(mode) => &[Image],
        _ => &[Round, Image, Images],
    }
}

fn not_two_colors(localizer: &Localizer) -> Arc<str> {
    tool_settings::Blocked::IsNot(MessageId::BRUSH_SETTINGS_MODE, MessageId::BRUSH_SETTINGS_SECOND_TIP_TWO_COLORS).text(localizer)
}

fn picture_colors_choice(
    target: PictureColorTarget,
    brush: &BrushSnapshot,
    kinds: &[Option<layer_core::tip_masks::PictureKind>],
    current_on: bool,
    default_on: bool,
    localizer: &Localizer,
    command: &dyn Fn(MessageId, crate::UiAction) -> BrushRowMenuItem,
) -> Option<BrushSettingsChoice> {
    let has_rgba = kinds.contains(&Some(layer_core::tip_masks::PictureKind::Rgba));
    let has_two_ink = kinds.contains(&Some(layer_core::tip_masks::PictureKind::GrayAlpha));
    if !has_rgba && !has_two_ink { return None; }
    let id = target.setting_id();
    let blocked = tool_settings::picture_colors_blocked(target, brush).map(|reason| reason.text(localizer));
    let (works, changed) = (blocked.is_none(), current_on != default_on);
    let label = localizer.text(MessageId::BRUSH_SETTINGS_USE_PICTURE_COLORS);
    let description = blocked.unwrap_or_else(|| localizer.text(if has_two_ink && !has_rgba {
        MessageId::BRUSH_SETTINGS_ABOUT_PICTURE_COLORS_TWO_INK
    } else {
        MessageId::BRUSH_SETTINGS_ABOUT_PICTURE_COLORS
    }));
    let mut args = FluentArgs::new();
    args.set("value", localizer.text(if default_on { MessageId::SETTINGS_ON } else { MessageId::SETTINGS_OFF }).to_string());
    let menu = changed.then(|| command(MessageId::BRUSH_SETTINGS_RESET_SETTING, crate::UiAction::ResetToolSetting { id: id.into() })).into_iter().collect();
    Some(BrushSettingsChoice {
        option: ToolOption::Checklist {
            id,
            label: label.clone(),
            before: None,
            items: vec![crate::ToolSetItem {
                enabled: works, disabled_reason: None, tooltip: None, label, icon: "",
                action: crate::UiAction::BrushSettings { action: BrushSettingsAction::SetPictureColors { target, enabled: !current_on } },
                tap_action: None, selected: current_on, preview: None, changed,
            }],
        },
        description, note: Arc::from(""), changed, basic: works, in_use: works && current_on, enabled: works,
        in_tool_panel: None, panel_tooltip: Arc::from(""),
        default_tooltip: localizer.format(MessageId::BRUSH_SETTINGS_DEFAULT, &args).into(),
        menu,
    })
}

fn tile_preview_style(
    asset: &str,
    kind: Option<layer_core::tip_masks::PictureKind>,
    show_color: bool,
) -> (Arc<str>, bool) {
    let colored = kind == Some(layer_core::tip_masks::PictureKind::Rgba) && show_color;
    let key = if colored {
        Arc::from(format!("{asset}{}", crate::paper_library::COLOR_TILE_SUFFIX))
    } else {
        Arc::from(asset)
    };
    (key, colored)
}

#[allow(clippy::too_many_arguments)]
fn tip_well_view(
    target: TipTarget,
    [shape_label, images_label, order_label]: [MessageId; 3],
    on: bool,
    current_tip: &SavedBrushTip,
    default_tip: &SavedBrushTip,
    has_color_switch: bool,
    shapes: &[BrushTipShape],
    pictures: &BrushPictures,
    input: &BrushSettingsInput<'_>,
    localizer: &Localizer,
    about: &dyn Fn(&str) -> Arc<str>,
    command: &dyn Fn(MessageId, crate::UiAction) -> BrushRowMenuItem,
) -> BrushTipWellView {
    let shape = if shapes.contains(&current_tip.shape()) { current_tip.shape() } else { shapes[0] };
    let tip_changed = if has_color_switch {
        current_tip.clone().without_colors() != default_tip.clone().without_colors()
    } else {
        current_tip != default_tip
    };
    let shape_changed = current_tip.shape() != default_tip.shape() || current_tip.assets() != default_tip.assets();
    let shape_options = [
        (BrushTipShape::Round, MessageId::BRUSH_SETTINGS_TIP_SHAPE_ROUND, MessageId::BRUSH_SETTINGS_ABOUT_TIP_ROUND),
        (BrushTipShape::Image, MessageId::BRUSH_SETTINGS_TIP_SHAPE_IMAGE, MessageId::BRUSH_SETTINGS_ABOUT_TIP_IMAGE),
        (BrushTipShape::Images, MessageId::BRUSH_SETTINGS_TIP_SHAPE_IMAGES, MessageId::BRUSH_SETTINGS_ABOUT_TIP_IMAGES),
    ]
    .into_iter()
    .map(|(option_shape, label, tooltip)| BrushTipShapeOption {
        shape: option_shape,
        label: localizer.text(label),
        tooltip: if shapes.contains(&option_shape) { localizer.text(tooltip) } else { not_two_colors(localizer) },
        selected: shape == option_shape,
        enabled: shapes.contains(&option_shape),
        action: crate::UiAction::BrushSettings {
            action: BrushSettingsAction::SetTipShape { target, shape: option_shape },
        },
    })
    .collect();
    let chosen = match current_tip.assets() {
        _ if !on => &[],
        assets if shape == BrushTipShape::Image => &assets[..assets.len().min(1)],
        assets => assets,
    };
    let full = shape == BrushTipShape::Images && chosen.len() >= layer_core::MAX_BRUSH_TIP_IMAGES;
    let count = |message, count: usize| -> Arc<str> {
        let mut args = FluentArgs::new();
        args.set("count", count);
        localizer.format(message, &args).into()
    };
    let can_color = target == TipTarget::Primary
        && input.paints_color
        && tool_settings::picture_colors_blocked(PictureColorTarget::Tip, input.brush).is_none();
    let make_tile = |id: Arc<str>, label: Arc<str>, group: BrushPictureGroup| {
        let position = chosen.iter().position(|asset| **asset == *id);
        let action = if on && shape == BrushTipShape::Images {
            BrushSettingsAction::ToggleTipImage { target, asset: id.to_string() }
        } else {
            BrushSettingsAction::SelectTipImage { target, asset: id.to_string() }
        };
        let slot_color = position.and_then(|i| current_tip.color_at(i));
        let default_color = position
            .and_then(|i| default_tip.default_color_for(&id, current_tip.slot_id_at(i), i))
            .or_else(|| default_tip.assets().iter().enumerate().find(|(_, asset)| ***asset == *id).and_then(|(i, _)| default_tip.color_at(i)));
        let kind = tip_picture_kind(input.papers, &id, slot_color, default_color);
        let active_selected = chosen.iter().enumerate()
            .filter(|(_, asset)| ***asset == *id)
            .any(|(i, _)| current_tip.color_at(i) != Some(layer_core::PictureColor::Main));
        let show_color = can_color && (position.is_none() || active_selected);
        let (preview_key, colored) = tile_preview_style(&id, kind, show_color);
        let tile = BrushPictureTile::new(id, label, Some(group), crate::UiAction::BrushSettings { action });
        let fits = position.is_some() || !full;
        BrushPictureTile {
            preview_key,
            colored,
            selected: position.is_some(),
            order_index: position.filter(|_| shape == BrushTipShape::Images),
            enabled: fits,
            tooltip: if fits { tile.tooltip.clone() } else { count(MessageId::BRUSH_SETTINGS_PICTURES_FULL, layer_core::MAX_BRUSH_TIP_IMAGES) },
            ..tile
        }
    };
    let mut recipe_own: Vec<&str> = Vec::new();
    for asset in current_tip.assets().iter().chain(default_tip.assets()) {
        if let Some(raw) = layer_core::tip_masks::tip_id_from_asset(asset)
            && !input.tip_library.iter().any(|entry| entry.id == raw)
            && !recipe_own.contains(&asset.as_str())
        {
            recipe_own.push(asset.as_str());
        }
    }
    let own_count = recipe_own.len();
    let own_label = |index: usize| -> Arc<str> {
        if own_count <= 1 {
            input.title.clone()
        } else {
            let mut args = FluentArgs::new();
            args.set("name", input.title.to_string());
            args.set("number", index + 1);
            localizer.format(MessageId::BRUSH_SETTINGS_TIP_NUMBERED, &args).into()
        }
    };
    let show_pictures = !on || shape != BrushTipShape::Round;
    let keep = pictures.closed_keep(target.into(), target == TipTarget::Second);
    let want = |id: &str| show_pictures && keep.is_none_or(|keep| keep.iter().chain(chosen).any(|k| k == id));
    let want_tip = |id: &str| show_pictures && keep.is_none_or(|keep| {
        keep.iter().chain(chosen).any(|k| layer_core::tip_masks::tip_id_from_asset(k) == Some(id))
    });
    let tiles: Vec<_> = (show_pictures && target == TipTarget::Second)
        .then(|| BrushPictureTile::none(!on, localizer.text(MessageId::RESOURCES_PAPER_NONE), crate::UiAction::SetToolSetting {
            id: "second_mode".into(), value: f32::from(tool_settings::SECOND_MODE_OFF),
        }))
        .into_iter()
        .chain(recipe_own.into_iter().enumerate()
            .filter(|&(_, asset)| want(asset))
            .map(|(index, asset)| make_tile(Arc::from(asset), own_label(index), BrushPictureGroup::Brushes)))
        .chain(input.tip_library.iter()
            .filter(|entry| want_tip(&entry.id))
            .map(|entry| make_tile(Arc::from(layer_core::tip_masks::tip_asset_id(&entry.id)), Arc::from(entry.name.as_str()), BrushPictureGroup::Imported)))
        .chain(BUILTIN_TIP_CATALOG.iter().enumerate()
            .filter(|&(_, &(asset, _))| want(asset))
            .map(|(index, &(asset, family))| make_tile(Arc::from(asset), builtin_tip_label(index, localizer), BrushPictureGroup::of_tip(family))))
        .collect();
    let own = |own: bool| if own { localizer.text(MessageId::BRUSH_SETTINGS_PICTURES_OWN) } else { Arc::from("") };
    let named = match shape {
        _ if !on => [localizer.text(MessageId::RESOURCES_PAPER_NONE), Arc::from("")],
        BrushTipShape::Images => [count(MessageId::BRUSH_SETTINGS_PICTURES_COUNT, chosen.len()), count(MessageId::BRUSH_SETTINGS_PICTURES_LIMIT, layer_core::MAX_BRUSH_TIP_IMAGES)],
        BrushTipShape::Round | BrushTipShape::Image => [
            tiles.iter().find(|tile| tile.selected).map_or_else(|| localizer.text(images_label), |tile| tile.label.clone()),
            own(current_tip.assets() == default_tip.assets()),
        ],
    };
    let order = if shape == BrushTipShape::Images {
        let current_order = current_tip.order().unwrap_or_default();
        let default_order = default_tip.order().unwrap_or_default();
        let order_changed = current_order != default_order;
        let orders = [
            layer_core::BrushTipOrder::Repeat,
            layer_core::BrushTipOrder::Reverse,
            layer_core::BrushTipOrder::Random,
            layer_core::BrushTipOrder::Once,
        ];
        let items = orders
            .into_iter()
            .map(|order| crate::ToolSetItem {
                enabled: true,
                disabled_reason: None,
                tooltip: None,
                label: localizer.text(tip_order_label(order)),
                icon: "",
                action: crate::UiAction::BrushSettings {
                    action: BrushSettingsAction::SetTipOrder { target, order },
                },
                tap_action: None,
                selected: current_order == order,
                preview: None,
                changed: false,
            })
            .collect();
        let mut args = FluentArgs::new();
        args.set("value", localizer.text(tip_order_label(default_order)).to_string());
        let menu = order_changed
            .then(|| command(MessageId::BRUSH_SETTINGS_RESET_SETTING, crate::UiAction::ResetToolSetting { id: target.order_id().into() }))
            .into_iter()
            .collect();
        Some(BrushSettingsChoice {
            description: about("tip_order"),
            note: Arc::from(""),
            option: ToolOption::Choice {
                id: target.order_id(),
                label: localizer.text(order_label),
                segmented: false,
                labeled: true,
                columns: None,
                beside: None,
                before: None,
                heading: None,
                reset: None,
                items,
            },
            changed: order_changed,
            basic: true,
            in_use: order_changed,
            enabled: on,
            in_tool_panel: None,
            panel_tooltip: Arc::from(""),
            default_tooltip: localizer.format(MessageId::BRUSH_SETTINGS_DEFAULT, &args).into(),
            menu,
        })
    } else {
        None
    };
    let menu = tip_changed
        .then(|| command(MessageId::BRUSH_SETTINGS_RESET_SETTING, crate::UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: target.setting_id().into() } }))
        .into_iter()
        .collect();
    BrushTipWellView {
        shape,
        shape_label: localizer.text(shape_label),
        shape_description: about("tip_shape"),
        shape_options,
        shape_changed,
        shape_default_tooltip: localizer.text(MessageId::BRUSH_SETTINGS_TIP_DEFAULT),
        order,
        images_label: localizer.text(images_label),
        images_description: about("tip_images"),
        pictures: show_pictures.then(|| pictures.view(target.into(), tiles, named, (MessageId::BRUSH_SETTINGS_TIP_IMPORT, BrushSettingsAction::ImportTip { target }), localizer)),
        changed: tip_changed,
        on,
        menu,
    }
}

fn counts(id: &str) -> bool { special_setting_default(id).is_none() }

fn main_page(homes: &[BrushSettingsGroup], panel: &[&str], actions: Vec<BrushSettingsToolAction>, localizer: &Localizer) -> Option<BrushSettingsGroup> {
    let rows: Vec<_> = panel.iter().filter_map(|id| homes.iter().flat_map(|group| &group.rows).find(|row| row.setting.id == *id))
        .map(|row| BrushSettingRow { basic: true, ..row.clone() }).collect();
    let choices: Vec<_> = homes.iter().flat_map(|group| &group.choices)
        .filter(|choice| choice.id().is_some_and(|id| panel.contains(&id) || tool_settings::ALWAYS_ON_MAIN.contains(&id)))
        .map(|choice| BrushSettingsChoice { basic: true, ..choice.clone() }).collect();
    let changed = rows.iter().any(|row| row.changed && counts(row.setting.id)) || choices.iter().any(|choice| choice.changed);
    (!rows.is_empty() || !choices.is_empty() || !actions.is_empty())
        .then(|| BrushSettingsGroup { changed, choices, rows, actions, ..BrushSettingsGroup::empty(BrushSettingsSection::Main, localizer) })
}

pub(crate) fn view(
    input: BrushSettingsInput<'_>,
    session: &BrushSettingsSession,
    history: &crate::brush_library::BrushWindowHistory,
    localizer: &Localizer,
) -> BrushSettingsView {
    let about = |id: &str| tool_settings::about(id).map_or_else(|| Arc::from(""), |about| localizer.text(about));
    let command = |label: MessageId, action| BrushRowMenuItem::Action { label: localizer.text(label), action };
    let mut sections: Vec<BrushSettingsGroup> = Vec::new();
    fn group<'a>(sections: &'a mut Vec<BrushSettingsGroup>, home: SettingHome, localizer: &Localizer) -> &'a mut BrushSettingsGroup {
        let index = sections.iter().position(|group| group.section == home.section()).unwrap_or_else(|| {
            sections.push(BrushSettingsGroup::empty(home.section(), localizer));
            sections.len() - 1
        });
        &mut sections[index]
    }
    let query = crate::search::normalize(&session.query);
    let words = query.split_whitespace().collect::<Vec<_>>();
    let dormant = &input.dormant;
    let settled = |id: &str| session.settled.as_ref().is_some_and(|(preset, ids)| *preset == input.preset && ids.contains(id));
    let two_colors = tool_settings::is_two_colors_mode(tool_settings::shown_second_mode(input.base_preset, input.brush, input.stroke));
    let asleep = |id: &str, home| if two_colors && tool_settings::is_second_tip_setting(id) {
        not_two_colors(localizer)
    } else {
        localizer.text(match home {
            SettingHome::Texture => MessageId::BRUSH_SETTINGS_WORKS_WITH_TEXTURE,
            _ => MessageId::BRUSH_SETTINGS_WORKS_WITH_SECOND_TIP,
        })
    };
    let choice_view = |home, option: &ToolOption, enabled, brush: &BrushSnapshot, defaults: &BrushSnapshot| -> Option<BrushSettingsChoice> {
        let (id, changed, default_tooltip) = choice_default(option, brush, defaults, input.overrides, localizer)?;
        let in_tool_panel = tool_settings::panel_choice(id, brush).map(|id| input.panel.contains(&id));
        let panel_label = in_tool_panel.map(|shown| {
            if shown { MessageId::BRUSH_SETTINGS_HIDE_FROM_TOOL_PANEL } else { MessageId::BRUSH_SETTINGS_SHOW_IN_TOOL_PANEL }
        });
        let menu = [
            changed.then(|| command(MessageId::BRUSH_SETTINGS_RESET_SETTING, crate::UiAction::ResetToolSetting { id: id.into() })),
            panel_label.map(|label| command(label, crate::UiAction::BrushSettings { action: BrushSettingsAction::ShowInToolPanel { setting: id.into() } })),
        ].into_iter().flatten().collect();
        let blocked = if enabled { tool_settings::blocked(id, brush).map(|reason| reason.text(localizer)) } else { Some(asleep(id, home)) };
        let works = blocked.is_none();
        let in_use = works && tool_settings::choice_in_use(id, brush);
        let basic = tool_settings::own_texture_setting(id).is_none() && !tool_settings::stays_folded(id, brush)
            && (tool_settings::choice_basic(id) && (works || !enabled) || works && settled(id));
        let description = blocked.unwrap_or_else(|| if id == "second_mode" && two_colors {
            localizer.text(MessageId::TOOL_SETTING_ABOUT_SECOND_TIP_TWO_COLORS)
        } else {
            about(id)
        });
        let note = works.then(|| tool_settings::mixing_choice_note(id, brush).or_else(|| tool_settings::grain_choice_note(id, brush))).flatten()
            .map_or_else(|| Arc::from(""), |note| localizer.text(note));
        Some(BrushSettingsChoice {
            option: option.clone(),
            description,
            note,
            changed,
            basic,
            in_use,
            enabled: works,
            in_tool_panel,
            panel_tooltip: panel_label.map_or_else(|| Arc::from(""), |label| localizer.text(label)),
            default_tooltip,
            menu,
        })
    };
    let choice_sources = input.choices.iter().map(|choice| (choice, true, input.brush, input.defaults))
        .chain(dormant.choices.iter().map(|choice| (choice, false, dormant.brush, dormant.defaults)));
    for (&(home, ref option), enabled, brush, defaults) in choice_sources {
        let defaults = if tool_settings::chooses_kind(option) { input.default_kinds } else { defaults };
        let Some(choice) = choice_view(home, option, enabled, brush, defaults) else { continue };
        let target = group(&mut sections, home, localizer);
        target.changed |= choice.changed;
        target.choices.push(choice);
    }
    let row_view = |home, setting: &ToolSetting, pen: Vec<BrushPenPart>, enabled, brush: &BrushSnapshot, defaults: &BrushSnapshot| -> BrushSettingRow {
        let default = special_setting_default(setting.id)
            .or_else(|| tool_settings::default_value(setting.id, brush, defaults))
            .unwrap_or(setting.value);
        let mut details = setting_details(brush, defaults, setting, localizer);
        if !enabled {
            details.description = tool_settings::blocked(setting.id, input.brush).map_or_else(|| asleep(setting.id, home), |reason| reason.text(localizer));
        }
        if input.paper_tooth_fallback && setting.id == "grain_paper_tooth" && enabled && !details.disabled {
            details.description = tool_settings::paper_tooth_fallback(localizer);
        }
        let (disabled, default_tooltip) = (details.disabled, details.default_tooltip.clone());
        let only_opens = tool_settings::only_opens(setting.id);
        let changed = details.changed || pen.iter().any(BrushPenPart::changed) || only_opens && tool_settings::point_differs(brush, defaults);
        let part = words::part_of(setting.id).is_some();
        let in_tool_panel = (!part && !only_opens && !tool_settings::always_in_panel(setting.id)).then(|| input.panel.contains(&tool_settings::panel_item(setting.id)));
        let panel_label = match in_tool_panel {
            None => MessageId::BRUSH_SETTINGS_ALWAYS_IN_TOOL_PANEL,
            Some(true) => MessageId::BRUSH_SETTINGS_HIDE_FROM_TOOL_PANEL,
            Some(false) => MessageId::BRUSH_SETTINGS_SHOW_IN_TOOL_PANEL,
        };
        let action = |action| crate::UiAction::BrushSettings { action };
        let menu = [
            changed.then(|| command(MessageId::BRUSH_SETTINGS_RESET_SETTING, action(BrushSettingsAction::ResetSetting { id: setting.id.into() }))),
            in_tool_panel.map(|_| command(panel_label, action(BrushSettingsAction::ShowInToolPanel { setting: setting.id.into() }))),
            (!only_opens && (!details.dynamics.is_empty() || !pen.is_empty())).then(|| BrushRowMenuItem::PenDynamics { label: localizer.text(MessageId::BRUSH_SETTINGS_PEN_DYNAMICS_MENU) }),
        ].into_iter().flatten().collect();
        let works = enabled && !disabled;
        let pen_sets = enabled && tool_settings::set_by_pen(setting.id, brush);
        let basic = tool_settings::own_texture_setting(setting.id).is_none() && (works || pen_sets) && (tool_settings::is_basic(setting.id, input.base_preset, brush) || pen_sets
            || settled(setting.id) && !tool_settings::stays_folded(setting.id, brush));
        let in_use = works && (tool_settings::is_in_use(setting.id, brush) || !details.inputs.is_empty());
        BrushSettingRow {
            setting: ToolSetting { details, ..setting.clone().ungrouped() },
            default,
            default_tooltip,
            changed,
            basic,
            in_use,
            enabled: works,
            pen_sets,
            only_opens,
            in_tool_panel,
            panel_tooltip: localizer.text(panel_label),
            menu,
            pen,
        }
    };
    let sources = CurveSources { base: input.base_preset, live: input.curves, saved: input.default_curves, defaults: input.defaults,
        natural: natural_parts(input.brush) };
    let pen_view = |home, setting: &str, enabled, brush: &BrushSnapshot, defaults: &BrushSnapshot| -> Vec<BrushPenPart> {
        let shown: Vec<_> = words::pen_parts(brush, setting).filter(|part| part.curve().is_some() || part.more().next().is_some()).collect();
        if shown.is_empty() { return Vec::new(); }
        shown.into_iter().flat_map(|part| {
            let curve = part.input().zip(part.curve()).map(|(input, key)| BrushPenPart::Curve {
                key, target: crate::CurveEditorTarget::BrushInput { key },
                curve: brush_curve_view(sources.points(key), sources.edited(key), session.curve_selected.get(&key).copied(), session.curve_epoch,
                    curve_range(brush, input, key, &[], localizer), localizer),
                blocked: part.curve_blocked(brush).map_or_else(|| "".into(), |reason| reason.text(localizer)),
            });
            let tilts = (setting == tool_settings::POINT_SHAPE).then(|| BrushPenPart::Choice { choice: point_tilts(session.point_tilt, enabled, localizer) });
            let shown = part.more().filter(|id| tool_settings::point_place(id).is_none_or(|place| place / 5 == session.point_tilt));
            let parts = shown.filter_map(|id| match (tool_settings::control(input.base_preset, brush, id, localizer), tool_settings::choice(id)) {
                (Some(number), _) => {
                    let mut row = row_view(home, &number, Vec::new(), enabled, brush, defaults);
                    row.shorten(localizer);
                    let use_shared = localizer.text(MessageId::BRUSH_SETTINGS_PEN_USE_SHARED_VALUE);
                    if words::follows_shared(id, row.default) { row.default_tooltip = use_shared.clone(); }
                    let shared = words::follows_shared(id, number.value);
                    if shared { row.setting.value = tool_settings::value(brush, words::SHARED_TILT_START).unwrap_or(number.value); }
                    Some(BrushPenPart::Number { row, use_shared: (!shared && words::can_follow_shared(id)).then_some(use_shared) })
                }
                (None, Some(choice)) if tool_settings::supports(brush, id) => choice_view(home, &choice.switch(brush, localizer), enabled, brush, defaults).map(|mut choice| {
                    choice.shorten(localizer);
                    BrushPenPart::Choice { choice }
                }),
                _ => None,
            }).collect::<Vec<_>>();
            part.heading(localizer).map(|label| BrushPenPart::Heading { label }).into_iter().chain(curve).chain(tilts).chain(parts)
        }).collect()
    };
    let opener = tool_settings::control(input.base_preset, input.brush, tool_settings::POINT_SHAPE, localizer);
    let control_sources = input.controls.iter().chain(&opener).map(|setting| (setting, true, input.brush, input.defaults))
        .chain(dormant.controls.iter().map(|setting| (setting, false, dormant.brush, dormant.defaults)));
    for (setting, enabled, brush, defaults) in control_sources {
        let Some(home) = setting.details.home else { continue };
        if enabled && !settled(setting.id) && !input.offers.has(setting.id) { continue; }
        let row = row_view(home, setting, pen_view(home, setting.id, enabled, brush, defaults), enabled, brush, defaults);
        let target = group(&mut sections, home, localizer);
        target.changed |= row.changed && counts(setting.id);
        target.rows.push(row);
    }
    if input.paints_color
        && tool_settings::paints_color_for(input.base_preset, input.brush)
        && input.brush.color_dynamics.secondary_color_source == layer_core::SecondColorSource::Brush
    {
        let current_linear = input.brush.color_dynamics.secondary_color_rgba_linear;
        let default_linear = input.defaults.color_dynamics.secondary_color_rgba_linear;
        let color_changed = current_linear.into_iter().zip(default_linear).any(|(a, b)| (a - b).abs() >= 1e-6);
        let color = layer_core::color::RgbColor::from_linear(input.space, current_linear)
            .unwrap_or(layer_core::color::RgbColor::BLACK);
        let default_color = layer_core::color::RgbColor::from_linear(input.space, default_linear)
            .unwrap_or(layer_core::color::RgbColor::BLACK);
        let in_use = true;
        let menu = color_changed
            .then(|| command(MessageId::BRUSH_SETTINGS_RESET_SETTING, crate::UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "secondary_color".into() } }))
            .into_iter()
            .collect();
        let target = group(&mut sections, SettingHome::Color, localizer);
        target.changed |= color_changed;
        target.colors.push(BrushSettingsColor {
            id: "secondary_color",
            label: localizer.text(MessageId::BRUSH_SETTINGS_SECONDARY_COLOR),
            description: about("secondary_color"),
            color,
            default: default_color,
            default_tooltip: localizer.text(MessageId::BRUSH_SETTINGS_COLOR_DEFAULT),
            changed: color_changed,
            basic: true,
            in_use,
            menu,
        });
    }
    let mut pen_active = Vec::new();
    let mut pen_active_curve_edits = Vec::new();
    let mut pen_unused = Vec::new();
    let mut pen_section_changed = false;
    let mut curve_changes = 0;
    let pen_rows: Vec<_> = sections.iter().filter(|group| group.section == BrushSettingsSection::Pen).flat_map(|group| group.rows.clone()).collect();
    let responding: Vec<_> = input.controls.iter().filter(|setting| tool_settings::supports_dynamic(input.brush, setting.id)).collect();
    let rows_of = |input| pen_rows.iter().filter(move |row| pen_input_of(row.setting.id) == input);
    let second_shared = BrushCurveKey::of_channel(TipTarget::Second, layer_core::ResponseChannel::PressureOverall)
        .filter(|_| sources.natural[1] && tool_settings::is_second_brush_mode(tool_settings::shown_second_mode(input.base_preset, input.brush, input.stroke)));
    for pen_input in PenInput::ALL {
        if pen_input == PenInput::Fade && !tool_settings::offers_fade(input.brush) { continue; }
        let shared_key = BrushCurveKey::Input(pen_input);
        let shared_changed = !same_curve_points(&sources.points(shared_key), &sources.default_points(shared_key));
        let second_shared = second_shared.filter(|key| key.input() == pen_input);
        let own_edit = |key: &BrushCurveKey| (key.is_setting() || Some(*key) == second_shared) && key.input() == pen_input && sources.edited(*key);
        let setting_edits = input.curves.keys().filter(|key| own_edit(key)).count();
        curve_changes += usize::from(shared_changed) + setting_edits;
        let mut bindings = Vec::new();
        let mut addable = Vec::new();
        let mut any_default_removed = false;
        for setting in &responding {
            let listed = bindings.len();
            for response in responses(input.brush, input.defaults, setting.id, pen_input, localizer) {
                let dynamic_id = response.id;
                let current = response.value(input.brush).unwrap_or(0.0);
                let default = response.value(input.defaults).unwrap_or(0.0);
                if current == 0.0 && !session.held_responses.contains(dynamic_id) {
                    any_default_removed |= default != 0.0;
                    continue;
                }
                let Some(numeric) = response.numeric(input.brush) else { continue };
                let binding_changed = (current - default).abs() > 1e-6;
                let name = part_label(&setting.label, &response.range, localizer);
                let mut args = FluentArgs::new();
                args.set("input", localizer.text(pen_input.label()).to_string());
                args.set("setting", name.to_string());
                let key = words::curve_of(dynamic_id);
                let label = if key.is_none_or(|key| !key.shares_curves() || sources.follows_shared(key)) {
                    name.clone()
                } else {
                    localizer.format(MessageId::BRUSH_SETTINGS_PEN_OWN_CURVE, &args).into()
                };
                bindings.push(BrushPenBindingView {
                    setting_id: setting.id,
                    dynamic_id,
                    name,
                    label,
                    amount: ToolSetting {
                        preview: false,
                        id: dynamic_id,
                        label: setting.label.clone(),
                        label_id: setting.label_id,
                        group_id: "",
                        group: Arc::from(""),
                        numeric,
                        value: current,
                        details: crate::ToolSettingDetails { description: localizer.format(MessageId::BRUSH_SETTINGS_PEN_AMOUNT, &args).into(), ..Default::default() },
                    },
                    changed: binding_changed,
                    remove: crate::UiAction::BrushSettings {
                        action: BrushSettingsAction::RemovePenBinding {
                            setting: dynamic_id.into(),
                            input: pen_input,
                        },
                    },
                    remove_tooltip: localizer.format(MessageId::BRUSH_SETTINGS_PEN_REMOVE, &args).into(),
                });
            }
            if bindings.len() == listed && tool_settings::response(input.brush, setting.id, pen_input).is_some() {
                addable.push(BrushPenAddableSetting {
                    setting_id: setting.id,
                    label: setting.label.clone(),
                    action: crate::UiAction::BrushSettings {
                        action: BrushSettingsAction::AddPenBinding {
                            setting: setting.id.into(),
                            input: pen_input,
                        },
                    },
                });
            }
        }
        let input_changed = shared_changed || setting_edits > 0 || bindings.iter().any(|b| b.changed) || any_default_removed;
        pen_section_changed |= input_changed;
        let used = !bindings.is_empty() || rows_of(pen_input).any(|row| row.changed || row.in_use);
        if used || shared_changed || setting_edits > 0 || session.open_inputs.contains(&pen_input) {
            let own_curves: Vec<_> = bindings.iter().filter_map(|binding| Some((binding, words::curve_of(binding.dynamic_id)?))).collect();
            let own_keys: Vec<_> = own_curves.iter().map(|(_, key)| *key).collect();
            let all_own = !own_keys.is_empty() && own_keys.iter().all(|&key| !sources.follows_shared(key));
            let selected = session.curve_choice.get(&pen_input).copied()
                .filter(|key| *key == shared_key || own_keys.contains(key) || Some(*key) == second_shared)
                .unwrap_or(if all_own { own_keys[0] } else { shared_key });
            let current_pts = sources.points(selected);
            let curve_changed = if selected == shared_key { shared_changed } else { sources.edited(selected) };
            let choose = |key, label: Arc<str>| BrushPenCurveChoice {
                label,
                selected: key == selected,
                action: crate::UiAction::BrushSettings { action: BrushSettingsAction::ChooseCurve { input: pen_input, key } },
            };
            let curve_menu = (!own_keys.is_empty() || second_shared.is_some()).then(|| {
                let shared = (second_shared.is_some() || own_keys.iter().any(|key| key.shares_curves())).then(|| choose(shared_key, localizer.text(MessageId::BRUSH_SETTINGS_PEN_SHARED_CURVE)));
                let choices: Vec<_> = shared.into_iter()
                    .chain(second_shared.map(|key| choose(key, localizer.text(MessageId::BRUSH_SETTINGS_SECOND_TIP))))
                    .chain(own_curves.iter().map(|&(binding, key)| choose(key, binding.name.clone())))
                    .collect();
                BrushPenCurveMenu {
                    label: localizer.text(MessageId::BRUSH_SETTINGS_PEN_CURVE),
                    selected: choices.iter().find(|choice| choice.selected).map(|choice| choice.label.clone()).unwrap_or_default(),
                    choices,
                    use_shared: (selected.is_setting() && selected.shares_curves() && !sources.follows_shared(selected)).then(|| BrushPenCurveChoice {
                        label: localizer.text(MessageId::BRUSH_SETTINGS_PEN_USE_SHARED_CURVE),
                        selected: false,
                        action: crate::UiAction::BrushSettings { action: BrushSettingsAction::UseSharedCurve { key: selected } },
                    }),
                }
            });
            let mut args = FluentArgs::new();
            args.set("input", localizer.text(pen_input.label()).to_string());
            let has_curve_edits = shared_changed || setting_edits > 0;
            let expanded = session.expanded_inputs.contains(&pen_input);
            let summary = pen_input_summary(expanded, &bindings, has_curve_edits, localizer);
            pen_active_curve_edits.push(has_curve_edits);
            pen_active.push(BrushPenInputView {
                input: pen_input,
                label: localizer.text(pen_input.label()),
                description: localizer.text(pen_input.about()),
                add_tooltip: localizer.format(MessageId::BRUSH_SETTINGS_PEN_ADD_TOOLTIP, &args).into(),
                icon: pen_input.icon(),
                expanded,
                summary,
                curve_target: crate::CurveEditorTarget::BrushInput { key: selected },
                curve: brush_curve_view(
                    current_pts,
                    curve_changed,
                    session.curve_selected.get(&selected).copied(),
                    session.curve_epoch,
                    curve_range(input.brush, pen_input, selected, &own_keys, localizer),
                    localizer,
                ),
                curve_changed,
                curve_menu,
                bindings,
                addable,
                changed: input_changed,
            });
        } else {
            pen_unused.push(BrushPenUnusedInput {
                input: pen_input,
                label: localizer.text(pen_input.label()),
                description: localizer.text(pen_input.about()),
                icon: pen_input.icon(),
                action: crate::UiAction::BrushSettings {
                    action: BrushSettingsAction::OpenPenInput { input: pen_input },
                },
            });
        }
    }
    let mut pen = BrushPenSectionView {
        note: localizer.text(MessageId::BRUSH_SETTINGS_PEN_NOTE),
        add_setting_label: localizer.text(MessageId::BRUSH_SETTINGS_PEN_ADD_SETTING),
        more_inputs_label: localizer.text(MessageId::BRUSH_SETTINGS_PEN_MORE_INPUTS),
        active: pen_active,
        unused: pen_unused,
    };
    let (tip_well, tip_picture_colors) = if input.brush.is_stamp() {
        let of_primary = |brush| SavedBrushTip::of_brush(brush, TipTarget::Primary);
        let default_tip = of_primary(input.defaults);
        let current = input.tip_override.cloned().unwrap_or_else(|| of_primary(input.brush));
        let kinds: Vec<_> = current.assets().iter().enumerate().map(|(i, asset)| {
            tip_picture_kind(input.papers, asset, current.color_at(i), default_tip.default_color_for(asset, current.slot_id_at(i), i))
        }).collect();
        let color_switch = picture_colors_choice(
            PictureColorTarget::Tip, input.brush, &kinds, current.has_active_color(), default_tip.default_picture_colors_on(input.papers), localizer, &command,
        );
        let well = tip_well_view(
            TipTarget::Primary, TipTarget::Primary.labels(words.is_empty()), true, &current, &default_tip, color_switch.is_some(),
            tip_shapes(TipTarget::Primary, tool_settings::SECOND_MODE_OFF), &session.pictures, &input, localizer, &about, &command,
        );
        (Some(well), color_switch)
    } else { (None, None) };
    let second_mode = tool_settings::shown_second_mode(input.base_preset, input.brush, input.stroke);
    let second_well_mode = if second_mode == tool_settings::SECOND_MODE_OFF {
        let mode = tool_settings::shown_second_mode(input.base_preset, dormant.brush, input.stroke);
        (mode != tool_settings::SECOND_MODE_OFF).then_some((mode, false))
    } else {
        Some((second_mode, true))
    };
    let second_tip_well = second_well_mode.map(|(mode, enabled)| {
        let saved = |brush: &BrushSnapshot| {
            let tip = tool_settings::second_tip_image(brush).cloned().unwrap_or(layer_core::BrushTip::AnalyticEllipse);
            match tool_settings::borrowed_second_tip(tool_settings::is_two_colors_mode(mode), &tip, &input.brush.tip) {
                Some(borrowed) => SavedBrushTip::from_tip(&borrowed),
                None => SavedBrushTip::of_brush(brush, TipTarget::Second),
            }
        };
        let current = input.second_tip_override.cloned().unwrap_or_else(|| saved(input.brush));
        let default_tip = saved(input.defaults);
        tip_well_view(TipTarget::Second, TipTarget::Second.labels(words.is_empty()), enabled, &current, &default_tip, false, tip_shapes(TipTarget::Second, mode), &session.pictures, &input, localizer, &about, &command)
    });
    for (well, home) in [(&tip_well, SettingHome::Tip), (&second_tip_well, SettingHome::SecondTip)] {
        if let Some(well) = well {
            group(&mut sections, home, localizer).changed |= well.changed;
        }
    }
    if let Some(choice) = tip_picture_colors {
        let target = group(&mut sections, SettingHome::Tip, localizer);
        target.changed |= choice.changed;
        target.choices.push(choice);
    }
    let texture_view = |target: TipTarget| {
        let shown = tool_settings::part(input.brush, target).is_some_and(tool_settings::takes_texture)
            && (target == TipTarget::Primary || second_tip_well.is_some());
        if !shown { return (None, None); }
        let default_texture = input.default_textures[target as usize].clone();
        let current_texture = input.texture_overrides[target as usize].unwrap_or(&default_texture).clone();
        let color_switch = (target == TipTarget::Primary
            && input.brush.grain.as_ref().is_some_and(layer_core::BrushGrain::follows_stroke))
            .then(|| {
                let default_color = (current_texture.asset() == default_texture.asset()).then(|| default_texture.color()).flatten();
                let kind = current_texture.asset().and_then(|asset| texture_picture_kind(input.papers, asset, current_texture.color(), default_color));
                picture_colors_choice(
                    PictureColorTarget::Texture, input.brush, &[kind], current_texture.has_active_color(),
                    default_texture.default_picture_colors_on(input.papers), localizer, &command,
                )
            })
            .flatten();
        let texture_changed = if color_switch.is_some() {
            current_texture.clone().without_color() != default_texture.clone().without_color()
        } else {
            current_texture != default_texture
        };
        let choose = |asset: Option<&str>| crate::UiAction::BrushSettings {
            action: BrushSettingsAction::SelectTextureImage { target, asset: asset.map(str::to_owned) },
        };
        let can_color_texture = target == TipTarget::Primary
            && input.paints_color
            && input.brush.grain.as_ref().is_some_and(layer_core::BrushGrain::follows_stroke)
            && tool_settings::picture_colors_blocked(PictureColorTarget::Texture, input.brush).is_none();
        let pick = |id: &str, label: Arc<str>, group| {
            let selected = current_texture.asset() == Some(id);
            let default_color = (default_texture.asset() == Some(id)).then(|| default_texture.color()).flatten();
            let current_color = selected.then(|| current_texture.color()).flatten();
            let kind = texture_picture_kind(input.papers, id, current_color, default_color);
            let show_color = can_color_texture && (!selected || current_texture.has_active_color());
            let (preview_key, colored) = tile_preview_style(id, kind, show_color);
            BrushPictureTile {
                preview_key,
                colored,
                selected,
                preview_side: layer_core::paper::PREVIEW_SIZE as u32,
                ..BrushPictureTile::new(Arc::from(id), label, Some(group), choose(Some(id)))
            }
        };
        let paper_label = |id: &str| layer_core::paper::built_in_papers().iter().find(|paper| *paper.id == *id)
            .map(|paper| crate::session::effects::resource_label(&paper.label, localizer))
            .or_else(|| input.paper_library.iter().find(|entry| entry.id == id).map(|entry| Arc::from(entry.name.as_str())));
        let document_paper = paper_label(&input.document_paper_key);
        let menus = crate::brush_pictures::OwnTexture::menus(target);
        let brought = |message, name: Option<&Arc<str>>, values: [u8; 2]| -> Arc<str> {
            let mut args = FluentArgs::new();
            for ((menu, value), arg) in menus.into_iter().zip(values).zip(["placement", "mode"]) {
                let label = (menu.options)().into_iter().find(|(option, _)| *option == value).map(|(_, label)| localizer.text(label).to_string());
                args.set(arg, label.unwrap_or_default());
            }
            if let Some(name) = name { args.set("name", name.to_string()); }
            localizer.format(message, &args).into()
        };
        let has_none = tool_settings::can_go_without_texture(input.brush);
        let keep = session.pictures.closed_keep(BrushPictureLibrary::texture(target), has_none);
        let extra = [current_texture.tile_id(), default_texture.tile_id()];
        let want = |id: &str| keep.is_none_or(|keep| keep.iter().any(|k| k == id) || extra.contains(&id));
        let want_paper = |id: &str| keep.is_none_or(|keep| {
            keep.iter().map(String::as_str).chain(extra).any(|k| layer_core::paper::paper_id_from_asset(k) == Some(id))
        });
        let mut tiles = Vec::new();
        if has_none {
            tiles.push(BrushPictureTile::none(current_texture == SavedBrushTexture::Off, localizer.text(MessageId::RESOURCES_PAPER_NONE),
                crate::UiAction::BrushSettings { action: BrushSettingsAction::ClearTexture { target } }));
        }
        let document_label = localizer.text(MessageId::BRUSH_SETTINGS_TEXTURE_CANVAS_PAPER);
        tiles.push(BrushPictureTile {
            preview_key: Arc::from(format!("{DOCUMENT_PAPER_TEXTURE}#{}", input.document_paper_key)),
            preview_side: layer_core::paper::PREVIEW_SIZE as u32,
            tooltip: document_paper.as_ref().map_or_else(|| document_label.clone(), |paper| format!("{document_label}: {paper}").into()),
            badge: Some("layer-paper-symbolic"),
            selected: current_texture == SavedBrushTexture::DocumentPaper,
            ..BrushPictureTile::new(Arc::from(DOCUMENT_PAPER_TEXTURE), document_label, Some(BrushPictureGroup::Paper), choose(None))
        });
        tiles.extend(layer_core::paper::built_in_papers().iter().filter(|paper| paper.texture.is_some() && want_paper(&paper.id)).map(|paper| pick(
            &layer_core::paper::paper_asset_id(&paper.id), crate::session::effects::resource_label(&paper.label, localizer), BrushPictureGroup::of_paper(&paper.id))));
        tiles.extend(input.paper_library.iter().filter(|entry| want_paper(&entry.id)).map(|entry| pick(&layer_core::paper::paper_asset_id(&entry.id), Arc::from(entry.name.as_str()), BrushPictureGroup::Imported)));
        let mut recipe_textures: Vec<&str> = Vec::new();
        for asset in [current_texture.asset(), default_texture.asset()].into_iter().flatten() {
            if SavedBrushTexture::custom_file_asset(asset)
                && let Some(raw) = layer_core::paper::paper_id_from_asset(asset)
                && !input.paper_library.iter().any(|entry| entry.id == raw)
                && !recipe_textures.contains(&asset)
            {
                recipe_textures.push(asset);
            }
        }
        tiles.extend(recipe_textures.into_iter().filter(|asset| want(asset)).map(|asset| BrushPictureTile {
            preview_side: layer_core::tip_masks::TIP_PREVIEW_SIZE,
            ..pick(asset, input.title.clone(), BrushPictureGroup::Brushes)
        }));
        tiles.extend(crate::brush_pictures::own_textures().iter().filter(|texture| want(texture.asset)).map(|texture| {
            let tile = pick(texture.asset, texture.label(localizer), BrushPictureGroup::Brushes);
            let tooltip = brought(MessageId::BRUSH_SETTINGS_PICTURES_BRINGS, Some(&tile.label), texture.menu_values);
            BrushPictureTile { tooltip, preview_side: layer_core::tip_masks::TIP_PREVIEW_SIZE, ..tile }
        }));
        if target == TipTarget::Second && !tool_settings::is_second_brush_mode(second_mode) {
            let reason = asleep("second_size", SettingHome::SecondTip);
            for tile in &mut tiles { (tile.enabled, tile.tooltip) = (false, reason.clone()); }
        }
        let label_of = |texture: &SavedBrushTexture| tiles.iter().find(|tile| *tile.id == *texture.tile_id()).map(|tile| tile.label.clone());
        let image_label = localizer.text(MessageId::BRUSH_SETTINGS_TEXTURE_IMAGE);
        let default_name = label_of(&default_texture).unwrap_or_else(|| image_label.clone());
        let from_a_brush = current_texture.asset().is_some_and(layer_core::tip_masks::is_builtin_stroke_texture);
        let named = [
            label_of(&current_texture).unwrap_or_else(|| image_label.clone()),
            match () {
                _ if current_texture == SavedBrushTexture::DocumentPaper => document_paper.unwrap_or_else(|| Arc::from("")),
                _ if from_a_brush && !texture_changed => localizer.text(MessageId::BRUSH_SETTINGS_PICTURES_OWN),
                _ if from_a_brush => brought(MessageId::BRUSH_SETTINGS_PICTURES_WITH, None, menus.map(|menu| menu.value(input.brush))),
                _ => Arc::from(""),
            },
        ];
        let mut args = FluentArgs::new();
        args.set("value", default_name.to_string());
        let menu = texture_changed
            .then(|| {
                command(
                    MessageId::BRUSH_SETTINGS_RESET_SETTING,
                    crate::UiAction::BrushSettings {
                        action: BrushSettingsAction::ResetSetting { id: target.texture_id().into() },
                    },
                )
            })
            .into_iter()
            .collect();
        (Some(BrushTextureWellView {
            label: image_label,
            description: about("texture_image"),
            pictures: session.pictures.view(BrushPictureLibrary::texture(target), tiles, named, (MessageId::BRUSH_SETTINGS_TEXTURE_IMPORT, BrushSettingsAction::ImportTexture { target }), localizer),
            changed: texture_changed,
            default_tooltip: localizer.format(MessageId::BRUSH_SETTINGS_DEFAULT, &args).into(),
            menu,
        }), color_switch)
    };
    let [(texture_well, texture_picture_colors), (second_texture_well, _)] = [TipTarget::Primary, TipTarget::Second].map(texture_view);
    for (well, home) in [(&texture_well, SettingHome::Texture), (&second_texture_well, SettingHome::SecondTip)] {
        if let Some(well) = well { group(&mut sections, home, localizer).changed |= well.changed; }
    }
    if let Some(choice) = texture_picture_colors {
        let target = group(&mut sections, SettingHome::Texture, localizer);
        target.changed |= choice.changed;
        target.choices.push(choice);
    }
    let brush_type = BrushType::of(input.brush).map(|current| {
        let default = input.default_brush_type.unwrap_or(current);
        let styled = current == BrushType::Stamp && words::is_procreate_style(input.brush);
        let type_changed = current != default || current == BrushType::Stamp && words::style_changed(input.brush, input.default_style);
        let (label, about) = (MessageId::BRUSH_SETTINGS_TYPE_STAMP_PROCREATE, MessageId::BRUSH_SETTINGS_TYPE_ABOUT_STAMP_PROCREATE);
        let mut args = FluentArgs::new();
        args.set("value", localizer.text(if default == BrushType::Stamp && words::is_procreate_style(input.default_style) { label } else { default.label() }).to_string());
        let option = |kind, label, about, selected, action| BrushTypeOption {
            kind, label: localizer.text(label), description: localizer.text(about), selected, action: crate::UiAction::BrushSettings { action },
        };
        let options: Vec<_> = BrushType::ALL.into_iter().flat_map(|kind| {
            let plain = if kind == BrushType::Stamp { BrushSettingsAction::SetStampStyle { procreate: false } } else { BrushSettingsAction::SetType { brush_type: kind } };
            let procreate = (kind == BrushType::Stamp).then(|| option(kind, label, about, styled, BrushSettingsAction::SetStampStyle { procreate: true }));
            std::iter::once(option(kind, kind.label(), kind.about(), kind == current && !styled, plain)).chain(procreate)
        }).collect();
        let menu = type_changed
            .then(|| command(MessageId::BRUSH_SETTINGS_RESET_SETTING, crate::UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: "brush_type".into() } }))
            .into_iter()
            .collect();
        BrushTypeView {
            label: localizer.text(MessageId::BRUSH_SETTINGS_TYPE),
            description: localizer.text(if styled { about } else { current.about() }),
            current,
            default,
            changed: type_changed,
            default_tooltip: localizer.format(MessageId::BRUSH_SETTINGS_DEFAULT, &args).into(),
            options,
            menu,
        }
    });
    let pen_group = group(&mut sections, SettingHome::Pen, localizer);
    pen_group.changed |= pen_section_changed;
    let listed = |id: &str| sections.iter().any(|group| group.rows.iter().any(|row| row.setting.id == tool_settings::base_setting(id)) || group.choices.iter().any(|choice| choice.id() == Some(id)));
    let mut hidden: Vec<_> = input.overrides.into_iter().flat_map(|overrides| overrides.keys())
        .filter(|id| (tool_settings::is_second_tip_setting(id) || tool_settings::comes_and_goes(id)) && !listed(id))
        .filter_map(|id| tool_settings::home(id)).collect();
    hidden.extend((second_tip_well.is_none() && input.second_tip_override.is_some()).then_some(SettingHome::SecondTip));
    for &home in &hidden { group(&mut sections, home, localizer).changed = true; }
    let hidden_color = usize::from(
        input.paints_color
            && tool_settings::paints_color_for(input.base_preset, input.brush)
            && input.brush.color_dynamics.secondary_color_source != layer_core::SecondColorSource::Brush
            && input.has_color_override,
    );
    if hidden_color > 0 {
        group(&mut sections, SettingHome::Color, localizer).changed = true;
    }
    let changes = hidden.len() + hidden_color + sections.iter().map(|group| group.rows.iter().filter(|row| row.changed && counts(row.setting.id) && row.setting.id != tool_settings::THINNEST_LINE).count()
        + group.choices.iter().filter(|choice| choice.changed && choice.id().and_then(tool_settings::angle_follow).is_none()).count()
        + group.colors.iter().filter(|color| color.changed).count()).sum::<usize>()
        + curve_changes
        + [&tip_well, &second_tip_well].into_iter().flatten().filter(|well| well.changed).count()
        + [&texture_well, &second_texture_well].into_iter().flatten().filter(|well| well.changed).count()
        + usize::from(brush_type.as_ref().is_some_and(|kind| kind.changed));
    sections.extend(main_page(&sections, input.panel, input.actions, localizer));
    sections.sort_by_key(|group| BrushSettingsSection::ALL.iter().position(|section| *section == group.section));
    let changes_text: Arc<str> = if changes == 0 { Arc::from("") } else {
        let mut args = FluentArgs::new();
        args.set("count", changes);
        Arc::from(localizer.format(MessageId::BRUSH_SETTINGS_CHANGES, &args))
    };
    let section = if sections.iter().any(|group| group.section == session.section) { session.section }
        else { sections.first().map_or_else(BrushSettingsSection::default, |group| group.section) };
    let (shown, more) = if words.is_empty() {
        sections.iter().find(|group| group.section == section).map_or((Vec::new(), Vec::new()), |group| {
            let second = (second_tip_well.as_ref().filter(|well| well.on), second_texture_well.as_ref().filter(|well| well.pictures.tiles.iter().any(|tile| tile.enabled)));
            let (page, more) = group.clone().with_page_labels(localizer).page(&session.more, second, localizer);
            (vec![page], more)
        })
    } else {
        let english = Localizer::shared(crate::UiLanguage::English);
        let well_matches = |tip: &BrushTipWellView, target: TipTarget| {
            let order_texts = tip.order.as_ref().into_iter().flat_map(|order| {
                let (ToolOption::Choice { label, items, .. } | ToolOption::Checklist { label, items, .. }) = &order.option else { return Vec::new() };
                std::iter::once(&**label).chain(items.iter().map(|i| &*i.label)).collect()
            });
            let [en_shape, en_images, en_order] = target.labels(false).map(|label| english.text(label));
            let mut terms: Vec<&str> = vec![&*tip.shape_label, &*en_shape, "tip", "shape"];
            if target == TipTarget::Second {
                terms.extend(aliases("second_mode"));
            }
            terms.extend(tip.shape_options.iter().map(|o| &*o.label));
            terms.extend([&*tip.images_label, &*en_images, "image"]);
            if tip.order.is_some() {
                terms.extend([&*en_order, "order"]);
                terms.extend(order_texts);
            }
            found(&words, terms)
        };
        let tip_matches = tip_well.as_ref().is_some_and(|tip| well_matches(tip, TipTarget::Primary));
        let second_tip_matches = second_tip_well.as_ref().is_some_and(|tip| well_matches(tip, TipTarget::Second));
        let texture_matches = texture_well.as_ref().is_some_and(|texture| {
            let en_texture = english.text(MessageId::BRUSH_SETTINGS_TEXTURE_IMAGE);
            found(&words, [&*texture.label, &*en_texture, "texture", "paper", "grain", "image", "pattern", "dry brush"])
        });
        let matched = sections.iter().filter_map(|group| {
            if group.section == BrushSettingsSection::Main {
                BrushSettingsGroup { choices: Vec::new(), rows: Vec::new(), ..group.clone() }.matching(&words)
            } else if group.section == BrushSettingsSection::Pen {
                let group_en = english.text(group.section.label());
                let section_matches = found(&words, [&*group.label, &*group_en, "curve", "dynamics", "pen"]);
                if !section_matches {
                    let mut kept_active = Vec::new();
                    let mut kept_edits = Vec::new();
                    for (entry, has_edits) in pen.active.drain(..).zip(pen_active_curve_edits.drain(..)) {
                        let input_en = english.text(entry.input.label());
                        let about_en = english.text(entry.input.about());
                        let binding_en: Vec<_> = entry.bindings.iter().map(|b| english.text(b.amount.label_id)).collect();
                        let matches_input = found(&words, [
                            &*entry.label, &*input_en, &*entry.description, &*about_en,
                        ]
                            .into_iter()
                            .chain(entry.bindings.iter().flat_map(|b| [&*b.label, &*b.amount.label]))
                            .chain(binding_en.iter().map(|t| &**t))
                            .chain(entry.bindings.iter().flat_map(|b| aliases(b.setting_id).iter().copied()))
                            .chain(rows_of(entry.input).map(|row| &*row.setting.label)));
                        if matches_input {
                            kept_active.push(entry);
                            kept_edits.push(has_edits);
                        }
                    }
                    pen.active = kept_active;
                    pen_active_curve_edits = kept_edits;
                    pen.unused.retain(|u| {
                        let input_en = english.text(u.input.label());
                        let about_en = english.text(u.input.about());
                        found(&words, [&*u.label, &*input_en, &*u.description, &*about_en])
                    });
                }
                for (entry, &has_edits) in pen.active.iter_mut().zip(&pen_active_curve_edits) {
                    entry.expanded = true;
                    entry.summary = pen_input_summary(true, &entry.bindings, has_edits, localizer);
                }
                (section_matches || !pen.active.is_empty() || !pen.unused.is_empty())
                    .then(|| BrushSettingsGroup { show_well: true, ..group.clone() })
            } else {
                let well = match group.section {
                    BrushSettingsSection::Tip => tip_matches,
                    BrushSettingsSection::SecondTip => second_tip_matches,
                    BrushSettingsSection::Texture => texture_matches,
                    _ => false,
                };
                match group.matching(&words) {
                    Some(mut matched) => {
                        matched.show_well = well;
                        Some(matched)
                    }
                    None if well => Some(BrushSettingsGroup {
                        choices: Vec::new(), rows: Vec::new(), colors: Vec::new(), actions: Vec::new(), show_well: true, ..group.clone()
                    }),
                    None => None,
                }
            }
        }).collect();
        (matched, Vec::new())
    };
    let item = |label, action, enabled| crate::ContextMenuItem {
        enabled,
        ..crate::ContextMenuItem::command(localizer.text(label).to_string(), crate::UiAction::BrushSettings { action })
    };
    let menu = crate::ContextMenu { title: String::new(), sections: [
        vec![
            item(MessageId::BRUSH_MENU_DUPLICATE, BrushSettingsAction::Duplicate, true),
            item(MessageId::BRUSH_SETTINGS_SAVE_AS_NEW, BrushSettingsAction::SaveAsNew, input.has_changes),
        ],
        if input.own {
            vec![
                item(MessageId::BRUSH_MENU_RENAME, BrushSettingsAction::BeginRename, true),
                item(MessageId::BRUSH_SETTINGS_UPDATE_DEFAULT, BrushSettingsAction::UpdateDefault, input.has_changes),
                item(MessageId::BRUSH_MENU_DELETE, BrushSettingsAction::Delete, true),
            ]
        } else {
            Vec::new()
        },
        vec![
            crate::library_destinations::export_menu(
                crate::brush_pack::BrushExportTarget::Brush { id: input.preset },
                input.share_preferred, localizer,
            ),
        ],
        vec![item(MessageId::BRUSH_SETTINGS_RESET_ALL, BrushSettingsAction::ResetAll, input.has_changes)],
    ].into_iter().filter(|items: &Vec<_>| !items.is_empty()).collect() };
    let mut about_fields = Vec::new();
    if let Some(meta) = input.meta {
        for (msg, val) in [
            (MessageId::BRUSH_LIBRARY_ABOUT_MAKER, &meta.maker),
            (MessageId::BRUSH_LIBRARY_ABOUT_PACK, &meta.pack),
            (MessageId::BRUSH_LIBRARY_ABOUT_ORIGINAL_NAME, &meta.original_name),
            (MessageId::BRUSH_LIBRARY_ABOUT_SOURCE_FILE, &meta.source_file),
        ] {
            if let Some(v) = val.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                about_fields.push(crate::brush_library::AboutBrushField {
                    label: localizer.text(msg),
                    value: v.to_string(),
                });
            }
        }
    }
    let name_tooltip = localizer.text(if input.own { MessageId::BRUSH_SETTINGS_NAME_TOOLTIP } else { MessageId::BRUSH_SETTINGS_NAME_BUILT_IN });
    let empty_message = localizer.text(if session.query.is_empty() { MessageId::BRUSH_SETTINGS_CHOOSE_BRUSH_TO_EDIT } else { MessageId::BRUSH_SETTINGS_NO_MATCH });
    BrushSettingsView {
        dialog: crate::DialogIntent::canvas_panel(false),
        bounds: input.bounds,
        narrow: session.narrow,
        phone: session.phone,
        anchored: session.anchored,
        tile_scale: None,
        family: session.family,
        available: true,
        empty_message,
        close_tooltip: localizer.text(MessageId::COMMON_CLOSE),
        has_changes: input.has_changes,
        reset_label: localizer.text(MessageId::BRUSH_SETTINGS_RESET),
        preset: input.preset,
        title: input.title,
        name_tooltip,
        name_check: input.name_check,
        own: input.own,
        changes,
        changes_text,
        brush_type,
        tip_well,
        second_tip_well,
        texture_well,
        second_texture_well,
        pen,
        section,
        query: session.query.clone(),
        sections,
        shown,
        more,
        menu,
        naming: session.naming,
        pad_in_color: input.pad_in_color,
        pad_ground: input.pad_ground,
        pad_hint: pad_hint(input.bounds, input.viewport, session.phone, localizer),
        can_undo: history.can(false),
        can_redo: history.can(true),
        undo_tooltip: undo_step_tooltip(history, false, localizer),
        redo_tooltip: undo_step_tooltip(history, true, localizer),
        page: session.page,
        can_back: true,
        back_tooltip: localizer.text(MessageId::BRUSH_LIBRARY_BACK),
        set_label: input.set_label,
        about: about_fields,
        library: None,
        drawer_picker: None,
        edit_last_stroke: None,
    }
}

pub(crate) fn undo_step_tooltip(
    history: &crate::brush_library::BrushWindowHistory,
    redo: bool,
    localizer: &Localizer,
) -> String {
    if let Some(step) = history.next_label(redo) {
        step_text(if redo { MessageId::BRUSH_LIBRARY_REDO_STEP } else { MessageId::BRUSH_LIBRARY_UNDO_STEP }, step, localizer)
    } else {
        localizer
            .text(if redo { MessageId::BRUSH_SETTINGS_REDO } else { MessageId::BRUSH_SETTINGS_UNDO })
            .to_string()
    }
}

pub(crate) fn step_text(message: MessageId, step: &str, localizer: &Localizer) -> String {
    let mut args = FluentArgs::new();
    args.set("step", step);
    localizer.format(message, &args)
}

fn words_for<'a>(id: &str) -> impl Iterator<Item = &'a str> + use<'a> {
    aliases(id).iter().chain(tool_settings::own_setting(id).map_or(&[][..], aliases)).copied()
}

fn aliases(id: &str) -> &'static [&'static str] {
    match id {
        "size" => &["diameter", "minimum diameter"],
        tool_settings::SCREEN_SIZE => &["specify by size on screen", "brush size", "zoom", "screen pixels"],
        tool_settings::ANTI_ALIASING => &["antialiasing", "anti alias", "smooth edges", "pixel", "jagged", "hard edge", "binary"],
        "spacing" | "spacing_offset_px" => &["gap", "interval"],
        "shift_across" | "shift_along" => &["offset", "position"],
        tool_settings::TAPER => &["taper", "taper type"],
        "spacing_jitter" => &["jitter", "gap", "interval", "random spacing"],
        "roundness" => &["aspect", "thickness", "ratio", "flatness", "ellipse"],
        "squash_direction" => &["aspect", "vertical", "horizontal", "thickness"],
        "angle_follow" | "follow_direction" | "follow_tilt" | "follow_twist" | tool_settings::FOLLOW_START => &["rotation", "direction", "azimuth", "tilt", "twist", "barrel"],
        "watercolor_tip" => &["shape", "tip", "round", "flat", "mop", "rigger", "filbert", "watercolor"],
        "watercolor_character_scale" => &["character", "bristle", "blot", "texture", "ridge", "hair", "watercolor"],
        "watercolor_edge_softness" => &["edge", "softness", "hardness", "soft", "hard", "watercolor"],
        "watercolor_capacity" => &["capacity", "holds", "reservoir", "water", "watercolor"],
        "size_jitter" => &["jitter", "random size", "size jitter", "minimum diameter", "shape dynamics"],
        "rotation_jitter" => &["jitter", "random angle", "angle jitter", "rotation jitter"],
        "streak_count" | "streak_strength" | "streak_fineness" | "watercolor_ridge" => &["bristle", "hair", "streaks", "lines"],
        "point_softness" | "point_corner" | "point_shift" | tool_settings::POINT_SHAPE => &["softness", "point", "edge", "pencil", "tilt", "lead"],
        "flip_x" => &["mirror", "horizontal", "random flip"],
        "flip_y" => &["mirror", "vertical", "random flip"],
        "count" => &["count", "particles", "dabs", "spray", "scatter count"],
        "count_jitter" => &["jitter", "density", "particles", "random count"],
        "scatter_along" => &["scatter", "jitter", "spray", "spread", "deviation", "spatter"],
        "scatter_across" => &["scatter", "jitter", "spray", "lateral", "spread", "spatter"],
        "scatter_radial" => &["scatter", "spray", "circle", "round"],
        "scatter_bias" => &["scatter", "spray", "distribution", "center", "edge", "particle bias"],
        "timed_emission" => &["airbrush", "build up", "build-up", "buildup", "timed emission", "continuous", "spray", "rate", "flow"],
        "fade_steps" => &["fade", "fall off", "falloff", "dabs", "steps"],
        "run_out" => &["falloff", "fade out", "distance"],
        "tight_spacing" => &["gap", "interval", "older", "legacy"],
        "older_tip_filter" => &["classic", "older", "legacy", "shape", "filter"],
        "height_jitter" | "width_jitter" => &["jitter", "random", "roundness", "vertical", "horizontal"],
        "min_size" | "max_size" => &["diameter", "limit", "range"],
        "min_opacity" | "max_opacity" => &["limit", "range"],
        "motion_filter" | "motion_filter_expression" | "stabilization" => &["smoothing", "stabilizer", "streamline", "steady"],
        id if id.contains("taper") => &["taper", "point", "tip", "ends"],
        "grain_depth_min" | "grain_depth_jitter" => &["texture", "grain", "depth"],
        "grain_movement" | "grain_zoom" | "grain_with_screen" | "sharp_grain" => &["texture", "grain", "pattern", "rolling", "filter"],
        "alpha_cutoff_mode" => &["threshold", "cut", "hard edge"],
        "burnt_edge_blend" => &["burnt edges", "burn", "blend mode"],
        "light_blending" => &["luminance", "bright"],
        "recursive_mixing" => &["wet mix", "smudge"],
        "stamp_darkness_jitter" | "stroke_darkness_jitter" => &["jitter", "dark", "value", "color dynamics"],
        "falloff_distance" | "ink_depletion" => &["fall off", "falloff", "fade out", "run out", "distance"],
        "flow@random" => &["jitter", "flow jitter", "strength jitter", "random flow", "transfer"],
        "opacity@random" => &["jitter", "opacity jitter", "random opacity", "transfer"],
        "grain_depth@random" => &["jitter", "depth jitter", "texture jitter", "grain", "depth"],
        "pressure_smoothing" => &["pressure", "smoothing", "stabilizer", "streamline"],
        "wet_edge" => &["wet edges", "wet edge", "edge", "pooling"],
        "burnt_edge" => &["burnt edges", "burn", "edge"],
        "second_mode" | "second_follow" => &["second tip", "dual brush", "dual tip", "spatter"],
        id if tool_settings::is_second_tip_setting(id) => &["second tip", "dual brush", "spatter"],
        "grain_placement" => &["texture", "grain", "movement", "moving", "pattern"],
        "grain_mode" => &["texture", "grain", "blend", "depth"],
        "grain_scale" | "grain_rotation" | "grain_brightness" | "grain_contrast" | "grain_grows" | "grain_turns" | "grain_invert"
        | "grain_new_position" | "grain_keep_size" => &["texture", "grain", "pattern"],
        "secondary_color" => &["sub color", "background color", "second color", "dual color"],
        "stamp_hue_jitter" => &["jitter", "hue", "color dynamics", "color jitter", "dab"],
        "stamp_saturation_jitter" => &["jitter", "saturation", "color dynamics", "color jitter", "dab"],
        "stamp_lightness_jitter" => &["jitter", "lightness", "brightness", "value", "color jitter", "dab"],
        "stamp_secondary_jitter" => &["jitter", "sub color", "secondary", "mix", "foreground background", "dab"],
        "hue_shift" | "saturation_shift" | "lightness_shift" => &["tint", "hsl", "adjust color"],
        "second_color_mix" | "classic_second_color_mix" => &["sub color", "secondary", "foreground background", "blend"],
        "stroke_hue_jitter" => &["jitter", "hue", "color dynamics", "stroke"],
        "stroke_saturation_jitter" => &["jitter", "saturation", "color dynamics", "stroke"],
        "stroke_lightness_jitter" => &["jitter", "lightness", "brightness", "value", "stroke"],
        "stroke_secondary_jitter" => &["jitter", "sub color", "secondary", "mix", "stroke"],
        "flow" | "watercolor_flow" => &["density", "flow"],
        "grain_depth" => &["grain", "texture", "paper", "depth", "dry brush"],
        "grain_fill_gaps" => &["contact", "fill", "gaps", "texture", "load"],
        "grain_interior_streaks" => &["contact", "streaks", "ceiling", "interior", "bristles"],
        "grain_edge_softness" | "blend_contact_softness" => &["contact", "edge", "softness", "width"],
        "grain_contact_rim_relief" | "grain_contact_rim_fade" | "blend_rim" => &["contact", "edge", "dry", "rim", "relief"],
        "grain_contact_gain" | "paper_pressure" | "blend_pressure" => &["contact", "gain", "fill", "pressure"],
        "grain_contact_contrast" => &["contact", "contrast", "tooth", "height"],
        "blend_kind" | "liquify_mode" => &["type", "mode", "kind", "filter"],
        "blend_rate" => &["rate", "speed", "smudge", "strength"],
        "grain_texture_width" => &["follows stroke", "width", "span", "texture"],
        "grain_spread_with_pressure" => &["follows stroke", "spread", "pressure", "width"],
        "grain_repeat_length" => &["follows stroke", "repeat", "length", "streak length", "period"],
        "grain_paper_tooth" => &["paper", "tooth", "grain", "texture", "contact", "canvas"],
        "grain_start_at_stroke_start" => &["follows stroke", "phase", "start", "seed"],
        "grain_repeat_across" => &["follows stroke", "repeat", "wrap", "across"],
        "grain_gaps_stay_empty" => &["contact", "gaps", "empty", "black"],
        "hardness" | "straight_edge" => &["softness", "edge"],
        "opacity" | "stamp_opacity" => &["transparency"],
        "angle" => &["rotation", "direction"],
        "smoothing_strength" => &["stabilizer", "stabilization", "streamline"],
        "pull" | "watercolor_pull_scale" | "blend_lift" => &["pull", "pickup", "smudge", "mix"],
        "charge_depletion" => &["depletion", "fade", "run out", "charge"],
        "wetness_jitter" => &["jitter", "wetness jitter", "random wetness"],
        "dilution" => &["water", "thin", "wet mix"],
        "charge" => &["load", "paint load"],
        "attack" => &["pressure mix", "wet mix"],
        "blur" => &["soften", "wet blur"],
        tool_settings::PICKUP => &["clip studio", "average", "one color", "smear"],
        tool_settings::COLOR_MIXING => &["paint", "pigment", "kubelka", "munk", "spectral", "oklab", "linear", "gamma", "classic", "mix"],
        id if PictureColorTarget::for_setting(id).is_some() => &["picture", "color", "colors", "colour"],
        _ => &[],
    }
}

fn pen_input_of(id: &str) -> PenInput {
    match id {
        "fade_steps" => PenInput::Fade,
        words::SHARED_TILT_START => PenInput::Tilt,
        _ => PenInput::Pressure,
    }
}

impl<'a> BrushSettingsItem<'a> {
    pub fn pen_input(&self) -> Option<PenInput> {
        if let Self::Row(row) = self { Some(pen_input_of(row.setting.id)) } else { None }
    }
    pub fn enabled(&self) -> bool {
        match self { Self::Row(row) => row.enabled, Self::Choice(choice) => choice.enabled, Self::Color(_) => true }
    }
    fn in_use(&self) -> bool {
        match self { Self::Row(row) => row.in_use, Self::Choice(choice) => choice.in_use, Self::Color(color) => color.in_use }
    }
    fn label(&self) -> &'a str {
        match self { Self::Row(row) => &row.setting.label, Self::Choice(choice) => choice.name().unwrap_or_default(), Self::Color(color) => &color.label }
    }
}

impl BrushSettingsGroup {
    fn empty(section: BrushSettingsSection, localizer: &Localizer) -> Self {
        Self { section, icon: section.icon(), label: localizer.text(section.label()), description: localizer.text(section.about()), changed: false,
            show_well: true, choices: Vec::new(), rows: Vec::new(), colors: Vec::new(), actions: Vec::new() }
    }

    pub fn items(&self) -> Vec<BrushSettingsItem<'_>> {
        let main = self.section == BrushSettingsSection::Main;
        let rank = |id: &str, kind: u8| match id {
            _ if !main => kind,
            "size" => 0,
            tool_settings::SCREEN_SIZE => 1,
            id if tool_settings::is_working_setting(id) => 2,
            tool_settings::ANTI_ALIASING => 3,
            id if !counts(id) => 4,
            id if id == tool_settings::TAPER || tool_settings::shapes_taper(id) => 9,
            _ => 4 + kind,
        };
        let mut items: Vec<_> = self.choices.iter().map(|choice| {
            let id = choice.id().unwrap_or_default();
            let kind = if matches!(choice.option, ToolOption::Checklist { .. }) { 4 } else { u8::from(main) * 3 };
            ((tool_settings::position(id), rank(id, kind)), BrushSettingsItem::Choice(choice))
        })
            .chain(self.colors.iter().map(|color| ((tool_settings::position(color.id), 1), BrushSettingsItem::Color(color))))
            .chain(self.rows.iter().map(|row| ((tool_settings::position(row.setting.id), rank(row.setting.id, 2)), BrushSettingsItem::Row(row))))
            .collect();
        if main { items.sort_by_key(|((_, kind), _)| *kind); } else { items.sort_by_key(|(key, _)| *key); }
        items.into_iter().map(|(_, item)| item).collect()
    }

    fn part(&self, keep: impl Fn(&str, bool) -> bool) -> Self {
        Self {
            colors: self.colors.iter().filter(|color| keep(color.id, color.basic)).cloned().collect(),
            choices: self.choices.iter().filter(|choice| keep(choice.id().unwrap_or_default(), choice.basic)).cloned().collect(),
            rows: self.rows.iter().filter(|row| keep(row.setting.id, row.basic)).cloned().collect(),
            actions: Vec::new(),
            ..self.clone()
        }
    }

    pub(crate) fn page(&self, opened: &[(BrushSettingsSection, BrushSettingsFold)], second: (Option<&BrushTipWellView>, Option<&BrushTextureWellView>), localizer: &Localizer) -> (Self, Vec<BrushSettingsMore>) {
        let (second_tip, second_texture) = second;
        let in_texture = |fold| self.section == BrushSettingsSection::SecondTip && matches!(fold, BrushSettingsFold::Paint | BrushSettingsFold::Picture);
        let texture_open = opened.contains(&(self.section, BrushSettingsFold::Texture));
        let page = Self { actions: self.actions.clone(), ..self.part(|_, basic| basic) };
        let more = BrushSettingsFold::ALL.into_iter().filter(|&fold| texture_open || !in_texture(fold)).filter_map(|fold| {
            let folded = self.part(|id, basic| !basic && BrushSettingsFold::of_setting(self.section, id) == fold);
            let (works, asleep): (Vec<_>, Vec<_>) = folded.items().into_iter().partition(|item| item.enabled());
            let count = works.len() + asleep.len();
            if count == 0 { return None; }
            let open = opened.contains(&(self.section, fold));
            let numbered = |message, count: usize| -> Arc<str> {
                let mut args = FluentArgs::new();
                args.set("count", count);
                localizer.format(message, &args).into()
            };
            let set = works.iter().filter(|item| item.in_use()).count();
            let more_on = |name: String| -> Arc<str> {
                let mut args = FluentArgs::new();
                args.set("count", count);
                args.set("name", name);
                localizer.format(MessageId::BRUSH_SETTINGS_MORE_TIP, &args).into()
            };
            let label = match (fold, second_tip.filter(|_| self.section == BrushSettingsSection::SecondTip)) {
                (BrushSettingsFold::Texture, _) => localizer.text(BrushSettingsSection::Texture.label()),
                (BrushSettingsFold::Paint, _) => numbered(MessageId::BRUSH_SETTINGS_MORE_PAINT, count),
                (BrushSettingsFold::Picture, _) => numbered(MessageId::BRUSH_SETTINGS_MORE_PICTURE, count),
                (BrushSettingsFold::Blending, _) => more_on(localizer.text(BrushSettingsSection::Blending.label()).to_string()),
                (BrushSettingsFold::Taper, _) => more_on(localizer.text(MessageId::TOOL_SETTING_GROUP_TAPER).to_string()),
                (BrushSettingsFold::More, Some(tip)) => {
                    let name = tip.pictures.iter().flat_map(|pictures| &pictures.tiles).find(|tile| tile.selected).map(|tile| tile.label.to_string());
                    match (tip.shape, name) {
                        (BrushTipShape::Image, Some(name)) => more_on(name),
                        (BrushTipShape::Round, _) => numbered(MessageId::BRUSH_SETTINGS_MORE_ROUND_TIP, count),
                        _ => numbered(MessageId::BRUSH_SETTINGS_MORE_TIPS, count),
                    }
                }
                (BrushSettingsFold::More, None) if open => localizer.text(MessageId::BRUSH_SETTINGS_FEWER),
                (BrushSettingsFold::More, None) => numbered(MessageId::BRUSH_SETTINGS_MORE, count),
            };
            Some(BrushSettingsMore {
                fold,
                label,
                set: match second_texture.filter(|_| fold == BrushSettingsFold::Texture) {
                    Some(texture) => texture.pictures.name.clone(),
                    None if set > 0 && !open => numbered(MessageId::BRUSH_SETTINGS_FOLDED_SET, set),
                    None => Arc::from(""),
                },
                tooltip: works.iter().chain(&asleep).map(|item| item.label()).collect::<Vec<_>>().join(", ").into(),
                open,
                action: BrushSettingsAction::More { section: self.section, fold },
                page: folded,
            })
        }).collect();
        (page, more)
    }

    fn with_page_labels(mut self, localizer: &Localizer) -> Self {
        if self.section != BrushSettingsSection::SecondTip { return self; }
        self.rows.iter_mut().for_each(|row| row.shorten(localizer));
        self.choices.iter_mut().for_each(|choice| choice.shorten(localizer));
        self
    }

    fn matching(&self, words: &[&str]) -> Option<Self> {
        let english = Localizer::shared(crate::UiLanguage::English);
        let whole = found(words, [&*self.label, &*english.text(self.section.label())]);
        let rows = self.rows.iter().filter(|row| whole || found(words, [&*row.setting.label, &*tool_settings::named(row.setting.id, row.setting.label_id, &english)]
            .into_iter().chain(row.pen.iter().filter_map(BrushPenPart::label)).chain(words_for(row.setting.id)))).cloned().collect::<Vec<_>>();
        let choices = self.choices.iter().filter(|choice| whole || {
            let (ToolOption::Choice { id, label, items, .. } | ToolOption::Checklist { id, label, items, .. }) = &choice.option else { return false };
            let translated = tool_settings::choice(id).map_or_else(Vec::new, |choice| std::iter::once(choice.label)
                .chain((choice.options)().into_iter().map(|(_, label)| label)).map(|label| english.text(label)).collect());
            found(words, std::iter::once(&**label)
                .chain(items.iter().map(|item| &*item.label))
                .chain(translated.iter().map(|text| &**text))
                .chain(words_for(id)))
        }).cloned().collect::<Vec<_>>();
        let colors = self.colors.iter().filter(|color| whole || found(words, [&*color.label, &*english.text(MessageId::BRUSH_SETTINGS_SECONDARY_COLOR)].into_iter().chain(aliases(color.id).iter().copied()))).cloned().collect::<Vec<_>>();
        let actions = self.actions.iter().filter(|action| whole || found(words, [&*action.label, &*action.command.localized_label(&english), &*action.description])).cloned().collect::<Vec<_>>();
        (!rows.is_empty() || !choices.is_empty() || !colors.is_empty() || !actions.is_empty()).then(|| Self { choices, rows, colors, actions, ..self.clone() })
    }
}
