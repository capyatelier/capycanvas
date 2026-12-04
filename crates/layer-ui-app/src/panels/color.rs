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
use layer_ui_kit::metrics::color::*;
use layer_ui_kit::metrics::panel::MIN_BODY_EXTENT;

use crate::a11y::{COLOR_WHEEL_NODE_ID, HDR_ARC_NODE_ID};
use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule, PanelPart,
    handle_action_button_pointer, linear_srgb_from_rgb_color,
};

const POLICY_HDR_EV_MIN: f64 = -4.0; const POLICY_HDR_EV_MAX: f64 = 4.0;
const POLICY_HDR_EV_STEP: f64 = 0.1; const POLICY_HDR_RANGE_EPSILON: f32 = 0.0001;

enum ColorDrag {
    Wheel { wheel_rect: Rect, size: f32, part: ColorWheelPart },
    HdrArc { stage_rect: Rect, size: f32, range: [f32; 2] },
}
pub struct ColorPanel {
    drag: Option<ColorDrag>, last_arc_click: DoubleClickTracker, pending_release_seq: Option<u64>,
}
fn color_contact(phase: ContactPhase) -> AppIntent { AppIntent::Ui(UiAction::ColorContact { phase }) }
fn color_msg(action: ColorAction) -> AppIntent { AppIntent::Ui(UiAction::Color { action }) }
fn local_pt(r: Rect, pos: [f32; 2]) -> [f32; 2] { [pos[0] - r.x, pos[1] - r.y] }
fn color_layout(width: f32, hdr: bool) -> Option<ColorPanelLayout> {
    if hdr { ColorPanelLayout::with_hdr(width) } else { ColorPanelLayout::new(width) }
}
impl Default for ColorPanel { fn default() -> Self { Self::new() } }
impl ColorPanel {
    pub fn new() -> Self {
        Self { drag: None, last_arc_click: DoubleClickTracker::new(), pending_release_seq: None }
    }
    pub(crate) fn has_extra_interaction(&self) -> bool {
        self.drag.is_some() || self.pending_release_seq.is_some()
    }
    fn start_drag(&mut self, drag: ColorDrag, action: ColorAction) -> Update<AppIntent> {
        (self.drag, self.pending_release_seq) = (Some(drag), None);
        Update::intent(color_contact(ContactPhase::Down)).with_intent(color_msg(action)).with_capture()
    }
    fn cancel_interaction(&mut self) -> Update<AppIntent> {
        self.pending_release_seq = None;
        if self.drag.take().is_none() { return Update::ignored(); }
        Update::intent(color_contact(ContactPhase::Cancel)).with_release()
    }
}

impl PanelModule for ColorPanel {
    fn panel(&self) -> Panel { Panel::Color }

    fn deps(&self) -> PanelDeps {
        PanelDeps::BRUSH_COLORS.union(PanelDeps::HDR).union(PanelDeps::PROOF)
    }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let w = ctx.inner_width.max(MIN_MEASURE_WIDTH);
        let h = color_layout(w, ctx.snapshot.is_float_document).map_or(w, |l| l.height().ceil());
        (h + MEASURE_EXTRA_HEIGHT, None)
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_SIZE || body.height < MIN_BODY_SIZE { return; }
        let m = ctx.theme.metrics;
        let pad = m.spacing.panel_inset;
        let inner_w = (body.width - pad * 2.0).max(MIN_BODY_SIZE);
        let inner_h = (body.height - pad * 2.0).max(MIN_BODY_SIZE);
        let snapshot = ctx.snapshot;
        let hdr = snapshot.is_float_document;
        let (size, layout) = if let Some(fit) = ColorPanelLayout::fit(inner_w, Some(inner_h), 0.0, hdr) {
            (fit.size, fit.layout)
        } else {
            let fb = inner_w.min(inner_h).clamp(FALLBACK_MIN_SIZE, FALLBACK_MAX_SIZE);
            let Some(l) = color_layout(fb, hdr) else { return };
            (fb, l)
        };
        let stage_h = layout.height();
        let origin_x = body.x + (body.width - size) * 0.5;
        let origin_y = body.y + pad + ((inner_h - stage_h).max(0.0) * 0.5).min(pad);
        let stage_r = Rect::new(origin_x, origin_y, size, stage_h);
        let at = |b: [f32; 4]| Rect::new(origin_x + b[0], origin_y + b[1], b[2], b[3]);
        let lin = linear_srgb_from_rgb_color;

        let wheel_r = at(layout.wheel);
        let colors = &snapshot.brush.colors;
        let hue = colors.wheel_components()[0];
        let shape_id = match colors.shape {
            ColorShape::Circle => 0.0, ColorShape::Square => 1.0, ColorShape::Triangle => 2.0,
        };
        let ok = okhsv_hue_parameters(colors.rgb_space(), hue);
        let ev = if hdr { colors.hdr_intensity() } else { 0.0 };
        let gain = if hdr { ev.exp2() } else { 1.0 };
        let headroom = if !hdr { 0.0 }
            else if snapshot.preview_sdr { 1.0 }
            else { snapshot.display_headroom.max(1.0) };
        let rendition = ctx.optimistic_sdr.unwrap_or(snapshot.sdr_rendition);
        let hdr_range = hdr.then(|| HdrIntensityArc::range(ev, colors.hdr_depth()));

