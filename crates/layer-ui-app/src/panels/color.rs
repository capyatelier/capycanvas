use accesskit::{Action, Node, Role};
use ctk::a11y::ak_rect;
use layer_core::color::RgbSpace;
use layer_ui::{
    ColorAction, ColorPanelLayout, ColorShape, ColorSlot, ColorWheelGeometry, ColorWheelPart,
    ContactPhase, HdrIntensityArc, Panel, PanelScrollMeasurement, TRANSPARENCY_CHECKER_CELL,
    UiAction, UiSnapshot, okhsv_hue_parameters,
};
use ctk_scene::{Rect, TextAlign};
use ctk::{
    Span, place,
    DEFAULT_DOUBLE_CLICK_DIST, DEFAULT_DOUBLE_CLICK_NS, EventResponse, PointerEvent,
    PointerPhase,
};

use crate::a11y::{COLOR_WHEEL_NODE_ID, HDR_ARC_NODE_ID};
use crate::inventory::ElementKind;
use crate::color_shaders::{ColorControlKind, color_control_cmd};
use crate::hit::HitTarget;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppMsg, PanelDeps, PanelEventCtx, PanelMeasureContext, PanelView, handle_action_button_pointer,
    linear_srgb_from_rgb_color,
};

enum ColorDrag {
    Wheel { wheel_rect: Rect, size: f32, part: ColorWheelPart },
    HdrArc { stage_rect: Rect, size: f32, range: [f32; 2] },
}

pub struct ColorPanel {
    drag: Option<ColorDrag>,
    last_arc_click: Option<(u64, [f32; 2])>,
    pending_release_seq: Option<u64>,
}

impl ColorPanel {
    pub fn new() -> Self {
        Self {
            drag: None,
            last_arc_click: None,
            pending_release_seq: None,
        }
    }
}

impl PanelView for ColorPanel {
    fn panel(&self) -> Panel {
        Panel::Color
    }

    fn deps(&self) -> PanelDeps {
        PanelDeps::BRUSH_COLORS.union(PanelDeps::HDR).union(PanelDeps::PROOF)
    }

