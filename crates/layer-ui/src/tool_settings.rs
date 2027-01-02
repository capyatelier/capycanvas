//! Brush controls are a shared schema, not a GTK form. Field access is kept
//! beside its label, constraints and visibility so native hosts never guess.
use crate::{NumericControl, SettingHome};
use crate::localization::{Localizer, MessageId, UiLanguage};
use std::{collections::{BTreeMap, HashMap}, sync::Arc};
use layer_core::{AntiAliasingStrength, BlenderKind, BrushAccumulation, BrushBlendMode, BrushSecond, GrainBlendMode, GrainPlacement, BrushCombine, BrushCurve, BrushExecution, BrushMapping, BrushSensor, BrushSnapshot, BrushTarget, BrushTaper, BrushTip, ColorMixSpace, DefaultBrushPreset, InputFilter, LiquifyMode, MAX_BRUSH_DIAMETER, SecondBrushJoin, SecondColorSource, TaperMode, TipSecondColor, WatercolorTip, WetTransparency};
use layer_engine::{can_sharpen, can_taper, supports_timed_emission, supports_tip_variation};
use layer_core::recipe::Engine;
use serde::Serialize;

pub(crate) mod profiles;
pub(crate) mod words;

/// Reusable tool settings actions. Labels, enabled/checked state and shortcuts
/// come from the same command model as menus and toolbar tiles.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(into = "ToolSettingActionView")]
pub struct ToolSettingAction {
    pub command: crate::CommandId,
    pub checkable: bool,
    pub(crate) reset_default: bool,
    pub menu: Option<Arc<crate::ContextMenu>>,
}

impl ToolSettingAction {
    pub(crate) const fn new(command: crate::CommandId, checkable: bool) -> Self {
        Self { command, checkable, reset_default: false, menu: None }
    }
    pub(crate) const fn with_default(mut self, reset_default: bool) -> Self {
        self.reset_default = reset_default;
        self
    }
}

#[derive(Serialize)]
struct ToolSettingActionView {
    command: crate::CommandId,
    checkable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    group: Option<&'static str>,
    segmented: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    row: Option<&'static str>,
    icon_only: bool,
    hides_disabled: bool,
}
impl From<ToolSettingAction> for ToolSettingActionView {
    fn from(action: ToolSettingAction) -> Self {
        Self {
            command: action.command, checkable: action.checkable,
            group: action.group().map(ToolActionGroup::id),
            segmented: action.group().is_some_and(ToolActionGroup::segmented),
            row: action.row().map(ToolActionRow::id),
            icon_only: action.row().is_some_and(ToolActionRow::icon_only),
            hides_disabled: action.row().is_some_and(ToolActionRow::hides_disabled),
        }
    }
}

macro_rules! tool_action_groups {
    ($($group:ident: $id:literal, $label:ident, $segmented:literal, [$($command:ident),+];)+) => {
        /// Mutually exclusive actions retain their bar or list presentation when compact.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum ToolActionGroup { $($group),+ }
        impl ToolActionGroup {
            pub const ALL: &'static [Self] = &[$(Self::$group),+];
            pub fn segmented(self) -> bool {
                match self { $(Self::$group => $segmented),+ }
            }
            pub fn id(self) -> &'static str {
                match self { $(Self::$group => $id),+ }
            }
            pub fn commands(self) -> &'static [crate::CommandId] {
                match self { $(Self::$group => &[$(crate::CommandId::$command),+]),+ }
            }
            pub fn message_id(self) -> MessageId { match self { $(Self::$group => MessageId::$label),+ } }
            pub fn localized_label(self, localizer: &Localizer) -> Arc<str> { localizer.text(self.message_id()) }
            pub fn label(self) -> Arc<str> { self.localized_label(&Localizer::shared(UiLanguage::English)) }
        }
        impl ToolSettingAction {
            pub fn group(&self) -> Option<ToolActionGroup> {
                match self.command {
                    $($(crate::CommandId::$command)|+ => Some(ToolActionGroup::$group),)+
                    _ => None,
                }
            }
        }
    };
}

