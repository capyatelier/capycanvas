use ctk_scene::{Radii, Rect, TextAlign, TextTruncate, TransformId};

use crate::interaction::Interaction;
use crate::paint::PaintCtx;
use crate::style::{SliderCatalog, SliderStyle};

const READOUT_MIN_W: f32 = 36.0;
const READOUT_MAX_W: f32 = 80.0;
const LABEL_GAP: f32 = 6.0;
const MIN_FILL_PX: f32 = 1.5;
const GTK_ROW_MIN_W: f32 = 156.0;
const GTK_TRACK_LEFT_INSET: f32 = 36.0;
const GTK_TRACK_RIGHT_INSET: f32 = 76.0;
const GTK_READOUT_GAP: f32 = 4.0;
const GTK_READOUT_PAD_X: f32 = 6.0;
const V_READOUT_MAX_H: f32 = 18.0;
const V_READOUT_PAD_X: f32 = 2.0;
const V_READOUT_PAD_Y: f32 = 3.0;
const V_TRACK_GAP: f32 = 6.0;
const V_TRACK_BOTTOM_PAD: f32 = 8.0;
const H_READOUT_FRAC: f32 = 0.32;
const H_READOUT_MIN_W: f32 = 32.0;
const H_READOUT_MAX_W: f32 = 56.0;
const H_TRACK_GAP: f32 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliderRowSlots {
    pub label: f32,
    pub band: f32,
    pub overlap: f32,
}

impl SliderRowSlots {
    pub const GTK: Self = Self { label: 26.0, band: 16.0, overlap: 6.0 };

    pub const fn row_height(self) -> f32 {
        self.label + self.band - self.overlap
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LabeledSliderLayout {
    pub label_rect: Rect,
    pub readout_rect: Rect,
    pub track_rect: Rect,
}

impl LabeledSliderLayout {
    pub fn row_track_hit(self, row: Rect, slots: SliderRowSlots) -> Rect {
        let h = slots.band.min(row.height);
        Rect::new(self.track_rect.x, row.max_y() - h, self.track_rect.width, h).intersect(row)
    }

    pub fn row(rect: Rect, slots: SliderRowSlots, label_line_height: f32, track_h: f32, readout_width: Option<f32>) -> Self {
        let header_h = slots.label.min(rect.height);
        let wide = rect.width >= GTK_ROW_MIN_W;
        let readout_col = if wide {
            GTK_TRACK_RIGHT_INSET
        } else {
            (rect.width * 0.42).clamp(READOUT_MIN_W.min(rect.width * 0.5), GTK_TRACK_RIGHT_INSET)
        };
        let track_left = if wide { GTK_TRACK_LEFT_INSET } else { 0.0 };
        let readout_w = readout_width.unwrap_or_else(|| (readout_col - GTK_READOUT_GAP).max(READOUT_MIN_W.min(readout_col)));
        let label_h = label_line_height.min(header_h);
        let label_w = (rect.width - readout_col - LABEL_GAP).max(12.0);
        let band_h = slots.band.min(rect.height);
        let track_y = rect.max_y() - band_h + (band_h - track_h) * 0.5;
        Self {
            label_rect: Rect::new(rect.x, rect.y + (header_h - label_h) * 0.5, label_w, label_h),
            readout_rect: Rect::new(
                rect.max_x() - readout_w,
                rect.max_y() - header_h,
                readout_w,
                header_h,
            ),
            track_rect: Rect::new(
                rect.x + track_left,
                track_y,
                (rect.width - track_left - readout_col).max(12.0),
                track_h,
            ),
        }
    }
}

pub fn slider_thumb_offset(track: Rect, vertical: bool, fill: f32) -> [f32; 2] {
    let clamped = fill.clamp(0.0, 1.0);
    if vertical { [0.0, -track.height * clamped] } else { [track.width * clamped, 0.0] }
}

fn paint_thumb<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    transform: TransformId,
    thumb: Rect,
    style: &SliderStyle,
) {
    ctx.with_transform(transform, |ctx| {
        ctx.declare(thumb)
            .circle()
            .fill(style.thumb_fill)
            .border(style.thumb_border)
            .finish();
    });
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LabeledSlider<'a, C> {
    pub class: C,
    pub label: &'a str,
    pub readout: &'a str,
    pub fill: f32,
    pub rect: Rect,
    pub thumb_transform: TransformId,
    pub state: Interaction,
}

impl<C: Copy> LabeledSlider<'_, C> {
    pub fn layout(rect: Rect, style: &SliderStyle) -> LabeledSliderLayout {
        let (track_h, thumb_d) = (style.track_height, style.thumb_diameter);
        if thumb_d == 0.0 {
            return LabeledSliderLayout::row(rect, SliderRowSlots::GTK, style.label_text.line_height, track_h, None);
        }
        let label_h = style.label_text.line_height.min(rect.height * 0.48);
        let readout_w = (rect.width * 0.42).clamp(READOUT_MIN_W, READOUT_MAX_W);
        let label_w = (rect.width - readout_w - LABEL_GAP).max(12.0);
        let track_y = rect.y + label_h + ((rect.height - label_h - track_h) * 0.5).max(3.0);
        LabeledSliderLayout {
            label_rect: Rect::new(rect.x, rect.y, label_w, label_h),
            readout_rect: Rect::new(rect.max_x() - readout_w, rect.y, readout_w, label_h),
            track_rect: Rect::new(
                rect.x + thumb_d * 0.5,
                track_y,
                (rect.width - thumb_d).max(8.0),
                track_h,
            ),
        }
    }

