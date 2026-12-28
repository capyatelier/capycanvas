//! Delivery choices describe a copy of the master. Hosts own dialogs and jobs.
use layer_core::color::source::{SourceChannels, SourceInterpretation};
use layer_core::color::{
    ColorProfile, DocumentColor, SampleDepth, OutputEncoding, ProfileChannels, RgbSpace, RenderingIntent,
};
use layer_color::photo::{DeliveryMetadata, ExportMetadata, MetadataKeep};
use serde::{Deserialize, Serialize};
use crate::color_feature_error::ColorFeatureError;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExportFormat {
    Exr,
    PngHdr,
    PngHdrMapped,
    JpegHdr,
    JpegHdrMapped,
    AvifHdr,
    AvifHdrMapped,
    Png,
    Psd,
    Svg,
    Tiff,
    Jpeg,
    Webp,
}
impl ExportFormat {
    pub fn localized_name(self, localizer: &crate::Localizer) -> std::sync::Arc<str> {
        use crate::MessageId as M;
        localizer.text(match self { Self::Exr => M::COLOR_FEATURES_EXPORT_FORMAT_EXR,
            Self::Png => M::COLOR_FEATURES_EXPORT_FORMAT_PNG,
            Self::Psd => M::COLOR_FEATURES_EXPORT_FORMAT_PSD,
            Self::Svg => M::COLOR_FEATURES_EXPORT_FORMAT_SVG,
            Self::Tiff => M::COLOR_FEATURES_EXPORT_FORMAT_TIFF,
            Self::Jpeg => M::COLOR_FEATURES_EXPORT_FORMAT_JPEG, Self::Webp => M::COLOR_FEATURES_EXPORT_FORMAT_WEBP,
            Self::PngHdr => M::COLOR_FEATURES_EXPORT_FORMAT_PQ, Self::PngHdrMapped => M::COLOR_FEATURES_EXPORT_FORMAT_PQ_CLIPPED,
            Self::JpegHdr => M::COLOR_FEATURES_EXPORT_FORMAT_JPEG_HDR,
            Self::JpegHdrMapped => M::COLOR_FEATURES_EXPORT_FORMAT_JPEG_HDR_CLIPPED,
            Self::AvifHdr => M::COLOR_FEATURES_EXPORT_FORMAT_AVIF_HDR,
            Self::AvifHdrMapped => M::COLOR_FEATURES_EXPORT_FORMAT_AVIF_HDR_CLIPPED })
    }
    pub fn is_hdr(self) -> bool { matches!(self, Self::Exr | Self::PngHdr | Self::PngHdrMapped | Self::JpegHdr | Self::JpegHdrMapped | Self::AvifHdr | Self::AvifHdrMapped) }
    pub fn maps_hdr_range(self) -> bool { matches!(self, Self::PngHdrMapped | Self::JpegHdrMapped | Self::AvifHdrMapped) }
    pub fn with_hdr_range_mapping(self, mapped: bool) -> Self {
        match self {
            Self::PngHdr | Self::PngHdrMapped => if mapped {Self::PngHdrMapped} else {Self::PngHdr},
            Self::JpegHdr | Self::JpegHdrMapped => if mapped {Self::JpegHdrMapped} else {Self::JpegHdr},
            Self::AvifHdr | Self::AvifHdrMapped => if mapped {Self::AvifHdrMapped} else {Self::AvifHdr},
            _=>self,
        }
    }
    pub fn gainmap(self) -> Option<layer_color::photo::GainMapFormat> { match self {
        Self::JpegHdr | Self::JpegHdrMapped => Some(layer_color::photo::GainMapFormat::Jpeg),
        Self::AvifHdr | Self::AvifHdrMapped => Some(layer_color::photo::GainMapFormat::Avif), _ => None,
    }}
    pub fn extension(self) -> &'static str { self.extensions()[0] }
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Exr => &["exr"],
            Self::Png | Self::PngHdr | Self::PngHdrMapped => &["png"],
            Self::Psd => &["psd", "psb"],
            Self::Svg => &["svg"],
            Self::Tiff => &["tif", "tiff"],
            Self::Jpeg | Self::JpegHdr | Self::JpegHdrMapped => &["jpg", "jpeg"],
            Self::AvifHdr | Self::AvifHdrMapped => &["avif"],
            Self::Webp => &["webp"],
        }
    }
    pub fn accepts_extension(self, extension: &str) -> bool {
        self.extensions().iter().any(|accepted| accepted.eq_ignore_ascii_case(extension))
    }
    pub fn psd_extensions(use_psb: bool) -> &'static [&'static str] {
        if use_psb { &["psb"] } else { &["psd"] }
    }
    pub fn psd_localized_name(use_psb: bool, localizer: &crate::Localizer) -> std::sync::Arc<str> {
        use crate::MessageId as M;
        localizer.text(if use_psb {
            M::COLOR_FEATURES_EXPORT_FORMAT_PSB
        } else {
            M::COLOR_FEATURES_EXPORT_FORMAT_PSD
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Exr => "OpenEXR · 32-bit float",
            Self::Png => "PNG image",
            Self::Psd => "Photoshop (PSD)",
            Self::Svg => "SVG vector",
            Self::PngHdr => "HDR PNG · BT.2020 PQ",
            Self::PngHdrMapped => "HDR PNG · clipped to PQ range",
            Self::Tiff => "TIFF image",
            Self::Jpeg => "JPEG image",
            Self::JpegHdr | Self::JpegHdrMapped => "HDR JPEG",
            Self::AvifHdr | Self::AvifHdrMapped => "HDR AVIF with transparency",
            Self::Webp => "WebP · lossless",
        }
    }
    /// SDR formats that can carry a delivery profile with these channels.
    fn sdr_choices(channels: ProfileChannels) -> Vec<Self> {
        match channels {
            ProfileChannels::Rgb => vec![Self::Png, Self::Psd, Self::Svg, Self::Tiff, Self::Jpeg, Self::Webp],
            ProfileChannels::Gray => vec![Self::Png, Self::Tiff, Self::Jpeg],
            ProfileChannels::Cmyk => vec![Self::Tiff, Self::Jpeg],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExportBackground {
    Preserve,
    White,
    Black,
}
impl ExportBackground {
    /// Neutral endpoints are identical in each supported linear RGB space.
    pub fn matte(self) -> Option<[f32; 3]> {
        match self {
            Self::Preserve => None,
            Self::White => Some([1.; 3]),
            Self::Black => Some([0.; 3]),
        }
    }
}

/// Display names are descriptive only; embedded bytes define the output color.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportProfile<P = ColorProfile> {
    pub profile: P,
    pub channels: ProfileChannels,
    pub name: String,
}
impl<P> ExportProfile<P> {
    pub fn with_profile<Q>(self, profile: Q) -> ExportProfile<Q> {
        ExportProfile { profile, channels: self.channels, name: self.name }
    }
}
impl ExportProfile {
    pub fn display_name(&self, localizer: &crate::Localizer) -> String {
        ExportProfileCaption::for_name(self.name.clone()).message(localizer)
    }
    pub fn builtin(space: RgbSpace) -> Self {
        Self {
            profile: ColorProfile::Builtin(space),
            channels: ProfileChannels::Rgb,
            name: space.name().into(),
        }
    }
    pub fn default_cmyk() -> Self {
        Self {
            profile: layer_color::default_cmyk_profile(),
            channels: ProfileChannels::Cmyk,
            name: layer_color::DEFAULT_CMYK_PROFILE_NAME.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ExportProfileCaption {
    Literal { name: String },
    Profile { name: String },
    Original { name: String },
    Embedded,
}
impl ExportProfileCaption {
    pub fn for_name(name: String) -> Self {
        if name.is_empty() { Self::Embedded } else { Self::Literal { name } }
    }
    pub fn message(&self, localizer: &crate::Localizer) -> String {
        match self {
            Self::Literal { name } => name.clone(),
            Self::Profile { name } => Self::for_name(name.clone()).message(localizer),
            Self::Original { name } => crate::color_feature_copy::named(localizer, crate::MessageId::COLOR_FEATURES_EXPORT_ORIGINAL_PROFILE, name),
            Self::Embedded => localizer.text(crate::MessageId::COLOR_FEATURES_PROFILE_EMBEDDED).to_string(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExportSize {
    Original,
    /// Preserve proportions inside a pixel box; never crop or stretch the copy.
    Fit {
        bounds: [u32; 2],
        enlarge: bool,
    },
}
impl ExportSize {
    pub fn extent(&self, source: [u32; 2]) -> Result<[u32; 2], ColorFeatureError> {
        let validate = |size: [u32; 2]| {
            if size.into_iter().all(|v| (1..=layer_core::MAX_EXTENT).contains(&v)) {
                Ok(())
            } else {
                Err(ColorFeatureError::ExportDimensions)
            }
        };
        validate(source)?;
        let Self::Fit { bounds, enlarge } = self else {
            return Ok(source);
        };
        validate(*bounds)?;
        let axis = usize::from(
            u64::from(bounds[0]) * u64::from(source[1])
                > u64::from(bounds[1]) * u64::from(source[0]),
        );
        let numerator = if *enlarge {
            bounds[axis]
        } else {
            bounds[axis].min(source[axis])
        };
        let denominator = source[axis];
        Ok(source.map(|value| {
            ((u64::from(value) * u64::from(numerator) + u64::from(denominator) / 2)
                / u64::from(denominator))
            .max(1) as u32
        }))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExportResolution {
    Master,
    Ppi(u32),
    Omit,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportRecipe<P = ExportProfile> {
    pub format: ExportFormat,
    pub profile: P,
    pub depth: SampleDepth,
    pub background: ExportBackground,
    pub jpeg_quality: u8,
    pub encoding: OutputEncoding,
    pub size: ExportSize,
    pub resolution: ExportResolution,
    #[serde(default)]
    pub metadata: ExportMetadata,
    #[serde(default, skip_serializing_if = "crate::SvgTextMode::is_default", deserialize_with = "crate::lenient::or_default")]
    pub svg_text: crate::SvgTextMode,
}
impl<P> ExportRecipe<P> {
    /// Storage can intern large ICC profiles without duplicating delivery policy.
    pub fn with_profile<Q>(self, profile: Q) -> ExportRecipe<Q> {
        ExportRecipe {
            profile,
            format: self.format,
            depth: self.depth,
            background: self.background,
            jpeg_quality: self.jpeg_quality,
            encoding: self.encoding,
            size: self.size,
            resolution: self.resolution,
            metadata: self.metadata,
            svg_text: self.svg_text,
        }
    }
}
impl ExportRecipe {
    /// Validate the delivery transform from a document color on a file worker.
    pub fn validate_for_color(&self, color: DocumentColor) -> Result<(), ColorFeatureError> {
        self.validate()?;
        if self.format.is_hdr() && !color.depth.is_float() { return Err(ColorFeatureError::HdrDocument); }
        if layer_color::profile_channels(&self.profile.profile)? != self.profile.channels {
            return Err(ColorFeatureError::ProfileChannels);
        }
        layer_color::WorkingEncoder::new(color.space, &self.interpretation(), self.encoding)?;
        Ok(())
    }
    /// Validate the complete delivery transform and size on a file worker.
    pub fn validate_for_document(&self, document: &layer_core::Document) -> Result<(), ColorFeatureError> {
        self.validate_for_composition(document.composition())
    }
    pub fn validate_for_composition(&self, composition: &layer_core::authored::Composition) -> Result<(), ColorFeatureError> {
        self.validate_for_color(composition.color)?;
        self.output_extent(composition.size)?;
        self.output_resolution(composition.resolution)?;
        Ok(())
    }
    /// Delivery pixel dimensions, refused when the format's encoder cannot
    /// write them.
    pub fn output_extent(&self, source: [u32; 2]) -> Result<[u32; 2], ColorFeatureError> {
        let extent = self.size.extent(source)?;
        let (maximum, refusal) = match self.format {
            ExportFormat::Webp => (layer_color::photo::WEBP_MAX_DIMENSION, ColorFeatureError::WebpLimit),
            ExportFormat::Jpeg | ExportFormat::JpegHdr | ExportFormat::JpegHdrMapped => (layer_color::photo::JPEG_MAX_DIMENSION, ColorFeatureError::JpegLimit),
            ExportFormat::AvifHdr | ExportFormat::AvifHdrMapped => (layer_color::photo::AVIF_MAX_DIMENSION, ColorFeatureError::AvifLimit),
            _ => return Ok(extent),
        };
        if extent.iter().any(|v| *v > maximum) {
            return Err(refusal);
        }
        Ok(extent)
    }
    pub fn web_share() -> Self {
        Self {
            format: ExportFormat::Png,
            profile: ExportProfile::builtin(RgbSpace::Srgb),
            depth: SampleDepth::U8,
            background: ExportBackground::Preserve,
            jpeg_quality: 90,
            encoding: Default::default(),
            size: ExportSize::Original,
            resolution: ExportResolution::Master,
            metadata: ExportMetadata::default(),
            svg_text: crate::SvgTextMode::KeepText,
        }
    }
    pub fn wide_color() -> Self {
        Self {
            profile: ExportProfile::builtin(RgbSpace::DisplayP3),
            ..Self::web_share()
        }
    }
    pub fn further_editing(document: DocumentColor) -> Self {
        Self {
            format: if document.depth.is_float() { ExportFormat::Exr } else { ExportFormat::Tiff },
            profile: ExportProfile::builtin(document.space),
            depth: if document.depth.is_float() { SampleDepth::F32 } else { SampleDepth::U16 },
            background: ExportBackground::Preserve,
            jpeg_quality: 90,
            encoding: Default::default(),
            size: ExportSize::Original,
            resolution: ExportResolution::Master,
            metadata: ExportMetadata::default(),
            svg_text: crate::SvgTextMode::KeepText,
        }
    }
    pub fn for_color(self, color: DocumentColor) -> Self {
        if color.depth.is_float() || !self.format.is_hdr() {
            return self;
        }
        let (base, format) = match self.format {
            ExportFormat::Exr => (Self::further_editing(color), ExportFormat::Tiff),
            f if f.gainmap() == Some(layer_color::photo::GainMapFormat::Jpeg) => (Self::web_share(), ExportFormat::Jpeg),
            _ => (Self::web_share(), ExportFormat::Png),
        };
        Self {
            background: self.background,
            jpeg_quality: self.jpeg_quality,
            size: self.size,
            resolution: self.resolution,
            metadata: self.metadata,
            ..base
        }
        .normalized(ExportDraftAction::Format(format))
    }
    pub fn interpretation(&self) -> SourceInterpretation {
        SourceInterpretation {
            channels: match (
                self.profile.channels,
                self.background == ExportBackground::Preserve,
            ) {
                (ProfileChannels::Rgb, true) => SourceChannels::Rgba,
                (ProfileChannels::Rgb, false) => SourceChannels::Rgb,
                (ProfileChannels::Gray, true) => SourceChannels::GrayAlpha,
                (ProfileChannels::Gray, false) => SourceChannels::Gray,
                (ProfileChannels::Cmyk, _) => SourceChannels::Cmyk,
            },
            depth: self.depth,
            profile: self.profile.profile.clone(),
            profile_assumed: false,
        }
    }
    pub fn validate(&self) -> Result<(), ColorFeatureError> {
        if let ExportResolution::Ppi(value) = self.resolution
            && !(1..=65535).contains(&value)
        {
            return Err(ColorFeatureError::ExportResolution);
        }
        self.size.extent([1, 1])?;
        self.encoding.validate(self.depth).map_err(|_| ColorFeatureError::DitherDepth)?;
        if !(1..=100).contains(&self.jpeg_quality) {
            return Err(ColorFeatureError::ExportQuality);
        }
        if self.clone().normalized(ExportDraftAction::Refresh) != *self {
            return Err(ColorFeatureError::ExportCombination);
        }
        Ok(())
    }
    pub fn filename(&self, suggested: &str) -> String {
        let stem = suggested
            .rsplit_once('.')
            .map_or(suggested, |(stem, _)| stem);
        format!("{stem}.{}", self.format.extension())
    }
    pub fn psd_filename(&self, suggested: &str, use_psb: bool) -> String {
        let stem = suggested
            .rsplit_once('.')
            .map_or(suggested, |(stem, _)| stem);
        format!("{stem}.{}", if use_psb { "psb" } else { "psd" })
    }
    pub fn output_resolution(
        &self,
        master: Option<layer_core::ImageResolution>,
    ) -> Result<Option<layer_core::ImageResolution>, ColorFeatureError> {
        let value = match self.resolution {
            ExportResolution::Master => return Ok(master.filter(|value| self.density_fits(*value).is_ok())),
            ExportResolution::Ppi(value) => Some(layer_core::ImageResolution::ppi(value)),
            ExportResolution::Omit => None,
        };
        if let Some(value) = value {
            self.density_fits(value)?;
        }
        Ok(value)
    }
    fn density_fits(&self, value: layer_core::ImageResolution) -> Result<(), String> {
        match self.format {
            ExportFormat::Png | ExportFormat::PngHdr | ExportFormat::PngHdrMapped => value.png_density().map(drop),
            ExportFormat::Tiff | ExportFormat::Webp => value.tiff_density().map(drop),
            ExportFormat::Exr | ExportFormat::AvifHdr | ExportFormat::AvifHdrMapped | ExportFormat::Psd => Ok(()),
            ExportFormat::Svg => value.validate(),
            ExportFormat::Jpeg | ExportFormat::JpegHdr | ExportFormat::JpegHdrMapped => value.jfif_density().map(drop),
        }
    }
    /// The resolution and photo metadata this recipe writes for `document`.
    pub fn delivery_metadata(&self, document: &layer_core::Document) -> Result<DeliveryMetadata, ColorFeatureError> {
        self.delivery_metadata_for_artwork(&document.artwork)
    }
    pub fn delivery_metadata_for_artwork(&self, artwork: &layer_core::authored::Artwork) -> Result<DeliveryMetadata, ColorFeatureError> {
        let composition = artwork.compositions.get(artwork.root).expect("captured composition");
        Ok(DeliveryMetadata {
            resolution: self.output_resolution(composition.resolution)?,
            photo: (*artwork.metadata).clone(),
            policy: self.metadata,
        })
    }
}

/// Product-dependent draft transitions, shared by all native/browser forms.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum ExportDraftAction {
    Refresh,
    Size(ExportSize),
    Resolution(ExportResolution),
    Quality(u8),
    ClipHdrRange(bool),
    Format(ExportFormat),
    Profile(ExportProfile),
    Depth(SampleDepth),
    Background(ExportBackground),
    Encoding(OutputEncoding),
    Metadata(ExportMetadata),
    SvgText(crate::SvgTextMode),
}
#[derive(Debug, Serialize)]
pub struct MetadataChoice {
    pub value: MetadataKeep,
    pub label: std::sync::Arc<str>,
}
/// The export dialog's Metadata row.
#[derive(Debug, Serialize)]
pub struct ExportMetadataView {
    pub label: std::sync::Arc<str>,
    pub choices: Vec<MetadataChoice>,
    pub remove_location: std::sync::Arc<str>,
    /// Remove location applies only when everything else is kept.
    pub location: bool,
    /// Whether the format carries photo metadata at all.
    pub available: bool,
    pub note: Option<std::sync::Arc<str>>,
}
impl ExportMetadataView {
    pub fn new_localized(recipe: &ExportRecipe, localizer: &crate::Localizer) -> Self {
        Self::localized_for(recipe.format, recipe.metadata.keep, localizer)
    }
    pub fn localized_for(format: ExportFormat, keep: MetadataKeep, localizer: &crate::Localizer) -> Self {
        use crate::MessageId as M;
        let available = !matches!(format, ExportFormat::Exr | ExportFormat::Svg);
        Self {
            label: localizer.text(M::COLOR_FEATURES_EXPORT_METADATA),
            choices: MetadataKeep::ALL.into_iter().map(|value| MetadataChoice { value,
                label: localizer.text(match value { MetadataKeep::All => M::COLOR_FEATURES_EXPORT_METADATA_ALL,
                    MetadataKeep::CopyrightContact => M::COLOR_FEATURES_EXPORT_METADATA_COPYRIGHT,
                    MetadataKeep::None => M::COLOR_FEATURES_EXPORT_METADATA_NONE }) }).collect(),
            remove_location: localizer.text(M::COLOR_FEATURES_EXPORT_REMOVE_LOCATION),
            location: available && keep == MetadataKeep::All, available,
            note: (format == ExportFormat::Exr).then(|| localizer.text(M::COLOR_FEATURES_EXPORT_METADATA_EXR)),
        }
    }
}
#[derive(Debug, Serialize, Deserialize)]
pub struct ExportChoice<T> { pub value: T, pub label: std::sync::Arc<str> }
#[derive(Serialize, Deserialize)]
pub struct ExportChoices {
    pub formats: Vec<ExportChoice<ExportFormat>>,
    pub depths: Vec<ExportChoice<SampleDepth>>,
    pub backgrounds: Vec<ExportChoice<ExportBackground>>,
    pub dithers: Vec<ExportChoice<layer_core::color::OutputDither>>,
    pub intents: Vec<ExportChoice<RenderingIntent>>,
    pub resolutions: Vec<ExportChoice<ExportResolution>>,
}
impl ExportChoices {
    fn new_localized(formats: &[ExportFormat], depths: &[SampleDepth], backgrounds: &[ExportBackground], dithers: &[layer_core::color::OutputDither], intents: &[RenderingIntent], resolutions: &[ExportResolution], localizer: &crate::Localizer) -> Self {
        use layer_core::color::OutputDither;
        use crate::MessageId as M;
        Self {
            formats: formats.iter().map(|value| ExportChoice {value:*value, label:value.localized_name(localizer)}).collect(),
            depths: depths.iter().map(|value| ExportChoice {value:*value, label:localizer.text(match value {SampleDepth::U8=>crate::MessageId::COLOR_FEATURES_EXPORT_DEPTH_8, SampleDepth::U16=>crate::MessageId::COLOR_FEATURES_EXPORT_DEPTH_16, SampleDepth::F16=>crate::MessageId::COLOR_FEATURES_COLOR_DEPTH_FLOAT16, SampleDepth::F32=>crate::MessageId::COLOR_FEATURES_EXPORT_DEPTH_FLOAT32})}).collect(),
            backgrounds: backgrounds.iter().map(|value| ExportChoice {value:*value, label:localizer.text(match value {ExportBackground::Preserve=>crate::MessageId::COLOR_FEATURES_EXPORT_KEEP_TRANSPARENCY, ExportBackground::White=>crate::MessageId::COLOR_FEATURES_EXPORT_WHITE_BACKGROUND, ExportBackground::Black=>crate::MessageId::COLOR_FEATURES_EXPORT_BLACK_BACKGROUND})}).collect(),
            intents: intents.iter().map(|value| ExportChoice {value:*value, label:localizer.text(match value {RenderingIntent::RelativeColorimetric=>M::COLOR_FEATURES_EXPORT_RELATIVE,RenderingIntent::Perceptual=>M::COLOR_FEATURES_EXPORT_PERCEPTUAL,RenderingIntent::Saturation=>M::COLOR_FEATURES_EXPORT_SATURATION,RenderingIntent::AbsoluteColorimetric=>M::COLOR_FEATURES_EXPORT_ABSOLUTE})}).collect(),
            resolutions: resolutions.iter().map(|value| ExportChoice {value:value.clone(), label:localizer.text(match value {ExportResolution::Master=>M::COLOR_FEATURES_EXPORT_KEEP_RESOLUTION,ExportResolution::Omit=>M::COLOR_FEATURES_EXPORT_OMIT,ExportResolution::Ppi(_)=>M::COLOR_FEATURES_EXPORT_PPI})}).collect(),
            dithers: dithers.iter().map(|value| ExportChoice {value:*value, label:localizer.text(match value {OutputDither::None=>crate::MessageId::COLOR_FEATURES_EXPORT_DITHER_NONE, OutputDither::Stochastic8=>crate::MessageId::COLOR_FEATURES_EXPORT_DITHER_STOCHASTIC})}).collect(),
        }
    }
    pub fn localized(&self, localizer: &crate::Localizer) -> Self {
        Self::new_localized(
            &self.formats.iter().map(|choice| choice.value).collect::<Vec<_>>(),
            &self.depths.iter().map(|choice| choice.value).collect::<Vec<_>>(),
            &self.backgrounds.iter().map(|choice| choice.value).collect::<Vec<_>>(),
            &self.dithers.iter().map(|choice| choice.value).collect::<Vec<_>>(),
            &self.intents.iter().map(|choice| choice.value).collect::<Vec<_>>(),
            &self.resolutions.iter().map(|choice| choice.value.clone()).collect::<Vec<_>>(),
            localizer,
        )
    }
}

#[derive(Serialize)]
pub struct ExportDraft {
    pub choices: ExportChoices,
    pub quality_enabled: bool,
    pub conversion_enabled: bool,
    pub ppi: u32,
    pub hdr: bool,
    pub clip_hdr_range: bool,
    pub format: ExportFormat,
    pub recipe: ExportRecipe,
    pub formats: Vec<ExportFormat>,
    pub depths: Vec<SampleDepth>,
    pub backgrounds: Vec<ExportBackground>,
    pub dithers: Vec<layer_core::color::OutputDither>,
    pub metadata: ExportMetadataView,
}
impl ExportRecipe {
    pub fn draft_localized(self, action: ExportDraftAction, localizer: &crate::Localizer) -> ExportDraft {
        self.draft_impl(action, localizer)
    }
    pub fn draft_for_color_localized(self, color: DocumentColor, action: ExportDraftAction, localizer: &crate::Localizer) -> ExportDraft {
        let mut draft = self.draft_impl(action, localizer);
        if draft.recipe.format == ExportFormat::Exr {
            draft.recipe.profile = ExportProfile::builtin(color.space);
        }
        draft.formats = ExportFormat::sdr_choices(draft.recipe.profile.channels);
        if color.depth.is_float() {
            draft.formats.extend([ExportFormat::PngHdr, ExportFormat::PngHdrMapped, ExportFormat::Exr,
                ExportFormat::JpegHdr, ExportFormat::JpegHdrMapped, ExportFormat::AvifHdr, ExportFormat::AvifHdrMapped]);
        }
        draft.choices.formats = draft.formats.iter().map(|value| ExportChoice { value: *value, label: value.localized_name(localizer) }).collect();
        draft
    }
    pub fn draft_for_color_canonical(self, color: DocumentColor, action: ExportDraftAction) -> ExportDraft { self.draft_for_color_localized(color, action, &crate::Localizer::shared(crate::UiLanguage::English)) }
    pub fn draft_canonical(self, action: ExportDraftAction) -> ExportDraft { self.draft_impl(action, &crate::Localizer::shared(crate::UiLanguage::English)) }
    fn normalized(mut self, action: ExportDraftAction) -> Self {
        use layer_core::color::OutputDither;
        match action {
            ExportDraftAction::Refresh => (),
            ExportDraftAction::Size(value) => self.size = value,
            ExportDraftAction::Resolution(value) => self.resolution = value,
            ExportDraftAction::Quality(value) => self.jpeg_quality = value,
            ExportDraftAction::ClipHdrRange(v) => self.format=self.format.with_hdr_range_mapping(v),
            ExportDraftAction::Format(v) => self.format = v,
            ExportDraftAction::Profile(v) => self.profile = v,
            ExportDraftAction::Depth(v) => self.depth = v,
            ExportDraftAction::Background(v) => self.background = v,
            ExportDraftAction::Encoding(v) => self.encoding = v,
            ExportDraftAction::Metadata(v) => self.metadata = v,
            ExportDraftAction::SvgText(v) => self.svg_text = v,
        }
        if self.format == ExportFormat::Exr {
            if !matches!(self.profile.profile, ColorProfile::Builtin(_)) { self.profile = ExportProfile::builtin(RgbSpace::Srgb); }
            self.depth = SampleDepth::F32;
            self.background = ExportBackground::Preserve;
            self.encoding = Default::default();
        } else if self.format.is_hdr() {
            self.profile = ExportProfile::builtin(RgbSpace::Srgb);
            self.depth = SampleDepth::U16;
            if self.format.gainmap()!=Some(layer_color::photo::GainMapFormat::Jpeg) { self.background = ExportBackground::Preserve; }
            self.encoding = Default::default();
        }
        if !self.format.is_hdr() && self.depth.is_float() { self.depth = SampleDepth::U16; }
        let svg = self.format == ExportFormat::Svg;
        let psd = self.format == ExportFormat::Psd;
        if svg || psd {
            self.profile = ExportProfile::builtin(RgbSpace::Srgb);
            self.encoding = Default::default();
        }
        if psd {
            self.background = ExportBackground::Preserve;
            self.size = ExportSize::Original;
            self.resolution = ExportResolution::Master;
        }
        let cmyk = self.profile.channels == ProfileChannels::Cmyk;
        let choices = ExportFormat::sdr_choices(self.profile.channels);
        if !self.format.is_hdr() && !choices.contains(&self.format) {
            self.format = if cmyk { ExportFormat::Tiff } else { ExportFormat::Png };
        }
        let jpeg = self.format == ExportFormat::Jpeg;
        let eight_bit = jpeg || svg || psd || self.format == ExportFormat::Webp;
        if eight_bit { self.depth = SampleDepth::U8; }
        if (jpeg || cmyk) && self.background == ExportBackground::Preserve { self.background = ExportBackground::White; }
        if self.depth != SampleDepth::U8 { self.encoding.dither = OutputDither::None; }
        self
    }
    fn draft_impl(mut self, action: ExportDraftAction, localizer: &crate::Localizer) -> ExportDraft {
        self = self.normalized(action);
        use layer_core::color::OutputDither;
        let choices = ExportFormat::sdr_choices(self.profile.channels);
        let cmyk = self.profile.channels == ProfileChannels::Cmyk;
        let jpeg = self.format == ExportFormat::Jpeg;
        let svg = self.format == ExportFormat::Svg;
        let psd = self.format == ExportFormat::Psd;
        let eight_bit = jpeg || svg || psd || self.format == ExportFormat::Webp;
        let formats: Vec<_> = if self.format.is_hdr() { vec![ExportFormat::JpegHdr, ExportFormat::AvifHdr, ExportFormat::PngHdr, ExportFormat::Exr] } else { choices };
        let depths: Vec<_> = if self.format == ExportFormat::Exr { vec![SampleDepth::F32] } else if self.format.is_hdr() { vec![SampleDepth::U16] } else if eight_bit { vec![SampleDepth::U8] } else { vec![SampleDepth::U8, SampleDepth::U16] };
        let backgrounds: Vec<_> = if self.format.gainmap()==Some(layer_color::photo::GainMapFormat::Jpeg) { vec![ExportBackground::Preserve, ExportBackground::White, ExportBackground::Black] } else if self.format.is_hdr() { vec![ExportBackground::Preserve] } else if jpeg || cmyk { vec![ExportBackground::White, ExportBackground::Black] } else { vec![ExportBackground::Preserve, ExportBackground::White, ExportBackground::Black] };
        let dithers: Vec<_> = if self.depth == SampleDepth::U8 && !svg && !psd { vec![OutputDither::None, OutputDither::Stochastic8] } else { vec![OutputDither::None] };
        let ppi = match self.resolution {ExportResolution::Ppi(value)=>value,_=>300};
        let choices = ExportChoices::new_localized(&formats, &depths, &backgrounds, &dithers,
            &[RenderingIntent::RelativeColorimetric,RenderingIntent::Perceptual,RenderingIntent::Saturation,RenderingIntent::AbsoluteColorimetric],
            &[ExportResolution::Master,ExportResolution::Omit,ExportResolution::Ppi(ppi)], localizer);
        ExportDraft {
            choices, quality_enabled:jpeg || self.format.gainmap().is_some(), conversion_enabled:!self.format.is_hdr(), ppi,
            hdr:self.format.is_hdr(),clip_hdr_range:self.format.maps_hdr_range(),format:self.format.with_hdr_range_mapping(false),
            formats,
            depths,
            backgrounds,
            dithers,
            metadata: ExportMetadataView::new_localized(&self, localizer),
            recipe: self,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PsdRepeatCheck {
    pub new_losses: Vec<layer_psd::ExportChangeItem>,
    pub extension_changed: bool,
}

impl PsdRepeatCheck {
    pub fn needs_confirmation(&self) -> bool {
        !self.new_losses.is_empty() || self.extension_changed
    }
}

pub fn check_psd_export_repeat(
    previous: Option<&layer_psd::ExportReport>,
    current: &layer_psd::ExportReport,
) -> PsdRepeatCheck {
    match previous {
        Some(prev) => PsdRepeatCheck {
            new_losses: current.new_losses_since(prev).into_iter().cloned().collect(),
            extension_changed: prev.use_psb != current.use_psb,
        },
        None => PsdRepeatCheck {
            new_losses: current.items.clone(),
            extension_changed: false,
        },
    }
}

pub fn format_psd_export_change(
    item: &layer_psd::ExportChangeItem,
    localizer: &crate::Localizer,
) -> String {
    use crate::MessageId as M;
    use layer_psd::ExportChangeKind as K;
    let layer = item.layer_name.as_deref().unwrap_or("").trim();
    let with_layer = |id: M| {
        let mut args = crate::FluentArgs::new();
        args.set("layer", layer);
        localizer.format(id, &args)
    };
    let with_effect = |id: M, same_id: M, effect: &str| {
        let effect = effect.trim();
        let mut args = crate::FluentArgs::new();
        args.set("effect", effect);
        if layer.is_empty() || layer.eq_ignore_ascii_case(effect) {
            localizer.format(same_id, &args)
        } else {
            args.set("layer", layer);
            localizer.format(id, &args)
        }
    };
    let with_adj = |adjustment_id: M| {
        let adjustment = localizer.text(adjustment_id);
        let adjustment = adjustment.trim();
        let mut args = crate::FluentArgs::new();
        args.set("adjustment", adjustment);
        if layer.is_empty() || layer.eq_ignore_ascii_case(adjustment) {
            localizer.format(M::COLOR_FEATURES_EXPORT_PSD_CLOSE_MATCH_SAME, &args)
        } else {
            args.set("layer", layer);
            localizer.format(M::COLOR_FEATURES_EXPORT_PSD_CLOSE_MATCH, &args)
        }
    };
    match &item.kind {
        K::WetPaintDry => with_layer(M::COLOR_FEATURES_EXPORT_PSD_WET_PAINT),
        K::VectorAsPixels => with_layer(M::COLOR_FEATURES_EXPORT_PSD_VECTOR),
        K::TextAsPixels => with_layer(M::COLOR_FEATURES_EXPORT_PSD_TEXT),
        K::TextLosesWhenEdited { settings } => {
            let settings: Vec<_> = settings.iter().map(|loss| localizer.text(text_loss_label(*loss))).collect();
            let mut args = crate::FluentArgs::new();
            args.set("layer", layer);
            args.set("settings", settings.join(", "));
            localizer.format(M::COLOR_FEATURES_EXPORT_PSD_TEXT_EDITED, &args)
        }
        K::ImageObjectAsPixels => with_layer(M::COLOR_FEATURES_EXPORT_PSD_IMAGE_OBJECT),
        K::PaperAsPixels => with_layer(M::COLOR_FEATURES_EXPORT_PSD_PAPER),
        K::PaperReliefMerged => {
            let paper = localizer.text(M::RESOURCES_FILTER_PAPER);
            if layer.is_empty()
                || layer.eq_ignore_ascii_case(paper.trim())
                || layer.eq_ignore_ascii_case("Paper")
            {
                localizer.text(M::COLOR_FEATURES_EXPORT_PSD_PAPER_RELIEF_SAME).to_string()
            } else {
                with_layer(M::COLOR_FEATURES_EXPORT_PSD_PAPER_RELIEF)
            }
        }
        K::LayerMaskMerged => with_layer(M::COLOR_FEATURES_EXPORT_PSD_MASK_MERGED),
        K::MaskInversionBaked => with_layer(M::COLOR_FEATURES_EXPORT_PSD_MASK_INVERTED),
        K::LayerColorModeToRgb => with_layer(M::COLOR_FEATURES_EXPORT_PSD_COLOR_MODE),
        K::GeneratorAsPixels { effect_name, .. } => with_effect(
            M::COLOR_FEATURES_EXPORT_PSD_GENERATOR,
            M::COLOR_FEATURES_EXPORT_PSD_GENERATOR_SAME,
            effect_name,
        ),
        K::FilterMergedIntoLayer { effect_name, .. } => with_effect(
            M::COLOR_FEATURES_EXPORT_PSD_FILTER_LAYER,
            M::COLOR_FEATURES_EXPORT_PSD_FILTER_LAYER_SAME,
            effect_name,
        ),
        K::FilterMergedWithBelow { effect_name, .. } => with_effect(
            M::COLOR_FEATURES_EXPORT_PSD_FILTER_BELOW,
            M::COLOR_FEATURES_EXPORT_PSD_FILTER_BELOW_SAME,
            effect_name,
        ),
        K::CloseMatchCurves => with_adj(M::RESOURCES_FILTER_CURVES),
        K::CloseMatchHueSaturation => with_adj(M::RESOURCES_FILTER_HUE_SATURATION),
        K::CloseMatchBrightnessContrast => with_adj(M::RESOURCES_FILTER_BRIGHTNESS_CONTRAST),
        K::CloseMatchPosterize => with_adj(M::RESOURCES_FILTER_POSTERIZE),
        K::CloseMatchThreshold => with_adj(M::RESOURCES_FILTER_THRESHOLD),
        K::Float16PromotedTo32 => localizer.text(M::COLOR_FEATURES_EXPORT_PSD_FLOAT16).to_string(),
        K::LinearBlendSpace => localizer.text(M::COLOR_FEATURES_EXPORT_PSD_LINEAR_BLEND).to_string(),
        K::LargeDocumentPsb => localizer.text(M::COLOR_FEATURES_EXPORT_PSD_LARGE_PSB).to_string(),
        K::AlphaChannelLimitDropped { dropped, .. } => {
            let mut args = crate::FluentArgs::new();
            args.set("count", *dropped);
            localizer.format(M::COLOR_FEATURES_EXPORT_PSD_ALPHA_LIMIT, &args)
        }
        K::NonOrthogonalGuidesDropped { dropped }
        | K::SymmetryGuidesDropped { dropped }
        | K::PerspectiveGuidesDropped { dropped } => {
            let mut args = crate::FluentArgs::new();
            args.set("count", *dropped);
            let message = match item.kind {
                K::SymmetryGuidesDropped { .. } => M::COLOR_FEATURES_EXPORT_PSD_SYMMETRY_GUIDES_DROPPED,
                K::PerspectiveGuidesDropped { .. } => M::COLOR_FEATURES_EXPORT_PSD_PERSPECTIVE_GUIDES_DROPPED,
                _ => M::COLOR_FEATURES_EXPORT_PSD_GUIDES_DROPPED,
            };
            localizer.format(message, &args)
        }
    }
}

fn text_loss_label(loss: layer_psd::ExportTextLoss) -> crate::MessageId {
    use crate::MessageId as M;
    use layer_psd::ExportTextLoss as L;
    match loss {
        L::Readings => M::COLOR_FEATURES_EXPORT_PSD_TEXT_LOSS_READINGS,
        L::EmphasisMarks => M::COLOR_FEATURES_EXPORT_PSD_TEXT_LOSS_EMPHASIS_MARKS,
        L::MovedLetters => M::COLOR_FEATURES_EXPORT_PSD_TEXT_LOSS_MOVED_LETTERS,
        L::VerticalSettings => M::COLOR_FEATURES_EXPORT_PSD_TEXT_LOSS_VERTICAL,
        L::LineRules => M::COLOR_FEATURES_EXPORT_PSD_TEXT_LOSS_LINE_RULES,
        L::FontAxes => M::COLOR_FEATURES_EXPORT_PSD_TEXT_LOSS_FONT_AXES,
        L::Overline => M::COLOR_FEATURES_EXPORT_PSD_TEXT_LOSS_OVERLINE,
        L::Gradients => M::COLOR_FEATURES_EXPORT_PSD_TEXT_LOSS_GRADIENTS,
        L::Outlines => M::COLOR_FEATURES_EXPORT_PSD_TEXT_LOSS_OUTLINES,
        L::Bend => M::COLOR_FEATURES_EXPORT_PSD_TEXT_LOSS_BEND,
        L::Perspective => M::COLOR_FEATURES_EXPORT_PSD_TEXT_LOSS_PERSPECTIVE,
        L::PathSide => M::COLOR_FEATURES_EXPORT_PSD_TEXT_LOSS_PATH_SIDE,
        L::BalloonShape => M::COLOR_FEATURES_EXPORT_PSD_TEXT_LOSS_BALLOON_SHAPE,
        L::BoxAlign => M::COLOR_FEATURES_EXPORT_PSD_TEXT_LOSS_BOX_ALIGN,
        L::Crop => M::COLOR_FEATURES_EXPORT_PSD_TEXT_LOSS_CROP,
        L::Filters => M::COLOR_FEATURES_EXPORT_PSD_TEXT_LOSS_FILTERS,
    }
}

pub fn format_psd_export_changes(
    items: &[layer_psd::ExportChangeItem],
    localizer: &crate::Localizer,
) -> Vec<String> {
    items
        .iter()
        .map(|item| format_psd_export_change(item, localizer))
        .collect()
}

#[derive(Clone, Debug, Serialize)]
pub struct ExportNumericControls {
    pub dimension: crate::NumericControl,
    pub ppi: crate::NumericControl,
    pub quality: crate::NumericControl,
}
impl Default for ExportNumericControls {
    fn default() -> Self {
        Self {
            dimension: crate::NumericControl::number(1., f64::from(layer_core::MAX_EXTENT), 1., 0),
            ppi: crate::NumericControl::number(1., 65535., 1., 0),
            quality: crate::NumericControl::number(1., 100., 1., 0),
        }
    }
}

#[derive(Serialize)]
pub struct ExportForm {
    pub dialog: crate::DialogIntent,
    pub numeric: ExportNumericControls,
    pub copy: crate::color_feature_copy::ExportCopy,
    pub profiles: Vec<ExportProfile>,
    pub profile_captions: Vec<ExportProfileCaption>,
    pub profile_names: Vec<String>,
    pub extent: [u32; 2],
    /// The document keeps metadata from an opened photo, so the Metadata row applies.
    pub metadata: bool,
}
impl ExportForm {
    pub fn new_canonical(document: &layer_core::Document) -> Self {
        Self::new_localized(document, &crate::Localizer::shared(crate::UiLanguage::English))
    }
    pub fn new_localized(document: &layer_core::Document, localizer: &crate::Localizer) -> Self {
        let mut profiles: Vec<_> = RgbSpace::ALL
            .into_iter()
            .map(ExportProfile::builtin)
            .collect();
        let mut profile_captions: Vec<_> = profiles.iter().map(|profile| ExportProfileCaption::Literal { name:profile.name.clone() }).collect();
        let scene = document.scene();
        for &handle in scene.order() {
            let occurrence = scene.occurrence(handle).expect("admitted occurrence");
            if let Some(source) = scene.paint_source(handle).and_then(|paint| paint.base.as_ref().map(|base| base.image.storage())) {
                let profile = &source.interpretation.profile;
                if layer_color::is_default_cmyk_profile(profile)
                    || profiles.iter().any(|p| p.profile == *profile)
                {
                    continue;
                }
                let channels = match source.interpretation.channels {
                    SourceChannels::Rgb | SourceChannels::Rgba => ProfileChannels::Rgb,
                    SourceChannels::Gray | SourceChannels::GrayAlpha => ProfileChannels::Gray,
                    SourceChannels::Cmyk => ProfileChannels::Cmyk,
                };
                profiles.push(ExportProfile {
                    profile: profile.clone(),
                    channels,
                    name: occurrence.name.to_string(),
                });
                profile_captions.push(ExportProfileCaption::Original { name:occurrence.name.to_string() });
            }
        }
        let profile_names = profile_captions.iter().map(|caption| caption.message(localizer)).collect();
        Self {
            dialog: crate::DialogIntent::editor(Some(crate::DialogPrimary::Action)),
            numeric: ExportNumericControls::default(),
            copy: crate::color_feature_copy::ExportCopy::new(localizer),
            profiles,
            profile_captions,
            profile_names,
            extent: document.composition().size,
            metadata: !document.artwork.metadata.is_empty(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn export_choice_labels_are_unique_across_languages_and_document_depths() {
        fn unique<T>(choices: &[ExportChoice<T>], context: &str, list: &str) {
            let mut labels = std::collections::HashSet::new();
            for choice in choices {
                assert!(!choice.label.trim().is_empty(), "{context}/{list}: empty label");
                assert!(labels.insert(choice.label.as_ref()), "{context}/{list}: duplicate label {:?}", choice.label);
            }
        }
        for language in crate::UiLanguage::ALL {
            let localizer = crate::Localizer::shared(language);
            for depth in [SampleDepth::U8, SampleDepth::U16, SampleDepth::F16, SampleDepth::F32] {
                let color = DocumentColor { space: RgbSpace::Srgb, depth };
                for format in [ExportFormat::Png, ExportFormat::Svg, ExportFormat::Tiff, ExportFormat::Jpeg, ExportFormat::Webp,
                    ExportFormat::Exr, ExportFormat::PngHdr, ExportFormat::PngHdrMapped,
                    ExportFormat::JpegHdr, ExportFormat::JpegHdrMapped, ExportFormat::AvifHdr, ExportFormat::AvifHdrMapped] {
                    let recipe = ExportRecipe { format, ..ExportRecipe::web_share() };
                    for (entry, draft) in [
                        ("draft_localized", recipe.clone().draft_localized(ExportDraftAction::Refresh, &localizer)),
                        ("draft_for_color_localized", recipe.draft_for_color_localized(color, ExportDraftAction::Refresh, &localizer)),
                    ] {
                        let context = format!("{language:?}/{depth:?}/{format:?}/{entry}");
                        unique(&draft.choices.formats, &context, "formats");
                        unique(&draft.choices.depths, &context, "depths");
                        unique(&draft.choices.backgrounds, &context, "backgrounds");
                        unique(&draft.choices.dithers, &context, "dithers");
                        unique(&draft.choices.intents, &context, "intents");
                        unique(&draft.choices.resolutions, &context, "resolutions");
                    }
                }
            }
        }
    }

    #[test]
    fn kept_resolution_a_format_cannot_hold_is_left_out_of_that_export() {
        let tiny = layer_core::ImageResolution { unit: layer_core::ResolutionUnit::Inch, density: [[1, 65536]; 2] };
        let mut artwork = layer_core::authored::Artwork::new([4, 4]).unwrap();
        let root = artwork.root;
        artwork.compositions.get_mut(root).unwrap().resolution = Some(tiny);
        let png = ExportRecipe::web_share();
        assert_eq!(png.delivery_metadata_for_artwork(&artwork).unwrap().resolution, None);
        png.validate_for_composition(artwork.compositions.get(root).unwrap()).unwrap();
        assert_eq!(artwork.compositions.get(root).unwrap().resolution, Some(tiny));
        let tiff = ExportRecipe { format: ExportFormat::Tiff, ..ExportRecipe::web_share() };
        assert_eq!(tiff.delivery_metadata_for_artwork(&artwork).unwrap().resolution, Some(tiny));
        let ppi = layer_core::ImageResolution::ppi(300);
        assert_eq!(png.output_resolution(Some(ppi)).unwrap(), Some(ppi));
    }

    #[test]
    fn export_draft_projects_format_policy_and_preserves_authored_values() {
        for (format, quality, conversion) in [
            (ExportFormat::Png, false, true), (ExportFormat::Tiff, false, true),
            (ExportFormat::Jpeg, true, true), (ExportFormat::Webp, false, true),
            (ExportFormat::Exr, false, false), (ExportFormat::PngHdr, false, false),
            (ExportFormat::PngHdrMapped, false, false), (ExportFormat::JpegHdr, true, false),
            (ExportFormat::JpegHdrMapped, true, false), (ExportFormat::AvifHdr, true, false),
            (ExportFormat::AvifHdrMapped, true, false),
        ] {
            let mut recipe = ExportRecipe::web_share();
            recipe.jpeg_quality = 73;
            recipe.resolution = ExportResolution::Ppi(144);
            let draft = recipe.draft_canonical(ExportDraftAction::Format(format));
            let value = serde_json::to_value(&draft).unwrap();
            assert_eq!(value["quality_enabled"], quality, "{format:?}");
            assert_eq!(value["conversion_enabled"], conversion, "{format:?}");
            assert_eq!(value["ppi"], 144);
            assert_eq!(value["recipe"]["jpeg_quality"], 73);
            assert_eq!(value["recipe"]["resolution"], serde_json::json!({"Ppi":144}));
            draft.recipe.validate().unwrap();
        }
        for resolution in [ExportResolution::Master, ExportResolution::Omit] {
            let mut recipe = ExportRecipe::web_share();
            recipe.resolution = resolution;
            let draft = serde_json::to_value(recipe.draft_canonical(ExportDraftAction::Refresh)).unwrap();
            assert_eq!(draft["ppi"], 300);
            assert_eq!(draft["recipe"]["jpeg_quality"], 90);
            assert_eq!(draft["choices"]["resolutions"][2]["value"], serde_json::json!({"Ppi":300}));
        }
    }

    #[test]
    fn export_intent_and_resolution_choices_keep_semantic_values_across_languages() {
        let mut recipe = ExportRecipe::web_share();
        recipe.resolution = ExportResolution::Ppi(144);
        recipe.encoding.conversion.intent = layer_core::color::RenderingIntent::Saturation;
        let draft = recipe.draft_canonical(ExportDraftAction::Refresh);
        let intents = serde_json::json!(["RelativeColorimetric", "Perceptual", "Saturation", "AbsoluteColorimetric"]);
        let resolutions = serde_json::json!(["Master", "Omit", {"Ppi":144}]);
        let encoded = serde_json::to_value(&draft.choices).unwrap();
        let retained: ExportChoices = serde_json::from_value(encoded).unwrap();
        for language in crate::UiLanguage::ALL {
            let localizer = crate::Localizer::shared(language);
            let choices = serde_json::to_value(retained.localized(&localizer)).unwrap();
            for (key, expected) in [("intents", &intents), ("resolutions", &resolutions)] {
                let projected = choices[key].as_array().unwrap();
                assert_eq!(projected.iter().map(|choice| choice["value"].clone()).collect::<Vec<_>>(), *expected.as_array().unwrap());
                assert!(projected.iter().all(|choice| !choice["label"].as_str().unwrap().is_empty()));
            }
            for (key, labels) in [
                ("intents", vec![crate::MessageId::COLOR_FEATURES_EXPORT_RELATIVE, crate::MessageId::COLOR_FEATURES_EXPORT_PERCEPTUAL,
                    crate::MessageId::COLOR_FEATURES_EXPORT_SATURATION, crate::MessageId::COLOR_FEATURES_EXPORT_ABSOLUTE]),
                ("resolutions", vec![crate::MessageId::COLOR_FEATURES_EXPORT_KEEP_RESOLUTION,
                    crate::MessageId::COLOR_FEATURES_EXPORT_OMIT, crate::MessageId::COLOR_FEATURES_EXPORT_PPI]),
            ] {
                for (choice, label) in choices[key].as_array().unwrap().iter().zip(labels) {
                    assert_eq!(choice["label"], localizer.text(label).as_ref());
                }
            }
            let projected = draft.recipe.clone().draft_localized(ExportDraftAction::Refresh, &localizer);
            assert_eq!(projected.recipe, draft.recipe);
            assert_eq!(serde_json::to_value(projected.choices).unwrap(), choices);
        }
    }

    #[test]
    fn export_metadata_copy_projects_scalar_semantics_for_every_language() {
        let formats = [ExportFormat::Exr, ExportFormat::PngHdr, ExportFormat::PngHdrMapped, ExportFormat::JpegHdr,
            ExportFormat::JpegHdrMapped, ExportFormat::AvifHdr, ExportFormat::AvifHdrMapped, ExportFormat::Png,
            ExportFormat::Tiff, ExportFormat::Jpeg, ExportFormat::Webp];
        for language in crate::UiLanguage::ALL {
            let localizer = crate::Localizer::shared(language);
            for format in formats {
                for keep in MetadataKeep::ALL {
                    let view = ExportMetadataView::localized_for(format, keep, &localizer);
                    assert_eq!(view.label, localizer.text(crate::MessageId::COLOR_FEATURES_EXPORT_METADATA));
                    assert_eq!(view.available, format != ExportFormat::Exr);
                    assert_eq!(view.location, format != ExportFormat::Exr && keep == MetadataKeep::All);
                    assert_eq!(view.note.is_some(), format == ExportFormat::Exr);
                    if let Some(note) = &view.note { assert_eq!(note, &localizer.text(crate::MessageId::COLOR_FEATURES_EXPORT_METADATA_EXR)); }
                    assert_eq!(view.choices.iter().map(|choice| choice.value).collect::<Vec<_>>(), MetadataKeep::ALL);
                    assert!(view.choices.iter().all(|choice| !choice.label.is_empty()));
                    let encoded = serde_json::to_value(&view).unwrap();
                    assert_eq!(encoded.as_object().unwrap().len(), 6);
                    assert!(!encoded.as_object().unwrap().contains_key("recipe"));
                    assert!(!encoded.as_object().unwrap().contains_key("profile"));
                    assert!(encoded.to_string().len() < 8192);
                    let mut recipe = ExportRecipe::web_share(); recipe.format = format; recipe.metadata.keep = keep;
                    assert_eq!(serde_json::to_value(ExportMetadataView::new_localized(&recipe, &localizer)).unwrap(), encoded);
                }
            }
        }
    }

    #[test]
    fn export_original_profile_captions_preserve_raw_layer_names_and_profile_buffers() {
        let literal = "İı ไทย Tie\u{302}\u{301}ng Vie\u{323}\u{302}t { $name } 🎨";
        let bytes: std::sync::Arc<[u8]> = vec![0].into();
        let mut document = layer_core::Document::new(layer_core::PortableId::random(), 1, 1, layer_core::DocumentNames { paint:literal.into(), paper:"Paper".into() });
        let owner = document.working.occurrence.unwrap();
        let layer_core::SourceTarget::Paint(paint) = document.scene().source_target(owner).unwrap() else { unreachable!() };
        document.artwork.occurrences.get_mut(owner).unwrap().name = literal.into();
        document.artwork.paint.get_mut(paint).unwrap().base = Some(layer_core::authored::PaintBase::new(std::sync::Arc::new(layer_core::color::source::SourceImage {
            extent:[1,1], resolution:None, tiles:Default::default(),
            interpretation:layer_core::color::source::SourceInterpretation { channels:SourceChannels::Rgba, depth:SampleDepth::U8, profile:ColorProfile::Icc(bytes.clone().into()), profile_assumed:false },
        }).into()));
        for language in crate::UiLanguage::ALL {
            let localization = crate::Localizer::shared(language); let form = ExportForm::new_localized(&document, &localization);
            assert_eq!(form.profiles.len(), form.profile_captions.len()); assert_eq!(form.profiles.len(), form.profile_names.len());
            let profile = form.profiles.last().unwrap(); assert_eq!(profile.name, literal);
            let ColorProfile::Icc(profile_bytes) = &profile.profile else { panic!("Source ICC profile was changed"); };
            assert!(std::sync::Arc::ptr_eq(profile_bytes.storage(), &bytes));
            assert!(form.profile_names.last().unwrap().contains(literal)); assert_ne!(form.profile_names.last().unwrap(), literal);
            let encoded = serde_json::to_string(form.profile_captions.last().unwrap()).unwrap(); assert!(!encoded.contains("profile"));
            assert_eq!(ExportProfileCaption::for_name(localization.text(crate::MessageId::COLOR_FEATURES_PROFILE_EMBEDDED).to_string()).message(&crate::Localizer::shared(crate::UiLanguage::English)), localization.text(crate::MessageId::COLOR_FEATURES_PROFILE_EMBEDDED).as_ref());
        }
    }

    #[test]
    fn hdr_choices_describe_only_the_fixed_delivery_contract() {
        for format in [ExportFormat::PngHdr, ExportFormat::PngHdrMapped, ExportFormat::JpegHdr, ExportFormat::JpegHdrMapped, ExportFormat::AvifHdr, ExportFormat::AvifHdrMapped] {
            let draft = ExportRecipe::web_share().draft_canonical(ExportDraftAction::Format(format));
            assert_eq!(draft.formats, [ExportFormat::JpegHdr, ExportFormat::AvifHdr, ExportFormat::PngHdr, ExportFormat::Exr]);
            assert_eq!(draft.depths, [SampleDepth::U16]);
            if format.gainmap()==Some(layer_color::photo::GainMapFormat::Jpeg){assert_eq!(draft.backgrounds,[ExportBackground::Preserve,ExportBackground::White,ExportBackground::Black]);}else{assert_eq!(draft.backgrounds, [ExportBackground::Preserve]);}
            assert_eq!(draft.dithers, [layer_core::color::OutputDither::None]);
            assert_eq!(draft.recipe.format, format);
            draft.recipe.validate().unwrap();
            for depth in [SampleDepth::F16, SampleDepth::F32] {
                let color = DocumentColor { space: RgbSpace::Srgb, depth };
                let choices = draft.recipe.clone().draft_for_color_canonical(color, ExportDraftAction::Refresh);
                assert!(choices.formats.contains(&format), "Authored range policy must remain selectable");
            }
            let integer = ExportRecipe::web_share().draft_for_color_canonical(DocumentColor::default(), ExportDraftAction::Refresh);
            assert!(!integer.formats.contains(&format));
        }
        let sdr = ExportRecipe::web_share().draft_canonical(ExportDraftAction::Refresh);
        assert_eq!(sdr.formats, [ExportFormat::Png, ExportFormat::Psd, ExportFormat::Svg, ExportFormat::Tiff, ExportFormat::Jpeg, ExportFormat::Webp]);
        assert_eq!(sdr.depths, [SampleDepth::U8, SampleDepth::U16]);
    }

    #[test]
    fn draft_transitions_keep_supported_depth_alpha_and_dither_choices() {
        let mut recipe = ExportRecipe::further_editing(DocumentColor::default());
        recipe.encoding.dither = layer_core::color::OutputDither::Stochastic8;
        let jpeg = recipe.draft_canonical(ExportDraftAction::Format(ExportFormat::Jpeg));
        assert_eq!(jpeg.depths, [SampleDepth::U8]);
        assert_eq!(jpeg.recipe.depth, SampleDepth::U8);
        assert_eq!(jpeg.recipe.background, ExportBackground::White);
        jpeg.recipe.validate().unwrap();
        let png = jpeg.recipe.draft_canonical(ExportDraftAction::Format(ExportFormat::Png));
        let deep = png.recipe.draft_canonical(ExportDraftAction::Depth(SampleDepth::U16));
        assert_eq!(deep.recipe.encoding.dither, layer_core::color::OutputDither::None);
        deep.recipe.validate().unwrap();
        let cmyk = deep.recipe.draft_canonical(ExportDraftAction::Profile(ExportProfile { profile: ColorProfile::Icc(vec![1].into()), channels: ProfileChannels::Cmyk, name: "CMYK".into() }));
        assert_eq!(cmyk.formats, [ExportFormat::Tiff, ExportFormat::Jpeg]);
        assert_eq!(cmyk.recipe.format, ExportFormat::Tiff);
        assert!(!cmyk.backgrounds.contains(&ExportBackground::Preserve));
        cmyk.recipe.validate().unwrap();
        let mut invalid = cmyk.recipe;invalid.jpeg_quality = 0;
        assert!(invalid.draft_canonical(ExportDraftAction::Refresh).recipe.validate().is_err());
    }

    #[test]
    fn webp_drafts_as_lossless_eight_bit_rgb_with_transparency() {
        let mut recipe = ExportRecipe::further_editing(DocumentColor { space: RgbSpace::ProPhoto, depth: SampleDepth::U16 });
        recipe.encoding.dither = layer_core::color::OutputDither::Stochastic8;
        let webp = recipe.draft_canonical(ExportDraftAction::Format(ExportFormat::Webp));
        assert_eq!(webp.recipe.format, ExportFormat::Webp);
        assert_eq!((webp.recipe.depth, webp.depths.as_slice()), (SampleDepth::U8, [SampleDepth::U8].as_slice()));
        assert_eq!(webp.recipe.background, ExportBackground::Preserve);
        assert_eq!(webp.backgrounds, [ExportBackground::Preserve, ExportBackground::White, ExportBackground::Black]);
        assert_eq!(webp.dithers, [layer_core::color::OutputDither::None, layer_core::color::OutputDither::Stochastic8]);
        assert_eq!(webp.formats, [ExportFormat::Png, ExportFormat::Psd, ExportFormat::Svg, ExportFormat::Tiff, ExportFormat::Jpeg, ExportFormat::Webp]);
        assert_eq!(webp.recipe.interpretation().channels, SourceChannels::Rgba);
        webp.recipe.validate().unwrap();
        assert_eq!((ExportFormat::Webp.extension(), ExportFormat::Webp.name()), ("webp", "WebP · lossless"));
        assert_eq!(webp.recipe.filename("Sunset.capy"), "Sunset.webp");
        let json = serde_json::to_value(&webp.recipe).unwrap();
        assert_eq!(json["format"], "Webp");
        assert_eq!(serde_json::from_value::<ExportRecipe>(json).unwrap(), webp.recipe);
        let deep = ExportRecipe { depth: SampleDepth::U16, encoding: Default::default(), ..webp.recipe.clone() };
        assert_eq!(deep.validate().unwrap_err(), ColorFeatureError::ExportCombination);
        for (channels, format, formats) in [
            (ProfileChannels::Gray, ExportFormat::Png, vec![ExportFormat::Png, ExportFormat::Tiff, ExportFormat::Jpeg]),
            (ProfileChannels::Cmyk, ExportFormat::Tiff, vec![ExportFormat::Tiff, ExportFormat::Jpeg]),
        ] {
            let profile = ExportProfile { profile: ColorProfile::Icc(vec![1].into()), channels, name: "Print".into() };
            let other = webp.recipe.clone().draft_canonical(ExportDraftAction::Profile(profile.clone()));
            assert_eq!((other.recipe.format, &other.formats), (format, &formats), "{channels:?} cannot be WebP");
            let refused = ExportRecipe { profile, ..webp.recipe.clone() }.draft_canonical(ExportDraftAction::Format(ExportFormat::Webp));
            assert_eq!(refused.recipe.format, format);
            for depth in [SampleDepth::U8, SampleDepth::F32] {
                let color = DocumentColor { space: RgbSpace::Srgb, depth };
                assert!(!refused.recipe.clone().draft_for_color_canonical(color, ExportDraftAction::Refresh).formats.contains(&ExportFormat::Webp));
            }
        }
        for depth in [SampleDepth::U8, SampleDepth::U16, SampleDepth::F16] {
            let color = DocumentColor { space: RgbSpace::DisplayP3, depth };
            let choices = ExportRecipe::web_share().draft_for_color_canonical(color, ExportDraftAction::Format(ExportFormat::Webp));
            assert!(choices.formats.contains(&ExportFormat::Webp));
            assert_eq!(choices.recipe.format, ExportFormat::Webp);
        }
    }

    #[test]
    fn webp_output_is_refused_beyond_the_encoder_dimension_limit() {
        let webp = ExportRecipe::web_share().draft_canonical(ExportDraftAction::Format(ExportFormat::Webp)).recipe;
        assert_eq!(webp.output_extent([16384, 16384]).unwrap(), [16384, 16384]);
        for source in [[16385, 1], [1, 16385], [32768, 32768]] {
            let error = webp.output_extent(source).unwrap_err();
            assert_eq!(error, ColorFeatureError::WebpLimit);
            assert_eq!(ExportRecipe { format: ExportFormat::Png, ..webp.clone() }.output_extent(source).unwrap(), source);
        }
        let fitted = ExportRecipe { size: ExportSize::Fit { bounds: [4096, 4096], enlarge: false }, ..webp.clone() };
        assert_eq!(fitted.output_extent([32768, 16384]).unwrap(), [4096, 2048]);
        let enlarged = ExportRecipe { size: ExportSize::Fit { bounds: [20000, 20000], enlarge: true }, ..webp.clone() };
        assert!(enlarged.output_extent([100, 50]).is_err());
        let mut document = layer_core::Document::new(layer_core::authored::PortableId::random(), 16385, 2, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        assert!(webp.validate_for_document(&document).is_err());
        assert!(fitted.validate_for_document(&document).is_ok());
        document.artwork.compositions.get_mut(document.artwork.root).unwrap().resolution = Some(layer_core::ImageResolution::ppi(300));
        document.artwork.compositions.get_mut(document.artwork.root).unwrap().size[0] = 16384;
        webp.validate_for_document(&document).unwrap();
    }

    #[test]
    fn the_widest_drawing_exports_up_to_each_format_limit() {
        let source = [layer_core::MAX_EXTENT, 256];
        for (format, fitted, refusal) in [
            (ExportFormat::Png, source, None), (ExportFormat::Tiff, source, None),
            (ExportFormat::Exr, source, None), (ExportFormat::PngHdr, source, None),
            (ExportFormat::Jpeg, [65535, 128], Some(ColorFeatureError::JpegLimit)), (ExportFormat::JpegHdrMapped, [65535, 128], Some(ColorFeatureError::JpegLimit)),
            (ExportFormat::AvifHdr, [32768, 64], Some(ColorFeatureError::AvifLimit)), (ExportFormat::Webp, [16384, 32], Some(ColorFeatureError::WebpLimit)),
        ] {
            let recipe = ExportRecipe { format, ..ExportRecipe::web_share() };
            assert_eq!(recipe.output_extent(source), refusal.map_or(Ok(source), Err), "{format:?}");
            let fit = ExportRecipe { size: ExportSize::Fit { bounds: [fitted[0]; 2], enlarge: false }, ..recipe };
            assert_eq!(fit.output_extent(source), Ok(fitted), "{format:?}");
        }
    }

    #[test]
    fn export_size_fits_orientation_without_distorting_or_changing_the_master() {
        for (source, bounds, enlarge, expected) in [
            ([6000, 4000], [2048, 2048], false, [2048, 1365]),
            ([4000, 6000], [2048, 2048], false, [1365, 2048]),
            ([33, 17], [100, 100], false, [33, 17]),
            ([33, 17], [100, 100], true, [100, 52]),
            ([32768, 1], [1, 32768], false, [1, 1]),
            ([1, 32768], [32768, 1], true, [1, 1]),
            ([1, 1], [32768, 32768], true, [32768, 32768]),
        ] {
            let size = ExportSize::Fit { bounds, enlarge };
            assert_eq!(size.extent(source).unwrap(), expected);
            assert_eq!(ExportSize::Original.extent(source).unwrap(), source);
            let mut recipe = ExportRecipe::further_editing(DocumentColor {
                space: RgbSpace::ProPhoto,
                depth: SampleDepth::U16,
            });
            recipe.size = size;
            recipe.validate().unwrap();
            assert_eq!(
                serde_json::from_slice::<ExportRecipe>(&serde_json::to_vec(&recipe).unwrap())
                    .unwrap(),
                recipe
            );
            assert_eq!(recipe.depth, SampleDepth::U16);
            assert_eq!(recipe.profile, ExportProfile::builtin(RgbSpace::ProPhoto));
        }
        for size in [[0, 1], [1, layer_core::MAX_EXTENT + 1]] {
            assert!(ExportSize::Original.extent(size).is_err());
            let mut recipe = ExportRecipe::web_share();
            recipe.size = ExportSize::Fit {
                bounds: size,
                enlarge: false,
            };
            assert!(recipe.validate().is_err());
        }
    }

    #[test]
    fn destination_channels_depth_and_transparency_follow_the_delivery_recipe() {
        for (model, format, depth, background, expected_channels, valid) in [
            (
                ProfileChannels::Rgb,
                ExportFormat::Png,
                SampleDepth::U16,
                ExportBackground::Preserve,
                SourceChannels::Rgba,
                true,
            ),
            (
                ProfileChannels::Gray,
                ExportFormat::Png,
                SampleDepth::U16,
                ExportBackground::Preserve,
                SourceChannels::GrayAlpha,
                true,
            ),
            (
                ProfileChannels::Cmyk,
                ExportFormat::Png,
                SampleDepth::U8,
                ExportBackground::White,
                SourceChannels::Cmyk,
                false,
            ),
            (
                ProfileChannels::Cmyk,
                ExportFormat::Tiff,
                SampleDepth::U16,
                ExportBackground::White,
                SourceChannels::Cmyk,
                true,
            ),
            (
                ProfileChannels::Cmyk,
                ExportFormat::Tiff,
                SampleDepth::U16,
                ExportBackground::Preserve,
                SourceChannels::Cmyk,
                false,
            ),
            (
                ProfileChannels::Cmyk,
                ExportFormat::Jpeg,
                SampleDepth::U8,
                ExportBackground::Black,
                SourceChannels::Cmyk,
                true,
            ),
            (
                ProfileChannels::Gray,
                ExportFormat::Jpeg,
                SampleDepth::U8,
                ExportBackground::White,
                SourceChannels::Gray,
                true,
            ),
            (
                ProfileChannels::Rgb,
                ExportFormat::Jpeg,
                SampleDepth::U16,
                ExportBackground::White,
                SourceChannels::Rgb,
                false,
            ),
            (
                ProfileChannels::Rgb,
                ExportFormat::Jpeg,
                SampleDepth::U8,
                ExportBackground::Preserve,
                SourceChannels::Rgba,
                false,
            ),
        ] {
            let recipe = ExportRecipe {
                format,
                depth,
                background,
                profile: ExportProfile {
                    channels: model,
                    profile: ColorProfile::Icc(vec![1, 2, 3].into()),
                    name: "profile label".into(),
                },
                ..ExportRecipe::web_share()
            };
            assert_eq!(recipe.validate().is_ok(), valid);
            let interpretation = recipe.interpretation();
            assert_eq!(interpretation.channels, expected_channels);
            assert_eq!(interpretation.depth, depth);
            assert_eq!(interpretation.profile, recipe.profile.profile);
            assert!(!interpretation.profile_assumed);
            // The host validates ICC contents separately; serialization must
            // retain the opaque payload/channel metadata rather than its label.
            let json = serde_json::to_vec(&recipe).unwrap();
            assert_eq!(
                serde_json::from_slice::<ExportRecipe>(&json).unwrap(),
                recipe
            );
        }
    }
    #[test]
    fn document_delivery_switches_between_hdr_and_sdr_without_relabelling_primaries() {
        for space in RgbSpace::ALL {
            let color=DocumentColor {space,depth:SampleDepth::F32};
            let exr=ExportRecipe::web_share().draft_for_color_canonical(color,ExportDraftAction::Format(ExportFormat::Exr));
            assert_eq!(exr.recipe.profile,ExportProfile::builtin(space));assert_eq!(exr.recipe.depth,SampleDepth::F32);
            let sdr=exr.recipe.draft_for_color_canonical(color,ExportDraftAction::Format(ExportFormat::Png));
            assert_eq!(sdr.recipe.depth,SampleDepth::U16);assert!(sdr.formats.contains(&ExportFormat::Exr));sdr.recipe.validate().unwrap();
            let integer=ExportRecipe::web_share().draft_for_color_canonical(DocumentColor{space,depth:SampleDepth::U8},ExportDraftAction::Refresh);
            assert!(integer.formats.iter().all(|f|!f.is_hdr()));
        }
    }
    #[test]
    fn metadata_defaults_to_all_without_location_and_drafts_through_the_shared_view() {
        let recipe = ExportRecipe::web_share();
        assert_eq!(recipe.metadata, ExportMetadata { keep: MetadataKeep::All, remove_location: true });
        let mut json = serde_json::to_value(&recipe).unwrap();
        assert_eq!(json["metadata"], serde_json::json!({"keep": "All", "remove_location": true}));
        json.as_object_mut().unwrap().remove("metadata");
        assert_eq!(serde_json::from_value::<ExportRecipe>(json.clone()).unwrap(), recipe, "recipes saved before metadata read as the default");
        json["metadata"] = serde_json::json!({"keep": "CopyrightContact"});
        assert_eq!(serde_json::from_value::<ExportRecipe>(json).unwrap().metadata, ExportMetadata { keep: MetadataKeep::CopyrightContact, remove_location: true });

        let draft = recipe.clone().draft_canonical(ExportDraftAction::Refresh);
        let view = serde_json::to_value(&draft.metadata).unwrap();
        assert_eq!(view["label"], "Metadata");
        assert_eq!(view["choices"], serde_json::json!([
            {"value": "All", "label": "All"},
            {"value": "CopyrightContact", "label": "Copyright & Contact"},
            {"value": "None", "label": "None"},
        ]));
        assert_eq!((view["remove_location"].as_str(), view["location"].as_bool(), view["available"].as_bool()), (Some("Remove location"), Some(true), Some(true)));
        assert!(view["note"].is_null());
        let action: ExportDraftAction = serde_json::from_value(serde_json::json!({"type": "metadata", "value": {"keep": "CopyrightContact", "remove_location": false}})).unwrap();
        let rights = recipe.clone().draft_canonical(action);
        assert_eq!(rights.recipe.metadata, ExportMetadata { keep: MetadataKeep::CopyrightContact, remove_location: false });
        assert!(!rights.metadata.location, "Remove location applies only when everything is kept");
        rights.recipe.validate().unwrap();
        for format in [ExportFormat::Tiff, ExportFormat::Jpeg, ExportFormat::Webp] {
            let draft = rights.recipe.clone().draft_canonical(ExportDraftAction::Format(format));
            assert_eq!(draft.recipe.metadata, rights.recipe.metadata, "{format:?} keeps the choice");
            assert!(draft.metadata.available);
        }
        let exr = rights.recipe.clone().draft_canonical(ExportDraftAction::Format(ExportFormat::Exr));
        assert!(!exr.metadata.available && !exr.metadata.location);
        assert!(exr.metadata.note.unwrap().starts_with("OpenEXR keeps no camera or copyright details."));
        let back = exr.recipe.draft_for_color_canonical(DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 }, ExportDraftAction::Format(ExportFormat::Png));
        assert_eq!(back.recipe.metadata, rights.recipe.metadata);
        let sdr = ExportRecipe { metadata: rights.recipe.metadata, ..ExportRecipe::web_share().draft_canonical(ExportDraftAction::Format(ExportFormat::JpegHdr)).recipe }
            .for_color(DocumentColor::default());
        assert_eq!(sdr.metadata, rights.recipe.metadata, "an SDR fallback keeps the choice");

        let mut document = layer_core::Document::new(layer_core::authored::PortableId::random(), 40, 30, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        assert!(!ExportForm::new_canonical(&document).metadata, "a new drawing has no photo metadata");
        std::sync::Arc::make_mut(&mut document.artwork.metadata).exif = Some(vec![1, 2, 3].into());
        document.artwork.compositions.get_mut(document.artwork.root).unwrap().resolution = Some(layer_core::ImageResolution::ppi(300));
        assert!(ExportForm::new_canonical(&document).metadata);
        let delivery = ExportRecipe { resolution: ExportResolution::Ppi(72), ..rights.recipe }.delivery_metadata(&document).unwrap();
        assert_eq!(delivery.resolution, Some(layer_core::ImageResolution::ppi(72)));
        assert_eq!(delivery.photo, *document.artwork.metadata);
        assert_eq!(delivery.policy, rights.recipe.metadata);
    }
    #[test]
    fn exr_validates_for_any_document_primaries() {
        let mut document=layer_core::Document::new(layer_core::authored::PortableId::random(),8,8, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        document.artwork.compositions.get_mut(document.artwork.root).unwrap().color=DocumentColor{space:RgbSpace::DisplayP3,depth:SampleDepth::F32};
        let recipe=ExportRecipe::web_share().draft_canonical(ExportDraftAction::Format(ExportFormat::Exr)).recipe;
        assert_eq!(recipe.profile,ExportProfile::builtin(RgbSpace::Srgb));
        recipe.validate_for_document(&document).unwrap();
    }
    #[test]
    fn untagged_cmyk_photo_does_not_expose_bundled_default_profile_for_export() {
        let interpretation = SourceInterpretation {
            channels: SourceChannels::Cmyk,
            depth: SampleDepth::U8,
            profile: layer_color::default_cmyk_profile(),
            profile_assumed: true,
        };
        let mut builder = layer_core::color::source::SourceBuilder::new([2, 2], interpretation, 1024 * 1024).unwrap();
        builder.push_row(&[0, 128, 255, 0, 50, 0, 0, 100]).unwrap();
        builder.push_row(&[0, 128, 255, 0, 50, 0, 0, 100]).unwrap();
        let source = builder.finish().unwrap();
        let document = layer_color::photo_project(source, Default::default(), "CMYK Photo".into(), SampleDepth::U8).unwrap();
        let form = ExportForm::new_canonical(&document);
        assert!(form.profiles.iter().all(|p| !layer_color::is_default_cmyk_profile(&p.profile)));
        assert_eq!(form.profiles.len(), RgbSpace::ALL.len());
    }
    #[test]
    fn validate_for_color_rejects_mismatched_profile_channels_and_sdr_documents_for_hdr() {
        let exr = ExportRecipe::web_share().draft_canonical(ExportDraftAction::Format(ExportFormat::Exr)).recipe;
        assert_eq!(exr.validate_for_color(DocumentColor::default()).unwrap_err(), ColorFeatureError::HdrDocument);
        let mut gray = ExportRecipe::web_share();
        gray.profile.channels = ProfileChannels::Gray;
        assert_eq!(gray.validate_for_color(DocumentColor::default()).unwrap_err(), ColorFeatureError::ProfileChannels);
    }
}
