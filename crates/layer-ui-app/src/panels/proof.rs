use ctk::{DoubleClickTracker, PointerPhase, SliderGroup, Update, hash_key};
use ctk_scene::{CursorIcon, Rect, TextAlign};
use layer_core::color::hdr::SdrRendition;
use layer_ui::color_feature_copy::ProofCopy;
use layer_ui::parameter_pad::ParameterDialGeometry;
use layer_ui::proof_panel::{
    ProofAction, SDR_READOUT_ICONS, SdrControlEdit, sdr_control, sdr_dial_hit, sdr_from_pad,
    sdr_number_controls, sdr_tone_pad,
};
use layer_ui::{CommandId, ContactPhase, Panel, PanelScrollMeasurement, ProofMode, UiAction};
use layer_ui_kit::components::charts::{
    PROOF_SEGMENTED_HEIGHT, ProofDialSpec, paint_proof_dial, paint_proof_mode_segmented,
    paint_proof_print_body, proof_measured_height,
};
use layer_ui_kit::components::controls::TextRole;
use layer_ui_kit::metrics::proof::*;

use crate::SliderId;
use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, AppSliderGroup, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule, PanelPart,
    cancel_slider_group, handle_action_button_pointer, handle_slider_group_pointer,
};

pub const PROOF_DIAL_TEXTURE_ID: u64 = 20_000;
pub const PROOF_DIAL_TEXTURE_EDGE: u32 = 256;

fn mode_button_key(mode: ProofMode) -> u64 {
    hash_key((30u8, match mode { ProofMode::Off => 0u8, ProofMode::Sdr => 1, ProofMode::Print => 2 }))
}

#[derive(Clone, Copy, Debug)]
struct ProofDialDrag { rect: Rect, size: f32, part: u8, origin: [f32; 2], optimistic_recipe: SdrRendition }

impl ProofDialDrag {
    fn local(&self, pos: [f32; 2]) -> [f32; 2] { [pos[0] - self.rect.x, pos[1] - self.rect.y] }
    fn dial_msg(&self, phase: ContactPhase, point: [f32; 2]) -> AppIntent {
        AppIntent::Proof(ProofAction::Dial { phase, size: self.size, origin: self.local(self.origin), point })
    }
    fn advance(&mut self, pos: [f32; 2], phase: ContactPhase) -> (SdrRendition, AppIntent) {
        let pt = self.local(pos);
        self.optimistic_recipe = apply_proof_dial_point(self.optimistic_recipe, self.size, self.part, pt);
        (self.optimistic_recipe, self.dial_msg(phase, pt))
    }
}

pub struct ProofPanel {
    pub(crate) sliders: AppSliderGroup,
    dial_drag: Option<ProofDialDrag>,
    optimistic_sdr: Option<(SdrRendition, Option<u64>)>,
    pending_mode: Option<ProofMode>,
    last_part_click: DoubleClickTracker<u8>,
    revision: u64,
}

impl Default for ProofPanel { fn default() -> Self { Self::new() } }
impl ProofPanel {
    pub fn new() -> Self {
        let sliders = SliderGroup::with_filter(|id| matches!(id, SliderId::ProofNumber(_)));
        Self { sliders, dial_drag: None, optimistic_sdr: None, pending_mode: None, last_part_click: DoubleClickTracker::new(), revision: 0 }
    }
    pub(crate) fn extra_revision(&self) -> u64 { self.revision }
    pub(crate) fn has_extra_interaction(&self) -> bool { self.dial_drag.is_some() || self.optimistic_sdr.is_some_and(|(_, s)| s.is_some()) }
    pub(crate) fn optimistic_sdr(&self) -> Option<SdrRendition> { self.optimistic_sdr.map(|(r, _)| r) }
    fn bump(&mut self) { self.revision = self.revision.wrapping_add(1); }

    fn active_mode(&self, snapshot: &layer_ui::UiSnapshot) -> ProofMode {
        if snapshot.soft_proof { ProofMode::Print }
        else if snapshot.preview_sdr && snapshot.is_float_document { ProofMode::Sdr }
        else { self.pending_mode.filter(|&m| m != ProofMode::Sdr || snapshot.is_float_document).unwrap_or(ProofMode::Off) }
    }

    fn commit_dial(&mut self, next: SdrRendition, seq: Option<u64>, msg: AppIntent) -> Update<AppIntent> {
        self.optimistic_sdr = Some((next, seq));
        self.bump();
        Update::intent(msg)
    }

