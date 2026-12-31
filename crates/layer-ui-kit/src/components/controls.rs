use ctk::{
    Button, ButtonCatalog, Checkbox, Grid, Interaction, MenuButton, MenuButtonLayout, OverflowCell, OverflowRows,
    PaintCtx, SegmentedControl, SegmentedItem, Separator, SliderCatalog, Span, Splitter, TypeStyle,
    hash_key, place, with_shared_measurer,
};
use ctk_scene::{
    Color, Edges, Radii, Rect, ShapeKind, TextAlign, TextMeasureRequest, TextStyle,
    TextTruncate, TransformId,
};
use layer_core::color::RgbSpace;
use layer_core::{ColorMixSpace, GradientDefinition};
use layer_ui::{
    Axis, CommandId, CommandState, Localizer, PANEL_CONTROL_METRICS, Panel, PropertyControl,
    TOOL_PREVIEW_METRICS, TOOLBAR_DIVIDER_INSET, TRANSPARENCY_CHECKER_CELL,
    ToolActionRow, ToolOption, ToolOptionsStyle, ToolSetItem, ToolSetPresentation, ToolSetting,
    ToolPanelChoice, ToolPanelCommand, ToolPanelEntry, ToolPanelRow, ToolbarControl,
    tool_set_columns,
};

use crate::color_shaders::{
    GradientBarDraw, GradientBarStop, GradientInterpolation, gradient_bar_cmd,
};
use crate::components::brush_library::fitting_place;
use crate::components::number_row::RANGE_ROW_HEIGHT;
use crate::metrics::{brushes as bm, tool_settings as tsm, toolbar as tbm};
use crate::theme::{
    CapyButton, CapyCheckbox, CapyMenuButton, CapyMetrics, CapySeparator, CapySlider,
    CapyTheme, bounds_to_rect,
};

pub fn paint_separator<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, class: CapySeparator) {
    Separator { class, rect }.paint(ctx, theme);
}

pub const SCROLL_TOP_FADE_ZONE: f32 = 20.0;
const SCROLL_TOP_FADE_RAMP: f32 = 12.0;
const SCROLL_TOP_FADE_MAX_ROW: f32 = 84.0;

pub fn scroll_top_fade_opacity(row: Rect, viewport: Rect, offset_y: f32) -> f32 {
    if offset_y <= 0.0 || row.height <= 0.0 {
        return 1.0;
    }
    let scroll_factor = (offset_y / SCROLL_TOP_FADE_RAMP).clamp(0.0, 1.0);
    let vis_bottom = row.max_y() - offset_y;
    let span = row.height.min(SCROLL_TOP_FADE_MAX_ROW) + SCROLL_TOP_FADE_ZONE;
    let t = ((vis_bottom - viewport.y) / span).clamp(0.0, 1.0);
    1.0 - scroll_factor * (1.0 - t)
}

pub fn with_scroll_top_fade<T, O, R>(
    ctx: &mut PaintCtx<'_, T, O>,
    row: Rect,
    viewport: Rect,
    offset_y: f32,
    f: impl FnOnce(&mut PaintCtx<'_, T, O>) -> R,
) -> R {
    let opacity = scroll_top_fade_opacity(row, viewport, offset_y);
    if opacity >= 0.999 {
        f(ctx)
    } else {
        ctx.with_opacity(opacity, f)
    }
}

#[allow(clippy::too_many_arguments)]
pub fn paint_panel_menu<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, class: CapyMenuButton, rect: Rect,
    icon: Option<&'static str>, label: &str, state: Interaction, mut record: impl FnMut(super::ElementKind, Rect, Option<&str>),
) -> MenuButtonLayout {
    use super::ElementKind;
    let layout = MenuButton { class, rect, icon, label, state }.paint(ctx, theme);
    if let (Some(icon), Some(bounds)) = (icon, layout.icon_rect) { record(ElementKind::Icon, bounds, Some(icon)); }
    record(ElementKind::MenuButton, rect, Some(label));
    record(ElementKind::TextRun, layout.text_rect, Some(label));
    if !layout.chevron_rect.is_empty() { record(ElementKind::Icon, layout.chevron_rect, Some(layout.chevron_icon)); }
    layout
}

pub struct PanelSliderDraw<'a> {
    pub label: &'a str,
    pub readout: &'a str,
    pub on_screen: bool,
    pub fill: f32,
    pub rect: Rect,
    pub state: Interaction,
}
impl PanelSliderDraw<'_> {
    pub fn paint<T, O, K: Eq + std::hash::Hash>(self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, pool: &ctk::StableTransformPool<K>, key: K,
        mut record: impl FnMut(super::ElementKind, Rect, Option<&str>)) -> (ctk::LabeledSliderLayout, TransformId) {
        use super::ElementKind as E;
        let Self { label, readout, on_screen, fill, rect, state } = self;
        let class = CapySlider::Labeled;
        let style = theme.slider_style(class, ctx.tone, state);
        let layout = ctk::LabeledSlider::<CapySlider>::layout(rect, &style);
        let thumb = ctx.slider_thumb(pool, key, layout.track_rect, false, fill);
        let text = if on_screen { "" } else { readout };
        ctk::LabeledSlider { class, label, readout: text, fill, rect, thumb_transform: thumb, state }.paint_layout(ctx, layout, &style);
        if on_screen {
            let line = Span::Center { size: style.readout_text.line_height.min(layout.readout_rect.height) };
            let unit = super::number_row::on_screen_unit(ctx, style.readout_text, readout);
            super::number_row::paint_on_screen_readout(ctx, place(layout.readout_rect, Span::inset(ctk::READOUT_PAD_X, 4.0), line), readout, unit, style.readout_text, style.readout_color);
        }
        record(E::Slider, rect, Some(label));
        record(E::TextRun, layout.label_rect, Some(label));
        record(E::TextRun, layout.readout_rect, Some(readout));
        (layout, thumb)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextRole {
    Title,
    SectionHeading,
    SectionHeadingBody,
    Body,
    BodySecondary,
    Caption,
    CaptionSecondary,
    CaptionWarning,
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
            Self::CaptionWarning => (body(t.caption), c.warning),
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
    paint_text_lines(ctx, theme, rect, text, role, align, Some(1));
}

pub fn paint_disabled_text<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, text: &str, role: TextRole, align: TextAlign) {
    let (style, ink) = role.resolve(theme);
    paint_text_styled(ctx, rect, text, style, ink.with_alpha(ink.0[3] * theme.metrics.form.disabled_opacity), align, None);
}

pub fn paint_text_lines<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    text: &str,
    role: TextRole,
    align: TextAlign,
    max_lines: Option<u32>,
) {
    let (style, color) = role.resolve(theme);
    paint_text_styled(ctx, rect, text, style, color, align, max_lines);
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

pub(crate) const DISABLED_BAR_ALPHA: f32 = 0.30;
const BAR_TEXT_PAD_X: f32 = 10.0;

pub(crate) fn bar_button_fill(theme: &CapyTheme, accent: bool, selected: bool, state: Interaction) -> Color {
    let c = &theme.palette;
    if state.is_disabled() {
        return if accent {
            c.accent.with_alpha(DISABLED_BAR_ALPHA)
        } else if selected {
            c.selection.with_alpha(DISABLED_BAR_ALPHA)
        } else {
            Color::TRANSPARENT
        };
    }
    let base = if accent { c.accent } else if selected { c.selection } else { Color::TRANSPARENT };
    theme.state_tint(base, state, 0.08, 0.16)
}

pub(super) enum BarButtonSurface {
    Toolbar { drawer_source: Option<layer_ui::DrawerSource> },
    FloatingBar { accent: bool, transition_key: u64 },
    Header { on_title_bar: bool, drawer_source: Option<layer_ui::DrawerSource> },
}

pub(super) struct BarButtonStyle {
    pub radii: Radii,
    pub surface: BarButtonSurface,
}

pub fn tile_radii(rect: Rect, drawer_source: Option<layer_ui::DrawerSource>) -> Radii {
    let r = layer_ui::tile_corner_radius(rect.width, rect.height);
    match drawer_source {
        Some(source) => ctk::connected_radii(r, source.corners(crate::theme::rect_to_bounds(rect))),
        None => Radii::uniform(r),
    }
}

pub(super) fn paint_bar_button_surface<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, spec: BarButtonStyle, state: Interaction,
) {
    let c = &theme.palette;
    let selected = state.is_selected();
    let state = if matches!(spec.surface, BarButtonSurface::Toolbar { .. }) && selected {
        state.with(Interaction::HOVER | Interaction::PRESSED, false)
    } else { state };
    let style = theme.button_style(CapyButton::Header, ctx.tone, state);
    if let BarButtonSurface::Header { on_title_bar, drawer_source } = spec.surface {
        let base_fill = if selected { c.header_selection } else if drawer_source.is_some() { c.surface } else { Color::TRANSPARENT };
        let open_drawer = drawer_source.is_some() && !selected;
        super::surface::paint_glass_tile_state(ctx, theme, rect, super::surface::GlassTileStateSpec {
            radii: spec.radii,
            shape: ShapeKind::Squircle,
            base_fill,
            fade_rgb: if on_title_bar && theme.palette.header_glass.is_some() { c.header_selection } else { c.text },
            on_glass: on_title_bar,
            tint_weights: if open_drawer { [0.0, 0.0] } else { [crate::theme::HEADER_HOVER_TINT, 0.16] },
            border: ctk::Border::NONE,
            focus_ring: style.focus_ring,
            transition: style.transition,
        }, state);
        return;
    }
    let (target_fill, border) = match spec.surface {
        BarButtonSurface::Header { .. } => unreachable!(),
        BarButtonSurface::FloatingBar { accent, transition_key } => {
            ctx.set_transition_key(transition_key, state);
            (bar_button_fill(theme, accent, selected, state), ctk::Border::NONE)
        }
        BarButtonSurface::Toolbar { drawer_source } if drawer_source.is_some() && !selected => {
            (theme.state_tint(c.open_tile_glass, state, 0.08, 0.16), theme.high_contrast_border())
        }
        BarButtonSurface::Toolbar { .. } if state.is_disabled() => {
            let fill = if selected {
                c.selection.with_alpha(c.selection.0[3] * theme.metrics.form.disabled_opacity)
            } else {
                Color::TRANSPARENT
            };
            (fill, style.border)
        }
        BarButtonSurface::Toolbar { .. } => (bar_button_fill(theme, false, selected, state), style.border),
    };
    let fill = ctx.transition_fill(target_fill, style.transition);
    ctx.declare(rect).radii(spec.radii).fill(fill).border(border).focus_ring(style.focus_ring).finish();
}

#[derive(Clone, Copy)]
pub struct CanvasBarButtonDraw<'a> {
    pub label: &'a str, pub icon: Option<&'static str>, pub icon_only: bool,
    pub accent: bool, pub selected: bool, pub enabled: bool,
    pub has_menu: bool, pub menu_marker: bool, pub text_padding: f32, pub transition_key: u64,
}

impl<'a> CanvasBarButtonDraw<'a> {
    pub fn bar(label: &'a str, icon: Option<&'static str>, icon_only: bool, transition_key: u64) -> Self {
        Self { label, icon, icon_only, accent: false, selected: false, enabled: true, has_menu: false, menu_marker: false, text_padding: BAR_TEXT_PAD_X, transition_key }
    }
}

pub fn paint_canvas_bar_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, spec: CanvasBarButtonDraw<'_>, interaction: Interaction,
) {
    let radii = super::header::canvas_bar_button_radii(rect, theme, spec.icon_only);
    paint_canvas_bar_button_radii(ctx, theme, rect, radii, spec, interaction);
}

pub const SPLIT_MENU_ARROW_WIDTH: f32 = 24.0;

fn split_bar_rects(slot: Rect) -> (Rect, Rect) {
    let arrow_w = SPLIT_MENU_ARROW_WIDTH.min((slot.width * 0.4).max(16.0)).min(slot.width);
    let main = Rect::new(slot.x, slot.y, (slot.width - arrow_w).max(0.0), slot.height);
    let arrow = Rect::new(main.max_x(), slot.y, arrow_w, slot.height);
    (main, arrow)
}

fn paint_split_divider<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, x: f32, rect: Rect, h: f32) {
    ctx.declare(Rect::new(x, rect.y + (rect.height - h) * 0.5, 1.0, h)).fill(theme.palette.border).finish();
}

pub fn paint_canvas_bar_split_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, slot: Rect, main_spec: CanvasBarButtonDraw<'_>,
    arrow_key: u64, arrow_enabled: bool, [main_state, arrow_state]: [Interaction; 2],
) -> (Rect, Rect) {
    let ((main_rect, arrow_rect), radii) = (split_bar_rects(slot), Radii::capsule(slot));
    paint_canvas_bar_button_radii(ctx, theme, main_rect, radii.squared([false, true, true, false]), main_spec, main_state);
    let arrow_spec = CanvasBarButtonDraw {
        selected: arrow_state.is_selected(), enabled: arrow_enabled,
        ..CanvasBarButtonDraw::bar("", Some(theme.metrics.icons.dropdown_arrow), true, arrow_key)
    };
    paint_canvas_bar_button_radii(ctx, theme, arrow_rect, radii.squared([true, false, false, true]), arrow_spec, arrow_state);
    paint_split_divider(ctx, theme, main_rect.max_x(), slot, layer_ui::DIVIDER_LENGTH.min((slot.height - 8.0).max(8.0)));
    (main_rect, arrow_rect)
}

pub(crate) fn paint_canvas_bar_button_radii<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, radii: Radii, spec: CanvasBarButtonDraw<'_>, interaction: Interaction,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let state = interaction.with(Interaction::SELECTED, spec.selected).with(Interaction::DISABLED, !spec.enabled);
    paint_bar_button_surface(ctx, theme, rect, BarButtonStyle {
        radii,
        surface: BarButtonSurface::FloatingBar { accent: spec.accent, transition_key: hash_key((0x4342_u32, spec.transition_key)) },
    }, state);
    let fg_base = if spec.accent { c.accent_fg } else { c.text };
    let fg = if spec.enabled { fg_base } else { fg_base.with_alpha(DISABLED_BAR_ALPHA) };
    if spec.icon_only {
        if let Some(icon) = spec.icon {
            ControlGlyph::static_symbol(icon).paint_in(ctx, theme, rect, m.icon.md, fg, state);
        } else if !spec.label.is_empty() {
            let th = m.typography.label.line_height;
            ctx.declare(Rect::new(rect.x, rect.y + (rect.height - th) * 0.5, rect.width, th))
                .text(spec.label, m.typography.label, fg, TextAlign::Center).text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
        }
        if spec.menu_marker { paint_tool_group_marker(ctx, theme, rect, fg); }
    } else {
        let mut cx = rect.x + spec.text_padding;
        if let Some(icon) = spec.icon {
            let ir = Rect::new(cx, rect.y + (rect.height - m.icon.md) * 0.5, m.icon.md, m.icon.md);
            ControlGlyph::static_symbol(icon).paint_in(ctx, theme, ir, m.icon.md, fg, state);
            cx = ir.max_x() + m.spacing.md;
        }
        let menu_reserve = if spec.has_menu { m.icon.chevron + m.spacing.sm } else { 0.0 };
        let text_w = (rect.max_x() - spec.text_padding - menu_reserve - cx).max(8.0);
        let th = m.typography.label.line_height;
        let align = if spec.icon.is_none() && !spec.has_menu { TextAlign::Center } else { TextAlign::Start };
        ctx.declare(Rect::new(cx, rect.y + (rect.height - th) * 0.5, text_w, th))
            .text(spec.label, m.typography.label, fg, align).text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
        if spec.has_menu {
            let cr = Rect::new(rect.max_x() - spec.text_padding - m.icon.chevron, rect.y + (rect.height - m.icon.chevron) * 0.5, m.icon.chevron, m.icon.chevron);
            ctx.declare(cr).icon(m.icons.dropdown_arrow, fg, Some(m.icon.chevron)).finish();
        }
    }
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

fn paint_control_icon_button<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, icon: &'static str, state: Interaction) -> Rect {
    let icon_rect = centered_square(rect, theme.metrics.icon.md);
    Button::new(CapyButton::Tile, rect).radius(theme.metrics.radius.control).state(state).paint(ctx, theme);
    let c = &theme.palette;
    let tint = if state.contains(Interaction::DISABLED) { c.secondary_text.with_alpha(0.4) }
        else if state.contains(Interaction::SELECTED) { c.accent } else { c.text };
    ctx.declare(icon_rect).icon(icon, tint, None).finish();
    icon_rect
}

pub enum PanelIcon {
    Standard(&'static str),
    Flat { icon: &'static str, selected: bool },
}

impl PanelIcon {
    pub fn paint<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, state: Interaction,
        mut record: impl FnMut(super::ElementKind, Rect, Option<&str>),
    ) {
        let (icon, icon_rect, label) = match *self {
            Self::Standard(icon) => (icon, paint_control_icon_button(ctx, theme, rect, icon, state), None),
            Self::Flat { icon, selected } => {
                let glyph = super::charts::paint_flat_icon_button(ctx, theme, rect, icon, theme.metrics.icon.md, state.with(Interaction::SELECTED, selected));
                (icon, glyph, Some(icon))
            }
        };
        record(super::ElementKind::Button, rect, label);
        record(super::ElementKind::Icon, icon_rect, Some(icon));
    }
}

const TOOL_GROUP_MARKER: &str = "layer-tool-group-symbolic";

pub(super) fn paint_tool_group_marker<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, content: Rect, foreground: Color,
) -> Rect {
    let size = theme.metrics.icon.md;
    let rect = Rect::new(content.max_x() - size, content.max_y() - size, size, size);
    ctx.declare(rect).icon(TOOL_GROUP_MARKER, foreground, None).finish();
    rect
}

const OPEN_SHEET_UNDERLINE: [f32; 2] = [18.0, 2.5];
const OPEN_SHEET_UNDERLINE_INSET: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileSurface { Toolbar, Glass { on_title_bar: bool } }

#[derive(Clone, Copy)]
pub struct TileLabel<'a> { pub text: &'a str, pub style: layer_ui::TileStyle }

#[derive(Clone, Copy)]
pub struct TileButton<'a> {
    pub rect: Rect,
    pub glyph: ControlGlyph,
    pub icon_size: f32,
    pub state: Interaction,
    pub surface: TileSurface,
    pub label: Option<TileLabel<'a>>,
    pub variant_marker: Option<Rect>,
    pub drawer_source: Option<layer_ui::DrawerSource>,
    pub sheet_open: bool,
    pub unsaved: bool,
}

pub struct TileFace { pub glyph: Rect, pub label: Option<Rect>, pub marker: Option<Rect> }

impl<'a> TileButton<'a> {
    pub fn new(rect: Rect, glyph: ControlGlyph, icon_size: f32, state: Interaction, surface: TileSurface) -> Self {
        Self { rect, glyph, icon_size, state, surface, label: None, variant_marker: None, drawer_source: None, sheet_open: false, unsaved: false }
    }

    pub fn pressed<T, O, R>(
        self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, key: impl std::hash::Hash,
        paint: impl FnOnce(&mut PaintCtx<'_, T, O>, Self) -> R,
    ) -> R {
        if self.drawer_source.is_some() { return ctx.unscaled_press_surface(self.state, |ctx, state| paint(ctx, Self { state, ..self })); }
        ctx.press_surface(key, self.rect, self.state, theme.press(), |ctx, state| paint(ctx, Self { state, ..self }))
    }

    pub fn paint<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme) -> TileFace {
        let (m, c) = (&theme.metrics, &theme.palette);
        let surface = match self.surface {
            TileSurface::Toolbar => BarButtonSurface::Toolbar { drawer_source: self.drawer_source },
            TileSurface::Glass { on_title_bar } => BarButtonSurface::Header { on_title_bar, drawer_source: self.drawer_source },
        };
        paint_bar_button_surface(ctx, theme, self.rect, BarButtonStyle { radii: tile_radii(self.rect, self.drawer_source), surface }, self.state);
        let tint = if self.state.is_disabled() { c.text.with_alpha(theme.metrics.field.disabled_opacity) } else { c.text };
        let label = self.label.map(|label| self.paint_label(ctx, theme, label, tint));
        let slot = if label.is_some() { Rect::new(self.rect.x, self.rect.y, layer_ui::TILE_SIZE.min(self.rect.width), self.rect.height) } else { self.rect };
        let (glyph_box, symbol_size, swatch_size) = match self.surface {
            TileSurface::Toolbar => {
                let fit = self.icon_size.min(self.rect.width - m.spacing.lg).min(self.rect.height - m.spacing.lg).max(m.icon.xs);
                (slot, fit, self.icon_size)
            }
            TileSurface::Glass { .. } => {
                let padded = slot.inset(Edges::all(m.header_tool_pad));
                let fit = self.icon_size.min(padded.height).max(m.icon.sm);
                (padded, fit, fit)
            }
        };
        let glyph = match self.glyph {
            ControlGlyph::Divider => super::header::paint_header_divider(ctx, theme, slot),
            ControlGlyph::Colors(_) => self.glyph.paint_in(ctx, theme, slot, swatch_size, tint, self.state),
            glyph => glyph.paint_in(ctx, theme, glyph_box, symbol_size, tint, self.state),
        };
        let marker = self.variant_marker.map(|content| paint_tool_group_marker(ctx, theme, content, c.text));
        if self.unsaved { ctx.corner_dot(self.rect, theme.palette.text); }
        if self.sheet_open {
            let [w, h] = [OPEN_SHEET_UNDERLINE[0].min(self.rect.width), OPEN_SHEET_UNDERLINE[1].min(self.rect.height)];
            let underline = Rect::new(self.rect.x + (self.rect.width - w) * 0.5, self.rect.max_y() - OPEN_SHEET_UNDERLINE_INSET - h, w, h);
            ctx.declare(underline).pill().fill(c.accent).finish();
        }
        TileFace { glyph, label, marker }
    }

    fn paint_label<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, label: TileLabel<'_>, tint: Color) -> Rect {
        let m = &theme.metrics;
        let style = if label.style.label_bold() { m.typography.header } else { m.typography.body };
        let x = self.rect.x + layer_ui::TILE_SIZE.min(self.rect.width);
        let width = (self.rect.max_x() - x - m.spacing.sm).max(0.);
        let wrap = ctk_scene::TextWrap::WordChar;
        let lines = Some(label.style.label_lines());
        let height = ctx.measure_styled_text(TextMeasureRequest::new(label.text, TextStyle::from(style).with_wrap(wrap))
            .with_max_width(Some(width)).with_max_lines(lines)).height.min((self.rect.height - m.spacing.sm).max(0.));
        let text_r = Rect::new(x, self.rect.y + (self.rect.height - height) * 0.5, width, height);
        ctx.declare(text_r).text(label.text, style, tint, TextAlign::Start)
            .text_wrap(wrap).max_lines(lines).text_truncate(TextTruncate::Ellipsis).finish();
        text_r
    }
}

pub struct ToolbarButton {
    pub key: u64,
    pub rect: Rect,
    pub style: layer_ui::TileStyle,
    pub state: Interaction,
    pub drawer_source: Option<layer_ui::DrawerSource>,
}

