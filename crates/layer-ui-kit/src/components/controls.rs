use ctk::{
    Border, Button, IconButton, Interaction, MenuButton, MenuButtonLayout, PaintCtx, Separator,
    SliderCatalog, Span, TypeStyle, place,
};
use ctk_scene::{Color, Radii, Rect, ShapeKind, TextAlign, TransformId};
use layer_core::color::RgbSpace;
use layer_core::{ColorMixSpace, GradientDefinition};
use layer_ui::TRANSPARENCY_CHECKER_CELL;

use crate::color_shaders::{
    GradientBarDraw, GradientBarStop, GradientInterpolation, gradient_bar_cmd,
};
use crate::theme::{
    CapyButton, CapyMenuButton, CapySeparator, CapySlider, CapyTheme, selected_if,
};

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
                TypeStyle { size: t.caption.size, line_height: t.sm.line_height, weight: t.title.weight },
                c.secondary_text,
            ),
            Self::SectionHeadingBody => (
                TypeStyle { size: t.body.size, line_height: t.label.line_height, weight: t.title.weight },
                c.text,
            ),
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
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect,
    text: &str, role: TextRole, align: TextAlign,
) {
    let (style, color) = role.resolve(theme);
    paint_text_styled(ctx, rect, text, style, color, align, Some(1));
}

pub fn paint_text_styled<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, rect: Rect, text: &str,
    style: TypeStyle, color: Color, align: TextAlign, max_lines: Option<u32>,
) {
    ctx.declare(rect).text(text, style, color, align).max_lines(max_lines).finish();
}

fn paint_tile_bg<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, radius: f32, selected: bool,
) {
    Button::new(CapyButton::Tile, rect).radius(radius).state(selected_if(selected)).paint(ctx, theme);
}

fn centered_square(rect: Rect, size: f32) -> Rect {
    place(rect, Span::Center { size }, Span::Center { size })
}

pub fn paint_control_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect,
    label: &str, _text_rect: Rect, caption_size: bool, selected: bool,
) {
    let class = if caption_size { CapyButton::Tile } else { CapyButton::AccentToggle };
    Button::new(class, rect).label(label).state(selected_if(selected)).paint(ctx, theme);
}

pub struct ControlIconButton {
    pub rect: Rect,
    pub radius: f32,
    pub icon: &'static str,
    pub icon_rect: Rect,
    pub active: bool,
    pub secondary_icon: bool,
}

pub fn paint_control_icon_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, btn: ControlIconButton,
) {
    paint_tile_bg(ctx, theme, btn.rect, btn.radius, btn.active);
    let c = &theme.palette;
    let tint = if btn.active {
        c.accent_fg
    } else if btn.secondary_icon {
        c.secondary_text
    } else {
        c.text
    };
    ctx.declare(btn.icon_rect).icon(btn.icon, tint, None).finish();
}

pub fn paint_circle_icon_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, icon: &'static str,
) -> Rect {
    let m = &theme.metrics;
    IconButton {
        class: CapyButton::CircleIcon, rect, icon,
        preferred_size: m.icon.md, inset: m.spacing.lg, min_size: m.icon.xs,
        state: Interaction::NONE,
    }
    .paint(ctx, theme)
}

pub struct ToolbarTileSpec {
    pub rect: Rect,
    pub radius: f32,
    pub icon: &'static str,
    pub icon_size: f32,
    pub selected: bool,
    pub has_variants: bool,
}

pub fn paint_toolbar_tile<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, spec: ToolbarTileSpec,
) -> (Rect, Option<Rect>) {
    let (m, c) = (&theme.metrics, &theme.palette);
    paint_tile_bg(ctx, theme, spec.rect, spec.radius, spec.selected);
    let isz = spec
        .icon_size
        .min(spec.rect.width - m.spacing.lg)
        .min(spec.rect.height - m.spacing.lg)
        .max(m.icon.xs);
    let icon_rect = centered_square(spec.rect, isz);
    let tint = if spec.selected { c.accent_fg } else { c.text };
    ctx.declare(icon_rect).icon(spec.icon, tint, None).finish();
    let badge_rect = spec.has_variants.then(|| {
        let tri = m.icon_variant_badge.min(spec.rect.width * 0.35).min(spec.rect.height * 0.35);
        let tri_r = Rect::new(
            spec.rect.max_x() - tri - m.spacing.xs, spec.rect.max_y() - tri - m.spacing.xs, tri, tri,
        );
        let badge_tint = if spec.selected { c.accent_fg } else { c.secondary_text.with_alpha(0.75) };
        ctx.declare(tri_r).icon("layer-tool-group-symbolic", badge_tint, None).finish();
        tri_r
    });
    (icon_rect, badge_rect)
}

