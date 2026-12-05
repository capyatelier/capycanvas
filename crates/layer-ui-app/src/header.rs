use std::sync::Arc;
use accesskit::{Action, ActionRequest, HasPopup, Node, NodeId, Rect as AkRect, Role};
use ctk::a11y::{TreeBuilder, ak_rect, container_node, index_in_range, labeled_button, toggle_button};
use ctk::{
    Components, FocusEntry, FocusScopeId, Interaction, LocalHit, MouseButton, MountId, PartTable,
    PointerEvent, PointerPhase, PointerSource, PressGrant, Update, WindowCommand,
    WindowControlA11yIds, WindowControls, WindowOutcome, click_button_pointer, hash_key,
    strip_natural_width,
};
pub use ctk::{
    FLOATING_WINDOW_CORNER_RADIUS, TiledEdges, WINDOW_CONTROL_SPACING, WindowCapabilities,
    WindowChromeState, WindowControlLabels, WindowControlMetrics,
};
use ctk_scene::{CursorIcon, Radii, Rect, ShapeKind};
use layer_ui::{
    ApplicationMenu, Battery, ColorPickerStyle, CommandId, DocumentTabs, DrawerAnchor,
    HeaderGeometry, HeaderItem, HeaderMetric, HeaderSize, LayerCanvasTool, Localizer, MessageId,
    TitleBarRole, ToolbarControl, UiAction, UiSnapshot, WorkspaceCommand,
};
use layer_ui_kit::components::header::{
    DocumentTabDragState, DocumentTabDragStep, DocumentTabDragVisual, DocumentTabDropOutcome,
    DocumentTabEntry, DocumentTabsSpec, HEADER_MULTI_TAB_BASE_WIDTH, HEADER_OVERFLOW_ICON,
    HeaderMenuBarSpec, HeaderToolTileSpec, WorkspaceSwitcherSpec, format_single_document_title,
    header_clock_measured_width, header_menu_item_width, header_single_title_width,
    header_workspace_item_width, paint_battery_glyph, paint_document_tabs, paint_header_clock,
    paint_header_menu_bar, paint_header_tool_tile, paint_workspace_switcher, paint_zen_button,
    pointer_cursor,
};
use layer_ui_kit::components::surface::{GlassState, header_fallback_surface, header_pill};
use layer_ui_kit::{
    CAPY_METRICS, CapyMetrics, CapySurface, CapyWindowControl, bounds_to_rect, metrics::header::*,
};
use crate::a11y::{
    DRAWING_TAB_BASE, DRAWING_TABS_NODE_ID, DRAWING_WORKSPACE_ROOT_NODE_ID, HEADER_MENU_BASE,
    HEADER_NODE_ID, WINDOW_CLOSE_NODE_ID, WINDOW_MAXIMIZE_NODE_ID, WINDOW_MINIMIZE_NODE_ID,
    WORKSPACE_SWITCH_BASE, ZEN_NODE_ID, action_update, labeled_tab, maybe_action_update, union_non_empty,
};
use crate::{
    glass::GlassSurfaceId, hit::{ComponentKey, WindowControlButton},
    host::{BuildFrameCtx, CapyCtx, CapyEventCtx, HostState, SystemStatus},
    overlays::open_app_menu_in, panels::AppIntent, popup::AppPopupKey,
    retained::{CHROME_DEP_GLASS, CHROME_DEP_HEADER, CHROME_DEP_THEME, CapyPaintCtx},
    scene::CapyComponent,
};

const POLICY_DRAG_SLOP: f32 = 4.0;
const POLICY_SIZE_EPSILON: f32 = 0.01;
const POLICY_TENTHS_DIVISOR: f32 = 10.0;
const POLICY_PREVIEW_BATTERY_PERCENT: u32 = 100;

const WINDOW_CONTROL_A11Y: WindowControlA11yIds = WindowControlA11yIds {
    minimize: WINDOW_MINIMIZE_NODE_ID, maximize: WINDOW_MAXIMIZE_NODE_ID, close: WINDOW_CLOSE_NODE_ID,
};
const MENU_IDS: [&str; 9] = [
    "application-menu-file", "application-menu-edit", "application-menu-image", "application-menu-layer",
    "application-menu-select", "application-menu-filter", "application-menu-view",
    "application-menu-window", "application-primary-menu",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeaderPart {
    DragRegion, WindowControl(WindowControlButton), ZenButton, MenuButton(ApplicationMenu),
    Item { id: u32, item: HeaderItem }, DrawingTab { id: String }, DrawingTabClose { id: String },
    WorkspaceSwitch { id: String }, WorkspaceCompact, DrawingTabCompact { id: u32 },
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
            Self::DrawingTabCompact { id } => hash_key((10u8, *id)),
            Self::Overflow { zone } => hash_key((11u8, *zone)),
        }
    }
}