#[derive(Clone, Debug, Serialize)]
pub struct ToolActionGroupView {
    pub id: &'static str,
    pub label: Arc<str>,
    pub segmented: bool,
    pub commands: &'static [crate::CommandId],
}
impl ToolActionGroupView {
    pub fn catalog(localizer: &Localizer) -> Vec<Self> {
        ToolActionGroup::ALL.iter().map(|group| Self {
            id: group.id(), label: group.localized_label(localizer),
            segmented: group.segmented(), commands: group.commands(),
        }).collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolActionRow { Flip, Rotate, Completion, Brush }
impl ToolActionRow {
    pub const ALL: &'static [Self] = &[Self::Flip, Self::Rotate, Self::Completion, Self::Brush];
    pub fn id(self) -> &'static str {
        match self { Self::Flip => "transform-flip", Self::Rotate => "transform-rotate", Self::Completion => "completion", Self::Brush => "brush" }
    }
    pub fn commands(self) -> &'static [crate::CommandId] {
        use crate::CommandId::*;
        match self {
            Self::Flip => &[TransformFlipHorizontal, TransformFlipVertical],
            Self::Rotate => &[TransformRotateLeft, TransformRotateRight],
            Self::Completion => &[ApplyTransform, CancelTransform, CompleteSelection, CancelSelection],
            Self::Brush => &[ResetBrush, EditBrush],
        }
    }
    pub fn icon_only(self) -> bool { !matches!(self, Self::Completion | Self::Brush) }
    pub fn hides_disabled(self) -> bool { self == Self::Brush }
}
impl ToolSettingAction {
    pub fn row(&self) -> Option<ToolActionRow> {
        ToolActionRow::ALL.iter().copied().find(|row| row.commands().contains(&self.command))
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct ToolActionRowView {
    pub id: &'static str,
    pub commands: &'static [crate::CommandId],
    pub icon_only: bool,
    pub hides_disabled: bool,
}
impl ToolActionRowView {
    pub fn catalog() -> Vec<Self> {
        ToolActionRow::ALL.iter().map(|row| Self { id: row.id(), commands: row.commands(), icon_only: row.icon_only(), hides_disabled: row.hides_disabled() }).collect()
    }
}

tool_action_groups! {
    SelectionMode: "selection-mode", TOOL_ACTION_GROUP_SELECTION_MODE, true,
        [SelectionNew, SelectionAdd, SelectionSubtract, SelectionIntersect];
    FillScope: "fill-scope", COMMAND_FILL, false,
        [FillConnected, FillEverywhere];
    SelectionSource: "selection-source", TOOL_ACTION_GROUP_SELECTION_SOURCE, false,
        [SelectionReference, SelectionVisible, SelectionEditing];
    TransformMode: "transform-mode", TOOL_ACTION_GROUP_TRANSFORM_MODE, true,
        [TransformFree, TransformDistort, TransformWarp];
    TransformInterpolation: "transform-interpolation", TOOL_ACTION_GROUP_TRANSFORM_INTERPOLATION, false,
        [TransformNearest, TransformBilinear, TransformBicubic, TransformLanczos];
    TransformWarpGrid: "transform-warp-grid", TOOL_ACTION_GROUP_TRANSFORM_WARP_GRID, false,
        [WarpGridThree, WarpGridFour, WarpGridFive];
    TransformWarpSplit: "transform-warp-split", TOOL_ACTION_GROUP_TRANSFORM_WARP_SPLIT, false,
        [WarpSplitVertical, WarpSplitHorizontal, WarpSplitCross];
    CropRatio: "crop-ratio", TOOL_ACTION_GROUP_CROP_RATIO, false,
        [CropRatioFree, CropRatioOriginal, CropRatioSquare, CropRatioFourFive, CropRatioTwoThree, CropRatioFiveSeven, CropRatioSixteenNine];
    CropOverlay: "crop-overlay", TOOL_ACTION_GROUP_CROP_OVERLAY, false,
        [CropOverlayThirds, CropOverlayGrid, CropOverlayDiagonal, CropOverlayGolden];
    EdgeStroke: "edge-stroke", TOOL_ACTION_GROUP_EDGE_STROKE, true,
        [EdgeRefine, EdgeKeep, EdgeRemove];
    EdgeView: "edge-view", TOOLBAR_VIEW, false,
        [EdgeViewOriginal, EdgeViewOverlay, EdgeViewBelow, EdgeViewBlack, EdgeViewWhite, EdgeViewMask];
    ColorMixing: "color-mixing", TOOL_ACTION_GROUP_COLOR_MIXING, true,
        [ColorMixPaint, ColorMixOklab, ColorMixLinear, ColorMixClassic];
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ToolSetting {
    pub preview: bool,
    pub id: &'static str,
    pub label: Arc<str>,
    #[serde(skip)]
    pub(crate) label_id: MessageId,
    pub group_id: &'static str,
    pub group: Arc<str>,
    pub numeric: NumericControl,
    pub value: f32,
    #[serde(flatten)]
    pub details: ToolSettingDetails,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ToolSettingDetails {
    #[serde(skip)]
    pub(crate) home: Option<SettingHome>,
    #[serde(skip_serializing_if = "str::is_empty")]
    pub description: Arc<str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<crate::PenInput>,
    #[serde(skip_serializing_if = "str::is_empty")]
    pub pen_tooltip: Arc<str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dynamics: Vec<crate::BrushSettingDynamic>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub changed: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub disabled: bool,
    #[serde(skip_serializing_if = "str::is_empty")]
    pub default_tooltip: Arc<str>,
}

impl ToolSetting {
    pub(crate) fn ungrouped(mut self) -> Self {
        self.group_id = "";
        self.group = "".into();
        self
    }
    pub fn preview_scale(&self, zoom: f32, surface_scale: f32) -> f32 { self.preview_scale_at(self.value, zoom, surface_scale) }
    pub fn preview_scale_at(&self, value: f32, zoom: f32, surface_scale: f32) -> f32 {
        match self.id {
            "selection_snap_distance" => 2.,
            _ if self.numeric.on_screen => ((layer_core::MAX_CHOSEN_BRUSH_DIAMETER / value.max(f32::EPSILON)).max(1.) * zoom).min(1.) / surface_scale,
            _ => zoom / surface_scale,
        }
    }
    pub fn tooltip_localized(&self, localizer: &Localizer) -> Arc<str> {
        match self.id {
            "tonal_lower" => localizer.text(MessageId::TOOL_SETTING_TONAL_LOWER_TOOLTIP),
            "tonal_upper" => localizer.text(MessageId::TOOL_SETTING_TONAL_UPPER_TOOLTIP),
            _ if is_second_tip_setting(self.id) => named(self.id, self.label_id, localizer),
            _ => self.label.clone(),
        }
    }
    pub fn tooltip(&self) -> Arc<str> { self.tooltip_localized(&Localizer::shared(UiLanguage::English)) }
}

#[derive(Clone, Copy)]
enum Access {
    Field(fn(&mut BrushSnapshot) -> Option<&mut f32>),
    Custom {
        get: fn(&BrushSnapshot) -> Option<f32>,
        set: fn(&mut BrushSnapshot, f32) -> bool,
    },
    SecondTip(&'static Definition),
    Fixed(BrushTarget),
    TipImage(usize),
    Word(&'static layer_core::recipe::table::Setting),
}

#[derive(Clone, Copy)]
struct Definition {
    id: &'static str,
    label: MessageId,
    home: SettingHome,
    heading: Option<MessageId>,
    numeric: fn() -> NumericControl,
    access: Access,
    editor_only: bool,
    neutral: Option<f32>,
}

#[derive(Default)]
struct Probe {
    brush: Option<BrushSnapshot>,
    second: Option<Box<Probe>>,
}

impl Definition {
    const fn field(
        id: &'static str,
        label: MessageId,
        home: SettingHome,
        numeric: fn() -> NumericControl,
        field: fn(&mut BrushSnapshot) -> Option<&mut f32>,
    ) -> Self {
        Self { id, label, home, heading: Some(home.heading()), numeric, access: Access::Field(field), editor_only: false, neutral: None }
    }

    const fn editor(mut self) -> Self {
        self.editor_only = true;
        self
    }

    const fn neutral(mut self, value: f32) -> Self {
        self.neutral = Some(value);
        self
    }

    const fn headed(mut self, heading: Option<MessageId>) -> Self {
        self.heading = heading;
        self
    }

    const fn custom(
        id: &'static str,
        label: MessageId,
        home: SettingHome,
        numeric: fn() -> NumericControl,
        get: fn(&BrushSnapshot) -> Option<f32>,
        set: fn(&mut BrushSnapshot, f32) -> bool,
    ) -> Self {
        Self { id, label, home, heading: Some(home.heading()), numeric, access: Access::Custom { get, set }, editor_only: false, neutral: None }
    }

    fn get(&self, brush: &BrushSnapshot) -> Option<f32> { self.read(brush, &mut Probe::default()) }

    fn read(&self, brush: &BrushSnapshot, probe: &mut Probe) -> Option<f32> {
        if shapes_taper(self.id) && !has_taper(brush) {
            return None;
        }
        match self.access {
            Access::Field(field) => field(probe.brush.get_or_insert_with(|| brush.clone())).copied(),
            Access::Custom { get, .. } => get(brush),
            Access::SecondTip(own) => of_second_tip(brush, |second| own.read(second, probe.second.get_or_insert_default()))?,
            Access::TipImage(index) => brush.is_stamp().then(|| brush.tip_images.get(index).map_or(1.0, |image| image.weight)),
            Access::Fixed(target) => fixed_rule(brush, target).map(|rule| rule.output_bias).or(can_start_fixed(target).then_some(unchanged(target))),
            Access::Word(word) => brush.is_stamp().then(|| words::read(probe.brush.get_or_insert_with(|| brush.clone()), word)),
        }
    }

    fn set(&self, brush: &mut BrushSnapshot, value: f32) -> bool {
        if shapes_taper(self.id) && !has_taper(brush) {
            return false;
        }
        match self.access {
            Access::Field(field) => {
                if let Some(slot) = field(brush) {
                    *slot = value;
                    true
                } else {
                    false
                }
            }
            Access::Custom { set, .. } => set(brush, value),
            Access::SecondTip(own) => second_brush(brush).is_some_and(|second| own.set(&mut second.brush, value)),
            Access::Fixed(target) => set_fixed(brush, target, value),
            Access::TipImage(index) => {
                let mut images = tip_images(brush);
                let Some(image) = images.get_mut(index) else { return false };
                image.weight = value;
                set_tip_images(brush, images);
                true
            }
            Access::Word(word) => {
                if brush.is_stamp() { words::write(brush, word, value); }
                brush.is_stamp()
            }
        }
    }

    fn applicable(&self, brush: &BrushSnapshot) -> bool {
        if let Access::SecondTip(own) = self.access { return of_second_tip(brush, |second| own.applicable(second)) == Some(true); }
        if let Access::TipImage(index) = self.access {
            let images = brush.tip.assets().len();
            return brush.is_stamp() && !layer_core::recipe::is_procreate(brush) && brush.tip.order() == layer_core::BrushTipOrder::Random && images > 1 && index < images;
        }
        if matches!(self.access, Access::Word(_)) { return brush.is_stamp() && (self.home != SettingHome::Texture || brush.grain.is_some()); }
        let taper = |shown: fn(TaperMode) -> bool| can_taper(brush) && shown(brush.taper.mode);
        match self.id {
            "taper_start_widths" | "taper_end_widths" => taper(|mode| mode == TaperMode::Fixed),
            "taper_start_share" | "taper_end_share" => taper(|mode| mode == TaperMode::Proportional),
            "taper_pointiness" => taper(|mode| matches!(mode, TaperMode::Fixed | TaperMode::Proportional)),
            "watercolor_strength" => brush.wet_mix.dilution < 1.,
            "spacing" => brush.contact.is_none() || brush.execution == BrushExecution::Watercolor,
            "spacing_jitter" | "count" | "count_jitter" | "scatter_along" | "scatter_across"
            | "scatter_bias" | "flip_x" | "flip_y" => brush.is_stamp(),
            "timed_emission" => supports_timed_emission(brush),
            "flow@random" | "opacity@random" => brush.execution != BrushExecution::Watercolor,
            "wet_edge" | "burnt_edge" => imported_stamp(brush),
            "size_jitter" | "rotation_jitter" => supports_tip_variation(brush),
            "grain_depth" => grips_paper(brush),
            "follow_tilt" => brush.contact.is_none_or(|contact| contact.dry.is_none()),
            "paint" | "dilution" => brush.execution != BrushExecution::Smudge,
            "pull" => brush.execution != BrushExecution::Smudge || !matches!(brush.blender.kind,
                BlenderKind::Blur | BlenderKind::Sharpen | BlenderKind::Crystal | BlenderKind::Comb | BlenderKind::Dither),
            id if retired(id) => false,
            _ => true,
        }
    }

    fn panel_hidden(&self, brush: &BrushSnapshot) -> bool { is_wash(brush) && WATERCOLOR_HIDDEN.contains(&self.id) }

    fn numeric(&self, brush: &BrushSnapshot) -> NumericControl {
        if let Access::SecondTip(own) = self.access && let Some(numeric) = of_second_tip(brush, |second| own.numeric(second)) { return numeric; }
        if let Access::Word(word) = self.access { return words::numeric(word, brush); }
        let mut numeric = (self.numeric)();
        if let Some(entry) = dynamic(self.id) {
            return dynamic_numeric(brush, &entry);
        }
        if self.id == "grain_depth" && brush.maximum_grain_depth() > 1. {
            numeric = texture_strength_control();
        }
        let hatched = || brush.grain.as_ref().and_then(|grain| grain.texture.as_ref()).is_some_and(|texture| *texture.0 == *layer_core::tip_masks::FINE_DRAG_STROKE_TEXTURE);
        if self.id == "grain_scale" && hatched() { numeric.soft_min = FINEST_HATCHING; }
        if self.id == THINNEST_LINE {
            let widest = f64::from(thinnest_possible(brush));
            let narrowest = widest * f64::from(size_curve_start(brush));
            let middle = narrowest + 0.2 * (widest - narrowest);
            numeric = NumericControl { min: narrowest, soft_min: narrowest, max: widest, soft_max: widest, mapping: crate::NumericMapping::LogMiddle { middle }, ..numeric };
        }
        if matches!(self.id, "follow_tilt" | "follow_twist") && brush.shape.angle_law == layer_core::AngleLaw::Simultaneous {
            (numeric.resolution, numeric.slider_snap) = (1.0, crate::NumericSliderSnap::Resolution);
        }
        if self.id == "spread" && brush.execution == BrushExecution::Smudge && matches!(brush.blender.kind, BlenderKind::Dither | BlenderKind::Scatter) {
            numeric.mapping = crate::NumericMapping::LogMiddle { middle: 0.09 };
        }
        numeric
    }
}

const WATERCOLOR_HIDDEN: [&str; 5] = ["flow", "dilution", "paint", "hardness", "watercolor_character"];

pub(crate) fn chisel(brush: &BrushSnapshot) -> bool {
    matches!(brush.shape.watercolor_tip, WatercolorTip::Flat | WatercolorTip::Filbert)
}

pub(super) fn texture_strength_control() -> NumericControl {
    NumericControl { max: 2., soft_max: 2., ..NumericControl::percent() }
}

const FINEST_HATCHING: f64 = 0.12;
pub(crate) const THINNEST_LINE: &str = "thinnest_line";
pub(crate) const SIZE_BY_PRESSURE: &str = "size@pressure";
const LEAST_SIZE_RESPONSE: f32 = 0.001;
const FLAT_SIZE_CURVE: f32 = 0.99;

fn thinnest_possible(brush: &BrushSnapshot) -> f32 {
    if brush.execution == BrushExecution::Watercolor { brush.shape.watercolor_tip.light_touch_share() } else { 1.0 }
}

fn size_curve_start(brush: &BrushSnapshot) -> f32 {
    dynamic(SIZE_BY_PRESSURE).and_then(|entry| rule_of(brush, &entry)).map_or(0.0, |rule| rule.curve.sample(0.0).max(0.0))
}

fn thinnest_line(brush: &BrushSnapshot) -> Option<f32> {
    let start = size_curve_start(brush);
    if matches!(brush.execution, BrushExecution::Smudge | BrushExecution::Liquify) || start > FLAT_SIZE_CURVE { return None; }
    let response = dynamic_amount(brush, &dynamic(SIZE_BY_PRESSURE)?)?.max(0.0);
    let thinnest = thinnest_possible(brush) * (1.0 - response * (1.0 - start));
    Some(((thinnest * 1e6).round() / 1e6).min(thinnest_possible(brush)))
}

fn size_response(brush: &BrushSnapshot, thinnest: f32) -> f32 {
    let response = (1.0 - thinnest / thinnest_possible(brush)) / (1.0 - size_curve_start(brush));
    response.clamp(if can_taper(brush) { LEAST_SIZE_RESPONSE } else { 0.0 }, 1.0)
}

fn set_thinnest_line(brush: &mut BrushSnapshot, value: f32) -> bool {
    if thinnest_line(brush) == Some(value) { return true; }
    let response = size_response(brush, value);
    dynamic(SIZE_BY_PRESSURE).is_some_and(|entry| set_dynamic(brush, &entry, response))
}

pub(crate) const POINT_SHAPE: &str = "point_shape";
pub(crate) const POINT_TILTS: [MessageId; 3] = [MessageId::BRUSH_SETTINGS_PEN_UPRIGHT, MessageId::BRUSH_SETTINGS_POINT_WRITING, MessageId::BRUSH_SETTINGS_POINT_ON_ITS_SIDE];

const POINT_PARTS: [(MessageId, MessageId); 5] = [
    (MessageId::TOOL_SETTING_POINT_LENGTH, MessageId::TOOL_SETTING_ABOUT_POINT_LENGTH),
    (MessageId::TOOL_SETTING_POINT_WIDTH, MessageId::TOOL_SETTING_ABOUT_POINT_WIDTH),
    (MessageId::TOOL_SETTING_LIGHTEN_MARK, MessageId::TOOL_SETTING_ABOUT_LIGHTEN_MARK),
    (MessageId::TOOL_SETTING_LIGHTEN_EDGE, MessageId::TOOL_SETTING_ABOUT_LIGHTEN_EDGE),
    (MessageId::TOOL_SETTING_OUTER_EDGE_FADE, MessageId::TOOL_SETTING_ABOUT_OUTER_EDGE_FADE),
];

macro_rules! point_definitions {
    ($($pose:literal $tilt:literal),+) => { [$(
        point_definition::<0>(concat!("point_", $tilt, "_length"), |b| dry_media(b).map(|dry| &mut dry.poses[$pose].radii[0])),
        point_definition::<1>(concat!("point_", $tilt, "_width"), |b| dry_media(b).map(|dry| &mut dry.poses[$pose].radii[1])),
        point_definition::<2>(concat!("point_", $tilt, "_lighten_mark"), |b| dry_media(b).map(|dry| &mut dry.poses[$pose].relief[0])),
        point_definition::<3>(concat!("point_", $tilt, "_lighten_edge"), |b| dry_media(b).map(|dry| &mut dry.poses[$pose].relief[1])),
        point_definition::<4>(concat!("point_", $tilt, "_edge_fade"), |b| dry_media(b).map(|dry| &mut dry.poses[$pose].relief[2]))
    ),+] };
}

static POINT_DEFINITIONS: [Definition; 15] = point_definitions![0 "upright", 1 "writing", 2 "side"];

const fn point_definition<const PART: usize>(id: &'static str, field: fn(&mut BrushSnapshot) -> Option<&mut f32>) -> Definition {
    Definition::field(id, POINT_PARTS[PART].0, SettingHome::Material, point_range::<PART>, field).editor()
}

fn point_range<const PART: usize>() -> NumericControl {
    let [min, max] = layer_core::recipe::table::POINT_ENDS[PART];
    let (soft_max, mapping) = if min > 0.0 { (max, crate::NumericMapping::Log) } else { (1.0, crate::NumericMapping::Linear) };
    NumericControl { min, max, soft_min: min, soft_max, mapping, ..NumericControl::percent() }
}

static POINT_OPENER: Definition = Definition::custom(POINT_SHAPE, MessageId::BRUSH_SETTINGS_POINT_SHAPE, SettingHome::Material, NumericControl::percent, |b| point_corner(b).map(|_| 0.0), |_, _| false).editor();

pub(crate) fn only_opens(id: &str) -> bool { id == POINT_SHAPE }

pub(crate) fn point_place(id: &str) -> Option<usize> { POINT_DEFINITIONS.iter().position(|own| own.id == id) }

pub(crate) fn point_differs(brush: &BrushSnapshot, other: &BrushSnapshot) -> bool {
    POINT_DEFINITIONS.iter().any(|own| own.get(brush) != own.get(other))
}

fn dry_media(brush: &mut BrushSnapshot) -> Option<&mut layer_core::BrushDryMedia> { brush.contact.as_mut()?.dry.as_mut() }

fn point_corner(brush: &BrushSnapshot) -> Option<f32> { brush.contact.and_then(|contact| contact.dry).map(|dry| dry.corner) }

fn set_point_corner(brush: &mut BrushSnapshot, value: f32) -> bool {
    dry_media(brush).map(|dry| { dry.corner = value; if value > 0.0 { dry.relief_offset = 0.0; } }).is_some()
}

fn point_shift(brush: &BrushSnapshot) -> Option<f32> { brush.contact.and_then(|contact| contact.dry).map(|dry| dry.relief_offset) }

fn set_point_shift(brush: &mut BrushSnapshot, value: f32) -> bool {
    dry_media(brush).map(|dry| if dry.corner <= 0.0 { dry.relief_offset = value; }).is_some()
}

fn is_wash(brush: &BrushSnapshot) -> bool { brush.execution == BrushExecution::Watercolor }

fn draws_ink(brush: &BrushSnapshot) -> bool { crate::BrushType::of(brush) == Some(crate::BrushType::Ink) }

fn retouches(brush: &BrushSnapshot) -> bool { matches!(brush.execution, BrushExecution::Clone | BrushExecution::Heal | BrushExecution::SpotHeal) }

fn liquifies(brush: &BrushSnapshot) -> bool { brush.execution == BrushExecution::Liquify }

fn set_blender_kind(brush: &mut BrushSnapshot, value: u8) -> bool {
    let Some(kind) = BlenderKind::ALL.into_iter().find(|kind| *kind as u8 == value) else { return false };
    if kind != brush.blender.kind && !kind.touches_paper() {
        let own = layer_core::default_brush(profiles::blender(kind)).blender;
        (brush.blender.character, brush.blender.scale, brush.blender.cell_size) = (own.character, own.scale, own.cell_size);
    }
    brush.blender.kind = kind;
    true
}

pub(crate) const KINDS: [&str; 2] = ["blend_kind", "liquify_mode"];

pub(crate) fn chooses_kind(option: &crate::ToolOption) -> bool { matches!(option, crate::ToolOption::Choice { id, .. } if KINDS.contains(id)) }

fn set_liquify_mode(brush: &mut BrushSnapshot, value: u8) -> bool {
    let Some((mode, preset)) = profiles::LIQUIFIERS.into_iter().find(|(mode, _)| *mode as u8 == value) else { return false };
    if mode == LiquifyMode::Crystals && brush.deform.distortion == 0.0 { brush.deform.distortion = layer_core::default_brush(preset).deform.distortion; }
    brush.deform.mode = mode;
    true
}

fn rubbed_paper(brush: &mut BrushSnapshot) -> Option<&mut layer_core::BrushBlender> {
    (blender(brush, BlenderKind::touches_paper) && brush.grain.is_some()).then_some(&mut brush.blender)
}

fn ink(brush: &mut BrushSnapshot) -> Option<&mut layer_core::BrushContact> { if draws_ink(brush) { brush.contact.as_mut() } else { None } }

fn wet_contact(brush: &mut BrushSnapshot) -> Option<&mut layer_core::BrushContact> { if is_wash(brush) || draws_ink(brush) { brush.contact.as_mut() } else { None } }

fn has_relative_blots(brush: &BrushSnapshot) -> bool { brush.contact.is_some_and(|contact| contact.edge_relative > 0.0) }

fn blender_cell_size() -> NumericControl {
    let max = f64::from(layer_core::BLENDER_CELL_SIZE_LIMIT);
    NumericControl {
        kind: crate::NumericKind::Slider,
        mapping: crate::NumericMapping::LogMiddle { middle: 5. },
        ..NumericControl::whole_pixels(1., max)
    }
}

const RULE_PLACES: usize = 4;

#[derive(Clone, Copy)]
pub(crate) struct Dynamic {
    pub id: &'static str,
    pub setting: &'static str,
    pub target: BrushTarget,
    pub sensor: BrushSensor,
    pub place: usize,
    pub tip: crate::TipTarget,
}

type DynamicRow = (&'static str, BrushTarget, &'static [(BrushSensor, [&'static str; RULE_PLACES])]);

macro_rules! dynamics_table {
    ($(($setting:literal, $target:ident)),+ $(,)?) => {
        [&[$(dynamics_table!(@inputs "" $setting $target)),+], &[$(dynamics_table!(@inputs "second_" $setting $target)),+]]
    };
    (@inputs $tip:literal $setting:literal $target:ident) => {
        dynamics_table!(@row $tip $setting $target, "@pressure" Pressure, "@tilt" TiltMagnitude, "@twist" Twist, "@speed" Speed,
            "@direction" Direction, "@random" Random, "@fade" FadeSteps, "@stroke_random" StrokeRandom, "@distance" StrokeDiameters)
    };
    (@row $tip:literal $setting:literal $target:ident, $($key:literal $sensor:ident),+) => {
        (concat!($tip, $setting), BrushTarget::$target, &[$((BrushSensor::$sensor,
            [concat!($tip, $setting, $key), concat!($tip, $setting, $key, "#2"), concat!($tip, $setting, $key, "#3"), concat!($tip, $setting, $key, "#4")])),+])
    };
}

macro_rules! pen_targets {
    ($table:ident) => {
        $table![
            ("size", Diameter),
            ("flow", Flow),
            ("opacity", Opacity),
            ("hardness", Hardness),
            ("roundness", Aspect),
            ("angle", Rotation),
            ("spacing", Spacing),
            ("count", Count),
            ("scatter_along", ScatterAlong),
            ("scatter_across", ScatterAcross),
            ("shift_along", ShiftAlong),
            ("shift_across", ShiftAcross),
            ("stamp_hue_jitter", Hue),
            ("stamp_saturation_jitter", Saturation),
            ("stamp_lightness_jitter", Lightness),
            ("stamp_secondary_jitter", SecondaryColor),
            ("grain_depth", GrainDepth),
            ("grain_fill_gaps", GrainFillGaps),
            ("grain_interior_streaks", GrainInteriorStreaks),
            ("grain_edge_softness", GrainEdgeSoftness),
            ("grain_texture_width", GrainTextureWidth),
            ("pull", Pull),
            ("charge", Deposit),
            ("dilution", Dilution),
            ("strength", DeformStrength),
        ]
    };
}

const DYNAMICS: [&[DynamicRow]; 2] = pen_targets!(dynamics_table);

pub(crate) struct FixedChange {
    pub setting: &'static str,
    target: BrushTarget,
    parts: [&'static str; 2],
    leaning: ChoiceSetting,
}

macro_rules! fixed_changes {
    ($(($setting:literal, $target:ident)),+ $(,)?) => {
        &[$(FixedChange {
            setting: $setting, target: BrushTarget::$target, parts: [concat!($setting, "@fixed"), concat!($setting, "@leaning")],
            leaning: ChoiceSetting {
                id: concat!($setting, "@leaning"), label: MessageId::BRUSH_SETTINGS_PEN_ONLY_WHEN_LEANING, home: SettingHome::Pen, toggle: true, options: Vec::new,
                applicable: |b| can_lean(b, BrushTarget::$target),
                get: |b| u8::from(fixed_rule(b, BrushTarget::$target).is_some_and(|rule| can_change(rule) && !rule.when().is_empty())),
                set: |b, v| set_leaning(b, BrushTarget::$target, v == 1),
            },
        }),+]
    };
}

const FIXED_CHANGES: &[FixedChange] = pen_targets!(fixed_changes);

static FIXED_DEFINITIONS: std::sync::LazyLock<Vec<Definition>> = std::sync::LazyLock::new(|| FIXED_CHANGES.iter().map(|&FixedChange { setting, target, parts: [id, _], .. }| {
    let home = OWN_DEFINITIONS.iter().find(|own| own.id == setting).map_or(SettingHome::Pen, |own| own.home);
    let numeric = if target == BrushTarget::Rotation { turn } else { four_times };
    Definition { id, label: MessageId::BRUSH_SETTINGS_PEN_FIXED_CHANGE, home, heading: None, numeric, access: Access::Fixed(target), editor_only: true, neutral: Some(unchanged(target)) }
}).collect());

pub(crate) fn fixed_change(id: &str) -> Option<&'static FixedChange> {
    let setting = id.strip_suffix("@fixed").or_else(|| id.strip_suffix("@leaning"))?;
    FIXED_CHANGES.iter().find(|change| change.setting == setting)
}

fn unchanged(target: BrushTarget) -> f32 { if target == BrushTarget::Rotation { 0. } else { 1. } }

fn can_start_fixed(target: BrushTarget) -> bool { matches!(target, BrushTarget::Rotation | BrushTarget::Flow) }

fn is_fixed(rule: &BrushMapping) -> bool { rule.scale().is_none() && !rule.is_starting_value() && (is_held(rule) || rule.is_constant()) }

fn fixed_rule(brush: &BrushSnapshot, target: BrushTarget) -> Option<&BrushMapping> { brush.mappings.iter().find(|rule| rule.target == target && is_fixed(rule)) }

fn how_fixed(target: BrushTarget) -> BrushCombine { if target == BrushTarget::Rotation { BrushCombine::Add } else { BrushCombine::Multiply } }

fn can_change(rule: &BrushMapping) -> bool {
    rule.combine == how_fixed(rule.target) && rule.when().iter().all(|when| *when == layer_core::BrushCondition::LEANING)
}

fn can_lean(brush: &BrushSnapshot, target: BrushTarget) -> bool {
    fixed_rule(brush, target).map_or(target == BrushTarget::Rotation, |rule| can_change(rule) && (target == BrushTarget::Rotation || rule.rule.is_some()))
}

fn change_fixed(brush: &mut BrushSnapshot, target: BrushTarget, plain: bool, change: impl FnOnce(&mut BrushMapping)) -> bool {
    let mut rules = brush.mappings.to_vec();
    if fixed_rule(brush, target).is_none() {
        if plain || !can_start_fixed(target) { return can_start_fixed(target); }
        rules.push(BrushMapping::constant(target, how_fixed(target), unchanged(target)));
    }
    if let Some(rule) = rules.iter_mut().find(|rule| rule.target == target && is_fixed(rule)).filter(|rule| can_change(rule)) { change(rule); }
    brush.mappings = rules.into();
    true
}

fn set_fixed(brush: &mut BrushSnapshot, target: BrushTarget, value: f32) -> bool {
    change_fixed(brush, target, value == unchanged(target), |rule| rule.output_bias = value)
}

fn set_leaning(brush: &mut BrushSnapshot, target: BrushTarget, on: bool) -> bool {
    let when = if on { vec![layer_core::BrushCondition::LEANING] } else { Vec::new() };
    change_fixed(brush, target, !on, |rule| rule.rule = Some(layer_core::BrushRule { key: 0, curve: None, when, scale: None }.into()))
}

pub(crate) fn default_value(id: &str, brush: &BrushSnapshot, defaults: &BrushSnapshot) -> Option<f32> {
    let held = |brush| fixed_change(id).filter(|change| fixed_rule(brush, change.target).is_some_and(|rule| !can_change(rule)));
    held(defaults).filter(|_| held(brush).is_none()).map_or_else(|| value(defaults, stored(id, brush)), |change| Some(if id == change.leaning.id { 0. } else { unchanged(change.target) }))
}

fn offers_fixed(brush: &BrushSnapshot, target: BrushTarget) -> bool {
    !layer_core::recipe::is_procreate(brush) && (target == BrushTarget::Rotation || fixed_rule(brush, target).is_some()
        || target == BrushTarget::Flow && brush.is_stamp() && brush.grain.as_ref().is_some_and(|grain| grain.is_contact()))
}

fn dynamics_on(tip: crate::TipTarget) -> &'static [DynamicRow] {
    static SECOND: std::sync::LazyLock<Vec<DynamicRow>> =
        std::sync::LazyLock::new(|| DYNAMICS[1].iter().filter(|row| own_setting(row.0).is_some()).copied().collect());
    match tip { crate::TipTarget::Primary => DYNAMICS[0], crate::TipTarget::Second => &SECOND }
}

fn dynamic_rows() -> impl Iterator<Item = (crate::TipTarget, &'static DynamicRow)> {
    [crate::TipTarget::Primary, crate::TipTarget::Second].into_iter().flat_map(|tip| dynamics_on(tip).iter().map(move |row| (tip, row)))
}

pub(crate) fn dynamics() -> impl Iterator<Item = Dynamic> {
    dynamic_rows().flat_map(row_dynamics)
}

fn row_dynamics((tip, &(setting, target, inputs)): (crate::TipTarget, &'static DynamicRow)) -> impl Iterator<Item = Dynamic> {
    inputs.iter().flat_map(move |&(sensor, ids)| ids.into_iter().enumerate().map(move |(place, id)| Dynamic { id, setting, target, sensor, place, tip }))
}

pub(crate) fn rules(brush: &BrushSnapshot, tip: crate::TipTarget) -> &[BrushMapping] {
    match tip {
        crate::TipTarget::Primary => &brush.mappings,
        crate::TipTarget::Second => brush.second_brush.as_ref().map_or(&[], |second| &second.brush.mappings),
    }
}

pub(crate) fn recurve(brush: &mut BrushSnapshot, curve: impl Fn(crate::TipTarget, &[BrushMapping], usize) -> Option<BrushCurve>) {
    for tip in [crate::TipTarget::Primary, crate::TipTarget::Second] {
        let mut mappings = rules(brush, tip).to_vec();
        let curves: Vec<_> = (0..mappings.len()).filter_map(|index| Some((index, curve(tip, &mappings, index)?))).collect();
        if curves.is_empty() { continue; }
        for (index, curve) in curves { mappings[index].curve = curve; }
        if let Some(part) = part_mut(brush, tip) { part.mappings = mappings.into(); }
    }
}

pub(crate) fn dynamic(id: &str) -> Option<Dynamic> {
    dynamics_of(id.split_once('@')?.0).find(|entry| entry.id == id)
}

pub(crate) fn dynamics_of(setting: &str) -> impl Iterator<Item = Dynamic> {
    dynamic_rows().find(|(_, row)| row.0 == setting).into_iter().flat_map(row_dynamics)
}

pub(crate) fn dynamics_by(setting: &str, input: crate::PenInput) -> impl Iterator<Item = Dynamic> {
    let sensor = input.sensor();
    dynamics_of(setting).filter(move |entry| entry.sensor == sensor)
}

pub(crate) fn response(brush: &BrushSnapshot, setting: &str, input: crate::PenInput) -> Option<&'static str> {
    if let Some(amount) = words::amount_by(brush, setting, input) { return Some(amount); }
    let sensor = input.sensor();
    dynamic(setting).filter(|entry| entry.sensor == sensor).or_else(|| dynamics_by(setting, input).next().filter(|entry| words::answers(brush, entry))).map(|entry| entry.id)
}

pub(crate) fn dynamic_for(tip: crate::TipTarget, target: BrushTarget, sensor: BrushSensor, place: usize) -> Option<&'static str> {
    let (_, _, inputs) = dynamics_on(tip).iter().find(|row| row.1 == target)?;
    inputs.iter().find(|input| input.0 == sensor)?.1.get(place).copied()
}

pub(crate) fn dynamic_of_rule(tip: crate::TipTarget, rules: &[BrushMapping], index: usize) -> Option<&'static str> {
    let rule = rules.get(index).filter(|rule| !rule.is_constant())?;
    dynamic_for(tip, rule.target, rule.sensor, rules[..index].iter().filter(|other| is_dynamic(other, rule.target, rule.sensor)).count())
}

pub(crate) fn first_place(id: &'static str) -> &'static str {
    id.split_once('#').map_or(id, |(first, _)| first)
}

pub(crate) fn later_places(brush: &BrushSnapshot, first: &'static str) -> impl Iterator<Item = &'static str> {
    dynamics_of(base_setting(first)).filter(move |entry| entry.place > 0 && first_place(entry.id) == first && rule_of(brush, entry).is_some()).map(|entry| entry.id)
}

pub(crate) fn rule_of<'a>(brush: &'a BrushSnapshot, entry: &Dynamic) -> Option<&'a BrushMapping> {
    rules(brush, entry.tip).iter().filter(|rule| is_dynamic(rule, entry.target, entry.sensor)).nth(entry.place)
}

pub(crate) fn base_setting(id: &str) -> &str {
    dynamic(id).map(|entry| entry.setting).or_else(|| words::part_base(id)).unwrap_or(id)
}

fn additive_scale(target: BrushTarget) -> Option<f32> {
    match target {
        BrushTarget::Rotation => Some(std::f32::consts::TAU),
        BrushTarget::ScatterAlong | BrushTarget::ScatterAcross => Some(layer_core::SCATTER_DYNAMIC_DIAMETERS),
        BrushTarget::Hue
        | BrushTarget::Saturation
        | BrushTarget::Lightness
        | BrushTarget::SecondaryColor
        | BrushTarget::ShiftAlong
        | BrushTarget::ShiftAcross
        | BrushTarget::GrainInteriorStreaks => Some(1.0),
        _ => None,
    }
}

pub(crate) fn numeric_of(brush: &BrushSnapshot, id: &str) -> Option<NumericControl> { definition(id).map(|d| d.numeric(brush)) }

pub(crate) fn dynamic_numeric(brush: &BrushSnapshot, entry: &Dynamic) -> NumericControl {
    let from = if goes_below_zero(brush, entry) { -1. } else { 0. };
    NumericControl { min: from, soft_min: from, ..NumericControl::percent() }
}

fn goes_below_zero(brush: &BrushSnapshot, entry: &Dynamic) -> bool {
    entry.sensor != BrushSensor::Random || !has_variation_row(entry.setting)
        || part(brush, entry.tip).is_some_and(|brush| brush.shape.amplitude_law == layer_core::AmplitudeLaw::OneSided)
}

pub(crate) fn falls_off(rule: &BrushMapping) -> bool {
    (rule.target, rule.sensor, rule.combine) == (BrushTarget::Opacity, BrushSensor::StrokeDiameters, BrushCombine::Multiply)
        && (rule.input_min, rule.output_bias, rule.output_scale) == (0.0, 1.0, -1.0) && rule.curve == BrushCurve::LINEAR && rule.rule.is_none()
}

fn is_dynamic(rule: &BrushMapping, target: BrushTarget, sensor: BrushSensor) -> bool {
    (rule.target, rule.sensor) == (target, sensor) && !rule.is_constant() && !(falls_off(rule) && rule.input_max != sensor.natural_range().1)
}

pub(crate) fn dynamic_amount(brush: &BrushSnapshot, entry: &Dynamic) -> Option<f32> {
    let Some(rule) = rule_of(brush, entry) else { return (entry.place == 0).then_some(0.) };
    let signed = goes_below_zero(brush, entry);
    let lo = if signed { -1. } else { 0. };
    let scale = additive_scale(entry.target);
    if replaces_at_times(rule) || scale.is_some() && rule.combine == BrushCombine::Add {
        let share = rule.output_scale / scale.unwrap_or(1.);
        return Some(if signed { share } else { share.abs() }.clamp(lo, 1.));
    }
    let peak = peak(rule);
    Some(if rule.combine == BrushCombine::Multiply && peak > 0. { (rule.output_scale / peak).clamp(lo, 1.) } else { rule.output_scale.abs().min(1.) })
}

fn replaces_at_times(rule: &BrushMapping) -> bool { rule.combine == BrushCombine::Replace && !rule.when().is_empty() }

pub(crate) fn is_held(rule: &BrushMapping) -> bool { replaces_at_times(rule) && rule.output_scale == 0. }

fn peak(rule: &BrushMapping) -> f32 {
    rule.output_bias + rule.output_scale.max(0.)
}

fn set_dynamic(brush: &mut BrushSnapshot, entry: &Dynamic, amount: f32) -> bool {
    if entry.tip == crate::TipTarget::Second {
        return second_brush(brush).is_some_and(|second| set_dynamic(&mut second.brush, &Dynamic { tip: crate::TipTarget::Primary, ..*entry }, amount));
    }
    let &Dynamic { target, sensor, place, .. } = entry;
    let mut mappings = brush.mappings.to_vec();
    let places: Vec<_> = (0..mappings.len()).filter(|&index| is_dynamic(&mappings[index], target, sensor)).collect();
    let index = places.get(place).copied();
    if index.is_none() && place > 0 { return false; }
    let existing = index.map(|index| mappings[index].clone());
    let natural = if sensor == BrushSensor::FadeSteps && counts_stamps(brush) { (0.0, fade_steps(brush).max(1.0)) } else { sensor.natural_range() };
    let multiplied = |peak: f32| (BrushCombine::Multiply, peak * amount, peak * (1. - amount.max(0.)));
    let (combine, output_scale, output_bias) = match (&existing, additive_scale(target)) {
        (Some(rule), scale) if replaces_at_times(rule) => (BrushCombine::Replace, scale.unwrap_or(1.) * amount, rule.output_bias),
        (Some(rule), _) if rule.combine == BrushCombine::Multiply && amount != 0. => multiplied(peak(rule).max(f32::EPSILON)),
        (_, Some(scale)) => (BrushCombine::Add, scale * amount, 0.),
        _ => multiplied(1.),
    };
    let blank = BrushMapping { sensor, target, input_min: natural.0, input_max: natural.1, curve: BrushCurve::LINEAR, rule: None, combine, output_scale, output_bias };
    let mapping = existing.map_or_else(|| blank.clone(), |rule| BrushMapping { combine, output_scale, output_bias, ..rule });
    match index {
        Some(index) if amount == 0. && places.len() == 1 && combine != BrushCombine::Replace => { mappings.remove(index); }
        Some(index) => mappings[index] = mapping,
        None if amount != 0. => mappings.push(mapping),
        None => {}
    }
    brush.mappings = mappings.into();
    true
}

fn set_starting_value(brush: &mut BrushSnapshot, target: BrushTarget, value: f32) {
    let mut rules = brush.mappings.to_vec();
    let at = rules.iter().position(|rule| rule.target == target).unwrap_or(rules.len());
    if brush.starting_value(target).is_some() { rules.remove(at); }
    if value != 0. { rules.insert(at, BrushMapping::constant(target, BrushCombine::Replace, value)); }
    brush.mappings = rules.into();
}

fn color_shift(brush: &BrushSnapshot, target: BrushTarget) -> Option<f32> { can_paint_color(brush).then(|| brush.starting_value(target).unwrap_or(0.)) }

fn set_color_shift(brush: &mut BrushSnapshot, target: BrushTarget, value: f32) -> bool {
    if can_paint_color(brush) { set_starting_value(brush, target, value); }
    can_paint_color(brush)
}

fn set_scatter(brush: &mut BrushSnapshot, target: BrushTarget, field: fn(&mut layer_core::BrushPath) -> &mut f32, value: f32) -> bool {
    if !brush.is_stamp() { return false; }
    let by_rule = brush.mappings.iter().any(|rule| rule.target == target && rule.combine != BrushCombine::Add);
    *field(&mut brush.path) = if by_rule { 0. } else { value };
    set_starting_value(brush, target, if by_rule { value } else { 0. });
    true
}

fn variation(brush: &BrushSnapshot, id: &str) -> Option<f32> {
    let entry = dynamic(id)?;
    supports_dynamic(brush, entry.setting).then(|| dynamic_amount(brush, &entry))?
}

fn set_variation(brush: &mut BrushSnapshot, id: &str, amount: f32) -> bool {
    dynamic(id).is_some_and(|entry| supports_dynamic(brush, entry.setting) && set_dynamic(brush, &entry, amount))
}

pub(crate) fn has_variation_row(base: &str) -> bool {
    matches!(base, "flow" | "opacity" | "grain_depth" | "second_opacity")
}

#[derive(Clone, Copy)]
pub(crate) struct ChoiceSetting {
    pub id: &'static str,
    pub label: MessageId,
    pub home: SettingHome,
    pub toggle: bool,
    applicable: fn(&BrushSnapshot) -> bool,
    pub options: fn() -> Vec<(u8, MessageId)>,
    get: fn(&BrushSnapshot) -> u8,
    set: fn(&mut BrushSnapshot, u8) -> bool,
}

impl ChoiceSetting {
    fn on_its_tip<T>(&self, brush: &BrushSnapshot, read: impl FnOnce(&BrushSnapshot) -> T) -> Option<T> {
        if own_setting(self.id).is_some() { of_second_tip(brush, read) } else { Some(read(brush)) }
    }
    pub fn applies(&self, brush: &BrushSnapshot) -> bool { self.on_its_tip(brush, self.applicable) == Some(true) }
    pub fn value(&self, brush: &BrushSnapshot) -> u8 { self.on_its_tip(brush, self.get).unwrap_or_default() }
    pub fn switch(&self, brush: &BrushSnapshot, localizer: &Localizer) -> crate::ToolOption {
        let on = self.value(brush) == 1;
        crate::ToolOption::Checklist { id: self.id, label: Arc::from(""), before: None, items: vec![crate::ToolSetItem {
            enabled: true, disabled_reason: None, tooltip: None, label: localizer.text(self.label), icon: "",
            action: crate::UiAction::SetToolSetting { id: self.id.into(), value: f32::from(u8::from(!on)) },
            tap_action: None, selected: switched_on(self.id, on), preview: None, changed: false,
        }] }
    }
    pub fn options_for(&self, brush: &BrushSnapshot) -> Vec<(u8, MessageId)> {
        if let Some(own) = own_setting(self.id).and_then(choice) { return of_second_tip(brush, |second| own.options_for(second)).unwrap_or_default(); }
        let mut options = (self.options)();
        let current = self.value(brush);
        options.retain(|&(value, _)| value == current || paints_with(brush, self.id, value));
        if self.id == "angle_follow" && !offers_stroke_start(brush) {
            options.retain(|(value, _)| *value != STROKE_START);
        }
        let procreate = layer_core::recipe::is_procreate(brush);
        options.retain(|&(value, _)| words::offered_in(procreate, self.id, value));
        if !brush.supports_native_stamp_grain() {
            if self.id == "grain_placement" {
                options.retain(|(value, _)| *value != GrainPlacement::FollowsStroke as u8);
            } else if self.id == "grain_mode" {
                options.retain(|(value, _)| *value != GrainBlendMode::Contact as u8);
            }
        }
        options
    }
}

pub(crate) fn paints_with(brush: &BrushSnapshot, id: &str, choice: u8) -> bool {
    brush.is_stamp() || match id {
        "overlap" => [BrushAccumulation::Flow as u8, BrushAccumulation::Uniform as u8].contains(&choice),
        "blend_kind" => BlenderKind::ALL.into_iter().any(|kind| kind as u8 == choice && kind.touches_paper() == brush.blender.kind.touches_paper()),
        _ => true,
    }
}

pub(crate) fn takes_soft_edges(brush: &BrushSnapshot) -> bool {
    brush.stabilization.filter != InputFilter::Ordered && (brush.is_stamp() || brush.rendering.accumulation == BrushAccumulation::Uniform)
}

pub const WORKING_SETTINGS: [&str; 4] = ["size", "flow", "strength", "watercolor_strength"];

pub fn is_working_setting(id: &str) -> bool {
    WORKING_SETTINGS.contains(&id)
}

pub(crate) const SCREEN_SIZE: &str = "screen_size";
pub(crate) const ANTI_ALIASING: &str = "anti_aliasing";
pub(crate) const ANTI_ALIASING_ICONS: [&str; 4] = ["anti-aliasing-none", "anti-aliasing-weak", "anti-aliasing-medium", "anti-aliasing-strong"];
pub(crate) const ALWAYS_ON_MAIN: [&str; 2] = [SCREEN_SIZE, ANTI_ALIASING];

pub(crate) fn needs_pixels(id: &str) -> bool { matches!(tip_of(id).1, SCREEN_SIZE | ANTI_ALIASING) }

pub(crate) fn panel_anchor(id: &str, settings: &[&ToolSetting]) -> Option<&'static str> {
    let leading = |belongs: &dyn Fn(&ToolSetting) -> bool| settings.iter().take_while(|setting| belongs(setting)).last();
    let anchor = match id {
        SCREEN_SIZE => leading(&|setting| setting.id == "size"),
        ANTI_ALIASING => leading(&|setting| matches!(setting.id, "size" | "flow" | "strength" | "smoothing_strength")),
        ANGLE_FOLLOW => settings.iter().find(|setting| setting.id == "angle").or_else(|| leading(&|setting| setting.group_id.is_empty())),
        GRAIN_PLACEMENT => settings.iter().rfind(|setting| setting.id.starts_with("grain_")).or_else(|| leading(&|setting| setting.group_id.is_empty())),
        _ => None,
    };
    anchor.map(|setting| setting.id)
}

pub(crate) fn panel_choice(id: &str, brush: &BrushSnapshot) -> Option<&'static str> {
    PANEL_CHOICES.into_iter().find(|&choice| choice == id && supports(brush, choice))
}

const PANEL_CHOICES: [&str; 6] = [TAPER, SCREEN_SIZE, ANTI_ALIASING, ANGLE_FOLLOW, GRAIN_PLACEMENT, PICKUP];

pub(crate) fn reads_texture(brush: &BrushSnapshot) -> bool {
    brush.grain.is_some() && grips_paper(brush) && takes_texture(brush)
}

pub(crate) fn grips_paper(brush: &BrushSnapshot) -> bool {
    brush.contact.is_none_or(|contact| contact.paper > 0.0 || contact.dry.is_some())
}

pub(crate) fn can_go_without_texture(brush: &BrushSnapshot) -> bool { brush.is_stamp() || draws_ink(brush) }

pub(crate) fn takes_texture(brush: &BrushSnapshot) -> bool {
    can_go_without_texture(brush) || brush.grain.is_some()
        && grips_paper(brush)
        && (brush.execution != BrushExecution::Smudge || brush.blender.kind.touches_paper())
}

fn textured(brush: &BrushSnapshot) -> bool {
    brush.is_stamp() && brush.grain.is_some()
}

fn imported_stamp(brush: &BrushSnapshot) -> bool {
    brush.is_stamp() && brush.stabilization.filter == layer_core::InputFilter::Ordered
}

fn own_stamp(brush: &BrushSnapshot) -> bool {
    brush.is_stamp() && !imported_stamp(brush)
}

pub(crate) const INPUT_FILTER: &str = "input_filter";

pub(crate) fn carry_edges(values: &mut BTreeMap<String, f32>, procreate: bool) {
    let [from, to] = if procreate { ["wet_edge_strength", WET_EDGE] } else { [WET_EDGE, "wet_edge_strength"] };
    if let Some(edge) = values.remove(from) { values.insert(to.into(), edge); }
    if !procreate { values.remove("burnt_edge"); }
}

pub(crate) fn read_old_stamp_edges(preset: DefaultBrushPreset, brush: &BrushSnapshot, values: &mut BTreeMap<String, f32>) {
    let imported = imported_stamp(brush) || values.get("input_filter") == Some(&1.0);
    if !brush.is_stamp() || imported || !["wet_edge", "burnt_edge"].iter().any(|key| values.contains_key(*key)) { return; }
    let built_in = match preset {
        DefaultBrushPreset::TeaGouacheWash => [0.95, 0.95],
        DefaultBrushPreset::CoffeeGouacheWash => [0.66, 0.72],
        _ => [0.0; 2],
    };
    let darkness = |[wet, burnt]: [f32; 2]| 0.18 * wet + 0.62 * burnt;
    let mut take = |key: &str, built_in: f32| values.remove(key).filter(|value| (0.0..=1.0).contains(value)).unwrap_or(built_in);
    let saved = darkness([take("wet_edge", built_in[0]), take("burnt_edge", built_in[1])]);
    let scale = if darkness(built_in) > 0.0 { layer_core::default_brush(preset).rendering.wet_edge / darkness(built_in) } else { 0.1 };
    values.entry("wet_edge_strength".into()).or_insert((saved * scale).min(1.0));
}

const BRUSH_BLEND_MODES: [BrushBlendMode; 28] = [BrushBlendMode::Normal, BrushBlendMode::Multiply, BrushBlendMode::Screen,
    BrushBlendMode::Add, BrushBlendMode::Subtract, BrushBlendMode::Darken, BrushBlendMode::Lighten, BrushBlendMode::Overlay,
    BrushBlendMode::Behind, BrushBlendMode::SoftLight, BrushBlendMode::Color, BrushBlendMode::ColorBurn, BrushBlendMode::LinearBurn,
    BrushBlendMode::ColorDodge, BrushBlendMode::HardLight, BrushBlendMode::VividLight, BrushBlendMode::LinearLight,
    BrushBlendMode::PinLight, BrushBlendMode::HardMix, BrushBlendMode::Difference, BrushBlendMode::Exclusion,
    BrushBlendMode::Divide, BrushBlendMode::Hue, BrushBlendMode::Saturation, BrushBlendMode::Luminosity,
    BrushBlendMode::Shade, BrushBlendMode::DarkerColor, BrushBlendMode::LighterColor];
pub(crate) const SECOND_MODE_OFF: u8 = SecondBrushJoin::Off as u8;
#[cfg(test)]
pub(crate) const SECOND_MODE_MASK: u8 = SecondBrushJoin::Multiply as u8;
#[cfg(test)]
pub(crate) const SECOND_MODE_WASH: u8 = SecondBrushJoin::Wash as u8;
pub(crate) const SECOND_MODE_TWO_COLORS: u8 = 5;

const SECOND_MODE_CODES: [u8; SecondBrushJoin::ALL.len() + 1] = {
    let mut codes = [SECOND_MODE_TWO_COLORS; SecondBrushJoin::ALL.len() + 1];
    let mut i = 0;
    while i < SecondBrushJoin::ALL.len() {
        codes[i] = SecondBrushJoin::ALL[i] as u8;
        i += 1;
    }
    codes
};
const RETIRED_SECOND_MODES: [u8; 3] = [3, 4, 6];

fn second_mode_label(join: SecondBrushJoin) -> MessageId {
    match join {
        SecondBrushJoin::Off => MessageId::SETTINGS_OFF,
        SecondBrushJoin::Multiply => MessageId::BRUSH_SETTINGS_SECOND_TIP_MASK,
        SecondBrushJoin::Wash => MessageId::BRUSH_SETTINGS_SECOND_TIP_WASH,
        SecondBrushJoin::Normal => MessageId::RESOURCES_BLEND_NORMAL,
        SecondBrushJoin::Darken => MessageId::RESOURCES_BLEND_DARKEN,
        SecondBrushJoin::Lighten => MessageId::RESOURCES_BLEND_LIGHTEN,
        SecondBrushJoin::LinearBurn => MessageId::RESOURCES_BLEND_LINEAR_BURN,
        SecondBrushJoin::ColorBurn => MessageId::RESOURCES_BLEND_COLOR_BURN,
        SecondBrushJoin::ColorDodge => MessageId::RESOURCES_BLEND_COLOR_DODGE,
        SecondBrushJoin::Overlay => MessageId::RESOURCES_BLEND_OVERLAY,
        SecondBrushJoin::HardMix => MessageId::RESOURCES_BLEND_HARD_MIX,
        SecondBrushJoin::Difference => MessageId::RESOURCES_BLEND_DIFFERENCE,
        SecondBrushJoin::Divide => MessageId::RESOURCES_BLEND_DIVIDE,
        SecondBrushJoin::LinearHeight => MessageId::BRUSH_SETTINGS_SECOND_TIP_LINEAR_HEIGHT,
        SecondBrushJoin::LinearLight => MessageId::RESOURCES_BLEND_LINEAR_LIGHT,
    }
}

fn second_mode_options() -> Vec<(u8, MessageId)> {
    SecondBrushJoin::ALL
        .into_iter()
        .map(|join| (join as u8, second_mode_label(join)))
        .chain(std::iter::once((SECOND_MODE_TWO_COLORS, MessageId::BRUSH_SETTINGS_SECOND_TIP_TWO_COLORS)))
        .collect()
}

pub(crate) fn is_second_brush_mode(mode: u8) -> bool {
    SecondBrushJoin::from_code(mode).is_some_and(SecondBrushJoin::is_active)
}

pub(crate) const fn is_two_colors_mode(mode: u8) -> bool {
    mode == SECOND_MODE_TWO_COLORS
}

pub(crate) fn ignores_second_brush_setting(brush: &BrushSnapshot, id: &str) -> bool {
    brush.second_brush.is_none()
        && brush.second_color.is_some()
        && is_second_tip_setting(id)
        && !matches!(id, "second_mode" | "second_strength")
}

pub(crate) fn other_tip(id: &str, brush: &BrushSnapshot) -> Option<&'static str> {
    if matches!(base_setting(id), "size" | "flow") && !id.contains('@') || !is_second_brush_mode(second_mode_code(brush)) { return None; }
    let other = match dynamic(id) {
        Some(entry) => dynamic_for(crate::TipTarget::Second, entry.target, entry.sensor, entry.place).filter(|_| entry.tip == crate::TipTarget::Primary),
        None => DEFINITIONS.iter().map(|d| d.id).chain(CHOICES.iter().map(|c| c.id)).find(|other| other.strip_prefix("second_") == Some(id)),
    };
    let moves_along = |other: &str| own_texture_setting(other).is_some() || position(other) < LAYOUT.len()
        || other == "second_falloff_distance" && of_second_tip(brush, |second| drying_rule(second).is_some()) == Some(true);
    other.filter(|other| moves_along(base_setting(other)) && supports(brush, other))
}

const ANY_ANGLE: f32 = 1.0;

pub(crate) fn numeric_for(brush: &BrushSnapshot, id: &str) -> Option<NumericControl> {
    if let Some(entry) = dynamic(id) { return supports(brush, id).then(|| dynamic_numeric(brush, &entry)); }
    definition(stored(id, brush)).filter(|_| supports(brush, id)).map(|d| d.numeric(brush))
}

pub(crate) fn beside(brush: &BrushSnapshot, other: &str, [first, second]: [f32; 2], value: f32) -> f32 {
    if value == first { return second; }
    let turns = matches!(other, "second_angle" | "second_grain_rotation");
    let Some(numeric) = numeric_for(brush, other) else { return second };
    let most = if other == "second_rotation_jitter" { ANY_ANGLE } else { numeric.max as f32 };
    let second = second.min(most);
    let scales = !turns && first > 0.0 && (numeric.min > 0.0 || numeric.mapping != crate::NumericMapping::Linear);
    let moved = if scales { second * (value / first) } else { second + (value - first) };
    let moved = if turns { (moved + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI } else { moved };
    let moved = if numeric.resolution >= 1.0 { moved.round() } else { moved };
    moved.clamp(numeric.min as f32, most)
}

fn plain_tip_image() -> layer_core::BrushTipImage { layer_core::BrushTipImage { when: Vec::new(), weight: 1.0, rules: Arc::from([]) } }

fn tip_images(brush: &BrushSnapshot) -> Vec<layer_core::BrushTipImage> {
    if brush.tip_images.is_empty() { vec![plain_tip_image(); brush.tip.assets().len()] } else { brush.tip_images.to_vec() }
}

fn set_tip_images(brush: &mut BrushSnapshot, images: Vec<layer_core::BrushTipImage>) {
    let plain = plain_tip_image();
    brush.tip_images = if images.iter().all(|image| *image == plain) { Default::default() } else { images.into() };
}

pub(crate) fn set_tip_image(brush: &mut BrushSnapshot, tip: BrushTip) {
    set_tip_image_with_ids(brush, tip, &[]);
}

fn remap_tip_slots<T: Clone>(
    old_assets: &[layer_core::AssetId],
    old_ids: &[std::sync::Arc<str>],
    old_values: &[T],
    new_assets: &[layer_core::AssetId],
    new_ids: &[std::sync::Arc<str>],
    fallback: impl Fn() -> T,
) -> Vec<T> {
    let explicit_ids = new_ids.len() == new_assets.len() && new_ids.iter().any(|id| !id.is_empty());
    let has_old_ids = old_ids.len() == old_assets.len();
    let mut used = vec![false; old_assets.len()];
    let mut next: Vec<Option<T>> = vec![None; new_assets.len()];
    if explicit_ids && has_old_ids {
        for (i, asset) in new_assets.iter().enumerate() {
            if new_ids[i].is_empty() { continue; }
            if let Some(at) = (0..old_assets.len()).find(|&j| !used[j] && old_assets[j] == *asset && old_ids[j].as_ref() == new_ids[i].as_ref()) {
                used[at] = true;
                next[i] = Some(old_values[at].clone());
            }
        }
    }
    for (i, asset) in new_assets.iter().enumerate() {
        if next[i].is_some() || (explicit_ids && new_ids[i].is_empty()) { continue; }
        if let Some(at) = (0..old_assets.len()).find(|&j| !used[j] && old_assets[j] == *asset) {
            used[at] = true;
            next[i] = Some(old_values[at].clone());
        }
    }
    next.into_iter().map(|slot| slot.unwrap_or_else(&fallback)).collect()
}

pub(crate) fn set_tip_image_with_ids(brush: &mut BrushSnapshot, tip: BrushTip, ids: &[std::sync::Arc<str>]) {
    let same_assets = brush.tip.assets() == tip.assets();
    let explicit_ids = ids.len() == tip.assets().len() && ids.iter().any(|id| !id.is_empty());
    if !brush.tip_images.is_empty() && (!same_assets || explicit_ids) {
        let resolved = remap_tip_slots(brush.tip.assets(), &brush.tip_ids, &brush.tip_images, tip.assets(), ids, plain_tip_image);
        set_tip_images(brush, resolved);
    }
    if !same_assets {
        if !brush.tip_colors.is_empty() {
            let resolved = remap_tip_slots(brush.tip.assets(), &brush.tip_ids, &brush.tip_colors, tip.assets(), ids, || None);
            brush.tip_colors = if resolved.iter().any(Option::is_some) { resolved.into() } else { Default::default() };
        }
        if !explicit_ids {
            brush.tip_ids = Default::default();
        }
    }
    brush.tip = tip;
}

pub(crate) fn weigh_tip_images(brush: &mut BrushSnapshot, tip: crate::TipTarget, weight: impl Fn(usize) -> Option<f32>) {
    let Some(brush) = part_mut(brush, tip) else { return };
    let mut images = tip_images(brush);
    for (index, image) in images.iter_mut().enumerate() { image.weight = weight(index).unwrap_or(image.weight); }
    set_tip_images(brush, images);
}

macro_rules! tip_image_settings {
    ($($number:literal)*) => { [$(concat!("tip_image_", $number)),*] };
}
const TIP_IMAGE_SETTINGS: [&str; layer_core::MAX_BRUSH_TIP_IMAGES] = tip_image_settings!(1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16);

pub(crate) fn tip_image_of(id: &str) -> Option<(crate::TipTarget, usize)> {
    let (tip, own) = tip_of(id);
    TIP_IMAGE_SETTINGS.iter().position(|image| *image == own).map(|index| (tip, index))
}

fn fits_second_tip(id: &str) -> bool {
    use layer_core::recipe::{Engine, table};
    let word = match id {
        "size" | "fade_steps" => return true,
        "roundness" | "squash_direction" => "aspect",
        "opacity@random" | "falloff_distance" => "opacity",
        "alpha_cutoff_mode" => "hard_threshold",
        "grain_spread_with_pressure" => "grain_texture_width",
        ANGLE_FOLLOW => "follow_direction",
        EVEN_ENDS => TAPER,
        id => fixed_change(id).map_or(id, |change| change.setting),
    };
    let words = [table::setting_on(Engine::Stamp, word), table::setting_on(Engine::Procreate, word), table::procreate_setting(word).copied()];
    words.into_iter().flatten().any(|word| word.main_only.is_none()) || TIP_IMAGE_SETTINGS.contains(&id)
}

static SECOND_TIP_SETTINGS: std::sync::LazyLock<Vec<(String, &str)>> = std::sync::LazyLock::new(|| {
    let choices = OWN_CHOICES.iter().chain(words::choices().map(|(choice, _)| choice)).chain([&TAPER_CHOICE]).map(|choice| choice.id);
    OWN_DEFINITIONS.iter().map(|own| own.id).chain(TIP_IMAGE_SETTINGS).chain(FIXED_CHANGES.iter().flat_map(|change| change.parts)).chain(words::definitions().map(|word| word.id)).chain(choices)
        .filter(|id| fits_second_tip(id)).map(|own| (format!("second_{own}"), own)).collect()
});

fn second_tip_setting(own: &str) -> Option<&'static (String, &'static str)> {
    static BY_OWN: std::sync::LazyLock<HashMap<&str, &(String, &str)>> = std::sync::LazyLock::new(|| SECOND_TIP_SETTINGS.iter().map(|pair| (pair.1, pair)).collect());
    BY_OWN.get(own).copied()
}

pub(crate) fn own_setting(id: &str) -> Option<&'static str> { second_tip_setting(id.strip_prefix("second_")?).map(|(_, own)| *own) }

pub(crate) fn tip_of(id: &str) -> (crate::TipTarget, &str) { own_setting(id).map_or((crate::TipTarget::Primary, id), |own| (crate::TipTarget::Second, own)) }

pub(crate) fn on_tip(tip: crate::TipTarget, own: &'static str) -> Option<&'static str> {
    match tip { crate::TipTarget::Primary => Some(own), crate::TipTarget::Second => second_tip_setting(own).map(|(id, _)| id.as_str()) }
}

pub(crate) fn own_texture_setting(id: &str) -> Option<&'static str> { own_setting(id).filter(|own| home(own) == Some(SettingHome::Texture)) }

static NO_SECOND_TIPS: std::sync::LazyLock<[BrushSecond; 2]> = std::sync::LazyLock::new(|| {
    let mut procreate = BrushSecond::default();
    words::set_style(&mut procreate.brush, true);
    [BrushSecond::default(), procreate]
});

fn no_second_tip(brush: &BrushSnapshot) -> &'static BrushSecond { &NO_SECOND_TIPS[usize::from(layer_core::recipe::is_procreate(brush))] }

pub(crate) fn part(brush: &BrushSnapshot, tip: crate::TipTarget) -> Option<&BrushSnapshot> {
    match tip {
        crate::TipTarget::Primary => Some(brush),
        crate::TipTarget::Second => brush.is_stamp().then(|| &*brush.second_brush.as_ref().unwrap_or(no_second_tip(brush)).brush),
    }
}

pub(crate) fn part_mut(brush: &mut BrushSnapshot, tip: crate::TipTarget) -> Option<&mut BrushSnapshot> {
    match tip {
        crate::TipTarget::Primary => Some(brush),
        crate::TipTarget::Second if brush.second_brush.is_none() && brush.second_color.is_some() => None,
        crate::TipTarget::Second => second_brush(brush).map(|second| &mut *second.brush),
    }
}

fn of_second_tip<T>(brush: &BrushSnapshot, read: impl FnOnce(&BrushSnapshot) -> T) -> Option<T> {
    part(brush, crate::TipTarget::Second).map(read)
}

fn second_brush(brush: &mut BrushSnapshot) -> Option<&mut BrushSecond> {
    if !brush.is_stamp() {
        return None;
    }
    let absent = no_second_tip(brush);
    Some(brush.second_brush.get_or_insert_with(|| absent.clone()))
}

pub(crate) fn second_mode_code(brush: &BrushSnapshot) -> u8 {
    match (&brush.second_brush, &brush.second_color) {
        (Some(second), color) if color.is_none() || second.join.is_active() => second.join as u8,
        (_, Some(_)) => SECOND_MODE_TWO_COLORS,
        _ => SECOND_MODE_OFF,
    }
}

pub(crate) fn add_second_tip_beside_two_colors(brush: &mut BrushSnapshot) {
    if brush.second_brush.is_none() && let Some(color) = brush.second_color.clone() {
        set_second_mode(brush, SECOND_MODE_OFF);
        brush.second_color = Some(color);
    }
}

pub(crate) fn second_tip_image(brush: &BrushSnapshot) -> Option<&BrushTip> {
    brush.second_brush.as_ref().map(|second| &second.brush.tip)
        .or_else(|| brush.second_color.as_ref().map(|second| &second.tip))
}

pub(crate) fn set_second_tip_image(brush: &mut BrushSnapshot, tip: BrushTip) {
    if !brush.is_stamp() {
        return;
    }
    if let Some(second) = brush.second_brush.as_mut() {
        set_tip_image(&mut second.brush, tip);
    } else if let Some(color) = brush.second_color.as_mut() {
        color.tip = tip;
    } else {
        set_tip_image(&mut brush.second_brush.get_or_insert_with(Default::default).brush, tip);
    }
}

pub(crate) fn set_second_mode(brush: &mut BrushSnapshot, value: u8) -> bool {
    if !brush.is_stamp() {
        return false;
    }
    let mode = if SECOND_MODE_CODES.contains(&value) {
        value
    } else if RETIRED_SECOND_MODES.contains(&value) {
        SECOND_MODE_OFF
    } else {
        return false;
    };
    if mode == SECOND_MODE_TWO_COLORS {
        if brush.second_color.is_some() && brush.second_brush.as_ref().is_some_and(|second| second.join.is_active()) {
            return false;
        }
        let (tip, strength) = if let Some(color) = &brush.second_color {
            (color.tip.clone(), color.strength)
        } else if let Some(second) = brush.second_brush.take() {
            (second.brush.tip, second.strength)
        } else {
            (BrushTip::AnalyticEllipse, 1.0)
        };
        brush.second_color = Some(TipSecondColor { tip, strength });
        return true;
    }
    let Some(join) = SecondBrushJoin::from_code(mode) else {
        return false;
    };
    if let Some(second) = brush.second_brush.as_mut() {
        second.join = join;
        return true;
    }
    let prev_color = brush.second_color.take();
    if join == SecondBrushJoin::Off && prev_color.is_none() {
        return true;
    }
    let second = brush.second_brush.get_or_insert_with(Default::default);
    if let Some(color) = prev_color {
        second.strength = color.strength;
        second.brush.tip = color.tip;
    }
    second.join = join;
    true
}

pub fn is_second_tip_setting(id: &str) -> bool {
    id.starts_with("second_") && home(id) == Some(SettingHome::SecondTip)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct StrokeUse {
    pub erases: bool,
    pub coverage: bool,
}

pub(crate) fn usable_second_modes(preset: u32, brush: &BrushSnapshot, stroke: StrokeUse) -> &'static [u8] {
    if !brush.is_stamp() {
        &[]
    } else if stroke.coverage {
        &SECOND_MODE_CODES[..1]
    } else if brush.wet_mix.is_active()
        && !layer_core::recipe::is_procreate(brush)
        && !stroke.erases
        && paints_color_for(preset, brush)
        && !(brush.second_brush.is_some() && brush.second_color.is_some())
    {
        &SECOND_MODE_CODES
    } else {
        &SECOND_MODE_CODES[..SecondBrushJoin::ALL.len()]
    }
}

static SECOND_TIPS: std::sync::LazyLock<[BrushSnapshot; 2]> = std::sync::LazyLock::new(|| [false, true].map(|procreate| {
    let mut brush = crate::tools::defaults(crate::BrushType::Stamp.template_preset());
    if let Some(second) = part_mut(&mut brush, crate::TipTarget::Second) {
        crate::SavedBrushTexture::DocumentPaper.apply(second);
        second.mappings = [BrushMapping::pressure_size()].into();
        words::set_style(second, procreate);
    }
    brush
}));

pub(crate) fn readable_second_tip_value(id: &str, value: f64) -> bool {
    if !is_second_tip_setting(id) { return readable(id) || !id.starts_with("second_"); }
    let first = dynamic(id).map_or(id, |entry| first_place(entry.id));
    SECOND_TIPS.iter().any(|brush| edit_value(brush, first, value as f32).is_ok())
}

pub(crate) fn shown_second_mode(preset: u32, brush: &BrushSnapshot, stroke: StrokeUse) -> u8 {
    let mode = second_mode_code(brush);
    if usable_second_modes(preset, brush, stroke).contains(&mode) { mode } else { SECOND_MODE_OFF }
}

pub(crate) fn waking_second_mode(preset: u32, brush: &BrushSnapshot, stroke: StrokeUse) -> Option<u8> {
    if !brush.is_stamp() || is_second_brush_mode(shown_second_mode(preset, brush, stroke)) { return None }
    let modes = usable_second_modes(preset, brush, stroke);
    modes.iter().copied().find(|&mode| is_second_brush_mode(mode))
        .or_else(|| modes.iter().copied().find(|&mode| mode != SECOND_MODE_OFF))
}

pub(crate) fn wake_second_tip(preset: u32, brush: &mut BrushSnapshot, stroke: StrokeUse) {
    if let Some(mode) = waking_second_mode(preset, brush, stroke) {
        set_second_mode(brush, mode);
    }
}

pub(crate) fn second_tip_shows(preset: u32, id: &str, brush: &BrushSnapshot) -> bool {
    let Some(control) = id.strip_prefix("second_").filter(|_| is_second_tip_setting(id)) else { return true };
    let mode = shown_second_mode(preset, brush, StrokeUse::default());
    match control {
        "mode" => brush.is_stamp() && !brush.moves_paint_only(),
        "strength" => mode != SECOND_MODE_OFF,
        _ => is_second_brush_mode(mode),
    }
}

pub(crate) fn borrowed_second_tip(needs_image: bool, second: &BrushTip, primary: &BrushTip) -> Option<BrushTip> {
    (needs_image && second.assets().is_empty())
        .then(|| BrushTip::Mask(primary.assets().first().cloned().unwrap_or_else(|| layer_core::ROUGH_BLOB_TIP_ASSET.into())))
}

pub(crate) fn borrow_second_tip_image(brush: &mut BrushSnapshot) {
    if let Some(color) = brush.second_color.as_mut()
        && let Some(tip) = borrowed_second_tip(true, &color.tip, &brush.tip)
    {
        color.tip = tip;
    }
}

fn pass_style_on(brush: &mut BrushSnapshot) {
    if layer_core::recipe::is_procreate(brush) && let Some(second) = &mut brush.second_brush { words::set_style(&mut second.brush, true); }
}

pub(crate) fn settle_for(preset: u32, brush: &mut BrushSnapshot, stroke: StrokeUse) {
    borrow_second_tip_image(brush);
    if !brush.is_stamp() {
        brush.second_brush = None;
        brush.second_color = None;
        return;
    }
    let procreate = layer_core::recipe::is_procreate(brush);
    let color_usable = !stroke.coverage && !stroke.erases && !procreate && paints_color_for(preset, brush);
    let two_colors = brush.second_color.as_ref().is_some_and(|second| second.strength > 0.0);
    if color_usable && two_colors && !brush.wet_mix.is_active() {
        brush.wet_mix.driven = crate::tools::preset(preset).is_ok_and(|preset| layer_core::default_brush(preset).second_color.is_some());
    }
    if !color_usable || !brush.mixes_stamp_paint() {
        brush.second_color = None;
    }
    if procreate {
        (brush.tip_images, brush.tip_colors) = Default::default();
        if let Some(grain) = &mut brush.grain { grain.color = None; }
        if let Some(second) = &mut brush.second_brush { second.brush.tip_images = Default::default(); }
        pass_style_on(brush);
    }
    if stroke.coverage && let Some(second) = brush.second_brush.as_mut() {
        second.join = SecondBrushJoin::Off;
    }
}

pub(crate) fn settled(preset: u32, mut brush: BrushSnapshot) -> BrushSnapshot {
    settle_for(preset, &mut brush, StrokeUse::default());
    brush
}

pub(crate) fn validate_settled(brush: &BrushSnapshot) -> Result<(), String> {
    let borrows = brush.second_color.as_ref().is_some_and(|color| {
        borrowed_second_tip(true, &color.tip, &brush.tip).is_some()
    });
    if borrows {
        let mut settled = brush.clone();
        borrow_second_tip_image(&mut settled);
        settled.validate()
    } else { brush.validate() }.map_err(|e| e.to_string())
}

fn get_second_strength(brush: &BrushSnapshot) -> Option<f32> {
    brush.is_stamp().then(|| {
        brush.second_brush.as_ref().map(|s| s.strength)
            .or_else(|| brush.second_color.as_ref().map(|c| c.strength))
            .unwrap_or(1.0)
    })
}

fn set_second_strength(brush: &mut BrushSnapshot, value: f32) -> bool {
    if !(0.0..=1.0).contains(&value) || !brush.is_stamp() {
        return false;
    }
    if let Some(second) = brush.second_brush.as_mut() {
        second.strength = value;
        return true;
    }
    if let Some(color) = brush.second_color.as_mut() {
        color.strength = value;
        return true;
    }
    second_brush(brush).map(|second| second.strength = value).is_some()
}

fn get_second_size(brush: &BrushSnapshot) -> Option<f32> {
    brush.is_stamp().then(|| brush.second_brush.as_ref().map_or(1.0, |second| second.size_ratio as f32))
}

fn set_second_size(brush: &mut BrushSnapshot, value: f32) -> bool {
    if !(0.0..=layer_core::MAX_SECOND_SIZE_RATIO as f32).contains(&value) {
        return false;
    }
    let shown = get_second_size(brush);
    second_brush(brush).map(|second| if shown != Some(value) { second.size_ratio = value.into() }).is_some()
}

fn get_second_rotation_jitter(brush: &BrushSnapshot) -> Option<f32> {
    brush.is_stamp().then(|| {
        brush.second_brush.as_ref().map_or(0.0, |second| second.brush.shape.rotation_jitter * 2.0)
    })
}

fn set_second_rotation_jitter(brush: &mut BrushSnapshot, value: f32) -> bool {
    if !(0.0..=2.0).contains(&value) {
        return false;
    }
    let shown = get_second_rotation_jitter(brush);
    second_brush(brush).map(|second| if shown != Some(value) { second.brush.shape.rotation_jitter = value * 0.5 }).is_some()
}

const OVERLAPS: [(BrushAccumulation, MessageId); 5] = [(BrushAccumulation::Flow, MessageId::BRUSH_SETTINGS_OVERLAP_BUILD_UP),
    (BrushAccumulation::Uniform, MessageId::BRUSH_SETTINGS_OVERLAP_GLAZE), (BrushAccumulation::Max, MessageId::BRUSH_SETTINGS_OVERLAP_MAXIMUM),
    (BrushAccumulation::Gradual, MessageId::BRUSH_SETTINGS_OVERLAP_GRADUAL), (BrushAccumulation::Capped, MessageId::BRUSH_SETTINGS_OVERLAP_CAPPED)];
const WET_TRANSPARENCIES: [(WetTransparency, MessageId); 3] = [(WetTransparency::Fill, MessageId::BRUSH_SETTINGS_WET_TRANSPARENCY_FILL),
    (WetTransparency::Keep, MessageId::BRUSH_SETTINGS_WET_TRANSPARENCY_KEEP), (WetTransparency::Smear, MessageId::BRUSH_SETTINGS_WET_TRANSPARENCY_SMEAR)];
const GRAIN_PLACEMENTS: [(GrainPlacement, MessageId); 4] = [
    (GrainPlacement::PerStroke, MessageId::BRUSH_SETTINGS_TEXTURE_WHOLE_STROKE),
    (GrainPlacement::CanvasFixed, MessageId::BRUSH_SETTINGS_TEXTURE_EACH_DAB),
    (GrainPlacement::Moving, MessageId::BRUSH_SETTINGS_TEXTURE_MOVING),
    (GrainPlacement::FollowsStroke, MessageId::BRUSH_SETTINGS_TEXTURE_FOLLOWS_STROKE),
];
const GRAIN_MODES: [(GrainBlendMode, MessageId); 14] = [(GrainBlendMode::Multiply, MessageId::RESOURCES_BLEND_MULTIPLY),
    (GrainBlendMode::Subtract, MessageId::RESOURCES_BLEND_SUBTRACT), (GrainBlendMode::Height, MessageId::BRUSH_SETTINGS_TEXTURE_HEIGHT),
    (GrainBlendMode::LinearHeight, MessageId::BRUSH_SETTINGS_TEXTURE_LINEAR_HEIGHT), (GrainBlendMode::Outline, MessageId::BRUSH_SETTINGS_TEXTURE_OUTLINE),
    (GrainBlendMode::Burn, MessageId::BRUSH_SETTINGS_TEXTURE_BURN), (GrainBlendMode::Dodge, MessageId::BRUSH_SETTINGS_TEXTURE_DODGE),
    (GrainBlendMode::Overlay, MessageId::RESOURCES_BLEND_OVERLAY), (GrainBlendMode::Darken, MessageId::RESOURCES_BLEND_DARKEN),
    (GrainBlendMode::HardMix, MessageId::RESOURCES_BLEND_HARD_MIX), (GrainBlendMode::Compare, MessageId::BRUSH_SETTINGS_TEXTURE_COMPARE),
    (GrainBlendMode::LinearBurn, MessageId::RESOURCES_BLEND_LINEAR_BURN), (GrainBlendMode::Divide, MessageId::RESOURCES_BLEND_DIVIDE),
    (GrainBlendMode::Contact, MessageId::BRUSH_SETTINGS_TEXTURE_CONTACT)];

fn blend_options() -> Vec<(u8, MessageId)> {
    layer_core::LayerBlend::MENU.into_iter().flatten().filter_map(|&blend| BRUSH_BLEND_MODES.into_iter().find(|mode| mode.layer_blend() == Some(blend)))
        .flat_map(|mode| std::iter::once(mode).chain(match mode {
            BrushBlendMode::Normal => Some(BrushBlendMode::Behind),
            BrushBlendMode::DarkerColor => Some(BrushBlendMode::Shade),
            _ => None,
        }))
        .map(|mode| (mode as u8, mode.layer_blend().map_or(
            if mode == BrushBlendMode::Shade { MessageId::BRUSH_SETTINGS_BLEND_SHADE } else { MessageId::BRUSH_SETTINGS_BLEND_BEHIND }, crate::session::effects::blend_message)))
        .collect()
}

fn grain<T>(brush: &mut BrushSnapshot, field: fn(&mut layer_core::BrushGrain) -> &mut T) -> Option<&mut T> {
    if !textured(brush) { return None; }
    brush.grain.as_mut().map(field)
}

fn lays_no_pigment(brush: &BrushSnapshot) -> bool {
    brush.moves_paint_only()
        || (brush.execution == BrushExecution::Watercolor
            && (brush.wet_mix.amount_of_paint <= 0.0 || brush.wet_mix.dilution >= 1.0))
}

fn can_paint_color(brush: &BrushSnapshot) -> bool {
    !matches!(brush.execution, BrushExecution::Smudge | BrushExecution::Liquify)
        && !brush.execution.retouches()
}

pub(crate) fn paints_color(brush: &BrushSnapshot) -> bool {
    can_paint_color(brush) && !lays_no_pigment(brush)
}

pub(crate) fn paints_color_for(base_preset: u32, brush: &BrushSnapshot) -> bool {
    let preset = crate::tools::preset(base_preset).ok();
    if preset.is_some_and(|p| crate::tools::tool(p as u32) == crate::Tool::Eraser) {
        return false;
    }
    if !can_paint_color(brush) {
        return false;
    }
    !lays_no_pigment(brush)
        || (brush.execution == BrushExecution::Watercolor || brush.is_stamp())
            && preset.is_some_and(|p| !lays_no_pigment(&layer_core::default_brush(p)))
}

pub(crate) const SECOND_COLOR_SOURCE: &str = "secondary_color_source";

pub(crate) fn is_color_setting(id: &str) -> bool {
    matches!(
        id,
        SECOND_COLOR_SOURCE
            | "secondary_color"
            | "stamp_hue_jitter"
            | "stamp_saturation_jitter"
            | "stamp_lightness_jitter"
            | "stamp_secondary_jitter"
            | "stroke_hue_jitter"
            | "stroke_saturation_jitter"
            | "stroke_lightness_jitter"
            | "stroke_secondary_jitter"
            | "hue_shift" | "saturation_shift" | "lightness_shift" | "second_color_mix" | CLASSIC_COLOR_MIX
    )
}

fn drags_as_stamp(brush: &BrushSnapshot) -> bool {
    brush.is_stamp() && brush.moves_paint_only()
}

pub(crate) fn released_as_wet_paint(base_preset: u32, brush_type: Option<crate::BrushType>) -> bool {
    use layer_core::DefaultBrushPreset::{ColorMixer, LoadedOil, MixingBrush, PaletteKnife, SplitPickup, WetBlender, WetRound};
    brush_type.map_or_else(
        || [WetRound, LoadedOil, PaletteKnife, MixingBrush, WetBlender, ColorMixer, SplitPickup].iter().any(|&preset| preset as u32 == base_preset),
        |kind| kind == crate::BrushType::WetPaint,
    )
}

pub(crate) fn carries_by_persistence(base_preset: u32, brush: &BrushSnapshot) -> bool {
    drags_as_stamp(brush) && released_as_wet_paint(base_preset, None)
}

pub(crate) fn load_paint(mut brush: BrushSnapshot, amount: f32) -> BrushSnapshot {
    if drags_as_stamp(&brush) && amount > 0. {
        (brush.wet_mix.dilution, brush.wet_mix.attack) = (0., 1.);
    }
    brush.wet_mix.charge = amount;
    brush
}

fn get_persistence(brush: &BrushSnapshot) -> Option<f32> {
    drags_as_stamp(brush).then(|| match brush.wet_mix.pull {
        pull if pull <= 0. => 0.,
        pull => (-layer_core::BrushWetMix::PULL_STEP_DIAMETERS / pull.min(0.999).log2()).min(4.),
    })
}

fn set_persistence(brush: &mut BrushSnapshot, value: f32) -> bool {
    let Some(current) = get_persistence(brush) else { return false };
    if value != current {
        brush.wet_mix.pull = if value <= 0. { 0. } else { (-layer_core::BrushWetMix::PULL_STEP_DIAMETERS / value).exp2() };
    }
    true
}

const STROKE_START: u8 = 4;

fn offers_stroke_start(brush: &BrushSnapshot) -> bool {
    brush.is_stamp() && brush.stabilization.filter != layer_core::InputFilter::Ordered
}

fn get_angle_follow(brush: &BrushSnapshot) -> u8 {
    let shape = &brush.shape;
    match [shape.follow_direction, shape.follow_tilt, shape.follow_twist].map(|amount| amount != 0.0) {
        [false, false, false] => 0,
        [true, false, false] if shape.initial_direction && offers_stroke_start(brush) => STROKE_START,
        [true, false, false] => 1,
        [false, true, false] => 2,
        [false, false, true] => 3,
        _ => FOLLOWS_SEVERAL,
    }
}

pub(crate) fn angle_follow(menu: &str) -> Option<&'static AngleFollow> { ANGLE_FOLLOW_MENUS.iter().find(|follow| follow.menu == menu) }

pub(crate) fn angle_follow_of(amount: &str) -> Option<&'static AngleFollow> { ANGLE_FOLLOW_MENUS.iter().find(|follow| follow.amounts.contains(&amount)) }

pub(crate) fn follow_label(menu: &str, brush: &BrushSnapshot, localizer: &Localizer) -> Arc<str> {
    use crate::PenInput::{Direction, Tilt, Twist};
    let target = if menu == ANGLE_FOLLOW { crate::TipTarget::Primary } else { crate::TipTarget::Second };
    let brush = part(brush, target).unwrap_or(brush);
    let chosen = get_angle_follow(brush);
    if let Some((_, label)) = ANGLE_FOLLOWS.iter().find(|(value, _)| *value == chosen) { return localizer.text(*label); }
    let shape = &brush.shape;
    [(shape.follow_direction, Direction), (shape.follow_tilt, Tilt), (shape.follow_twist, Twist)].iter().filter(|(amount, _)| *amount != 0.0)
        .map(|(_, input)| localizer.text(input.label()).to_string()).collect::<Vec<_>>().join(", ").into()
}

pub(crate) fn follow_items(menu: &ChoiceSetting, brush: &BrushSnapshot, localizer: &Localizer, item: impl Fn(u8, Arc<str>) -> crate::ToolSetItem) -> Vec<crate::ToolSetItem> {
    let several = (menu.value(brush) == FOLLOWS_SEVERAL).then(|| item(FOLLOWS_SEVERAL, follow_label(menu.id, brush, localizer)));
    let choices = menu.options_for(brush).into_iter();
    several.into_iter().chain(choices.map(|(value, label)| item(value, localizer.text(label)))).collect()
}

pub(crate) type SettingEdits = Vec<(String, f32)>;

pub(crate) fn written(id: &str, value: f32, brush: &BrushSnapshot) -> SettingEdits {
    if id == THINNEST_LINE { return vec![(SIZE_BY_PRESSURE.to_owned(), size_response(brush, value))]; }
    let Some(follow) = angle_follow(id) else { return vec![(stored(id, brush).to_owned(), value)] };
    let start = f32::from(STROKE_START);
    let amounts = [value == 1.0 || value == start, value == 2.0, value == 3.0, value == start];
    follow.amounts.into_iter().zip(amounts).filter(|(id, _)| value != f32::from(FOLLOWS_SEVERAL) && self::value(brush, id).is_some())
        .map(|(id, on)| (id.to_owned(), f32::from(u8::from(on)))).collect()
}

fn set_angle_follow(brush: &mut BrushSnapshot, value: u8) -> bool {
    if value > STROKE_START {
        return false;
    }
    let turner = |follow: u8| if follow == STROKE_START { 1 } else { follow };
    let shape = &brush.shape;
    let turned = [(shape.follow_twist, 3), (shape.follow_tilt, 2), (shape.follow_direction, 1)].iter().find(|(amount, _)| *amount > 0.5).map_or(0, |(_, turner)| *turner);
    if turner(value) != turned {
        brush.shape.follow_direction = 0.0;
        brush.shape.follow_tilt = 0.0;
        brush.shape.follow_twist = 0.0;
        match turner(value) {
            1 => brush.shape.follow_direction = 1.0,
            2 => brush.shape.follow_tilt = 1.0,
            3 => brush.shape.follow_twist = 1.0,
            _ => {}
        }
    }
    brush.shape.initial_direction = value == STROKE_START && offers_stroke_start(brush);
    turn_upright_only_for_tilt(brush);
    true
}

fn stands_in_for_tilt(rule: &BrushMapping) -> bool {
    (rule.target, rule.sensor, rule.combine) == (BrushTarget::Rotation, BrushSensor::Direction, BrushCombine::Replace)
        && rule.when().iter().any(|when| when.sensor == BrushSensor::TiltMagnitude)
}

fn follow(brush: &mut BrushSnapshot, value: f32, amount: fn(&mut layer_core::BrushShape) -> &mut f32) -> bool {
    *amount(&mut brush.shape) = value;
    turn_upright_only_for_tilt(brush);
    true
}

fn turn_upright_only_for_tilt(brush: &mut BrushSnapshot) {
    if brush.shape.follow_direction != 0.0 || brush.shape.follow_tilt == 0.0 {
        brush.mappings = brush.mappings.iter().filter(|rule| !stands_in_for_tilt(rule)).cloned().collect();
    }
}

fn is_rectangular(brush: &BrushSnapshot) -> bool {
    brush.contact.is_some_and(|contact| contact.rectangular)
}

fn tip_proportion() -> NumericControl {
    NumericControl { min: 0.02, soft_min: 0.05, max: 1.0, soft_max: 1.0, ..NumericControl::percent() }
}

fn get_proportion(brush: &BrushSnapshot) -> Option<f32> {
    Some(if brush.aspect > 1.0 { 1.0 / brush.aspect } else { brush.aspect })
}

fn set_proportion(brush: &mut BrushSnapshot, value: f32) -> bool {
    let Some(current) = get_proportion(brush) else { return false };
    if (value - current).abs() <= f32::EPSILON {
        return true;
    }
    let clamped = value.clamp(0.02, 1.0);
    brush.aspect = if brush.aspect < 1.0 { clamped } else { (1.0 / clamped).clamp(1.0, 50.0) };
    true
}

fn watercolor_strength(brush: &BrushSnapshot) -> Option<f32> {
    (brush.execution == BrushExecution::Watercolor).then(|| layer_core::watercolor_strength(brush.wet_mix.amount_of_paint))
}

fn set_watercolor_strength(brush: &mut BrushSnapshot, value: f32) -> bool {
    let Some(current) = watercolor_strength(brush) else { return false };
    if value != current { brush.wet_mix.amount_of_paint = layer_core::watercolor_paint_amount(value); }
    true
}

fn get_edge_softness(brush: &BrushSnapshot) -> Option<f32> {
    (brush.execution == BrushExecution::Watercolor).then_some(1.0 - brush.hardness)
}

fn set_edge_softness(brush: &mut BrushSnapshot, value: f32) -> bool {
    let Some(current) = get_edge_softness(brush) else { return false };
    if (value - current).abs() > f32::EPSILON {
        brush.hardness = 1.0 - value;
    }
    true
}

fn get_watercolor_character(brush: &BrushSnapshot) -> Option<f32> {
    brush.contact.filter(|_| brush.execution == BrushExecution::Watercolor)
        .map(|contact| contact.fiber_strength / layer_core::WATERCOLOR_FIBER_PER_CHARACTER)
}

fn set_watercolor_character(brush: &mut BrushSnapshot, value: f32) -> bool {
    let Some(current) = get_watercolor_character(brush) else { return false };
    let Some(contact) = brush.contact.as_mut() else { return false };
    if current > 0.0 {
        let ratio = value / current;
        contact.ridge = (contact.ridge * ratio).clamp(0.0, 4.0);
        contact.hair_drag = (contact.hair_drag * ratio).clamp(0.0, 4.0);
    }
    contact.fiber_strength = layer_core::WATERCOLOR_FIBER_PER_CHARACTER * value;
    true
}

const DETAIL_OCTAVES: f32 = 4.0;

fn get_detail(brush: &BrushSnapshot) -> Option<f32> {
    (brush.execution == BrushExecution::Smudge && brush.blender.kind == BlenderKind::Painterly)
        .then(|| (-brush.blender.reach.max(f32::MIN_POSITIVE).log2() / DETAIL_OCTAVES).clamp(0.0, 1.0))
}

fn set_detail(brush: &mut BrushSnapshot, value: f32) -> bool {
    if get_detail(brush).is_none() { return false; }
    brush.blender.reach = (-DETAIL_OCTAVES * value).exp2();
    true
}

fn get_count(brush: &BrushSnapshot) -> Option<f32> {
    brush.is_stamp().then(|| f32::from(brush.shape.count))
}

fn set_count(brush: &mut BrushSnapshot, value: f32) -> bool {
    if !brush.is_stamp() || value.fract() != 0.0 || !(1.0..=f32::from(layer_core::MAX_BRUSH_STAMP_COUNT)).contains(&value) {
        return false;
    }
    brush.shape.count = value as u8;
    true
}

pub(crate) const LONGEST_FADE: u32 = 10_000;

pub(crate) fn offers_fade(brush: &BrushSnapshot) -> bool { !layer_core::recipe::draws_a_line(brush) || brush.senses(BrushSensor::FadeSteps) }

fn counts_stamps(brush: &BrushSnapshot) -> bool { brush.path.fade_steps == 1 && brush.senses(BrushSensor::FadeSteps) }

pub(crate) fn fade_steps(brush: &BrushSnapshot) -> f32 {
    if !counts_stamps(brush) { return brush.path.fade_steps as f32; }
    let last = brush.mappings.iter().flat_map(|rule| {
        let driven = [(rule.sensor, Some(rule.input_max))].into_iter().chain(rule.scale().map(|scale| (scale.sensor, Some(scale.input_max))));
        driven.chain(rule.when().iter().map(|when| (when.sensor, when.range[1])))
    });
    last.filter(|(sensor, _)| *sensor == BrushSensor::FadeSteps).filter_map(|(_, end)| end).fold(0.0, f32::max)
}

pub(crate) fn set_fade_steps(brush: &mut BrushSnapshot, value: f32) -> bool {
    if value.fract() != 0.0 || !(0.0..=100_000.0).contains(&value) {
        return false;
    }
    if value == 0.0 || !counts_stamps(brush) {
        brush.path.fade_steps = value as u32;
        return true;
    }
    let steps = fade_steps(brush);
    if steps > 0.0 {
        let mut mappings = brush.mappings.to_vec();
        for rule in &mut mappings { rule.change_ranges(BrushSensor::FadeSteps, |end| end * value / steps); }
        brush.mappings = mappings.into();
    }
    true
}

const NEVER_DRY: f32 = 1e6;

fn output_at(rule: &BrushMapping, progress: f32) -> f32 { rule.output_bias + rule.output_scale * rule.sample(progress) }

fn dries(rule: &BrushMapping, carves: bool) -> bool {
    let [start, end] = [0.0, 1.0].map(|progress| output_at(rule, progress));
    (rule.sensor, rule.combine) == (BrushSensor::StrokeDiameters, BrushCombine::Multiply)
        && matches!(rule.target, BrushTarget::GrainFillGaps | BrushTarget::Flow | BrushTarget::Opacity)
        && if carves { end - start > 0.01 } else { start.min(1.0) - end > 0.01 }
}

fn fullest_point(rule: &BrushMapping, carves: bool) -> f32 {
    let steps = rule.heights().len().saturating_sub(1).max(1) as f32;
    let ink = |step: f32| if carves { -output_at(rule, step / steps) } else { output_at(rule, step / steps) };
    (1..steps as usize).map(|step| step as f32).fold(0.0, |best, step| if ink(step) > ink(best) { step } else { best }) / steps
}

fn drying_rule(brush: &BrushSnapshot) -> Option<(crate::TipTarget, usize)> {
    let longest = |tip, carves| {
        let rules = rules(brush, tip);
        let last = (0..rules.len()).filter(|&at| dries(&rules[at], carves)).max_by(|&a, &b| rules[a].input_max.total_cmp(&rules[b].input_max));
        last.map(|at| (tip, at))
    };
    let carved = brush.second_brush.as_ref().is_some_and(|second| second.join.combine(1.0, 1.0, 1.0) < second.join.combine(1.0, 0.0, 1.0));
    brush.mappings.iter().rposition(falls_off).map(|at| (crate::TipTarget::Primary, at))
        .or_else(|| longest(crate::TipTarget::Primary, false))
        .or_else(|| longest(crate::TipTarget::Second, true).filter(|_| carved))
}

fn get_fall_off(brush: &BrushSnapshot) -> Option<f32> {
    let falls = brush.is_stamp() && brush.shape.amplitude_law != layer_core::AmplitudeLaw::OneSided;
    let widths = |(tip, at): (_, usize)| Some(rules(brush, tip)[at].input_max).filter(|widths| *widths < NEVER_DRY).unwrap_or(0.0);
    falls.then(|| drying_rule(brush).map_or(brush.path.falloff_distance, widths))
}

fn set_fall_off(brush: &mut BrushSnapshot, value: f32) -> bool {
    let Some((tip, at)) = drying_rule(brush) else { brush.path.falloff_distance = value; return true; };
    let mut mappings = rules(brush, tip).to_vec();
    if value == 0.0 && falls_off(&mappings[at]) {
        mappings.remove(at);
    } else {
        let widths = mappings[at].input_max;
        let to = if value > 0.0 { value } else { NEVER_DRY };
        mappings[at].change_ranges(BrushSensor::StrokeDiameters, |end| if end == widths { to } else { end.max(0.0) * to / widths });
        let full = fullest_point(&mappings[at], tip == crate::TipTarget::Second);
        if value == 0.0 && full > 0.0 { mappings[at].input_min = -NEVER_DRY * full / (1.0 - full); }
    }
    if let Some(part) = part_mut(brush, tip) { part.mappings = mappings.into(); }
    true
}

const SQUASH_DIRECTIONS: [(u8, MessageId); 2] = [
    (0, MessageId::BRUSH_SETTINGS_SQUASH_ACROSS),
    (1, MessageId::BRUSH_SETTINGS_SQUASH_ALONG),
];

pub(crate) const ANGLE_FOLLOW: &str = "angle_follow";
pub(crate) const GRAIN_PLACEMENT: &str = "grain_placement";
pub(crate) const FOLLOW_START: &str = "follow_stroke_start";
const CLASSIC_COLOR_MIX: &str = "classic_second_color_mix";
const TURNED_BY_THE_STROKE: [&str; 5] = ["follow_direction", "scatter_along", "scatter_across", "shift_along", "shift_across"];
pub(crate) struct AngleFollow { pub menu: &'static str, pub stored: &'static str, pub amounts: [&'static str; 4] }
const ANGLE_FOLLOW_MENUS: [AngleFollow; 2] = [
    AngleFollow { menu: ANGLE_FOLLOW, stored: ANGLE_FOLLOW, amounts: ["follow_direction", "follow_tilt", "follow_twist", FOLLOW_START] },
    AngleFollow { menu: "second_angle_follow", stored: "second_follow",
        amounts: ["second_follow_direction", "second_follow_tilt", "second_follow_twist", "second_follow_stroke_start"] },
];
const FOLLOWS_SEVERAL: u8 = 5;

const ANGLE_FOLLOWS: [(u8, MessageId); 5] = [
    (0, MessageId::BRUSH_SETTINGS_ANGLE_FOLLOW_FIXED),
    (1, MessageId::BRUSH_SETTINGS_ANGLE_FOLLOW_STROKE),
    (STROKE_START, MessageId::BRUSH_SETTINGS_ANGLE_FOLLOW_START),
    (2, MessageId::BRUSH_SETTINGS_ANGLE_FOLLOW_TILT),
    (3, MessageId::BRUSH_SETTINGS_ANGLE_FOLLOW_TWIST),
];

const SECOND_COLOR_SOURCES: [(SecondColorSource, MessageId); 2] = [
    (SecondColorSource::ColorPanel, MessageId::BRUSH_SETTINGS_SECOND_COLOR_PANEL),
    (SecondColorSource::Brush, MessageId::BRUSH_SETTINGS_SECOND_COLOR_THIS_BRUSH),
];

const WATERCOLOR_TIPS: [(WatercolorTip, MessageId); 5] = [
    (WatercolorTip::Round, MessageId::BRUSH_SETTINGS_WATERCOLOR_TIP_POINTED_ROUND),
    (WatercolorTip::Flat, MessageId::BRUSH_SETTINGS_WATERCOLOR_TIP_FLAT),
    (WatercolorTip::Mop, MessageId::BRUSH_SETTINGS_WATERCOLOR_TIP_MOP),
    (WatercolorTip::Rigger, MessageId::BRUSH_SETTINGS_WATERCOLOR_TIP_RIGGER),
    (WatercolorTip::Filbert, MessageId::BRUSH_SETTINGS_WATERCOLOR_TIP_FILBERT),
];

pub(crate) const NOT_TAPERING: &str = "Choose a brush that tapers first";
pub(crate) const TAPERS: [(TaperMode, crate::CommandId, MessageId); 4] = [
    (TaperMode::Auto, crate::CommandId::TaperAuto, MessageId::COMMAND_TAPER_AUTO), (TaperMode::Off, crate::CommandId::TaperOff, MessageId::COMMAND_TAPER_OFF),
    (TaperMode::Fixed, crate::CommandId::TaperFixed, MessageId::COMMAND_TAPER_FIXED), (TaperMode::Proportional, crate::CommandId::TaperProportional, MessageId::COMMAND_TAPER_PROPORTIONAL),
];

const TAPER_CHOICE: ChoiceSetting = ChoiceSetting {
    id: TAPER,
    label: MessageId::TOOL_SETTING_TAPER_TYPE,
    home: SettingHome::Smoothing,
    toggle: false,
    applicable: has_taper,
    options: || TAPERS.iter().map(|(mode, _, label)| (*mode as u8, *label)).collect(),
    get: |b| b.taper.mode as u8,
    set: |b, v| TAPERS.iter().find(|taper| taper.0 as u8 == v).map(|taper| b.taper.mode = taper.0).is_some(),
};

pub(crate) const EVEN_ENDS: &str = "taper_even_ends";

pub(crate) static CHOICES: std::sync::LazyLock<Vec<ChoiceSetting>> = std::sync::LazyLock::new(|| {
    let own = || OWN_CHOICES.iter().chain(words::choices().map(|(choice, _)| choice)).chain([&TAPER_CHOICE]).chain(FIXED_CHANGES.iter().map(|change| &change.leaning));
    let second = SECOND_TIP_SETTINGS.iter().filter_map(|(id, setting)| Some(ChoiceSetting { id, home: SettingHome::SecondTip, ..*own().find(|choice| choice.id == *setting)? }));
    own().copied().chain(second).collect()
});

const OWN_CHOICES: &[ChoiceSetting] = &[
    ChoiceSetting { id: "blend_kind", label: MessageId::BRUSH_SETTINGS_BLENDER_TYPE, home: SettingHome::Blender, toggle: false, applicable: |b| b.execution == BrushExecution::Smudge,
        options: || BlenderKind::ALL.map(|kind| (kind as u8, crate::tools::preset_label(profiles::blender(kind)))).into(), get: |b| b.blender.kind as u8, set: set_blender_kind },
    ChoiceSetting { id: "liquify_mode", label: MessageId::BRUSH_SETTINGS_LIQUIFY_MODE, home: SettingHome::Liquify, toggle: false, applicable: liquifies,
        options: || profiles::LIQUIFIERS.map(|(mode, preset)| (mode as u8, crate::tools::preset_label(preset))).into(), get: |b| b.deform.mode as u8, set: set_liquify_mode },
    ChoiceSetting { id: "straight_edge", label: MessageId::BRUSH_SETTINGS_EVEN_EDGE_FADE, home: SettingHome::Tip, toggle: true, applicable: |b| draws_ink(b) || retouches(b), options: Vec::new,
        get: |b| u8::from(b.contact.is_some_and(|contact| contact.linear_edge)), set: |b, v| { b.contact.get_or_insert_default().linear_edge = v == 1; true } },
    ChoiceSetting { id: EVEN_ENDS, label: MessageId::BRUSH_SETTINGS_EVEN_ENDS, home: SettingHome::Smoothing, toggle: true, applicable: has_taper, options: Vec::new,
        get: |b| u8::from(b.fixed_auto_taper), set: |b, v| { b.fixed_auto_taper = v == 1; true } },
    ChoiceSetting { id: FOLLOW_START, label: MessageId::BRUSH_SETTINGS_ANGLE_FOLLOW_START, home: SettingHome::Tip, toggle: true, applicable: offers_stroke_start, options: Vec::new,
        get: |b| u8::from(b.shape.initial_direction), set: |b, v| { b.shape.initial_direction = v == 1; true } },
    ChoiceSetting { id: CLASSIC_COLOR_MIX, label: MessageId::BRUSH_SETTINGS_CLASSIC_COLOR_MIX, home: SettingHome::Color, toggle: true, applicable: |b| b.is_stamp() && can_paint_color(b), options: Vec::new,
        get: |b| u8::from(b.color_dynamics.classic_second_color_mix), set: |b, v| { b.color_dynamics.classic_second_color_mix = v == 1; true } },
    ChoiceSetting {
        id: SECOND_COLOR_SOURCE,
        label: MessageId::BRUSH_SETTINGS_SECOND_COLOR_SOURCE,
        home: SettingHome::Color,
        toggle: false,
        applicable: can_paint_color,
        options: || SECOND_COLOR_SOURCES.iter().map(|(source, label)| (*source as u8, *label)).collect(),
        get: |b| b.color_dynamics.secondary_color_source as u8,
        set: |b, v| SECOND_COLOR_SOURCES.iter().find(|(source, _)| *source as u8 == v)
            .map(|(source, _)| b.color_dynamics.secondary_color_source = *source)
            .is_some(),
    },
    ChoiceSetting {
        id: "blend_mode",
        label: MessageId::RESOURCES_BLEND_MODE,
        home: SettingHome::Blending,
        toggle: false,
        applicable: |b| b.is_stamp() || draws_ink(b),
        options: blend_options,
        get: |b| b.rendering.blend_mode as u8,
        set: |b, v| BrushBlendMode::from_u8(v).map(|mode| b.rendering.blend_mode = mode).is_some(),
    },
    ChoiceSetting {
        id: "overlap",
        label: MessageId::BRUSH_SETTINGS_OVERLAP,
        home: SettingHome::Blending,
        toggle: false,
        applicable: |b| b.is_stamp() || draws_ink(b) || retouches(b),
        options: || OVERLAPS.iter().map(|(rule, label)| (*rule as u8, *label)).collect(),
        get: |b| b.rendering.accumulation as u8,
        set: |b, v| match v {
            0 => { b.rendering.accumulation = BrushAccumulation::Flow; true }
            1 => { b.rendering.accumulation = BrushAccumulation::Uniform; true }
            2 => { b.rendering.accumulation = BrushAccumulation::Max; true }
            3 => { b.rendering.accumulation = BrushAccumulation::Gradual; true }
            4 => { b.rendering.accumulation = BrushAccumulation::Capped; true }
            _ => false,
        },
    },
    ChoiceSetting {
        id: PICKUP,
        label: MessageId::BRUSH_SETTINGS_PICKUP,
        home: SettingHome::Mixing,
        toggle: false,
        applicable: BrushSnapshot::is_stamp,
        options: || vec![(0, MessageId::BRUSH_SETTINGS_PICKUP_ACROSS_THE_TIP), (1, MessageId::BRUSH_SETTINGS_PICKUP_ONE_COLOR)],
        get: |b| u8::from(b.wet_mix.mix_as_one),
        set: |b, v| { b.wet_mix.mix_as_one = v == 1; v <= 1 },
    },
    ChoiceSetting {
        id: "wet_transparency",
        label: MessageId::BRUSH_SETTINGS_WET_TRANSPARENCY,
        home: SettingHome::Mixing,
        toggle: false,
        applicable: BrushSnapshot::is_stamp,
        options: || WET_TRANSPARENCIES.iter().map(|(mode, label)| (*mode as u8, *label)).collect(),
        get: |b| b.wet_mix.transparency as u8,
        set: |b, v| WET_TRANSPARENCIES.iter().find(|(mode, _)| *mode as u8 == v).map(|(mode, _)| b.wet_mix.transparency = *mode).is_some(),
    },
    ChoiceSetting {
        id: "second_mode",
        label: MessageId::BRUSH_SETTINGS_MODE,
        home: SettingHome::SecondTip,
        toggle: false,
        applicable: BrushSnapshot::is_stamp,
        options: second_mode_options,
        get: second_mode_code,
        set: set_second_mode,
    },
    ChoiceSetting {
        id: "second_follow",
        label: MessageId::BRUSH_SETTINGS_SECOND_TIP_FOLLOW,
        home: SettingHome::SecondTip,
        toggle: true,
        applicable: BrushSnapshot::is_stamp,
        options: Vec::new,
        get: |b| u8::from(b.second_brush.as_ref().is_some_and(|second| second.brush.shape.follow_direction >= 0.5)),
        set: |b, v| second_brush(b).map(|second| second.brush.shape.follow_direction = f32::from(v)).is_some(),
    },
    ChoiceSetting {
        id: SCREEN_SIZE,
        label: MessageId::BRUSH_SETTINGS_SCREEN_SIZE,
        home: SettingHome::Tip,
        toggle: true,
        applicable: BrushSnapshot::can_size_on_screen,
        options: Vec::new,
        get: |b| u8::from(b.sizes_on_screen()),
        set: |b, v| {
            let mut options = b.options.as_deref().cloned().unwrap_or_default();
            options.screen_size = v == 1;
            b.options = (b.options.is_some() && !options.is_default() || options.screen_size).then(|| Arc::new(options));
            true
        },
    },
    ChoiceSetting {
        id: ANTI_ALIASING,
        label: MessageId::BRUSH_SETTINGS_ANTI_ALIASING,
        home: SettingHome::Tip,
        toggle: false,
        applicable: |b| b.is_stamp() || crate::BrushType::of(b) == Some(crate::BrushType::Ink),
        options: || vec![(0, MessageId::BRUSH_SETTINGS_ANTI_ALIASING_NONE), (1, MessageId::BRUSH_SETTINGS_ANTI_ALIASING_WEAK),
            (2, MessageId::BRUSH_SETTINGS_ANTI_ALIASING_MEDIUM), (3, MessageId::BRUSH_SETTINGS_ANTI_ALIASING_STRONG)],
        get: |b| if b.rendering.anti_aliasing { 1 + b.rendering.anti_aliasing_strength as u8 } else { 0 },
        set: |b, v| {
            use AntiAliasingStrength::{Medium, Strong, Weak};
            let Some(strength) = [Weak, Weak, Medium, Strong].get(usize::from(v)) else { return false };
            (b.rendering.anti_aliasing, b.rendering.anti_aliasing_strength) = (v > 0, *strength);
            true
        },
    },
    ChoiceSetting {
        id: "watercolor_tip",
        label: MessageId::BRUSH_SETTINGS_WATERCOLOR_TIP,
        home: SettingHome::Tip,
        toggle: false,
        applicable: |b| b.execution == BrushExecution::Watercolor,
        options: || WATERCOLOR_TIPS.iter().map(|(tip, label)| (*tip as u8, *label)).collect(),
        get: |b| b.shape.watercolor_tip as u8,
        set: |b, v| WATERCOLOR_TIPS.iter().find(|(tip, _)| *tip as u8 == v).map(|(tip, _)| b.shape.watercolor_tip = *tip).is_some(),
    },
    ChoiceSetting {
        id: "squash_direction",
        label: MessageId::BRUSH_SETTINGS_SQUASH_DIRECTION,
        home: SettingHome::Tip,
        toggle: false,
        applicable: |_| true,
        options: || SQUASH_DIRECTIONS.to_vec(),
        get: |b| u8::from(b.aspect < 1.0),
        set: |b, v| match v {
            0 => {
                if b.aspect < 1.0 {
                    b.aspect = (1.0 / b.aspect).clamp(0.02, 50.0);
                }
                true
            }
            1 => {
                if b.aspect > 1.0 {
                    b.aspect = (1.0 / b.aspect).clamp(0.02, 50.0);
                }
                true
            }
            _ => false,
        },
    },
    ChoiceSetting {
        id: "angle_follow",
        label: MessageId::BRUSH_SETTINGS_ANGLE_FOLLOW,
        home: SettingHome::Tip,
        toggle: false,
        applicable: |_| true,
        options: || ANGLE_FOLLOWS.to_vec(),
        get: get_angle_follow,
        set: set_angle_follow,
    },
    ChoiceSetting {
        id: "scatter_radial",
        label: MessageId::BRUSH_SETTINGS_SCATTER_RADIAL,
        home: SettingHome::Stroke,
        toggle: true,
        applicable: BrushSnapshot::is_stamp,
        options: Vec::new,
        get: |b| u8::from(b.path.scatter_radial),
        set: |b, v| { b.path.scatter_radial = v == 1; true },
    },
    ChoiceSetting {
        id: "grain_placement",
        label: MessageId::BRUSH_SETTINGS_TEXTURE_APPLY,
        home: SettingHome::Texture,
        toggle: false,
        applicable: textured,
        options: || GRAIN_PLACEMENTS.iter().map(|(placement, label)| (*placement as u8, *label)).collect(),
        get: |b| b.grain.as_ref().map_or(0, |g| g.placement as u8),
        set: |b, v| GRAIN_PLACEMENTS.iter().find(|(p, _)| *p as u8 == v).zip(b.grain.as_mut()).map(|((p, _), g)| g.placement = *p).is_some(),
    },
    ChoiceSetting {
        id: "grain_mode",
        label: MessageId::BRUSH_SETTINGS_TEXTURE_MODE,
        home: SettingHome::Texture,
        toggle: false,
        applicable: textured,
        options: || GRAIN_MODES.iter().map(|(mode, label)| (*mode as u8, *label)).collect(),
        get: |b| b.grain.as_ref().map_or(0, |g| g.mode as u8),
        set: |b, v| GrainBlendMode::from_u8(v).zip(b.grain.as_mut()).map(|(m, g)| g.mode = m).is_some(),
    },
    ChoiceSetting {
        id: "grain_invert",
        label: MessageId::BRUSH_SETTINGS_TEXTURE_INVERT,
        home: SettingHome::Texture,
        toggle: true,
        applicable: textured,
        options: Vec::new,
        get: |b| b.grain.as_ref().map_or(0, |g| u8::from(g.invert)),
        set: |b, v| b.grain.as_mut().map(|g| g.invert = v == 1).is_some(),
    },
    ChoiceSetting {
        id: "grain_new_position",
        label: MessageId::BRUSH_SETTINGS_TEXTURE_NEW_POSITION,
        home: SettingHome::Texture,
        toggle: true,
        applicable: textured,
        options: Vec::new,
        get: |b| b.grain.as_ref().map_or(0, |g| u8::from(g.offset_jitter)),
        set: |b, v| b.grain.as_mut().map(|g| g.offset_jitter = v == 1).is_some(),
    },
    ChoiceSetting {
        id: "grain_keep_size",
        label: MessageId::BRUSH_SETTINGS_TEXTURE_KEEP_SIZE,
        home: SettingHome::Texture,
        toggle: true,
        applicable: textured,
        options: Vec::new,
        get: |b| b.grain.as_ref().map_or(0, |g| u8::from(g.tilt_size_compression)),
        set: |b, v| b.grain.as_mut().map(|g| g.tilt_size_compression = v == 1).is_some(),
    },
    ChoiceSetting { id: "grain_start_at_stroke_start", label: MessageId::BRUSH_SETTINGS_TEXTURE_START_AT_STROKE_START, home: SettingHome::Texture, toggle: true, applicable: textured, options: Vec::new, get: |b| b.grain.as_ref().map_or(0, |g| u8::from(g.start_at_stroke_start)), set: |b, v| b.grain.as_mut().map(|g| g.start_at_stroke_start = v == 1).is_some() },
    ChoiceSetting { id: "grain_repeat_across", label: MessageId::BRUSH_SETTINGS_TEXTURE_REPEAT_ACROSS, home: SettingHome::Texture, toggle: true, applicable: textured, options: Vec::new, get: |b| b.grain.as_ref().map_or(0, |g| u8::from(g.repeat_across)), set: |b, v| b.grain.as_mut().map(|g| g.repeat_across = v == 1).is_some() },
    ChoiceSetting { id: "grain_gaps_stay_empty", label: MessageId::BRUSH_SETTINGS_TEXTURE_GAPS_STAY_EMPTY, home: SettingHome::Texture, toggle: true, applicable: textured, options: Vec::new, get: |b| b.grain.as_ref().map_or(0, |g| u8::from(g.gaps_stay_empty)), set: |b, v| b.grain.as_mut().map(|g| g.gaps_stay_empty = v == 1).is_some() },
];

const LAYOUT: &[(&str, bool)] = &[
    ("flow", true), ("strength", true), ("watercolor_strength", true), ("spacing", true), ("spacing_jitter", true), ("scatter_across", true), ("scatter_along", true), ("spacing_offset_px", false), ("shift_across", false), ("shift_along", false), ("count", false), ("count_jitter", false),
    ("scatter_bias", false), ("timed_emission", false), ("falloff_distance", false), ("scatter_radial", false), ("run_out", false), ("tight_spacing", false),
    ("tip_picture_colors", true), ("watercolor_tip", true), ("size", true), (SCREEN_SIZE, true), (THINNEST_LINE, false), ("angle_follow", true), ("follow_direction", false), ("follow_tilt", false), ("follow_twist", false), (FOLLOW_START, false),
    ("hardness", true), ("straight_edge", false), (ANTI_ALIASING, true), ("roundness", true), ("squash_direction", false), ("angle", true),
    ("size_jitter", true), ("rotation_jitter", true), ("flip_x", false), ("flip_y", false), ("tilt_gradation", false),
    ("height_jitter", false), ("width_jitter", false), ("min_size", false), ("max_size", false), ("older_tip_filter", false),
    ("streak_strength", false), ("streak_count", false), ("tip_image_1", false), ("watercolor_ridge", false), ("point_softness", false),
    ("texture_picture_colors", true), ("grain_placement", true), ("grain_mode", true), ("grain_depth", true), ("grain_fill_gaps", true), ("grain_interior_streaks", true),
    ("grain_edge_softness", true), ("grain_contact_rim_relief", true), ("grain_paper_tooth", true), ("grain_texture_width", true),
    ("grain_spread_with_pressure", false), ("grain_repeat_length", true), ("grain_scale", true), ("grain_contrast", true), ("grain_brightness", false),
    ("grain_contact_gain", false), ("grain_contact_contrast", false), ("grain_contact_rim_fade", false), ("grain_depth@random", false),
    ("grain_gaps_stay_empty", false), ("grain_rotation", false), ("grain_invert", false), ("grain_start_at_stroke_start", false),
    ("grain_repeat_across", false), ("grain_new_position", false), ("grain_grows", false), ("grain_turns", false), ("grain_keep_size", false),
    ("grain_depth_min", false), ("grain_depth_jitter", false), ("grain_movement", false), ("grain_zoom", false), ("grain_with_screen", false), ("sharp_grain", false),
    ("second_mode", true), ("second_strength", true), ("second_flow", true), ("second_size", true), ("second_spacing", true),
    ("second_scatter_across", true), ("second_rotation_jitter", true), ("second_hardness", true),
    ("second_overlap", false), ("second_angle_follow", false), ("second_follow_direction", false), ("second_follow_tilt", false),
    ("second_follow_twist", false), ("second_follow_stroke_start", false), ("second_size_offset", false), ("second_scatter_along", false), ("second_size_jitter", false),
    ("second_spacing_jitter", false), ("second_angle", false), ("second_roundness", false), ("second_squash_direction", false), ("second_count", false),
    ("second_count_jitter", false), ("second_scatter_bias", false), ("second_scatter_radial", false), ("second_flip_x", false),
    ("second_flip_y", false), ("second_tilt_gradation", false), ("second_tip_image_1", false),
    (SECOND_COLOR_SOURCE, true), ("secondary_color", true), ("stamp_hue_jitter", true), ("stamp_saturation_jitter", true),
    ("stamp_lightness_jitter", true), ("stamp_secondary_jitter", true), ("hue_shift", false), ("saturation_shift", false), ("lightness_shift", false),
    ("second_color_mix", false), (CLASSIC_COLOR_MIX, false), ("stroke_hue_jitter", false), ("stroke_saturation_jitter", false),
    ("stroke_lightness_jitter", false), ("stroke_secondary_jitter", false), ("stamp_darkness_jitter", false), ("stroke_darkness_jitter", false),
    ("blend_mode", true), ("overlap", true), ("opacity", true), ("stamp_opacity", false), ("opacity@random", true), ("flow@random", true), ("wet_edge", true), ("burnt_edge", true),
    ("alpha_threshold", false), ("alpha_cutoff_mode", false), ("min_opacity", false), ("max_opacity", false), ("bleed_by_pressure", false),
    ("burnt_edge_blend", false), ("light_blending", false), ("recursive_mixing", false),
    (PICKUP, true), (COLOR_MIXING, true), ("paint", true), ("pull", true), ("persistence", true), ("dilution", true), ("charge", true), ("charge_depletion", true),
    ("wet_transparency", false), ("attack", false), ("blur", false), ("wetness_jitter", false), ("over_paint", false), ("average_pickup", false),
    (TAPER, false), (TAPER_START, true), (TAPER_END, true), ("taper_pointiness", true), (EVEN_ENDS, false), ("smoothing_strength", true), ("corner_sharpness", true), ("pressure_smoothing", true),
    ("motion_filter", false), ("motion_filter_expression", false), ("stabilization", false), ("taper_by_length", false),
    ("pen_taper_start", false), ("pen_taper_end", false), ("pen_taper_size", false), ("pen_taper_opacity", false), ("pen_taper_shape", false),
    ("taper_pressure", false), ("touch_taper_start", false), ("touch_taper_end", false), ("touch_taper_size", false),
    ("touch_taper_opacity", false), ("touch_taper_shape", false), ("taper_while_drawing", false),
    ("pressure_lag", true), ("finger_pressure", true), ("finger_pressure_erasing", true), ("tilt_start", true),
];

pub(crate) fn position(id: &str) -> usize {
    let id = tip_image_of(id).and_then(|(tip, _)| on_tip(tip, TIP_IMAGE_SETTINGS[0])).unwrap_or(id);
    let place = |id: &str| LAYOUT.iter().position(|(listed, _)| *listed == id);
    place(id).unwrap_or_else(|| LAYOUT.len() + own_setting(id).and_then(|own| place(row(own))).unwrap_or(0))
}

pub(crate) fn choice_basic(id: &str) -> bool {
    id == TAPER || LAYOUT.iter().any(|&(listed, first)| listed == id && first)
}

pub(crate) fn choice_in_use(id: &str, brush: &BrushSnapshot) -> bool {
    if let Some(own) = own_setting(id).and_then(choice) { return of_second_tip(brush, |second| own.value(second) != own.value(&no_second_tip(brush).brush)) == Some(true); }
    match id {
        SECOND_COLOR_SOURCE => brush.color_dynamics.secondary_color_source != SecondColorSource::ColorPanel || brush.uses_second_color(),
        TAPER => brush.taper.mode != TaperMode::Off,
        EVEN_ENDS => brush.fixed_auto_taper && brush.taper.mode == TaperMode::Auto,
        COLOR_MIXING => brush.wet_mix.mix_space != ColorMixSpace::LinearRgb,
        ANTI_ALIASING => choice(id).is_some_and(|c| c.value(brush) != 1),
        "overlap" if !brush.is_stamp() => brush.rendering.accumulation != BrushAccumulation::Uniform,
        "squash_direction" => (brush.aspect - 1.0).abs() > 1e-4,
        FOLLOW_START => brush.shape.initial_direction && get_angle_follow(brush) != STROKE_START,
        _ => choice(id).is_some_and(|c| f32::from(c.value(brush)) != words::plain(id).unwrap_or(0.0)),
    }
}

pub(crate) fn retired(id: &str) -> bool {
    matches!(id, "edge_width" | "wet_flow" | "dry_flow" | "distance" | "bristle_load" | "bristle_scale" | "pressure_refill")
}

pub(crate) fn supersedes(id: &str) -> Option<&'static str> {
    match id {
        "watercolor_strength" => Some("paint"),
        "paint" => Some("watercolor_strength"),
        "hardness" => Some("watercolor_edge_softness"),
        "watercolor_edge_softness" => Some("hardness"),
        "watercolor_character_scale" => Some("watercolor_character"),
        "watercolor_flow" => Some("flow"),
        "detail" => Some("spread"),
        _ => None,
    }
}

pub(crate) fn editor_only(id: &str) -> bool {
    let row_id = row(id);
    DEFINITIONS.iter().any(|d| (d.id == id || row(d.id) == row_id) && d.editor_only)
}

pub(crate) fn is_basic(id: &str, preset: u32, brush: &BrushSnapshot) -> bool {
    let listed = |id: &str| LAYOUT.iter().find(|(listed, _)| *listed == id);
    let first = listed(id).map_or_else(|| matches!(
        id,
        "thickness" | "fade_steps" | "material_hardness" | "edge_roughness" | "edge_size"
            | "blend_rate" | "water_load" | "watercolor_character_scale" | "watercolor_edge_softness" | "watercolor_capacity"
            | "drying_time" | "distortion" | "momentum" | "liquify_amount"
    ), |&(_, first)| first && match id {
        "grain_contrast" => !brush.grain.as_ref().is_some_and(layer_core::BrushGrain::is_contact),
        "pressure_smoothing" => brush.stabilization.filter == layer_core::InputFilter::Ordered,
        _ => true,
    });
    first && !stays_folded(id, brush) || profiles::control_profile(preset, brush).primary_rank(id).is_some()
}

pub(crate) fn stays_folded(id: &str, brush: &BrushSnapshot) -> bool {
    match id {
        "grain_contact_gain" | "grain_contact_contrast" | "grain_contact_rim_fade" | "streak_count" | "watercolor_ridge" | "point_softness"
        | "point_corner" | "point_shift" | POINT_SHAPE | "blend_kind" | "liquify_mode" | "streak_fineness" | "blend_lift" | "blend_pressure" | "blend_contact_softness" | "blend_rim"
        | "straight_edge" | "streak_strength" | "edge_scale_px" | "ink_depletion" | "paper_pressure" | "watercolor_flow" | "watercolor_pull_scale" => true,
        "edge_roughness" => !has_relative_blots(brush),
        "blend_mode" | "overlap" => !brush.is_stamp(),
        "opacity" | "spacing" | "size_jitter" | "rotation_jitter" => is_wash(brush),
        _ => tip_image_of(id).is_some(),
    }
}

fn shown_only_while_set(id: &str) -> bool { matches!(tip_of(id).1, "grain_grows" | "grain_keep_size") }

pub(crate) fn comes_and_goes(id: &str) -> bool { shown_only_while_set(id) || id == "fade_steps" || words::is_word(id) }

pub(crate) fn switched_on(id: &str, stored: bool) -> bool { stored != (tip_of(id).1 == "grain_keep_size") }

pub(crate) fn in_use(brush: &BrushSnapshot) -> std::collections::BTreeSet<&'static str> {
    DEFINITIONS.iter().filter(|d| is_in_use(d.id, brush)).map(|d| row(d.id))
        .chain(CHOICES.iter().filter(|c| supports(brush, c.id) && choice_in_use(c.id, brush)).map(|c| c.id))
        .chain(answers(brush).map(|(id, _)| id))
        .filter(|id| words::is_row(id))
        .collect()
}

pub(crate) fn answers(brush: &BrushSnapshot) -> impl Iterator<Item = (&'static str, &BrushMapping)> {
    let second = |rule: &BrushMapping| dynamics_on(crate::TipTarget::Second).iter().find(|row| row.1 == rule.target).map(|row| row.0);
    brush.mappings.iter().filter_map(|rule| Some((crate::brush_settings::target_setting(rule.target)?, rule)))
        .chain(rules(brush, crate::TipTarget::Second).iter().filter_map(move |rule| Some((second(rule)?, rule))))
}

pub(crate) struct Offers<'a> {
    preset: u32,
    brush: &'a BrushSnapshot,
    words: words::Shown<'a>,
    second: std::cell::OnceCell<Option<Box<Offers<'a>>>>,
}

impl<'a> Offers<'a> {
    pub fn of(preset: u32, brush: &'a BrushSnapshot) -> Self { Self { preset, brush, words: words::Shown::on(brush), second: Default::default() } }

    pub fn has(&self, id: &str) -> bool {
        use DefaultBrushPreset::{Airbrush, FineDaggerAirbrush};
        if let Some(own) = own_setting(id) {
            let second = self.second.get_or_init(|| part(self.brush, crate::TipTarget::Second).map(|second| Box::new(Self::of(self.preset, second))));
            return second.as_ref().is_some_and(|second| second.has(own));
        }
        let brush = self.brush;
        let in_effect = || if choice(id).is_some() { choice_in_use(id, brush) } else { is_in_use(id, brush) };
        if let Some(shown) = self.words.has(id) { return shown; }
        if self.words.leaves_idle(id) { return in_effect(); }
        match id {
            "fade_steps" => brush.senses(BrushSensor::FadeSteps),
            ANTI_ALIASING => in_effect() || !brush.moves_paint_only() && !matches!(crate::tools::preset(self.preset), Ok(Airbrush | FineDaggerAirbrush)),
            PICKUP => color_mixing_in_settings_for(self.preset, brush),
            id if shown_only_while_set(id) => in_effect(),
            _ => true,
        }
    }
}

pub(crate) fn is_in_use(id: &str, brush: &BrushSnapshot) -> bool {
    if let Some(own) = own_setting(id) { return of_second_tip(brush, |second| is_in_use(own, second) && value(second, own) != value(&no_second_tip(brush).brush, own)) == Some(true); }
    let stored = stored(id, brush);
    let Some(definition) = definition(stored) else { return false };
    let Some(current) = definition.get(brush).filter(|_| reads(brush, stored)) else { return false };
    if let Some(menu) = angle_follow_of(stored).and_then(|follow| choice(follow.menu)) && current == 1.0 && menu.value(brush) != FOLLOWS_SEVERAL { return false; }
    match words::neutral(definition, brush) {
        Some(neutral) => (current - neutral).abs() > 1e-4,
        None => !stays_folded(id, brush),
    }
}

pub(crate) fn grain_choice_note(id: &str, brush: &BrushSnapshot) -> Option<MessageId> {
    use layer_core::StampGrainRestriction as R;
    let grain = brush.grain.as_ref()?;
    let eg = brush.stamp_grain_eligibility();
    match id {
        "grain_mode" => match eg.restriction {
            Some(R::ContactNeedsDab) => Some(MessageId::TOOL_SETTING_ABOUT_GRAIN_CONTACT_NEEDS_DAB),
            Some(R::ContactNeedsNative) => Some(MessageId::TOOL_SETTING_ABOUT_GRAIN_CONTACT_UNAVAILABLE),
            Some(R::OrderedModeNeedsNonFollows) => Some(MessageId::TOOL_SETTING_ABOUT_GRAIN_MODE_NEEDS_NON_FOLLOWS),
            _ if !eg.native && grain.is_contact() => Some(MessageId::TOOL_SETTING_ABOUT_GRAIN_CONTACT_UNAVAILABLE),
            _ => None,
        },
        "grain_placement" if !eg.native => Some(MessageId::TOOL_SETTING_ABOUT_GRAIN_FOLLOWS_STROKE_UNAVAILABLE),
        _ => None,
    }
}

pub(crate) fn paper_tooth_fallback(localizer: &Localizer) -> Arc<str> {
    let mut args = crate::localization::FluentArgs::new();
    args.set("fallback", localizer.text(MessageId::RESOURCES_PAPER_DRAWING_PAPER).to_string());
    localizer.format(MessageId::TOOL_SETTING_ABOUT_GRAIN_PAPER_TOOTH_FALLBACK, &args).into()
}

pub(crate) fn own_label(id: &str, label: MessageId, localizer: &Localizer) -> Arc<str> {
    let Some((_, index)) = tip_image_of(id) else {
        let name = localizer.text(label);
        return words::own_label(id, &name, localizer).unwrap_or(name);
    };
    let mut args = crate::localization::FluentArgs::new();
    args.set("number", index + 1);
    localizer.format(label, &args).into()
}

fn with_tip(id: &str, label: MessageId, second: MessageId, localizer: &Localizer) -> Arc<str> {
    let own = own_label(id, label, localizer);
    let changed = fixed_change(tip_of(id).1).and_then(|change| definition(change.setting));
    let own = changed.map_or(own.clone(), |setting| words::grouped(&localizer.text(setting.label), &own, localizer));
    if !is_second_tip_setting(id) { return own; }
    let mut args = crate::localization::FluentArgs::new();
    args.set("name", own.to_string());
    localizer.format(second, &args).into()
}

pub(crate) fn named(id: &str, label: MessageId, localizer: &Localizer) -> Arc<str> {
    with_tip(id, label, MessageId::BRUSH_SETTINGS_SECOND_TIP_SETTING, localizer)
}

pub(crate) fn short_name(id: &str, label: MessageId, localizer: &Localizer) -> Arc<str> {
    with_tip(id, label, MessageId::BRUSH_SETTINGS_SECOND_TIP_SETTING_SHORT, localizer)
}

#[derive(Clone, Copy)]
pub(crate) enum Blocked {
    Says(MessageId),
    Is(MessageId, MessageId),
    IsNot(MessageId, MessageId),
    Above(MessageId, &'static str),
    Below(MessageId, &'static str),
    EitherAbove(MessageId, MessageId),
    SetBy(crate::PenInput),
    ByPen(crate::PenInput, MessageId),
}

impl Blocked {
    pub(crate) fn text(self, localizer: &Localizer) -> Arc<str> {
        let filled = |message, values: &[(&'static str, &str)]| {
            let mut args = crate::localization::FluentArgs::new();
            for &(name, value) in values { args.set(name, value.to_string()); }
            localizer.format(message, &args).into()
        };
        let text = |id| localizer.text(id);
        match self {
            Self::Says(message) => text(message),
            Self::Is(menu, choice) => filled(MessageId::BRUSH_SETTINGS_WORKS_WHEN_IS, &[("menu", &text(menu)), ("choice", &text(choice))]),
            Self::IsNot(menu, choice) => filled(MessageId::BRUSH_SETTINGS_WORKS_WHEN_IS_NOT, &[("menu", &text(menu)), ("choice", &text(choice))]),
            Self::Above(setting, value) => filled(MessageId::BRUSH_SETTINGS_WORKS_WHEN_ABOVE, &[("setting", &text(setting)), ("value", value)]),
            Self::Below(setting, value) => filled(MessageId::BRUSH_SETTINGS_WORKS_WHEN_BELOW, &[("setting", &text(setting)), ("value", value)]),
            Self::EitherAbove(first, second) => filled(MessageId::BRUSH_SETTINGS_WORKS_WHEN_EITHER, &[("first", &text(first)), ("second", &text(second))]),
            Self::SetBy(input) => filled(MessageId::BRUSH_SETTINGS_SET_BY_PEN, &[("input", &text(input.label()))]),
            Self::ByPen(input, setting) => filled(MessageId::BRUSH_SETTINGS_WORKS_WHEN_PEN_CHANGES, &[("input", &text(input.label())), ("setting", &text(setting))]),
        }
    }
}

fn replaced_by_pen(id: &str, brush: &BrushSnapshot) -> Option<Blocked> {
    brush.mappings.iter().take(layer_core::MAX_BRUSH_MAPPINGS)
        .find(|m| m.combine == BrushCombine::Replace && m.when().is_empty() && !m.is_starting_value() && crate::brush_settings::target_setting(m.target) == Some(id))
        .map(|m| if m.is_constant() { Blocked::Says(MessageId::BRUSH_SETTINGS_PEN_FIXED_BY_BRUSH) } else { Blocked::SetBy(crate::PenInput::of(m.sensor)) })
}

fn fixed_blocked(change: &FixedChange, id: &str, brush: &BrushSnapshot) -> Option<Blocked> {
    match fixed_rule(brush, change.target) {
        Some(rule) if !can_change(rule) => Some(Blocked::Says(MessageId::BRUSH_SETTINGS_PEN_FIXED_BY_BRUSH)),
        Some(rule) if rule.output_bias != unchanged(change.target) => None,
        _ => (id == change.leaning.id).then_some(Blocked::Says(MessageId::BRUSH_SETTINGS_PEN_NEEDS_FIXED_CHANGE)),
    }
}

fn is_round(brush: &BrushSnapshot) -> bool { (brush.aspect - 1.0).abs() <= 1e-6 }

pub(crate) fn set_by_pen(id: &str, brush: &BrushSnapshot) -> bool { replaced_by_pen(id, brush).is_some() }

fn senses(id: &str, brush: &BrushSnapshot) -> bool { !crate::brush_settings::pen_inputs(brush, id).is_empty() }

pub(crate) fn blocked(id: &str, brush: &BrushSnapshot) -> Option<Blocked> {
    use Blocked::*;
    if let Some(part) = words::part_of(id) { return part.blocked(id, brush); }
    if let Some(own) = own_setting(id) { return of_second_tip(brush, |second| blocked(own, second)).flatten(); }
    if let Some(reason) = replaced_by_pen(id, brush) { return Some(reason); }
    if id == "squash_direction" { return is_round(brush).then(|| Below(if is_rectangular(brush) { MessageId::BRUSH_SETTINGS_THICKNESS } else { MessageId::BRUSH_SETTINGS_ROUNDNESS }, "100 %")); }
    if id == TAPER { return taper_blocked(brush); }
    if id == EVEN_ENDS { return taper_blocked(brush).or_else(|| (brush.taper.mode != TaperMode::Auto).then_some(Is(MessageId::TOOL_SETTING_TAPER_TYPE, MessageId::COMMAND_TAPER_AUTO))); }
    if let Some(contact) = brush.contact {
        let round = MessageId::BRUSH_SETTINGS_TIP_SHAPE_ROUND;
        match id {
            "streak_count" if contact.fiber_strength <= 0.0 =>
                return Some(Above(if is_wash(brush) { MessageId::TOOL_SETTING_WATERCOLOR_CHARACTER } else { MessageId::TOOL_SETTING_STREAK_STRENGTH }, "0 %")),
            "edge_scale_px" if contact.edge_roughness <= 0.0 => return Some(Above(MessageId::TOOL_SETTING_BLOTS, "0 %")),
            "point_shift" if contact.dry.is_some_and(|dry| dry.corner > 0.0) => return Some(Says(MessageId::BRUSH_SETTINGS_WORKS_WITHOUT_POINT_CORNERS)),
            "straight_edge" if contact.rectangular => return Some(Is(MessageId::BRUSH_SETTINGS_TIP_SHAPE, round)),
            "paper_pressure" if contact.paper <= 0.0 && contact.dry.is_none() => return Some(Above(MessageId::TOOL_SETTING_GRAIN_DEPTH, "0 %")),
            "angle" | "rotation_jitter" if is_wash(brush) && !chisel(brush) => return Some(Says(MessageId::BRUSH_SETTINGS_WORKS_WITH_FLAT_TIPS)),
            _ => {}
        }
    }
    if id == "streak_fineness" && brush.blender.character <= 0.0 && !(brush.blender.kind == BlenderKind::Knife && brush.grain.is_some()) {
        return Some(Above(MessageId::TOOL_SETTING_STREAKS, "0 %"));
    }
    if id == "straight_edge" && brush.hardness >= 1.0 { return Some(Below(MessageId::TOOL_SETTING_HARDNESS, "100 %")); }
    if !brush.is_stamp() { return blocked_texture(id, brush); }
    let zero = |id: &str| value(brush, id).is_none_or(|value| value <= 0.0) && !senses(id, brush);
    match id {
        "hardness" if brush.tip != BrushTip::AnalyticEllipse => Some(Is(MessageId::BRUSH_SETTINGS_TIP_SHAPE, MessageId::BRUSH_SETTINGS_TIP_SHAPE_ROUND)),
        "flip_x" | "flip_y" if brush.tip == BrushTip::AnalyticEllipse => Some(IsNot(MessageId::BRUSH_SETTINGS_TIP_SHAPE, MessageId::BRUSH_SETTINGS_TIP_SHAPE_ROUND)),
        "count_jitter" if brush.shape.count <= 1 && !senses("count", brush) => Some(Above(MessageId::BRUSH_SETTINGS_COUNT, "1")),
        "scatter_bias" | "scatter_radial" if zero("scatter_across") && zero("scatter_along") =>
            Some(EitherAbove(MessageId::BRUSH_SETTINGS_SCATTER_ACROSS, MessageId::BRUSH_SETTINGS_SCATTER_ALONG)),
        FOLLOW_START if TURNED_BY_THE_STROKE.iter().all(|id| value(brush, id) == Some(0.0) && !senses(id, brush)) => Some(Says(MessageId::BRUSH_SETTINGS_WORKS_WHEN_TURNED_BY_THE_STROKE)),
        CLASSIC_COLOR_MIX if ["stamp_secondary_jitter", "stroke_secondary_jitter", "second_color_mix"].iter().all(|id| zero(id)) =>
            Some(EitherAbove(MessageId::BRUSH_SETTINGS_SECOND_COLOR_AMOUNT, MessageId::BRUSH_SETTINGS_STAMP_SECONDARY_VARIATION)),
        "wet_edge" | "burnt_edge" if brush.mixes_stamp_paint() && !brush.wet_mix.in_effect().lays_paint() => Some(match brush.wet_mix.in_effect() {
            mix if mix.transparency != WetTransparency::Fill => Is(MessageId::BRUSH_SETTINGS_WET_TRANSPARENCY, MessageId::BRUSH_SETTINGS_WET_TRANSPARENCY_FILL),
            mix if !mix.mix_as_one && mix.charge <= 0.0 => Above(MessageId::TOOL_SETTING_CHARGE, "0 %"),
            _ => Below(MessageId::TOOL_SETTING_DILUTION, "100 %"),
        }),
        "wet_transparency" | "blur" | "over_paint" | "average_pickup" if brush.wet_mix.mix_as_one =>
            Some(Is(MessageId::BRUSH_SETTINGS_PICKUP, MessageId::BRUSH_SETTINGS_PICKUP_ACROSS_THE_TIP)),
        PICKUP | COLOR_MIXING | "wet_transparency" | "charge_depletion" | "blur" | "wetness_jitter" | "over_paint" | "average_pickup"
            if !brush.mixes_stamp_paint() => Some(EitherAbove(MessageId::TOOL_SETTING_PULL, MessageId::TOOL_SETTING_DILUTION)),
        _ => words::blocked(id, brush).or_else(|| blocked_texture(id, brush)),
    }
}

pub(crate) fn picture_colors_blocked(target: crate::PictureColorTarget, brush: &BrushSnapshot) -> Option<Blocked> {
    use Blocked::*;
    if !brush.is_stamp() || layer_core::recipe::is_procreate(brush) {
        return Some(Is(MessageId::BRUSH_SETTINGS_TYPE, MessageId::BRUSH_SETTINGS_TYPE_STAMP));
    }
    if brush.mixes_stamp_paint()
        || [BrushTarget::Pull, BrushTarget::Deposit, BrushTarget::Dilution]
            .into_iter()
            .any(|t| brush.changes(t))
    {
        return Some(Says(MessageId::BRUSH_SETTINGS_WORKS_WITHOUT_MIXING));
    }
    if brush.second_color.is_some() {
        return Some(IsNot(MessageId::BRUSH_SETTINGS_MODE, MessageId::BRUSH_SETTINGS_SECOND_TIP_TWO_COLORS));
    }
    if brush.stabilization.filter == layer_core::InputFilter::Ordered {
        return Some(Says(MessageId::BRUSH_SETTINGS_PICTURE_COLORS_UNUSABLE));
    }
    if target == crate::PictureColorTarget::Texture {
        if brush.has_colored_tip() {
            return Some(Says(MessageId::BRUSH_SETTINGS_WORKS_WITHOUT_COLORED_TIP));
        }
        let eligibility = brush.stamp_grain_eligibility();
        if !eligibility.follows_stroke() {
            return Some(match eligibility.restriction {
                Some(layer_core::StampGrainRestriction::OrderedModeNeedsNonFollows) => {
                    Says(MessageId::TOOL_SETTING_ABOUT_GRAIN_MODE_NEEDS_NON_FOLLOWS)
                }
                _ => Is(MessageId::BRUSH_SETTINGS_TEXTURE_APPLY, MessageId::BRUSH_SETTINGS_TEXTURE_FOLLOWS_STROKE),
            });
        }
    }
    None
}

fn has_taper(brush: &BrushSnapshot) -> bool { can_taper(brush) || taper_blocked(brush).is_some() }

pub(crate) fn taper_blocked(brush: &BrushSnapshot) -> Option<Blocked> {
    if can_taper(brush) || brush.execution != BrushExecution::Dry || imported_stamp(brush) { return None; }
    if brush.mixes_stamp_paint() { return Some(Blocked::Says(MessageId::BRUSH_SETTINGS_WORKS_WITHOUT_MIXING)); }
    if brush.rendering.blend_mode != BrushBlendMode::Normal && (brush.is_stamp() || brush.rendering.blend_mode != BrushBlendMode::Multiply) {
        return Some(Blocked::Is(MessageId::RESOURCES_BLEND_MODE, MessageId::RESOURCES_BLEND_NORMAL));
    }
    can_taper(&BrushSnapshot { mappings: [BrushMapping::pressure_size()].into(), ..brush.clone() })
        .then_some(Blocked::Says(MessageId::BRUSH_SETTINGS_WORKS_WITH_PRESSURE_SIZE))
}

fn blocked_texture(id: &str, brush: &BrushSnapshot) -> Option<Blocked> {
    use Blocked::*;
    use layer_core::StampGrainRestriction as R;
    let grain = brush.grain.as_ref()?;
    let eg = brush.stamp_grain_eligibility();
    let (mode, placement) = (MessageId::BRUSH_SETTINGS_TEXTURE_MODE, MessageId::BRUSH_SETTINGS_TEXTURE_APPLY);
    let (contact, follows) = (MessageId::BRUSH_SETTINGS_TEXTURE_CONTACT, MessageId::BRUSH_SETTINGS_TEXTURE_FOLLOWS_STROKE);
    let ordered = eg.restriction == Some(R::OrderedModeNeedsNonFollows);
    match id {
        "grain_depth" | "grain_depth@random" => if grain.is_contact() { Some(IsNot(mode, contact)) } else { ordered.then_some(IsNot(placement, follows)) },
        "grain_fill_gaps" | "grain_edge_softness" | "grain_gaps_stay_empty" | "grain_paper_tooth" | "grain_interior_streaks"
        | "grain_contact_gain" | "grain_contact_contrast" | "grain_contact_rim_relief" | "grain_contact_rim_fade" => if eg.contact {
            (id == "grain_interior_streaks" && !eg.ceiling_rule).then(|| IsNot(MessageId::BRUSH_SETTINGS_OVERLAP,
                OVERLAPS.iter().find(|(overlap, _)| *overlap == brush.rendering.accumulation).map_or(MessageId::BRUSH_SETTINGS_OVERLAP_MAXIMUM, |(_, label)| *label)))
        } else if !eg.native {
            Some(Says(MessageId::TOOL_SETTING_ABOUT_GRAIN_CONTACT_UNAVAILABLE))
        } else if grain.is_contact() {
            Some(IsNot(placement, MessageId::BRUSH_SETTINGS_TEXTURE_WHOLE_STROKE))
        } else {
            Some(Is(mode, contact))
        },
        "grain_texture_width" | "grain_spread_with_pressure" | "grain_repeat_length" | "grain_start_at_stroke_start" | "grain_repeat_across" =>
            (!eg.follows_stroke()).then_some(if ordered { Says(MessageId::TOOL_SETTING_ABOUT_GRAIN_MODE_NEEDS_NON_FOLLOWS) } else { Is(placement, follows) }),
        "grain_scale" | "grain_rotation" | "grain_new_position" => (eg.follows_stroke() || ordered).then_some(IsNot(placement, follows)),
        "grain_turns" | "grain_grows" | "grain_keep_size" =>
            (grain.placement != GrainPlacement::Moving).then_some(Is(placement, MessageId::BRUSH_SETTINGS_TEXTURE_MOVING)),
        _ => None,
    }
}

pub(crate) fn choice(id: &str) -> Option<&'static ChoiceSetting> {
    static BY_ID: std::sync::LazyLock<HashMap<&str, &ChoiceSetting>> = std::sync::LazyLock::new(|| CHOICES.iter().map(|choice| (choice.id, choice)).collect());
    BY_ID.get(id).copied()
}

fn definition(id: &str) -> Option<&'static Definition> {
    static BY_ID: std::sync::LazyLock<HashMap<&str, &Definition>> = std::sync::LazyLock::new(|| DEFINITIONS.iter().chain([&POINT_OPENER]).map(|d| (d.id, d)).collect());
    BY_ID.get(id).copied()
}

pub(crate) fn about(id: &str) -> Option<MessageId> {
    Some(match row(id) {
        "size" => MessageId::TOOL_SETTING_ABOUT_SIZE,
        THINNEST_LINE => MessageId::TOOL_SETTING_ABOUT_THINNEST_LINE,
        "flow" => MessageId::TOOL_SETTING_ABOUT_FLOW,
        "strength" => MessageId::TOOL_SETTING_ABOUT_STRENGTH,
        "opacity" => MessageId::TOOL_SETTING_ABOUT_OPACITY,
        "stamp_opacity" => MessageId::TOOL_SETTING_ABOUT_DAB_OPACITY,
        EVEN_ENDS => MessageId::TOOL_SETTING_ABOUT_EVEN_ENDS,
        "straight_edge" => MessageId::TOOL_SETTING_ABOUT_EVEN_EDGE_FADE,
        "blend_kind" => MessageId::TOOL_SETTING_ABOUT_BLENDER_TYPE,
        "point_corner" => MessageId::TOOL_SETTING_ABOUT_POINT_CORNERS,
        "point_shift" => MessageId::TOOL_SETTING_ABOUT_SHIFT_SHADING,
        POINT_SHAPE => MessageId::TOOL_SETTING_ABOUT_POINT_SHAPE,
        id if point_place(id).is_some() => POINT_PARTS[point_place(id)? % POINT_PARTS.len()].1,
        "liquify_mode" => MessageId::TOOL_SETTING_ABOUT_LIQUIFY_MODE,
        "streak_fineness" => MessageId::TOOL_SETTING_ABOUT_FINE_STREAKS,
        "blend_lift" => MessageId::TOOL_SETTING_ABOUT_LIFT_PAINT,
        "blend_pressure" => MessageId::TOOL_SETTING_ABOUT_PAPER_CONTACT,
        "blend_contact_softness" => MessageId::TOOL_SETTING_ABOUT_CONTACT_SOFTNESS,
        "blend_rim" => MessageId::TOOL_SETTING_ABOUT_BLEND_LESS_AT_EDGES,
        "streak_strength" => MessageId::TOOL_SETTING_ABOUT_STREAK_STRENGTH,
        "edge_scale_px" => MessageId::TOOL_SETTING_ABOUT_BLOT_SIZE_PIXELS,
        "ink_depletion" => MessageId::TOOL_SETTING_ABOUT_PAINT_FADE,
        "paper_pressure" => MessageId::TOOL_SETTING_ABOUT_FILL_SPEED,
        "watercolor_flow" => MessageId::TOOL_SETTING_ABOUT_WATERCOLOR_FLOW,
        "watercolor_pull_scale" => MessageId::TOOL_SETTING_ABOUT_PICKUP_MULTIPLIER,
        "hardness" => MessageId::TOOL_SETTING_ABOUT_HARDNESS,
        "roundness" => MessageId::TOOL_SETTING_ABOUT_ROUNDNESS,
        "thickness" => MessageId::TOOL_SETTING_ABOUT_THICKNESS,
        "spacing" => MessageId::TOOL_SETTING_ABOUT_SPACING,
        "spacing_jitter" => MessageId::TOOL_SETTING_ABOUT_SPACING_JITTER,
        "count" => MessageId::TOOL_SETTING_ABOUT_COUNT,
        "count_jitter" => MessageId::TOOL_SETTING_ABOUT_COUNT_JITTER,
        "scatter_along" => MessageId::TOOL_SETTING_ABOUT_SCATTER_ALONG,
        "scatter_across" => MessageId::TOOL_SETTING_ABOUT_SCATTER_ACROSS,
        "scatter_bias" => MessageId::TOOL_SETTING_ABOUT_SCATTER_BIAS,
        "timed_emission" => MessageId::TOOL_SETTING_ABOUT_TIMED_EMISSION,
        "angle" => MessageId::TOOL_SETTING_ABOUT_ANGLE,
        "taper_start" => MessageId::TOOL_SETTING_ABOUT_TAPER_START,
        "taper_end" => MessageId::TOOL_SETTING_ABOUT_TAPER_END,
        "taper_pointiness" => MessageId::TOOL_SETTING_ABOUT_TAPER_POINTINESS,
        "corner_sharpness" => MessageId::TOOL_SETTING_ABOUT_CORNER_SHARPNESS,
        "size_jitter" => MessageId::TOOL_SETTING_ABOUT_SIZE_JITTER,
        "rotation_jitter" => MessageId::TOOL_SETTING_ABOUT_ROTATION_JITTER,
        "flip_x" => MessageId::TOOL_SETTING_ABOUT_FLIP_X,
        "flip_y" => MessageId::TOOL_SETTING_ABOUT_FLIP_Y,
        "material_hardness" => MessageId::TOOL_SETTING_ABOUT_MATERIAL_HARDNESS,
        "edge_roughness" => MessageId::TOOL_SETTING_ABOUT_BLOTS,
        "edge_size" => MessageId::TOOL_SETTING_ABOUT_BLOT_SIZE,
        "grain_depth" => MessageId::TOOL_SETTING_ABOUT_GRAIN_DEPTH,
        "grain_fill_gaps" => MessageId::TOOL_SETTING_ABOUT_GRAIN_FILL_GAPS,
        "grain_interior_streaks" => MessageId::TOOL_SETTING_ABOUT_GRAIN_INTERIOR_STREAKS,
        "grain_edge_softness" => MessageId::TOOL_SETTING_ABOUT_GRAIN_EDGE_SOFTNESS,
        "grain_contact_rim_relief" => MessageId::TOOL_SETTING_ABOUT_DRIER_EDGES,
        "grain_contact_gain" => MessageId::TOOL_SETTING_ABOUT_FILL_SPEED,
        "grain_contact_contrast" => MessageId::TOOL_SETTING_ABOUT_HIGH_SPOTS,
        "grain_contact_rim_fade" => MessageId::TOOL_SETTING_ABOUT_DRIER_EDGE_WIDTH,
        "blend_rate" => MessageId::TOOL_SETTING_ABOUT_BLEND_RATE,
        "grain_texture_width" => MessageId::TOOL_SETTING_ABOUT_GRAIN_TEXTURE_WIDTH,
        "grain_spread_with_pressure" => MessageId::TOOL_SETTING_ABOUT_GRAIN_SPREAD_WITH_PRESSURE,
        "grain_repeat_length" => MessageId::TOOL_SETTING_ABOUT_GRAIN_REPEAT_LENGTH,
        "grain_paper_tooth" => MessageId::TOOL_SETTING_ABOUT_GRAIN_PAPER_TOOTH,
        "grain_scale" => MessageId::TOOL_SETTING_ABOUT_GRAIN_SCALE,
        "grain_rotation" => MessageId::TOOL_SETTING_ABOUT_GRAIN_ROTATION,
        "grain_brightness" => MessageId::TOOL_SETTING_ABOUT_GRAIN_BRIGHTNESS,
        "grain_contrast" => MessageId::TOOL_SETTING_ABOUT_GRAIN_CONTRAST,
        "grain_grows" => MessageId::TOOL_SETTING_ABOUT_GRAIN_GROWS,
        "grain_turns" => MessageId::TOOL_SETTING_ABOUT_GRAIN_TURNS,
        "stamp_hue_jitter" => MessageId::TOOL_SETTING_ABOUT_STAMP_HUE_JITTER,
        "stamp_saturation_jitter" => MessageId::TOOL_SETTING_ABOUT_STAMP_SATURATION_JITTER,
        "stamp_lightness_jitter" => MessageId::TOOL_SETTING_ABOUT_STAMP_LIGHTNESS_JITTER,
        "stamp_secondary_jitter" => MessageId::TOOL_SETTING_ABOUT_STAMP_SECONDARY_JITTER,
        "stroke_hue_jitter" => MessageId::TOOL_SETTING_ABOUT_STROKE_HUE_JITTER,
        "stroke_saturation_jitter" => MessageId::TOOL_SETTING_ABOUT_STROKE_SATURATION_JITTER,
        "stroke_lightness_jitter" => MessageId::TOOL_SETTING_ABOUT_STROKE_LIGHTNESS_JITTER,
        "stroke_secondary_jitter" => MessageId::TOOL_SETTING_ABOUT_STROKE_SECONDARY_JITTER,
        "tilt_gradation" => MessageId::TOOL_SETTING_ABOUT_TILT_GRADATION,
        "alpha_threshold" => MessageId::TOOL_SETTING_ABOUT_ALPHA_THRESHOLD,
        "watercolor_capacity" => MessageId::TOOL_SETTING_ABOUT_WATERCOLOR_CAPACITY,
        "paint" | "watercolor_strength" => MessageId::TOOL_SETTING_ABOUT_PAINT,
        "pull" => MessageId::TOOL_SETTING_ABOUT_PULL,
        "dilution" => MessageId::TOOL_SETTING_ABOUT_DILUTION,
        "over_paint" => MessageId::TOOL_SETTING_ABOUT_OVER_PAINT,
        "average_pickup" => MessageId::TOOL_SETTING_ABOUT_AVERAGE_PICKUP,
        "persistence" => MessageId::TOOL_SETTING_ABOUT_PERSISTENCE,
        "pressure_refill" => MessageId::TOOL_SETTING_ABOUT_PRESSURE_REFILL,
        "spread" => MessageId::TOOL_SETTING_ABOUT_SPREAD,
        "streaks" => MessageId::TOOL_SETTING_ABOUT_STREAKS,
        "sharpness" => MessageId::TOOL_SETTING_ABOUT_SHARPNESS,
        "texture_kept" => MessageId::TOOL_SETTING_ABOUT_TEXTURE_KEPT,
        "blend_lightness" => MessageId::TOOL_SETTING_ABOUT_BLEND_LIGHTNESS,
        "grit" => MessageId::TOOL_SETTING_ABOUT_GRIT,
        "stretch" => MessageId::TOOL_SETTING_ABOUT_STRETCH,
        "swirl" => MessageId::TOOL_SETTING_ABOUT_SWIRL,
        "edge_keeping" => MessageId::TOOL_SETTING_ABOUT_EDGE_KEEPING,
        "detail" => MessageId::TOOL_SETTING_ABOUT_DETAIL,
        "detail_size" => MessageId::TOOL_SETTING_ABOUT_DETAIL_SIZE,
        "cell_size" => MessageId::TOOL_SETTING_ABOUT_CELL_SIZE,
        "dither_cell_size" => MessageId::TOOL_SETTING_ABOUT_DITHER_CELL_SIZE,
        "scatter_cell_size" => MessageId::TOOL_SETTING_ABOUT_SCATTER_CELL_SIZE,
        "swirl_size" => MessageId::TOOL_SETTING_ABOUT_SWIRL_SIZE,
        "wet_edge" => MessageId::TOOL_SETTING_ABOUT_WET_EDGE,
        "edge_width" => MessageId::TOOL_SETTING_ABOUT_EDGE_WIDTH,
        "water_load" => MessageId::TOOL_SETTING_ABOUT_WATER_LOAD,
        "drying_time" => MessageId::TOOL_SETTING_ABOUT_DRYING_TIME,
        "watercolor_edge_softness" => MessageId::TOOL_SETTING_ABOUT_WATERCOLOR_EDGE_SOFTNESS,
        "watercolor_tip" => MessageId::TOOL_SETTING_ABOUT_WATERCOLOR_TIP,
        "watercolor_character" | "watercolor_character_scale" => MessageId::TOOL_SETTING_ABOUT_WATERCOLOR_CHARACTER,
        "distortion" => MessageId::TOOL_SETTING_ABOUT_DISTORTION,
        "momentum" => MessageId::TOOL_SETTING_ABOUT_MOMENTUM,
        "smoothing_strength" => MessageId::TOOL_SETTING_ABOUT_SMOOTHING_STRENGTH,
        "fade_steps" => MessageId::TOOL_SETTING_ABOUT_FADE_STEPS,
        "falloff_distance" => MessageId::TOOL_SETTING_ABOUT_FALL_OFF,
        "pressure_smoothing" => MessageId::TOOL_SETTING_ABOUT_PRESSURE_SMOOTHING,
        "burnt_edge" => MessageId::TOOL_SETTING_ABOUT_BURNT_EDGE,
        "flow@random" => MessageId::TOOL_SETTING_ABOUT_STRENGTH_VARIATION,
        "opacity@random" => MessageId::TOOL_SETTING_ABOUT_OPACITY_VARIATION,
        "grain_depth@random" => MessageId::TOOL_SETTING_ABOUT_TEXTURE_STRENGTH_VARIATION,
        "blend_mode" => MessageId::TOOL_SETTING_ABOUT_BLEND_MODE,
        "overlap" => MessageId::TOOL_SETTING_ABOUT_OVERLAP,
        SCREEN_SIZE => MessageId::TOOL_SETTING_ABOUT_SCREEN_SIZE,
        ANTI_ALIASING => MessageId::TOOL_SETTING_ABOUT_ANTI_ALIASING,
        "squash_direction" => MessageId::TOOL_SETTING_ABOUT_SQUASH_DIRECTION,
        ANGLE_FOLLOW => MessageId::TOOL_SETTING_ABOUT_ANGLE_FOLLOW,
        FOLLOW_START => MessageId::TOOL_SETTING_ABOUT_FOLLOW_START,
        CLASSIC_COLOR_MIX => MessageId::TOOL_SETTING_ABOUT_CLASSIC_COLOR_MIX,
        "spacing_offset_px" => MessageId::TOOL_SETTING_ABOUT_EXTRA_SPACING,
        "shift_across" => MessageId::TOOL_SETTING_ABOUT_SHIFT_ACROSS,
        "shift_along" => MessageId::TOOL_SETTING_ABOUT_SHIFT_ALONG,
        "hue_shift" => MessageId::TOOL_SETTING_ABOUT_HUE_SHIFT,
        "saturation_shift" => MessageId::TOOL_SETTING_ABOUT_SATURATION_SHIFT,
        "lightness_shift" => MessageId::TOOL_SETTING_ABOUT_LIGHTNESS_SHIFT,
        "second_color_mix" => MessageId::TOOL_SETTING_ABOUT_SECOND_COLOR_AMOUNT,
        "follow_direction" => MessageId::TOOL_SETTING_ABOUT_FOLLOW_DIRECTION,
        "follow_tilt" => MessageId::TOOL_SETTING_ABOUT_FOLLOW_TILT,
        "follow_twist" => MessageId::TOOL_SETTING_ABOUT_FOLLOW_TWIST,
        "scatter_radial" => MessageId::TOOL_SETTING_ABOUT_SCATTER_RADIAL,
        "grain_placement" => MessageId::TOOL_SETTING_ABOUT_GRAIN_PLACEMENT,
        "grain_mode" => MessageId::TOOL_SETTING_ABOUT_GRAIN_MODE,
        "grain_invert" => MessageId::TOOL_SETTING_ABOUT_GRAIN_INVERT,
        "grain_new_position" => MessageId::TOOL_SETTING_ABOUT_GRAIN_NEW_POSITION,
        "grain_keep_size" => MessageId::TOOL_SETTING_ABOUT_GRAIN_KEEP_SIZE,
        "grain_start_at_stroke_start" => MessageId::TOOL_SETTING_ABOUT_GRAIN_START_AT_STROKE_START,
        "grain_repeat_across" => MessageId::TOOL_SETTING_ABOUT_GRAIN_REPEAT_ACROSS,
        "grain_gaps_stay_empty" => MessageId::TOOL_SETTING_ABOUT_GRAIN_GAPS_STAY_EMPTY,
        "taper" => MessageId::TOOL_SETTING_ABOUT_TAPER,
        PICKUP => MessageId::TOOL_SETTING_ABOUT_PICKUP,
        "color_mixing" => MessageId::TOOL_SETTING_ABOUT_COLOR_MIXING,
        "wet_transparency" => MessageId::TOOL_SETTING_ABOUT_WET_TRANSPARENCY,
        "charge" => MessageId::TOOL_SETTING_ABOUT_CHARGE,
        "attack" => MessageId::TOOL_SETTING_ABOUT_ATTACK,
        "charge_depletion" => MessageId::TOOL_SETTING_ABOUT_PAINT_FADE,
        "blur" => MessageId::TOOL_SETTING_ABOUT_BLUR,
        "wetness_jitter" => MessageId::TOOL_SETTING_ABOUT_WETNESS_VARIATION,
        "tip_order" => MessageId::TOOL_SETTING_ABOUT_TIP_ORDER,
        SECOND_COLOR_SOURCE => MessageId::TOOL_SETTING_ABOUT_SECOND_COLOR_SOURCE,
        "secondary_color" => MessageId::TOOL_SETTING_ABOUT_SECONDARY_COLOR,
        "tip_shape" => MessageId::TOOL_SETTING_ABOUT_TIP_SHAPE,
        "tip_images" => MessageId::TOOL_SETTING_ABOUT_TIP_IMAGES,
        "texture_image" => MessageId::TOOL_SETTING_ABOUT_TEXTURE_IMAGE,
        "second_mode" => MessageId::TOOL_SETTING_ABOUT_SECOND_TIP,
        "second_follow" => MessageId::TOOL_SETTING_ABOUT_SECOND_TIP_FOLLOW,
        "second_strength" => MessageId::TOOL_SETTING_ABOUT_SECOND_TIP_STRENGTH,
        "second_size" => MessageId::TOOL_SETTING_ABOUT_SECOND_TIP_SIZE,
        "second_size_offset" => MessageId::TOOL_SETTING_ABOUT_EXTRA_SIZE,
        "second_spacing" => MessageId::TOOL_SETTING_ABOUT_SECOND_TIP_SPACING,
        "second_scatter_across" => MessageId::TOOL_SETTING_ABOUT_SECOND_TIP_SCATTER_ACROSS,
        "second_scatter_along" => MessageId::TOOL_SETTING_ABOUT_SECOND_TIP_SCATTER_ALONG,
        "second_angle" => MessageId::TOOL_SETTING_ABOUT_SECOND_TIP_ANGLE,
        "second_count" => MessageId::TOOL_SETTING_ABOUT_SECOND_TIP_COUNT,
        "second_roundness" => MessageId::TOOL_SETTING_ABOUT_SECOND_TIP_ROUNDNESS,
        "second_rotation_jitter" => MessageId::TOOL_SETTING_ABOUT_SECOND_TIP_ROTATION_VARIATION,
        "streak_count" => MessageId::TOOL_SETTING_ABOUT_STREAK_COUNT,
        "watercolor_ridge" => MessageId::TOOL_SETTING_ABOUT_WATERCOLOR_RIDGE,
        "point_softness" => MessageId::TOOL_SETTING_ABOUT_POINT_SOFTNESS,
        id if TIP_IMAGE_SETTINGS.contains(&id) => MessageId::BRUSH_SETTINGS_ABOUT_IMAGE_FREQUENCY,
        id => return match fixed_change(id) {
            Some(change) if id == change.leaning.id => Some(MessageId::TOOL_SETTING_ABOUT_PEN_ONLY_WHEN_TILTED),
            Some(change) if change.target == BrushTarget::Rotation => Some(MessageId::TOOL_SETTING_ABOUT_PEN_FIXED_TURN),
            Some(_) => Some(MessageId::TOOL_SETTING_ABOUT_PEN_FIXED_CHANGE),
            None => words::about(id).or_else(|| own_setting(id).and_then(about)),
        },
    })
}

pub(crate) fn home(id: &str) -> Option<SettingHome> {
    let id = base_setting(id);
    choice(id).map(|choice| choice.home).or_else(|| definition(id).or_else(|| DEFINITIONS.iter().find(|d| row(d.id) == id)).map(|d| d.home))
}

pub(crate) fn defined(id: &str) -> bool {
    retired(id) || DEFINITIONS.iter().any(|d| d.id == id || row(d.id) == id)
}

pub(crate) fn label_for(id: &str, localizer: &Localizer) -> Option<Arc<str>> {
    if let Some(choice) = choice(id) {
        return Some(named(id, choice.label, localizer));
    }
    DEFINITIONS
        .iter()
        .find(|d| d.id == id)
        .or_else(|| {
            let base = base_setting(id);
            DEFINITIONS.iter().find(|d| d.id == base || row(d.id) == base)
        })
        .map(|d| named(id, d.label, localizer))
}

const V4_COMMON: &[&str] = &["min_size", "max_size", "min_opacity", "max_opacity", "curve_evaluator",
    "input_filter", "follow_direction", "follow_tilt", "follow_twist"];
const V4_STAMP: &[&str] = &[
    "alpha_cutoff_mode", "count_law", "amplitude_law", "angle_law",
];

pub(crate) fn is_stored_setting(id: &str) -> bool {
    V4_COMMON.contains(&id) || V4_STAMP.contains(&id)
        || matches!(id, "burnt_edge" | "wet_edge")
}
pub(crate) fn every_id() -> impl Iterator<Item = &'static str> {
    DEFINITIONS.iter().map(|d| d.id).chain(dynamics().map(|entry| entry.id)).chain(CHOICES.iter().map(|c| c.id)).chain([COLOR_MIXING, POINT_SHAPE])
}
#[cfg(test)]
pub(crate) fn every_saved_id() -> std::collections::BTreeSet<&'static str> {
    every_id().chain(V4_COMMON.iter().chain(V4_STAMP).copied()).chain(["burnt_edge", "wet_edge"]).collect()
}
pub(crate) fn within(brush: &BrushSnapshot, id: &str, value: f32) -> f32 {
    let range = match dynamic(id) {
        Some(entry) => Some(dynamic_numeric(brush, &entry)),
        None => DEFINITIONS.iter().find(|d| d.id == id).map(|d| d.numeric(brush)),
    };
    range.map_or(value, |range| value.clamp(range.min as f32, range.max as f32))
}

pub(crate) fn supports_stored(brush: &BrushSnapshot, id: &str) -> bool {
    V4_COMMON.contains(&id)
        || (brush.is_stamp()
            && (V4_STAMP.contains(&id) || matches!(id, "burnt_edge" | "wet_edge")))
}

pub(crate) fn apply_stored(
    brush: &BrushSnapshot,
    id: &str,
    value: f32,
) -> Result<BrushSnapshot, crate::WorkspaceValidationError> {
    if !value.is_finite() { return Err("Invalid brush setting value".into()); }
    let mut next = brush.clone();
    use layer_core::{AlphaCutoffMode::*, AmplitudeLaw::*, AngleLaw::*, CountLaw::*, CurveEvaluator::*, InputFilter::*};
    fn pick<T>(v: f32, a: T, b: T) -> T { if v == 1.0 { b } else { a } }
    let (stamp, bit) = (brush.is_stamp(), matches!(value, 0.0 | 1.0));
    match id {
        "burnt_edge" if stamp && (0.0..=1.0).contains(&value) => next.rendering.burnt_edge = value,
        "wet_edge" if stamp && (0.0..=1.0).contains(&value) => next.rendering.wet_edge = value,
        "min_size" if (0.0..=MAX_BRUSH_DIAMETER).contains(&value) => next.bounds.minimum_size = value,
        "max_size" if (0.01..=MAX_BRUSH_DIAMETER).contains(&value) => next.bounds.maximum_size = value,
        "min_opacity" if (0.0..=1.0).contains(&value) => next.bounds.minimum_opacity = value,
        "max_opacity" if (0.0..=1.0).contains(&value) => next.bounds.maximum_opacity = value,
        "alpha_cutoff_mode" if stamp && bit => next.rendering.alpha_cutoff_mode = pick(value, Smooth, Hard),
        "curve_evaluator" if bit => {
            next.curve_evaluator = pick(value, CapyResponse, NaturalTable);
            pass_style_on(&mut next);
        }
        "input_filter" if bit => next.stabilization.filter = pick(value, Causal, Ordered),
        "count_law" if stamp && bit => next.shape.count_law = pick(value, InclusiveRange, GatedExcess),
        "amplitude_law" if stamp && bit => next.shape.amplitude_law = pick(value, Symmetric, OneSided),
        "angle_law" if stamp && bit => next.shape.angle_law = pick(value, FollowRegister, Simultaneous),
        "follow_direction" if (-1.0..=1.0).contains(&value) => { follow(&mut next, value, |shape| &mut shape.follow_direction); }
        "follow_tilt" if (0.0..=1.0).contains(&value) => { follow(&mut next, value, |shape| &mut shape.follow_tilt); }
        "follow_twist" if (0.0..=1.0).contains(&value) => next.shape.follow_twist = value,
        _ => return Err("Invalid brush setting value".into()),
    }
    validate_settled(&next)?;
    Ok(next)
}

pub(crate) fn readable(id: &str) -> bool {
    defined(id)
        || dynamic(id).is_some()
        || choice(id).is_some()
        || id == COLOR_MIXING
        || is_stored_setting(id)
        || crate::brush_previews::PREVIEW_SETTINGS.contains(&id)
}

pub(crate) fn ring_defaults(preset: u32, brush: &BrushSnapshot, controls: &[ToolSetting]) -> Vec<&'static str> {
    let profile = profiles::control_profile(preset, brush);
    let offered = |id: &str| shown(controls, id).map(|setting| setting.id);
    let mut ids: Vec<&'static str> = profile.primary.iter().filter_map(|&id| offered(id)).collect();
    if ids.is_empty() && !profile.primary.is_empty()
        && let Some(id) = profile.panel.iter().copied().find_map(offered)
    {
        ids.push(id);
    }
    ids
}

const GROUP_ORDER: &[MessageId] = &[
    MessageId::TOOL_SETTING_GROUP_TAPER,
    MessageId::TOOL_SETTING_GROUP_BLENDER,
    MessageId::TOOL_SETTING_GROUP_TIP,
    MessageId::TOOL_SETTING_GROUP_MATERIAL,
    MessageId::TOOL_SETTING_GROUP_TEXTURE,
    MessageId::TOOL_SETTING_GROUP_MIXING,
    MessageId::TOOL_SETTING_GROUP_WATERCOLOR,
    MessageId::TOOL_SETTING_GROUP_LIQUIFY,
    MessageId::TOOL_SETTING_GROUP_BLENDING,
    MessageId::BRUSH_SETTINGS_SECTION_STROKE,
    MessageId::BRUSH_SETTINGS_SECTION_COLOR,
];

pub(crate) fn group_order(id: &str) -> usize {
    if id.is_empty() { 0 } else {
        1 + GROUP_ORDER.iter().position(|g| g.key() == id).unwrap_or(GROUP_ORDER.len())
    }
}

pub(crate) fn mixes_color(b: &BrushSnapshot) -> bool {
    b.is_stamp() || matches!(b.execution, BrushExecution::Smudge | BrushExecution::Watercolor)
}

pub(crate) fn is_stamp_mixing_setting(id: &str) -> bool {
    matches!(
        id,
        "dilution" | "charge" | "attack" | "pull" | "charge_depletion" | "blur" | "wetness_jitter" | "over_paint" | "average_pickup" | "persistence"
    )
}

pub(crate) fn color_mixing_available(brush: &BrushSnapshot) -> bool {
    mixes_color(brush) && !(brush.execution == BrushExecution::Smudge && brush.blender.kind == BlenderKind::Dither)
}

pub(crate) fn color_mixing_available_for(base_preset: u32, brush: &BrushSnapshot) -> bool {
    color_mixing_available(brush) && (!brush.is_stamp() || paints_color_for(base_preset, brush) || brush.moves_paint_only())
}

pub(crate) fn color_mixing_in_settings(brush: &BrushSnapshot) -> bool {
    color_mixing_available(brush) && brush.execution != BrushExecution::Watercolor
}

pub(crate) fn color_mixing_in_settings_for(base_preset: u32, brush: &BrushSnapshot) -> bool {
    color_mixing_in_settings(brush) && (!brush.is_stamp() || paints_color_for(base_preset, brush) || brush.moves_paint_only())
}

pub(crate) fn color_mixing_visible(brush: &BrushSnapshot) -> bool {
    color_mixing_in_settings(brush)
        && (!brush.is_stamp() || brush.mixes_stamp_paint() || brush.wet_mix.mix_space != ColorMixSpace::LinearRgb)
}

pub(crate) fn color_mixing_visible_for(base_preset: u32, brush: &BrushSnapshot) -> bool {
    color_mixing_visible(brush) && (!brush.is_stamp() || paints_color_for(base_preset, brush))
}

/// The brush's Color mixing choice, kept with the numeric overrides as its
/// `ColorMixSpace` discriminant.
pub(crate) const COLOR_MIXING: &str = "color_mixing";
pub(crate) const COLOR_MIXING_COMMANDS: [crate::CommandId; 4] = [
    crate::CommandId::ColorMixPaint,
    crate::CommandId::ColorMixOklab,
    crate::CommandId::ColorMixLinear,
    crate::CommandId::ColorMixClassic,
];
pub(crate) const PICKUP: &str = "mix_as_one";
pub(crate) const NOT_MIXING: &str = "Choose a brush that mixes paint first";

pub(crate) fn mixing_choice_note(id: &str, brush: &BrushSnapshot) -> Option<MessageId> {
    Some(match id {
        PICKUP if brush.wet_mix.mix_as_one => MessageId::TOOL_SETTING_PICKUP_HELP_ONE_COLOR,
        PICKUP => MessageId::TOOL_SETTING_PICKUP_HELP_ACROSS_THE_TIP,
        COLOR_MIXING => match brush.wet_mix.mix_space {
            ColorMixSpace::Paint => MessageId::TOOL_SETTING_COLOR_MIX_HELP_PAINT,
            ColorMixSpace::Oklab => MessageId::TOOL_SETTING_COLOR_MIX_HELP_OKLAB,
            ColorMixSpace::LinearRgb => MessageId::TOOL_SETTING_COLOR_MIX_HELP_LINEAR,
            ColorMixSpace::Classic => MessageId::TOOL_SETTING_COLOR_MIX_HELP_CLASSIC,
        },
        _ => return None,
    })
}

pub(crate) fn color_mixing(command: crate::CommandId) -> Option<ColorMixSpace> {
    use crate::CommandId::*;
    Some(match command {
        ColorMixOklab => ColorMixSpace::Oklab,
        ColorMixLinear => ColorMixSpace::LinearRgb,
        ColorMixClassic => ColorMixSpace::Classic,
        ColorMixPaint => ColorMixSpace::Paint,
        _ => return None,
    })
}

pub(crate) fn reads(brush: &BrushSnapshot, id: &str) -> bool {
    let (tip, own) = tip_of(id);
    own != TAPER && !shapes_taper(own) || part(brush, tip).is_some_and(can_taper)
}

pub(crate) fn supports_dynamic(brush: &BrushSnapshot, base: &str) -> bool {
    if !supports(brush, base) {
        return false;
    }
    match base {
        "grain_depth" => brush.contact.is_none(),
        "grain_fill_gaps" | "grain_interior_streaks" | "grain_edge_softness" | "grain_texture_width" => {
            textured(brush)
        }
        "opacity" => brush.execution != BrushExecution::Smudge,
        _ => true,
    }
}

pub(crate) fn supports(brush: &BrushSnapshot, id: &str) -> bool {
    if !reads(brush, id) {
        return false;
    }
    if id == COLOR_MIXING {
        return color_mixing_in_settings(brush);
    }
    if let Some(entry) = dynamic(id) {
        return supports_dynamic(brush, entry.setting) && (entry.place == 0 || rule_of(brush, &entry).is_some());
    }
    if let Some(choice) = choice(id) {
        return choice.applies(brush);
    }
    let stored_id = stored(id, brush);
    definition(stored_id)
        .is_some_and(|d| d.applicable(brush) && d.get(brush).is_some())
}

const TAPER_START: &str = "taper_start";
const WET_EDGE: &str = "wet_edge";
const TAPER_END: &str = "taper_end";

pub(crate) fn row(id: &str) -> &str {
    match id {
        "taper_start_widths" | "taper_start_share" => TAPER_START,
        "taper_end_widths" | "taper_end_share" => TAPER_END,
        "wet_edge_strength" => WET_EDGE,
        id => id,
    }
}

const ALWAYS_IN_PANEL: [&str; 7] = ["size", "flow", "strength", "watercolor_strength", "smoothing_strength", "drying_time", "liquify_amount"];

pub(crate) fn always_in_panel(id: &str) -> bool {
    ALWAYS_IN_PANEL.contains(&id)
}

pub(crate) fn panel_defaults(preset: u32, brush: &BrushSnapshot, controls: &[ToolSetting]) -> Vec<&'static str> {
    let profile = profiles::control_profile(preset, brush);
    let mut ids = ring_defaults(preset, brush, controls);
    for &id in profile.panel {
        if let Some(id) = in_panel(id, brush, controls) && !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

pub(crate) fn chosen(saved: Option<&[String]>, preset: u32, brush: &BrushSnapshot, controls: &[ToolSetting]) -> Vec<&'static str> {
    saved.map_or_else(
        || panel_defaults(preset, brush, controls),
        |saved| saved.iter().filter_map(|id| in_panel(id, brush, controls)).collect(),
    )
}

pub(crate) fn panel_item(id: &str) -> &str {
    if matches!(row(id), TAPER_START | TAPER_END) { TAPER } else { id }
}

pub(crate) fn in_panel(id: &str, brush: &BrushSnapshot, controls: &[ToolSetting]) -> Option<&'static str> {
    let id = panel_item(id);
    panel_choice(id, brush).or_else(|| shown(controls, id).map(|setting| setting.id))
}

pub(crate) fn panel_ids(saved: Option<&[String]>, preset: u32, brush: &BrushSnapshot, controls: &[ToolSetting]) -> Vec<&'static str> {
    let chosen = chosen(saved, preset, brush, controls);
    let mut ids: Vec<&'static str> = controls.iter().filter(|setting| setting.details.home.is_some()).map(|setting| setting.id)
        .filter(|id| always_in_panel(id) || chosen.contains(&panel_item(id))).collect();
    ids.extend(PANEL_CHOICES.into_iter().filter(|choice| chosen.contains(choice)));
    ids
}

pub(crate) fn shown<'a>(settings: &'a [ToolSetting], id: &str) -> Option<&'a ToolSetting> {
    settings.iter().find(|setting| setting.id == row(id))
}

