use accesskit::NodeId;
use ctk::paint::{MountedControl, MountedFocus, MountedHitShape};
use ctk::{Interaction, LocalHit, PaintCtx, StackDropZone, TextFieldView};
use ctk_scene::{Color, CursorIcon, Radii, Rect, TextAlign, TextTruncate, TextWrap};
use layer_ui::gallery::CloudState;

use crate::metrics::gallery as gm;
use crate::{CapyTextInput, CapyTheme, GalleryTokens};

use super::{
    GalleryDrawingSpec, GalleryImportableSpec, GalleryLayoutSpec, GalleryMount, GalleryPart, GalleryRenameSpec,
    GalleryScreenContent, gallery_rename_error_node_id, item_cell_node, paint_pill,
    paint_select_check, pill_width,
};

pub fn fit_drawing_rect(area: Rect, aspect: Option<f32>) -> Rect {
    let Some(aspect) = aspect.filter(|a| a.is_finite() && *a > 0.0) else { return area };
    if area.is_empty() {
        return area;
    }
    let width = (area.height * aspect).min(area.width);
    let height = (width / aspect).min(area.height);
    Rect::new(area.x + (area.width - width) * 0.5, area.max_y() - height, width, height)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_rename_editor<O: Copy + Eq + std::hash::Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    controls: &mut GalleryMount<O>,
    theme: &CapyTheme,
    tokens: &GalleryTokens,
    spec: &GalleryLayoutSpec,
    caption: Rect,
    rename: &GalleryRenameSpec<'_>,
    grid_children: &mut Vec<NodeId>,
) -> Rect {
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
    let err_node = gallery_rename_error_node_id();
    if mounted_field.is_some() && ctx.declares_a11y() {
        let label = rename.label.to_owned();
        let invalid = rename.error.is_some();
        ctx.a11y_owned_scrolled(None, field_node, controls.owner, field_rect, spec.scroll_viewport, || {
            let mut node = rename.field.accessibility("gallery-rename-field", &label, field_rect, invalid);
            if invalid {
                node.set_error_message(err_node);
            }
            node
        });
        grid_children.push(field_node);
    }
    if let Some(err) = rename.error {
        let err_h = ctx
            .measure_text(err, tokens.detail_style, Some(caption.width))
            .height
            .ceil()
            .max(gm::RENAME_ERROR_HEIGHT);
        let err_rect = Rect::new(caption.x, field_rect.max_y() + 2.0, caption.width, err_h);
        ctx.declare(err_rect)
            .text(err, tokens.detail_style, tokens.error_text, TextAlign::Center)
            .text_wrap(TextWrap::Word)
            .finish();
        if mounted_field.is_some() && ctx.declares_a11y() {
            let err_text = err.to_owned();
            ctx.a11y_owned_scrolled(None, err_node, controls.owner, err_rect, spec.scroll_viewport, move || {
                ctk::a11y::label_node("gallery-rename-error", &err_text, err_rect)
            });
            grid_children.push(err_node);
        }
    }
    field_rect
}

