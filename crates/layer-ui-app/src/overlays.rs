use ctk::paint::{ButtonParent, MountedButton};
use std::sync::Arc;

use accesskit::{NodeId, Role};
use ctk::a11y::{ak_rect, container_node, labeled_button, labeled_node, toggled};
use ctk::{
    Components, Interaction, KeyPress, LocalHit, MenuCatalog, MenuKeyOutcome, ModalDialog,
    ModalDialogButton, ModalKeyAction, MountId, PointerEvent, PointerPhase, SearchDialog,
    SearchDialogIds, SearchKeyAction, SurfaceTone, Update, classify_modal_key,
    button_pointer_update, close_menu_popup, hash_key, open_menu_popup,
};
use ctk_scene::{CursorIcon, Rect};
use layer_ui::{
    ApplicationMenu, Bounds, COMMAND_SEARCH_STYLE, CanvasBarContext, CanvasBarMenuId, CanvasBarView, CloseDecision,
    CommandSearchAction, CommandSearchView, ContextMenu, Localizer, MessageId, NoticeActionId,
    NoticePlacement, UiAction, pending_close_confirm,
};
use layer_ui_kit::components::header::{
    CanvasBarTarget, NoticeActionSpec, canvas_bar_controls, paint_canvas_action_bar,
    paint_canvas_notice, paint_host_error_banner, pointer_cursor,
};
use layer_ui_kit::components::surface::GlassState;
use layer_ui_kit::{
    CapyClass, CapyDialog, CapyTheme, bounds_to_rect, metrics::dialog as dm, rect_to_bounds,
};

use crate::{
    a11y, glass::GlassSurfaceId, hit::ComponentKey,
    host::{CapyCtx, CapyEventCtx, HostState, empty_event_ctx},
    panels::{AppIntent, PanelPart}, popup::{AppPopupKey, active_document_id_str, menu_sections},
    retained::{
        CHROME_DEP_CANVAS_BAR, CHROME_DEP_COMMAND_SEARCH, CHROME_DEP_GLASS, CHROME_DEP_HOST,
        CHROME_DEP_LAYOUT, CHROME_DEP_LOCALIZATION, CHROME_DEP_THEME, CHROME_DEP_WORKSPACE_UPDATE,
        CapyPaintCtx,
    },
    scene::CapyComponent,
};

pub(crate) const NOTICE_TIMEOUT_NS: u64 = 4_000_000_000;
const NOTICE_ACTION_NODE_BASE: u64 = a11y::CANVAS_BAR_ITEM_BASE + 200;
const RESTART_CANVAS_NODE_ID: NodeId = NodeId(a11y::CANVAS_BAR_ITEM_BASE + 300);

