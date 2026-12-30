//! Tool/group identity and subtool memory. Hosts only render the resolved view.
use crate::*;
use layer_core::{BrushSnapshot, DefaultBrushPreset};
use std::{collections::BTreeMap, sync::Arc};
use crate::localization::{Localizer, MessageId, UiLanguage};

crate::variants! {
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum Tool {
        #[default]
        Pen,
        Pencil,
        Brush,
        Eraser,
        Airbrush,
        Blend,
        Liquify,
        Clone,
        Heal,
        SpotHeal,
    }
}
impl Tool {
    pub fn command(self) -> CommandId {
        match self {
            Self::Pen => CommandId::Pen,
            Self::Pencil => CommandId::Pencil,
            Self::Brush => CommandId::Brush,
            Self::Eraser => CommandId::Eraser,
            Self::Airbrush => CommandId::Airbrush,
            Self::Blend => CommandId::Blend,
            Self::Liquify => CommandId::Liquify,
            Self::Clone => CommandId::Clone,
            Self::Heal => CommandId::Heal,
            Self::SpotHeal => CommandId::SpotHeal,
        }
    }
    pub fn default_preset(self) -> u32 {
        ToolGroup::ALL.into_iter().flat_map(group_presets).find(|&id| tool(id) == self).unwrap()
    }
}
impl CommandId {
    pub fn paint_tool(self) -> Option<Tool> {
        Tool::ALL.into_iter().find(|tool| tool.command() == self)
    }
}

/// Repeated family keys cycle tools; direct command bindings still select one
/// tool. This keeps intentional cycling separate from shortcut conflicts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolFamily {
    Ink,
    Paint,
    Blend,
    Retouch,
    Fill,
}
impl ToolFamily {
    pub const ALL: [Self; 5] = [Self::Ink, Self::Paint, Self::Blend, Self::Retouch, Self::Fill];
    pub fn commands(self) -> &'static [CommandId] {
        match self {
            Self::Ink => &[CommandId::Pen, CommandId::Pencil],
            Self::Paint => &[CommandId::Brush, CommandId::Airbrush],
            Self::Blend => &[CommandId::Blend, CommandId::Liquify],
            Self::Retouch => &[CommandId::Clone, CommandId::Heal, CommandId::SpotHeal],
            Self::Fill => &[CommandId::Fill, CommandId::LassoFill, CommandId::EncloseFill, CommandId::PaintUnfilled],
        }
    }
    pub fn shortcut_id(self) -> &'static str {
        match self {
            Self::Ink => "tools.ink",
            Self::Paint => "tools.paint",
            Self::Blend => "tools.blend",
            Self::Retouch => "tools.retouch",
            Self::Fill => "tools.fill",
        }
    }
    pub fn message_id(self) -> MessageId {
        match self {
            Self::Ink => MessageId::TOOL_FAMILY_INK,
            Self::Paint => MessageId::TOOL_FAMILY_PAINT,
            Self::Blend => MessageId::TOOL_FAMILY_BLEND,
            Self::Retouch => MessageId::TOOL_FAMILY_RETOUCH,
            Self::Fill => MessageId::TOOL_FAMILY_FILL,
        }
    }
    pub fn localized_label(self, localizer: &Localizer) -> Arc<str> { localizer.text(self.message_id()) }
    pub fn label(self) -> Arc<str> { self.localized_label(&Localizer::shared(UiLanguage::English)) }
    pub fn for_command(command: CommandId) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|f| f.commands().contains(&command))
    }
}

macro_rules! tool_groups {
    ($($group:ident: $tool:ident, $label:ident, $icon:literal;)+) => {
        crate::variants! {
            #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
            #[serde(rename_all = "snake_case")]
            pub enum ToolGroup { $($group),+ }
        }
        impl ToolGroup {
            pub fn tool(self) -> Tool {
                match self { $(Self::$group => Tool::$tool),+ }
            }
            pub fn message_id(self) -> MessageId { match self { $(Self::$group => MessageId::$label),+ } }
            pub fn localized_label(self, localizer: &Localizer) -> Arc<str> { localizer.text(self.message_id()) }
            pub fn label(self) -> Arc<str> { self.localized_label(&Localizer::shared(UiLanguage::English)) }
            /// Identity of the medium, independent of its parent drawing engine.
            pub fn icon(self) -> &'static str {
                match self { $(Self::$group => $icon),+ }
            }
        }
    };
}

tool_groups! {
    Pencil: Pencil, TOOL_GROUP_PENCIL, "pencil";
    Pen: Pen, TOOL_GROUP_PEN, "pen";
    Ink: Pen, TOOL_GROUP_INK, "ink";
    Marker: Pen, TOOL_GROUP_MARKER, "marker";
    Charcoal: Pencil, TOOL_GROUP_CHARCOAL, "charcoal";
    Pastel: Pencil, TOOL_GROUP_PASTEL, "pastel";
    Watercolor: Brush, TOOL_GROUP_WATERCOLOR, "watercolor";
    Paint: Brush, TOOL_GROUP_PAINT, "paint";
    Oil: Brush, TOOL_GROUP_OIL, "oil-paint";
    Eraser: Eraser, TOOL_GROUP_ERASER, "eraser";
    Airbrush: Airbrush, TOOL_GROUP_AIRBRUSH, "airbrush";
    Texture: Brush, TOOL_GROUP_TEXTURE, "crosshatch";
    Blend: Blend, TOOL_GROUP_BLEND, "blend";
    WetPaint: Blend, TOOL_GROUP_WET_PAINT, "water";
    Effects: Blend, TOOL_GROUP_EFFECTS, "star";
    Liquify: Liquify, TOOL_GROUP_LIQUIFY, "liquify";
    Retouch: Clone, TOOL_GROUP_RETOUCH, "heal";
}
impl ToolGroup {
    fn default_preset(self) -> u32 {
        PRESETS
            .iter()
            .find(|p| p.2 == self && !is_retired_preset(p.0))
            .unwrap()
            .0 as u32
    }
    #[cfg(test)]
    pub(crate) fn holds(self, tool: Tool) -> bool {
        group_presets(self).any(|id| self::tool(id) == tool)
    }
}

const RETIRED_PRESETS: [DefaultBrushPreset; 19] = [
    DefaultBrushPreset::ShadingPencil,
    DefaultBrushPreset::RealisticPen,
    DefaultBrushPreset::BrushedInk,
    DefaultBrushPreset::TransparentGlaze,
    DefaultBrushPreset::MultiplyGlaze,
    DefaultBrushPreset::DualTexture,
    DefaultBrushPreset::WetRound,
    DefaultBrushPreset::Marker,
    DefaultBrushPreset::Paintbrush,
    DefaultBrushPreset::BristlePaintbrush,
    DefaultBrushPreset::TexturedFlat,
    DefaultBrushPreset::DryScumble,
    DefaultBrushPreset::OpaqueGouache,
    DefaultBrushPreset::LoadedOil,
    DefaultBrushPreset::PaletteKnife,
    DefaultBrushPreset::MixingBrush,
    DefaultBrushPreset::Spray,
    DefaultBrushPreset::TextureBlender,
    DefaultBrushPreset::HardEraser,
];

fn is_retired_preset(preset: DefaultBrushPreset) -> bool {
    RETIRED_PRESETS.contains(&preset)
}

pub(crate) fn is_retired(id: u32) -> bool {
    preset(id).is_ok_and(is_retired_preset)
}

const PRESETS: &[(DefaultBrushPreset, MessageId, ToolGroup)] = &[
    (DefaultBrushPreset::Pencil, MessageId::BRUSH_PRESET_PENCIL, ToolGroup::Pencil),
    (DefaultBrushPreset::GrainPencil, MessageId::BRUSH_PRESET_GRAIN_PENCIL, ToolGroup::Pencil),
    (DefaultBrushPreset::Woodless, MessageId::BRUSH_PRESET_WOODLESS, ToolGroup::Pencil),
    (DefaultBrushPreset::Mechanical, MessageId::BRUSH_PRESET_MECHANICAL, ToolGroup::Pencil),
    (DefaultBrushPreset::Drafting4H, MessageId::BRUSH_PRESET_DRAFTING_4H, ToolGroup::Pencil),
    (DefaultBrushPreset::ColorLead, MessageId::BRUSH_PRESET_COLOR_LEAD, ToolGroup::Pencil),
    (
        DefaultBrushPreset::PointyPencil,
        MessageId::BRUSH_PRESET_POINTY_PENCIL,
        ToolGroup::Pencil,
    ),
    (DefaultBrushPreset::Sketcher, MessageId::BRUSH_PRESET_SKETCHER, ToolGroup::Pencil),
    (
        DefaultBrushPreset::ShadingPencil,
        MessageId::BRUSH_PRESET_SHADING_PENCIL,
        ToolGroup::Pencil,
    ),
    (DefaultBrushPreset::GPen, MessageId::BRUSH_PRESET_GPEN, ToolGroup::Pen),
    (DefaultBrushPreset::MaruPen, MessageId::BRUSH_PRESET_MARU_PEN, ToolGroup::Pen),
    (DefaultBrushPreset::KaburaPen, MessageId::BRUSH_PRESET_KABURA_PEN, ToolGroup::Pen),
    (DefaultBrushPreset::RoughGPen, MessageId::BRUSH_PRESET_ROUGH_GPEN, ToolGroup::Pen),
    (DefaultBrushPreset::BlottyInk, MessageId::BRUSH_PRESET_BLOTTY_INK, ToolGroup::Pen),
    (DefaultBrushPreset::Monoline, MessageId::BRUSH_PRESET_MONOLINE, ToolGroup::Pen),
    (DefaultBrushPreset::FountainPen, MessageId::BRUSH_PRESET_FOUNTAIN_PEN, ToolGroup::Pen),
    (
        DefaultBrushPreset::CalligraphyPen,
        MessageId::BRUSH_PRESET_CALLIGRAPHY_PEN,
        ToolGroup::Pen,
    ),
    (
        DefaultBrushPreset::AntiquePen,
        MessageId::BRUSH_PRESET_ANTIQUE_PEN,
        ToolGroup::Pen,
    ),
    (DefaultBrushPreset::FloodedReedPen, MessageId::BRUSH_PRESET_FLOODED_REED_PEN, ToolGroup::Pen),
    (DefaultBrushPreset::Hatching, MessageId::BRUSH_PRESET_HATCHING, ToolGroup::Pen),
    (DefaultBrushPreset::ParallelLines, MessageId::BRUSH_PRESET_PARALLEL_LINES, ToolGroup::Pen),
    (
        DefaultBrushPreset::RealisticPen,
        MessageId::BRUSH_PRESET_REALISTIC_PEN,
        ToolGroup::Pen,
    ),
    (
        DefaultBrushPreset::BrushedInk,
        MessageId::BRUSH_PRESET_BRUSHED_INK,
        ToolGroup::Pen,
    ),
    (DefaultBrushPreset::Marker, MessageId::BRUSH_PRESET_MARKER, ToolGroup::Pen),
    (DefaultBrushPreset::Sumi, MessageId::BRUSH_PRESET_SUMI, ToolGroup::Ink),
    (DefaultBrushPreset::WetSumi, MessageId::BRUSH_PRESET_WET_SUMI, ToolGroup::Ink),
    (DefaultBrushPreset::SplitEdgeSumi, MessageId::BRUSH_PRESET_SPLIT_EDGE_SUMI, ToolGroup::Ink),
    (DefaultBrushPreset::GrainySumi, MessageId::BRUSH_PRESET_GRAINY_SUMI, ToolGroup::Ink),
    (DefaultBrushPreset::SplinterSumi, MessageId::BRUSH_PRESET_SPLINTER_SUMI, ToolGroup::Ink),
    (DefaultBrushPreset::SplayedSumi, MessageId::BRUSH_PRESET_SPLAYED_SUMI, ToolGroup::Ink),
    (DefaultBrushPreset::BlottyInkFlooded, MessageId::BRUSH_PRESET_BLOTTY_INK_FLOODED, ToolGroup::Ink),
    (DefaultBrushPreset::InkWash, MessageId::BRUSH_PRESET_INK_WASH, ToolGroup::Ink),
    (DefaultBrushPreset::FlyingWhite, MessageId::BRUSH_PRESET_FLYING_WHITE, ToolGroup::Ink),
    (DefaultBrushPreset::DryScript, MessageId::BRUSH_PRESET_DRY_SCRIPT, ToolGroup::Ink),
    (DefaultBrushPreset::FadingWash, MessageId::BRUSH_PRESET_FADING_WASH, ToolGroup::Ink),
    (DefaultBrushPreset::InkSplash, MessageId::BRUSH_PRESET_INK_SPLASH, ToolGroup::Ink),
    (DefaultBrushPreset::Fude, MessageId::BRUSH_PRESET_FUDE, ToolGroup::Ink),
    (DefaultBrushPreset::Inkpen, MessageId::BRUSH_PRESET_INKPEN, ToolGroup::Ink),
    (DefaultBrushPreset::SplitLiner, MessageId::BRUSH_PRESET_SPLIT_LINER, ToolGroup::Ink),
    (DefaultBrushPreset::BandedInk, MessageId::BRUSH_PRESET_BANDED_INK, ToolGroup::Ink),
    (DefaultBrushPreset::WetInk, MessageId::BRUSH_PRESET_WET_INK, ToolGroup::Ink),
    (DefaultBrushPreset::Chisel, MessageId::BRUSH_PRESET_CHISEL, ToolGroup::Marker),
    (DefaultBrushPreset::BulletTip, MessageId::BRUSH_PRESET_BULLET_TIP, ToolGroup::Marker),
    (DefaultBrushPreset::BrushNib, MessageId::BRUSH_PRESET_BRUSH_NIB, ToolGroup::Marker),
    (DefaultBrushPreset::WaterMarker, MessageId::BRUSH_PRESET_WATER_MARKER, ToolGroup::Marker),
    (DefaultBrushPreset::PaintMarker, MessageId::BRUSH_PRESET_PAINT_MARKER, ToolGroup::Marker),
    (DefaultBrushPreset::DryChiselMarker, MessageId::BRUSH_PRESET_DRY_CHISEL_MARKER, ToolGroup::Marker),
    (DefaultBrushPreset::PermanentFineMarker, MessageId::BRUSH_PRESET_PERMANENT_FINE_MARKER, ToolGroup::Marker),
    (DefaultBrushPreset::PaintMarkerChisel, MessageId::BRUSH_PRESET_PAINT_MARKER_CHISEL, ToolGroup::Marker),
    (DefaultBrushPreset::Charcoal, MessageId::BRUSH_PRESET_CHARCOAL, ToolGroup::Charcoal),
    (DefaultBrushPreset::DeepCharcoal, MessageId::BRUSH_PRESET_DEEP_CHARCOAL, ToolGroup::Charcoal),
    (DefaultBrushPreset::LightCharcoal, MessageId::BRUSH_PRESET_LIGHT_CHARCOAL, ToolGroup::Charcoal),
    (DefaultBrushPreset::CharcoalVeil, MessageId::BRUSH_PRESET_CHARCOAL_VEIL, ToolGroup::Charcoal),
    (DefaultBrushPreset::Smoky, MessageId::BRUSH_PRESET_SMOKY, ToolGroup::Charcoal),
    (DefaultBrushPreset::CrumblingCharcoal, MessageId::BRUSH_PRESET_CRUMBLING_CHARCOAL, ToolGroup::Charcoal),
    (DefaultBrushPreset::BroadCharcoal, MessageId::BRUSH_PRESET_BROAD_CHARCOAL, ToolGroup::Charcoal),
    (DefaultBrushPreset::DraggedCharcoal, MessageId::BRUSH_PRESET_DRAGGED_CHARCOAL, ToolGroup::Charcoal),
    (DefaultBrushPreset::CharcoalDust, MessageId::BRUSH_PRESET_CHARCOAL_DUST, ToolGroup::Charcoal),
    (DefaultBrushPreset::CharcoalPalmRub, MessageId::BRUSH_PRESET_CHARCOAL_PALM_RUB, ToolGroup::Charcoal),
    (DefaultBrushPreset::CharcoalPencil, MessageId::BRUSH_PRESET_CHARCOAL_PENCIL, ToolGroup::Charcoal),
    (
        DefaultBrushPreset::PastelBlock,
        MessageId::BRUSH_PRESET_PASTEL_BLOCK,
        ToolGroup::Pastel,
    ),
    (DefaultBrushPreset::Chalk, MessageId::BRUSH_PRESET_CHALK, ToolGroup::Pastel),
    (DefaultBrushPreset::BlackboardChalk, MessageId::BRUSH_PRESET_BLACKBOARD_CHALK, ToolGroup::Pastel),
    (DefaultBrushPreset::PavementChalk, MessageId::BRUSH_PRESET_PAVEMENT_CHALK, ToolGroup::Pastel),
    (DefaultBrushPreset::PowderPastel, MessageId::BRUSH_PRESET_POWDER_PASTEL, ToolGroup::Pastel),
    (DefaultBrushPreset::OilStick, MessageId::BRUSH_PRESET_OIL_STICK, ToolGroup::Pastel),
    (DefaultBrushPreset::Crayon, MessageId::BRUSH_PRESET_CRAYON, ToolGroup::Pastel),
    (DefaultBrushPreset::PastelPencil, MessageId::BRUSH_PRESET_PASTEL_PENCIL, ToolGroup::Pastel),
    (DefaultBrushPreset::PastelStipple, MessageId::BRUSH_PRESET_PASTEL_STIPPLE, ToolGroup::Pastel),
    (
        DefaultBrushPreset::WatercolorWash,
        MessageId::BRUSH_PRESET_WATERCOLOR_WASH,
        ToolGroup::Watercolor,
    ),
    (DefaultBrushPreset::FlatWash, MessageId::BRUSH_PRESET_FLAT_WASH, ToolGroup::Watercolor),
    (
        DefaultBrushPreset::WetWatercolor,
        MessageId::BRUSH_PRESET_WET_WATERCOLOR,
        ToolGroup::Watercolor,
    ),
    (DefaultBrushPreset::Mop, MessageId::BRUSH_PRESET_MOP, ToolGroup::Watercolor),
    (DefaultBrushPreset::WatercolorDetail, MessageId::BRUSH_PRESET_WATERCOLOR_DETAIL, ToolGroup::Watercolor),
    (DefaultBrushPreset::WatercolorGlaze, MessageId::BRUSH_PRESET_WATERCOLOR_GLAZE, ToolGroup::Watercolor),
    (DefaultBrushPreset::DryBrush, MessageId::BRUSH_PRESET_DRY_BRUSH, ToolGroup::Watercolor),
    (DefaultBrushPreset::Rigger, MessageId::BRUSH_PRESET_RIGGER, ToolGroup::Watercolor),
    (DefaultBrushPreset::Filbert, MessageId::BRUSH_PRESET_FILBERT, ToolGroup::Watercolor),
    (DefaultBrushPreset::GranulatingWash, MessageId::BRUSH_PRESET_GRANULATING_WASH, ToolGroup::Watercolor),
    (DefaultBrushPreset::Charger, MessageId::BRUSH_PRESET_CHARGER, ToolGroup::Watercolor),
    (DefaultBrushPreset::ClearWater, MessageId::BRUSH_PRESET_CLEAR_WATER, ToolGroup::Watercolor),
    (DefaultBrushPreset::LiftingBrush, MessageId::BRUSH_PRESET_LIFTING_BRUSH, ToolGroup::Watercolor),
    (DefaultBrushPreset::Bright, MessageId::BRUSH_PRESET_BRIGHT, ToolGroup::Paint),
    (DefaultBrushPreset::AcrylicRound, MessageId::BRUSH_PRESET_ACRYLIC_ROUND, ToolGroup::Paint),
    (DefaultBrushPreset::GouacheFlat, MessageId::BRUSH_PRESET_GOUACHE_FLAT, ToolGroup::Paint),
    (DefaultBrushPreset::Scrub, MessageId::BRUSH_PRESET_SCRUB, ToolGroup::Paint),
    (DefaultBrushPreset::Spotter, MessageId::BRUSH_PRESET_SPOTTER, ToolGroup::Paint),
    (
        DefaultBrushPreset::Paintbrush,
        MessageId::BRUSH_PRESET_PAINTBRUSH,
        ToolGroup::Paint,
    ),
    (DefaultBrushPreset::BristlePaintbrush, MessageId::BRUSH_PRESET_BRISTLE_PAINTBRUSH, ToolGroup::Paint),
    (
        DefaultBrushPreset::TexturedFlat,
        MessageId::BRUSH_PRESET_TEXTURED_FLAT,
        ToolGroup::Paint,
    ),
    (
        DefaultBrushPreset::DryScumble,
        MessageId::BRUSH_PRESET_DRY_SCUMBLE,
        ToolGroup::Paint,
    ),
    (
        DefaultBrushPreset::TransparentGlaze,
        MessageId::BRUSH_PRESET_TRANSPARENT_GLAZE,
        ToolGroup::Paint,
    ),
    (
        DefaultBrushPreset::OpaqueGouache,
        MessageId::BRUSH_PRESET_OPAQUE_GOUACHE,
        ToolGroup::Paint,
    ),
    (
        DefaultBrushPreset::MultiplyGlaze,
        MessageId::BRUSH_PRESET_MULTIPLY_GLAZE,
        ToolGroup::Paint,
    ),
    (
        DefaultBrushPreset::DualTexture,
        MessageId::BRUSH_PRESET_DUAL_TEXTURE,
        ToolGroup::Paint,
    ),
    (DefaultBrushPreset::TeaGouacheWash, MessageId::BRUSH_PRESET_TEA_GOUACHE_WASH, ToolGroup::Paint),
    (DefaultBrushPreset::CoffeeGouacheWash, MessageId::BRUSH_PRESET_COFFEE_GOUACHE_WASH, ToolGroup::Paint),
    (DefaultBrushPreset::SoftLayeredGouache, MessageId::BRUSH_PRESET_SOFT_LAYERED_GOUACHE, ToolGroup::Paint),
    (DefaultBrushPreset::PorousGouache, MessageId::BRUSH_PRESET_POROUS_GOUACHE, ToolGroup::Paint),
    (DefaultBrushPreset::DoubleLoadedAcrylicFlat, MessageId::BRUSH_PRESET_DOUBLE_LOADED_ACRYLIC_FLAT, ToolGroup::Paint),
    (DefaultBrushPreset::DryFlat, MessageId::BRUSH_PRESET_DRY_FLAT, ToolGroup::Paint),
    (DefaultBrushPreset::ScatteredGouache, MessageId::BRUSH_PRESET_SCATTERED_GOUACHE, ToolGroup::Paint),
    (DefaultBrushPreset::AcrylicFan, MessageId::BRUSH_PRESET_ACRYLIC_FAN, ToolGroup::Paint),
    (DefaultBrushPreset::Rake, MessageId::BRUSH_PRESET_RAKE, ToolGroup::Paint),
    (DefaultBrushPreset::HogFlat, MessageId::BRUSH_PRESET_HOG_FLAT, ToolGroup::Oil),
    (DefaultBrushPreset::Mongoose, MessageId::BRUSH_PRESET_MONGOOSE, ToolGroup::Oil),
    (DefaultBrushPreset::AllaPrima, MessageId::BRUSH_PRESET_ALLA_PRIMA, ToolGroup::Oil),
    (DefaultBrushPreset::Scumble, MessageId::BRUSH_PRESET_SCUMBLE, ToolGroup::Oil),
    (DefaultBrushPreset::PaintingKnife, MessageId::BRUSH_PRESET_PAINTING_KNIFE, ToolGroup::Oil),
    (DefaultBrushPreset::LoadedOil, MessageId::BRUSH_PRESET_LOADED_OIL, ToolGroup::Oil),
    (
        DefaultBrushPreset::PaletteKnife,
        MessageId::BRUSH_PRESET_PALETTE_KNIFE,
        ToolGroup::Oil,
    ),
    (DefaultBrushPreset::WetRound, MessageId::BRUSH_PRESET_WET_ROUND, ToolGroup::Oil),
    (DefaultBrushPreset::MixingBrush, MessageId::BRUSH_PRESET_MIXING_BRUSH, ToolGroup::Oil),
    (DefaultBrushPreset::BristleDab, MessageId::BRUSH_PRESET_BRISTLE_DAB, ToolGroup::Oil),
    (DefaultBrushPreset::OilFineRound, MessageId::BRUSH_PRESET_OIL_FINE_ROUND, ToolGroup::Oil),
    (DefaultBrushPreset::OilGlaze, MessageId::BRUSH_PRESET_OIL_GLAZE, ToolGroup::Oil),
    (DefaultBrushPreset::LeanOilWash, MessageId::BRUSH_PRESET_LEAN_OIL_WASH, ToolGroup::Oil),
    (DefaultBrushPreset::Eraser, MessageId::BRUSH_PRESET_ERASER, ToolGroup::Eraser),
    (DefaultBrushPreset::BlockEraser, MessageId::BRUSH_PRESET_BLOCK_ERASER, ToolGroup::Eraser),
    (DefaultBrushPreset::HardEraser, MessageId::BRUSH_PRESET_HARD_ERASER, ToolGroup::Eraser),
    (DefaultBrushPreset::SoftEraser, MessageId::BRUSH_PRESET_SOFT_ERASER, ToolGroup::Eraser),
    (DefaultBrushPreset::KneadedEraser, MessageId::BRUSH_PRESET_KNEADED_ERASER, ToolGroup::Eraser),
    (DefaultBrushPreset::Chamois, MessageId::BRUSH_PRESET_CHAMOIS, ToolGroup::Eraser),
    (DefaultBrushPreset::Scrape, MessageId::BRUSH_PRESET_SCRAPE, ToolGroup::Eraser),
    (DefaultBrushPreset::TornPaper, MessageId::BRUSH_PRESET_TORN_PAPER, ToolGroup::Eraser),
    (DefaultBrushPreset::PaperTowel, MessageId::BRUSH_PRESET_PAPER_TOWEL, ToolGroup::Eraser),
    (
        DefaultBrushPreset::Airbrush,
        MessageId::BRUSH_PRESET_AIRBRUSH,
        ToolGroup::Airbrush,
    ),
    (DefaultBrushPreset::SprayCan, MessageId::BRUSH_PRESET_SPRAY_CAN, ToolGroup::Airbrush),
    (DefaultBrushPreset::FlakySpray, MessageId::BRUSH_PRESET_FLAKY_SPRAY, ToolGroup::Airbrush),
    (DefaultBrushPreset::Spatter, MessageId::BRUSH_PRESET_SPATTER, ToolGroup::Airbrush),
    (DefaultBrushPreset::Spray, MessageId::BRUSH_PRESET_SPRAY, ToolGroup::Airbrush),
    (DefaultBrushPreset::HeavySplash, MessageId::BRUSH_PRESET_HEAVY_SPLASH, ToolGroup::Airbrush),
    (DefaultBrushPreset::FlicksFlecks, MessageId::BRUSH_PRESET_FLICKS_FLECKS, ToolGroup::Airbrush),
    (DefaultBrushPreset::SeaSponge, MessageId::BRUSH_PRESET_SEA_SPONGE, ToolGroup::Airbrush),
    (DefaultBrushPreset::ToothbrushSpray, MessageId::BRUSH_PRESET_TOOTHBRUSH_SPRAY, ToolGroup::Airbrush),
    (DefaultBrushPreset::MistyGrain, MessageId::BRUSH_PRESET_MISTY_GRAIN, ToolGroup::Airbrush),
    (DefaultBrushPreset::FineDaggerAirbrush, MessageId::BRUSH_PRESET_FINE_DAGGER_AIRBRUSH, ToolGroup::Airbrush),
    (DefaultBrushPreset::Halftone, MessageId::BRUSH_PRESET_HALFTONE, ToolGroup::Texture),
    (DefaultBrushPreset::WornHalftone, MessageId::BRUSH_PRESET_WORN_HALFTONE, ToolGroup::Texture),
    (DefaultBrushPreset::Crosshatch, MessageId::BRUSH_PRESET_CROSSHATCH, ToolGroup::Texture),
    (DefaultBrushPreset::PaintRoller, MessageId::BRUSH_PRESET_PAINT_ROLLER, ToolGroup::Texture),
    (DefaultBrushPreset::Worstead, MessageId::BRUSH_PRESET_WORSTEAD, ToolGroup::Texture),
    (DefaultBrushPreset::Mistley, MessageId::BRUSH_PRESET_MISTLEY, ToolGroup::Texture),
    (DefaultBrushPreset::Leafield, MessageId::BRUSH_PRESET_LEAFIELD, ToolGroup::Texture),
    (DefaultBrushPreset::Flint, MessageId::BRUSH_PRESET_FLINT, ToolGroup::Texture),
    (DefaultBrushPreset::CurlingSmoke, MessageId::BRUSH_PRESET_CURLING_SMOKE, ToolGroup::Texture),
    (DefaultBrushPreset::Smudge, MessageId::BRUSH_PRESET_SMUDGE, ToolGroup::Blend),
    (DefaultBrushPreset::SoftBlender, MessageId::BRUSH_PRESET_SOFT_BLENDER, ToolGroup::Blend),
    (DefaultBrushPreset::Blur, MessageId::BRUSH_PRESET_BLUR, ToolGroup::Blend),
    (DefaultBrushPreset::BlendingStump, MessageId::BRUSH_PRESET_BLENDING_STUMP, ToolGroup::Blend),
    (DefaultBrushPreset::Tissue, MessageId::BRUSH_PRESET_TISSUE, ToolGroup::Blend),
    (DefaultBrushPreset::GrainyBlender, MessageId::BRUSH_PRESET_GRAINY_BLENDER, ToolGroup::Blend),
    (DefaultBrushPreset::TextureBlender, MessageId::BRUSH_PRESET_TEXTURE_BLENDER, ToolGroup::Blend),
    (DefaultBrushPreset::TexturedSmear, MessageId::BRUSH_PRESET_TEXTURED_SMEAR, ToolGroup::Blend),
    (DefaultBrushPreset::CanvasSmear, MessageId::BRUSH_PRESET_CANVAS_SMEAR, ToolGroup::Blend),
    (DefaultBrushPreset::StreakySmear, MessageId::BRUSH_PRESET_STREAKY_SMEAR, ToolGroup::Blend),
    (DefaultBrushPreset::WatercolorBlender, MessageId::BRUSH_PRESET_WATERCOLOR_BLENDER, ToolGroup::Blend),
    (DefaultBrushPreset::HueBlender, MessageId::BRUSH_PRESET_HUE_BLENDER, ToolGroup::Blend),
    (DefaultBrushPreset::NaturalBlender, MessageId::BRUSH_PRESET_NATURAL_BLENDER, ToolGroup::WetPaint),
    (DefaultBrushPreset::WetBlender, MessageId::BRUSH_PRESET_WET_BLENDER, ToolGroup::WetPaint),
    (DefaultBrushPreset::ColorMixer, MessageId::BRUSH_PRESET_COLOR_MIXER, ToolGroup::WetPaint),
    (DefaultBrushPreset::BlendingKnife, MessageId::BRUSH_PRESET_BLENDING_KNIFE, ToolGroup::WetPaint),
    (DefaultBrushPreset::BristleBlender, MessageId::BRUSH_PRESET_BRISTLE_BLENDER, ToolGroup::WetPaint),
    (DefaultBrushPreset::SplitPickup, MessageId::BRUSH_PRESET_SPLIT_PICKUP, ToolGroup::WetPaint),
    (DefaultBrushPreset::PainterlyBlender, MessageId::BRUSH_PRESET_PAINTERLY_BLENDER, ToolGroup::Effects),
    (DefaultBrushPreset::CombBlender, MessageId::BRUSH_PRESET_COMB_BLENDER, ToolGroup::Effects),
    (DefaultBrushPreset::ScatterBlender, MessageId::BRUSH_PRESET_SCATTER_BLENDER, ToolGroup::Effects),
    (DefaultBrushPreset::Sharpen, MessageId::BRUSH_PRESET_SHARPEN, ToolGroup::Effects),
    (DefaultBrushPreset::Marbling, MessageId::BRUSH_PRESET_MARBLING, ToolGroup::Effects),
    (DefaultBrushPreset::CrystalBlender, MessageId::BRUSH_PRESET_CRYSTAL_BLENDER, ToolGroup::Effects),
    (DefaultBrushPreset::DitherBlender, MessageId::BRUSH_PRESET_DITHER_BLENDER, ToolGroup::Effects),

    (
        DefaultBrushPreset::LiquifyPush,
        MessageId::BRUSH_PRESET_LIQUIFY_PUSH,
        ToolGroup::Liquify,
    ),
    (
        DefaultBrushPreset::LiquifyTwirl,
        MessageId::BRUSH_PRESET_LIQUIFY_TWIRL,
        ToolGroup::Liquify,
    ),
    (
        DefaultBrushPreset::LiquifyTwirlClockwise,
        MessageId::BRUSH_PRESET_LIQUIFY_TWIRL_CLOCKWISE,
        ToolGroup::Liquify,
    ),
    (
        DefaultBrushPreset::LiquifyPinch,
        MessageId::BRUSH_PRESET_LIQUIFY_PINCH,
        ToolGroup::Liquify,
    ),
    (
        DefaultBrushPreset::LiquifyExpand,
        MessageId::BRUSH_PRESET_LIQUIFY_EXPAND,
        ToolGroup::Liquify,
    ),
    (
        DefaultBrushPreset::LiquifyCrystals,
        MessageId::BRUSH_PRESET_LIQUIFY_CRYSTALS,
        ToolGroup::Liquify,
    ),
    (DefaultBrushPreset::LiquifyEdge, MessageId::BRUSH_PRESET_LIQUIFY_EDGE, ToolGroup::Liquify),
    (DefaultBrushPreset::LiquifyReconstruct, MessageId::BRUSH_PRESET_LIQUIFY_RECONSTRUCT, ToolGroup::Liquify),
    (DefaultBrushPreset::SpotHealingBrush, MessageId::BRUSH_PRESET_SPOT_HEALING_BRUSH, ToolGroup::Retouch),
    (DefaultBrushPreset::HealingBrush, MessageId::BRUSH_PRESET_HEALING_BRUSH, ToolGroup::Retouch),
    (DefaultBrushPreset::CloneStamp, MessageId::BRUSH_PRESET_CLONE_STAMP, ToolGroup::Retouch),
];

