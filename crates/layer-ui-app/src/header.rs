use std::sync::Arc;

use accesskit::{Action, ActionRequest, HasPopup, Node, NodeId, Rect as AkRect, Role};
use ctk::a11y::{
    TreeBuilder, ak_rect, container_node, index_in_range, labeled_button, toggle_button,
};
use ctk::{
    DocumentTabBar, EventResponse, Interaction, MenuBar, PillStrip, PointerEvent, PointerPhase,
    WindowControlA11yIds, WindowControls, click_button_pointer, strip_natural_width,
};
pub use ctk::{
    FLOATING_WINDOW_CORNER_RADIUS, TiledEdges, WINDOW_CONTROL_SPACING, WindowCapabilities,
    WindowChromeState, WindowControlLabels, WindowControlMetrics,
};
use ctk_scene::Rect;
use layer_ui::{
    ApplicationMenu, CommandId, HeaderGeometry, HeaderItem, HeaderMetric, HeaderSize, Localizer,
    MessageId, TitleBarRole, UiAction, UiSnapshot, WorkspaceCommand, ZenIcon,
};
use layer_ui_kit::components::surface::{
    GlassState, header_centered_text, header_fallback_surface, header_icon, header_pill, zen_button,
};
use layer_ui_kit::metrics::header::*;
use layer_ui_kit::{
    CAPY_METRICS, CapyButton, CapyMetrics, CapySurface, CapyTabBar, CapyWindowControl,
    bounds_to_rect,
};

use crate::a11y::{
    DRAWING_TAB_BASE, DRAWING_TABS_NODE_ID, DRAWING_WORKSPACE_ROOT_NODE_ID, HEADER_MENU_BASE,
    HEADER_NODE_ID, WINDOW_CLOSE_NODE_ID, WINDOW_MAXIMIZE_NODE_ID, WINDOW_MINIMIZE_NODE_ID,
    WORKSPACE_SWITCH_BASE, ZEN_NODE_ID, action_response, labeled_tab, maybe_action_response,
    union_non_empty,
};
use crate::glass::GlassSurfaceId;
use crate::hit::{ComponentKey, HitTarget, WindowControlButton};
use crate::host::{BuildFrameCtx, CapyCtx, CapyEventCtx};
use crate::panels::AppMsg;
use crate::retained::{CHROME_DEP_GLASS, CHROME_DEP_HEADER, CHROME_DEP_THEME, CapyPaintCtx};

const WINDOW_CONTROL_A11Y: WindowControlA11yIds = WindowControlA11yIds {
    minimize: WINDOW_MINIMIZE_NODE_ID,
    maximize: WINDOW_MAXIMIZE_NODE_ID,
    close: WINDOW_CLOSE_NODE_ID,
};

const MENU_INFO: [(ApplicationMenu, &str); 9] = [
    (ApplicationMenu::File, "application-menu-file"),
    (ApplicationMenu::Edit, "application-menu-edit"),
    (ApplicationMenu::Image, "application-menu-image"),
    (ApplicationMenu::Layer, "application-menu-layer"),
    (ApplicationMenu::Select, "application-menu-select"),
    (ApplicationMenu::Filter, "application-menu-filter"),
    (ApplicationMenu::View, "application-menu-view"),
    (ApplicationMenu::Window, "application-menu-window"),
    (ApplicationMenu::Primary, "application-primary-menu"),
];

pub fn window_control_labels(localizer: &Localizer) -> WindowControlLabels<Arc<str>> {
    WindowControlLabels {
        minimize: localizer.text(MessageId::COMMON_WINDOW_MINIMIZE),
        maximize: localizer.text(MessageId::COMMON_WINDOW_MAXIMIZE),
        restore: localizer.text(MessageId::COMMON_WINDOW_RESTORE),
        close: localizer.text(MessageId::COMMON_CLOSE),
    }
}

pub fn window_control_metrics(size: HeaderSize) -> WindowControlMetrics {
    let icon_size = match size {
        HeaderSize::Small => WINDOW_CONTROL_ICON_SMALL,
        HeaderSize::Medium => WINDOW_CONTROL_ICON_MEDIUM,
        HeaderSize::Large => WINDOW_CONTROL_ICON_LARGE,
    };
    WindowControlMetrics {
        tile: size.tile(), margin: size.item_gap(), icon_size, spacing: WINDOW_CONTROL_SPACING,
    }
}

