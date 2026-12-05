use std::sync::Arc;

use accesskit::{NodeId, Role};
use ctk::a11y::{ak_rect, container_node, labeled_button, labeled_node, set_click_enabled, toggled};
use ctk::{
    Components, Interaction, KeyPress, LocalHit, MenuCatalog, MenuKeyOutcome, ModalDialog,
    ModalDialogButton, ModalKeyAction, MountId, PointerEvent, PointerPhase, SearchDialog,
    SearchDialogIds, SearchKeyAction, SurfaceTone, Update, classify_modal_key,
    click_button_pointer, close_menu_popup, hash_key, open_menu_popup,
};
use ctk_scene::{CursorIcon, Rect};
use layer_ui::{
    ApplicationMenu, Bounds, COMMAND_SEARCH_STYLE, CanvasBarContext, CanvasBarView, CloseDecision,
    CommandSearchAction, CommandSearchView, ContextMenu, Localizer, MessageId, NoticeActionId,
    NoticePlacement, Theme, ToolOption, UiAction, pending_close_confirm, place_canvas_bar,
};
use layer_ui_kit::components::header::{
    CanvasBarControlSpec, NoticeActionSpec, measure_canvas_action_bar, paint_canvas_action_bar,
    paint_canvas_notice, paint_host_error_banner, pointer_cursor,
};
use layer_ui_kit::components::surface::GlassState;
use layer_ui_kit::{
    CapyClass, CapyDialog, CapyTheme, bounds_to_rect, metrics::dialog as dm, rect_to_bounds,
};

use crate::{
    a11y, glass::GlassSurfaceId, hit::ComponentKey,
    host::{CapyCtx, CapyEventCtx, HostState, empty_event_ctx},
    panels::{AppIntent, PanelPart}, popup::{AppPopupKey, active_document_id, menu_sections},
    retained::{
        CHROME_DEP_CANVAS_BAR, CHROME_DEP_COMMAND_SEARCH, CHROME_DEP_GLASS, CHROME_DEP_HOST,
        CHROME_DEP_LAYOUT, CHROME_DEP_LOCALIZATION, CHROME_DEP_THEME, CHROME_DEP_WORKSPACE_UPDATE,
        CapyPaintCtx,
    },
    scene::CapyComponent,
};

const NOTICE_ACTION_NODE_BASE: u64 = a11y::CANVAS_BAR_ITEM_BASE + 200;
const RESTART_CANVAS_NODE_ID: NodeId = NodeId(a11y::CANVAS_BAR_ITEM_BASE + 300);

#[derive(Clone, Debug, PartialEq)]
pub enum OverlayPart {
    CanvasBarAction { index: usize, context: CanvasBarContext, action: UiAction, enabled: bool },
    NoticeAction { notice_id: u64, action_id: NoticeActionId, enabled: bool },
    RestartCanvas,
    CloseConfirmBackdrop, CloseConfirmAction { id: u32, decision: CloseDecision },
    WorkspaceCloseRecoveryBackdrop, WorkspaceCloseRecoveryAction { discard: bool },
    CommandSearchBackdrop, CommandSearchInput, CommandSearchClose,
    CommandSearchResult { index: usize, id: String, enabled: bool },
    PopupItem { index: usize },
}
impl OverlayPart {
    pub fn part_key(&self) -> u64 {
        match self {
            Self::CanvasBarAction { index, .. } => hash_key((1u8, *index)),
            Self::CloseConfirmBackdrop => hash_key(2u8),
            Self::CloseConfirmAction { id, decision } => hash_key((3u8, *id, std::mem::discriminant(decision))),
            Self::WorkspaceCloseRecoveryBackdrop => hash_key(4u8),
            Self::WorkspaceCloseRecoveryAction { discard } => hash_key((5u8, *discard)),
            Self::CommandSearchBackdrop => hash_key(6u8),
            Self::CommandSearchInput => hash_key(7u8),
            Self::CommandSearchClose => hash_key(8u8),
            Self::CommandSearchResult { index, id, .. } => hash_key((9u8, *index, id.as_str())),
            Self::PopupItem { index } => hash_key((10u8, *index)),
            Self::NoticeAction { notice_id, action_id, .. } => {
                hash_key((11u8, *notice_id, std::mem::discriminant(action_id)))
            }
            Self::RestartCanvas => hash_key(12u8),
        }
    }
}

