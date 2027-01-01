use std::collections::HashMap;
#[cfg(test)]
use std::sync::Arc;
use accesskit::NodeId;
use ctk::{LocalHit, MountId, MountedPartBuilder, PartTable, ScrollAreaKey, ScrollHitOffset};
use ctk_scene::Rect;
use layer_ui_kit::components::form::{FormPart, FormTarget};
use layer_ui_kit::components::gallery::GalleryPart;
use layer_ui_kit::components::header::window_control_labels;
use layer_ui_kit::components::header::phone::PhonePart;
use layer_ui_kit::components::header::phone_menu::PhoneMenuPart;
use layer_ui::{
    ApplicationMenu, Axis, ColorAction, ContextTarget, DrawerAnchor, HeaderItem, Localizer, MessageId,
    Panel, UiAction,
};

use crate::{
    SliderId, bubbles::BubblePart, dialogs::DialogItem, header::HeaderPart,
    hit::{ComponentKey, SceneHits, TargetQuery}, host::{HostState, LayoutTree}, overlays::OverlayPart,
    panel_ctx::scroll_keys, panels::{PanelPart, PanelPartKey},
    workspace::WorkspacePart,
};

#[derive(Clone, PartialEq)]
pub(crate) enum MountedParts {
    Header(PartTable<HeaderPart>), Phone(PartTable<PhonePart>), PhoneMenu(PartTable<PhoneMenuPart>), Workspace(PartTable<WorkspacePart>),
    Bubble(PartTable<BubblePart>),
    Overlay(PartTable<OverlayPart>),
    Gallery(PartTable<GalleryPart>),
    Panel(Panel, MountedPanelParts),
}

#[derive(Clone, Default, PartialEq)]
pub(crate) struct MountedPanelParts {
    pub hits: PartTable<PanelPart, PanelPartKey>,
    pub a11y: HashMap<NodeId, A11yBinding>,
    pub bar_resets: HashMap<u64, layer_ui::SettingResetBinding>,
}

pub(crate) type ScenePartBuilder = MountedPartBuilder<MountedParts>;

impl MountedParts {
    pub(crate) fn take_workspace(builder: &ScenePartBuilder, mount: MountId) -> PartTable<WorkspacePart> {
        builder.take_table(mount, |parts| if let Self::Workspace(table) = parts { Some(table) } else { None })
    }
    pub(crate) fn take_bubble(builder: &ScenePartBuilder, mount: MountId) -> PartTable<BubblePart> {
        builder.take_table(mount, |parts| if let Self::Bubble(table) = parts { Some(table) } else { None })
    }
    pub(crate) fn take_panel(builder: &ScenePartBuilder, m: MountId) -> MountedPanelParts {
        match builder.take_unique(m) {
            Some(MountedParts::Panel(_, mut t)) => { t.hits.clear(); t.a11y.clear(); t.bar_resets.clear(); t }
            _ => MountedPanelParts::default(),
        }
    }
}

#[derive(Clone, Copy)]
enum Part<'a> {
    Header(&'a HeaderPart), Phone(PhonePart), PhoneMenu(PhoneMenuPart), Workspace(WorkspacePart), Bubble(BubblePart), Overlay(&'a OverlayPart), Gallery(GalleryPart), Panel(Panel, &'a PanelPart),
}

#[derive(Clone, Default)]
pub(crate) struct ScenePartTables(pub(crate) ctk::MountedParts<MountedParts>);
impl crate::host::LayoutTree {
    pub(crate) fn panel_gesture(&self, mount: MountId, target: LocalHit, event: &ctk::ContactGesture<'_, LocalHit, ComponentKey>) -> Option<layer_ui::UiAction> {
        use ctk::{GestureIntent, PointerPhase};
        use layer_ui::{LayerGesture, UiAction};
        let commit = if event.intent == GestureIntent::Hold { event.first && event.phase == PointerPhase::Move } else { event.phase == PointerPhase::Up };
        if !commit { return None; }
        match self.parts.resolve(target)? {
            Part::Panel(Panel::Color, PanelPart::ColorWheelStage { context: Some(context), .. }) => {
                let GestureIntent::Tap(fingers) = event.intent else { return None };
                let action = self.snapshot.as_ref()?.settings.settings.color_history_tap(fingers)?;
                Some(UiAction::ColorEdit { context: *context, action })
            }
            Part::Panel(Panel::Layers, _) => {
                let [first, second] = event.original_pair()?.map(|mut path| path.find_map(|hit| {
                    if hit.mount != mount { return None; }
                    match self.parts.resolve(*hit)? {
                        Part::Panel(Panel::Layers, PanelPart::LayerRow { document, id, .. }) => Some((*document, *id)),
                        _ => None,
                    }
                }));
                let ((document_epoch, first), (other, last)) = (first?, second?);
                if document_epoch != other { return None; }
                let snap = self.snapshot.as_ref()?;
                if snap.document.document_file.epoch != document_epoch { return None; }
                let gesture = LayerGesture::recognized([first, last], event.intent, event.pair, event.policy.slop)?;
                Some(UiAction::LayerGesture {
                    document_epoch,
                    document_revision: Some(snap.document.document_file.revision),
                    surface: ctk::hash_key(mount),
                    gesture,
                })
            }
            _ => None,
        }
    }
}

