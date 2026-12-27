use accesskit::{Action, ActionData, ActionRequest};
use ctk::a11y::SliderAction;
use ctk::Update;
use layer_ui::{
    CustomizationAction, LayerAction, NumericOperation, Panel, UiAction,
};

use crate::{
    hit::{ComponentKey, PanelSlot}, workspace::WorkspacePart,
    host::{CapyEventCtx, HostState},
    panels::AppIntent, targets::{A11yBinding, LayerA11yKind},
};
use super::{action_update, column_icon_node_id, panel_tab_node_id};

pub(crate) fn action_dock_surface(owner: ComponentKey, ctx: &mut CapyEventCtx<'_>, req: &ActionRequest) -> Option<Update<AppIntent>> {
    let (group, idx, panel) = {
        let s = ctx.state();
        let presented = ctx.layout().snapshot.as_ref()?;
        let live = s.snapshot.as_ref()?;
        if presented.layout.workspace_id != live.layout.workspace_id { return None; }
        let (group, panels) = match owner {
            ComponentKey::Group(id) => {
                let g = ctx.layout().resolved.as_ref()?.groups.iter().find(|g| g.id == id && g.tabs_visible)?;
                let layout = &live.layout.workspace.layout;
                if ctx.layout().zen_hidden && !layout.shows_in_zen(id) { return None; }
                if layout.group_panels(id).ok()? != g.panels.as_slice() { return None; }
                (id, g.panels.as_slice())
            }
            ComponentKey::Drawer(id) => {
                if (!matches!(id, crate::hit::DrawerId::QuickMenu) && ctx.layout().zen_hidden)
                    || s.drawer_transitions.contains_key(&id)
                {
                    return None;
                }
                let old = crate::drawers::find_drawer(presented, id)?.tabs.as_ref()?;
                let new = crate::drawers::find_drawer(live, id)?.tabs.as_ref()?;
                if old.group != new.group || old.panels != new.panels { return None; }
                (old.group, old.panels.as_slice())
            }
            _ => return None,
        };
        let idx_panel = panels.iter().copied().enumerate().find(|(_, panel)| panel_tab_node_id(group, *panel) == req.target_node)?;
        let (idx, panel) = idx_panel;
        if owner != ComponentKey::Drawer(crate::hit::DrawerId::QuickMenu)
            && live.layout.workspace.layout.panel_group(panel) != Some(group)
        {
            return None;
        }
        (group, idx, panel)
    };
    let select = if owner == ComponentKey::Drawer(crate::hit::DrawerId::QuickMenu) {
        UiAction::QuickMenu {
            action: layer_ui::QuickMenuAction::SelectTab {
                menu: layer_ui::quick_menu_id_from_tab_group(group).unwrap_or(group),
                panel,
                top_left: None,
            },
        }
    } else {
        UiAction::SelectPanelTab { group, panel }
    };
    let mut update = match req.action {
        Action::Click => action_update(select),
        Action::ScrollIntoView => Update::consumed(),
        _ => return None,
    };
    let layout = ctx.layout_arc();
    if ctx.state_mut().workspace.tabs.reveal_tab(&layout.tabs, group, idx)? { update = update.with_rebuild(); }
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
            if snap.color_menu_context.map(|live| live.edit) != Some(context) || !crate::panels::color::hdr_paint(snap) || colors.transparent() {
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
        B::PanelButton(hit) => {
            let menu = ctx.parts().with_panel(hit, |_, part| matches!(part, crate::panels::PanelPart::Menu { .. })).unwrap_or(false);
            match req.action {
                Action::Click => ctx.activate_panel_hit(hit),
                Action::Expand if menu => ctx.activate_panel_hit(hit),
                Action::ShowContextMenu if !menu => ctx.show_context_hit(hit, req.target_node),
                Action::CustomAction => {
                    let Some(ActionData::CustomAction(action_id)) = req.data else { return None };
                    let delta = match action_id {
                        crate::panels::tool_settings::BAR_A11Y_MOVE_UP => -1,
                        crate::panels::tool_settings::BAR_A11Y_MOVE_DOWN => 1,
                        _ => return None,
                    };
                    let id = ctx.parts().with_panel(hit, |_, part| match part {
                        crate::panels::PanelPart::BarReorderGrip { id, .. } => Some(*id),
                        _ => None,
                    }).flatten()?;
                    let bar = ctx.snapshot()?.bar_view(layer_ui::CanvasBarSlot::Settings)?;
                    let action = crate::panels::tool_settings::step_bar_entry(bar, id, delta)?;
                    Some(action_update(action).with_focus(req.target_node))
                }
                _ => None,
            }
        },
        B::Layer { kind, document, layer_id } => {
            let Some(layer) = live_layer(ctx.state(), document, layer_id) else {
                return Some(Update::ignored());
            };
            let id = layer.id;
            let scope = |action: UiAction| match action {
                UiAction::Layer { .. } | UiAction::Selection { .. } => UiAction::layer_edit(layer_ui::LayerEditTarget::document(document), action),
                other => other,
            };
            let layer_act = |action| Some(action_update(scope(UiAction::Layer { action })));
            match (kind, req.action) {
                (K::Row, Action::Click) => layer_act(LayerAction::SelectRow { id, extend: false, toggle: false }),
                (K::Control(control), Action::Click) => control.action(layer).map(|a| action_update(scope(a))),
                (K::Row | K::Control(layer_ui::LayerRowControl::Content | layer_ui::LayerRowControl::Mask), Action::ShowContextMenu) => {
                    let key = if kind == K::Control(layer_ui::LayerRowControl::Mask) {
                        crate::panels::PanelPartKey::Action(crate::panels::layers::mask_action_key(document, id))
                    } else { crate::panels::PanelPartKey::LayerRow { document, layer: id } };
                    let hit = ctx.parts().panel_hit(mount, &key)?;
                    ctx.show_context_hit(hit, req.target_node)
                }
                (K::Row, Action::ScrollIntoView) => {
                    let layout = ctx.layout();
                    let snap = layout.snapshot.as_ref()?;
                    let index = snap.document.layers.iter().position(|row| row.id == id)?;
                    let key = ctx.state().panels.scroll_key_for(mount)?;
                    let binding = *layout.scroll_bindings.get(&key)?;
                    let scale = match ctx.state().panels.slot_for(mount) {
                        Some(PanelSlot::Drawer(drawer_id)) => crate::drawers::find_drawer(snap, drawer_id)
                            .and_then(|d| d.tile_scale(&snap.layout.workspace.layout, ctx.state().last_viewport)),
                        _ => None,
                    };
                    let metrics = layer_ui_kit::CAPY_METRICS.for_drawer_opt(scale);
                    Some(ctx.state_mut().panels.layers_mut(mount)?.scroll.reveal(
                        index as f32 * metrics.layer_row_height, metrics.layer_row_height, binding,
                    ))
                }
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
        B::Numeric { hit, index, input } => {
            let part = ctx.parts().panel_for_mount(mount, hit)?;
            let (id, numeric, value) = part.numeric_value_at(index)?;
            let operation = if input {
                if req.action != Action::SetValue { return None; }
                let Some(ActionData::Value(text)) = req.data.as_ref() else { return Some(Update::ignored()); };
                NumericOperation::Expression { text: text.to_string() }
            } else {
                match SliderAction::from_request(req)? {
                    SliderAction::Set(value) => NumericOperation::Value { value },
                    SliderAction::Step(step) => NumericOperation::Step { steps: f64::from(step) },
                }
            };
            let snap = ctx.snapshot_arc();
            let s = ctx.state_mut();
            let live = s.panels.optimistic_slider(id).unwrap_or(value);
            match numeric.resolve(f64::from(live), operation) {
                Ok(next) => {
                    let seq = s.next_action_seq();
                    Some(s.panels.set_direct_slider_value_for(mount, snap.as_deref(), id, next.value as f32, seq))
                }
                Err(_) if input => Some(Update::ignored()),
                Err(_) => None,
            }
        }
        _ => None,
    }
}

fn live_layer(
    s: &HostState, document: u64, layer_id: u64,
) -> Option<&layer_ui::LayerState> {
    let snap = s.snapshot.as_deref()?;
    (snap.document.document_file.epoch == document)
        .then(|| snap.document.layers.iter().find(|l| l.id == layer_id)).flatten()
}
