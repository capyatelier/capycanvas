use accesskit::NodeId;
use ctk::a11y::labeled_node;
use ctk::{
    ActionBar, ActionBarItem, Components, Interaction, KeyPress, LocalHit, MenuCatalog, MenuKeyOutcome,
    ModalDialog, ModalDialogButton, ModalKeyAction, MountId, PointerEvent, PointerPhase, SearchDialog,
    SearchDialogIds, SearchKeyAction, SurfaceTone, ToastBanner, ToastCatalog, Update, classify_modal_key,
    close_menu_popup, hash_key, open_menu_popup, toast_banner_rect,
};
use ctk_scene::Rect;
use layer_ui::{
    ApplicationMenu, Bounds, COMMAND_SEARCH_STYLE, CanvasBarContext, CanvasBarView, CloseDecision,
    CommandSearchAction, CommandSearchView, ContextMenu, Localizer, MessageId, ToolOption, UiAction,
    pending_close_confirm,
};
use layer_ui_kit::metrics::dialog as dm;
use layer_ui_kit::{CapyActionBar, CapyClass, CapyDialog, CapyTheme, CapyToast};

use crate::a11y;
use crate::hit::ComponentKey;
use crate::host::{CapyCtx, CapyEventCtx, HostState, empty_event_ctx};
use crate::panels::{AppIntent, PanelPart};
use crate::popup::{AppPopupKey, active_document_id, menu_sections};
use crate::retained::{
    CHROME_DEP_CANVAS_BAR, CHROME_DEP_COMMAND_SEARCH, CHROME_DEP_HOST, CHROME_DEP_LAYOUT,
    CHROME_DEP_LOCALIZATION, CapyPaintCtx,
};
use crate::scene::CapyComponent;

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
    if f.snapshot.is_none() { return 0; }
    s.generations.stamp_with(
        CHROME_DEP_HOST | CHROME_DEP_CANVAS_BAR | CHROME_DEP_LOCALIZATION,
        (f.viewport.map(f32::to_bits), f.scale.to_bits(), f.colors_fp),
    )
}

pub(crate) fn build_canvas_overlay(ctx: &CapyCtx<'_>, out: &mut CapyPaintCtx<'_>) {
    let (f, s) = (ctx.frame(), ctx.state());
    let Some(snap) = f.snapshot else { return };
    let (theme, loc) = (&f.theme, &snap.settings.localization);
    let mount = s.parts.mount_for(ComponentKey::Canvas);
    let mut parts = s.parts.canvas.borrow_mut();
    parts.clear();
    let mut bounds = Rect::ZERO;
    if let Some(bar) = snap.canvas_bar.as_ref()
        && let Some(r) = paint_canvas_bar(bar, f.viewport, loc, theme, &mut parts, mount, out)
    {
        bounds = bounds.union(r);
        out.record_damage(r);
    }
    let class = if snap.host.host_error.is_some() { CapyToast::Error } else { CapyToast::Info };
    let banner = toast_banner_rect(f.viewport, &theme.toast_style(class, out.tone));
    let msg = snap.host.host_error.as_deref()
        .or_else(|| snap.host.notice.as_ref().map(|n| n.text.as_str()));
    if let Some(message) = msg {
        bounds = bounds.union(banner);
        ToastBanner { class, rect: banner, message }.paint(out, theme);
    }
    if let Some(notice) = snap.host.notice.as_ref() {
        let owner = ComponentKey::Canvas;
        out.a11y_owned(Some(a11y::WORKSPACE_CONTAINER_NODE_ID), a11y::CANVAS_NOTICE_NODE_ID, owner, || {
            labeled_node(accesskit::Role::Status, "canvas-notice", notice.text.as_str(), Some(banner))
        });
        out.a11y_owned(Some(a11y::CANVAS_NOTICE_NODE_ID), a11y::CANVAS_NOTICE_TEXT_NODE_ID, owner, || {
            a11y::label_node("canvas-notice-text", notice.text.as_str(), banner)
        });
    }
    if let Some(err) = snap.host.host_error.as_deref() {
        out.a11y_owned(
            Some(a11y::DRAWING_WORKSPACE_ROOT_NODE_ID), a11y::CANVAS_STATUS_NODE_ID,
            ComponentKey::Canvas, || a11y::label_node("canvas-status", err, banner),
        );
    }
    out.set_base_rect(bounds, false);
}