pub(crate) fn paint_soft_frame<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    tokens: &GalleryTokens,
    rect: Rect,
    state: Interaction,
    selected: bool,
) {
    let radii = Radii::uniform(tokens.card_radius);
    ctx.declare(rect)
        .radii(radii)
        .fill(theme.state_tint(tokens.preview_overlay, state, gm::TILE_HOVER_TINT, gm::TILE_PRESS_TINT))
        .border(if selected { tokens.card_selected_border } else { ctk::Border::NONE })
        .focus_ring(tokens.focus_ring(state))
        .finish();
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_drawing_tile<O: Copy + Eq + std::hash::Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    controls: &mut GalleryMount<O>,
    theme: &CapyTheme,
    tokens: &GalleryTokens,
    spec: &GalleryLayoutSpec,
    index: usize,
    cell: Rect,
    drawing: &GalleryDrawingSpec<'_>,
    rename: Option<&GalleryRenameSpec<'_>>,
    content: &GalleryScreenContent<'_>,
    drop_active: bool,
    interactive: bool,
    grid_children: &mut Vec<NodeId>,
) -> Option<Rect> {
    let id = interactive.then_some(drawing.id).flatten();
    let part = id.map(GalleryPart::Item);
    let node_id = part.map(|part| part.node());
    let hit = part.map(|part| controls.hit(part));
    let state = hit.zip(node_id).map_or(Interaction::default(), |(hit, node_id)| {
        ctx.interaction_for_owned(&controls.owner, &hit, Some(node_id))
            .with(Interaction::SELECTED, drawing.selected)
    });
    let area = spec.preview_rect_for_cell(cell);
    let preview = spec.drawing_rect_for_cell(cell, drawing.aspect_ratio);
    let caption = Rect::new(
        cell.x,
        area.max_y() + gm::CAPTION_GAP,
        cell.width,
        (cell.max_y() - area.max_y() - gm::CAPTION_GAP).max(0.0),
    );

    let hidden_for_hero = content.hidden_hero_index == Some(index);
    let mut paint_body = |ctx: &mut PaintCtx<'_, LocalHit, O>, state: Interaction| {
        if !hidden_for_hero && !preview.is_empty() {
            let radii = Radii::uniform(tokens.card_radius);
            ctx.with_clip(preview, radii, |ctx| {
                match drawing.preview_texture {
                    Some(tex) => {
                        ctx.declare(preview).fill(tokens.preview_placeholder).finish();
                        ctx.declare(preview).image(tex, [0.0, 0.0, 1.0, 1.0], Color::WHITE).finish();
                    }
                    None => {
                        ctx.declare(preview).fill(drawing.paper_color.map_or(tokens.preview_paper, Color)).finish();
                    }
                }
                if matches!(drawing.cloud, CloudState::Evicted | CloudState::Downloading { .. }) {
                    ctx.declare(preview).fill(tokens.cloud_scrim).finish();
                    ctx.declare(preview)
                        .icon("layer-cloud-download-symbolic", tokens.cloud_icon, Some(gm::CLOUD_ICON_SIZE))
                        .finish();
                }
            });
            if drawing.preview_texture.is_none() {
                ctx.declare(preview).radii(radii).border(tokens.tile_edge).finish();
            }
            if interactive {
                paint_soft_frame(ctx, theme, tokens, preview, state, drawing.selected);
            }
        }

        let mut badge_x = if content.rtl {
            preview.max_x() - gm::PILL_INSET
        } else {
            preview.x + gm::PILL_INSET
        };
        let badge_y = preview.y + gm::PILL_INSET;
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

        if interactive && drawing.open {
            place_badge(ctx, content.open_badge, tokens.open_pill_fill, tokens.open_pill_text);
        }
        if drawing.in_fallback {
            place_badge(ctx, content.device_badge, tokens.device_pill_fill, tokens.device_pill_text);
        }
        match drawing.cloud {
            CloudState::Local | CloudState::Uploading | CloudState::Conflict => {}
            CloudState::Evicted => {
                place_badge(ctx, content.cloud_badge, tokens.device_pill_fill, tokens.device_pill_text);
            }
            CloudState::Downloading { .. } => {
                place_badge(ctx, content.downloading_badge, tokens.device_pill_fill, tokens.device_pill_text);
            }
        }

        if let Some(id) = id && drawing.has_import_notes {
            let size = gm::IMPORT_NOTE_BADGE_SIZE;
            let mark_x = if content.rtl {
                preview.x + gm::PILL_INSET
            } else {
                preview.max_x() - gm::PILL_INSET - size
            };
            let mark_rect = Rect::new(mark_x, preview.y + gm::PILL_INSET, size, size);
            let c = &theme.palette;
            let ink = if c.dark { c.panel_opaque } else { c.accent_fg };
            let style = ctk::TypeStyle {
                size: 11.5,
                weight: 700.0,
                line_height: size,
            };
            ctx.declare(mark_rect)
                .circle()
                .fill(c.warning)
                .border(ctk::Border::new(tokens.background, 1.5))
                .finish();
            ctx.declare(mark_rect)
                .text("!", style, ink, TextAlign::Center)
                .max_lines(Some(1))
                .finish();
            if ctx.declares_a11y() {
                let note_node = ctk::a11y::keyed_node(
                    super::GALLERY_NODE_BASE,
                    ctk::hash_key(("gallery-import-note", id)),
                );
                let label = content.import_notes_badge.to_owned();
                let author_id = format!("gallery-item-{index}-import-note");
                ctx.a11y_owned_scrolled(
                    None,
                    note_node,
                    controls.owner,
                    mark_rect,
                    spec.scroll_viewport,
                    move || {
                        ctk::a11y::labeled_node(
                            accesskit::Role::Image,
                            author_id,
                            label,
                            Some(mark_rect),
                        )
                    },
                );
                grid_children.push(note_node);
            }
        }

        if interactive && content.select_mode {
            let check_x = if content.rtl {
                preview.x + gm::PILL_INSET
            } else {
                preview.max_x() - gm::PILL_INSET - gm::CHECK_SIZE
            };
            let check_rect = Rect::new(check_x, preview.max_y() - gm::PILL_INSET - gm::CHECK_SIZE, gm::CHECK_SIZE, gm::CHECK_SIZE);
            paint_select_check(ctx, tokens, check_rect, drawing.selected);
        }
    };
    match id.filter(|_| !hidden_for_hero && !preview.is_empty()) {
        Some(id) => ctx.press_surface(("gallery-item", id), preview, state, theme.press(), paint_body),
        None => paint_body(ctx, state),
    }

    if let (Some(hit), Some(node_id)) = (hit, node_id) {
        if drop_active {
            StackDropZone::new(preview).paint(ctx, theme);
        }

        let bound = MountedControl {
            hit,
            spec: MountedFocus::Button.control(node_id, CursorIcon::Pointer),
            shape: MountedHitShape::Rect,
        }
        .bind(ctx, controls.owner, preview, spec.scroll_viewport);

        if bound.is_some() && ctx.declares_a11y() {
            let a11y_label = drawing.a11y_label.to_owned();
            let selected = drawing.selected;
            let select_mode = content.select_mode;
            ctx.a11y_owned_scrolled(None, node_id, controls.owner, cell, spec.scroll_viewport, move || {
                item_cell_node(format!("gallery-item-{index}"), &a11y_label, cell, selected, select_mode)
            });
            grid_children.push(node_id);
        }

        if let Some(rename) = rename {
            return Some(paint_rename_editor(ctx, controls, theme, tokens, spec, caption, rename, grid_children));
        }
    }

    let max_title_lines = if spec.phone { 2 } else { 1 };
    let title_h = (tokens.title_style.line_height * max_title_lines as f32).min(caption.height);
    let title_rect = Rect::new(caption.x, caption.y, caption.width, title_h);
    let mut title_el = ctx.declare(title_rect)
        .text(drawing.title, tokens.title_style, tokens.title_color, TextAlign::Center)
        .max_lines(Some(max_title_lines))
        .text_truncate(TextTruncate::Ellipsis);
    if max_title_lines > 1 {
        title_el = title_el.text_wrap(TextWrap::Word);
    }
    title_el.finish();
    if let Some(id) = id {
        let title_hit = controls.hit(GalleryPart::ItemTitle(id));
        ctx.hit_cursor(title_rect, CursorIcon::Pointer, title_hit);
    }

    let detail_y = title_rect.max_y() + 2.0;
    let detail_h = (caption.max_y() - detail_y).max(0.0);
    if !drawing.detail.is_empty() && detail_h > 0.0 {
        let detail_rect = Rect::new(caption.x, detail_y, caption.width, detail_h);
        ctx.declare(detail_rect)
            .text(drawing.detail, tokens.detail_style, tokens.detail_color, TextAlign::Center)
            .max_lines(Some(1))
            .text_truncate(TextTruncate::Ellipsis)
            .finish();
    }

    None
}

