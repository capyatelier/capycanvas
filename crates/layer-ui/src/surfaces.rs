use crate::session::zen_peek::ZenPeek;
use crate::{
    CanvasBarSlot, ContentDrawer, DrawerAnchor, DrawerDismissal, DrawerOpener, DrawerPicker, Edge,
    Panel, PhoneSheetKind, UiChange, UiSession, regions,
};
pub use contact_gestures::{
    PopupPressState, SteerKey, SteerKeys, SteerTarget, SurfaceEntry, SurfaceId, SurfaceOwner,
    SurfacePreset,
};
use layer_render::CanvasRenderer;
use serde::{Deserialize, Serialize};

pub(crate) mod serde_surface_ids {
    use super::{SurfaceId, SurfaceOwner};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(ids: &[SurfaceId], s: S) -> Result<S::Ok, S::Error> {
        let pairs: Vec<(u8, u64)> = ids.iter().map(|id| (id.owner as u8, id.value)).collect();
        pairs.serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<SurfaceId>, D::Error> {
        Vec::<(u8, u64)>::deserialize(d)?.into_iter().map(|(tag, value)| {
            let owner = match tag {
                0 => SurfaceOwner::Session,
                1 => SurfaceOwner::Menu,
                2 => SurfaceOwner::Popover,
                _ => return Err(serde::de::Error::custom("invalid surface owner")),
            };
            Ok(SurfaceId::new(owner, value))
        }).collect()
    }
}

const fn panel_bytes(panel: Panel) -> [u8; 5] {
    let (tag, id) = match panel {
        Panel::Toolbar => (0, 0), Panel::Commands => (1, 0), Panel::Brushes => (2, 0),
        Panel::BrushSets => (3, 0), Panel::FilterTypes => (4, 0), Panel::SculptSets => (5, 0),
        Panel::Tools => (6, 0), Panel::ToolSettings => (7, 0), Panel::Color => (8, 0),
        Panel::Palettes => (9, 0), Panel::Sizes => (10, 0), Panel::Layers => (11, 0),
        Panel::Adjustments => (12, 0), Panel::Properties => (13, 0), Panel::Stats => (14, 0),
        Panel::Navigator => (15, 0), Panel::Proof => (16, 0), Panel::Histogram => (17, 0),
        Panel::Waveform => (18, 0), Panel::CustomToolbar(id) => (19, id), Panel::QuickMenuToolbar(id) => (20, id),
    };
    let b = id.to_le_bytes();
    [tag, b[0], b[1], b[2], b[3]]
}

pub const fn steer_phone_bar() -> SteerKey { SteerKey::hashed(0x10, b"phone-bar") }
pub const fn steer_bar_strip(slot: crate::CanvasBarSlot) -> SteerKey {
    match slot {
        crate::CanvasBarSlot::Settings => SteerKey::hashed(0x11, b"phone-settings-strip"),
        crate::CanvasBarSlot::Command => SteerKey::hashed(0x11, b"phone-command-strip"),
    }
}
pub const fn steer_tile(panel: Panel, tile: u32) -> SteerKey {
    let (p, t) = (panel_bytes(panel), tile.to_le_bytes());
    SteerKey::hashed(0x12, &[p[0], p[1], p[2], p[3], p[4], t[0], t[1], t[2], t[3]])
}
pub const fn steer_panel_switch(panel: Panel) -> SteerKey { SteerKey::hashed(0x13, &panel_bytes(panel)) }
pub const fn steer_header_tool(id: u32) -> SteerKey { SteerKey::hashed(0x14, &id.to_le_bytes()) }
pub const fn steer_header_switch() -> SteerKey { SteerKey::hashed(0x15, b"header-switch") }
pub const fn steer_fonts() -> SteerKey { SteerKey::hashed(0x16, b"fonts") }
pub const fn steer_column_stack(stack: u32) -> SteerKey { SteerKey::hashed(0x17, &stack.to_le_bytes()) }
pub const fn steer_column_divider(open_column: u32) -> SteerKey { SteerKey::hashed(0x18, &open_column.to_le_bytes()) }
pub const fn steer_panel_tab(group: u32) -> SteerKey { SteerKey::hashed(0x19, &group.to_le_bytes()) }
pub const fn steer_bubble(id: u32) -> SteerKey { SteerKey::hashed(0x1a, &id.to_le_bytes()) }
pub const fn steer_quick_menu_drag() -> SteerKey { SteerKey::hashed(0x1b, b"quick-menu-drag") }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DropSurface {
    #[default]
    Canvas,
    Chrome,
    QuickMenu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BubbleSurfacePart { Chooser, Pill, Card }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SurfaceKind {
    PhoneMenu,
    PhoneBarSheet { slot: CanvasBarSlot, serial: u64 },
    Drawer { anchor: DrawerAnchor, picker: Option<DrawerPicker>, panel: Option<Panel> },
    QuickMenu { menu: u32 },
    ColumnDrawer { column: u32, stack: u32, group: u32 },
    ColumnStack { stack: u32, open_column: u32 },
    ExpandedPanel { group: u32 },
    ZenPeek { edge: Edge },
    BubblePart { bubble: u32, part: BubbleSurfacePart },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OpenSurface { pub entry: SurfaceEntry, pub kind: SurfaceKind }

impl OpenSurface {
    pub const fn id(self) -> SurfaceId { self.entry.id }
    pub const fn parent(self) -> Option<SurfaceId> { self.entry.parent }
    pub const fn preset(self) -> SurfacePreset { self.entry.preset }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SurfaceRegistry { next: u64, current: Vec<OpenSurface>, scratch: Vec<OpenSurface> }

impl SurfaceRegistry {
    pub(crate) fn current(&self) -> &[OpenSurface] { &self.current }
    pub(crate) fn inherit(&mut self, previous: &Self) { self.next = self.next.max(previous.next); }
    fn begin(&mut self) { self.scratch.clear(); }
    fn push(&mut self, kind: SurfaceKind, parent: Option<SurfaceId>, preset: SurfacePreset, steered_by: SteerKeys) -> SurfaceId {
        let id = self.current.iter().find(|s| s.kind == kind).map(|s| s.id()).unwrap_or_else(|| {
            self.next += 1;
            SurfaceId::session(self.next)
        });
        let entry = SurfaceEntry { id, parent, preset, steered_by };
        self.scratch.push(OpenSurface { entry, kind });
        id
    }
    fn finish(&mut self) -> bool {
        if self.scratch == self.current { return false; }
        std::mem::swap(&mut self.current, &mut self.scratch);
        true
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    pub fn open_surfaces(&self) -> &[OpenSurface] { self.surfaces.current() }

    pub(crate) fn open_quick_menu_surface_id(&self) -> Option<SurfaceId> {
        self.surfaces.current().iter().find_map(|s| matches!(s.kind, SurfaceKind::QuickMenu { .. }).then_some(s.id()))
    }

    pub(crate) fn open_drawer(&mut self, mut drawer: ContentDrawer) {
        if drawer.opener.is_none() {
            drawer.opener = self.resolve_drawer_opener(drawer.anchor.tile().map(|t| t.panel));
        }
        self.state.customization.drawer = Some(drawer);
    }

    pub(crate) fn resolve_drawer_opener(&self, panel: Option<Panel>) -> Option<DrawerOpener> {
        if let Some(id) = self.active_press_surface {
            let surface = self.surfaces.current().iter().find(|s| s.id() == id)?;
            if matches!(surface.kind, SurfaceKind::Drawer { .. }) {
                return self.state.customization.drawer.as_ref().and_then(|d| d.opener);
            }
            let tab = matches!(surface.kind, SurfaceKind::QuickMenu { .. })
                .then(|| self.state.customization.quick_menu.as_ref().and_then(|d| d.columns.first()?.first().copied()))
                .flatten();
            return Some(DrawerOpener { surface: id, tab });
        }
        let panel = panel?;
        if matches!(panel, Panel::QuickMenuToolbar(_)) {
            return Some(DrawerOpener { surface: self.open_quick_menu_surface_id()?, tab: Some(panel) });
        }
        let layout = &self.state.workspace.layout;
        let group = layout.panel_group(panel)?;
        let (col, edge) = (layout.collapsed_column_for_group(group), layout.group_edge(group));
        let id = self.surfaces.current().iter().find_map(|s| match s.kind {
            SurfaceKind::ExpandedPanel { group: g } | SurfaceKind::ColumnDrawer { group: g, .. } if g == group => Some(s.id()),
            SurfaceKind::ColumnStack { open_column, .. } if col == Some(open_column) => Some(s.id()),
            SurfaceKind::ZenPeek { edge: e } if self.state.workspace.zen_mode && edge == Some(e) => Some(s.id()),
            _ => None,
        })?;
        Some(DrawerOpener { surface: id, tab: None })
    }

    pub fn close_surfaces(&mut self, ids: &[SurfaceId]) -> Result<UiChange, String> {
        self.dispatch(crate::UiAction::CloseSurfaces { ids: ids.to_vec() })
    }

    pub(crate) fn close_surfaces_gated(&mut self, ids: &[SurfaceId]) -> crate::session_gate::GateResult<UiChange> {
        let live = self.surfaces.current().to_vec();
        let entries: Vec<SurfaceEntry> = live.iter().map(|s| s.entry).collect();
        let targets = contact_gestures::resolve_close_ids(&entries, ids);
        if targets.is_empty() { return Ok(UiChange::default()); }
        let (was_expanded, was_filter_list, was_zen) = (self.state.customization.has_drawer(), self.filter_list_open(), self.state.workspace.zen_mode);
        let (mut changed, mut wake) = (0u32, false);
        for target in targets {
            let Some(surface) = live.iter().find(|s| s.id() == target) else { continue };
            match surface.kind {
                SurfaceKind::PhoneMenu if std::mem::take(&mut self.state.phone.menu) => changed |= regions::LAYOUT | regions::CUSTOMIZATION,
                SurfaceKind::PhoneBarSheet { slot, serial }
                    if self.state.phone.sheet == Some(PhoneSheetKind::Bar { slot }) && self.state.phone.sheet_serial == serial =>
                {
                    self.state.phone.sheet = None;
                    self.cancel_active_live_slider();
                    changed |= regions::LAYOUT | regions::CUSTOMIZATION;
                }
                SurfaceKind::Drawer { .. } if self.state.customization.drawer.take().is_some() => {
                    if matches!(self.state.phone.sheet, Some(PhoneSheetKind::Drawer(_))) { self.state.phone.sheet = None; }
                    self.cancel_active_live_slider();
                    changed |= regions::LAYOUT | regions::CUSTOMIZATION;
                }
                SurfaceKind::QuickMenu { .. } => changed |= self.close_quick_menu_internal(true)?,
                SurfaceKind::ColumnDrawer { column, stack, .. } => {
                    let before = self.state.customization.column_drawers.len();
                    self.state.customization.column_drawers.retain(|d| {
                        !matches!(d.anchor, DrawerAnchor::Column { column: c, .. } if c == column || self.state.workspace.layout.column_stack(c).column == stack)
                    });
                    if self.state.customization.column_drawers.len() != before { changed |= regions::LAYOUT | regions::CUSTOMIZATION; }
                }
                SurfaceKind::ColumnStack { stack, open_column } if !self.workspace_transition && !self.workspace_read_only() => {
                    let mut closed = false;
                    self.mutate_session(|m| {
                        if let Some(s) = m.workspace.layout.column_stacks.iter_mut().find(|s| s.column == stack && s.open_column == Some(open_column)) {
                            s.open_column = None;
                            closed = true;
                        }
                    })?;
                    if closed { changed |= regions::LAYOUT | regions::CUSTOMIZATION; }
                }
                SurfaceKind::ExpandedPanel { group }
                    if self.state.customization.expanded.is_some_and(|p| self.state.workspace.layout.panel_group(p) == Some(group)) =>
                {
                    self.state.customization.expanded = None;
                    changed |= regions::LAYOUT | regions::CUSTOMIZATION;
                }
                SurfaceKind::ZenPeek { edge } if self.zen_peek.edge() == Some(edge) => {
                    self.zen_peek = ZenPeek::default();
                    changed |= regions::LAYOUT;
                }
                SurfaceKind::BubblePart { bubble, part } if self.bubble_state.close_surface_part(bubble, part) => changed |= regions::BUBBLES,
                _ => {}
            }
        }
        if changed == 0 { return Ok(UiChange::default()); }
        if was_filter_list && !self.filter_list_open() { self.filter_previews.visible.clear(); }
        if was_expanded && !self.state.customization.has_drawer() && was_zen && !self.stroke_contact_held() && self.interaction.pointer.is_none() {
            self.interaction.keep_chrome_until_contact = self.state.workspace.zen_mode;
        }
        if changed & regions::LAYOUT != 0 {
            self.restored_view = None;
            if self.sync_work_area().1 { changed |= regions::CAMERA; wake = true; }
        }
        if changed & (regions::LAYOUT | regions::CUSTOMIZATION) != 0 { self.refresh_tools(); changed |= regions::BRUSH; }
        if self.refresh_commands() { changed |= regions::COMMANDS; }
        self.refresh_chrome();
        Ok(self.changed(changed, wake))
    }

    pub(crate) fn sync_surfaces(&mut self) -> bool {
        let layout = &self.state.workspace.layout;
        let phone = self.state.phone.is_phone(self.workspace_viewport());
        let zen_peek_edge = (!phone && self.state.workspace.zen_mode).then(|| self.zen_peek.edge()).flatten();
        if !phone && zen_peek_edge.is_none() && self.state.customization.drawer.is_none()
            && self.state.customization.quick_menu.is_none() && self.state.customization.column_drawers.is_empty()
            && self.state.customization.expanded.is_none() && self.bubble_state.open_chooser().is_none()
            && self.bubble_state.open_pill().is_none() && self.bubble_state.open_card().is_none()
            && layout.column_stacks.iter().all(|s| s.open_column.is_none())
        {
            return if self.surfaces.current.is_empty() { false } else { self.surfaces.current.clear(); true };
        }
        let columns_locked = self.divider_drag.is_some() || self.workspace_drag.is_some();
        let filter_trial = self.has_filter_trial();
        self.surfaces.begin();
        let zen_id = zen_peek_edge.map(|edge| self.surfaces.push(SurfaceKind::ZenPeek { edge }, None, SurfacePreset::AtPress, SteerKeys::EMPTY));
        if !phone {
            for stack in &layout.column_stacks {
                let Some(open_column) = layout.open_stack_column(stack.column) else { continue };
                let col_edge = layout.column_edge(stack.column);
                if self.state.workspace.zen_mode && (!stack.auto_hide || zen_peek_edge != col_edge) { continue; }
                let parent = (col_edge.is_some() && col_edge == zen_peek_edge).then_some(zen_id).flatten();
                let preset = if stack.auto_hide && !columns_locked { SurfacePreset::BlocksMouseAndFinger } else { SurfacePreset::Explicit };
                self.surfaces.push(SurfaceKind::ColumnStack { stack: stack.column, open_column }, parent, preset, SteerKeys::two(steer_column_stack(stack.column), steer_column_divider(open_column)));
            }
            for drawer in &self.state.customization.column_drawers {
                let DrawerAnchor::Column { column, group, .. } = drawer.anchor else { continue };
                let (stack, col_edge) = (layout.column_stack(column).column, layout.column_edge(column));
                let auto_hide = drawer.dismissal == DrawerDismissal::OutsideContact;
                if self.state.workspace.zen_mode && (!auto_hide || zen_peek_edge != col_edge) { continue; }
                let parent = (col_edge.is_some() && col_edge == zen_peek_edge).then_some(zen_id).flatten();
                let preset = if auto_hide && !columns_locked { SurfacePreset::BlocksMouseAndFinger } else { SurfacePreset::Explicit };
                self.surfaces.push(SurfaceKind::ColumnDrawer { column, stack, group }, parent, preset, SteerKeys::two(steer_column_stack(stack), steer_column_divider(column)));
            }
            if let Some(panel) = self.state.customization.expanded && let Some(group) = layout.panel_group(panel) {
                let (col, edge) = (layout.collapsed_column_for_group(group), layout.group_edge(group));
                let parent = self.surfaces.scratch.iter().find_map(|s| match s.kind {
                    SurfaceKind::ColumnDrawer { group: g, .. } if g == group => Some(s.id()),
                    SurfaceKind::ColumnStack { open_column, .. } if col == Some(open_column) => Some(s.id()),
                    SurfaceKind::ZenPeek { edge: e } if edge == Some(e) && zen_peek_edge == Some(e) => Some(s.id()),
                    _ => None,
                });
                self.surfaces.push(SurfaceKind::ExpandedPanel { group }, parent, SurfacePreset::BlocksAll, SteerKeys::one(steer_panel_tab(group)));
            }
        }
        if let Some(qm) = self.state.customization.quick_menu.as_ref().and_then(|d| d.quick_menu.as_ref()) {
            self.surfaces.push(SurfaceKind::QuickMenu { menu: qm.menu }, None, SurfacePreset::PenAtPress, SteerKeys::one(steer_quick_menu_drag()));
        }
        if !phone {
            for (part, id) in [(BubbleSurfacePart::Chooser, self.bubble_state.open_chooser()), (BubbleSurfacePart::Pill, self.bubble_state.open_pill())] {
                if let Some(id) = id.filter(|&id| layout.bubbles.get(id).is_some()) {
                    self.surfaces.push(SurfaceKind::BubblePart { bubble: id, part }, None, SurfacePreset::AtPress, SteerKeys::one(steer_bubble(id)));
                }
            }
            if let Some((id, fold)) = self.bubble_state.open_card().and_then(|id| Some((id, layout.bubbles.get(id)?.options.fold))) {
                let preset = if fold { SurfacePreset::AtPress } else { SurfacePreset::Explicit };
                self.surfaces.push(SurfaceKind::BubblePart { bubble: id, part: BubbleSurfacePart::Card }, None, preset, SteerKeys::one(steer_bubble(id)));
            }
        }
        if phone {
            match self.state.active_phone_sheet() {
                Some(PhoneSheetKind::Menu) => {
                    self.surfaces.push(SurfaceKind::PhoneMenu, None, SurfacePreset::BlocksAll, SteerKeys::one(steer_phone_bar()));
                }
                Some(PhoneSheetKind::Bar { slot }) => {
                    let preset = if self.bar_view(slot).is_some_and(|b| b.mode.is_keep_clear()) { SurfacePreset::Passes } else { SurfacePreset::BlocksAll };
                    self.surfaces.push(SurfaceKind::PhoneBarSheet { slot, serial: self.state.phone.sheet_serial }, None, preset, SteerKeys::two(steer_phone_bar(), steer_bar_strip(slot)));
                }
                _ => {}
            }
        }
        if let Some(drawer) = &self.state.customization.drawer
            && (!matches!(drawer.anchor, DrawerAnchor::Phone { .. })
                || (phone && matches!(self.state.active_phone_sheet(), Some(PhoneSheetKind::Drawer(_)))))
        {
            let panel = drawer.tabs.is_none().then(|| drawer.columns.first()?.first().copied()).flatten();
            let preset = if drawer.dismissal != DrawerDismissal::OutsideContact { SurfacePreset::Explicit }
                else if drawer.picker == Some(DrawerPicker::Filters) && filter_trial { SurfacePreset::Passes }
                else { SurfacePreset::BlocksMouseAndFinger };
            let mut steered_by = match drawer.anchor {
                DrawerAnchor::Phone { .. } => SteerKeys::one(steer_phone_bar()),
                DrawerAnchor::Tile { panel, tile } => SteerKeys::two(steer_tile(panel, tile), steer_panel_switch(panel)),
                DrawerAnchor::Header { id } => SteerKeys::two(steer_header_tool(id), steer_header_switch()),
                DrawerAnchor::Button { .. } | DrawerAnchor::Column { .. } | DrawerAnchor::QuickMenu { .. } => SteerKeys::EMPTY,
            };
            if drawer.picker == Some(DrawerPicker::Fonts) { steered_by.push(steer_fonts()); }
            let parent = drawer.opener.map(|o| o.surface).filter(|pid| self.surfaces.scratch.iter().any(|s| s.id() == *pid));
            self.surfaces.push(SurfaceKind::Drawer { anchor: drawer.anchor, picker: drawer.picker, panel }, parent, preset, steered_by);
        }
        self.surfaces.finish()
    }
}

#[cfg(test)]
pub(crate) fn entries_of(list: &[OpenSurface]) -> Vec<SurfaceEntry> {
    list.iter().map(|s| s.entry).collect()
}

#[cfg(test)]
pub(crate) fn decide_canvas_mouse(list: &[OpenSurface]) -> contact_gestures::SurfaceDecision {
    contact_gestures::decide_surfaces(
        &entries_of(list),
        contact_gestures::SurfacePress::canvas(contact_gestures::TapDevice::Mouse),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::test_support::Recorder;
    use crate::{
        ApplicationMenu, Bounds, BrushLibraryAction, CommandId, ContactPhase, CustomizationAction,
        HeaderItem, HeaderItemBounds, LibraryPage, Localizer, MenuPageId, PhoneAction, Platform,
        QuickMenuAction, TileAnchor, ToolbarControl, UiAction, UiLanguage, UiSnapshot,
        WorkspacePreset, WorkspaceState,
    };
    use contact_gestures::{SurfaceDecision, SurfacePress, TapDevice, decide_surfaces};

    fn desktop_session() -> UiSession<Recorder> {
        UiSession::blank_localized(
            Recorder::default(),
            [1600, 1000],
            Platform::Gtk,
            Localizer::shared(UiLanguage::English),
        )
        .unwrap()
    }

    fn phone_session() -> UiSession<Recorder> {
        let mut s = UiSession::blank_localized(
            Recorder::default(),
            [400, 840],
            Platform::Android,
            Localizer::shared(UiLanguage::English),
        )
        .unwrap();
        s.set_viewport([400.0, 840.0], [400, 840]).unwrap();
        s.dispatch(UiAction::Phone {
            action: PhoneAction::Metrics {
                native: [400.0, 840.0],
                native_counts: [0, 0],
                insets: [0.0; 4],
                corners: [0.0; 4],
                safe_area: [0.0; 4],
                gesture_insets: [0.0; 4],
                bars_visible: false,
                status_bar_top: 0.0,
                movable: false,
                keyboard: 0.0,
            },
        })
        .unwrap();
        s
    }

    fn decide_ctrl(
        list: &[OpenSurface],
        surface: Option<SurfaceId>,
        steer: Option<SteerTarget>,
        primary: bool,
    ) -> SurfaceDecision {
        decide_surfaces(
            &entries_of(list),
            SurfacePress::control(surface, steer, TapDevice::Mouse, primary),
        )
    }

    #[test]
    fn close_surfaces_action_round_trips_full_64_bit_ids_with_high_byte_set() {
        let ids = vec![
            SurfaceId::session(0xFE12_3456_789A_BCDE),
            SurfaceId::menu(0xFF00_0000_0000_0001),
            SurfaceId::popover(0x8000_0000_0000_0007),
        ];
        let action = UiAction::CloseSurfaces { ids: ids.clone() };
        let json = serde_json::to_string(&action).unwrap();
        let back: UiAction = serde_json::from_str(&json).unwrap();
        assert_eq!(back, UiAction::CloseSurfaces { ids });
    }

    #[test]
    fn session_open_surfaces_tracks_stable_ids_explicit_pages_parents_divider_drag_and_snapshot() {
        let mut s = desktop_session();
        s.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(WorkspaceState {
                layout: WorkspacePreset::Painter.layout(Platform::Gtk),
                ..WorkspaceState::default()
            }),
        })
        .unwrap();
        assert!(s.open_surfaces().is_empty());

        let (brush_id, other_id) = {
            let layout = &s.state().workspace.layout;
            let fixed = layout.fixed_settings();
            let brush = layout
                .header
                .entries()
                .find(|e| {
                    e.item
                        == HeaderItem::Tool {
                            control: ToolbarControl::Command { command: CommandId::DrawingBrush },
                        }
                })
                .unwrap()
                .id;
            let other = layout
                .header
                .entries()
                .find(|e| {
                    e.id != brush
                        && matches!(e.item, HeaderItem::Tool { control } if control.switches_drawer_in(fixed))
                })
                .unwrap()
                .id;
            (brush, other)
        };
        s.dispatch(UiAction::MeasureHeader {
            height: 48.0,
            items: vec![
                HeaderItemBounds {
                    id: brush_id,
                    bounds: Bounds { x: 800.0, y: 4.0, width: 40.0, height: 40.0 },
                },
                HeaderItemBounds {
                    id: other_id,
                    bounds: Bounds { x: 848.0, y: 4.0, width: 40.0, height: 40.0 },
                },
            ],
            menu: None,
        })
        .unwrap();
        s.dispatch(UiAction::ActivateHeaderItem { id: brush_id }).unwrap();
        let d1 = s
            .open_surfaces()
            .iter()
            .find(|o| matches!(o.kind, SurfaceKind::Drawer { .. }))
            .copied()
            .unwrap();
        assert_eq!(d1.preset(), SurfacePreset::BlocksMouseAndFinger);

        let preset = s.state().brush.preset;
        s.dispatch(UiAction::BrushLibrary {
            action: BrushLibraryAction::OpenBrush { id: preset },
        })
        .unwrap();
        assert_eq!(s.state().brush_settings.as_ref().map(|v| v.page), Some(LibraryPage::Brush));
        let editor = s
            .open_surfaces()
            .iter()
            .find(|o| matches!(o.kind, SurfaceKind::Drawer { .. }))
            .copied()
            .unwrap();
        assert_eq!(editor.id(), d1.id());
        assert_eq!(editor.preset(), SurfacePreset::Explicit);

        s.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::BackToLibrary }).unwrap();
        let back = s
            .open_surfaces()
            .iter()
            .find(|o| matches!(o.kind, SurfaceKind::Drawer { .. }))
            .copied()
            .unwrap();
        assert_eq!(back.id(), d1.id());
        assert_eq!(back.preset(), SurfacePreset::BlocksMouseAndFinger);

        s.dispatch(UiAction::ActivateHeaderItem { id: other_id }).unwrap();
        let d2 = s
            .open_surfaces()
            .iter()
            .find(|o| matches!(o.kind, SurfaceKind::Drawer { .. }))
            .copied()
            .unwrap();
        assert_ne!(d2.id(), d1.id());

        s.dispatch(UiAction::Customize { action: CustomizationAction::CloseExpanded }).unwrap();
        assert!(s.open_surfaces().is_empty());

        s.dispatch(UiAction::ActivateHeaderItem { id: other_id }).unwrap();
        let d3 = s
            .open_surfaces()
            .iter()
            .find(|o| matches!(o.kind, SurfaceKind::Drawer { .. }))
            .copied()
            .unwrap();
        assert_ne!(d3.id(), d2.id());

        let snap = UiSnapshot::from_state(s.state(), crate::UiChange::default(), 0);
        let published = snap.publish_session(&mut s, crate::UiChange::default(), 1);
        assert_eq!(published.open_surfaces.as_ref(), s.open_surfaces());
    }

    #[test]
    fn session_open_surfaces_tracks_quick_menu_columns_and_divider_drag() {
        let mut s = desktop_session();
        let (menu, second_panel) = {
            let menus = s.state().settings.effective_quick_menus(s.localization());
            (menus[0].id, menus[0].tabs.get(1).map(|t| t.panel()))
        };
        s.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::Toggle { menu, origin: Some([500.0, 400.0]) },
        })
        .unwrap();
        let qm = s
            .open_surfaces()
            .iter()
            .find(|o| matches!(o.kind, SurfaceKind::QuickMenu { .. }))
            .copied()
            .unwrap();
        assert_eq!(qm.preset(), SurfacePreset::PenAtPress);

        let qm_tile = s
            .state()
            .customization
            .quick_menu
            .as_ref()
            .and_then(|d| d.columns.first()?.first().copied())
            .filter(|p| matches!(p, Panel::QuickMenuToolbar(_)))
            .and_then(|panel| {
                let layout = &s.state().workspace.layout;
                layout
                    .panel(panel)
                    .ok()?
                    .tiles()
                    .iter()
                    .find(|t| t.control.has_drawer_in(layout.fixed_settings()))
                    .map(|t| TileAnchor { panel, tile: t.id })
            });
        if let Some(anchor) = qm_tile {
            s.dispatch(UiAction::Customize {
                action: CustomizationAction::ToggleToolDrawer { anchor },
            })
            .unwrap();
            let child = s
                .open_surfaces()
                .iter()
                .find(|o| matches!(o.kind, SurfaceKind::Drawer { .. }))
                .copied()
                .unwrap();
            assert_eq!(child.parent(), Some(qm.id()));
            assert!(decide_ctrl(s.open_surfaces(), Some(child.id()), None, true).is_empty());
        }
        if let Some(second_panel) = second_panel {
            s.dispatch(UiAction::QuickMenu {
                action: QuickMenuAction::SelectTab { menu, panel: second_panel, top_left: None },
            })
            .unwrap();
            let qm_after = s
                .open_surfaces()
                .iter()
                .find(|o| matches!(o.kind, SurfaceKind::QuickMenu { .. }))
                .copied()
                .unwrap();
            assert_eq!(qm_after.id(), qm.id());
        }
        s.dispatch(UiAction::QuickMenu { action: QuickMenuAction::Close }).unwrap();

        for (menu_id, label) in
            [(crate::COLOR_QUICK_MENU_ID, "Color"), (crate::LAYERS_QUICK_MENU_ID, "Layers")]
        {
            s.dispatch(UiAction::QuickMenu {
                action: QuickMenuAction::Open {
                    menu: menu_id,
                    tab: None,
                    origin: Some([500.0, 400.0]),
                },
            })
            .unwrap();
            let cur = s
                .open_surfaces()
                .iter()
                .find(|o| o.kind == SurfaceKind::QuickMenu { menu: menu_id })
                .copied()
                .unwrap();
            assert_eq!(cur.preset(), SurfacePreset::PenAtPress, "{label}");
            assert!(decide_ctrl(s.open_surfaces(), Some(cur.id()), None, true).is_empty());
            let drag = decide_surfaces(
                &entries_of(s.open_surfaces()),
                SurfacePress::control(None, None, TapDevice::Mouse, true)
                    .with_drag_keeps(Some(steer_quick_menu_drag())),
            );
            assert!(drag.surface_down.is_empty() && drag.surface_up.as_ref() == [cur.id()]);
            let secondary = decide_surfaces(
                &entries_of(s.open_surfaces()),
                SurfacePress::control(None, None, TapDevice::Mouse, false)
                    .with_drag_keeps(Some(steer_quick_menu_drag())),
            );
            assert_eq!(secondary.surface_down.as_ref(), [cur.id()]);
            assert!(secondary.surface_up.is_empty());
            assert_eq!(decide_canvas_mouse(s.open_surfaces()).surface_down.as_ref(), [cur.id()]);
        }
        let layers_qm = s.open_surfaces()[0].id();
        s.close_surfaces(&[layers_qm]).unwrap();
        assert!(s.open_surfaces().is_empty());

        let (group, col, col_panel) = {
            let layout = &s.state().workspace.layout;
            let p = layout
                .panels
                .iter()
                .find(|p| {
                    layout
                        .panel_group(p.id)
                        .and_then(|g| layout.collapsible_column_for_group(g))
                        .is_some()
                })
                .unwrap()
                .id;
            let g = layout.panel_group(p).unwrap();
            (g, layout.collapsible_column_for_group(g).unwrap(), p)
        };
        s.dispatch(UiAction::Customize {
            action: CustomizationAction::SetColumnCollapsed { group, collapsed: true },
        })
        .unwrap();
        s.dispatch(UiAction::Customize {
            action: CustomizationAction::SetColumnDrawers { column: col, drawers: false },
        })
        .unwrap();
        s.dispatch(UiAction::Customize {
            action: CustomizationAction::SetColumnAutoHide { column: col, auto_hide: false },
        })
        .unwrap();
        s.dispatch(UiAction::Customize {
            action: CustomizationAction::ToggleColumnDrawer { group, panel: col_panel },
        })
        .unwrap();
        let explicit_col = s
            .open_surfaces()
            .iter()
            .find(|o| matches!(o.kind, SurfaceKind::ColumnStack { .. }))
            .copied()
            .unwrap();
        assert_eq!(explicit_col.preset(), SurfacePreset::Explicit);

        s.dispatch(UiAction::Customize {
            action: CustomizationAction::SetColumnAutoHide { column: col, auto_hide: true },
        })
        .unwrap();
        let auto_col = s
            .open_surfaces()
            .iter()
            .find(|o| matches!(o.kind, SurfaceKind::ColumnStack { .. }))
            .copied()
            .unwrap();
        assert_eq!(auto_col.id(), explicit_col.id());
        assert_eq!(auto_col.preset(), SurfacePreset::BlocksMouseAndFinger);

        let resolved = s.layout([1600.0, 1000.0]);
        if let Some(div) =
            resolved.dividers.iter().find(|d| resolved.open_column_at_divider(d.id) == Some(col))
        {
            let pt = [div.bounds.x + div.bounds.width * 0.5, div.bounds.y + div.bounds.height * 0.5];
            let down_change = s
                .dispatch(UiAction::DragDivider {
                    id: div.id,
                    phase: ContactPhase::Down,
                    position: pt,
                    viewport: [1600.0, 1000.0],
                })
                .unwrap();
            assert_ne!(down_change.regions, 0);
            assert_eq!(
                s.open_surfaces().iter().find(|o| o.id() == auto_col.id()).unwrap().preset(),
                SurfacePreset::Explicit
            );
            s.dispatch(UiAction::DragDivider {
                id: div.id,
                phase: ContactPhase::Cancel,
                position: pt,
                viewport: [1600.0, 1000.0],
            })
            .unwrap();
            assert_eq!(
                s.open_surfaces().iter().find(|o| o.id() == auto_col.id()).unwrap().preset(),
                SurfacePreset::BlocksMouseAndFinger
            );
        }
    }

