use ctk::paint::{ButtonParent, MountedButton};
use accesskit::{Action, ActionRequest, HasPopup, Node, NodeId, Rect as AkRect, Role};
use ctk::a11y::{ak_rect, container_node, labeled_button, toggle_button};
use ctk::{
    Components, FocusEntry, FocusScopeId, Interaction, LocalHit, MouseButton, MountId, PartTable,
    PointerEvent, PointerPhase, PointerSource, PressGrant, Update, WindowCommand,
    WindowControls, WindowOutcome, button_pointer_update, hash_key,
};
pub use ctk::{
    FLOATING_WINDOW_CORNER_RADIUS, TiledEdges, WINDOW_CONTROL_SPACING, WindowCapabilities,
    WindowChromeState, WindowControlLabels, WindowControlMetrics,
};
use ctk_scene::{CursorIcon, Radii, Rect, ShapeKind};
use layer_ui::{
    ApplicationMenu, Battery, CommandId, DocumentTabs, DrawerAnchor,
    HeaderGeometry, HeaderItem, HeaderSize, Localizer, MessageId,
    UiAction, UiSnapshot, WorkspaceCommand,
};
use layer_ui_kit::components::header::{
    DocumentTabDragState, DocumentTabDragStep, DocumentTabDragVisual, DocumentTabDropOutcome,
    DocumentTabsSpec, HEADER_OVERFLOW_ICON,
    HeaderMenuBarSpec, HeaderToolTileSpec, WorkspaceSwitcherSpec, WorkspaceSwitcherTarget, header_menu_item_width,
    header_workspace_item_width, paint_battery_glyph, paint_document_tabs, paint_header_clock,
    paint_header_menu_bar, paint_header_tool_tile, paint_workspace_switcher, paint_zen_button,
};
pub use layer_ui_kit::components::header::{
    window_control_labels, window_control_metrics, window_control_buttons, resolve_header_geometry,
    resolve_header_geometry_with_status, resolve_header_geometry_with_chrome, resolve_header_geometry_with_metrics, resolve_header_geometry_with_order,
};
use layer_ui_kit::components::surface::{GlassState, header_fallback_surface, header_pill};
use layer_ui_kit::{
    CapySurface, CapyWindowControl, bounds_to_rect, metrics::header::*,
};
use crate::a11y::{
    DRAWING_TABS_NODE_ID, DRAWING_WORKSPACE_ROOT_NODE_ID, HEADER_MENU_BASE,
    HEADER_NODE_ID, WINDOW_CLOSE_NODE_ID, WINDOW_MAXIMIZE_NODE_ID, WINDOW_MINIMIZE_NODE_ID,
    ZEN_NODE_ID, labeled_tab, union_non_empty,
};
use crate::{
    glass::GlassSurfaceId, hit::{ComponentKey, WindowControlButton},
    host::{CapyEventCtx, HostState},
    overlays::open_app_menu_in, panels::AppIntent, popup::AppPopupKey,
    retained::CapyPaintCtx,
    scene::{BuildInputs, CapyComponent},
};

const POLICY_DRAG_SLOP: f32 = 4.0;
const POLICY_PREVIEW_BATTERY_PERCENT: u32 = 100;

