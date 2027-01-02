use crate::{DialogIntent, DialogPrimary, Localizer, MessageId, occurrence_token};
use fluent_bundle::FluentArgs;
use layer_core::{
    Document,
    authored::{
        ImportDocumentExtras, ImportNoteRecord, ImportReportGroup, ImportReportItem,
        ImportReportKind, ImportReportRecord, ImportStyleKind, ImportSubstitutedBlend,
        ImportTextSetting,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

pub const IMPORT_REPORT_DIALOG_SIZE: [f32; 2] = [464.0, 520.0];

pub const PSD_ERROR_PLACE_NO_IMAGE: &str = "capy:psd:place-no-image";
pub const PSD_ERROR_TOO_LARGE: &str = "capy:psd:too-large";
pub const PSD_ERROR_DAMAGED: &str = "capy:psd:damaged";
pub const PSD_ERROR_UNSUPPORTED_COLOR_PROFILE: &str = "capy:psd:unsupported-color-profile";
pub const PSD_ERROR_WORKER_UNAVAILABLE: &str = "capy:psd:worker-unavailable";
pub const SVG_ERROR_PENDING_FONTS: &str = "capy:svg:pending-fonts";

pub fn encode_psd_import_error(err: &layer_psd::PsdImportError, place: bool) -> String {
    match err {
        layer_psd::PsdImportError::Cancelled => "Image import cancelled".into(),
        layer_psd::PsdImportError::NoMergedImage if place => PSD_ERROR_PLACE_NO_IMAGE.into(),
        layer_psd::PsdImportError::MemoryLimitExceeded { .. }
        | layer_psd::PsdImportError::UnsupportedDimension { .. }
        | layer_psd::PsdImportError::UnsupportedLayerCount { .. }
        | layer_psd::PsdImportError::StructureLimitExceeded => PSD_ERROR_TOO_LARGE.into(),
        layer_psd::PsdImportError::StorageUnavailable => {
            layer_core::package::storage_budget::STORAGE_UNAVAILABLE.into()
        }
        layer_psd::PsdImportError::UnsupportedColorProfile(_) => {
            PSD_ERROR_UNSUPPORTED_COLOR_PROFILE.into()
        }
        layer_psd::PsdImportError::NotPsd
        | layer_psd::PsdImportError::Parse(_)
        | layer_psd::PsdImportError::UnsupportedDepth(_)
        | layer_psd::PsdImportError::UnsupportedColorMode(_)
        | layer_psd::PsdImportError::NoMergedImage
        | layer_psd::PsdImportError::DocumentValidation(_)
        | layer_psd::PsdImportError::Io(_) => PSD_ERROR_DAMAGED.into(),
    }
}

pub fn encode_svg_import_error(err: &layer_svg::SvgImportError) -> String {
    match err {
        layer_svg::SvgImportError::Cancelled => "Image import cancelled".into(),
        layer_svg::SvgImportError::PendingFonts => SVG_ERROR_PENDING_FONTS.into(),
        layer_svg::SvgImportError::TooLarge(_)
        | layer_svg::SvgImportError::EntityLimitExceeded
        | layer_svg::SvgImportError::DepthLimitExceeded
        | layer_svg::SvgImportError::ElementLimitExceeded
        | layer_svg::SvgImportError::UseLimitExceeded
        | layer_svg::SvgImportError::UnsupportedDimension { .. } => PSD_ERROR_TOO_LARGE.into(),
        layer_svg::SvgImportError::NotSvg
        | layer_svg::SvgImportError::InvalidXml(_)
        | layer_svg::SvgImportError::InvalidSvg(_)
        | layer_svg::SvgImportError::Io(_) => PSD_ERROR_DAMAGED.into(),
    }
}

pub fn psd_import_error_message_id(error: &str) -> Option<MessageId> {
    match error {
        PSD_ERROR_PLACE_NO_IMAGE => Some(MessageId::DOCUMENTS_IMPORT_REPORT_PLACE_NO_IMAGE),
        PSD_ERROR_TOO_LARGE | SVG_ERROR_PENDING_FONTS => Some(MessageId::DOCUMENTS_IMPORT_ERROR_TOO_LARGE),
        PSD_ERROR_DAMAGED => Some(MessageId::DOCUMENTS_IMPORT_ERROR_DAMAGED),
        PSD_ERROR_UNSUPPORTED_COLOR_PROFILE => {
            Some(MessageId::DOCUMENTS_IMPORT_ERROR_UNSUPPORTED_COLOR_PROFILE)
        }
        PSD_ERROR_WORKER_UNAVAILABLE => Some(MessageId::DOCUMENTS_IMPORT_ERROR_WORKER_UNAVAILABLE),
        layer_color::photo::CAMERA_RAW_UNSUPPORTED => {
            Some(MessageId::DOCUMENTS_IMPORT_ERROR_CAMERA_RAW)
        }
        layer_color::photo::TIFF_STRUCTURE_UNVERIFIED => {
            Some(MessageId::DOCUMENTS_IMPORT_ERROR_TIFF_UNVERIFIED)
        }
        _ => None,
    }
}

pub fn localize_psd_error(error: String, l: &Localizer) -> String {
    match crate::refusal_message(&error) {
        Some(id) => l.text(id).to_string(),
        None => error,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ImportReportAction {
    Open,
    Close {
        id: u32,
    },
    ToggleRow {
        id: u32,
        group: ImportReportGroup,
        index: usize,
    },
    SelectLayer {
        id: u32,
        layer: u64,
    },
    StartCompare {
        id: u32,
    },
    StopCompare {
        id: u32,
    },
    UseFlattenedImage {
        id: u32,
    },
    ClearNotes {
        id: u32,
    },
    DismissLayerNote {
        layer: u64,
        document_epoch: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LayerImportNoteView {
    pub layer: u64,
    pub summary: String,
    pub report_label: Arc<str>,
    pub dismiss_label: Arc<str>,
    pub accessible_label: Arc<str>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ImportReportLayerEntry {
    pub name: String,
    pub detail: String,
    pub hidden: bool,
    pub hidden_label: Arc<str>,
    pub layer: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ImportReportRowView {
    pub title: String,
    pub count_label: String,
    pub expanded: bool,
    pub layers: Vec<ImportReportLayerEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ImportReportSectionView {
    pub group: ImportReportGroup,
    pub heading: Arc<str>,
    pub subtitle: Arc<str>,
    pub rows: Vec<ImportReportRowView>,
    pub extras_line: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ImportCompareBarView {
    pub id: u32,
    pub label: Arc<str>,
    pub back_label: Arc<str>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ImportReportView {
    pub id: u32,
    pub dialog: DialogIntent,
    pub title: Arc<str>,
    pub subtitle: String,
    pub done_label: Arc<str>,
    pub saved_image_label: Arc<str>,
    pub no_saved_image_label: Arc<str>,
    pub has_saved_image_actions: bool,
    pub file_had_saved_image: bool,
    pub saved_image_applicable: bool,
    pub compare_label: Arc<str>,
    pub use_flattened_label: Arc<str>,
    pub sections: Vec<ImportReportSectionView>,
    pub clear_notes_label: Arc<str>,
    pub can_clear_notes: bool,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ImportReportState {
    pub id: u32,
    pub open: bool,
    pub comparing: bool,
    pub expanded: BTreeSet<(ImportReportGroup, usize)>,
    pub initialized_expanded: bool,
}

impl ImportReportState {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn open_sheet(&mut self, report: &ImportReportRecord) {
        self.id = crate::next_dialog_id();
        self.open = true;
        self.comparing = false;
        if !self.initialized_expanded {
            self.initialized_expanded = true;
            if report
                .items_in(ImportReportGroup::NotImported)
                .any(|item| item.layer_name.is_some() || item.occurrence_id.is_some())
            {
                self.expanded.insert((ImportReportGroup::NotImported, 0));
            }
        }
    }

    pub fn toggle_row(&mut self, group: ImportReportGroup, index: usize) {
        if !self.expanded.remove(&(group, index)) {
            self.expanded.insert((group, index));
        }
    }
}

pub fn style_label(style: ImportStyleKind, l: &Localizer) -> Arc<str> {
    l.text(match style {
        ImportStyleKind::DropShadow => MessageId::DOCUMENTS_IMPORT_REPORT_STYLE_DROP_SHADOW,
        ImportStyleKind::InnerShadow => MessageId::DOCUMENTS_IMPORT_REPORT_STYLE_INNER_SHADOW,
        ImportStyleKind::OuterGlow => MessageId::DOCUMENTS_IMPORT_REPORT_STYLE_OUTER_GLOW,
        ImportStyleKind::InnerGlow => MessageId::DOCUMENTS_IMPORT_REPORT_STYLE_INNER_GLOW,
        ImportStyleKind::BevelEmboss => MessageId::DOCUMENTS_IMPORT_REPORT_STYLE_BEVEL_EMBOSS,
        ImportStyleKind::Satin => MessageId::DOCUMENTS_IMPORT_REPORT_STYLE_SATIN,
        ImportStyleKind::ColorOverlay => MessageId::DOCUMENTS_IMPORT_REPORT_STYLE_COLOR_OVERLAY,
        ImportStyleKind::GradientOverlay => {
            MessageId::DOCUMENTS_IMPORT_REPORT_STYLE_GRADIENT_OVERLAY
        }
        ImportStyleKind::PatternOverlay => {
            MessageId::DOCUMENTS_IMPORT_REPORT_STYLE_PATTERN_OVERLAY
        }
        ImportStyleKind::Stroke => MessageId::DOCUMENTS_IMPORT_REPORT_STYLE_STROKE,
    })
}

fn text_setting_label(setting: ImportTextSetting, l: &Localizer) -> Arc<str> {
    l.text(match setting {
        ImportTextSetting::Spacing => MessageId::DOCUMENTS_IMPORT_REPORT_TEXT_SETTING_SPACING,
        ImportTextSetting::LineBreaks => {
            MessageId::DOCUMENTS_IMPORT_REPORT_TEXT_SETTING_LINE_BREAKS
        }
        ImportTextSetting::LineUp => MessageId::DOCUMENTS_IMPORT_REPORT_TEXT_SETTING_LINE_UP,
        ImportTextSetting::HardEdges => MessageId::DOCUMENTS_IMPORT_REPORT_TEXT_SETTING_HARD_EDGES,
        ImportTextSetting::Alternates => MessageId::DOCUMENTS_IMPORT_REPORT_TEXT_SETTING_ALTERNATES,
        ImportTextSetting::NamedStyles => {
            MessageId::DOCUMENTS_IMPORT_REPORT_TEXT_SETTING_NAMED_STYLES
        }
        ImportTextSetting::Font => MessageId::DOCUMENTS_IMPORT_REPORT_TEXT_SETTING_FONT,
    })
}

fn substituted_blend_label(original: ImportSubstitutedBlend, l: &Localizer) -> Arc<str> {
    l.text(match original {
        ImportSubstitutedBlend::Dissolve => MessageId::DOCUMENTS_IMPORT_REPORT_BLEND_DISSOLVE,
        ImportSubstitutedBlend::DarkerColor => {
            MessageId::DOCUMENTS_IMPORT_REPORT_BLEND_DARKER_COLOR
        }
        ImportSubstitutedBlend::LighterColor => {
            MessageId::DOCUMENTS_IMPORT_REPORT_BLEND_LIGHTER_COLOR
        }
        ImportSubstitutedBlend::Unknown => MessageId::DOCUMENTS_IMPORT_REPORT_BLEND_UNKNOWN,
    })
}

fn is_svg_source_name(name: &str) -> bool {
    std::path::Path::new(name)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg") || ext.eq_ignore_ascii_case("svgz"))
}

fn svg_unrecognized_data_row(key: &str, l: &Localizer) -> Option<(String, String, String)> {
    let (bucket, msg) = match key {
        "SVG filter" => ("svg_filter", MessageId::DOCUMENTS_IMPORT_REPORT_SVG_FILTER),
        "SVG mask" => ("svg_mask", MessageId::DOCUMENTS_IMPORT_REPORT_SVG_MASK),
        "SVG pattern" => ("svg_pattern", MessageId::DOCUMENTS_IMPORT_REPORT_SVG_PATTERN),
        "SVG mesh gradient" => (
            "svg_mesh_gradient",
            MessageId::DOCUMENTS_IMPORT_REPORT_SVG_MESH_GRADIENT,
        ),
        "SVG picture" => ("svg_picture", MessageId::DOCUMENTS_IMPORT_REPORT_SVG_PICTURE),
        "SVG foreignObject" => (
            "svg_foreign_object",
            MessageId::DOCUMENTS_IMPORT_REPORT_SVG_FOREIGN_OBJECT,
        ),
        "External SVG link" => (
            "svg_external_link",
            MessageId::DOCUMENTS_IMPORT_REPORT_SVG_EXTERNAL_LINK,
        ),
        _ => return None,
    };
    Some((bucket.into(), l.text(msg).to_string(), String::new()))
}

fn kind_row_key_and_title(kind: &ImportReportKind, l: &Localizer) -> (String, String, String) {
    let t = |id: MessageId| l.text(id).to_string();
    match kind {
        ImportReportKind::LayerStyle { style } => (
            "layer_style".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_LAYER_STYLES),
            style_label(*style, l).to_string(),
        ),
        ImportReportKind::BlendIf => (
            "blend_if".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_BLEND_IF),
            String::new(),
        ),
        ImportReportKind::Knockout => (
            "knockout".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_KNOCKOUT),
            String::new(),
        ),
        ImportReportKind::TransparencyShapesLayerOff => (
            "transparency_shapes_layer_off".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_TRANSPARENCY_SHAPES_LAYER),
            String::new(),
        ),
        ImportReportKind::FillOpacitySpecialBlend { blend } => (
            "fill_opacity_special_blend".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_FILL_OPACITY_SPECIAL),
            blend.clone(),
        ),
        ImportReportKind::BlendModeSubstituted { original } => (
            format!("blend_mode_substituted:{}", original.as_wire()),
            substituted_blend_label(*original, l).to_string(),
            String::new(),
        ),
        ImportReportKind::TextWithoutPixels => (
            "text_without_pixels".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_TEXT_WITHOUT_PIXELS),
            String::new(),
        ),
        ImportReportKind::SmartObjectWithoutPixels => (
            "smart_object_without_pixels".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_SMART_OBJECT_WITHOUT_PIXELS),
            String::new(),
        ),
        ImportReportKind::ToneEffect => (
            "tone_effect".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_TONE_EFFECT),
            String::new(),
        ),
        ImportReportKind::BorderEffect => (
            "border_effect".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_BORDER_EFFECT),
            String::new(),
        ),
        ImportReportKind::VectorWithoutPixels => (
            "vector_without_pixels".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_VECTOR_WITHOUT_PIXELS),
            String::new(),
        ),
        ImportReportKind::FrameWithoutPixels => (
            "frame_without_pixels".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_FRAME_WITHOUT_PIXELS),
            String::new(),
        ),
        ImportReportKind::ThreeDWithoutPixels => (
            "three_d_without_pixels".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_3D_WITHOUT_PIXELS),
            String::new(),
        ),
        ImportReportKind::TransformedWithoutPixels => (
            "transformed_without_pixels".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_TRANSFORMED_WITHOUT_PIXELS),
            String::new(),
        ),
        ImportReportKind::UnsupportedAdjustment { key } => (
            "unsupported_adjustment".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_UNSUPPORTED_ADJUSTMENT),
            match key.as_str() {
                "brit" | "CgEd" => t(MessageId::RESOURCES_FILTER_BRIGHTNESS_CONTRAST),
                "levl" => t(MessageId::RESOURCES_FILTER_LEVELS),
                "curv" => t(MessageId::RESOURCES_FILTER_CURVES),
                "hue2" | "hue " => t(MessageId::RESOURCES_FILTER_HUE_SATURATION),
                "blnc" => t(MessageId::RESOURCES_FILTER_COLOR_BALANCE),
                "post" => t(MessageId::RESOURCES_FILTER_POSTERIZE),
                "thrs" => t(MessageId::RESOURCES_FILTER_THRESHOLD),
                "grdm" => t(MessageId::RESOURCES_FILTER_GRADIENT_MAP),
                "expA" => t(MessageId::RESOURCES_FILTER_EXPOSURE),
                "vibA" => t(MessageId::RESOURCES_FILTER_VIBRANCE),
                "blwh" => t(MessageId::RESOURCES_FILTER_BLACK_WHITE),
                other => other.to_owned(),
            },
        ),
        ImportReportKind::UnsupportedFillWithoutPixels { key } => (
            "unsupported_fill_without_pixels".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_UNSUPPORTED_FILL),
            match key.as_str() {
                "GdFl" => t(MessageId::COMMAND_GRADIENT),
                "PtFl" => t(MessageId::DOCUMENTS_IMPORT_REPORT_FILL_PATTERN),
                "SoCo" => t(MessageId::RESOURCES_FILTER_SOLID_COLOR),
                other => other.to_owned(),
            },
        ),
        ImportReportKind::UnrecognizedLayerData { key } => svg_unrecognized_data_row(key, l)
            .unwrap_or_else(|| {
                (
                    "unrecognized_layer_data".into(),
                    t(MessageId::DOCUMENTS_IMPORT_REPORT_UNRECOGNIZED_DATA),
                    key.clone(),
                )
            }),
        ImportReportKind::UnrecognizedLayerDataKeptPixels { key } => (
            "unrecognized_layer_data_kept_pixels".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_UNRECOGNIZED_DATA_KEPT),
            key.clone(),
        ),
        ImportReportKind::UnsupportedLayerPixels => (
            "unsupported_layer_pixels".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_UNSUPPORTED_EXPRESSION_COLOR),
            String::new(),
        ),
        ImportReportKind::DamagedLayerSkipped => (
            "damaged_layer_skipped".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_DAMAGED_LAYERS),
            String::new(),
        ),
        ImportReportKind::DamagedMaskSkipped => (
            "damaged_mask_skipped".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_DAMAGED_MASKS),
            String::new(),
        ),
        ImportReportKind::DamagedLayerAreasCleared => (
            "damaged_layer_areas_cleared".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_DAMAGED_AREAS),
            String::new(),
        ),
        ImportReportKind::DamagedGroupsSkipped => (
            "damaged_groups_skipped".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_DAMAGED_GROUPS),
            String::new(),
        ),
        ImportReportKind::DamagedChannelsSkipped { count, channels } => {
            let detail = if channels.is_empty() {
                count.to_string()
            } else {
                channels.join(", ")
            };
            (
                "damaged_channels_skipped".into(),
                t(MessageId::DOCUMENTS_IMPORT_REPORT_DAMAGED_CHANNELS),
                detail,
            )
        }
        ImportReportKind::SmartFilterMaskNotApplied => (
            "smart_filter_mask_not_applied".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_SMART_FILTER_MASK),
            String::new(),
        ),
        ImportReportKind::ClippingDropped => (
            "clipping_dropped".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_CLIPPING_DROPPED),
            String::new(),
        ),
        ImportReportKind::ChannelRestrictions => (
            "channel_restrictions".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_CHANNEL_RESTRICTIONS),
            String::new(),
        ),
        ImportReportKind::TextAsPixels => (
            "text_as_pixels".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_TEXT_PIXELS),
            String::new(),
        ),
        ImportReportKind::SmartObjectAsPixels => (
            "smart_object_as_pixels".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_SMART_OBJECT_PIXELS),
            String::new(),
        ),
        ImportReportKind::ShapeAsPixels => (
            "shape_as_pixels".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_SHAPE_PIXELS),
            String::new(),
        ),
        ImportReportKind::VectorMaskAsPixels => (
            "vector_mask_as_pixels".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_VECTOR_MASK_PIXELS),
            String::new(),
        ),
        ImportReportKind::MaskFeatherOrDensityApplied => (
            "mask_feather_or_density_applied".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_MASK_FEATHER_DENSITY),
            String::new(),
        ),
        ImportReportKind::VectorBrushSimplified => (
            "vector_brush_simplified".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_VECTOR_BRUSH_SIMPLIFIED),
            String::new(),
        ),
        ImportReportKind::ThreeDAsPixels => (
            "three_d_as_pixels".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_3D_PIXELS),
            String::new(),
        ),
        ImportReportKind::VideoAsPixels => (
            "video_as_pixels".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_VIDEO_PIXELS),
            String::new(),
        ),
        ImportReportKind::FrameAsPixels => (
            "frame_as_pixels".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_FRAME_PIXELS),
            String::new(),
        ),
        ImportReportKind::SolidFillAsPixels => (
            "solid_fill_as_pixels".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_SOLID_FILL_PIXELS),
            String::new(),
        ),
        ImportReportKind::PatternFillAsPixels => (
            "pattern_fill_as_pixels".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_PATTERN_FILL_PIXELS),
            String::new(),
        ),
        ImportReportKind::GradientFillAsPixels => (
            "gradient_fill_as_pixels".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_GRADIENT_FILL_PIXELS),
            String::new(),
        ),
        ImportReportKind::ClippedAdjustmentGrouped => (
            "clipped_adjustment_grouped".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_CLIPPED_ADJUSTMENT),
            String::new(),
        ),
        ImportReportKind::FillBaseGrouped => (
            "fill_base_grouped".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_FILL_BASE),
            String::new(),
        ),
        ImportReportKind::PassThroughIsolated => (
            "pass_through_isolated".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_PASS_THROUGH),
            String::new(),
        ),
        ImportReportKind::ClippedLayersBlendedAsGroup => (
            "clipped_layers_blended_as_group".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_CLIPS_BLENDED_AS_GROUP),
            String::new(),
        ),
        ImportReportKind::DeepGroupFlattened => (
            "deep_group_flattened".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_DEEP_GROUP),
            String::new(),
        ),
        ImportReportKind::FillOpacityCombined => (
            "fill_opacity_combined".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_FILL_OPACITY_COMBINED),
            String::new(),
        ),
        ImportReportKind::ArtboardAsGroup => (
            "artboard_as_group".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_ARTBOARD),
            String::new(),
        ),
        ImportReportKind::DraftLayerShown => (
            "draft_layer_shown".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_DRAFT_LAYER),
            String::new(),
        ),
        ImportReportKind::ColorConverted { from, to } => {
            let mut args = FluentArgs::new();
            args.set("from", from.as_str());
            args.set("to", to.as_str());
            (
                format!("color_converted:{from}:{to}"),
                l.format(MessageId::DOCUMENTS_IMPORT_REPORT_COLOR_CONVERTED, &args),
                String::new(),
            )
        }
        ImportReportKind::AssumedColorConverted { from, to } => {
            let mut args = FluentArgs::new();
            args.set("from", from.as_str());
            args.set("to", to.as_str());
            (
                format!("assumed_color_converted:{from}:{to}"),
                l.format(MessageId::DOCUMENTS_IMPORT_REPORT_ASSUMED_COLOR_CONVERTED, &args),
                String::new(),
            )
        }
        ImportReportKind::HdrLutProfileApproximated { profile } => {
            let mut args = FluentArgs::new();
            args.set("profile", profile.as_str());
            (
                format!("hdr_lut_profile_approximated:{profile}"),
                l.format(MessageId::DOCUMENTS_IMPORT_REPORT_HDR_LUT_APPROX, &args),
                String::new(),
            )
        }
        ImportReportKind::FlattenedColorMode { mode } => {
            let mut args = FluentArgs::new();
            args.set("mode", mode.as_str());
            (
                format!("flattened_color_mode:{mode}"),
                l.format(MessageId::DOCUMENTS_IMPORT_REPORT_FLATTENED_MODE, &args),
                String::new(),
            )
        }
        ImportReportKind::CloseMatchCurves => (
            "close_match_curves".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_CLOSE_MATCH_CURVES),
            String::new(),
        ),
        ImportReportKind::CloseMatchHueSaturation => (
            "close_match_hue_saturation".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_CLOSE_MATCH_HSL),
            String::new(),
        ),
        ImportReportKind::CloseMatchBrightnessContrast => (
            "close_match_brightness_contrast".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_CLOSE_MATCH_BC),
            String::new(),
        ),
        ImportReportKind::CloseMatchLegacyBrightnessContrast => (
            "close_match_legacy_brightness_contrast".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_CLOSE_MATCH_LEGACY_BC),
            String::new(),
        ),
        ImportReportKind::CloseMatchPosterize => (
            "close_match_posterize".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_CLOSE_MATCH_POSTERIZE),
            String::new(),
        ),
        ImportReportKind::CloseMatchThreshold => (
            "close_match_threshold".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_CLOSE_MATCH_THRESHOLD),
            String::new(),
        ),
        ImportReportKind::CloseMatchInvert => (
            "close_match_invert".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_CLOSE_MATCH_INVERT),
            String::new(),
        ),
        ImportReportKind::CloseMatchColorLookup => (
            "close_match_color_lookup".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_CLOSE_MATCH_COLOR_LOOKUP),
            String::new(),
        ),
        ImportReportKind::CloseMatchExposure => (
            "close_match_exposure".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_CLOSE_MATCH_EXPOSURE),
            String::new(),
        ),
        ImportReportKind::CloseMatchVibrance => (
            "close_match_vibrance".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_CLOSE_MATCH_VIBRANCE),
            String::new(),
        ),
        ImportReportKind::CloseMatchColorBalance => (
            "close_match_color_balance".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_CLOSE_MATCH_COLOR_BALANCE),
            String::new(),
        ),
        ImportReportKind::CloseMatchBlackWhite => (
            "close_match_black_white".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_CLOSE_MATCH_BLACK_WHITE),
            String::new(),
        ),
        ImportReportKind::CloseMatchPhotoFilter => (
            "close_match_photo_filter".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_CLOSE_MATCH_PHOTO_FILTER),
            String::new(),
        ),
        ImportReportKind::CloseMatchGradientMap => (
            "close_match_gradient_map".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_CLOSE_MATCH_GRADIENT_MAP),
            String::new(),
        ),
        ImportReportKind::CloseMatchBlend { blend } => (
            "close_match_blend".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_CLOSE_MATCH_BLEND),
            blend.clone(),
        ),
        ImportReportKind::CloseMatchSelectiveColor => (
            "close_match_selective_color".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_CLOSE_MATCH_SELECTIVE_COLOR),
            String::new(),
        ),
        ImportReportKind::AdjustmentRangeClamped { adjustment } => (
            "adjustment_range_clamped".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_ADJUSTMENT_CLAMPED),
            adjustment.clone(),
        ),
        ImportReportKind::DamagedLayersSalvaged => (
            "damaged_layers_salvaged".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_DAMAGED_SALVAGED),
            String::new(),
        ),
        ImportReportKind::EffectAsLayer { style } => (
            "effect_as_layer".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_EFFECT_AS_LAYER),
            style_label(*style, l).to_string(),
        ),
        ImportReportKind::BorderAsLayer => (
            "border_as_layer".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_BORDER_AS_LAYER),
            String::new(),
        ),
        ImportReportKind::TextInShape => (
            "text_in_shape".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_TEXT_IN_SHAPE),
            String::new(),
        ),
        ImportReportKind::TextSettingNotKept { setting } => (
            "text_setting_not_kept".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_TEXT_SETTING),
            text_setting_label(*setting, l).to_string(),
        ),
        ImportReportKind::AnimationTimingNotKept => (
            "animation_timing_not_kept".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_ANIMATION_TIMING),
            String::new(),
        ),
        ImportReportKind::OnlyFirstFrameImported => (
            "only_first_frame_imported".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_FIRST_FRAME_ONLY),
            String::new(),
        ),
        ImportReportKind::OnlyPrimaryImageImported => (
            "only_primary_image_imported".into(),
            t(MessageId::DOCUMENTS_IMPORT_REPORT_PRIMARY_IMAGE_ONLY),
            String::new(),
        ),
        ImportReportKind::StandInFont { wanted, used } => {
            let mut args = FluentArgs::new();
            args.set("wanted", wanted.as_str());
            args.set("used", used.as_str());
            (
                format!("stand_in_font:{wanted}:{used}"),
                l.format(MessageId::DOCUMENTS_IMPORT_REPORT_STAND_IN_FONT, &args),
                String::new(),
            )
        }
    }
}

