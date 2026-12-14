use crate::{
    error::PsdImportError,
    inventory::{ColorModeClassification, classify_color_mode},
};
use layer_color::{
    WorkingDecoder, profile_channels, profile_description, suggested_working_space,
};
use layer_core::{
    BlendSpace,
    color::{
        ColorProfile, ConversionOptions, DocumentColor, LayerColorMode, ProfileChannels,
        RenderingIntent, RgbColor, RgbSpace, SampleDepth, lab, rgb,
        source::{SourceChannels, SourceInterpretation},
    },
};
use psd_format::{
    ColorMode, Descriptor, Header,
    descriptor::Value as DescriptorValue,
};
use std::sync::Arc;

const LAB16_CHROMA_MAX: f64 = 65280.0;
const IMPORT_CONVERSION: ConversionOptions = ConversionOptions {
    intent: RenderingIntent::RelativeColorimetric,
    black_point_compensation: true,
};
const BUILTIN_MATCH_TOLERANCE: f64 = 2e-3;
const MATRIX_LINEARITY_TOLERANCE: f64 = 2e-2;

pub enum PixelConverter {
    DirectRgb,
    DirectGray,
    IccRgbToWorking {
        decoder: WorkingDecoder,
        target: RgbSpace,
    },
    IccGrayToWorking {
        decoder: WorkingDecoder,
        target: RgbSpace,
    },
    IccCmykToWorking {
        decoder: WorkingDecoder,
        target: RgbSpace,
    },
    LabToProPhoto {
        xyz_to_prophoto: rgb::Matrix3,
    },
    FloatMatrix {
        matrix: rgb::Matrix3,
    },
}

pub struct PsdColorPlan {
    pub document_color: DocumentColor,
    pub blend_space: BlendSpace,
    pub layer_color_mode: LayerColorMode,
    pub source_mode: ColorMode,
    pub source_depth: u16,
    pub conversion_report: Option<(String, String)>,
    pub hdr_lut_profile_approximated: Option<String>,
    pub flattened_mode_label: Option<&'static str>,
    pub converter: PixelConverter,
    cmyk_swatch_decoder: Option<WorkingDecoder>,
    gray_swatch_decoder: Option<WorkingDecoder>,
}

impl PsdColorPlan {
    pub fn from_header_and_icc(
        header: &Header,
        icc_bytes: Option<&[u8]>,
    ) -> Result<Self, PsdImportError> {
        let icc_arc: Option<Arc<[u8]>> = icc_bytes.filter(|b| !b.is_empty()).map(Arc::from);
        match classify_color_mode(header.color_mode) {
            ColorModeClassification::Unsupported(code) => {
                Err(PsdImportError::UnsupportedColorMode(format!("mode {code}")))
            }
            ColorModeClassification::FlattenedComposite(label) => {
                if header.color_mode == ColorMode::Bitmap {
                    if header.depth != 1 {
                        return Err(PsdImportError::UnsupportedDepth(header.depth));
                    }
                } else if !matches!(header.depth, 8 | 16) {
                    return Err(PsdImportError::UnsupportedDepth(header.depth));
                }
                Ok(Self {
                    document_color: DocumentColor {
                        space: RgbSpace::Srgb,
                        depth: SampleDepth::U8,
                    },
                    blend_space: BlendSpace::Perceptual,
                    layer_color_mode: LayerColorMode::FullColor,
                    source_mode: header.color_mode,
                    source_depth: header.depth,
                    conversion_report: None,
                    hdr_lut_profile_approximated: None,
                    flattened_mode_label: Some(label),
                    converter: PixelConverter::DirectRgb,
                    cmyk_swatch_decoder: None,
                    gray_swatch_decoder: None,
                })
            }
            ColorModeClassification::NativeRgb => Self::plan_rgb(header.depth, icc_arc),
            ColorModeClassification::NativeGray => Self::plan_gray(header.depth, icc_arc),
            ColorModeClassification::ConvertCmyk => Self::plan_cmyk(header.depth, icc_arc),
            ColorModeClassification::ConvertLab => Self::plan_lab(header.depth),
        }
    }

