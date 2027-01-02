use accesskit::{Action, NodeId, Role};
use ctk::{Interaction, PointerEvent, PointerPhase, Update, hash_key};
use ctk_scene::{CursorIcon, Radii, Rect, TextAlign};
use layer_core::EffectValue;
use layer_ui::{ContactId, ContactPhase, GradientColorTarget, GradientDestination, GradientEdit, GradientStopContact, GradientTrack, MessageId, NumericControl, NumericOperation, PropertyControl, UiAction};
use layer_ui_kit::components::{controls::{GradientBarGeometry, GradientEditorLayout, TextRole}, number_row::paint_numeric_readout};

use crate::{SliderId, a11y::slider_input_node_id, inventory::ElementKind, panel_ctx::{PanelContentContext, resolve_slider_fill_and_text}, targets::A11yBinding};
use super::{AppIntent, NumericPanelControls, PanelButtonOptions, PanelIcon, PanelEvent, PanelEventCtx, PanelPart, PanelPartKey, bind_panel_button, paint_panel_icon_button, selected_choice_menu, paint_context_menu_button};

const POLICY_GRADIENT_FAST_STEPS: f64 = 10.0;

pub(crate) fn position_action(target: &GradientDestination, index: usize, operation: NumericOperation, phase: Option<ContactPhase>) -> AppIntent {
    target.edit_action(GradientEdit::Position { index, operation }, phase).into()
}
fn gradient_group(ctx: &PanelEventCtx<'_>, target: &GradientDestination) -> Option<u64> {
    ctx.bar_slot.and_then(|s| ctx.snapshot?.controls.resolve_bar_reset(s, match target { GradientDestination::Tool { .. } => "gradient", GradientDestination::Effect { key, .. } => key })).map(|r| r.entry_id)
}

struct StopDrag {
    press: ctk::PressId,
    target: GradientDestination,
    contact: GradientStopContact,
    origin: [f32; 2],
    dragged: bool,
    tap_color: Option<GradientColorTarget>,
}

impl StopDrag {
    fn contact_msg(&self, edits: &crate::host::RunningEdits, phase: ContactPhase, x: f32) -> Option<AppIntent> {
        let cid = edits.get(self.press)?;
        Some(super::wrap_contact_tail(Some(cid), phase, self.target.edit_action(self.contact.moved_edit(x - self.origin[0]), Some(phase))))
    }
    fn end_msg(&self, edits: &crate::host::RunningEdits, edit: GradientEdit) -> Option<AppIntent> {
        let cid = edits.get(self.press)?;
        Some(super::wrap_contact_tail(Some(cid), ContactPhase::Up, self.target.edit_action(edit, Some(ContactPhase::Up))))
    }
}

fn color_target(
    target: &GradientDestination,
    index: usize,
    (document_epoch, trial_serial, original): &(u64, Option<u64>, Box<layer_core::GradientDefinition>),
) -> GradientColorTarget {
    GradientColorTarget {
        document_epoch: *document_epoch,
        destination: target.clone(),
        index,
        original: (**original).clone(),
        trial_serial: *trial_serial,
    }
}

struct HeldStop { target: GradientDestination, index: usize, node: NodeId, key: ctk::HeldKey, control_contact: Option<ContactId> }
impl HeldStop {
    fn edit(&self, steps: f64, phase: ContactPhase) -> Update<AppIntent> {
        Update::intent(super::wrap_contact_tail(self.control_contact, phase, self.target.edit_action(GradientEdit::step_stop(self.index, steps), Some(phase))))
    }
}

#[derive(Default)]
pub(crate) struct GradientEditor { drag: Option<StopDrag>, held: Option<HeldStop> }

