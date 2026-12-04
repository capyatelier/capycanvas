use ctk_scene::{ClipId, Color, EffectId, Radii, Rect, ScrollId, ShapeKind, TextAlign, TransformId};

use crate::layout::fit_strip;
use crate::retained::SubtreeBuilder;
use crate::style::{ColorTokens, IconRole, SliderStyle, Tokens, WidgetStyle};
use crate::tree::{PaintCtx, Widget};

pub(crate) const TEXT_WEIGHT: f32 = 400.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScrollAreaKey(pub u64);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollBinding {
    pub scroll_id: ScrollId,
    pub transform_id: TransformId,
    pub viewport_rect: Rect,
    pub max_scroll_y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LabeledSliderLayout {
    pub label_rect: Rect,
    pub readout_rect: Rect,
    pub track_rect: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuButtonLayout {
    pub icon_rect: Option<Rect>,
    pub text_rect: Rect,
    pub chevron_rect: Rect,
}

pub fn slider_thumb_offset(track: Rect, vertical: bool, fill: f32) -> [f32; 2] {
    let clamped = fill.clamp(0.0, 1.0);
    if vertical {
        [0.0, -track.height * clamped]
    } else {
        [track.width * clamped, 0.0]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LabeledSlider<'a> {
    pub colors: &'a ColorTokens,
    pub style: &'a SliderStyle,
    pub label: &'a str,
    pub readout: &'a str,
    pub fill: f32,
    pub rect: Rect,
    pub thumb_transform: TransformId,
}

impl LabeledSlider<'_> {
    pub fn layout(rect: Rect, style: &SliderStyle) -> LabeledSliderLayout {
        let label_h = style.label_height.min(rect.height * 0.48);
        let readout_w = (rect.width * 0.42).clamp(style.readout_min_width, style.readout_max_width);
        let label_w = (rect.width - readout_w - 6.0).max(12.0);
        let track_h = style.track_height;
        let thumb_d = style.thumb_diameter;
        let track_y = rect.y + label_h + ((rect.height - label_h - track_h) * 0.5).max(3.0);
        LabeledSliderLayout {
            label_rect: Rect::new(rect.x, rect.y, label_w, label_h),
            readout_rect: Rect::new(rect.max_x() - readout_w, rect.y, readout_w, label_h),
            track_rect: Rect::new(rect.x + thumb_d * 0.5, track_y, (rect.width - thumb_d).max(8.0), track_h),
        }
    }

    pub fn geometry(&self) -> LabeledSliderLayout {
        Self::layout(self.rect, self.style)
    }
}

impl Widget for LabeledSlider<'_> {
    fn paint(&mut self, ctx: &mut PaintCtx<'_>) {
        let (colors, style) = (self.colors, self.style);
        let layout = self.geometry();
        ctx.declare(layout.label_rect)
            .text(self.label, style.label_font_size, TEXT_WEIGHT, colors.text, TextAlign::Start)
            .max_lines(Some(1))
            .finish();
        let readout_color = colors.secondary_text;
        ctx.declare(layout.readout_rect)
            .text(self.readout, style.readout_font_size, TEXT_WEIGHT, readout_color, TextAlign::End)
            .max_lines(Some(1))
            .finish();
        let track = layout.track_rect;
        let track_radii = Radii::uniform(track.height * 0.5);
        ctx.declare(track)
            .radii(track_radii)
            .fill(colors.control_fill)
            .border(colors.border, style.border_thin)
            .finish();
        let filled_w = (track.width * self.fill.clamp(0.0, 1.0)).clamp(0.0, track.width);
        if filled_w >= 1.5 {
            ctx.declare(Rect::new(track.x, track.y, filled_w, track.height))
                .radii(track_radii)
                .fill(colors.accent)
                .finish();
        }
        let thumb_d = style.thumb_diameter;
        let thumb_cy = track.y + track.height * 0.5;
        let thumb = Rect::new(track.x - thumb_d * 0.5, thumb_cy - thumb_d * 0.5, thumb_d, thumb_d);
        paint_thumb(ctx, self.thumb_transform, thumb, colors, style.thumb_border_width);
    }
}

fn paint_thumb(
    ctx: &mut PaintCtx<'_>,
    transform: TransformId,
    thumb: Rect,
    colors: &ColorTokens,
    border: f32,
) {
    ctx.with_transform(transform, |ctx| {
        ctx.declare(thumb)
            .shape(ShapeKind::Circle)
            .radii(Radii::uniform(thumb.width * 0.5))
            .fill(colors.accent_fg)
            .border(colors.accent, border)
            .finish();
    });
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompactSlider<'a> {
    pub colors: &'a ColorTokens,
    pub style: &'a SliderStyle,
    pub readout: &'a str,
    pub fill: f32,
    pub enabled: bool,
    pub rect: Rect,
    pub thumb_transform: TransformId,
}

impl CompactSlider<'_> {
    pub fn text_rect(&self) -> Rect {
        let (style, rect) = (self.style, self.rect);
        Rect::new(
            rect.x + style.text_inset_x,
            rect.y + (rect.height - style.compact_text_height) * 0.5,
            (rect.width - style.text_inset_x * 2.0).max(8.0),
            style.compact_text_height,
        )
    }
}

