//! Tool/group identity and subtool memory. Hosts only render the resolved view.
use crate::*;
use layer_core::{BrushSnapshot, DefaultBrushPreset};
use std::{collections::BTreeMap, sync::Arc};
use crate::localization::{Localizer, MessageId, UiLanguage};

crate::variants! {
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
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
            #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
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
    Pen: Pen, TOOL_GROUP_PEN, "pen";
    Pencil: Pencil, TOOL_GROUP_PENCIL, "pencil";
    Pastel: Pencil, TOOL_GROUP_PASTEL, "pastel";
    Watercolor: Brush, TOOL_GROUP_WATERCOLOR, "watercolor";
    Paint: Brush, TOOL_GROUP_PAINT, "paint";
    Oil: Brush, TOOL_GROUP_OIL, "oil-paint";
    Eraser: Eraser, TOOL_GROUP_ERASER, "eraser";
    Airbrush: Airbrush, TOOL_GROUP_AIRBRUSH, "airbrush";
    Blend: Blend, TOOL_GROUP_BLEND, "blend";
    WetPaint: Blend, TOOL_GROUP_WET_PAINT, "water";
    Effects: Blend, TOOL_GROUP_EFFECTS, "star";
    Liquify: Liquify, TOOL_GROUP_LIQUIFY, "liquify";
    Retouch: Clone, TOOL_GROUP_RETOUCH, "heal";
}
impl ToolGroup {
    fn default_preset(self) -> u32 {
        PRESETS.iter().find(|p| p.2 == self).unwrap().0 as u32
    }
    /// Whether this group shows presets of `tool`.
    pub(crate) fn holds(self, tool: Tool) -> bool {
        group_presets(self).any(|id| self::tool(id) == tool)
    }
}

// Each preset has exactly one owning tool/group. Stable numeric preset IDs are
// also the keys of the GPU preview cache and saved brush assets.
const PRESETS: &[(DefaultBrushPreset, MessageId, ToolGroup)] = &[
    (DefaultBrushPreset::GPen, MessageId::BRUSH_PRESET_GPEN, ToolGroup::Pen),
    (DefaultBrushPreset::Monoline, MessageId::BRUSH_PRESET_MONOLINE, ToolGroup::Pen),
    (DefaultBrushPreset::RoughGPen, MessageId::BRUSH_PRESET_ROUGH_GPEN, ToolGroup::Pen),
    (DefaultBrushPreset::BlottyInk, MessageId::BRUSH_PRESET_BLOTTY_INK, ToolGroup::Pen),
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
    (
        DefaultBrushPreset::RealisticPen,
        MessageId::BRUSH_PRESET_REALISTIC_PEN,
        ToolGroup::Pen,
    ),
    (DefaultBrushPreset::WetInk, MessageId::BRUSH_PRESET_WET_INK, ToolGroup::Pen),
    (
        DefaultBrushPreset::BrushedInk,
        MessageId::BRUSH_PRESET_BRUSHED_INK,
        ToolGroup::Pen,
    ),
    (DefaultBrushPreset::Marker, MessageId::BRUSH_PRESET_MARKER, ToolGroup::Pen),
    (DefaultBrushPreset::Pencil, MessageId::BRUSH_PRESET_PENCIL, ToolGroup::Pencil),
    (
        DefaultBrushPreset::PointyPencil,
        MessageId::BRUSH_PRESET_POINTY_PENCIL,
        ToolGroup::Pencil,
    ),
    (
        DefaultBrushPreset::ShadingPencil,
        MessageId::BRUSH_PRESET_SHADING_PENCIL,
        ToolGroup::Pencil,
    ),
    (DefaultBrushPreset::Charcoal, MessageId::BRUSH_PRESET_CHARCOAL, ToolGroup::Pastel),
    (DefaultBrushPreset::Crayon, MessageId::BRUSH_PRESET_CRAYON, ToolGroup::Pastel),
    (DefaultBrushPreset::Chalk, MessageId::BRUSH_PRESET_CHALK, ToolGroup::Pastel),
    (
        DefaultBrushPreset::PastelBlock,
        MessageId::BRUSH_PRESET_PASTEL_BLOCK,
        ToolGroup::Pastel,
    ),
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
        DefaultBrushPreset::WatercolorWash,
        MessageId::BRUSH_PRESET_WATERCOLOR_WASH,
        ToolGroup::Watercolor,
    ),
    (DefaultBrushPreset::Mop, MessageId::BRUSH_PRESET_MOP, ToolGroup::Watercolor),
    (DefaultBrushPreset::WatercolorDetail, MessageId::BRUSH_PRESET_WATERCOLOR_DETAIL, ToolGroup::Watercolor),
    (
        DefaultBrushPreset::WetWatercolor,
        MessageId::BRUSH_PRESET_WET_WATERCOLOR,
        ToolGroup::Watercolor,
    ),
    (DefaultBrushPreset::FlatWash, MessageId::BRUSH_PRESET_FLAT_WASH, ToolGroup::Watercolor),
    (DefaultBrushPreset::WatercolorGlaze, MessageId::BRUSH_PRESET_WATERCOLOR_GLAZE, ToolGroup::Watercolor),
    (DefaultBrushPreset::DryBrush, MessageId::BRUSH_PRESET_DRY_BRUSH, ToolGroup::Watercolor),
    (DefaultBrushPreset::Rigger, MessageId::BRUSH_PRESET_RIGGER, ToolGroup::Watercolor),
    (DefaultBrushPreset::ClearWater, MessageId::BRUSH_PRESET_CLEAR_WATER, ToolGroup::Watercolor),
    (DefaultBrushPreset::LiftingBrush, MessageId::BRUSH_PRESET_LIFTING_BRUSH, ToolGroup::Watercolor),
    (DefaultBrushPreset::Filbert, MessageId::BRUSH_PRESET_FILBERT, ToolGroup::Watercolor),
    (DefaultBrushPreset::Charger, MessageId::BRUSH_PRESET_CHARGER, ToolGroup::Watercolor),
    (DefaultBrushPreset::LoadedOil, MessageId::BRUSH_PRESET_LOADED_OIL, ToolGroup::Oil),
    (
        DefaultBrushPreset::PaletteKnife,
        MessageId::BRUSH_PRESET_PALETTE_KNIFE,
        ToolGroup::Oil,
    ),
    (DefaultBrushPreset::WetRound, MessageId::BRUSH_PRESET_WET_ROUND, ToolGroup::Oil),
    (DefaultBrushPreset::MixingBrush, MessageId::BRUSH_PRESET_MIXING_BRUSH, ToolGroup::Oil),
    (DefaultBrushPreset::Eraser, MessageId::BRUSH_PRESET_ERASER, ToolGroup::Eraser),
    (
        DefaultBrushPreset::Airbrush,
        MessageId::BRUSH_PRESET_AIRBRUSH,
        ToolGroup::Airbrush,
    ),
    (DefaultBrushPreset::Spray, MessageId::BRUSH_PRESET_SPRAY, ToolGroup::Airbrush),
    (
        DefaultBrushPreset::DualTexture,
        MessageId::BRUSH_PRESET_DUAL_TEXTURE,
        ToolGroup::Paint,
    ),
    (DefaultBrushPreset::Smudge, MessageId::BRUSH_PRESET_SMUDGE, ToolGroup::Blend),
    (DefaultBrushPreset::SoftBlender, MessageId::BRUSH_PRESET_SOFT_BLENDER, ToolGroup::Blend),
    (DefaultBrushPreset::Blur, MessageId::BRUSH_PRESET_BLUR, ToolGroup::Blend),
    (DefaultBrushPreset::BlendingStump, MessageId::BRUSH_PRESET_BLENDING_STUMP, ToolGroup::Blend),
    (DefaultBrushPreset::Tissue, MessageId::BRUSH_PRESET_TISSUE, ToolGroup::Blend),
    (DefaultBrushPreset::GrainyBlender, MessageId::BRUSH_PRESET_GRAINY_BLENDER, ToolGroup::Blend),
    (DefaultBrushPreset::TextureBlender, MessageId::BRUSH_PRESET_TEXTURE_BLENDER, ToolGroup::Blend),
    (DefaultBrushPreset::HueBlender, MessageId::BRUSH_PRESET_HUE_BLENDER, ToolGroup::Blend),
    (DefaultBrushPreset::NaturalBlender, MessageId::BRUSH_PRESET_NATURAL_BLENDER, ToolGroup::WetPaint),
    (DefaultBrushPreset::WetBlender, MessageId::BRUSH_PRESET_WET_BLENDER, ToolGroup::WetPaint),
    (DefaultBrushPreset::ColorMixer, MessageId::BRUSH_PRESET_COLOR_MIXER, ToolGroup::WetPaint),
    (DefaultBrushPreset::BlendingKnife, MessageId::BRUSH_PRESET_BLENDING_KNIFE, ToolGroup::WetPaint),
    (DefaultBrushPreset::BristleBlender, MessageId::BRUSH_PRESET_BRISTLE_BLENDER, ToolGroup::WetPaint),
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

