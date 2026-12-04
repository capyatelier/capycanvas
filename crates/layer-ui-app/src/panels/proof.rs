use ctk::{PointerPhase, SliderGroup, Update};
use ctk_scene::{CursorIcon, Rect};
use layer_core::color::hdr::SdrRendition;
use layer_ui::parameter_pad::ParameterDialGeometry;
use layer_ui::proof_panel::{
    ProofAction, SDR_READOUT_ICONS, sdr_dial_hit, sdr_from_pad, sdr_number_controls,
    sdr_pad_values, sdr_tone_pad,
};
use layer_ui::{ContactPhase, Panel, PanelScrollMeasurement};
use layer_ui_kit::components::charts::{ProofDialSpec, paint_proof_dial};

use crate::SliderId;
use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, AppSliderGroup, PanelDeps, PanelEvent, PanelHostEvent, PanelMeasureContext,
    PanelModule, PanelPart, cancel_slider_group, handle_action_button_pointer,
    handle_slider_group_pointer,
};

pub const PROOF_DIAL_TEXTURE_ID: u64 = 20_000;
pub const PROOF_DIAL_TEXTURE_EDGE: u32 = 256;

use layer_ui_kit::metrics::proof::*;

const POLICY_EXPOSURE_NORM_SCALE: f32 = 0.25;
const POLICY_PERCENT_SCALE: f32 = 100.0;
const POLICY_EXPOSURE_DISPLAY_SCALE: f32 = 25.0;

#[derive(Clone, Copy, Debug)]
struct ProofDialDrag {
    rect: Rect,
    size: f32,
    part: u8,
    origin: [f32; 2],
    optimistic_recipe: SdrRendition,
}

impl ProofDialDrag {
    fn local(&self, pos: [f32; 2]) -> [f32; 2] {
        [pos[0] - self.rect.x, pos[1] - self.rect.y]
    }

    fn dial_msg(&self, phase: ContactPhase, point: [f32; 2]) -> AppIntent {
        AppIntent::Proof(ProofAction::Dial {
            phase,
            size: self.size,
            origin: self.local(self.origin),
            point,
        })
    }
}

pub struct ProofPanel {
    pub(crate) sliders: AppSliderGroup,
    dial_drag: Option<ProofDialDrag>,
    optimistic_sdr: Option<(SdrRendition, Option<u64>)>,
    texture_ready: bool,
    revision: u64,
}

impl ProofPanel {
    pub fn new() -> Self {
        Self {
            sliders: SliderGroup::with_filter(|id| matches!(id, SliderId::ProofNumber(_))),
            dial_drag: None,
            optimistic_sdr: None,
            texture_ready: false,
            revision: 0,
        }
    }

    pub(crate) fn extra_revision(&self) -> u64 { self.revision }

    pub(crate) fn has_extra_interaction(&self) -> bool {
        self.dial_drag.is_some() || self.optimistic_sdr.is_some_and(|(_, seq)| seq.is_some())
    }

    pub(crate) fn optimistic_sdr(&self) -> Option<SdrRendition> {
        self.optimistic_sdr.map(|(r, _)| r)
    }

    fn cancel_interaction(&mut self) -> Update<AppIntent> {
        let mut upd = cancel_slider_group(&mut self.sliders);
        if let Some(drag) = self.dial_drag.take() {
            self.optimistic_sdr = None;
            self.revision = self.revision.wrapping_add(1);
            let origin = drag.local(drag.origin);
            upd.merge(Update::intent(drag.dial_msg(ContactPhase::Cancel, origin)).with_release());
        }
        upd
    }
}

