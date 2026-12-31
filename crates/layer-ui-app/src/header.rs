use accesskit::{Action, ActionRequest};
use ctk::{Interaction, LocalHit, MouseButton, PointerEvent, PointerPhase, PointerSource,
    Update, button_pointer_update};
use ctk::{TiledEdges, WindowCapabilities, WindowChromeState};
use ctk_scene::Rect;
use layer_ui::{ApplicationMenu, CommandId, DrawerAnchor, HeaderAction, HeaderDragSource, HeaderGeometry, HeaderItem, Localizer, UiAction, UiSnapshot, WorkspaceCommand};
use layer_ui_kit::components::header::{HeaderModel, DocumentTabDragState, DocumentTabDragStep, DocumentTabDropOutcome};
use layer_ui_kit::components::header::editor::{HeaderEditDrag, HeaderEditStart};
use layer_ui_kit::components::header::mounted::{self, HeaderContent, HeaderPaintBounds, HeaderPaintFrame, part_node};
pub use layer_ui_kit::components::header::mounted::{HeaderPart, window_control_probes};
use crate::{
    hit::ComponentKey,
    host::{CapyEventCtx, HostState},
    panels::{AppIntent, SessionCommand}, popup::{AppPopupKey, MenuSource},
    retained::CapyPaintCtx,
    scene::BuildInputs,
};

fn header_model<'a>(
    layout: &'a layer_ui::snapshot::LayoutSnapshot, settings: &'a layer_ui::snapshot::SettingsSnapshot,
    tabs: &'a [layer_ui::DocumentTab], editing: bool, has_options: bool,
) -> HeaderModel<'a> {
    HeaderModel {
        header: &layout.workspace.layout.header, insets: layout.workspace.layout.titlebar_insets,
        loc: &settings.localization, platform: settings.platform, tabs, workspaces: &layout.workspace_switcher,
        fullscreen: layout.fullscreen, gallery_available: layout.gallery_available, editing, has_options,
    }
}

pub(crate) fn resolve_header_geometry_with_order(
    snap: &UiSnapshot, width: f32, chrome: WindowChromeState, metrics: &layer_ui_kit::CapyMetrics,
    status: Option<&layer_ui_kit::components::header::SystemStatus>, order: ctk::WindowControlOrder,
) -> HeaderGeometry {
    header_model(&snap.layout, &snap.settings, &snap.document.tabs, snap.customization.header_editing,
        snap.workspace_switcher_options.is_some()).resolve(width, chrome, metrics, status, order)
}

pub(crate) fn resolve_header_geometry(snap: &UiSnapshot, width: f32) -> HeaderGeometry {
    let chrome = WindowChromeState::from_flags(false, snap.layout.fullscreen, TiledEdges::default(), WindowCapabilities::default());
    resolve_header_geometry_with_order(snap, width, chrome, &layer_ui_kit::CAPY_METRICS, None, ctk::WindowControlOrder::default())
}

fn header_popup(snap: &UiSnapshot, geom: Option<&HeaderGeometry>, part: &HeaderPart) -> Option<MenuSource> {
    use HeaderPart as P;
    let key = match part {
        P::MenuButton(menu) => AppPopupKey::Application(*menu),
        P::WorkspaceCompact => AppPopupKey::WorkspaceSwitcher,
        P::WorkspaceOptions => AppPopupKey::WorkspaceOptions,
        P::DrawingTabCompact { .. } => AppPopupKey::DrawingSelector,
        P::Overflow { zone } => return Some(MenuSource::Frozen(AppPopupKey::HeaderOverflow { zone: *zone }, snap.header_overflow_menu(geom?, *zone)?.into())),
        _ => return None,
    };
    Some(MenuSource::Published(key))
}

fn control_enabled(snap: &UiSnapshot, p: &HeaderPart) -> bool {
    match p {
        HeaderPart::WorkspaceSwitch { .. } | HeaderPart::WorkspaceCompact | HeaderPart::WorkspaceOptions => snap.layout.workspace_ready,
        HeaderPart::Item { id, item } => {
            let (_, enabled, _, _, variants) = header_tool_state(snap, *id, *item, None);
            enabled || variants
        }
        _ => true,
    }
}
fn editor_action(snap: &UiSnapshot, p: &HeaderPart) -> Option<HeaderAction> {
    Some(match p {
        HeaderPart::EditorSize(size) => HeaderAction::SetSize { size: *size },
        HeaderPart::EditorCanvasInfo => HeaderAction::CanvasInfo { visible: !snap.layout.workspace.layout.canvas_info.visible },
        HeaderPart::EditorCancel => HeaderAction::Cancel,
        HeaderPart::EditorDone => HeaderAction::Edit { editing: false },
        _ => return None,
    })
}
fn control_intent(ctx: &CapyEventCtx<'_>, p: &HeaderPart, hit: LocalHit, anchor: Rect) -> Option<AppIntent> {
    use HeaderPart as P;
    let snap = ctx.snapshot()?;
    if snap.customization.header_editing && matches!(p, P::Item { .. } | P::EditorChip(_)) { return None; }
    if let Some(action) = editor_action(snap, p) { return Some(AppIntent::from(action.action())); }
    if !control_enabled(snap, p) { return None; }
    let opener = (hit.mount, Some(part_node(p)));
    if let P::Item { id, item: HeaderItem::Tool { .. } } = p && snap.header_items.iter().any(|item| item.id == *id && item.menu) {
        return crate::popup::tool_menu(snap, DrawerAnchor::Header { id: *id }, anchor, opener);
    }
    if let Some(menu) = header_popup(snap, ctx.hit_layout().header_geometry.as_deref(), p) {
        return Some(menu.open(anchor, Some(opener)));
    }
    Some(match p {
        P::DrawingTab { id } => AppIntent::Session(SessionCommand::SelectDrawingTab(id.clone())),
        P::DrawingTabClose { id } => AppIntent::Session(SessionCommand::CloseDrawingTab(id.clone())),
        P::WorkspaceSwitch { id } => AppIntent::from(UiAction::WorkspaceManager {
            command: WorkspaceCommand::Switch { id: id.clone() },
        }),
        P::Item { id, item } => {
            let raw = item.activation(*id)?;
            AppIntent::from(if matches!(raw, UiAction::ActivateHeaderItem { .. }) {
                let source = ctx.snapshot()?.controls.find_action(layer_ui::ControlSurface::WorkspaceTiles, &raw)?;
                if !ctx.ref_is_live(source) { return None; }
                layer_ui::ControlInput::activate(source, raw)
            } else { raw })
        }
        P::ZenButton => AppIntent::from(UiAction::Invoke { command: CommandId::ZenMode }),
        _ => return None,
    })
}

fn header_tool_state(
    snap: &UiSnapshot, id: u32, item: HeaderItem, open_menu: Option<ApplicationMenu>,
) -> (&'static str, bool, bool, bool, bool) {
    mounted::header_tool_state(item, snap.header_items.iter().find(|v| v.id == id), snap.layout.fullscreen,
        snap.settings.settings_open, snap.customization.drawer.as_ref().is_some_and(|d| d.anchor == DrawerAnchor::Header { id }), open_menu)
}

enum HeaderPress {
    Edit(Box<HeaderEditDrag>),
    Tab(Box<DocumentTabDragState>),
    MiddleClose(String),
    Zen,
    Pull,
}

#[derive(Default)]
pub(crate) struct HeaderComponent {
    press: Option<(PointerSource, HeaderPress)>,
    pub(crate) painted: HeaderPaintBounds,
    slide_active: bool,
}
impl HeaderComponent {
    fn tab_drag(&self) -> Option<&DocumentTabDragState> {
        match self.press.as_ref() {
            Some((_, HeaderPress::Tab(drag))) => Some(drag),
            _ => None,
        }
    }
    pub(crate) fn has_active_slide(&self) -> bool { self.slide_active }
    fn edit_drag(&self) -> Option<&HeaderEditDrag> {
        match self.press.as_ref() {
            Some((_, HeaderPress::Edit(drag))) => Some(drag),
            _ => None,
        }
    }
    pub(crate) fn has_tab_drag(&self) -> bool { self.tab_drag().is_some() || self.edit_drag().is_some() }

    pub(crate) fn build(&mut self, inputs: &mut BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>) {
        if self.edit_drag().is_some_and(|drag| drag.is_confirmed(inputs.read(|ctx| ctx.frame().snapshot.map_or(0, |s| s.acked_action_seq)))) {
            self.press = None;
        }
        (self.painted, self.slide_active) = self.paint(inputs, out);
    }

    pub(crate) fn paint(&self, inputs: &mut BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>) -> (HeaderPaintBounds, bool) {
        let Some(mount) = out.mount_id(&ComponentKey::Header) else { return (HeaderPaintBounds::default(), false) };
        let layout = inputs.read_shared(|ctx| ctx.frame().snapshot.map(|s| s.layout.clone()));
        let settings = inputs.read_shared(|ctx| ctx.frame().snapshot.map(|s| s.settings.clone()));
        let geometry = inputs.read_ref(|ctx| ctx.frame().header_geometry);
        let f = HeaderPaintFrame {
            want_inventory: inputs.read(|ctx| ctx.frame().want_inventory),
            theme: inputs.read(|ctx| ctx.frame().theme),
            viewport: inputs.read(|ctx| ctx.frame().viewport),
            chrome: inputs.read(|ctx| ctx.frame().chrome),
            window_control_order: inputs.read(|ctx| ctx.frame().window_control_order),
            system_status: inputs.read(|ctx| ctx.frame().system_status.clone()),
            zen_effect: inputs.read(|ctx| ctx.frame().zen_effect),
        };
        let drag = self.tab_drag();
        let now_ns = drag.map_or(0, |_| inputs.read(|ctx| ctx.frame().now_ns));
        let mut tabs = inputs.read_ref(|ctx| ctx.frame().snapshot.map(|s| &s.document.tabs)).unwrap_or_default();
        if let Some(opening) = inputs.read(|ctx| ctx.frame().snapshot.and_then(|s| s.document.opening_tab.clone())) {
            for tab in &mut tabs { tab.active = tab.id == opening; }
        }
        let tools = inputs.read(|ctx| ctx.frame().snapshot.map(|s| s.header_items.clone()).unwrap_or_default());
        let header_offers = inputs.read_ref(|ctx| ctx.frame().snapshot.and_then(|s| s.controls.surface(layer_ui::ControlSurface::WorkspaceTiles)));
        let color_pair = if tools.iter().any(|v| v.resolved_control == Some(layer_ui::ToolbarControl::Color)) {
            inputs.read(|ctx| {
                let frame = ctx.frame();
                frame.snapshot.map(|s| crate::panels::color::color_pair(s, frame.optimistic_sdr))
            })
        } else { None };
        let content = layout.as_deref().zip(settings.as_deref()).zip(geometry.as_ref()).map(|((layout, settings), geometry)| HeaderContent {
            drag: drag.map(|d| (d, now_ns)),
            edit_drag: self.edit_drag(),
            canvas_info: layout.workspace.layout.canvas_info.visible,
            model: header_model(layout, settings, &tabs,
                inputs.read(|ctx| ctx.frame().snapshot.is_some_and(|s| s.customization.header_editing)),
                inputs.read(|ctx| ctx.frame().snapshot.is_some_and(|s| s.workspace_switcher_options.is_some()))),
            geometry, tools: &tools, header_offers: header_offers.as_ref(), color_pair, active_workspace: layout.workspace_id.as_deref(), workspace_ready: layout.workspace_ready,
            workspace_fallback: if layout.workspace.layout.panel_group(layer_ui::Panel::Histogram).is_some() { layer_ui::MessageId::WORKSPACE_BUILTIN_PHOTOGRAPHER }
                else if layout.workspace.layout.panel_group(layer_ui::Panel::Navigator).is_some() { layer_ui::MessageId::WORKSPACE_BUILTIN_ILLUSTRATOR }
                else { layer_ui::MessageId::WORKSPACE_BUILTIN_PAINTER },
            zen_icon: settings.settings.zen_icon.icon(), zen_mode: layout.workspace.zen_mode, settings_open: settings.settings_open,
            fixed_settings: layout.workspace.layout.fixed_settings(),
            zen_hidden: inputs.read(|ctx| ctx.frame().zen_hidden),
            drawer: inputs.read(|ctx| ctx.frame().drawers.iter().find_map(|d| match d.anchor { DrawerAnchor::Header { id } => Some((id, d.source()?)), _ => None })),
            open_menu: inputs.read(|ctx| match ctx.state().popups.open_menu_key() { Some(AppPopupKey::Application(menu)) => Some(*menu), _ => None }),
            unsaved_mark: inputs.read(|ctx| {
                let (snap, geometry) = ctx.frame().snapshot.zip(ctx.frame().header_geometry)?;
                let threshold = ctx.frame().theme.metrics.header_compact_menu_threshold;
                snap.unsaved_mark(&geometry.items, Some(geometry.menu_presentation(&snap.layout.workspace.layout.header, threshold)))
            }),
        });
        let (parts, painted) = mounted::mount_header(out, ComponentKey::Header, mount, &f, content);
        inputs.publish((mount, parts), |ctx, (mount, parts)| ctx.state().parts_builder.publish(mount, crate::targets::MountedParts::Header(parts)));
        (painted, drag.is_some_and(|d| d.slide_active_at(now_ns)))
    }
    pub(crate) fn handle_pointer(
        &mut self, ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, hit_rect: Rect,
        event: &PointerEvent, interaction: Interaction,
    ) -> Update<AppIntent> {
        use HeaderPart as P;
        let part = hit.and_then(|h| ctx.parts().header(h));
        let (down, hovered) = (event.phase == PointerPhase::Down, interaction.contains(Interaction::HOVER));
        if let Some(u) = self.handle_edit_drag(ctx, part.as_ref(), event, hit_rect) { return u; }
        if let Some(u) = self.handle_press(ctx.state(), part.as_ref(), event, hovered) { return u; }
        if let Some(u) = self.pull_tool(ctx, part.as_ref(), event) { return u; }
        if let (Some(p), Some(hit)) = (part.as_ref(), hit)
            && !matches!(p, P::WindowControl(_) | P::DragRegion { .. })
        {
            if down && !ctx.snapshot().is_some_and(|snap| control_enabled(snap, p)) { return Update::consumed(); }
            let rect = if hit_rect.is_empty() { ctx.hit_layout().find_header_rect(|part| part == p).unwrap_or(hit_rect) } else { hit_rect };
            if matches!(p, P::MenuButton(_) | P::Overflow { .. } | P::WorkspaceCompact | P::WorkspaceOptions) {
                return if down { control_intent(ctx, p, hit, rect).map_or_else(Update::consumed, Update::intent) } else { Update::consumed() };
            }
            return button_pointer_update(event, || {
                let snap = ctx.snapshot_arc().filter(|snap| !snap.customization.header_editing);
                let (declared, fallback) = match p {
                    P::Item { id, .. } => {
                        let raw = UiAction::ActivateHeaderItem { id: *id };
                        let fb = snap.as_deref()
                            .and_then(|s| s.controls.find_action(layer_ui::ControlSurface::WorkspaceTiles, &raw))
                            .map(|source| layer_ui::ControlInput::Activate { source, action: Box::new(raw) });
                        let dc = snap.as_deref().and_then(|snap| snap.header_items.iter().find(|item| item.id == *id)?.double_click.as_ref())
                            .map(|action| (DrawerAnchor::Header { id: *id }, action));
                        (dc, fb)
                    }
                    _ => (None, None),
                };
                ctx.tool_click(layer_ui::ControlSurface::WorkspaceTiles, declared, fallback, event).unwrap_or_else(|| control_intent(ctx, p, hit, rect).map_or_else(Update::consumed, Update::intent))
            });
        }
        let is_drag = down && matches!(&part, Some(P::DragRegion { .. }));
        let control = match part { Some(P::WindowControl(b)) => Some(b), _ => None };
        ctx.state_mut().window_chrome
            .handle_pointer(is_drag, control, event, interaction)
            .unwrap_or_else(|| if down { Update::ignored() } else { Update::ignored().with_release() })
    }