pub(crate) fn importable_rect(spec: &GalleryLayoutSpec, cell: Rect, file: &GalleryImportableSpec<'_>) -> Rect {
    let aspect = file.preview_texture.and(file.aspect_ratio).unwrap_or(gm::IMPORTABLE_ASPECT);
    spec.drawing_rect_for_cell(cell, Some(aspect))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_importable_tile<O: Copy + Eq + std::hash::Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    controls: &mut GalleryMount<O>,
    theme: &CapyTheme,
    tokens: &GalleryTokens,
    spec: &GalleryLayoutSpec,
    index: usize,
    cell: Rect,
    file: &GalleryImportableSpec<'_>,
    content: &GalleryScreenContent<'_>,
    grid_children: &mut Vec<NodeId>,
) {
    let part = file.id.map(GalleryPart::Item);
    let node_id = part.map(|part| part.node());
    let hit = part.map(|part| controls.hit(part));
    let state = hit.zip(node_id).map_or(Interaction::default(), |(hit, node_id)| {
        ctx.interaction_for_owned(&controls.owner, &hit, Some(node_id))
    });
    let area = spec.preview_rect_for_cell(cell);
    let preview = importable_rect(spec, cell, file);
    let caption = Rect::new(
        cell.x,
        area.max_y() + gm::CAPTION_GAP,
        cell.width,
        (cell.max_y() - area.max_y() - gm::CAPTION_GAP).max(0.0),
    );

    let paint_body = |ctx: &mut PaintCtx<'_, LocalHit, O>, state: Interaction| {
        if !preview.is_empty() {
            let radii = Radii::uniform(tokens.card_radius);
            match file.preview_texture {
                Some(tex) => ctx.with_clip(preview, radii, |ctx| {
                    ctx.declare(preview).fill(tokens.preview_placeholder).finish();
                    ctx.declare(preview).image(tex, [0.0, 0.0, 1.0, 1.0], Color::WHITE).finish();
                }),
                None => {
                    ctx.declare(preview).radii(radii).fill(tokens.blank_card_fill).finish();
                    ctx.declare(preview).icon(file.icon, tokens.detail_color, Some(gm::IMPORTABLE_ICON_SIZE)).finish();
                }
            }
            ctx.declare(preview)
                .radii(radii)
                .fill(theme.state_tint(tokens.preview_overlay, state, gm::TILE_HOVER_TINT, gm::TILE_PRESS_TINT))
                .border(tokens.tile_edge)
                .focus_ring(tokens.focus_ring(state))
                .finish();
        }

        if !file.badge.is_empty() {
            let w = pill_width(ctx, tokens, file.badge);
            let x = if content.rtl { preview.max_x() - gm::PILL_INSET - w } else { preview.x + gm::PILL_INSET };
            let rect = Rect::new(x, preview.y + gm::PILL_INSET, w, gm::PILL_HEIGHT);
            paint_pill(ctx, tokens, rect, tokens.device_pill_fill, tokens.device_pill_text, file.badge);
        }
    };
    match file.id.filter(|_| !preview.is_empty()) {
        Some(id) => ctx.press_surface(("gallery-item", id), preview, state, theme.press(), paint_body),
        None => paint_body(ctx, state),
    }

    if let (Some(hit), Some(node_id)) = (hit, node_id) {
        let bound = MountedControl {
            hit,
            spec: MountedFocus::Button.control(node_id, CursorIcon::Pointer),
            shape: MountedHitShape::Rect,
        }
        .bind(ctx, controls.owner, preview, spec.scroll_viewport);

        if bound.is_some() && ctx.declares_a11y() {
            let a11y_label = file.a11y_label.to_owned();
            ctx.a11y_owned_scrolled(None, node_id, controls.owner, cell, spec.scroll_viewport, move || {
                item_cell_node(format!("gallery-item-{index}"), &a11y_label, cell, false, false)
            });
            grid_children.push(node_id);
        }
    }

    let max_title_lines = if spec.phone { 2 } else { 1 };
    let title_h = (tokens.title_style.line_height * max_title_lines as f32).min(caption.height);
    let title_rect = Rect::new(caption.x, caption.y, caption.width, title_h);
    let mut title_el = ctx.declare(title_rect)
        .text(file.title, tokens.title_style, tokens.title_color, TextAlign::Center)
        .max_lines(Some(max_title_lines))
        .text_truncate(TextTruncate::Ellipsis);
    if max_title_lines > 1 {
        title_el = title_el.text_wrap(TextWrap::Word);
    }
    title_el.finish();
}