impl PanelModule for ProofPanel {
    fn panel(&self) -> Panel { Panel::Proof }
    fn deps(&self) -> PanelDeps { PanelDeps::PROOF.union(PanelDeps::HDR) }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let m = ctx.metrics;
        let h = m.spacing.panel_inset * 2.0
            + ctx.inner_width.clamp(DIAL_MIN, DIAL_MAX)
            + MEASURE_SLIDERS_EXTRA;
        (h, Some(PanelScrollMeasurement { fixed_height: 0.0, unit_height: 0.0 }))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_SIZE || body.height < MIN_BODY_SIZE {
            return;
        }
        let m = ctx.theme.metrics;
        let avail_w = (body.width - PAD * 2.0).max(MIN_AVAIL_WIDTH);
        let has_sliders = body.height >= SLIDERS_MIN_BODY_HEIGHT;
        let sliders_h = if has_sliders { SLIDERS_RESERVE_HEIGHT } else { 0.0 };
        let dial_size = avail_w
            .min((body.height - PAD * 2.0 - sliders_h).max(DIAL_MIN))
            .clamp(DIAL_MIN, DIAL_MAX);
        let dial_x = body.x + (body.width - dial_size) * 0.5;
        let dial_rect = Rect::new(dial_x, body.y + PAD, dial_size, dial_size);

        let Some(geom) = ParameterDialGeometry::new(dial_size) else { return };
        let recipe = effective_proof_recipe(ctx);
        let pad_fractions = sdr_tone_pad().fractions(sdr_pad_values(recipe)).map(|v| v as f32);
        let arc_fractions = [
            ((recipe.exposure + 2.0) * POLICY_EXPOSURE_NORM_SCALE).clamp(0.0, 1.0),
            recipe.highlight_color.clamp(0.0, 1.0),
        ];
        let percentages = [
            recipe.contrast * POLICY_PERCENT_SCALE,
            recipe.balance * POLICY_PERCENT_SCALE,
            recipe.exposure * POLICY_EXPOSURE_DISPLAY_SCALE,
            recipe.highlight_color * POLICY_PERCENT_SCALE,
        ];

        ctx.record(ElementKind::CustomDrawing, dial_rect, Some("proof-dial"));
        let dial = paint_proof_dial(
            &mut ctx.paint,
            ctx.theme,
            &geom,
            &ProofDialSpec {
                dial_rect,
                texture_id: PROOF_DIAL_TEXTURE_ID,
                texture_ready: self.texture_ready,
                pad_fractions,
                arc_fractions,
                percentages,
            },
        );
        ctx.record(ElementKind::Button, dial.reset_rect, Some("reset"));
        ctx.record(ElementKind::Icon, dial.reset_icon_rect, Some("edit-undo-symbolic"));
        for (idx, (icon_r, text_r, text)) in dial.readouts.iter().enumerate() {
            ctx.record(ElementKind::Icon, *icon_r, Some(SDR_READOUT_ICONS[idx]));
            ctx.record(ElementKind::TextRun, *text_r, Some(text.as_str()));
        }
        ctx.push_part_cursor(dial_rect, CursorIcon::Crosshair, PanelPart::ProofDial { size: dial_size });