        let stage_part = PanelPart::ColorWheelStage {
            stage_size: size, wheel_offset: [wheel_r.x - stage_r.x, wheel_r.y - stage_r.y],
            wheel_size: wheel_r.width, shape: colors.shape, hdr_range,
            hdr_sensitive: colors.slot != ColorSlot::Transparent,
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
            hue, shape_id, gain, headroom, ok[0], ok[1], ok[2], ok[3],
            rendition.exposure, rendition.headroom, 1.0, 0.0,
        ]);
        ctx.record(ElementKind::CustomDrawing, wheel_r, None);

        if let Some(geom) = ColorWheelGeometry::new(wheel_r.width) {
            let mr = geom.marker_radius();
            let hp = colors.wheel_hue_marker(&geom, hue);
            let hs = colors.wheel_hue_color_in(hue, RgbSpace::Srgb);
            let dec = |v: f32| RgbSpace::Srgb.decode(f64::from(v)) as f32;
            let h_lin = [dec(hs[0]), dec(hs[1]), dec(hs[2]), 1.0];
            let h_pos = [wheel_r.x + hp[0], wheel_r.y + hp[1]];
            paint_color_marker(&mut ctx.paint, ctx.theme, h_pos, mr, h_lin, 0.0, rendition);
            let fp = colors.wheel_marker(&geom);
            let mut def_lin = lin(colors.definition());
            def_lin[3] = 1.0;
            let f_pos = [wheel_r.x + fp[0], wheel_r.y + fp[1]];
            paint_color_marker(&mut ctx.paint, ctx.theme, f_pos, mr, def_lin, headroom, rendition);
        }

        if let Some(range) = hdr_range && let Some(arc) = HdrIntensityArc::new(size) {
            let base = lin(colors.picker_base());
            let shift = if headroom > 0.0 && headroom <= 1.0 { rendition.exposure } else { 0.0 };
            paint_hdr_arc_cmd(&mut ctx.paint, stage_r, [
                base[0], base[1], base[2], range[0] + shift,
                range[1] + shift, arc.radius, arc.width, arc.end_angle(),
                arc.center[0], arc.center[1], headroom, rendition.headroom,
            ]);
            let tick = arc.zero_tick(range);
            let tx = origin_x + (tick[0][0] + tick[1][0]) * 0.5;
            let ty = origin_y + (tick[0][1] + tick[1][1]) * 0.5;
            paint_hdr_zero_tick(&mut ctx.paint, ctx.theme, tx, ty);
            let span = (range[1] - range[0]).max(POLICY_HDR_RANGE_EPSILON);
            let pt = arc.point(((ev - range[0]) / span).clamp(0.0, 1.0));
            let g = ev.exp2();
            let ev_lin = [base[0] * g, base[1] * g, base[2] * g, 1.0];
            paint_color_marker(
                &mut ctx.paint, ctx.theme, [origin_x + pt[0], origin_y + pt[1]],
                arc.marker_radius, ev_lin, headroom, rendition,
            );
            let ev_text = format!("{ev:+.2} EV");
            let lh = m.typography.label.line_height;
            let cap_y = (origin_y + arc.center[1] + arc.radius + arc.width * 0.5 + HDR_CAPTION_GAP)
                .min(body.max_y() - lh);
            let ev_r = Rect::new(body.x + pad, cap_y, inner_w, lh);
            let sz = layout.intensity_caption.font_size
                .clamp(HDR_CAPTION_MIN_FONT, m.typography.label.size);
            let style = TypeStyle { size: sz, line_height: lh, weight: m.typography.body.weight };
            paint_text_styled(
                &mut ctx.paint, ev_r, ev_text.as_str(), style,
                ctx.theme.palette.text, TextAlign::Center, Some(1),
            );
            ctx.record(ElementKind::Slider, stage_r, None);
            ctx.record(ElementKind::TextRun, ev_r, Some(ev_text.as_str()));
        }

        let fg = (ColorSlot::Foreground, at(layout.foreground), lin(colors.foreground));
        let bg = (ColorSlot::Background, at(layout.background), lin(colors.background));
        let tr = (ColorSlot::Transparent, at(layout.transparent), Color::TRANSPARENT.0);
        let front_bg = colors.front_swatch() == ColorSlot::Background;
        let order = if front_bg { [fg, bg, tr] } else { [bg, fg, tr] };
        for (slot, rect, lin_rgba) in order {
            let sw_h = if slot == ColorSlot::Transparent { 0.0 } else { headroom };
            paint_hdr_swatch_ring(
                &mut ctx.paint, ctx.theme, rect, lin_rgba, sw_h, rendition, colors.slot == slot,
            );
            ctx.record(ElementKind::Button, rect, None);
            let key = ctk::hash_key((1u8, std::mem::discriminant(&slot)));
            ctx.push_circle_action_hit(rect, key, UiAction::Color { action: ColorAction::Select { slot } });
        }

        for (idx, (r, s)) in layout.shapes.into_iter().zip(colors.other_shapes()).enumerate() {
            paint_color_icon_button(
                ctx, at(r), ctk::hash_key((2u8, idx)), shape_icon(s), ColorAction::Shape { shape: s },
            );
        }
        paint_color_icon_button(
            ctx, at(layout.swap), ctk::hash_key(3u8), "layer-color-swap-symbolic", ColorAction::Swap,
        );
        paint_color_icon_button(
            ctx, at(layout.edit), ctk::hash_key(4u8), "document-edit-symbolic", ColorAction::ToggleReadout,
        );

        let v = colors.readout_text();
        let readout = format!("{} {} {} {}", colors.readout.label(colors.shape), v[0], v[1], v[2]);
        let text_r = Rect::new(
            body.x + pad, body.y + m.spacing.sm,
            inner_w.min(READOUT_MAX_WIDTH), m.typography.body.line_height,
        );
        ctx.record(ElementKind::Button, text_r, None);
        ctx.text(text_r, readout.as_str(), TextRole::TinySecondary, TextAlign::Center);
        ctx.push_action_hit(text_r, ctk::hash_key(5u8), UiAction::Color { action: ColorAction::ToggleReadout });
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => match event.phase {
                PointerPhase::Down => {
                    let Some(PanelPart::ColorWheelStage {
                        stage_size, wheel_offset, wheel_size, shape, hdr_range, hdr_sensitive,
                    }) = part else {
                        return handle_action_button_pointer(event, part);
                    };
                    let wheel_rect = Rect::new(
                        hit_rect.x + wheel_offset[0], hit_rect.y + wheel_offset[1],
                        *wheel_size, *wheel_size,
                    );
                    let wheel_pt = local_pt(wheel_rect, event.pos);
                    if let Some(wp) = ColorWheelGeometry::new(*wheel_size)
                        .and_then(|g| g.hit_shape(wheel_pt, *shape))
                    {
                        let drag = ColorDrag::Wheel { wheel_rect, size: *wheel_size, part: wp };
                        let pick = ColorAction::PickWheel { part: wp, point: wheel_pt, size: *wheel_size };
                        return self.start_drag(drag, pick);
                    }
                    if let Some(range) = *hdr_range && *hdr_sensitive {
                        let pt = local_pt(hit_rect, event.pos);
                        let arc = HdrIntensityArc::new(*stage_size).filter(|a| a.contains(pt));
                        if let Some(arc) = arc {
                            if self.last_arc_click.record((), event.pos, event.now_ns) {
                                return Update::intent(color_contact(ContactPhase::Down))
                                    .with_intent(color_msg(ColorAction::HdrIntensity { stops: 0.0 }))
                                    .with_intent(color_contact(ContactPhase::Up));
                            }
                            let drag = ColorDrag::HdrArc {
                                stage_rect: hit_rect, size: *stage_size, range,
                            };
                            let action = ColorAction::HdrIntensity { stops: arc.value(pt, range) };
                            return self.start_drag(drag, action);
                        }
                    }
                    Update::consumed()
                }
                PointerPhase::Move => match self.drag {
                    Some(ColorDrag::Wheel { wheel_rect, size, part }) => {
                        let point = local_pt(wheel_rect, event.pos);
                        Update::intent(color_msg(ColorAction::PickWheel { part, point, size }))
                    }
                    Some(ColorDrag::HdrArc { stage_rect, size, range }) => {
                        HdrIntensityArc::new(size).map_or_else(Update::consumed, |arc| {
                            let stops = arc.value(local_pt(stage_rect, event.pos), range);
                            Update::intent(color_msg(ColorAction::HdrIntensity { stops }))
                        })
                    }
                    None => Update::ignored(),
                },
                PointerPhase::Up => {
                    if self.drag.take().is_none() { return Update::ignored(); }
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
            _ => Update::ignored(),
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
    ctx: &mut PanelContentContext<'_>, r: Rect, key: u64, icon: &'static str, action: ColorAction,
) {
    if r.width < MIN_BODY_EXTENT || r.height < MIN_BODY_EXTENT { return; }
    let ui_action = UiAction::Color { action };
    let state = ctx.interaction_for_circle_action(key, None);
    let ir = paint_circle_icon_button(&mut ctx.paint, ctx.theme, r, icon, state);
    ctx.record(ElementKind::Button, r, None);
    ctx.record(ElementKind::Icon, ir, Some(icon));
    ctx.push_circle_action_hit(r, key, ui_action);
}