fn note_phrase(kind: &ImportReportKind, l: &Localizer) -> String {
    match kind {
        ImportReportKind::LayerStyle { style } => style_label(*style, l).to_string(),
        _ => kind_row_key_and_title(kind, l).1,
    }
}

fn substituted_blend_note_sentence(original: ImportSubstitutedBlend, l: &Localizer) -> String {
    l.text(match original {
        ImportSubstitutedBlend::Dissolve => MessageId::DOCUMENTS_IMPORT_REPORT_NOTE_BLEND_DISSOLVE,
        ImportSubstitutedBlend::DarkerColor => {
            MessageId::DOCUMENTS_IMPORT_REPORT_NOTE_BLEND_DARKER_COLOR
        }
        ImportSubstitutedBlend::LighterColor => {
            MessageId::DOCUMENTS_IMPORT_REPORT_NOTE_BLEND_LIGHTER_COLOR
        }
        ImportSubstitutedBlend::Unknown => MessageId::DOCUMENTS_IMPORT_REPORT_NOTE_BLEND_UNKNOWN,
    })
    .to_string()
}

pub fn format_layer_import_note(
    layer: u64,
    note: &ImportNoteRecord,
    l: &Localizer,
) -> Option<LayerImportNoteView> {
    if note.items.is_empty() {
        return None;
    }
    let mut phrases = Vec::new();
    let mut sentences = Vec::new();
    for item in &note.items {
        if let ImportReportKind::BlendModeSubstituted { original } = item {
            let sentence = substituted_blend_note_sentence(*original, l);
            if !sentences.contains(&sentence) {
                sentences.push(sentence);
            }
            continue;
        }
        let phrase = note_phrase(item, l);
        if !phrases.contains(&phrase) {
            phrases.push(phrase);
        }
    }
    let missing = match phrases.as_slice() {
        [] => None,
        [single] => {
            let mut args = FluentArgs::new();
            args.set("item", single.as_str());
            Some(l.format(MessageId::DOCUMENTS_IMPORT_REPORT_NOTE_SINGLE, &args))
        }
        [first, second] => {
            let mut args = FluentArgs::new();
            args.set("first", first.as_str());
            args.set("second", second.as_str());
            Some(l.format(MessageId::DOCUMENTS_IMPORT_REPORT_NOTE_TWO, &args))
        }
        many => {
            let joined = many.join(", ");
            let mut args = FluentArgs::new();
            args.set("items", joined.as_str());
            Some(l.format(MessageId::DOCUMENTS_IMPORT_REPORT_NOTE_MULTIPLE, &args))
        }
    };
    let mut parts = Vec::new();
    if let Some(missing) = missing {
        parts.push(missing);
    }
    parts.extend(sentences);
    if parts.is_empty() {
        return None;
    }
    let summary = parts.join(" ");
    Some(LayerImportNoteView {
        layer,
        summary,
        report_label: l.text(MessageId::COMMAND_IMPORT_REPORT),
        dismiss_label: l.text(MessageId::DOCUMENTS_IMPORT_REPORT_DISMISS),
        accessible_label: l.text(MessageId::DOCUMENTS_IMPORT_REPORT_NOTES_LABEL),
    })
}

