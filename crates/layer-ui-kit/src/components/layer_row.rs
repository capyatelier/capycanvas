use ctk::{Border, Button, FocusRing, InlineEditorGeometry, Interaction, PaintCtx, TextInputView};
use ctk_scene::{Color, FillStyle, Radii, Rect, TextAlign};
use layer_ui::TRANSPARENCY_CHECKER_CELL;

use crate::components::controls::paint_text_styled;
use crate::theme::{CapyButton, CapyClass, CapyTheme};

pub fn paint_layer_connection<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect) {
    let fill = theme.palette.accent.with_alpha(0.55);
    ctx.declare(rect).radius(theme.metrics.radius.tiny).fill(fill).finish();
}

pub fn paint_layer_drop_indicator<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect) {
    ctx.declare(rect).radius(theme.metrics.grip_dot_radius).fill(theme.palette.accent).finish();
}

pub fn paint_layer_swipe_action<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    label: &str,
    destructive: bool,
    state: Interaction,
) {
    let class = if destructive { CapyButton::SwipeDestructive } else { CapyButton::SwipeAction };
    Button::new(class, rect).label(label).state(state).paint(ctx, theme);
}

#[allow(clippy::too_many_arguments)]
pub fn paint_layer_header_toggle<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon_rect: Rect,
    icon: &'static str,
    state: Interaction,
) {
    Button::new(CapyButton::ToggleChip, rect).state(state).paint(ctx, theme);
    let c = &theme.palette;
    let tint = if state.contains(Interaction::DISABLED) {
        c.secondary_text.with_alpha(0.4)
    } else if state.contains(Interaction::SELECTED) {
        c.accent
    } else {
        c.text
    };
    ctx.declare(icon_rect).icon(icon, tint, None).finish();
}

pub fn paint_layer_row_frame<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    editing: bool,
    state: Interaction,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let selected = state.contains(Interaction::SELECTED) || editing;
    let base = if selected { c.selection } else { Color::TRANSPARENT };
    let fill = theme.state_tint(base, state, 0.08, 0.16);
    let border = if theme.high_contrast && selected {
        Border::new(c.accent, m.border.emphasis)
    } else {
        Border::NONE
    };
    let focus_ring = state.contains(Interaction::FOCUS_VISIBLE).then_some(FocusRing {
        color: c.accent,
        width: m.border.thumb,
        offset: 2.0,
    });
    if fill.0[3] > 0.0 || border.width > 0.0 || focus_ring.is_some() {
        ctx.declare(rect)
            .fill(fill)
            .border(border)
            .focus_ring(focus_ring)
            .finish();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerIconTone {
    Normal,
    Accent,
    Secondary,
    Muted,
    Grip,
}

pub fn paint_layer_icon<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon: &'static str,
    tone: LayerIconTone,
) {
    let c = &theme.palette;
    let tint = match tone {
        LayerIconTone::Normal => c.text,
        LayerIconTone::Accent => c.accent,
        LayerIconTone::Secondary => c.secondary_text,
        LayerIconTone::Muted => c.secondary_text.with_alpha(0.35),
        LayerIconTone::Grip => c.secondary_text.with_alpha(0.65),
    };
    ctx.declare(rect).icon(icon, tint, None).finish();
}

pub fn paint_layer_thumbnail_frame<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    selected: bool,
    texture_id: Option<u64>,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let radius = m.radius.md;
    let border = Border::new(
        if selected { c.accent } else { c.border },
        if selected { m.border.emphasis } else { m.border.standard },
    );
    ctx.declare(rect)
        .radius(radius)
        .fill_style(FillStyle::checker(TRANSPARENCY_CHECKER_CELL, c.checker_light.0, c.checker_dark.0))
        .finish();
    if let Some(tex_id) = texture_id {
        ctx.declare(rect)
            .radii(Radii::uniform(radius))
            .image(tex_id, [0.0, 0.0, 1.0, 1.0], Color::WHITE)
            .finish();
    }
    ctx.declare(rect).radius(radius).border(border).finish();
}

pub fn paint_layer_mask_thumbnail<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    selected: bool,
    enabled: bool,
    texture_id: Option<u64>,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let radius = m.radius.input;
    let border = Border::new(
        if selected { c.accent } else { c.border },
        if selected { m.border.emphasis } else { m.border.standard },
    );
    ctx.declare(rect).radius(radius).fill(c.layer_mask_backdrop).border(border).finish();
    if let Some(tex_id) = texture_id {
        ctx.declare(rect)
            .radii(Radii::uniform(radius))
            .image(tex_id, [0.0, 0.0, 1.0, 1.0], Color::WHITE.with_alpha(if enabled { 1.0 } else { 0.4 }))
            .finish();
    }
}

pub fn paint_paper_tile<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect) {
    let (m, c) = (&theme.metrics, &theme.palette);
    ctx.declare(rect)
        .radius(m.radius.md)
        .fill(c.paper_tile_fill)
        .border(theme.std_border(c.border))
        .finish();
}

pub fn paint_layer_title<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    text: &str,
    visible: bool,
    editing: bool,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let style = if editing { m.typography.header } else { m.typography.body };
    let color = if visible { c.text } else { c.secondary_text };
    paint_text_styled(ctx, rect, text, style, color, TextAlign::Start, Some(1));
}

pub fn paint_layer_inline_rename<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    geometry: &InlineEditorGeometry,
    state: Interaction,
) {
    TextInputView {
        class: CapyClass,
        rect,
        geometry,
        state: state | Interaction::FOCUSED,
    }
    .paint(ctx, theme);
}

pub fn paint_layer_footer_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon_rect: Rect,
    icon: &'static str,
    state: Interaction,
) {
    Button::new(CapyButton::CompactAction, rect).state(state).paint(ctx, theme);
    let tint = if state.contains(Interaction::DISABLED) {
        theme.palette.secondary_text.with_alpha(0.4)
    } else {
        theme.palette.text
    };
    ctx.declare(icon_rect).icon(icon, tint, None).finish();
}