    fn plan_rgb(depth: u16, icc: Option<Arc<[u8]>>) -> Result<Self, PsdImportError> {
        let (sample_depth, blend_space) = match depth {
            8 => (SampleDepth::U8, BlendSpace::Perceptual),
            16 => (SampleDepth::U16, BlendSpace::Perceptual),
            32 => (SampleDepth::F32, BlendSpace::Linear),
            other => return Err(PsdImportError::UnsupportedDepth(other)),
        };

        let Some(icc_bytes) = icc else {
            return Ok(Self {
                document_color: DocumentColor {
                    space: RgbSpace::Srgb,
                    depth: sample_depth,
                },
                blend_space,
                layer_color_mode: LayerColorMode::FullColor,
                source_mode: ColorMode::Rgb,
                source_depth: depth,
                conversion_report: None,
                hdr_lut_profile_approximated: None,
                flattened_mode_label: None,
                converter: PixelConverter::DirectRgb,
                cmyk_swatch_decoder: None,
                gray_swatch_decoder: None,
            });
        };

        let has_lut = has_icc_lut_tag(&icc_bytes);
        let profile = ColorProfile::Icc(icc_bytes.into());
        let actual_channels =
            profile_channels(&profile).map_err(PsdImportError::UnsupportedColorProfile)?;
        if actual_channels != ProfileChannels::Rgb {
            return Err(PsdImportError::UnsupportedColorProfile(
                "RGB document embeds a non-RGB ICC profile".into(),
            ));
        }
        let suggested =
            suggested_working_space(&profile).map_err(PsdImportError::UnsupportedColorProfile)?;
        let description =
            profile_description(&profile).map_err(PsdImportError::UnsupportedColorProfile)?;

        if sample_depth.is_float() {
            if let Some(space) = suggested {
                return Ok(Self {
                    document_color: DocumentColor {
                        space,
                        depth: sample_depth,
                    },
                    blend_space,
                    layer_color_mode: LayerColorMode::FullColor,
                    source_mode: ColorMode::Rgb,
                    source_depth: depth,
                    conversion_report: None,
                    hdr_lut_profile_approximated: None,
                    flattened_mode_label: None,
                    converter: PixelConverter::DirectRgb,
                    cmyk_swatch_decoder: None,
                    gray_swatch_decoder: None,
                });
            }
            let target = RgbSpace::ProPhoto;
            let probe_interp = SourceInterpretation {
                channels: SourceChannels::Rgb,
                depth: SampleDepth::U16,
                profile,
                profile_assumed: false,
            };
            let probe_decoder =
                WorkingDecoder::new(&probe_interp, target, ConversionOptions::default())
                    .map_err(PsdImportError::UnsupportedColorProfile)?;
            let matrix = probe_validated_linear_matrix(&probe_decoder)?;
            return Ok(Self {
                document_color: DocumentColor {
                    space: target,
                    depth: sample_depth,
                },
                blend_space,
                layer_color_mode: LayerColorMode::FullColor,
                source_mode: ColorMode::Rgb,
                source_depth: depth,
                conversion_report: Some((description.clone(), target.name().into())),
                hdr_lut_profile_approximated: has_lut.then_some(description),
                flattened_mode_label: None,
                converter: PixelConverter::FloatMatrix { matrix },
                cmyk_swatch_decoder: None,
                gray_swatch_decoder: None,
            });
        }

        let target = suggested.unwrap_or(RgbSpace::ProPhoto);
        let probe_interp = SourceInterpretation {
            channels: SourceChannels::Rgb,
            depth: SampleDepth::U16,
            profile: profile.clone(),
            profile_assumed: false,
        };
        let probe_decoder =
            WorkingDecoder::new(&probe_interp, target, IMPORT_CONVERSION)
                .map_err(PsdImportError::UnsupportedColorProfile)?;
        if let Some(space) = suggested
            && icc_matches_builtin_rgb(&probe_decoder, space)?
        {
            return Ok(Self {
                document_color: DocumentColor {
                    space,
                    depth: sample_depth,
                },
                blend_space,
                layer_color_mode: LayerColorMode::FullColor,
                source_mode: ColorMode::Rgb,
                source_depth: depth,
                conversion_report: None,
                hdr_lut_profile_approximated: None,
                flattened_mode_label: None,
                converter: PixelConverter::DirectRgb,
                cmyk_swatch_decoder: None,
                gray_swatch_decoder: None,
            });
        }

        let pixel_interp = SourceInterpretation {
            channels: SourceChannels::Rgba,
            depth: sample_depth,
            profile,
            profile_assumed: false,
        };
        let decoder = WorkingDecoder::new(&pixel_interp, target, IMPORT_CONVERSION)
            .map_err(PsdImportError::UnsupportedColorProfile)?;
        Ok(Self {
            document_color: DocumentColor {
                space: target,
                depth: sample_depth,
            },
            blend_space,
            layer_color_mode: LayerColorMode::FullColor,
            source_mode: ColorMode::Rgb,
            source_depth: depth,
            conversion_report: Some((description, target.name().into())),
            hdr_lut_profile_approximated: None,
            flattened_mode_label: None,
            converter: PixelConverter::IccRgbToWorking { decoder, target },
            cmyk_swatch_decoder: None,
            gray_swatch_decoder: None,
        })
    }