pub fn window_control_buttons(
    size: HeaderSize, viewport_width: f32, chrome: WindowChromeState,
) -> Vec<(WindowControlButton, Rect)> {
    window_control_metrics(size).buttons(viewport_width, chrome)
}

fn paint_window_controls(
    out: &mut CapyPaintCtx<'_>, f: &BuildFrameCtx<'_>, size: HeaderSize, emit_hits: bool,
) -> Rect {
    WindowControls {
        class_standard: CapyWindowControl::Standard, class_close: CapyWindowControl::Close,
        metrics: window_control_metrics(size), viewport_width: f.viewport[0],
        chrome: f.chrome, states: f.window_control_states, emit_hits,
    }
    .paint(out, &f.theme, |button| HitTarget::WindowControl { button })
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct HeaderComponent;

impl HeaderComponent {
    pub(crate) fn fingerprint(&self, ctx: &CapyCtx<'_>) -> u64 {
        let (f, s) = (ctx.frame(), ctx.state());
        s.generations.stamp_with(
            CHROME_DEP_HEADER | CHROME_DEP_THEME | CHROME_DEP_GLASS,
            (
                f.snapshot.is_some(), f.viewport[0].to_bits(), f.scale.to_bits(), f.dark,
                f.snapshot.is_some_and(|snap| snap.layout.workspace.zen_mode),
                f.zen_effect, f.chrome, f.window_control_states, f.colors_fp,
            ),
        )
    }

    pub(crate) fn build(&mut self, ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
        let f = ctx.frame();
        let bounds = if let (Some(snapshot), Some(geometry)) = (f.snapshot, f.header_geometry) {
            paint_header_into(ctx, snapshot, geometry, out)
        } else {
            let m = &f.theme.metrics;
            let header_size = HeaderSize::Small;
            let strip = Rect::new(0.0, 0.0, f.viewport[0], header_size.height());
            if !strip.is_empty() { out.hit_unconditional(strip, HitTarget::HeaderDragRegion); }
            let inset = m.header_fallback_inset;
            let fallback_rect = Rect::new(
                inset,
                inset,
                (f.viewport[0] - inset * 2.0).max(FALLBACK_MIN_WIDTH),
                m.header_fallback_height,
            );
            header_fallback_surface(out, &f.theme, fallback_rect);
            union_non_empty(fallback_rect, paint_window_controls(out, f, header_size, true))
        };
        out.set_base_rect(bounds, false);
        declare_a11y(ctx, out);
    }

    pub(crate) fn handle_pointer(
        &mut self, ctx: &mut CapyEventCtx<'_>, hit: Option<&HitTarget>, hit_rect: Rect,
        event: &PointerEvent, interaction: Interaction,
    ) -> EventResponse<AppMsg> {
        let hovered = interaction.contains(Interaction::HOVER);
        match hit {
            Some(HitTarget::DrawingTab { id }) => {
                return click_button_pointer(event.phase, hovered, || {
                    AppMsg::SelectDrawingTab(id.clone())
                });
            }
            Some(HitTarget::WorkspaceSwitch { id }) => {
                return click_button_pointer(event.phase, hovered, || {
                    AppMsg::Ui(UiAction::WorkspaceManager {
                        command: WorkspaceCommand::Switch { id: id.clone() },
                    })
                });
            }
            _ => {}
        }
        if event.phase == PointerPhase::Down {
            match hit {
                Some(HitTarget::ZenButton) => {
                    return EventResponse::action(AppMsg::Ui(UiAction::Invoke {
                        command: CommandId::ZenMode,
                    }));
                }
                Some(HitTarget::HeaderMenuButton { menu }) => {
                    return EventResponse::consumed().with_msg(AppMsg::OpenMenu(*menu, hit_rect));
                }
                Some(HitTarget::HeaderItem { id, item }) => {
                    let action = match item {
                        HeaderItem::Capy => UiAction::Invoke { command: CommandId::ZenMode },
                        HeaderItem::Settings => UiAction::Invoke { command: CommandId::Settings },
                        _ => UiAction::ActivateHeaderItem { id: *id },
                    };
                    return EventResponse::action(AppMsg::Ui(action));
                }
                _ => {}
            }
        }
        let is_drag =
            event.phase == PointerPhase::Down && matches!(hit, Some(HitTarget::HeaderDragRegion));
        let control = match hit {
            Some(HitTarget::WindowControl { button }) => Some(*button),
            _ => None,
        };
        ctx.state_mut()
            .window_chrome
            .handle_pointer(is_drag, control, event, interaction, AppMsg::Window)
            .unwrap_or_else(|| {
                if event.phase == PointerPhase::Down {
                    EventResponse::ignored()
                } else {
                    EventResponse::ignored().with_release()
                }
            })
    }
}

fn active_document_title(snapshot: &UiSnapshot) -> String {
    let Some(tab) = snapshot.document.tabs.iter().find(|t| t.active) else {
        return snapshot.settings.localization.text(MessageId::DOCUMENTS_UNTITLED).to_string();
    };
    if tab.width > 0 && tab.height > 0 {
        format!("{} · {} × {}", tab.title, tab.width, tab.height)
    } else {
        tab.title.clone()
    }
}

fn workspace_item_width(name: &str, m: &CapyMetrics) -> f32 {
    (name.chars().count() as f32 * m.header_menu_char_width + WORKSPACE_ITEM_PAD)
        .clamp(WORKSPACE_ITEM_MIN_WIDTH, WORKSPACE_ITEM_MAX_WIDTH)
}

fn menu_item_width(label: &str, m: &CapyMetrics) -> f32 {
    (label.chars().count() as f32 * m.header_menu_char_width + m.header_menu_item_pad)
        .max(m.header_menu_item_min_width)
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
    snapshot: &UiSnapshot, viewport_width: f32, chrome: WindowChromeState, metrics: &CapyMetrics,
) -> HeaderGeometry {
    let layout = &snapshot.layout.workspace.layout;
    let projected = layout.header.projected_for(snapshot.settings.platform);
    let size = projected.size;
    let active_title = active_document_title(snapshot);
    let loc = &snapshot.settings.localization;
    let menus_w = strip_natural_width(
        metrics.header_menu_bar_pad, metrics.header_menu_bar_gap, metrics.header_menu_bar_min_width,
        ApplicationMenu::ALL.iter().map(|m| menu_item_width(m.localized_label(loc).as_ref(), metrics)),
    );
    let switcher = &snapshot.layout.workspace_switcher;
    let workspaces_w = if switcher.is_empty() {
        metrics.header_workspaces_width
    } else {
        strip_natural_width(
            metrics.header_menu_bar_pad, metrics.spacing.sm, metrics.header_workspaces_width,
            switcher.iter().map(|c| workspace_item_width(&c.name, metrics)),
        )
    };
    let item_metrics: Vec<HeaderMetric> = projected.entries().map(|entry| {
        let width = match entry.item {
            HeaderItem::MenuLabels => menus_w,
            HeaderItem::Workspaces => workspaces_w,
            HeaderItem::DocumentTitle => {
                (active_title.chars().count() as f32 * metrics.header_title_char_width
                    + metrics.header_title_pad)
                    .clamp(metrics.header_title_min_width, metrics.header_title_max_width)
            }
            HeaderItem::Clock => metrics.header_clock_width,
            HeaderItem::Battery => metrics.header_battery_width,
            _ => size.tile(),
        };
        HeaderMetric { id: entry.id, width }
    }).collect();
    let right_inset =
        layout.titlebar_insets[1].max(window_control_metrics(size).right_inset(chrome));
    projected.resolve_documents(
        viewport_width, [layout.titlebar_insets[0], right_inset], &item_metrics,
        snapshot.customization.header_editing, snapshot.document.tabs.len().max(1),
    )
}

fn paint_header_into(
    ctx: &CapyCtx<'_>, snapshot: &UiSnapshot, geometry: &HeaderGeometry, out: &mut CapyPaintCtx<'_>,
) -> Rect {
    let f = ctx.frame();
    let (theme, glass, m) = (&f.theme, &ctx.state().glass, &f.theme.metrics);
    let layout = &snapshot.layout.workspace.layout;
    let projected = layout.header.projected_for(snapshot.settings.platform);
    let (size, zen_mode) = (geometry.size, snapshot.layout.workspace.zen_mode);
    let (documents, pill_radius) = (snapshot.document.tabs.len().max(1), size.tile() * 0.5);
    let mut union_bounds = Rect::ZERO;

    let paint_pill = |out: &mut CapyPaintCtx<'_>, bounds: &mut Rect, class: CapySurface,
                      rect: Rect, surface_id: u32| {
        *bounds = bounds.union(rect);
        out.record_damage(rect);
        let (mode, bd) = glass.surface_state(GlassSurfaceId::HeaderBar(surface_id), zen_mode);
        out.with_effect(f.zen_effect, |out| {
            header_pill(out, theme, class, rect, pill_radius, GlassState::new(mode, bd));
        });
    };
    let paint_zen = |out: &mut CapyPaintCtx<'_>, bounds: &mut Rect, rect: Rect| {
        *bounds = bounds.union(rect);
        out.record_damage(rect);
        let (mode, bd) = glass.surface_state(GlassSurfaceId::HeaderBar(u32::MAX), false);
        zen_button(
            out, theme, rect, ZenIcon::LookingUp.icon(), size.icon() as f32,
            zen_mode, GlassState::new(mode, bd),
        );
        out.hit_unconditional(rect, HitTarget::ZenButton);
    };

    if !zen_mode {
        let strip = Rect::new(0.0, 0.0, f.viewport[0], size.height());
        if !strip.is_empty() { out.hit_unconditional(strip, HitTarget::HeaderDragRegion); }
        for region in &geometry.native_drag_regions {
            let r = bounds_to_rect(*region);
            if !r.is_empty() { out.hit_unconditional(r, HitTarget::HeaderDragRegion); }
        }
    }

    for (bar_idx, bar) in geometry.bars.iter().enumerate() {
        let rect = bounds_to_rect(bar.bounds);
        if !rect.is_empty() {
            paint_pill(out, &mut union_bounds, CapySurface::HeaderBar, rect, bar_idx as u32);
        }
    }

    let active_title = active_document_title(snapshot);
    let loc = &snapshot.settings.localization;
    for placed in &geometry.items {
        let Ok(entry) = projected.entry(placed.id) else { continue };
        let rect = bounds_to_rect(placed.bounds);
        if rect.is_empty() { continue; }
        if entry.item == HeaderItem::Capy {
            paint_zen(out, &mut union_bounds, rect);
            continue;
        }
        let in_bar = geometry.bars.iter().any(|b| b.items.contains(&entry.id));
        if !in_bar && !matches!(entry.item, HeaderItem::Space) {
            let class = match entry.item {
                HeaderItem::DocumentTitle => CapySurface::HeaderDocumentTab,
                HeaderItem::Workspaces => CapySurface::HeaderWorkspaces,
                _ => CapySurface::HeaderBar,
            };
            paint_pill(out, &mut union_bounds, class, rect, 100 + entry.id);
        }

        out.with_effect(f.zen_effect, |out| match entry.item {
            HeaderItem::DocumentTitle => {
                let tabs = &snapshot.document.tabs;
                DocumentTabBar {
                    class: CapyTabBar::Document, rect, title: active_title.as_str(),
                    tab_count: tabs.len(), pad_x: m.spacing.xl, emit_hits: !zen_mode,
                }
                .paint(out, theme, |idx| HitTarget::DrawingTab { id: tabs[idx].id.clone() });
            }
            HeaderItem::MenuLabels => {
                let compact = geometry.compact.contains(&entry.id)
                    || rect.width < m.header_compact_menu_threshold;
                let labels = ApplicationMenu::ALL.map(|menu| menu.localized_label(loc));
                let raw_widths = labels.each_ref().map(|l| menu_item_width(l.as_ref(), m));
                MenuBar {
                    class: CapyButton::Ghost, rect, compact,
                    compact_icon: m.icons.menu, compact_icon_size: size.icon() as f32,
                    compact_inset: m.spacing.lg, compact_min_size: m.icon.chevron,
                    pad: m.header_menu_bar_pad, gap: m.header_menu_bar_gap,
                    min_item_width: MENU_BAR_MIN_ITEM_WIDTH,
                    labels: &labels, raw_widths: &raw_widths, emit_hits: !zen_mode,
                }
                .paint(
                    out, theme,
                    || HitTarget::HeaderMenuButton { menu: ApplicationMenu::Primary },
                    |idx| HitTarget::HeaderMenuButton { menu: ApplicationMenu::ALL[idx] },
                );
            }
            HeaderItem::Workspaces => {
                let switcher = &snapshot.layout.workspace_switcher;
                if switcher.is_empty() {
                    let ws_msg = if layout.panel_group(layer_ui::Panel::Histogram).is_some() {
                        MessageId::WORKSPACE_BUILTIN_PHOTOGRAPHER
                    } else if layout.panel_group(layer_ui::Panel::Navigator).is_some() {
                        MessageId::WORKSPACE_BUILTIN_ILLUSTRATOR
                    } else {
                        MessageId::WORKSPACE_BUILTIN_PAINTER
                    };
                    let label = loc.text(ws_msg);
                    header_centered_text(
                        out,
                        theme,
                        rect,
                        WORKSPACE_TITLE_INSET,
                        label.as_ref(),
                        m.typography.label.size,
                        false,
                    );
                } else {
                    let active_idx = snapshot.layout.workspace_id.as_deref()
                        .and_then(|id| switcher.iter().position(|c| c.id == id));
                    PillStrip {
                        class: CapyButton::Pill,
                        rect,
                        pad: m.spacing.sm,
                        gap: m.spacing.sm,
                        vertical_inset: m.spacing.md,
                        min_pill_height: PILL_MIN_HEIGHT,
                        min_item_width: PILL_MIN_ITEM_WIDTH,
                        min_avail_width: PILL_MIN_AVAIL_WIDTH,
                        text_pad_x: m.spacing.sm,
                        min_text_width: PILL_MIN_TEXT_WIDTH,
                        count: switcher.len(),
                        active_idx,
                        emit_hits: !zen_mode,
                    }
                    .paint(
                        out, theme,
                        |idx| workspace_item_width(&switcher[idx].name, m),
                        |idx| switcher[idx].name.as_str(),
                        |idx| HitTarget::WorkspaceSwitch { id: switcher[idx].id.clone() },
                    );
                }
            }
            HeaderItem::Clock => header_centered_text(
                out, theme, rect, m.spacing.md, "12:00", m.typography.body.size, true,
            ),
            HeaderItem::Battery => header_centered_text(
                out, theme, rect, m.spacing.sm, "100%", m.typography.caption.size, true,
            ),
            HeaderItem::Menu | HeaderItem::Settings | HeaderItem::Fullscreen
            | HeaderItem::Tool { .. } => {
                let icon = match entry.item {
                    HeaderItem::Menu => "menu",
                    HeaderItem::Settings => "settings",
                    HeaderItem::Fullscreen => "fullscreen-enter",
                    HeaderItem::Tool { control } => control.icon(),
                    _ => "menu",
                };
                header_icon(out, theme, rect, icon, size.icon() as f32);
            }
            HeaderItem::Space | HeaderItem::Capy => {}
        });

        let skip_hit = matches!(
            entry.item,
            HeaderItem::Space | HeaderItem::MenuLabels | HeaderItem::DocumentTitle
        ) || (entry.item == HeaderItem::Workspaces
            && !snapshot.layout.workspace_switcher.is_empty());
        if !zen_mode && !skip_hit && entry.item.title_bar_role(documents) != TitleBarRole::TitleBar {
            let target = if matches!(entry.item, HeaderItem::Menu) {
                HitTarget::HeaderMenuButton { menu: ApplicationMenu::Primary }
            } else {
                HitTarget::HeaderItem { id: entry.id, item: entry.item }
            };
            out.hit_unconditional(rect, target);
        }
    }

    if geometry.capy_item.is_none() {
        let zen_rect = bounds_to_rect(geometry.zen_button);
        if !zen_rect.is_empty() { paint_zen(out, &mut union_bounds, zen_rect); }
    }

    let wc_bounds = out.with_effect(f.zen_effect, |out| {
        paint_window_controls(out, f, size, !zen_mode)
    });
    union_non_empty(union_bounds, wc_bounds)
}

