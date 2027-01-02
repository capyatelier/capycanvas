use crate::*;
use crate::shortcut_page::{PencilAction, resolve_pencil_gesture, trigger_owner_label, triggers};
use crate::shortcuts::pencil_gesture_for_trigger;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

pub const STARTER_QUICK_MENU_ID: u32 = 1;
pub const COLOR_QUICK_MENU_ID: u32 = 0x4000_0001;
pub const LAYERS_QUICK_MENU_ID: u32 = 0x4000_0002;
pub const STARTER_QUICK_MENU_TOOLBAR_ID: u32 = 1;
pub const STARTER_TOOLS_TOOLBAR_ID: u32 = 2;
pub const QUICK_MENU_ACTION_PREFIX: &str = "quick_menu.";
pub const MAX_QUICK_MENUS: usize = 32;
pub const MAX_QUICK_MENU_TABS: usize = 16;
pub const QUICK_MENU_TAB_GROUP_BASE: u32 = 0x8000_0000;

pub(crate) fn is_valid_quick_menu_id(id: u32) -> bool {
    id > 0 && id < QUICK_MENU_TAB_GROUP_BASE
}

pub(crate) fn alloc_quick_menu_id(used: &HashSet<u32>, start: u32) -> Result<u32, String> {
    (start.max(1)..QUICK_MENU_TAB_GROUP_BASE)
        .find(|id| !used.contains(id))
        .ok_or_else(|| "Quick menu ID space exhausted".into())
}

pub fn quick_menu_tab_group(menu: u32) -> u32 {
    QUICK_MENU_TAB_GROUP_BASE | menu
}

pub fn quick_menu_id_from_tab_group(group: u32) -> Option<u32> {
    (group & QUICK_MENU_TAB_GROUP_BASE != 0).then_some(group & !QUICK_MENU_TAB_GROUP_BASE).filter(|&id| id > 0)
}

pub fn quick_menu_action_id(menu: u32) -> String {
    format!("{QUICK_MENU_ACTION_PREFIX}{menu}")
}

pub fn parse_quick_menu_action_id(id: &str) -> Option<u32> {
    id.strip_prefix(QUICK_MENU_ACTION_PREFIX)?.parse().ok().filter(|&id| id > 0)
}

pub(crate) fn clean_quick_menu_toolbar_name(name: &str) -> Option<String> {
    let trimmed = name.trim();
    (!trimmed.is_empty() && trimmed.chars().count() <= 64 && !trimmed.chars().any(char::is_control))
        .then(|| trimmed.to_owned())
}

pub(crate) fn clean_quick_menu_tab_size(size: Option<[f32; 2]>) -> Option<[f32; 2]> {
    size.filter(|[w, h]| w.is_finite() && h.is_finite() && *w >= 64. && *h >= 64.)
}