pub(crate) fn canvas_overlay_visible(ctx: &CapyCtx<'_>) -> bool {
    ctx.frame().snapshot.is_some_and(|s| {
        s.canvas_bar.is_some() || s.host.host_error.is_some() || s.host.notice.is_some()
    })
}
pub(crate) fn canvas_overlay_fingerprint(ctx: &CapyCtx<'_>) -> u64 {
    let (f, s) = (ctx.frame(), ctx.state());
    if f.snapshot.is_none() { return 0; }
    s.generations.stamp_with(
        CHROME_DEP_HOST
            | CHROME_DEP_CANVAS_BAR
            | CHROME_DEP_LOCALIZATION
            | CHROME_DEP_LAYOUT
            | CHROME_DEP_THEME
            | CHROME_DEP_GLASS
            | CHROME_DEP_WORKSPACE_UPDATE,
        (f.viewport.map(f32::to_bits), f.scale.to_bits(), f.colors_fp, f.dark),
    )
}
pub(crate) fn build_canvas_overlay(ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
    let (f, s) = (ctx.frame(), ctx.state());
    let Some(snap) = f.snapshot else { return };
    let (theme, loc) = (&f.theme, &snap.settings.localization);
    let Some(mount) = out.mount_id(&ComponentKey::Canvas) else { return };
    let mut parts = s.parts.take_canvas(mount);
    let mut bounds = Rect::ZERO;
    let fallback_wa = Bounds { x: 0.0, y: 0.0, width: f.viewport[0], height: f.viewport[1] };
    let wa = f.resolved.map_or(fallback_wa, |r| r.work_area);
    let status_bounds = f.resolved.map_or(Bounds::default(), |r| r.status);
    let (mode, bd) = s.glass.surface_state(GlassSurfaceId::HeaderBar(u32::MAX - 1), false);
    let glass = GlassState::new(mode, bd);

    let bar_rect = snap.canvas_bar.as_ref().as_ref().and_then(|bar| {
        paint_canvas_bar(
            bar,
            snap.workspace_update.canvas_bar,
            wa,
            status_bounds,
            loc,
            theme,
            glass,
            &mut parts,
            mount,
            out,
        )
    });
    if let Some(r) = bar_rect {
        bounds = bounds.union(r);
        out.record_damage(r);
    }

    let base_notice = f
        .resolved
        .map(|r| r.notice)
        .unwrap_or_else(|| NoticePlacement::resolve(f.viewport, wa, status_bounds))
        .above(bar_rect.map(rect_to_bounds));

    let owner = ComponentKey::Canvas;
    let notice_rect = snap.host.notice.as_ref().map(|notice| {
        let specs: Vec<NoticeActionSpec<'_>> = notice
            .actions
            .iter()
            .map(|a| NoticeActionSpec { label: a.label.as_str(), accent: a.accent, enabled: a.enabled })
            .collect();
        let mut action_a11y = Vec::new();
        let nr = paint_canvas_notice(out, theme, notice.text.as_str(), &specs, base_notice, glass, |out, idx, btn_rect| {
            let act = &notice.actions[idx];
            let part = OverlayPart::NoticeAction { notice_id: notice.id, action_id: act.id, enabled: act.enabled };
            let hit = parts.register_hit(mount, part.part_key(), part);
            let nid = NodeId(NOTICE_ACTION_NODE_BASE + idx as u64);
            let st = out.interaction_for_owned(&owner, &hit, Some(nid));
            out.hit_unconditional_cursor(btn_rect, pointer_cursor(act.enabled), hit);
            if out.declares_a11y() {
                action_a11y.push((nid, idx, btn_rect, act.label.clone(), act.enabled));
            }
            st
        });
        bounds = bounds.union(nr);
        let mut children = Vec::with_capacity(1 + action_a11y.len());
        out.a11y_owned(None, a11y::CANVAS_NOTICE_TEXT_NODE_ID, owner, || {
            a11y::label_node("canvas-notice-text", notice.text.as_str(), nr)
        });
        children.push(a11y::CANVAS_NOTICE_TEXT_NODE_ID);
        for (nid, idx, r, label, enabled) in action_a11y {
            out.a11y_owned(None, nid, owner, || {
                let mut node = labeled_node(Role::Button, format!("canvas-notice-action-{idx}"), label, Some(r));
                set_click_enabled(&mut node, enabled);
                node
            });
            children.push(nid);
        }
        out.a11y_owned(Some(a11y::WORKSPACE_CONTAINER_NODE_ID), a11y::CANVAS_NOTICE_NODE_ID, owner, || {
            let mut node = container_node(Role::Status, "canvas-notice", notice.name.as_str(), ak_rect(nr), children);
            node.set_description(notice.text.as_str());
            node
        });
        nr
    });

    if let Some(err) = snap.host.host_error.as_deref() {
        let err_placement = base_notice.above_notice(notice_rect.map(rect_to_bounds));
        let restart_label = layer_ui::bootstrap_view(loc).restart_canvas;
        let (err_rect, restart_rect) = paint_host_error_banner(
            out,
            theme,
            err,
            restart_label.as_ref(),
            err_placement,
            glass,
            |out, btn_rect| {
                let part = OverlayPart::RestartCanvas;
                let hit = parts.register_hit(mount, part.part_key(), part);
                let st = out.interaction_for_owned(&owner, &hit, Some(RESTART_CANVAS_NODE_ID));
                out.hit_unconditional_cursor(btn_rect, CursorIcon::Pointer, hit);
                st
            },
        );
        bounds = bounds.union(err_rect);
        out.a11y_owned(
            Some(a11y::DRAWING_WORKSPACE_ROOT_NODE_ID),
            a11y::CANVAS_STATUS_NODE_ID,
            owner,
            || a11y::label_node("canvas-status", err, err_rect),
        );
        out.a11y_owned(
            Some(a11y::DRAWING_WORKSPACE_ROOT_NODE_ID),
            RESTART_CANVAS_NODE_ID,
            owner,
            || labeled_button("restart-canvas", restart_label.as_ref(), restart_rect),
        );
    }

    s.parts.put_canvas(mount, parts);
    out.set_base_rect(bounds, false);
}

