use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use layer_core::tip_masks;
use serde::{Deserialize, Serialize};

use crate::localization::FluentArgs;
use crate::paper_library::BrushAssetKind;
use crate::tool_settings::{self, ChoiceSetting};
use crate::{BrushSettingsAction, Localizer, MessageId, UiAction};

pub(crate) const RECENT_PICTURES: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushPictureLibrary { Tip, SecondTip, Texture, SecondTexture }

impl BrushPictureLibrary {
    pub const ALL: [Self; 4] = [Self::Tip, Self::SecondTip, Self::Texture, Self::SecondTexture];

    pub fn texture(target: crate::TipTarget) -> Self {
        match target { crate::TipTarget::Primary => Self::Texture, crate::TipTarget::Second => Self::SecondTexture }
    }

    pub fn is_texture(self) -> bool { matches!(self, Self::Texture | Self::SecondTexture) }

    pub(crate) fn kind(self) -> BrushAssetKind {
        if self.is_texture() { BrushAssetKind::Texture } else { BrushAssetKind::Tip }
    }

    pub fn section(self) -> crate::BrushSettingsSection {
        match self {
            Self::Tip => crate::BrushSettingsSection::Tip,
            Self::SecondTip | Self::SecondTexture => crate::BrushSettingsSection::SecondTip,
            Self::Texture => crate::BrushSettingsSection::Texture,
        }
    }

    fn all_label(self) -> MessageId {
        if self.is_texture() { MessageId::BRUSH_SETTINGS_ALL_TEXTURES } else { MessageId::BRUSH_SETTINGS_ALL_TIPS }
    }
}

