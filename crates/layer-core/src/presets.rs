use crate::{
    AssetId, BrushAccumulation, BrushBlendMode, BrushColorDynamics, BrushCombine, BrushContact, BrushCurve,
    BrushDeform, BrushExecution, BrushGrain, BrushMapping, BrushPath,
    BrushRendering, BrushSensor, BrushShape, BrushSnapshot, BrushTarget, BrushTip, BrushTransport,
    BrushWetMix, BlenderKind, BrushBlender, ColorMixSpace, LiquifyMode, WatercolorTip,
};
use crate::stamp_presets::{flow, images, pressure, size, smear, speed, tilt};
use crate::tip_masks::{SPRAY_DROP_01_TIP_ASSET, SPRAY_DROP_02_TIP_ASSET, SPRAY_DROP_03_TIP_ASSET, SPRAY_DROP_04_TIP_ASSET};
use std::sync::Arc;

pub const WATERCOLOR_TIP_TEXTURE_ASSET: &str = "builtin:brush-tip/watercolor-ragged-v1";
pub const ROUGH_BLOB_TIP_ASSET: &str = "builtin:brush-tip/rough-blob-v1";
pub const SPLATTER_TIP_ASSET: &str = "builtin:brush-tip/splatter-v1";
pub const BRISTLE_LINES_TIP_ASSET: &str = "builtin:brush-tip/bristle-lines-v1";
pub const NARROW_ELLIPSE_TIP_ASSET: &str = "builtin:brush-tip/narrow-ellipse-v1";
pub const LEAF_TIP_ASSET: &str = "builtin:brush-tip/leaf-v1";
pub const SCATTERED_DOTS_TIP_ASSET: &str = "builtin:brush-tip/scattered-dots-v1";
pub const WATERCOLOR_FIBER_PER_CHARACTER: f32 = 0.25;
const WATERCOLOR_STRENGTH_EXPONENT: f32 = 1.5;

pub fn watercolor_paint_amount(strength: f32) -> f32 {
    strength.powf(WATERCOLOR_STRENGTH_EXPONENT)
}

pub fn watercolor_strength(paint_amount: f32) -> f32 {
    paint_amount.powf(WATERCOLOR_STRENGTH_EXPONENT.recip())
}

/// Stable identifiers for the small built-in brush set exposed across FFI.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum DefaultBrushPreset {
    GPen = 1,
    Pencil = 2,
    Eraser = 3,
    Paintbrush = 4,
    Airbrush = 5,
    Chalk = 6,
    Marker = 7,
    Spray = 8,
    DualTexture = 9,
    Smudge = 10,
    WetRound = 11,
    LiquifyPush = 12,
    LiquifyTwirl = 13,
    MultiplyGlaze = 14,
    TexturedFlat = 15,
    DryScumble = 16,
    PastelBlock = 17,
    TransparentGlaze = 18,
    OpaqueGouache = 19,
    WatercolorWash = 20,
    WetWatercolor = 21,
    LoadedOil = 22,
    PaletteKnife = 23,
    NaturalBlender = 24,
    PointyPencil = 25,
    ShadingPencil = 26,
    Charcoal = 27,
    RoughGPen = 28,
    CalligraphyPen = 29,
    AntiquePen = 30,
    RealisticPen = 31,
    WetInk = 32,
    BlottyInk = 33,
    BrushedInk = 34,
    BristlePaintbrush = 35,
    LiquifyTwirlClockwise = 36,
    LiquifyPinch = 37,
    LiquifyExpand = 38,
    LiquifyCrystals = 39,
    CloneStamp = 40,
    HealingBrush = 41,
    SpotHealingBrush = 42,
    Crayon = 43,
    Monoline = 44,
    SoftBlender = 45,
    Blur = 46,
    BristleBlender = 47,
    GrainyBlender = 48,
    ScatterBlender = 49,
    PainterlyBlender = 50,
    CrystalBlender = 51,
    Marbling = 52,
    CombBlender = 53,
    DitherBlender = 55,
    BlendingKnife = 56,
    WetBlender = 57,
    ColorMixer = 58,
    MixingBrush = 59,
    Sharpen = 60,
    TextureBlender = 61,
    HueBlender = 62,
    LiquifyEdge = 63,
    LiquifyReconstruct = 64,
    BlendingStump = 65,
    Tissue = 66,
    WatercolorDetail = 67,
    WatercolorGlaze = 68,
    ClearWater = 69,
    FlatWash = 70,
    Mop = 71,
    Filbert = 72,
    Rigger = 73,
    Charger = 74,
    LiftingBrush = 75,
    DryBrush = 76,
    GrainPencil = 77,
    Woodless = 78,
    Mechanical = 79,
    ColorLead = 80,
    DeepCharcoal = 81,
    LightCharcoal = 82,
    MaruPen = 83,
    KaburaPen = 84,
    FountainPen = 85,
    Fude = 86,
    FlyingWhite = 87,
    InkWash = 88,
    Sketcher = 89,
    Chisel = 90,
    BulletTip = 91,
    BrushNib = 92,
    PaintMarker = 93,
    Smoky = 94,
    PowderPastel = 95,
    OilStick = 96,
    Scumble = 97,
    Bright = 98,
    SprayCan = 99,
    Spatter = 100,
    TexturedSmear = 101,
    CanvasSmear = 102,
    StreakySmear = 103,
    GouacheFlat = 104,
    AcrylicRound = 105,
    Scrub = 106,
    Spotter = 107,
    AllaPrima = 108,
    HogFlat = 109,
    Mongoose = 110,
    PaintingKnife = 111,
    InkSplash = 112,
    DryChiselMarker = 113,
    TeaGouacheWash = 114,
    CoffeeGouacheWash = 115,
    SoftLayeredGouache = 116,
    DoubleLoadedAcrylicFlat = 117,
    ScatteredGouache = 118,
    AcrylicFan = 119,
    BristleDab = 120,
    OilFineRound = 121,
    OilGlaze = 122,
    LeanOilWash = 123,
    HeavySplash = 124,
    FlicksFlecks = 125,
    SeaSponge = 126,
    ToothbrushSpray = 127,
    MistyGrain = 128,
    FloodedReedPen = 129,
    PermanentFineMarker = 130,
    PaintMarkerChisel = 131,
    SplitPickup = 132,
    CharcoalDust = 133,
    CharcoalPalmRub = 134,
    CharcoalPencil = 135,
    PastelPencil = 136,
    PastelStipple = 137,
    FineDaggerAirbrush = 138,
    BlottyInkFlooded = 139,
    Drafting4H = 140,
    BlockEraser = 141,
    KneadedEraser = 142,
    Chamois = 143,
    Scrape = 144,
    TornPaper = 145,
    PaperTowel = 146,
    Sumi = 147,
    WatercolorBlender = 148,
    WetSumi = 149,
    SplitEdgeSumi = 150,
    GrainySumi = 151,
    SplinterSumi = 152,
    SplayedSumi = 153,
    FadingWash = 154,
    SplitLiner = 155,
    BandedInk = 156,
    Halftone = 157,
    Flint = 158,
    CrumblingCharcoal = 159,
    Crosshatch = 160,
    Hatching = 161,
    PaintRoller = 162,
    Mistley = 163,
    Inkpen = 164,
    BlackboardChalk = 165,
    FlakySpray = 166,
    PavementChalk = 167,
    ParallelLines = 168,
    Worstead = 169,
    Leafield = 170,
    Rake = 171,
    BroadCharcoal = 172,
    PorousGouache = 173,
    GranulatingWash = 174,
    DraggedCharcoal = 175,
    CurlingSmoke = 176,
    WaterMarker = 177,
    DryScript = 178,
    WornHalftone = 179,
    DryFlat = 180,
    CharcoalVeil = 181,
    HardEraser = 201,
    SoftEraser = 202,
}

