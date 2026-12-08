use accesskit::NodeId;
use ctk::{Button, LocalHit, PaintCtx};
use ctk_scene::{Rect, TextAlign, TextTruncate};

use crate::metrics::gallery as gm;
use crate::{CapyButton, CapyTheme, GalleryTokens};

use super::{GalleryEmptySpec, GalleryMount, GalleryPart, button_node};

pub(crate) fn paint_empty_state<O: Copy + Eq + std::hash::Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    controls: &mut GalleryMount<O>,
    theme: &CapyTheme,
    tokens: &GalleryTokens,
    viewport: Rect,
    empty: &GalleryEmptySpec<'_>,
    children: &mut Vec<NodeId>,
) {
    let mark = layer_ui::ZenIcon::LookingUp.launch_mark().icon;
    let mut total_h = gm::EMPTY_MARK_SIZE;
    if empty.trash_empty_label.is_some() {
        total_h += gm::EMPTY_GAP + tokens.title_style.line_height;
    } else {
        if empty.can_create {
            total_h += gm::EMPTY_GAP + gm::EMPTY_BUTTON_HEIGHT;
        }
        if empty.can_import {
            total_h += gm::EMPTY_GAP * 0.5 + gm::EMPTY_BUTTON_HEIGHT;
        }
        if empty.reconnect_prompt.is_some() && empty.reconnect_label.is_some() {
            total_h += gm::EMPTY_GAP + tokens.detail_style.line_height + gm::EMPTY_GAP * 0.5 + gm::EMPTY_BUTTON_HEIGHT;
        }
    }

    let cx = viewport.x + viewport.width * 0.5;
    let mut y = (viewport.y + (viewport.height - total_h) * 0.5).max(viewport.y + gm::EMPTY_GAP);

    let mark_rect = Rect::new(cx - gm::EMPTY_MARK_SIZE * 0.5, y, gm::EMPTY_MARK_SIZE, gm::EMPTY_MARK_SIZE);
    ctx.declare(mark_rect)
        .icon(mark, tokens.detail_color, Some(gm::EMPTY_MARK_SIZE))
        .finish();
    y = mark_rect.max_y() + gm::EMPTY_GAP;

    if let Some(trash_empty) = empty.trash_empty_label {
        let label_rect = Rect::new(viewport.x + gm::BANNER_PAD_X, y, (viewport.width - gm::BANNER_PAD_X * 2.0).max(0.0), tokens.title_style.line_height);
        ctx.declare(label_rect)
            .text(trash_empty, tokens.title_style, tokens.detail_color, TextAlign::Center)
            .max_lines(Some(1))
            .text_truncate(TextTruncate::Ellipsis)
            .finish();
        return;
    }

    let mut needed_w = gm::EMPTY_BUTTON_WIDTH;
    if empty.can_create {
        needed_w = needed_w.max(super::bar::measure_button_width(
            ctx,
            theme,
            CapyButton::Suggested,
            empty.new_label,
            true,
            gm::EMPTY_BUTTON_WIDTH,
        ));
    }
    if empty.can_import {
        needed_w = needed_w.max(super::bar::measure_button_width(
            ctx,
            theme,
            CapyButton::Standard,
            empty.import_label,
            false,
            gm::EMPTY_BUTTON_WIDTH,
        ));
    }
    if let Some(label) = empty.reconnect_label {
        needed_w = needed_w.max(super::bar::measure_button_width(
            ctx,
            theme,
            CapyButton::Standard,
            label,
            false,
            gm::EMPTY_BUTTON_WIDTH,
        ));
    }
    let btn_w = needed_w.min((viewport.width - gm::BANNER_PAD_X * 2.0).max(gm::PHONE_TOUCH_TARGET));
    if empty.can_create {
        let rect = Rect::new(cx - btn_w * 0.5, y, btn_w, gm::EMPTY_BUTTON_HEIGHT);
        let state = controls.bind_button(ctx, GalleryPart::EmptyNew, rect, true, children, || {
            button_node("gallery-empty-new", empty.new_label, rect)
        });
        Button::new(CapyButton::Suggested, rect)
            .icon("list-add-symbolic")
            .label(empty.new_label)
            .state(state)
            .paint(ctx, theme);
        y = rect.max_y() + gm::EMPTY_GAP * 0.5;
    }

    if empty.can_import {
        let rect = Rect::new(cx - btn_w * 0.5, y, btn_w, gm::EMPTY_BUTTON_HEIGHT);
        let state = controls.bind_button(ctx, GalleryPart::EmptyImport, rect, true, children, || {
            button_node("gallery-empty-import", empty.import_label, rect)
        });
        Button::new(CapyButton::Standard, rect)
            .label(empty.import_label)
            .state(state)
            .paint(ctx, theme);
        y = rect.max_y() + gm::EMPTY_GAP;
    }

    if let (Some(prompt), Some(label)) = (empty.reconnect_prompt, empty.reconnect_label) {
        let prompt_rect = Rect::new(
            viewport.x + gm::BANNER_PAD_X,
            y,
            (viewport.width - gm::BANNER_PAD_X * 2.0).max(0.0),
            tokens.detail_style.line_height,
        );
        ctx.declare(prompt_rect)
            .text(prompt, tokens.detail_style, tokens.detail_color, TextAlign::Center)
            .max_lines(Some(1))
            .text_truncate(TextTruncate::Ellipsis)
            .finish();
        y = prompt_rect.max_y() + gm::EMPTY_GAP * 0.5;
        let rect = Rect::new(cx - btn_w * 0.5, y, btn_w, gm::EMPTY_BUTTON_HEIGHT);
        let state = controls.bind_button(ctx, GalleryPart::EmptyReconnect, rect, true, children, || {
            button_node("gallery-empty-reconnect", label, rect)
        });
        Button::new(CapyButton::Standard, rect)
            .label(label)
            .state(state)
            .paint(ctx, theme);
    }
}
