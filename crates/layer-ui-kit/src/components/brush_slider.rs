use ctk::{Border, Button, FocusRing, Interaction, PaintCtx, PaintedButton, TypeStyle};
use ctk_scene::{
    Color, Edges, FillStyle, GlassMode, GradientStops, PolylineVertex, Radii, Rect, TextAlign,
    TransformId,
};
use layer_ui::{
    Axis, Edge, Localizer, NumericControl, NumericOperation, PhoneLayout, Settings, SliderBookmark,
    TOOLBAR_SLIDER_PAINT, TileStyle, ToolSetting, ToolbarContext, ToolbarControl,
    ToolbarNumericBinding, ToolbarSliderStretch, ToolbarSliderStyle, slider_bookmark_value,
    slider_preview_layout, toolbar_slider_dragging, toolbar_slider_preview_placement,
    toolbar_slider_readout_metrics, toolbar_slider_scale, toolbar_slider_stretch,
    toolbar_slider_styled_layout,
};

use crate::theme::{CAPY_METRICS, CapyButton, CapyTheme, bounds_to_rect, rect_to_bounds};

const WEDGE_ALPHA: f32 = 0.22;
const OPACITY_LOW_ALPHA: f32 = 0.06;
const OPACITY_HIGH_ALPHA: f32 = 0.28;
const THUMB_BORDER_ALPHA: f32 = 0.6;
const FROST_THUMB_ALPHA_SCALE: [f32; 2] = [0.72, 0.62];
const FROST_THUMB_ALPHA_RANGE: [f32; 2] = [0.40, 0.72];
const FROST_THUMB_PRESS_BOOST: f32 = 0.12;
const FROST_THUMB_PRESS_MAX: f32 = 0.84;
const FROST_THUMB_OUTER_BORDER_ALPHA: [f32; 2] = [0.34, 0.28];
const FROST_THUMB_RIM_ALPHA: [f32; 2] = [0.72, 0.56];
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

    pub fn stretch_factor(&self, strip_rect: Rect, viewport: [f32; 2], pos: [f32; 2]) -> f32 {
        let (band, extent) = if self.vertical {
            ([strip_rect.x, strip_rect.max_x()], viewport[1].max(1.0))
        } else {
            ([strip_rect.y, strip_rect.max_y()], viewport[0].max(1.0))
        };
        let cross = if self.vertical { pos[0] } else { pos[1] };
        let distance = (band[0] - cross).max(cross - band[1]).max(0.0);
        let u = (distance / self.stretch_distance.max(1.0)).clamp(0.0, 1.0);
        let t = u * u * (3.0 - 2.0 * u);
        let travel = self.travel_length().max(1.0);
        let spread = travel.max(extent);
        (travel + (spread - travel) * t) / travel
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

#[derive(Clone, Debug)]
pub struct BrushSliderContactSpec<K> {
    pub tile: BrushSliderTile,
    pub numeric: NumericControl,
    pub target: K,
    pub pos: [f32; 2],
    pub value: f32,
    pub fill: f32,
    pub strip: Rect,
    pub geometry: BrushSliderGeometry,
}

struct BrushSliderContact<K> {
    tile: BrushSliderTile,
    numeric: NumericControl,
    target: K,
    origin: [f32; 2],
    last_pos: [f32; 2],
    origin_value: f32,
    relative_fill: f32,
    value: f32,
    fill: f32,
    moved: bool,
    relative: bool,
    peek_on_tap: bool,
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
    pub fn is_relative(&self) -> bool { self.contact.as_ref().is_some_and(|c| c.relative) }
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
        self.contact = Some(BrushSliderContact {
            tile,
            numeric,
            target,
            origin: pos,
            last_pos: pos,
            origin_value: value,
            relative_fill: fill,
            value: next,
            fill,
            moved: false,
            relative: false,
            peek_on_tap: false,
            strip,
            geometry,
        });
        BrushSliderEvent::Updated { value: next, fill, commit: false }
    }

    fn start_relative_contact(&mut self, spec: BrushSliderContactSpec<K>, peek_on_tap: bool) {
        self.open_preview(spec.tile.id);
        let initial_fill = spec
            .numeric
            .resolve(f64::from(spec.value), NumericOperation::Format)
            .map_or(spec.fill.clamp(0.0, 1.0), |r| (r.fill as f32).clamp(0.0, 1.0));
        self.contact = Some(BrushSliderContact {
            tile: spec.tile,
            numeric: spec.numeric,
            target: spec.target,
            origin: spec.pos,
            last_pos: spec.pos,
            origin_value: spec.value,
            relative_fill: initial_fill,
            value: spec.value,
            fill: initial_fill,
            moved: false,
            relative: true,
            peek_on_tap,
            strip: spec.strip,
            geometry: spec.geometry,
        });
    }

    pub fn begin_relative(&mut self, spec: BrushSliderContactSpec<K>) {
        self.start_relative_contact(spec, false);
    }

    pub fn begin_relative_rail(&mut self, spec: BrushSliderContactSpec<K>) {
        self.start_relative_contact(spec, true);
    }

    pub fn move_pointer(&mut self, pos: [f32; 2], viewport: [f32; 2]) -> BrushSliderEvent {
        let Some(c) = self.contact.as_mut() else { return BrushSliderEvent::None };
        c.moved = toolbar_slider_dragging(c.moved, [pos[0] - c.origin[0], pos[1] - c.origin[1]]);
        if !c.moved { return BrushSliderEvent::None; }
        let position = if c.relative {
            let step_along = if c.geometry.vertical {
                c.last_pos[1] - pos[1]
            } else {
                pos[0] - c.last_pos[0]
            };
            c.last_pos = pos;
            let stretch_length = c.geometry.travel_length().max(1.0)
                * c.geometry.stretch_factor(c.strip, viewport, pos);
            c.relative_fill = (c.relative_fill + step_along / stretch_length).clamp(0.0, 1.0);
            c.relative_fill
        } else {
            c.last_pos = pos;
            c.geometry.position_for_point(c.strip, viewport, pos)
        };
        let Ok(r) = c.numeric.resolve(f64::from(c.value), NumericOperation::Position { position: f64::from(position) })
            else { return BrushSliderEvent::None };
        c.value = r.value as f32;
        c.fill = r.fill as f32;
        BrushSliderEvent::Updated { value: c.value, fill: c.fill, commit: false }
    }

    pub fn release(&mut self, pos: [f32; 2], viewport: [f32; 2]) -> BrushSliderEvent {
        self.move_pointer(pos, viewport);
        let Some(c) = self.contact.take() else { return BrushSliderEvent::None };
        if c.relative {
            if !c.moved {
                self.preview_tile = c.peek_on_tap.then_some(c.tile.id);
                return BrushSliderEvent::None;
            }
            self.preview_tile = None;
        } else if c.moved {
            self.preview_tile = None;
        }
        BrushSliderEvent::Updated { value: c.value, fill: c.fill, commit: true }
    }

    pub fn cancel(&mut self) -> BrushSliderEvent {
        self.preview_tile = None;
        self.contact
            .take()
            .map_or(BrushSliderEvent::None, |c| BrushSliderEvent::Cancelled { origin_value: c.origin_value })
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
        self.paint_inner(ctx, theme, false)
    }

    fn paint_inner<T, O>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &CapyTheme,
        phone_channel: bool,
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

        let (narrow, low, high) = if phone_channel {
            let ch = m.phone_slider_channel;
            match self.binding {
                ToolbarNumericBinding::BrushSize => {
                    let a = ch.size_alpha(c.dark);
                    (paint.narrow, a, a)
                }
                ToolbarNumericBinding::BrushStrength => {
                    let (lo, hi) = ch.strength_alphas(c.dark);
                    (paint.wide, lo, hi)
                }
            }
        } else {
            match self.binding {
                ToolbarNumericBinding::BrushSize => (paint.narrow, WEDGE_ALPHA, WEDGE_ALPHA),
                ToolbarNumericBinding::BrushStrength => (paint.wide, OPACITY_LOW_ALPHA, OPACITY_HIGH_ALPHA),
            }
        };
        let [tip, bend] = paint.tip.map(|v| v * scale);
        let travel = geom.travel_length();
        let track_length = if geom.vertical { geom.track_rect.height } else { geom.track_rect.width };
        if track_length >= 16.0 * scale && travel > tip {
            let (start, shoulder) = if geom.vertical {
                let cx = tr.x + tr.width * 0.5;
                ([cx, tr.max_y()], [cx, tr.y + tip])
            } else {
                let cy = tr.y + tr.height * 0.5;
                ([tr.x, cy], [tr.max_x() - tip, cy])
            };
            if phone_channel {
                let ch = m.phone_slider_channel;
                let expand = ch.backing_expand;
                let edge_base = if c.dark { c.marker_outer_ring } else { c.marker_inner_ring };
                let backing = edge_base.with_alpha(ch.backing_alpha(c.dark) * alpha_mul).0;
                ctx.polyline([
                    PolylineVertex::new(start, 2.0 * (narrow * scale + expand), backing).with_cubic_cap(tip + expand),
                    PolylineVertex::new(shoulder, 2.0 * (paint.wide * scale + expand), backing).with_cubic_cap(tip + bend + expand),
                ], false);
            }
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
        let radius = m.brush_thumb_radius * scale;
        let focus_ring = self.state.contains(Interaction::FOCUS_VISIBLE).then_some(FocusRing {
            color: if theme.high_contrast { c.text } else { c.accent },
            width: m.border.thumb,
            offset: 2.0,
        });
        let frosted = !theme.high_contrast && c.header_glass.is_some();
        if frosted {
            let dark = usize::from(c.dark);
            let mut frost_alpha = (c.surface.0[3] * FROST_THUMB_ALPHA_SCALE[dark])
                .clamp(FROST_THUMB_ALPHA_RANGE[0], FROST_THUMB_ALPHA_RANGE[1]);
            let base_color = if disabled {
                c.thumb
            } else {
                if self.state.contains(Interaction::PRESSED) {
                    frost_alpha = (frost_alpha + FROST_THUMB_PRESS_BOOST).min(FROST_THUMB_PRESS_MAX);
                }
                theme.state_tint(c.thumb, self.state, 0.0, 0.16)
            };
            let thumb_fill = base_color.with_alpha(frost_alpha * alpha_mul);
            let outer_ink = if c.dark { c.shadow } else { c.text };
            let bw = m.border.standard;
            let thumb_border = Border::new(
                outer_ink.with_alpha(FROST_THUMB_OUTER_BORDER_ALPHA[dark] * alpha_mul),
                bw,
            );
            let inner_rim = Border::new(
                Color::WHITE.with_alpha(FROST_THUMB_RIM_ALPHA[dark] * alpha_mul),
                bw,
            );
            let inner_rect = base_thumb.inset(Edges::all(bw));
            ctx.with_transform(self.thumb_transform, |ctx| {
                ctx.declare(base_thumb)
                    .radii(Radii::uniform(radius))
                    .glass(thumb_fill, GlassMode::CanvasBlur)
                    .border(thumb_border)
                    .focus_ring(focus_ring)
                    .finish();
                if !inner_rect.is_empty() {
                    ctx.declare(inner_rect)
                        .radii(Radii::uniform((radius - bw).max(0.0)))
                        .border(inner_rim)
                        .finish();
                }
            });
        } else {
            let thumb_fill = if disabled {
                c.thumb.with_alpha(m.form.disabled_opacity)
            } else {
                theme.state_tint(c.thumb, self.state, 0.0, 0.16)
            };
            let thumb_border = Border::new(
                c.text.with_alpha(THUMB_BORDER_ALPHA * alpha_mul),
                m.border.standard,
            );
            ctx.with_transform(self.thumb_transform, |ctx| {
                ctx.declare(base_thumb)
                    .radii(Radii::uniform(radius))
                    .fill(thumb_fill)
                    .border(thumb_border)
                    .focus_ring(focus_ring)
                    .finish();
            });
        }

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

pub const PHONE_SLIDER_TOUCH_HIT: f32 = layer_ui::PHONE_SLIDER_TOUCH_HIT;
pub const PHONE_SLIDER_PEEK_HOLD_NS: u64 = 1_200_000_000;
pub const PHONE_SLIDER_SHEET_HIDE_PROGRESS: f32 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhoneEdgeSliderHit {
    Thumb,
    Track,
}

pub struct PhoneEdgeSliderSpec<'a> {
    pub rect: Rect,
    pub safe_rect: Rect,
    pub binding: ToolbarNumericBinding,
    pub fill: f32,
    pub stretch_distance: f32,
    pub bookmarks: &'a [SliderBookmark],
    pub thumb_transform: TransformId,
    pub state: Interaction,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhoneEdgeSliderLayout {
    pub geometry: BrushSliderGeometry,
    pub drawn_thumb: Rect,
    pub touch_thumb_hit: Rect,
    pub track_peek_hit: Rect,
}

impl PhoneEdgeSliderLayout {
    pub fn compute(rect: Rect, safe_rect: Rect, fill: f32, stretch_distance: f32) -> Self {
        let geometry = BrushSliderGeometry {
            stretch_distance,
            ..BrushSliderGeometry::compute(
                rect,
                Axis::Vertical,
                TileStyle::Medium,
                ToolbarSliderStyle::default(),
                BrushSliderMount::Standalone,
            )
        };
        let hit = PhoneLayout::edge_slider_hit_geometry(
            crate::rect_to_bounds(rect),
            crate::rect_to_bounds(safe_rect),
            fill,
        );
        Self {
            geometry,
            drawn_thumb: crate::bounds_to_rect(hit.drawn_thumb),
            touch_thumb_hit: crate::bounds_to_rect(hit.touch_thumb_hit),
            track_peek_hit: crate::bounds_to_rect(hit.track_hit),
        }
    }

    pub fn thumb_hit(&self, kind: layer_ui::PointerKind) -> Rect {
        match kind {
            layer_ui::PointerKind::Touch => self.touch_thumb_hit,
            layer_ui::PointerKind::Pen | layer_ui::PointerKind::Mouse => self.drawn_thumb,
        }
    }

    pub fn hit_for_source(&self, source: ctk::PointerSource) -> Rect {
        let kind = crate::pointer_kind(source).unwrap_or(layer_ui::PointerKind::Touch);
        self.thumb_hit(kind)
    }

    pub fn hit_test(&self, source: ctk::PointerSource, point: [f32; 2]) -> Option<PhoneEdgeSliderHit> {
        if self.hit_for_source(source).contains(point) {
            Some(PhoneEdgeSliderHit::Thumb)
        } else if self.track_peek_hit.contains(point) {
            Some(PhoneEdgeSliderHit::Track)
        } else {
            None
        }
    }

    pub fn with_rest_envelope(&self, rest: &Self) -> Self {
        let union_non_empty = |a: Rect, b: Rect| {
            if a.is_empty() { b } else if b.is_empty() { a } else { a.union(b) }
        };
        Self {
            geometry: self.geometry,
            drawn_thumb: union_non_empty(self.drawn_thumb, rest.drawn_thumb),
            touch_thumb_hit: union_non_empty(self.touch_thumb_hit, rest.touch_thumb_hit),
            track_peek_hit: union_non_empty(self.track_peek_hit, rest.track_peek_hit),
        }
    }
}

pub struct PhoneEdgeSliderController<K = ToolbarContext> {
    slider: BrushSliderState<K>,
    reveals: [ctk::EdgeReveal; 2],
    peek_deadline_ns: [Option<u64>; 2],
    keyboard_focus: [bool; 2],
}

impl<K: Copy> Default for PhoneEdgeSliderController<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Copy> PhoneEdgeSliderController<K> {
    pub fn new() -> Self {
        Self {
            slider: BrushSliderState::new(),
            reveals: [ctk::EdgeReveal::new(false); 2],
            peek_deadline_ns: [None; 2],
            keyboard_focus: [false; 2],
        }
    }

    pub fn slider(&self) -> &BrushSliderState<K> {
        &self.slider
    }

    pub fn slider_mut(&mut self) -> &mut BrushSliderState<K> {
        &mut self.slider
    }

    pub fn is_dragging(&self) -> bool {
        self.slider.is_dragging()
    }

    pub fn target(&self) -> Option<(BrushSliderTile, K)> {
        self.slider.target()
    }

    pub fn reveal_settle(&self, index: usize) -> ctk::DragSettle {
        self.reveals
            .get(index)
            .map_or_else(|| ctk::DragSettle::at(0.0), ctk::EdgeReveal::settle)
    }

    pub fn is_settling(&self, now_ns: u64) -> bool {
        self.reveals.iter().any(|r| r.settling(now_ns))
    }

    pub fn next_deadline_ns(&self) -> Option<u64> {
        self.peek_deadline_ns.into_iter().flatten().min()
    }

    pub fn wake_at_ns(&self) -> Option<u64> {
        self.next_deadline_ns()
    }

    pub fn opacity(sliders_visible: bool, sheet_progress: f32) -> f32 {
        if sliders_visible {
            (1.0 - sheet_progress).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    pub fn is_revealed_or_peeking(&self, index: usize, now_ns: u64) -> bool {
        index < 2
            && (self.peek_deadline_ns[index].is_some()
                || self.reveals[index].is_open()
                || self.reveal_progress(index, now_ns) > 0.01)
    }

    pub fn hit_test_press(
        &self,
        layouts: &[PhoneEdgeSliderLayout; 2],
        rest_layouts: &[PhoneEdgeSliderLayout; 2],
        source: ctk::PointerSource,
        point: [f32; 2],
        now_ns: u64,
    ) -> Option<(usize, PhoneEdgeSliderHit)> {
        let envelopes = [
            layouts[0].with_rest_envelope(&rest_layouts[0]),
            layouts[1].with_rest_envelope(&rest_layouts[1]),
        ];
        for (index, layout) in envelopes.iter().enumerate() {
            if layout.hit_for_source(source).contains(point) {
                return Some((index, PhoneEdgeSliderHit::Thumb));
            }
        }
        for (index, layout) in envelopes.iter().enumerate() {
            if layout.track_peek_hit.contains(point) {
                let kind = if self.is_revealed_or_peeking(index, now_ns) {
                    PhoneEdgeSliderHit::Thumb
                } else {
                    PhoneEdgeSliderHit::Track
                };
                return Some((index, kind));
            }
        }
        None
    }

    pub fn hit_test_sliders(
        layouts: &[PhoneEdgeSliderLayout; 2],
        source: ctk::PointerSource,
        point: [f32; 2],
    ) -> Option<(usize, PhoneEdgeSliderHit)> {
        for (index, layout) in layouts.iter().enumerate() {
            if layout.hit_for_source(source).contains(point) {
                return Some((index, PhoneEdgeSliderHit::Thumb));
            }
        }
        for (index, layout) in layouts.iter().enumerate() {
            if layout.track_peek_hit.contains(point) {
                return Some((index, PhoneEdgeSliderHit::Track));
            }
        }
        None
    }

    fn is_contact_on(&self, index: usize) -> bool {
        self.slider
            .target()
            .is_some_and(|(tile, _)| tile.id as usize == index)
    }

    fn set_reveal(&mut self, index: usize, open: bool, now_ns: u64, reduced: bool) {
        let Some(reveal) = self.reveals.get_mut(index) else { return };
        if reveal.is_open() != open {
            let spring = if open {
                CAPY_METRICS.phone_motion.edge_slider_in
            } else {
                CAPY_METRICS.phone_motion.edge_slider_out
            };
            reveal.set_open(open, spring, now_ns, reduced);
        }
    }

    fn reveal_active(&mut self, active: Option<usize>, now_ns: u64, reduced: bool) {
        for i in 0..2 {
            let open = active == Some(i) || self.is_contact_on(i) || self.keyboard_focus[i];
            self.set_reveal(i, open, now_ns, reduced);
        }
    }

    pub fn begin_press(
        &mut self,
        index: usize,
        hit: PhoneEdgeSliderHit,
        spec: BrushSliderContactSpec<K>,
        now_ns: u64,
        reduced: bool,
    ) {
        let peek_on_tap = hit == PhoneEdgeSliderHit::Track && !self.is_revealed_or_peeking(index, now_ns);
        if peek_on_tap {
            self.slider.begin_relative_rail(spec);
        } else {
            self.slider.begin_relative(spec);
        }
        self.peek_deadline_ns = [None; 2];
        self.reveal_active(Some(index), now_ns, reduced);
    }

    pub fn begin_relative(
        &mut self,
        index: usize,
        spec: BrushSliderContactSpec<K>,
        now_ns: u64,
        reduced: bool,
    ) {
        self.begin_press(index, PhoneEdgeSliderHit::Thumb, spec, now_ns, reduced);
    }

    pub fn move_pointer(&mut self, pos: [f32; 2], viewport: [f32; 2]) -> BrushSliderEvent {
        self.slider.move_pointer(pos, viewport)
    }

    pub fn release(
        &mut self,
        pos: [f32; 2],
        viewport: [f32; 2],
        now_ns: u64,
        reduced: bool,
    ) -> BrushSliderEvent {
        let active_idx = self.slider.target().map(|(tile, _)| tile.id as usize);
        let event = self.slider.release(pos, viewport);
        if let Some(index) = active_idx.filter(|&i| i < 2) {
            if self.slider.preview_tile() == Some(index as u32) {
                self.peek_deadline_ns[index] = Some(now_ns.saturating_add(PHONE_SLIDER_PEEK_HOLD_NS));
                self.set_reveal(index, true, now_ns, reduced);
            } else {
                self.peek_deadline_ns[index] = None;
                if !self.keyboard_focus[index] {
                    self.set_reveal(index, false, now_ns, reduced);
                }
            }
        }
        event
    }

    pub fn cancel(&mut self, now_ns: u64, reduced: bool) -> BrushSliderEvent {
        let event = self.slider.cancel();
        self.peek_deadline_ns = [None; 2];
        self.reveal_active(None, now_ns, reduced);
        event
    }

    pub fn tap_peek(&mut self, index: usize, now_ns: u64, reduced: bool) -> bool {
        if index >= 2 || self.slider.is_dragging() {
            return false;
        }
        let changed = self.slider.preview_tile() != Some(index as u32) || self.peek_deadline_ns[index].is_none();
        self.slider.open_preview(index as u32);
        self.peek_deadline_ns = [None; 2];
        self.peek_deadline_ns[index] = Some(now_ns.saturating_add(PHONE_SLIDER_PEEK_HOLD_NS));
        self.reveal_active(Some(index), now_ns, reduced);
        changed
    }

    pub fn dismiss_peek(&mut self, now_ns: u64, reduced: bool) -> bool {
        let had_peek = self.peek_deadline_ns.iter().any(Option::is_some);
        self.peek_deadline_ns = [None; 2];
        let hid = self.slider.dismiss_preview();
        self.reveal_active(None, now_ns, reduced);
        had_peek || hid
    }

    pub fn set_keyboard_focus(&mut self, index: usize, focused: bool, now_ns: u64, reduced: bool) {
        if index >= 2 || self.keyboard_focus[index] == focused {
            return;
        }
        self.keyboard_focus[index] = focused;
        let open = focused || self.is_contact_on(index) || self.peek_deadline_ns[index].is_some();
        self.set_reveal(index, open, now_ns, reduced);
    }

    pub fn sync_keyboard_focus(&mut self, focused: [bool; 2], now_ns: u64, reduced: bool) {
        for (index, state) in focused.into_iter().enumerate() {
            self.set_keyboard_focus(index, state, now_ns, reduced);
        }
    }

    pub fn step(&mut self, now_ns: u64, reduced: bool) -> bool {
        let mut changed = false;
        for i in 0..2 {
            if self.peek_deadline_ns[i].is_some_and(|deadline| now_ns >= deadline) {
                self.peek_deadline_ns[i] = None;
                if self.slider.preview_tile() == Some(i as u32) && !self.is_contact_on(i) {
                    self.slider.hide_preview();
                }
                if !self.is_contact_on(i) && !self.keyboard_focus[i] {
                    self.set_reveal(i, false, now_ns, reduced);
                }
                changed = true;
            }
            changed |= self.reveals[i].finish(now_ns);
        }
        changed
    }

    pub fn sync(
        &mut self,
        sliders_visible: bool,
        sheet_progress: f32,
        now_ns: u64,
        reduced: bool,
    ) -> bool {
        let mut changed = self.step(now_ns, reduced);
        let available = sliders_visible && sheet_progress < PHONE_SLIDER_SHEET_HIDE_PROGRESS;
        if !available {
            if self.peek_deadline_ns.iter().any(Option::is_some) {
                self.peek_deadline_ns = [None; 2];
                changed = true;
            }
            changed |= self.slider.dismiss_preview();
        }
        for i in 0..2 {
            let want_open = available
                && (self.is_contact_on(i)
                    || self.peek_deadline_ns[i].is_some()
                    || self.keyboard_focus[i]);
            if want_open != self.reveals[i].is_open() {
                self.set_reveal(i, want_open, now_ns, reduced);
                changed = true;
            }
            changed |= self.reveals[i].finish(now_ns);
        }
        changed
    }

    pub fn reveal_progress(&self, index: usize, now_ns: u64) -> f32 {
        self.reveals
            .get(index)
            .map_or(0.0, |reveal| reveal.sample(now_ns).clamp(0.0, 1.0))
    }

    pub fn rect_for_reveal(
        edge: Edge,
        rest_rect: Rect,
        active_rect: Rect,
        reveal: f32,
        sheet_progress: f32,
    ) -> Rect {
        if rest_rect.is_empty() {
            return Rect::ZERO;
        }
        let t = reveal.clamp(0.0, 1.0);
        let slide_x = (active_rect.x - rest_rect.x) * t;
        let slide_y = (active_rect.y - rest_rect.y) * t;
        let sp = sheet_progress.clamp(0.0, 1.0);
        let off = (rest_rect.width + PhoneLayout::SLIDER_EDGE_GAP + PhoneLayout::SLIDER_SLIDE_IN) * sp;
        let off_dx = match edge {
            Edge::Left => -off,
            Edge::Right => off,
            _ => 0.0,
        };
        rest_rect.translate(slide_x + off_dx, slide_y)
    }

    pub fn rect(
        &self,
        index: usize,
        edge: Edge,
        rest_rect: Rect,
        active_rect: Rect,
        sheet_progress: f32,
        now_ns: u64,
    ) -> Rect {
        Self::rect_for_reveal(
            edge,
            rest_rect,
            active_rect,
            self.reveal_progress(index, now_ns),
            sheet_progress,
        )
    }

    pub fn rects(
        &self,
        layout: &PhoneLayout,
        sheet_progress: f32,
        now_ns: u64,
    ) -> [Rect; 2] {
        std::array::from_fn(|index| {
            self.rect(
                index,
                layout.slider_edge,
                crate::bounds_to_rect(layout.slider_rect(index)),
                crate::bounds_to_rect(layout.slider_active_rect(index)),
                sheet_progress,
                now_ns,
            )
        })
    }

    pub fn shows_preview(
        &self,
        index: usize,
        sliders_visible: bool,
        sheet_progress: f32,
        now_ns: u64,
    ) -> bool {
        if !sliders_visible || sheet_progress >= PHONE_SLIDER_SHEET_HIDE_PROGRESS || index >= 2 {
            return false;
        }
        if self.slider.preview_tile() != Some(index as u32) {
            return false;
        }
        if self.is_contact_on(index) {
            return true;
        }
        self.peek_deadline_ns[index].is_some_and(|deadline| now_ns < deadline)
    }
}

pub fn paint_phone_edge_slider_layout<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    layout: PhoneEdgeSliderLayout,
    binding: ToolbarNumericBinding,
    bookmarks: &[SliderBookmark],
    thumb_transform: TransformId,
    state: Interaction,
) {
    BrushWedgeSlider {
        binding,
        geom: layout.geometry,
        tile_style: TileStyle::Medium,
        value_text: "",
        unit: "",
        title: "",
        bookmarks,
        thumb_transform,
        state,
        cap_state: Interaction::default(),
    }
    .paint_inner(ctx, theme, true);
}

pub fn paint_phone_edge_slider<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    spec: &PhoneEdgeSliderSpec<'_>,
) -> PhoneEdgeSliderLayout {
    let layout = PhoneEdgeSliderLayout::compute(
        spec.rect,
        spec.safe_rect,
        spec.fill,
        spec.stretch_distance,
    );
    paint_phone_edge_slider_layout(
        ctx,
        theme,
        layout,
        spec.binding,
        spec.bookmarks,
        spec.thumb_transform,
        spec.state,
    );
    layout
}

pub struct BrushSliderPreviewSpec<'a> {
    pub control: ToolbarControl,
    pub tile_style: TileStyle,
    pub axis: Axis,
    pub value: f32,
    pub handle_rect: Rect,
    pub strip_rect: Rect,
    pub viewport: Rect,
    pub free_rect: Option<Rect>,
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
    let (m, c) = (&theme.metrics, &theme.palette);
    let body_style = ctk_scene::TextStyle::from(m.typography.body).with_tabular_nums(true);
    let measure_caption = |text: &str| {
        ctx.measure_styled_text(
            ctk_scene::TextMeasureRequest::new(text, body_style).with_max_lines(Some(1)),
        )
        .width
        .ceil()
    };
    let mut caption_w = measure_caption(&preview.text);
    if let Some(binding) = spec.control.slider() {
        let label = spec.localizer.text(if binding == ToolbarNumericBinding::BrushSize {
            layer_ui::MessageId::TOOL_CONTROL_GROUP_SIZE
        } else {
            binding.label()
        });
        let widest = format!("{label}: {}", binding.numeric().compact_text(binding.numeric().max));
        caption_w = caption_w.max(measure_caption(&widest));
    }
    let extra_w = (caption_w + m.spacing.xs - preview.caption.width).max(0.0).ceil();
    let card_w = preview.side + extra_w;
    let card_h = preview.side;

    let place_bounds = spec.free_rect.filter(|r| !r.is_empty()).unwrap_or(spec.viewport);
    let (direction, popup_bounds) = toolbar_slider_preview_placement(
        rect_to_bounds(spec.handle_rect),
        rect_to_bounds(spec.strip_rect),
        rect_to_bounds(place_bounds),
        spec.axis,
        preview.side,
    );
    let mut x = popup_bounds.x;
    if extra_w > 0.0 {
        match direction {
            Edge::Left => x -= extra_w,
            Edge::Top | Edge::Bottom => x -= extra_w * 0.5,
            Edge::Right => {}
        }
    }
    let (x_min, x_max, y_min, y_max) = if let Some(free) = spec.free_rect.filter(|r| !r.is_empty()) {
        (
            free.x,
            (free.max_x() - card_w).max(free.x),
            free.y,
            (free.max_y() - card_h).max(free.y),
        )
    } else {
        (
            spec.viewport.x + 8.0,
            (spec.viewport.max_x() - card_w - 8.0).max(spec.viewport.x + 8.0),
            spec.viewport.y + 8.0,
            (spec.viewport.max_y() - card_h - 8.0).max(spec.viewport.y + 8.0),
        )
    };
    let card = Rect::new(x.clamp(x_min, x_max), popup_bounds.y.clamp(y_min, y_max), card_w, card_h);
    let radii = Radii::uniform(preview.radius);
    crate::components::surface::header_pill(
        ctx,
        theme,
        crate::theme::CapySurface::HeaderWorkspaces,
        card,
        radii,
    );
    ctx.record_damage(card);

    let mut vp = bounds_to_rect(preview.viewport).translate(card.x, card.y);
    vp.width += extra_w;
    let stamp = bounds_to_rect(preview.stamp).translate(card.x + extra_w * 0.5, card.y);
    if let Some((tex, _, _, _, _)) = spec.stamp_texture {
        ctx.with_clip(vp, radii, |ctx| {
            ctx.declare(stamp)
                .image(tex, [0.0, 0.0, 1.0, 1.0], c.text.with_alpha(preview.opacity))
                .finish();
        });
    }

    if preview.header_fade > 0.0 {
        let fade_r = Rect::new(card.x, card.y, card.width, preview.header_fade.min(card.height));
        let fade_base = ctk::SurfaceCatalog::surface_style(
            theme,
            crate::theme::CapySurface::HeaderWorkspaces,
            ctx.tone,
        )
        .tint;
        ctx.with_clip(card, radii, |ctx| {
            ctx.declare(fade_r)
                .fill_style(FillStyle::linear(
                    [0.0, 0.0],
                    [0.0, 1.0],
                    GradientStops::two(
                        fade_base.with_alpha(preview.header_fade_opacity).0,
                        Color::TRANSPARENT.0,
                    ),
                ))
                .finish();
        });
    }

    let cap = Rect::new(
        card.x + preview.caption.x,
        card.y + preview.caption.y,
        preview.caption.width + extra_w,
        preview.caption.height,
    );
    let lh = m.typography.body.line_height;
    let cap_text = Rect::new(cap.x, cap.y + (cap.height - lh) * 0.5, cap.width, lh);
    ctx.declare(cap_text)
        .text(preview.text.as_str(), m.typography.body, c.text, TextAlign::Start)
        .text_tabular_nums(true)
        .max_lines(Some(1))
        .finish();

    let bm = bounds_to_rect(preview.bookmark).translate(card.x + extra_w, card.y);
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
        assert!(size_cmds.iter().any(|c| matches!(c, DrawCmd::Polyline { .. })));
        let [tw, th] = geom.thumb_size();
        assert_eq!([tw, th], [TOOLBAR_SLIDER_PAINT.thumb[1], TOOLBAR_SLIDER_PAINT.thumb[0]]);
        assert!(size_cmds.iter().any(|c| matches!(*c, DrawCmd::GlassPanel { rect, radii, shape: ctk_scene::ShapeKind::Squircle, mode: GlassMode::CanvasBlur, .. }
            if [rect.width, rect.height] == [tw, th] && radii.clamped(tw, th) == Radii::uniform(th * 0.5))));
        let rest_tint = size_cmds.iter().find_map(|c| match *c {
            DrawCmd::GlassPanel { rect, tint, .. } if [rect.width, rect.height] == [tw, th] => Some(tint),
            _ => None,
        }).expect("frosted thumb tint");
        let (_, hovered) = capture([400.0, 400.0], |ctx| {
            BrushWedgeSlider {
                binding: ToolbarNumericBinding::BrushSize, geom, tile_style: TileStyle::Small, value_text: "24", unit: "px", title: "Size",
                bookmarks: &marks, thumb_transform: TransformId::ROOT, state: Interaction::HOVER, cap_state: Interaction::default(),
            }
            .paint(ctx, &theme)
        });
        assert!(hovered.iter().any(|c| matches!(*c, DrawCmd::GlassPanel { rect, tint, .. } if [rect.width, rect.height] == [tw, th] && tint == rest_tint)),
            "brush track thumb keeps its fill under the pointer");

        let (_, op_cmds) = capture([400.0, 400.0], |ctx| {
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
        assert!(op_cmds.iter().any(|c| matches!(c, DrawCmd::Polyline { vertices, .. }
            if vertices[0].color[3] == OPACITY_LOW_ALPHA && vertices[1].color[3] == OPACITY_HIGH_ALPHA)));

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
                    free_rect: None,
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
    fn brush_tracks_paint_only_the_wedge_or_fade_and_the_thumb_in_light_dark_and_high_contrast() {
        let paint = TOOLBAR_SLIDER_PAINT;
        for (dark, high_contrast) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut theme = if dark { CapyTheme::dark_default() } else { CapyTheme::light_default() };
            theme.high_contrast = high_contrast;
            for (binding, rect, axis, show_value) in [
                (ToolbarNumericBinding::BrushSize, Rect::new(0., 0., 36., 220.), Axis::Vertical, true),
                (ToolbarNumericBinding::BrushSize, Rect::new(0., 0., 72., 220.), Axis::Vertical, false),
                (ToolbarNumericBinding::BrushStrength, Rect::new(0., 0., 220., 36.), Axis::Horizontal, false),
                (ToolbarNumericBinding::BrushStrength, Rect::new(0., 0., 220., 36.), Axis::Horizontal, true),
            ] {
                let geom = BrushSliderGeometry::compute(rect, axis, TileStyle::Small,
                    ToolbarSliderStyle { show_value, expand: false }, BrushSliderMount::Tile);
                let (_, mut cmds) = capture([400., 400.], |ctx| BrushWedgeSlider {
                    binding, geom, tile_style: TileStyle::Small, value_text: "24", unit: "px", title: "",
                    bookmarks: &[], thumb_transform: TransformId::ROOT, state: Interaction::NONE, cap_state: Interaction::NONE,
                }.paint(ctx, &theme));
                cmds.retain(|c| !matches!(c, DrawCmd::TextRun(_)));
                let tr = geom.travel_rect;
                let (start, shoulder) = if geom.vertical {
                    ([tr.x + tr.width * 0.5, tr.max_y()], [tr.x + tr.width * 0.5, tr.y + paint.tip[0]])
                } else {
                    ([tr.x, tr.y + tr.height * 0.5], [tr.max_x() - paint.tip[0], tr.y + tr.height * 0.5])
                };
                let (narrow, alpha) = match binding {
                    ToolbarNumericBinding::BrushSize => (paint.narrow, [WEDGE_ALPHA; 2]),
                    ToolbarNumericBinding::BrushStrength => (paint.wide, [OPACITY_LOW_ALPHA, OPACITY_HIGH_ALPHA]),
                };
                let expected_thumb = geom.thumb_rect_at(0.0);
                let ok = if !high_contrast && theme.palette.header_glass.is_some() {
                    matches!(cmds.as_slice(), [
                        DrawCmd::Polyline { vertices, .. },
                        DrawCmd::GlassPanel { rect: thumb, mode: GlassMode::CanvasBlur, contrast: None, transform: TransformId::ROOT, clip: None, .. },
                        DrawCmd::QuadSdf { rect: rim, fill, border_width, transform: TransformId::ROOT, clip: None, .. },
                    ] if vertices.len() == 2
                        && [vertices[0].pos, vertices[1].pos] == [start, shoulder]
                        && [vertices[0].width, vertices[1].width] == [2. * narrow, 2. * paint.wide]
                        && [vertices[0].color[3], vertices[1].color[3]] == alpha
                        && *thumb == expected_thumb
                        && *rim == expected_thumb.inset(Edges::all(theme.metrics.border.standard))
                        && fill[3] == 0.0
                        && *border_width > 0.0)
                } else {
                    matches!(cmds.as_slice(), [
                        DrawCmd::Polyline { vertices, .. },
                        DrawCmd::QuadSdf { rect: thumb, transform: TransformId::ROOT, clip: None, .. },
                    ] if vertices.len() == 2
                        && [vertices[0].pos, vertices[1].pos] == [start, shoulder]
                        && [vertices[0].width, vertices[1].width] == [2. * narrow, 2. * paint.wide]
                        && [vertices[0].color[3], vertices[1].color[3]] == alpha
                        && *thumb == expected_thumb)
                };
                assert!(ok,
                    "{binding:?} show_value={show_value} dark={dark} high_contrast={high_contrast} paints a trough, fill or missing cue: {cmds:#?}");
            }
        }
    }

    #[test]
    fn frosted_brush_knobs_reuse_canvas_blur_and_keep_opaque_tracks_and_other_sliders_unchanged() {
        use crate::components::controls::ToolNumberStyle;
        use crate::components::number_row::{NumberRow, NumberRowLayout, NumberRowMode};
        use layer_ui::{Platform, Settings, Theme, Transparency};
        let theme_for = |dark: bool, transparency: Transparency, high_contrast: bool| {
            let settings = Settings { transparency, ..Default::default() };
            CapyTheme::for_theme(&settings, if dark { Theme::Dark } else { Theme::Light }, Platform::Gtk)
                .with_high_contrast(high_contrast)
        };
        let paint_slider = |theme: &CapyTheme, binding: ToolbarNumericBinding, axis: Axis, state: Interaction, marks: &[SliderBookmark]| {
            let rect = if axis == Axis::Vertical { Rect::new(0., 0., 36., 220.) } else { Rect::new(0., 0., 220., 36.) };
            let geom = BrushSliderGeometry::compute(rect, axis, TileStyle::Small,
                ToolbarSliderStyle { show_value: false, expand: false }, BrushSliderMount::Tile);
            let (_, cmds) = capture([300., 300.], |ctx| BrushWedgeSlider {
                binding, geom, tile_style: TileStyle::Small, value_text: "", unit: "", title: "",
                bookmarks: marks, thumb_transform: TransformId::ROOT, state, cap_state: Interaction::NONE,
            }.paint(ctx, theme));
            (geom, cmds)
        };
        let marks = [SliderBookmark { value: 24.0, fill: 0.5, selected: false }];

        for dark in [false, true] {
            let opaque = theme_for(dark, Transparency::Off, false);
            let hc = theme_for(dark, Transparency::Medium, true);
            let mut alphas = Vec::new();
            for transparency in [Transparency::Low, Transparency::Medium, Transparency::High] {
                let glass = theme_for(dark, transparency, false);
                for (binding, axis) in [
                    (ToolbarNumericBinding::BrushSize, Axis::Vertical),
                    (ToolbarNumericBinding::BrushStrength, Axis::Horizontal),
                ] {
                    let (geom, cmds) = paint_slider(&glass, binding, axis, Interaction::NONE, &marks);
                    let (_, opaque_cmds) = paint_slider(&opaque, binding, axis, Interaction::NONE, &marks);
                    assert_eq!(cmds[0], opaque_cmds[0], "wedge/fade polyline unchanged for {binding:?}");
                    assert_eq!(cmds[1], opaque_cmds[1], "bookmark tick unchanged for {binding:?}");

                    let thumb_rect = geom.thumb_rect_at(0.0);
                    let (tint, outer_border) = cmds.iter().find_map(|c| match *c {
                        DrawCmd::GlassPanel { rect, mode: GlassMode::CanvasBlur, contrast: None, tint, border_color, border_width, .. }
                            if rect == thumb_rect && border_width > 0.0 => Some((tint, border_color)),
                        _ => None,
                    }).expect("frosted CanvasBlur GlassPanel thumb");
                    assert!(tint[3] > 0.35 && tint[3] < 0.75, "translucent frosted alpha: {tint:?}");
                    assert!(outer_border[3] > 0.20, "contrast outer hairline for pale art: {outer_border:?}");
                    let rim = cmds.iter().find_map(|c| match *c {
                        DrawCmd::QuadSdf { rect, fill, border_color, border_width, .. }
                            if rect == thumb_rect.inset(Edges::all(glass.metrics.border.standard)) && fill[3] == 0.0 && border_width > 0.0 => Some(border_color),
                        _ => None,
                    }).expect("frosted inner light rim");
                    assert_eq!([rim[0], rim[1], rim[2]], [1.0, 1.0, 1.0]);
                    assert!(rim[3] >= 0.5, "light rim visible: {rim:?}");
                    assert!(!cmds.iter().any(|c| matches!(c, DrawCmd::GlassPanel { mode: GlassMode::ElevatedBlur, .. })),
                        "knob never allocates an elevated blur layer");

                    for bg in [0.0f32, 1.0] {
                        let body = tint[0] * tint[3] + bg * (1.0 - tint[3]);
                        let rim_luma = rim[0] * rim[3] + body * (1.0 - rim[3]);
                        let outer_luma = outer_border[0] * outer_border[3] + bg * (1.0 - outer_border[3]);
                        assert!((rim_luma - bg).abs().max((outer_luma - bg).abs()) > 0.25,
                            "knob remains clearly separated from bg={bg} dark={dark} {transparency:?}");
                    }
                    if binding == ToolbarNumericBinding::BrushSize {
                        alphas.push(tint[3]);
                        let (_, pressed) = paint_slider(&glass, binding, axis, Interaction::PRESSED, &marks);
                        let pressed_a = pressed.iter().find_map(|c| match *c {
                            DrawCmd::GlassPanel { rect, tint, .. } if rect == thumb_rect => Some(tint[3]),
                            _ => None,
                        }).expect("pressed frosted thumb");
                        assert!(pressed_a > tint[3], "pressing firms the frosted knob");
                    }
                }
            }
            assert!(alphas[0] > alphas[1] && alphas[1] > alphas[2], "frosted alpha tracks Low > Medium > High: {alphas:?}");

            for off_theme in [&opaque, &hc] {
                let (geom, cmds) = paint_slider(off_theme, ToolbarNumericBinding::BrushSize, Axis::Vertical, Interaction::NONE, &marks);
                assert!(!cmds.iter().any(|c| matches!(c, DrawCmd::GlassPanel { .. })), "Off/HighContrast never paints GlassPanel");
                assert!(cmds.iter().any(|c| matches!(*c, DrawCmd::QuadSdf { rect, fill, border_color, .. }
                    if rect == geom.thumb_rect_at(0.0)
                        && fill == off_theme.palette.thumb.0
                        && border_color == off_theme.palette.text.with_alpha(THUMB_BORDER_ALPHA).0)));
            }

            let medium = theme_for(dark, Transparency::Medium, false);
            for class in [crate::CapySlider::Labeled, crate::CapySlider::Dialog, crate::CapySlider::Preference, crate::CapySlider::BrushSettings, crate::CapySlider::Compact] {
                let layout = NumberRowLayout::panel(Rect::new(0., 0., 200., 36.), &medium, layer_ui::NumericKind::Slider, 48.0);
                let mode = NumberRowMode::Slider { fill: 0.5, thumb_transform: TransformId::ROOT };
                let (_, on_cmds) = capture([240., 60.], |ctx| {
                    NumberRow { layout, label: "Flow", readout: "50 %", slider: class, mode, row_state: Interaction::NONE, readout_state: Interaction::NONE, editor: None, invalid: false }.paint(ctx, &medium);
                });
                let (_, off_cmds) = capture([240., 60.], |ctx| {
                    NumberRow { layout, label: "Flow", readout: "50 %", slider: class, mode, row_state: Interaction::NONE, readout_state: Interaction::NONE, editor: None, invalid: false }.paint(ctx, &opaque);
                });
                assert!(!on_cmds.iter().any(|c| matches!(c, DrawCmd::GlassPanel { .. })), "other slider {class:?} stays non-glass");
                if !matches!(class, crate::CapySlider::Preference) {
                    assert_eq!(on_cmds, off_cmds, "other slider {class:?} draws identically with transparency on/off");
                }
            }
            let num = layer_ui::NumericControl::percent();
            let bar_mode = NumberRowMode::Bar { fill: 0.5, zero: None, thumb: TransformId::ROOT, icon: None };
            let (_, bar_on) = capture([240., 60.], |ctx| {
                let layout = NumberRowLayout::for_control(ctx, &medium, ToolNumberStyle::Bar { icon: None }, Rect::new(0., 0., 160., 36.), &num, ("Pull", Some("50 %")), Interaction::NONE);
                NumberRow { layout, label: "Pull", readout: "50 %", slider: crate::CapySlider::Labeled, mode: bar_mode, row_state: Interaction::NONE, readout_state: Interaction::NONE, editor: None, invalid: false }.paint(ctx, &medium);
            });
            let (_, bar_off) = capture([240., 60.], |ctx| {
                let layout = NumberRowLayout::for_control(ctx, &opaque, ToolNumberStyle::Bar { icon: None }, Rect::new(0., 0., 160., 36.), &num, ("Pull", Some("50 %")), Interaction::NONE);
                NumberRow { layout, label: "Pull", readout: "50 %", slider: crate::CapySlider::Labeled, mode: bar_mode, row_state: Interaction::NONE, readout_state: Interaction::NONE, editor: None, invalid: false }.paint(ctx, &opaque);
            });
            assert!(!bar_on.iter().any(|c| matches!(c, DrawCmd::GlassPanel { .. })), "bar slider stays non-glass");
            assert_eq!(bar_on, bar_off, "bar slider draws identically with transparency on/off");
        }
    }

    #[test]
    fn relative_drag_keeps_value_on_press_applies_fine_control_stretch_and_supports_tap_peek() {
        let viewport = [390.0, 844.0];
        let rect = Rect::new(8.0, 220.0, 40.0, 192.0);
        let strip = rect;
        let geom = BrushSliderGeometry {
            stretch_distance: 96.0,
            ..BrushSliderGeometry::compute(
                rect,
                Axis::Vertical,
                TileStyle::Medium,
                ToolbarSliderStyle::default(),
                BrushSliderMount::Standalone,
            )
        };
        let numeric = ToolbarNumericBinding::BrushSize.numeric();
        let initial_value = 24.0_f32;
        let initial_fill = numeric.resolve(f64::from(initial_value), NumericOperation::Format).unwrap().fill as f32;
        let tile = BrushSliderTile { id: 10, binding: ToolbarNumericBinding::BrushSize };
        let origin = [28.0, 320.0];

        let contact = || BrushSliderContactSpec {
            tile,
            numeric: numeric.clone(),
            target: (),
            pos: origin,
            value: initial_value,
            fill: initial_fill,
            strip,
            geometry: geom,
        };
        let mut state = BrushSliderState::new();
        state.begin_relative(contact());
        assert!(state.is_relative());
        assert!(state.shows_preview());
        assert_eq!(state.move_pointer([28.0, origin[1] - 2.0], viewport), BrushSliderEvent::None);

        let near = state.move_pointer([28.0, origin[1] - 40.0], viewport);
        let BrushSliderEvent::Updated { value: near_val, fill: near_fill, commit: false } = near else {
            panic!("expected relative update: {near:?}");
        };
        assert!(near_fill > initial_fill && near_val > initial_value);
        let expected_near = (initial_fill + 40.0 / geom.travel_length()).clamp(0.0, 1.0);
        assert!((near_fill - expected_near).abs() < 0.02, "{near_fill} vs {expected_near}");

        assert!(geom.stretch_factor(strip, viewport, [28.0, origin[1]]) == 1.0);
        assert!(geom.stretch_factor(strip, viewport, [220.0, origin[1]]) > 3.0);
        let inward = state.move_pointer([220.0, origin[1] - 40.0], viewport);
        let BrushSliderEvent::Updated { value: inward_val, fill: inward_fill, commit: false } = inward else {
            panic!("expected unchanged update on purely inward motion: {inward:?}");
        };
        assert_eq!(inward_val, near_val);
        assert_eq!(inward_fill, near_fill);

        let fine = state.move_pointer([220.0, origin[1] - 80.0], viewport);
        let BrushSliderEvent::Updated { value: fine_val, fill: fine_fill, commit: false } = fine else {
            panic!("expected fine-control update: {fine:?}");
        };
        assert!(fine_val > near_val && fine_fill > near_fill);
        let near_delta = near_fill - initial_fill;
        let fine_delta = fine_fill - near_fill;
        assert!(fine_delta > 0.0 && fine_delta < near_delta * 0.5, "{fine_delta} vs {near_delta}");

        let committed = state.release([220.0, origin[1] - 80.0], viewport);
        assert!(matches!(committed, BrushSliderEvent::Updated { value, commit: true, .. } if value == fine_val));
        assert!(!state.shows_preview());

        let mut tap = BrushSliderState::new();
        tap.begin_relative(contact());
        assert_eq!(tap.release(origin, viewport), BrushSliderEvent::None);
        assert!(!tap.shows_preview());

        let mut rail = BrushSliderState::new();
        rail.begin_relative_rail(contact());
        assert_eq!(rail.move_pointer([28.0, origin[1] - 1.0], viewport), BrushSliderEvent::None);
        assert_eq!(rail.release([28.0, origin[1] - 1.0], viewport), BrushSliderEvent::None);
        assert_eq!(rail.preview_tile(), Some(tile.id));

        rail.begin_relative_rail(contact());
        let dragged = rail.move_pointer([28.0, origin[1] - 30.0], viewport);
        assert!(matches!(dragged, BrushSliderEvent::Updated { value, commit: false, .. } if value > initial_value));
        let committed_rail = rail.release([28.0, origin[1] - 30.0], viewport);
        assert!(matches!(committed_rail, BrushSliderEvent::Updated { value, commit: true, .. } if value > initial_value));
        assert_eq!(rail.preview_tile(), None);
    }

    #[test]
    fn phone_edge_slider_has_no_glass_draws_two_tone_channel_and_separates_thumb_and_track_hits() {
        let theme = CapyTheme::dark_default();
        let safe_rect = Rect::new(0.0, 0.0, 390.0, 844.0);
        let rest_rect = Rect::new(-20.0, 220.0, 40.0, 192.0);

        let (rest_layout, rest_cmds) = capture([390.0, 844.0], |ctx| {
            paint_phone_edge_slider(
                ctx,
                &theme,
                &PhoneEdgeSliderSpec {
                    rect: rest_rect,
                    safe_rect,
                    binding: ToolbarNumericBinding::BrushSize,
                    fill: 0.5,
                    stretch_distance: 96.0,
                    bookmarks: &[],
                    thumb_transform: TransformId::ROOT,
                    state: Interaction::default(),
                },
            )
        });
        assert!(!rest_cmds.iter().any(|cmd| matches!(cmd, DrawCmd::GlassPanel { rect, .. } if *rect != rest_layout.geometry.thumb_rect_at(0.0))));
        let polylines: Vec<_> = rest_cmds
            .iter()
            .filter(|cmd| matches!(cmd, DrawCmd::Polyline { .. }))
            .collect();
        assert_eq!(polylines.len(), 2);
        assert_eq!(rest_layout.touch_thumb_hit.width, PHONE_SLIDER_TOUCH_HIT);
        assert_eq!(rest_layout.touch_thumb_hit.height, PHONE_SLIDER_TOUCH_HIT);
        assert_eq!(rest_layout.touch_thumb_hit.x, 0.0);
        assert_eq!(rest_layout.thumb_hit(layer_ui::PointerKind::Touch), rest_layout.touch_thumb_hit);
        assert_eq!(rest_layout.thumb_hit(layer_ui::PointerKind::Pen), rest_layout.drawn_thumb);
        assert_eq!(rest_layout.thumb_hit(layer_ui::PointerKind::Mouse), rest_layout.drawn_thumb);
        assert_eq!(rest_layout.hit_for_source(ctk::PointerSource::Touch { id: 1 }), rest_layout.touch_thumb_hit);
        assert_eq!(rest_layout.hit_for_source(ctk::PointerSource::Pen { tool_id: 1 }), rest_layout.drawn_thumb);
        assert_eq!(
            rest_layout.hit_for_source(ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary }),
            rest_layout.drawn_thumb
        );
        let thumb_cy = rest_layout.drawn_thumb.y + rest_layout.drawn_thumb.height * 0.5;
        assert_eq!(
            rest_layout.hit_test(ctk::PointerSource::Touch { id: 1 }, [32.0, thumb_cy]),
            Some(PhoneEdgeSliderHit::Thumb)
        );
        assert_eq!(
            rest_layout.hit_test(ctk::PointerSource::Pen { tool_id: 1 }, [32.0, thumb_cy]),
            None
        );
        assert_eq!(
            rest_layout.hit_test(ctk::PointerSource::Pen { tool_id: 1 }, [10.0, 230.0]),
            Some(PhoneEdgeSliderHit::Track)
        );
        assert_eq!(rest_layout.track_peek_hit, Rect::new(0.0, 220.0, 20.0, 192.0));

        let inset_safe = Rect::new(24.0, 32.0, 342.0, 780.0);
        let inset_layout = PhoneEdgeSliderLayout::compute(rest_rect, inset_safe, 0.5, 96.0);
        assert!(inset_layout.touch_thumb_hit.x >= inset_safe.x);

        let active_rect = Rect::new(8.0, 220.0, 40.0, 192.0);
        let (active_layout, active_cmds) = capture([390.0, 844.0], |ctx| {
            paint_phone_edge_slider(
                ctx,
                &theme,
                &PhoneEdgeSliderSpec {
                    rect: active_rect,
                    safe_rect,
                    binding: ToolbarNumericBinding::BrushStrength,
                    fill: 0.5,
                    stretch_distance: 96.0,
                    bookmarks: &[],
                    thumb_transform: TransformId::ROOT,
                    state: Interaction::PRESSED,
                },
            )
        });
        assert!(!active_cmds.iter().any(|cmd| matches!(cmd, DrawCmd::GlassPanel { rect, .. } if *rect != active_layout.geometry.thumb_rect_at(0.0))));
        assert_eq!(
            active_cmds.iter().filter(|cmd| matches!(cmd, DrawCmd::Polyline { .. })).count(),
            2
        );
    }

    #[test]
    fn phone_edge_slider_controller_expires_and_dismisses_peeks_and_slides_off_for_sheets() {
        const MS: u64 = 1_000_000;
        let viewport = [390.0, 844.0];
        let rest_rect = Rect::new(-20.0, 220.0, 40.0, 192.0);
        let active_rect = Rect::new(8.0, 220.0, 40.0, 192.0);
        let geom = BrushSliderGeometry {
            stretch_distance: 96.0,
            ..BrushSliderGeometry::compute(
                active_rect,
                Axis::Vertical,
                TileStyle::Medium,
                ToolbarSliderStyle::default(),
                BrushSliderMount::Standalone,
            )
        };
        let numeric = ToolbarNumericBinding::BrushSize.numeric();
        let tile = BrushSliderTile { id: 0, binding: ToolbarNumericBinding::BrushSize };
        let origin = [10.0, 316.0];

        let contact = || BrushSliderContactSpec {
            tile,
            numeric: numeric.clone(),
            target: (),
            pos: origin,
            value: 24.0,
            fill: 0.5,
            strip: active_rect,
            geometry: geom,
        };
        let mut ctrl = PhoneEdgeSliderController::<()>::new();
        assert_eq!(ctrl.reveal_progress(0, 0), 0.0);
        assert!(!ctrl.shows_preview(0, true, 0.0, 0));
        assert_eq!(ctrl.next_deadline_ns(), None);
        assert_eq!(ctrl.rect(0, Edge::Left, rest_rect, active_rect, 0.0, 0), rest_rect);

        ctrl.begin_relative(0, contact(), 100 * MS, false);
        assert!(ctrl.shows_preview(0, true, 0.0, 100 * MS));
        assert!(!ctrl.shows_preview(0, false, 0.0, 100 * MS));
        assert_eq!(ctrl.release(origin, viewport, 150 * MS, false), BrushSliderEvent::None);
        assert_eq!(ctrl.next_deadline_ns(), None);
        assert!(!ctrl.shows_preview(0, true, 0.0, 150 * MS));
        assert!(ctrl.reveal_progress(0, 750 * MS) < 0.01);

        ctrl.begin_press(0, PhoneEdgeSliderHit::Track, contact(), 1000 * MS, false);
        assert_eq!(ctrl.release(origin, viewport, 1020 * MS, false), BrushSliderEvent::None);
        let deadline = ctrl.next_deadline_ns().expect("track tap arms peek deadline");
        assert_eq!(deadline, 1020 * MS + PHONE_SLIDER_PEEK_HOLD_NS);
        assert!(ctrl.shows_preview(0, true, 0.0, deadline - MS));
        assert!(!ctrl.shows_preview(0, true, 0.0, deadline));
        assert!(ctrl.step(deadline, false));
        assert_eq!(ctrl.next_deadline_ns(), None);
        assert!(!ctrl.shows_preview(0, true, 0.0, deadline));
        assert!(ctrl.reveal_progress(0, deadline + 600 * MS) < 0.01);

        let rail_away = [10.0, 240.0];
        let rail_away_contact = BrushSliderContactSpec { pos: rail_away, ..contact() };
        ctrl.begin_press(0, PhoneEdgeSliderHit::Track, rail_away_contact, 1500 * MS, false);
        let rail_moved = ctrl.move_pointer([rail_away[0], rail_away[1] - 30.0], viewport);
        assert!(matches!(rail_moved, BrushSliderEvent::Updated { value, commit: false, .. } if value > 24.0));
        let rail_done = ctrl.release([rail_away[0], rail_away[1] - 30.0], viewport, 1540 * MS, false);
        assert!(matches!(rail_done, BrushSliderEvent::Updated { value, commit: true, .. } if value > 24.0));
        assert_eq!(ctrl.next_deadline_ns(), None);
        assert!(!ctrl.shows_preview(0, true, 0.0, 1540 * MS));

        ctrl.begin_press(0, PhoneEdgeSliderHit::Track, contact(), 2000 * MS, true);
        assert_eq!(ctrl.release(origin, viewport, 2020 * MS, true), BrushSliderEvent::None);
        assert!(ctrl.shows_preview(0, true, 0.0, 2020 * MS));
        assert_eq!(ctrl.reveal_progress(0, 2020 * MS), 1.0);
        assert_eq!(ctrl.rect(0, Edge::Left, rest_rect, active_rect, 0.0, 2020 * MS), active_rect);

        ctrl.sync(true, 0.5, 2050 * MS, true);
        assert_eq!(ctrl.next_deadline_ns(), None);
        assert!(!ctrl.shows_preview(0, true, 0.5, 2050 * MS));
        assert_eq!(ctrl.reveal_progress(0, 2050 * MS), 0.0);
        let pushed_left = ctrl.rect(0, Edge::Left, rest_rect, active_rect, 1.0, 2050 * MS);
        assert!(pushed_left.max_x() < 0.0);

        ctrl.sync(true, 0.0, 2100 * MS, true);
        assert!(!ctrl.shows_preview(0, true, 0.0, 2100 * MS));
        assert_eq!(ctrl.reveal_progress(0, 2100 * MS), 0.0);
        assert_eq!(ctrl.rect(0, Edge::Left, rest_rect, active_rect, 0.0, 2100 * MS), rest_rect);

        assert!(ctrl.tap_peek(1, 2200 * MS, true));
        assert!(ctrl.shows_preview(1, true, 0.0, 2200 * MS));
        assert!(ctrl.dismiss_peek(2250 * MS, true));
        assert!(!ctrl.shows_preview(1, true, 0.0, 2250 * MS));
        assert_eq!(ctrl.reveal_progress(1, 2250 * MS), 0.0);

        ctrl.sync_keyboard_focus([true, false], 2300 * MS, true);
        assert_eq!(ctrl.reveal_progress(0, 2300 * MS), 1.0);
        ctrl.sync_keyboard_focus([false, false], 2310 * MS, true);
        assert_eq!(ctrl.reveal_progress(0, 2310 * MS), 0.0);

        let right_rest = Rect::new(796.0, 80.0, 40.0, 120.0);
        let pushed_right = PhoneEdgeSliderController::<()>::rect_for_reveal(
            Edge::Right,
            right_rest,
            right_rest,
            0.0,
            1.0,
        );
        assert!(pushed_right.x > 844.0);
    }

    #[test]
    fn slider_regrab_at_resting_position_during_return_or_peek_grabs_and_drags_immediately() {
        const MS: u64 = 1_000_000;
        let viewport = [390.0, 844.0];
        let safe_rect = Rect::from_size(viewport);
        let rest_rect = Rect::new(-20.0, 220.0, 40.0, 192.0);
        let active_rect = Rect::new(8.0, 220.0, 40.0, 192.0);
        let empty_layout = PhoneEdgeSliderLayout::compute(Rect::ZERO, safe_rect, 0.0, 96.0);
        let rest_layout = PhoneEdgeSliderLayout::compute(rest_rect, safe_rect, 0.5, 96.0);
        let mouse = ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary };
        let rest_thumb_pt = [
            (rest_layout.drawn_thumb.max_x() - 2.0).max(1.0),
            rest_layout.drawn_thumb.y + rest_layout.drawn_thumb.height * 0.5,
        ];
        let numeric = ToolbarNumericBinding::BrushSize.numeric();
        let initial_value = 24.0_f32;
        let initial_fill = numeric.resolve(f64::from(initial_value), NumericOperation::Format).unwrap().fill as f32;
        let tile = BrushSliderTile { id: 0, binding: ToolbarNumericBinding::BrushSize };

        let mut ctrl = PhoneEdgeSliderController::<()>::new();
        let active_geom = PhoneEdgeSliderLayout::compute(active_rect, safe_rect, initial_fill, 96.0).geometry;
        ctrl.begin_relative(
            0,
            BrushSliderContactSpec {
                tile,
                numeric: numeric.clone(),
                target: (),
                pos: rest_thumb_pt,
                value: initial_value,
                fill: initial_fill,
                strip: active_rect,
                geometry: active_geom,
            },
            100 * MS,
            false,
        );
        assert_eq!(ctrl.release(rest_thumb_pt, viewport, 140 * MS, false), BrushSliderEvent::None);
        assert_eq!(ctrl.next_deadline_ns(), None);

        let t2 = 220 * MS;
        let mid_rect = ctrl.rect(0, Edge::Left, rest_rect, active_rect, 0.0, t2);
        let mid_layout = PhoneEdgeSliderLayout::compute(mid_rect, safe_rect, 0.5, 96.0);
        assert!(mid_rect.x > rest_rect.x);
        assert_eq!(
            ctrl.hit_test_press(&[mid_layout, empty_layout], &[rest_layout, empty_layout], mouse, rest_thumb_pt, t2),
            Some((0, PhoneEdgeSliderHit::Thumb))
        );
        ctrl.begin_relative(
            0,
            BrushSliderContactSpec {
                tile,
                numeric: numeric.clone(),
                target: (),
                pos: rest_thumb_pt,
                value: initial_value,
                fill: initial_fill,
                strip: active_rect,
                geometry: active_geom,
            },
            t2,
            false,
        );
        let moved = ctrl.move_pointer([rest_thumb_pt[0], rest_thumb_pt[1] - 40.0], viewport);
        assert!(matches!(moved, BrushSliderEvent::Updated { value, commit: false, .. } if value > initial_value));
        assert!(matches!(
            ctrl.release([rest_thumb_pt[0], rest_thumb_pt[1] - 40.0], viewport, t2 + 40 * MS, false),
            BrushSliderEvent::Updated { commit: true, .. }
        ));

        let rest_rail_pt = [6.0, 240.0];
        ctrl.begin_press(
            0,
            PhoneEdgeSliderHit::Track,
            BrushSliderContactSpec {
                tile,
                numeric: numeric.clone(),
                target: (),
                pos: rest_rail_pt,
                value: initial_value,
                fill: initial_fill,
                strip: active_rect,
                geometry: active_geom,
            },
            1000 * MS,
            true,
        );
        assert_eq!(ctrl.release(rest_rail_pt, viewport, 1020 * MS, true), BrushSliderEvent::None);
        let t3 = 1200 * MS;
        let popped_rect = ctrl.rect(0, Edge::Left, rest_rect, active_rect, 0.0, t3);
        let popped_layout = PhoneEdgeSliderLayout::compute(popped_rect, safe_rect, 0.5, 96.0);
        assert_eq!(popped_rect, active_rect);
        assert_eq!(
            ctrl.hit_test_press(&[popped_layout, empty_layout], &[rest_layout, empty_layout], mouse, rest_rail_pt, t3),
            Some((0, PhoneEdgeSliderHit::Thumb))
        );
        ctrl.begin_relative(
            0,
            BrushSliderContactSpec {
                tile,
                numeric,
                target: (),
                pos: rest_rail_pt,
                value: initial_value,
                fill: initial_fill,
                strip: active_rect,
                geometry: active_geom,
            },
            t3,
            true,
        );
        let moved2 = ctrl.move_pointer([rest_rail_pt[0], rest_rail_pt[1] - 40.0], viewport);
        assert!(matches!(moved2, BrushSliderEvent::Updated { value, commit: false, .. } if value > initial_value));
    }

    #[test]
    fn thumb_press_then_immediate_cancel_without_move_returns_cancelled() {
        let safe_rect = Rect::new(0.0, 0.0, 390.0, 844.0);
        let rest_rect = Rect::new(-20.0, 200.0, 40.0, 192.0);
        let numeric = ToolbarNumericBinding::BrushSize.numeric();
        let initial = 24.0_f32;
        let initial_fill = crate::components::number_row::resolve_slider_fill_and_text(&numeric, initial).0;
        let layout = PhoneEdgeSliderLayout::compute(rest_rect, safe_rect, initial_fill, 96.0);
        let cy = layout.drawn_thumb.y + layout.drawn_thumb.height * 0.5;
        let mut ctrl = PhoneEdgeSliderController::<u8>::new();

        ctrl.begin_press(
            0,
            PhoneEdgeSliderHit::Thumb,
            BrushSliderContactSpec {
                tile: BrushSliderTile { id: 0, binding: ToolbarNumericBinding::BrushSize },
                numeric,
                target: 1,
                pos: [10.0, cy],
                value: initial,
                fill: initial_fill,
                strip: rest_rect,
                geometry: layout.geometry,
            },
            100_000_000,
            false,
        );
        assert!(ctrl.is_dragging());
        let cancelled = ctrl.cancel(120_000_000, false);
        assert_eq!(cancelled, BrushSliderEvent::Cancelled { origin_value: initial });
        assert!(!ctrl.is_dragging());
        assert!(!ctrl.shows_preview(0, true, 0.0, 120_000_000));
        assert_eq!(ctrl.cancel(130_000_000, false), BrushSliderEvent::None);
    }

    #[test]
    fn brush_slider_preview_uses_glass_surface() {
        let theme = CapyTheme::dark_default();
        let loc = Localizer::shared(UiLanguage::English);
        let (preview_layout, cmds) = capture([400.0, 400.0], |ctx| {
            paint_brush_slider_preview(
                ctx,
                &theme,
                &BrushSliderPreviewSpec {
                    control: ToolbarControl::BrushSizeSlider,
                    tile_style: TileStyle::Medium,
                    axis: Axis::Vertical,
                    value: 32.0,
                    handle_rect: Rect::new(8.0, 200.0, 28.0, 12.0),
                    strip_rect: Rect::new(4.0, 100.0, 44.0, 200.0),
                    viewport: Rect::new(0.0, 0.0, 400.0, 400.0),
                    free_rect: None,
                    stamp_texture: None,
                    bookmarked: false,
                    bookmark_state: Interaction::default(),
                    localizer: &loc,
                },
            )
            .expect("preview layout")
        });
        assert!(cmds.iter().any(|cmd| matches!(
            cmd,
            DrawCmd::GlassPanel { rect, mode: ctk_scene::GlassMode::CanvasBlur, .. }
                if *rect == preview_layout.card_rect
        )));
    }

    #[test]
    fn landscape_strength_100_preview_fits_percent_sign_without_truncation() {
        let theme = CapyTheme::dark_default();
        let loc = Localizer::shared(UiLanguage::English);
        let viewport = Rect::new(0.0, 0.0, 891.0, 412.0);
        let strip = Rect::new(843.0, 224.0, 40.0, 148.0);
        let handle = Rect::new(843.0, 234.0, 40.0, 16.0);
        let (preview_layout, cmds) = capture([891.0, 412.0], |ctx| {
            paint_brush_slider_preview(
                ctx,
                &theme,
                &BrushSliderPreviewSpec {
                    control: ToolbarControl::BrushStrengthSlider,
                    tile_style: TileStyle::Medium,
                    axis: Axis::Vertical,
                    value: 1.0,
                    handle_rect: handle,
                    strip_rect: strip,
                    viewport,
                    free_rect: None,
                    stamp_texture: None,
                    bookmarked: false,
                    bookmark_state: Interaction::default(),
                    localizer: &loc,
                },
            )
            .expect("landscape strength preview")
        });
        let (text_rect, text_value) = cmds
            .iter()
            .find_map(|cmd| match cmd {
                DrawCmd::TextRun(text) => Some((text.rect, text.text.as_ref())),
                _ => None,
            })
            .expect("preview caption text");
        assert!(text_value.contains("100") && text_value.contains('%'), "caption={text_value}");
        let style = ctk_scene::TextStyle::from(theme.metrics.typography.body).with_tabular_nums(true);
        let measured = ctk::with_shared_measurer(|m| {
            m.measure(ctk_scene::TextMeasureRequest::new(text_value, style).with_max_lines(Some(1)))
                .width
                .ceil()
        });
        assert!(
            text_rect.width >= measured,
            "caption width {} must fit measured {} for {:?}",
            text_rect.width,
            measured,
            text_value
        );
        assert!(text_rect.max_x() <= preview_layout.bookmark.rect.x + 0.5);
        assert!(preview_layout.bookmark.rect.max_x() <= preview_layout.card_rect.max_x() + 0.5);
    }

    #[test]
    fn landscape_size_preview_clamps_clear_of_free_rect() {
        let theme = CapyTheme::dark_default();
        let loc = Localizer::shared(UiLanguage::English);
        let viewport = Rect::new(0.0, 0.0, 891.0, 412.0);
        let window_pill = Rect::new(735.0, 12.0, 144.0, 44.0);
        let grid = Rect::new(8.0, 12.0, 98.0, 348.0);
        let free_rect = Rect::new(grid.max_x() + 8.0, window_pill.max_y() + 8.0, 883.0 - (grid.max_x() + 8.0), 400.0 - (window_pill.max_y() + 8.0));
        let strip = Rect::new(843.0, 64.0, 40.0, 148.0);
        let handle = Rect::new(843.0, 72.0, 40.0, 16.0);
        let (preview_layout, _) = capture([891.0, 412.0], |ctx| {
            paint_brush_slider_preview(
                ctx,
                &theme,
                &BrushSliderPreviewSpec {
                    control: ToolbarControl::BrushSizeSlider,
                    tile_style: TileStyle::Medium,
                    axis: Axis::Vertical,
                    value: 64.0,
                    handle_rect: handle,
                    strip_rect: strip,
                    viewport,
                    free_rect: Some(free_rect),
                    stamp_texture: None,
                    bookmarked: false,
                    bookmark_state: Interaction::default(),
                    localizer: &loc,
                },
            )
            .expect("landscape size preview")
        });
        let card = preview_layout.card_rect;
        assert!(card.y >= free_rect.y - 0.5 && card.max_y() <= free_rect.max_y() + 0.5);
        assert!(card.x >= free_rect.x - 0.5 && card.max_x() <= free_rect.max_x() + 0.5);
        assert!(card.intersect(window_pill).is_empty(), "preview {card:?} overlapped window_pill {window_pill:?}");
        assert!(card.intersect(grid).is_empty(), "preview {card:?} overlapped grid {grid:?}");
    }

    fn srgb_luminance(rgb: [f32; 3]) -> f32 {
        let ch = |v: f32| {
            let v = v.clamp(0.0, 1.0);
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * ch(rgb[0]) + 0.7152 * ch(rgb[1]) + 0.0722 * ch(rgb[2])
    }

    fn contrast_ratio_f32(a: [f32; 3], b: [f32; 3]) -> f32 {
        let la = srgb_luminance(a);
        let lb = srgb_luminance(b);
        let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn contrast_ratio_rgb(a: [u8; 3], b: [u8; 3]) -> f32 {
        contrast_ratio_f32(a.map(|u| f32::from(u) / 255.0), b.map(|u| f32::from(u) / 255.0))
    }

    #[test]
    fn phone_edge_slider_two_tone_channel_cpu_contrast_footprint_and_desktop_parity() {
        let blend_over = |fg: [f32; 4], bg: [f32; 3]| -> [f32; 3] {
            let a = fg[3].clamp(0.0, 1.0);
            [0, 1, 2].map(|i| fg[i] * a + bg[i] * (1.0 - a))
        };
        let blend_linear_overlay = |backing: [f32; 4], cov_bk: f32, fg: [f32; 4], cov_fg: f32, bg: [f32; 3]| -> [f32; 3] {
            let srgb_to_lin = |v: f32| {
                let v = v.clamp(0.0, 1.0);
                if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            let lin_to_srgb = |v: f32| {
                let v = v.clamp(0.0, 1.0);
                if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
            };
            let a1 = (backing[3] * cov_bk).clamp(0.0, 1.0);
            let a2 = (fg[3] * cov_fg).clamp(0.0, 1.0);
            let p_a = a2 + a1 * (1.0 - a2);
            if p_a <= 1e-6 {
                return bg;
            }
            let p_rgb = [0, 1, 2].map(|i| fg[i] * a2 + backing[i] * a1 * (1.0 - a2));
            [0, 1, 2].map(|i| {
                let unp = (p_rgb[i] / p_a).clamp(0.0, 1.0);
                lin_to_srgb(srgb_to_lin(unp) * p_a + srgb_to_lin(bg[i]) * (1.0 - p_a))
            })
        };
        let themes = [("light", CapyTheme::light_default()), ("dark", CapyTheme::dark_default())];
        let bindings = [
            ("size", ToolbarNumericBinding::BrushSize),
            ("strength", ToolbarNumericBinding::BrushStrength),
        ];
        let backgrounds: [(&str, [f32; 3]); 5] = [
            ("white", [1.0, 1.0, 1.0]),
            ("black", [0.0, 0.0, 0.0]),
            ("grey50", [128.0 / 255.0, 128.0 / 255.0, 128.0 / 255.0]),
            ("brown", [90.0 / 255.0, 70.0 / 255.0, 65.0 / 255.0]),
            ("light_green", [190.0 / 255.0, 220.0 / 255.0, 150.0 / 255.0]),
        ];
        let safe_rect = Rect::new(0.0, 0.0, 390.0, 844.0);
        let rect = Rect::new(8.0, 120.0, 40.0, 192.0);
        for (theme_name, ref theme) in themes {
            for (bind_name, binding) in bindings {
                let (_, phone_cmds) = capture([390.0, 844.0], |ctx| {
                    paint_phone_edge_slider(
                        ctx,
                        theme,
                        &PhoneEdgeSliderSpec {
                            rect,
                            safe_rect,
                            binding,
                            fill: 0.5,
                            stretch_distance: 96.0,
                            bookmarks: &[],
                            thumb_transform: TransformId::ROOT,
                            state: Interaction::default(),
                        },
                    )
                });
                let polys: Vec<_> = phone_cmds
                    .iter()
                    .filter_map(|cmd| match cmd {
                        DrawCmd::Polyline { vertices, .. } => Some(vertices.as_ref()),
                        _ => None,
                    })
                    .collect();
                assert_eq!(polys.len(), 2, "{theme_name} {bind_name}: expected backing + foreground");
                let (backing, fg) = (polys[0], polys[1]);
                for end in 0..2 {
                    let backing_lum = srgb_luminance([backing[end].color[0], backing[end].color[1], backing[end].color[2]]);
                    if theme.palette.dark {
                        assert!(backing_lum < 0.01, "dark theme rail edge must be dark, lum={backing_lum}");
                    } else {
                        assert!(backing_lum > 0.99, "light theme rail edge must be light, lum={backing_lum}");
                    }
                    assert!(
                        (backing[end].width - fg[end].width) * 0.5 <= 2.0 + 0.01,
                        "{theme_name} {bind_name} end {end}: backing expansion > 2 px/side"
                    );
                    let backing_cap = backing[end].cubic_cap_depth.unwrap_or(0.0);
                    let fg_cap = fg[end].cubic_cap_depth.unwrap_or(0.0);
                    assert!((backing_cap - fg_cap) <= 2.0 + 0.01);
                    let aa_backing = [
                        backing[end].color[0],
                        backing[end].color[1],
                        backing[end].color[2],
                        backing[end].color[3] * 0.6,
                    ];
                    for (bg_name, bg) in backgrounds {
                        let halo_full = blend_over(backing[end].color, bg);
                        let halo_aa = blend_over(aa_backing, bg);
                        let center = blend_over(fg[end].color, halo_full);
                        let peak_srgb = contrast_ratio_f32(halo_aa, bg).max(contrast_ratio_f32(center, bg));
                        assert!(
                            peak_srgb >= 1.5,
                            "{theme_name} {bind_name} end {end} on {bg_name} (srgb aa60): contrast {peak_srgb:.2} < 1.5"
                        );
                        let halo_lin_aa = blend_linear_overlay(backing[end].color, 0.6, fg[end].color, 0.0, bg);
                        let center_lin = blend_linear_overlay(backing[end].color, 1.0, fg[end].color, 1.0, bg);
                        let peak_lin = contrast_ratio_f32(halo_lin_aa, bg).max(contrast_ratio_f32(center_lin, bg));
                        assert!(
                            peak_lin >= 1.5,
                            "{theme_name} {bind_name} end {end} on {bg_name} (linear aa60): contrast {peak_lin:.2} < 1.5"
                        );
                    }
                }

                let desk_rect = Rect::new(16.0, 12.0, 44.0, 216.0);
                let geom = BrushSliderGeometry::compute(
                    desk_rect,
                    Axis::Vertical,
                    TileStyle::Small,
                    ToolbarSliderStyle { show_value: false, expand: false },
                    BrushSliderMount::Tile,
                );
                let (_, desk_cmds) = capture([120.0, 240.0], |ctx| {
                    BrushWedgeSlider {
                        binding,
                        geom,
                        tile_style: TileStyle::Small,
                        value_text: "",
                        unit: "",
                        title: "",
                        bookmarks: &[],
                        thumb_transform: TransformId::ROOT,
                        state: Interaction::default(),
                        cap_state: Interaction::default(),
                    }
                    .paint(ctx, theme);
                });
                let paint = TOOLBAR_SLIDER_PAINT;
                let (narrow, low, high) = match binding {
                    ToolbarNumericBinding::BrushSize => (paint.narrow, WEDGE_ALPHA, WEDGE_ALPHA),
                    ToolbarNumericBinding::BrushStrength => (paint.wide, OPACITY_LOW_ALPHA, OPACITY_HIGH_ALPHA),
                };
                let tr = geom.travel_rect;
                let cx = tr.x + tr.width * 0.5;
                let expected = DrawCmd::Polyline {
                    vertices: vec![
                        PolylineVertex::new([cx, tr.max_y()], 2.0 * narrow, theme.palette.text.with_alpha(low).0).with_cubic_cap(paint.tip[0]),
                        PolylineVertex::new([cx, tr.y + paint.tip[0]], 2.0 * paint.wide, theme.palette.text.with_alpha(high).0).with_cubic_cap(paint.tip[0] + paint.tip[1]),
                    ]
                    .into(),
                    closed: false,
                    transform: TransformId::ROOT,
                    clip: None,
                    effect: ctk_scene::EffectId::ROOT,
                };
                let actual: Vec<_> = desk_cmds.into_iter().filter(|c| matches!(c, DrawCmd::Polyline { .. })).collect();
                assert_eq!(actual, vec![expected], "desktop BrushWedgeSlider changed for {theme_name} {bind_name}");
            }
        }
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn phone_edge_slider_two_tone_channel_meets_contrast_footprint_and_desktop_parity() {
        use ctk_scene::{SceneTransaction, Size, TransformTree};
        use std::sync::Arc;

        let extent = [80u32, 240u32];
        let extent_f = extent.map(|v| v as f32);
        let safe_rect = Rect::from_size(extent_f);
        let themes = [("light", CapyTheme::light_default()), ("dark", CapyTheme::dark_default())];
        let bindings = [
            ("size", ToolbarNumericBinding::BrushSize),
            ("strength", ToolbarNumericBinding::BrushStrength),
        ];
        let backgrounds: [(&str, [f32; 4], [u8; 3]); 5] = [
            ("white", [1.0, 1.0, 1.0, 1.0], [255, 255, 255]),
            ("black", [0.0, 0.0, 0.0, 1.0], [0, 0, 0]),
            ("grey50", [128.0 / 255.0, 128.0 / 255.0, 128.0 / 255.0, 1.0], [128, 128, 128]),
            ("brown", [90.0 / 255.0, 70.0 / 255.0, 65.0 / 255.0, 1.0], [90, 70, 65]),
            ("light_green", [190.0 / 255.0, 220.0 / 255.0, 150.0 / 255.0, 1.0], [190, 220, 150]),
        ];
        let poses = [
            ("resting", Rect::new(-20.0, 24.0, 40.0, 192.0), 0usize..12usize),
            ("popped", Rect::new(8.0, 24.0, 40.0, 192.0), 18usize..38usize),
        ];

        for (pose_name, rect, ref x_band) in poses {
            for (theme_name, ref theme) in themes {
                for (bind_name, binding) in bindings {
                    for (bg_name, bg_color, bg_rgb) in backgrounds {
                        let (_, mut cmds) = capture(extent_f, |ctx| {
                            paint_phone_edge_slider(
                                ctx,
                                theme,
                                &PhoneEdgeSliderSpec {
                                    rect,
                                    safe_rect,
                                    binding,
                                    fill: 0.5,
                                    stretch_distance: 96.0,
                                    bookmarks: &[],
                                    thumb_transform: TransformId::ROOT,
                                    state: Interaction::default(),
                                },
                            )
                        });
                        let geom = BrushSliderGeometry::compute(
                            rect,
                            Axis::Vertical,
                            TileStyle::Medium,
                            ToolbarSliderStyle::default(),
                            BrushSliderMount::Standalone,
                        );
                        let mut transforms = TransformTree::new();
                        let thumb_tx = transforms.push(
                            None,
                            geom.thumb_offset(0.5),
                            [1.0, 1.0],
                        );
                        for cmd in &mut cmds {
                            if let DrawCmd::QuadSdf { transform, .. } = cmd {
                                *transform = thumb_tx;
                            }
                        }
                        let mut full_cmds = vec![DrawCmd::QuadSdf {
                            rect: Rect::from_size(extent_f),
                            radii: Radii::ZERO,
                            shape: ctk_scene::ShapeKind::default(),
                            fill: bg_color,
                            border_color: [0.0; 4],
                            border_width: 0.0,
                            transform: TransformId::ROOT,
                            clip: None,
                            effect: ctk_scene::EffectId::ROOT,
                        }];
                        full_cmds.extend(cmds);
                        let mut tx = SceneTransaction::empty(Size::new(extent_f[0], extent_f[1]), 1.0);
                        Arc::make_mut(&mut tx.display_list).commands = full_cmds;
                        tx.transforms = transforms;
                        let rgba = crate::color_shaders::gpu_tests::render_scene(extent, &tx, None);

                        let band_contrast = |ys: std::ops::Range<usize>| -> f32 {
                            let mut peaks: Vec<f32> = ys
                                .map(|y| {
                                    x_band
                                        .clone()
                                        .map(|x| {
                                            let i = (y * extent[0] as usize + x) * 4;
                                            contrast_ratio_rgb([rgba[i], rgba[i + 1], rgba[i + 2]], bg_rgb)
                                        })
                                        .fold(1.0_f32, f32::max)
                                })
                                .collect();
                            peaks.sort_by(f32::total_cmp);
                            peaks[peaks.len() / 2]
                        };
                        let upper = band_contrast(54..96);
                        let lower = band_contrast(144..176);
                        assert!(
                            upper >= 1.5 && lower >= 1.5,
                            "{pose_name} {theme_name} {bind_name} on {bg_name}: upper={upper:.2} lower={lower:.2} (< 1.5)"
                        );
                    }
                }
            }
        }

        let footprint_rect = Rect::new(8.0, 24.0, 40.0, 192.0);
        let bbox_of = |rgba: &[u8]| -> (usize, usize, usize, usize) {
            let (mut min_x, mut max_x, mut min_y, mut max_y) = (usize::MAX, 0, usize::MAX, 0);
            for y in 0..extent[1] as usize {
                for x in 0..extent[0] as usize {
                    if rgba[(y * extent[0] as usize + x) * 4 + 3] > 0 {
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                    }
                }
            }
            (min_x, max_x, min_y, max_y)
        };
        for (_, ref theme) in themes {
            for (_, binding) in bindings {
                let geom = BrushSliderGeometry::compute(
                    footprint_rect,
                    Axis::Vertical,
                    TileStyle::Medium,
                    ToolbarSliderStyle::default(),
                    BrushSliderMount::Standalone,
                );
                let (_, mut base_cmds) = capture(extent_f, |ctx| {
                    BrushWedgeSlider {
                        binding,
                        geom,
                        tile_style: TileStyle::Medium,
                        value_text: "",
                        unit: "",
                        title: "",
                        bookmarks: &[],
                        thumb_transform: TransformId::ROOT,
                        state: Interaction::default(),
                        cap_state: Interaction::default(),
                    }
                    .paint(ctx, theme);
                });
                base_cmds.retain(|cmd| matches!(cmd, DrawCmd::Polyline { .. }));
                let (_, mut phone_cmds) = capture(extent_f, |ctx| {
                    paint_phone_edge_slider(
                        ctx,
                        theme,
                        &PhoneEdgeSliderSpec {
                            rect: footprint_rect,
                            safe_rect,
                            binding,
                            fill: 0.5,
                            stretch_distance: 96.0,
                            bookmarks: &[],
                            thumb_transform: TransformId::ROOT,
                            state: Interaction::default(),
                        },
                    );
                });
                phone_cmds.retain(|cmd| matches!(cmd, DrawCmd::Polyline { .. }));
                let base_box = bbox_of(&crate::color_shaders::gpu_tests::render_draw_commands(extent, base_cmds));
                let phone_box = bbox_of(&crate::color_shaders::gpu_tests::render_draw_commands(extent, phone_cmds));
                assert!(base_box.0.saturating_sub(phone_box.0) <= 2, "{base_box:?} vs {phone_box:?}");
                assert!(phone_box.1.saturating_sub(base_box.1) <= 2, "{base_box:?} vs {phone_box:?}");
                assert!(base_box.2.saturating_sub(phone_box.2) <= 2, "{base_box:?} vs {phone_box:?}");
                assert!(phone_box.3.saturating_sub(base_box.3) <= 2, "{base_box:?} vs {phone_box:?}");
            }
        }

        let desk_rect = Rect::new(16.0, 12.0, 44.0, 216.0);
        for (theme_name, ref theme) in themes {
            for (bind_name, binding) in bindings {
                let geom = BrushSliderGeometry::compute(
                    desk_rect,
                    Axis::Vertical,
                    TileStyle::Small,
                    ToolbarSliderStyle { show_value: false, expand: false },
                    BrushSliderMount::Tile,
                );
                let (_, actual_cmds) = capture(extent_f, |ctx| {
                    BrushWedgeSlider {
                        binding,
                        geom,
                        tile_style: TileStyle::Small,
                        value_text: "",
                        unit: "",
                        title: "",
                        bookmarks: &[],
                        thumb_transform: TransformId::ROOT,
                        state: Interaction::default(),
                        cap_state: Interaction::default(),
                    }
                    .paint(ctx, theme);
                });
                let paint = TOOLBAR_SLIDER_PAINT;
                let (narrow, low, high) = match binding {
                    ToolbarNumericBinding::BrushSize => (paint.narrow, WEDGE_ALPHA, WEDGE_ALPHA),
                    ToolbarNumericBinding::BrushStrength => (paint.wide, OPACITY_LOW_ALPHA, OPACITY_HIGH_ALPHA),
                };
                let tr = geom.travel_rect;
                let cx = tr.x + tr.width * 0.5;
                let ref_poly = DrawCmd::Polyline {
                    vertices: vec![
                        PolylineVertex::new([cx, tr.max_y()], 2.0 * narrow, theme.palette.text.with_alpha(low).0).with_cubic_cap(paint.tip[0]),
                        PolylineVertex::new([cx, tr.y + paint.tip[0]], 2.0 * paint.wide, theme.palette.text.with_alpha(high).0).with_cubic_cap(paint.tip[0] + paint.tip[1]),
                    ]
                    .into(),
                    closed: false,
                    transform: TransformId::ROOT,
                    clip: None,
                    effect: ctk_scene::EffectId::ROOT,
                };
                let actual_poly: Vec<_> = actual_cmds.iter().filter(|c| matches!(c, DrawCmd::Polyline { .. })).cloned().collect();
                assert_eq!(actual_poly.len(), 1, "{theme_name} {bind_name}");
                let actual_px = crate::color_shaders::gpu_tests::render_draw_commands(extent, actual_poly);
                let ref_px = crate::color_shaders::gpu_tests::render_draw_commands(extent, vec![ref_poly]);
                assert_eq!(actual_px, ref_px, "desktop BrushWedgeSlider changed for {theme_name} {bind_name}");
            }
        }
    }
}