pub fn format_import_report_short_summary(report: &ImportReportRecord, l: &Localizer) -> String {
    const MAX_PHRASES: usize = 3;
    let mut phrases: Vec<String> = Vec::new();
    for group in [ImportReportGroup::NotImported, ImportReportGroup::Converted] {
        for item in report.items_in(group) {
            let (_, title, _) = kind_row_key_and_title(&item.kind, l);
            if !title.is_empty() && !phrases.contains(&title) {
                phrases.push(title);
                if phrases.len() >= MAX_PHRASES {
                    return phrases.join(", ");
                }
            }
        }
    }
    if phrases.is_empty()
        && let Some(extras) = format_extras_line(&report.extras, l)
    {
        return extras;
    }
    phrases.join(", ")
}

pub fn format_extras_line(extras: &ImportDocumentExtras, l: &Localizer) -> Option<String> {
    if extras.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    for (count, message) in [
        (extras.layer_comps, MessageId::DOCUMENTS_IMPORT_EXTRA_LAYER_COMPS),
        (extras.paths, MessageId::DOCUMENTS_IMPORT_EXTRA_PATHS),
        (extras.slices, MessageId::DOCUMENTS_IMPORT_EXTRA_SLICES),
        (extras.notes, MessageId::DOCUMENTS_IMPORT_EXTRA_NOTES),
        (extras.samplers, MessageId::DOCUMENTS_IMPORT_EXTRA_SAMPLERS),
        (extras.timeline, MessageId::DOCUMENTS_IMPORT_EXTRA_TIMELINE),
        (
            extras.spot_channels,
            MessageId::DOCUMENTS_IMPORT_EXTRA_SPOT_CHANNELS,
        ),
        (extras.labels, MessageId::DOCUMENTS_IMPORT_EXTRA_LABELS),
        (
            extras.pixel_and_position_locks,
            MessageId::DOCUMENTS_IMPORT_EXTRA_LOCKS,
        ),
        (extras.linked_layers, MessageId::DOCUMENTS_IMPORT_EXTRA_LINKED),
        (extras.dropped_guides, MessageId::DOCUMENTS_IMPORT_EXTRA_GUIDES),
        (extras.drawing_guides, MessageId::DOCUMENTS_IMPORT_EXTRA_DRAWING_GUIDES),
        (extras.reference_layers, MessageId::DOCUMENTS_IMPORT_EXTRA_REFERENCE_LAYERS),
        (extras.reference_images, MessageId::DOCUMENTS_IMPORT_EXTRA_REFERENCE_IMAGES),
    ] {
        if count > 0 {
            let mut args = FluentArgs::new();
            args.set("count", count);
            parts.push(l.format(message, &args));
        }
    }
    if parts.is_empty() {
        return None;
    }
    let joined = parts.join(", ");
    let mut args = FluentArgs::new();
    args.set("items", joined.as_str());
    Some(l.format(MessageId::DOCUMENTS_IMPORT_REPORT_ALSO_NOT_IMPORTED, &args))
}

