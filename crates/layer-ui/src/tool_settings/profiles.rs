use super::{ANGLE_FOLLOW, ANTI_ALIASING, GRAIN_PLACEMENT, TAPER, THINNEST_LINE, chisel};
use crate::{BrushType, SettingHome};
use layer_core::{BlenderKind, BrushExecution, BrushSnapshot, DefaultBrushPreset, LiquifyMode};

type Ids = &'static [&'static str];

#[derive(Clone, Copy, Debug)]
pub(crate) struct ControlProfile {
    pub primary: Ids,
    pub panel: Ids,
}

impl ControlProfile {
    pub fn primary_rank(&self, setting: &str) -> Option<usize> {
        self.primary.iter().position(|&id| id == setting)
    }

    pub fn section(&self, setting: &str, brush: &BrushSnapshot) -> Option<(usize, SettingHome)> {
        if brush.execution != BrushExecution::Smudge || self.primary_rank(setting).is_some() { return None; }
        ["grit", "streaks", "grain_depth", "spread", "pull"].iter().position(|id| *id == setting).map(|place| (place, SettingHome::Blender))
    }
}

pub(crate) fn control_profile(preset: u32, brush: &BrushSnapshot) -> ControlProfile {
    let stock = crate::tools::preset(preset).ok().filter(|&preset| keeps_its_kind(&crate::tools::defaults(preset), brush));
    let stock = stock.or_else(|| stand_in(brush));
    let (primary, panel) = stock.map_or_else(|| by_type(brush), by_preset);
    ControlProfile { primary, panel }
}

fn keeps_its_kind(stock: &BrushSnapshot, brush: &BrushSnapshot) -> bool {
    BrushType::of(stock) == BrushType::of(brush) && stock.execution == brush.execution && match brush.execution {
        BrushExecution::Smudge => stock.blender.kind == brush.blender.kind,
        BrushExecution::Liquify => stock.deform.mode == brush.deform.mode,
        BrushExecution::Watercolor => chisel(stock) == chisel(brush),
        _ => true,
    }
}

fn stand_in(brush: &BrushSnapshot) -> Option<DefaultBrushPreset> {
    match brush.execution {
        BrushExecution::Smudge => Some(blender(brush.blender.kind)),
        BrushExecution::Liquify => LIQUIFIERS.into_iter().find(|(mode, _)| *mode == brush.deform.mode).map(|(_, preset)| preset),
        _ => None,
    }
}

pub(super) fn blender(kind: BlenderKind) -> DefaultBrushPreset {
    use DefaultBrushPreset::*;
    match kind {
        BlenderKind::Soft => SoftBlender,
        BlenderKind::Blur => Blur,
        BlenderKind::Sharpen => Sharpen,
        BlenderKind::Bristle => BristleBlender,
        BlenderKind::TextureKeeping => TextureBlender,
        BlenderKind::Hue => HueBlender,
        BlenderKind::Knife => BlendingKnife,
        BlenderKind::Scatter => ScatterBlender,
        BlenderKind::Painterly => PainterlyBlender,
        BlenderKind::Crystal => CrystalBlender,
        BlenderKind::Marbling => Marbling,
        BlenderKind::Comb => CombBlender,
        BlenderKind::Dither => DitherBlender,
    }
}

pub(super) const LIQUIFIERS: [(LiquifyMode, DefaultBrushPreset); 8] = [
    (LiquifyMode::Push, DefaultBrushPreset::LiquifyPush),
    (LiquifyMode::TwirlCounterclockwise, DefaultBrushPreset::LiquifyTwirl),
    (LiquifyMode::TwirlClockwise, DefaultBrushPreset::LiquifyTwirlClockwise),
    (LiquifyMode::Pinch, DefaultBrushPreset::LiquifyPinch),
    (LiquifyMode::Expand, DefaultBrushPreset::LiquifyExpand),
    (LiquifyMode::Crystals, DefaultBrushPreset::LiquifyCrystals),
    (LiquifyMode::Edge, DefaultBrushPreset::LiquifyEdge),
    (LiquifyMode::Reconstruct, DefaultBrushPreset::LiquifyReconstruct),
];

fn by_type(brush: &BrushSnapshot) -> (Ids, Ids) {
    match BrushType::of(brush) {
        Some(BrushType::DryMedia) => (&["grain_depth", "material_hardness"], &[TAPER]),
        Some(BrushType::Ink) => (&["smoothing_strength"], &[THINNEST_LINE, TAPER]),
        Some(BrushType::Watercolor) if chisel(brush) => (&["angle", "water_load"], &["watercolor_capacity", ANGLE_FOLLOW]),
        Some(BrushType::Watercolor) => (&["water_load", "watercolor_capacity"], &[]),
        Some(BrushType::Stamp) if brush.tip.is_mask() => (&["spacing"], &[]),
        _ => (&["hardness"], &[]),
    }
}