impl ScenePartTables {
    fn resolve(&self, hit: LocalHit) -> Option<Part<'_>> {
        match self.0.get(&hit.mount)?.as_ref() {
            MountedParts::Header(slot) => slot.resolve_hit(hit).map(Part::Header),
            MountedParts::Phone(slot) => slot.resolve_hit(hit).copied().map(Part::Phone),
            MountedParts::PhoneMenu(slot) => slot.resolve_hit(hit).copied().map(Part::PhoneMenu),
            MountedParts::Workspace(slot) => slot.resolve_hit(hit).copied().map(Part::Workspace),
            MountedParts::Bubble(slot) => slot.resolve_hit(hit).copied().map(Part::Bubble),
            MountedParts::Overlay(slot) => slot.resolve_hit(hit).map(Part::Overlay),
            MountedParts::Gallery(slot) => slot.resolve_hit(hit).copied().map(Part::Gallery),
            MountedParts::Panel(panel, slot) => Some(Part::Panel(*panel, slot.hits.resolve_hit(hit)?)),
        }
    }
    pub(crate) fn is_enabled_adjustment(&self, hit: LocalHit, at: Option<(Rect, [f32; 2], Option<&layer_ui::UiSnapshot>)>) -> bool {
        use crate::{brush_settings::BrushItem as B, calibration::CalibrationItem as C};
        match self.resolve(hit) {
            Some(Part::Panel(_, PanelPart::ColorWheelStage { wheel, stage_size, hdr_range, context: Some(_), .. })) => {
                at.is_none_or(|(rect, pos, _)| layer_ui::ColorStageContact::owns_point(
                    wheel.to_array(), *stage_size, hdr_range.is_some(), [pos[0] - rect.x, pos[1] - rect.y],
                ))
            }
            Some(Part::Panel(_, p)) => matches!(p, PanelPart::Slider { .. } | PanelPart::NumericReadout { .. } | PanelPart::NumericDial { .. }
                | PanelPart::NumericRange { .. } | PanelPart::ProofDial { .. } | PanelPart::CurvePlot { .. } | PanelPart::LevelsPlot { .. }
                | PanelPart::GradientBar { .. }),
            Some(Part::Bubble(p)) => matches!(p, BubblePart::Ring { .. } | BubblePart::Wheel { .. } | BubblePart::Intensity { .. }),
            Some(Part::Phone(PhonePart::Slider(_) | PhonePart::SliderTrack(_))) => true,
            Some(Part::Overlay(OverlayPart::Form(FormPart { item, target }))) => match target {
                FormTarget::Slider | FormTarget::Readout => true,
                FormTarget::Surface if *item == DialogItem::ColorWheel => at.is_none_or(|(rect, pos, snap)| {
                    snap.and_then(crate::dialogs::OpenDialog::of).is_some_and(|d| d.owns_surface_point(DialogItem::ColorWheel, rect, pos))
                }),
                FormTarget::Surface => matches!(item, DialogItem::Brush(B::Curve(_) | B::PartCurve(_)) | DialogItem::Calibration(C::Curve)),
                FormTarget::Field => matches!(item, DialogItem::ColorValue(..) | DialogItem::ColorIntensity),
                _ => false,
            },
            Some(Part::Workspace(WorkspacePart::ZoomField(_))) => true,
            _ => false,
        }
    }
    pub(crate) fn same_adjustment_target(&self, a: LocalHit, b: LocalHit) -> bool {
        if a == b { return true; }
        if a.mount != b.mount { return false; }
        match (self.resolve(a), self.resolve(b)) {
            (Some(Part::Panel(_, pa)), Some(Part::Panel(_, pb))) => [0u8, 1].into_iter()
                .filter_map(|i| pa.numeric_value_at(i).map(|v| v.0))
                .any(|x| [0u8, 1].into_iter().filter_map(|j| pb.numeric_value_at(j).map(|v| v.0)).any(|y| x == y)),
            (Some(Part::Overlay(OverlayPart::Form(fa))), Some(Part::Overlay(OverlayPart::Form(fb)))) => fa.item == fb.item,
            (Some(Part::Phone(PhonePart::Slider(i) | PhonePart::SliderTrack(i))), Some(Part::Phone(PhonePart::Slider(j) | PhonePart::SliderTrack(j)))) => i == j,
            _ => false,
        }
    }
    pub(crate) fn toolbar_control(&self, hit: LocalHit, snap: &layer_ui::UiSnapshot) -> Option<layer_ui::ToolbarControl> {
        match self.resolve(hit)? {
            Part::Header(HeaderPart::Item { item: HeaderItem::Tool { control }, .. }) if !snap.customization.header_editing => Some(*control),
            Part::Phone(PhonePart::Tile(id)) => snap.phone_bar.as_deref()?.tiles.iter().find(|t| t.id == id)
                .and_then(|t| match t.kind { layer_ui::PhoneTileKind::Control(c) => Some(c), _ => None }),
            Part::Panel(_, PanelPart::ToolbarTile { control, .. }) => Some(*control),
            _ => None,
        }
    }
    pub(crate) fn show_under_target(
        &self, hits: &SceneHits, rect_of: impl Fn(LocalHit) -> Option<Rect>, snap: &layer_ui::UiSnapshot, sets: &[layer_ui::SetKey], pos: [f32; 2],
    ) -> Option<(layer_ui::Tool, Rect)> {
        let destinations = &snap.brush.library_destinations;
        if !sets.iter().all(|&set| destinations.set(set).is_some_and(|row| row.can_show_under)) { return None; }
        ctk::drop_target_at(hits, &[], pos, |hit| {
            let layer_ui::ToolbarControl::Command { command } = self.toolbar_control(hit.target, snap)? else { return None };
            let tool = command.paint_tool().filter(|tool| layer_ui::BrushSetFamily::Drawing.tools().contains(tool))?;
            Some((tool, rect_of(hit.target).filter(|rect| rect.contains(pos))?))
        })
    }
    pub(crate) fn header(&self, hit: LocalHit) -> Option<HeaderPart> {
        if let Part::Header(part) = self.resolve(hit)? { Some(part.clone()) } else { None }
    }
    pub(crate) fn phone(&self, hit: LocalHit) -> Option<PhonePart> {
        if let Part::Phone(part) = self.resolve(hit)? { Some(part) } else { None }
    }
    pub(crate) fn phone_menu(&self, hit: LocalHit) -> Option<PhoneMenuPart> {
        if let Part::PhoneMenu(part) = self.resolve(hit)? { Some(part) } else { None }
    }
    pub(crate) fn bubble(&self, hit: LocalHit) -> Option<BubblePart> {
        if let Part::Bubble(part) = self.resolve(hit)? { Some(part) } else { None }
    }
    pub(crate) fn gallery(&self, hit: LocalHit) -> Option<GalleryPart> {
        if let Part::Gallery(part) = self.resolve(hit)? { Some(part) } else { None }
    }
    #[cfg(test)]
    pub(crate) fn mount_parts_ptr(&self, m: MountId) -> Option<usize> {
        self.0.get(&m).map(|arc| Arc::as_ptr(arc) as usize)
    }
    #[cfg(test)]
    pub(crate) fn overlay_len(&self, mount: MountId) -> usize {
        match self.0.get(&mount).map(Arc::as_ref) { Some(MountedParts::Overlay(t)) => t.len(), _ => 0 }
    }
    pub(crate) fn workspace(&self, hit: LocalHit) -> Option<WorkspacePart> {
        match self.resolve(hit)? {
            Part::Workspace(part) => Some(part),
            Part::Panel(_, PanelPart::TileGrip { group, panel, tx }) => Some(WorkspacePart::GroupGrip { group: *group, panel: *panel, transform_id: *tx }),
            _ => None,
        }
    }
    pub(crate) fn form_part(&self, hit: LocalHit) -> Option<FormPart<DialogItem>> {
        match self.resolve(hit)? { Part::Overlay(OverlayPart::Form(part)) => Some(*part), _ => None }
    }
    pub(crate) fn opens_workspace_options(&self, hit: LocalHit) -> bool {
        matches!(self.resolve(hit), Some(Part::Header(HeaderPart::WorkspaceSwitch { .. } | HeaderPart::WorkspaceCompact | HeaderPart::WorkspaceOptions)))
    }
    pub(crate) fn context_target(&self, hit: LocalHit, snap: &layer_ui::UiSnapshot) -> Option<(ContextTarget, bool)> {
        use {ContextTarget as C, PanelPart as P, WorkspacePart as W};
        let body = |panel: Panel| if panel.kind() == layer_ui::PanelKind::Tiles { C::Ribbon { panel } } else { C::Panel { panel } };
        let entry = |item: fn(&HeaderItem) -> bool| snap.layout.workspace.layout.header.entries().find(|e| item(&e.item)).map(|e| e.id);
        Some(match self.resolve(hit)? {
            Part::Workspace(W::CollapsedColumnBody { column, .. }) => (C::Column { column }, true),
            Part::Workspace(W::CollapsedColumnGrip { column, .. }) => (C::Column { column }, false),
            Part::Workspace(W::PanelTab { panel, .. }) => (C::Panel { panel }, true),
            Part::Workspace(W::QuickMenuTab { menu, panel, .. }) => (C::QuickMenuTab { menu, panel }, true),
            Part::Workspace(W::DrawerBody { id: crate::hit::DrawerId::QuickMenu, .. }) => {
                let qm = snap.customization.quick_menu.as_ref()?;
                let panel = qm.columns.first().and_then(|c| c.first()).copied()?;
                let menu = qm.quick_menu.as_ref()?.menu;
                if matches!(panel, Panel::QuickMenuToolbar(_)) {
                    (C::Ribbon { panel }, true)
                } else {
                    (C::QuickMenuTab { menu, panel }, true)
                }
            }
            Part::Workspace(W::CollapsedColumnIcon { panel, .. }) => (C::Panel { panel }, true),
            Part::Workspace(W::GroupGrip { group, .. } | W::TabStripDrag { group }) => (C::Group { group }, true),
            Part::Panel(_, P::TileGrip { group, .. }) => (C::Group { group: *group }, true),
            Part::Workspace(W::GroupBody { panel, .. }) | Part::Panel(panel, P::ScrollArea { .. }) => (body(panel), true),
            Part::Header(HeaderPart::Item { id, .. }) => (C::Header { id: Some(*id) }, true),
            Part::Header(HeaderPart::MenuButton(_)) => (C::Header { id: Some(entry(|i| matches!(i, HeaderItem::Menu | HeaderItem::MenuLabels))?) }, false),
            Part::Header(HeaderPart::DrawingTab { .. } | HeaderPart::DrawingTabCompact { .. }) =>
                (C::Header { id: Some(entry(|i| matches!(i, HeaderItem::DocumentTitle))?) }, false),
            Part::Header(HeaderPart::DragRegion { .. }) if snap.customization.header_editing => (C::Header { id: None }, false),
            Part::Header(HeaderPart::ZenButton) => (C::ZenMode, true),
            Part::Bubble(BubblePart::PaletteStep { .. } | BubblePart::PaletteMenu { .. }) => return None,
            Part::Bubble(part) => (C::Bubble { id: part.id() }, !part.hit().adjusts()),
            Part::Phone(PhonePart::Tile(tile)) => (C::PhoneTile { tile }, true),
            Part::Phone(PhonePart::Grid) => (C::PhoneToolbar, true),
            Part::Panel(panel, P::ToolbarTile { tile_id, .. }) => (C::Tile { panel, tile: *tile_id }, true),
            Part::Panel(panel, P::Slider { id: SliderId::ToolbarSize(tile) | SliderId::ToolbarStrength(tile), .. }) => (C::Tile { panel, tile: *tile }, false),
            Part::Overlay(OverlayPart::Form(FormPart { item: DialogItem::WorkspaceRows, target: target @ (FormTarget::Option(row) | FormTarget::Grip(row)) }))
                if snap.workspace_manager.as_ref().is_some_and(|view| view.page == Some(layer_ui::ManagerPage::Workspaces) && view.prompt.is_none()) =>
                (C::WorkspaceRow { row: *row as u32 }, matches!(target, FormTarget::Option(_))),
            Part::Overlay(OverlayPart::Form(FormPart { item: DialogItem::Preference(id), .. }))
                if snap.preferences.as_ref().as_ref().is_some_and(|view| view.row_menu(*id).is_some()) => (C::Preference { id: *id }, true),
            _ => return None,
        })
    }
    pub(crate) fn file_drop_target(&self, hits: &SceneHits, scrolls: &[ScrollHitOffset], hit: &ctk::RoutedHit<LocalHit, ComponentKey>, pos: [f32; 2],
    ) -> Option<layer_ui::FileDropTarget> {
        use layer_ui::FileDropTarget as T;
        if hit.owner == ComponentKey::Canvas { return Some(T::Canvas); }
        if hit.owner == ComponentKey::Gallery { return Some(T::Gallery); }
        if hit.owner == ComponentKey::BrushSettings {
            if let Some(Part::Overlay(OverlayPart::Form(FormPart {
                item: DialogItem::Brush(crate::brush_settings::BrushItem::Library(crate::brush_library::LibraryItem::Set(set))),
                ..
            }))) = self.resolve(hit.target)
            {
                return Some(T::BrushLibrary { set: Some(*set) });
            }
            return Some(T::BrushLibrary { set: None });
        }
        match self.resolve(hit.target)? {
            Part::Panel(Panel::Layers, _) => hit_test_layer_row_scrolled(hits, self, hit.target.mount, pos, scrolls)
                .map(|(id, geometry)| T::Layer { id, fraction: ((pos[1] - geometry.row.y) / geometry.row.height.max(1.)).clamp(0., 1.) }),
            Part::Header(HeaderPart::DrawingTab { .. } | HeaderPart::DrawingTabClose { .. } | HeaderPart::DrawingTabCompact { .. }
                | HeaderPart::DragRegion { documents: true }) => Some(T::Tabs),
            _ => None,
        }
    }
    pub(crate) fn contains(&self, hit: LocalHit) -> bool { self.resolve(hit).is_some() }
    fn panel_tip(&self, hit: LocalHit) -> Option<&ctk::TooltipContent> {
        match self.0.get(&hit.mount)?.as_ref() { MountedParts::Panel(_, parts) => parts.hits.tip(hit), _ => None }
    }
    pub(crate) fn holds_tooltip(&self, hit: LocalHit) -> bool {
        match self.0.get(&hit.mount).map(std::sync::Arc::as_ref) {
            Some(MountedParts::Panel(_, parts)) if parts.hits.holds_tip(hit) => true,
            _ => matches!(
                self.resolve(hit),
                Some(Part::Header(
                    HeaderPart::ZenButton
                        | HeaderPart::Item {
                            item: HeaderItem::Settings | HeaderItem::Fullscreen | HeaderItem::Workspaces | HeaderItem::Tool { .. },
                            ..
                        }
                        | HeaderPart::DrawingTabClose { .. }
                ))
                | Some(Part::Overlay(OverlayPart::Form(FormPart {
                    item: DialogItem::Brush(crate::brush_settings::BrushItem::Type),
                    target: FormTarget::Row | FormTarget::Label,
                }) | OverlayPart::Form(FormPart { target: FormTarget::Reason, .. })))
            ),
        }
    }
    fn overlay_tip(&self, hit: LocalHit) -> Option<&ctk::TooltipContent> {
        match self.0.get(&hit.mount)?.as_ref() { MountedParts::Overlay(parts) => parts.tip(hit), _ => None }
    }
    pub(crate) fn scroll_key(&self, hit: LocalHit) -> Option<ScrollAreaKey> {
        match self.resolve(hit)? {
            Part::Panel(_, PanelPart::ScrollArea { key, .. })
            | Part::Overlay(OverlayPart::DialogBody(key)) => Some(*key),
            Part::Workspace(WorkspacePart::ZoomScroll(key)) => Some(key),
            Part::Workspace(WorkspacePart::PhoneDrawerScroll) => Some(crate::panel_ctx::scroll_keys::OverlayScroll::PhoneDrawer.key()),
            Part::PhoneMenu(PhoneMenuPart::Page) => Some(crate::panel_ctx::scroll_keys::OverlayScroll::PhoneMenu.key()),
            Part::Gallery(GalleryPart::Background | GalleryPart::Item(_) | GalleryPart::ItemTitle(_) | GalleryPart::RenameField) => {
                Some(layer_ui_kit::components::gallery::gallery_scroll_key())
            }
            Part::Gallery(GalleryPart::SidebarPanel | GalleryPart::SidebarEntry(_) | GalleryPart::SidebarReconnect(_)) => {
                Some(layer_ui_kit::components::gallery::gallery_sidebar_scroll_key())
            }
            _ => None,
        }
    }
    pub(crate) fn with_header<R>(&self, hit: LocalHit, f: impl FnOnce(&HeaderPart) -> R) -> Option<R> {
        if let Part::Header(part) = self.resolve(hit)? { Some(f(part)) } else { None }
    }
    pub(crate) fn overlay_hit(&self, mount: MountId, part: &OverlayPart) -> Option<LocalHit> {
        match self.0.get(&mount)?.as_ref() { MountedParts::Overlay(parts) => parts.lookup_keyed(mount, &part.part_key()), _ => None }
    }
    pub(crate) fn overlay_find_node(&self, mount: MountId, node: NodeId) -> Option<(LocalHit, &OverlayPart)> {
        match self.0.get(&mount)?.as_ref() {
            MountedParts::Overlay(parts) => parts.find_hit(mount, |part| part.node() == Some(node)),
            _ => None,
        }
    }
    pub(crate) fn with_overlay<R>(&self, hit: LocalHit, f: impl FnOnce(&OverlayPart) -> R) -> Option<R> {
        if let Part::Overlay(part) = self.resolve(hit)? { Some(f(part)) } else { None }
    }
    pub(crate) fn with_panel<R>(&self, hit: LocalHit, f: impl FnOnce(Panel, &PanelPart) -> R) -> Option<R> {
        if let Part::Panel(panel, part) = self.resolve(hit)? { Some(f(panel, part)) } else { None }
    }
    pub(crate) fn panel(&self, hit: LocalHit) -> Option<(Panel, PanelPart)> {
        self.with_panel(hit, |p, part| (p, part.clone()))
    }
    pub(crate) fn mounted_panel(&self, mount: MountId) -> Option<Panel> {
        match self.0.get(&mount)?.as_ref() { MountedParts::Panel(panel, _) => Some(*panel), _ => None }
    }
    pub(crate) fn panel_hit(&self, mount: MountId, key: &PanelPartKey) -> Option<LocalHit> {
        match self.0.get(&mount)?.as_ref() {
            MountedParts::Panel(_, parts) => parts.hits.lookup_keyed(mount, key),
            _ => None,
        }
    }
    pub(crate) fn bar_reset(&self, hit: LocalHit) -> Option<layer_ui::SettingResetBinding> {
        match self.0.get(&hit.mount)?.as_ref() {
            MountedParts::Panel(_, parts) => parts.bar_resets.get(&hit.part_key).copied(),
            _ => None,
        }
    }
    pub(crate) fn bar_reset_for_key(&self, mount: MountId, key: &PanelPartKey) -> Option<layer_ui::SettingResetBinding> {
        match self.0.get(&mount)?.as_ref() {
            MountedParts::Panel(_, parts) => parts.bar_resets.get(&key.token()).copied(),
            _ => None,
        }
    }
    pub(crate) fn panel_for_mount(&self, mount: MountId, hit: LocalHit) -> Option<PanelPart> {
        (hit.mount == mount).then(|| self.panel(hit).map(|(_, p)| p)).flatten()
    }
    pub(crate) fn a11y_binding(&self, mount: MountId, node: NodeId) -> Option<A11yBinding> {
        match self.0.get(&mount)?.as_ref() {
            MountedParts::Panel(_, parts) => parts.a11y.get(&node).cloned(),
            _ => None,
        }
    }
    #[cfg(test)]
    pub(crate) fn a11y_len(&self, mount: MountId) -> usize {
        match self.0.get(&mount).map(Arc::as_ref) {
            Some(MountedParts::Panel(_, parts)) => parts.a11y.len(),
            _ => 0,
        }
    }
    fn describe_hit(&self, hit: LocalHit) -> String {
        match self.resolve(hit) {
            Some(Part::Panel(panel, p)) => format!("{panel:?}::{p:?}"),
            Some(Part::Header(p)) => format!("{p:?}"),
            Some(Part::Phone(p)) => format!("Phone{p:?}"),
            Some(Part::PhoneMenu(p)) => format!("PhoneMenu{p:?}"),
            Some(Part::Workspace(p)) => format!("{p:?}"),
            Some(Part::Bubble(p)) => format!("{p:?}"),
            Some(Part::Overlay(p)) => format!("{p:?}"),
            Some(Part::Gallery(p)) => format!("Gallery{p:?}"),
            None => format!("{hit:?}"),
        }
    }
}

