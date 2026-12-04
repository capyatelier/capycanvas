use accesskit::{Action, Node, Role};
use ctk::a11y::ak_rect;
use ctk::{DoubleClickTracker, PointerPhase, TypeStyle, Update};
use ctk_scene::{Color, CursorIcon, Rect, TextAlign};
use layer_core::color::RgbSpace;
use layer_ui::{
    ColorAction, ColorPanelLayout, ColorShape, ColorSlot, ColorWheelGeometry, ColorWheelPart,
    ContactPhase, HdrIntensityArc, MessageId, Panel, PanelScrollMeasurement, UiAction,
    okhsv_hue_parameters,
};
use layer_ui_kit::components::charts::{
    paint_color_marker, paint_color_wheel_cmd, paint_hdr_arc_cmd, paint_hdr_swatch_ring,
    paint_hdr_zero_tick,
};
use layer_ui_kit::components::controls::{TextRole, paint_circle_icon_button, paint_text_styled};

use crate::a11y::{COLOR_WHEEL_NODE_ID, HDR_ARC_NODE_ID};
use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule, PanelPart,
    handle_action_button_pointer, linear_srgb_from_rgb_color,
};

use layer_ui_kit::metrics::color::*;
use layer_ui_kit::metrics::panel::MIN_BODY_EXTENT;

const POLICY_HDR_EV_MIN: f64 = -4.0;
const POLICY_HDR_EV_MAX: f64 = 4.0;
const POLICY_HDR_EV_STEP: f64 = 0.1;
const POLICY_HDR_RANGE_EPSILON: f32 = 0.0001;

enum ColorDrag {
    Wheel { wheel_rect: Rect, size: f32, part: ColorWheelPart },
    HdrArc { stage_rect: Rect, size: f32, range: [f32; 2] },
}

pub struct ColorPanel {
    drag: Option<ColorDrag>,
    last_arc_click: DoubleClickTracker,
    pending_release_seq: Option<u64>,
}

fn color_contact(phase: ContactPhase) -> AppIntent {
    AppIntent::Ui(UiAction::ColorContact { phase })
}

fn color_msg(action: ColorAction) -> AppIntent {
    AppIntent::Ui(UiAction::Color { action })
}

impl ColorPanel {
    pub fn new() -> Self {
        Self { drag: None, last_arc_click: DoubleClickTracker::new(), pending_release_seq: None }
    }

    pub(crate) fn has_extra_interaction(&self) -> bool {
        self.drag.is_some() || self.pending_release_seq.is_some()
    }

    fn cancel_interaction(&mut self) -> Update<AppIntent> {
        self.pending_release_seq = None;
        if self.drag.take().is_none() {
            return Update::ignored();
        }
        Update::intent(color_contact(ContactPhase::Cancel)).with_release()
    }
}

impl PanelModule for ColorPanel {
    fn panel(&self) -> Panel { Panel::Color }

    fn deps(&self) -> PanelDeps {
        PanelDeps::BRUSH_COLORS.union(PanelDeps::HDR).union(PanelDeps::PROOF)
    }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let wheel_w = ctx.inner_width.max(MIN_MEASURE_WIDTH);
        let layout = if ctx.snapshot.is_float_document {
            ColorPanelLayout::with_hdr(wheel_w)
        } else {
            ColorPanelLayout::new(wheel_w)
        };
        (layout.map_or(wheel_w, |l| l.height().ceil()) + MEASURE_EXTRA_HEIGHT, None)
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_SIZE || body.height < MIN_BODY_SIZE {
            return;
        }
        let m = ctx.theme.metrics;
        let pad = m.spacing.panel_inset;
        let inner_w = (body.width - pad * 2.0).max(MIN_BODY_SIZE);
        let inner_h = (body.height - pad * 2.0).max(MIN_BODY_SIZE);
        let snapshot = ctx.snapshot;
        let hdr = snapshot.is_float_document;
        let (size, layout) = if let Some(fit) = ColorPanelLayout::fit(inner_w, Some(inner_h), 0.0, hdr) {
            (fit.size, fit.layout)
        } else {
            let fallback_size = inner_w.min(inner_h).clamp(FALLBACK_MIN_SIZE, FALLBACK_MAX_SIZE);
            let layout = if hdr {
                ColorPanelLayout::with_hdr(fallback_size)
            } else {
                ColorPanelLayout::new(fallback_size)
            };
            let Some(l) = layout else { return };
            (fallback_size, l)
        };
        let stage_h = layout.height();
        let origin_x = body.x + (body.width - size) * 0.5;
        let origin_y = body.y + pad + ((inner_h - stage_h).max(0.0) * 0.5).min(pad);
        let stage_r = Rect::new(origin_x, origin_y, size, stage_h);
        let at = |b: [f32; 4]| Rect::new(origin_x + b[0], origin_y + b[1], b[2], b[3]);

