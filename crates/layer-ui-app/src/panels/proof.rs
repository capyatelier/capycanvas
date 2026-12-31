use ctk::{PointerPhase, PressMap, ScrollAreaKey, ScrollView, Update, hash_key};
use ctk_scene::{CursorIcon, Rect, TextAlign};
use layer_core::color::hdr::SdrRendition;
use layer_ui::parameter_pad::ParameterDialGeometry;
use layer_ui::proof_panel::{
    PrintProofControl, PrintProofEdit, ProofAction, SdrControlEdit, sdr_control, sdr_dial_hit, sdr_dial_recipe,
    localized_number_controls, proof_intents, proof_simulations,
};
use layer_ui::{CommandId, ContactPhase, ContextMenu, ProofMode, UiAction};
use layer_ui_kit::components::charts::{
    ProofDialSpec, paint_proof_dial, paint_proof_mode_segmented,
    ProofPrintLayout, paint_panel_checkbox, paint_proof_status, };
use layer_ui_kit::components::controls::TextRole;
use layer_ui_kit::components::panel_layout::ProofPanelLayout;

use crate::SliderId;
use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, PanelEvent, PanelModule, PanelPart, PanelSliderGroup,
    cancel_slider_group, bind_button_target, bind_panel_button, PanelButtonOptions, dispatch_standard_panel_event, menu_choice, paint_context_menu_button, selected_choice_menu,
};

pub const PROOF_DIAL_TEXTURE_EDGE: u32 = 256;

pub(crate) fn mode_button_key(mode: ProofMode) -> u64 {
    hash_key((30u8, match mode { ProofMode::Off => 0u8, ProofMode::Sdr => 1, ProofMode::Print => 2 }))
}

#[derive(Clone, Copy, Debug)]
struct ProofDialDrag { rect: Rect, size: f32, part: u8, origin: [f32; 2], initial: SdrRendition, optimistic_recipe: SdrRendition, document_epoch: u64 }

impl ProofDialDrag {
    fn local(&self, pos: [f32; 2]) -> [f32; 2] { [pos[0] - self.rect.x, pos[1] - self.rect.y] }
    fn dial_msg(&self, phase: ContactPhase, point: [f32; 2], contact: layer_ui::ContactId) -> AppIntent {
        AppIntent::from(ProofAction::Dial { phase, size: self.size, origin: self.local(self.origin), point, document_epoch: Some(self.document_epoch), contact: Some(contact) })
    }
    fn advance(&mut self, pos: [f32; 2], phase: ContactPhase, contact: layer_ui::ContactId) -> (SdrRendition, AppIntent) {
        let pt = self.local(pos);
        self.optimistic_recipe = apply_proof_dial_point(self.optimistic_recipe, self.size, self.part, pt);
        (self.optimistic_recipe, self.dial_msg(phase, pt, contact))
    }
}

pub struct ProofPanel {
    pub(crate) sliders: PanelSliderGroup,
    pub(crate) scroll: ScrollView,
    dial_drag: PressMap<ProofDialDrag>,
    optimistic_sdr: ctk::OptimisticValue<SdrRendition>,
    document_epoch: Option<u64>,
    revision: u64,
}

impl Default for ProofPanel { fn default() -> Self { Self::new(crate::panel_ctx::scroll_keys::PROOF) } }
impl ProofPanel {
    pub fn new(scroll_key: ScrollAreaKey) -> Self {
        let sliders = ctk::SliderGroup::with_filter(|id| matches!(id, SliderId::ProofNumber { .. }));
        Self { sliders, scroll: ScrollView::new(scroll_key), dial_drag: PressMap::new(), optimistic_sdr: ctk::OptimisticValue::new(), document_epoch: None, revision: 0 }
    }
    pub(crate) fn optimistic_sdr(&self) -> Option<SdrRendition> { self.optimistic_sdr.get().copied() }
    fn bump(&mut self) { self.revision = self.revision.wrapping_add(1); }

    fn commit_dial(&mut self, next: SdrRendition, seq: Option<u64>, msg: AppIntent) -> Update<AppIntent> {
        self.optimistic_sdr.set(next, seq);
        self.bump();
        Update::intent(msg)
    }

    fn clear_interaction(&mut self) {
        let _ = cancel_slider_group(&mut self.sliders, None);
        let _: Update<AppIntent> = self.scroll.cancel_drag();
        if !self.dial_drag.is_empty() {
            self.dial_drag.clear();
            self.optimistic_sdr.clear();
            self.bump();
        }
    }
}

