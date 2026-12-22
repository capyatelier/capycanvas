use crate::localization::MessageId;
use layer_core::{BlenderKind, LiquifyMode};

pub(crate) struct ControlProfile {
    pub primary: &'static [&'static str],
    pub panel: &'static [&'static str],
    pub sections: &'static [(&'static str, MessageId)],
}

impl ControlProfile {
    pub const fn new(primary: &'static [&'static str], panel: &'static [&'static str]) -> Self {
        Self { primary, panel, sections: &[] }
    }

    pub const fn with_sections(
        primary: &'static [&'static str],
        panel: &'static [&'static str],
        sections: &'static [(&'static str, MessageId)],
    ) -> Self {
        Self { primary, panel, sections }
    }

    pub fn primary_rank(&self, setting: &str) -> Option<usize> {
        self.primary.iter().position(|&id| id == setting)
    }

    pub fn section(&self, setting: &str) -> Option<(usize, MessageId)> {
        self.sections.iter().enumerate().find(|(_, (id, _))| *id == setting).map(|(i, (_, group))| (i, *group))
    }
}

const B: MessageId = MessageId::TOOL_SETTING_GROUP_BLENDER;
const T: &str = super::TAPER;
const SOFT_SECTIONS: &[(&str, MessageId)] = &[("streaks", B), ("grain_depth", B)];
const PULL_BLENDER: &[(&str, MessageId)] = &[("pull", B)];

pub(crate) const DRY_PENCIL: ControlProfile = ControlProfile::new(&["grain_depth", "material_hardness"], &["opacity", T]);
pub(crate) const DRY_BLOCK: ControlProfile = ControlProfile::new(&["grain_depth", "material_hardness"], &["opacity"]);
pub(crate) const DRY_LINER: ControlProfile = ControlProfile::new(&["grain_depth", "smoothing_strength"], &["material_hardness", "opacity", T]);
pub(crate) const DRY_STIPPLE: ControlProfile = ControlProfile::new(&["count", "scatter_across"], &["spacing", "timed_emission", "size_jitter", "grain_depth"]);
pub(crate) const POWDER_CAKE: ControlProfile = ControlProfile::new(&["grain_depth"], &["grain_scale", "opacity"]);
pub(crate) const LINE_PEN: ControlProfile = ControlProfile::new(&["smoothing_strength"], &[T]);
pub(crate) const STUB_PEN: ControlProfile = ControlProfile::new(&["angle", "smoothing_strength"], &["roundness", T]);
pub(crate) const TEXTURED_MARKER: ControlProfile = ControlProfile::new(&["smoothing_strength"], &["grain_depth", "opacity"]);
pub(crate) const SCATTER_SPRAY: ControlProfile = ControlProfile::new(&["scatter_across", "spacing"], &["size_jitter", "scatter_along"]);
pub(crate) const GOUACHE_BODY: ControlProfile = ControlProfile::new(&["pull", "grain_depth"], &["charge", "dilution", "angle"]);
pub(crate) const GOUACHE_WASH: ControlProfile = ControlProfile::new(&["dilution", "pull"], &["grain_depth", "charge", "charge_depletion"]);
pub(crate) const LOADED_OIL: ControlProfile = ControlProfile::new(&["pull", "charge"], &["attack", "charge_depletion", "angle"]);
pub(crate) const HARDNESS_OPACITY: ControlProfile = ControlProfile::new(&["hardness"], &["opacity"]);
pub(crate) const GENERIC_MASK_STAMP: ControlProfile = ControlProfile::new(&["spacing"], &["opacity"]);
pub(crate) const BRISTLE_CONTACT: ControlProfile = ControlProfile::new(&["bristle_load", "bristle_scale"], &[]);
pub(crate) const GENERIC_WET: ControlProfile = ControlProfile::new(&["paint", "pull"], &[]);

pub(crate) const WATERCOLOR_ROUND: ControlProfile = ControlProfile::new(&["water_load"], &["pull", "watercolor_edge_softness", "watercolor_capacity", "watercolor_character_scale"]);
pub(crate) const WATERCOLOR_CHISEL: ControlProfile = ControlProfile::new(&["water_load", "angle"], &["pull", "watercolor_edge_softness", "watercolor_capacity", "watercolor_character_scale", "roundness"]);
pub(crate) const WATERCOLOR_RESERVOIR: ControlProfile = ControlProfile::new(&["water_load", "watercolor_capacity"], &["pull", "watercolor_edge_softness", "watercolor_character_scale"]);
pub(crate) const WATERCOLOR_LINER: ControlProfile = ControlProfile::new(&["water_load", "smoothing_strength"], &["pull", "watercolor_edge_softness", "watercolor_capacity", "watercolor_character_scale"]);

