use accesskit::{Action, ActionData, ActionRequest, NodeId};
use ctk::{ImeEvent, KeyPress, LocalHit, PartTable, PointerEvent, SearchListEvent, TextField, Update};
use layer_ui::{BrushLibraryAction, SetListKey, SetListView, UiAction, UiSnapshot};
use layer_ui_kit::CAPY_METRICS;
use layer_ui_kit::components::form::{FormPart, FormTarget};
use layer_ui_kit::components::set_list::{SetListPart, SetListPopover};

use crate::property_nodes::PropertyTarget;
use crate::a11y;
use crate::dialogs::DialogItem;
use crate::hit::ComponentKey;
use crate::host::{CapyCtx, CapyEventCtx};
use crate::overlays::OverlayPart;
use crate::panels::AppIntent;
use crate::retained::CapyPaintCtx;
use crate::scene::BuildInputs;

type List = ctk::SearchList<SetListKey>;

pub(crate) fn field(list: &List, node: NodeId) -> Option<&TextField> {
    Some(list.search().field()).filter(|field| field.is_open() && node == search_node())
}

pub(crate) fn field_mut(list: &mut List, node: NodeId) -> Option<&mut TextField> {
    Some(list.search_mut().field_mut()).filter(|field| field.is_open() && node == search_node())
}

pub(crate) fn sync(list: &mut List, next: &UiSnapshot, pointer: Option<[f32; 2]>) -> Option<bool> {
    let view = view(Some(next));
    let rows = view.map(SetListView::choices).unwrap_or_default();
    list.sync(view.map(|view| view.query.as_str()), &rows, view.and_then(SetListView::start), pointer, CAPY_METRICS.typography.body.size)
}

pub(crate) fn hover(
    state: &mut crate::host::HostState, parts: &crate::targets::ScenePartTables, hovered: Option<LocalHit>, pos: Option<[f32; 2]>,
) -> bool {
    if !state.set_list.is_open() { return false; }
    let Some(view) = view(state.snapshot.as_deref()) else { return false };
    let over = hovered
        .and_then(|hit| parts.with_overlay(hit, part_of).flatten())
        .and_then(|part| if let SetListPart::Row(key) = part { Some(key) } else { None });
    state.set_list.hover(pos, over, &view.choices())
}

fn view(snap: Option<&UiSnapshot>) -> Option<&SetListView> { snap?.brush.set_list.as_deref() }

fn overlay(part: SetListPart) -> OverlayPart {
    let target = if part == SetListPart::Search { FormTarget::Field } else { FormTarget::Activate };
    match part {
        SetListPart::Results => OverlayPart::DialogBody(crate::panel_ctx::scroll_keys::OverlayScroll::SetList.key()),
        part => OverlayPart::Form(FormPart { item: DialogItem::SetList(part), target }),
    }
}

fn part_node(part: SetListPart) -> NodeId {
    overlay(part).node().unwrap_or_else(|| ctk::a11y::keyed_node(part_node(SetListPart::Surface).0, part))
}

pub(crate) fn search_node() -> NodeId { part_node(SetListPart::Search) }

fn part_of(part: &OverlayPart) -> Option<SetListPart> {
    if let OverlayPart::Form(FormPart { item: DialogItem::SetList(part), .. }) = part { Some(*part) } else { None }
}

pub(crate) fn surface_entry(list: &List, snap: &UiSnapshot) -> Option<ctk_scene::SurfaceEntry> {
    view(Some(snap)).and_then(|_| list.surface_entry())
}

