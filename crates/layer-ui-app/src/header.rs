use std::hash::{Hash, Hasher};
use std::sync::Arc;

use accesskit::{Action, ActionRequest, HasPopup, Node, NodeId, Rect as AkRect, Role};
use ctk::a11y::{TreeBuilder, action_button, ak_rect, labeled_button, set_click_enabled, toggled};
use layer_ui::{
    ApplicationMenu, CommandId, HeaderGeometry, HeaderItem, HeaderMetric, HeaderSize, Localizer,
    MessageId, TitleBarRole, UiAction, UiSnapshot, WorkspaceCommand, ZenIcon,
};
use ctk_scene::{DrawCmd, EffectId, GlassMode, Radii, Rect, ShapeKind, TextAlign, TransformId};
use ctk::{EventResponse, Interaction, PointerEvent, PointerPhase, StillBackdropRect, Variant};
pub use ctk::{
    FLOATING_WINDOW_CORNER_RADIUS, TiledEdges, WINDOW_CONTROL_SPACING, WindowCapabilities,
    WindowChromeState, WindowControlColors, WindowControlLabels, WindowControlMetrics,
};

use crate::a11y::{
    DRAWING_TAB_BASE, DRAWING_TABS_NODE_ID, DRAWING_WORKSPACE_ROOT_NODE_ID, HEADER_MENU_BASE,
    HEADER_NODE_ID, WINDOW_CLOSE_NODE_ID, WINDOW_MAXIMIZE_NODE_ID, WINDOW_MINIMIZE_NODE_ID,
    WORKSPACE_SWITCH_BASE, ZEN_NODE_ID, action_response, labeled_tab, maybe_action_response,
    union_non_empty,
};
use crate::hit::{ComponentKey, HitTarget, WindowCommand, WindowControlButton};
use crate::host::CapyCtx;
use crate::panels::AppMsg;
use crate::glass::{GlassOwnership, GlassSurfaceId};
use crate::retained::{SubtreeBuilder, hash_chrome};
use crate::theme::{CAPY_TOKENS, CapyTokens, InkVariant, SurfaceVariant, bounds_to_rect, selected_if};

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
        icon_size: match size {
            HeaderSize::Small => 16.0,
            HeaderSize::Medium => 20.0,
            HeaderSize::Large => 24.0,
        },
        spacing: WINDOW_CONTROL_SPACING,
    }
}

pub fn window_control_buttons(
    size: HeaderSize,
    viewport_width: f32,
    chrome: WindowChromeState,
) -> Vec<(WindowControlButton, Rect)> {
    window_control_metrics(size).buttons(viewport_width, chrome)
}

