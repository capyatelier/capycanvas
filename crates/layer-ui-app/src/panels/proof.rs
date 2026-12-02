use layer_core::color::hdr::SdrRendition;
use layer_ui::parameter_pad::ParameterDialGeometry;
use layer_ui::proof_panel::{
    ProofAction, SDR_READOUT_ICONS, sdr_dial_hit, sdr_from_pad, sdr_number_controls,
    sdr_pad_values, sdr_tone_pad,
};
use layer_ui::{ContactPhase, Panel, PanelScrollMeasurement, UiSnapshot};
use ctk_scene::{Color, DrawCmd, Radii, Rect, TextAlign};
use ctk::{EventResponse, PointerEvent, PointerPhase, SliderGroup, SliderId};

use crate::inventory::ElementKind;
use crate::hit::HitTarget;
use crate::panel_ctx::{NumericSliderProps, PaintTarget, PanelContentContext, paint_numeric_slider};
use crate::panels::{
    AppMsg, AppSliderGroup, PanelDeps, PanelEventCtx, PanelHostEvent, PanelMeasureContext,
    PanelView, cancel_slider_group, handle_action_button_pointer, handle_slider_group_pointer,
};

pub const PROOF_DIAL_TEXTURE_ID: u64 = 20_000;
pub const PROOF_DIAL_TEXTURE_EDGE: u32 = 256;
const ARC_SEGMENTS: usize = 24;

#[derive(Clone, Copy, Debug)]
struct ProofDialDrag {
    rect: Rect,
    size: f32,
    part: u8,
    origin: [f32; 2],
    optimistic_recipe: SdrRendition,
}

pub struct ProofPanel {
    sliders: AppSliderGroup,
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
}

impl PanelView for ProofPanel {
    fn panel(&self) -> Panel {
        Panel::Proof
    }

    fn deps(&self) -> PanelDeps {
        PanelDeps::PROOF.union(PanelDeps::HDR)
    }

    fn slider_group(&self) -> Option<&AppSliderGroup> {
        Some(&self.sliders)
    }

    fn slider_group_mut(&mut self) -> Option<&mut AppSliderGroup> {
        Some(&mut self.sliders)
    }

    fn extra_state_revision(&self) -> u64 {
        self.revision
    }

    fn has_extra_interaction(&self) -> bool {
        self.dial_drag.is_some() || self.optimistic_sdr.is_some_and(|(_, seq)| seq.is_some())
    }

    fn optimistic_sdr(&self) -> Option<SdrRendition> {
        self.optimistic_sdr.map(|(r, _)| r)
    }

    fn handle_host_event(&mut self, event: PanelHostEvent<'_>) -> EventResponse<AppMsg> {
        if let PanelHostEvent::SetProofTextureReady(ready) = event {
            if self.texture_ready != ready {
                self.texture_ready = ready;
                self.revision = self.revision.wrapping_add(1);
                return EventResponse::default().with_rebuild();
            }
        }
        EventResponse::default()
    }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let h = ctx.theme.panel_content_inset * 2.0
            + ctx.inner_width.clamp(ctx.theme.proof_dial_min, ctx.theme.proof_dial_max)
            + 104.0;
        (
            h,
            Some(PanelScrollMeasurement {
                fixed_height: 0.0,
                unit_height: 0.0,
            }),
        )
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        paint_proof_panel(ctx, body, self.texture_ready);
    }

    fn handle_pointer(
        &mut self,
        event: &PointerEvent,
        hit: Option<&HitTarget>,
        ctx: &mut PanelEventCtx<'_>,
    ) -> EventResponse<AppMsg> {
        if let Some(resp) = handle_slider_group_pointer(&mut self.sliders, event, hit, ctx) {
            return resp;
        }
        match event.phase {
            PointerPhase::Down => {
                if let Some(HitTarget::ProofDial { rect, size }) = hit {
                    let local = [event.pos[0] - rect.x, event.pos[1] - rect.y];
                    if let Some(part) = sdr_dial_hit(*size, local) {
                        let initial = ctx.snapshot.map_or_else(SdrRendition::default, |s| s.sdr_rendition);
                        let next = apply_proof_dial_point(initial, *size, part, local);
                        self.optimistic_sdr = Some((next, None));
                        self.dial_drag = Some(ProofDialDrag { rect: *rect, size: *size, part, origin: event.pos, optimistic_recipe: next });
                        self.revision = self.revision.wrapping_add(1);
                        return EventResponse::action(AppMsg::Proof(ProofAction::Dial {
                            phase: ContactPhase::Down,
                            size: *size,
                            origin: local,
                            point: local,
                        }))
                        .with_capture();
                    }
                    return EventResponse::consumed();
                }
                handle_action_button_pointer(event, hit)
            }
            PointerPhase::Move => {
                let Some(drag) = self.dial_drag.as_mut() else { return EventResponse::default(); };
                let local_origin = [drag.origin[0] - drag.rect.x, drag.origin[1] - drag.rect.y];
                let local_point = [event.pos[0] - drag.rect.x, event.pos[1] - drag.rect.y];
                let next = apply_proof_dial_point(drag.optimistic_recipe, drag.size, drag.part, local_point);
                drag.optimistic_recipe = next;
                self.optimistic_sdr = Some((next, None));
                self.revision = self.revision.wrapping_add(1);
                EventResponse::action(AppMsg::Proof(ProofAction::Dial {
                    phase: ContactPhase::Move,
                    size: drag.size,
                    origin: local_origin,
                    point: local_point,
                }))
            }
            PointerPhase::Up => {
                let Some(drag) = self.dial_drag.take() else { return EventResponse::default(); };
                let local_origin = [drag.origin[0] - drag.rect.x, drag.origin[1] - drag.rect.y];
                let local_point = [event.pos[0] - drag.rect.x, event.pos[1] - drag.rect.y];
                let next = apply_proof_dial_point(drag.optimistic_recipe, drag.size, drag.part, local_point);
                self.optimistic_sdr = Some((next, Some(ctx.alloc_action_seq())));
                self.revision = self.revision.wrapping_add(1);
                EventResponse::action(AppMsg::Proof(ProofAction::Dial {
                    phase: ContactPhase::Up,
                    size: drag.size,
                    origin: local_origin,
                    point: local_point,
                }))
                .with_release()
            }
            PointerPhase::Cancel | PointerPhase::Leave => self.cancel_interaction(ctx),
        }
    }

    fn cancel_interaction(&mut self, _ctx: &mut PanelEventCtx<'_>) -> EventResponse<AppMsg> {
        let mut resp = cancel_slider_group(&mut self.sliders);
        if let Some(drag) = self.dial_drag.take() {
            self.optimistic_sdr = None;
            self.revision = self.revision.wrapping_add(1);
            let local_origin = [drag.origin[0] - drag.rect.x, drag.origin[1] - drag.rect.y];
            resp.merge(
                EventResponse::action(AppMsg::Proof(ProofAction::Dial {
                    phase: ContactPhase::Cancel,
                    size: drag.size,
                    origin: local_origin,
                    point: local_origin,
                }))
                .with_release(),
            );
        }
        resp
    }

    fn reconcile(&mut self, snapshot: &UiSnapshot, _scale: f32) -> bool {
        let mut changed = self.sliders.reconcile(snapshot.acked_action_seq);
        if let Some((_, Some(seq))) = self.optimistic_sdr {
            if snapshot.acked_action_seq >= seq {
                self.optimistic_sdr = None;
                self.revision = self.revision.wrapping_add(1);
                changed = true;
            }
        }
        changed
    }
}