pub fn paint_toolbar_color_tile<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect,
    radius: f32, selected: bool, brush_color: [f32; 4],
) -> Rect {
    paint_tile_bg(ctx, theme, rect, radius, selected);
    let sw = (rect.width - 12.0).min(rect.height - 12.0).max(10.0);
    let sw_r = centered_square(rect, sw);
    ctx.declare(sw_r)
        .shape(ShapeKind::Circle).radius(sw * 0.5)
        .fill(Color(brush_color))
        .border(Border::new(theme.palette.border, theme.metrics.border.emphasis))
        .finish();
    sw_r
}

pub fn paint_toolbar_divider<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, vertical_bar: bool,
) {
    let (m, s) = (&theme.metrics, theme.metrics.spacing.separator);
    let div = if vertical_bar {
        Rect::new(rect.x + m.spacing.md, rect.y + rect.height * 0.5 - 0.5, (rect.width - 12.0).max(4.0), s)
    } else {
        Rect::new(rect.x + rect.width * 0.5 - 0.5, rect.y + m.spacing.md, s, (rect.height - 12.0).max(4.0))
    };
    Separator { class: CapySeparator::Divider, rect: div }.paint(ctx, theme);
}

pub struct ToolbarOptionSliderLayout {
    pub label_rect: Option<Rect>,
    pub track_rect: Rect,
    pub value_rect: Rect,
}

pub fn paint_toolbar_option_slider<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect,
    label: Option<&str>, label_width: f32, value_text: &str, thumb_tx: TransformId,
) -> ToolbarOptionSliderLayout {
    let m = &theme.metrics;
    let style = theme.slider_style(CapySlider::ToolbarOption, ctx.tone, Interaction::NONE);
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
    paint_text_styled(
        ctx, value_rect, value_text, style.readout_text, style.readout_color, TextAlign::End, Some(1),
    );
    ToolbarOptionSliderLayout { label_rect, track_rect: track_r, value_rect }
}

pub fn paint_blend_menu_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, label: &str, enabled: bool,
) -> MenuButtonLayout {
    let state = Interaction::NONE.with(Interaction::DISABLED, !enabled);
    MenuButton { class: CapyMenuButton::LayerBlend, rect, icon: None, label, state }.paint(ctx, theme)
}

pub fn paint_palette_selector_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, label: &str,
) -> MenuButtonLayout {
    MenuButton {
        class: CapyMenuButton::PaletteSelector, rect, icon: None, label, state: Interaction::NONE,
    }
    .paint(ctx, theme)
}

pub fn paint_selectable_card<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect,
    radius: f32, selected: bool, border_width: f32,
) {
    let c = &theme.palette;
    let fill = if selected { c.selection } else { c.control_fill };
    let border = if selected { Border::new(c.accent, border_width) } else { Border::NONE };
    ctx.declare(rect).radius(radius).fill(fill).border(border).finish();
}

pub fn paint_swatch_tile<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect,
    color: Option<[f32; 4]>, selected: bool,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let (fill, border) = match color {
        Some(rgba) => (
            Color(rgba),
            if selected { Border::new(c.accent, m.border.thumb) } else { theme.std_border(c.border) },
        ),
        None => (c.control_fill, Border::new(c.border, m.border.thin)),
    };
    ctx.declare(rect).radius(m.radius.md).fill(fill).border(border).finish();
}

pub fn paint_property_color_swatch<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, color: Option<[f32; 4]>,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let fill = color.map_or(c.default_swatch_fallback, Color);
    ctx.declare(rect).radius(m.radius.md).fill(fill).border(theme.std_border(c.border)).finish();
}

pub fn paint_size_preset_tile<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect,
    preview_diameter: f32, label: &str, selected: bool,
) -> (Rect, Rect) {
    let (m, c) = (&theme.metrics, &theme.palette);
    paint_selectable_card(ctx, theme, rect, m.radius.control, selected, m.border.emphasis);
    let dot_d = preview_diameter.clamp(2.0, (rect.width - m.spacing.lg).min(24.0));
    let dot_r = Rect::new(
        rect.x + (rect.width - dot_d) * 0.5, rect.y + (26.0 - dot_d) * 0.5 + m.spacing.xs, dot_d, dot_d,
    );
    let fg = if selected { c.accent } else { c.text };
    ctx.declare(dot_r).shape(ShapeKind::Circle).radius(dot_d * 0.5).fill(fg.with_alpha(0.75)).finish();
    let xs_lh = m.typography.xs.line_height;
    let label_r = place(
        rect,
        Span::Fill { before: m.spacing.xs, after: m.spacing.sm - m.spacing.xs, min: 8.0 },
        Span::End { inset: m.typography.body.line_height - xs_lh, size: xs_lh },
    );
    let style = TypeStyle { weight: m.typography.body.weight, ..m.typography.xs };
    paint_text_styled(ctx, label_r, label, style, fg, TextAlign::Center, Some(1));
    (dot_r, label_r)
}