pub(crate) fn stored<'a>(id: &'a str, brush: &BrushSnapshot) -> &'a str {
    let proportional = brush.taper.mode == TaperMode::Proportional;
    match id {
        TAPER_START => if proportional { "taper_start_share" } else { "taper_start_widths" },
        TAPER_END => if proportional { "taper_end_share" } else { "taper_end_widths" },
        WET_EDGE if own_stamp(brush) => "wet_edge_strength",
        id => id,
    }
}

pub(crate) const TAPER: &str = "taper";

pub(crate) fn taper(command: crate::CommandId) -> Option<TaperMode> {
    TAPERS.iter().find(|taper| taper.1 == command).map(|taper| taper.0)
}

pub(crate) fn section_choice(id: &'static str, label: MessageId, section: MessageId, segmented: bool, settings: &[ToolSetting], items: Vec<crate::ToolSetItem>,
    localizer: &Localizer) -> Option<crate::ToolOption> {
    let order = group_order(section.key());
    let first = settings.iter().find(|setting| group_order(setting.group_id) >= order)?;
    Some(crate::ToolOption::Choice {
        id, label: localizer.text(label), segmented, labeled: segmented, columns: None, beside: None, before: Some(first.id),
        heading: (first.group_id != section.key()).then(|| localizer.text(section)), reset: None, items,
    })
}

