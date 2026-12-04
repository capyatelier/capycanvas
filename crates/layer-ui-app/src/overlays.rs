use ctk::a11y::labeled_node;
use ctk::{
    ActionBar, ActionBarItem, Interaction, KeyPress, LocalHit, MenuCatalog, MenuKeyOutcome,
    ModalDialog, ModalDialogButton, ModalKeyAction, PointerEvent, PointerPhase, SearchDialog,
    SearchDialogIds, SearchKeyAction, SurfaceTone, ToastBanner, ToastCatalog, Update,
    classify_modal_key, hash_key, toast_banner_rect,
};
use ctk_scene::Rect;
use layer_ui::{
    Bounds, COMMAND_SEARCH_STYLE, CanvasBarContext, CanvasBarView, CloseDecision,
    CommandSearchAction, CommandSearchView, Localizer, MessageId, ToolOption, UiAction,
    pending_close_confirm,
};
use layer_ui_kit::metrics::dialog as dialog_metrics;
use layer_ui_kit::{CapyActionBar, CapyClass, CapyDialog, CapyTheme, CapyToast};

use crate::a11y;
use crate::hit::ComponentKey;
use crate::host::{CapyCtx, CapyEventCtx};
use crate::panels::AppIntent;
use crate::popup::AppPopupKey;
use crate::retained::{
    CHROME_DEP_CANVAS_BAR, CHROME_DEP_COMMAND_SEARCH, CHROME_DEP_HOST, CHROME_DEP_LAYOUT,
    CHROME_DEP_LOCALIZATION, CapyPaintCtx,
};

#[derive(Clone, Debug, PartialEq)]
pub enum OverlayPart {
    CanvasBarAction { context: CanvasBarContext, action: UiAction, enabled: bool },
    CloseConfirmBackdrop,
    CloseConfirmAction { id: u32, decision: CloseDecision },
    WorkspaceCloseRecoveryBackdrop,
    WorkspaceCloseRecoveryAction { discard: bool },
    CommandSearchBackdrop,
    CommandSearchInput,
    CommandSearchClose,
    CommandSearchResult { index: usize, id: String, enabled: bool },
    PopupItem { index: usize },
}

