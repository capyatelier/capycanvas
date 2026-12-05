use std::sync::Arc;
use accesskit::NodeId;
use ctk::{
    Components, Interaction, KeyPress, LocalHit, MenuKeyOutcome, ModalKeyAction, MountId,
    PointerEvent, PointerPhase, SearchKeyAction, Update, classify_modal_key,
    button_pointer_update, close_menu_popup, hash_key, open_menu_popup,
};
use ctk_scene::Rect;
use layer_ui::{ApplicationMenu, Bounds, CanvasBarContext, CanvasBarMenuId, CloseDecision, CommandSearchAction, ContextMenu,
    NoticePlacement, UiAction, pending_close_confirm};
use layer_ui_kit::components::header::{CanvasBarTarget, overlays::{CanvasOverlayView, DialogView, mount_canvas_overlay, mount_dialogs}};
use layer_ui_kit::components::surface::GlassState;
use crate::{
    a11y, glass::GlassSurfaceId, hit::ComponentKey,
    host::{CapyCtx, CapyEventCtx, HostState, empty_event_ctx},
    panels::{AppIntent, PanelPart, SessionCommand}, popup::{AppPopupKey, active_document_id_str, menu_sections},
    retained::CapyPaintCtx,
    scene::CapyComponent,
};

pub(crate) const NOTICE_TIMEOUT_NS: u64 = 4_000_000_000;
pub type OverlayPart = layer_ui_kit::components::header::overlays::OverlayPart<UiAction>;

pub(crate) fn canvas_overlay_visible(ctx: &CapyCtx<'_>) -> bool {
    ctx.frame().snapshot.is_some_and(|s| {
        s.canvas_bar.is_some() || s.host.host_error.is_some() || s.host.notice.is_some()
    })
}
fn open_canvas_menu(state: &HostState) -> Option<CanvasBarMenuId> {
    match state.popups.open_menu_key()? {
        AppPopupKey::CanvasBarMenu { id, .. } => Some(*id),
        _ => None,
    }
}

pub(crate) fn build_canvas_overlay(inputs: &mut crate::scene::BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>) {
    let Some(loc) = inputs.read_shared(|ctx| ctx.frame().snapshot.map(|s| s.settings.localization.clone())) else { return };
    let loc = loc.as_ref();
    let theme = &inputs.read(|ctx| ctx.frame().theme);
    let Some(mount) = out.mount_id(&ComponentKey::Canvas) else { return };
    let (mode, bd) = inputs.read(|ctx| ctx.state().glass.surface_state(GlassSurfaceId::HeaderBar(u32::MAX - 1), false));
    let glass = GlassState::new(mode, bd);

    let published = inputs.read(|ctx| ctx.frame().snapshot.map(|s| s.canvas_bar.clone()));
    let bar = published.as_deref().and_then(Option::as_ref);
    let presentation = inputs.read(|ctx| ctx.frame().snapshot.and_then(|s| s.workspace_update.canvas_bar));
    let context = bar.map(|b| b.context);
    let has_more = inputs.read(move |ctx| context.is_some_and(|context| ctx.frame().snapshot.is_some_and(|s| s.canvas_bar_menu(context, CanvasBarMenuId::More).is_some())));
    let open_menu = inputs.read(|ctx| open_canvas_menu(ctx.state()));
    let base_notice = inputs.read(|ctx| {
        let f = ctx.frame();
        f.resolved.map(|r| r.notice).unwrap_or_else(|| NoticePlacement::resolve(f.viewport,
            Bounds { x: 0., y: 0., width: f.viewport[0], height: f.viewport[1] }, Bounds::default()))
    });
    let notice = inputs.read_ref(|ctx| ctx.frame().snapshot?.host.notice.as_ref());
    let error = inputs.read_ref(|ctx| ctx.frame().snapshot?.host.host_error.as_ref());
    let view = CanvasOverlayView { theme, loc, glass, notice: notice.as_ref(), error: error.as_deref(), placement: base_notice,
        bar, presentation, has_more, open_menu };
    let parts = mount_canvas_overlay(out, ComponentKey::Canvas, mount, view, canvas_bar_part);
    inputs.publish((mount, parts), |ctx, (mount, parts)| ctx.state().parts_builder.put_canvas(mount, parts));
}

fn canvas_bar_part(context: CanvasBarContext, target: CanvasBarTarget<'_>, enabled: bool) -> OverlayPart {
    use std::mem::discriminant;
    let key = match target {
        CanvasBarTarget::Command(id) => hash_key((0u8, discriminant(&id))),
        CanvasBarTarget::Segment { group, choice: layer_ui::ToolSetItem { action: UiAction::Invoke { command }, .. }, .. } => hash_key((1u8, group, discriminant(command))),
        CanvasBarTarget::Segment { group, index, .. } => hash_key((2u8, group, index)),
        CanvasBarTarget::Menu(id) => hash_key((3u8, id)),
    };
    let key = hash_key((context.generation, key));
    match target {
        CanvasBarTarget::Menu(id) => OverlayPart::CanvasBarMenu { key, context, id, enabled },
        CanvasBarTarget::Command(command) => OverlayPart::CanvasBarAction { key, context, action: UiAction::Invoke { command }, enabled },
        CanvasBarTarget::Segment { choice, .. } => OverlayPart::CanvasBarAction { key, context, action: choice.action.clone(), enabled },
    }
}