fn reg(parts: &mut PartTable<HeaderPart>, mount: MountId, part: HeaderPart) -> LocalHit {
    parts.register_hit(mount, part.part_key(), part)
}
pub(crate) fn menu_node_id(menu: ApplicationMenu) -> NodeId { NodeId(HEADER_MENU_BASE + menu_idx(menu) as u64) }
fn menu_idx(menu: ApplicationMenu) -> usize {
    ApplicationMenu::ALL.iter().position(|m| *m == menu).unwrap_or(8)
}
fn push_a11y(out: &mut CapyPaintCtx<'_>, ch: &mut Vec<NodeId>, id: NodeId, f: impl FnOnce() -> Node) {
    if out.declares_a11y() && !ch.contains(&id) { out.a11y(None, id, f); ch.push(id); }
}
fn push_menu_a11y(
    out: &mut CapyPaintCtx<'_>, mount: MountId, ch: &mut Vec<NodeId>, loc: &Localizer,
    menu: ApplicationMenu, rect: Rect,
) {
    let idx = menu_idx(menu);
    let node = NodeId(HEADER_MENU_BASE + idx as u64);
    out.register_focus(FocusEntry {
        node, mount, part_key: HeaderPart::MenuButton(menu).part_key(),
        scope: FocusScopeId::ROOT, takes_text: false, takes_space: true,
    });
    push_a11y(out, ch, node, || {
        let mut b = labeled_button(MENU_IDS[idx], menu.localized_label(loc).as_ref(), rect);
        b.set_has_popup(HasPopup::Menu); b
    });
}
pub(crate) fn window_control_probes(mount: MountId) -> [LocalHit; 3] {
    WindowControlButton::ALL.map(|b| LocalHit::probe(mount, HeaderPart::WindowControl(b).part_key()))
}
pub fn window_control_labels(loc: &Localizer) -> WindowControlLabels<Arc<str>> {
    WindowControlLabels {
        minimize: loc.text(MessageId::COMMON_WINDOW_MINIMIZE),
        maximize: loc.text(MessageId::COMMON_WINDOW_MAXIMIZE),
        restore: loc.text(MessageId::COMMON_WINDOW_RESTORE), close: loc.text(MessageId::COMMON_CLOSE),
    }
}
pub fn window_control_metrics(size: HeaderSize) -> WindowControlMetrics {
    let icon_size = match size {
        HeaderSize::Small => WINDOW_CONTROL_ICON_SMALL,
        HeaderSize::Medium => WINDOW_CONTROL_ICON_MEDIUM,
        HeaderSize::Large => WINDOW_CONTROL_ICON_LARGE,
    };
    WindowControlMetrics { tile: size.tile(), margin: size.item_gap(), icon_size, spacing: WINDOW_CONTROL_SPACING }
}
pub fn window_control_buttons(
    size: HeaderSize, viewport_width: f32, chrome: WindowChromeState,
) -> Vec<(WindowControlButton, Rect)> { window_control_metrics(size).buttons(viewport_width, chrome) }

pub(crate) fn should_hover_switch_menu(open_menu: ApplicationMenu, hovered: ApplicationMenu) -> bool {
    open_menu != ApplicationMenu::Primary && hovered != ApplicationMenu::Primary && hovered != open_menu
}

pub(crate) fn hover_switch_app_menu(
    components: &mut Components<CapyComponent>, state: &mut HostState, pos: [f32; 2],
    now_ns: u64, out: &mut WindowOutcome<AppIntent>,
) -> bool {
    let Some(AppPopupKey::Application(open_menu)) = state.popups.open_menu_key() else { return false };
    let open_menu = *open_menu;
    let Some((_, hit, hit_rect)) = state.hits.hit_test(pos) else { return false };
    let Some(HeaderPart::MenuButton(hovered)) = state.parts.header(*hit) else { return false };
    if !should_hover_switch_menu(open_menu, hovered) { return false; }
    let opener = Some((hit.mount, Some(menu_node_id(hovered))));
    open_app_menu_in(components, state, hovered, hit_rect, now_ns, opener, out)
}

#[allow(clippy::too_many_arguments)]
fn paint_window_controls(
    out: &mut CapyPaintCtx<'_>, parts: &mut PartTable<HeaderPart>, mount: MountId, f: &BuildFrameCtx<'_>,
    size: HeaderSize, emit_hits: bool, loc: Option<&Localizer>, ch: &mut Vec<NodeId>,
) -> Rect {
    let metrics = window_control_metrics(size);
    let bounds = WindowControls {
        class_standard: CapyWindowControl::Standard, class_close: CapyWindowControl::Close, metrics,
        viewport_width: f.viewport[0], chrome: f.chrome, states: f.window_control_states, emit_hits,
    }.paint(out, &f.theme, |b| reg(parts, mount, HeaderPart::WindowControl(b)));
    if emit_hits && out.declares_a11y() && let Some(loc) = loc {
        let layout = metrics.layout(f.viewport[0], f.chrome);
        WINDOW_CONTROL_A11Y.declare(
            &window_control_labels(loc), f.chrome.maximized,
            |b| layout.as_slice().iter().find(|(btn, _)| *btn == b).map(|(_, r)| *r),
            |id, node| push_a11y(out, ch, id, || node),
        );
    }
    bounds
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
        HeaderItem::Tool { control } => {
            let (icon, enabled, selected) = match control {
                ToolbarControl::Command { command } => snap.commands.iter().find(|c| c.id == command)
                    .map_or((control.icon(), false, false), |c| (c.icon.unwrap_or_else(|| control.icon()), c.enabled, c.selected)),
                ToolbarControl::ColorPicker => (
                    control.icon(),
                    snap.commands.iter().find(|c| c.id == CommandId::Eyedropper).is_some_and(|c| c.enabled),
                    snap.document.layer_tools.tool.picks_color() && snap.brush.color_picker.style == ColorPickerStyle::Glass,
                ),
                ToolbarControl::Brush { id: bid } => (
                    control.icon(), true,
                    snap.brush.brush.preset == bid && snap.document.layer_tools.tool == LayerCanvasTool::Paint,
                ),
                ToolbarControl::Size { tenths } => (
                    control.icon(), true,
                    (snap.brush.brush.diameter - tenths as f32 / POLICY_TENTHS_DIVISOR).abs() < POLICY_SIZE_EPSILON,
                ),
                _ => (control.icon(), true, false),
            };
            (icon, enabled, selected, drawer_open, control.has_variants())
        }
        _ => ("menu", true, false, false, false),
    }
}

