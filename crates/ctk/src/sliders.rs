use ctk_scene::{Color, Radii, Rect, ScrollId, ShapeKind, TextAlign, TransformId};

use crate::style::{ColorTokens, SliderStyle, WidgetStyle};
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
            .icon("pan-down-symbolic", colors.secondary_text, None)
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