pub(crate) fn handle_canvas_pointer(
    ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, ev: &PointerEvent, interaction: Interaction,
) -> Update<AppIntent> {
    let state = ctx.state();
    let down = ev.phase == PointerPhase::Down;
    hit.and_then(|hit| ctx.parts().with_overlay(hit, |part| {
        if down && matches!(part, OverlayPart::CanvasBarAction { enabled: false, .. }
            | OverlayPart::CanvasBarMenu { enabled: false, .. } | OverlayPart::NoticeAction { enabled: false, .. }) {
            return Update::consumed();
        }
        button_pointer_update(ev.phase, interaction.is_hovered(), || {
            canvas_part_intent(state, ctx.hits(), part, hit).map_or_else(Update::consumed, Update::intent)
        })
    })).unwrap_or_else(|| if down { Update::ignored() } else { Update::ignored().with_release() })
}

pub(crate) fn canvas_part_intent(state: &HostState, hits: &crate::hit::SceneHits, part: &OverlayPart, hit: LocalHit) -> Option<AppIntent> {
    let snap = state.snapshot.as_deref()?;
    match part {
        OverlayPart::CanvasBarAction { context, action, enabled: true, .. }
            if snap.canvas_bar_action(*context, action).is_some_and(|state| state.enabled) => {
            Some(AppIntent::from(UiAction::CanvasBarEdit { context: *context, action: Box::new(action.clone()) }))
        }
        OverlayPart::CanvasBarMenu { context, id, enabled: true, .. } => {
            let model = snap.canvas_bar_menu(*context, *id)?;
            let rect = hits.iter().find_map(|(rect, h)| (*h == hit).then_some(*rect))?;
            Some(AppIntent::OpenContextMenu {
                key: AppPopupKey::CanvasBarMenu { context: *context, id: *id }, model: model.clone(), anchor: rect,
                opener: Some((hit.mount, part.node())),
            })
        }
        OverlayPart::NoticeAction { notice_id, action_id, enabled: true } if snap.host.notice.as_ref()
            .is_some_and(|n| n.id == *notice_id && n.actions.iter().any(|a| a.id == *action_id && a.enabled)) =>
            Some(AppIntent::from(UiAction::Notice { id: *notice_id, accept: true, action: Some(*action_id) })),
        OverlayPart::RestartCanvas if snap.host.host_error.is_some() => Some(AppIntent::Session(SessionCommand::RestartCanvas)),
        _ => None,
    }
}

pub(crate) fn popups_overlay_visible(ctx: &CapyCtx<'_>) -> bool {
    ctx.state().workspace_close_recovery_open || ctx.frame().snapshot.is_some_and(|s| {
        s.command_search.is_some() || pending_close_confirm(&s.host.requests).is_some()
    })
}
pub(crate) fn build_popups_overlay(inputs: &mut crate::scene::BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>) {
    let Some(loc) = inputs.read_shared(|ctx| ctx.frame().snapshot.map(|s| s.settings.localization.clone())) else { return };
    let loc = loc.as_ref();
    let theme = &inputs.read(|ctx| ctx.frame().theme);
    let viewport = inputs.read(|ctx| ctx.frame().viewport);
    let wa = inputs.read(|ctx| {
        let f = ctx.frame();
        f.resolved.map_or(Bounds { x: 0., y: 0., width: f.viewport[0], height: f.viewport[1] }, |r| r.work_area)
    });
    let Some(mount) = out.mount_id(&ComponentKey::Popups) else { return };
    let search = inputs.read_shared(|ctx| ctx.frame().snapshot.map(|s| s.command_search.clone()));
    let pending = inputs.read(|ctx| pending_close_confirm(&ctx.frame().snapshot?.host.requests).map(|(id, heading)| (id, heading.to_owned())));
    let recovery = inputs.read(|ctx| ctx.state().workspace_close_recovery_open);
    let active_editor = search.as_deref().and_then(Option::as_ref)
        .and_then(|search| inputs.current_frame().state().command_search.editor().map(|editor| (search, editor)));
    let view = DialogView { area: wa, viewport, search: active_editor, pending, recovery };
    let parts = mount_dialogs(out, ComponentKey::Popups, mount, loc, theme, view);
    inputs.publish((mount, parts), |ctx, (mount, parts)| ctx.state().parts_builder.put_popups(mount, parts));
}

pub(crate) fn handle_popups_pointer(
    ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, ev: &PointerEvent,
) -> Update<AppIntent> {
    if ev.phase != PointerPhase::Down { return Update::ignored(); }
    let mut update = hit.and_then(|h| ctx.parts().with_overlay(h, |p| popup_part_update(ctx.state(), p))).unwrap_or_else(Update::ignored);
    let state = ctx.state_mut();
    if update.last_focus() == Some(a11y::COMMAND_SEARCH_NODE_ID)
        && let Some(rect) = crate::targets::target_rect(state, crate::TargetQuery::CommandSearch)
    {
        let (style, scale) = (state.search_input_style(), state.last_scale);
        if let Some(editor) = state.command_search.editor_mut() {
            editor.set_box_rect(rect, scale);
            editor.move_to_point(ev.pos, style.pad_x);
            update.ime_changed = true;
        }
    }
    update
}

enum ModalActivation<'a> { Part(&'a OverlayPart), Key(Option<ModalKeyAction>) }