    fn cancel_interaction(&mut self) -> Update<AppIntent> {
        let mut upd = cancel_slider_group(&mut self.sliders);
        if let Some(drag) = self.dial_drag.take() {
            self.optimistic_sdr = None;
            self.bump();
            upd.merge(Update::intent(drag.dial_msg(ContactPhase::Cancel, drag.local(drag.origin))).with_release());
        }
        upd
    }
}

impl PanelModule for ProofPanel {
    fn panel(&self) -> Panel { Panel::Proof }
    fn deps(&self) -> PanelDeps { PanelDeps::PROOF.union(PanelDeps::HDR).union(PanelDeps::COMMANDS) }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        (proof_measured_height(ctx.inner_width, self.active_mode(ctx.snapshot), ctx.metrics), Some(PanelScrollMeasurement { fixed_height: 0.0, unit_height: 0.0 }))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_SIZE || body.height < MIN_BODY_SIZE { return; }
        let (m, snapshot) = (ctx.theme.metrics, ctx.snapshot);
        let copy = ProofCopy::new(&snapshot.settings.localization);
        let avail_w = (body.width - PAD * 2.0).max(MIN_AVAIL_WIDTH);
        let (mode, hdr) = (self.active_mode(snapshot), snapshot.is_float_document);

        let seg_r = Rect::new(body.x + PAD, body.y + PAD, avail_w, PROOF_SEGMENTED_HEIGHT);
        let modes = [ProofMode::Off, ProofMode::Sdr, ProofMode::Print];
        let labels = [copy.mode_off.as_ref(), "SDR", copy.mode_print.as_ref()];
        let states = std::array::from_fn(|i| ctx.action_state(mode_button_key(modes[i]), modes[i] != ProofMode::Sdr || hdr));
        let sel_idx = match mode { ProofMode::Off => 0, ProofMode::Sdr => 1, ProofMode::Print => 2 };
        let seg_rects = paint_proof_mode_segmented(&mut ctx.paint, ctx.theme, seg_r, labels, sel_idx, states);
        for (i, m_item) in modes.into_iter().enumerate() {
            ctx.record(ElementKind::Toggle, seg_rects[i], Some(labels[i]));
            ctx.record(ElementKind::TextRun, seg_rects[i], Some(labels[i]));
            if m_item != ProofMode::Sdr || hdr {
                ctx.push_action_hit(seg_rects[i], mode_button_key(m_item), UiAction::Invoke { command: CommandId::SoftProof });
            }
        }