pub(crate) const BLENDER_GRAINY: ControlProfile = ControlProfile::with_sections(&["spread", "grain_depth"], &["pull", "hardness"], PULL_BLENDER);
pub(crate) const CHARCOAL_PALM_RUB: ControlProfile = ControlProfile::with_sections(&["pull", "spread"], &["grain_depth", "hardness"], SOFT_SECTIONS);
pub(crate) const WET_BLENDER: ControlProfile = ControlProfile::with_sections(
    &["pull", "dilution"],
    &["average_pickup", "persistence", "paint", "pressure_refill"],
    &[("average_pickup", B), ("paint", B), ("pressure_refill", B), ("persistence", B)],
);
pub(crate) const COLOR_MIXER: ControlProfile = ControlProfile::with_sections(
    &["pull", "average_pickup"],
    &["persistence", "paint", "dilution", "pressure_refill"],
    &[("persistence", B), ("paint", B), ("dilution", B), ("pressure_refill", B)],
);
pub(crate) const SPLIT_PICKUP: ControlProfile = ControlProfile::with_sections(
    &["pull", "average_pickup"],
    &["angle", "dilution", "roundness"],
    &[("dilution", B), ("paint", B), ("pressure_refill", B), ("persistence", B)],
);

pub(crate) fn for_blender(kind: BlenderKind) -> &'static ControlProfile {
    match kind {
        BlenderKind::Soft => &const { ControlProfile::with_sections(&["pull", "spread"], &["streaks", "hardness", "grain_depth"], SOFT_SECTIONS) },
        BlenderKind::Blur => &const { ControlProfile::new(&["spread"], &["hardness"]) },
        BlenderKind::Bristle => &const { ControlProfile::with_sections(&["pull", "streaks"], &["spread", "grain_depth", "hardness"], &[("spread", B), ("grain_depth", B)]) },
        BlenderKind::Knife => &const { ControlProfile::with_sections(&["pull", "streaks"], &["angle", "roundness", "grain_depth"], &[("grain_depth", B)]) },
        BlenderKind::TextureKeeping => &const { ControlProfile::with_sections(&["texture_kept", "detail_size", "spread"], &[], PULL_BLENDER) },
        BlenderKind::Hue => &const { ControlProfile::with_sections(&["blend_lightness", "spread"], &["pull", "hardness"], PULL_BLENDER) },
        BlenderKind::Painterly => &const { ControlProfile::with_sections(&["spread", "stretch"], &["pull", "hardness"], PULL_BLENDER) },
        BlenderKind::Comb => &const { ControlProfile::new(&["edge_keeping", "spread"], &["hardness"]) },
        BlenderKind::Scatter => &const { ControlProfile::with_sections(&["spread", "scatter_cell_size"], &["grit", "pull", "hardness"], &[("grit", B), ("pull", B)]) },
        BlenderKind::Sharpen => &const { ControlProfile::new(&["sharpness", "spread"], &["hardness"]) },
        BlenderKind::Marbling => &const { ControlProfile::with_sections(&["swirl", "swirl_size"], &["pull", "hardness"], PULL_BLENDER) },
        BlenderKind::Crystal => &const { ControlProfile::with_sections(&["cell_size", "stretch"], &["spread", "hardness"], &[("spread", B)]) },
        BlenderKind::Dither => &const { ControlProfile::new(&["spread", "dither_cell_size"], &["hardness"]) },
        BlenderKind::Grainy => &BLENDER_GRAINY,
    }
}

pub(crate) fn for_liquify(mode: LiquifyMode) -> &'static ControlProfile {
    match mode {
        LiquifyMode::Push => &const { ControlProfile::new(&["hardness", "momentum"], &["distortion"]) },
        LiquifyMode::Crystals => &const { ControlProfile::new(&["distortion", "hardness"], &["momentum", "timed_emission"]) },
        LiquifyMode::Reconstruct => &const { ControlProfile::new(&["hardness"], &["timed_emission"]) },
        LiquifyMode::TwirlCounterclockwise
        | LiquifyMode::TwirlClockwise
        | LiquifyMode::Pinch
        | LiquifyMode::Expand
        | LiquifyMode::Edge => &const { ControlProfile::new(&["hardness", "timed_emission"], &["momentum", "distortion"]) },
    }
}