const LIST_TEXT_SPAN: Span = Span::Fill { before: 32.0, after: 8.0, min: 16.0 };

fn label_style(theme: &CapyTheme, bold: bool) -> TypeStyle {
    let t = &theme.metrics.typography;
    TypeStyle { weight: if bold { t.title.weight } else { t.body.weight }, ..t.label }
}

struct IconLabelRow<'a> {
    rect: Rect,
    border_w: f32,
    icon_x: f32,
    icon_sz: f32,
    icon: &'static str,
    icon_tint: Color,
    text_x: Span,
    text_y: Span,
    label: &'a str,
    text_style: TypeStyle,
    text_col: Color,
    max_lines: u32,
    selected: bool,
}

fn paint_icon_label_row<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, row: IconLabelRow<'_>,
) -> (Rect, Rect) {
    paint_selectable_card(ctx, theme, row.rect, theme.metrics.radius.control, row.selected, row.border_w);
    let icon_r = place(row.rect, Span::start(row.icon_x, row.icon_sz), Span::Center { size: row.icon_sz });
    let text_r = place(row.rect, row.text_x, row.text_y);
    ctx.declare(icon_r).icon(row.icon, row.icon_tint, None).finish();
    paint_text_styled(
        ctx, text_r, row.label, row.text_style, row.text_col, TextAlign::Start, Some(row.max_lines),
    );
    (icon_r, text_r)
}

pub fn paint_brush_group_chip<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect,
    icon: &'static str, label: &str, selected: bool,
) -> (Rect, Rect) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let lh = m.typography.body.line_height;
    paint_icon_label_row(ctx, theme, IconLabelRow {
        rect, border_w: m.border.selected, icon_x: m.spacing.md, icon_sz: m.icon.sm, icon,
        icon_tint: if selected { c.accent } else { c.secondary_text },
        text_x: Span::Fill { before: 24.0, after: 4.0, min: 8.0 }, text_y: Span::Center { size: lh },
        label, text_style: theme.body_type(m.typography.caption.size, lh),
        text_col: if selected { c.accent } else { c.text }, max_lines: 1, selected,
    })
}

pub fn paint_brush_subtool_row<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect,
    icon: &'static str, label: &str, selected: bool, enabled: bool,
) -> (Rect, Rect) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let res = paint_icon_label_row(ctx, theme, IconLabelRow {
        rect, border_w: m.border.emphasis, icon_x: m.spacing.lg, icon_sz: m.icon.lg, icon,
        icon_tint: if selected { c.accent } else { c.text },
        text_x: LIST_TEXT_SPAN, text_y: Span::start(m.spacing.md, m.typography.label.line_height),
        label, text_style: label_style(theme, selected),
        text_col: if enabled { c.text } else { c.secondary_text }, max_lines: 1, selected,
    });
    let stroke_bar = place(
        rect,
        Span::Fill { before: 32.0, after: 12.0, min: 16.0 },
        Span::start(26.0, m.brush_stroke_bar_height),
    );
    let bar_fill = if selected { c.accent } else { c.secondary_text }.with_alpha(0.32);
    ctx.declare(stroke_bar).radius(m.radius.sm).fill(bar_fill).finish();
    res
}

pub fn paint_tool_set_row<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect,
    icon: &'static str, label: &str, selected: bool, max_lines: u32,
) -> (Rect, Rect) {
    let (m, c) = (&theme.metrics, &theme.palette);
    paint_icon_label_row(ctx, theme, IconLabelRow {
        rect, border_w: m.border.emphasis, icon_x: m.spacing.lg, icon_sz: m.icon.lg, icon,
        icon_tint: if selected { c.accent } else { c.text },
        text_x: LIST_TEXT_SPAN, text_y: Span::Center { size: m.typography.label.line_height },
        label, text_style: label_style(theme, selected), text_col: c.text, max_lines, selected,
    })
}