    fn plan_gray(depth: u16, icc: Option<Arc<[u8]>>) -> Result<Self, PsdImportError> {
        let (sample_depth, blend_space) = match depth {
            8 => (SampleDepth::U8, BlendSpace::Perceptual),
            16 => (SampleDepth::U16, BlendSpace::Perceptual),
            32 => (SampleDepth::F32, BlendSpace::Linear),
            other => return Err(PsdImportError::UnsupportedDepth(other)),
        };

        let Some(icc_bytes) = icc else {
            return Ok(Self {
                document_color: DocumentColor {
                    space: RgbSpace::Srgb,
                    depth: sample_depth,
                },
                blend_space,
                layer_color_mode: LayerColorMode::Grayscale,
                source_mode: ColorMode::Grayscale,
                source_depth: depth,
                conversion_report: None,
                hdr_lut_profile_approximated: None,
                flattened_mode_label: None,
                converter: PixelConverter::DirectGray,
                cmyk_swatch_decoder: None,
                gray_swatch_decoder: None,
            });
        };

        let profile = ColorProfile::Icc(icc_bytes.into());
        let actual_channels =
            profile_channels(&profile).map_err(PsdImportError::UnsupportedColorProfile)?;
        if actual_channels != ProfileChannels::Gray {
            return Err(PsdImportError::UnsupportedColorProfile(
                "Grayscale document embeds a non-Gray ICC profile".into(),
            ));
        }

        let target = RgbSpace::Srgb;
        let probe_interp = SourceInterpretation {
            channels: SourceChannels::Gray,
            depth: SampleDepth::U16,
            profile: profile.clone(),
            profile_assumed: false,
        };
        let probe_decoder =
            WorkingDecoder::new(&probe_interp, target, IMPORT_CONVERSION)
                .map_err(PsdImportError::UnsupportedColorProfile)?;

        if sample_depth.is_float() {
            return Ok(Self {
                document_color: DocumentColor {
                    space: target,
                    depth: sample_depth,
                },
                blend_space,
                layer_color_mode: LayerColorMode::Grayscale,
                source_mode: ColorMode::Grayscale,
                source_depth: depth,
                conversion_report: None,
                hdr_lut_profile_approximated: None,
                flattened_mode_label: None,
                converter: PixelConverter::DirectGray,
                cmyk_swatch_decoder: None,
                gray_swatch_decoder: Some(probe_decoder),
            });
        }

        let description =
            profile_description(&profile).map_err(PsdImportError::UnsupportedColorProfile)?;
        if icc_matches_builtin_gray(&probe_decoder, target)? {
            return Ok(Self {
                document_color: DocumentColor {
                    space: target,
                    depth: sample_depth,
                },
                blend_space,
                layer_color_mode: LayerColorMode::Grayscale,
                source_mode: ColorMode::Grayscale,
                source_depth: depth,
                conversion_report: None,
                hdr_lut_profile_approximated: None,
                flattened_mode_label: None,
                converter: PixelConverter::DirectGray,
                cmyk_swatch_decoder: None,
                gray_swatch_decoder: None,
            });
        }

        let pixel_interp = SourceInterpretation {
            channels: SourceChannels::GrayAlpha,
            depth: sample_depth,
            profile,
            profile_assumed: false,
        };
        let decoder = WorkingDecoder::new(&pixel_interp, target, IMPORT_CONVERSION)
            .map_err(PsdImportError::UnsupportedColorProfile)?;
        Ok(Self {
            document_color: DocumentColor {
                space: target,
                depth: sample_depth,
            },
            blend_space,
            layer_color_mode: LayerColorMode::Grayscale,
            source_mode: ColorMode::Grayscale,
            source_depth: depth,
            conversion_report: Some((description, target.name().into())),
            hdr_lut_profile_approximated: None,
            flattened_mode_label: None,
            converter: PixelConverter::IccGrayToWorking { decoder, target },
            cmyk_swatch_decoder: None,
            gray_swatch_decoder: Some(probe_decoder),
        })
    }

    fn plan_cmyk(depth: u16, icc: Option<Arc<[u8]>>) -> Result<Self, PsdImportError> {
        let sample_depth = match depth {
            8 => SampleDepth::U8,
            16 => SampleDepth::U16,
            other => return Err(PsdImportError::UnsupportedDepth(other)),
        };
        let Some(icc_bytes) = icc else {
            return Err(PsdImportError::UntaggedCmyk);
        };
        let profile = ColorProfile::Icc(icc_bytes.into());
        let actual_channels =
            profile_channels(&profile).map_err(PsdImportError::UnsupportedColorProfile)?;
        if actual_channels != ProfileChannels::Cmyk {
            return Err(PsdImportError::UnsupportedColorProfile(
                "CMYK document embeds a non-CMYK ICC profile".into(),
            ));
        }
        let target = RgbSpace::ProPhoto;
        let description =
            profile_description(&profile).map_err(PsdImportError::UnsupportedColorProfile)?;
        let pixel_interp = SourceInterpretation {
            channels: SourceChannels::Cmyk,
            depth: sample_depth,
            profile: profile.clone(),
            profile_assumed: false,
        };
        let decoder = WorkingDecoder::new(&pixel_interp, target, IMPORT_CONVERSION)
            .map_err(PsdImportError::UnsupportedColorProfile)?;
        let swatch_interp = SourceInterpretation {
            channels: SourceChannels::Cmyk,
            depth: SampleDepth::U16,
            profile,
            profile_assumed: false,
        };
        let swatch_decoder =
            WorkingDecoder::new(&swatch_interp, target, IMPORT_CONVERSION)
                .map_err(PsdImportError::UnsupportedColorProfile)?;

        Ok(Self {
            document_color: DocumentColor {
                space: target,
                depth: sample_depth,
            },
            blend_space: BlendSpace::Perceptual,
            layer_color_mode: LayerColorMode::FullColor,
            source_mode: ColorMode::Cmyk,
            source_depth: depth,
            conversion_report: Some((description, target.name().into())),
            hdr_lut_profile_approximated: None,
            flattened_mode_label: None,
            converter: PixelConverter::IccCmykToWorking { decoder, target },
            cmyk_swatch_decoder: Some(swatch_decoder),
            gray_swatch_decoder: None,
        })
    }