#[derive(Default)]
pub(crate) struct HeaderComponent {
    tab_drag: Option<(DocumentTabDragState, Option<PressGrant>)>,
    middle_close_id: Option<String>,
    zen_press: Option<([f32; 2], Option<PressGrant>)>,
    single_tab_rect: Option<(String, Rect)>,
    tab_strip_rect: Rect,
}
impl HeaderComponent {
    pub(crate) fn single_tab_rect(&self) -> Option<&(String, Rect)> {
        self.single_tab_rect.as_ref()
    }
    pub(crate) fn fingerprint(&self, ctx: &CapyCtx<'_>) -> u64 {
        let (f, s) = (ctx.frame(), ctx.state());
        let open_menu = match s.popups.open_menu_key() {
            Some(AppPopupKey::Application(m)) => Some(menu_idx(*m)), _ => None,
        };
        let drawer_id = f.snapshot.and_then(|sn| match sn.customization.drawer.as_ref()?.anchor {
            DrawerAnchor::Header { id } => Some(id), _ => None,
        });
        let (zen_mode, zen_icon, modified, settings_open, header_editing, show_status, cmd_fp) = f.snapshot.map_or(
            (false, 0u8, false, false, false, false, 0u64),
            |sn| {
                let projected = sn.layout.workspace.layout.header.projected_for(sn.settings.platform);
                let mut header_cmds = Vec::new();
                for e in projected.entries() {
                    if let HeaderItem::Tool { control } = e.item {
                        match control {
                            ToolbarControl::Command { command } => {
                                if let Some(c) = sn.commands.iter().find(|c| c.id == command) {
                                    header_cmds.push((e.id, c.enabled, c.selected, c.icon));
                                }
                            }
                            ToolbarControl::ColorPicker => {
                                let en = sn.commands.iter().find(|c| c.id == CommandId::Eyedropper).is_some_and(|c| c.enabled);
                                let sel = sn.document.layer_tools.tool.picks_color() && sn.brush.color_picker.style == ColorPickerStyle::Glass;
                                header_cmds.push((e.id, en, sel, None));
                            }
                            ToolbarControl::Brush { id: bid } => {
                                let sel = sn.brush.brush.preset == bid && sn.document.layer_tools.tool == LayerCanvasTool::Paint;
                                header_cmds.push((e.id, true, sel, None));
                            }
                            ToolbarControl::Size { tenths } => {
                                let sel = (sn.brush.brush.diameter - tenths as f32 / POLICY_TENTHS_DIVISOR).abs() < POLICY_SIZE_EPSILON;
                                header_cmds.push((e.id, true, sel, None));
                            }
                            _ => {}
                        }
                    }
                }
                (
                    sn.layout.workspace.zen_mode, sn.settings.settings.zen_icon as u8,
                    sn.document.document_file.modified, sn.settings.settings_open,
                    sn.customization.header_editing,
                    f.chrome.fullscreen || sn.layout.fullscreen || sn.customization.header_editing,
                    hash_key(header_cmds),
                )
            },
        );
        let drag_fp = self.tab_drag.as_ref().map_or(0, |(d, _)| d.fingerprint());
        let clock_fp = show_status.then_some(f.system_status.clock_text.as_deref()).flatten();
        let bat_fp = show_status
            .then(|| f.system_status.battery.map(|b| (b.percent, b.charging, b.low)))
            .flatten();
        s.generations.stamp_with(
            CHROME_DEP_HEADER | CHROME_DEP_THEME | CHROME_DEP_GLASS,
            (
                (f.snapshot.is_some(), f.viewport[0].to_bits(), f.scale.to_bits(), f.dark, zen_mode, zen_icon, modified, settings_open, header_editing, f.zen_effect),
                (f.chrome, f.window_control_states, f.colors_fp, open_menu, drawer_id, clock_fp, bat_fp, cmd_fp, drag_fp),
            ),
        )
    }
    pub(crate) fn build(&mut self, ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
        let (f, s) = (ctx.frame(), ctx.state());
        let Some(mount) = out.mount_id(&ComponentKey::Header) else { return };
        let (mut parts, mut ch) = (s.parts.take_header(mount), Vec::new());
        let bounds = if let (Some(snap), Some(geom)) = (f.snapshot, f.header_geometry) {
            self.paint_header_into(ctx, snap, geom, &mut parts, mount, out, &mut ch)
        } else {
            let (m, sz) = (&f.theme.metrics, HeaderSize::Small);
            let strip = Rect::new(0.0, 0.0, f.viewport[0], sz.height());
            if !strip.is_empty() { out.hit_unconditional(strip, reg(&mut parts, mount, HeaderPart::DragRegion)); }
            let i = m.header_fallback_inset;
            let fb = Rect::new(i, i, (f.viewport[0] - i * 2.0).max(FALLBACK_MIN_WIDTH), m.header_fallback_height);
            header_fallback_surface(out, &f.theme, fb);
            let loc = out.declares_a11y().then(|| s.localizer());
            let wc = paint_window_controls(out, &mut parts, mount, f, sz, true, loc.as_deref(), &mut ch);
            union_non_empty(fb, wc)
        };
        s.parts.put_header(mount, parts);
        out.set_base_rect(bounds, false);
        if out.declares_a11y() && !ch.is_empty() {
            let h = f.header_geometry.map_or(A11Y_FALLBACK_HEIGHT, |g| g.size.height());
            let rect = AkRect::new(0.0, 0.0, f64::from(f.viewport[0]), f64::from(h));
            let label = s.localizer().text(MessageId::NATIVE_HEADER_APPLICATION_HEADER);
            out.a11y(Some(DRAWING_WORKSPACE_ROOT_NODE_ID), HEADER_NODE_ID, || {
                container_node(Role::Toolbar, "title-bar", label.as_ref(), rect, ch)
            });
        }
    }
    pub(crate) fn handle_pointer(
        &mut self, ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, hit_rect: Rect,
        event: &PointerEvent, interaction: Interaction,
    ) -> Update<AppIntent> {
        use HeaderPart as P;
        let part = hit.and_then(|h| ctx.state().parts.header(h));
        let (down, hovered) = (event.phase == PointerPhase::Down, interaction.contains(Interaction::HOVER));
        if let Some(u) = self.handle_tab_drag_pointer(ctx, part.as_ref(), event, hovered) { return u; }
        if let Some(u) = self.handle_zen_pointer(part.as_ref(), event, hovered) { return u; }
        if let Some(intent) = match part.as_ref() {
            Some(P::DrawingTabClose { id }) => Some(AppIntent::CloseDrawingTab(id.clone())),
            Some(P::DrawingTabCompact { id }) => Some(AppIntent::Ui(UiAction::ActivateHeaderItem { id: *id })),
            Some(P::WorkspaceSwitch { id }) => Some(AppIntent::Ui(UiAction::WorkspaceManager {
                command: WorkspaceCommand::Switch { id: id.clone() },
            })),
            Some(P::Item { id, item }) => {
                let enabled = ctx.state().snapshot.as_deref().is_none_or(|sn| {
                    header_tool_state(sn, *id, *item, ctx.state().window_chrome.chrome(), None).1
                });
                if !enabled { return if down { Update::consumed() } else { Update::consumed().with_release() }; }
                Some(AppIntent::Ui(match item {
                    HeaderItem::Capy => UiAction::Invoke { command: CommandId::ZenMode },
                    HeaderItem::Settings => UiAction::Invoke { command: CommandId::Settings },
                    HeaderItem::Fullscreen => UiAction::Invoke { command: CommandId::Fullscreen },
                    _ => UiAction::ActivateHeaderItem { id: *id },
                }))
            }
            _ => None,
        } { return click_button_pointer(event.phase, hovered, || intent); }
        if down {
            match part.as_ref() {
                Some(P::MenuButton(menu)) => {
                    let opener = hit.map(|h| (h.mount, Some(menu_node_id(*menu))));
                    return Update::intent(AppIntent::OpenAppMenu { menu: *menu, anchor: hit_rect, opener });
                }
                Some(P::Overflow { .. }) => {
                    let opener = hit.map(|h| (h.mount, Some(menu_node_id(ApplicationMenu::Primary))));
                    return Update::intent(AppIntent::OpenAppMenu { menu: ApplicationMenu::Primary, anchor: hit_rect, opener });
                }
                Some(P::WorkspaceCompact) => return Update::consumed(),
                _ => {}
            }
        }
        let is_drag = down && matches!(&part, Some(P::DragRegion));
        let control = match part { Some(P::WindowControl(b)) => Some(b), _ => None };
        ctx.state_mut().window_chrome
            .handle_pointer(is_drag, control, event, interaction, AppIntent::Window)
            .unwrap_or_else(|| if down { Update::ignored() } else { Update::ignored().with_release() })
    }

