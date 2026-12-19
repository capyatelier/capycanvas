use ctk::{Border, Button, FocusRing, Interaction, PaintCtx, PaintedButton, TypeStyle};
use ctk_scene::{
    Color, FillStyle, GradientStops, PolylineVertex, Radii, Rect, TextAlign,
    TransformId,
};
use layer_ui::{
    Axis, Localizer, NumericControl, NumericOperation, Settings, SliderBookmark, TOOLBAR_SLIDER_PAINT, TileStyle,
    ToolSetting, ToolbarControl, ToolbarNumericBinding, ToolbarSliderStretch, ToolbarSliderStyle,
    slider_bookmark_value, slider_preview_layout, toolbar_slider_dragging,
    toolbar_slider_preview_placement, toolbar_slider_readout_metrics, toolbar_slider_scale,
    toolbar_slider_stretch, toolbar_slider_styled_layout,
};

use crate::theme::{CapyButton, CapyTheme, bounds_to_rect, rect_to_bounds};

const WEDGE_ALPHA: f32 = 0.22;
const OPACITY_LOW_ALPHA: f32 = 0.06;
const OPACITY_HIGH_ALPHA: f32 = 0.28;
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

#[derive(Clone, Copy, Debug)]
pub enum BrushSliderMount { Tile, Standalone }