/// The stored value of a setting, including the Color mixing choice.
pub(crate) fn value(brush: &BrushSnapshot, id: &str) -> Option<f32> {
    if id == COLOR_MIXING {
        return mixes_color(brush).then_some(f32::from(brush.wet_mix.mix_space as u8));
    }
    if let Some(entry) = dynamic(id) {
        return value(brush, entry.setting).and_then(|_| dynamic_amount(brush, &entry));
    }
    if let Some(choice) = choice(id) {
        return choice.applies(brush).then(|| f32::from(choice.value(brush)));
    }
    let id = stored(id, brush);
    definition(id)?.get(brush)
}

static TIP_IMAGE_DEFINITIONS: std::sync::LazyLock<Vec<Definition>> = std::sync::LazyLock::new(|| {
    TIP_IMAGE_SETTINGS.into_iter().enumerate().map(|(index, id)| Definition {
        id, label: MessageId::BRUSH_SETTINGS_IMAGE_FREQUENCY, home: SettingHome::Tip, heading: Some(SettingHome::Tip.heading()),
        numeric: || NumericControl { min: layer_core::recipe::table::WEIGHT[0], soft_min: layer_core::recipe::table::WEIGHT[0], max: layer_core::recipe::table::WEIGHT[1], soft_max: 4.0, ..NumericControl::percent() },
        access: Access::TipImage(index), editor_only: true, neutral: Some(1.0),
    }).collect()
});