    #[test]
    fn session_open_surfaces_tracks_phone_menu_navigation_and_sheet_replacement() {
        let mut s = phone_session();
        s.dispatch(UiAction::Phone { action: PhoneAction::Menu }).unwrap();
        let menu_1 = s
            .open_surfaces()
            .iter()
            .find(|o| matches!(o.kind, SurfaceKind::PhoneMenu))
            .copied()
            .unwrap();
        assert_eq!(menu_1.preset(), SurfacePreset::BlocksAll);

        s.dispatch(UiAction::Phone {
            action: PhoneAction::MenuOpen {
                page: MenuPageId::Application(ApplicationMenu::File),
                menu: None,
            },
        })
        .unwrap();
        let menu_nav = s
            .open_surfaces()
            .iter()
            .find(|o| matches!(o.kind, SurfaceKind::PhoneMenu))
            .copied()
            .unwrap();
        assert_eq!(menu_nav.id(), menu_1.id());

        s.dispatch(UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Layers } })
            .unwrap();
        assert!(!s.open_surfaces().iter().any(|o| matches!(o.kind, SurfaceKind::PhoneMenu)));
        let layers = s
            .open_surfaces()
            .iter()
            .find(|o| matches!(o.kind, SurfaceKind::Drawer { .. }))
            .copied()
            .unwrap();
        assert_ne!(layers.id(), menu_1.id());

        s.dispatch(UiAction::Phone { action: PhoneAction::Panel { panel: Panel::Color } }).unwrap();
        let color = s
            .open_surfaces()
            .iter()
            .find(|o| matches!(o.kind, SurfaceKind::Drawer { .. }))
            .copied()
            .unwrap();
        assert_ne!(color.id(), layers.id());

        s.dispatch(UiAction::Invoke { command: CommandId::ShowToolSettingsBar }).unwrap();
        s.dispatch(UiAction::Phone {
            action: PhoneAction::SettingsBar { context: None, sheet: None },
        })
        .unwrap();
        let settings = s
            .open_surfaces()
            .iter()
            .find(|o| matches!(o.kind, SurfaceKind::PhoneBarSheet { .. }))
            .copied()
            .unwrap();
        assert_ne!(settings.id(), color.id());
        assert_eq!(settings.preset(), SurfacePreset::BlocksAll);

        let serial_before = s.state().phone.sheet_serial;
        s.close_surfaces(&[settings.id()]).unwrap();
        assert!(s.open_surfaces().is_empty());
        s.dispatch(UiAction::Phone {
            action: PhoneAction::SettingsBar { context: None, sheet: None },
        })
        .unwrap();
        let settings_2 = s
            .open_surfaces()
            .iter()
            .find(|o| matches!(o.kind, SurfaceKind::PhoneBarSheet { .. }))
            .copied()
            .unwrap();
        assert!(s.state().phone.sheet_serial > serial_before);
        assert_ne!(settings_2.id(), settings.id());
        s.close_surfaces(&[settings.id()]).unwrap();
        assert!(s.open_surfaces().iter().any(|o| o.id() == settings_2.id()));
    }

    #[test]
    fn fonts_opened_from_every_tool_settings_location_keeps_that_surface_open() {
        use crate::{QuickMenuNewTab, TextAction};

        let open_fonts = |s: &mut UiSession<Recorder>, opener: SurfaceId| -> OpenSurface {
            s.dispatch_user_action_from_surface(
                UiAction::Text {
                    action: TextAction::Fonts { beside: Some([400, 120, 120, 32]), layer: None },
                },
                0,
                Some(opener),
            )
            .unwrap();
            s.open_surfaces()
                .iter()
                .find(|o| matches!(o.kind, SurfaceKind::Drawer { picker: Some(DrawerPicker::Fonts), .. }))
                .copied()
                .expect("fonts drawer open")
        };

        let mut s = desktop_session();
        s.set_viewport([1600.0, 1000.0], [1600, 1000]).unwrap();
        let group = s.state().workspace.layout.panel_group(Panel::ToolSettings).unwrap();
        let col = s.state().workspace.layout.collapsible_column_for_group(group).unwrap();
        s.dispatch(UiAction::Customize {
            action: CustomizationAction::SetColumnCollapsed { group, collapsed: true },
        })
        .unwrap();
        s.dispatch(UiAction::Customize {
            action: CustomizationAction::SetColumnAutoHide { column: col, auto_hide: true },
        })
        .unwrap();

        s.dispatch(UiAction::Customize {
            action: CustomizationAction::SetColumnDrawers { column: col, drawers: true },
        })
        .unwrap();
        s.dispatch(UiAction::Customize {
            action: CustomizationAction::ToggleColumnDrawer { group, panel: Panel::ToolSettings },
        })
        .unwrap();
        let col_drawer = s
            .open_surfaces()
            .iter()
            .find(|o| matches!(o.kind, SurfaceKind::ColumnDrawer { .. }))
            .copied()
            .unwrap();
        let fonts = open_fonts(&mut s, col_drawer.id());
        assert_eq!(fonts.parent(), Some(col_drawer.id()));
        assert!(decide_ctrl(s.open_surfaces(), Some(fonts.id()), None, true).is_empty());
        s.close_surfaces(&[fonts.id(), col_drawer.id()]).unwrap();

        s.dispatch(UiAction::Customize {
            action: CustomizationAction::SetColumnDrawers { column: col, drawers: false },
        })
        .unwrap();
        s.dispatch(UiAction::Customize {
            action: CustomizationAction::ToggleColumnDrawer { group, panel: Panel::ToolSettings },
        })
        .unwrap();
        let col_stack = s
            .open_surfaces()
            .iter()
            .find(|o| matches!(o.kind, SurfaceKind::ColumnStack { .. }))
            .copied()
            .unwrap();
        let fonts = open_fonts(&mut s, col_stack.id());
        assert_eq!(fonts.parent(), Some(col_stack.id()));
        assert!(decide_ctrl(s.open_surfaces(), Some(fonts.id()), None, true).is_empty());
        s.close_surfaces(&[fonts.id(), col_stack.id()]).unwrap();

        s.dispatch(UiAction::Customize {
            action: CustomizationAction::SetColumnCollapsed { group, collapsed: false },
        })
        .unwrap();
        let edge = s.state().workspace.layout.group_edge(group).unwrap();
        s.dispatch(UiAction::Invoke { command: CommandId::ZenMode }).unwrap();
        s.zen_peek = ZenPeek::for_edge(edge);
        s.sync_surfaces();
        let zen = s
            .open_surfaces()
            .iter()
            .find(|o| matches!(o.kind, SurfaceKind::ZenPeek { edge: e } if e == edge))
            .copied()
            .unwrap();
        let fonts = open_fonts(&mut s, zen.id());
        assert_eq!(fonts.parent(), Some(zen.id()));
        assert!(decide_ctrl(s.open_surfaces(), Some(fonts.id()), None, true).is_empty());
        s.close_surfaces(&[fonts.id(), zen.id()]).unwrap();
        s.dispatch(UiAction::Invoke { command: CommandId::ZenMode }).unwrap();

        let menu = s.state().settings.effective_quick_menus(s.localization())[0].id;
        s.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::AddTab {
                menu,
                tab: QuickMenuNewTab::Panel { panel: Panel::ToolSettings },
            },
        })
        .unwrap();
        s.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::Open { menu, tab: None, origin: Some([500.0, 400.0]) },
        })
        .unwrap();
        s.dispatch(UiAction::QuickMenu {
            action: QuickMenuAction::SelectTab {
                menu,
                panel: Panel::ToolSettings,
                top_left: None,
            },
        })
        .unwrap();
        let qm = s
            .open_surfaces()
            .iter()
            .find(|o| matches!(o.kind, SurfaceKind::QuickMenu { .. }))
            .copied()
            .unwrap();
        let fonts = open_fonts(&mut s, qm.id());
        assert_eq!(fonts.parent(), Some(qm.id()));
        assert!(decide_ctrl(s.open_surfaces(), Some(fonts.id()), None, true).is_empty());
        assert!(
            decide_ctrl(
                s.open_surfaces(),
                None,
                Some(SteerTarget::yield_to_popup(steer_fonts())),
                true,
            )
            .is_empty()
        );
    }

    #[test]
    fn close_surfaces_skips_stale_ids_keeps_parents_of_new_children_and_preserves_other_slots() {
        let mut s = desktop_session();
        s.set_viewport([1600.0, 1000.0], [1600, 1000]).unwrap();
        let group = s.state().workspace.layout.panel_group(Panel::ToolSettings).unwrap();
        let col = s.state().workspace.layout.collapsible_column_for_group(group).unwrap();
        s.dispatch(UiAction::Customize {
            action: CustomizationAction::SetColumnCollapsed { group, collapsed: true },
        })
        .unwrap();
        s.dispatch(UiAction::Customize {
            action: CustomizationAction::SetColumnAutoHide { column: col, auto_hide: true },
        })
        .unwrap();
        s.dispatch(UiAction::Customize {
            action: CustomizationAction::SetColumnDrawers { column: col, drawers: true },
        })
        .unwrap();
        s.dispatch(UiAction::Customize {
            action: CustomizationAction::ToggleColumnDrawer { group, panel: Panel::ToolSettings },
        })
        .unwrap();
        let col_drawer = s
            .open_surfaces()
            .iter()
            .find(|o| matches!(o.kind, SurfaceKind::ColumnDrawer { .. }))
            .copied()
            .unwrap();

        let press_close = decide_canvas_mouse(s.open_surfaces()).surface_down.to_vec();
        assert_eq!(press_close, vec![col_drawer.id()]);

        s.dispatch_user_action_from_surface(
            UiAction::Text {
                action: crate::TextAction::Fonts { beside: Some([400, 120, 120, 32]), layer: None },
            },
            0,
            Some(col_drawer.id()),
        )
        .unwrap();
        let fonts = s
            .open_surfaces()
            .iter()
            .find(|o| matches!(o.kind, SurfaceKind::Drawer { .. }))
            .copied()
            .unwrap();
        assert_eq!(fonts.parent(), Some(col_drawer.id()));

        s.dispatch(UiAction::CloseSurfaces { ids: press_close }).unwrap();
        assert!(s.open_surfaces().iter().any(|o| o.id() == col_drawer.id()));
        assert!(s.open_surfaces().iter().any(|o| o.id() == fonts.id()));

        s.dispatch(UiAction::CloseSurfaces { ids: vec![fonts.id()] }).unwrap();
        assert!(!s.open_surfaces().iter().any(|o| o.id() == fonts.id()));
        assert!(s.open_surfaces().iter().any(|o| o.id() == col_drawer.id()));

        s.dispatch(UiAction::CloseSurfaces { ids: vec![fonts.id()] }).unwrap();
        assert!(s.open_surfaces().iter().any(|o| o.id() == col_drawer.id()));

        s.dispatch(UiAction::CloseSurfaces { ids: vec![col_drawer.id()] }).unwrap();
        assert!(s.open_surfaces().is_empty());
    }

    fn pen_at(s: &UiSession<Recorder>, sequence: u64, phase: layer_engine::PenPhase, pos: [f32; 2], pressure: f32) -> layer_engine::PenEvent {
        layer_engine::PenEvent {
            device_id: 1,
            sequence,
            timestamp_ns: sequence * 8_000_000,
            view_revision: s.state().camera.revision,
            surface_position: layer_core::Point { x: pos[0], y: pos[1] },
            pressure,
            tilt_radians: [0.0, 0.0],
            twist_radians: 0.0,
            distance: 0.0,
            phase,
            tool: layer_engine::ToolKind::Pen,
            flags: layer_engine::SampleFlags::PRIMARY,
        }
    }

    #[test]
    fn move_tool_pen_tap_outside_opacity_closes_only_opacity_in_either_delivery_order() {
        for close_before_lift in [true, false] {
            let mut s = desktop_session();
            s.set_viewport([1600.0, 1000.0], [1600, 1000]).unwrap();
            s.frame(1, 1).unwrap();
            let mut seq = 1u64;
            for (phase, pos, pressure) in [
                (layer_engine::PenPhase::Down, [400.0, 400.0], 0.5),
                (layer_engine::PenPhase::Move, [430.0, 400.0], 0.5),
                (layer_engine::PenPhase::Up, [430.0, 400.0], 0.0),
            ] {
                seq += 1;
                s.pen(pen_at(&s, seq, phase, pos, pressure));
            }
            for f in 2..=6 {
                s.frame(f * 10_000_000, f * 10_000_000).unwrap();
            }

            let group = s.state().workspace.layout.panel_group(Panel::Layers).unwrap();
            let col = s.state().workspace.layout.collapsible_column_for_group(group).unwrap();
            s.dispatch(UiAction::Customize {
                action: CustomizationAction::SetColumnCollapsed { group, collapsed: true },
            })
            .unwrap();
            s.dispatch(UiAction::Customize {
                action: CustomizationAction::SetColumnAutoHide { column: col, auto_hide: true },
            })
            .unwrap();
            s.dispatch(UiAction::Customize {
                action: CustomizationAction::SetColumnDrawers { column: col, drawers: true },
            })
            .unwrap();
            s.dispatch(UiAction::Customize {
                action: CustomizationAction::ToggleColumnDrawer { group, panel: Panel::Layers },
            })
            .unwrap();
            let layers_drawer = s
                .open_surfaces()
                .iter()
                .find(|o| matches!(o.kind, SurfaceKind::ColumnDrawer { .. }))
                .copied()
                .expect("Layers column drawer open");

            s.dispatch(UiAction::Layer {
                action: crate::LayerAction::Tool { tool: crate::LayerCanvasTool::Move },
            })
            .unwrap();
            let layer_id = s.state().layers[0].id;
            let epoch = s.state().document_file.epoch;
            s.dispatch(UiAction::LayerGesture {
                document_epoch: epoch,
                document_revision: None,
                surface: 1,
                gesture: crate::LayerGesture::Opacity(layer_id),
            })
            .unwrap();
            assert_eq!(s.state().layer_tools.opacity_popup, Some(layer_id));
            let opacity_gen = s.state().layer_tools.opacity_generation;
            let opacity_id = SurfaceId::popover(opacity_gen);
            let mut entries = entries_of(s.open_surfaces());
            entries.push(SurfaceEntry {
                id: opacity_id,
                parent: Some(layers_drawer.id()),
                preset: SurfacePreset::POPUP_PASS_THROUGH,
                steered_by: SteerKeys::EMPTY,
            });
            let decision = decide_surfaces(&entries, SurfacePress::canvas(TapDevice::Pen));
            assert_eq!(decision.popup_up.to_vec(), vec![opacity_id]);
            assert!(decision.surface_down.is_empty() && decision.surface_up.is_empty());

            let cp0 = s.engine.checkpoint();
            seq += 1;
            s.pen(pen_at(&s, seq, layer_engine::PenPhase::Down, [410.0, 400.0], 0.5));
            if close_before_lift {
                s.dispatch(UiAction::Layer {
                    action: crate::LayerAction::CloseOpacity { generation: Some(opacity_gen) },
                })
                .expect("close before pen lift must not fail");
                seq += 1;
                s.pen(pen_at(&s, seq, layer_engine::PenPhase::Up, [410.0, 400.0], 0.0));
            } else {
                seq += 1;
                s.pen(pen_at(&s, seq, layer_engine::PenPhase::Up, [410.0, 400.0], 0.0));
                s.dispatch(UiAction::Layer {
                    action: crate::LayerAction::CloseOpacity { generation: Some(opacity_gen) },
                })
                .expect("close after pen lift must not fail");
            }
            for f in 7..=10 {
                s.frame(f * 10_000_000, f * 10_000_000).unwrap();
            }

            assert_eq!(
                s.state().layer_tools.opacity_popup,
                None,
                "close_before_lift={close_before_lift}: Opacity must close",
            );
            assert!(
                s.open_surfaces().iter().any(|o| o.id() == layers_drawer.id()),
                "close_before_lift={close_before_lift}: Layers drawer must stay open",
            );
            assert!(
                s.state().notice.is_none(),
                "close_before_lift={close_before_lift}: must not show notice",
            );
            assert_eq!(
                s.engine.checkpoint(),
                cp0,
                "close_before_lift={close_before_lift}: must not add undo step",
            );
        }
    }

    #[test]
    fn brush_stroke_held_closes_opacity_immediately_and_commits_one_undo_step() {
        let mut s = desktop_session();
        s.set_viewport([1600.0, 1000.0], [1600, 1000]).unwrap();
        s.frame(1, 1).unwrap();
        let layer_id = s.state().layers[0].id;
        let epoch = s.state().document_file.epoch;
        s.dispatch(UiAction::LayerGesture {
            document_epoch: epoch,
            document_revision: None,
            surface: 1,
            gesture: crate::LayerGesture::Opacity(layer_id),
        })
        .unwrap();
        assert_eq!(s.state().layer_tools.opacity_popup, Some(layer_id));
        let opacity_gen = s.state().layer_tools.opacity_generation;
        let cp0 = s.engine.checkpoint();

        s.pen(pen_at(&s, 1, layer_engine::PenPhase::Down, [400.0, 400.0], 0.5));
        s.pen(pen_at(&s, 2, layer_engine::PenPhase::Move, [425.0, 400.0], 0.5));
        assert_ne!(s.stroke_lifecycle(), crate::StrokeLifecycle::Idle);

        let change = s
            .dispatch(UiAction::Layer {
                action: crate::LayerAction::CloseOpacity { generation: Some(opacity_gen) },
            })
            .expect("CloseOpacity during held brush stroke");
        assert_ne!(change.regions & crate::regions::DOCUMENT, 0);
        assert_eq!(s.state().layer_tools.opacity_popup, None);
        assert_ne!(s.stroke_lifecycle(), crate::StrokeLifecycle::Idle);

        s.pen(pen_at(&s, 3, layer_engine::PenPhase::Move, [460.0, 415.0], 0.5));
        s.pen(pen_at(&s, 4, layer_engine::PenPhase::Up, [460.0, 415.0], 0.0));
        for f in 2..=8 {
            s.frame(f * 10_000_000, f * 10_000_000).unwrap();
        }

        assert_eq!(s.stroke_lifecycle(), crate::StrokeLifecycle::Idle);
        assert_eq!(s.state().layer_tools.opacity_popup, None);
        assert!(s.state().notice.is_none());
        assert_eq!(s.engine.checkpoint(), cp0 + 1);
        assert_eq!(s.engine.metrics().committed_strokes, 1);
    }
}
