use super::{CanvasBarTarget, canvas_bar_controls, paint_canvas_action_bar,
    paint_canvas_notice, paint_host_error_banner, pointer_cursor};
use super::ids as a11y;
use super::mounted::{ChromeMount, ChromeControl};
use ctk::paint::ButtonParent;
use accesskit::{NodeId, Role};
use ctk::a11y::{ak_rect, container_node, labeled_button, labeled_node, toggled};
use ctk::{Interaction, LocalHit, ModalDialog, ModalDialogButton, MountId, PaintCtx, SearchDialog, SearchDialogIds, hash_key};
use ctk_scene::{CursorIcon, Rect};
use layer_ui::{Bounds, COMMAND_SEARCH_STYLE, CanvasBarContext, CanvasBarMenuId, CanvasBarView, CloseDecision,
    CommandSearchView, Localizer, MessageId, NoticeActionId, NoticePlacement};
use crate::components::surface::GlassState;
use crate::{CapyDialog, CapyTheme, bounds_to_rect, metrics::dialog as dm, rect_to_bounds};

const NOTICE_ACTION_NODE_BASE: u64 = a11y::CANVAS_BAR_ITEM_BASE + 200;
const RESTART_CANVAS_NODE_ID: NodeId = NodeId(a11y::CANVAS_BAR_ITEM_BASE + 300);