    fn has_extra_interaction(&self) -> bool {
        self.drag.is_some() || self.pending_release_seq.is_some()
    }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let wheel_w = ctx.inner_width.max(128.0);
        let layout = if ctx.snapshot.is_float_document {
            ColorPanelLayout::with_hdr(wheel_w)
        } else {
            ColorPanelLayout::new(wheel_w)
        };
        (layout.map_or(wheel_w, |l| l.height().ceil()) + 14.0, None)
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        paint_color_panel(ctx, body);
    }

    fn handle_pointer(
        &mut self,
        event: &PointerEvent,
        hit: Option<&HitTarget>,
        ctx: &mut PanelEventCtx<'_>,
    ) -> EventResponse<AppMsg> {
        match event.phase {
            PointerPhase::Down => {
                if let Some(HitTarget::ColorWheelStage {
                    stage_rect,
                    stage_size,
                    wheel_rect,
                    wheel_size,
                    shape,
                    hdr_range,
                    hdr_sensitive,
                }) = hit
                {
                    let wheel_pt = [event.pos[0] - wheel_rect.x, event.pos[1] - wheel_rect.y];
                    if let Some(part) = ColorWheelGeometry::new(*wheel_size).and_then(|g| g.hit_shape(wheel_pt, *shape)) {
                        self.drag = Some(ColorDrag::Wheel { wheel_rect: *wheel_rect, size: *wheel_size, part });
                        self.pending_release_seq = None;
                        return EventResponse::action(AppMsg::Ui(UiAction::ColorContact { phase: ContactPhase::Down }))
                            .with_msg(AppMsg::Ui(UiAction::Color { action: ColorAction::PickWheel { part, point: wheel_pt, size: *wheel_size } }))
                            .with_capture();
                    }
                    if let Some(range) = *hdr_range
                        && *hdr_sensitive
                    {
                        let stage_pt = [event.pos[0] - stage_rect.x, event.pos[1] - stage_rect.y];
                        if let Some(arc) = HdrIntensityArc::new(*stage_size).filter(|a| a.contains(stage_pt)) {
                            let arc_double = self.last_arc_click.is_some_and(|(prev_ns, prev_pos)| {
                                event.now_ns.saturating_sub(prev_ns) <= DEFAULT_DOUBLE_CLICK_NS
                                    && (event.pos[0] - prev_pos[0]).hypot(event.pos[1] - prev_pos[1]) <= DEFAULT_DOUBLE_CLICK_DIST
                            });
                            if arc_double {
                                self.last_arc_click = None;
                                return EventResponse::action(AppMsg::Ui(UiAction::ColorContact { phase: ContactPhase::Down }))
                                    .with_msg(AppMsg::Ui(UiAction::Color { action: ColorAction::HdrIntensity { stops: 0.0 } }))
                                    .with_msg(AppMsg::Ui(UiAction::ColorContact { phase: ContactPhase::Up }));
                            }
                            self.last_arc_click = Some((event.now_ns, event.pos));
                            self.drag = Some(ColorDrag::HdrArc { stage_rect: *stage_rect, size: *stage_size, range });
                            self.pending_release_seq = None;
                            return EventResponse::action(AppMsg::Ui(UiAction::ColorContact { phase: ContactPhase::Down }))
                                .with_msg(AppMsg::Ui(UiAction::Color { action: ColorAction::HdrIntensity { stops: arc.value(stage_pt, range) } }))
                                .with_capture();
                        }
                    }
                    return EventResponse::consumed();
                }
                handle_action_button_pointer(event, hit)
            }
            PointerPhase::Move => match self.drag {
                Some(ColorDrag::Wheel { wheel_rect, size, part }) => EventResponse::action(AppMsg::Ui(UiAction::Color {
                    action: ColorAction::PickWheel { part, point: [event.pos[0] - wheel_rect.x, event.pos[1] - wheel_rect.y], size },
                })),
                Some(ColorDrag::HdrArc { stage_rect, size, range }) => {
                    if let Some(arc) = HdrIntensityArc::new(size) {
                        let stage_pt = [event.pos[0] - stage_rect.x, event.pos[1] - stage_rect.y];
                        EventResponse::action(AppMsg::Ui(UiAction::Color { action: ColorAction::HdrIntensity { stops: arc.value(stage_pt, range) } }))
                    } else {
                        EventResponse::consumed()
                    }
                }
                None => EventResponse::default(),
            },
            PointerPhase::Up => {
                if self.drag.take().is_none() {
                    return EventResponse::default();
                }
                self.pending_release_seq = Some(ctx.alloc_action_seq());
                EventResponse::action(AppMsg::Ui(UiAction::ColorContact { phase: ContactPhase::Up })).with_release()
            }
            PointerPhase::Cancel | PointerPhase::Leave => self.cancel_interaction(ctx),
        }
    }

    fn cancel_interaction(&mut self, _ctx: &mut PanelEventCtx<'_>) -> EventResponse<AppMsg> {
        self.pending_release_seq = None;
        if self.drag.take().is_none() {
            return EventResponse::default();
        }
        EventResponse::action(AppMsg::Ui(UiAction::ColorContact { phase: ContactPhase::Cancel })).with_release()
    }

    fn reconcile(&mut self, snapshot: &UiSnapshot, _scale: f32) -> bool {
        if self.pending_release_seq.is_some_and(|seq| snapshot.acked_action_seq >= seq) {
            self.pending_release_seq = None;
        }
        false
    }
}

fn shape_icon(shape: ColorShape) -> &'static str {
    match shape {
        ColorShape::Circle => "layer-color-circle-symbolic",
        ColorShape::Square => "layer-color-square-symbolic",
        ColorShape::Triangle => "layer-color-triangle-symbolic",
    }
}

fn paint_hdr_swatch(
    ctx: &mut PanelContentContext<'_>,
    rect: Rect,
    lin: [f32; 4],
    radius: f32,
    headroom: f32,
    rendition: layer_core::color::hdr::SdrRendition,
) {
    ctx.out.list.push(color_control_cmd(
        rect,
        ColorControlKind::HdrSwatch,
        [
            lin[0], lin[1], lin[2], lin[3], radius, 1.0, headroom, TRANSPARENCY_CHECKER_CELL,
            rendition.exposure, rendition.headroom, 0.0, 0.0,
        ],
        ctx.tx,
        Some(ctx.clip),
        ctx.effect,
    ));
}