        let content_y = seg_r.max_y() + m.spacing.sm;
        let rem_h = (body.max_y() - content_y - PAD).max(0.0);
        match mode {
            ProofMode::Off => {
                let r = Rect::new(body.x + PAD, content_y + m.spacing.sm, avail_w, m.typography.label.line_height);
                ctx.text(r, if hdr { copy.normal.as_ref() } else { copy.sdr_unavailable.as_ref() }, TextRole::CaptionSecondary, TextAlign::Center);
            }
            ProofMode::Sdr => {
                let has_sliders = rem_h >= SLIDERS_MIN_BODY_HEIGHT - PROOF_SEGMENTED_HEIGHT;
                let sliders_h = if has_sliders { SLIDERS_RESERVE_HEIGHT } else { 0.0 };
                let dial_size = avail_w.min((rem_h - sliders_h).max(DIAL_MIN)).clamp(DIAL_MIN, DIAL_MAX);
                let dial_rect = Rect::new(body.x + (body.width - dial_size) * 0.5, content_y, dial_size, dial_size);
                let Some(geom) = ParameterDialGeometry::new(dial_size) else { return };
                let recipe = effective_proof_recipe(ctx);
                let spec = ProofDialSpec {
                    dial_rect, texture_id: PROOF_DIAL_TEXTURE_ID, texture_ready: ctx.shared.proof_texture_ready,
                    sdr: recipe, reset_state: ctx.interaction_for(&PanelPart::ProofDial { size: dial_size }, None),
                };
                ctx.record(ElementKind::CustomDrawing, dial_rect, Some("proof-dial"));
                let dial = paint_proof_dial(&mut ctx.paint, ctx.theme, &geom, &spec);
                ctx.record(ElementKind::Button, dial.reset_rect, Some("reset"));
                ctx.record(ElementKind::Icon, dial.reset_rect, Some("view-refresh-symbolic"));
                for (idx, (ir, tr, txt)) in dial.readouts.iter().enumerate() {
                    ctx.record(ElementKind::Icon, *ir, Some(SDR_READOUT_ICONS[idx]));
                    ctx.record(ElementKind::TextRun, *tr, Some(txt.as_str()));
                }
                ctx.push_part_cursor(dial_rect, CursorIcon::Crosshair, PanelPart::ProofDial { size: dial_size });
                if has_sliders {
                    let mut sy = dial_rect.max_y() + m.spacing.lg;
                    for (idx, c) in sdr_number_controls().iter().enumerate() {
                        if sy + SLIDER_HEIGHT > body.max_y() - m.spacing.sm { break; }
                        let base = if idx == 0 { recipe.exposure } else { recipe.highlight_color };
                        ctx.numeric_slider(SliderId::ProofNumber(c.key), c.label, &c.numeric, base, Rect::new(body.x + PAD, sy, avail_w, SLIDER_HEIGHT));
                        sy += SLIDER_HEIGHT + m.spacing.sm;
                    }
                }
            }
            ProofMode::Print => {
                let gamut_enabled = snapshot.commands.iter().find(|c| c.id == CommandId::GamutWarning).is_some_and(|c| c.enabled);
                let (gk, gamut_st) = (hash_key((31u8, 0u64)), ctx.action_state(hash_key((31u8, 0u64)), gamut_enabled));
                let sw_r = paint_proof_print_body(&mut ctx.paint, ctx.theme, body.x + PAD, content_y, avail_w, copy.print_profile.as_ref(), copy.gamut_warning.as_ref(), snapshot.gamut_warning, gamut_st);
                ctx.record(ElementKind::Toggle, sw_r, Some(copy.gamut_warning.as_ref()));
                if gamut_enabled { ctx.push_action_hit(sw_r, gk, UiAction::Invoke { command: CommandId::GamutWarning }); }
            }
        }
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => {
                if let Some(upd) = handle_slider_group_pointer(&mut self.sliders, event, part, hit_rect, ctx) { return upd; }
                match event.phase {
                    PointerPhase::Down => {
                        if let Some(PanelPart::Action { key, .. }) = part {
                            for mode in [ProofMode::Off, ProofMode::Sdr, ProofMode::Print] {
                                if *key == mode_button_key(mode) {
                                    self.pending_mode = Some(mode);
                                    self.bump();
                                    return Update::intent(AppIntent::Proof(ProofAction::Mode { mode })).with_rebuild();
                                }
                            }
                        }
                        let Some(PanelPart::ProofDial { size }) = part else { return handle_action_button_pointer(event, part); };
                        let local = [event.pos[0] - hit_rect.x, event.pos[1] - hit_rect.y];
                        let Some(dp) = sdr_dial_hit(*size, local) else { return Update::consumed(); };
                        let initial = ctx.snapshot.map_or_else(SdrRendition::default, |s| s.sdr_rendition);
                        if dp == 3 || self.last_part_click.record(dp, event.pos, event.now_ns) {
                            let next = sdr_control(initial, dp, SdrControlEdit::Reset).unwrap_or(initial);
                            let msg = AppIntent::Proof(ProofAction::Control { part: dp, edit: SdrControlEdit::Reset, phase: None });
                            return self.commit_dial(next, Some(ctx.alloc_action_seq()), msg);
                        }
                        let next = apply_proof_dial_point(initial, *size, dp, local);
                        let drag = ProofDialDrag { rect: hit_rect, size: *size, part: dp, origin: event.pos, optimistic_recipe: next };
                        self.dial_drag = Some(drag);
                        self.commit_dial(next, None, drag.dial_msg(ContactPhase::Down, local)).with_capture()
                    }
                    PointerPhase::Move => {
                        let Some(drag) = self.dial_drag.as_mut() else { return Update::ignored() };
                        let (next, msg) = drag.advance(event.pos, ContactPhase::Move);
                        self.commit_dial(next, None, msg)
                    }
                    PointerPhase::Up => {
                        let Some(mut drag) = self.dial_drag.take() else { return Update::ignored() };
                        let (next, msg) = drag.advance(event.pos, ContactPhase::Up);
                        self.commit_dial(next, Some(ctx.alloc_action_seq()), msg).with_release()
                    }
                    PointerPhase::Cancel | PointerPhase::Leave => self.cancel_interaction(),
                }
            }
            PanelEvent::Cancel => self.cancel_interaction(),
            PanelEvent::Reconcile { snapshot, .. } => {
                let _ = self.sliders.reconcile(snapshot.acked_action_seq);
                if snapshot.soft_proof { self.pending_mode = Some(ProofMode::Print); }
                else if snapshot.preview_sdr { self.pending_mode = Some(ProofMode::Sdr); }
                else if self.pending_mode == Some(ProofMode::Sdr) && !snapshot.is_float_document { self.pending_mode = Some(ProofMode::Off); }
                if let Some((_, Some(seq))) = self.optimistic_sdr && snapshot.acked_action_seq >= seq {
                    self.optimistic_sdr = None;
                    self.bump();
                }
                Update::ignored()
            }
            _ => Update::ignored(),
        }
    }
}