    fn plan_lab(depth: u16) -> Result<Self, PsdImportError> {
        let sample_depth = match depth {
            8 => SampleDepth::U8,
            16 => SampleDepth::U16,
            other => return Err(PsdImportError::UnsupportedDepth(other)),
        };
        let target = RgbSpace::ProPhoto;
        let xyz_to_prophoto = rgb::inverse(target.to_xyz());
        Ok(Self {
            document_color: DocumentColor {
                space: target,
                depth: sample_depth,
            },
            blend_space: BlendSpace::Perceptual,
            layer_color_mode: LayerColorMode::FullColor,
            source_mode: ColorMode::Lab,
            source_depth: depth,
            conversion_report: Some(("Lab".into(), target.name().into())),
            hdr_lut_profile_approximated: None,
            flattened_mode_label: None,
            converter: PixelConverter::LabToProPhoto { xyz_to_prophoto },
            cmyk_swatch_decoder: None,
            gray_swatch_decoder: None,
        })
    }

    pub fn descriptor_color(&self, desc: &Descriptor) -> Option<RgbColor> {
        if desc.get("redFloat").is_some()
            && desc.get("greenFloat").is_some()
            && desc.get("blueFloat").is_some()
        {
            let r = desc.get_number("redFloat")? as f32;
            let g = desc.get_number("greenFloat")? as f32;
            let b = desc.get_number("blueFloat")? as f32;
            return self.convert_source_rgb_swatch([r, g, b]);
        }
        if desc.class_id.is("RGBC")
            || (desc.get("Rd  ").is_some()
                && desc.get("Grn ").is_some()
                && desc.get("Bl  ").is_some())
        {
            let r = (desc.get_number("Rd  ")? / 255.0) as f32;
            let g = (desc.get_number("Grn ")? / 255.0) as f32;
            let b = (desc.get_number("Bl  ")? / 255.0) as f32;
            return self.convert_source_rgb_swatch([r, g, b]);
        }
        if desc.class_id.is("Grsc") || desc.get("Gry ").is_some() {
            let k = (desc.get_number("Gry ")? / 100.0).clamp(0.0, 1.0);
            let g = (1.0 - k) as f32;
            return self.convert_gray_swatch(g);
        }
        if desc.class_id.is("CMYC")
            || (desc.get("Cyn ").is_some()
                && desc.get("Mgnt").is_some()
                && desc.get("Ylw ").is_some()
                && desc.get("Blck").is_some())
        {
            let c = (desc.get_number("Cyn ")? / 100.0).clamp(0.0, 1.0);
            let m = (desc.get_number("Mgnt")? / 100.0).clamp(0.0, 1.0);
            let y = (desc.get_number("Ylw ")? / 100.0).clamp(0.0, 1.0);
            let k = (desc.get_number("Blck")? / 100.0).clamp(0.0, 1.0);
            return self.convert_cmyk_swatch([c, m, y, k]);
        }
        if desc.class_id.is("LbCl")
            || (desc.get("Lmnc").is_some()
                && desc.get("A   ").is_some()
                && desc.get("B   ").is_some())
        {
            let l = desc.get_number("Lmnc")?;
            let a = desc.get_number("A   ")?;
            let b = desc.get_number("B   ")?;
            return self.convert_lab_swatch([l, a, b]);
        }
        if desc.class_id.is("HSBC")
            || (desc.get("H   ").is_some()
                && desc.get("Strt").is_some()
                && desc.get("Brgh").is_some())
        {
            let h = descriptor_angle_or_number(desc, "H   ")?.rem_euclid(360.0);
            let s = (desc.get_number("Strt")? / 100.0).clamp(0.0, 1.0);
            let v = (desc.get_number("Brgh")? / 100.0).clamp(0.0, 1.0);
            return self.convert_hsb_swatch(h, s, v);
        }
        None
    }

