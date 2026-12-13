use crate::report::SubstitutedBlend;
use layer_core::LayerBlend;
use psd_format::{BlendMode, ColorMode, PsdFile, SectionType, resources::ids as res_ids};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlendClassification {
    Exact(LayerBlend),
    PassThrough,
    Substituted { fallback: LayerBlend, original: SubstitutedBlend },
}

pub fn linear_dodge_blend(file: &PsdFile) -> LayerBlend {
    let paint_tool_sai = file.resource(res_ids::VERSION_INFO).is_none()
        && file
            .resource(res_ids::EXIF)
            .and_then(|exif| layer_color::photo::exif_software(&exif.data))
            .is_some_and(|software| software.starts_with("PaintTool SAI"));
    if paint_tool_sai { LayerBlend::AddGlow } else { LayerBlend::Add }
}

pub fn classify_blend_mode(mode: BlendMode, linear_dodge: LayerBlend) -> BlendClassification {
    match mode {
        BlendMode::PassThrough => BlendClassification::PassThrough,
        BlendMode::Normal => BlendClassification::Exact(LayerBlend::Normal),
        BlendMode::Dissolve => BlendClassification::Substituted {
            fallback: LayerBlend::Normal,
            original: SubstitutedBlend::Dissolve,
        },
        BlendMode::Darken => BlendClassification::Exact(LayerBlend::Darken),
        BlendMode::Multiply => BlendClassification::Exact(LayerBlend::Multiply),
        BlendMode::ColorBurn => BlendClassification::Exact(LayerBlend::ColorBurn),
        BlendMode::LinearBurn => BlendClassification::Exact(LayerBlend::LinearBurn),
        BlendMode::DarkerColor => BlendClassification::Substituted {
            fallback: LayerBlend::Darken,
            original: SubstitutedBlend::DarkerColor,
        },
        BlendMode::Lighten => BlendClassification::Exact(LayerBlend::Lighten),
        BlendMode::Screen => BlendClassification::Exact(LayerBlend::Screen),
        BlendMode::ColorDodge => BlendClassification::Exact(LayerBlend::ColorDodge),
        BlendMode::LinearDodge => BlendClassification::Exact(linear_dodge),
        BlendMode::LighterColor => BlendClassification::Substituted {
            fallback: LayerBlend::Lighten,
            original: SubstitutedBlend::LighterColor,
        },
        BlendMode::Overlay => BlendClassification::Exact(LayerBlend::Overlay),
        BlendMode::SoftLight => BlendClassification::Exact(LayerBlend::SoftLight),
        BlendMode::HardLight => BlendClassification::Exact(LayerBlend::HardLight),
        BlendMode::VividLight => BlendClassification::Exact(LayerBlend::VividLight),
        BlendMode::LinearLight => BlendClassification::Exact(LayerBlend::LinearLight),
        BlendMode::PinLight => BlendClassification::Exact(LayerBlend::PinLight),
        BlendMode::HardMix => BlendClassification::Exact(LayerBlend::HardMix),
        BlendMode::Difference => BlendClassification::Exact(LayerBlend::Difference),
        BlendMode::Exclusion => BlendClassification::Exact(LayerBlend::Exclusion),
        BlendMode::Subtract => BlendClassification::Exact(LayerBlend::Subtract),
        BlendMode::Divide => BlendClassification::Exact(LayerBlend::Divide),
        BlendMode::Hue => BlendClassification::Exact(LayerBlend::Hue),
        BlendMode::Saturation => BlendClassification::Exact(LayerBlend::Saturation),
        BlendMode::Color => BlendClassification::Exact(LayerBlend::Color),
        BlendMode::Luminosity => BlendClassification::Exact(LayerBlend::Luminosity),
        BlendMode::Unknown(_) => BlendClassification::Substituted {
            fallback: LayerBlend::Normal,
            original: SubstitutedBlend::Unknown,
        },
    }
}

pub fn is_special_fill_opacity_blend(blend: LayerBlend) -> bool {
    match blend {
        LayerBlend::ColorBurn
        | LayerBlend::LinearBurn
        | LayerBlend::ColorDodge
        | LayerBlend::Add
        | LayerBlend::VividLight
        | LayerBlend::LinearLight
        | LayerBlend::HardMix
        | LayerBlend::Difference => true,
        LayerBlend::Normal
        | LayerBlend::Multiply
        | LayerBlend::Screen
        | LayerBlend::Overlay
        | LayerBlend::SoftLight
        | LayerBlend::Color
        | LayerBlend::Darken
        | LayerBlend::Lighten
        | LayerBlend::HardLight
        | LayerBlend::PinLight
        | LayerBlend::Exclusion
        | LayerBlend::Subtract
        | LayerBlend::Divide
        | LayerBlend::Hue
        | LayerBlend::Saturation
        | LayerBlend::Luminosity
        | LayerBlend::PassThrough
        | LayerBlend::AddGlow
        | LayerBlend::GlowDodge => false,
    }
}