impl BrushSliderGeometry {
    pub fn compute(
        rect: Rect,
        axis: Axis,
        tile_style: TileStyle,
        slider_style: ToolbarSliderStyle,
        mount: BrushSliderMount,
    ) -> Self {
        let vertical = axis == Axis::Vertical;
        let cross = if vertical { rect.width } else { rect.height };
        let (grip, scale) = match mount {
            BrushSliderMount::Tile => (true, 1.0),
            BrushSliderMount::Standalone => (false, toolbar_slider_scale(cross)),
        };
        let layout =
            toolbar_slider_styled_layout(rect.width, rect.height, axis, tile_style, slider_style, grip);
        let cap_rect = bounds_to_rect(layout.cap).translate(rect.x, rect.y);
        let inset_along = |r: Rect, margin: f32| {
            let len = if vertical { r.height } else { r.width };
            let inset = margin.min((len * 0.5 - 2.).max(0.));
            if vertical {
                Rect::new(r.x, r.y + inset, r.width, (len - 2. * inset).max(0.))
            } else {
                Rect::new(r.x + inset, r.y, (len - 2. * inset).max(0.), r.height)
            }
        };
        let allocated = bounds_to_rect(layout.track).translate(rect.x, rect.y);
        let track_rect = inset_along(allocated, if grip { TOOLBAR_SLIDER_PAINT.inset } else { 0. });
        let travel_rect = inset_along(track_rect, TOOLBAR_SLIDER_PAINT.thumb[0] * scale * 0.5);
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

    pub fn for_tile_hit(hit_rect: Rect, travel_rect: Rect, vertical: bool) -> Self {
        let cross = if vertical { hit_rect.width } else { hit_rect.height };
        Self {
            cap_rect: Rect::ZERO,
            track_rect: hit_rect,
            travel_rect,
            show_value: false,
            stretch_distance: cross * 4.0,
            vertical,
            scale: 1.0,
        }
    }

    pub fn travel_length(&self) -> f32 {
        if self.vertical { self.travel_rect.height } else { self.travel_rect.width }
    }

    pub fn bar_track_rect(&self, theme: &CapyTheme) -> Rect {
        let max_cross = theme.metrics.control_height * self.scale;
        if self.vertical {
            let w = self.track_rect.width.min(max_cross);
            Rect::new(self.track_rect.x + (self.track_rect.width - w) * 0.5, self.track_rect.y, w, self.track_rect.height)
        } else {
            let h = self.track_rect.height.min(max_cross);
            Rect::new(self.track_rect.x, self.track_rect.y + (self.track_rect.height - h) * 0.5, self.track_rect.width, h)
        }
    }

    pub fn thumb_size(&self) -> [f32; 2] {
        let [along, across] = TOOLBAR_SLIDER_PAINT.thumb.map(|v| v * self.scale);
        if self.vertical { [across, along] } else { [along, across] }
    }

    pub fn thumb_offset(&self, fill: f32) -> [f32; 2] {
        ctk::slider_thumb_offset(self.travel_rect, self.vertical, fill)
            .map(|offset| (offset / self.scale).trunc() * self.scale)
    }

    pub fn thumb_rect_at(&self, fill: f32) -> Rect {
        let [width, height] = self.thumb_size();
        let track = self.travel_rect;
        let (x, y) = if self.vertical { (track.x + track.width / 2., track.max_y()) }
            else { (track.x, track.y + track.height / 2.) };
        let [dx, dy] = self.thumb_offset(fill);
        Rect::new(x + dx - width / 2., y + dy - height / 2., width, height)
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BrushSliderTile {
    pub id: u32,
    pub binding: ToolbarNumericBinding,
}

impl BrushSliderTile {
    pub fn control(self) -> ToolbarControl {
        match self.binding {
            ToolbarNumericBinding::BrushSize => ToolbarControl::BrushSizeSlider,
            ToolbarNumericBinding::BrushStrength => ToolbarControl::BrushStrengthSlider,
        }
    }
}

struct BrushSliderContact<K> {
    tile: BrushSliderTile,
    numeric: NumericControl,
    target: K,
    origin: [f32; 2],
    origin_value: f32,
    value: f32,
    fill: f32,
    moved: bool,
    strip: Rect,
    geometry: BrushSliderGeometry,
}

#[derive(Default)]
pub struct BrushSliderState<K> {
    contact: Option<BrushSliderContact<K>>,
    preview_tile: Option<u32>,
    taps: ctk::DoubleClickTracker<()>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BrushSliderEvent {
    None,
    Updated { value: f32, fill: f32, commit: bool },
    Cancelled { origin_value: f32 },
}

impl<K: Copy> BrushSliderState<K> {
    pub const fn new() -> Self { Self { contact: None, preview_tile: None, taps: ctk::DoubleClickTracker::new() } }
    pub fn target(&self) -> Option<(BrushSliderTile, K)> { self.contact.as_ref().map(|c| (c.tile, c.target)) }
    pub fn preview_tile(&self) -> Option<u32> { self.preview_tile }
    pub fn is_dragging(&self) -> bool { self.contact.is_some() }
    pub fn is_double_tap(&mut self, pos: [f32; 2], now_ns: u64, policy: ctk::DoubleClickPolicy) -> bool {
        if !self.contact.as_ref().is_some_and(|c| !c.moved) { self.taps.clear(); return false; }
        self.taps.record_with((), pos, now_ns, policy)
    }
    pub fn shows_preview(&self) -> bool { self.preview_tile.is_some() }
    pub fn open_preview(&mut self, tile_id: u32) { self.preview_tile = Some(tile_id); }
    pub fn dismiss_preview(&mut self) -> bool {
        self.contact.is_none() && self.hide_preview()
    }

    pub fn hide_preview(&mut self) -> bool { self.preview_tile.take().is_some() }

    #[allow(clippy::too_many_arguments)]
    pub fn begin(
        &mut self, tile: BrushSliderTile, numeric: NumericControl, target: K, pos: [f32; 2], viewport: [f32; 2],
        value: f32, fill: f32, strip: Rect, geometry: BrushSliderGeometry,
        bookmarks: &[f32], loc: &Localizer,
    ) -> BrushSliderEvent {
        let position = geometry.position_for_point(strip, viewport, pos);
        let snapped = if numeric.same_rules(&tile.binding.numeric()) {
            slider_bookmark_value(tile.control(), bookmarks, f64::from(position),
                f64::from(geometry.travel_length().max(1.0)), loc).unwrap_or(f64::from(value))
        } else {
            numeric.resolve(f64::from(value), NumericOperation::Position { position: f64::from(position) })
                .map_or(f64::from(value), |r| r.value)
        };
        let (next, fill) = numeric.resolve(snapped, NumericOperation::Format)
            .map_or((snapped as f32, fill), |r| (r.value as f32, r.fill as f32));
        self.open_preview(tile.id);
        self.contact = Some(BrushSliderContact { tile, numeric, target, origin: pos, origin_value: value,
            value: next, fill, moved: false, strip, geometry });
        BrushSliderEvent::Updated { value: next, fill, commit: false }
    }

    pub fn move_pointer(&mut self, pos: [f32; 2], viewport: [f32; 2]) -> BrushSliderEvent {
        let Some(c) = self.contact.as_mut() else { return BrushSliderEvent::None };
        c.moved = toolbar_slider_dragging(c.moved, [pos[0] - c.origin[0], pos[1] - c.origin[1]]);
        if !c.moved { return BrushSliderEvent::None; }
        let position = c.geometry.position_for_point(c.strip, viewport, pos);
        let Ok(r) = c.numeric.resolve(f64::from(c.value), NumericOperation::Position { position: f64::from(position) })
            else { return BrushSliderEvent::None };
        c.value = r.value as f32;
        c.fill = r.fill as f32;
        BrushSliderEvent::Updated { value: c.value, fill: c.fill, commit: false }
    }

    pub fn release(&mut self, pos: [f32; 2], viewport: [f32; 2]) -> BrushSliderEvent {
        self.move_pointer(pos, viewport);
        let Some(c) = self.contact.take() else { return BrushSliderEvent::None };
        if c.moved { self.preview_tile = None; }
        BrushSliderEvent::Updated { value: c.value, fill: c.fill, commit: true }
    }

    pub fn cancel(&mut self) -> BrushSliderEvent {
        self.preview_tile = None;
        self.contact.take().map_or(BrushSliderEvent::None, |c| BrushSliderEvent::Cancelled { origin_value: c.origin_value })
    }
}

pub struct BrushWedgeSlider<'a> {
    pub binding: ToolbarNumericBinding,
    pub geom: BrushSliderGeometry,
    pub tile_style: TileStyle,
    pub value_text: &'a str,
    pub unit: &'a str,
    pub title: &'a str,
    pub bookmarks: &'a [SliderBookmark],
    pub thumb_transform: TransformId,
    pub state: Interaction,
    pub cap_state: Interaction,
}

impl BrushWedgeSlider<'_> {
    pub fn paint<T, O>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &CapyTheme,
    ) -> BrushSliderGeometry {
        let geom = self.geom;
        let (m, c) = (&theme.metrics, &theme.palette);
        let disabled = self.state.contains(Interaction::DISABLED);
        let alpha_mul = if disabled { m.form.disabled_opacity } else { 1.0 };
        let scale = geom.scale;
        let paint = TOOLBAR_SLIDER_PAINT;
        let tr = geom.travel_rect;

        if !geom.cap_rect.is_empty() {
            self.paint_cap(ctx, theme, geom.cap_rect, disabled);
        }

        let track_length = if geom.vertical { geom.track_rect.height } else { geom.track_rect.width };
        let bare_fade = !geom.show_value && self.binding == ToolbarNumericBinding::BrushStrength;
        if track_length >= 16.0 * scale {
            super::number_row::paint_bar_track(ctx, theme, super::number_row::BarTrackFill {
                track: geom.bar_track_rect(theme),
                travel_origin: if geom.vertical { tr.max_y() } else { tr.x },
                vertical: geom.vertical,
                fill: 0.0,
                zero: None,
                thumb: (!bare_fade).then_some(self.thumb_transform),
                border: theme.high_contrast_border(),
                focus_ring: None,
                state: self.state,
            });
        }

        let (narrow, low, high) = match self.binding {
            ToolbarNumericBinding::BrushSize => (paint.narrow, WEDGE_ALPHA, WEDGE_ALPHA),
            ToolbarNumericBinding::BrushStrength => (paint.wide, OPACITY_LOW_ALPHA, OPACITY_HIGH_ALPHA),
        };
        let [tip, bend] = paint.tip.map(|v| v * scale);
        let travel = geom.travel_length();
        if !geom.show_value && track_length >= 16.0 * scale && travel > tip {
            let (start, shoulder) = if geom.vertical {
                let cx = tr.x + tr.width * 0.5;
                ([cx, tr.max_y()], [cx, tr.y + tip])
            } else {
                let cy = tr.y + tr.height * 0.5;
                ([tr.x, cy], [tr.max_x() - tip, cy])
            };
            ctx.polyline([
                PolylineVertex::new(start, 2.0 * narrow * scale, c.text.with_alpha(low * alpha_mul).0).with_cubic_cap(tip),
                PolylineVertex::new(shoulder, 2.0 * paint.wide * scale, c.text.with_alpha(high * alpha_mul).0).with_cubic_cap(tip + bend),
            ], false);
        }

        let [mark_across, mark_along] = paint.mark.map(|v| v * scale);
        for mark in self.bookmarks {
            let offset = if mark.selected { geom.thumb_offset(mark.fill as f32) }
                else { ctk::slider_thumb_offset(tr, geom.vertical, mark.fill as f32) };
            let tick = if geom.vertical {
                let cx = tr.x + tr.width * 0.5;
                let cy = tr.max_y() + offset[1];
                Rect::new(cx - mark_across * 0.5, cy - mark_along * 0.5, mark_across, mark_along)
            } else {
                let cx = tr.x + offset[0];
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
            c.thumb.with_alpha(m.form.disabled_opacity)
        } else {
            theme.state_tint(c.thumb, self.state, 0.0, 0.16)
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
                .radii(Radii::uniform(m.brush_thumb_radius * scale))
                .fill(thumb_fill)
                .border(thumb_border)
                .focus_ring(focus_ring)
                .finish();
        });

        geom
    }

    fn paint_cap<T, O>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &CapyTheme,
        cap: Rect,
        disabled: bool,
    ) {
        let (m, c) = (&theme.metrics, &theme.palette);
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
        if !self.geom.show_value { return; }
        let readout_metrics = toolbar_slider_readout_metrics(self.tile_style, if self.geom.vertical { Axis::Vertical } else { Axis::Horizontal }, self.value_text);
        let alpha = if disabled { m.form.disabled_opacity } else { 1.0 };
        let val_color = c.text.with_alpha(alpha);
        let unit_color = c.text.with_alpha(UNIT_ALPHA * alpha);
        let inset = readout_metrics.inset.min(cap.width * 0.2);
        let avail_w = (cap.width - inset * 2.0).max(8.0);
        let show_title = matches!(self.tile_style, TileStyle::MediumLabeled | TileStyle::Labeled)
            && !self.title.is_empty();

        let base_body = m.typography.body;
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
            content_h = (content_h - used).max(base_body.line_height);
        }