pub(crate) fn visible(ctx: &CapyCtx<'_>) -> bool { ctx.state().set_list.is_open() && view(ctx.frame().snapshot).is_some() }

pub(crate) fn build(inputs: &mut BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>) {
    let Some(mount) = out.mount_id(&ComponentKey::SetList) else { return };
    let Some(view) = inputs.read_shared(|ctx| ctx.frame().snapshot?.brush.set_list.clone()) else { return };
    let (theme, viewport) = inputs.read(|ctx| (ctx.frame().theme, ctx.frame().usable_viewport));
    let scrollbars = inputs.read(|ctx| ctx.frame().scrollbars.clone());
    let _shown = inputs.read(|ctx| (ctx.state().set_list.revision(), ctx.state().set_list.cursor()));
    let state = inputs.current_frame().state();
    let Some(entry) = inputs.read(|ctx| surface_entry(&ctx.state().set_list, ctx.frame().snapshot?)) else { return };
    let mut parts = PartTable::new();
    let scope = out.begin_overlay();
    let cut = SetListPopover {
        view: &view, list: &state.set_list, entry, viewport, transform: state.allocator.id_for(PropertyTarget::Surface(part_node(SetListPart::Surface))),
        owner: ComponentKey::SetList, parent: a11y::WORKSPACE_CONTAINER_NODE_ID, pool: &state.allocator,
        scroll_key: PropertyTarget::Scroll(state.set_list.search().results().key()), scrollbars: &scrollbars,
    }.paint(out, &theme, |part| {
        let bound = overlay(part);
        (parts.register_hit(mount, bound.part_key(), bound), part_node(part))
    });
    for row in cut { parts.declare_tip(&overlay(SetListPart::Row(row.key)).part_key(), &*row.label); }
    out.end_overlay(scope);
    inputs.publish((mount, parts), |ctx, (mount, parts)| ctx.state().parts_builder.publish(mount, crate::targets::MountedParts::Overlay(parts)));
}

fn library(action: BrushLibraryAction) -> Update<AppIntent> { Update::intent(AppIntent::from(UiAction::BrushLibrary { action })) }

fn pick(view: &SetListView, key: SetListKey) -> Update<AppIntent> {
    view.rows.iter().find(|row| row.key == key && row.enabled).and_then(|row| row.action.clone())
        .map_or_else(Update::consumed, |action| Update::intent(AppIntent::from(action)))
}

fn act(ctx: &mut CapyEventCtx<'_>, step: impl FnOnce(&mut List, &[SetListKey]) -> Update<SearchListEvent<SetListKey>>) -> Update<AppIntent> {
    let Some(snapshot) = ctx.state().snapshot.clone() else { return Update::ignored() };
    let Some(view) = view(Some(&snapshot)) else { return Update::ignored() };
    let typing = ctx.focused() == Some(search_node());
    step(&mut ctx.state_mut().set_list, &view.choices()).flat_map(|event| match event {
        SearchListEvent::Query(query) if typing => library(BrushLibraryAction::SearchSetList { query }),
        SearchListEvent::Query(query) => library(BrushLibraryAction::SearchSetList { query }).with_focus(search_node()),
        SearchListEvent::Close => library(BrushLibraryAction::CloseSetList),
        SearchListEvent::Pick(key) => pick(view, key),
    })
}

pub(crate) fn pointer(ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, ev: &PointerEvent) -> Update<AppIntent> {
    let part = hit.and_then(|hit| ctx.parts().with_overlay(hit, part_of).flatten());
    let over = if let Some(SetListPart::Row(key)) = part { Some(key) } else { None };
    act(ctx, |list, rows| list.pointer(ev, part == Some(SetListPart::Search), over.filter(|key| rows.contains(key))))
}

pub(crate) fn key(ctx: &mut CapyEventCtx<'_>, key: &KeyPress) -> Update<AppIntent> {
    act(ctx, |list, rows| list.key(key, rows))
}

pub(crate) fn ime(ctx: &mut CapyEventCtx<'_>, ime: &ImeEvent) -> Update<AppIntent> { act(ctx, |list, rows| list.ime(ime, rows)) }

pub(crate) fn focus_lost(ctx: &mut CapyEventCtx<'_>, node: NodeId) -> Update<AppIntent> {
    let _ = ctx.state_mut().set_list.search_mut().field_mut().blur(node);
    Update::ignored()
}

fn click(ctx: &CapyEventCtx<'_>, node: NodeId) -> Option<Update<AppIntent>> {
    let view = view(ctx.snapshot())?;
    view.rows.iter().find(|row| part_node(SetListPart::Row(row.key)) == node).map(|row| pick(view, row.key))
}

pub(crate) fn accessibility_action(ctx: &mut CapyEventCtx<'_>, req: &ActionRequest) -> Option<Update<AppIntent>> {
    match (req.action, req.data.as_ref()) {
        (Action::Click, _) => click(ctx, req.target_node),
        (Action::Focus, _) => {
            let (key, rows) = {
                let view = view(ctx.snapshot())?;
                let key = view.rows.iter().find(|row| part_node(SetListPart::Row(row.key)) == req.target_node)?.key;
                (key, view.choices())
            };
            let moved = ctx.state_mut().set_list.focus(key, &rows);
            Some(if moved { Update::consumed().with_rebuild() } else { Update::consumed() })
        }
        (Action::SetValue, Some(ActionData::Value(query))) if req.target_node == search_node() => {
            let _ = ctx.state_mut().set_list.search_mut().field_mut().set_text(query);
            Some(library(BrushLibraryAction::SearchSetList { query: query.to_string() }))
        }
        _ => None,
    }
}
