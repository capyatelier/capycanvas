use crate::{Bounds, DockLayout, Edge, ToolbarControl, WorkspacePreset};
use serde::{Deserialize, Serialize};

pub fn phone_window(viewport: [f32; 2]) -> bool {
    viewport.iter().all(|v| v.is_finite() && *v > 0.) && viewport[0].min(viewport[1]) < 480.
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "control", rename_all = "snake_case")]
pub enum PhoneTileKind {
    Menu,
    Capy,
    Control(ToolbarControl),
}

impl PhoneTileKind {
    pub const fn control(self) -> Option<ToolbarControl> {
        match self {
            Self::Control(control) => Some(control),
            Self::Menu | Self::Capy => None,
        }
    }

    pub const fn removable(self) -> bool {
        !matches!(self, Self::Menu)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneGridTile {
    pub id: u32,
    #[serde(flatten)]
    pub kind: PhoneTileKind,
}

impl PhoneGridTile {
    pub const fn new(id: u32, kind: PhoneTileKind) -> Self {
        Self { id, kind }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneGridLayout {
    #[serde(default, deserialize_with = "crate::lenient::vec")]
    pub tiles: Vec<PhoneGridTile>,
    #[serde(default, deserialize_with = "crate::lenient::or_default")]
    pub tool_settings_bar: bool,
}

impl PhoneGridLayout {
    pub(crate) fn is_legal(&self) -> bool {
        if self.tiles.is_empty() || self.tiles.len() > PhoneLayout::MAX_TILES {
            return false;
        }
        let mut ids = std::collections::BTreeSet::new();
        let mut menu_count = 0usize;
        let mut capy_count = 0usize;
        for tile in &self.tiles {
            if tile.id == 0 || !ids.insert(tile.id) {
                return false;
            }
            match tile.kind {
                PhoneTileKind::Menu => menu_count += 1,
                PhoneTileKind::Capy => capy_count += 1,
                PhoneTileKind::Control(control) => {
                    if !tool_allowed(control) || control.validate_admission().is_err() {
                        return false;
                    }
                }
            }
        }
        menu_count == 1 && capy_count <= 1
    }
}

pub(crate) fn deserialize_optional_phone_grid<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<PhoneGridLayout>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    let serde_json::Value::Object(_) = &value else {
        return Ok(None);
    };
    let Ok(mut grid) = serde_json::from_value::<PhoneGridLayout>(value) else {
        return Ok(None);
    };
    grid.tiles.retain(|tile| match tile.kind {
        PhoneTileKind::Menu | PhoneTileKind::Capy => true,
        PhoneTileKind::Control(control) => tool_allowed(control) && control.validate_admission().is_ok(),
    });
    Ok(grid.is_legal().then_some(grid))
}

pub fn phone_grid_shape(n: usize, max_cols: usize) -> (usize, usize) {
    if n == 0 {
        return (0, 0);
    }
    let c_max = max_cols.clamp(1, PhoneLayout::MAX_COLS);
    for cols in (1..=c_max).rev() {
        if n.is_multiple_of(cols) {
            let rows = n / cols;
            if cols >= rows {
                return (cols, rows);
            }
        }
    }
    let rows = n.div_ceil(c_max);
    let cols = n.div_ceil(rows);
    (cols, rows)
}

pub fn phone_grid_cell_position(
    index: usize,
    cols: usize,
    rows: usize,
    landscape: bool,
    swapped: bool,
) -> (usize, usize) {
    if cols == 0 || rows == 0 {
        return (0, 0);
    }
    let r = index / cols;
    let c = index % cols;
    if !landscape {
        (c, r)
    } else {
        let col_idx = if swapped { rows.saturating_sub(1).saturating_sub(r) } else { r };
        (col_idx, c)
    }
}

pub(crate) fn tool_allowed(control: ToolbarControl) -> bool {
    !control.is_component() && control != ToolbarControl::Divider
}

pub(crate) fn picker_control_to_phone_tile(control: ToolbarControl) -> PhoneTileKind {
    if control == (ToolbarControl::Command { command: crate::CommandId::ZenMode }) {
        PhoneTileKind::Capy
    } else {
        PhoneTileKind::Control(control)
    }
}

pub type CommandSearchPlacement = Bounds;
impl<R: layer_render::CanvasRenderer> crate::UiSession<R> {
    pub fn command_search_placement(&self, viewport: [f32; 2]) -> CommandSearchPlacement {
        self.command_search_placement_in(
            viewport,
            Bounds { x: 0., y: 0., width: viewport[0], height: viewport[1] },
        )
    }

    pub fn command_search_placement_in(&self, _viewport: [f32; 2], visible: Bounds) -> CommandSearchPlacement {
        if let Some(phone) = self.phone_layout() {
            let sheet = phone.sheet_layout(false);
            return sheet.expanded.intersection(visible).unwrap_or(sheet.expanded);
        }
        let mut placement = crate::COMMAND_SEARCH_STYLE.placement([visible.width, visible.height], visible, false);
        placement.x += visible.x;
        placement.y += visible.y;
        placement
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhonePagerPending {
    pub seq: u64,
    pub from: String,
    pub target: String,
    pub from_index: usize,
    pub target_index: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhoneWorkspaceSwitchOutcome {
    Committed,
    Refused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneWorkspaceSwitchEvent {
    pub seq: u64,
    pub from_index: usize,
    pub target_index: usize,
    pub outcome: PhoneWorkspaceSwitchOutcome,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SystemBars {
    pub status_visible: bool,
    pub light_icons: bool,
}

impl SystemBars {
    pub fn for_phone(
        platform: crate::Platform,
        device_class: crate::DeviceClass,
        phone: Option<&PhoneLayout>,
        in_gallery: bool,
        theme: crate::Theme,
    ) -> Self {
        let status_visible = platform.native_phone_system_bars()
            && device_class == crate::DeviceClass::Phone
            && phone.is_some_and(|p| !p.landscape && (in_gallery || !p.hidden));
        Self {
            status_visible,
            light_icons: matches!(theme, crate::Theme::Dark),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PhoneWindowInsets {
    pub insets: [f32; 4],
    pub corners: [f32; 4],
    pub safe_area: [f32; 4],
    pub gesture_insets: [f32; 4],
    pub bars_visible: bool,
    pub status_bar_top: f32,
    pub keyboard: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PhoneWindowMetrics {
    pub native: [f32; 2],
    pub native_counts: [u32; 2],
    pub insets: [f32; 4],
    pub corners: [f32; 4],
    pub safe_area: [f32; 4],
    pub gesture_insets: [f32; 4],
    pub bars_visible: bool,
    pub status_bar_top: f32,
    pub movable: bool,
    pub keyboard: f32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhoneState {
    pub(crate) platform: Option<crate::Platform>,
    #[serde(skip)]
    pub device_class: crate::DeviceClass,
    pub preset: WorkspacePreset,
    pub insets: [f32; 4],
    pub corners: [f32; 4],
    pub safe_area: [f32; 4],
    pub gesture_insets: [f32; 4],
    pub bars_visible: bool,
    #[serde(skip)]
    pub status_bar_top: f32,
    #[serde(skip)]
    pub(crate) portrait_status_bar: f32,
    #[serde(skip)]
    pub(crate) insets_landscape: bool,
    pub keyboard: f32,
    #[serde(skip)]
    pub(crate) keyboard_phone: Option<bool>,
    pub native: [f32; 2],
    pub native_counts: [u32; 2],
    pub movable: bool,
    pub hidden: bool,
    pub menu: bool,
    #[serde(skip)]
    pub sheet: Option<PhoneSheetKind>,
    #[serde(skip)]
    pub sheet_serial: u64,
    #[serde(skip)]
    pub menu_serial: u64,
    #[serde(flatten, skip_deserializing)]
    pub menu_navigation: PhoneMenuNavigation,
    pub swapped: bool,
    pub slider: Option<(ToolbarControl, f32, crate::ToolbarContext)>,
    #[serde(skip)]
    pub turn_generation: u64,
    #[serde(skip)]
    pub pending_workspace_switch: Option<PhonePagerPending>,
    #[serde(skip)]
    pub last_workspace_switch: Option<PhoneWorkspaceSwitchEvent>,
    #[serde(skip)]
    pub(crate) workspace_switch_seq: u64,
    #[serde(skip)]
    pub(crate) bound_sliders: Option<[bool; 2]>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PhoneAction {
    Capy,
    Menu,
    SettingsBar {
        #[serde(default, skip_serializing_if = "Option::is_none")] context: Option<crate::CanvasBarContext>,
        #[serde(default, skip_serializing_if = "Option::is_none")] sheet: Option<u64>,
    },
    SelectionToolBar,
    MenuSelect { route: PhoneMenuRoute, #[serde(default, skip_serializing_if = "Option::is_none")] menu: Option<u64> },
    MenuBack { route: PhoneMenuRoute, #[serde(default, skip_serializing_if = "Option::is_none")] menu: Option<u64> },
    MenuOpen { page: crate::MenuPageId, #[serde(default, skip_serializing_if = "Option::is_none")] menu: Option<u64> },
    MenuActivate { route: PhoneMenuRoute, action: Box<crate::UiAction> },
    Tool { tile: u32 },
    ActivateTile { id: u32 },
    DismissSheet { #[serde(default, skip_serializing_if = "Option::is_none")] sheet: Option<u64> },
    BeginWorkspaceSwitch { target: String, #[serde(default, skip_serializing_if = "Option::is_none")] adoption_serial: Option<u64> },
    ClearPendingWorkspaceSwitch,
    RemoveTool { tile: u32, #[serde(default, skip_serializing_if = "Option::is_none")] adoption_serial: Option<u64> },
    InsertTools { before: Option<u32>, #[serde(default, skip_serializing_if = "Option::is_none")] adoption_serial: Option<u64> },
    MoveTool { tile: u32, before: Option<u32>, #[serde(default, skip_serializing_if = "Option::is_none")] adoption_serial: Option<u64> },
    Panel { panel: crate::Panel },
    Picker { picker: crate::DrawerPicker },
    Drawing { id: u64, close: bool },
    SwapSides,
    Metrics {
        native: [f32; 2],
        native_counts: [u32; 2],
        insets: [f32; 4],
        #[serde(default)]
        corners: [f32; 4],
        #[serde(default)]
        safe_area: [f32; 4],
        #[serde(default)]
        gesture_insets: [f32; 4],
        #[serde(default)]
        bars_visible: bool,
        #[serde(default)]
        status_bar_top: f32,
        #[serde(default)]
        movable: bool,
        #[serde(default)]
        keyboard: f32,
    },
}

#[derive(Clone, Debug, Serialize)]
pub struct PhoneTileView {
    pub id: u32,
    pub kind: PhoneTileKind,
    pub label: String,
    pub icon: Option<&'static str>,
    pub selected: bool,
    pub sheet_open: bool,
    pub enabled: bool,
    pub tile: Option<crate::TileView>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PhoneBarView {
    pub tiles: Vec<PhoneTileView>,
    pub tools: Vec<crate::TileView>,
    pub capy: std::sync::Arc<str>,
    pub menu: std::sync::Arc<str>,
    pub tool_settings_bar: bool,
}

pub(crate) fn slider_fills(tool_settings: &[crate::ToolSetting], diameter: f32, opacity: f32) -> [f32; 2] {
    [
        crate::ToolbarNumericBinding::BrushSize,
        crate::ToolbarNumericBinding::BrushStrength,
    ]
    .map(|binding| {
        let fallback = match binding {
            crate::ToolbarNumericBinding::BrushSize => diameter,
            crate::ToolbarNumericBinding::BrushStrength => opacity,
        };
        let value = binding
            .bound_setting(tool_settings)
            .map_or(fallback, |setting| setting.value);
        let numeric = binding.numeric_in(tool_settings);
        match numeric.resolve(f64::from(value), crate::NumericOperation::Format) {
            Ok(resolved) => resolved.fill as f32,
            Err(_) => {
                let span = (numeric.soft_max - numeric.soft_min).max(1e-6);
                ((f64::from(value) - numeric.soft_min) / span).clamp(0.0, 1.0) as f32
            }
        }
    })
}

impl crate::UiState {
    pub fn effective_phone_grid(&self) -> std::borrow::Cow<'_, PhoneGridLayout> {
        self.workspace.layout.effective_phone_grid(self.phone.preset)
    }

    pub fn phone_bar(&self) -> Option<PhoneBarView> {
        self.phone.platform.filter(|platform| platform.presents_phone_layout())?;
        let grid = self.effective_phone_grid();
        let tiles = self.phone_tiles_for_grid(&grid);
        let tools = tiles.iter().filter_map(|tile| tile.tile.clone()).collect();
        Some(PhoneBarView {
            tiles,
            tools,
            capy: self.localization.text(crate::MessageId::WORKSPACE_HEADER_CAPY),
            menu: self.localization.text(crate::MessageId::MENU_MAIN_MENU),
            tool_settings_bar: grid.tool_settings_bar,
        })
    }

    pub fn phone_tools(&self) -> Vec<crate::TileView> {
        let grid = self.effective_phone_grid();
        self.phone_tiles_for_grid(&grid)
            .into_iter()
            .filter_map(|tile| tile.tile)
            .collect()
    }

    pub fn phone_tiles_for_workspace(
        &self,
        workspace_id: &str,
        saved: Option<&PhoneGridLayout>,
    ) -> Vec<PhoneTileView> {
        match saved {
            Some(grid) => self.phone_tiles_for_grid(grid),
            None => {
                let grid = WorkspacePreset::for_workspace_id(workspace_id).phone_grid_preset();
                self.phone_tiles_for_grid(&grid)
            }
        }
    }

    pub fn phone_slider_fills(&self) -> [f32; 2] {
        slider_fills(&self.tool_settings, self.brush.diameter, self.brush.opacity)
    }
    pub fn phone_tiles_for_grid(&self, grid: &PhoneGridLayout) -> Vec<PhoneTileView> {
        grid.tiles
            .iter()
            .map(|tile| match tile.kind {
                PhoneTileKind::Capy => PhoneTileView {
                    id: tile.id,
                    kind: tile.kind,
                    label: self.localization.text(crate::MessageId::WORKSPACE_HEADER_CAPY).to_string(),
                    icon: Some(self.settings.zen_icon.icon()),
                    selected: self.phone.hidden,
                    sheet_open: false,
                    enabled: true,
                    tile: None,
                },
                PhoneTileKind::Menu => PhoneTileView {
                    id: tile.id,
                    kind: tile.kind,
                    label: self.localization.text(crate::MessageId::MENU_MAIN_MENU).to_string(),
                    icon: Some("menu"),
                    selected: false,
                    sheet_open: self.phone.menu,
                    enabled: true,
                    tile: None,
                },
                PhoneTileKind::Control(control) => {
                    let choice = crate::customization::tool_choice_localized(control, &self.localization);
                    let label = choice.label.clone();
                    let anchor = crate::DrawerAnchor::Phone { anchor: crate::PhoneDrawerAnchor::Tool(tile.id) };
                    let view = crate::customization::tile_view(
                        self,
                        anchor,
                        &crate::ToolbarTile::new(tile.id, control),
                        choice,
                        &label,
                    );
                    let sheet_open = self.customization.drawer.as_ref().is_some_and(|d| d.anchor == anchor)
                        || (control.opens_menu()
                            && self.phone.menu
                            && self.phone.menu_navigation.current().page == Some(crate::MenuPageId::OneFingerDrag));
                    PhoneTileView {
                        id: tile.id,
                        kind: tile.kind,
                        label: view.choice.label.clone(),
                        icon: Some(view.choice.icon),
                        selected: view.choice.selected,
                        sheet_open,
                        enabled: view.enabled,
                        tile: Some(view),
                    }
                }
            })
            .collect()
    }
}

impl PhoneState {
    pub const IOS_STANDARD_STATUS_BAR_HEIGHT: f32 = 20.0;

    pub fn capy_caption(&self, _presented: bool, localization: &crate::Localizer) -> std::sync::Arc<str> {
        localization.text(crate::MessageId::WORKSPACE_HEADER_CAPY)
    }

    pub fn native_phone_bars(&self) -> bool {
        self.platform.is_some_and(crate::Platform::native_phone_system_bars)
            && self.device_class == crate::DeviceClass::Phone
    }

    pub fn apply_window_insets(&mut self, live: PhoneWindowInsets, viewport: [f32; 2]) -> bool {
        let landscape = viewport[0] > viewport[1];
        let next_portrait_bar = if !landscape && self.native_phone_bars() {
            if live.status_bar_top > 0.0 {
                live.status_bar_top
            } else if live.safe_area[1] > 0.0 {
                live.safe_area[1]
            } else {
                self.portrait_status_bar
            }
        } else {
            self.portrait_status_bar
        };
        if (
            self.insets,
            self.corners,
            self.safe_area,
            self.gesture_insets,
            self.bars_visible,
            self.status_bar_top,
            self.portrait_status_bar,
            self.insets_landscape,
            self.keyboard,
        ) == (
            live.insets,
            live.corners,
            live.safe_area,
            live.gesture_insets,
            live.bars_visible,
            live.status_bar_top,
            next_portrait_bar,
            landscape,
            live.keyboard,
        ) {
            return false;
        }
        self.keyboard_phone = (live.keyboard > 0.)
            .then(|| self.keyboard_phone.unwrap_or_else(|| phone_window(viewport)));
        self.insets = live.insets;
        self.corners = live.corners;
        self.safe_area = live.safe_area;
        self.gesture_insets = live.gesture_insets;
        self.bars_visible = live.bars_visible;
        self.status_bar_top = live.status_bar_top;
        self.portrait_status_bar = next_portrait_bar;
        self.insets_landscape = landscape;
        self.keyboard = live.keyboard;
        true
    }

    pub fn apply_window_metrics(&mut self, metrics: PhoneWindowMetrics, viewport: [f32; 2]) -> bool {
        let movable = metrics.movable && self.device_class == crate::DeviceClass::Desktop;
        let chrome_changed = (self.native, self.native_counts, self.movable)
            != (metrics.native, metrics.native_counts, movable);
        let insets_changed = self.apply_window_insets(
            PhoneWindowInsets {
                insets: metrics.insets,
                corners: metrics.corners,
                safe_area: metrics.safe_area,
                gesture_insets: metrics.gesture_insets,
                bars_visible: metrics.bars_visible,
                status_bar_top: metrics.status_bar_top,
                keyboard: metrics.keyboard,
            },
            viewport,
        );
        if !chrome_changed && !insets_changed {
            return false;
        }
        self.native = metrics.native;
        self.native_counts = metrics.native_counts;
        self.movable = movable;
        true
    }

    pub fn status_bar_reservation(&self, landscape: bool) -> f32 {
        if landscape || !self.native_phone_bars() {
            return 0.0;
        }
        if !self.insets_landscape {
            if self.status_bar_top > 0.0 {
                return self.status_bar_top;
            }
            if self.safe_area[1] > 0.0 {
                return self.safe_area[1];
            }
        }
        if self.portrait_status_bar > 0.0 {
            self.portrait_status_bar
        } else if self.platform == Some(crate::Platform::Ios) {
            Self::IOS_STANDARD_STATUS_BAR_HEIGHT
        } else {
            0.0
        }
    }

    pub fn top_safe_inset(&self, landscape: bool) -> f32 {
        if !self.native_phone_bars() {
            return self.insets[1].max(self.safe_area[1]);
        }
        self.insets[1].max(self.status_bar_reservation(landscape))
    }

    pub fn bound_sliders(&self) -> [bool; 2] {
        self.bound_sliders.unwrap_or([true, true])
    }
    pub fn is_phone(&self, viewport: [f32; 2]) -> bool {
        self.platform.is_some_and(crate::Platform::presents_phone_layout)
            && self.keyboard_phone.unwrap_or_else(|| phone_window(viewport))
    }
    pub fn resolve(&self, layout: &DockLayout, viewport: [f32; 2]) -> Option<PhoneLayout> {
        if !self.is_phone(viewport) {
            return None;
        }
        let landscape = viewport[0] > viewport[1];
        let grid = layout.effective_phone_grid(self.preset);
        let status_bar_top = self.status_bar_reservation(landscape);
        let mut safe_area = self.safe_area;
        if self.native_phone_bars() {
            safe_area[1] = self.top_safe_inset(landscape);
        }
        Some(PhoneLayout::place(
            &grid,
            viewport,
            self.insets,
            safe_area,
            self.corners,
            self.gesture_insets,
            self.bars_visible,
            status_bar_top,
            self.native,
            self.native_counts,
            self.swapped,
            self.movable,
            self.hidden,
            self.keyboard,
            self.bound_sliders(),
        ))
    }
}

impl crate::UiState {
    pub fn phone_presentation(&self, viewport: [f32; 2]) -> Option<PhoneLayout> {
        self.phone.resolve(&self.workspace.layout, viewport)
    }

    pub fn active_phone_sheet(&self) -> Option<PhoneSheetKind> {
        if self.command_search.is_some() {
            Some(PhoneSheetKind::CommandSearch)
        } else if self.layer_tools.selection_resize.is_some() {
            Some(PhoneSheetKind::CanvasPanel(PhoneCanvasPanel::Refine))
        } else if self.layer_tools.frequency_separation.is_some() {
            Some(PhoneSheetKind::CanvasPanel(PhoneCanvasPanel::Separation))
        } else if self.tilt_calibration.is_some() || self.pressure_calibration.is_some() {
            Some(PhoneSheetKind::Calibration)
        } else if self.phone.menu {
            Some(PhoneSheetKind::Menu)
        } else if let Some(drawer) = self.customization.drawer.as_ref()
            && let crate::DrawerAnchor::Phone { anchor } = drawer.anchor
        {
            Some(PhoneSheetKind::Drawer(anchor))
        } else if self.brush_settings.as_ref().is_some_and(|v| v.phone && !v.anchored) {
            Some(PhoneSheetKind::BrushSettings)
        } else {
            self.phone.sheet.filter(|k| match k {
                PhoneSheetKind::Bar { slot: crate::CanvasBarSlot::Command } => self.canvas_bar.is_some(),
                PhoneSheetKind::Bar { slot: crate::CanvasBarSlot::Settings } => self.settings_bar.is_some(),
                _ => true,
            })
        }
    }

    pub fn phone_pager_eligible(&self, has_modal: bool, stroke_active: bool, tile_editing: bool) -> bool {
        phone_pager_eligible(
            self.phone.hidden,
            self.active_phone_sheet().is_some(),
            has_modal,
            stroke_active,
            tile_editing,
            self.phone.pending_workspace_switch.is_some(),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhoneCanvasPanel {
    Refine,
    Separation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PhoneSheetKind {
    Menu,
    Bar { slot: crate::CanvasBarSlot },
    Drawer(crate::PhoneDrawerAnchor),
    BrushSettings,
    CommandSearch,
    Calibration,
    CanvasPanel(PhoneCanvasPanel),
    Alert,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SheetFit {
    pub natural: f32,
    pub open: Option<f32>,
}

impl SheetFit {
    pub const fn natural(natural: f32) -> Self {
        Self { natural, open: None }
    }
    pub const fn open_to_full(natural: f32) -> Self {
        Self { natural, open: Some(natural) }
    }
}

pub type PhoneSheetIdentity = (PhoneSheetKind, Option<crate::Panel>, Option<crate::DrawerPicker>);

impl PhoneSheetKind {
    pub const fn bar_slot(self) -> Option<crate::CanvasBarSlot> {
        match self {
            Self::Bar { slot } => Some(slot),
            _ => None,
        }
    }

    pub const fn fits_open_to_full(self) -> bool {
        matches!(self, Self::Menu | Self::Bar { .. })
    }

    pub fn identity(self, drawer: Option<&crate::ContentDrawer>) -> PhoneSheetIdentity {
        let drawer = drawer.filter(|_| matches!(self, Self::Drawer(_)));
        (self, drawer.and_then(|d| d.columns.first()?.first().copied()), drawer.and_then(|d| d.picker))
    }

    pub fn keeps_stop(self, drawer: Option<&crate::ContentDrawer>) -> bool {
        matches!(self.identity(drawer), (Self::Drawer(_), Some(crate::Panel::Color), None))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PhoneSheetPolicy {
    pub kind: PhoneSheetKind,
    pub edge: Edge,
    pub tall: bool,
    pub two_stop: bool,
    pub starts_expanded: bool,
    pub show_grip: bool,
    pub overshoot: f32,
    pub closed_travel: f32,
    pub stops: Vec<f32>,
    pub initial_stop: usize,
    pub keyboard_retargets_expanded: bool,
    pub layout: PhoneSheetLayout,
}

impl PhoneSheetPolicy {
    pub fn target_stop_for_keyboard(
        &self,
        current_stop: usize,
        keyboard_focused: bool,
        keyboard: f32,
    ) -> usize {
        let max_stop = self.stops.len().saturating_sub(1);
        if self.keyboard_retargets_expanded && keyboard_focused && keyboard > 0.0 {
            max_stop
        } else {
            current_stop.min(max_stop)
        }
    }
}

pub const PHONE_SLIDER_TOUCH_HIT: f32 = 48.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PhoneEdgeSliderHitGeometry {
    pub track_rect: Bounds,
    pub travel_rect: Bounds,
    pub thumb_center_y: f32,
    pub drawn_thumb: Bounds,
    pub touch_thumb_hit: Bounds,
    pub track_hit: Bounds,
    pub exclusion_rect: Bounds,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PhoneEdgeMask {
    pub grid: Bounds,
    pub rails: [Bounds; 2],
    pub thumbs: [Bounds; 2],
}

impl PhoneEdgeMask {
    pub fn blocks_point(&self, point: [f32; 2]) -> bool {
        let hit = |b: Bounds| b.width > 0.0 && b.height > 0.0 && b.contains(point[0], point[1]);
        hit(self.grid)
            || hit(self.rails[0])
            || hit(self.rails[1])
            || hit(self.thumbs[0])
            || hit(self.thumbs[1])
    }

    pub fn blocked_rects(&self) -> Vec<Bounds> {
        let mut rects = Vec::with_capacity(5);
        for b in [self.grid, self.rails[0], self.rails[1], self.thumbs[0], self.thumbs[1]] {
            if b.width > 0.0 && b.height > 0.0 {
                rects.push(b);
            }
        }
        rects
    }
}

pub const fn phone_pager_eligible(
    hidden: bool,
    has_sheet: bool,
    has_modal: bool,
    stroke_active: bool,
    tile_editing: bool,
    switch_pending: bool,
) -> bool {
    !hidden && !has_sheet && !has_modal && !stroke_active && !tile_editing && !switch_pending
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PhonePagerNeighbors {
    pub active: usize,
    pub previous: Option<usize>,
    pub next: Option<usize>,
}

pub fn phone_pager_neighbors(count: usize, active: Option<usize>) -> Option<PhonePagerNeighbors> {
    let active = active.filter(|&i| i < count)?;
    Some(PhonePagerNeighbors {
        active,
        previous: active.checked_sub(1),
        next: (active + 1 < count).then_some(active + 1),
    })
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PhoneSheetLayout {
    pub edge: Edge,
    pub open: Bounds,
    pub expanded: Bounds,
    pub stops: Vec<f32>,
    pub full_page: bool,
    pub full_bounds: Bounds,
    pub content_padding: [f32; 4],
    pub corner_radii: [f32; 4],
    pub merged: bool,
    pub keyboard_top: f32,
}

impl PhoneSheetLayout {
    pub fn open_extent(&self) -> f32 {
        match self.edge {
            Edge::Top | Edge::Bottom => self.open.height,
            Edge::Left | Edge::Right => self.open.width,
        }
    }

    pub fn expanded_extent(&self) -> f32 {
        match self.edge {
            Edge::Top | Edge::Bottom => self.expanded.height,
            Edge::Left | Edge::Right => self.expanded.width,
        }
    }

    pub fn bottom_scroll_margin(&self) -> f32 {
        self.content_padding[3].min(crate::PANEL_CONTROL_SPACING)
    }

    pub fn content_bounds(&self, rect: Bounds) -> Bounds {
        let [l, t, r, b] = self.content_padding;
        Bounds {
            x: rect.x + l,
            y: rect.y + t,
            width: (rect.width - l - r).max(0.0),
            height: (rect.height - t - b).max(0.0),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PhoneLayout {
    pub viewport: [f32; 2],
    pub landscape: bool,
    pub swapped: bool,
    pub hidden: bool,
    #[serde(default)]
    pub keyboard: f32,
    #[serde(default)]
    pub insets: [f32; 4],
    #[serde(default)]
    pub safe_area: [f32; 4],
    #[serde(default)]
    pub corners: [f32; 4],
    #[serde(default)]
    pub gesture_insets: [f32; 4],
    #[serde(default)]
    pub bars_visible: bool,
    #[serde(default)]
    pub status_bar_top: f32,
    pub tile: f32,
    pub icon: f32,
    pub capy_icon: f32,
    pub cols: usize,
    pub rows: usize,
    pub max_cols: usize,
    pub grid: Bounds,
    pub tiles: Vec<Bounds>,
    pub empty_cells: Vec<Bounds>,
    pub zen_tile: Option<usize>,
    pub zen_corner: Bounds,
    pub slider_edge: Edge,
    pub sliders_peek: bool,
    pub size: Bounds,
    pub strength: Bounds,
    pub size_active: Bounds,
    pub strength_active: Bounds,
    pub slide_in_dx: f32,
    #[serde(default)]
    pub window_pills: [Option<Bounds>; 2],
    pub title: Bounds,
    pub controls: [Bounds; 2],
    #[serde(default)]
    pub safe_content_rect: Bounds,
    #[serde(default)]
    pub slider_interaction_rect: Bounds,
    pub clear_area: Bounds,
    pub work_area: Bounds,
}

fn effective_insets(insets: [f32; 4], safe_area: [f32; 4]) -> [f32; 4] {
    std::array::from_fn(|i| insets[i].max(safe_area[i]))
}

fn content_insets(insets: [f32; 4], safe_area: [f32; 4], gesture_insets: [f32; 4]) -> [f32; 4] {
    std::array::from_fn(|i| insets[i].max(safe_area[i]).max(gesture_insets[i]))
}

fn clamped_slider_touch_thumb(cx: f32, cy: f32, interaction_rect: Bounds) -> Bounds {
    if !cx.is_finite() || !cy.is_finite() || interaction_rect.width <= 0.0 || interaction_rect.height <= 0.0 {
        return Bounds::default();
    }
    let hit_w = PHONE_SLIDER_TOUCH_HIT.min(interaction_rect.width.max(0.0));
    let hit_h = PHONE_SLIDER_TOUCH_HIT.min(interaction_rect.height.max(0.0));
    let hit_x = (cx - hit_w * 0.5)
        .clamp(interaction_rect.x, (interaction_rect.x + interaction_rect.width - hit_w).max(interaction_rect.x));
    let hit_y = (cy - hit_h * 0.5)
        .clamp(interaction_rect.y, (interaction_rect.y + interaction_rect.height - hit_h).max(interaction_rect.y));
    Bounds { x: hit_x, y: hit_y, width: hit_w, height: hit_h }
}

fn union_non_empty_bounds(a: Bounds, b: Bounds) -> Bounds {
    match (a.width > 0.0 && a.height > 0.0, b.width > 0.0 && b.height > 0.0) {
        (false, false) => Bounds::default(),
        (true, false) => a,
        (false, true) => b,
        (true, true) => {
            let x0 = a.x.min(b.x);
            let y0 = a.y.min(b.y);
            let x1 = (a.x + a.width).max(b.x + b.width);
            let y1 = (a.y + a.height).max(b.y + b.height);
            Bounds { x: x0, y: y0, width: (x1 - x0).max(0.0), height: (y1 - y0).max(0.0) }
        }
    }
}

impl PhoneLayout {
    pub const MAX_TILES: usize = 21;
    pub const MAX_COLS: usize = 7;
    pub const TILE_SIZE: f32 = 48.0;
    pub const TILE_GAP: f32 = 2.0;
    pub const TILE_STEP: f32 = Self::TILE_SIZE + Self::TILE_GAP;
    pub const SIDE_MARGIN: f32 = 12.0;
    pub const CAMERA_MARGIN: f32 = 8.0;
    pub const WINDOW_PILL_HEIGHT: f32 = 36.0;
    pub const WINDOW_PILL_PAD: f32 = 4.0;
    pub const WINDOW_PILL_MOVE_GRIP: f32 = 16.0;
    pub const WINDOW_PILL_GAP: f32 = 8.0;
    pub const SLIDER_WIDTH: f32 = 40.0;
    pub const SLIDER_PEEK: f32 = 20.0;
    pub const SLIDER_SLIDE_IN: f32 = 28.0;
    pub const SLIDER_MAX_LENGTH: f32 = 256.0;
    pub const SLIDER_MIN_LENGTH: f32 = 64.0;
    pub const SLIDER_GAP: f32 = 12.0;
    pub const SLIDER_EDGE_GAP: f32 = 8.0;
    pub const SHEET_EDGE_GAP: f32 = 8.0;
    pub const SHEET_GRID_GAP: f32 = 72.0;
    pub const SHEET_MIN_EXPANDED: f32 = 160.0;
    pub const SHEET_STOP_MERGE: f32 = 12.0;
    pub const SHEET_OVERSHOOT: f32 = 0.10;
    pub const ANDROID_EXCLUSION_BUDGET: f32 = 200.0;
    pub const ANDROID_THUMB_BAND: f32 = 48.0;
    pub const SLIDERS: [ToolbarControl; 2] = [ToolbarControl::BrushSizeSlider, ToolbarControl::BrushStrengthSlider];

    pub fn drawer_scale() -> crate::DrawerScale {
        crate::DrawerScale::from_tile_height(Self::TILE_SIZE)
    }

    pub fn window_pill(&self) -> Option<Bounds> {
        self.window_pills[1].or(self.window_pills[0])
    }

    pub fn slider_rect(&self, index: usize) -> Bounds {
        match index {
            0 => self.size,
            1 => self.strength,
            _ => Bounds::default(),
        }
    }

    pub fn slider_active_rect(&self, index: usize) -> Bounds {
        match index {
            0 => self.size_active,
            1 => self.strength_active,
            _ => Bounds::default(),
        }
    }

    pub fn edge_slider_hit_geometry(
        rect: Bounds,
        interaction_rect: Bounds,
        fill: f32,
    ) -> PhoneEdgeSliderHitGeometry {
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return PhoneEdgeSliderHitGeometry::default();
        }
        let scale = crate::toolbar_slider_scale(rect.width);
        let layout = crate::toolbar_slider_styled_layout(
            rect.width,
            rect.height,
            crate::Axis::Vertical,
            crate::TileStyle::Medium,
            crate::ToolbarSliderStyle::default(),
            false,
        );
        let track_rect = Bounds {
            x: rect.x + layout.track.x,
            y: rect.y + layout.track.y,
            width: layout.track.width,
            height: layout.track.height,
        };
        let inset = (crate::TOOLBAR_SLIDER_PAINT.thumb[0] * scale * 0.5)
            .min((track_rect.height * 0.5 - 2.0).max(0.0));
        let travel_rect = Bounds {
            x: track_rect.x,
            y: track_rect.y + inset,
            width: track_rect.width,
            height: (track_rect.height - 2.0 * inset).max(0.0),
        };
        let thumb_w = crate::TOOLBAR_SLIDER_PAINT.thumb[1] * scale;
        let thumb_h = crate::TOOLBAR_SLIDER_PAINT.thumb[0] * scale;
        let dy = ((-travel_rect.height * fill.clamp(0.0, 1.0)) / scale).trunc() * scale;
        let thumb_center_x = travel_rect.x + travel_rect.width * 0.5;
        let thumb_center_y = travel_rect.y + travel_rect.height + dy;
        let drawn_thumb = Bounds {
            x: thumb_center_x - thumb_w * 0.5,
            y: thumb_center_y - thumb_h * 0.5,
            width: thumb_w,
            height: thumb_h,
        };
        let touch_thumb_hit = clamped_slider_touch_thumb(thumb_center_x, thumb_center_y, interaction_rect);
        let track_hit = rect.intersection(interaction_rect).unwrap_or_default();
        let exclusion_rect = union_non_empty_bounds(track_hit, touch_thumb_hit);
        PhoneEdgeSliderHitGeometry {
            track_rect,
            travel_rect,
            thumb_center_y,
            drawn_thumb,
            touch_thumb_hit,
            track_hit,
            exclusion_rect,
        }
    }

    pub fn slider_hit_geometry(&self, index: usize, fill: f32) -> PhoneEdgeSliderHitGeometry {
        Self::edge_slider_hit_geometry(
            self.slider_rect(index),
            self.effective_slider_interaction_rect(),
            fill,
        )
    }

    fn effective_slider_interaction_rect(&self) -> Bounds {
        if self.slider_interaction_rect.width > 0.0 && self.slider_interaction_rect.height > 0.0 {
            self.slider_interaction_rect
        } else {
            Bounds {
                x: 0.0,
                y: 0.0,
                width: self.viewport[0].max(0.0),
                height: self.viewport[1].max(0.0),
            }
        }
    }

    pub fn slider_thumb_center_y(&self, index: usize, fill: f32) -> Option<f32> {
        let hit = self.slider_hit_geometry(index, fill);
        (hit.drawn_thumb.height > 0.0).then_some(hit.thumb_center_y)
    }

    pub fn native_control(&self, side: usize, index: u32) -> Option<Bounds> {
        let bounds = *self.controls.get(side)?;
        (index == 0 && bounds.width > 0. && bounds.height > 0.).then_some(bounds)
    }

    pub fn tile_at(&self, point: [f32; 2]) -> Option<usize> {
        self.tiles
            .iter()
            .position(|b| b.width > 0. && b.height > 0. && b.contains(point[0], point[1]))
    }

    pub fn bar_area(&self) -> Bounds {
        let [cl, ct, cr, cb] = content_insets(self.insets, self.safe_area, self.gesture_insets);
        let top = if !self.landscape && !self.hidden {
            self.grid.y + self.grid.height
        } else {
            ct
        };
        let bottom = (self.viewport[1] - cb.max(self.keyboard)).max(top + 1.0);
        Bounds {
            x: cl,
            y: top,
            width: (self.viewport[0] - cl - cr).max(1.0),
            height: (bottom - top).max(1.0),
        }
    }

    pub fn grid_for_count(&self, count: usize) -> (usize, usize, Bounds, Vec<Bounds>, Vec<Bounds>) {
        Self::pack_grid(
            count,
            self.max_cols,
            self.viewport,
            self.landscape,
            self.swapped,
            effective_insets(self.insets, self.safe_area),
            content_insets(self.insets, self.safe_area, self.gesture_insets),
            self.window_pills,
        )
    }

    pub fn grid_cells_for(&self, count: usize) -> Vec<Bounds> {
        self.grid_for_count(count).3
    }

    pub fn grid_cell_rect(&self, index: usize, count: usize) -> Option<Bounds> {
        let (cols, rows, _, tiles, empty) = self.grid_for_count(count);
        if index < tiles.len() {
            Some(tiles[index])
        } else if index < cols * rows {
            empty.get(index - tiles.len()).copied()
        } else {
            None
        }
    }

    pub fn drop_target_index(&self, point: [f32; 2], count: usize) -> Option<usize> {
        if count == 0 {
            return None;
        }
        let (_, _, _, tiles, empty) = self.grid_for_count(count);
        if let Some(index) = tiles.iter().position(|b| b.contains(point[0], point[1])) {
            return Some(index);
        }
        if empty.iter().any(|b| b.contains(point[0], point[1])) {
            return Some(count - 1);
        }
        let dist = |b: &Bounds| {
            (point[0] - (b.x + b.width * 0.5)).powi(2) + (point[1] - (b.y + b.height * 0.5)).powi(2)
        };
        tiles
            .iter()
            .enumerate()
            .map(|(i, b)| (i, dist(b)))
            .chain(empty.iter().map(|b| (count - 1, dist(b))))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }

    #[allow(clippy::too_many_arguments)]
    fn pack_grid(
        count: usize,
        max_cols: usize,
        viewport: [f32; 2],
        landscape: bool,
        swapped: bool,
        [safe_l, safe_t, safe_r, _]: [f32; 4],
        [cl, ct, cr, _]: [f32; 4],
        window_pills: [Option<Bounds>; 2],
    ) -> (usize, usize, Bounds, Vec<Bounds>, Vec<Bounds>) {
        let (cols, rows) = phone_grid_shape(count, max_cols);
        if count == 0 || cols == 0 || rows == 0 {
            return (0, 0, Bounds::default(), Vec::new(), Vec::new());
        }
        let (grid_x, grid_y, grid_w, grid_h) = if !landscape {
            let w = cols as f32 * Self::TILE_STEP - Self::TILE_GAP;
            let h = rows as f32 * Self::TILE_STEP - Self::TILE_GAP;
            let left_margin = (safe_l + Self::SIDE_MARGIN).max(cl);
            let right_margin = (safe_r + Self::SIDE_MARGIN).max(cr);
            let top_margin = (safe_t + Self::CAMERA_MARGIN).max(ct);
            let (x, y) = match window_pills {
                [Some(l), Some(r)] => {
                    let start = l.x + l.width + Self::WINDOW_PILL_GAP;
                    let end = r.x - Self::WINDOW_PILL_GAP;
                    if end - start >= w {
                        (start, top_margin)
                    } else {
                        let bottom = (l.y + l.height).max(r.y + r.height);
                        (left_margin, bottom + Self::WINDOW_PILL_GAP)
                    }
                }
                [Some(l), None] => {
                    ((viewport[0] - right_margin - w).max(l.x + l.width + Self::WINDOW_PILL_GAP), top_margin)
                }
                _ => (left_margin, top_margin),
            };
            (x, y, w, h)
        } else {
            let w = rows as f32 * Self::TILE_STEP - Self::TILE_GAP;
            let h = cols as f32 * Self::TILE_STEP - Self::TILE_GAP;
            let left_margin = (safe_l + Self::CAMERA_MARGIN).max(cl);
            let right_margin = (safe_r + Self::CAMERA_MARGIN).max(cr);
            let top_margin = (safe_t + Self::SIDE_MARGIN).max(ct);
            let x = if swapped {
                (viewport[0] - right_margin - w).max(0.0)
            } else {
                left_margin
            };
            let grid_side = usize::from(swapped);
            let y = match window_pills[grid_side] {
                Some(pill) => pill.y + pill.height + Self::WINDOW_PILL_GAP,
                None => top_margin,
            };
            (x, y, w, h)
        };
        let grid = Bounds { x: grid_x, y: grid_y, width: grid_w, height: grid_h };
        let cell_bounds = |index: usize| {
            let (cx, cy) = phone_grid_cell_position(index, cols, rows, landscape, swapped);
            Bounds {
                x: grid_x + cx as f32 * Self::TILE_STEP,
                y: grid_y + cy as f32 * Self::TILE_STEP,
                width: Self::TILE_SIZE,
                height: Self::TILE_SIZE,
            }
        };
        let total = cols * rows;
        let tiles = (0..count).map(cell_bounds).collect();
        let empty_cells = (count..total).map(cell_bounds).collect();
        (cols, rows, grid, tiles, empty_cells)
    }

    pub fn sheet_layout(&self, tall: bool) -> PhoneSheetLayout {
        let [w, h] = self.viewport;
        let gap = Self::SHEET_EDGE_GAP;
        let [cl, ct, cr, cb] = content_insets(self.insets, self.safe_area, self.gesture_insets);
        let full_bounds = Bounds {
            x: cl,
            y: ct,
            width: (w - cl - cr).max(1.0),
            height: (h - ct - cb).max(1.0),
        };
        let scale = Self::drawer_scale();
        let inner = scale.corner_radius();
        let pad = scale.padding();
        let outer = |r: f32| if r > 0.0 { (r - gap).max(inner) } else { inner };
        let extra = |inset: f32| (inset - gap - pad).max(0.0);
        let [nw, ne, se, sw] = self.corners;
        let bottom_pad = extra(cb).max(crate::PANEL_CONTROL_SPACING);
        let keyboard_top = h - self.keyboard;
        let behind_keyboard = (self.keyboard - gap).max(0.0);
        let sheet_edge_landscape = if self.swapped { Edge::Left } else { Edge::Right };
        let sheet_side = usize::from(sheet_edge_landscape == Edge::Right);
        let landscape_pill_clear = match self.window_pills[sheet_side] {
            Some(pill) => pill.y + pill.height + Self::WINDOW_PILL_GAP,
            None => gap,
        };
        let sheet_y = landscape_pill_clear.max(gap);
        let sheet_h = (h - sheet_y - gap).max(0.0);

        let (edge, raw_expanded, raw_open, min_ok, full_extent, corner_radii, content_padding) = if !self.landscape {
            let raw_expanded = h - gap - (self.grid.y + self.grid.height + Self::SHEET_GRID_GAP);
            let raw_open = if tall {
                (h * 0.55).min(w * 1.15).floor()
            } else {
                (h * 0.5).floor().min(w)
            };
            let corner_radii = [inner, inner, outer(se), outer(sw)];
            let content_padding = [extra(cl), 0.0, extra(cr), bottom_pad];
            (
                Edge::Bottom,
                raw_expanded,
                raw_open,
                raw_expanded - behind_keyboard >= Self::SHEET_MIN_EXPANDED,
                full_bounds.height,
                corner_radii,
                content_padding,
            )
        } else {
            let edge = sheet_edge_landscape;
            let raw_expanded = if !self.swapped {
                w - gap - (self.grid.x + self.grid.width + Self::SHEET_GRID_GAP)
            } else {
                self.grid.x - Self::SHEET_GRID_GAP - gap
            };
            let raw_open = if tall {
                (w * 0.55).min(h * 1.15).floor()
            } else {
                (w * 0.5).floor().min(h)
            };
            let corner_radii = if edge == Edge::Right {
                [inner, outer(ne), outer(se), inner]
            } else {
                [outer(nw), inner, inner, outer(sw)]
            };
            let top_pad = (ct - sheet_y - pad).max(0.0);
            let content_padding = if edge == Edge::Right {
                [0.0, top_pad, extra(cr), bottom_pad]
            } else {
                [extra(cl), top_pad, 0.0, bottom_pad]
            };
            (
                edge,
                raw_expanded,
                raw_open,
                raw_expanded >= Self::SHEET_MIN_EXPANDED && sheet_h - behind_keyboard >= Self::SHEET_MIN_EXPANDED,
                full_bounds.width,
                corner_radii,
                content_padding,
            )
        };

        if !min_ok {
            return PhoneSheetLayout {
                edge,
                open: full_bounds,
                expanded: full_bounds,
                stops: vec![0.0, full_extent],
                full_page: true,
                full_bounds,
                content_padding: [0.0; 4],
                corner_radii: [0.0; 4],
                merged: true,
                keyboard_top,
            };
        }

        let expanded_extent = raw_expanded;
        let mut open_extent = raw_open.min(expanded_extent);
        let merged = (expanded_extent - open_extent).abs() <= Self::SHEET_STOP_MERGE;
        let stops = if merged {
            open_extent = expanded_extent;
            vec![0.0, expanded_extent]
        } else {
            vec![0.0, open_extent, expanded_extent]
        };
        let rect_for = |extent: f32| match edge {
            Edge::Bottom => {
                let bottom_y = (h - gap).max(gap);
                Bounds { x: gap, y: bottom_y - extent, width: (w - 2.0 * gap).max(1.0), height: extent }
            }
            Edge::Right => Bounds { x: w - gap - extent, y: sheet_y, width: extent, height: sheet_h },
            _ => Bounds { x: gap, y: sheet_y, width: extent, height: sheet_h },
        };
        PhoneSheetLayout {
            edge,
            open: rect_for(open_extent),
            expanded: rect_for(expanded_extent),
            stops,
            full_page: false,
            full_bounds,
            content_padding,
            corner_radii,
            merged,
            keyboard_top,
        }
    }

    pub fn sheet_policy(
        &self,
        kind: PhoneSheetKind,
        fit: Option<SheetFit>,
        keyboard_focused: bool,
    ) -> PhoneSheetPolicy {
        let tall = matches!(kind, PhoneSheetKind::BrushSettings);
        let two_stop = matches!(
            kind,
            PhoneSheetKind::Calibration | PhoneSheetKind::CanvasPanel(_) | PhoneSheetKind::Alert
        );
        let starts_expanded = matches!(kind, PhoneSheetKind::CommandSearch);
        let show_grip = !matches!(kind, PhoneSheetKind::Alert);
        let mut layout = self.sheet_layout(tall);
        let covered = layout.open.y + layout.open.height - layout.keyboard_top;
        let lift = if keyboard_focused && layout.edge == Edge::Bottom { covered.max(0.0) } else { 0.0 };
        if !layout.full_page
            && let Some(fit) = fit.filter(|fit| fit.natural.is_finite() && fit.natural > 0.0)
        {
            let natural = fit.natural + lift;
            let declared_open = fit.open.filter(|open| open.is_finite() && *open <= fit.natural).map(|open| open + lift);
            let normal_open = layout.open_extent();
            let max_ext = layout.expanded_extent();
            let corner_min = (2.0 * Self::drawer_scale().corner_radius()).round().min(max_ext);
            let opens_to_full = !two_stop && (declared_open.is_some() || kind.fits_open_to_full());
            let fit_range = if two_stop {
                Some((natural, Self::SHEET_MIN_EXPANDED.min(max_ext), max_ext))
            } else if layout.edge == Edge::Bottom {
                match declared_open {
                    Some(open) => Some((open, corner_min, max_ext)),
                    None if kind.fits_open_to_full() => Some((natural, normal_open, max_ext)),
                    None => (natural <= normal_open).then_some((natural, corner_min, normal_open)),
                }
            } else {
                None
            };
            if let Some((target, min_ext, max_fit)) = fit_range {
                let mut open_ext = target.clamp(min_ext, max_fit);
                let merge_up = opens_to_full && (max_ext - open_ext).abs() <= Self::SHEET_STOP_MERGE;
                let merge_down = !two_stop && (!opens_to_full || declared_open.is_some_and(|open| open >= natural - 0.5));
                if merge_up {
                    open_ext = max_ext;
                }
                let set_extent = |rect: &mut Bounds, edge: Edge, ext: f32| match edge {
                    Edge::Bottom => {
                        rect.y += rect.height - ext;
                        rect.height = ext;
                    }
                    Edge::Top => rect.height = ext,
                    Edge::Right => {
                        rect.x += rect.width - ext;
                        rect.width = ext;
                    }
                    Edge::Left => rect.width = ext,
                };
                set_extent(&mut layout.open, layout.edge, open_ext);
                if merge_down {
                    set_extent(&mut layout.expanded, layout.edge, open_ext);
                }
                if !two_stop {
                    layout.merged = merge_up || merge_down;
                }
                layout.stops = if two_stop || merge_up || merge_down {
                    vec![0.0, open_ext]
                } else {
                    vec![0.0, open_ext, max_ext]
                };
            }
        }
        let stops = if two_stop {
            vec![0.0, layout.open_extent()]
        } else {
            layout.stops.clone()
        };
        let closed_travel =
            layout.open_extent() + if layout.full_page { 0.0 } else { Self::SHEET_EDGE_GAP };
        let keyboard_retargets_expanded = !two_stop && stops.len() > 2;
        let max_stop = stops.len().saturating_sub(1);
        let initial_stop = if max_stop == 0 {
            0
        } else if starts_expanded || (keyboard_retargets_expanded && keyboard_focused && self.keyboard > 0.0) {
            max_stop
        } else {
            1.min(max_stop)
        };
        PhoneSheetPolicy {
            kind,
            edge: layout.edge,
            tall,
            two_stop,
            starts_expanded,
            show_grip,
            overshoot: Self::SHEET_OVERSHOOT,
            closed_travel,
            stops,
            initial_stop,
            keyboard_retargets_expanded,
            layout,
        }
    }

    pub const fn sliders_suppressed(
        canvas_bar: Option<crate::CanvasBarKind>,
        filter_trial: bool,
    ) -> bool {
        filter_trial
            || matches!(
                canvas_bar,
                Some(
                    crate::CanvasBarKind::Transform
                        | crate::CanvasBarKind::Crop
                        | crate::CanvasBarKind::Placement
                )
            )
    }

    pub fn edge_mask(&self, sliders_visible: bool, thumb_y: [f32; 2]) -> PhoneEdgeMask {
        if self.hidden {
            return PhoneEdgeMask::default();
        }
        let has_rails = sliders_visible && (self.size.height > 0.0 || self.strength.height > 0.0);
        if !has_rails {
            return PhoneEdgeMask {
                grid: self.grid,
                rails: [Bounds::default(); 2],
                thumbs: [Bounds::default(); 2],
            };
        }
        let interaction = self.effective_slider_interaction_rect();
        let raw_rails = [self.size, self.strength];
        let rails = raw_rails.map(|rail| {
            if rail.width > 0.0 && rail.height > 0.0 {
                rail.intersection(interaction).unwrap_or_default()
            } else {
                Bounds::default()
            }
        });
        let thumbs = std::array::from_fn(|i| {
            let rail = raw_rails[i];
            let ty = thumb_y[i];
            if rail.width <= 0.0 || rail.height <= 0.0 || !ty.is_finite() {
                return Bounds::default();
            }
            clamped_slider_touch_thumb(rail.x + rail.width * 0.5, ty, interaction)
        });
        PhoneEdgeMask {
            grid: self.grid,
            rails,
            thumbs,
        }
    }

    pub fn edge_mask_for_fills(&self, sliders_visible: bool, fills: [f32; 2]) -> PhoneEdgeMask {
        let thumb_y = [0, 1].map(|i| {
            fills[i]
                .is_finite()
                .then(|| self.slider_thumb_center_y(i, fills[i]))
                .flatten()
                .unwrap_or(f32::NAN)
        });
        self.edge_mask(sliders_visible, thumb_y)
    }

    pub fn android_exclusion_rects_for_fills(
        &self,
        blocked: bool,
        sliders_visible: bool,
        fills: [f32; 2],
        scale: f32,
    ) -> Vec<Bounds> {
        let thumb_y = [0, 1].map(|i| {
            fills[i]
                .is_finite()
                .then(|| self.slider_thumb_center_y(i, fills[i]))
                .flatten()
                .unwrap_or(f32::NAN)
        });
        self.android_exclusion_rects(blocked, sliders_visible, thumb_y, scale)
    }

    pub fn filter_try_covered_by_sheet(&self, sheet_rect: Bounds, filter_bar_rect: Bounds) -> bool {
        if sheet_rect.width <= 0.0
            || sheet_rect.height <= 0.0
            || filter_bar_rect.width <= 0.0
            || filter_bar_rect.height <= 0.0
        {
            return false;
        }
        sheet_rect.x < filter_bar_rect.x + filter_bar_rect.width
            && sheet_rect.x + sheet_rect.width > filter_bar_rect.x
            && sheet_rect.y < filter_bar_rect.y + filter_bar_rect.height
            && sheet_rect.y + sheet_rect.height > filter_bar_rect.y
    }

    pub fn android_exclusion_rects(
        &self,
        blocked: bool,
        sliders_visible: bool,
        thumb_y: [f32; 2],
        scale: f32,
    ) -> Vec<Bounds> {
        if !scale.is_finite() || scale <= 0.0 {
            return Vec::new();
        }
        let s = f64::from(scale.max(0.5));
        self.android_exclusion_pixels(blocked, sliders_visible, thumb_y, scale)
            .into_iter()
            .filter_map(|[l, t, r, b]| {
                let x = px_to_logical_min(l, s);
                let y = px_to_logical_min(t, s);
                let mut end_x = px_to_logical_max(r, s);
                while end_x > x && (f64::from(x + (end_x - x)) * s).ceil() > r as f64 {
                    end_x = end_x.next_down();
                }
                let mut end_y = px_to_logical_max(b, s);
                while end_y > y && (f64::from(y + (end_y - y)) * s).ceil() > b as f64 {
                    end_y = end_y.next_down();
                }
                let width = (end_x - x).max(0.0);
                let height = (end_y - y).max(0.0);
                (width > 0.0 && height > 0.0).then_some(Bounds { x, y, width, height })
            })
            .collect()
    }

    pub fn android_exclusion_pixels(
        &self,
        blocked: bool,
        sliders_visible: bool,
        thumb_y: [f32; 2],
        scale: f32,
    ) -> Vec<[i32; 4]> {
        let [w, h] = self.viewport;
        if blocked
            || self.hidden
            || !w.is_finite()
            || !h.is_finite()
            || w <= 0.0
            || h <= 0.0
            || !scale.is_finite()
            || scale <= 0.0
        {
            return Vec::new();
        }
        let s = f64::from(scale.max(0.5));
        let w_px = (f64::from(w) * s).ceil() as i32;
        let h_px = (f64::from(h) * s).ceil() as i32;
        if w_px <= 0 || h_px <= 0 {
            return Vec::new();
        }
        let cap_px = (f64::from(Self::ANDROID_EXCLUSION_BUDGET) * s).floor() as i32;
        let snap_bounds = |b: Bounds| -> (i32, i32) {
            if b.height <= 0.0 || !b.y.is_finite() || !b.height.is_finite() {
                return (0, 0);
            }
            let top = ((f64::from(b.y.clamp(0.0, h)) * s).floor() as i32).clamp(0, h_px);
            let bot = ((f64::from((b.y + b.height).clamp(0.0, h)) * s).ceil() as i32).clamp(top, h_px);
            (top, bot)
        };
        let mask = self.edge_mask(sliders_visible, thumb_y);
        let has_rails = mask.rails[0].height > 0.0 || mask.rails[1].height > 0.0;
        let size_px = snap_bounds(mask.rails[0]);
        let strength_px = snap_bounds(mask.rails[1]);
        let grid_px = snap_bounds(mask.grid);
        let grid_edge = if self.landscape && self.swapped { Edge::Right } else { Edge::Left };
        let thumb_spans = [snap_bounds(mask.thumbs[0]), snap_bounds(mask.thumbs[1])];

        let mut sides: [Vec<(i32, i32)>; 2] = [Vec::new(), Vec::new()];
        let side_index = |edge: Edge| usize::from(edge == Edge::Right);

        if !self.bars_visible && self.keyboard <= 0.0 {
            if has_rails {
                let slider_side = &mut sides[side_index(self.slider_edge)];
                for span in [thumb_spans[0], thumb_spans[1], size_px, strength_px] {
                    if span.1 > span.0 {
                        slider_side.push(span);
                    }
                }
                merge_px_intervals(slider_side);
            }
            if grid_px.1 > grid_px.0 {
                let grid_side = &mut sides[side_index(grid_edge)];
                grid_side.push(grid_px);
                merge_px_intervals(grid_side);
            }
        } else {
            if has_rails {
                let slider_side = &mut sides[side_index(self.slider_edge)];
                for span in thumb_spans {
                    add_budgeted_px_interval(slider_side, span, None, cap_px, cap_px);
                }
                let half_share = (cap_px - px_interval_total(slider_side)).max(0) / 2;
                let center_px = |i: usize, range: (i32, i32)| {
                    if thumb_y[i].is_finite() {
                        (f64::from(thumb_y[i]) * s).round() as i32
                    } else {
                        (range.0 + range.1) / 2
                    }
                };
                let c0 = center_px(0, size_px);
                let c1 = center_px(1, strength_px);
                add_budgeted_px_interval(slider_side, size_px, Some(c0), half_share, cap_px);
                add_budgeted_px_interval(slider_side, strength_px, Some(c1), cap_px, cap_px);
                add_budgeted_px_interval(slider_side, size_px, Some(c0), cap_px, cap_px);
            }
            let grid_side = &mut sides[side_index(grid_edge)];
            add_budgeted_px_interval(grid_side, grid_px, None, cap_px, cap_px);
        }

        let mut rects = Vec::with_capacity(sides[0].len() + sides[1].len());
        for (edge, intervals) in [(Edge::Left, &sides[0]), (Edge::Right, &sides[1])] {
            let inset = if edge == Edge::Left { self.gesture_insets[0] } else { self.gesture_insets[2] };
            let mut reach = inset.max(Self::ANDROID_THUMB_BAND);
            if edge == self.slider_edge {
                for r in [mask.rails[0], mask.rails[1], mask.thumbs[0], mask.thumbs[1]] {
                    if r.width > 0.0 && r.height > 0.0 {
                        let edge_reach = if edge == Edge::Left {
                            r.x + r.width
                        } else {
                            w - r.x
                        };
                        reach = reach.max(edge_reach);
                    }
                }
            }
            let strip = ((f64::from(reach.min(w)) * s).ceil() as i32).clamp(0, w_px);
            let (l, r) = if edge == Edge::Left { (0, strip) } else { ((w_px - strip).max(0), w_px) };
            if r <= l {
                continue;
            }
            for &(top, bot) in intervals {
                if bot > top {
                    rects.push([l, top, r, bot]);
                }
            }
        }
        rects
    }

    #[allow(clippy::too_many_arguments)]
    pub fn resolve(
        layout: &DockLayout,
        preset: WorkspacePreset,
        viewport: [f32; 2],
        insets: [f32; 4],
        safe_area: [f32; 4],
        corners: [f32; 4],
        native: [f32; 2],
        native_counts: [u32; 2],
        swapped: bool,
        movable: bool,
    ) -> Option<Self> {
        if !phone_window(viewport) {
            return None;
        }
        let grid = layout.effective_phone_grid(preset);
        Some(Self::place(
            &grid,
            viewport,
            insets,
            safe_area,
            corners,
            [0.0; 4],
            false,
            0.0,
            native,
            native_counts,
            swapped,
            movable,
            false,
            0.0,
            [true, true],
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn place(
        grid_layout: &PhoneGridLayout,
        viewport: [f32; 2],
        insets: [f32; 4],
        mut safe_area: [f32; 4],
        corners: [f32; 4],
        gesture_insets: [f32; 4],
        bars_visible: bool,
        status_bar_top: f32,
        native: [f32; 2],
        native_counts: [u32; 2],
        swapped: bool,
        movable: bool,
        hidden: bool,
        keyboard: f32,
        bound_sliders: [bool; 2],
    ) -> Self {
        let [w, h] = viewport;
        let landscape = w > h;
        let portrait_bar = if !landscape && status_bar_top.is_finite() { status_bar_top.max(0.0) } else { 0.0 };
        safe_area[1] = safe_area[1].max(portrait_bar);
        let native_counts: [u32; 2] = std::array::from_fn(|side| if native[side] > 0. { native_counts[side] } else { 0 });
        let safe = effective_insets(insets, safe_area);
        let [safe_l, safe_t, safe_r, safe_b] = safe;
        let content = content_insets(insets, safe_area, gesture_insets);
        let [cl, ct, cr, cb] = content;
        let safe_content_rect = Bounds {
            x: cl,
            y: ct,
            width: (w - cl - cr).max(1.0),
            height: (h - ct - cb.max(keyboard)).max(1.0),
        };
        let slider_interaction_rect = Bounds {
            x: safe_l,
            y: ct,
            width: (w - safe_l - safe_r).max(1.0),
            height: (h - ct - cb.max(keyboard)).max(1.0),
        };

        let left_outer = if !landscape { (safe_l + Self::SIDE_MARGIN).max(cl) } else { (safe_l + Self::CAMERA_MARGIN).max(cl) };
        let right_outer = if !landscape { (safe_r + Self::SIDE_MARGIN).max(cr) } else { (safe_r + Self::CAMERA_MARGIN).max(cr) };
        let top_outer = if !landscape { (safe_t + Self::CAMERA_MARGIN).max(ct) } else { (safe_t + Self::SIDE_MARGIN).max(ct) };
        let bottom_outer = (safe_b + Self::SIDE_MARGIN).max(cb);

        let has_side = [
            native_counts[0] > 0,
            native_counts[1] > 0 || (movable && native_counts[0] == 0),
        ];
        let grip_side = if movable {
            if has_side[1] { Some(1) } else if has_side[0] { Some(0) } else { None }
        } else {
            None
        };
        let btn_h = Self::WINDOW_PILL_HEIGHT;
        let pill_h = btn_h + Self::WINDOW_PILL_PAD * 2.0;
        let left_pill_edge = (safe_l + Self::SIDE_MARGIN).max(cl);
        let right_pill_edge = (safe_r + Self::SIDE_MARGIN).max(cr);
        let row_span = (w - left_pill_edge - right_pill_edge).max(btn_h);
        let raw_pill_w = |side: usize| -> f32 {
            if !has_side[side] {
                return 0.0;
            }
            let raw_btn = if native_counts[side] > 0 { native[side] } else { 0.0 };
            let grip = if grip_side == Some(side) { Self::WINDOW_PILL_MOVE_GRIP } else { 0.0 };
            if raw_btn > 0.0 {
                raw_btn + grip + Self::WINDOW_PILL_PAD * 2.0
            } else {
                Self::TILE_SIZE
            }
        };
        let mut pill_widths = [raw_pill_w(0), raw_pill_w(1)];
        if has_side[0] && has_side[1] {
            let max_pair = (row_span - Self::WINDOW_PILL_GAP).max(0.0);
            let total = pill_widths[0] + pill_widths[1];
            if total > max_pair && total > 0.0 {
                let scale = max_pair / total;
                pill_widths[0] *= scale;
                pill_widths[1] *= scale;
            }
        } else {
            let max_single = if !landscape {
                (w - left_outer - right_outer - Self::TILE_SIZE - Self::WINDOW_PILL_GAP).max(btn_h)
            } else {
                row_span
            };
            for side in 0..2 {
                if has_side[side] {
                    pill_widths[side] = pill_widths[side].min(max_single);
                }
            }
        }
        let pill_y = if !landscape {
            top_outer + (Self::TILE_SIZE - pill_h) * 0.5
        } else {
            top_outer
        };
        let mut controls = [Bounds::default(); 2];
        let mut window_pills = [None; 2];
        for side in 0..2 {
            if !has_side[side] {
                continue;
            }
            let pill_w = pill_widths[side];
            let pill_x = if side == 0 {
                left_pill_edge
            } else {
                (w - right_pill_edge - pill_w).max(left_pill_edge)
            };
            let pill = Bounds { x: pill_x, y: pill_y, width: pill_w, height: pill_h };
            if native_counts[side] > 0 {
                let btn_w = native[side].min((pill.width - Self::WINDOW_PILL_PAD * 2.0).max(0.0));
                if btn_w > 0.0 {
                    let btn_x = if side == 0 {
                        pill.x + Self::WINDOW_PILL_PAD
                    } else {
                        pill.x + pill.width - Self::WINDOW_PILL_PAD - btn_w
                    };
                    let btn_y = pill.y + (pill.height - btn_h) * 0.5;
                    controls[side] = Bounds { x: btn_x, y: btn_y, width: btn_w, height: btn_h };
                }
            }
            window_pills[side] = Some(pill);
        }
        let title = window_pills[1].or(window_pills[0]).unwrap_or_default();

        let grid_side_landscape = usize::from(swapped);
        let grid_top_landscape = match window_pills[grid_side_landscape] {
            Some(pill) => pill.y + pill.height + Self::WINDOW_PILL_GAP,
            None => top_outer,
        };
        let cross_avail = if !landscape {
            match window_pills {
                [Some(l), Some(r)] => {
                    let between = (r.x - Self::WINDOW_PILL_GAP) - (l.x + l.width + Self::WINDOW_PILL_GAP);
                    if between >= Self::TILE_SIZE {
                        between
                    } else {
                        (w - left_outer - right_outer).max(Self::TILE_SIZE)
                    }
                }
                [Some(p), None] | [None, Some(p)] => {
                    (w - left_outer - right_outer - (p.width + Self::WINDOW_PILL_GAP)).max(Self::TILE_SIZE)
                }
                [None, None] => (w - left_outer - right_outer).max(Self::TILE_SIZE),
            }
        } else {
            (h - grid_top_landscape - bottom_outer).max(Self::TILE_SIZE)
        };
        let fit_across = ((cross_avail + Self::TILE_GAP) / Self::TILE_STEP)
            .floor()
            .max(1.0) as usize;
        let max_cols = fit_across.min(Self::MAX_COLS);

        let count = grid_layout.tiles.len().min(Self::MAX_TILES);
        let zen_tile = grid_layout.tiles[..count]
            .iter()
            .position(|t| t.kind == PhoneTileKind::Capy)
            .or_else(|| grid_layout.tiles[..count].iter().position(|t| t.kind == PhoneTileKind::Menu));
        let zen_corner = if !landscape {
            let (x, y) = match window_pills {
                [Some(l), Some(r)] => {
                    let start = l.x + l.width + Self::WINDOW_PILL_GAP;
                    if (r.x - Self::WINDOW_PILL_GAP) - start >= Self::TILE_SIZE {
                        (start, top_outer)
                    } else {
                        (left_outer, (l.y + l.height).max(r.y + r.height) + Self::WINDOW_PILL_GAP)
                    }
                }
                [Some(l), None] => {
                    ((w - right_outer - Self::TILE_SIZE).max(l.x + l.width + Self::WINDOW_PILL_GAP), top_outer)
                }
                _ => (left_outer, top_outer),
            };
            Bounds { x, y, width: Self::TILE_SIZE, height: Self::TILE_SIZE }
        } else {
            let x = if swapped {
                (w - right_outer - Self::TILE_SIZE).max(0.0)
            } else {
                left_outer
            };
            Bounds { x, y: grid_top_landscape, width: Self::TILE_SIZE, height: Self::TILE_SIZE }
        };

        let (cols, rows, grid, tiles, empty_cells) = if hidden {
            let mut zen_tiles = vec![Bounds::default(); count];
            let (c, r, g) = if let Some(idx) = zen_tile {
                zen_tiles[idx] = zen_corner;
                (1, 1, zen_corner)
            } else {
                (0, 0, Bounds::default())
            };
            (c, r, g, zen_tiles, Vec::new())
        } else {
            Self::pack_grid(count, max_cols, viewport, landscape, swapped, safe, content, window_pills)
        };

        let slider_edge = if swapped { Edge::Left } else { Edge::Right };
        let sliders_peek = !landscape;

        let active_sliders = usize::from(bound_sliders[0]) + usize::from(bound_sliders[1]);
        let min_slider_h = if active_sliders == 2 && !landscape {
            Self::SLIDER_MIN_LENGTH * 2.0 + Self::SLIDER_GAP
        } else {
            Self::SLIDER_MIN_LENGTH
        };
        let (size, strength, size_active, strength_active, slide_in_dx) = if hidden || active_sliders == 0 {
            (Bounds::default(), Bounds::default(), Bounds::default(), Bounds::default(), 0.0)
        } else {
            let (rest_x, active_x) = if !landscape {
                if slider_edge == Edge::Left {
                    (safe_l - Self::SLIDER_PEEK, (safe_l + Self::SLIDER_EDGE_GAP).max(cl))
                } else {
                    (w - safe_r - Self::SLIDER_PEEK, w - (safe_r + Self::SLIDER_EDGE_GAP).max(cr) - Self::SLIDER_WIDTH)
                }
            } else {
                let x = if slider_edge == Edge::Left {
                    (safe_l + Self::SLIDER_EDGE_GAP).max(cl)
                } else {
                    w - (safe_r + Self::SLIDER_EDGE_GAP).max(cr) - Self::SLIDER_WIDTH
                };
                (x, x)
            };
            let column_dx = match (landscape && active_sliders == 2, slider_edge) {
                (false, _) => 0.0,
                (true, Edge::Left) => Self::SLIDER_WIDTH + Self::SLIDER_GAP,
                (true, _) => -(Self::SLIDER_WIDTH + Self::SLIDER_GAP),
            };
            let [size_dx, strength_dx] = if slider_edge == Edge::Left { [0.0, column_dx] } else { [column_dx, 0.0] };
            let inner_x = active_x + column_dx;
            let clears_grid_horizontally = if grid.width <= 0.0 {
                true
            } else if slider_edge == Edge::Left {
                inner_x + Self::SLIDER_WIDTH + Self::CAMERA_MARGIN <= grid.x
            } else {
                inner_x >= grid.x + grid.width + Self::CAMERA_MARGIN
            };
            let slider_side = usize::from(slider_edge == Edge::Right);
            let (v_top, v_bottom) = if !landscape {
                let top_base = (safe_t + Self::SIDE_MARGIN).max(ct);
                let pill_clear = window_pills[slider_side]
                    .map_or(0.0, |pill| pill.y + pill.height + Self::SIDE_MARGIN);
                let top = if clears_grid_horizontally {
                    top_base.max(pill_clear)
                } else {
                    top_base.max(pill_clear).max(grid.y + grid.height + Self::SIDE_MARGIN)
                };
                (top, h - bottom_outer)
            } else {
                let pad = if h - ct - cb >= 220.0 { 32.0 } else { Self::SIDE_MARGIN };
                let mut top = top_outer.max(pad);
                if let Some(pill) = window_pills[slider_side] {
                    top = top.max(pill.y + pill.height + Self::WINDOW_PILL_GAP);
                }
                let bottom = h - bottom_outer.max(pad);
                (top, bottom)
            };
            let avail_h = (v_bottom - v_top).max(0.0);
            let horizontally_valid = if !landscape { true } else { clears_grid_horizontally };
            if !horizontally_valid || avail_h < min_slider_h {
                (Bounds::default(), Bounds::default(), Bounds::default(), Bounds::default(), 0.0)
            } else {
                let slider_len = if landscape { avail_h } else { (avail_h - Self::SLIDER_GAP) * 0.5 }
                    .floor()
                    .clamp(Self::SLIDER_MIN_LENGTH, Self::SLIDER_MAX_LENGTH);
                if active_sliders == 2 {
                    let pair_h = if landscape { slider_len } else { slider_len * 2.0 + Self::SLIDER_GAP };
                    let ideal_top = (h - pair_h) * 0.5;
                    let pair_top = ideal_top.clamp(v_top, v_bottom - pair_h);
                    let size = Bounds { x: rest_x + size_dx, y: pair_top, width: Self::SLIDER_WIDTH, height: slider_len };
                    let strength = Bounds {
                        x: rest_x + strength_dx,
                        y: if landscape { pair_top } else { pair_top + slider_len + Self::SLIDER_GAP },
                        width: Self::SLIDER_WIDTH,
                        height: slider_len,
                    };
                    let size_active = Bounds { x: active_x + size_dx, ..size };
                    let strength_active = Bounds { x: active_x + strength_dx, ..strength };
                    (size, strength, size_active, strength_active, active_x - rest_x)
                } else {
                    let ideal_top = (h - slider_len) * 0.5;
                    let top = ideal_top.clamp(v_top, v_bottom - slider_len);
                    let rest = Bounds { x: rest_x, y: top, width: Self::SLIDER_WIDTH, height: slider_len };
                    let active = Bounds { x: active_x, ..rest };
                    if bound_sliders[0] {
                        (rest, Bounds::default(), active, Bounds::default(), active_x - rest_x)
                    } else {
                        (Bounds::default(), rest, Bounds::default(), active, active_x - rest_x)
                    }
                }
            }
        };

        let sliders_shown = size.height > 0.0 || strength.height > 0.0;
        let area_for = |bottom_inset: f32| -> Bounds {
            if hidden {
                Bounds {
                    x: cl,
                    y: ct,
                    width: (w - cl - cr).max(1.0),
                    height: (h - ct - bottom_inset).max(1.0),
                }
            } else if !landscape {
                let peek = if sliders_shown { Self::SLIDER_PEEK } else { 0.0 };
                let left = if slider_edge == Edge::Left { cl.max(peek) } else { cl };
                let right = if slider_edge == Edge::Right { cr.max(peek) } else { cr };
                let top = grid.y + grid.height;
                let bottom = (h - bottom_inset).max(top + 1.0);
                Bounds {
                    x: left,
                    y: top,
                    width: (w - left - right).max(1.0),
                    height: (bottom - top).max(1.0),
                }
            } else {
                let rails = || [size, strength].into_iter().filter(|rail| rail.height > 0.0);
                let left = if swapped {
                    rails().fold(cl, |left, rail| left.max(rail.x + rail.width))
                } else {
                    (grid.x + grid.width).max(cl)
                };
                let right = if swapped {
                    (w - grid.x).max(cr)
                } else {
                    rails().fold(cr, |right, rail| right.max(w - rail.x))
                };
                let top = ct;
                let bottom = (h - bottom_inset).max(top + 1.0);
                Bounds {
                    x: left,
                    y: top,
                    width: (w - left - right).max(1.0),
                    height: (bottom - top).max(1.0),
                }
            }
        };
        let clear_area = area_for(cb.max(keyboard));
        let work_area = area_for(cb);

        Self {
            viewport,
            landscape,
            swapped,
            hidden,
            keyboard,
            insets,
            safe_area,
            corners,
            gesture_insets,
            bars_visible,
            status_bar_top: portrait_bar,
            tile: Self::TILE_SIZE,
            icon: crate::HeaderSize::Medium.icon() as f32,
            capy_icon: Self::TILE_SIZE * 440. / 512.,
            cols,
            rows,
            max_cols,
            grid,
            tiles,
            empty_cells,
            zen_tile,
            zen_corner,
            slider_edge,
            sliders_peek,
            size,
            strength,
            size_active,
            strength_active,
            slide_in_dx,
            window_pills,
            title,
            controls,
            safe_content_rect,
            slider_interaction_rect,
            clear_area,
            work_area,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PhoneMenuNavigation {
    stack: Vec<PhoneMenuRoute>,
}

impl serde::Serialize for PhoneMenuNavigation {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(2))?;
        map.serialize_entry("menu_route", &self.current())?;
        map.serialize_entry("menu_parent", &self.parent())?;
        map.end()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PhoneMenuPage {
    pub route: PhoneMenuRoute,
    pub parent: Option<PhoneMenuRoute>,
    pub menu: crate::ContextMenu,
}

pub fn next_phone_serial(serial: u64) -> u64 { serial.wrapping_add(1).max(1) }

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct PhoneMenuRoute {
    pub page: Option<crate::MenuPageId>,
    pub path: Vec<[u32; 2]>,
}

impl PhoneMenuRoute {
    pub fn name(&self) -> String {
        let root = match self.page {
            None => "main".into(),
            Some(crate::MenuPageId::Drawings) => "drawings".into(),
            Some(crate::MenuPageId::Workspaces) => "workspaces".into(),
            Some(crate::MenuPageId::OneFingerDrag) => "one-finger-drag".into(),
            Some(crate::MenuPageId::Application(menu)) => format!("application-{menu:?}").to_ascii_lowercase(),
        };
        self.path.iter().flatten().fold(root, |name, index| format!("{name}-{index}"))
    }

    fn child(&self, position: [usize; 2], item: &crate::ContextMenuItem) -> Self {
        if let Some(page) = item.page {
            return Self { page: Some(page), path: Vec::new() };
        }
        let mut next = self.clone();
        next.path.push(position.map(|index| index as u32));
        next
    }
}

impl PhoneMenuNavigation {
    pub fn current(&self) -> PhoneMenuRoute {
        self.stack.last().cloned().unwrap_or_default()
    }

    pub fn parent(&self) -> Option<PhoneMenuRoute> {
        (!self.stack.is_empty()).then(|| self.stack.iter().rev().nth(1).cloned().unwrap_or_default())
    }

    pub(crate) fn clear(&mut self) {
        self.stack.clear();
    }

    pub fn is_root(&self) -> bool {
        self.stack.is_empty()
    }

    pub fn depth(&self) -> usize {
        self.stack.len()
    }

    pub(crate) fn pages(menu: &crate::ContextMenu) -> Vec<PhoneMenuPage> {
        fn visit(menu: crate::ContextMenu, route: PhoneMenuRoute, parent: Option<PhoneMenuRoute>, out: &mut Vec<PhoneMenuPage>) {
            out.push(PhoneMenuPage { route: route.clone(), parent, menu: menu.clone() });
            for (s, section) in menu.sections.into_iter().enumerate() {
                for (i, item) in section.into_iter().enumerate() {
                    if item.action.is_none() && item.enabled && !item.sections.is_empty() {
                        let next = route.child([s, i], &item);
                        visit(crate::ContextMenu { title: item.label, sections: item.sections }, next, Some(route.clone()), out);
                    }
                }
            }
        }
        let mut pages = Vec::new();
        visit(menu.clone(), PhoneMenuRoute::default(), None, &mut pages);
        pages
    }

    fn select_routes<'a>(&mut self, pages: impl Iterator<Item = (&'a PhoneMenuRoute, Option<&'a PhoneMenuRoute>)>, route: &PhoneMenuRoute) -> bool {
        let pages = pages.collect::<Vec<_>>();
        if !pages.iter().any(|(id, _)| *id == route) {
            return false;
        }
        let mut current = route;
        let mut stack = Vec::new();
        while *current != PhoneMenuRoute::default() {
            let Some(parent) = pages.iter().find(|(id, _)| *id == current).and_then(|(_, parent)| *parent) else {
                return false;
            };
            stack.push(current.clone());
            current = parent;
            if stack.len() > pages.len() {
                return false;
            }
        }
        self.stack = stack.into_iter().rev().collect();
        true
    }

    pub(crate) fn back(&mut self) -> bool {
        self.stack.pop().is_some()
    }

    pub(crate) fn select_menu(&mut self, menu: &PhoneMenu, route: &PhoneMenuRoute) -> bool {
        let mut pages = Self::pages(&menu.list).into_iter().map(|page| (page.route, page.parent)).collect::<Vec<_>>();
        for page in [crate::MenuPageId::Drawings, crate::MenuPageId::OneFingerDrag] {
            pages.push((PhoneMenuRoute { page: Some(page), path: Vec::new() }, Some(PhoneMenuRoute::default())));
        }
        self.select_routes(pages.iter().map(|(route, parent)| (route, parent.as_ref())), route)
    }

    pub(crate) fn retain(&mut self, menu: Option<&PhoneMenu>) -> bool {
        let before = self.stack.clone();
        if let Some(menu) = menu {
            while !self.select_menu(menu, &self.current()) {
                if !self.back() {
                    break;
                }
            }
        } else {
            self.clear();
        }
        self.stack != before
    }
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct PhoneMenu {
    pub strip: Vec<crate::ContextMenuItem>,
    pub list: crate::ContextMenu,
    pub finger: crate::ContextMenu,
    pub switcher: Option<PhoneMenuSwitcher>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct PhoneMenuSwitcher {
    pub label: String,
    pub action: crate::UiAction,
    pub choices: Vec<crate::ContextMenuItem>,
    pub options: crate::ContextMenuItem,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct PhoneMenuRow {
    pub label: String,
    pub icon: Option<std::sync::Arc<str>>,
    pub icon_mark: Option<std::sync::Arc<str>>,
    pub filled_icon_choice: bool,
    pub selected: Option<bool>,
    pub action: Option<crate::UiAction>,
    pub enabled: bool,
    pub hint: String,
    pub bindings: Vec<crate::NativeKeyBinding>,
    pub is_heading: bool,
    pub target: Option<PhoneMenuRoute>,
    pub close: Option<PhoneMenuClose>,
    pub count: String,
    pub ellipsis: PhoneMenuEllipsis,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PhoneMenuEllipsis {
    End,
    Middle,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct PhoneMenuClose {
    pub action: crate::UiAction,
    pub label: String,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct PhoneMenuPageView {
    pub id: PhoneMenuRoute,
    pub parent: Option<PhoneMenuRoute>,
    pub title: String,
    pub checks: bool,
    pub sections: Vec<Vec<PhoneMenuRow>>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct PhoneMenuView {
    pub strip: Vec<crate::ContextMenuItem>,
    pub switcher: Option<PhoneMenuSwitcher>,
    pub pages: Vec<PhoneMenuPageView>,
    pub close_width: f32,
}

impl PhoneMenu {
    pub fn view(&self, drawings: &crate::DrawingSelector, platform: crate::Platform, localization: &crate::Localizer) -> PhoneMenuView {
        let mut menu = self.list.clone();
        if let Some(save) = menu.sections[0].first_mut() {
            save.icon_mark = drawings.unsaved.clone();
        }
        menu.sections[0].insert(0, drawings.page.clone());
        let mut pages = PhoneMenuNavigation::pages(&menu);
        pages.push(PhoneMenuPage {
            route: PhoneMenuRoute { page: Some(crate::MenuPageId::OneFingerDrag), path: Vec::new() },
            parent: Some(PhoneMenuRoute::default()),
            menu: self.finger.clone(),
        });
        let pages = pages
            .into_iter()
            .map(|page| {
                let sections = page
                    .menu
                    .sections
                    .into_iter()
                    .enumerate()
                    .map(|(s, section)| {
                        section
                            .into_iter()
                            .enumerate()
                            .map(|(i, mut item)| {
                                let target = (item.action.is_none() && item.enabled && !item.sections.is_empty())
                                    .then(|| page.route.child([s, i], &item));
                                let close = match item.action {
                                    Some(crate::UiAction::Phone { action: PhoneAction::Drawing { id, close: false } }) => {
                                        Some(PhoneMenuClose {
                                            action: crate::UiAction::Phone { action: PhoneAction::Drawing { id, close: true } },
                                            label: item.hint.clone(),
                                        })
                                    }
                                    _ => None,
                                };
                                let count = if item.page == Some(crate::MenuPageId::Drawings) {
                                    item.label = drawings.label.clone();
                                    drawings.count.clone()
                                } else {
                                    String::new()
                                };
                                item.bindings.retain(|binding| binding.chord.available(platform));
                                item.bindings.truncate(1);
                                let hint = item.bindings.first().map(|binding| binding.localized_label(platform, localization)).unwrap_or_default();
                                let is_heading = item.is_heading();
                                let action = item.action.map(|action| {
                                    if page.route.page == Some(crate::MenuPageId::Drawings) {
                                        action
                                    } else {
                                        crate::UiAction::Phone {
                                            action: PhoneAction::MenuActivate {
                                                route: page.route.clone(),
                                                action: Box::new(action),
                                            },
                                        }
                                    }
                                });
                                PhoneMenuRow {
                                    is_heading,
                                    label: item.label,
                                    icon: item.icon,
                                    icon_mark: item.icon_mark,
                                    filled_icon_choice: item.filled_icon_choice,
                                    selected: item.selected,
                                    action,
                                    enabled: item.enabled,
                                    hint: if close.is_some() { String::new() } else { hint },
                                    bindings: item.bindings,
                                    target,
                                    ellipsis: if close.is_some() { PhoneMenuEllipsis::Middle } else { PhoneMenuEllipsis::End },
                                    close,
                                    count,
                                }
                            })
                            .collect::<Vec<_>>()
                    })
                    .collect::<Vec<_>>();
                PhoneMenuPageView {
                    id: page.route,
                    parent: page.parent,
                    title: page.menu.title,
                    checks: sections.iter().flatten().any(|row| row.selected.is_some()),
                    sections,
                }
            })
            .collect();
        let switcher = self.switcher.clone().map(|mut switcher| {
            for choice in &mut switcher.choices {
                choice.action = choice.action.take().map(|action| crate::UiAction::Phone {
                    action: PhoneAction::MenuActivate {
                        route: PhoneMenuRoute::default(),
                        action: Box::new(action),
                    },
                });
            }
            switcher
        });
        PhoneMenuView { strip: self.strip.clone(), switcher, pages, close_width: 34. }
    }
}

impl<R: layer_render::CanvasRenderer> crate::UiSession<R> {
    pub fn phone_menu(&self) -> Option<PhoneMenu> {
        self.phone_layout()?;
        let mut primary = self.application_menu(crate::ApplicationMenu::Primary);
        let save = primary.save_row();
        let mut sections = primary.sections.split_off(2);
        let fixed = self.state().workspace.layout.fixed_settings();
        let grid = self.state().effective_phone_grid();
        let mut pickers = Vec::new();
        let mut offer = |label: String, picker, icon: &str, enabled| {
            if !grid.tiles.iter().any(|t| t.kind.control().and_then(|c| c.drawer_picker_in(true)) == Some(picker)) {
                let mut item = crate::ContextMenuItem::command(label, crate::UiAction::Phone { action: PhoneAction::Picker { picker } });
                item.icon = Some(icon.into());
                item.enabled = enabled;
                pickers.push(item);
            }
        };
        let fill_and_shape = self.localization().text(crate::MessageId::BRUSH_LIBRARY_FILL_AND_SHAPE_TITLE).to_string();
        offer(fill_and_shape, crate::DrawerPicker::FillAndShape, "layer-fill-symbolic", true);
        if fixed {
            let select = self.published_command(crate::CommandId::Select);
            let label = select.label.to_string();
            let enabled = select.enabled;
            offer(label, crate::DrawerPicker::Select, "layer-select-symbolic", enabled);
            let filters = crate::Panel::Adjustments.localized_label(self.localization()).to_string();
            offer(filters, crate::DrawerPicker::Filters, "layer-adjustments-symbolic", true);
        }
        if !pickers.is_empty() {
            sections.insert(0, pickers);
        }
        sections.insert(0, save.into_iter().collect());
        let list = crate::ContextMenu { title: primary.title.clone(), sections };
        let commands = phone_menu_footer_commands(self.state().platform)
            .iter()
            .copied()
            .filter(|id| self.state().command_available(*id))
            .map(|id| {
                let command = self.published_command(id);
                crate::ContextMenuItem {
                    enabled: command.enabled,
                    ..crate::ContextMenuItem::command(command.label.to_string(), crate::UiAction::Invoke { command: id })
                }
            });
        let strip = order_phone_menu_footer(
            commands
                .chain(primary.sections.into_iter().flatten())
                .map(|item| self.phone_strip_item(item))
                .collect(),
        );
        Some(PhoneMenu {
            strip,
            list,
            finger: self.one_finger_drag_menu(),
            switcher: self.phone_menu_switcher(),
        })
    }

    fn phone_strip_item(&self, item: crate::ContextMenuItem) -> crate::ContextMenuItem {
        let (icon, selected) = match &item.action {
            Some(crate::UiAction::Phone { action: PhoneAction::SwapSides }) => (Some("swap-sides"), item.selected),
            Some(crate::UiAction::Phone { action: PhoneAction::MenuOpen { page: crate::MenuPageId::OneFingerDrag, .. } }) => {
                (Some("finger-draw"), None)
            }
            Some(crate::UiAction::Invoke { command }) => (
                self.published_command(*command).icon,
                (*command == crate::CommandId::Fullscreen).then(|| self.published_command(*command).selected),
            ),
            _ => (None, None),
        };
        let tooltip = item.tooltip.or_else(|| match &item.action {
            Some(crate::UiAction::Invoke { command }) => {
                let tip = &self.published_command(*command).tooltip;
                (!tip.is_empty()).then(|| tip.clone().into())
            }
            _ => (!item.label.is_empty()).then(|| item.label.clone().into()),
        });
        crate::ContextMenuItem {
            icon: icon.map(|icon| format!("layer-{icon}-symbolic").into()),
            tooltip,
            selected,
            ..item
        }
    }

    fn phone_menu_switcher(&self) -> Option<PhoneMenuSwitcher> {
        let workspace = self.managed_workspace.as_ref().filter(|workspace| !workspace.switcher.is_empty())?;
        let localization = self.localization();
        let choices = workspace
            .switcher
            .iter()
            .map(|choice| {
                crate::ContextMenuItem::command(
                    &choice.name,
                    crate::UiAction::WorkspaceManager {
                        command: crate::WorkspaceCommand::Switch { id: choice.id.clone() },
                    },
                )
                .radio(choice.id == workspace.id)
            })
            .collect();
        let action = crate::UiAction::Phone {
            action: PhoneAction::MenuOpen { page: crate::MenuPageId::Workspaces, menu: None },
        };
        let mut options = crate::ContextMenuItem::command(
            localization.text(crate::MessageId::WORKSPACE_SWITCHER_OPTIONS).to_string(),
            action.clone(),
        );
        options.icon = Some("layer-more-small-symbolic".into());
        Some(PhoneMenuSwitcher {
            label: localization.text(crate::MessageId::WORKSPACE_WORKSPACES).to_string(),
            action,
            choices,
            options,
        })
    }
}

pub(crate) fn phone_menu_footer_commands(platform: crate::Platform) -> &'static [crate::CommandId] {
    if platform.web() {
        &[crate::CommandId::Gallery, crate::CommandId::Settings, crate::CommandId::Fullscreen]
    } else {
        &[crate::CommandId::Gallery, crate::CommandId::Settings]
    }
}

fn order_phone_menu_footer(mut strip: Vec<crate::ContextMenuItem>) -> Vec<crate::ContextMenuItem> {
    let take_command = |items: &mut Vec<crate::ContextMenuItem>, command: crate::CommandId| {
        let pos = items
            .iter()
            .position(|item| item.action == Some(crate::UiAction::Invoke { command }))?;
        Some(items.remove(pos))
    };
    let capy = take_command(&mut strip, crate::CommandId::ZenMode);
    let fullscreen = take_command(&mut strip, crate::CommandId::Fullscreen);
    if let Some(search) = take_command(&mut strip, crate::CommandId::SearchCommands) {
        let pos = strip
            .iter()
            .position(|item| item.action == Some(crate::UiAction::Invoke { command: crate::CommandId::Settings }))
            .unwrap_or(strip.len());
        strip.insert(pos, search);
    }
    if let Some(capy) = capy {
        strip.insert(0, capy);
    }
    if let Some(fullscreen) = fullscreen {
        strip.push(fullscreen);
    }
    strip
}

fn px_to_logical_min(px: i32, scale: f64) -> f32 {
    let mut v = (px as f64 / scale) as f32;
    while (f64::from(v) * scale).floor() < px as f64 {
        v = v.next_up();
    }
    v
}

fn px_to_logical_max(px: i32, scale: f64) -> f32 {
    let mut v = (px as f64 / scale) as f32;
    while (f64::from(v) * scale).ceil() > px as f64 {
        v = v.next_down();
    }
    v
}

fn merge_px_intervals(intervals: &mut Vec<(i32, i32)>) {
    intervals.retain(|&(a, b)| b > a);
    intervals.sort_by_key(|&(a, b)| (a, b));
    let mut out: Vec<(i32, i32)> = Vec::with_capacity(intervals.len());
    for (start, end) in intervals.drain(..) {
        if let Some(last) = out.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
        } else {
            out.push((start, end));
        }
    }
    *intervals = out;
}

fn px_interval_total(intervals: &[(i32, i32)]) -> i32 {
    intervals.iter().map(|&(a, b)| (b - a).max(0)).sum()
}

fn subtract_px_intervals(range: (i32, i32), existing: &[(i32, i32)]) -> Vec<(i32, i32)> {
    if range.1 <= range.0 {
        return Vec::new();
    }
    let mut pieces = vec![range];
    for &(s, e) in existing {
        let mut next = Vec::with_capacity(pieces.len());
        for (ps, pe) in pieces {
            if e <= ps || s >= pe {
                next.push((ps, pe));
            } else {
                if s > ps {
                    next.push((ps, s));
                }
                if e < pe {
                    next.push((e, pe));
                }
            }
        }
        pieces = next;
    }
    pieces
}

fn add_budgeted_px_interval(
    claimed: &mut Vec<(i32, i32)>,
    range: (i32, i32),
    center: Option<i32>,
    extra_cap: i32,
    budget: i32,
) {
    let mut remaining = (budget - px_interval_total(claimed)).max(0).min(extra_cap.max(0));
    if remaining <= 0 || range.1 <= range.0 {
        return;
    }
    let pieces = subtract_px_intervals(range, claimed);
    let Some(center) = center else {
        for (ps, pe) in pieces {
            let take = (pe - ps).min(remaining);
            if take <= 0 {
                break;
            }
            claimed.push((ps, ps + take));
            remaining -= take;
        }
        merge_px_intervals(claimed);
        return;
    };
    let mut before = Vec::new();
    let mut after = Vec::new();
    for (ps, pe) in pieces {
        if pe <= center {
            before.push((ps, pe));
        } else if ps >= center {
            after.push((ps, pe));
        } else {
            before.push((ps, center));
            after.push((center, pe));
        }
    }
    before.reverse();
    let avail_before = px_interval_total(&before);
    let avail_after = px_interval_total(&after);
    let half = remaining / 2;
    let mut left_rem = (half.min(avail_before) + (remaining - half - avail_after).max(0)).min(avail_before);
    let mut right_rem = (remaining - left_rem).min(avail_after);
    for (ps, pe) in before {
        let take = (pe - ps).min(left_rem);
        if take <= 0 {
            break;
        }
        claimed.push((pe - take, pe));
        left_rem -= take;
    }
    for (ps, pe) in after {
        let take = (pe - ps).min(right_rem);
        if take <= 0 {
            break;
        }
        claimed.push((ps, ps + take));
        right_rem -= take;
    }
    merge_px_intervals(claimed);
}

#[cfg(test)]
mod menu_tests {
    use super::*;
    use crate::{ApplicationMenu, ContextMenu, ContextMenuItem, Localizer, UiLanguage};

    fn menu() -> ContextMenu {
        let mut menu = ContextMenu {
            title: "Main Menu".into(),
            sections: vec![vec![
                ContextMenuItem::submenu(
                    "File",
                    vec![vec![ContextMenuItem::submenu(
                        "Nested",
                        vec![vec![ContextMenuItem::command(
                            "Save",
                            crate::UiAction::Invoke { command: crate::CommandId::SaveDocument },
                        )]],
                    )]],
                ),
                ContextMenuItem::submenu(
                    "Window",
                    vec![vec![ContextMenuItem::submenu(
                        "Workspaces",
                        vec![vec![ContextMenuItem::command(
                            "Manage Workspaces…",
                            crate::UiAction::Invoke { command: crate::CommandId::Settings },
                        )]],
                    )]],
                ),
            ]],
        };
        for (item, id) in menu.sections[0].iter_mut().zip([ApplicationMenu::File, ApplicationMenu::Window]) {
            item.page = Some(crate::MenuPageId::Application(id));
        }
        menu.sections[0][1].sections[0][0].page = Some(crate::MenuPageId::Workspaces);
        menu
    }

    #[test]
    fn menu_navigation_preserves_ancestors_and_rejects_missing_pages() {
        let menu = PhoneMenu { strip: Vec::new(), list: menu(), finger: ContextMenu::default(), switcher: None };
        let pages = PhoneMenuNavigation::pages(&menu.list);
        assert_eq!(
            pages.iter().map(|page| page.route.name()).collect::<Vec<_>>(),
            ["main", "application-file", "application-file-0-0", "application-window", "workspaces"]
        );
        let mut navigation = PhoneMenuNavigation::default();
        assert!(navigation.select_menu(&menu, &pages[2].route));
        assert_eq!(navigation.parent(), Some(pages[1].route.clone()));
        let invalid = PhoneMenuRoute { page: None, path: vec![[99, 99]] };
        assert!(!navigation.select_menu(&menu, &invalid));
        assert_eq!(navigation.current(), pages[2].route);
        assert!(navigation.back());
        assert_eq!(navigation.current(), pages[1].route);
        assert!(navigation.back());
        assert!(!navigation.back());
        assert!(navigation.is_root());
        let mut disabled = menu.clone();
        disabled.list.sections[0][0].enabled = false;
        assert!(!navigation.select_menu(&disabled, &pages[2].route));
        assert!(navigation.is_root());
    }

    #[test]
    fn workspace_route_keeps_window_as_back_destination_in_each_language() {
        for language in UiLanguage::ALL {
            let localization = Localizer::shared(language);
            let mut menu = PhoneMenu { strip: Vec::new(), list: menu(), finger: ContextMenu::default(), switcher: None };
            menu.list.sections[0][1].label = ApplicationMenu::Window.localized_label(&localization).to_string();
            menu.list.sections[0][1].sections[0][0].label = localization.text(crate::MessageId::WORKSPACE_WORKSPACES).to_string();
            let mut navigation = PhoneMenuNavigation::default();
            assert!(navigation.select_menu(&menu, &PhoneMenuRoute { page: Some(crate::MenuPageId::Workspaces), path: Vec::new() }));
            assert_eq!(navigation.current().page, Some(crate::MenuPageId::Workspaces));
            assert!(navigation.back());
            assert_eq!(navigation.current().page, Some(crate::MenuPageId::Application(ApplicationMenu::Window)));
        }
    }
}
