use crate::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

pub const STARTER_QUICK_MENU_ID: u32 = 1;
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
    pub fn is_valid(&self) -> bool {
        match self {
            Self::Key { chord } => chord.validate_for(false).is_ok(),
            Self::RightClick => true,
            Self::Gesture { trigger } => crate::GESTURE_TRIGGERS.iter().any(|t| t.id == trigger),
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum QuickMenuTabContent {
    Panel {
        panel: Panel,
    },
    Toolbar {
        id: u32,
        name: String,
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
                let name = clean_quick_menu_toolbar_name(&name)?;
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
            QuickMenuTabContent::Toolbar { name, .. } => name.clone(),
        }
    }

    pub fn panel_config(&self) -> Option<PanelConfig> {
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
            content: PanelContent::Toolbar { name: Some(name.clone()), tiles: tiles.clone() },
            zen: false,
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
        clean.push(QuickMenu { id: menu.id, tabs, openers });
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

    pub fn is_unmodified_starter(&self) -> bool {
        if self.id != STARTER_QUICK_MENU_ID || self.openers.is_some() {
            return false;
        }
        let reference = starter_quick_menu(&Localizer::shared(UiLanguage::English));
        self.tabs.len() == reference.tabs.len()
            && self.tabs.iter().zip(&reference.tabs).all(|(a, b)| {
                a.size == b.size
                    && match (&a.content, &b.content) {
                        (QuickMenuTabContent::Panel { panel: pa }, QuickMenuTabContent::Panel { panel: pb }) => pa == pb,
                        (
                            QuickMenuTabContent::Toolbar { id: ia, icon: ica, tile_style: sa, tiles: ta, .. },
                            QuickMenuTabContent::Toolbar { id: ib, icon: icb, tile_style: sb, tiles: tb, .. },
                        ) => ia == ib && ica == icb && sa == sb && ta == tb,
                        _ => false,
                    }
            })
    }

    pub fn toolbar_grid_width(tiles: &[ToolbarTile], style: TileStyle) -> f32 {
        if tiles.is_empty() {
            return 174.;
        }
        let n = tiles.len();
        let cols = if style.label_lines() > 0 {
            n.clamp(1, 3)
        } else if n <= 3 {
            n
        } else if n <= 9 {
            3
        } else {
            4
        };
        cols as f32 * style.size()[0] + cols.saturating_sub(1) as f32 * style.gap() + 2. * TOOLBAR_PADDING
    }
}

pub fn starter_quick_menu(l: &Localizer) -> QuickMenu {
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
        ToolbarControl::Color,
        ToolbarControl::Panel { panel: Panel::Brushes },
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
                    name: l.text(MessageId::QUICK_MENU_STARTER_NAME).to_string(),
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
                    name: l.text(MessageId::WORKSPACE_PANEL_TOOLBAR).to_string(),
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
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum QuickMenuNewTab {
    Panel { panel: Panel },
    NewToolbar,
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
    RenameToolbar { menu: u32, toolbar: u32, name: String },
    RemoveTile { menu: u32, toolbar: u32, tile: u32 },
    MoveTile { menu: u32, toolbar: u32, tile: u32, before: Option<u32> },
    InsertControl { menu: u32, toolbar: u32, before: Option<u32>, control: ToolbarControl },
    OpenSettings { menu: u32 },
    ReleaseHold {
        source: QuickMenuHoldSource,
        #[serde(default)]
        pick: Option<Box<UiAction>>,
        moved: bool,
        held_long: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum QuickMenuHoldSource {
    Key { key: String },
    PenButton { button: PenButton }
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
    Opener { menu: u32, index: usize, opener: QuickMenuOpener },
    Menu { index: usize, menu: QuickMenu, saved_tab: Option<QuickMenuTabKey> },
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
    pub opened_tab: Option<QuickMenuTabKey>,
    pub pre_drag_tab: Option<(u32, QuickMenuTabKey)>,
    pub top_left: Option<[f32; 2]>,
    pub last_pointer: Option<[f32; 2]>,
    pub hold: Option<(QuickMenuHoldSource, u32)>,
    pub right_click: Option<RightClickTrack>,
    pub tap_midpoint: Option<[f32; 2]>,
    pub tap_count: usize,
    pub closed_by_touch_down: Option<u32>,
    pub undo: Option<(u64, QuickMenuUndo)>,
    pub next_undo_id: u64,
    pub interaction: Option<QuickMenuInteraction>,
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

pub fn control_closes_quick_menu(control: ToolbarControl) -> bool {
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

pub fn quick_menu_panel_pick_closes(panel: Panel, action: &UiAction) -> bool {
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

impl Settings {
    pub fn effective_quick_menus(&self, l: &Localizer) -> std::borrow::Cow<'_, [QuickMenu]> {
        match &self.quick_menus {
            Some(menus) => std::borrow::Cow::Borrowed(menus.as_slice()),
            None => std::borrow::Cow::Owned(vec![starter_quick_menu(l)]),
        }
    }

    pub fn has_starter_quick_menu(&self) -> bool {
        match &self.quick_menus {
            None => true,
            Some(menus) => menus.iter().any(|m| m.id == STARTER_QUICK_MENU_ID),
        }
    }

    pub(crate) fn ensure_quick_menus_materialized(&mut self, l: &Localizer) -> &mut Vec<QuickMenu> {
        self.quick_menus.get_or_insert_with(|| vec![starter_quick_menu(l)])
    }

    pub(crate) fn edit_quick_menu_openers(
        &mut self,
        menu_id: u32,
        platform: Platform,
        l: &Localizer,
        edit: impl FnOnce(&mut Vec<QuickMenuOpener>) -> bool,
    ) -> Result<bool, String> {
        let mut openers = self
            .effective_quick_menus(l)
            .iter()
            .find(|m| m.id == menu_id)
            .map(|m| self.quick_menu_openers(m, platform))
            .ok_or("Unknown quick menu")?;
        if !edit(&mut openers) {
            return Ok(false);
        }
        let menu = self
            .ensure_quick_menus_materialized(l)
            .iter_mut()
            .find(|m| m.id == menu_id)
            .ok_or("Unknown quick menu")?;
        menu.openers = Some(openers);
        Ok(true)
    }

    pub(crate) fn opener_claimed_by_other(
        &self,
        menu_id: u32,
        opener: &QuickMenuOpener,
        platform: Platform,
        l: &Localizer,
    ) -> bool {
        match opener {
            QuickMenuOpener::Key { chord } => {
                !self.conflicts_localized(&quick_menu_action_id(menu_id), chord, platform, l).is_empty()
            }
            QuickMenuOpener::RightClick => self
                .quick_menu_for_right_click(platform, l)
                .is_some_and(|other| other != menu_id),
            QuickMenuOpener::Gesture { trigger } => {
                !self.gesture_binding(trigger).is_empty()
                    || !self.pen_actions(trigger).is_empty()
                    || self
                        .quick_menu_for_gesture(trigger, platform, l)
                        .is_some_and(|other| other != menu_id)
            }
        }
    }

    pub(crate) fn next_quick_menu_id(&self, l: &Localizer) -> Result<u32, String> {
        let used: HashSet<u32> = self.effective_quick_menus(l).iter().map(|m| m.id).collect();
        alloc_quick_menu_id(&used, 2)
    }

    pub(crate) fn next_quick_menu_toolbar_id(&self, l: &Localizer) -> Result<u32, String> {
        let used: HashSet<u32> = self
            .effective_quick_menus(l)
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

    fn right_click_default_available(&self, platform: Platform) -> bool {
        if self.keymap.as_ref().is_some_and(|k| k.id == "clip-studio") {
            return false;
        }
        let right_key = KeyChord::new(crate::shortcuts::RIGHT_MOUSE_BUTTON, Modifiers::default());
        if self.shortcuts.values().any(|keys| keys.contains(&right_key)) {
            return false;
        }
        if let Some(holds) = &self.hold_keys {
            let default_right = self.default_hold_keys(platform).into_iter().find(|h| h.key == right_key);
            let current_right = holds.iter().find(|h| h.key == right_key).cloned();
            if current_right != default_right {
                return false;
            }
        }
        true
    }

    fn gesture_default_available(&self, trigger: &str) -> bool {
        !self.gestures.contains_key(trigger)
            && !self.pen_buttons.contains_key(trigger)
            && self.gesture_default(trigger).is_empty()
    }

    pub fn quick_menu_keys(&self, menu_id: u32, platform: Platform, l: &Localizer) -> Vec<KeyChord> {
        self.effective_quick_menus(l)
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

    pub fn quick_menu_openers(&self, menu: &QuickMenu, platform: Platform) -> Vec<QuickMenuOpener> {
        if let Some(openers) = &menu.openers {
            return openers.clone();
        }
        if menu.id != STARTER_QUICK_MENU_ID {
            return Vec::new();
        }
        let mut defaults = Vec::with_capacity(3);
        let y_chord = KeyChord::new("y", Modifiers::default());
        let y = QuickMenuOpener::Key { chord: y_chord.clone() };
        if !self.key_claimed_by_non_menu(&y_chord, platform) && !self.explicit_opener_claimed_elsewhere(menu.id, &y) {
            defaults.push(y);
        }
        if self.right_click_default_available(platform)
            && !self.explicit_opener_claimed_elsewhere(menu.id, &QuickMenuOpener::RightClick)
        {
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

    fn quick_menu_for_opener(&self, opener: &QuickMenuOpener, platform: Platform, l: &Localizer) -> Option<u32> {
        self.effective_quick_menus(l)
            .iter()
            .find(|m| self.quick_menu_openers(m, platform).contains(opener))
            .map(|m| m.id)
    }

    pub fn quick_menu_for_key(&self, chord: &KeyChord, platform: Platform, l: &Localizer) -> Option<u32> {
        self.quick_menu_for_opener(&QuickMenuOpener::Key { chord: chord.clone() }, platform, l)
    }

    pub fn quick_menu_for_right_click(&self, platform: Platform, l: &Localizer) -> Option<u32> {
        self.quick_menu_for_opener(&QuickMenuOpener::RightClick, platform, l)
    }

    pub fn quick_menu_for_gesture(&self, trigger: &str, platform: Platform, l: &Localizer) -> Option<u32> {
        self.quick_menu_for_opener(&QuickMenuOpener::Gesture { trigger: trigger.to_owned() }, platform, l)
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
        l: &Localizer,
    ) -> Vec<u32> {
        let owner_ids: Vec<u32> = self
            .effective_quick_menus(l)
            .iter()
            .filter(|m| self.quick_menu_openers(m, platform).contains(opener))
            .map(|m| m.id)
            .collect();
        let mut stolen = Vec::with_capacity(owner_ids.len());
        for id in owner_ids {
            if self.edit_quick_menu_openers(id, platform, l, |list| {
                let before = list.len();
                list.retain(|o| o != opener);
                list.len() != before
            }).unwrap_or(false) {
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
        for menu in self.effective_quick_menus(l).iter() {
            rows.push((self.quick_menu_definition(menu, l), crate::shortcuts::ShortcutSection::Tools));
        }
        rows
    }

    pub fn project_quick_menu_panels(&self, l: &Localizer) -> Arc<[PanelConfig]> {
        self.effective_quick_menus(l)
            .iter()
            .flat_map(|menu| menu.tabs.iter().filter_map(QuickMenuTab::panel_config))
            .collect::<Vec<_>>()
            .into()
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
        let panels = Panel::ALL
            .into_iter()
            .filter(|p| p.kind() == PanelKind::Content)
            .map(|panel| {
                ContextMenuItem::command(
                    panel.localized_label(l).to_string(),
                    action_for(QuickMenuNewTab::Panel { panel }),
                )
            })
            .collect();
        let mut toolbars = vec![ContextMenuItem::command(
            l.text(MessageId::QUICK_MENU_NEW_TOOLBAR).to_string(),
            action_for(QuickMenuNewTab::NewToolbar),
        )];
        for panel in layout.panels.iter().filter(|p| p.id.kind() == PanelKind::Tiles) {
            toolbars.push(ContextMenuItem::command(
                panel.title_localized(l),
                action_for(QuickMenuNewTab::CopyToolbar { source: panel.id }),
            ));
        }
        vec![panels, toolbars]
    }

    pub(crate) fn quick_menu_context_menu(
        &self,
        layout: &DockLayout,
        target: ContextTarget,
        l: &Localizer,
    ) -> Option<Result<ContextMenu, String>> {
        let menus = self.effective_quick_menus(l);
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
            .effective_quick_menus(l)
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
