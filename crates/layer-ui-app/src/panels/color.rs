use accesskit::{Action, Node, Role};
use ctk::a11y::ak_rect;
use ctk::{DoubleClickTracker, Interaction, PointerPhase, Update, hash_key};
use ctk_scene::{CursorIcon, Rect};
use layer_core::color::RgbSpace;
use layer_ui::{
    ColorAction, ColorLibrary, ColorPanelLayout, ColorReadout, ColorShape, ColorSlot,
    ColorWheelGeometry, ColorWheelPart, ContactPhase, HdrIntensityArc, MessageId, Panel,
    PanelScrollMeasurement, UiAction, okhsv_hue_parameters,
};
use layer_ui_kit::components::charts::{
    HdrSwatchTileSpec, SWATCH_BG_HALO, SWATCH_FG_HALO, hdr_headroom, paint_color_edit_strip,
    paint_color_hdr_arc_overlay, paint_color_readout, paint_color_shape_button,
    paint_color_utility_button, paint_color_wheel_cmd, paint_color_wheel_markers,
    paint_hdr_swatch_tile, readout_concave_contains,
};
use layer_ui_kit::metrics::color::*;

use crate::a11y::{COLOR_WHEEL_NODE_ID, HDR_ARC_NODE_ID};
use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule, PanelPart,
    handle_action_button_pointer, linear_srgb_from_rgb_color, rgb_hex,
};

const POLICY_HDR_EV_MIN: f64 = -4.0;
const POLICY_HDR_EV_MAX: f64 = 4.0;
const POLICY_HDR_EV_STEP: f64 = 0.1;
const POLICY_EDIT_STRIP_HEIGHT: f32 = 24.0;

fn edit_button_key() -> u64 { hash_key((4u8, 0u64)) }

enum ColorDrag {
    Wheel { wheel_rect: Rect, size: f32, part: ColorWheelPart },
    HdrArc { stage_rect: Rect, size: f32, range: [f32; 2] },
}

