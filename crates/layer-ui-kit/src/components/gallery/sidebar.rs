use accesskit::NodeId;
use ctk::{Button, Interaction, LocalHit, PaintCtx};
use ctk_scene::{CursorIcon, Radii, Rect, ShapeKind, TextAlign, TextTruncate};

use crate::{CapyButton, CapyTheme, GalleryTokens};

use super::{GalleryMount, GalleryPart, GalleryScreenContent, button_node};

pub const SIDEBAR_WIDTH: f32 = 248.0;
const SIDEBAR_PAD_X: f32 = 10.0;
const SIDEBAR_PAD_Y: f32 = 10.0;
const LOCATION_ROW_H: f32 = 46.0;
const NESTED_ROW_H: f32 = 34.0;
const ACTION_ROW_H: f32 = 36.0;
const ROW_GAP: f32 = 4.0;
const NESTED_INDENT: f32 = 22.0;
const ICON_SIZE: f32 = 16.0;
const ICON_GAP: f32 = 10.0;
const COUNT_W: f32 = 34.0;

pub struct GallerySidebarItemSpec<'a> {
    pub label: &'a str,
    pub subtitle: Option<&'a str>,
    pub count: Option<usize>,
    pub active: bool,
    pub unavailable: bool,
    pub nested: bool,
    pub is_add: bool,
    pub is_trash: bool,
    pub reconnect_label: &'a str,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_sidebar<O: Copy + Eq + std::hash::Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    controls: &mut GalleryMount<O>,
    theme: &CapyTheme,
    tokens: &GalleryTokens,
    panel: Rect,
    scrim: Option<Rect>,
    content: &GalleryScreenContent<'_>,
    children: &mut Vec<NodeId>,
) -> Vec<(GalleryPart, Rect)> {
    let mut parts = Vec::new();
    if let Some(scrim_rect) = scrim {
        let alpha = theme.palette.scrim.0[3] * content.sidebar_progress.clamp(0.0, 1.0);
        ctx.declare(scrim_rect).fill(theme.palette.scrim.with_alpha(alpha)).finish();
        if ctx.interactive {
            ctx.hit_unconditional_cursor(scrim_rect, CursorIcon::Default, controls.hit(GalleryPart::SidebarScrim));
        }
    }
    if panel.width <= 0.5 || panel.height <= 0.5 {
        return parts;
    }

    ctx.declare(panel).fill(tokens.bar_fill).finish();
    let border_x = if content.rtl { panel.x } else { panel.max_x() - 1.0 };
    ctx.declare(Rect::new(border_x, panel.y, 1.0, panel.height))
        .fill(tokens.bar_border)
        .finish();
    if ctx.interactive {
        ctx.hit_unconditional_cursor(panel, CursorIcon::Default, controls.hit(GalleryPart::SidebarPanel));
    }

    ctx.with_clip(panel, Radii::ZERO, |ctx| {
        let trash_entry = content.sidebar_items.iter().enumerate().find(|(_, item)| item.is_trash);
        let bottom_h = if trash_entry.is_some() { ACTION_ROW_H + SIDEBAR_PAD_Y * 2.0 + 1.0 } else { 0.0 };
        let mut y = panel.y + SIDEBAR_PAD_Y;
        let max_y = (panel.max_y() - bottom_h).max(y);
        let inner_x = panel.x + SIDEBAR_PAD_X;
        let inner_w = (panel.width - SIDEBAR_PAD_X * 2.0).max(0.0);

        for (index, item) in content.sidebar_items.iter().enumerate() {
            if item.is_trash {
                continue;
            }
            let row_h = if item.is_add {
                ACTION_ROW_H
            } else if item.nested {
                NESTED_ROW_H
            } else {
                LOCATION_ROW_H
            };
            if y + row_h > max_y {
                break;
            }
            let indent = if item.nested { NESTED_INDENT } else { 0.0 };
            let row_x = if content.rtl { inner_x } else { inner_x + indent };
            let row_w = (inner_w - indent).max(0.0);
            let row = Rect::new(row_x, y, row_w, row_h);
            if item.is_add {
                let part = GalleryPart::SidebarAddFolder;
                let state = controls.bind_button(ctx, part, row, true, children, || {
                    button_node("gallery-sidebar-add-folder", item.label, row)
                });
                paint_add_row(ctx, theme, tokens, row, item.label, state, content.rtl);
                parts.push((part, row));
            } else {
                let part = GalleryPart::SidebarEntry(index);
                let drop_hi = content.sidebar_drop_target == Some(index);
                let mut reconnect_rect = None;
                if item.unavailable {
                    let rw = super::bar::measure_button_width(
                        ctx,
                        theme,
                        CapyButton::Ghost,
                        item.reconnect_label,
                        false,
                        64.0,
                    )
                    .min((row.width * 0.45).max(48.0));
                    let rx = if content.rtl { row.x + 4.0 } else { row.max_x() - rw - 4.0 };
                    let rh = 28.0_f32.min(row.height - 6.0).max(20.0);
                    reconnect_rect = Some(Rect::new(rx, row.y + (row.height - rh) * 0.5, rw, rh));
                }
                let state = controls.bind_button(ctx, part, row, true, children, || {
                    button_node(format!("gallery-sidebar-entry-{index}"), item.label, row)
                });
                paint_entry_row(ctx, theme, tokens, row, item, state, drop_hi, reconnect_rect, content.rtl);
                parts.push((part, row));
                if let Some(rr) = reconnect_rect {
                    let rpart = GalleryPart::SidebarReconnect(index);
                    let rstate = controls.bind_button(ctx, rpart, rr, true, children, || {
                        button_node(format!("gallery-sidebar-reconnect-{index}"), item.reconnect_label, rr)
                    });
                    Button::new(CapyButton::Ghost, rr)
                        .label(item.reconnect_label)
                        .state(rstate)
                        .paint(ctx, theme);
                    parts.push((rpart, rr));
                }
            }
            y += row_h + ROW_GAP;
        }

        if let Some((index, trash)) = trash_entry {
            let sep_y = panel.max_y() - bottom_h;
            ctx.declare(Rect::new(panel.x + SIDEBAR_PAD_X, sep_y, inner_w, 1.0))
                .fill(tokens.bar_border)
                .finish();
            let row = Rect::new(inner_x, sep_y + 1.0 + SIDEBAR_PAD_Y, inner_w, ACTION_ROW_H);
            let part = GalleryPart::SidebarTrash;
            let state = controls.bind_button(ctx, part, row, true, children, || {
                button_node(format!("gallery-sidebar-trash-{index}"), trash.label, row)
            });
            paint_entry_row(ctx, theme, tokens, row, trash, state, false, None, content.rtl);
            parts.push((part, row));
        }
    });

    parts
}

