use ctk::{
    Border, Button, IconButton, Interaction, MenuButton, MenuButtonLayout, PaintCtx, Separator,
    SliderCatalog, Span, TypeStyle, place,
};
use ctk_scene::{Color, Radii, Rect, ShapeKind, TextAlign, TextTruncate, TransformId};
use layer_core::color::RgbSpace;
use layer_core::{ColorMixSpace, GradientDefinition};
use layer_ui::TRANSPARENCY_CHECKER_CELL;

use crate::color_shaders::{
    GradientBarDraw, GradientBarStop, GradientInterpolation, gradient_bar_cmd,
};
use crate::theme::{CapyButton, CapyMenuButton, CapySeparator, CapySlider, CapyTheme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextRole {
    Title,
    SectionHeading,
    SectionHeadingBody,
    Body,
    BodySecondary,
    Caption,
    CaptionSecondary,
    Small,
    SmallSecondary,
    Tiny,
    TinySecondary,
}

impl TextRole {
    pub fn resolve(self, theme: &CapyTheme) -> (TypeStyle, Color) {
        let (t, c) = (&theme.metrics.typography, &theme.palette);
        let body = |ts: TypeStyle| TypeStyle { weight: t.body.weight, ..ts };
        match self {
            Self::Title => (t.title, c.text),
            Self::SectionHeading => (
                TypeStyle { size: t.caption.size, line_height: t.caption.line_height, weight: t.title.weight },
                c.secondary_text,
            ),
            Self::SectionHeadingBody => (t.header, c.text),
            Self::Body => (body(t.body), c.text),
            Self::BodySecondary => (body(t.body), c.secondary_text),
            Self::Caption => (body(t.caption), c.text),
            Self::CaptionSecondary => (body(t.caption), c.secondary_text),
            Self::Small => (body(t.sm), c.text),
            Self::SmallSecondary => (body(t.sm), c.secondary_text),
            Self::Tiny => (body(t.xs), c.text),
            Self::TinySecondary => (body(t.xs), c.secondary_text),
        }
    }
}

pub fn paint_text<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    text: &str,
    role: TextRole,
    align: TextAlign,
) {
    let (style, color) = role.resolve(theme);
    paint_text_styled(ctx, rect, text, style, color, align, Some(1));
}

pub fn paint_text_styled<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    rect: Rect,
    text: &str,
    style: TypeStyle,
    color: Color,
    align: TextAlign,
    max_lines: Option<u32>,
) {
    ctx.declare(rect)
        .text(text, style, color, align)
        .max_lines(max_lines)
        .text_truncate(TextTruncate::Ellipsis)
        .finish();
}

fn paint_tile_bg<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    radius: f32,
    state: Interaction,
) {
    Button::new(CapyButton::Tile, rect).radius(radius).state(state).paint(ctx, theme);
}

fn centered_square(rect: Rect, size: f32) -> Rect {
    place(rect, Span::Center { size }, Span::Center { size })
}

pub fn paint_control_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    label: &str,
    caption_size: bool,
    state: Interaction,
) -> Rect {
    let class = if caption_size { CapyButton::Tile } else { CapyButton::AccentToggle };
    Button::new(class, rect)
        .label(label)
        .state(state)
        .paint(ctx, theme)
        .unwrap_or(rect)
}

pub struct ControlIconButton {
    pub rect: Rect,
    pub radius: f32,
    pub icon: &'static str,
    pub icon_rect: Rect,
    pub state: Interaction,
    pub secondary_icon: bool,
}

pub fn paint_control_icon_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    btn: ControlIconButton,
) {
    paint_tile_bg(ctx, theme, btn.rect, btn.radius, btn.state);
    let c = &theme.palette;
    let tint = if btn.state.contains(Interaction::DISABLED) {
        c.secondary_text.with_alpha(0.4)
    } else if btn.state.contains(Interaction::SELECTED) {
        c.accent
    } else if btn.secondary_icon {
        c.secondary_text
    } else {
        c.text
    };
    ctx.declare(btn.icon_rect).icon(btn.icon, tint, None).finish();
}