    fn handle_zen_pointer(
        &mut self, part: Option<&HeaderPart>, event: &PointerEvent, hovered: bool,
    ) -> Option<Update<AppIntent>> {
        match event.phase {
            PointerPhase::Down if matches!(part, Some(HeaderPart::ZenButton)) => {
                let grant = event.take_press_grant();
                self.zen_press = Some((event.pos, grant));
                Some(Update::consumed().with_capture())
            }
            PointerPhase::Move => {
                let (origin, grant) = self.zen_press.as_mut()?;
                if (event.pos[0] - origin[0]).hypot(event.pos[1] - origin[1]) >= POLICY_DRAG_SLOP
                    && let Some(g) = grant.take()
                {
                    self.zen_press = None;
                    return Some(Update::intent(AppIntent::Window(WindowCommand::StartMove(g))).with_release());
                }
                Some(Update::consumed())
            }
            PointerPhase::Up => {
                self.zen_press.take()?;
                let mut u = Update::consumed().with_release();
                if hovered { u.push_intent(AppIntent::Ui(UiAction::Invoke { command: CommandId::ZenMode })); }
                Some(u)
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                self.zen_press.take().map(|_| Update::consumed().with_release())
            }
            _ => None,
        }
    }

    fn handle_tab_drag_pointer(
        &mut self, ctx: &mut CapyEventCtx<'_>, part: Option<&HeaderPart>, event: &PointerEvent, hovered: bool,
    ) -> Option<Update<AppIntent>> {
        if matches!(event.source, PointerSource::Mouse { button: MouseButton::Middle }) {
            return match event.phase {
                PointerPhase::Down => {
                    let Some(HeaderPart::DrawingTab { id }) = part else { return None };
                    self.middle_close_id = Some(id.clone());
                    Some(Update::consumed().with_capture())
                }
                PointerPhase::Up => {
                    let id = self.middle_close_id.take()?;
                    let mut u = Update::consumed().with_release();
                    if hovered { u.push_intent(AppIntent::CloseDrawingTab(id)); }
                    Some(u)
                }
                PointerPhase::Cancel | PointerPhase::Leave => {
                    self.middle_close_id.take().map(|_| Update::consumed().with_release())
                }
                _ => None,
            };
        }
        match event.phase {
            PointerPhase::Down => {
                let Some(HeaderPart::DrawingTab { id }) = part else { return None };
                let order: Vec<String> = ctx.state().snapshot.as_deref()
                    .map(|s| s.document.tabs.iter().map(|t| t.id.clone()).collect()).unwrap_or_default();
                let drag = DocumentTabDragState::begin(id.clone(), order, event.pos, self.tab_strip_rect, event.now_ns)?;
                let grant = event.take_press_grant();
                self.tab_drag = Some((drag, grant));
                Some(Update::consumed().with_capture())
            }
            PointerPhase::Move => {
                let (drag, grant) = self.tab_drag.as_mut()?;
                match drag.pointer_move(event.pos, event.now_ns, POLICY_DRAG_SLOP) {
                    DocumentTabDragStep::MovedWindow => {
                        let g = grant.take();
                        self.tab_drag = None;
                        Some(match g {
                            Some(g) => Update::intent(AppIntent::Window(WindowCommand::StartMove(g))).with_release(),
                            None => Update::consumed().with_release(),
                        })
                    }
                    DocumentTabDragStep::Pending | DocumentTabDragStep::Updated => Some(Update::consumed()),
                }
            }
            PointerPhase::Up => {
                let (drag, _) = self.tab_drag.take()?;
                let current_order: Vec<String> = ctx.state().snapshot.as_deref()
                    .map(|s| s.document.tabs.iter().map(|t| t.id.clone()).collect()).unwrap_or_default();
                let mut u = Update::consumed().with_release();
                match drag.finish(hovered, &current_order) {
                    DocumentTabDropOutcome::Reorder { id, before_id } => {
                        u.push_intent(AppIntent::ReorderDrawingTab { id, before_id });
                    }
                    DocumentTabDropOutcome::Select { id } => u.push_intent(AppIntent::SelectDrawingTab(id)),
                    DocumentTabDropOutcome::Cancel => {}
                }
                Some(u)
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                self.tab_drag.take().map(|_| Update::consumed().with_release())
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_header_into(
        &mut self, ctx: &CapyCtx<'_>, snap: &UiSnapshot, geom: &HeaderGeometry,
        parts: &mut PartTable<HeaderPart>, mount: MountId, out: &mut CapyPaintCtx<'_>, ch: &mut Vec<NodeId>,
    ) -> Rect {
        paint_header_into(
            ctx, snap, geom, parts, mount, out, ch,
            self.tab_drag.as_ref().map(|(d, _)| d),
            &mut self.tab_strip_rect,
            &mut self.single_tab_rect,
        )
    }
}

fn single_document_title(snap: &UiSnapshot) -> String {
    let fallback = snap.settings.localization.text(MessageId::DOCUMENTS_UNTITLED);
    let entry = snap.document.tabs.iter().find(|t| t.active).or_else(|| snap.document.tabs.first()).map(|t| {
        DocumentTabEntry {
            title: t.title.as_str(), active: t.active, modified: snap.document.document_file.modified,
            width: t.width, height: t.height,
        }
    });
    format_single_document_title(entry.as_ref(), fallback.as_ref())
}

pub fn resolve_header_geometry(snapshot: &UiSnapshot, viewport_width: f32) -> HeaderGeometry {
    resolve_header_geometry_with_metrics(snapshot, viewport_width, &CAPY_METRICS)
}
pub fn resolve_header_geometry_with_metrics(
    snapshot: &UiSnapshot, viewport_width: f32, metrics: &CapyMetrics,
) -> HeaderGeometry {
    let chrome = WindowChromeState::from_flags(
        false, snapshot.layout.fullscreen, TiledEdges::default(), WindowCapabilities::default(),
    );
    resolve_header_geometry_with_chrome(snapshot, viewport_width, chrome, metrics)
}
pub fn resolve_header_geometry_with_chrome(
    snapshot: &UiSnapshot, viewport_width: f32, chrome: WindowChromeState, m: &CapyMetrics,
) -> HeaderGeometry {
    resolve_header_geometry_with_status(snapshot, viewport_width, chrome, m, None)
}
pub fn resolve_header_geometry_with_status(
    snapshot: &UiSnapshot, viewport_width: f32, chrome: WindowChromeState, m: &CapyMetrics,
    status: Option<&SystemStatus>,
) -> HeaderGeometry {
    use HeaderItem as I;
    let layout = &snapshot.layout.workspace.layout;
    let projected = layout.header.projected_for(snapshot.settings.platform);
    let (size, loc) = (projected.size, &snapshot.settings.localization);
    let (fullscreen, editing, docs) = (chrome.fullscreen || snapshot.layout.fullscreen, snapshot.customization.header_editing, snapshot.document.tabs.len().max(1));
    let title = single_document_title(snapshot);
    let menus_w = strip_natural_width(
        m.header_menu_bar_pad, m.header_menu_bar_gap, m.header_menu_bar_min_width,
        ApplicationMenu::ALL.iter().map(|am| header_menu_item_width(am.localized_label(loc).as_ref(), m)),
    );
    let sw = &snapshot.layout.workspace_switcher;
    let ws_w = if sw.is_empty() { m.header_workspaces_width } else {
        strip_natural_width(
            m.spacing.pad_compact, m.header_menu_bar_gap, m.header_workspaces_width,
            sw.iter().map(|c| header_workspace_item_width(&c.name, m)),
        )
    };
    let clock_w = if !fullscreen && !editing { 0.0 }
        else if let Some(t) = status.and_then(|st| st.clock_text.as_deref()) { header_clock_measured_width(t, m) }
        else if status.is_some() && !editing { 0.0 }
        else { m.header_clock_width };
    let battery_w = if (!fullscreen && !editing) || (status.is_some_and(|st| st.battery.is_none()) && !editing) { 0.0 }
        else { size.tile() };
    let item_metrics: Vec<HeaderMetric> = projected.entries().map(|entry| HeaderMetric {
        id: entry.id,
        width: match entry.item {
            I::MenuLabels => menus_w, I::Workspaces => ws_w,
            I::DocumentTitle if docs > 1 => HEADER_MULTI_TAB_BASE_WIDTH,
            I::DocumentTitle => header_single_title_width(&title, m),
            I::Clock => clock_w, I::Battery => battery_w, _ => size.tile(),
        },
    }).collect();
    let right_inset = layout.titlebar_insets[1].max(window_control_metrics(size).right_inset(chrome));
    projected.resolve_documents(viewport_width, [layout.titlebar_insets[0], right_inset], &item_metrics, editing, docs)
}

#[allow(clippy::too_many_arguments)]
fn paint_header_into(
    ctx: &CapyCtx<'_>, snap: &UiSnapshot, geom: &HeaderGeometry,
    parts: &mut PartTable<HeaderPart>, mount: MountId, out: &mut CapyPaintCtx<'_>, ch: &mut Vec<NodeId>,
    tab_drag: Option<&DocumentTabDragState>,
    tab_strip_rect: &mut Rect,
    single_tab_rect: &mut Option<(String, Rect)>,
) -> Rect {
    use {ApplicationMenu as AM, HeaderItem as I, HeaderPart as P};
    let (f, s, hk) = (ctx.frame(), ctx.state(), ComponentKey::Header);
    let (theme, glass, m) = (&f.theme, &s.glass, &f.theme.metrics);
    let layout = &snap.layout.workspace.layout;
    let projected = layout.header.projected_for(snap.settings.platform);
    let (size, zen, loc) = (geom.size, snap.layout.workspace.zen_mode, &snap.settings.localization);
    let (fullscreen, editing) = (f.chrome.fullscreen || snap.layout.fullscreen, snap.customization.header_editing);
    let (docs, pill_r, mut union_bounds) = (snap.document.tabs.len().max(1), size.tile() * 0.5, Rect::ZERO);
    let open_menu = match s.popups.open_menu_key() { Some(AppPopupKey::Application(menu)) => Some(*menu), _ => None };
    let paint_pill = |out: &mut CapyPaintCtx<'_>, b: &mut Rect, cls: CapySurface, r: Rect, sid: u32| {
        *b = b.union(r); out.record_damage(r);
        let (mode, bd) = glass.surface_state(GlassSurfaceId::HeaderBar(sid), zen);
        out.with_effect(f.zen_effect, |o| header_pill(o, theme, cls, r, pill_r, GlassState::new(mode, bd)));
    };
    let paint_zen = |out: &mut CapyPaintCtx<'_>, parts: &mut PartTable<HeaderPart>, b: &mut Rect, ch: &mut Vec<NodeId>, r: Rect| {
        *b = b.union(r); out.record_damage(r);
        let (mode, bd) = glass.surface_state(GlassSurfaceId::HeaderBar(u32::MAX), false);
        let hit = reg(parts, mount, P::ZenButton);
        let st = out.interaction_for_owned(&hk, &hit, Some(ZEN_NODE_ID));
        paint_zen_button(out, theme, r, snap.settings.settings.zen_icon.icon(), size.capy_icon() as f32, st, GlassState::new(mode, bd));
        out.shaped_hit(r, ShapeKind::Circle, Radii::uniform(r.width.min(r.height) * 0.5), CursorIcon::Pointer, hit);
        push_a11y(out, ch, ZEN_NODE_ID, || toggle_button("zen-capy", loc.text(MessageId::COMMAND_ZEN_MODE).as_ref(), r, zen, true));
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
        if !r.is_empty() { paint_pill(out, &mut union_bounds, CapySurface::HeaderBar, r, i as u32); }
    }
    let current_order: Vec<String> = snap.document.tabs.iter().map(|t| t.id.clone()).collect();
    let drag_snap = tab_drag.and_then(|d| {
        d.is_dragging_for_order(&current_order).then(|| d.visual_snapshot())
    });
    for placed in &geom.items {
        let Ok(entry) = projected.entry(placed.id) else { continue };
        let (id, item, rect) = (entry.id, entry.item, bounds_to_rect(placed.bounds));
        if rect.is_empty() { continue; }
        if item == I::Capy { paint_zen(out, parts, &mut union_bounds, ch, rect); continue; }
        if matches!(item, I::Clock | I::Battery) && !fullscreen && !editing { continue; }
        if (item == I::Clock && !editing && f.system_status.clock_text.is_none())
            || (item == I::Battery && !editing && f.system_status.battery.is_none()) { continue; }
        if !matches!(item, I::Space) && !geom.bars.iter().any(|b| b.items.contains(&id)) {
            let cls = if item == I::Workspaces { CapySurface::HeaderWorkspaces } else { CapySurface::HeaderBar };
            paint_pill(out, &mut union_bounds, cls, rect, 100 + id);
        }
        let item_hit = match item {
            I::Menu => Some(reg(parts, mount, P::MenuButton(AM::Primary))),
            I::Settings | I::Fullscreen | I::Tool { .. } => Some(reg(parts, mount, P::Item { id, item })),
            _ => None,
        };
        out.with_effect(f.zen_effect, |out| match item {
            I::DocumentTitle => {
                let tabs = &snap.document.tabs;
                *tab_strip_rect = rect;
                *single_tab_rect = (tabs.len() == 1).then(|| (tabs[0].id.clone(), rect));
                let entries: Vec<_> = tabs.iter().map(|t| DocumentTabEntry {
                    title: t.title.as_str(), active: t.active,
                    modified: t.active && snap.document.document_file.modified, width: t.width, height: t.height,
                }).collect();
                let compact = tabs.len() > 1 && DocumentTabs::compact(rect.width, tabs.len());
                let fallback = loc.text(MessageId::DOCUMENTS_UNTITLED);
                let drag = drag_snap.as_ref().map(|(src, dx, offsets)| DocumentTabDragVisual { source_index: *src, dragged_x: *dx, offsets });
                paint_document_tabs(out, theme, &DocumentTabsSpec { rect, tabs: &entries, compact, fallback_title: fallback.as_ref(), drag },
                    |out, idx, tab_r, close_r| {
                        if compact {
                            let hit = reg(parts, mount, P::DrawingTabCompact { id });
                            let st = out.interaction_for_owned(&hk, &hit, None);
                            if !zen { out.hit_unconditional_cursor(tab_r, CursorIcon::Pointer, hit); }
                            return (st, Interaction::NONE);
                        }
                        let tid = tabs[idx].id.clone();
                        let tab_hit = reg(parts, mount, P::DrawingTab { id: tid.clone() });
                        let tab_st = out.interaction_for_owned(&hk, &tab_hit, Some(NodeId(DRAWING_TAB_BASE + idx as u64)));
                        if !zen { out.hit_unconditional_cursor(tab_r, CursorIcon::Pointer, tab_hit); }
                        let close_st = close_r.map_or(Interaction::NONE, |cr| {
                            let c_hit = reg(parts, mount, P::DrawingTabClose { id: tid });
                            let cst = out.interaction_for_owned(&hk, &c_hit, None);
                            if !zen { out.hit_unconditional_cursor(cr, CursorIcon::Pointer, c_hit); }
                            cst
                        });
                        (tab_st, close_st)
                    },
                );
                if !zen && !tabs.is_empty() && out.declares_a11y() && !ch.contains(&DRAWING_TABS_NODE_ID) { ch.push(DRAWING_TABS_NODE_ID); }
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
                    let hit = reg(parts, mount, P::MenuButton(menu));
                    let st = out.interaction_for_owned(&hk, &hit, Some(menu_node_id(menu)));
                    if !zen { out.hit_unconditional_cursor(ir, CursorIcon::Pointer, hit); push_menu_a11y(out, mount, ch, loc, menu, ir); }
                    st
                });
            }
            I::Workspaces => {
                let sw = &snap.layout.workspace_switcher;
                let fallback_msg = if layout.panel_group(layer_ui::Panel::Histogram).is_some() { MessageId::WORKSPACE_BUILTIN_PHOTOGRAPHER }
                    else if layout.panel_group(layer_ui::Panel::Navigator).is_some() { MessageId::WORKSPACE_BUILTIN_ILLUSTRATOR }
                    else { MessageId::WORKSPACE_BUILTIN_PAINTER };
                let fallback = loc.text(fallback_msg);
                let names: Vec<&str> = sw.iter().map(|c| c.name.as_str()).collect();
                let widths: Vec<f32> = sw.iter().map(|c| header_workspace_item_width(&c.name, m)).collect();
                let active_ws = snap.layout.workspace_id.as_deref();
                let active_idx = active_ws.and_then(|aid| sw.iter().position(|c| c.id == aid));
                let ready = snap.layout.workspace_ready;
                paint_workspace_switcher(out, theme, &WorkspaceSwitcherSpec {
                    rect, compact: geom.compact.contains(&id), names: &names, widths: &widths,
                    active_idx, ready, fallback_title: fallback.as_ref(),
                }, |out, idx_opt, pr| {
                    let Some(idx) = idx_opt else {
                        let hit = reg(parts, mount, P::WorkspaceCompact);
                        let st = out.interaction_for_owned(&hk, &hit, None);
                        if !zen { out.hit_unconditional_cursor(pr, pointer_cursor(ready), hit); }
                        return st;
                    };
                    let (c, nid) = (&sw[idx], NodeId(WORKSPACE_SWITCH_BASE + idx as u64));
                    let hit = reg(parts, mount, P::WorkspaceSwitch { id: c.id.clone() });
                    let st = out.interaction_for_owned(&hk, &hit, Some(nid));
                    if !zen {
                        out.hit_unconditional_cursor(pr, pointer_cursor(ready), hit);
                        if idx < 100 {
                            push_a11y(out, ch, nid, || toggle_button(
                                format!("workspace-switch-{}", c.id), c.name.as_str(), pr, active_ws == Some(c.id.as_str()), ready,
                            ));
                        }
                    }
                    st
                });
            }
            I::Clock => if let Some(t) = f.system_status.clock_text.as_deref().or(editing.then_some("12:00")) {
                paint_header_clock(out, theme, rect, t);
            },
            I::Battery => if let Some(b) = f.system_status.battery.or_else(|| editing.then_some(Battery {
                percent: POLICY_PREVIEW_BATTERY_PERCENT, charging: false, low: false,
            })) {
                paint_battery_glyph(out, theme, rect, b, size.icon() as f32);
            },
            I::Menu | I::Settings | I::Fullscreen | I::Tool { .. } => {
                let (icon, enabled, selected, drawer_open, has_variants) = header_tool_state(snap, id, item, f.chrome, open_menu);
                let state = item_hit.map_or(Interaction::NONE, |h| out.interaction_for_owned(&hk, &h, None))
                    .with(Interaction::SELECTED, selected).with(Interaction::DISABLED, !enabled);
                paint_header_tool_tile(out, theme, &HeaderToolTileSpec {
                    rect, icon, icon_size: size.icon() as f32, state, drawer_open, has_variants,
                });
            }
            I::Space | I::Capy => {}
        });
        let skip_hit = matches!(item, I::Space | I::MenuLabels | I::DocumentTitle | I::Workspaces | I::Clock | I::Battery);
        if !zen && !skip_hit && item.title_bar_role(docs) != TitleBarRole::TitleBar {
            let enabled = header_tool_state(snap, id, item, f.chrome, open_menu).1;
            let hit = item_hit.unwrap_or_else(|| reg(parts, mount, P::Item { id, item }));
            out.hit_unconditional_cursor(rect, pointer_cursor(enabled), hit);
            if item == I::Menu { push_menu_a11y(out, mount, ch, loc, AM::Primary, rect); }
        }
    }
    for (zone, overflow) in geom.overflow.iter().enumerate() {
        let Some(ob) = overflow else { continue };
        let rect = bounds_to_rect(*ob);
        if rect.is_empty() { continue; }
        if !geom.bars.iter().any(|b| b.overflow == Some(zone)) {
            paint_pill(out, &mut union_bounds, CapySurface::HeaderBar, rect, 200 + zone as u32);
        }
        let hit = reg(parts, mount, P::Overflow { zone });
        let st = out.interaction_for_owned(&hk, &hit, None);
        out.with_effect(f.zen_effect, |out| paint_header_tool_tile(out, theme, &HeaderToolTileSpec {
            rect, icon: HEADER_OVERFLOW_ICON, icon_size: size.icon() as f32, state: st, drawer_open: false, has_variants: false,
        }));
        if !zen { out.hit_unconditional_cursor(rect, CursorIcon::Pointer, hit); }
    }
    if geom.capy_item.is_none() {
        let zr = bounds_to_rect(geom.zen_button);
        if !zr.is_empty() { paint_zen(out, parts, &mut union_bounds, ch, zr); }
    }
    let wc = out.with_effect(f.zen_effect, |o| paint_window_controls(o, parts, mount, f, size, !zen, Some(loc), ch));
    union_non_empty(union_bounds, wc)
}