pub(crate) fn handle_canvas_pointer(
    ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, ev: &PointerEvent, interaction: Interaction,
) -> Update<AppIntent> {
    let Some(part) = hit.and_then(|h| ctx.state().parts.canvas(h)) else {
        return if ev.phase == PointerPhase::Down { Update::ignored() } else { Update::ignored().with_release() };
    };
    let intent = match part {
        OverlayPart::CanvasBarAction { context, action, enabled: true, .. } => {
            Some(AppIntent::Ui(UiAction::CanvasBarEdit { context, action: Box::new(action) }))
        }
        OverlayPart::NoticeAction { notice_id, action_id, enabled: true } => {
            Some(AppIntent::Ui(UiAction::Notice { id: notice_id, accept: true, action: Some(action_id) }))
        }
        OverlayPart::RestartCanvas => Some(AppIntent::RestartCanvas),
        _ => None,
    };
    match intent {
        Some(intent) => click_button_pointer(ev.phase, interaction.contains(Interaction::HOVER), || intent),
        None => if ev.phase == PointerPhase::Down { Update::consumed() } else { Update::consumed().with_release() },
    }
}

pub(crate) fn popups_overlay_visible(ctx: &CapyCtx<'_>) -> bool {
    ctx.state().workspace_close_recovery_open || ctx.frame().snapshot.is_some_and(|s| {
        s.command_search.is_some() || pending_close_confirm(&s.host.requests).is_some()
    })
}
pub(crate) fn popups_overlay_fingerprint(ctx: &CapyCtx<'_>) -> u64 {
    let (f, s) = (ctx.frame(), ctx.state());
    s.generations.stamp_with(
        CHROME_DEP_HOST | CHROME_DEP_COMMAND_SEARCH | CHROME_DEP_LAYOUT | CHROME_DEP_LOCALIZATION | CHROME_DEP_THEME,
        (
            f.viewport.map(f32::to_bits), f.scale.to_bits(), f.colors_fp,
            s.workspace.optimistic_layout_key(), s.workspace_close_recovery_open,
            s.command_search.query.as_str(),
        ),
    )
}
pub(crate) fn build_popups_overlay(ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
    let (f, s) = (ctx.frame(), ctx.state());
    let Some(snap) = f.snapshot else { return };
    let (theme, c, loc) = (&f.theme, &f.theme.palette, &snap.settings.localization);
    let fallback_wa = Bounds { x: 0.0, y: 0.0, width: f.viewport[0], height: f.viewport[1] };
    let wa = f.resolved.map_or(fallback_wa, |r| r.work_area);
    let Some(mount) = out.mount_id(&ComponentKey::Popups) else { return };
    let mut parts = s.parts.take_popups(mount);
    let mut reg = |part: OverlayPart| parts.register_hit(mount, part.part_key(), part);
    let mut painted = false;
    if let Some(search) = snap.command_search.as_ref() {
        paint_command_search(search, &s.command_search.query, loc, wa, f.viewport, theme, &mut reg, out);
        painted = true;
    }
    if let Some((id, heading)) = pending_close_confirm(&snap.host.requests) {
        let (spec, save) = (layer_ui::new_document_spec(loc), loc.text(MessageId::COMMON_SAVE));
        let buttons = [
            ModalDialogButton::new(spec.cancel.as_ref(), c.control_fill, c.text,
                reg(OverlayPart::CloseConfirmAction { id, decision: CloseDecision::Cancel }),
                a11y::CLOSE_CONFIRM_CANCEL_NODE_ID),
            ModalDialogButton::new(spec.discard.as_ref(), c.destructive_fill, c.destructive,
                reg(OverlayPart::CloseConfirmAction { id, decision: CloseDecision::Discard }),
                a11y::CLOSE_CONFIRM_DISCARD_NODE_ID),
            ModalDialogButton::new(save.as_ref(), c.accent, c.accent_fg,
                reg(OverlayPart::CloseConfirmAction { id, decision: CloseDecision::Save }),
                a11y::CLOSE_CONFIRM_SAVE_NODE_ID),
        ];
        ModalDialog {
            class: CapyDialog::Modal, viewport: f.viewport, card_w: dm::CLOSE_CONFIRM_CARD_WIDTH,
            heading, description: spec.unsaved_description.as_ref(),
            backdrop: reg(OverlayPart::CloseConfirmBackdrop), buttons: &buttons,
            btn_gap: dm::CLOSE_CONFIRM_BTN_GAP, root_id: a11y::ROOT_NODE_ID,
            dialog_id: a11y::CLOSE_CONFIRM_DIALOG_NODE_ID, focus_id: a11y::CLOSE_CONFIRM_SAVE_NODE_ID,
            owner: ComponentKey::Popups,
        }.paint(out, theme);
        painted = true;
    }
    if s.workspace_close_recovery_open {
        let copy = layer_ui::bootstrap_view(loc);
        let buttons = [
            ModalDialogButton::new(copy.common.keep_open.as_ref(), c.control_fill, c.text,
                reg(OverlayPart::WorkspaceCloseRecoveryAction { discard: false }),
                a11y::WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID),
            ModalDialogButton::new(copy.recovery.close_without_saving.as_ref(), c.destructive_fill,
                c.destructive, reg(OverlayPart::WorkspaceCloseRecoveryAction { discard: true }),
                a11y::WORKSPACE_CLOSE_DISCARD_NODE_ID),
        ];
        ModalDialog {
            class: CapyDialog::Modal, viewport: f.viewport, card_w: dm::RECOVERY_CARD_WIDTH,
            heading: copy.recovery.workspace_not_saved.as_ref(),
            description: copy.recovery.close_save_failed.as_ref(),
            backdrop: reg(OverlayPart::WorkspaceCloseRecoveryBackdrop), buttons: &buttons,
            btn_gap: dm::RECOVERY_BTN_GAP, root_id: a11y::ROOT_NODE_ID,
            dialog_id: a11y::WORKSPACE_CLOSE_DIALOG_NODE_ID,
            focus_id: a11y::WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID, owner: ComponentKey::Popups,
        }.paint(out, theme);
        painted = true;
    }
    if let Some(menu) = s.popups.top_menu() {
        for index in 0..menu.items.len() { let _ = reg(OverlayPart::PopupItem { index }); }
    }
    s.parts.put_popups(mount, parts);
    if painted { out.set_base_rect(Rect::new(0.0, 0.0, f.viewport[0], f.viewport[1]), false); }
}