pub struct ColorPanel {
    drag: Option<ColorDrag>,
    last_arc_click: DoubleClickTracker,
    pending_release_seq: Option<u64>,
    edit_open: bool,
    revision: u64,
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
        Self { drag: None, last_arc_click: DoubleClickTracker::new(), pending_release_seq: None, edit_open: false, revision: 0 }
    }
    pub(crate) fn extra_revision(&self) -> u64 { self.revision }
    pub(crate) fn has_extra_interaction(&self) -> bool { self.drag.is_some() || self.pending_release_seq.is_some() }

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
    fn deps(&self) -> PanelDeps { PanelDeps::BRUSH_COLORS.union(PanelDeps::HDR).union(PanelDeps::PROOF) }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let w = ctx.inner_width.max(MIN_MEASURE_WIDTH);
        let h = color_layout(w, ctx.snapshot.is_float_document).map_or(w, |l| l.height().ceil());
        (h + MEASURE_EXTRA_HEIGHT, None)
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_SIZE || body.height < MIN_BODY_SIZE { return; }
        let (m, snapshot) = (ctx.theme.metrics, ctx.snapshot);
        let pad = m.spacing.panel_inset;
        let colors = &snapshot.brush.colors;
        let edit_reserve = if self.edit_open && !colors.transparent() { POLICY_EDIT_STRIP_HEIGHT + m.spacing.sm } else { 0.0 };
        let inner_w = (body.width - pad * 2.0).max(MIN_BODY_SIZE);
        let inner_h = (body.height - pad * 2.0 - edit_reserve).max(MIN_BODY_SIZE);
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
        let hue = colors.wheel_components()[0];
        let shape_id = match colors.shape { ColorShape::Circle => 0.0, ColorShape::Square => 1.0, ColorShape::Triangle => 2.0 };
        let ok = okhsv_hue_parameters(colors.rgb_space(), hue);
        let (ev, gain) = if hdr { let e = colors.hdr_intensity(); (e, e.exp2()) } else { (0.0, 1.0) };
        let headroom = hdr_headroom(hdr, snapshot.preview_sdr, snapshot.display_headroom);
        let rendition = ctx.optimistic_sdr.unwrap_or(snapshot.sdr_rendition);
        let hdr_range = hdr.then(|| HdrIntensityArc::range(ev, colors.hdr_depth()));

        let stage_part = PanelPart::ColorWheelStage {
            stage_size: size, wheel_offset: [wheel_r.x - stage_r.x, wheel_r.y - stage_r.y],
            wheel_size: wheel_r.width, shape: colors.shape, hdr_range, hdr_sensitive: !colors.transparent(),
        };
        let stage_state = ctx.interaction_for(&stage_part, None);
        ctx.push_part_cursor(stage_r, CursorIcon::Crosshair, stage_part);
        if ctx.interactive() {
            let loc = &snapshot.settings.localization;
            ctx.declare(None, COLOR_WHEEL_NODE_ID, || {
                let mut w = Node::new(Role::ColorWell);
                w.set_label(&*loc.text(MessageId::WORKSPACE_CONTROL_COLOR_WHEEL));
                w.set_bounds(ak_rect(wheel_r));
                w.add_action(Action::Focus);
                w
            });
            if hdr_range.is_some() {
                ctx.declare(None, HDR_ARC_NODE_ID, || {
                    let mut a = Node::new(Role::Slider);
                    a.set_label(&*loc.text(MessageId::NATIVE_COLOR_INTENSITY_EV));
                    a.set_bounds(ak_rect(stage_r));
                    a.set_numeric_value(f64::from(ev));
                    a.set_min_numeric_value(POLICY_HDR_EV_MIN);
                    a.set_max_numeric_value(POLICY_HDR_EV_MAX);
                    a.set_numeric_value_step(POLICY_HDR_EV_STEP);
                    a.add_action(Action::SetValue);
                    a
                });
            }
        }

        paint_color_wheel_cmd(&mut ctx.paint, wheel_r, [
            hue, shape_id, gain, headroom, ok[0], ok[1], ok[2], ok[3], rendition.exposure, rendition.headroom, 1.0, 0.0,
        ]);
        ctx.record(ElementKind::CustomDrawing, wheel_r, None);
        paint_color_wheel_markers(&mut ctx.paint, ctx.theme, wheel_r, colors, hue, lin(colors.definition()), headroom, rendition);

        if let Some(range) = hdr_range
            && let Some((ev_r, ev_text)) = paint_color_hdr_arc_overlay(&mut ctx.paint, ctx.theme, stage_r, body, edit_reserve, range, ev, lin(colors.picker_base()), headroom, rendition)
        {
            ctx.record(ElementKind::Slider, stage_r, None);
            ctx.record(ElementKind::TextRun, ev_r, Some(ev_text.as_str()));
        }

        let fg = (ColorSlot::Foreground, at(layout.foreground), Some(lin(colors.foreground)), SWATCH_FG_HALO);
        let bg = (ColorSlot::Background, at(layout.background), Some(lin(colors.background)), SWATCH_BG_HALO);
        let tr = (ColorSlot::Transparent, at(layout.transparent), None, SWATCH_BG_HALO);
        let order = if colors.front_swatch() == ColorSlot::Background { [fg, bg, tr] } else { [bg, fg, tr] };
        for (slot, rect, lin_rgba, halo) in order {
            let key = hash_key((1u8, std::mem::discriminant(&slot)));
            let st = ctx.interaction_for_circle_action(key, None);
            let spec = HdrSwatchTileSpec::circle(rect, lin_rgba, slot == ColorSlot::Transparent, headroom, rendition, halo, colors.slot == slot, st);
            paint_hdr_swatch_tile(&mut ctx.paint, ctx.theme, &spec);
            ctx.record(ElementKind::Button, rect, None);
            ctx.push_circle_action_hit(rect, key, UiAction::Color { action: ColorAction::Select { slot } });
        }

        for (idx, ((r, rot), s)) in layout.shapes.into_iter().zip(layout.shape_rotations).zip(colors.other_shapes()).enumerate() {
            let (rect, key) = (at(r), hash_key((2u8, idx)));
            let st = ctx.interaction_for_circle_action(key, None);
            paint_color_shape_button(&mut ctx.paint, ctx.theme, rect, s, rot, st);
            ctx.record(ElementKind::Button, rect, None);
            ctx.push_circle_action_hit(rect, key, UiAction::Color { action: ColorAction::Shape { shape: s } });
        }

        let (swap_r, swap_k) = (at(layout.swap), hash_key(3u8));
        let swap_st = ctx.interaction_for_circle_action(swap_k, None);
        paint_color_utility_button(&mut ctx.paint, ctx.theme, swap_r, "layer-color-swap-symbolic", swap_st);
        ctx.record(ElementKind::Button, swap_r, None);
        ctx.push_circle_action_hit(swap_r, swap_k, UiAction::Color { action: ColorAction::Swap });

        let (edit_r, edit_enabled, edit_k) = (at(layout.edit), !colors.transparent(), edit_button_key());
        let edit_st = if edit_enabled { ctx.interaction_for_action(edit_k, None).with(Interaction::SELECTED, self.edit_open) } else { Interaction::DISABLED };
        paint_color_utility_button(&mut ctx.paint, ctx.theme, edit_r, "document-edit-symbolic", edit_st);
        ctx.record(ElementKind::Button, edit_r, None);
        if edit_enabled { ctx.push_action_hit(edit_r, edit_k, UiAction::Color { action: ColorAction::Swap }); }

        let (readout_r, vals) = (at(layout.readout), colors.readout_text());
        let oog = colors.readout_out_of_gamut(RgbSpace::Srgb, snapshot.preview_sdr);
        paint_color_readout(&mut ctx.paint, ctx.theme, readout_r, &vals, colors.readout == ColorReadout::Rgb, oog, stage_state);
        ctx.record(ElementKind::TextRun, readout_r, Some(vals[0].as_str()));

        if self.edit_open && edit_enabled {
            let strip_r = Rect::new(body.x + pad, (body.max_y() - pad - POLICY_EDIT_STRIP_HEIGHT).max(stage_r.max_y() + m.spacing.xs), inner_w, POLICY_EDIT_STRIP_HEIGHT);
            let (hex, detail) = (rgb_hex(colors.definition()), ColorLibrary::color_detail(colors));
            paint_color_edit_strip(&mut ctx.paint, ctx.theme, strip_r, &hex, &detail);
            ctx.record(ElementKind::TextRun, strip_r, Some(hex.as_str()));
        }
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => match event.phase {
                PointerPhase::Down => {
                    if let Some(PanelPart::Action { key, .. }) = part && *key == edit_button_key() {
                        if ctx.snapshot.is_some_and(|s| s.brush.colors.transparent()) { return Update::consumed(); }
                        self.edit_open = !self.edit_open;
                        self.revision = self.revision.wrapping_add(1);
                        return Update::consumed().with_rebuild();
                    }
                    let Some(PanelPart::ColorWheelStage { stage_size, wheel_offset, wheel_size, shape, hdr_range, hdr_sensitive }) = part else {
                        return handle_action_button_pointer(event, part);
                    };
                    let wheel_rect = Rect::new(hit_rect.x + wheel_offset[0], hit_rect.y + wheel_offset[1], *wheel_size, *wheel_size);
                    let wheel_pt = local_pt(wheel_rect, event.pos);
                    if let Some(wp) = ColorWheelGeometry::new(*wheel_size).and_then(|g| g.hit_shape(wheel_pt, *shape)) {
                        return self.start_drag(ColorDrag::Wheel { wheel_rect, size: *wheel_size, part: wp }, ColorAction::PickWheel { part: wp, point: wheel_pt, size: *wheel_size });
                    }
                    let stage_pt = local_pt(hit_rect, event.pos);
                    if let Some(range) = *hdr_range && *hdr_sensitive
                        && let Some(arc) = HdrIntensityArc::new(*stage_size).filter(|a| a.contains(stage_pt))
                    {
                        if self.last_arc_click.record((), event.pos, event.now_ns) {
                            return Update::intent(color_contact(ContactPhase::Down))
                                .with_intent(color_msg(ColorAction::HdrIntensity { stops: 0.0 }))
                                .with_intent(color_contact(ContactPhase::Up));
                        }
                        return self.start_drag(ColorDrag::HdrArc { stage_rect: hit_rect, size: *stage_size, range }, ColorAction::HdrIntensity { stops: arc.value(stage_pt, range) });
                    }
                    if let Some(layout) = color_layout(*stage_size, hdr_range.is_some())
                        && readout_concave_contains(stage_pt, layout.readout, *wheel_size)
                    {
                        return Update::intent(color_msg(ColorAction::ToggleReadout));
                    }
                    Update::consumed()
                }
                PointerPhase::Move => match self.drag {
                    Some(ColorDrag::Wheel { wheel_rect, size, part }) => Update::intent(color_msg(ColorAction::PickWheel { part, point: local_pt(wheel_rect, event.pos), size })),
                    Some(ColorDrag::HdrArc { stage_rect, size, range }) => HdrIntensityArc::new(size).map_or_else(Update::consumed, |arc| {
                        Update::intent(color_msg(ColorAction::HdrIntensity { stops: arc.value(local_pt(stage_rect, event.pos), range) }))
                    }),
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
                if snapshot.brush.colors.transparent() && self.edit_open {
                    self.edit_open = false;
                    self.revision = self.revision.wrapping_add(1);
                }
                if self.pending_release_seq.is_some_and(|s| snapshot.acked_action_seq >= s) { self.pending_release_seq = None; }
                Update::ignored()
            }
            _ => Update::ignored(),
        }
    }
}