        let tabular_width = |style: TypeStyle| ctx.measure_styled_text(ctk_scene::TextMeasureRequest::new(
            self.value_text, ctk_scene::TextStyle::from(style).with_tabular_nums(true))).width.ceil();
        let has_unit = !self.unit.is_empty();
        let stacked = has_unit && readout_metrics.units_below;
        let gap = if has_unit { readout_metrics.gap } else { 0. };
        let value_width = tabular_width(base_body);
        let unit_width = ctx.measure_text(self.unit, base_body, None).width.ceil();
        let (width, height, fixed_x, fixed_y) = if stacked {
            (value_width.max(unit_width), 2. * base_body.line_height, 0., gap)
        } else { (value_width + unit_width, base_body.line_height, gap, 0.) };
        let fit = ((avail_w - fixed_x) / width.max(1.))
            .min((content_h - 2. * inset - fixed_y) / height.max(1.)).clamp(0.01, 1.);
        let val_style = TypeStyle { size: base_body.size * fit, line_height: (base_body.line_height * fit).ceil(), ..base_body };
        if stacked {
            let total_h = 2. * val_style.line_height + gap;
            let top = content_y + ((content_h - total_h) / 2.).floor();
            let val_r = Rect::new(cap.x + inset, top, avail_w, val_style.line_height);
            let unit_r = val_r.translate(0., val_style.line_height + gap);
            ctx.declare(val_r)
                .text(self.value_text, val_style, val_color, TextAlign::Center)
                .text_tabular_nums(true)
                .max_lines(Some(1))
                .finish();
            ctx.declare(unit_r)
                .text(self.unit, val_style, unit_color, TextAlign::Center)
                .max_lines(Some(1))
                .finish();
        } else if !self.unit.is_empty() {
            let val_w = tabular_width(val_style);
            let unit_w = ctx.measure_text(self.unit, val_style, None).width;
            let gap = readout_metrics.gap;
            let total_w = (val_w + gap + unit_w).min(avail_w);
            let start_x = cap.x + inset + (avail_w - total_w) * 0.5;
            let vy = content_y + (content_h - val_style.line_height) * 0.5;
            ctx.declare(Rect::new(start_x, vy, val_w.min(avail_w), val_style.line_height))
                .text(self.value_text, val_style, val_color, TextAlign::Start)
                .text_tabular_nums(true)
                .max_lines(Some(1))
                .finish();
            let ux = start_x + val_w + gap;
            if ux < cap.max_x() - inset {
                ctx.declare(Rect::new(ux, vy, (cap.max_x() - inset - ux).max(4.0), val_style.line_height))
                    .text(self.unit, val_style, unit_color, TextAlign::Start)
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
    pub stamp_texture: Option<(u64, u32, u32, f32, f32)>,
    pub bookmarked: bool,
    pub bookmark_state: Interaction,
    pub localizer: &'a Localizer,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushSliderPreviewLayout {
    pub card_rect: Rect,
    pub card_radius: f32,
    pub bookmark: PaintedButton,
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
        spec.stamp_texture.map_or(1.0, |(_, _, _, extent, _)| extent),
        spec.stamp_texture.map_or(1.0, |(_, _, _, _, view_scale)| view_scale),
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
    if let Some((tex, _, _, _, _)) = spec.stamp_texture {
        ctx.with_clip(vp, radii, |ctx| {
            ctx.declare(stamp)
                .image(tex, [0.0, 0.0, 1.0, 1.0], c.text.with_alpha(preview.opacity))
                .finish();
        });
    }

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
    let bm_icon = if spec.bookmarked { "layer-minus-symbolic" } else { "layer-plus-symbolic" };
    let bookmark = Button::new(CapyButton::ToggleChip, bm)
        .icon(bm_icon)
        .icon_size(preview.icon)
        .radius(preview.radius)
        .state(spec.bookmark_state.with(Interaction::SELECTED, spec.bookmarked))
        .paint_declared(ctx, theme);

    Some(BrushSliderPreviewLayout { card_rect: card, card_radius: preview.radius, bookmark })
}

pub fn toolbar_binding_value(
    binding: ToolbarNumericBinding,
    tool_settings: &[ToolSetting],
    diameter: f32,
    opacity: f32,
) -> f32 {
    let fallback = match binding {
        ToolbarNumericBinding::BrushSize => diameter,
        ToolbarNumericBinding::BrushStrength => opacity,
    };
    binding.bound_setting(tool_settings).map_or(fallback, |setting| setting.value)
}

pub fn bookmark_values_for(
    settings: &Settings,
    preset: u32,
    binding: ToolbarNumericBinding,
) -> Vec<f32> {
    let key = preset.to_string();
    settings
        .slider_bookmarks
        .get(&key)
        .map_or_else(Vec::new, |marks| marks.values(&binding).to_vec())
}

pub fn slider_bookmarks_for(
    settings: &Settings,
    preset: u32,
    binding: ToolbarNumericBinding,
    current: f32,
) -> Vec<SliderBookmark> {
    let key = preset.to_string();
    settings
        .slider_bookmarks
        .get(&key)
        .map_or_else(Vec::new, |marks| marks.view(&binding, Some(current)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::capture;
    use ctk_scene::DrawCmd;
    use layer_ui::UiLanguage;

    #[test]
    fn only_standalone_brush_sliders_fit_the_cross_axis() {
        let rect = Rect::new(0., 0., 72., 200.);
        let geometry = |mount| BrushSliderGeometry::compute(rect, Axis::Vertical, TileStyle::Small,
            ToolbarSliderStyle::default(), mount);
        let native = TOOLBAR_SLIDER_PAINT.thumb;
        assert_eq!(geometry(BrushSliderMount::Tile).thumb_size(), [native[1], native[0]]);
        assert_eq!(geometry(BrushSliderMount::Tile).cap_rect.height, 8.);
        assert!(geometry(BrushSliderMount::Standalone).cap_rect.is_empty());
        let scale = toolbar_slider_scale(rect.width);
        assert_eq!(geometry(BrushSliderMount::Standalone).thumb_size(), [native[1] * scale, native[0] * scale]);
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
            BrushSliderMount::Tile,
        );
        let loc = Localizer::shared(UiLanguage::English);
        let mut state = BrushSliderState::new();
        let center = [26.0, geom.travel_rect.y + geom.travel_rect.height * 0.5];
        let down = state.begin(
            BrushSliderTile { id: 1, binding: ToolbarNumericBinding::BrushSize }, ToolbarNumericBinding::BrushSize.numeric(), (), center, [1200.0, 800.0], 18.0, 0.35, strip, geom, &[], &loc,
        );
        assert!(matches!(down, BrushSliderEvent::Updated { value, commit: false, .. } if (value - 32.0).abs() < 1e-2));
        assert_eq!(state.move_pointer([26.0, center[1] - 2.0], [1200.0, 800.0]), BrushSliderEvent::None);
        assert!(matches!(
            state.move_pointer([26.0, center[1] - 30.0], [1200.0, 800.0]),
            BrushSliderEvent::Updated { commit: false, .. }
        ));
        let top = geom.travel_rect.y;
        let near = geom.position_for_point(strip, [1200.0, 800.0], [26.0, top]);
        let far = geom.position_for_point(strip, [1200.0, 800.0], [320.0, top]);
        assert_eq!(near, 1.0);
        assert!((far - (800.0 - top) / 800.0).abs() < 1e-3);
        assert_eq!(state.cancel(), BrushSliderEvent::Cancelled { origin_value: 18.0 });
        state.begin(BrushSliderTile { id: 1, binding: ToolbarNumericBinding::BrushSize }, ToolbarNumericBinding::BrushSize.numeric(), (), center, [1200.0, 800.0], 18.0, 0.35,
            strip, geom, &[], &loc);
        assert!(matches!(state.release([26.0, center[1] - 30.0], [1200.0, 800.0]),
            BrushSliderEvent::Updated { value, commit: true, .. } if value > 32.0));
        assert!(!state.shows_preview(), "a final release past slop is a drag even if motion was coalesced");

        let mut tap_state = BrushSliderState::new();
        let mark_val = 40.0_f32;
        let mark_fill = ToolbarNumericBinding::BrushSize
            .numeric()
            .resolve(f64::from(mark_val), NumericOperation::Format)
            .unwrap()
            .fill as f32;
        let mark_y = geom.travel_rect.max_y() - geom.travel_rect.height * mark_fill;
        let down_snap = tap_state.begin(
            BrushSliderTile { id: 2, binding: ToolbarNumericBinding::BrushSize }, ToolbarNumericBinding::BrushSize.numeric(), (), [26.0, mark_y + 4.0], [1200.0, 800.0],
            10.0, 0.1, strip, geom, &[mark_val], &loc,
        );
        assert!(matches!(down_snap, BrushSliderEvent::Updated { value, commit: false, .. } if (value - mark_val).abs() < 1e-3));
        let snapped = tap_state.release([26.0, mark_y + 4.0], [1200.0, 800.0]);
        assert!(matches!(snapped, BrushSliderEvent::Updated { value, commit: true, .. } if (value - mark_val).abs() < 1e-3));
        assert!(tap_state.shows_preview());
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn sketch_brush_tracks_paint_only_between_the_native_cubic_tips() {
        let extent = [80, 660];
        let theme = CapyTheme::dark_default();
        let (_, mut commands) = capture(extent.map(|v| v as f32), |ctx| {
            for (binding, y) in [(ToolbarNumericBinding::BrushSize, 161.), (ToolbarNumericBinding::BrushStrength, 441.)] {
                let geom = BrushSliderGeometry::compute(Rect::new(6., y, 54., 222.), Axis::Vertical,
                    TileStyle::Small, ToolbarSliderStyle { show_value: false, expand: false }, BrushSliderMount::Tile);
                BrushWedgeSlider { binding, geom, tile_style: TileStyle::Small, value_text: "", unit: "", title: "",
                    bookmarks: &[], thumb_transform: TransformId::ROOT, state: Interaction::NONE, cap_state: Interaction::NONE,
                }.paint(ctx, &theme);
            }
        });
        commands.retain(|cmd| matches!(cmd, DrawCmd::Polyline { .. } | DrawCmd::FillQuad(_)));
        let rgba = crate::color_shaders::gpu_tests::render_draw_commands(extent, commands);
        let alpha = |x: usize, y: usize| rgba[(y * extent[0] as usize + x) * 4 + 3];
        for (y, end) in [(177, 369), (457, 649)] {
            assert_eq!(alpha(33, y - 1), 0, "paint above the wide tip at {y}");
            assert!(alpha(33, y) > 0 && alpha(25, y) == 0, "wide tip contour at {y}");
            assert!(alpha(25, y + 4) > 0, "wide shoulder at {y}");
            assert!(alpha(33, end - 1) > 0 && alpha(33, end + 1) == 0, "narrow tip at {end}");
        }
    }

    #[test]
    fn brush_wedge_and_opacity_gradient_paint_from_shared_constants() {
        let theme = CapyTheme::dark_default();
        let rect = Rect::new(0.0, 0.0, 36.0, 220.0);
        let marks = [SliderBookmark { value: 24.0, fill: 0.5, selected: false }];

        let (geom, size_cmds) = capture([400.0, 400.0], |ctx| {
            BrushWedgeSlider {
                binding: ToolbarNumericBinding::BrushSize,
                geom: BrushSliderGeometry::compute(rect, Axis::Vertical, TileStyle::Small, ToolbarSliderStyle { show_value: true, expand: false }, BrushSliderMount::Tile),
                tile_style: TileStyle::Small,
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
        let bar = geom.bar_track_rect(&theme);
        assert_eq!(bar.width, 26.0);
        assert_eq!(bar.x, geom.track_rect.x + (geom.track_rect.width - 26.0) * 0.5);
        assert!(size_cmds.iter().any(|c| matches!(*c, DrawCmd::QuadSdf { rect, clip: None, .. } if rect == bar)), "capped track paints centered 26 px bar trough");
        assert!(size_cmds.iter().any(|c| matches!(*c, DrawCmd::QuadSdf { rect, clip: Some(_), .. } if rect.y == geom.travel_rect.max_y() && rect.height == bar.height)), "vertical bar fill grows upward from travel max_y");
        assert!(!size_cmds.iter().any(|c| matches!(c, DrawCmd::Polyline { .. })), "capped track with readout omits bare-track wedge cue");
        let [tw, th] = geom.thumb_size();
        assert_eq!([tw, th], [TOOLBAR_SLIDER_PAINT.thumb[1], TOOLBAR_SLIDER_PAINT.thumb[0]]);
        assert!(size_cmds.iter().any(|c| matches!(*c, DrawCmd::QuadSdf { rect, radii, shape: ctk_scene::ShapeKind::Squircle, .. }
            if [rect.width, rect.height] == [tw, th] && radii.clamped(tw, th) == Radii::uniform(th * 0.5))));
        let (_, hovered) = capture([400.0, 400.0], |ctx| {
            BrushWedgeSlider {
                binding: ToolbarNumericBinding::BrushSize, geom, tile_style: TileStyle::Small, value_text: "24", unit: "px", title: "Size",
                bookmarks: &marks, thumb_transform: TransformId::ROOT, state: Interaction::HOVER, cap_state: Interaction::default(),
            }
            .paint(ctx, &theme)
        });
        assert!(hovered.iter().any(|c| matches!(*c, DrawCmd::QuadSdf { rect, fill, .. } if [rect.width, rect.height] == [tw, th] && fill == theme.palette.thumb.0)),
            "GTK's brush track thumb keeps its fill under the pointer");

        let (bare_geom, bare_size_cmds) = capture([400.0, 400.0], |ctx| {
            BrushWedgeSlider {
                binding: ToolbarNumericBinding::BrushSize,
                geom: BrushSliderGeometry::compute(Rect::new(0.0, 0.0, 72.0, 220.0), Axis::Vertical, TileStyle::Large, ToolbarSliderStyle { show_value: false, expand: false }, BrushSliderMount::Tile),
                tile_style: TileStyle::Large,
                value_text: "",
                unit: "",
                title: "Size",
                bookmarks: &marks,
                thumb_transform: TransformId::ROOT,
                state: Interaction::default(),
                cap_state: Interaction::default(),
            }
            .paint(ctx, &theme)
        });
        assert_eq!(bare_geom.bar_track_rect(&theme).width, 26.0, "Large tile caps bar track at 26 px");
        assert!(bare_size_cmds.iter().any(|c| matches!(c, DrawCmd::Polyline { .. })), "bare size track retains taper cue");

        let (op_geom, op_cmds) = capture([400.0, 400.0], |ctx| {
            BrushWedgeSlider {
                binding: ToolbarNumericBinding::BrushStrength,
                geom: BrushSliderGeometry::compute(Rect::new(0.0, 0.0, 220.0, 36.0), Axis::Horizontal, TileStyle::Small, ToolbarSliderStyle { show_value: false, expand: false }, BrushSliderMount::Tile),
                tile_style: TileStyle::Small,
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
        let op_bar = op_geom.bar_track_rect(&theme);
        assert_eq!(op_bar.height, 26.0);
        assert!(op_cmds.iter().any(|c| matches!(*c, DrawCmd::QuadSdf { rect, clip: None, .. } if rect == op_bar)), "bare strength track paints uniform bar backing");
        assert!(!op_cmds.iter().any(|c| matches!(*c, DrawCmd::QuadSdf { clip: Some(_), .. })), "bare strength track omits stepped fill behind fade");
        assert!(op_cmds.iter().any(|c| matches!(c, DrawCmd::Polyline { vertices, .. }
            if vertices[0].color[3] == OPACITY_LOW_ALPHA && vertices[1].color[3] == OPACITY_HIGH_ALPHA)));

        let (capped_op_geom, capped_op_cmds) = capture([400.0, 400.0], |ctx| {
            BrushWedgeSlider {
                binding: ToolbarNumericBinding::BrushStrength,
                geom: BrushSliderGeometry::compute(Rect::new(0.0, 0.0, 220.0, 36.0), Axis::Horizontal, TileStyle::Small, ToolbarSliderStyle { show_value: true, expand: false }, BrushSliderMount::Tile),
                tile_style: TileStyle::Small,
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
        let capped_op_bar = capped_op_geom.bar_track_rect(&theme);
        assert!(capped_op_cmds.iter().any(|c| matches!(*c, DrawCmd::QuadSdf { rect, clip: Some(_), .. } if rect.x == capped_op_geom.travel_rect.x - capped_op_bar.width && rect.width == capped_op_bar.width)), "capped horizontal strength fill grows right from travel x");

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
                    stamp_texture: Some((777, 128, 128, 32.0, 1.0)),
                    bookmarked: true,
                    bookmark_state: Interaction::default(),
                    localizer: &loc,
                },
            )
            .expect("preview layout")
        });
        assert!(preview_layout.card_rect.x > 48.0);
        assert!(!preview_layout.bookmark.rect.is_empty());
        assert_eq!(preview_layout.bookmark.shape, ctk_scene::ShapeKind::Squircle);
        assert_eq!(preview_layout.bookmark.radii, Radii::uniform(preview_layout.card_radius));
        assert!(preview_cmds.iter().any(|c| matches!(c, DrawCmd::Image { texture_id: 777, .. })));
    }

    #[test]
    fn bare_strength_fade_rises_across_the_thumb_in_light_dark_and_high_contrast() {
        let mut light_hc = CapyTheme::light_default();
        light_hc.high_contrast = true;
        let mut dark_hc = CapyTheme::dark_default();
        dark_hc.high_contrast = true;
        let geom = BrushSliderGeometry::compute(
            Rect::new(0.0, 0.0, 220.0, 36.0),
            Axis::Horizontal,
            TileStyle::Small,
            ToolbarSliderStyle { show_value: false, expand: false },
            BrushSliderMount::Tile,
        );
        let pool = ctk::StableTransformPool::<u8>::new();
        struct Probe<F>(Option<F>);
        impl<F: FnOnce(&mut PaintCtx<'_, (), u8>)> ctk::Component for Probe<F> {
            type Key = u8;
            type BuildCtx<'a> = ();
            type EventCtx<'a> = ();
            type Target = ();
            type Msg = ();
            fn key(&self) -> u8 { 0 }
            fn build(&mut self, _: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, (), u8>) {
                if let Some(f) = self.0.take() { f(out); }
            }
        }

        for theme in [CapyTheme::light_default(), CapyTheme::dark_default(), light_hc, dark_hc] {
            let mut comps = ctk::Components::new();
            comps.push(Probe(Some(|ctx: &mut PaintCtx<'_, (), u8>| {
                let thumb = ctx.alloc_transform(&pool, 1, geom.thumb_offset(0.5), [1.0, 1.0]);
                BrushWedgeSlider {
                    binding: ToolbarNumericBinding::BrushStrength,
                    geom,
                    tile_style: TileStyle::Small,
                    value_text: "",
                    unit: "",
                    title: "Strength",
                    bookmarks: &[],
                    thumb_transform: thumb,
                    state: Interaction::NONE,
                    cap_state: Interaction::NONE,
                }
                .paint(ctx, &theme);
            })));
            let mut assembly = ctk::SceneAssembly::new(ctk_scene::TransformTree::new(), [240.0, 48.0], 1.0, 0.0);
            let mut target = assembly.splice_target();
            comps.build_scene(&(), [240.0, 48.0], 1.0, &mut target);
            assembly.transforms.resolve();

            let (start_x, end_x, cy) = assembly.list.commands.iter().find_map(|cmd| match cmd {
                DrawCmd::Polyline { vertices, .. } if vertices.len() == 2 => {
                    Some((vertices[0].pos[0], vertices[1].pos[0], vertices[0].pos[1]))
                }
                _ => None,
            }).expect("bare strength fade polyline");

            let sample = |t: f32| -> f32 {
                let x = start_x + (end_x - start_x) * t;
                let mut acc = 0.0_f32;
                for cmd in &assembly.list.commands {
                    match cmd {
                        DrawCmd::QuadSdf { rect, fill, transform, clip, .. } if fill[3] > 0.0 => {
                            let mut world = assembly.transforms.transform_rect(*transform, *rect);
                            if let Some(cid) = clip
                                && let Some((clip_rect, _)) = assembly.clips.resolved(*cid, &assembly.transforms)
                            {
                                world = world.intersect(clip_rect);
                            }
                            if world.contains([x, cy]) {
                                acc += fill[3] * (1.0 - acc);
                            }
                        }
                        DrawCmd::Polyline { vertices, .. } if vertices.len() == 2 => {
                            let u = ((x - vertices[0].pos[0]) / (vertices[1].pos[0] - vertices[0].pos[0])).clamp(0.0, 1.0);
                            let a = vertices[0].color[3] + (vertices[1].color[3] - vertices[0].color[3]) * u;
                            acc += a * (1.0 - acc);
                        }
                        _ => {}
                    }
                }
                acc
            };

            let at_40 = sample(0.40);
            let at_60 = sample(0.60);
            assert!(
                at_60 > at_40,
                "strength fade must rise from 40% ({at_40:.4}) to 60% ({at_60:.4}) dark={} hc={}",
                theme.palette.dark, theme.high_contrast,
            );
        }
    }
}