pub(crate) fn handle_canvas_pointer(
    ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, ev: &PointerEvent,
) -> Update<AppIntent> {
    if ev.phase != PointerPhase::Down { return Update::ignored(); }
    match hit.and_then(|h| ctx.state().parts.resolve_canvas(h)) {
        Some(OverlayPart::CanvasBarAction { context, action, enabled: true }) => {
            let act = UiAction::CanvasBarEdit { context, action: Box::new(action) };
            Update::intent(AppIntent::Ui(act))
        }
        Some(OverlayPart::CanvasBarAction { .. }) => Update::consumed(),
        _ => Update::ignored(),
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
        CHROME_DEP_HOST | CHROME_DEP_COMMAND_SEARCH | CHROME_DEP_LAYOUT | CHROME_DEP_LOCALIZATION,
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
    let mount = s.parts.mount_for(ComponentKey::Popups);
    let mut parts = s.parts.popups.borrow_mut();
    parts.clear();
    let mut reg = |part: OverlayPart| parts.register_hit(mount, part.part_key(), part);
    let mut painted = false;
    if let Some(search) = snap.command_search.as_ref() {
        paint_command_search(search, &s.command_search.query, loc, wa, f.viewport, theme, &mut reg, out);
        painted = true;
    }
    if let Some((id, heading)) = pending_close_confirm(&snap.host.requests) {
        let (spec, save) = (layer_ui::new_document_spec(loc), loc.text(MessageId::COMMON_SAVE));
        let buttons = [
            ModalDialogButton::new(
                spec.cancel.as_ref(), c.control_fill, c.text,
                reg(OverlayPart::CloseConfirmAction { id, decision: CloseDecision::Cancel }),
                a11y::CLOSE_CONFIRM_CANCEL_NODE_ID,
            ),
            ModalDialogButton::new(
                spec.discard.as_ref(), c.destructive_fill, c.destructive,
                reg(OverlayPart::CloseConfirmAction { id, decision: CloseDecision::Discard }),
                a11y::CLOSE_CONFIRM_DISCARD_NODE_ID,
            ),
            ModalDialogButton::new(
                save.as_ref(), c.accent, c.accent_fg,
                reg(OverlayPart::CloseConfirmAction { id, decision: CloseDecision::Save }),
                a11y::CLOSE_CONFIRM_SAVE_NODE_ID,
            ),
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
            ModalDialogButton::new(
                copy.common.keep_open.as_ref(), c.control_fill, c.text,
                reg(OverlayPart::WorkspaceCloseRecoveryAction { discard: false }),
                a11y::WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID,
            ),
            ModalDialogButton::new(
                copy.recovery.close_without_saving.as_ref(), c.destructive_fill, c.destructive,
                reg(OverlayPart::WorkspaceCloseRecoveryAction { discard: true }),
                a11y::WORKSPACE_CLOSE_DISCARD_NODE_ID,
            ),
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
        for index in 0..menu.items.len() {
            let _ = reg(OverlayPart::PopupItem { index });
        }
    }
    if painted { out.set_base_rect(Rect::new(0.0, 0.0, f.viewport[0], f.viewport[1]), false); }
}

pub(crate) fn handle_popups_pointer(
    ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, ev: &PointerEvent,
) -> Update<AppIntent> {
    if ev.phase != PointerPhase::Down { return Update::ignored(); }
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
            Update::intent(AppIntent::Ui(UiAction::CommandSearch { action: CommandSearchAction::Close }))
        }
        Some(OverlayPart::CommandSearchInput) => {
            Update::consumed().with_focus(a11y::COMMAND_SEARCH_NODE_ID)
        }
        Some(OverlayPart::CommandSearchResult { id, enabled: true, .. }) => {
            let s = ctx.state();
            let value = s.snapshot.as_deref().and_then(|sn| sn.command_search.as_ref().as_ref())
                .and_then(|cs| cs.parameter.as_ref()).map(|_| s.command_search.query.clone());
            let act = UiAction::CommandSearch { action: CommandSearchAction::Execute { id, value } };
            Update::intent(AppIntent::Ui(act))
        }
        Some(OverlayPart::CommandSearchResult { .. }) => Update::consumed(),
        _ => Update::ignored(),
    }
}