static DEFINITIONS: std::sync::LazyLock<Vec<Definition>> = std::sync::LazyLock::new(|| {
    let own = || OWN_DEFINITIONS.iter().chain(TIP_IMAGE_DEFINITIONS.iter()).chain(FIXED_DEFINITIONS.iter()).chain(&POINT_DEFINITIONS).chain(words::definitions());
    let second = SECOND_TIP_SETTINGS.iter().filter(|(id, _)| OWN_DEFINITIONS.iter().all(|own| own.id != id)).filter_map(|(id, setting)| {
        let own = own().find(|definition| definition.id == *setting)?;
        Some(Definition { id, home: SettingHome::SecondTip, heading: Some(SettingHome::SecondTip.heading()), access: Access::SecondTip(own), editor_only: true, ..*own })
    });
    own().copied().chain(second).collect()
});

const OWN_DEFINITIONS: &[Definition] = &[
    Definition::field("size", MessageId::TOOL_SETTING_SIZE, SettingHome::Tip, NumericControl::brush_size, |b| Some(&mut b.diameter)),
    Definition::custom(THINNEST_LINE, MessageId::TOOL_SETTING_THINNEST_LINE, SettingHome::Tip, NumericControl::percent, thinnest_line, set_thinnest_line).neutral(1.0),
    Definition::field("flow", MessageId::TOOL_SETTING_STRENGTH, SettingHome::Stroke, NumericControl::percent, |b| (b.execution != BrushExecution::Liquify).then_some(&mut b.flow)),
    Definition::field("strength", MessageId::TOOL_SETTING_STRENGTH, SettingHome::Stroke, NumericControl::percent, |b| (b.execution == BrushExecution::Liquify).then_some(&mut b.deform.strength)),
    Definition::custom("watercolor_strength", MessageId::TOOL_SETTING_STRENGTH, SettingHome::Stroke, NumericControl::percent, watercolor_strength, set_watercolor_strength),
    Definition::field("watercolor_flow", MessageId::TOOL_SETTING_WATERCOLOR_FLOW, SettingHome::Stroke, NumericControl::percent, |b| is_wash(b).then_some(&mut b.flow)).editor(),
    Definition::field("watercolor_pull_scale", MessageId::TOOL_SETTING_PICKUP_MULTIPLIER, SettingHome::Mixing,
        || from_table(Engine::Watercolor, "watercolor_pull_scale", NumericControl::number(0.0, 4.0, 0.01, 2).unit("×")),
        |b| if is_wash(b) { b.transport.as_mut().map(|transport| &mut transport.pull_scale) } else { None }).editor().neutral(1.0),
    Definition::field("opacity", MessageId::TOOL_SETTING_OPACITY, SettingHome::Blending, NumericControl::percent, |b| (b.execution != BrushExecution::Liquify).then_some(&mut b.opacity)),
    Definition::field("stamp_opacity", MessageId::BRUSH_SETTINGS_DAB_OPACITY, SettingHome::Blending, NumericControl::percent, |b| (!matches!(b.execution, BrushExecution::Watercolor | BrushExecution::Smudge | BrushExecution::Liquify) && !layer_core::recipe::is_procreate(b)).then_some(&mut b.stamp_opacity)).editor().neutral(1.0),
    Definition::custom("opacity@random", MessageId::BRUSH_SETTINGS_OPACITY_VARIATION, SettingHome::Blending, NumericControl::percent,
        |b| variation(b, "opacity@random"), |b, v| set_variation(b, "opacity@random", v)).editor().neutral(0.0),
    Definition::field("wet_edge", MessageId::TOOL_SETTING_WET_EDGE, SettingHome::Blending, NumericControl::percent,
        |b| (b.execution == BrushExecution::Watercolor || imported_stamp(b)).then_some(&mut b.rendering.wet_edge)).neutral(0.0),
    Definition::field("wet_edge_strength", MessageId::TOOL_SETTING_WET_EDGE, SettingHome::Blending, NumericControl::percent,
        |b| own_stamp(b).then_some(&mut b.rendering.wet_edge)).neutral(0.0),
    Definition::field("burnt_edge", MessageId::TOOL_SETTING_BURNT_EDGE, SettingHome::Blending, NumericControl::percent,
        |b| imported_stamp(b).then_some(&mut b.rendering.burnt_edge)).neutral(0.0),
    Definition::field("hardness", MessageId::TOOL_SETTING_HARDNESS, SettingHome::Tip, NumericControl::percent, |b| (b.tip == BrushTip::AnalyticEllipse && !b.contact.is_some_and(|c| c.dry.is_some())).then_some(&mut b.hardness)),
    Definition::custom(
        "roundness",
        MessageId::BRUSH_SETTINGS_ROUNDNESS,
        SettingHome::Tip,
        tip_proportion,
        |b| (!is_rectangular(b)).then(|| get_proportion(b)).flatten(),
        set_proportion,
    ).editor().neutral(1.0),
    Definition::custom(
        "thickness",
        MessageId::BRUSH_SETTINGS_THICKNESS,
        SettingHome::Tip,
        tip_proportion,
        |b| is_rectangular(b).then(|| get_proportion(b)).flatten(),
        set_proportion,
    ).editor().neutral(1.0),
    Definition::field(
        "spacing",
        MessageId::TOOL_SETTING_SPACING,
        SettingHome::Stroke,
        || NumericControl { min: 0.005, soft_min: 0.005, max: 10.0, soft_max: 1.0, mapping: crate::NumericMapping::LogMiddle { middle: 0.1 }, ..NumericControl::percent() },
        |b| (!b.contact.is_some_and(|c| c.dry.is_some())).then_some(&mut b.spacing),
    ).headed(Some(MessageId::TOOL_SETTING_GROUP_TIP)),
    Definition::field(
        "spacing_jitter",
        MessageId::BRUSH_SETTINGS_SPACING_VARIATION,
        SettingHome::Stroke,
        NumericControl::percent,
        |b| b.is_stamp().then_some(&mut b.path.spacing_jitter),
    ).editor().neutral(0.0),
    Definition::field("spacing_offset_px", MessageId::BRUSH_SETTINGS_EXTRA_SPACING, SettingHome::Stroke, || from_table(Engine::Stamp, "spacing_offset_px", NumericControl::number(0., 16., 0.1, 1).unit("px")),
        |b| b.is_stamp().then_some(&mut b.path.spacing_offset_px)).editor().neutral(0.0),
    Definition::field("shift_across", MessageId::BRUSH_SETTINGS_SHIFT_ACROSS, SettingHome::Stroke, || from_table(Engine::Stamp, "shift_across", either_way()), |b| b.is_stamp().then_some(&mut b.path.shift[1])).editor().neutral(0.0),
    Definition::field("shift_along", MessageId::BRUSH_SETTINGS_SHIFT_ALONG, SettingHome::Stroke, || from_table(Engine::Stamp, "shift_along", either_way()), |b| b.is_stamp().then_some(&mut b.path.shift[0])).editor().neutral(0.0),
    Definition::custom(
        "count",
        MessageId::BRUSH_SETTINGS_COUNT,
        SettingHome::Stroke,
        || NumericControl {
            soft_max: 16.0,
            mapping: crate::NumericMapping::Log,
            resolution: 1.0,
            slider_snap: crate::NumericSliderSnap::Resolution,
            ..NumericControl::number(1.0, f64::from(layer_core::MAX_BRUSH_STAMP_COUNT), 1.0, 0)
        },
        get_count,
        set_count,
    ).editor().neutral(1.0),
    Definition::field(
        "count_jitter",
        MessageId::BRUSH_SETTINGS_COUNT_VARIATION,
        SettingHome::Stroke,
        NumericControl::percent,
        |b| b.is_stamp().then_some(&mut b.shape.count_jitter),
    ).editor().neutral(0.0),
    Definition::custom(
        "scatter_along",
        MessageId::BRUSH_SETTINGS_SCATTER_ALONG,
        SettingHome::Stroke,
        || NumericControl { max: f64::from(layer_core::MAX_BRUSH_SCATTER_DIAMETERS), soft_max: 5.0, mapping: crate::NumericMapping::LogMiddle { middle: 1. }, ..NumericControl::percent() },
        |b| b.is_stamp().then(|| b.starting_value(BrushTarget::ScatterAlong).unwrap_or(b.path.jitter_along)),
        |b, v| set_scatter(b, BrushTarget::ScatterAlong, |path| &mut path.jitter_along, v),
    ).editor().neutral(0.0),
    Definition::custom(
        "scatter_across",
        MessageId::BRUSH_SETTINGS_SCATTER_ACROSS,
        SettingHome::Stroke,
        || NumericControl { max: f64::from(layer_core::MAX_BRUSH_SCATTER_DIAMETERS), soft_max: 5.0, mapping: crate::NumericMapping::LogMiddle { middle: 1. }, ..NumericControl::percent() },
        |b| b.is_stamp().then(|| b.starting_value(BrushTarget::ScatterAcross).unwrap_or(b.path.jitter_across)),
        |b, v| set_scatter(b, BrushTarget::ScatterAcross, |path| &mut path.jitter_across, v),
    ).editor().neutral(0.0),
    Definition::field(
        "scatter_bias",
        MessageId::BRUSH_SETTINGS_SCATTER_BIAS,
        SettingHome::Stroke,
        || NumericControl { min: -1.0, soft_min: -1.0, max: 1.0, soft_max: 1.0, ..NumericControl::percent() },
        |b| b.is_stamp().then_some(&mut b.path.particle_bias),
    ).editor().neutral(0.0),
    Definition::field(
        "timed_emission",
        MessageId::BRUSH_SETTINGS_TIMED_EMISSION,
        SettingHome::Stroke,
        || NumericControl {
            soft_max: 120.0,
            resolution: 1.0,
            slider_snap: crate::NumericSliderSnap::Resolution,
            ..NumericControl::number(0.0, 1000.0, 1.0, 0).unit("Hz")
        },
        |b| supports_timed_emission(b).then_some(&mut b.path.continuous_rate_hz),
    ).editor().neutral(0.0),
    Definition::custom(
        "flow@random",
        MessageId::BRUSH_SETTINGS_STRENGTH_VARIATION,
        SettingHome::Blending,
        NumericControl::percent,
        |b| variation(b, "flow@random"),
        |b, v| set_variation(b, "flow@random", v),
    ).editor().neutral(0.0),
    Definition::custom(
        "falloff_distance",
        MessageId::BRUSH_SETTINGS_FALL_OFF,
        SettingHome::Stroke,
        || NumericControl { soft_max: 60.0, mapping: crate::NumericMapping::LogMiddle { middle: 10.0 }, ..NumericControl::number(0.0, 200.0, 0.1, 1).unit("×") },
        get_fall_off,
        set_fall_off,
    ).editor().neutral(0.0),
    Definition::field(
        "angle",
        MessageId::TOOL_SETTING_ANGLE,
        SettingHome::Tip,
        turn,
        |b| Some(&mut b.angle_radians),
    ).neutral(0.0),
    Definition::field("taper_start_widths", MessageId::TOOL_SETTING_TAPER_START, SettingHome::Smoothing, taper_widths, |b| Some(&mut b.taper.fixed_widths[0])).neutral(0.0),
    Definition::field("taper_end_widths", MessageId::TOOL_SETTING_TAPER_END, SettingHome::Smoothing, taper_widths, |b| Some(&mut b.taper.fixed_widths[1])).neutral(0.0),
    Definition::field("taper_start_share", MessageId::TOOL_SETTING_TAPER_START, SettingHome::Smoothing, taper_share, |b| Some(&mut b.taper.proportional_shares[0])).neutral(0.0),
    Definition::field("taper_end_share", MessageId::TOOL_SETTING_TAPER_END, SettingHome::Smoothing, taper_share, |b| Some(&mut b.taper.proportional_shares[1])).neutral(0.0),
    Definition::field("taper_pointiness", MessageId::TOOL_SETTING_TAPER_POINTINESS, SettingHome::Smoothing, NumericControl::percent, |b| Some(&mut b.taper.pointiness)),
    Definition::field("corner_sharpness", MessageId::TOOL_SETTING_CORNER_SHARPNESS, SettingHome::Smoothing, NumericControl::percent, |b| can_sharpen(b).then_some(&mut b.corner_sharpness)).neutral(0.0),
    Definition::field("size_jitter", MessageId::TOOL_SETTING_SIZE_JITTER, SettingHome::Tip, NumericControl::percent, |b| (!b.contact.is_some_and(|c| c.dry.is_some())).then_some(&mut b.shape.size_jitter)).neutral(0.0),
    Definition::field("rotation_jitter", MessageId::TOOL_SETTING_ROTATION_JITTER, SettingHome::Tip, NumericControl::percent, |b| (!b.contact.is_some_and(|c| c.dry.is_some())).then_some(&mut b.shape.rotation_jitter)).neutral(0.0),
    Definition::field("flip_x", MessageId::BRUSH_SETTINGS_FLIP_HORIZONTAL, SettingHome::Tip, NumericControl::percent, |b| b.is_stamp().then_some(&mut b.shape.flip_x_probability)).editor().neutral(0.0),
    Definition::field("flip_y", MessageId::BRUSH_SETTINGS_FLIP_VERTICAL, SettingHome::Tip, NumericControl::percent, |b| b.is_stamp().then_some(&mut b.shape.flip_y_probability)).editor().neutral(0.0),
    Definition::field("material_hardness", MessageId::TOOL_SETTING_MATERIAL_HARDNESS, SettingHome::Material, NumericControl::percent, |b| b.contact.as_mut()?.dry.as_mut().map(|d| &mut d.loading)),
    Definition::custom("point_corner", MessageId::TOOL_SETTING_POINT_CORNERS, SettingHome::Material, NumericControl::percent, point_corner, set_point_corner).editor().neutral(0.0),
    Definition::custom("point_shift", MessageId::TOOL_SETTING_SHIFT_SHADING, SettingHome::Material, either_way, point_shift, set_point_shift).editor().neutral(0.0),
    Definition::field("point_softness", MessageId::TOOL_SETTING_POINT_SOFTNESS, SettingHome::Material,
        || NumericControl { min: 0.005, soft_min: 0.005, max: 0.8, soft_max: 0.8, ..NumericControl::percent() }, |b| b.contact.as_mut()?.dry.as_mut().map(|d| &mut d.softness)).editor().neutral(0.1),
    Definition::field("streak_count", MessageId::TOOL_SETTING_STREAK_COUNT, SettingHome::Tip,
        || NumericControl { slider_snap: crate::NumericSliderSnap::Resolution, ..NumericControl::number(1.0, 128.0, 1.0, 0) },
        |b| wet_contact(b).map(|contact| &mut contact.fibers)).editor().neutral(24.0),
    Definition::field("watercolor_ridge", MessageId::TOOL_SETTING_WATERCOLOR_RIDGE, SettingHome::Watercolor,
        || NumericControl::number(0.0, 4.0, 0.01, 2).unit("×"), |b| b.contact.as_mut().filter(|_| b.execution == BrushExecution::Watercolor).map(|contact| &mut contact.ridge)).editor().neutral(1.0),
    Definition::field("edge_roughness", MessageId::TOOL_SETTING_BLOTS, SettingHome::Tip, NumericControl::percent, |b| wet_contact(b).map(|c| &mut c.edge_roughness)).neutral(0.0),
    Definition::field("edge_scale_px", MessageId::TOOL_SETTING_BLOT_SIZE, SettingHome::Tip,
        || from_table(Engine::Ink, "edge_scale_px", NumericControl { mapping: crate::NumericMapping::Log, ..NumericControl::number(0.0, 256.0, 0.1, 1).unit("px") }),
        |b| wet_contact(b).filter(|c| c.edge_relative == 0.0).map(|c| &mut c.edge_scale)).editor().neutral(2.0),
    Definition::field("streak_strength", MessageId::TOOL_SETTING_STREAK_STRENGTH, SettingHome::Tip, NumericControl::percent, |b| ink(b).map(|c| &mut c.fiber_strength)).editor().neutral(0.0),
    Definition::field(
        "edge_size", MessageId::TOOL_SETTING_BLOT_SIZE, SettingHome::Tip,
        || NumericControl { min: 0.02, soft_min: 0.02, max: 1., soft_max: 0.5, ..NumericControl::percent() },
        |b| b.contact.as_mut().filter(|c| c.edge_relative > 0.0).map(|c| &mut c.edge_relative),
    ),
    Definition::field("grain_depth", MessageId::TOOL_SETTING_GRAIN_DEPTH, SettingHome::Texture, NumericControl::percent, |b| b.grain.as_mut().map(|g| &mut g.depth)),
    Definition::field("paper_pressure", MessageId::BRUSH_SETTINGS_TEXTURE_FILL_SPEED, SettingHome::Texture, NumericControl::percent,
        |b| if b.execution == BrushExecution::Dry && (b.grain.is_some() || !draws_ink(b)) { b.contact.as_mut().map(|c| &mut c.pressure_gain) } else { None }).editor().neutral(0.65),
    Definition::field("grain_fill_gaps", MessageId::BRUSH_SETTINGS_TEXTURE_FILL_GAPS, SettingHome::Texture, || NumericControl { max: 4.0, soft_max: 2.0, ..NumericControl::percent() }, |b| grain(b, |g| &mut g.contact_fill)).editor().neutral(1.0),
    Definition::field("grain_interior_streaks", MessageId::BRUSH_SETTINGS_TEXTURE_INTERIOR_STREAKS, SettingHome::Texture, NumericControl::percent, |b| grain(b, |g| &mut g.interior_streaks)).editor().neutral(0.0),
    Definition::field("grain_edge_softness", MessageId::BRUSH_SETTINGS_TEXTURE_EDGE_SOFTNESS, SettingHome::Texture, || NumericControl { min: 0.005, soft_min: 0.005, ..NumericControl::percent() }, |b| grain(b, |g| &mut g.edge_softness)).editor().neutral(layer_core::DEFAULT_EDGE_SOFTNESS),
    Definition::field("grain_contact_rim_relief", MessageId::BRUSH_SETTINGS_TEXTURE_DRIER_EDGES, SettingHome::Texture, || NumericControl { max: 2.0, soft_max: 2.0, ..NumericControl::percent() }, |b| grain(b, |g| &mut g.contact_rim_relief)).editor().neutral(layer_core::DEFAULT_CONTACT_RIM_RELIEF),
    Definition::field("grain_contact_gain", MessageId::BRUSH_SETTINGS_TEXTURE_FILL_SPEED, SettingHome::Texture, four_times, |b| grain(b, |g| &mut g.contact_gain)).editor().neutral(1.0),
    Definition::field("grain_contact_contrast", MessageId::BRUSH_SETTINGS_TEXTURE_HIGH_SPOTS, SettingHome::Texture, four_times, |b| grain(b, |g| &mut g.contact_contrast)).editor().neutral(1.0),
    Definition::field("grain_contact_rim_fade", MessageId::BRUSH_SETTINGS_TEXTURE_DRIER_EDGE_WIDTH, SettingHome::Texture, || NumericControl { min: 0.01, soft_min: 0.01, ..NumericControl::percent() }, |b| grain(b, |g| &mut g.contact_rim_fade)).editor().neutral(layer_core::DEFAULT_CONTACT_RIM_FADE),
    Definition::field("grain_texture_width", MessageId::BRUSH_SETTINGS_TEXTURE_WIDTH, SettingHome::Texture, || NumericControl { min: 0.05, soft_min: 0.2, max: 16.0, soft_max: 4.0, mapping: crate::NumericMapping::LogMiddle { middle: 1. }, ..NumericControl::percent() }, |b| grain(b, |g| &mut g.texture_width)).editor().neutral(1.0),
    Definition::field("grain_spread_with_pressure", MessageId::BRUSH_SETTINGS_TEXTURE_SPREAD_WITH_PRESSURE, SettingHome::Texture, || NumericControl { min: -1.0, soft_min: -1.0, max: 2.0, soft_max: 2.0, ..NumericControl::percent() }, |b| grain(b, |g| &mut g.spread_with_pressure)).editor().neutral(0.0),
    Definition::field("grain_repeat_length", MessageId::BRUSH_SETTINGS_TEXTURE_REPEAT_LENGTH, SettingHome::Texture, || NumericControl { soft_min: 1.0, ..NumericControl::number(0.25, 64.0, 0.5, 1).unit("×") }, |b| grain(b, |g| &mut g.repeat_length)).editor().neutral(layer_core::DEFAULT_REPEAT_LENGTH),
    Definition::field("grain_paper_tooth", MessageId::BRUSH_SETTINGS_TEXTURE_PAPER_TOOTH, SettingHome::Texture, NumericControl::percent, |b| grain(b, |g| &mut g.paper_tooth)).editor().neutral(0.0),
    Definition::custom("grain_depth@random", MessageId::BRUSH_SETTINGS_TEXTURE_STRENGTH_VARIATION, SettingHome::Texture, NumericControl::percent,
        |b| variation(b, "grain_depth@random"), |b, v| set_variation(b, "grain_depth@random", v)).editor().neutral(0.0),
    Definition::field(
        "grain_scale", MessageId::BRUSH_SETTINGS_TEXTURE_SCALE, SettingHome::Texture,
        || NumericControl {
            min: f64::from(layer_core::MIN_GRAIN_SCALE), soft_min: 0.05, max: 16., soft_max: 4.,
            mapping: crate::NumericMapping::LogMiddle { middle: 1. },
            ..NumericControl::percent()
        },
        |b| grain(b, |g| &mut g.scale),
    ).neutral(1.0),
    Definition::field(
        "grain_rotation",
        MessageId::BRUSH_SETTINGS_TEXTURE_ROTATION,
        SettingHome::Texture,
        || NumericControl {
            scale: 180.0 / std::f64::consts::PI,
            step: std::f64::consts::PI / 180.0,
            resolution: 0.0001,
            digits: 0,
            soft_min: -std::f64::consts::PI,
            soft_max: std::f64::consts::PI,
            ..NumericControl::number(-std::f64::consts::TAU, std::f64::consts::TAU, 0.01, 2).unit("°")
        },
        |b| grain(b, |g| &mut g.rotation_radians),
    ).neutral(0.0),
    Definition::field("grain_brightness", MessageId::BRUSH_SETTINGS_TEXTURE_BRIGHTNESS, SettingHome::Texture, either_way, |b| grain(b, |g| &mut g.brightness)).neutral(0.0),
    Definition::field("grain_contrast", MessageId::BRUSH_SETTINGS_TEXTURE_CONTRAST, SettingHome::Texture, either_way, |b| grain(b, |g| &mut g.contrast)).neutral(0.0),
    Definition::field("grain_grows", MessageId::BRUSH_SETTINGS_TEXTURE_GROWS, SettingHome::Texture, NumericControl::percent, |b| grain(b, |g| &mut g.scale_with_size)).neutral(0.0),
    Definition::field("grain_turns", MessageId::BRUSH_SETTINGS_TEXTURE_TURNS, SettingHome::Texture, either_way, |b| grain(b, |g| &mut g.rotate_with_stroke)).neutral(0.0),
    Definition::field("stamp_hue_jitter", MessageId::BRUSH_SETTINGS_STAMP_HUE_VARIATION, SettingHome::Color, NumericControl::percent, |b| can_paint_color(b).then_some(&mut b.color_dynamics.stamp_hue_jitter)).editor().neutral(0.0),
    Definition::field("stamp_saturation_jitter", MessageId::BRUSH_SETTINGS_STAMP_SATURATION_VARIATION, SettingHome::Color, NumericControl::percent, |b| can_paint_color(b).then_some(&mut b.color_dynamics.stamp_saturation_jitter)).editor().neutral(0.0),
    Definition::field("stamp_lightness_jitter", MessageId::BRUSH_SETTINGS_STAMP_LIGHTNESS_VARIATION, SettingHome::Color, NumericControl::percent, |b| can_paint_color(b).then_some(&mut b.color_dynamics.stamp_lightness_jitter)).editor().neutral(0.0),
    Definition::field("stamp_secondary_jitter", MessageId::BRUSH_SETTINGS_STAMP_SECONDARY_VARIATION, SettingHome::Color, NumericControl::percent, |b| can_paint_color(b).then_some(&mut b.color_dynamics.stamp_secondary_jitter)).editor().neutral(0.0),
    Definition::custom("hue_shift", MessageId::BRUSH_SETTINGS_HUE_SHIFT, SettingHome::Color, || NumericControl { scale: 360.0, step: 1.0 / 360.0, digits: 0, unit: "°".into(), ..either_way() }, |b| color_shift(b, BrushTarget::Hue), |b, v| set_color_shift(b, BrushTarget::Hue, v)).editor().neutral(0.0),
    Definition::custom("saturation_shift", MessageId::BRUSH_SETTINGS_SATURATION_SHIFT, SettingHome::Color, either_way, |b| color_shift(b, BrushTarget::Saturation), |b, v| set_color_shift(b, BrushTarget::Saturation, v)).editor().neutral(0.0),
    Definition::custom("lightness_shift", MessageId::BRUSH_SETTINGS_LIGHTNESS_SHIFT, SettingHome::Color, either_way, |b| color_shift(b, BrushTarget::Lightness), |b, v| set_color_shift(b, BrushTarget::Lightness, v)).editor().neutral(0.0),
    Definition::custom("second_color_mix", MessageId::BRUSH_SETTINGS_SECOND_COLOR_AMOUNT, SettingHome::Color, NumericControl::percent, |b| color_shift(b, BrushTarget::SecondaryColor), |b, v| set_color_shift(b, BrushTarget::SecondaryColor, v)).editor().neutral(0.0),
    Definition::field("stroke_hue_jitter", MessageId::BRUSH_SETTINGS_STROKE_HUE_VARIATION, SettingHome::Color, NumericControl::percent, |b| can_paint_color(b).then_some(&mut b.color_dynamics.stroke_hue_jitter)).editor().neutral(0.0),
    Definition::field("stroke_saturation_jitter", MessageId::BRUSH_SETTINGS_STROKE_SATURATION_VARIATION, SettingHome::Color, NumericControl::percent, |b| can_paint_color(b).then_some(&mut b.color_dynamics.stroke_saturation_jitter)).editor().neutral(0.0),
    Definition::field("stroke_lightness_jitter", MessageId::BRUSH_SETTINGS_STROKE_LIGHTNESS_VARIATION, SettingHome::Color, NumericControl::percent, |b| can_paint_color(b).then_some(&mut b.color_dynamics.stroke_lightness_jitter)).editor().neutral(0.0),
    Definition::field("stroke_secondary_jitter", MessageId::BRUSH_SETTINGS_STROKE_SECONDARY_VARIATION, SettingHome::Color, NumericControl::percent, |b| can_paint_color(b).then_some(&mut b.color_dynamics.stroke_secondary_jitter)).editor().neutral(0.0),
    Definition::custom("follow_direction", MessageId::TOOL_SETTING_FOLLOW_DIRECTION, SettingHome::Tip, either_way,
        |b| Some(b.shape.follow_direction), |b, v| follow(b, v, |shape| &mut shape.follow_direction)).editor().neutral(0.0),
    Definition::custom("follow_tilt", MessageId::TOOL_SETTING_FOLLOW_TILT, SettingHome::Tip, NumericControl::percent,
        |b| Some(b.shape.follow_tilt), |b, v| follow(b, v, |shape| &mut shape.follow_tilt)).editor().neutral(0.0),
    Definition::field("follow_twist", MessageId::TOOL_SETTING_FOLLOW_TWIST, SettingHome::Tip, NumericControl::percent, |b| Some(&mut b.shape.follow_twist)).editor().neutral(0.0),
    Definition::field("tilt_gradation", MessageId::BRUSH_SETTINGS_TILT_GRADATION, SettingHome::Tip, NumericControl::percent, |b| b.is_stamp().then_some(&mut b.shape.tilt_gradation)).neutral(0.0),
    Definition::field("alpha_threshold", MessageId::BRUSH_SETTINGS_THRESHOLD, SettingHome::Blending, NumericControl::percent, |b| (b.is_stamp() || liquifies(b) || b.execution == BrushExecution::Smudge).then_some(&mut b.rendering.alpha_threshold)).neutral(0.0),
    Definition::field("paint", MessageId::TOOL_SETTING_PAINT, SettingHome::Mixing, NumericControl::percent, |b| (!b.is_stamp() && mixes_color(b)).then_some(&mut b.wet_mix.amount_of_paint)),
    Definition::field("dilution", MessageId::TOOL_SETTING_DILUTION, SettingHome::Mixing, NumericControl::percent, |b| mixes_color(b).then_some(&mut b.wet_mix.dilution)),
    Definition::field("charge", MessageId::TOOL_SETTING_CHARGE, SettingHome::Mixing, NumericControl::percent, |b| b.is_stamp().then_some(&mut b.wet_mix.charge)).editor().neutral(1.0),
    Definition::field("attack", MessageId::TOOL_SETTING_ATTACK, SettingHome::Mixing, NumericControl::percent, |b| b.is_stamp().then_some(&mut b.wet_mix.attack)).editor().neutral(1.0),
    Definition::field("pull", MessageId::TOOL_SETTING_PULL, SettingHome::Mixing, NumericControl::percent, |b| mixes_color(b).then_some(&mut b.wet_mix.pull)),
    Definition::field("charge_depletion", MessageId::TOOL_SETTING_PAINT_FADE, SettingHome::Mixing, NumericControl::percent, |b| b.is_stamp().then_some(&mut b.wet_mix.charge_depletion)).editor().neutral(0.0),
    Definition::field("ink_depletion", MessageId::TOOL_SETTING_PAINT_FADE, SettingHome::Stroke,
        || NumericControl { mapping: crate::NumericMapping::LogMiddle { middle: 0.01 }, step: 0.0001, resolution: 0.0001, digits: 2, ..NumericControl::percent() },
        |b| ink(b).map(|c| &mut c.depletion)).editor().neutral(0.0),
    Definition::field("blur", MessageId::TOOL_SETTING_BLUR, SettingHome::Mixing, NumericControl::percent, |b| b.is_stamp().then_some(&mut b.wet_mix.blur)).editor().neutral(0.0),
    Definition::field("wetness_jitter", MessageId::TOOL_SETTING_WETNESS_VARIATION, SettingHome::Mixing, NumericControl::percent, |b| b.is_stamp().then_some(&mut b.wet_mix.wetness_jitter)).editor().neutral(0.0),
    Definition::field("over_paint", MessageId::TOOL_SETTING_OVER_PAINT, SettingHome::Mixing, either_way, |b| b.is_stamp().then_some(&mut b.wet_mix.over_paint)).editor().neutral(0.0),
    Definition::field("average_pickup", MessageId::TOOL_SETTING_AVERAGE_PICKUP, SettingHome::Mixing, NumericControl::percent, |b| b.is_stamp().then_some(&mut b.wet_mix.average)).editor().neutral(0.0),
    Definition::custom("persistence", MessageId::TOOL_SETTING_PERSISTENCE, SettingHome::Mixing, four_times, get_persistence, set_persistence).neutral(0.0),
    Definition::field("pressure_refill", MessageId::TOOL_SETTING_PRESSURE_REFILL, SettingHome::Mixing, NumericControl::percent, |_| None).neutral(0.0),
    Definition::field("blend_rate", MessageId::TOOL_SETTING_BLEND_RATE, SettingHome::Blender, blending_speed, |b| blender(b, |_| true).then_some(&mut b.blender.rate)),
    Definition::field("spread", MessageId::TOOL_SETTING_SPREAD, SettingHome::Blender, NumericControl::percent, |b| blender(b, |kind| !matches!(kind, BlenderKind::Knife | BlenderKind::Marbling)).then_some(&mut b.blender.reach)),
    Definition::field("streaks", MessageId::TOOL_SETTING_STREAKS, SettingHome::Blender, NumericControl::percent, |b| blender(b, |kind| matches!(kind, BlenderKind::Soft | BlenderKind::Bristle | BlenderKind::Knife)).then_some(&mut b.blender.character)),
    Definition::field("streak_fineness", MessageId::TOOL_SETTING_FINE_STREAKS, SettingHome::Blender, NumericControl::percent, |b| blender(b, BlenderKind::touches_paper).then_some(&mut b.blender.scale)).editor().neutral(0.0),
    Definition::field("blend_lift", MessageId::TOOL_SETTING_LIFT_PAINT, SettingHome::Blender,
        || from_table(Engine::Blend, "blend_lift", NumericControl { soft_max: 4.0, ..NumericControl::percent() }), |b| blender(b, BlenderKind::lifts).then_some(&mut b.blender.lift)).editor().neutral(0.0),
    Definition::field("blend_pressure", MessageId::TOOL_SETTING_PAPER_CONTACT, SettingHome::Texture,
        || from_table(Engine::Blend, "blend_pressure", NumericControl::percent()), |b| rubbed_paper(b).map(|blender| &mut blender.pressure_gain)).editor().neutral(1.4),
    Definition::field("blend_contact_softness", MessageId::TOOL_SETTING_CONTACT_SOFTNESS, SettingHome::Texture,
        || from_table(Engine::Blend, "blend_contact_softness", NumericControl::percent()), |b| rubbed_paper(b).map(|blender| &mut blender.engagement)).editor().neutral(0.1),
    Definition::field("blend_rim", MessageId::TOOL_SETTING_BLEND_LESS_AT_EDGES, SettingHome::Texture, NumericControl::percent, |b| rubbed_paper(b).map(|blender| &mut blender.recess)).editor().neutral(0.4),
    Definition::field("sharpness", MessageId::TOOL_SETTING_SHARPNESS, SettingHome::Blender, four_times, |b| blender(b, |kind| kind == BlenderKind::Sharpen).then_some(&mut b.blender.character)),
    Definition::field("texture_kept", MessageId::TOOL_SETTING_TEXTURE_KEPT, SettingHome::Blender, NumericControl::percent, |b| blender(b, |kind| kind == BlenderKind::TextureKeeping).then_some(&mut b.blender.character)),
    Definition::field("blend_lightness", MessageId::TOOL_SETTING_BLEND_LIGHTNESS, SettingHome::Blender, NumericControl::percent, |b| blender(b, |kind| kind == BlenderKind::Hue).then_some(&mut b.blender.character)),
    Definition::field("grit", MessageId::TOOL_SETTING_GRIT, SettingHome::Blender, NumericControl::percent, |b| blender(b, |kind| kind == BlenderKind::Scatter).then_some(&mut b.blender.character)),
    Definition::field("stretch", MessageId::TOOL_SETTING_STRETCH, SettingHome::Blender, four_times, |b| blender(b, |kind| matches!(kind, BlenderKind::Painterly | BlenderKind::Crystal)).then_some(&mut b.blender.character)),
    Definition::field("swirl", MessageId::TOOL_SETTING_SWIRL, SettingHome::Blender, four_times, |b| blender(b, |kind| kind == BlenderKind::Marbling).then_some(&mut b.blender.character)),
    Definition::field("edge_keeping", MessageId::TOOL_SETTING_EDGE_KEEPING, SettingHome::Blender, NumericControl::percent, |b| blender(b, |kind| kind == BlenderKind::Comb).then_some(&mut b.blender.character)),
    Definition::custom("detail", MessageId::TOOL_SETTING_DETAIL, SettingHome::Blender, NumericControl::percent, get_detail, set_detail),
    Definition::field("detail_size", MessageId::TOOL_SETTING_DETAIL_SIZE, SettingHome::Blender, NumericControl::percent, |b| blender(b, |kind| kind == BlenderKind::TextureKeeping).then_some(&mut b.blender.scale)),
    Definition::field("cell_size", MessageId::TOOL_SETTING_CELL_SIZE, SettingHome::Blender, NumericControl::percent, |b| blender(b, |kind| kind == BlenderKind::Crystal).then_some(&mut b.blender.scale)),
    Definition::field("dither_cell_size", MessageId::TOOL_SETTING_CELL_SIZE, SettingHome::Blender, blender_cell_size, |b| blender(b, |kind| kind == BlenderKind::Dither).then_some(&mut b.blender.cell_size)),
    Definition::field("scatter_cell_size", MessageId::TOOL_SETTING_CELL_SIZE, SettingHome::Blender, blender_cell_size, |b| blender(b, |kind| kind == BlenderKind::Scatter).then_some(&mut b.blender.cell_size)),
    Definition::field("swirl_size", MessageId::TOOL_SETTING_SWIRL_SIZE, SettingHome::Blender, NumericControl::percent, |b| blender(b, |kind| kind == BlenderKind::Marbling).then_some(&mut b.blender.scale)),
    Definition::field("edge_width", MessageId::TOOL_SETTING_EDGE_WIDTH, SettingHome::Watercolor, || NumericControl::number(0.0, 32.0, 1.0, 1).unit("px"), |b| (b.execution == BrushExecution::Watercolor).then_some(&mut b.rendering.edge_width)).neutral(0.0),
    Definition::field("water_load", MessageId::TOOL_SETTING_WATER_LOAD, SettingHome::Watercolor, NumericControl::percent, |b| b.transport.as_mut().map(|t| &mut t.water_load)),
    Definition::field("watercolor_character", MessageId::TOOL_SETTING_WATERCOLOR_CHARACTER, SettingHome::Watercolor, NumericControl::percent, |b| b.contact.as_mut().filter(|_| b.execution == BrushExecution::Watercolor).map(|c| &mut c.fiber_strength)),
    Definition::custom("watercolor_character_scale", MessageId::TOOL_SETTING_WATERCOLOR_CHARACTER, SettingHome::Watercolor, || NumericControl { max: 4., soft_max: 2., ..NumericControl::percent() }, get_watercolor_character, set_watercolor_character),
    Definition::custom("watercolor_edge_softness", MessageId::TOOL_SETTING_WATERCOLOR_EDGE_SOFTNESS, SettingHome::Watercolor, NumericControl::percent, get_edge_softness, set_edge_softness),
    Definition::field("watercolor_capacity", MessageId::TOOL_SETTING_WATERCOLOR_CAPACITY, SettingHome::Watercolor, || from_table(Engine::Watercolor, "watercolor_capacity", NumericControl { soft_min: 0.25, soft_max: 4., ..NumericControl::percent() }), |b| b.transport.as_mut().map(|t| &mut t.capacity)),
    Definition::field("distortion", MessageId::TOOL_SETTING_DISTORTION, SettingHome::Liquify, NumericControl::percent, |b| (b.execution == BrushExecution::Liquify && b.deform.mode != LiquifyMode::Reconstruct).then_some(&mut b.deform.distortion)),
    Definition::field("momentum", MessageId::TOOL_SETTING_MOMENTUM, SettingHome::Liquify, NumericControl::percent, |b| (b.execution == BrushExecution::Liquify && b.deform.mode != LiquifyMode::Reconstruct).then_some(&mut b.deform.momentum)),
    Definition::field(
        "smoothing_strength",
        MessageId::TOOL_SETTING_SMOOTHING,
        SettingHome::Smoothing,
        || NumericControl {
            mapping: crate::NumericMapping::LogMiddle { middle: 0.16 },
            step: 0.01, resolution: 0.01, digits: 0,
            slider_snap: crate::NumericSliderSnap::Resolution,
            ..NumericControl::percent().unit("")
        },
        |b| Some(&mut b.stabilization.strength),
    ).headed(None).neutral(0.0),
    Definition::field("pressure_smoothing", MessageId::BRUSH_SETTINGS_PRESSURE_SMOOTHING, SettingHome::Smoothing, NumericControl::percent,
        |b| Some(&mut b.stabilization.pressure_smoothing)).headed(None).editor().neutral(0.0),
    Definition::custom(
        "fade_steps",
        MessageId::BRUSH_SETTINGS_FADE_STEPS,
        SettingHome::Pen,
        || NumericControl {
            soft_max: 200.0,
            resolution: 1.0,
            slider_snap: crate::NumericSliderSnap::Resolution,
            ..NumericControl::number(0.0, LONGEST_FADE as f64, 1.0, 0)
        },
        |b| Some(fade_steps(b)),
        set_fade_steps,
    ).editor().neutral(0.0),
    Definition::custom(
        "second_strength",
        MessageId::BRUSH_SETTINGS_MODE_STRENGTH,
        SettingHome::SecondTip,
        NumericControl::percent,
        get_second_strength,
        set_second_strength,
    ).editor(),
    Definition::custom(
        "second_size_offset",
        MessageId::BRUSH_SETTINGS_EXTRA_SIZE,
        SettingHome::SecondTip,
        || NumericControl { soft_min: -200.0, soft_max: 200.0, resolution: 1.0, ..NumericControl::number(-layer_core::MAX_SECOND_SIZE_OFFSET, layer_core::MAX_SECOND_SIZE_OFFSET, 1.0, 0).unit("px") },
        |b| b.is_stamp().then(|| b.second_brush.as_ref().map_or(0.0, |second| second.size_offset as f32)),
        |b, value| second_brush(b).map(|second| if second.size_offset as f32 != value { second.size_offset = value.into() }).is_some(),
    ).editor().neutral(0.0),
    Definition::custom(
        "second_size",
        MessageId::BRUSH_SETTINGS_SIZE,
        SettingHome::SecondTip,
        || NumericControl { min: 0.0, soft_min: 0.05, max: layer_core::MAX_SECOND_SIZE_RATIO, soft_max: 7.0, ..NumericControl::percent() },
        get_second_size,
        set_second_size,
    ).editor(),
    Definition::custom(
        "second_rotation_jitter",
        MessageId::TOOL_SETTING_ROTATION_JITTER,
        SettingHome::SecondTip,
        || NumericControl { max: 2.0, ..NumericControl::percent() },
        get_second_rotation_jitter,
        set_second_rotation_jitter,
    ).editor().neutral(0.0),
];