#[cfg(test)]
mod tests {
    use ctk::{MountGeneration, MountId, MouseButton, PointerEvent, PointerPhase, UpdateOp, WidgetId};
    use crate::panels::PanelEventCtx;
    use super::*;

    #[test]
    fn edit_button_toggles_edit_strip_instead_of_toggle_readout() {
        let mut panel = ColorPanel::new();
        let (mut seq, parts, hits, nodes) = (1u64, crate::targets::ScenePartTables::new(), crate::hit::SceneHits::new(), crate::property_nodes::ScenePropertyNodes::default());
        let mut pctx = PanelEventCtx {
            panel_mount: MountId::new(WidgetId::next(), MountGeneration::INITIAL), snapshot: None,
            hits: &hits, parts: &parts, scroll_offsets: &[], property_nodes: &nodes, scale: 1.0, next_action_seq: &mut seq,
        };
        let part = PanelPart::Action { key: edit_button_key(), action: UiAction::Color { action: ColorAction::Swap } };
        let ev = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [10.0, 10.0], [400.0, 400.0], 0);
        let upd = panel.event(PanelEvent::Pointer { event: &ev, part: Some(&part), hit_rect: Rect::new(0.0, 0.0, 20.0, 20.0), ctx: &mut pctx });
        assert!(panel.edit_open);
        assert!(!upd.ops.iter().any(|op| matches!(op, UpdateOp::Intent(AppIntent::Ui(UiAction::Color { action: ColorAction::ToggleReadout })))));
    }
}