pub(crate) fn handle_popups_pointer(
    ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, ev: &PointerEvent,
) -> Update<AppIntent> {
    use OverlayPart as P;
    if ev.phase != PointerPhase::Down { return Update::ignored(); }
    match hit.and_then(|h| ctx.state().parts.popups(h)) {
        Some(P::CloseConfirmBackdrop) => ctx.state().pending_close_confirm().map_or_else(
            Update::ignored, |(id, _)| Update::intent(AppIntent::CloseConfirm(id, CloseDecision::Cancel)),
        ),
        Some(P::CloseConfirmAction { id, decision }) => Update::intent(AppIntent::CloseConfirm(id, decision)),
        Some(P::WorkspaceCloseRecoveryBackdrop) => Update::intent(AppIntent::WorkspaceCloseRecovery(false)),
        Some(P::WorkspaceCloseRecoveryAction { discard }) => {
            Update::intent(AppIntent::WorkspaceCloseRecovery(discard))
        }
        Some(P::CommandSearchBackdrop | P::CommandSearchClose) => {
            Update::intent(AppIntent::Ui(UiAction::CommandSearch { action: CommandSearchAction::Close }))
        }
        Some(P::CommandSearchInput) => Update::consumed().with_focus(a11y::COMMAND_SEARCH_NODE_ID),
        Some(P::CommandSearchResult { id, enabled: true, .. }) => {
            let s = ctx.state();
            let value = s.snapshot.as_deref().and_then(|sn| sn.command_search.as_ref().as_ref())
                .and_then(|cs| cs.parameter.as_ref()).map(|_| s.command_search.query.clone());
            Update::intent(AppIntent::Ui(UiAction::CommandSearch {
                action: CommandSearchAction::Execute { id, value },
            }))
        }
        Some(P::CommandSearchResult { .. }) => Update::consumed(),
        _ => Update::ignored(),
    }
}

