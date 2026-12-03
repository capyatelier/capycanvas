use std::hash::{Hash, Hasher};
use std::sync::Arc;

use accesskit::{Action, ActionRequest, HasPopup, Node, NodeId, Rect as AkRect, Role};
use ctk::a11y::{TreeBuilder, ak_rect, labeled_button, set_click_enabled, toggled};
use ctk::{
    EventResponse, Interaction, PointerEvent, PointerPhase, StillBackdropRect, Variant,
    WindowControlA11yIds, WindowControls, click_button_pointer, emit_centered_icon,
    emit_centered_text, emit_document_tab_bar, emit_menu_bar, emit_pill_strip, strip_natural_width,
};
pub use ctk::{
    FLOATING_WINDOW_CORNER_RADIUS, TiledEdges, WINDOW_CONTROL_SPACING, WindowCapabilities,
    WindowChromeState, WindowControlColors, WindowControlLabels, WindowControlMetrics,
};
use ctk_scene::{DrawCmd, EffectId, GlassMode, Radii, Rect, ShapeKind, TransformId};
use layer_ui::{
    ApplicationMenu, CommandId, HeaderGeometry, HeaderItem, HeaderMetric, HeaderSize, Localizer,
    MessageId, TitleBarRole, UiAction, UiSnapshot, WorkspaceCommand, ZenIcon,
};

use crate::a11y::{
    DRAWING_TAB_BASE, DRAWING_TABS_NODE_ID, DRAWING_WORKSPACE_ROOT_NODE_ID, HEADER_MENU_BASE,
    HEADER_NODE_ID, WINDOW_CLOSE_NODE_ID, WINDOW_MAXIMIZE_NODE_ID, WINDOW_MINIMIZE_NODE_ID,
    WORKSPACE_SWITCH_BASE, ZEN_NODE_ID, action_response, labeled_tab, maybe_action_response,
    union_non_empty,
};
use crate::glass::{GlassOwnership, GlassSurfaceId};
use crate::hit::{ComponentKey, HitTarget, WindowControlButton};
use crate::host::{CapyCtx, CapyEventCtx};
use crate::panels::AppMsg;
use crate::retained::SubtreeBuilder;
use crate::theme::{CAPY_TOKENS, CapyTokens, InkVariant, SurfaceVariant, bounds_to_rect, selected_if};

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
    WindowControlMetrics {
        tile: size.tile(),
        margin: size.item_gap(),
        icon_size: match size { HeaderSize::Small => 16.0, HeaderSize::Medium => 20.0, HeaderSize::Large => 24.0 },
        spacing: WINDOW_CONTROL_SPACING,
    }
}