impl From<crate::TipTarget> for BrushPictureLibrary {
    fn from(target: crate::TipTarget) -> Self {
        match target { crate::TipTarget::Primary => Self::Tip, crate::TipTarget::Second => Self::SecondTip }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushPictureGroup { Pencil, Marker, Ink, Spray, Paint, Sponge, Paper, Cloth, Wall, Plants, Brushes, Imported }

impl BrushPictureGroup {
    const ALL: [Self; 12] = [Self::Pencil, Self::Marker, Self::Ink, Self::Spray, Self::Paint, Self::Sponge,
        Self::Paper, Self::Cloth, Self::Wall, Self::Plants, Self::Brushes, Self::Imported];

    fn label(self) -> MessageId {
        match self {
            Self::Pencil => MessageId::TOOL_GROUP_PENCIL,
            Self::Marker => MessageId::TOOL_GROUP_MARKER,
            Self::Ink => MessageId::TOOL_GROUP_INK,
            Self::Spray => MessageId::BRUSH_PRESET_SPRAY,
            Self::Paint => MessageId::TOOL_GROUP_PAINT,
            Self::Sponge => MessageId::BRUSH_SETTINGS_PICTURES_SPONGE,
            Self::Paper => MessageId::RESOURCES_FILTER_PAPER,
            Self::Cloth => MessageId::BRUSH_SETTINGS_PICTURES_CLOTH,
            Self::Wall => MessageId::BRUSH_SETTINGS_PICTURES_WALL,
            Self::Plants => MessageId::BRUSH_SETTINGS_PICTURES_PLANTS,
            Self::Brushes => MessageId::BRUSH_LIBRARY_TITLE,
            Self::Imported => MessageId::BRUSH_SETTINGS_PICTURES_IMPORTED,
        }
    }

    pub(crate) fn of_tip(family: MessageId) -> Self {
        use MessageId as M;
        match family {
            M::BRUSH_SETTINGS_TIP_SPLIT_LEAD | M::BRUSH_SETTINGS_TIP_SOOT | M::BRUSH_SETTINGS_TIP_POWDER_CAKE | M::BRUSH_SETTINGS_TIP_WAX_STICK
            | M::BRUSH_PRESET_SKETCHER | M::BRUSH_PRESET_SMOKY | M::BRUSH_PRESET_OIL_STICK | M::BRUSH_PRESET_CHARCOAL_DUST
            | M::BRUSH_PRESET_DRAGGED_CHARCOAL | M::BRUSH_PRESET_PASTEL_STIPPLE => Self::Pencil,
            M::BRUSH_SETTINGS_TIP_CHISEL_FELT | M::BRUSH_SETTINGS_TIP_BULLET_FELT | M::BRUSH_SETTINGS_TIP_PAINT_FELT
            | M::BRUSH_PRESET_CHISEL | M::BRUSH_PRESET_BULLET_TIP | M::BRUSH_PRESET_PAINT_MARKER => Self::Marker,
            M::BRUSH_SETTINGS_TIP_INK_HAIRS | M::BRUSH_PRESET_INK_SPLASH | M::BRUSH_PRESET_SUMI | M::BRUSH_PRESET_FLYING_WHITE | M::BRUSH_PRESET_WET_SUMI
            | M::BRUSH_PRESET_SPLIT_EDGE_SUMI | M::BRUSH_PRESET_GRAINY_SUMI | M::BRUSH_PRESET_SPLINTER_SUMI | M::BRUSH_PRESET_SPLAYED_SUMI
            | M::BRUSH_PRESET_FADING_WASH | M::BRUSH_PRESET_SPLIT_LINER | M::BRUSH_PRESET_BANDED_INK => Self::Ink,
            M::BRUSH_SETTINGS_TIP_SPLATTER | M::BRUSH_SETTINGS_TIP_SCATTERED_DOTS | M::BRUSH_SETTINGS_TIP_SPRAY_MIST | M::BRUSH_SETTINGS_TIP_PAINT_DROPS
            | M::BRUSH_PRESET_SPRAY_CAN | M::BRUSH_PRESET_HEAVY_SPLASH | M::BRUSH_PRESET_FLICKS_FLECKS | M::BRUSH_PRESET_TOOTHBRUSH_SPRAY
            | M::BRUSH_PRESET_MISTY_GRAIN | M::BRUSH_PRESET_SPATTER | M::BRUSH_PRESET_SPRAY => Self::Spray,
            M::BRUSH_SETTINGS_TIP_ROUGH_BLOB | M::BRUSH_SETTINGS_TIP_NARROW_ELLIPSE | M::BRUSH_SETTINGS_TIP_SCUMBLE_RAG
            | M::BRUSH_SETTINGS_TIP_CLOTH_PAD | M::BRUSH_PRESET_SEA_SPONGE | M::BRUSH_PRESET_TEXTURED_SMEAR | M::BRUSH_PRESET_KNEADED_ERASER
            | M::BRUSH_PRESET_CHAMOIS | M::BRUSH_PRESET_SCRAPE | M::BRUSH_PRESET_TORN_PAPER | M::BRUSH_PRESET_PAPER_TOWEL => Self::Sponge,
            M::BRUSH_SETTINGS_TIP_LEAF => Self::Plants,
            _ => Self::Paint,
        }
    }

    pub(crate) fn of_paper(id: &str) -> Self {
        match id {
            "canvas" | "linen" | "canvas_paper" | "rough_linen" | "burlap" => Self::Cloth,
            "gesso_panel" | "gesso_across" | "gesso_down" | "brushed_gesso" | "rough_gesso_across" | "rough_gesso_down" | "chalkboard" | "concrete"
            | "sand" | "asphalt" | "weathered_wood" | "cracked_earth" => Self::Wall,
            "papyrus" | "reeds_across" | "reeds_down" | "leaf" => Self::Plants,
            _ => Self::Paper,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushPictureTile {
    pub id: Arc<str>,
    pub preview_key: Arc<str>,
    pub preview_side: u32,
    pub colored: bool,
    pub label: Arc<str>,
    pub tooltip: Arc<str>,
    pub icon: Option<&'static str>,
    pub badge: Option<&'static str>,
    pub group: Option<BrushPictureGroup>,
    pub selected: bool,
    pub order_index: Option<usize>,
    pub enabled: bool,
    pub imported: bool,
    pub action: UiAction,
}

impl BrushPictureTile {
    pub(crate) fn new(id: Arc<str>, label: Arc<str>, group: Option<BrushPictureGroup>, action: UiAction) -> Self {
        Self {
            preview_side: tip_masks::TIP_PREVIEW_SIZE, preview_key: id.clone(), colored: false, tooltip: label.clone(), icon: None, badge: None, selected: false, order_index: None, enabled: true,
            imported: group == Some(BrushPictureGroup::Imported), id, label, group, action,
        }
    }

    pub(crate) fn none(selected: bool, label: Arc<str>, action: UiAction) -> Self {
        Self { icon: Some("layer-none-symbolic"), selected, ..Self::new(Arc::from(crate::brush_settings::NO_TEXTURE), label, None, action) }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushPictureImport {
    pub label: Arc<str>,
    pub action: UiAction,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushPictureGroupView {
    pub label: Arc<str>,
    pub selected: bool,
    pub action: UiAction,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushPicturesView {
    pub library: BrushPictureLibrary,
    pub name: Arc<str>,
    pub note: Arc<str>,
    pub open: bool,
    pub toggle_label: Arc<str>,
    pub toggle: UiAction,
    pub groups: Vec<BrushPictureGroupView>,
    pub tiles: Vec<BrushPictureTile>,
    pub shown: Vec<usize>,
    pub import: BrushPictureImport,
}

impl BrushPicturesView {
    pub const CLOSED_PICTURES: usize = 22;

    pub const fn closed_rows(phone: bool) -> usize {
        if phone { 1 } else { 2 }
    }

    pub const fn closed_max_cols(phone: bool) -> usize {
        Self::CLOSED_PICTURES / Self::closed_rows(phone)
    }

    pub fn shown_tile(&self, position: usize) -> Option<&BrushPictureTile> {
        self.tiles.get(*self.shown.get(position)?)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct BrushPictures {
    pub open: Option<BrushPictureLibrary>,
    pub group: Option<BrushPictureGroup>,
    pub lead: BTreeMap<BrushPictureLibrary, Vec<String>>,
}

impl BrushPictures {
    pub(crate) fn toggle(&mut self, library: BrushPictureLibrary) {
        *self = Self { open: (self.open != Some(library)).then_some(library), ..Self::default() };
    }

    pub(crate) fn settle(&mut self, library: BrushPictureLibrary, chosen: &[String], own: &[String], recent: &[String]) {
        let open = self.open == Some(library);
        self.lead.entry(library).or_insert_with(|| {
            let mut lead: Vec<String> = Vec::new();
            let used = used();
            let paper = crate::DOCUMENT_PAPER_TEXTURE.to_owned();
            let (front, popular) = if library.is_texture() { (own.iter().chain([&paper]).collect(), &used.textures) } else { (Vec::new(), &used.tips) };
            let rest = own.iter().chain(recent).chain(popular).filter(|_| !open);
            for id in chosen.iter().chain(front).chain(rest) {
                if !lead.contains(id) { lead.push(id.clone()); }
            }
            lead
        });
    }

    pub(crate) fn closed_keep(&self, library: BrushPictureLibrary, has_none: bool) -> Option<&[String]> {
        if self.open == Some(library) { return None; }
        let limit = BrushPicturesView::CLOSED_PICTURES.saturating_sub(usize::from(has_none));
        let lead = self.lead.get(&library)?;
        let extra = usize::from(has_none && lead.iter().take(limit).any(|id| id == crate::brush_settings::NO_TEXTURE));
        (lead.len() >= limit + extra).then(|| &lead[..limit + extra])
    }

    pub(crate) fn view(&self, library: BrushPictureLibrary, tiles: Vec<BrushPictureTile>, [name, note]: [Arc<str>; 2], import: (MessageId, BrushSettingsAction), localizer: &Localizer) -> Box<BrushPicturesView> {
        let open = self.open == Some(library);
        let group = self.group.filter(|_| open);
        let lead = self.lead.get(&library).map_or(&[][..], Vec::as_slice);
        let mut shown: Vec<usize> = tiles.iter().position(|tile| tile.group.is_none()).into_iter().collect();
        shown.extend(lead.iter().filter_map(|id| tiles.iter().position(|tile| *tile.id == **id && tile.group.is_some())));
        let led = shown.len();
        shown.extend((0..tiles.len()).filter(|index| !shown.contains(index)).collect::<Vec<_>>());
        shown[led..].sort_by_key(|&index| tiles[index].group);
        shown.retain(|&index| group.is_none() || tiles[index].group.is_none() || tiles[index].group == group);
        let action = |action| UiAction::BrushSettings { action };
        let chip = |label, chosen: Option<BrushPictureGroup>| BrushPictureGroupView {
            label: localizer.text(label), selected: chosen == group, action: action(BrushSettingsAction::PictureGroup { group: chosen }),
        };
        Box::new(BrushPicturesView {
            library, name, note, open, shown,
            import: BrushPictureImport { label: localizer.text(import.0), action: action(import.1) },
            toggle_label: localizer.text(if open { MessageId::BRUSH_SETTINGS_CLOSE_LIBRARY } else { library.all_label() }),
            toggle: action(BrushSettingsAction::Pictures { library }),
            groups: if open {
                std::iter::once(chip(MessageId::BRUSH_SETTINGS_PICTURES_ALL, None))
                    .chain(BrushPictureGroup::ALL.into_iter().filter(|group| tiles.iter().any(|tile| tile.group == Some(*group))).map(|group| chip(group.label(), Some(group))))
                    .collect()
            } else {
                Vec::new()
            },
            tiles,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct OwnTexture {
    pub asset: &'static str,
    pub brush: MessageId,
    pub number: Option<usize>,
    pub menu_values: [u8; 2],
}

impl OwnTexture {
    pub(crate) fn menus(target: crate::TipTarget) -> [&'static ChoiceSetting; 2] {
        let ids = match target {
            crate::TipTarget::Primary => ["grain_placement", "grain_mode"],
            crate::TipTarget::Second => ["second_grain_placement", "second_grain_mode"],
        };
        ids.map(|id| tool_settings::choice(id).expect("the texture menus are choices"))
    }

    pub(crate) fn label(&self, localizer: &Localizer) -> Arc<str> {
        let Some(number) = self.number else { return localizer.text(self.brush) };
        let mut args = FluentArgs::new();
        args.set("name", localizer.text(self.brush).to_string());
        args.set("number", number);
        localizer.format(MessageId::BRUSH_SETTINGS_TIP_NUMBERED, &args).into()
    }
}

struct Used { tips: Vec<String>, textures: Vec<String>, own: Vec<OwnTexture> }

fn used() -> &'static Used {
    static USED: OnceLock<Used> = OnceLock::new();
    USED.get_or_init(|| {
        let mut families: BTreeMap<MessageId, (usize, BTreeMap<&str, usize>)> = BTreeMap::new();
        let mut textures: BTreeMap<String, usize> = BTreeMap::new();
        let mut own: Vec<OwnTexture> = Vec::new();
        for (brush, label) in crate::tools::stamp_brushes() {
            let second = brush.second_brush.as_ref().map(|second| &*second.brush);
            let mut held: Vec<MessageId> = Vec::new();
            for part in std::iter::once(&brush).chain(second) {
                for asset in part.tip.assets() {
                    let Some(&(id, family)) = crate::brush_settings::BUILTIN_TIP_CATALOG.iter().find(|(id, _)| *id == &*asset.0) else { continue };
                    let (brushes, images) = families.entry(family).or_default();
                    *images.entry(id).or_default() += 1;
                    if !held.contains(&family) { held.push(family); *brushes += 1; }
                }
                let Some(grain) = &part.grain else { continue };
                let id = grain.texture.as_ref().map_or(crate::DOCUMENT_PAPER_TEXTURE, |asset| &asset.0);
                *textures.entry(id.into()).or_default() += 1;
                if let Some(asset) = tip_masks::builtin_stroke_textures().find(|asset| *asset == id)
                    && own.iter().all(|texture| texture.asset != asset)
                {
                    own.push(OwnTexture { asset, brush: label, number: None, menu_values: OwnTexture::menus(crate::TipTarget::Primary).map(|menu| menu.value(part)) });
                }
            }
        }
        for index in 0..own.len() {
            let same = |texture: &OwnTexture| texture.brush == own[index].brush;
            let before = own[..=index].iter().filter(|texture| same(texture)).count();
            if own.iter().filter(|texture| same(texture)).count() > 1 { own[index].number = Some(before); }
        }
        let mut tips: Vec<_> = families.into_values().map(|(brushes, images)| {
            let image = images.into_iter().fold(("", 0), |best, next| if next.1 > best.1 { next } else { best }).0;
            (std::cmp::Reverse(brushes), crate::brush_settings::BUILTIN_TIP_CATALOG.iter().position(|(id, _)| *id == image), image.to_owned())
        }).collect();
        tips.sort();
        let mut textures: Vec<_> = textures.into_iter().map(|(id, brushes)| (std::cmp::Reverse(brushes), id)).collect();
        textures.sort();
        Used { tips: tips.into_iter().map(|(.., id)| id).collect(), textures: textures.into_iter().map(|(_, id)| id).collect(), own }
    })
}

pub(crate) fn own_textures() -> &'static [OwnTexture] { &used().own }

pub(crate) fn own_texture(asset: &str) -> Option<&'static OwnTexture> { own_textures().iter().find(|texture| texture.asset == asset) }