impl GradientEditor {
    pub fn dragging(&self) -> bool { self.drag.is_some() }
    pub fn holding(&self) -> bool { self.held.is_some() }
    pub fn held_key(&self, node: NodeId) -> Option<&ctk::HeldKey> { self.held.as_ref().filter(|h| h.node == node).map(|h| &h.key) }
    fn end_key(&mut self, end: ctk::KeyEnd) -> Option<Update<AppIntent>> {
        let held = self.held.as_ref()?;
        let phase = match end {
            ctk::KeyEnd::Released(sym) if sym == held.key.press.keysym => ContactPhase::Up,
            ctk::KeyEnd::Released(_) => return None,
            ctk::KeyEnd::Cancel => ContactPhase::Cancel,
        };
        self.held.take().map(|held| held.edit(0., phase))
    }

    pub fn clear_drag(&mut self) {
        self.drag = None;
    }

    pub fn cancel(&mut self, edits: &crate::host::RunningEdits) -> Update<AppIntent> {
        self.drag.take().map_or_else(Update::ignored, |d| {
            let mut upd = Update::consumed().with_release();
            if let Some(msg) = d.contact_msg(edits, ContactPhase::Cancel, d.origin[0]) {
                upd.push_intent(msg);
            }
            upd
        })
    }

    pub fn pointer(&mut self, event: &PointerEvent, part: Option<&PanelPart>, rect: Rect, ctx: &mut PanelEventCtx<'_>) -> Option<Update<AppIntent>> {
        match event.phase {
            PointerPhase::Down => {
                let Some(PanelPart::GradientBar { target, positions, can_add, node, tap_color, .. }) = part else { return None; };
                if self.drag.as_ref().is_some_and(|d| event.yields_to(d.press)) { return Some(Update::consumed()); }
                let Some(contact) = GradientTrack::new(rect.width).begin(positions.iter().copied(), event.pos[0] - rect.x, *can_add) else { return Some(Update::consumed()); };
                let press = event.press_or_alloc();
                let Some(intent) = super::begin_press_contact(ctx, super::STREAM_GRADIENT, press, gradient_group(ctx, target), target.edit_action(contact.initial_edit(), Some(ContactPhase::Down))) else { return Some(Update::consumed().with_rebuild()); };
                let tap_color = tap_color.as_ref()
                    .filter(|_| contact.existing_stop().is_some())
                    .map(|base| color_target(target, contact.index, base));
                self.drag = Some(StopDrag {
                    press,
                    target: target.clone(),
                    contact,
                    origin: event.pos,
                    dragged: false,
                    tap_color,
                });
                let mut update = self.end_key(ctk::KeyEnd::Cancel).unwrap_or_default();
                update.merge(Update::intent(intent).with_capture().with_focus(*node));
                Some(update)
            }
            PointerPhase::Move => self.drag.as_mut().filter(|d| event.belongs_to(d.press)).map(|d| {
                if !d.dragged && event.moved_past(d.origin) {
                    d.dragged = true;
                }
                if d.dragged || d.tap_color.is_none() {
                    d.contact_msg(ctx.edits, ContactPhase::Move, event.pos[0]).map_or_else(Update::consumed, Update::intent)
                } else {
                    Update::consumed()
                }
            }),
            PointerPhase::Up => self.drag.take_if(|d| event.belongs_to(d.press)).map(|mut d| {
                let mut update = Update::consumed().with_release();
                let msg = if !d.dragged && let Some(color_target) = d.tap_color.take() {
                    d.end_msg(ctx.edits, GradientEdit::OpenColorMenu { target: Box::new(color_target) })
                } else {
                    d.contact_msg(ctx.edits, ContactPhase::Up, event.pos[0])
                };
                if let Some(msg) = msg {
                    update.push_intent(msg);
                }
                update
            }),
            PointerPhase::Cancel | PointerPhase::Leave => self.drag.as_ref().is_some_and(|d| event.belongs_to(d.press)).then(|| self.cancel(ctx.edits)),
        }
    }