#[derive(Clone, Debug, PartialEq)]
pub enum OverlayPart {
    CanvasBarAction { key: u64, context: CanvasBarContext, action: UiAction, enabled: bool },
    CanvasBarMenu { key: u64, context: CanvasBarContext, id: CanvasBarMenuId, enabled: bool },
    NoticeAction { notice_id: u64, action_id: NoticeActionId, enabled: bool },
    RestartCanvas,
    CloseConfirmBackdrop, CloseConfirmAction { id: u32, decision: CloseDecision },
    WorkspaceCloseRecoveryBackdrop, WorkspaceCloseRecoveryAction { discard: bool },
    CommandSearchBackdrop, CommandSearchInput, CommandSearchClose,
    CommandSearchResult(String),
}
impl OverlayPart {
    pub(crate) fn node(&self) -> Option<NodeId> {
        match self {
            Self::CanvasBarAction { .. } | Self::CanvasBarMenu { .. } => Some(ctk::a11y::keyed_node(a11y::CANVAS_BAR_ITEM_BASE, self.part_key())),
            Self::NoticeAction { .. } => Some(ctk::a11y::keyed_node(NOTICE_ACTION_NODE_BASE, self.part_key())),
            Self::RestartCanvas => Some(RESTART_CANVAS_NODE_ID),
            Self::CloseConfirmAction { decision, .. } => Some(match decision {
                CloseDecision::Cancel => a11y::CLOSE_CONFIRM_CANCEL_NODE_ID,
                CloseDecision::Discard => a11y::CLOSE_CONFIRM_DISCARD_NODE_ID,
                CloseDecision::Save => a11y::CLOSE_CONFIRM_SAVE_NODE_ID,
            }),
            Self::WorkspaceCloseRecoveryAction { discard } => Some(if *discard { a11y::WORKSPACE_CLOSE_DISCARD_NODE_ID } else { a11y::WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID }),
            Self::CommandSearchResult(_) => Some(ctk::a11y::keyed_node(a11y::COMMAND_RESULT_BASE, self.part_key())),
            Self::CommandSearchClose => Some(a11y::COMMAND_SEARCH_CLOSE_NODE_ID),
            Self::CommandSearchInput => Some(a11y::COMMAND_SEARCH_NODE_ID),
            _ => None,
        }
    }
    pub fn part_key(&self) -> u64 {
        match self {
            Self::CanvasBarAction { key, .. } | Self::CanvasBarMenu { key, .. } => hash_key((1u8, *key)),
            Self::CloseConfirmBackdrop => hash_key(2u8),
            Self::CloseConfirmAction { id, decision } => hash_key((3u8, *id, std::mem::discriminant(decision))),
            Self::WorkspaceCloseRecoveryBackdrop => hash_key(4u8),
            Self::WorkspaceCloseRecoveryAction { discard } => hash_key((5u8, *discard)),
            Self::CommandSearchBackdrop => hash_key(6u8),
            Self::CommandSearchInput => hash_key(7u8),
            Self::CommandSearchClose => hash_key(8u8),
            Self::CommandSearchResult(id) => hash_key((9u8, id.as_str())),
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
fn open_canvas_menu(state: &HostState) -> Option<CanvasBarMenuId> {
    match state.popups.open_menu_key()? {
        AppPopupKey::CanvasBarMenu { id, .. } => Some(*id),
        _ => None,
    }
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
        (f.viewport.map(f32::to_bits), f.scale.to_bits(), f.colors_fp, f.dark, open_canvas_menu(s)),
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
            snap.canvas_bar_menu(bar.context, CanvasBarMenuId::More).is_some(),
            open_canvas_menu(s),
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
        let mut children = Vec::new();
        if out.declares_a11y() { children.push(a11y::CANVAS_NOTICE_TEXT_NODE_ID); }
        let nr = paint_canvas_notice(out, theme, notice.text.as_str(), &specs, base_notice, glass, |out, idx, btn_rect| {
            let act = &notice.actions[idx];
            let part = OverlayPart::NoticeAction { notice_id: notice.id, action_id: act.id, enabled: act.enabled };
            let nid = part.node().unwrap();
            let hit = parts.register_hit(mount, part.part_key(), part);
            MountedButton { hit, node: nid, cursor: pointer_cursor(act.enabled), enabled: act.enabled }
                .bind(out, owner, btn_rect, ButtonParent::Children(&mut children), || {
                    let mut node = labeled_node(Role::Button, format!("canvas-notice-action-{idx}"), act.label.as_str(), Some(btn_rect));
                    if let Some(reason) = &act.reason { node.set_description(reason.as_str()); }
                    node
                })
        });
        bounds = bounds.union(nr);
        out.a11y_owned(None, a11y::CANVAS_NOTICE_TEXT_NODE_ID, owner, || {
            a11y::label_node("canvas-notice-text", notice.text.as_str(), nr)
        });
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
        let (err_rect, _) = paint_host_error_banner(out, theme, err, restart_label.as_ref(), err_placement, glass, |out, rect| {
            let part = OverlayPart::RestartCanvas;
            let hit = parts.register_hit(mount, part.part_key(), part);
            MountedButton { hit, node: RESTART_CANVAS_NODE_ID, cursor: CursorIcon::Pointer, enabled: true }
                .bind(out, owner, rect, ButtonParent::Node(a11y::DRAWING_WORKSPACE_ROOT_NODE_ID),
                    || labeled_button("restart-canvas", restart_label.as_ref(), rect))
        });
        bounds = bounds.union(err_rect);
        out.a11y_owned(
            Some(a11y::DRAWING_WORKSPACE_ROOT_NODE_ID),
            a11y::CANVAS_STATUS_NODE_ID,
            owner,
            || a11y::label_node("canvas-status", err, err_rect),
        );
    }

    s.parts.put_canvas(mount, parts);
    out.set_base_rect(bounds, false);
}

pub(crate) fn handle_canvas_pointer(
    ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, ev: &PointerEvent, interaction: Interaction,
) -> Update<AppIntent> {
    let state = ctx.state();
    let down = ev.phase == PointerPhase::Down;
    hit.and_then(|hit| state.parts.with_overlay(hit, |part| {
        if down && matches!(part, OverlayPart::CanvasBarAction { enabled: false, .. }
            | OverlayPart::CanvasBarMenu { enabled: false, .. } | OverlayPart::NoticeAction { enabled: false, .. }) {
            return Update::consumed();
        }
        button_pointer_update(ev.phase, interaction.is_hovered(), || {
            canvas_part_intent(state, part, hit).map_or_else(Update::consumed, Update::intent)
        })
    })).unwrap_or_else(|| if down { Update::ignored() } else { Update::ignored().with_release() })
}

pub(crate) fn canvas_part_intent(state: &HostState, part: &OverlayPart, hit: LocalHit) -> Option<AppIntent> {
    let snap = state.snapshot.as_deref()?;
    match part {
        OverlayPart::CanvasBarAction { context, action, enabled: true, .. }
            if snap.canvas_bar_action(*context, action).is_some_and(|state| state.enabled) => {
            Some(AppIntent::Ui(UiAction::CanvasBarEdit { context: *context, action: Box::new(action.clone()) }))
        }
        OverlayPart::CanvasBarMenu { context, id, enabled: true, .. } => {
            let model = snap.canvas_bar_menu(*context, *id)?;
            let rect = state.hits.iter().find_map(|(rect, h)| (*h == hit).then_some(*rect))?;
            Some(AppIntent::OpenContextMenu {
                key: AppPopupKey::CanvasBarMenu { context: *context, id: *id }, model: model.clone(), anchor: rect,
                opener: Some((hit.mount, part.node())),
            })
        }
        OverlayPart::NoticeAction { notice_id, action_id, enabled: true } if snap.host.notice.as_ref()
            .is_some_and(|n| n.id == *notice_id && n.actions.iter().any(|a| a.id == *action_id && a.enabled)) =>
            Some(AppIntent::Ui(UiAction::Notice { id: *notice_id, accept: true, action: Some(*action_id) })),
        OverlayPart::RestartCanvas if snap.host.host_error.is_some() => Some(AppIntent::RestartCanvas),
        _ => None,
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
            s.command_search.editor().map(ctk::InlineTextEditor::paint_key),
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
    if let (Some(search), Some(editor)) = (snap.command_search.as_ref(), s.command_search.editor()) {
        paint_command_search(search, editor, loc, wa, f.viewport, theme, &mut reg, out);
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
    s.parts.put_popups(mount, parts);
    if painted { out.set_base_rect(Rect::new(0.0, 0.0, f.viewport[0], f.viewport[1]), false); }
}

pub(crate) fn handle_popups_pointer(
    ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, ev: &PointerEvent,
) -> Update<AppIntent> {
    if ev.phase != PointerPhase::Down { return Update::ignored(); }
    let state = ctx.state_mut();
    let mut update = hit.and_then(|h| state.parts.with_overlay(h, |p| popup_part_update(state, p))).unwrap_or_else(Update::ignored);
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

fn popup_part_update(state: &HostState, part: &OverlayPart) -> Update<AppIntent> {
    use OverlayPart as P;
    if state.workspace_close_recovery_open {
        return match part {
            P::WorkspaceCloseRecoveryBackdrop => Update::intent(AppIntent::WorkspaceCloseRecovery(false)),
            P::WorkspaceCloseRecoveryAction { discard } => Update::intent(AppIntent::WorkspaceCloseRecovery(*discard)),
            _ => Update::consumed(),
        };
    }
    if let Some((id, _)) = state.pending_close_confirm() {
        return match part {
            P::CloseConfirmBackdrop => Update::intent(AppIntent::CloseConfirm(id, CloseDecision::Cancel)),
            P::CloseConfirmAction { id: painted, decision } if id == *painted => Update::intent(AppIntent::CloseConfirm(id, *decision)),
            _ => Update::consumed(),
        };
    }
    let Some(search) = state.snapshot.as_deref().and_then(|s| s.command_search.as_ref().as_ref()) else { return Update::ignored() };
    match part {
        P::CommandSearchBackdrop | P::CommandSearchClose => Update::intent(AppIntent::Ui(UiAction::CommandSearch { action: CommandSearchAction::Close })),
        P::CommandSearchInput => Update::consumed().with_focus(a11y::COMMAND_SEARCH_NODE_ID),
        P::CommandSearchResult(id) if search.results.iter().any(|r| &r.id == id && r.enabled) => {
            let value = search.parameter.as_ref().map(|_| state.command_search.committed_text());
            Update::intent(AppIntent::Ui(UiAction::CommandSearch { action: CommandSearchAction::Execute { id: id.clone(), value } }))
        }
        _ => Update::consumed(),
    }
}

pub(crate) fn overlay_click(state: &HostState, node: NodeId) -> Option<Update<AppIntent>> {
    state.hits.iter().find_map(|(_, hit)| state.parts.with_overlay(*hit, |part| (part.node() == Some(node)).then(|| {
        match part {
            OverlayPart::CanvasBarAction { .. } | OverlayPart::CanvasBarMenu { .. } | OverlayPart::NoticeAction { .. } | OverlayPart::RestartCanvas =>
                canvas_part_intent(state, part, *hit).map_or_else(Update::consumed, Update::intent),
            _ => popup_part_update(state, part),
        }
    })).flatten())
}

fn menu_style_for_state(state: &HostState, key: Option<&AppPopupKey>) -> ctk::MenuStyle {
    let mut style = state.resolved_theme(None).menu_style(CapyClass, SurfaceTone::Opaque, Interaction::NONE);
    if !matches!(key, Some(AppPopupKey::Application(_) | AppPopupKey::LayerBlend { .. }
        | AppPopupKey::WorkspaceSwitcher | AppPopupKey::DrawingSelector
        | AppPopupKey::HeaderOverflow { .. } | AppPopupKey::CanvasBarMenu { .. })) {
        style.anchor_align = ctk::PlacementAlign::Start;
        style.anchor_gap = 0.0;
    }
    style
}

pub(crate) fn handle_popups_key(
    ctx: &mut CapyEventCtx<'_>, key: &KeyPress, now_ns: u64,
) -> Update<AppIntent> {
    let s = ctx.state_mut();
    if s.workspace_close_recovery_open {
        return classify_modal_key(key).map_or_else(Update::consumed, |_| Update::intent(AppIntent::WorkspaceCloseRecovery(false)));
    }
    if let Some((id, _)) = s.pending_close_confirm() {
        return classify_modal_key(key).map_or_else(Update::consumed, |action| Update::intent(AppIntent::CloseConfirm(id, match action {
            ModalKeyAction::Cancel => CloseDecision::Cancel, ModalKeyAction::Confirm => CloseDecision::Save,
        })));
    }
    if s.popups.top_menu().is_some() {
        let style = menu_style_for_state(s, s.popups.open_menu_key());
        let vp = Rect::new(0.0, 0.0, s.last_viewport[0], s.last_viewport[1]);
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
                if let Some(a) = action { upd.push_intent(AppIntent::Ui(a)); }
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
    Update::intent(AppIntent::Ui(UiAction::CommandSearch { action })).with_ime_changed()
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

fn live_menu_model<'a>(snap: &'a layer_ui::UiSnapshot, key: &AppPopupKey) -> Option<&'a ContextMenu> {
    match key {
        AppPopupKey::Application(menu) => snap.application_menu(*menu),
        AppPopupKey::WorkspaceSwitcher => snap.workspace_switcher_menu.as_deref(),
        AppPopupKey::WorkspaceOptions => snap.workspace_switcher_options.as_deref(),
        AppPopupKey::DrawingSelector => snap.drawing_selector_menu.as_deref(),
        AppPopupKey::CanvasBarMenu { context, id } => snap.canvas_bar_menu(*context, *id),
        AppPopupKey::LayerBlend { .. } => snap.document.layer_tools.blend_menu.as_ref(),
        _ => None,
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
        let current = live_menu_model(snap, key);
        if current == previous.and_then(|old| live_menu_model(old, key)) { return false; }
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
pub(crate) fn close_menu_in(
    components: &mut Components<CapyComponent>, state: &mut HostState, now_ns: u64,
    out: &mut ctk::WindowOutcome<AppIntent>,
) -> bool {
    let closed = close_menu_popup(components, state, now_ns, out, empty_event_ctx);
    if out.glass_changed { state.generations.bump_glass(); }
    closed
}

#[allow(clippy::too_many_arguments)]
fn paint_canvas_bar(
    bar: &CanvasBarView,
    presentation: Option<layer_ui::CanvasBarPresentation>,
    has_more: bool,
    open_menu: Option<CanvasBarMenuId>,
    loc: &Localizer,
    theme: &CapyTheme,
    glass: GlassState,
    parts: &mut ctk::PartTable<OverlayPart>,
    mount: MountId,
    out: &mut CapyPaintCtx<'_>,
) -> Option<Rect> {
    let layout = presentation.filter(|p| p.context == bar.context)?.layout?;
    let bar_rect = bounds_to_rect(layout.bounds);
    if bar_rect.is_empty() { return None; }
    let more = has_more.then(|| loc.text(MessageId::COMMON_MORE));
    let specs = canvas_bar_controls(bar, layout.items, more.as_deref());
    if specs.is_empty() { return None; }

    let owner = ComponentKey::Canvas;
    let declare = out.declares_a11y();
    let mut bar_children = if declare { Vec::with_capacity(specs.len()) } else { Vec::new() };
    let mut bar_a11y_bounds = Rect::ZERO;
    paint_canvas_action_bar(out, theme, bar_rect, bar.label.as_deref(), &specs, glass, |out, idx, r| {
        let entry = &specs[idx];
        let expanded = match entry.target { CanvasBarTarget::Menu(id) => Some(open_menu == Some(id)), _ => None };
        let key = hash_key((bar.context.generation, entry.target.key()));
        let action_part = |action| OverlayPart::CanvasBarAction { key, context: bar.context, action, enabled: entry.enabled };
        let part = match entry.target {
            CanvasBarTarget::Menu(id) => OverlayPart::CanvasBarMenu { key, context: bar.context, id, enabled: entry.enabled },
            CanvasBarTarget::Command(command) => action_part(UiAction::Invoke { command }),
            CanvasBarTarget::Segment { action, .. } => action_part(action.clone()),
        };
        let bid = part.node().unwrap();
        let hit = parts.register_hit(mount, part.part_key(), part);
        let st = MountedButton { hit, node: bid, cursor: pointer_cursor(entry.enabled), enabled: entry.enabled }
            .bind(out, owner, r, ButtonParent::Children(&mut bar_children), || {
                let author = match entry.target {
                    CanvasBarTarget::Command(command) => format!("canvas-bar-{}", a11y::command_id_slug(command)),
                    CanvasBarTarget::Segment { group, index, .. } => format!("canvas-bar-choice-{group}-{index}"),
                    CanvasBarTarget::Menu(CanvasBarMenuId::Named(menu)) => format!("canvas-bar-menu-{}", menu.id()),
                    CanvasBarTarget::Menu(CanvasBarMenuId::Choice(id)) => format!("canvas-bar-choice-{id}"),
                    CanvasBarTarget::Menu(CanvasBarMenuId::More) => "canvas-bar-more".into(),
                };
                let mut node = labeled_node(Role::Button, author, entry.name, Some(r));
                if let Some(reason) = entry.disabled_reason { node.set_description(reason); }
                if let Some(checked) = entry.checked { node.set_toggled(toggled(checked)); }
                if let Some(expanded) = expanded {
                    node.set_has_popup(accesskit::HasPopup::Menu);
                    node.set_expanded(expanded);
                }
                bar_a11y_bounds = a11y::union_non_empty(bar_a11y_bounds, r);
                node
            });
        st.with(Interaction::SELECTED, expanded == Some(true))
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
    search: &CommandSearchView, editor: &ctk::InlineTextEditor, loc: &Localizer, wa: Bounds, viewport: [f32; 2],
    theme: &CapyTheme, reg: &mut impl FnMut(OverlayPart) -> LocalHit, out: &mut CapyPaintCtx<'_>,
) {
    let placed = COMMAND_SEARCH_STYLE.placement(viewport, wa, false);
    let default_in = loc.text(MessageId::NATIVE_SEARCH_SEARCH_COMMANDS);
    let input_label = search.parameter.as_ref().map_or(default_in.as_ref(), |p| p.label.as_str());
    let (title, close, results) = (
        loc.text(MessageId::NATIVE_SEARCH_TITLE), loc.text(MessageId::NATIVE_SEARCH_CLOSE_SEARCH),
        loc.text(MessageId::COMMANDS_COMMANDS),
    );
    let input = reg(OverlayPart::CommandSearchInput);
    out.register_focus(ctk::FocusEntry { node: a11y::COMMAND_SEARCH_NODE_ID, mount: input.mount, part_key: input.part_key,
        scope: ctk::FocusScopeId::ROOT, takes_text: true, takes_space: true });
    SearchDialog {
        class: CapyDialog::Search, viewport, card_w: placed.width, card_y: placed.y,
        radius: COMMAND_SEARCH_STYLE.radius as f32, inset: COMMAND_SEARCH_STYLE.inset as f32,
        gap: COMMAND_SEARCH_STYLE.gap as f32, row_h: COMMAND_SEARCH_STYLE.row_height as f32,
        editor, dialog_title: title.as_ref(), input_label, close_label: close.as_ref(),
        results_label: results.as_ref(), selected: search.selected,
        show_results: search.parameter.is_none(), result_count: search.results.len(),
        backdrop: reg(OverlayPart::CommandSearchBackdrop), input_hit: input,
        close_hit: reg(OverlayPart::CommandSearchClose),
        ids: SearchDialogIds {
            parent: a11y::DRAWING_WORKSPACE_ROOT_NODE_ID, dialog: a11y::COMMAND_BAR_NODE_ID,
            input: a11y::COMMAND_SEARCH_NODE_ID, run: a11y::COMMAND_SEARCH_RUN_NODE_ID,
            close: a11y::COMMAND_SEARCH_CLOSE_NODE_ID, results: a11y::COMMAND_RESULTS_NODE_ID,
            dialog_author: "command-bar",
            input_author: "command-search", close_author: "command-search-close",
            results_author: "command-results", result_prefix: "command-result-",
        },
    }.paint(out, theme, |index| {
        let cmd = &search.results[index];
        let part = OverlayPart::CommandSearchResult(cmd.id.clone());
        let node = part.node().unwrap();
        (cmd.label.as_str(), cmd.enabled, reg(part), node)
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
        CommandId, Notice, NoticeAction, Platform, Theme, PreparedWorkspace, UiChange, UiLanguage,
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

    fn mount_canvas_bar(session: &mut UiSession<TestRenderer>, dark: bool) -> (WorkspaceHost, crate::BuiltScene) {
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
        assert!(up_inside.ops.iter().any(|op| matches!(op, AppOutputOp::Ui(UiAction::CanvasBarEdit { .. }))));
    }
}
