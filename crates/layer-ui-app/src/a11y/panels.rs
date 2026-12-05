use accesskit::{Action, ActionData, ActionRequest, NodeId};
use ctk::a11y::{FocusPriority, TreeBuilder, keyed_node, parse_scaled_number, resolve_slider_action};
use ctk::Update;
use layer_ui::{
    ContactPhase, CustomizationAction, DrawerAnchor, LayerAction, NumericOperation, Panel,
    UiAction, UiSnapshot,
};
use layer_ui_kit::CAPY_METRICS;

use crate::{
    SliderId, drawers::resolve_drawer_placement, hit::{ComponentKey, DrawerId, PanelSlot},
    host::{CapyCtx, CapyEventCtx, HostState}, panel_ctx::resolve_slider_position, workspace::WorkspacePart,
    panels::AppIntent, popup::active_document_id_str, targets::{A11yBinding, LayerA11yKind},
};
use super::{
    COLUMN_DRAWER_BASE, LAYER_RENAME_NODE_ID, LAYER_RENAME_RUN_NODE_ID, PANEL_GROUP_BASE,
    TOOL_DRAWER_NODE_ID, action_update, column_icon_node_id, layer_row_node_id, panel_tab_node_id,
};

pub(crate) fn emit_group(id: u32, ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>) {
    let s = ctx.state();
    let Some(g) = s.resolved.as_ref().and_then(|r| r.groups.iter().find(|g| g.id == id)) else { return };
    let (gid, slot) = (NodeId(PANEL_GROUP_BASE + u64::from(g.id)), PanelSlot::Group(g.id));
    if let Some(snap) = s.snapshot.as_deref() && tree.contains(gid) {
        tree.emit_keyed(ComponentKey::Panel(slot, g.active), |t| emit_panel_content(ctx, t, snap, slot, g.active));
    }
}
pub(crate) fn action_group(id: u32, ctx: &mut CapyEventCtx<'_>, req: &ActionRequest) -> Option<Update<AppIntent>> {
    if req.action != Action::Click { return None; }
    let g = ctx.state().resolved.as_ref()?.groups.iter().find(|g| g.id == id)?;
    let panel = g.panels.iter().copied().find(|&p| panel_tab_node_id(g.id, p) == req.target_node)?;
    Some(action_update(UiAction::SelectPanelTab { group: g.id, panel }))
}
pub(crate) fn action_collapsed_column(
    col_id: u32, ctx: &mut CapyEventCtx<'_>, req: &ActionRequest,
) -> Option<Update<AppIntent>> {
    if req.action != Action::Click { return None; }
    let state = ctx.state();
    let (group, panel) = state.hits.iter().find_map(|(_, hit)| match state.parts.workspace(*hit) {
        Some(WorkspacePart::CollapsedColumnIcon { column, group, panel })
            if column == col_id && column_icon_node_id(column, group, panel) == req.target_node => Some((group, panel)),
        _ => None,
    })?;
    Some(action_update(UiAction::Customize { action: CustomizationAction::ToggleColumnDrawer { group, panel } }))
}

pub(crate) fn emit_drawer(id: DrawerId, ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>) {
    let s = ctx.state();
    let Some(snap) = s.snapshot.as_deref() else { return };
    let found = snap.customization.drawer.as_ref()
        .filter(|d| DrawerId::from_anchor(d.anchor) == id).map(|d| (d, TOOL_DRAWER_NODE_ID))
        .or_else(|| snap.customization.column_drawers.iter().find_map(|d| match d.anchor {
            DrawerAnchor::Column { group, .. } if DrawerId::from_anchor(d.anchor) == id => {
                Some((d, NodeId(COLUMN_DRAWER_BASE + u64::from(group))))
            }
            _ => None,
        }));
    let Some((drawer, did)) = found else { return };
    if resolve_drawer_placement(drawer, &snap.layout.workspace.layout, s.last_viewport, &CAPY_METRICS).is_none()
        || !tree.contains(did)
    { return; }
    let slot = PanelSlot::Drawer(id);
    for &panel in drawer.columns.iter().flatten() {
        tree.emit_keyed(ComponentKey::Panel(slot, panel), |t| emit_panel_content(ctx, t, snap, slot, panel));
    }
}