pub fn paint_circle_icon_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon: &'static str,
    state: Interaction,
) -> Rect {
    let m = &theme.metrics;
    IconButton {
        class: CapyButton::CircleIcon,
        rect,
        icon,
        preferred_size: m.icon.md,
        inset: m.spacing.lg,
        min_size: m.icon.xs,
        state,
    }
    .paint(ctx, theme)
}

pub struct ToolbarTileSpec {
    pub rect: Rect,
    pub radius: f32,
    pub icon: &'static str,
    pub icon_size: f32,
    pub state: Interaction,
    pub has_variants: bool,
}

pub fn paint_toolbar_tile<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    spec: ToolbarTileSpec,
) -> (Rect, Option<Rect>) {
    let (m, c) = (&theme.metrics, &theme.palette);
    paint_tile_bg(ctx, theme, spec.rect, spec.radius, spec.state);
    let isz = spec
        .icon_size
        .min(spec.rect.width - m.spacing.lg)
        .min(spec.rect.height - m.spacing.lg)
        .max(m.icon.xs);
    let icon_rect = centered_square(spec.rect, isz);
    let tint = if spec.state.contains(Interaction::DISABLED) {
        c.secondary_text.with_alpha(0.4)
    } else {
        c.text
    };
    ctx.declare(icon_rect).icon(spec.icon, tint, None).finish();
    let badge_rect = spec.has_variants.then(|| {
        let tri = m.icon_variant_badge.min(spec.rect.width * 0.35).min(spec.rect.height * 0.35);
        let tri_r = Rect::new(
            spec.rect.max_x() - tri - m.spacing.xs,
            spec.rect.max_y() - tri - m.spacing.xs,
            tri,
            tri,
        );
        let badge_tint = c.secondary_text.with_alpha(0.75);
        ctx.declare(tri_r).icon("layer-tool-group-symbolic", badge_tint, None).finish();
        tri_r
    });
    (icon_rect, badge_rect)
}

pub fn paint_toolbar_color_tile<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    radius: f32,
    state: Interaction,
    brush_color: [f32; 4],
) -> Rect {
    paint_tile_bg(ctx, theme, rect, radius, state);
    let sw = (rect.width - 12.0).min(rect.height - 12.0).max(10.0);
    let sw_r = centered_square(rect, sw);
    ctx.declare(sw_r)
        .shape(ShapeKind::Circle)
        .radius(sw * 0.5)
        .fill(Color(brush_color))
        .border(Border::new(theme.palette.border, theme.metrics.border.emphasis))
        .finish();
    sw_r
}

pub fn paint_toolbar_divider<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    vertical_bar: bool,
) {
    let (m, s) = (&theme.metrics, theme.metrics.spacing.separator);
    let div = if vertical_bar {
        Rect::new(
            rect.x + m.spacing.md,
            rect.y + rect.height * 0.5 - 0.5,
            (rect.width - 12.0).max(4.0),
            s,
        )
    } else {
        Rect::new(
            rect.x + rect.width * 0.5 - 0.5,
            rect.y + m.spacing.md,
            s,
            (rect.height - 12.0).max(4.0),
        )
    };
    Separator { class: CapySeparator::Divider, rect: div }.paint(ctx, theme);
}

pub struct ToolbarOptionSliderLayout {
    pub label_rect: Option<Rect>,
    pub track_rect: Rect,
    pub value_rect: Rect,
}