pub(crate) use layer_ui_kit::components::layer_row::LayerA11yKind;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum A11yBinding {
    Action(UiAction),
    PanelButton(LocalHit),
    PanelTextInput(u64),
    HdrIntensity(layer_ui::ColorEditContext),
    Layer { kind: LayerA11yKind, document: u64, layer_id: u64 },
    Numeric { hit: LocalHit, index: u8, input: bool },
}

pub(crate) type ScrollBindings = ctk::ScrollBindings<ctk::RoutedHit<LocalHit, ComponentKey>>;

pub fn hit_test_layer_row_scrolled(
    hits: &SceneHits, parts: &ScenePartTables, mount: MountId, pos: [f32; 2],
    scroll_offsets: &[ScrollHitOffset],
) -> Option<(u64, layer_ui_kit::components::layer_row::LayerRowHitGeometry)> {
    hits.hit_test_scrolled_with(pos, scroll_offsets, |_, _, hit, rect, _| {
        (hit.mount == mount).then(|| {
            parts.with_panel(*hit, |_, part| match part {
                PanelPart::LayerRow { id, geometry, .. } => Some((*id, geometry.at_hit(rect))),
                _ => None,
            }).flatten()
        }).flatten()
    })
}

pub(crate) fn tooltip_for(
    parts: &ScenePartTables, snap: Option<&layer_ui::UiSnapshot>, hit: LocalHit,
    loc: &Localizer, max: bool,
) -> Option<ctk::TooltipContent> {
    let part = parts.resolve(hit)?;
    if let (Part::Panel(panel, panel_part), Some(tip)) = (part, parts.panel_tip(hit))
        && !matches!(panel_part, PanelPart::ToolbarTile { .. })
    {
        let append_shortcut = tip.rows.is_empty()
            && !matches!(panel, Panel::Brushes | Panel::Tools | Panel::BrushSets | Panel::SculptSets);
        return Some(match (panel_part.button_action(), snap) {
            (Some(action), Some(snap)) if append_shortcut =>
                snap.settings.settings.action_tooltip_localized(&tip.text, action, snap.settings.platform, loc).into(),
            _ => tip.clone(),
        });
    }
    if let Part::Overlay(OverlayPart::Form(form)) = part
        && let Some(tip) = snap
            .and_then(|s| s.brush_settings.as_deref())
            .and_then(|view| crate::brush_settings::tooltip_content(view, *form, loc))
    {
        return Some(tip);
    }
    if let Some(tip) = parts.overlay_tip(hit) {
        return Some(tip.clone());
    }
    text_tooltip_for(part, snap, loc, max).map(Into::into)
}