        if has_sliders {
            let mut sy = dial_rect.max_y() + m.spacing.lg;
            for (idx, control) in sdr_number_controls().iter().enumerate() {
                if sy + SLIDER_HEIGHT > body.max_y() - m.spacing.sm {
                    break;
                }
                let base = if idx == 0 { recipe.exposure } else { recipe.highlight_color };
                let rect = Rect::new(body.x + PAD, sy, avail_w, SLIDER_HEIGHT);
                ctx.numeric_slider(
                    SliderId::ProofNumber(control.key),
                    control.label,
                    &control.numeric,
                    base,
                    rect,
                );
                sy += SLIDER_HEIGHT + m.spacing.sm;
            }
        }
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => {
                if let Some(upd) =
                    handle_slider_group_pointer(&mut self.sliders, event, part, hit_rect, ctx)
                {
                    return upd;
                }
                match event.phase {
                    PointerPhase::Down => {
                        if let Some(PanelPart::ProofDial { size }) = part {
                            let local = [event.pos[0] - hit_rect.x, event.pos[1] - hit_rect.y];
                            if let Some(dial_part) = sdr_dial_hit(*size, local) {
                                let initial = ctx
                                    .snapshot
                                    .map_or_else(SdrRendition::default, |s| s.sdr_rendition);
                                let next = apply_proof_dial_point(initial, *size, dial_part, local);
                                self.optimistic_sdr = Some((next, None));
                                let drag = ProofDialDrag {
                                    rect: hit_rect,
                                    size: *size,
                                    part: dial_part,
                                    origin: event.pos,
                                    optimistic_recipe: next,
                                };
                                self.dial_drag = Some(drag);
                                self.revision = self.revision.wrapping_add(1);
                                let intent = drag.dial_msg(ContactPhase::Down, local);
                                return Update::intent(intent).with_capture();
                            }
                            return Update::consumed();
                        }
                        handle_action_button_pointer(event, part)
                    }
                    PointerPhase::Move => {
                        let Some(drag) = self.dial_drag.as_mut() else {
                            return Update::ignored();
                        };
                        let point = drag.local(event.pos);
                        let next =
                            apply_proof_dial_point(drag.optimistic_recipe, drag.size, drag.part, point);
                        drag.optimistic_recipe = next;
                        let msg = drag.dial_msg(ContactPhase::Move, point);
                        self.optimistic_sdr = Some((next, None));
                        self.revision = self.revision.wrapping_add(1);
                        Update::intent(msg)
                    }
                    PointerPhase::Up => {
                        let Some(drag) = self.dial_drag.take() else {
                            return Update::ignored();
                        };
                        let point = drag.local(event.pos);
                        let next =
                            apply_proof_dial_point(drag.optimistic_recipe, drag.size, drag.part, point);
                        self.optimistic_sdr = Some((next, Some(ctx.alloc_action_seq())));
                        self.revision = self.revision.wrapping_add(1);
                        Update::intent(drag.dial_msg(ContactPhase::Up, point)).with_release()
                    }
                    PointerPhase::Cancel | PointerPhase::Leave => self.cancel_interaction(),
                }
            }
            PanelEvent::Cancel => self.cancel_interaction(),
            PanelEvent::Reconcile { snapshot, .. } => {
                let _ = self.sliders.reconcile(snapshot.acked_action_seq);
                if let Some((_, Some(seq))) = self.optimistic_sdr
                    && snapshot.acked_action_seq >= seq
                {
                    self.optimistic_sdr = None;
                    self.revision = self.revision.wrapping_add(1);
                }
                Update::ignored()
            }
            PanelEvent::Host(PanelHostEvent::SetProofTextureReady(ready)) => {
                if self.texture_ready != ready {
                    self.texture_ready = ready;
                    self.revision = self.revision.wrapping_add(1);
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

pub fn apply_proof_dial_point(
    recipe: SdrRendition,
    size: f32,
    part: u8,
    point: [f32; 2],
) -> SdrRendition {
    let Some(geom) = ParameterDialGeometry::new(size) else { return recipe };
    let mut next = recipe;
    match part {
        0 => {
            next = sdr_from_pad(
                next,
                sdr_tone_pad().values(geom.field.disc_components(point).map(f64::from)),
            )
        }
        1 | 2 => {
            let control = &sdr_number_controls()[part as usize - 1].numeric;
            let frac = f64::from(geom.arcs[part as usize - 1].fraction(point));
            let raw = control.min + (control.max - control.min) * frac;
            let snapped =
                ((raw / control.step).round() * control.step).clamp(control.min, control.max) as f32;
            if part == 1 {
                next.exposure = snapped;
            } else {
                next.highlight_color = snapped;
            }
        }
        3 => next = SdrRendition { headroom: recipe.headroom, ..Default::default() },
        _ => {}
    }
    next
}

fn effective_proof_recipe(ctx: &PanelContentContext<'_>) -> SdrRendition {
    let mut recipe = ctx.optimistic_sdr.unwrap_or(ctx.snapshot.sdr_rendition);
    recipe.exposure = ctx.slider_value(&SliderId::ProofNumber("exposure"), recipe.exposure);
    recipe.highlight_color =
        ctx.slider_value(&SliderId::ProofNumber("highlight_color"), recipe.highlight_color);
    recipe
}
