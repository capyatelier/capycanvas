use accesskit::{Action, NodeId, Role};
use ctk::{Interaction, KeyPress, PointerEvent, PointerPhase, Update, hash_key};
use ctk_scene::{CursorIcon, Radii, Rect, TextAlign};
use layer_core::EffectValue;
use layer_ui::{ContactPhase, ContextMenu, EffectAction, GradientColorTarget, GradientDestination, GradientEdit, MessageId, NumericControl, NumericOperation, PropertyControl, UiAction};
use layer_ui_kit::components::{charts::{HdrSwatchTileSpec, hdr_headroom, paint_hdr_swatch_tile}, controls::{GradientBarGeometry, GradientEditorLayout, TextRole}, number_row::paint_numeric_readout};

use crate::{SliderId, a11y::slider_input_node_id, inventory::ElementKind, panel_ctx::{PanelContentContext, resolve_slider_fill_and_text}, targets::A11yBinding};
use super::{AppIntent, NumericPanelControls, PanelButtonOptions, PanelEventCtx, PanelPart, PanelPartKey, bind_panel_button, linear_srgb_from_rgb_color, menu_choice, paint_context_menu_button};

const POLICY_GRADIENT_FAST_STEPS: f64 = 10.0;

fn edit_action(target: &GradientDestination, edit: GradientEdit) -> UiAction {
    UiAction::Effect { action: EffectAction::Gradient { target: target.clone(), edit } }
}

fn edit_intent(target: &GradientDestination, edit: GradientEdit, phase: Option<ContactPhase>) -> AppIntent {
    let action = EffectAction::Gradient { target: target.clone(), edit };
    AppIntent::from(UiAction::Effect { action: if let Some(phase) = phase { EffectAction::Gesture { phase, action: Box::new(action) } } else { action } })
}

pub(crate) fn position_action(target: &GradientDestination, index: usize, operation: NumericOperation, phase: Option<ContactPhase>) -> AppIntent {
    edit_intent(target, GradientEdit::Position { index, operation }, phase)
}

fn stop_edit(index: Option<usize>, position: f32) -> GradientEdit {
    GradientEdit::Stop { index, position, color: None, remove: false }
}

struct StopDrag {
    target: GradientDestination,
    index: usize,
    position: f32,
    origin_x: f32,
    span: f32,
}
impl StopDrag {
    fn contact(&self, phase: ContactPhase, x: f32) -> AppIntent {
        let position = (self.position + (x - self.origin_x) / self.span).clamp(0.0, 1.0);
        edit_intent(&self.target, stop_edit(Some(self.index), position), Some(phase))
    }
}

#[derive(Default)]
pub(crate) struct GradientEditor { drag: Option<StopDrag> }

impl GradientEditor {
    pub fn dragging(&self) -> bool { self.drag.is_some() }

    pub fn cancel(&mut self) -> Update<AppIntent> {
        self.drag.take().map_or_else(Update::ignored, |d| Update::intent(d.contact(ContactPhase::Cancel, d.origin_x)).with_release())
    }

    pub fn pointer(&mut self, event: &PointerEvent, part: Option<&PanelPart>, rect: Rect) -> Option<Update<AppIntent>> {
        match event.phase {
            PointerPhase::Down => {
                let Some(PanelPart::GradientBar { target, positions, can_add, node, .. }) = part else { return None; };
                let geom = GradientBarGeometry::new(rect);
                let position = geom.position(event.pos[0]);
                let existing = geom.nearest(positions, event.pos[0]);
                if existing.is_none() && !can_add { return Some(Update::consumed()); }
                let index = existing.unwrap_or_else(|| positions.partition_point(|pos| *pos < position));
                let position = existing.map_or(position, |i| positions[i]);
                let intent = edit_intent(target, stop_edit(existing, position), Some(ContactPhase::Down));
                self.drag = Some(StopDrag { target: target.clone(), index, position, origin_x: event.pos[0], span: geom.span });
                Some(Update::intent(intent).with_capture().with_focus(*node))
            }
            PointerPhase::Move => self.drag.as_ref().map(|d| Update::intent(d.contact(ContactPhase::Move, event.pos[0]))),
            PointerPhase::Up => self.drag.take().map(|d| Update::intent(d.contact(ContactPhase::Up, event.pos[0])).with_release()),
            PointerPhase::Cancel | PointerPhase::Leave => self.drag.is_some().then(|| self.cancel()),
        }
    }