const WINDOW_CONTROL_NODES: [NodeId; 3] = [WINDOW_MINIMIZE_NODE_ID, WINDOW_MAXIMIZE_NODE_ID, WINDOW_CLOSE_NODE_ID];
const MENU_IDS: [&str; 9] = [
    "application-menu-file", "application-menu-edit", "application-menu-image", "application-menu-layer",
    "application-menu-select", "application-menu-filter", "application-menu-view",
    "application-menu-window", "application-primary-menu",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeaderPart {
    DragRegion, WindowControl(WindowControlButton), ZenButton, MenuButton(ApplicationMenu),
    Item { id: u32, item: HeaderItem }, DrawingTab { id: String }, DrawingTabClose { id: String },
    WorkspaceSwitch { id: String }, WorkspaceCompact, WorkspaceOptions, DrawingTabCompact { id: u32 },
    Overflow { zone: usize },
}
impl HeaderPart {
    pub fn part_key(&self) -> u64 {
        match self {
            Self::DragRegion => hash_key(1u8), Self::WindowControl(b) => hash_key((2u8, *b)),
            Self::ZenButton => hash_key(3u8),
            Self::MenuButton(m) => hash_key((4u8, std::mem::discriminant(m))),
            Self::Item { id, .. } => hash_key((5u8, *id)),
            Self::DrawingTab { id } => hash_key((6u8, id.as_str())),
            Self::WorkspaceSwitch { id } => hash_key((7u8, id.as_str())),
            Self::DrawingTabClose { id } => hash_key((8u8, id.as_str())),
            Self::WorkspaceCompact => hash_key(9u8),
            Self::WorkspaceOptions => hash_key(12u8),
            Self::DrawingTabCompact { id } => hash_key((10u8, *id)),
            Self::Overflow { zone } => hash_key((11u8, *zone)),
        }
    }
}

fn reg(parts: &mut PartTable<HeaderPart>, mount: MountId, part: HeaderPart) -> LocalHit {
    parts.register_hit(mount, part.part_key(), part)
}
fn part_node(part: &HeaderPart) -> NodeId {
    match part {
        HeaderPart::ZenButton => ZEN_NODE_ID,
        HeaderPart::WindowControl(button) => WINDOW_CONTROL_NODES[button.index()],
        HeaderPart::MenuButton(menu) => menu_node_id(*menu),
        HeaderPart::DrawingTab { id } => crate::a11y::drawing_tab_node_id(id),
        _ => ctk::a11y::keyed_node(HEADER_MENU_BASE, part.part_key()),
    }
}

pub(crate) fn header_popup(snap: &UiSnapshot, geom: Option<&HeaderGeometry>, part: &HeaderPart) -> Option<(AppPopupKey, layer_ui::ContextMenu)> {
    use {HeaderItem as I, HeaderPart as P};
    match part {
        P::Item { id, item: I::Tool { .. } } => {
            let model = snap.header_menus.iter().find(|(key, _)| key == id)?.1.clone();
            Some((AppPopupKey::ContextMenu(hash_key(("header", *id))), model))
        }
        P::WorkspaceCompact => Some((AppPopupKey::WorkspaceSwitcher, snap.workspace_switcher_menu.as_deref()?.clone())),
        P::WorkspaceOptions => Some((AppPopupKey::WorkspaceOptions, snap.workspace_switcher_options.as_deref()?.clone())),
        P::DrawingTabCompact { .. } => Some((AppPopupKey::DrawingSelector, snap.drawing_selector_menu.as_deref()?.clone())),
        P::Overflow { zone } => Some((AppPopupKey::HeaderOverflow { zone: *zone }, snap.header_overflow_menu(geom?, *zone)?)),
        _ => None,
    }
}

fn control_enabled(s: &HostState, p: &HeaderPart) -> bool {
    let Some(snap) = s.snapshot.as_deref() else { return false; };
    match p {
        HeaderPart::WorkspaceSwitch { .. } | HeaderPart::WorkspaceCompact | HeaderPart::WorkspaceOptions => snap.layout.workspace_ready,
        HeaderPart::Item { id, item } => {
            let (_, enabled, _, _, variants) = header_tool_state(snap, *id, *item, s.window_chrome.chrome(), None);
            enabled || variants
        }
        _ => true,
    }
}
fn control_intent(s: &HostState, p: &HeaderPart, hit: LocalHit, anchor: Rect) -> Option<AppIntent> {
    use HeaderPart as P;
    if let P::WindowControl(button) = p { return Some(AppIntent::Window(button.command())); }
    let snap = s.snapshot.as_deref()?;
    if !control_enabled(s, p) { return None; }
    let opener = Some((hit.mount, Some(part_node(p))));
    if let Some((key, model)) = header_popup(snap, s.header_geometry.as_ref(), p) {
        return Some(AppIntent::OpenContextMenu { key, model, anchor, opener });
    }
    Some(match p {
        P::MenuButton(menu) => AppIntent::OpenAppMenu { menu: *menu, anchor, opener },
        P::DrawingTab { id } => AppIntent::SelectDrawingTab(id.clone()),
        P::DrawingTabClose { id } => AppIntent::CloseDrawingTab(id.clone()),
        P::WorkspaceSwitch { id } => AppIntent::Ui(UiAction::WorkspaceManager {
            command: WorkspaceCommand::Switch { id: id.clone() },
        }),
        P::Item { id, item } => AppIntent::Ui(item.activation(*id)?),
        P::ZenButton => AppIntent::Ui(UiAction::Invoke { command: CommandId::ZenMode }),
        _ => return None,
    })
}

pub(crate) fn menu_node_id(menu: ApplicationMenu) -> NodeId { NodeId(HEADER_MENU_BASE + menu_idx(menu) as u64) }
fn menu_idx(menu: ApplicationMenu) -> usize {
    ApplicationMenu::ALL.iter().position(|m| *m == menu).unwrap_or(8)
}
fn push_a11y(out: &mut CapyPaintCtx<'_>, ch: &mut Vec<NodeId>, id: NodeId, f: impl FnOnce() -> Node) {
    if out.declares_a11y() && !ch.contains(&id) { out.a11y(None, id, f); ch.push(id); }
}
fn focus_part(out: &mut CapyPaintCtx<'_>, mount: MountId, part: &HeaderPart, enabled: bool) {
    if enabled {
        out.register_focus(FocusEntry { node: part_node(part), mount, part_key: part.part_key(), scope: FocusScopeId::ROOT, takes_text: false, takes_space: true });
    }
}
#[allow(clippy::too_many_arguments)]
fn bind_button(
    out: &mut CapyPaintCtx<'_>, parts: &mut PartTable<HeaderPart>, mount: MountId,
    part: HeaderPart, rect: Rect, visible: bool, enabled: bool, children: &mut Vec<NodeId>, make_node: impl FnOnce() -> Node,
) -> Interaction {
    let node = part_node(&part);
    let cursor = CursorIcon::Default;
    let hit = reg(parts, mount, part);
    if !visible { return out.interaction_for_owned(&ComponentKey::Header, &hit, Some(node)); }
    MountedButton { hit, node, cursor, enabled }.bind(out, ComponentKey::Header, rect, ButtonParent::Children(children), make_node)
}
fn popup_button(name: impl Into<String>, label: impl Into<String>, rect: Rect) -> Node {
    let mut node = labeled_button(name, label, rect);
    node.set_has_popup(HasPopup::Menu);
    node
}
fn menu_button_node(loc: &Localizer, menu: ApplicationMenu, rect: Rect) -> Node {
    popup_button(MENU_IDS[menu_idx(menu)], menu.localized_label(loc).as_ref(), rect)
}
pub(crate) fn window_control_probes(mount: MountId) -> [LocalHit; 3] {
    WindowControlButton::ALL.map(|b| LocalHit::probe(mount, HeaderPart::WindowControl(b).part_key()))
}
pub(crate) fn hover_switch_app_menu(
    components: &mut Components<CapyComponent>, state: &mut HostState, layout: &crate::host::LayoutTree, pos: [f32; 2],
    now_ns: u64, out: &mut WindowOutcome<AppIntent>,
) -> bool {
    let Some(AppPopupKey::Application(open_menu)) = state.popups.open_menu_key() else { return false };
    let open_menu = *open_menu;
    let Some((_, hit, hit_rect)) = layout.hits.hit_test(pos) else { return false };
    if !components.mounts().is_live(hit.mount) { return false; }
    let Some(HeaderPart::MenuButton(hovered)) = layout.parts.header(*hit) else { return false };
    if !ApplicationMenu::switches_on_hover(Some(open_menu), hovered) { return false; }
    let opener = Some((hit.mount, Some(menu_node_id(hovered))));
    components.clear_hover_for(&ComponentKey::Header);
    open_app_menu_in(components, state, hovered, hit_rect, now_ns, opener, out)
}

struct HeaderPaintFrame {
    theme: layer_ui_kit::CapyTheme,
    viewport: [f32; 2],
    chrome: WindowChromeState,
    window_control_states: [Interaction; 3],
    window_control_order: ctk::WindowControlOrder,
    system_status: layer_ui_kit::components::header::SystemStatus,
    zen_effect: ctk_scene::EffectId,
}

#[allow(clippy::too_many_arguments)]
fn paint_window_controls(
    out: &mut CapyPaintCtx<'_>, parts: &mut PartTable<HeaderPart>, mount: MountId, f: &HeaderPaintFrame,
    size: HeaderSize, emit_hits: bool, loc: &Localizer, ch: &mut Vec<NodeId>,
) -> Rect {
    let labels = std::cell::LazyCell::new(|| window_control_labels(loc));
    WindowControls {
        class_standard: CapyWindowControl::Standard, class_close: CapyWindowControl::Close,
        metrics: window_control_metrics(size), viewport_width: f.viewport[0], chrome: f.chrome, states: f.window_control_states, emit_hits,
    }.paint_ordered(out, &f.theme, f.window_control_order, |out, button, rect| {
        bind_button(out, parts, mount, HeaderPart::WindowControl(button), rect, true, true, ch,
            || ctk::a11y::action_button(labels.label_for(button, f.chrome.maximized), rect));
    })
}

fn header_tool_state(
    snap: &UiSnapshot, id: u32, item: HeaderItem, chrome: WindowChromeState, open_menu: Option<ApplicationMenu>,
) -> (&str, bool, bool, bool, bool) {
    let drawer_open = snap.customization.drawer.as_ref().is_some_and(|d| d.anchor == DrawerAnchor::Header { id });
    match item {
        HeaderItem::Menu => ("menu", true, open_menu == Some(ApplicationMenu::Primary), false, false),
        HeaderItem::Settings => ("settings", true, snap.settings.settings_open, drawer_open, false),
        HeaderItem::Fullscreen => {
            let fs = chrome.fullscreen || snap.layout.fullscreen;
            (if fs { "fullscreen-exit" } else { "fullscreen-enter" }, true, fs, false, false)
        }
        HeaderItem::Tool { control } => snap.header_items.iter().find(|item| item.id == id)
            .map_or((control.icon(), false, false, drawer_open, control.has_variants()), |view|
                (view.icon, view.enabled, view.selected, drawer_open, view.has_variants)),
        _ => ("menu", true, false, false, false),
    }
}

enum HeaderPress {
    Tab(DocumentTabDragState, Option<PressGrant>),
    MiddleClose(String),
    Zen([f32; 2], Option<PressGrant>),
}

#[derive(Default)]
pub(crate) struct HeaderComponent {
    press: Option<HeaderPress>,
    tab_strip_rect: Rect,
    slide_active: bool,
}
impl HeaderComponent {
    fn tab_drag(&self) -> Option<&DocumentTabDragState> {
        match self.press.as_ref() {
            Some(HeaderPress::Tab(drag, _)) => Some(drag),
            _ => None,
        }
    }
    pub(crate) fn has_active_slide(&self) -> bool { self.slide_active }
    pub(crate) fn has_tab_drag(&self) -> bool { self.tab_drag().is_some() }

    pub(crate) fn build(&mut self, inputs: &mut BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>) {
        (self.tab_strip_rect, self.slide_active) = self.paint(inputs, out);
    }

    pub(crate) fn paint(&self, inputs: &mut BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>) -> (Rect, bool) {
        let Some(mount) = out.mount_id(&ComponentKey::Header) else { return (Rect::ZERO, false) };
        let layout = inputs.read_shared(|ctx| ctx.frame().snapshot.map(|s| s.layout.clone()));
        let settings = inputs.read_shared(|ctx| ctx.frame().snapshot.map(|s| s.settings.clone()));
        let geometry = inputs.read_ref(|ctx| ctx.frame().header_geometry);
        let f = HeaderPaintFrame {
            theme: inputs.read(|ctx| ctx.frame().theme),
            viewport: inputs.read(|ctx| ctx.frame().viewport),
            chrome: inputs.read(|ctx| ctx.frame().chrome),
            window_control_states: inputs.read(|ctx| ctx.frame().window_control_states),
            window_control_order: inputs.read(|ctx| ctx.frame().window_control_order),
            system_status: inputs.read(|ctx| ctx.frame().system_status.clone()),
            zen_effect: inputs.read(|ctx| ctx.frame().zen_effect),
        };
        let loc = settings.as_ref().map(|s| s.localization.clone())
            .unwrap_or_else(|| Localizer::shared(layer_ui::UiLanguage::English));
        let mut parts = PartTable::new();
        let mut ch = Vec::new();
        let mut tab_strip_rect = Rect::ZERO;
        let drag = self.tab_drag();
        let now_ns = drag.map_or(0, |_| inputs.read(|ctx| ctx.frame().now_ns));
        let bounds = if let (Some(layout), Some(settings), Some(geom)) = (layout.as_deref(), settings.as_deref(), geometry.as_ref()) {
            paint_header_into(inputs, &f, layout, settings, geom, &mut parts, mount, out, &mut ch, drag, now_ns, &mut tab_strip_rect)
        } else {
            let (m, sz) = (&f.theme.metrics, HeaderSize::Small);
            let strip = Rect::new(0.0, 0.0, f.viewport[0], sz.height());
            if !strip.is_empty() { out.hit_unconditional(strip, reg(&mut parts, mount, HeaderPart::DragRegion)); }
            let i = m.header_fallback_inset;
            let fb = Rect::new(i, i, (f.viewport[0] - i * 2.0).max(FALLBACK_MIN_WIDTH), m.header_fallback_height);
            header_fallback_surface(out, &f.theme, fb);
            let wc = paint_window_controls(out, &mut parts, mount, &f, sz, true, &loc, &mut ch);
            union_non_empty(fb, wc)
        };
        inputs.publish((mount, parts), |ctx, (mount, parts)| ctx.state().parts_builder.put_header(mount, parts));
        out.set_base_rect(bounds, false);
        if out.declares_a11y() && !ch.is_empty() {
            let h = geometry.as_ref().map_or(A11Y_FALLBACK_HEIGHT, |g| g.size.height());
            let rect = AkRect::new(0.0, 0.0, f64::from(f.viewport[0]), f64::from(h));
            let label = loc.text(MessageId::NATIVE_HEADER_APPLICATION_HEADER);
            out.a11y(Some(DRAWING_WORKSPACE_ROOT_NODE_ID), HEADER_NODE_ID, || {
                container_node(Role::Toolbar, "title-bar", label.as_ref(), rect, ch)
            });
        }
        (tab_strip_rect, drag.is_some_and(|d| d.slide_active_at(now_ns)))
    }
    pub(crate) fn handle_pointer(
        &mut self, ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, hit_rect: Rect,
        event: &PointerEvent, interaction: Interaction,
    ) -> Update<AppIntent> {
        use HeaderPart as P;
        let part = hit.and_then(|h| ctx.parts().header(h));
        let (down, hovered) = (event.phase == PointerPhase::Down, interaction.contains(Interaction::HOVER));
        if let Some(u) = self.handle_press(ctx.state(), part.as_ref(), event, hovered) { return u; }
        if let (Some(p), Some(hit)) = (part.as_ref(), hit)
            && !matches!(p, P::WindowControl(_) | P::DragRegion)
        {
            if down && !control_enabled(ctx.state(), p) { return Update::consumed(); }
            let intent = || control_intent(ctx.state(), p, hit, if hit_rect.is_empty() {
                ctx.hits().iter().find_map(|(rect, hit)| ctx.layout().parts.header(*hit).filter(|part| part == p).map(|_| *rect)).unwrap_or(hit_rect)
            } else { hit_rect });
            if matches!(p, P::MenuButton(_) | P::Overflow { .. } | P::WorkspaceCompact | P::WorkspaceOptions) {
                return if down { intent().map_or_else(Update::consumed, Update::intent) } else { Update::consumed() };
            }
            return button_pointer_update(event.phase, hovered, || intent().map_or_else(Update::consumed, Update::intent));
        }
        let is_drag = down && matches!(&part, Some(P::DragRegion));
        let control = match part { Some(P::WindowControl(b)) => Some(b), _ => None };
        ctx.state_mut().window_chrome
            .handle_pointer(is_drag, control, event, interaction, AppIntent::Window)
            .unwrap_or_else(|| if down { Update::ignored() } else { Update::ignored().with_release() })
    }

    fn handle_press(
        &mut self, state: &HostState, part: Option<&HeaderPart>, event: &PointerEvent, hovered: bool,
    ) -> Option<Update<AppIntent>> {
        match event.phase {
            PointerPhase::Down => {
                self.press = Some(match part? {
                    HeaderPart::DrawingTab { id } if matches!(event.source, PointerSource::Mouse { button: MouseButton::Middle }) =>
                        HeaderPress::MiddleClose(id.clone()),
                    HeaderPart::DrawingTab { id } => {
                        let tabs = &state.snapshot.as_deref()?.document.tabs;
                        let drag = DocumentTabDragState::begin_for_tabs(id, tabs, event.pos, self.tab_strip_rect, event.now_ns)?;
                        HeaderPress::Tab(drag, event.take_press_grant())
                    }
                    HeaderPart::ZenButton => HeaderPress::Zen(event.pos, event.take_press_grant()),
                    _ => return None,
                });
                Some(Update::consumed().with_capture())
            }
            PointerPhase::Move => {
                let grant = match self.press.as_mut()? {
                    HeaderPress::Tab(drag, grant) => match drag.pointer_move(event.pos, event.now_ns, POLICY_DRAG_SLOP) {
                        DocumentTabDragStep::MovedWindow => grant.take(),
                        _ => return Some(Update::consumed()),
                    },
                    HeaderPress::Zen(origin, grant) => {
                        if (event.pos[0] - origin[0]).hypot(event.pos[1] - origin[1]) < POLICY_DRAG_SLOP || grant.is_none() {
                            return Some(Update::consumed());
                        }
                        grant.take()
                    }
                    HeaderPress::MiddleClose(_) => return Some(Update::consumed()),
                };
                self.press = None;
                Some(grant.map_or_else(|| Update::consumed().with_release(),
                    |grant| Update::intent(AppIntent::Window(WindowCommand::StartMove(grant))).with_release()))
            }
            PointerPhase::Up => {
                let press = self.press.take()?;
                let intent = match press {
                    HeaderPress::MiddleClose(id) => hovered.then_some(AppIntent::CloseDrawingTab(id)),
                    HeaderPress::Zen(..) => hovered.then_some(AppIntent::Ui(UiAction::Invoke { command: CommandId::ZenMode })),
                    HeaderPress::Tab(drag, _) => {
                        let tabs = state.snapshot.as_deref().map_or(&[][..], |s| s.document.tabs.as_slice());
                        match drag.finish(hovered, tabs) {
                            DocumentTabDropOutcome::Reorder { id, before_id } => Some(AppIntent::ReorderDrawingTab { id, before_id }),
                            DocumentTabDropOutcome::Select { id } => Some(AppIntent::SelectDrawingTab(id)),
                            DocumentTabDropOutcome::Cancel => None,
                        }
                    }
                };
                Some(intent.map_or_else(|| Update::consumed().with_release(), |intent| Update::intent(intent).with_release()))
            }
            PointerPhase::Cancel | PointerPhase::Leave => self.press.take().map(|_| Update::consumed().with_release()),
        }
    }

}

#[allow(clippy::too_many_arguments)]
fn paint_header_into(
    inputs: &mut BuildInputs<'_, '_>, f: &HeaderPaintFrame, workspace: &layer_ui::snapshot::LayoutSnapshot,
    settings: &layer_ui::snapshot::SettingsSnapshot, geom: &HeaderGeometry,
    parts: &mut PartTable<HeaderPart>, mount: MountId, out: &mut CapyPaintCtx<'_>, ch: &mut Vec<NodeId>,
    tab_drag: Option<&DocumentTabDragState>, now_ns: u64,
    tab_strip_rect: &mut Rect,
) -> Rect {
    use {ApplicationMenu as AM, HeaderItem as I, HeaderPart as P};
    let hk = ComponentKey::Header;
    let (theme, m) = (&f.theme, &f.theme.metrics);
    let layout = &workspace.workspace.layout;
    let projected = layout.header.projected_for(settings.platform);
    let (size, zen, loc) = (geom.size, inputs.read(|ctx| ctx.frame().zen_hidden), &settings.localization);
    let (fullscreen, editing) = (f.chrome.fullscreen || workspace.fullscreen, inputs.read(|ctx| ctx.frame().snapshot.is_some_and(|s| s.customization.header_editing)));
    let (pill_r, mut union_bounds) = (size.tile() * 0.5, Rect::ZERO);
    let open_menu = inputs.read(|ctx| match ctx.state().popups.open_menu_key() { Some(AppPopupKey::Application(menu)) => Some(*menu), _ => None });
    let paint_pill = |inputs: &mut BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>, b: &mut Rect, cls: CapySurface, r: Rect, sid: u32| {
        *b = b.union(r); out.record_damage(r);
        let (mode, bd) = inputs.read(move |ctx| ctx.state().glass.surface_state(GlassSurfaceId::HeaderBar(sid), zen || ctx.frame().zen_fading));
        out.with_effect(f.zen_effect, |o| header_pill(o, theme, cls, r, pill_r, GlassState::new(mode, bd)));
    };
    let paint_zen = |inputs: &mut BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>, parts: &mut PartTable<HeaderPart>, b: &mut Rect, ch: &mut Vec<NodeId>, r: Rect| {
        *b = b.union(r); out.record_damage(r);
        let (mode, bd) = inputs.read(|ctx| ctx.state().glass.surface_state(GlassSurfaceId::HeaderBar(u32::MAX), false));
        let hit = reg(parts, mount, P::ZenButton);
        let st = out.interaction_for_owned(&hk, &hit, Some(ZEN_NODE_ID));
        paint_zen_button(out, theme, r, settings.settings.zen_icon.icon(), size.capy_icon() as f32, st, GlassState::new(mode, bd));
        out.shaped_hit(r, ShapeKind::Circle, Radii::uniform(r.width.min(r.height) * 0.5), CursorIcon::Default, hit);
        focus_part(out, mount, &P::ZenButton, true);
        push_a11y(out, ch, ZEN_NODE_ID, || toggle_button("zen-capy", loc.text(MessageId::COMMAND_ZEN_MODE).as_ref(), r, workspace.workspace.zen_mode, true));
    };
    if !zen {
        let strip = Rect::new(0.0, 0.0, f.viewport[0], size.height());
        if !strip.is_empty() { out.hit_unconditional(strip, reg(parts, mount, P::DragRegion)); }
        for region in &geom.native_drag_regions {
            let r = bounds_to_rect(*region);
            if !r.is_empty() { out.hit_unconditional(r, reg(parts, mount, P::DragRegion)); }
        }
    }
    for (i, bar) in geom.bars.iter().enumerate() {
        let r = bounds_to_rect(bar.bounds);
        if !r.is_empty() { paint_pill(inputs, out, &mut union_bounds, CapySurface::HeaderBar, r, i as u32); }
    }

    for placed in &geom.items {
        let Ok(entry) = projected.entry(placed.id) else { continue };
        let (id, item, rect) = (entry.id, entry.item, bounds_to_rect(placed.bounds));
        if rect.is_empty() { continue; }
        if item == I::Capy { paint_zen(inputs, out, parts, &mut union_bounds, ch, rect); continue; }
        if matches!(item, I::Clock | I::Battery) && !fullscreen && !editing { continue; }
        if (item == I::Clock && !editing && f.system_status.clock_text.is_none())
            || (item == I::Battery && !editing && f.system_status.battery.is_none()) { continue; }
        if !matches!(item, I::Space) && !geom.bars.iter().any(|b| b.items.contains(&id)) {
            let cls = if item == I::Workspaces { CapySurface::HeaderWorkspaces } else { CapySurface::HeaderBar };
            paint_pill(inputs, out, &mut union_bounds, cls, rect, 100 + id);
        }
        out.with_effect(f.zen_effect, |out| match item {
            I::DocumentTitle => {
                let tabs = inputs.read_ref(|ctx| ctx.frame().snapshot.map(|s| &s.document.tabs)).unwrap_or_default();
                let drag_snap = tab_drag.and_then(|d| d.visual_for(&tabs, now_ns));
                *tab_strip_rect = rect;
                let compact = tabs.len() > 1 && DocumentTabs::compact(rect.width, tabs.len());
                let fallback = loc.text(MessageId::DOCUMENTS_UNTITLED);
                let drag = drag_snap.as_ref().map(|(src, dx, offsets)| DocumentTabDragVisual { source_index: *src, dragged_x: *dx, offsets });
                let mut tab_nodes = Vec::new();
                paint_document_tabs(out, theme, &DocumentTabsSpec { rect, tabs: &tabs, compact, fallback_title: fallback.as_ref(), drag },
                    |out, idx, tab_r, close_r| {
                        if compact {
                            let st = bind_button(out, parts, mount, P::DrawingTabCompact { id }, tab_r, !zen, true, ch, || {
                                popup_button("drawing-tabs-compact", loc.text(MessageId::NATIVE_HEADER_DRAWINGS).as_ref(), tab_r)
                            });
                            return (st, Interaction::NONE);
                        }
                        let tab = &tabs[idx];
                        let tab_st = bind_button(out, parts, mount, P::DrawingTab { id: tab.id.clone() }, tab_r, !zen, true,
                            &mut tab_nodes, || drawing_tab_node(tab, loc, tab_r));
                        let close_st = close_r.map_or(Interaction::NONE, |cr| bind_button(out, parts, mount,
                            P::DrawingTabClose { id: tab.id.clone() }, cr, !zen, true, &mut tab_nodes, || labeled_button(
                                format!("drawing-tab-close-{}", tab.id), format!("{} {}", loc.text(MessageId::COMMON_CLOSE), tab.title), cr)));
                        (tab_st, close_st)
                    },
                );
                if !zen && let [tab] = tabs.as_slice() {
                    push_a11y(out, &mut tab_nodes, crate::a11y::drawing_tab_node_id(&tab.id), || drawing_tab_node(tab, loc, rect));
                }
                if !tab_nodes.is_empty() {
                    push_a11y(out, ch, DRAWING_TABS_NODE_ID, || container_node(
                        Role::TabList, "drawing-tabs", loc.text(MessageId::NATIVE_HEADER_DRAWINGS).as_ref(), ak_rect(rect), tab_nodes));
                }
            }
            I::MenuLabels => {
                let compact = geom.compact.contains(&id) || rect.width < m.header_compact_menu_threshold;
                let localized = AM::ALL.map(|menu| menu.localized_label(loc));
                let labels: [&str; 8] = std::array::from_fn(|i| localized[i].as_ref());
                let raw_w = labels.map(|l| header_menu_item_width(l, m));
                let open_index = open_menu.and_then(|om| AM::ALL.iter().position(|&x| x == om));
                paint_header_menu_bar(out, theme, &HeaderMenuBarSpec {
                    rect, compact, compact_icon: m.icons.menu, compact_icon_size: size.icon() as f32,
                    labels: &labels, raw_widths: &raw_w, open_index, compact_open: open_menu == Some(AM::Primary),
                }, |out, idx_opt, ir| {
                    let menu = idx_opt.map_or(AM::Primary, |idx| AM::ALL[idx]);
                    bind_button(out, parts, mount, P::MenuButton(menu), ir, !zen, true, ch, || menu_button_node(loc, menu, ir))
                });
            }
            I::Workspaces => {
                let sw = &workspace.workspace_switcher;
                let fallback_msg = if layout.panel_group(layer_ui::Panel::Histogram).is_some() { MessageId::WORKSPACE_BUILTIN_PHOTOGRAPHER }
                    else if layout.panel_group(layer_ui::Panel::Navigator).is_some() { MessageId::WORKSPACE_BUILTIN_ILLUSTRATOR }
                    else { MessageId::WORKSPACE_BUILTIN_PAINTER };
                let fallback = loc.text(fallback_msg);
                let names: Vec<&str> = sw.iter().map(|c| c.name.as_str()).collect();
                let widths: Vec<f32> = sw.iter().map(|c| header_workspace_item_width(&c.name, m)).collect();
                let active_ws = workspace.workspace_id.as_deref();
                let active_idx = active_ws.and_then(|aid| sw.iter().position(|c| c.id == aid));
                let ready = workspace.workspace_ready;
                paint_workspace_switcher(out, theme, &WorkspaceSwitcherSpec {
                    rect, compact: geom.compact.contains(&id), names: &names, widths: &widths,
                    active_idx, ready, fallback_title: fallback.as_ref(), has_options: inputs.read(|ctx| ctx.frame().snapshot.is_some_and(|s| s.workspace_switcher_options.is_some())),
                }, |out, target, pr| {
                    let idx = match target {
                        WorkspaceSwitcherTarget::Choice(idx) => idx,
                        target => {
                            let (part, name, label) = match target {
                                WorkspaceSwitcherTarget::Options => (P::WorkspaceOptions, "workspace-switcher-options", MessageId::WORKSPACE_SWITCHER_OPTIONS),
                                _ => (P::WorkspaceCompact, "workspace-switcher-compact", MessageId::WORKSPACE_WORKSPACES),
                            };
                            return bind_button(out, parts, mount, part, pr, !zen, ready, ch, || popup_button(name, loc.text(label).as_ref(), pr));
                        }
                    };
                    let c = &sw[idx];
                    bind_button(out, parts, mount, P::WorkspaceSwitch { id: c.id.clone() }, pr, !zen, ready, ch, || toggle_button(
                        format!("workspace-switch-{}", c.id), c.name.as_str(), pr, active_ws == Some(c.id.as_str()), ready))
                });
            }
            I::Clock => if let Some(t) = f.system_status.clock_text.as_deref().or(editing.then_some("12:00")) {
                paint_header_clock(out, theme, rect, t);
                if !zen { push_a11y(out, ch, part_node(&P::Item { id, item }), || {
                    crate::a11y::label_node("system-clock", t, rect)
                }); }
            },
            I::Battery => if let Some(b) = f.system_status.battery.or_else(|| editing.then_some(Battery {
                percent: POLICY_PREVIEW_BATTERY_PERCENT, charging: false, low: false,
            })) {
                paint_battery_glyph(out, theme, rect, b, size.icon() as f32);
                if !zen { push_a11y(out, ch, part_node(&P::Item { id, item }), || {
                    crate::a11y::label_node("system-battery", &format!("{} {}%", item.localized_label(loc), b.percent), rect)
                }); }
            },
            I::Menu | I::Settings | I::Fullscreen | I::Tool { .. } => {
                let chrome = f.chrome;
                let (icon, enabled, selected, drawer_open, has_variants, label, has_menu) = inputs.read(move |ctx| {
                    let snap = ctx.frame().snapshot.expect("mounted header");
                    let (icon, enabled, selected, drawer_open, variants) = header_tool_state(snap, id, item, chrome, open_menu);
                    let view = snap.header_items.iter().find(|view| view.id == id);
                    (icon.to_owned(), enabled, selected, drawer_open, variants,
                        view.map(|view| view.label.clone()), view.is_some_and(|view| view.menu))
                });
                let part = if item == I::Menu { P::MenuButton(AM::Primary) } else { P::Item { id, item } };
                let st = bind_button(out, parts, mount, part, rect, !zen, enabled || has_variants, ch, || {
                    if item == I::Menu { return menu_button_node(loc, AM::Primary, rect); }
                    let mut node = toggle_button(format!("header-item-{id}"),
                        label.unwrap_or_else(|| item.localized_label(loc)), rect, selected, enabled || has_variants);
                    if has_menu { node.set_has_popup(HasPopup::Menu); }
                    node
                }).with(Interaction::SELECTED, selected).with(Interaction::DISABLED, !enabled);
                paint_header_tool_tile(out, theme, &HeaderToolTileSpec {
                    rect, icon: &icon, icon_size: size.icon() as f32, state: st, drawer_open, has_variants,
                });
            }
            I::Space | I::Capy => {}
        });
    }
    for (zone, overflow) in geom.overflow.iter().enumerate() {
        let Some(ob) = overflow else { continue };
        let rect = bounds_to_rect(*ob);
        if rect.is_empty() { continue; }
        if !geom.bars.iter().any(|b| b.overflow == Some(zone)) {
            paint_pill(inputs, out, &mut union_bounds, CapySurface::HeaderBar, rect, 200 + zone as u32);
        }
        let st = bind_button(out, parts, mount, P::Overflow { zone }, rect, !zen, true, ch, || popup_button(
            format!("header-overflow-{zone}"), layer_ui::HeaderZone::ALL[zone].overflow_label(loc).as_ref(), rect));
        out.with_effect(f.zen_effect, |out| paint_header_tool_tile(out, theme, &HeaderToolTileSpec {
            rect, icon: HEADER_OVERFLOW_ICON, icon_size: size.icon() as f32, state: st, drawer_open: false, has_variants: false,
        }));
    }
    if geom.capy_item.is_none() {
        let zr = bounds_to_rect(geom.zen_button);
        if !zr.is_empty() { paint_zen(inputs, out, parts, &mut union_bounds, ch, zr); }
    }
    let wc = out.with_effect(f.zen_effect, |o| paint_window_controls(o, parts, mount, f, size, !zen, loc, ch));
    union_non_empty(union_bounds, wc)
}

fn drawing_tab_node(tab: &layer_ui::DocumentTab, loc: &Localizer, rect: Rect) -> Node {
    let name = if tab.modified { format!("• {}", tab.title) } else { tab.title.clone() };
    let mut node = labeled_tab(format!("drawing-tab-{}", tab.id), name, ak_rect(rect));
    if tab.active { node.set_state_description(loc.text(MessageId::NATIVE_SEARCH_SELECTED).as_ref()); }
    node
}
pub(crate) fn window_title(snap: Option<&UiSnapshot>, loc: &Localizer) -> String {
    let app = layer_ui::bootstrap_view(loc).app_name;
    let Some(snap) = snap else { return app.to_string() };
    layer_ui::format_window_title(&snap.document.tabs, snap.document.document_file.modified, app.as_ref())
}
pub(crate) fn accessibility_action(ctx: &mut CapyEventCtx<'_>, req: &ActionRequest) -> Option<Update<AppIntent>> {
    if req.action != Action::Click { return None; }
    let (s, node) = (ctx.state(), req.target_node);
    if let Some((rect, hit, part)) = ctx.hits().iter().find_map(|(r, h)| {
        let p = ctx.parts().header(*h)?;
        (part_node(&p) == node).then_some((*r, *h, p))
    }) {
        return Some(control_intent(s, &part, hit, rect).map_or_else(Update::ignored, Update::intent));
    }
    let snap = s.snapshot.as_deref()?;
    let [tab] = snap.document.tabs.as_slice() else { return None };
    (crate::a11y::drawing_tab_node_id(&tab.id) == node)
        .then(|| Update::intent(AppIntent::SelectDrawingTab(tab.id.clone())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_ui::ToolbarControl;
    use std::sync::Arc;
    use crate::host::SystemStatus;
    use layer_ui_kit::CAPY_METRICS;
    use crate::TargetQuery;
    use crate::host::{AppOutputOp, WorkspaceHost};
    use ctk::{PressAuthority, PressGrant};
    use ctk_scene::DrawCmd;
    use layer_ui::{
        DocumentTab, HeaderZone, Platform, PreparedWorkspace, UiChange, UiLanguage, UiSession,
        WorkspaceCapture, WorkspacePreset, ZenIcon, regions,
    };
    use layer_ui_kit::components::header::TAB_SLIDE_DURATION_NS;

    #[derive(Default)]
    struct TestRenderer;
    impl layer_render::CanvasRenderer for TestRenderer {
        type Error = std::io::Error;
        fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
        fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
        fn set_display_rate(&mut self, _: u32) {}
        fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
        fn prepare_asset(&mut self, _: &layer_core::AssetId, _: layer_render::HostImage<'_>) -> Result<(), Self::Error> { Ok(()) }
        fn release_asset(&mut self, _: &layer_core::AssetId) {}
        fn submit(&mut self, _: layer_render::FramePacket<'_>) -> Result<(), Self::Error> { Ok(()) }
    }

    fn make_session() -> UiSession<TestRenderer> {
        let mut session = UiSession::blank_localized(TestRenderer, [1400, 800], Platform::Gtk, Localizer::shared(UiLanguage::English)).unwrap();
        let layout = WorkspacePreset::initial(Platform::Gtk, false).layout(Platform::Gtk);
        let prepared = PreparedWorkspace::new(WorkspaceCapture::from_template(&layout).unwrap()).unwrap();
        let _ = session.adopt_workspace(prepared).unwrap();
        let _ = session.finish_workspace_startup();
        session
    }
    fn snapshot_of(session: &mut UiSession<TestRenderer>) -> UiSnapshot {
        let change = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
        UiSnapshot::from_state(session.state(), change, 0).publish_session(session, change, 0)
    }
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
        PressGrant::from_native_boundary(PressAuthority::Headless { contact_id: 1, press_gen: u64::from(serial), serial })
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
        assert!(!tree.nodes.iter().any(|(id, _)| WINDOW_CONTROL_NODES.contains(id)));
        let stale = host.apply_accessibility_action(ActionRequest {
            action: Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: WINDOW_CLOSE_NODE_ID, data: None,
        }, 5_000);
        assert!(!stale.ops.iter().any(|op| matches!(op, AppOutputOp::Window(WindowCommand::Close))));
    }

    #[test]
    fn clock_and_battery_are_hidden_outside_fullscreen_and_visible_with_status_in_fullscreen() {
        let mut session = make_session();
        let mut snap = snapshot_of(&mut session);
        let _ = Arc::make_mut(&mut snap.layout).workspace.layout.header.add(HeaderZone::Right, None, &[HeaderItem::Clock, HeaderItem::Battery]);
        let snap = Arc::new(snap);
        let status = SystemStatus { clock_text: Some("09:41".into()), battery: Some(Battery { percent: 76, charging: false, low: false }) };
        let projected = snap.layout.workspace.layout.header.projected_for(snap.settings.platform);
        let clock_id = projected.entries().find(|e| e.item == HeaderItem::Clock).unwrap().id;
        let bat_id = projected.entries().find(|e| e.item == HeaderItem::Battery).unwrap().id;

        let normal_geom = resolve_header_geometry_with_status(&snap, 1400.0, WindowChromeState::default(), &CAPY_METRICS, Some(&status));
        assert!(!normal_geom.items.iter().any(|i| i.id == clock_id || i.id == bat_id));

        let fs_chrome = WindowChromeState::from_flags(false, true, TiledEdges::default(), WindowCapabilities::default());
        let fs_geom = resolve_header_geometry_with_status(&snap, 1400.0, fs_chrome, &CAPY_METRICS, Some(&status));
        assert!(fs_geom.items.iter().any(|i| i.id == clock_id));
        assert!(fs_geom.items.iter().any(|i| i.id == bat_id));

        let mut host = WorkspaceHost::new();
        host.update_snapshot(Arc::clone(&snap), 0);
        host.set_window_chrome(fs_chrome);
        host.set_system_status(status);
        let built = host.build_scene([1400.0, 800.0], 1.0, Some(true), 1_000);
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::TextRun(r) if r.text.as_ref() == "09:41" && r.tabular_nums)));
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::TextRun(r) if r.text.as_ref() == "76" && r.tabular_nums)));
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
        assert!(out.ops.iter().any(|op| matches!(op, AppOutputOp::Window(WindowCommand::StartMove(_)))));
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
        assert!(select.ops.iter().any(|op| matches!(op, AppOutputOp::SelectDrawingTab(id) if id == "tab-2")));
        let close2 = document_tab_close_rect(tab2).unwrap();
        let c_pt = [close2.x + close2.width * 0.5, close2.y + close2.height * 0.5];
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, c_pt, [1400.0, 800.0], 1_000));
        let out = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, c_pt, [1400.0, 800.0], 2_000));
        assert!(out.ops.iter().any(|op| matches!(op, AppOutputOp::CloseDrawingTab(id) if id == "tab-2")));

        let mid_pt = [tab2.x + tab2.width * 0.5, tab2.y + tab2.height * 0.5];
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Middle, PointerPhase::Down, mid_pt, [1400.0, 800.0], 3_000));
        let mid_out = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Middle, PointerPhase::Up, mid_pt, [1400.0, 800.0], 4_000));
        assert!(mid_out.ops.iter().any(|op| matches!(op, AppOutputOp::CloseDrawingTab(id) if id == "tab-2")));

        let t1_pt = [tab1.x + tab1.width * 0.5, tab1.y + tab1.height * 0.5];
        let down = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, t1_pt, [1400.0, 800.0], 5_000)
            .with_press_grant(Some(grant(2)));
        let _ = host.dispatch_pointer(down);
        let drag_to = [tab2.x + tab2.width * 0.75, t1_pt[1]];
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, drag_to, [1400.0, 800.0], 6_000));
        let moving = host.build_scene([1400.0, 800.0], 1.0, Some(true), 6_000);
        assert!(moving.animating);
        let mid_ns = 6_000 + TAB_SLIDE_DURATION_NS / 2;
        let _ = host.build_scene([1400.0, 800.0], 1.0, Some(true), mid_ns);
        let mid = host.build_accessibility_tree();
        let tab2_now = mid.nodes.iter().find(|(_, n)| n.author_id() == Some("drawing-tab-tab-2")).unwrap().1.bounds().unwrap();
        assert!((tab2_now.x0 - f64::from(tab2.x)).abs() > 1.0);
        let reorder_out = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, drag_to, [1400.0, 800.0], mid_ns + 1_000));
        assert!(reorder_out.ops.iter().any(|op| matches!(op, AppOutputOp::ReorderDrawingTab { id, before_id } if id == "tab-1" && before_id.as_deref() == Some("tab-3"))));

        let _ = host.build_scene([1400.0, 800.0], 1.0, Some(true), mid_ns + 2_000);
        let v_down = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, t1_pt, [1400.0, 800.0], mid_ns + 3_000)
            .with_press_grant(Some(grant(3)));
        let _ = host.dispatch_pointer(v_down);
        let v_out = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [t1_pt[0], t1_pt[1] + 16.0], [1400.0, 800.0], mid_ns + 4_000));
        assert!(v_out.ops.iter().any(|op| matches!(op, AppOutputOp::Window(WindowCommand::StartMove(_)))));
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
        assert!(matches!(&tip.kind, ctk::PopupKind::Tooltip { text }
            if text == &layer_ui::DocumentTabLabel::tooltip_text(&tab.title, &tab.location)));
    }

    #[test]
    fn menu_bar_hover_switches_and_restores_the_visible_opener_after_escape() {
        let (mut host, _) = make_host_with_tabs(1);
        let file_r = host.target_rect(TargetQuery::Menu(ApplicationMenu::File)).unwrap();
        let edit_r = host.target_rect(TargetQuery::Menu(ApplicationMenu::Edit)).unwrap();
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
        let zone = geom.hidden.iter().position(|ids| ids.iter().any(|id| {
            snap.layout.workspace.layout.header.entry(*id).is_ok_and(|e| matches!(e.item, HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::FitCanvas } }))
        })).expect("hidden fit tool");
        let mut host = WorkspaceHost::new();
        host.update_snapshot(Arc::clone(&snap), 0);
        let _ = host.build_scene([480.0, 800.0], 1.0, Some(true), 10_000);
        let ov = part_node(&HeaderPart::Overflow { zone });
        let clicked = host.apply_accessibility_action(ActionRequest {
            action: Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: ov, data: None,
        }, 11_000);
        assert!(clicked.popup_changed);
        let popup = host.active_menu_popup().expect("overflow popup");
        assert!(matches!(&popup.kind, ctk::PopupKind::Menu { menu: AppPopupKey::HeaderOverflow { zone: actual }, .. } if *actual == zone));
        let hidden = popup.items.iter().find(|item| item.enabled && matches!(&item.action, Some(UiAction::ActivateHeaderItem { id })
            if snap.layout.workspace.layout.header.entry(*id).is_ok_and(|e| matches!(e.item, HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::FitCanvas } })))).expect("enabled hidden fit command");
        let rect = hidden.rect;
        let selected = host.popup_pointer_click([rect.x + rect.width * 0.5, rect.y + rect.height * 0.5]);
        let action = selected.actions().into_iter().next().expect("hidden header activation");
        session.dispatch(action).unwrap();
        assert!(host.active_menu_popup().is_none());
        let (key, menu) = header_popup(&snap, Some(&geom), &HeaderPart::WorkspaceCompact).unwrap();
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
        let point = [item.x + item.width * 0.5, item.y + item.height * 0.5];
        let out = host.popup_pointer_click(point);
        assert!(out.actions().iter().any(|a| matches!(a, UiAction::WorkspaceManager {
            command: WorkspaceCommand::ShowInSwitcher { visible: true, .. }
        })));
        assert!(host.active_menu_popup().is_some());
        snap.workspace_switcher_menu = Some(Arc::new(menu(false)));
        host.update_snapshot(Arc::new(snap), 3_000);
        assert_eq!(host.active_menu_popup().unwrap().items[0].selected, Some(true));
        let out = host.popup_pointer_click(point);
        assert!(out.actions().iter().any(|a| matches!(a, UiAction::WorkspaceManager {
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
            let out = host.popup_pointer_click([row.x + row.width * 0.5, row.y + row.height * 0.5]);
            assert!(out.ops.iter().any(|op| match op {
                AppOutputOp::CloseDrawingTab(id) => close && id == "2",
                AppOutputOp::SelectDrawingTab(id) => !close && id == "2",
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
        assert_eq!(header_tool_state(&snap, 999, HeaderItem::Fullscreen, WindowChromeState::default(), None).0, "fullscreen-exit");
        assert!(!header_tool_state(&snap, undo_id, HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::Undo } }, WindowChromeState::default(), None).1);

        let mut drag = DocumentTabDragState::begin(
            "tab-1".into(), vec!["tab-1".into(), "tab-2".into()], [75.0, 18.0], Rect::new(0.0, 0.0, 300.0, 36.0), 1_000,
        ).unwrap();
        let _ = drag.pointer_move([230.0, 18.0], 2_000, POLICY_DRAG_SLOP);
        let mid = drag.interpolated_offsets(2_000 + TAB_SLIDE_DURATION_NS / 2);
        let end = drag.interpolated_offsets(2_000 + TAB_SLIDE_DURATION_NS);
        assert!(mid[1] < -100.0 && mid[1] > -150.0);
        assert!((end[1] + 150.0).abs() < 0.01);
    }
}