pub(crate) fn control_profile_for(id: u32, brush: &BrushSnapshot) -> &'static crate::tool_settings::profiles::ControlProfile {
    use crate::tool_settings::profiles::{self, ControlProfile};
    use crate::tool_settings::{ANTI_ALIASING as AA, TAPER as T, chisel};
    use DefaultBrushPreset::*;
    use layer_core::{BlenderKind, BrushExecution};

    macro_rules! p {
        ($primary:expr, $panel:expr) => {
            &ControlProfile { primary: $primary, panel: $panel, sections: &[] }
        };
    }

    if brush.execution == BrushExecution::Liquify {
        return profiles::for_liquify(brush.deform.mode);
    }
    let matched = preset(id).ok().filter(|&base| {
        let base_brush = defaults(base);
        crate::BrushType::of(&base_brush) == crate::BrushType::of(brush) && base_brush.execution == brush.execution
    });
    if brush.execution == BrushExecution::Smudge {
        return match (brush.blender.kind, matched) {
            (BlenderKind::Soft, Some(GrainyBlender)) => &profiles::BLENDER_GRAINY,
            (BlenderKind::Soft, Some(CharcoalPalmRub)) => &profiles::CHARCOAL_PALM_RUB,
            (BlenderKind::Soft, Some(Smudge)) => &profiles::SMUDGE,
            (BlenderKind::Soft, Some(SoftBlender | Tissue)) => &profiles::WIDE_SOFT_BLENDER,
            (BlenderKind::Soft, Some(Chamois)) => &profiles::CHAMOIS,
            (BlenderKind::Soft, Some(WatercolorBlender)) => &profiles::WATERCOLOR_BLENDER,
            (BlenderKind::Soft, Some(NaturalBlender)) => &profiles::NATURAL_BLENDER,
            (kind, _) => profiles::for_blender(kind),
        };
    }
    if let Some(base) = matched {
        let wc = || if chisel(brush) { &profiles::WATERCOLOR_CHISEL } else { &profiles::WATERCOLOR_ROUND };
        return match base {
            Pencil => p!(&["material_hardness"], &["opacity", T, "grain_depth"]),
            GrainPencil | Woodless | ColorLead | PastelPencil => &profiles::DRY_PENCIL,
            Mechanical => p!(&["smoothing_strength"], &["grain_depth", "material_hardness", T]),
            Drafting4H => p!(&["smoothing_strength"], &["grain_depth", "material_hardness", "opacity", T]),
            PointyPencil => p!(&["smoothing_strength"], &["material_hardness", T, "grain_depth"]),
            Sketcher => p!(&["angle"], &["grain_scale", T, "grain_depth"]),
            GPen | RoughGPen | MaruPen | KaburaPen | Monoline => &profiles::LINE_ART_PEN,
            BlottyInk => p!(&["edge_roughness", "smoothing_strength"], &["edge_size", T]),
            FountainPen => p!(&["angle", "smoothing_strength"], &["roundness", T]),
            AntiquePen => p!(&["smoothing_strength"], &["roundness", T, "angle"]),
            CalligraphyPen => p!(&["angle", "smoothing_strength"], &[T, "roundness"]),
            FloodedReedPen => p!(&["angle"], &["roundness", T]),
            Fude => p!(&["smoothing_strength"], &[AA, "roundness", "opacity", T]),
            WetInk => p!(&["smoothing_strength"], &["opacity", T, "hardness"]),
            BlottyInkFlooded => p!(&["edge_roughness", "edge_size"], &["size_jitter", "opacity", T]),
            Chisel => p!(&["angle"], &["grain_depth", "opacity", "roundness"]),
            BulletTip => p!(&["smoothing_strength"], &[]),
            BrushNib => p!(&["smoothing_strength"], &["grain_depth", "opacity"]),
            PaintMarker => p!(&["grain_depth"], &["opacity"]),
            DryChiselMarker => p!(&["grain_depth"], &["roundness", "opacity", "angle"]),
            PermanentFineMarker => p!(&["smoothing_strength"], &["opacity", T]),
            PaintMarkerChisel => p!(&["angle"], &["opacity", "roundness"]),
            Charcoal => p!(&["grain_depth", "material_hardness"], &["opacity"]),
            LightCharcoal => p!(&["material_hardness"], &["opacity", "grain_depth"]),
            DeepCharcoal | Chalk | Crayon => &profiles::DRY_BLOCK,
            Smoky | PowderPastel => &profiles::POWDER_CAKE,
            CharcoalDust | PastelStipple => &profiles::DRY_STIPPLE,
            CharcoalPencil => p!(&["material_hardness"], &["opacity", T, "grain_depth"]),
            PastelBlock => p!(&["grain_depth", "angle"], &["material_hardness", "roundness", "opacity"]),
            OilStick => p!(&["pull", "grain_depth"], &["charge", "opacity"]),
            WatercolorWash | InkWash | FlatWash | Filbert => wc(),
            WetWatercolor => p!(&["water_load", "watercolor_edge_softness"], &["pull", "watercolor_capacity", "watercolor_character_scale"]),
            Mop | Rigger => &profiles::WATERCOLOR_RESERVOIR,
            WatercolorDetail | WatercolorGlaze | Charger => &profiles::WATERCOLOR_ROUND,
            DryBrush => p!(&["water_load", "watercolor_character_scale"], &["pull", "watercolor_edge_softness", "watercolor_capacity"]),
            ClearWater => p!(&["water_load"], &["watercolor_edge_softness", "watercolor_capacity", "pull"]),
            LiftingBrush => p!(&["pull", "water_load"], &["watercolor_edge_softness", "watercolor_capacity"]),
            Bright => p!(&["pull", "charge"], &["angle", "roundness"]),
            AcrylicRound => p!(&["pull", "charge"], &["charge_depletion"]),
            GouacheFlat => p!(&["charge"], &["dilution", "angle", "pull"]),
            Scrub => p!(&["pull", "grain_depth"], &["charge", "dilution", "angle"]),
            SoftLayeredGouache => p!(&["charge", "pull"], &["dilution", "angle"]),
            Spotter | OilFineRound => p!(&["pull", "charge"], &[]),
            TeaGouacheWash => p!(&["dilution", "wet_edge"], &["grain_depth", "charge", "charge_depletion", "pull"]),
            CoffeeGouacheWash => p!(&["dilution", "wet_edge"], &["pull", "grain_depth", "charge", "charge_depletion"]),
            DoubleLoadedAcrylicFlat | BristlePaintbrush => p!(&["second_strength", "pull"], &["angle", "charge"]),
            ScatteredGouache => p!(&["scatter_across", "spacing"], &["size_jitter", "rotation_jitter"]),
            AcrylicFan => p!(&["angle"], &["roundness", "spacing"]),
            HogFlat => p!(&["pull", "charge"], &["charge_depletion", "angle"]),
            Mongoose => p!(&["pull"], &["charge_depletion", "angle", "charge"]),
            AllaPrima => p!(&["charge", "pull"], &["charge_depletion", "angle"]),
            Scumble => p!(&["opacity"], &["spacing", "angle"]),
            PaintingKnife => p!(&["angle", "pull"], &["roundness", "charge"]),
            BristleDab => p!(&["spacing", "pull"], &["size_jitter", "rotation_jitter", "charge"]),
            OilGlaze => p!(&["opacity", "pull"], &["grain_depth", "charge", "dilution"]),
            LeanOilWash => p!(&["grain_depth"], &["opacity", "roundness", "angle"]),
            BlockEraser => p!(&["thickness", "angle"], &[AA, "hardness", "opacity"]),
            KneadedEraser | Scrape | TornPaper | PaperTowel => p!(&["opacity"], &["grain_edge_softness", "grain_interior_streaks"]),
            Eraser => &profiles::ERASER,
            HardEraser | SoftEraser | HealingBrush => &profiles::HARDNESS_OPACITY,
            CloneStamp | SpotHealingBrush => &profiles::HARDNESS,
            Airbrush => p!(&["hardness"], &["timed_emission", "opacity", "roundness", T]),
            SprayCan => p!(&["spacing"], &["grain_depth", "scatter_across", "timed_emission"]),
            Spatter | ToothbrushSpray => &profiles::SCATTER_SPRAY,
            Sumi | FlyingWhite | SplinterSumi | SplayedSumi | BandedInk => p!(&["grain_paper_tooth"], &["opacity"]),
            WetSumi | GrainySumi => p!(&["grain_edge_softness"], &["opacity"]),
            SplitEdgeSumi => p!(&["grain_texture_width"], &["opacity"]),
            FadingWash => p!(&["opacity", "grain_interior_streaks"], &[]),
            SplitLiner => p!(&["smoothing_strength"], &["opacity"]),
            InkSplash => p!(&["size_jitter"], &["scatter_along", "scatter_across", "spacing"]),
            HeavySplash => p!(&["spacing", "size_jitter"], &["scatter_along", "scatter_across"]),
            FlicksFlecks => p!(&["scatter_across", "size_jitter"], &["scatter_along", "spacing"]),
            SeaSponge => p!(&["spacing", "grain_fill_gaps"], &["size_jitter", "scatter_across", "opacity"]),
            MistyGrain => p!(&["grain_depth"], &["timed_emission", "opacity", "grain_scale", T, "spacing"]),
            FineDaggerAirbrush => p!(&["hardness"], &["opacity", T]),
            Halftone | BlackboardChalk | PavementChalk | BroadCharcoal | WornHalftone | CharcoalVeil => p!(&["grain_fill_gaps", "grain_scale"], &["opacity"]),
            Crosshatch => p!(&["grain_fill_gaps"], &["opacity"]),
            ParallelLines => p!(&["grain_fill_gaps", "grain_texture_width"], &["opacity"]),
            CrumblingCharcoal | PaintRoller | Worstead => p!(&["grain_fill_gaps", "second_strength"], &["grain_scale", "opacity"]),
            Flint => p!(&["spacing", "grain_fill_gaps"], &["size_jitter", "opacity"]),
            Hatching => p!(&["spacing", "angle"], &["size_jitter", "opacity", T]),
            Mistley => p!(&["second_strength", "second_size"], &["opacity"]),
            FlakySpray => p!(&["second_strength", "second_size"], &["grain_scale", "timed_emission", "opacity"]),
            Inkpen => p!(&["second_spacing", "second_strength"], &["opacity", T]),
            Leafield => p!(&["spacing", "size_jitter"], &["opacity"]),
            Rake => p!(&["grain_fill_gaps", "second_strength"], &["opacity", T]),
            PorousGouache | WaterMarker | DryScript => p!(&["grain_fill_gaps", "second_strength"], &["opacity"]),
            DryFlat => p!(&["grain_fill_gaps", "grain_texture_width"], &["opacity"]),
            GranulatingWash => p!(&["grain_fill_gaps", "second_strength"], &["grain_scale", "opacity"]),
            DraggedCharcoal => p!(&["grain_fill_gaps", "second_strength"], &["grain_texture_width", "opacity"]),
            CurlingSmoke => p!(&["spacing", "size_jitter"], &["rotation_jitter", "opacity"]),
            TexturedSmear => p!(&["pull", "grain_depth"], &["grain_scale", "spacing"]),
            CanvasSmear => p!(&["grain_depth", "pull"], &["grain_scale", "hardness"]),
            StreakySmear => p!(&["pull"], &["roundness", "spacing", "angle"]),
            WetBlender => p!(&["persistence", "average_pickup"], &["hardness"]),
            ColorMixer => p!(&["average_pickup", "persistence"], &["hardness"]),
            SplitPickup => p!(&["persistence", "average_pickup"], &["angle", "roundness"]),
            ShadingPencil => p!(&["grain_depth", "material_hardness"], &[T]),
            RealisticPen | BrushedInk => p!(&["hardness"], &[T]),
            Marker => p!(&["hardness"], &["roundness", "angle", T]),
            Paintbrush | DualTexture => p!(&["hardness"], &["grain_depth"]),
            OpaqueGouache => p!(&["pull", "grain_depth"], &[]),
            Spray => p!(&["spacing"], &["count", "scatter_across"]),
            MultiplyGlaze | TexturedFlat | DryScumble | TransparentGlaze => p!(&["hardness"], &[]),
            WetRound | LoadedOil | PaletteKnife | MixingBrush => p!(&["charge", "pull"], &[]),
            Smudge | SoftBlender | WatercolorBlender | Blur | BristleBlender | GrainyBlender | ScatterBlender
            | PainterlyBlender | CrystalBlender | Marbling | CombBlender | DitherBlender
            | BlendingKnife | Sharpen | TextureBlender | HueBlender | BlendingStump
            | Tissue | Chamois | NaturalBlender | CharcoalPalmRub | LiquifyPush | LiquifyTwirl
            | LiquifyTwirlClockwise | LiquifyPinch | LiquifyExpand | LiquifyCrystals
            | LiquifyEdge | LiquifyReconstruct => unreachable!(),
        };
    }

    match crate::BrushType::of(brush) {
        Some(crate::BrushType::DryMedia) => &profiles::DRY_PENCIL,
        Some(crate::BrushType::Ink) => &profiles::LINE_PEN,
        Some(crate::BrushType::Watercolor) if chisel(brush) => &profiles::WATERCOLOR_CHISEL,
        Some(crate::BrushType::Watercolor) => &profiles::WATERCOLOR_ROUND,
        Some(crate::BrushType::Stamp) if brush.tip.is_mask() => &profiles::GENERIC_MASK_STAMP,
        Some(crate::BrushType::Stamp) | None => &profiles::HARDNESS_OPACITY,
        Some(crate::BrushType::WetPaint | crate::BrushType::Blender | crate::BrushType::Liquify) => unreachable!(),
    }
}

