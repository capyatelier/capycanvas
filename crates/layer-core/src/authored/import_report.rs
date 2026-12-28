use super::{
    CompositionHandle, Image, Occurrence, OccurrenceContent, OccurrenceHandle, PaintBase,
    PaintSource, PortableId, RecordChange,
};
use crate::{
    BlendSpace, Document, DocumentError, Edit, LayerBlend,
    color::DocumentColor,
    package::values::{self as v, DecodeResult},
    raster::RasterRevision,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{collections::BTreeSet, sync::Arc};

const MAX_REPORT_ITEMS: usize = 65_536;
const MAX_NOTE_ITEMS: usize = 1_024;
pub const MAX_REPORT_ITEM_LIST: usize = 1_024;
const MAX_ITEM_LIST: usize = MAX_REPORT_ITEM_LIST;

pub fn bound_report_string(text: &str) -> String {
    if text.len() <= super::MAX_NAME_BYTES {
        return text.to_owned();
    }
    let mut end = super::MAX_NAME_BYTES;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportReportGroup {
    NotImported,
    Converted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportStyleKind {
    DropShadow,
    InnerShadow,
    OuterGlow,
    InnerGlow,
    BevelEmboss,
    Satin,
    ColorOverlay,
    GradientOverlay,
    PatternOverlay,
    Stroke,
}

impl ImportStyleKind {
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::DropShadow => "drop_shadow",
            Self::InnerShadow => "inner_shadow",
            Self::OuterGlow => "outer_glow",
            Self::InnerGlow => "inner_glow",
            Self::BevelEmboss => "bevel_emboss",
            Self::Satin => "satin",
            Self::ColorOverlay => "color_overlay",
            Self::GradientOverlay => "gradient_overlay",
            Self::PatternOverlay => "pattern_overlay",
            Self::Stroke => "stroke",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "drop_shadow" => Self::DropShadow,
            "inner_shadow" => Self::InnerShadow,
            "outer_glow" => Self::OuterGlow,
            "inner_glow" => Self::InnerGlow,
            "bevel_emboss" => Self::BevelEmboss,
            "satin" => Self::Satin,
            "color_overlay" => Self::ColorOverlay,
            "gradient_overlay" => Self::GradientOverlay,
            "pattern_overlay" => Self::PatternOverlay,
            "stroke" => Self::Stroke,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportSubstitutedBlend {
    Dissolve,
    DarkerColor,
    LighterColor,
    Unknown,
}

impl ImportSubstitutedBlend {
    pub fn fallback(self) -> LayerBlend {
        match self {
            Self::Dissolve => LayerBlend::Normal,
            Self::DarkerColor => LayerBlend::Darken,
            Self::LighterColor => LayerBlend::Lighten,
            Self::Unknown => LayerBlend::Normal,
        }
    }

    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Dissolve => "dissolve",
            Self::DarkerColor => "darker_color",
            Self::LighterColor => "lighter_color",
            Self::Unknown => "unknown",
        }
    }

    pub fn from_wire(value: &str) -> Self {
        match value {
            "dissolve" => Self::Dissolve,
            "darker_color" => Self::DarkerColor,
            "lighter_color" => Self::LighterColor,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportTextSetting {
    Spacing,
    LineBreaks,
    LineUp,
    HardEdges,
    Alternates,
    NamedStyles,
    Font,
}

impl ImportTextSetting {
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Spacing => "spacing",
            Self::LineBreaks => "line_breaks",
            Self::LineUp => "line_up",
            Self::HardEdges => "hard_edges",
            Self::Alternates => "alternates",
            Self::NamedStyles => "named_styles",
            Self::Font => "font",
        }
    }

    pub fn from_wire(value: &str) -> Option<Self> {
        Some(match value {
            "spacing" => Self::Spacing,
            "line_breaks" => Self::LineBreaks,
            "line_up" => Self::LineUp,
            "hard_edges" => Self::HardEdges,
            "alternates" => Self::Alternates,
            "named_styles" => Self::NamedStyles,
            "font" => Self::Font,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ImportReportKind {
    LayerStyle {
        style: ImportStyleKind,
    },
    BlendIf,
    Knockout,
    TransparencyShapesLayerOff,
    FillOpacitySpecialBlend {
        blend: String,
    },
    BlendModeSubstituted {
        original: ImportSubstitutedBlend,
    },
    TextWithoutPixels,
    SmartObjectWithoutPixels,
    ToneEffect,
    BorderEffect,
    VectorWithoutPixels,
    FrameWithoutPixels,
    ThreeDWithoutPixels,
    TransformedWithoutPixels,
    UnsupportedAdjustment {
        key: String,
    },
    UnsupportedFillWithoutPixels {
        key: String,
    },
    UnrecognizedLayerData {
        key: String,
    },
    UnrecognizedLayerDataKeptPixels {
        key: String,
    },
    DamagedLayerSkipped,
    UnsupportedLayerPixels,
    DamagedMaskSkipped,
    DamagedLayerAreasCleared,
    DamagedGroupsSkipped,
    DamagedChannelsSkipped {
        count: u32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        channels: Vec<String>,
    },
    SmartFilterMaskNotApplied,
    ClippingDropped,
    ChannelRestrictions,
    TextAsPixels,
    TextInShape,
    SmartObjectAsPixels,
    ShapeAsPixels,
    VectorMaskAsPixels,
    MaskFeatherOrDensityApplied,
    VectorBrushSimplified,
    ThreeDAsPixels,
    VideoAsPixels,
    FrameAsPixels,
    SolidFillAsPixels,
    PatternFillAsPixels,
    GradientFillAsPixels,
    ClippedAdjustmentGrouped,
    FillBaseGrouped,
    PassThroughIsolated,
    ClippedLayersBlendedAsGroup,
    DeepGroupFlattened,
    FillOpacityCombined,
    ArtboardAsGroup,
    DraftLayerShown,
    ColorConverted {
        from: String,
        to: String,
    },
    AssumedColorConverted {
        from: String,
        to: String,
    },
    HdrLutProfileApproximated {
        profile: String,
    },
    FlattenedColorMode {
        mode: String,
    },
    CloseMatchCurves,
    CloseMatchHueSaturation,
    CloseMatchBrightnessContrast,
    CloseMatchLegacyBrightnessContrast,
    CloseMatchPosterize,
    CloseMatchThreshold,
    CloseMatchInvert,
    CloseMatchColorLookup,
    CloseMatchExposure,
    CloseMatchVibrance,
    CloseMatchColorBalance,
    CloseMatchBlackWhite,
    CloseMatchPhotoFilter,
    CloseMatchGradientMap,
    CloseMatchSelectiveColor,
    CloseMatchBlend {
        blend: String,
    },
    AdjustmentRangeClamped {
        adjustment: String,
    },
    DamagedLayersSalvaged,
    EffectAsLayer {
        style: ImportStyleKind,
    },
    BorderAsLayer,
    TextSettingNotKept {
        setting: ImportTextSetting,
    },
    AnimationTimingNotKept,
    OnlyFirstFrameImported,
    OnlyPrimaryImageImported,
    StandInFont {
        wanted: String,
        used: String,
    },
}

impl ImportReportKind {
    pub fn group(&self) -> ImportReportGroup {
        match self {
            Self::LayerStyle { .. }
            | Self::BlendIf
            | Self::Knockout
            | Self::TransparencyShapesLayerOff
            | Self::FillOpacitySpecialBlend { .. }
            | Self::BlendModeSubstituted { .. }
            | Self::TextWithoutPixels
            | Self::SmartObjectWithoutPixels
            | Self::ToneEffect
            | Self::BorderEffect
            | Self::VectorWithoutPixels
            | Self::FrameWithoutPixels
            | Self::ThreeDWithoutPixels
            | Self::TransformedWithoutPixels
            | Self::UnsupportedAdjustment { .. }
            | Self::UnsupportedFillWithoutPixels { .. }
            | Self::UnrecognizedLayerData { .. }
            | Self::DamagedLayerSkipped
            | Self::UnsupportedLayerPixels
            | Self::DamagedMaskSkipped
            | Self::DamagedLayerAreasCleared
            | Self::DamagedGroupsSkipped
            | Self::DamagedChannelsSkipped { .. }
            | Self::SmartFilterMaskNotApplied
            | Self::ClippingDropped
            | Self::ChannelRestrictions
            | Self::AnimationTimingNotKept
            | Self::OnlyFirstFrameImported
            | Self::OnlyPrimaryImageImported => ImportReportGroup::NotImported,
            Self::TextAsPixels
            | Self::TextInShape
            | Self::SmartObjectAsPixels
            | Self::ShapeAsPixels
            | Self::VectorMaskAsPixels
            | Self::MaskFeatherOrDensityApplied
            | Self::VectorBrushSimplified
            | Self::ThreeDAsPixels
            | Self::VideoAsPixels
            | Self::FrameAsPixels
            | Self::SolidFillAsPixels
            | Self::PatternFillAsPixels
            | Self::GradientFillAsPixels
            | Self::UnrecognizedLayerDataKeptPixels { .. }
            | Self::ClippedAdjustmentGrouped
            | Self::FillBaseGrouped
            | Self::PassThroughIsolated
            | Self::ClippedLayersBlendedAsGroup
            | Self::DeepGroupFlattened
            | Self::FillOpacityCombined
            | Self::ArtboardAsGroup
            | Self::DraftLayerShown
            | Self::ColorConverted { .. }
            | Self::AssumedColorConverted { .. }
            | Self::HdrLutProfileApproximated { .. }
            | Self::FlattenedColorMode { .. }
            | Self::CloseMatchCurves
            | Self::CloseMatchHueSaturation
            | Self::CloseMatchBrightnessContrast
            | Self::CloseMatchLegacyBrightnessContrast
            | Self::CloseMatchPosterize
            | Self::CloseMatchThreshold
            | Self::CloseMatchInvert
            | Self::CloseMatchColorLookup
            | Self::CloseMatchExposure
            | Self::CloseMatchVibrance
            | Self::CloseMatchColorBalance
            | Self::CloseMatchBlackWhite
            | Self::CloseMatchPhotoFilter
            | Self::CloseMatchGradientMap
            | Self::CloseMatchSelectiveColor
            | Self::CloseMatchBlend { .. }
            | Self::AdjustmentRangeClamped { .. }
            | Self::DamagedLayersSalvaged
            | Self::EffectAsLayer { .. }
            | Self::BorderAsLayer
            | Self::TextSettingNotKept { .. }
            | Self::StandInFont { .. } => ImportReportGroup::Converted,
        }
    }

    pub fn is_photo_omission(&self) -> bool {
        matches!(
            self,
            Self::AnimationTimingNotKept
                | Self::OnlyFirstFrameImported
                | Self::OnlyPrimaryImageImported
        )
    }

    pub fn bounded(self) -> Self {
        match self {
            Self::FillOpacitySpecialBlend { blend } => Self::FillOpacitySpecialBlend {
                blend: bound_report_string(&blend),
            },
            Self::CloseMatchBlend { blend } => Self::CloseMatchBlend {
                blend: bound_report_string(&blend),
            },
            Self::UnsupportedAdjustment { key } => Self::UnsupportedAdjustment {
                key: bound_report_string(&key),
            },
            Self::UnsupportedFillWithoutPixels { key } => Self::UnsupportedFillWithoutPixels {
                key: bound_report_string(&key),
            },
            Self::UnrecognizedLayerData { key } => Self::UnrecognizedLayerData {
                key: bound_report_string(&key),
            },
            Self::UnrecognizedLayerDataKeptPixels { key } => {
                Self::UnrecognizedLayerDataKeptPixels {
                    key: bound_report_string(&key),
                }
            }
            Self::DamagedChannelsSkipped { count, channels } => Self::DamagedChannelsSkipped {
                count,
                channels: channels
                    .into_iter()
                    .take(MAX_ITEM_LIST)
                    .map(|ch| bound_report_string(&ch))
                    .collect(),
            },
            Self::ColorConverted { from, to } => Self::ColorConverted {
                from: bound_report_string(&from),
                to: bound_report_string(&to),
            },
            Self::AssumedColorConverted { from, to } => Self::AssumedColorConverted {
                from: bound_report_string(&from),
                to: bound_report_string(&to),
            },
            Self::HdrLutProfileApproximated { profile } => Self::HdrLutProfileApproximated {
                profile: bound_report_string(&profile),
            },
            Self::FlattenedColorMode { mode } => Self::FlattenedColorMode {
                mode: bound_report_string(&mode),
            },
            Self::AdjustmentRangeClamped { adjustment } => Self::AdjustmentRangeClamped {
                adjustment: bound_report_string(&adjustment),
            },
            Self::StandInFont { wanted, used } => Self::StandInFont {
                wanted: bound_report_string(&wanted),
                used: bound_report_string(&used),
            },
            other => other,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        let check = |value: &str, label: &str| {
            if value.len() > super::MAX_NAME_BYTES {
                Err(format!("{label} exceeds limit"))
            } else {
                Ok(())
            }
        };
        match self {
            Self::FillOpacitySpecialBlend { blend } | Self::CloseMatchBlend { blend } => {
                check(blend, "Import report blend name")
            }
            Self::UnsupportedAdjustment { key }
            | Self::UnsupportedFillWithoutPixels { key }
            | Self::UnrecognizedLayerData { key }
            | Self::UnrecognizedLayerDataKeptPixels { key } => check(key, "Import report key"),
            Self::DamagedChannelsSkipped { channels, .. } => {
                if channels.len() > MAX_ITEM_LIST {
                    return Err("Import report channel list exceeds limit".into());
                }
                for ch in channels {
                    check(ch, "Import report channel name")?;
                }
                Ok(())
            }
            Self::ColorConverted { from, to } | Self::AssumedColorConverted { from, to } => {
                check(from, "Import report source color")?;
                check(to, "Import report target color")
            }
            Self::HdrLutProfileApproximated { profile } => check(profile, "Import report profile"),
            Self::FlattenedColorMode { mode } => check(mode, "Import report color mode"),
            Self::AdjustmentRangeClamped { adjustment } => {
                check(adjustment, "Import report adjustment")
            }
            Self::StandInFont { wanted, used } => {
                check(wanted, "Import report wanted font")?;
                check(used, "Import report stand-in font")
            }
            _ => Ok(()),
        }
    }

    pub fn encode_into(&self, map: &mut Map<String, Value>) {
        match self {
            Self::LayerStyle { style } => {
                map.insert("kind".into(), "layer_style".into());
                map.insert("style".into(), style.as_wire().into());
            }
            Self::BlendIf => {
                map.insert("kind".into(), "blend_if".into());
            }
            Self::Knockout => {
                map.insert("kind".into(), "knockout".into());
            }
            Self::TransparencyShapesLayerOff => {
                map.insert("kind".into(), "transparency_shapes_layer_off".into());
            }
            Self::FillOpacitySpecialBlend { blend } => {
                map.insert("kind".into(), "fill_opacity_special_blend".into());
                map.insert("blend".into(), blend.clone().into());
            }
            Self::BlendModeSubstituted { original } => {
                map.insert("kind".into(), "blend_mode_substituted".into());
                map.insert("original".into(), original.as_wire().into());
            }
            Self::TextWithoutPixels => {
                map.insert("kind".into(), "text_without_pixels".into());
            }
            Self::TextInShape => {
                map.insert("kind".into(), "text_in_shape".into());
            }
            Self::SmartObjectWithoutPixels => {
                map.insert("kind".into(), "smart_object_without_pixels".into());
            }
            Self::ToneEffect => {
                map.insert("kind".into(), "tone_effect".into());
            }
            Self::BorderEffect => {
                map.insert("kind".into(), "border_effect".into());
            }
            Self::VectorWithoutPixels => {
                map.insert("kind".into(), "vector_without_pixels".into());
            }
            Self::FrameWithoutPixels => {
                map.insert("kind".into(), "frame_without_pixels".into());
            }
            Self::ThreeDWithoutPixels => {
                map.insert("kind".into(), "three_d_without_pixels".into());
            }
            Self::TransformedWithoutPixels => {
                map.insert("kind".into(), "transformed_without_pixels".into());
            }
            Self::UnsupportedAdjustment { key } => {
                map.insert("kind".into(), "unsupported_adjustment".into());
                map.insert("key".into(), key.clone().into());
            }
            Self::UnsupportedFillWithoutPixels { key } => {
                map.insert("kind".into(), "unsupported_fill_without_pixels".into());
                map.insert("key".into(), key.clone().into());
            }
            Self::UnrecognizedLayerData { key } => {
                map.insert("kind".into(), "unrecognized_layer_data".into());
                map.insert("key".into(), key.clone().into());
            }
            Self::UnrecognizedLayerDataKeptPixels { key } => {
                map.insert("kind".into(), "unrecognized_layer_data_kept_pixels".into());
                map.insert("key".into(), key.clone().into());
            }
            Self::DamagedLayerSkipped => {
                map.insert("kind".into(), "damaged_layer_skipped".into());
            }
            Self::UnsupportedLayerPixels => {
                map.insert("kind".into(), "unsupported_layer_pixels".into());
            }
            Self::DamagedMaskSkipped => {
                map.insert("kind".into(), "damaged_mask_skipped".into());
            }
            Self::DamagedLayerAreasCleared => {
                map.insert("kind".into(), "damaged_layer_areas_cleared".into());
            }
            Self::DamagedGroupsSkipped => {
                map.insert("kind".into(), "damaged_groups_skipped".into());
            }
            Self::DamagedChannelsSkipped { count, channels } => {
                map.insert("kind".into(), "damaged_channels_skipped".into());
                map.insert("count".into(), (*count).into());
                if !channels.is_empty() {
                    map.insert(
                        "channels".into(),
                        Value::Array(channels.iter().cloned().map(Value::String).collect()),
                    );
                }
            }
            Self::SmartFilterMaskNotApplied => {
                map.insert("kind".into(), "smart_filter_mask_not_applied".into());
            }
            Self::ClippingDropped => {
                map.insert("kind".into(), "clipping_dropped".into());
            }
            Self::ChannelRestrictions => {
                map.insert("kind".into(), "channel_restrictions".into());
            }
            Self::TextAsPixels => {
                map.insert("kind".into(), "text_as_pixels".into());
            }
            Self::SmartObjectAsPixels => {
                map.insert("kind".into(), "smart_object_as_pixels".into());
            }
            Self::ShapeAsPixels => {
                map.insert("kind".into(), "shape_as_pixels".into());
            }
            Self::VectorMaskAsPixels => {
                map.insert("kind".into(), "vector_mask_as_pixels".into());
            }
            Self::MaskFeatherOrDensityApplied => {
                map.insert("kind".into(), "mask_feather_or_density_applied".into());
            }
            Self::VectorBrushSimplified => {
                map.insert("kind".into(), "vector_brush_simplified".into());
            }
            Self::ThreeDAsPixels => {
                map.insert("kind".into(), "three_d_as_pixels".into());
            }
            Self::VideoAsPixels => {
                map.insert("kind".into(), "video_as_pixels".into());
            }
            Self::FrameAsPixels => {
                map.insert("kind".into(), "frame_as_pixels".into());
            }
            Self::SolidFillAsPixels => {
                map.insert("kind".into(), "solid_fill_as_pixels".into());
            }
            Self::PatternFillAsPixels => {
                map.insert("kind".into(), "pattern_fill_as_pixels".into());
            }
            Self::GradientFillAsPixels => {
                map.insert("kind".into(), "gradient_fill_as_pixels".into());
            }
            Self::ClippedAdjustmentGrouped => {
                map.insert("kind".into(), "clipped_adjustment_grouped".into());
            }
            Self::FillBaseGrouped => {
                map.insert("kind".into(), "fill_base_grouped".into());
            }
            Self::PassThroughIsolated => {
                map.insert("kind".into(), "pass_through_isolated".into());
            }
            Self::ClippedLayersBlendedAsGroup => {
                map.insert("kind".into(), "clipped_layers_blended_as_group".into());
            }
            Self::DeepGroupFlattened => {
                map.insert("kind".into(), "deep_group_flattened".into());
            }
            Self::FillOpacityCombined => {
                map.insert("kind".into(), "fill_opacity_combined".into());
            }
            Self::ArtboardAsGroup => {
                map.insert("kind".into(), "artboard_as_group".into());
            }
            Self::DraftLayerShown => {
                map.insert("kind".into(), "draft_layer_shown".into());
            }
            Self::ColorConverted { from, to } => {
                map.insert("kind".into(), "color_converted".into());
                map.insert("from".into(), from.clone().into());
                map.insert("to".into(), to.clone().into());
            }
            Self::AssumedColorConverted { from, to } => {
                map.insert("kind".into(), "assumed_color_converted".into());
                map.insert("from".into(), from.clone().into());
                map.insert("to".into(), to.clone().into());
            }
            Self::HdrLutProfileApproximated { profile } => {
                map.insert("kind".into(), "hdr_lut_profile_approximated".into());
                map.insert("profile".into(), profile.clone().into());
            }
            Self::FlattenedColorMode { mode } => {
                map.insert("kind".into(), "flattened_color_mode".into());
                map.insert("mode".into(), mode.clone().into());
            }
            Self::CloseMatchCurves => {
                map.insert("kind".into(), "close_match_curves".into());
            }
            Self::CloseMatchHueSaturation => {
                map.insert("kind".into(), "close_match_hue_saturation".into());
            }
            Self::CloseMatchBrightnessContrast => {
                map.insert("kind".into(), "close_match_brightness_contrast".into());
            }
            Self::CloseMatchLegacyBrightnessContrast => {
                map.insert("kind".into(), "close_match_legacy_brightness_contrast".into());
            }
            Self::CloseMatchPosterize => {
                map.insert("kind".into(), "close_match_posterize".into());
            }
            Self::CloseMatchThreshold => {
                map.insert("kind".into(), "close_match_threshold".into());
            }
            Self::CloseMatchInvert => {
                map.insert("kind".into(), "close_match_invert".into());
            }
            Self::CloseMatchColorLookup => {
                map.insert("kind".into(), "close_match_color_lookup".into());
            }
            Self::CloseMatchExposure => {
                map.insert("kind".into(), "close_match_exposure".into());
            }
            Self::CloseMatchVibrance => {
                map.insert("kind".into(), "close_match_vibrance".into());
            }
            Self::CloseMatchColorBalance => {
                map.insert("kind".into(), "close_match_color_balance".into());
            }
            Self::CloseMatchBlackWhite => {
                map.insert("kind".into(), "close_match_black_white".into());
            }
            Self::CloseMatchPhotoFilter => {
                map.insert("kind".into(), "close_match_photo_filter".into());
            }
            Self::CloseMatchGradientMap => {
                map.insert("kind".into(), "close_match_gradient_map".into());
            }
            Self::CloseMatchSelectiveColor => {
                map.insert("kind".into(), "close_match_selective_color".into());
            }
            Self::CloseMatchBlend { blend } => {
                map.insert("kind".into(), "close_match_blend".into());
                map.insert("blend".into(), blend.clone().into());
            }
            Self::AdjustmentRangeClamped { adjustment } => {
                map.insert("kind".into(), "adjustment_range_clamped".into());
                map.insert("adjustment".into(), adjustment.clone().into());
            }
            Self::DamagedLayersSalvaged => {
                map.insert("kind".into(), "damaged_layers_salvaged".into());
            }
            Self::EffectAsLayer { style } => {
                map.insert("kind".into(), "effect_as_layer".into());
                map.insert("style".into(), style.as_wire().into());
            }
            Self::BorderAsLayer => {
                map.insert("kind".into(), "border_as_layer".into());
            }
            Self::TextSettingNotKept { setting } => {
                map.insert("kind".into(), "text_setting_not_kept".into());
                map.insert("setting".into(), setting.as_wire().into());
            }
            Self::AnimationTimingNotKept => {
                map.insert("kind".into(), "animation_timing_not_kept".into());
            }
            Self::OnlyFirstFrameImported => {
                map.insert("kind".into(), "only_first_frame_imported".into());
            }
            Self::OnlyPrimaryImageImported => {
                map.insert("kind".into(), "only_primary_image_imported".into());
            }
            Self::StandInFont { wanted, used } => {
                map.insert("kind".into(), "stand_in_font".into());
                map.insert("wanted".into(), wanted.clone().into());
                map.insert("used".into(), used.clone().into());
            }
        }
    }

    pub fn decode_from_map(map: &Map<String, Value>) -> DecodeResult<Option<Self>> {
        let kind = v::string(v::required(map, "kind")?)?;
        if kind.is_empty() {
            return Err("Empty import report kind".into());
        }
        let req_str = |key: &str| -> DecodeResult<String> {
            let text = v::string(v::required(map, key)?)?;
            if text.len() > super::MAX_NAME_BYTES {
                return Err("Import report field exceeds limit".into());
            }
            Ok(text.to_owned())
        };
        Ok(Some(match kind {
            "layer_style" => {
                let style_name = req_str("style")?;
                let Some(style) = ImportStyleKind::from_wire(&style_name) else {
                    return Ok(None);
                };
                Self::LayerStyle { style }
            }
            "blend_if" => Self::BlendIf,
            "knockout" => Self::Knockout,
            "transparency_shapes_layer_off" => Self::TransparencyShapesLayerOff,
            "fill_opacity_special_blend" => Self::FillOpacitySpecialBlend {
                blend: req_str("blend")?,
            },
            "blend_mode_substituted" => Self::BlendModeSubstituted {
                original: ImportSubstitutedBlend::from_wire(&req_str("original")?),
            },
            "text_without_pixels" => Self::TextWithoutPixels,
            "text_in_shape" => Self::TextInShape,
            "smart_object_without_pixels" => Self::SmartObjectWithoutPixels,
            "tone_effect" => Self::ToneEffect,
            "border_effect" => Self::BorderEffect,
            "vector_without_pixels" => Self::VectorWithoutPixels,
            "frame_without_pixels" => Self::FrameWithoutPixels,
            "three_d_without_pixels" => Self::ThreeDWithoutPixels,
            "transformed_without_pixels" => Self::TransformedWithoutPixels,
            "unsupported_adjustment" => Self::UnsupportedAdjustment {
                key: req_str("key")?,
            },
            "unsupported_fill_without_pixels" => Self::UnsupportedFillWithoutPixels {
                key: req_str("key")?,
            },
            "unrecognized_layer_data" => Self::UnrecognizedLayerData {
                key: req_str("key")?,
            },
            "unrecognized_layer_data_kept_pixels" => Self::UnrecognizedLayerDataKeptPixels {
                key: req_str("key")?,
            },
            "damaged_layer_skipped" => Self::DamagedLayerSkipped,
            "unsupported_layer_pixels" => Self::UnsupportedLayerPixels,
            "damaged_mask_skipped" => Self::DamagedMaskSkipped,
            "damaged_layer_areas_cleared" => Self::DamagedLayerAreasCleared,
            "damaged_groups_skipped" => Self::DamagedGroupsSkipped,
            "damaged_channels_skipped" => {
                let count = v::u32_value(v::required(map, "count")?)?;
                let channels = match map.get("channels") {
                    Some(value) => decode_string_list(value)?,
                    None => Vec::new(),
                };
                Self::DamagedChannelsSkipped { count, channels }
            }
            "smart_filter_mask_not_applied" => Self::SmartFilterMaskNotApplied,
            "clipping_dropped" => Self::ClippingDropped,
            "channel_restrictions" => Self::ChannelRestrictions,
            "text_as_pixels" => Self::TextAsPixels,
            "smart_object_as_pixels" => Self::SmartObjectAsPixels,
            "shape_as_pixels" => Self::ShapeAsPixels,
            "vector_mask_as_pixels" => Self::VectorMaskAsPixels,
            "mask_feather_or_density_applied" => Self::MaskFeatherOrDensityApplied,
            "vector_brush_simplified" => Self::VectorBrushSimplified,
            "three_d_as_pixels" => Self::ThreeDAsPixels,
            "video_as_pixels" => Self::VideoAsPixels,
            "frame_as_pixels" => Self::FrameAsPixels,
            "solid_fill_as_pixels" => Self::SolidFillAsPixels,
            "pattern_fill_as_pixels" => Self::PatternFillAsPixels,
            "gradient_fill_as_pixels" => Self::GradientFillAsPixels,
            "clipped_adjustment_grouped" => Self::ClippedAdjustmentGrouped,
            "fill_base_grouped" => Self::FillBaseGrouped,
            "pass_through_isolated" => Self::PassThroughIsolated,
            "clipped_layers_blended_as_group" => Self::ClippedLayersBlendedAsGroup,
            "deep_group_flattened" => Self::DeepGroupFlattened,
            "fill_opacity_combined" => Self::FillOpacityCombined,
            "artboard_as_group" => Self::ArtboardAsGroup,
            "draft_layer_shown" => Self::DraftLayerShown,
            "color_converted" => Self::ColorConverted {
                from: req_str("from")?,
                to: req_str("to")?,
            },
            "assumed_color_converted" => Self::AssumedColorConverted {
                from: req_str("from")?,
                to: req_str("to")?,
            },
            "hdr_lut_profile_approximated" => Self::HdrLutProfileApproximated {
                profile: req_str("profile")?,
            },
            "flattened_color_mode" => Self::FlattenedColorMode {
                mode: req_str("mode")?,
            },
            "close_match_curves" => Self::CloseMatchCurves,
            "close_match_hue_saturation" => Self::CloseMatchHueSaturation,
            "close_match_brightness_contrast" => Self::CloseMatchBrightnessContrast,
            "close_match_legacy_brightness_contrast" => Self::CloseMatchLegacyBrightnessContrast,
            "close_match_posterize" => Self::CloseMatchPosterize,
            "close_match_threshold" => Self::CloseMatchThreshold,
            "close_match_invert" => Self::CloseMatchInvert,
            "close_match_color_lookup" => Self::CloseMatchColorLookup,
            "close_match_exposure" => Self::CloseMatchExposure,
            "close_match_vibrance" => Self::CloseMatchVibrance,
            "close_match_color_balance" => Self::CloseMatchColorBalance,
            "close_match_black_white" => Self::CloseMatchBlackWhite,
            "close_match_photo_filter" => Self::CloseMatchPhotoFilter,
            "close_match_gradient_map" => Self::CloseMatchGradientMap,
            "close_match_selective_color" => Self::CloseMatchSelectiveColor,
            "close_match_blend" => Self::CloseMatchBlend {
                blend: req_str("blend")?,
            },
            "adjustment_range_clamped" => Self::AdjustmentRangeClamped {
                adjustment: req_str("adjustment")?,
            },
            "damaged_layers_salvaged" => Self::DamagedLayersSalvaged,
            "effect_as_layer" => {
                let Some(style) = ImportStyleKind::from_wire(&req_str("style")?) else {
                    return Ok(None);
                };
                Self::EffectAsLayer { style }
            }
            "border_as_layer" => Self::BorderAsLayer,
            "text_setting_not_kept" => {
                let Some(setting) = ImportTextSetting::from_wire(&req_str("setting")?) else {
                    return Ok(None);
                };
                Self::TextSettingNotKept { setting }
            }
            "animation_timing_not_kept" => Self::AnimationTimingNotKept,
            "only_first_frame_imported" => Self::OnlyFirstFrameImported,
            "only_primary_image_imported" => Self::OnlyPrimaryImageImported,
            "stand_in_font" => Self::StandInFont {
                wanted: req_str("wanted")?,
                used: req_str("used")?,
            },
            _ => return Ok(None),
        }))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportReportItem {
    pub kind: ImportReportKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurrence_id: Option<PortableId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_name: Option<String>,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fonts: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportDocumentExtras {
    #[serde(default)]
    pub layer_comps: u32,
    #[serde(default)]
    pub paths: u32,
    #[serde(default)]
    pub slices: u32,
    #[serde(default)]
    pub notes: u32,
    #[serde(default)]
    pub samplers: u32,
    #[serde(default)]
    pub timeline: u32,
    #[serde(default)]
    pub spot_channels: u32,
    #[serde(default)]
    pub labels: u32,
    #[serde(default)]
    pub pixel_and_position_locks: u32,
    #[serde(default)]
    pub linked_layers: u32,
    #[serde(default)]
    pub dropped_guides: u32,
    #[serde(default)]
    pub drawing_guides: u32,
    #[serde(default)]
    pub reference_layers: u32,
    #[serde(default)]
    pub reference_images: u32,
}

impl ImportDocumentExtras {
    pub fn is_empty(&self) -> bool {
        self.total() == 0
    }

    pub fn total(&self) -> u32 {
        self.layer_comps
            .saturating_add(self.paths)
            .saturating_add(self.slices)
            .saturating_add(self.notes)
            .saturating_add(self.samplers)
            .saturating_add(self.timeline)
            .saturating_add(self.spot_channels)
            .saturating_add(self.labels)
            .saturating_add(self.pixel_and_position_locks)
            .saturating_add(self.linked_layers)
            .saturating_add(self.dropped_guides)
            .saturating_add(self.drawing_guides)
            .saturating_add(self.reference_layers)
            .saturating_add(self.reference_images)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportReportRecord {
    pub composition: CompositionHandle,
    pub source_name: String,
    pub items: Vec<ImportReportItem>,
    pub extras: ImportDocumentExtras,
    pub has_saved_composite: bool,
}

impl ImportReportRecord {
    pub fn is_clean(&self) -> bool {
        self.items.is_empty() && self.extras.is_empty()
    }

    pub fn is_photo_omission_only(&self) -> bool {
        !self.has_saved_composite
            && self.extras.is_empty()
            && !self.items.is_empty()
            && self.items.iter().all(|item| item.kind.is_photo_omission())
    }

    pub fn has_not_imported(&self) -> bool {
        self.items
            .iter()
            .any(|item| item.kind.group() == ImportReportGroup::NotImported)
    }

    pub fn items_in(
        &self,
        group: ImportReportGroup,
    ) -> impl Iterator<Item = &ImportReportItem> {
        self.items
            .iter()
            .filter(move |item| item.kind.group() == group)
    }

    pub fn summary(&self, active_note_count: usize) -> ImportReportSummary {
        let not_imported_count = self.items_in(ImportReportGroup::NotImported).count();
        let converted_count = self.items_in(ImportReportGroup::Converted).count();
        ImportReportSummary {
            source_name: self.source_name.clone(),
            not_imported_count,
            converted_count,
            extras_count: self.extras.total(),
            active_note_count,
            has_saved_composite: self.has_saved_composite,
        }
    }

    pub(crate) fn metadata_bytes(&self) -> usize {
        self.source_name.len().saturating_add(
            self.items
                .iter()
                .map(|item| {
                    64usize
                        .saturating_add(item.layer_name.as_ref().map_or(0, String::len))
                        .saturating_add(item.fonts.iter().map(String::len).sum::<usize>())
                })
                .sum(),
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportNoteRecord {
    pub occurrence: OccurrenceHandle,
    pub items: Vec<ImportReportKind>,
}

impl ImportNoteRecord {
    pub(crate) fn metadata_bytes(&self) -> usize {
        32usize.saturating_add(self.items.len().saturating_mul(48))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportReportSummary {
    pub source_name: String,
    pub not_imported_count: usize,
    pub converted_count: usize,
    pub extras_count: u32,
    pub active_note_count: usize,
    pub has_saved_composite: bool,
}

fn decode_string_list(value: &Value) -> DecodeResult<Vec<String>> {
    let entries = value
        .as_array()
        .ok_or("Expected string array in import record")?;
    if entries.len() > MAX_ITEM_LIST {
        return Err("Import record list exceeds limit".into());
    }
    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        let text = v::string(entry)?;
        if text.len() > super::MAX_NAME_BYTES {
            return Err("Import record string exceeds limit".into());
        }
        out.push(text.to_owned());
    }
    Ok(out)
}

pub(crate) fn encode_extras(extras: &ImportDocumentExtras) -> Map<String, Value> {
    let mut out = Map::new();
    for (key, value) in [
        ("layer_comps", extras.layer_comps),
        ("paths", extras.paths),
        ("slices", extras.slices),
        ("notes", extras.notes),
        ("samplers", extras.samplers),
        ("timeline", extras.timeline),
        ("spot_channels", extras.spot_channels),
        ("labels", extras.labels),
        ("pixel_and_position_locks", extras.pixel_and_position_locks),
        ("linked_layers", extras.linked_layers),
        ("dropped_guides", extras.dropped_guides),
        ("drawing_guides", extras.drawing_guides),
        ("reference_layers", extras.reference_layers),
        ("reference_images", extras.reference_images),
    ] {
        if value != 0 {
            out.insert(key.into(), value.into());
        }
    }
    out
}

pub(crate) fn decode_extras(value: &Value) -> DecodeResult<ImportDocumentExtras> {
    let fields = value
        .as_object()
        .ok_or("Expected import report extras object")?;
    let opt = |key: &str| -> DecodeResult<u32> {
        fields.get(key).map(v::u32_value).transpose().map(|val| val.unwrap_or(0))
    };
    Ok(ImportDocumentExtras {
        layer_comps: opt("layer_comps")?,
        paths: opt("paths")?,
        slices: opt("slices")?,
        notes: opt("notes")?,
        samplers: opt("samplers")?,
        timeline: opt("timeline")?,
        spot_channels: opt("spot_channels")?,
        labels: opt("labels")?,
        pixel_and_position_locks: opt("pixel_and_position_locks")?,
        linked_layers: opt("linked_layers")?,
        dropped_guides: opt("dropped_guides")?,
        drawing_guides: opt("drawing_guides")?,
        reference_layers: opt("reference_layers")?,
        reference_images: opt("reference_images")?,
    })
}

fn validate_import_report_parts(
    source_name: &str,
    items: &[ImportReportItem],
) -> Result<(), String> {
    if source_name.len() > super::MAX_NAME_BYTES {
        return Err("Import report source name exceeds limit".into());
    }
    if items.len() > MAX_REPORT_ITEMS {
        return Err("Import report item count exceeds limit".into());
    }
    for item in items {
        item.kind.validate()?;
        if let Some(layer_name) = &item.layer_name
            && layer_name.len() > super::MAX_NAME_BYTES
        {
            return Err("Import report layer name exceeds limit".into());
        }
        if item.fonts.len() > MAX_ITEM_LIST {
            return Err("Import report font list exceeds limit".into());
        }
        for font in &item.fonts {
            if font.len() > super::MAX_NAME_BYTES {
                return Err("Import report font name exceeds limit".into());
            }
        }
    }
    Ok(())
}

fn validate_import_note_kinds(items: &[ImportReportKind]) -> Result<(), String> {
    if items.len() > MAX_NOTE_ITEMS {
        return Err("Import note item count exceeds limit".into());
    }
    for kind in items {
        kind.validate()?;
    }
    Ok(())
}

pub(crate) fn encode_import_report_data(
    composition_id: PortableId,
    report: &ImportReportRecord,
) -> Result<Value, String> {
    validate_import_report_parts(&report.source_name, &report.items)?;
    let mut data = Map::new();
    data.insert("composition".into(), json!({"ref": composition_id}));
    data.insert("source_name".into(), report.source_name.clone().into());
    if !report.items.is_empty() {
        let mut items = Vec::with_capacity(report.items.len());
        for item in &report.items {
            let mut map = Map::new();
            item.kind.encode_into(&mut map);
            if let Some(occurrence_id) = item.occurrence_id {
                map.insert("occurrence_id".into(), json!(occurrence_id));
            }
            if let Some(layer_name) = &item.layer_name {
                map.insert("layer_name".into(), layer_name.clone().into());
            }
            if item.hidden {
                map.insert("hidden".into(), Value::Bool(true));
            }
            if !item.fonts.is_empty() {
                map.insert(
                    "fonts".into(),
                    Value::Array(item.fonts.iter().cloned().map(Value::String).collect()),
                );
            }
            items.push(Value::Object(map));
        }
        data.insert("items".into(), Value::Array(items));
    }
    let extras = encode_extras(&report.extras);
    if !extras.is_empty() {
        data.insert("extras".into(), Value::Object(extras));
    }
    if report.has_saved_composite {
        data.insert("has_saved_composite".into(), Value::Bool(true));
    }
    Ok(Value::Object(data))
}

pub(crate) struct DecodedImportReportData {
    pub source_name: String,
    pub items: Vec<ImportReportItem>,
    pub extras: ImportDocumentExtras,
    pub has_saved_composite: bool,
}

pub(crate) fn decode_import_report_data(value: &Value) -> DecodeResult<DecodedImportReportData> {
    let data = value
        .as_object()
        .ok_or("Expected import report data object")?;
    let source_name = v::string(v::required(data, "source_name")?)?;
    if source_name.len() > super::MAX_NAME_BYTES {
        return Err("Import report source name exceeds limit".into());
    }
    let mut items = Vec::new();
    if let Some(raw_items) = data.get("items") {
        let list = raw_items
            .as_array()
            .ok_or("Expected import report items array")?;
        if list.len() > MAX_REPORT_ITEMS {
            return Err("Import report item count exceeds limit".into());
        }
        for entry in list {
            let map = entry
                .as_object()
                .ok_or("Expected import report item object")?;
            let Some(kind) = ImportReportKind::decode_from_map(map)? else {
                continue;
            };
            let occurrence_id = match map.get("occurrence_id") {
                Some(val) => Some(v::string(val)?.parse::<PortableId>()?),
                None => None,
            };
            let layer_name = match map.get("layer_name") {
                Some(val) => {
                    let name = v::string(val)?;
                    if name.len() > super::MAX_NAME_BYTES {
                        return Err("Import report layer name exceeds limit".into());
                    }
                    Some(name.to_owned())
                }
                None => None,
            };
            let hidden = match map.get("hidden") {
                Some(val) => v::boolean(val)?,
                None => false,
            };
            let fonts = match map.get("fonts") {
                Some(val) => decode_string_list(val)?,
                None => Vec::new(),
            };
            items.push(ImportReportItem {
                kind,
                occurrence_id,
                layer_name,
                hidden,
                fonts,
            });
        }
    }
    let extras = match data.get("extras") {
        Some(val) => decode_extras(val)?,
        None => ImportDocumentExtras::default(),
    };
    let has_saved_composite = match data.get("has_saved_composite") {
        Some(val) => v::boolean(val)?,
        None => false,
    };
    validate_import_report_parts(source_name, &items).map_err(crate::package::values::DecodeError::Invalid)?;
    Ok(DecodedImportReportData {
        source_name: source_name.to_owned(),
        items,
        extras,
        has_saved_composite,
    })
}

pub(crate) fn encode_import_note_data(
    occurrence_id: PortableId,
    note: &ImportNoteRecord,
) -> Result<Value, String> {
    validate_import_note_kinds(&note.items)?;
    let mut data = Map::new();
    data.insert("occurrence".into(), json!({"ref": occurrence_id}));
    if !note.items.is_empty() {
        let mut items = Vec::with_capacity(note.items.len());
        for kind in &note.items {
            let mut map = Map::new();
            kind.encode_into(&mut map);
            items.push(Value::Object(map));
        }
        data.insert("items".into(), Value::Array(items));
    }
    Ok(Value::Object(data))
}

pub(crate) fn decode_import_note_items(value: &Value) -> DecodeResult<Vec<ImportReportKind>> {
    let data = value
        .as_object()
        .ok_or("Expected import note data object")?;
    let mut items = Vec::new();
    if let Some(raw_items) = data.get("items") {
        let list = raw_items
            .as_array()
            .ok_or("Expected import note items array")?;
        if list.len() > MAX_NOTE_ITEMS {
            return Err("Import note item count exceeds limit".into());
        }
        for entry in list {
            let map = entry
                .as_object()
                .ok_or("Expected import note item object")?;
            if let Some(kind) = ImportReportKind::decode_from_map(map)? {
                items.push(kind);
            }
        }
    }
    validate_import_note_kinds(&items).map_err(crate::package::values::DecodeError::Invalid)?;
    Ok(items)
}

impl Document {
    pub fn import_report(&self) -> Option<&ImportReportRecord> {
        self.artwork
            .import_reports
            .iter()
            .find(|(_, _, report)| report.composition == self.artwork.root)
            .map(|(_, _, report)| report)
    }

    pub fn import_note(&self, occurrence: OccurrenceHandle) -> Option<&ImportNoteRecord> {
        self.artwork
            .import_notes
            .iter()
            .find(|(_, _, note)| note.occurrence == occurrence && !note.items.is_empty())
            .map(|(_, _, note)| note)
    }

    pub fn has_import_notes(&self) -> bool {
        self.artwork
            .import_notes
            .iter()
            .any(|(_, _, note)| !note.items.is_empty())
    }

    pub fn active_import_note_count(&self) -> usize {
        self.artwork
            .import_notes
            .iter()
            .filter(|(_, _, note)| !note.items.is_empty())
            .count()
    }

    pub fn dismiss_import_note_edit(
        &self,
        occurrence: OccurrenceHandle,
    ) -> Result<Edit, DocumentError> {
        let mut edits = Vec::new();
        for (handle, _, note) in self.artwork.import_notes.iter() {
            if note.occurrence == occurrence {
                edits.push(Edit::ImportNote(RecordChange::remove(
                    &self.artwork.import_notes,
                    handle,
                )?));
            }
        }
        Ok(Edit::Batch(edits))
    }

    pub fn clear_import_notes_edit(&self) -> Result<Edit, DocumentError> {
        let mut edits = Vec::new();
        for (handle, _, _) in self.artwork.import_notes.iter() {
            edits.push(Edit::ImportNote(RecordChange::remove(
                &self.artwork.import_notes,
                handle,
            )?));
        }
        Ok(Edit::Batch(edits))
    }

    pub fn use_flattened_image_edit(
        &self,
        image: Image,
        color: DocumentColor,
        blend: BlendSpace,
        layer_name: impl Into<Arc<str>>,
    ) -> Result<Edit, DocumentError> {
        let remapped = Image::import_foreign(&[image])
            .map_err(DocumentError::InvalidArtwork)?
            .into_iter()
            .next()
            .ok_or(DocumentError::InvalidLayerOperation(
                "Missing flattened image",
            ))?;
        let extent = remapped.extent;
        let paint_source = PaintSource {
            domain: extent,
            raster: RasterRevision::default(),
            base: Some(PaintBase::new(remapped)),
            operations: Arc::default(),
        };
        let mut edits = Vec::new();
        let all_occurrences: BTreeSet<OccurrenceHandle> = self
            .artwork
            .occurrences
            .iter()
            .map(|(handle, _, _)| handle)
            .collect();
        if !all_occurrences.is_empty() {
            edits.extend(self.removal_edits(&all_occurrences)?);
        }
        let paint_change = RecordChange::insert(&self.artwork.paint, paint_source);
        let paint_handle = paint_change.handle;
        let occurrence = Occurrence::new(OccurrenceContent::Paint(paint_handle), layer_name);
        let occ_change = RecordChange::insert(&self.artwork.occurrences, occurrence);
        let occ_handle = occ_change.handle;
        edits.push(Edit::Paint(paint_change));
        edits.push(Edit::Occurrence(occ_change));

        let root_comp = self.composition().clone();
        let root_stack_handle = root_comp.result;
        let mut new_stack = self
            .artwork
            .stacks
            .get(root_stack_handle)
            .ok_or(DocumentError::InvalidLayerOperation("Missing root stack"))?
            .clone();
        new_stack.entries = vec![occ_handle];
        edits.push(Edit::Stack(RecordChange::replace(
            &self.artwork.stacks,
            root_stack_handle,
            Some(new_stack),
        )?));

        let effective_blend = blend.for_depth(color.depth);
        let size_changed = root_comp.size != extent;
        if size_changed
            || root_comp.color != color
            || root_comp.blend != effective_blend
        {
            let mut next_comp = root_comp;
            next_comp.size = extent;
            next_comp.color = color;
            next_comp.blend = effective_blend;
            edits.push(Edit::Composition(RecordChange::replace(
                &self.artwork.compositions,
                self.artwork.root,
                Some(next_comp),
            )?));
        }

        let mut working = self.working.clone();
        if size_changed {
            working.selection = None;
        }
        working.occurrence = Some(occ_handle);
        working.target = Some(super::SourceTarget::Paint(paint_handle));
        working.layer_selection = BTreeSet::from([occ_handle]);
        working.layer_anchor = Some(occ_handle);
        working.inspect_mask = None;
        working.solo_visibility = None;
        working.vector_items = None;
        working.selection_overlays.visibility.clear();
        working.selection_overlays.properties.clear();
        edits.push(Edit::Working(working));

        Ok(Edit::Batch(edits))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        DocumentNames, Editor, ProjectLimits,
        authored::{Artwork, Extensions},
        color::source::rgba8_source,
        package::{
            ByteRange, ByteSource, ImmutableBacking, RangeState,
            codec::{OpenOutcome, PreparedPackage, open, read_summary},
        },
    };
    use std::{
        io::{Cursor, Read},
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
    };

    fn serialize_package(artwork: &Artwork) -> Vec<u8> {
        let editor = Editor::new(Document::from_artwork(artwork.clone()).unwrap());
        let capture = editor.capture(0, Default::default()).unwrap();
        let cancel = AtomicBool::new(false);
        let prepared = PreparedPackage::prepare(&capture, None, &cancel).unwrap();
        let mut out = Vec::new();
        prepared.write(&mut out, &cancel).unwrap();
        out
    }

    fn rewrite_manifest(bytes: &[u8], mut mutate: impl FnMut(&mut Value)) -> Vec<u8> {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut parts: Vec<(String, Vec<u8>)> = Vec::new();
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).unwrap();
            let name = entry.name().unwrap().into_owned();
            let mut data = Vec::new();
            entry.read_to_end(&mut data).unwrap();
            if name == "manifest.json" {
                let mut value: Value = serde_json::from_slice(&data).unwrap();
                mutate(&mut value);
                data = serde_json::to_vec(&value).unwrap();
            }
            parts.push((name, data));
        }
        let mut cursors: Vec<Cursor<&[u8]>> = parts.iter().map(|(_, d)| Cursor::new(d.as_slice())).collect();
        let mut members: Vec<crate::package::archive::InputMember<'_>> = parts
            .iter()
            .zip(&mut cursors)
            .map(|((name, data), cursor)| crate::package::archive::InputMember {
                name: name.as_str(),
                length: data.len() as u64,
                crc32: crc32fast::hash(data),
                input: cursor,
            })
            .collect();
        let mut out = Vec::new();
        crate::package::archive::write_archive(&mut out, &mut members, 64 * 1024 * 1024).unwrap();
        out
    }

    fn sample_imported_document() -> (Document, OccurrenceHandle, OccurrenceHandle) {
        let mut doc = Document::new(
            PortableId::random(),
            32,
            24,
            DocumentNames {
                paint: "Title".into(),
                paper: "Paper".into(),
            },
        );
        let first = doc.working.occurrence.unwrap();
        let second_paint = doc
            .artwork
            .paint
            .insert(
                PortableId::random(),
                PaintSource {
                    domain: [32, 24],
                    raster: RasterRevision::default(),
                    base: None,
                    operations: Arc::default(),
                },
            )
            .unwrap();
        let second = doc
            .artwork
            .occurrences
            .insert(
                PortableId::random(),
                Occurrence::new(OccurrenceContent::Paint(second_paint), "Logo"),
            )
            .unwrap();
        let root_stack = doc.composition().result;
        doc.artwork
            .stacks
            .get_mut(root_stack)
            .unwrap()
            .entries
            .insert(0, second);

        let first_id = doc.artwork.occurrences.id(first).unwrap();
        let second_id = doc.artwork.occurrences.id(second).unwrap();
        let report = ImportReportRecord {
            composition: doc.artwork.root,
            source_name: "Comic page 3.psd".into(),
            items: vec![
                ImportReportItem {
                    kind: ImportReportKind::LayerStyle {
                        style: ImportStyleKind::DropShadow,
                    },
                    occurrence_id: Some(first_id),
                    layer_name: Some("Title".into()),
                    hidden: false,
                    fonts: Vec::new(),
                },
                ImportReportItem {
                    kind: ImportReportKind::BlendIf,
                    occurrence_id: Some(second_id),
                    layer_name: Some("Logo".into()),
                    hidden: true,
                    fonts: Vec::new(),
                },
                ImportReportItem {
                    kind: ImportReportKind::TextAsPixels,
                    occurrence_id: Some(first_id),
                    layer_name: Some("Title".into()),
                    hidden: false,
                    fonts: vec!["Anime Ace 2.0 Bold".into()],
                },
            ],
            extras: ImportDocumentExtras {
                layer_comps: 2,
                paths: 1,
                ..Default::default()
            },
            has_saved_composite: true,
        };
        doc.artwork
            .import_reports
            .insert(PortableId::random(), report)
            .unwrap();
        doc.artwork
            .import_notes
            .insert(
                PortableId::random(),
                ImportNoteRecord {
                    occurrence: first,
                    items: vec![ImportReportKind::LayerStyle {
                        style: ImportStyleKind::DropShadow,
                    }],
                },
            )
            .unwrap();
        doc.artwork
            .import_notes
            .insert(
                PortableId::random(),
                ImportNoteRecord {
                    occurrence: second,
                    items: vec![ImportReportKind::BlendIf],
                },
            )
            .unwrap();
        let doc = Document::from_artwork(doc.artwork).unwrap();
        (doc, first, second)
    }

    #[test]
    fn import_report_and_notes_round_trip_with_ancillary_flags_and_no_extension_duplication() {
        let (doc, first, second) = sample_imported_document();
        let bytes = serialize_package(&doc.artwork);

        let mut archive = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
        let manifest: Value = serde_json::from_reader(archive.by_name("manifest.json").unwrap()).unwrap();
        let objects = manifest["objects"].as_array().unwrap();
        let reports: Vec<_> = objects
            .iter()
            .filter(|r| r["type"] == "capy.import-report/1")
            .collect();
        let notes: Vec<_> = objects
            .iter()
            .filter(|r| r["type"] == "capy.import-note/1")
            .collect();
        assert_eq!(reports.len(), 1);
        assert_eq!(notes.len(), 2);
        assert_eq!(reports[0]["ancillary"], true);
        assert_eq!(reports[0]["copy_safe"], true);
        assert!(reports[0]["data"]["items"][0]["occurrence_id"].is_string());
        for note in &notes {
            assert_eq!(note["ancillary"], true);
            assert_eq!(note["copy_safe"], true);
            assert!(note["data"]["occurrence"]["ref"].is_string());
        }

        let backing = ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes))).unwrap();
        let OpenOutcome::Candidate { artwork, .. } =
            open(backing, ProjectLimits::default(), &AtomicBool::new(false)).unwrap()
        else {
            panic!("Expected editable package");
        };
        assert!(artwork.extensions.records.is_empty());
        let reopened = Document::from_artwork(artwork).unwrap();
        let report = reopened.import_report().unwrap();
        assert_eq!(report.source_name, "Comic page 3.psd");
        assert_eq!(report.items.len(), 3);
        assert_eq!(report.extras.layer_comps, 2);
        assert!(report.has_saved_composite);
        let first_reopened = reopened
            .artwork
            .occurrences
            .resolve(doc.artwork.occurrences.id(first).unwrap())
            .unwrap();
        let second_reopened = reopened
            .artwork
            .occurrences
            .resolve(doc.artwork.occurrences.id(second).unwrap())
            .unwrap();
        assert_eq!(reopened.import_note(first_reopened).unwrap().items.len(), 1);
        assert_eq!(reopened.import_note(second_reopened).unwrap().items.len(), 1);
    }

    #[test]
    fn deleting_layer_dismiss_clear_and_use_flattened_image_are_undoable() {
        let (doc, first, second) = sample_imported_document();
        let mut editor = Editor::new(doc.clone());

        let dismiss = editor.document().dismiss_import_note_edit(first).unwrap();
        editor.perform(dismiss).unwrap();
        assert!(editor.document().import_note(first).is_none());
        assert!(editor.document().import_note(second).is_some());
        assert!(editor.document().import_report().is_some());
        editor.undo().unwrap();
        assert!(editor.document().import_note(first).is_some());

        let clear = editor.document().clear_import_notes_edit().unwrap();
        editor.perform(clear).unwrap();
        assert!(!editor.document().has_import_notes());
        assert!(editor.document().import_report().is_some());
        editor.undo().unwrap();
        assert_eq!(editor.document().active_import_note_count(), 2);

        let delete_first = editor.document().delete_layers_edit(&[first]).unwrap();
        editor.perform(delete_first).unwrap();
        assert!(editor.document().import_note(first).is_none());
        assert!(editor.document().import_note(second).is_some());
        assert!(editor.document().import_report().is_some());
        editor.undo().unwrap();
        assert!(editor.document().import_note(first).is_some());
        assert!(editor.document().import_note(second).is_some());

        let flat_img = Image::new(rgba8_source([32, 24], |x, y| [x as u8, y as u8, 200, 255]));
        let color = editor.document().composition().color;
        let blend = editor.document().composition().blend;
        let before_layers = editor.document().scene().order().len();
        assert!(before_layers >= 2);
        let flatten = editor
            .document()
            .use_flattened_image_edit(flat_img, color, blend, "Background")
            .unwrap();
        editor.perform(flatten).unwrap();
        assert_eq!(editor.document().scene().order().len(), 1);
        assert!(!editor.document().has_import_notes());
        assert!(editor.document().import_report().is_some());
        editor.undo().unwrap();
        assert_eq!(editor.document().scene().order().len(), before_layers);
        assert_eq!(editor.document().active_import_note_count(), 2);
    }

    #[test]
    fn damage_kinds_keep_their_saved_names() {
        for (kind, saved) in [
            (ImportReportKind::DamagedLayerAreasCleared, "damaged_layer_areas_cleared"),
            (ImportReportKind::DamagedGroupsSkipped, "damaged_groups_skipped"),
        ] {
            let mut map = Map::new();
            kind.encode_into(&mut map);
            assert_eq!(map["kind"], saved);
            assert_eq!(ImportReportKind::decode_from_map(&map).unwrap(), Some(kind));
        }
    }

    #[test]
    fn a_report_holding_only_damaged_groups_skipped_survives_a_package_round_trip() {
        let mut doc = Document::new(
            PortableId::random(),
            32,
            24,
            DocumentNames {
                paint: "Ink".into(),
                paper: "Paper".into(),
            },
        );
        let item = ImportReportItem {
            kind: ImportReportKind::DamagedGroupsSkipped,
            occurrence_id: None,
            layer_name: None,
            hidden: false,
            fonts: Vec::new(),
        };
        let report = ImportReportRecord {
            composition: doc.artwork.root,
            source_name: "Sketch.procreate".into(),
            items: vec![item.clone()],
            extras: ImportDocumentExtras::default(),
            has_saved_composite: false,
        };
        doc.artwork.import_reports.insert(PortableId::random(), report).unwrap();
        let bytes = serialize_package(&doc.artwork);
        let backing = ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes))).unwrap();
        let OpenOutcome::Candidate { artwork, .. } =
            open(backing, ProjectLimits::default(), &AtomicBool::new(false)).unwrap()
        else {
            panic!("Expected editable package");
        };
        let reopened = Document::from_artwork(artwork).unwrap();
        assert_eq!(reopened.import_report().unwrap().items, [item]);
    }

    #[test]
    fn future_fields_and_unknown_kinds_in_import_records_stay_editable() {
        let (doc, _, _) = sample_imported_document();
        let bytes = serialize_package(&doc.artwork);
        let mutated = rewrite_manifest(&bytes, |manifest| {
            for record in manifest["objects"].as_array_mut().unwrap() {
                if record["type"] == "capy.import-report/1" {
                    record["future_envelope"] = json!({"v": 2});
                    record["data"]["future_report_field"] = json!(true);
                    record["data"]["extras"]["future_extra"] = json!(9);
                    record["data"]["items"][0]["future_item_field"] = json!("kept");
                    record["data"]["items"].as_array_mut().unwrap().push(json!({
                        "kind": "future_photoshop_feature",
                        "layer_name": "Future",
                        "extra": 123
                    }));
                    record["data"]["items"].as_array_mut().unwrap().push(json!({
                        "kind": "layer_style",
                        "style": "future_neon_glow",
                        "layer_name": "Glow"
                    }));
                } else if record["type"] == "capy.import-note/1" {
                    record["data"]["future_note_field"] = json!("ok");
                    record["data"]["items"].as_array_mut().unwrap().push(json!({
                        "kind": "future_note_kind"
                    }));
                }
            }
        });

        let backing = ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(mutated))).unwrap();
        let outcome = open(backing, ProjectLimits::default(), &AtomicBool::new(false)).unwrap();
        let OpenOutcome::Candidate { artwork, .. } = outcome else {
            panic!("Forward-compatible import records must stay editable, got: {outcome:?}");
        };
        let reopened = Document::from_artwork(artwork).unwrap();
        assert_eq!(reopened.import_report().unwrap().items.len(), 3);
        assert_eq!(reopened.active_import_note_count(), 2);
    }

    #[test]
    fn older_reader_copy_safe_retention_drops_only_deleted_layers_note() {
        let (doc, first, second) = sample_imported_document();
        let bytes = serialize_package(&doc.artwork);
        let mut archive = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
        let manifest: Value = serde_json::from_reader(archive.by_name("manifest.json").unwrap()).unwrap();
        let objects = manifest["objects"].as_array().unwrap();
        let first_id = doc.artwork.occurrences.id(first).unwrap();
        let second_id = doc.artwork.occurrences.id(second).unwrap();

        let mut ext = Extensions::default();
        let mut live = BTreeSet::new();
        for record in objects {
            let id: PortableId = record["id"].as_str().unwrap().parse().unwrap();
            if record["ancillary"] == true {
                ext.records.insert(id, record.clone());
            } else if id != first_id {
                live.insert(id);
            }
        }
        let (retained, _) = ext.edited_retained(&live).unwrap();
        assert_eq!(retained.len(), 2);
        assert!(retained.iter().any(|r| r["type"] == "capy.import-report/1"));
        let kept_notes: Vec<_> = retained
            .iter()
            .filter(|r| r["type"] == "capy.import-note/1")
            .collect();
        assert_eq!(kept_notes.len(), 1);
        assert_eq!(kept_notes[0]["data"]["occurrence"]["ref"], json!(second_id));
    }

    #[test]
    fn import_records_enforce_ancillary_flags_and_reject_required_dependencies() {
        let (doc, _, _) = sample_imported_document();
        let bytes = serialize_package(&doc.artwork);

        let bad_flags = rewrite_manifest(&bytes, |manifest| {
            for record in manifest["objects"].as_array_mut().unwrap() {
                if record["type"] == "capy.import-report/1" {
                    record.as_object_mut().unwrap().remove("ancillary");
                }
            }
        });
        let backing = ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bad_flags))).unwrap();
        let outcome = open(backing, ProjectLimits::default(), &AtomicBool::new(false)).unwrap();
        assert!(matches!(&outcome, OpenOutcome::Failure { reason, .. } if reason.contains("ancillary")), "{outcome:?}");

        let report_id = doc.artwork.import_reports.iter().next().unwrap().1;
        let bad_dep = rewrite_manifest(&bytes, |manifest| {
            for record in manifest["objects"].as_array_mut().unwrap() {
                if record["type"] == "capy.stack/1" {
                    record["extra_dep"] = json!({"ref": report_id});
                    break;
                }
            }
        });
        let backing = ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bad_dep))).unwrap();
        let outcome = open(backing, ProjectLimits::default(), &AtomicBool::new(false)).unwrap();
        assert!(matches!(&outcome, OpenOutcome::Failure { reason, .. } if reason.contains("ancillary")), "{outcome:?}");
    }

    #[test]
    fn read_summary_reads_import_report_without_touching_pixel_packs() {
        let (mut doc, _, _) = sample_imported_document();
        let first = doc.artwork.occurrences.iter().next().unwrap().0;
        let OccurrenceContent::Paint(paint_h) = doc.artwork.occurrences.get(first).unwrap().content else {
            panic!();
        };
        let color = doc.composition().color;
        let tile_bytes = vec![42u8; color.paint_descriptor().byte_len([256, 256]).unwrap()];
        let tile = crate::raster::RasterTile::backed(
            crate::raster::TileBlob::encode(color.paint_descriptor(), &tile_bytes).unwrap(),
        );
        doc.artwork.paint.get_mut(paint_h).unwrap().raster =
            RasterRevision::backed(crate::raster::RasterData {
                tiles: [(
                    crate::raster::TileKey {
                        plane: crate::raster::RasterPlane::Color,
                        coordinate: [0, 0],
                    },
                    tile,
                )]
                .into(),
                ..Default::default()
            });
        let bytes = serialize_package(&doc.artwork);
        let mut archive = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
        let pack = archive.by_name("data/tiles-1.bin").unwrap();
        let pack_start = pack.data_start().unwrap();
        let pack_end = pack_start + pack.size();
        drop(pack);
        drop(archive);

        struct GuardedSource {
            bytes: Arc<[u8]>,
            forbidden: std::ops::Range<u64>,
            pack_reads: Arc<AtomicUsize>,
        }
        impl ByteSource for GuardedSource {
            fn byte_len(&self) -> u64 {
                self.bytes.len() as u64
            }
            fn resident_bytes(&self) -> usize {
                self.bytes.len()
            }
            fn poll(&self, offset: u64, length: usize) -> Result<RangeState, String> {
                let end = offset + length as u64;
                if offset < self.forbidden.end && end > self.forbidden.start {
                    self.pack_reads.fetch_add(1, Ordering::SeqCst);
                }
                Ok(RangeState::Ready(
                    ByteRange::new(self.bytes.clone(), offset as usize..end as usize).unwrap(),
                ))
            }
        }
        let pack_reads = Arc::new(AtomicUsize::new(0));
        let backing = ImmutableBacking::new(Arc::new(GuardedSource {
            bytes: Arc::from(bytes),
            forbidden: pack_start..pack_end,
            pack_reads: pack_reads.clone(),
        }))
        .unwrap();
        let summary = read_summary(&backing, ProjectLimits::default(), &AtomicBool::new(false))
            .unwrap();
        assert_eq!(pack_reads.load(Ordering::SeqCst), 0);
        assert_eq!(summary.canvas_size, Some([32, 24]));
        let report = summary.import_report.unwrap();
        assert_eq!(report.source_name, "Comic page 3.psd");
        assert_eq!(report.not_imported_count, 2);
        assert_eq!(report.converted_count, 1);
        assert_eq!(report.extras_count, 3);
        assert_eq!(report.active_note_count, 2);
        assert!(report.has_saved_composite);
    }

    #[test]
    fn encode_and_decode_share_import_report_string_validation() {
        let (mut doc, occ, _) = sample_imported_document();
        doc.artwork.import_reports = crate::Store::default();
        doc.artwork.import_notes = crate::Store::default();
        let occ_id = doc.artwork.occurrences.id(occ).unwrap();
        let oversized = "x".repeat(super::super::MAX_NAME_BYTES + 1);
        let report = ImportReportRecord {
            composition: doc.artwork.root,
            source_name: "Test.psd".into(),
            items: vec![ImportReportItem {
                kind: ImportReportKind::BlendIf,
                occurrence_id: Some(occ_id),
                layer_name: Some(oversized.clone()),
                hidden: false,
                fonts: Vec::new(),
            }],
            extras: ImportDocumentExtras::default(),
            has_saved_composite: false,
        };
        assert!(encode_import_report_data(doc.artwork.compositions.id(doc.artwork.root).unwrap(), &report).is_err());
        let bounded = bound_report_string(&oversized);
        assert_eq!(bounded.len(), super::super::MAX_NAME_BYTES);
        let ok_report = ImportReportRecord {
            items: vec![ImportReportItem {
                kind: ImportReportKind::BlendIf,
                occurrence_id: Some(occ_id),
                layer_name: Some(bounded),
                hidden: false,
                fonts: Vec::new(),
            }],
            ..report
        };
        let encoded = encode_import_report_data(
            doc.artwork.compositions.id(doc.artwork.root).unwrap(),
            &ok_report,
        )
        .unwrap();
        let decoded = decode_import_report_data(&encoded).unwrap();
        assert_eq!(decoded.items.len(), 1);
        doc.artwork.import_reports.insert(PortableId::random(), ok_report).unwrap();
        let bytes = serialize_package(&doc.artwork);
        let backing = ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes))).unwrap();
        assert!(matches!(
            open(backing, ProjectLimits::default(), &AtomicBool::new(false)).unwrap(),
            OpenOutcome::Candidate { .. }
        ));
    }

    #[test]
    fn adjustment_close_matches_keep_their_wire_ids() {
        for (kind, wire) in [
            (ImportReportKind::CloseMatchExposure, "close_match_exposure"),
            (ImportReportKind::CloseMatchVibrance, "close_match_vibrance"),
            (ImportReportKind::CloseMatchColorBalance, "close_match_color_balance"),
            (ImportReportKind::CloseMatchBlackWhite, "close_match_black_white"),
            (ImportReportKind::CloseMatchPhotoFilter, "close_match_photo_filter"),
            (ImportReportKind::CloseMatchGradientMap, "close_match_gradient_map"),
            (ImportReportKind::CloseMatchSelectiveColor, "close_match_selective_color"),
            (ImportReportKind::CloseMatchInvert, "close_match_invert"),
            (ImportReportKind::CloseMatchBlend { blend: "Hue".into() }, "close_match_blend"),
            (
                ImportReportKind::AssumedColorConverted {
                    from: "US Web Coated CMYK".into(),
                    to: "ProPhoto".into(),
                },
                "assumed_color_converted",
            ),
            (
                ImportReportKind::StandInFont {
                    wanted: "Brandon".into(),
                    used: "Oswald".into(),
                },
                "stand_in_font",
            ),
        ] {
            let mut map = Map::new();
            kind.encode_into(&mut map);
            assert_eq!(map["kind"], wire);
            assert_eq!(kind.group(), ImportReportGroup::Converted);
            assert_eq!(ImportReportKind::decode_from_map(&map).unwrap(), Some(kind));
        }
    }

    #[test]
    fn edited_save_drops_copy_safe_extension_referencing_ancillary_import_note() {
        let (mut doc, occ, _) = sample_imported_document();
        doc.artwork.import_reports = crate::Store::default();
        doc.artwork.import_notes = crate::Store::default();
        let note_id = PortableId::random();
        doc.artwork
            .import_notes
            .insert(
                note_id,
                ImportNoteRecord {
                    occurrence: occ,
                    items: vec![ImportReportKind::Knockout],
                },
            )
            .unwrap();
        let ext_id = PortableId::random();
        let ext_record = json!({
            "id": ext_id,
            "type": "capy.future-note-link/1",
            "ancillary": true,
            "data": { "target": { "ref": note_id } },
            "edit_policy": { "on_edit": "copy" }
        });
        let mut ext = super::super::Extensions::default();
        ext.records.insert(ext_id, ext_record);
        doc.artwork.extensions = Arc::new(ext);
        let bytes = serialize_package(&doc.artwork);
        let mut archive = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
        let mut manifest_bytes = Vec::new();
        std::io::Read::read_to_end(&mut archive.by_name("manifest.json").unwrap(), &mut manifest_bytes).unwrap();
        let manifest: Value = serde_json::from_slice(&manifest_bytes).unwrap();
        let objects = manifest["objects"].as_array().unwrap();
        assert!(
            objects.iter().any(|o| o["id"] == json!(note_id)),
            "import note itself stays saved"
        );
        assert!(
            !objects.iter().any(|o| o["id"] == json!(ext_id)),
            "copy-safe extension referencing an ancillary import note must be dropped on edited save"
        );
    }

    #[test]
    fn photo_omission_kinds_round_trip_classify_and_skip_unknown_future_kinds() {
        for (kind, wire) in [
            (ImportReportKind::AnimationTimingNotKept, "animation_timing_not_kept"),
            (ImportReportKind::OnlyFirstFrameImported, "only_first_frame_imported"),
            (ImportReportKind::OnlyPrimaryImageImported, "only_primary_image_imported"),
        ] {
            let mut map = Map::new();
            kind.encode_into(&mut map);
            assert_eq!(map["kind"], wire);
            assert_eq!(kind.group(), ImportReportGroup::NotImported);
            assert!(kind.is_photo_omission());
            assert_eq!(ImportReportKind::decode_from_map(&map).unwrap(), Some(kind));
        }

        let comp_id = PortableId::random();
        let photo_report = ImportReportRecord {
            composition: crate::authored::CompositionHandle::from_index(0),
            source_name: "dance.gif".into(),
            items: vec![ImportReportItem {
                kind: ImportReportKind::AnimationTimingNotKept,
                occurrence_id: None,
                layer_name: None,
                hidden: false,
                fonts: Vec::new(),
            }],
            extras: ImportDocumentExtras::default(),
            has_saved_composite: false,
        };
        assert!(photo_report.is_photo_omission_only());
        let mut psd_mixed = photo_report.clone();
        psd_mixed.has_saved_composite = true;
        assert!(!psd_mixed.is_photo_omission_only());
        let mut with_extras = photo_report.clone();
        with_extras.extras.timeline = 1;
        assert!(!with_extras.is_photo_omission_only());
        let mut with_psd_item = photo_report.clone();
        with_psd_item.items.push(ImportReportItem {
            kind: ImportReportKind::BlendIf,
            occurrence_id: None,
            layer_name: None,
            hidden: false,
            fonts: Vec::new(),
        });
        assert!(!with_psd_item.is_photo_omission_only());

        let mut encoded = encode_import_report_data(comp_id, &photo_report).unwrap();
        encoded["items"]
            .as_array_mut()
            .unwrap()
            .push(json!({ "kind": "future_photo_omission_v99" }));
        let decoded = decode_import_report_data(&encoded).unwrap();
        assert_eq!(decoded.items.len(), 1);
        assert_eq!(decoded.items[0].kind, ImportReportKind::AnimationTimingNotKept);
    }
}
