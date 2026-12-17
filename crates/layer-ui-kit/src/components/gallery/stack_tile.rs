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
    pub behind: [Option<StackCard>; 2],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StackCard {
    pub rect: Rect,
    pub degrees: f32,
}

fn stack_tilts(path: &str) -> [f32; 2] {
    let seed = ctk_scene::fnv1a_bytes(path.as_bytes());
    let [least, most] = gm::STACK_TILT_DEGREES;
    std::array::from_fn(|depth| {
        let side = if depth == 0 { -1.0 } else { 1.0 };
        let pick = ((seed >> (32 + depth * 16)) & 0xffff) as f32 / f32::from(u16::MAX);
        side * (least + (most - least) * pick)
    })
}

pub fn stack_layers(spec: &GalleryLayoutSpec, cell: Rect, stack: &GalleryStackSpec<'_>) -> StackLayers {
    let area = spec.preview_rect_for_cell(cell);
    let fit = super::fit_drawing_rect(area, stack.cover_aspect());
    let cover = Rect::new(0.0, 0.0, fit.width * gm::STACK_FRONT_SCALE, fit.height * gm::STACK_FRONT_SCALE);
    let shift = cover.height * 0.5 * gm::STACK_TILT_DEGREES[0].to_radians().sin();
    let tilts = stack_tilts(stack.path);
    let behind: [Option<StackCard>; 2] = std::array::from_fn(|depth| {
        (stack.cover.is_none() || stack.behind[depth].is_some())
            .then(|| StackCard { rect: cover.translate(tilts[depth].signum() * shift, 0.0), degrees: tilts[depth] })
    });
    let reach = behind.iter().flatten().map(|card| Rotation::degrees(card.degrees).bounds(card.rect)).fold(cover, Rect::union);
    let scale = (area.width / reach.width).min(area.height / reach.height).min(1.0);
    let [from_x, from_y] = [reach.x + reach.width * 0.5, reach.y + reach.height * 0.5];
    let [to_x, to_y] = [area.x + area.width * 0.5, area.y + area.height * 0.5];
    let place = |r: Rect| Rect::new(to_x + (r.x - from_x) * scale, to_y + (r.y - from_y) * scale, r.width * scale, r.height * scale);
    StackLayers { cover: place(cover), behind: behind.map(|card| card.map(|card| StackCard { rect: place(card.rect), ..card })) }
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
    fill: Color,
    picture: Option<(u64, Option<f32>)>,
) {
    let whole = [0.0, 0.0, 1.0, 1.0];
    let edge = tokens.tile_edge.width;
    let face = card.rect.expand(-edge);
    let radii = Radii::uniform((tokens.card_radius - edge).max(0.0));
    ctx.declare(card.rect)
        .radii(Radii::uniform(tokens.card_radius))
        .image(WHITE_TEXTURE, whole, tokens.tile_edge.color)
        .atlas_rotation(card.degrees)
        .finish();
    ctx.declare(face).radii(radii).image(WHITE_TEXTURE, whole, fill).atlas_rotation(card.degrees).finish();
    if let Some((texture, aspect)) = picture {
        ctx.declare(face).radii(radii).image(texture, crop_to(face, aspect), Color::WHITE).atlas_rotation(card.degrees).finish();
    }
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
    let layers = stack_layers(spec, cell, stack);
    let front = layers.cover;
    let caption = Rect::new(
        cell.x,
        area.max_y() + gm::CAPTION_GAP,
        cell.width,
        (cell.max_y() - area.max_y() - gm::CAPTION_GAP).max(0.0),
    );
    let radii = Radii::uniform(tokens.card_radius);
    ctx.press_surface(("gallery-item", stack.key), front, state, theme.press(), |ctx, state| {
        for (depth, card) in layers.behind.into_iter().enumerate().rev() {
            let Some(card) = card else { continue };
            let picture = stack.cover.and(stack.behind[depth]);
            let fill = match picture {
                None => tokens.stack_sheet_fills[depth],
                Some(GalleryStackPicture { texture: Some(_), .. }) => tokens.preview_placeholder,
                Some(_) => tokens.blank_card_fill,
            };
            paint_card_behind(ctx, tokens, card, fill, picture.and_then(|p| Some((p.texture?, p.aspect))));
        }
        ctx.with_clip(front, radii, |ctx| match stack.cover_texture() {
            Some(tex) => {
                ctx.declare(front).fill(tokens.preview_placeholder).finish();
                ctx.declare(front).image(tex, [0.0, 0.0, 1.0, 1.0], Color::WHITE).finish();
            }
            None => {
                ctx.declare(front).fill(tokens.blank_card_fill).finish();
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

        if content.select_mode {
            let check_x = if content.rtl {
                front.x + gm::PILL_INSET
            } else {
                front.max_x() - gm::PILL_INSET - gm::CHECK_SIZE
            };
            let check_rect = Rect::new(check_x, front.max_y() - gm::PILL_INSET - gm::CHECK_SIZE, gm::CHECK_SIZE, gm::CHECK_SIZE);
            paint_select_check(ctx, tokens, check_rect, stack.selected);
        }
    });

    if drop_active {
        StackDropZone::new(front).paint(ctx, theme);
    }

    let bound = MountedControl {
        hit,
        spec: MountedFocus::Button.control(node_id, CursorIcon::Pointer),
        shape: MountedHitShape::Rect,
    }
    .bind(ctx, controls.owner, front, spec.scroll_viewport);

    if bound.is_some() && ctx.declares_a11y() {
        let a11y_label = stack.a11y_label.to_owned();
        let selected = stack.selected;
        let select_mode = content.select_mode;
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
    let title_hit = controls.hit(GalleryPart::ItemTitle(index));
    ctx.hit_cursor(title_rect, CursorIcon::Pointer, title_hit);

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