    pub fn convert_source_rgb_swatch(&self, rgb_encoded: [f32; 3]) -> Option<RgbColor> {
        let target = self.document_color.space;
        if rgb_encoded.iter().any(|v| !v.is_finite()) {
            return None;
        }
        if self.document_color.depth.is_float() {
            if let PixelConverter::FloatMatrix { matrix } = &self.converter {
                let lin = rgb::apply(
                    *matrix,
                    [
                        f64::from(rgb_encoded[0]),
                        f64::from(rgb_encoded[1]),
                        f64::from(rgb_encoded[2]),
                    ],
                );
                let enc = [
                    target.encode(lin[0].max(0.0)).clamp(0.0, 1.0) as f32,
                    target.encode(lin[1].max(0.0)).clamp(0.0, 1.0) as f32,
                    target.encode(lin[2].max(0.0)).clamp(0.0, 1.0) as f32,
                    1.0,
                ];
                return RgbColor::new(target, enc).ok();
            }
            let clamped = rgb_encoded.map(|v| v.clamp(0.0, 1.0));
            return RgbColor::new(target, [clamped[0], clamped[1], clamped[2], 1.0]).ok();
        }
        if let PixelConverter::IccRgbToWorking { decoder, target } = &self.converter {
            let mut linear = [[0.0f32; 4]; 1];
            let ok = match self.document_color.depth {
                SampleDepth::U8 => {
                    let px = [
                        (rgb_encoded[0].clamp(0.0, 1.0) * 255.0).round() as u8,
                        (rgb_encoded[1].clamp(0.0, 1.0) * 255.0).round() as u8,
                        (rgb_encoded[2].clamp(0.0, 1.0) * 255.0).round() as u8,
                        255,
                    ];
                    decoder.decode_pixels(&px, &mut linear).is_ok()
                }
                SampleDepth::U16 => {
                    let mut bytes = [0u8; 8];
                    for i in 0..3 {
                        let q = (rgb_encoded[i].clamp(0.0, 1.0) * 65535.0).round() as u16;
                        bytes[i * 2..i * 2 + 2].copy_from_slice(&q.to_le_bytes());
                    }
                    bytes[6..8].copy_from_slice(&u16::MAX.to_le_bytes());
                    decoder.decode_pixels(&bytes, &mut linear).is_ok()
                }
                _ => false,
            };
            if ok {
                let encoded = [
                    target.encode(f64::from(linear[0][0])).clamp(0.0, 1.0) as f32,
                    target.encode(f64::from(linear[0][1])).clamp(0.0, 1.0) as f32,
                    target.encode(f64::from(linear[0][2])).clamp(0.0, 1.0) as f32,
                    1.0,
                ];
                return RgbColor::new(*target, encoded).ok();
            }
        }
        let clamped = rgb_encoded.map(|v| v.clamp(0.0, 1.0));
        RgbColor::new(target, [clamped[0], clamped[1], clamped[2], 1.0]).ok()
    }

    pub fn convert_gray_swatch(&self, gray_0_to_1: f32) -> Option<RgbColor> {
        let target = self.document_color.space;
        if !gray_0_to_1.is_finite() {
            return None;
        }
        let clamped = gray_0_to_1.clamp(0.0, 1.0);
        if let Some(decoder) = &self.gray_swatch_decoder {
            let q = (f64::from(clamped) * 65535.0).round().clamp(0.0, 65535.0) as u16;
            let bytes = q.to_le_bytes();
            let mut linear = [[0.0f32; 4]; 1];
            if decoder.decode_pixels(&bytes, &mut linear).is_ok() {
                let g = target.encode(f64::from(linear[0][0])).clamp(0.0, 1.0) as f32;
                return RgbColor::new(target, [g, g, g, 1.0]).ok();
            }
        }
        if self.document_color.depth.is_float() {
            let g = target.encode(f64::from(clamped)).clamp(0.0, 1.0) as f32;
            return RgbColor::new(target, [g, g, g, 1.0]).ok();
        }
        RgbColor::new(target, [clamped, clamped, clamped, 1.0]).ok()
    }

    pub fn convert_cmyk_swatch(&self, cmyk: [f64; 4]) -> Option<RgbColor> {
        let target = self.document_color.space;
        let [c, m, y, k] = cmyk.map(|v| v.clamp(0.0, 1.0));
        if let Some(decoder) = &self.cmyk_swatch_decoder {
            let mut bytes = [0u8; 8];
            for (i, v) in [c, m, y, k].into_iter().enumerate() {
                let q = (v * 65535.0).round().clamp(0.0, 65535.0) as u16;
                bytes[i * 2..i * 2 + 2].copy_from_slice(&q.to_le_bytes());
            }
            let mut linear = [[0.0f32; 4]; 1];
            if decoder.decode_pixels(&bytes, &mut linear).is_ok() {
                let encoded = [
                    target.encode(f64::from(linear[0][0])).clamp(0.0, 1.0) as f32,
                    target.encode(f64::from(linear[0][1])).clamp(0.0, 1.0) as f32,
                    target.encode(f64::from(linear[0][2])).clamp(0.0, 1.0) as f32,
                    1.0,
                ];
                return RgbColor::new(target, encoded).ok();
            }
        }
        let r = ((1.0 - c) * (1.0 - k)) as f32;
        let g = ((1.0 - m) * (1.0 - k)) as f32;
        let b = ((1.0 - y) * (1.0 - k)) as f32;
        RgbColor::new(target, [r, g, b, 1.0]).ok()
    }