fn blender(b: &BrushSnapshot, kind: fn(BlenderKind) -> bool) -> bool {
    b.execution == BrushExecution::Smudge && kind(b.blender.kind)
}

fn blending_speed() -> NumericControl {
    NumericControl { kind: crate::NumericKind::Slider, soft_max: 100.0, mapping: crate::NumericMapping::LogMiddle { middle: 20.0 }, ..NumericControl::number(0.0, 1000.0, 1.0, 1).unit("×") }
}

fn turn() -> NumericControl {
    NumericControl {
        scale: 180.0 / std::f64::consts::PI,
        step: std::f64::consts::PI / 180.0,
        resolution: 0.0001,
        digits: 0,
        min: -1e4, soft_min: -std::f64::consts::PI, max: 1e4, soft_max: std::f64::consts::PI,
        ..NumericControl::number(-std::f64::consts::PI, std::f64::consts::PI, 0.01, 2).unit("°")
    }
}

fn from_table(engine: Engine, word: &str, control: NumericControl) -> NumericControl {
    let word = layer_core::recipe::table::setting_on(engine, word).expect("a word of the engine");
    NumericControl { min: word.min, max: word.max, soft_min: control.soft_min.max(word.min), soft_max: control.soft_max.min(word.max), ..control }
}

fn either_way() -> NumericControl { NumericControl { min: -1., soft_min: -1., ..NumericControl::percent() } }