pub(crate) fn emit_drawing_tabs(ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>) {
    let state = ctx.state();
    let Some(snap) = state.snapshot.as_deref() else { return; };
    let (mut tab_ids, mut tabs_bounds) = (Vec::new(), Rect::ZERO);
    for (idx, tab) in snap.document.tabs.iter().take(96).enumerate() {
        let Some(rect) =
            state.hits.find_rect(|t| matches!(t, HitTarget::DrawingTab { id } if *id == tab.id))
        else { continue };
        let tid = NodeId(DRAWING_TAB_BASE + idx as u64);
        let name = if tab.active && snap.document.document_file.modified {
            format!("• {}", tab.title)
        } else {
            tab.title.clone()
        };
        if tree.push_node(tid, labeled_tab(format!("drawing-tab-{}", tab.id), name, ak_rect(rect))) {
            tab_ids.push(tid);
            tabs_bounds = union_non_empty(tabs_bounds, rect);
        }
    }
    if !tab_ids.is_empty() {
        let label = snap.settings.localization.text(MessageId::NATIVE_HEADER_DRAWINGS);
        tree.push_node(
            DRAWING_TABS_NODE_ID,
            container_node(Role::TabList, "drawing-tabs", label.as_ref(), ak_rect(tabs_bounds), tab_ids),
        );
    }
}