impl ToolbarButton {
    pub fn paint<T, O>(
        &self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, choice: &layer_ui::ToolChoice,
        colors: ColorPair, mut record: impl FnMut(super::ElementKind, Rect, Option<&str>),
    ) {
        use super::ElementKind;
        let color = choice.control == ToolbarControl::Color;
        let glyph = if color { ControlGlyph::Colors(colors) } else { ControlGlyph::static_symbol(choice.icon) };
        let tile = TileButton {
            label: (!color && self.style.label_lines() > 0).then_some(TileLabel { text: &choice.label, style: self.style }),
            variant_marker: (!color && choice.control.has_variants()).then_some(self.rect),
            drawer_source: self.drawer_source,
            ..TileButton::new(self.rect, glyph, self.style.icon_size() as f32, self.state, TileSurface::Toolbar)
        };
        let face = tile.pressed(ctx, theme, ("toolbar-tile", self.key), |ctx, tile| tile.paint(ctx, theme));
        record(ElementKind::Button, self.rect, Some(if color { "color" } else { &choice.label }));
        if color {
            record(ElementKind::CustomDrawing, face.glyph, None);
            return;
        }
        if let Some(text) = face.label { record(ElementKind::TextRun, text, Some(&choice.label)); }
        record(ElementKind::Icon, face.glyph, Some(choice.icon));
        if let Some(marker) = face.marker { record(ElementKind::Icon, marker, Some(TOOL_GROUP_MARKER)); }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorPair {
    colors: [layer_core::color::RgbColor; 2],
    background_on_top: bool,
    headroom: f32,
    rendition: layer_core::color::hdr::SdrRendition,
}

impl ColorPair {
    pub const NATURAL_SIZE: f32 = 16.;

    pub fn new(colors: &layer_ui::ColorState, headroom: f32, rendition: layer_core::color::hdr::SdrRendition) -> Self {
        Self { colors: [colors.foreground, colors.background], background_on_top: colors.front_swatch() == layer_ui::ColorSlot::Background,
            headroom, rendition }
    }

    pub(super) fn paint<T, O>(self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, icon_size: f32, state: Interaction) -> Rect {
        let side = icon_size.min(rect.width.min(rect.height) - theme.metrics.spacing.sm).max(12.);
        let bounds = centered_square(rect, side);
        self.paint_at(ctx, theme, bounds, state);
        bounds
    }

    fn paint_at<T, O>(self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, bounds: Rect, state: Interaction) {
        use super::charts::{HdrSwatchTileSpec, paint_swatch_fill};
        let scale = bounds.width / Self::NATURAL_SIZE;
        for i in if self.background_on_top { [0, 1] } else { [1, 0] } {
            let (centre, radius) = [(6.75, 6.), (11., 4.25)][i];
            let offset = (centre - radius) * scale;
            let r = radius * scale;
            let disc = Rect::new(bounds.x + offset, bounds.y + offset, 2. * r, 2. * r);
            let rgba = crate::theme::linear_srgb_from_rgb_color(self.colors[i]);
            let spec = HdrSwatchTileSpec::circle(disc, Some(rgba), false, self.headroom, self.rendition, 0., false, state);
            paint_swatch_fill(ctx, theme, &spec);
            ctx.declare(disc).circle()
                .stroke(theme.palette.text, scale, 0., ctk_scene::StrokeAlign::Center).finish();
        }
    }
}

#[derive(Clone, Copy)]
pub enum ControlGlyph { Symbol(ctk_scene::IconId), Colors(ColorPair), Divider }

impl ControlGlyph {
    pub const fn static_symbol(icon: &'static str) -> Self {
        Self::Symbol(ctk_scene::IconId::from_static(icon))
    }

    pub fn for_icon(icon: &'static str, colors: ColorPair) -> Self {
        if icon == ToolbarControl::Color.icon() {
            Self::Colors(colors)
        } else {
            Self::static_symbol(icon)
        }
    }

    pub fn for_icon_sized(icon: &'static str, colors: ColorPair, color_size: f32, symbol_size: f32) -> (Self, f32) {
        let glyph = Self::for_icon(icon, colors);
        let size = if matches!(glyph, Self::Colors(_)) { color_size } else { symbol_size };
        (glyph, size)
    }

    pub(super) fn paint_in<T, O>(
        self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, icon_size: f32, tint: Color, state: Interaction,
    ) -> Rect {
        match self {
            Self::Symbol(icon) => {
                let icon_r = centered_square(rect, icon_size);
                ctx.declare(icon_r).icon_id(icon, tint, None).finish();
                icon_r
            }
            Self::Colors(pair) => pair.paint(ctx, theme, rect, icon_size, state),
            Self::Divider => paint_toolbar_divider(ctx, theme, rect, false),
        }
    }

    pub(super) fn paint_at<T, O>(self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, bounds: Rect, tint: Color, state: Interaction) {
        match self {
            Self::Symbol(icon) => { ctx.declare(bounds).icon_id(icon, tint, Some(bounds.width)).finish(); }
            Self::Colors(pair) => pair.paint_at(ctx, theme, bounds, state),
            Self::Divider => { paint_centered_divider(ctx, theme, bounds, [theme.metrics.spacing.separator, bounds.height]); }
        }
    }
}

pub fn paint_toolbar_divider<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    vertical_bar: bool,
) -> Rect {
    let thickness = theme.metrics.spacing.separator;
    let length = (if vertical_bar { rect.width } else { rect.height } - 2. * TOOLBAR_DIVIDER_INSET).max(4.);
    let size = if vertical_bar { [length, thickness] } else { [thickness, length] };
    paint_centered_divider(ctx, theme, rect, size)
}

pub fn paint_canvas_bar_separator<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    item_left: f32,
    row_y: f32,
    row_height: f32,
    scale: f32,
) {
    let slot = Rect::new(
        item_left - (layer_ui::TILE_GAP + layer_ui::TOOLBAR_DIVIDER_SIZE * 0.5) * scale,
        row_y,
        scale,
        row_height,
    );
    paint_centered_divider(ctx, theme, slot, [scale, layer_ui::DIVIDER_LENGTH]);
}

pub(super) fn paint_centered_divider<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, slot: Rect, [w, h]: [f32; 2]) -> Rect {
    let line = Rect::new((slot.x + (slot.width - w) * 0.5).floor(), (slot.y + (slot.height - h) * 0.5).floor(), w, h);
    ctx.declare(line).fill(theme.palette.border).finish();
    line
}

pub fn paint_toolbar_option_compact_number<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon: &'static str,
    (value_text, on_screen_unit): (&str, Option<[f32; 2]>),
    state: Interaction,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    Button::new(CapyButton::Tile, rect).state(state).paint(ctx, theme);
    let disabled = state.contains(Interaction::DISABLED);
    let fg = if disabled { c.text.with_alpha(0.45) } else { c.text };
    let isz = m.icon.sm.min(rect.width - 4.0);
    let icon_r = Rect::new(rect.x + (rect.width - isz) * 0.5, rect.y + 3.0, isz, isz);
    ctx.declare(icon_r).icon(icon, fg, None).finish();
    if value_text.is_empty() { return; }
    let lh = m.typography.xs.line_height;
    let text_r = Rect::new(rect.x + 2.0, rect.max_y() - lh - 2.0, (rect.width - 4.0).max(8.0), lh);
    if let Some(unit) = on_screen_unit {
        let style = TextStyle::from(m.typography.xs).with_tabular_nums(true);
        let width = ctx.measure_styled_text(TextMeasureRequest::new(value_text, style)).width.min(text_r.width);
        super::number_row::paint_on_screen_readout(ctx, place(text_r, Span::Center { size: width }, Span::FILL), value_text, unit, m.typography.xs, fg);
        return;
    }
    ctx.declare(text_r)
        .text(value_text, m.typography.xs, fg, TextAlign::Center)
        .text_tabular_nums(true)
        .max_lines(Some(1))
        .finish();
}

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
    unavailable: bool,
) -> (Rect, Rect) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let disabled = state.contains(Interaction::DISABLED);
    let fg = if disabled { c.text.with_alpha(0.45) } else if unavailable { c.text.with_alpha(UNAVAILABLE_TOOL_ALPHA) } else { c.text };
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrushSwatchTexture { Bundled(u64), Mask(u64), Color(u64), Filter(u64) }

impl BrushSwatchTexture {
    pub const BUNDLED_SIZE: [u32; 2] = [layer_ui::SWATCH_FRAME[0], 2 * (layer_ui::SWATCH_FRAME[1] + 1)];

    fn texture_and_uv(self, theme: &CapyTheme) -> (u64, [f32; 4], Color) {
        match self {
            Self::Bundled(texture) => {
                let span = layer_ui::SWATCH_FRAME[1] as f32 / Self::BUNDLED_SIZE[1] as f32;
                let uv = if theme.palette.dark { [0., 1. - span, 1., 1.] } else { [0., 0., 1., span] };
                (texture, uv, Color::WHITE)
            }
            Self::Mask(texture) => (texture, [0., 0., 1., 1.], theme.palette.brush_ink),
            Self::Color(texture) | Self::Filter(texture) => (texture, [0., 0., 1., 1.], Color::WHITE),
        }
    }

    pub fn paint<T, O>(self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, alpha: f32) {
        let (texture, uv, tint) = self.texture_and_uv(theme);
        ctx.declare(rect).image(texture, uv, tint.with_alpha(alpha)).finish();
    }

    pub fn paint_cutout<T, O>(self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, [top, bottom]: [f32; 2], alpha: f32) {
        let (texture, uv, _) = self.texture_and_uv(theme);
        let inset = [rect.width * 0.035, rect.height * 0.12];
        let scale = ((bottom - top) / (rect.height - inset[1] * 2.0)).clamp(0.0, 1.0);
        let (inset, width, height) = (inset.map(|v| v * scale), rect.width * scale, rect.height * scale);
        let fitted = Rect::new(rect.x + (rect.width - width) * 0.5, bottom + inset[1] - height, width, height);
        paint_eraser_cutout_band(ctx, theme, fitted, uv, inset, texture, alpha);
    }
}

pub(crate) fn paint_eraser_cutout_band<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, uv: [f32; 4], inset: [f32; 2], texture: u64, alpha: f32,
) {
    if rect.width <= 0.0 || rect.height <= 0.0 { return; }
    let [u0, v0, u1, v1] = uv;
    let band = Rect::new(rect.x + inset[0], rect.y + inset[1], (rect.width - inset[0] * 2.0).max(1.0), (rect.height - inset[1] * 2.0).max(1.0));
    let band_uv = [
        u0 + (u1 - u0) * ((band.x - rect.x) / rect.width),
        v0 + (v1 - v0) * ((band.y - rect.y) / rect.height),
        u0 + (u1 - u0) * ((band.max_x() - rect.x) / rect.width),
        v0 + (v1 - v0) * ((band.max_y() - rect.y) / rect.height),
    ];
    ctx.declare(band).radius(band.height * 0.5).image_cutout(texture, band_uv, theme.palette.eraser_band.with_alpha(alpha)).finish();
}

pub(crate) fn fit_swatch_rect(container: Rect) -> Rect {
    let [frame_w, frame_h] = layer_ui::SWATCH_FRAME.map(|v| v as f32);
    let by_height = container.height * frame_w / frame_h;
    let (width, height) = if by_height <= container.width {
        (by_height.max(1.0), container.height.max(1.0))
    } else {
        (container.width.max(1.0), (container.width * frame_h / frame_w).max(1.0))
    };
    Rect::new(container.x + (container.width - width) * 0.5, container.y + (container.height - height) * 0.5, width, height)
}

fn library_row_pad_y(theme: &CapyTheme) -> f32 {
    library_row_pad_y_for(&theme.metrics)
}

fn library_row_pad_y_for(m: &CapyMetrics) -> f32 {
    (m.drawer.padding * 0.5).round().clamp(4.0, 8.0)
}

pub fn brush_library_row_height_for(m: &CapyMetrics, width: f32) -> f32 {
    let [frame_w, frame_h] = layer_ui::SWATCH_FRAME.map(|v| v as f32);
    let natural = ((width - m.drawer.padding * 2.0).max(16.0) * frame_h / frame_w + library_row_pad_y_for(m) * 2.0).round();
    if m.drawer.tile_scale.is_some() {
        natural.max(m.drawer.set_row_height)
    } else {
        natural
    }
}

pub fn brush_library_row_height(theme: &CapyTheme, width: f32) -> f32 {
    brush_library_row_height_for(&theme.metrics, width)
}

pub struct BrushLibraryRowSpec<'a> {
    pub place: [&'a str; 2],
    pub pinned: bool,
    pub chevron: Option<Interaction>,
    pub swipe_offset: f32,
    pub lifted: bool,
    pub flush_horizontal: bool,
    pub raise_preview: bool,
}

pub struct BrushPreviewRowSpec<'a> {
    pub key: u64,
    pub rect: Rect,
    pub icon: &'a str,
    pub label: &'a str,
    pub swatch: Option<BrushSwatchTexture>,
    pub erase_cutout: bool,
    pub changed: bool,
    pub unavailable: bool,
    pub state: Interaction,
    pub library: Option<BrushLibraryRowSpec<'a>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushPreviewRowLayout {
    pub preview_rect: Rect,
    pub icon_rect: Rect,
    pub label_rect: Rect,
    pub dot_rect: Option<Rect>,
    pub chevron_rect: Option<Rect>,
    pub cut: bool,
}

pub(crate) fn row_chevron_rect(theme: &CapyTheme, row: Rect, line_height: f32) -> Rect {
    let m = &theme.metrics;
    let (cw, ch) = ((m.icon.md + 8.0).min(row.width * 0.25), m.icon.md.max(line_height).min(row.height));
    let slot = Rect::new(0.0, row.y + (row.height - ch) * 0.5, cw, ch);
    let ink = crate::icons::ink_rect(m.icons.submenu_arrow, centered_square(slot, m.icon.md.min(cw).min(ch)));
    slot.translate(row.max_x() - (ink.y - row.y) - ink.max_x(), 0.0)
}

pub(crate) fn paint_row_chevron<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, state: Interaction) {
    Button::new(CapyButton::Ghost, rect).icon(theme.metrics.icons.submenu_arrow).state(state).paint(ctx, theme);
}

pub fn paint_brush_preview_row<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    spec: BrushPreviewRowSpec<'_>,
) -> BrushPreviewRowLayout {
    let (m, c) = (&theme.metrics, &theme.palette);
    let swipe = spec.library.as_ref().map_or(0.0, |l| l.swipe_offset);
    let row_rect = spec.rect.translate(-swipe, 0.0);
    let press_disabled = spec.state.is_disabled() || spec.unavailable || spec.library.as_ref().is_some_and(|l| l.lifted);
    let press_state = spec.state.with(Interaction::DISABLED, press_disabled);
    let paint_inner = |ctx: &mut PaintCtx<'_, T, O>| {
        ctx.press_surface(spec.key, row_rect, press_state, theme.press(), |ctx, effective| {
            let spec = BrushPreviewRowSpec { state: spec.state.with(Interaction::PRESSED, effective.is_pressed() || spec.state.is_menu_open()), ..spec };
            let selected = spec.state.contains(Interaction::SELECTED);
            let disabled = spec.state.contains(Interaction::DISABLED);
            let base_fill = if selected { c.selection } else { Color::TRANSPARENT };
            let tint = ctx.transition_value(("tool-preview", spec.key), CapyTheme::state_amount(spec.state, 0.08, 0.16), Some(m.motion.tint()));
            let row_fill = theme.tinted(base_fill, tint);
            if row_fill.0[3] > 0.0 || theme.high_contrast {
                ctx.declare(row_rect)
                    .radius(m.drawer.row_radius)
                    .fill(row_fill)
                    .border(theme.high_contrast_border())
                    .finish();
            }
            let lib = spec.library.as_ref();
            let dimmed = lib.is_some_and(|l| l.lifted);
            let content_alpha = if disabled {
                0.45
            } else if spec.unavailable || dimmed {
                UNAVAILABLE_TOOL_ALPHA
            } else {
                1.0
            };
            let fg = c.text.with_alpha(content_alpha);

            let flush_horizontal = lib.is_some_and(|l| l.flush_horizontal);
            let (pad_x, pad_y) = (if flush_horizontal { 0.0 } else { m.drawer.padding }, library_row_pad_y(theme));
            let name_style = m.typography.body;
            let preview_w = (row_rect.width - pad_x * 2.0).max(16.0);
            let content_rect = Rect::new(row_rect.x + pad_x, row_rect.y + pad_y, preview_w, (row_rect.height - pad_y * 2.0).max(8.0));
            let label_band_h = name_style.line_height.min(content_rect.height * 0.42);
            let label_band_y = content_rect.max_y() - label_band_h;
            let preview_lift = if lib.is_some_and(|l| l.raise_preview) {
                pad_y.min(label_band_h * 0.5)
            } else {
                0.0
            };
            let preview_rect = content_rect.translate(0.0, -preview_lift);
            if let Some(swatch) = spec.swatch {
                if let BrushSwatchTexture::Filter(texture) = swatch {
                    let h = (label_band_y - content_rect.y - m.spacing.xs).max(4.0);
                    let strip = Rect::new(content_rect.x, content_rect.y, content_rect.width, h);
                    let paint_strip = |ctx: &mut PaintCtx<'_, T, O>| {
                        ctx.declare(strip).radius(m.radius.xs).image(texture, [0., 0., 1., 1.], Color::WHITE.with_alpha(content_alpha)).finish();
                    };
                    if flush_horizontal && (row_fill.0[3] > 0.0 || theme.high_contrast) {
                        ctx.with_clip(row_rect, Radii::uniform(m.drawer.row_radius), paint_strip);
                    } else {
                        paint_strip(ctx);
                    }
                } else if spec.erase_cutout {
                    swatch.paint_cutout(ctx, theme, content_rect, [row_rect.y + m.spacing.xs, label_band_y], content_alpha);
                } else {
                    swatch.paint(ctx, theme, preview_rect, content_alpha);
                }
            }

            let lead_x = preview_rect.x;
            let mut trail_max_x = preview_rect.max_x();
            let mut chevron_rect = None;
            if let Some(chev_state) = lib.and_then(|l| l.chevron) {
                let r = row_chevron_rect(theme, row_rect, name_style.line_height);
                paint_row_chevron(ctx, theme, r, chev_state);
                chevron_rect = Some(r);
                trail_max_x = r.x - m.spacing.xs;
            }

            let pinned = lib.is_some_and(|l| l.pinned);
            let icon_sz = m.icon.xs.min(label_band_h);
            let lead_w = [(spec.changed, BRUSH_SETTING_DOT_SIZE), (pinned, icon_sz)]
                .iter().filter(|(shown, _)| *shown).map(|(_, w)| w + m.spacing.xs).sum::<f32>();
            let name_w = ctx.measure_text(spec.label, name_style, None).width.ceil();
            let place = lib.and_then(|l| fitting_place(ctx, theme, l.place, trail_max_x - lead_x - lead_w - name_w - m.spacing.sm));
            if let Some((place, width)) = place {
                let lh = m.typography.caption.line_height.min(label_band_h);
                let place_r = Rect::new(trail_max_x - width, label_band_y + (label_band_h - lh) * 0.5, width, lh);
                paint_text_styled(ctx, place_r, place, m.typography.caption, c.secondary_text.with_alpha(content_alpha), TextAlign::End, Some(1));
                trail_max_x = place_r.x - m.spacing.sm;
            }
            let avail_w = (trail_max_x - lead_x - lead_w).max(8.0);
            let label_w = name_w.min(avail_w);
            let cut = name_w > avail_w;
            let mut cursor_x = trail_max_x - label_w - lead_w;
            let dot_rect = spec.changed.then(|| {
                let r = paint_changed_dot(ctx, theme, [cursor_x, label_band_y + (label_band_h - BRUSH_SETTING_DOT_SIZE) * 0.5]);
                cursor_x += BRUSH_SETTING_DOT_SIZE + m.spacing.xs;
                r
            });
            if pinned {
                let pin_r = Rect::new(cursor_x, label_band_y + (label_band_h - icon_sz) * 0.5, icon_sz, icon_sz);
                ctx.declare(pin_r).icon("layer-star-fill-symbolic", c.standalone_accent.with_alpha(content_alpha), None).finish();
                cursor_x += icon_sz + m.spacing.xs;
            }
            let lh = name_style.line_height.min(label_band_h);
            let label_rect = Rect::new(cursor_x, label_band_y + (label_band_h - lh) * 0.5, label_w, lh);
            paint_text_styled(ctx, label_rect, spec.label, name_style, fg, TextAlign::Start, Some(1));
            BrushPreviewRowLayout {
                preview_rect,
                icon_rect: Rect::ZERO,
                label_rect,
                dot_rect,
                chevron_rect,
                cut,
            }
        })
    };
    if swipe != 0.0 {
        ctx.with_clip(spec.rect, Radii::ZERO, paint_inner)
    } else {
        paint_inner(ctx)
    }
}

pub fn paint_tool_set_menu_chip<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, chip: ToolSetMenuChip<'_>, state: Interaction,
) -> Rect {
    let (m, c) = (&theme.metrics, &theme.palette);
    let arrow = chip.arrow_width(m);
    Button::new(CapyButton::ListRow, rect).state(state).paint(ctx, theme);
    let (label, style) = chip.text(m);
    let room = (rect.width - m.spacing.md * 2.0 - arrow).max(8.0);
    let text = place(rect, Span::start(m.spacing.md, ctx.measure_text(label, style, None).width.ceil().min(room)), Span::Center { size: style.line_height });
    paint_text_styled(ctx, text, label, style, c.text, TextAlign::Start, Some(1));
    if arrow > 0.0 {
        let chevron = Rect::new(text.max_x() + m.spacing.sm, rect.y, m.icon.chevron, rect.height);
        ctx.declare(chevron).icon(m.icons.dropdown_arrow, c.text, Some(m.icon.chevron)).finish();
    }
    text
}

pub fn paint_tool_set_grip<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, state: Interaction) {
    ctx.declare(rect).focus_ring(theme.focus_ring(state)).finish();
}

pub fn paint_chip_drop_hint<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    class: CapyButton,
    rect: Rect,
    position: layer_ui::LayerDropPosition,
) {
    use layer_ui::LayerDropPosition as P;
    let w = theme.metrics.border.emphasis;
    if matches!(position, P::Into | P::Attach) {
        let radius = ctk::style::ButtonCatalog::button_style(theme, class, ctx.tone, Interaction::default()).radius;
        ctx.declare(rect).radius(radius).border(ctk::Border::new(theme.palette.accent, w)).finish();
        return;
    }
    let line_x = if position == P::Below { rect.max_x() - w } else { rect.x };
    ctx.declare(Rect::new(line_x, rect.y, w, rect.height))
        .fill(theme.palette.accent)
        .radius(theme.metrics.radius.hairline)
        .finish();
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
            text_x: Span::Fill { before: m.spacing.lg + m.icon.lg + m.spacing.sm, after: m.spacing.lg + dot_pad, min: 16.0 },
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
        paint_changed_dot(ctx, theme, [
            rect.max_x() - m.spacing.lg - BRUSH_SETTING_DOT_SIZE,
            rect.y + (rect.height - BRUSH_SETTING_DOT_SIZE) * 0.5,
        ]);
    }
    res
}

pub fn reset_dot_reserve(theme: &CapyTheme) -> f32 { theme.metrics.form.change_button + 2.0 }

pub fn reset_dot_target(theme: &CapyTheme, label: Rect, after: f32) -> Rect {
    let side = theme.metrics.form.change_button;
    Rect::new(after.min(label.max_x() - side), label.y + (label.height - side) * 0.5, side, side)
}

pub fn paint_reset_dot<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, target: Rect, state: Interaction) {
    let dot = BRUSH_SETTING_DOT_SIZE;
    let fill = theme.state_tint(theme.palette.accent, state, 0.16, 0.32);
    ctx.declare(Rect::new(target.x + (target.width - dot) * 0.5, target.y + (target.height - dot) * 0.5, dot, dot))
        .circle().fill(fill).finish();
}

pub(super) fn paint_changed_dot<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, [x, y]: [f32; 2]) -> Rect {
    let dot = Rect::new(x, y, BRUSH_SETTING_DOT_SIZE, BRUSH_SETTING_DOT_SIZE);
    ctx.declare(dot).circle().fill(theme.palette.standalone_accent).finish();
    dot
}

pub fn paint_leading_panel_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, slot: Rect, label: &str, state: Interaction,
    mut record: impl FnMut(super::ElementKind, Rect, Option<&str>),
) -> Rect {
    use super::ElementKind;
    let width = ctx.measure_text(label, theme.metrics.typography.header, None).width + 2. * PANEL_CONTROL_METRICS.field_padding;
    let rect = Rect { width: slot.width.min(width), ..slot };
    let text = paint_tool_action_button(ctx, theme, rect, None, label, true, false, state);
    record(ElementKind::Button, rect, None);
    record(ElementKind::TextRun, text, Some(label));
    rect
}

fn tool_action_content_width(theme: &CapyTheme, icon: Option<&'static str>, text_w: f32, changed_dot: bool) -> f32 {
    let m = &theme.metrics;
    icon.map_or(0.0, |_| m.icon.md + m.spacing.md) + text_w + if changed_dot { BRUSH_SETTING_DOT_SIZE + m.spacing.md } else { 0.0 }
}

pub fn tool_action_button_width<T, O>(ctx: &PaintCtx<'_, T, O>, theme: &CapyTheme, icon: Option<&'static str>, label: &str, bold: bool, changed_dot: bool) -> f32 {
    let style = if bold { theme.metrics.typography.header } else { theme.metrics.typography.body };
    (tool_action_content_width(theme, icon, ctx.measure_text(label, style, None).width, changed_dot) + PANEL_CONTROL_METRICS.field_padding * 2.0).ceil()
}

pub fn paint_check_circle<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    rect: Rect,
    fill: Color,
    border: ctk::Border,
    checked_icon: Option<(Color, f32)>,
) {
    ctx.declare(rect).circle().fill(fill).border(border).finish();
    if let Some((ink, size)) = checked_icon {
        ctx.declare(rect).icon(crate::CAPY_ICONS.check, ink, Some(size)).finish();
    }
}

pub struct CenteredIconLabel<'a> {
    pub icon: Option<&'static str>,
    pub icon_size: f32,
    pub gap: f32,
    pub label: &'a str,
    pub style: TypeStyle,
    pub ink: Color,
    pub pad_x: f32,
    pub trailing_w: f32,
    pub align_pixels: bool,
}