#[allow(clippy::too_many_arguments)]
pub fn paint_toolbar_option_slider<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    label: Option<&str>,
    label_width: f32,
    value_text: &str,
    thumb_tx: TransformId,
    state: Interaction,
) -> ToolbarOptionSliderLayout {
    let m = &theme.metrics;
    let style = theme.slider_style(CapySlider::ToolbarOption, ctx.tone, state);
    let label_rect = label.filter(|_| label_width > 0.0).map(|lbl| {
        let lh = style.label_text.line_height;
        let lr = Rect::new(rect.x + m.spacing.xs, rect.y + (rect.height - lh) * 0.5, label_width, lh);
        paint_text_styled(ctx, lr, lbl, style.label_text, style.label_color, TextAlign::Start, Some(1));
        lr
    });
    let track_h = style.track_height;
    let track_r = Rect::new(
        rect.x + label_width + m.spacing.sm,
        rect.y + (rect.height - track_h) * 0.5,
        (rect.width - label_width - 44.0).max(24.0),
        track_h,
    );
    let track_radii = Radii::uniform(track_h * 0.5);
    ctx.declare(track_r).radii(track_radii).fill(style.track_fill).finish();
    ctx.with_clip(track_r, track_radii, |ctx| {
        ctx.with_transform(thumb_tx, |ctx| {
            let fill_r = Rect::new(track_r.x - track_r.width, track_r.y, track_r.width, track_r.height);
            ctx.declare(fill_r).radii(track_radii).fill(style.track_filled).finish();
        });
    });
    let rh = style.readout_text.line_height;
    let value_rect = Rect::new(track_r.max_x() + m.spacing.sm, rect.y + (rect.height - rh) * 0.5, 36.0, rh);
    ctx.declare(value_rect)
        .text(value_text, style.readout_text, style.readout_color, TextAlign::End)
        .text_tabular_nums(true)
        .max_lines(Some(1))
        .finish();
    ToolbarOptionSliderLayout { label_rect, track_rect: track_r, value_rect }
}

pub fn paint_blend_menu_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    label: &str,
    state: Interaction,
) -> MenuButtonLayout {
    MenuButton { class: CapyMenuButton::LayerBlend, rect, icon: None, label, state }.paint(ctx, theme)
}

pub fn paint_palette_selector_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    label: &str,
    state: Interaction,
) -> MenuButtonLayout {
    MenuButton { class: CapyMenuButton::PaletteSelector, rect, icon: None, label, state }.paint(ctx, theme)
}

pub fn paint_swatch_tile<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    color: Option<[f32; 4]>,
    state: Interaction,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let selected = state.contains(Interaction::SELECTED);
    let (fill, border) = match color {
        Some(rgba) => (
            Color(rgba),
            if selected {
                Border::new(c.accent, m.border.thumb)
            } else {
                theme.std_border(c.border)
            },
        ),
        None => (
            theme.state_tint(c.control_fill, state, 0.08, 0.16),
            Border::new(c.border, m.border.thin),
        ),
    };
    ctx.declare(rect).radius(m.radius.md).fill(fill).border(border).finish();
}

pub fn paint_property_color_swatch<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    color: Option<[f32; 4]>,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let fill = color.map_or(c.default_swatch_fallback, Color);
    ctx.declare(rect).radius(m.radius.md).fill(fill).border(theme.std_border(c.border)).finish();
}

pub fn paint_size_preset_tile<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    preview_diameter: f32,
    label: &str,
    state: Interaction,
) -> (Rect, Rect) {
    let (m, c) = (&theme.metrics, &theme.palette);
    Button::new(CapyButton::Tile, rect).state(state).paint(ctx, theme);
    let dot_d = preview_diameter.clamp(2.0, (rect.width - m.spacing.lg).min(24.0));
    let dot_r = Rect::new(
        rect.x + (rect.width - dot_d) * 0.5,
        rect.y + (26.0 - dot_d) * 0.5 + m.spacing.xs,
        dot_d,
        dot_d,
    );
    let fg = if state.contains(Interaction::SELECTED) { c.accent } else { c.text };
    ctx.declare(dot_r)
        .shape(ShapeKind::Circle)
        .radius(dot_d * 0.5)
        .fill(fg.with_alpha(0.75))
        .finish();
    let xs_lh = m.typography.xs.line_height;
    let label_r = place(
        rect,
        Span::Fill { before: m.spacing.xs, after: m.spacing.sm - m.spacing.xs, min: 8.0 },
        Span::End { inset: m.spacing.xs, size: xs_lh },
    );
    ctx.declare(label_r)
        .text(label, m.typography.xs, fg, TextAlign::Center)
        .text_tabular_nums(true)
        .max_lines(Some(1))
        .finish();
    (dot_r, label_r)
}