impl DefaultBrushPreset {
    pub const ALL: [Self; 182] = [
        Self::GPen, Self::Pencil, Self::Eraser, Self::BlockEraser, Self::HardEraser, Self::SoftEraser, Self::Paintbrush, Self::Airbrush, Self::Chalk, Self::Marker,
        Self::Spray, Self::DualTexture, Self::Smudge, Self::WetRound, Self::LiquifyPush, Self::LiquifyTwirl,
        Self::MultiplyGlaze, Self::TexturedFlat, Self::DryScumble, Self::PastelBlock, Self::TransparentGlaze,
        Self::OpaqueGouache, Self::WatercolorWash, Self::LoadedOil, Self::PaletteKnife,
        Self::NaturalBlender, Self::PointyPencil, Self::ShadingPencil, Self::Charcoal, Self::RoughGPen,
        Self::CalligraphyPen, Self::AntiquePen, Self::RealisticPen, Self::WetInk, Self::BlottyInk, Self::BrushedInk,
        Self::BristlePaintbrush, Self::LiquifyTwirlClockwise, Self::LiquifyPinch, Self::LiquifyExpand,
        Self::LiquifyCrystals, Self::CloneStamp, Self::HealingBrush, Self::SpotHealingBrush, Self::Crayon,
        Self::Monoline, Self::SoftBlender, Self::Blur, Self::BristleBlender, Self::GrainyBlender,
        Self::ScatterBlender, Self::PainterlyBlender, Self::CrystalBlender, Self::Marbling, Self::CombBlender,
        Self::DitherBlender, Self::BlendingKnife, Self::WetBlender, Self::ColorMixer,
        Self::MixingBrush, Self::Sharpen, Self::TextureBlender, Self::HueBlender,
        Self::LiquifyEdge, Self::LiquifyReconstruct, Self::BlendingStump, Self::Tissue,
        Self::Mop, Self::WatercolorDetail, Self::WetWatercolor, Self::FlatWash, Self::WatercolorGlaze,
        Self::DryBrush, Self::Rigger, Self::ClearWater, Self::LiftingBrush, Self::Filbert, Self::Charger,
        Self::GrainPencil, Self::Woodless, Self::Mechanical, Self::ColorLead, Self::DeepCharcoal, Self::LightCharcoal,
        Self::MaruPen, Self::KaburaPen, Self::FountainPen, Self::Fude, Self::FlyingWhite, Self::InkWash,
        Self::Sketcher, Self::Chisel, Self::BulletTip, Self::BrushNib, Self::PaintMarker, Self::Smoky,
        Self::PowderPastel, Self::OilStick, Self::Scumble, Self::Bright, Self::SprayCan, Self::Spatter,
        Self::TexturedSmear, Self::CanvasSmear, Self::StreakySmear, Self::GouacheFlat, Self::AcrylicRound,
        Self::Scrub, Self::Spotter, Self::AllaPrima, Self::HogFlat, Self::Mongoose, Self::PaintingKnife,
        Self::InkSplash, Self::DryChiselMarker, Self::TeaGouacheWash, Self::CoffeeGouacheWash, Self::SoftLayeredGouache,
        Self::DoubleLoadedAcrylicFlat, Self::ScatteredGouache, Self::AcrylicFan, Self::BristleDab, Self::OilFineRound,
        Self::OilGlaze, Self::LeanOilWash, Self::HeavySplash, Self::FlicksFlecks, Self::SeaSponge,
        Self::ToothbrushSpray, Self::MistyGrain, Self::FloodedReedPen, Self::PermanentFineMarker,
        Self::PaintMarkerChisel, Self::SplitPickup, Self::CharcoalDust, Self::CharcoalPalmRub, Self::CharcoalPencil,
        Self::PastelPencil, Self::PastelStipple, Self::FineDaggerAirbrush, Self::BlottyInkFlooded,
        Self::Drafting4H, Self::KneadedEraser, Self::Chamois, Self::Scrape, Self::TornPaper, Self::PaperTowel,
        Self::Sumi, Self::WatercolorBlender, Self::WetSumi, Self::SplitEdgeSumi, Self::GrainySumi, Self::SplinterSumi,
        Self::SplayedSumi, Self::FadingWash, Self::SplitLiner, Self::BandedInk,
        Self::Halftone, Self::Flint, Self::CrumblingCharcoal, Self::Crosshatch, Self::Hatching, Self::PaintRoller, Self::Mistley,
        Self::Inkpen, Self::BlackboardChalk, Self::FlakySpray, Self::PavementChalk, Self::ParallelLines,
        Self::Worstead, Self::Leafield, Self::Rake, Self::BroadCharcoal, Self::PorousGouache,
        Self::GranulatingWash, Self::DraggedCharcoal, Self::CurlingSmoke,
        Self::WaterMarker, Self::DryScript, Self::WornHalftone, Self::DryFlat, Self::CharcoalVeil,
    ];
}


