use ctk::{
    Border, Button, IconButton, Interaction, MenuButton, MenuButtonLayout, PaintCtx, Separator,
    SliderCatalog, Span, TypeStyle, place,
};
use ctk_scene::{Color, FillStyle, Radii, Rect, ShapeKind, TextAlign, TextTruncate, TransformId};
use layer_core::color::RgbSpace;
use layer_core::{ColorMixSpace, GradientDefinition};
use layer_ui::{
    Edge, PANEL_CONTROL_METRICS, TOOL_PREVIEW_METRICS, TOOLBAR_DIVIDER_INSET,
    TRANSPARENCY_CHECKER_CELL,
};

use crate::color_shaders::{
    GradientBarDraw, GradientBarStop, GradientInterpolation, gradient_bar_cmd,
};
use crate::theme::{CapyButton, CapyMenuButton, CapySeparator, CapySlider, CapyTheme, bounds_to_rect};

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

pub fn drawer_origin_radii(radius: f32, edge: Edge) -> Radii {
    match edge {
        Edge::Right => Radii::new(radius, 0.0, 0.0, radius),
        Edge::Left => Radii::new(0.0, radius, radius, 0.0),
        Edge::Bottom => Radii::new(radius, radius, 0.0, 0.0),
        Edge::Top => Radii::new(0.0, 0.0, radius, radius),
    }
}

fn paint_tile_surface<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    radius: f32,
    state: Interaction,
    drawer_edge: Option<Edge>,
) {
    if let Some(edge) = drawer_edge && !state.contains(Interaction::SELECTED) {
        let fill = theme.state_tint(theme.palette.open_tile_glass, state, 0.08, 0.16);
        let radii = drawer_origin_radii(radius.min(rect.width.min(rect.height) * 0.5), edge);
        ctx.declare(rect)
            .radii(radii)
            .fill(fill)
            .border(theme.high_contrast_border())
            .finish();
        return;
    }
    paint_tile_bg(ctx, theme, rect, radius, state);
}

pub struct ToolbarTileSpec {
    pub rect: Rect,
    pub radius: f32,
    pub icon: &'static str,
    pub icon_size: f32,
    pub state: Interaction,
    pub has_variants: bool,
}

pub struct ToolbarTileStyledSpec<'a> {
    pub rect: Rect,
    pub radius: f32,
    pub icon: &'static str,
    pub icon_size: f32,
    pub state: Interaction,
    pub has_variants: bool,
    pub drawer_edge: Option<Edge>,
    pub label: Option<&'a str>,
    pub label_lines: u32,
    pub label_bold: bool,
}

pub fn paint_toolbar_tile_styled<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    spec: ToolbarTileStyledSpec<'_>,
) -> (Rect, Option<Rect>, Option<Rect>) {
    let (m, c) = (&theme.metrics, &theme.palette);
    paint_tile_surface(ctx, theme, spec.rect, spec.radius, spec.state, spec.drawer_edge);
    let disabled = spec.state.contains(Interaction::DISABLED);
    let tint = if disabled { c.text.with_alpha(0.45) } else { c.text };
    let isz = spec
        .icon_size
        .min(spec.rect.width - m.spacing.lg)
        .min(spec.rect.height - m.spacing.lg)
        .max(m.icon.xs);
    let (icon_rect, label_rect) = if let Some(label) = spec.label && spec.label_lines > 0 {
        let pad = m.spacing.lg;
        let icon_r = Rect::new(
            spec.rect.x + pad,
            spec.rect.y + (spec.rect.height - isz) * 0.5,
            isz,
            isz,
        );
        let style = if spec.label_bold { m.typography.header } else { m.typography.body };
        let text_h = (style.line_height * spec.label_lines as f32).min(spec.rect.height - m.spacing.sm);
        let tx = icon_r.max_x() + m.spacing.md;
        let text_r = Rect::new(
            tx,
            spec.rect.y + (spec.rect.height - text_h) * 0.5,
            (spec.rect.max_x() - tx - pad).max(8.0),
            text_h,
        );
        ctx.declare(icon_r).icon(spec.icon, tint, None).finish();
        paint_text_styled(
            ctx,
            text_r,
            label,
            style,
            tint,
            TextAlign::Start,
            Some(spec.label_lines),
        );
        (icon_r, Some(text_r))
    } else {
        let icon_r = centered_square(spec.rect, isz);
        ctx.declare(icon_r).icon(spec.icon, tint, None).finish();
        (icon_r, None)
    };
    let badge_rect = spec.has_variants.then(|| {
        let tri = m.icon_variant_badge.min(spec.rect.width * 0.35).min(spec.rect.height * 0.35);
        let tri_r = Rect::new(
            spec.rect.max_x() - tri - m.spacing.xs,
            spec.rect.max_y() - tri - m.spacing.xs,
            tri,
            tri,
        );
        let badge_tint = if disabled {
            c.secondary_text.with_alpha(0.35)
        } else {
            c.secondary_text.with_alpha(0.75)
        };
        ctx.declare(tri_r).icon("layer-tool-group-symbolic", badge_tint, None).finish();
        tri_r
    });
    (icon_rect, badge_rect, label_rect)
}