impl PanelModule for ProofPanel {
    fn extra_revision(&self) -> u64 { self.revision }
    fn has_extra_interaction(&self) -> bool { !self.dial_drag.is_empty() || self.optimistic_sdr.has_ack_floor() }


    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        let (m, snapshot) = (ctx.theme.metrics, ctx.snapshot);
        let loc = &snapshot.settings.localization;
        let Some(layout) = ProofPanelLayout::new(body, &m) else { return };
        let document_epoch = snapshot.document.document_file.epoch;
        let mode = snapshot.proof_mode;
        let enabled = !snapshot.document.document_file.busy;
        let node_for = |mode| accesskit::NodeId(hash_key(("proof-mode", mode_button_key(mode))));
        let choices: Vec<_> = ProofMode::available(snapshot.is_float_document).iter().map(|&mode| {
            let node = ctx.scoped_node(node_for(mode));
            let state = ctx.interaction_for(&PanelPart::ProofMode { mode, document_epoch }, Some(node)).with(ctk::Interaction::DISABLED, !enabled);
            (mode, mode.label(loc), state)
        }).collect();
        let rects = paint_proof_mode_segmented(&mut ctx.paint, ctx.theme, layout.modes, &choices, mode);
        for ((choice, label, _), rect) in choices.into_iter().zip(rects) {
            ctx.record(ElementKind::Toggle, rect, Some(&label));
            ctx.record(ElementKind::TextRun, rect, Some(&label));
            let node = ctx.scoped_node(node_for(choice));
            let author = ctx.declares_a11y().then(|| format!("proof-mode-{}", mode_button_key(choice)));
            bind_button_target(ctx, rect, PanelPart::ProofMode { mode: choice, document_epoch }, node, &label, PanelButtonOptions {
                enabled, selected: Some(choice == mode), author_id: author.as_deref(), ..Default::default()
            });
        }
        let page = match mode { ProofMode::Off => 0, ProofMode::Sdr => 1, ProofMode::Print => 2 };
        ctx.sliding_pages((hash_key(("proof-modes", ctx.panel)), page), layout.content, false, |ctx| {
            match mode {
                ProofMode::Off => {}
                ProofMode::Sdr => {
                    let (dial_rect, sliders) = layout.sdr(&m);
                    let dial_size = dial_rect.width;
                    let Some(geom) = ParameterDialGeometry::new(dial_size) else { return };
                    let recipe = effective_proof_recipe(ctx);
                    let spec = ProofDialSpec {
                        dial_rect, texture_id: crate::TextureNamespace::ProofDial.texture_base(), texture_ready: ctx.shared.proof_texture.get().is_some(),
                        sdr: recipe, reset_state: ctx.interaction_for(&PanelPart::ProofDial { size: dial_size, document_epoch }, None),
                    };
                    ctx.with_inventory(|paint, theme, record| paint_proof_dial(paint, theme, &geom, &spec, record));
                    ctx.push_part_cursor(dial_rect, CursorIcon::Default, PanelPart::ProofDial { size: dial_size, document_epoch });
                    let values = [recipe.exposure, recipe.highlight_color];
                    for (((control, label), rect), value) in localized_number_controls(loc).into_iter().zip(sliders).zip(values) {
                        ctx.numeric_slider(SliderId::ProofNumber { key: control.key, document_epoch }, &label, &control.numeric, value, rect, true);
                    }
                }
                ProofMode::Print => paint_print_controls(ctx, layout.content),
            }
        });
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => {
                let owns_dial = self.dial_drag.resolve(event);
                match event.phase {
                    PointerPhase::Down if matches!(part, Some(PanelPart::ProofDial { .. })) => {
                        let Some(PanelPart::ProofDial { size, document_epoch }) = part else { return Update::ignored(); };
                        if self.dial_drag.held_by_other(event) { return Update::consumed(); }
                        self.dial_drag.clear();
                        let local = [event.pos[0] - hit_rect.x, event.pos[1] - hit_rect.y];
                        let Some(dp) = sdr_dial_hit(*size, local) else {
                            return Update::consumed();
                        };
                        let initial = self.optimistic_sdr.get().copied()
                            .unwrap_or_else(|| ctx.snapshot.map_or_else(SdrRendition::default, |s| s.sdr_rendition));
                        if dp == 3 || event.is_double_click() {
                            let next = sdr_control(initial, dp, SdrControlEdit::Reset).unwrap_or(initial);
                            let msg = AppIntent::from(ProofAction::Control { part: dp, edit: SdrControlEdit::Reset, phase: None, document_epoch: Some(*document_epoch) });
                            return self.commit_dial(next, Some(ctx.alloc_action_seq()), msg);
                        }
                        let next = apply_proof_dial_point(initial, *size, dp, local);
                        let press = event.press_or_alloc();
                        let contact = ctx.edits.begin(crate::panels::STREAM_PROOF_DIAL, press);
                        let drag = ProofDialDrag { rect: hit_rect, size: *size, part: dp, origin: event.pos, initial, optimistic_recipe: next, document_epoch: *document_epoch };
                        self.dial_drag.insert(press, drag);
                        self.commit_dial(next, None, drag.dial_msg(ContactPhase::Down, local, contact)).with_capture()
                    }
                    PointerPhase::Move if let Some(press) = owns_dial => {
                        let Some(drag) = self.dial_drag.get_mut(press) else { return Update::ignored() };
                        let Some(contact) = ctx.edits.get(press) else { return Update::consumed() };
                        let (next, msg) = drag.advance(event.pos, ContactPhase::Move, contact);
                        self.commit_dial(next, None, msg)
                    }
                    PointerPhase::Up if let Some(press) = owns_dial => {
                        let Some(mut drag) = self.dial_drag.take(press) else { return Update::ignored().veto_tap() };
                        let Some(contact) = ctx.edits.get(press) else {
                            if self.dial_drag.is_empty() {
                                self.optimistic_sdr.clear();
                                self.bump();
                            }
                            return Update::consumed().with_release().with_rebuild();
                        };
                        if event.is_double_click() {
                            let cancel = drag.dial_msg(ContactPhase::Cancel, drag.local(drag.origin), contact);
                            let next = sdr_control(drag.initial, drag.part, SdrControlEdit::Reset).unwrap_or(drag.initial);
                            let reset = AppIntent::from(ProofAction::Control { part: drag.part, edit: SdrControlEdit::Reset, phase: None, document_epoch: Some(drag.document_epoch) });
                            let mut upd = Update::intent(cancel);
                            upd.merge(self.commit_dial(next, Some(ctx.alloc_action_seq() + 2), reset));
                            return upd.with_release();
                        }
                        let (next, msg) = drag.advance(event.pos, ContactPhase::Up, contact);
                        self.commit_dial(next, Some(ctx.alloc_action_seq()), msg).with_release()
                    }
                    PointerPhase::Cancel | PointerPhase::Leave if let Some(press) = owns_dial => {
                        let Some(drag) = self.dial_drag.take(press) else { return Update::ignored() };
                        if self.dial_drag.is_empty() {
                            self.optimistic_sdr.clear();
                            self.bump();
                        }
                        let mut upd = Update::consumed().with_release().with_rebuild();
                        if let Some(contact) = ctx.edits.get(press) {
                            upd.push_intent(drag.dial_msg(ContactPhase::Cancel, drag.local(drag.origin), contact));
                        }
                        upd
                    }
                    _ => dispatch_standard_panel_event(Some(&mut self.scroll), Some(&mut self.sliders), PanelEvent::Pointer { event, part, hit_rect, ctx }),
                }
            }