/// Returns a complete immutable preset snapshot. Callers may override color,
/// diameter, and opacity before beginning a stroke.
pub fn default_brush(preset: DefaultBrushPreset) -> BrushSnapshot {
    let mut brush = match preset {
        DefaultBrushPreset::Pencil | DefaultBrushPreset::PointyPencil | DefaultBrushPreset::ShadingPencil
        | DefaultBrushPreset::GrainPencil | DefaultBrushPreset::Woodless | DefaultBrushPreset::Mechanical
        | DefaultBrushPreset::Drafting4H | DefaultBrushPreset::ColorLead | DefaultBrushPreset::Charcoal
        | DefaultBrushPreset::DeepCharcoal | DefaultBrushPreset::LightCharcoal | DefaultBrushPreset::Chalk
        | DefaultBrushPreset::PastelBlock | DefaultBrushPreset::Crayon => crate::contact_presets::dry_brush(preset),
        DefaultBrushPreset::CharcoalPencil | DefaultBrushPreset::PastelPencil => crate::contact_presets::dry_pencil(preset),
        DefaultBrushPreset::BlockEraser => crate::contact_presets::block_eraser(),
        DefaultBrushPreset::GPen
        | DefaultBrushPreset::MaruPen
        | DefaultBrushPreset::KaburaPen
        | DefaultBrushPreset::Monoline
        | DefaultBrushPreset::RoughGPen
        | DefaultBrushPreset::FountainPen
        | DefaultBrushPreset::CalligraphyPen
        | DefaultBrushPreset::AntiquePen
        | DefaultBrushPreset::RealisticPen
        | DefaultBrushPreset::Fude
        | DefaultBrushPreset::WetInk
        | DefaultBrushPreset::BlottyInk
        | DefaultBrushPreset::BrushedInk
        | DefaultBrushPreset::FloodedReedPen
        | DefaultBrushPreset::PermanentFineMarker
        | DefaultBrushPreset::FineDaggerAirbrush
        | DefaultBrushPreset::BlottyInkFlooded => crate::contact_presets::contact_brush(preset),
        DefaultBrushPreset::DryChiselMarker | DefaultBrushPreset::LeanOilWash => crate::contact_presets::flat_contact(preset),
        DefaultBrushPreset::Sketcher | DefaultBrushPreset::Chisel | DefaultBrushPreset::BulletTip
        | DefaultBrushPreset::BrushNib | DefaultBrushPreset::PaintMarker | DefaultBrushPreset::Smoky
        | DefaultBrushPreset::PowderPastel | DefaultBrushPreset::OilStick | DefaultBrushPreset::Scumble
        | DefaultBrushPreset::Bright | DefaultBrushPreset::SprayCan | DefaultBrushPreset::Spatter
        | DefaultBrushPreset::TexturedSmear | DefaultBrushPreset::CanvasSmear | DefaultBrushPreset::StreakySmear
        | DefaultBrushPreset::GouacheFlat | DefaultBrushPreset::AcrylicRound | DefaultBrushPreset::Scrub
        | DefaultBrushPreset::Spotter | DefaultBrushPreset::AllaPrima | DefaultBrushPreset::HogFlat
        | DefaultBrushPreset::Mongoose | DefaultBrushPreset::PaintingKnife | DefaultBrushPreset::InkSplash
        | DefaultBrushPreset::TeaGouacheWash | DefaultBrushPreset::CoffeeGouacheWash
        | DefaultBrushPreset::SoftLayeredGouache | DefaultBrushPreset::DoubleLoadedAcrylicFlat
        | DefaultBrushPreset::ScatteredGouache | DefaultBrushPreset::AcrylicFan | DefaultBrushPreset::BristleDab
        | DefaultBrushPreset::OilFineRound | DefaultBrushPreset::OilGlaze | DefaultBrushPreset::HeavySplash
        | DefaultBrushPreset::FlicksFlecks | DefaultBrushPreset::SeaSponge | DefaultBrushPreset::ToothbrushSpray
        | DefaultBrushPreset::MistyGrain | DefaultBrushPreset::PaintMarkerChisel | DefaultBrushPreset::CharcoalDust
        | DefaultBrushPreset::PastelStipple | DefaultBrushPreset::KneadedEraser | DefaultBrushPreset::Scrape
        | DefaultBrushPreset::TornPaper | DefaultBrushPreset::PaperTowel
        | DefaultBrushPreset::Sumi | DefaultBrushPreset::FlyingWhite | DefaultBrushPreset::WatercolorBlender
        | DefaultBrushPreset::WetSumi | DefaultBrushPreset::SplitEdgeSumi | DefaultBrushPreset::GrainySumi
        | DefaultBrushPreset::SplinterSumi | DefaultBrushPreset::SplayedSumi | DefaultBrushPreset::FadingWash
        | DefaultBrushPreset::SplitLiner | DefaultBrushPreset::BandedInk
        | DefaultBrushPreset::Halftone | DefaultBrushPreset::Flint | DefaultBrushPreset::CrumblingCharcoal
        | DefaultBrushPreset::Crosshatch | DefaultBrushPreset::Hatching | DefaultBrushPreset::PaintRoller
        | DefaultBrushPreset::Mistley | DefaultBrushPreset::Inkpen | DefaultBrushPreset::BlackboardChalk
        | DefaultBrushPreset::FlakySpray | DefaultBrushPreset::PavementChalk | DefaultBrushPreset::ParallelLines
        | DefaultBrushPreset::Worstead | DefaultBrushPreset::Leafield | DefaultBrushPreset::Rake | DefaultBrushPreset::BroadCharcoal
        | DefaultBrushPreset::PorousGouache | DefaultBrushPreset::GranulatingWash | DefaultBrushPreset::DraggedCharcoal | DefaultBrushPreset::CurlingSmoke
        | DefaultBrushPreset::WaterMarker | DefaultBrushPreset::DryScript | DefaultBrushPreset::WornHalftone | DefaultBrushPreset::DryFlat | DefaultBrushPreset::CharcoalVeil
        | DefaultBrushPreset::BristlePaintbrush => crate::stamp_presets::stamp_brush(preset),
        DefaultBrushPreset::Eraser => in_own_frame(|| BrushSnapshot {
            color_rgba_linear: [0.0, 0.0, 0.0, 1.0],
            diameter: 180.0,
            opacity: 1.0,
            hardness: 0.88,
            flow: 1.0,
            spacing: 0.08,
            seed: 0x4552_4153,
            contact: Some(BrushContact::default()),
            rendering: BrushRendering {
                accumulation: BrushAccumulation::Uniform,
                ..BrushRendering::default()
            },
            ..BrushSnapshot::default()
        }),
        DefaultBrushPreset::HardEraser => in_own_frame(|| BrushSnapshot {
            color_rgba_linear: [0.0, 0.0, 0.0, 1.0],
            diameter: 140.0,
            opacity: 1.0,
            hardness: 1.0,
            flow: 1.0,
            spacing: 0.06,
            seed: 0x4845_5241,
            contact: Some(BrushContact::default()),
            rendering: BrushRendering {
                accumulation: BrushAccumulation::Uniform,
                ..BrushRendering::default()
            },
            mappings: Arc::from([]),
            ..BrushSnapshot::default()
        }),
        DefaultBrushPreset::SoftEraser => in_own_frame(|| BrushSnapshot {
            color_rgba_linear: [0.0, 0.0, 0.0, 1.0],
            diameter: 200.0,
            opacity: 1.0,
            hardness: 0.05,
            flow: 0.28,
            spacing: 0.06,
            seed: 0x5345_5241,
            mappings: Arc::from([BrushMapping::pressure_size(), pressure_flow(0.08, 0.65)]),
            ..BrushSnapshot::default()
        }),
        DefaultBrushPreset::Paintbrush => in_own_frame(|| BrushSnapshot {
            color_rgba_linear: [0.12, 0.025, 0.012, 1.0],
            diameter: 92.0,
            opacity: 0.95,
            hardness: 0.85,
            flow: 1.0,
            spacing: 0.20,
            aspect: 0.68,
            grain: Some(BrushGrain {
                depth: 0.28,
                mode: crate::GrainBlendMode::Subtract,
                scale: 1.0,
                brightness: 0.08,
                contrast: 0.48,
                ..paper_grain(0.28)
            }),
            rendering: BrushRendering {
                accumulation: BrushAccumulation::Max,
                ..Default::default()
            },
            seed: 0x5041_494e,
            shape: BrushShape {
                follow_direction: 1.0,
                ..BrushShape::default()
            },
            mappings: Arc::from([
                BrushMapping::pressure_size(),
                pressure_flow(0.18, 0.82),
            ]),
            ..BrushSnapshot::default()
        }),
        DefaultBrushPreset::Airbrush => in_own_frame(|| BrushSnapshot {
            color_rgba_linear: [0.04, 0.12, 0.42, 1.0],
            diameter: 320.0,
            hardness: 0.05,
            flow: 0.095,
            spacing: 0.06,
            seed: 0x4149_5242,
            path: BrushPath {
                continuous_rate_hz: 60.0,
                ..BrushPath::default()
            },
            mappings: Arc::from([BrushMapping::pressure_size(), pressure_flow(0.08, 0.72)]),
            ..BrushSnapshot::default()
        }),
        DefaultBrushPreset::Marker => in_own_frame(|| BrushSnapshot {
            color_rgba_linear: [0.72, 0.06, 0.16, 0.82],
            diameter: 180.0,
            hardness: 1.0,
            flow: 0.72,
            spacing: 0.055,
            aspect: 0.42,
            angle_radians: -0.45,
            rendering: BrushRendering {
                accumulation: BrushAccumulation::Max,
                ..Default::default()
            },
            ..BrushSnapshot::default()
        }),
        DefaultBrushPreset::Spray => in_own_frame(|| BrushSnapshot {
            tip: images(&[SPRAY_DROP_01_TIP_ASSET, SPRAY_DROP_02_TIP_ASSET, SPRAY_DROP_03_TIP_ASSET, SPRAY_DROP_04_TIP_ASSET]),
            color_rgba_linear: [0.08, 0.38, 0.12, 1.0],
            diameter: 50.0,
            hardness: 1.0,
            flow: 0.28,
            spacing: 0.27,
            seed: 0x5350_5241,
            path: BrushPath {
                spacing_jitter: 0.32,
                jitter_along: 3.1,
                jitter_across: 3.1,
                ..BrushPath::default()
            },
            shape: BrushShape {
                count: 4,
                count_jitter: 0.45,
                flip_x_probability: 0.5,
                flip_y_probability: 0.5,
                ..BrushShape::default()
            },
            mappings: Arc::from([BrushMapping::pressure_size(), pressure_flow(0.1, 0.7)]),
            ..BrushSnapshot::default()
        }),
        DefaultBrushPreset::DualTexture => in_own_frame(|| BrushSnapshot {
            color_rgba_linear: [0.08, 0.025, 0.42, 1.0],
            diameter: 80.0,
            flow: 0.7,
            spacing: 0.16,
            aspect: 0.72,
            grain: Some(BrushGrain {
                depth: 0.78,
                mode: crate::GrainBlendMode::Subtract,
                scale: 1.0,
                brightness: -0.02,
                contrast: 0.28,
                ..paper_grain(0.78)
            }),
            shape: BrushShape {
                follow_direction: 1.0,
                ..BrushShape::default()
            },
            mappings: Arc::from([BrushMapping::pressure_size()]),
            ..BrushSnapshot::default()
        }),
        DefaultBrushPreset::Smudge => in_own_frame(|| BrushSnapshot {
            hardness: 0.42,
            flow: 0.72,
            mappings: Arc::from([BrushMapping::pressure_size()]),
            ..blender(BlenderKind::Soft, BlenderSpec { reach: 0.05, rate: 40.0, pull: 0.95, paper: Some(1.0), tip: Tip::FINGER, mix_space: ColorMixSpace::Paint, ..BlenderSpec::BASE })
        }),
        DefaultBrushPreset::WetRound => in_own_frame(|| BrushSnapshot {
            color_rgba_linear: [0.015, 0.18, 0.52, 1.0],
            diameter: 240.0,
            hardness: 0.54,
            flow: 0.48,
            spacing: 0.05,
            wet_mix: BrushWetMix {
                charge: 0.37,
                charge_depletion: 0.16,
                dilution: 0.24,
                attack: 0.68,
                pull: 0.7,
                blur: 0.18,
                wetness_jitter: 0.12,
                mix_space: ColorMixSpace::Paint,
                ..BrushWetMix::default()
            },
            mappings: Arc::from([BrushMapping::pressure_size(), pressure_flow(0.18, 0.72)]),
            ..BrushSnapshot::default()
        }),
        DefaultBrushPreset::LiquifyPush => in_own_frame(|| liquify(420.0, 0.34, 0.08, BrushDeform {
            strength: 0.82, momentum: 0.28, ..Default::default()
        })),
        DefaultBrushPreset::LiquifyTwirl | DefaultBrushPreset::LiquifyTwirlClockwise => in_own_frame(|| liquify(620.0, 0.22, 0.22, BrushDeform {
            mode: if preset == DefaultBrushPreset::LiquifyTwirl { LiquifyMode::TwirlCounterclockwise } else { LiquifyMode::TwirlClockwise },
            strength: 0.72, ..Default::default()
        })),
        DefaultBrushPreset::LiquifyPinch | DefaultBrushPreset::LiquifyExpand => in_own_frame(|| liquify(520.0, 0.3, 0.16, BrushDeform {
            mode: if preset == DefaultBrushPreset::LiquifyPinch { LiquifyMode::Pinch } else { LiquifyMode::Expand },
            ..Default::default()
        })),
        DefaultBrushPreset::LiquifyCrystals => in_own_frame(|| liquify(360.0, 0.4, 0.1, BrushDeform {
            mode: LiquifyMode::Crystals, strength: 0.7, distortion: 0.6, ..Default::default()
        })),
        DefaultBrushPreset::SoftBlender => in_own_frame(|| blender(BlenderKind::Soft, BlenderSpec { reach: 0.14, rate: 12.0, pull: 0.6, paper: Some(0.0), mix_space: ColorMixSpace::Paint, ..BlenderSpec::BASE })),
        DefaultBrushPreset::Blur => in_own_frame(|| blender(BlenderKind::Blur, BlenderSpec { reach: 0.24, rate: 14.0, ..BlenderSpec::BASE })),
        DefaultBrushPreset::Sharpen => in_own_frame(|| blender(BlenderKind::Sharpen, BlenderSpec { reach: 0.06, rate: 3.0, character: 0.8, ..BlenderSpec::BASE })),
        DefaultBrushPreset::BristleBlender => in_own_frame(|| blender(BlenderKind::Bristle,
            BlenderSpec { reach: 0.03, rate: 30.0, pull: 0.85, character: 1.0, scale: 0.5, paper: Some(1.0), tip: Tip::BRUSH, mix_space: ColorMixSpace::Paint, ..BlenderSpec::BASE })),
        DefaultBrushPreset::GrainyBlender => in_own_frame(|| BrushSnapshot {
            grain: Some(fixed_paper_grain("coarse_sanded", 1.0)),
            ..blender(BlenderKind::Soft, BlenderSpec { reach: 0.12, rate: 10.0, pull: 0.6, tip: Tip::GRAINY, mix_space: ColorMixSpace::Paint, ..BlenderSpec::BASE })
        }),
        DefaultBrushPreset::TextureBlender => in_own_frame(|| blender(BlenderKind::TextureKeeping,
            BlenderSpec { reach: 0.18, rate: 4.0, pull: 0.4, character: 0.9, scale: 0.05, ..BlenderSpec::BASE })),
        DefaultBrushPreset::HueBlender => in_own_frame(|| blender(BlenderKind::Hue, BlenderSpec { reach: 0.2, rate: 4.0, pull: 0.2, ..BlenderSpec::BASE })),
        DefaultBrushPreset::BlendingKnife => in_own_frame(|| BrushSnapshot { aspect: 0.25, flow: 0.95,
            shape: BrushShape { follow_direction: 1.0, ..BrushShape::default() },
            ..blender(BlenderKind::Knife, BlenderSpec { rate: 20.0, pull: 0.9, character: 0.5, scale: 0.15, hardness: 0.95,
                paper: Some(1.0), tip: Tip::BLADE, mix_space: ColorMixSpace::Paint, ..BlenderSpec::BASE }) }),
        DefaultBrushPreset::BlendingStump => in_own_frame(|| BrushSnapshot { diameter: 64.0,
            ..blender(BlenderKind::Soft, BlenderSpec { reach: 0.18, rate: 30.0, pull: 0.75, hardness: 0.7, paper: Some(1.0), tip: Tip::STUMP, mix_space: ColorMixSpace::Paint, ..BlenderSpec::BASE }) }),
        DefaultBrushPreset::Tissue => in_own_frame(|| BrushSnapshot { diameter: 160.0,
            ..blender(BlenderKind::Soft, BlenderSpec { reach: 0.35, rate: 12.0, pull: 0.4, hardness: 0.1, paper: Some(1.0), tip: Tip::TISSUE, lift: 0.12, mix_space: ColorMixSpace::Paint, ..BlenderSpec::BASE }) }),
        DefaultBrushPreset::Chamois => in_own_frame(|| BrushSnapshot {
            tip: BrushTip::Mask(AssetId::from(crate::tip_masks::CHAMOIS_TIP_ASSET)),
            diameter: 260.0,
            flow: 1.0,
            shape: BrushShape { follow_direction: 1.0, ..BrushShape::default() },
            mappings: Arc::from([
                BrushMapping { sensor: BrushSensor::Pressure, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 1., output_bias: 0., curve: BrushCurve { samples: [0., 0.126333, 0.252667, 0.379, 0.449333, 0.519667, 0.59, 0.660333, 0.730667, 0.801, 0.804, 0.807, 0.81, 0.873333, 0.936667, 1.] }, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 9., input_max: 14., output_scale: -1., output_bias: 1., curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::Speed, target: BrushTarget::Flow, combine: BrushCombine::Multiply, input_min: 150., input_max: 2500., output_scale: -0.6, output_bias: 1., curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::TiltMagnitude, target: BrushTarget::Diameter, combine: BrushCombine::Multiply, input_min: 0., input_max: 0.67, output_scale: 0.393, output_bias: 1., curve: BrushCurve::LINEAR, rule: None },
                BrushMapping { sensor: BrushSensor::StrokeDiameters, target: BrushTarget::Rotation, combine: BrushCombine::Add, input_min: 0., input_max: 9.375, output_scale: 0.34906584, output_bias: -0.17453292, curve: BrushCurve { samples: [0.51, 0.91, 0.33, 0.005, 0.035, 0.82, 0.41, 0.065, 0.943, 0.975, 0.22, 0.055, 0.62, 0.52, 0.06, 0.92] }, rule: None },
            ]),
            ..blender(BlenderKind::Soft, BlenderSpec { reach: 0.056, rate: 84.0, pull: 1.0, character: 0.3, scale: 0.32, hardness: 0.1, paper: Some(1.0),
                tip: Tip { pressure_gain: 0.447, engagement: 0.132, recess: 0.0 }, lift: 1.8, mix_space: ColorMixSpace::Paint })
        }),
        DefaultBrushPreset::ScatterBlender => in_own_frame(|| blender(BlenderKind::Scatter, BlenderSpec { reach: 0.2, rate: 3.0, pull: 0.2, character: 1.0, ..BlenderSpec::BASE })),
        DefaultBrushPreset::PainterlyBlender => in_own_frame(|| blender(BlenderKind::Painterly, BlenderSpec { reach: 0.25, rate: 8.0, pull: 0.6, character: 2.0, mix_space: ColorMixSpace::Paint, ..BlenderSpec::BASE })),
        DefaultBrushPreset::CrystalBlender => in_own_frame(|| blender(BlenderKind::Crystal, BlenderSpec { reach: 0.06, rate: 4.0, scale: 0.18, ..BlenderSpec::BASE })),
        DefaultBrushPreset::Marbling => in_own_frame(|| blender(BlenderKind::Marbling, BlenderSpec { rate: 30.0, pull: 0.4, character: 1.0, scale: 0.45, ..BlenderSpec::BASE })),
        DefaultBrushPreset::CombBlender => in_own_frame(|| blender(BlenderKind::Comb, BlenderSpec { reach: 0.35, rate: 14.0, mix_space: ColorMixSpace::Paint, ..BlenderSpec::BASE })),
        DefaultBrushPreset::DitherBlender => in_own_frame(|| blender(BlenderKind::Dither, BlenderSpec { reach: 0.08, rate: 6.0, hardness: 0.9, ..BlenderSpec::BASE })),
        DefaultBrushPreset::WetBlender => in_own_frame(|| mixing_stamp(0.65, 0.5, 0.02, 0.15)),
        DefaultBrushPreset::SplitPickup => in_own_frame(|| BrushSnapshot {
            tip: BrushTip::Mask(AssetId::from(crate::tip_masks::MIX_SPLIT_NATURAL_01_TIP_ASSET)),
            diameter: 142.0,
            shape: BrushShape { follow_tilt: 1.0, ..BrushShape::default() },
            mappings: Arc::from([size(0.34, 1.0), pressure(BrushTarget::Pull, 0.48, 1.0, 1.0), tilt(BrushTarget::Aspect, 1.0, 0.75)]),
            ..mixing_stamp(0.94, 0.72, 0.02, 0.0)
        }),
        DefaultBrushPreset::CharcoalPalmRub => in_own_frame(|| BrushSnapshot {
            diameter: 165.0,
            aspect: 1.45,
            flow: 0.82,
            grain: Some(fixed_paper_grain("ingres", 1.0)),
            shape: BrushShape { follow_tilt: 1.0, ..BrushShape::default() },
            mappings: Arc::from([
                size(0.56, 1.0),
                flow(0.08, 1.0, 1.15),
                tilt(BrushTarget::Aspect, 1.0, 1.35),
                speed(BrushTarget::Flow, 1.0, 0.78, [110.0, 600.0]),
            ]),
            ..blender(BlenderKind::Soft, BlenderSpec { reach: 0.075, rate: 10.0, pull: 0.6, hardness: 0.58,
                tip: Tip { pressure_gain: 0.74, engagement: 0.14, recess: 0.4 }, lift: 0.38, mix_space: ColorMixSpace::Paint, ..BlenderSpec::BASE })
        }),
        DefaultBrushPreset::ColorMixer => in_own_frame(|| mixing_stamp(0.5, 0.6, 0.63, 1.0)),
        DefaultBrushPreset::MixingBrush => in_own_frame(|| BrushSnapshot {
            color_rgba_linear: [0.9, 0.86, 0.78, 1.0],
            wet_mix: BrushWetMix { charge: 0.5, dilution: 0.1, attack: 0.82, pull: 0.7, blur: 0.1, mix_space: ColorMixSpace::Paint, ..BrushWetMix::default() },
            mappings: Arc::from([pressure_flow(0.35, 0.65)]),
            ..mixing_stamp(0.6, 0.8, 0.0, 0.0)
        }),
        DefaultBrushPreset::LiquifyEdge => in_own_frame(|| liquify(520., 0.3, 0.16, BrushDeform {
            mode: LiquifyMode::Edge, ..Default::default()
        })),
        DefaultBrushPreset::LiquifyReconstruct => in_own_frame(|| liquify(420., 0.34, 0.12, BrushDeform {
            mode: LiquifyMode::Reconstruct, ..Default::default()
        })),
        DefaultBrushPreset::CloneStamp => retouching(BrushExecution::Clone, 160.0, 0.5),
        DefaultBrushPreset::HealingBrush => retouching(BrushExecution::Heal, 120.0, 0.5),
        DefaultBrushPreset::SpotHealingBrush => retouching(BrushExecution::SpotHeal, 60.0, 0.6),
        DefaultBrushPreset::MultiplyGlaze => in_own_frame(|| BrushSnapshot {
            color_rgba_linear: [0.12, 0.28, 0.72, 1.0],
            diameter: 80.0,
            hardness: 0.62,
            flow: 0.22,
            spacing: 0.07,
            rendering: BrushRendering {
                blend_mode: BrushBlendMode::Multiply,
                ..BrushRendering::default()
            },
            mappings: Arc::from([BrushMapping::pressure_size(), pressure_flow(0.1, 0.72)]),
            ..BrushSnapshot::default()
        }),
        DefaultBrushPreset::TexturedFlat => in_own_frame(|| BrushSnapshot {
            contact: Some(crate::contact_presets::dry_material(preset)),
            ..painter_brush(PainterBrushSpec {
                diameter: 80.0,
                aspect: 0.62,
                flow: 1.0,
                opacity: 0.9,
                spacing: 0.16,
                hardness: 0.97,
                execution: BrushExecution::Dry,
                grain: Some(paper_grain(1.)),
                rendering: BrushRendering { accumulation: BrushAccumulation::Uniform, ..Default::default() },
                wet_mix: BrushWetMix::default(),
            })
        }),
        DefaultBrushPreset::DryScumble => in_own_frame(|| BrushSnapshot {
            contact: Some(crate::contact_presets::dry_material(preset)),
            diameter: 86.0,
            aspect: 0.72,
            flow: 0.95,
            opacity: 0.86,
            spacing: 0.22,
            hardness: 0.52,
            execution: BrushExecution::Dry,
            grain: Some(paper_grain(1.)),
            rendering: BrushRendering {
                accumulation: BrushAccumulation::Uniform,
                alpha_threshold: 0.0842105,
                ..BrushRendering::default()
            },
            wet_mix: BrushWetMix::default(),
            color_dynamics: BrushColorDynamics {
                stroke_saturation_jitter: 0.035,
                ..Default::default()
            },
            shape: BrushShape {
                follow_direction: 1.,
                ..Default::default()
            },
            mappings: Arc::from([BrushMapping::pressure_size()]),
            ..Default::default()
        }),
        DefaultBrushPreset::TransparentGlaze => in_own_frame(|| BrushSnapshot {
            contact: Some(crate::contact_presets::dry_material(preset)),
            ..painter_brush(PainterBrushSpec {
                diameter: 100.0,
                aspect: 0.52,
                flow: 0.25,
                opacity: 0.62,
                spacing: 0.08,
                hardness: 0.68,
                execution: BrushExecution::Dry,
                grain: Some(paper_grain(1.)),
                rendering: BrushRendering { accumulation: BrushAccumulation::Uniform, ..Default::default() },
                wet_mix: BrushWetMix::default(),
            })
        }),
        DefaultBrushPreset::OpaqueGouache => in_own_frame(|| BrushSnapshot {
            tip: BrushTip::Mask(AssetId::from(ROUGH_BLOB_TIP_ASSET)),
            mappings: Arc::from([
                BrushMapping { output_scale: 0.6, output_bias: 0.4, ..BrushMapping::pressure_size() },
                pressure_flow(0.72, 0.28),
                stroke_turn(),
            ]),
            ..painter_brush(PainterBrushSpec {
                diameter: 82.0,
                aspect: 1.0,
                flow: 0.94,
                opacity: 1.0,
                spacing: 0.025,
                hardness: 0.82,
                execution: BrushExecution::Dry,
                grain: Some(paper_grain(0.35)),
                rendering: BrushRendering::default(),
                wet_mix: BrushWetMix { dilution: 0.06, pull: 0.65, mix_space: ColorMixSpace::Paint, ..BrushWetMix::default() },
            })
        }),
        DefaultBrushPreset::WatercolorWash => in_own_frame(|| watercolor_brush(WatercolorBrushSpec {
            tip: WatercolorTip::Round,
            diameter: 64.0,
            follow_direction: 1.0,
            hardness: 1.0,
            water_load: 0.8,
            strength: 0.5,
            capacity: 1.8,
            pull: 2.0 / 9.0,
            pull_scale: 1.0,
            character: 1.0,
            ridge: 1.0,
            hair_drag: 1.0,
        })),
        DefaultBrushPreset::WetWatercolor => in_own_frame(|| watercolor_brush(WatercolorBrushSpec {
            tip: WatercolorTip::Round,
            diameter: 80.0,
            follow_direction: 1.0,
            hardness: 1.0,
            water_load: 1.0,
            strength: 0.55,
            capacity: 1.4,
            pull: 0.0,
            pull_scale: 1.0,
            character: 0.6,
            ridge: 0.6,
            hair_drag: 1.0,
        })),
        DefaultBrushPreset::WatercolorDetail => in_own_frame(|| watercolor_brush(WatercolorBrushSpec {
            tip: WatercolorTip::Round,
            diameter: 20.0,
            follow_direction: 1.0,
            hardness: 1.0,
            water_load: 0.7,
            strength: 0.85,
            capacity: 1.5,
            pull: 2.0 / 9.0,
            pull_scale: 1.0,
            character: 0.5,
            ridge: 0.5,
            hair_drag: 0.5,
        })),
        DefaultBrushPreset::FlatWash => in_own_frame(|| watercolor_brush(WatercolorBrushSpec {
            tip: WatercolorTip::Flat,
            diameter: 96.0,
            follow_direction: 0.0,
            hardness: 1.0,
            water_load: 0.7,
            strength: 0.5,
            capacity: 1.2,
            pull: 2.0 / 9.0,
            pull_scale: 1.0,
            character: 0.8,
            ridge: 0.8,
            hair_drag: 1.0,
        })),
        DefaultBrushPreset::Mop => in_own_frame(|| watercolor_brush(WatercolorBrushSpec {
            tip: WatercolorTip::Mop,
            diameter: 160.0,
            follow_direction: 1.0,
            hardness: 0.0,
            water_load: 0.55,
            strength: 0.45,
            capacity: 3.0,
            pull: 1.0 / 9.0,
            pull_scale: 1.0,
            character: 0.5,
            ridge: 0.3,
            hair_drag: 0.5,
        })),
        DefaultBrushPreset::Filbert => in_own_frame(|| watercolor_brush(WatercolorBrushSpec {
            tip: WatercolorTip::Filbert,
            diameter: 110.0,
            follow_direction: 0.0,
            hardness: 0.4,
            water_load: 0.75,
            strength: 0.48,
            capacity: 1.0,
            pull: 2.0 / 9.0,
            pull_scale: 1.0,
            character: 0.8,
            ridge: 0.4,
            hair_drag: 1.0,
        })),
        DefaultBrushPreset::Rigger => in_own_frame(|| watercolor_brush(WatercolorBrushSpec {
            tip: WatercolorTip::Rigger,
            diameter: 24.0,
            follow_direction: 1.0,
            hardness: 1.0,
            water_load: 0.9,
            strength: 0.9,
            capacity: 2.5,
            pull: 0.0,
            pull_scale: 1.0,
            character: 0.6,
            ridge: 0.5,
            hair_drag: 0.5,
        })),
        DefaultBrushPreset::WatercolorGlaze => in_own_frame(|| watercolor_brush(WatercolorBrushSpec {
            tip: WatercolorTip::Round,
            diameter: 96.0,
            follow_direction: 1.0,
            hardness: 1.0,
            water_load: 0.6,
            strength: 0.33,
            capacity: 1.6,
            pull: 0.0,
            pull_scale: 0.5,
            character: 0.4,
            ridge: 0.3,
            hair_drag: 0.3,
        })),
        DefaultBrushPreset::Charger => in_own_frame(|| {
            let brush = watercolor_brush(WatercolorBrushSpec {
                tip: WatercolorTip::Round,
                diameter: 56.0,
                follow_direction: 1.0,
                hardness: 1.0,
                water_load: 1.0,
                strength: watercolor_strength(0.53),
                capacity: 4.0,
                pull: 0.0,
                pull_scale: 0.68,
                character: 1.12,
                ridge: 0.8,
                hair_drag: 0.5,
            });
            BrushSnapshot {
                contact: brush.contact.map(|contact| BrushContact {
                    edge_roughness: 0.68,
                    edge_scale: 11.0,
                    fibers: 18.0,
                    pressure_gain: 0.4,
                    ..contact
                }),
                ..brush
            }
        }),
        DefaultBrushPreset::ClearWater => in_own_frame(|| watercolor_brush(WatercolorBrushSpec {
            tip: WatercolorTip::Round,
            diameter: 64.0,
            follow_direction: 1.0,
            hardness: 1.0,
            water_load: 0.7,
            strength: 0.0,
            capacity: 1.0,
            pull: 2.0 / 9.0,
            pull_scale: 1.0,
            character: 1.0,
            ridge: 1.0,
            hair_drag: 1.0,
        })),
        DefaultBrushPreset::LiftingBrush => in_own_frame(|| watercolor_brush(WatercolorBrushSpec {
            tip: WatercolorTip::Round,
            diameter: 64.0,
            follow_direction: 1.0,
            hardness: 1.0,
            water_load: 0.12,
            strength: 0.0,
            capacity: 1.0,
            pull: 0.5,
            pull_scale: 1.0,
            character: 1.0,
            ridge: 0.0,
            hair_drag: 1.0,
        })),
        DefaultBrushPreset::DryBrush => in_own_frame(|| watercolor_brush(WatercolorBrushSpec {
            tip: WatercolorTip::Round,
            diameter: 80.0,
            follow_direction: 1.0,
            hardness: 1.0,
            water_load: 0.25,
            strength: 0.95,
            capacity: 1.0,
            pull: 2.0 / 9.0,
            pull_scale: 1.0,
            character: 1.5,
            ridge: 1.0,
            hair_drag: 1.0,
        })),
        DefaultBrushPreset::InkWash => in_own_frame(|| {
            let mut brush = watercolor_brush(WatercolorBrushSpec {
                tip: WatercolorTip::Round,
                diameter: 96.0,
                follow_direction: 1.0,
                hardness: 1.0,
                water_load: 0.85,
                strength: watercolor_strength(0.22),
                capacity: 2.5,
                pull: 0.0,
                pull_scale: 0.35,
                character: 0.4,
                ridge: 1.15,
                hair_drag: 0.65,
            });
            brush.color_rgba_linear = [0.022, 0.022, 0.028, 1.0];
            brush.flow = 0.62;
            brush.wet_mix.amount_of_paint = 0.22;
            brush.contact.as_mut().unwrap().fibers = 30.0;
            brush.mappings = Arc::from([
                BrushMapping {
                    curve: BrushCurve {
                        samples: std::array::from_fn(|i| (i as f32 / 15.0).powf(0.65)),
                    },
                    ..pressure_flow(0.78, 0.34)
                },
                BrushMapping {
                    sensor: BrushSensor::Speed,
                    target: BrushTarget::Flow,
                    combine: BrushCombine::Multiply,
                    input_min: 120.0,
                    input_max: 580.0,
                    output_scale: -0.68,
                    output_bias: 1.0,
                    curve: BrushCurve::LINEAR, rule: None,
                },
            ]);
            brush
        }),
        DefaultBrushPreset::LoadedOil => in_own_frame(|| painter_brush(PainterBrushSpec {
            diameter: 480.0,
            aspect: 0.56,
            flow: 0.74,
            opacity: 0.92,
            spacing: 0.055,
            hardness: 0.48,
            execution: BrushExecution::Dry,
            grain: Some(paper_grain(0.72)),
            rendering: BrushRendering::default(),
            wet_mix: painter_load(0.72, 0.7, 0.060, 0.22, 0.12),
        })),
        DefaultBrushPreset::PaletteKnife => in_own_frame(|| painter_brush(PainterBrushSpec {
            diameter: 560.0,
            aspect: 0.24,
            flow: 0.78,
            opacity: 0.96,
            spacing: 0.15,
            hardness: 0.32,
            execution: BrushExecution::Dry,
            grain: Some(paper_grain(0.86)),
            rendering: BrushRendering::default(),
            wet_mix: painter_load(1.0, 0.4, 0.025, 0.16, 0.08),
        })),
        DefaultBrushPreset::NaturalBlender => in_own_frame(|| BrushSnapshot {
            blender: BrushBlender { kind: BlenderKind::Soft, reach: 0.12, rate: 16.0, character: 0.35, scale: 0.6,
                cell_size: 1.0, pressure_gain: Tip::BRUSH.pressure_gain, engagement: Tip::BRUSH.engagement, recess: Tip::BRUSH.recess, lift: 0.0 },
            ..painter_brush(PainterBrushSpec {
                diameter: 440.0,
                aspect: 0.64,
                flow: 0.78,
                opacity: 1.0,
                spacing: 0.04,
                hardness: 0.66,
                execution: BrushExecution::Smudge,
                grain: Some(paper_grain(1.0)),
                rendering: BrushRendering::default(),
                wet_mix: BrushWetMix { pull: 0.5, mix_space: ColorMixSpace::Paint, ..BrushWetMix::default() },
            })
        }),
    };
    if matches!(
        preset,
        DefaultBrushPreset::Airbrush
            | DefaultBrushPreset::DeepCharcoal
            | DefaultBrushPreset::LightCharcoal
            | DefaultBrushPreset::Sketcher
            | DefaultBrushPreset::Smoky
            | DefaultBrushPreset::PowderPastel
            | DefaultBrushPreset::Scumble
            | DefaultBrushPreset::Spatter
    ) {
        brush.fixed_auto_taper = true;
    }
    if let Some(second) = &mut brush.second_brush
        && second.join.paints_outside_main()
    {
        second.main_flow = Some(brush.flow);
    }
    brush
}