const LIST_TEXT_SPAN: Span = Span::Fill { before: 32.0, after: 8.0, min: 16.0 };

struct IconLabelRow<'a> {
    rect: Rect,
    icon_x: f32,
    icon_sz: f32,
    icon: &'static str,
    icon_tint: Color,
    text_x: Span,
    text_y: Span,
    label: &'a str,
    text_style: TypeStyle,
    text_col: Color,
    align: TextAlign,
    max_lines: u32,
    state: Interaction,
}

fn paint_icon_label_row<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    row: IconLabelRow<'_>,
) -> (Rect, Rect) {
    Button::new(CapyButton::ListRow, row.rect).state(row.state).paint(ctx, theme);
    let icon_r = place(row.rect, Span::start(row.icon_x, row.icon_sz), Span::Center { size: row.icon_sz });
    let text_r = place(row.rect, row.text_x, row.text_y);
    ctx.declare(icon_r).icon(row.icon, row.icon_tint, None).finish();
    paint_text_styled(
        ctx,
        text_r,
        row.label,
        row.text_style,
        row.text_col,
        row.align,
        Some(row.max_lines),
    );
    (icon_r, text_r)
}

pub fn paint_brush_group_chip<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon: &'static str,
    label: &str,
    state: Interaction,
) -> (Rect, Rect) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let selected = state.contains(Interaction::SELECTED);
    let lh = m.typography.caption.line_height;
    paint_icon_label_row(
        ctx,
        theme,
        IconLabelRow {
            rect,
            icon_x: m.spacing.md,
            icon_sz: m.icon.sm,
            icon,
            icon_tint: if selected { c.accent } else { c.secondary_text },
            text_x: Span::Fill { before: 24.0, after: 4.0, min: 8.0 },
            text_y: Span::Center { size: lh },
            label,
            text_style: m.typography.caption,
            text_col: if selected { c.accent } else { c.text },
            align: TextAlign::Start,
            max_lines: 1,
            state,
        },
    )
}

pub fn paint_brush_subtool_row<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon: &'static str,
    label: &str,
    state: Interaction,
) -> (Rect, Rect) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let selected = state.contains(Interaction::SELECTED);
    let enabled = !state.contains(Interaction::DISABLED);
    let res = paint_icon_label_row(
        ctx,
        theme,
        IconLabelRow {
            rect,
            icon_x: m.spacing.lg,
            icon_sz: m.icon.lg,
            icon,
            icon_tint: if selected { c.accent } else { c.text },
            text_x: Span::Fill { before: m.spacing.md, after: m.spacing.md, min: 16.0 },
            text_y: Span::End { inset: m.spacing.xs, size: m.typography.header.line_height },
            label,
            text_style: m.typography.header,
            text_col: if enabled { c.text } else { c.secondary_text.with_alpha(0.4) },
            align: TextAlign::End,
            max_lines: 1,
            state,
        },
    );
    let stroke_bar = place(
        rect,
        Span::Fill { before: 32.0, after: 12.0, min: 16.0 },
        Span::start(m.spacing.lg, m.brush_stroke_bar_height),
    );
    let bar_fill = if selected { c.accent } else { c.secondary_text }.with_alpha(0.32);
    ctx.declare(stroke_bar).radius(m.radius.sm).fill(bar_fill).finish();
    res
}

pub fn paint_tool_set_row<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon: &'static str,
    label: &str,
    state: Interaction,
    max_lines: u32,
) -> (Rect, Rect) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let selected = state.contains(Interaction::SELECTED);
    paint_icon_label_row(
        ctx,
        theme,
        IconLabelRow {
            rect,
            icon_x: m.spacing.lg,
            icon_sz: m.icon.lg,
            icon,
            icon_tint: if selected { c.accent } else { c.text },
            text_x: LIST_TEXT_SPAN,
            text_y: Span::Center { size: m.typography.header.line_height },
            label,
            text_style: m.typography.header,
            text_col: c.text,
            align: TextAlign::Start,
            max_lines,
            state,
        },
    )
}

