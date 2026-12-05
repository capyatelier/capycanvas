use accesskit::{Action, ActionData, ActionRequest};
use ctk::a11y::SliderAction;
use ctk::Update;
use layer_ui::{
    ContactPhase, CustomizationAction, LayerAction, NumericOperation, Panel, UiAction,
};

use crate::{
    SliderId, hit::PanelSlot, workspace::WorkspacePart,
    host::{CapyEventCtx, HostState},
    panels::AppIntent, popup::active_document_id_str, targets::{A11yBinding, LayerA11yKind},
};
use super::{action_update, column_icon_node_id, panel_tab_node_id};

pub(crate) fn action_group(id: u32, ctx: &mut CapyEventCtx<'_>, req: &ActionRequest) -> Option<Update<AppIntent>> {
    let (idx, panel) = {
        let s = ctx.state();
        let g = ctx.layout().resolved.as_ref()?.groups.iter().find(|g| g.id == id && g.tabs_visible)?;
        let snap = s.snapshot.as_ref()?;
        let layout = &snap.layout.workspace.layout;
        if ctx.layout().zen_hidden && !layout.shows_in_zen(id) { return None; }
        let (idx, panel) = find_tab(id, &g.panels, req)?;
        if layout.panel_group(panel) != Some(id) || layout.group_panels(id).ok()? != g.panels.as_slice() { return None; }
        (idx, panel)
    };
    action_dock_tab(id, idx, panel, ctx, req)
}

pub(crate) fn action_drawer(id: crate::hit::DrawerId, ctx: &mut CapyEventCtx<'_>, req: &ActionRequest) -> Option<Update<AppIntent>> {
    let (group, idx, panel) = {
        let s = ctx.state();
        let snap = s.snapshot.as_ref()?;
        if ctx.layout().zen_hidden || s.drawer_transitions.contains_key(&id) { return None; }
        let tabs = crate::drawers::find_drawer(snap, id)?.tabs.as_ref()?;
        let (idx, panel) = find_tab(tabs.group, &tabs.panels, req)?;
        (tabs.group, idx, panel)
    };
    action_dock_tab(group, idx, panel, ctx, req)
}

fn find_tab(group: u32, panels: &[Panel], req: &ActionRequest) -> Option<(usize, Panel)> {
    panels.iter().copied().enumerate().find(|(_, panel)| panel_tab_node_id(group, *panel) == req.target_node)
}

fn action_dock_tab(group: u32, idx: usize, panel: Panel, ctx: &mut CapyEventCtx<'_>, req: &ActionRequest) -> Option<Update<AppIntent>> {
    let mut update = match req.action {
        Action::Click => action_update(UiAction::SelectPanelTab { group, panel }),
        Action::ScrollIntoView => Update::consumed(),
        _ => return None,
    };
    let layout = ctx.layout_arc();
    if ctx.state_mut().workspace.reveal_tab(&layout.tabs, group, idx)? { update = update.with_rebuild(); }
    Some(update)
}
pub(crate) fn action_collapsed_column(
    col_id: u32, ctx: &mut CapyEventCtx<'_>, req: &ActionRequest,
) -> Option<Update<AppIntent>> {
    if req.action != Action::Click { return None; }
    let (group, panel) = ctx.hits().iter().find_map(|(_, hit)| match ctx.parts().workspace(*hit) {
        Some(WorkspacePart::CollapsedColumnIcon { column, group, panel })
            if column == col_id && column_icon_node_id(column, group, panel) == req.target_node => Some((group, panel)),
        _ => None,
    })?;
    Some(action_update(UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { group, panel } }))
}