pub fn paint_proof_panel(ctx: &mut PanelContentContext<'_>, body: Rect, texture_ready: bool) {
    if body.width < 48.0 || body.height < 48.0 {
        return;
    }
    let theme = *ctx.theme;
    let pad = theme.pad_proof;
    let avail_w = (body.width - pad * 2.0).max(32.0);
    let has_sliders = body.height >= theme.proof_sliders_min_body_height;
    let sliders_h = if has_sliders { theme.proof_sliders_reserve_height } else { 0.0 };
    let dial_size = avail_w
        .min((body.height - pad * 2.0 - sliders_h).max(theme.proof_dial_min))
        .clamp(theme.proof_dial_min, theme.proof_dial_max);
    let (dial_x, dial_y) = (body.x + (body.width - dial_size) * 0.5, body.y + pad);
    let dial_rect = Rect::new(dial_x, dial_y, dial_size, dial_size);

    let Some(geom) = ParameterDialGeometry::new(dial_size) else { return; };
    let recipe = effective_proof_recipe(ctx);
    let pad_fractions = sdr_tone_pad().fractions(sdr_pad_values(recipe)).map(|v| v as f32);

    let disc_r = geom.field.disc_radius();
    let disc_rect = Rect::new(dial_x + geom.field.center[0] - disc_r, dial_y + geom.field.center[1] - disc_r, disc_r * 2.0, disc_r * 2.0);
    ctx.record(ElementKind::CustomDrawing, dial_rect, Some("proof-dial"));
    if texture_ready {
        ctx.list.push(DrawCmd::Image {
            rect: disc_rect,
            texture_id: PROOF_DIAL_TEXTURE_ID,
            uv: [0.0, 0.0, 1.0, 1.0],
            tint: [1.0; 4],
            radii: Radii::uniform(disc_r),
            transform: ctx.tx,
            clip: Some(ctx.clip),
            effect: ctx.effect,
        });
    } else {
        ctx.circle(disc_rect, ctx.colors.control_fill, ctx.colors.border, theme.border_emphasis, ctx.tx, ctx.clip);
    }
    ctx.circle(disc_rect, [0.0; 4], ctx.colors.border, theme.border_selected, ctx.tx, ctx.clip);

    let arc_fractions = [((recipe.exposure + 2.0) * 0.25).clamp(0.0, 1.0), recipe.highlight_color.clamp(0.0, 1.0)];
    let track_color = Color(ctx.colors.control_fill).with_alpha(0.75).to_array();
    for (arc_idx, (arc, frac)) in geom.arcs.iter().zip(arc_fractions).enumerate() {
        let dot_d = arc.width.max(6.0);
        let active_color = if arc_idx == 0 { ctx.colors.accent } else { [0.92, 0.58, 0.22, 0.95] };
        for seg in 0..=ARC_SEGMENTS {
            let t = seg as f32 / ARC_SEGMENTS as f32;
            let p = arc.point(t);
            let fill = if t <= frac { active_color } else { track_color };
            ctx.circle(Rect::new(dial_x + p[0] - dot_d * 0.5, dial_y + p[1] - dot_d * 0.5, dot_d, dot_d), fill, [0.0; 4], 0.0, ctx.tx, ctx.clip);
        }
        let handle = arc.point(frac);
        let mr = arc.marker_radius.max(6.0);
        ctx.circle(Rect::new(dial_x + handle[0] - mr, dial_y + handle[1] - mr, mr * 2.0, mr * 2.0), ctx.colors.accent_fg, active_color, theme.border_thumb, ctx.tx, ctx.clip);
    }

    let marker = geom.field.disc_marker(pad_fractions);
    let mr = geom.field.marker_radius().max(6.0);
    ctx.circle(Rect::new(dial_x + marker[0] - mr, dial_y + marker[1] - mr, mr * 2.0, mr * 2.0), ctx.colors.accent_fg, ctx.colors.accent, theme.border_thumb, ctx.tx, ctx.clip);

    let reset_r = Rect::new(dial_x + geom.reset[0], dial_y + geom.reset[1], geom.reset[2], geom.reset[3]);
    ctx.circle(reset_r, ctx.colors.control_fill, ctx.colors.border, theme.border_standard, ctx.tx, ctx.clip);
    let r_icon = (reset_r.width - theme.gap_lg).clamp(theme.icon_xs, theme.icon_md);
    let r_icon_r = Rect::new(reset_r.x + (reset_r.width - r_icon) * 0.5, reset_r.y + (reset_r.height - r_icon) * 0.5, r_icon, r_icon);
    ctx.record(ElementKind::Button, reset_r, Some("reset"));
    ctx.record(ElementKind::Icon, r_icon_r, Some("edit-undo-symbolic"));
    ctx.icon(r_icon_r, "edit-undo-symbolic", ctx.colors.text, ctx.tx, ctx.clip);

    let font_sz = ParameterDialGeometry::text_size(dial_size);
    let percentages = [recipe.contrast * 100.0, recipe.balance * 100.0, recipe.exposure * 25.0, recipe.highlight_color * 100.0];
    for (idx, readout) in geom.readouts(dial_size).iter().enumerate() {
        let icon_r = Rect::new(dial_x + readout.icon[0], dial_y + readout.icon[1], readout.icon[2], readout.icon[3]);
        ctx.record(ElementKind::Icon, icon_r, Some(SDR_READOUT_ICONS[idx]));
        ctx.icon(icon_r, SDR_READOUT_ICONS[idx], ctx.colors.secondary_text, ctx.tx, ctx.clip);
        let text = format!("{}%", percentages[idx].round() as i32);
        let text_r = Rect::new(dial_x + readout.text[0] - 21.0, dial_y + readout.text[1] - font_sz, 42.0, font_sz + 3.0);
        ctx.record(ElementKind::TextRun, text_r, Some(text.as_str()));
        ctx.text(text, text_r, font_sz, ctx.colors.secondary_text, theme.weight_regular, TextAlign::Center, Some(1), ctx.tx, ctx.clip);
    }

    if ctx.interactive {
        let world_dial = dial_rect.translate(ctx.translation[0], ctx.translation[1]);
        ctx.hits.push(world_dial, true, None, HitTarget::ProofDial { rect: world_dial, size: dial_size });
    }

    if has_sliders {
        let mut sy = dial_rect.max_y() + theme.gap_lg;
        let slider_h = theme.proof_slider_height;
        for (idx, control) in sdr_number_controls().iter().enumerate() {
            if sy + slider_h > body.max_y() - theme.gap_sm {
                break;
            }
            let base = if idx == 0 { recipe.exposure } else { recipe.highlight_color };
            let target = PaintTarget::static_in(ctx);
            paint_numeric_slider(ctx, NumericSliderProps { id: SliderId::ProofNumber(control.key), label: control.label, numeric: &control.numeric, base_value: base, rect: Rect::new(body.x + pad, sy, avail_w, slider_h), target });
            sy += slider_h + theme.gap_sm;
        }
    }
}

pub fn apply_proof_dial_point(recipe: SdrRendition, size: f32, part: u8, point: [f32; 2]) -> SdrRendition {
    let Some(geom) = ParameterDialGeometry::new(size) else { return recipe; };
    let mut next = recipe;
    match part {
        0 => next = sdr_from_pad(next, sdr_tone_pad().values(geom.field.disc_components(point).map(f64::from))),
        1 | 2 => {
            let control = &sdr_number_controls()[part as usize - 1].numeric;
            let raw = control.min + (control.max - control.min) * f64::from(geom.arcs[part as usize - 1].fraction(point));
            let snapped = ((raw / control.step).round() * control.step).clamp(control.min, control.max) as f32;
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