    fn pull_tool(&mut self, ctx: &mut CapyEventCtx<'_>, part: Option<&HeaderPart>, event: &PointerEvent) -> Option<Update<AppIntent>> {
        use ctk::PullStep as S;
        if event.phase == PointerPhase::Down {
            if event.is_double_click() {
                if self.press.as_ref().is_some_and(|(src, _)| *src == event.source) {
                    self.press = None;
                }
                return None;
            }
            if self.press.as_ref().is_some_and(|(src, _)| event.yields_to(*src)) {
                return None;
            }
            let editing = ctx.state().snapshot.as_deref().is_none_or(|snap| snap.customization.header_editing);
            let quick_menu_open = ctx.state().snapshot.as_deref().is_some_and(|snap| snap.customization.quick_menu.is_some());
            let header = ctx.layout().resolved.as_ref().map(|resolved| {
                if quick_menu_open {
                    Rect::ZERO
                } else {
                    Rect::new(0., 0., event.viewport[0], resolved.work_area.y)
                }
            });
            if let (Some(HeaderPart::Item { id, item: HeaderItem::Tool { control } }), Some(header), false) = (part, header, editing)
                && layer_ui::BubbleSource::for_control(*control).is_some()
            {
                ctx.state_mut().bubbles.interaction.press_pull(layer_ui::BubbleGrab::Header { id: *id }, event, header);
                self.press = Some((event.source, HeaderPress::Pull));
            }
            return None;
        }
        if !matches!(self.press, Some((src, HeaderPress::Pull)) if src == event.source) { return None; }
        let layout = ctx.layout_arc();
        let (step, update) = crate::bubbles::BubblesController::track_pull_in(ctx.state_mut(), &layout, event);
        if matches!(step, S::Clicked | S::Released | S::Cancelled) { self.press = None; }
        (step != S::Clicked).then_some(update)
    }

    fn handle_edit_drag(
        &mut self, ctx: &mut CapyEventCtx<'_>, part: Option<&HeaderPart>, event: &PointerEvent, grab: Rect,
    ) -> Option<Update<AppIntent>> {
        if ctk::Pickup::Immediate.lifts(event) {
            if self.press.as_ref().is_some_and(|(src, _)| event.yields_to(*src)) { return None; }
            let source = match part? {
                HeaderPart::Item { id, .. } => HeaderDragSource::Item(*id),
                HeaderPart::EditorChip(source) => *source,
                _ => return None,
            };
            let s = ctx.state();
            let snap = s.snapshot.as_deref().filter(|snap| snap.customization.header_editing)?;
            let model = header_model(&snap.layout, &snap.settings, &snap.document.tabs, true, snap.workspace_switcher_options.is_some());
            let theme = s.frame_theme(None);
            let drag = HeaderEditDrag::begin(HeaderEditStart {
                model: &model, geometry: ctx.layout().header_geometry.as_deref()?, width: event.viewport[0],
                chrome: s.window_chrome.chrome(), metrics: &theme.metrics, status: Some(&s.system_status), order: s.window_control_order,
            }, source, event, grab)?;
            self.press = Some((event.source, HeaderPress::Edit(Box::new(drag))));
            ctx.state_mut().shell.set_capture_cursor(Some(ctk_scene::CursorIcon::Grabbing));
            return Some(Update::consumed().with_capture().with_rebuild());
        }
        let Some((_, HeaderPress::Edit(drag))) = self.press.as_mut().filter(|(src, _)| event.phase != PointerPhase::Down && *src == event.source) else { return None };
        if drag.is_dropped() { return None; }
        let current = ctx.state().snapshot.as_deref().is_some_and(|snap| snap.customization.header_editing && drag.is_current(
            &header_model(&snap.layout, &snap.settings, &snap.document.tabs, true, snap.workspace_switcher_options.is_some())));
        if !current {
            self.press = None;
            return Some(Update::consumed().with_release().with_rebuild());
        }
        let state = ctx.state_mut();
        Some(drag.track(event, || state.shell.next_action_seq()).map(|action| AppIntent::from(action.action())))
    }

    fn handle_press(
        &mut self, state: &HostState, part: Option<&HeaderPart>, event: &PointerEvent, hovered: bool,
    ) -> Option<Update<AppIntent>> {
        match event.phase {
            PointerPhase::Down => {
                let next = match part? {
                    HeaderPart::DrawingTab { id } if matches!(event.source, PointerSource::Mouse { button: MouseButton::Middle }) =>
                        HeaderPress::MiddleClose(id.clone()),
                    HeaderPart::DrawingTab { id } => {
                        let tabs = &state.snapshot.as_deref()?.document.tabs;
                        let drag = DocumentTabDragState::begin_for_tabs(id, tabs, event.pos, self.painted.tab_strip, self.painted.tab_gap)?;
                        HeaderPress::Tab(Box::new(drag))
                    }
                    HeaderPart::ZenButton => HeaderPress::Zen,
                    _ => return None,
                };
                if self.press.as_ref().is_some_and(|(src, _)| event.yields_to(*src)) {
                    return Some(Update::consumed());
                }
                self.press = Some((event.source, next));
                Some(Update::consumed().with_capture())
            }
            PointerPhase::Move => match self.press.as_mut().filter(|(src, _)| *src == event.source)? {
                (_, HeaderPress::Tab(drag)) => match drag.pointer_move(event) {
                    DocumentTabDragStep::Updated => Some(Update::consumed().with_rebuild()),
                    DocumentTabDragStep::Pending => Some(Update::consumed()),
                },
                (_, HeaderPress::Zen | HeaderPress::MiddleClose(_)) => Some(Update::consumed()),
                (_, HeaderPress::Edit(_) | HeaderPress::Pull) => None,
            },
            PointerPhase::Up => {
                if !self.press.as_ref().is_some_and(|(src, _)| *src == event.source) { return None; }
                let (src, press) = self.press.take()?;
                let intent = match press {
                    press @ (HeaderPress::Edit(_) | HeaderPress::Pull) => { self.press = Some((src, press)); return None }
                    HeaderPress::MiddleClose(id) => hovered.then_some(AppIntent::Session(SessionCommand::CloseDrawingTab(id))),
                    HeaderPress::Zen => hovered.then_some(AppIntent::from(UiAction::Invoke { command: CommandId::ZenMode })),
                    HeaderPress::Tab(drag) => {
                        let tabs = state.snapshot.as_deref().map_or(&[][..], |s| s.document.tabs.as_slice());
                        match drag.finish(hovered, tabs) {
                            DocumentTabDropOutcome::Reorder { id, before_id } => Some(AppIntent::Session(SessionCommand::ReorderDrawingTab { id, before_id })),
                            DocumentTabDropOutcome::Select { id } => Some(AppIntent::Session(SessionCommand::SelectDrawingTab(id))),
                            DocumentTabDropOutcome::Cancel => None,
                        }
                    }
                };
                Some(intent.map_or_else(|| Update::consumed().with_release(), |intent| Update::intent(intent).with_release()))
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                if !self.press.as_ref().is_some_and(|(src, press)| *src == event.source && !matches!(press, HeaderPress::Pull)) {
                    return None;
                }
                self.press.take().map(|_| Update::consumed().with_release())
            }
        }
    }

}

pub(crate) fn window_title(snap: Option<&UiSnapshot>, loc: &Localizer) -> String {
    let app = layer_ui::bootstrap_view(loc).app_name;
    let Some(snap) = snap else { return app.to_string() };
    layer_ui::format_window_title(&snap.document.tabs, snap.document.document_file.modified, app)
}
pub(crate) fn accessibility_action(ctx: &mut CapyEventCtx<'_>, req: &ActionRequest) -> Option<Update<AppIntent>> {
    if req.action != Action::Click { return None; }
    let node = req.target_node;
    if let Some((rect, hit, part)) = ctx.hits().iter().find_map(|(r, h)| {
        let p = ctx.parts().header(*h)?;
        (part_node(&p) == node).then_some((*r, *h, p))
    }) {
        return Some(match part {
            HeaderPart::WindowControl(button) => Update::consumed().with_window_command(button.command()),
            _ => control_intent(ctx, &part, hit, rect).map_or_else(Update::ignored, Update::intent),
        });
    }
    let snap = ctx.snapshot()?;
    let [tab] = snap.document.tabs.as_slice() else { return None };
    (crate::a11y::drawing_tab_node_id(&tab.id) == node)
        .then(|| Update::intent(AppIntent::Session(SessionCommand::SelectDrawingTab(tab.id.clone()))))
}

#[cfg(test)]
mod tests {
    use crate::tests::OutcomeActions;
    use ctk::{WindowControlButton, a11y::ak_rect};
    use ctk_scene::CursorIcon;
    use layer_ui_kit::bounds_to_rect;
    use layer_ui::{Battery, HeaderSize, MessageId};
    use crate::a11y::{WINDOW_MINIMIZE_NODE_ID, WINDOW_MAXIMIZE_NODE_ID, WINDOW_CLOSE_NODE_ID};
    use super::*;
    use layer_ui_kit::components::header::mounted::menu_node_id;
    use layer_ui::ToolbarControl;
    use std::sync::Arc;
    use layer_ui_kit::components::header::SystemStatus;
    use layer_ui_kit::CAPY_METRICS;
    use crate::TargetQuery;
    use crate::host::{AppOutputOp, WorkspaceHost};
    use ctk::{PressAuthority, PressGrant, WindowCommand};
    use ctk_scene::DrawCmd;
    use layer_ui::{
        DocumentTab, HeaderZone, Platform, UiSession, ZenIcon,
    };

    use crate::tests::{DummyRenderer, snapshot_of, test_session_for_viewport, unsaved_dot};

    fn make_session() -> UiSession<DummyRenderer> { test_session_for_viewport(Platform::Gtk, [1400, 800]) }
    fn make_host_with_tabs(tab_count: usize) -> (WorkspaceHost, Arc<UiSnapshot>) {
        let mut session = make_session();
        let mut snap = snapshot_of(&mut session);
        if tab_count > 1 {
            let doc = Arc::make_mut(&mut snap.document);
            doc.tabs = (1..=tab_count).map(|i| DocumentTab {
                id: format!("tab-{i}"), title: format!("Drawing {i}"), active: i == 1, modified: i == 1, location: format!("file:///study-{i}.capy"), width: 1024, height: 768,
            }).collect();
            doc.document_file.modified = true;
        }
        let snap = Arc::new(snap);
        let mut host = WorkspaceHost::new();
        host.update_snapshot(Arc::clone(&snap), 0);
        let _ = host.build_scene([1400.0, 800.0], 1.0, Some(true), 1_000);
        (host, snap)
    }
    fn grant(serial: u32) -> PressGrant {
        PressGrant::from_native_boundary(PressAuthority::new(1, u64::from(serial)).with_native_serial(0, serial))
    }

    #[test]
    fn native_decoration_order_moves_the_real_controls_and_retires_hidden_at_nodes() {
        let (mut host, _) = make_host_with_tabs(1);
        let set_order = |host: &mut WorkspaceHost, layout: &str, now| {
            let order = ctk::WindowControlOrder::from_decoration_layout(layout).unwrap();
            assert!(host.set_window_control_order(order));
            host.build_scene([1400.0, 800.0], 1.0, Some(true), now)
        };
        for (now, layout, left) in [(2_000, "close:", true), (3_000, ":close", false)] {
            let built = set_order(&mut host, layout, now);
            let close = host.target_rect(TargetQuery::WindowControl(WindowControlButton::Close)).unwrap();
            assert!((close.x < 100.0) == left);
            assert!(host.target_rect(TargetQuery::WindowControl(WindowControlButton::Minimize)).is_none());
            assert!(host.target_rect(TargetQuery::WindowControl(WindowControlButton::Maximize)).is_none());
            assert!(built.scene.display_list.commands.iter().any(|cmd| matches!(cmd, DrawCmd::Icon { icon, rect, .. }
                if icon.as_str() == "window-close" && close.contains([rect.x + rect.width * 0.5, rect.y + rect.height * 0.5]))));
            let tree = host.build_accessibility_tree();
            let close_node = tree.nodes.iter().find(|(id, _)| *id == WINDOW_CLOSE_NODE_ID).unwrap();
            assert_eq!(close_node.1.bounds(), Some(ak_rect(close)));
            assert!(!tree.nodes.iter().any(|(id, _)| *id == WINDOW_MINIMIZE_NODE_ID || *id == WINDOW_MAXIMIZE_NODE_ID));
            let zen = host.target_rect(TargetQuery::Zen).unwrap();
            if left { assert!(zen.x >= close.max_x()); }
        }
        let built = set_order(&mut host, ":", 4_000);
        assert!(WindowControlButton::ALL.iter().all(|button| host.target_rect(TargetQuery::WindowControl(*button)).is_none()));
        assert!(!built.scene.display_list.commands.iter().any(|cmd| matches!(cmd, DrawCmd::Icon { icon, .. } if icon.as_str().starts_with("window-"))));
        let tree = host.build_accessibility_tree();
        assert!(!tree.nodes.iter().any(|(id, _)| [WINDOW_MINIMIZE_NODE_ID, WINDOW_MAXIMIZE_NODE_ID, WINDOW_CLOSE_NODE_ID].contains(id)));
        let stale = host.apply_accessibility_action(ActionRequest {
            action: Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: WINDOW_CLOSE_NODE_ID, data: None,
        }, 5_000);
        assert!(!stale.ops.iter().any(|op| matches!(op, AppOutputOp::WindowCommand(WindowCommand::Close))));
    }

    #[test]
    fn clock_and_battery_show_in_full_screen_paint_and_photo_wherever_the_host_reports_them() {
        use layer_ui::WorkspacePreset;
        let full = SystemStatus { clock_text: Some("09:41".into()), battery: Some(Battery { percent: 76, charging: false, low: false }) };
        let clock_only = SystemStatus { battery: None, ..full.clone() };
        let platforms = [Platform::Gtk, Platform::Windows, Platform::Mac, Platform::Web, Platform::WebApple, Platform::Ios, Platform::Android];
        for (platform, preset, width) in platforms.into_iter()
            .flat_map(|p| WorkspacePreset::ALL.map(|w| (p, w)))
            .flat_map(|(p, w)| [1024u32, 1180, 1366, 1600, 2560].map(|width| (p, w, width))) {
            let mut session = crate::tests::test_session_with_preset(platform, [width, 900], preset);
            let base = snapshot_of(&mut session);
            let mut host = WorkspaceHost::new();
            for (size, fullscreen, status) in HeaderSize::ALL.into_iter()
                .flat_map(|size| [false, true].map(|fs| (size, fs)))
                .flat_map(|(size, fs)| [&full, &clock_only].map(|st| (size, fs, st))) {
                let case = format!("{platform:?} {} {width}px {size:?} full screen {fullscreen} battery {}", preset.name(), status.battery.is_some());
                let mut snap = base.clone();
                Arc::make_mut(&mut snap.layout).workspace.layout.header.size = size;
                let snap = Arc::new(snap);
                let chrome = WindowChromeState::from_flags(false, fullscreen, TiledEdges::default(), WindowCapabilities::default());
                let in_bar = |item: HeaderItem| snap.layout.workspace.layout.header.projected_for(platform).entries().find(|e| e.item == item).map(|e| e.id);
                let expected = |item: HeaderItem| fullscreen && preset != WorkspacePreset::Painter
                    && (item == HeaderItem::Clock || status.battery.is_some());
                let geometry = resolve_header_geometry_with_order(&snap, width as f32, chrome, &CAPY_METRICS, Some(status), Default::default());
                host.update_snapshot(Arc::clone(&snap), 0);
                host.set_window_chrome(chrome);
                host.set_system_status(status.clone());
                assert_eq!(host.system_status_visible(), fullscreen && preset != WorkspacePreset::Painter, "sampling, {case}");
                let built = host.build_scene([width as f32, 900.0], 1.0, Some(true), 1_000);
                let commands = &built.scene.display_list.commands;
                let clock = commands.iter().any(|c| matches!(c, DrawCmd::TextRun(r) if r.text.as_ref() == "09:41" && r.tabular_nums));
                let battery = commands.iter().any(|c| matches!(c, DrawCmd::Icon { icon, .. } if icon.as_str() == "battery-ring"));
                for (item, painted) in [(HeaderItem::Clock, clock), (HeaderItem::Battery, battery)] {
                    let placed = in_bar(item).is_some_and(|id| geometry.items.iter().any(|i| i.id == id));
                    assert_eq!(placed, expected(item), "{item:?} placed, {case}");
                    assert_eq!(painted, expected(item), "{item:?} painted, {case}");
                }
            }
        }
    }