    pub fn paint<T, O, Th: SliderCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
    ) -> LabeledSliderLayout {
        let style = theme.slider_style(self.class, ctx.tone, self.state);
        let layout = Self::layout(self.rect, &style);
        self.paint_layout(ctx, layout, &style);
        layout
    }

    pub fn paint_layout<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, layout: LabeledSliderLayout, style: &SliderStyle) {
        ctx.declare(layout.label_rect)
            .text(self.label, style.label_text, style.label_color, TextAlign::Start)
            .text_truncate(TextTruncate::Ellipsis)
            .max_lines(Some(1))
            .finish();
        if style.thumb_diameter == 0.0 {
            if style.bg_fill.0[3] > 0.0 || style.bg_border.width > 0.0 {
                ctx.declare(layout.readout_rect)
                    .radii(Radii::uniform(style.control_radius))
                    .fill(style.bg_fill)
                    .border(style.bg_border)
                    .finish();
            }
            let rh = style.readout_text.line_height.min(layout.readout_rect.height);
            let text_r = Rect::new(
                layout.readout_rect.x + GTK_READOUT_PAD_X,
                layout.readout_rect.y + (layout.readout_rect.height - rh) * 0.5,
                (layout.readout_rect.width - GTK_READOUT_PAD_X * 2.0).max(4.0),
                rh,
            );
            ctx.declare(text_r)
                .text(self.readout, style.readout_text, style.readout_color, TextAlign::End)
                .text_tabular_nums(true)
                .max_lines(Some(1))
                .finish();
        } else {
            ctx.declare(layout.readout_rect)
                .text(self.readout, style.readout_text, style.readout_color, TextAlign::End)
                .text_tabular_nums(true)
                .max_lines(Some(1))
                .finish();
        }
        let track = layout.track_rect;
        let track_radii = Radii::capsule(track);
        ctx.declare(track)
            .radii(track_radii)
            .fill(style.track_fill)
            .border(style.track_border)
            .focus_ring(style.focus_ring)
            .finish();
        let fill_clamped = self.fill.clamp(0.0, 1.0);
        ctx.with_clip(track, track_radii, |ctx| {
            if track.width * fill_clamped >= MIN_FILL_PX || !self.state.contains(Interaction::DISABLED) {
                ctx.with_transform(self.thumb_transform, |ctx| {
                    ctx.declare(Rect::new(track.x - track.width, track.y, track.width, track.height))
                        .radii(track_radii)
                        .fill(style.track_filled)
                        .finish();
                });
            }
        });
        let d = style.thumb_diameter;
        if d > 0.0 {
            let thumb = Rect::new(track.x - d * 0.5, track.y + track.height * 0.5 - d * 0.5, d, d);
            paint_thumb(ctx, self.thumb_transform, thumb, style);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompactSlider<'a, C> {
    pub class: C,
    pub readout: &'a str,
    pub fill: f32,
    pub rect: Rect,
    pub thumb_transform: TransformId,
    pub state: Interaction,
}

impl<C: Copy> CompactSlider<'_, C> {
    pub fn text_rect(rect: Rect, style: &SliderStyle) -> Rect {
        let th = style.readout_text.line_height;
        Rect::new(
            rect.x + style.text_inset_x,
            rect.y + (rect.height - th) * 0.5,
            (rect.width - style.text_inset_x * 2.0).max(8.0),
            th,
        )
    }

    pub fn paint<T, O, Th: SliderCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
    ) -> Rect {
        let style = theme.slider_style(self.class, ctx.tone, self.state);
        let rect = self.rect;
        let radii = Radii::uniform(style.control_radius.min(rect.height * 0.5));
        ctx.declare(rect)
            .radii(radii)
            .fill(style.bg_fill)
            .border(style.bg_border)
            .focus_ring(style.focus_ring)
            .finish();
        let enabled = !self.state.contains(Interaction::DISABLED);
        let fill_clamped = self.fill.clamp(0.0, 1.0);
        let thumb_tx = self.thumb_transform;
        ctx.with_clip(rect, radii, |ctx| {
            if rect.width * fill_clamped >= 2.0 || enabled {
                ctx.with_transform(thumb_tx, |ctx| {
                    ctx.declare(Rect::new(rect.x - rect.width, rect.y, rect.width, rect.height))
                        .radii(radii)
                        .fill(style.track_filled)
                        .finish();
                });
            }
        });
        let text_r = Self::text_rect(rect, &style);
        ctx.declare(text_r)
            .text(self.readout, style.readout_text, style.readout_color, TextAlign::Center)
            .text_tabular_nums(true)
            .max_lines(Some(1))
            .finish();
        text_r
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AxisSlider<'a, C> {
    pub class: C,
    pub readout: &'a str,
    pub fill: f32,
    pub vertical: bool,
    pub rect: Rect,
    pub radius: f32,
    pub thumb_transform: TransformId,
    pub state: Interaction,
}