fn window_control_inset(size: HeaderSize, chrome: WindowChromeState) -> f32 {
    window_control_metrics(size).right_inset(chrome)
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct HeaderComponent;

impl HeaderComponent {
    pub(crate) fn fingerprint(&self, ctx: &CapyCtx<'_>) -> u64 {
        let f = ctx.frame();
        let s = ctx.state();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        f.snapshot.is_some().hash(&mut h);
        s.generations.header_gen.hash(&mut h);
        s.generations.theme_gen.hash(&mut h);
        s.generations.glass_gen.hash(&mut h);
        f.viewport[0].to_bits().hash(&mut h);
        f.scale.to_bits().hash(&mut h);
        f.dark.hash(&mut h);
        f.snapshot.is_some_and(|snap| snap.layout.workspace.zen_mode).hash(&mut h);
        f.zen_effect.hash(&mut h);
        hash_chrome(f.chrome, &mut h);
        f.window_control_states.hash(&mut h);
        f.colors_fp.hash(&mut h);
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
        if !header_strip.is_empty() {
            out.hits.push(header_strip, true, None, HitTarget::HeaderDragRegion);
        }
        let inset = theme.header_fallback_inset;
        let fallback_rect = Rect::new(
            inset,
            inset,
            (f.viewport[0] - inset * 2.0).max(64.0),
            theme.header_fallback_height,
        );
        let radii = Radii::uniform(theme.radius.surface);
        out.list.push(DrawCmd::GlassPanel {
            rect: fallback_rect,
            radii,
            tint: colors.surface_subtle.0,
            border_color: colors.border.0,
            border_width: theme.border.standard,
            mode: GlassMode::StillContentBlur,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        out.still_backdrops.push(StillBackdropRect { rect: fallback_rect, radii });
        let mut union_bounds = fallback_rect;
        out.content_damage_base.push(fallback_rect);
        let metrics = window_control_metrics(header_size);
        let buttons = metrics.buttons(f.viewport[0], f.chrome);
        let mut controls = ctk::WindowControls {
            buttons: &buttons,
            metrics,
            maximized: f.chrome.maximized,
            states: f.window_control_states,
            colors: WindowControlColors {
                fill: colors.surface_subtle.0,
                border: colors.border.0,
                icon: colors.text.0,
            },
        };
        ctk::paint_widget(&mut controls, &mut out.list, &mut out.clips, TransformId::ROOT, None, EffectId::ROOT);
        for (button, rect) in buttons {
            union_bounds = union_bounds.union(rect);
            out.content_damage_base.push(rect);
            out.hits.push(rect, true, None, HitTarget::WindowControl { button });
        }
        out.base_rect = union_bounds;
        declare_a11y(ctx, out);
    }

    pub(crate) fn handle_pointer(
        &mut self,
        ctx: &mut CapyCtx<'_>,
        hit: Option<&HitTarget>,
        hit_rect: Rect,
        event: &PointerEvent,
        interaction: Interaction,
    ) -> EventResponse<AppMsg> {
        match event.phase {
            PointerPhase::Down => match hit {
                Some(HitTarget::DrawingTab { .. } | HitTarget::WorkspaceSwitch { .. }) => {
                    EventResponse::consumed().with_capture()
                }
                Some(HitTarget::HeaderDragRegion) => {
                    let cmd = ctx.state_mut().window_chrome.drag_region_down(event.pos, event.now_ns);
                    if let Some(cmd) = cmd {
                        let mut r = EventResponse::consumed();
                        r.messages.push(AppMsg::Window(cmd));
                        r
                    } else {
                        EventResponse::consumed().with_capture()
                    }
                }
                Some(HitTarget::WindowControl { .. }) => {
                    ctx.state_mut().window_chrome.clear_pending_move();
                    EventResponse::consumed().with_capture().with_rebuild()
                }
                Some(HitTarget::ZenButton) => {
                    EventResponse::action(AppMsg::Ui(UiAction::Invoke { command: CommandId::ZenMode }))
                }
                Some(HitTarget::HeaderMenuButton { menu }) => {
                    let mut r = EventResponse::consumed();
                    r.messages.push(AppMsg::OpenMenu(*menu, hit_rect));
                    r
                }
                Some(HitTarget::HeaderItem { id, item }) => {
                    let action = match item {
                        HeaderItem::Capy => UiAction::Invoke { command: CommandId::ZenMode },
                        HeaderItem::Settings => UiAction::Invoke { command: CommandId::Settings },
                        _ => UiAction::ActivateHeaderItem { id: *id },
                    };
                    EventResponse::action(AppMsg::Ui(action))
                }
                _ => EventResponse::ignored(),
            },
            PointerPhase::Move => match hit {
                Some(
                    HitTarget::DrawingTab { .. }
                    | HitTarget::WorkspaceSwitch { .. }
                    | HitTarget::WindowControl { .. },
                ) => EventResponse::consumed(),
                _ => match ctx.state_mut().window_chrome.drag_region_move(event.pos) {
                    Some(Some(cmd)) => {
                        let mut r = EventResponse::consumed().with_release();
                        r.messages.push(AppMsg::Window(cmd));
                        r
                    }
                    Some(None) => EventResponse::consumed(),
                    None => EventResponse::ignored().with_release(),
                },
            },
            PointerPhase::Up => {
                let over = interaction.contains(Interaction::HOVER);
                match hit {
                    Some(HitTarget::DrawingTab { id }) => {
                        let mut r = EventResponse::consumed().with_release();
                        if over {
                            r.messages.push(AppMsg::SelectDrawingTab(id.clone()));
                        }
                        r
                    }
                    Some(HitTarget::WorkspaceSwitch { id }) => {
                        let mut r = EventResponse::consumed().with_release();
                        if over {
                            r.messages.push(AppMsg::Ui(UiAction::WorkspaceManager {
                                command: WorkspaceCommand::Switch { id: id.clone() },
                            }));
                        }
                        r
                    }
                    Some(HitTarget::WindowControl { button }) => {
                        let mut r = EventResponse::consumed().with_release().with_rebuild();
                        if over {
                            r.messages.push(AppMsg::Window(button.command()));
                        }
                        r
                    }
                    _ if ctx.state_mut().window_chrome.drag_region_up() => {
                        EventResponse::consumed().with_release()
                    }
                    _ => EventResponse::ignored().with_release(),
                }
            }
            PointerPhase::Cancel | PointerPhase::Leave => match hit {
                Some(HitTarget::DrawingTab { .. } | HitTarget::WorkspaceSwitch { .. }) => {
                    EventResponse::consumed().with_release()
                }
                Some(HitTarget::WindowControl { .. }) => {
                    EventResponse::consumed().with_release().with_rebuild()
                }
                _ if ctx.state_mut().window_chrome.cancel() => {
                    EventResponse::consumed().with_release()
                }
                _ => EventResponse::ignored().with_release(),
            },
        }
    }
}

fn active_document_title(snapshot: &UiSnapshot) -> String {
    let Some(tab) = snapshot.document.tabs.iter().find(|t| t.active) else {
        return "Untitled".to_owned();
    };
    if tab.width > 0 && tab.height > 0 {
        format!("{} · {} × {}", tab.title, tab.width, tab.height)
    } else {
        tab.title.clone()
    }
}

fn workspaces_switcher_width(snapshot: &UiSnapshot, theme: &CapyTokens) -> f32 {
    let switcher = &snapshot.layout.workspace_switcher;
    if switcher.is_empty() {
        return theme.header_workspaces_width;
    }
    let mut width = theme.header_menu_bar_pad * 2.0;
    for (idx, choice) in switcher.iter().enumerate() {
        if idx > 0 {
            width += theme.spacing.sm;
        }
        width += (choice.name.chars().count() as f32 * theme.header_menu_char_width + 18.0)
            .clamp(48.0, 130.0);
    }
    width.max(theme.header_workspaces_width)
}

fn menu_labels_width(snapshot: &UiSnapshot, theme: &CapyTokens) -> f32 {
    let loc = &snapshot.settings.localization;
    let mut width = theme.header_menu_bar_pad * 2.0;
    for (idx, menu) in ApplicationMenu::ALL.iter().enumerate() {
        if idx > 0 {
            width += theme.header_menu_bar_gap;
        }
        let label = menu.localized_label(loc);
        width += (label.chars().count() as f32 * theme.header_menu_char_width + theme.header_menu_item_pad)
            .max(theme.header_menu_item_min_width);
    }
    width.max(theme.header_menu_bar_min_width)
}

pub fn resolve_header_geometry(snapshot: &UiSnapshot, viewport_width: f32) -> HeaderGeometry {
    resolve_header_geometry_with_theme(snapshot, viewport_width, &CAPY_TOKENS)
}

pub fn resolve_header_geometry_with_theme(
    snapshot: &UiSnapshot,
    viewport_width: f32,
    theme: &CapyTokens,
) -> HeaderGeometry {
    let chrome = WindowChromeState::from_flags(
        false,
        snapshot.layout.fullscreen,
        TiledEdges::default(),
        WindowCapabilities::default(),
    );
    resolve_header_geometry_with_chrome(snapshot, viewport_width, chrome, theme)
}

pub fn resolve_header_geometry_with_chrome(
    snapshot: &UiSnapshot,
    viewport_width: f32,
    chrome: WindowChromeState,
    theme: &CapyTokens,
) -> HeaderGeometry {
    let layout = &snapshot.layout.workspace.layout;
    let projected = layout.header.projected_for(snapshot.settings.platform);
    let size = projected.size;
    let active_title = active_document_title(snapshot);
    let menus_w = menu_labels_width(snapshot, theme);
    let workspaces_w = workspaces_switcher_width(snapshot, theme);

    let metrics: Vec<HeaderMetric> = projected
        .entries()
        .map(|entry| {
            let width = match entry.item {
                HeaderItem::MenuLabels => menus_w,
                HeaderItem::Workspaces => workspaces_w,
                HeaderItem::DocumentTitle => (active_title.chars().count() as f32 * theme.header_title_char_width
                    + theme.header_title_pad)
                    .clamp(theme.header_title_min_width, theme.header_title_max_width),
                HeaderItem::Clock => theme.header_clock_width,
                HeaderItem::Battery => theme.header_battery_width,
                _ => size.tile(),
            };
            HeaderMetric { id: entry.id, width }
        })
        .collect();

    let right_inset = layout.titlebar_insets[1].max(window_control_inset(size, chrome));
    projected.resolve_documents(
        viewport_width,
        [layout.titlebar_insets[0], right_inset],
        &metrics,
        snapshot.customization.header_editing,
        snapshot.document.tabs.len().max(1),
    )
}

fn paint_header_into(
    ctx: &CapyCtx<'_>,
    snapshot: &UiSnapshot,
    geometry: &HeaderGeometry,
    builder: &mut SubtreeBuilder,
) -> Rect {
    let f = ctx.frame();
    let viewport_width = f.viewport[0];
    let chrome = f.chrome;
    let window_control_states = f.window_control_states;
    let colors = &f.tokens.color;
    let theme = &f.tokens;
    let glass = &ctx.state().glass;
    let zen_effect = f.zen_effect;
    let layout = &snapshot.layout.workspace.layout;
    let projected = layout.header.projected_for(snapshot.settings.platform);
    let size = geometry.size;
    let zen_mode = snapshot.layout.workspace.zen_mode;
    let documents = snapshot.document.tabs.len().max(1);
    let pill_radius = size.tile() * 0.5;
    let mut union_bounds = Rect::ZERO;

    if !zen_mode {
        let header_strip = Rect::new(0.0, 0.0, viewport_width, size.height());
        if !header_strip.is_empty() {
            builder.hits.push(header_strip, true, None, HitTarget::HeaderDragRegion);
        }
        for region in &geometry.native_drag_regions {
            let r = bounds_to_rect(*region);
            if !r.is_empty() {
                builder.hits.push(r, true, None, HitTarget::HeaderDragRegion);
            }
        }
    }

    for (bar_idx, bar) in geometry.bars.iter().enumerate() {
        let rect = bounds_to_rect(bar.bounds);
        if rect.is_empty() {
            continue;
        }
        union_bounds = union_bounds.union(rect);
        builder.content_damage_base.push(rect);
        let surface_id = GlassSurfaceId::HeaderBar(bar_idx as u32);
        let mode = if zen_mode { GlassMode::MovingOwnsBlur } else { glass.mode_for(surface_id) };
        let bd = !zen_mode && glass.include_in_canvas_backdrops(surface_id);
        builder.push_glass_surface(
            rect,
            Radii::uniform(pill_radius),
            ShapeKind::Squircle,
            colors.surface_subtle.0,
            colors.border.0,
            theme.border.standard,
            false,
            mode,
            bd,
            theme,
            TransformId::ROOT,
            zen_effect,
        );
    }

    let active_title = active_document_title(snapshot);
    for placed in &geometry.items {
        let Ok(entry) = projected.entry(placed.id) else { continue };
        let rect = bounds_to_rect(placed.bounds);
        if rect.is_empty() {
            continue;
        }
        let is_capy = entry.item == HeaderItem::Capy;
        let effect = if is_capy { EffectId::ROOT } else { zen_effect };
        let in_bar = geometry.bars.iter().any(|b| b.items.contains(&entry.id));

        if is_capy {
            union_bounds = union_bounds.union(rect);
            builder.content_damage_base.push(rect);
            paint_zen_button(rect, size, zen_mode, theme, glass, builder);
            continue;
        }

        if !in_bar && !matches!(entry.item, HeaderItem::Space) {
            union_bounds = union_bounds.union(rect);
            builder.content_damage_base.push(rect);
            let surface_id = GlassSurfaceId::HeaderBar(100 + entry.id);
            let mode = if zen_mode { GlassMode::MovingOwnsBlur } else { glass.mode_for(surface_id) };
            let bd = !zen_mode && glass.include_in_canvas_backdrops(surface_id);
            let tint = match entry.item {
                HeaderItem::DocumentTitle => theme.capy_color.document_tab_glass.0,
                HeaderItem::Workspaces => theme.capy_color.switcher_glass.0,
                _ => colors.surface_subtle.0,
            };
            builder.push_glass_surface(
                rect,
                Radii::uniform(pill_radius),
                ShapeKind::Squircle,
                tint,
                colors.border.0,
                theme.border.standard,
                false,
                mode,
                bd,
                theme,
                TransformId::ROOT,
                effect,
            );
        }

        let center_text_rect = |pad_x: f32| {
            Rect::new(
                rect.x + pad_x,
                rect.y + (rect.height - theme.typography.label.line_height) * 0.5,
                (rect.width - pad_x * 2.0).max(8.0),
                theme.typography.label.line_height,
            )
        };
        match entry.item {
            HeaderItem::DocumentTitle => {
                builder.push_text(
                    active_title.as_str(),
                    center_text_rect(12.0),
                    theme.typography.header.size,
                    colors.text.0,
                    theme.typography.label.weight,
                    TextAlign::Center,
                    TransformId::ROOT,
                    None,
                    effect,
                );
                if !zen_mode && !snapshot.document.tabs.is_empty() {
                    let count = snapshot.document.tabs.len() as f32;
                    let tab_w = (rect.width / count).max(1.0);
                    for (idx, tab) in snapshot.document.tabs.iter().enumerate() {
                        let tx = rect.x + idx as f32 * tab_w;
                        let w = if idx + 1 == snapshot.document.tabs.len() {
                            (rect.max_x() - tx).max(1.0)
                        } else {
                            tab_w
                        };
                        builder.hits.push(
                            Rect::new(tx, rect.y, w, rect.height),
                            true,
                            None,
                            HitTarget::DrawingTab { id: tab.id.clone() },
                        );
                    }
                }
            }
            HeaderItem::MenuLabels => {
                if geometry.compact.contains(&entry.id) || rect.width < theme.header_compact_menu_threshold {
                    let icon_sz = (size.icon() as f32).min(rect.width - theme.spacing.lg).max(theme.icon.chevron);
                    builder.push_icon(
                        Rect::new(rect.x + (rect.width - icon_sz) * 0.5, rect.y + (rect.height - icon_sz) * 0.5, icon_sz, icon_sz),
                        "menu",
                        colors.text.0,
                        TransformId::ROOT,
                        None,
                        effect,
                    );
                    if !zen_mode {
                        builder.hits.push(rect, true, None, HitTarget::HeaderMenuButton { menu: ApplicationMenu::Primary });
                    }
                } else {
                    let loc = &snapshot.settings.localization;
                    let labels: Vec<std::sync::Arc<str>> = ApplicationMenu::ALL.iter().map(|m| m.localized_label(loc)).collect();
                    let raw_widths: Vec<f32> = labels
                        .iter()
                        .map(|l| (l.chars().count() as f32 * theme.header_menu_char_width + theme.header_menu_item_pad).max(theme.header_menu_item_min_width))
                        .collect();
                    let (pad, gap) = (theme.header_menu_bar_pad, theme.header_menu_bar_gap);
                    let avail = (rect.width - pad * 2.0 - gap * labels.len().saturating_sub(1) as f32).max(24.0);
                    let scale = (avail / raw_widths.iter().sum::<f32>().max(1.0)).min(1.0);
                    let mut mx = rect.x + pad;
                    for ((menu, label), raw_w) in ApplicationMenu::ALL.iter().zip(labels.iter()).zip(raw_widths.iter()) {
                        let w = (raw_w * scale).max(16.0);
                        builder.push_text(
                            label.as_ref(),
                            Rect::new(mx, rect.y + (rect.height - theme.typography.label.line_height) * 0.5, w, theme.typography.label.line_height),
                            theme.typography.label.size,
                            colors.text.0,
                            theme.typography.label.weight,
                            TextAlign::Center,
                            TransformId::ROOT,
                            None,
                            effect,
                        );
                        if !zen_mode {
                            builder.hits.push(Rect::new(mx, rect.y, w, rect.height), true, None, HitTarget::HeaderMenuButton { menu: *menu });
                        }
                        mx += w + gap;
                    }
                }
            }
            HeaderItem::Workspaces => {
                let switcher = &snapshot.layout.workspace_switcher;
                if switcher.is_empty() {
                    let ws_label = if layout.panel_group(layer_ui::Panel::Histogram).is_some() {
                        "Photo"
                    } else if layout.panel_group(layer_ui::Panel::Navigator).is_some() {
                        "Paint"
                    } else {
                        "Sketch"
                    };
                    builder.push_text(ws_label, center_text_rect(12.0), theme.typography.label.size, colors.text.0, theme.typography.body.weight, TextAlign::Center, TransformId::ROOT, None, effect);
                } else {
                    let active_id = snapshot.layout.workspace_id.as_deref();
                    let pad = theme.spacing.sm;
                    let gap = theme.spacing.sm;
                    let raw_widths: Vec<f32> = switcher
                        .iter()
                        .map(|c| (c.name.chars().count() as f32 * theme.header_menu_char_width + 18.0).clamp(48.0, 130.0))
                        .collect();
                    let avail = (rect.width - pad * 2.0 - gap * switcher.len().saturating_sub(1) as f32).max(24.0);
                    let scale = (avail / raw_widths.iter().sum::<f32>().max(1.0)).min(1.0);
                    let pill_h = (rect.height - 6.0).max(16.0);
                    let pill_y = rect.y + (rect.height - pill_h) * 0.5;
                    let mut sx = rect.x + pad;
                    for (choice, raw_w) in switcher.iter().zip(raw_widths.iter()) {
                        let w = (raw_w * scale).max(16.0);
                        let item_rect = Rect::new(sx, pill_y, w, pill_h);
                        let active = active_id == Some(choice.id.as_str());
                        if active {
                            builder.push_quad(
                                item_rect,
                                Radii::uniform(pill_h * 0.5),
                                ShapeKind::Squircle,
                                colors.accent.with_alpha(0.22).to_array(),
                                colors.border.0,
                                0.0,
                                TransformId::ROOT,
                                None,
                                effect,
                            );
                        }
                        builder.push_text(
                            choice.name.as_str(),
                            Rect::new(sx + 4.0, rect.y + (rect.height - theme.typography.label.line_height) * 0.5, (w - 8.0).max(8.0), theme.typography.label.line_height),
                            theme.typography.label.size,
                            colors.text.0,
                            theme.typography.label.weight,
                            TextAlign::Center,
                            TransformId::ROOT,
                            None,
                            effect,
                        );
                        if !zen_mode {
                            builder.hits.push(
                                item_rect,
                                true,
                                None,
                                HitTarget::WorkspaceSwitch { id: choice.id.clone() },
                            );
                        }
                        sx += w + gap;
                    }
                }
            }
            HeaderItem::Clock => builder.push_text("12:00", center_text_rect(theme.spacing.md), theme.typography.body.size, colors.secondary_text.0, theme.typography.body.weight, TextAlign::Center, TransformId::ROOT, None, effect),
            HeaderItem::Battery => builder.push_text("100%", center_text_rect(theme.spacing.sm), theme.typography.caption.size, colors.secondary_text.0, theme.typography.body.weight, TextAlign::Center, TransformId::ROOT, None, effect),
            HeaderItem::Menu | HeaderItem::Settings | HeaderItem::Fullscreen | HeaderItem::Tool { .. } => {
                let icon_name = match entry.item {
                    HeaderItem::Menu => "menu",
                    HeaderItem::Settings => "settings",
                    HeaderItem::Fullscreen => "fullscreen-enter",
                    HeaderItem::Tool { control } => control.icon(),
                    _ => "menu",
                };
                let icon_sz = (size.icon() as f32).min(rect.width - theme.spacing.lg).max(theme.icon.chevron);
                builder.push_icon(
                    Rect::new(rect.x + (rect.width - icon_sz) * 0.5, rect.y + (rect.height - icon_sz) * 0.5, icon_sz, icon_sz),
                    icon_name,
                    colors.text.0,
                    TransformId::ROOT,
                    None,
                    effect,
                );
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
            builder.hits.push(rect, true, None, target);
        }
    }

    if geometry.capy_item.is_none() {
        let zen_rect = bounds_to_rect(geometry.zen_button);
        if !zen_rect.is_empty() {
            union_bounds = union_bounds.union(zen_rect);
            builder.content_damage_base.push(zen_rect);
            paint_zen_button(zen_rect, size, zen_mode, theme, glass, builder);
        }
    }

    let metrics = window_control_metrics(size);
    let buttons = metrics.buttons(viewport_width, chrome);
    let mut controls = ctk::WindowControls {
        buttons: &buttons,
        metrics,
        maximized: chrome.maximized,
        states: window_control_states,
        colors: WindowControlColors {
            fill: colors.surface_subtle.0,
            border: colors.border.0,
            icon: colors.text.0,
        },
    };
    ctk::paint_widget(&mut controls, &mut builder.list, &mut builder.clips, TransformId::ROOT, None, zen_effect);
    for (button, rect) in buttons {
        union_bounds = union_bounds.union(rect);
        builder.content_damage_base.push(rect);
        if !zen_mode {
            builder
                .hits
                .push(rect, true, None, HitTarget::WindowControl { button });
        }
    }

    union_bounds
}

fn paint_zen_button(
    rect: Rect,
    size: HeaderSize,
    zen_mode: bool,
    theme: &CapyTokens,
    glass: &GlassOwnership,
    builder: &mut SubtreeBuilder,
) {
    let surface_id = GlassSurfaceId::HeaderBar(u32::MAX);
    let outline = *SurfaceVariant::ZenButton.resolve(theme).resolve(selected_if(zen_mode));
    builder.push_glass_surface(
        rect,
        Radii::uniform(rect.width.min(rect.height) * 0.5),
        ShapeKind::Squircle,
        outline.fill.0,
        outline.border.0,
        outline.width,
        false,
        glass.mode_for(surface_id),
        glass.include_in_canvas_backdrops(surface_id),
        theme,
        TransformId::ROOT,
        EffectId::ROOT,
    );
    let icon_sz = (size.icon() as f32).min(rect.width - theme.spacing.md).max(theme.icon.sm);
    builder.push_icon(
        Rect::new(rect.x + (rect.width - icon_sz) * 0.5, rect.y + (rect.height - icon_sz) * 0.5, icon_sz, icon_sz),
        ZenIcon::LookingUp.icon(),
        InkVariant::ZenIcon.resolve(theme).resolve(selected_if(zen_mode)).color.0,
        TransformId::ROOT,
        None,
        EffectId::ROOT,
    );
    builder.hits.push(rect, true, None, HitTarget::ZenButton);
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
    if !out.declares_a11y() {
        return;
    }
    let (f, state) = (ctx.frame(), ctx.state());
    let snap = f.snapshot;
    let loc = state.localizer();
    let hit_rect = |pred: &dyn Fn(&HitTarget) -> bool| out.hits.iter().find_map(|(r, t)| pred(t).then_some(*r));
    let mut nodes: Vec<(NodeId, Node)> = Vec::new();
    let mut header_children: Vec<NodeId> = Vec::new();
    let push = |nodes: &mut Vec<(NodeId, Node)>, id: NodeId, node: Node| {
        let fresh = !nodes.iter().any(|(n, _)| *n == id);
        if fresh { nodes.push((id, node)); }
        fresh
    };

    if let Some(zen_rect) = hit_rect(&|t| matches!(t, HitTarget::ZenButton)) {
        let mut zen = labeled_button("zen-capy", "Zen Mode", zen_rect);
        zen.set_toggled(toggled(snap.is_some_and(|s| s.layout.workspace.zen_mode)));
        if push(&mut nodes, ZEN_NODE_ID, zen) { header_children.push(ZEN_NODE_ID); }
    }

    for (rect, target) in out.hits.iter() {
        if let HitTarget::HeaderMenuButton { menu } = target {
            let (idx, author_id) = menu_info(*menu);
            let id = NodeId(HEADER_MENU_BASE + idx);
            let mut btn = labeled_button(author_id, menu.localized_label(&loc).as_ref(), *rect);
            btn.set_has_popup(HasPopup::Menu);
            if push(&mut nodes, id, btn) { header_children.push(id); }
        }
    }

    if let Some(snap) = snap {
        let has_tab = |t: &HitTarget| matches!(t, HitTarget::DrawingTab { id } if snap.document.tabs.iter().take(96).any(|tab| tab.id == *id));
        if out.hits.iter().any(|(_, t)| has_tab(t)) {
            header_children.push(DRAWING_TABS_NODE_ID);
        }
        let active_ws = snap.layout.workspace_id.as_deref();
        for (idx, choice) in snap.layout.workspace_switcher.iter().take(100).enumerate() {
            let Some(rect) = hit_rect(&|t| matches!(t, HitTarget::WorkspaceSwitch { id } if *id == choice.id)) else { continue };
            let wid = NodeId(WORKSPACE_SWITCH_BASE + idx as u64);
            let mut btn = Node::new(Role::Button);
            btn.set_author_id(format!("workspace-switch-{}", choice.id));
            btn.set_label(choice.name.as_str());
            btn.set_bounds(ak_rect(rect));
            btn.set_toggled(toggled(active_ws == Some(choice.id.as_str())));
            set_click_enabled(&mut btn, snap.layout.workspace_ready);
            if push(&mut nodes, wid, btn) { header_children.push(wid); }
        }
    }

    let labels = window_control_labels(&loc);
    for (id, button) in [
        (WINDOW_MINIMIZE_NODE_ID, WindowControlButton::Minimize),
        (WINDOW_MAXIMIZE_NODE_ID, WindowControlButton::Maximize),
        (WINDOW_CLOSE_NODE_ID, WindowControlButton::Close),
    ] {
        if let Some(rect) = hit_rect(&|t| matches!(t, HitTarget::WindowControl { button: b } if *b == button))
            && push(&mut nodes, id, action_button(labels.label_for(button, f.chrome.maximized), rect))
        {
            header_children.push(id);
        }
    }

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

fn menu_info(menu: ApplicationMenu) -> (u64, &'static str) {
    match menu {
        ApplicationMenu::File => (0, "application-menu-file"),
        ApplicationMenu::Edit => (1, "application-menu-edit"),
        ApplicationMenu::Image => (2, "application-menu-image"),
        ApplicationMenu::Layer => (3, "application-menu-layer"),
        ApplicationMenu::Select => (4, "application-menu-select"),
        ApplicationMenu::Filter => (5, "application-menu-filter"),
        ApplicationMenu::View => (6, "application-menu-view"),
        ApplicationMenu::Window => (7, "application-menu-window"),
        ApplicationMenu::Primary => (8, "application-primary-menu"),
    }
}

fn menu_from_index(idx: u64) -> Option<ApplicationMenu> {
    match idx {
        0 => Some(ApplicationMenu::File),
        1 => Some(ApplicationMenu::Edit),
        2 => Some(ApplicationMenu::Image),
        3 => Some(ApplicationMenu::Layer),
        4 => Some(ApplicationMenu::Select),
        5 => Some(ApplicationMenu::Filter),
        6 => Some(ApplicationMenu::View),
        7 => Some(ApplicationMenu::Window),
        8 => Some(ApplicationMenu::Primary),
        _ => None,
    }
}

pub(crate) fn window_title(snap: Option<&UiSnapshot>, loc: &Localizer) -> String {
    let app_name = layer_ui::bootstrap_view(loc).app_name;
    let Some(snap) = snap else {
        return app_name.to_string();
    };
    match snap
        .document
        .tabs
        .iter()
        .find(|t| t.active)
        .or_else(|| snap.document.tabs.first())
    {
        Some(tab) => {
            let mark = if snap.document.document_file.modified {
                "• "
            } else {
                ""
            };
            format!("{mark}{} · {app_name}", tab.title)
        }
        None => app_name.to_string(),
    }
}

pub(crate) fn accessibility_action(
    ctx: &mut CapyCtx<'_>,
    req: &ActionRequest,
) -> Option<EventResponse<AppMsg>> {
    if req.action != Action::Click {
        return None;
    }
    let state = ctx.state();
    let raw = req.target_node.0;

    if req.target_node == ZEN_NODE_ID {
        return Some(action_response(UiAction::Invoke {
            command: CommandId::ZenMode,
        }));
    }

    let window_control = match req.target_node {
        WINDOW_MINIMIZE_NODE_ID => Some((WindowCommand::Minimize, WindowControlButton::Minimize)),
        WINDOW_MAXIMIZE_NODE_ID => {
            Some((WindowCommand::ToggleMaximize, WindowControlButton::Maximize))
        }
        WINDOW_CLOSE_NODE_ID => Some((WindowCommand::Close, WindowControlButton::Close)),
        _ => None,
    };
    if let Some((window_cmd, button)) = window_control {
        if state
            .hits
            .find_rect(|t| matches!(t, HitTarget::WindowControl { button: b } if *b == button))
            .is_some()
        {
            let mut r = EventResponse::consumed();
            r.messages.push(AppMsg::Window(window_cmd));
            return Some(r);
        }
        return Some(EventResponse::default());
    }

    if (HEADER_MENU_BASE..HEADER_MENU_BASE + 16).contains(&raw) {
        let mut r = EventResponse::default();
        if let Some(menu) = menu_from_index(raw - HEADER_MENU_BASE)
            && let Some(anchor) = state
                .hits
                .find_rect(|t| matches!(t, HitTarget::HeaderMenuButton { menu: m } if *m == menu))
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
        if let Some(id) = state
            .snapshot
            .as_deref()
            .and_then(|s| s.document.tabs.get(idx))
            .map(|tab| tab.id.clone())
        {
            r.messages.push(AppMsg::SelectDrawingTab(id));
        }
        return Some(r);
    }

    if (WORKSPACE_SWITCH_BASE..WORKSPACE_SWITCH_BASE + 100).contains(&raw) {
        let idx = (raw - WORKSPACE_SWITCH_BASE) as usize;
        let action = state
            .snapshot
            .as_deref()
            .and_then(|s| s.layout.workspace_switcher.get(idx))
            .map(|choice| UiAction::WorkspaceManager {
                command: WorkspaceCommand::Switch {
                    id: choice.id.clone(),
                },
            });
        return Some(maybe_action_response(action));
    }

    None
}
