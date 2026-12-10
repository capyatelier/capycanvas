use accesskit::NodeId;
use ctk::paint::{MountedControl, MountedFocus, MountedHitShape};
use ctk::{Interaction, LocalHit, PaintCtx, StackDropZone};
use ctk_scene::{Color, CursorIcon, Radii, Rect, TextAlign, TextTruncate, TextWrap};

use crate::metrics::gallery as gm;
use crate::{CapyTheme, GalleryTokens};

use super::{
    GalleryLayoutSpec, GalleryMount, GalleryPart, GalleryRenameSpec, GalleryScreenContent,
    GalleryStackSpec, item_cell_node, paint_pill, paint_select_check, pill_width,
};
use super::tile::{paint_rename_editor, paint_soft_frame};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StackLayers {
    pub cover: Rect,
    pub sheets: [Rect; 2],
}

pub fn stack_layers(spec: &GalleryLayoutSpec, cell: Rect, cover_aspect: Option<f32>) -> StackLayers {
    let area = spec.preview_rect_for_cell(cell);
    let lift = gm::STACK_SHEET_RISE * 2.0;
    let room = Rect::new(area.x, area.y + lift, area.width, (area.height - lift).max(1.0));
    let cover = super::fit_drawing_rect(room, cover_aspect);
    let sheets = [1.0, 2.0].map(|depth: f32| {
        let inset = gm::STACK_SHEET_INSET * depth;
        Rect::new(cover.x + inset, cover.y - gm::STACK_SHEET_RISE * depth, (cover.width - inset * 2.0).max(1.0), cover.height)
    });
    StackLayers { cover, sheets }
}

pub(crate) fn stack_hit_rect(front: Rect) -> Rect {
    let lift = gm::STACK_SHEET_RISE * 2.0;
    Rect::new(front.x, front.y - lift, front.width, front.height + lift)
}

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
    let area = spec.preview_rect_for_cell(cell);
    let layers = stack_layers(spec, cell, stack.cover_aspect);
    let front = layers.cover;
    let caption = Rect::new(
        cell.x,
        area.max_y() + gm::CAPTION_GAP,
        cell.width,
        (cell.max_y() - area.max_y() - gm::CAPTION_GAP).max(0.0),
    );
    let radii = Radii::uniform(tokens.card_radius);
    for (sheet, fill) in layers.sheets.into_iter().zip(tokens.stack_sheet_fills).rev() {
        ctx.declare(sheet).shape(tokens.corner_shape).radii(radii).fill(fill).border(tokens.tile_edge).finish();
    }
    ctx.with_clip(front, radii, |ctx| match stack.cover {
        Some(tex) => {
            ctx.declare(front).fill(tokens.preview_placeholder).finish();
            ctx.declare(front).image(tex, [0.0, 0.0, 1.0, 1.0], Color::WHITE).finish();
        }
        None => {
            ctx.declare(front).fill(tokens.blank_card_fill).finish();
            if stack.is_trash {
                ctx.declare(front)
                    .icon("user-trash-symbolic", tokens.detail_color, Some(gm::CLOUD_ICON_SIZE * 2.0))
                    .finish();
            }
        }
    });
    ctx.declare(front).shape(tokens.corner_shape).radii(radii).border(tokens.tile_edge).finish();
    paint_soft_frame(ctx, theme, tokens, front, state, stack.selected);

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
        StackDropZone::new(front).paint(ctx, theme);
    }

    let bound = MountedControl {
        hit,
        spec: MountedFocus::Button.control(node_id, CursorIcon::Pointer),
        shape: MountedHitShape::Rect,
    }
    .bind(ctx, controls.owner, stack_hit_rect(front), spec.scroll_viewport);

    if bound.is_some() && ctx.declares_a11y() {
        let a11y_label = stack.a11y_label.to_owned();
        let selected = stack.selected;
        let select_mode = content.select_mode && !stack.is_trash;
        ctx.a11y_owned_scrolled(None, node_id, controls.owner, cell, spec.scroll_viewport, move || {
            item_cell_node(format!("gallery-item-{index}"), &a11y_label, cell, selected, select_mode)
        });
        grid_children.push(node_id);
    }

    if let Some(rename) = rename {
        return Some(paint_rename_editor(ctx, controls, theme, tokens, spec, caption, rename, grid_children));
    }

    let max_title_lines = if spec.phone { 2 } else { 1 };
    let title_h = (tokens.title_style.line_height * max_title_lines as f32).min(caption.height);
    let title_rect = Rect::new(caption.x, caption.y, caption.width, title_h);
    let mut title_el = ctx.declare(title_rect)
        .text(stack.title, tokens.title_style, tokens.title_color, TextAlign::Center)
        .max_lines(Some(max_title_lines))
        .text_truncate(TextTruncate::Ellipsis);
    if max_title_lines > 1 {
        title_el = title_el.text_wrap(TextWrap::Word);
    }
    title_el.finish();
    if !stack.is_trash {
        let title_hit = controls.hit(GalleryPart::ItemTitle(index));
        ctx.hit_cursor(title_rect, CursorIcon::Pointer, title_hit);
    }

    let detail_y = title_rect.max_y() + 2.0;
    let detail_h = (caption.max_y() - detail_y).max(0.0);
    if !stack.detail.is_empty() && detail_h > 0.0 {
        let detail_rect = Rect::new(caption.x, detail_y, caption.width, detail_h);
        ctx.declare(detail_rect)
            .text(stack.detail, tokens.detail_style, tokens.detail_color, TextAlign::Center)
            .max_lines(Some(1))
            .text_truncate(TextTruncate::Ellipsis)
            .finish();
    }
    None
}