        let wheel_r = at(layout.wheel);
        let colors_state = &snapshot.brush.colors;
        let hue = colors_state.wheel_components()[0];
        let shape_id: f32 = match colors_state.shape {
            ColorShape::Circle => 0.0,
            ColorShape::Square => 1.0,
            ColorShape::Triangle => 2.0,
        };
        let ok = okhsv_hue_parameters(colors_state.rgb_space(), hue);
        let ev = if hdr { colors_state.hdr_intensity() } else { 0.0 };
        let gain = if hdr { ev.exp2() } else { 1.0 };
        let headroom = if !hdr {
            0.0
        } else if snapshot.preview_sdr {
            1.0
        } else {
            snapshot.display_headroom.max(1.0)
        };
        let rendition = ctx.optimistic_sdr.unwrap_or(snapshot.sdr_rendition);
        let hdr_range = hdr.then(|| HdrIntensityArc::range(ev, colors_state.hdr_depth()));

        let stage_part = PanelPart::ColorWheelStage {
            stage_size: size,
            wheel_offset: [wheel_r.x - stage_r.x, wheel_r.y - stage_r.y],
            wheel_size: wheel_r.width,
            shape: colors_state.shape,
            hdr_range,
            hdr_sensitive: colors_state.slot != ColorSlot::Transparent,
        };
        ctx.push_part_cursor(stage_r, CursorIcon::Crosshair, stage_part);
        if ctx.interactive() {
            let loc = &snapshot.settings.localization;
            ctx.declare(None, COLOR_WHEEL_NODE_ID, || {
                let mut wheel = Node::new(Role::ColorWell);
                wheel.set_label(&*loc.text(MessageId::WORKSPACE_CONTROL_COLOR_WHEEL));
                wheel.set_bounds(ak_rect(wheel_r));
                wheel.add_action(Action::Focus);
                wheel
            });
            if hdr_range.is_some() {
                ctx.declare(None, HDR_ARC_NODE_ID, || {
                    let mut arc = Node::new(Role::Slider);
                    arc.set_label(&*loc.text(MessageId::NATIVE_COLOR_INTENSITY_EV));
                    arc.set_bounds(ak_rect(stage_r));
                    arc.set_numeric_value(f64::from(ev));
                    arc.set_min_numeric_value(POLICY_HDR_EV_MIN);
                    arc.set_max_numeric_value(POLICY_HDR_EV_MAX);
                    arc.set_numeric_value_step(POLICY_HDR_EV_STEP);
                    arc.add_action(Action::SetValue);
                    arc
                });
            }
        }

        paint_color_wheel_cmd(&mut ctx.paint, wheel_r, [
            hue, shape_id, gain, headroom,
            ok[0], ok[1], ok[2], ok[3],
            rendition.exposure, rendition.headroom, 1.0, 0.0,
        ]);
        ctx.record(ElementKind::CustomDrawing, wheel_r, None);

        if let Some(geom) = ColorWheelGeometry::new(wheel_r.width) {
            let marker_r = geom.marker_radius();
            let hue_pt = colors_state.wheel_hue_marker(&geom, hue);
            let hue_srgb = colors_state.wheel_hue_color_in(hue, RgbSpace::Srgb);
            let dec = |v: f32| RgbSpace::Srgb.decode(f64::from(v)) as f32;
            let hue_lin = [dec(hue_srgb[0]), dec(hue_srgb[1]), dec(hue_srgb[2]), 1.0];
            let hue_pos = [wheel_r.x + hue_pt[0], wheel_r.y + hue_pt[1]];
            paint_color_marker(&mut ctx.paint, ctx.theme, hue_pos, marker_r, hue_lin, 0.0, rendition);
            let field_pt = colors_state.wheel_marker(&geom);
            let mut def_lin = linear_srgb_from_rgb_color(colors_state.definition());
            def_lin[3] = 1.0;
            let field_pos = [wheel_r.x + field_pt[0], wheel_r.y + field_pt[1]];
            paint_color_marker(
                &mut ctx.paint, ctx.theme, field_pos, marker_r, def_lin, headroom, rendition,
            );
        }