/// The retouching tools share the Retouch set; each of its presets keeps its
/// own tool.
const RETOUCHING: [(DefaultBrushPreset, Tool); 3] = [
    (DefaultBrushPreset::CloneStamp, Tool::Clone),
    (DefaultBrushPreset::HealingBrush, Tool::Heal),
    (DefaultBrushPreset::SpotHealingBrush, Tool::SpotHeal),
];

fn brush_choice(preset: DefaultBrushPreset, label: MessageId, group: ToolGroup, localizer: &Localizer) -> BrushChoice {
    BrushChoice { id: preset as u32, label: localizer.text(label), category: group.localized_label(localizer), group, icon: icon(preset as u32) }
}
pub(crate) fn stamp_brushes() -> impl Iterator<Item = (BrushSnapshot, MessageId)> {
    active_presets().map(|&(preset, label, _)| (layer_core::default_brush(preset), label)).filter(|(brush, _)| brush.is_stamp())
}
fn active_presets() -> impl Iterator<Item = &'static (DefaultBrushPreset, MessageId, ToolGroup)> {
    PRESETS.iter().filter(|preset| !is_retired_preset(preset.0))
}
pub fn brush_ids() -> impl Iterator<Item = u32> {
    active_presets().map(|preset| preset.0 as u32)
}
pub fn brush_catalog() -> impl Iterator<Item = BrushChoice> {
    let english = Localizer::shared(UiLanguage::English);
    active_presets().map(move |&(preset, label, group)| brush_choice(preset, label, group, &english))
}
pub fn brush_catalog_localized(localizer: &Localizer) -> impl Iterator<Item = BrushChoice> + '_ {
    active_presets().map(move |&(preset, label, group)| brush_choice(preset, label, group, localizer))
}
pub(crate) fn brush_choice_localized(id: u32, localizer: &Localizer) -> Option<BrushChoice> {
    PRESETS
        .iter()
        .find(|preset| preset.0 as u32 == id)
        .map(|&(preset, label, group)| brush_choice(preset, label, group, localizer))
}
pub const OWN_BRUSH_FIRST: u32 = 1 << 24;
const BRUSH_NAME_LIMIT: usize = 60;
pub fn is_valid_brush_id(id: u32) -> bool {
    preset(id).is_ok() || (OWN_BRUSH_FIRST..u32::MAX).contains(&id)
}
pub fn brush_label_localized(id: u32, localizer: &Localizer) -> Option<Arc<str>> {
    PRESETS.iter().find(|preset| preset.0 as u32 == id).map(|preset| localizer.text(preset.1))
}
fn brush_category(group: ToolGroup, localizer: &Localizer) -> BrushCategory {
    BrushCategory {
        id: group, label: group.localized_label(localizer), icon: group.icon(),
        brushes: active_presets().filter(|preset| preset.2 == group)
            .map(|&(preset, label, group)| brush_choice(preset, label, group, localizer)).collect(),
    }
}
pub fn brush_categories() -> impl Iterator<Item = BrushCategory> {
    let english = Localizer::shared(UiLanguage::English);
    ToolGroup::ALL.into_iter().map(move |group| brush_category(group, &english))
}
pub fn brush_categories_localized(localizer: &Localizer) -> impl Iterator<Item = BrushCategory> + '_ {
    ToolGroup::ALL.into_iter().map(move |group| brush_category(group, localizer))
}
pub fn preset(id: u32) -> Result<DefaultBrushPreset, String> {
    PRESETS
        .iter()
        .find(|p| p.0 as u32 == id)
        .map(|p| p.0)
        .ok_or_else(|| "Unknown brush".into())
}
const SMOOTHING: f32 = 0.1;
const UNTAPERED_PRESETS: [DefaultBrushPreset; 60] = [
    DefaultBrushPreset::FloodedReedPen,
    DefaultBrushPreset::InkSplash,
    DefaultBrushPreset::BlockEraser,
    DefaultBrushPreset::Scrape,
    DefaultBrushPreset::CalligraphyPen,
    DefaultBrushPreset::DryChiselMarker,
    DefaultBrushPreset::FlicksFlecks,
    DefaultBrushPreset::ScatteredGouache,
    DefaultBrushPreset::AcrylicFan,
    DefaultBrushPreset::HeavySplash,
    DefaultBrushPreset::SeaSponge,
    DefaultBrushPreset::CharcoalDust,
    DefaultBrushPreset::PastelStipple,
    DefaultBrushPreset::Sumi,
    DefaultBrushPreset::FlyingWhite,
    DefaultBrushPreset::WetSumi,
    DefaultBrushPreset::SplitEdgeSumi,
    DefaultBrushPreset::GrainySumi,
    DefaultBrushPreset::SplinterSumi,
    DefaultBrushPreset::SplayedSumi,
    DefaultBrushPreset::FadingWash,
    DefaultBrushPreset::SplitLiner,
    DefaultBrushPreset::BandedInk,
    DefaultBrushPreset::Halftone,
    DefaultBrushPreset::Flint,
    DefaultBrushPreset::CrumblingCharcoal,
    DefaultBrushPreset::Crosshatch,
    DefaultBrushPreset::Hatching,
    DefaultBrushPreset::PaintRoller,
    DefaultBrushPreset::Mistley,
    DefaultBrushPreset::BlackboardChalk,
    DefaultBrushPreset::FlakySpray,
    DefaultBrushPreset::PavementChalk,
    DefaultBrushPreset::ParallelLines,
    DefaultBrushPreset::Worstead,
    DefaultBrushPreset::Leafield,
    DefaultBrushPreset::BroadCharcoal,
    DefaultBrushPreset::PorousGouache,
    DefaultBrushPreset::GranulatingWash,
    DefaultBrushPreset::DraggedCharcoal,
    DefaultBrushPreset::CurlingSmoke,
    DefaultBrushPreset::WaterMarker,
    DefaultBrushPreset::DryScript,
    DefaultBrushPreset::WornHalftone,
    DefaultBrushPreset::DryFlat,
    DefaultBrushPreset::CharcoalVeil,
    DefaultBrushPreset::Marker,
    DefaultBrushPreset::PaintMarker,
    DefaultBrushPreset::PaintMarkerChisel,
    DefaultBrushPreset::PermanentFineMarker,
    DefaultBrushPreset::Monoline,
    DefaultBrushPreset::FountainPen,
    DefaultBrushPreset::Airbrush,
    DefaultBrushPreset::Spray,
    DefaultBrushPreset::Spatter,
    DefaultBrushPreset::ToothbrushSpray,
    DefaultBrushPreset::MistyGrain,
    DefaultBrushPreset::Scumble,
    DefaultBrushPreset::Eraser,
    DefaultBrushPreset::SoftEraser,
];
pub(crate) fn defaults(preset: DefaultBrushPreset) -> BrushSnapshot {
    tool_defaults(preset, layer_core::default_brush(preset))
}
fn tool_defaults(preset: DefaultBrushPreset, mut brush: BrushSnapshot) -> BrushSnapshot {
    brush.stabilization.strength = SMOOTHING;
    if layer_engine::can_taper(&brush) && !UNTAPERED_PRESETS.contains(&preset) {
        brush.taper.mode = layer_core::TaperMode::Auto;
    }
    brush
}
pub(crate) fn stamp_defaults(preset: DefaultBrushPreset) -> Option<BrushSnapshot> {
    layer_core::stamp_baseline(preset).map(|brush| tool_defaults(preset, brush))
}
fn spread_angle_follow(values: &mut BTreeMap<String, f32>, defaults: &BrushSnapshot, follow: &crate::tool_settings::AngleFollow) {
    use crate::tool_settings::{edit_value, value};
    let Some(read) = values.remove(follow.stored).and_then(|stored| edit_value(defaults, follow.stored, stored).ok()) else { return };
    for setting in follow.amounts {
        if let Some(amount) = value(&read, setting).filter(|&amount| value(defaults, setting) != Some(amount)) {
            values.entry(setting.into()).or_insert(amount);
        }
    }
}

pub(crate) fn baseline<'a>(
    preset: DefaultBrushPreset,
    layers: impl IntoIterator<Item = (&'a BTreeMap<String, f32>, crate::SavedBrushImages<'a>, Option<crate::BrushType>)>,
) -> BrushSnapshot {
    baseline_of(defaults(preset), stamp_defaults(preset), layers)
}
pub(crate) fn baseline_of<'a>(
    swept: BrushSnapshot,
    stamp: Option<BrushSnapshot>,
    layers: impl IntoIterator<Item = (&'a BTreeMap<String, f32>, crate::SavedBrushImages<'a>, Option<crate::BrushType>)>,
) -> BrushSnapshot {
    let Some(stamp) = stamp else { return swept };
    let edits = |brush: &BrushSnapshot, key: &str| (brush.is_stamp() || key != crate::tool_settings::ANTI_ALIASING)
        && (crate::tool_settings::supports(brush, key) || crate::tool_settings::supports_stored(brush, key));
    let mut stamp_edit = false;
    for (settings, images, brush_type) in layers {
        if brush_type.is_some() { break; }
        stamp_edit |= images.tip.is_some_and(|tip| *tip != crate::SavedBrushTip::Round) || images.second_tip.is_some()
            || settings.keys().any(|key| !edits(&swept, key) && edits(&stamp, key));
    }
    if stamp_edit { stamp } else { swept }
}
pub(crate) fn group_presets(group: ToolGroup) -> impl Iterator<Item = u32> {
    active_presets().filter(move |preset| preset.2 == group).map(|preset| preset.0 as u32)
}
pub(crate) fn group(id: u32) -> ToolGroup {
    PRESETS
        .iter()
        .find(|p| p.0 as u32 == id)
        .expect("validated brush")
        .2
}
/// The tool a preset selects.
pub(crate) fn tool(id: u32) -> Tool {
    RETOUCHING.iter().find(|r| r.0 as u32 == id).map_or_else(|| group(id).tool(), |r| r.1)
}
const PRESET_ICONS: [(DefaultBrushPreset, &str); 5] = [
    (DefaultBrushPreset::Marker, "marker"),
    (DefaultBrushPreset::SprayCan, "spray"),
    (DefaultBrushPreset::Spatter, "spray"),
    (DefaultBrushPreset::Spray, "spray"),
    (DefaultBrushPreset::DualTexture, "decoration"),
];
/// A preset's icon: its own where it has one, otherwise its medium for drawing
/// tools and its tool for sculpting, whose sets mix kinds of the same tool.
pub(crate) fn icon(id: u32) -> &'static str {
    PRESET_ICONS.iter().find(|p| p.0 as u32 == id).map_or_else(|| {
        let tool = tool(id);
        if crate::BrushSetFamily::of_tool(tool) == Some(crate::BrushSetFamily::Sculpt) { tool.command().icon().expect("sculpting tools have icons") } else { group(id).icon() }
    }, |p| p.1)
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct ToolPreviewMetrics {
    pub minimum_height: f32,
    pub preview_height: f32,
    pub caption_opacity: f32,
}
pub const TOOL_PREVIEW_METRICS: ToolPreviewMetrics = ToolPreviewMetrics {
    minimum_height: 54.,
    preview_height: 40.,
    caption_opacity: 0.2,
};
impl ToolPreviewMetrics {
    pub fn heights(self, caption_height: f32) -> [f32; 2] {
        let caption = caption_height.max(PANEL_CONTROL_METRICS.control_height);
        let minimum = self.minimum_height.max(caption);
        [minimum, minimum.max(self.preview_height + caption)]
    }
    pub fn layout(self, width: f32, height: f32, caption_height: f32) -> [Bounds; 2] {
        let caption = caption_height.max(PANEL_CONTROL_METRICS.control_height).min(height);
        let preview = self.preview_height.min(height);
        [
            Bounds { x: 0., y: ((height - caption - preview) / 2.).max(0.), width, height: preview },
            Bounds { x: 0., y: height - caption, width, height: caption },
        ]
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ToolSetItem {
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled_reason: Option<Arc<str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tooltip: Option<Arc<str>>,
    pub label: Arc<str>,
    pub icon: &'static str,
    pub action: UiAction,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tap_action: Option<UiAction>,
    pub selected: bool,
    /// Shared cached stroke preview, absent for non-painting tools.
    pub preview: Option<u32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changed: bool,
}
impl ToolSetItem {
    pub fn tap_action(&self) -> &UiAction {
        self.tap_action.as_ref().unwrap_or(&self.action)
    }
    pub fn set_key(&self) -> Option<crate::SetKey> {
        match self.action {
            UiAction::SelectLibrarySet { set }
            | UiAction::ChooseToolVariant { variant: crate::ToolVariant::BrushSet { set }, .. } => Some(set),
            UiAction::SelectToolGroup { group }
            | UiAction::SelectBrushSet { group }
            | UiAction::ChooseToolVariant { variant: crate::ToolVariant::BrushGroup { group }, .. } => {
                Some(crate::SetKey::Builtin(group))
            }
            _ => None,
        }
    }
    pub fn brush_preset_id(&self) -> Option<u32> {
        match self.action {
            UiAction::SelectBrush { id }
            | UiAction::ChooseToolVariant { variant: crate::ToolVariant::BrushPreset { id }, .. } => Some(id),
            _ => None,
        }
    }
    pub fn brush_menu(&self, localization: &Localizer) -> Option<crate::ContextMenu> {
        let id = self.brush_preset_id()?;
        Some(brush_menu(id, &self.label, id >= OWN_BRUSH_FIRST, self.changed, localization))
    }
}

pub fn tool_set_plus_menu(tool: Tool, localization: &Localizer) -> crate::ContextMenu {
    let tool = crate::brush_library::library_tool(tool);
    crate::ContextMenu {
        title: localization.text(MessageId::BRUSH_LIBRARY_TITLE).to_string(),
        sections: vec![vec![
            crate::ContextMenuItem::command(
                localization.text(MessageId::BRUSH_LIBRARY_NEW_SET).to_string(),
                UiAction::BrushLibrary { action: crate::BrushLibraryAction::NewSet { tool } },
            ),
            crate::ContextMenuItem::command(
                CommandId::ImportBrushes.localized_label(localization).to_string(),
                UiAction::BrushLibrary { action: crate::BrushLibraryAction::RequestImport },
            ),
            crate::ContextMenuItem::command(
                CommandId::BrushLibrary.localized_label(localization).to_string(),
                UiAction::Invoke { command: CommandId::BrushLibrary },
            ),
        ]],
    }
}

pub(crate) fn select_brush_action(id: u32, erasing: bool) -> UiAction {
    if erasing { UiAction::SelectEraserBrush { id } } else { UiAction::SelectBrush { id } }
}

pub fn brush_menu(id: u32, title: &str, own: bool, changed: bool, localization: &Localizer) -> crate::ContextMenu {
    use crate::brush_settings::BrushMenuAction as A;
    let item = |label: Arc<str>, action| crate::ContextMenuItem::command(label.to_string(), UiAction::BrushSettings { action: crate::BrushSettingsAction::Menu { id, action } });
    let text = |message| localization.text(message);
    let sections = [
        vec![Some(item(CommandId::EditBrush.localized_label(localization), A::Edit))],
        vec![Some(item(text(MessageId::BRUSH_MENU_DUPLICATE), A::Duplicate)),
            changed.then(|| item(text(MessageId::BRUSH_SETTINGS_SAVE_AS_NEW), A::SaveAsNew)),
            own.then(|| item(text(MessageId::BRUSH_MENU_RENAME), A::Rename))],
        vec![changed.then(|| item(text(MessageId::BRUSH_SETTINGS_RESET), A::Reset)), own.then(|| item(text(MessageId::BRUSH_MENU_DELETE), A::Delete))],
    ].into_iter().map(|items| items.into_iter().flatten().collect::<Vec<_>>()).filter(|items| !items.is_empty()).collect();
    crate::ContextMenu { title: title.to_owned(), sections }
}
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ToolSetView {
    pub groups: Vec<ToolSetItem>,
    pub subtools: Vec<ToolSetItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edit: Option<UiAction>,
}

pub fn tool_set_columns(width: f32, natural: &[f32], rows: bool) -> Vec<f32> {
    if !width.is_finite() || width <= 0. || natural.is_empty() || natural.len() > 256
        || natural.iter().any(|size| !size.is_finite() || *size < 0.) { return Vec::new(); }
    if rows { return vec![width]; }
    let limit = natural.len().min(16);
    let largest = natural.iter().copied().fold(0., f32::max);
    let mut count = ((width / (largest + TILE_GAP)).floor() as usize).clamp(1, limit);
    let requested = |count: usize| {
        let mut columns = vec![0f32; count];
        for (index, size) in natural.iter().enumerate() { columns[index % count] = columns[index % count].max(*size); }
        columns
    };
    while count < limit {
        let next = requested(count + 1);
        if next.iter().sum::<f32>() + TILE_GAP * count as f32 > width { break; }
        count += 1;
    }
    let mut columns = requested(count);
    if count == 1 { columns[0] = width; return columns; }
    let extra = (width - TILE_GAP * (count - 1) as f32 - columns.iter().sum::<f32>()).max(0.);
    let each = (extra / count as f32).floor();
    let remaining = extra - each * count as f32;
    for (index, column) in columns.iter_mut().enumerate() { *column += each + (remaining - index as f32).clamp(0., 1.); }
    columns
}

#[test]
fn tool_set_columns_align_wrapped_rows_instead_of_greedily_packing_the_first_row() {
    let sizes = [75., 122., 84., 83., 93.];
    assert_eq!(tool_set_columns(380., &sizes, false), [112., 151., 113.]);
    assert_eq!(tool_set_columns(288., &sizes, false), [129., 157.]);
    assert_eq!(tool_set_columns(128., &sizes, true), [128.]);
    assert_eq!(tool_set_columns(60., &sizes, false), [60.]);
    assert!(tool_set_columns(f32::NAN, &sizes, false).is_empty());
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct ToolSetPresentation<'a> {
    pub groups: &'a [ToolSetItem],
    pub subtools: &'a [ToolSetItem],
    pub edit: Option<&'a UiAction>,
    #[serde(flatten)]
    pub metrics: ToolSetPresentationMetrics,
}
#[derive(Clone, Copy, Debug, Serialize)]
pub struct ToolSetPresentationMetrics {
    pub groups_are_rows: bool,
    pub groups_visible: bool,
    pub subtools_visible: bool,
    pub group_height: f32,
    pub group_min_width: f32,
    pub plain_height: f32,
    pub gap: f32,
    pub spacing: f32,
}
impl std::ops::Deref for ToolSetPresentation<'_> {
    type Target = ToolSetPresentationMetrics;
    fn deref(&self) -> &Self::Target { &self.metrics }
}
impl ToolSetView {
    pub fn presentation(&self, panel: Panel, sets_column: bool) -> ToolSetPresentation<'_> {
        let metrics = ToolSetPresentationMetrics::new(panel, sets_column, self.subtools.iter().map(|item| &item.action));
        ToolSetPresentation { metrics,
            groups: if metrics.groups_visible { &self.groups } else { &[] },
            subtools: if metrics.subtools_visible { &self.subtools } else { &[] },
            edit: self.edit.as_ref() }
    }
}
impl ToolSetPresentationMetrics {
    pub fn new<'a>(panel: Panel, sets_column: bool, actions: impl Iterator<Item = &'a UiAction>) -> Self {
        let groups_are_rows = matches!(panel, Panel::BrushSets | Panel::SculptSets);
        let selection = !groups_are_rows && actions.into_iter().any(|action| matches!(action, UiAction::Invoke { command: CommandId::TonalSelect }));
        Self {
            groups_are_rows, groups_visible: !(panel == Panel::Tools && sets_column), subtools_visible: !groups_are_rows,
            group_height: if groups_are_rows { 44. } else { PANEL_CONTROL_METRICS.control_height },
            group_min_width: if groups_are_rows { BRUSH_SETS_MIN_WIDTH - 2. * PANEL_CONTENT_INSET } else { -1. },
            plain_height: if selection { 32. } else { 44. }, gap: PANEL_GROUP_SPACING, spacing: TILE_GAP,
        }
    }
}

impl crate::UiState {
    pub(crate) fn is_erasing(&self) -> bool {
        self.brush.tool == Tool::Eraser
    }
    pub(crate) fn shown_tool(&self) -> Tool {
        if self.is_erasing() { Tool::Eraser } else { self.library_faces.brush_memory_tool(self.brush.preset, self.brush.tool) }
    }
    pub(crate) fn is_borrowed_eraser(&self) -> bool {
        self.is_erasing()
            && !self.library_faces.brush_face(self.brush.preset).is_some_and(|f| f.tool == Tool::Eraser)
    }
    pub fn tool_panel_presentation<'a>(&'a self, panel: Panel, drawer: Option<&'a ContentDrawer>) -> ToolSetPresentation<'a> {
        drawer.and_then(|drawer| drawer.tool_set.as_ref()).unwrap_or_else(|| self.tool_panel(panel))
            .presentation(panel, drawer.is_some_and(|drawer| drawer.sets_column))
    }
}