fn four_times() -> NumericControl {
    NumericControl { max: 4., soft_max: 4., ..NumericControl::percent() }
}

fn taper_widths() -> NumericControl {
    NumericControl {
        soft_max: 50.,
        mapping: crate::NumericMapping::LogMiddle { middle: 4. },
        ..NumericControl::number(0., f64::from(BrushTaper::MAX_FIXED_WIDTHS), 0.1, 1)
    }
}

fn taper_share() -> NumericControl {
    let max = f64::from(BrushTaper::MAX_PROPORTIONAL_SHARE);
    NumericControl { max, soft_max: max, ..NumericControl::percent() }
}

pub fn shapes_taper(id: &str) -> bool {
    matches!(row(id), TAPER_START | TAPER_END | "taper_pointiness")
}

pub fn shapes_dab(id: &str) -> bool {
    matches!(id, "size" | "flow" | "strength" | "watercolor_strength" | "opacity" | "hardness" | "roundness" | "thickness" | "angle" | "grain_depth" | "material_hardness")
}

pub(crate) fn controls(preset: u32, brush: &BrushSnapshot, localizer: &Localizer) -> Vec<ToolSetting> {
    controls_that(preset, brush, localizer, |_, _| true)
}

pub(crate) fn figure_controls(preset: u32, brush: &BrushSnapshot, localizer: &Localizer) -> impl Iterator<Item = ToolSetting> {
    controls_that(preset, brush, localizer, |id, _| id == "size" || id == "opacity" && !stays_folded(id, brush)).into_iter().map(ToolSetting::ungrouped)
}

pub(crate) fn controls_that(preset: u32, brush: &BrushSnapshot, localizer: &Localizer, keep: impl Fn(&str, SettingHome) -> bool) -> Vec<ToolSetting> {
    settings(preset, brush, localizer, true, DEFINITIONS.iter(), keep)
}

pub(crate) fn control(preset: u32, brush: &BrushSnapshot, id: &str, localizer: &Localizer) -> Option<ToolSetting> {
    settings(preset, brush, localizer, true, std::iter::once(definition(id)?), |_, _| true).pop()
}

pub(crate) fn applicable(preset: u32, brush: &BrushSnapshot, localizer: &Localizer) -> Vec<ToolSetting> {
    applicable_that(preset, brush, localizer, |_| true)
}

pub(crate) fn applicable_that(preset: u32, brush: &BrushSnapshot, localizer: &Localizer, keep: impl Fn(&str) -> bool) -> Vec<ToolSetting> {
    settings(preset, brush, localizer, false, DEFINITIONS.iter(), |id, _| keep(id))
}

fn settings(preset: u32, brush: &BrushSnapshot, localizer: &Localizer, panel: bool, among: impl Iterator<Item = &'static Definition>,
    keep: impl Fn(&str, SettingHome) -> bool) -> Vec<ToolSetting> {
    let profile = profiles::control_profile(preset, brush);
    let replaced = if carries_by_persistence(preset, brush) { "pull" } else { "persistence" };
    let joined = is_second_brush_mode(shown_second_mode(preset, brush, StrokeUse::default()));
    let mut probe = Probe::default();
    let mut controls = among
        .enumerate()
        .filter_map(|(index, d)| {
            if !joined && matches!(d.access, Access::SecondTip(_)) || !d.applicable(brush) { return None; }
            let section = profile.section(d.id, brush);
            let home = section.map_or(d.home, |(_, home)| home);
            if !keep(row(d.id), home) || panel && d.panel_hidden(brush) || !second_tip_shows(preset, d.id, brush) { return None; }
            if is_color_setting(d.id) && !paints_color_for(preset, brush) { return None; }
            if brush.is_stamp() && is_stamp_mixing_setting(d.id) && !paints_color_for(preset, brush)
                && !(matches!(d.id, "pull" | "persistence" | "average_pickup") && brush.moves_paint_only()) { return None; }
            if d.id == replaced || d.id == "spread" && get_detail(brush).is_some() || d.id == "fade_steps" && !offers_fade(brush) { return None; }
            let value = d.read(brush, &mut probe)?;
            let rank = match d.id {
                "size" => Some(0),
                "flow" | "strength" | "watercolor_strength" => Some(1),
                id => profile.primary_rank(row(id)).map(|i| i + 2),
            };
            let group = if rank.is_some() { None } else { section.map_or(d.heading, |(_, home)| Some(home.heading())) };
            let order = rank.map_or((1, group_order(group.map_or("", MessageId::key)), section.map_or(index, |(i, _)| i)),
                |rank| (0, rank, 0));
            let id = row(d.id);
            let mut numeric = d.numeric(brush);
            numeric.on_screen = d.id == "size" && brush.sizes_on_screen();
            Some((order, ToolSetting { preview: false,
                id,
                label: short_name(d.id, d.label, localizer),
                label_id: d.label,
                group_id: group.map_or("", MessageId::key),
                group: group.map(|id| localizer.text(id)).unwrap_or_else(|| Arc::from("")),
                numeric,
                value,
                details: ToolSettingDetails { home: Some(home), ..Default::default() },
            }))
        })
        .collect::<Vec<_>>();
    controls.sort_unstable_by_key(|(order, _)| *order);
    controls.into_iter().map(|(_, field)| field).collect()
}

pub(crate) fn edit(brush: &BrushSnapshot, id: &str, value: f32, localizer: &Localizer) -> Result<BrushSnapshot, String> {
    edit_value(brush, id, value).map_err(|reason| reason.message(localizer))
}