fn declare_a11y(ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
    if !out.declares_a11y() { return; }
    let (f, state) = (ctx.frame(), ctx.state());
    let (snap, loc) = (f.snapshot, state.localizer());
    let hit_rect = |pred: &dyn Fn(&HitTarget) -> bool| {
        out.hit_iter().find_map(|(r, t)| pred(t).then_some(*r))
    };
    let (mut nodes, mut header_children): (Vec<(NodeId, Node)>, Vec<NodeId>) = Default::default();
    let push = |nodes: &mut Vec<(NodeId, Node)>, children: &mut Vec<NodeId>, id: NodeId, node: Node| {
        if !nodes.iter().any(|(n, _)| *n == id) {
            nodes.push((id, node));
            children.push(id);
        }
    };

    if let Some(zen_rect) = hit_rect(&|t| matches!(t, HitTarget::ZenButton)) {
        let zen_label = loc.text(MessageId::COMMAND_ZEN_MODE);
        let zen = toggle_button(
            "zen-capy", zen_label.as_ref(), zen_rect,
            snap.is_some_and(|s| s.layout.workspace.zen_mode), true,
        );
        push(&mut nodes, &mut header_children, ZEN_NODE_ID, zen);
    }

    for (rect, target) in out.hit_iter() {
        if let HitTarget::HeaderMenuButton { menu } = target
            && let Some((idx, (_, author_id))) =
                MENU_INFO.iter().enumerate().find(|(_, (m, _))| *m == *menu)
        {
            let mut btn = labeled_button(*author_id, menu.localized_label(&loc).as_ref(), *rect);
            btn.set_has_popup(HasPopup::Menu);
            push(&mut nodes, &mut header_children, NodeId(HEADER_MENU_BASE + idx as u64), btn);
        }
    }

    if let Some(snap) = snap {
        let has_tab = |t: &HitTarget| match t {
            HitTarget::DrawingTab { id } => snap.document.tabs.iter().take(96).any(|tab| tab.id == *id),
            _ => false,
        };
        if out.hit_iter().any(|(_, t)| has_tab(t)) { header_children.push(DRAWING_TABS_NODE_ID); }
        let active_ws = snap.layout.workspace_id.as_deref();
        for (idx, choice) in snap.layout.workspace_switcher.iter().take(100).enumerate() {
            let Some(rect) =
                hit_rect(&|t| matches!(t, HitTarget::WorkspaceSwitch { id } if *id == choice.id))
            else { continue };
            let btn = toggle_button(
                format!("workspace-switch-{}", choice.id), choice.name.as_str(),
                rect, active_ws == Some(choice.id.as_str()), snap.layout.workspace_ready,
            );
            push(&mut nodes, &mut header_children, NodeId(WORKSPACE_SWITCH_BASE + idx as u64), btn);
        }
    }

    let labels = window_control_labels(&loc);
    WINDOW_CONTROL_A11Y.declare(
        &labels, f.chrome.maximized,
        |button| hit_rect(&|t| matches!(t, HitTarget::WindowControl { button: b } if *b == button)),
        |id, node| push(&mut nodes, &mut header_children, id, node),
    );

    if header_children.is_empty() { return; }
    for (id, node) in nodes { out.a11y(None, id, || node); }
    let header_h = f.header_geometry.map_or(A11Y_FALLBACK_HEIGHT, |g| g.size.height());
    let bounds = AkRect::new(0.0, 0.0, f64::from(f.viewport[0]), f64::from(header_h));
    let header_label = loc.text(MessageId::NATIVE_HEADER_APPLICATION_HEADER);
    out.a11y(Some(DRAWING_WORKSPACE_ROOT_NODE_ID), HEADER_NODE_ID, || {
        container_node(Role::Toolbar, "title-bar", header_label.as_ref(), bounds, header_children)
    });
}