pub fn paint_centered_icon_label<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    rect: Rect,
    spec: CenteredIconLabel<'_>,
) -> Rect {
    let raw_w = ctx.measure_text(spec.label, spec.style, None).width;
    let lead = if spec.icon.is_some() { spec.icon_size + spec.gap } else { 0.0 };
    let inner_w = (rect.width - spec.pad_x * 2.0).max(0.0);
    let (text_w, x) = if spec.align_pixels {
        let tw = raw_w.ceil().min(inner_w);
        let x = rect.x + spec.pad_x + ((inner_w - tw - lead - spec.trailing_w) * 0.5).round().max(0.0);
        (tw, x)
    } else {
        let total_w = (lead + raw_w + spec.trailing_w).min(inner_w).max(0.0);
        (raw_w, rect.x + (rect.width - total_w) * 0.5)
    };
    let snap = |v: f32| if spec.align_pixels { v.round() } else { v };
    if let Some(icon) = spec.icon {
        let ir = Rect::new(x, rect.y + snap((rect.height - spec.icon_size) * 0.5), spec.icon_size, spec.icon_size);
        ctx.declare(ir).icon(icon, spec.ink, Some(spec.icon_size)).finish();
    }
    let tx = x + lead;
    let avail = (rect.max_x() - spec.pad_x - spec.trailing_w - tx).max(0.0);
    let tr_w = if spec.align_pixels { text_w } else { avail.min(text_w + 2.0) };
    let tr = Rect::new(tx, rect.y + snap((rect.height - spec.style.line_height) * 0.5), tr_w, spec.style.line_height);
    paint_text_styled(ctx, tr, spec.label, spec.style, spec.ink, if spec.align_pixels { TextAlign::Center } else { TextAlign::Start }, Some(1));
    tr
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
    Button::new(CapyButton::PanelAction, rect).state(state).paint(ctx, theme);
    let fg = if disabled { c.text.with_alpha(0.45) } else { c.text };
    let style = if bold { m.typography.header } else { m.typography.body };
    let dot_w = if changed_dot { BRUSH_SETTING_DOT_SIZE + m.spacing.md } else { 0.0 };
    let tr = paint_centered_icon_label(ctx, rect, CenteredIconLabel {
        icon,
        icon_size: m.icon.md,
        gap: m.spacing.md,
        label,
        style,
        ink: fg,
        pad_x: PANEL_CONTROL_METRICS.field_padding,
        trailing_w: dot_w,
        align_pixels: false,
    });
    if changed_dot {
        paint_changed_dot(ctx, theme, [
            (tr.max_x() + m.spacing.md).min(rect.max_x() - m.spacing.md - BRUSH_SETTING_DOT_SIZE),
            rect.y + (rect.height - BRUSH_SETTING_DOT_SIZE) * 0.5,
        ]);
    }
    tr
}

pub fn paint_split_toggle_row<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, icon: &'static str, label: &str,
    [main_state, arrow_state]: [Interaction; 2], mut record: impl FnMut(super::ElementKind, Rect, Option<&str>),
) -> (Rect, Rect) {
    let m = &theme.metrics;
    let ((main_rect, arrow_rect), base_radii) = (split_bar_rects(rect), Radii::uniform(m.radius.control.min(rect.height * 0.5)));
    let paint_half = |ctx: &mut PaintCtx<'_, T, O>, r: Rect, radii: Radii, state: Interaction| {
        let style = theme.button_style(CapyButton::PanelAction, ctx.tone, state);
        let fill = ctx.transition_fill(style.fill, style.transition);
        ctx.declare(r).shape(style.shape).radii(radii).fill(fill).border(style.border).focus_ring(style.focus_ring).finish();
        style
    };
    let main_style = paint_half(ctx, main_rect, base_radii.squared([false, true, true, false]), main_state);
    let arrow_style = paint_half(ctx, arrow_rect, base_radii.squared([true, false, false, true]), arrow_state);
    let pad = PANEL_CONTROL_METRICS.field_padding;
    let icon_r = Rect::new(main_rect.x + pad, main_rect.y + (main_rect.height - m.icon.md) * 0.5, m.icon.md, m.icon.md);
    ctx.declare(icon_r).icon(icon, main_style.icon_color, None).finish();
    let text_x = icon_r.max_x() + m.spacing.md;
    let text_r = Rect::new(text_x, main_rect.y + (main_rect.height - m.typography.body.line_height) * 0.5, (main_rect.max_x() - pad - text_x).max(0.0), m.typography.body.line_height);
    paint_text_styled(ctx, text_r, label, m.typography.body, main_style.text_color, TextAlign::Start, Some(1));
    let chev = centered_square(arrow_rect, m.icon.chevron);
    ctx.declare(chev).icon(m.icons.dropdown_arrow, arrow_style.icon_color, Some(m.icon.chevron)).finish();
    paint_split_divider(ctx, theme, main_rect.max_x(), rect, (rect.height - 8.0).max(8.0));
    record(super::ElementKind::Button, main_rect, Some(label));
    record(super::ElementKind::Icon, icon_r, Some(icon));
    record(super::ElementKind::TextRun, text_r, Some(label));
    record(super::ElementKind::Button, arrow_rect, None);
    record(super::ElementKind::Icon, chev, Some(m.icons.dropdown_arrow));
    (main_rect, arrow_rect)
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
        let ink = if state.contains(Interaction::SELECTED) { fg } else { fg.with_alpha(fg.0[3] * m.form.choice_icon_alpha) };
        ctx.declare(ir).icon(icon, ink, None).finish();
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
    key: impl std::hash::Hash,
    rect: Rect,
    icon: &'static str,
    label: &str,
    state: Interaction,
) -> (Rect, Rect) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let selected = state.contains(Interaction::SELECTED);
    ctx.press_surface(("filter-type", key), rect, state, theme.press(), |ctx, state| paint_icon_label_row(
        ctx,
        theme,
        IconLabelRow {
            rect,
            icon_x: m.spacing.xl,
            icon_sz: m.icon.md,
            icon,
            icon_tint: if selected { c.accent } else { c.text },
            text_x: Span::Fill { before: m.spacing.xl + m.icon.md + m.spacing.md, after: m.spacing.lg, min: 16.0 },
            text_y: Span::Center { size: m.typography.body.line_height },
            label,
            text_style: m.typography.body,
            text_col: c.text,
            align: TextAlign::Start,
            max_lines: 1,
            state,
        },
    ))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GradientBarGeometry {
    pub rect: Rect,
    pub hit_rect: Rect,
    pub track: layer_ui::GradientTrack,
    pub inset_stops: bool,
}

const GRADIENT_BAR_HEIGHT: f32 = 28.0;
const GRADIENT_BAR_INSET_STRIP_H: f32 = 14.0;
const GRADIENT_BAR_INSET_HANDLE: f32 = 12.0;

impl GradientBarGeometry {
    pub fn new(rect: Rect) -> Self {
        use layer_ui::GradientTrack as Track;
        Self { rect, hit_rect: Rect::new(rect.x, rect.y, rect.width, rect.height + Track::INSET + Track::HIT_RADIUS), track: Track::new(rect.width), inset_stops: false }
    }
    pub fn inset(rect: Rect) -> Self {
        let inset = layer_ui::GradientTrack::INSET;
        let strip_h = GRADIENT_BAR_INSET_STRIP_H.min(rect.height);
        let strip = Rect::new(rect.x + inset, rect.y + 1.0, (rect.width - inset * 2.0).max(1.0), strip_h);
        Self { rect: strip, hit_rect: rect, track: layer_ui::GradientTrack::new(rect.width), inset_stops: true }
    }
    pub fn stop_rect(self, position: f32) -> Rect {
        use layer_ui::GradientTrack as Track;
        let x = self.hit_rect.x + self.track.x(position);
        if self.inset_stops {
            let y = (self.hit_rect.max_y() - GRADIENT_BAR_INSET_HANDLE - 1.5).max(self.hit_rect.y);
            return Rect::new(x - GRADIENT_BAR_INSET_HANDLE * 0.5, y, GRADIENT_BAR_INSET_HANDLE, GRADIENT_BAR_INSET_HANDLE);
        }
        let y = self.rect.max_y() + Track::INSET;
        Rect::new(x - Track::HIT_RADIUS, y - Track::HIT_RADIUS, 2. * Track::HIT_RADIUS, 2. * Track::HIT_RADIUS)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GradientEditorLayout {
    pub label: Rect,
    pub interpolation: Rect,
    pub reverse: Rect,
    pub reset: Rect,
    pub bar: GradientBarGeometry,
    pub position: Rect,
    pub remove: Rect,
    pub color: Rect,
    pub bucket: Rect,
}

pub fn gradient_editor_height(m: &CapyMetrics) -> f32 {
    m.typography.label.line_height + m.control_height * 2.0 + GRADIENT_BAR_HEIGHT
        + layer_ui::GradientTrack::INSET + layer_ui::GradientTrack::HIT_RADIUS + m.spacing.sm * 3.0 + m.spacing.md
}

impl GradientEditorLayout {
    pub fn compute(rect: Rect, m: &CapyMetrics) -> Self {
        let gap = m.spacing.sm;
        let h = m.control_height;
        let button = h.min(((rect.width - gap * 3.0) / 4.0).max(0.0));
        let label = Rect::new(rect.x, rect.y, rect.width, m.typography.label.line_height);
        let top = label.max_y() + gap;
        let reset = Rect::new(rect.max_x() - button, top, button, h);
        let reverse = Rect::new(reset.x - gap - button, top, button, h);
        let interpolation = Rect::new(rect.x, top, (reverse.x - gap - rect.x).max(0.0), h);
        let bar = GradientBarGeometry::new(Rect::new(rect.x, interpolation.max_y() + gap, rect.width, GRADIENT_BAR_HEIGHT));
        let bottom = bar.hit_rect.max_y() + gap;
        let bucket = Rect::new(rect.max_x() - button, bottom, button, h);
        let color = Rect::new(bucket.x - gap - button, bottom, button, h);
        let remove = Rect::new(color.x - gap - button, bottom, button, h);
        let position = Rect::new(rect.x, bottom, (remove.x - gap - rect.x).max(0.0), h);
        Self { label, interpolation, reverse, reset, bar, position, remove, color, bucket }
    }
}

pub fn paint_gradient_bar<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    radii: Radii,
    gradient: &GradientDefinition,
    selected_stop: Option<usize>,
    interaction: Interaction,
) {
    paint_gradient_bar_geometry(ctx, theme, GradientBarGeometry::new(rect), radii, gradient, selected_stop, interaction);
}

pub fn paint_gradient_bar_geometry<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    geometry: GradientBarGeometry,
    radii: Radii,
    gradient: &GradientDefinition,
    selected_stop: Option<usize>,
    interaction: Interaction,
) {
    let rect = geometry.rect;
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
        ColorMixSpace::LinearRgb | ColorMixSpace::Paint => GradientInterpolation::LinearRgb,
        ColorMixSpace::Classic => GradientInterpolation::Classic,
    };
    let strip_radii = if geometry.inset_stops { Radii::uniform(radii.0[0].min(4.0)) } else { radii };
    ctx.push_cmd(gradient_bar_cmd(GradientBarDraw {
        rect,
        radii: strip_radii,
        stops: &stops,
        interpolation,
        checker_cell: TRANSPARENCY_CHECKER_CELL,
        transform: ctx.transform,
        clip: ctx.clip,
        effect: ctx.effect,
    }));
    let focus = interaction.is_focus_visible().then_some(ctk::FocusRing { color: if theme.high_contrast { theme.palette.text } else { theme.palette.accent }, width: theme.metrics.border.thumb, offset: theme.metrics.border.thumb });
    ctx.declare(rect).radius(strip_radii.0[0]).border(theme.std_border(theme.palette.border)).focus_ring(focus).finish();
    if let Some(selected) = selected_stop {
        if geometry.inset_stops {
            let order = (0..stops.len()).filter(|&i| i != selected).chain((selected < stops.len()).then_some(selected));
            for i in order {
                let stop = &gradient.stops[i];
                let r = geometry.stop_rect(stops[i].position);
                let fill = Color(crate::theme::srgb_from_rgb_color(stop.color))
                    .with_alpha(stop.color.rgba[3].clamp(0.0, 1.0));
                let is_sel = i == selected;
                let outline = if is_sel {
                    if theme.high_contrast { theme.palette.text } else { theme.palette.accent }
                } else {
                    theme.palette.marker_inner_ring
                };
                let border = ctk::Border::new(outline, if is_sel { theme.metrics.border.thumb } else { theme.metrics.border.emphasis });
                let shadow = ctk::Shadow { color: theme.palette.marker_outer_ring, offset: [0.0, 1.0], blur_radius: 2.0 };
                ctx.declare(r).radius(theme.metrics.radius.sm).fill(fill).border(border).shadow(shadow).finish();
            }
        } else {
            for (i, stop) in stops.iter().enumerate() {
                let stop_r = geometry.stop_rect(stop.position);
                let (cx, cy) = (stop_r.x + stop_r.width * 0.5, stop_r.y + stop_r.height * 0.5);
                let rad = if i == selected { 4.0 } else { 2.5 };
                let fill = if i == selected { theme.palette.accent } else { theme.palette.text };
                let r = Rect::new(cx - rad, cy - rad, rad * 2.0, rad * 2.0);
                ctx.declare(r).circle().fill(fill).finish();
            }
        }
    }
}

const MIN_BESIDE_WIDTH: f32 = 160.0;


pub(crate) fn measure_text_width_shared(text: &str, style: TypeStyle) -> f32 {
    let req = TextMeasureRequest::new(
        text,
        TextStyle::new(style.size)
            .with_weight(style.weight)
            .with_line_height(Some(style.line_height / style.size.max(1.0))),
    );
    with_shared_measurer(|m| m.measure(req).width)
}

enum SubRows {
    Uniform { list: ctk::VirtualList, total_h: f32 },
    Mixed(Vec<(f32, f32)>),
}

impl SubRows {
    fn new(subtools: &[ToolSetItem], preview_h: f32, plain_h: f32, spacing: f32) -> Self {
        let count = subtools.len();
        let preview_count = subtools.iter().filter(|i| i.preview.is_some()).count();
        if preview_count == 0 || preview_count == count {
            let row_h = if preview_count > 0 { preview_h } else { plain_h };
            let total_h = count as f32 * row_h + count.saturating_sub(1) as f32 * spacing;
            return Self::Uniform { list: ctk::VirtualList::new(count, row_h + spacing, row_h), total_h };
        }
        let mut y = 0.0;
        let rows = subtools.iter().map(|item| {
            let h = if item.preview.is_some() { preview_h } else { plain_h };
            let span = (y, h);
            y += h + spacing;
            span
        }).collect();
        Self::Mixed(rows)
    }

    fn row(&self, width: f32, index: usize) -> Rect {
        match self {
            Self::Uniform { list, .. } => list.row(width, index),
            Self::Mixed(rows) => {
                let (y, h) = rows[index];
                Rect::new(0.0, y, width, h)
            }
        }
    }

    fn rows(&self, top: f32, viewport_height: f32) -> std::ops::Range<usize> {
        match self {
            Self::Uniform { list, .. } => list.rows(top, viewport_height),
            Self::Mixed(rows) => {
                let start = rows.partition_point(|&(y, h)| top + y + h <= 0.0);
                let end = rows.partition_point(|&(y, _)| top + y < viewport_height);
                start..end.max(start)
            }
        }
    }

