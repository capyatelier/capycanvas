use accesskit::NodeId;
use ctk::paint::{MountedControl, MountedFocus, MountedHitShape};
use ctk::{Interaction, LocalHit, PaintCtx, StackDropZone};
use ctk_scene::{Color, CursorIcon, Radii, Rect, Rotation, TextAlign, TextTruncate, TextWrap, WHITE_TEXTURE};

use crate::metrics::gallery as gm;
use crate::{CapyTheme, GalleryTokens};

use super::{
    GalleryLayoutSpec, GalleryMount, GalleryPart, GalleryRenameSpec, GalleryScreenContent,
    GalleryStackPicture, GalleryStackSpec, item_cell_node, paint_pill, paint_select_check, pill_width,
};
use super::tile::{paint_rename_editor, paint_soft_frame};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StackLayers {
    pub cover: Rect,
    pub sheets: [Rect; 2],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StackCard {
    pub rect: Rect,
    pub degrees: f32,
}

pub fn stack_layers(spec: &GalleryLayoutSpec, cell: Rect, cover_aspect: Option<f32>) -> StackLayers {
    let area = spec.preview_rect_for_cell(cell);
    let lift = gm::STACK_SHEET_RISE * 2.0;
    let room = Rect::new(area.x, area.y + lift, area.width, (area.height - lift).max(1.0));
    let fit = super::fit_drawing_rect(room, cover_aspect);
    let [width, height] = [fit.width * gm::STACK_FRONT_SCALE, fit.height * gm::STACK_FRONT_SCALE];
    let cover = Rect::new(fit.x + (fit.width - width) * 0.5, fit.y + (fit.height - height) * 0.5, width, height);
    let sheets = [1.0, 2.0].map(|depth: f32| {
        let inset = gm::STACK_SHEET_INSET * depth;
        Rect::new(cover.x + inset, cover.y - gm::STACK_SHEET_RISE * depth, (cover.width - inset * 2.0).max(1.0), cover.height)
    });
    StackLayers { cover, sheets }
}

pub fn cards_behind(spec: &GalleryLayoutSpec, cell: Rect, stack: &GalleryStackSpec<'_>) -> [Option<(StackCard, GalleryStackPicture)>; 2] {
    let area = spec.preview_rect_for_cell(cell);
    let front = stack_layers(spec, cell, stack.cover_aspect()).cover;
    let seed = ctk_scene::fnv1a_bytes(stack.path.as_bytes());
    std::array::from_fn(|depth| {
        let picture = stack.behind[depth]?;
        let side = if depth == 0 { -1.0 } else { 1.0 };
        let variation = ((seed >> (depth * 16)) & 0xffff) as f32 / f32::from(u16::MAX);
        let degrees = side * gm::STACK_TILT_DEGREES * (1.0 - gm::STACK_TILT_VARIATION * variation);
        let turned = Rotation::degrees(degrees).bounds(front);
        let scale = (area.width / turned.width).min(area.height / turned.height).min(1.0);
        let [reach_x, reach_y] = [turned.width * scale * 0.5, turned.height * scale * 0.5];
        let rise = gm::STACK_SHEET_RISE * (depth as f32 + 1.0);
        let x = (front.x + front.width * 0.5 + side * gm::STACK_CARD_SHIFT).min(area.max_x() - reach_x).max(area.x + reach_x);
        let y = (front.y + front.height * 0.5 - rise).min(area.max_y() - reach_y).max(area.y + reach_y);
        let [width, height] = [front.width * scale, front.height * scale];
        Some((StackCard { rect: Rect::new(x - width * 0.5, y - height * 0.5, width, height), degrees }, picture))
    })
}

fn crop_to(frame: Rect, aspect: Option<f32>) -> [f32; 4] {
    let Some(aspect) = aspect.filter(|a| a.is_finite() && *a > 0.0 && frame.height > 0.0) else { return [0.0, 0.0, 1.0, 1.0] };
    let ratio = frame.width / frame.height / aspect;
    let [u, v] = if ratio < 1.0 { [ratio, 1.0] } else { [1.0, 1.0 / ratio] };
    [0.5 - u * 0.5, 0.5 - v * 0.5, 0.5 + u * 0.5, 0.5 + v * 0.5]
}

fn paint_card_behind<O: Copy + Eq + std::hash::Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    tokens: &GalleryTokens,
    card: StackCard,
    picture: GalleryStackPicture,
) {
    let whole = [0.0, 0.0, 1.0, 1.0];
    let edge = tokens.tile_edge.width;
    let face = card.rect.expand(-edge);
    let radii = Radii::uniform((tokens.card_radius - edge).max(0.0));
    let fill = if picture.texture.is_some() { tokens.preview_placeholder } else { tokens.blank_card_fill };
    ctx.declare(card.rect)
        .radii(Radii::uniform(tokens.card_radius))
        .image(WHITE_TEXTURE, whole, tokens.tile_edge.color)
        .atlas_rotation(card.degrees)
        .finish();
    ctx.declare(face).radii(radii).image(WHITE_TEXTURE, whole, fill).atlas_rotation(card.degrees).finish();
    if let Some(texture) = picture.texture {
        ctx.declare(face).radii(radii).image(texture, crop_to(face, picture.aspect), Color::WHITE).atlas_rotation(card.degrees).finish();
    }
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
    let layers = stack_layers(spec, cell, stack.cover_aspect());
    let front = layers.cover;
    let caption = Rect::new(
        cell.x,
        area.max_y() + gm::CAPTION_GAP,
        cell.width,
        (cell.max_y() - area.max_y() - gm::CAPTION_GAP).max(0.0),
    );
    let radii = Radii::uniform(tokens.card_radius);
    if stack.cover.is_none() {
        for (sheet, fill) in layers.sheets.into_iter().zip(tokens.stack_sheet_fills).rev() {
            ctx.declare(sheet).shape(tokens.corner_shape).radii(radii).fill(fill).border(tokens.tile_edge).finish();
        }
    }
    for (card, picture) in cards_behind(spec, cell, stack).into_iter().rev().flatten() {
        paint_card_behind(ctx, tokens, card, picture);
    }
    ctx.with_clip(front, radii, |ctx| match stack.cover_texture() {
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
