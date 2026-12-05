use ctk::{Border, FocusRing, Interaction, PaintCtx, TypeStyle};
use ctk_scene::{
    Color, FillStyle, GradientStops, PolylineVertex, Radii, Rect, ShapeKind, TextAlign,
    TransformId,
};
use layer_ui::{
    Axis, Localizer, NumericOperation, SliderBookmark, TOOLBAR_SLIDER_PAINT, TileStyle,
    ToolbarControl, ToolbarNumericBinding, ToolbarSliderStretch, ToolbarSliderStyle,
    slider_bookmark_value, slider_preview_layout, toolbar_slider_dragging,
    toolbar_slider_preview_placement, toolbar_slider_readout_metrics, toolbar_slider_scale,
    toolbar_slider_stretch, toolbar_slider_styled_layout,
};

use crate::theme::{CapyTheme, bounds_to_rect, rect_to_bounds};

const WEDGE_ALPHA: f32 = 0.22;
const OPACITY_LOW_ALPHA: f32 = 0.06;
const OPACITY_HIGH_ALPHA: f32 = 0.28;
const DISABLED_ALPHA: f32 = 0.35;
const THUMB_BORDER_ALPHA: f32 = 0.6;
const UNIT_ALPHA: f32 = 0.65;
const TITLE_FONT_RATIO: f32 = 0.75;
const MIN_READOUT_FONT_PX: f32 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushSliderGeometry {
    pub cap_rect: Rect,
    pub track_rect: Rect,
    pub travel_rect: Rect,
    pub show_value: bool,
    pub stretch_distance: f32,
    pub vertical: bool,
    pub scale: f32,
}

impl BrushSliderGeometry {
    pub fn compute(
        rect: Rect,
        axis: Axis,
        tile_style: TileStyle,
        slider_style: ToolbarSliderStyle,
        grip: bool,
    ) -> Self {
        let vertical = axis == Axis::Vertical;
        let cross = if vertical { rect.width } else { rect.height };
        let scale = toolbar_slider_scale(cross);
        let layout =
            toolbar_slider_styled_layout(rect.width, rect.height, axis, tile_style, slider_style, grip);
        let cap_rect = bounds_to_rect(layout.cap).translate(rect.x, rect.y);
        let track_rect = bounds_to_rect(layout.track).translate(rect.x, rect.y);
        let end_inset = (TOOLBAR_SLIDER_PAINT.thumb[0] * 0.5 + TOOLBAR_SLIDER_PAINT.inset) * scale;
        let travel_rect = if vertical {
            let max_inset = (track_rect.height * 0.5 - 2.0).max(0.0);
            let inset = end_inset.min(max_inset);
            Rect::new(
                track_rect.x,
                track_rect.y + inset,
                track_rect.width,
                (track_rect.height - inset * 2.0).max(4.0),
            )
        } else {
            let max_inset = (track_rect.width * 0.5 - 2.0).max(0.0);
            let inset = end_inset.min(max_inset);
            Rect::new(
                track_rect.x + inset,
                track_rect.y,
                (track_rect.width - inset * 2.0).max(4.0),
                track_rect.height,
            )
        };
        Self {
            cap_rect,
            track_rect,
            travel_rect,
            show_value: layout.show_value,
            stretch_distance: layout.stretch_distance,
            vertical,
            scale,
        }
    }

    pub fn travel_length(&self) -> f32 {
        if self.vertical { self.travel_rect.height } else { self.travel_rect.width }
    }

    pub fn thumb_size(&self) -> [f32; 2] {
        let [along, across] = TOOLBAR_SLIDER_PAINT.thumb.map(|v| v * self.scale);
        if self.vertical { [across, along] } else { [along, across] }
    }

    pub fn thumb_rect_at(&self, fill: f32) -> Rect {
        let f = fill.clamp(0.0, 1.0);
        let [w, h] = self.thumb_size();
        let (cx, cy) = if self.vertical {
            (
                self.travel_rect.x + self.travel_rect.width * 0.5,
                self.travel_rect.max_y() - self.travel_rect.height * f,
            )
        } else {
            (
                self.travel_rect.x + self.travel_rect.width * f,
                self.travel_rect.y + self.travel_rect.height * 0.5,
            )
        };
        Rect::new(cx - w * 0.5, cy - h * 0.5, w, h)
    }