#[derive(Clone, Debug, PartialEq)]
pub enum OverlayPart<A> {
    CanvasBarAction { key: u64, context: CanvasBarContext, action: A, enabled: bool },
    CanvasBarMenu { key: u64, context: CanvasBarContext, id: CanvasBarMenuId, enabled: bool },
    NoticeAction { notice_id: u64, action_id: NoticeActionId, enabled: bool },
    RestartCanvas,
    CloseConfirmBackdrop, CloseConfirmAction { id: u32, decision: CloseDecision },
    WorkspaceCloseRecoveryBackdrop, WorkspaceCloseRecoveryAction { discard: bool },
    CommandSearchBackdrop, CommandSearchInput, CommandSearchClose,
    CommandSearchResult(String),
}
impl<A> OverlayPart<A> {
    pub fn node(&self) -> Option<NodeId> {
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

impl<A> ChromeControl for OverlayPart<A> {
    fn key(&self) -> u64 { self.part_key() }
    fn focus_node(&self) -> Option<NodeId> { self.node() }
}

pub struct CanvasOverlayView<'a> {
    pub theme: &'a CapyTheme,
    pub loc: &'a Localizer,
    pub glass: GlassState,
    pub notice: Option<&'a layer_ui::Notice>,
    pub error: Option<&'a str>,
    pub placement: NoticePlacement,
    pub bar: Option<&'a CanvasBarView>,
    pub presentation: Option<layer_ui::CanvasBarPresentation>,
    pub has_more: bool,
    pub open_menu: Option<CanvasBarMenuId>,
}

pub fn mount_canvas_overlay<O: Copy + Eq + std::hash::Hash, A>(
    out: &mut PaintCtx<'_, LocalHit, O>, owner: O, mount: MountId, view: CanvasOverlayView<'_>, bind: impl Fn(CanvasBarContext, CanvasBarTarget<'_>, bool) -> OverlayPart<A>,
) -> ctk::PartTable<OverlayPart<A>> {
    let (loc, theme, glass) = (view.loc, view.theme, view.glass);
    let mut controls = ChromeMount::new(owner, mount);
    let mut bounds = Rect::ZERO;
    let bar_rect = view.bar.and_then(|bar| paint_canvas_bar(out, &mut controls, bar, &view, bind));
    if let Some(r) = bar_rect {
        bounds = bounds.union(r);
        out.record_damage(r);
    }

    let base_notice = view.placement.above(bar_rect.map(rect_to_bounds));
    let notice_rect = view.notice.map(|notice| {
        let mut children = Vec::new();
        if out.declares_a11y() { children.push(a11y::CANVAS_NOTICE_TEXT_NODE_ID); }
        let nr = paint_canvas_notice(out, theme, notice.text.as_str(), &notice.actions, base_notice, glass, |out, idx, btn_rect| {
            let act = &notice.actions[idx];
            let part = OverlayPart::NoticeAction { notice_id: notice.id, action_id: act.id, enabled: act.enabled };
            controls.button(part, pointer_cursor(act.enabled), act.enabled)
                .bind(out, owner, btn_rect, ButtonParent::Children(&mut children), || {
                    let mut node = labeled_node(Role::Button, format!("canvas-notice-action-{idx}"), act.label.as_str(), Some(btn_rect));
                    if let Some(reason) = &act.reason { node.set_description(reason.as_str()); }
                    node
                })
        });
        bounds = bounds.union(nr);
        out.a11y_owned(None, a11y::CANVAS_NOTICE_TEXT_NODE_ID, owner, || {
            ctk::a11y::label_node("canvas-notice-text", notice.text.as_str(), nr)
        });
        out.a11y_owned(Some(a11y::WORKSPACE_CONTAINER_NODE_ID), a11y::CANVAS_NOTICE_NODE_ID, owner, || {
            let mut node = container_node(Role::Status, "canvas-notice", notice.name.as_str(), ak_rect(nr), children);
            node.set_description(notice.text.as_str());
            node
        });
        nr
    });

    if let Some(err) = view.error {
        let err_placement = base_notice.above_notice(notice_rect.map(rect_to_bounds));
        let restart_label = layer_ui::bootstrap_view(loc).restart_canvas;
        let (err_rect, _) = paint_host_error_banner(out, theme, err, restart_label.as_ref(), err_placement, glass, |out, rect| {
            controls.button(OverlayPart::RestartCanvas, CursorIcon::Pointer, true)
                .bind(out, owner, rect, ButtonParent::Node(a11y::DRAWING_WORKSPACE_ROOT_NODE_ID),
                    || labeled_button("restart-canvas", restart_label.as_ref(), rect))
        });
        bounds = bounds.union(err_rect);
        out.a11y_owned(
            Some(a11y::DRAWING_WORKSPACE_ROOT_NODE_ID),
            a11y::CANVAS_STATUS_NODE_ID,
            owner,
            || ctk::a11y::label_node("canvas-status", err, err_rect),
        );
    }

    out.set_base_rect(bounds, false);
    controls.parts
}

pub struct DialogView<'a> {
    pub area: Bounds,
    pub viewport: [f32; 2],
    pub search: Option<(&'a CommandSearchView, &'a ctk::InlineTextEditor)>,
    pub pending: Option<(u32, String)>,
    pub recovery: bool,
}

pub fn mount_dialogs<O: Copy + Eq + std::hash::Hash, A>(
    out: &mut PaintCtx<'_, LocalHit, O>, owner: O, mount: MountId, loc: &Localizer, theme: &CapyTheme, view: DialogView<'_>,
) -> ctk::PartTable<OverlayPart<A>> {
    let mut controls = ChromeMount::new(owner, mount);
    let viewport = view.viewport;
    if let Some(search) = view.search { paint_command_search(out, &mut controls, search, &view, loc, theme); }
    let c = &theme.palette;
    let mut modal = |width, gap, heading: &str, description: &str, backdrop, dialog_id, buttons: &[ModalDialogButton<'_, LocalHit>], default: usize| {
        ModalDialog { class: CapyDialog::Modal, viewport, card_w: width, btn_gap: gap,
            heading, description, backdrop, focus_id: buttons[default].a11y_id,
            buttons, root_id: a11y::ROOT_NODE_ID, dialog_id, owner,
        }.paint(out, theme);
    };
    if let Some((id, heading)) = view.pending.as_ref() {
        let spec = layer_ui::new_document_spec(loc);
        let act = |decision| OverlayPart::CloseConfirmAction { id: *id, decision };
        modal(dm::CLOSE_CONFIRM_CARD_WIDTH, dm::CLOSE_CONFIRM_BTN_GAP, heading, spec.unsaved_description.as_ref(),
            controls.hit(OverlayPart::CloseConfirmBackdrop), a11y::CLOSE_CONFIRM_DIALOG_NODE_ID, &[
                button(&mut controls, spec.cancel.as_ref(), c.control_fill, c.text, act(CloseDecision::Cancel)),
                button(&mut controls, spec.discard.as_ref(), c.destructive_fill, c.destructive, act(CloseDecision::Discard)),
                button(&mut controls, loc.text(MessageId::COMMON_SAVE).as_ref(), c.accent, c.accent_fg, act(CloseDecision::Save)),
            ], 2);
    }
    if view.recovery {
        let copy = layer_ui::bootstrap_view(loc);
        modal(dm::RECOVERY_CARD_WIDTH, dm::RECOVERY_BTN_GAP, copy.recovery.workspace_not_saved.as_ref(),
            copy.recovery.close_save_failed.as_ref(), controls.hit(OverlayPart::WorkspaceCloseRecoveryBackdrop), a11y::WORKSPACE_CLOSE_DIALOG_NODE_ID, &[
                button(&mut controls, copy.common.keep_open.as_ref(), c.control_fill, c.text, OverlayPart::WorkspaceCloseRecoveryAction { discard: false }),
                button(&mut controls, copy.recovery.close_without_saving.as_ref(), c.destructive_fill, c.destructive, OverlayPart::WorkspaceCloseRecoveryAction { discard: true }),
            ], 0);
    }
    if view.search.is_some() || view.pending.is_some() || view.recovery {
        out.set_base_rect(Rect::new(0.0, 0.0, viewport[0], viewport[1]), false);
    }
    controls.parts
}

fn button<'a, O: Copy, A>(controls: &mut ChromeMount<O, OverlayPart<A>>, label: &'a str, fill: ctk_scene::Color,
    text: ctk_scene::Color, part: OverlayPart<A>) -> ModalDialogButton<'a, LocalHit> {
    let node = part.node().expect("modal action");
    ModalDialogButton::new(label, fill, text, controls.hit(part), node)
}

