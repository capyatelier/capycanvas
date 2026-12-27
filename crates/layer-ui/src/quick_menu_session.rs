use super::*;
use crate::customization::{CustomizationError, ToolDestination};
use std::collections::{BTreeMap, HashSet};

type MenuToolbarMut<'a> = (&'a mut Option<[f32; 2]>, &'a mut Vec<ToolbarTile>, &'a mut TileStyle, &'a mut String);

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

    pub fn set_quick_menu_canvas_pointer(&mut self, position: Option<[f32; 2]>) {
        self.quick_menu.last_pointer = position.filter(|p| p.iter().all(|v| v.is_finite()));
    }

    pub(super) fn quick_menu_clear_pointer(&mut self) {
        self.quick_menu.last_pointer = None;
    }

    fn quick_menu_open_origin(&self, origin: Option<[f32; 2]>) -> [f32; 2] {
        if let Some(pos) = origin.filter(|p| p.iter().all(|v| v.is_finite())) {
            return pos;
        }
        if let Some(pos) = self.quick_menu.last_pointer {
            return pos;
        }
        let free = self.state.workspace.layout.free_area(self.quick_menu_viewport());
        [free.x + free.width * 0.5, free.y + free.height * 0.5]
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
        if self
            .state
            .customization
            .drawer
            .as_ref()
            .and_then(|d| d.anchor.tile())
            .is_some_and(|a| matches!(a.panel, Panel::QuickMenuToolbar(_)) && Some(a.panel) != keep_panel)
        {
            self.state.customization.drawer = None;
        }
    }

    fn quick_menu_estimated_bounds(&self, drawer: &ContentDrawer) -> Option<Bounds> {
        let viewport = self.quick_menu_viewport();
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

    fn quick_menu_add_tab(
        &mut self,
        menu_id: u32,
        tab: QuickMenuNewTab,
        index: Option<usize>,
    ) -> GateResult<(u32, QuickMenuTabKey, bool)> {
        let next_tb = self.state.settings.next_quick_menu_toolbar_id(&self.state.localization)?;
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

    pub(super) fn quick_menu_is_open(&self) -> bool {
        self.state.customization.quick_menu.is_some()
    }

    pub(super) fn open_quick_menu_id(&self) -> Option<u32> {
        self.state.customization.quick_menu.as_ref()?.quick_menu.as_ref().map(|q| q.menu)
    }

    pub(super) fn close_quick_menu_internal(&mut self, save_tab: bool) -> Result<u32, String> {
        let Some(drawer) = self.state.customization.quick_menu.take() else {
            self.quick_menu.hold = None;
            self.quick_menu.top_left = None;
            return Ok(0);
        };
        let mut regions = regions::CUSTOMIZATION | regions::LAYOUT;
        self.close_quick_menu_child_drawer(None);
        self.quick_menu.hold = None;
        self.quick_menu.top_left = None;
        if save_tab
            && let Some(qm) = drawer.quick_menu
            && let Some(active_panel) = drawer.columns.first().and_then(|c| c.first()).copied()
            && let Some(menu) = self
                .state
                .settings
                .effective_quick_menus(&self.state.localization)
                .iter()
                .find(|m| m.id == qm.menu)
            && let Some(tab) = menu.tab_for_panel(active_panel)
        {
            let key = tab.key();
            self.quick_menu.last_tabs.insert(qm.menu, key);
            if self.state.settings.quick_menu_tabs.get(&qm.menu).copied() != Some(key) {
                self.state.settings.quick_menu_tabs.insert(qm.menu, key);
                self.request(HostRequestKind::SaveSettings {
                    settings: Box::new(self.state.settings.clone()),
                })?;
                regions |= regions::HOST | regions::SETTINGS;
            }
        }
        Ok(regions)
    }

    pub(super) fn open_quick_menu(
        &mut self,
        menu_id: u32,
        tab: Option<QuickMenuTabKey>,
        origin: Option<[f32; 2]>,
        opened_by_keyboard: bool,
    ) -> Result<u32, String> {
        let mut regions = 0;
        if self.open_quick_menu_id().is_some() {
            regions |= self.close_quick_menu_internal(true)?;
        }
        let menus = self.state.settings.effective_quick_menus(&self.state.localization);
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
        let active_key = active_tab.key();
        let id = menu.id;
        drop(menus);
        self.quick_menu.last_tabs.insert(id, active_key);
        self.quick_menu.top_left = None;
        self.project_quick_menu_panels();
        self.state.customization.quick_menu = Some(drawer);
        regions |= regions::CUSTOMIZATION | regions::LAYOUT | self.invalidate_controls(control_offers::SurfaceMask::WORKSPACE_TILES);
        Ok(regions)
    }

    pub(super) fn sync_open_quick_menu(&mut self) -> u32 {
        self.project_quick_menu_panels();
        let Some(open) = self.state.customization.quick_menu.as_ref() else {
            return 0;
        };
        let Some(qm) = open.quick_menu.clone() else {
            return 0;
        };
        let current_panel = open.columns.first().and_then(|c| c.first()).copied();
        let rebuilt = {
            let menus = self.state.settings.effective_quick_menus(&self.state.localization);
            menus.iter().find(|m| m.id == qm.menu).and_then(|menu| {
                let tab = current_panel.and_then(|p| menu.tab_for_panel(p)).or_else(|| menu.tabs.first())?;
                let next = ContentDrawer::for_quick_menu(
                    menu,
                    tab.panel(),
                    qm.origin,
                    self.quick_menu.top_left.or(qm.top_left),
                    tab.size,
                    qm.opened_by_keyboard,
                );
                Some((menu.id, tab.key(), tab.panel(), next))
            })
        };
        let Some((menu_id, tab_key, tab_panel, next)) = rebuilt else {
            let _ = self.close_quick_menu_internal(false);
            return regions::CUSTOMIZATION | regions::LAYOUT;
        };
        self.quick_menu.last_tabs.insert(menu_id, tab_key);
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
            self.quick_menu.next_undo_id = self.quick_menu.next_undo_id.wrapping_add(1).max(1);
            let undo_id = self.quick_menu.next_undo_id;
            self.quick_menu.undo = Some((undo_id, undo));
            self.notify_quick_menu_removed(message, name, undo_id);
        } else {
            self.quick_menu.undo = None;
            self.retire_quick_menu_notice();
        }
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
        let mut next_menus = self.state.settings.effective_quick_menus(&l).into_owned();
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

    pub(super) fn undo_quick_menu_removal(&mut self, undo_id: u64) -> Result<UiChange, String> {
        let Some((id, undo)) = self.quick_menu.undo.take() else {
            return Ok(self.changed(0, false));
        };
        if id != undo_id {
            self.quick_menu.undo = Some((id, undo));
            return Ok(self.changed(0, false));
        }
        let platform = self.state.platform;
        let l = self.state.localization.clone();
        let mut reopen = undo.reopen;
        let changed = match undo.item {
            QuickMenuUndoItem::Tile { menu, toolbar, index, tiles: restored } => {
                let mut menus = self.state.settings.effective_quick_menus(&l).into_owned();
                if let Ok((_, tiles, _, _)) = Self::menu_toolbar_mut(&mut menus, menu, toolbar) {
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
                let mut menus = self.state.settings.effective_quick_menus(&l).into_owned();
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
            QuickMenuUndoItem::Opener { menu, index, opener } => {
                if self.state.settings.opener_claimed_by_other(menu, &opener, platform, &l) {
                    false
                } else {
                    self.state.settings.edit_quick_menu_openers(menu, platform, &l, |list| {
                        if list.contains(&opener) {
                            return false;
                        }
                        list.insert(index.min(list.len()), opener);
                        true
                    }).unwrap_or(false)
                }
            }
            QuickMenuUndoItem::Menu { index, mut menu, saved_tab } => {
                let mut menus = self.state.settings.effective_quick_menus(&l).into_owned();
                if menus.len() < MAX_QUICK_MENUS && !menus.iter().any(|m| m.id == menu.id) {
                    if let Some(openers) = &mut menu.openers {
                        openers.retain(|o| !self.state.settings.opener_claimed_by_other(menu.id, o, platform, &l));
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
        };
        if !changed {
            self.retire_quick_menu_notice();
            return Ok(self.changed(regions::HOST, false));
        }
        let mut regions = self.finish_quick_menu_mutation(None)?;
        if let Some((menu_id, tab_key)) = reopen {
            if self.open_quick_menu_id() != Some(menu_id) {
                regions |= self.open_quick_menu(menu_id, Some(tab_key), None, false)?;
            } else {
                self.quick_menu.last_tabs.insert(menu_id, tab_key);
                regions |= self.sync_open_quick_menu();
            }
        }
        Ok(self.changed(regions, false))
    }

    fn build_new_tab(&self, new_tab: &QuickMenuNewTab, next_toolbar_id: u32) -> Result<QuickMenuTab, String> {
        let l = &self.state.localization;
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
                    name: l.text(MessageId::QUICK_MENU_NEW_TOOLBAR).to_string(),
                    icon: None,
                    tile_style: TileStyle::Medium,
                    tiles: Vec::new(),
                },
                size: None,
            }),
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
                        name: config.title_localized(l),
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
        let QuickMenuTabContent::Toolbar { name, tile_style, tiles, .. } = &mut tab.content else {
            unreachable!()
        };
        Ok((&mut tab.size, tiles, tile_style, name))
    }

    pub(super) fn quick_menu_action(&mut self, action: QuickMenuAction) -> GateResult<UiChange> {
        match action {
            QuickMenuAction::Toggle { menu, origin } => {
                let regions = if self.open_quick_menu_id() == Some(menu) {
                    self.close_quick_menu_internal(true)?
                } else {
                    self.open_quick_menu(menu, None, origin, false)?
                };
                Ok(self.changed(regions, false))
            }
            QuickMenuAction::Open { menu, tab, origin } => {
                let regions = self.open_quick_menu(menu, tab, origin, false)?;
                Ok(self.changed(regions, false))
            }
            QuickMenuAction::Close => {
                let regions = self.close_quick_menu_internal(true)?;
                Ok(self.changed(regions, false))
            }
            QuickMenuAction::SelectTab { menu, panel, top_left } => {
                let Some(open) = self.state.customization.quick_menu.as_ref() else {
                    return Ok(self.changed(0, false));
                };
                let Some(qm) = open.quick_menu.as_ref().filter(|q| q.menu == menu) else {
                    return Ok(self.changed(0, false));
                };
                let origin = qm.origin;
                let opened_by_keyboard = qm.opened_by_keyboard;
                let locked = top_left
                    .filter(|p| p.iter().all(|v| v.is_finite()))
                    .or(self.quick_menu.top_left)
                    .or(qm.top_left)
                    .or_else(|| self.quick_menu_estimated_bounds(open).map(|b| [b.x, b.y]));
                let (tab_key, next_drawer) = {
                    let menus = self.state.settings.effective_quick_menus(&self.state.localization);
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
                self.quick_menu.last_tabs.insert(menu, tab_key);
                self.close_quick_menu_child_drawer(None);
                self.state.customization.quick_menu = Some(next_drawer);
                let extra = self.invalidate_controls(control_offers::SurfaceMask::WORKSPACE_TILES);
                Ok(self.changed(regions::CUSTOMIZATION | regions::LAYOUT | extra, false))
            }
            QuickMenuAction::AddTab { menu, tab } => {
                let (regions, target_key, already) = self.quick_menu_add_tab(menu, tab, None)?;
                if already && self.open_quick_menu_id() != Some(menu) {
                    self.quick_menu.last_tabs.insert(menu, target_key);
                }
                Ok(self.changed(regions | regions::CUSTOMIZATION, false))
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
                let id = self.state.settings.next_quick_menu_id(&self.state.localization)?;
                let next_tb = self.state.settings.next_quick_menu_toolbar_id(&self.state.localization)?;
                let built = self.build_new_tab(&tab, next_tb)?;
                let regions = self.mutate_quick_menus(|menus, _, _| {
                    if menus.len() >= MAX_QUICK_MENUS {
                        return Err("Quick menu limit reached".into());
                    }
                    menus.push(QuickMenu { id, tabs: vec![built], openers: Some(Vec::new()) });
                    Ok(Some(None))
                })?;
                Ok(self.changed(regions, false))
            }
            QuickMenuAction::DeleteMenu { menu } => {
                let is_open = self.open_quick_menu_id() == Some(menu);
                let active_tab = self
                    .state
                    .settings
                    .effective_quick_menus(&self.state.localization)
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
                if self.state.settings.has_starter_quick_menu() {
                    return Ok(self.changed(0, false));
                }
                let mut starter = starter_quick_menu(&self.state.localization);
                let regions = self.mutate_quick_menus(|menus, _, _| {
                    if menus.len() >= MAX_QUICK_MENUS {
                        return Err("Quick menu limit reached".into());
                    }
                    Self::deduplicate_toolbar_ids(menus, &mut starter.tabs)?;
                    menus.insert(0, starter);
                    Ok(Some(None))
                })?;
                Ok(self.changed(regions, false))
            }
            QuickMenuAction::AddOpener { menu, opener, replace } => {
                let platform = self.state.platform;
                let l = self.state.localization.clone();
                match &opener {
                    QuickMenuOpener::Key { chord } => {
                        chord.validate_for_localized(false, &l)?;
                        if !chord.available(platform) {
                            return Err(l.text(MessageId::SETTINGS_THIS_SHORTCUT_IS_RESERVED_BY_THE_BROWSER).to_string().into());
                        }
                    }
                    _ if !opener.is_valid() => return Err("Unknown gesture or pen button".into()),
                    _ => {}
                }
                if self.state.settings.opener_claimed_by_other(menu, &opener, platform, &l) {
                    if !replace {
                        return Err("Opener is already assigned".into());
                    }
                    match &opener {
                        QuickMenuOpener::Key { chord } => {
                            let conflicts = self.state.settings.conflicts_localized(&quick_menu_action_id(menu), chord, platform, &l);
                            for conflict in conflicts {
                                if conflict.id.starts_with(crate::shortcuts::MODIFIER_PREFIX) {
                                    let mut table = self.state.settings.hold_keys(platform);
                                    table.retain(|h| h.key != *chord);
                                    crate::shortcut_page::store_modifiers(&mut self.state.settings, platform, table);
                                } else if parse_quick_menu_action_id(&conflict.id).is_some() {
                                    self.state.settings.steal_quick_menu_opener(&opener, platform, &l);
                                } else {
                                    let keys = self.state.settings.keys(&conflict.id).into_iter().filter(|c| c != chord).collect();
                                    self.state.settings.shortcuts.insert(conflict.id, keys);
                                }
                            }
                        }
                        QuickMenuOpener::RightClick => {
                            self.state.settings.steal_quick_menu_opener(&opener, platform, &l);
                        }
                        QuickMenuOpener::Gesture { trigger } => {
                            self.state.settings.steal_quick_menu_opener(&opener, platform, &l);
                            if !self.state.settings.gesture_binding(trigger).is_empty() {
                                self.state.settings.gestures.insert(trigger.clone(), String::new());
                            }
                            if !self.state.settings.pen_actions(trigger).is_empty() {
                                self.state.settings.pen_buttons.insert(trigger.clone(), Default::default());
                            }
                        }
                    }
                }
                let changed = self.state.settings.edit_quick_menu_openers(menu, platform, &l, |list| {
                    if list.contains(&opener) {
                        return false;
                    }
                    list.push(opener);
                    true
                })?;
                let regions = if changed { self.finish_quick_menu_mutation(None)? } else { 0 };
                Ok(self.changed(regions, false))
            }
            QuickMenuAction::RemoveOpener { menu, opener } => {
                let platform = self.state.platform;
                let l = self.state.localization.clone();
                let mut removed = None;
                let changed = self.state.settings.edit_quick_menu_openers(menu, platform, &l, |list| {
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
                    item: QuickMenuUndoItem::Opener { menu, index, opener: removed_opener },
                    reopen: None,
                };
                let regions = self.finish_quick_menu_mutation(Some((MessageId::QUICK_MENU_REMOVED_OPENER, label, undo)))?;
                Ok(self.changed(regions, false))
            }
            QuickMenuAction::ReorderTabs { menu, order } => {
                let regions = self.mutate_quick_menus(|menus, _, _| {
                    let target = menus.iter_mut().find(|m| m.id == menu).ok_or("Unknown quick menu")?;
                    if order.len() != target.tabs.len() {
                        return Err("Invalid tab order".into());
                    }
                    let mut reordered = Vec::with_capacity(order.len());
                    for key in &order {
                        let tab = target.tabs.iter().find(|t| t.key() == *key).cloned().ok_or("Invalid tab order")?;
                        if reordered.iter().any(|t: &QuickMenuTab| t.key() == *key) {
                            return Err("Invalid tab order".into());
                        }
                        reordered.push(tab);
                    }
                    if reordered == target.tabs {
                        return Ok(None);
                    }
                    target.tabs = reordered;
                    Ok(Some(None))
                })?;
                Ok(self.changed(regions, false))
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
                    let (tab_size, _, current_style, _) = Self::menu_toolbar_mut(menus, menu, toolbar)?;
                    if *current_style == style {
                        return Ok(None);
                    }
                    *current_style = style;
                    *tab_size = None;
                    Ok(Some(None))
                })?;
                Ok(self.changed(regions, false))
            }
            QuickMenuAction::RenameToolbar { menu, toolbar, name } => {
                let clean = clean_quick_menu_toolbar_name(&name).ok_or("Invalid quick menu toolbar name")?;
                let regions = self.mutate_quick_menus(|menus, _, _| {
                    let (_, _, _, current) = Self::menu_toolbar_mut(menus, menu, toolbar)?;
                    if *current == clean {
                        return Ok(None);
                    }
                    *current = clean;
                    Ok(Some(None))
                })?;
                Ok(self.changed(regions, false))
            }
            QuickMenuAction::RemoveTile { menu, toolbar, tile } => {
                let is_open = self.open_quick_menu_id() == Some(menu);
                let regions = self.mutate_quick_menus(|menus, _, l| {
                    let (_, tiles, _, _) = Self::menu_toolbar_mut(menus, menu, toolbar)?;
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
                    let (_, tiles, _, _) = Self::menu_toolbar_mut(menus, menu, toolbar)?;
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
                    let (_, tiles, _, _) = Self::menu_toolbar_mut(menus, menu, toolbar)?;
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
            QuickMenuAction::OpenSettings { .. } => {
                let closed = self.close_quick_menu_internal(true)?;
                let opened = self.dispatch(UiAction::OpenSettings { page: SettingsPage::Shortcuts })?;
                Ok(self.changed(closed, false).merged(opened))
            }
            QuickMenuAction::ReleaseHold { source, pick, moved, held_long } => {
                let Some((_, menu)) = self.quick_menu.hold.take_if(|(held, _)| *held == source) else {
                    return Ok(self.changed(0, false));
                };
                if self.open_quick_menu_id() != Some(menu) || (!held_long && !moved) {
                    return Ok(self.changed(0, false));
                }
                let mut change = UiChange::default();
                if moved && let Some(action) = pick && let Ok(picked) = self.dispatch(*action) {
                    change = change.merged(picked);
                }
                let closed = self.close_quick_menu_internal(true)?;
                Ok(change.merged(self.changed(closed, false)))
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
        let l = self.state.localization.clone();
        let menu_id = self
            .state
            .settings
            .effective_quick_menus(&l)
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
            let (_, tiles, _, _) = Self::menu_toolbar_mut(menus, menu_id, toolbar_id)?;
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

    fn quick_menu_press_hold(&mut self, source: QuickMenuHoldSource, menu: u32, origin: Option<[f32; 2]>) -> Result<UiChange, String> {
        if self.open_quick_menu_id() == Some(menu) {
            let regions = self.close_quick_menu_internal(true)?;
            return Ok(self.changed(regions, false));
        }
        let opened_by_keyboard = matches!(source, QuickMenuHoldSource::Key { .. });
        let regions = self.open_quick_menu(menu, None, origin, opened_by_keyboard)?;
        self.quick_menu.hold = Some((source, menu));
        Ok(self.changed(regions, false))
    }

    pub(super) fn quick_menu_press_hold_key(&mut self, key: String, menu: u32, origin: Option<[f32; 2]>) -> Result<UiChange, String> {
        self.quick_menu_press_hold(QuickMenuHoldSource::Key { key }, menu, origin)
    }

    pub(super) fn quick_menu_press_hold_pen(&mut self, button: PenButton, menu: u32) -> Result<UiChange, String> {
        self.quick_menu_press_hold(QuickMenuHoldSource::PenButton { button }, menu, None)
    }

    pub(super) fn quick_menu_release_key(&mut self, key: &str) {
        self.quick_menu
            .hold
            .take_if(|(held, _)| *held == QuickMenuHoldSource::Key { key: key.to_owned() });
    }

    pub(super) fn quick_menu_release_pen(&mut self, button: PenButton) {
        self.quick_menu
            .hold
            .take_if(|(held, _)| *held == QuickMenuHoldSource::PenButton { button });
    }

    pub(super) fn quick_menu_cancel_key_hold(&mut self) {
        self.quick_menu
            .hold
            .take_if(|(held, _)| matches!(held, QuickMenuHoldSource::Key { .. }));
    }

    pub(super) fn quick_menu_cancel_hold(&mut self) {
        self.quick_menu.hold = None;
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