struct PendingLayer {
    name: String,
    details: Vec<String>,
    hidden: bool,
    layer: Option<u64>,
}

struct PendingRow {
    title: String,
    document_details: Vec<String>,
    layers: Vec<PendingLayer>,
    layer_indices: BTreeMap<(Option<layer_core::PortableId>, String), usize>,
}

fn build_rows<'a>(
    doc: &Document,
    items: impl Iterator<Item = &'a ImportReportItem>,
    group: ImportReportGroup,
    expanded: &BTreeSet<(ImportReportGroup, usize)>,
    l: &Localizer,
) -> Vec<ImportReportRowView> {
    let mut order: Vec<String> = Vec::new();
    let mut buckets: BTreeMap<String, PendingRow> = BTreeMap::new();

    for item in items {
        let (key, title, kind_detail) = kind_row_key_and_title(&item.kind, l);
        let bucket = buckets.entry(key.clone()).or_insert_with(|| {
            order.push(key);
            PendingRow {
                title,
                document_details: Vec::new(),
                layers: Vec::new(),
                layer_indices: BTreeMap::new(),
            }
        });

        let resolved_handle = item
            .occurrence_id
            .and_then(|id| doc.artwork.occurrences.resolve(id))
            .filter(|&h| doc.scene().occurrence(h).is_some());
        let live_name = resolved_handle
            .and_then(|h| doc.scene().occurrence(h))
            .map(|occ| occ.name.to_string());
        let display_name = live_name.or_else(|| item.layer_name.clone());

        if let Some(name) = display_name {
            let layer_key = (item.occurrence_id, name.clone());
            let entry_index = match bucket.layer_indices.get(&layer_key).copied() {
                Some(index) => index,
                None => {
                    let index = bucket.layers.len();
                    bucket.layers.push(PendingLayer {
                        name,
                        details: Vec::new(),
                        hidden: item.hidden,
                        layer: resolved_handle.map(occurrence_token),
                    });
                    bucket.layer_indices.insert(layer_key, index);
                    index
                }
            };
            let entry = &mut bucket.layers[entry_index];
            entry.hidden |= item.hidden;
            if !kind_detail.is_empty() && !entry.details.contains(&kind_detail) {
                entry.details.push(kind_detail);
            }
            for font in &item.fonts {
                if !font.is_empty() && !entry.details.contains(font) {
                    entry.details.push(font.clone());
                }
            }
        } else if !kind_detail.is_empty() && !bucket.document_details.contains(&kind_detail) {
            bucket.document_details.push(kind_detail);
        }
    }

    let hidden_label = l.text(MessageId::DOCUMENTS_IMPORT_REPORT_HIDDEN);
    order
        .into_iter()
        .enumerate()
        .filter_map(|(index, key)| {
            let bucket = buckets.remove(&key)?;
            let count_label = if !bucket.layers.is_empty() {
                let mut args = FluentArgs::new();
                args.set("count", bucket.layers.len());
                l.format(MessageId::DOCUMENTS_IMPORT_REPORT_LAYER_COUNT, &args)
            } else if !bucket.document_details.is_empty() {
                bucket.document_details.join(", ")
            } else {
                String::new()
            };
            let layers: Vec<_> = bucket
                .layers
                .into_iter()
                .map(|entry| {
                    let joined = entry.details.join(", ");
                    let detail = if entry.hidden {
                        if joined.is_empty() {
                            hidden_label.to_string()
                        } else {
                            format!("{joined} · {hidden_label}")
                        }
                    } else {
                        joined
                    };
                    ImportReportLayerEntry {
                        name: entry.name,
                        detail,
                        hidden: entry.hidden,
                        hidden_label: hidden_label.clone(),
                        layer: entry.layer,
                    }
                })
                .collect();
            let is_expanded = !layers.is_empty() && expanded.contains(&(group, index));
            Some(ImportReportRowView {
                title: bucket.title,
                count_label,
                expanded: is_expanded,
                layers,
            })
        })
        .collect()
}