            PanelEvent::Reconcile { snapshot, .. } => {
                let epoch = snapshot.document.document_file.epoch;
                if self.document_epoch.replace(epoch).is_some_and(|old| old != epoch) {
                    self.clear_interaction();
                    let _ = self.sliders.discard_optimistic_where(|_| true);
                    if self.optimistic_sdr.get().is_some() {
                        self.optimistic_sdr.clear();
                        self.bump();
                    }
                }
                let _ = self.sliders.reconcile(snapshot.acked_action_seq);
                if self.optimistic_sdr.reconcile(snapshot.acked_action_seq) {
                    self.bump();
                }
                Update::ignored()
            }
            other => dispatch_standard_panel_event(Some(&mut self.scroll), Some(&mut self.sliders), other),
        }
    }
}

fn paint_print_controls(ctx: &mut PanelContentContext<'_>, content: Rect) {
    use PrintProofControl as C;
    let (snapshot, m) = (ctx.snapshot, ctx.theme.metrics);
    let loc = &snapshot.settings.localization;
    let print = &snapshot.proof_print;

    let layout = ProofPrintLayout::compute(content, &m, print.busy || print.error.is_some());
    let drawing = snapshot.document.tabs.iter().find(|tab| tab.active).map(|tab| tab.id.clone());
    let edit = |edit| UiAction::PrintProof { document_epoch: snapshot.document.document_file.epoch, drawing: drawing.clone(), edit };
    let enabled = !snapshot.document.document_file.busy;
    ctx.with_scroll(content, layout.content_height.max(content.height), |ctx, _| {
        for (index, (kind, label_rect, rect)) in layout.rows.iter().copied().enumerate() {
            let label = kind.localized_label(loc);
            let key = hash_key(("proof-print", index));
            if let Some(label_rect) = label_rect {
                ctx.text(label_rect, &label, TextRole::Body, TextAlign::Start);
            }
            match kind {
                C::Profile => {
                    let selected = print.profile_name.as_ref().map(|name| layer_ui::ExportProfileCaption::for_name(name.clone()).message(loc));
                    let chosen = selected.unwrap_or_else(|| loc.text(layer_ui::MessageId::COLOR_FEATURES_PROOF_PROFILE_CHOICE).to_string());
                    let purpose = layer_ui::profile_library::ProfilePickerPurpose::Proof;
                    let model = enabled.then(|| ContextMenu {
                        title: label.to_string(), sections: std::iter::once(purpose.standard().into_iter().filter_map(|profile| {
                            let layer_core::color::ColorProfile::Builtin(space) = profile.profile else { return None };
                            Some(menu_choice(profile.display_name(loc), edit(PrintProofEdit::Profile { space }), print.builtin_profile == Some(space)))
                        }).collect()).chain(layer_ui::saved_profiles::library_sections(&purpose, None, &snapshot.saved_profiles,
                            layer_ui::saved_profiles::ProfileTarget::Proof, loc)).collect(),
                    });
                    paint_context_menu_button(ctx, rect, layer_ui_kit::CapyMenuButton::ChoiceMenu, None, &chosen, key, model);
                }
                C::Simulation | C::Intent => {
                    let (selected, model) = if kind == C::Simulation {
                        selected_choice_menu(&label, print.simulation, enabled, proof_simulations(loc).map(|c| (c.value, c.label)), |value| edit(PrintProofEdit::Simulation { value }))
                    } else {
                        selected_choice_menu(&label, print.intent, enabled, proof_intents(loc).map(|c| (c.value, c.label)), |value| edit(PrintProofEdit::Intent { value }))
                    };
                    paint_context_menu_button(ctx, rect, layer_ui_kit::CapyMenuButton::ChoiceField, None, &selected, key, model);
                }
                C::BlackPointCompensation | C::GamutWarning => {
                    let (on, enabled, action, author_id) = if kind == C::BlackPointCompensation {
                        (print.bpc, enabled && print.bpc_available(), edit(PrintProofEdit::BlackPointCompensation { enabled: !print.bpc }), "proof-bpc")
                    } else {
                        (snapshot.gamut_warning, snapshot.commands.iter().any(|c| c.id == CommandId::GamutWarning && c.enabled), UiAction::Invoke { command: CommandId::GamutWarning }, "proof-gamut-warning")
                    };
                    let state = ctx.action_state(key, enabled);
                    paint_panel_checkbox(&mut ctx.paint, ctx.theme, rect, on, &label, state);
                    ctx.record(ElementKind::Toggle, rect, Some(&label));
                    bind_panel_button(ctx, rect, key, action, &label, PanelButtonOptions {
                        role: accesskit::Role::CheckBox, author_id: Some(author_id), enabled, toggled: Some(on), ..Default::default()
                    });
                }
            }
        }
        if let Some(rect) = layout.status {
            let preparing = loc.text(layer_ui::MessageId::COLOR_FEATURES_PROOF_PREPARING);
            let status = print.error.as_deref().unwrap_or(&preparing);
            paint_proof_status(&mut ctx.paint, ctx.theme, rect, status);
            ctx.record(ElementKind::TextRun, rect, Some(status));
            ctx.status_label(rect, hash_key("proof-print-status"), || "proof-setup-status".into(), status);
        }
    });
}