    #[test]
    fn full_screen_clock_and_battery_bounds_reach_the_document_once() {
        let mut session = make_session();
        let snap = Arc::new(snapshot_of(&mut session));
        let status = SystemStatus { clock_text: Some("09:41".into()), battery: Some(Battery { percent: 76, charging: false, low: false }) };
        let projected = snap.layout.workspace.layout.header.projected_for(snap.settings.platform);
        let ids = [HeaderItem::Clock, HeaderItem::Battery].map(|item| projected.entries().find(|e| e.item == item).unwrap().id);
        let mut host = WorkspaceHost::new();
        host.update_snapshot(Arc::clone(&snap), 0);
        host.set_window_chrome(WindowChromeState::from_flags(false, true, TiledEdges::default(), WindowCapabilities::default()));
        host.set_system_status(status);
        let built = host.build_scene([1400.0, 800.0], 1.0, Some(true), 1_000);
        let items = built.actions.iter().find_map(|a| match a {
            UiAction::MeasureHeader { items, .. } => Some(items), _ => None,
        }).expect("the document receives the mounted fullscreen header bounds");
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);
        let frame = host.presented_layout().unwrap();
        let header = frame.header_geometry.as_ref().unwrap();
        for id in ids {
            let mounted = header.items.iter().find(|item| item.id == id).unwrap();
            assert!(items.contains(mounted));
        }
        let again = host.build_scene([1400., 600.], 1., Some(true), 2_000);
        assert!(!again.actions.iter().any(|a| matches!(a, UiAction::MeasureHeader { .. })));
    }

    #[test]
    fn browser_full_screen_shows_clock_and_battery_and_leaves_the_full_screen_button_to_the_app() {
        let mut session = crate::tests::test_session_with_preset(Platform::Web, [1400, 900], layer_ui::WorkspacePreset::Illustrator);
        let snap = Arc::new(snapshot_of(&mut session));
        assert!(!snap.layout.fullscreen, "the browser, not the app, owns this full screen");
        let mut host = WorkspaceHost::new();
        host.update_snapshot(Arc::clone(&snap), 0);
        host.set_window_chrome(WindowChromeState::from_flags(false, true, TiledEdges::default(), WindowCapabilities::default()));
        host.set_system_status(SystemStatus { clock_text: Some("09:41".into()), battery: Some(Battery { percent: 76, charging: false, low: false }) });
        assert!(host.system_status_visible());
        let built = host.build_scene([1400.0, 900.0], 1.0, Some(true), 1_000);
        let commands = &built.scene.display_list.commands;
        let painted = |text: &str| commands.iter().any(|c| matches!(c, DrawCmd::TextRun(r) if r.text.as_ref() == text));
        let icon = |name: &str| commands.iter().any(|c| matches!(c, DrawCmd::Icon { icon, .. } if icon.as_str() == name));
        assert!(painted("09:41") && icon("battery-ring"), "the clock and battery show in browser full screen");
        assert!(icon("fullscreen-enter") && !icon("fullscreen-exit"), "the button still enters the app's own full screen");
    }

    #[test]
    fn single_tab_title_passes_drag_through_to_window_move() {
        let (mut host, snap) = make_host_with_tabs(1);
        let geom = resolve_header_geometry(&snap, 1400.0);
        let doc_id = snap.layout.workspace.layout.header.projected_for(snap.settings.platform)
            .entries().find(|e| e.item == HeaderItem::DocumentTitle).unwrap().id;
        let bounds = geom.items.iter().find(|i| i.id == doc_id).unwrap().bounds;
        let start = [bounds.x + bounds.width * 0.5, bounds.y + bounds.height * 0.5];
        let down = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, start, [1400.0, 800.0], 10_000)
            .with_press_grant(Some(grant(1)));
        let _ = host.dispatch_pointer(down);
        let out = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [start[0] + 12.0, start[1]], [1400.0, 800.0], 20_000));
        assert!(out.ops.iter().any(|op| matches!(op, AppOutputOp::WindowCommand(WindowCommand::StartMove(_)))));
    }

    #[test]
    fn dragging_title_bar_buttons_moves_the_window_without_clicking_them() {
        let (mut host, _snap) = make_host_with_tabs(1);
        let vp = [1400.0, 800.0];
        let _ = host.build_scene(vp, 1.0, Some(true), 1_000);
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);
        let mut ns = 10_000;
        let mut serial = 10;
        let menu = |p: &HeaderPart| matches!(p, HeaderPart::MenuButton(_));
        let item = |p: &HeaderPart| matches!(p, HeaderPart::Item { item: HeaderItem::Settings | HeaderItem::Capy, .. });
        for (name, pick) in [("menu button", &menu as &dyn Fn(&HeaderPart) -> bool), ("settings or Capy button", &item)] {
            let r = host.latest_layout().find_header_rect(pick).unwrap_or_else(|| panic!("{name} is mounted"));
            let start = [r.x + r.width * 0.5, r.y + r.height * 0.5];
            for delta in [[0.0, 16.0], [16.0, 0.0]] {
                let end = [start[0] + delta[0], start[1] + delta[1]];
                serial += 1;
                ns += 10_000;
                let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, start, vp, ns).with_press_grant(Some(grant(serial))));
                ns += 10_000;
                let moved = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, end, vp, ns));
                assert!(moved.ops.iter().any(|op| matches!(op, AppOutputOp::WindowCommand(WindowCommand::StartMove(_)))),
                    "dragging the {name} by {delta:?} moves the window, got {:?}", moved.ops);
                ns += 10_000;
                let up = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, end, vp, ns));
                let activations: Vec<_> = moved.ops.iter().chain(&up.ops)
                    .filter(|op| matches!(op, AppOutputOp::Action(command) if !matches!(command, SessionCommand::Chrome { .. })))
                    .collect();
                assert!(activations.is_empty(), "a drag that moved the window does not also activate the {name}, got {activations:?}");
                assert!(host.active_menu_popup().is_none(), "dragging the {name} opens no menu");
            }
        }
    }

    #[test]
    fn holding_a_placed_item_while_editing_opens_its_menu_and_dragging_on_lifts_it() {
        use crate::tests::OutcomeActions;
        use layer_ui::{ContactPhase, HeaderAction};
        let vp = [1400.0, 800.0];
        let mut session = make_session();
        session.dispatch(HeaderAction::Edit { editing: true }.action()).unwrap();
        let mut host = crate::host::WorkspaceHost::new();
        let mut snap = Arc::new(snapshot_of(&mut session));
        host.update_snapshot(Arc::clone(&snap), 0);
        for action in host.build_scene(vp, 1.0, Some(true), 1_000).actions {
            let change = session.dispatch(action).unwrap();
            snap = Arc::new(snap.publish_session(&mut session, change, 1));
        }
        host.update_snapshot(Arc::clone(&snap), 2_000);
        let _ = host.build_scene(vp, 1.0, Some(true), 2_000);
        let item = host.latest_layout().hits.iter().find_map(|(r, h)| matches!(host.latest_layout().parts.header(*h), Some(HeaderPart::Item { .. })).then_some(*r))
            .expect("a placed title-bar item");
        let start = [item.x + item.width * 0.5, item.y + item.height * 0.5];
        let bar = host.latest_layout().header_geometry.as_ref().unwrap().zones[1];
        let target = [bar.x + bar.width * 0.5, bar.y + bar.height * 0.5];
        assert!(host.touch_event(3, ContactPhase::Down, start, vp, 10_000_000).consumed);
        let due = host.next_timer_ns().expect("a resting finger arms the item menu");
        assert!(host.tick_timers(due).popup_changed);
        assert!(host.active_menu_popup().is_some(), "holding an item opens its menu");
        let mut actions: Vec<_> = host.touch_event(3, ContactPhase::Move, target, vp, due + 1_000_000).into_ui_actions().collect();
        assert!(host.active_menu_popup().is_none(), "dragging after the hold closes the menu");
        actions.extend(host.touch_event(3, ContactPhase::Up, target, vp, due + 2_000_000).into_ui_actions());
        assert!(matches!(actions.as_slice(), [UiAction::Customize { action: layer_ui::CustomizationAction::Header {
            action: HeaderAction::Move { zone: HeaderZone::Center, .. } } }]), "and the item drops where the contact ends: {actions:?}");
    }

    #[test]
    fn dragging_a_header_item_slides_the_neighbours_over_the_tab_slide_token() {
        use layer_ui::{ContactPhase, HeaderAction, PointerButton};
        let vp = [1400.0, 800.0];
        let mut session = make_session();
        session.dispatch(HeaderAction::Edit { editing: true }.action()).unwrap();
        let mut host = crate::host::WorkspaceHost::new();
        let mut snap = Arc::new(snapshot_of(&mut session));
        host.update_snapshot(Arc::clone(&snap), 0);
        for action in host.build_scene(vp, 1.0, Some(true), 1_000).actions {
            let change = session.dispatch(action).unwrap();
            snap = Arc::new(snap.publish_session(&mut session, change, 1));
        }
        host.update_snapshot(Arc::clone(&snap), 2_000);
        let _ = host.build_scene(vp, 1.0, Some(true), 2_000);
        let items = |host: &crate::host::WorkspaceHost| -> Vec<(u32, Rect)> {
            let layout = host.latest_layout();
            layout.hits.iter().filter_map(|(r, h)| match layout.parts.header(*h) { Some(HeaderPart::Item { id, .. }) => Some((id, *r)), _ => None }).collect()
        };
        let before = items(&host);
        let (held, grabbed) = before.iter().copied().min_by(|a, b| a.1.x.total_cmp(&b.1.x)).expect("a placed title-bar item");
        let bar = host.latest_layout().header_geometry.as_ref().unwrap().zones[2];
        let start = [grabbed.x + grabbed.width * 0.5, grabbed.y + grabbed.height * 0.5];
        let target = [bar.x + bar.width - 4.0, start[1]];
        let slide_ns = ctk::MotionTokens::DEFAULT.tab_slide().duration.as_nanos() as u64;
        let t0 = 10_000_000;
        assert!(host.pointer_event(ContactPhase::Down, PointerButton::Primary, start, vp, t0).consumed);
        let _ = host.pointer_event(ContactPhase::Move, PointerButton::Primary, [start[0] + 30.0, start[1]], vp, t0 + 1_000_000);
        let _ = host.build_scene(vp, 1.0, Some(true), t0 + 1_500_000);
        let _ = host.pointer_event(ContactPhase::Move, PointerButton::Primary, target, vp, t0 + 2_000_000);
        let [first, mid, end] = [t0 + 2_000_000, t0 + 2_000_000 + slide_ns / 2, t0 + 2_000_000 + slide_ns + 1_000_000]
            .map(|now| { let _ = host.build_scene(vp, 1.0, Some(true), now); items(&host) });
        let settled = |neighbour: u32| end.iter().find(|(id, _)| *id == neighbour).unwrap().1;
        let (neighbour, moved) = before.iter().filter(|(id, _)| *id != held)
            .find_map(|(id, rect)| (settled(*id) != *rect).then_some((*id, *rect))).expect("a neighbour whose slot changes");
        let at = |frame: &[(u32, Rect)]| frame.iter().find(|(id, _)| *id == neighbour).unwrap().1;
        let [from, between, to] = [at(&first), at(&mid), at(&end)].map(|rect| rect.x);
        assert_eq!(from, moved.x, "the neighbour starts from its old slot");
        let (low, high) = (from.min(to), from.max(to));
        assert!(between > low + 0.5 && between < high - 0.5, "and is part way after half the slide: {from} {between} {to}");
    }

    #[test]
    fn dragging_a_bank_component_into_the_title_bar_adds_it_once_and_done_persists_it() {
        use crate::tests::OutcomeActions;
        use layer_ui::{HeaderAction, HeaderDragSource};
        let vp = [1400.0, 800.0];
        let mut session = make_session();
        session.dispatch(HeaderAction::Edit { editing: true }.action()).unwrap();
        let mut host = crate::host::WorkspaceHost::new();
        let mut snap = Arc::new(snapshot_of(&mut session));
        host.update_snapshot(Arc::clone(&snap), 0);
        let built = host.build_scene(vp, 1.0, Some(true), 1_000);
        for action in built.actions {
            let change = session.dispatch(action).unwrap();
            snap = Arc::new(snap.publish_session(&mut session, change, 1));
        }
        host.update_snapshot(Arc::clone(&snap), 2_000);
        let _ = host.build_scene(vp, 1.0, Some(true), 2_000);
        let find = |host: &crate::host::WorkspaceHost, part: HeaderPart| host.latest_layout().hits.iter()
            .find_map(|(r, h)| (host.latest_layout().parts.header(*h) == Some(part.clone())).then_some(*r)).unwrap();
        let item = host.latest_layout().hits.iter().find_map(|(_, h)| match host.latest_layout().parts.header(*h) {
            Some(HeaderPart::EditorChip(HeaderDragSource::Component(item))) if item.singleton() => Some(item), _ => None,
        }).expect("an unplaced singleton component in the bank");
        let placed = |layout: &layer_ui::HeaderLayout| layout.entries().filter(|e| e.item == item).count();
        assert_eq!(placed(&session.durable_workspace().layout.header), 0);
        let chip = find(&host, HeaderPart::EditorChip(HeaderDragSource::Component(item)));
        let bar = host.latest_layout().header_geometry.as_ref().unwrap().zones[1];
        let start = [chip.x + chip.width * 0.5, chip.y + chip.height * 0.5];
        let target = [bar.x + bar.width * 0.5, bar.y + bar.height * 0.5];
        let mouse = |phase, pos, t| PointerEvent::mouse(MouseButton::Primary, phase, pos, vp, t);
        let mut actions: Vec<_> = host.dispatch_pointer(mouse(PointerPhase::Down, start, 10_000)).into_ui_actions().collect();
        actions.extend(host.dispatch_pointer(mouse(PointerPhase::Move, [start[0], start[1] - 30.0], 20_000)).into_ui_actions());
        actions.extend(host.dispatch_pointer(mouse(PointerPhase::Move, target, 30_000)).into_ui_actions());
        let ghost = host.build_scene(vp, 1.0, Some(true), 30_000).scene.display_list.commands.iter().any(|cmd| matches!(cmd,
            DrawCmd::QuadSdf { rect, border_width, .. } if *border_width == 2.0 && rect.width == chip.width
                && (rect.x - (chip.x + target[0] - start[0])).abs() < 0.5));
        assert!(ghost, "the lifted component follows the contact");
        actions.extend(host.dispatch_pointer(mouse(PointerPhase::Up, target, 40_000)).into_ui_actions());
        assert!(matches!(actions.as_slice(), [UiAction::Customize { action: layer_ui::CustomizationAction::Header {
            action: HeaderAction::Add { zone: HeaderZone::Center, item: added, .. } } }] if *added == item), "{actions:?}");
        for action in actions {
            let change = session.dispatch(action).unwrap();
            snap = Arc::new(snap.publish_session(&mut session, change, 4));
        }
        assert_eq!(placed(&session.state().workspace.layout.header), 1);
        host.update_snapshot(Arc::clone(&snap), 50_000);
        let _ = host.build_scene(vp, 1.0, Some(true), 50_000);
        assert!(host.latest_layout().hits.iter().all(|(_, h)| host.latest_layout().parts.header(*h)
            != Some(HeaderPart::EditorChip(HeaderDragSource::Component(item)))), "a placed singleton leaves the bank");
        let done = find(&host, HeaderPart::EditorDone);
        let center = [done.x + done.width * 0.5, done.y + done.height * 0.5];
        host.dispatch_pointer(mouse(PointerPhase::Down, center, 60_000));
        for action in host.dispatch_pointer(mouse(PointerPhase::Up, center, 70_000)).into_ui_actions() { session.dispatch(action).unwrap(); }
        assert!(!session.state().customization.header_editing);
        assert_eq!(placed(&session.durable_workspace().layout.header), 1);
    }

    const SKETCH_VIEWPORT: [f32; 2] = [1440., 900.];

    fn sketch_header() -> (WorkspaceHost, UiSession<DummyRenderer>, UiSnapshot) {
        use layer_ui::{ManagedWorkspace, WorkspaceChoice, WorkspacePreset};
        let mut session = crate::tests::test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Painter);
        let layout = session.state().workspace.layout.clone();
        let choices = WorkspacePreset::ALL.map(|p| WorkspaceChoice { id: p.name().into(), name: p.name().into() }).to_vec();
        session.configure_workspace_manager(ManagedWorkspace {
            id: "Sketch".into(), name: "Sketch".into(), baseline: layout, choices: choices.clone(), switcher: choices,
            switcher_phone_grids: Default::default(),
        }).unwrap();
        let snapshot = snapshot_of(&mut session);
        let mut host = WorkspaceHost::new();
        host.set_window_control_order(ctk::WindowControlOrder::from_decoration_layout(":close").unwrap());
        host.update_snapshot(Arc::new(snapshot.clone()), 0);
        (host, session, snapshot)
    }

    fn sketch_theme(snapshot: &UiSnapshot, dark: bool) -> layer_ui_kit::CapyTheme {
        let theme = if dark { layer_ui::Theme::Dark } else { layer_ui::Theme::Light };
        layer_ui_kit::CapyTheme::from_palette(&snapshot.settings.palette_for(theme), dark)
    }

    #[test]
    fn sketch_header_centres_the_outer_well_around_the_selected_workspace() {
        let (mut host, _, snapshot) = sketch_header();
        for dark in [false, true] {
            let (frame, inventory) = host.build_scene_with_inventory(SKETCH_VIEWPORT, 1., Some(dark), 1);
            let commands = &frame.scene.display_list.commands;
            let well = Rect::from_array(inventory.header.workspace_switcher.unwrap());
            assert!(commands.iter().any(|cmd| matches!(cmd, DrawCmd::GlassPanel { rect, .. } if *rect == well)));
            let active = sketch_theme(&snapshot, dark).palette.switcher_selection_glass.0;
            let pill = commands.iter().find_map(|cmd| match cmd {
                DrawCmd::QuadSdf { rect, fill, .. } if *fill == active && well.contains([rect.x + 1., rect.y + 1.]) => Some(*rect),
                _ => None,
            }).expect("painted active workspace");
            assert_eq!((pill.y, pill.height), (19., 26.));
            assert_eq!((well.y, well.height), (14., 36.));
        }
    }

    #[test]
    fn sketch_header_paints_the_close_glyph_inside_its_full_size_button() {
        let (mut host, _, snapshot) = sketch_header();
        for dark in [false, true] {
            let frame = host.build_scene(SKETCH_VIEWPORT, 1., Some(dark), 1);
            let tree = host.build_accessibility_tree();
            let button = tree.nodes.iter().find(|(id, _)| *id == WINDOW_CLOSE_NODE_ID).unwrap().1.bounds();
            assert_eq!(button, Some(ak_rect(Rect::new(1384., 8., 48., 48.))));
            let (rect, tint) = frame.scene.display_list.commands.iter().find_map(|cmd| match cmd {
                DrawCmd::Icon { rect, icon, tint, .. } if icon.as_str() == "window-close" => Some((*rect, *tint)),
                _ => None,
            }).expect("painted close glyph");
            assert_eq!(tint, sketch_theme(&snapshot, dark).palette.text.0);
            assert_eq!(rect, Rect::new(1400., 24., 16., 16.));
        }
    }

    #[test]
    fn sketch_header_repaints_foreground_and_background_in_front_slot_order() {
        use layer_core::color::{RgbColor, RgbSpace};
        use layer_ui::{ColorAction, ColorSlot};
        let (mut host, mut session, mut snapshot) = sketch_header();
        let item = snapshot.layout.workspace.layout.header.entries()
            .find(|e| e.item == HeaderItem::Tool { control: ToolbarControl::Color }).unwrap().id;
        let geometry = resolve_header_geometry_with_order(&snapshot, SKETCH_VIEWPORT[0], WindowChromeState::default(),
            &CAPY_METRICS, None, ctk::WindowControlOrder::from_decoration_layout(":close").unwrap());
        let tile = bounds_to_rect(geometry.items.iter().find(|i| i.id == item).unwrap().bounds);
        let colour = |rgba| RgbColor::new(RgbSpace::Srgb, rgba).unwrap();
        let red = [1., 0., 0., 1.];
        let blue = [0., 0., 1., 1.];
        let green = [0., 1., 0., 1.];
        let size = HeaderSize::Medium.icon() as f32;
        let disk = |centre: f32, radius: f32| {
            let offset = (tile.width - size) / 2. + (centre - radius) * size / 16.;
            let diameter = radius * 2. * size / 16.;
            Rect::new(tile.x + offset, tile.y + offset, diameter, diameter)
        };
        let (fg_rect, bg_rect) = (disk(6.75, 6.), disk(11., 4.25));
        for dark in [false, true] {
            let mut actions = |updates: &[ColorAction]| {
                for action in updates {
                    let change = session.dispatch(UiAction::Color { action: action.clone() }).unwrap();
                    snapshot = snapshot.publish_session(&mut session, change, 0);
                }
                host.update_snapshot(Arc::new(snapshot.clone()), 10);
                host.build_scene(SKETCH_VIEWPORT, 1., Some(dark), 10)
            };
            let set = |slot, rgb| ColorAction::SetSlot { slot, color: colour(rgb) };
            let select = |slot| ColorAction::Select { slot };
            let (front, back) = (ColorSlot::Foreground, ColorSlot::Background);
            for (updates, expected) in [
                (vec![set(front, red), set(back, blue), select(front)], [(bg_rect, blue), (fg_rect, red)]),
                (vec![set(back, green), select(front)], [(bg_rect, green), (fg_rect, red)]),
                (vec![select(back)], [(fg_rect, red), (bg_rect, green)]),
                (vec![select(ColorSlot::Transparent)], [(fg_rect, red), (bg_rect, green)]),
            ] {
                let frame = actions(&updates);
                let discs: Vec<_> = frame.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
                    DrawCmd::QuadSdf { rect, fill, shape: ctk_scene::ShapeKind::Circle, .. }
                        if tile.contains([rect.x, rect.y]) && (*fill == expected[0].1 || *fill == expected[1].1) => Some((*rect, *fill)),
                    _ => None,
                }).collect();
                assert_eq!(discs, expected, "the projected colours must reach both painted overlapping disks");
            }
        }
    }

    #[test]
    fn inventory_reports_mounted_header_and_painted_workspace_well() {
        let (mut host, base) = make_host_with_tabs(1);
        let mut snap = (*base).clone();
        let layout = Arc::make_mut(&mut snap.layout);
        layout.workspace_ready = true;
        layout.workspace_id = Some("one".into());
        layout.workspace_switcher = vec![layer_ui::WorkspaceChoice { id: "one".into(), name: "Pinned Sketch".into() }];
        layout.workspace.layout.header.size = HeaderSize::Medium;
        let workspace = layout.workspace.layout.header.entries().find(|e| e.item == HeaderItem::Workspaces).unwrap().id;
        let viewport = [1600., 800.];
        host.update_snapshot(Arc::new(snap.clone()), 10_000);
        let (frame, inventory) = host.build_scene_with_inventory(viewport, 1.0, Some(false), 10_000);
        let commands = &frame.scene.display_list.commands;
        let label = commands.iter().find_map(|c| match c {
            DrawCmd::TextRun(run) if run.text.as_ref() == "Pinned Sketch" => Some(run),
            _ => None,
        }).expect("workspace label was painted");
        let text = inventory.text_runs.iter().find(|r| r.text == "Pinned Sketch").unwrap();
        let label_rect = frame.scene.transforms.transform_rect(label.transform, label.rect);
        assert_eq!(text.rect, label_rect.to_array());
        assert_eq!((text.font_size, text.font_weight), (label.font_size, label.font_weight));
        assert_eq!(text.font_family, "sans-serif");
        let center = [label_rect.x + label_rect.width / 2.0, label_rect.y + label_rect.height / 2.0];
        let wells: Vec<_> = commands.iter().filter_map(|c| match c {
            DrawCmd::GlassPanel { rect, .. } if rect.contains(center) => Some(rect.to_array()),
            _ => None,
        }).collect();
        assert_eq!(wells, [inventory.header.workspace_switcher.expect("visible switcher")]);
        let tree = host.build_accessibility_tree();
        let toolbar = tree.nodes.iter().find(|(_, n)| n.author_id() == Some("title-bar")).unwrap();
        assert_eq!(toolbar.1.bounds(), Some(ak_rect(Rect::from_array(inventory.header.rect))));
        let (_, cached) = host.build_scene_with_inventory(viewport, 1.0, Some(false), 20_000);
        assert_eq!(cached.header, inventory.header);
        Arc::make_mut(&mut snap.layout).workspace.layout.header.remove(workspace).unwrap();
        host.update_snapshot(Arc::new(snap), 30_000);
        let (_, changed) = host.build_scene_with_inventory(viewport, 1.0, Some(false), 30_000);
        assert!(changed.header.workspace_switcher.is_none());
    }

    #[test]
    fn document_strip_consumes_shared_header_interval_after_workspace_well_allocation() {
        let (mut host, base) = make_host_with_tabs(3);
        let mut snap = (*base).clone();
        let layout = Arc::make_mut(&mut snap.layout);
        layout.workspace_ready = true;
        layout.workspace_switcher = vec![
            layer_ui::WorkspaceChoice { id: "one".into(), name: "A".into() },
            layer_ui::WorkspaceChoice { id: "two".into(), name: "B".into() },
        ];
        snap.workspace_switcher_options = Some(Arc::new(layer_ui::ContextMenu { title: String::new(), sections: vec![] }));
        let projected = layout.workspace.layout.header.projected_for(snap.settings.platform);
        let workspace = projected.entries().find(|e| e.item == HeaderItem::Workspaces).unwrap().id;
        let documents = projected.entries().find(|e| e.item == HeaderItem::DocumentTitle).unwrap().id;
        let viewport = [1600.0, 800.0];
        let geometry = resolve_header_geometry(&snap, viewport[0]);
        let ws = geometry.items.iter().find(|i| i.id == workspace).unwrap().bounds;
        let strip = geometry.items.iter().find(|i| i.id == documents).unwrap().bounds;
        assert_eq!(ws.width, CAPY_METRICS.header_workspaces_width);
        assert!(strip.x + strip.width <= ws.x);
        host.update_snapshot(Arc::new(snap), 10_000);
        let _ = host.build_scene(viewport, 1.0, Some(true), 10_000);
        let tree = host.build_accessibility_tree();
        let bounds = tree.nodes.iter().find(|(_, node)| node.author_id() == Some("drawing-tabs")).unwrap().1.bounds().unwrap();
        assert_eq!(bounds, ak_rect(bounds_to_rect(strip)));
        let bodies: Vec<_> = tree.nodes.iter().filter(|(_, node)| node.author_id().is_some_and(|id|
            id.starts_with("drawing-tab-tab-"))).map(|(_, node)| node.bounds().unwrap()).collect();
        assert_eq!(bodies.len(), 3);
        let start = bodies.iter().map(|r| r.x0).reduce(f64::min).unwrap();
        let end = bodies.iter().map(|r| r.x1).reduce(f64::max).unwrap();
        assert!((start - bounds.x0).abs() < 1e-4 && (end - bounds.x1).abs() < 1e-4);
    }

    #[test]
    fn multi_tab_supports_close_button_middle_click_horizontal_reorder_and_vertical_window_drag() {
        use layer_ui_kit::components::header::document_tab_close_rect;
        let (mut host, _) = make_host_with_tabs(3);
        let tree = host.build_accessibility_tree();
        let selected = layer_ui::Localizer::shared(layer_ui::UiLanguage::English).text(MessageId::NATIVE_SEARCH_SELECTED);
        for (id, is_active) in [("drawing-tab-tab-1", true), ("drawing-tab-tab-2", false)] {
            let node = &tree.nodes.iter().find(|(_, node)| node.author_id() == Some(id)).unwrap().1;
            assert!(node.supports_action(Action::Click) && node.is_selected().is_none() && node.toggled().is_none());
            assert_eq!(node.state_description(), is_active.then_some(selected.as_ref()));
        }
        let tab_rect = |author: &str| {
            let b = tree.nodes.iter().find(|(_, n)| n.author_id() == Some(author)).unwrap().1.bounds().unwrap();
            Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32)
        };
        let tab1 = tab_rect("drawing-tab-tab-1");
        let tab2 = tab_rect("drawing-tab-tab-2");
        let inactive_pt = [tab2.x + tab2.width * 0.5, tab2.y + tab2.height * 0.5];
        host.set_canvas_cursor_hint(CursorIcon::Hidden);
        let _ = host.pointer_hover(Some(inactive_pt), 100);
        assert_eq!(host.desired_cursor(), CursorIcon::Default);
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, inactive_pt, [1400.0, 800.0], 200));
        assert_eq!(host.desired_cursor(), CursorIcon::Default);
        let select = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, inactive_pt, [1400.0, 800.0], 300));
        assert!(select.ops.iter().any(|op| matches!(op, AppOutputOp::Action(SessionCommand::SelectDrawingTab(id)) if id == "tab-2")));
        let close2 = document_tab_close_rect(tab2).unwrap();
        let c_pt = [close2.x + close2.width * 0.5, close2.y + close2.height * 0.5];
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, c_pt, [1400.0, 800.0], 1_000));
        let out = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, c_pt, [1400.0, 800.0], 2_000));
        assert!(out.ops.iter().any(|op| matches!(op, AppOutputOp::Action(SessionCommand::CloseDrawingTab(id)) if id == "tab-2")));

        let mid_pt = [tab2.x + tab2.width * 0.5, tab2.y + tab2.height * 0.5];
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Middle, PointerPhase::Down, mid_pt, [1400.0, 800.0], 3_000));
        let mid_out = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Middle, PointerPhase::Up, mid_pt, [1400.0, 800.0], 4_000));
        assert!(mid_out.ops.iter().any(|op| matches!(op, AppOutputOp::Action(SessionCommand::CloseDrawingTab(id)) if id == "tab-2")));

        let t1_pt = [tab1.x + tab1.width * 0.5, tab1.y + tab1.height * 0.5];
        let down = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, t1_pt, [1400.0, 800.0], 5_000)
            .with_press_grant(Some(grant(2)));
        let _ = host.dispatch_pointer(down);
        let drag_to = [tab2.x + tab2.width * 0.75, t1_pt[1]];
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, drag_to, [1400.0, 800.0], 6_000));
        let moving = host.build_scene([1400.0, 800.0], 1.0, Some(true), 6_000);
        assert!(moving.animating);
        let mid_ns = 6_000 + 60_000_000;
        let _ = host.build_scene([1400.0, 800.0], 1.0, Some(true), mid_ns);
        let mid = host.build_accessibility_tree();
        let tab2_now = mid.nodes.iter().find(|(_, n)| n.author_id() == Some("drawing-tab-tab-2")).unwrap().1.bounds().unwrap();
        assert!((tab2_now.x0 - f64::from(tab2.x)).abs() > 1.0);
        let reorder_out = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, drag_to, [1400.0, 800.0], mid_ns + 1_000));
        assert!(reorder_out.ops.iter().any(|op| matches!(op, AppOutputOp::Action(SessionCommand::ReorderDrawingTab { id, before_id }) if id == "tab-1" && before_id.as_deref() == Some("tab-3"))));

        let _ = host.build_scene([1400.0, 800.0], 1.0, Some(true), mid_ns + 2_000);
        let v_down = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, t1_pt, [1400.0, 800.0], mid_ns + 3_000)
            .with_press_grant(Some(grant(3)));
        let _ = host.dispatch_pointer(v_down);
        let v_out = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [t1_pt[0], t1_pt[1] + 16.0], [1400.0, 800.0], mid_ns + 4_000));
        assert!(v_out.ops.iter().any(|op| matches!(op, AppOutputOp::WindowCommand(WindowCommand::StartMove(_)))));
    }

    fn tab_bounds(host: &mut WorkspaceHost, id: &str) -> Rect {
        let tree = host.build_accessibility_tree();
        let b = tree.nodes.iter().find(|(_, n)| n.author_id() == Some(id)).unwrap().1.bounds().unwrap();
        Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32)
    }

    #[test]
    fn w17_the_presented_scene_marks_the_empty_header_for_moves_and_the_maximize_button_for_snap_layouts() {
        let (mut host, _) = make_host_with_tabs(3);
        let row = tab_bounds(&mut host, "drawing-tab-tab-1").y + 4.0;
        let built = host.build_scene([1400.0, 800.0], 1.0, Some(true), 2_000);
        let layout = host.latest_layout();
        let parts: Vec<_> = (0..1400).step_by(4).map(|x| {
            let pt = [x as f32, row];
            let part = layout.hits.hit_test(pt).and_then(|(_, hit, _)| layout.parts.header(*hit));
            let expected = match part {
                Some(HeaderPart::DragRegion { .. }) => Some(ctk_scene::WindowPart::Caption),
                Some(HeaderPart::WindowControl(ctk::WindowControlButton::Maximize)) => Some(ctk_scene::WindowPart::Maximize),
                _ => None,
            };
            assert_eq!(built.scene.hit_regions.window_part_at(pt), expected, "{pt:?} {part:?}");
            part
        }).collect();
        for expected in [|p: &HeaderPart| matches!(p, HeaderPart::DragRegion { .. }), |p: &HeaderPart| matches!(p, HeaderPart::DrawingTab { .. }),
            |p: &HeaderPart| matches!(p, HeaderPart::WindowControl(ctk::WindowControlButton::Maximize))] {
            assert!(parts.iter().flatten().any(expected));
        }
    }

    #[test]
    fn touch_and_pen_tab_drags_repaint_every_move_and_stay_tab_drags_outside_the_strip() {
        for source in [PointerSource::Touch { id: 9 }, PointerSource::Pen { tool_id: 3 }] {
            let (mut host, _) = make_host_with_tabs(3);
            let (tab1, tab3) = (tab_bounds(&mut host, "drawing-tab-tab-1"), tab_bounds(&mut host, "drawing-tab-tab-3"));
            let ev = |phase, pos: [f32; 2], now_ns| PointerEvent::from_source(source, phase, pos, [1400.0, 800.0], now_ns);
            let start = [tab1.x + tab1.width * 0.5, tab1.y + tab1.height * 0.5];
            let _ = host.dispatch_pointer(ev(PointerPhase::Down, start, 1_000).with_press_grant(Some(grant(4))));
            let mut dragged_x = tab1.x;
            for step in 1..=6u64 {
                let now_ns = 1_000 + step * 4_000_000;
                let moved = host.dispatch_pointer(ev(PointerPhase::Move, [start[0] + 12.0 * step as f32, start[1]], now_ns));
                assert!(moved.needs_rebuild, "{source:?} move {step} must repaint the dragged tab");
                let _ = host.build_scene([1400.0, 800.0], 1.0, Some(true), now_ns);
                let x = tab_bounds(&mut host, "drawing-tab-tab-1").x;
                assert!(x > dragged_x, "{source:?} the dragged tab follows the contact: {x} after {dragged_x}");
                dragged_x = x;
            }
            let below = host.dispatch_pointer(ev(PointerPhase::Move, [start[0] + 80.0, start[1] + 160.0], 40_000_000));
            assert!(below.needs_rebuild && !below.ops.iter().any(|op| matches!(op, AppOutputOp::WindowCommand(_))));
            let end = [tab3.x + tab3.width * 0.9, start[1]];
            let _ = host.dispatch_pointer(ev(PointerPhase::Move, end, 50_000_000));
            let dropped = host.dispatch_pointer(ev(PointerPhase::Up, end, 60_000_000));
            assert!(dropped.ops.iter().any(|op| matches!(op, AppOutputOp::Action(SessionCommand::ReorderDrawingTab { id, before_id: None }) if id == "tab-1")),
                "{source:?} leaving the strip and coming back stays a tab reorder");
        }
    }

    #[test]
    fn zen_uses_configured_zen_icon_and_neutral_surface_in_zen_mode() {
        let mut session = make_session();
        let mut snap = snapshot_of(&mut session);
        Arc::make_mut(&mut snap.settings).settings.zen_icon = ZenIcon::Sleeping;
        Arc::make_mut(&mut snap.layout).workspace.zen_mode = true;
        let mut host = WorkspaceHost::new();
        host.update_snapshot(Arc::new(snap), 0);
        let built = host.build_scene([1400.0, 800.0], 1.0, Some(true), 1_000);
        let expected = ZenIcon::Sleeping.icon();
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(
            c, DrawCmd::Icon { icon, rect, .. } if icon.as_str() == expected && (rect.width - HeaderSize::Small.capy_icon() as f32).abs() < 0.5
        )));
    }

    #[test]
    fn native_header_buttons_keep_default_cursor_and_drawing_tooltip_uses_mounted_document_location() {
        let (mut host, snap) = make_host_with_tabs(2);
        let viewport = [1400.0, 800.0];
        host.set_canvas_cursor_hint(CursorIcon::Hidden);
        let mut now = 1_000_000;
        for query in [TargetQuery::Zen, TargetQuery::Menu(ApplicationMenu::File), TargetQuery::WindowControl(WindowControlButton::Close)] {
            let rect = host.target_rect(query).unwrap();
            let pos = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
            let _ = host.pointer_hover(Some(pos), now);
            assert_eq!(host.desired_cursor(), CursorIcon::Default, "{query:?}");
            let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pos, viewport, now + 1));
            assert_eq!(host.desired_cursor(), CursorIcon::Default, "{query:?}");
            let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Cancel, pos, viewport, now + 2));
            if matches!(query, TargetQuery::Menu(_)) {
                assert!(host.active_menu_popup().is_some());
                let _ = host.key_event(&ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_ESCAPE,
                    utf8: String::new(), modifiers: ctk::KeyModifiers::default() }, now + 3);
                assert!(host.active_menu_popup().is_none());
            }
            now += 10;
        }
        let tab = &snap.document.tabs[1];
        let tree = host.build_accessibility_tree();
        let node = tree.nodes.iter().find(|(node, _)| *node == crate::a11y::drawing_tab_node_id(&tab.id)).unwrap();
        let bounds = node.1.bounds().unwrap();
        let pos = [((bounds.x0 + bounds.x1) * 0.5) as f32, ((bounds.y0 + bounds.y1) * 0.5) as f32];
        let _ = host.pointer_hover(Some(pos), now);
        let due = now + ctk::TOOLTIP_DELAY_NS;
        assert!(!host.tick_timers(due - 1).popup_changed);
        assert!(host.tick_timers(due).popup_changed);
        let tip = host.active_tooltip_popup().unwrap();
        assert!(matches!(&tip.kind, ctk::PopupKind::Tooltip(tip)
            if *tip.text == *layer_ui::DocumentTabLabel::tooltip_text(&tab.title, &tab.location)));
    }

    #[test]
    fn menu_bar_hover_switches_and_restores_the_visible_opener_after_escape() {
        let (mut host, _) = make_host_with_tabs(1);
        host.set_focused_a11y_node_keyboard(Some(menu_node_id(ApplicationMenu::File)));
        let key = |keysym| ctk::KeyPress { keysym, utf8: String::new(), modifiers: ctk::KeyModifiers::default() };
        let opened = host.key_event(&key(ctk::text_edit::KEYSYM_RETURN), 2_000);
        assert!(opened.popup_changed);
        assert!(matches!(host.active_menu_popup().map(|m| &m.kind), Some(ctk::PopupKind::Menu { menu: AppPopupKey::Application(ApplicationMenu::File), .. })));
        let painted = |scene: &crate::BuiltScene, r: Rect| scene.scene.display_list.commands.iter().any(|cmd| matches!(cmd,
            DrawCmd::QuadSdf { rect, fill, .. } if (rect.x-r.x).abs() < 0.01 && (rect.y-r.y).abs() < 0.01
                && (rect.width-r.width).abs() < 0.01 && (rect.height-r.height).abs() < 0.01 && fill[3] > 0.12));
        let _ = host.build_scene([1400.0, 800.0], 1.0, Some(true), 3_000);
        let before = host.build_scene([1400.0, 800.0], 1.0, Some(true), 1_000_000_000);
        let file_r = host.target_rect(TargetQuery::Menu(ApplicationMenu::File)).unwrap();
        let edit_r = host.target_rect(TargetQuery::Menu(ApplicationMenu::Edit)).unwrap();
        assert!(painted(&before, file_r));
        assert!(!painted(&before, edit_r));
        let hover = host.pointer_hover(Some([edit_r.x + edit_r.width * 0.5, edit_r.y + edit_r.height * 0.5]), 1_000_001_000);
        assert!(hover.popup_changed && hover.needs_rebuild);
        assert!(edit_r.x > file_r.x);
        assert!(matches!(host.active_menu_popup().map(|m| &m.kind), Some(ctk::PopupKind::Menu { menu: AppPopupKey::Application(ApplicationMenu::Edit), .. })));
        let _ = host.build_scene([1400.0, 800.0], 1.0, Some(true), 1_000_002_000);
        let after = host.build_scene([1400.0, 800.0], 1.0, Some(true), 2_000_000_000);
        assert!(!painted(&after, file_r));
        assert!(painted(&after, edit_r));
        let closed = host.key_event(&key(ctk::text_edit::KEYSYM_ESCAPE), 2_000_001_000);
        assert!(closed.popup_changed);
        assert_eq!(host.focused_a11y_node(), Some(menu_node_id(ApplicationMenu::Edit)));
        assert!(host.active_menu_popup().is_none());
    }

    #[test]
    fn a_drawing_shows_as_chosen_while_it_waits_to_open() {
        let selected = layer_ui::Localizer::shared(layer_ui::UiLanguage::English).text(MessageId::NATIVE_SEARCH_SELECTED);
        for count in [3, 10] {
            let (mut host, snap) = make_host_with_tabs(count);
            let mut waiting = (*snap).clone();
            Arc::make_mut(&mut waiting.document).opening_tab = Some("tab-2".into());
            host.update_snapshot(Arc::new(waiting), 2_000);
            let built = host.build_scene([1400.0, 800.0], 1.0, Some(true), 2_000);
            let titles: Vec<_> = built.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
                DrawCmd::TextRun(run) if run.text.contains("Drawing ") => Some(run.text.to_string()), _ => None }).collect();
            if count == 10 { assert_eq!(titles, ["Drawing 2"], "the compact selector names the drawing that opens"); continue; }
            let tree = host.build_accessibility_tree();
            let chosen: Vec<_> = tree.nodes.iter().filter(|(_, node)| node.author_id().is_some_and(|id| id.starts_with("drawing-tab-tab-"))
                && node.state_description() == Some(selected.as_ref())).filter_map(|(_, node)| node.author_id()).collect();
            assert_eq!(chosen, ["drawing-tab-tab-2"]);
        }
    }

    #[test]
    fn the_selected_drawing_tab_is_panel_glass_on_a_glass_header() {
        let (mut host, _) = make_host_with_tabs(2);
        host.set_reduced_motion(true);
        let vp = [1400.0, 800.0];
        let glass = layer_ui_kit::CapyTheme::dark_default().palette.header_glass.unwrap();
        let selected = |built: &crate::BuiltScene| built.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
            DrawCmd::GlassPanel { rect, tint, mode, contrast: Some(rule), transform, effect, .. }
                if rect.width > 40.0 && rect.max_y() < 46.0 && *rule == glass.panel =>
                Some((crate::tests::world_rect_of_cmd(&built.scene, *rect, *transform), *tint, *mode, built.scene.effects.effective_opacity(*effect))),
            _ => None,
        }).collect::<Vec<_>>();
        let scene = host.build_scene(vp, 1.0, Some(true), 1_000);
        let tabs = selected(&scene);
        assert_eq!(tabs.len(), 1, "one selected drawing tab of panel glass: {tabs:?}");
        let (tab, tint, mode, _) = tabs[0];
        assert_eq!(tint, glass.panel_fallback.0);
        assert_eq!(mode, ctk_scene::GlassMode::CanvasBlur, "the presenter owns the selected tab over its pill");
        assert!(!scene.scene.display_list.commands.iter().any(|cmd| matches!(cmd, DrawCmd::QuadSdf { rect, fill, .. }
            if *rect == tab && fill[3] > 0.0)), "no tint is laid over the selected tab at rest");

        let title = |built: &crate::BuiltScene| built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::TextRun(run) if tab.contains([run.rect.x + run.rect.width * 0.5, run.rect.y + run.rect.height * 0.5]) =>
                Some(run.color[3] * built.scene.effects.effective_opacity(run.effect)), _ => None }).unwrap();
        assert!(host.set_window_active(false));
        let inactive = host.build_scene(vp, 1.0, Some(true), 5_000_000_000);
        assert_eq!(selected(&inactive).iter().map(|g| g.3).collect::<Vec<_>>(), [1.0], "an inactive window keeps the tab's glass at full strength");
        assert!(title(&inactive) < title(&scene), "the title dims in an inactive window: {} from {}", title(&inactive), title(&scene));
        assert!(host.set_window_active(true));

        let start = [tab.x + tab.width * 0.5, tab.y + tab.height * 0.5];
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, start, vp, 6_000_000_000));
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [start[0] + 40.0, start[1]], vp, 6_010_000_000));
        let dragging = host.build_scene(vp, 1.0, Some(true), 6_010_000_000);
        let dragged = selected(&dragging);
        assert_eq!(dragged.iter().map(|g| g.2).collect::<Vec<_>>(), [ctk_scene::GlassMode::CanvasBlur],
            "the dragged tab stays presenter-owned without changing glass mode");
        assert!(dragged[0].0.x > tab.x + 20.0, "the dragged tab moves across its strip");
    }

    #[test]
    fn disc_window_controls_rest_on_pill_glass_and_hover_with_hover_glass() {
        let (mut host, _) = make_host_with_tabs(1);
        host.set_reduced_motion(true);
        let vp = [1400.0, 800.0];
        let mut seq = 0;
        let mut frame = |host: &mut WorkspaceHost, now| {
            let scene = host.build_scene(vp, 1.0, Some(true), now);
            seq += 1;
            host.record_submitted_scene(seq);
            host.ack_scene_presented(seq);
            scene
        };
        let _ = frame(&mut host, 1_000);
        let close = host.target_rect(TargetQuery::WindowControl(WindowControlButton::Close)).unwrap();
        let center = [close.x + close.width * 0.5, close.y + close.height * 0.5];
        let on_disc = |rect: &ctk_scene::Rect| close.contains([rect.x + rect.width * 0.5, rect.y + rect.height * 0.5]) && rect.width < close.width;
        let glass = |scene: &crate::BuiltScene| scene.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
            DrawCmd::GlassPanel { rect, shape: ctk_scene::ShapeKind::Circle, mode, contrast: Some(c), effect, .. } if on_disc(rect) =>
                Some((*mode, c.step.is_some(), scene.scene.effects.effective_opacity(*effect))),
            _ => None,
        }).collect::<Vec<_>>();
        let tinted = |scene: &crate::BuiltScene| scene.scene.display_list.commands.iter()
            .any(|cmd| matches!(cmd, DrawCmd::QuadSdf { rect, fill, .. } if on_disc(rect) && fill[3] > 0.0));
        let rest = frame(&mut host, 2_000);
        assert_eq!(glass(&rest), [(ctk_scene::GlassMode::CanvasBlur, false, 1.0)], "the resting disc is pill glass");
        assert!(!tinted(&rest), "no grey disc under the glass");
        let _ = host.pointer_hover(Some(center), 3_000);
        let hovered = frame(&mut host, 3_000_000);
        assert_eq!(glass(&hovered), [(ctk_scene::GlassMode::CanvasBlur, false, 1.0), (ctk_scene::GlassMode::CanvasBlur, true, 1.0)],
            "hover steps the disc with hover glass");
        assert!(!tinted(&hovered), "hover shows glass, not a text tint");
        let _ = host.pointer_hover(None, 4_000);
        assert!(host.set_window_active(false));
        let inactive = frame(&mut host, 5_000_000_000);
        assert_eq!(glass(&inactive), [(ctk_scene::GlassMode::CanvasBlur, false, 1.0)], "an inactive window keeps the disc glass at full strength");
        let icon = inactive.scene.display_list.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::Icon { rect, effect, .. } if on_disc(rect) => Some(inactive.scene.effects.effective_opacity(*effect)), _ => None }).unwrap();
        assert!(icon < 1.0, "the glyph dims in an inactive window: {icon}");

        let breeze_vp = [1440.0, 900.0];
        let breeze_order = ctk::WindowControlOrder::from_decoration_layout(":minimize,maximize,close").unwrap();
        let breeze_chrome = WindowChromeState::from_flags(false, false, TiledEdges::default(), WindowCapabilities::default())
            .with_conventions(ctk::WindowConventions {
                corner_radius: ctk::BREEZE_WINDOW_CORNER_RADIUS,
                controls: ctk::WindowControlShape::Breeze,
                outline: true,
            });
        for dark in [false, true] {
            let (mut bhost, snap) = make_host_with_tabs(1);
            bhost.set_reduced_motion(true);
            bhost.set_window_chrome(breeze_chrome);
            bhost.set_window_control_order(breeze_order);
            let corner = snap.layout.workspace.layout.header.size.tile() * 0.5;
            let expected_radii = ctk_scene::Radii::new(0.0, 0.0, 0.0, corner);
            let mut bseq = 0;
            let mut bframe = |host: &mut WorkspaceHost, now| {
                let scene = host.build_scene(breeze_vp, 1.0, Some(dark), now);
                bseq += 1;
                host.record_submitted_scene(bseq);
                host.ack_scene_presented(bseq);
                scene
            };
            let rest = bframe(&mut bhost, 1_000);
            let group = WindowControlButton::ALL
                .into_iter()
                .map(|b| bhost.target_rect(TargetQuery::WindowControl(b)).expect("breeze control"))
                .reduce(Rect::union)
                .unwrap();
            let close = bhost.target_rect(TargetQuery::WindowControl(WindowControlButton::Close)).unwrap();
            let close_pt = [close.x + close.width * 0.5, close.y + close.height * 0.5];
            let backing_radii = |scene: &crate::BuiltScene| {
                scene.scene.display_list.commands.iter().find_map(|cmd| match *cmd {
                    DrawCmd::GlassPanel { rect, radii, .. } if rect == group => Some(radii),
                    _ => None,
                })
            };
            assert_eq!(backing_radii(&rest), Some(expected_radii), "dark={dark} rest: breeze desktop backing radii");
            let _ = bhost.pointer_hover(Some(close_pt), 2_000);
            let hovered = bframe(&mut bhost, 3_000_000);
            assert_eq!(backing_radii(&hovered), Some(expected_radii), "dark={dark} hover: breeze desktop backing radii");
            let _ = bhost.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, close_pt, breeze_vp, 4_000_000));
            let pressed = bframe(&mut bhost, 5_000_000);
            assert_eq!(backing_radii(&pressed), Some(expected_radii), "dark={dark} press: breeze desktop backing radii");
        }
    }

    #[test]
    fn a_title_whose_menu_a_press_closes_goes_from_open_to_hover_without_a_blank_frame() {
        let (mut host, _) = make_host_with_tabs(1);
        host.set_reduced_motion(true);
        let vp = [1400.0, 800.0];
        let mut seq = 0;
        let mut frame = |host: &mut WorkspaceHost, now| {
            let scene = host.build_scene(vp, 1.0, Some(true), now);
            seq += 1;
            host.record_submitted_scene(seq);
            host.ack_scene_presented(seq);
            scene
        };
        let _ = frame(&mut host, 1_000);
        let r = host.target_rect(TargetQuery::Menu(ApplicationMenu::File)).unwrap();
        let file = [r.x + r.width * 0.5, r.y + r.height * 0.5];
        let at = |rect: &ctk_scene::Rect| (rect.x - r.x).abs() < 0.01 && (rect.width - r.width).abs() < 0.01;
        let fill = |scene: &crate::BuiltScene| scene.scene.display_list.commands.iter().fold([0.0f32; 2], |[tint, glass], cmd| match cmd {
            DrawCmd::QuadSdf { rect, fill, .. } if at(rect) => [tint.max(fill[3]), glass],
            DrawCmd::GlassPanel { rect, tint: body, contrast: Some(c), .. } if at(rect) && c.step.is_some() => [tint, glass.max(body[3])],
            _ => [tint, glass],
        });
        let mouse = ctk::PointerSource::Mouse { button: MouseButton::Primary };
        let _ = host.pointer_hover(Some(file), 2_000);
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, file, vp, 2_010));
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, file, vp, 2_020));
        assert!(host.active_menu_popup().is_some());
        let _ = frame(&mut host, 3_000);
        let _ = host.presented_hover(Some((file, mouse, Default::default())), 4_000);
        let open = fill(&frame(&mut host, 1_000_000_000));
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, file, vp, 1_000_000_010));
        assert!(host.active_menu_popup().is_none());
        let mut lit = Vec::new();
        for now in [1_000_000_020, 1_030_000_000, 1_090_000_000, 2_000_000_000] {
            let _ = host.presented_hover(Some((file, mouse, Default::default())), now);
            lit.push(fill(&frame(&mut host, now)));
        }
        assert!(open[0] > 0.0 && open[1] == 0.0, "an open title shows the pressed tint without hover glass: {open:?}");
        assert_eq!(lit.last().unwrap()[1], 1.0, "the closed title under the pointer shows hover glass: {lit:?}");
        assert!(lit.iter().all(|[tint, glass]| tint.max(*glass) > 0.0), "no frame between open and hover is blank: {lit:?}");
    }

    #[test]
    fn menu_bar_press_on_the_open_title_closes_it_whether_a_click_or_hover_opened_it() {
        let (mut host, _) = make_host_with_tabs(1);
        let mut router = crate::tests::TestRouter::new();
        router.sync(host.build_scene([1400.0, 800.0], 1.0, Some(true), 1_000).scene.hit_regions);
        let center = |m| { let r = host.target_rect(TargetQuery::Menu(m)).unwrap(); [r.x + r.width * 0.5, r.y + r.height * 0.5] };
        let (file, edit, image) = (center(ApplicationMenu::File), center(ApplicationMenu::Edit), center(ApplicationMenu::Image));
        let mut ns = 2_000;
        let mut press = |host: &mut WorkspaceHost, pos| {
            ns += 10;
            let down = router.mouse(host, PointerPhase::Down, pos, [1400.0, 800.0], 1.0, ns);
            let up = router.mouse(host, PointerPhase::Up, pos, [1400.0, 800.0], 1.0, ns + 1);
            router.sync(host.build_scene([1400.0, 800.0], 1.0, Some(true), ns + 2).scene.hit_regions);
            (down, up)
        };
        let open = |host: &WorkspaceHost| match host.active_menu_popup().map(|m| &m.kind) {
            Some(ctk::PopupKind::Menu { menu: AppPopupKey::Application(menu), .. }) => Some(*menu), _ => None,
        };
        press(&mut host, file);
        assert_eq!(open(&host), Some(ApplicationMenu::File));
        press(&mut host, edit);
        assert_eq!(open(&host), Some(ApplicationMenu::Edit));
        press(&mut host, edit);
        assert_eq!(open(&host), None);
        press(&mut host, file);
        assert!(host.pointer_hover(Some(image), 3_000).popup_changed);
        assert_eq!(open(&host), Some(ApplicationMenu::Image));
        press(&mut host, image);
        assert_eq!(open(&host), None, "one press on the hover-switched title closes its menu");
        press(&mut host, file);
        let (down, up) = press(&mut host, [700.0, 500.0]);
        assert!(down.consumed && down.ops_besides_chrome().is_empty() && up.ops_besides_chrome().is_empty());
        assert_eq!(open(&host), None);
    }

    #[test]
    fn compact_workspace_and_overflow_publish_their_actual_menu_actions() {
        let mut session = make_session();
        for _ in 0..8 {
            session.dispatch(layer_ui::HeaderAction::Add { zone: HeaderZone::Right, before: None,
                item: HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::FitCanvas } },
            }.action()).unwrap();
        }
        let mut snap = snapshot_of(&mut session);
        let layout = Arc::make_mut(&mut snap.layout);
        layout.workspace_ready = true;
        layout.workspace_id = Some("first".into());
        layout.workspace_switcher = vec![
            layer_ui::WorkspaceChoice { id: "first".into(), name: "First workspace".into() },
            layer_ui::WorkspaceChoice { id: "second".into(), name: "Second workspace".into() },
        ];
        snap.workspace_switcher_menu = Some(Arc::new(layer_ui::ContextMenu {
            title: "Workspaces".into(),
            sections: vec![layout.workspace_switcher.iter().map(|choice| layer_ui::ContextMenuItem::command(
                choice.name.clone(), UiAction::WorkspaceManager { command: WorkspaceCommand::Switch { id: choice.id.clone() } })).collect()],
        }));
        let snap = Arc::new(snap);
        let geom = resolve_header_geometry(&snap, 480.0);
        let threshold = layer_ui_kit::CAPY_METRICS.header_compact_menu_threshold;
        assert_eq!(
            resolve_header_geometry(&snap, 3000.0).menu_presentation(&snap.layout.workspace.layout.header, threshold),
            layer_ui::HeaderMenuPresentation::MenuBar
        );
        assert!(matches!(
            geom.menu_presentation(&snap.layout.workspace.layout.header, threshold),
            layer_ui::HeaderMenuPresentation::MainMenu | layer_ui::HeaderMenuPresentation::Overflow { .. }
        ));
        let zone = geom.hidden.iter().position(|ids| ids.iter().any(|id| {
            snap.layout.workspace.layout.header.entry(*id).is_ok_and(|e| matches!(e.item, HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::FitCanvas } }))
        })).expect("hidden fit tool");
        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(true);
        host.update_snapshot(Arc::clone(&snap), 0);
        let _ = host.build_scene([480.0, 800.0], 1.0, Some(true), 10_000);
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);
        let _ = host.build_scene([3000.0, 800.0], 1.0, Some(true), 10_500);
        host.record_submitted_scene(2);
        assert!(resolve_header_geometry(&snap, 3000.0).hidden[zone].is_empty());
        let ov = part_node(&HeaderPart::Overflow { zone });
        let clicked = host.apply_accessibility_action(ActionRequest {
            action: Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: ov, data: None,
        }, 11_000);
        assert!(clicked.popup_changed);
        let popup = host.active_menu_popup().expect("overflow popup");
        assert!(matches!(&popup.kind, ctk::PopupKind::Menu { menu: AppPopupKey::HeaderOverflow { zone: actual }, .. } if *actual == zone));
        let hidden = popup.items.iter().find(|item| item.enabled && matches!(
            &item.action,
            Some(UiAction::Control { input: layer_ui::ControlInput::Activate { action, .. } })
                if matches!(action.as_ref(), UiAction::ActivateHeaderItem { id }
                    if snap.layout.workspace.layout.header.entry(*id).is_ok_and(|e| matches!(e.item, HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::FitCanvas } })))
        )).expect("enabled hidden fit command");
        let rect = hidden.rect;
        let selected = host.popup_pointer_click(host.menu_row_center(rect));
        let action = selected.into_ui_actions().next().expect("hidden header activation");
        session.dispatch(action).unwrap();
        assert!(host.active_menu_popup().is_none());
        let Some(MenuSource::Published(key)) = header_popup(&snap, Some(&geom), &HeaderPart::WorkspaceCompact) else { panic!("published workspace menu") };
        let menu = key.published_model(&snap).unwrap();
        assert_eq!(key, AppPopupKey::WorkspaceSwitcher);
        assert!(menu.sections.iter().flatten().any(|item| matches!(&item.action,
            Some(UiAction::WorkspaceManager { command: WorkspaceCommand::Switch { id } }) if id == "second")));
    }

    #[test]
    fn compact_workspace_toggle_keeps_open_and_refreshes_the_shared_action() {
        let mut session = make_session();
        let mut snap = snapshot_of(&mut session);
        let layout = Arc::make_mut(&mut snap.layout);
        layout.workspace_ready = true;
        layout.workspace_switcher = (0..6).map(|i| layer_ui::WorkspaceChoice {
            id: format!("ws-{i}"), name: format!("Long workspace name {i}"),
        }).collect();
        layout.workspace_id = Some("ws-0".into());
        let ws_id = layout.workspace.layout.header.entries().find(|e| e.item == HeaderItem::Workspaces).unwrap().id;
        let menu = |visible: bool| layer_ui::ContextMenu {
            title: "Workspaces".into(),
            sections: vec![vec![layer_ui::ContextMenuItem {
                selected: Some(!visible),
                ..layer_ui::ContextMenuItem::command("Long workspace name 1", UiAction::WorkspaceManager {
                    command: WorkspaceCommand::ShowInSwitcher { id: "ws-1".into(), visible }
                })
            }]],
        };
        snap.workspace_switcher_menu = Some(Arc::new(menu(true)));
        let width = (500..1400).step_by(20).map(|w| w as f32).find(|w| {
            let geom = resolve_header_geometry(&snap, *w);
            geom.compact.contains(&ws_id) && geom.items.iter().any(|item| item.id == ws_id)
        }).expect("compact workspace remains visible");
        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(true);
        let mut loading = snap.clone();
        Arc::make_mut(&mut loading.layout).workspace_ready = false;
        host.update_snapshot(Arc::new(loading), 0);
        let _ = host.build_scene([width, 800.0], 1.0, Some(false), 500);
        let compact = part_node(&HeaderPart::WorkspaceCompact);
        let (_, button) = host.build_accessibility_tree().nodes.into_iter().find(|(id, _)| *id == compact).unwrap();
        assert!(button.is_disabled());
        assert!(!host.focus_entries().iter().any(|entry| entry.node == compact));
        assert!(!button.supports_action(Action::Focus) && !button.supports_action(Action::Click));
        assert!(!host.apply_accessibility_action(ActionRequest {
            action: Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: compact, data: None,
        }, 750).popup_changed);
        host.update_snapshot(Arc::new(snap.clone()), 900);
        let _ = host.build_scene([width, 800.0], 1.0, Some(false), 1_000);
        assert!(host.focus_entries().iter().any(|entry| entry.node == compact));
        host.set_focused_a11y_node_keyboard(Some(compact));
        let key = |keysym| ctk::KeyPress { keysym, utf8: String::new(), modifiers: ctk::KeyModifiers::default() };
        assert!(host.key_event(&key(ctk::text_edit::KEYSYM_RETURN), 1_100).popup_changed);
        assert!(host.key_event(&key(ctk::text_edit::KEYSYM_ESCAPE), 1_200).popup_changed);
        assert_eq!(host.focused_a11y_node(), Some(compact));
        let clicked = host.apply_accessibility_action(ActionRequest {
            action: Action::Click, target_tree: accesskit::TreeId::ROOT,
            target_node: part_node(&HeaderPart::WorkspaceCompact), data: None,
        }, 2_000);
        assert!(clicked.popup_changed);
        let item = host.active_menu_popup().unwrap().items[0].rect;
        let point = host.menu_row_center(item);
        let out = host.popup_pointer_click(point);
        assert!(out.ui_actions().any(|a| matches!(a, UiAction::WorkspaceManager {
            command: WorkspaceCommand::ShowInSwitcher { visible: true, .. }
        })));
        assert!(host.active_menu_popup().is_some());
        snap.workspace_switcher_menu = Some(Arc::new(menu(false)));
        host.update_snapshot(Arc::new(snap), 3_000);
        assert_eq!(host.active_menu_popup().unwrap().items[0].selected, Some(ctk::ChoiceIndicator::Check(true)));
        let out = host.popup_pointer_click(point);
        assert!(out.ui_actions().any(|a| matches!(a, UiAction::WorkspaceManager {
            command: WorkspaceCommand::ShowInSwitcher { visible: false, .. }
        })));
    }

    #[test]
    fn wide_workspace_options_uses_distinct_shared_menu_and_restores_its_focus() {
        let mut session = make_session();
        let mut snap = snapshot_of(&mut session);
        let layout = Arc::make_mut(&mut snap.layout);
        layout.workspace_ready = true;
        layout.workspace_id = Some("first".into());
        layout.workspace_switcher = vec![layer_ui::WorkspaceChoice { id: "first".into(), name: "First".into() }];
        let action = UiAction::WorkspaceManager { command: WorkspaceCommand::ShowInSwitcher { id: "second".into(), visible: true } };
        snap.workspace_switcher_options = Some(Arc::new(layer_ui::ContextMenu {
            title: "Workspace options".into(),
            sections: vec![vec![layer_ui::ContextMenuItem::command("Other workspace", action.clone())]],
        }));
        let mut host = WorkspaceHost::new();
        host.update_snapshot(Arc::new(snap), 0);
        let _ = host.build_scene([1400.0, 800.0], 1.0, Some(true), 1_000);
        let options = host.build_accessibility_tree().nodes.into_iter().find(|(_, n)|
            n.author_id() == Some("workspace-switcher-options")).expect("wide options button");
        assert_eq!(options.1.bounds().unwrap().width(), 20.0);
        let node = options.0;
        host.set_focused_a11y_node_keyboard(Some(node));
        let key = |keysym| ctk::KeyPress { keysym, utf8: String::new(), modifiers: ctk::KeyModifiers::default() };
        assert!(host.key_event(&key(ctk::text_edit::KEYSYM_RETURN), 2_000).popup_changed);
        let popup = host.active_menu_popup().unwrap();
        assert!(matches!(&popup.kind, ctk::PopupKind::Menu { menu: AppPopupKey::WorkspaceOptions, .. }));
        assert_eq!(popup.items[0].action.as_ref(), Some(&action));
        assert!(host.key_event(&key(ctk::text_edit::KEYSYM_ESCAPE), 3_000).popup_changed);
        assert_eq!(host.focused_a11y_node(), Some(node));
    }

    #[test]
    fn act3_the_drawings_command_opens_the_selector_beside_the_drawing_tabs() {
        let mut session = make_session();
        let mut snap = snapshot_of(&mut session);
        let labels: Vec<_> = (1..=2).map(|id| layer_ui::DocumentTabLabel {
            id, title: format!("Drawing {id}"), location: String::new(), uri: None, export_uri: None, modified: false,
        }).collect();
        snap.drawing_selector_menu = Some(Arc::new(layer_ui::DrawingSelector::new(
            &labels, 1, &session.command(CommandId::NewDocument), session.localization(),
        ).context_menu()));
        let mut host = WorkspaceHost::new();
        host.update_snapshot(Arc::new(snap), 0);
        let _ = host.build_scene([1400.0, 800.0], 1.0, Some(true), 1000);
        assert!(host.open_drawing_selector(2000));
        assert!(matches!(&host.active_menu_popup().unwrap().kind, ctk::PopupKind::Menu { menu: AppPopupKey::DrawingSelector, .. }));
    }

    fn two_drawings(session: &mut UiSession<DummyRenderer>, modified: bool) -> UiSnapshot {
        let mut snap = snapshot_of(session);
        let labels = [(1, "Orchard".to_owned(), true), (2, "Forest ".repeat(30), modified)].map(|(id, title, modified)| layer_ui::DocumentTabLabel {
            id, title, location: String::new(), uri: None, export_uri: None, modified,
        });
        Arc::make_mut(&mut snap.document).tabs = labels.iter().map(|label| DocumentTab {
            id: label.id.to_string(), title: label.title.clone(), active: label.id == 2, modified: label.modified, location: String::new(), width: 1024, height: 768,
        }).collect();
        snap.drawing_selector_menu = Some(Arc::new(layer_ui::DrawingSelector::new(
            &labels, 2, &session.command(CommandId::NewDocument), session.localization(),
        ).context_menu()));
        snap
    }

    #[test]
    fn the_unsaved_dot_is_on_the_main_menu_or_the_overflow_exactly_while_no_drawing_name_is_shown() {
        use layer_ui::{HeaderMenuPresentation as M, WorkspacePreset as W};
        let mut places = Vec::new();
        for (preset, named, crowded) in [(W::Painter, false, false), (W::Painter, false, true), (W::Painter, true, false), (W::Painter, true, true), (W::Illustrator, true, false), (W::Photographer, true, false)] {
            for platform in [Platform::Gtk, Platform::Android, Platform::Mac] {
                let mut session = crate::tests::test_session_with_preset(platform, [1400, 800], preset);
                if named && preset == W::Painter {
                    session.dispatch(HeaderAction::Add { zone: HeaderZone::Right, before: None, item: HeaderItem::DocumentTitle }.action()).unwrap();
                }
                let first = snapshot_of(&mut session).layout.workspace.layout.header.entries().next().unwrap().id;
                for _ in 0..if crowded { 9 } else { 0 } {
                    session.dispatch(HeaderAction::Add { zone: HeaderZone::Left, before: Some(first),
                        item: HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::FitCanvas } } }.action()).unwrap();
                }
                let [clean, unsaved] = [false, true].map(|modified| Arc::new(two_drawings(&mut session, modified)));
                let [mut clean_host, mut host] = [&clean, &unsaved].map(|snap| {
                    let mut host = WorkspaceHost::new();
                    host.update_snapshot(Arc::clone(snap), 0);
                    host
                });
                let header = &unsaved.layout.workspace.layout.header;
                for (frame, width) in [1400., 640., 1400., 1200., 1000., 900., 800., 700., 640., 1400.].into_iter().enumerate() {
                    let case = format!("{preset:?} named {named} crowded {crowded} {platform:?} at {width}");
                    let now = 1_000 + frame as u64;
                    let [before, built] = [&mut clean_host, &mut host].map(|host| host.build_scene([width, 800.], 1., Some(true), now).scene.display_list.commands.clone());
                    let dots: Vec<_> = built.iter().filter_map(unsaved_dot).collect();
                    let geometry = host.latest_layout().header_geometry.clone().unwrap();
                    let is = |id: u32, kinds: &[HeaderItem]| header.entry(id).is_ok_and(|entry| kinds.contains(&entry.item));
                    let name = geometry.items.iter().any(|item| is(item.id, &[HeaderItem::DocumentTitle]));
                    let menu = geometry.menu_presentation(header, CAPY_METRICS.header_compact_menu_threshold);
                    let marked = match menu {
                        _ if name => None,
                        M::MainMenu => geometry.recovery.or_else(|| geometry.items.iter().find(|item| is(item.id, &[HeaderItem::Menu, HeaderItem::MenuLabels])).map(|item| item.bounds)),
                        M::Overflow { zone, .. } => geometry.overflow[zone.index()],
                        M::MenuBar | M::None => None,
                    }.map(layer_ui_kit::bounds_to_rect);
                    places.push((preset, platform, name, menu));
                    let measured: Vec<_> = geometry.measured_items(header).collect();
                    assert_eq!(unsaved.unsaved_mark(&measured, Some(menu)), unsaved.unsaved_mark(&geometry.items, Some(menu)), "{case}: the window title reads the measured bar");
                    assert_eq!(unsaved.unsaved_mark(&measured, Some(menu)) == Some(layer_ui::UnsavedMark::Window), platform == Platform::Mac && !name, "{case}");
                    assert_eq!(dots.len(), usize::from(marked.is_some()), "{case}: {menu:?}, name shown: {name}");
                    if let Some(tile) = marked {
                        assert!(tile.x + tile.width * 0.5 < dots[0].x && dots[0].max_x() < tile.max_x(), "{case}: {:?} in {tile:?}", dots[0]);
                        assert!(tile.y < dots[0].y && dots[0].max_y() < tile.y + tile.height * 0.5, "{case}: {:?} in {tile:?}", dots[0]);
                    }
                    let same = |command: &&DrawCmd| unsaved_dot(command).is_none() && !matches!(command, DrawCmd::TextRun(_));
                    assert_eq!(before.iter().filter(same).collect::<Vec<_>>(), built.iter().filter(same).collect::<Vec<_>>(), "{case}: nothing else moves");
                }
            }
        }
        let seen = |preset: W, platform: Platform, name: bool, menu: fn(&M) -> bool| places.iter().any(|(w, p, n, m)| (*w, *p, *n) == (preset, platform, name) && menu(m));
        assert!(seen(W::Painter, Platform::Gtk, false, |m| *m == M::MainMenu) && seen(W::Painter, Platform::Gtk, false, |m| matches!(m, M::Overflow { .. })));
        assert!(seen(W::Painter, Platform::Gtk, true, |m| *m == M::MainMenu) && seen(W::Illustrator, Platform::Gtk, true, |m| *m == M::MainMenu));
        assert!(places.iter().all(|(_, platform, _, menu)| (*platform == Platform::Mac) == (*menu == M::None)));
    }

    #[test]
    fn the_main_menu_starts_with_the_selected_drawing_and_its_save() {
        let unnamed = [[1180_u32, 820], [820, 1180], [960, 600]].into_iter().flat_map(|viewport| [(viewport, false, false), (viewport, false, true)]);
        for (viewport, named, modified) in unnamed.chain([([1180, 820], true, true)]) {
            let mut session = crate::tests::test_session_with_preset(Platform::Android, viewport, layer_ui::WorkspacePreset::Painter);
            if named { session.dispatch(HeaderAction::Add { zone: HeaderZone::Left, before: None, item: HeaderItem::DocumentTitle }.action()).unwrap(); }
            let measured = crate::measure_header_action(&snapshot_of(&mut session), viewport[0] as f32);
            session.dispatch(measured).unwrap();
            let snap = two_drawings(&mut session, modified);
            let case = format!("{viewport:?}, name in the header {named}, unsaved {modified}");
            let marked = modified && !named;
            let file = snap.application_menu(ApplicationMenu::File).unwrap().sections.concat();
            let save = file.into_iter().find(|item| item.action == Some(UiAction::Invoke { command: CommandId::SaveDocument })).unwrap();
            let menu = snap.main_menu().unwrap();
            let [name, row] = &menu.sections[0][..] else { panic!("two rows: {:?}", menu.sections[0]) };
            let title = format!("{}{}", if modified && named { "• " } else { "" }, "Forest ".repeat(30));
            assert_eq!((name.label.as_str(), name.hint.as_str()), (title.as_str(), "2"), "{case}");
            assert_eq!(row.icon_mark.as_deref(), marked.then_some("Unsaved drawing"), "{case}");
            assert_eq!(name.sections, snap.drawing_selector_menu.as_ref().unwrap().sections);
            assert_eq!(row.icon.as_deref(), Some("layer-save-document-symbolic"));
            assert_eq!(layer_ui::ContextMenuItem { icon: None, icon_mark: None, ..row.clone() }, save, "Save is the row of the File menu, lit or dimmed as it is there");
            assert_eq!(menu.sections[1..], snap.application_menu(ApplicationMenu::Primary).unwrap().sections);

            let mut host = WorkspaceHost::new();
            host.update_snapshot(Arc::new(snap), 0);
            let viewport = viewport.map(|side| side as f32);
            let _ = host.build_scene(viewport, 1.0, Some(true), 1_000);
            let button = host.target_rect(TargetQuery::MainMenu).unwrap();
            let point = [button.x + button.width * 0.5, button.y + button.height * 0.5];
            assert!(host.pointer_event(layer_ui::ContactPhase::Down, layer_ui::PointerButton::Primary, point, viewport, 2_000).popup_changed, "{viewport:?}");
            let popup = host.active_menu_popup().unwrap();
            let rows: Vec<_> = popup.items.iter().take(3).map(|item| (item.label.as_str(), item.rect)).collect();
            assert_eq!([rows[1].0, rows[2].0], ["Save", "File"], "{viewport:?}");
            assert_eq!(rows[0].0, title, "{case}");
            let painted = host.menu_scene(Some(true), 1.0).unwrap();
            assert_eq!(crate::tests::marked_icons(&painted.display_list.commands), if marked { vec!["layer-save-document-symbolic"] } else { vec![] }, "{case}");
            let body = host.target_rect(TargetQuery::PopupMenu).unwrap();
            assert!(body.width <= viewport[0] && body.y + rows[1].1.max_y() <= viewport[1], "{viewport:?}: {body:?} {rows:?}");
            let actions: Vec<_> = host.popup_pointer_click(host.menu_row_center(rows[1].1)).into_ui_actions().collect();
            assert_eq!(actions, [UiAction::Invoke { command: CommandId::SaveDocument }], "{viewport:?}");
            assert!(host.active_menu_popup().is_none(), "{viewport:?}: Save closes the menu");
        }
    }

    #[test]
    fn compact_document_selector_selects_and_closes_the_stable_drawing_id() {
        let mut session = make_session();
        let mut snap = snapshot_of(&mut session);
        let labels: Vec<_> = (1..=10).map(|id| layer_ui::DocumentTabLabel {
            id, title: format!("Drawing {id}"), location: String::new(), uri: None, export_uri: None, modified: id == 1,
        }).collect();
        Arc::make_mut(&mut snap.document).tabs = labels.iter().map(|label| DocumentTab {
            id: label.id.to_string(), title: label.title.clone(), active: label.id == 1, modified: label.modified, location: label.location.clone(), width: 1024, height: 768,
        }).collect();
        snap.drawing_selector_menu = Some(Arc::new(layer_ui::DrawingSelector::new(
            &labels, 1, &session.command(CommandId::NewDocument), session.localization(),
        ).context_menu()));
        let id = snap.layout.workspace.layout.header.entries().find(|e| e.item == HeaderItem::DocumentTitle).unwrap().id;
        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(true);
        host.update_snapshot(Arc::new(snap), 0);
        let _ = host.build_scene([1400.0, 800.0], 1.0, Some(true), 1000);
        let request = || ActionRequest { action: Action::Click, target_tree: accesskit::TreeId::ROOT,
            target_node: part_node(&HeaderPart::DrawingTabCompact { id }), data: None };
        for close in [false, true] {
            assert!(host.apply_accessibility_action(request(), 2000).popup_changed);
            let popup = host.active_menu_popup().unwrap();
            assert!(matches!(&popup.kind, ctk::PopupKind::Menu { menu: AppPopupKey::DrawingSelector, .. }));
            let row = popup.items.iter().find(|r| matches!(r.action, Some(UiAction::Phone {
                action: layer_ui::PhoneAction::Drawing { id: 2, close: value }
            }) if value == close)).unwrap().rect;
            let out = host.popup_pointer_click(host.menu_row_center(row));
            assert!(out.ops.iter().any(|op| match op {
                AppOutputOp::Action(SessionCommand::CloseDrawingTab(id)) => close && id == "2",
                AppOutputOp::Action(SessionCommand::SelectDrawingTab(id)) => !close && id == "2",
                _ => false,
            }));
        }
    }

    #[test]
    fn header_projection_changes_invalidate_once_without_per_frame_snapshot_hashing() {
        let mut session = make_session();
        session.dispatch(layer_ui::HeaderAction::Add {
            zone: HeaderZone::Right, before: None,
            item: HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::DrawingBrush } },
        }.action()).unwrap();
        let first = snapshot_of(&mut session);
        let mut host = WorkspaceHost::new();
        let vp = [1400., 800.];
        host.update_snapshot(Arc::new(first.clone()), 0);
        host.build_scene(vp, 1., Some(true), 0);
        let original = host.header_revision();
        let mut identical = first.clone();
        identical.header_items = first.header_items.to_vec().into();
        host.update_snapshot(Arc::new(identical.clone()), 1);
        host.build_scene(vp, 1., Some(true), 1);
        assert_eq!(host.header_revision(), original);
        let change = session.dispatch(UiAction::Invoke { command: CommandId::Move }).unwrap();
        let next = identical.publish_session(&mut session, change, 1);
        assert_ne!(identical.header_items, next.header_items);
        host.update_snapshot(Arc::new(next), 2);
        host.build_scene(vp, 1., Some(true), 2);
        assert!(host.header_revision() > original);
    }

    #[test]
    fn header_tool_tiles_track_disabled_fullscreen_exit_and_120ms_slide() {
        let mut session = make_session();
        let mut snap = snapshot_of(&mut session);
        let layout = Arc::make_mut(&mut snap.layout);
        let _ = layout.workspace.layout.header.add(HeaderZone::Right, None, &[HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Undo } }]);
        layout.fullscreen = true;
        let undo_id = snap.layout.workspace.layout.header.entries()
            .find(|e| e.item == HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Undo } }).unwrap().id;
        assert_eq!(header_tool_state(&snap, 999, HeaderItem::Fullscreen, None).0, "fullscreen-exit");
        assert!(!header_tool_state(&snap, undo_id, HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Undo } }, None).1);

        let mut drag = DocumentTabDragState::begin(
            "tab-1".into(), vec!["tab-1".into(), "tab-2".into()], [75.0, 18.0], Rect::new(0.0, 0.0, 300.0, 36.0), 6.0,
        ).unwrap();
        let _ = drag.pointer_move(&ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Move, [230.0, 18.0], [300.0, 36.0], 2_000));
        let mid = drag.interpolated_offsets(2_000 + 40_000_000);
        assert!(mid[1] < -10.0 && mid[1] > -150.0, "the neighbour springs toward its new slot: {mid:?}");
        let end = (0..).map(|frame| 2_000 + frame * 8_333_333).find(|now| !drag.slide_active_at(*now)).unwrap();
        assert!(end < 2_000 + 400_000_000 && (drag.interpolated_offsets(end)[1] + 153.0).abs() < 0.01, "and settles one tab and one gap over");
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Device { Mouse, Finger }

    struct TriggerRig { host: WorkspaceHost, viewport: [f32; 2], regions: ctk_scene::HitTestRegions, ns: u64, seq: u64 }

    impl TriggerRig {
        fn new(snap: &UiSnapshot, width: f32) -> Self {
            let mut host = WorkspaceHost::new();
            host.update_snapshot(Arc::new(snap.clone()), 0);
            let mut rig = Self { host, viewport: [width, 800.0], regions: ctk_scene::HitTestRegions::default(), ns: 1_000_000, seq: 0 };
            rig.frame(None);
            rig
        }
        fn frame(&mut self, sample: Option<([f32; 2], PointerSource, ctk::KeyModifiers)>) {
            self.ns += 1_000_000;
            let _ = self.host.presented_hover(sample, self.ns);
            self.regions = self.host.build_scene(self.viewport, 1.0, Some(true), self.ns).scene.hit_regions;
            self.seq += 1;
            self.host.record_submitted_scene(self.seq);
            self.host.ack_scene_presented(self.seq);
        }
        fn at(&self, part: &HeaderPart) -> [f32; 2] {
            let r = self.host.latest_layout().find_header_rect(|p| p == part).unwrap_or_else(|| panic!("{part:?} is mounted"));
            let at = [r.x + r.width * 0.5, r.y + r.height * 0.5];
            assert!(self.regions.opaque_at(at) && self.regions.window_part_at(at).is_none(), "{part:?} is presented chrome that takes the press");
            at
        }
        fn open(&self) -> Option<AppPopupKey> {
            self.host.active_menu_popup().and_then(|m| match &m.kind { ctk::PopupKind::Menu { menu, .. } => Some(menu.clone()), _ => None })
        }
        fn hover(&mut self, pos: [f32; 2]) {
            let (source, modifiers) = (PointerSource::Mouse { button: MouseButton::Primary }, ctk::KeyModifiers::default());
            self.ns += 1_000_000;
            let _ = self.host.pointer_hover_with(Some(pos), Some(source), modifiers, self.ns);
            self.frame(Some((pos, source, modifiers)));
        }
        fn press(&mut self, device: Device, pos: [f32; 2]) -> Vec<AppOutputOp> {
            let mouse = (pos, PointerSource::Mouse { button: MouseButton::Primary }, ctk::KeyModifiers::default());
            let sample = (device == Device::Mouse).then_some(mouse);
            if device == Device::Mouse { self.hover(pos); }
            if self.open().is_some()
                && !self.regions.opaque_hit_for(pos, ctk_scene::HitPointerKind::Mouse).is_some_and(|r| r.menu_trigger)
            {
                self.host.close_menu_popup();
                self.frame(sample);
                return Vec::new();
            }
            let mut ops = Vec::new();
            for phase in [PointerPhase::Down, PointerPhase::Up] {
                self.ns += 1_000_000;
                let event = match device {
                    Device::Mouse => PointerEvent::mouse(MouseButton::Primary, phase, pos, self.viewport, self.ns),
                    Device::Finger => PointerEvent::touch(7, phase, pos, self.viewport, self.ns),
                };
                ops.extend(self.host.dispatch_pointer_for_scene(event, self.seq, None).ops);
                self.frame(sample);
            }
            ops
        }
        fn select(&mut self, device: Device, row: Rect) -> Vec<AppOutputOp> {
            let at = self.host.menu_row_center(row);
            self.ns += 1_000_000;
            let ops = match device {
                Device::Mouse => self.host.popup_pointer_click(at).ops,
                Device::Finger => {
                    let mut ops = self.host.popup_touch(ctk::PointerSource::Touch { id: 9 }, PointerPhase::Down, at, self.ns, self.ns).ops;
                    ops.extend(self.host.popup_touch(ctk::PointerSource::Touch { id: 9 }, PointerPhase::Up, at, self.ns + 1, self.ns + 1).ops);
                    ops
                }
            };
            self.frame(None);
            ops
        }
    }

    #[test]
    fn every_header_popup_trigger_and_segmented_control_opens_switches_selects_and_closes_by_mouse_and_finger() {
        let mut session = make_session();
        let mut snap = snapshot_of(&mut session);
        let layout = Arc::make_mut(&mut snap.layout);
        layout.workspace_ready = true;
        layout.workspace_switcher = (0..2).map(|i| layer_ui::WorkspaceChoice { id: format!("ws-{i}"), name: format!("Space {i}") }).collect();
        layout.workspace_id = Some("ws-0".into());
        let ws_id = layout.workspace.layout.header.entries().find(|e| e.item == HeaderItem::Workspaces).unwrap().id;
        let show = |id: &str| UiAction::WorkspaceManager { command: WorkspaceCommand::ShowInSwitcher { id: id.into(), visible: true } };
        let menu = |title: &str, item: &str, action: UiAction| Some(Arc::new(layer_ui::ContextMenu {
            title: title.into(), sections: vec![vec![layer_ui::ContextMenuItem::command(item, action)]],
        }));
        snap.workspace_switcher_menu = menu("Workspaces", "Space 2", show("ws-2"));
        snap.workspace_switcher_options = menu("Workspace options", "Space 3", show("ws-3"));
        let labels: Vec<_> = (1..=10).map(|id| layer_ui::DocumentTabLabel {
            id, title: format!("Drawing {id}"), location: String::new(), uri: None, export_uri: None, modified: false,
        }).collect();
        Arc::make_mut(&mut snap.document).tabs = labels.iter().map(|label| DocumentTab {
            id: label.id.to_string(), title: label.title.clone(), active: label.id == 1, modified: false, location: String::new(), width: 1024, height: 768,
        }).collect();
        snap.drawing_selector_menu = Some(Arc::new(layer_ui::DrawingSelector::new(
            &labels, 1, &session.command(CommandId::NewDocument), session.localization(),
        ).context_menu()));
        let compact_at = |compact: bool| (500..1600).step_by(20).map(|w| w as f32).find(|w| {
            let geom = resolve_header_geometry(&snap, *w);
            geom.items.iter().any(|item| item.id == ws_id) && geom.compact.contains(&ws_id) == compact
        }).unwrap();
        let (wide, narrow) = (compact_at(false), compact_at(true));
        let tab_id = snap.layout.workspace.layout.header.entries().find(|e| e.item == HeaderItem::DocumentTitle).unwrap().id;
        let is_ui = |want: UiAction| move |op: &AppOutputOp, _: &UiAction| matches!(op, AppOutputOp::Action(SessionCommand::Ui { action: a, .. }) if *a == want);
        let same_ui = |op: &AppOutputOp, row: &UiAction| matches!(op, AppOutputOp::Action(SessionCommand::Ui { action: a, .. }) if a == row);
        let select_tab = |op: &AppOutputOp, _: &UiAction| matches!(op, AppOutputOp::Action(SessionCommand::SelectDrawingTab(id)) if id == "2");
        type Expect<'a> = Box<dyn Fn(&AppOutputOp, &UiAction) -> bool + 'a>;
        type Case<'a> = (&'a str, f32, HeaderPart, Option<(HeaderPart, AppPopupKey)>, AppPopupKey, Expect<'a>);
        let cases: Vec<Case> = vec![
            ("application menus", wide, HeaderPart::MenuButton(ApplicationMenu::File),
                Some((HeaderPart::MenuButton(ApplicationMenu::Edit), AppPopupKey::Application(ApplicationMenu::Edit))),
                AppPopupKey::Application(ApplicationMenu::File), Box::new(same_ui)),
            ("workspace options", wide, HeaderPart::WorkspaceOptions, None, AppPopupKey::WorkspaceOptions, Box::new(is_ui(show("ws-3")))),
            ("compact workspace switcher", narrow, HeaderPart::WorkspaceCompact, None, AppPopupKey::WorkspaceSwitcher, Box::new(is_ui(show("ws-2")))),
            ("drawing tab menu", wide, HeaderPart::DrawingTabCompact { id: tab_id }, None, AppPopupKey::DrawingSelector, Box::new(select_tab)),
        ];
        let outside = [wide * 0.5, 500.0];
        for device in [Device::Mouse, Device::Finger] {
            for (name, width, owner, sibling, key, expect) in &cases {
                let case = format!("{name} by {device:?}");
                let mut rig = TriggerRig::new(&snap, *width);
                let at = rig.at(owner);
                rig.press(device, at);
                assert_eq!(rig.open().as_ref(), Some(key), "{case}: a press on the owner opens its menu");
                if let Some((sibling, sibling_key)) = sibling {
                    let sibling_at = rig.at(sibling);
                    if device == Device::Mouse {
                        rig.hover(sibling_at);
                        assert_eq!(rig.open().as_ref(), Some(sibling_key), "{case}: hovering a menubar sibling switches");
                        rig.press(device, sibling_at);
                        assert_eq!(rig.open(), None, "{case}: a press on the hover-switched sibling closes it");
                    } else {
                        rig.press(device, sibling_at);
                        assert_eq!(rig.open().as_ref(), Some(sibling_key), "{case}: a press on a sibling switches");
                    }
                    rig.press(device, at);
                    assert_eq!(rig.open().as_ref(), Some(key), "{case}: a press on the owner from its sibling opens it again");
                }
                let rows = rig.host.active_menu_popup().unwrap().items.iter()
                    .filter_map(|row| row.enabled.then(|| row.action.clone().map(|a| (row.rect, a))).flatten()).collect::<Vec<_>>();
                let (row, action) = rows.iter().find(|(_, a)| !matches!(a, UiAction::Phone { action: layer_ui::PhoneAction::Drawing { close: true, .. } }) && match key {
                    AppPopupKey::DrawingSelector => matches!(a, UiAction::Phone { action: layer_ui::PhoneAction::Drawing { id: 2, .. } }),
                    _ => true,
                }).cloned().unwrap_or_else(|| panic!("{case}: an actionable row"));
                let ops = rig.select(device, row);
                assert!(ops.iter().any(|op| expect(op, &action)), "{case}: selecting {action:?} sends its command, got {ops:?}");
                if rig.open().is_none() { rig.press(device, at); }
                assert_eq!(rig.open().as_ref(), Some(key), "{case}: the owner reopens after a selection");
                rig.press(device, at);
                assert_eq!(rig.open(), None, "{case}: a press on the owner closes its menu");
                rig.press(device, at);
                assert_eq!(rig.open().as_ref(), Some(key), "{case}: the owner reopens after it closed its menu");
                let ops = rig.press(device, outside);
                assert_eq!(rig.open(), None, "{case}: a press outside closes the menu");
                assert!(ops.iter().all(|op| matches!(op, AppOutputOp::Action(SessionCommand::Chrome { .. }))), "{case}: the outside press only closes, got {ops:?}");
                rig.press(device, at);
                assert_eq!(rig.open().as_ref(), Some(key), "{case}: the owner reopens after an outside press");
            }
            let mut rig = TriggerRig::new(&snap, wide);
            for id in ["ws-1", "ws-0"] {
                let at = rig.at(&HeaderPart::WorkspaceSwitch { id: id.into() });
                let ops = rig.press(device, at);
                let want = UiAction::WorkspaceManager { command: WorkspaceCommand::Switch { id: id.into() } };
                assert!(ops.iter().any(|op| matches!(op, AppOutputOp::Action(SessionCommand::Ui { action: a, .. }) if *a == want)),
                    "workspace choice {id} by {device:?} switches, got {ops:?}");
            }
            let options = rig.at(&HeaderPart::WorkspaceOptions);
            rig.press(device, options);
            assert_eq!(rig.open(), Some(AppPopupKey::WorkspaceOptions));
            let choice = rig.at(&HeaderPart::WorkspaceSwitch { id: "ws-1".into() });
            rig.press(device, choice);
            assert_eq!(rig.open(), None, "a workspace choice pressed by {device:?} beside the open options menu closes it");
            let ops = rig.press(device, choice);
            let want = UiAction::WorkspaceManager { command: WorkspaceCommand::Switch { id: "ws-1".into() } };
            assert!(ops.iter().any(|op| matches!(op, AppOutputOp::Action(SessionCommand::Ui { action: a, .. }) if *a == want)),
                "the next {device:?} press on a workspace choice switches, got {ops:?}");
        }
    }

    #[test]
    fn mac_titlebar_safe_area_does_not_shift_left_side_menus_right() {
        let vp = [1400.0_f32, 900.0_f32];
        let mut session = test_session_for_viewport(Platform::Mac, [1400, 900]);
        let snap = Arc::new(snapshot_of(&mut session));

        let mut host = WorkspaceHost::with_platform(Platform::Mac);
        let mut chrome = WindowChromeState::default();
        chrome.insets.titlebar_controls = ctk::EdgeInsets { left: 78.0, top: 0.0, right: 0.0, bottom: 0.0 };
        host.set_window_chrome(chrome);
        host.update_snapshot(snap, 1);
        let _ = host.build_scene(vp, 1.0, Some(true), 10);
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);

        let capy = host.target_rect(TargetQuery::Zen).expect("Mac Capy icon in header");
        assert!(capy.x >= 78.0, "Mac Capy icon must clear titlebar controls: {capy:?}");
        let center = [capy.x + capy.width * 0.5, capy.y + capy.height * 0.5];
        let out = host.secondary_click_for_scene(
            ctk::SecondaryClickEvent {
                source: PointerSource::Mouse { button: MouseButton::Secondary },
                pos: center,
                modifiers: ctk::KeyModifiers::default(),
                now_ns: 20,
            },
            1,
            None,
        );
        assert!(out.consumed);
        let built = host.build_scene(vp, 1.0, Some(true), 500_000_000);
        let pane = built.scene.hit_regions.menu().expect("Capy context menu").panes[0].outline.rect;
        let expected = host.active_menu_popup().unwrap().placed_rect(Rect::from_size(vp));
        assert_eq!(host.popup_viewport(), Rect::from_size(vp), "titlebar controls must not inset popup viewport (pane={pane:?}, expected={expected:?}, capy={capy:?})");
        assert!((pane.x - expected.x).abs() < 0.5, "Capy menu shifted right by titlebar controls: got {pane:?}, expected {expected:?} (capy={capy:?})");
    }

    #[test]
    fn mac_header_and_gallery_bar_clear_titlebar_controls() {
        use layer_ui::gallery::{GalleryRoute, GalleryView, ScreenMode};
        use layer_ui_kit::components::gallery::GalleryPart;

        let vp = [1400.0_f32, 900.0_f32];
        let mut session = test_session_for_viewport(Platform::Mac, [1400, 900]);
        let editor_snap = Arc::new(snapshot_of(&mut session));
        let mut gallery_snap = (*editor_snap).clone();
        gallery_snap.gallery = Arc::new(GalleryView {
            screen: ScreenMode::Gallery,
            route: GalleryRoute::Root,
            ..GalleryView::default()
        });
        let gallery_snap = Arc::new(gallery_snap);

        let mut bare = WorkspaceHost::with_platform(Platform::Mac);
        bare.set_accessibility_active(true);
        bare.update_snapshot(Arc::clone(&editor_snap), 1);
        let _ = bare.build_scene(vp, 1.0, Some(true), 10);
        let bare_header_capy = bare.target_rect(TargetQuery::Zen).expect("bare Mac header Capy");
        assert!(bare_header_capy.x < 78.0, "bare header starts left of traffic lights: {bare_header_capy:?}");

        let mut host = WorkspaceHost::with_platform(Platform::Mac);
        host.set_accessibility_active(true);
        let mut chrome = WindowChromeState::default();
        chrome.insets.titlebar_controls = ctk::EdgeInsets { left: 78.0, top: 0.0, right: 0.0, bottom: 0.0 };
        host.set_window_chrome(chrome);
        host.update_snapshot(editor_snap, 1);
        let _ = host.build_scene(vp, 1.0, Some(true), 10);
        let inset_header_capy = host.target_rect(TargetQuery::Zen).expect("inset Mac header Capy");
        assert!(inset_header_capy.x >= 78.0, "Mac header must clear titlebar_controls.left: {inset_header_capy:?}");

        let gallery_capy_x = |h: &mut WorkspaceHost| {
            h.update_snapshot(Arc::clone(&gallery_snap), 2);
            let _ = h.build_scene(vp, 1.0, Some(true), 500_000_000);
            let tree = h.build_accessibility_tree();
            let node = GalleryPart::Capy.node();
            tree.nodes
                .into_iter()
                .find(|(id, _)| *id == node)
                .and_then(|(_, n)| n.bounds())
                .expect("gallery Capy button bounds")
                .x0 as f32
        };
        let bare_gallery_x = gallery_capy_x(&mut bare);
        let inset_gallery_x = gallery_capy_x(&mut host);
        assert!(bare_gallery_x < 78.0, "bare gallery bar starts left of traffic lights: {bare_gallery_x}");
        assert!(inset_gallery_x >= 78.0, "Mac gallery bar must clear titlebar_controls.left: {inset_gallery_x}");
        assert_eq!(host.popup_viewport(), Rect::from_size(vp));
    }
}