    pub fn event(&mut self, event: &mut PanelEvent<'_, '_>) -> Option<Update<AppIntent>> {
        use ctk::text_edit::{
            KEYSYM_BACKSPACE, KEYSYM_DELETE, KEYSYM_ESCAPE, KEYSYM_KP_ENTER, KEYSYM_LEFT,
            KEYSYM_RETURN, KEYSYM_RIGHT, KEYSYM_SPACE,
        };
        match event {
            PanelEvent::KeyEnd(end) => self.end_key(*end),
            PanelEvent::FocusLost(node, _) if self.held_key(*node).is_some() => self.end_key(ctk::KeyEnd::Cancel),
            PanelEvent::Pointer { event, part, hit_rect, ctx } => self.pointer(event, *part, *hit_rect, ctx),
            PanelEvent::Key { key, ctx, .. } if key.keysym == KEYSYM_ESCAPE =>
                self.end_key(ctk::KeyEnd::Cancel).or_else(|| self.dragging().then(|| self.cancel(ctx.edits))),
            PanelEvent::Key { key, phase, now_ns, hit, ctx, .. } => {
                let repeats_held = *phase == ctk::KeyPhase::Repeat && self.held.as_ref().is_some_and(|h| h.key.press.keysym == key.keysym);
                if !repeats_held && key.modifiers.chorded() { return None; }
                hit.and_then(|hit| ctx.parts.with_panel(hit, |_, part| {
                    let PanelPart::GradientBar { target, selected, positions, node, tap_color, .. } = part else { return None; };
                    if let Some(base) = tap_color
                        && matches!(phase, ctk::KeyPhase::Down(_))
                        && matches!(key.keysym, KEYSYM_RETURN | KEYSYM_KP_ENTER | KEYSYM_SPACE)
                    {
                        let mut update = self.end_key(ctk::KeyEnd::Cancel).unwrap_or_default();
                        update.push_intent(UiAction::GradientColorMenu { target: color_target(target, *selected, base) }.into());
                        return Some(update.with_consumed(true));
                    }
                    if !GradientTrack::movable_stop(*selected, positions.len()) { return self.end_key(ctk::KeyEnd::Cancel); }
                    match key.keysym {
                        KEYSYM_BACKSPACE | KEYSYM_DELETE => {
                            let mut update = self.end_key(ctk::KeyEnd::Cancel).unwrap_or_default();
                            update.merge(Update::intent(super::scope_panel_intent(ctx, target.edit_action(GradientEdit::remove_stop(*selected), None))));
                            Some(update)
                        }
                        KEYSYM_LEFT | KEYSYM_RIGHT if !self.dragging() => {
                            let steps = if key.keysym == KEYSYM_LEFT { -1. } else { 1. } * if key.modifiers.shift { POLICY_GRADIENT_FAST_STEPS } else { 1. };
                            let live = self.held.as_ref().is_some_and(|h| h.node == *node && h.target == *target && h.index == *selected);
                            match phase {
                                ctk::KeyPhase::Down(repeat) => {
                                    let mut update = if live { Update::ignored() } else { self.end_key(ctk::KeyEnd::Cancel).unwrap_or_default() };
                                    if live {
                                        let held = self.held.as_mut().unwrap();
                                        held.key = ctk::HeldKey::new(key, *repeat, *now_ns);
                                        update.merge(held.edit(steps, ContactPhase::Move));
                                    } else {
                                        let Some((control_contact, intent)) = super::begin_panel_contact(ctx, super::STREAM_GRADIENT, gradient_group(ctx, target), target.edit_action(GradientEdit::step_stop(*selected, steps), Some(ContactPhase::Down))) else { return Some(update.with_consumed(true).with_rebuild()); };
                                        self.held = Some(HeldStop { target: target.clone(), index: *selected, node: *node, key: ctk::HeldKey::new(key, *repeat, *now_ns), control_contact });
                                        update.merge(Update::intent(intent));
                                    }
                                    Some(update)
                                }
                                ctk::KeyPhase::Repeat if live => {
                                    let held = self.held.as_mut()?;
                                    if held.key.press.keysym != key.keysym { return Some(Update::consumed()); }
                                    held.key.advance(*now_ns);
                                    Some(held.edit(steps, ContactPhase::Move))
                                }
                                ctk::KeyPhase::Repeat => Some(self.end_key(ctk::KeyEnd::Cancel).unwrap_or_else(Update::consumed)),
                            }
                        }
                        _ => None,
                    }
                })).flatten().or_else(|| if repeats_held { self.end_key(ctk::KeyEnd::Cancel) } else { None })
            }
            _ => None,
        }
    }

