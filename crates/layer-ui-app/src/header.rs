use std::hash::{Hash, Hasher};
use std::sync::Arc;

use layer_ui::{
    ApplicationMenu, CommandId, HeaderGeometry, HeaderItem, HeaderMetric, HeaderSize, Localizer,
    MessageId, TitleBarRole, UiAction, UiSnapshot, WorkspaceCommand, ZenIcon,
};
use ctk_scene::{Color, DrawCmd, EffectId, GlassMode, Radii, Rect, ShapeKind, TextAlign, TransformId};
use ctk::{EventResponse, PointerEvent, PointerPhase, ResolvedColors, StillBackdropRect};
pub use ctk::{
    FLOATING_WINDOW_CORNER_RADIUS, TiledEdges, WINDOW_CONTROL_SPACING, WindowCapabilities,
    WindowChromeState, WindowControlColors, WindowControlLabels, WindowControlMetrics,
};

use crate::hit::{HitTarget, WindowControlButton};
use crate::host::CapyCtx;
use crate::panels::AppMsg;
use crate::retained::{GlassOwnership, GlassSurfaceId, SubtreeBuilder, hash_chrome};
use crate::theme::{UI_THEME, UiTheme, bounds_to_rect};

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

#[derive(Clone, Debug, PartialEq, Eq)]
enum PressedHeaderControl {
    DrawingTab(String),
    WorkspaceSwitch(String),
}