fn paint_canvas_bar<O: Copy + Eq + std::hash::Hash, A>(
    out: &mut PaintCtx<'_, LocalHit, O>, controls: &mut ChromeMount<O, OverlayPart<A>>,
    bar: &CanvasBarView, view: &CanvasOverlayView<'_>, bind: impl Fn(CanvasBarContext, CanvasBarTarget<'_>, bool) -> OverlayPart<A>,
) -> Option<Rect> {
    let (owner, loc, theme, glass) = (controls.owner, view.loc, view.theme, view.glass);
    let layout = view.presentation.filter(|p| p.context == bar.context)?.layout?;
    let bar_rect = bounds_to_rect(layout.bounds);
    if bar_rect.is_empty() { return None; }
    let more = view.has_more.then(|| loc.text(MessageId::COMMON_MORE));
    let specs = canvas_bar_controls(bar, layout.items, more.as_deref());
    if specs.is_empty() { return None; }


    let declare = out.declares_a11y();
    let mut bar_children = if declare { Vec::with_capacity(specs.len()) } else { Vec::new() };
    let mut bar_a11y_bounds = Rect::ZERO;
    paint_canvas_action_bar(out, theme, bar_rect, bar.label.as_deref(), &specs, glass, |out, idx, r| {
        let entry = &specs[idx];
        let expanded = match entry.target { CanvasBarTarget::Menu(id) => Some(view.open_menu == Some(id)), _ => None };
        let part = bind(bar.context, entry.target, entry.enabled);
        let key = part.part_key();
        let st = controls.button(part, pointer_cursor(entry.enabled), entry.enabled)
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
                bar_a11y_bounds = ctk::a11y::union_non_empty(bar_a11y_bounds, r);
                node
            });
        (st.with(Interaction::SELECTED, expanded == Some(true)), key)
    });
    if !bar_children.is_empty() {
        let bar_label = loc.text(MessageId::NATIVE_COLOR_CANVAS_ACTIONS);
        out.a11y_owned(Some(a11y::WORKSPACE_CONTAINER_NODE_ID), a11y::CANVAS_ACTION_BAR_NODE_ID, owner, || {
            container_node(Role::Toolbar, "canvas-action-bar", bar_label.as_ref(), ak_rect(bar_a11y_bounds), bar_children)
        });
    }
    Some(bar_rect)
}

fn paint_command_search<O: Copy + Eq + std::hash::Hash, A>(
    out: &mut PaintCtx<'_, LocalHit, O>, controls: &mut ChromeMount<O, OverlayPart<A>>,
    (search, editor): (&CommandSearchView, &ctk::InlineTextEditor), view: &DialogView<'_>, loc: &Localizer, theme: &CapyTheme,
) {
    let viewport = view.viewport;
    let placed = COMMAND_SEARCH_STYLE.placement(viewport, view.area, false);
    let default_in = loc.text(MessageId::NATIVE_SEARCH_SEARCH_COMMANDS);
    let input_label = search.parameter.as_ref().map_or(default_in.as_ref(), |p| p.label.as_str());
    let (title, close, results) = (
        loc.text(MessageId::NATIVE_SEARCH_TITLE), loc.text(MessageId::NATIVE_SEARCH_CLOSE_SEARCH),
        loc.text(MessageId::COMMANDS_COMMANDS),
    );
    let input = controls.hit(OverlayPart::CommandSearchInput);
    ctk::paint::MountedFocus::Text.register(out, controls.owner, input, a11y::COMMAND_SEARCH_NODE_ID);
    SearchDialog {
        class: CapyDialog::Search, viewport, card_w: placed.width, card_y: placed.y,
        radius: COMMAND_SEARCH_STYLE.radius as f32, inset: COMMAND_SEARCH_STYLE.inset as f32,
        gap: COMMAND_SEARCH_STYLE.gap as f32, row_h: COMMAND_SEARCH_STYLE.row_height as f32,
        editor, dialog_title: title.as_ref(), input_label, close_label: close.as_ref(),
        results_label: results.as_ref(), selected: search.selected,
        show_results: search.parameter.is_none(), result_count: search.results.len(),
        backdrop: controls.hit(OverlayPart::CommandSearchBackdrop), input_hit: input,
        close_hit: controls.hit(OverlayPart::CommandSearchClose),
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
        (cmd.label.as_str(), cmd.enabled, controls.hit(part), node)
    });
}