fn default_menu_style() -> ctk::MenuStyle {
    static STYLE: std::sync::LazyLock<ctk::MenuStyle> = std::sync::LazyLock::new(|| {
        CapyTheme::dark_default().menu_style(CapyClass, SurfaceTone::Opaque, Interaction::NONE)
    });
    *STYLE
}

fn sync_popup_item_parts(state: &HostState) {
    let mount = state.parts.mount_for(ComponentKey::Popups);
    let mut table = state.parts.popups.borrow_mut();
    table.clear();
    let count = state.popups.top_menu().map_or(0, |m| m.items.len());
    for index in 0..count {
        let p = OverlayPart::PopupItem { index };
        let _ = table.register_hit(mount, p.part_key(), p);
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
        let dec = match act {
            ModalKeyAction::Cancel => CloseDecision::Cancel,
            ModalKeyAction::Confirm => CloseDecision::Save,
        };
        return Update::intent(AppIntent::CloseConfirm(id, dec));
    }
    if s.popups.top_menu().is_some() {
        let style = default_menu_style();
        let vp = Rect::new(0.0, 0.0, s.last_viewport[0], s.last_viewport[1]);
        return match s.popups.handle_menu_key(key, &style, vp, now_ns) {
            MenuKeyOutcome::Moved(_) => {
                s.epochs.bump_popup();
                Update::consumed()
            }
            MenuKeyOutcome::OpenedSubmenu
            | MenuKeyOutcome::ClosedSubmenu
            | MenuKeyOutcome::ClosedAll => {
                sync_popup_item_parts(s);
                s.epochs.bump_popup();
                Update::consumed()
            }
            MenuKeyOutcome::Activated { action, .. } => {
                sync_popup_item_parts(s);
                s.epochs.bump_popup();
                let mut upd = Update::consumed();
                if let Some(a) = action { upd.push_intent(AppIntent::Ui(a)); }
                upd
            }
            MenuKeyOutcome::Ignored => Update::consumed(),
        };
    }
    let Some(param) = s.snapshot.as_deref()
        .and_then(|sn| sn.command_search.as_ref().as_ref())
        .map(|c| c.parameter.is_some())
    else { return Update::ignored() };
    let Some(act) = s.command_search.handle_key(key, !param) else { return Update::ignored() };
    let sa = |a| Update::intent(AppIntent::Ui(UiAction::CommandSearch { action: a }));
    match act {
        SearchKeyAction::Back => sa(CommandSearchAction::Back),
        SearchKeyAction::Commit => sa(CommandSearchAction::Commit { text: s.command_search.query.clone() }),
        SearchKeyAction::Move(delta) => sa(CommandSearchAction::Move { delta }),
        SearchKeyAction::QueryEdited => {
            let mut u = Update::consumed();
            if !param {
                u.push_intent(AppIntent::Ui(UiAction::CommandSearch {
                    action: CommandSearchAction::Query { text: s.command_search.query.clone() },
                }));
            }
            u
        }
    }
}

pub(crate) fn is_blend_opener_valid(
    state: &HostState, mounts: &ctk::MountRegistry<ComponentKey>,
    snap: &layer_ui::UiSnapshot, layer_id: u64, opener_mount: MountId,
    document_id: Option<&str>, check_hits: bool,
) -> bool {
    if !mounts.is_live(opener_mount) { return false; }
    if active_document_id(snap).as_deref() != document_id { return false; }
    let tools = &snap.document.layer_tools;
    if !tools.controls.blend || tools.blend_menu.is_none() { return false; }
    if !tools.editing_layer.as_ref().is_some_and(|l| l.id == layer_id) { return false; }
    if check_hits
        && !state.hits.iter().any(|(_, h)| matches!(
            state.parts.resolve_panel(*h),
            Some((_, PanelPart::LayerBlendButton { layer_id: lid, container_mount }))
                if lid == layer_id && container_mount == opener_mount
        ))
    {
        return false;
    }
    true
}