fn text_tooltip_for(part: Part<'_>, snap: Option<&layer_ui::UiSnapshot>, loc: &Localizer, max: bool) -> Option<String> {
    match part {
        Part::Header(hp) => match hp {
            HeaderPart::WindowControl(b) => Some(window_control_labels(loc).label_for(*b, max).to_owned()),
            HeaderPart::WorkspaceOptions => Some(loc.text(MessageId::WORKSPACE_SWITCHER_OPTIONS).to_string()),
            HeaderPart::ZenButton => snap.and_then(|s| s.commands.iter().find(|c| c.id == layer_ui::CommandId::ZenMode)).map(|c| c.tooltip.clone()).or_else(|| Some(loc.text(MessageId::COMMAND_ZEN_MODE).to_string())),
            HeaderPart::Item { item: HeaderItem::Settings, .. } => Some(loc.text(MessageId::WORKSPACE_HEADER_SETTINGS).to_string()),
            HeaderPart::Item { item: HeaderItem::Fullscreen, .. } => Some(loc.text(MessageId::WORKSPACE_HEADER_FULLSCREEN).to_string()),
            HeaderPart::Item { item: HeaderItem::Workspaces, .. } => Some(loc.text(MessageId::WORKSPACE_WORKSPACES).to_string()),
            HeaderPart::Item { id, item: item @ HeaderItem::Tool { .. } } => Some(snap?.header_items.iter().find(|view| view.id == *id)
                .map_or_else(|| item.localized_label(loc), |view| view.disabled_reason.as_deref().unwrap_or(&view.label).to_owned())),
            HeaderPart::DrawingTab { id } => snap
                .and_then(|s| s.document.tabs.iter().find(|t| t.id == *id))
                .map(|t| layer_ui::DocumentTabLabel::tooltip_text(&t.title, &t.location)),
            HeaderPart::DrawingTabClose { id } => snap
                .and_then(|s| s.document.tabs.iter().find(|t| t.id == *id))
                .map(|t| format!("{} {}", loc.text(MessageId::COMMON_CLOSE), t.title)),
            _ => None,
        },
        Part::Workspace(WorkspacePart::GroupGrip { .. } | WorkspacePart::CollapsedColumnGrip { .. })
        | Part::Panel(_, PanelPart::TileGrip { .. }) => Some(loc.text(MessageId::DOCUMENTS_DELIVERY_DRAG_PANEL).to_string()),
        Part::Workspace(WorkspacePart::Divider { .. }) => Some(loc.text(MessageId::DOCUMENTS_DELIVERY_RESIZE_DOCK).to_string()),
        Part::Overlay(part) => match part {
            OverlayPart::CanvasBarAction { action, context, .. } =>
                snap?.canvas_bar_action(*context, action).map(|state| state.tooltip.to_owned()),
            OverlayPart::CanvasBarMenu { id: layer_ui::CanvasBarMenuId::More, .. } => Some(loc.text(MessageId::COMMON_MORE).to_string()),
            OverlayPart::CanvasBarMenu { id, context, .. } => {
                let bar = snap?.canvas_bar.as_ref().as_ref().filter(|bar| bar.context == *context)?;
                bar.items.iter().chain(&bar.completion).filter_map(|item| item.dropdown())
                    .find(|dropdown| dropdown.menu == *id).map(|dropdown| dropdown.tooltip.to_owned())
            }
            OverlayPart::NoticeAction { notice_id, action_id, .. } => snap?.host.notice.as_ref().filter(|n| n.id == *notice_id)?
                .actions.iter().find(|action| action.id == *action_id)?.reason.clone(),
            OverlayPart::Form(form) => crate::brush_settings::tooltip(snap?.brush_settings.as_deref()?, *form, loc),
            _ => None,
        },
        Part::PhoneMenu(PhoneMenuPart::Strip(i)) => snap?.phone_menu.as_deref()
            .and_then(|v| layer_ui_kit::components::header::phone_menu::phone_menu_strip_tooltip(v, i))
            .map(str::to_owned),
        Part::Panel(panel, PanelPart::ToolbarTile { control, tile_id }) => snap?.toolbar_tile(panel, *tile_id, *control)
            .map(|view| view.disabled_reason.as_deref().unwrap_or(&view.tooltip).to_owned()),
        _ => None,
    }
}