#[allow(clippy::too_many_arguments)]
fn paint_entry_row<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    tokens: &GalleryTokens,
    row: Rect,
    item: &GallerySidebarItemSpec<'_>,
    state: Interaction,
    drop_target: bool,
    reconnect_rect: Option<Rect>,
    rtl: bool,
) {
    let hovered = state.contains(Interaction::HOVER);
    let pressed = state.contains(Interaction::PRESSED);
    let fill = if item.active || drop_target {
        Some(tokens.bar_border.with_alpha(0.55))
    } else if pressed {
        Some(tokens.bar_border.with_alpha(0.45))
    } else if hovered {
        Some(tokens.bar_border.with_alpha(0.30))
    } else {
        None
    };
    let mut node = ctx
        .declare(row)
        .radius(tokens.card_radius)
        .shape(tokens.corner_shape)
        .focus_ring(tokens.focus_ring(state));
    if let Some(fill) = fill {
        node = node.fill(fill);
    }
    if drop_target {
        node = node.border(tokens.card_selected_border);
    }
    node.finish();

    let pad_x = 10.0;
    let icon_name = if item.is_trash {
        "user-trash-symbolic"
    } else if item.nested {
        "folder-symbolic"
    } else {
        "folder-open-symbolic"
    };
    let icon_x = if rtl { row.max_x() - pad_x - ICON_SIZE } else { row.x + pad_x };
    let icon_rect = Rect::new(icon_x, row.y + (row.height - ICON_SIZE) * 0.5, ICON_SIZE, ICON_SIZE);
    let icon_color = if item.unavailable {
        tokens.detail_color.with_alpha(0.65)
    } else {
        tokens.detail_color
    };
    ctx.declare(icon_rect).icon(icon_name, icon_color, Some(ICON_SIZE)).finish();

    let trail_reserved = if let Some(rr) = reconnect_rect {
        rr.width + 8.0
    } else if item.count.is_some() {
        COUNT_W + 6.0
    } else {
        0.0
    };
    let text_left = if rtl {
        row.x + pad_x + trail_reserved
    } else {
        icon_rect.max_x() + ICON_GAP
    };
    let text_right = if rtl {
        icon_rect.x - ICON_GAP
    } else {
        row.max_x() - pad_x - trail_reserved
    };
    let text_w = (text_right - text_left).max(0.0);
    let align = if rtl { TextAlign::End } else { TextAlign::Start };
    let title_color = if item.unavailable {
        tokens.detail_color
    } else {
        tokens.title_color
    };

    if let Some(subtitle) = item.subtitle {
        let total_h = tokens.title_style.line_height + tokens.detail_style.line_height + 1.0;
        let top = row.y + (row.height - total_h) * 0.5;
        ctx.declare(Rect::new(text_left, top, text_w, tokens.title_style.line_height))
            .text(item.label, tokens.title_style, title_color, align)
            .max_lines(Some(1))
            .text_truncate(TextTruncate::Ellipsis)
            .finish();
        ctx.declare(Rect::new(
            text_left,
            top + tokens.title_style.line_height + 1.0,
            text_w,
            tokens.detail_style.line_height,
        ))
        .text(subtitle, tokens.detail_style, tokens.detail_color, align)
        .max_lines(Some(1))
        .text_truncate(TextTruncate::Ellipsis)
        .finish();
    } else {
        let top = row.y + (row.height - tokens.title_style.line_height) * 0.5;
        ctx.declare(Rect::new(text_left, top, text_w, tokens.title_style.line_height))
            .text(item.label, tokens.title_style, title_color, align)
            .max_lines(Some(1))
            .text_truncate(TextTruncate::Ellipsis)
            .finish();
    }

    if let Some(count) = item.count
        && reconnect_rect.is_none()
    {
        let count_x = if rtl { row.x + pad_x } else { row.max_x() - pad_x - COUNT_W };
        let count_rect = Rect::new(
            count_x,
            row.y + (row.height - tokens.detail_style.line_height) * 0.5,
            COUNT_W,
            tokens.detail_style.line_height,
        );
        let count_align = if rtl { TextAlign::Start } else { TextAlign::End };
        ctx.declare(count_rect)
            .text(count.to_string(), tokens.detail_style, tokens.detail_color, count_align)
            .max_lines(Some(1))
            .finish();
    }
    let _ = theme;
}