fn close_prompt_update(state: &HostState, input: ModalActivation<'_>) -> Option<Update<AppIntent>> {
    use ModalActivation::{Key, Part};
    use OverlayPart as P;
    let command = if state.workspace_close_recovery_open {
        match input {
            Part(P::WorkspaceCloseRecoveryBackdrop) | Key(Some(_)) => Some(SessionCommand::WorkspaceCloseRecovery(false)),
            Part(P::WorkspaceCloseRecoveryAction { discard }) => Some(SessionCommand::WorkspaceCloseRecovery(*discard)),
            _ => None,
        }
    } else {
        let (id, _) = state.pending_close_confirm()?;
        let decision = match input {
            Part(P::CloseConfirmBackdrop) | Key(Some(ModalKeyAction::Cancel)) => Some(CloseDecision::Cancel),
            Part(P::CloseConfirmAction { id: painted, decision }) if *painted == id => Some(*decision),
            Key(Some(ModalKeyAction::Confirm)) => Some(CloseDecision::Save),
            _ => None,
        };
        decision.map(|decision| SessionCommand::CloseConfirm(id, decision))
    };
    Some(command.map_or_else(Update::consumed, |command| Update::intent(AppIntent::Session(command))))
}

fn popup_part_update(state: &HostState, part: &OverlayPart) -> Update<AppIntent> {
    use OverlayPart as P;
    if let Some(update) = close_prompt_update(state, ModalActivation::Part(part)) { return update; }
    let Some(search) = state.snapshot.as_deref().and_then(|s| s.command_search.as_ref().as_ref()) else { return Update::ignored() };
    match part {
        P::CommandSearchBackdrop | P::CommandSearchClose => Update::intent(AppIntent::from(UiAction::CommandSearch { action: CommandSearchAction::Close })),
        P::CommandSearchInput => Update::consumed().with_focus(a11y::COMMAND_SEARCH_NODE_ID),
        P::CommandSearchResult(id) if search.results.iter().any(|r| &r.id == id && r.enabled) => {
            let value = search.parameter.as_ref().map(|_| state.command_search.committed_text());
            Update::intent(AppIntent::from(UiAction::CommandSearch { action: CommandSearchAction::Execute { id: id.clone(), value } }))
        }
        _ => Update::consumed(),
    }
}

pub(crate) fn overlay_click(ctx: &CapyEventCtx<'_>, node: NodeId) -> Option<Update<AppIntent>> {
    let state = ctx.state();
    ctx.hits().iter().find_map(|(_, hit)| ctx.parts().with_overlay(*hit, |part| (part.node() == Some(node)).then(|| {
        match part {
            OverlayPart::CanvasBarAction { .. } | OverlayPart::CanvasBarMenu { .. } | OverlayPart::NoticeAction { .. } | OverlayPart::RestartCanvas =>
                canvas_part_intent(state, ctx.hits(), part, *hit).map_or_else(Update::consumed, Update::intent),
            _ => popup_part_update(state, part),
        }
    })).flatten())
}

fn menu_style_for_state(state: &HostState, key: Option<&AppPopupKey>) -> ctk::MenuStyle {
    let attached = matches!(key, Some(AppPopupKey::Application(_) | AppPopupKey::LayerBlend { .. }
        | AppPopupKey::WorkspaceSwitcher | AppPopupKey::DrawingSelector
        | AppPopupKey::HeaderOverflow { .. } | AppPopupKey::CanvasBarMenu { .. }));
    state.resolved_theme(None).popup_menu_style(attached)
}

pub(crate) fn handle_popups_key(
    ctx: &mut CapyEventCtx<'_>, key: &KeyPress, now_ns: u64,
) -> Update<AppIntent> {
    let search_focused = ctx.focused() == Some(a11y::COMMAND_SEARCH_NODE_ID);
    let s = ctx.state_mut();
    if let Some(update) = close_prompt_update(s, ModalActivation::Key(classify_modal_key(key))) { return update; }
    if s.popups.top_menu().is_some() && !(search_focused && s.command_search.is_composing()) {
        let style = menu_style_for_state(s, s.popups.open_menu_key());
        let vp = s.popups.viewport();
        return match s.popups.handle_menu_key(key, &style, vp, now_ns) {
            MenuKeyOutcome::Moved(_) => {
                if s.popups.depth() == 1 && matches!(key.keysym, ctk::text_edit::KEYSYM_LEFT | ctk::text_edit::KEYSYM_RIGHT)
                    && let Some(AppPopupKey::Application(current)) = s.popups.open_menu_key()
                    && let Some(index) = ApplicationMenu::ALL.iter().position(|m| m == current)
                {
                    let menus = ApplicationMenu::ALL;
                    for step in 1..menus.len() {
                        let next = if key.keysym == ctk::text_edit::KEYSYM_RIGHT { index + step } else { index + menus.len() - step };
                        let menu = menus[next % menus.len()];
                        if let Some((anchor, hit)) = s.hits.iter().find(|(_, h)| matches!(s.parts.header(**h),
                            Some(crate::header::HeaderPart::MenuButton(m)) if m == menu)) {
                            let opener = Some((hit.mount, Some(crate::header::menu_node_id(menu))));
                            return Update::intent(AppIntent::OpenAppMenu { menu, anchor: *anchor, opener });
                        }
                    }
                }
                s.epochs.bump_popup();
                Update::consumed()
            }
            MenuKeyOutcome::OpenedSubmenu | MenuKeyOutcome::ClosedSubmenu | MenuKeyOutcome::ClosedAll => {
                s.epochs.bump_popup(); Update::consumed()
            }
            MenuKeyOutcome::Activated { action, .. } => {
                s.epochs.bump_popup();
                let mut upd = Update::consumed();
                if let Some(a) = action { upd.push_intent(AppIntent::from(a)); }
                upd
            }
            MenuKeyOutcome::Ignored => Update::consumed(),
        };
    }
    let allow_move = s.snapshot.as_deref().and_then(|snap| snap.command_search.as_ref().as_ref()).is_some_and(|search| search.parameter.is_none());
    let action = s.command_search.handle_key(key, allow_move);
    search_update(s, action)
}