fn emit_panel_content(
    ctx: &CapyCtx<'_>, tree: &mut TreeBuilder<ComponentKey>, snap: &UiSnapshot,
    slot: PanelSlot, panel: Panel,
) {
    let s = ctx.state();
    tree.emit_deferred(&ComponentKey::Panel(slot, panel));
    if panel == Panel::Layers
        && let Some(mount) = s.panels.mount_for(slot, panel)
        && let Some((lid, editor)) = s.panels.inline_rename_for(mount)
        && snap.document.layers.iter().any(|l| l.id == lid)
    {
        let doc = active_document_id_str(snap);
        let row_node = layer_row_node_id(mount, doc, lid);
        let scope = |base: NodeId| if s.panels.is_primary(mount) { base } else { keyed_node(base.0, mount) };
        let (rename_node, run_node) = (scope(LAYER_RENAME_NODE_ID), scope(LAYER_RENAME_RUN_NODE_ID));
        let (input, run) = editor.accessibility(format!("layer-{lid}-rename"), "Rename layer", run_node);
        tree.push_node(run_node, run);
        tree.push_child(row_node, rename_node, input);
        tree.request_focus(FocusPriority::INLINE_EDIT, rename_node);
    }
}

pub(crate) fn action_panel(
    slot: PanelSlot, panel: Panel, ctx: &mut CapyEventCtx<'_>, req: &ActionRequest,
) -> Option<Update<AppIntent>> {
    use {A11yBinding as B, LayerA11yKind as K};
    let mount = ctx.state().panels.mount_for(slot, panel)?;
    let binding = ctx.state().a11y_bindings.get(mount, req.target_node)?;
    match binding {
        B::PanelButton(hit) if req.action == Action::Click => ctx.activate_panel_hit(hit),
        B::ContextMenu(hit) if matches!(req.action, Action::Click | Action::Expand) => ctx.activate_panel_hit(hit),
        B::Action(act) if req.action == Action::Click => Some(action_update(act)),
        B::ToolbarTile { panel, tile_id } if req.action == Action::Click => {
            Some(action_update(UiAction::ActivateTile { panel, tile: tile_id }))
        }
        B::LayerBlend { layer_id, anchor, document_id } if req.action == Action::Click => {
            let Some(snap) = ctx.state().snapshot.as_deref() else { return Some(Update::ignored()) };
            let tools = &snap.document.layer_tools;
            let live = active_document_id_str(snap) == document_id.as_deref()
                && tools.controls.blend
                && tools.blend_menu.is_some()
                && tools.editing_layer.as_ref().is_some_and(|l| l.id == layer_id)
                && ctx.state().hits.iter().any(|(_, h)| matches!(
                    ctx.state().parts.panel_for_mount(mount, *h),
                    Some(crate::panels::PanelPart::LayerBlendButton {
                        document_id: part_doc, layer_id: lid, ..
                    }) if lid == layer_id && part_doc.as_deref() == document_id.as_deref()
                ));
            if !live {
                return Some(Update::ignored());
            }
            Some(Update::intent(AppIntent::OpenLayerBlendMenu {
                document_id,
                layer_id,
                anchor,
                opener: Some((mount, Some(req.target_node))),
            }).with_focus(req.target_node))
        }
        B::Layer { kind, document_id, layer_id } => {
            let Some(layer) = live_layer(ctx.state(), document_id.as_deref(), layer_id) else {
                return Some(Update::ignored());
            };
            let (id, visible) = (layer.id, layer.visible);
            let layer_act = |action| Some(action_update(UiAction::Layer { action }));
            match (kind, req.action) {
                (K::Row | K::Name, Action::Click) => layer_act(LayerAction::Select { id, mask: false }),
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
                        .or_else(|| parse_scaled_number(text, numeric.scale, numeric.min as f32, numeric.max as f32))
                }
                _ => None,
            };
            Some(parsed.map_or_else(Update::ignored, |next| apply_slider_a11y_value(s, &id, next)))
        }
        B::Slider { id, numeric, value } => {
            let s = ctx.state_mut();
            let live = s.panels.optimistic_slider(&id).unwrap_or(value);
            let next = resolve_slider_action(
                req, live, numeric.min as f32, numeric.max as f32, |f| resolve_slider_position(&numeric, live, f),
            );
            Some(next.map_or_else(Update::ignored, |v| apply_slider_a11y_value(s, &id, v)))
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
                m, AppIntent::Ui(UiAction::Effect { action: layer_ui::EffectAction::Gesture { .. } })
            ));
            upd.push_intent(AppIntent::Ui(UiAction::SetLayerOpacity { id: Some(*id), opacity: value }));
        }
        SliderId::ToolSetting(name) => {
            upd.retain_intents(|m| !matches!(m, AppIntent::Ui(UiAction::ToolSettingContact { .. })));
            upd.push_intent(AppIntent::Ui(UiAction::SetToolSetting { id: (*name).into(), value }));
        }
        _ => {}
    }
    upd.consumed = true;
    upd
}