        if let Some(range) = hdr_range
            && let Some(arc) = HdrIntensityArc::new(size)
        {
            let base_lin = linear_srgb_from_rgb_color(colors_state.picker_base());
            let shift = if headroom > 0.0 && headroom <= 1.0 { rendition.exposure } else { 0.0 };
            paint_hdr_arc_cmd(&mut ctx.paint, stage_r, [
                base_lin[0], base_lin[1], base_lin[2], range[0] + shift,
                range[1] + shift, arc.radius, arc.width, arc.end_angle(),
                arc.center[0], arc.center[1], headroom, rendition.headroom,
            ]);
            let tick = arc.zero_tick(range);
            let tick_cx = origin_x + (tick[0][0] + tick[1][0]) * 0.5;
            let tick_cy = origin_y + (tick[0][1] + tick[1][1]) * 0.5;
            paint_hdr_zero_tick(&mut ctx.paint, ctx.theme, tick_cx, tick_cy);
            let span = (range[1] - range[0]).max(POLICY_HDR_RANGE_EPSILON);
            let frac = ((ev - range[0]) / span).clamp(0.0, 1.0);
            let marker_pt = arc.point(frac);
            let ev_gain = ev.exp2();
            let ev_lin = [base_lin[0] * ev_gain, base_lin[1] * ev_gain, base_lin[2] * ev_gain, 1.0];
            let ev_pos = [origin_x + marker_pt[0], origin_y + marker_pt[1]];
            paint_color_marker(
                &mut ctx.paint, ctx.theme, ev_pos, arc.marker_radius, ev_lin, headroom, rendition,
            );
            let ev_text = format!("{ev:+.2} EV");
            let cap_y = (origin_y + arc.center[1] + arc.radius + arc.width * 0.5 + HDR_CAPTION_GAP)
                .min(body.max_y() - m.typography.label.line_height);
            let ev_r = Rect::new(body.x + pad, cap_y, inner_w, m.typography.label.line_height);
            let cap_size = layout
                .intensity_caption
                .font_size
                .clamp(HDR_CAPTION_MIN_FONT, m.typography.label.size);
            let style = TypeStyle {
                size: cap_size,
                line_height: m.typography.label.line_height,
                weight: m.typography.body.weight,
            };
            paint_text_styled(
                &mut ctx.paint, ev_r, ev_text.as_str(), style,
                ctx.theme.palette.text, TextAlign::Center, Some(1),
            );
            ctx.record(ElementKind::Slider, stage_r, None);
            ctx.record(ElementKind::TextRun, ev_r, Some(ev_text.as_str()));
        }

        let (bg_r, fg_r, tr_r) = (at(layout.background), at(layout.foreground), at(layout.transparent));
        let fg = (ColorSlot::Foreground, fg_r, linear_srgb_from_rgb_color(colors_state.foreground));
        let bg = (ColorSlot::Background, bg_r, linear_srgb_from_rgb_color(colors_state.background));
        let tr = (ColorSlot::Transparent, tr_r, Color::TRANSPARENT.0);
        let swatch_order = if colors_state.front_swatch() == ColorSlot::Background {
            [fg, bg, tr]
        } else {
            [bg, fg, tr]
        };
        for (slot, rect, lin_rgba) in swatch_order {
            let active = colors_state.slot == slot;
            let sw_h = if slot == ColorSlot::Transparent { 0.0 } else { headroom };
            paint_hdr_swatch_ring(&mut ctx.paint, ctx.theme, rect, lin_rgba, sw_h, rendition, active);
            ctx.record(ElementKind::Button, rect, None);
            ctx.push_circle_action_hit(rect, UiAction::Color { action: ColorAction::Select { slot } });
        }

        for (shape_rect, shape) in layout.shapes.into_iter().zip(colors_state.other_shapes()) {
            let action = UiAction::Color { action: ColorAction::Shape { shape } };
            paint_color_icon_button(ctx, at(shape_rect), shape_icon(shape), action);
        }
        let swap = UiAction::Color { action: ColorAction::Swap };
        paint_color_icon_button(ctx, at(layout.swap), "layer-color-swap-symbolic", swap);
        let edit = UiAction::Color { action: ColorAction::ToggleReadout };
        paint_color_icon_button(ctx, at(layout.edit), "document-edit-symbolic", edit);