pub(crate) fn control_profile(id: u32) -> Option<&'static crate::tool_settings::profiles::ControlProfile> {
    use crate::tool_settings::profiles::*;
    use DefaultBrushPreset::*;
    Some(match preset(id).ok()? {
        Smudge | SoftBlender | NaturalBlender | BlendingStump | Tissue => &SOFT,
        Blur => &BLUR,
        GrainyBlender => &GRAINY,
        BristleBlender => &BRISTLE,
        BlendingKnife => &KNIFE,
        TextureBlender => &TEXTURE,
        HueBlender => &HUE,
        WetBlender => &WET,
        ColorMixer => &COLOR_MIXER,
        PainterlyBlender => &PAINTERLY,
        CombBlender => &COMB,
        ScatterBlender => &SCATTER,
        Sharpen => &SHARPEN,
        Marbling => &MARBLING,
        CrystalBlender => &CRYSTAL,
        DitherBlender => &DITHER,
        _ => return None,
    })
}

pub(crate) fn control_profile_for(id: u32, brush: &BrushSnapshot) -> Option<&'static crate::tool_settings::profiles::ControlProfile> {
    let base = preset(id).ok()?;
    if crate::BrushType::of(&defaults(base)) == crate::BrushType::of(brush) {
        control_profile(id)
    } else if crate::BrushType::of(brush) == Some(crate::BrushType::Blender) {
        Some(&crate::tool_settings::profiles::SOFT)
    } else {
        None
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
pub fn brush_ids() -> impl Iterator<Item = u32> {
    PRESETS.iter().map(|preset| preset.0 as u32)
}
pub fn brush_catalog() -> impl Iterator<Item = BrushChoice> {
    let english = Localizer::shared(UiLanguage::English);
    PRESETS.iter().map(move |&(preset, label, group)| brush_choice(preset, label, group, &english))
}
pub fn brush_catalog_localized(localizer: &Localizer) -> impl Iterator<Item = BrushChoice> + '_ {
    PRESETS.iter().map(move |&(preset, label, group)| brush_choice(preset, label, group, localizer))
}
pub const OWN_BRUSH_FIRST: u32 = 1 << 24;
const BRUSH_NAME_LIMIT: usize = 60;
pub fn brush_label_localized(id: u32, localizer: &Localizer) -> Option<Arc<str>> {
    PRESETS.iter().find(|preset| preset.0 as u32 == id).map(|preset| localizer.text(preset.1))
}
fn brush_category(group: ToolGroup, localizer: &Localizer) -> BrushCategory {
    BrushCategory {
        id: group, label: group.localized_label(localizer), icon: group.icon(),
        brushes: PRESETS.iter().filter(|preset| preset.2 == group)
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
pub(crate) fn defaults(preset: DefaultBrushPreset) -> BrushSnapshot {
    let mut brush = layer_core::default_brush(preset);
    brush.stabilization.strength = SMOOTHING;
    if layer_engine::can_taper(&brush) {
        brush.taper.mode = layer_core::TaperMode::Auto;
    }
    brush
}
pub(crate) fn group_presets(group: ToolGroup) -> impl Iterator<Item = u32> {
    PRESETS.iter().filter(move |preset| preset.2 == group).map(|preset| preset.0 as u32)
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
const PRESET_ICONS: [(DefaultBrushPreset, &str); 3] = [
    (DefaultBrushPreset::Marker, "marker"),
    (DefaultBrushPreset::Spray, "spray"),
    (DefaultBrushPreset::DualTexture, "decoration"),
];
/// A preset's icon: its own where it has one, otherwise its medium for drawing
/// tools and its tool for sculpting, whose sets mix kinds of the same tool.
pub(crate) fn icon(id: u32) -> &'static str {
    PRESET_ICONS.iter().find(|p| p.0 as u32 == id).map_or_else(|| {
        let tool = tool(id);
        if is_sculpt(tool) { tool.command().icon().expect("sculpting tools have icons") } else { group(id).icon() }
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
    pub fn brush_menu(&self, localization: &Localizer) -> Option<crate::ContextMenu> {
        let UiAction::SelectBrush { id } = self.action else { return None };
        Some(brush_menu(id, &self.label, id >= OWN_BRUSH_FIRST, self.changed, localization))
    }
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
pub(crate) fn is_drawing(tool: Tool) -> bool {
    !matches!(tool, Tool::Eraser | Tool::Blend | Tool::Liquify) && !is_retouching(tool)
}

pub(crate) fn is_sculpt(tool: Tool) -> bool {
    matches!(tool, Tool::Blend | Tool::Liquify) || is_retouching(tool)
}

/// Retouching tools paint with pixels from the image rather than a color.
pub(crate) fn is_retouching(tool: Tool) -> bool {
    matches!(tool, Tool::Clone | Tool::Heal | Tool::SpotHeal)
}

pub(crate) fn view(brush: &BrushState, canvas_tool: LayerCanvasTool, memory: &ToolMemory, show_changed: bool, localizer: &Localizer) -> ToolSetView {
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
        return ToolSetView { edit: None,
            groups: vec![item.clone()],
            subtools: vec![item],
        };
    }
    let active = group(brush.base);
    let item = |id: u32, label: Arc<str>| ToolSetItem { enabled: true, disabled_reason: None, tooltip: None,
        label,
        icon: icon(memory.base_id(id)),
        action: UiAction::SelectBrush { id },
        tap_action: None,
        selected: id == brush.preset,
        preview: Some(id),
        changed: show_changed && memory.has_changes(id),
    };
    let mut subtools = PRESETS.iter().filter(|p| p.2 == active).map(|&(preset, label, _)| item(preset as u32, localizer.text(label))).collect();
    memory.place_own(&mut subtools, memory.own_in(active).map(|(id, own)| item(id, Arc::from(own.name.as_str()))));
    ToolSetView { edit: None,
        groups: ToolGroup::ALL
            .into_iter()
            .filter(|g| g.holds(brush.tool))
            .map(|g| ToolSetItem { enabled: true, disabled_reason: None, tooltip: None,
                label: g.localized_label(localizer),
                icon: g.icon(),
                action: UiAction::SelectToolGroup { group: g },
                tap_action: None,
                selected: g == active,
                preview: None,
                changed: false,
            })
            .collect(),
        subtools,
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct OwnBrush {
    pub base: u32,
    pub name: String,
    #[serde(default, deserialize_with = "crate::lenient::map")]
    pub settings: BTreeMap<String, f32>,
    #[serde(default, deserialize_with = "crate::lenient::map", skip_serializing_if = "BTreeMap::is_empty")]
    pub colors: BTreeMap<String, layer_core::color::RgbColor>,
    #[serde(default, deserialize_with = "crate::lenient::map", skip_serializing_if = "BTreeMap::is_empty")]
    pub curves: BTreeMap<crate::PenInput, Vec<[f32; 2]>>,
    #[serde(default, deserialize_with = "crate::lenient::or_default", skip_serializing_if = "Option::is_none")]
    pub tip: Option<crate::SavedBrushTip>,
    #[serde(default, deserialize_with = "crate::lenient::or_default", skip_serializing_if = "Option::is_none")]
    pub texture: Option<crate::SavedBrushTexture>,
    #[serde(default, deserialize_with = "crate::lenient::or_default", skip_serializing_if = "Option::is_none")]
    pub brush_type: Option<crate::BrushType>,
    #[serde(default, deserialize_with = "crate::lenient::or_default", skip_serializing_if = "Option::is_none")]
    pub original: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ToolMemory {
    #[serde(deserialize_with = "crate::lenient::map")]
    tools: BTreeMap<Tool, u32>,
    #[serde(deserialize_with = "crate::lenient::map")]
    groups: BTreeMap<ToolGroup, u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    drawing: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sculpt: Option<u32>,
    #[serde(default, deserialize_with = "crate::lenient::nested_map")]
    pub overrides: BTreeMap<u32, BTreeMap<String, f32>>,
    #[serde(default, deserialize_with = "crate::lenient::nested_map", skip_serializing_if = "BTreeMap::is_empty")]
    pub colors: BTreeMap<u32, BTreeMap<String, layer_core::color::RgbColor>>,
    #[serde(default, deserialize_with = "crate::lenient::nested_map", skip_serializing_if = "BTreeMap::is_empty")]
    pub curves: BTreeMap<u32, BTreeMap<crate::PenInput, Vec<[f32; 2]>>>,
    #[serde(default, deserialize_with = "crate::lenient::map", skip_serializing_if = "BTreeMap::is_empty")]
    pub tips: BTreeMap<u32, crate::SavedBrushTip>,
    #[serde(default, deserialize_with = "crate::lenient::map", skip_serializing_if = "BTreeMap::is_empty")]
    pub textures: BTreeMap<u32, crate::SavedBrushTexture>,
    #[serde(default, deserialize_with = "crate::lenient::map", skip_serializing_if = "BTreeMap::is_empty")]
    pub brush_types: BTreeMap<u32, crate::BrushType>,
    #[serde(default, deserialize_with = "crate::lenient::map", skip_serializing_if = "BTreeMap::is_empty")]
    pub panel: BTreeMap<u32, Vec<String>>,
    #[serde(default, deserialize_with = "crate::lenient::map", skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) brushes: BTreeMap<u32, OwnBrush>,
    #[serde(default, deserialize_with = "crate::lenient::or_default", skip_serializing_if = "Option::is_none")]
    next_brush: Option<u32>,
}
fn overlay_settings(settings: &mut BTreeMap<String, f32>, overrides: &BTreeMap<String, f32>) {
    for key in overrides.keys() {
        if let Some(previous) = crate::tool_settings::supersedes(key) { settings.remove(previous); }
    }
    settings.extend(overrides.iter().map(|(key, &value)| (key.clone(), value)));
}

fn ordered_settings(values: &BTreeMap<String, f32>) -> impl Iterator<Item = (&String, &f32)> {
    let scale = "watercolor_character_scale";
    values.get_key_value(scale).into_iter().chain(values.iter().filter(move |(key, _)| key.as_str() != scale))
}

impl ToolMemory {
    pub(crate) fn command_preset(&self, command: CommandId) -> Option<u32> {
        Some(match command {
            CommandId::DrawingBrush => self.drawing(),
            CommandId::Sculpt => self.sculpt(),
            _ => self.tool(command.paint_tool()?),
        })
    }
    pub(crate) fn command_preset_in(&self, command: CommandId, brush: &BrushState, canvas_tool: LayerCanvasTool) -> Option<u32> {
        let remembered = self.command_preset(command)?;
        let active = canvas_tool == LayerCanvasTool::Paint && match command {
            CommandId::DrawingBrush => is_drawing(brush.tool),
            CommandId::Sculpt => is_sculpt(brush.tool),
            _ => command.paint_tool() == Some(brush.tool),
        };
        Some(if active { brush.preset } else { remembered })
    }
    pub(crate) fn tooltip_label(&self, command: CommandId, label: &str, brush: &BrushState, canvas_tool: LayerCanvasTool, localizer: &Localizer) -> String {
        if command == CommandId::CenterZoomClicks { return localizer.text(MessageId::ZOOM_TOOL_CENTER_ON_CLICK_TOOLTIP).to_string(); }
        let Some(preset) = self.command_preset_in(command, brush, canvas_tool) else { return label.to_string(); };
        let medium = group(self.base_id(preset)).localized_label(localizer);
        if medium.as_ref() == label { label.to_string() } else { format!("{medium} · {label}") }
    }
    pub fn remember(&mut self, id: u32) -> bool {
        let base = self.base_id(id);
        let tool = tool(base);
        let mut changed = self.tools.insert(tool, id) != Some(id);
        changed |= self.groups.insert(group(base), id) != Some(id);
        if is_drawing(tool) { changed |= self.drawing != Some(id); self.drawing = Some(id); }
        if is_sculpt(tool) { changed |= self.sculpt != Some(id); self.sculpt = Some(id); }
        changed
    }
    pub fn set_override(&mut self, id: u32, setting: &str, value: f32, localizer: &Localizer) -> Result<(), String> {
        let defaults = self.type_defaults(id)?;
        let edited = crate::tool_settings::edit(&defaults, setting, value, localizer)?;
        let default = crate::tool_settings::value(&defaults, setting).ok_or("Unknown tool setting")?;
        let values = self.overrides.entry(id).or_default();
        if let Some(superseded) = crate::tool_settings::supersedes(setting) {
            values.remove(superseded);
        }
        if edited == defaults || value == default {
            values.remove(setting);
        } else {
            values.insert(setting.into(), value);
        }
        if values.is_empty() {
            self.overrides.remove(&id);
        }
        Ok(())
    }
    pub(crate) fn has_changes(&self, id: u32) -> bool {
        self.overrides.get(&id).is_some_and(|v| v.keys().any(|k| !crate::tool_settings::is_working_setting(k)))
            || self.colors.get(&id).is_some_and(|v| !v.is_empty())
            || self.curves.get(&id).is_some_and(|v| !v.is_empty())
            || self.tips.contains_key(&id)
            || self.textures.contains_key(&id)
            || self.brush_types.contains_key(&id)
    }
    pub(crate) fn has_any_changes(&self) -> bool {
        self.overrides.values().any(|v| !v.is_empty())
            || self.colors.values().any(|v| !v.is_empty())
            || self.curves.values().any(|v| !v.is_empty())
            || !self.tips.is_empty()
            || !self.textures.is_empty()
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
        removed |= self.textures.remove(&id).is_some();
        removed |= self.brush_types.remove(&id).is_some();
        removed
    }
    pub(crate) fn clear_all_changes(&mut self) {
        self.overrides.clear();
        self.colors.clear();
        self.curves.clear();
        self.tips.clear();
        self.textures.clear();
        self.brush_types.clear();
    }
    fn prune_for_type(&mut self, id: u32, target: &BrushSnapshot) {
        if let Some(values) = self.overrides.get_mut(&id) {
            values.retain(|key, _| crate::tool_settings::supports(target, key));
            if values.is_empty() {
                self.overrides.remove(&id);
            }
        }
        if !target.is_stamp() {
            self.tips.remove(&id);
        }
        if !crate::tool_settings::reads_texture(target) {
            self.textures.remove(&id);
        }
        if !crate::tool_settings::paints_color(target) {
            self.colors.remove(&id);
        }
    }
    pub(crate) fn set_brush_type(&mut self, id: u32, brush_type: crate::BrushType) -> Result<(), String> {
        let base_defaults = self.defaults(id)?;
        let Some(default_type) = crate::BrushType::of(&base_defaults) else {
            return Err("This tool cannot change brush type".into());
        };
        if brush_type == default_type {
            self.brush_types.remove(&id);
        } else {
            self.brush_types.insert(id, brush_type);
        }
        let target = self.type_defaults(id)?;
        self.prune_for_type(id, &target);
        Ok(())
    }
    pub(crate) fn reset_brush_type(&mut self, id: u32) -> Result<bool, String> {
        let removed = self.brush_types.remove(&id).is_some();
        if removed {
            let target = self.defaults(id)?;
            self.prune_for_type(id, &target);
        }
        Ok(removed)
    }
    pub(crate) fn tip_of(&self, id: u32) -> Result<crate::SavedBrushTip, String> {
        if let Some(tip) = self.tips.get(&id) {
            return Ok(tip.clone());
        }
        if let Some(tip) = self.brushes.get(&id).and_then(|own| own.tip.as_ref()) {
            return Ok(tip.clone());
        }
        Ok(crate::SavedBrushTip::from_tip(&self.type_defaults(id)?.tip))
    }
    pub(crate) fn set_tip(&mut self, id: u32, tip: crate::SavedBrushTip) -> Result<(), String> {
        if !tip.is_valid() {
            return Err("Invalid brush tip image".into());
        }
        let defaults = self.type_defaults(id)?;
        if !defaults.is_stamp() {
            return Err("This brush does not support custom tip images".into());
        }
        let default_tip = self
            .brushes
            .get(&id)
            .and_then(|own| own.tip.clone())
            .filter(|_| !self.brush_types.contains_key(&id))
            .unwrap_or_else(|| crate::SavedBrushTip::from_tip(&defaults.tip));
        if tip == default_tip {
            self.tips.remove(&id);
        } else {
            self.tips.insert(id, tip);
        }
        Ok(())
    }
    pub(crate) fn reset_tip(&mut self, id: u32) -> bool {
        self.tips.remove(&id).is_some()
    }
    pub(crate) fn set_texture(&mut self, id: u32, texture: crate::SavedBrushTexture) -> Result<(), String> {
        if !texture.is_valid() {
            return Err("Invalid brush texture image".into());
        }
        let defaults = self.type_defaults(id)?;
        if !crate::tool_settings::reads_texture(&defaults) {
            return Err("This brush does not read texture images".into());
        }
        let default_texture = self
            .brushes
            .get(&id)
            .and_then(|own| own.texture.clone())
            .filter(|_| !self.brush_types.contains_key(&id))
            .unwrap_or_else(|| crate::SavedBrushTexture::from_grain(defaults.grain.as_ref()));
        if texture == default_texture {
            self.textures.remove(&id);
        } else {
            self.textures.insert(id, texture);
        }
        Ok(())
    }
    pub(crate) fn reset_texture(&mut self, id: u32) -> bool {
        self.textures.remove(&id).is_some()
    }
    pub(crate) fn default_curve_points(&self, id: u32, input: crate::PenInput) -> Result<Vec<[f32; 2]>, String> {
        if let Some(points) = self.brushes.get(&id).and_then(|own| own.curves.get(&input)) {
            return Ok(points.clone());
        }
        let defaults = self.type_defaults(id)?;
        Ok(crate::brush_settings::default_curve_points(&defaults, input))
    }
    pub(crate) fn curve_points(&self, id: u32, input: crate::PenInput) -> Result<Vec<[f32; 2]>, String> {
        if let Some(points) = self.curves.get(&id).and_then(|map| map.get(&input)) {
            return Ok(points.clone());
        }
        self.default_curve_points(id, input)
    }
    pub(crate) fn set_curve(&mut self, id: u32, input: crate::PenInput, points: Vec<[f32; 2]>) -> Result<(), String> {
        if !crate::brush_settings::valid_curve_points(&points) {
            return Err("Invalid brush curve points".into());
        }
        let default = self.default_curve_points(id, input)?;
        if crate::brush_settings::same_curve_points(&points, &default) {
            self.reset_curve(id, input);
        } else {
            self.curves.entry(id).or_default().insert(input, points);
        }
        Ok(())
    }
    pub(crate) fn reset_curve(&mut self, id: u32, input: crate::PenInput) -> bool {
        if let Some(curves) = self.curves.get_mut(&id) {
            let had = curves.remove(&input).is_some();
            if curves.is_empty() {
                self.curves.remove(&id);
            }
            had
        } else {
            false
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
            self.colors.entry(id).or_default().insert(setting.into(), color);
        }
        Ok(())
    }
    pub(crate) fn reset_color(&mut self, id: u32, setting: &str) -> Result<bool, String> {
        if setting != "secondary_color" {
            return Err("Unknown brush color setting".into());
        }
        let removed = if let Some(colors) = self.colors.get_mut(&id) {
            let had = colors.remove(setting).is_some();
            if colors.is_empty() {
                self.colors.remove(&id);
            }
            had
        } else {
            false
        };
        Ok(removed)
    }
    pub fn validate(&self) -> Result<(), crate::WorkspaceValidationError> {
        for &id in self.brushes.keys() {
            if id < OWN_BRUSH_FIRST { return Err("Invalid own brush".into()); }
            self.defaults(id)?;
        }
        for (id, includes) in [(self.drawing, is_drawing as fn(Tool) -> bool), (self.sculpt, is_sculpt)] {
            if let Some(id) = id
                && !includes(tool(self.base(id)? as u32)) { return Err("Invalid remembered tool class".into()); }
        }
        for (&tool, &id) in &self.tools {
            if self::tool(self.base(id)? as u32) != tool {
                return Err("Invalid remembered tool".into());
            }
        }
        for (&saved_group, &id) in &self.groups {
            if group(self.base(id)? as u32) != saved_group {
                return Err("Invalid remembered tool group".into());
            }
        }
        for &id in self.overrides.keys().chain(self.colors.keys()).chain(self.curves.keys()).chain(self.tips.keys()).chain(self.textures.keys()).chain(self.brush_types.keys()) {
            self.brush(id)?;
        }
        for &id in self.brush_types.keys() {
            if crate::BrushType::of(&defaults(self.base(id)?)).is_none() {
                return Err("This tool cannot change brush type".into());
            }
        }
        for colors in self.colors.values().chain(self.brushes.values().map(|own| &own.colors)) {
            for (key, color) in colors {
                if key != "secondary_color" {
                    return Err("Unknown brush color setting".into());
                }
                color.validate_working_spaces()?;
            }
        }
        for curves in self.curves.values().chain(self.brushes.values().map(|own| &own.curves)) {
            for points in curves.values() {
                if !crate::brush_settings::valid_curve_points(points) {
                    return Err("Invalid brush curve points".into());
                }
            }
        }
        for tip in self.tips.values().chain(self.brushes.values().filter_map(|own| own.tip.as_ref())) {
            if !tip.is_valid() {
                return Err("Invalid brush tip image".into());
            }
        }
        for texture in self.textures.values().chain(self.brushes.values().filter_map(|own| own.texture.as_ref())) {
            if !texture.is_valid() {
                return Err("Invalid brush texture image".into());
            }
        }
        Ok(())
    }
    fn retain_settings(brush: BrushSnapshot, brush_type: Option<crate::BrushType>, values: &mut BTreeMap<String, f32>) {
        let rebased = brush_type.is_some();
        let mut current = match brush_type {
            Some(target) => crate::brush_settings::rebase_brush_for_type(&brush, target),
            None => brush,
        };
        let mut unreadable = Vec::new();
        for (setting, &value) in ordered_settings(values) {
            let apply = if rebased {
                crate::tool_settings::supports(&current, setting)
            } else {
                crate::tool_settings::reads(&current, setting)
            };
            if apply {
                match crate::tool_settings::edit_value(&current, setting, value) {
                    Ok(next) => current = next,
                    Err(_) => unreadable.push(setting.clone()),
                }
            }
        }
        for key in unreadable { values.remove(&key); }
    }
    pub(crate) fn drop_unreadable(&mut self) {
        for own in self.brushes.values_mut() {
            own.colors.retain(|key, color| key == "secondary_color" && color.validate_working_spaces().is_ok());
            own.curves.retain(|_, points| crate::brush_settings::valid_curve_points(points));
            if own.tip.as_ref().is_some_and(|tip| !tip.is_valid()) {
                own.tip = None;
            }
            if own.texture.as_ref().is_some_and(|texture| !texture.is_valid()) {
                own.texture = None;
            }
            if let Ok(base) = preset(own.base) {
                let base_defaults = defaults(base);
                if crate::BrushType::of(&base_defaults).is_none() {
                    own.brush_type = None;
                }
                Self::retain_settings(base_defaults, own.brush_type, &mut own.settings);
            }
        }
        self.brushes.retain(|&id, own| id >= OWN_BRUSH_FIRST && preset(own.base).is_ok_and(|base| Self::configured(own.base, defaults(base), &own.settings, &own.colors, &own.curves, own.tip.as_ref(), own.texture.as_ref(), own.brush_type, layer_core::color::RgbSpace::Srgb).is_ok()));
        let known_in = |id: &u32, brushes: &BTreeMap<u32, OwnBrush>| preset(*id).is_ok() || brushes.contains_key(id);
        self.brush_types.retain(|id, _| known_in(id, &self.brushes) && preset(self.brushes.get(id).map_or(*id, |own| own.base)).ok().is_some_and(|base| crate::BrushType::of(&defaults(base)).is_some()));
        let mut overrides = std::mem::take(&mut self.overrides);
        overrides.retain(|&id, values| {
            let Ok(base) = self.defaults(id) else { return false };
            Self::retain_settings(base, self.brush_types.get(&id).copied(), values);
            !values.is_empty()
        });
        self.overrides = overrides;
        let brushes = &self.brushes;
        let known = |id: &u32| preset(*id).is_ok() || brushes.contains_key(id);
        for colors in self.colors.values_mut() {
            colors.retain(|key, color| key == "secondary_color" && color.validate_working_spaces().is_ok());
        }
        self.colors.retain(|id, colors| known(id) && !colors.is_empty());
        for curves in self.curves.values_mut() {
            curves.retain(|_, points| crate::brush_settings::valid_curve_points(points));
        }
        self.curves.retain(|id, curves| known(id) && !curves.is_empty());
        self.tips.retain(|id, tip| known(id) && tip.is_valid());
        self.textures.retain(|id, texture| known(id) && texture.is_valid());
        self.panel.retain(|id, _| known(id));
        self.tools.retain(|_, id| known(id));
        self.groups.retain(|_, id| known(id));
        self.drawing = self.drawing.filter(known);
        self.sculpt = self.sculpt.filter(known);
    }
    pub(crate) fn base_id(&self, id: u32) -> u32 {
        self.brushes.get(&id).map_or(id, |own| own.base)
    }
    pub(crate) fn base(&self, id: u32) -> Result<DefaultBrushPreset, String> {
        preset(self.base_id(id))
    }
    pub(crate) fn tool_of(&self, id: u32) -> Option<Tool> {
        self.base(id).ok().map(|base| tool(base as u32))
    }
    pub(crate) fn label(&self, id: u32, localizer: &Localizer) -> Option<Arc<str>> {
        self.brushes.get(&id).map_or_else(|| brush_label_localized(id, localizer), |own| Some(own.name.as_str().into()))
    }
    pub(crate) fn own_in(&self, group: ToolGroup) -> impl Iterator<Item = (u32, &OwnBrush)> {
        self.brushes.iter().filter(move |(_, own)| preset(own.base).is_ok() && self::group(own.base) == group).map(|(&id, own)| (id, own))
    }
    fn name_refusal(&self, id: Option<u32>, group: ToolGroup, name: &str, localizer: &Localizer) -> Option<String> {
        self.name_check_for(id, group, localizer).error(name).map(str::to_owned)
    }
    fn name_check_for(&self, id: Option<u32>, set: ToolGroup, localizer: &Localizer) -> crate::BrushNameCheck {
        let taken = group_presets(set).filter_map(|preset| brush_label_localized(preset, localizer))
            .chain(self.own_in(set).filter(|(other, _)| Some(*other) != id).map(|(_, own)| Arc::from(own.name.as_str())))
            .map(|label| label.to_lowercase())
            .collect();
        let mut args = fluent_bundle::FluentArgs::new();
        args.set("group", set.localized_label(localizer).to_string());
        crate::BrushNameCheck {
            limit: BRUSH_NAME_LIMIT,
            taken,
            missing: localizer.text(MessageId::BRUSH_SETTINGS_NAME_MISSING),
            too_long: localizer.text(MessageId::BRUSH_SETTINGS_NAME_LONG),
            taken_message: Arc::from(localizer.format(MessageId::BRUSH_SETTINGS_NAME_TAKEN, &args)),
        }
    }
    fn free_name(&self, stem: &str, group: ToolGroup, localizer: &Localizer) -> String {
        let short = stem.chars().take(BRUSH_NAME_LIMIT - 8).collect::<String>();
        crate::customization::unused_name(stem, |number| crate::color::numbered_name(localizer, &short, number),
            |name| self.name_refusal(None, group, name, localizer).is_none())
    }
    pub(crate) fn duplicate(&mut self, id: u32, localizer: &Localizer) -> Result<u32, String> {
        let base = self.base(id)? as u32;
        let mut settings = self.brushes.get(&id).map(|own| own.settings.clone()).unwrap_or_default();
        if let Some(overrides) = self.overrides.get(&id) { overlay_settings(&mut settings, overrides); }
        let mut colors = self.brushes.get(&id).map(|own| own.colors.clone()).unwrap_or_default();
        colors.extend(self.colors.get(&id).into_iter().flatten().map(|(setting, &value)| (setting.clone(), value)));
        let mut curves = self.brushes.get(&id).map(|own| own.curves.clone()).unwrap_or_default();
        curves.extend(self.curves.get(&id).into_iter().flatten().map(|(&input, points)| (input, points.clone())));
        let tip = self.tips.get(&id).cloned().or_else(|| self.brushes.get(&id).and_then(|own| own.tip.clone()));
        let texture = self.textures.get(&id).cloned().or_else(|| self.brushes.get(&id).and_then(|own| own.texture.clone()));
        let brush_type = self.brush_types.get(&id).copied().or_else(|| self.brushes.get(&id).and_then(|own| own.brush_type));
        let mut args = fluent_bundle::FluentArgs::new();
        args.set("name", self.label(id, localizer).unwrap_or_default().chars().take(BRUSH_NAME_LIMIT - 5).collect::<String>());
        let stem = localizer.format(MessageId::WORKSPACE_COPY_NAME, &args).chars().take(BRUSH_NAME_LIMIT).collect::<String>();
        let name = self.free_name(&stem, group(base), localizer);
        let after_last = self.brushes.keys().next_back().map_or(Some(OWN_BRUSH_FIRST), |last| last.checked_add(1));
        let copy = after_last.zip(self.next_brush).map_or(after_last, |(after, next)| Some(after.max(next))).ok_or("There is no room for another brush")?;
        self.next_brush = copy.checked_add(1);
        self.brushes.insert(copy, OwnBrush { base, name, settings, colors, curves, tip, texture, brush_type, original: Some(id) });
        if let Some(panel) = self.panel.get(&id).cloned() { self.panel.insert(copy, panel); }
        Ok(copy)
    }
    pub(crate) fn name_check(&self, id: u32, localizer: &Localizer) -> Option<crate::BrushNameCheck> {
        let set = group(self.brushes.get(&id)?.base);
        Some(self.name_check_for(Some(id), set, localizer))
    }
    pub(crate) fn check_name(&self, id: u32, name: &str, localizer: &Localizer) -> Result<(), String> {
        let set = group(self.brushes.get(&id).ok_or("Only your own brushes can be renamed")?.base);
        self.name_refusal(Some(id), set, name.trim(), localizer).map_or(Ok(()), Err)
    }
    pub(crate) fn rename(&mut self, id: u32, name: &str, localizer: &Localizer) -> Result<(), String> {
        self.check_name(id, name, localizer)?;
        self.brushes.entry(id).and_modify(|own| own.name = name.trim().into());
        Ok(())
    }
    pub(crate) fn update_default(&mut self, id: u32) -> Result<(), String> {
        if !self.has_changes(id) {
            return Err("This brush has no changes".into());
        }
        let own = self.brushes.get_mut(&id).ok_or("Only your own brushes can update their default")?;
        if let Some(overrides) = self.overrides.remove(&id) {
            let (working, authoring): (BTreeMap<_, _>, _) = overrides.into_iter()
                .partition(|(key, _)| crate::tool_settings::is_working_setting(key));
            overlay_settings(&mut own.settings, &authoring);
            if !working.is_empty() {
                self.overrides.insert(id, working);
            }
        }
        if let Some(colors) = self.colors.remove(&id) {
            own.colors.extend(colors);
        }
        if let Some(curves) = self.curves.remove(&id) {
            own.curves.extend(curves);
        }
        if let Some(tip) = self.tips.remove(&id) {
            own.tip = Some(tip);
        }
        if let Some(texture) = self.textures.remove(&id) {
            own.texture = Some(texture);
        }
        if let Some(brush_type) = self.brush_types.remove(&id) {
            own.brush_type = Some(brush_type);
        }
        Ok(())
    }
    pub(crate) fn values(&self, id: u32) -> crate::brush_settings::BrushValues {
        crate::brush_settings::BrushValues {
            baseline: self.brushes.get(&id).map(|own| own.settings.clone()),
            baseline_colors: self.brushes.get(&id).map(|own| own.colors.clone()),
            baseline_curves: self.brushes.get(&id).map(|own| own.curves.clone()),
            baseline_tip: self.brushes.get(&id).map(|own| own.tip.clone()),
            baseline_texture: self.brushes.get(&id).map(|own| own.texture.clone()),
            baseline_brush_type: self.brushes.get(&id).map(|own| own.brush_type),
            overrides: self.overrides.get(&id).cloned().unwrap_or_default(),
            colors: self.colors.get(&id).cloned().unwrap_or_default(),
            curves: self.curves.get(&id).cloned().unwrap_or_default(),
            tip: self.tips.get(&id).cloned(),
            texture: self.textures.get(&id).cloned(),
            brush_type: self.brush_types.get(&id).copied(),
        }
    }
    pub(crate) fn set_values(&mut self, id: u32, mut values: crate::brush_settings::BrushValues) {
        values.keep_working_overrides(self.overrides.get(&id));
        if let Some(own) = self.brushes.get_mut(&id) {
            if let Some(baseline) = values.baseline { own.settings = baseline; }
            if let Some(baseline_colors) = values.baseline_colors { own.colors = baseline_colors; }
            if let Some(baseline_curves) = values.baseline_curves { own.curves = baseline_curves; }
            if let Some(baseline_tip) = values.baseline_tip { own.tip = baseline_tip; }
            if let Some(baseline_texture) = values.baseline_texture { own.texture = baseline_texture; }
            if let Some(baseline_brush_type) = values.baseline_brush_type { own.brush_type = baseline_brush_type; }
        }
        if values.overrides.is_empty() { self.overrides.remove(&id); } else { self.overrides.insert(id, values.overrides); }
        if values.colors.is_empty() { self.colors.remove(&id); } else { self.colors.insert(id, values.colors); }
        if values.curves.is_empty() { self.curves.remove(&id); } else { self.curves.insert(id, values.curves); }
        if let Some(tip) = values.tip { self.tips.insert(id, tip); } else { self.tips.remove(&id); }
        if let Some(texture) = values.texture { self.textures.insert(id, texture); } else { self.textures.remove(&id); }
        if let Some(brush_type) = values.brush_type { self.brush_types.insert(id, brush_type); } else { self.brush_types.remove(&id); }
    }
    pub(crate) fn delete(&mut self, id: u32) -> Option<u32> {
        let base = self.brushes.get(&id)?.base;
        self.delete_into(id, base).then_some(base)
    }
    pub(crate) fn delete_into(&mut self, id: u32, into: u32) -> bool {
        if self.brushes.remove(&id).is_none() { return false; }
        self.overrides.remove(&id);
        self.colors.remove(&id);
        self.curves.remove(&id);
        self.tips.remove(&id);
        self.textures.remove(&id);
        self.brush_types.remove(&id);
        self.panel.remove(&id);
        for remembered in self.tools.values_mut().chain(self.groups.values_mut()).chain(self.drawing.iter_mut()).chain(self.sculpt.iter_mut()) {
            if *remembered == id { *remembered = into; }
        }
        true
    }
    pub(crate) fn place_own(&self, items: &mut Vec<ToolSetItem>, own: impl IntoIterator<Item = ToolSetItem>) {
        let mut own = own.into_iter().filter_map(|item| match item.action { UiAction::SelectBrush { id } => Some((id, item)), _ => None }).collect::<Vec<_>>();
        own.sort_by_key(|(id, _)| *id);
        for (id, item) in own {
            let at = self.brushes.get(&id).and_then(|own| own.original)
                .and_then(|original| items.iter().position(|placed| placed.action == UiAction::SelectBrush { id: original }))
                .map_or(items.len(), |index| index + 1);
            items.insert(at, item);
        }
    }
    pub(crate) fn restore(&mut self, id: u32, before: &Self, localizer: &Localizer) -> Result<(), String> {
        let mut own = before.brushes.get(&id).filter(|_| !self.brushes.contains_key(&id)).ok_or("This brush can't be restored")?.clone();
        own.name = self.free_name(&own.name, group(own.base), localizer);
        self.brushes.insert(id, own);
        if let Some(values) = before.overrides.get(&id) { self.overrides.insert(id, values.clone()); }
        if let Some(colors) = before.colors.get(&id) { self.colors.insert(id, colors.clone()); }
        if let Some(curves) = before.curves.get(&id) { self.curves.insert(id, curves.clone()); }
        if let Some(tip) = before.tips.get(&id) { self.tips.insert(id, tip.clone()); }
        if let Some(texture) = before.textures.get(&id) { self.textures.insert(id, texture.clone()); }
        if let Some(brush_type) = before.brush_types.get(&id) { self.brush_types.insert(id, *brush_type); }
        if let Some(panel) = before.panel.get(&id) { self.panel.insert(id, panel.clone()); }
        for (&tool, _) in before.tools.iter().filter(|(_, remembered)| **remembered == id) { self.tools.insert(tool, id); }
        for (&group, _) in before.groups.iter().filter(|(_, remembered)| **remembered == id) { self.groups.insert(group, id); }
        if before.drawing == Some(id) { self.drawing = Some(id); }
        if before.sculpt == Some(id) { self.sculpt = Some(id); }
        Ok(())
    }
    pub fn tool(&self, tool: Tool) -> u32 {
        self.tools
            .get(&tool)
            .copied()
            .unwrap_or_else(|| tool.default_preset())
    }
    pub(crate) fn drawing(&self) -> u32 {
        self.drawing.unwrap_or_else(|| self.tool(Tool::Pencil))
    }
    pub(crate) fn sculpt(&self) -> u32 {
        self.sculpt.unwrap_or_else(|| self.tool(Tool::Blend))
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
        let saved_secondary = self.colors.get(&id).and_then(|c| c.get("secondary_color"))
            .or_else(|| self.brushes.get(&id).and_then(|own| own.colors.get("secondary_color")));
        if let Some(color) = saved_secondary {
            brush.color_dynamics.secondary_color_rgba_linear = color.linear_in(space)?;
        }
        Ok(brush)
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
        self.own_defaults(id, space, false)
    }
    fn own_defaults(&self, id: u32, space: layer_core::color::RgbSpace, replace_character: bool) -> Result<BrushSnapshot, String> {
        let mut base = defaults(self.base(id)?);
        let transform = layer_core::color::RgbSpace::Srgb.linear_transform(space);
        for color in [&mut base.color_rgba_linear, &mut base.color_dynamics.secondary_color_rgba_linear] {
            let rgb = layer_core::color::rgb::apply(transform, [color[0] as f64, color[1] as f64, color[2] as f64]);
            color[..3].copy_from_slice(&rgb.map(|v| v as f32));
        }
        let base_id = self.base_id(id);
        match self.brushes.get(&id) {
            Some(own) => {
                let mut remaining;
                let settings = if replace_character && (own.settings.contains_key("watercolor_character") || own.settings.contains_key("watercolor_character_scale")) {
                    remaining = own.settings.clone();
                    remaining.remove("watercolor_character");
                    remaining.remove("watercolor_character_scale");
                    &remaining
                } else { &own.settings };
                Self::configured(base_id, base, settings, &own.colors, &own.curves, own.tip.as_ref(), own.texture.as_ref(), own.brush_type, space)
            }
            None => Ok(base),
        }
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
        let replace_character = self.overrides.get(&id).is_some_and(|values| values.contains_key("watercolor_character_scale"));
        let defaults = self.own_defaults(id, layer_core::color::RgbSpace::Srgb, replace_character)?;
        let empty_overrides = BTreeMap::new();
        let empty_colors = BTreeMap::new();
        let empty_curves = BTreeMap::new();
        let values = self.overrides.get(&id).unwrap_or(&empty_overrides);
        let colors = self.colors.get(&id).unwrap_or(&empty_colors);
        let curves = self.curves.get(&id).unwrap_or(&empty_curves);
        let tip = self.tips.get(&id);
        let texture = self.textures.get(&id);
        let brush_type = self.brush_types.get(&id).copied();
        if values.is_empty() && colors.is_empty() && curves.is_empty() && tip.is_none() && texture.is_none() && brush_type.is_none() {
            Ok(defaults)
        } else {
            Self::configured(self.base_id(id), defaults, values, colors, curves, tip, texture, brush_type, layer_core::color::RgbSpace::Srgb)
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn configured(
        base_id: u32,
        brush: BrushSnapshot,
        values: &BTreeMap<String, f32>,
        colors: &BTreeMap<String, layer_core::color::RgbColor>,
        curves: &BTreeMap<crate::PenInput, Vec<[f32; 2]>>,
        tip: Option<&crate::SavedBrushTip>,
        texture: Option<&crate::SavedBrushTexture>,
        brush_type: Option<crate::BrushType>,
        space: layer_core::color::RgbSpace,
    ) -> Result<BrushSnapshot, String> {
        let rebased = brush_type.is_some();
        let brush = match brush_type {
            Some(target) => crate::brush_settings::rebase_brush_for_type(&brush, target),
            None => brush,
        };
        let mut brush = ordered_settings(values).try_fold(brush, |brush, (setting, &value)| {
            let apply = if rebased {
                crate::tool_settings::supports(&brush, setting)
            } else {
                crate::tool_settings::reads(&brush, setting)
            };
            if apply {
                crate::tool_settings::edit_value(&brush, setting, value).map_err(crate::WorkspaceValidationError::diagnostic)
            } else {
                Ok(brush)
            }
        })?;
        if let Some(color) = colors.get("secondary_color")
            && crate::tool_settings::paints_color_for(base_id, &brush)
        {
            brush.color_dynamics.secondary_color_rgba_linear = color.linear_in(space)?;
        }
        if let Some(saved_tip) = tip
            && brush.is_stamp()
            && saved_tip.is_valid()
        {
            brush.tip = saved_tip.to_brush_tip();
        }
        if let Some(saved_texture) = texture
            && crate::tool_settings::reads_texture(&brush)
            && saved_texture.is_valid()
            && let Some(grain) = &mut brush.grain
        {
            grain.texture = saved_texture.to_asset_id();
        }
        if !curves.is_empty() && !brush.mappings.is_empty() {
            let mut mappings = brush.mappings.to_vec();
            for mapping in &mut mappings {
                let input = crate::PenInput::of(mapping.sensor);
                if let Some(points) = curves.get(&input) {
                    mapping.curve = crate::brush_settings::compile_brush_curve(points);
                }
            }
            brush.mappings = mappings.into();
        }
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
        assert_eq!(icons.len(), ToolGroup::ALL.len(), "Different media must remain distinguishable");
        for category in &catalog.brush_categories {
            assert!(crate::icon_ships(category.icon));
            for choice in &category.brushes {
                let brush = BrushState { preset: choice.id, base: choice.id, tool: tool(choice.id), diameter: 10., opacity: 1., color: [0., 0., 0., 1.] };
                let view = view(&brush, LayerCanvasTool::Paint, &ToolMemory::default(), false, &Localizer::shared(UiLanguage::English));
                let selected = view.groups.iter().find(|g| g.selected).unwrap();
                assert_eq!((&selected.label, selected.icon), (&category.label, category.icon));
                assert_eq!(view.subtools.iter().find(|b| b.selected).unwrap().icon, choice.icon);
                assert_eq!(crate::customization::canonical_tool_choice(ToolbarControl::Brush { id: choice.id }).icon, choice.icon);
            }
        }
    }

    #[test]
    fn non_painting_modes_have_distinct_packaged_icons() {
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
            let view = view(&brush, tool, &ToolMemory::default(), false, &Localizer::shared(UiLanguage::English));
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
        assert_eq!(PRESETS.len(), 75);
        assert_eq!(ToolGroup::ALL.len(), 13);
        let mut ids = std::collections::BTreeSet::new();
        for &(preset, _, group) in PRESETS {
            assert!(ids.insert(preset as u32));
            assert!(group.holds(tool(preset as u32)));
        }
        for group in ToolGroup::ALL {
            assert!(ids.contains(&group.default_preset()));
        }
        for tool in Tool::ALL {
            assert_eq!(self::tool(tool.default_preset()), tool);
        }
        let expected_ids = [20, 71, 67, 21, 70, 68, 76, 73, 69, 75, 72, 74];
        let actual_ids: Vec<u32> = group_presets(ToolGroup::Watercolor).collect();
        assert_eq!(actual_ids, expected_ids);
        let english = Localizer::shared(UiLanguage::English);
        let actual_labels: Vec<String> = actual_ids.iter().map(|&id| brush_label_localized(id, &english).unwrap().to_string()).collect();
        assert_eq!(
            actual_labels,
            [
                "Round Wash",
                "Broad Wash",
                "Detail Round",
                "Wet-in-Wet Round",
                "Flat Wash",
                "Glaze",
                "Dry Brush",
                "Rigger",
                "Clear Water",
                "Lifting Brush",
                "Filbert",
                "Charger",
            ]
        );
        assert_eq!(ToolGroup::Watercolor.default_preset(), DefaultBrushPreset::WatercolorWash as u32);
    }
}