impl Widget for CompactSlider<'_> {
    fn paint(&mut self, ctx: &mut PaintCtx<'_>) {
        let (colors, style, rect) = (self.colors, self.style, self.rect);
        let radii = Radii::uniform(style.control_radius.min(rect.height * 0.5));
        let fill_color = if self.enabled {
            colors.control_fill
        } else {
            colors.control_fill.with_alpha(0.35)
        };
        ctx.declare(rect)
            .radii(radii)
            .fill(fill_color)
            .border(colors.border, style.border_width)
            .finish();
        let (thumb_transform, enabled) = (self.thumb_transform, self.enabled);
        ctx.with_clip(rect, radii, |ctx| {
            if rect.width * self.fill.clamp(0.0, 1.0) >= 2.0 || enabled {
                ctx.with_transform(thumb_transform, |ctx| {
                    ctx.declare(Rect::new(rect.x - rect.width, rect.y, rect.width, rect.height))
                        .radii(radii)
                        .fill(colors.accent.with_alpha(if enabled { 0.35 } else { 0.15 }))
                        .finish();
                });
            }
        });
        let text_color = if enabled { colors.text.0 } else { colors.secondary_text.0 };
        ctx.declare(self.text_rect())
            .text(self.readout, style.compact_font_size, TEXT_WEIGHT, Color(text_color), TextAlign::Center)
            .max_lines(Some(1))
            .finish();
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AxisSlider<'a> {
    pub colors: &'a ColorTokens,
    pub style: &'a SliderStyle,
    pub readout: &'a str,
    pub fill: f32,
    pub vertical: bool,
    pub rect: Rect,
    pub radius: f32,
    pub thumb_transform: TransformId,
}

impl AxisSlider<'_> {
    fn readout_rect(&self) -> Rect {
        let (style, rect) = (self.style, self.rect);
        if self.vertical {
            let readout_h = 18.0_f32.min(rect.height * 0.25);
            Rect::new(rect.x + 2.0, rect.y + 3.0, (rect.width - 4.0).max(8.0), readout_h)
        } else {
            Rect::new(
                rect.x + style.text_inset_x,
                rect.y + (rect.height - style.compact_text_height) * 0.5,
                (rect.width * 0.32).clamp(32.0, 56.0),
                style.compact_text_height,
            )
        }
    }

    pub fn layout_track(rect: Rect, vertical: bool, style: &SliderStyle) -> Rect {
        let track = style.track_height;
        if vertical {
            let track_top = rect.y + 18.0_f32.min(rect.height * 0.25) + 6.0;
            let track_h = (rect.max_y() - track_top - 8.0).max(12.0);
            Rect::new(rect.x + (rect.width - track) * 0.5, track_top, track, track_h)
        } else {
            let track_x = rect.x + (rect.width * 0.32).clamp(32.0, 56.0) + 10.0;
            let track_w = (rect.max_x() - track_x - 10.0).max(16.0);
            Rect::new(track_x, rect.y + (rect.height - track) * 0.5, track_w, track)
        }
    }

    pub fn track_rect(&self) -> Rect {
        Self::layout_track(self.rect, self.vertical, self.style)
    }
}