pub(crate) fn in_own_frame(build: impl FnOnce() -> BrushSnapshot) -> BrushSnapshot {
    build()
}

pub fn stamp_baseline(preset: DefaultBrushPreset) -> Option<BrushSnapshot> {
    matches!(preset, DefaultBrushPreset::Eraser | DefaultBrushPreset::HardEraser)
        .then(|| BrushSnapshot { contact: None, rendering: BrushRendering::default(), ..default_brush(preset) })
}

#[derive(Clone, Copy)]
struct BlenderSpec {
    reach: f32,
    rate: f32,
    pull: f32,
    character: f32,
    scale: f32,
    hardness: f32,
    paper: Option<f32>,
    tip: Tip,
    lift: f32,
    mix_space: ColorMixSpace,
}

impl BlenderSpec {
    const BASE: Self = Self { reach: 0.0, rate: 0.0, pull: 0.0, character: 0.0, scale: 0.0, hardness: 0.5, paper: None, tip: Tip::ROUND, lift: 0.0, mix_space: ColorMixSpace::Oklab };
}

/// How a blender's tip meets the paper, in the dry-media contact terms.
#[derive(Clone, Copy)]
struct Tip {
    pressure_gain: f32,
    engagement: f32,
    recess: f32,
}

impl Tip {
    const ROUND: Self = Self { pressure_gain: 1.4, engagement: 0.1, recess: 0.4 };
    const FINGER: Self = Self { pressure_gain: 0.93, engagement: 0.08, recess: 0.0 };
    const BRUSH: Self = Self { pressure_gain: 1.0, engagement: 0.1, recess: 0.4 };
    const BLADE: Self = Self { pressure_gain: 1.2, engagement: 0.05, recess: 0.0 };
    const STUMP: Self = Self { pressure_gain: 1.6, engagement: 0.08, recess: 0.4 };
    const GRAINY: Self = Self { pressure_gain: 0.7, engagement: 0.08, recess: 0.2 };
    const TISSUE: Self = Self { pressure_gain: 1.4, engagement: 0.2, recess: 0.0 };
}