pub fn paint_toolbar_tile<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    spec: ToolbarTileSpec,
) -> (Rect, Option<Rect>) {
    let (icon_r, badge_r, _) = paint_toolbar_tile_styled(
        ctx,
        theme,
        ToolbarTileStyledSpec {
            rect: spec.rect,
            radius: spec.radius,
            icon: spec.icon,
            icon_size: spec.icon_size,
            state: spec.state,
            has_variants: spec.has_variants,
            drawer_edge: None,
            label: None,
            label_lines: 0,
            label_bold: false,
        },
    );
    (icon_r, badge_r)
}

pub struct ToolbarColorPairSpec {
    pub rect: Rect,
    pub radius: f32,
    pub icon_size: f32,
    pub state: Interaction,
    pub drawer_edge: Option<Edge>,
    pub foreground: [f32; 4],
    pub background: [f32; 4],
    pub background_active: bool,
}

pub fn paint_toolbar_color_pair<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    spec: ToolbarColorPairSpec,
) -> Rect {
    let (m, c) = (&theme.metrics, &theme.palette);
    paint_tile_surface(ctx, theme, spec.rect, spec.radius, spec.state, spec.drawer_edge);
    let max_span = (spec.rect.width.min(spec.rect.height) - m.spacing.sm).max(12.0);
    let side = spec.icon_size.min(max_span).max(12.0);
    let scale = side / 16.0;
    let ox = spec.rect.x + (spec.rect.width - side) * 0.5;
    let oy = spec.rect.y + (spec.rect.height - side) * 0.5;
    let circles = [
        ([6.75, 6.75], 6.0_f32, spec.foreground),
        ([11.0, 11.0], 4.25_f32, spec.background),
    ];
    let order = if spec.background_active { [0usize, 1] } else { [1, 0] };
    let border = Border::new(c.text.with_alpha(0.6), m.border.standard);
    let checker =
        FillStyle::checker(TRANSPARENCY_CHECKER_CELL * 0.5, c.checker_light.0, c.checker_dark.0);
    for idx in order {
        let ([cx, cy], r_base, rgba) = circles[idx];
        let r = r_base * scale;
        let cr = Rect::new(ox + cx * scale - r, oy + cy * scale - r, r * 2.0, r * 2.0);
        ctx.declare(cr)
            .shape(ShapeKind::Circle)
            .radius(r)
            .fill_style(checker)
            .finish();
        ctx.declare(cr)
            .shape(ShapeKind::Circle)
            .radius(r)
            .fill(Color(rgba))
            .border(border)
            .finish();
    }
    Rect::new(ox, oy, side, side)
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
    let s = theme.metrics.spacing.separator;
    let inset = TOOLBAR_DIVIDER_INSET;
    let div = if vertical_bar {
        Rect::new(
            rect.x + inset,
            rect.y + rect.height * 0.5 - 0.5,
            (rect.width - inset * 2.0).max(4.0),
            s,
        )
    } else {
        Rect::new(
            rect.x + rect.width * 0.5 - 0.5,
            rect.y + inset,
            s,
            (rect.height - inset * 2.0).max(4.0),
        )
    };
    Separator { class: CapySeparator::Divider, rect: div }.paint(ctx, theme);
}