fn apply_proof_dial_point(recipe: SdrRendition, size: f32, part: u8, point: [f32; 2]) -> SdrRendition {
    ParameterDialGeometry::new(size).and_then(|geom| sdr_dial_recipe(&geom, recipe, part, point).ok()).unwrap_or(recipe)
}

fn effective_proof_recipe(ctx: &PanelContentContext<'_>) -> SdrRendition {
    let document_epoch = ctx.snapshot.document.document_file.epoch;
    let mut recipe = ctx.optimistic_sdr.unwrap_or(ctx.snapshot.sdr_rendition);
    recipe.exposure = ctx.slider_value(&SliderId::ProofNumber { key: "exposure", document_epoch }, recipe.exposure);
    recipe.highlight_color = ctx.slider_value(&SliderId::ProofNumber { key: "highlight_color", document_epoch }, recipe.highlight_color);
    recipe
}

#[cfg(test)]
mod tests {
    use ctk::{Component, ComponentInput, Components, LeafOffers, MountGeneration, MountId, MouseButton, OwnedHits, PointerEvent, PointerPhase, TapBinding, UpdateOp, WidgetId};
    use super::*;

    struct ProofComp {
        part: PanelPart,
        rect: Rect,
    }
    struct ProofCtx {
        panel: ProofPanel,
        seq: u64,
        bubbles: layer_ui_kit::components::bubble::BubbleInteraction,
        edits: crate::host::RunningEdits,
        parts: crate::targets::ScenePartTables,
        hits: crate::hit::SceneHits,
        nodes: crate::targets::ScrollBindings,
        mount: MountId,
    }
    impl Component for ProofComp {
        type Key = u8;
        type Target = u8;
        type Msg = AppIntent;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ProofCtx;
        fn key(&self) -> u8 { 1 }
        fn build(&mut self, _: &mut ctk::BuildInputs<'_, '_, Self>, _: &mut ctk::PaintCtx<'_, u8, u8>) {}
        fn gesture_offers(_: &Self::EventCtx<'_>, _: &u8, _: &PointerEvent, _: Rect) -> LeafOffers {
            LeafOffers::from(ctk::GestureOffers::direct_surface()).with_tap(TapBinding::CONTROL)
        }
        fn handle(&mut self, ctx: &mut Self::EventCtx<'_>, _: Option<&ctk::RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<AppIntent> {
            let ComponentInput::Pointer(event, _) = input else { return Update::ignored() };
            let mut pctx = crate::panels::PanelEventCtx {
                panel_mount: ctx.mount, is_primary: true, snapshot: None, live_snapshot: None, live_layout: None,
                hits: &ctx.hits, parts: &ctx.parts, scroll_offsets: &[], scroll_bindings: &ctx.nodes, outer_scroll: None, scale: 1.0,
                next_action_seq: &mut ctx.seq, bubbles: &mut ctx.bubbles, edits: &mut ctx.edits, control_surface: None, bar_slot: None,
            };
            ctx.panel.event(PanelEvent::Pointer { event, part: Some(&self.part), hit_rect: self.rect, ctx: &mut pctx })
        }
    }