impl Widget for AxisSlider<'_> {
    fn paint(&mut self, ctx: &mut PaintCtx<'_>) {
        let (colors, style, rect) = (self.colors, self.style, self.rect);
        let fill = self.fill.clamp(0.0, 1.0);
        ctx.declare(rect)
            .radii(Radii::uniform(self.radius.min(rect.width.min(rect.height) * 0.5)))
            .fill(colors.control_fill)
            .border(colors.border, style.border_width)
            .finish();
        let (font_size, align) = if self.vertical {
            (style.toolbar_vertical_font_size, TextAlign::Center)
        } else {
            (style.toolbar_horizontal_font_size, TextAlign::Start)
        };
        ctx.declare(self.readout_rect())
            .text(self.readout, font_size, TEXT_WEIGHT, colors.text, align)
            .max_lines(Some(1))
            .finish();
        let tr = self.track_rect();
        let track_radii = Radii::uniform(style.track_height * 0.5);
        ctx.declare(tr).radii(track_radii).fill(colors.border.with_alpha(0.55)).finish();
        let thumb_d = style.toolbar_thumb_diameter;
        let (filled, thumb) = if self.vertical {
            let filled_h = (tr.height * fill).clamp(0.0, tr.height);
            (
                (filled_h >= 1.5).then(|| Rect::new(tr.x, tr.max_y() - filled_h, tr.width, filled_h)),
                Rect::new(
                    tr.x + tr.width * 0.5 - thumb_d * 0.5,
                    tr.max_y() - thumb_d * 0.5,
                    thumb_d,
                    thumb_d,
                ),
            )
        } else {
            let filled_w = (tr.width * fill).clamp(0.0, tr.width);
            (
                (filled_w >= 1.5).then(|| Rect::new(tr.x, tr.y, filled_w, tr.height)),
                Rect::new(tr.x - thumb_d * 0.5, tr.y + tr.height * 0.5 - thumb_d * 0.5, thumb_d, thumb_d),
            )
        };
        if let Some(filled) = filled {
            ctx.declare(filled).radii(track_radii).fill(colors.accent).finish();
        }
        paint_thumb(ctx, self.thumb_transform, thumb, colors, style.thumb_border_width);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Separator<'a> {
    pub colors: &'a ColorTokens,
    pub rect: Rect,
}

impl Widget for Separator<'_> {
    fn paint(&mut self, ctx: &mut PaintCtx<'_>) {
        ctx.declare(self.rect).fill(self.colors.border).finish();
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuButton<'a> {
    pub colors: &'a ColorTokens,
    pub style: &'a WidgetStyle,
    pub rect: Rect,
    pub icon: Option<&'static str>,
    pub label: &'a str,
}

impl MenuButton<'_> {
    pub fn geometry(&self) -> MenuButtonLayout {
        let (style, rect) = (self.style, self.rect);
        let icon_rect = self.icon.map(|_| {
            Rect::new(
                rect.x + 6.0,
                rect.y + (rect.height - style.icon_size_sm) * 0.5,
                style.icon_size_sm,
                style.icon_size_sm,
            )
        });
        let text_x = icon_rect.map_or(rect.x + 8.0, |ir| ir.max_x() + 5.0);
        let chevron_rect = Rect::new(
            rect.max_x() - 18.0,
            rect.y + (rect.height - style.icon_size_chevron) * 0.5,
            style.icon_size_chevron,
            style.icon_size_chevron,
        );
        let text_rect = Rect::new(
            text_x,
            rect.y + (rect.height - style.line_height_lg) * 0.5,
            (chevron_rect.x - text_x - 4.0).max(8.0),
            style.line_height_lg,
        );
        MenuButtonLayout { icon_rect, text_rect, chevron_rect }
    }
}