pub fn paint_toolbar_option_compact_number<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon: &'static str,
    value_text: &str,
    state: Interaction,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    Button::new(CapyButton::Tile, rect).state(state).paint(ctx, theme);
    let disabled = state.contains(Interaction::DISABLED);
    let fg = if disabled { c.text.with_alpha(0.45) } else { c.text };
    let isz = m.icon.sm.min(rect.width - 4.0);
    let icon_r = Rect::new(rect.x + (rect.width - isz) * 0.5, rect.y + 3.0, isz, isz);
    ctx.declare(icon_r).icon(icon, fg, None).finish();
    let lh = m.typography.xs.line_height;
    let text_r = Rect::new(rect.x + 2.0, rect.max_y() - lh - 2.0, (rect.width - 4.0).max(8.0), lh);
    ctx.declare(text_r)
        .text(value_text, m.typography.xs, fg, TextAlign::Center)
        .text_tabular_nums(true)
        .max_lines(Some(1))
        .finish();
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

pub const BRUSH_SETTING_DOT_SIZE: f32 = 6.0;
pub const UNAVAILABLE_TOOL_ALPHA: f32 = 0.30;

pub fn paint_brush_group_chip<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon: &'static str,
    label: &str,
    state: Interaction,
) -> (Rect, Rect) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let disabled = state.contains(Interaction::DISABLED);
    let fg = if disabled { c.text.with_alpha(0.45) } else { c.text };
    let lh = m.typography.body.line_height;
    paint_icon_label_row(
        ctx,
        theme,
        IconLabelRow {
            rect,
            icon_x: m.spacing.md,
            icon_sz: m.icon.md,
            icon,
            icon_tint: fg,
            text_x: Span::Fill { before: m.spacing.md + m.icon.md + m.spacing.sm, after: m.spacing.sm, min: 8.0 },
            text_y: Span::Center { size: lh },
            label,
            text_style: m.typography.body,
            text_col: fg,
            align: TextAlign::Start,
            max_lines: 1,
            state,
        },
    )
}

pub struct BrushPreviewRowSpec<'a> {
    pub rect: Rect,
    pub icon: &'static str,
    pub label: &'a str,
    pub swatch: Option<(u64, u32, u32)>,
    pub changed: bool,
    pub unavailable: bool,
    pub state: Interaction,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushPreviewRowLayout {
    pub preview_rect: Rect,
    pub icon_rect: Rect,
    pub label_rect: Rect,
    pub dot_rect: Option<Rect>,
}