pub(crate) fn is_active_menu_valid(
    state: &HostState, mounts: &ctk::MountRegistry<ComponentKey>,
    snap: &layer_ui::UiSnapshot, check_hits: bool,
) -> bool {
    match state.popups.open_menu_key() {
        None => true,
        Some(AppPopupKey::LayerBlend { document_id, layer_id, opener_mount }) => {
            is_blend_opener_valid(
                state, mounts, snap, *layer_id, *opener_mount, document_id.as_deref(), check_hits,
            )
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
    let style = default_menu_style();
    let opened = open_menu_popup(
        components, state, key, model.title.clone(), menu_sections(model),
        anchor, &style, input_ns, opener, out, empty_event_ctx,
    );
    if opened { sync_popup_item_parts(state); }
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
    open_context_menu(
        components, state, AppPopupKey::Application(menu), model, anchor, input_ns, opener, out,
    )
}

pub(crate) fn open_blend_menu_in(
    components: &mut Components<CapyComponent>, state: &mut HostState, layer_id: u64,
    anchor: Rect, input_ns: u64, opener: Option<(MountId, Option<NodeId>)>,
    out: &mut ctk::WindowOutcome<AppIntent>,
) -> bool {
    let Some(snap) = state.snapshot.clone() else { return false };
    let Some((opener_mount, _)) = opener else { return false };
    let document_id = active_document_id(&snap);
    if !is_blend_opener_valid(
        state, components.mounts(), &snap, layer_id, opener_mount, document_id.as_deref(), true,
    ) {
        return false;
    }
    let Some(model) = snap.document.layer_tools.blend_menu.as_ref() else { return false };
    let key = AppPopupKey::LayerBlend { document_id, layer_id, opener_mount };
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

fn paint_canvas_bar(
    bar: &CanvasBarView, viewport: [f32; 2], loc: &Localizer, theme: &CapyTheme,
    parts: &mut ctk::PartTable<OverlayPart>, mount: MountId, out: &mut CapyPaintCtx<'_>,
) -> Option<Rect> {
    let mut items = Vec::new();
    let mut push = |author_id: String, label: String, display: String, action: UiAction, f: [bool; 4]| {
        let part = OverlayPart::CanvasBarAction { context: bar.context, action, enabled: f[0] };
        let target = parts.register_hit(mount, part.part_key(), part);
        items.push(ActionBarItem {
            author_id, label, display, target,
            enabled: f[0], accent: f[1], checkable: f[2], selected: f[3],
        });
    };
    for item in bar.items.iter().chain(&bar.completion) {
        if let Some(menu) = item.menu {
            if let ToolOption::Action { state, .. } = &item.option {
                let lbl = item.label.to_string();
                let act = UiAction::Invoke { command: state.id };
                push(format!("canvas-bar-menu-{}", menu.id()), lbl.clone(), lbl, act,
                    [state.enabled, item.accent, false, false]);
            }
            continue;
        }
        match &item.option {
            ToolOption::Action { state, checkable, .. } => {
                let disp = if item.label.is_empty() { state.label.as_ref() } else { item.label.as_ref() };
                let aid = format!("canvas-bar-{}", a11y::command_id_slug(state.id));
                let act = UiAction::Invoke { command: state.id };
                push(aid, state.label.to_string(), disp.to_string(), act,
                    [state.enabled, item.accent, *checkable, state.selected]);
            }
            ToolOption::Choice { id, segmented, items: entries, .. } if *segmented => {
                for (i, e) in entries.iter().enumerate() {
                    let lbl = e.label.to_string();
                    push(format!("canvas-bar-choice-{id}-{i}"), lbl.clone(), lbl, e.action.clone(),
                        [e.enabled, false, true, e.selected]);
                }
            }
            ToolOption::Choice { id, label, items: entries, .. } => {
                if let Some(e) = entries.iter().find(|e| e.selected).or_else(|| entries.first()) {
                    push(format!("canvas-bar-choice-{id}"), label.to_string(), e.label.to_string(),
                        e.action.clone(), [e.enabled, false, false, false]);
                }
            }
            _ => {}
        }
    }
    let bar_label = loc.text(MessageId::NATIVE_COLOR_CANVAS_ACTIONS);
    ActionBar {
        class_standard: CapyActionBar::Standard, class_accent: CapyActionBar::Accent, items, viewport,
        parent_id: a11y::WORKSPACE_CONTAINER_NODE_ID, bar_id: a11y::CANVAS_ACTION_BAR_NODE_ID,
        item_base: a11y::CANVAS_BAR_ITEM_BASE, bar_author_id: "canvas-action-bar",
        bar_label: bar_label.as_ref(), owner: ComponentKey::Canvas,
    }.paint(out, theme)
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
        loc.text(MessageId::NATIVE_SEARCH_TITLE),
        loc.text(MessageId::NATIVE_SEARCH_CLOSE_SEARCH),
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
