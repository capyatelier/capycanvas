use super::*;
use crate::customization::{CustomizationError, ToolDestination};
use std::collections::{BTreeMap, HashSet};

type MenuToolbarMut<'a> = (&'a mut Option<[f32; 2]>, &'a mut Vec<ToolbarTile>, &'a mut TileStyle);

const QUICK_MENU_BIN_SIZE: f32 = 44.0;
const QUICK_MENU_BIN_GAP: f32 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QuickMenuDropSource {
    ExternalControl(ToolbarControl),
    MenuTile { menu: u32, toolbar: u32, tile: u32, control: ToolbarControl },
    ExternalPanel(Panel),
    MenuTab { menu: u32, panel: Panel },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum QuickMenuDropHit {
    Target {
        target: DockTarget,
        bounds: Bounds,
        copy: bool,
        hovered_tab: Option<Panel>,
    },
    Bin {
        bounds: Bounds,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QuickMenuDragOutcome {
    Outside(u32),
    OverMenu,
    Dropped(u32),
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn project_quick_menu_panels(&mut self) {
        let panels = self.state.settings.project_quick_menu_panels(&self.state.localization);
        self.sync_quick_menu_panels(panels);
    }

    pub(super) fn quick_menu_viewport(&self) -> [f32; 2] {
        self.logical_viewport
            .or(self.interaction.viewport)
            .unwrap_or(self.state.camera.viewport.map(|v| v as f32))
    }

    pub(super) fn quick_menu_scale(&self) -> f32 {
        self.logical_viewport
            .map_or(1., |v| (self.state.camera.viewport[0] as f32 / v[0]).max(f32::EPSILON))
    }

    pub(super) fn quick_menu_observe_pointer(&mut self, position_physical: [f32; 2]) {
        if position_physical.iter().all(|v| v.is_finite()) {
            let scale = self.quick_menu_scale();
            self.quick_menu.last_pointer = Some([position_physical[0] / scale, position_physical[1] / scale]);
        }
    }

    pub(super) fn quick_menu_observe_pencil(&mut self, position_physical: [f32; 2]) {
        if position_physical.iter().all(|v| v.is_finite()) {
            let scale = self.quick_menu_scale();
            self.quick_menu.last_pencil = Some([position_physical[0] / scale, position_physical[1] / scale]);
        }
    }

    pub fn set_quick_menu_canvas_pointer(&mut self, position: Option<[f32; 2]>) {
        self.quick_menu.last_pointer = position.filter(|p| p.iter().all(|v| v.is_finite()));
    }

    pub(super) fn quick_menu_clear_pointer(&mut self) {
        self.quick_menu.last_pointer = None;
    }

    fn quick_menu_free_center(&self) -> [f32; 2] {
        let free = self.state.workspace.layout.free_area(self.quick_menu_viewport());
        [free.x + free.width * 0.5, free.y + free.height * 0.5]
    }

    pub(super) fn quick_menu_pencil_origin(&self, position_logical: Option<[f32; 2]>) -> [f32; 2] {
        position_logical
            .filter(|p| p.iter().all(|v| v.is_finite()))
            .or(self.quick_menu.last_pencil)
            .unwrap_or_else(|| self.quick_menu_free_center())
    }

    fn quick_menu_open_origin(&self, origin: Option<[f32; 2]>) -> [f32; 2] {
        if let Some(pos) = origin.filter(|p| p.iter().all(|v| v.is_finite())) {
            return pos;
        }
        if let Some(pos) = self.quick_menu.last_pointer {
            return pos;
        }
        self.quick_menu_free_center()
    }

    fn quick_menu_default_tab(&self, menu: &QuickMenu) -> QuickMenuTabKey {
        for candidate in [
            self.quick_menu.last_tabs.get(&menu.id).copied(),
            self.state.settings.quick_menu_tabs.get(&menu.id).copied(),
        ] {
            if let Some(key) = candidate && menu.tabs.iter().any(|t| t.key() == key) {
                return key;
            }
        }
        menu.tabs[0].key()
    }

    fn close_quick_menu_child_drawer(&mut self, keep_panel: Option<Panel>) {
        let Some(qm_id) = self.open_quick_menu_surface_id() else { return };
        if self
            .state
            .customization
            .drawer
            .as_ref()
            .and_then(|d| d.opener)
            .is_some_and(|o| o.surface == qm_id && keep_panel.is_none_or(|tab| o.tab != Some(tab)))
        {
            self.state.customization.drawer = None;
            if matches!(self.state.phone.sheet, Some(PhoneSheetKind::Drawer(_))) {
                self.state.phone.sheet = None;
            }
        }
    }

    pub(super) fn quick_menu_available_bounds(&self, viewport: [f32; 2]) -> Bounds {
        let phone = self.state.phone_presentation(viewport);
        crate::drawers::quick_menu_available_area(phone.as_ref(), self.state.phone.safe_area, viewport)
    }

    pub(super) fn quick_menu_current_bounds(&self, viewport: [f32; 2]) -> Option<Bounds> {
        let drawer = self.state.customization.quick_menu.as_ref()?;
        if let Some(bounds) = self.interaction.facts.quick_menu
            && [bounds.x, bounds.y, bounds.width, bounds.height].into_iter().all(f32::is_finite)
            && bounds.width > 0.0
            && bounds.height > 0.0
        {
            return Some(bounds);
        }
        self.quick_menu_estimated_bounds_in(drawer, viewport)
    }

    fn quick_menu_estimated_bounds(&self, drawer: &ContentDrawer) -> Option<Bounds> {
        self.quick_menu_estimated_bounds_in(drawer, self.quick_menu_viewport())
    }

    fn quick_menu_estimated_bounds_in(&self, drawer: &ContentDrawer, viewport: [f32; 2]) -> Option<Bounds> {
        let active = drawer.columns.first().and_then(|c| c.first()).copied()?;
        let layout = &self.state.workspace.layout;
        let measure = self.state.customization.drawer_measure(drawer, &self.layout_resolve_input(), viewport)?;
        let tab_h = if drawer.tabs.is_some() { TAB_BAR_HEIGHT } else { 0.0 };
        let body_h = if active.kind() == PanelKind::Tiles {
            layout.quick_menu_toolbar_height(active, measure.placement.bounds.width)
        } else if active == Panel::Color {
            let mut heights = vec![0.0];
            let _ = measure.fit_color(&mut heights, 0, tab_h + 2.0 * PANEL_CONTENT_INSET, self.state.display_colors().has_hdr_picker());
            return measure.placement(&heights).map(|p| p.bounds);
        } else {
            layout
                .measurements
                .iter()
                .find(|m| m.panel == active && m.content_height > 0.0)
                .map_or(360.0, |m| m.content_height)
        };
        measure.placement(&[body_h + tab_h]).map(|p| p.bounds)
    }

    pub(super) fn quick_menu_interaction_active(&self) -> bool {
        self.quick_menu.interaction.is_some()
    }

    fn quick_menu_drag_active(&self) -> bool {
        matches!(
            self.quick_menu.interaction,
            Some(
                QuickMenuInteraction::MenuTab { .. }
                    | QuickMenuInteraction::MenuTile { .. }
                    | QuickMenuInteraction::ExternalControl { .. }
            )
        ) || self.workspace_drag.is_some()
            || self.bubble_state.moving()
    }

    fn open_quick_menu_active_tab(&self, menu_id: u32) -> Option<QuickMenuTabKey> {
        let open = self.state.customization.quick_menu.as_ref()?;
        if open.quick_menu.as_ref()?.menu != menu_id {
            return None;
        }
        let active_panel = open.columns.first()?.first().copied()?;
        let menus = self.state.settings.effective_quick_menus();
        menus
            .iter()
            .find(|m| m.id == menu_id)?
            .tab_for_panel(active_panel)
            .map(QuickMenuTab::key)
    }

    fn quick_menu_switch_drawer_tab(
        &mut self,
        menu: u32,
        panel: Panel,
        top_left: Option<[f32; 2]>,
    ) -> Result<(QuickMenuTabKey, u32), String> {
        let Some(open) = self.state.customization.quick_menu.as_ref() else {
            return Err("Quick menu is not open".into());
        };
        let Some(qm) = open.quick_menu.as_ref().filter(|q| q.menu == menu) else {
            return Err("Unknown quick menu".into());
        };
        let origin = qm.origin;
        let opened_by_keyboard = qm.opened_by_keyboard;
        let locked = top_left
            .filter(|p| p.iter().all(|v| v.is_finite()))
            .or(self.quick_menu.top_left)
            .or(qm.top_left)
            .or_else(|| self.quick_menu_estimated_bounds(open).map(|b| [b.x, b.y]));
        let (tab_key, next_drawer) = {
            let menus = self.state.settings.effective_quick_menus();
            let found = menus.iter().find(|m| m.id == menu).ok_or("Unknown quick menu")?;
            let tab = found.tab_for_panel(panel).ok_or("Unknown quick menu tab")?;
            (
                tab.key(),
                ContentDrawer::for_quick_menu(
                    found,
                    tab.panel(),
                    origin,
                    locked,
                    tab.size,
                    opened_by_keyboard,
                ),
            )
        };
        self.quick_menu.top_left = locked;
        self.interaction.facts.quick_menu = None;
        self.interaction.facts.quick_menu_tabs.clear();
        self.close_quick_menu_child_drawer(None);
        self.state.customization.quick_menu = Some(next_drawer);
        let extra = self.invalidate_controls(control_offers::SurfaceMask::WORKSPACE_TILES);
        Ok((tab_key, regions::CUSTOMIZATION | regions::LAYOUT | extra))
    }

    pub(super) fn quick_menu_restore_pre_drag_tab(&mut self) -> u32 {
        let Some((menu, key)) = self.quick_menu.pre_drag_tab.take() else {
            return 0;
        };
        if self.open_quick_menu_id() != Some(menu) {
            return 0;
        }
        self.quick_menu_switch_drawer_tab(menu, key.panel(), None)
            .map_or(0, |(_, r)| r)
    }

    fn quick_menu_restore_resize(&mut self, previous_top_left: Option<[f32; 2]>, previous_size: Option<[f32; 2]>) {
        self.quick_menu.top_left = previous_top_left;
        self.interaction.facts.quick_menu = None;
        if let Some(drawer) = self.state.customization.quick_menu.as_mut()
            && let Some(qm) = drawer.quick_menu.as_mut()
        {
            qm.top_left = previous_top_left;
            qm.tab_size = previous_size;
        }
    }

    pub(super) fn quick_menu_cancel_interaction(&mut self) -> u32 {
        let had_overlay = self.state.customization.quick_menu_drag.take().is_some();
        let restored = self.quick_menu_restore_pre_drag_tab();
        let Some(interaction) = self.quick_menu.interaction.take() else {
            return restored | if had_overlay { regions::CUSTOMIZATION } else { 0 };
        };
        if let QuickMenuInteraction::Resize { previous_top_left, previous_size, .. } = interaction {
            self.quick_menu_restore_resize(previous_top_left, previous_size);
            return restored | regions::CUSTOMIZATION | regions::LAYOUT;
        }
        restored | regions::CUSTOMIZATION
    }

    fn quick_menu_bin_rect(&self, menu_bounds: Bounds, viewport: [f32; 2]) -> Option<Bounds> {
        let available = self.quick_menu_available_bounds(viewport);
        if available.width < QUICK_MENU_BIN_SIZE || available.height < QUICK_MENU_BIN_SIZE {
            return None;
        }
        let x = (menu_bounds.x + (menu_bounds.width - QUICK_MENU_BIN_SIZE) * 0.5)
            .clamp(available.x, (available.x + available.width - QUICK_MENU_BIN_SIZE).max(available.x));
        let below_y = menu_bounds.y + menu_bounds.height + QUICK_MENU_BIN_GAP;
        if below_y + QUICK_MENU_BIN_SIZE <= available.y + available.height + 0.5 {
            return Some(Bounds { x, y: below_y, width: QUICK_MENU_BIN_SIZE, height: QUICK_MENU_BIN_SIZE });
        }
        let above_y = menu_bounds.y - QUICK_MENU_BIN_GAP - QUICK_MENU_BIN_SIZE;
        if above_y >= available.y - 0.5 {
            return Some(Bounds { x, y: above_y, width: QUICK_MENU_BIN_SIZE, height: QUICK_MENU_BIN_SIZE });
        }
        None
    }

    fn quick_menu_tab_hits(&self, menu: &QuickMenu) -> Vec<TabHit> {
        let group = quick_menu_tab_group(menu.id);
        let rects = self.interaction.facts.quick_menu_tabs.as_slice();
        if rects.len() == menu.tabs.len() && rects.iter().all(|b| b.width > 0.0) {
            rects
                .iter()
                .enumerate()
                .map(|(index, &bounds)| TabHit { group, index, bounds })
                .collect()
        } else {
            Vec::new()
        }
    }

    fn quick_menu_tab_drop_line(menu_bounds: Bounds, hits: &[TabHit], index: usize) -> Bounds {
        if hits.is_empty() {
            return Bounds { x: menu_bounds.x, y: menu_bounds.y, width: menu_bounds.width, height: 3.0 };
        }
        let slot = hits
            .get(index)
            .map(|t| t.bounds.x)
            .or_else(|| hits.last().map(|t| t.bounds.x + t.bounds.width))
            .unwrap_or(menu_bounds.x);
        Bounds {
            x: (slot - 1.5).clamp(menu_bounds.x, (menu_bounds.x + menu_bounds.width - 3.0).max(menu_bounds.x)),
            y: menu_bounds.y,
            width: 3.0,
            height: TAB_BAR_HEIGHT.min(menu_bounds.height),
        }
    }

    fn quick_menu_min_size(&self, menu: &QuickMenu, active: Panel, limits: Bounds, target_width: Option<f32>) -> [f32; 2] {
        let has_tabs = menu.tabs.len() > 1;
        let chrome = if has_tabs { TAB_BAR_HEIGHT } else { 0.0 };
        let tab_floor = if has_tabs {
            menu.tabs.len() as f32 * PANEL_CONTROL_METRICS.tab_bar_height
        } else {
            0.0
        };
        let (min_w, min_h) = if active.kind() == PanelKind::Tiles {
            let tile_size = self
                .state
                .workspace
                .layout
                .panel(active)
                .map_or(TileStyle::Medium.size(), |p| p.tile_style.size());
            let row_min = (chrome + tile_size[1] + 2.0 * TOOLBAR_PADDING).max(64.0);
            let reflow_min = target_width
                .map(|w| chrome + self.state.workspace.layout.quick_menu_toolbar_height(active, w))
                .unwrap_or(row_min);
            (
                (tile_size[0] + 2.0 * TOOLBAR_PADDING).max(tab_floor).max(64.0),
                reflow_min.max(row_min),
            )
        } else {
            let content_min_h = self
                .state
                .workspace
                .layout
                .measurements
                .iter()
                .find(|m| m.panel == active && m.content_height > 0.0)
                .map_or(TILE_SIZE, |m| {
                    if m.scroll.is_some() { m.minimum_content_height() } else { m.content_height.min(TILE_SIZE) }
                });
            (
                DockLayout::panel_min_width(active).max(tab_floor).max(64.0),
                (chrome + content_min_h).max(64.0),
            )
        };
        [min_w.min(limits.width), min_h.min(limits.height)]
    }

    pub(super) fn quick_menu_hit_target(
        &self,
        (drawer, menu, menu_bounds): (&ContentDrawer, &QuickMenu, Bounds),
        source: QuickMenuDropSource,
        position: [f32; 2],
        viewport: [f32; 2],
        drop_under: DropSurface,
    ) -> Option<QuickMenuDropHit> {
        let allow_bin = match source {
            QuickMenuDropSource::MenuTile { menu: m, .. } => m == menu.id,
            QuickMenuDropSource::MenuTab { menu: m, .. } => m == menu.id && menu.tabs.len() > 1,
            _ => false,
        };
        if allow_bin
            && let Some(bin) = self.quick_menu_bin_rect(menu_bounds, viewport)
            && bin.contains(position[0], position[1])
        {
            return Some(QuickMenuDropHit::Bin { bounds: bin });
        }
        if let QuickMenuDropSource::MenuTab { menu: m, .. } = source {
            if m != menu.id {
                return None;
            }
            let QuickMenuInteraction::MenuTab { drag: Some(tab_drag), .. } = self.quick_menu.interaction.as_ref()? else {
                return None;
            };
            let preview = tab_drag.preview(position)?;
            let hits = self.quick_menu_tab_hits(menu);
            let line = Self::quick_menu_tab_drop_line(menu_bounds, &hits, preview.insertion);
            return Some(QuickMenuDropHit::Target {
                target: DockTarget::Tab { group: quick_menu_tab_group(menu.id), index: Some(preview.insertion) },
                bounds: line,
                copy: false,
                hovered_tab: None,
            });
        }
        if drop_under != DropSurface::QuickMenu {
            return None;
        }
        if let QuickMenuDropSource::ExternalPanel(src_panel) = source {
            let valid = src_panel.kind() == PanelKind::Content
                || (src_panel.kind() == PanelKind::Tiles && !matches!(src_panel, Panel::QuickMenuToolbar(_)));
            if !valid {
                return None;
            }
            let already = src_panel.kind() == PanelKind::Content && menu.tab_for_panel(src_panel).is_some();
            if !already && menu.tabs.len() >= MAX_QUICK_MENU_TABS {
                return None;
            }
            let hits = self.quick_menu_tab_hits(menu);
            let index = if !hits.is_empty() && position[1] <= menu_bounds.y + TAB_BAR_HEIGHT {
                hits.iter()
                    .find(|t| position[0] < t.bounds.x + t.bounds.width * 0.5)
                    .map_or(hits.len(), |t| t.index)
            } else {
                menu.tabs.len()
            };
            let line = Self::quick_menu_tab_drop_line(menu_bounds, &hits, index);
            return Some(QuickMenuDropHit::Target {
                target: DockTarget::Tab { group: quick_menu_tab_group(menu.id), index: Some(index) },
                bounds: line,
                copy: !already,
                hovered_tab: None,
            });
        }
        let control = match source {
            QuickMenuDropSource::ExternalControl(c) | QuickMenuDropSource::MenuTile { control: c, .. } => c,
            _ => return None,
        };
        if control.validate_admission().is_err() {
            return None;
        }
        let has_tabs = drawer.tabs.is_some();
        let tab_h = if has_tabs { TAB_BAR_HEIGHT } else { 0.0 };
        if has_tabs && position[1] <= menu_bounds.y + tab_h {
            let hits = self.quick_menu_tab_hits(menu);
            let hit_tab = hits.iter().find(|t| t.bounds.contains(position[0], position[1]))?;
            let tab = menu.tabs.get(hit_tab.index)?;
            let QuickMenuTabContent::Toolbar { id: target_toolbar, .. } = tab.content else {
                return None;
            };
            let target_panel = Panel::QuickMenuToolbar(target_toolbar);
            let same = matches!(
                source,
                QuickMenuDropSource::MenuTile { menu: m, toolbar, .. } if m == menu.id && toolbar == target_toolbar
            );
            return Some(QuickMenuDropHit::Target {
                target: DockTarget::Tile { panel: target_panel, before: None },
                bounds: hit_tab.bounds,
                copy: !same,
                hovered_tab: Some(target_panel),
            });
        }
        let active_panel = drawer.columns.first().and_then(|c| c.first()).copied()?;
        let Panel::QuickMenuToolbar(active_toolbar) = active_panel else {
            return None;
        };
        let body = Bounds {
            x: menu_bounds.x,
            y: menu_bounds.y + tab_h,
            width: menu_bounds.width,
            height: (menu_bounds.height - tab_h).max(1.0),
        };
        let config = self.state.workspace.layout.panel(active_panel).ok()?;
        let tb = self.state.workspace.layout.drawer_toolbar(active_panel, body.width).ok()?;
        let tiles = config.tiles();
        let (index, line) = if tiles.is_empty() {
            (
                0,
                Bounds {
                    x: body.x + TOOLBAR_PADDING,
                    y: body.y + TOOLBAR_PADDING,
                    width: 3.0,
                    height: config.tile_style.size()[1].min((body.height - 2.0 * TOOLBAR_PADDING).max(3.0)),
                },
            )
        } else {
            let local = [position[0] - body.x, position[1] - body.y];
            let max_bottom = tb.layout.tiles.iter().map(|t| t.y + t.height).fold(0.0_f32, f32::max);
            let (idx, local_line) = if local[1] > max_bottom + config.tile_style.gap() {
                (tiles.len(), *tb.layout.insertion.last()?)
            } else {
                tb.layout
                    .drop_slot(local, body.width, body.height)
                    .or_else(|| tb.layout.insertion.last().map(|&l| (tiles.len(), l)))?
            };
            (idx, Bounds { x: body.x + local_line.x, y: body.y + local_line.y, ..local_line })
        };
        let same = matches!(
            source,
            QuickMenuDropSource::MenuTile { menu: m, toolbar, .. } if m == menu.id && toolbar == active_toolbar
        );
        if let QuickMenuDropSource::MenuTile { tile: src_tile, .. } = source
            && same
            && let Some(from) = tiles.iter().position(|t| t.id == src_tile)
        {
            let to = if index > from { index - 1 } else { index };
            if to == from {
                return None;
            }
        }
        let before = tiles.get(index).map(|t| t.id);
        Some(QuickMenuDropHit::Target {
            target: DockTarget::Tile { panel: active_panel, before },
            bounds: line,
            copy: !same,
            hovered_tab: None,
        })
    }

    pub(super) fn quick_menu_overlay_for(
        &self,
        menu: &QuickMenu,
        menu_bounds: Bounds,
        source: QuickMenuDropSource,
        hit: Option<&QuickMenuDropHit>,
        position: [f32; 2],
        viewport: [f32; 2],
    ) -> Option<QuickMenuDragOverlay> {
        let show_bin = match source {
            QuickMenuDropSource::MenuTile { menu: m, .. } => m == menu.id,
            QuickMenuDropSource::MenuTab { menu: m, .. } => m == menu.id && menu.tabs.len() > 1,
            _ => false,
        };
        let bin = show_bin.then(|| self.quick_menu_bin_rect(menu_bounds, viewport)).flatten();
        let tab = match &self.quick_menu.interaction {
            Some(QuickMenuInteraction::MenuTab { menu: m, panel, drag: Some(tab_drag), .. }) if *m == menu.id => {
                tab_drag.preview(position).map(|preview| WorkspaceTabPresentation {
                    group: tab_drag.group,
                    panel: *panel,
                    clip: tab_drag.clip,
                    source: tab_drag.source_bounds(),
                    preview,
                })
            }
            _ => None,
        };
        let (drop_hint, copy, hovered_tab, bin_hovered) = match hit {
            Some(QuickMenuDropHit::Bin { .. }) => (None, false, None, true),
            Some(QuickMenuDropHit::Target { target, bounds, copy, hovered_tab }) => {
                let hint = (tab.is_none() && hovered_tab.is_none()).then(|| DropHint {
                    target: target.clone(),
                    bounds: *bounds,
                });
                (hint, *copy, *hovered_tab, false)
            }
            None => (None, false, None, false),
        };
        if drop_hint.is_none() && !copy && hovered_tab.is_none() && bin.is_none() && tab.is_none() {
            return None;
        }
        Some(QuickMenuDragOverlay { drop_hint, copy, position, hovered_tab, bin, bin_hovered, tab })
    }

    pub(super) fn quick_menu_commit_drop(
        &mut self,
        source: QuickMenuDropSource,
        hit: QuickMenuDropHit,
    ) -> GateResult<u32> {
        let Some(menu_id) = self.open_quick_menu_id() else {
            return Ok(0);
        };
        match (source, hit) {
            (QuickMenuDropSource::MenuTile { menu, toolbar, tile, .. }, QuickMenuDropHit::Bin { .. }) => {
                Ok(self.quick_menu_action(QuickMenuAction::RemoveTile { menu, toolbar, tile })?.regions)
            }
            (QuickMenuDropSource::MenuTab { menu, panel }, QuickMenuDropHit::Bin { .. }) => {
                Ok(self.quick_menu_action(QuickMenuAction::RemoveTab { menu, panel })?.regions)
            }
            (
                QuickMenuDropSource::MenuTile { menu, toolbar: src_tb, tile, control },
                QuickMenuDropHit::Target { target: DockTarget::Tile { panel: Panel::QuickMenuToolbar(dst_tb), before }, .. },
            ) => {
                let action = if src_tb == dst_tb {
                    QuickMenuAction::MoveTile { menu, toolbar: dst_tb, tile, before }
                } else {
                    QuickMenuAction::InsertControl { menu, toolbar: dst_tb, before, control }
                };
                Ok(self.quick_menu_action(action)?.regions)
            }
            (
                QuickMenuDropSource::ExternalControl(control),
                QuickMenuDropHit::Target { target: DockTarget::Tile { panel: Panel::QuickMenuToolbar(dst_tb), before }, .. },
            ) => Ok(self
                .quick_menu_action(QuickMenuAction::InsertControl { menu: menu_id, toolbar: dst_tb, before, control })?
                .regions),
            (
                QuickMenuDropSource::ExternalPanel(src_panel),
                QuickMenuDropHit::Target { target: DockTarget::Tab { index, .. }, .. },
            ) => {
                let new_tab = if src_panel.kind() == PanelKind::Content {
                    QuickMenuNewTab::Panel { panel: src_panel }
                } else if src_panel.kind() == PanelKind::Tiles && !matches!(src_panel, Panel::QuickMenuToolbar(_)) {
                    QuickMenuNewTab::CopyToolbar { source: src_panel }
                } else {
                    return Ok(0);
                };
                self.quick_menu_add_tab(menu_id, new_tab, index).map(|(regions, _, _)| regions)
            }
            (
                QuickMenuDropSource::MenuTab { menu, panel },
                QuickMenuDropHit::Target { target: DockTarget::Tab { index: Some(insertion), .. }, .. },
            ) => {
                let menus = self.state.settings.effective_quick_menus();
                let Some(found) = menus.iter().find(|m| m.id == menu) else {
                    return Ok(0);
                };
                let Some(from) = found.tabs.iter().position(|t| t.panel() == panel) else {
                    return Ok(0);
                };
                let to = if insertion > from { insertion - 1 } else { insertion };
                if to == from || to >= found.tabs.len() {
                    return Ok(0);
                }
                let mut order: Vec<QuickMenuTabKey> = found.tabs.iter().map(QuickMenuTab::key).collect();
                let moved = order.remove(from);
                order.insert(to, moved);
                Ok(self.quick_menu_action(QuickMenuAction::ReorderTabs { menu, order })?.regions)
            }
            _ => Ok(0),
        }
    }

    fn quick_menu_add_tab(
        &mut self,
        menu_id: u32,
        tab: QuickMenuNewTab,
        index: Option<usize>,
    ) -> GateResult<(u32, QuickMenuTabKey, bool)> {
        let next_tb = self.state.settings.next_quick_menu_toolbar_id()?;
        let built = self.build_new_tab(&tab, next_tb)?;
        let target_key = built.key();
        let mut already = false;
        let regions = self.mutate_quick_menus(|menus, _, _| {
            let target = menus.iter_mut().find(|m| m.id == menu_id).ok_or("Unknown quick menu")?;
            if target.tabs.iter().any(|t| t.key() == target_key) {
                already = true;
                return Ok(None);
            }
            if target.tabs.len() >= MAX_QUICK_MENU_TABS {
                return Err("Quick menu tab limit reached".into());
            }
            let at = index.unwrap_or(target.tabs.len()).min(target.tabs.len());
            target.tabs.insert(at, built);
            Ok(Some(None))
        })?;
        if self.open_quick_menu_id() == Some(menu_id) {
            let selected = self.quick_menu_action(QuickMenuAction::SelectTab {
                menu: menu_id,
                panel: target_key.panel(),
                top_left: None,
            })?;
            return Ok((regions | selected.regions, target_key, already));
        }
        Ok((regions, target_key, already))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn step_quick_menu_drag(
        &mut self,
        source: QuickMenuDropSource,
        phase: ContactPhase,
        position: [f32; 2],
        viewport: [f32; 2],
        moved: bool,
        drop_under: DropSurface,
        before_commit: impl FnOnce(&mut Self) -> GateResult<()>,
    ) -> GateResult<QuickMenuDragOutcome> {
        if phase == ContactPhase::Cancel {
            self.state.customization.quick_menu_drag = None;
            let restored = self.quick_menu_restore_pre_drag_tab();
            return Ok(QuickMenuDragOutcome::Outside(restored));
        }
        let (hit, overlay) = {
            let menus = self.state.settings.effective_quick_menus();
            let active = self.state.customization.quick_menu.as_ref().and_then(|drawer| {
                let qm = drawer.quick_menu.as_ref()?;
                let menu = menus.iter().find(|m| m.id == qm.menu)?;
                let bounds = self.quick_menu_current_bounds(viewport)?;
                Some((drawer, menu, bounds))
            });
            match active {
                Some((drawer, menu, bounds)) => {
                    let hit = moved
                        .then(|| self.quick_menu_hit_target((drawer, menu, bounds), source, position, viewport, drop_under))
                        .flatten();
                    let overlay = (phase != ContactPhase::Up)
                        .then(|| self.quick_menu_overlay_for(menu, bounds, source, hit.as_ref(), position, viewport))
                        .flatten();
                    (hit, overlay)
                }
                None => (None, None),
            }
        };
        if phase == ContactPhase::Up {
            self.state.customization.quick_menu_drag = None;
            let Some(hit) = hit else {
                let restored = self.quick_menu_restore_pre_drag_tab();
                return Ok(QuickMenuDragOutcome::Outside(restored));
            };
            self.quick_menu.pre_drag_tab = None;
            before_commit(self)?;
            let regions = self.quick_menu_commit_drop(source, hit)?;
            if let Some(menu) = self.open_quick_menu_id()
                && let Some(key) = self.open_quick_menu_active_tab(menu)
            {
                self.quick_menu.last_tabs.insert(menu, key);
            }
            return Ok(QuickMenuDragOutcome::Dropped(regions));
        }
        self.state.customization.quick_menu_drag = overlay;
        Ok(if hit.is_some() {
            QuickMenuDragOutcome::OverMenu
        } else {
            QuickMenuDragOutcome::Outside(0)
        })
    }

    pub(super) fn quick_menu_drag_menu_tile(
        &mut self,
        panel: Panel,
        tile: u32,
        phase: ContactPhase,
        position: [f32; 2],
        viewport: [f32; 2],
        drop_under: DropSurface,
    ) -> GateResult<u32> {
        let Panel::QuickMenuToolbar(toolbar) = panel else {
            return Ok(0);
        };
        if phase == ContactPhase::Cancel {
            return Ok(self.quick_menu_cancel_interaction());
        }
        let (source, moved) = if phase == ContactPhase::Down {
            let Some(menu) = self.open_quick_menu_id() else {
                return Ok(0);
            };
            let Some(control) = self
                .state
                .workspace
                .layout
                .panel(panel)
                .ok()
                .and_then(|p| p.tiles().iter().find(|t| t.id == tile).map(|t| t.control))
            else {
                return Ok(0);
            };
            self.quick_menu.interaction = Some(QuickMenuInteraction::MenuTile {
                menu,
                toolbar,
                tile,
                control,
                press: position,
                moved: false,
            });
            (QuickMenuDropSource::MenuTile { menu, toolbar, tile, control }, false)
        } else {
            let Some(QuickMenuInteraction::MenuTile { menu, toolbar: active_tb, tile: active_tile, control, press, moved }) =
                self.quick_menu.interaction
            else {
                return Ok(0);
            };
            if active_tb != toolbar || active_tile != tile {
                return Ok(0);
            }
            let moved = moved || position != press;
            if phase == ContactPhase::Move {
                self.quick_menu.interaction = Some(QuickMenuInteraction::MenuTile {
                    menu,
                    toolbar,
                    tile,
                    control,
                    press,
                    moved,
                });
            }
            (QuickMenuDropSource::MenuTile { menu, toolbar, tile, control }, moved)
        };
        let outcome = self.step_quick_menu_drag(source, phase, position, viewport, moved, drop_under, |s| {
            s.quick_menu.interaction = None;
            Ok(())
        })?;
        if phase == ContactPhase::Up {
            self.quick_menu.interaction = None;
            let extra = match outcome {
                QuickMenuDragOutcome::Dropped(committed) => return Ok(regions::CUSTOMIZATION | committed),
                QuickMenuDragOutcome::Outside(restored) => restored,
                QuickMenuDragOutcome::OverMenu => 0,
            };
            let QuickMenuDropSource::MenuTile { control, .. } = source else { unreachable!() };
            let tear_off = moved
                && self.state.phone_presentation(viewport).is_none()
                && BubbleSource::for_control(control).is_some()
                && self.quick_menu_current_bounds(viewport).is_some_and(|b| b.distance_to(position) > crate::layout::WORKSPACE_PROXIMITY)
                && self.can_take_bubble_over(BubbleGrab::Tile { panel, tile }, position, viewport, drop_under);
            if tear_off {
                let mut total = extra | regions::CUSTOMIZATION | regions::BUBBLES;
                for step in [ContactPhase::Down, ContactPhase::Up] {
                    let change = self.drag_bubble(BubbleGrab::Tile { panel, tile }, step, position, viewport, None, drop_under)?;
                    total |= change.regions;
                }
                return Ok(total);
            }
            return Ok(regions::CUSTOMIZATION | extra);
        }
        Ok(regions::CUSTOMIZATION)
    }

    fn quick_menu_resize(
        &mut self,
        edge: ResizeEdge,
        phase: ContactPhase,
        position: [f32; 2],
        viewport: [f32; 2],
    ) -> GateResult<UiChange> {
        valid_viewport(viewport)?;
        if !position.into_iter().all(f32::is_finite) {
            return Err("Invalid resize position".into());
        }
        if phase == ContactPhase::Cancel {
            let regions = self.quick_menu_cancel_interaction();
            return Ok(self.changed(regions, false));
        }
        if phase == ContactPhase::Down {
            let Some(drawer) = self.state.customization.quick_menu.as_ref() else {
                return Ok(self.changed(0, false));
            };
            let Some(qm) = drawer.quick_menu.as_ref() else {
                return Ok(self.changed(0, false));
            };
            let Some(active) = drawer.columns.first().and_then(|c| c.first()).copied() else {
                return Ok(self.changed(0, false));
            };
            let menus = self.state.settings.effective_quick_menus();
            let Some(menu) = menus.iter().find(|m| m.id == qm.menu) else {
                return Ok(self.changed(0, false));
            };
            let Some(tab) = menu.tab_for_panel(active) else {
                return Ok(self.changed(0, false));
            };
            let Some(start) = self.quick_menu_current_bounds(viewport) else {
                return Ok(self.changed(0, false));
            };
            self.quick_menu.interaction = Some(QuickMenuInteraction::Resize {
                menu: menu.id,
                tab: tab.key(),
                edge,
                start,
                press: position,
                previous_top_left: self.quick_menu.top_left.or(qm.top_left),
                previous_size: tab.size,
                current: start,
            });
            self.state.customization.quick_menu_drag = None;
            return Ok(self.changed(regions::CUSTOMIZATION, false));
        }
        let Some(QuickMenuInteraction::Resize {
            menu: menu_id,
            tab,
            edge: active_edge,
            start,
            press,
            previous_top_left,
            previous_size,
            mut current,
        }) = self.quick_menu.interaction
        else {
            return Ok(self.changed(0, false));
        };
        if active_edge != edge {
            return Ok(self.changed(0, false));
        }
        let delta = [position[0] - press[0], position[1] - press[1]];
        let limits = self.quick_menu_available_bounds(viewport);
        let menus = self.state.settings.effective_quick_menus();
        if let Some(menu) = menus.iter().find(|m| m.id == menu_id) {
            let min_size = self.quick_menu_min_size(menu, tab.panel(), limits, None);
            if let Ok(mut next) = edge.resize_bounds(start, delta, min_size, limits) {
                if tab.panel().kind() == PanelKind::Tiles {
                    let reflow_min = self.quick_menu_min_size(menu, tab.panel(), limits, Some(next.width));
                    if let Ok(fitted) = edge.resize_bounds(start, delta, reflow_min, limits) {
                        next = fitted;
                    }
                    if next.height < reflow_min[1] {
                        next.height = reflow_min[1];
                        let max_y = (limits.y + limits.height - next.height).max(limits.y);
                        next.y = next.y.clamp(limits.y, max_y);
                    }
                }
                current = next;
            }
        }
        if phase == ContactPhase::Move {
            self.quick_menu.interaction = Some(QuickMenuInteraction::Resize {
                menu: menu_id,
                tab,
                edge,
                start,
                press,
                previous_top_left,
                previous_size,
                current,
            });
            if current == start {
                self.quick_menu_restore_resize(previous_top_left, previous_size);
            } else {
                self.quick_menu.top_left = Some([current.x, current.y]);
                self.interaction.facts.quick_menu = Some(current);
                if let Some(drawer) = self.state.customization.quick_menu.as_mut()
                    && let Some(qm) = drawer.quick_menu.as_mut()
                {
                    qm.top_left = Some([current.x, current.y]);
                    qm.tab_size = Some([current.width, current.height]);
                }
            }
            return Ok(self.changed(regions::CUSTOMIZATION | regions::LAYOUT, false));
        }
        self.quick_menu.interaction = None;
        if current == start {
            self.quick_menu_restore_resize(previous_top_left, previous_size);
            return Ok(self.changed(regions::CUSTOMIZATION | regions::LAYOUT, false));
        }
        let resizes_x = !matches!(edge, ResizeEdge::Top | ResizeEdge::Bottom);
        let resizes_y = !matches!(edge, ResizeEdge::Left | ResizeEdge::Right);
        let saved_w = if resizes_x {
            current.width
        } else {
            previous_size.map_or(current.width, |s| s[0])
        };
        let saved_h = if resizes_y {
            current.height
        } else {
            previous_size.map_or(current.height, |s| s[1])
        };
        self.quick_menu.top_left = Some([current.x, current.y]);
        self.interaction.facts.quick_menu = Some(current);
        let saved = self.quick_menu_action(QuickMenuAction::SetTabSize {
            menu: menu_id,
            tab,
            size: Some([saved_w, saved_h]),
        })?;
        Ok(self.changed(regions::CUSTOMIZATION | regions::LAYOUT, false).merged(saved))
    }

    fn quick_menu_drag_tab(
        &mut self,
        menu_id: u32,
        panel: Panel,
        phase: ContactPhase,
        position: [f32; 2],
        viewport: [f32; 2],
        clip: Option<Bounds>,
    ) -> GateResult<UiChange> {
        valid_viewport(viewport)?;
        if !position.into_iter().all(f32::is_finite) {
            return Err("Invalid drag position".into());
        }
        if phase == ContactPhase::Cancel {
            let regions = self.quick_menu_cancel_interaction();
            return Ok(self.changed(regions, false));
        }
        let moved = if phase == ContactPhase::Down {
            if self.open_quick_menu_id() != Some(menu_id) {
                return Ok(self.changed(0, false));
            }
            let menus = self.state.settings.effective_quick_menus();
            let Some(menu) = menus.iter().find(|m| m.id == menu_id) else {
                return Ok(self.changed(0, false));
            };
            let Some(source_index) = menu.tabs.iter().position(|t| t.panel() == panel) else {
                return Ok(self.changed(0, false));
            };
            let Some(menu_bounds) = self.quick_menu_current_bounds(viewport) else {
                return Ok(self.changed(0, false));
            };
            let resolved_tabs = self.quick_menu_tab_hits(menu);
            let strip_clip = clip.unwrap_or(Bounds {
                height: TAB_BAR_HEIGHT.min(menu_bounds.height),
                ..menu_bounds
            });
            let drag = crate::tab_drag::TabDrag::new(
                quick_menu_tab_group(menu.id),
                source_index,
                position,
                &resolved_tabs,
                strip_clip,
            );
            self.quick_menu.interaction = Some(QuickMenuInteraction::MenuTab {
                menu: menu_id,
                panel,
                press: position,
                moved: false,
                drag,
            });
            false
        } else {
            let Some(QuickMenuInteraction::MenuTab { menu: active_menu, panel: active_panel, press, moved, drag }) =
                self.quick_menu.interaction.clone()
            else {
                return Ok(self.changed(0, false));
            };
            if active_menu != menu_id || active_panel != panel {
                return Ok(self.changed(0, false));
            }
            let moved = moved || position != press;
            if phase == ContactPhase::Move {
                self.quick_menu.interaction = Some(QuickMenuInteraction::MenuTab {
                    menu: menu_id,
                    panel,
                    press,
                    moved,
                    drag,
                });
            }
            moved
        };
        let source = QuickMenuDropSource::MenuTab { menu: menu_id, panel };
        let outcome = self.step_quick_menu_drag(source, phase, position, viewport, moved, DropSurface::QuickMenu, |s| {
            s.quick_menu.interaction = None;
            Ok(())
        })?;
        if phase == ContactPhase::Up {
            self.quick_menu.interaction = None;
        }
        let committed = match outcome {
            QuickMenuDragOutcome::Dropped(regions) | QuickMenuDragOutcome::Outside(regions) => regions,
            QuickMenuDragOutcome::OverMenu => 0,
        };
        Ok(self.changed(regions::CUSTOMIZATION | committed, false))
    }

    fn quick_menu_drag_control(
        &mut self,
        control: ToolbarControl,
        phase: ContactPhase,
        position: [f32; 2],
        viewport: [f32; 2],
        drop_under: DropSurface,
    ) -> GateResult<UiChange> {
        valid_viewport(viewport)?;
        if !position.into_iter().all(f32::is_finite) {
            return Err("Invalid drag position".into());
        }
        if phase == ContactPhase::Cancel {
            let regions = self.quick_menu_cancel_interaction();
            return Ok(self.changed(regions, false));
        }
        let moved = if phase == ContactPhase::Down {
            if !self.quick_menu_is_open() {
                return Ok(self.changed(0, false));
            }
            self.quick_menu.interaction = Some(QuickMenuInteraction::ExternalControl {
                control,
                press: position,
                moved: false,
            });
            true
        } else {
            let Some(QuickMenuInteraction::ExternalControl { control: active_control, press, moved }) =
                self.quick_menu.interaction
            else {
                return Ok(self.changed(0, false));
            };
            if active_control != control {
                return Ok(self.changed(0, false));
            }
            let moved = moved || position != press;
            if phase == ContactPhase::Move {
                self.quick_menu.interaction = Some(QuickMenuInteraction::ExternalControl { control, press, moved });
            }
            moved
        };
        let source = QuickMenuDropSource::ExternalControl(control);
        let outcome = self.step_quick_menu_drag(source, phase, position, viewport, moved, drop_under, |s| {
            s.quick_menu.interaction = None;
            Ok(())
        })?;
        if phase == ContactPhase::Up {
            self.quick_menu.interaction = None;
        }
        let committed = match outcome {
            QuickMenuDragOutcome::Dropped(regions) | QuickMenuDragOutcome::Outside(regions) => regions,
            QuickMenuDragOutcome::OverMenu => 0,
        };
        Ok(self.changed(regions::CUSTOMIZATION | committed, false))
    }

    pub(super) fn quick_menu_is_open(&self) -> bool {
        self.state.customization.quick_menu.is_some()
    }

    pub(super) fn open_quick_menu_id(&self) -> Option<u32> {
        self.state.customization.quick_menu.as_ref()?.quick_menu.as_ref().map(|q| q.menu)
    }

    pub(super) fn close_quick_menu_internal(&mut self, save_tab: bool) -> Result<u32, String> {
        self.quick_menu.held_opener = None;
        self.quick_menu.interaction = None;
        self.quick_menu.pre_drag_tab = None;
        self.state.customization.quick_menu_drag = None;
        let Some(drawer) = self.state.customization.quick_menu.take() else {
            self.quick_menu.top_left = None;
            return Ok(0);
        };
        let mut regions = regions::CUSTOMIZATION | regions::LAYOUT;
        self.close_quick_menu_child_drawer(None);
        self.quick_menu.top_left = None;
        self.interaction.facts.quick_menu = None;
        self.interaction.facts.quick_menu_tabs.clear();
        if save_tab
            && let Some(qm) = drawer.quick_menu
            && let Some(&remembered) = self.quick_menu.last_tabs.get(&qm.menu)
            && self.state.settings.quick_menu_tabs.get(&qm.menu).copied() != Some(remembered)
            && self
                .state
                .settings
                .effective_quick_menus()
                .iter()
                .find(|m| m.id == qm.menu)
                .is_some_and(|m| m.tabs.iter().any(|t| t.key() == remembered))
        {
            self.state.settings.quick_menu_tabs.insert(qm.menu, remembered);
            self.request(HostRequestKind::SaveSettings {
                settings: Box::new(self.state.settings.clone()),
            })?;
            regions |= regions::HOST | regions::SETTINGS;
        }
        Ok(regions)
    }

    pub(super) fn close_quick_menu_for_canvas_input(&mut self) -> Result<UiChange, String> {
        let regions = self.close_quick_menu_internal(true)?;
        Ok(if regions != 0 { self.changed(regions, false) } else { UiChange::default() })
    }

    pub(super) fn end_held_tools_for_quick_menu(&mut self) -> Result<UiChange, String> {
        let mut change = UiChange::default();
        let had_straight_line = self
            .interaction
            .navigation
            .as_ref()
            .is_some_and(|(_, mode)| *mode == NavigationMode::StraightLine);
        let mut tokens = Vec::new();
        if let Some((token, _)) = self.interaction.navigation.take() {
            tokens.push(token);
        }
        self.interaction.navigation_tap = false;
        if self.interaction.pointer.is_some_and(|pointer| pointer.navigation.is_some()) {
            change = change.merged(self.cancel_navigation_contact()?);
        }
        tokens.extend(self.interaction.holds.drain(..).map(|(token, _)| token));
        tokens.extend(self.interaction.modifier_holds.drain(..).map(|(token, _)| token));
        let mut restores = Vec::new();
        for (token, restore) in self.interaction.momentary.drain(..) {
            tokens.push(token);
            restores.push(restore);
        }
        self.interaction.pen_picker_release = None;
        self.quick_menu.right_click = None;
        let primary = if self.state.platform.apple() { "meta" } else { "control" };
        for token in tokens {
            if token.starts_with("pen.button.") {
                self.suppress_input(&token);
                continue;
            }
            for part in token.split('+') {
                let key = if part == "primary" { primary } else { part };
                if !key.is_empty() && !self.interaction.suppressed.iter().any(|s| s == key) {
                    self.interaction.suppressed.push(key.to_owned());
                }
            }
            if !self.interaction.suppressed.iter().any(|s| s == &token) {
                self.interaction.suppressed.push(token);
            }
        }
        let held_picker =
            self.interaction.held_tool.take() == Some(UiAction::Invoke { command: CommandId::Eyedropper });
        let cancel_picker = held_picker
            || (self.eyedropper.picking.previous.is_some()
                && !self.eyedropper.editor
                && self.eyedropper.calibration.is_none());
        if cancel_picker && self.cancel_picker() {
            change = change.merged(self.changed(
                regions::BRUSH | regions::COMMANDS | regions::CUSTOMIZATION | regions::COLOR_PREVIEW,
                true,
            ));
        }
        if let Some(choice) = self.interaction.hold_base.take() {
            self.interaction.applying_hold = true;
            let restored = self.restore(crate::interaction::Restore::Tool(choice));
            self.interaction.applying_hold = false;
            change = change.merged(restored?);
        }
        for restore in restores {
            self.interaction.applying_hold = true;
            let restored = self.restore(restore);
            self.interaction.applying_hold = false;
            change = change.merged(restored?);
        }
        if had_straight_line {
            change = change.merged(self.changed(0, true));
        }
        Ok(change)
    }

    pub(super) fn open_quick_menu(
        &mut self,
        menu_id: u32,
        tab: Option<QuickMenuTabKey>,
        origin: Option<[f32; 2]>,
        opened_by_keyboard: bool,
    ) -> Result<UiChange, String> {
        let menus = self.state.settings.effective_quick_menus();
        let menu = menus.iter().find(|m| m.id == menu_id).ok_or("Unknown quick menu")?;
        let key = tab
            .filter(|k| menu.tabs.iter().any(|t| t.key() == *k))
            .unwrap_or_else(|| self.quick_menu_default_tab(menu));
        let active_tab = menu.tabs.iter().find(|t| t.key() == key).unwrap_or(&menu.tabs[0]);
        let origin = self.quick_menu_open_origin(origin);
        let drawer = ContentDrawer::for_quick_menu(
            menu,
            active_tab.panel(),
            origin,
            None,
            active_tab.size,
            opened_by_keyboard,
        );
        drop(menus);
        let mut change = self.end_held_tools_for_quick_menu()?;
        let mut regions = 0;
        if self.open_quick_menu_id().is_some() {
            regions |= self.close_quick_menu_internal(true)?;
        }
        self.quick_menu.held_opener = None;
        self.quick_menu.pre_drag_tab = None;
        self.quick_menu.top_left = None;
        self.quick_menu.interaction = None;
        self.state.customization.quick_menu_drag = None;
        self.interaction.facts.quick_menu = None;
        self.interaction.facts.quick_menu_tabs.clear();
        self.project_quick_menu_panels();
        self.state.customization.quick_menu = Some(drawer);
        regions |= regions::CUSTOMIZATION | regions::LAYOUT | self.invalidate_controls(control_offers::SurfaceMask::WORKSPACE_TILES);
        change = change.merged(self.changed(regions, false));
        Ok(change)
    }

    pub(super) fn trigger_quick_menu(
        &mut self,
        menu: u32,
        tab: Option<QuickMenuTabKey>,
        origin: Option<[f32; 2]>,
        opened_by_keyboard: bool,
    ) -> Result<UiChange, String> {
        if self.open_quick_menu_id() == Some(menu) {
            if let Some(requested) = tab {
                let valid = self
                    .state
                    .settings
                    .effective_quick_menus()
                    .iter()
                    .find(|m| m.id == menu)
                    .ok_or("Unknown quick menu")?
                    .tabs
                    .iter()
                    .any(|t| t.key() == requested);
                if valid && self.open_quick_menu_active_tab(menu) != Some(requested) {
                    let regions = self.quick_menu_switch_drawer_tab(menu, requested.panel(), None)?.1;
                    return Ok(self.changed(regions, false));
                }
            }
            let regions = self.close_quick_menu_internal(true)?;
            return Ok(self.changed(regions, false));
        }
        self.open_quick_menu(menu, tab, origin, opened_by_keyboard)
    }

    pub(super) fn trigger_quick_menu_opener(
        &mut self,
        menu: u32,
        origin: Option<[f32; 2]>,
        opened_by_keyboard: bool,
        opener: &QuickMenuOpener,
        held: HeldQuickMenuOpener,
    ) -> Result<UiChange, String> {
        let was_open = self.open_quick_menu_id() == Some(menu);
        let change = self.trigger_quick_menu(menu, None, origin, opened_by_keyboard)?;
        if !was_open
            && self.open_quick_menu_id() == Some(menu)
            && self.state.settings.quick_menu_opener_while_held(menu, opener, self.state.platform)
        {
            self.quick_menu.held_opener = Some((held, menu));
        }
        Ok(change)
    }

    pub(super) fn release_held_quick_menu(
        &mut self,
        matcher: impl FnOnce(&HeldQuickMenuOpener) -> bool,
    ) -> Result<u32, String> {
        let matches = self
            .quick_menu
            .held_opener
            .as_ref()
            .is_some_and(|(source, menu)| self.open_quick_menu_id() == Some(*menu) && matcher(source));
        if !matches {
            return Ok(0);
        }
        self.close_quick_menu_internal(true)
    }

    pub(super) fn sync_open_quick_menu(&mut self) -> u32 {
        self.project_quick_menu_panels();
        self.state.preferences.reconcile_quick_menu(&self.state.settings);
        let Some(open) = self.state.customization.quick_menu.as_ref() else {
            return 0;
        };
        let Some(qm) = open.quick_menu.clone() else {
            return 0;
        };
        let current_panel = open.columns.first().and_then(|c| c.first()).copied();
        let prev_tabs = open.tabs.as_ref().map(|t| t.panels.clone());
        let rebuilt = {
            let menus = self.state.settings.effective_quick_menus();
            menus.iter().find(|m| m.id == qm.menu).and_then(|menu| {
                let tab = current_panel.and_then(|p| menu.tab_for_panel(p)).or_else(|| {
                    let key = self.quick_menu_default_tab(menu);
                    menu.tabs.iter().find(|t| t.key() == key)
                })?;
                let next = ContentDrawer::for_quick_menu(
                    menu,
                    tab.panel(),
                    qm.origin,
                    self.quick_menu.top_left.or(qm.top_left),
                    tab.size,
                    qm.opened_by_keyboard,
                );
                Some((tab.panel(), next))
            })
        };
        let Some((tab_panel, next)) = rebuilt else {
            let _ = self.close_quick_menu_internal(false);
            return regions::CUSTOMIZATION | regions::LAYOUT;
        };
        let tabs_changed = prev_tabs.as_deref() != next.tabs.as_ref().map(|t| t.panels.as_slice());
        if current_panel != Some(tab_panel) || tabs_changed {
            self.interaction.facts.quick_menu = None;
            self.interaction.facts.quick_menu_tabs.clear();
        }
        self.state.customization.quick_menu = Some(next);
        self.close_quick_menu_child_drawer(Some(tab_panel));
        regions::CUSTOMIZATION | regions::LAYOUT | self.invalidate_controls(control_offers::SurfaceMask::WORKSPACE_TILES)
    }

    fn finish_quick_menu_mutation(
        &mut self,
        undo_notice: Option<(MessageId, String, QuickMenuUndo)>,
    ) -> Result<u32, String> {
        let regions = self.sync_open_quick_menu() | regions::SETTINGS | regions::HOST | regions::COMMANDS;
        if let Some((message, name, undo)) = undo_notice {
            self.notify_quick_menu_removed(message, name, undo);
        } else {
            self.retire_quick_menu_notice();
        }
        self.state.preferences.refresh_capture(&self.state.settings, self.state.platform, &self.state.localization);
        self.refresh_commands();
        self.refresh_shortcuts(true);
        self.request(HostRequestKind::SaveSettings {
            settings: Box::new(self.state.settings.clone()),
        })?;
        Ok(regions)
    }

    fn mutate_quick_menus(
        &mut self,
        edit: impl FnOnce(
            &mut Vec<QuickMenu>,
            &mut BTreeMap<u32, QuickMenuTabKey>,
            &Localizer,
        ) -> Result<Option<Option<(MessageId, String, QuickMenuUndo)>>, String>,
    ) -> Result<u32, String> {
        let l = self.state.localization.clone();
        let mut next_menus = self.state.settings.effective_quick_menus().into_owned();
        let mut next_tabs = self.state.settings.quick_menu_tabs.clone();
        let Some(undo_notice) = edit(&mut next_menus, &mut next_tabs, &l)? else {
            return Ok(0);
        };
        self.state.settings.quick_menus = Some(next_menus);
        self.state.settings.quick_menu_tabs = next_tabs;
        self.finish_quick_menu_mutation(undo_notice)
    }

    fn used_toolbar_ids(menus: &[QuickMenu]) -> HashSet<u32> {
        menus
            .iter()
            .flat_map(|m| &m.tabs)
            .filter_map(|t| match t.content {
                QuickMenuTabContent::Toolbar { id, .. } => Some(id),
                QuickMenuTabContent::Panel { .. } => None,
            })
            .collect()
    }

    fn deduplicate_toolbar_ids(menus: &[QuickMenu], tabs: &mut [QuickMenuTab]) -> Result<(), String> {
        let mut used = Self::used_toolbar_ids(menus);
        for tab in tabs {
            if let QuickMenuTabContent::Toolbar { id, .. } = &mut tab.content
                && !used.insert(*id)
            {
                let next_id = crate::alloc_quick_menu_id(&used, 1)?;
                used.insert(next_id);
                *id = next_id;
            }
        }
        Ok(())
    }

    pub(super) fn undo_quick_menu_removal(&mut self, undo: QuickMenuUndo) -> Result<UiChange, String> {
        let platform = self.state.platform;
        let l = self.state.localization.clone();
        let mut reopen = undo.reopen;
        let changed = match undo.item {
            QuickMenuUndoItem::Tile { menu, toolbar, index, tiles: restored } => {
                let mut menus = self.state.settings.effective_quick_menus().into_owned();
                if let Ok((_, tiles, _)) = Self::menu_toolbar_mut(&mut menus, menu, toolbar) {
                    let at = index.min(tiles.len());
                    for (offset, mut tile) in restored.into_iter().enumerate() {
                        if tiles.iter().any(|t| t.id == tile.id) {
                            tile.id = tiles.iter().map(|t| t.id).max().unwrap_or(0) + 1;
                        }
                        tiles.insert(at + offset, tile);
                    }
                    self.state.settings.quick_menus = Some(menus);
                    true
                } else {
                    reopen = None;
                    false
                }
            }
            QuickMenuUndoItem::Tab { menu, index, mut tab, was_saved_last } => {
                let mut menus = self.state.settings.effective_quick_menus().into_owned();
                let mut inserted = None;
                if let Some(target_pos) = menus.iter().position(|m| m.id == menu)
                    && menus[target_pos].tabs.len() < MAX_QUICK_MENU_TABS
                    && !menus[target_pos].tabs.iter().any(|t| matches!((&t.content, &tab.content), (QuickMenuTabContent::Panel { panel: a }, QuickMenuTabContent::Panel { panel: b }) if a == b))
                {
                    Self::deduplicate_toolbar_ids(&menus, std::slice::from_mut(&mut tab))?;
                    let key = tab.key();
                    let target = &mut menus[target_pos];
                    target.tabs.insert(index.min(target.tabs.len()), tab);
                    inserted = Some(key);
                }
                if let Some(key) = inserted {
                    self.state.settings.quick_menus = Some(menus);
                    if was_saved_last {
                        self.state.settings.quick_menu_tabs.entry(menu).or_insert(key);
                    }
                    if let Some((r_menu, r_key)) = &mut reopen && *r_menu == menu {
                        *r_key = key;
                    }
                    true
                } else {
                    reopen = None;
                    false
                }
            }
            QuickMenuUndoItem::Opener { menu, index, opener, while_held } => {
                if self.state.settings.opener_explicitly_claimed_by_other(menu, &opener, platform, &l) {
                    false
                } else {
                    let restored = self.state.settings.edit_quick_menu_openers(menu, platform, |list| {
                        if list.contains(&opener) {
                            return false;
                        }
                        list.insert(index.min(list.len()), opener.clone());
                        true
                    }).unwrap_or(false);
                    if restored && while_held {
                        let _ = self.state.settings.set_quick_menu_opener_while_held(menu, &opener, true, platform);
                    }
                    restored
                }
            }
            QuickMenuUndoItem::Menu { index, mut menu, saved_tab } => {
                let mut menus = self.state.settings.effective_quick_menus().into_owned();
                if menus.len() < MAX_QUICK_MENUS && !menus.iter().any(|m| m.id == menu.id) {
                    if let Some(openers) = &mut menu.openers {
                        openers.retain(|o| !self.state.settings.opener_explicitly_claimed_by_other(menu.id, o, platform, &l));
                    }
                    Self::deduplicate_toolbar_ids(&menus, &mut menu.tabs)?;
                    let id = menu.id;
                    let valid_saved = saved_tab.filter(|k| menu.tabs.iter().any(|t| t.key() == *k));
                    let first_key = menu.tabs[0].key();
                    menus.insert(index.min(menus.len()), menu);
                    self.state.settings.quick_menus = Some(menus);
                    if let Some(tab_key) = valid_saved {
                        self.state.settings.quick_menu_tabs.entry(id).or_insert(tab_key);
                    }
                    if let Some((r_menu, r_key)) = &mut reopen && *r_menu == id {
                        *r_key = valid_saved.unwrap_or(first_key);
                    }
                    true
                } else {
                    reopen = None;
                    false
                }
            }
            QuickMenuUndoItem::RestoreStarter { previous, saved_tab } => {
                let mut menus = self.state.settings.effective_quick_menus().into_owned();
                menus.retain(|m| m.id != STARTER_QUICK_MENU_ID);
                self.state.settings.quick_menu_tabs.remove(&STARTER_QUICK_MENU_ID);
                if let Some((index, mut old_menu)) = previous {
                    if let Some(openers) = &mut old_menu.openers {
                        openers.retain(|o| !self.state.settings.opener_explicitly_claimed_by_other(old_menu.id, o, platform, &l));
                    }
                    Self::deduplicate_toolbar_ids(&menus, &mut old_menu.tabs)?;
                    let valid_saved = saved_tab.filter(|k| old_menu.tabs.iter().any(|t| t.key() == *k));
                    menus.insert(index.min(menus.len()), old_menu);
                    if let Some(tab_key) = valid_saved {
                        self.state.settings.quick_menu_tabs.entry(STARTER_QUICK_MENU_ID).or_insert(tab_key);
                    }
                }
                self.state.settings.quick_menus = Some(menus);
                true
            }
        };
        if !changed {
            self.retire_quick_menu_notice();
            return Ok(self.changed(regions::HOST, false));
        }
        let regions = self.finish_quick_menu_mutation(None)?;
        let mut change = self.changed(regions, false);
        if let Some((menu_id, tab_key)) = reopen {
            self.quick_menu.last_tabs.insert(menu_id, tab_key);
            if self.open_quick_menu_id() != Some(menu_id) {
                change = change.merged(self.open_quick_menu(menu_id, Some(tab_key), None, false)?);
            } else {
                let synced = self.sync_open_quick_menu();
                change = change.merged(self.changed(synced, false));
            }
        }
        Ok(change)
    }

    fn build_new_tab(&self, new_tab: &QuickMenuNewTab, next_toolbar_id: u32) -> Result<QuickMenuTab, String> {
        match new_tab {
            QuickMenuNewTab::Panel { panel } => {
                if panel.kind() != PanelKind::Content {
                    return Err("Quick menu panel tab must be a built-in panel".into());
                }
                Ok(QuickMenuTab { content: QuickMenuTabContent::Panel { panel: *panel }, size: None })
            }
            QuickMenuNewTab::NewToolbar => Ok(QuickMenuTab {
                content: QuickMenuTabContent::Toolbar {
                    id: next_toolbar_id,
                    name: Default::default(),
                    icon: None,
                    tile_style: TileStyle::Medium,
                    tiles: Vec::new(),
                },
                size: None,
            }),
            QuickMenuNewTab::StarterToolbar => {
                let mut tab = starter_quick_menu().tabs.into_iter().next().unwrap();
                if let QuickMenuTabContent::Toolbar { id, .. } = &mut tab.content {
                    *id = next_toolbar_id;
                }
                Ok(tab)
            }
            QuickMenuNewTab::CopyToolbar { source } => {
                let config = self.state.workspace.layout.panel(*source)?;
                if source.kind() != PanelKind::Tiles {
                    return Err("Choose a toolbar".into());
                }
                let tile_style = if config.tile_style == TileStyle::Small { TileStyle::Medium } else { config.tile_style };
                let tiles = config
                    .tiles()
                    .iter()
                    .enumerate()
                    .map(|(i, tile)| ToolbarTile { id: i as u32 + 1, ..tile.clone() })
                    .collect();
                Ok(QuickMenuTab {
                    content: QuickMenuTabContent::Toolbar {
                        id: next_toolbar_id,
                        name: QuickMenuToolbarName::of_toolbar(config),
                        icon: None,
                        tile_style,
                        tiles,
                    },
                    size: None,
                })
            }
        }
    }

    fn menu_toolbar_mut(
        menus: &mut [QuickMenu],
        menu_id: u32,
        toolbar_id: u32,
    ) -> Result<MenuToolbarMut<'_>, String> {
        let menu = menus.iter_mut().find(|m| m.id == menu_id).ok_or("Unknown quick menu")?;
        let tab = menu
            .tabs
            .iter_mut()
            .find(|t| matches!(t.content, QuickMenuTabContent::Toolbar { id, .. } if id == toolbar_id))
            .ok_or("Unknown quick menu toolbar")?;
        let QuickMenuTabContent::Toolbar { tile_style, tiles, .. } = &mut tab.content else {
            unreachable!()
        };
        Ok((&mut tab.size, tiles, tile_style))
    }

    pub(super) fn quick_menu_action(&mut self, action: QuickMenuAction) -> GateResult<UiChange> {
        match action {
            QuickMenuAction::Toggle { menu, origin } => {
                Ok(self.trigger_quick_menu(menu, None, origin, false)?)
            }
            QuickMenuAction::Open { menu, tab, origin } => {
                if let Some(tab) = tab {
                    self.quick_menu.last_tabs.insert(menu, tab);
                }
                Ok(self.open_quick_menu(menu, tab, origin, false)?)
            }
            QuickMenuAction::Close => {
                let regions = self.close_quick_menu_internal(true)?;
                Ok(self.changed(regions, false))
            }
            QuickMenuAction::SelectTab { menu, panel, top_left } => {
                if self.open_quick_menu_id() != Some(menu) {
                    return Ok(self.changed(0, false));
                }
                let drag_active = self.quick_menu_drag_active();
                if drag_active
                    && self.quick_menu.pre_drag_tab.is_none()
                    && let Some(prev_key) = self.open_quick_menu_active_tab(menu)
                    && prev_key.panel() != panel
                {
                    self.quick_menu.pre_drag_tab = Some((menu, prev_key));
                }
                let (tab_key, regions) = self.quick_menu_switch_drawer_tab(menu, panel, top_left)?;
                if !drag_active {
                    self.quick_menu.last_tabs.insert(menu, tab_key);
                }
                Ok(self.changed(regions, false))
            }
            QuickMenuAction::AddTab { menu, tab } => {
                let (regions, target_key, already) = self.quick_menu_add_tab(menu, tab, None)?;
                if already && self.open_quick_menu_id() != Some(menu) {
                    self.quick_menu.last_tabs.insert(menu, target_key);
                }
                if self.state.settings_open && self.state.preferences.page == SettingsPage::QuickMenus {
                    self.state.preferences.close_quick_menu_picker();
                    if !already {
                        self.state.preferences.highlight_quick_menu(QuickMenuHighlightTarget::Tab(menu, target_key));
                    }
                }
                Ok(self.changed(regions | regions::CUSTOMIZATION | regions::SETTINGS, false))
            }
            QuickMenuAction::RemoveTab { menu, panel } => {
                let is_open = self.open_quick_menu_id() == Some(menu);
                let regions = self.mutate_quick_menus(|menus, tabs, l| {
                    let target = menus.iter_mut().find(|m| m.id == menu).ok_or("Unknown quick menu")?;
                    if target.tabs.len() <= 1 {
                        return Err("Quick menu requires at least one tab".into());
                    }
                    let index = target.tabs.iter().position(|t| t.panel() == panel).ok_or("Unknown quick menu tab")?;
                    let removed = target.tabs.remove(index);
                    let removed_key = removed.key();
                    let removed_name = removed.title(l);
                    let was_saved_last = tabs.get(&menu).copied() == Some(removed_key);
                    if was_saved_last {
                        tabs.remove(&menu);
                    }
                    let undo = QuickMenuUndo {
                        item: QuickMenuUndoItem::Tab { menu, index, tab: removed, was_saved_last },
                        reopen: is_open.then_some((menu, removed_key)),
                    };
                    Ok(Some(Some((MessageId::QUICK_MENU_REMOVED_TAB, removed_name, undo))))
                })?;
                Ok(self.changed(regions, false))
            }
            QuickMenuAction::CreateMenu { tab } => {
                let id = self.state.settings.next_quick_menu_id()?;
                let next_tb = self.state.settings.next_quick_menu_toolbar_id()?;
                let built = self.build_new_tab(&tab, next_tb)?;
                let regions = self.mutate_quick_menus(|menus, _, _| {
                    if menus.len() >= MAX_QUICK_MENUS {
                        return Err("Quick menu limit reached".into());
                    }
                    menus.push(QuickMenu { id, tabs: vec![built], openers: Some(Vec::new()), while_held: Vec::new() });
                    Ok(Some(None))
                })?;
                if self.state.settings_open && self.state.preferences.page == SettingsPage::QuickMenus {
                    self.state.preferences.open_quick_menu_editor(
                        id,
                        true,
                        &self.state.settings,
                        self.state.platform,
                        &self.state.localization,
                    );
                }
                Ok(self.changed(regions, false))
            }
            QuickMenuAction::DeleteMenu { menu } => {
                let is_open = self.open_quick_menu_id() == Some(menu);
                let active_tab = self
                    .state
                    .settings
                    .effective_quick_menus()
                    .iter()
                    .find(|m| m.id == menu)
                    .map(|m| self.quick_menu_default_tab(m));
                let regions = self.mutate_quick_menus(|menus, tabs, l| {
                    let Some(index) = menus.iter().position(|m| m.id == menu) else {
                        return Ok(None);
                    };
                    let removed = menus.remove(index);
                    let name = removed.first_tab_name(l);
                    let saved_tab = tabs.remove(&menu);
                    let reopen = is_open.then(|| (menu, active_tab.unwrap_or_else(|| removed.tabs[0].key())));
                    let undo = QuickMenuUndo {
                        item: QuickMenuUndoItem::Menu { index, menu: removed, saved_tab },
                        reopen,
                    };
                    Ok(Some(Some((MessageId::QUICK_MENU_REMOVED_MENU, name, undo))))
                })?;
                Ok(self.changed(regions, false))
            }
            QuickMenuAction::RestoreStarter => {
                if !self.state.settings.can_restore_starter(self.state.platform) {
                    return Ok(self.changed(0, false));
                }
                let mut starter = starter_quick_menu();
                let regions = self.mutate_quick_menus(|menus, tabs, _| {
                    let previous = menus
                        .iter()
                        .position(|m| m.id == STARTER_QUICK_MENU_ID)
                        .map(|index| (index, menus.remove(index)));
                    if previous.is_none() && menus.len() >= MAX_QUICK_MENUS {
                        return Err("Quick menu limit reached".into());
                    }
                    let saved_tab = tabs.remove(&STARTER_QUICK_MENU_ID);
                    Self::deduplicate_toolbar_ids(menus, &mut starter.tabs)?;
                    let at = previous.as_ref().map_or(0, |(index, _)| (*index).min(menus.len()));
                    menus.insert(at, starter);
                    let undo = QuickMenuUndo {
                        item: QuickMenuUndoItem::RestoreStarter { previous, saved_tab },
                        reopen: None,
                    };
                    Ok(Some(Some((MessageId::QUICK_MENU_RESTORED_STARTER, String::new(), undo))))
                })?;
                if self.state.settings_open && self.state.preferences.page == SettingsPage::QuickMenus {
                    self.state.preferences.highlight_quick_menu(QuickMenuHighlightTarget::Menu(STARTER_QUICK_MENU_ID));
                }
                Ok(self.changed(regions, false))
            }
            QuickMenuAction::AddOpener { menu, opener, replace } => {
                let platform = self.state.platform;
                let pencil = self.state.preferences.pencil_settings;
                let l = self.state.localization.clone();
                let changed = self.state.settings.add_quick_menu_opener(menu, opener, replace, platform, pencil, &l)?;
                let regions = if changed { self.finish_quick_menu_mutation(None)? } else { 0 };
                Ok(self.changed(regions, false))
            }
            QuickMenuAction::RemoveOpener { menu, opener } => {
                let platform = self.state.platform;
                let l = self.state.localization.clone();
                let while_held = self.state.settings.quick_menu_opener_while_held(menu, &opener, platform);
                let mut removed = None;
                let changed = self.state.settings.edit_quick_menu_openers(menu, platform, |list| {
                    let Some(index) = list.iter().position(|o| o == &opener) else {
                        return false;
                    };
                    removed = Some((index, list.remove(index)));
                    true
                })?;
                if !changed {
                    return Ok(self.changed(0, false));
                }
                let (index, removed_opener) = removed.unwrap();
                let label = removed_opener.localized_label(platform, &l);
                let undo = QuickMenuUndo {
                    item: QuickMenuUndoItem::Opener { menu, index, opener: removed_opener, while_held },
                    reopen: None,
                };
                let regions = self.finish_quick_menu_mutation(Some((MessageId::QUICK_MENU_REMOVED_OPENER, label, undo)))?;
                Ok(self.changed(regions, false))
            }
            QuickMenuAction::ReorderTabs { menu, order } => {
                let regions = self.mutate_quick_menus(|menus, _, _| {
                    let target = menus.iter_mut().find(|m| m.id == menu).ok_or("Unknown quick menu")?;
                    let mut ordered = Vec::with_capacity(order.len());
                    for key in &order {
                        if target.tabs.iter().any(|t| t.key() == *key) && !ordered.contains(key) {
                            ordered.push(*key);
                        }
                    }
                    let mut leading = Vec::new();
                    let mut trailing: std::collections::HashMap<QuickMenuTabKey, Vec<QuickMenuTab>> = std::collections::HashMap::new();
                    let mut anchor = None;
                    for tab in &target.tabs {
                        let key = tab.key();
                        if ordered.contains(&key) {
                            anchor = Some(key);
                        } else if let Some(prev) = anchor {
                            trailing.entry(prev).or_default().push(tab.clone());
                        } else {
                            leading.push(tab.clone());
                        }
                    }
                    let mut reordered = leading;
                    for key in ordered {
                        if let Some(tab) = target.tabs.iter().find(|t| t.key() == key) {
                            reordered.push(tab.clone());
                        }
                        if let Some(rest) = trailing.remove(&key) {
                            reordered.extend(rest);
                        }
                    }
                    if reordered == target.tabs {
                        return Ok(None);
                    }
                    target.tabs = reordered;
                    Ok(Some(None))
                })?;
                Ok(self.changed(regions | regions::SETTINGS, false))
            }
            QuickMenuAction::SetTabSize { menu, tab, size } => {
                let clean = clean_quick_menu_tab_size(size);
                let regions = self.mutate_quick_menus(|menus, _, _| {
                    let target = menus.iter_mut().find(|m| m.id == menu).ok_or("Unknown quick menu")?;
                    let found = target.tabs.iter_mut().find(|t| t.key() == tab).ok_or("Unknown quick menu tab")?;
                    if found.size == clean {
                        return Ok(None);
                    }
                    found.size = clean;
                    Ok(Some(None))
                })?;
                Ok(self.changed(regions, false))
            }
            QuickMenuAction::SetToolbarStyle { menu, toolbar, style } => {
                let regions = self.mutate_quick_menus(|menus, _, _| {
                    let (tab_size, _, current_style) = Self::menu_toolbar_mut(menus, menu, toolbar)?;
                    if *current_style == style {
                        return Ok(None);
                    }
                    *current_style = style;
                    *tab_size = None;
                    Ok(Some(None))
                })?;
                Ok(self.changed(regions, false))
            }
            QuickMenuAction::RemoveTile { menu, toolbar, tile } => {
                let is_open = self.open_quick_menu_id() == Some(menu);
                let regions = self.mutate_quick_menus(|menus, _, l| {
                    let (_, tiles, _) = Self::menu_toolbar_mut(menus, menu, toolbar)?;
                    let index = tiles.iter().position(|t| t.id == tile).ok_or("The tool no longer exists")?;
                    let removed = tiles[index].clone();
                    let next_after = tiles.get(index + 1).cloned();
                    let mut next_id = 1;
                    crate::layout::splice_toolbar(tiles, &mut next_id, crate::layout::ToolbarSplice::Remove(tile), true, None)?;
                    let name = tool_choice_localized(removed.control, l).label;
                    let mut restored = vec![removed];
                    if let Some(div) = next_after.filter(|d| d.control == ToolbarControl::Divider && !tiles.iter().any(|t| t.id == d.id)) {
                        restored.push(div);
                    }
                    let undo = QuickMenuUndo {
                        item: QuickMenuUndoItem::Tile { menu, toolbar, index, tiles: restored },
                        reopen: is_open.then_some((menu, QuickMenuTabKey::Toolbar { id: toolbar })),
                    };
                    Ok(Some(Some((MessageId::QUICK_MENU_REMOVED_TILE, name, undo))))
                })?;
                Ok(self.changed(regions, false))
            }
            QuickMenuAction::MoveTile { menu, toolbar, tile, before } => {
                let regions = self.mutate_quick_menus(|menus, _, _| {
                    let (_, tiles, _) = Self::menu_toolbar_mut(menus, menu, toolbar)?;
                    let from = tiles.iter().position(|t| t.id == tile).ok_or("The tool no longer exists")?;
                    if before == Some(tile) {
                        return Ok(None);
                    }
                    let target = match before {
                        Some(id) => tiles.iter().position(|t| t.id == id).unwrap_or(tiles.len()),
                        None => tiles.len(),
                    };
                    let to = if target > from { target - 1 } else { target };
                    if to == from {
                        return Ok(None);
                    }
                    let item = tiles.remove(from);
                    let place_before = before.filter(|id| tiles.iter().any(|t| t.id == *id));
                    let mut next_id = 1;
                    crate::layout::splice_toolbar(tiles, &mut next_id, crate::layout::ToolbarSplice::Place(place_before, item), true, None)?;
                    Ok(Some(None))
                })?;
                Ok(self.changed(regions, false))
            }
            QuickMenuAction::InsertControl { menu, toolbar, before, control } => {
                control.validate_admission().map_err(crate::WorkspaceValidationError::diagnostic)?;
                let regions = self.mutate_quick_menus(|menus, _, _| {
                    let (_, tiles, _) = Self::menu_toolbar_mut(menus, menu, toolbar)?;
                    let mut next_id = tiles.iter().map(|t| t.id).max().unwrap_or(0) + 1;
                    let insert_before = before.filter(|id| tiles.iter().any(|t| t.id == *id));
                    crate::layout::splice_toolbar(
                        tiles,
                        &mut next_id,
                        crate::layout::ToolbarSplice::Insert(insert_before, std::slice::from_ref(&control)),
                        true,
                        None,
                    )?;
                    Ok(Some(None))
                })?;
                Ok(self.changed(regions, false))
            }
            QuickMenuAction::OpenSettings { menu } => {
                let closed = self.close_quick_menu_internal(true)?;
                let opened = self.dispatch(UiAction::OpenSettings { page: SettingsPage::QuickMenus })?;
                if self.state.settings.effective_quick_menus().iter().any(|m| m.id == menu) {
                    self.state.preferences.open_quick_menu_editor(
                        menu,
                        false,
                        &self.state.settings,
                        self.state.platform,
                        &self.state.localization,
                    );
                }
                Ok(self.changed(closed | regions::SETTINGS, false).merged(opened))
            }
            QuickMenuAction::EditTools { menu, tab } => {
                if !self.quick_menu_drawing_open() {
                    return Err("Open a drawing to edit tools".into());
                }
                let closed = self.dispatch(UiAction::CloseSettings)?;
                self.quick_menu.last_tabs.insert(menu, tab);
                let opened = self.open_quick_menu(menu, Some(tab), None, false)?;
                Ok(closed.merged(opened))
            }
            QuickMenuAction::Resize { edge, phase, position, viewport } => {
                self.quick_menu_resize(edge, phase, position, viewport)
            }
            QuickMenuAction::DragTab { menu, panel, phase, position, viewport, clip } => {
                self.quick_menu_drag_tab(menu, panel, phase, position, viewport, clip)
            }
            QuickMenuAction::DragControl { control, phase, position, viewport, drop_under } => {
                self.quick_menu_drag_control(control, phase, position, viewport, drop_under)
            }
        }
    }

    pub(super) fn confirm_quick_menu_tool_picker(&mut self) -> Option<Result<UiChange, String>> {
        let picker = self.state.customization.picker.as_ref()?;
        let ToolDestination::Insert { panel: Panel::QuickMenuToolbar(toolbar_id), before } = picker.destination else {
            return None;
        };
        let selected = picker.selected.clone();
        if selected.is_empty() {
            let l = self.state.localization.clone();
            if let Some(p) = self.state.customization.picker.as_mut() {
                p.error = Some(CustomizationError::message(
                    MessageId::WORKSPACE_REFUSAL_CUSTOMIZATION_SELECT_AT_LEAST_ONE_TOOL,
                    &l,
                ));
            }
            return Some(Ok(self.changed(regions::CUSTOMIZATION, false)));
        }
        let menu_id = self
            .state
            .settings
            .effective_quick_menus()
            .iter()
            .find(|m| m.tab_for_panel(Panel::QuickMenuToolbar(toolbar_id)).is_some())
            .map(|m| m.id);
        let Some(menu_id) = menu_id else {
            self.state.customization.picker = None;
            return Some(Err("Unknown quick menu toolbar".into()));
        };
        for control in &selected {
            if let Err(err) = control.validate_admission() {
                return Some(Err(err.diagnostic()));
            }
        }
        let regions = match self.mutate_quick_menus(|menus, _, _| {
            let (_, tiles, _) = Self::menu_toolbar_mut(menus, menu_id, toolbar_id)?;
            let mut next_id = tiles.iter().map(|t| t.id).max().unwrap_or(0) + 1;
            let insert_before = before.filter(|id| tiles.iter().any(|t| t.id == *id));
            crate::layout::splice_toolbar(
                tiles,
                &mut next_id,
                crate::layout::ToolbarSplice::Insert(insert_before, &selected),
                true,
                None,
            )?;
            Ok(Some(None))
        }) {
            Ok(r) => r,
            Err(e) => return Some(Err(e)),
        };
        self.state.customization.picker = None;
        Some(Ok(self.changed(regions | regions::CUSTOMIZATION, false)))
    }

    pub(super) fn quick_menu_cancel_right_click(&mut self) {
        self.quick_menu.right_click = None;
    }

    pub(super) fn quick_menu_update_tap_midpoint(&mut self) {
        let contacts = self.live_touch_contacts();
        if contacts.is_empty() {
            self.quick_menu.tap_count = 0;
            return;
        }
        if contacts.len() >= self.quick_menu.tap_count {
            let scale = self.quick_menu_scale();
            let n = contacts.len() as f32;
            let (sx, sy) = contacts
                .iter()
                .fold((0.0_f32, 0.0_f32), |(ax, ay), (_, p)| (ax + p[0] / scale, ay + p[1] / scale));
            self.quick_menu.tap_midpoint = Some([sx / n, sy / n]);
            self.quick_menu.tap_count = contacts.len();
        }
    }
}