    pub fn convert_lab_swatch(&self, lab_color: [f64; 3]) -> Option<RgbColor> {
        let target = self.document_color.space;
        if lab_color.iter().any(|v| !v.is_finite()) {
            return None;
        }
        let xyz = lab::lab_to_xyz(lab_color);
        let linear_pp = rgb::apply(rgb::inverse(RgbSpace::ProPhoto.to_xyz()), xyz);
        let linear_target = rgb::apply(RgbSpace::ProPhoto.linear_transform(target), linear_pp);
        let encoded = [
            target.encode(linear_target[0].max(0.0)).clamp(0.0, 1.0) as f32,
            target.encode(linear_target[1].max(0.0)).clamp(0.0, 1.0) as f32,
            target.encode(linear_target[2].max(0.0)).clamp(0.0, 1.0) as f32,
            1.0,
        ];
        RgbColor::new(target, encoded).ok()
    }

    pub fn convert_hsb_swatch(&self, h: f64, s: f64, v: f64) -> Option<RgbColor> {
        let rgb = hsb_to_rgb(h.rem_euclid(360.0), s.clamp(0.0, 1.0), v.clamp(0.0, 1.0));
        self.convert_source_rgb_swatch(rgb)
    }

    pub fn convert_lab_u8_to_prophoto_u8(&self, l: u8, a: u8, b: u8) -> [u8; 3] {
        let l_star = f64::from(l) * (100.0 / 255.0);
        let a_star = f64::from(a) - 128.0;
        let b_star = f64::from(b) - 128.0;
        let encoded = self.lab_to_prophoto_encoded([l_star, a_star, b_star]);
        encoded.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
    }

    pub fn convert_lab_u8_matted_to_prophoto_u8(
        &self,
        l: u8,
        a: u8,
        b: u8,
        alpha: u8,
        unmatte_white: bool,
    ) -> [u8; 3] {
        if !unmatte_white || alpha == 255 {
            return self.convert_lab_u8_to_prophoto_u8(l, a, b);
        }
        if alpha == 0 {
            return [0, 0, 0];
        }
        let af = f64::from(alpha) / 255.0;
        let l_m = f64::from(l) * (100.0 / 255.0);
        let a_m = f64::from(a) - 128.0;
        let b_m = f64::from(b) - 128.0;
        let l_star = ((l_m - 100.0 * (1.0 - af)) / af).clamp(0.0, 100.0);
        let a_star = (a_m / af).clamp(-128.0, 127.0);
        let b_star = (b_m / af).clamp(-128.0, 127.0);
        let encoded = self.lab_to_prophoto_encoded([l_star, a_star, b_star]);
        encoded.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
    }

    pub fn convert_lab_u16_to_prophoto_u16(&self, l: u16, a: u16, b: u16) -> [u16; 3] {
        let l_star = f64::from(l) * (100.0 / 65535.0);
        let a_star = (f64::from(a) / LAB16_CHROMA_MAX) * 255.0 - 128.0;
        let b_star = (f64::from(b) / LAB16_CHROMA_MAX) * 255.0 - 128.0;
        let encoded = self.lab_to_prophoto_encoded([l_star, a_star, b_star]);
        encoded.map(|v| (v.clamp(0.0, 1.0) * 65535.0).round() as u16)
    }

    pub fn convert_lab_u16_matted_to_prophoto_u16(
        &self,
        l: u16,
        a: u16,
        b: u16,
        alpha: u16,
        unmatte_white: bool,
    ) -> [u16; 3] {
        if !unmatte_white || alpha == u16::MAX {
            return self.convert_lab_u16_to_prophoto_u16(l, a, b);
        }
        if alpha == 0 {
            return [0, 0, 0];
        }
        let af = f64::from(alpha) / 65535.0;
        let l_m = f64::from(l) * (100.0 / 65535.0);
        let a_m = (f64::from(a) / LAB16_CHROMA_MAX) * 255.0 - 128.0;
        let b_m = (f64::from(b) / LAB16_CHROMA_MAX) * 255.0 - 128.0;
        let l_star = ((l_m - 100.0 * (1.0 - af)) / af).clamp(0.0, 100.0);
        let a_star = (a_m / af).clamp(-128.0, 127.0);
        let b_star = (b_m / af).clamp(-128.0, 127.0);
        let encoded = self.lab_to_prophoto_encoded([l_star, a_star, b_star]);
        encoded.map(|v| (v.clamp(0.0, 1.0) * 65535.0).round() as u16)
    }