/// Hosts render these projections without deciding which tools belong together.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ToolPanels {
    pub brush_sets: ToolSetView,
    pub sculpt_sets: ToolSetView,
    pub tools: ToolSetView,
}
impl ToolPanels {
    pub fn view<'a>(&'a self, panel: crate::Panel, active: &'a ToolSetView) -> &'a ToolSetView {
        match panel {
            crate::Panel::BrushSets => &self.brush_sets,
            crate::Panel::SculptSets => &self.sculpt_sets,
            crate::Panel::Tools => &self.tools,
            _ => active,
        }
    }
}
impl crate::UiState {
    pub fn tool_panel(&self, panel: crate::Panel) -> &ToolSetView {
        self.tool_panels.view(panel, &self.tool_set)
    }
}
/// Retouching tools paint with pixels from the image rather than a color.
pub(crate) fn is_retouching(tool: Tool) -> bool {
    matches!(tool, Tool::Clone | Tool::Heal | Tool::SpotHeal)
}

pub(crate) fn view(
    brush: &BrushState,
    shown_tool: Tool,
    canvas_tool: LayerCanvasTool,
    memory: &ToolMemory,
    resolved: &crate::brush_library::ResolvedLibrary,
    show_changed: bool,
    localizer: &Localizer,
) -> ToolSetView {
    if let LayerCanvasTool::Figure { shape, paint } = canvas_tool {
        return ToolSetView { edit: None, groups: Vec::new(), subtools: crate::session::figures::modes(shape, paint, localizer) };
    }
    if canvas_tool.picks_color() {
        return ToolSetView::default();
    }
    if canvas_tool != LayerCanvasTool::Paint {
        let (label, icon) = match canvas_tool {
            LayerCanvasTool::Hand => (MessageId::TOOL_MODE_HAND, "hand"),
            LayerCanvasTool::Zoom => (MessageId::COMMAND_ZOOM, "search"),
            LayerCanvasTool::RotateView => (MessageId::COMMAND_ROTATE_VIEW, "rotate-right"),
            LayerCanvasTool::Crop => (MessageId::TOOL_MODE_CROP, "crop"),
            LayerCanvasTool::Text => (MessageId::COMMAND_TEXT, "text"),
            LayerCanvasTool::Balloon => (MessageId::COMMAND_BALLOON, "balloon"),
            LayerCanvasTool::RefineEdge => (MessageId::TOOLBAR_REFINE_EDGE, "refine-edge"),
            _ => return ToolSetView::default(),
        };
        let item = ToolSetItem { enabled: true, disabled_reason: None, tooltip: None,
            label: localizer.text(label),
            icon,
            selected: true,
            preview: None,
            changed: false,
            action: UiAction::Layer {
                action: LayerAction::Tool { tool: canvas_tool },
            },
            tap_action: None,
        };
        return ToolSetView { edit: None, groups: Vec::new(), subtools: vec![item] };
    }
    let active_set = resolved.set_of(brush.preset).unwrap_or_else(|| crate::brush_library::SetKey::Builtin(group(brush.base)));
    let item = |id: u32, label: Arc<str>| ToolSetItem { enabled: true, disabled_reason: None, tooltip: None,
        label,
        icon: icon(memory.base_id(id)),
        action: UiAction::SelectBrush { id },
        tap_action: None,
        selected: id == brush.preset,
        preview: Some(id),
        changed: show_changed && memory.has_changes(id),
    };
    let mut subtools: Vec<ToolSetItem> = resolved
        .brushes_of(active_set)
        .iter()
        .copied()
        .filter_map(|id| Some(item(id, memory.label(id, localizer)?)))
        .collect();
    if subtools.is_empty()
        && memory.exists(brush.preset)
        && let Some(label) = memory.label(brush.preset, localizer)
    {
        subtools.push(item(brush.preset, label));
    }
    let mut visible_sets = resolved.sets_of(shown_tool).to_vec();
    if !visible_sets.contains(&active_set) {
        visible_sets.push(active_set);
    }
    ToolSetView { edit: None,
        groups: visible_sets
            .into_iter()
            .map(|set| {
                let action = match set {
                    crate::brush_library::SetKey::Builtin(group) => UiAction::SelectToolGroup { group },
                    crate::brush_library::SetKey::Own(_) => UiAction::SelectLibrarySet { set },
                };
                ToolSetItem { enabled: true, disabled_reason: None, tooltip: None,
                    label: resolved.set_label(memory, set, localizer),
                    icon: resolved.set_icon(memory, set),
                    action,
                    tap_action: None,
                    selected: set == active_set,
                    preview: None,
                    changed: false,
                }
            })
            .collect(),
        subtools,
    }
}

pub(crate) fn is_zero(value: &u64) -> bool { *value == 0 }

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OwnBrush {
    pub base: u32,
    pub name: String,
    #[serde(default, deserialize_with = "crate::lenient::or_default", skip_serializing_if = "Option::is_none")]
    pub recipe: Option<layer_core::recipe::SavedRecipe>,
    #[serde(default, deserialize_with = "crate::lenient::map", skip_serializing_if = "BTreeMap::is_empty")]
    pub settings: BTreeMap<String, f32>,
    #[serde(default, deserialize_with = "crate::lenient::map", skip_serializing_if = "BTreeMap::is_empty")]
    pub colors: BTreeMap<String, layer_core::color::RgbColor>,
    #[serde(default, deserialize_with = "crate::lenient::map", skip_serializing_if = "BTreeMap::is_empty")]
    pub curves: crate::CurveOverrides,
    #[serde(default, deserialize_with = "crate::brush_settings::saved_tip", skip_serializing_if = "Option::is_none")]
    pub tip: Option<crate::SavedBrushTip>,
    #[serde(default, deserialize_with = "crate::brush_settings::saved_tip", skip_serializing_if = "Option::is_none")]
    pub second_tip: Option<crate::SavedBrushTip>,
    #[serde(default, deserialize_with = "crate::brush_settings::saved_texture", skip_serializing_if = "Option::is_none")]
    pub texture: Option<crate::SavedBrushTexture>,
    #[serde(default, deserialize_with = "crate::lenient::or_default", skip_serializing_if = "Option::is_none")]
    pub brush_type: Option<crate::BrushType>,
    #[serde(default, deserialize_with = "crate::lenient::or_default", skip_serializing_if = "crate::brush_pack::is_absent_options")]
    pub options: Option<layer_core::BrushOptions>,
    #[serde(default, deserialize_with = "crate::lenient::or_default", skip_serializing_if = "Option::is_none")]
    pub original: Option<u32>,
    #[serde(default, deserialize_with = "crate::lenient::or_default", skip_serializing_if = "Option::is_none")]
    pub uid: Option<layer_core::authored::PortableId>,
    #[serde(default, deserialize_with = "crate::lenient::or_default", skip_serializing_if = "Option::is_none")]
    pub meta: Option<crate::brush_library::BrushMeta>,
    #[serde(default, deserialize_with = "crate::lenient::or_default", skip_serializing_if = "is_zero")]
    pub generation: u64,
    #[serde(skip)]
    pub(crate) kept: crate::brush_recipes::Kept,
}

#[derive(Clone, Debug, Default)]
struct CompiledCurveCache(BTreeMap<u32, Arc<layer_core::CompiledCurveSet>>);

impl PartialEq for CompiledCurveCache {
    fn eq(&self, _: &Self) -> bool { true }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ToolMemory {
    #[serde(default, deserialize_with = "crate::lenient::map")]
    pub(crate) tools: BTreeMap<Tool, u32>,
    #[serde(default, deserialize_with = "crate::lenient::map")]
    pub(crate) groups: BTreeMap<ToolGroup, u32>,
    #[serde(default, deserialize_with = "crate::lenient::or_default", skip_serializing_if = "Option::is_none")]
    pub(crate) drawing: Option<u32>,
    #[serde(default, deserialize_with = "crate::lenient::or_default", skip_serializing_if = "Option::is_none")]
    pub(crate) sculpt: Option<u32>,
    #[serde(default, deserialize_with = "crate::lenient::or_default", skip_serializing_if = "Option::is_none")]
    pub(crate) eraser: Option<u32>,
    #[serde(default, deserialize_with = "crate::lenient::or_default", skip_serializing_if = "Option::is_none")]
    pub(crate) transform_mode: Option<crate::session::operation::TransformMode>,
    #[serde(default, serialize_with = "crate::lenient::u32_map_ser", deserialize_with = "crate::lenient::nested_map")]
    pub overrides: BTreeMap<u32, BTreeMap<String, f32>>,
    #[serde(default, serialize_with = "crate::lenient::u32_map_ser", deserialize_with = "crate::lenient::nested_map", skip_serializing_if = "BTreeMap::is_empty")]
    pub eraser_values: BTreeMap<u32, BTreeMap<String, f32>>,
    #[serde(default, serialize_with = "crate::lenient::u32_map_ser", deserialize_with = "crate::lenient::nested_map", skip_serializing_if = "BTreeMap::is_empty")]
    pub colors: BTreeMap<u32, BTreeMap<String, layer_core::color::RgbColor>>,
    #[serde(default, serialize_with = "crate::lenient::u32_map_ser", deserialize_with = "crate::lenient::nested_map", skip_serializing_if = "BTreeMap::is_empty")]
    pub curves: BTreeMap<u32, crate::CurveOverrides>,
    #[serde(default, serialize_with = "crate::lenient::u32_map_ser", deserialize_with = "crate::brush_settings::saved_tips", skip_serializing_if = "BTreeMap::is_empty")]
    pub tips: BTreeMap<u32, crate::SavedBrushTip>,
    #[serde(default, serialize_with = "crate::lenient::u32_map_ser", deserialize_with = "crate::brush_settings::saved_tips", skip_serializing_if = "BTreeMap::is_empty")]
    pub second_tips: BTreeMap<u32, crate::SavedBrushTip>,
    #[serde(default, serialize_with = "crate::lenient::u32_map_ser", deserialize_with = "crate::brush_settings::saved_textures", skip_serializing_if = "BTreeMap::is_empty")]
    pub textures: BTreeMap<u32, crate::SavedBrushTexture>,
    #[serde(default, serialize_with = "crate::lenient::u32_map_ser", deserialize_with = "crate::brush_settings::saved_textures", skip_serializing_if = "BTreeMap::is_empty")]
    pub second_textures: BTreeMap<u32, crate::SavedBrushTexture>,
    #[serde(default, serialize_with = "crate::lenient::u32_map_ser", deserialize_with = "crate::lenient::map", skip_serializing_if = "BTreeMap::is_empty")]
    pub brush_types: BTreeMap<u32, crate::BrushType>,
    #[serde(default, serialize_with = "crate::lenient::u32_map_ser", deserialize_with = "crate::lenient::map", skip_serializing_if = "BTreeMap::is_empty")]
    pub panel: BTreeMap<u32, Vec<String>>,
    #[serde(default, serialize_with = "crate::lenient::u32_map_ser", deserialize_with = "crate::lenient::map", skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) brushes: BTreeMap<u32, OwnBrush>,
    #[serde(default, deserialize_with = "crate::lenient::or_default", skip_serializing_if = "Option::is_none")]
    next_brush: Option<u32>,
    #[serde(default, serialize_with = "crate::lenient::u32_map_ser", deserialize_with = "crate::lenient::map", skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) sets: BTreeMap<u32, crate::brush_library::OwnSet>,
    #[serde(default, deserialize_with = "crate::lenient::or_default", skip_serializing_if = "Option::is_none")]
    next_set: Option<u32>,
    #[serde(default, deserialize_with = "crate::lenient::vec", skip_serializing_if = "Vec::is_empty")]
    pub(crate) set_order: Vec<crate::brush_library::SetKey>,
    #[serde(default, deserialize_with = "crate::lenient::map_of_vecs", skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) members: BTreeMap<crate::brush_library::SetKey, Vec<u32>>,
    #[serde(default, deserialize_with = "crate::lenient::vec", skip_serializing_if = "Vec::is_empty")]
    pub(crate) pins: Vec<u32>,
    #[serde(default, deserialize_with = "crate::lenient::vec", skip_serializing_if = "Vec::is_empty")]
    pub(crate) recent: Vec<u32>,
    #[serde(default, deserialize_with = "crate::lenient::vec", skip_serializing_if = "Vec::is_empty")]
    pub(crate) eraser_recent: Vec<u32>,
    #[serde(default, deserialize_with = "crate::lenient::map", skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) remembered_sets: BTreeMap<crate::brush_library::SetKey, u32>,
    #[serde(default, serialize_with = "crate::lenient::u32_map_ser", deserialize_with = "crate::lenient::map", skip_serializing_if = "BTreeMap::is_empty")]
    pub deleted: BTreeMap<u32, u32>,
    #[serde(default, serialize_with = "crate::lenient::u32_map_ser", deserialize_with = "crate::lenient::map", skip_serializing_if = "BTreeMap::is_empty")]
    pub deletion_epochs: BTreeMap<u32, u64>,
    #[serde(default, serialize_with = "crate::lenient::u32_map_ser", deserialize_with = "crate::lenient::map", skip_serializing_if = "BTreeMap::is_empty")]
    pub deleted_brush_uids: BTreeMap<u32, layer_core::authored::PortableId>,
    #[serde(default, serialize_with = "crate::lenient::u32_map_ser", deserialize_with = "crate::lenient::map", skip_serializing_if = "BTreeMap::is_empty")]
    pub deleted_set_uids: BTreeMap<u32, layer_core::authored::PortableId>,
    #[serde(default, deserialize_with = "crate::lenient::or_default", skip_serializing_if = "is_zero")]
    pub next_deletion: u64,
    #[serde(skip)]
    compiled_curves: CompiledCurveCache,
}
pub(crate) fn merged_curves(saved: &crate::CurveOverrides, live: &crate::CurveOverrides) -> crate::CurveOverrides {
    let mut curves = saved.clone();
    for (&key, choice) in live {
        match choice {
            crate::CurveChoice::Points(_) => { curves.insert(key, choice.clone()); }
            crate::CurveChoice::Shared => { curves.remove(&key); }
        }
    }
    curves
}

fn effective_curve_entries<'a>(
    live: Option<&'a crate::CurveOverrides>, saved: Option<&'a crate::CurveOverrides>,
) -> impl Iterator<Item = (layer_core::ResponseChannel, &'a [[f32; 2]])> {
    let from_live = live.into_iter().flat_map(BTreeMap::iter)
        .filter_map(|(&k, c)| Some((k.response_channel()?, c.points()?)));
    let from_saved = saved.into_iter().flat_map(BTreeMap::iter)
        .filter(move |&(k, _)| !live.is_some_and(|l| l.contains_key(k)))
        .filter_map(|(&k, c)| Some((k.response_channel()?, c.points()?)));
    from_live.chain(from_saved)
}

fn eval_brush_curve(
    evaluator: layer_core::CurveEvaluator, table: Option<&layer_core::NaturalCurveTable>, points: &[[f32; 2]],
) -> layer_core::BrushCurve {
    match evaluator {
        layer_core::CurveEvaluator::CapyResponse => crate::brush_settings::compile_brush_curve(points),
        layer_core::CurveEvaluator::NaturalTable => {
            let built = table.is_none().then(|| layer_core::NaturalCurveTable::from_knots(points));
            let t = table.or(built.as_ref()).unwrap();
            crate::brush_settings::sample_brush_curve(|x| t.sample(x))
        }
    }
}