    pub fn paint(&self, ctx: &mut PanelContentContext<'_>, rect: Rect, control: &PropertyControl, numbers: &NumericPanelControls, enabled: bool) {
        let (EffectValue::Gradient(gradient), Some(model)) = (&control.value, control.gradient.as_ref()) else { return; };
        let Some(stop) = gradient.stops.get(model.selected) else { return; };
        let (snapshot, m) = (ctx.snapshot, ctx.theme.metrics);
        let loc = &snapshot.settings.localization;
        let target = &model.destination;
        let key = |name: &str| hash_key(("gradient", target, name));
        let author = |name: &str| match target { GradientDestination::Tool { .. } => format!("gradient-{name}"), GradientDestination::Effect { key, .. } => format!("gradient-{key}-{name}") };
        let layout = GradientEditorLayout::compute(rect, &m);
        ctx.text(layout.label, &control.label, TextRole::CaptionSecondary, TextAlign::Start);
        let (selected, menu) = selected_choice_menu(&model.interpolation_label, gradient.interpolation, enabled,
            model.interpolations.iter().map(|(value, label)| (*value, label)), |value| target.edit_action(GradientEdit::Interpolation { value }, None));
        paint_context_menu_button(ctx, layout.interpolation, layer_ui_kit::CapyMenuButton::ChoiceField, None, &selected, key("interpolation"), menu);
        let button = |ctx: &mut PanelContentContext<'_>, rect, label: &str, icon: &'static str, name: &str, edit, enabled| {
            let action_key = key(name);
            let author_id = ctx.declares_a11y().then(|| author(name));
            paint_panel_icon_button(ctx, rect, action_key, target.edit_action(edit, None), label,
                PanelButtonOptions { enabled, author_id: author_id.as_deref(), ..Default::default() }, PanelIcon::Standard(icon));
        };
        let reverse = model.reverse_item(enabled);
        let reverse_author = ctx.declares_a11y().then(|| author("reverse"));
        paint_panel_icon_button(ctx, layout.reverse, key("reverse"), reverse.action, &reverse.label,
            PanelButtonOptions { enabled: reverse.enabled, author_id: reverse_author.as_deref(), ..Default::default() }, PanelIcon::Standard(reverse.icon));
        button(ctx, layout.reset, &loc.text(MessageId::NATIVE_COLOR_RESET_GRADIENT), "layer-reset-symbolic", "reset", GradientEdit::Reset, enabled);
        self.paint_strip(ctx, layout.bar, control, enabled);
        let interior = enabled && GradientTrack::movable_stop(model.selected, gradient.stops.len());
        let id = SliderId::GradientPosition { target: target.clone(), index: model.selected };
        let numeric = NumericControl::percent();
        let position = ctx.slider_value(&id, stop.position);
        let readout = resolve_slider_fill_and_text(&numeric, position).1;
        let editing = numbers.state.editing_field(&id);
        let node = ctx.scoped_node(slider_input_node_id(ctx.panel, &id));
        let state = ctx.interaction_for_part(&PanelPartKey::NumericReadout(id.clone()), Some(node)).with(Interaction::DISABLED, !interior);
        paint_numeric_readout(&mut ctx.paint, ctx.theme, layout.position, &readout, state, editing.map(|(field, _)| field), editing.is_some_and(|(_, invalid)| invalid));
        ctx.record(ElementKind::TextRun, layout.position, Some(&readout));
        ctx.bind_standalone_numeric(id, layout.position, &numeric, position, interior, editing.is_some());
        button(ctx, layout.remove, &loc.text(MessageId::NATIVE_COLOR_REMOVE_STOP), "layer-minus-symbolic", "remove", GradientEdit::remove_stop(model.selected), interior);
        ctx.color_swatch(layout.color, Some(stop.color), key("color"), enabled, &control.label);
        let color_target = GradientColorTarget { document_epoch: snapshot.document.document_file.epoch, destination: model.destination.clone(), index: model.selected, original: gradient.clone(), trial_serial: model.trial_serial };
        let color_author = ctx.declares_a11y().then(|| author("stop-color"));
        bind_panel_button(ctx, layout.color, key("color"), UiAction::GradientColorMenu { target: color_target }, &loc.text(MessageId::NATIVE_COLOR_EDIT), PanelButtonOptions { enabled, author_id: color_author.as_deref(), ..Default::default() });
        button(ctx, layout.bucket, &loc.text(MessageId::NATIVE_COLOR_USE_SELECTED), "layer-fill-symbolic", "bucket", GradientEdit::UseCurrentColor { index: model.selected }, enabled);
    }