fn blender(kind: BlenderKind, spec: BlenderSpec) -> BrushSnapshot {
    BrushSnapshot {
        color_rgba_linear: [0.0, 0.0, 0.0, 1.0],
        diameter: 220.0,
        hardness: spec.hardness,
        flow: 0.8,
        spacing: 0.04,
        execution: BrushExecution::Smudge,
        wet_mix: BrushWetMix {
            pull: spec.pull,
            mix_space: spec.mix_space,
            ..BrushWetMix::default()
        },
        grain: spec.paper.map(paper_grain),
        blender: BrushBlender { kind, reach: spec.reach, rate: spec.rate, character: spec.character, scale: spec.scale,
            cell_size: match kind { BlenderKind::Dither => 4.0, BlenderKind::Scatter => 3.0, _ => 1.0 },
            pressure_gain: spec.tip.pressure_gain, engagement: spec.tip.engagement, recess: spec.tip.recess, lift: spec.lift },
        mappings: Arc::from([pressure_flow(0.15, 0.85)]),
        ..BrushSnapshot::default()
    }
}

fn mixing_stamp(hardness: f32, flow: f32, pull: f32, average: f32) -> BrushSnapshot {
    BrushSnapshot {
        hardness,
        flow,
        execution: BrushExecution::Dry,
        wet_mix: BrushWetMix { average, ..smear(pull) },
        ..blender(BlenderKind::Soft, BlenderSpec::BASE)
    }
}