pub(crate) fn bubble_face_rect(layout: &LayoutTree, id: u32) -> Option<Rect> {
    layout.hits.find_rect(|hit| layout.parts.bubble(*hit) == Some(BubblePart::Face { id }))
}

pub(crate) fn target_rect(state: &HostState, layout: &LayoutTree, target: TargetQuery) -> Option<Rect> {
    use {HeaderPart as HP, OverlayPart as OP, PanelPart as PP, TargetQuery as Q, WorkspacePart as WP};
    let (h, p) = (&layout.hits, &layout.parts);
    let vp = Rect::from_size(layout.viewport);
    let fh = |f: &dyn Fn(&HP) -> bool| layout.find_header_rect(f);
    let fw = |f: &dyn Fn(&WP) -> bool| h.iter().find_map(|(r, x)| p.workspace(*x).filter(f).map(|_| *r));
    let fp = |f: &dyn Fn(&PP) -> bool| h.iter().find_map(|(r, x)| p.with_panel(*x, |_, b| f(b)).filter(|&ok| ok).map(|_| *r));
    let fo = |f: &dyn Fn(&OP) -> bool| h.iter().find_map(|(r, x)| p.with_overlay(*x, f).filter(|&ok| ok).map(|_| *r));
    let grip = |pan: Panel| {
        let gid = layout.resolved.as_ref()?.groups.iter().find(|g| g.panels.contains(&pan))?.id;
        layout.tabs.strip(gid).map(|tab| tab.grip).or_else(|| fw(&|w| matches!(w, WP::GroupGrip { group, .. } if *group == gid)))
    };
    let menu = |m| fh(&|hp| matches!(hp, HP::MenuButton(x) if *x == m));
    let phone = |part| h.iter().find_map(|(r, x)| (p.phone(*x) == Some(part)).then_some(*r));
    match target {
        Q::WindowControl(b) => fh(&|hp| matches!(hp, HP::WindowControl(x) if *x == b)),
        Q::HeaderDrag => fh(&|hp| matches!(hp, HP::DragRegion { documents: false })),
        Q::CloseConfirm(d) => fo(&|op| matches!(op, OP::CloseConfirmAction { decision, .. } if *decision == d)),
        Q::WorkspaceClose { discard: d } => {
            fo(&|op| matches!(op, OP::WorkspaceCloseRecoveryAction { discard } if *discard == d))
        }
        Q::CommandSearch => fo(&|op| matches!(op, OP::CommandSearchInput)),
        Q::CanvasViewInfo => fw(&|w| matches!(w, WP::CanvasViewInfo)),
        Q::Zen => fh(&|hp| matches!(hp, HP::ZenButton)),
        Q::MainMenu => menu(ApplicationMenu::Primary)
            .or_else(|| menu(ApplicationMenu::File))
            .or_else(|| {
                let id = layout.snapshot.as_deref()?.phone_bar.as_deref()?
                    .tiles.iter().find(|t| t.kind == layer_ui::PhoneTileKind::Menu)?.id;
                phone(PhonePart::Tile(id))
            }),
        Q::Menu(m) => menu(m),
        Q::PopupMenu => state.popups.top_menu().map(|pm| pm.placed_rect(vp)),
        Q::PopupRow(label) => state.popups.top_menu().and_then(|pm| {
            let placed = pm.placed_rect(vp);
            pm.items.iter().find(|item| item.label == label).map(|item| item.rect.translate(placed.x, placed.y))
        }),
        Q::PopupTooltip => state.popups.tooltip().map(|pm| pm.placed_rect(vp)),
        Q::LaunchCover => state.launch.covers().then_some(vp),
        Q::LayerBlend => fp(&|pt| matches!(pt, PP::LayerBlendButton { .. })),
        Q::LayerRenameInput => fp(&|pt| matches!(pt, PP::LayerRenameInput { .. })),
        Q::SizeSlider => fp(&|pt| matches!(
            pt, PP::Slider { id: SliderId::ToolbarSize(_) | SliderId::ToolSetting("size"), .. }
        )),
        Q::OpacitySlider => fp(&|pt| matches!(pt, PP::Slider {
            id: SliderId::ToolbarStrength(_) | SliderId::ToolSetting("opacity" | "flow" | "strength" | "watercolor_strength"), ..
        })),
        Q::LayerOpacitySlider => fp(&|pt| matches!(pt, PP::Slider { id: SliderId::LayerOpacity(_), .. })),
        Q::BrushesList => fp(&|pt| matches!(pt, PP::ScrollArea { key, .. } if *key == scroll_keys::BRUSHES)),
        Q::LayersList => fp(&|pt| matches!(pt, PP::ScrollArea { key, .. } if *key == scroll_keys::LAYERS)),
        Q::ProofDial => fp(&|pt| matches!(pt, PP::ProofDial { .. })),
        Q::ColorWheel => h.iter().find_map(|(r, x)| match p.panel(*x) {
            Some((_, PP::ColorWheelStage { wheel, .. })) => Some(wheel.translate(r.x, r.y)),
            _ => None,
        }),
        Q::ColorHdrArc => fp(&|pt| matches!(pt, PP::ColorWheelStage { hdr_range: Some(_), .. })),
        Q::ColorSlot(slot) => fp(&|pt| matches!(
            pt, PP::CircleAction { action: UiAction::Color { action: ColorAction::Select { slot: s } }, .. } if *s == slot
        )),
        Q::ColorSwap => fp(&|pt| matches!(
            pt, PP::CircleAction { action: UiAction::Color { action: ColorAction::Swap }, .. }
        )),
        Q::NavigatorOverview => fp(&|pt| matches!(pt, PP::NavigatorOverview)),
        Q::LayerRow(id) => fp(&|pt| matches!(pt, PP::LayerRow { id: r, .. } if *r == id)),
        Q::RightColumnEdge => {
            let work = layout.resolved.as_ref()?.work_area;
            let mid = work.x + work.width * 0.5;
            h.iter().filter_map(|(r, hit)| (r.x > mid && matches!(p.workspace(*hit),
                Some(WP::Divider { band: true, axis: Axis::Horizontal, .. }))).then_some(*r))
                .min_by(|a, b| a.x.total_cmp(&b.x))
        }
        Q::Drawer => h.iter().find_map(|(r, x)| matches!(p.workspace(*x), Some(WorkspacePart::DrawerBody { .. })).then_some(*r)),
        Q::DrawerGrip(pan) => {
            let drawers = &layout.snapshot.as_deref()?.customization.column_drawers;
            fw(&|w| matches!(w, WP::GroupGrip { group, panel, .. } if *panel == pan && drawers.iter()
                .any(|d| matches!(d.anchor, DrawerAnchor::Column { group: g, .. } if g == *group))))
        }
        Q::GroupGrip(pan) => grip(pan),
        Q::Grip(pan) => fw(&|w| matches!(w, WP::PanelTab { panel, .. } if *panel == pan)).or_else(|| grip(pan)),
        Q::Tab(pan) => fw(&|w| matches!(w, WP::PanelTab { panel, .. } if *panel == pan)),
        Q::Collapsed(pan) => fw(&|w| matches!(w, WP::CollapsedColumnIcon { panel, .. } if *panel == pan)),
        Q::Bubble(id) => bubble_face_rect(layout, id),
        Q::HeaderTool(tool) => h.iter().find_map(|(r, x)| matches!(p.header(*x),
            Some(HeaderPart::Item { item: HeaderItem::Tool { control }, .. }) if control == tool).then_some(*r)),
        Q::GalleryNew => h.iter().find_map(|(r, x)| matches!(p.gallery(*x), Some(GalleryPart::NewDrawing)).then_some(*r)),
        Q::GalleryImport => h.iter().find_map(|(r, x)| matches!(p.gallery(*x), Some(GalleryPart::Import)).then_some(*r)),
        Q::GallerySelect => h.iter().find_map(|(r, x)| matches!(p.gallery(*x), Some(GalleryPart::SelectToggle)).then_some(*r)),
        Q::GalleryBack => h.iter().find_map(|(r, x)| matches!(p.gallery(*x), Some(GalleryPart::Back)).then_some(*r)),
        Q::GalleryItem(index) => {
            let gallery = &layout.snapshot.as_deref()?.gallery;
            let id = layer_ui_kit::components::gallery::GalleryCardId::for_actionable_item(gallery, gallery.items.get(index)?)?;
            h.iter().find_map(|(r, x)| (p.gallery(*x) == Some(GalleryPart::Item(id))).then_some(*r))
        }
        Q::GalleryRenameField => h.iter().find_map(|(r, x)| (p.gallery(*x) == Some(GalleryPart::RenameField)).then_some(*r)),
    }
}

pub(crate) fn hit_probe(
    layout: &LayoutTree, points: &[[f32; 2]], scrolls: &[ScrollHitOffset],
) -> Vec<Option<String>> {
    points.iter().map(|&pos| {
        layout.hits.hit_test_owned_scrolled(pos, scrolls).map(|(_, owner, hit, r)| {
            format!("{owner:?} {} {:?}", layout.parts.describe_hit(*hit), r.to_array())
        })
    }).collect()
}