    pub fn position_for_point(&self, strip_rect: Rect, viewport: [f32; 2], pos: [f32; 2]) -> f32 {
        let stretch = if self.vertical {
            ToolbarSliderStretch {
                track: [self.travel_rect.max_y(), self.travel_rect.y],
                band: [strip_rect.x, strip_rect.max_x()],
                extent: viewport[1].max(1.0),
                transition: self.stretch_distance.max(1.0),
            }
        } else {
            ToolbarSliderStretch {
                track: [self.travel_rect.x, self.travel_rect.max_x()],
                band: [strip_rect.y, strip_rect.max_y()],
                extent: viewport[0].max(1.0),
                transition: self.stretch_distance.max(1.0),
            }
        };
        let point = if self.vertical { [pos[1], pos[0]] } else { pos };
        toolbar_slider_stretch(stretch, point)
    }

    pub fn raw_position_for_point(&self, pos: [f32; 2]) -> f32 {
        if self.vertical {
            ((self.travel_rect.max_y() - pos[1]) / self.travel_rect.height.max(1.0)).clamp(0.0, 1.0)
        } else {
            ((pos[0] - self.travel_rect.x) / self.travel_rect.width.max(1.0)).clamp(0.0, 1.0)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushSliderContact {
    pub tile_id: u32,
    pub control: ToolbarControl,
    pub origin_pos: [f32; 2],
    pub origin_value: f32,
    pub value: f32,
    pub fill: f32,
    pub moved: bool,
    pub active: bool,
    pub strip_rect: Rect,
    pub slider_rect: Rect,
    pub travel_rect: Rect,
    pub axis: Axis,
    pub stretch_distance: f32,
    pub scale: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BrushSliderState {
    contact: Option<BrushSliderContact>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BrushSliderEvent {
    None,
    Started,
    Updated { value: f32, fill: f32, commit: bool },
    Cancelled { origin_value: f32 },
}

impl BrushSliderState {
    pub const fn new() -> Self {
        Self { contact: None }
    }

    pub fn contact(&self) -> Option<&BrushSliderContact> {
        self.contact.as_ref()
    }

    pub fn is_dragging(&self) -> bool {
        self.contact.as_ref().is_some_and(|c| c.active)
    }

    pub fn shows_preview(&self) -> bool {
        self.contact.is_some()
    }

    pub fn active_value_for(&self, tile_id: u32) -> Option<f32> {
        self.contact.filter(|c| c.tile_id == tile_id).map(|c| c.value)
    }

    pub fn dismiss_preview(&mut self) -> bool {
        if self.contact.as_ref().is_some_and(|c| !c.active) {
            self.contact = None;
            true
        } else {
            false
        }
    }

    pub fn clear(&mut self) {
        self.contact = None;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn begin(
        &mut self,
        tile_id: u32,
        control: ToolbarControl,
        pos: [f32; 2],
        value: f32,
        fill: f32,
        strip_rect: Rect,
        slider_rect: Rect,
        geom: BrushSliderGeometry,
    ) -> BrushSliderEvent {
        let axis = if geom.vertical { Axis::Vertical } else { Axis::Horizontal };
        self.contact = Some(BrushSliderContact {
            tile_id,
            control,
            origin_pos: pos,
            origin_value: value,
            value,
            fill,
            moved: false,
            active: true,
            strip_rect,
            slider_rect,
            travel_rect: geom.travel_rect,
            axis,
            stretch_distance: geom.stretch_distance,
            scale: geom.scale,
        });
        BrushSliderEvent::Started
    }

    pub fn move_pointer(&mut self, pos: [f32; 2], viewport: [f32; 2]) -> BrushSliderEvent {
        let Some(c) = self.contact.as_mut().filter(|c| c.active) else {
            return BrushSliderEvent::None;
        };
        let delta = [pos[0] - c.origin_pos[0], pos[1] - c.origin_pos[1]];
        if !toolbar_slider_dragging(c.moved, delta) {
            return BrushSliderEvent::None;
        }
        c.moved = true;
        let Some(binding) = c.control.slider() else {
            return BrushSliderEvent::None;
        };
        let geom = BrushSliderGeometry {
            cap_rect: Rect::ZERO,
            track_rect: c.slider_rect,
            travel_rect: c.travel_rect,
            show_value: false,
            stretch_distance: c.stretch_distance,
            vertical: c.axis == Axis::Vertical,
            scale: c.scale,
        };
        let pos_norm = geom.position_for_point(c.strip_rect, viewport, pos);
        let numeric = binding.numeric();
        let resolved = numeric
            .resolve(f64::from(c.value), NumericOperation::Position { position: f64::from(pos_norm) })
            .ok();
        if let Some(res) = resolved {
            c.value = res.value as f32;
            c.fill = res.fill as f32;
            BrushSliderEvent::Updated { value: c.value, fill: c.fill, commit: false }
        } else {
            BrushSliderEvent::None
        }
    }

    pub fn release(
        &mut self,
        pos: [f32; 2],
        viewport: [f32; 2],
        bookmark_values: &[f32],
        localizer: &Localizer,
    ) -> BrushSliderEvent {
        let Some(c) = self.contact.as_mut().filter(|c| c.active) else {
            return BrushSliderEvent::None;
        };
        c.active = false;
        let Some(binding) = c.control.slider() else {
            self.contact = None;
            return BrushSliderEvent::None;
        };
        let geom = BrushSliderGeometry {
            cap_rect: Rect::ZERO,
            track_rect: c.slider_rect,
            travel_rect: c.travel_rect,
            show_value: false,
            stretch_distance: c.stretch_distance,
            vertical: c.axis == Axis::Vertical,
            scale: c.scale,
        };
        let numeric = binding.numeric();
        if c.moved {
            let pos_norm = geom.position_for_point(c.strip_rect, viewport, pos);
            if let Ok(res) = numeric.resolve(
                f64::from(c.value),
                NumericOperation::Position { position: f64::from(pos_norm) },
            ) {
                c.value = res.value as f32;
                c.fill = res.fill as f32;
            }
            let out = BrushSliderEvent::Updated { value: c.value, fill: c.fill, commit: true };
            self.contact = None;
            out
        } else {
            let raw_pos = geom.raw_position_for_point(pos);
            let travel = geom.travel_length().max(1.0);
            let val = slider_bookmark_value(
                c.control,
                bookmark_values,
                f64::from(raw_pos),
                f64::from(travel),
                localizer,
            )
            .unwrap_or_else(|_| f64::from(c.value));
            if let Ok(res) = numeric.resolve(val, NumericOperation::Format) {
                c.value = res.value as f32;
                c.fill = res.fill as f32;
            } else {
                c.value = val as f32;
            }
            BrushSliderEvent::Updated { value: c.value, fill: c.fill, commit: true }
        }
    }

    pub fn cancel(&mut self) -> BrushSliderEvent {
        let Some(c) = self.contact.take() else {
            return BrushSliderEvent::None;
        };
        if c.active {
            BrushSliderEvent::Cancelled { origin_value: c.origin_value }
        } else {
            BrushSliderEvent::None
        }
    }
}

pub struct BrushWedgeSlider<'a> {
    pub binding: ToolbarNumericBinding,
    pub rect: Rect,
    pub axis: Axis,
    pub tile_style: TileStyle,
    pub slider_style: ToolbarSliderStyle,
    pub grip: bool,
    pub fill: f32,
    pub value_text: &'a str,
    pub unit: &'a str,
    pub title: &'a str,
    pub bookmarks: &'a [SliderBookmark],
    pub thumb_transform: TransformId,
    pub state: Interaction,
    pub cap_state: Interaction,
}

impl BrushWedgeSlider<'_> {
    pub fn geometry(&self) -> BrushSliderGeometry {
        BrushSliderGeometry::compute(self.rect, self.axis, self.tile_style, self.slider_style, self.grip)
    }

    pub fn paint<T, O>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &CapyTheme,
    ) -> BrushSliderGeometry {
        let geom = self.geometry();
        let (m, c) = (&theme.metrics, &theme.palette);
        let disabled = self.state.contains(Interaction::DISABLED);
        let alpha_mul = if disabled { DISABLED_ALPHA } else { 1.0 };
        let scale = geom.scale;
        let paint = TOOLBAR_SLIDER_PAINT;
        let tr = geom.travel_rect;

        if geom.show_value && !geom.cap_rect.is_empty() {
            self.paint_cap_readout(ctx, theme, geom.cap_rect, disabled);
        }

        match self.binding {
            ToolbarNumericBinding::BrushSize => {
                let narrow_w = paint.narrow * 2.0 * scale;
                let wide_w = paint.wide * 2.0 * scale;
                let col = c.text.with_alpha(WEDGE_ALPHA * alpha_mul).0;
                let (p0, p1) = if geom.vertical {
                    let cx = tr.x + tr.width * 0.5;
                    ([cx, tr.max_y()], [cx, tr.y])
                } else {
                    let cy = tr.y + tr.height * 0.5;
                    ([tr.x, cy], [tr.max_x(), cy])
                };
                ctx.polyline(
                    [
                        PolylineVertex { pos: p0, width: narrow_w, color: col },
                        PolylineVertex { pos: p1, width: wide_w, color: col },
                    ],
                    false,
                );
            }
            ToolbarNumericBinding::BrushStrength => {
                let cap_r = paint.wide * scale;
                let thickness = cap_r * 2.0;
                let (capsule, start, end) = if geom.vertical {
                    (
                        Rect::new(
                            tr.x + (tr.width - thickness) * 0.5,
                            tr.y - cap_r,
                            thickness,
                            tr.height + thickness,
                        ),
                        [0.0, 1.0],
                        [0.0, 0.0],
                    )
                } else {
                    (
                        Rect::new(
                            tr.x - cap_r,
                            tr.y + (tr.height - thickness) * 0.5,
                            tr.width + thickness,
                            thickness,
                        ),
                        [0.0, 0.0],
                        [1.0, 0.0],
                    )
                };
                let lo = c.text.with_alpha(OPACITY_LOW_ALPHA * alpha_mul);
                let hi = c.text.with_alpha(OPACITY_HIGH_ALPHA * alpha_mul);
                ctx.declare(capsule)
                    .radii(Radii::uniform(cap_r))
                    .fill_style(FillStyle::linear(start, end, GradientStops::two(lo.0, hi.0)))
                    .finish();
            }
        }

        let [mark_across, mark_along] = paint.mark.map(|v| v * scale);
        for mark in self.bookmarks {
            let f = (mark.fill as f32).clamp(0.0, 1.0);
            let tick = if geom.vertical {
                let cx = tr.x + tr.width * 0.5;
                let cy = tr.max_y() - tr.height * f;
                Rect::new(cx - mark_across * 0.5, cy - mark_along * 0.5, mark_across, mark_along)
            } else {
                let cx = tr.x + tr.width * f;
                let cy = tr.y + tr.height * 0.5;
                Rect::new(cx - mark_along * 0.5, cy - mark_across * 0.5, mark_along, mark_across)
            };
            let base = if mark.selected { c.panel_opaque } else { c.text };
            ctx.declare(tick)
                .radii(Radii::uniform(mark_along * 0.5))
                .fill(base.with_alpha(alpha_mul))
                .finish();
        }

        let base_thumb = geom.thumb_rect_at(0.0);
        let thumb_fill = if disabled {
            c.thumb.with_alpha(DISABLED_ALPHA)
        } else {
            theme.state_tint(c.thumb, self.state, 0.08, 0.16)
        };
        let thumb_border = Border::new(
            c.text.with_alpha(THUMB_BORDER_ALPHA * alpha_mul),
            m.border.standard,
        );
        let focus_ring = self.state.contains(Interaction::FOCUS_VISIBLE).then_some(FocusRing {
            color: if theme.high_contrast { c.text } else { c.accent },
            width: m.border.thumb,
            offset: 2.0,
        });
        ctx.with_transform(self.thumb_transform, |ctx| {
            ctx.declare(base_thumb)
                .radii(Radii::uniform(paint.radius * scale))
                .fill(thumb_fill)
                .border(thumb_border)
                .focus_ring(focus_ring)
                .finish();
        });

        geom
    }

    fn paint_cap_readout<T, O>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &CapyTheme,
        cap: Rect,
        disabled: bool,
    ) {
        let (m, c) = (&theme.metrics, &theme.palette);
        let readout_metrics = toolbar_slider_readout_metrics(self.tile_style, self.axis, self.value_text);
        let cap_fill = if disabled {
            Color::TRANSPARENT
        } else {
            theme.state_tint(Color::TRANSPARENT, self.cap_state, 0.08, 0.16)
        };
        if cap_fill.0[3] > 0.0 {
            ctx.declare(cap)
                .radii(Radii::uniform(m.radius.control))
                .fill(cap_fill)
                .finish();
        }
        let alpha = if disabled { DISABLED_ALPHA } else { 1.0 };
        let val_color = c.text.with_alpha(alpha);
        let unit_color = c.text.with_alpha(UNIT_ALPHA * alpha);
        let inset = readout_metrics.inset.min(cap.width * 0.2);
        let avail_w = (cap.width - inset * 2.0).max(8.0);
        let show_title = matches!(self.tile_style, TileStyle::MediumLabeled | TileStyle::Labeled)
            && !self.title.is_empty();

        let base_body = m.typography.body;
        let combined = if self.unit.is_empty() || readout_metrics.units_below {
            self.value_text.to_owned()
        } else {
            format!("{} {}", self.value_text, self.unit)
        };
        let measured = ctx.measure_text(&combined, base_body, None);
        let fit_scale = if measured.width > avail_w && measured.width > 1.0 {
            (avail_w / measured.width).clamp(MIN_READOUT_FONT_PX / base_body.size, 1.0)
        } else {
            1.0
        };
        let val_style = TypeStyle {
            size: (base_body.size * fit_scale).max(MIN_READOUT_FONT_PX),
            line_height: (base_body.line_height * fit_scale).max(MIN_READOUT_FONT_PX + 2.0),
            weight: base_body.weight,
        };
        let unit_style = TypeStyle {
            size: (val_style.size * 0.85).max(MIN_READOUT_FONT_PX),
            line_height: (val_style.line_height * 0.85).max(MIN_READOUT_FONT_PX + 2.0),
            weight: base_body.weight,
        };

        let mut content_y = cap.y;
        let mut content_h = cap.height;
        if show_title {
            let title_style = TypeStyle {
                size: (base_body.size * TITLE_FONT_RATIO).max(MIN_READOUT_FONT_PX),
                line_height: (base_body.line_height * TITLE_FONT_RATIO).max(MIN_READOUT_FONT_PX + 2.0),
                weight: base_body.weight,
            };
            let title_r = Rect::new(cap.x + inset, cap.y + readout_metrics.gap, avail_w, title_style.line_height);
            ctx.declare(title_r)
                .text(self.title, title_style, unit_color, TextAlign::Center)
                .max_lines(Some(1))
                .finish();
            let used = title_style.line_height + readout_metrics.gap;
            content_y += used;
            content_h = (content_h - used).max(val_style.line_height);
        }

        if readout_metrics.units_below && !self.unit.is_empty() {
            let total_h = val_style.line_height + unit_style.line_height;
            let top = content_y + (content_h - total_h) * 0.5;
            let val_r = Rect::new(cap.x + inset, top, avail_w, val_style.line_height);
            let unit_r = Rect::new(cap.x + inset, top + val_style.line_height, avail_w, unit_style.line_height);
            ctx.declare(val_r)
                .text(self.value_text, val_style, val_color, TextAlign::Center)
                .text_tabular_nums(true)
                .max_lines(Some(1))
                .finish();
            ctx.declare(unit_r)
                .text(self.unit, unit_style, unit_color, TextAlign::Center)
                .max_lines(Some(1))
                .finish();
        } else if !self.unit.is_empty() {
            let val_w = ctx.measure_text(self.value_text, val_style, None).width;
            let unit_w = ctx.measure_text(self.unit, unit_style, None).width;
            let gap = readout_metrics.gap;
            let total_w = (val_w + gap + unit_w).min(avail_w);
            let start_x = cap.x + inset + (avail_w - total_w) * 0.5;
            let vy = content_y + (content_h - val_style.line_height) * 0.5;
            let uy = content_y + (content_h - unit_style.line_height) * 0.5;
            ctx.declare(Rect::new(start_x, vy, val_w.min(avail_w), val_style.line_height))
                .text(self.value_text, val_style, val_color, TextAlign::Start)
                .text_tabular_nums(true)
                .max_lines(Some(1))
                .finish();
            let ux = start_x + val_w + gap;
            if ux < cap.max_x() - inset {
                ctx.declare(Rect::new(ux, uy, (cap.max_x() - inset - ux).max(4.0), unit_style.line_height))
                    .text(self.unit, unit_style, unit_color, TextAlign::Start)
                    .max_lines(Some(1))
                    .finish();
            }
        } else {
            let val_r = Rect::new(
                cap.x + inset,
                content_y + (content_h - val_style.line_height) * 0.5,
                avail_w,
                val_style.line_height,
            );
            ctx.declare(val_r)
                .text(self.value_text, val_style, val_color, TextAlign::Center)
                .text_tabular_nums(true)
                .max_lines(Some(1))
                .finish();
        }
    }
}

pub struct BrushSliderPreviewSpec<'a> {
    pub control: ToolbarControl,
    pub tile_style: TileStyle,
    pub axis: Axis,
    pub value: f32,
    pub handle_rect: Rect,
    pub strip_rect: Rect,
    pub viewport: Rect,
    pub swatch_texture: Option<(u64, u32, u32)>,
    pub bookmarked: bool,
    pub bookmark_state: Interaction,
    pub localizer: &'a Localizer,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushSliderPreviewLayout {
    pub card_rect: Rect,
    pub bookmark_rect: Rect,
}

pub fn paint_brush_slider_preview<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    spec: &BrushSliderPreviewSpec<'_>,
) -> Option<BrushSliderPreviewLayout> {
    let slider_len = if spec.axis == Axis::Vertical {
        spec.strip_rect.height
    } else {
        spec.strip_rect.width
    };
    let preview = slider_preview_layout(
        spec.control,
        spec.tile_style,
        spec.value,
        slider_len,
        1.0,
        1.0,
        spec.localizer,
    )
    .ok()?;
    let (_, popup_bounds) = toolbar_slider_preview_placement(
        rect_to_bounds(spec.handle_rect),
        rect_to_bounds(spec.strip_rect),
        rect_to_bounds(spec.viewport),
        spec.axis,
        preview.side,
    );
    let card = bounds_to_rect(popup_bounds);
    let (m, c) = (&theme.metrics, &theme.palette);
    let radii = Radii::uniform(preview.radius);
    ctx.declare(card)
        .radii(radii)
        .shadow(theme.shadow(true))
        .fill(c.popup_surface)
        .border(theme.std_border(c.popover_border))
        .finish();

    let vp = bounds_to_rect(preview.viewport).translate(card.x, card.y);
    let stamp = bounds_to_rect(preview.stamp).translate(card.x, card.y);
    let is_strength = spec.control.slider() == Some(ToolbarNumericBinding::BrushStrength);
    let stamp_alpha = if is_strength { spec.value.clamp(0.05, 1.0) } else { 1.0 };
    ctx.with_clip(vp, radii, |ctx| {
        if let Some((tex, _, _)) = spec.swatch_texture {
            ctx.declare(stamp)
                .image(tex, [0.0, 0.0, 1.0, 1.0], c.text.with_alpha(stamp_alpha))
                .finish();
        } else {
            let d = stamp.width.min(stamp.height).max(2.0);
            let circle = Rect::new(
                stamp.x + (stamp.width - d) * 0.5,
                stamp.y + (stamp.height - d) * 0.5,
                d,
                d,
            );
            ctx.declare(circle)
                .shape(ShapeKind::Circle)
                .radius(d * 0.5)
                .fill(c.text.with_alpha(stamp_alpha))
                .finish();
        }
    });

    if preview.header_fade > 0.0 {
        let fade_r = Rect::new(card.x, card.y, card.width, preview.header_fade.min(card.height));
        ctx.with_clip(card, radii, |ctx| {
            ctx.declare(fade_r)
                .fill_style(FillStyle::linear(
                    [0.0, 0.0],
                    [0.0, 1.0],
                    GradientStops::two(
                        c.popup_surface.with_alpha(preview.header_fade_opacity).0,
                        Color::TRANSPARENT.0,
                    ),
                ))
                .finish();
        });
    }

    let cap = bounds_to_rect(preview.caption).translate(card.x, card.y);
    let lh = m.typography.body.line_height;
    let cap_text = Rect::new(cap.x, cap.y + (cap.height - lh) * 0.5, cap.width, lh);
    ctx.declare(cap_text)
        .text(preview.text.as_str(), m.typography.body, c.text, TextAlign::Start)
        .text_tabular_nums(true)
        .max_lines(Some(1))
        .finish();

    let bm = bounds_to_rect(preview.bookmark).translate(card.x, card.y);
    let bm_fill = if spec.bookmarked {
        theme.state_tint(c.selection, spec.bookmark_state, 0.08, 0.16)
    } else {
        theme.state_tint(Color::TRANSPARENT, spec.bookmark_state, 0.08, 0.16)
    };
    if bm_fill.0[3] > 0.0 {
        ctx.declare(bm).radii(Radii::uniform(m.radius.control)).fill(bm_fill).finish();
    }
    let bm_icon = if spec.bookmarked { "starred-symbolic" } else { "non-starred-symbolic" };
    let bm_tint = if spec.bookmarked { c.accent } else { c.text };
    ctx.declare(bm).icon(bm_icon, bm_tint, Some(preview.icon)).finish();

    Some(BrushSliderPreviewLayout { card_rect: card, bookmark_rect: bm })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk::{Component, Components, SceneAssembly};
    use ctk_scene::{DrawCmd, TransformTree};
    use layer_ui::UiLanguage;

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
    fn brush_slider_slop_off_axis_stretch_and_bookmark_tap_snap() {
        let rect = Rect::new(8.0, 100.0, 36.0, 220.0);
        let strip = Rect::new(0.0, 0.0, 48.0, 600.0);
        let geom = BrushSliderGeometry::compute(
            rect,
            Axis::Vertical,
            TileStyle::Small,
            ToolbarSliderStyle { show_value: true, expand: false },
            true,
        );
        let loc = Localizer::shared(UiLanguage::English);
        let mut state = BrushSliderState::new();
        let start = [26.0, 210.0];
        assert_eq!(
            state.begin(1, ToolbarControl::BrushSizeSlider, start, 32.0, 0.4, strip, rect, geom),
            BrushSliderEvent::Started,
        );
        assert_eq!(state.move_pointer([26.0, 208.0], [1200.0, 800.0]), BrushSliderEvent::None);
        assert!(matches!(
            state.move_pointer([26.0, 180.0], [1200.0, 800.0]),
            BrushSliderEvent::Updated { commit: false, .. }
        ));
        let near = geom.position_for_point(strip, [1200.0, 800.0], [26.0, 180.0]);
        let far = geom.position_for_point(strip, [1200.0, 800.0], [320.0, 180.0]);
        assert!((near - far).abs() > 0.05);

        let mut tap_state = BrushSliderState::new();
        let mark_val = 40.0_f32;
        let mark_fill = ToolbarNumericBinding::BrushSize
            .numeric()
            .resolve(f64::from(mark_val), NumericOperation::Format)
            .unwrap()
            .fill as f32;
        let mark_y = geom.travel_rect.max_y() - geom.travel_rect.height * mark_fill;
        tap_state.begin(2, ToolbarControl::BrushSizeSlider, [26.0, mark_y + 4.0], 10.0, 0.1, strip, rect, geom);
        let snapped = tap_state.release([26.0, mark_y + 4.0], [1200.0, 800.0], &[mark_val], &loc);
        assert!(matches!(snapped, BrushSliderEvent::Updated { value, commit: true, .. } if (value - mark_val).abs() < 1e-3));
    }

    #[test]
    fn brush_wedge_and_opacity_gradient_paint_from_shared_constants() {
        let theme = CapyTheme::dark_default();
        let rect = Rect::new(0.0, 0.0, 36.0, 220.0);
        let marks = [SliderBookmark { value: 24.0, fill: 0.5, selected: false }];

        let (geom, size_cmds) = capture([400.0, 400.0], |ctx| {
            BrushWedgeSlider {
                binding: ToolbarNumericBinding::BrushSize,
                rect,
                axis: Axis::Vertical,
                tile_style: TileStyle::Small,
                slider_style: ToolbarSliderStyle { show_value: true, expand: false },
                grip: true,
                fill: 0.5,
                value_text: "24",
                unit: "px",
                title: "Size",
                bookmarks: &marks,
                thumb_transform: TransformId::ROOT,
                state: Interaction::default(),
                cap_state: Interaction::default(),
            }
            .paint(ctx, &theme)
        });
        assert!(size_cmds.iter().any(|c| matches!(c, DrawCmd::Polyline { .. })));
        let [tw, th] = geom.thumb_size();
        assert_eq!([tw, th], [TOOLBAR_SLIDER_PAINT.thumb[1], TOOLBAR_SLIDER_PAINT.thumb[0]]);

        let (_, op_cmds) = capture([400.0, 400.0], |ctx| {
            BrushWedgeSlider {
                binding: ToolbarNumericBinding::BrushStrength,
                rect: Rect::new(0.0, 0.0, 220.0, 36.0),
                axis: Axis::Horizontal,
                tile_style: TileStyle::Small,
                slider_style: ToolbarSliderStyle { show_value: true, expand: false },
                grip: true,
                fill: 0.8,
                value_text: "80",
                unit: "%",
                title: "Opacity",
                bookmarks: &marks,
                thumb_transform: TransformId::ROOT,
                state: Interaction::default(),
                cap_state: Interaction::default(),
            }
            .paint(ctx, &theme)
        });
        assert!(op_cmds.iter().any(|c| matches!(c, DrawCmd::FillQuad(_))));

        let loc = Localizer::shared(UiLanguage::English);
        let (preview_layout, preview_cmds) = capture([1200.0, 800.0], |ctx| {
            paint_brush_slider_preview(
                ctx,
                &theme,
                &BrushSliderPreviewSpec {
                    control: ToolbarControl::BrushSizeSlider,
                    tile_style: TileStyle::Small,
                    axis: Axis::Vertical,
                    value: 32.0,
                    handle_rect: Rect::new(8.0, 200.0, 28.0, 12.0),
                    strip_rect: Rect::new(4.0, 100.0, 44.0, 300.0),
                    viewport: Rect::new(0.0, 0.0, 1200.0, 800.0),
                    swatch_texture: Some((777, 400, 80)),
                    bookmarked: true,
                    bookmark_state: Interaction::default(),
                    localizer: &loc,
                },
            )
            .expect("preview layout")
        });
        assert!(preview_layout.card_rect.x > 48.0);
        assert!(!preview_layout.bookmark_rect.is_empty());
        assert!(preview_cmds.iter().any(|c| matches!(c, DrawCmd::Image { texture_id: 777, .. })));
    }
}