    pub fn paint_strip(&self, ctx: &mut PanelContentContext<'_>, geometry: GradientBarGeometry, control: &PropertyControl, enabled: bool) {
        let (EffectValue::Gradient(gradient), Some(model)) = (&control.value, control.gradient.as_ref()) else { return; };
        let (loc, m) = (&ctx.snapshot.settings.localization, ctx.theme.metrics);
        let target = &model.destination;
        let bar_key = hash_key(("gradient", target, "bar"));
        let bar_node = ctx.scoped_node(NodeId(hash_key(("gradient-bar", target))));
        let bar_state = ctx.interaction_for_part(&PanelPartKey::GradientBar(target.clone()), Some(bar_node)).with(Interaction::DISABLED, !enabled);
        ctx.gradient_bar_geometry(geometry, Radii::uniform(m.radius.control), gradient, Some(model.selected), bar_state);
        ctx.record(ElementKind::CustomDrawing, geometry.rect, Some(&control.label));
        if !enabled { return; }
        let tap_color = geometry.inset_stops.then(|| (ctx.snapshot.document.document_file.epoch, model.trial_serial, Box::new(gradient.clone())));
        let part = PanelPart::GradientBar {
            target: target.clone(), positions: gradient.stops.iter().map(|s| s.position).collect(),
            selected: model.selected, can_add: model.can_add, node: bar_node, tap_color: tap_color.clone(),
        };
        let Some((_, world)) = ctx.mount_control(geometry.hit_rect, part, crate::panel_ctx::MountedFocus::Numeric.control(bar_node, CursorIcon::Default), None) else { return };
        ctx.parts.declare_tip(&PanelPartKey::GradientBar(target.clone()), control.label.as_str());
        let world = world.intersect(ctx.visible_clip());
        ctx.declare(None, bar_node, || ctk::a11y::focusable_node(Role::Canvas, format!("gradient-bar-{bar_key}"), loc.text(MessageId::NATIVE_COLOR_ADD_STOP).as_ref(), world));
        if !ctx.declares_a11y() { return; }
        for (i, stop) in gradient.stops.iter().enumerate() {
            let stop_r = geometry.stop_rect(stop.position);
            let Some((world, _)) = ctx.paint.resolve_hit_rect(stop_r) else { continue; };
            let world = world.intersect(ctx.visible_clip());
            if world.is_empty() { continue; }
            let node = ctx.scoped_node(NodeId(hash_key(("gradient-stop", target, i))));
            let click_action = match &tap_color {
                Some(base) => UiAction::GradientColorMenu { target: color_target(target, i, base) },
                None => target.edit_action(GradientEdit::Stop { index: Some(i), position: stop.position, color: None, remove: false }, None),
            };
            let click_action = ctx.scope_action(click_action, true);
            ctx.bind_a11y(node, A11yBinding::Action(click_action));
            ctx.declare(Some(bar_node), node, || {
                let readout = resolve_slider_fill_and_text(&NumericControl::percent(), stop.position).1;
                let label = format!("{} {readout}", loc.text(MessageId::TOOL_CONTROL_GROUP_POSITION));
                let mut n = ctk::a11y::labeled_node(Role::Button, format!("gradient-stop-{bar_key}-{i}"), label, Some(world));
                n.add_action(Action::Click);
                if i == model.selected { n.set_state_description(loc.text(MessageId::NATIVE_SEARCH_SELECTED).as_ref()); }
                n
            });
        }
    }
}