pub(crate) fn edit_value(brush: &BrushSnapshot, id: &str, value: f32) -> Result<BrushSnapshot, crate::WorkspaceValidationError> {
    if id == COLOR_MIXING {
        let space = ColorMixSpace::ALL
            .into_iter()
            .find(|space| f32::from(*space as u8) == value)
            .ok_or("Unknown color mixing")?;
        if !mixes_color(brush) {
            return Err(NOT_MIXING.into());
        }
        let mut next = brush.clone();
        next.wet_mix.mix_space = space;
        return Ok(next);
    }
    if let Some(own) = own_setting(id).filter(|own| choice(own).is_some()) {
        let mut next = brush.clone();
        let second = second_brush(&mut next).ok_or("This setting is not used by the selected tool")?;
        *second.brush = edit_value(&second.brush, own, value)?;
        validate_settled(&next)?;
        return Ok(next);
    }
    if let Some(choice) = choice(id) {
        if !choice.applies(brush) { return Err(if id == TAPER { NOT_TAPERING } else { "This setting is not used by the selected tool" }.into()); }
        let mut next = brush.clone();
        let option = (value.fract() == 0. && (0. ..=255.).contains(&value)).then_some(value as u8);
        let offered = |option: u8| if choice.toggle { option <= 1 } else {
            let options = if matches!(choice.id, "grain_placement" | "grain_mode" | "blend_kind") { choice.options_for(brush) } else { (choice.options)() };
            options.iter().any(|(v, _)| *v == option)
                || (choice.id == "second_mode" && RETIRED_SECOND_MODES.contains(&option))
                || (choice.id == "grain_mode" && brush.shape.amplitude_law == layer_core::AmplitudeLaw::OneSided
                    && GrainBlendMode::from_u8(option).is_some_and(|m| m != GrainBlendMode::Contact))
        };
        if !option.is_some_and(|option| offered(option) && (choice.set)(&mut next, option)) {
            return Err("Unknown choice".into());
        }
        validate_settled(&next)?;
        return Ok(next);
    }
    if let Some(entry) = dynamic(id) {
        self::value(brush, entry.setting).ok_or("This setting is not used by the selected tool")?;
        dynamic_numeric(brush, &entry).validate(value, crate::brush_settings::PenInput::of(entry.sensor).label())?;
        let mut next = brush.clone();
        if !set_dynamic(&mut next, &entry, value) { return Err("The brush has no such pen response".into()); }
        validate_settled(&next)?;
        return Ok(next);
    }
    let id = stored(id, brush);
    let d = DEFINITIONS
        .iter()
        .find(|d| d.id == id)
        .ok_or("Unknown tool setting")?;
    if !words::follows_shared(id, value) { d.numeric(brush).validate(value, d.label)?; }
    let mut next = brush.clone();
    if !d.set(&mut next, value) {
        return Err("This setting is not used by the selected tool".into());
    }
    validate_settled(&next)?;
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_core::{DefaultBrushPreset, default_brush};

    #[test]
    fn a_speed_dynamic_spans_drawing_speeds_and_keeps_an_authored_range() {
        let brush = default_brush(DefaultBrushPreset::Paintbrush);
        let speed = |brush: &BrushSnapshot| brush.mappings.iter().find(|m| m.sensor == BrushSensor::Speed).unwrap().clone();
        let mapped = edit_value(&brush, "size@speed", 0.5).unwrap();
        assert_eq!((speed(&mapped).input_min, speed(&mapped).input_max), (0.0, 2000.0), "a new speed dynamic spans slow to fast strokes in canvas pixels per second");
        let mut authored = mapped.clone();
        let mut mappings = authored.mappings.to_vec();
        mappings.iter_mut().filter(|m| m.sensor == BrushSensor::Speed).for_each(|m| m.input_max = 600.0);
        authored.mappings = mappings.into();
        let edited = edit_value(&authored, "size@speed", 0.8).unwrap();
        assert_eq!(speed(&edited).input_max, 600.0, "changing the amount keeps the brush's own speed range");
        let pressure = edit_value(&brush, "opacity@pressure", 0.5).unwrap();
        assert!(pressure.mappings.iter().any(|m| m.sensor == BrushSensor::Pressure && m.input_max == 1.0));
    }

    #[test]
    fn editing_a_variation_keeps_every_other_mapping_its_place_and_its_curve() {
        let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
        let mut curve = BrushCurve::LINEAR;
        curve.samples.iter_mut().for_each(|sample| *sample = sample.powf(2.0));
        brush = edit_value(&brush, "opacity@tilt", 0.4).unwrap();
        brush = edit_value(&brush, "flow@random", 0.3).unwrap();
        brush = edit_value(&brush, "size@speed", 0.2).unwrap();
        let mut mappings = brush.mappings.to_vec();
        mappings.iter_mut().for_each(|mapping| mapping.curve = curve);
        brush.mappings = mappings.into();
        let before = brush.mappings.to_vec();
        let at = |brush: &BrushSnapshot| brush.mappings.iter().position(|m| m.target == BrushTarget::Flow && m.sensor == BrushSensor::Random);
        let edited = edit_value(&brush, "flow@random", 0.6).unwrap();
        assert_eq!(at(&edited), at(&brush), "the variation keeps its place, so its random sequence stays");
        assert_eq!(edited.mappings.len(), before.len());
        for (index, (old, new)) in before.iter().zip(edited.mappings.iter()).enumerate() {
            assert_eq!(new.curve, curve, "mapping {index} keeps its curve");
            if Some(index) != at(&brush) { assert_eq!(old, new, "mapping {index} stays as it was"); }
        }
        assert_eq!(value(&edited, "flow@random"), Some(0.6));
        let cleared = edit_value(&edited, "flow@random", 0.0).unwrap();
        let rest: Vec<_> = before.iter().filter(|m| !(m.target == BrushTarget::Flow && m.sensor == BrushSensor::Random)).cloned().collect();
        assert_eq!(cleared.mappings.to_vec(), rest, "clearing removes only that variation");
    }

    #[test]
    fn editing_a_variation_keeps_when_it_counts() {
        let brush = default_brush(DefaultBrushPreset::BandedInk);
        let turn = |brush: &BrushSnapshot| brush.mappings.iter().find(|m| m.target == BrushTarget::Rotation).unwrap().clone();
        let edited = edit_value(&brush, "angle@stroke_random", 0.5).unwrap();
        assert_ne!(turn(&edited).output_scale, turn(&brush).output_scale);
        assert_eq!((turn(&edited).rule, turn(&brush).when().len()), (turn(&brush).rule, 1));
    }

    #[test]
    fn variation_rows_edit_random_mappings_and_survive_a_saved_round_trip() {
        let english = Localizer::shared(UiLanguage::English);
        let id = DefaultBrushPreset::Paintbrush as u32;
        let brush = default_brush(DefaultBrushPreset::Paintbrush);
        let rows: Vec<_> = controls(id, &brush, &english).into_iter().map(|control| control.id).collect();
        let mut tools = crate::tools::ToolMemory::default();
        tools.set_texture(id, crate::TipTarget::Primary, crate::SavedBrushTexture::DocumentPaper).unwrap();
        for (row, amount) in [("flow@random", 0.3), ("opacity@random", 0.45), ("grain_depth@random", 0.2)] {
            if row != "grain_depth@random" { assert!(rows.contains(&row), "{row} is a Brush Settings row"); }
            tools.set_override(id, row, amount, &english).unwrap();
        }
        let editing = crate::EditingState { tools, ..Default::default() };
        let restored = crate::EditingState::restore(&serde_json::to_string(&editing).unwrap(), &english);
        assert_eq!(restored.tools.overrides, editing.tools.overrides);
        let configured = restored.tools.brush(id).unwrap();
        for (row, amount) in [("flow@random", 0.3), ("opacity@random", 0.45), ("grain_depth@random", 0.2)] {
            assert_eq!(value(&configured, row), Some(amount), "{row}");
            assert!(controls(id, &configured, &english).iter().any(|control| control.id == row && (control.value - amount).abs() < 1e-6), "{row} shows its saved amount");
        }
    }

    #[test]
    fn compact_action_transport_preserves_exclusive_groups_and_command_rows() {
        let catalog=crate::ui_catalog();
        for group in &catalog.tool_action_groups {
            assert!(!group.label.is_empty());
            for &command in group.commands {
                let action=ToolSettingAction::new(command, true);
                let value=serde_json::to_value(action).unwrap();
                assert_eq!(value["group"],group.id);
                assert_eq!(value["segmented"],group.segmented);
            }
        }
        for row in &catalog.tool_action_rows {
            for &command in row.commands {
                let value=serde_json::to_value(ToolSettingAction::new(command, false)).unwrap();
                assert_eq!(value["row"],row.id);
                assert_eq!(value["icon_only"],row.icon_only);
                assert_eq!(value["hides_disabled"],row.hides_disabled);
            }
        }
        let value=serde_json::to_value(ToolSettingAction::new(crate::CommandId::SelectionAntialias, true)).unwrap();
        assert!(value.get("group").is_none());
        assert!(value.get("row").is_none());
        let metrics=catalog.panel_metrics;
        assert_eq!(metrics.control_radius,metrics.control_height/2.);
        assert!(metrics.compound_spacing<metrics.control_spacing && metrics.control_spacing<metrics.group_spacing);
        assert!(2.*metrics.field_padding<metrics.control_height);
    }

    #[test]
    fn every_brush_setting_and_choice_has_a_short_description_in_every_language() {
        let ids = DEFINITIONS.iter().map(|d| row(d.id)).chain(CHOICES.iter().map(|c| c.id))
            .chain([TAPER, COLOR_MIXING, "tip_order", "secondary_color", "tip_shape", "tip_images", "texture_image"]);
        for id in ids {
            let about = about(id).unwrap_or_else(|| panic!("{id} has no description"));
            let english = Localizer::shared(UiLanguage::English).text(about);
            assert!(english.split_whitespace().count() <= 12, "{id}: {english}");
            for language in UiLanguage::ALL {
                let text = Localizer::shared(language).text(about);
                assert!(!text.is_empty() && text.as_ref() != about.key(), "{language:?} {id}");
                assert!(language == UiLanguage::English || text != english, "{language:?} {id} is untranslated");
            }
        }
    }

    #[test]
    fn option_control_localization_preserves_ids_values_and_numeric_rules() {
        let project = |localizer: &Localizer| {
            let mut selection = crate::SelectionOptions { constraint: crate::SelectionConstraint::Ratio, ..Default::default() };
            let mut controls = selection.controls(localizer);
            controls.extend(selection.edge_controls(localizer, true));
            selection.constraint = crate::SelectionConstraint::Size;
            controls.extend(selection.controls(localizer));
            controls.extend(crate::SelectionBrushOptions::default().controls(localizer, false));
            controls.extend(crate::TonalOptions { tone: 7, ..Default::default() }.controls(localizer));
            controls
        };
        let canonical = project(&Localizer::shared(UiLanguage::English));
        for language in UiLanguage::ALL {
            let controls = project(&Localizer::shared(language));
            assert_eq!(controls.len(), canonical.len());
            for (control, expected) in controls.iter().zip(&canonical) {
                assert_eq!((control.id, control.value, &control.numeric), (expected.id, expected.value, &expected.numeric));
                assert!(!control.label.is_empty());
                control.numeric.validate(control.value, control.label.as_ref()).unwrap();
            }
        }
    }

    #[test]
    fn every_visible_control_accepts_its_default_and_endpoints() {
        for choice in crate::brush_catalog() {
            let brush = default_brush(crate::preset(choice.id).unwrap());
            for control in controls(choice.id, &brush, &Localizer::shared(UiLanguage::English)) {
                assert_eq!(
                    edit(&brush, control.id, control.value, &Localizer::shared(UiLanguage::English)).unwrap(),
                    brush,
                    "{}: {}",
                    choice.label,
                    control.id
                );
                for value in [control.numeric.min as f32, control.numeric.max as f32] {
                    edit(&brush, control.id, value, &Localizer::shared(UiLanguage::English)).unwrap();
                }
            }
        }
    }

    #[test]
    fn taper_controls_appear_only_for_brushes_that_can_taper() {
        let english = Localizer::shared(UiLanguage::English);
        let mut tapering = 0;
        let mut sharpened = Vec::new();
        for choice in crate::brush_catalog() {
            let preset = crate::preset(choice.id).unwrap();
            let mut brush = default_brush(preset);
            let shown = can_taper(&brush);
            tapering += usize::from(shown);
            if can_sharpen(&brush) {
                sharpened.push(preset);
            }
            for (mode, ..) in TAPERS {
                brush.taper.mode = mode;
                let ids: Vec<_> = controls(choice.id, &brush, &english).into_iter().map(|c| c.id).collect();
                let taper_ids = ids.iter().filter(|id| id.starts_with("taper_") && !words::is_word(id)).count();
                assert_eq!(taper_ids, if shown && matches!(mode, TaperMode::Fixed | TaperMode::Proportional) { 3 } else { 0 }, "{} {mode:?}", choice.label);
                assert_eq!(ids.contains(&"corner_sharpness"), can_sharpen(&brush), "{} {mode:?}", choice.label);
                assert_eq!(supports(&brush, TAPER), shown, "{}", choice.label);
            }
        }
        assert_eq!(tapering, 76);
        assert_eq!(
            sharpened,
            [
                DefaultBrushPreset::GPen,
                DefaultBrushPreset::MaruPen,
                DefaultBrushPreset::KaburaPen,
                DefaultBrushPreset::RoughGPen,
                DefaultBrushPreset::BlottyInk,
                DefaultBrushPreset::Monoline,
                DefaultBrushPreset::BlottyInkFlooded,
                DefaultBrushPreset::Fude,
                DefaultBrushPreset::WetInk,
                DefaultBrushPreset::PermanentFineMarker,
                DefaultBrushPreset::Eraser,
                DefaultBrushPreset::FineDaggerAirbrush,
            ],
        );
    }

    #[test]
    fn corner_sharpness_saved_brush_defaults_and_omits_zero() {
        let base = default_brush(DefaultBrushPreset::GPen);
        assert_eq!(base.corner_sharpness, 0.0);
        let saved = serde_json::to_value(&base).unwrap();
        assert!(saved.get("corner_sharpness").is_none());
        let opened: BrushSnapshot = serde_json::from_value(saved).unwrap();
        assert_eq!(opened.corner_sharpness, 0.0);

        let edited = edit_value(&base, "corner_sharpness", 0.65).unwrap();
        assert_eq!(edited.corner_sharpness, 0.65);
        let saved_edited = serde_json::to_value(&edited).unwrap();
        assert_eq!(saved_edited.get("corner_sharpness").and_then(|v| v.as_f64()), Some(0.65_f32 as f64));
        let opened_edited: BrushSnapshot = serde_json::from_value(saved_edited).unwrap();
        assert_eq!(opened_edited.corner_sharpness, 0.65);

        assert!(edit_value(&default_brush(DefaultBrushPreset::Paintbrush), "corner_sharpness", 0.5).is_err());
        assert!(edit_value(&base, "corner_sharpness", 1.2).is_err());
    }

    #[test]
    fn liquify_shows_distortion_and_momentum_for_deformation() {
        let ids = |preset| -> Vec<_> { controls(preset as u32, &default_brush(preset), &Localizer::shared(UiLanguage::English)).iter().map(|c| c.id).collect() };
        for (preset, distortion, momentum) in [
            (DefaultBrushPreset::LiquifyPush, true, true),
            (DefaultBrushPreset::LiquifyTwirl, true, true),
            (DefaultBrushPreset::LiquifyPinch, true, true),
            (DefaultBrushPreset::LiquifyCrystals, true, true),
            (DefaultBrushPreset::LiquifyReconstruct, false, false),
        ] {
            let ids = ids(preset);
            assert!(ids.contains(&"strength"), "{preset:?}");
            assert_eq!(ids.contains(&"distortion"), distortion, "{preset:?}");
            assert_eq!(ids.contains(&"momentum"), momentum, "{preset:?}");
        }
        let crystals = default_brush(DefaultBrushPreset::LiquifyCrystals);
        assert_eq!(edit(&crystals, "distortion", 0.9, &Localizer::shared(UiLanguage::English)).unwrap().deform.distortion, 0.9);
        assert_eq!(edit(&crystals, "momentum", 0.5, &Localizer::shared(UiLanguage::English)).unwrap().deform.momentum, 0.5);
    }

    #[test]
    fn blenders_show_the_controls_their_kind_uses() {
        let english = Localizer::shared(UiLanguage::English);
        let ids = |preset| -> Vec<_> { controls(preset as u32, &default_brush(preset), &english).iter().map(|c| c.id).collect() };
        for (preset, expected, absent) in [
            (DefaultBrushPreset::Smudge, &["pull", "spread", "streaks"][..], &["swirl", "average_pickup"][..]),
            (DefaultBrushPreset::CrystalBlender, &["spread", "stretch", "cell_size"], &["streaks", "swirl_size"]),
            (DefaultBrushPreset::Marbling, &["swirl", "swirl_size"], &["spread", "cell_size"]),
            (DefaultBrushPreset::CombBlender, &["spread", "edge_keeping"], &["streaks"]),
            (DefaultBrushPreset::TextureBlender, &["texture_kept", "detail_size"], &["stretch", "detail"]),
            (DefaultBrushPreset::PainterlyBlender, &["detail", "stretch"], &["spread"]),
            (DefaultBrushPreset::ColorMixer, &["average_pickup", "persistence"], &["pull", "pressure_refill", "spread"]),
            (DefaultBrushPreset::WetBlender, &["average_pickup", "persistence"], &["pull", "pressure_refill", "spread"]),
            (DefaultBrushPreset::TexturedSmear, &["pull", "average_pickup"], &["persistence", "spread"]),
            (DefaultBrushPreset::AcrylicRound, &["pull", "average_pickup"], &["persistence", "spread"]),
            (DefaultBrushPreset::GPen, &[], &["spread", "average_pickup", "streaks"]),
        ] {
            let ids = ids(preset);
            assert!(expected.iter().all(|id| ids.contains(id)), "{preset:?} shows {expected:?}: {ids:?}");
            assert!(!absent.iter().any(|id| ids.contains(id)), "{preset:?} hides {absent:?}: {ids:?}");
        }
        let crystal = edit(&default_brush(DefaultBrushPreset::CrystalBlender), "cell_size", 0.3, &english).unwrap();
        assert_eq!(crystal.blender.scale, 0.3);
        assert!(edit(&crystal, "swirl", 1., &english).is_err());
        let painterly = default_brush(DefaultBrushPreset::PainterlyBlender);
        assert_eq!(value(&painterly, "detail"), Some(0.5));
        for (detail, reach) in [(0.0, 1.0), (0.25, 0.5), (0.5, 0.25), (1.0, 0.0625)] {
            assert_eq!(edit(&painterly, "detail", detail, &english).unwrap().blender.reach, reach);
            assert_eq!(value(&edit(&painterly, "spread", reach, &english).unwrap(), "detail"), Some(detail));
        }
        assert_eq!(value(&edit(&painterly, "spread", 0.0, &english).unwrap(), "detail"), Some(1.0));
        let mixer = default_brush(DefaultBrushPreset::ColorMixer);
        assert!((value(&mixer, "persistence").unwrap() - 0.6).abs() < 0.005);
        for (persistence, pull) in [(0., 0.), (0.4, 0.5), (0.8, 0.5f32.sqrt())] {
            let edited = edit(&mixer, "persistence", persistence, &english).unwrap();
            assert!((edited.wet_mix.pull - pull).abs() < 1e-6, "{persistence}: {}", edited.wet_mix.pull);
            assert!((value(&edited, "persistence").unwrap() - persistence).abs() < 1e-6);
        }
    }

    #[test]
    fn every_brush_follows_the_rules_for_the_settings_bar_and_the_tool_panel() {
        use DefaultBrushPreset::*;
        let english = Localizer::shared(UiLanguage::English);
        let repeats_strength = ["size", "flow", "strength", "watercolor_strength", "opacity", "grain_fill_gaps", "blend_rate", "attack"];
        let mut missing = Vec::new();
        let pickup_is_the_brush = [Smudge, StreakySmear, BlendingKnife, BristleBlender, WatercolorBlender, CanvasSmear, TexturedSmear];
        for preset in DefaultBrushPreset::ALL.into_iter().filter(|&preset| !crate::tools::is_retired(preset as u32)) {
            let id = preset as u32;
            let brush = default_brush(preset);
            let profile = profiles::control_profile(id, &brush);
            let controls = controls(id, &brush, &english);
            let (bar, panel) = (ring_defaults(id, &brush, &controls), panel_defaults(id, &brush, &controls));
            let whole = [profile.primary, profile.panel].concat();
            if bar != profile.primary || panel != whole { missing.push((preset, whole.into_iter().filter(|id| !panel.contains(id)).collect::<Vec<_>>())); }
            assert!(bar.len() <= 2 && panel.len() - bar.len() <= 3, "{preset:?} shows too much: {bar:?} {panel:?}");
            assert_eq!(panel.iter().collect::<std::collections::HashSet<_>>().len(), panel.len(), "{preset:?} repeats a setting: {panel:?}");
            assert!(!panel.iter().any(|id| repeats_strength.contains(id)), "{preset:?} repeats Size or Strength: {panel:?}");
            assert!(!bar.contains(&THINNEST_LINE) && bar.iter().all(|id| choice(id).is_none() && *id != TAPER), "{preset:?} bar: {bar:?}");
            assert!(!(panel.contains(&"charge") && panel.contains(&"dilution")), "{preset:?} shows one setting twice: {panel:?}");
            let pen = crate::tools::tool(id) == crate::Tool::Pen;
            assert!(!pen || !panel.contains(&"hardness"), "{preset:?} is a pen: {panel:?}");
            assert!(!pickup_is_the_brush.contains(&preset) || !panel.contains(&"pull"), "{preset:?} turns itself off without pickup: {panel:?}");
            assert!(brush.shape.rotation_jitter < 1.0 || !panel.contains(&"angle") && !panel.contains(&ANGLE_FOLLOW), "{preset:?} turns every dab at random: {panel:?}");
        }
        assert!(missing.is_empty(), "these brushes don't use every setting they list: {missing:?}");
    }

    #[test]
    fn a_brush_that_runs_out_by_itself_shows_a_control_for_it() {
        use DefaultBrushPreset::*;
        let faint = [Spotter, KneadedEraser, Chamois, DraggedCharcoal, SoftLayeredGouache, DoubleLoadedAcrylicFlat, Bright, GouacheFlat, PaintingKnife, AllaPrima];
        for preset in DefaultBrushPreset::ALL.into_iter().filter(|&preset| !crate::tools::is_retired(preset as u32)) {
            let brush = default_brush(preset);
            let profile = profiles::control_profile(preset as u32, &brush);
            let shown: Vec<_> = [profile.primary, profile.panel].concat().into_iter().filter(|id| ["falloff_distance", "charge_depletion"].contains(id)).collect();
            assert!(shown.len() <= 1, "{preset:?} shows one job twice: {shown:?}");
            if drying_rule(&brush).is_some() {
                assert_eq!(shown.contains(&"falloff_distance"), !faint.contains(&preset), "{preset:?}: {shown:?}");
                assert!(value(&brush, "falloff_distance").is_none_or(|widths| widths > 0.0), "{preset:?} runs out while Fall off says it doesn't");
            }
        }
    }

    #[test]
    fn fall_off_moves_the_drying_a_brush_already_has() {
        use DefaultBrushPreset::*;
        let l = Localizer::shared(UiLanguage::English);
        let shown = [Sumi, FlyingWhite, HogFlat, DryScript, Paintbrush].map(|preset| value(&default_brush(preset), "falloff_distance").unwrap().round());
        assert_eq!(shown, [42.0, 23.0, 16.0, 7.0, 0.0]);
        for brush in DefaultBrushPreset::ALL.map(default_brush) {
            let Some(((tip, at), widths)) = drying_rule(&brush).zip(value(&brush, "falloff_distance")) else { continue };
            let ink = |brush: &BrushSnapshot, distance: f32| {
                let rule = &rules(brush, tip)[at];
                output_at(rule, rule.progress(distance).clamp(0.0, 1.0))
            };
            let fullest = (0..=60).map(|part| ink(&brush, widths * part as f32 / 60.0)).reduce(if tip == crate::TipTarget::Primary { f32::max } else { f32::min }).unwrap();
            let rest = |brush: &BrushSnapshot| [crate::TipTarget::Primary, crate::TipTarget::Second].map(|other| {
                let mut rules = rules(brush, other).to_vec();
                if other == tip { rules.remove(at); }
                rules
            });
            let [sooner, never] = [widths * 0.5, 0.0].map(|value| edit(&brush, "falloff_distance", value, &l).unwrap());
            let again = edit(&never, "falloff_distance", widths, &l).unwrap();
            for share in [0.0, 0.25, 0.5, 1.0, 2.0] {
                assert!((ink(&sooner, widths * share * 0.5) - ink(&brush, widths * share)).abs() < 1e-3, "{widths} at {share}");
                assert!((ink(&never, widths * share) - fullest).abs() < 1e-3, "{widths} at {share}");
                assert!((ink(&again, widths * share) - ink(&brush, widths * share)).abs() < 1e-3, "{widths} at {share}");
            }
            for (edited, shown) in [(&sooner, widths * 0.5), (&never, 0.0), (&again, widths)] {
                assert_eq!(value(edited, "falloff_distance"), Some(shown));
                assert_eq!(rest(edited), rest(&brush), "{widths}: only the drying moves");
                assert_eq!(edited.path.falloff_distance, 0.0, "{widths}: the stroke doesn't fade away as well");
            }
        }
    }

    #[test]
    fn only_liquify_edge_leaves_the_settings_bar_empty() {
        let bare: Vec<_> = DefaultBrushPreset::ALL.into_iter().filter(|&preset| profiles::control_profile(preset as u32, &default_brush(preset)).primary.is_empty()).collect();
        assert_eq!(bare, [DefaultBrushPreset::LiquifyEdge]);
        let brush = default_brush(DefaultBrushPreset::LiquifyEdge);
        let controls = controls(DefaultBrushPreset::LiquifyEdge as u32, &brush, &Localizer::shared(UiLanguage::English));
        assert!(panel_defaults(DefaultBrushPreset::LiquifyEdge as u32, &brush, &controls).is_empty());
    }

    #[test]
    fn a_brush_of_another_kind_takes_the_controls_of_that_kind() {
        let profile = |brush: &BrushSnapshot| { let p = profiles::control_profile(DefaultBrushPreset::Smudge as u32, brush); (p.primary, p.panel) };
        let mut brush = default_brush(DefaultBrushPreset::Smudge);
        brush.blender.kind = layer_core::BlenderKind::Marbling;
        assert_eq!(profile(&brush), (&["swirl", "swirl_size"][..], &["pull"][..]));
        for preset in DefaultBrushPreset::ALL {
            let (primary, _) = profile(&default_brush(preset));
            assert!(primary.iter().all(|id| choice(id).is_none()), "{preset:?}: {primary:?}");
        }
    }

    #[test]
    fn thinnest_line_is_the_light_touch_end_of_size_by_pressure() {
        let l = Localizer::shared(UiLanguage::English);
        let pen = default_brush(DefaultBrushPreset::GPen);
        assert!((value(&pen, THINNEST_LINE).unwrap() - 0.01).abs() < 0.002);
        for share in [0.1, 0.35, 0.8, 1.0] {
            let edited = edit(&pen, THINNEST_LINE, share, &l).unwrap();
            assert!((value(&edited, THINNEST_LINE).unwrap() - share).abs() < 0.002, "{share}");
            assert!(can_taper(&edited), "{share} keeps the tapered ends");
            let rule = rule_of(&edited, &dynamic(SIZE_BY_PRESSURE).unwrap()).unwrap();
            assert!((rule.curve.sample(0.0) * rule.output_scale + rule.output_bias - share).abs() < 0.002, "{share}");
            assert!((rule.curve.sample(1.0) * rule.output_scale + rule.output_bias - 1.0).abs() < 0.002, "a full press stays the brush size");
        }
        for preset in [DefaultBrushPreset::WatercolorWash, DefaultBrushPreset::Rigger, DefaultBrushPreset::Filbert, DefaultBrushPreset::Mop] {
            let brush = default_brush(preset);
            let numeric = DEFINITIONS.iter().find(|d| d.id == THINNEST_LINE).unwrap().numeric(&brush);
            assert!((numeric.max as f32 - brush.shape.watercolor_tip.light_touch_share()).abs() < 1e-6, "{preset:?}");
            let thin = edit(&brush, THINNEST_LINE, 0.05, &l).unwrap();
            assert!((value(&thin, THINNEST_LINE).unwrap() - 0.05).abs() < 0.002, "{preset:?}");
        }
        for unvarying in [DefaultBrushPreset::Smudge, DefaultBrushPreset::Monoline] {
            assert_eq!(value(&default_brush(unvarying), THINNEST_LINE), None, "{unvarying:?} keeps one width");
        }
    }

    #[test]
    fn texture_sliders_cover_the_range_that_shows() {
        let numeric = |id: &str, brush: &BrushSnapshot| DEFINITIONS.iter().find(|d| d.id == id).unwrap().numeric(brush);
        for preset in [DefaultBrushPreset::CharcoalPalmRub, DefaultBrushPreset::BlendingStump, DefaultBrushPreset::Tissue, DefaultBrushPreset::NaturalBlender, DefaultBrushPreset::LeanOilWash] {
            let brush = default_brush(preset);
            assert_eq!((numeric("grain_depth", &brush).soft_max, value(&brush, "grain_depth")), (2.0, Some(1.0)), "{preset:?}");
            assert!(settled(preset as u32, edit_value(&brush, "grain_depth", 2.0).unwrap()).validate().is_ok(), "{preset:?}");
        }
        assert_eq!(numeric("grain_depth", &default_brush(DefaultBrushPreset::MistyGrain)).soft_max, 1.0);
        assert_eq!(numeric("grain_scale", &default_brush(DefaultBrushPreset::Crosshatch)).soft_min, FINEST_HATCHING);
        assert!(numeric("grain_scale", &default_brush(DefaultBrushPreset::Halftone)).soft_min < 0.07);
    }

    #[test]
    fn a_two_color_brush_keeps_its_second_color_without_color_pickup() {
        let (id, flat) = (DefaultBrushPreset::DoubleLoadedAcrylicFlat as u32, default_brush(DefaultBrushPreset::DoubleLoadedAcrylicFlat));
        assert!(!flat.wet_mix.driven);
        let dry = settled(id, edit_value(&flat, "pull", 0.0).unwrap());
        assert!(dry.active_second_color().is_some() && dry.wet_mix.pull == 0.0);
        let one_color = settled(id, edit_value(&edit_value(&flat, "second_strength", 0.0).unwrap(), "pull", 0.0).unwrap());
        assert!(!one_color.mixes_stamp_paint());
        let mut dry = default_brush(DefaultBrushPreset::Paintbrush);
        dry.second_color = flat.second_color.clone();
        assert!(settled(DefaultBrushPreset::Paintbrush as u32, dry).second_color.is_none(), "a dry brush paints one color");
    }

    #[test]
    fn ring_defaults_fall_back_when_primaries_are_unavailable() {
        let english = Localizer::shared(UiLanguage::English);
        let (id, brush) = (DefaultBrushPreset::Pencil as u32, default_brush(DefaultBrushPreset::Pencil));
        let mut offered = controls(id, &brush, &english);
        offered.retain(|control| control.id != "material_hardness");
        assert_eq!(ring_defaults(id, &brush, &offered), ["grain_depth"]);
        offered.retain(|control| control.id != "grain_depth");
        assert!(ring_defaults(id, &brush, &offered).is_empty());
    }

    #[test]
    fn watercolor_shows_focused_controls_and_keeps_hidden_ones_applied() {
        let english = Localizer::shared(UiLanguage::English);
        let dead = ["wet_edge", "edge_width", "wet_flow", "dry_flow", "distance"];
        for (preset, expected_ring) in [
            (DefaultBrushPreset::WatercolorWash, &["water_load", "watercolor_capacity"][..]),
            (DefaultBrushPreset::Mop, &["water_load", "watercolor_capacity"][..]),
            (DefaultBrushPreset::WatercolorDetail, &["water_load"][..]),
            (DefaultBrushPreset::WetWatercolor, &["water_load", "watercolor_capacity"][..]),
            (DefaultBrushPreset::FlatWash, &["angle", "water_load"][..]),
            (DefaultBrushPreset::WatercolorGlaze, &["water_load", "watercolor_capacity"][..]),
            (DefaultBrushPreset::DryBrush, &["water_load", "watercolor_capacity"][..]),
            (DefaultBrushPreset::Rigger, &["water_load"][..]),
            (DefaultBrushPreset::ClearWater, &["water_load", "watercolor_capacity"][..]),
            (DefaultBrushPreset::LiftingBrush, &["water_load", "watercolor_capacity"][..]),
            (DefaultBrushPreset::Filbert, &["angle", "water_load"][..]),
            (DefaultBrushPreset::Charger, &["water_load"][..]),
        ] {
            let brush = default_brush(preset);
            let colourless = matches!(preset, DefaultBrushPreset::ClearWater | DefaultBrushPreset::LiftingBrush);
            let ctrl = controls(preset as u32, &brush, &english);
            let shown: Vec<_> = ctrl.iter().map(|control| control.id).collect();
            let mut primary = vec!["size"];
            if !colourless {
                primary.push("watercolor_strength");
            }
            primary.extend_from_slice(expected_ring);
            assert_eq!(shown[..primary.len()], primary, "{preset:?}");
            assert_eq!(ring_defaults(preset as u32, &brush, &ctrl), expected_ring, "{preset:?}");
            for id in ["pull", "watercolor_character_scale", "watercolor_edge_softness", "watercolor_capacity", "smoothing_strength"] {
                assert!(shown.contains(&id), "{preset:?} shows {id}");
            }
            for id in WATERCOLOR_HIDDEN.into_iter().chain(dead) {
                assert!(!shown.contains(&id), "{preset:?} hides {id}");
                assert!(defined(id) && readable(id), "saved compatibility keeps {id} readable");
            }
            assert!(!color_mixing_visible(&brush), "{preset:?} hides Color mixing");
            let all_applicable: Vec<_> = applicable(preset as u32, &brush, &english).into_iter().map(|c| c.id).collect();
            for id in dead {
                assert!(!all_applicable.contains(&id), "{preset:?} hides dead {id} from rings");
            }
            for (id, value) in [("wet_edge", 0.4), ("edge_width", 3.),
                ("flow", 0.3), ("opacity", 0.7), ("paint", 0.2), ("spacing", 0.05), ("size_jitter", 0.1), ("rotation_jitter", 0.2),
                ("hardness", 0.6), ("watercolor_character", 0.3), ("angle", 0.5)] {
                let edited = edit(&brush, id, value, &english).unwrap_or_else(|e| panic!("{preset:?} keeps saved {id}: {e}"));
                assert_eq!(super::value(&edited, id), Some(value), "{preset:?} applies saved {id}");
            }
            assert_eq!(supports(&brush, "watercolor_strength"), !colourless, "{preset:?}");
            assert_eq!(brush.wet_mix.dilution, if colourless { 1.0 } else { 0.0 }, "{preset:?}");
            let tip_choice = choice("watercolor_tip").unwrap();
            assert!(tip_choice.applies(&brush));
            assert_eq!((tip_choice.options)().len(), 5);
            for tip in WatercolorTip::ALL {
                let updated = edit(&brush, "watercolor_tip", f32::from(tip as u8), &english).unwrap();
                assert_eq!(updated.shape.watercolor_tip, tip);
            }
        }
        let flat_id = DefaultBrushPreset::FlatWash as u32;
        let flat = default_brush(DefaultBrushPreset::FlatWash);
        let as_rigger = edit(&flat, "watercolor_tip", f32::from(WatercolorTip::Rigger as u8), &english).unwrap();
        let rigger_ctrl = controls(flat_id, &as_rigger, &english);
        assert!(blocked("angle", &as_rigger).is_some() && blocked("angle", &flat).is_none());
        assert_eq!(ring_defaults(flat_id, &as_rigger, &rigger_ctrl), ["water_load", "watercolor_capacity"]);
        assert!(!panel_defaults(flat_id, &as_rigger, &rigger_ctrl).contains(&"roundness"));
        let back_flat = edit(&as_rigger, "watercolor_tip", f32::from(WatercolorTip::Flat as u8), &english).unwrap();
        let flat_ctrl = controls(flat_id, &back_flat, &english);
        assert_eq!(ring_defaults(flat_id, &back_flat, &flat_ctrl), ["angle", "water_load"]);
        for preset in [DefaultBrushPreset::WetRound, DefaultBrushPreset::Smudge] {
            assert!(color_mixing_visible(&default_brush(preset)), "{preset:?} keeps Color mixing");
            assert!(!choice("watercolor_tip").unwrap().applies(&default_brush(preset)));
        }
        let wet: Vec<_> = controls(DefaultBrushPreset::WetRound as u32, &default_brush(DefaultBrushPreset::WetRound), &english).into_iter().map(|c| c.id).collect();
        assert!(["flow", "charge", "dilution", "opacity", "hardness"].iter().all(|id| wet.contains(id)), "{wet:?}");
    }

    #[test]
    fn watercolor_strength_sets_paint_load_and_creator_controls_map_to_their_fields() {
        let english = Localizer::shared(UiLanguage::English);
        let wash = default_brush(DefaultBrushPreset::WatercolorWash);
        for (strength, amount) in [(0.0, 0.0), (0.25, 0.125), (0.5, 0.353_553_4), (0.75, 0.649_519), (1.0, 1.0)] {
            let edited = edit(&wash, "watercolor_strength", strength, &english).unwrap();
            assert!((edited.wet_mix.amount_of_paint - amount).abs() < 1e-6, "{strength}");
            assert!((value(&edited, "watercolor_strength").unwrap() - strength).abs() < 1e-6, "{strength}");
            assert_eq!((edited.flow, edited.opacity, edited.wet_mix.dilution), (wash.flow, wash.opacity, wash.wet_mix.dilution));
        }
        for preset in [DefaultBrushPreset::ClearWater, DefaultBrushPreset::LiftingBrush] {
            let brush = default_brush(preset);
            assert!(!supports(&brush, "watercolor_strength"), "{preset:?} stays colourless");
            assert!(!paints_color(&edit(&brush, "paint", 0.5, &english).unwrap()), "{preset:?} keeps dilution");
        }
        let soft = edit(&wash, "watercolor_edge_softness", 0.7, &english).unwrap();
        assert!((soft.hardness - 0.3).abs() < 1e-6);
        assert_eq!(value(&default_brush(DefaultBrushPreset::Mop), "watercolor_edge_softness"), Some(1.0));
        assert_eq!(edit(&wash, "watercolor_capacity", 2.5, &english).unwrap().transport.unwrap().capacity, 2.5);
        let mop = default_brush(DefaultBrushPreset::Mop);
        let contact = edit(&mop, "watercolor_character_scale", 1.0, &english).unwrap().contact.unwrap();
        assert!([(contact.fiber_strength, 0.25), (contact.ridge, 0.6), (contact.hair_drag, 1.0)].iter().all(|(a, b)| (a - b).abs() < 1e-6), "{contact:?}");
        let bare = edit(&mop, "watercolor_character_scale", 0.0, &english).unwrap().contact.unwrap();
        assert_eq!([bare.fiber_strength, bare.ridge, bare.hair_drag], [0.0; 3]);
        for id in ["watercolor_strength", "watercolor_character_scale", "watercolor_edge_softness", "watercolor_capacity"] {
            assert!(edit(&default_brush(DefaultBrushPreset::WetRound), id, 0.5, &english).is_err(), "{id} is Watercolor only");
        }
        assert!(!supports_dynamic(&wash, "strength") && supports_dynamic(&default_brush(DefaultBrushPreset::LiquifyPush), "strength"));
        assert_eq!(supersedes("watercolor_strength"), Some("paint"));
    }

    #[test]
    fn irrelevant_or_invalid_edits_are_rejected() {
        let brush = default_brush(DefaultBrushPreset::GPen);
        for (id, value) in [
            ("water_load", 0.5),
            ("strength", 0.5),
            ("distortion", 0.5),
            ("momentum", 0.5),
            ("nope", 1.0),
            ("smoothing_strength", f32::NAN),
            ("smoothing_strength", -0.01),
            ("smoothing_strength", 1.01),
            ("flow", f32::NAN),
            ("size", 10_001.0),
        ] {
            assert!(edit(&brush, id, value, &Localizer::shared(UiLanguage::English)).is_err());
        }
    }

    #[test]
    fn stored_settings_configure_stamp_brushes_and_show_rows_only_where_the_engine_reads_them() {
        let english = Localizer::shared(UiLanguage::English);
        let stamp_id = DefaultBrushPreset::Paintbrush as u32;
        let stamp = default_brush(DefaultBrushPreset::Paintbrush);
        let shown: Vec<_> = controls(stamp_id, &stamp, &english).into_iter().map(|c| c.id).collect();
        let all_applicable: Vec<_> = applicable(stamp_id, &stamp, &english).into_iter().map(|c| c.id).collect();
        assert!(readable("burnt_edge") && shown.contains(&"pressure_smoothing"));
        assert!(!shown.contains(&"burnt_edge") && !all_applicable.contains(&"burnt_edge"));
        assert!(edit(&stamp, "burnt_edge", 0.5, &english).is_err());
        let wash = default_brush(DefaultBrushPreset::TeaGouacheWash);
        let wash_rows: Vec<_> = controls(DefaultBrushPreset::TeaGouacheWash as u32, &wash, &english).into_iter().map(|c| c.id).collect();
        assert!([&shown, &wash_rows].iter().all(|rows| rows.contains(&"wet_edge") && !rows.contains(&"burnt_edge")), "stamps have one edge");
        assert_eq!(edit(&stamp, "wet_edge", 0.5, &english).unwrap().rendering.wet_edge, 0.5);
        for unedged in [DefaultBrushPreset::Smudge, DefaultBrushPreset::Pencil, DefaultBrushPreset::WatercolorWash, DefaultBrushPreset::FloodedReedPen] {
            assert!(!controls(unedged as u32, &default_brush(unedged), &english).iter().any(|c| c.id == "wet_edge"), "{unedged:?}");
        }
        let mut ordered = stamp.clone();
        ordered.stabilization.filter = layer_core::InputFilter::Ordered;
        let imported_rows: Vec<_> = controls(stamp_id, &ordered, &english).into_iter().map(|c| c.id).collect();
        for row in ["wet_edge", "burnt_edge"] {
            assert!(imported_rows.contains(&row), "a brush imported from Procreate shows {row}");
        }
        let settings: std::collections::BTreeMap<String, f32> = [
            ("pressure_smoothing", 0.25),
            ("spacing_offset_px", 0.5),
            ("input_filter", 1.0),
            ("wet_edge", 0.6),
            ("burnt_edge", 0.35),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
        let open = |settings| {
            let mut tools = crate::ToolMemory::default();
            tools.overrides.insert(stamp_id, settings);
            tools.brush(stamp_id)
        };
        let configured = open(settings).unwrap();
        assert_eq!(configured.stabilization.pressure_smoothing, 0.25);
        assert_eq!(configured.path.spacing_offset_px, 0.5);
        assert_eq!(configured.rendering.wet_edge, 0.6);
        assert_eq!(configured.rendering.burnt_edge, 0.35);

        assert!(open([("spacing_offset_px".to_owned(), 20.0)].into()).is_err());
    }

    #[test]
    fn old_wet_and_burnt_edges_open_as_the_strength_that_looks_closest() {
        let english = Localizer::shared(UiLanguage::English);
        let [tea, coffee, paint, watercolor] = [DefaultBrushPreset::TeaGouacheWash, DefaultBrushPreset::CoffeeGouacheWash,
            DefaultBrushPreset::Paintbrush, DefaultBrushPreset::WatercolorWash];
        for (preset, saved, strength) in [
            (tea, serde_json::json!({"wet_edge": 0.95, "burnt_edge": 0.95}), 0.4),
            (tea, serde_json::json!({"burnt_edge": 0.0, "edge_width": 9.0, "edge_after_stroke": 1.0}), 0.09),
            (tea, serde_json::json!({"wet_edge": 0.0, "burnt_edge": 0.0}), 0.0),
            (coffee, serde_json::json!({"wet_edge": 0.66}), 0.2),
            (coffee, serde_json::json!({"wet_edge": 1.0, "burnt_edge": 1.0}), 0.283),
            (paint, serde_json::json!({"wet_edge": 1.0, "burnt_edge": 1.0}), 0.08),
            (paint, serde_json::json!({"wet_edge": 5.0, "burnt_edge": 0.5}), 0.031),
        ] {
            let own = crate::tools::OWN_BRUSH_FIRST;
            let workspace = serde_json::json!({"tools": {
                "overrides": {(preset as u32).to_string(): saved},
                "brushes": {own.to_string(): {"base": preset as u32, "name": "Mine", "settings": saved}},
            }});
            let tools = crate::EditingState::restore(&workspace.to_string(), &english).tools;
            let file = serde_json::json!({"format": "capy.brushes", "version": 1, "kind": "pack", "brushes": [
                {"uid": layer_core::authored::PortableId::random(), "base": format!("builtin:{preset:?}"), "name": "Mine", "settings": saved},
            ]});
            let pack = crate::brush_pack::parse_manifest_strict(&serde_json::to_vec(&file).unwrap()).unwrap();
            let opened = [tools.brush(preset as u32).unwrap(), tools.brush(own).unwrap(), pack.brushes[0].to_snapshot().unwrap()];
            for brush in opened {
                let edges = brush.rendering;
                assert!((edges.wet_edge - strength).abs() < 1e-3 && edges.burnt_edge == 0.0, "{preset:?} {saved}: {edges:?}");
            }
        }
        let kept = serde_json::json!({"tools": {"overrides": {
            (paint as u32).to_string(): {"input_filter": 1.0, "wet_edge": 0.6, "burnt_edge": 0.35},
            (watercolor as u32).to_string(): {"wet_edge": 0.7},
        }}});
        let tools = crate::EditingState::restore(&kept.to_string(), &english).tools;
        let edges = |preset| { let edges = tools.brush(preset as u32).unwrap().rendering; [edges.wet_edge, edges.burnt_edge] };
        assert_eq!([edges(paint), edges(watercolor)], [[0.6, 0.35], [0.7, default_brush(watercolor).rendering.burnt_edge]]);
    }

    #[test]
    fn paper_tooth_setting_validation_and_pad_vs_swatch_paper_key() {
        assert!(defined("grain_paper_tooth") && !is_stored_setting("grain_paper_tooth"));
        let mut brush = default_brush(DefaultBrushPreset::Spotter);
        brush.grain = Some(layer_core::BrushGrain::paper(1.0));
        let applied = edit_value(&brush, "grain_paper_tooth", 0.65).unwrap();
        assert_eq!(applied.grain.as_ref().unwrap().paper_tooth, 0.65);
        for bad in [-0.01_f32, 1.01, f32::NAN, f32::INFINITY] {
            assert!(edit_value(&brush, "grain_paper_tooth", bad).is_err());
        }
        let s = crate::UiSession::blank(crate::session::test_support::StampRecorder::default(), [256, 256], crate::Platform::Gtk).unwrap();
        let pad_key_1 = s.preview_key_with(crate::toolbar_preview::StampPurpose::Pad, applied.clone(), None);
        let swatch_key = s.preview_key_with(crate::toolbar_preview::StampPurpose::Swatch(107), applied.clone(), None);
        assert_eq!(swatch_key.2.as_deref(), Some(&layer_core::paper::reference_surface()));
        let rough = layer_core::paper::built_in_paper("rough").unwrap().texture.clone();
        let mut doc = s.engine().document().clone();
        doc.set_paper_texture(rough);
        let s2 = crate::UiSession::from_project(crate::session::test_support::StampRecorder::default(), doc, crate::BeginSource::Clean, [256, 256], crate::Platform::Gtk).unwrap();
        let pad_key_2 = s2.preview_key_with(crate::toolbar_preview::StampPurpose::Pad, applied.clone(), None);
        let swatch_key_2 = s2.preview_key_with(crate::toolbar_preview::StampPurpose::Swatch(107), applied, None);
        assert_ne!(pad_key_1.2, pad_key_2.2, "pad key must track bound document paper surface");
        assert_eq!(swatch_key.2, swatch_key_2.2, "library swatch uses standard reference paper surface");
    }
}