pub(crate) fn search_update(state: &HostState, action: Option<SearchKeyAction>) -> Update<AppIntent> {
    let Some(action) = action else { return Update::ignored() };
    let query = || state.command_search.committed_text();
    let action = match action {
        SearchKeyAction::Back => CommandSearchAction::Back,
        SearchKeyAction::Commit => CommandSearchAction::Commit { text: query() },
        SearchKeyAction::Move(delta) => CommandSearchAction::Move { delta },
        SearchKeyAction::QueryEdited if state.snapshot.as_deref().is_some_and(|s| s.command_search.as_ref().as_ref().is_some_and(|v| v.parameter.is_none())) =>
            CommandSearchAction::Query { text: query() },
        SearchKeyAction::QueryEdited | SearchKeyAction::Editing => return Update::consumed().with_ime_changed(),
    };
    Update::intent(AppIntent::from(UiAction::CommandSearch { action })).with_ime_changed()
}

pub(crate) fn is_blend_opener_valid(
    state: &HostState, mounts: &ctk::MountRegistry<ComponentKey>, snap: &layer_ui::UiSnapshot,
    layer_id: u64, opener_mount: MountId, document_id: Option<&str>, check_hits: bool,
) -> bool {
    let tools = &snap.document.layer_tools;
    mounts.is_live(opener_mount)
        && active_document_id_str(snap) == document_id
        && tools.controls.blend && tools.blend_menu.is_some()
        && tools.editing_layer.as_ref().is_some_and(|l| l.id == layer_id)
        && (!check_hits || state.hits.iter().any(|(_, h)| matches!(
            state.parts.panel_for_mount(opener_mount, *h),
            Some(PanelPart::LayerBlendButton { document_id: part_doc, layer_id: lid, .. })
                if lid == layer_id && part_doc.as_deref() == document_id
        )))
}

pub(crate) fn is_active_menu_valid(
    state: &HostState, mounts: &ctk::MountRegistry<ComponentKey>, snap: &layer_ui::UiSnapshot,
    check_hits: bool,
) -> bool {
    use crate::header::HeaderPart as H;
    if state.popups.is_opener_stale(mounts) { return false; }
    let opener_live = |part: &dyn Fn(&H) -> bool| !check_hits || state.popups.opener().is_none() || state.find_header_rect(part).is_some();
    match state.popups.open_menu_key() {
        None => true,
        Some(AppPopupKey::Application(menu)) => !snap.layout.workspace.zen_mode &&
            opener_live(&|p: &H| matches!(p, H::MenuButton(m) if m == menu)),
        Some(AppPopupKey::WorkspaceSwitcher) => snap.workspace_switcher_menu.is_some() &&
            opener_live(&|p: &H| matches!(p, H::WorkspaceCompact)),
        Some(AppPopupKey::WorkspaceOptions) => snap.workspace_switcher_options.is_some() &&
            opener_live(&|p: &H| matches!(p, H::WorkspaceOptions)),
        Some(AppPopupKey::DrawingSelector) => snap.drawing_selector_menu.is_some() &&
            opener_live(&|p: &H| matches!(p, H::DrawingTabCompact { .. })),
        Some(AppPopupKey::HeaderOverflow { zone }) => opener_live(&|p: &H| matches!(p, H::Overflow { zone: z } if z == zone)),
        Some(AppPopupKey::ColorContext { context, .. }) => snap.color_menu_context.is_some_and(|live| live.edit == *context)
            && state.snapshot.as_deref().and_then(crate::popup::active_document_id_str) == crate::popup::active_document_id_str(snap),
        Some(AppPopupKey::PanelContext { panel, stamp, .. }) => crate::popup::panel_context_stamp(snap, *panel) == *stamp,
        Some(AppPopupKey::LayerContext { request, target }) => {
            state.snapshot.as_deref().and_then(crate::popup::active_document_id_str) == crate::popup::active_document_id_str(snap)
                && snap.document.document_file.epoch == target.document_epoch
                && snap.document.layer_tools.editing_layer.as_ref().is_some_and(|l| l.id == target.layer && l.mask_selected == target.mask)
                && snap.layer_context_receipt.as_ref().is_some_and(|r| r.request == *request && r.target == *target && r.document_revision == snap.document.document_file.revision)
        }
        Some(AppPopupKey::LayerBlend { document_id, layer_id, opener_mount }) => is_blend_opener_valid(
            state, mounts, snap, *layer_id, *opener_mount, document_id.as_deref(), check_hits,
        ),
        Some(AppPopupKey::CanvasBarMenu { context, id }) => {
            state.snapshot.as_deref().and_then(crate::popup::active_document_id_str) == crate::popup::active_document_id_str(snap)
                && snap.canvas_bar_menu(*context, *id).is_some()
                && (!check_hits || state.hits.iter().any(|(_, h)| state.parts.with_overlay(*h, |p| matches!(p,
                    OverlayPart::CanvasBarMenu { context: c, id: key, enabled: true, .. } if c == context && key == id)) == Some(true)))
        }
        Some(_) => true,
    }
}