pub fn paint_brush_preview_row<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    spec: BrushPreviewRowSpec<'_>,
) -> BrushPreviewRowLayout {
    let (m, c) = (&theme.metrics, &theme.palette);
    let selected = spec.state.contains(Interaction::SELECTED);
    let disabled = spec.state.contains(Interaction::DISABLED);
    let base_fill = if selected { c.selection } else { Color::TRANSPARENT };
    let row_fill = theme.state_tint(base_fill, spec.state, 0.08, 0.16);
    if row_fill.0[3] > 0.0 || theme.high_contrast {
        ctx.declare(spec.rect)
            .radius(m.radius.control)
            .fill(row_fill)
            .border(theme.high_contrast_border())
            .finish();
    }
    let content_alpha = if disabled {
        0.45
    } else if spec.unavailable {
        UNAVAILABLE_TOOL_ALPHA
    } else {
        1.0
    };
    let fg = c.text.with_alpha(content_alpha);
    let pad_x = m.spacing.md;
    let inner_w = (spec.rect.width - pad_x * 2.0).max(16.0);
    let [preview_b, caption_b] =
        TOOL_PREVIEW_METRICS.layout(inner_w, spec.rect.height, PANEL_CONTROL_METRICS.control_height);
    let preview_rect = bounds_to_rect(preview_b).translate(spec.rect.x + pad_x, spec.rect.y);
    let caption_rect = bounds_to_rect(caption_b).translate(spec.rect.x + pad_x, spec.rect.y);

    if let Some((tex, _, _)) = spec.swatch {
        ctx.declare(preview_rect)
            .image(tex, [0.0, 0.0, 1.0, 1.0], fg)
            .finish();
    } else {
        let bar_h = m.brush_stroke_bar_height.min(preview_rect.height * 0.25).max(3.0);
        let bar_r = Rect::new(
            preview_rect.x + m.spacing.lg,
            preview_rect.y + (preview_rect.height - bar_h) * 0.5,
            (preview_rect.width - m.spacing.lg * 2.0).max(12.0),
            bar_h,
        );
        ctx.declare(bar_r)
            .radius(bar_h * 0.5)
            .fill(c.text.with_alpha(0.16 * content_alpha))
            .finish();
    }

    let row_base = if selected { c.selection } else { c.panel_opaque };
    let caption_bg = row_base.with_alpha(TOOL_PREVIEW_METRICS.caption_opacity);
    let cap_h = caption_rect.height;
    let icon_pill = Rect::new(caption_rect.x, caption_rect.y, cap_h.min(caption_rect.width), cap_h);
    ctx.declare(icon_pill).radius(m.radius.control).fill(caption_bg).finish();
    let icon_sz = m.icon.md.min(icon_pill.width - 4.0).max(10.0);
    let icon_rect = centered_square(icon_pill, icon_sz);
    ctx.declare(icon_rect).icon(spec.icon, fg, None).finish();

    let dot_reserve = if spec.changed { BRUSH_SETTING_DOT_SIZE + m.spacing.sm } else { 0.0 };
    let max_name_w = (caption_rect.width - icon_pill.width - m.spacing.sm - dot_reserve).max(20.0);
    let measured_w = ctx.measure_text(spec.label, m.typography.header, None).width;
    let name_pill_w = (measured_w + pad_x * 2.0).min(max_name_w).max(20.0_f32.min(max_name_w));
    let name_pill = Rect::new(
        caption_rect.max_x() - name_pill_w,
        caption_rect.y,
        name_pill_w,
        cap_h,
    );
    ctx.declare(name_pill).radius(m.radius.control).fill(caption_bg).finish();
    let lh = m.typography.header.line_height.min(cap_h);
    let label_rect = Rect::new(
        name_pill.x + pad_x,
        name_pill.y + (cap_h - lh) * 0.5,
        (name_pill.width - pad_x * 2.0).max(8.0),
        lh,
    );
    paint_text_styled(ctx, label_rect, spec.label, m.typography.header, fg, TextAlign::End, Some(1));

    let dot_rect = spec.changed.then(|| {
        let dr = Rect::new(
            (name_pill.x - m.spacing.sm - BRUSH_SETTING_DOT_SIZE).max(icon_pill.max_x() + 2.0),
            caption_rect.y + (cap_h - BRUSH_SETTING_DOT_SIZE) * 0.5,
            BRUSH_SETTING_DOT_SIZE,
            BRUSH_SETTING_DOT_SIZE,
        );
        ctx.declare(dr)
            .shape(ShapeKind::Circle)
            .radius(BRUSH_SETTING_DOT_SIZE * 0.5)
            .fill(c.accent)
            .finish();
        dr
    });

    BrushPreviewRowLayout { preview_rect, icon_rect, label_rect, dot_rect }
}

pub fn paint_brush_subtool_row<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon: &'static str,
    label: &str,
    state: Interaction,
) -> (Rect, Rect) {
    let layout = paint_brush_preview_row(
        ctx,
        theme,
        BrushPreviewRowSpec {
            rect,
            icon,
            label,
            swatch: None,
            changed: false,
            unavailable: false,
            state,
        },
    );
    (layout.icon_rect, layout.label_rect)
}