fn paint_add_row<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    tokens: &GalleryTokens,
    row: Rect,
    label: &str,
    state: Interaction,
    rtl: bool,
) {
    let accent = tokens.card_selected_border.color;
    let fill = if state.contains(Interaction::PRESSED) {
        Some(tokens.bar_border.with_alpha(0.45))
    } else if state.contains(Interaction::HOVER) {
        Some(tokens.bar_border.with_alpha(0.30))
    } else {
        None
    };
    let mut node = ctx
        .declare(row)
        .radius(tokens.card_radius)
        .shape(ShapeKind::Squircle)
        .focus_ring(tokens.focus_ring(state));
    if let Some(fill) = fill {
        node = node.fill(fill);
    }
    node.finish();
    let pad_x = 10.0;
    let icon_x = if rtl { row.max_x() - pad_x - ICON_SIZE } else { row.x + pad_x };
    let icon_rect = Rect::new(icon_x, row.y + (row.height - ICON_SIZE) * 0.5, ICON_SIZE, ICON_SIZE);
    ctx.declare(icon_rect).icon("list-add-symbolic", accent, Some(ICON_SIZE)).finish();
    let _ = theme;
    let text_left = if rtl { row.x + pad_x } else { icon_rect.max_x() + ICON_GAP };
    let text_right = if rtl { icon_rect.x - ICON_GAP } else { row.max_x() - pad_x };
    let text_w = (text_right - text_left).max(0.0);
    let align = if rtl { TextAlign::End } else { TextAlign::Start };
    ctx.declare(Rect::new(
        text_left,
        row.y + (row.height - tokens.title_style.line_height) * 0.5,
        text_w,
        tokens.title_style.line_height,
    ))
    .text(label, tokens.title_style, accent, align)
    .max_lines(Some(1))
    .text_truncate(TextTruncate::Ellipsis)
    .finish();
}