pub(crate) fn window_title(snap: Option<&UiSnapshot>, loc: &Localizer) -> String {
    let app_name = layer_ui::bootstrap_view(loc).app_name;
    let Some(snap) = snap else { return app_name.to_string(); };
    match snap.document.tabs.iter().find(|t| t.active).or_else(|| snap.document.tabs.first()) {
        Some(tab) => {
            let mark = if snap.document.document_file.modified { "• " } else { "" };
            format!("{mark}{} · {app_name}", tab.title)
        }
        None => app_name.to_string(),
    }
}

pub(crate) fn accessibility_action(
    ctx: &mut CapyEventCtx<'_>, req: &ActionRequest,
) -> Option<EventResponse<AppMsg>> {
    if req.action != Action::Click { return None; }
    let state = ctx.state();
    if req.target_node == ZEN_NODE_ID {
        return Some(action_response(UiAction::Invoke { command: CommandId::ZenMode }));
    }
    if let Some(resp) = WINDOW_CONTROL_A11Y.accessibility_action(
        req,
        |button| {
            state.hits
                .find_rect(|t| matches!(t, HitTarget::WindowControl { button: b } if *b == button))
                .is_some()
        },
        AppMsg::Window,
    ) {
        return Some(resp);
    }
    if let Some(idx) = index_in_range(req.target_node, HEADER_MENU_BASE, 16) {
        if let Some(&(menu, _)) = MENU_INFO.get(idx)
            && let Some(anchor) = state.hits.find_rect(|t| {
                matches!(t, HitTarget::HeaderMenuButton { menu: m } if *m == menu)
            })
        {
            let mut r = EventResponse::action(AppMsg::OpenMenu(menu, anchor));
            r.popup_changed = true;
            r.a11y_changed = true;
            return Some(r);
        }
        return Some(EventResponse::default());
    }
    if let Some(idx) = index_in_range(req.target_node, DRAWING_TAB_BASE, 100) {
        let mut r = EventResponse::consumed();
        if let Some(tab) = state.snapshot.as_deref().and_then(|s| s.document.tabs.get(idx)) {
            r.messages.push(AppMsg::SelectDrawingTab(tab.id.clone()));
        }
        return Some(r);
    }
    if let Some(idx) = index_in_range(req.target_node, WORKSPACE_SWITCH_BASE, 100) {
        let action = state.snapshot.as_deref()
            .and_then(|s| s.layout.workspace_switcher.get(idx))
            .map(|choice| UiAction::WorkspaceManager {
                command: WorkspaceCommand::Switch { id: choice.id.clone() },
            });
        return Some(maybe_action_response(action));
    }
    None
}