pub(crate) fn emit_drawing_tabs(
    ctx: &CapyCtx<'_>, single_fallback: Option<&(String, Rect)>, tree: &mut TreeBuilder<ComponentKey>,
) {
    let s = ctx.state();
    let Some(snap) = s.snapshot.as_deref() else { return };
    let (mut ids, mut bounds) = (Vec::new(), Rect::ZERO);
    for (idx, t) in snap.document.tabs.iter().take(96).enumerate() {
        let Some(r) = s.find_header_rect(|p| matches!(p, HeaderPart::DrawingTab { id } if *id == t.id))
            .or_else(|| single_fallback.and_then(|(sid, r)| (*sid == t.id).then_some(*r)))
        else { continue };
        let tid = NodeId(DRAWING_TAB_BASE + idx as u64);
        let name = if t.active && snap.document.document_file.modified { format!("• {}", t.title) } else { t.title.clone() };
        if tree.push_node(tid, labeled_tab(format!("drawing-tab-{}", t.id), name, ak_rect(r))) {
            ids.push(tid); bounds = union_non_empty(bounds, r);
        }
    }
    if !ids.is_empty() {
        let label = snap.settings.localization.text(MessageId::NATIVE_HEADER_DRAWINGS);
        tree.push_node(DRAWING_TABS_NODE_ID, container_node(Role::TabList, "drawing-tabs", label.as_ref(), ak_rect(bounds), ids));
    }
}
pub(crate) fn window_title(snap: Option<&UiSnapshot>, loc: &Localizer) -> String {
    let app = layer_ui::bootstrap_view(loc).app_name;
    let Some(snap) = snap else { return app.to_string() };
    snap.document.tabs.iter().find(|t| t.active).or_else(|| snap.document.tabs.first())
        .map_or_else(|| app.to_string(), |t| {
            let mark = if snap.document.document_file.modified { "• " } else { "" };
            format!("{mark}{} · {app}", t.title)
        })
}
pub(crate) fn accessibility_action(ctx: &mut CapyEventCtx<'_>, req: &ActionRequest) -> Option<Update<AppIntent>> {
    use {ApplicationMenu as AM, HeaderPart as P};
    if req.action != Action::Click { return None; }
    let (s, node) = (ctx.state(), req.target_node);
    if node == ZEN_NODE_ID { return Some(action_update(UiAction::Invoke { command: CommandId::ZenMode })); }
    if let Some(resp) = WINDOW_CONTROL_A11Y.accessibility_action(
        req, |b| s.find_header_rect(|p| matches!(p, P::WindowControl(x) if *x == b)).is_some(), AppIntent::Window,
    ) { return Some(resp); }
    if let Some(idx) = index_in_range(node, HEADER_MENU_BASE, 16) {
        let menu = AM::ALL.get(idx).copied().or((idx == 8).then_some(AM::Primary));
        if let Some(menu) = menu && let Some(anchor) = s.find_header_rect(|p| matches!(p, P::MenuButton(m) if *m == menu)) {
            let opener = s.parts.header_mount().map(|m| (m, Some(node)));
            return Some(Update::intent(AppIntent::OpenAppMenu { menu, anchor, opener }));
        }
        return Some(Update::ignored());
    }
    if let Some(idx) = index_in_range(node, DRAWING_TAB_BASE, 100) {
        let mut r = Update::consumed();
        if let Some(t) = s.snapshot.as_deref().and_then(|sn| sn.document.tabs.get(idx)) {
            r.push_intent(AppIntent::SelectDrawingTab(t.id.clone()));
        }
        return Some(r);
    }
    if let Some(idx) = index_in_range(node, WORKSPACE_SWITCH_BASE, 100) {
        let action = s.snapshot.as_deref().and_then(|sn| sn.layout.workspace_switcher.get(idx))
            .map(|c| UiAction::WorkspaceManager { command: WorkspaceCommand::Switch { id: c.id.clone() } });
        return Some(maybe_action_update(action));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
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
                id: format!("tab-{i}"), title: format!("Drawing {i}"), active: i == 1, width: 1024, height: 768,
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
    fn multi_tab_supports_close_button_middle_click_horizontal_reorder_and_vertical_window_drag() {
        use layer_ui_kit::components::header::document_tab_close_rect;
        let (mut host, _) = make_host_with_tabs(3);
        let tree = host.build_accessibility_tree();
        let tab_rect = |author: &str| {
            let b = tree.nodes.iter().find(|(_, n)| n.author_id() == Some(author)).unwrap().1.bounds().unwrap();
            Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32)
        };
        let tab1 = tab_rect("drawing-tab-tab-1");
        let tab2 = tab_rect("drawing-tab-tab-2");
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
        let reorder_out = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, drag_to, [1400.0, 800.0], 7_000));
        assert!(reorder_out.ops.iter().any(|op| matches!(op, AppOutputOp::ReorderDrawingTab { id, before_id } if id == "tab-1" && before_id.as_deref() == Some("tab-3"))));

        let v_down = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, t1_pt, [1400.0, 800.0], 8_000)
            .with_press_grant(Some(grant(3)));
        let _ = host.dispatch_pointer(v_down);
        let v_out = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [t1_pt[0], t1_pt[1] + 16.0], [1400.0, 800.0], 9_000));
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
    fn menu_bar_hover_switches_between_open_application_menus() {
        let (mut host, _) = make_host_with_tabs(1);
        let file_r = host.target_rect(TargetQuery::Menu(ApplicationMenu::File)).unwrap();
        let edit_r = host.target_rect(TargetQuery::Menu(ApplicationMenu::Edit)).unwrap();
        assert!(edit_r.x > file_r.x);
        assert!(should_hover_switch_menu(ApplicationMenu::File, ApplicationMenu::Edit));
        assert!(!should_hover_switch_menu(ApplicationMenu::File, ApplicationMenu::File));
        assert!(!should_hover_switch_menu(ApplicationMenu::Primary, ApplicationMenu::Edit));
        assert!(!should_hover_switch_menu(ApplicationMenu::File, ApplicationMenu::Primary));
        assert!(host.open_menu_popup(ApplicationMenu::File, file_r, 1_000));
        assert!(host.open_menu_popup(ApplicationMenu::Edit, edit_r, 2_000));
        assert!(matches!(
            host.active_menu_popup().map(|m| &m.kind),
            Some(ctk::PopupKind::Menu { menu: AppPopupKey::Application(ApplicationMenu::Edit), .. })
        ));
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