#[allow(clippy::too_many_arguments)]
pub fn paint_tool_set_row_styled<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon: &'static str,
    label: &str,
    state: Interaction,
    max_lines: u32,
    unavailable: bool,
    changed: bool,
) -> (Rect, Rect) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let disabled = state.contains(Interaction::DISABLED);
    let alpha = if disabled {
        0.45
    } else if unavailable {
        UNAVAILABLE_TOOL_ALPHA
    } else {
        1.0
    };
    let fg = c.text.with_alpha(alpha);
    let dot_pad = if changed { BRUSH_SETTING_DOT_SIZE + m.spacing.lg } else { 0.0 };
    let res = paint_icon_label_row(
        ctx,
        theme,
        IconLabelRow {
            rect,
            icon_x: m.spacing.lg,
            icon_sz: m.icon.lg,
            icon,
            icon_tint: fg,
            text_x: Span::Fill { before: 32.0, after: 8.0 + dot_pad, min: 16.0 },
            text_y: Span::Center { size: m.typography.header.line_height },
            label,
            text_style: m.typography.header,
            text_col: fg,
            align: TextAlign::Start,
            max_lines,
            state,
        },
    );
    if changed {
        let dot = Rect::new(
            rect.max_x() - m.spacing.lg - BRUSH_SETTING_DOT_SIZE,
            rect.y + (rect.height - BRUSH_SETTING_DOT_SIZE) * 0.5,
            BRUSH_SETTING_DOT_SIZE,
            BRUSH_SETTING_DOT_SIZE,
        );
        ctx.declare(dot)
            .shape(ShapeKind::Circle)
            .radius(BRUSH_SETTING_DOT_SIZE * 0.5)
            .fill(c.accent)
            .finish();
    }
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
    paint_tool_set_row_styled(ctx, theme, rect, icon, label, state, max_lines, false, false)
}

#[allow(clippy::too_many_arguments)]
pub fn paint_tool_action_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon: Option<&'static str>,
    label: &str,
    bold: bool,
    changed_dot: bool,
    state: Interaction,
) -> Rect {
    let (m, c) = (&theme.metrics, &theme.palette);
    let disabled = state.contains(Interaction::DISABLED);
    let base = if state.contains(Interaction::SELECTED) { c.selection } else { c.text_input_fill };
    let fill = if disabled {
        base.with_alpha(0.45)
    } else {
        theme.state_tint(base, state, 0.08, 0.16)
    };
    ctx.declare(rect)
        .radius(m.radius.control)
        .fill(fill)
        .border(theme.high_contrast_border())
        .finish();
    let fg = if disabled { c.text.with_alpha(0.45) } else { c.text };
    let style = if bold { m.typography.header } else { m.typography.body };
    let text_w = ctx.measure_text(label, style, None).width;
    let icon_w = icon.map_or(0.0, |_| m.icon.md + m.spacing.md);
    let dot_w = if changed_dot { BRUSH_SETTING_DOT_SIZE + m.spacing.md } else { 0.0 };
    let total_w = (icon_w + text_w + dot_w).min(rect.width - m.spacing.lg * 2.0).max(8.0);
    let mut x = rect.x + (rect.width - total_w) * 0.5;
    if let Some(name) = icon {
        let ir = Rect::new(x, rect.y + (rect.height - m.icon.md) * 0.5, m.icon.md, m.icon.md);
        ctx.declare(ir).icon(name, fg, None).finish();
        x += m.icon.md + m.spacing.md;
    }
    let avail_text_w = (rect.max_x() - m.spacing.lg - dot_w - x).max(8.0);
    let tr = Rect::new(x, rect.y + (rect.height - style.line_height) * 0.5, avail_text_w.min(text_w + 2.0), style.line_height);
    paint_text_styled(ctx, tr, label, style, fg, TextAlign::Start, Some(1));
    if changed_dot {
        let dr = Rect::new(
            (tr.max_x() + m.spacing.md).min(rect.max_x() - m.spacing.md - BRUSH_SETTING_DOT_SIZE),
            rect.y + (rect.height - BRUSH_SETTING_DOT_SIZE) * 0.5,
            BRUSH_SETTING_DOT_SIZE,
            BRUSH_SETTING_DOT_SIZE,
        );
        ctx.declare(dr)
            .shape(ShapeKind::Circle)
            .radius(BRUSH_SETTING_DOT_SIZE * 0.5)
            .fill(c.accent)
            .finish();
    }
    tr
}