#[derive(Clone, Debug, Default)]
pub(crate) struct HeaderComponent {
    pressed: Option<PressedHeaderControl>,
}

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
        f.hovered_control.hash(&mut h);
        f.pressed_control.hash(&mut h);
        f.colors_fp.hash(&mut h);
        h.finish()
    }

    pub(crate) fn build(&mut self, ctx: &CapyCtx<'_>, out: &mut SubtreeBuilder) {
        let f = ctx.frame();
        if let (Some(snapshot), Some(geometry)) = (f.snapshot, f.header_geometry) {
            out.base_rect = paint_header_into(ctx, snapshot, geometry, out);
            return;
        }
        let theme = &ctx.state().theme;
        let colors = &f.colors;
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
        let radii = Radii::uniform(theme.surface_radius);
        out.list.push(DrawCmd::GlassPanel {
            rect: fallback_rect,
            radii,
            tint: colors.chip_glass,
            border_color: colors.border,
            border_width: theme.border_standard,
            mode: GlassMode::StillCanvasBlur,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        out.still_backdrops.push(StillBackdropRect { rect: fallback_rect, radii });
        let mut union_bounds = fallback_rect;
        out.content_damage_base.push(fallback_rect);
        let buttons = ctk::WindowControlsProps {
            metrics: window_control_metrics(header_size),
            viewport_width: f.viewport[0],
            chrome: f.chrome,
            hovered: f.hovered_control,
            pressed: f.pressed_control,
            colors: WindowControlColors {
                fill: colors.chip_glass,
                border: colors.border,
                icon: colors.text,
            },
            effect: EffectId::ROOT,
        }
        .paint(&mut out.list);
        for (button, rect) in buttons {
            union_bounds = union_bounds.union(rect);
            out.content_damage_base.push(rect);
            out.hits.push(rect, true, None, HitTarget::WindowControl { button });
        }
        out.base_rect = union_bounds;
    }

    pub(crate) fn handle_pointer(
        &mut self,
        ctx: &mut CapyCtx<'_>,
        hit: Option<&HitTarget>,
        hit_rect: Rect,
        event: &PointerEvent,
    ) -> EventResponse<AppMsg> {
        match event.phase {
            PointerPhase::Down => match hit {
                Some(HitTarget::DrawingTab { id }) => {
                    self.pressed = Some(PressedHeaderControl::DrawingTab(id.clone()));
                    EventResponse::consumed().with_capture()
                }
                Some(HitTarget::WorkspaceSwitch { id }) => {
                    self.pressed = Some(PressedHeaderControl::WorkspaceSwitch(id.clone()));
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
                Some(HitTarget::WindowControl { button }) => {
                    ctx.state_mut().window_chrome.button_down(*button);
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
            PointerPhase::Move => {
                if self.pressed.is_some() {
                    return EventResponse::consumed();
                }
                if let Some(cmd) = ctx.state_mut().window_chrome.drag_region_move(event.pos) {
                    return if let Some(cmd) = cmd {
                        let mut r = EventResponse::consumed().with_release();
                        r.messages.push(AppMsg::Window(cmd));
                        r
                    } else {
                        EventResponse::consumed()
                    };
                }
                let over = match ctx.state().hits.hit_test(event.pos) {
                    Some((_, HitTarget::WindowControl { button }, _)) => Some(*button),
                    _ => None,
                };
                if let Some(changed) = ctx.state_mut().window_chrome.button_move(over) {
                    let mut r = EventResponse::consumed();
                    r.needs_rebuild = changed;
                    r
                } else {
                    EventResponse::ignored().with_release()
                }
            }
            PointerPhase::Up => {
                if let Some(pressed) = self.pressed.take() {
                    let mut r = EventResponse::consumed().with_release();
                    match (pressed, ctx.state().hits.hit_test(event.pos).map(|(_, t, _)| t)) {
                        (
                            PressedHeaderControl::DrawingTab(id),
                            Some(HitTarget::DrawingTab { id: up_id }),
                        ) if *up_id == id => {
                            r.messages.push(AppMsg::SelectDrawingTab(id));
                        }
                        (
                            PressedHeaderControl::WorkspaceSwitch(id),
                            Some(HitTarget::WorkspaceSwitch { id: up_id }),
                        ) if *up_id == id => {
                            r.messages.push(AppMsg::Ui(UiAction::WorkspaceManager {
                                command: WorkspaceCommand::Switch { id },
                            }));
                        }
                        _ => {}
                    }
                    return r;
                }
                if ctx.state_mut().window_chrome.drag_region_up() {
                    return EventResponse::consumed().with_release();
                }
                let over = match ctx.state().hits.hit_test(event.pos) {
                    Some((_, HitTarget::WindowControl { button }, _)) => Some(*button),
                    _ => None,
                };
                if let Some(cmd) = ctx.state_mut().window_chrome.button_up(over) {
                    let mut r = EventResponse::consumed().with_release().with_rebuild();
                    if let Some(cmd) = cmd {
                        r.messages.push(AppMsg::Window(cmd));
                    }
                    r
                } else {
                    EventResponse::ignored().with_release()
                }
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                if self.pressed.take().is_some() {
                    return EventResponse::consumed().with_release();
                }
                let (consumed, needs_rebuild) = ctx.state_mut().window_chrome.cancel();
                if consumed {
                    let mut r = EventResponse::consumed().with_release();
                    r.needs_rebuild = needs_rebuild;
                    r
                } else {
                    EventResponse::ignored().with_release()
                }
            }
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

fn workspaces_switcher_width(snapshot: &UiSnapshot, theme: &UiTheme) -> f32 {
    let switcher = &snapshot.layout.workspace_switcher;
    if switcher.is_empty() {
        return theme.header_workspaces_width;
    }
    let mut width = theme.header_menu_bar_pad * 2.0;
    for (idx, choice) in switcher.iter().enumerate() {
        if idx > 0 {
            width += theme.gap_sm;
        }
        width += (choice.name.chars().count() as f32 * theme.header_menu_char_width + 18.0)
            .clamp(48.0, 130.0);
    }
    width.max(theme.header_workspaces_width)
}

fn menu_labels_width(snapshot: &UiSnapshot, theme: &UiTheme) -> f32 {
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
    resolve_header_geometry_with_theme(snapshot, viewport_width, &UI_THEME)
}

pub fn resolve_header_geometry_with_theme(
    snapshot: &UiSnapshot,
    viewport_width: f32,
    theme: &UiTheme,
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
    theme: &UiTheme,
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
    let hovered_control = f.hovered_control;
    let pressed_control = f.pressed_control;
    let colors = &f.colors;
    let theme = &ctx.state().theme;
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
            colors.chip_glass,
            colors.border,
            theme.border_standard,
            false,
            mode,
            bd,
            colors,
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
            paint_zen_button(rect, size, zen_mode, colors, theme, glass, builder);
            continue;
        }

        if !in_bar && !matches!(entry.item, HeaderItem::Space) {
            union_bounds = union_bounds.union(rect);
            builder.content_damage_base.push(rect);
            let surface_id = GlassSurfaceId::HeaderBar(100 + entry.id);
            let mode = if zen_mode { GlassMode::MovingOwnsBlur } else { glass.mode_for(surface_id) };
            let bd = !zen_mode && glass.include_in_canvas_backdrops(surface_id);
            let tint = match entry.item {
                HeaderItem::DocumentTitle => colors.document_tab_glass,
                HeaderItem::Workspaces => colors.switcher_glass,
                _ => colors.chip_glass,
            };
            builder.push_glass_surface(
                rect,
                Radii::uniform(pill_radius),
                ShapeKind::Squircle,
                tint,
                colors.border,
                theme.border_standard,
                false,
                mode,
                bd,
                colors,
                theme,
                TransformId::ROOT,
                effect,
            );
        }

        let center_text_rect = |pad_x: f32| {
            Rect::new(
                rect.x + pad_x,
                rect.y + (rect.height - theme.line_height_lg) * 0.5,
                (rect.width - pad_x * 2.0).max(8.0),
                theme.line_height_lg,
            )
        };
        match entry.item {
            HeaderItem::DocumentTitle => {
                builder.push_text(
                    active_title.as_str(),
                    center_text_rect(12.0),
                    theme.font_header,
                    colors.text,
                    theme.weight_medium,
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
                    let icon_sz = (size.icon() as f32).min(rect.width - theme.gap_lg).max(theme.icon_chevron);
                    builder.push_icon(
                        Rect::new(rect.x + (rect.width - icon_sz) * 0.5, rect.y + (rect.height - icon_sz) * 0.5, icon_sz, icon_sz),
                        "menu",
                        colors.text,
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
                            Rect::new(mx, rect.y + (rect.height - theme.line_height_lg) * 0.5, w, theme.line_height_lg),
                            theme.font_label,
                            colors.text,
                            theme.weight_medium,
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
                    builder.push_text(ws_label, center_text_rect(12.0), theme.font_label, colors.text, theme.weight_regular, TextAlign::Center, TransformId::ROOT, None, effect);
                } else {
                    let active_id = snapshot.layout.workspace_id.as_deref();
                    let pad = theme.gap_sm;
                    let gap = theme.gap_sm;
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
                                Color(colors.accent).with_alpha(0.22).to_array(),
                                colors.border,
                                0.0,
                                TransformId::ROOT,
                                None,
                                effect,
                            );
                        }
                        builder.push_text(
                            choice.name.as_str(),
                            Rect::new(sx + 4.0, rect.y + (rect.height - theme.line_height_lg) * 0.5, (w - 8.0).max(8.0), theme.line_height_lg),
                            theme.font_label,
                            colors.text,
                            theme.weight_medium,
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
            HeaderItem::Clock => builder.push_text("12:00", center_text_rect(theme.gap_md), theme.font_body, colors.secondary_text, theme.weight_regular, TextAlign::Center, TransformId::ROOT, None, effect),
            HeaderItem::Battery => builder.push_text("100%", center_text_rect(theme.gap_sm), theme.font_caption, colors.secondary_text, theme.weight_regular, TextAlign::Center, TransformId::ROOT, None, effect),
            HeaderItem::Menu | HeaderItem::Settings | HeaderItem::Fullscreen | HeaderItem::Tool { .. } => {
                let icon_name = match entry.item {
                    HeaderItem::Menu => "menu",
                    HeaderItem::Settings => "settings",
                    HeaderItem::Fullscreen => "fullscreen-enter",
                    HeaderItem::Tool { control } => control.icon(),
                    _ => "menu",
                };
                let icon_sz = (size.icon() as f32).min(rect.width - theme.gap_lg).max(theme.icon_chevron);
                builder.push_icon(
                    Rect::new(rect.x + (rect.width - icon_sz) * 0.5, rect.y + (rect.height - icon_sz) * 0.5, icon_sz, icon_sz),
                    icon_name,
                    colors.text,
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
            paint_zen_button(zen_rect, size, zen_mode, colors, theme, glass, builder);
        }
    }

    let buttons = ctk::WindowControlsProps {
        metrics: window_control_metrics(size),
        viewport_width,
        chrome,
        hovered: hovered_control,
        pressed: pressed_control,
        colors: WindowControlColors {
            fill: colors.chip_glass,
            border: colors.border,
            icon: colors.text,
        },
        effect: zen_effect,
    }
    .paint(&mut builder.list);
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
    colors: &ResolvedColors,
    theme: &UiTheme,
    glass: &GlassOwnership,
    builder: &mut SubtreeBuilder,
) {
    let surface_id = GlassSurfaceId::HeaderBar(u32::MAX);
    let tint = if zen_mode { Color(colors.accent).with_alpha(0.85).to_array() } else { colors.chip_glass };
    let border = if zen_mode { colors.accent } else { colors.border };
    builder.push_glass_surface(
        rect,
        Radii::uniform(rect.width.min(rect.height) * 0.5),
        ShapeKind::Squircle,
        tint,
        border,
        theme.border_standard,
        false,
        glass.mode_for(surface_id),
        glass.include_in_canvas_backdrops(surface_id),
        colors,
        theme,
        TransformId::ROOT,
        EffectId::ROOT,
    );
    let icon_sz = (size.icon() as f32).min(rect.width - theme.gap_md).max(theme.icon_sm);
    builder.push_icon(
        Rect::new(rect.x + (rect.width - icon_sz) * 0.5, rect.y + (rect.height - icon_sz) * 0.5, icon_sz, icon_sz),
        ZenIcon::LookingUp.icon(),
        if zen_mode { colors.accent_fg } else { colors.text },
        TransformId::ROOT,
        None,
        EffectId::ROOT,
    );
    builder.hits.push(rect, true, None, HitTarget::ZenButton);
}