pub(crate) fn action_panel(
    slot: PanelSlot, panel: Panel, ctx: &mut CapyEventCtx<'_>, req: &ActionRequest,
) -> Option<Update<AppIntent>> {
    use {A11yBinding as B, LayerA11yKind as K};
    let mount = ctx.state().panels.mount_for(slot, panel)?;
    let binding = ctx.parts().a11y_binding(mount, req.target_node)?;
    match binding {
        B::Action(act) if req.action == Action::Click => Some(action_update(act)),
        B::HdrIntensity(context) => {
            let snap = ctx.state().snapshot.as_deref()?;
            let colors = &snap.brush.colors;
            if snap.color_menu_context.map(|live| live.edit) != Some(context) || !snap.is_float_document || colors.transparent() {
                return None;
            }
            let action = match ctk::a11y::SliderAction::from_request(req)? {
                ctk::a11y::SliderAction::Set(value) => {
                    let [min, max] = layer_ui::HdrIntensityArc::range(colors.hdr_intensity(), colors.hdr_depth());
                    if !(f64::from(min)..=f64::from(max)).contains(&value) { return None; }
                    layer_ui::ColorAction::HdrIntensity { stops: value as f32 }
                }
                ctk::a11y::SliderAction::Step(steps) => layer_ui::ColorAction::StepHdrIntensity { steps },
            };
            Some(action_update(UiAction::ColorEdit { context, action }))
        }
        B::PanelTextInput(key) if req.action == Action::SetValue => {
            let Some(ActionData::Value(text)) = req.data.as_ref() else { return None };
            Some(ctx.with_panel(mount, |v, _| v.event(crate::panels::PanelEvent::SetText { key, text })))
        }
        B::PanelButton(hit) if req.action == Action::Click => ctx.activate_panel_hit(hit),
        B::PanelButton(hit) if req.action == Action::ShowContextMenu => ctx.show_panel_context_hit(hit, req.target_node),
        B::ContextMenu(hit) if matches!(req.action, Action::Click | Action::Expand) => ctx.activate_panel_hit(hit),
        B::Layer { kind, document_id, layer_id } => {
            let Some(layer) = live_layer(ctx.state(), document_id.as_deref(), layer_id) else {
                return Some(Update::ignored());
            };
            let (id, visible) = (layer.id, layer.visible);
            let layer_act = |action| Some(action_update(UiAction::Layer { action }));
            match (kind, req.action) {
                (K::Row | K::Name, Action::Click) => layer_act(LayerAction::Select { id, mask: false }),
                (K::Row, Action::ShowContextMenu) => {
                    let document = ctx.state().snapshot.as_ref()?.document.document_file.epoch;
                    let key = crate::panels::PanelPartKey::LayerRow { document, layer: id };
                    ctx.show_panel_context_hit(ctk::LocalHit::probe(mount, key.token()), req.target_node)
                }
                (K::Row, Action::ScrollIntoView) => {
                    let _ = ctx.state_mut().scroll_layer_into_view_for(mount, id);
                    Some(Update::consumed())
                }
                (K::Selection, Action::Click) => layer_act(LayerAction::ToggleSelection { id }),
                (K::Visibility, Action::Click) => layer_act(LayerAction::Visibility { id, value: !visible }),
                (K::RenameInput, Action::SetValue) => {
                    if let Some(ActionData::Value(v)) = req.data.as_ref() {
                        ctx.state_mut().panels.set_inline_rename_text_for(mount, v);
                        return Some(Update::consumed());
                    }
                    Some(Update::ignored())
                }
                _ => Some(Update::ignored()),
            }
        }
        B::SliderInput { id, numeric, value } if req.action == Action::SetValue => {
            let s = ctx.state_mut();
            let parsed = match req.data.as_ref() {
                Some(ActionData::Value(text)) => {
                    let live = s.panels.optimistic_slider(&id).unwrap_or(value);
                    numeric.resolve(f64::from(live), NumericOperation::Expression { text: text.to_string() })
                        .map(|r| r.value as f32).ok()
                }
                _ => None,
            };
            Some(parsed.map_or_else(Update::ignored, |next| apply_slider_a11y_value(s, &id, next)))
        }
        B::Slider { id, numeric, value } => {
            let s = ctx.state_mut();
            let live = s.panels.optimistic_slider(&id).unwrap_or(value);
            let operation = match SliderAction::from_request(req)? {
                SliderAction::Set(value) => NumericOperation::Value { value },
                SliderAction::Step(step) => NumericOperation::Step { steps: f64::from(step) },
            };
            let next = numeric.resolve(f64::from(live), operation).ok()?;
            Some(apply_slider_a11y_value(s, &id, next.value as f32))
        }
        _ => None,
    }
}

fn live_layer<'a>(
    s: &'a HostState, document_id: Option<&str>, layer_id: u64,
) -> Option<&'a layer_ui::LayerState> {
    let snap = s.snapshot.as_deref()?;
    (active_document_id_str(snap) == document_id)
        .then(|| snap.document.layers.iter().find(|l| l.id == layer_id)).flatten()
}

fn apply_slider_a11y_value(s: &mut HostState, slider_id: &SliderId, value: f32) -> Update<AppIntent> {
    let seq = Some(s.next_action_seq());
    let mut upd = s.panels.set_slider_value(slider_id, value, ContactPhase::Up, seq);
    match slider_id {
        SliderId::LayerOpacity(id) => {
            upd.retain_intents(|m| !matches!(
                m, AppIntent::Session(crate::SessionCommand::Ui(UiAction::Effect { action: layer_ui::EffectAction::Gesture { .. } }))
            ));
            upd.push_intent(AppIntent::from(UiAction::SetLayerOpacity { id: Some(*id), opacity: value }));
        }
        SliderId::GradientPosition { target, index } => {
            upd.retain_intents(|m| !matches!(m, AppIntent::Session(crate::SessionCommand::Ui(UiAction::Effect { action: layer_ui::EffectAction::Gesture { .. } }))));
            upd.push_intent(AppIntent::from(UiAction::Effect { action: layer_ui::EffectAction::Gradient {
                target: target.clone(), edit: layer_ui::GradientEdit::Position { index: *index, operation: NumericOperation::Value { value: f64::from(value) } },
            } }));
        }
        SliderId::ToolSetting(name) => {
            upd.retain_intents(|m| !matches!(m, AppIntent::Session(crate::SessionCommand::Ui(UiAction::ToolSettingContact { .. }))));
            upd.push_intent(AppIntent::from(UiAction::SetToolSetting { id: (*name).into(), value }));
        }
        _ => {}
    }
    upd.consumed = true;
    upd
}