pub(crate) fn menu_style_for_state(state: &HostState) -> ctk::MenuStyle {
    let settings_arc = state.snapshot.as_ref().map(|s| &s.settings);
    let theme = state
        .cached_theme
        .borrow()
        .as_ref()
        .and_then(|(cs, _, _, _, t)| {
            let matches = match (cs, settings_arc) {
                (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            };
            matches.then_some(*t)
        })
        .unwrap_or_else(|| match state.snapshot.as_deref() {
            Some(snap) => CapyTheme::from_palette(&snap.settings.palette, snap.settings.theme == Theme::Dark)
                .with_high_contrast(state.high_contrast_override.unwrap_or(snap.settings.high_contrast)),
            None => CapyTheme::dark_default().with_high_contrast(state.high_contrast_override.unwrap_or(false)),
        });
    theme.menu_style(CapyClass, SurfaceTone::Opaque, Interaction::NONE)
}

pub(crate) fn sync_popup_item_parts(state: &HostState, mount: Option<MountId>) {
    if let Some(mount) = mount.or_else(|| state.parts.popups_mount()) {
        state.parts.sync_popup_items(mount, state.popups.top_menu().map_or(0, |m| m.items.len()));
    }
}

pub(crate) fn handle_popups_key(
    ctx: &mut CapyEventCtx<'_>, key: &KeyPress, now_ns: u64,
) -> Update<AppIntent> {
    let s = ctx.state_mut();
    if s.workspace_close_recovery_open && classify_modal_key(key).is_some() {
        return Update::intent(AppIntent::WorkspaceCloseRecovery(false));
    }
    if let Some((id, _)) = s.pending_close_confirm() && let Some(act) = classify_modal_key(key) {
        let dec = match act { ModalKeyAction::Cancel => CloseDecision::Cancel, ModalKeyAction::Confirm => CloseDecision::Save };
        return Update::intent(AppIntent::CloseConfirm(id, dec));
    }
    if s.popups.top_menu().is_some() {
        let style = menu_style_for_state(s);
        let vp = Rect::new(0.0, 0.0, s.last_viewport[0], s.last_viewport[1]);
        return match s.popups.handle_menu_key(key, &style, vp, now_ns) {
            MenuKeyOutcome::Moved(_) => { s.epochs.bump_popup(); Update::consumed() }
            MenuKeyOutcome::OpenedSubmenu | MenuKeyOutcome::ClosedSubmenu | MenuKeyOutcome::ClosedAll => {
                sync_popup_item_parts(s, None); s.epochs.bump_popup(); Update::consumed()
            }
            MenuKeyOutcome::Activated { action, .. } => {
                sync_popup_item_parts(s, None); s.epochs.bump_popup();
                let mut upd = Update::consumed();
                if let Some(a) = action { upd.push_intent(AppIntent::Ui(a)); }
                upd
            }
            MenuKeyOutcome::Ignored => Update::consumed(),
        };
    }
    let Some(param) = s.snapshot.as_deref()
        .and_then(|sn| sn.command_search.as_ref().as_ref()).map(|c| c.parameter.is_some())
    else { return Update::ignored() };
    let Some(act) = s.command_search.handle_key(key, !param) else { return Update::ignored() };
    let sa = |a| Update::intent(AppIntent::Ui(UiAction::CommandSearch { action: a }));
    match act {
        SearchKeyAction::Back => sa(CommandSearchAction::Back),
        SearchKeyAction::Commit => sa(CommandSearchAction::Commit { text: s.command_search.query.clone() }),
        SearchKeyAction::Move(delta) => sa(CommandSearchAction::Move { delta }),
        SearchKeyAction::QueryEdited => {
            if !param { sa(CommandSearchAction::Query { text: s.command_search.query.clone() }) }
            else { Update::consumed() }
        }
    }
}

pub(crate) fn is_blend_opener_valid(
    state: &HostState, mounts: &ctk::MountRegistry<ComponentKey>, snap: &layer_ui::UiSnapshot,
    layer_id: u64, opener_mount: MountId, document_id: Option<&str>, check_hits: bool,
) -> bool {
    let tools = &snap.document.layer_tools;
    mounts.is_live(opener_mount)
        && active_document_id(snap).as_deref() == document_id
        && tools.controls.blend && tools.blend_menu.is_some()
        && tools.editing_layer.as_ref().is_some_and(|l| l.id == layer_id)
        && (!check_hits || state.hits.iter().any(|(_, h)| matches!(
            state.parts.panel_for_mount(opener_mount, *h),
            Some(PanelPart::LayerBlendButton { document_id: part_doc, layer_id: lid, .. })
                if lid == layer_id && part_doc.as_deref() == document_id
        )))
}

pub(crate) fn is_layer_row_opener_valid(
    mounts: &ctk::MountRegistry<ComponentKey>, snap: &layer_ui::UiSnapshot,
    layer_id: u64, mask: bool, opener_mount: MountId, document_id: Option<&str>,
) -> bool {
    mounts.is_live(opener_mount)
        && active_document_id(snap).as_deref() == document_id
        && snap.document.layers.iter().any(|l| l.id == layer_id && (!mask || l.has_mask))
        && snap.layer_menu(layer_id, mask).is_some()
}

pub(crate) fn is_active_menu_valid(
    state: &HostState, mounts: &ctk::MountRegistry<ComponentKey>, snap: &layer_ui::UiSnapshot,
    check_hits: bool,
) -> bool {
    match state.popups.open_menu_key() {
        None => true,
        Some(AppPopupKey::LayerBlend { document_id, layer_id, opener_mount }) => is_blend_opener_valid(
            state, mounts, snap, *layer_id, *opener_mount, document_id.as_deref(), check_hits,
        ),
        Some(AppPopupKey::LayerRow { document_id, layer_id, mask, opener_mount }) => {
            is_layer_row_opener_valid(mounts, snap, *layer_id, *mask, *opener_mount, document_id.as_deref())
        }
        Some(_) => !state.popups.is_opener_stale(mounts),
    }
}

#[allow(clippy::too_many_arguments)]
fn open_context_menu(
    components: &mut Components<CapyComponent>, state: &mut HostState, key: AppPopupKey,
    model: &ContextMenu, anchor: Rect, input_ns: u64, opener: Option<(MountId, Option<NodeId>)>,
    out: &mut ctk::WindowOutcome<AppIntent>,
) -> bool {
    let style = menu_style_for_state(state);
    let opened = open_menu_popup(
        components, state, key, model.title.clone(), menu_sections(model),
        anchor, &style, input_ns, opener, out, empty_event_ctx,
    );
    if opened { sync_popup_item_parts(state, components.mounts().get(&ComponentKey::Popups)); }
    if out.glass_changed { state.generations.bump_glass(); }
    opened
}
pub(crate) fn open_app_menu_in(
    components: &mut Components<CapyComponent>, state: &mut HostState, menu: ApplicationMenu,
    anchor: Rect, input_ns: u64, opener: Option<(MountId, Option<NodeId>)>,
    out: &mut ctk::WindowOutcome<AppIntent>,
) -> bool {
    let Some(snap) = state.snapshot.clone() else { return false };
    let Some(model) = snap.application_menu(menu)
        .or_else(|| snap.application_menu(ApplicationMenu::File))
        .or_else(|| snap.application_menu(ApplicationMenu::Primary))
    else { return false };
    open_context_menu(components, state, AppPopupKey::Application(menu), model, anchor, input_ns, opener, out)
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
    let Some(model) = snap.document.layer_tools.blend_menu.as_ref() else { return false };
    let key = AppPopupKey::LayerBlend {
        document_id: document_id.map(|d| d.to_string()),
        layer_id,
        opener_mount,
    };
    open_context_menu(components, state, key, model, anchor, input_ns, opener, out)
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn open_layer_row_menu_in(
    components: &mut Components<CapyComponent>, state: &mut HostState,
    document_id: Option<Arc<str>>, layer_id: u64, mask: bool,
    anchor: Rect, input_ns: u64, opener: Option<(MountId, Option<NodeId>)>,
    out: &mut ctk::WindowOutcome<AppIntent>,
) -> bool {
    let (Some(snap), Some((opener_mount, _))) = (state.snapshot.clone(), opener) else { return false };
    if !is_layer_row_opener_valid(
        components.mounts(), &snap, layer_id, mask, opener_mount, document_id.as_deref(),
    ) {
        return false;
    }
    let Some(model) = snap.layer_menu(layer_id, mask) else { return false };
    let key = AppPopupKey::LayerRow {
        document_id: document_id.map(|d| d.to_string()),
        layer_id,
        mask,
        opener_mount,
    };
    open_context_menu(components, state, key, model, anchor, input_ns, opener, out)
}
pub(crate) fn close_menu_in(
    components: &mut Components<CapyComponent>, state: &mut HostState, now_ns: u64,
    out: &mut ctk::WindowOutcome<AppIntent>,
) -> bool {
    let closed = close_menu_popup(components, state, now_ns, out, empty_event_ctx);
    if closed {
        sync_popup_item_parts(state, components.mounts().get(&ComponentKey::Popups));
    }
    if out.glass_changed { state.generations.bump_glass(); }
    closed
}

struct BarItemEntry {
    author_id: String,
    label: String,
    display: String,
    icon: Option<&'static str>,
    icon_only: bool,
    separated: bool,
    accent: bool,
    checkable: bool,
    selected: bool,
    enabled: bool,
    has_menu: bool,
    action: UiAction,
}

#[allow(clippy::too_many_arguments)]
fn paint_canvas_bar(
    bar: &CanvasBarView,
    presentation: Option<layer_ui::CanvasBarPresentation>,
    work_area: Bounds,
    status: Bounds,
    loc: &Localizer,
    theme: &CapyTheme,
    glass: GlassState,
    parts: &mut ctk::PartTable<OverlayPart>,
    mount: MountId,
    out: &mut CapyPaintCtx<'_>,
) -> Option<Rect> {
    let mut entries = Vec::new();
    let pres_layout = presentation
        .filter(|p| p.context == bar.context)
        .and_then(|p| p.layout);
    let shown_count = pres_layout.map_or(bar.items.len(), |l| l.items.min(bar.items.len()));
    for item in bar.items.iter().take(shown_count).chain(&bar.completion) {
        if let Some(menu) = item.menu {
            if let ToolOption::Action { state, .. } = &item.option {
                let lbl = item.label.to_string();
                entries.push(BarItemEntry {
                    author_id: format!("canvas-bar-menu-{}", menu.id()),
                    label: lbl.clone(),
                    display: lbl,
                    icon: item.icon.or(state.icon).or(Some(menu.icon())),
                    icon_only: item.icon_only,
                    separated: item.separated,
                    accent: item.accent,
                    checkable: false,
                    selected: state.selected,
                    enabled: state.enabled,
                    has_menu: true,
                    action: UiAction::Invoke { command: state.id },
                });
            }
            continue;
        }
        match &item.option {
            ToolOption::Action { state, checkable, .. } => {
                let icon = item.icon.or(state.icon);
                let disp = if item.icon_only && icon.is_some() {
                    String::new()
                } else if !item.label.is_empty() {
                    item.label.to_string()
                } else if icon.is_some() {
                    String::new()
                } else {
                    state.label.to_string()
                };
                entries.push(BarItemEntry {
                    author_id: format!("canvas-bar-{}", a11y::command_id_slug(state.id)),
                    label: state.label.to_string(),
                    display: disp,
                    icon,
                    icon_only: item.icon_only || (item.label.is_empty() && icon.is_some()),
                    separated: item.separated,
                    accent: item.accent,
                    checkable: *checkable,
                    selected: state.selected,
                    enabled: state.enabled,
                    has_menu: false,
                    action: UiAction::Invoke { command: state.id },
                });
            }
            ToolOption::Choice { id, segmented: true, items: choices, .. } => {
                for (i, e) in choices.iter().enumerate() {
                    let lbl = e.label.to_string();
                    let icon = (!e.icon.is_empty()).then_some(e.icon);
                    entries.push(BarItemEntry {
                        author_id: format!("canvas-bar-choice-{id}-{i}"),
                        label: lbl.clone(),
                        display: lbl,
                        icon,
                        icon_only: icon.is_some() && e.label.is_empty(),
                        separated: i == 0 && item.separated,
                        accent: false,
                        checkable: true,
                        selected: e.selected,
                        enabled: e.enabled,
                        has_menu: false,
                        action: e.action.clone(),
                    });
                }
            }
            ToolOption::Choice { id, label, items: choices, .. } => {
                if let Some(e) = choices.iter().find(|e| e.selected).or_else(|| choices.first()) {
                    let icon = (!e.icon.is_empty()).then_some(e.icon).or(item.icon);
                    entries.push(BarItemEntry {
                        author_id: format!("canvas-bar-choice-{id}"),
                        label: label.to_string(),
                        display: e.label.to_string(),
                        icon,
                        icon_only: false,
                        separated: item.separated,
                        accent: false,
                        checkable: false,
                        selected: false,
                        enabled: e.enabled,
                        has_menu: true,
                        action: e.action.clone(),
                    });
                }
            }
            _ => {}
        }
    }
    if entries.is_empty() {
        return None;
    }

    let specs: Vec<CanvasBarControlSpec<'_>> = entries
        .iter()
        .map(|e| CanvasBarControlSpec {
            label: e.display.as_str(),
            icon: e.icon,
            icon_only: e.icon_only,
            separated: e.separated,
            accent: e.accent,
            selected: e.selected,
            enabled: e.enabled,
            has_menu: e.has_menu,
        })
        .collect();
    let natural = measure_canvas_action_bar(theme, bar.label.as_deref(), &specs);
    let bar_rect = if let Some(layout) = pres_layout
        && layout.bounds.width > 0.0
        && layout.bounds.height > 0.0
    {
        bounds_to_rect(layout.bounds)
    } else {
        let mut area = work_area;
        if status.height > 0.0 && status.y < area.y + area.height {
            area.height = (status.y - area.y).max(0.0);
        }
        let (placed, _) = place_canvas_bar(area, &[], None, natural, bar.placement);
        bounds_to_rect(placed)
    };
    if bar_rect.is_empty() {
        return None;
    }

    let owner = ComponentKey::Canvas;
    let declare = out.declares_a11y();
    let mut bar_children = if declare { Vec::with_capacity(entries.len()) } else { Vec::new() };
    let mut bar_a11y_bounds = Rect::ZERO;
    paint_canvas_action_bar(out, theme, bar_rect, bar.label.as_deref(), &specs, glass, |out, idx, r| {
        let entry = &entries[idx];
        let part = OverlayPart::CanvasBarAction {
            index: idx,
            context: bar.context,
            action: entry.action.clone(),
            enabled: entry.enabled,
        };
        let hit = parts.register_hit(mount, part.part_key(), part);
        let bid = NodeId(a11y::CANVAS_BAR_ITEM_BASE + idx as u64);
        let st = out.interaction_for_owned(&owner, &hit, Some(bid));
        out.hit_unconditional_cursor(r, pointer_cursor(entry.enabled), hit);
        if declare {
            out.a11y_owned(None, bid, owner, || {
                let mut node = labeled_node(Role::Button, entry.author_id.clone(), entry.label.clone(), Some(r));
                if entry.checkable {
                    node.set_toggled(toggled(entry.selected));
                }
                set_click_enabled(&mut node, entry.enabled);
                node
            });
            bar_children.push(bid);
            bar_a11y_bounds = a11y::union_non_empty(bar_a11y_bounds, r);
        }
        st
    });
    if !bar_children.is_empty() {
        let bar_label = loc.text(MessageId::NATIVE_COLOR_CANVAS_ACTIONS);
        out.a11y_owned(Some(a11y::WORKSPACE_CONTAINER_NODE_ID), a11y::CANVAS_ACTION_BAR_NODE_ID, owner, || {
            container_node(Role::Toolbar, "canvas-action-bar", bar_label.as_ref(), ak_rect(bar_a11y_bounds), bar_children)
        });
    }
    Some(bar_rect)
}

#[allow(clippy::too_many_arguments)]
fn paint_command_search(
    search: &CommandSearchView, query: &str, loc: &Localizer, wa: Bounds, viewport: [f32; 2],
    theme: &CapyTheme, reg: &mut impl FnMut(OverlayPart) -> LocalHit, out: &mut CapyPaintCtx<'_>,
) {
    let placed = COMMAND_SEARCH_STYLE.placement(viewport, wa, false);
    let default_in = loc.text(MessageId::NATIVE_SEARCH_SEARCH_COMMANDS);
    let input_label = search.parameter.as_ref().map_or(default_in.as_ref(), |p| p.label.as_str());
    let (title, close, results) = (
        loc.text(MessageId::NATIVE_SEARCH_TITLE), loc.text(MessageId::NATIVE_SEARCH_CLOSE_SEARCH),
        loc.text(MessageId::COMMANDS_COMMANDS),
    );
    SearchDialog {
        class: CapyDialog::Search, viewport, card_w: placed.width, card_y: placed.y,
        radius: COMMAND_SEARCH_STYLE.radius as f32, inset: COMMAND_SEARCH_STYLE.inset as f32,
        gap: COMMAND_SEARCH_STYLE.gap as f32, row_h: COMMAND_SEARCH_STYLE.row_height as f32,
        query, dialog_title: title.as_ref(), input_label, close_label: close.as_ref(),
        results_label: results.as_ref(), selected: search.selected,
        show_results: search.parameter.is_none(), result_count: search.results.len(),
        backdrop: reg(OverlayPart::CommandSearchBackdrop), input_hit: reg(OverlayPart::CommandSearchInput),
        close_hit: reg(OverlayPart::CommandSearchClose),
        ids: SearchDialogIds {
            parent: a11y::DRAWING_WORKSPACE_ROOT_NODE_ID, dialog: a11y::COMMAND_BAR_NODE_ID,
            input: a11y::COMMAND_SEARCH_NODE_ID, run: a11y::COMMAND_SEARCH_RUN_NODE_ID,
            close: a11y::COMMAND_SEARCH_CLOSE_NODE_ID, results: a11y::COMMAND_RESULTS_NODE_ID,
            result_base: a11y::COMMAND_RESULT_BASE, dialog_author: "command-bar",
            input_author: "command-search", close_author: "command-search-close",
            results_author: "command-results", result_prefix: "command-result-",
        },
    }.paint(out, theme, |index| {
        let cmd = &search.results[index];
        let hit = reg(OverlayPart::CommandSearchResult { index, id: cmd.id.clone(), enabled: cmd.enabled });
        (cmd.label.as_str(), cmd.enabled, hit)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use crate::host::{AppOutputOp, WorkspaceHost};
    use ctk::MouseButton;
    use ctk_scene::DrawCmd;
    use layer_ui::{
        CommandId, Notice, NoticeAction, Platform, PreparedWorkspace, UiChange, UiLanguage,
        UiSession, UiSnapshot, WorkspaceCapture, WorkspacePreset, regions,
    };

    #[derive(Default)]
    struct TestRenderer;

    impl layer_render::CanvasRenderer for TestRenderer {
        type Error = std::io::Error;
        fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
        fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
        fn set_display_rate(&mut self, _: u32) {}
        fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
        fn prepare_asset(&mut self, _: &layer_core::AssetId, _: layer_render::HostImage<'_>) -> Result<(), Self::Error> { Ok(()) }
        fn release_asset(&mut self, _: &layer_core::AssetId) {}
        fn submit(&mut self, _: layer_render::FramePacket<'_>) -> Result<(), Self::Error> { Ok(()) }
    }

    fn make_session() -> UiSession<TestRenderer> {
        let mut session = UiSession::blank_localized(
            TestRenderer,
            [1400, 900],
            Platform::Gtk,
            Localizer::shared(UiLanguage::English),
        )
        .unwrap();
        let layout = WorkspacePreset::initial(Platform::Gtk, false).layout(Platform::Gtk);
        let capture = WorkspaceCapture::from_template(&layout).unwrap();
        let prepared = PreparedWorkspace::new(capture).unwrap();
        let _ = session.adopt_workspace(prepared).unwrap();
        let _ = session.finish_workspace_startup();
        session
    }

    fn snapshot_of(session: &mut UiSession<TestRenderer>) -> UiSnapshot {
        let change = UiChange { revision: session.state().revision, regions: regions::ALL, ..Default::default() };
        let base = UiSnapshot::from_state(session.state(), change, 0);
        base.publish_session(session, change, 0)
    }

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
            AppOutputOp::Ui(UiAction::Notice { id: 42, accept: true, action: Some(NoticeActionId::NewPaintLayer) })
        )));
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

    #[test]
    fn canvas_action_bar_renders_icon_tiles_avoids_status_and_activates_on_release_inside() {
        let mut session = make_session();
        let _ = session.dispatch(UiAction::Invoke { command: CommandId::SelectAll });
        let _ = session.dispatch(UiAction::Invoke { command: CommandId::TransformSelectionOutline });
        let snap = Arc::new(snapshot_of(&mut session));
        assert!(snap.canvas_bar.is_some());
        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(true);
        host.update_snapshot(Arc::clone(&snap), 0);
        let built = host.build_scene([1400.0, 900.0], 1.0, Some(true), 1_000);
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::GlassPanel { .. })));
        let tree = host.build_accessibility_tree();
        let apply = tree
            .nodes
            .iter()
            .find(|(_, n)| n.author_id() == Some("canvas-bar-apply_transform"))
            .and_then(|(_, n)| n.bounds())
            .expect("canvas-bar-apply_transform bounds");
        let pt = [(apply.x0 + apply.x1) as f32 * 0.5, (apply.y0 + apply.y1) as f32 * 0.5];
        let down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pt, [1400.0, 900.0], 2_000));
        assert!(down.ops.is_empty());
        let up_outside = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [5.0, 5.0], [1400.0, 900.0], 3_000));
        assert!(up_outside.ops.is_empty());
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pt, [1400.0, 900.0], 4_000));
        let up_inside = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pt, [1400.0, 900.0], 5_000));
        assert!(up_inside.ops.iter().any(|op| matches!(op, AppOutputOp::Ui(UiAction::CanvasBarEdit { .. }))));
    }
}