pub fn window_control_buttons(size: HeaderSize, viewport_width: f32, chrome: WindowChromeState) -> Vec<(WindowControlButton, Rect)> {
    window_control_metrics(size).buttons(viewport_width, chrome)
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct HeaderComponent;

impl HeaderComponent {
    pub(crate) fn fingerprint(&self, ctx: &CapyCtx<'_>) -> u64 {
        let (f, s) = (ctx.frame(), ctx.state());
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (
            f.snapshot.is_some(), s.generations.header_gen, s.generations.theme_gen, s.generations.glass_gen,
            f.viewport[0].to_bits(), f.scale.to_bits(), f.dark,
            f.snapshot.is_some_and(|snap| snap.layout.workspace.zen_mode),
            f.zen_effect, f.chrome, f.window_control_states, f.colors_fp,
        ).hash(&mut h);
        h.finish()
    }

    pub(crate) fn build(&mut self, ctx: &CapyCtx<'_>, out: &mut SubtreeBuilder) {
        let f = ctx.frame();
        if let (Some(snapshot), Some(geometry)) = (f.snapshot, f.header_geometry) {
            out.base_rect = paint_header_into(ctx, snapshot, geometry, out);
            declare_a11y(ctx, out);
            return;
        }
        let theme = &f.tokens;
        let colors = &f.tokens.color;
        let header_size = HeaderSize::Small;
        let header_strip = Rect::new(0.0, 0.0, f.viewport[0], header_size.height());
        if !header_strip.is_empty() { out.hits.push(header_strip, true, None, HitTarget::HeaderDragRegion); }
        let inset = theme.header_fallback_inset;
        let fallback_rect = Rect::new(inset, inset, (f.viewport[0] - inset * 2.0).max(64.0), theme.header_fallback_height);
        let radii = Radii::uniform(theme.radius.surface);
        out.list.push(DrawCmd::GlassPanel {
            rect: fallback_rect, radii, tint: colors.surface_subtle.0, border_color: colors.border.0,
            border_width: theme.border.standard, mode: GlassMode::StillContentBlur,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
        });
        out.still_backdrops.push(StillBackdropRect { rect: fallback_rect, radii });
        out.content_damage_base.push(fallback_rect);
        let wc_colors = WindowControlColors { fill: colors.surface_subtle.0, border: colors.border.0, icon: colors.text.0 };
        let wc_bounds = WindowControls::emit_into(
            window_control_metrics(header_size), f.viewport[0], f.chrome, f.window_control_states,
            wc_colors, theme.icons, EffectId::ROOT, true, out, |button| HitTarget::WindowControl { button },
        );
        out.base_rect = union_non_empty(fallback_rect, wc_bounds);
        declare_a11y(ctx, out);
    }

    pub(crate) fn handle_pointer(
        &mut self, ctx: &mut CapyEventCtx<'_>, hit: Option<&HitTarget>, hit_rect: Rect,
        event: &PointerEvent, interaction: Interaction,
    ) -> EventResponse<AppMsg> {
        let hovered = interaction.contains(Interaction::HOVER);
        match hit {
            Some(HitTarget::DrawingTab { id }) => {
                return click_button_pointer(event.phase, hovered, || AppMsg::SelectDrawingTab(id.clone()));
            }
            Some(HitTarget::WorkspaceSwitch { id }) => {
                return click_button_pointer(event.phase, hovered, || AppMsg::Ui(UiAction::WorkspaceManager {
                    command: WorkspaceCommand::Switch { id: id.clone() },
                }));
            }
            _ => {}
        }
        if event.phase == PointerPhase::Down {
            match hit {
                Some(HitTarget::ZenButton) => {
                    return EventResponse::action(AppMsg::Ui(UiAction::Invoke { command: CommandId::ZenMode }));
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
        let is_drag = event.phase == PointerPhase::Down && matches!(hit, Some(HitTarget::HeaderDragRegion));
        let control = match hit { Some(HitTarget::WindowControl { button }) => Some(*button), _ => None };
        ctx.state_mut().window_chrome.handle_pointer(is_drag, control, event, interaction, AppMsg::Window).unwrap_or_else(|| {
            if event.phase == PointerPhase::Down { EventResponse::ignored() } else { EventResponse::ignored().with_release() }
        })
    }
}

fn active_document_title(snapshot: &UiSnapshot) -> String {
    let Some(tab) = snapshot.document.tabs.iter().find(|t| t.active) else { return "Untitled".to_owned(); };
    if tab.width > 0 && tab.height > 0 { format!("{} · {} × {}", tab.title, tab.width, tab.height) } else { tab.title.clone() }
}

fn workspace_item_width(name: &str, theme: &CapyTokens) -> f32 {
    (name.chars().count() as f32 * theme.header_menu_char_width + 18.0).clamp(48.0, 130.0)
}

fn menu_item_width(label: &str, theme: &CapyTokens) -> f32 {
    (label.chars().count() as f32 * theme.header_menu_char_width + theme.header_menu_item_pad).max(theme.header_menu_item_min_width)
}

pub fn resolve_header_geometry(snapshot: &UiSnapshot, viewport_width: f32) -> HeaderGeometry {
    resolve_header_geometry_with_theme(snapshot, viewport_width, &CAPY_TOKENS)
}

pub fn resolve_header_geometry_with_theme(snapshot: &UiSnapshot, viewport_width: f32, theme: &CapyTokens) -> HeaderGeometry {
    let chrome = WindowChromeState::from_flags(false, snapshot.layout.fullscreen, TiledEdges::default(), WindowCapabilities::default());
    resolve_header_geometry_with_chrome(snapshot, viewport_width, chrome, theme)
}

pub fn resolve_header_geometry_with_chrome(
    snapshot: &UiSnapshot, viewport_width: f32, chrome: WindowChromeState, theme: &CapyTokens,
) -> HeaderGeometry {
    let layout = &snapshot.layout.workspace.layout;
    let projected = layout.header.projected_for(snapshot.settings.platform);
    let size = projected.size;
    let active_title = active_document_title(snapshot);
    let loc = &snapshot.settings.localization;
    let menus_w = strip_natural_width(
        theme.header_menu_bar_pad, theme.header_menu_bar_gap, theme.header_menu_bar_min_width,
        ApplicationMenu::ALL.iter().map(|m| menu_item_width(m.localized_label(loc).as_ref(), theme)),
    );
    let switcher = &snapshot.layout.workspace_switcher;
    let workspaces_w = if switcher.is_empty() {
        theme.header_workspaces_width
    } else {
        strip_natural_width(
            theme.header_menu_bar_pad, theme.spacing.sm, theme.header_workspaces_width,
            switcher.iter().map(|c| workspace_item_width(&c.name, theme)),
        )
    };
    let metrics: Vec<HeaderMetric> = projected.entries().map(|entry| {
        let width = match entry.item {
            HeaderItem::MenuLabels => menus_w,
            HeaderItem::Workspaces => workspaces_w,
            HeaderItem::DocumentTitle => (active_title.chars().count() as f32 * theme.header_title_char_width + theme.header_title_pad)
                .clamp(theme.header_title_min_width, theme.header_title_max_width),
            HeaderItem::Clock => theme.header_clock_width,
            HeaderItem::Battery => theme.header_battery_width,
            _ => size.tile(),
        };
        HeaderMetric { id: entry.id, width }
    }).collect();
    let right_inset = layout.titlebar_insets[1].max(window_control_metrics(size).right_inset(chrome));
    projected.resolve_documents(viewport_width, [layout.titlebar_insets[0], right_inset], &metrics, snapshot.customization.header_editing, snapshot.document.tabs.len().max(1))
}

#[allow(clippy::too_many_arguments)]
fn paint_header_glass(
    rect: Rect, radius: f32, tint: [f32; 4], border: [f32; 4], border_w: f32,
    surface_id: GlassSurfaceId, force_moving: bool, theme: &CapyTokens,
    glass: &GlassOwnership, effect: EffectId, out: &mut SubtreeBuilder,
) {
    let mode = if force_moving { GlassMode::MovingOwnsBlur } else { glass.mode_for(surface_id) };
    let bd = !force_moving && glass.include_in_embedded_backdrops(surface_id);
    out.push_glass_surface(rect, Radii::uniform(radius), ShapeKind::Squircle, tint, border, border_w, false, mode, bd, theme, TransformId::ROOT, effect);
}

fn paint_header_into(ctx: &CapyCtx<'_>, snapshot: &UiSnapshot, geometry: &HeaderGeometry, out: &mut SubtreeBuilder) -> Rect {
    let f = ctx.frame();
    let (viewport_width, chrome, window_control_states, zen_effect) = (f.viewport[0], f.chrome, f.window_control_states, f.zen_effect);
    let (theme, colors, glass) = (&f.tokens, &f.tokens.color, &ctx.state().glass);
    let layout = &snapshot.layout.workspace.layout;
    let projected = layout.header.projected_for(snapshot.settings.platform);
    let size = geometry.size;
    let zen_mode = snapshot.layout.workspace.zen_mode;
    let documents = snapshot.document.tabs.len().max(1);
    let pill_radius = size.tile() * 0.5;
    let mut union_bounds = Rect::ZERO;

    if !zen_mode {
        let strip = Rect::new(0.0, 0.0, viewport_width, size.height());
        if !strip.is_empty() { out.hits.push(strip, true, None, HitTarget::HeaderDragRegion); }
        for region in &geometry.native_drag_regions {
            let r = bounds_to_rect(*region);
            if !r.is_empty() { out.hits.push(r, true, None, HitTarget::HeaderDragRegion); }
        }
    }

    for (bar_idx, bar) in geometry.bars.iter().enumerate() {
        let rect = bounds_to_rect(bar.bounds);
        if rect.is_empty() { continue; }
        union_bounds = union_bounds.union(rect);
        out.content_damage_base.push(rect);
        paint_header_glass(rect, pill_radius, colors.surface_subtle.0, colors.border.0, theme.border.standard, GlassSurfaceId::HeaderBar(bar_idx as u32), zen_mode, theme, glass, zen_effect, out);
    }

    let active_title = active_document_title(snapshot);
    for placed in &geometry.items {
        let Ok(entry) = projected.entry(placed.id) else { continue };
        let rect = bounds_to_rect(placed.bounds);
        if rect.is_empty() { continue; }
        let is_capy = entry.item == HeaderItem::Capy;
        let effect = if is_capy { EffectId::ROOT } else { zen_effect };
        let in_bar = geometry.bars.iter().any(|b| b.items.contains(&entry.id));

        if is_capy {
            union_bounds = union_bounds.union(rect);
            out.content_damage_base.push(rect);
            paint_zen_button(rect, size, zen_mode, theme, glass, out);
            continue;
        }
        if !in_bar && !matches!(entry.item, HeaderItem::Space) {
            union_bounds = union_bounds.union(rect);
            out.content_damage_base.push(rect);
            let tint = match entry.item {
                HeaderItem::DocumentTitle => theme.capy_color.document_tab_glass.0,
                HeaderItem::Workspaces => theme.capy_color.switcher_glass.0,
                _ => colors.surface_subtle.0,
            };
            paint_header_glass(rect, pill_radius, tint, colors.border.0, theme.border.standard, GlassSurfaceId::HeaderBar(100 + entry.id), zen_mode, theme, glass, effect, out);
        }

        match entry.item {
            HeaderItem::DocumentTitle => {
                let tabs = &snapshot.document.tabs;
                emit_document_tab_bar(rect, active_title.as_str(), tabs.len(), theme, effect, !zen_mode, out, |idx| HitTarget::DrawingTab { id: tabs[idx].id.clone() });
            }
            HeaderItem::MenuLabels => {
                let compact = geometry.compact.contains(&entry.id) || rect.width < theme.header_compact_menu_threshold;
                let loc = &snapshot.settings.localization;
                let labels = ApplicationMenu::ALL.map(|m| m.localized_label(loc));
                let raw_widths = labels.each_ref().map(|l| menu_item_width(l.as_ref(), theme));
                emit_menu_bar(
                    rect, compact, size.icon() as f32, theme.header_menu_bar_pad, theme.header_menu_bar_gap,
                    &labels, &raw_widths, theme, effect, !zen_mode, out,
                    || HitTarget::HeaderMenuButton { menu: ApplicationMenu::Primary },
                    |idx| HitTarget::HeaderMenuButton { menu: ApplicationMenu::ALL[idx] },
                );
            }
            HeaderItem::Workspaces => {
                let switcher = &snapshot.layout.workspace_switcher;
                if switcher.is_empty() {
                    let ws_label = if layout.panel_group(layer_ui::Panel::Histogram).is_some() { "Photo" }
                        else if layout.panel_group(layer_ui::Panel::Navigator).is_some() { "Paint" }
                        else { "Sketch" };
                    emit_centered_text(rect, 12.0, ws_label, theme.typography.label.size, theme.typography.label.line_height, theme.typography.body.weight, colors.text, effect, out);
                } else {
                    let active_idx = snapshot.layout.workspace_id.as_deref()
                        .and_then(|id| switcher.iter().position(|c| c.id == id));
                    emit_pill_strip(
                        rect, theme.spacing.sm, theme.spacing.sm, switcher.len(), active_idx,
                        |idx| workspace_item_width(&switcher[idx].name, theme),
                        |idx| switcher[idx].name.as_str(),
                        theme, effect, !zen_mode, out,
                        |idx| HitTarget::WorkspaceSwitch { id: switcher[idx].id.clone() },
                    );
                }
            }
            HeaderItem::Clock => emit_centered_text(rect, theme.spacing.md, "12:00", theme.typography.body.size, theme.typography.label.line_height, theme.typography.body.weight, colors.secondary_text, effect, out),
            HeaderItem::Battery => emit_centered_text(rect, theme.spacing.sm, "100%", theme.typography.caption.size, theme.typography.label.line_height, theme.typography.body.weight, colors.secondary_text, effect, out),
            HeaderItem::Menu | HeaderItem::Settings | HeaderItem::Fullscreen | HeaderItem::Tool { .. } => {
                let icon_name = match entry.item {
                    HeaderItem::Menu => "menu",
                    HeaderItem::Settings => "settings",
                    HeaderItem::Fullscreen => "fullscreen-enter",
                    HeaderItem::Tool { control } => control.icon(),
                    _ => "menu",
                };
                emit_centered_icon(rect, icon_name, size.icon() as f32, theme.spacing.lg, theme.icon.chevron, colors.text, effect, out);
            }
            HeaderItem::Space | HeaderItem::Capy => {}
        }

        if !zen_mode
            && !matches!(entry.item, HeaderItem::Space | HeaderItem::MenuLabels | HeaderItem::DocumentTitle)
            && !(entry.item == HeaderItem::Workspaces && !snapshot.layout.workspace_switcher.is_empty())
            && entry.item.title_bar_role(documents) != TitleBarRole::TitleBar
        {
            let target = if matches!(entry.item, HeaderItem::Menu) {
                HitTarget::HeaderMenuButton { menu: ApplicationMenu::Primary }
            } else {
                HitTarget::HeaderItem { id: entry.id, item: entry.item }
            };
            out.hits.push(rect, true, None, target);
        }
    }

    if geometry.capy_item.is_none() {
        let zen_rect = bounds_to_rect(geometry.zen_button);
        if !zen_rect.is_empty() {
            union_bounds = union_bounds.union(zen_rect);
            out.content_damage_base.push(zen_rect);
            paint_zen_button(zen_rect, size, zen_mode, theme, glass, out);
        }
    }

    let wc_colors = WindowControlColors { fill: colors.surface_subtle.0, border: colors.border.0, icon: colors.text.0 };
    let wc_bounds = WindowControls::emit_into(
        window_control_metrics(size), viewport_width, chrome, window_control_states,
        wc_colors, theme.icons, zen_effect, !zen_mode, out, |button| HitTarget::WindowControl { button },
    );
    union_non_empty(union_bounds, wc_bounds)
}

fn paint_zen_button(rect: Rect, size: HeaderSize, zen_mode: bool, theme: &CapyTokens, glass: &GlassOwnership, out: &mut SubtreeBuilder) {
    let outline = *SurfaceVariant::ZenButton.resolve(theme).resolve(selected_if(zen_mode));
    paint_header_glass(rect, rect.width.min(rect.height) * 0.5, outline.fill.0, outline.border.0, outline.width, GlassSurfaceId::HeaderBar(u32::MAX), false, theme, glass, EffectId::ROOT, out);
    emit_centered_icon(rect, ZenIcon::LookingUp.icon(), size.icon() as f32, theme.spacing.md, theme.icon.sm, InkVariant::ZenIcon.resolve(theme).resolve(selected_if(zen_mode)).color, EffectId::ROOT, out);
    out.hits.push(rect, true, None, HitTarget::ZenButton);
}

pub(crate) fn emit_drawing_tabs(ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>) {
    let state = ctx.state();
    let Some(snap) = state.snapshot.as_deref() else { return };
    let mut tab_ids = Vec::new();
    let mut tabs_bounds = Rect::ZERO;
    for (idx, tab) in snap.document.tabs.iter().take(96).enumerate() {
        let Some(rect) = state.hits.find_rect(|t| matches!(t, HitTarget::DrawingTab { id } if *id == tab.id)) else { continue };
        let tid = NodeId(DRAWING_TAB_BASE + idx as u64);
        let name = if tab.active && snap.document.document_file.modified { format!("• {}", tab.title) } else { tab.title.clone() };
        if tree.push_node(tid, labeled_tab(format!("drawing-tab-{}", tab.id), name, ak_rect(rect))) {
            tab_ids.push(tid);
            tabs_bounds = union_non_empty(tabs_bounds, rect);
        }
    }
    if !tab_ids.is_empty() {
        let mut strip = Node::new(Role::TabList);
        strip.set_author_id("drawing-tabs");
        strip.set_label("Drawings");
        strip.set_bounds(ak_rect(tabs_bounds));
        strip.set_children(tab_ids);
        tree.push_node(DRAWING_TABS_NODE_ID, strip);
    }
}

fn declare_a11y(ctx: &CapyCtx<'_>, out: &mut SubtreeBuilder) {
    if !out.declares_a11y() { return; }
    let (f, state) = (ctx.frame(), ctx.state());
    let (snap, loc) = (f.snapshot, state.localizer());
    let hit_rect = |pred: &dyn Fn(&HitTarget) -> bool| out.hits.iter().find_map(|(r, t)| pred(t).then_some(*r));
    let mut nodes: Vec<(NodeId, Node)> = Vec::new();
    let mut header_children: Vec<NodeId> = Vec::new();
    let push = |nodes: &mut Vec<(NodeId, Node)>, children: &mut Vec<NodeId>, id: NodeId, node: Node| {
        if !nodes.iter().any(|(n, _)| *n == id) {
            nodes.push((id, node));
            children.push(id);
        }
    };

    if let Some(zen_rect) = hit_rect(&|t| matches!(t, HitTarget::ZenButton)) {
        let mut zen = labeled_button("zen-capy", "Zen Mode", zen_rect);
        zen.set_toggled(toggled(snap.is_some_and(|s| s.layout.workspace.zen_mode)));
        push(&mut nodes, &mut header_children, ZEN_NODE_ID, zen);
    }

    for (rect, target) in out.hits.iter() {
        if let HitTarget::HeaderMenuButton { menu } = target
            && let Some((idx, (_, author_id))) = MENU_INFO.iter().enumerate().find(|(_, (m, _))| *m == *menu)
        {
            let mut btn = labeled_button(*author_id, menu.localized_label(&loc).as_ref(), *rect);
            btn.set_has_popup(HasPopup::Menu);
            push(&mut nodes, &mut header_children, NodeId(HEADER_MENU_BASE + idx as u64), btn);
        }
    }

    if let Some(snap) = snap {
        let has_tab = |t: &HitTarget| matches!(t, HitTarget::DrawingTab { id } if snap.document.tabs.iter().take(96).any(|tab| tab.id == *id));
        if out.hits.iter().any(|(_, t)| has_tab(t)) { header_children.push(DRAWING_TABS_NODE_ID); }
        let active_ws = snap.layout.workspace_id.as_deref();
        for (idx, choice) in snap.layout.workspace_switcher.iter().take(100).enumerate() {
            let Some(rect) = hit_rect(&|t| matches!(t, HitTarget::WorkspaceSwitch { id } if *id == choice.id)) else { continue };
            let mut btn = Node::new(Role::Button);
            btn.set_author_id(format!("workspace-switch-{}", choice.id));
            btn.set_label(choice.name.as_str());
            btn.set_bounds(ak_rect(rect));
            btn.set_toggled(toggled(active_ws == Some(choice.id.as_str())));
            set_click_enabled(&mut btn, snap.layout.workspace_ready);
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
    for (id, node) in nodes { out.push_a11y(None, id, || node); }
    let header_h = f.header_geometry.map_or(44.0, |g| g.size.height());
    let mut header = Node::new(Role::Toolbar);
    header.set_author_id("title-bar");
    header.set_label("Application header");
    header.set_bounds(AkRect::new(0.0, 0.0, f64::from(f.viewport[0]), f64::from(header_h)));
    header.set_children(header_children);
    out.push_a11y(Some(DRAWING_WORKSPACE_ROOT_NODE_ID), HEADER_NODE_ID, || header);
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

pub(crate) fn accessibility_action(ctx: &mut CapyEventCtx<'_>, req: &ActionRequest) -> Option<EventResponse<AppMsg>> {
    if req.action != Action::Click { return None; }
    let state = ctx.state();
    let raw = req.target_node.0;

    if req.target_node == ZEN_NODE_ID {
        return Some(action_response(UiAction::Invoke { command: CommandId::ZenMode }));
    }
    if let Some(resp) = WINDOW_CONTROL_A11Y.accessibility_action(
        req,
        |button| state.hits.find_rect(|t| matches!(t, HitTarget::WindowControl { button: b } if *b == button)).is_some(),
        AppMsg::Window,
    ) {
        return Some(resp);
    }
    if (HEADER_MENU_BASE..HEADER_MENU_BASE + 16).contains(&raw) {
        let mut r = EventResponse::default();
        if let Some(&(menu, _)) = MENU_INFO.get((raw - HEADER_MENU_BASE) as usize)
            && let Some(anchor) = state.hits.find_rect(|t| matches!(t, HitTarget::HeaderMenuButton { menu: m } if *m == menu))
        {
            r.messages.push(AppMsg::OpenMenu(menu, anchor));
            r.consumed = true;
            r.needs_rebuild = true;
            r.popup_changed = true;
            r.a11y_changed = true;
        }
        return Some(r);
    }
    if (DRAWING_TAB_BASE..DRAWING_TAB_BASE + 100).contains(&raw) {
        let idx = (raw - DRAWING_TAB_BASE) as usize;
        let mut r = EventResponse::consumed();
        if let Some(id) = state.snapshot.as_deref().and_then(|s| s.document.tabs.get(idx)).map(|tab| tab.id.clone()) {
            r.messages.push(AppMsg::SelectDrawingTab(id));
        }
        return Some(r);
    }
    if (WORKSPACE_SWITCH_BASE..WORKSPACE_SWITCH_BASE + 100).contains(&raw) {
        let idx = (raw - WORKSPACE_SWITCH_BASE) as usize;
        let action = state.snapshot.as_deref()
            .and_then(|s| s.layout.workspace_switcher.get(idx))
            .map(|choice| UiAction::WorkspaceManager { command: WorkspaceCommand::Switch { id: choice.id.clone() } });
        return Some(maybe_action_response(action));
    }
    None
}