fn place_quick_menu_opener(
    list: &mut Vec<QuickMenuOpener>,
    item: QuickMenuOpener,
    replacing: Option<&QuickMenuOpener>,
) -> bool {
    if list.contains(&item) {
        return false;
    }
    if let Some(old) = replacing
        && let Some(pos) = list.iter().position(|o| o == old)
    {
        list[pos] = item;
    } else {
        list.push(item);
    }
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum QuickMenuTabKey {
    Panel { panel: Panel },
    Toolbar { id: u32 },
}

impl QuickMenuTabKey {
    pub fn is_valid(self) -> bool {
        match self {
            Self::Panel { panel } => panel.kind() == PanelKind::Content,
            Self::Toolbar { id } => is_valid_quick_menu_id(id),
        }
    }

    pub fn panel(self) -> Panel {
        match self {
            Self::Panel { panel } => panel,
            Self::Toolbar { id } => Panel::QuickMenuToolbar(id),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum QuickMenuOpener {
    Key { chord: KeyChord },
    RightClick,
    Gesture { trigger: String },
}

impl QuickMenuOpener {
    pub(crate) fn is_pencil(&self) -> bool {
        matches!(self, Self::Gesture { trigger } if pencil_gesture_for_trigger(trigger).is_some())
    }

    pub fn can_hold(&self) -> bool {
        match self {
            Self::Key { chord } => chord.validate_for(false).is_ok(),
            Self::RightClick => false,
            Self::Gesture { trigger } => crate::GESTURE_TRIGGERS.iter().any(|t| t.id == trigger && t.held),
        }
    }

    pub fn is_valid(&self) -> bool {
        match self {
            Self::Key { chord } => chord.validate_for(false).is_ok(),
            Self::RightClick => true,
            Self::Gesture { trigger } => crate::GESTURE_TRIGGERS.iter().any(|t| t.id == trigger),
        }
    }

    pub fn key_parts(&self, platform: Platform, l: &Localizer) -> Vec<String> {
        match self {
            Self::Key { chord } => chord.localized_label_parts(platform, l),
            Self::RightClick | Self::Gesture { .. } => Vec::new(),
        }
    }

    pub fn localized_label(&self, platform: Platform, l: &Localizer) -> String {
        match self {
            Self::Key { chord } => chord.localized_label(platform, l),
            Self::RightClick => l.text(MessageId::SHORTCUT_RIGHT_MOUSE_BUTTON).to_string(),
            Self::Gesture { trigger } => crate::GESTURE_TRIGGERS
                .iter()
                .find(|t| t.id == trigger)
                .map(|t| t.localized_label(l))
                .unwrap_or_else(|| trigger.clone()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuickMenuBuiltinName {
    Essentials,
    Tools,
    Commands,
    NewToolbar,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum QuickMenuToolbarName {
    Builtin { builtin: QuickMenuBuiltinName },
    Custom(String),
}

impl Default for QuickMenuToolbarName {
    fn default() -> Self { Self::Builtin { builtin: QuickMenuBuiltinName::NewToolbar } }
}

impl QuickMenuToolbarName {
    fn title(&self, l: &Localizer) -> String {
        match self {
            Self::Custom(name) => name.clone(),
            Self::Builtin { builtin } => l.text(match builtin {
                QuickMenuBuiltinName::Essentials => MessageId::QUICK_MENU_STARTER_NAME,
                QuickMenuBuiltinName::Tools => MessageId::WORKSPACE_PANEL_TOOLBAR,
                QuickMenuBuiltinName::Commands => MessageId::WORKSPACE_PANEL_COMMANDS,
                QuickMenuBuiltinName::NewToolbar => MessageId::QUICK_MENU_NEW_TOOLBAR,
            }).to_string(),
        }
    }

    pub(crate) fn of_toolbar(config: &PanelConfig) -> Self {
        match (config.custom_name(), config.id) {
            (Some(name), _) => name.into(),
            (None, Panel::Toolbar) => Self::Builtin { builtin: QuickMenuBuiltinName::Tools },
            (None, Panel::Commands) => Self::Builtin { builtin: QuickMenuBuiltinName::Commands },
            (None, _) => Self::default(),
        }
    }
}

impl From<&str> for QuickMenuToolbarName {
    fn from(name: &str) -> Self { Self::Custom(name.into()) }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum QuickMenuTabContent {
    Panel {
        panel: Panel,
    },
    Toolbar {
        id: u32,
        #[serde(default, deserialize_with = "crate::lenient::or_default")]
        name: QuickMenuToolbarName,
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::lenient::or_default")]
        icon: Option<String>,
        #[serde(default, deserialize_with = "crate::lenient::or_default")]
        tile_style: TileStyle,
        #[serde(default, deserialize_with = "crate::lenient::vec")]
        tiles: Vec<ToolbarTile>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QuickMenuTab {
    #[serde(flatten)]
    pub content: QuickMenuTabContent,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::lenient::or_default")]
    pub size: Option<[f32; 2]>,
}

impl QuickMenuTab {
    fn clean(self) -> Option<Self> {
        let content = match self.content {
            QuickMenuTabContent::Panel { panel } => {
                (panel.kind() == PanelKind::Content).then_some(QuickMenuTabContent::Panel { panel })?
            }
            QuickMenuTabContent::Toolbar { id, name, icon, tile_style, tiles } => {
                if !is_valid_quick_menu_id(id) {
                    return None;
                }
                let name = match name {
                    QuickMenuToolbarName::Custom(name) => QuickMenuToolbarName::Custom(clean_quick_menu_toolbar_name(&name)?),
                    builtin => builtin,
                };
                let mut seen = HashSet::new();
                let tiles = tiles
                    .into_iter()
                    .filter(|tile| {
                        is_valid_quick_menu_id(tile.id)
                            && tile.control.validate_admission().is_ok()
                            && seen.insert(tile.id)
                    })
                    .collect();
                QuickMenuTabContent::Toolbar {
                    id,
                    name,
                    icon: icon.filter(|s| !s.is_empty() && s.len() <= 64),
                    tile_style,
                    tiles,
                }
            }
        };
        Some(Self { content, size: clean_quick_menu_tab_size(self.size) })
    }

    pub fn key(&self) -> QuickMenuTabKey {
        match &self.content {
            QuickMenuTabContent::Panel { panel } => QuickMenuTabKey::Panel { panel: *panel },
            QuickMenuTabContent::Toolbar { id, .. } => QuickMenuTabKey::Toolbar { id: *id },
        }
    }

    pub fn panel(&self) -> Panel {
        self.key().panel()
    }

    pub fn title(&self, l: &Localizer) -> String {
        match &self.content {
            QuickMenuTabContent::Panel { panel } => panel.localized_label(l).to_string(),
            QuickMenuTabContent::Toolbar { name, .. } => name.title(l),
        }
    }

    pub fn icon(&self) -> &'static str {
        match &self.content {
            QuickMenuTabContent::Panel { panel } => panel.icon(),
            QuickMenuTabContent::Toolbar { icon, tiles, .. } => match icon.as_deref() {
                Some("toolbar") => "toolbar",
                _ => tiles.first().map_or("toolbar", |tile| tile.control.icon()),
            },
        }
    }

    pub fn preview_toolbar(tiles: &[ToolbarTile], tile_style: TileStyle) -> QuickMenuTabPreview {
        if tiles.is_empty() {
            return QuickMenuTabPreview::Toolbar { width: 0.0, height: 0.0, tiles: Vec::new() };
        }
        let width = QuickMenu::toolbar_grid_width(tiles, tile_style);
        let content_w = (width - TOOLBAR_PADDING * 2.0).max(1.0);
        let rows = crate::layout::toolbar_rows(content_w, tiles, tile_style);
        let full_h = crate::layout::toolbar_content_height(width, tiles, tile_style);
        let layout = crate::layout::toolbar_tile_layout(width, full_h, Axis::Vertical, tiles, false, tile_style);
        let is_divider_row = |row: &crate::layout::ToolbarRow| {
            row.items.len() == 1 && tiles[row.items[0].0].control == ToolbarControl::Divider
        };
        let mut picked_rows = Vec::new();
        let mut tile_rows = 0usize;
        for row in &rows {
            if is_divider_row(row) {
                if !picked_rows.is_empty() && tile_rows < 3 {
                    picked_rows.push(row);
                }
                continue;
            }
            if tile_rows >= 3 {
                break;
            }
            picked_rows.push(row);
            tile_rows += 1;
        }
        while picked_rows.last().is_some_and(|row| is_divider_row(row)) {
            picked_rows.pop();
        }
        let mut preview_tiles = Vec::new();
        let mut max_y = 0.0_f32;
        for row in picked_rows {
            for &(idx, _, _) in &row.items {
                let bounds = layout.tiles[idx];
                max_y = max_y.max(bounds.y + bounds.height);
                let kind = match tiles[idx].control {
                    ToolbarControl::Color => QuickMenuPreviewTileKind::Color,
                    ToolbarControl::BrushSizeSlider | ToolbarControl::BrushStrengthSlider => QuickMenuPreviewTileKind::Slider,
                    ToolbarControl::Divider => QuickMenuPreviewTileKind::Divider,
                    other => QuickMenuPreviewTileKind::Icon { icon: other.icon() },
                };
                preview_tiles.push(QuickMenuPreviewTile { kind, bounds });
            }
        }
        let height = if preview_tiles.is_empty() { 0.0 } else { max_y + TOOLBAR_PADDING };
        QuickMenuTabPreview::Toolbar { width, height, tiles: preview_tiles }
    }

    pub fn preview(&self) -> QuickMenuTabPreview {
        match &self.content {
            QuickMenuTabContent::Panel { panel } => QuickMenuTabPreview::Panel { panel: *panel },
            QuickMenuTabContent::Toolbar { tile_style, tiles, .. } => Self::preview_toolbar(tiles, *tile_style),
        }
    }

    pub fn panel_config(&self, l: &Localizer) -> Option<PanelConfig> {
        let QuickMenuTabContent::Toolbar { id, name, icon, tile_style, tiles } = &self.content else {
            return None;
        };
        let icon_override = match icon.as_deref() {
            Some("toolbar") => Some("toolbar"),
            _ => None,
        };
        Some(PanelConfig {
            id: Panel::QuickMenuToolbar(*id),
            hide_tab: false,
            tile_style: *tile_style,
            content: PanelContent::Toolbar { name: Some(name.title(l)), tiles: tiles.clone() },
            zen: false,
            tool_set_rows: None,
            icon_override,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QuickMenu {
    pub id: u32,
    #[serde(deserialize_with = "crate::lenient::vec")]
    pub tabs: Vec<QuickMenuTab>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::lenient::optional_vec")]
    pub openers: Option<Vec<QuickMenuOpener>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "crate::lenient::vec")]
    pub while_held: Vec<QuickMenuOpener>,
}

pub(crate) fn deserialize_quick_menus<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<QuickMenu>>, D::Error> {
    let Some(raw) = crate::lenient::optional_vec::<D, QuickMenu>(deserializer)? else {
        return Ok(None);
    };
    let mut seen_menus = HashSet::new();
    let mut seen_toolbars = HashSet::new();
    let mut clean = Vec::with_capacity(raw.len().min(MAX_QUICK_MENUS));
    for menu in raw {
        if clean.len() >= MAX_QUICK_MENUS || !is_valid_quick_menu_id(menu.id) || !seen_menus.insert(menu.id) {
            continue;
        }
        let mut seen_tabs = HashSet::new();
        let mut tabs = Vec::with_capacity(menu.tabs.len().min(MAX_QUICK_MENU_TABS));
        for tab in menu.tabs.into_iter().filter_map(QuickMenuTab::clean) {
            if tabs.len() >= MAX_QUICK_MENU_TABS {
                break;
            }
            if !seen_tabs.insert(tab.key()) {
                continue;
            }
            if let QuickMenuTabContent::Toolbar { id, .. } = tab.content
                && !seen_toolbars.insert(id)
            {
                continue;
            }
            tabs.push(tab);
        }
        if tabs.is_empty() {
            continue;
        }
        let openers = menu.openers.map(|list| {
            let mut dedup = Vec::with_capacity(list.len());
            for opener in list {
                if opener.is_valid() && !dedup.contains(&opener) {
                    dedup.push(opener);
                }
            }
            dedup
        });
        let mut while_held = Vec::with_capacity(menu.while_held.len());
        for opener in menu.while_held {
            if opener.can_hold() && !while_held.contains(&opener) {
                while_held.push(opener);
            }
        }
        clean.push(QuickMenu { id: menu.id, tabs, openers, while_held });
    }
    Ok(Some(clean))
}

pub(crate) fn deserialize_quick_menu_tabs<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<u32, QuickMenuTabKey>, D::Error> {
    let mut map: BTreeMap<u32, QuickMenuTabKey> = crate::lenient::map(deserializer)?;
    map.retain(|&id, key| is_valid_quick_menu_id(id) && key.is_valid());
    Ok(map)
}

impl QuickMenu {
    pub fn first_tab_name(&self, l: &Localizer) -> String {
        self.tabs.first().map(|t| t.title(l)).unwrap_or_else(|| l.text(MessageId::QUICK_MENU_STARTER_NAME).to_string())
    }

    pub fn row_title(&self, l: &Localizer) -> String {
        self.tabs.iter().map(|t| t.title(l)).collect::<Vec<_>>().join(", ")
    }

    pub fn tab_for_panel(&self, panel: Panel) -> Option<&QuickMenuTab> {
        self.tabs.iter().find(|t| t.panel() == panel)
    }

    pub fn tab_for_panel_mut(&mut self, panel: Panel) -> Option<&mut QuickMenuTab> {
        self.tabs.iter_mut().find(|t| t.panel() == panel)
    }

    pub fn same_tabs(&self, reference: &QuickMenu) -> bool {
        self.tabs.len() == reference.tabs.len()
            && self.tabs.iter().zip(&reference.tabs).all(|(a, b)| {
                a.size == b.size
                    && match (&a.content, &b.content) {
                        (QuickMenuTabContent::Panel { panel: pa }, QuickMenuTabContent::Panel { panel: pb }) => pa == pb,
                        (
                            QuickMenuTabContent::Toolbar { icon: ica, tile_style: sa, tiles: ta, .. },
                            QuickMenuTabContent::Toolbar { icon: icb, tile_style: sb, tiles: tb, .. },
                        ) => ica == icb && sa == sb && ta == tb,
                        _ => false,
                    }
            })
    }

    pub fn is_unmodified_default(&self, reference: &QuickMenu) -> bool {
        self.id == reference.id
            && self.openers.is_none()
            && self.while_held.is_empty()
            && self.same_tabs(reference)
            && self.tabs.iter().zip(&reference.tabs).all(|(a, b)| match (&a.content, &b.content) {
                (
                    QuickMenuTabContent::Toolbar { id: ia, .. },
                    QuickMenuTabContent::Toolbar { id: ib, .. },
                ) => ia == ib,
                _ => true,
            })
    }

    pub fn toolbar_grid_columns(tile_count: usize, style: TileStyle) -> usize {
        if tile_count == 0 { 3 }
        else if style.label_lines() > 0 { tile_count.clamp(1, 3) }
        else if tile_count <= 3 { tile_count }
        else if tile_count <= 9 { 3 }
        else { 4 }
    }

    pub fn toolbar_grid_width(tiles: &[ToolbarTile], style: TileStyle) -> f32 {
        if tiles.is_empty() {
            return 174.;
        }
        let cols = Self::toolbar_grid_columns(tiles.len(), style);
        cols as f32 * style.size()[0] + cols.saturating_sub(1) as f32 * style.gap() + 2. * TOOLBAR_PADDING
    }
}

pub fn default_quick_menus() -> Vec<QuickMenu> {
    let single = |id, panel| QuickMenu {
        id,
        tabs: vec![QuickMenuTab { content: QuickMenuTabContent::Panel { panel }, size: None }],
        openers: None,
        while_held: Vec::new(),
    };
    vec![starter_quick_menu(), single(COLOR_QUICK_MENU_ID, Panel::Color), single(LAYERS_QUICK_MENU_ID, Panel::Layers)]
}

pub fn starter_quick_menu() -> QuickMenu {
    use layer_core::DefaultBrushPreset as P;
    let numbered = |controls: Vec<ToolbarControl>| -> Vec<ToolbarTile> {
        controls.into_iter().enumerate().map(|(i, c)| ToolbarTile::new(i as u32 + 1, c)).collect()
    };
    let quick_tiles = numbered(vec![
        ToolbarControl::Brush { id: P::Pencil as u32 },
        ToolbarControl::Brush { id: P::GPen as u32 },
        ToolbarControl::Brush { id: P::LoadedOil as u32 },
        ToolbarControl::Command { command: CommandId::FlipHorizontal },
        ToolbarControl::Command { command: CommandId::Eraser },
        ToolbarControl::Command { command: CommandId::NewSymmetryRuler },
        ToolbarControl::Command { command: CommandId::AddLayer },
        ToolbarControl::Panel { panel: Panel::Layers },
        ToolbarControl::Command { command: CommandId::ScaleRotate },
    ]);
    let tools_tiles = numbered(
        crate::layout::PAINT_TOOLS_CONTROLS
            .iter()
            .copied()
            .filter(|c| !matches!(c, ToolbarControl::Color | ToolbarControl::Divider))
            .collect(),
    );
    QuickMenu {
        id: STARTER_QUICK_MENU_ID,
        tabs: vec![
            QuickMenuTab {
                content: QuickMenuTabContent::Toolbar {
                    id: STARTER_QUICK_MENU_TOOLBAR_ID,
                    name: QuickMenuToolbarName::Builtin { builtin: QuickMenuBuiltinName::Essentials },
                    icon: Some("toolbar".into()),
                    tile_style: TileStyle::Medium,
                    tiles: quick_tiles,
                },
                size: None,
            },
            QuickMenuTab { content: QuickMenuTabContent::Panel { panel: Panel::Brushes }, size: None },
            QuickMenuTab {
                content: QuickMenuTabContent::Toolbar {
                    id: STARTER_TOOLS_TOOLBAR_ID,
                    name: QuickMenuToolbarName::Builtin { builtin: QuickMenuBuiltinName::Tools },
                    icon: None,
                    tile_style: TileStyle::Medium,
                    tiles: tools_tiles,
                },
                size: None,
            },
            QuickMenuTab { content: QuickMenuTabContent::Panel { panel: Panel::Color }, size: None },
            QuickMenuTab { content: QuickMenuTabContent::Panel { panel: Panel::Palettes }, size: None },
        ],
        openers: None,
        while_held: Vec::new(),
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum QuickMenuNewTab {
    Panel { panel: Panel },
    NewToolbar,
    StarterToolbar,
    CopyToolbar { source: Panel },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum QuickMenuAction {
    Toggle { menu: u32, #[serde(default)] origin: Option<[f32; 2]> },
    Open { menu: u32, #[serde(default)] tab: Option<QuickMenuTabKey>, #[serde(default)] origin: Option<[f32; 2]> },
    Close,
    SelectTab { menu: u32, panel: Panel, #[serde(default)] top_left: Option<[f32; 2]> },
    AddTab { menu: u32, tab: QuickMenuNewTab },
    RemoveTab { menu: u32, panel: Panel },
    AddOpener { menu: u32, opener: QuickMenuOpener, #[serde(default)] replace: bool },
    RemoveOpener { menu: u32, opener: QuickMenuOpener },
    CreateMenu { tab: QuickMenuNewTab },
    DeleteMenu { menu: u32 },
    RestoreStarter,
    ReorderTabs { menu: u32, order: Vec<QuickMenuTabKey> },
    SetTabSize { menu: u32, tab: QuickMenuTabKey, size: Option<[f32; 2]> },
    SetToolbarStyle { menu: u32, toolbar: u32, style: TileStyle },
    RemoveTile { menu: u32, toolbar: u32, tile: u32 },
    MoveTile { menu: u32, toolbar: u32, tile: u32, before: Option<u32> },
    InsertControl { menu: u32, toolbar: u32, before: Option<u32>, control: ToolbarControl },
    OpenSettings { menu: u32 },
    EditTools { menu: u32, tab: QuickMenuTabKey },
    Resize {
        edge: ResizeEdge,
        phase: ContactPhase,
        position: [f32; 2],
        viewport: [f32; 2],
    },
    DragTab {
        menu: u32,
        panel: Panel,
        phase: ContactPhase,
        position: [f32; 2],
        viewport: [f32; 2],
        #[serde(default)]
        clip: Option<Bounds>,
    },
    DragControl {
        control: ToolbarControl,
        phase: ContactPhase,
        position: [f32; 2],
        viewport: [f32; 2],
        #[serde(default)]
        drop_under: crate::DropSurface,
    },
}

#[derive(Clone, Debug, Serialize)]
pub struct QuickMenuDragOverlay {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drop_hint: Option<DropHint>,
    pub copy: bool,
    pub position: [f32; 2],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hovered_tab: Option<Panel>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bin: Option<Bounds>,
    pub bin_hovered: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tab: Option<WorkspaceTabPresentation>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct QuickMenuPageCopy {
    pub new_menu: String,
    pub options: String,
    pub restore_starter: String,
    pub opens_with: String,
    pub not_set: String,
    pub add_opener: String,
    pub change_opener: String,
    pub tabs: String,
    pub edit_tools: String,
    pub add_tab: String,
    pub delete_menu: String,
    pub remove_opener: String,
    pub remove_tab: String,
    pub or_finger_tap: String,
    pub or_apple_pencil: String,
    pub pen_button_note: String,
    pub show_only_while_held: String,
    pub cancel: String,
    pub replace: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum QuickMenuPreviewTileKind {
    Icon { icon: &'static str },
    Color,
    Slider,
    Divider,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct QuickMenuPreviewTile {
    pub kind: QuickMenuPreviewTileKind,
    pub bounds: Bounds,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum QuickMenuTabPreview {
    Toolbar { width: f32, height: f32, tiles: Vec<QuickMenuPreviewTile> },
    Panel { panel: Panel },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct QuickMenuListTab { pub title: String, pub icon: &'static str, pub preview: QuickMenuTabPreview }

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct QuickMenuListRow {
    pub id: u32,
    pub tabs: Vec<QuickMenuListTab>,
    pub openers: Vec<String>,
    pub highlight: Option<u64>,
}

impl QuickMenuListRow {
    pub fn accessible_label(&self, opens_with: &str, not_set: &str) -> String {
        let titles = self.tabs.iter().map(|tab| tab.title.as_str()).collect::<Vec<_>>().join(", ");
        if self.openers.is_empty() { return format!("{titles}. {not_set}"); }
        format!("{titles}. {opens_with} {}", self.openers.join(", "))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QuickMenuPickerMode {
    NewMenu,
    AddTab { menu: u32 },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct QuickMenuPickerItem {
    pub tab: QuickMenuNewTab,
    pub title: String,
    pub icon: &'static str,
    pub preview: QuickMenuTabPreview,
    pub already_added: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct QuickMenuPickerGroup {
    pub title: String,
    pub items: Vec<QuickMenuPickerItem>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct QuickMenuPickerView {
    pub mode: QuickMenuPickerMode,
    pub title: String,
    pub groups: Vec<QuickMenuPickerGroup>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct QuickMenuOpenerRow {
    pub opener: QuickMenuOpener,
    pub label: String,
    pub detail: String,
    pub key_parts: Vec<String>,
    pub remove_label: String,
    pub highlight: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct QuickMenuOpenerChoice {
    pub opener: QuickMenuOpener,
    pub label: String,
    pub detail: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct QuickMenuOpenerConflict {
    pub opener: QuickMenuOpener,
    pub label: String,
    pub key_parts: Vec<String>,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct QuickMenuOpenerPageView {
    pub menu: u32,
    pub title: String,
    pub prompt: String,
    pub message: Option<String>,
    pub conflict: Option<QuickMenuOpenerConflict>,
    pub while_held: bool,
    pub while_held_enabled: bool,
    pub finger_taps: Vec<QuickMenuOpenerChoice>,
    pub pencil_gestures: Vec<QuickMenuOpenerChoice>,
    pub has_pen_buttons: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct QuickMenuTabRow {
    pub key: QuickMenuTabKey,
    pub panel: Panel,
    pub title: String,
    pub icon: &'static str,
    pub preview: QuickMenuTabPreview,
    pub is_toolbar: bool,
    pub can_edit_tools: bool,
    pub can_remove: bool,
    pub remove_label: String,
    pub highlight: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct QuickMenuDetailView {
    pub id: u32,
    pub title: String,
    pub openers: Vec<QuickMenuOpenerRow>,
    pub tabs: Vec<QuickMenuTabRow>,
    pub can_add_tab: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct QuickMenusPageView {
    pub menus: Vec<QuickMenuListRow>,
    pub can_create: bool,
    pub can_restore_starter: bool,
    pub detail: Option<QuickMenuDetailView>,
    pub picker: Option<QuickMenuPickerView>,
    pub opener_page: Option<QuickMenuOpenerPageView>,
    pub copy: QuickMenuPageCopy,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum QuickMenuHighlightTarget {
    Menu(u32),
    Tab(u32, QuickMenuTabKey),
    Opener(u32, QuickMenuOpener),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum QuickMenuOpenerOwner {
    SameMenu,
    OtherMenu(String),
    Action(String),
}

impl QuickMenuOpenerOwner {
    pub(crate) fn detail(&self, l: &Localizer) -> Option<String> {
        let mut args = crate::localization::FluentArgs::new();
        match self {
            Self::SameMenu => None,
            Self::OtherMenu(menu) => {
                args.set("menu", menu.as_str());
                Some(l.format(MessageId::QUICK_MENU_NOW_OPENS, &args))
            }
            Self::Action(action) => {
                args.set("action", action.as_str());
                Some(l.format(MessageId::QUICK_MENU_NOW_USED_FOR, &args))
            }
        }
    }
}

pub(crate) const QUICK_MENU_PANEL_GROUPS: &[(MessageId, &[Panel])] = &[
    (
        MessageId::QUICK_MENU_GROUP_PAINTING,
        &[
            Panel::Color,
            Panel::Palettes,
            Panel::Sizes,
            Panel::ToolSettings,
            Panel::BrushSets,
            Panel::Brushes,
            Panel::Tools,
            Panel::SculptSets,
        ],
    ),
    (
        MessageId::QUICK_MENU_GROUP_LAYERS_FILTERS,
        &[Panel::Layers, Panel::Properties, Panel::Adjustments, Panel::FilterTypes],
    ),
    (
        MessageId::QUICK_MENU_GROUP_VIEW,
        &[Panel::Navigator, Panel::Proof, Panel::Histogram, Panel::Waveform, Panel::Stats],
    ),
];

#[derive(Clone, Debug)]
pub(crate) enum QuickMenuInteraction {
    Resize {
        menu: u32,
        tab: QuickMenuTabKey,
        edge: ResizeEdge,
        start: Bounds,
        press: [f32; 2],
        previous_top_left: Option<[f32; 2]>,
        previous_size: Option<[f32; 2]>,
        current: Bounds,
    },
    MenuTab {
        menu: u32,
        panel: Panel,
        press: [f32; 2],
        moved: bool,
        drag: Option<crate::tab_drag::TabDrag>,
    },
    MenuTile {
        menu: u32,
        toolbar: u32,
        tile: u32,
        control: ToolbarControl,
        press: [f32; 2],
        moved: bool,
    },
    ExternalControl {
        control: ToolbarControl,
        press: [f32; 2],
        moved: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct QuickMenuDrawer {
    pub menu: u32,
    pub origin: [f32; 2],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_left: Option<[f32; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tab_size: Option<[f32; 2]>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub opened_by_keyboard: bool,
}

#[derive(Clone, Debug)]
pub(crate) enum QuickMenuUndoItem {
    Tile { menu: u32, toolbar: u32, index: usize, tiles: Vec<ToolbarTile> },
    Tab { menu: u32, index: usize, tab: QuickMenuTab, was_saved_last: bool },
    Opener { menu: u32, index: usize, opener: QuickMenuOpener, while_held: bool },
    Menu { index: usize, menu: QuickMenu, saved_tab: Option<QuickMenuTabKey> },
    RestoreStarter { previous: Option<(usize, QuickMenu)>, saved_tab: Option<QuickMenuTabKey> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum HeldQuickMenuOpener {
    Key(String),
    PenButton(PenButton),
}

#[derive(Clone, Debug)]
pub(crate) struct QuickMenuUndo {
    pub item: QuickMenuUndoItem,
    pub reopen: Option<(u32, QuickMenuTabKey)>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct RightClickTrack {
    pub id: u64,
    pub start: [f32; 2],
    pub moved: bool,
    pub menu: u32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct QuickMenuRuntime {
    pub last_tabs: BTreeMap<u32, QuickMenuTabKey>,
    pub pre_drag_tab: Option<(u32, QuickMenuTabKey)>,
    pub top_left: Option<[f32; 2]>,
    pub last_pointer: Option<[f32; 2]>,
    pub last_pencil: Option<[f32; 2]>,
    pub right_click: Option<RightClickTrack>,
    pub held_opener: Option<(HeldQuickMenuOpener, u32)>,
    pub tap_midpoint: Option<[f32; 2]>,
    pub tap_count: usize,
    pub interaction: Option<QuickMenuInteraction>,
    pub shortcut_dispatch: bool,
}

pub fn quick_menu_tab_presentations(
    available: f32,
    widths: &[[f32; 2]],
    active_index: usize,
) -> Vec<TabPresentation> {
    if widths.is_empty() {
        return Vec::new();
    }
    if TabStyle::automatic_names(available, widths).into_iter().all(|b| b) {
        return vec![TabPresentation { show_icon: true, show_name: true, hover_bottom: [0; 2] }; widths.len()];
    }
    let icon_sum: f32 = widths.iter().map(|w| w[1]).sum();
    let active_extra = widths.get(active_index).map_or(0., |w| (w[0] - w[1]).max(0.));
    let active_fits = icon_sum + active_extra <= available + 0.5;
    (0..widths.len())
        .map(|index| TabPresentation {
            show_icon: true,
            show_name: active_fits && index == active_index,
            hover_bottom: [0; 2],
        })
        .collect()
}

pub(crate) fn control_closes_quick_menu(control: ToolbarControl) -> bool {
    !matches!(
        control,
        ToolbarControl::Color
            | ToolbarControl::Panel { .. }
            | ToolbarControl::Divider
            | ToolbarControl::BrushSizeSlider
            | ToolbarControl::BrushStrengthSlider
            | ToolbarControl::ToolOptions { .. }
    )
}

pub(crate) fn action_closes_quick_menu(action: &UiAction) -> bool {
    match action.unscoped() {
        UiAction::QuickMenu { .. }
        | UiAction::StepToolSetting { .. }
        | UiAction::SetToolSetting { .. }
        | UiAction::SetBrushSize { .. }
        | UiAction::SetColor { .. } => false,
        UiAction::Color { action } => match action {
            ColorAction::Swap => control_closes_quick_menu(ToolbarControl::SwapColors),
            _ => control_closes_quick_menu(ToolbarControl::Color),
        },
        _ => true,
    }
}

pub(crate) fn quick_menu_panel_pick_closes(panel: Panel, action: &UiAction) -> bool {
    match panel {
        Panel::Brushes | Panel::BrushSets | Panel::SculptSets => {
            matches!(action, UiAction::SelectBrush { .. } | UiAction::SelectEraserBrush { .. })
        }
        Panel::Tools => matches!(
            action,
            UiAction::Invoke { .. }
                | UiAction::PreviousTool
                | UiAction::CycleTool { .. }
                | UiAction::ChooseToolVariant { .. }
        ),
        Panel::Sizes => matches!(action, UiAction::SetBrushSize { .. }),
        _ => false,
    }
}

pub(crate) fn is_pan_hold_target(target: &str) -> bool {
    crate::shortcuts::hold_id(target).as_deref() == Some("canvas.pan")
}

pub(crate) enum KeyTransferError {
    Conflict(Box<crate::ShortcutDefinition>),
    Message(String),
}

impl KeyTransferError {
    pub(crate) fn into_message(self, l: &Localizer) -> String {
        match self {
            Self::Conflict(conflict) => {
                let mut args = crate::localization::FluentArgs::new();
                args.set("action", conflict.label.resolve(l));
                l.format(MessageId::SETTINGS_ALREADY_ASSIGNED, &args)
            }
            Self::Message(message) => message,
        }
    }
}

pub(crate) enum SetOpenerOutcome {
    Saved(bool),
    SameMenu,
    Conflict(QuickMenuOpenerOwner),
}

pub(crate) struct QuickMenuOpenerCapture<'a> {
    pub replacing: Option<&'a QuickMenuOpener>,
    pub pending: Option<&'a QuickMenuOpener>,
    pub message: Option<&'a str>,
    pub while_held: bool,
}

impl Settings {
    pub fn effective_quick_menus(&self) -> std::borrow::Cow<'_, [QuickMenu]> {
        match &self.quick_menus {
            Some(menus) => std::borrow::Cow::Borrowed(menus.as_slice()),
            None => std::borrow::Cow::Owned(default_quick_menus()),
        }
    }

    pub fn has_starter_quick_menu(&self) -> bool {
        match &self.quick_menus {
            None => true,
            Some(menus) => menus.iter().any(|m| m.id == STARTER_QUICK_MENU_ID),
        }
    }

    pub(crate) fn ensure_quick_menus_materialized(&mut self) -> &mut Vec<QuickMenu> {
        self.quick_menus.get_or_insert_with(default_quick_menus)
    }

    pub(crate) fn edit_quick_menu_openers(
        &mut self,
        menu_id: u32,
        platform: Platform,
        edit: impl FnOnce(&mut Vec<QuickMenuOpener>) -> bool,
    ) -> Result<bool, String> {
        let mut openers = self
            .effective_quick_menus()
            .iter()
            .find(|m| m.id == menu_id)
            .map(|m| self.quick_menu_own_openers(m, platform))
            .ok_or("Unknown quick menu")?;
        if !edit(&mut openers) {
            return Ok(false);
        }
        let menu = self
            .ensure_quick_menus_materialized()
            .iter_mut()
            .find(|m| m.id == menu_id)
            .ok_or("Unknown quick menu")?;
        menu.while_held.retain(|o| openers.contains(o));
        menu.openers = Some(openers);
        Ok(true)
    }

    pub fn quick_menu_opener_while_held(
        &self,
        menu_id: u32,
        opener: &QuickMenuOpener,
        platform: Platform,
    ) -> bool {
        if !opener.can_hold() {
            return false;
        }
        self.effective_quick_menus()
            .iter()
            .find(|m| m.id == menu_id)
            .is_some_and(|m| m.while_held.contains(opener) && self.quick_menu_openers(m, platform).contains(opener))
    }

    pub(crate) fn set_quick_menu_opener_while_held(
        &mut self,
        menu_id: u32,
        opener: &QuickMenuOpener,
        while_held: bool,
        platform: Platform,
    ) -> Result<bool, String> {
        if !opener.can_hold() {
            return Ok(false);
        }
        let has_opener = self
            .effective_quick_menus()
            .iter()
            .find(|m| m.id == menu_id)
            .ok_or("Unknown quick menu")
            .map(|m| self.quick_menu_own_openers(m, platform).contains(opener))?;
        if !has_opener || self.quick_menu_opener_while_held(menu_id, opener, platform) == while_held {
            return Ok(false);
        }
        let menu = self
            .ensure_quick_menus_materialized()
            .iter_mut()
            .find(|m| m.id == menu_id)
            .ok_or("Unknown quick menu")?;
        let changed = if while_held {
            if menu.while_held.contains(opener) {
                false
            } else {
                menu.while_held.push(opener.clone());
                true
            }
        } else {
            let before = menu.while_held.len();
            menu.while_held.retain(|o| o != opener);
            menu.while_held.len() != before
        };
        Ok(changed)
    }

    pub(crate) fn plain_right_click_pans(&self, platform: Platform) -> bool {
        let right_key = KeyChord::new(crate::shortcuts::RIGHT_MOUSE_BUTTON, Modifiers::default());
        if self.shortcuts.iter().any(|(id, keys)| id != "canvas.pan" && keys.contains(&right_key)) {
            return false;
        }
        let table = self.hold_keys(platform);
        match table.iter().find(|h| h.key == right_key) {
            Some(hold) => !hold.actions.is_empty() && hold.actions.values().all(|a| is_pan_hold_target(a)),
            None => !table.iter().any(|h| h.key.key == crate::shortcuts::RIGHT_MOUSE_BUTTON),
        }
    }

    pub(crate) fn plain_right_click_non_pan_owner(&self, platform: Platform, l: &Localizer) -> Option<String> {
        let right_key = KeyChord::new(crate::shortcuts::RIGHT_MOUSE_BUTTON, Modifiers::default());
        let all = crate::shortcuts::definitions(platform);
        if let Some(hold) = self.hold_keys(platform).into_iter().find(|h| h.key == right_key)
            && hold.actions.values().any(|a| !is_pan_hold_target(a))
        {
            return crate::shortcut_page::actions_owner_label(all, &hold.actions, l);
        }
        self.shortcuts
            .iter()
            .find(|(id, keys)| *id != "canvas.pan" && keys.contains(&right_key))
            .map(|(id, _)| crate::shortcut_page::target_label(all, id, l))
    }

    pub(crate) fn quick_menu_name(&self, id: u32, l: &Localizer) -> String {
        self.effective_quick_menus()
            .iter()
            .find(|m| m.id == id)
            .map_or_else(|| l.text(MessageId::QUICK_MENU_STARTER_NAME).to_string(), |m| m.first_tab_name(l))
    }

    pub fn can_restore_starter(&self, platform: Platform) -> bool {
        let menus = self.effective_quick_menus();
        let Some(current) = menus.iter().find(|m| m.id == STARTER_QUICK_MENU_ID) else {
            return menus.len() < MAX_QUICK_MENUS;
        };
        let reference = starter_quick_menu();
        let current_openers = self.quick_menu_openers(current, platform);
        !current.same_tabs(&reference)
            || current_openers != self.quick_menu_openers(&reference, platform)
            || current_openers.iter().any(|o| current.while_held.contains(o))
    }

    pub(crate) fn opener_owner(
        &self,
        menu_id: u32,
        opener: &QuickMenuOpener,
        platform: Platform,
        pencil: Option<PencilSettings>,
        l: &Localizer,
    ) -> Option<QuickMenuOpenerOwner> {
        match opener {
            QuickMenuOpener::Key { chord } => {
                if self.quick_menu_keys(menu_id, platform).contains(chord) {
                    return Some(QuickMenuOpenerOwner::SameMenu);
                }
                let conflict = self.conflict_localized(&quick_menu_action_id(menu_id), chord, platform, l)?;
                let label = conflict.label.resolve(l);
                Some(if parse_quick_menu_action_id(&conflict.id).is_some() {
                    QuickMenuOpenerOwner::OtherMenu(label)
                } else {
                    QuickMenuOpenerOwner::Action(label)
                })
            }
            QuickMenuOpener::RightClick => match self.quick_menu_for_right_click(platform) {
                Some(owner) if owner == menu_id => Some(QuickMenuOpenerOwner::SameMenu),
                Some(owner) => Some(QuickMenuOpenerOwner::OtherMenu(self.quick_menu_name(owner, l))),
                None => self.plain_right_click_non_pan_owner(platform, l).map(QuickMenuOpenerOwner::Action),
            },
            QuickMenuOpener::Gesture { trigger } => {
                let def = GESTURE_TRIGGERS.iter().find(|t| t.id == trigger)?;
                if let Some(owner) = self.quick_menu_for_gesture(trigger, platform) {
                    return Some(if owner == menu_id {
                        QuickMenuOpenerOwner::SameMenu
                    } else {
                        QuickMenuOpenerOwner::OtherMenu(self.quick_menu_name(owner, l))
                    });
                }
                if let Some(gesture) = pencil_gesture_for_trigger(trigger)
                    && let Some(pencil) = pencil
                {
                    return match resolve_pencil_gesture(self, pencil, gesture, platform, l).action {
                        PencilAction::Blocked(_) => trigger_owner_label(self, def, platform, l).map(QuickMenuOpenerOwner::Action),
                        PencilAction::QuickMenu { menu, name, .. } => (menu != menu_id).then_some(QuickMenuOpenerOwner::OtherMenu(name)),
                        PencilAction::Nothing => None,
                        other => Some(QuickMenuOpenerOwner::Action(other.label(l))),
                    };
                }
                trigger_owner_label(self, def, platform, l).map(QuickMenuOpenerOwner::Action)
            }
        }
    }

    pub(crate) fn opener_claimed_by_other(
        &self,
        menu_id: u32,
        opener: &QuickMenuOpener,
        platform: Platform,
        pencil: Option<PencilSettings>,
        l: &Localizer,
    ) -> bool {
        matches!(
            self.opener_owner(menu_id, opener, platform, pencil, l),
            Some(QuickMenuOpenerOwner::OtherMenu(_) | QuickMenuOpenerOwner::Action(_))
        )
    }

    pub(crate) fn opener_explicitly_claimed_by_other(
        &self,
        menu_id: u32,
        opener: &QuickMenuOpener,
        platform: Platform,
        l: &Localizer,
    ) -> bool {
        match self.opener_owner(menu_id, opener, platform, None, l) {
            Some(QuickMenuOpenerOwner::Action(_)) => true,
            Some(QuickMenuOpenerOwner::OtherMenu(_)) => self.explicit_opener_claimed_elsewhere(menu_id, opener),
            Some(QuickMenuOpenerOwner::SameMenu) | None => false,
        }
    }

    pub(crate) fn transfer_key_binding(
        &mut self,
        target_id: &str,
        chord: KeyChord,
        replacing: Option<&QuickMenuOpener>,
        replace: bool,
        platform: Platform,
        l: &Localizer,
    ) -> Result<bool, KeyTransferError> {
        let modifier = target_id == crate::shortcuts::MODIFIER_CAPTURE;
        let quick_menu = parse_quick_menu_action_id(target_id);
        if modifier {
            if !chord.holdable() {
                return Err(KeyTransferError::Message(l.text(MessageId::SETTINGS_CHOOSE_ANOTHER_KEY_FOR_THIS_MODIFIER_KEY).to_string()));
            }
        } else {
            if let Some(menu_id) = quick_menu {
                if !self.effective_quick_menus().iter().any(|m| m.id == menu_id) {
                    return Err(KeyTransferError::Message(l.text(MessageId::SETTINGS_UNKNOWN_SHORTCUT_ACTION).to_string()));
                }
            } else if !crate::shortcuts::definitions(platform).iter().any(|(d, _)| d.id == target_id) {
                return Err(KeyTransferError::Message(l.text(MessageId::SETTINGS_UNKNOWN_SHORTCUT_ACTION).to_string()));
            }
            chord.validate_for_localized(self.held_shortcut(target_id, platform), l).map_err(KeyTransferError::Message)?;
        }
        if !chord.available(platform) {
            return Err(KeyTransferError::Message(l.text(MessageId::SETTINGS_THIS_SHORTCUT_IS_RESERVED_BY_THE_BROWSER).to_string()));
        }
        let mut keys = match quick_menu {
            Some(menu_id) => self.quick_menu_keys(menu_id, platform),
            None => self.keys(target_id),
        };
        if !modifier && keys.contains(&chord) {
            return Err(KeyTransferError::Message(l.text(MessageId::SETTINGS_THIS_SHORTCUT_IS_ALREADY_ASSIGNED_TO_THIS_ACTION).to_string()));
        }
        let replacing_key = quick_menu.is_some() && matches!(replacing, Some(QuickMenuOpener::Key { .. }));
        if !modifier && !replacing_key && keys.len() >= crate::shortcuts::MAX_SHORTCUTS {
            return Err(KeyTransferError::Message(l.text(MessageId::SETTINGS_REMOVE_A_SHORTCUT_BEFORE_ADDING_ANOTHER).to_string()));
        }
        let conflicts = self.conflicts_localized(target_id, &chord, platform, l);
        if let Some(conflict) = conflicts.first().filter(|_| !replace) {
            return Err(KeyTransferError::Conflict(Box::new(conflict.clone())));
        }
        let mut next = self.clone();
        for conflict in conflicts {
            if conflict.id.starts_with(crate::shortcuts::MODIFIER_PREFIX) {
                let mut table = next.hold_keys(platform);
                table.retain(|h| h.key != chord);
                crate::shortcut_page::store_modifiers(&mut next, platform, table);
            } else if parse_quick_menu_action_id(&conflict.id).is_some() {
                next.steal_quick_menu_opener(&QuickMenuOpener::Key { chord: chord.clone() }, platform);
            } else {
                let kept = next.keys(&conflict.id).into_iter().filter(|c| *c != chord).collect();
                next.shortcuts.insert(conflict.id, kept);
            }
        }
        let changed = if let Some(menu_id) = quick_menu {
            next.edit_quick_menu_openers(menu_id, platform, |openers| {
                place_quick_menu_opener(openers, QuickMenuOpener::Key { chord }, replacing)
            })
            .map_err(KeyTransferError::Message)?
        } else if modifier {
            let mut table = next.hold_keys(platform);
            if !table.iter().any(|h| h.key == chord) {
                table.push(crate::shortcuts::HoldKey { key: chord, actions: Default::default() });
            }
            crate::shortcut_page::store_modifiers(&mut next, platform, table);
            true
        } else {
            keys.push(chord);
            next.shortcuts.insert(target_id.to_owned(), keys);
            true
        };
        *self = next;
        Ok(changed)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn try_set_quick_menu_opener(
        &mut self,
        menu: u32,
        opener: QuickMenuOpener,
        replacing: Option<&QuickMenuOpener>,
        replace_conflict: bool,
        platform: Platform,
        pencil: Option<PencilSettings>,
        l: &Localizer,
    ) -> Result<SetOpenerOutcome, String> {
        let Some(existing) = self.effective_quick_menus().iter().find(|m| m.id == menu).cloned() else {
            return Err(l.text(MessageId::SETTINGS_UNKNOWN_SHORTCUT_ACTION).to_string());
        };
        if self.quick_menu_openers(&existing, platform).contains(&opener) {
            return Ok(SetOpenerOutcome::SameMenu);
        }
        if let QuickMenuOpener::Key { chord } = opener {
            return match self.transfer_key_binding(&quick_menu_action_id(menu), chord, replacing, replace_conflict, platform, l) {
                Ok(changed) => Ok(SetOpenerOutcome::Saved(changed)),
                Err(KeyTransferError::Conflict(conflict)) => {
                    let label = conflict.label.resolve(l);
                    let owner = if parse_quick_menu_action_id(&conflict.id).is_some() {
                        QuickMenuOpenerOwner::OtherMenu(label)
                    } else {
                        QuickMenuOpenerOwner::Action(label)
                    };
                    Ok(SetOpenerOutcome::Conflict(owner))
                }
                Err(KeyTransferError::Message(msg)) => Err(msg),
            };
        }
        if !opener.is_valid() {
            return Err(l.text(MessageId::SETTINGS_UNKNOWN_GESTURE_OR_PEN_BUTTON).to_string());
        }
        let mut next = self.clone();
        let mut stole = false;
        let owner = next
            .opener_owner(menu, &opener, platform, pencil, l)
            .filter(|owner| *owner != QuickMenuOpenerOwner::SameMenu);
        let owned = owner.is_some();
        if let Some(owner) = owner && !replace_conflict {
            return Ok(SetOpenerOutcome::Conflict(owner));
        }
        if let QuickMenuOpener::Gesture { trigger } = &opener
            && (owned || opener.is_pencil())
        {
            stole |= !next.steal_quick_menu_opener(&opener, platform).is_empty();
            if !next.gesture_binding(trigger).is_empty() || opener.is_pencil() && !next.gestures.contains_key(trigger) {
                next.gestures.insert(trigger.clone(), String::new());
                stole = true;
            }
            if !next.pen_actions(trigger).is_empty() {
                next.pen_buttons.insert(trigger.clone(), Default::default());
                stole = true;
            }
        }
        if matches!(opener, QuickMenuOpener::RightClick) {
            stole |= !next.steal_quick_menu_opener(&opener, platform).is_empty();
            if !next.plain_right_click_pans(platform) {
                let right_key = KeyChord::new(crate::shortcuts::RIGHT_MOUSE_BUTTON, Modifiers::default());
                for (id, keys) in &mut next.shortcuts {
                    if id != "canvas.pan" {
                        let before = keys.len();
                        keys.retain(|k| *k != right_key);
                        stole |= keys.len() != before;
                    }
                }
                if !next.plain_right_click_pans(platform) {
                    let mut table = next.hold_keys(platform);
                    let pan_actions: std::collections::BTreeMap<ToolCategory, String> = crate::shortcut_page::CONTEXTS
                        .iter()
                        .map(|category| (*category, "command.Hand".to_string()))
                        .collect();
                    if let Some(hold) = table.iter_mut().find(|h| h.key == right_key) {
                        hold.actions = pan_actions;
                    } else {
                        table.push(crate::shortcuts::HoldKey { key: right_key, actions: pan_actions });
                    }
                    crate::shortcut_page::store_modifiers(&mut next, platform, table);
                    stole = true;
                }
            }
        }
        let added = next.edit_quick_menu_openers(menu, platform, |list| place_quick_menu_opener(list, opener, replacing))?;
        *self = next;
        Ok(SetOpenerOutcome::Saved(stole || added))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn set_quick_menu_opener(
        &mut self,
        menu: u32,
        opener: QuickMenuOpener,
        replacing: Option<&QuickMenuOpener>,
        replace_conflict: bool,
        platform: Platform,
        pencil: Option<PencilSettings>,
        l: &Localizer,
    ) -> Result<bool, String> {
        match self.try_set_quick_menu_opener(menu, opener, replacing, replace_conflict, platform, pencil, l)? {
            SetOpenerOutcome::Saved(changed) => Ok(changed),
            SetOpenerOutcome::SameMenu => Ok(false),
            SetOpenerOutcome::Conflict(owner) => Err(owner.detail(l).unwrap_or_else(|| "Opener is already assigned".into())),
        }
    }

    pub(crate) fn add_quick_menu_opener(
        &mut self,
        menu: u32,
        opener: QuickMenuOpener,
        replace: bool,
        platform: Platform,
        pencil: Option<PencilSettings>,
        l: &Localizer,
    ) -> Result<bool, String> {
        self.set_quick_menu_opener(menu, opener, None, replace, platform, pencil, l)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn quick_menus_page_view(
        &self,
        layout: &DockLayout,
        editing: Option<u32>,
        picker_mode: Option<QuickMenuPickerMode>,
        opener_capture: Option<QuickMenuOpenerCapture<'_>>,
        highlight: Option<(u64, &QuickMenuHighlightTarget)>,
        drawing_open: bool,
        platform: Platform,
        pencil: Option<PencilSettings>,
        l: &Localizer,
    ) -> QuickMenusPageView {
        let menus = self.effective_quick_menus();
        let remove_named = |name: &str| {
            let mut args = crate::localization::FluentArgs::new();
            args.set("name", name);
            l.format(MessageId::QUICK_MENU_REMOVE_NAMED, &args)
        };
        let openers = |menu: &QuickMenu| {
            let shown = self.quick_menu_openers(menu, platform);
            shown.into_iter().filter(move |opener| pencil.is_some() || !opener.is_pencil())
        };
        let list_rows = menus
            .iter()
            .map(|menu| QuickMenuListRow {
                id: menu.id,
                tabs: menu.tabs.iter().map(|tab| QuickMenuListTab { title: tab.title(l), icon: tab.icon(), preview: tab.preview() }).collect(),
                openers: openers(menu).map(|o| o.localized_label(platform, l)).collect(),
                highlight: highlight.and_then(|(tok, target)| (*target == QuickMenuHighlightTarget::Menu(menu.id)).then_some(tok)),
            })
            .collect();
        let detail = editing.and_then(|id| menus.iter().find(|m| m.id == id)).map(|menu| {
            let openers = openers(menu)
                .map(|opener| {
                    let label = opener.localized_label(platform, l);
                    let detail = match (&opener, pencil) {
                        (QuickMenuOpener::Gesture { trigger }, Some(pencil)) => pencil_gesture_for_trigger(trigger)
                            .and_then(|g| match resolve_pencil_gesture(self, pencil, g, platform, l).action {
                                PencilAction::Blocked(msg) => Some(l.text(msg).to_string()),
                                _ => None,
                            })
                            .unwrap_or_default(),
                        _ if opener.can_hold() && menu.while_held.contains(&opener) => {
                            l.text(MessageId::QUICK_MENU_WHILE_HELD).to_string()
                        }
                        _ => String::new(),
                    };
                    let key_parts = opener.key_parts(platform, l);
                    let remove_label = remove_named(&label);
                    let hl = highlight.and_then(|(tok, target)| {
                        matches!(target, QuickMenuHighlightTarget::Opener(m, o) if *m == menu.id && o == &opener).then_some(tok)
                    });
                    QuickMenuOpenerRow { opener, label, detail, key_parts, remove_label, highlight: hl }
                })
                .collect::<Vec<_>>();
            let can_remove = menu.tabs.len() > 1;
            let tabs = menu
                .tabs
                .iter()
                .map(|tab| {
                    let is_toolbar = matches!(tab.content, QuickMenuTabContent::Toolbar { .. });
                    let panel = tab.panel();
                    let title = tab.title(l);
                    let remove_label = remove_named(&title);
                    let key = tab.key();
                    let hl = highlight.and_then(|(tok, target)| {
                        (*target == QuickMenuHighlightTarget::Tab(menu.id, key)).then_some(tok)
                    });
                    QuickMenuTabRow {
                        key,
                        panel,
                        title,
                        icon: layout.panel_label_icon(panel, l).1,
                        preview: tab.preview(),
                        is_toolbar,
                        can_edit_tools: is_toolbar && drawing_open,
                        can_remove,
                        remove_label,
                        highlight: hl,
                    }
                })
                .collect();
            QuickMenuDetailView {
                id: menu.id,
                title: menu.first_tab_name(l),
                openers,
                tabs,
                can_add_tab: menu.tabs.len() < MAX_QUICK_MENU_TABS,
            }
        });
        let picker = picker_mode.map(|mode| {
            let menu_id = match mode {
                QuickMenuPickerMode::NewMenu => None,
                QuickMenuPickerMode::AddTab { menu } => Some(menu),
            };
            let title = match mode {
                QuickMenuPickerMode::NewMenu => l.text(MessageId::QUICK_MENU_NEW_MENU_TITLE).to_string(),
                QuickMenuPickerMode::AddTab { .. } => l.text(MessageId::QUICK_MENU_ADD_TAB_MENU).to_string(),
            };
            QuickMenuPickerView {
                mode,
                title,
                groups: self.quick_menu_picker_groups(layout, menu_id, l),
            }
        });
        let opener_page = detail.as_ref().zip(opener_capture).map(|(detail, capture)| {
            let QuickMenuOpenerCapture { replacing, pending, message, while_held } = capture;
            let has_pen_buttons = platform.pen_buttons();
            let while_held_enabled = pending.or(replacing).is_none_or(QuickMenuOpener::can_hold);
            let title = match replacing {
                Some(old) => {
                    let mut args = crate::localization::FluentArgs::new();
                    args.set("opener", old.localized_label(platform, l));
                    l.format(MessageId::QUICK_MENU_CHANGE_OPENER_TITLE, &args)
                }
                None if has_pen_buttons => l.text(MessageId::QUICK_MENU_ADD_OPENER_TITLE).to_string(),
                None => l.text(MessageId::NATIVE_SHORTCUTS_ADD_SHORTCUT).to_string(),
            };
            let mut prompt_args = crate::localization::FluentArgs::new();
            prompt_args.set("menu", detail.title.as_str());
            let prompt = l.format(MessageId::QUICK_MENU_PRESS_KEY_PROMPT, &prompt_args);
            let conflict = pending.and_then(|opener| {
                let owner = self.opener_owner(detail.id, opener, platform, pencil, l)?;
                let conflict_detail = owner.detail(l)?;
                Some(QuickMenuOpenerConflict {
                    opener: opener.clone(),
                    label: opener.localized_label(platform, l),
                    key_parts: opener.key_parts(platform, l),
                    detail: conflict_detail,
                })
            });
            let opener_choice = |trigger: &str, label: String| {
                let opener = QuickMenuOpener::Gesture { trigger: trigger.into() };
                let owner = self.opener_owner(detail.id, &opener, platform, pencil, l);
                let blocked = pencil
                    .zip(pencil_gesture_for_trigger(trigger))
                    .and_then(|(p, g)| match resolve_pencil_gesture(self, p, g, platform, l).action {
                        PencilAction::Blocked(msg) => Some(l.text(msg).to_string()),
                        _ => None,
                    });
                QuickMenuOpenerChoice {
                    label,
                    opener,
                    detail: blocked.or_else(|| owner.as_ref().and_then(|o| o.detail(l))).unwrap_or_default(),
                    enabled: owner != Some(QuickMenuOpenerOwner::SameMenu),
                }
            };
            let finger_taps = triggers(platform)
                .filter(|t| !t.held && pencil_gesture_for_trigger(t.id).is_none())
                .map(|t| opener_choice(t.id, t.localized_label(l)))
                .collect();
            let pencil_gestures = pencil.map_or_else(Vec::new, |_| {
                [
                    (PENCIL_DOUBLE_TAP_TRIGGER, MessageId::SHORTCUT_PENCIL_DOUBLE_TAP_SHORT),
                    (PENCIL_SQUEEZE_TRIGGER, MessageId::SHORTCUT_PENCIL_SQUEEZE_SHORT),
                ]
                .into_iter()
                .map(|(trigger, label)| opener_choice(trigger, l.text(label).to_string()))
                .collect()
            });
            QuickMenuOpenerPageView {
                menu: detail.id,
                title,
                prompt,
                message: message.map(str::to_owned),
                conflict,
                while_held: while_held_enabled && while_held,
                while_held_enabled,
                finger_taps,
                pencil_gestures,
                has_pen_buttons,
            }
        });
        QuickMenusPageView {
            menus: list_rows,
            can_create: menus.len() < MAX_QUICK_MENUS,
            can_restore_starter: self.can_restore_starter(platform),
            detail,
            picker,
            opener_page,
            copy: QuickMenuPageCopy {
                new_menu: l.text(MessageId::QUICK_MENU_NEW_MENU).to_string(),
                options: l.text(MessageId::QUICK_MENU_OPTIONS).to_string(),
                restore_starter: l.text(MessageId::QUICK_MENU_RESTORE_STARTER).to_string(),
                opens_with: l.text(MessageId::QUICK_MENU_OPENS_WITH).to_string(),
                not_set: l.text(MessageId::QUICK_MENU_NOT_SET).to_string(),
                add_opener: l.text(MessageId::QUICK_MENU_ADD_OPENER).to_string(),
                change_opener: l.text(MessageId::QUICK_MENU_CHANGE_OPENER).to_string(),
                tabs: l.text(MessageId::QUICK_MENU_TABS).to_string(),
                edit_tools: l.text(MessageId::QUICK_MENU_EDIT_TOOLS).to_string(),
                add_tab: l.text(MessageId::QUICK_MENU_ADD_TAB_BUTTON).to_string(),
                delete_menu: l.text(MessageId::QUICK_MENU_DELETE_MENU).to_string(),
                remove_opener: l.text(MessageId::QUICK_MENU_REMOVE_OPENER).to_string(),
                remove_tab: l.text(MessageId::QUICK_MENU_REMOVE_TAB).to_string(),
                or_finger_tap: l.text(MessageId::QUICK_MENU_OR_FINGER_TAP).to_string(),
                or_apple_pencil: l.text(MessageId::QUICK_MENU_OR_APPLE_PENCIL).to_string(),
                pen_button_note: l.text(MessageId::QUICK_MENU_PEN_BUTTON_NOTE).to_string(),
                show_only_while_held: l.text(MessageId::QUICK_MENU_SHOW_ONLY_WHILE_HELD).to_string(),
                cancel: l.text(MessageId::COMMON_CANCEL).to_string(),
                replace: l.text(MessageId::QUICK_MENU_REPLACE_OPENER).to_string(),
            },
        }
    }

    pub(crate) fn next_quick_menu_id(&self) -> Result<u32, String> {
        let used: HashSet<u32> = self.effective_quick_menus().iter().map(|m| m.id).collect();
        alloc_quick_menu_id(&used, 2)
    }

    pub(crate) fn next_quick_menu_toolbar_id(&self) -> Result<u32, String> {
        let used: HashSet<u32> = self
            .effective_quick_menus()
            .iter()
            .flat_map(|m| &m.tabs)
            .filter_map(|t| match t.content {
                QuickMenuTabContent::Toolbar { id, .. } => Some(id),
                QuickMenuTabContent::Panel { .. } => None,
            })
            .collect();
        alloc_quick_menu_id(&used, 1)
    }

    fn key_claimed_by_non_menu(&self, chord: &KeyChord, platform: Platform) -> bool {
        let all = crate::shortcuts::definitions(platform);
        all.iter().any(|(d, _)| {
            d.target.is_none()
                && (self.keys(&d.id).contains(chord)
                    || (self.shortcuts.contains_key(&d.id) && self.base_keys(&d.id).contains(chord)))
        }) || self.hold_keys(platform).iter().any(|h| h.key == *chord && !h.actions.is_empty())
            || (self.hold_keys.is_some() && self.default_hold_keys(platform).iter().any(|h| h.key == *chord))
            || self.shortcuts.values().any(|keys| keys.contains(chord))
    }

    fn gesture_default_available(&self, trigger: &str) -> bool {
        !self.gestures.contains_key(trigger)
            && !self.pen_buttons.contains_key(trigger)
            && self.gesture_default(trigger).is_empty()
    }

    pub fn quick_menu_keys(&self, menu_id: u32, platform: Platform) -> Vec<KeyChord> {
        self.effective_quick_menus()
            .iter()
            .find(|m| m.id == menu_id)
            .map(|menu| {
                self.quick_menu_openers(menu, platform)
                    .into_iter()
                    .filter_map(|opener| match opener {
                        QuickMenuOpener::Key { chord } => Some(chord),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(crate) fn quick_menu_definition(
        &self,
        menu: &QuickMenu,
        l: &Localizer,
    ) -> crate::shortcuts::ShortcutDefinition {
        crate::shortcuts::ShortcutDefinition {
            id: quick_menu_action_id(menu.id),
            label: crate::shortcuts::ShortcutLabel::Literal(menu.first_tab_name(l)),
            action: crate::shortcuts::ShortcutAction::Action {
                action: Box::new(UiAction::QuickMenu {
                    action: QuickMenuAction::Toggle { menu: menu.id, origin: None },
                }),
            },
            repeat: false,
            scope: crate::shortcuts::BindingScope::Canvas,
            target: None,
        }
    }

    fn explicit_opener_claimed_elsewhere(&self, menu_id: u32, opener: &QuickMenuOpener) -> bool {
        self.quick_menus.as_deref().unwrap_or(&[]).iter().any(|m| {
            m.id != menu_id && m.openers.as_deref().is_some_and(|list| list.contains(opener))
        })
    }

    pub fn quick_menu_default_keys(&self, menu_id: u32, _platform: Platform) -> Vec<KeyChord> {
        let shift = Modifiers { shift: true, ..Modifiers::default() };
        match menu_id {
            STARTER_QUICK_MENU_ID => vec![KeyChord::new("y", Modifiers::default())],
            COLOR_QUICK_MENU_ID => vec![KeyChord::new("c", shift)],
            LAYERS_QUICK_MENU_ID => vec![KeyChord::new("l", shift)],
            _ => Vec::new(),
        }
    }

    fn quick_menu_own_openers(&self, menu: &QuickMenu, platform: Platform) -> Vec<QuickMenuOpener> {
        if let Some(openers) = &menu.openers {
            return openers.clone();
        }
        let mut defaults: Vec<_> = self
            .quick_menu_default_keys(menu.id, platform)
            .into_iter()
            .filter(|chord| !self.key_claimed_by_non_menu(chord, platform))
            .map(|chord| QuickMenuOpener::Key { chord })
            .filter(|key| !self.explicit_opener_claimed_elsewhere(menu.id, key))
            .collect();
        if menu.id != STARTER_QUICK_MENU_ID {
            return defaults;
        }
        if !self.explicit_opener_claimed_elsewhere(menu.id, &QuickMenuOpener::RightClick) {
            defaults.push(QuickMenuOpener::RightClick);
        }
        let upper = QuickMenuOpener::Gesture { trigger: "pen.button.secondary".into() };
        if self.gesture_default_available("pen.button.secondary")
            && !self.explicit_opener_claimed_elsewhere(menu.id, &upper)
        {
            defaults.push(upper);
        }
        defaults
    }

    pub fn quick_menu_openers(&self, menu: &QuickMenu, platform: Platform) -> Vec<QuickMenuOpener> {
        let mut openers = self.quick_menu_own_openers(menu, platform);
        let right_click = self.plain_right_click_pans(platform);
        openers.retain(|opener| match opener {
            QuickMenuOpener::Key { .. } => true,
            QuickMenuOpener::RightClick => right_click,
            QuickMenuOpener::Gesture { trigger } => triggers(platform).any(|t| t.id == trigger),
        });
        openers
    }

    fn quick_menu_for_opener(&self, opener: &QuickMenuOpener, platform: Platform) -> Option<u32> {
        self.effective_quick_menus()
            .iter()
            .find(|m| self.quick_menu_openers(m, platform).contains(opener))
            .map(|m| m.id)
    }

    pub fn quick_menu_for_key(&self, chord: &KeyChord, platform: Platform) -> Option<u32> {
        self.quick_menu_for_opener(&QuickMenuOpener::Key { chord: chord.clone() }, platform)
    }

    pub fn quick_menu_for_right_click(&self, platform: Platform) -> Option<u32> {
        self.quick_menu_for_opener(&QuickMenuOpener::RightClick, platform)
    }

    pub fn quick_menu_for_gesture(&self, trigger: &str, platform: Platform) -> Option<u32> {
        self.quick_menu_for_opener(&QuickMenuOpener::Gesture { trigger: trigger.to_owned() }, platform)
    }

    pub fn format_quick_menu_openers(&self, menu: &QuickMenu, platform: Platform, l: &Localizer) -> String {
        let openers = self.quick_menu_openers(menu, platform);
        if openers.is_empty() {
            l.text(MessageId::QUICK_MENU_NOT_SET).to_string()
        } else {
            openers.iter().map(|o| o.localized_label(platform, l)).collect::<Vec<_>>().join(" · ")
        }
    }

    pub(crate) fn steal_quick_menu_opener(
        &mut self,
        opener: &QuickMenuOpener,
        platform: Platform,
    ) -> Vec<u32> {
        let owner_ids: Vec<u32> = self
            .effective_quick_menus()
            .iter()
            .filter(|m| self.quick_menu_own_openers(m, platform).contains(opener))
            .map(|m| m.id)
            .collect();
        let mut stolen = Vec::with_capacity(owner_ids.len());
        for id in owner_ids {
            let removed = self
                .edit_quick_menu_openers(id, platform, |list| {
                    let before = list.len();
                    list.retain(|o| o != opener);
                    list.len() != before
                })
                .unwrap_or(false);
            if removed {
                stolen.push(id);
            }
        }
        stolen
    }

    pub fn shortcut_definitions(
        &self,
        platform: Platform,
        l: &Localizer,
    ) -> Vec<(crate::shortcuts::ShortcutDefinition, crate::shortcuts::ShortcutSection)> {
        let mut rows = crate::shortcuts::definitions(platform).to_vec();
        for menu in self.effective_quick_menus().iter() {
            rows.push((self.quick_menu_definition(menu, l), crate::shortcuts::ShortcutSection::Tools));
        }
        rows
    }

    pub fn project_quick_menu_panels(&self, l: &Localizer) -> Arc<[PanelConfig]> {
        self.effective_quick_menus()
            .iter()
            .flat_map(|menu| menu.tabs.iter().filter_map(|tab| tab.panel_config(l)))
            .collect::<Vec<_>>()
            .into()
    }

    pub fn quick_menu_picker_groups(
        &self,
        layout: &DockLayout,
        menu_id: Option<u32>,
        l: &Localizer,
    ) -> Vec<QuickMenuPickerGroup> {
        let existing_panels: HashSet<Panel> = menu_id
            .and_then(|id| self.effective_quick_menus().iter().find(|m| m.id == id).cloned())
            .map(|menu| {
                menu.tabs
                    .iter()
                    .filter_map(|tab| match tab.content {
                        QuickMenuTabContent::Panel { panel } => Some(panel),
                        QuickMenuTabContent::Toolbar { .. } => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let starter_bar = starter_quick_menu().tabs.into_iter().next().unwrap();
        let mut toolbars = vec![
            QuickMenuPickerItem {
                tab: QuickMenuNewTab::NewToolbar,
                title: l.text(MessageId::QUICK_MENU_NEW_TOOLBAR).to_string(),
                icon: "new-toolbar",
                preview: QuickMenuTabPreview::Toolbar { width: 0.0, height: 0.0, tiles: Vec::new() },
                already_added: false,
            },
            QuickMenuPickerItem {
                tab: QuickMenuNewTab::StarterToolbar,
                title: starter_bar.title(l),
                icon: starter_bar.icon(),
                preview: starter_bar.preview(),
                already_added: false,
            },
        ];
        for panel in layout.panels.iter().filter(|p| p.id.kind() == PanelKind::Tiles && !matches!(p.id, Panel::QuickMenuToolbar(_))) {
            let style = if panel.tile_style == TileStyle::Small { TileStyle::Medium } else { panel.tile_style };
            toolbars.push(QuickMenuPickerItem {
                tab: QuickMenuNewTab::CopyToolbar { source: panel.id },
                title: panel.title_localized(l),
                icon: panel.icon(),
                preview: QuickMenuTab::preview_toolbar(panel.tiles(), style),
                already_added: false,
            });
        }
        let mut groups = Vec::with_capacity(1 + QUICK_MENU_PANEL_GROUPS.len());
        groups.push(QuickMenuPickerGroup {
            title: l.text(MessageId::QUICK_MENU_GROUP_TOOLBARS).to_string(),
            items: toolbars,
        });
        for &(title_id, panels) in QUICK_MENU_PANEL_GROUPS {
            let items = panels
                .iter()
                .map(|&panel| QuickMenuPickerItem {
                    tab: QuickMenuNewTab::Panel { panel },
                    title: panel.localized_label(l).to_string(),
                    icon: panel.icon(),
                    preview: QuickMenuTabPreview::Panel { panel },
                    already_added: existing_panels.contains(&panel),
                })
                .collect();
            groups.push(QuickMenuPickerGroup {
                title: l.text(title_id).to_string(),
                items,
            });
        }
        groups
    }

    pub fn quick_menu_add_tab_sections(
        &self,
        layout: &DockLayout,
        menu_id: Option<u32>,
        l: &Localizer,
    ) -> Vec<Vec<ContextMenuItem>> {
        let action_for = |tab: QuickMenuNewTab| match menu_id {
            Some(menu) => UiAction::QuickMenu { action: QuickMenuAction::AddTab { menu, tab } },
            None => UiAction::QuickMenu { action: QuickMenuAction::CreateMenu { tab } },
        };
        self.quick_menu_picker_groups(layout, menu_id, l)
            .into_iter()
            .map(|group| {
                group
                    .items
                    .into_iter()
                    .map(|entry| ContextMenuItem {
                        icon: Some(Arc::from(entry.icon)),
                        selected: entry.already_added.then_some(true),
                        enabled: !entry.already_added,
                        ..ContextMenuItem::command(entry.title, action_for(entry.tab))
                    })
                    .collect()
            })
            .collect()
    }

    pub(crate) fn quick_menu_context_menu(
        &self,
        layout: &DockLayout,
        target: ContextTarget,
        l: &Localizer,
    ) -> Option<Result<ContextMenu, String>> {
        let menus = self.effective_quick_menus();
        let quick_menu_section = |menu: &QuickMenu, tab: &QuickMenuTab, panel: Panel| -> Vec<ContextMenuItem> {
            let mut items = Vec::new();
            if tab.size.is_some() {
                items.push(ContextMenuItem::command(
                    l.text(MessageId::QUICK_MENU_RESET_SIZE_MENU).to_string(),
                    UiAction::QuickMenu {
                        action: QuickMenuAction::SetTabSize { menu: menu.id, tab: tab.key(), size: None },
                    },
                ));
            }
            items.push(ContextMenuItem::submenu(
                &l.text(MessageId::QUICK_MENU_ADD_TAB_MENU),
                self.quick_menu_add_tab_sections(layout, Some(menu.id), l),
            ));
            if menu.tabs.len() > 1 {
                items.push(ContextMenuItem::command(
                    l.text(MessageId::QUICK_MENU_REMOVE_TAB_MENU).to_string(),
                    UiAction::QuickMenu { action: QuickMenuAction::RemoveTab { menu: menu.id, panel } },
                ));
            }
            items.push(ContextMenuItem::command(
                l.text(MessageId::QUICK_MENU_SETTINGS_MENU).to_string(),
                UiAction::QuickMenu { action: QuickMenuAction::OpenSettings { menu: menu.id } },
            ));
            items
        };
        let toolbar_styles = |menu: u32, toolbar: u32, current: TileStyle| -> Vec<ContextMenuItem> {
            TileStyle::ALL
                .into_iter()
                .map(|style| {
                    ContextMenuItem::command(
                        style.localized_label(l).to_string(),
                        UiAction::QuickMenu {
                            action: QuickMenuAction::SetToolbarStyle { menu, toolbar, style },
                        },
                    )
                    .radio(current == style)
                })
                .collect()
        };
        if let ContextTarget::Tile { panel: panel @ Panel::QuickMenuToolbar(toolbar_id), tile } = target {
            let menu = menus.iter().find(|m| m.tab_for_panel(panel).is_some())?;
            let tab = menu.tab_for_panel(panel)?;
            let QuickMenuTabContent::Toolbar { tile_style, tiles, .. } = &tab.content else {
                return None;
            };
            let Some(t) = tiles.iter().find(|t| t.id == tile) else {
                return Some(Err("The tool no longer exists".into()));
            };
            return Some(Ok(ContextMenu {
                title: tool_choice_localized(t.control, l).label,
                sections: vec![
                    vec![
                        ContextMenuItem::command(
                            l.text(MessageId::WORKSPACE_REMOVE_TOOL_MENU).to_string(),
                            UiAction::QuickMenu {
                                action: QuickMenuAction::RemoveTile { menu: menu.id, toolbar: toolbar_id, tile },
                            },
                        ),
                        ContextMenuItem::edit(
                            l.text(MessageId::WORKSPACE_INSERT_TOOLS_MENU).to_string(),
                            CustomizationAction::InsertTools { panel, before: Some(tile) },
                        ),
                        ContextMenuItem::edit(
                            l.text(MessageId::WORKSPACE_ADD_TOOLS_MENU).to_string(),
                            CustomizationAction::InsertTools { panel, before: None },
                        ),
                    ],
                    toolbar_styles(menu.id, toolbar_id, *tile_style),
                    quick_menu_section(menu, tab, panel),
                ],
            }));
        }
        let (menu, panel) = match target {
            ContextTarget::QuickMenuTab { menu: menu_id, panel } => (menus.iter().find(|m| m.id == menu_id)?, panel),
            ContextTarget::Ribbon { panel: panel @ Panel::QuickMenuToolbar(_) }
            | ContextTarget::Panel { panel: panel @ Panel::QuickMenuToolbar(_) } => {
                (menus.iter().find(|m| m.tab_for_panel(panel).is_some())?, panel)
            }
            _ => return None,
        };
        let tab = menu.tab_for_panel(panel)?;
        let sections = match (panel, &tab.content) {
            (Panel::QuickMenuToolbar(toolbar_id), QuickMenuTabContent::Toolbar { tile_style, .. }) => vec![
                vec![ContextMenuItem::edit(
                    l.text(MessageId::WORKSPACE_ADD_TOOLS_MENU).to_string(),
                    CustomizationAction::InsertTools { panel, before: None },
                )],
                toolbar_styles(menu.id, toolbar_id, *tile_style),
                quick_menu_section(menu, tab, panel),
            ],
            _ => vec![quick_menu_section(menu, tab, panel)],
        };
        Some(Ok(ContextMenu { title: tab.title(l), sections }))
    }

    pub(crate) fn append_add_to_quick_menu(
        &self,
        layout: &DockLayout,
        target: ContextTarget,
        platform: Platform,
        l: &Localizer,
        menu: &mut ContextMenu,
    ) {
        let source = match target {
            ContextTarget::Panel { panel } | ContextTarget::Ribbon { panel }
                if !matches!(panel, Panel::QuickMenuToolbar(_)) =>
            {
                Some(panel)
            }
            ContextTarget::Group { group } => layout
                .group_panels(group)
                .ok()
                .filter(|p| p.len() == 1)
                .map(|p| p[0])
                .filter(|p| !matches!(p, Panel::QuickMenuToolbar(_))),
            _ => None,
        };
        let Some(source) = source else { return };
        let tab = if source.kind() == PanelKind::Tiles {
            QuickMenuNewTab::CopyToolbar { source }
        } else {
            QuickMenuNewTab::Panel { panel: source }
        };
        let mut entries: Vec<ContextMenuItem> = self
            .effective_quick_menus()
            .iter()
            .map(|qm| {
                let mut item = ContextMenuItem::command(
                    qm.row_title(l),
                    UiAction::QuickMenu { action: QuickMenuAction::AddTab { menu: qm.id, tab: tab.clone() } },
                );
                item.hint = self.format_quick_menu_openers(qm, platform, l);
                item
            })
            .collect();
        entries.push(ContextMenuItem::command(
            l.text(MessageId::QUICK_MENU_NEW_MENU).to_string(),
            UiAction::QuickMenu { action: QuickMenuAction::CreateMenu { tab } },
        ));
        menu.sections.push(vec![ContextMenuItem::submenu(
            &l.text(MessageId::QUICK_MENU_ADD_TO_MENU),
            vec![entries],
        )]);
    }
}