fn paint_color_marker(
    ctx: &mut PanelContentContext<'_>,
    center: [f32; 2],
    radius: f32,
    linear_rgba: [f32; 4],
    headroom: f32,
    rendition: layer_core::color::hdr::SdrRendition,
) {
    let fill_r = Rect::new(center[0] - radius, center[1] - radius, radius * 2.0, radius * 2.0);
    paint_hdr_swatch(ctx, fill_r, linear_rgba, radius, headroom, rendition);
    for (outset, width, color) in [(2.0_f32, 2.0_f32, [0.0, 0.0, 0.0, 0.5]), (1.0, 2.0, [1.0, 1.0, 1.0, 1.0])] {
        let r = radius + outset;
        ctx.circle(Rect::new(center[0] - r, center[1] - r, r * 2.0, r * 2.0), [0.0; 4], color, width, ctx.tx, ctx.clip);
    }
}

pub fn paint_color_panel(ctx: &mut PanelContentContext<'_>, body: Rect) {
    if body.width < 48.0 || body.height < 48.0 {
        return;
    }
    let theme = *ctx.theme;
    let pad = theme.spacing.panel_inset;
    let inner_w = (body.width - pad * 2.0).max(48.0);
    let inner_h = (body.height - pad * 2.0).max(48.0);
    let hdr = ctx.snapshot.is_float_document;
    let (size, layout) = if let Some(fit) = ColorPanelLayout::fit(inner_w, Some(inner_h), 0.0, hdr) {
        (fit.size, fit.layout)
    } else {
        let fallback_size = inner_w.min(inner_h).clamp(128.0, 260.0);
        let Some(l) = (if hdr { ColorPanelLayout::with_hdr(fallback_size) } else { ColorPanelLayout::new(fallback_size) }) else {
            return;
        };
        (fallback_size, l)
    };
    let stage_h = layout.height();
    let origin_x = body.x + (body.width - size) * 0.5;
    let origin_y = body.y + pad + ((inner_h - stage_h).max(0.0) * 0.5).min(pad);
    let stage_r = Rect::new(origin_x, origin_y, size, stage_h);
    let at = |b: [f32; 4]| Rect::new(origin_x + b[0], origin_y + b[1], b[2], b[3]);

    let wheel_r = at(layout.wheel);
    let colors_state = &ctx.snapshot.brush.colors;
    let hue = colors_state.wheel_components()[0];
    let shape_id = match colors_state.shape {
        ColorShape::Circle => 0.0_f32,
        ColorShape::Square => 1.0_f32,
        ColorShape::Triangle => 2.0_f32,
    };
    let ok = okhsv_hue_parameters(colors_state.rgb_space(), hue);
    let ev = if hdr { colors_state.hdr_intensity() } else { 0.0 };
    let gain = if hdr { ev.exp2() } else { 1.0 };
    let headroom = if hdr {
        if ctx.snapshot.preview_sdr { 1.0 } else { ctx.snapshot.display_headroom.max(1.0) }
    } else {
        0.0
    };
    let rendition = ctx.optimistic_sdr.unwrap_or(ctx.snapshot.sdr_rendition);
    let hdr_range = hdr.then(|| HdrIntensityArc::range(ev, colors_state.hdr_depth()));

    if ctx.interactive {
        ctx.out.hits.push(
            stage_r,
            true,
            None,
            HitTarget::ColorWheelStage {
                stage_rect: stage_r,
                stage_size: size,
                wheel_rect: wheel_r,
                wheel_size: wheel_r.width,
                shape: colors_state.shape,
                hdr_range,
                hdr_sensitive: colors_state.slot != ColorSlot::Transparent,
            },
        );
        ctx.declare(None, COLOR_WHEEL_NODE_ID, || {
            let mut wheel = Node::new(Role::ColorWell);
            wheel.set_label("Color Wheel");
            wheel.set_bounds(ak_rect(wheel_r));
            wheel.add_action(Action::Focus);
            wheel
        });
        if hdr_range.is_some() {
            ctx.declare(None, HDR_ARC_NODE_ID, || {
                let mut arc = Node::new(Role::Slider);
                arc.set_label("HDR Intensity");
                arc.set_bounds(ak_rect(stage_r));
                arc.set_numeric_value(f64::from(ev));
                arc.set_min_numeric_value(-4.0);
                arc.set_max_numeric_value(4.0);
                arc.set_numeric_value_step(0.1);
                arc.add_action(Action::SetValue);
                arc
            });
        }
    }

    ctx.out.list.push(color_control_cmd(
        wheel_r,
        ColorControlKind::Wheel,
        [hue, shape_id, gain, headroom, ok[0], ok[1], ok[2], ok[3], rendition.exposure, rendition.headroom, 1.0, 0.0],
        ctx.tx,
        Some(ctx.clip),
        ctx.effect,
    ));
    ctx.record(ElementKind::CustomDrawing, wheel_r, None);

    if let Some(geom) = ColorWheelGeometry::new(wheel_r.width) {
        let marker_r = geom.marker_radius();
        let hue_pt = colors_state.wheel_hue_marker(&geom, hue);
        let hue_srgb = colors_state.wheel_hue_color_in(hue, RgbSpace::Srgb);
        let hue_lin = [
            RgbSpace::Srgb.decode(f64::from(hue_srgb[0])) as f32,
            RgbSpace::Srgb.decode(f64::from(hue_srgb[1])) as f32,
            RgbSpace::Srgb.decode(f64::from(hue_srgb[2])) as f32,
            1.0,
        ];
        paint_color_marker(ctx, [wheel_r.x + hue_pt[0], wheel_r.y + hue_pt[1]], marker_r, hue_lin, 0.0, rendition);
        let field_pt = colors_state.wheel_marker(&geom);
        let mut def_lin = linear_srgb_from_rgb_color(colors_state.definition());
        def_lin[3] = 1.0;
        paint_color_marker(ctx, [wheel_r.x + field_pt[0], wheel_r.y + field_pt[1]], marker_r, def_lin, headroom, rendition);
    }

    if let Some(range) = hdr_range
        && let Some(arc) = HdrIntensityArc::new(size)
    {
        let base_lin = linear_srgb_from_rgb_color(colors_state.picker_base());
        let shift = if headroom > 0.0 && headroom <= 1.0 { rendition.exposure } else { 0.0 };
        ctx.out.list.push(color_control_cmd(
            stage_r,
            ColorControlKind::HdrArc,
            [
                base_lin[0], base_lin[1], base_lin[2], range[0] + shift, range[1] + shift,
                arc.radius, arc.width, arc.end_angle(), arc.center[0], arc.center[1], headroom, rendition.headroom,
            ],
            ctx.tx,
            Some(ctx.clip),
            ctx.effect,
        ));
        let tick = arc.zero_tick(range);
        let tick_cx = origin_x + (tick[0][0] + tick[1][0]) * 0.5;
        let tick_cy = origin_y + (tick[0][1] + tick[1][1]) * 0.5;
        ctx.quad(Rect::new(tick_cx - 1.0, tick_cy - 2.0, 2.0, 4.0), theme.radius.tiny, ctx.colors.text.0, ctx.tx, ctx.clip);
        let frac = ((ev - range[0]) / (range[1] - range[0]).max(0.0001)).clamp(0.0, 1.0);
        let marker_pt = arc.point(frac);
        let ev_gain = ev.exp2();
        let ev_lin = [base_lin[0] * ev_gain, base_lin[1] * ev_gain, base_lin[2] * ev_gain, 1.0];
        paint_color_marker(ctx, [origin_x + marker_pt[0], origin_y + marker_pt[1]], arc.marker_radius, ev_lin, headroom, rendition);
        let ev_text = format!("{ev:+.2} EV");
        let cap_y = (origin_y + arc.center[1] + arc.radius + arc.width * 0.5 + 3.0).min(body.max_y() - theme.typography.label.line_height);
        let ev_r = Rect::new(body.x + pad, cap_y, inner_w, theme.typography.label.line_height);
        let fs = layout.intensity_caption.font_size.clamp(9.0, theme.typography.label.size);
        ctx.text(ev_text.as_str(), ev_r, fs, ctx.colors.text.0, theme.typography.body.weight, TextAlign::Center, Some(1), ctx.tx, ctx.clip);
        ctx.record(ElementKind::Slider, stage_r, None);
        ctx.record(ElementKind::TextRun, ev_r, Some(ev_text.as_str()));
    }

    let (bg_r, fg_r, tr_r) = (at(layout.background), at(layout.foreground), at(layout.transparent));
    let (fg_lin, bg_lin) = (linear_srgb_from_rgb_color(colors_state.foreground), linear_srgb_from_rgb_color(colors_state.background));
    let swatch_order = if colors_state.front_swatch() == ColorSlot::Background {
        [(ColorSlot::Foreground, fg_r, fg_lin), (ColorSlot::Background, bg_r, bg_lin), (ColorSlot::Transparent, tr_r, [0.0; 4])]
    } else {
        [(ColorSlot::Background, bg_r, bg_lin), (ColorSlot::Foreground, fg_r, fg_lin), (ColorSlot::Transparent, tr_r, [0.0; 4])]
    };
    for (slot, rect, lin_rgba) in swatch_order {
        let active = colors_state.slot == slot;
        let rad = rect.width.min(rect.height) * 0.5;
        paint_hdr_swatch(ctx, rect, lin_rgba, rad, if slot == ColorSlot::Transparent { 0.0 } else { headroom }, rendition);
        let border = if active { ctx.colors.accent.0 } else { ctx.colors.border.0 };
        let bw = if active { theme.border.thumb } else { theme.border.standard };
        ctx.circle(rect, [0.0; 4], border, bw, ctx.tx, ctx.clip);
        ctx.record(ElementKind::Button, rect, None);
        if ctx.interactive {
            ctx.out.hits.push_circle(
                rect,
                true,
                None,
                HitTarget::CircleActionButton { action: UiAction::Color { action: ColorAction::Select { slot } } },
            );
        }
    }

    for (shape_rect, shape) in layout.shapes.into_iter().zip(colors_state.other_shapes()) {
        paint_circle_icon_button(ctx, at(shape_rect), shape_icon(shape), UiAction::Color { action: ColorAction::Shape { shape } });
    }
    paint_circle_icon_button(ctx, at(layout.swap), "layer-color-swap-symbolic", UiAction::Color { action: ColorAction::Swap });
    paint_circle_icon_button(ctx, at(layout.edit), "document-edit-symbolic", UiAction::Color { action: ColorAction::ToggleReadout });

    let values = colors_state.readout_text();
    let readout_text = format!("{} {} {} {}", colors_state.readout.label(colors_state.shape), values[0], values[1], values[2]);
    let text_r = Rect::new(body.x + pad, body.y + theme.spacing.sm, inner_w.min(140.0), theme.typography.body.line_height);
    ctx.text(readout_text.as_str(), text_r, theme.typography.xs.size, ctx.colors.secondary_text.0, theme.typography.body.weight, TextAlign::Center, Some(1), ctx.tx, ctx.clip);
    ctx.record(ElementKind::Button, text_r, None);
    ctx.record(ElementKind::TextRun, text_r, Some(readout_text.as_str()));
    ctx.push_action_hit(text_r, UiAction::Color { action: ColorAction::ToggleReadout });
}

fn paint_circle_icon_button(ctx: &mut PanelContentContext<'_>, r: Rect, icon: &'static str, action: UiAction) {
    if r.width < 4.0 || r.height < 4.0 {
        return;
    }
    let theme = *ctx.theme;
    ctx.circle(r, ctx.colors.control_fill.0, [0.0; 4], 0.0, ctx.tx, ctx.clip);
    let isz = (r.width.min(r.height) - theme.spacing.lg).clamp(theme.icon.xs, theme.icon.md);
    let ir = place(r, Span::Center { size: isz }, Span::Center { size: isz });
    ctx.icon(ir, icon, ctx.colors.text.0, ctx.tx, ctx.clip);
    ctx.record(ElementKind::Button, r, None);
    ctx.record(ElementKind::Icon, ir, Some(icon));
    if ctx.interactive {
        ctx.out.hits.push_circle(r, true, None, HitTarget::CircleActionButton { action });
    }
}