pub(crate) fn preview_curve_edit(
    brush: &mut BrushSnapshot, key: crate::BrushCurveKey, points: &[[f32; 2]],
) -> layer_core::BrushCurve {
    let table = if brush.curve_evaluator == layer_core::CurveEvaluator::NaturalTable
        && let Some(ch) = key.response_channel()
    {
        brush.natural_curves = Some(layer_core::CompiledCurveSet::with_channel(
            brush.natural_curves.as_ref(), ch, Some(points),
        ));
        brush.natural_curves.as_ref().and_then(|s| s.table(ch))
    } else { None };
    eval_brush_curve(brush.curve_evaluator, table, points)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn finalize_brush(
    base_id: u32, brush: &mut BrushSnapshot, values: Option<&BTreeMap<String, f32>>,
    saved_settings: Option<&BTreeMap<String, f32>>, rebased: bool,
    curves: Option<&crate::CurveOverrides>, saved: Option<&crate::CurveOverrides>,
    cached: Option<&Arc<layer_core::CompiledCurveSet>>,
) {
    if brush.options.as_ref().is_some_and(|o| o.spacing_caps_size) {
        let has = |k: &str| (!rebased && saved_settings.is_some_and(|s| s.contains_key(k)))
            || values.is_some_and(|v| v.contains_key(k));
        if !has("max_size") { brush.bounds.maximum_size = layer_core::tip_size_unit_px(&brush.tip); }
        if !has("min_size") { brush.bounds.minimum_size = 1.0; }
    }
    brush.diameter = brush.resolved_diameter();
    let merged = saved.filter(|_| rebased).map(|saved| merged_curves(saved, curves.unwrap_or(&BTreeMap::new())));
    let (curves, saved) = if merged.is_some() { (merged.as_ref(), None) } else { (curves, saved) };
    resolve_curves(base_id, brush, curves, saved, cached);
}

fn resolve_curves(
    base_id: u32, brush: &mut BrushSnapshot, curves: Option<&crate::CurveOverrides>,
    saved: Option<&crate::CurveOverrides>, cached: Option<&Arc<layer_core::CompiledCurveSet>>,
) {
    let entries = || effective_curve_entries(curves, saved);
    brush.natural_curves = (brush.curve_evaluator == layer_core::CurveEvaluator::NaturalTable).then(|| {
        let known = cached.or(brush.natural_curves.as_ref());
        known.filter(|c| c.matches_entries(entries())).cloned()
            .unwrap_or_else(|| layer_core::CompiledCurveSet::compile_updating(known, entries()))
    });
    if curves.is_none_or(BTreeMap::is_empty) { return; }
    if let Some(second) = brush.second_brush.as_mut().filter(|second| !second.brush.mappings.is_empty()) {
        let mut mappings = second.brush.mappings.to_vec();
        for (index, mapping) in mappings.iter_mut().enumerate() {
            let own = crate::BrushCurveKey::of_rule(crate::TipTarget::Second, &second.brush.mappings, index);
            let Some(points) = own.and_then(|key| crate::brush_settings::curve_points_in(curves?, key)) else { continue };
            mapping.curve = eval_brush_curve(brush.curve_evaluator, None, points);
            if let Some(rule) = &mut mapping.rule { Arc::make_mut(rule).curve = None; }
        }
        second.brush.mappings = mappings.into();
    }
    let (mut native, mut mappings) = (None, brush.mappings.to_vec());
    for (index, mapping) in mappings.iter_mut().enumerate().filter(|(_, mapping)| !crate::tool_settings::falls_off(mapping)) {
        let (shared, own) = (
            crate::BrushCurveKey::Input(crate::PenInput::of(mapping.sensor)),
            crate::BrushCurveKey::of_rule(crate::TipTarget::Primary, &brush.mappings, index),
        );
        let saved_points = |key| saved.and_then(|m| crate::brush_settings::curve_points_in(m, key));
        let live_shared = || curves.and_then(|m| crate::brush_settings::curve_points_in(m, shared));
        let chosen = match own.and_then(|k| curves.and_then(|c| crate::brush_settings::curve_choice_in(c, k)).map(|choice| (k, choice))) {
            Some((k, crate::CurveChoice::Points(p))) => Some((k, p.as_slice())),
            Some((k, crate::CurveChoice::Shared)) => live_shared().or_else(|| saved_points(shared)).map(|p| (shared, p)).or_else(|| {
                saved_points(k)?;
                let n = native.get_or_insert_with(|| preset(base_id).map(defaults).ok());
                mapping.curve = n.as_ref()
                    .and_then(|n| n.mappings.iter().find(|m| m.target == mapping.target && m.sensor == mapping.sensor))
                    .map_or(layer_core::BrushCurve::LINEAR, |m| m.curve);
                None
            }),
            None if own.and_then(saved_points).is_some() => None,
            None => live_shared().map(|p| (shared, p)),
        };
        if let Some((source_key, chosen_pts)) = chosen {
            let table = brush.natural_curves.as_deref().and_then(|s| s.table(source_key.response_channel()?));
            mapping.curve = eval_brush_curve(brush.curve_evaluator, table, chosen_pts);
            if let Some(rule) = &mut mapping.rule { Arc::make_mut(rule).curve = None; }
        }
    }
    brush.mappings = mappings.into();
}

fn ordered_settings(values: &BTreeMap<String, f32>) -> impl Iterator<Item = (&String, &f32)> {
    const FIRST: [&str; 5] = ["watercolor_character_scale", "input_filter", "amplitude_law", "paint", "second_mode"];
    const LAST: &str = "fade_steps";
    FIRST
        .into_iter()
        .filter_map(|key| values.get_key_value(key))
        .chain(values.iter().filter(|(key, _)| !FIRST.contains(&key.as_str()) && *key != LAST))
        .chain(values.get_key_value(LAST))
}

impl ToolMemory {
    pub(crate) fn command_preset(&self, resolved: &crate::brush_library::ResolvedLibrary, command: CommandId) -> Option<u32> {
        Some(match command {
            CommandId::DrawingBrush => self.drawing_in(resolved),
            CommandId::Sculpt => self.sculpt_in(resolved),
            _ => self.tool_in(resolved, command.paint_tool()?),
        })
    }
    pub(crate) fn command_preset_in(
        &self,
        resolved: &crate::brush_library::ResolvedLibrary,
        command: CommandId,
        brush: &BrushState,
        canvas_tool: LayerCanvasTool,
    ) -> Option<u32> {
        let remembered = self.command_preset(resolved, command)?;
        let active = canvas_tool == LayerCanvasTool::Paint && match command {
            CommandId::Eraser => brush.tool == Tool::Eraser,
            CommandId::DrawingBrush => brush.tool != Tool::Eraser && resolved.brush_family(self, brush.preset) == Some(crate::BrushSetFamily::Drawing),
            CommandId::Sculpt => brush.tool != Tool::Eraser && resolved.brush_family(self, brush.preset) == Some(crate::BrushSetFamily::Sculpt),
            _ => brush.tool != Tool::Eraser && command.paint_tool().is_some_and(|t| resolved.brush_memory_tool(self, brush.preset).unwrap_or(brush.tool) == t),
        };
        Some(if active { brush.preset } else { remembered })
    }
    pub fn can_erase(&self, id: u32) -> bool {
        if !self.exists(id) { return false; }
        let Ok(brush) = self.base(id).map(layer_core::default_brush) else { return false };
        let brush_type = self.brush_types.get(&id).copied().or_else(|| self.brushes.get(&id).and_then(OwnBrush::other_type));
        if self.is_native_eraser(id) && brush_type.is_none_or(|t| crate::BrushType::of(&brush) == Some(t)) { return true; }
        match brush_type {
            Some(t) => matches!(t, crate::BrushType::Stamp | crate::BrushType::DryMedia | crate::BrushType::Ink),
            None => brush.execution == layer_core::BrushExecution::Dry && !brush.moves_paint_only(),
        }
    }
    pub(crate) fn is_native_eraser(&self, id: u32) -> bool { self.operation_tool(id).ok() == Some(Tool::Eraser) }
    pub(crate) fn is_borrowed_eraser(&self, id: u32) -> bool { self.exists(id) && !self.is_native_eraser(id) }
    pub(crate) fn legacy_readable_eraser(&self, id: u32) -> bool { self.base_id(id) == DefaultBrushPreset::Eraser as u32 }
    pub(crate) fn is_eraser_working_setting(setting: &str) -> bool { matches!(setting, "size" | "flow") }
    pub fn validate_eraser_values(&self, id: u32) -> Result<(), String> {
        if !self.can_erase(id) || self.is_native_eraser(id) { return Err("Invalid eraser working values".into()); }
        if let Some(values) = self.eraser_values.get(&id) {
            let defaults = self.type_defaults(id)?;
            for (setting, &value) in values {
                if !Self::is_eraser_working_setting(setting) { return Err("Invalid eraser working setting".into()); }
                crate::tool_settings::edit_value(&defaults, setting, value).map_err(crate::WorkspaceValidationError::diagnostic)?;
            }
        }
        self.brush_in_for(id, layer_core::color::RgbSpace::Srgb, true)?;
        Ok(())
    }
    pub(crate) fn fallback_brush_for(&self, id: u32, tool: Tool, erasing: bool) -> u32 {
        if erasing { self.eraser_in(&crate::brush_library::ResolvedLibrary::of(self)) }
        else { self.deleted.get(&id).copied().filter(|&b| self.exists(b)).unwrap_or_else(|| self.tool(tool)) }
    }
    pub(crate) fn prune_eraser_state(&mut self, follow_deleted: bool) {
        self.eraser = self.eraser
            .and_then(|id| if follow_deleted && !self.exists(id) { self.deleted.get(&id).copied().filter(|&b| self.exists(b)) } else { Some(id) })
            .filter(|&id| self.can_erase(id));
        let mut seen = std::collections::BTreeSet::new();
        let recent: Vec<u32> = self.eraser_recent.iter().copied()
            .filter(|&id| self.can_erase(id) && seen.insert(id))
            .take(crate::brush_library::MAX_RECENT_BRUSHES).collect();
        self.eraser_recent = recent;
        let invalid: Vec<u32> = self.eraser_values.keys().copied().filter(|&id| !self.can_erase(id) || self.is_native_eraser(id)).collect();
        for id in invalid { self.eraser_values.remove(&id); }
    }
    pub(crate) fn eraser_in(&self, resolved: &crate::brush_library::ResolvedLibrary) -> u32 {
        self.eraser.filter(|&id| self.can_erase(id)).or_else(|| self.native_eraser_in(resolved)).unwrap_or_else(|| Tool::Eraser.default_preset())
    }
    pub(crate) fn native_eraser_in(&self, resolved: &crate::brush_library::ResolvedLibrary) -> Option<u32> {
        let valid = |id: u32| self.valid_tool_brush_in(resolved, Tool::Eraser, id) && self.can_erase(id);
        self.tools.get(&Tool::Eraser).copied().filter(|&id| valid(id))
            .or_else(|| Some(DefaultBrushPreset::Eraser as u32).filter(|&id| valid(id)))
            .or_else(|| group_presets(ToolGroup::Eraser).find(|&id| valid(id)))
            .or_else(|| resolved.brushes_of(crate::brush_library::SetKey::Builtin(ToolGroup::Eraser)).iter().copied().find(|&id| self.can_erase(id)))
            .or_else(|| Some(self.tool_in(resolved, Tool::Eraser)).filter(|&id| self.can_erase(id)))
    }
    pub(crate) fn remember_eraser(&mut self, id: u32) -> bool {
        if !self.can_erase(id) { return false; }
        let mut changed = self.eraser != Some(id);
        self.eraser = Some(id);
        if self.is_native_eraser(id) { changed |= self.remember(id); }
        changed
    }
    pub fn record_eraser_recent(&mut self, id: u32) -> bool {
        if !self.can_erase(id) { return false; }
        let before = self.eraser_recent.clone();
        self.eraser_recent.retain(|&e| e != id);
        self.eraser_recent.insert(0, id);
        self.eraser_recent.truncate(crate::brush_library::MAX_RECENT_BRUSHES);
        self.eraser_recent != before
    }
    pub(crate) fn tooltip_label(
        &self,
        resolved: &crate::brush_library::ResolvedLibrary,
        command: CommandId,
        label: &str,
        brush: &BrushState,
        canvas_tool: LayerCanvasTool,
        localizer: &Localizer,
    ) -> String {
        if command == CommandId::CenterZoomClicks { return localizer.text(MessageId::ZOOM_TOOL_CENTER_ON_CLICK_TOOLTIP).to_string(); }
        if command == CommandId::Eraser { return label.to_string(); }
        let Some(preset) = self.command_preset_in(resolved, command, brush, canvas_tool) else { return label.to_string(); };
        let medium = group(self.base_id(preset)).localized_label(localizer);
        if medium.as_ref() == label { label.to_string() } else { format!("{medium} · {label}") }
    }
    pub fn remember(&mut self, id: u32) -> bool {
        let base = self.base_id(id);
        let resolved = crate::brush_library::ResolvedLibrary::of(self);
        let set = resolved.set_of(id).unwrap_or_else(|| crate::brush_library::SetKey::Builtin(group(base)));
        let mut changed = false;
        if let Some(mem_tool) = resolved.brush_memory_tool(self, id) {
            changed |= self.tools.insert(mem_tool, id) != Some(id);
            if mem_tool == Tool::Eraser && self.can_erase(id) {
                changed |= self.eraser != Some(id);
                self.eraser = Some(id);
            }
        }
        changed |= self.remembered_sets.insert(set, id) != Some(id);
        if let crate::brush_library::SetKey::Builtin(g) = set {
            changed |= self.groups.insert(g, id) != Some(id);
        }
        match resolved.brush_family(self, id) {
            Some(crate::BrushSetFamily::Drawing) => {
                changed |= self.drawing != Some(id);
                self.drawing = Some(id);
            }
            Some(crate::BrushSetFamily::Sculpt) => {
                changed |= self.sculpt != Some(id);
                self.sculpt = Some(id);
            }
            Some(crate::BrushSetFamily::Eraser) | None => {}
        }
        changed
    }
    pub(crate) fn bump_brush_generation(&mut self, id: u32) {
        if let Some(own) = self.brushes.get_mut(&id) {
            own.generation = own.generation.wrapping_add(1);
        }
    }
    pub(crate) fn bump_set_generation(&mut self, set: crate::brush_library::SetKey) {
        if let crate::brush_library::SetKey::Own(id) = set && let Some(own) = self.sets.get_mut(&id) {
            own.generation = own.generation.wrapping_add(1);
        }
    }
    pub fn set_override(&mut self, id: u32, setting: &str, value: f32, localizer: &Localizer) -> Result<(), String> {
        self.set_override_for(id, setting, value, false, localizer)
    }
    pub(crate) fn set_override_for(&mut self, id: u32, setting: &str, value: f32, erasing: bool, localizer: &Localizer) -> Result<(), String> {
        if let Some((target, index)) = crate::tool_settings::tip_image_of(setting) {
            let tip = self.tip_of(id, target)?;
            let weight = |at| if at == index { value } else { tip.weight(at) };
            return self.set_tip(id, target, tip.clone().weighed(weight));
        }
        let defaults = self.setting_defaults_in(id, layer_core::color::RgbSpace::Srgb)?;
        let setting = crate::tool_settings::stored(setting, &defaults);
        let edited = crate::tool_settings::edit(&defaults, setting, value, localizer)?;
        let default = crate::tool_settings::value(&defaults, setting).ok_or("Unknown tool setting")?;
        let use_eraser = erasing && self.is_borrowed_eraser(id) && Self::is_eraser_working_setting(setting);
        let before = (!use_eraser).then(|| self.overrides.get(&id).cloned());
        let map = if use_eraser { &mut self.eraser_values } else { &mut self.overrides };
        let values = map.entry(id).or_default();
        if let Some(follow) = crate::tool_settings::angle_follow_of(setting) { spread_angle_follow(values, &defaults, follow); }
        if !use_eraser && let Some(superseded) = crate::tool_settings::supersedes(setting) { values.remove(superseded); }
        if edited == defaults || value == default { values.remove(setting); } else { values.insert(setting.into(), value); }
        if values.is_empty() { map.remove(&id); }
        if setting == crate::tool_settings::ANTI_ALIASING && crate::BrushType::of(&defaults) == Some(crate::BrushType::Ink) {
            self.settle_type(id, crate::BrushType::Ink)?;
        }
        if let Some(before) = before && !crate::tool_settings::is_working_setting(setting) && self.overrides.get(&id) != before.as_ref() {
            self.bump_brush_generation(id);
        }
        if setting == "curve_evaluator" {
            self.refresh_compiled_curves(id);
        }
        Ok(())
    }
    pub(crate) fn has_changes(&self, id: u32) -> bool {
        self.overrides.get(&id).is_some_and(|v| v.keys().any(|k| !crate::tool_settings::is_working_setting(k)))
            || self.colors.get(&id).is_some_and(|v| !v.is_empty())
            || self.curves.get(&id).is_some_and(|v| !v.is_empty())
            || self.tips.contains_key(&id)
            || self.second_tips.contains_key(&id)
            || self.textures.contains_key(&id)
            || self.second_textures.contains_key(&id)
            || self.brush_types.contains_key(&id)
    }
    pub(crate) fn has_any_changes(&self) -> bool {
        self.overrides.values().any(|v| !v.is_empty())
            || self.eraser_values.values().any(|v| !v.is_empty())
            || self.colors.values().any(|v| !v.is_empty())
            || self.curves.values().any(|v| !v.is_empty())
            || !self.tips.is_empty()
            || !self.second_tips.is_empty()
            || !self.textures.is_empty()
            || !self.second_textures.is_empty()
            || !self.brush_types.is_empty()
    }
    pub(crate) fn clear_changes(&mut self, id: u32) -> bool {
        let mut removed = false;
        if let Some(values) = self.overrides.get_mut(&id) {
            let before = values.len();
            values.retain(|key, _| crate::tool_settings::is_working_setting(key));
            removed |= values.len() < before;
            if values.is_empty() {
                self.overrides.remove(&id);
            }
        }
        removed |= self.colors.remove(&id).is_some();
        removed |= self.curves.remove(&id).is_some();
        removed |= self.tips.remove(&id).is_some();
        removed |= self.second_tips.remove(&id).is_some();
        removed |= self.textures.remove(&id).is_some();
        removed |= self.second_textures.remove(&id).is_some();
        removed |= self.brush_types.remove(&id).is_some();
        if removed {
            self.bump_brush_generation(id);
            self.refresh_compiled_curves(id);
        }
        removed
    }
    pub(crate) fn clear_all_changes(&mut self) {
        self.overrides.clear();
        self.eraser_values.clear();
        self.colors.clear();
        self.curves.clear();
        self.tips.clear();
        self.second_tips.clear();
        self.textures.clear();
        self.second_textures.clear();
        self.brush_types.clear();
        self.refresh_all_compiled_curves();
    }
    fn prune_for_type(&mut self, id: u32, target: &BrushSnapshot) {
        if let Some(values) = self.overrides.get_mut(&id) {
            values.retain(|key, _| crate::tool_settings::supports(target, key) || crate::tool_settings::supports_stored(target, key));
            if values.is_empty() {
                self.overrides.remove(&id);
            }
        }
        if target.execution != layer_core::BrushExecution::Dry {
            self.eraser_values.remove(&id);
        } else if let Some(values) = self.eraser_values.get_mut(&id) {
            values.retain(|key, _| Self::is_eraser_working_setting(key) && crate::tool_settings::supports(target, key));
            if values.is_empty() {
                self.eraser_values.remove(&id);
            }
        }
        if !target.is_stamp() {
            self.tips.remove(&id);
            self.second_tips.remove(&id);
            self.second_textures.remove(&id);
        }
        if !crate::tool_settings::takes_texture(target) {
            self.textures.remove(&id);
        }
        if !crate::tool_settings::paints_color(target) {
            self.colors.remove(&id);
        }
    }
    fn settle_type(&mut self, id: u32, brush_type: crate::BrushType) -> Result<(), String> {
        self.brush_types.insert(id, brush_type);
        let fits = |tools: &Self| Ok::<_, String>(crate::BrushType::of(&tools.defaults(id)?) == Some(brush_type));
        if fits(self)? {
            self.brush_types.remove(&id);
            if !fits(self)? { self.brush_types.insert(id, brush_type); }
        }
        Ok(())
    }
    pub(crate) fn set_brush_type(&mut self, id: u32, brush_type: crate::BrushType) -> Result<(), String> {
        if crate::BrushType::of(&self.defaults(id)?).is_none() {
            return Err("This tool cannot change brush type".into());
        }
        let before = self.brush_types.get(&id).copied();
        self.settle_type(id, brush_type)?;
        let target = self.type_defaults(id)?;
        self.prune_for_type(id, &target);
        self.settle_type(id, brush_type)?;
        if self.brush_types.get(&id).copied() != before {
            self.bump_brush_generation(id);
            self.reconcile_remembered();
            self.refresh_compiled_curves(id);
        }
        Ok(())
    }
    pub(crate) fn reset_brush_type(&mut self, id: u32) -> Result<bool, String> {
        let removed = self.brush_types.contains_key(&id);
        if removed {
            let target = self.defaults(id)?;
            self.prune_for_type(id, &target);
            self.settle_type(id, crate::BrushType::of(&target).ok_or("This tool cannot change brush type")?)?;
            self.bump_brush_generation(id);
            self.reconcile_remembered();
            self.refresh_compiled_curves(id);
        }
        Ok(removed)
    }
    fn tips_for(&self, target: crate::TipTarget) -> &BTreeMap<u32, crate::SavedBrushTip> {
        match target {
            crate::TipTarget::Primary => &self.tips,
            crate::TipTarget::Second => &self.second_tips,
        }
    }
    fn tips_for_mut(&mut self, target: crate::TipTarget) -> &mut BTreeMap<u32, crate::SavedBrushTip> {
        match target {
            crate::TipTarget::Primary => &mut self.tips,
            crate::TipTarget::Second => &mut self.second_tips,
        }
    }
    fn textures_for(&self, target: crate::TipTarget) -> &BTreeMap<u32, crate::SavedBrushTexture> {
        match target {
            crate::TipTarget::Primary => &self.textures,
            crate::TipTarget::Second => &self.second_textures,
        }
    }
    fn textures_for_mut(&mut self, target: crate::TipTarget) -> &mut BTreeMap<u32, crate::SavedBrushTexture> {
        match target {
            crate::TipTarget::Primary => &mut self.textures,
            crate::TipTarget::Second => &mut self.second_textures,
        }
    }
    pub(crate) fn images(&self, id: u32) -> crate::SavedBrushImages<'_> {
        crate::SavedBrushImages {
            tip: self.tips.get(&id), second_tip: self.second_tips.get(&id),
            texture: self.textures.get(&id), second_texture: self.second_textures.get(&id),
        }
    }
    pub(crate) fn type_texture(&self, id: u32, target: crate::TipTarget) -> Result<crate::SavedBrushTexture, String> {
        let defaults = self.type_defaults(id)?;
        Ok(crate::SavedBrushTexture::from_grain(crate::tool_settings::part(&defaults, target).and_then(|part| part.grain.as_ref())))
    }
    pub(crate) fn texture_of(&self, id: u32, target: crate::TipTarget) -> Result<crate::SavedBrushTexture, String> {
        self.textures_for(target).get(&id).map_or_else(|| self.type_texture(id, target), |texture| Ok(texture.clone()))
    }
    pub(crate) fn type_tip(&self, id: u32, target: crate::TipTarget) -> Result<crate::SavedBrushTip, String> {
        let defaults = self.type_defaults(id)?;
        Ok(crate::SavedBrushTip::of_brush(&defaults, target))
    }
    pub(crate) fn tip_of(&self, id: u32, target: crate::TipTarget) -> Result<crate::SavedBrushTip, String> {
        let tip = match self.tips_for(target).get(&id) {
            Some(tip) => tip.clone(),
            None => self.type_tip(id, target)?,
        };
        if target == crate::TipTarget::Second && tip.assets().is_empty() {
            let brush = self.brush(id)?;
            if brush.second_brush.is_none()
                && let Some(second) = brush.second_color
            {
                return Ok(crate::SavedBrushTip::from_tip(&second.tip));
            }
        }
        Ok(tip)
    }
    pub(crate) fn set_tip(&mut self, id: u32, target: crate::TipTarget, tip: crate::SavedBrushTip) -> Result<(), String> {
        if !tip.is_valid() {
            return Err("Invalid brush tip image".into());
        }
        if target == crate::TipTarget::Second && tip.has_color() {
            return Err("Second brush tips cannot carry color".into());
        }
        if !self.type_defaults(id)?.is_stamp() {
            return Err("This brush does not support custom tip images".into());
        }
        let default_tip = self.type_tip(id, target)?;
        let tip = tip.match_default_slots(&default_tip);
        let tips = self.tips_for_mut(target);
        let before = tips.get(&id).cloned();
        if tip == default_tip {
            tips.remove(&id);
        } else {
            tips.insert(id, tip);
        }
        if self.tips_for(target).get(&id) != before.as_ref() { self.bump_brush_generation(id); }
        Ok(())
    }
    pub(crate) fn reset_tip(&mut self, id: u32, target: crate::TipTarget) -> bool {
        let had = self.tips_for_mut(target).remove(&id).is_some();
        if had { self.bump_brush_generation(id); }
        had
    }
    pub(crate) fn set_texture(&mut self, id: u32, target: crate::TipTarget, texture: crate::SavedBrushTexture) -> Result<(), String> {
        if !texture.is_valid() {
            return Err("Invalid brush texture image".into());
        }
        let defaults = self.type_defaults(id)?;
        if !crate::tool_settings::part(&defaults, target).is_some_and(crate::tool_settings::takes_texture) {
            return Err("This brush does not read texture images".into());
        }
        if texture.has_color() && (target == crate::TipTarget::Second || !defaults.is_stamp()) {
            return Err("This brush does not support colored texture images".into());
        }
        let default_texture = self.type_texture(id, target)?;
        let textures = self.textures_for_mut(target);
        let before = textures.get(&id).cloned();
        if texture == default_texture {
            textures.remove(&id);
        } else {
            textures.insert(id, texture);
        }
        if self.textures_for(target).get(&id) != before.as_ref() { self.bump_brush_generation(id); }
        Ok(())
    }
    pub(crate) fn choose_texture(&mut self, id: u32, target: crate::TipTarget, texture: crate::SavedBrushTexture, localizer: &Localizer) -> Result<Vec<(String, f32)>, String> {
        use crate::SavedBrushTexture as Texture;
        let own = self.type_texture(id, target)?;
        let texture = match (&texture, &own) {
            (Texture::Image { asset, color: None }, Texture::Image { asset: own_asset, .. })
                if asset == own_asset => own.clone(),
            _ => texture,
        };
        let current = self.texture_of(id, target)?;
        if texture == current { return Ok(Vec::new()); }
        let menus = crate::brush_pictures::OwnTexture::menus(target);
        let made_for_a_brush = |texture: &Texture| texture.asset().and_then(crate::brush_pictures::own_texture);
        let brings = |texture: &Texture| made_for_a_brush(texture).filter(|_| *texture != own).map(|own| own.menu_values);
        let before = self.brush(id)?;
        let kept = brings(&current).is_some_and(|brought| brought == menus.map(|menu| menu.value(&before)));
        let returns = texture == own && current != Texture::Off && made_for_a_brush(&own).is_some();
        let off = texture == Texture::Off;
        if !off { self.set_texture(id, target, texture.clone())?; }
        let mut edits = Vec::new();
        if kept || returns || brings(&texture).is_some() {
            let defaults = self.setting_defaults_in(id, layer_core::color::RgbSpace::Srgb)?;
            let wanted = brings(&texture).unwrap_or_else(|| menus.map(|menu| menu.value(&defaults)));
            for (menu, value) in menus.into_iter().zip(wanted) {
                if menu.applies(&defaults) && menu.options_for(&defaults).iter().any(|(option, _)| *option == value) {
                    self.set_override(id, menu.id, f32::from(value), localizer)?;
                    edits.push((menu.id.to_owned(), f32::from(value)));
                }
            }
        }
        if off { self.set_texture(id, target, texture)?; edits.clear(); }
        Ok(edits)
    }
    pub(crate) fn reset_texture(&mut self, id: u32, target: crate::TipTarget) -> bool {
        let had = self.textures_for_mut(target).remove(&id).is_some();
        if had { self.bump_brush_generation(id); }
        had
    }
    fn saved_curve(&self, id: u32, key: crate::BrushCurveKey) -> Option<&[[f32; 2]]> {
        self.saved_curves(id).and_then(|saved| crate::brush_settings::curve_points_in(saved, key))
    }
    fn live_curve(&self, id: u32, key: crate::BrushCurveKey) -> Option<&crate::CurveChoice> {
        self.curves.get(&id).and_then(|curves| curves.get(&key))
    }
    fn with_curve_sources<T>(&self, id: u32, read: impl FnOnce(&crate::brush_settings::CurveSources) -> T) -> Result<T, String> {
        let empty = crate::CurveOverrides::new();
        let defaults = self.type_defaults(id)?;
        Ok(read(&crate::brush_settings::CurveSources {
            base: self.base_id(id),
            live: self.curves.get(&id).unwrap_or(&empty),
            saved: self.saved_curves(id).unwrap_or(&empty),
            defaults: &defaults,
        }))
    }
    pub(crate) fn default_curve_points(&self, id: u32, key: crate::BrushCurveKey) -> Result<Vec<[f32; 2]>, String> {
        self.with_curve_sources(id, |sources| sources.default_points(key))
    }
    pub(crate) fn curve_points(&self, id: u32, key: crate::BrushCurveKey) -> Result<Vec<[f32; 2]>, String> {
        self.with_curve_sources(id, |sources| sources.points(key))
    }
    pub(crate) fn follows_shared_curve(&self, id: u32, key: crate::BrushCurveKey) -> bool {
        crate::brush_settings::follows_shared_curve(self.curves.get(&id), self.saved_curves(id), key)
    }
    pub(crate) fn own_curve_keys(&self, id: u32, rules: &[layer_core::BrushMapping]) -> std::collections::BTreeSet<crate::BrushCurveKey> {
        (0..rules.len()).filter_map(|index| crate::BrushCurveKey::of_rule(crate::TipTarget::Primary, rules, index)).filter(|&key| !self.follows_shared_curve(id, key)).collect()
    }
    pub(crate) fn refresh_compiled_curves(&mut self, id: u32) {
        let compiled = self.curves.get(&id).filter(|_| self.uses_natural_curves(id)).map(|live| {
            let look = self.look(id);
            let known = self.compiled_curves.0.get(&id).or_else(|| look?.brush.natural_curves.as_ref());
            layer_core::CompiledCurveSet::compile_updating(known, effective_curve_entries(Some(live), look.map(|look| &look.curves)))
        });
        match compiled {
            Some(compiled) => { self.compiled_curves.0.insert(id, compiled); }
            None => { self.compiled_curves.0.remove(&id); }
        }
    }
    pub(crate) fn refresh_all_compiled_curves(&mut self) {
        self.compiled_curves.0.clear();
        for id in self.curves.keys().copied().collect::<Vec<_>>() { self.refresh_compiled_curves(id); }
    }
    pub(crate) fn apply_resolved_curves(&self, id: u32, brush: &mut BrushSnapshot) {
        resolve_curves(self.base_id(id), brush, self.curves.get(&id), self.saved_curves(id), self.compiled_curves.0.get(&id));
    }
    fn part_from_first_curve(&mut self, id: u32, first: crate::BrushCurveKey) {
        let crate::BrushCurveKey::Setting(setting) = first else { return };
        let places: Vec<_> = self.type_defaults(id).into_iter()
            .flat_map(|brush| crate::tool_settings::later_places(&brush, setting).collect::<Vec<_>>())
            .map(crate::BrushCurveKey::Setting).filter(|&key| self.live_curve(id, key).is_none()).collect();
        for key in places {
            let choice = self.live_curve(id, first).cloned()
                .or_else(|| self.saved_curve(id, key).map(|points| crate::CurveChoice::Points(points.to_vec())))
                .unwrap_or(crate::CurveChoice::Shared);
            self.curves.entry(id).or_default().insert(key, choice);
        }
    }
    fn update_curve_choice(&mut self, id: u32, key: crate::BrushCurveKey, next: Option<crate::CurveChoice>) -> bool {
        if next.is_some() { self.part_from_first_curve(id, key); }
        let changed = match next {
            Some(choice) if self.live_curve(id, key) != Some(&choice) => {
                self.curves.entry(id).or_default().insert(key, choice);
                true
            }
            None => {
                let (had, empty) = self.curves.get_mut(&id)
                    .map_or((false, false), |c| (c.remove(&key).is_some(), c.is_empty()));
                if empty { self.curves.remove(&id); }
                had
            }
            _ => false,
        };
        if changed {
            self.bump_brush_generation(id);
            self.refresh_compiled_curves(id);
        }
        changed
    }
    pub(crate) fn set_curve(&mut self, id: u32, key: crate::BrushCurveKey, points: Vec<[f32; 2]>) -> Result<(), String> {
        let choice = crate::CurveChoice::Points(points);
        if !crate::brush_settings::valid_curve_choice(key, &choice, true, self.uses_natural_curves(id)) {
            return Err("Invalid brush curve points".into());
        }
        let default = if key.is_setting() || key.is_channel() {
            self.saved_curve(id, key).map(<[_]>::to_vec)
        } else { Some(self.default_curve_points(id, key)?) };
        let same = default.is_some_and(|d| {
            choice.points().is_some_and(|p| crate::brush_settings::same_curve_points(p, &d))
        });
        self.update_curve_choice(id, key, (!same).then_some(choice));
        Ok(())
    }
    fn uses_natural_curves(&self, id: u32) -> bool {
        let saved = || !self.brush_types.contains_key(&id)
            && self.look(id).is_some_and(|look| look.brush.curve_evaluator == layer_core::CurveEvaluator::NaturalTable);
        self.overrides.get(&id).and_then(|values| values.get("curve_evaluator")).map_or_else(saved, |&value| value == 1.0)
    }
    pub(crate) fn use_shared_curve(&mut self, id: u32, key: crate::BrushCurveKey) -> Result<bool, String> {
        if !(key.is_setting() || (self.uses_natural_curves(id) && key.is_channel())) {
            return Err("Only a setting can follow the shared curve".into());
        }
        Ok(self.update_curve_choice(id, key, self.saved_curve(id, key).map(|_| crate::CurveChoice::Shared)))
    }
    pub(crate) fn reset_curve(&mut self, id: u32, key: crate::BrushCurveKey) -> bool {
        let reset = self.update_curve_choice(id, key, None);
        self.join_first_curve(id, key);
        reset
    }
    fn join_first_curve(&mut self, id: u32, first: crate::BrushCurveKey) {
        let saved = self.saved_curves(id).cloned().unwrap_or_default();
        if let Some(live) = self.curves.get_mut(&id) {
            let kept = live.clone();
            live.retain(|&key, _| key == first || key.first() != first || crate::brush_settings::curve_edited(&kept, &saved, key));
            if live.is_empty() { self.curves.remove(&id); }
        }
    }
    pub(crate) fn set_color(&mut self, id: u32, setting: &str, color: layer_core::color::RgbColor) -> Result<(), String> {
        if setting != "secondary_color" {
            return Err("Unknown brush color setting".into());
        }
        let current = self.brush(id)?;
        if !crate::tool_settings::paints_color_for(self.base_id(id), &current) {
            return Err("This setting is not used by the selected tool".into());
        }
        let defaults = self.type_defaults(id)?;
        color.validate_working_spaces()?;
        let default_linear = defaults.color_dynamics.secondary_color_rgba_linear;
        let next_linear = color.linear_in(layer_core::color::RgbSpace::Srgb)?;
        let same = default_linear.into_iter().zip(next_linear).all(|(a, b)| (a - b).abs() < 1e-6);
        if same {
            self.reset_color(id, setting)?;
        } else {
            let changed = self.colors.get(&id).and_then(|m| m.get(setting)) != Some(&color);
            self.colors.entry(id).or_default().insert(setting.into(), color);
            if changed { self.bump_brush_generation(id); }
        }
        Ok(())
    }
    pub(crate) fn reset_color(&mut self, id: u32, setting: &str) -> Result<bool, String> {
        if setting != "secondary_color" {
            return Err("Unknown brush color setting".into());
        }
        let had = if let Some(colors) = self.colors.get_mut(&id) {
            let had = colors.remove(setting).is_some();
            if colors.is_empty() {
                self.colors.remove(&id);
            }
            had
        } else {
            false
        };
        if had { self.bump_brush_generation(id); }
        Ok(had)
    }
    pub fn validate(&self) -> Result<(), crate::WorkspaceValidationError> {
        for &id in self.brushes.keys() {
            if id < OWN_BRUSH_FIRST { return Err("Invalid own brush".into()); }
            self.base(id)?;
        }
        for (&id, &base) in &self.deleted {
            if id < OWN_BRUSH_FIRST || self.brushes.contains_key(&id) || preset(base).is_err() {
                return Err("Invalid deleted brush tombstone".into());
            }
        }
        for &id in self.deleted_brush_uids.keys() {
            if !self.deleted.contains_key(&id) || self.brushes.contains_key(&id) {
                return Err("Invalid deleted brush tombstone".into());
            }
        }
        for &id in self.deleted_set_uids.keys() {
            if !(crate::brush_library::OWN_SET_FIRST..u32::MAX).contains(&id) || self.sets.contains_key(&id) {
                return Err("Invalid deleted brush set tombstone".into());
            }
        }
        let resolved = crate::brush_library::ResolvedLibrary::of(self);
        for (&id, set) in &self.sets {
            if !(crate::brush_library::OWN_SET_FIRST..u32::MAX).contains(&id) || set.id != id {
                return Err("Invalid own brush set".into());
            }
            if set.name.trim().is_empty() || set.name.chars().count() > crate::brush_library::SET_NAME_LIMIT {
                return Err("Invalid own brush set name".into());
            }
        }
        for (id, expected) in [(self.drawing, crate::BrushSetFamily::Drawing), (self.sculpt, crate::BrushSetFamily::Sculpt)] {
            if let Some(id) = id {
                self.base(id)?;
                if resolved.brush_family(self, id) != Some(expected) { return Err("Invalid remembered tool class".into()); }
            }
        }
        if let Some(id) = self.eraser && !self.can_erase(id) {
            return Err("Invalid remembered eraser".into());
        }
        for (&id, values) in &self.eraser_values {
            if !self.can_erase(id) || self.is_native_eraser(id) {
                return Err("Invalid eraser working values".into());
            }
            let defaults = self.type_defaults(id)?;
            for (setting, &value) in values {
                if !Self::is_eraser_working_setting(setting) {
                    return Err("Invalid eraser working setting".into());
                }
                crate::tool_settings::edit_value(&defaults, setting, value)
                    .map_err(crate::WorkspaceValidationError::diagnostic)?;
            }
        }
        for &id in &self.eraser_recent {
            if !self.can_erase(id) {
                return Err("Invalid recent eraser".into());
            }
        }
        for (&saved_tool, &id) in &self.tools {
            self.base(id)?;
            if !self.valid_tool_brush_in(&resolved, saved_tool, id) {
                return Err("Invalid remembered tool".into());
            }
        }
        for (&saved_group, &id) in &self.groups {
            let set = self.effective_set(&resolved, id).ok_or("Invalid remembered tool group")?;
            if set != crate::brush_library::SetKey::Builtin(saved_group) && group(self.base(id)? as u32) != saved_group {
                return Err("Invalid remembered tool group".into());
            }
        }
        for &id in self.overrides.keys().chain(self.colors.keys()).chain(self.curves.keys()).chain(self.tips.keys()).chain(self.second_tips.keys()).chain(self.textures.keys()).chain(self.second_textures.keys()).chain(self.brush_types.keys()) {
            self.brush(id)?;
        }
        for &id in self.brush_types.keys() {
            if crate::BrushType::of(&defaults(self.base(id)?)).is_none() {
                return Err("This tool cannot change brush type".into());
            }
        }
        for colors in self.colors.values() {
            for (key, color) in colors {
                if key != "secondary_color" {
                    return Err("Unknown brush color setting".into());
                }
                color.validate_working_spaces()?;
            }
        }
        let valid = |id, curves: &crate::CurveOverrides| {
            let natural = self.uses_natural_curves(id);
            curves.iter().all(|(&key, choice)| crate::brush_settings::valid_curve_choice(key, choice, true, natural))
        };
        if !self.curves.iter().all(|(&id, curves)| valid(id, curves)) {
            return Err("Invalid brush curve points".into());
        }
        for tip in self.tips.values().chain(self.second_tips.values()) {
            if !tip.is_valid() {
                return Err("Invalid brush tip image".into());
            }
        }
        for texture in self.textures.values().chain(self.second_textures.values()) {
            if !texture.is_valid() {
                return Err("Invalid brush texture image".into());
            }
        }
        Ok(())
    }
    fn apply_saved_texture(brush: &mut BrushSnapshot, target: crate::TipTarget, texture: Option<&crate::SavedBrushTexture>) {
        if let Some(saved) = texture.filter(|saved| saved.is_valid())
            && let Some(part) = crate::tool_settings::part_mut(brush, target).filter(|part| crate::tool_settings::takes_texture(part))
        {
            saved.apply(part);
            if target == crate::TipTarget::Second && let Some(grain) = &mut part.grain { grain.color = None; }
        }
    }
    pub(crate) fn retain_settings(
        preset: DefaultBrushPreset,
        mut current: BrushSnapshot,
        rebased: bool,
        texture: Option<&crate::SavedBrushTexture>,
        second_texture: Option<&crate::SavedBrushTexture>,
        values: &mut BTreeMap<String, f32>,
    ) {
        Self::apply_saved_texture(&mut current, crate::TipTarget::Primary, texture);
        Self::apply_saved_texture(&mut current, crate::TipTarget::Second, second_texture);
        crate::tool_settings::read_old_stamp_edges(preset, &current, values);
        let asleep = |target: &crate::TipTarget| crate::tool_settings::part(&current, *target)
            .is_some_and(|part| part.grain.is_none() && crate::tool_settings::takes_texture(part));
        let sleeping: Vec<_> = [crate::TipTarget::Primary, crate::TipTarget::Second].into_iter().filter(asleep).collect();
        let mut dormant_grain = (!sleeping.is_empty()).then(|| {
            let mut woken = current.clone();
            for target in sleeping { Self::apply_saved_texture(&mut woken, target, Some(&crate::SavedBrushTexture::DocumentPaper)); }
            woken
        });
        let mut unreadable = Vec::new();
        for (setting, &value) in ordered_settings(values) {
            if !crate::tool_settings::readable_second_tip_value(setting, f64::from(value)) {
                unreadable.push(setting.clone());
                continue;
            }
            if crate::tool_settings::supports_stored(&current, setting) {
                match crate::tool_settings::apply_stored(&current, setting, value) {
                    Ok(next) => {
                        current = next;
                        if let Some(woken) = dormant_grain.as_mut()
                            && let Ok(next_woken) = crate::tool_settings::apply_stored(woken, setting, value)
                        {
                            *woken = next_woken;
                        }
                    }
                    Err(_) => unreadable.push(setting.clone()),
                }
                continue;
            }
            if crate::tool_settings::supports(&current, setting) {
                match crate::tool_settings::edit_value(&current, setting, value) {
                    Ok(next) => {
                        current = next;
                        if let Some(woken) = dormant_grain.as_mut()
                            && let Ok(next_woken) = crate::tool_settings::edit_value(woken, setting, value)
                        {
                            *woken = next_woken;
                        }
                    }
                    Err(_) => unreadable.push(setting.clone()),
                }
                continue;
            }
            if let Some(woken) = dormant_grain.as_mut()
                && crate::tool_settings::supports(woken, setting)
            {
                match crate::tool_settings::edit_value(woken, setting, value) {
                    Ok(next) => *woken = next,
                    Err(_) => unreadable.push(setting.clone()),
                }
                continue;
            }
            if !rebased
                && crate::tool_settings::reads(&current, setting)
                && let Ok(next) = crate::tool_settings::edit_value(&current, setting, value)
            {
                current = next;
            }
        }
        for key in unreadable { values.remove(&key); }
    }
    pub(crate) fn drop_unreadable(&mut self) {
        self.brushes.retain(|&id, own| id >= OWN_BRUSH_FIRST && preset(own.known_base()).is_ok());
        let live_brushes = &self.brushes;
        self.deleted.retain(|&id, &mut base| id >= OWN_BRUSH_FIRST && !live_brushes.contains_key(&id) && preset(base).is_ok());
        let deleted = &self.deleted;
        self.deletion_epochs.retain(|id, _| deleted.contains_key(id));
        self.deleted_brush_uids.retain(|id, _| deleted.contains_key(id));
        if let Some(&max_del) = self.deletion_epochs.values().max() {
            self.next_deletion = self.next_deletion.max(max_del);
        }
        if let Some(&max_tomb) = self.deleted.keys().next_back() {
            self.bump_next_brush(max_tomb);
        }
        let known_in = |id: &u32, brushes: &BTreeMap<u32, OwnBrush>| preset(*id).is_ok() || brushes.contains_key(id);
        self.brush_types.retain(|id, _| known_in(id, &self.brushes) && preset(self.brushes.get(id).map_or(*id, OwnBrush::known_base)).ok().is_some_and(|base| crate::BrushType::of(&defaults(base)).is_some()));
        let live_brushes_for_tex = &self.brushes;
        for textures in [&mut self.textures, &mut self.second_textures] {
            textures.retain(|id, texture| known_in(id, live_brushes_for_tex) && texture.is_valid());
        }
        let mut overrides = std::mem::take(&mut self.overrides);
        overrides.retain(|&id, values| {
            let (Ok(preset), Ok(current)) = (self.base(id), self.type_defaults(id)) else { return false };
            Self::retain_settings(preset, current, self.brush_types.contains_key(&id), self.textures.get(&id), self.second_textures.get(&id), values);
            !values.is_empty()
        });
        self.overrides = overrides;
        let mut eraser_values = std::mem::take(&mut self.eraser_values);
        eraser_values.retain(|&id, values| {
            if !self.can_erase(id) || self.is_native_eraser(id) {
                return false;
            }
            let Ok(defaults) = self.type_defaults(id) else { return false };
            values.retain(|setting, &mut value| {
                Self::is_eraser_working_setting(setting)
                    && crate::tool_settings::supports(&defaults, setting)
                    && crate::tool_settings::edit_value(&defaults, setting, value).is_ok()
            });
            !values.is_empty()
        });
        self.eraser_values = eraser_values;
        let brushes = &self.brushes;
        let known = |id: &u32| preset(*id).is_ok() || brushes.contains_key(id);
        for colors in self.colors.values_mut() {
            colors.retain(|key, color| key == "secondary_color" && color.validate_working_spaces().is_ok());
        }
        self.colors.retain(|id, colors| known(id) && !colors.is_empty());
        let natural_ids: BTreeMap<u32, bool> = self.curves.keys().map(|&id| (id, self.uses_natural_curves(id))).collect();
        for (&id, curves) in &mut self.curves {
            let natural = natural_ids.get(&id).copied().unwrap_or(false);
            curves.retain(|&key, choice| crate::brush_settings::valid_curve_choice(key, choice, true, natural));
        }
        self.curves.retain(|id, curves| known(id) && !curves.is_empty());
        self.tips.retain(|id, tip| known(id) && tip.is_valid());
        self.second_tips.retain(|id, tip| known(id) && tip.is_valid());
        for tip in self.second_tips.values_mut() {
            *tip = tip.clone().without_colors();
        }
        self.sets.retain(|&id, set| {
            (crate::brush_library::OWN_SET_FIRST..u32::MAX).contains(&id)
                && set.id == id
                && !set.name.trim().is_empty()
                && set.name.chars().count() <= crate::brush_library::SET_NAME_LIMIT
        });
        for set in self.sets.values_mut() {
            set.tool = crate::brush_library::library_tool(set.tool);
            set.show_under = set.show_under.filter(|tool| crate::BrushSetFamily::Drawing.tools().contains(tool));
        }
        let live_sets = &self.sets;
        self.deleted_set_uids.retain(|&id, _| {
            (crate::brush_library::OWN_SET_FIRST..u32::MAX).contains(&id) && !live_sets.contains_key(&id)
        });
        let max_tomb_set = self.deleted_set_uids.keys().next_back().copied();
        let known_set = |key: &crate::brush_library::SetKey, sets: &BTreeMap<u32, crate::brush_library::OwnSet>| match *key {
            crate::brush_library::SetKey::Builtin(_) => true,
            crate::brush_library::SetKey::Own(id) => sets.contains_key(&id),
        };
        let sets_ref = &self.sets;
        let brushes_ref = &self.brushes;
        let known_brush = |id: &u32| preset(*id).is_ok() || brushes_ref.contains_key(id);
        let mut seen_order = std::collections::BTreeSet::new();
        self.set_order.retain(|key| known_set(key, sets_ref) && seen_order.insert(*key));
        self.members.retain(|key, list| {
            if !known_set(key, sets_ref) { return false; }
            list.retain(known_brush);
            true
        });
        self.pins.retain(known_brush);
        self.recent.retain(known_brush);
        self.remembered_sets.retain(|key, id| known_set(key, sets_ref) && known_brush(id));
        self.panel.retain(|id, _| known(id));
        self.tools.retain(|_, id| known(id));
        self.groups.retain(|_, id| known(id));
        self.drawing = self.drawing.filter(known);
        self.sculpt = self.sculpt.filter(known);
        if let Some(max_tomb_set) = max_tomb_set {
            self.bump_next_set(max_tomb_set);
        }
        let resolved = crate::brush_library::ResolvedLibrary::of(self);
        let mut tools_map = std::mem::take(&mut self.tools);
        tools_map.retain(|&saved_tool, &mut id| self.valid_tool_brush_in(&resolved, saved_tool, id));
        self.tools = tools_map;
        let mut groups_map = std::mem::take(&mut self.groups);
        groups_map.retain(|&saved_group, &mut id| {
            self.effective_set(&resolved, id) == Some(crate::brush_library::SetKey::Builtin(saved_group))
                || self.base(id).ok().is_some_and(|b| group(b as u32) == saved_group)
        });
        self.groups = groups_map;
        self.drawing = self.drawing.filter(|&id| resolved.brush_family(self, id) == Some(crate::BrushSetFamily::Drawing));
        self.sculpt = self.sculpt.filter(|&id| resolved.brush_family(self, id) == Some(crate::BrushSetFamily::Sculpt));
        for id in self.brushes.keys().copied().collect::<Vec<_>>() { self.wake(id); }
        for target in [crate::TipTarget::Primary, crate::TipTarget::Second] {
            for id in self.tips_for(target).keys().copied().collect::<Vec<_>>() {
                if let Ok(default_tip) = self.type_tip(id, target)
                    && let Some(tip) = self.tips_for_mut(target).remove(&id)
                {
                    let resolved = tip.match_default_slots(&default_tip);
                    if target == crate::TipTarget::Second || resolved != default_tip {
                        self.tips_for_mut(target).insert(id, resolved);
                    }
                }
            }
        }
        self.refresh_all_compiled_curves();
        self.prune_eraser_state(false);
    }
    pub(crate) fn effective_set(&self, resolved: &crate::brush_library::ResolvedLibrary, id: u32) -> Option<crate::brush_library::SetKey> {
        resolved.set_of(id).or_else(|| {
            (id < OWN_BRUSH_FIRST && preset(id).is_ok()).then(|| crate::brush_library::SetKey::Builtin(group(id)))
        })
    }
    pub fn exists(&self, id: u32) -> bool {
        preset(id).is_ok() || self.brushes.contains_key(&id)
    }
    pub fn accepts_slot_choice(&self, slot: crate::ToolSlotId, variant: crate::ToolVariant) -> bool {
        let resolved = crate::brush_library::ResolvedLibrary::of(self);
        slot.member_in_library(variant, self, &resolved).is_some()
    }
    pub(crate) fn valid_tool_brush_in(&self, resolved: &crate::brush_library::ResolvedLibrary, saved_tool: Tool, id: u32) -> bool {
        self.exists(id) && resolved.brush_memory_tool(self, id) == Some(saved_tool)
    }
    pub fn accepts_remembered_path(&self, resolved: &crate::brush_library::ResolvedLibrary, path: &str, value: &serde_json::Value) -> bool {
        let parse_id = |v: &serde_json::Value| v.as_u64().and_then(|n| u32::try_from(n).ok());
        if path == "/tools/recent" {
            return value.as_array().is_some_and(|arr| arr.iter().all(|v| parse_id(v).is_some_and(|id| self.exists(id))));
        }
        if path == "/tools/eraser_recent" {
            return value.as_array().is_some_and(|arr| arr.iter().all(|v| parse_id(v).is_some_and(|id| self.can_erase(id))));
        }
        let Some(id) = parse_id(value).filter(|&id| self.exists(id)) else { return false };
        match path {
            "/tools/drawing" => resolved.brush_family(self, id) == Some(crate::BrushSetFamily::Drawing),
            "/tools/sculpt" => resolved.brush_family(self, id) == Some(crate::BrushSetFamily::Sculpt),
            "/tools/eraser" => self.can_erase(id),
            p if let Some(k) = p.strip_prefix("/tools/tools/") => serde_json::from_value::<Tool>(k.into()).is_ok_and(|t| self.valid_tool_brush_in(resolved, t, id)),
            p if let Some(k) = p.strip_prefix("/tools/groups/") => serde_json::from_value::<ToolGroup>(k.into()).is_ok_and(|g| self.effective_set(resolved, id) == Some(crate::brush_library::SetKey::Builtin(g))),
            p if let Some(k) = p.strip_prefix("/tools/remembered_sets/") => k.replace("~1", "/").replace("~0", "~").parse().is_ok_and(|s| self.effective_set(resolved, id) == Some(s)),
            _ => true,
        }
    }
    pub(crate) fn operation_tool(&self, id: u32) -> Result<Tool, String> {
        Ok(tool(self.base(id)? as u32))
    }
    pub(crate) fn base_id(&self, id: u32) -> u32 {
        self.brushes.get(&id).map_or(id, OwnBrush::known_base)
    }
    pub(crate) fn base(&self, id: u32) -> Result<DefaultBrushPreset, String> {
        preset(self.base_id(id))
    }
    pub(crate) fn tool_of(&self, id: u32) -> Option<Tool> {
        self.operation_tool(id).ok()
    }
    pub(crate) fn set_of(&self, id: u32) -> Option<crate::brush_library::SetKey> {
        crate::brush_library::ResolvedLibrary::of(self).set_of(id)
    }
    pub(crate) fn label(&self, id: u32, localizer: &Localizer) -> Option<Arc<str>> {
        self.brushes.get(&id).map_or_else(|| brush_label_localized(id, localizer), |own| Some(own.name.as_str().into()))
    }
    pub(crate) fn free_name_in_set(&self, stem: &str, set: crate::brush_library::SetKey, localizer: &Localizer) -> String {
        let resolved = crate::brush_library::ResolvedLibrary::of(self);
        let check = resolved.brush_name_check(self, None, set, localizer);
        let short = stem.chars().take(BRUSH_NAME_LIMIT - 8).collect::<String>();
        crate::customization::unused_name(stem, |number| crate::color::numbered_name(localizer, &short, number),
            |name| check.error(name).is_none())
    }
    pub(crate) fn bump_next_brush(&mut self, id: u32) {
        if let Some(after) = id.checked_add(1) {
            self.next_brush = Some(self.next_brush.unwrap_or(OWN_BRUSH_FIRST).max(after));
        }
    }
    pub(crate) fn bump_next_set(&mut self, id: u32) {
        if let Some(after) = id.checked_add(1) {
            self.next_set = Some(self.next_set.unwrap_or(crate::brush_library::OWN_SET_FIRST).max(after));
        }
    }
    pub(crate) fn alloc_brush_id(&mut self) -> Result<u32, String> {
        let max_existing = self.brushes.keys().next_back().into_iter().chain(self.deleted.keys().next_back()).max().copied();
        let after_last = max_existing.map_or(Some(OWN_BRUSH_FIRST), |last| last.checked_add(1));
        let next = after_last.zip(self.next_brush).map_or(after_last, |(after, next)| Some(after.max(next)))
            .filter(|&id| id < u32::MAX)
            .ok_or("There is no room for another brush")?;
        self.next_brush = next.checked_add(1);
        Ok(next)
    }
    pub(crate) fn alloc_set_id(&mut self) -> Result<u32, String> {
        let max_existing = self.sets.keys().next_back().into_iter().chain(self.deleted_set_uids.keys().next_back()).max().copied();
        let after_last = max_existing.map_or(Some(crate::brush_library::OWN_SET_FIRST), |last| last.checked_add(1));
        let next = after_last.zip(self.next_set).map_or(after_last, |(after, next)| Some(after.max(next)))
            .filter(|&id| id < u32::MAX)
            .ok_or("There is no room for another brush set")?;
        self.next_set = next.checked_add(1);
        Ok(next)
    }
    pub(crate) fn duplicate_into_set(&mut self, id: u32, destination: crate::brush_library::SetKey, insert_after: Option<u32>, localizer: &Localizer) -> Result<u32, String> {
        let base = self.base(id)? as u32;
        let mut recipe = self.recipe_with(id, |_| true)?;
        recipe.id = layer_core::authored::PortableId::random().to_string();
        let meta = self.brushes.get(&id).and_then(|own| own.meta.clone());
        let mut args = fluent_bundle::FluentArgs::new();
        args.set("name", self.label(id, localizer).unwrap_or_default().chars().take(BRUSH_NAME_LIMIT - 5).collect::<String>());
        let stem = localizer.format(MessageId::WORKSPACE_COPY_NAME, &args).chars().take(BRUSH_NAME_LIMIT).collect::<String>();
        let name = self.free_name_in_set(&stem, destination, localizer);
        recipe.name.clone_from(&name);
        let recipe = crate::brush_recipes::saved(&recipe, localizer)?;
        let copy = self.alloc_brush_id()?;
        self.brushes.insert(copy, OwnBrush { original: Some(id), meta, ..OwnBrush::from_recipe(base, name, recipe) });
        if let Some(panel) = self.panel.get(&id).cloned() { self.panel.insert(copy, panel); }
        let resolved = crate::brush_library::ResolvedLibrary::of(self);
        if self.members.contains_key(&destination) || resolved.set_of(copy) != Some(destination) {
            let mut order = resolved.brushes_of(destination).to_vec();
            order.retain(|&entry| entry != copy);
            let at = insert_after
                .and_then(|anchor| order.iter().position(|&entry| entry == anchor).map(|idx| idx + 1))
                .unwrap_or(order.len());
            order.insert(at, copy);
            self.members.insert(destination, order);
        }
        self.bump_set_generation(destination);
        self.refresh_compiled_curves(copy);
        Ok(copy)
    }
    pub fn duplicate(&mut self, id: u32, localizer: &Localizer) -> Result<u32, String> {
        let base = self.base(id)? as u32;
        let destination = self.set_of(id).unwrap_or_else(|| crate::brush_library::SetKey::Builtin(group(base)));
        self.duplicate_into_set(id, destination, Some(id), localizer)
    }
    pub(crate) fn name_check(&self, id: u32, localizer: &Localizer) -> Option<crate::BrushNameCheck> {
        self.brushes.get(&id)?;
        let resolved = crate::brush_library::ResolvedLibrary::of(self);
        let set = resolved.set_of(id)?;
        Some(resolved.brush_name_check(self, Some(id), set, localizer))
    }
    pub(crate) fn check_name(&self, id: u32, name: &str, localizer: &Localizer) -> Result<(), String> {
        let check = self.name_check(id, localizer).ok_or("Only your own brushes can be renamed")?;
        check.error(name.trim()).map(str::to_owned).map_or(Ok(()), Err)
    }
    pub(crate) fn rename(&mut self, id: u32, name: &str, localizer: &Localizer) -> Result<(), String> {
        self.check_name(id, name, localizer)?;
        self.brushes[&id].recipe_named(id, name.trim(), localizer)?;
        self.brushes.entry(id).and_modify(|own| {
            own.name = name.trim().into();
            own.generation = own.generation.wrapping_add(1);
        });
        Ok(())
    }
    pub(crate) fn update_default(&mut self, id: u32, localizer: &Localizer) -> Result<(), String> {
        if !self.has_changes(id) {
            return Err("This brush has no changes".into());
        }
        if !self.brushes.contains_key(&id) {
            return Err("Only your own brushes can update their default".into());
        }
        let mut recipe = self.recipe_with(id, |key| !crate::tool_settings::is_working_setting(key))?;
        if let Some(own) = self.brushes.get_mut(&id) {
            recipe.name.clone_from(&own.name);
            own.put(crate::brush_recipes::saved(&recipe, localizer)?);
        }
        self.clear_changes(id);
        Ok(())
    }
    pub(crate) fn values(&self, id: u32) -> crate::brush_settings::BrushValues {
        crate::brush_settings::BrushValues {
            recipe: self.look(id).map(|look| look.saved.clone()),
            generation: self.brushes.get(&id).map(|own| own.generation),
            overrides: crate::brush_settings::BrushFields {
                settings: self.overrides.get(&id).cloned().unwrap_or_default(),
                colors: self.colors.get(&id).cloned().unwrap_or_default(),
                curves: self.curves.get(&id).cloned().unwrap_or_default(),
                tip: self.tips.get(&id).cloned(),
                second_tip: self.second_tips.get(&id).cloned(),
                texture: self.textures.get(&id).cloned(),
                second_texture: self.second_textures.get(&id).cloned(),
                brush_type: self.brush_types.get(&id).copied(),
            },
            eraser_values: self.eraser_values.get(&id).cloned().unwrap_or_default(),
        }
    }
    pub(crate) fn record_tombstone(&mut self, id: u32, base: u32, uid: Option<layer_core::authored::PortableId>) -> u64 {
        if id >= OWN_BRUSH_FIRST && preset(base).is_ok() {
            self.bump_next_brush(id);
            self.deleted.insert(id, base);
            if let Some(uid) = uid {
                self.deleted_brush_uids.insert(id, uid);
            }
            self.next_deletion = self.next_deletion.wrapping_add(1).max(1);
            self.deletion_epochs.insert(id, self.next_deletion);
            self.next_deletion
        } else {
            0
        }
    }
    pub(crate) fn record_set_tombstone(&mut self, id: u32, uid: Option<layer_core::authored::PortableId>) {
        if (crate::brush_library::OWN_SET_FIRST..u32::MAX).contains(&id) {
            self.bump_next_set(id);
            if let Some(uid) = uid {
                self.deleted_set_uids.insert(id, uid);
            }
        }
    }
    pub fn delete(&mut self, id: u32) -> Option<u32> {
        let base = self.brushes.get(&id)?.known_base();
        self.delete_into(id, base).then_some(base)
    }
    pub(crate) fn clear_brush_overrides(&mut self, id: u32) {
        self.overrides.remove(&id);
        self.eraser_values.remove(&id);
        self.colors.remove(&id);
        self.curves.remove(&id);
        self.tips.remove(&id);
        self.second_tips.remove(&id);
        self.textures.remove(&id);
        self.second_textures.remove(&id);
        self.brush_types.remove(&id);
        self.refresh_compiled_curves(id);
    }
    pub(crate) fn delete_into(&mut self, id: u32, into: u32) -> bool {
        let source_set = self.set_of(id);
        let Some(own) = self.brushes.remove(&id) else { return false };
        self.record_tombstone(id, own.known_base(), Some(own.portable_id(id)));
        self.clear_brush_overrides(id);
        self.panel.remove(&id);
        self.pins.retain(|&entry| entry != id);
        self.recent.retain(|&entry| entry != id);
        self.eraser_recent.retain(|&entry| entry != id);
        for members in self.members.values_mut() { members.retain(|&entry| entry != id); }
        if let Some(set) = source_set { self.bump_set_generation(set); }
        for remembered in self.tools.values_mut().chain(self.groups.values_mut()).chain(self.remembered_sets.values_mut()).chain(self.drawing.iter_mut()).chain(self.sculpt.iter_mut()) {
            if *remembered == id { *remembered = into; }
        }
        if self.eraser == Some(id) {
            self.eraser = self.can_erase(into).then_some(into);
        }
        true
    }
    pub(crate) fn tool_in(&self, resolved: &crate::brush_library::ResolvedLibrary, tool: Tool) -> u32 {
        let valid = |id: u32| self.valid_tool_brush_in(resolved, tool, id);
        self.tools
            .get(&tool)
            .copied()
            .filter(|&id| valid(id))
            .or_else(|| Some(tool.default_preset()).filter(|&id| valid(id)))
            .or_else(|| {
                resolved
                    .first_set_of(tool)
                    .and_then(|set| resolved.first_brush_in_set(set))
            })
            .unwrap_or_else(|| tool.default_preset())
    }
    pub fn tool(&self, tool: Tool) -> u32 {
        self.tool_in(&crate::brush_library::ResolvedLibrary::of(self), tool)
    }
    fn family_preset_in(
        &self,
        resolved: &crate::brush_library::ResolvedLibrary,
        family: crate::BrushSetFamily,
        remembered: Option<u32>,
        fallback_tool: Tool,
    ) -> u32 {
        remembered
            .filter(|&id| resolved.brush_family(self, id) == Some(family))
            .or_else(|| {
                let fallback = self.tool_in(resolved, fallback_tool);
                (resolved.brush_family(self, fallback) == Some(family)).then_some(fallback)
            })
            .or_else(|| {
                resolved
                    .first_set_of_family(family)
                    .and_then(|set| resolved.first_brush_in_set(set))
            })
            .unwrap_or_else(|| fallback_tool.default_preset())
    }
    pub(crate) fn drawing_in(&self, resolved: &crate::brush_library::ResolvedLibrary) -> u32 {
        self.family_preset_in(resolved, crate::BrushSetFamily::Drawing, self.drawing, Tool::Pencil)
    }
    pub(crate) fn sculpt_in(&self, resolved: &crate::brush_library::ResolvedLibrary) -> u32 {
        self.family_preset_in(resolved, crate::BrushSetFamily::Sculpt, self.sculpt, Tool::Blend)
    }
    #[cfg(test)]
    pub(crate) fn drawing(&self) -> u32 {
        self.drawing_in(&crate::brush_library::ResolvedLibrary::of(self))
    }
    pub fn group(&self, group: ToolGroup) -> u32 {
        self.groups
            .get(&group)
            .copied()
            .unwrap_or_else(|| group.default_preset())
    }
    /// Built-in pigment definitions use linear sRGB. Resolve them once into
    /// the destination document before exposing the configured brush to edits.
    pub(crate) fn brush_in(&self, id: u32, space: layer_core::color::RgbSpace) -> Result<BrushSnapshot, String> {
        let mut brush = self.brush(id)?;
        let transform = layer_core::color::RgbSpace::Srgb.linear_transform(space);
        for color in [&mut brush.color_rgba_linear, &mut brush.color_dynamics.secondary_color_rgba_linear] {
            let rgb = layer_core::color::rgb::apply(transform, [color[0] as f64, color[1] as f64, color[2] as f64]);
            color[..3].copy_from_slice(&rgb.map(|v| v as f32));
        }
        if let Some(color) = self.colors.get(&id).and_then(|colors| colors.get("secondary_color")) {
            brush.color_dynamics.secondary_color_rgba_linear = color.linear_in(space)?;
        }
        Ok(brush)
    }
    pub(crate) fn brush_in_for(&self, id: u32, space: layer_core::color::RgbSpace, erasing: bool) -> Result<BrushSnapshot, String> {
        let mut brush = self.brush_in(id, space)?;
        if erasing && self.is_borrowed_eraser(id) {
            let defaults = self.type_defaults_in(id, space)?;
            (brush.diameter, brush.flow) = (defaults.diameter, defaults.flow);
            for (setting, &value) in self.eraser_values.get(&id).into_iter().flatten() {
                if Self::is_eraser_working_setting(setting) && crate::tool_settings::supports(&brush, setting) {
                    brush = crate::tool_settings::edit_value(&brush, setting, value).map_err(crate::WorkspaceValidationError::diagnostic)?;
                }
            }
            brush = crate::tool_settings::settled(self.base_id(id), brush);
        }
        Ok(brush)
    }
    pub(crate) fn preview_of(&self, id: u32) -> Result<crate::BrushPreview, String> {
        let fallback = crate::BrushPreview::for_diameter(self.defaults(id)?.diameter);
        Ok(self.brushes.get(&id).map_or(fallback, |own| crate::BrushPreview::read(&own.settings, fallback)))
    }
    pub(crate) fn path_blocker(&self, id: u32) -> Option<&str> {
        let defaults = self.defaults(id).ok()?;
        if !defaults.draws_vector_lines() { return None; }
        self.overrides.get(&id)?.iter()
            .find(|(setting, value)| crate::tool_settings::edit_value(&defaults, setting, **value).is_ok_and(|brush| !brush.draws_vector_lines()))
            .map(|(setting, _)| setting.as_str())
    }
    pub(crate) fn defaults(&self, id: u32) -> Result<BrushSnapshot, String> {
        self.defaults_in(id, layer_core::color::RgbSpace::Srgb)
    }
    pub(crate) fn defaults_in(&self, id: u32, space: layer_core::color::RgbSpace) -> Result<BrushSnapshot, String> {
        let base = self.base(id)?;
        let mut brush = match self.look(id) {
            Some(look) => look.brush.clone(),
            None => {
                let empty = BTreeMap::new();
                let images = crate::SavedBrushImages { texture: None, second_texture: None, ..self.images(id) };
                let mut brush = baseline(base, [(self.overrides.get(&id).unwrap_or(&empty), images, self.brush_types.get(&id).copied())]);
                finalize_brush(base as u32, &mut brush, None, None, false, None, None, None);
                brush
            }
        };
        let transform = layer_core::color::RgbSpace::Srgb.linear_transform(space);
        for color in [&mut brush.color_rgba_linear, &mut brush.color_dynamics.secondary_color_rgba_linear] {
            let rgb = layer_core::color::rgb::apply(transform, [color[0] as f64, color[1] as f64, color[2] as f64]);
            color[..3].copy_from_slice(&rgb.map(|v| v as f32));
        }
        Ok(brush)
    }
    pub(crate) fn setting_defaults_in(&self, id: u32, space: layer_core::color::RgbSpace) -> Result<BrushSnapshot, String> {
        let mut defaults = self.type_defaults_in(id, space)?;
        if self.second_textures.contains_key(&id) { crate::tool_settings::add_second_tip_beside_two_colors(&mut defaults); }
        for target in [crate::TipTarget::Primary, crate::TipTarget::Second] {
            Self::apply_saved_texture(&mut defaults, target, self.textures_for(target).get(&id));
        }
        Ok(defaults)
    }
    pub(crate) fn type_defaults(&self, id: u32) -> Result<BrushSnapshot, String> {
        self.type_defaults_in(id, layer_core::color::RgbSpace::Srgb)
    }
    pub(crate) fn type_defaults_in(&self, id: u32, space: layer_core::color::RgbSpace) -> Result<BrushSnapshot, String> {
        let base = self.defaults_in(id, space)?;
        Ok(match self.brush_types.get(&id).copied() {
            Some(brush_type) => crate::brush_settings::rebase_brush_for_type(&base, brush_type),
            None => base,
        })
    }
    pub fn brush(&self, id: u32) -> Result<BrushSnapshot, String> {
        self.brush_textured(id, self.images(id))
    }
    pub(crate) fn brush_textured(&self, id: u32, images: crate::SavedBrushImages) -> Result<BrushSnapshot, String> {
        let changed = self.changed(id, self.overrides.get(&id).unwrap_or(&BTreeMap::new()), images)?;
        Ok(crate::tool_settings::settled(self.base_id(id), changed))
    }
    pub(crate) fn changed(&self, id: u32, values: &BTreeMap<String, f32>, images: crate::SavedBrushImages) -> Result<BrushSnapshot, String> {
        let mut brush = self.defaults(id)?;
        if values.contains_key("watercolor_character_scale")
            && let Some(contact) = brush.contact.as_mut().filter(|contact| contact.fiber_strength == 0.0)
            && let Some(native) = defaults(self.base(id)?).contact
        {
            (contact.ridge, contact.hair_drag, contact.fiber_strength) = (native.ridge, native.hair_drag, native.fiber_strength);
        }
        let (none, brush_type) = (BTreeMap::new(), self.brush_types.get(&id).copied());
        let colors = self.colors.get(&id).unwrap_or(&none);
        if !(values.is_empty() && colors.is_empty() && images.is_empty() && brush_type.is_none()) {
            brush = Self::apply_layer(self.base_id(id), brush, values, colors,
                images, brush_type, None, layer_core::color::RgbSpace::Srgb)?;
        }
        finalize_brush(self.base_id(id), &mut brush, Some(values), None, brush_type.is_some(),
            self.curves.get(&id), self.saved_curves(id), self.compiled_curves.0.get(&id));
        brush.prepare_motion_kernels(None);
        Ok(brush)
    }
    #[allow(clippy::too_many_arguments)]
    fn apply_layer(
        base_id: u32,
        brush: BrushSnapshot,
        values: &BTreeMap<String, f32>,
        colors: &BTreeMap<String, layer_core::color::RgbColor>,
        images: crate::SavedBrushImages,
        brush_type: Option<crate::BrushType>,
        options: Option<&layer_core::BrushOptions>,
        space: layer_core::color::RgbSpace,
    ) -> Result<BrushSnapshot, String> {
        let brush = match brush_type {
            Some(target) => crate::brush_settings::rebase_brush_for_type(&brush, target),
            None => brush,
        };
        let own_flow = brush.flow;
        let mut brush = Self::apply_values(base_id, brush, values, colors, images, brush_type, options, space)?;
        if let Some(second) = brush.second_brush.as_mut() {
            second.main_flow = second.join.paints_outside_main().then_some(own_flow);
        }
        Ok(brush)
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn apply_values(
        base_id: u32,
        mut brush: BrushSnapshot,
        values: &BTreeMap<String, f32>,
        colors: &BTreeMap<String, layer_core::color::RgbColor>,
        images: crate::SavedBrushImages,
        brush_type: Option<crate::BrushType>,
        options: Option<&layer_core::BrushOptions>,
        space: layer_core::color::RgbSpace,
    ) -> Result<BrushSnapshot, String> {
        let rebased = brush_type.is_some();
        if let Some(options) = options {
            options.validate().map_err(|_| "Invalid brush options".to_string())?;
            brush.options = (!options.is_default()).then(|| Arc::new(options.clone()));
        }
        Self::apply_saved_texture(&mut brush, crate::TipTarget::Primary, images.texture);
        if let Some(&mode) = values.get("second_mode") {
            if !crate::tool_settings::readable_second_tip_value("second_mode", f64::from(mode)) {
                return Err("Invalid second tip setting second_mode".into());
            }
            if crate::tool_settings::supports(&brush, "second_mode") {
                brush = crate::tool_settings::edit_value(&brush, "second_mode", mode)
                    .map_err(crate::WorkspaceValidationError::diagnostic)?;
            }
        }
        if let Some(saved) = images.second_tip
            && brush.is_stamp()
            && saved.is_valid()
        {
            crate::tool_settings::set_second_tip_image(&mut brush, saved.to_brush_tip());
            crate::tool_settings::weigh_tip_images(&mut brush, crate::TipTarget::Second, |index| saved.weight_at(index));
        }
        Self::apply_saved_texture(&mut brush, crate::TipTarget::Second, images.second_texture);
        let mut brush = ordered_settings(values)
            .filter(|(setting, _)| setting.as_str() != "second_mode")
            .try_fold(brush, |brush, (setting, &value)| {
            if !crate::tool_settings::readable_second_tip_value(setting, f64::from(value)) {
                return Err(format!("Invalid second tip setting {setting}"));
            }
            if crate::tool_settings::ignores_second_brush_setting(&brush, setting) {
                return Ok(brush);
            }
            if crate::tool_settings::supports_stored(&brush, setting) {
                return crate::tool_settings::apply_stored(&brush, setting, value)
                    .map_err(crate::WorkspaceValidationError::diagnostic);
            }
            match setting.as_str() {
                "paint" if brush.is_stamp() && crate::tool_settings::released_as_wet_paint(base_id, brush_type) && (0.0..=1.0).contains(&value) => {
                    return Ok(crate::tool_settings::load_paint(brush, value));
                }
                "pull" | "dilution" if crate::tool_settings::carries_by_persistence(base_id, &brush) => return Ok(brush),
                _ => {}
            }
            let apply = if rebased {
                crate::tool_settings::supports(&brush, setting)
            } else {
                crate::tool_settings::reads(&brush, setting)
            };
            if !apply {
                return Ok(brush);
            }
            match crate::tool_settings::edit_value(&brush, setting, value) {
                Ok(next) => Ok(next),
                Err(_) if !crate::tool_settings::supports(&brush, setting) => Ok(brush),
                Err(error) => Err(crate::WorkspaceValidationError::diagnostic(error)),
            }
        })?;
        if let Some(color) = colors.get("secondary_color")
            && crate::tool_settings::paints_color_for(base_id, &brush)
        {
            brush.color_dynamics.secondary_color_rgba_linear = color.linear_in(space)?;
        }
        if let Some(saved_tip) = images.tip
            && brush.is_stamp()
            && saved_tip.is_valid()
        {
            saved_tip.apply_primary(&mut brush);
        }
        if brush.has_colored_tip()
            && let Some(grain) = &mut brush.grain
        {
            grain.color = None;
        }
        Ok(brush)
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn configured(
        base_id: u32,
        brush: BrushSnapshot,
        values: &BTreeMap<String, f32>,
        saved_settings: Option<&BTreeMap<String, f32>>,
        colors: &BTreeMap<String, layer_core::color::RgbColor>,
        curves: &crate::CurveOverrides,
        saved_curves: Option<&crate::CurveOverrides>,
        images: crate::SavedBrushImages,
        brush_type: Option<crate::BrushType>,
        options: Option<&layer_core::BrushOptions>,
        space: layer_core::color::RgbSpace,
    ) -> Result<BrushSnapshot, String> {
        let mut brush = Self::apply_layer(base_id, brush, values, colors, images, brush_type, options, space)?;
        finalize_brush(base_id, &mut brush, Some(values), saved_settings, brush_type.is_some(),
            Some(curves), saved_curves, None);
        Ok(brush)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compact_tool_rows_overlap_captions_without_shrinking_previews() {
        let metrics = TOOL_PREVIEW_METRICS;
        for caption in [26., 42.] {
            let [minimum, natural] = metrics.heights(caption);
            assert_eq!(minimum, 54.);
            assert_eq!(natural, 40. + caption);
            for height in [minimum, natural, natural + 20.] {
                let [preview, label] = metrics.layout(240., height, caption);
                assert_eq!(preview.height, 40.);
                assert_eq!(label.height, caption);
                assert_eq!(label.y + label.height, height);
                assert!(preview.y >= 0. && preview.y + preview.height <= height);
                if height == minimum { assert!(label.y < preview.y + preview.height); }
                else { assert!(label.y >= preview.y + preview.height); }
            }
        }
    }
    #[test]
    fn localized_catalog_membership_uses_medium_identity() {
        let canonical: Vec<_> = brush_catalog().map(|choice| (choice.id, choice.group, choice.icon)).collect();
        for language in UiLanguage::ALL {
            let localizer = Localizer::shared(language);
            let localized: Vec<_> = brush_catalog_localized(&localizer).map(|choice| (choice.id, choice.group, choice.icon)).collect();
            assert_eq!(localized, canonical);
            let categories: Vec<_> = brush_categories_localized(&localizer).collect();
            assert_eq!(categories.len(), ToolGroup::ALL.len());
            for category in categories {
                assert!(!category.brushes.is_empty());
                assert_eq!(category.label, category.id.localized_label(&localizer));
                for choice in category.brushes {
                    assert_eq!(choice.group, category.id);
                    assert_eq!(group(choice.id), category.id);
                    assert_eq!(brush_label_localized(choice.id, &localizer).as_ref(), Some(&choice.label));
                }
            }
        }
    }

    #[test]
    fn medium_icons_survive_categories_subtools_and_toolbar_customization() {
        let catalog = ui_catalog();
        let icons: std::collections::BTreeSet<_> = ToolGroup::ALL.map(ToolGroup::icon).into();
        let memory = ToolMemory::default();
        assert_eq!(icons.len(), ToolGroup::ALL.len(), "Different media must remain distinguishable");
        for category in &catalog.brush_categories {
            assert!(crate::icon_ships(category.icon));
            for choice in &category.brushes {
                let brush = BrushState { preset: choice.id, base: choice.id, tool: tool(choice.id), diameter: 10., opacity: 1., color: [0., 0., 0., 1.] };
                let view = view(&brush, brush.tool, LayerCanvasTool::Paint, &memory, &crate::ResolvedLibrary::of(&memory), false, &Localizer::shared(UiLanguage::English));
                let selected = view.groups.iter().find(|g| g.selected).unwrap();
                assert_eq!((&selected.label, selected.icon), (&category.label, category.icon));
                assert_eq!(view.subtools.iter().find(|b| b.selected).unwrap().icon, choice.icon);
                assert_eq!(crate::customization::canonical_tool_choice(ToolbarControl::Brush { id: choice.id }).icon, choice.icon);
            }
        }
    }

    #[test]
    fn non_painting_modes_have_distinct_packaged_icons() {
        let memory = ToolMemory::default();
        let brush = BrushState { preset: Tool::Pen.default_preset(), base: Tool::Pen.default_preset(), tool: Tool::Pen, diameter: 10., opacity: 1., color: [0., 0., 0., 1.] };
        for tool in [
            LayerCanvasTool::Gradient {shape:layer_core::GradientShape::Linear},
            LayerCanvasTool::Region { fill: true, source: RegionSource::Visible },
            LayerCanvasTool::Region { fill: false, source: RegionSource::Visible },
            LayerCanvasTool::PickVisible,
            LayerCanvasTool::Figure { shape: FigureShape::Rectangle, paint: FigurePaint::Outline },
            LayerCanvasTool::Figure { shape: FigureShape::Ellipse, paint: FigurePaint::Outline },
            LayerCanvasTool::Ruler { kind: RulerKind::Straight },
            LayerCanvasTool::Move,
        ] {
            let view = view(&brush, brush.tool, tool, &memory, &crate::ResolvedLibrary::of(&memory), false, &Localizer::shared(UiLanguage::English));
            for items in [&view.groups, &view.subtools] {
                let unique: std::collections::BTreeSet<_> = items.iter().map(|i| i.icon).collect();
                assert_eq!(unique.len(), items.len(), "{tool:?}: each mode needs its own meaning");
                for item in items {
                    assert!(crate::icon_ships(item.icon));
                }
            }
        }
    }

    #[test]
    fn every_brush_has_one_tool_and_group_and_every_group_is_populated() {
        assert_eq!(PRESETS.len(), 182);
        assert_eq!(ToolGroup::ALL.len(), 17);
        let mut ids = std::collections::BTreeSet::new();
        for &(preset, _, group) in PRESETS {
            assert!(ids.insert(preset as u32));
            assert!(group.holds(tool(preset as u32)));
        }
        for group in ToolGroup::ALL {
            let default_id = group.default_preset();
            assert!(ids.contains(&default_id));
            assert!(!is_retired(default_id));
        }
        for tool in Tool::ALL {
            assert_eq!(self::tool(tool.default_preset()), tool);
        }
        let expected_ids = [20, 70, 21, 71, 67, 68, 76, 73, 72, 174, 74, 69, 75];
        let actual_ids: Vec<u32> = group_presets(ToolGroup::Watercolor).collect();
        assert_eq!(actual_ids, expected_ids);
        let english = Localizer::shared(UiLanguage::English);
        let actual_labels: Vec<String> = actual_ids.iter().map(|&id| brush_label_localized(id, &english).unwrap().to_string()).collect();
        assert_eq!(
            actual_labels,
            [
                "Round Watercolor",
                "Flat Watercolor",
                "Wet Watercolor",
                "Broad Wash",
                "Detail Round",
                "Glaze",
                "Dry Brush",
                "Rigger",
                "Filbert",
                "Granulating Wash",
                "Charger",
                "Clear Water",
                "Lifting Brush",
            ]
        );
        assert_eq!(ToolGroup::Watercolor.default_preset(), DefaultBrushPreset::WatercolorWash as u32);
    }

    #[test]
    fn brushes_saved_for_the_wet_paint_engine_open_as_mixing_stamps_and_stay_as_saved() {
        use DefaultBrushPreset::{ColorMixer, Paintbrush, Scumble, SplitPickup, TexturedSmear, WetBlender, WetRound};
        let key = |preset: DefaultBrushPreset| (preset as u32).to_string();
        let own = OWN_BRUSH_FIRST;
        let saved = serde_json::json!({
            "tools": {}, "groups": {},
            "overrides": {
                key(WetBlender): { "average_pickup": 0.5, "dilution": 0.25, "persistence": 2.0, "pressure_refill": 1.0, "pull": 0.75 },
                key(ColorMixer): { "flow": 0.75, "paint": 0.5 },
                key(WetRound): { "paint": 0.25, "pull": 0.5 },
                key(TexturedSmear): { "pull": 0.5 },
            },
            "brush_types": { key(SplitPickup): "stamp", key(Paintbrush): "wet_paint" },
            "brushes": { own.to_string(): { "base": Scumble as u32, "name": "Wash", "brush_type": "wet_paint", "settings": { "hardness": 0.25, "paint": 0.75, "pressure_refill": 0.5 } } },
        });
        let mut memory: ToolMemory = serde_json::from_value(saved.clone()).unwrap();
        memory.drop_unreadable();
        let open = |id: u32| memory.brush(id).unwrap();

        let blender = open(WetBlender as u32);
        assert!(blender.is_stamp() && blender.moves_paint_only());
        assert_eq!((blender.wet_mix.average, blender.wet_mix.dilution), (0.5, 1.0));
        assert!((blender.wet_mix.pull - 0.5f32.powf(0.2)).abs() < 1e-6);
        let mixer = open(ColorMixer as u32);
        assert!(crate::tool_settings::paints_color(&mixer));
        assert_eq!((mixer.flow, mixer.wet_mix.charge, mixer.wet_mix.dilution), (0.75, 0.5, 0.0));
        let round = open(WetRound as u32).wet_mix;
        assert_eq!((round.charge, round.pull), (0.25, 0.5));
        assert_eq!(open(TexturedSmear as u32).wet_mix.pull, 0.5);
        let split = open(SplitPickup as u32);
        assert!(split.is_stamp() && !split.wet_mix.is_active());
        for (id, charge) in [(Paintbrush as u32, defaults(WetRound).wet_mix.charge), (own, 0.75)] {
            let brush = open(id);
            assert_eq!(crate::BrushType::of(&brush), Some(crate::BrushType::Stamp));
            assert_eq!((brush.wet_mix.charge, brush.wet_mix.pull), (charge, defaults(WetRound).wet_mix.pull));
        }
        assert_eq!(open(own).hardness, 0.25);

        let stored = serde_json::to_value(&memory).unwrap();
        for field in ["overrides", "brush_types", "brushes"] {
            assert_eq!(stored[field], saved[field], "{field}");
        }
        assert_eq!(memory.look(own).unwrap().brush.wet_mix.charge, 0.75);
    }

    #[test]
    fn new_sets_order_and_retired_brushes_keep_saved_compatibility() {
        let english = Localizer::shared(UiLanguage::English);
        assert_eq!(
            group_presets(ToolGroup::Pencil).collect::<Vec<_>>(),
            [
                DefaultBrushPreset::Pencil,
                DefaultBrushPreset::GrainPencil,
                DefaultBrushPreset::Woodless,
                DefaultBrushPreset::Mechanical,
                DefaultBrushPreset::Drafting4H,
                DefaultBrushPreset::ColorLead,
                DefaultBrushPreset::PointyPencil,
                DefaultBrushPreset::Sketcher,
            ]
            .map(|p| p as u32)
        );
        assert_eq!(
            group_presets(ToolGroup::Pen).collect::<Vec<_>>(),
            [
                DefaultBrushPreset::GPen,
                DefaultBrushPreset::MaruPen,
                DefaultBrushPreset::KaburaPen,
                DefaultBrushPreset::RoughGPen,
                DefaultBrushPreset::BlottyInk,
                DefaultBrushPreset::Monoline,
                DefaultBrushPreset::FountainPen,
                DefaultBrushPreset::CalligraphyPen,
                DefaultBrushPreset::AntiquePen,
                DefaultBrushPreset::FloodedReedPen,
                DefaultBrushPreset::Hatching,
                DefaultBrushPreset::ParallelLines,
            ]
            .map(|p| p as u32)
        );
        assert_eq!(
            group_presets(ToolGroup::Ink).collect::<Vec<_>>(),
            [
                DefaultBrushPreset::Sumi,
                DefaultBrushPreset::WetSumi,
                DefaultBrushPreset::SplitEdgeSumi,
                DefaultBrushPreset::GrainySumi,
                DefaultBrushPreset::SplinterSumi,
                DefaultBrushPreset::SplayedSumi,
                DefaultBrushPreset::BlottyInkFlooded,
                DefaultBrushPreset::InkWash,
                DefaultBrushPreset::FlyingWhite,
                DefaultBrushPreset::DryScript,
                DefaultBrushPreset::FadingWash,
                DefaultBrushPreset::InkSplash,
                DefaultBrushPreset::Fude,
                DefaultBrushPreset::Inkpen,
                DefaultBrushPreset::SplitLiner,
                DefaultBrushPreset::BandedInk,
                DefaultBrushPreset::WetInk,
            ]
            .map(|p| p as u32)
        );
        assert_eq!(
            group_presets(ToolGroup::Charcoal).collect::<Vec<_>>(),
            [
                DefaultBrushPreset::Charcoal,
                DefaultBrushPreset::DeepCharcoal,
                DefaultBrushPreset::LightCharcoal,
                DefaultBrushPreset::CharcoalVeil,
                DefaultBrushPreset::Smoky,
                DefaultBrushPreset::CrumblingCharcoal,
                DefaultBrushPreset::BroadCharcoal,
                DefaultBrushPreset::DraggedCharcoal,
                DefaultBrushPreset::CharcoalDust,
                DefaultBrushPreset::CharcoalPalmRub,
                DefaultBrushPreset::CharcoalPencil,
            ]
            .map(|p| p as u32)
        );
        assert_eq!(
            group_presets(ToolGroup::Pastel).collect::<Vec<_>>(),
            [
                DefaultBrushPreset::PastelBlock,
                DefaultBrushPreset::Chalk,
                DefaultBrushPreset::BlackboardChalk,
                DefaultBrushPreset::PavementChalk,
                DefaultBrushPreset::PowderPastel,
                DefaultBrushPreset::OilStick,
                DefaultBrushPreset::Crayon,
                DefaultBrushPreset::PastelPencil,
                DefaultBrushPreset::PastelStipple,
            ]
            .map(|p| p as u32)
        );
        for (group, brushes) in [
            (ToolGroup::Marker, &[
                DefaultBrushPreset::Chisel,
                DefaultBrushPreset::BulletTip,
                DefaultBrushPreset::BrushNib,
                DefaultBrushPreset::WaterMarker,
                DefaultBrushPreset::PaintMarker,
                DefaultBrushPreset::DryChiselMarker,
                DefaultBrushPreset::PermanentFineMarker,
                DefaultBrushPreset::PaintMarkerChisel,
            ][..]),
            (ToolGroup::Paint, &[
                DefaultBrushPreset::Bright,
                DefaultBrushPreset::AcrylicRound,
                DefaultBrushPreset::GouacheFlat,
                DefaultBrushPreset::Scrub,
                DefaultBrushPreset::Spotter,
                DefaultBrushPreset::TeaGouacheWash,
                DefaultBrushPreset::CoffeeGouacheWash,
                DefaultBrushPreset::SoftLayeredGouache,
                DefaultBrushPreset::PorousGouache,
                DefaultBrushPreset::DoubleLoadedAcrylicFlat,
                DefaultBrushPreset::DryFlat,
                DefaultBrushPreset::ScatteredGouache,
                DefaultBrushPreset::AcrylicFan,
                DefaultBrushPreset::Rake,
            ]),
            (ToolGroup::Oil, &[
                DefaultBrushPreset::HogFlat,
                DefaultBrushPreset::Mongoose,
                DefaultBrushPreset::AllaPrima,
                DefaultBrushPreset::Scumble,
                DefaultBrushPreset::PaintingKnife,
                DefaultBrushPreset::BristleDab,
                DefaultBrushPreset::OilFineRound,
                DefaultBrushPreset::OilGlaze,
                DefaultBrushPreset::LeanOilWash,
            ]),
            (ToolGroup::Airbrush, &[
                DefaultBrushPreset::Airbrush,
                DefaultBrushPreset::SprayCan,
                DefaultBrushPreset::FlakySpray,
                DefaultBrushPreset::Spatter,
                DefaultBrushPreset::HeavySplash,
                DefaultBrushPreset::FlicksFlecks,
                DefaultBrushPreset::SeaSponge,
                DefaultBrushPreset::ToothbrushSpray,
                DefaultBrushPreset::MistyGrain,
                DefaultBrushPreset::FineDaggerAirbrush,
            ]),
            (ToolGroup::Texture, &[
                DefaultBrushPreset::Halftone,
                DefaultBrushPreset::WornHalftone,
                DefaultBrushPreset::Crosshatch,
                DefaultBrushPreset::PaintRoller,
                DefaultBrushPreset::Worstead,
                DefaultBrushPreset::Mistley,
                DefaultBrushPreset::Leafield,
                DefaultBrushPreset::Flint,
                DefaultBrushPreset::CurlingSmoke,
            ]),
            (ToolGroup::WetPaint, &[
                DefaultBrushPreset::NaturalBlender,
                DefaultBrushPreset::WetBlender,
                DefaultBrushPreset::ColorMixer,
                DefaultBrushPreset::BlendingKnife,
                DefaultBrushPreset::BristleBlender,
                DefaultBrushPreset::SplitPickup,
            ]),
        ] {
            assert!(group_presets(group).eq(brushes.iter().map(|&p| p as u32)), "{group:?}");
        }
        assert_eq!(
            defaults(DefaultBrushPreset::InkWash).execution,
            layer_core::BrushExecution::Watercolor
        );
        for (preset, execution, primary, panel) in [
            (
                DefaultBrushPreset::SplitPickup,
                layer_core::BrushExecution::Dry,
                &["persistence", "average_pickup"][..],
                &["angle", "roundness"][..],
            ),
            (
                DefaultBrushPreset::CharcoalPalmRub,
                layer_core::BrushExecution::Smudge,
                &["pull", "grain_depth"][..],
                &["hardness", "spread"][..],
            ),
        ] {
            let brush = defaults(preset);
            assert_eq!(brush.execution, execution, "{preset:?}");
            let profile = control_profile_for(preset as u32, &brush);
            assert_eq!((profile.primary, profile.panel), (primary, panel), "{preset:?}");
        }
        let converted = crate::brush_settings::rebase_brush_for_type(&defaults(DefaultBrushPreset::SplitPickup), crate::BrushType::DryMedia);
        let converted_profile = control_profile_for(DefaultBrushPreset::SplitPickup as u32, &converted);
        assert_eq!(converted_profile.primary, ["grain_depth"]);
        assert_eq!(converted_profile.panel, ["opacity", crate::tool_settings::TAPER, "material_hardness"]);

        let memory = ToolMemory::default();
        let resolved = crate::brush_library::ResolvedLibrary::of(&memory);
        let catalog_ids: std::collections::BTreeSet<u32> = brush_catalog().map(|c| c.id).collect();
        let category_ids: std::collections::BTreeSet<u32> =
            brush_categories().flat_map(|c| c.brushes.into_iter().map(|b| b.id)).collect();
        assert_eq!(catalog_ids, category_ids);
        for retired in RETIRED_PRESETS {
            let id = retired as u32;
            assert!(!catalog_ids.contains(&id), "{retired:?} hidden from catalog");
            assert_eq!(resolved.set_of(id), None, "{retired:?} hidden from resolved library");
            assert_eq!(preset(id), Ok(retired));
            assert!(is_valid_brush_id(id));
            assert!(brush_label_localized(id, &english).is_some());
            assert!(brush_choice_localized(id, &english).is_some());
            assert!(crate::brush_previews::bundled_brush_preview(id, crate::Theme::Light).is_some());
            assert!(crate::brush_previews::bundled_brush_preview(id, crate::Theme::Dark).is_some());
            let tile = crate::ToolbarControl::Brush { id };
            assert_eq!(tile.icon(), icon(id));
        }

        let mut own_memory = ToolMemory::default();
        let own_set = crate::brush_library::SetKey::Own(1);
        own_memory.sets.insert(1, crate::brush_library::OwnSet {
            id: 1,
            name: "Favourites".into(),
            tool: Tool::Brush,
            show_under: None,
            origin: None,
            uid: None,
            generation: 0,
        });
        let shading = DefaultBrushPreset::ShadingPencil as u32;
        own_memory.members.insert(own_set, vec![shading, DefaultBrushPreset::Pencil as u32]);
        own_memory.members.insert(
            crate::brush_library::SetKey::Builtin(ToolGroup::Pencil),
            vec![shading, DefaultBrushPreset::PointyPencil as u32],
        );
        let own_resolved = crate::brush_library::ResolvedLibrary::of(&own_memory);
        assert!(own_resolved.brushes_of(own_set).contains(&shading));
        assert_eq!(own_resolved.set_of(shading), Some(own_set));
        assert!(!own_resolved.brushes_of(crate::brush_library::SetKey::Builtin(ToolGroup::Pencil)).contains(&shading));
    }
}