        let values = colors_state.readout_text();
        let readout_text = format!(
            "{} {} {} {}",
            colors_state.readout.label(colors_state.shape), values[0], values[1], values[2],
        );
        let text_r = Rect::new(
            body.x + pad,
            body.y + m.spacing.sm,
            inner_w.min(READOUT_MAX_WIDTH),
            m.typography.body.line_height,
        );
        ctx.record(ElementKind::Button, text_r, None);
        ctx.text(text_r, readout_text.as_str(), TextRole::TinySecondary, TextAlign::Center);
        ctx.push_action_hit(text_r, UiAction::Color { action: ColorAction::ToggleReadout });
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => match event.phase {
                PointerPhase::Down => {
                    if let Some(PanelPart::ColorWheelStage {
                        stage_size, wheel_offset, wheel_size, shape, hdr_range, hdr_sensitive,
                    }) = part
                    {
                        let stage_rect = hit_rect;
                        let wheel_rect = Rect::new(
                            hit_rect.x + wheel_offset[0], hit_rect.y + wheel_offset[1],
                            *wheel_size, *wheel_size,
                        );
                        let wheel_pt = [event.pos[0] - wheel_rect.x, event.pos[1] - wheel_rect.y];
                        if let Some(wheel_part) = ColorWheelGeometry::new(*wheel_size)
                            .and_then(|g| g.hit_shape(wheel_pt, *shape))
                        {
                            self.drag = Some(ColorDrag::Wheel {
                                wheel_rect,
                                size: *wheel_size,
                                part: wheel_part,
                            });
                            self.pending_release_seq = None;
                            let pick = ColorAction::PickWheel {
                                part: wheel_part,
                                point: wheel_pt,
                                size: *wheel_size,
                            };
                            return Update::intent(color_contact(ContactPhase::Down))
                                .with_intent(color_msg(pick))
                                .with_capture();
                        }
                        if let Some(range) = *hdr_range
                            && *hdr_sensitive
                        {
                            let stage_pt = [event.pos[0] - stage_rect.x, event.pos[1] - stage_rect.y];
                            if let Some(arc) =
                                HdrIntensityArc::new(*stage_size).filter(|a| a.contains(stage_pt))
                            {
                                if self.last_arc_click.record((), event.pos, event.now_ns) {
                                    let reset = ColorAction::HdrIntensity { stops: 0.0 };
                                    return Update::intent(color_contact(ContactPhase::Down))
                                        .with_intent(color_msg(reset))
                                        .with_intent(color_contact(ContactPhase::Up));
                                }
                                let drag = ColorDrag::HdrArc { stage_rect, size: *stage_size, range };
                                self.drag = Some(drag);
                                self.pending_release_seq = None;
                                let stops = arc.value(stage_pt, range);
                                return Update::intent(color_contact(ContactPhase::Down))
                                    .with_intent(color_msg(ColorAction::HdrIntensity { stops }))
                                    .with_capture();
                            }
                        }
                        return Update::consumed();
                    }
                    handle_action_button_pointer(event, part)
                }
                PointerPhase::Move => match self.drag {
                    Some(ColorDrag::Wheel { wheel_rect, size, part }) => {
                        let point = [event.pos[0] - wheel_rect.x, event.pos[1] - wheel_rect.y];
                        Update::intent(color_msg(ColorAction::PickWheel { part, point, size }))
                    }
                    Some(ColorDrag::HdrArc { stage_rect, size, range }) => {
                        if let Some(arc) = HdrIntensityArc::new(size) {
                            let pt = [event.pos[0] - stage_rect.x, event.pos[1] - stage_rect.y];
                            let stops = arc.value(pt, range);
                            Update::intent(color_msg(ColorAction::HdrIntensity { stops }))
                        } else {
                            Update::consumed()
                        }
                    }
                    None => Update::ignored(),
                },
                PointerPhase::Up => {
                    if self.drag.take().is_none() {
                        return Update::ignored();
                    }
                    self.pending_release_seq = Some(ctx.alloc_action_seq());
                    Update::intent(color_contact(ContactPhase::Up)).with_release()
                }
                PointerPhase::Cancel | PointerPhase::Leave => self.cancel_interaction(),
            },
            PanelEvent::Cancel => self.cancel_interaction(),
            PanelEvent::Reconcile { snapshot, .. } => {
                if self.pending_release_seq.is_some_and(|seq| snapshot.acked_action_seq >= seq) {
                    self.pending_release_seq = None;
                }
                Update::ignored()
            }
            PanelEvent::Scroll { .. }
            | PanelEvent::Key(_)
            | PanelEvent::Ime(_)
            | PanelEvent::FocusLost
            | PanelEvent::Host(_) => Update::ignored(),
        }
    }
}

fn shape_icon(shape: ColorShape) -> &'static str {
    match shape {
        ColorShape::Circle => "layer-color-circle-symbolic",
        ColorShape::Square => "layer-color-square-symbolic",
        ColorShape::Triangle => "layer-color-triangle-symbolic",
    }
}

fn paint_color_icon_button(
    ctx: &mut PanelContentContext<'_>, r: Rect, icon: &'static str, action: UiAction,
) {
    if r.width < MIN_BODY_EXTENT || r.height < MIN_BODY_EXTENT {
        return;
    }
    let state = ctx.interaction_for(&PanelPart::CircleAction(action.clone()), None);
    let ir = paint_circle_icon_button(&mut ctx.paint, ctx.theme, r, icon, state);
    ctx.record(ElementKind::Button, r, None);
    ctx.record(ElementKind::Icon, ir, Some(icon));
    ctx.push_circle_action_hit(r, action);
}