pub fn apply_proof_dial_point(recipe: SdrRendition, size: f32, part: u8, point: [f32; 2]) -> SdrRendition {
    let Some(geom) = ParameterDialGeometry::new(size) else { return recipe };
    let mut next = recipe;
    match part {
        0 => next = sdr_from_pad(next, sdr_tone_pad().values(geom.field.disc_components(point).map(f64::from))),
        1 | 2 => {
            let c = &sdr_number_controls()[part as usize - 1].numeric;
            let raw = c.min + (c.max - c.min) * f64::from(geom.arcs[part as usize - 1].fraction(point));
            let snapped = ((raw / c.step).round() * c.step).clamp(c.min, c.max) as f32;
            if part == 1 { next.exposure = snapped; } else { next.highlight_color = snapped; }
        }
        3 => next = SdrRendition { headroom: recipe.headroom, ..Default::default() },
        _ => {}
    }
    next
}

fn effective_proof_recipe(ctx: &PanelContentContext<'_>) -> SdrRendition {
    let mut recipe = ctx.optimistic_sdr.unwrap_or(ctx.snapshot.sdr_rendition);
    recipe.exposure = ctx.slider_value(&SliderId::ProofNumber("exposure"), recipe.exposure);
    recipe.highlight_color = ctx.slider_value(&SliderId::ProofNumber("highlight_color"), recipe.highlight_color);
    recipe
}

#[cfg(test)]
mod tests {
    use ctk::{MountGeneration, MountId, MouseButton, PointerEvent, PointerPhase, UpdateOp, WidgetId};
    use super::*;

    #[test]
    fn mode_segment_click_and_double_click_arc_reset_dispatch_proof_actions() {
        let mut panel = ProofPanel::new();
        let (mut seq, parts, hits, nodes) = (1u64, crate::targets::ScenePartTables::new(), crate::hit::SceneHits::new(), crate::property_nodes::ScenePropertyNodes::default());
        let mut pctx = crate::panels::PanelEventCtx {
            panel_mount: MountId::new(WidgetId::next(), MountGeneration::INITIAL), snapshot: None,
            hits: &hits, parts: &parts, scroll_offsets: &[], property_nodes: &nodes, scale: 1.0, next_action_seq: &mut seq,
        };
        let ev = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [10.0, 10.0], [400.0, 400.0], 0);
        for mode in [ProofMode::Sdr, ProofMode::Print, ProofMode::Off] {
            let part = PanelPart::Action { key: mode_button_key(mode), action: UiAction::Invoke { command: CommandId::SoftProof } };
            let upd = panel.event(PanelEvent::Pointer { event: &ev, part: Some(&part), hit_rect: Rect::ZERO, ctx: &mut pctx });
            assert!(upd.ops.iter().any(|op| matches!(op, UpdateOp::Intent(AppIntent::Proof(ProofAction::Mode { mode: m })) if *m == mode)));
        }
        let geom = ParameterDialGeometry::new(200.0).unwrap();
        let (arc_pt, dial_r, part) = (geom.arcs[0].point(0.5), Rect::new(0.0, 0.0, 200.0, 200.0), PanelPart::ProofDial { size: 200.0 });
        for (phase, ts) in [(PointerPhase::Down, 1_000_000), (PointerPhase::Up, 10_000_000)] {
            let e = PointerEvent::mouse(MouseButton::Primary, phase, arc_pt, [400.0, 400.0], ts);
            let _ = panel.event(PanelEvent::Pointer { event: &e, part: Some(&part), hit_rect: dial_r, ctx: &mut pctx });
        }
        let down2 = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, arc_pt, [400.0, 400.0], 50_000_000);
        let upd = panel.event(PanelEvent::Pointer { event: &down2, part: Some(&part), hit_rect: dial_r, ctx: &mut pctx });
        assert!(upd.ops.iter().any(|op| matches!(op, UpdateOp::Intent(AppIntent::Proof(ProofAction::Control { part: 1, edit: SdrControlEdit::Reset, phase: None })))));
    }
}