    pub fn key(&mut self, key: &KeyPress, focused: Option<NodeId>, ctx: &PanelEventCtx<'_>) -> Update<AppIntent> {
        use ctk::text_edit::{KEYSYM_BACKSPACE, KEYSYM_DELETE, KEYSYM_ESCAPE, KEYSYM_LEFT, KEYSYM_RIGHT};
        if key.keysym == KEYSYM_ESCAPE && self.drag.is_some() { return self.cancel(); }
        if key.modifiers.ctrl || key.modifiers.alt || key.modifiers.logo { return Update::ignored(); }
        let Some(focused) = focused else { return Update::ignored(); };
        for (_, hit) in ctx.hits.iter() {
            if hit.mount != ctx.panel_mount { continue; }
            let command = ctx.parts.with_panel(*hit, |_, part| {
                let PanelPart::GradientBar { target, selected, positions, node, .. } = part else { return None; };
                if *node != focused { return None; }
                let interior = *selected > 0 && *selected + 1 < positions.len();
                let edit = match key.keysym {
                    KEYSYM_BACKSPACE | KEYSYM_DELETE if interior => GradientEdit::Stop { index: Some(*selected), position: positions[*selected], color: None, remove: true },
                    KEYSYM_LEFT | KEYSYM_RIGHT if interior => GradientEdit::Position { index: *selected,
                        operation: NumericOperation::Step { steps: if key.keysym == KEYSYM_LEFT { -1.0 } else { 1.0 } * if key.modifiers.shift { POLICY_GRADIENT_FAST_STEPS } else { 1.0 } } },
                    _ => return None,
                };
                Some(edit_intent(target, edit, None))
            }).flatten();
            if let Some(command) = command { return Update::intent(command); }
        }
        Update::ignored()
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
        let selected = model.interpolations.iter().find(|(value, _)| *value == gradient.interpolation).map(|(_, label)| label.as_str()).unwrap_or("");
        let menu = enabled.then(|| ContextMenu { title: model.interpolation_label.clone(), sections: vec![model.interpolations.iter().map(|(value, label)| {
            menu_choice(label, edit_action(target, GradientEdit::Interpolation { value: *value }), *value == gradient.interpolation)
        }).collect()] });
        paint_context_menu_button(ctx, layout.interpolation, None, selected, key("interpolation"), menu);
        let button = |ctx: &mut PanelContentContext<'_>, rect, label: &str, icon: &'static str, name: &str, edit, enabled| {
            let action_key = key(name);
            let state = ctx.action_state(action_key, enabled);
            ctx.icon_button(ElementKind::Button, rect, m.radius.control, icon, m.icon.md, state, false);
            let author_id = ctx.declares_a11y().then(|| author(name));
            bind_panel_button(ctx, rect, action_key, edit_action(target, edit), label, PanelButtonOptions { enabled, author_id: author_id.as_deref(), ..Default::default() });
        };
        button(ctx, layout.reverse, &model.reverse_label, "layer-flip-horizontal-symbolic", "reverse", GradientEdit::Reverse, enabled);
        button(ctx, layout.reset, &loc.text(MessageId::NATIVE_COLOR_RESET_GRADIENT), "layer-reset-symbolic", "reset", GradientEdit::Reset, enabled);
        let bar_node = ctx.scoped_node(NodeId(hash_key(("gradient-bar", target))));
        let bar_state = ctx.interaction_for_part(&PanelPartKey::GradientBar(target.clone()), Some(bar_node)).with(Interaction::DISABLED, !enabled);
        ctx.gradient_bar(layout.bar.rect, Radii::uniform(m.radius.control), gradient, Some(model.selected), bar_state);
        ctx.record(ElementKind::CustomDrawing, layout.bar.rect, Some(&control.label));
        if enabled {
            let part = PanelPart::GradientBar { target: target.clone(), positions: gradient.stops.iter().map(|s| s.position).collect(), selected: model.selected, can_add: model.can_add, node: bar_node };
            if let Some((_, world)) = ctx.mount_control(layout.bar.hit_rect, part, bar_node, CursorIcon::Pointer, crate::panel_ctx::MountedFocus::Numeric, None) {
                let world = world.intersect(ctx.visible_clip());
                ctx.declare(None, bar_node, || ctk::a11y::focusable_node(Role::Canvas, format!("gradient-bar-{}", key("bar")), loc.text(MessageId::NATIVE_COLOR_ADD_STOP).as_ref(), world));
                if ctx.declares_a11y() {
                    for (i, stop) in gradient.stops.iter().enumerate() {
                        let stop_r = layout.bar.stop_rect(stop.position);
                        let Some((world, _)) = ctx.paint.resolve_hit_rect(stop_r) else { continue; };
                        let world = world.intersect(ctx.visible_clip());
                        if world.is_empty() { continue; }
                        let node = ctx.scoped_node(NodeId(hash_key(("gradient-stop", target, i))));
                        ctx.bind_a11y(node, A11yBinding::Action(edit_action(target, stop_edit(Some(i), stop.position))));
                        ctx.declare(Some(bar_node), node, || {
                            let readout = resolve_slider_fill_and_text(&NumericControl::percent(), stop.position).1;
                            let label = format!("{} {readout}", loc.text(MessageId::TOOL_CONTROL_GROUP_POSITION));
                            let mut n = ctk::a11y::labeled_node(Role::Button, format!("gradient-stop-{}-{i}", key("bar")), label, Some(world));
                            n.add_action(Action::Click);
                            n.set_selected(i == model.selected);
                            n
                        });
                    }
                }
            }
        }
        let interior = enabled && model.selected > 0 && model.selected + 1 < gradient.stops.len();
        let id = SliderId::GradientPosition { target: target.clone(), index: model.selected };
        let numeric = NumericControl::percent();
        let position = ctx.slider_value(&id, stop.position);
        let readout = resolve_slider_fill_and_text(&numeric, position).1;
        let editing = numbers.state.editing_geometry(&id);
        let node = ctx.scoped_node(slider_input_node_id(ctx.panel, &id));
        let state = ctx.interaction_for_part(&PanelPartKey::NumericReadout(id.clone()), Some(node)).with(Interaction::DISABLED, !interior);
        paint_numeric_readout(&mut ctx.paint, ctx.theme, layout.position, &readout, state, editing.as_ref().map(|(g, _)| g), editing.as_ref().is_some_and(|(_, invalid)| *invalid));
        ctx.record(ElementKind::TextRun, layout.position, Some(&readout));
        ctx.bind_standalone_numeric(id, layout.position, &numeric, position, interior, editing.is_some());
        button(ctx, layout.remove, &loc.text(MessageId::NATIVE_COLOR_REMOVE_STOP), "layer-minus-symbolic", "remove", GradientEdit::Stop { index: Some(model.selected), position: stop.position, color: None, remove: true }, interior);
        let headroom = hdr_headroom(snapshot.is_float_document, snapshot.preview_sdr, snapshot.display_headroom);
        let rendition = ctx.optimistic_sdr.unwrap_or(snapshot.sdr_rendition);
        let state = ctx.action_state(key("color"), enabled);
        let spec = HdrSwatchTileSpec::tile(layout.color, Some(linear_srgb_from_rgb_color(stop.color)), headroom, rendition, false, false, state);
        paint_hdr_swatch_tile(&mut ctx.paint, ctx.theme, &spec);
        ctx.record(ElementKind::Button, layout.color, Some(control.label.as_str()));
        let color_target = GradientColorTarget { document_epoch: snapshot.document.document_file.epoch, destination: model.destination.clone(), index: model.selected, original: gradient.clone() };
        let color_author = ctx.declares_a11y().then(|| author("stop-color"));
        bind_panel_button(ctx, layout.color, key("color"), UiAction::GradientColorMenu { target: color_target }, &loc.text(MessageId::NATIVE_COLOR_EDIT), PanelButtonOptions { enabled, author_id: color_author.as_deref(), ..Default::default() });
        button(ctx, layout.bucket, &loc.text(MessageId::NATIVE_COLOR_USE_SELECTED), "layer-fill-symbolic", "bucket", GradientEdit::UseCurrentColor { index: model.selected }, enabled);
    }
}
