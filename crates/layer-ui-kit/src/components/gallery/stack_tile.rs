use accesskit::NodeId;
use ctk::paint::{MountedControl, MountedFocus, MountedHitShape};
use ctk::{Interaction, LocalHit, PaintCtx, StackDropZone, TextFieldView};
use ctk_scene::{Color, CursorIcon, Edges, Radii, Rect, TextAlign, TextTruncate, TextWrap};

use crate::metrics::gallery as gm;
use crate::{CapyTextInput, CapyTheme, GalleryTokens};

use super::{
    GalleryLayoutSpec, GalleryMount, GalleryPart, GalleryRenameSpec, GalleryScreenContent,
    GalleryStackSpec, item_cell_node, paint_pill, paint_select_check, pill_width,
};

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_stack_tile<O: Copy + Eq + std::hash::Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    controls: &mut GalleryMount<O>,
    theme: &CapyTheme,
    tokens: &GalleryTokens,
    spec: &GalleryLayoutSpec,
    index: usize,
    cell: Rect,
    stack: &GalleryStackSpec<'_>,
    rename: Option<&GalleryRenameSpec<'_>>,
    content: &GalleryScreenContent<'_>,
    drop_active: bool,
    grid_children: &mut Vec<NodeId>,
) -> Option<Rect> {
    let part = GalleryPart::Item(index);
    let node_id = part.node();
    let hit = controls.hit(part);
    let state = ctx
        .interaction_for_owned(&controls.owner, &hit, Some(node_id))
        .with(Interaction::SELECTED, stack.selected);
    let preview = spec.preview_rect_for_cell(cell);
    let caption = Rect::new(
        cell.x,
        preview.max_y() + gm::CAPTION_GAP,
        cell.width,
        (cell.max_y() - preview.max_y() - gm::CAPTION_GAP).max(0.0),
    );
    let radii = Radii::uniform(tokens.card_radius);
    let step = gm::STACK_OFFSET_STEP;
    let back = Rect::new(
        preview.x + step * 2.0,
        preview.y,
        (preview.width - step * 4.0).max(1.0),
        (preview.height - step * 2.0).max(1.0),
    );
    let mid = Rect::new(
        preview.x + step,
        preview.y + step,
        (preview.width - step * 2.0).max(1.0),
        (preview.height - step * 2.0).max(1.0),
    );
    let front = Rect::new(
        preview.x,
        preview.y + step * 2.0,
        preview.width,
        (preview.height - step * 2.0).max(1.0),
    );

    for (card_rect, fallback_fill, texture) in [
        (back, tokens.stack_back_fill, stack.previews[2]),
        (mid, tokens.stack_mid_fill, stack.previews[1]),
    ] {
        ctx.declare(card_rect)
            .shape(tokens.corner_shape)
            .radii(radii)
            .fill(fallback_fill)
            .border(tokens.card_border)
            .finish();
        if let Some(tex) = texture {
            let inner = card_rect.inset(Edges::all(tokens.card_border.width));
            if !inner.is_empty() {
                ctx.with_clip(inner, radii, |ctx| {
                    ctx.declare(inner).image(tex, [0.0, 0.0, 1.0, 1.0], Color::WHITE).finish();
                });
            }
        }
    }

    let front_fill = if stack.selected {
        tokens.card_selected_fill
    } else {
        theme.state_tint(tokens.card_fill, state, 0.04, 0.08)
    };
    let front_border = if stack.selected {
        tokens.card_selected_border
    } else {
        tokens.card_border
    };
    ctx.declare(front)
        .shape(tokens.corner_shape)
        .radii(radii)
        .fill(front_fill)
        .border(front_border)
        .shadow(tokens.card_shadow)
        .focus_ring(tokens.focus_ring(state))
        .finish();

    let inner = front.inset(Edges::all(front_border.width));
    if !inner.is_empty() {
        ctx.with_clip(inner, radii, |ctx| {
            ctx.declare(inner).fill(tokens.preview_placeholder).finish();
            if let Some(tex) = stack.previews[0] {
                ctx.declare(inner).image(tex, [0.0, 0.0, 1.0, 1.0], Color::WHITE).finish();
            } else if stack.is_trash {
                ctx.declare(inner)
                    .icon("user-trash-symbolic", tokens.detail_color, Some(gm::CLOUD_ICON_SIZE * 2.0))
                    .finish();
            } else {
                ctx.declare(inner).fill(tokens.preview_paper).finish();
            }
        });
    }

    let mut badge_x = if content.rtl {
        front.max_x() - gm::PILL_INSET
    } else {
        front.x + gm::PILL_INSET
    };
    let badge_y = front.y + gm::PILL_INSET;
    let mut place_badge = |ctx: &mut PaintCtx<'_, LocalHit, O>, label: &str, fill: Color, fg: Color| {
        let w = pill_width(ctx, tokens, label);
        let rect = if content.rtl {
            let x = badge_x - w;
            badge_x = x - gm::PILL_GAP;
            Rect::new(x, badge_y, w, gm::PILL_HEIGHT)
        } else {
            let x = badge_x;
            badge_x = x + w + gm::PILL_GAP;
            Rect::new(x, badge_y, w, gm::PILL_HEIGHT)
        };
        paint_pill(ctx, tokens, rect, fill, fg, label);
    };
    if stack.has_open {
        place_badge(ctx, content.open_badge, tokens.open_pill_fill, tokens.open_pill_text);
    }
    if stack.in_fallback {
        place_badge(ctx, content.device_badge, tokens.device_pill_fill, tokens.device_pill_text);
    }

    if content.select_mode && !stack.is_trash {
        let check_x = if content.rtl {
            front.x + gm::PILL_INSET
        } else {
            front.max_x() - gm::PILL_INSET - gm::CHECK_SIZE
        };
        let check_rect = Rect::new(check_x, front.max_y() - gm::PILL_INSET - gm::CHECK_SIZE, gm::CHECK_SIZE, gm::CHECK_SIZE);
        paint_select_check(ctx, tokens, check_rect, stack.selected);
    }

    if drop_active {
        StackDropZone::new(preview).paint(ctx, theme);
    }

    let bound = MountedControl {
        hit,
        spec: MountedFocus::Button.control(node_id, CursorIcon::Pointer),
        shape: MountedHitShape::Rect,
    }
    .bind(ctx, controls.owner, cell, spec.scroll_viewport);

    if bound.is_some() && ctx.declares_a11y() {
        let a11y_label = stack.a11y_label.to_owned();
        let selected = stack.selected;
        let select_mode = content.select_mode && !stack.is_trash;
        ctx.a11y_owned_scrolled(None, node_id, controls.owner, cell, spec.scroll_viewport, move || {
            item_cell_node(format!("gallery-item-{index}"), &a11y_label, cell, selected, select_mode)
        });
        grid_children.push(node_id);
    }

    let text_align = if content.rtl { TextAlign::End } else { TextAlign::Start };
    if let Some(rename) = rename {
        let field_rect = Rect::new(caption.x, caption.y, caption.width, gm::RENAME_FIELD_HEIGHT.min(caption.height));
        let field_part = GalleryPart::RenameField;
        let field_node = field_part.node();
        let field_hit = controls.hit(field_part);
        rename.field.set_node(field_node);
        let field_state = ctx.interaction_for_owned(&controls.owner, &field_hit, Some(field_node));
        TextFieldView {
            class: CapyTextInput::Field,
            field: rename.field,
            rect: field_rect,
            state: field_state,
            placeholder: None,
            invalid: rename.error.is_some(),
        }
        .paint(ctx, theme);
        let mounted_field = MountedControl {
            hit: field_hit,
            spec: MountedFocus::Text.control(field_node, CursorIcon::Text),
            shape: MountedHitShape::Rect,
        }
        .bind(ctx, controls.owner, field_rect, spec.scroll_viewport);
        rename.field.place(mounted_field);
        if mounted_field.is_some() && ctx.declares_a11y() {
            let label = rename.label.to_owned();
            let invalid = rename.error.is_some();
            ctx.a11y_owned_scrolled(None, field_node, controls.owner, field_rect, spec.scroll_viewport, || {
                rename.field.accessibility("gallery-rename-field", &label, field_rect, invalid)
            });
            grid_children.push(field_node);
        }
        if let Some(err) = rename.error {
            let err_rect = Rect::new(
                caption.x,
                field_rect.max_y() + 2.0,
                caption.width,
                gm::RENAME_ERROR_HEIGHT,
            );
            ctx.declare(err_rect)
                .text(err, tokens.detail_style, tokens.error_text, text_align)
                .max_lines(Some(1))
                .text_truncate(TextTruncate::Ellipsis)
                .finish();
        }
        return Some(field_rect);
    }

    let max_title_lines = if spec.phone { 2 } else { 1 };
    let title_h = (tokens.title_style.line_height * max_title_lines as f32).min(caption.height);
    let title_rect = Rect::new(caption.x, caption.y, caption.width, title_h);
    let mut title_el = ctx.declare(title_rect)
        .text(stack.title, tokens.title_style, tokens.title_color, text_align)
        .max_lines(Some(max_title_lines))
        .text_truncate(TextTruncate::Ellipsis);
    if max_title_lines > 1 {
        title_el = title_el.text_wrap(TextWrap::Word);
    }
    title_el.finish();

    let detail_y = title_rect.max_y() + 2.0;
    let detail_h = (caption.max_y() - detail_y).max(0.0);
    if !stack.detail.is_empty() && detail_h > 0.0 {
        let detail_rect = Rect::new(caption.x, detail_y, caption.width, detail_h);
        ctx.declare(detail_rect)
            .text(stack.detail, tokens.detail_style, tokens.detail_color, text_align)
            .max_lines(Some(1))
            .text_truncate(TextTruncate::Ellipsis)
            .finish();
    }
    None
}
