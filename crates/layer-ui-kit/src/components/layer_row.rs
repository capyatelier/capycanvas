use ctk::{Border, Button, InlineEditorGeometry, Interaction, PaintCtx, TextInputView, TypeStyle};
use ctk_scene::{Color, Radii, Rect, TextAlign};

use crate::components::controls::paint_text_styled;
use crate::theme::{CapyButton, CapyClass, CapyTheme, selected_if};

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
) {
    let class = if destructive { CapyButton::SwipeDestructive } else { CapyButton::SwipeAction };
    Button::new(class, rect).label(label).paint(ctx, theme);
}

pub fn paint_layer_header_toggle<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon_rect: Rect,
    icon: &'static str,
    active: bool,
    enabled: bool,
) {
    let state = selected_if(active).with(Interaction::DISABLED, !enabled);
    Button::new(CapyButton::ToggleChip, rect).state(state).paint(ctx, theme);
    let c = &theme.palette;
    let tint = if active {
        c.accent
    } else if enabled {
        c.text
    } else {
        c.secondary_text.with_alpha(0.4)
    };
    ctx.declare(icon_rect).icon(icon, tint, None).finish();
}

pub fn paint_layer_row_frame<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    editing: bool,
    selected: bool,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let fill = if selected || editing { c.selection } else { c.control_fill };
    let border = if editing {
        Border::new(c.accent, m.border.emphasis)
    } else if selected {
        Border::new(c.accent.with_alpha(0.55), m.border.emphasis)
    } else {
        Border::NONE
    };
    ctx.declare(rect).radius(m.radius.control).fill(fill).border(border).finish();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerIconTone { Normal, Accent, Secondary, Muted, Grip }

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

struct ThumbCardSpec {
    rect: Rect,
    radius: f32,
    backdrop: Color,
    selected: bool,
    texture_id: Option<u64>,
    image_alpha: f32,
}

fn paint_thumb_card<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, spec: ThumbCardSpec) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let border = Border::new(
        if spec.selected { c.accent } else { c.border },
        if spec.selected { m.border.emphasis } else { m.border.standard },
    );
    ctx.declare(spec.rect).radius(spec.radius).fill(spec.backdrop).border(border).finish();
    if let Some(tex_id) = spec.texture_id {
        ctx.declare(spec.rect)
            .radii(Radii::uniform(spec.radius))
            .image(tex_id, [0.0, 0.0, 1.0, 1.0], Color::WHITE.with_alpha(spec.image_alpha))
            .finish();
    }
}

pub fn paint_layer_thumbnail_frame<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    selected: bool,
    texture_id: Option<u64>,
) {
    paint_thumb_card(ctx, theme, ThumbCardSpec {
        rect, radius: theme.metrics.radius.md, backdrop: theme.palette.layer_thumb_backdrop,
        selected, texture_id, image_alpha: 1.0,
    });
}

pub fn paint_layer_mask_thumbnail<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    selected: bool,
    enabled: bool,
    texture_id: Option<u64>,
) {
    paint_thumb_card(ctx, theme, ThumbCardSpec {
        rect, radius: theme.metrics.radius.input, backdrop: theme.palette.layer_mask_backdrop,
        selected, texture_id, image_alpha: if enabled { 1.0 } else { 0.4 },
    });
}

pub fn paint_paper_tile<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let border = theme.std_border(c.border);
    ctx.declare(rect).radius(m.radius.md).fill(c.paper_tile_fill).border(border).finish();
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
    let weight = if editing { m.typography.title.weight } else { m.typography.body.weight };
    let style = TypeStyle { weight, ..m.typography.label };
    let color = if visible { c.text } else { c.secondary_text };
    paint_text_styled(ctx, rect, text, style, color, TextAlign::Start, Some(1));
}

pub fn paint_layer_inline_rename<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    geometry: &InlineEditorGeometry,
) {
    TextInputView { class: CapyClass, rect, geometry, state: Interaction::FOCUSED }.paint(ctx, theme);
}

pub fn paint_layer_footer_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon_rect: Rect,
    icon: &'static str,
    enabled: bool,
) {
    Button::new(CapyButton::CompactAction, rect).paint(ctx, theme);
    let tint = if enabled { theme.palette.text } else { theme.palette.secondary_text.with_alpha(0.4) };
    ctx.declare(icon_rect).icon(icon, tint, None).finish();
}