fn by_preset(preset: DefaultBrushPreset) -> (Ids, Ids) {
    use DefaultBrushPreset::*;
    match preset {
        GPen | MaruPen | KaburaPen | Fude => (&["smoothing_strength"], &[THINNEST_LINE, TAPER, ANTI_ALIASING]),
        Pencil | CharcoalPencil => (&["material_hardness"], &["grain_depth"]),
        Eraser => (&["hardness"], &[ANTI_ALIASING, THINNEST_LINE]),
        Paintbrush | DualTexture | LeanOilWash => (&["hardness"], &["grain_depth"]),
        Airbrush => (&["hardness", "timed_emission"], &[THINNEST_LINE]),
        Chalk => (&["grain_depth"], &[]),
        Marker => (&["hardness"], &["roundness", "angle", TAPER]),
        Spray => (&["spacing"], &["count", "scatter_across"]),
        Smudge | Blur | Sharpen => (&["spread"], &["hardness"]),
        WetRound | LoadedOil | PaletteKnife | MixingBrush => (&["charge", "pull"], &[]),
        LiquifyPush | MultiplyGlaze | TexturedFlat | DryScumble | TransparentGlaze | CloneStamp | HealingBrush | SpotHealingBrush | HardEraser | SoftEraser => (&["hardness"], &[]),
        LiquifyTwirl | LiquifyTwirlClockwise => (&["hardness", "timed_emission"], &[]),
        PastelBlock => (&["angle", "grain_depth"], &[]),
        OpaqueGouache => (&["pull", "grain_depth"], &[]),
        WatercolorWash => (&["water_load", "watercolor_capacity"], &[THINNEST_LINE]),
        WetWatercolor | Mop | InkWash => (&["water_load", "watercolor_capacity"], &["watercolor_edge_softness"]),
        NaturalBlender => (&["pull", "spread"], &["hardness"]),
        PointyPencil | Mechanical => (&["smoothing_strength"], &[THINNEST_LINE, TAPER]),
        BrushNib => (&["smoothing_strength"], &[THINNEST_LINE]),
        ShadingPencil => (&["grain_depth", "material_hardness"], &[TAPER]),
        Charcoal | ColorLead => (&["grain_depth", "material_hardness"], &[]),
        RoughGPen => (&["smoothing_strength", "edge_roughness"], &[THINNEST_LINE, TAPER, ANTI_ALIASING]),
        CalligraphyPen => (&["angle", "smoothing_strength"], &["roundness", ANGLE_FOLLOW]),
        AntiquePen => (&["smoothing_strength", "angle"], &[THINNEST_LINE, TAPER]),
        RealisticPen | BrushedInk => (&["hardness"], &[TAPER]),
        WetInk => (&["smoothing_strength", "edge_roughness"], &[THINNEST_LINE]),
        BlottyInk => (&["edge_roughness", "edge_size"], &[THINNEST_LINE]),
        BristlePaintbrush => (&["second_strength", "pull"], &["angle", "charge"]),
        LiquifyPinch => (&["timed_emission", "roundness"], &[]),
        LiquifyExpand => (&["hardness", "timed_emission"], &["roundness"]),
        LiquifyCrystals => (&["spacing"], &["timed_emission"]),
        Crayon | GrainPencil | DeepCharcoal => (&["grain_depth"], &["material_hardness"]),
        Monoline => (&["smoothing_strength"], &["corner_sharpness", ANTI_ALIASING]),
        SoftBlender => (&["spread", "pull"], &["hardness"]),
        BristleBlender => (&["streaks", "spread"], &[]),
        GrainyBlender => (&["grain_depth", "spread"], &["pull"]),
        ScatterBlender => (&["spread", "scatter_cell_size"], &[]),
        PainterlyBlender => (&["pull", "detail"], &[]),
        CrystalBlender => (&["cell_size", "spread"], &[]),
        Marbling => (&["swirl", "swirl_size"], &["pull"]),
        CombBlender => (&["edge_keeping", "spread"], &[]),
        DitherBlender => (&["dither_cell_size", "spread"], &[]),
        BlendingKnife => (&["angle", "streaks"], &["roundness"]),
        WetBlender => (&["persistence", "average_pickup"], &["hardness"]),
        ColorMixer => (&["average_pickup", "persistence"], &["hardness"]),
        TextureBlender => (&["texture_kept", "detail_size", "spread"], &[]),
        HueBlender => (&["blend_lightness", "spread"], &[]),
        LiquifyEdge => (&[], &[]),
        LiquifyReconstruct => (&["hardness"], &["timed_emission"]),
        BlendingStump => (&["pull", "spread"], &["roundness", "hardness", "grain_depth"]),
        Tissue => (&["spread"], &["roundness", "grain_depth"]),
        WatercolorDetail => (&["water_load"], &[THINNEST_LINE, "watercolor_capacity"]),
        WatercolorGlaze | ClearWater | LiftingBrush | DryBrush => (&["water_load", "watercolor_capacity"], &[]),
        FlatWash => (&["angle", "water_load"], &["watercolor_capacity", ANGLE_FOLLOW]),
        Filbert => (&["angle", "water_load"], &["watercolor_capacity", ANGLE_FOLLOW, THINNEST_LINE]),
        Rigger => (&["water_load"], &[THINNEST_LINE]),
        Charger => (&["water_load"], &["watercolor_edge_softness"]),
        Woodless | LightCharcoal => (&["material_hardness", "grain_depth"], &[]),
        FountainPen => (&["angle", "smoothing_strength"], &[THINNEST_LINE, TAPER]),
        FlyingWhite => (&["falloff_distance", "grain_texture_width"], &["angle"]),
        Sketcher => (&["angle", "smoothing_strength"], &["grain_scale", TAPER]),
        Chisel | PaintMarkerChisel => (&["angle", "smoothing_strength"], &["roundness"]),
        BulletTip | PermanentFineMarker => (&["smoothing_strength"], &[]),
        PaintMarker => (&["grain_depth", "smoothing_strength"], &[]),
        Smoky => (&["grain_depth", "grain_scale"], &[]),
        PowderPastel | PavementChalk => (&["grain_scale"], &[]),
        OilStick => (&["pull", "charge"], &["angle"]),
        Scumble => (&["grain_texture_width", "angle"], &[ANGLE_FOLLOW, "falloff_distance"]),
        Bright => (&["pull", "charge"], &["angle", "grain_texture_width", "charge_depletion"]),
        SprayCan => (&["scatter_across", "timed_emission"], &["roundness"]),
        Spatter | ToothbrushSpray => (&["scatter_across", "count"], &["size_jitter"]),
        TexturedSmear => (&["grain_scale", "grain_depth"], &[]),
        CanvasSmear => (&["grain_depth", "grain_scale"], &["hardness"]),
        StreakySmear => (&["falloff_distance", "angle"], &[ANGLE_FOLLOW]),
        GouacheFlat => (&["pull", "charge"], &["angle", "charge_depletion"]),
        AcrylicRound => (&["pull", "charge"], &["falloff_distance", "grain_texture_width"]),
        Scrub => (&["pull", "charge"], &["grain_scale", "scatter_across", "grain_depth"]),
        Spotter => (&["pull", "charge"], &["grain_repeat_length", "angle", GRAIN_PLACEMENT]),
        AllaPrima => (&["pull", "charge"], &["grain_texture_width", "charge_depletion", "angle"]),
        HogFlat => (&["pull", "charge"], &["falloff_distance", "angle", "grain_texture_width"]),
        Mongoose => (&["pull", "charge"], &["falloff_distance", "grain_contact_rim_relief", ANGLE_FOLLOW]),
        PaintingKnife => (&["angle", "pull"], &["charge", "charge_depletion", ANGLE_FOLLOW]),
        InkSplash => (&["scatter_across", "spacing"], &["size_jitter", "roundness"]),
        DryChiselMarker => (&["angle", "streak_count"], &[]),
        TeaGouacheWash | CoffeeGouacheWash => (&["dilution", "wet_edge"], &["pull", "grain_depth"]),
        SoftLayeredGouache => (&["pull", "charge"], &["angle", "grain_edge_softness"]),
        DoubleLoadedAcrylicFlat => (&["second_strength", "angle"], &["pull", "charge"]),
        ScatteredGouache => (&["scatter_across", "spacing"], &["size_jitter", "rotation_jitter", "stamp_hue_jitter"]),
        AcrylicFan => (&["angle"], &[ANGLE_FOLLOW, "falloff_distance"]),
        BristleDab => (&["spacing", "pull"], &["charge", "rotation_jitter"]),
        OilFineRound => (&["pull", "charge"], &[THINNEST_LINE]),
        OilGlaze => (&["pull", "charge"], &[]),
        HeavySplash => (&["count", "scatter_across"], &["size_jitter", "roundness"]),
        FlicksFlecks => (&["scatter_across", "roundness"], &["spacing", "size_jitter"]),
        SeaSponge => (&["spacing"], &["rotation_jitter", "size_jitter", "stamp_secondary_jitter"]),
        MistyGrain => (&["grain_scale", "alpha_threshold"], &["scatter_across"]),
        FloodedReedPen => (&["angle", "smoothing_strength"], &["edge_roughness"]),
        SplitPickup => (&["angle", "average_pickup"], &["persistence", ANGLE_FOLLOW]),
        CharcoalDust => (&["count", "second_size_offset"], &["scatter_across"]),
        CharcoalPalmRub => (&["spread", "pull"], &["grain_depth"]),
        PastelPencil => (&["material_hardness", "grain_depth"], &[THINNEST_LINE, TAPER]),
        PastelStipple => (&["count", "scatter_across"], &["size_jitter"]),
        FineDaggerAirbrush => (&["hardness"], &[THINNEST_LINE, TAPER]),
        BlottyInkFlooded => (&["edge_roughness", "edge_size"], &["size_jitter"]),
        Drafting4H => (&["smoothing_strength"], &[THINNEST_LINE, "material_hardness", TAPER]),
        BlockEraser => (&["angle", "thickness"], &[ANTI_ALIASING]),
        KneadedEraser => (&["roundness", "grain_paper_tooth"], &[]),
        Chamois => (&["spread", "grain_depth"], &["roundness"]),
        Scrape => (&["angle", "grain_texture_width"], &["grain_repeat_length", ANGLE_FOLLOW]),
        TornPaper => (&["grain_repeat_length"], &[ANGLE_FOLLOW]),
        PaperTowel => (&["grain_contrast", "grain_repeat_length"], &["roundness"]),
        Sumi => (&["falloff_distance"], &["grain_contact_rim_relief", THINNEST_LINE, TAPER]),
        WatercolorBlender => (&["spread"], &[]),
        WetSumi => (&["dilution", "grain_edge_softness"], &[ANGLE_FOLLOW, TAPER]),
        SplitEdgeSumi => (&["grain_edge_softness"], &[ANGLE_FOLLOW, TAPER]),
        GrainySumi => (&["grain_paper_tooth", "grain_edge_softness"], &["angle"]),
        SplinterSumi => (&["grain_contact_rim_relief", "angle"], &["grain_interior_streaks"]),
        SplayedSumi => (&["grain_texture_width", "grain_spread_with_pressure"], &[ANGLE_FOLLOW]),
        FadingWash => (&["falloff_distance"], &[]),
        SplitLiner => (&["smoothing_strength", "grain_texture_width"], &["grain_spread_with_pressure", "grain_contact_rim_relief"]),
        BandedInk => (&["grain_texture_width", "angle"], &[GRAIN_PLACEMENT]),
        Halftone => (&["grain_scale", "grain_rotation"], &[]),
        Flint => (&["stamp_lightness_jitter", "spacing"], &["size_jitter", "rotation_jitter", "stamp_secondary_jitter"]),
        CrumblingCharcoal => (&["second_count", "second_size"], &[]),
        Crosshatch => (&["grain_rotation", "grain_scale"], &["second_grain_rotation", "second_strength"]),
        Hatching => (&["angle", "spacing"], &["roundness", "scatter_across", ANGLE_FOLLOW]),
        PaintRoller => (&["angle", "grain_scale"], &[ANGLE_FOLLOW, "falloff_distance"]),
        Mistley => (&["second_size", "second_flow"], &["scatter_across", "second_spacing"]),
        Inkpen => (&["smoothing_strength", "second_count"], &[THINNEST_LINE, TAPER]),
        BlackboardChalk => (&["angle", "grain_scale"], &[]),
        FlakySpray => (&["second_count", "second_size"], &["scatter_across"]),
        ParallelLines => (&["grain_texture_width", "smoothing_strength"], &[GRAIN_PLACEMENT]),
        Worstead => (&["grain_rotation", "grain_scale"], &[GRAIN_PLACEMENT, "grain_contrast"]),
        Leafield => (&["stamp_hue_jitter", "spacing"], &["stamp_lightness_jitter", "size_jitter", "rotation_jitter"]),
        Rake => (&["second_size", "angle"], &[ANGLE_FOLLOW, TAPER]),
        BroadCharcoal => (&["angle", "scatter_across"], &["grain_scale"]),
        PorousGouache => (&["grain_scale", "second_scatter_across"], &[]),
        GranulatingWash => (&["grain_scale", "wet_edge"], &["grain_contrast"]),
        DraggedCharcoal => (&["angle", "grain_texture_width"], &["second_grain_depth", GRAIN_PLACEMENT]),
        CurlingSmoke => (&["spacing", "falloff_distance"], &["angle", ANGLE_FOLLOW, "scatter_across"]),
        WaterMarker => (&["charge", "wet_edge"], &["second_grain_contrast"]),
        DryScript => (&["smoothing_strength", "falloff_distance"], &[THINNEST_LINE, TAPER]),
        WornHalftone => (&["grain_scale", "grain_rotation"], &["second_strength", "second_grain_scale"]),
        DryFlat => (&["falloff_distance", "angle"], &["grain_texture_width", ANGLE_FOLLOW]),
        CharcoalVeil => (&["grain_contact_rim_relief", "grain_scale"], &[]),
    }
}