pub(crate) fn build_import_report_view(
    doc: &Document,
    report: &ImportReportRecord,
    state: &ImportReportState,
    has_saved_composite_in_memory: bool,
    l: &Localizer,
) -> ImportReportView {
    let photo_only = report.is_photo_omission_only();
    let subtitle = if photo_only {
        report.source_name.clone()
    } else {
        let layer_count = doc.scene().order().len();
        let mut subtitle_args = FluentArgs::new();
        subtitle_args.set("name", report.source_name.as_str());
        subtitle_args.set("count", layer_count);
        l.format(MessageId::DOCUMENTS_IMPORT_REPORT_SUBTITLE, &subtitle_args)
    };

    let from_svg = is_svg_source_name(&report.source_name);
    let not_imported_rows = build_rows(
        doc,
        report.items_in(ImportReportGroup::NotImported),
        ImportReportGroup::NotImported,
        &state.expanded,
        l,
    );
    let extras_line = format_extras_line(&report.extras, l);
    let converted_rows = build_rows(
        doc,
        report.items_in(ImportReportGroup::Converted),
        ImportReportGroup::Converted,
        &state.expanded,
        l,
    );

    let mut sections = Vec::new();
    if !not_imported_rows.is_empty() || extras_line.is_some() {
        let (heading, section_subtitle) = if photo_only {
            (
                l.text(MessageId::DOCUMENTS_IMPORT_REPORT_NOT_IMPORTED_PHOTO_HEADING),
                Arc::from(""),
            )
        } else {
            (
                l.text(MessageId::DOCUMENTS_IMPORT_REPORT_NOT_IMPORTED_HEADING),
                l.text(MessageId::DOCUMENTS_IMPORT_REPORT_NOT_IMPORTED_SUB),
            )
        };
        sections.push(ImportReportSectionView {
            group: ImportReportGroup::NotImported,
            heading,
            subtitle: section_subtitle,
            rows: not_imported_rows,
            extras_line,
        });
    }
    if !converted_rows.is_empty() {
        sections.push(ImportReportSectionView {
            group: ImportReportGroup::Converted,
            heading: l.text(MessageId::DOCUMENTS_IMPORT_REPORT_CONVERTED_HEADING),
            subtitle: l.text(MessageId::DOCUMENTS_IMPORT_REPORT_CONVERTED_SUB),
            rows: converted_rows,
            extras_line: None,
        });
    }

    let title = if sections.is_empty() || photo_only {
        l.text(MessageId::DOCUMENTS_IMPORT_REPORT_CLEAN_TITLE)
    } else {
        l.text(MessageId::DOCUMENTS_IMPORT_REPORT_TITLE)
    };
    ImportReportView {
        id: state.id,
        dialog: DialogIntent::editor(Some(DialogPrimary::Close)),
        title,
        subtitle,
        done_label: l.text(MessageId::COMMON_DONE),
        saved_image_label: l.text(MessageId::DOCUMENTS_IMPORT_REPORT_SAVED_IMAGE),
        no_saved_image_label: l.text(MessageId::DOCUMENTS_IMPORT_REPORT_NO_SAVED_IMAGE),
        has_saved_image_actions: has_saved_composite_in_memory,
        file_had_saved_image: report.has_saved_composite,
        saved_image_applicable: !photo_only && !from_svg,
        compare_label: l.text(MessageId::DOCUMENTS_IMPORT_REPORT_COMPARE),
        use_flattened_label: l.text(MessageId::DOCUMENTS_IMPORT_REPORT_USE_FLATTENED),
        sections,
        clear_notes_label: l.text(MessageId::DOCUMENTS_IMPORT_REPORT_CLEAR_NOTES),
        can_clear_notes: doc.has_import_notes(),
    }
}

