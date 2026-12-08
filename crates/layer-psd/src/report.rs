use layer_core::{
    BlendSpace, Document, LayerBlend,
    authored::PortableId,
    color::{DocumentColor, source::SourceImage},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportGroup {
    NotImported,
    Converted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StyleKind {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubstitutedBlend {
    Dissolve,
    DarkerColor,
    LighterColor,
    Unknown,
}

impl SubstitutedBlend {
    pub fn fallback(self) -> LayerBlend {
        match self {
            Self::Dissolve => LayerBlend::Normal,
            Self::DarkerColor => LayerBlend::Darken,
            Self::LighterColor => LayerBlend::Lighten,
            Self::Unknown => LayerBlend::Normal,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReportKind {
    LayerStyle { style: StyleKind },
    BlendIf,
    Knockout,
    TransparencyShapesLayerOff,
    FillOpacitySpecialBlend { blend: String },
    BlendModeSubstituted { original: SubstitutedBlend },
    TextWithoutPixels,
    SmartObjectWithoutPixels,
    UnsupportedAdjustment { key: String },
    UnsupportedFillWithoutPixels { key: String },
    UnrecognizedLayerData { key: String },
    UnrecognizedLayerDataKeptPixels { key: String },
    DamagedLayerSkipped,
    DamagedMaskSkipped,
    DamagedChannelsSkipped {
        count: u32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        channels: Vec<String>,
    },
    SmartFilterMaskNotApplied,
    ClippingDropped,
    ChannelRestrictions,
    TextAsPixels,
    SmartObjectAsPixels,
    ShapeAsPixels,
    VectorMaskAsPixels,
    MaskFeatherOrDensityApplied,
    ThreeDAsPixels,
    VideoAsPixels,
    FrameAsPixels,
    SolidFillAsPixels,
    PatternFillAsPixels,
    GradientFillAsPixels,
    ClippedAdjustmentGrouped,
    FillBaseGrouped,
    PassThroughIsolated,
    DeepGroupFlattened,
    FillOpacityCombined,
    ArtboardAsGroup,
    ColorConverted { from: String, to: String },
    HdrLutProfileApproximated { profile: String },
    FlattenedColorMode { mode: String },
    CloseMatchCurves,
    CloseMatchHueSaturation,
    CloseMatchBrightnessContrast,
    CloseMatchLegacyBrightnessContrast,
    CloseMatchPosterize,
    CloseMatchThreshold,
    CloseMatchColorLookup,
    AdjustmentRangeClamped { adjustment: String },
    DamagedLayersSalvaged,
}

impl ReportKind {
    pub fn group(&self) -> ReportGroup {
        match self {
            Self::LayerStyle { .. }
            | Self::BlendIf
            | Self::Knockout
            | Self::TransparencyShapesLayerOff
            | Self::FillOpacitySpecialBlend { .. }
            | Self::BlendModeSubstituted { .. }
            | Self::TextWithoutPixels
            | Self::SmartObjectWithoutPixels
            | Self::UnsupportedAdjustment { .. }
            | Self::UnsupportedFillWithoutPixels { .. }
            | Self::UnrecognizedLayerData { .. }
            | Self::DamagedLayerSkipped
            | Self::DamagedMaskSkipped
            | Self::DamagedChannelsSkipped { .. }
            | Self::SmartFilterMaskNotApplied
            | Self::ClippingDropped
            | Self::ChannelRestrictions => ReportGroup::NotImported,
            Self::TextAsPixels
            | Self::SmartObjectAsPixels
            | Self::ShapeAsPixels
            | Self::VectorMaskAsPixels
            | Self::MaskFeatherOrDensityApplied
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
            | Self::DeepGroupFlattened
            | Self::FillOpacityCombined
            | Self::ArtboardAsGroup
            | Self::ColorConverted { .. }
            | Self::HdrLutProfileApproximated { .. }
            | Self::FlattenedColorMode { .. }
            | Self::CloseMatchCurves
            | Self::CloseMatchHueSaturation
            | Self::CloseMatchBrightnessContrast
            | Self::CloseMatchLegacyBrightnessContrast
            | Self::CloseMatchPosterize
            | Self::CloseMatchThreshold
            | Self::CloseMatchColorLookup
            | Self::AdjustmentRangeClamped { .. }
            | Self::DamagedLayersSalvaged => ReportGroup::Converted,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportItem {
    pub kind: ReportKind,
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
#[serde(deny_unknown_fields)]
pub struct DocumentExtrasCounts {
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
}

impl DocumentExtrasCounts {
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
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportReport {
    pub source_name: String,
    #[serde(default)]
    pub items: Vec<ReportItem>,
    #[serde(default)]
    pub extras: DocumentExtrasCounts,
    #[serde(default)]
    pub has_saved_composite: bool,
}

impl ImportReport {
    pub fn is_clean(&self) -> bool {
        self.items.is_empty() && self.extras.is_empty()
    }

    pub fn has_not_imported(&self) -> bool {
        self.items.iter().any(|item| item.kind.group() == ReportGroup::NotImported)
    }

    pub fn items_in(&self, group: ReportGroup) -> impl Iterator<Item = &ReportItem> {
        self.items.iter().filter(move |item| item.kind.group() == group)
    }

    pub fn notes_for_occurrence(&self, id: PortableId) -> Vec<ReportKind> {
        let mut notes = Vec::new();
        for item in &self.items {
            if item.occurrence_id == Some(id)
                && item.kind.group() == ReportGroup::NotImported
                && !notes.contains(&item.kind)
            {
                notes.push(item.kind.clone());
            }
        }
        notes
    }

    pub fn marked_occurrence_ids(&self) -> BTreeSet<PortableId> {
        self.items
            .iter()
            .filter(|item| item.kind.group() == ReportGroup::NotImported)
            .filter_map(|item| item.occurrence_id)
            .collect()
    }

    pub fn push_document(&mut self, kind: ReportKind) {
        self.items.push(ReportItem {
            kind,
            occurrence_id: None,
            layer_name: None,
            hidden: false,
            fonts: Vec::new(),
        });
    }

    pub fn push_layer(
        &mut self,
        kind: ReportKind,
        occurrence_id: Option<PortableId>,
        layer_name: String,
        hidden: bool,
    ) {
        self.items.push(ReportItem {
            kind,
            occurrence_id,
            layer_name: Some(layer_name),
            hidden,
            fonts: Vec::new(),
        });
    }

    pub fn push_text_layer(
        &mut self,
        kind: ReportKind,
        occurrence_id: Option<PortableId>,
        layer_name: String,
        hidden: bool,
        fonts: Vec<String>,
    ) {
        self.items.push(ReportItem {
            kind,
            occurrence_id,
            layer_name: Some(layer_name),
            hidden,
            fonts,
        });
    }
}

#[derive(Clone, Debug)]
pub struct SavedComposite {
    pub image: Arc<SourceImage>,
    pub color: DocumentColor,
    pub blend: BlendSpace,
}

#[derive(Clone, Debug)]
pub struct PsdImportOutcome {
    pub document: Document,
    pub report: ImportReport,
    pub saved_composite: Option<SavedComposite>,
}