impl OverlayPart {
    pub fn part_key(&self) -> u64 {
        match self {
            Self::CanvasBarAction { context, action, .. } => {
                hash_key((1u8, format!("{context:?}"), format!("{action:?}")))
            }
            Self::CloseConfirmBackdrop => hash_key(2u8),
            Self::CloseConfirmAction { id, decision } => {
                hash_key((3u8, *id, std::mem::discriminant(decision)))
            }
            Self::WorkspaceCloseRecoveryBackdrop => hash_key(4u8),
            Self::WorkspaceCloseRecoveryAction { discard } => hash_key((5u8, *discard)),
            Self::CommandSearchBackdrop => hash_key(6u8),
            Self::CommandSearchInput => hash_key(7u8),
            Self::CommandSearchClose => hash_key(8u8),
            Self::CommandSearchResult { index, id, .. } => hash_key((9u8, *index, id.as_str())),
            Self::PopupItem { index } => hash_key((10u8, *index)),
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
    if f.snapshot.is_none() {
        return 0;
    }
    s.generations.stamp_with(
        CHROME_DEP_HOST | CHROME_DEP_CANVAS_BAR | CHROME_DEP_LOCALIZATION,
        (f.viewport.map(f32::to_bits), f.scale.to_bits(), f.colors_fp),
    )
}

pub(crate) fn build_canvas_overlay(ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
    let (f, s) = (ctx.frame(), ctx.state());
    let Some(snapshot) = f.snapshot else { return };
    let (theme, loc) = (&f.theme, &snapshot.settings.localization);
    let mount = s.parts.mount_for(ComponentKey::Canvas);
    let mut parts = s.parts.canvas.borrow_mut();
    parts.clear();
    let mut union_bounds = Rect::ZERO;
    if let Some(bar) = snapshot.canvas_bar.as_ref()
        && let Some(bar_rect) =
            paint_canvas_bar_overlay(bar, f.viewport, loc, theme, &mut parts, mount, out)
    {
        union_bounds = union_bounds.union(bar_rect);
        out.record_damage(bar_rect);
    }
    let toast_class =
        if snapshot.host.host_error.is_some() { CapyToast::Error } else { CapyToast::Info };
    let banner = toast_banner_rect(f.viewport, &theme.toast_style(toast_class, out.tone));
    if let Some(message) = snapshot
        .host
        .host_error
        .as_deref()
        .or_else(|| snapshot.host.notice.as_ref().map(|n| n.text.as_str()))
    {
        union_bounds = union_bounds.union(banner);
        ToastBanner { class: toast_class, rect: banner, message }.paint(out, theme);
    }
    if let Some(notice) = snapshot.host.notice.as_ref() {
        out.a11y_owned(
            Some(a11y::WORKSPACE_CONTAINER_NODE_ID),
            a11y::CANVAS_NOTICE_NODE_ID,
            ComponentKey::Canvas,
            || {
                labeled_node(
                    accesskit::Role::Status,
                    "canvas-notice",
                    notice.text.as_str(),
                    Some(banner),
                )
            },
        );
        out.a11y_owned(
            Some(a11y::CANVAS_NOTICE_NODE_ID),
            a11y::CANVAS_NOTICE_TEXT_NODE_ID,
            ComponentKey::Canvas,
            || a11y::label_node("canvas-notice-text", notice.text.as_str(), banner),
        );
    }
    if let Some(err) = snapshot.host.host_error.as_deref() {
        out.a11y_owned(
            Some(a11y::DRAWING_WORKSPACE_ROOT_NODE_ID),
            a11y::CANVAS_STATUS_NODE_ID,
            ComponentKey::Canvas,
            || a11y::label_node("canvas-status", err, banner),
        );
    }
    out.set_base_rect(union_bounds, false);
}

pub(crate) fn handle_canvas_pointer(
    ctx: &mut CapyEventCtx<'_>,
    hit: Option<LocalHit>,
    event: &PointerEvent,
) -> Update<AppIntent> {
    if event.phase != PointerPhase::Down {
        return Update::ignored();
    }
    match hit.and_then(|h| ctx.state().parts.resolve_canvas(h)) {
        Some(OverlayPart::CanvasBarAction { context, action, enabled: true }) => {
            Update::intent(AppIntent::Ui(UiAction::CanvasBarEdit {
                context,
                action: Box::new(action),
            }))
        }
        Some(OverlayPart::CanvasBarAction { .. }) => Update::consumed(),
        _ => Update::ignored(),
    }
}

pub(crate) fn popups_overlay_visible(ctx: &CapyCtx<'_>) -> bool {
    ctx.state().workspace_close_recovery_open
        || ctx.frame().snapshot.is_some_and(|s| {
            s.command_search.is_some() || pending_close_confirm(&s.host.requests).is_some()
        })
}

pub(crate) fn popups_overlay_fingerprint(ctx: &CapyCtx<'_>) -> u64 {
    let (f, s) = (ctx.frame(), ctx.state());
    s.generations.stamp_with(
        CHROME_DEP_HOST | CHROME_DEP_COMMAND_SEARCH | CHROME_DEP_LAYOUT | CHROME_DEP_LOCALIZATION,
        (
            f.viewport.map(f32::to_bits),
            f.scale.to_bits(),
            f.colors_fp,
            s.workspace.optimistic_layout_key(),
            s.workspace_close_recovery_open,
            s.command_search.query.as_str(),
        ),
    )
}

pub(crate) fn build_popups_overlay(ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
    let (f, s) = (ctx.frame(), ctx.state());
    let Some(snapshot) = f.snapshot else { return };
    let (theme, c, loc) = (&f.theme, &f.theme.palette, &snapshot.settings.localization);
    let work_area = f.resolved.map_or(
        Bounds { x: 0.0, y: 0.0, width: f.viewport[0], height: f.viewport[1] },
        |r| r.work_area,
    );
    let mount = s.parts.mount_for(ComponentKey::Popups);
    let mut parts = s.parts.popups.borrow_mut();
    parts.clear();
    let mut reg = |part: OverlayPart| parts.register_hit(mount, part.part_key(), part);
    let mut painted = false;
    if let Some(search) = snapshot.command_search.as_ref() {
        paint_command_search_overlay(
            search,
            &s.command_search.query,
            loc,
            work_area,
            f.viewport,
            theme,
            &mut reg,
            out,
        );
        painted = true;
    }
    if let Some((req_id, heading)) = pending_close_confirm(&snapshot.host.requests) {
        let (spec, save_label) = (layer_ui::new_document_spec(loc), loc.text(MessageId::COMMON_SAVE));
        let buttons = [
            ModalDialogButton::new(
                spec.cancel.as_ref(),
                c.control_fill,
                c.text,
                reg(OverlayPart::CloseConfirmAction { id: req_id, decision: CloseDecision::Cancel }),
                a11y::CLOSE_CONFIRM_CANCEL_NODE_ID,
            ),
            ModalDialogButton::new(
                spec.discard.as_ref(),
                c.destructive_fill,
                c.destructive,
                reg(OverlayPart::CloseConfirmAction { id: req_id, decision: CloseDecision::Discard }),
                a11y::CLOSE_CONFIRM_DISCARD_NODE_ID,
            ),
            ModalDialogButton::new(
                save_label.as_ref(),
                c.accent,
                c.accent_fg,
                reg(OverlayPart::CloseConfirmAction { id: req_id, decision: CloseDecision::Save }),
                a11y::CLOSE_CONFIRM_SAVE_NODE_ID,
            ),
        ];
        ModalDialog {
            class: CapyDialog::Modal,
            viewport: f.viewport,
            card_w: dialog_metrics::CLOSE_CONFIRM_CARD_WIDTH,
            heading,
            description: spec.unsaved_description.as_ref(),
            backdrop: reg(OverlayPart::CloseConfirmBackdrop),
            buttons: &buttons,
            btn_gap: dialog_metrics::CLOSE_CONFIRM_BTN_GAP,
            root_id: a11y::ROOT_NODE_ID,
            dialog_id: a11y::CLOSE_CONFIRM_DIALOG_NODE_ID,
            focus_id: a11y::CLOSE_CONFIRM_SAVE_NODE_ID,
            owner: ComponentKey::Popups,
        }
        .paint(out, theme);
        painted = true;
    }
    if s.workspace_close_recovery_open {
        let copy = layer_ui::bootstrap_view(loc);
        let buttons = [
            ModalDialogButton::new(
                copy.common.keep_open.as_ref(),
                c.control_fill,
                c.text,
                reg(OverlayPart::WorkspaceCloseRecoveryAction { discard: false }),
                a11y::WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID,
            ),
            ModalDialogButton::new(
                copy.recovery.close_without_saving.as_ref(),
                c.destructive_fill,
                c.destructive,
                reg(OverlayPart::WorkspaceCloseRecoveryAction { discard: true }),
                a11y::WORKSPACE_CLOSE_DISCARD_NODE_ID,
            ),
        ];
        ModalDialog {
            class: CapyDialog::Modal,
            viewport: f.viewport,
            card_w: dialog_metrics::RECOVERY_CARD_WIDTH,
            heading: copy.recovery.workspace_not_saved.as_ref(),
            description: copy.recovery.close_save_failed.as_ref(),
            backdrop: reg(OverlayPart::WorkspaceCloseRecoveryBackdrop),
            buttons: &buttons,
            btn_gap: dialog_metrics::RECOVERY_BTN_GAP,
            root_id: a11y::ROOT_NODE_ID,
            dialog_id: a11y::WORKSPACE_CLOSE_DIALOG_NODE_ID,
            focus_id: a11y::WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID,
            owner: ComponentKey::Popups,
        }
        .paint(out, theme);
        painted = true;
    }
    if painted {
        out.set_base_rect(Rect::new(0.0, 0.0, f.viewport[0], f.viewport[1]), false);
    }
}

pub(crate) fn handle_popups_pointer(
    ctx: &mut CapyEventCtx<'_>,
    hit: Option<LocalHit>,
    event: &PointerEvent,
) -> Update<AppIntent> {
    if event.phase != PointerPhase::Down {
        return Update::ignored();
    }
    match hit.and_then(|h| ctx.state().parts.resolve_popups(h)) {
        Some(OverlayPart::CloseConfirmBackdrop) => ctx.state().pending_close_confirm().map_or_else(
            Update::ignored,
            |(id, _)| Update::intent(AppIntent::CloseConfirm(id, CloseDecision::Cancel)),
        ),
        Some(OverlayPart::CloseConfirmAction { id, decision }) => {
            Update::intent(AppIntent::CloseConfirm(id, decision))
        }
        Some(OverlayPart::WorkspaceCloseRecoveryBackdrop) => {
            Update::intent(AppIntent::WorkspaceCloseRecovery(false))
        }
        Some(OverlayPart::WorkspaceCloseRecoveryAction { discard }) => {
            Update::intent(AppIntent::WorkspaceCloseRecovery(discard))
        }
        Some(OverlayPart::CommandSearchBackdrop | OverlayPart::CommandSearchClose) => {
            Update::intent(AppIntent::Ui(UiAction::CommandSearch {
                action: CommandSearchAction::Close,
            }))
        }
        Some(OverlayPart::CommandSearchInput) => {
            Update::consumed().with_focus(a11y::COMMAND_SEARCH_NODE_ID)
        }
        Some(OverlayPart::CommandSearchResult { id, enabled: true, .. }) => {
            let state = ctx.state();
            let value = state
                .snapshot
                .as_deref()
                .and_then(|s| s.command_search.as_ref().as_ref())
                .and_then(|cs| cs.parameter.as_ref())
                .map(|_| state.command_search.query.clone());
            Update::intent(AppIntent::Ui(UiAction::CommandSearch {
                action: CommandSearchAction::Execute { id, value },
            }))
        }
        Some(OverlayPart::CommandSearchResult { .. }) => Update::consumed(),
        _ => Update::ignored(),
    }
}

pub(crate) fn handle_popups_key(
    ctx: &mut CapyEventCtx<'_>,
    key: &KeyPress,
    now_ns: u64,
) -> Update<AppIntent> {
    let state = ctx.state_mut();
    if state.workspace_close_recovery_open && classify_modal_key(key).is_some() {
        return Update::intent(AppIntent::WorkspaceCloseRecovery(false));
    }
    if let Some((id, _)) = state.pending_close_confirm()
        && let Some(action) = classify_modal_key(key)
    {
        let decision = match action {
            ModalKeyAction::Cancel => CloseDecision::Cancel,
            ModalKeyAction::Confirm => CloseDecision::Save,
        };
        return Update::intent(AppIntent::CloseConfirm(id, decision));
    }
    if state.popups.top_menu().is_some() {
        let active_key = state.popups.open_menu_key().cloned();
        let opener = state.popups.opener();
        let style =
            CapyTheme::dark_default().menu_style(CapyClass, SurfaceTone::Opaque, Interaction::NONE);
        let vp_rect = Rect::new(0.0, 0.0, state.last_viewport[0], state.last_viewport[1]);
        let outcome = state.popups.handle_menu_key(key, &style, vp_rect, now_ns);
        return match outcome {
            MenuKeyOutcome::Moved(_)
            | MenuKeyOutcome::OpenedSubmenu
            | MenuKeyOutcome::ClosedSubmenu => {
                state.epochs.bump_popup();
                Update::consumed()
            }
            MenuKeyOutcome::ClosedAll { restore } => {
                state.epochs.bump_popup();
                let mut upd = Update::consumed();
                if restore
                    && let Some(AppPopupKey::LayerBlend { original_action: Some(orig), .. }) =
                        active_key
                {
                    upd.intents.push(AppIntent::Ui(orig));
                }
                if let Some((mount, Some(node))) = opener
                    && state.parts.is_mount_live(mount)
                {
                    upd = upd.with_focus(node);
                }
                upd
            }
            MenuKeyOutcome::Activated { action, keep_open } => {
                state.epochs.bump_popup();
                let mut upd = Update::consumed();
                if let Some(action) = action {
                    upd.intents.push(AppIntent::Ui(action));
                }
                if !keep_open
                    && let Some((mount, Some(node))) = opener
                    && state.parts.is_mount_live(mount)
                {
                    upd = upd.with_focus(node);
                }
                upd
            }
            MenuKeyOutcome::Ignored => Update::consumed(),
        };
    }
    let Some(entering_param) = state
        .snapshot
        .as_deref()
        .and_then(|s| s.command_search.as_ref().as_ref())
        .map(|s| s.parameter.is_some())
    else {
        return Update::ignored();
    };
    let Some(action) = state.command_search.handle_key(key, !entering_param) else {
        return Update::ignored();
    };
    let search_action =
        |act| Update::intent(AppIntent::Ui(UiAction::CommandSearch { action: act }));
    match action {
        SearchKeyAction::Back => search_action(CommandSearchAction::Back),
        SearchKeyAction::Commit => {
            search_action(CommandSearchAction::Commit { text: state.command_search.query.clone() })
        }
        SearchKeyAction::Move(delta) => search_action(CommandSearchAction::Move { delta }),
        SearchKeyAction::QueryEdited => {
            let mut u = Update::consumed();
            if !entering_param {
                u.intents.push(AppIntent::Ui(UiAction::CommandSearch {
                    action: CommandSearchAction::Query { text: state.command_search.query.clone() },
                }));
            }
            u
        }
    }
}

fn paint_canvas_bar_overlay(
    bar: &CanvasBarView,
    viewport: [f32; 2],
    loc: &Localizer,
    theme: &CapyTheme,
    parts: &mut ctk::PartTable<OverlayPart>,
    mount: ctk::MountId,
    out: &mut CapyPaintCtx<'_>,
) -> Option<Rect> {
    let mut items = Vec::new();
    let mut push_btn = |author_id: String,
                        label: String,
                        display: String,
                        action: UiAction,
                        enabled: bool,
                        accent: bool,
                        checkable: bool,
                        selected: bool| {
        let part = OverlayPart::CanvasBarAction { context: bar.context, action, enabled };
        let target = parts.register_hit(mount, part.part_key(), part);
        items.push(ActionBarItem {
            author_id,
            label,
            display,
            target,
            enabled,
            accent,
            checkable,
            selected,
        });
    };
    for item in bar.items.iter().chain(&bar.completion) {
        if let Some(menu) = item.menu {
            let ToolOption::Action { state, .. } = &item.option else { continue };
            push_btn(
                format!("canvas-bar-menu-{}", menu.id()),
                item.label.to_string(),
                item.label.to_string(),
                UiAction::Invoke { command: state.id },
                state.enabled,
                item.accent,
                false,
                false,
            );
            continue;
        }
        match &item.option {
            ToolOption::Action { state, checkable, .. } => {
                let display = if item.label.is_empty() {
                    state.label.to_string()
                } else {
                    item.label.to_string()
                };
                push_btn(
                    format!("canvas-bar-{}", a11y::command_id_slug(state.id)),
                    state.label.to_string(),
                    display,
                    UiAction::Invoke { command: state.id },
                    state.enabled,
                    item.accent,
                    *checkable,
                    state.selected,
                );
            }
            ToolOption::Choice { id, label, segmented, items: entries, .. } => {
                if *segmented {
                    for (idx, entry) in entries.iter().enumerate() {
                        push_btn(
                            format!("canvas-bar-choice-{id}-{idx}"),
                            entry.label.to_string(),
                            entry.label.to_string(),
                            entry.action.clone(),
                            entry.enabled,
                            false,
                            true,
                            entry.selected,
                        );
                    }
                } else if let Some(entry) =
                    entries.iter().find(|e| e.selected).or_else(|| entries.first())
                {
                    push_btn(
                        format!("canvas-bar-choice-{id}"),
                        label.to_string(),
                        entry.label.to_string(),
                        entry.action.clone(),
                        entry.enabled,
                        false,
                        false,
                        false,
                    );
                }
            }
            _ => {}
        }
    }
    let bar_label = loc.text(MessageId::NATIVE_COLOR_CANVAS_ACTIONS);
    ActionBar {
        class_standard: CapyActionBar::Standard,
        class_accent: CapyActionBar::Accent,
        items,
        viewport,
        parent_id: a11y::WORKSPACE_CONTAINER_NODE_ID,
        bar_id: a11y::CANVAS_ACTION_BAR_NODE_ID,
        item_base: a11y::CANVAS_BAR_ITEM_BASE,
        bar_author_id: "canvas-action-bar",
        bar_label: bar_label.as_ref(),
        owner: ComponentKey::Canvas,
    }
    .paint(out, theme)
}

#[allow(clippy::too_many_arguments)]
fn paint_command_search_overlay(
    search: &CommandSearchView,
    query_text: &str,
    loc: &Localizer,
    work_area: Bounds,
    viewport: [f32; 2],
    theme: &CapyTheme,
    reg: &mut impl FnMut(OverlayPart) -> LocalHit,
    out: &mut CapyPaintCtx<'_>,
) {
    let placed = COMMAND_SEARCH_STYLE.placement(viewport, work_area, false);
    let default_input = loc.text(MessageId::NATIVE_SEARCH_SEARCH_COMMANDS);
    let input_label = search.parameter.as_ref().map_or(default_input.as_ref(), |p| p.label.as_str());
    let dialog_title = loc.text(MessageId::NATIVE_SEARCH_TITLE);
    let close_label = loc.text(MessageId::NATIVE_SEARCH_CLOSE_SEARCH);
    let results_label = loc.text(MessageId::COMMANDS_COMMANDS);
    SearchDialog {
        class: CapyDialog::Search,
        viewport,
        card_w: placed.width,
        card_y: placed.y,
        radius: COMMAND_SEARCH_STYLE.radius as f32,
        inset: COMMAND_SEARCH_STYLE.inset as f32,
        gap: COMMAND_SEARCH_STYLE.gap as f32,
        row_h: COMMAND_SEARCH_STYLE.row_height as f32,
        query: query_text,
        dialog_title: dialog_title.as_ref(),
        input_label,
        close_label: close_label.as_ref(),
        results_label: results_label.as_ref(),
        selected: search.selected,
        show_results: search.parameter.is_none(),
        result_count: search.results.len(),
        backdrop: reg(OverlayPart::CommandSearchBackdrop),
        input_hit: reg(OverlayPart::CommandSearchInput),
        close_hit: reg(OverlayPart::CommandSearchClose),
        ids: SearchDialogIds {
            parent: a11y::DRAWING_WORKSPACE_ROOT_NODE_ID,
            dialog: a11y::COMMAND_BAR_NODE_ID,
            input: a11y::COMMAND_SEARCH_NODE_ID,
            run: a11y::COMMAND_SEARCH_RUN_NODE_ID,
            close: a11y::COMMAND_SEARCH_CLOSE_NODE_ID,
            results: a11y::COMMAND_RESULTS_NODE_ID,
            result_base: a11y::COMMAND_RESULT_BASE,
            dialog_author: "command-bar",
            input_author: "command-search",
            close_author: "command-search-close",
            results_author: "command-results",
            result_prefix: "command-result-",
        },
    }
    .paint(out, theme, |idx| {
        let cmd = &search.results[idx];
        (
            cmd.label.as_str(),
            cmd.enabled,
            reg(OverlayPart::CommandSearchResult {
                index: idx,
                id: cmd.id.clone(),
                enabled: cmd.enabled,
            }),
        )
    });
}