pub fn paint_filter_type_row<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon: &'static str,
    label: &str,
    state: Interaction,
) -> (Rect, Rect) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let selected = state.contains(Interaction::SELECTED);
    paint_icon_label_row(
        ctx,
        theme,
        IconLabelRow {
            rect,
            icon_x: m.spacing.xl,
            icon_sz: m.icon.md,
            icon,
            icon_tint: if selected { c.accent } else { c.text },
            text_x: LIST_TEXT_SPAN,
            text_y: Span::Center { size: m.typography.body.line_height },
            label,
            text_style: m.typography.body,
            text_col: c.text,
            align: TextAlign::Start,
            max_lines: 1,
            state,
        },
    )
}

pub fn paint_adjustment_row<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon: &'static str,
    label: &str,
    state: Interaction,
) -> (Rect, Rect, Rect) {
    let (m, c) = (&theme.metrics, &theme.palette);
    Button::new(CapyButton::ListRow, rect).state(state).paint(ctx, theme);
    let prev_r = place(
        rect,
        Span::Fill { before: m.spacing.sm, after: m.spacing.lg - m.spacing.sm, min: 12.0 },
        Span::start(m.spacing.sm, m.adjustment_preview_height),
    );
    ctx.declare(prev_r)
        .radius(m.radius.input)
        .fill(c.accent.with_alpha(0.18))
        .border(Border::new(c.border, m.border.thin))
        .finish();
    let icon_r = place(
        rect,
        Span::start(m.spacing.lg, m.icon.sm),
        Span::End { inset: 20.0 - m.icon.sm, size: m.icon.sm },
    );
    ctx.declare(icon_r).icon(icon, c.text, None).finish();
    let lh = m.typography.header.line_height;
    let text_r = place(
        rect,
        Span::Fill { before: 26.0, after: 8.0, min: 16.0 },
        Span::End { inset: 21.0 - lh, size: lh },
    );
    paint_text_styled(ctx, text_r, label, m.typography.header, c.text, TextAlign::End, Some(1));
    (prev_r, icon_r, text_r)
}

pub fn paint_gradient_bar<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    radii: Radii,
    gradient: &GradientDefinition,
    selected_stop: Option<usize>,
) {
    let stops: Vec<GradientBarStop> = gradient
        .stops
        .iter()
        .take(32)
        .map(|s| GradientBarStop {
            position: s.position.clamp(0.0, 1.0),
            linear_rgba: s.color.linear_in(RgbSpace::Srgb).unwrap_or([0.0, 0.0, 0.0, s.color.rgba[3]]),
        })
        .collect();
    let interpolation = match gradient.interpolation {
        ColorMixSpace::Oklab => GradientInterpolation::Oklab,
        ColorMixSpace::LinearRgb => GradientInterpolation::LinearRgb,
        ColorMixSpace::Classic => GradientInterpolation::Classic,
    };
    ctx.push_cmd(gradient_bar_cmd(GradientBarDraw {
        rect,
        radii,
        stops: &stops,
        interpolation,
        checker_cell: TRANSPARENCY_CHECKER_CELL,
        transform: ctx.transform,
        clip: ctx.clip,
        effect: ctx.effect,
    }));
    ctx.declare(rect).radius(radii.0[0]).border(theme.std_border(theme.palette.border)).finish();
    if let Some(selected) = selected_stop {
        let span = (rect.width - 12.0).max(1.0);
        for (i, stop) in stops.iter().enumerate() {
            let (cx, cy) = (rect.x + 6.0 + stop.position * span, rect.max_y() + 6.0);
            let rad = if i == selected { 4.0 } else { 2.5 };
            let fill = if i == selected { theme.palette.accent } else { theme.palette.text };
            let r = Rect::new(cx - rad, cy - rad, rad * 2.0, rad * 2.0);
            ctx.declare(r).shape(ShapeKind::Circle).radius(rad).fill(fill).finish();
        }
    }
}