    fn lab_to_prophoto_encoded(&self, lab_color: [f64; 3]) -> [f64; 3] {
        let matrix = match self.converter {
            PixelConverter::LabToProPhoto { xyz_to_prophoto } => xyz_to_prophoto,
            _ => rgb::inverse(RgbSpace::ProPhoto.to_xyz()),
        };
        let xyz = lab::lab_to_xyz(lab_color);
        let linear = rgb::apply(matrix, xyz);
        linear.map(|v| RgbSpace::ProPhoto.encode(v.max(0.0)))
    }
}

fn icc_matches_builtin_rgb(
    decoder: &WorkingDecoder,
    space: RgbSpace,
) -> Result<bool, PsdImportError> {
    let mut input = Vec::with_capacity(68 * 6);
    let mut expected = Vec::with_capacity(68);
    for step in 0..=16u32 {
        let t = f64::from(step) / 16.0;
        let q = (t * 65535.0).round() as u16;
        let lin = space.decode(t);
        for mask in [[q, q, q], [q, 0, 0], [0, q, 0], [0, 0, q]] {
            for sample in mask {
                input.extend_from_slice(&sample.to_le_bytes());
            }
            expected.push([
                if mask[0] > 0 { lin } else { 0.0 },
                if mask[1] > 0 { lin } else { 0.0 },
                if mask[2] > 0 { lin } else { 0.0 },
            ]);
        }
    }
    let mut actual = vec![[0.0f32; 4]; expected.len()];
    decoder
        .decode_pixels(&input, &mut actual)
        .map_err(PsdImportError::UnsupportedColorProfile)?;
    for (act, exp) in actual.iter().zip(&expected) {
        for c in 0..3 {
            if (f64::from(act[c]) - exp[c]).abs() > BUILTIN_MATCH_TOLERANCE {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn icc_matches_builtin_gray(
    decoder: &WorkingDecoder,
    space: RgbSpace,
) -> Result<bool, PsdImportError> {
    let mut input = Vec::with_capacity(17 * 2);
    let mut expected = Vec::with_capacity(17);
    for step in 0..=16u32 {
        let t = f64::from(step) / 16.0;
        let q = (t * 65535.0).round() as u16;
        input.extend_from_slice(&q.to_le_bytes());
        expected.push(space.decode(t));
    }
    let mut actual = vec![[0.0f32; 4]; expected.len()];
    decoder
        .decode_pixels(&input, &mut actual)
        .map_err(PsdImportError::UnsupportedColorProfile)?;
    for (act, &exp) in actual.iter().zip(&expected) {
        for &comp in act.iter().take(3) {
            if (f64::from(comp) - exp).abs() > BUILTIN_MATCH_TOLERANCE {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn probe_validated_linear_matrix(
    decoder: &WorkingDecoder,
) -> Result<rgb::Matrix3, PsdImportError> {
    let hi = u16::MAX;
    let mid = 32768u16;
    let qtr = 16384u16;
    let tqt = 49152u16;
    let probes: [[u16; 3]; 17] = [
        [0, 0, 0],
        [hi, 0, 0],
        [0, hi, 0],
        [0, 0, hi],
        [hi, hi, 0],
        [hi, 0, hi],
        [0, hi, hi],
        [hi, hi, hi],
        [mid, 0, 0],
        [0, mid, 0],
        [0, 0, mid],
        [mid, mid, mid],
        [qtr, 0, 0],
        [0, qtr, 0],
        [0, 0, qtr],
        [0, tqt, 0],
        [qtr, tqt, mid],
    ];
    let mut input = Vec::with_capacity(probes.len() * 6);
    for px in probes {
        for sample in px {
            input.extend_from_slice(&sample.to_le_bytes());
        }
    }
    let mut out = vec![[0.0f32; 4]; probes.len()];
    decoder
        .decode_pixels(&input, &mut out)
        .map_err(PsdImportError::UnsupportedColorProfile)?;

    let black = out[0];
    if (0..3).any(|c| f64::from(black[c]).abs() > MATRIX_LINEARITY_TOLERANCE) {
        return Err(PsdImportError::UnsupportedColorProfile(
            "32-bit HDR profile has a non-zero black point".into(),
        ));
    }

    let matrix: rgb::Matrix3 = [
        [f64::from(out[1][0]), f64::from(out[2][0]), f64::from(out[3][0])],
        [f64::from(out[1][1]), f64::from(out[2][1]), f64::from(out[3][1])],
        [f64::from(out[1][2]), f64::from(out[2][2]), f64::from(out[3][2])],
    ];
    let inv = rgb::inverse(matrix);
    if inv.iter().flatten().any(|v| !v.is_finite()) {
        return Err(PsdImportError::UnsupportedColorProfile(
            "32-bit HDR profile primaries are singular".into(),
        ));
    }

    for (idx, weights) in [
        (4usize, [1.0, 1.0, 0.0]),
        (5, [1.0, 0.0, 1.0]),
        (6, [0.0, 1.0, 1.0]),
        (7, [1.0, 1.0, 1.0]),
    ] {
        let predicted = rgb::apply(matrix, weights);
        for c in 0..3 {
            if (f64::from(out[idx][c]) - predicted[c]).abs() > MATRIX_LINEARITY_TOLERANCE {
                return Err(PsdImportError::UnsupportedColorProfile(
                    "32-bit HDR profile is nonlinear or LUT-based".into(),
                ));
            }
        }
    }

    let to_primary_coords = |px: [f32; 4]| {
        rgb::apply(inv, [f64::from(px[0]), f64::from(px[1]), f64::from(px[2])])
    };

    let mut trc_mid = [0.0f64; 3];
    for ch in 0..3 {
        let coords = to_primary_coords(out[8 + ch]);
        trc_mid[ch] = coords[ch];
        for (other, &val) in coords.iter().enumerate() {
            if other != ch && val.abs() > MATRIX_LINEARITY_TOLERANCE {
                return Err(PsdImportError::UnsupportedColorProfile(
                    "32-bit HDR profile has cross-channel nonlinearity".into(),
                ));
            }
        }
    }
    let mid_gray = rgb::apply(matrix, trc_mid);
    for c in 0..3 {
        if (f64::from(out[11][c]) - mid_gray[c]).abs() > MATRIX_LINEARITY_TOLERANCE {
            return Err(PsdImportError::UnsupportedColorProfile(
                "32-bit HDR profile is not additive".into(),
            ));
        }
    }

    let qtr_r = to_primary_coords(out[12]);
    let tqt_g = to_primary_coords(out[15]);
    if qtr_r[1].abs() > MATRIX_LINEARITY_TOLERANCE
        || qtr_r[2].abs() > MATRIX_LINEARITY_TOLERANCE
        || tqt_g[0].abs() > MATRIX_LINEARITY_TOLERANCE
        || tqt_g[2].abs() > MATRIX_LINEARITY_TOLERANCE
    {
        return Err(PsdImportError::UnsupportedColorProfile(
            "32-bit HDR profile has cross-channel LUT distortion".into(),
        ));
    }
    let qtr_g = to_primary_coords(out[13]);
    let qtr_b = to_primary_coords(out[14]);
    if qtr_g[0].abs() > MATRIX_LINEARITY_TOLERANCE
        || qtr_g[2].abs() > MATRIX_LINEARITY_TOLERANCE
        || qtr_b[0].abs() > MATRIX_LINEARITY_TOLERANCE
        || qtr_b[1].abs() > MATRIX_LINEARITY_TOLERANCE
    {
        return Err(PsdImportError::UnsupportedColorProfile(
            "32-bit HDR profile has cross-channel LUT distortion".into(),
        ));
    }

    let mixed_pred = rgb::apply(matrix, [qtr_r[0], tqt_g[1], trc_mid[2]]);
    let mixed_actual = out[16];
    let mixed_coords = to_primary_coords(mixed_actual);
    if (mixed_coords[0] - qtr_r[0]).abs() > MATRIX_LINEARITY_TOLERANCE
        || (mixed_coords[1] - tqt_g[1]).abs() > MATRIX_LINEARITY_TOLERANCE
        || (mixed_coords[2] - trc_mid[2]).abs() > MATRIX_LINEARITY_TOLERANCE
        || (0..3).any(|c| (f64::from(mixed_actual[c]) - mixed_pred[c]).abs() > MATRIX_LINEARITY_TOLERANCE)
    {
        return Err(PsdImportError::UnsupportedColorProfile(
            "32-bit HDR profile is not separable into linear primaries".into(),
        ));
    }

    Ok(matrix)
}

fn has_icc_lut_tag(bytes: &[u8]) -> bool {
    if bytes.len() < 132 {
        return false;
    }
    let count = u32::from_be_bytes([bytes[128], bytes[129], bytes[130], bytes[131]]) as usize;
    let max_entries = (bytes.len() - 132) / 12;
    for i in 0..count.min(max_entries) {
        let off = 132 + i * 12;
        let tag = &bytes[off..off + 4];
        if matches!(tag, b"A2B0" | b"A2B1" | b"A2B2") {
            return true;
        }
    }
    false
}

fn descriptor_angle_or_number(desc: &Descriptor, key: &str) -> Option<f64> {
    match desc.get(key)? {
        DescriptorValue::UnitFloat { value, .. } | DescriptorValue::Double(value) => Some(*value),
        DescriptorValue::Integer(v) => Some(f64::from(*v)),
        DescriptorValue::LargeInteger(v) => Some(*v as f64),
        _ => None,
    }
}

fn hsb_to_rgb(h: f64, s: f64, v: f64) -> [f32; 3] {
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    [(r + m) as f32, (g + m) as f32, (b + m) as f32]
}