/// A retouching brush: a round tip whose stroke coverage is uniform, so each
/// pixel takes the source once however many dabs cross it.
fn liquify(diameter: f32, hardness: f32, spacing: f32, deform: BrushDeform) -> BrushSnapshot {
    let twirl = matches!(deform.mode, LiquifyMode::TwirlCounterclockwise | LiquifyMode::TwirlClockwise);
    BrushSnapshot { diameter, hardness, spacing, deform, flow: 1.,
        path: BrushPath { continuous_rate_hz: if matches!(deform.mode, LiquifyMode::Push | LiquifyMode::Crystals) { 0. } else { 20. }, ..Default::default() },
        mappings: if twirl { Arc::from([BrushMapping { sensor: BrushSensor::Twist, target: BrushTarget::DeformStrength,
            combine: BrushCombine::Multiply, input_min: 0., input_max: 1., output_scale: 1., output_bias: 0., curve: BrushCurve::LINEAR, rule: None }]) } else { Arc::default() },
        execution: BrushExecution::Liquify, ..Default::default() }
}

fn retouching(execution: BrushExecution, diameter: f32, hardness: f32) -> BrushSnapshot {
    BrushSnapshot {
        contact: Some(BrushContact::default()),
        diameter,
        hardness,
        flow: 1.0,
        spacing: 0.08,
        execution,
        rendering: BrushRendering {
            accumulation: BrushAccumulation::Uniform,
            ..BrushRendering::default()
        },
        ..BrushSnapshot::default()
    }
}

struct WatercolorBrushSpec {
    tip: WatercolorTip,
    diameter: f32,
    follow_direction: f32,
    hardness: f32,
    water_load: f32,
    strength: f32,
    capacity: f32,
    pull: f32,
    pull_scale: f32,
    character: f32,
    ridge: f32,
    hair_drag: f32,
}

fn watercolor_brush(spec: WatercolorBrushSpec) -> BrushSnapshot {
    let pigmented = spec.strength > 0.0;
    BrushSnapshot {
        tip: BrushTip::AnalyticEllipse,
        diameter: spec.diameter,
        aspect: 1.0,
        flow: 0.54,
        opacity: 1.0,
        spacing: 0.03,
        hardness: spec.hardness,
        execution: BrushExecution::Watercolor,
        grain: None,
        color_dynamics: BrushColorDynamics::default(),
        shape: BrushShape {
            watercolor_tip: spec.tip,
            follow_direction: spec.follow_direction,
            ..BrushShape::default()
        },
        rendering: BrushRendering {
            accumulation: BrushAccumulation::Uniform,
            ..BrushRendering::default()
        },
        wet_mix: BrushWetMix {
            amount_of_paint: watercolor_paint_amount(spec.strength),
            density: 1.0,
            dilution: if pigmented { 0.0 } else { 1.0 },
            attack: 0.82,
            pull: spec.pull,
            blur: 0.0,
            ..BrushWetMix::default()
        },
        transport: Some(BrushTransport {
            water_load: spec.water_load,
            capacity: spec.capacity,
            pull_scale: spec.pull_scale,
        }),
        contact: Some(BrushContact {
            edge_roughness: 0.2,
            edge_scale: 24.0,
            fibers: 14.0,
            fiber_strength: WATERCOLOR_FIBER_PER_CHARACTER * spec.character,
            ridge: spec.ridge,
            hair_drag: spec.hair_drag,
            ..BrushContact::default()
        }),
        mappings: Arc::from([]),
        ..BrushSnapshot::default()
    }
}

struct PainterBrushSpec {
    diameter: f32,
    aspect: f32,
    flow: f32,
    opacity: f32,
    spacing: f32,
    hardness: f32,
    execution: BrushExecution,
    grain: Option<BrushGrain>,
    rendering: BrushRendering,
    wet_mix: BrushWetMix,
}

fn painter_brush(spec: PainterBrushSpec) -> BrushSnapshot {
    BrushSnapshot {
        // The tip owns only the contact silhouette. Reusing a detailed bristle
        // image here stamps the same internal lines at every contact, exposing
        // the dab cadence as diagonal bands when the stroke turns. Material
        // texture belongs in the independently sampled grain channel below.
        tip: BrushTip::AnalyticEllipse,
        diameter: spec.diameter,
        aspect: spec.aspect,
        flow: spec.flow,
        opacity: spec.opacity,
        spacing: spec.spacing,
        hardness: spec.hardness,
        execution: spec.execution,
        grain: spec.grain,
        rendering: spec.rendering,
        wet_mix: spec.wet_mix,
        color_dynamics: BrushColorDynamics {
            stroke_saturation_jitter: 0.035,
            ..BrushColorDynamics::default()
        },
        shape: BrushShape {
            follow_direction: 1.0,
            ..BrushShape::default()
        },
        mappings: Arc::from([
            BrushMapping::pressure_size(),
            pressure_flow(0.22, 0.78),
        ]),
        ..BrushSnapshot::default()
    }
}

pub(crate) fn paper_grain(depth: f32) -> BrushGrain {
    BrushGrain::paper(depth)
}

pub(crate) fn fixed_paper_grain(paper_id: &str, depth: f32) -> BrushGrain {
    BrushGrain { texture: Some(AssetId(crate::paper::paper_asset_id(paper_id).into())), ..paper_grain(depth) }
}

fn painter_load(charge: f32, pull: f32, charge_depletion: f32, dilution: f32, blur: f32) -> BrushWetMix {
    BrushWetMix {
        charge,
        charge_depletion,
        dilution,
        attack: 0.82,
        pull,
        blur,
        wetness_jitter: 0.10,
        mix_space: ColorMixSpace::Paint,
        ..BrushWetMix::default()
    }
}

const fn pressure_flow(bias: f32, scale: f32) -> BrushMapping {
    BrushMapping {
        sensor: BrushSensor::Pressure,
        target: BrushTarget::Flow,
        combine: BrushCombine::Multiply,
        input_min: 0.0,
        input_max: 1.0,
        output_scale: scale,
        output_bias: bias,
        curve: BrushCurve::LINEAR, rule: None,
    }
}