pub fn paint_filter_type_row<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect,
    icon: &'static str, label: &str, selected: bool,
) -> (Rect, Rect) {
    let (m, c) = (&theme.metrics, &theme.palette);
    paint_icon_label_row(ctx, theme, IconLabelRow {
        rect, border_w: m.border.selected, icon_x: m.spacing.xl, icon_sz: m.icon.md, icon,
        icon_tint: if selected { c.accent } else { c.text },
        text_x: LIST_TEXT_SPAN, text_y: Span::Center { size: m.typography.label.line_height },
        label, text_style: label_style(theme, false), text_col: c.text, max_lines: 1, selected,
    })
}

pub fn paint_adjustment_row<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, icon: &'static str, label: &str,
) -> (Rect, Rect, Rect) {
    let (m, c) = (&theme.metrics, &theme.palette);
    ctx.declare(rect).radius(m.radius.control).fill(c.control_fill).finish();
    let prev_r = place(
        rect,
        Span::Fill { before: m.spacing.sm, after: m.spacing.lg - m.spacing.sm, min: 12.0 },
        Span::start(m.spacing.sm, m.adjustment_preview_height),
    );
    ctx.declare(prev_r)
        .radius(m.radius.input).fill(c.accent.with_alpha(0.18))
        .border(Border::new(c.border, m.border.thin)).finish();
    let icon_r = place(
        rect, Span::start(m.spacing.lg, m.icon.sm), Span::End { inset: 20.0 - m.icon.sm, size: m.icon.sm },
    );
    ctx.declare(icon_r).icon(icon, c.text, None).finish();
    let lh = m.typography.label.line_height;
    let text_r = place(
        rect, Span::Fill { before: 26.0, after: 8.0, min: 16.0 }, Span::End { inset: 21.0 - lh, size: lh },
    );
    paint_text(ctx, theme, text_r, label, TextRole::Body, TextAlign::Start);
    (prev_r, icon_r, text_r)
}

pub struct SegmentChipSpec<'a> {
    pub rect: Rect,
    pub radius: f32,
    pub icon: Option<&'static str>,
    pub label: &'a str,
    pub selected: bool,
    pub compact_font: bool,
}

pub fn paint_segment_chip<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, spec: SegmentChipSpec<'_>,
) -> (Option<Rect>, Option<Rect>) {
    let (m, c) = (&theme.metrics, &theme.palette);
    paint_tile_bg(ctx, theme, spec.rect, spec.radius, spec.selected);
    let fg = if spec.selected { c.accent_fg } else { c.text };
    if let Some(icon_name) = spec.icon {
        let isz = m.icon.sm.min(spec.rect.width - m.spacing.sm).max(m.icon.xs);
        let ir = centered_square(spec.rect, isz);
        ctx.declare(ir).icon(icon_name, fg, None).finish();
        (Some(ir), None)
    } else {
        let (before, after, top, size) = if spec.compact_font {
            (m.spacing.xs, m.spacing.sm - m.spacing.xs, m.spacing.pad_compact, m.typography.xs.size)
        } else {
            (m.spacing.sm, m.spacing.lg - m.spacing.sm, m.spacing.sm, m.typography.sm.size)
        };
        let lh = m.typography.sm.line_height;
        let tr = place(spec.rect, Span::Fill { before, after, min: 6.0 }, Span::start(top, lh));
        paint_text_styled(ctx, tr, spec.label, theme.body_type(size, lh), fg, TextAlign::Center, Some(1));
        (None, Some(tr))
    }
}

pub fn paint_check_row<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect,
    label: &str, selected: bool, enabled: bool,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    paint_selectable_card(ctx, theme, rect, m.radius.md, selected, m.border.standard);
    let lh = m.typography.label.line_height;
    let tr = place(
        rect,
        Span::Fill { before: m.spacing.lg, after: 16.0 - m.spacing.lg, min: 8.0 },
        Span::start(m.spacing.pad_compact, lh),
    );
    let style = theme.body_type(m.typography.body.size, lh);
    let col = if enabled { c.text } else { c.secondary_text };
    paint_text_styled(ctx, tr, label, style, col, TextAlign::Start, Some(1));
}

pub fn paint_gradient_bar<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect,
    radii: Radii, gradient: &GradientDefinition, selected_stop: Option<usize>,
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
        rect, radii, stops: &stops, interpolation, checker_cell: TRANSPARENCY_CHECKER_CELL,
        transform: ctx.transform, clip: ctx.clip, effect: ctx.effect,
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