impl<C: Copy> AxisSlider<'_, C> {
    fn readout_rect(&self, style: &SliderStyle) -> Rect {
        let r = self.rect;
        if self.vertical {
            Rect::new(
                r.x + V_READOUT_PAD_X,
                r.y + V_READOUT_PAD_Y,
                (r.width - V_READOUT_PAD_X * 2.0).max(8.0),
                V_READOUT_MAX_H.min(r.height * 0.25),
            )
        } else {
            let th = style.readout_text.line_height;
            Rect::new(
                r.x + style.text_inset_x,
                r.y + (r.height - th) * 0.5,
                (r.width * H_READOUT_FRAC).clamp(H_READOUT_MIN_W, H_READOUT_MAX_W),
                th,
            )
        }
    }

    pub fn layout_track(r: Rect, vertical: bool, style: &SliderStyle) -> Rect {
        let track = style.track_height;
        if vertical {
            let top = r.y + V_READOUT_MAX_H.min(r.height * 0.25) + V_TRACK_GAP;
            Rect::new(
                r.x + (r.width - track) * 0.5,
                top,
                track,
                (r.max_y() - top - V_TRACK_BOTTOM_PAD).max(12.0),
            )
        } else {
            let rw = (r.width * H_READOUT_FRAC).clamp(H_READOUT_MIN_W, H_READOUT_MAX_W);
            let tx = r.x + rw + H_TRACK_GAP;
            Rect::new(
                tx,
                r.y + (r.height - track) * 0.5,
                (r.max_x() - tx - H_TRACK_GAP).max(16.0),
                track,
            )
        }
    }

    pub fn paint<T, O, Th: SliderCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
    ) -> Rect {
        let style = theme.slider_style(self.class, ctx.tone, self.state);
        let (r, fill) = (self.rect, self.fill.clamp(0.0, 1.0));
        ctx.declare(r)
            .radii(Radii::uniform(self.radius.min(r.width.min(r.height) * 0.5)))
            .fill(style.bg_fill)
            .border(style.bg_border)
            .focus_ring(style.focus_ring)
            .finish();
        let align = if self.vertical { TextAlign::Center } else { TextAlign::Start };
        ctx.declare(self.readout_rect(&style))
            .text(self.readout, style.readout_text, style.readout_color, align)
            .text_tabular_nums(true)
            .max_lines(Some(1))
            .finish();
        let tr = Self::layout_track(r, self.vertical, &style);
        let track_radii = Radii::uniform(style.track_height * 0.5);
        ctx.declare(tr).radii(track_radii).fill(style.track_fill).finish();
        let d = style.thumb_diameter;
        let (filled, thumb) = if self.vertical {
            let fh = (tr.height * fill).clamp(0.0, tr.height);
            (
                (fh >= MIN_FILL_PX).then(|| Rect::new(tr.x, tr.max_y() - fh, tr.width, fh)),
                Rect::new(tr.x + tr.width * 0.5 - d * 0.5, tr.max_y() - d * 0.5, d, d),
            )
        } else {
            let fw = (tr.width * fill).clamp(0.0, tr.width);
            (
                (fw >= MIN_FILL_PX).then(|| Rect::new(tr.x, tr.y, fw, tr.height)),
                Rect::new(tr.x - d * 0.5, tr.y + tr.height * 0.5 - d * 0.5, d, d),
            )
        };
        if let Some(filled) = filled {
            ctx.declare(filled).radii(track_radii).fill(style.track_filled).finish();
        }
        paint_thumb(ctx, self.thumb_transform, thumb, &style);
        tr
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::retained::SubtreeBuilder;
    use crate::style::{DefaultSliderClass, DefaultTheme, SurfaceTone};

    #[test]
    fn slider_resolves_all_five_interaction_states() {
        let theme = DefaultTheme::dark();
        let rest = theme.slider_style(DefaultSliderClass::Compact, SurfaceTone::Opaque, Interaction::NONE);
        let hover = theme.slider_style(DefaultSliderClass::Compact, SurfaceTone::Opaque, Interaction::HOVER);
        let pressed = theme.slider_style(DefaultSliderClass::Compact, SurfaceTone::Opaque, Interaction::PRESSED);
        let focused = theme.slider_style(DefaultSliderClass::Compact, SurfaceTone::Opaque, Interaction::FOCUS_VISIBLE);
        let selected = theme.slider_style(DefaultSliderClass::Compact, SurfaceTone::Opaque, Interaction::SELECTED);
        let disabled = theme.slider_style(DefaultSliderClass::Compact, SurfaceTone::Opaque, Interaction::DISABLED);

        assert_ne!(hover.bg_fill, rest.bg_fill);
        assert_ne!(pressed.bg_border, rest.bg_border);
        assert!(focused.focus_ring.is_some());
        assert_eq!(selected.track_filled, rest.track_filled);
        assert_ne!(disabled.bg_fill, rest.bg_fill);

        let mut builder: SubtreeBuilder<(), ()> =
            SubtreeBuilder::new([300.0, 100.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
        let mut ctx = PaintCtx::from_builder(&mut builder);
        let layout = LabeledSlider {
            class: DefaultSliderClass::Labeled,
            label: "Opacity",
            readout: "50%",
            fill: 0.5,
            rect: Rect::new(10.0, 10.0, 200.0, 36.0),
            thumb_transform: TransformId::ROOT,
            state: Interaction::FOCUS_VISIBLE,
        }
        .paint(&mut ctx, &theme);
        assert!(layout.track_rect.width > 0.0);
        assert!(!builder.list.commands.is_empty());
    }

    #[test]
    fn thumbless_labeled_slider_matches_gtk_inset_and_readout_height() {
        let theme = DefaultTheme::dark();
        let mut style = theme.slider_style(DefaultSliderClass::Labeled, SurfaceTone::Opaque, Interaction::NONE);
        style.thumb_diameter = 0.0;
        style.track_height = 4.0;
        let rect = Rect::new(94.0, 376.0, 226.0, 36.0);
        let layout = LabeledSlider::<DefaultSliderClass>::layout(rect, &style);
        assert_eq!(layout.track_rect.x, 130.0);
        assert_eq!(layout.track_rect.width, 114.0);
        assert_eq!(layout.track_rect.height, 4.0);
        assert_eq!(layout.readout_rect.height, 26.0);
    }
}