    #[test]
    fn double_click_arc_resets_the_proof_control() {
        let geom = ParameterDialGeometry::new(200.0).unwrap();
        let (arc_pt, dial_r, part) = (geom.arcs[0].point(0.5), Rect::new(0.0, 0.0, 200.0, 200.0), PanelPart::ProofDial { size: 200.0, document_epoch: 7 });
        let mut comps = Components::new(layer_ui::CAPY_CORNER_CURVE);
        let mut init = Some(ProofComp { part, rect: dial_r });
        comps.sync_order(&[1], |_| init.take().unwrap());
        let mut hits = OwnedHits::new(layer_ui::CAPY_CORNER_CURVE);
        hits.push(dial_r, false, None, 1u8, 1u8);
        let mut ctx = ProofCtx {
            panel: ProofPanel::default(),
            seq: 1,
            bubbles: layer_ui_kit::components::bubble::BubbleInteraction::default(),
            edits: crate::host::RunningEdits::default(),
            parts: crate::targets::ScenePartTables::default(),
            hits: crate::hit::SceneHits::new(layer_ui::CAPY_CORNER_CURVE),
            nodes: crate::targets::ScrollBindings::default(),
            mount: MountId::new(WidgetId::next(), MountGeneration::INITIAL),
        };
        for (phase, ts) in [(PointerPhase::Down, 1_000_000), (PointerPhase::Up, 10_000_000)] {
            let _ = comps.route_pointer(&mut ctx, &hits, PointerEvent::mouse(MouseButton::Primary, phase, arc_pt, [400.0, 400.0], ts));
        }
        let upd_down = comps.route_pointer(&mut ctx, &hits, PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, arc_pt, [400.0, 400.0], 50_000_000));
        assert!(!upd_down.ops.iter().any(|op| matches!(op, UpdateOp::Intent(AppIntent::Session(crate::SessionCommand::Proof(ProofAction::Control { edit: SdrControlEdit::Reset, .. }))))));
        let upd = comps.route_pointer(&mut ctx, &hits, PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, arc_pt, [400.0, 400.0], 60_000_000));
        assert!(upd.ops.iter().any(|op| matches!(op, UpdateOp::Intent(AppIntent::Session(crate::SessionCommand::Proof(ProofAction::Control { part: 1, edit: SdrControlEdit::Reset, phase: None, document_epoch: Some(7) }))))));
    }
}