pub(crate) fn build_import_compare_bar(
    state: &ImportReportState,
    l: &Localizer,
) -> Option<ImportCompareBarView> {
    state.comparing.then(|| ImportCompareBarView {
        id: state.id,
        label: l.text(MessageId::DOCUMENTS_IMPORT_REPORT_COMPARING),
        back_label: l.text(MessageId::DOCUMENTS_IMPORT_REPORT_BACK),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        CommandId, ImportIntent, ImportOutcome, Modifiers, PhotoOpenPolicy, Platform, UiAction,
        UiInput, UiLanguage, UiSession, photo_decode_limits, read_import_with_decoder,
        refusal_message,
    };
    use psd_format::{BlendMode, LayerSpec, PixelData, PsdBuilder, TaggedBlock};
    use std::io::Cursor;
    use std::sync::atomic::AtomicBool;

    fn sample_psd_bytes(with_changes: bool, with_composite: bool) -> Vec<u8> {
        let mut builder = PsdBuilder::new(8, 8);
        builder.push_layer(LayerSpec::new(
            "Background",
            0,
            0,
            8,
            8,
            PixelData::Rgba8([200, 40, 40, 255].repeat(64)),
        ));
        if with_changes {
            let mut styled = LayerSpec::new(
                "Shadow Layer",
                0,
                0,
                8,
                8,
                PixelData::Rgba8([40, 200, 40, 255].repeat(64)),
            );
            styled.extra_blocks.push(TaggedBlock::knockout(1));
            styled.fill_opacity = Some(128);
            builder.push_layer(styled);

            let mut hidden = LayerSpec::new(
                "Hidden Dissolve",
                0,
                0,
                8,
                8,
                PixelData::Rgba8([40, 40, 200, 255].repeat(64)),
            );
            hidden.blend_mode = BlendMode::Dissolve;
            hidden.visible = false;
            builder.push_layer(hidden);
        }
        if with_composite {
            builder.composite(PixelData::Rgba8([0, 220, 220, 255].repeat(64)));
        }
        builder.to_bytes().unwrap()
    }

    fn open_psd_session(bytes: &[u8], name: &str) -> UiSession<crate::session::test_support::Recorder> {
        let en = Localizer::shared(UiLanguage::English);
        let outcome = read_import_with_decoder(
            Cursor::new(bytes.to_vec()),
            ImportIntent::Open,
            PhotoOpenPolicy::default(),
            Arc::from(name),
            Default::default(),
            photo_decode_limits(),
            &AtomicBool::new(false),
            |_, _, _| Err("photo decoder must not run for PSD".into()),
        )
        .unwrap_or_else(|e| panic!("PSD open failed: {e}"));
        let ImportOutcome::Editable(imported) = outcome else {
            panic!("expected editable PSD import");
        };
        assert_eq!(imported.source, crate::ImportSource::Psd);
        let mut session = crate::session::test_support::launched(
            UiSession::from_project_localized(
                crate::session::test_support::Recorder::default(),
                imported.project,
                crate::BeginSource::Clean,
                [1280, 800],
                Platform::Gtk,
                en,
            )
            .unwrap(),
        );
        let change = session.finish_psd_open(
            imported.psd_source_name.unwrap_or_else(|| name.to_owned()),
            imported.saved_composite,
        );
        assert_ne!(change.regions, 0);
        session
    }

    #[test]
    fn psd_open_report_lifecycle_compare_escape_flattened_undo_dismiss_clear_and_clean_notice() {
        let bytes = sample_psd_bytes(true, true);
        let mut session = open_psd_session(&bytes, "Hero.psd");

        let report = session.import_report_view().expect("report opens when PSD has changes");
        assert!(report.subtitle.contains("Hero.psd"));
        assert!(report.has_saved_image_actions);
        assert!(report.file_had_saved_image);
        assert!(report.can_clear_notes);
        assert!(report.sections.iter().any(|s| s.group == ImportReportGroup::NotImported));
        assert!(report.sections.iter().any(|s| s.group == ImportReportGroup::Converted));
        let not_imp = report
            .sections
            .iter()
            .find(|s| s.group == ImportReportGroup::NotImported)
            .unwrap();
        assert!(not_imp.rows[0].expanded);
        assert!(
            not_imp
                .rows
                .iter()
                .flat_map(|r| &r.layers)
                .any(|l| l.name == "Hidden Dissolve" && l.hidden && l.detail.contains("hidden"))
        );

        let shadow_layer = session
            .state()
            .layers
            .iter()
            .find(|l| l.label == "Shadow Layer")
            .unwrap()
            .clone();
        assert_eq!(shadow_layer.import_note_label.as_deref(), Some("Import notes"));

        let report_id = session.import_report_view().unwrap().id;
        let c = session
            .dispatch(UiAction::ImportReport {
                action: ImportReportAction::ToggleRow {
                    id: report_id,
                    group: ImportReportGroup::NotImported,
                    index: 0,
                },
            })
            .unwrap();
        assert_ne!(c.regions, 0);
        assert!(!session.import_report_view().unwrap().sections[0].rows[0].expanded);

        let c = session
            .dispatch(UiAction::ImportReport {
                action: ImportReportAction::StartCompare { id: report_id },
            })
            .unwrap();
        assert_ne!(c.regions, 0);
        assert!(c.canvas_wake);
        assert!(session.import_report_view().is_none());
        assert!(session.import_compare_bar().is_some());

        let reply = session
            .input(UiInput::Key {
                latin: None,
                key: "Escape".into(),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::default(),
                divider: None,
                editing: false,
            })
            .unwrap();
        assert!(reply.handled);
        assert!(session.import_compare_bar().is_none());
        assert!(session.import_report_view().is_some());

        let report_id = session.import_report_view().unwrap().id;
        let c = session
            .dispatch(UiAction::ImportReport {
                action: ImportReportAction::StartCompare { id: report_id },
            })
            .unwrap();
        assert!(c.canvas_wake);
        let compare_id = session.import_compare_bar().unwrap().id;
        let c = session
            .dispatch(UiAction::ImportReport {
                action: ImportReportAction::StopCompare { id: compare_id },
            })
            .unwrap();
        assert!(c.canvas_wake);
        assert!(session.import_compare_bar().is_none());
        let report_id = session.import_report_view().unwrap().id;

        let c = session
            .dispatch(UiAction::ImportReport {
                action: ImportReportAction::SelectLayer { id: report_id, layer: shadow_layer.id },
            })
            .unwrap();
        assert_ne!(c.regions, 0);
        assert!(session.import_report_view().is_none());
        let props = &session.state().layer_properties;
        let note = props.import_note.as_ref().expect("selected affected layer has properties note");
        assert_eq!(note.layer, shadow_layer.id);
        assert!(!note.summary.is_empty());
        assert!(props.disclosure.import_note_warning);
        assert_eq!(props.disclosure.summary, note.summary);

        let doc_epoch = session.state().document_file.epoch;
        let c = session
            .dispatch(UiAction::ImportReport {
                action: ImportReportAction::DismissLayerNote { layer: shadow_layer.id, document_epoch: doc_epoch },
            })
            .unwrap();
        assert_ne!(c.regions, 0);
        assert!(session.state().layer_properties.import_note.is_none());
        assert!(!session.state().layer_properties.disclosure.import_note_warning);
        assert!(session.command(CommandId::ImportReport).enabled);
        let hidden_layer = session
            .state()
            .layers
            .iter()
            .find(|l| l.label == "Hidden Dissolve")
            .unwrap();
        assert_eq!(hidden_layer.import_note_label.as_deref(), Some("Import notes"));

        let c = session.dispatch(UiAction::Invoke { command: CommandId::ImportReport }).unwrap();
        assert_ne!(c.regions, 0);
        let report_id = session.import_report_view().unwrap().id;
        assert!(session.import_report_view().unwrap().can_clear_notes);
        let c = session
            .dispatch(UiAction::ImportReport { action: ImportReportAction::ClearNotes { id: report_id } })
            .unwrap();
        assert_ne!(c.regions, 0);
        assert!(!session.import_report_view().unwrap().can_clear_notes);
        assert!(session.state().layers.iter().all(|l| l.import_note_label.is_none()));
        assert!(session.command(CommandId::ImportReport).enabled);

        let layers_before = session.state().layers.len();
        assert!(layers_before >= 3);
        let c = session
            .dispatch(UiAction::ImportReport { action: ImportReportAction::UseFlattenedImage { id: report_id } })
            .unwrap();
        assert_ne!(c.regions, 0);
        assert!(session.import_report_view().is_none());
        assert_eq!(session.state().layers.len(), 1);

        let c = session.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        assert_ne!(c.regions, 0);
        assert_eq!(session.state().layers.len(), layers_before);

        let clean_bytes = sample_psd_bytes(false, true);
        let mut clean = open_psd_session(&clean_bytes, "Clean.psd");
        assert!(clean.import_report_view().is_none());
        let notice = clean.state().notice.as_ref().expect("clean import shows toast");
        assert!(notice.text.contains("Clean"));
        assert!(clean.command(CommandId::ImportReport).enabled);
        let c = clean.dispatch(UiAction::Invoke { command: CommandId::ImportReport }).unwrap();
        assert_ne!(c.regions, 0);
        let clean_report = clean.import_report_view().expect("clean report opens on demand");
        assert!(clean_report.sections.is_empty());
        assert!(clean_report.has_saved_image_actions);
        let c = clean
            .dispatch(UiAction::ImportReport { action: ImportReportAction::StartCompare { id: clean_report.id } })
            .unwrap();
        assert!(c.canvas_wake);
        let clean_cmp_id = clean.import_compare_bar().unwrap().id;
        let c = clean
            .dispatch(UiAction::ImportReport { action: ImportReportAction::StopCompare { id: clean_cmp_id } })
            .unwrap();
        assert!(c.canvas_wake);
        assert!(clean.import_report_view().is_some());
    }

    #[test]
    fn psd_without_saved_image_hides_compare_and_refuses_place_while_saved_image_places() {
        let no_comp = sample_psd_bytes(true, false);
        let session = open_psd_session(&no_comp, "NoSaved.psd");
        let report = session.import_report_view().expect("report opens");
        assert!(!report.has_saved_image_actions);
        assert!(!report.file_had_saved_image);
        assert!(!report.no_saved_image_label.is_empty());

        let place_err = match read_import_with_decoder(
            Cursor::new(no_comp),
            ImportIntent::Place,
            PhotoOpenPolicy::default(),
            Arc::from("NoSaved.psd"),
            Default::default(),
            photo_decode_limits(),
            &AtomicBool::new(false),
            |_, _, _| Err("photo decoder must not run".into()),
        ) {
            Err(err) => err,
            Ok(_) => panic!("expected Place refusal when PSD has no saved composite"),
        };
        assert_eq!(place_err, PSD_ERROR_PLACE_NO_IMAGE);
        assert_eq!(
            refusal_message(&place_err),
            Some(MessageId::DOCUMENTS_IMPORT_REPORT_PLACE_NO_IMAGE)
        );

        let with_comp = sample_psd_bytes(true, true);
        let placed = read_import_with_decoder(
            Cursor::new(with_comp),
            ImportIntent::Place,
            PhotoOpenPolicy::default(),
            Arc::from("WithSaved.psd"),
            Default::default(),
            photo_decode_limits(),
            &AtomicBool::new(false),
            |_, _, _| Err("photo decoder must not run".into()),
        )
        .unwrap_or_else(|e| panic!("PSD place with saved image failed: {e}"));
        assert!(matches!(placed, ImportOutcome::Editable(_)));
    }

    #[test]
    fn an_unsupported_color_profile_is_not_reported_as_a_damaged_file() {
        let en = Localizer::shared(UiLanguage::English);
        let err = layer_psd::PsdImportError::UnsupportedColorProfile("non-RGB".into());
        for place in [false, true] {
            assert_eq!(localize_psd_error(encode_psd_import_error(&err, place), &en), "Unsupported color profile");
        }
    }

    #[test]
    fn clip_report_shows_painter_facing_rows_without_internal_tags_and_localizes_worker_error() {
        let en = Localizer::shared(UiLanguage::English);
        assert_eq!(
            localize_psd_error(PSD_ERROR_WORKER_UNAVAILABLE.into(), &en),
            "Background import is unavailable in this browser",
        );

        let doc = Document::new(
            layer_core::PortableId::random(),
            32,
            32,
            layer_core::DocumentNames { paint: "Layer".into(), paper: "Paper".into() },
        );
        let occ_id = layer_core::PortableId::random();
        let report = ImportReportRecord {
            composition: doc.artwork.root,
            source_name: "Comic.clip".into(),
            items: vec![
                ImportReportItem {
                    kind: ImportReportKind::ToneEffect,
                    occurrence_id: Some(occ_id),
                    layer_name: Some("Screentone".into()),
                    hidden: false,
                    fonts: Vec::new(),
                },
                ImportReportItem {
                    kind: ImportReportKind::BorderEffect,
                    occurrence_id: Some(occ_id),
                    layer_name: Some("Lettering".into()),
                    hidden: false,
                    fonts: Vec::new(),
                },
                ImportReportItem {
                    kind: ImportReportKind::VectorWithoutPixels,
                    occurrence_id: None,
                    layer_name: Some("Ink Vector".into()),
                    hidden: false,
                    fonts: Vec::new(),
                },
                ImportReportItem {
                    kind: ImportReportKind::FrameWithoutPixels,
                    occurrence_id: None,
                    layer_name: Some("Panel Border".into()),
                    hidden: false,
                    fonts: Vec::new(),
                },
                ImportReportItem {
                    kind: ImportReportKind::ThreeDWithoutPixels,
                    occurrence_id: None,
                    layer_name: Some("Pose Doll".into()),
                    hidden: false,
                    fonts: Vec::new(),
                },
                ImportReportItem {
                    kind: ImportReportKind::TransformedWithoutPixels,
                    occurrence_id: None,
                    layer_name: Some("Scaled Pattern".into()),
                    hidden: false,
                    fonts: Vec::new(),
                },
                ImportReportItem {
                    kind: ImportReportKind::UnsupportedAdjustment { key: "blnc".into() },
                    occurrence_id: None,
                    layer_name: Some("Balance".into()),
                    hidden: false,
                    fonts: Vec::new(),
                },
                ImportReportItem {
                    kind: ImportReportKind::UnsupportedFillWithoutPixels { key: "GdFl".into() },
                    occurrence_id: None,
                    layer_name: Some("Empty Grad".into()),
                    hidden: false,
                    fonts: Vec::new(),
                },
                ImportReportItem {
                    kind: ImportReportKind::UnsupportedFillWithoutPixels { key: "PtFl".into() },
                    occurrence_id: None,
                    layer_name: Some("Empty Pattern".into()),
                    hidden: false,
                    fonts: Vec::new(),
                },
                ImportReportItem {
                    kind: ImportReportKind::UnsupportedFillWithoutPixels { key: "SoCo".into() },
                    occurrence_id: None,
                    layer_name: Some("Empty Solid".into()),
                    hidden: false,
                    fonts: Vec::new(),
                },
            ],
            extras: ImportDocumentExtras::default(),
            has_saved_composite: false,
        };
        let state = ImportReportState::default();
        let view = build_import_report_view(&doc, &report, &state, false, &en);
        assert_eq!(view.sections.len(), 1);
        assert_eq!(view.sections[0].group, ImportReportGroup::NotImported);
        let titles: Vec<&str> = view.sections[0].rows.iter().map(|r| r.title.as_str()).collect();
        assert!(titles.contains(&"Tone effect"));
        assert!(titles.contains(&"Border effect"));
        assert!(titles.contains(&"Vector layer without stored pixels"));
        assert!(titles.contains(&"Frame layer without stored pixels"));
        assert!(titles.contains(&"3D layer without stored pixels"));
        assert!(titles.contains(&"Transformed layer without stored pixels"));
        assert!(titles.contains(&"Unsupported adjustment"));
        assert!(titles.contains(&"Unsupported fill layer"));
        for row in &view.sections[0].rows {
            assert!(!row.title.contains("Photoshop"), "row leaked Photoshop copy: {}", row.title);
            for layer in &row.layers {
                for forbidden in ["cTon", "cVec", "cFrm", "c3d", "cFlt", "blnc", "GdFl", "PtFl", "SoCo"] {
                    assert!(!layer.detail.contains(forbidden), "detail leaked tag {forbidden}: {}", layer.detail);
                }
            }
        }
        let comparing = ImportReportState { comparing: true, ..ImportReportState::default() };
        for language in UiLanguage::ALL {
            let l = Localizer::shared(language);
            let labels = [build_import_report_view(&doc, &report, &comparing, true, &l).saved_image_label,
                build_import_compare_bar(&comparing, &l).expect("Compare shows its bar").label];
            assert!(labels.iter().all(|label| !label.contains("PSD")), "{language:?} calls the Clip file's saved image a PSD: {labels:?}");
        }
        let fr = Localizer::shared(UiLanguage::French);
        let fr_view = build_import_report_view(&doc, &report, &state, false, &fr);
        let fr_detail = |layer_name: &str| {
            fr_view.sections[0]
                .rows
                .iter()
                .flat_map(|r| r.layers.iter())
                .find(|l| l.name == layer_name)
                .map(|l| l.detail.clone())
                .unwrap_or_default()
        };
        assert_eq!(fr_detail("Balance"), fr.text(MessageId::RESOURCES_FILTER_COLOR_BALANCE).as_ref());
        assert_ne!(fr_detail("Balance"), "Color Balance");
        assert_eq!(fr_detail("Empty Grad"), fr.text(MessageId::COMMAND_GRADIENT).as_ref());
        assert_ne!(fr_detail("Empty Grad"), "Gradient");
        assert_eq!(fr_detail("Empty Solid"), fr.text(MessageId::RESOURCES_FILTER_SOLID_COLOR).as_ref());
        assert_ne!(fr_detail("Empty Solid"), "Solid Color");
        assert_eq!(fr_detail("Empty Pattern"), fr.text(MessageId::DOCUMENTS_IMPORT_REPORT_FILL_PATTERN).as_ref());
        assert_ne!(fr_detail("Empty Pattern"), "Pattern");
        assert_ne!(fr_detail("Empty Pattern"), "PtFl");

        let note = ImportNoteRecord {
            occurrence: doc.scene().order()[0],
            items: vec![ImportReportKind::ToneEffect],
        };
        let note_view = format_layer_import_note(1, &note, &en).unwrap();
        assert_eq!(note_view.summary, "Tone effect wasn’t converted.");
    }

    #[test]
    fn camera_raw_and_tiff_unverified_codes_localize_and_reject_untrimmed_input() {
        let en = Localizer::shared(UiLanguage::English);
        let ja = Localizer::shared(UiLanguage::Japanese);
        for (code, id, english) in [
            (
                layer_color::photo::CAMERA_RAW_UNSUPPORTED,
                MessageId::DOCUMENTS_IMPORT_ERROR_CAMERA_RAW,
                "Capy Canvas can't open camera RAW photos. Export a JPEG, PNG or TIFF from your photo app first.",
            ),
            (
                layer_color::photo::TIFF_STRUCTURE_UNVERIFIED,
                MessageId::DOCUMENTS_IMPORT_ERROR_TIFF_UNVERIFIED,
                "Capy Canvas can't open this TIFF. Export it again as a PNG or a single-page TIFF.",
            ),
        ] {
            assert_eq!(refusal_message(code), Some(id));
            assert_eq!(refusal_message(&format!("{code}\n")), None);
            assert_eq!(localize_psd_error(code.into(), &en), english);
            assert_eq!(localize_psd_error(code.into(), &ja), ja.text(id).as_ref());
        }
    }

    #[test]
    fn photo_omission_report_uses_neutral_copy_and_omits_saved_image_and_layer_count() {
        let en = Localizer::shared(UiLanguage::English);
        let ja = Localizer::shared(UiLanguage::Japanese);
        let mut doc = crate::new_drawing(16, 16, &en).unwrap();
        let report = ImportReportRecord {
            composition: doc.artwork.root,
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
        let state = ImportReportState::default();
        let view = build_import_report_view(&doc, &report, &state, false, &en);
        assert_eq!(view.title.as_ref(), "Import Report");
        assert_eq!(view.subtitle, "dance.gif");
        assert!(!view.saved_image_applicable);
        assert!(!view.has_saved_image_actions);
        assert!(!view.file_had_saved_image);
        assert!(!view.can_clear_notes);
        assert_eq!(view.sections.len(), 1);
        assert_eq!(view.sections[0].heading.as_ref(), "Not imported");
        assert_eq!(view.sections[0].subtitle.as_ref(), "");
        assert_eq!(view.sections[0].rows.len(), 1);
        assert_eq!(view.sections[0].rows[0].title, "Animation timing");
        assert_eq!(view.sections[0].rows[0].count_label, "");
        assert!(view.sections[0].rows[0].layers.is_empty());

        let top = doc.scene().order()[0];
        let edit = doc.delete_layers_edit(&[top]).unwrap();
        doc.apply(edit).unwrap();
        let after_edit = build_import_report_view(&doc, &report, &state, false, &en);
        assert_eq!(after_edit.subtitle, "dance.gif");

        for (kind, en_text) in [
            (ImportReportKind::AnimationTimingNotKept, "Animation timing"),
            (ImportReportKind::OnlyFirstFrameImported, "Frames after the first"),
            (ImportReportKind::OnlyPrimaryImageImported, "Other images in the file"),
        ] {
            let rec = ImportReportRecord {
                items: vec![ImportReportItem { kind, occurrence_id: None, layer_name: None, hidden: false, fonts: Vec::new() }],
                ..report.clone()
            };
            assert_eq!(format_import_report_short_summary(&rec, &en), en_text);
            assert_ne!(format_import_report_short_summary(&rec, &ja), en_text);
        }

        let summary_state = crate::GalleryImportSummaryState::new(crate::GalleryImportBatchResult {
            files: vec![
                crate::GalleryImportFileOutcome::ImportedWithChanges {
                    target: crate::GalleryRef {
                        folder: crate::FolderId::primary(),
                        entry: crate::GalleryEntryId::new("dance.capy").unwrap(),
                    },
                    name: "dance".into(),
                    summary: format_import_report_short_summary(&report, &en),
                    has_notes: false,
                },
                crate::GalleryImportFileOutcome::ImportedClean {
                    target: crate::GalleryRef {
                        folder: crate::FolderId::primary(),
                        entry: crate::GalleryEntryId::new("still.capy").unwrap(),
                    },
                    name: "still".into(),
                },
                crate::GalleryImportFileOutcome::Failed {
                    file_name: "bad.gif".into(),
                    reason: "Failed".into(),
                },
            ],
            cancelled: false,
        });
        let summary_view = summary_state.view(&en);
        let headings: Vec<&str> = summary_view.groups.iter().map(|g| g.heading.as_ref()).collect();
        assert_eq!(headings, vec!["Imported with changes", "Imported", "Couldn’t import"]);
    }

    #[test]
    fn layered_tiff_import_report_has_saved_image_without_in_memory_actions() {
        let tiff = layer_psd::tiff_layered::test_support::test_layered_tiff_sample();
        let session = open_psd_session(&tiff, "Scene.tiff");
        let report = session.import_report_view().expect("layered TIFF report opens");
        assert!(report.file_had_saved_image);
        assert!(!report.has_saved_image_actions);
        assert!(report.saved_image_applicable);
        assert!(!report.sections.is_empty());

        let en = Localizer::shared(UiLanguage::English);
        let ja = Localizer::shared(UiLanguage::Japanese);
        let doc = crate::new_drawing(16, 16, &en).unwrap();
        let skipped = ImportReportRecord {
            composition: doc.artwork.root,
            source_name: "selections.tif".into(),
            items: vec![ImportReportItem {
                kind: ImportReportKind::DamagedChannelsSkipped {
                    count: 1,
                    channels: vec!["Alpha 1".into()],
                },
                occurrence_id: None,
                layer_name: None,
                hidden: false,
                fonts: Vec::new(),
            }],
            extras: ImportDocumentExtras {
                spot_channels: 2,
                ..ImportDocumentExtras::default()
            },
            has_saved_composite: true,
        };
        let view = build_import_report_view(&doc, &skipped, &ImportReportState::default(), false, &en);
        assert!(view.file_had_saved_image);
        assert!(!view.has_saved_image_actions);
        assert_eq!(view.sections[0].rows[0].title, "Channels skipped");
        assert_eq!(view.sections[0].rows[0].count_label, "Alpha 1");
        assert!(view.sections[0].extras_line.as_deref().is_some_and(|s| s.contains("2 spot channels")));
        assert_ne!(format_import_report_short_summary(&skipped, &ja), "Channels skipped");
    }

    #[test]
    fn assumed_cmyk_profile_and_close_match_invert_render_localized_report_rows() {
        let en = Localizer::shared(UiLanguage::English);
        let doc = crate::new_drawing(16, 16, &en).unwrap();
        let record = ImportReportRecord {
            composition: doc.artwork.root,
            source_name: "print.psd".into(),
            items: vec![
                ImportReportItem {
                    kind: ImportReportKind::AssumedColorConverted {
                        from: layer_color::DEFAULT_CMYK_PROFILE_NAME.into(),
                        to: "ProPhoto RGB".into(),
                    },
                    occurrence_id: None,
                    layer_name: None,
                    hidden: false,
                    fonts: Vec::new(),
                },
                ImportReportItem {
                    kind: ImportReportKind::CloseMatchInvert,
                    occurrence_id: None,
                    layer_name: Some("Invert 1".into()),
                    hidden: false,
                    fonts: Vec::new(),
                },
            ],
            extras: ImportDocumentExtras::default(),
            has_saved_composite: false,
        };
        let view = build_import_report_view(&doc, &record, &ImportReportState::default(), false, &en);
        assert_eq!(view.sections.len(), 1);
        assert_eq!(view.sections[0].group, ImportReportGroup::Converted);
        let titles: Vec<&str> = view.sections[0].rows.iter().map(|r| r.title.as_str()).collect();
        assert!(titles.contains(&"Profile assumed (US Web Coated CMYK) and converted to ProPhoto RGB; colors may shift"), "{titles:?}");
        assert!(titles.contains(&"Invert adjustment (close match)"), "{titles:?}");
        for language in UiLanguage::ALL {
            let loc = Localizer::shared(language);
            let localized = build_import_report_view(&doc, &record, &ImportReportState::default(), false, &loc);
            assert_eq!(localized.sections[0].rows.len(), 2);
            for row in &localized.sections[0].rows {
                assert!(!row.title.is_empty());
                assert!(!row.title.contains("uCMY"));
            }
        }
    }

    #[test]
    fn stand_in_font_rows_group_by_name_pair_across_locales() {
        let en = Localizer::shared(UiLanguage::English);
        let doc = crate::new_drawing(16, 16, &en).unwrap();
        let record = ImportReportRecord {
            composition: doc.artwork.root,
            source_name: "Pond Fair.svg".into(),
            items: vec![
                ImportReportItem {
                    kind: ImportReportKind::StandInFont {
                        wanted: "Brandon".into(),
                        used: "Oswald".into(),
                    },
                    occurrence_id: None,
                    layer_name: Some("Headline".into()),
                    hidden: false,
                    fonts: Vec::new(),
                },
                ImportReportItem {
                    kind: ImportReportKind::StandInFont {
                        wanted: "Brandon".into(),
                        used: "Oswald".into(),
                    },
                    occurrence_id: None,
                    layer_name: Some("Banner".into()),
                    hidden: false,
                    fonts: Vec::new(),
                },
                ImportReportItem {
                    kind: ImportReportKind::StandInFont {
                        wanted: "Helvetica".into(),
                        used: "Arimo".into(),
                    },
                    occurrence_id: None,
                    layer_name: Some("Caption".into()),
                    hidden: false,
                    fonts: Vec::new(),
                },
            ],
            extras: ImportDocumentExtras::default(),
            has_saved_composite: false,
        };
        let view = build_import_report_view(&doc, &record, &ImportReportState::default(), false, &en);
        assert_eq!(view.sections.len(), 1);
        assert_eq!(view.sections[0].group, ImportReportGroup::Converted);
        assert_eq!(view.sections[0].rows.len(), 2);
        assert_eq!(view.sections[0].rows[0].title, "Stand-in font: Brandon, using Oswald");
        assert_eq!(
            view.sections[0].rows[0].layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(),
            vec!["Headline", "Banner"]
        );
        assert_eq!(view.sections[0].rows[1].title, "Stand-in font: Helvetica, using Arimo");
        assert_eq!(
            view.sections[0].rows[1].layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(),
            vec!["Caption"]
        );
        for language in UiLanguage::ALL {
            let loc = Localizer::shared(language);
            let localized = build_import_report_view(&doc, &record, &ImportReportState::default(), false, &loc);
            assert_eq!(localized.sections[0].rows.len(), 2);
            assert!(localized.sections[0].rows[0].title.contains("Brandon"));
            assert!(localized.sections[0].rows[0].title.contains("Oswald"));
        }
    }

    #[test]
    fn svg_import_report_keys_use_plain_localized_words_without_photoshop() {
        let en = Localizer::shared(UiLanguage::English);
        let doc = crate::new_drawing(16, 16, &en).unwrap();
        let layer_handle = doc.scene().order()[0];
        let svg_keys = [
            ("SVG filter", "Effect"),
            ("SVG mask", "Mask"),
            ("SVG pattern", "Pattern fill"),
            ("SVG mesh gradient", "Mesh gradient"),
            ("SVG picture", "Picture"),
            ("SVG foreignObject", "Embedded web content"),
            ("External SVG link", "Picture from another file"),
        ];
        let items: Vec<ImportReportItem> = svg_keys
            .iter()
            .enumerate()
            .map(|(idx, (key, _))| ImportReportItem {
                kind: ImportReportKind::UnrecognizedLayerData { key: (*key).into() },
                occurrence_id: None,
                layer_name: (idx < 6).then(|| format!("Layer {idx}")),
                hidden: false,
                fonts: Vec::new(),
            })
            .collect();
        let report = ImportReportRecord {
            composition: doc.artwork.root,
            source_name: "Poster.svg".into(),
            items,
            extras: ImportDocumentExtras::default(),
            has_saved_composite: false,
        };
        let state = ImportReportState::default();
        let en_view = build_import_report_view(&doc, &report, &state, false, &en);
        assert!(!en_view.saved_image_applicable);
        let en_titles: Vec<&str> = en_view.sections[0].rows.iter().map(|r| r.title.as_str()).collect();
        for (_, expected) in svg_keys {
            assert!(en_titles.contains(&expected), "missing {expected:?}: {en_titles:?}");
        }
        for language in UiLanguage::ALL {
            let loc = Localizer::shared(language);
            let view = build_import_report_view(&doc, &report, &state, false, &loc);
            assert!(!view.saved_image_applicable);
            assert_eq!(view.sections[0].rows.len(), svg_keys.len());
            for row in &view.sections[0].rows {
                assert!(!row.title.is_empty());
                for bad in ["SVG", "Photoshop", "foreignObject"] {
                    assert!(!row.title.contains(bad), "{language:?}: {}", row.title);
                    assert!(row.layers.iter().all(|l| !l.detail.contains(bad)), "{language:?}: {:?}", row.layers);
                }
            }
            for (key, _) in svg_keys {
                let note = ImportNoteRecord {
                    occurrence: layer_handle,
                    items: vec![ImportReportKind::UnrecognizedLayerData { key: key.into() }],
                };
                let summary = format_layer_import_note(1, &note, &loc).unwrap().summary;
                for bad in ["SVG", "Photoshop", "foreignObject"] {
                    assert!(!summary.contains(bad), "{language:?} {key}: {summary}");
                }
            }
        }

        let cancel = AtomicBool::new(false);
        let unnamed_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="80">
            <defs><filter id="b"><feGaussianBlur stdDeviation="2"/></filter></defs>
            <rect x="4" y="4" width="20" height="20" fill="#2244aa"/>
            <rect x="30" y="30" width="20" height="20" fill="#aa2244" filter="url(#b)"/>
            <rect id="HeroGlow" x="52" y="30" width="20" height="20" fill="#22aa44" filter="url(#b)"/>
        </svg>"##;
        let unnamed = layer_svg::import_svg_bytes(
            unnamed_svg,
            "layers.svg",
            &layer_svg::SvgImportLimits::default(),
            &cancel,
        )
        .unwrap();
        let names: Vec<String> = unnamed
            .document
            .scene()
            .order()
            .iter()
            .filter_map(|&h| unnamed.document.scene().occurrence(h).map(|occ| occ.name.to_string()))
            .collect();
        assert!(names.contains(&"Shapes".to_owned()) && names.contains(&"Picture".to_owned()) && names.contains(&"HeroGlow".to_owned()), "{names:?}");
        assert!(names.iter().all(|n| n != "Rasterized SVG" && n != "Vectors"), "{names:?}");
    }
}