    fn total_height(&self) -> f32 {
        match self {
            Self::Uniform { total_h, .. } => *total_h,
            Self::Mixed(rows) => rows.last().map_or(0.0, |&(y, h)| y + h),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolSetMenuChip<'a> { Library(&'a str), More(&'a str) }

impl<'a> ToolSetMenuChip<'a> {
    fn text(self, m: &CapyMetrics) -> (&'a str, TypeStyle) {
        match self {
            Self::Library(name) => (name, m.typography.header),
            Self::More(label) => (label, m.typography.body),
        }
    }
    fn arrow_width(self, m: &CapyMetrics) -> f32 { if matches!(self, Self::Library(_)) { m.spacing.sm + m.icon.chevron } else { 0.0 } }
}

pub struct ToolSetLayout {
    pub col_widths: Vec<f32>,
    pub group_row_h: f32,
    pub group_gap: f32,
    pub groups_block_h: f32,
    pub has_divider: bool,
    pub divider_gap: f32,
    pub groups_h: f32,
    pub sub_row_h: f32,
    pub sub_stride: f32,
    pub sub_count: usize,
    sub_rows: SubRows,
    natural: Vec<f32>,
    first_row: Vec<f32>,
    flow: OverflowRows,
    most_rows: usize,
    sets_stay: bool,
}

impl ToolSetLayout {
    fn compute(
        pres: &ToolSetPresentation<'_>,
        width: f32,
        available_height: Option<f32>,
        m: &CapyMetrics,
        mut measure: impl FnMut(&str, TypeStyle) -> f32,
    ) -> Self {
        let scaled = m.drawer.tile_scale.is_some();
        let group_height = if scaled { m.drawer.set_row_height } else { pres.group_height };
        let plain_height = if scaled { m.drawer.set_row_height } else { pres.plain_height };
        let spacing = if scaled { m.drawer.set_row_gap } else { pres.spacing };
        let gap = if scaled { m.spacing.md } else { pres.gap };
        let extra = m.icon.md + m.spacing.md * 2.0 + m.spacing.sm * 2.0;
        let library = pres.library.map(|name| {
            let chip = ToolSetMenuChip::Library(name);
            let (label, style) = chip.text(m);
            measure(label, style).ceil() + chip.arrow_width(m) + m.spacing.md * 2.0
        });
        let selected = pres.groups.iter().position(|group| group.selected);
        let shown = pres.rows.map_or(pres.groups.len(), |rows| {
            pres.groups.len().min(rows.count.max(1).saturating_mul(layer_ui::TOOL_SET_COLUMNS))
        });
        let chips = (0..shown).map(|index| if index + 1 == shown { selected.map_or(index, |selected| selected.max(index)) } else { index });
        let natural: Vec<f32> = library
            .into_iter()
            .chain(chips.map(|index| (measure(pres.groups[index].label.as_ref(), m.typography.body) + extra).max(m.control_height)))
            .collect();
        let mut col_widths = tool_set_columns(width, &natural, pres.groups_are_rows);
        if pres.rows.is_some() && natural.len() > col_widths.len() * layer_ui::TOOL_SET_ROWS {
            let half = ((width - spacing) * 0.5).floor().max(extra + m.control_height * 2.0);
            let fitted: Vec<f32> = natural.iter().map(|chip| chip.min(half)).collect();
            col_widths = tool_set_columns(width, &fitted, pres.groups_are_rows);
        }
        let count = pres.subtools.len();
        let [preview_min, preview_natural] = TOOL_PREVIEW_METRICS.heights(m.control_height);
        let place_rows = |rows| OverflowRows::place(col_widths.len(), rows, pres.library.is_some(), pres.groups.len(), selected);
        let heights = |flow: &OverflowRows| {
            let block = stacked(flow.rows(), group_height, spacing);
            let divider = if block > 0.0 && count > 0 { gap * 2.0 + m.spacing.separator } else { 0.0 };
            (block, block + divider)
        };
        let least = |brushes: usize| SubRows::new(&pres.subtools[..brushes.min(count)], preview_min, plain_height, spacing).total_height();
        let fits = |rows: usize, brushes: usize| available_height.is_some_and(|height| heights(&place_rows(Some(rows))).1 + least(brushes) <= height);
        let all_rows = place_rows(None).all_rows;
        let max_fit = available_height.map_or(0, |height| (height / (group_height + spacing).max(1.0)).ceil().max(0.0) as usize);
        let staying = pres.rows.filter(|_| count > 0 && all_rows > 0).and_then(|rows| {
            (1..=rows.count.clamp(1, all_rows).min(max_fit)).rev().find(|&n| fits(n, if n > 1 { rows.whole_brushes } else { 1 }))
        });
        let most_rows = staying.map_or(all_rows, |rows| (rows..=all_rows).take_while(|&n| fits(n, 1)).last().unwrap_or(rows));
        let flow = place_rows(staying.or(pres.rows.map(|rows| rows.count.clamp(1, all_rows.max(1)))));
        let mut first_row = col_widths.clone();
        if flow.cells.first() == Some(&OverflowCell::Lead)
            && let (Some(library), [lead, rest @ ..]) = (library, &mut first_row[..])
            && library > *lead
            && !rest.is_empty()
        {
            let others = rest.len() as f32;
            let room = rest.iter().sum::<f32>() / others - extra - m.control_height;
            let each = ((library - *lead) / others).ceil().min(room.floor()).max(0.0);
            *lead += each * others;
            for chip in rest { *chip -= each; }
        }
        let (groups_block_h, groups_h) = heights(&flow);
        let has_divider = groups_h > groups_block_h;
        let preview_count = pres.subtools.iter().filter(|i| i.preview.is_some()).count();
        let plain_count = count - preview_count;
        let gaps = count.saturating_sub(1) as f32 * spacing;
        let sub_row_h = if preview_count > 0 {
            let plain_h = plain_count as f32 * plain_height;
            available_height.map_or(preview_natural, |height| {
                ((height - groups_h - gaps - plain_h) / preview_count as f32).clamp(preview_min, preview_natural)
            })
        } else {
            plain_height
        };
        let sub_rows = SubRows::new(pres.subtools, sub_row_h, plain_height, spacing);
        Self {
            col_widths,
            group_row_h: group_height,
            group_gap: spacing,
            groups_block_h,
            has_divider,
            divider_gap: gap,
            groups_h,
            sub_row_h,
            sub_stride: sub_row_h + spacing,
            sub_count: count,
            sub_rows,
            natural,
            first_row,
            flow,
            most_rows,
            sets_stay: staying.is_some(),
        }
    }

    pub fn measure_shared(pres: &ToolSetPresentation<'_>, width: f32, m: &CapyMetrics) -> Self {
        Self::compute(pres, width, None, m, measure_text_width_shared)
    }

    fn cell_rect(&self, origin: Rect, idx: usize) -> Rect {
        let cols = self.col_widths.len().max(1);
        let col = idx % cols;
        let row = idx / cols;
        let widths = if row == 0 { &self.first_row } else { &self.col_widths };
        let x = origin.x
            + widths[..col].iter().sum::<f32>()
            + col as f32 * self.group_gap;
        let y = origin.y + row as f32 * (self.group_row_h + self.group_gap);
        Rect::new(x, y, widths[col], self.group_row_h)
    }

    fn splitter(&self) -> Option<Splitter> {
        let [least, most, value] = [self.flow.least_rows(), self.most_rows.max(self.flow.rows()), self.flow.rows()].map(|rows| rows as f32);
        (self.sets_stay && most > least && self.has_divider).then_some(Splitter {
            axis: ctk::GestureAxis::Vertical, value, range: [least, most], step: 1.0, pitch: self.group_row_h + self.group_gap,
            double_click: Some(if value > least { least } else { least + 1.0 }),
        })
    }

    pub fn divider_rect(&self, origin: Rect, m: &CapyMetrics) -> Rect {
        place(
            origin,
            Span::Fill {
                before: m.spacing.sm,
                after: m.spacing.lg - m.spacing.sm,
                min: bm::SEPARATOR_MIN_WIDTH,
            },
            Span::start(self.groups_block_h + self.divider_gap, m.spacing.separator),
        )
    }

    pub fn content_height(&self) -> f32 {
        self.groups_h + self.sub_rows.total_height()
    }
}

const TOOL_SET_GROUP_NODES: usize = 128;
const TOOL_SET_SUBTOOL_NODES: usize = 512;

pub struct ToolSetMounted<'a> {
    pres: ToolSetPresentation<'a>,
    pub viewport: Option<Rect>,
    pub sets_stay: bool,
    body: Rect,
    content: Rect,
    layout: Option<ToolSetLayout>,
    pub exposes: bool,
}
pub enum ToolSetPart<'a> {
    Choice(ToolSetChoice<'a>),
    Library { rect: Rect, name: &'a str, cut: bool },
    More { rect: Rect, hidden: usize },
    Divider { line: Rect, grip: Option<(Rect, Splitter)> },
}
#[derive(Clone, Copy)]
pub struct ToolSetChoice<'a> {
    pub item: &'a ToolSetItem,
    pub index: usize,
    group_rows: Option<bool>,
    pub rect: Option<Rect>,
    pub visible: bool,
    pub cut: bool,
    pub has_node: bool,
    pub declares: bool,
}
impl ToolSetChoice<'_> {
    pub fn group(self) -> bool { self.group_rows.is_some() }
    pub fn key(self) -> u64 { ctk::hash_key((if self.group() { 1u8 } else { 2u8 }, self.index)) }
    pub fn preview(self) -> Option<u32> { (!self.group()).then_some(self.item.preview).flatten() }
    pub fn node(self, loc: &Localizer, bounds: Option<Rect>) -> accesskit::Node {
        let item = self.item;
        let prefix = if self.group() { "tool-group" } else { "tool-subtool" };
        let role = if self.group() && !item.enabled && item.set_key().is_some() {
            accesskit::Role::ListItem
        } else {
            accesskit::Role::Button
        };
        let mut node = ctk::a11y::labeled_node(role, format!("{prefix}-{}", self.index), item.label.as_ref(), bounds);
        if item.selected { node.set_state_description(loc.text(layer_ui::MessageId::NATIVE_SEARCH_SELECTED).as_ref()); }
        if let Some(reason) = item.disabled_reason.as_deref() { node.set_description(reason); }
        if item.enabled && (item.set_key().is_some() || item.preview.is_some()) {
            node.add_action(accesskit::Action::ShowContextMenu);
        }
        ctk::a11y::set_click_enabled(&mut node, item.enabled);
        node
    }
    pub fn paint<T, O>(self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, state: Interaction,
        swatch: Option<BrushSwatchTexture>, mut record: impl FnMut(super::ElementKind, Rect, Option<&str>)) {
        use super::ElementKind as E;
        let (item, rect) = (self.item, self.rect.expect("visible measured choice"));
        let state = state.with(Interaction::SELECTED, item.selected).with(Interaction::DISABLED, !item.enabled);
        let unavailable = item.enabled && item.disabled_reason.is_some();
        let (icon, label) = (item.icon, item.label.as_ref());
        let (kind, (ir, tr)) = if self.group_rows.is_none() && item.preview.is_some() {
            let row = paint_brush_preview_row(ctx, theme, BrushPreviewRowSpec { key: ctk::hash_key(("tool-set-brush", item.preview)), rect, icon, label, swatch, erase_cutout: false, changed: item.changed, unavailable, state, library: None });
            (E::ListRow, (row.icon_rect, row.label_rect))
        } else {
            let press_state = state.with(Interaction::DISABLED, state.is_disabled() || unavailable);
            ctx.press_surface(("tool-set-choice", self.key()), rect, press_state, theme.press(), |ctx, effective| {
                let state = state.with(Interaction::PRESSED, effective.is_pressed() || state.is_menu_open());
                match self.group_rows {
                    Some(true) => (E::ListRow, paint_tool_set_row_styled(ctx, theme, rect, icon, label, state, 2, unavailable, item.changed)),
                    Some(false) => (E::Button, paint_brush_group_chip(ctx, theme, rect, icon, label, state, unavailable)),
                    None => (E::ListRow, paint_tool_set_row_styled(ctx, theme, rect, icon, label, state, if rect.height >= 40.0 { 2 } else { 1 }, unavailable, item.changed)),
                }
            })
        };
        record(kind, rect, Some(label));
        if ir.width > 0.0 && ir.height > 0.0 {
            record(E::Icon, ir, Some(icon));
        }
        record(E::TextRun, tr, Some(label));
    }
}
impl<'a> ToolSetMounted<'a> {
    pub fn new(body: Rect, panel: Panel, pres: ToolSetPresentation<'a>, m: &CapyMetrics, measure: impl FnMut(&str, TypeStyle) -> f32) -> Self {
        let shown = body.width >= bm::MIN_BODY_SIZE && body.height >= bm::MIN_BODY_SIZE;
        let inset = Span::inset(m.spacing.panel_inset, bm::MIN_VIEWPORT_SIZE);
        let content = place(body, inset, inset);
        let layout = shown.then(|| ToolSetLayout::compute(&pres, content.width, Some(content.height), m, measure));
        let sets_stay = layout.as_ref().is_some_and(|l| l.sets_stay);
        let viewport = layout.as_ref().map(|l| {
            let top = if sets_stay { l.divider_rect(content, m).max_y() } else { body.y };
            Rect::new(body.x, top, body.width, body.max_y() - top)
        });
        Self { pres, viewport, sets_stay, body, content, layout, exposes: matches!(panel, Panel::Brushes | Panel::Tools) }
    }
    pub fn content_height(&self) -> f32 {
        self.layout.as_ref().zip(self.viewport).map_or(0., |(l, vp)| {
            self.content.y + l.content_height() + (self.body.max_y() - self.content.max_y()) - vp.y
        })
    }
    pub fn subtool_rect(&self, index: usize) -> Option<Rect> {
        let l = self.layout.as_ref()?;
        (index < l.sub_count).then(|| {
            l.sub_rows
                .row(self.content.width, index)
                .translate(self.content.x, self.content.y + l.groups_h)
        })
    }
    pub fn list_node(&self, loc: &Localizer) -> accesskit::Node {
        ctk::a11y::labeled_node(accesskit::Role::List, "", loc.text(layer_ui::MessageId::WORKSPACE_PANEL_BRUSHES).as_ref(), self.viewport)
    }
    pub fn visit_sets(&self, scroll_y: f32, declares: bool, m: &CapyMetrics, mut visit: impl FnMut(ToolSetPart<'a>)) {
        let Some(l) = &self.layout else { return };
        let lead = usize::from(self.pres.library.is_some());
        let cells = if l.col_widths.is_empty() { &[] } else { &l.flow.cells[..] };
        for (place, &cell) in cells.iter().enumerate() {
            let rect = l.cell_rect(self.content, place);
            let visible = ctk::in_scroll_hit_range(rect.translate(0.0, -scroll_y), self.body);
            let cut = |chip: usize| l.natural.get(chip).or_else(|| l.natural.last()).is_some_and(|&w| w > rect.width);
            match cell {
                OverflowCell::Item(index) => {
                    let has_node = self.exposes && (visible || index < TOOL_SET_GROUP_NODES);
                    let declares = has_node && declares;
                    if !visible && !declares { continue; }
                    visit(ToolSetPart::Choice(ToolSetChoice {
                        item: &self.pres.groups[index], index, group_rows: Some(self.pres.groups_are_rows),
                        rect: Some(rect), visible, cut: cut(index + lead), has_node, declares,
                    }));
                }
                OverflowCell::Lead if visible || declares => visit(ToolSetPart::Library { rect, name: self.pres.library.expect("a lead cell has a library"), cut: cut(0) }),
                OverflowCell::More(hidden) if visible || declares => visit(ToolSetPart::More { rect, hidden }),
                _ => {}
            }
        }
        if l.has_divider {
            let line = l.divider_rect(self.content, m);
            let grip = l.splitter().map(|splitter| (Rect::new(self.content.x, line.y - l.divider_gap, self.content.width, line.height + l.divider_gap * 2.0), splitter));
            visit(ToolSetPart::Divider { line, grip });
        }
    }

    pub fn visit_brushes(&self, scroll_y: f32, declares: bool, mut visit: impl FnMut(ToolSetChoice<'a>)) {
        let geometry = self.layout.as_ref().zip(self.viewport);
        let visible = geometry.map_or(0..0, |(l, vp)| l.sub_rows.rows(l.groups_h + self.content.y - vp.y - scroll_y, vp.height));
        let count = if self.exposes && declares { self.pres.subtools.len().min(TOOL_SET_SUBTOOL_NODES) } else { 0 };
        for index in (0..count).chain(visible.start.max(count)..visible.end) {
            let is_visible = visible.contains(&index);
            visit(ToolSetChoice {
                item: &self.pres.subtools[index], index, group_rows: None, rect: self.subtool_rect(index), visible: is_visible, cut: false,
                has_node: self.exposes && (is_visible || index < TOOL_SET_SUBTOOL_NODES), declares: index < count,
            });
        }
    }
}

#[derive(Clone, Copy)]
pub enum ToolChoices<'a> {
    Items(&'a [ToolSetItem]),
    Panel(&'a [ToolPanelCommand]),
    One(ToolChoiceItem<'a>),
}

impl<'a> ToolChoices<'a> {
    pub fn iter(self) -> impl Iterator<Item = ToolChoiceItem<'a>> + Clone {
        let len = match self { Self::Items(v) => v.len(), Self::Panel(v) => v.len(), Self::One(_) => 1 };
        (0..len).map(move |i| match self {
            Self::Items(items) => ToolChoiceItem::Choice(&items[i]),
            Self::Panel(items) => ToolChoiceItem::Panel(&items[i]),
            Self::One(choice) => choice,
        }).filter(|choice| choice.visible())
    }
}

#[derive(Clone, Copy)]
pub enum ToolNumberStyle {
    Panel,
    Inline,
    Compact { vertical: bool, icon: &'static str },
    Bar { icon: Option<&'static str> },
    ColorTrack(layer_ui::ColorTrackKind),
}

impl ToolNumberStyle {
    pub fn is_bar(self) -> bool {
        matches!(self, Self::Bar { .. })
    }

    pub fn is_color_track(self) -> bool {
        matches!(self, Self::ColorTrack(_))
    }
}

pub enum ToolField<'a> {
    Text(&'a str, TextRole),
    Caption(&'a str, &'a layer_ui::ToolPanelReset),
    Number(&'a ToolSetting, ToolNumberStyle, Option<&'a layer_ui::ToolPanelReset>),
    Count(&'a ToolSetting),
    Range(&'a str, [&'a ToolSetting; 2], bool),
    Gradient(&'a PropertyControl),
    Buttons(ToolChoices<'a>, ToolControlStyle, u8),
    Menu(&'a str, ToolChoices<'a>, u8, CapyMenuButton),
    BarChoice { id: &'static str, label: &'a str, face: layer_ui::CanvasBarFace, items: &'a [ToolSetItem], icon: Option<&'static str> },
    BarAction { state: &'a CommandState, checkable: bool, menu: Option<&'a layer_ui::ContextMenu> },
    Choices(Vec<&'a ToolPanelChoice>),
    SelectMenu(&'a str),
}

pub struct ToolSettingsList<'a> {
    rows: &'a [ToolPanelRow],
    width: f32,
    gap: f32,
    metrics: &'a CapyMetrics,
    title: Option<&'a str>,
}

fn choice_untitled(row: &ToolPanelRow, title: Option<&str>) -> bool {
    matches!(
        row,
        ToolPanelRow::Option(ToolOption::Choice { label, segmented: false, columns: None, .. }, None)
            if title == Some(label.as_ref())
    )
}

impl<'a> ToolSettingsList<'a> {
    pub fn viewport(body: Rect, m: &CapyMetrics) -> Option<Rect> {
        (body.width >= tsm::MIN_BODY_SIZE && body.height >= tsm::MIN_BODY_SIZE).then(||
            place(body, Span::inset(m.spacing.panel_inset, tsm::MIN_VIEWPORT_WIDTH), Span::inset(m.spacing.panel_inset, tsm::MIN_VIEWPORT_HEIGHT)))
    }

    pub fn new(rows: &'a [ToolPanelRow], width: f32, metrics: &'a CapyMetrics) -> Self {
        Self { rows, width, gap: metrics.spacing.sm, metrics, title: None }
    }

    pub fn with_title(rows: &'a [ToolPanelRow], width: f32, metrics: &'a CapyMetrics, title: &'a str) -> Self {
        Self { rows, width, gap: metrics.spacing.sm, metrics, title: Some(title) }
    }

    fn row_extent(&self, row: &ToolPanelRow, top: f32) -> (f32, f32) {
        let height = if choice_untitled(row, self.title) {
            self.metrics.control_height
        } else {
            tool_row_height(row, self.width, self.metrics)
        };
        (height, top + height + self.gap)
    }

    pub fn height(&self) -> f32 {
        let total = self.rows.iter().fold(0., |top, row| self.row_extent(row, top).1);
        if self.rows.is_empty() { 0. } else { total - self.gap }
    }

    pub fn split_pinned_footer(
        &self,
        viewport: Rect,
    ) -> (Self, Rect, Option<(usize, &'a ToolPanelRow, Rect)>) {
        if self.height() <= viewport.height {
            return (Self::new(self.rows, self.width, self.metrics), viewport, None);
        }
        let Some(footer_row) = self.rows.last().filter(|row| {
            matches!(
                row,
                ToolPanelRow::Buttons {
                    row: layer_ui::ToolActionRow::Brush,
                    ..
                }
            )
        }) else {
            return (Self::new(self.rows, self.width, self.metrics), viewport, None);
        };
        let footer_h = tool_row_height(footer_row, viewport.width, self.metrics);
        let reserved = footer_h + self.gap;
        if viewport.height <= reserved + self.metrics.control_height {
            return (Self::new(self.rows, self.width, self.metrics), viewport, None);
        }
        let scroll_rect = Rect::new(
            viewport.x,
            viewport.y,
            viewport.width,
            viewport.height - reserved,
        );
        let footer_rect = Rect::new(
            viewport.x,
            scroll_rect.y + scroll_rect.height + self.gap,
            viewport.width,
            footer_h,
        );
        let split = self.rows.len() - 1;
        (
            Self::new(&self.rows[..split], scroll_rect.width, self.metrics),
            scroll_rect,
            Some((split, footer_row, footer_rect)),
        )
    }

    pub fn fields(&self, viewport: Rect, scroll: f32, mut visit: impl FnMut(usize, Rect, ToolField<'a>)) {
        const OVERSCAN: f32 = 80.;
        let mut top = 0.;
        for (i, row) in self.rows.iter().enumerate() {
            if top > scroll + viewport.height + OVERSCAN { break; }
            let (height, next_top) = self.row_extent(row, top);
            if top + height >= scroll - OVERSCAN {
                let rect = Rect::new(viewport.x, viewport.y + top, self.width, height);
                if let ToolPanelRow::Option(ToolOption::Choice { label, items, .. }, None) = row
                    && choice_untitled(row, self.title)
                {
                    visit(i, rect, ToolField::Menu(label, ToolChoices::Items(items), 5, CapyMenuButton::ChoiceField));
                } else {
                    place_tool_row(row, rect, self.metrics, |bounds, field| visit(i, bounds, field));
                }
            }
            top = next_top;
        }
    }
}

fn stacked(count: usize, size: f32, gap: f32) -> f32 {
    count as f32 * size + count.saturating_sub(1) as f32 * gap
}

fn number_style(entry: ToolPanelEntry) -> ToolNumberStyle {
    if entry == ToolPanelEntry::Slider { ToolNumberStyle::Panel } else { ToolNumberStyle::Inline }
}

pub fn tool_row_height(row: &ToolPanelRow, width: f32, m: &CapyMetrics) -> f32 {
    use ToolPanelRow as R;
    let gap = m.spacing.sm;
    let number_h = m.slider_row_height();
    let range_h = m.drawer_scaled(RANGE_ROW_HEIGHT);
    let btn_size = m.control_height;
    let segmented_h = m.drawer_scaled(tsm::SEGMENTED_HEIGHT);
    let choice_h = m.typography.label.line_height + btn_size;
    let measure_row_h = m.drawer_scaled(tsm::MEASURE_ROW_HEIGHT);
    match row {
        R::Heading { .. } => tsm::HEADING_HEIGHT,
        R::Number(_) => number_h,
        R::Range { .. } => range_h,
        R::Grid { choice: ToolOption::Choice { items, columns, .. }, numbers } => {
            let grid_h = stacked(items.len().div_ceil(columns.unwrap_or(1).max(1) as usize).max(1), btn_size, gap);
            let set_h = stacked(numbers.len(), number_h, gap);
            if width < MIN_BESIDE_WIDTH { grid_h + gap + set_h } else { grid_h.max(set_h) }
        }
        R::Grid { choice, .. } | R::Option(choice, _) => match choice {
            ToolOption::Choice { labeled: true, segmented: true, columns: None, .. } => btn_size,
            ToolOption::Choice { labeled: true, segmented: true, .. } | ToolOption::Choice { segmented: true, columns: None, .. } => segmented_h,
            ToolOption::Choice { columns: Some(cols), items, .. } =>
                tsm::HEADING_HEIGHT + stacked(items.len().div_ceil((*cols).max(1) as usize).max(1), btn_size, gap),
            ToolOption::Choice { .. } => choice_h,
            ToolOption::Checklist { label, items, .. } =>
                (if label.is_empty() { 0. } else { tsm::HEADING_HEIGHT + gap }) + stacked(items.len(), btn_size, gap),
            ToolOption::Gradient(_) => gradient_editor_height(m),
            ToolOption::Numeric(_) => number_h,
            ToolOption::Range { .. } => range_h,
            ToolOption::Action { .. } => btn_size,
            ToolOption::Button { .. } => btn_size,
            ToolOption::Property { .. } | ToolOption::Levels { .. } => 0.,
        },
        R::Sampler { source, .. } => (1 + usize::from(source.is_some())) as f32 * measure_row_h - gap,
        R::Modes { .. } | R::Buttons { .. } => segmented_h,
        R::SelectMenu { .. } => btn_size,
        R::Dropdown { .. } | R::Segmented { .. } => choice_h,
        R::Check(_) | R::Button(_) => btn_size,
    }
}

pub fn place_tool_row<'a>(row: &'a ToolPanelRow, rect: Rect, m: &CapyMetrics, mut field: impl FnMut(Rect, ToolField<'a>)) {
    use ToolField as F;
    use ToolPanelRow as R;
    let titled = |field: &mut dyn FnMut(Rect, ToolField<'a>), label: &'a str, height, reset: Option<&'a layer_ui::ToolPanelReset>| {
        if label.is_empty() { return rect; }
        let caption = place(rect, Span::FILL, Span::start(0.0, m.typography.sm.line_height));
        field(caption, reset.map_or(F::Text(label, TextRole::CaptionSecondary), |reset| F::Caption(label, reset)));
        Rect::new(rect.x, rect.y + m.typography.label.line_height, rect.width, height)
    };
    let segmented = ToolControlStyle::Segmented { vertical: false };
    let btn_size = m.control_height;
    match row {
        R::Heading { text, .. } => field(place(rect, Span::FILL, Span::start(tsm::HEADING_TOP_OFFSET, m.typography.sm.line_height)), F::Text(text, TextRole::SectionHeading)),
        R::Number(n) => field(rect, F::Number(&n.setting, number_style(n.entry), n.reset.as_ref())),
        R::Range { label, bounds, .. } => field(rect, F::Range(label, [&bounds[0].setting, &bounds[1].setting], false)),
        R::Grid { choice: ToolOption::Choice { items, columns: Some(columns), .. }, numbers } => {
            let (grid, slots) = beside_row_rects(rect, (*columns).max(1) as usize, items.len(), numbers.len(), m);
            field(grid, F::Buttons(ToolChoices::Items(items), ToolControlStyle::Grid { columns: *columns as usize }, 8));
            for (n, r) in numbers.iter().zip(slots) { field(r, F::Number(&n.setting, number_style(n.entry), n.reset.as_ref())); }
        }
        R::Grid { choice, .. } | R::Option(choice, _) => match choice {
            ToolOption::Choice { label, labeled, segmented: is_segmented, columns, items, .. } => {
                let reset = match row { R::Option(_, reset) => reset.as_ref(), _ => None };
                let choices = ToolChoices::Items(items);
                let (r, control) = if *is_segmented && columns.is_none() {
                    let r = if *labeled {
                        let (caption, buttons) = labeled_segmented_rects(rect, items.len(), m);
                        field(caption, F::Text(label, TextRole::Body));
                        buttons
                    } else { rect };
                    (r, F::Buttons(choices, segmented, 4))
                } else if let Some(columns) = columns {
                    let height = (rect.height - m.typography.label.line_height).max(btn_size);
                    (titled(&mut field, label, height, reset), F::Buttons(choices, ToolControlStyle::Grid { columns: *columns as usize }, 8))
                } else {
                    (titled(&mut field, label, btn_size, reset), F::Menu(label, choices, 5, CapyMenuButton::ChoiceField))
                };
                field(r, control);
            }
            ToolOption::Button { item, .. } => field(rect, F::Buttons(ToolChoices::One(ToolChoiceItem::Choice(item)), ToolControlStyle::Button, 3)),
            ToolOption::Checklist { label, items, .. } => {
                let top = if label.is_empty() { rect.y } else {
                    field(place(rect, Span::FILL, Span::start(tsm::HEADING_TOP_OFFSET, m.typography.sm.line_height)), F::Text(label, TextRole::Body));
                    rect.y + tsm::HEADING_HEIGHT + m.spacing.sm
                };
                for (i, item) in items.iter().enumerate() {
                    let r = Rect::new(rect.x, top + i as f32 * (btn_size + m.spacing.sm), rect.width, btn_size);
                    field(r, F::Buttons(ToolChoices::One(ToolChoiceItem::Choice(item)), ToolControlStyle::Check { compact: false }, 1));
                }
            }
            ToolOption::Gradient(control) => field(rect, F::Gradient(control)),
            ToolOption::Numeric(_) | ToolOption::Range { .. } | ToolOption::Action { .. } | ToolOption::Property { .. } | ToolOption::Levels { .. } => {}
        },
        R::Sampler { source, size } => field(rect, F::Choices(source.iter().chain([size]).collect())),
        R::Modes { items, .. } => field(rect, F::Buttons(ToolChoices::Panel(items), segmented, 7)),
        R::SelectMenu { label } => field(rect, F::SelectMenu(label)),
        R::Dropdown { label, items, reset, .. } => {
            let r = titled(&mut field, label, btn_size, reset.as_ref());
            field(r, F::Menu(label, ToolChoices::Panel(items), 6, CapyMenuButton::ChoiceField));
        }
        R::Segmented { label, items, reset, .. } => {
            let r = titled(&mut field, label, btn_size, reset.as_ref());
            field(r, F::Buttons(ToolChoices::Panel(items), segmented, 12));
        }
        R::Check(item) => field(rect, F::Buttons(ToolChoices::One(ToolChoiceItem::Panel(item)), ToolControlStyle::Check { compact: false }, 2)),
        R::Button(item) => field(rect, F::Buttons(ToolChoices::One(ToolChoiceItem::Panel(item)), ToolControlStyle::Button, 3)),
        R::Buttons { row, items } => field(rect, F::Buttons(ToolChoices::Panel(items), ToolControlStyle::ActionRow { kind: *row }, 9)),
    }
}

#[derive(Clone, Copy)]
pub struct ToolOptionsSlot {
    pub style: ToolOptionsStyle,
    pub tiles: layer_ui::TileStyle,
    pub axis: Axis,
    pub rect: Rect,
}

fn resolve_tool_option_choice(
    id: &str,
    face: layer_ui::CanvasBarFace,
    segmented: bool,
    items: &[ToolSetItem],
) -> Option<layer_ui::CanvasBarFace> {
    use layer_ui::CanvasBarFace as Face;
    match face {
        Face::ToneStrip if items.len() > 1 => Some(Face::ToneStrip),
        Face::Toggle if items.len() == 2 => Some(Face::Toggle),
        Face::ChoiceIcon => Some(Face::ChoiceIcon),
        Face::ChoiceMode if matches!(id, "figure-mode" | "vector-eraser-mode" | "selection-mode") && items.len() > 1 => Some(Face::ChoiceMode),
        Face::ChoiceWord => Some(Face::ChoiceWord),
        _ if segmented && items.len() > 1 => None,
        _ => Some(Face::ChoiceWord),
    }
}

fn pinned_action_index(options: &[ToolOption]) -> Option<usize> {
    options.iter().position(|o| matches!(o, ToolOption::Action { menu: Some(_), .. }))
}

pub fn place_tool_options<'a>(
    options: &'a [ToolOption], slot: ToolOptionsSlot, theme: &CapyTheme, loc: &Localizer,
    mut place: impl FnMut(usize, Rect, ToolField<'a>),
) -> Rect {
    use layer_ui::CanvasBarFace as Face;
    use ToolField as F;
    let ToolOptionsSlot { style, tiles, axis, rect } = slot;
    let m = &theme.metrics;
    let vertical = axis == Axis::Vertical;
    let button = tiles.size();
    let sizes = tool_options_slot_sizes_for(options, style, axis, rect, button[1], theme, loc);
    let mut fit = layer_ui::tool_options_layout(rect.width, rect.height, axis, &sizes, button, tiles.gap());
    let pinned_idx = pinned_action_index(options);
    if let Some(idx) = pinned_idx {
        fit.pin_trailing(idx, sizes[idx], axis, tiles.gap());
    }
    for (i, (option, slot)) in options.iter().zip(fit.fields).enumerate() {
        let Some(slot) = slot else { continue };
        let r = bounds_to_rect(slot).translate(rect.x, rect.y);
        let inset = |min| Rect::new(r.x, r.y + m.spacing.sm, r.width, (r.height - m.spacing.lg).max(min));
        let bar_row = ctk::place(r, Span::FILL, Span::Center { size: r.height.min(m.tile_size) });
        let face = layer_ui::tool_option_face(option);
        let id = layer_ui::option_setting_id(option).unwrap_or("");
        let (r, field) = match option {
            ToolOption::Numeric(s) if vertical || !style.sliders => (r, F::Number(s, ToolNumberStyle::Compact { vertical, icon: layer_ui::tool_setting_icon(s.id) }, None)),
            ToolOption::Numeric(s) if face == Face::Count => (bar_row, F::Count(s)),
            ToolOption::Numeric(s) => (r, F::Number(s, ToolNumberStyle::Bar { icon: (!style.text).then(|| layer_ui::tool_setting_icon(s.id)) }, None)),
            ToolOption::Range { label, bounds: [lo, hi], .. } => (if vertical { r } else { super::header::canvas_bar_control_rect(r, theme) }, F::Range(label, [lo, hi], vertical)),
            ToolOption::Choice { segmented: true, items, .. } if vertical => (r, F::Buttons(ToolChoices::Items(items), ToolControlStyle::Segmented { vertical: items.len() > 1 && r.height > r.width }, 1)),
            ToolOption::Choice { label, items, .. } if vertical => (inset(tbm::OPTION_BTN_MIN_HEIGHT), F::Menu(label, ToolChoices::Items(items), 3, CapyMenuButton::VerticalChoice)),
            ToolOption::Choice { id, label, segmented, items, .. } => match resolve_tool_option_choice(id, face, *segmented, items) {
                None => (super::header::canvas_bar_control_rect(r, theme), F::Buttons(ToolChoices::Items(items), ToolControlStyle::Segmented { vertical: false }, 1)),
                Some(Face::ChoiceWord) => (super::header::canvas_bar_control_rect(r, theme), F::Menu(label, ToolChoices::Items(items), 3, CapyMenuButton::ChoiceField)),
                Some(face) => {
                    let icon = layer_ui::tool_option_icon(id, option);
                    let tile_slot = matches!(face, Face::ToneStrip | Face::ChoiceMode | Face::Toggle)
                        || (face == Face::ChoiceIcon && icon.is_some());
                    (if tile_slot { bar_row } else { r }, F::BarChoice { id, label, face, items, icon })
                }
            },
            ToolOption::Checklist { items, .. } => (if vertical { r } else { super::header::canvas_bar_control_rect(r, theme) }, F::Buttons(ToolChoices::Items(items), ToolControlStyle::Check { compact: true }, 4)),
            ToolOption::Button { item, .. } => (if vertical { inset(tbm::OPTION_BTN_MIN_HEIGHT) } else { super::header::canvas_bar_control_rect(r, theme) }, F::Buttons(ToolChoices::One(ToolChoiceItem::Choice(item)), ToolControlStyle::Button, 3)),
            ToolOption::Gradient(control) => (if vertical { inset(tbm::OPTION_BTN_MIN_HEIGHT) } else { super::header::canvas_bar_control_rect(r, theme) }, F::Gradient(control)),
            ToolOption::Action { state, checkable, menu: None } if vertical => {
                let s = if *checkable && state.icon.is_none() { ToolControlStyle::Check { compact: true } } else { ToolControlStyle::Button };
                (inset(tbm::OPTION_BTN_MIN_HEIGHT), F::Buttons(ToolChoices::One(ToolChoiceItem::Command(state)), s, 2))
            }
            ToolOption::Action { state, checkable, menu: None } if *checkable && layer_ui::tool_option_icon(id, option).is_none() => {
                (super::header::canvas_bar_control_rect(r, theme), F::Buttons(ToolChoices::One(ToolChoiceItem::Command(state)), ToolControlStyle::Check { compact: true }, 2))
            }
            ToolOption::Action { state, checkable, menu } => {
                let has_icon = state.icon.or_else(|| state.id.icon()).is_some();
                (if has_icon || menu.is_some() { bar_row } else { r }, F::BarAction { state, checkable: *checkable, menu: menu.as_deref() })
            }
            ToolOption::Property { .. } | ToolOption::Levels { .. } => continue,
        };
        place(i, r, field);
    }
    bounds_to_rect(fit.more).translate(rect.x, rect.y)
}

pub fn labeled_segmented_rects(
    rect: Rect,
    count: usize,
    m: &CapyMetrics,
) -> (Rect, Rect) {
    let btn_size = m.control_height;
    let seg_w = (count.max(1) as f32 * btn_size)
        .min(rect.width * tsm::LABELED_SEG_MAX_RATIO);
    let lh = m.typography.body.line_height;
    let label_r = Rect::new(
        rect.x,
        rect.y + (rect.height - lh) * 0.5,
        (rect.width - seg_w - m.spacing.md).max(tsm::LABELED_SEG_LABEL_MIN_WIDTH),
        lh,
    );
    let seg_r = Rect::new(
        rect.max_x() - seg_w,
        rect.y + (rect.height - btn_size) * 0.5,
        seg_w,
        btn_size,
    );
    (label_r, seg_r)
}

pub fn beside_row_rects(
    rect: Rect,
    cols: usize,
    item_count: usize,
    setting_count: usize,
    m: &CapyMetrics,
) -> (Rect, Vec<Rect>) {
    let cols = cols.max(1);
    let gap = m.spacing.sm;
    let btn_size = m.control_height;
    let number_h = m.slider_row_height();
    let grid_rows = item_count.div_ceil(cols).max(1);
    let grid_h = grid_rows as f32 * btn_size
        + grid_rows.saturating_sub(1) as f32 * gap;
    if rect.width < MIN_BESIDE_WIDTH {
        let grid_r = Rect::new(rect.x, rect.y, rect.width, grid_h);
        let mut y = rect.y + grid_h + gap;
        let rows = (0..setting_count)
            .map(|_| {
                let r = Rect::new(rect.x, y, rect.width, number_h);
                y += number_h + gap;
                r
            })
            .collect();
        return (grid_r, rows);
    }
    let grid_w = (cols as f32 * btn_size + cols.saturating_sub(1) as f32 * gap)
        .min(rect.width * 0.5);
    let grid_r = Rect::new(rect.x, rect.y + (rect.height - grid_h).max(0.0) * 0.5, grid_w, grid_h);
    let sx = grid_r.max_x() + m.spacing.lg;
    let sw = (rect.max_x() - sx).max(tsm::LABELED_SEG_LABEL_MIN_WIDTH);
    let mut y = rect.y;
    let rows = (0..setting_count)
        .map(|_| {
            let r = Rect::new(sx, y, sw, number_h);
            y += number_h + gap;
            r
        })
        .collect();
    (grid_r, rows)
}

pub fn labeled_control_rows<'a, T, O, I: ExactSizeIterator<Item = &'a str>>(
    ctx: &PaintCtx<'_, T, O>, theme: &CapyTheme, viewport: Rect, labels: I,
) -> impl Iterator<Item = (Rect, Rect)> + use<T, O, I> {
    let count = labels.len();
    let font = theme.metrics.typography.body;
    let min = ctx.measure_text("0", font, None).width * PANEL_CONTROL_METRICS.label_width_chars as f32;
    let label_width = labels.map(|label| ctx.measure_text(label, font, None).width).fold(min, f32::max).min(viewport.width);
    let height = theme.metrics.control_height;
    let spacing = theme.metrics.spacing.sm;
    (0..count).map(move |i| {
        let y = viewport.y + i as f32 * (height + spacing);
        let label = Rect::new(viewport.x, y, label_width, height);
        let x = (label.max_x() + spacing).min(viewport.max_x());
        (label, Rect::new(x, y, viewport.max_x() - x, height))
    })
}

#[derive(Clone, Copy)]
pub enum ToolChoiceItem<'a> {
    Choice(&'a ToolSetItem),
    Command(&'a CommandState),
    Panel(&'a ToolPanelCommand),
}

impl<'a> ToolChoiceItem<'a> {
    pub fn label(self) -> &'a str { match self { Self::Choice(i) => &i.label, Self::Command(i) => &i.label, Self::Panel(i) => &i.label } }
    pub fn icon(self) -> Option<&'static str> { match self { Self::Choice(i) => (!i.icon.is_empty()).then_some(i.icon), Self::Command(i) => i.icon, Self::Panel(i) => i.icon } }
    pub fn enabled(self) -> bool { match self { Self::Choice(i) => i.enabled, Self::Command(i) => i.enabled, Self::Panel(i) => i.enabled } }
    pub fn selected(self) -> bool { match self { Self::Choice(i) => i.selected, Self::Command(i) => i.selected, Self::Panel(i) => i.selected } }
    pub fn visible(self) -> bool { match self { Self::Panel(i) => i.visible, _ => true } }
    pub fn changed(self) -> bool { match self { Self::Choice(i) => i.changed, Self::Command(_) => false, Self::Panel(i) => i.changed } }
    pub fn command(self) -> Option<CommandId> { match self { Self::Choice(_) => None, Self::Command(i) => Some(i.id), Self::Panel(i) => Some(i.command) } }

}

#[derive(Clone, Copy)]
pub enum ToolControlStyle {
    Segmented { vertical: bool },
    Grid { columns: usize },
    Check { compact: bool },
    Button,
    ActionRow { kind: ToolActionRow },
}

pub struct ToolControlItem<'a> {
    pub key: u64,
    pub transition_key: u64,
    pub choice: ToolChoiceItem<'a>,
    pub state: Interaction,
}

impl ToolControlStyle {
    pub fn indicator(self, choice: ToolChoiceItem<'_>) -> Option<ctk::ChoiceIndicator> {
        match self {
            Self::Segmented { .. } | Self::Grid { .. } => Some(ctk::ChoiceIndicator::Radio(choice.selected())),
            Self::Check { .. } => Some(ctk::ChoiceIndicator::Check(choice.selected())),
            _ => None,
        }
    }
}

pub fn paint_tool_controls<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect,
    style: ToolControlStyle, items: &[ToolControlItem<'_>], mut record: impl FnMut(super::ElementKind, Rect, Option<&str>),
) -> Vec<(Rect, Option<ctk::paint::MountedHitShape>)> {
    use super::ElementKind;
    if matches!(style, ToolControlStyle::Segmented { .. }) { record(ElementKind::Segmented, rect, None); }
    let mut record_choice = |choice: ToolChoiceItem, rect, icon_rect, text_rect| {
        let kind = if style.indicator(choice).is_some() { ElementKind::Toggle } else { ElementKind::Button };
        record(kind, rect, Some(choice.label()));
        if let Some(r) = icon_rect { record(ElementKind::Icon, r, choice.icon()); }
        if let Some(r) = text_rect { record(ElementKind::TextRun, r, Some(choice.label())); }
    };
    if let ToolControlStyle::Segmented { vertical } = style {
        ctx.declare(rect).radii(Radii::uniform(theme.metrics.radius.control)).fill(theme.palette.native_control_fill).finish();
        let seg_options = ctk::SegmentedOptions { linked: true, vertical };
        let segments: Vec<_> = items.iter().map(|i| SegmentedItem {
            label: i.choice.icon().is_none().then_some(i.choice.label()), icon: i.choice.icon(),
            selected: i.choice.selected(), state: i.state,
        }).collect();
        let mut painted = Vec::with_capacity(items.len());
        SegmentedControl { class: crate::CapySegmented::Linked, rect, items: &segments }.paint_linked(ctx, theme, vertical, |index, rect, ctx| {
            let has_icon = items[index].choice.icon().is_some();
            record_choice(items[index].choice, rect, has_icon.then_some(rect), (!has_icon).then_some(rect));
            let state = segments[index].state.with(Interaction::SELECTED, segments[index].selected);
            let seg_style = ctk::SegmentedCatalog::segmented_style(theme, crate::CapySegmented::Linked, ctx.tone, state);
            let radii = ctk::widget::segmented::segment_radii(index, items.len(), seg_style.item_radius, seg_options);
            let shape = if radii == Radii::ZERO {
                ctk::paint::MountedHitShape::Rect
            } else {
                ctk::paint::MountedHitShape::Shaped(ctk_scene::ShapeKind::Squircle, radii)
            };
            painted.push((rect, Some(shape)));
        });
        return painted;
    }
    let m = &theme.metrics;
    let gap = m.spacing.sm;
    let count = items.len().max(1);
    let mut right = rect.max_x();
    let mut brush_buttons: Vec<_> = items.iter().rev().filter(|_| matches!(style, ToolControlStyle::ActionRow { kind: ToolActionRow::Brush })).map(|item| {
        let edit = item.choice.command() == Some(CommandId::EditBrush);
        let font = if edit { m.typography.header } else { m.typography.body };
        let text = ctx.measure_text(item.choice.label(), font, None).width.ceil();
        let icon = if item.choice.icon().is_some() { m.icon.md + m.spacing.md } else { 0. };
        let dot = if edit && item.choice.changed() { BRUSH_SETTING_DOT_SIZE + m.spacing.md } else { 0. };
        let width = (text + icon + dot + 2. * PANEL_CONTROL_METRICS.field_padding).min((right - rect.x).max(0.));
        let r = Rect::new(right - width, rect.y, width, m.control_height);
        right = r.x - gap;
        r
    }).collect();
    items.iter().enumerate().map(|(index, item)| {
        let r = match style {
            ToolControlStyle::Grid { columns } => Grid::new(columns.max(1), tsm::SEG_BTN_SIZE).gap(gap, gap)
                .cell(rect.width, index).translate(rect.x, rect.y),
            ToolControlStyle::Check { compact: true } => {
                let w = (rect.width / count as f32).max(tbm::OPTION_SEG_MIN_SIZE);
                Rect::new(rect.x + index as f32 * w, rect.y, w, rect.height)
            }
            ToolControlStyle::ActionRow { kind: ToolActionRow::Brush } => brush_buttons.pop().unwrap_or(rect),
            ToolControlStyle::ActionRow { .. } => {
                let w = ((rect.width - gap * count.saturating_sub(1) as f32) / count as f32).max(tsm::SEG_BTN_SIZE);
                Rect::new(rect.x + index as f32 * (w + gap), rect.y, w, rect.height)
            }
            _ => rect,
        };
        let (choice, state) = (item.choice, item.state.with(Interaction::SELECTED, item.choice.selected()));
        ctx.set_transition_key(item.transition_key, state);
        let (icon_rect, text_rect) = match style {
            ToolControlStyle::Grid { .. } => paint_choice_grid_cell(ctx, theme, r, choice.icon().unwrap_or(""), choice.label(), state),
            ToolControlStyle::Check { compact } => {
                Checkbox { class: if compact { CapyCheckbox::Compact } else { CapyCheckbox::Standard },
                    rect: r, checked: choice.selected(), label: Some(choice.label()), state }.paint(ctx, theme);
                (None, Some(r))
            }
            ToolControlStyle::Button => (None, Some(paint_control_button(ctx, theme, r, choice.label(), true, state))),
            ToolControlStyle::ActionRow { kind } => {
                if kind.icon_only() && let Some(icon) = choice.icon() {
                    (Some(paint_control_icon_button(ctx, theme, r, icon, state)), None)
                } else {
                    let edit = choice.command() == Some(CommandId::EditBrush);
                    (None, Some(paint_tool_action_button(ctx, theme, r, choice.icon(), choice.label(), edit, edit && choice.changed(), state)))
                }
            }
            ToolControlStyle::Segmented { .. } => unreachable!(),
        };
        record_choice(choice, r, icon_rect, text_rect);
        (r, None)
    }).collect()
}

pub fn tool_options_slot_sizes(
    options: &[ToolOption],
    style: ToolOptionsStyle,
    axis: Axis,
    rect: Rect,
    theme: &CapyTheme,
    loc: &Localizer,
) -> Vec<[f32; 2]> {
    let lane_h = rect.height.min(layer_ui::TileStyle::Large.size()[1]);
    tool_options_slot_sizes_for(options, style, axis, rect, lane_h, theme, loc)
}

fn tool_options_slot_sizes_for(
    options: &[ToolOption],
    style: ToolOptionsStyle,
    axis: Axis,
    rect: Rect,
    lane_height: f32,
    theme: &CapyTheme,
    loc: &Localizer,
) -> Vec<[f32; 2]> {
    use layer_ui::CanvasBarFace as Face;
    let m = &theme.metrics;
    let vertical = axis == Axis::Vertical;
    let tile_size = m.tile_size;
    let row_h = rect.height.min(tile_size);
    let lane_h = if vertical { row_h } else { rect.height.min(lane_height) };
    let clearance = ((lane_h - m.control_height) * 0.5).max(super::header::BAR_CLEARANCE);
    options
        .iter()
        .map(|opt| match opt {
            ToolOption::Numeric(_) if vertical || !style.sliders => [rect.width.min(tile_size), tile_size],
            ToolOption::Range { .. } if vertical => [rect.width.min(tile_size), (tile_size * 2.5).min(rect.height).max(tile_size)],
            ToolOption::Choice { segmented: true, items, .. } if vertical => [
                rect.width.min(tile_size),
                (items.len().clamp(1, 6) as f32 * tbm::OPTION_SEG_ITEM_WIDTH).max(tile_size),
            ],
            ToolOption::Choice { .. } | ToolOption::Gradient(_) if vertical => [rect.width.min(tbm::OPTION_DROPDOWN_WIDTH), tile_size],
            ToolOption::Action { .. } | ToolOption::Button { .. } if vertical => [rect.width.min(tbm::OPTION_ACTION_MAX_WIDTH), tile_size],
            ToolOption::Checklist { items, .. } => {
                let extra = if vertical { 0.0 } else { clearance * 2.0 };
                let w = items.iter().map(|i| measure_text_width_shared(&i.label, m.typography.label).ceil() + m.control_height + m.spacing.lg).sum::<f32>() + extra;
                [w.max(tile_size).min(rect.width), if vertical { tile_size } else { row_h }]
            }
            ToolOption::Property { .. } | ToolOption::Levels { .. } => [0., row_h],
            _ => {
                let id = layer_ui::option_setting_id(opt).unwrap_or("");
                let base_face = layer_ui::tool_option_face(opt);
                let (face, icon_only) = match opt {
                    ToolOption::Numeric(_) if base_face != Face::Count => {
                        (if style.text { Face::ScalarName } else { Face::ScalarGlyph }, false)
                    }
                    ToolOption::Choice { segmented, items, .. } => match resolve_tool_option_choice(id, base_face, *segmented, items) {
                        None => return [(items.len() as f32 * tbm::OPTION_SEG_ITEM_WIDTH + clearance * 2.0).ceil(), row_h],
                        Some(face) => (face, face != Face::ChoiceWord),
                    },
                    ToolOption::Action { state, .. } => (base_face, layer_ui::tool_option_icon(id, opt).or(state.icon).or_else(|| state.id.icon()).is_some()),
                    _ => (base_face, false),
                };
                let icon = layer_ui::tool_option_icon(id, opt);
                let label = match opt {
                    ToolOption::Choice { label, .. } => label.as_ref(),
                    ToolOption::Button { item, .. } => item.label.as_ref(),
                    ToolOption::Action { state, .. } => state.label.as_ref(),
                    _ => "",
                };
                let w = super::header::measure_option_width(&super::header::OptionWidthSpec {
                    option: opt, face: Some(face), icon, icon_only, label,
                    has_setting: true, has_menu: matches!(opt, ToolOption::Action { menu: Some(_), .. }), lone_slider: false, toolbar: true, tile_size: row_h, lane_height: lane_h,
                }, theme, loc);
                [w, row_h]
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use ctk_scene::ShapeKind;
    use super::*;
    use ctk::{Component, Components, SceneAssembly};
    use ctk_scene::{DrawCmd, TransformTree};

    #[test]
    fn choice_fields_place_the_icon_caption_and_arrow_at_the_native_insets() {
        let theme = CapyTheme::light_default();
        for (name, x, width, icon_x, caption_x, caption_width, arrow_x) in [
            ("Pen", 269., 84., 275., 297., 28., 331.),
            ("G-Pen", 365., 102., 371., 393., 46., 445.),
        ] {
            let (field, _) = capture([1440., 900.], |ctx| paint_panel_menu(ctx, &theme, CapyMenuButton::ChoiceField,
                Rect::new(x, 53., width, 26.), Some("pen"), name, Interaction::NONE, |_, _, _| {}));
            assert_eq!(field.icon_rect, Some(Rect::new(icon_x, 58., 16., 16.)));
            assert_eq!(field.text_rect, Rect::new(caption_x, 57., caption_width, 18.));
            assert_eq!(field.chevron_rect, Rect::new(arrow_x, 58., 16., 16.));
        }
    }

    #[test]
    fn long_choice_names_leave_space_for_the_following_toolbar_fields() {
        with_shared_measurer(|measure| measure.fonts().wait_until_ready());
        let theme = CapyTheme::light_default();
        let loc = Localizer::shared(layer_ui::UiLanguage::English);
        let choice = ToolOption::Choice {
            id: "brush", label: "Brush".into(), segmented: false, labeled: true,
            columns: None, beside: None, before: None, heading: None, reset: None,
            items: vec![ToolSetItem {
                enabled: true, disabled_reason: None, tooltip: None, label: "A very long handwritten brush preset name".into(),
                icon: "pen", action: layer_ui::UiAction::Invoke { command: layer_ui::CommandId::Pen },
                tap_action: None, selected: true, preview: None, changed: false,
            }],
        };
        let slot = tool_options_slot_sizes(&[choice], ToolOptionsStyle::default(), Axis::Horizontal,
            Rect::new(0., 0., 1400., 36.), &theme, &loc)[0];
        let cap = (measure_text_width_shared("0", theme.metrics.typography.label).ceil() * 16.0).ceil();
        let expected = (cap + theme.metrics.icon.md + theme.metrics.spacing.md + theme.metrics.icon.chevron + theme.metrics.spacing.sm + 20.0 + 10.0).ceil();
        assert_eq!(slot[0], expected);
    }

    struct PaintProbe<F>(Option<F>);
    impl<F: FnOnce(&mut PaintCtx<'_, (), u8>)> Component for PaintProbe<F> {
        type Key = u8;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        type Target = ();
        type Msg = ();
        fn key(&self) -> u8 { 0 }

        fn build(&mut self, _: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, (), u8>) {
            if let Some(f) = self.0.take() {
                f(out);
            }
        }
    }

    fn capture<R>(size: [f32; 2], f: impl FnOnce(&mut PaintCtx<'_, (), u8>) -> R) -> (R, Vec<DrawCmd>) {
        capture_at_scale(size, 1.0, f)
    }

    #[test]
    fn uc1_toolbar_dividers_show_like_gtk_separators_on_light_and_dark_panels() {
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let ground = theme.palette.panel_opaque.0;
            let line = |paint: &dyn Fn(&mut PaintCtx<'_, (), u8>)| capture([60., 60.], |ctx| paint(ctx)).1.iter()
                .find_map(|c| match c { DrawCmd::QuadSdf { fill, .. } => Some(*fill), _ => None }).expect("a line");
            let contrast = |line: [f32; 4]| (0..3).map(|i| (line[i] - ground[i]).abs() * line[3]).fold(0., f32::max);
            let separator = line(&|ctx| paint_separator(ctx, &theme, Rect::new(0., 0., 1., 20.), CapySeparator::Border));
            for vertical_bar in [false, true] {
                let divider = line(&|ctx| { paint_toolbar_divider(ctx, &theme, Rect::new(0., 0., 36., 36.), vertical_bar); });
                assert!(contrast(divider) >= contrast(separator) - 1e-4, "{divider:?} on {ground:?} is fainter than GTK's separator {separator:?}");
            }
        }
    }

    #[test]
    fn selected_tool_tiles_keep_the_selection_fill_under_hover_and_press_like_gtk() {
        let theme = CapyTheme::default();
        let rect = Rect::new(6., 48., 36., 36.);
        let fill = |state: Interaction| capture([100., 100.], |ctx| paint_bar_button_surface(ctx, &theme, rect, BarButtonStyle {
            radii: Radii::uniform(18.),
            surface: BarButtonSurface::Toolbar { drawer_source: None },
        }, state)).1.iter()
            .find_map(|c| match c { DrawCmd::QuadSdf { fill, .. } => Some(*fill), _ => None });
        let selected = fill(Interaction::SELECTED);
        assert_eq!(selected, Some(theme.palette.selection.0));
        assert_eq!(fill(Interaction::SELECTED | Interaction::HOVER), selected);
        assert_eq!(fill(Interaction::SELECTED | Interaction::HOVER | Interaction::PRESSED), selected);
        assert!(fill(Interaction::HOVER) != fill(Interaction::NONE) && fill(Interaction::HOVER) != fill(Interaction::HOVER | Interaction::PRESSED));
    }

    #[test]
    fn flat_panel_buttons_hover_with_gtk_flat_ink() {
        let theme = CapyTheme::default();
        let (_, cmds) = capture([100., 40.], |ctx| super::super::charts::paint_flat_button_background(ctx, &theme, Rect::new(4., 4., 35., 26.), Interaction::HOVER));
        let fills: Vec<_> = cmds.iter().filter_map(|c| match c { DrawCmd::QuadSdf { fill, .. } => Some(*fill), _ => None }).collect();
        assert_eq!(fills, [theme.palette.text.with_alpha(0.07).0]);
    }

    fn capture_at_scale<R>(size: [f32; 2], scale: f32, f: impl FnOnce(&mut PaintCtx<'_, (), u8>) -> R) -> (R, Vec<DrawCmd>) {
        let mut out = None;
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(PaintProbe(Some(|ctx: &mut PaintCtx<'_, (), u8>| {
            out = Some(f(ctx));
        })));
        let mut assembly = SceneAssembly::new(TransformTree::new(), size, scale, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        let mut target = assembly.splice_target();
        comps.build_scene(&(), size, scale, &mut target);
        (out.unwrap(), assembly.list.commands)
    }

    #[test]
    fn toolbar_color_pair_renders_overlapping_circles_and_flips_z_order() {
        let theme = CapyTheme::dark_default();
        let fg = [1.0, 0.0, 0.0, 1.0];
        let bg = [0.0, 0.0, 1.0, 1.0];

        let paint_pair = |background_active: bool, foreground: [f32; 4], headroom: f32| {
            capture([100.0, 100.0], |ctx| {
                let pair = ToolbarButton { key: 0, rect: Rect::new(4.0, 4.0, 36.0, 36.0),
                    style: layer_ui::TileStyle::Small, state: Interaction::NONE, drawer_source: None };
                let mut colors = layer_ui::ColorState::default();
                colors.foreground = layer_core::color::RgbColor::new(RgbSpace::Srgb, foreground).unwrap();
                colors.background = layer_core::color::RgbColor::new(RgbSpace::Srgb, bg).unwrap();
                let slot = if background_active { layer_ui::ColorSlot::Background } else { layer_ui::ColorSlot::Foreground };
                colors.apply(layer_ui::ColorAction::Select { slot }).unwrap();
                let colors = ColorPair::new(&colors, headroom, Default::default());
                pair.paint(ctx, &theme, &layer_ui::canonical_tool_choice(ToolbarControl::Color), colors, |_, _, _| {});
            })
            .1
        };

        let fg_front = paint_pair(false, fg, 0.);
        let bg_front = paint_pair(true, fg, 0.);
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
        assert_eq!(fg_front.iter().filter(|c| matches!(c, DrawCmd::StrokeQuad { color, .. }
            if *color == theme.palette.text.0)).count(), 2);
        for (alpha, headroom, managed) in [(0.5, 0., 1), (1., 2., 2)] {
            let draws = paint_pair(false, [1., 0., 0., alpha], headroom);
            assert_eq!(draws.iter().filter(|cmd| matches!(cmd, DrawCmd::Custom(c)
                if c.node == crate::color_shaders::color_control_node_id())).count(), managed);
        }
    }

    #[test]
    fn brush_preview_row_paints_swatch_texture_caption_and_changed_dot_without_border() {
        let theme = CapyTheme::dark_default();
        let (layout, cmds) = capture([300.0, 100.0], |ctx| {
            paint_brush_preview_row(
                ctx,
                &theme,
                BrushPreviewRowSpec {
                    key: 0,
                    rect: Rect::new(0.0, 0.0, 226.0, 54.0),
                    icon: "brush",
                    label: "Ink Pen",
                    swatch: Some(BrushSwatchTexture::Bundled(9001)),
                    erase_cutout: false,
                    changed: true,
                    unavailable: false,
                    state: Interaction::SELECTED,
                    library: None,
                },
            )
        });
        let pad = theme.metrics.drawer.padding;
        let preview = layout.preview_rect;
        assert_eq!((preview.x, preview.width), (pad, 226.0 - 2.0 * pad), "the stroke spans the row");
        assert_eq!(layout.icon_rect, Rect::ZERO);
        let dot = layout.dot_rect.unwrap();
        assert_eq!(dot.width, BRUSH_SETTING_DOT_SIZE);
        assert!(dot.x > preview.x && layout.label_rect.x >= dot.max_x());
        assert!((layout.label_rect.max_x() - preview.max_x()).abs() < 0.5, "the name ends at the stroke's right edge");
        assert!(layout.label_rect.y >= preview.y + preview.height * 0.5 && layout.label_rect.max_y() <= preview.max_y());
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::Image { texture_id: 9001, .. })));
        let row_bg = cmds.iter().find_map(|c| match c {
            DrawCmd::QuadSdf { rect, border_width, .. } if rect.height == 54.0 => Some(*border_width),
            _ => None,
        });
        assert_eq!(row_bg, Some(0.0));
    }

    #[test]
    fn a_library_set_row_ends_its_name_before_its_chevron() {
        use crate::components::brush_library::{LibraryRow, RowLead, RowTrailing};
        let theme = CapyTheme::dark_default();
        let row = Rect::new(0.0, 0.0, 190.0, 44.0);
        let paint = |trailing| capture([200.0, 60.0], |ctx| {
            LibraryRow { trailing, ..LibraryRow::new(row, RowLead::Icon("brush"), "Rechteckige Auswahl mit Kanten", Interaction::SELECTED) }.paint(ctx, &theme, 1)
        });
        let name_end = |cmds: &[DrawCmd]| cmds.iter().find_map(|c| if let DrawCmd::TextRun(run) = c { Some(run.rect.max_x()) } else { None }).unwrap();
        let ((none, plain), (chevron, marked)) = (paint(RowTrailing::None), paint(RowTrailing::Chevron(Interaction::NONE)));
        let chevron = chevron.unwrap();
        assert!(none.is_none() && name_end(&plain) > chevron.x);
        assert!(name_end(&marked) <= chevron.x && chevron.max_x() <= row.max_x());
    }

    #[test]
    fn a_place_leaves_the_name_whole_and_says_less_with_less_room() {
        let theme = CapyTheme::light_default();
        let _ = capture([400.0, 100.0], |ctx| {
            let width = |text: &str| ctx.measure_text(text, theme.metrics.typography.caption, None).width.ceil();
            let place = ["Watercolor · Coast", "Watercolor"];
            let fit = |place, room| fitting_place(ctx, &theme, place, room).map(|(text, _)| text);
            assert_eq!(fit(place, width(place[0])), Some(place[0]));
            assert_eq!(fit(place, width(place[0]) - 1.0), Some(place[1]));
            assert_eq!(fitting_place(ctx, &theme, place, width(place[1]) - 1.0), Some((place[1], width(place[1]) - 1.0)));
            assert_eq!((fit(place, width("Wate…")), fit(place, width("Wate…") - 1.0)), (Some(place[1]), None));
            assert_eq!((fit(["Ink"; 2], width("Ink") - 1.0), fit([""; 2], 100.0)), (None, None));
        });
        for place in [["Watercolor · Coast", "Watercolor"], [""; 2]] {
            for chevron in [None, Some(Interaction::NONE)] {
                let row_h = brush_library_row_height(&theme, 176.0);
                let (layout, name_w) = capture([200.0, row_h], |ctx| {
                    let layout = paint_brush_preview_row(ctx, &theme, BrushPreviewRowSpec {
                        key: 1, rect: Rect::new(0.0, 0.0, 176.0, row_h), icon: "brush", label: "Wet Watercolor", swatch: None, erase_cutout: false, changed: false,
                        unavailable: false, state: Interaction::NONE,
                        library: Some(BrushLibraryRowSpec {
                            place, pinned: false, chevron, swipe_offset: 0.0, lifted: false, flush_horizontal: false, raise_preview: false,
                        }),
                    });
                    (layout, ctx.measure_text("Wet Watercolor", theme.metrics.typography.body, None).width.ceil())
                }).0;
                assert_eq!(layout.label_rect.width, name_w, "{place:?} {chevron:?}");
            }
        }
    }

    #[test]
    fn brush_library_row_drops_grip_and_tool_glyph_sets_name_over_the_stroke_corner_and_shows_chevron_only_when_active() {
        for base in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            for scale in [None, Some(layer_ui::DrawerScale::ONE), Some(layer_ui::DrawerScale::from_tile_height(48.0)), Some(layer_ui::DrawerScale::from_tile_height(54.0)), Some(layer_ui::DrawerScale::from_tile_height(72.0))] {
                let theme = base.for_drawer(scale);
                let row_h = brush_library_row_height(&theme, 340.0);
                let paint = |active: bool, pinned: bool, subtitle: &str| {
                    capture([380.0, row_h + 16.0], |ctx| {
                        paint_brush_preview_row(
                            ctx,
                            &theme,
                            BrushPreviewRowSpec {
                                key: 1,
                                rect: Rect::new(0.0, 0.0, 340.0, row_h),
                                icon: "brush",
                                label: "Round Wash",
                                swatch: Some(BrushSwatchTexture::Bundled(42)),
                                erase_cutout: false,
                                changed: active,
                                unavailable: false,
                                state: if active { Interaction::SELECTED } else { Interaction::NONE },
                                library: Some(BrushLibraryRowSpec {
                                    place: [subtitle; 2],
                                    pinned,
                                    chevron: active.then_some(Interaction::NONE),
                                    swipe_offset: 0.0,
                                    lifted: false,
                                    flush_horizontal: false,
                                    raise_preview: false,
                                }),
                            },
                        )
                    })
                };

                let (active_layout, active_cmds) = paint(true, true, "Watercolor");
                let (idle_layout, idle_cmds) = paint(false, false, "");

                assert_eq!(active_layout.icon_rect, Rect::ZERO);
                assert_eq!(idle_layout.icon_rect, Rect::ZERO);
                let expected_w = 340.0 - 2.0 * theme.metrics.drawer.padding;
                assert!((active_layout.preview_rect.width - expected_w).abs() < 0.01);
                assert!((idle_layout.preview_rect.width - expected_w).abs() < 0.01);
                let preview = idle_layout.preview_rect;
                let [frame_w, frame_h] = layer_ui::SWATCH_FRAME.map(|v| v as f32);
                assert!((preview.width / preview.height - frame_w / frame_h).abs() < 0.1, "the stroke keeps its shape: {preview:?}");
                for layout in [active_layout, idle_layout] {
                    assert!(layout.label_rect.y >= preview.y + preview.height * 0.5 && layout.label_rect.max_y() <= preview.max_y(), "{layout:?}");
                }
                assert!((idle_layout.label_rect.max_x() - preview.max_x()).abs() < 0.5, "the name ends at the stroke's right edge");
                let chevron = active_layout.chevron_rect.expect("the active row shows its chevron");
                let arrow = theme.metrics.icons.submenu_arrow;
                let glyph = active_cmds.iter().find_map(|c| match c {
                    DrawCmd::Icon { icon, rect, .. } if icon.as_str() == arrow => Some(*rect),
                    _ => None,
                }).expect("chevron glyph");
                let ink = crate::icons::ink_rect(arrow, glyph);
                let (right, top, bottom) = (340.0 - ink.max_x(), ink.y, row_h - ink.max_y());
                assert!((right - top).abs() <= 1.0 && (bottom - top).abs() <= 1.0, "the chevron ink is as far from the right edge as from the top and bottom: {right} {top} {bottom}");
                assert!(chevron.max_x() <= 340.0 && chevron.intersect(glyph) == glyph, "the chevron's hit area holds its glyph inside the row: {chevron:?}");
                assert!((chevron.y + chevron.height * 0.5 - row_h * 0.5).abs() < 0.5, "the chevron is centred in the row: {chevron:?} in {row_h}");
                assert!(active_layout.label_rect.max_x() <= chevron.x, "the name clears the chevron: {active_layout:?}");
                assert_eq!(active_layout.label_rect.y, idle_layout.label_rect.y, "the chevron leaves the name where it was");
                assert!(idle_layout.chevron_rect.is_none());

                assert!(!active_cmds.iter().any(|c| matches!(c, DrawCmd::Icon { icon, .. } if icon.as_str() == "layer-grip-symbolic")));
                assert!(active_cmds.iter().any(|c| matches!(c, DrawCmd::Icon { icon, .. } if icon.as_str() == "layer-star-fill-symbolic")));
                assert!(!active_cmds.iter().any(|c| matches!(c, DrawCmd::Icon { icon, .. } if icon.as_str() == "brush")));
                assert!(!idle_cmds.iter().any(|c| matches!(c, DrawCmd::Icon { icon, .. } if icon.as_str() == theme.metrics.icons.submenu_arrow)));
                assert!(active_cmds.iter().any(|c| matches!(c, DrawCmd::TextRun(run)
                    if run.text.as_ref() == "Round Wash" && (run.font_weight - theme.metrics.typography.body.weight).abs() < 0.01)));
                assert!(active_cmds.iter().any(|c| matches!(c, DrawCmd::TextRun(run) if run.text.as_ref() == "Watercolor")));
                assert!(!idle_cmds.iter().any(|c| matches!(c, DrawCmd::TextRun(run) if run.text.as_ref() == "Watercolor")));
            }
        }
    }

    #[test]
    fn raised_phone_brush_preview_moves_stroke_up_leaving_partial_label_overlap_and_keeping_unraised_identical() {
        for base in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let theme = base.for_drawer(Some(layer_ui::PhoneLayout::drawer_scale()));
            for width in [202.0, 217.0, 300.0] {
                let row_h = brush_library_row_height(&theme, width);
                let row = Rect::new(0.0, 0.0, width, row_h);
                let paint = |raise_preview: bool| {
                    capture([width, row_h], |ctx| {
                        paint_brush_preview_row(
                            ctx,
                            &theme,
                            BrushPreviewRowSpec {
                                key: 7,
                                rect: row,
                                icon: "brush",
                                label: "Round Brush",
                                swatch: Some(BrushSwatchTexture::Bundled(99)),
                                erase_cutout: false,
                                changed: false,
                                unavailable: false,
                                state: Interaction::NONE,
                                library: Some(BrushLibraryRowSpec {
                                    place: [""; 2],
                                    pinned: false,
                                    chevron: None,
                                    swipe_offset: 0.0,
                                    lifted: false,
                                    flush_horizontal: false,
                                    raise_preview,
                                }),
                            },
                        )
                    })
                };
                let (plain_layout, plain_cmds) = paint(false);
                let (raised_layout, raised_cmds) = paint(true);
                let image_rect = |cmds: &[DrawCmd]| {
                    cmds.iter().find_map(|c| match c {
                        DrawCmd::Image { texture_id: 99, rect, .. } => Some(*rect),
                        _ => None,
                    }).expect("swatch image")
                };
                let plain_img = image_rect(&plain_cmds);
                let raised_img = image_rect(&raised_cmds);
                assert_eq!(plain_layout.label_rect, raised_layout.label_rect, "{width}: label stays anchored");
                assert_eq!((raised_img.width, raised_img.height), (plain_img.width, plain_img.height), "{width}: stroke aspect ratio stays intact");
                assert!(raised_img.y >= row.y && raised_img.y < plain_img.y - 3.0, "{width}: raised={raised_img:?} plain={plain_img:?}");
                assert!(
                    raised_img.max_y() > raised_layout.label_rect.y && raised_img.max_y() < plain_img.max_y(),
                    "{width}: partial overlap stays: raised={raised_img:?} label={:?}",
                    raised_layout.label_rect,
                );
            }
        }
    }

    #[test]
    fn choice_grid_icons_dim_until_selected() {
        let theme = CapyTheme::light_default();
        let tint = |state| capture([60., 60.], |ctx| { paint_choice_grid_cell(ctx, &theme, Rect::new(0., 0., 26., 26.), "brush", "", state); })
            .1.iter().find_map(|cmd| match cmd { DrawCmd::Icon { tint, .. } => Some(tint[3]), _ => None }).expect("grid icon");
        assert_eq!((tint(Interaction::NONE), tint(Interaction::SELECTED)), (theme.palette.text.0[3] * theme.metrics.form.choice_icon_alpha, theme.palette.text.0[3]));
    }

    #[test]
    fn brush_preview_row_uses_native_theme_plane_or_tinted_custom_mask() {
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let paint = |swatch| capture([300., 100.], |ctx| paint_brush_preview_row(ctx, &theme, BrushPreviewRowSpec {
                key: 0, rect: Rect::new(0., 0., 226., 54.), icon: "brush", label: "Monoline",
                swatch, erase_cutout: false, changed: false, unavailable: false, state: Interaction::DISABLED, library: None,
            }));
            let (unloaded, pending) = paint(None);
            for swatch in [BrushSwatchTexture::Bundled(9), BrushSwatchTexture::Mask(9), BrushSwatchTexture::Color(9)] {
                let (layout, commands) = paint(Some(swatch));
                assert_eq!(layout, unloaded);
                assert!(commands.iter().filter(|c| !matches!(c, DrawCmd::Image { .. })).eq(&pending));
                let (rect, uv, tint) = commands.iter().find_map(|cmd| match cmd {
                    DrawCmd::Image { texture_id: 9, rect, uv, tint, .. } => Some((*rect, *uv, *tint)), _ => None,
                }).expect("mounted row swatch");
                assert_eq!(rect, layout.preview_rect);
                let span = layer_ui::SWATCH_FRAME[1] as f32 / BrushSwatchTexture::BUNDLED_SIZE[1] as f32;
                let (expected_uv, ink) = match swatch {
                    BrushSwatchTexture::Bundled(_) if theme.palette.dark => ([0., 1. - span, 1., 1.], Color::WHITE),
                    BrushSwatchTexture::Bundled(_) => ([0., 0., 1., span], Color::WHITE),
                    BrushSwatchTexture::Mask(_) => ([0., 0., 1., 1.], theme.palette.brush_ink),
                    BrushSwatchTexture::Color(_) | BrushSwatchTexture::Filter(_) => ([0., 0., 1., 1.], Color::WHITE),
                };
                assert!(uv.iter().zip(expected_uv).all(|(a, b)| (a - b).abs() < 1e-6));
                assert_eq!(tint, ink.with_alpha(0.45).0);
            }
        }
    }

    #[test]
    fn an_eraser_band_shows_the_whole_stroke_above_the_brush_name_at_every_drawer_size() {
        for base in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            for scale in [layer_ui::DrawerScale::ONE, layer_ui::DrawerScale::from_tile_height(48.), layer_ui::DrawerScale::from_tile_height(72.)] {
                let theme = base.for_drawer(Some(scale));
                let full = scale.brush_drawer_width() - scale.brush_sidebar_width() - theme.metrics.drawer.padding * 2.;
                for width in [full, 226., 374.] {
                    let row = Rect::new(0., 0., width, brush_library_row_height(&theme, width));
                    for swatch in [BrushSwatchTexture::Bundled(9), BrushSwatchTexture::Mask(9)] {
                        let (layout, commands) = capture([width, row.height], |ctx| paint_brush_preview_row(ctx, &theme, BrushPreviewRowSpec {
                            key: 0, rect: row, icon: "eraser", label: "Charcoal",
                            swatch: Some(swatch), erase_cutout: true, changed: false, unavailable: false,
                            state: Interaction::SELECTED, library: None,
                        }));
                        let (band, uv, tint, radii) = commands.iter().find_map(|cmd| match cmd {
                            DrawCmd::Image { texture_id: 9, rect, uv, tint, radii, cutout: true, .. } => Some((*rect, *uv, *tint, *radii)),
                            _ => None,
                        }).expect("cutout row swatch");
                        assert_eq!(tint, theme.palette.eraser_band.0);
                        assert!((radii.0[0] - band.height * 0.5).abs() < 0.01);
                        assert!(band.y >= row.y + theme.metrics.spacing.xs - 0.01 && band.max_y() <= layout.label_rect.y + 0.01,
                            "{width} wide: {band:?} in {row:?} above {:?}", layout.label_rect);
                        assert!(band.x > layout.preview_rect.x && band.max_x() < layout.preview_rect.max_x());
                        let (_, [u0, v0, u1, v1], _) = swatch.texture_and_uv(&theme);
                        let shown = [(uv[0] - u0) / (u1 - u0), (uv[1] - v0) / (v1 - v0), (uv[2] - u0) / (u1 - u0), (uv[3] - v0) / (v1 - v0)];
                        assert!(shown.iter().zip([0.035, 0.12, 0.965, 0.88]).all(|(a, b)| (a - b).abs() < 1e-4), "{width} wide shows {shown:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn labeled_toolbar_centers_the_lines_that_fit_the_label_column() {
        let theme = CapyTheme::light_default();
        let mut choice = layer_ui::canonical_tool_choice(ToolbarControl::Command { command: CommandId::Brush });
        let colors = ColorPair::new(&Default::default(), 0., Default::default());
        for style in [layer_ui::TileStyle::MediumLabeled, layer_ui::TileStyle::Labeled] {
            let [width, height] = style.size();
            let line_height = if style == layer_ui::TileStyle::Labeled {
                theme.metrics.typography.header.line_height
            } else {
                theme.metrics.typography.body.line_height
            };
            for scale in [1., 2.] {
                for (label, lines) in [("Open…", 1), ("Open Open", 2), ("Select a new region of the drawing", style.label_lines())] {
                    choice.label = label.into();
                    let (_, commands) = capture_at_scale([width, height], scale, |ctx| {
                        ToolbarButton {
                            key: 0, rect: Rect::new(0., 0., width, height), style,
                            state: Interaction::NONE, drawer_source: None,
                        }.paint(ctx, &theme, &choice, colors, |_, _, _| {});
                    });
                    let rect = commands.iter().find_map(|cmd| match cmd {
                        DrawCmd::TextRun(run) if run.text.as_ref() == label => Some(run.rect),
                        _ => None,
                    }).unwrap();
                    let expected_height = line_height * lines as f32;
                    assert!((rect.height - expected_height).abs() < 0.5, "{label} in {style:?} at {scale}×: {rect:?}");
                    assert!((rect.y - (height - expected_height) / 2.).abs() < 0.5);
                }
            }
        }
    }

    #[test]
    fn labeled_toolbar_tiles_reserve_a_tile_column_for_the_icon() {
        let theme = CapyTheme::dark_default();
        let mut choice = layer_ui::canonical_tool_choice(ToolbarControl::Command { command: CommandId::Brush });
        choice.label = "Unterbelichtete Bildbereiche aufhellen".into();
        let mut shaper = ctk_render::TextShaper::default();
        for style in [layer_ui::TileStyle::MediumLabeled, layer_ui::TileStyle::Labeled] {
            let [w, h] = style.size();
            for scale in [1., 2.] {
                let (_, cmds) = capture_at_scale([w, h], scale, |ctx| {
                    let tile = ToolbarButton {
                        key: 0, rect: Rect::new(0., 0., w, h), style,
                        state: Interaction::NONE, drawer_source: None,
                    };
                    tile.paint(ctx, &theme, &choice, ColorPair::new(&Default::default(), 0., Default::default()), |_, _, _| {});
                });
                let icon = cmds.iter().find_map(|cmd| match cmd {
                    DrawCmd::Icon { rect, icon, .. } if icon.as_str() == choice.icon => Some(*rect),
                    _ => None,
                }).unwrap();
                let label = cmds.iter().find_map(|cmd| match cmd {
                    DrawCmd::TextRun(run) if run.text.as_ref() == choice.label.as_str() => Some(run),
                    _ => None,
                }).unwrap();
                assert_eq!(icon, Rect::new(10., (h - 16.) / 2., 16., 16.));
                assert_eq!((label.rect.x, label.rect.max_x()), (36., w - 4.));
                assert_eq!(label.max_lines, Some(style.label_lines()));
                assert_eq!(label.truncate, TextTruncate::Ellipsis);
                let mut physical = label.style();
                physical.font_size *= scale;
                let request = ctk_scene::TextMeasureRequest::new(&label.text, physical)
                    .with_max_width(Some(label.rect.width * scale));
                let measure = |shaper: &mut ctk_render::TextShaper, lines| {
                    ctk_scene::TextMeasurer::measure_styled(shaper, request.with_max_lines(lines))
                };
                let one_line = measure(&mut shaper, Some(1));
                let wrapped = measure(&mut shaper, label.max_lines);
                assert!(wrapped.height > one_line.height && wrapped.width <= label.rect.width * scale + 1.);
                assert!(measure(&mut shaper, None).height > wrapped.height);
            }
        }
    }

    #[test]
    fn toolbar_tile_drawer_open_labeled_disabled_divider_and_action_dot_match_gtk() {
        let theme = CapyTheme::dark_default();
        let (_, tile_cmds) = capture([200.0, 100.0], |ctx| {
            let button = ToolbarButton { key: 0, rect: Rect::new(0.0, 0.0, 108.0, 54.0),
                style: layer_ui::TileStyle::MediumLabeled,
                state: Interaction::DISABLED, drawer_source: Some(layer_ui::DrawerSource { direction: layer_ui::Edge::Right, anchor: layer_ui::Bounds { x: 0., y: 0., width: 108., height: 54. } }) };
            button.paint(ctx, &theme, &layer_ui::canonical_tool_choice(ToolbarControl::Command { command: CommandId::Brush }), ColorPair::new(&Default::default(), 0., Default::default()), |_, _, _| {});
        });
        assert!(tile_cmds.iter().any(|c| matches!(
            c,
            DrawCmd::QuadSdf { radii, .. } if radii.0[1] == 0.0 && radii.0[2] == 0.0 && radii.0[0] > 0.0
        )));
        let disabled = theme.metrics.field.disabled_opacity;
        assert!(tile_cmds.iter().any(|c| matches!(
            c,
            DrawCmd::Icon { tint, .. } if tint[3] == disabled
        )));
        assert!(tile_cmds.iter().any(|c| matches!(c, DrawCmd::TextRun(_))));

        let (_, redo) = capture([54., 54.], |ctx| {
            let button = ToolbarButton { key: 0, rect: Rect::new(0., 0., 54., 54.), style: layer_ui::TileStyle::Large,
                state: Interaction::DISABLED, drawer_source: None };
            let choice = layer_ui::canonical_tool_choice(ToolbarControl::Command { command: CommandId::Redo });
            button.paint(ctx, &theme, &choice, ColorPair::new(&Default::default(), 0., Default::default()), |_, _, _| {});
        });
        assert!(redo.iter().any(|cmd| matches!(cmd, DrawCmd::Icon { icon, tint, .. }
            if icon.as_str() == "redo" && tint[3] == disabled)));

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

    #[test]
    fn unavailable_brush_group_chip_dims_to_unavailable_alpha() {
        let theme = CapyTheme::dark_default();
        let item = layer_ui::ToolSetItem {
            enabled: true,
            disabled_reason: Some("Doesn't draw on vector layers".into()),
            tooltip: None,
            label: "Pencil".into(),
            icon: "pencil",
            action: layer_ui::UiAction::SelectToolGroup { group: layer_ui::ToolGroup::Pencil },
            tap_action: None,
            selected: false,
            preview: None,
            changed: false,
        };
        let choice = ToolSetChoice {
            item: &item,
            index: 0,
            group_rows: Some(false),
            rect: Some(Rect::new(0., 0., 120., 36.)),
            visible: true, cut: false,
            has_node: false,
            declares: false,
        };
        let (_, cmds) = capture([140., 48.], |ctx| {
            choice.paint(ctx, &theme, Interaction::NONE, None, |_, _, _| {});
        });
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::Icon { icon, tint, .. } if icon.as_str() == "pencil" && (tint[3] - UNAVAILABLE_TOOL_ALPHA).abs() < 1e-3)), "group chip icon dims: {cmds:?}");
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::TextRun(run) if run.text.as_ref() == "Pencil" && (run.color[3] - UNAVAILABLE_TOOL_ALPHA).abs() < 1e-3)), "group chip label dims");
    }

    #[test]
    fn scroll_top_fade_only_fades_scrolled_rows_near_the_top_edge() {
        let vp = Rect::new(0.0, 100.0, 300.0, 400.0);
        let top_row = Rect::new(8.0, 108.0, 284.0, 36.0);
        let mid_row = Rect::new(8.0, 240.0, 284.0, 36.0);
        assert_eq!(scroll_top_fade_opacity(top_row, vp, 0.0), 1.0);
        assert_eq!(scroll_top_fade_opacity(mid_row, vp, 0.0), 1.0);
        assert!(scroll_top_fade_opacity(top_row, vp, 1.0) > 0.9);
        let half_out = scroll_top_fade_opacity(top_row, vp, 26.0);
        let almost_gone = scroll_top_fade_opacity(top_row, vp, 40.0);
        assert!(half_out < 0.5 && half_out > almost_gone && almost_gone > 0.0);
        assert_eq!(scroll_top_fade_opacity(mid_row, vp, 26.0), 1.0);
    }

    #[test]
    fn every_tile_path_paints_the_shared_tile_at_half_its_shorter_side_and_dims_by_the_disabled_token_in_light_and_dark() {
        use super::super::header::paint_zen_button;
        use super::super::phone_sheet::{PhoneGridPreviewSpec, paint_phone_grid_content, paint_phone_grid_preview};
        use layer_ui::{HeaderSize, PhoneGridInsertPreview, PhoneLayout, PhoneTileKind, PhoneTileView, TileStyle};
        let inside = |at: Rect, r: Rect| r.x >= at.x && r.y >= at.y && r.max_x() <= at.max_x() && r.max_y() <= at.max_y();
        let shapes = |cmds: &[DrawCmd], at: Rect| -> Vec<(Radii, ShapeKind)> {
            cmds.iter().filter_map(|c| match *c {
                DrawCmd::QuadSdf { rect, radii, shape, .. } | DrawCmd::GlassPanel { rect, radii, shape, .. } if rect == at => Some((radii, shape)),
                _ => None,
            }).collect()
        };
        let face = |cmds: &[DrawCmd], at: Rect| -> Vec<String> {
            cmds.iter().filter_map(|c| match c {
                DrawCmd::QuadSdf { rect, radii, shape, fill, .. } if inside(at, *rect) => Some(format!("quad {rect:?} {radii:?} {shape:?} {fill:?}")),
                DrawCmd::Icon { rect, icon, tint, .. } if inside(at, *rect) => Some(format!("icon {rect:?} {icon} {tint:?}")),
                _ => None,
            }).collect()
        };
        let choice = layer_ui::canonical_tool_choice(ToolbarControl::Command { command: CommandId::Brush });
        let colors = ColorPair::new(&Default::default(), 0.0, Default::default());
        for (theme, disabled) in [CapyTheme::light_default(), CapyTheme::dark_default()].into_iter().flat_map(|t| [(t, false), (t, true)]) {
            let state = Interaction::SELECTED.with(Interaction::DISABLED, disabled);
            let phone_tile = |kind| PhoneTileView { id: 3, kind, icon: Some("menu"), label: String::new(), selected: true, enabled: !disabled, sheet_open: false, tile: None };
            let shared = |tile: TileButton<'_>| capture([400., 400.], |ctx| { tile.paint(ctx, &theme); }).1;
            let mut cases = Vec::new();
            for style in TileStyle::ALL {
                let [w, h] = style.size();
                let rect = Rect::new(4., 4., w, h);
                let path = capture([400., 400.], |ctx| ToolbarButton { key: 1, rect, style, state, drawer_source: None }
                    .paint(ctx, &theme, &choice, colors, |_, _, _| {})).1;
                let tile = TileButton {
                    label: (style.label_lines() > 0).then_some(TileLabel { text: &choice.label, style }),
                    variant_marker: choice.control.has_variants().then_some(rect),
                    ..TileButton::new(rect, ControlGlyph::static_symbol(choice.icon), style.icon_size() as f32, state, TileSurface::Toolbar)
                };
                cases.push((format!("desktop toolbar {style:?}"), rect, path, Some(shared(tile))));
            }
            for size in HeaderSize::ALL {
                let rect = Rect::new(4., 4., size.tile(), size.tile());
                let tile = TileButton::new(rect, ControlGlyph::static_symbol("settings"), size.icon() as f32, state, TileSurface::Glass { on_title_bar: true });
                cases.push((format!("title bar {size:?}"), rect, shared(tile), None));
                let chip = capture([400., 400.], |ctx| paint_zen_button(ctx, &theme, rect, "capy-looking-up", size.capy_icon() as f32, state, 1.0)).1;
                cases.push((format!("Capy chip {size:?}"), rect, chip, None));
            }
            let side = PhoneLayout::TILE_SIZE;
            let (grid, rect) = (Rect::new(4., 4., side, side), Rect::new(4., 4., side, side));
            let kinds = [PhoneTileKind::Capy, PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::Brush })];
            for (kind, icon) in kinds.into_iter().zip([41.0, HeaderSize::Medium.icon() as f32]) {
                let tiles = [phone_tile(kind)];
                let path = capture([400., 400.], |ctx| {
                    paint_phone_grid_content(ctx, &theme, grid, &tiles, &[rect], side, HeaderSize::Medium.icon() as f32, 41.0, None, false, None, false, |_, _, _, _| Interaction::NONE);
                }).1;
                let tile = TileButton::new(rect, ControlGlyph::static_symbol("menu"), icon, state, TileSurface::Glass { on_title_bar: true });
                cases.push((format!("phone grid {kind:?}"), rect, path, Some(shared(tile))));
            }
            let preview = PhoneGridInsertPreview { cols: 2, rows: 1, tiles: kinds.map(phone_tile).to_vec(), insert_index: 1, inserted_count: 1 };
            for bounds in [Rect::new(0., 0., 300., 100.), Rect::new(0., 0., 60., 100.)] {
                let spec = PhoneGridPreviewSpec { bounds, preview: &preview, color_pair: None, max_cols: 2, landscape: false, swapped: false, drag: None };
                let (layout, path) = capture([400., 400.], |ctx| paint_phone_grid_preview(ctx, &theme, &spec));
                cases.push((format!("insert preview card {}", layout.tile_size), layout.grid_rect, path.clone(), None));
                cases.push((format!("insert preview tile {}", layout.tile_size), layout.tile_rects[1], path, None));
            }
            let pill = capture([400., 400.], |ctx| {
                paint_phone_grid_content(ctx, &theme, Rect::new(4., 4., 2. * side + 2., side), &[phone_tile(PhoneTileKind::Menu)], &[rect], side, 28., 41., None, false, None, false, |_, _, _, _| Interaction::NONE);
            }).1;
            cases.push(("phone grid pill".into(), Rect::new(4., 4., 2. * side + 2., side), pill, None));

            for (name, at, path, expected) in &cases {
                let tile = if name.starts_with("insert preview card") || name == "phone grid pill" { at.height.min(side) } else { at.width.min(at.height) };
                let want = (Radii::uniform(tile / 2.0), ShapeKind::Squircle);
                let drawn = shapes(path, *at);
                assert!(!drawn.is_empty() && drawn.iter().all(|&s| s == want), "{name}: {drawn:?}, want {want:?}");
                if let Some(expected) = expected {
                    assert_eq!(face(path, *at), face(expected, *at), "{name} is not the shared tile painter's output");
                }
                let tints: Vec<_> = path.iter().filter_map(|c| match c {
                    DrawCmd::Icon { rect, icon, tint, .. } if inside(*at, *rect) => Some((icon.as_str() == "layer-tool-group-symbolic", *tint)),
                    _ => None,
                }).collect();
                let content = if disabled { theme.palette.text.with_alpha(theme.metrics.field.disabled_opacity) } else { theme.palette.text };
                assert!(!tints.is_empty() && tints.iter().all(|&(marker, tint)| tint == if marker { theme.palette.text } else { content }.0),
                    "{name} disabled={disabled}: {tints:?}");
            }
        }
    }

    #[test]
    fn toolbar_button_shrinks_on_contact_except_when_disabled_reduced_or_joined_to_its_drawer() {
        use ctk::{BuildInputs, Component, Components, CompositorMotionState, PodDamageTracker};
        let theme = CapyTheme::dark_default();
        let choice = layer_ui::canonical_tool_choice(ToolbarControl::Command { command: CommandId::Brush });
        let colors = ColorPair::new(&Default::default(), 0.0, Default::default());
        let tile = Rect::new(20.0, 20.0, 54.0, 54.0);

        struct Probe<'a> {
            theme: &'a CapyTheme,
            choice: &'a layer_ui::ToolChoice,
            colors: ColorPair,
            tile: Rect,
            drawer_source: Option<layer_ui::DrawerSource>,
            recorded: std::cell::RefCell<Vec<Rect>>,
        }
        impl Component for Probe<'_> {
            type Key = u8;
            type Target = u8;
            type Msg = ();
            type BuildCtx<'a> = Interaction;
            type EventCtx<'a> = ();
            fn key(&self) -> u8 { 0 }
            fn can_reuse(&self) -> bool { false }
            fn build(&mut self, inputs: &mut BuildInputs<'_, '_, Self>, ctx: &mut PaintCtx<'_, u8, u8>) {
                let state = inputs.read(|&s| s);
                self.recorded.borrow_mut().clear();
                ToolbarButton {
                    key: 42,
                    rect: self.tile,
                    style: layer_ui::TileStyle::Large,
                    state,
                    drawer_source: self.drawer_source,
                }
                .paint(ctx, self.theme, self.choice, self.colors, |kind, r, _| {
                    if kind == crate::components::ElementKind::Button { self.recorded.borrow_mut().push(r); }
                });
            }
        }

        let run_from = |state: Interaction, reduced: bool, drawer_source: Option<layer_ui::DrawerSource>| {
            let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            comps.set_reduced_motion(reduced);
            comps.push(Probe { theme: &theme, choice: &choice, colors, tile, drawer_source, recorded: Default::default() });
            let mut asm = SceneAssembly::new(TransformTree::new(), [120.0, 120.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            comps.build_selected(&state, ([120.0, 120.0], 1.0), 10_000_000, &mut asm.splice_target(), |_| true, |_, _, _| {});
            let mut motion = CompositorMotionState::new();
            let (scene, _) = asm.finalize([120.0, 120.0], 1, true, 10_000_000, &mut PodDamageTracker::new(), &mut motion);
            let recorded = comps.get(&0).unwrap().recorded.borrow().clone();
            (scene, motion, recorded)
        };
        let run = |state: Interaction, reduced: bool| run_from(state, reduced, None);

        let (_, rest_motion, _) = run(Interaction::NONE, false);
        assert!(rest_motion.declared_scales().is_empty());

        let (pressed, pressed_motion, recorded) = run(Interaction::CONTACT, false);
        assert_eq!(pressed_motion.declared_scales().len(), 1);
        let decl = pressed_motion.declared_scales()[0];
        let want = theme.press().scale_for(tile);
        assert!((decl.target - want).abs() < 1e-5);
        assert_eq!(pressed.transforms.world_scale(decl.transform), [want, want]);
        assert!(pressed.display_list.commands.iter().all(|c| c.transform() == decl.transform));
        assert_eq!(recorded, vec![tile]);

        let (_, disabled_motion, _) = run(Interaction::CONTACT | Interaction::DISABLED, false);
        assert!(disabled_motion.declared_scales().is_empty());

        let (_, reduced_motion, _) = run(Interaction::CONTACT, true);
        assert!(reduced_motion.declared_scales().is_empty());

        let source = layer_ui::DrawerSource { anchor: crate::theme::rect_to_bounds(tile), direction: layer_ui::Edge::Right };
        let (_, joined_motion, joined_recorded) = run_from(Interaction::CONTACT, false, Some(source));
        assert!(joined_motion.declared_scales().is_empty(), "a tile joined to its open drawer keeps its square join");
        assert_eq!(joined_recorded, vec![tile]);

        let tile_fill = |scene: &ctk_scene::SceneTransaction| scene.display_list.commands.iter().find_map(|c| match *c {
            DrawCmd::QuadSdf { rect, fill, .. } if rect == tile => Some(fill), _ => None,
        }).expect("joined tile fill");
        let pressed_fill = theme.state_tint(theme.palette.open_tile_glass, Interaction::PRESSED, 0.08, 0.16).0;
        assert_ne!(tile_fill(&run_from(Interaction::NONE, true, Some(source)).0), pressed_fill);
        for (pointer, contact) in [("touch or pen", Interaction::CONTACT), ("mouse", Interaction::CONTACT | Interaction::PRESSED)] {
            let (scene, motion, _) = run_from(contact, true, Some(source));
            assert!(motion.declared_scales().is_empty(), "{pointer}");
            assert_eq!(tile_fill(&scene), pressed_fill, "{pointer} contact on a joined tile with reduced motion shows the pressed tint");
        }
    }

    #[test]
    fn constrained_toolbar_and_title_bar_cells_keep_their_own_glyph_and_swatch_fit() {
        use layer_ui::TileStyle::{Large, Medium, MediumLabeled, Small};
        let theme = CapyTheme::light_default();
        let colors = ColorPair::new(&Default::default(), 0.0, Default::default());
        let toolbar_glyph = |style, rect: Rect, control| {
            let choice = layer_ui::canonical_tool_choice(control);
            let mut glyphs = Vec::new();
            capture([600., 600.], |ctx| ToolbarButton { key: 1, rect, style, state: Interaction::NONE, drawer_source: None }
                .paint(ctx, &theme, &choice, colors, |kind, r, _| if matches!(kind, crate::components::ElementKind::Icon | crate::components::ElementKind::CustomDrawing) { glyphs.push(r) }));
            glyphs[0]
        };
        let redo = ToolbarControl::Command { command: CommandId::Redo };
        for (style, [w, h], symbol, swatch) in [
            (Small, [36., 36.], 16., 16.), (Small, [36., 16.], 10., 12.), (Small, [36., 20.], 12., 16.), (Small, [36., 4.], 10., 12.),
            (Medium, [54., 54.], 24., 24.), (Medium, [54., 26.], 18., 22.),
            (Large, [72., 72.], 32., 32.), (Large, [36., 72.], 28., 32.),
            (MediumLabeled, [108., 54.], 16., 16.),
        ] {
            let rect = Rect::new(10., 10., w, h);
            let slot = if style.label_lines() > 0 { Rect::new(rect.x, rect.y, layer_ui::TILE_SIZE, h) } else { rect };
            assert_eq!(toolbar_glyph(style, rect, redo), centered_square(slot, symbol), "{style:?} {w}x{h} symbol");
            assert_eq!(toolbar_glyph(style, rect, ToolbarControl::Color), centered_square(rect, swatch), "{style:?} {w}x{h} swatch");
        }
        let glass = |rect: Rect, glyph, icon| TileButton::new(rect, glyph, icon, Interaction::NONE, TileSurface::Glass { on_title_bar: true });
        for ([w, h], icon) in [([36., 36.], 20f32), ([48., 48.], 28.), ([60., 60.], 36.), ([36., 20.], 20.), ([60., 30.], 36.)] {
            let rect = Rect::new(10., 10., w, h);
            let fit = icon.min(h - 2. * theme.metrics.header_tool_pad).max(theme.metrics.icon.sm);
            let face = capture([600., 600.], |ctx| glass(rect, ControlGlyph::static_symbol("settings"), icon).paint(ctx, &theme)).0;
            assert_eq!(face.glyph, centered_square(rect, fit), "title bar {w}x{h} symbol");
            let face = capture([600., 600.], |ctx| glass(rect, ControlGlyph::Colors(colors), icon).paint(ctx, &theme)).0;
            assert_eq!(face.glyph, centered_square(rect, fit.min(w.min(h) - theme.metrics.spacing.sm).max(12.)), "title bar {w}x{h} swatch");
        }
    }

    #[test]
    fn gradient_bar_inset_geometry_keeps_handles_inside_26px_and_paints_stop_colors() {
        let box_rect = Rect::new(10.0, 20.0, 120.0, 26.0);
        let inset = GradientBarGeometry::inset(box_rect);
        assert!(inset.inset_stops);
        assert_eq!(inset.hit_rect, box_rect);
        assert_eq!(inset.rect.height, 14.0);
        assert_eq!(inset.rect.x, box_rect.x + layer_ui::GradientTrack::INSET);
        assert_eq!(inset.rect.max_x(), box_rect.max_x() - layer_ui::GradientTrack::INSET);
        for pos in [0.0, 0.5, 1.0] {
            let h = inset.stop_rect(pos);
            assert_eq!((h.width, h.height), (12.0, 12.0));
            assert!(h.x >= box_rect.x && h.max_x() <= box_rect.max_x(), "handle {pos} stays horizontally inside 26px box: {h:?}");
            assert!(h.y >= box_rect.y && h.max_y() <= box_rect.max_y(), "handle {pos} stays vertically inside 26px box: {h:?}");
            assert!(h.max_y() > inset.rect.max_y(), "handle hangs below 14px strip");
        }
        let panel = GradientBarGeometry::new(Rect::new(10.0, 20.0, 120.0, 28.0));
        assert!(!panel.inset_stops);

        let rgb = |rgba| layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, rgba).unwrap();
        let grad = layer_core::GradientDefinition::new(vec![
            layer_core::GradientStop { position: 0.0, color: rgb([1.0, 0.0, 0.0, 1.0]) },
            layer_core::GradientStop { position: 0.5, color: rgb([0.0, 1.0, 0.0, 1.0]) },
            layer_core::GradientStop { position: 1.0, color: rgb([0.0, 0.0, 1.0, 1.0]) },
        ]);
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let (_, cmds) = capture([160.0, 60.0], |ctx| {
                paint_gradient_bar_geometry(ctx, &theme, inset, Radii::uniform(4.0), &grad, Some(1), Interaction::NONE);
            });
            for stop in &grad.stops {
                let enc = stop.color.encoded_in(RgbSpace::Srgb).unwrap();
                let expected = Color::rgba(enc[0], enc[1], enc[2], stop.color.rgba[3]).0;
                assert!(
                    cmds.iter().any(|c| matches!(c, DrawCmd::QuadSdf { rect, fill, .. } if rect.width == 12.0 && rect.height == 12.0 && *fill == expected)),
                    "missing 12px colored stop handle for {:?}", stop.color
                );
            }
        }
    }

    #[test]
    fn shared_bar_toolbar_and_divider_painters_match_across_themes_and_sizes() {
        let colors = ColorPair::new(&Default::default(), 0.0, Default::default());
        let choice = layer_ui::canonical_tool_choice(ToolbarControl::Command { command: CommandId::Select });
        let styles = [
            layer_ui::TileStyle::Small,
            layer_ui::TileStyle::Medium,
            layer_ui::TileStyle::Large,
            layer_ui::TileStyle::MediumLabeled,
            layer_ui::TileStyle::Labeled,
        ];
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let rect = Rect::new(10.0, 10.0, 36.0, 36.0);
            for state in [Interaction::NONE, Interaction::HOVER, Interaction::PRESSED, Interaction::SELECTED] {
                let (_, bar_cmds) = capture([80.0, 80.0], |ctx| {
                    let mut draw = CanvasBarButtonDraw::bar("", Some(choice.icon), true, 1);
                    draw.selected = state.is_selected();
                    paint_canvas_bar_button(ctx, &theme, rect, draw, state);
                });
                let (_, tile_cmds) = capture([80.0, 80.0], |ctx| {
                    ToolbarButton { key: 1, rect, style: layer_ui::TileStyle::Small, state, drawer_source: None }
                        .paint(ctx, &theme, &choice, colors, |_, _, _| {});
                });
                let bg = |cmds: &[DrawCmd]| cmds.iter().find_map(|c| match c { DrawCmd::QuadSdf { fill, .. } => Some(*fill), _ => None });
                assert_eq!(bg(&tile_cmds), bg(&bar_cmds), "surface fill parity for {state:?} dark={}", theme.palette.dark);
            }

            let (_, bar_sep) = capture([80.0, 60.0], |ctx| {
                paint_canvas_bar_separator(ctx, &theme, 20.0, 10.0, 36.0, 1.0);
            });
            let (_, tb_sep) = capture([80.0, 60.0], |ctx| {
                paint_toolbar_divider(ctx, &theme, Rect::new(10.0, 10.0, 8.0, 36.0), false);
            });
            let sep_rect = |cmds: &[DrawCmd]| cmds.iter().find_map(|c| match c {
                DrawCmd::QuadSdf { rect, fill, .. } => Some((*rect, *fill)),
                _ => None,
            }).unwrap();
            let (bar_r, bar_fill) = sep_rect(&bar_sep);
            let (tb_r, tb_fill) = sep_rect(&tb_sep);
            assert_eq!((bar_r.x, bar_r.y, bar_r.width, bar_r.height, bar_fill), (14.0, tb_r.y, tb_r.width, tb_r.height, tb_fill), "divider parity dark={}", theme.palette.dark);

            for style in styles {
                let [w, h] = style.size();
                let (_, cmds) = capture([w + 16.0, h + 16.0], |ctx| {
                    ToolbarButton { key: 2, rect: Rect::new(0.0, 0.0, w, h), style, state: Interaction::NONE, drawer_source: None }
                        .paint(ctx, &theme, &choice, colors, |_, _, _| {});
                });
                assert!(cmds.iter().any(|c| matches!(c, DrawCmd::Icon { icon, .. } if icon.as_str() == choice.icon)), "{style:?}");
                assert!(cmds.iter().any(|c| matches!(c, DrawCmd::Icon { icon, .. } if icon.as_str() == TOOL_GROUP_MARKER)), "{style:?}");
                if style.label_lines() > 0 {
                    assert!(cmds.iter().any(|c| matches!(c, DrawCmd::TextRun(_))), "{style:?}");
                }
            }
        }
    }

    #[test]
    fn tool_options_share_bar_widths_and_faces_without_double_clearance() {
        with_shared_measurer(|measure| measure.fonts().wait_until_ready());
        let loc = Localizer::shared(layer_ui::UiLanguage::English);
        let base = layer_ui::TonalOptions::default().controls(&loc).into_iter().next().unwrap();
        let mut tol = base.clone();
        tol.id = "tolerance";
        tol.label = "Tolerance".into();
        tol.numeric = layer_ui::NumericControl::percent();
        let mut corners = base;
        corners.id = "figure_corners";
        corners.label = "Corners".into();
        corners.numeric = layer_ui::NumericControl::number(3.0, 20.0, 1.0, 0);
        let options = vec![ToolOption::Numeric(tol), ToolOption::Numeric(corners)];
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let rect = Rect::new(0.0, 0.0, 800.0, 36.0);
            let text_sizes = tool_options_slot_sizes(&options, ToolOptionsStyle { text: true, sliders: true }, Axis::Horizontal, rect, &theme, &loc);
            let icon_sizes = tool_options_slot_sizes(&options, ToolOptionsStyle { text: false, sliders: true }, Axis::Horizontal, rect, &theme, &loc);
            let compact_sizes = tool_options_slot_sizes(&options, ToolOptionsStyle { text: true, sliders: false }, Axis::Horizontal, rect, &theme, &loc);
            assert!(text_sizes[0][0] >= 118.0, "text bar slider min 118 px: {:?}", text_sizes[0]);
            assert!(icon_sizes[0][0] >= 96.0 && icon_sizes[0][0] <= text_sizes[0][0], "icon bar slider min 96 px: {:?}", icon_sizes[0]);
            assert_eq!(compact_sizes[0][0], 36.0, "compact mode keeps single tile width");
            assert_eq!(text_sizes[1][0], icon_sizes[1][0], "count stepper width is shared");

            let mut placed = Vec::new();
            place_tool_options(&options, ToolOptionsSlot { style: ToolOptionsStyle { text: true, sliders: true }, tiles: layer_ui::TileStyle::Small, axis: Axis::Horizontal, rect }, &theme, &loc, |i, r, field| {
                placed.push((i, r, matches!(field, ToolField::Number(_, ToolNumberStyle::Bar { icon: None }, None)), matches!(field, ToolField::Count(_))));
            });
            assert_eq!(placed.len(), 2);
            assert!(placed[0].2, "numeric option uses Style A Bar with name");
            assert!(placed[1].3, "figure_corners uses Count face");
            assert_eq!(placed[0].1.width, text_sizes[0][0], "clearance applied once");
        }
    }

    #[test]
    fn toolbar_and_floating_bar_preserve_disabled_fill_high_contrast_border_and_separator_x() {
        let colors = ColorPair::new(&Default::default(), 0.0, Default::default());
        let choice = layer_ui::canonical_tool_choice(ToolbarControl::Command { command: CommandId::Select });
        let rect = Rect::new(10.0, 10.0, 36.0, 36.0);
        let quad = |cmds: &[DrawCmd]| cmds.iter().find_map(|c| match c {
            DrawCmd::QuadSdf { rect, fill, border_width, .. } => Some((*rect, *fill, *border_width)),
            _ => None,
        });
        for base in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let sel_dis = Interaction::SELECTED | Interaction::DISABLED;
            let (_, tb_sel_dis) = capture([80.0, 80.0], |ctx| {
                ToolbarButton { key: 1, rect, style: layer_ui::TileStyle::Small, state: sel_dis, drawer_source: None }
                    .paint(ctx, &base, &choice, colors, |_, _, _| {});
            });
            let (_, bar_sel_dis) = capture([80.0, 80.0], |ctx| {
                let mut draw = CanvasBarButtonDraw::bar("", Some(choice.icon), true, 1);
                draw.selected = true;
                draw.enabled = false;
                paint_canvas_bar_button(ctx, &base, rect, draw, Interaction::NONE);
            });
            assert_eq!(quad(&tb_sel_dis).unwrap().1, base.palette.selection.with_alpha(base.palette.selection.0[3] * base.metrics.form.disabled_opacity).0);
            assert_eq!(quad(&bar_sel_dis).unwrap().1, base.palette.selection.with_alpha(DISABLED_BAR_ALPHA).0);

            let mut hc = base;
            hc.high_contrast = true;
            let (_, hc_tb_idle) = capture([80.0, 80.0], |ctx| {
                ToolbarButton { key: 2, rect, style: layer_ui::TileStyle::Small, state: Interaction::NONE, drawer_source: None }
                    .paint(ctx, &hc, &choice, colors, |_, _, _| {});
            });
            let (_, hc_bar_idle) = capture([80.0, 80.0], |ctx| {
                paint_canvas_bar_button(ctx, &hc, rect, CanvasBarButtonDraw::bar("", Some(choice.icon), true, 2), Interaction::NONE);
            });
            assert!(quad(&hc_tb_idle).unwrap().2 > 0.0, "high contrast outlines idle toolbar tile");
            assert!(quad(&hc_bar_idle).is_none_or(|(_, _, bw)| bw == 0.0), "high contrast does not outline idle floating bar button");

            let (_, sep_cmds) = capture([80.0, 60.0], |ctx| {
                paint_canvas_bar_separator(ctx, &base, 20.0, 10.0, 36.0, 1.0);
            });
            assert_eq!(quad(&sep_cmds).unwrap().0.x, 14.0, "floating separator stays at x=14 for item_left=20 scale=1");
        }
    }

    #[test]
    fn tool_options_keep_modes_counters_icon_menus_and_toggles_36_px_tall_and_zoom_choices_joined() {
        with_shared_measurer(|measure| measure.fonts().wait_until_ready());
        let theme = CapyTheme::light_default();
        let loc = Localizer::shared(layer_ui::UiLanguage::English);
        let item = |label: &str, icon: &'static str, selected| ToolSetItem {
            enabled: true, disabled_reason: None, tooltip: None, label: label.into(),
            icon, action: layer_ui::UiAction::Invoke { command: layer_ui::CommandId::Select },
            tap_action: None, selected, preview: None, changed: false,
        };
        let modes = ToolOption::Choice {
            id: "selection-mode", label: "Mode".into(), segmented: true, labeled: true,
            columns: None, beside: None, before: None, heading: None, reset: None,
            items: vec![
                item("Replace", "select-replace", true),
                item("Add", "select-add", false),
                item("Subtract", "select-subtract", false),
                item("Intersect", "select-intersect", false),
            ],
        };
        let base = layer_ui::TonalOptions::default().controls(&loc).into_iter().next().unwrap();
        let mut corners = base;
        corners.id = "figure_corners";
        corners.label = "Corners".into();
        corners.numeric = layer_ui::NumericControl::number(3.0, 20.0, 1.0, 0);

        let source = ToolOption::Choice {
            id: "selection-source", label: "Lines From".into(), segmented: true, labeled: true,
            columns: None, beside: None, before: None, heading: None, reset: None,
            items: vec![item("Ref", "reference", true), item("Vis", "eye", false), item("Edit", "layers", false)],
        };
        let close_gaps = ToolOption::Choice {
            id: "close-gaps", label: "Close Gaps".into(), segmented: true, labeled: true,
            columns: None, beside: None, before: None, heading: None, reset: None,
            items: vec![item("Auto", "close-gap", true), item("Off", "close-gap", false)],
        };

        let tile = theme.metrics.tile_size;
        let tall_opts = vec![modes, ToolOption::Numeric(corners), source.clone(), close_gaps.clone()];
        for tiles in [layer_ui::TileStyle::Medium, layer_ui::TileStyle::Large] {
            let height = tiles.size()[1];
            let rect = Rect::new(0.0, 0.0, 1400.0, height);
            let sizes = tool_options_slot_sizes(&tall_opts, ToolOptionsStyle::default(), Axis::Horizontal, rect, &theme, &loc);
            assert_eq!(sizes[0], [4.0 * tile + 3.0 * layer_ui::TILE_GAP, tile], "{tiles:?} mode tiles");
            assert!(sizes[1][0] >= 2.0 * tile + 2.0 * layer_ui::TILE_GAP + 32.0 && sizes[1][1] == tile, "{tiles:?} counter {:?}", sizes[1]);
            assert_eq!([sizes[2], sizes[3]], [[tile, tile]; 2], "{tiles:?} icon menu and toggle");
            let mut slots = Vec::new();
            place_tool_options(&tall_opts, ToolOptionsSlot { style: ToolOptionsStyle::default(), tiles, axis: Axis::Horizontal, rect }, &theme, &loc, |i, r, _| {
                slots.push((i, r));
            });
            assert_eq!(slots.len(), 4);
            for (i, r) in &slots {
                assert_eq!((r.y, r.height), ((height - tile) * 0.5, tile), "{tiles:?} field {i} keeps the 36 px row");
            }
            let last_mode_tile = super::super::header::canvas_bar_tile_rect(slots[0].1, 3);
            assert!(last_mode_tile.max_x() <= slots[0].1.max_x() + 0.01 && last_mode_tile.max_x() <= slots[1].1.x);
            let (dec, readout, inc) = super::super::header::canvas_bar_count_rects(slots[1].1, &theme);
            assert!(dec.max_x() < readout.x && readout.max_x() < inc.x && readout.width >= 32.0 && dec.height == tile);
        }

        let zoom_click = ToolOption::Choice {
            id: "zoom-click", label: "Click".into(), segmented: true, labeled: true,
            columns: None, beside: None, before: None, heading: None, reset: None,
            items: vec![item("In", "zoom-in", true), item("Out", "zoom-out", false)],
        };
        let small_rect = Rect::new(0.0, 0.0, 1400.0, 36.0);
        let small_opts = vec![source, close_gaps, zoom_click];
        let small_sizes = tool_options_slot_sizes(&small_opts, ToolOptionsStyle::default(), Axis::Horizontal, small_rect, &theme, &loc);
        assert_eq!(small_sizes[0][0], 36.0, "selection-source reserves one icon tile, not 3");
        assert_eq!(small_sizes[1][0], 36.0, "close-gaps reserves one toggle tile, not 2");
        let mut zoom_is_segmented = false;
        place_tool_options(&small_opts, ToolOptionsSlot { style: ToolOptionsStyle::default(), tiles: layer_ui::TileStyle::Small, axis: Axis::Horizontal, rect: small_rect }, &theme, &loc, |i, _, field| {
            if i == 2 {
                zoom_is_segmented = matches!(field, ToolField::Buttons(_, ToolControlStyle::Segmented { vertical: false }, _));
            }
        });
        assert!(zoom_is_segmented, "zoom-click keeps joined Segmented control");
    }

    #[test]
    fn medium_and_large_tool_options_keep_capsule_side_inset_equal_to_vertical_inset() {
        let theme = CapyTheme::light_default();
        with_shared_measurer(|measure| {
            measure.fonts().wait_until_ready();
            measure.sync_fonts();
        });
        let loc = Localizer::shared(layer_ui::UiLanguage::English);
        let choice_item = |label: &str, selected| ToolSetItem {
            enabled: true, disabled_reason: None, tooltip: None, label: label.into(),
            icon: "", action: layer_ui::UiAction::Invoke { command: layer_ui::CommandId::Select },
            tap_action: None, selected, preview: None, changed: false,
        };
        let setting = layer_ui::TonalOptions::default().controls(&loc).into_iter().next().unwrap();
        let range_lo = setting.clone();
        let range_hi = setting.clone();
        let gradient = layer_ui::PropertyControl {
            curve: None,
            gradient: None,
            paper: None,
            font: None,
            page: None,
            plot: Vec::new(),
            key: "gradient".into(),
            label: "Gradient".into(),
            section: None,
            section_id: None,
            kind: layer_ui::PropertyKind::Gradient,
            value: layer_core::EffectValue::Gradient(layer_core::GradientDefinition::default()),
            default: layer_core::EffectValue::Gradient(layer_core::GradientDefinition::default()),
            modified: false,
            color_action: None,
            reset: None,
            disabled: false,
        };
        let options = vec![
            ToolOption::Numeric(setting),
            ToolOption::Range { id: "range", label: "Range".into(), bounds: [range_lo, range_hi] },
            ToolOption::Choice {
                id: "blend", label: "Blend".into(), segmented: false, labeled: true,
                columns: None, beside: None, before: None, heading: None, reset: None,
                items: vec![choice_item("Normal", true), choice_item("Multiply", false)],
            },
            ToolOption::Choice {
                id: "zoom-click", label: "Click".into(), segmented: true, labeled: true,
                columns: None, beside: None, before: None, heading: None, reset: None,
                items: vec![choice_item("In", true), choice_item("Out", false)],
            },
            ToolOption::Checklist {
                id: "flags", label: "Flags".into(), before: None,
                items: vec![choice_item("Anti-alias", true)],
            },
            ToolOption::Gradient(Box::new(gradient)),
            ToolOption::Action {
                state: layer_ui::CommandState {
                    id: layer_ui::CommandId::CenterZoomClicks, checkable: false, icon: None,
                    label: "Center on clicks".into(), enabled: true, disabled_reason: None, selected: false,
                    shortcut: String::new(), tooltip: String::new(), bindings: Vec::new(),
                },
                checkable: false,
                menu: None,
            },
        ];
        let mut small_inner_widths = Vec::new();
        for tiles in [layer_ui::TileStyle::Small, layer_ui::TileStyle::Medium, layer_ui::TileStyle::Large] {
            let [_, lane_h] = tiles.size();
            let outer_r = tiles.corner_radius();
            let bar = Rect::new(0.0, 0.0, 2400.0, lane_h);
            let sizes = tool_options_slot_sizes(&options, ToolOptionsStyle::default(), Axis::Horizontal, bar, &theme, &loc);
            let fit = layer_ui::tool_options_layout(bar.width, bar.height, Axis::Horizontal, &sizes, tiles.size(), tiles.gap());
            let mut controls = Vec::new();
            place_tool_options(&options, ToolOptionsSlot { style: ToolOptionsStyle::default(), tiles, axis: Axis::Horizontal, rect: bar }, &theme, &loc, |i, r, field| {
                let control = match field {
                    ToolField::Number(s, style, _) => {
                        let (layout, _) = capture([2400.0, lane_h], |ctx| {
                            super::super::number_row::NumberRowLayout::for_control(ctx, &theme, style, r, &s.numeric, (&s.label, Some("50 %")), Interaction::NONE)
                        });
                        layout.track_rect.unwrap()
                    }
                    ToolField::BarAction { .. } => super::super::header::canvas_bar_control_rect(r, &theme),
                    _ => r,
                };
                controls.push((i, control));
            });
            assert_eq!(controls.len(), options.len(), "{tiles:?} placed every option");
            for (i, control) in controls {
                let slot = bounds_to_rect(fit.fields[i].unwrap());
                let left_gap = control.x - slot.x;
                let right_gap = slot.max_x() - control.max_x();
                let top_gap = control.y - slot.y;
                let bottom_gap = slot.max_y() - control.max_y();
                let inner_r = theme.metrics.radius.control.min(control.height * 0.5);
                assert!((left_gap - top_gap).abs() < 0.01, "{tiles:?} field {i}: left {left_gap} != top {top_gap}");
                assert!((right_gap - bottom_gap).abs() < 0.01, "{tiles:?} field {i}: right {right_gap} != bottom {bottom_gap}");
                assert!((outer_r - (inner_r + left_gap)).abs() < 0.01, "{tiles:?} field {i}: outer {outer_r} != {inner_r} + {left_gap}");
                if tiles == layer_ui::TileStyle::Small {
                    small_inner_widths.push(control.width);
                } else {
                    assert!(
                        control.width >= small_inner_widths[i] - 1.0,
                        "{tiles:?} field {i}: inner width shrank from {} to {}",
                        small_inner_widths[i],
                        control.width,
                    );
                }
            }
        }
        let bar_slot = Rect::new(0.0, 0.0, 140.0, 36.0);
        let bar_ctrl = super::super::header::canvas_bar_control_rect(bar_slot, &theme);
        assert_eq!(bar_ctrl.x - bar_slot.x, 5.0);
        assert_eq!(bar_ctrl.y - bar_slot.y, 5.0);
    }

    #[test]
    fn tool_option_button_and_unlabeled_popover_rows_collapse_caption_height() {
        let theme = CapyTheme::dark_default();
        let m = &theme.metrics;
        let item = layer_ui::ToolSetItem {
            enabled: true, disabled_reason: None, tooltip: None, label: "Fit grid to a square…".into(), icon: "",
            selected: false, action: layer_ui::UiAction::Invoke { command: layer_ui::CommandId::CenterRuler },
            tap_action: None, preview: None, changed: false,
        };
        let btn_row = ToolPanelRow::Option(
            ToolOption::Button { id: "perspective-grid-square", before: None, item: item.clone() },
            None,
        );
        assert_eq!(tool_row_height(&btn_row, 220., m), m.control_height);
        let mut saw_button = false;
        place_tool_row(&btn_row, Rect::new(0., 0., 220., m.control_height), m, |_, field| {
            if matches!(field, ToolField::Buttons(ToolChoices::One(_), ToolControlStyle::Button, 3)) {
                saw_button = true;
            }
        });
        assert!(saw_button, "ToolOption::Button paints with ToolControlStyle::Button");

        let grid_choice = ToolPanelRow::Option(
            ToolOption::Choice {
                id: "perspective-grid", label: "Grid".into(), segmented: false, labeled: false,
                columns: None, beside: None, before: None, heading: None, reset: None, items: vec![item],
            },
            None,
        );
        let rows = [grid_choice];
        let panel_list = ToolSettingsList::new(&rows, 220., m);
        assert_eq!(panel_list.height(), m.typography.label.line_height + m.control_height);
        let pop_list = ToolSettingsList::with_title(&rows, 220., m, "Grid");
        assert_eq!(pop_list.height(), m.control_height);
        let mut menu_label = None;
        pop_list.fields(Rect::new(0., 0., 220., pop_list.height()), 0., |_, _, field| {
            assert!(!matches!(field, ToolField::Text(..) | ToolField::Caption(..)), "matching pop-up choice emits no caption");
            if let ToolField::Menu(label, _, 5, CapyMenuButton::ChoiceField) = field {
                menu_label = Some(label.to_string());
            }
        });
        assert_eq!(menu_label.as_deref(), Some("Grid"), "choice keeps its name for screen readers");

        let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let slider = [ToolPanelRow::Number(layer_ui::ToolPanelNumber {
            setting: layer_ui::TonalOptions::default().softness_control(&loc),
            entry: ToolPanelEntry::Slider,
            reset: None,
        })];
        let slider_label = match &slider[0] { ToolPanelRow::Number(n) => n.setting.label.clone(), _ => unreachable!() };
        let slider_pop = ToolSettingsList::with_title(&slider, 220., m, &slider_label);
        assert_eq!(slider_pop.height(), m.slider_row_height(), "single slider pop-ups keep their normal layout");
    }

    #[test]
    fn toolbar_color_panel_paints_symbol_while_color_control_paints_color_pair() {
        use ctk::{Component, Components, SceneAssembly};
        use ctk_scene::{DrawCmd, TransformTree};
        use layer_ui::{ColorState, Panel, TileStyle, ToolChoice, ToolbarControl};

        struct Probe {
            choice: ToolChoice,
            colors: ColorPair,
        }
        impl Component for Probe {
            type Key = u8;
            type BuildCtx<'a> = CapyTheme;
            type EventCtx<'a> = ();
            type Target = u8;
            type Msg = ();
            fn key(&self) -> u8 { 1 }
            fn build(&mut self, inputs: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, u8, u8>) {
                ToolbarButton {
                    rect: Rect::new(8.0, 8.0, 44.0, 44.0),
                    style: TileStyle::Medium,
                    state: Interaction::default(),
                    key: 1,
                    drawer_source: None,
                }.paint(out, inputs.current_frame(), &self.choice, self.colors, |_, _, _| {});
            }
        }

        let paint = |control: ToolbarControl| -> Vec<DrawCmd> {
            let theme = CapyTheme::light_default();
            let color_state = ColorState::default();
            let colors = ColorPair::new(&color_state, 0.0, layer_core::color::hdr::SdrRendition::default());
            let choice = ToolChoice {
                control,
                label: "Color".into(),
                icon: control.icon(),
                description: String::new(),
                selected: false,
            };
            let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            comps.push(Probe { choice, colors });
            let mut asm = SceneAssembly::new(TransformTree::new(), [100.0, 100.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            comps.build_scene(&theme, [100.0, 100.0], 1.0, &mut asm.splice_target());
            asm.list.commands
        };

        let panel_cmds = paint(ToolbarControl::Panel { panel: Panel::Color });
        assert!(panel_cmds.iter().any(|cmd| matches!(cmd, DrawCmd::Icon { .. })), "Color panel tile paints its symbol");
        assert!(!panel_cmds.iter().any(|cmd| matches!(cmd, DrawCmd::StrokeQuad { .. })), "Color panel tile does not paint ColorPair swatches");

        let control_cmds = paint(ToolbarControl::Color);
        assert!(!control_cmds.iter().any(|cmd| matches!(cmd, DrawCmd::Icon { .. })), "Color control tile paints ColorPair instead of symbol");
        assert!(control_cmds.iter().filter(|cmd| matches!(cmd, DrawCmd::StrokeQuad { .. })).count() >= 2, "Color control paints both color discs");
    }

    #[test]
    fn a_library_keeps_its_name_beside_sets_that_need_more_than_the_rows_there_are() {
        let item = |label: &str| ToolSetItem {
            enabled: true, disabled_reason: None, tooltip: None, label: label.into(), icon: "brush",
            action: layer_ui::UiAction::SelectBrush { id: 1 }, tap_action: None, selected: false, preview: None, changed: false,
        };
        let m = CapyTheme::light_default().metrics;
        with_shared_measurer(|measurer| measurer.fonts().wait_until_ready());
        let names = layer_ui::UiLanguage::ALL.map(|language| (layer_ui::Localizer::shared(language).text(layer_ui::MessageId::BRUSH_LIBRARY_MAIN_NAME), true));
        for (name, whole) in names.into_iter().chain([("Everything from the winter of 2026".into(), false)]) {
            let view = layer_ui::ToolSetView {
                strip: Some(layer_ui::SetStrip { library: Some(std::sync::Arc::clone(&name)) }),
                groups: ["Pencil", "Fur", "Skin and Hair Studies", "Grids", "Lace"].map(item).into(),
                subtools: vec![item("Pencil")], ..Default::default()
            };
            let body = Rect::new(0.0, 0.0, 242.0, 300.0);
            let mounted = ToolSetMounted::new(body, Panel::Brushes, view.presentation(Panel::Brushes, false, None), &m, measure_text_width_shared);
            let mut cells = Vec::new();
            mounted.visit_sets(0.0, false, &m, |part| match part {
                ToolSetPart::Library { cut, rect, .. } => { assert_ne!(cut, whole, "{name}: {rect:?}"); cells.push(rect); }
                ToolSetPart::Choice(choice) if choice.group() => cells.push(choice.rect.unwrap()),
                ToolSetPart::More { rect, .. } => cells.push(rect),
                _ => {}
            });
            let [library, beside, below, more] = cells[..] else { panic!("two rows of two chips: {cells:?}") };
            assert_eq!((library.y, below.y, beside.max_x()), (beside.y, more.y, more.max_x()));
            assert!(library.width >= below.width && beside.width <= more.width && beside.width >= m.icon.md + m.control_height, "only the first row makes room: {cells:?}");
            let narrowest = ToolSetLayout::measure_shared(&view.presentation(Panel::Brushes, false, None), layer_ui::TOOL_PANEL_MIN_WIDTH - 16.0, &m);
            assert_eq!((narrowest.col_widths.len(), narrowest.flow.rows()), (1, 2), "one column before names shrink to a letter");
        }
    }

    #[test]
    fn tool_set_sets_stay_while_brushes_scroll_and_handle_short_narrow_and_many_sets() {
        let m = CapyTheme::light_default().metrics;
        let make_set = |label: &str, selected: bool| ToolSetItem {
            enabled: true, disabled_reason: None, tooltip: None, label: label.into(), icon: "brush",
            action: layer_ui::UiAction::SelectBrush { id: 1 }, tap_action: None, selected, preview: None, changed: false,
        };
        let make_brush = |id: u32| ToolSetItem {
            enabled: true, disabled_reason: None, tooltip: None, label: format!("Brush {id}").into(), icon: "brush",
            action: layer_ui::UiAction::SelectBrush { id }, tap_action: None, selected: id == 1, preview: Some(id), changed: false,
        };
        let view = layer_ui::ToolSetView {
            strip: Some(layer_ui::SetStrip { library: Some("Capy Library".into()) }),
            groups: ["Pencil", "Charcoal", "Pastel", "Ink", "Marker", "Paint"].iter().enumerate().map(|(i, l)| make_set(l, i == 0)).collect(),
            subtools: (1..=8).map(make_brush).collect(),
            ..Default::default()
        };
        let measure = |text: &str, _: TypeStyle| text.chars().count() as f32 * 7.0;
        let parts_of = |mounted: &ToolSetMounted<'_>| {
            let (mut lib, mut sets, mut more, mut divider) = (false, Vec::new(), None, None);
            mounted.visit_sets(0.0, false, &m, |part| match part {
                ToolSetPart::Library { .. } => lib = true,
                ToolSetPart::Choice(c) => sets.push((c.index, c.rect.unwrap(), c.has_node)),
                ToolSetPart::More { hidden, .. } => more = Some(hidden),
                ToolSetPart::Divider { line, grip } => divider = Some((line, grip)),
            });
            (lib, sets, more, divider)
        };

        let tall = ToolSetMounted::new(Rect::new(0.0, 0.0, 242.0, 199.0), Panel::Brushes, view.presentation(Panel::Brushes, false, None), &m, measure);
        assert!(tall.sets_stay);
        let (lib, sets, more, divider) = parts_of(&tall);
        let (line, grip) = divider.unwrap();
        assert!(lib && sets.len() == 2 && more == Some(4) && grip.is_some());
        assert_eq!(tall.viewport.unwrap().y, line.max_y());
        let last_brush = tall.subtool_rect(7).unwrap();
        let expected_h = last_brush.max_y() - tall.viewport.unwrap().y + m.spacing.panel_inset;
        assert!((tall.content_height() - expected_h).abs() < 0.01, "pinned sets must not inflate brush scroll height");

        let mid = ToolSetMounted::new(Rect::new(0.0, 0.0, 242.0, 175.0), Panel::Brushes, view.presentation(Panel::Brushes, false, None), &m, measure);
        assert!(mid.sets_stay);
        let (lib, sets, more, _) = parts_of(&mid);
        assert!(!lib && sets.len() == 1 && more == Some(5), "auto drops to one row and drops library when only two cells fit");
        let mid_moved = ToolSetMounted::new(Rect::new(0.0, 0.0, 242.0, 175.0), Panel::Brushes, view.presentation(Panel::Brushes, false, Some(2)), &m, measure);
        assert!(mid_moved.sets_stay);
        let (lib, sets, _, _) = parts_of(&mid_moved);
        assert!(lib && sets.len() == 2, "a saved row choice of 2 stays while one brush fits");

        let short = ToolSetMounted::new(Rect::new(0.0, 0.0, 242.0, 100.0), Panel::Brushes, view.presentation(Panel::Brushes, false, None), &m, measure);
        assert!(!short.sets_stay && short.viewport == Some(Rect::new(0.0, 0.0, 242.0, 100.0)));

        let narrow = ToolSetMounted::new(Rect::new(0.0, 0.0, 120.0, 220.0), Panel::Brushes, view.presentation(Panel::Brushes, false, None), &m, measure);
        assert!(narrow.sets_stay);
        let (lib, sets, more, _) = parts_of(&narrow);
        assert!(!lib && sets.len() == 1 && more == Some(5), "120 px keeps active set and N more");

        let many = layer_ui::ToolSetView {
            strip: Some(layer_ui::SetStrip { library: Some("Capy Library".into()) }),
            groups: (0..300).map(|i| make_set(&format!("Set {i}"), i == 250)).collect(),
            subtools: (1..=4).map(make_brush).collect(),
            ..Default::default()
        };
        let mounted_many = ToolSetMounted::new(Rect::new(0.0, 0.0, 242.0, 240.0), Panel::Brushes, many.presentation(Panel::Brushes, false, None), &m, measure);
        let (_, sets, more, _) = parts_of(&mounted_many);
        assert!(sets.iter().any(|&(index, _, has_node)| index == 250 && has_node), "promoted set past 128 gets a node");
        assert!(more.is_some());

        let absurd = ToolSetLayout::measure_shared(&view.presentation(Panel::Brushes, false, Some(255)), 226.0, &m);
        let all = ToolSetLayout::measure_shared(&view.presentation(Panel::Brushes, false, Some(20)), 226.0, &m);
        assert_eq!(absurd.flow, all.flow, "untrusted saved row count caps to all rows");
        let zero = ToolSetLayout::measure_shared(&view.presentation(Panel::Brushes, false, Some(0)), 226.0, &m);
        assert_eq!(zero.flow.rows(), 1);

        let lone = layer_ui::ToolSetView { strip: Some(layer_ui::SetStrip { library: None }), groups: Vec::new(), subtools: vec![make_brush(1)], ..Default::default() };
        let mounted_lone = ToolSetMounted::new(Rect::new(0.0, 0.0, 242.0, 240.0), Panel::Brushes, lone.presentation(Panel::Brushes, false, None), &m, measure);
        assert!(!mounted_lone.sets_stay && mounted_lone.viewport == Some(Rect::new(0.0, 0.0, 242.0, 240.0)));
    }
}