impl Widget for MenuButton<'_> {
    fn paint(&mut self, ctx: &mut PaintCtx<'_>) {
        let (colors, style) = (self.colors, self.style);
        let layout = self.geometry();
        ctx.declare(self.rect)
            .radii(Radii::uniform(style.control_radius))
            .fill(colors.control_fill)
            .border(colors.border, style.border_thin)
            .finish();
        if let (Some(name), Some(icon_rect)) = (self.icon, layout.icon_rect) {
            ctx.declare(icon_rect).icon(name, colors.text, None).finish();
        }
        ctx.declare(layout.text_rect)
            .text(self.label, style.font_body, TEXT_WEIGHT, colors.text, TextAlign::Start)
            .max_lines(Some(1))
            .finish();
        ctx.declare(layout.chevron_rect)
            .icon(style.dropdown_icon, colors.secondary_text, None)
            .finish();
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToggleSwitch<'a> {
    pub colors: &'a ColorTokens,
    pub style: &'a WidgetStyle,
    pub rect: Rect,
    pub on: bool,
}

impl Widget for ToggleSwitch<'_> {
    fn paint(&mut self, ctx: &mut PaintCtx<'_>) {
        let (colors, rect) = (self.colors, self.rect);
        ctx.declare(rect)
            .shape(ShapeKind::Circle)
            .radii(Radii::uniform(rect.height * 0.5))
            .fill(Color(if self.on { colors.accent.0 } else { colors.control_fill.0 }))
            .border(colors.border, self.style.border_width)
            .finish();
        let knob = self.style.toggle_knob_diameter.min(rect.height - 4.0).max(6.0);
        let inset = (rect.height - knob) * 0.5;
        let knob_x = if self.on { rect.max_x() - knob - inset } else { rect.x + inset };
        ctx.declare(Rect::new(knob_x, rect.y + inset, knob, knob))
            .shape(ShapeKind::Circle)
            .radii(Radii::uniform(knob * 0.5))
            .fill(colors.accent_fg)
            .finish();
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GripDots {
    pub rect: Rect,
    pub horizontal: bool,
    pub color: Color,
    pub radius: f32,
    pub spacing: f32,
}

impl GripDots {
    pub const fn new(rect: Rect, horizontal: bool, color: Color, radius: f32, spacing: f32) -> Self {
        Self { rect, horizontal, color, radius, spacing }
    }
}

impl Widget for GripDots {
    fn paint(&mut self, ctx: &mut PaintCtx<'_>) {
        let (cx, cy, r) = (self.rect.x + self.rect.width * 0.5, self.rect.y + self.rect.height * 0.5, self.radius);
        for i in -1..=1 {
            let off = i as f32 * self.spacing;
            let (dx, dy) = if self.horizontal { (off, 0.0) } else { (0.0, off) };
            ctx.declare(Rect::new(cx + dx - r, cy + dy - r, r * 2.0, r * 2.0))
                .shape(ShapeKind::Circle).radii(Radii::uniform(r)).fill(self.color).finish();
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn emit_centered_icon<T, O>(
    rect: Rect, icon: &'static str, preferred: f32, inset: f32, min_size: f32,
    tint: Color, effect: EffectId, out: &mut SubtreeBuilder<T, O>,
) {
    let sz = preferred.min(rect.width - inset).max(min_size);
    out.push_icon(
        Rect::new(rect.x + (rect.width - sz) * 0.5, rect.y + (rect.height - sz) * 0.5, sz, sz),
        icon, tint.0, TransformId::ROOT, None, effect,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn emit_centered_text<T, O>(
    rect: Rect, pad_x: f32, text: &str, font_size: f32, line_height: f32, weight: f32,
    color: Color, effect: EffectId, out: &mut SubtreeBuilder<T, O>,
) {
    let tr = Rect::new(rect.x + pad_x, rect.y + (rect.height - line_height) * 0.5, (rect.width - pad_x * 2.0).max(8.0), line_height);
    out.push_text(text, tr, font_size, color.0, weight, TextAlign::Center, TransformId::ROOT, None, effect);
}

#[allow(clippy::too_many_arguments)]
pub fn emit_menu_bar<T, O, S: AsRef<str>>(
    rect: Rect, compact: bool, compact_icon_size: f32, pad: f32, gap: f32,
    labels: &[S], raw_widths: &[f32], tokens: &Tokens, effect: EffectId, emit_hits: bool,
    out: &mut SubtreeBuilder<T, O>, mut make_compact_hit: impl FnMut() -> T, mut make_item_hit: impl FnMut(usize) -> T,
) {
    if compact {
        emit_centered_icon(rect, tokens.icons.name(IconRole::Menu), compact_icon_size, tokens.spacing.lg, tokens.icon.chevron, tokens.color.text, effect, out);
        if emit_hits { out.hits.push(rect, true, None, make_compact_hit()); }
        return;
    }
    let ty = tokens.typography.label;
    fit_strip(rect, pad, gap, 16.0, raw_widths.iter().copied(), |idx, item_r| {
        let tr = Rect::new(item_r.x, item_r.y + (item_r.height - ty.line_height) * 0.5, item_r.width, ty.line_height);
        out.push_text(labels[idx].as_ref(), tr, ty.size, tokens.color.text.0, ty.weight, TextAlign::Center, TransformId::ROOT, None, effect);
        if emit_hits { out.hits.push(item_r, true, None, make_item_hit(idx)); }
    });
}

#[allow(clippy::too_many_arguments)]
pub fn emit_pill_strip<T, O, S: AsRef<str>>(
    rect: Rect, pad: f32, gap: f32, count: usize, active_idx: Option<usize>,
    mut item_width: impl FnMut(usize) -> f32, mut item_label: impl FnMut(usize) -> S,
    tokens: &Tokens, effect: EffectId, emit_hits: bool,
    out: &mut SubtreeBuilder<T, O>, mut make_hit: impl FnMut(usize) -> T,
) {
    let pill_h = (rect.height - 6.0).max(16.0);
    let pill_y = rect.y + (rect.height - pill_h) * 0.5;
    let ty = tokens.typography.label;
    let mut sum = 0.0_f32;
    for idx in 0..count { sum += item_width(idx); }
    let avail = (rect.width - pad * 2.0 - gap * count.saturating_sub(1) as f32).max(24.0);
    let scale = (avail / sum.max(1.0)).min(1.0);
    let mut x = rect.x + pad;
    for idx in 0..count {
        let w = (item_width(idx) * scale).max(16.0);
        let item_r = Rect::new(x, pill_y, w, pill_h);
        if active_idx == Some(idx) {
            out.push_quad(item_r, Radii::uniform(pill_h * 0.5), ShapeKind::Squircle, tokens.color.accent.with_alpha(0.22).0, tokens.color.border.0, 0.0, TransformId::ROOT, None, effect);
        }
        emit_centered_text(Rect::new(x, rect.y, w, rect.height), 4.0, item_label(idx).as_ref(), ty.size, ty.line_height, ty.weight, tokens.color.text, effect, out);
        if emit_hits { out.hits.push(item_r, true, None, make_hit(idx)); }
        x += w + gap;
    }
}

#[allow(clippy::too_many_arguments)]
pub fn emit_document_tab_bar<T, O>(
    rect: Rect, title: &str, tab_count: usize, tokens: &Tokens, effect: EffectId, emit_hits: bool,
    out: &mut SubtreeBuilder<T, O>, mut make_hit: impl FnMut(usize) -> T,
) {
    emit_centered_text(rect, 12.0, title, tokens.typography.header.size, tokens.typography.label.line_height, tokens.typography.label.weight, tokens.color.text, effect, out);
    if emit_hits && tab_count > 0 {
        let tab_w = (rect.width / tab_count as f32).max(1.0);
        for idx in 0..tab_count {
            let tx = rect.x + idx as f32 * tab_w;
            let w = if idx + 1 == tab_count { (rect.max_x() - tx).max(1.0) } else { tab_w };
            out.hits.push(Rect::new(tx, rect.y, w, rect.height), true, None, make_hit(idx));
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn emit_equal_tab_strip<T, O, S: AsRef<str>>(
    rect: Rect, top_radii: Radii, min_tab_w: f32, pad_x: f32, count: usize, active_idx: Option<usize>,
    mut label: impl FnMut(usize) -> S, tokens: &Tokens, tx: TransformId, clip: Option<ClipId>,
    effect: EffectId, out: &mut SubtreeBuilder<T, O>,
) {
    out.push_quad(rect, top_radii, ShapeKind::Squircle, tokens.color.surface_strip.0, [0.0; 4], 0.0, tx, clip, effect);
    let tab_w = (rect.width / count.max(1) as f32).max(min_tab_w);
    let lh = tokens.typography.header.line_height;
    for idx in 0..count {
        let tr = Rect::new(rect.x + idx as f32 * tab_w, rect.y, tab_w, rect.height);
        let active = active_idx == Some(idx);
        if active {
            out.push_quad(tr, top_radii, ShapeKind::Squircle, tokens.color.surface.0, [0.0; 4], 0.0, tx, clip, effect);
        }
        let (color, weight) = if active {
            (tokens.color.text.0, tokens.typography.title.weight)
        } else {
            (tokens.color.secondary_text.0, tokens.typography.body.weight)
        };
        out.push_text(
            label(idx).as_ref(),
            Rect::new(tr.x + pad_x, tr.y + (rect.height - lh) * 0.5, (tr.width - pad_x * 2.0).max(8.0), lh),
            tokens.typography.label.size, color, weight, TextAlign::Start, tx, clip, effect,
        );
    }
}

pub struct DockTabItem<S> {
    pub natural_w: f32,
    pub label: S,
    pub icon: &'static str,
    pub active: bool,
    pub show_icon: bool,
    pub show_name: bool,
    pub preview_dx: f32,
    pub dragged_x_w: Option<(f32, f32)>,
}

#[allow(clippy::too_many_arguments)]
pub fn emit_dock_tab_bar<T, O, S: AsRef<str>>(
    rect: Rect, radii: Radii, grip_min_w: f32, min_tab_w: f32, min_text_w: f32, pad_x: f32, icon_gap: f32,
    grip_dot_alpha: f32, grip_dot_radius: f32, grip_dot_spacing: f32,
    items: &[DockTabItem<S>], tokens: &Tokens, tx: TransformId, clip: Option<ClipId>,
    effect: EffectId, interactive: bool, out: &mut SubtreeBuilder<T, O>,
    mut make_tab_hit: impl FnMut(usize) -> T, mut make_grip_hit: impl FnMut() -> T,
) -> (Rect, Vec<Rect>) {
    let colors = &tokens.color;
    out.push_quad(rect, Radii::new(radii.0[0], radii.0[1], 0.0, 0.0), ShapeKind::Squircle, colors.surface_strip.0, [0.0; 4], 0.0, tx, clip, effect);
    let avail_tabs_w = (rect.width - grip_min_w).max(32.0);
    let total_w: f32 = items.iter().map(|i| i.natural_w).sum();
    let scale_w = if total_w > avail_tabs_w && total_w > 0.0 { avail_tabs_w / total_w } else { 1.0 };
    let mut tab_rects = Vec::with_capacity(items.len());
    let mut x = rect.x;
    for (idx, item) in items.iter().enumerate() {
        let w = (item.natural_w * scale_w).max(min_tab_w);
        let base_r = Rect::new(x, rect.y, w, rect.height);
        tab_rects.push(base_r);
        let draw_r = match item.dragged_x_w {
            Some((dx, dw)) => Rect::new(dx, rect.y, dw, rect.height),
            None => base_r.translate(item.preview_dx, 0.0),
        };
        let show_name = item.show_name && draw_r.width >= min_text_w;
        if item.active {
            let tl = if idx == 0 { radii.0[0] } else { tokens.radius.tab };
            out.push_quad(draw_r, Radii::new(tl, tokens.radius.tab, 0.0, 0.0), ShapeKind::Squircle, colors.surface.0, [0.0; 4], 0.0, tx, clip, effect);
        }
        let mut cx = draw_r.x + pad_x;
        let fg = if item.active { colors.text.0 } else { colors.secondary_text.0 };
        if item.show_icon {
            let icon_sz = tokens.icon.sm;
            let ix = if show_name { cx } else { draw_r.x + (draw_r.width - icon_sz) * 0.5 };
            out.push_icon(Rect::new(ix, draw_r.y + (draw_r.height - icon_sz) * 0.5, icon_sz, icon_sz), item.icon, fg, tx, clip, effect);
            cx += icon_sz + icon_gap;
        }
        if show_name {
            let tw = (draw_r.max_x() - cx - tokens.spacing.md).max(8.0);
            let lh = tokens.typography.body.line_height;
            let weight = if item.active { tokens.typography.title.weight } else { tokens.typography.body.weight };
            out.push_text(item.label.as_ref(), Rect::new(cx, draw_r.y + (draw_r.height - lh) * 0.5, tw, lh), tokens.typography.label.size, fg, weight, TextAlign::Start, tx, clip, effect);
        }
        if interactive { out.hits.push(base_r, true, None, make_tab_hit(idx)); }
        x += w;
    }
    let grip_x = x.min(rect.max_x() - grip_min_w);
    let grip_r = Rect::new(grip_x, rect.y, (rect.max_x() - grip_x).max(grip_min_w), rect.height);
    let mut dots = GripDots::new(
        Rect::new(grip_r.max_x() - 22.0, grip_r.y, 18.0, grip_r.height),
        false, colors.secondary_text.with_alpha(grip_dot_alpha), grip_dot_radius, grip_dot_spacing,
    );
    crate::tree::paint_widget(&mut dots, crate::Interaction::NONE, &mut out.list, &mut out.clips, tx, clip, effect);
    if interactive { out.hits.push(grip_r, true, None, make_grip_hit()); }
    (grip_r, tab_rects)
}

pub fn connected_radii(radius: f32, square_corners: [bool; 4]) -> Radii {
    let mut r = [radius; 4];
    for (slot, sq) in r.iter_mut().zip(square_corners) {
        if sq { *slot = 0.0; }
    }
    Radii(r)
}

#[allow(clippy::too_many_arguments)]
pub fn emit_sheet_column<T, O, S: AsRef<str>>(
    col_bounds: Rect, pad: f32, title_gap: f32, count: usize,
    mut title: impl FnMut(usize) -> S, tokens: &Tokens, tx: TransformId, clip: Option<ClipId>,
    effect: EffectId, out: &mut SubtreeBuilder<T, O>, mut on_body: impl FnMut(usize, Rect, &mut SubtreeBuilder<T, O>),
) {
    let per_h = (col_bounds.height / count.max(1) as f32).max(24.0);
    for idx in 0..count {
        let py = col_bounds.y + idx as f32 * per_h;
        out.push_text(
            title(idx).as_ref(),
            Rect::new(col_bounds.x + pad, py, (col_bounds.width - pad * 2.0).max(8.0), tokens.typography.header.line_height),
            tokens.typography.header.size, tokens.color.text.0, tokens.typography.title.weight, TextAlign::Start, tx, clip, effect,
        );
        let body = Rect::new(col_bounds.x, py + title_gap, col_bounds.width, (per_h - title_gap - tokens.spacing.xs).max(0.0));
        if body.width >= 4.0 && body.height >= 4.0 {
            on_body(idx, body, out);
        }
    }
}