pub(crate) fn refresh_active_menu(state: &mut HostState, previous: Option<&layer_ui::UiSnapshot>) -> bool {
    let (Some(snap), Some(key)) = (state.snapshot.as_deref(), state.popups.open_menu_key()) else { return false };
    let color;
    let model = if let AppPopupKey::ColorContext { target, .. } = key {
        if previous.is_some_and(|old| !snap.color_menu_changed(old)) { return false; }
        color = snap.color_panel_menu(*target);
        color.as_ref()
    } else {
        let current = key.published_model(snap);
        if current == previous.and_then(|old| key.published_model(old)) { return false; }
        current
    };
    let Some(model) = model else { return false };
    let sections = menu_sections(model, snap.settings.platform, &snap.settings.localization);
    let style = menu_style_for_state(state, Some(key));
    if state.popups.refresh_menu(sections, &style) {
        state.epochs.bump_popup();
        true
    } else { false }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn open_context_menu(
    components: &mut Components<CapyComponent>, state: &mut HostState, key: AppPopupKey,
    model: &ContextMenu, anchor: Rect, input_ns: u64, opener: Option<(MountId, Option<NodeId>)>,
    out: &mut ctk::WindowOutcome<AppIntent>,
) -> bool {
    let key = match (&key, opener.and_then(|(m, _)| components.mounts().key_of(m)), state.snapshot.as_deref()) {
        (AppPopupKey::ContextMenu(id), Some(ComponentKey::Panel(_, panel)), Some(snap)) =>
            AppPopupKey::PanelContext { key: *id, panel: *panel, stamp: crate::popup::panel_context_stamp(snap, *panel) },
        _ => key,
    };
    let Some(snap) = state.snapshot.as_deref() else { return false };
    let sections = menu_sections(model, snap.settings.platform, &snap.settings.localization);
    let style = menu_style_for_state(state, Some(&key));
    let pages = matches!(key, AppPopupKey::WorkspaceSwitcher | AppPopupKey::WorkspaceOptions);
    let opened = open_menu_popup(
        components, state, key, model.title.clone(), sections,
        anchor, &style, input_ns, opener, out, empty_event_ctx,
    );
    if opened { state.popups.prefer_submenu_pages(pages); }
    if out.glass_changed { state.shell.epochs.bump_glass(); }
    opened
}
pub(crate) fn open_app_menu_in(
    components: &mut Components<CapyComponent>, state: &mut HostState, menu: ApplicationMenu,
    anchor: Rect, input_ns: u64, opener: Option<(MountId, Option<NodeId>)>,
    out: &mut ctk::WindowOutcome<AppIntent>,
) -> bool {
    let Some(snap) = state.snapshot.clone() else { return false };
    let key = AppPopupKey::Application(menu);
    let Some(model) = key.published_model(&snap) else { return false };
    open_context_menu(components, state, key, model, anchor, input_ns, opener, out)
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn open_blend_menu_in(
    components: &mut Components<CapyComponent>, state: &mut HostState,
    document_id: Option<Arc<str>>, layer_id: u64,
    anchor: Rect, input_ns: u64, opener: Option<(MountId, Option<NodeId>)>,
    out: &mut ctk::WindowOutcome<AppIntent>,
) -> bool {
    let (Some(snap), Some((opener_mount, _))) = (state.snapshot.clone(), opener) else { return false };
    if !is_blend_opener_valid(
        state, components.mounts(), &snap, layer_id, opener_mount, document_id.as_deref(), true,
    ) {
        return false;
    }
    let key = AppPopupKey::LayerBlend {
        document_id: document_id.map(|d| d.to_string()),
        layer_id,
        opener_mount,
    };
    let Some(model) = key.published_model(&snap) else { return false };
    open_context_menu(components, state, key, model, anchor, input_ns, opener, out)
}
pub(crate) fn close_menu_in(
    components: &mut Components<CapyComponent>, state: &mut HostState, now_ns: u64,
    out: &mut ctk::WindowOutcome<AppIntent>,
) -> bool {
    let closed = close_menu_popup(components, state, now_ns, out, empty_event_ctx);
    if out.glass_changed { state.shell.epochs.bump_glass(); }
    closed
}

#[cfg(test)]
mod tests {
    use layer_ui::NoticeActionId;
    use super::*;
    use std::sync::Arc;
    use crate::host::{AppOutputOp, WorkspaceHost};
    use ctk::MouseButton;
    use ctk_scene::DrawCmd;
    use layer_ui::{
        CommandId, Notice, NoticeAction, Platform, Theme, UiSession,
    };

    use crate::tests::{DummyRenderer, snapshot_of, test_session_for_viewport};

    fn make_session() -> UiSession<DummyRenderer> { test_session_for_viewport(Platform::Gtk, [1400, 900]) }

    #[test]
    fn canvas_notice_actions_and_host_error_stack_independently_and_activate_on_release() {
        let mut session = make_session();
        let _ = session.dispatch(UiAction::Invoke { command: CommandId::TransformSelectionOutline });
        let mut snap = snapshot_of(&mut session);
        {
            let host_snap = Arc::make_mut(&mut snap.host);
            host_snap.host_error = Some("Graphics context lost".into());
            host_snap.notice = Some(Notice {
                id: 42,
                name: "Locked layer".into(),
                text: "Cannot paint on a locked layer.".into(),
                actions: vec![NoticeAction {
                    id: NoticeActionId::NewPaintLayer,
                    label: "New Paint Layer".into(),
                    enabled: true,
                    accent: true,
                    reason: None,
                }],
            });
        }
        let snap = Arc::new(snap);
        let mut host = WorkspaceHost::new();
        host.update_snapshot(Arc::clone(&snap), 0);
        let built = host.build_scene([1400.0, 900.0], 1.0, Some(true), 1_000);
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(
            c,
            DrawCmd::TextRun(run) if run.text.as_ref() == "Cannot paint on a locked layer."
        )));
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(
            c,
            DrawCmd::TextRun(run) if run.text.as_ref() == "Graphics context lost"
        )));
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(
            c,
            DrawCmd::TextRun(run) if run.text.as_ref() == "New Paint Layer"
        )));

        let tree = host.build_accessibility_tree();
        let find = |author: &str| tree.nodes.iter().find(|(_, n)| n.author_id() == Some(author)).map(|(_, n)| n.bounds().unwrap());
        let notice_b = find("canvas-notice").unwrap();
        let status_b = find("canvas-status").unwrap();
        let restart_b = find("restart-canvas").unwrap();
        let action_b = find("canvas-notice-action-0").unwrap();
        assert!(status_b.y1 <= notice_b.y0 + 1.0);
        assert!(restart_b.width() > 0.0);

        let pt = [(action_b.x0 + action_b.x1) as f32 * 0.5, (action_b.y0 + action_b.y1) as f32 * 0.5];
        let down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pt, [1400.0, 900.0], 2_000));
        assert!(down.ops.is_empty());
        let up_outside = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [5.0, 5.0], [1400.0, 900.0], 3_000));
        assert!(up_outside.ops.is_empty());

        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pt, [1400.0, 900.0], 4_000));
        let up_inside = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pt, [1400.0, 900.0], 5_000));
        assert!(up_inside.ops.iter().any(|op| matches!(
            op,
            AppOutputOp::Action(SessionCommand::Ui(UiAction::Notice { id: 42, accept: true, action: Some(NoticeActionId::NewPaintLayer) }))
        )));
    }

    #[test]
    fn notice_timeout_declines_only_the_same_published_notice_once() {
        let mut session = make_session();
        let mut snap = snapshot_of(&mut session);
        Arc::make_mut(&mut snap.host).notice = Some(Notice {
            id: 17, name: "Notice".into(), text: "Notice text".into(), actions: Vec::new(),
        });
        let mut host = WorkspaceHost::new();
        host.update_snapshot(Arc::new(snap.clone()), 0);
        let _ = host.build_scene([1400.0, 900.0], 1.0, Some(false), 1);
        Arc::make_mut(&mut snap.host).notice.as_mut().unwrap().text = "Updated text".into();
        host.update_snapshot(Arc::new(snap), NOTICE_TIMEOUT_NS / 2);
        let is_decline = |action: &UiAction| matches!(action, UiAction::Notice { id: 17, accept: false, action: None });
        assert!(!host.tick_timers(NOTICE_TIMEOUT_NS - 1).actions().iter().any(is_decline));
        assert!(host.tick_timers(NOTICE_TIMEOUT_NS).actions().iter().any(is_decline));
        assert!(!host.tick_timers(NOTICE_TIMEOUT_NS + 1).actions().iter().any(is_decline));
    }

    #[test]
    fn edit_menu_uses_native_section_geometry_and_centered_widget_anchor() {
        let mut session = make_session();
        let mut host = WorkspaceHost::new();
        host.update_snapshot(Arc::new(snapshot_of(&mut session)), 0);
        let _ = host.build_scene([1440.0, 900.0], 1.0, Some(true), 1_000);
        let anchor = Rect::new(96.0, 11.0, 40.0, 26.0);
        assert!(host.open_menu_popup(ApplicationMenu::Edit, anchor, 1_000));
        let popup = host.active_menu_popup().unwrap();
        assert_eq!(popup.items.len(), 18);
        assert_eq!(popup.separator_ys.len(), 4);
        assert_eq!(popup.items.iter().find(|row| row.label == "Copy").unwrap().shortcut.as_deref(), Some("Ctrl+C"));
        assert_eq!(popup.items.iter().find(|row| row.label == "Clear Selected Pixels").unwrap().shortcut.as_deref(), Some("Delete"));
        assert_eq!(popup.logical_size[1], 642);
        let placed = popup.placed_rect(Rect::new(0.0, 0.0, 1440.0, 900.0));
        assert_eq!(placed.y, anchor.max_y() + popup.placement_gap);
        assert_eq!(placed.x, (anchor.x + (anchor.width - placed.width) * 0.5).max(0.0));
    }

    #[test]
    fn menu_style_for_state_tracks_light_and_dark_theme_instead_of_dark_default() {
        let mut session = make_session();
        let mut dark_snap = snapshot_of(&mut session);
        {
            let s = Arc::make_mut(&mut dark_snap.settings);
            s.theme = Theme::Dark;
            s.palette = s.settings.palette(Theme::Dark, s.platform, None);
        }
        let mut light_snap = dark_snap.clone();
        {
            let s = Arc::make_mut(&mut light_snap.settings);
            s.theme = Theme::Light;
            s.palette = s.settings.palette(Theme::Light, s.platform, None);
        }
        let mut host = WorkspaceHost::new();
        host.update_snapshot(Arc::new(dark_snap), 0);
        let _ = host.build_scene([1200.0, 800.0], 1.0, Some(true), 1_000);
        assert!(host.open_menu_popup(ApplicationMenu::File, Rect::new(20.0, 40.0, 50.0, 26.0), 1_000));
        let dark_popup = host.active_menu_popup().unwrap().clone();
        let dark_scene = host.build_popup_scene(&dark_popup, Some(true), 1.0);

        host.update_snapshot(Arc::new(light_snap), 2_000);
        let _ = host.build_scene([1200.0, 800.0], 1.0, Some(false), 2_000);
        let light_scene = host.build_popup_scene(&dark_popup, Some(false), 1.0);

        let surface_fill = |scene: &ctk_scene::SceneTransaction| {
            scene.display_list.commands.iter().find_map(|c| match c {
                DrawCmd::QuadSdf { fill, .. } => Some(*fill),
                _ => None,
            })
        };
        assert_ne!(surface_fill(&dark_scene), surface_fill(&light_scene));
        assert!(light_scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::ShadowSdf { .. })));
    }

    const BAR_READY_NS: u64 = layer_ui::CANVAS_BAR_REAPPEAR_MS as u64 * 1_000_000 + 2;

    fn mount_canvas_bar(session: &mut UiSession<DummyRenderer>, dark: bool) -> (WorkspaceHost, crate::BuiltScene) {
        let viewport = [1400.0, 900.0];
        session.set_viewport(viewport, [1400, 900]).unwrap();
        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(true);
        host.update_snapshot(Arc::new(snapshot_of(session)), 0);
        let first = host.build_scene(viewport, 1.0, Some(dark), 0);
        assert!(host.build_accessibility_tree().nodes.iter().all(|(_, node)| node.author_id() != Some("canvas-action-bar")));
        let measure = first.actions.into_iter().find(|a| matches!(a, UiAction::MeasureCanvasBar { .. })).expect("bar measurement");
        session.dispatch(measure).unwrap();
        host.update_snapshot(Arc::new(snapshot_of(session)), 1);
        if session.canvas_bar_presentation().is_some_and(|p| p.layout.is_none()) {
            let due = host.next_timer_ns().expect("canvas-bar reveal deadline");
            for action in host.tick_timers(due).actions() { session.dispatch(action).unwrap(); }
            host.update_snapshot(Arc::new(snapshot_of(session)), due);
        }
        let built = host.build_scene(viewport, 1.0, Some(dark), BAR_READY_NS);
        (host, built)
    }

    #[test]
    fn selection_bar_adjust_and_more_open_real_shared_menus() {
        let mut session = make_session();
        session.dispatch(UiAction::Invoke { command: CommandId::SelectAll }).unwrap();
        session.dispatch(UiAction::Invoke { command: CommandId::Move }).unwrap();
        let (mut host, _) = mount_canvas_bar(&mut session, false);
        let tree = host.build_accessibility_tree();
        let node = |author: &str| tree.nodes.iter().find(|(_, n)| n.author_id() == Some(author)).unwrap();
        let toolbar = node("canvas-action-bar").1.bounds().unwrap();
        assert_eq!(toolbar.x1 - toolbar.x0, 398.0);
        let (id, adjust) = node("canvas-bar-menu-adjust");
        let r = adjust.bounds().unwrap();
        assert_eq!([r.x0 - toolbar.x0, r.x1 - r.x0, r.y1 - r.y0], [152.0, 36.0, 36.0]);
        let pt = [(r.x0 + r.x1) as f32 * 0.5, (r.y0 + r.y1) as f32 * 0.5];
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pt, [1400.0, 900.0], BAR_READY_NS + 2_000));
        let out = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pt, [1400.0, 900.0], BAR_READY_NS + 3_000));
        assert!(out.popup_changed);
        assert!(matches!(host.active_menu_popup().map(|m| &m.kind), Some(ctk::PopupKind::Menu {menu: AppPopupKey::CanvasBarMenu { id, .. }, ..}) if *id == CanvasBarMenuId::Named(layer_ui::CanvasBarMenu::Adjust)));
        assert!(host.active_menu_popup().is_some_and(|m| !m.items.is_empty()));
        host.build_scene([1400.0, 900.0], 1.0, Some(false), BAR_READY_NS + 3_001);
        assert_eq!(host.build_accessibility_tree().nodes.iter().find(|(n, _)| n == id).unwrap().1.is_expanded(), Some(true));
        assert!(host.close_menu_popup());
        let (more, _) = node("canvas-bar-more");
        let out = host.apply_accessibility_action(accesskit::ActionRequest {
            action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: *more, data: None,
        }, BAR_READY_NS + 4_000);
        assert!(out.popup_changed);
        assert!(matches!(host.active_menu_popup().map(|m| &m.kind), Some(ctk::PopupKind::Menu {menu: AppPopupKey::CanvasBarMenu { id, .. }, ..}) if *id == CanvasBarMenuId::More));
        assert_ne!(id, more);
    }

    #[test]
    fn canvas_bar_locking_the_layer_closes_and_disables_the_mask_menu() {
        let mut session = make_session();
        session.dispatch(UiAction::Invoke { command: CommandId::SelectAll }).unwrap();
        session.dispatch(UiAction::Invoke { command: CommandId::Move }).unwrap();
        let viewport = [1400.0, 900.0];
        let (mut host, _) = mount_canvas_bar(&mut session, true);
        let tree = host.build_accessibility_tree();
        let (mask, button) = tree.nodes.iter().find(|(_, node)| node.author_id() == Some("canvas-bar-menu-mask")).unwrap();
        let click = || accesskit::ActionRequest {
            action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: *mask, data: None,
        };
        assert!(button.supports_action(accesskit::Action::Click));
        assert!(host.apply_accessibility_action(click(), BAR_READY_NS + 2).popup_changed);
        let id = session.state().layers.iter().find(|layer| layer.editing).unwrap().id;
        session.dispatch(UiAction::Layer { action: layer_ui::LayerAction::Lock { id, value: true } }).unwrap();
        host.update_snapshot(Arc::new(snapshot_of(&mut session)), BAR_READY_NS + 3);
        host.build_scene(viewport, 1.0, Some(true), BAR_READY_NS + 4);
        assert!(host.active_menu_popup().is_none());
        let tree = host.build_accessibility_tree();
        let (_, disabled) = tree.nodes.iter().find(|(n, _)| n == mask).unwrap();
        assert!(disabled.is_disabled());
        assert_eq!(disabled.description(), session.command_disabled_reason(CommandId::MaskSelection).as_deref());
        assert!(!disabled.supports_action(accesskit::Action::Click));
        host.apply_accessibility_action(click(), BAR_READY_NS + 5);
        let r = disabled.bounds().unwrap();
        let point = [(r.x0 + r.x1) as f32 * 0.5, (r.y0 + r.y1) as f32 * 0.5];
        host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, point, viewport, BAR_READY_NS + 6));
        host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, point, viewport, BAR_READY_NS + 7));
        assert!(host.active_menu_popup().is_none());
    }

    #[test]
    fn captured_canvas_action_moved_into_more_is_retired_before_the_next_paint() {
        let mut session = make_session();
        session.dispatch(UiAction::Invoke { command: CommandId::SelectAll }).unwrap();
        session.dispatch(UiAction::Invoke { command: CommandId::Move }).unwrap();
        let (mut host, _) = mount_canvas_bar(&mut session, false);
        let tree = host.build_accessibility_tree();
        let (id, button) = tree.nodes.iter().find(|(_, n)| n.author_id() == Some("canvas-bar-invert_selection")).unwrap();
        let r = button.bounds().unwrap();
        let point = [(r.x0 + r.x1) as f32 * 0.5, (r.y0 + r.y1) as f32 * 0.5];
        let narrow = [900.0, 900.0];
        assert!(point[0] < narrow[0]);
        let pointer = |phase, viewport, t| PointerEvent::mouse(MouseButton::Primary, phase, point, viewport, BAR_READY_NS + t);
        assert!(host.dispatch_pointer(pointer(PointerPhase::Down, [1400.0, 900.0], 1)).consumed);
        let previous = *session.canvas_bar_presentation().unwrap();
        session.set_viewport(narrow, [900, 900]).unwrap();
        host.update_snapshot(Arc::new(snapshot_of(&mut session)), BAR_READY_NS + 2);
        let mut now = BAR_READY_NS + 2;
        if session.canvas_bar_presentation().unwrap().layout.is_none() {
            now = host.next_timer_ns().expect("bar reveal after the resize");
            for action in host.tick_timers(now).actions() { session.dispatch(action).unwrap(); }
            host.update_snapshot(Arc::new(snapshot_of(&mut session)), now);
        }
        let current = session.canvas_bar_presentation().unwrap();
        assert_eq!(current.context, previous.context);
        let shown = current.layout.unwrap().items;
        let bar = session.state().canvas_bar.as_ref().unwrap();
        assert!(bar.items.iter().skip(shown).any(|item| matches!(&item.option,
            layer_ui::ToolOption::Action { state, .. } if state.id == CommandId::InvertSelection)));
        assert!(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, point, narrow, now + 1)).actions().is_empty());
        let click = accesskit::ActionRequest {
            action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: *id, data: None,
        };
        assert!(host.apply_accessibility_action(click, now + 2).actions().is_empty());
    }

    #[test]
    fn canvas_action_bar_renders_icon_tiles_avoids_status_and_activates_on_release_inside() {
        let mut session = make_session();
        let _ = session.dispatch(UiAction::Invoke { command: CommandId::SelectAll });
        let _ = session.dispatch(UiAction::Invoke { command: CommandId::TransformSelectionOutline });
        let (mut host, built) = mount_canvas_bar(&mut session, true);
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::GlassPanel { .. })));
        let tree = host.build_accessibility_tree();
        let apply = tree
            .nodes
            .iter()
            .find(|(_, n)| n.author_id() == Some("canvas-bar-apply_transform"))
            .and_then(|(_, n)| n.bounds())
            .expect("canvas-bar-apply_transform bounds");
        let pt = [(apply.x0 + apply.x1) as f32 * 0.5, (apply.y0 + apply.y1) as f32 * 0.5];
        let down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pt, [1400.0, 900.0], BAR_READY_NS + 2_000));
        assert!(down.ops.is_empty());
        let up_outside = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [5.0, 5.0], [1400.0, 900.0], BAR_READY_NS + 3_000));
        assert!(up_outside.ops.is_empty());
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pt, [1400.0, 900.0], BAR_READY_NS + 4_000));
        let up_inside = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pt, [1400.0, 900.0], BAR_READY_NS + 5_000));
        assert!(up_inside.ops.iter().any(|op| matches!(op, AppOutputOp::Action(SessionCommand::Ui(UiAction::CanvasBarEdit { .. })))));
    }
}