pub fn paint_choice_grid_cell<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon: &'static str,
    label: &str,
    state: Interaction,
) -> (Option<Rect>, Option<Rect>) {
    let (m, c) = (&theme.metrics, &theme.palette);
    Button::new(CapyButton::Tile, rect).state(state).paint(ctx, theme);
    let fg = if state.contains(Interaction::DISABLED) { c.text.with_alpha(0.45) } else { c.text };
    if !icon.is_empty() {
        let isz = m.icon.md.min(rect.width - 4.0).min(rect.height - 4.0).max(10.0);
        let ir = centered_square(rect, isz);
        ctx.declare(ir).icon(icon, fg, None).finish();
        (Some(ir), None)
    } else {
        let lh = m.typography.caption.line_height;
        let tr = Rect::new(rect.x + 2.0, rect.y + (rect.height - lh) * 0.5, (rect.width - 4.0).max(6.0), lh);
        paint_text_styled(ctx, tr, label, m.typography.caption, fg, TextAlign::Center, Some(1));
        (None, Some(tr))
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use ctk::{Component, Components, SceneAssembly};
    use ctk_scene::{DrawCmd, TransformTree};

    struct PaintProbe<F>(Option<F>);
    impl<F: FnOnce(&mut PaintCtx<'_, (), u8>)> Component for PaintProbe<F> {
        type Key = u8;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        type Target = ();
        type Msg = ();
        fn key(&self) -> u8 { 0 }
        fn fingerprint(&self, _: &()) -> u64 { 1 }
        fn build(&mut self, _: &(), out: &mut PaintCtx<'_, (), u8>) {
            if let Some(f) = self.0.take() {
                f(out);
            }
        }
    }

    fn capture<R>(size: [f32; 2], f: impl FnOnce(&mut PaintCtx<'_, (), u8>) -> R) -> (R, Vec<DrawCmd>) {
        let mut out = None;
        let mut comps = Components::new();
        comps.push(PaintProbe(Some(|ctx: &mut PaintCtx<'_, (), u8>| {
            out = Some(f(ctx));
        })));
        let mut assembly = SceneAssembly::new(TransformTree::new(), size, 1.0, 0.0);
        let mut target = assembly.splice_target();
        comps.build_scene(&(), size, 1.0, &mut target);
        (out.unwrap(), assembly.list.commands)
    }

    #[test]
    fn toolbar_color_pair_renders_overlapping_circles_and_flips_z_order() {
        let theme = CapyTheme::dark_default();
        let fg = [1.0, 0.0, 0.0, 1.0];
        let bg = [0.0, 0.0, 1.0, 1.0];

        let paint_pair = |background_active: bool| {
            capture([100.0, 100.0], |ctx| {
                paint_toolbar_color_pair(
                    ctx,
                    &theme,
                    ToolbarColorPairSpec {
                        rect: Rect::new(4.0, 4.0, 36.0, 36.0),
                        radius: 18.0,
                        icon_size: 20.0,
                        state: Interaction::default(),
                        drawer_edge: None,
                        foreground: fg,
                        background: bg,
                        background_active,
                    },
                )
            })
            .1
        };

        let fg_front = paint_pair(false);
        let bg_front = paint_pair(true);
        let fills_of = |cmds: &[DrawCmd]| -> Vec<[f32; 4]> {
            cmds.iter()
                .filter_map(|c| match c {
                    DrawCmd::QuadSdf { fill, shape: ShapeKind::Circle, .. } => Some(*fill),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(fills_of(&fg_front), vec![bg, fg]);
        assert_eq!(fills_of(&bg_front), vec![fg, bg]);
        assert_eq!(
            fg_front.iter().filter(|c| matches!(c, DrawCmd::FillQuad(_))).count(),
            2,
        );
    }

    #[test]
    fn brush_preview_row_paints_swatch_texture_caption_and_changed_dot_without_border() {
        let theme = CapyTheme::dark_default();
        let (layout, cmds) = capture([300.0, 100.0], |ctx| {
            paint_brush_preview_row(
                ctx,
                &theme,
                BrushPreviewRowSpec {
                    rect: Rect::new(0.0, 0.0, 226.0, 54.0),
                    icon: "brush",
                    label: "Ink Pen",
                    swatch: Some((9001, 400, 80)),
                    changed: true,
                    unavailable: false,
                    state: Interaction::SELECTED,
                },
            )
        });
        assert_eq!(layout.preview_rect.height, 40.0);
        assert_eq!(layout.dot_rect.unwrap().width, BRUSH_SETTING_DOT_SIZE);
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::Image { texture_id: 9001, .. })));
        let row_bg = cmds.iter().find_map(|c| match c {
            DrawCmd::QuadSdf { rect, border_width, .. } if rect.height == 54.0 => Some(*border_width),
            _ => None,
        });
        assert_eq!(row_bg, Some(0.0));
    }

    #[test]
    fn toolbar_tile_drawer_open_labeled_disabled_divider_and_action_dot_match_gtk() {
        let theme = CapyTheme::dark_default();
        let (_, tile_cmds) = capture([200.0, 100.0], |ctx| {
            paint_toolbar_tile_styled(
                ctx,
                &theme,
                ToolbarTileStyledSpec {
                    rect: Rect::new(0.0, 0.0, 108.0, 54.0),
                    radius: 27.0,
                    icon: "brush",
                    icon_size: 20.0,
                    state: Interaction::DISABLED,
                    has_variants: true,
                    drawer_edge: Some(Edge::Right),
                    label: Some("Brush"),
                    label_lines: 1,
                    label_bold: true,
                },
            )
        });
        assert!(tile_cmds.iter().any(|c| matches!(
            c,
            DrawCmd::QuadSdf { radii, .. } if radii.0[1] == 0.0 && radii.0[2] == 0.0 && radii.0[0] > 0.0
        )));
        assert!(tile_cmds.iter().any(|c| matches!(
            c,
            DrawCmd::Icon { tint, .. } if (tint[3] - 0.45).abs() < 1e-3
        )));
        assert!(tile_cmds.iter().any(|c| matches!(c, DrawCmd::TextRun(_))));

        let (_, div_cmds) = capture([60.0, 60.0], |ctx| {
            paint_toolbar_divider(ctx, &theme, Rect::new(0.0, 0.0, 36.0, 10.0), true);
        });
        assert!(div_cmds.iter().any(|c| matches!(
            c,
            DrawCmd::QuadSdf { rect, .. } if (rect.x - TOOLBAR_DIVIDER_INSET).abs() < 1e-3
                && (rect.width - (36.0 - TOOLBAR_DIVIDER_INSET * 2.0)).abs() < 1e-3
        )));

        let (_, btn_cmds) = capture([240.0, 60.0], |ctx| {
            paint_tool_action_button(
                ctx,
                &theme,
                Rect::new(0.0, 0.0, 200.0, 28.0),
                Some("brush"),
                "Brush Settings",
                true,
                true,
                Interaction::default(),
            )
        });
        assert!(btn_cmds.iter().any(|c| matches!(
            c,
            DrawCmd::QuadSdf { rect, shape: ShapeKind::Circle, .. } if rect.width == BRUSH_SETTING_DOT_SIZE
        )));
    }
}