const fn stroke_turn() -> BrushMapping {
    BrushMapping {
        sensor: BrushSensor::StrokeRandom,
        target: BrushTarget::Rotation,
        combine: BrushCombine::Add,
        input_min: 0.0,
        input_max: 1.0,
        output_scale: std::f32::consts::TAU,
        output_bias: 0.0,
        curve: BrushCurve::LINEAR, rule: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eight_presets_keep_fixed_auto_ends_through_saved_brushes() {
        use crate::{BrushOptions, BrushTaper, TaperMode};
        let fixed = [
            DefaultBrushPreset::Airbrush,
            DefaultBrushPreset::DeepCharcoal,
            DefaultBrushPreset::LightCharcoal,
            DefaultBrushPreset::Sketcher,
            DefaultBrushPreset::Smoky,
            DefaultBrushPreset::PowderPastel,
            DefaultBrushPreset::Scumble,
            DefaultBrushPreset::Spatter,
        ];
        for preset in DefaultBrushPreset::ALL {
            let mut brush = default_brush(preset);
            brush.taper.mode = TaperMode::Auto;
            let mode = if fixed.contains(&preset) { TaperMode::Fixed } else { TaperMode::Auto };
            let expected = BrushTaper { mode, fixed_widths: [BrushTaper::AUTO_WIDTHS; 2], pointiness: BrushTaper::AUTO_POINTINESS, ..brush.taper };
            assert_eq!(brush.taper_for_input(false), expected, "{preset:?}");
            assert_eq!(brush.taper_for_input(true).mode, TaperMode::Off, "{preset:?}");
            let read: BrushSnapshot = serde_json::from_slice(&serde_json::to_vec(&brush).unwrap()).unwrap();
            assert_eq!(read.taper_for_input(false), expected, "{preset:?} after a JSON round trip");
        }

        let airbrush = default_brush(DefaultBrushPreset::Airbrush);
        let own = BrushSnapshot {
            taper: BrushTaper { mode: TaperMode::Auto, ..airbrush.taper },
            options: Some(Arc::new(BrushOptions { screen_size: true, ..BrushOptions::default() })),
            ..airbrush.clone()
        };
        assert_eq!(own.taper_for_input(false).mode, TaperMode::Fixed, "own options keep the preset's ends");
        assert_eq!(airbrush.options, None);
        let mut value = serde_json::to_value(&airbrush).unwrap();
        value.as_object_mut().unwrap().remove("fixed_auto_taper");
        let older: BrushSnapshot = serde_json::from_value(value).unwrap();
        assert!(!older.fixed_auto_taper);
        assert!(serde_json::to_value(BrushSnapshot::default()).unwrap().get("fixed_auto_taper").is_none());
    }

    #[test]
    fn liquify_presets_use_their_modes_and_crystals_distorts() {
        for (preset, mode) in [
            (DefaultBrushPreset::LiquifyPush, LiquifyMode::Push),
            (DefaultBrushPreset::LiquifyTwirl, LiquifyMode::TwirlCounterclockwise),
            (DefaultBrushPreset::LiquifyTwirlClockwise, LiquifyMode::TwirlClockwise),
            (DefaultBrushPreset::LiquifyPinch, LiquifyMode::Pinch),
            (DefaultBrushPreset::LiquifyExpand, LiquifyMode::Expand),
            (DefaultBrushPreset::LiquifyCrystals, LiquifyMode::Crystals),
        ] {
            let brush = default_brush(preset);
            assert_eq!(brush.execution, BrushExecution::Liquify, "{preset:?}");
            assert_eq!(brush.deform.mode, mode, "{preset:?}");
            assert!(brush.deform.strength > 0., "{preset:?}");
        }
        assert!(default_brush(DefaultBrushPreset::LiquifyCrystals).deform.distortion > 0.);
    }

    #[test]
    fn every_builtin_is_valid() {
        for preset in DefaultBrushPreset::ALL {
            default_brush(preset).validate().unwrap();
        }
    }

    #[test]
    fn dry_authoring_values_roundtrip_and_reject_undefined_contact_fields() {
        let mut brush = default_brush(DefaultBrushPreset::Charcoal);
        let bytes = serde_json::to_vec(&brush).unwrap();
        let decoded: BrushSnapshot = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(decoded, brush);
        let model = brush.contact.unwrap().dry.unwrap();
        assert_eq!(model.pose(0.), model.poses[0]);
        assert_eq!(model.pose(40f32.to_radians()), model.poses[1]);
        assert_eq!(model.pose(60f32.to_radians()), model.poses[2]);
        for (softness, relief) in [(0., 0.), (f32::NAN, 0.), (0.07, -0.01), (0.07, f32::INFINITY)] {
            let dry = brush.contact.as_mut().unwrap().dry.as_mut().unwrap();
            dry.softness = softness;
            dry.poses[1].relief[0] = relief;
            assert!(brush.validate().is_err());
        }
        let mut smudging = default_brush(DefaultBrushPreset::Charcoal);
        smudging.execution = BrushExecution::Smudge;
        assert!(smudging.validate().is_err());
    }

    #[test]
    fn painter_presets_do_not_restart_texture_at_each_dab() {
        for preset in [
            DefaultBrushPreset::TexturedFlat,
            DefaultBrushPreset::DryScumble,
            DefaultBrushPreset::PastelBlock,
            DefaultBrushPreset::TransparentGlaze,
            DefaultBrushPreset::LoadedOil,
            DefaultBrushPreset::PaletteKnife,
            DefaultBrushPreset::NaturalBlender,
        ] {
            let brush = default_brush(preset);
            if let Some(dry) = brush.contact.and_then(|c| c.dry) {
                assert!(dry.corner > 0., "{preset:?}: flat stick contact");
            } else {
                assert_eq!(brush.tip, BrushTip::AnalyticEllipse, "{preset:?}");
            }
            let grain = brush.grain.expect("painter preset must provide grain");
            assert!(grain.depth > 0.0, "{preset:?}");
        }
    }

    #[test]
    fn watercolor_presets_match_table_order_and_resolved_a14_values() {
        use std::collections::BTreeSet;
        assert_eq!(DefaultBrushPreset::ALL.len(), 182);
        let unique: BTreeSet<u32> = DefaultBrushPreset::ALL.into_iter().map(|p| p as u32).collect();
        assert_eq!(unique.len(), 182);

        type Row = (DefaultBrushPreset, u32, WatercolorTip, f32, f32, f32, f32, f32, f32, f32, f32, f32, f32);
        let expected: [Row; 13] = [
            (DefaultBrushPreset::WatercolorWash, 20, WatercolorTip::Round, 64.0, 1.0, 4.0, 0.8, 0.5, 1.8, 1.0, 1.0, 1.0, 1.0),
            (DefaultBrushPreset::Mop, 71, WatercolorTip::Mop, 160.0, 1.0, 1.5, 0.55, 0.45, 3.0, 0.8, 0.5, 0.3, 0.5),
            (DefaultBrushPreset::WatercolorDetail, 67, WatercolorTip::Round, 20.0, 1.0, 4.0, 0.7, 0.85, 1.5, 1.0, 0.5, 0.5, 0.5),
            (DefaultBrushPreset::WetWatercolor, 21, WatercolorTip::Round, 80.0, 1.0, 4.0, 1.0, 0.55, 1.4, 0.6, 0.6, 0.6, 1.0),
            (DefaultBrushPreset::FlatWash, 70, WatercolorTip::Flat, 96.0, 0.0, 4.0, 0.7, 0.5, 1.2, 1.0, 0.8, 0.8, 1.0),
            (DefaultBrushPreset::WatercolorGlaze, 68, WatercolorTip::Round, 96.0, 1.0, 4.0, 0.6, 0.33, 1.6, 0.3, 0.4, 0.3, 0.3),
            (DefaultBrushPreset::DryBrush, 76, WatercolorTip::Round, 80.0, 1.0, 4.0, 0.25, 0.95, 1.0, 1.0, 1.5, 1.0, 1.0),
            (DefaultBrushPreset::Rigger, 73, WatercolorTip::Rigger, 24.0, 1.0, 4.0, 0.9, 0.9, 2.5, 0.6, 0.6, 0.5, 0.5),
            (DefaultBrushPreset::ClearWater, 69, WatercolorTip::Round, 64.0, 1.0, 4.0, 0.7, 0.0, 1.0, 1.0, 1.0, 1.0, 1.0),
            (DefaultBrushPreset::LiftingBrush, 75, WatercolorTip::Round, 64.0, 1.0, 4.0, 0.12, 0.0, 1.0, 1.5, 1.0, 0.0, 1.0),
            (DefaultBrushPreset::Filbert, 72, WatercolorTip::Filbert, 110.0, 0.0, 2.5, 0.75, 0.48, 1.0, 1.0, 0.8, 0.4, 1.0),
            (DefaultBrushPreset::Charger, 74, WatercolorTip::Round, 56.0, 1.0, 4.0, 1.0, watercolor_strength(0.53), 4.0, 0.408, 1.12, 0.8, 0.5),
            (DefaultBrushPreset::InkWash, 88, WatercolorTip::Round, 96.0, 1.0, 4.0, 0.85, watercolor_strength(0.22), 2.5, 0.21, 0.4, 1.15, 0.65),
        ];

        let actual_order: Vec<u32> = DefaultBrushPreset::ALL
            .into_iter()
            .filter(|&p| default_brush(p).execution == BrushExecution::Watercolor)
            .map(|p| p as u32)
            .collect();
        let expected_order: Vec<u32> = expected.iter().map(|row| row.1).collect();
        assert_eq!(actual_order, expected_order);

        for (preset, id, tip, diameter, follow, sharpness, load, strength, capacity, pull, char_k, ridge, hair_drag) in expected {
            assert_eq!(preset as u32, id);
            let brush = default_brush(preset);
            brush.validate().unwrap();
            assert_eq!(brush.tip, BrushTip::AnalyticEllipse, "{preset:?}");
            assert_eq!(brush.shape.watercolor_tip, tip, "{preset:?}");
            assert_eq!(brush.diameter, diameter, "{preset:?}");
            assert_eq!(brush.shape.follow_direction, follow, "{preset:?}");
            assert!((1.5 + 2.5 * brush.hardness - sharpness).abs() < 1e-5, "{preset:?}");
            assert_eq!(brush.opacity, 1.0, "{preset:?}");
            let expected_flow = if preset == DefaultBrushPreset::InkWash { 0.62 } else { 0.54 };
            assert!((brush.flow - expected_flow).abs() < 1e-6, "{preset:?}");
            assert!(brush.spacing <= 0.03125, "{preset:?}");

            let transport = brush.transport.expect("watercolor transport");
            assert!((transport.water_load - load).abs() < 1e-6, "{preset:?}");
            assert!((transport.capacity - capacity).abs() < 1e-6, "{preset:?}");
            assert!((brush.wet_mix.amount_of_paint - strength.powf(1.5)).abs() < 1e-6, "{preset:?}");
            assert!((watercolor_strength(brush.wet_mix.amount_of_paint) - strength).abs() < 1e-6, "{preset:?}");
            assert_eq!(brush.wet_mix.density, 1.0, "{preset:?}");
            assert_eq!(brush.wet_mix.dilution, if strength > 0.0 { 0.0 } else { 1.0 }, "{preset:?} colourless only without Strength");
            let resolved_pull = (0.6 + 1.8 * brush.wet_mix.pull) * transport.pull_scale;
            assert!((resolved_pull - pull).abs() < 1e-5, "{preset:?}: {resolved_pull} vs {pull}");

            let contact = brush.contact.expect("watercolor contact");
            let (fibers, roughness, scale, gain) = match preset {
                DefaultBrushPreset::Charger => (18.0, 0.68, 11.0, 0.4),
                DefaultBrushPreset::InkWash => (30.0, 0.2, 24.0, BrushContact::default().pressure_gain),
                _ => (14.0, 0.2, 24.0, BrushContact::default().pressure_gain),
            };
            assert_eq!(contact.fibers, fibers, "{preset:?}");
            assert_eq!(contact.edge_roughness, roughness, "{preset:?}");
            assert_eq!(contact.edge_scale, scale, "{preset:?}");
            assert_eq!(contact.pressure_gain, gain, "{preset:?}");
            assert!((contact.fiber_strength / WATERCOLOR_FIBER_PER_CHARACTER - char_k).abs() < 1e-5, "{preset:?}");
            assert!((contact.ridge - ridge).abs() < 1e-5, "{preset:?}");
            assert!((contact.hair_drag - hair_drag).abs() < 1e-5, "{preset:?}");
        }
    }

    #[test]
    fn watercolor_strength_is_paint_load_to_the_power_one_and_a_half() {
        for (strength, amount) in [(0.0, 0.0), (0.25, 0.125), (0.5, 0.353_553_4), (0.75, 0.649_519), (1.0, 1.0)] {
            assert!((watercolor_paint_amount(strength) - amount).abs() < 1e-6, "{strength}");
            assert!((watercolor_strength(amount) - strength).abs() < 1e-6, "{strength}");
        }
    }

    #[test]
    fn watercolor_saved_fields_default_on_old_json_and_validate() {
        let brush = default_brush(DefaultBrushPreset::Filbert);
        let mut value = serde_json::to_value(&brush).unwrap();
        value["shape"].as_object_mut().unwrap().remove("watercolor_tip");
        value["transport"].as_object_mut().unwrap().remove("capacity");
        value["transport"].as_object_mut().unwrap().remove("pull_scale");
        value["contact"].as_object_mut().unwrap().remove("ridge");
        value["contact"].as_object_mut().unwrap().remove("hair_drag");
        for (key, saved) in [("conductance", serde_json::json!("builtin:brush-transport/long-broad-v1")), ("scale", 0.25.into()),
            ("rotation_radians", 0.5.into()), ("contrast", 0.75.into()), ("wet_flow", 0.78.into()), ("dry_flow", 0.1.into()), ("distance", 21.into())] {
            value["transport"][key] = saved;
        }
        let legacy: BrushSnapshot = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(legacy.shape.watercolor_tip, WatercolorTip::Round);
        assert_eq!(legacy.transport.as_ref().unwrap().capacity, 1.0);
        assert_eq!(legacy.transport.as_ref().unwrap().pull_scale, 1.0);
        assert_eq!(legacy.transport.as_ref().unwrap().water_load, brush.transport.as_ref().unwrap().water_load);
        assert_eq!(legacy.contact.unwrap().ridge, 1.0);
        assert_eq!(legacy.contact.unwrap().hair_drag, 1.0);
        legacy.validate().unwrap();

        value["shape"]["watercolor_tip"] = serde_json::json!("FutureFan");
        value["transport"]["capacity"] = serde_json::json!("bad");
        value["transport"]["pull_scale"] = serde_json::Value::Null;
        value["contact"]["ridge"] = serde_json::json!({"unexpected": true});
        value["contact"]["hair_drag"] = serde_json::json!("bad");
        let tolerant: BrushSnapshot = serde_json::from_value(value).unwrap();
        assert_eq!(tolerant.shape.watercolor_tip, WatercolorTip::Round);
        assert_eq!(tolerant.transport.as_ref().unwrap().capacity, 1.0);
        assert_eq!(tolerant.transport.as_ref().unwrap().pull_scale, 1.0);
        assert_eq!(tolerant.contact.unwrap().ridge, 1.0);
        assert_eq!(tolerant.contact.unwrap().hair_drag, 1.0);

        for invalid in [
            |b: &mut BrushSnapshot| b.transport.as_mut().unwrap().capacity = 0.0,
            |b: &mut BrushSnapshot| b.transport.as_mut().unwrap().capacity = f32::NAN,
            |b: &mut BrushSnapshot| b.transport.as_mut().unwrap().pull_scale = -0.1,
            |b: &mut BrushSnapshot| b.contact.as_mut().unwrap().ridge = -0.1,
            |b: &mut BrushSnapshot| b.contact.as_mut().unwrap().hair_drag = 5.0,
        ] {
            let mut bad = brush.clone();
            invalid(&mut bad);
            assert!(bad.validate().is_err());
        }
    }

    #[test]
    fn a_blender_saved_as_grainy_opens_as_soft() {
        let brush = default_brush(DefaultBrushPreset::GrainyBlender);
        let mut saved = serde_json::to_value(&brush).unwrap();
        saved["blender"]["kind"] = "Grainy".into();
        assert_eq!(serde_json::from_value::<BrushSnapshot>(saved).unwrap(), brush);
    }

    #[test]
    fn builtin_color_mixing_defaults_match_pigment_split() {
        use DefaultBrushPreset as P;
        let paint = [
            P::WetRound,
            P::OpaqueGouache,
            P::LoadedOil,
            P::PaletteKnife,
            P::WetBlender,
            P::ColorMixer,
            P::MixingBrush,
            P::Smudge,
            P::NaturalBlender,
            P::BristleBlender,
            P::PainterlyBlender,
            P::CombBlender,
            P::OilStick,
            P::Bright,
            P::TexturedSmear,
            P::CanvasSmear,
            P::StreakySmear,
            P::WatercolorBlender,
            P::GouacheFlat,
            P::AcrylicRound,
            P::Scrub,
            P::Spotter,
            P::AllaPrima,
            P::HogFlat,
            P::BristlePaintbrush,
            P::Mongoose,
            P::PaintingKnife,
            P::TeaGouacheWash,
            P::CoffeeGouacheWash,
            P::SoftLayeredGouache,
            P::DoubleLoadedAcrylicFlat,
            P::ScatteredGouache,
            P::AcrylicFan,
            P::BristleDab,
            P::OilFineRound,
            P::OilGlaze,
            P::SoftBlender,
            P::GrainyBlender,
            P::BlendingKnife,
            P::BlendingStump,
            P::Tissue,
            P::Chamois,
            P::SplitPickup,
            P::CharcoalPalmRub,
            P::Halftone,
            P::Flint,
            P::CrumblingCharcoal,
            P::Crosshatch,
            P::Hatching,
            P::PaintRoller,
            P::Mistley,
            P::Inkpen,
            P::BlackboardChalk,
            P::FlakySpray,
            P::PavementChalk,
            P::ParallelLines,
            P::Worstead,
            P::Leafield,
            P::Rake,
            P::BroadCharcoal,
            P::PorousGouache,
            P::GranulatingWash,
            P::DraggedCharcoal,
            P::CurlingSmoke,
            P::DryScript,
            P::WornHalftone,
            P::DryFlat,
            P::CharcoalVeil,
        ];
        let oklab = [
            P::Blur,
            P::TextureBlender,
            P::HueBlender,
            P::Sharpen,
            P::ScatterBlender,
            P::CrystalBlender,
            P::Marbling,
            P::DitherBlender,
        ];
        for preset in P::ALL {
            let brush = default_brush(preset);
            let expected = if paint.contains(&preset) {
                ColorMixSpace::Paint
            } else if oklab.contains(&preset) {
                ColorMixSpace::Oklab
            } else {
                ColorMixSpace::LinearRgb
            };
            assert_eq!(brush.wet_mix.mix_space, expected, "{preset:?}");
        }
    }

    #[test]
    fn hard_eraser_keeps_full_width_across_pressure_while_eraser_varies() {
        let diameter_at = |brush: &BrushSnapshot, pressure: f32| {
            let mut diameter = brush.diameter;
            for mapping in brush.mappings.iter().filter(|m| {
                m.sensor == BrushSensor::Pressure && m.target == BrushTarget::Diameter
            }) {
                let span = (mapping.input_max - mapping.input_min).max(f32::EPSILON);
                let input = ((pressure - mapping.input_min) / span).clamp(0.0, 1.0);
                let out = mapping.curve.sample(input) * mapping.output_scale + mapping.output_bias;
                diameter = match mapping.combine {
                    BrushCombine::Replace => out,
                    BrushCombine::Add => diameter + out,
                    BrushCombine::Multiply => diameter * out,
                };
            }
            diameter
        };
        let hard = default_brush(DefaultBrushPreset::HardEraser);
        assert!(hard.mappings.is_empty());
        assert_eq!((hard.hardness, hard.flow), (1.0, 1.0));
        assert_eq!(diameter_at(&hard, 0.15), hard.diameter);
        assert_eq!(diameter_at(&hard, 1.0), hard.diameter);

        let eraser = default_brush(DefaultBrushPreset::Eraser);
        assert!(diameter_at(&eraser, 0.15) < diameter_at(&eraser, 1.0));
    }
}