pub fn blend_display_name(blend: LayerBlend) -> &'static str {
    match blend {
        LayerBlend::Normal => "Normal",
        LayerBlend::Multiply => "Multiply",
        LayerBlend::Screen => "Screen",
        LayerBlend::Add => "Linear Dodge (Add)",
        LayerBlend::Overlay => "Overlay",
        LayerBlend::SoftLight => "Soft Light",
        LayerBlend::Color => "Color",
        LayerBlend::Darken => "Darken",
        LayerBlend::Lighten => "Lighten",
        LayerBlend::ColorBurn => "Color Burn",
        LayerBlend::LinearBurn => "Linear Burn",
        LayerBlend::ColorDodge => "Color Dodge",
        LayerBlend::HardLight => "Hard Light",
        LayerBlend::VividLight => "Vivid Light",
        LayerBlend::LinearLight => "Linear Light",
        LayerBlend::PinLight => "Pin Light",
        LayerBlend::HardMix => "Hard Mix",
        LayerBlend::Difference => "Difference",
        LayerBlend::Exclusion => "Exclusion",
        LayerBlend::Subtract => "Subtract",
        LayerBlend::Divide => "Divide",
        LayerBlend::Hue => "Hue",
        LayerBlend::Saturation => "Saturation",
        LayerBlend::Luminosity => "Luminosity",
        LayerBlend::PassThrough => "Pass Through",
        LayerBlend::AddGlow => "Add (Glow)",
        LayerBlend::GlowDodge => "Glow Dodge",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorModeClassification {
    NativeRgb,
    NativeGray,
    ConvertCmyk,
    ConvertLab,
    FlattenedComposite(&'static str),
    Unsupported(u16),
}

pub fn classify_color_mode(mode: ColorMode) -> ColorModeClassification {
    match mode {
        ColorMode::Rgb => ColorModeClassification::NativeRgb,
        ColorMode::Grayscale => ColorModeClassification::NativeGray,
        ColorMode::Cmyk => ColorModeClassification::ConvertCmyk,
        ColorMode::Lab => ColorModeClassification::ConvertLab,
        ColorMode::Bitmap => ColorModeClassification::FlattenedComposite("Bitmap"),
        ColorMode::Indexed => ColorModeClassification::FlattenedComposite("Indexed"),
        ColorMode::Duotone => ColorModeClassification::FlattenedComposite("Duotone"),
        ColorMode::Multichannel => ColorModeClassification::FlattenedComposite("Multichannel"),
        ColorMode::Unknown(code) => ColorModeClassification::Unsupported(code),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectionClassification {
    Layer,
    OpenGroup,
    ClosedGroup,
    GroupBoundary,
    Unknown(u32),
}

pub fn classify_section_type(kind: SectionType) -> SectionClassification {
    match kind {
        SectionType::Other => SectionClassification::Layer,
        SectionType::OpenFolder => SectionClassification::OpenGroup,
        SectionType::ClosedFolder => SectionClassification::ClosedGroup,
        SectionType::BoundingDivider => SectionClassification::GroupBoundary,
        SectionType::Unknown(code) => SectionClassification::Unknown(code),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerBlockKind {
    Structural,
    ColorLabel,
    AdvancedBlending,
    LayerEffects,
    Adjustment,
    Fill,
    Vector,
    Text,
    SmartObject,
    Artboard,
    ThreeD,
    Video,
    Frame,
    LinkedLayer,
    FilterMaskMetadata,
    MetadataNonVisual,
    Unknown,
}

pub fn classify_layer_block(key: &[u8; 4]) -> LayerBlockKind {
    match key {
        b"lsct" | b"lsdk" | b"luni" | b"lyid" | b"lnsr" | b"iOpa" | b"lspf" | b"fxrp" => {
            LayerBlockKind::Structural
        }
        b"lclr" => LayerBlockKind::ColorLabel,
        b"clbl" | b"infx" | b"knko" | b"tsly" | b"lmgm" | b"vmgm" | b"brst" => {
            LayerBlockKind::AdvancedBlending
        }
        b"lfx2" | b"lfxs" | b"lmfx" | b"lrFX" => LayerBlockKind::LayerEffects,
        b"levl" | b"curv" | b"brit" | b"CgEd" | b"expA" | b"vibA" | b"hue2" | b"hue "
        | b"blnc" | b"blwh" | b"phfl" | b"mixr" | b"clrL" | b"nvrt" | b"post" | b"thrs"
        | b"grdm" | b"selc" => LayerBlockKind::Adjustment,
        b"SoCo" | b"GdFl" | b"PtFl" => LayerBlockKind::Fill,
        b"vmsk" | b"vsms" | b"vscg" | b"vstk" | b"vogk" => LayerBlockKind::Vector,
        b"TySh" | b"tySh" => LayerBlockKind::Text,
        b"SoLd" | b"SoLE" | b"PlLd" | b"plLd" => LayerBlockKind::SmartObject,
        b"artb" | b"artd" | b"abdd" => LayerBlockKind::Artboard,
        b"PxSc" | b"PxSD" | b"l3d " | b"3dLy" | b"M3D " => LayerBlockKind::ThreeD,
        b"vdeo" | b"anFX" | b"mlst" => LayerBlockKind::Video,
        b"frgb" | b"pcFr" | b"pcFc" => LayerBlockKind::Frame,
        b"lnk2" | b"lnk3" | b"lnkD" | b"lnkE" => LayerBlockKind::LinkedLayer,
        b"FMsk" | b"LMsk" | b"FEid" | b"FXid" | b"FELS" => LayerBlockKind::FilterMaskMetadata,
        b"shmd" | b"shpa" | b"cinf" | b"extd" | b"extn" | b"sn2P" | b"CAI " | b"GenI"
        | b"OCIO" | b"lyvr" | b"lrcr" | b"tsla" | b"pths" | b"Pths" | b"MlrL" | b"meSa" => {
            LayerBlockKind::MetadataNonVisual
        }
        _ => LayerBlockKind::Unknown,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlobalBlockKind {
    LayerPayload,
    MergedTransparency,
    FilterEffects,
    TextEngine,
    LinkedFiles,
    Patterns,
    Annotations,
    ArtboardGlobal,
    Timeline,
    MetadataNonVisual,
    Unknown,
}

pub fn classify_global_block(key: &[u8; 4]) -> GlobalBlockKind {
    match key {
        b"Layr" | b"Lr16" | b"Lr32" => GlobalBlockKind::LayerPayload,
        b"Mtrn" | b"MTrn" | b"Mt16" | b"Mt32" => GlobalBlockKind::MergedTransparency,
        b"FEid" | b"FXid" | b"FELS" => GlobalBlockKind::FilterEffects,
        b"Txt2" => GlobalBlockKind::TextEngine,
        b"lnk2" | b"lnk3" | b"lnkD" | b"lnkE" => GlobalBlockKind::LinkedFiles,
        b"Patt" | b"Pat2" | b"Pat3" => GlobalBlockKind::Patterns,
        b"Anno" => GlobalBlockKind::Annotations,
        b"artd" | b"abdd" => GlobalBlockKind::ArtboardGlobal,
        b"anFX" | b"mlst" => GlobalBlockKind::Timeline,
        b"FMsk" | b"LMsk" | b"Alph" | b"extd" | b"extn" | b"cinf" | b"pths" | b"Pths"
        | b"OCIO" | b"PxSD" | b"CAI " | b"GenI" | b"shmd" | b"meSa" | b"MlrL" | b"lrFX" => {
            GlobalBlockKind::MetadataNonVisual
        }
        _ => GlobalBlockKind::Unknown,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceKind {
    Resolution,
    AlphaNames,
    DisplayInfo,
    Iptc,
    Guides,
    IccProfile,
    TransparencyIndex,
    VersionInfo,
    Exif,
    Xmp,
    LayerComps,
    Paths,
    Slices,
    ColorSamplers,
    Timeline,
    NonVisual,
    Unknown,
}

pub fn classify_resource(id: u16) -> ResourceKind {
    match id {
        1005 => ResourceKind::Resolution,
        1006 | 1045 => ResourceKind::AlphaNames,
        1007 | 1053 | 1067 | 1077 => ResourceKind::DisplayInfo,
        1028 => ResourceKind::Iptc,
        1032 | 1092 | 1097 => ResourceKind::Guides,
        1039 => ResourceKind::IccProfile,
        1047 => ResourceKind::TransparencyIndex,
        1057 => ResourceKind::VersionInfo,
        1058 | 1059 => ResourceKind::Exif,
        1060 => ResourceKind::Xmp,
        1065 => ResourceKind::LayerComps,
        1025 | 2000..=2997 | 2999 => ResourceKind::Paths,
        1050 => ResourceKind::Slices,
        1038 | 1073 => ResourceKind::ColorSamplers,
        1075 => ResourceKind::Timeline,
        1000..=1004
        | 1008..=1024
        | 1026
        | 1027
        | 1029..=1031
        | 1033..=1037
        | 1040..=1044
        | 1046
        | 1048
        | 1049
        | 1051
        | 1052
        | 1054..=1056
        | 1061..=1064
        | 1066
        | 1068..=1072
        | 1074
        | 1076
        | 1078..=1091
        | 1093..=1096
        | 1098..=1099
        | 3000..=4001
        | 7000..=7001
        | 8000
        | 10000 => ResourceKind::NonVisual,
        _ => ResourceKind::Unknown,
    }
}
