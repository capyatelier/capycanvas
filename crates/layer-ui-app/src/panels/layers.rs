use std::{collections::BTreeSet, sync::Arc};

use accesskit::{NodeId, Role};
use ctk::a11y::{labeled_node};
use ctk::{
    GestureAxis,
    ImeCursorState, ImeEvent, TextField, TextFieldEvent, Interaction, KeyPress, PointerEvent, PointerPhase, ScrollAreaKey,
    ScrollView, SwipeReveal, Update, VirtualList, allows_drag_scroll,
    hash_key, in_scroll_hit_range, swipe_progress,
};
use ctk_scene::{CursorIcon, Rect};
use layer_ui::{
    ContextMenu, LayerAction, LayerDropBand, LayerDropHint, LayerDropProbe, LayerDropSurface,
    LayerEditTarget, LayerFooterButton, LayerState, LayerSwipePolicy, MessageId, NumericControl,
    PaperPickerAction, PointerKind, SelectionAction, UiAction, UiSnapshot,
};
use layer_ui_kit::components::{charts::paint_flat_icon_button, controls::paint_panel_menu};
use layer_ui_kit::components::layer_row::{
    LayerFooterSlots, LayerHeaderSlots, LayerRowSemantics, LayerRowControl, LayerRowInteraction, LayerRowView,
    layer_swipe_tone, paint_add_paper_row, paint_layer_connections_mode, paint_layer_drag_ghost, paint_layer_drop_hint,
    paint_layer_footer_button, paint_layer_row_frame,
};
use layer_ui_kit::components::swipe::SwipeTray;
use layer_ui_kit::metrics::layers::*;
use layer_ui_kit::components::panel_layout::LayerPanelLayout;

use crate::a11y::{
    LAYER_BLEND_NODE_ID, LAYER_DELETE_NODE_ID, LAYER_NEW_NODE_ID, LAYER_RENAME_NODE_ID,
    LAYERS_LIST_NODE_ID, layer_row_node_id,
};
use crate::panels::{
    AppIntent, NumericPanelControls, PanelEvent, PanelEventCtx, PanelSliderGroup,
    PanelModule, PanelPart, cancel_slider_group,
    handle_scrollbar_pointer, handle_slider_group_pointer, bind_context_menu, handle_menu_pointer, PanelButtonOptions,
};
use crate::popup::active_document_id_str;
use crate::property_nodes::PropertyTarget;
use crate::{
    SliderId, inventory::ElementKind,
    panel_ctx::PanelContentContext,
    targets::{A11yBinding, hit_test_layer_row_scrolled},
};

pub const LAYER_THUMB_POOL_CAPACITY: usize = 96;

pub(crate) fn footer_more_key() -> u64 { hash_key((9u8, 0u64)) }
fn drop_target_at(ctx: &PanelEventCtx<'_>, source: u64, pos: [f32; 2]) -> Option<(u64, f32, LayerDropSurface)> {
    let (id, geometry) = hit_test_layer_row_scrolled(ctx.hits, ctx.parts, ctx.panel_mount, pos, ctx.scroll_offsets)?;
    if id == source { return None; }
    let fraction = ((pos[1] - geometry.row.y) / geometry.row.height.max(1.0)).clamp(0.0, 1.0);
    let surface = if geometry.thumb.contains(pos) { LayerDropSurface::Thumbnail } else { LayerDropSurface::Row };
    Some((id, fraction, surface))
}

fn eye_target_at(ctx: &PanelEventCtx<'_>, document: u64, pos: [f32; 2]) -> Option<u64> {
    ctx.hits.hit_test_scrolled_with(pos, ctx.scroll_offsets, |_, _, hit, _, _| (hit.mount == ctx.panel_mount).then(||
        ctx.parts.with_panel(*hit, |_, part| match part {
            PanelPart::Action { key, action } => match action.unscoped() {
                UiAction::Layer { action: LayerAction::Visibility { id, .. } }
                    if *id != 0 && *key == row_control_key(document, *id, LayerRowControl::Visibility) => Some(*id),
                _ => None,
            },
            _ => None,
        }).flatten()).flatten())
}

pub(crate) fn mask_action_key(document: u64, id: u64) -> u64 { hash_key((3u8, document, id)) }
pub(crate) fn sel_action_key(document: u64, id: u64) -> u64 { hash_key((5u8, document, id)) }

fn row_action_control(action: &UiAction) -> Option<(u64, LayerRowControl)> {
    use LayerRowControl as C;
    match action.unscoped() {
        UiAction::Layer { action: LayerAction::Visibility { id, .. } } => Some((*id, C::Visibility)),
        UiAction::Layer { action: LayerAction::ToggleSelection { id } } => Some((*id, C::Selection)),
        UiAction::Layer { action: LayerAction::Select { id, mask } } => Some((*id, if *mask { C::Mask } else { C::Paper })),
        UiAction::PaperPicker { action: PaperPickerAction::Open { layer } } => Some((*layer, C::Paper)),
        UiAction::Layer { action: LayerAction::LinkMask { id, .. } } => Some((*id, C::Link)),
        UiAction::Selection { action: SelectionAction::LoadLayer { id, .. } } => Some((*id, C::Load)),
        _ => None,
    }
}

fn row_control_claims(part: &PanelPart, document: u64) -> bool {
    match part {
        PanelPart::LayerRow { document: claimed, .. } | PanelPart::LayerFooterMore { document: claimed, .. } | PanelPart::LayerSwipeAction { document: claimed, .. } => *claimed == document,
        PanelPart::Action { key, action } => row_action_control(action).is_none_or(|(id, control)| *key == row_control_key(document, id, control)),
        _ => true,
    }
}

pub(crate) fn row_control_is_live(part: &PanelPart, snapshot: &UiSnapshot) -> bool {
    if !row_control_claims(part, snapshot.document.document_file.epoch) { return false; }
    let row = |id| snapshot.document.layers.iter().find(|l| l.id == id);
    match part {
        PanelPart::LayerSwipeAction { document, id, key, action, .. } => matches!(
            action.unscoped(),
            UiAction::Layer { action } if row(*id).is_some_and(|l| l.swipe_actions.iter().any(|a| a.enabled && a.action == *action && *key == swipe_action_key(*document, *id, a.id)))
        ),
        PanelPart::LayerRow { id, .. } => row(*id).is_some(),
        PanelPart::Action { action, .. } => row_action_control(action).is_none_or(|(id, control)|
            row(id).and_then(|l| control.action(l)).as_ref() == Some(action.unscoped())),
        _ => true,
    }
}

fn swipe_action_key(document: u64, id: u64, action: &str) -> u64 { hash_key((1u8, document, id, action)) }

struct EyeSweep { press: ctk::PressId, document: u64, first: u64, value: bool, swept: bool, visited: BTreeSet<u64> }

#[derive(Clone, Copy, PartialEq, Eq)]
enum RowMotion { Tap, Swipe, Reorder }

struct LayerRowDrag {
    document: u64,
    revision: u64,
    working_generation: u64,
    contact: u64,
    workspace: Option<String>,
    id: u64,
    thumbnail_rect: Rect,
    title_rect: Rect,
    drag: ctk::DirectDrag<u64>,
    swipe: LayerSwipePolicy,
    swipe_origin: f32,
    swipe_rest: f32,
    can_reorder: bool,
    prefer_drag: bool,
    right_swipe: Option<LayerAction>,
    tap_action: Option<(u64, UiAction)>,
    motion: RowMotion,
    preview: Option<LayerDropProbe>,
    hint: Option<LayerDropHint>,
}
impl LayerRowDrag {
    fn owner_hint(&self, snapshot: &UiSnapshot) -> Option<LayerDropHint> {
        let probe = self.preview.as_ref()?;
        if self.motion != RowMotion::Reorder
            || !probe.matches_context(snapshot.document.document_file.epoch, snapshot.document.document_file.revision,
                snapshot.layout.workspace_id.as_deref()) { return None; }
        snapshot.layer_drop_receipt.as_ref().filter(|r| r.probe == *probe).and_then(|r| r.hint)
    }
}

struct RenameTransition {
    target: Option<u64>,
    committed: Option<(u64, String)>,
}

struct InlineRename {
    node: NodeId,
    document: u64,
    active: Option<u64>,
    field: TextField,
    pending: ctk::OptimisticValue<RenameTransition>,
}

impl InlineRename {
    fn new(node: NodeId) -> Self {
        Self { node, document: 0, active: None, field: TextField::default(), pending: ctk::OptimisticValue::new() }
    }
    fn node(&self) -> NodeId { self.node }
    fn is_active(&self) -> bool { self.active.is_some() }
    fn is_pending(&self) -> bool { self.pending.is_pending() }
    fn is_selected_by(&self, event: &PointerEvent) -> bool { event.belongs_to(self.field.press_id()) }
    fn revision(&self) -> u64 { self.field.revision() }
    fn editor(&self) -> Option<(u64, &TextField)> {
        Some((self.active?, &self.field)).filter(|(_, field)| field.is_open())
    }
    fn committed(&self) -> Option<(u64, &str)> {
        self.pending.get()?.committed.as_ref().map(|(id, name)| (*id, name.as_str()))
    }
    fn active_editor(&self, node: NodeId) -> Option<&TextField> {
        Some(&self.field).filter(|field| field.focused_by(Some(node)))
    }
    fn ime_state(&mut self) -> Option<ImeCursorState> { self.field.ime_state() }
    fn set_scale(&mut self, scale: f32) { self.field.set_scale(scale); }
    fn place(&self, rect: Option<Rect>) { self.field.place(rect); }
    fn set_text(&mut self, text: &str) { let _ = self.field.set_text(text); }
    fn sync_box(&mut self) { self.field.sync(); }
    fn pointer(&mut self, event: &PointerEvent, inside: bool) -> Update<AppIntent> {
        self.field.pointer(event, inside).flat_map(|_| Update::ignored())
    }
    fn ime(&mut self, ime: &ImeEvent) -> Update<AppIntent> {
        self.field.ime(ime).flat_map(|_| Update::ignored())
    }
    fn arm_ack(&mut self, target: Option<u64>, ack_floor: u64) -> bool {
        if self.pending.get().is_none_or(|p| p.target != target) { return false; }
        self.pending.arm_ack(ack_floor)
    }
    fn start(&mut self, id: u64, snapshot: Option<&UiSnapshot>, scale: f32, optimistic: bool) {
        let init = self.committed().filter(|(cid, _)| *cid == id).map(|(_, name)| name.to_owned())
            .or_else(|| snapshot.and_then(|s| s.document.layers.iter().find(|l| l.id == id)).map(|l| l.label.clone()))
            .unwrap_or_default();
        self.document = snapshot.map_or(0, |s| s.document.document_file.epoch);
        self.active = Some(id);
        self.field.set_node(self.node);
        self.field.open(&init, RENAME_FONT_SIZE, scale);
        if optimistic {
            self.pending.set(RenameTransition { target: Some(id), committed: None }, None);
        }
    }
    fn finish(&mut self, id: u64, name: Option<&str>) -> Update<AppIntent> {
        let document = self.document;
        self.active = None;
        self.document = 0;
        self.field.close();
        let trimmed = name.map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
        let (committed, action) = match trimmed {
            Some(label) => (Some((id, label.clone())), LayerAction::Rename { id, name: label }),
            None => (None, LayerAction::CancelRename),
        };
        self.pending.set(RenameTransition { target: None, committed }, None);
        Update::intent(layer_scoped_msg(LayerEditTarget::rename(document, id), action)).with_rebuild().with_ime_changed()
    }
    fn commit_on_focus_lost(&mut self) -> Update<AppIntent> {
        let Some(id) = self.active else { return Update::ignored() };
        let Some(TextFieldEvent::Blurred(text)) = self.field.blur(self.node).into_intents().next() else { return Update::ignored() };
        let mut upd = self.finish(id, Some(&text));
        upd.consumed = false;
        upd
    }
    fn key(&mut self, key: &KeyPress, focused: Option<NodeId>) -> Update<AppIntent> {
        let Some(id) = self.active else { return Update::ignored() };
        if !self.field.focused_by(focused.or(Some(self.node))) { return Update::ignored(); }
        self.field.key(key).flat_map(|edited| match edited {
            TextFieldEvent::Submitted(text) => self.finish(id, Some(&text)),
            TextFieldEvent::Cancelled => self.finish(id, None),
            _ => Update::ignored(),
        })
    }
    fn clear(&mut self) -> bool {
        let had = self.active.is_some() | self.pending.clear();
        self.active = None;
        self.document = 0;
        self.field.close();
        had
    }
    fn reconcile(&mut self, snapshot: &UiSnapshot, scale: f32, allow_rename: bool) -> bool {
        self.field.set_scale(scale);
        if !allow_rename {
            return self.clear();
        }
        let had_committed = self.committed().is_some();
        let cleared = self.pending.reconcile(snapshot.acked_action_seq);
        if self.pending.is_pending() {
            self.field.sync();
            return false;
        }
        let mut changed = cleared && had_committed;
        match snapshot.document.layer_tools.rename_layer {
            Some(id) => {
                if self.active != Some(id) || self.document != snapshot.document.document_file.epoch {
                    self.start(id, Some(snapshot), scale, false);
                    changed = true;
                }
            }
            None if self.active.is_some() => {
                self.clear();
                changed = true;
            }
            None => {}
        }
        self.field.sync();
        changed
    }
}

pub struct LayersPanel {
    pub(crate) sliders: PanelSliderGroup,
    pub(crate) scroll: ScrollView,
    pub(super) numbers: NumericPanelControls,
    row_drag: Option<LayerRowDrag>,
    eye_sweep: Option<EyeSweep>,
    swipe: SwipeReveal<(u64, u64)>,
    rename: InlineRename,
    revision: u64,
    pub(super) revealed: Option<(u64, Option<u64>)>,
    reveal: layer_ui_kit::components::list_reveal::ListReveal<u32>,
}

fn layer_scoped_msg(target: LayerEditTarget, action: LayerAction) -> AppIntent {
    AppIntent::from(UiAction::layer_edit(target, UiAction::Layer { action }))
}
fn layer_doc_msg(document: u64, action: LayerAction) -> AppIntent {
    layer_scoped_msg(LayerEditTarget::document(document), action)
}
fn layer_target_for(snapshot: Option<&UiSnapshot>, document: u64, action: &LayerAction) -> LayerEditTarget {
    match action {
        LayerAction::Lock { .. }
        | LayerAction::PositionLock { .. }
        | LayerAction::PixelsLock { .. }
        | LayerAction::Delete { id: 0 }
        | LayerAction::DeleteSelected
        | LayerAction::ReferenceSelection => snapshot.map_or_else(
            || LayerEditTarget::document(document),
            |s| LayerEditTarget::working(document, s.document.layer_tools.working_generation, s.document.layer_tools.quick_mask),
        ),
        _ => LayerEditTarget::document(document),
    }
}
fn wrap_row_action(document: u64, action: UiAction) -> UiAction {
    match action {
        UiAction::Layer { .. } | UiAction::Selection { .. } => UiAction::layer_edit(LayerEditTarget::document(document), action),
        other => other,
    }
}
fn thumbnail_target(snapshot: Option<&UiSnapshot>, document: u64, shift: bool, alt: bool) -> LayerEditTarget {
    if shift || alt {
        snapshot.map_or_else(
            || LayerEditTarget::document(document),
            |s| LayerEditTarget::working(document, s.document.layer_tools.working_generation, s.document.layer_tools.quick_mask),
        )
    } else {
        LayerEditTarget::document(document)
    }
}

impl LayersPanel {
    pub fn new(scroll_key: ScrollAreaKey, secondary: Option<ctk::MountId>) -> Self {
        Self {
            sliders: ctk::SliderGroup::with_filter(|id| matches!(id, SliderId::LayerOpacity(_))),
            scroll: ScrollView::new(scroll_key),
            row_drag: None, eye_sweep: None, swipe: SwipeReveal::default(),
            numbers: NumericPanelControls::new(layer_ui::Panel::Layers, secondary),
            rename: InlineRename::new(crate::panel_ctx::scoped_panel_node(secondary, LAYER_RENAME_NODE_ID)),
            revision: 0, revealed: None, reveal: Default::default(),
        }
    }

    pub(super) fn reveal_editing_row(&mut self, snapshot: &UiSnapshot, open_align: ctk::widget::RevealAlign) {
        let document = &snapshot.document;
        let epoch = document.document_file.epoch;
        let target = (epoch, document.layer_tools.editing_layer.as_ref().map(|layer| layer.id));
        let previous = self.revealed.replace(target);
        let Some(index) = document.layer_tools.drawer_reveal_row(&document.layers, epoch, previous) else { return };
        self.reveal.request(index, if previous.is_none() { open_align } else { ctk::widget::RevealAlign::Nearest });
    }

    pub(super) fn sync_pending_reveal(&mut self, motion: layer_ui_kit::components::list_reveal::SheetMotion) {
        self.reveal.commit(&mut self.scroll, motion);
    }

    #[cfg(test)]
    pub(super) fn has_open_swipe(&self) -> bool { self.swipe.open_key().is_some() }

    fn open_footer_more(part: &PanelPart, anchor: Rect, ctx: &mut PanelEventCtx<'_>) -> Update<AppIntent> {
        let PanelPart::LayerFooterMore { document, width, scale, target } = part else { return Update::ignored() };
        let Some(snapshot) = ctx.snapshot.filter(|s| s.document.document_file.epoch == *document) else { return Update::ignored() };
        let tools = &snapshot.document.layer_tools;
        let current = tools.editing_layer.as_ref().map(|l| layer_ui::LayerContextTarget { document_epoch: *document, layer: l.id, mask: l.mask_selected });
        if current != *target { return Update::ignored(); }
        let key = footer_more_key();
        let base = crate::panel_ctx::panel_button_base_node(layer_ui::Panel::Layers, &super::PanelPartKey::Local(key)).unwrap();
        let node = ctx.scoped_node(base);
        let overflow = layer_ui::layer_footer_overflow_for(&tools.footer, *width, *scale);
        if let Some(target) = target {
            return Update::intent(AppIntent::RequestLayerContextMenu { request: ctx.alloc_action_seq(), target: *target, anchor, mount: ctx.panel_mount, opener: Some(node), overflow, button: true }).with_focus(node);
        }
        if overflow.is_empty() { return Update::ignored(); }
        let model = ContextMenu { title: snapshot.settings.localization.text(MessageId::WORKSPACE_CONTROL_LAYER_ACTIONS).to_string(), sections: vec![overflow] };
        let mut key = crate::popup::PanelMenuKey::new(key, layer_ui::Panel::Layers, snapshot);
        key.popup = layer_ui_kit::CapyMenu::Button;
        let menu = crate::popup::MenuSource::Frozen(crate::popup::AppPopupKey::PanelContext(key), model.into());
        Update::intent(menu.open(anchor, Some((ctx.panel_mount, Some(node))))).with_focus(node)
    }

    fn open_row_context(&self, part: Option<&PanelPart>, anchor: Rect, opener: Option<NodeId>, ctx: &mut PanelEventCtx<'_>) -> Update<AppIntent> {
        if self.rename.is_active() { return Update::ignored(); }
        let Some(snapshot) = ctx.snapshot else { return Update::ignored() };
        let Some(part) = part.filter(|part| row_control_is_live(part, snapshot)) else { return Update::ignored() };
        let document = snapshot.document.document_file.epoch;
        let (layer, mask) = match part {
            PanelPart::LayerRow { id, .. } => (*id, false),
            PanelPart::Action { action, .. } if matches!(action.unscoped(), UiAction::Layer { action: LayerAction::Select { mask: true, .. } }) => {
                let UiAction::Layer { action: LayerAction::Select { id, .. } } = action.unscoped() else { unreachable!() };
                (*id, true)
            }
            _ => return Update::ignored(),
        };
        let opener = opener.or_else(|| {
            let row = layer_row_node_id(ctx.panel_mount, document, layer);
            Some(if mask { LayerRowSemantics::control(row, LayerRowControl::Mask) } else { row })
        });
        let target = layer_ui::LayerContextTarget { document_epoch: document, layer, mask };
        let update = Update::intent(AppIntent::RequestLayerContextMenu { request: ctx.alloc_action_seq(), target, anchor, mount: ctx.panel_mount, opener, overflow: Vec::new(), button: false });
        if let Some(node) = opener { update.with_focus(node) } else { update }
    }

    fn bump(&mut self) { self.revision = self.revision.wrapping_add(1); }

    pub(crate) fn inline_rename_editor(&self) -> Option<(u64, &TextField)> { self.rename.editor() }
    pub(crate) fn has_pending_rename(&self) -> bool { self.rename.is_pending() }
    pub(crate) fn arm_rename_ack(&mut self, target: Option<u64>, ack_floor: u64) -> bool { self.rename.arm_ack(target, ack_floor) }
    pub(crate) fn rename_focus_node(&self) -> NodeId { self.rename.node() }
    pub(crate) fn set_inline_rename_text(&mut self, text: &str) { self.rename.set_text(text); }
    pub(crate) fn sync_rename_box(&mut self) { self.rename.sync_box(); }
    fn active_drag_row(&self) -> Option<(u64, [f32; 2])> {
        self.row_drag.as_ref().filter(|d| d.can_reorder && d.motion == RowMotion::Reorder).map(|d| (d.id, d.drag.delta()))
    }
    fn drop_hint(&self, snapshot: &UiSnapshot) -> Option<LayerDropHint> {
        self.row_drag.as_ref()?.owner_hint(snapshot)
    }

    fn handle_pointer(&mut self, event: &PointerEvent, part: Option<&PanelPart>, hit_r: Rect, ctx: &mut PanelEventCtx<'_>) -> Update<AppIntent> {
        self.rename.set_scale(ctx.scale);
        if self.rename.is_selected_by(event) { return self.rename.pointer(event, false); }
        let document = ctx.snapshot.map_or(0, |s| s.document.document_file.epoch);
        if self.row_drag.as_ref().is_some_and(|drag| drag.document != document
            || drag.workspace.as_deref() != ctx.snapshot.and_then(|s| s.layout.workspace_id.as_deref()))
            || self.eye_sweep.as_ref().is_some_and(|s| s.document != document) { return self.cancel_interaction(ctx.edits); }
        if event.phase == PointerPhase::Down && part.is_some_and(|part| !ctx.snapshot.map_or_else(|| row_control_claims(part, document), |snapshot| row_control_is_live(part, snapshot))) { return Update::consumed(); }
        if let Some(u) = handle_menu_pointer(event, part, hit_r, ctx) { return u; }
        if let Some(u) = handle_slider_group_pointer(&mut self.sliders, event, part, hit_r, ctx) { return u; }
        if let Some(u) = handle_scrollbar_pointer(&mut self.scroll, event, part) { return u; }
        match event.phase {
            PointerPhase::Down => match part {
                Some(PanelPart::Action { action, .. }) => {
                    if let UiAction::Layer { action: LayerAction::Select { id, mask: true } } = action.unscoped()
                        && event.modifiers.primary()
                    {
                        let target = thumbnail_target(ctx.snapshot, document, event.modifiers.shift, event.modifiers.alt);
                        return Update::intent(AppIntent::from(UiAction::layer_edit(target, UiAction::Selection {
                            action: SelectionAction::LoadThumbnail { id: *id, mask: true, shift: event.modifiers.shift, alt: event.modifiers.alt },
                        })));
                    }
                    if let UiAction::Layer { action: LayerAction::Visibility { id, value } } = action.unscoped() && event.source.is_primary() {
                        if event.modifiers.alt {
                            return Update::intent(layer_doc_msg(document, LayerAction::Solo { id: *id }));
                        }
                        if *id != 0 && ctk::allows_hover(event.source) {
                            if event.yields_to(self.eye_sweep.as_ref().map(|s| s.press)) { return Update::consumed(); }
                            self.eye_sweep = Some(EyeSweep { press: event.press_or_alloc(), document, first: *id, value: *value, swept: false, visited: BTreeSet::from([*id]) });
                            return Update::consumed().with_capture();
                        }
                    }
                    if let UiAction::Layer { action: LayerAction::ToggleSelection { id } } = action.unscoped()
                        && event.modifiers.shift
                    {
                        return Update::intent(layer_doc_msg(document, LayerAction::SelectRow { id: *id, extend: true, toggle: true }));
                    }
                    Update::ignored()
                }
                Some(PanelPart::LayerRenameInput { .. }) => {
                    self.rename.place(Some(hit_r));
                    self.rename.pointer(event, true)
                },
                Some(part @ (PanelPart::LayerRow { .. } | PanelPart::LayerSwipeAction { .. })) => {
                    if event.yields_to(self.row_drag.as_ref().and_then(|d| d.drag.press_id())) { return Update::consumed(); }
                    let (id, geometry, swipe, right_swipe, tap_action) = match part {
                        PanelPart::LayerRow { id, geometry, swipe, right_swipe, .. } =>
                            (*id, Some(geometry.at_hit(hit_r)), *swipe, right_swipe.clone(), None),
                        PanelPart::LayerSwipeAction { id, key, swipe, action, .. } =>
                            (*id, None, *swipe, None, Some((*key, action.clone()))),
                        _ => unreachable!(),
                    };
                    let layer = ctx.snapshot.and_then(|s| s.document.layers.iter().find(|l| l.id == id));
                    let title_rect = geometry.as_ref().map_or(Rect::ZERO, |g| g.title);
                    if event.is_double_click() && tap_action.is_none() && title_rect.contains(event.pos) && layer.is_some_and(|l| l.can_rename) {
                        self.rename.start(id, ctx.snapshot, ctx.scale, true);
                        return Update::intent(layer_doc_msg(document, LayerAction::BeginRename { id }))
                            .with_focus(self.rename.node()).with_ime_changed();
                    }
                    let (cleared, swipe_rest) = (self.swipe.open_key().is_some_and(|open| *open != (document, id)), self.swipe.offset(&(document, id)));
                    let grabbed = self.swipe.grab((document, id));
                    let held = cleared || grabbed != swipe_rest;
                    if held { self.bump(); }
                    let swipe_origin = swipe.offset(0., -grabbed).max(0.);
                    let skey = self.scroll.key();
                    let source = match event.source {
                        ctk::PointerSource::Mouse { .. } => PointerKind::Mouse,
                        ctk::PointerSource::Pen { .. } => PointerKind::Pen,
                        ctk::PointerSource::Touch { .. } => PointerKind::Touch,
                    };
                    let handle = geometry.as_ref().and_then(|g| g.grip).is_some_and(|grip| grip.contains(event.pos));
                    let at_rest = swipe_origin == 0.;
                    let can_reorder = geometry.is_some() && layer.is_some_and(|l| l.can_drag(source, handle, at_rest));
                    self.row_drag = Some(LayerRowDrag {
                        document,
                        revision: ctx.snapshot.map_or(0, |s| s.document.document_file.revision),
                        working_generation: ctx.snapshot.map_or(0, |s| s.document.layer_tools.working_generation),
                        id, contact: ctx.alloc_action_seq(), workspace: ctx.snapshot.and_then(|s| s.layout.workspace_id.clone()),
                        thumbnail_rect: geometry.as_ref().map_or(Rect::ZERO, |g| g.thumb),
                        title_rect,
                        drag: ctk::DirectDrag::press(id, event.pos, [hit_r.x, hit_r.y], Some(event.source), event.device_ns, event.now_ns).with_press(event.press_or_alloc()),
                        swipe, swipe_origin, swipe_rest, can_reorder, prefer_drag: handle && can_reorder, right_swipe, tap_action,
                        motion: RowMotion::Tap, preview: None, hint: None,
                    });
                    let mut upd = Update::consumed().with_scroll_capture(skey);
                    if !self.rename.is_active() && geometry.is_some() {
                        upd = upd.with_long_press();
                    }
                    upd.rebuild = held;
                    upd
                }
                _ => Update::ignored(),
            },
            PointerPhase::Move => {
                if let Some(sweep) = self.eye_sweep.as_mut().filter(|s| event.belongs_to(s.press)) {
                    let mut resp = Update::consumed();
                    if let Some(id) = eye_target_at(ctx, sweep.document, event.pos) && sweep.visited.insert(id) {
                        if !sweep.swept {
                            sweep.swept = true;
                            resp.push_intent(layer_doc_msg(sweep.document, LayerAction::VisibilitySweep { phase: layer_ui::ContactPhase::Down, id: Some(sweep.first), value: sweep.value }));
                        }
                        resp.push_intent(layer_doc_msg(sweep.document, LayerAction::VisibilitySweep { phase: layer_ui::ContactPhase::Move, id: Some(id), value: sweep.value }));
                    }
                    return resp;
                }
                let Some(drag) = self.row_drag.as_mut().filter(|d| d.drag.is_owned_by(event)) else { return Update::ignored(); };
                let mut resp = Update::consumed();
                let origin = drag.drag.origin();
                let dx = event.pos[0] - origin[0];
                let starting = drag.motion == RowMotion::Tap;
                if starting {
                    let Some(axis) = event.drag_axis(origin) else { return resp };
                    let can_swipe = if dx < 0. { drag.swipe.can_reveal() } else { drag.swipe.can_swipe_right(drag.swipe_origin) };
                    drag.motion = if axis == GestureAxis::Horizontal && allows_drag_scroll(event.source) && !drag.prefer_drag && can_swipe {
                        RowMotion::Swipe
                    } else { RowMotion::Reorder };
                }
                match drag.motion {
                    RowMotion::Tap => {}
                    RowMotion::Swipe => {
                        self.swipe.track((drag.document, drag.id), drag.swipe.offset(drag.swipe_origin, dx));
                        self.bump();
                        resp = resp.veto_tap().with_rebuild();
                    }
                    RowMotion::Reorder => {
                        resp = resp.veto_tap();
                        drag.drag.move_free(event.pos, event.device_ns, event.now_ns);
                        let candidate = drag.can_reorder.then(|| drop_target_at(ctx, drag.id, event.pos)).flatten()
                            .zip(ctx.snapshot);
                        let same = match (&drag.preview, candidate) {
                            (Some(p), Some(((target, fraction, surface), snapshot))) => p.target == target
                                && p.surface == surface && p.band == LayerDropBand::at(fraction)
                                && p.matches_context(document, snapshot.document.document_file.revision, drag.workspace.as_deref()),
                            (None, None) => true,
                            _ => false,
                        };
                        if !same {
                            drag.hint = None;
                            drag.preview = candidate.map(|((target, fraction, surface), snapshot)| LayerDropProbe {
                                request: ctx.alloc_action_seq(), contact: drag.contact, document_epoch: document,
                                document_revision: snapshot.document.document_file.revision, workspace: drag.workspace.clone(),
                                source: drag.id, target, band: LayerDropBand::at(fraction), surface,
                            });
                            if let Some(probe) = &drag.preview {
                                resp.push_intent(AppIntent::from(UiAction::LayerDropPreview { probe: probe.clone() }));
                            }
                        }
                        if !same || starting {
                            self.bump();
                            resp.rebuild = true;
                        }
                    }
                }
                resp
            }
            PointerPhase::Up => {
                if let Some(sweep) = self.eye_sweep.take_if(|s| event.belongs_to(s.press)) {
                    let mut resp = Update::consumed().with_release();
                    if sweep.swept {
                        resp.push_intent(layer_doc_msg(sweep.document, LayerAction::VisibilitySweep { phase: layer_ui::ContactPhase::Up, id: None, value: sweep.value }));
                    } else if eye_target_at(ctx, sweep.document, event.pos) == Some(sweep.first) {
                        resp.push_intent(layer_doc_msg(sweep.document, LayerAction::Visibility { id: sweep.first, value: sweep.value }));
                    }
                    return resp;
                }
                let Some(drag) = self.row_drag.take_if(|d| d.drag.is_owned_by(event)) else { return Update::ignored(); };
                let mut resp = Update::consumed().with_release();
                let key = (drag.document, drag.id);
                if drag.motion != RowMotion::Swipe && self.swipe.open_key() == Some(&key) {
                    resp.rebuild = self.swipe.offset(&key) != drag.swipe_rest;
                    self.swipe.settle(key, drag.swipe_rest);
                    if resp.rebuild { self.bump(); }
                }
                match drag.motion {
                    RowMotion::Tap => {
                        if let Some((key, action)) = drag.tap_action {
                            if self.swipe.is_open(&(drag.document, drag.id))
                                && part.is_some_and(|p| matches!(p, PanelPart::LayerSwipeAction { key: current, action: a, .. } if *current == key && *a == action)
                                && ctx.snapshot.is_some_and(|s| row_control_is_live(p, s)))
                            {
                                self.swipe.close();
                                self.bump();
                                return Update::intent(AppIntent::from(action)).with_release().with_rebuild().veto_tap();
                            }
                            return resp.veto_tap();
                        }
                        let layer = ctx.snapshot.and_then(|s| s.document.layers.iter().find(|l| l.id == drag.id));
                        let eligible = drag.title_rect.contains(event.pos) && layer.is_some_and(|l| l.can_rename);
                        if eligible && event.is_double_click() {
                            self.rename.start(drag.id, ctx.snapshot, ctx.scale, true);
                            return Update::intent(layer_doc_msg(drag.document, LayerAction::BeginRename { id: drag.id }))
                                .with_focus(self.rename.node()).with_ime_changed().with_release();
                        }
                        if !eligible { resp = resp.veto_tap(); }
                        let on_thumb = drag.thumbnail_rect.contains(event.pos);
                        let primary = event.modifiers.primary();
                        if on_thumb && primary && layer.is_some_and(|l| !l.group) {
                            let target = thumbnail_target(ctx.snapshot, drag.document, event.modifiers.shift, event.modifiers.alt);
                            resp.push_intent(AppIntent::from(UiAction::layer_edit(target, UiAction::Selection { action: SelectionAction::LoadThumbnail { id: drag.id, mask: false, shift: event.modifiers.shift, alt: event.modifiers.alt } })));
                        } else if on_thumb {
                            if let Some(action) = layer.and_then(|l| LayerRowControl::Content.action(l)) { resp.push_intent(AppIntent::from(wrap_row_action(drag.document, action))); }
                        } else {
                            resp.push_intent(layer_doc_msg(drag.document, LayerAction::SelectRow { id: drag.id, extend: event.modifiers.shift, toggle: primary }));
                        }
                    }
                    RowMotion::Swipe => {
                        let (target, toggle) = drag.swipe.release(drag.swipe_origin, self.swipe.offset(&key), true);
                        self.swipe.settle(key, target);
                        if toggle && let Some(action) = drag.right_swipe
                            && ctx.snapshot.is_some_and(|s| s.document.layers.iter().find(|l| l.id == drag.id)
                                .and_then(|l| l.right_swipe.as_ref()) == Some(&action))
                        { resp.push_intent(layer_doc_msg(drag.document, action)); }
                    }
                    RowMotion::Reorder => if drag.can_reorder && let Some((target, fraction, surface)) = drop_target_at(ctx, drag.id, event.pos) {
                        resp.push_intent(layer_scoped_msg(
                            LayerEditTarget::drop(drag.document, drag.revision, drag.working_generation),
                            LayerAction::Drop { id: drag.id, target, fraction, surface },
                        ));
                    },
                }
                if drag.motion != RowMotion::Tap { self.bump(); resp.rebuild = true; }
                resp
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                let (sweep, row) = (self.eye_sweep.take_if(|s| event.belongs_to(s.press)), self.row_drag.take_if(|d| d.drag.is_owned_by(event)));
                self.cancel_drags(sweep, row)
            }
        }
    }

    fn handle_key(&mut self, key: &KeyPress, focused: Option<NodeId>) -> Update<AppIntent> {
        self.rename.key(key, focused)
    }
    fn handle_ime(&mut self, ime: &ImeEvent) -> Update<AppIntent> {
        self.rename.ime(ime)
    }
    fn cancel_interaction(&mut self, edits: &crate::host::RunningEdits) -> Update<AppIntent> {
        let mut resp = cancel_slider_group(&mut self.sliders, Some(edits));
        resp.merge(self.scroll.cancel_drag());
        let (sweep, row) = (self.eye_sweep.take(), self.row_drag.take());
        resp.merge(self.cancel_drags(sweep, row));
        resp
    }
    fn cancel_drags(&mut self, sweep: Option<EyeSweep>, row: Option<LayerRowDrag>) -> Update<AppIntent> {
        let mut resp = Update::ignored();
        if let Some(sweep) = sweep {
            resp.merge(Update::consumed().with_release());
            if sweep.swept { resp.push_intent(layer_doc_msg(sweep.document, LayerAction::VisibilitySweep { phase: layer_ui::ContactPhase::Cancel, id: None, value: sweep.value })); }
        }
        if let Some(drag) = row {
            if self.swipe.open_key() == Some(&(drag.document, drag.id)) { self.swipe.close(); }
            self.bump();
            resp.merge(Update::consumed().with_release().with_rebuild());
        }
        resp
    }
    pub(crate) fn clear_rename_state(&mut self) -> bool {
        let had = self.rename.clear();
        if had { self.bump(); }
        had
    }
    pub(crate) fn reconcile_layers(&mut self, snapshot: &UiSnapshot, scale: f32, allow_rename: bool) -> bool {
        let mut changed = self.sliders.reconcile(snapshot.acked_action_seq);
        if let Some(drag) = &mut self.row_drag {
            let hint = drag.owner_hint(snapshot);
            if hint != drag.hint {
                drag.hint = hint;
                self.bump();
                changed = true;
            }
        }
        if self.swipe.close_unless(|&(document, id), offset| document == snapshot.document.document_file.epoch
            && snapshot.document.layers.iter().find(|l| l.id == id).is_some_and(|layer|
                !(offset > 0. && !layer.swipe_actions.iter().any(|a| a.enabled)) && !(offset < 0. && layer.right_swipe.is_none())))
        {
            self.bump();
            changed = true;
        }
        if self.rename.reconcile(snapshot, scale, allow_rename) {
            self.bump();
            changed = true;
        }
        changed
    }
}

impl PanelModule for LayersPanel {
    fn extra_revision(&self) -> u64 { self.revision.wrapping_add(self.rename.revision()).wrapping_add(self.numbers.revision) }
    fn has_extra_interaction(&self) -> bool { self.row_drag.is_some() || self.eye_sweep.is_some() || self.numbers.state.has_active_drag() }
    fn active_editor(&self, node: NodeId) -> Option<&TextField> {
        self.rename.active_editor(node).or_else(|| self.numbers.active_editor(node))
    }
    fn is_editing_part(&self, part: &PanelPart, node: NodeId) -> bool {
        match part {
            PanelPart::LayerRenameInput { .. } => self.rename.active_editor(node).is_some(),
            PanelPart::NumericReadout { id, .. } => self.numbers.is_editing_part(id, node),
            _ => false,
        }
    }
    fn ime_state(&mut self) -> Option<ImeCursorState> {
        self.rename.ime_state().or_else(|| self.numbers.state.ime_state())
    }



    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        let state = LayersPaintState {
            thumbnails: &ctx.shared.layer_thumbnails, swipe: &self.swipe,
            drag_row: self.active_drag_row(), drop_hint: self.drop_hint(ctx.snapshot).or(ctx.file_drop),
            numbers: &self.numbers, inline_rename: self.inline_rename_editor(),
            committed_rename: self.rename.committed(),
            reveal: (&self.reveal, self.scroll.offset_y()),
        };
        let rename_box = if body.width >= MIN_BODY_WIDTH && body.height >= MIN_BODY_HEIGHT {
            paint_layers_content(ctx, body, &state)
        } else {
            if let Some((id, _)) = state.inline_rename
                && ctx.snapshot.document.layers.iter().any(|layer| layer.id == id)
            {
                mount_layer_rename(ctx, id, Rect::ZERO);
            }
            None
        };
        self.rename.place(rename_box);
    }

    fn event(&mut self, mut event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        let pending = match self.numbers.begin_event(&mut self.sliders, &mut event) {
            std::ops::ControlFlow::Break(handled) => return handled,
            std::ops::ControlFlow::Continue(pending) => pending,
        };
        if !matches!(event, PanelEvent::Pointer { .. }) && let Some(handled) = self.numbers.input(&mut self.sliders, &mut event) {
            return pending.finish(handled);
        }
        pending.finish(match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => self.handle_pointer(event, part, hit_rect, ctx),
            PanelEvent::LongPress { event: ctk::LongPressEvent { pos, .. }, part: Some(PanelPart::LayerRow { geometry, .. }), hit_rect, .. }
                if geometry.at_hit(hit_rect).grip.is_some_and(|grip| grip.contains(pos)) => Update::ignored(),
            PanelEvent::SecondaryClick { event: ctk::SecondaryClickEvent { pos, .. }, part, ctx, .. }
            | PanelEvent::LongPress { event: ctk::LongPressEvent { pos, .. }, part, ctx, .. } => self.open_row_context(part, ctk::overlay::pointer_anchor(pos), None, ctx),
            PanelEvent::ContextMenu { part, anchor, opener, ctx } => self.open_row_context(Some(part), anchor, Some(opener), ctx),
            PanelEvent::Activate { part: part @ PanelPart::LayerSwipeAction { document, id, action, .. }, ctx, .. } => {
                if self.swipe.is_open(&(*document, *id))
                    && ctx.snapshot.is_some_and(|s| row_control_is_live(part, s))
                {
                    self.swipe.close();
                    self.bump();
                    Update::intent(AppIntent::from(action.clone())).with_rebuild()
                } else { Update::ignored() }
            }
            PanelEvent::Activate { part, hit_rect, ctx } => Self::open_footer_more(part, hit_rect, ctx),
            PanelEvent::Key { key, focused, .. } => self.handle_key(key, focused),
            PanelEvent::Ime(i) => self.handle_ime(i),
            PanelEvent::FocusLost(node, _) if node == self.rename.node() => self.rename.commit_on_focus_lost(),

            PanelEvent::Reconcile { snapshot: s, scale } => { self.reconcile_layers(s, scale, false); Update::ignored() }
            _ => Update::ignored(),
        })
    }
}

struct LayersPaintState<'a> {
    thumbnails: &'a ctk::AsyncResults<(u64, u64, bool), (u64, u64)>,
    swipe: &'a SwipeReveal<(u64, u64)>,
    drag_row: Option<(u64, [f32; 2])>,
    drop_hint: Option<LayerDropHint>,
    inline_rename: Option<(u64, &'a TextField)>,
    committed_rename: Option<(u64, &'a str)>,
    numbers: &'a NumericPanelControls,
    reveal: (&'a layer_ui_kit::components::list_reveal::ListReveal<u32>, f32),
}

fn resolve_thumbnail(ctx: &mut PanelContentContext<'_>, thumbs: &ctk::AsyncResults<(u64, u64, bool), (u64, u64)>, id: u64, rev: u64, mask: bool) -> Option<u64> {
    let hit = thumbs.get(&(ctx.snapshot.document.document_file.drawing, id, mask)).copied();
    if hit.is_none_or(|(r, _)| r != rev) { ctx.output.requested_thumbnails.push((id, rev, mask)); }
    hit.map(|(_, tex)| tex)
}

pub(crate) fn opacity_receipt(snapshot: &UiSnapshot) -> Option<u64> {
    let tools = &snapshot.document.layer_tools;
    let layer = tools.opacity_popup?;
    (tools.editing_layer.as_ref()?.id == layer).then(|| hash_key(("layer-opacity", snapshot.document.document_file.epoch,
        tools.opacity_surface, layer, tools.opacity_generation)))
}

pub(crate) fn opacity_surface_entry(
    snapshot: &UiSnapshot,
    mount: ctk::MountId,
    parent: Option<ctk_scene::SurfaceId>,
) -> Option<ctk_scene::SurfaceEntry> {
    let tools = &snapshot.document.layer_tools;
    if tools.opacity_surface != hash_key(mount) {
        return None;
    }
    let generation = opacity_receipt(snapshot)?;
    let layer = tools.opacity_popup?;
    let mut entry = ctk_scene::SurfaceEntry::new(
        ctk_scene::SurfaceId::popover(generation),
        ctk_scene::SurfacePreset::POPUP_PASS_THROUGH,
    )
    .with_steered_by(ctk_scene::SteerKeys::one(layer_opacity_steer(mount, layer)));
    entry.parent = parent;
    Some(entry)
}

fn paint_layers_content(ctx: &mut PanelContentContext<'_>, body: Rect, state: &LayersPaintState<'_>) -> Option<Rect> {
    let (snapshot, m) = (ctx.snapshot, ctx.theme.metrics);
    let doc_id_str = active_document_id_str(snapshot);
    let doc_id_arc: Option<Arc<str>> = doc_id_str.map(Arc::<str>::from);
    let compact = ctx.bubble_card().is_some_and(|(_, card)| !card.full);
    let frame = LayerPanelLayout::new(body, compact, &m);
    let tools = &snapshot.document.layer_tools;
    let open = opacity_receipt(snapshot).filter(|_| ctx.interactive() && tools.opacity_surface == hash_key(ctx.panel_mount));
    let mut opacity_anchor = None;
    let list_vp = frame.list;
    let (layers, add_paper) = (&snapshot.document.layers, snapshot.document.layer_tools.add_paper.as_ref());
    let list = VirtualList::new(snapshot.document.layer_tools.presented_rows(layers), m.layer_row_height, m.layer_row_height);
    let list_node = ctx.scoped_node(LAYERS_LIST_NODE_ID);
    if ctx.interactive() {
        ctx.declare(None, list_node, || labeled_node(Role::List, "layer-list", snapshot.settings.localization.text(MessageId::WORKSPACE_PANEL_LAYERS).as_ref(), Some(list_vp)));
    }
    let mut rename_box = None;
    let document = snapshot.document.document_file.epoch;
    let (reveal, offset) = state.reveal;
    let row = m.layer_row_height;
    let revealed = reveal.place(offset, list_vp.height, list.height(), |&index| Some((index as f32 * row, row)));
    ctx.with_scroll_at(list_vp, list.height(), revealed, |ctx, scope| {
        let rows = list.rows(-scope.offset_y, list_vp.height);
        let row_keys = layers.iter().map(|layer| Some(layer.id)).chain(add_paper.map(|_| None));
        let motion = list.animate(&mut ctx.paint, ("layers", document), row_keys, rows.clone(), m.motion.list());
        let prepared: Vec<_> = rows.clone().map(|idx| {
            let row_r = list.row(list_vp.width, idx).translate(list_vp.x, list_vp.y);
            let Some(layer) = layers.get(idx) else {
                return (idx, row_r, None);
            };
            let swipe = LayerSwipePolicy::for_layer(layer, row_r.width);
            let offset = swipe.offset(0., -state.swipe.presented(&mut ctx.paint, &(document, layer.id), ctk::settle::CAROUSEL_SPRING));
            let dragging = state.drag_row.is_some_and(|(id, _)| id == layer.id);
            let row_node = layer_row_node_id(ctx.panel_mount, document, layer.id);
            let row_state = ctx
                .interaction_for_part(&super::PanelPartKey::LayerRow { document, layer: layer.id }, Some(row_node))
                .with(Interaction::SELECTED, layer.selected);
            let resting = offset == 0.0 && !dragging;
            if resting {
                let bg_scope = motion.row(idx, row_r)
                    .begin(&mut ctx.paint, ctx.allocator, PropertyTarget::ListRow(ctx.panel_mount, hash_key(("row-bg", document, layer.id))));
                paint_layer_row_frame(&mut ctx.paint, ctx.theme, row_r, false, row_state);
                bg_scope.end(&mut ctx.paint);
            }
            (idx, row_r, Some((swipe, offset, dragging, row_state, resting)))
        }).collect();
        paint_layer_connections_mode(&mut ctx.paint, ctx.theme, list_vp, layers, &snapshot.document.layer_tools.connections,
            rows.start.min(layers.len())..rows.end.min(layers.len()), compact, |index| motion.offset(index));
        for (idx, row_r, prepared_row) in prepared {
            let row_key = layers.get(idx).map(|layer| layer.id);
            let row_scope = motion.row(idx, row_r)
                .begin(&mut ctx.paint, ctx.allocator, PropertyTarget::ListRow(ctx.panel_mount, hash_key((document, row_key))));
            if idx == layers.len() {
                if let Some(ap) = add_paper {
                    let key = hash_key((11u8, 0u64));
                    const ADD_PAPER_ICON: &str = "layer-paper-symbolic";
                    let (icon, st) = (ap.icon.as_deref().unwrap_or(ADD_PAPER_ICON), ctx.interaction_for_action(key, None));
                    paint_add_paper_row(&mut ctx.paint, ctx.theme, row_r, icon, &ap.label, st);
                    ctx.record(ElementKind::Button, row_r, Some(&ap.label));
                    if ctx.interactive() && in_scroll_hit_range(row_r.translate(0.0, -scope.offset_y), list_vp) {
                        ctx.push_action_hit(row_r, key, UiAction::layer_edit(LayerEditTarget::document(document), UiAction::Effect { action: ap.action.clone() }));
                    }
                }
                row_scope.end(&mut ctx.paint);
                continue;
            }
            let layer = &layers[idx];
            let (swipe, offset, dragging, row_state, resting) = prepared_row.unwrap();
            let tray = SwipeTray::new(row_r, swipe.reveal_width(), offset, layer.swipe_actions.len());
            if tray.is_shown() {
                for (ai, sa) in layer.swipe_actions.iter().enumerate() {
                    let (visible, key) = (tray.visible_slot(ai), swipe_action_key(document, layer.id, sa.id));
                    if visible.is_empty() { continue; }
                    let st = ctx.action_state(key, sa.enabled);
                    tray.paint(&mut ctx.paint, ctx.theme, ai, sa.label.as_ref(), layer_swipe_tone(sa.id), st);
                    let target = layer_target_for(Some(snapshot), document, &sa.action);
                    let part = PanelPart::LayerSwipeAction { document, id: layer.id, key, swipe, action: UiAction::layer_edit(target, UiAction::Layer { action: sa.action.clone() }) };
                    let node = ctx.button_node(&part.key()).unwrap();
                    super::bind_button_target(ctx, visible, part, node, sa.label.as_ref(), PanelButtonOptions { enabled: sa.enabled, ..Default::default() });
                }
            }
            let row_r = row_r.translate(-offset, 0.0);
            if open.is_some() && tools.opacity_popup == Some(layer.id) {
                let anchor = row_r.translate(0., -scope.offset_y).intersect(list_vp);
                if !anchor.is_empty() { opacity_anchor = Some((anchor, layer)); }
            }
            let layout = LayerRowLayout { idx, row_r, list_node, compact, swipe, progress: swipe_progress(offset, swipe.reveal_width(), SWIPE_ACTION_WIDTH), lifted: dragging };
            if !resting { paint_layer_row_frame(&mut ctx.paint, ctx.theme, row_r, dragging, row_state); }
            let (row_rename, thumb_r) = paint_layer_row(ctx, state, layer, layout);
            if row_rename.is_some() { rename_box = row_rename; }
            if dragging { paint_layer_drag_ghost(&mut ctx.paint, ctx.theme, row_r, &layer.label); }
            if let Some(hint) = state.drop_hint && hint.target == layer.id {
                paint_layer_drop_hint(&mut ctx.paint, ctx.theme, row_r, thumb_r, hint.position);
            }
            row_scope.end(&mut ctx.paint);
        }
        if let Some(idx) = state.inline_rename
            .and_then(|(id, _)| layers.iter().position(|layer| layer.id == id))
            .filter(|idx| !rows.contains(idx))
        {
            let layer = &layers[idx];
            let row_r = list.row(list_vp.width, idx).translate(list_vp.x, list_vp.y);
            let view = LayerRowView::with_mode(row_r, layer, &ctx.theme.metrics, state.inline_rename.map(|(_, g)| g), None, compact);
            if let Some(rect) = view.rename_box { mount_layer_rename(ctx, layer.id, rect); }
        }
    });
    if let Some(header) = frame.header { paint_layers_header(ctx, header, doc_id_arc.as_ref(), state.numbers, opacity_anchor.is_none()); }
    if let Some(footer) = frame.footer { paint_layers_footer(ctx, footer); }
    if let (Some(generation), Some((anchor, layer))) = (open, opacity_anchor)
        && let Some(entry) = opacity_surface_entry(snapshot, ctx.panel_mount, None)
    {
        ctx.with_overlay(|ctx| ctx.with_popup(entry, |ctx| {
            let popup = layer_ui_kit::components::number_row::PanelPopover::number(&mut ctx.paint, ctx.theme, anchor, Rect::from_size(ctx.viewport));
            ctx.bind_popover_surface(popup.outline, generation);
            let label = snapshot.settings.localization.text(MessageId::RESOURCES_OPACITY);
            state.numbers.paint_number(ctx, popup.content, super::tool_settings::BoundNumber {
                id: SliderId::LayerOpacity(layer.id), label: &label, tooltip: &label, numeric: &NumericControl::layer_opacity(), value: layer.opacity,
                style: layer_ui_kit::components::controls::ToolNumberStyle::Panel, dynamics: None, reset: None, enabled: tools.controls.opacity,
            });
        }));
    }
    rename_box
}

fn paint_layers_header(ctx: &mut PanelContentContext<'_>, rect: Rect, doc_id: Option<&Arc<str>>, numbers: &NumericPanelControls, bind_opacity: bool) {
    let (snapshot, m) = (ctx.snapshot, ctx.theme.metrics);
    let (tools, loc) = (&snapshot.document.layer_tools, &snapshot.settings.localization);
    let (ed, controls, hs) = (tools.editing_layer.as_ref(), tools.controls, LayerHeaderSlots::compute(rect, &m));
    let fb = ed.is_none().then(|| loc.text(MessageId::RESOURCES_BLEND_NORMAL));
    let blend_label = ed.map_or_else(|| fb.as_deref().unwrap_or_default(), |l| l.blend_label.as_str());
    let (layer_id, opacity) = ed.map_or((0, 1.0), |l| (l.id, l.opacity));
    let blend_node = ctx.scoped_node(LAYER_BLEND_NODE_ID);
    let blend_part = PanelPart::LayerBlendButton {
        document_id: doc_id.cloned(),
        layer_id,
        node: blend_node,
    };
    let blend_enabled = controls.blend && ed.is_some() && tools.blend_menu.is_some();
    let blend_state = ctx.interaction_for(&blend_part, Some(blend_node)).with(Interaction::DISABLED, !blend_enabled);
    ctx.with_inventory(|paint, theme, record| paint_panel_menu(paint, theme, layer_ui_kit::CapyMenuButton::Standard, hs.blend, None, blend_label, blend_state, record));
    let trigger = blend_enabled.then(|| ctk::PopupTrigger::new(ctk::PopupGroup::siblings("layer-blend"), blend_node));
    ctx.with_popup_trigger(trigger, |ctx| super::bind_button_target(ctx, hs.blend, blend_part, blend_node, blend_label, PanelButtonOptions {
        enabled: blend_enabled, has_popup: true, author_id: Some("layer-blend"), ..Default::default()
    }));
    let opacity_label = loc.text(MessageId::RESOURCES_OPACITY);
    numbers.paint_number_bound(ctx, hs.slider, super::tool_settings::BoundNumber {
        id: SliderId::LayerOpacity(layer_id), label: "", tooltip: &opacity_label, numeric: &NumericControl::layer_opacity(), value: opacity,
        style: layer_ui_kit::components::controls::ToolNumberStyle::Inline, dynamics: None, reset: None, enabled: controls.opacity && ed.is_some(),
    }, bind_opacity);

    let att = &tools.attachment;
    let alpha = loc.text(MessageId::RESOURCES_LAYER_MENU_ALPHA_LOCK);
    let lock = loc.text(MessageId::RESOURCES_LAYER_MENU_LOCK_EDITING);
    let reference = loc.text(MessageId::COMMAND_SELECTION_REFERENCE);
    let toggles = [
        ("layer-alpha-lock", alpha.as_ref(), "layer-alpha-lock-symbolic", ed.is_some_and(|l| l.alpha_locked), controls.alpha_lock, ed.map(|l| LayerAction::AlphaLock { id: l.id, value: !l.alpha_locked })),
        ("layer-edit-lock", lock.as_ref(), "layer-lock-symbolic", ed.is_some_and(|l| l.locked), controls.edit_lock, ed.map(|l| LayerAction::Lock { id: l.id, value: !l.locked })),
        ("layer-attachment", att.label.as_str(), att.icon, att.checked, true, att.action.clone()),
        ("layer-reference", reference.as_ref(), "layer-reference-symbolic", tools.references_selected, tools.can_reference, Some(LayerAction::ReferenceSelection)),
    ];
    for (rect, (author, label, icon, active, allowed, action)) in hs.toggles.into_iter().zip(toggles) {
        if rect.is_empty() { continue; }
        let key = hash_key((2u8, snapshot.document.document_file.epoch, layer_id, author));
        let enabled = allowed && action.is_some();
        let state = ctx.action_state(key, enabled).with(Interaction::SELECTED, active);
        let glyph = paint_flat_icon_button(&mut ctx.paint, ctx.theme, rect, icon, hs.toggle_icon_size, state);
        ctx.record(ElementKind::Toggle, rect, Some(label));
        ctx.record(ElementKind::Icon, glyph, Some(icon));
        let epoch = snapshot.document.document_file.epoch;
        super::bind_panel_button(ctx, rect, key, action.map(|action| UiAction::layer_edit(layer_target_for(Some(snapshot), epoch, &action), UiAction::Layer { action })), label,
            PanelButtonOptions { author_id: Some(author), enabled, toggled: Some(active), ..Default::default() });
    }
}

struct LayerRowLayout { idx: usize, row_r: Rect, list_node: NodeId, compact: bool, swipe: LayerSwipePolicy, progress: f32, lifted: bool }

fn row_control_key(document: u64, id: u64, control: LayerRowControl) -> u64 {
    match control {
        LayerRowControl::Mask => mask_action_key(document, id),
        LayerRowControl::Selection => sel_action_key(document, id),
        _ => hash_key(("layer-control", document, id, control)),
    }
}

fn mount_layer_rename(ctx: &mut PanelContentContext<'_>, id: u64, rect: Rect) {
    let node = ctx.scoped_node(LAYER_RENAME_NODE_ID);
    ctx.mount_control(rect, PanelPart::LayerRenameInput { id }, crate::panel_ctx::MountedFocus::Text.control(node, CursorIcon::Text), None);
}

fn paint_layer_row(ctx: &mut PanelContentContext<'_>, state: &LayersPaintState<'_>, layer: &LayerState, layout: LayerRowLayout) -> (Option<Rect>, Rect) {
    let LayerRowLayout { idx, row_r, list_node, compact, swipe, progress, lifted } = layout;
    let active_rename = state.inline_rename.and_then(|(id, g)| (id == layer.id).then_some(g));
    let committed_layer;
    let layer = if active_rename.is_none()
        && let Some(label) = state.committed_rename.and_then(|(id, name)| (id == layer.id).then_some(name))
    {
        committed_layer = LayerState { label: label.to_owned(), ..layer.clone() };
        &committed_layer
    } else {
        layer
    };
    let view = LayerRowView::with_mode(row_r, layer, &ctx.theme.metrics, active_rename, ctx.slider_override(&SliderId::LayerOpacity(layer.id)), compact);
    let document = ctx.snapshot.document.document_file.epoch;
    let row_node = layer_row_node_id(ctx.panel_mount, document, layer.id);
    let row_part = PanelPart::LayerRow {
        document, id: layer.id, geometry: view.hit_geometry(),
        swipe, right_swipe: layer.right_swipe.clone(),
    };
    let mut interaction = LayerRowInteraction::default();
    interaction.swipe_progress = progress;
    interaction.lifted = lifted;
    interaction.row = ctx.interaction_for(&row_part, Some(row_node));
    let focus = crate::panel_ctx::MountedFocus::Button;
    let owner = ctx.component_key();
    let body_hit = ctx.with_steer(Some(ctk_scene::SteerTarget::keep(layer_opacity_steer(ctx.panel_mount, layer.id))), |ctx| {
        ctx.mount_control(view.row, row_part, focus.control(row_node, CursorIcon::Default), None)
    });
    if ctx.snapshot.settings.platform == layer_ui::Platform::Windows && view.rename_box.is_none() && let Some((hit, _)) = body_hit {
        focus.register(&mut ctx.paint, owner, hit, LayerRowSemantics::name(row_node));
    }
    let children = body_hit.map(|(hit, _)| ctx.paint.begin_growing_hit_children(&hit));
    ctx.with_steer(Some(ctk_scene::SteerTarget::keep(layer_opacity_steer(ctx.panel_mount, layer.id))), |ctx| {
        for (control, rect) in view.controls() {
            let node = LayerRowSemantics::control(row_node, control);
            if control == LayerRowControl::Content {
                if let Some((hit, _)) = body_hit {
                    interaction.set(control, ctx.paint.interaction_for_owned(&owner, &hit, Some(node)));
                    focus.register(&mut ctx.paint, owner, hit, node);
                }
                continue;
            }
            let key = row_control_key(document, layer.id, control);
            let action = control.action(layer);
            let part_key = super::PanelPartKey::Action(key);
            interaction.set(control, ctx.interaction_for_part(&part_key, Some(node)).with(Interaction::DISABLED, action.is_none()));
            if let Some(action) = action {
                ctx.mount_control(rect, PanelPart::Action { key, action: wrap_row_action(document, action) }, focus.control(node, CursorIcon::Default), None);
                ctx.parts.declare_tip(&part_key, ctx.snapshot.settings.localization.text(control.label(layer)));
                ctx.parts.mark_icon_tip(&part_key);
            }
        }
    });
    let rn = ctx.scoped_node(LAYER_RENAME_NODE_ID);
    if let Some(rect) = view.rename_box {
        interaction.rename = ctx.interaction_for(&PanelPart::LayerRenameInput { id: layer.id }, Some(rn));
        mount_layer_rename(ctx, layer.id, rect);
    }
    if let Some(scope) = children { ctx.paint.end_hit_container(scope); }
    let thumb_tex = view.wants_thumbnail().then(|| resolve_thumbnail(ctx, state.thumbnails, layer.id, layer.paint_revision, false)).flatten();
    let mask_tex = view.slots.mask.and_then(|_| layer.mask_id.and_then(|id| resolve_thumbnail(ctx, state.thumbnails, id, layer.mask_revision, true)));
    let loc = (!ctx.output.inventory.is_empty()).then_some(ctx.snapshot.settings.localization.as_ref());
    let color_display = ctx.color_display();
    ctx.with_inventory(|paint, theme, record| view.paint(paint, theme, loc, &interaction, thumb_tex, mask_tex, color_display, record));

    if idx < 512 && ctx.declares_a11y() && body_hit.is_some() {
        let ids = LayerRowSemantics { platform: ctx.snapshot.settings.platform, list: list_node, row: row_node, rename: rn };
        let clip = ctx.visible_clip();
        let bindings = &mut *ctx.a11y_bindings;
        view.declare_accessibility(&mut ctx.paint, &ctx.snapshot.settings.localization, ids, clip, owner, |node, kind| {
            bindings.insert(node, A11yBinding::Layer { kind, document, layer_id: layer.id });
        });
    }
    (view.rename_box.map(|r| r.translate(0.0, -ctx.paint.scroll_y())), view.slots.thumb)
}

fn layer_opacity_steer(mount: ctk::MountId, layer_id: u64) -> ctk_scene::SteerKey {
    ctk_scene::SteerKey::hashed(0x45, &ctk::hash_key((mount, layer_id)).to_le_bytes())
}

fn paint_layers_footer(ctx: &mut PanelContentContext<'_>, rect: Rect) {
    let (snapshot, m) = (ctx.snapshot, ctx.theme.metrics);
    let loc = &*snapshot.settings.localization;
    let scale = m.drawer.tile_scale;
    let slots = snapshot.document.layer_tools.footer.iter().filter(|s| s.shown_for(rect.width, scale));
    let layout = LayerFooterSlots::compute(rect, slots.clone().count(), &m);
    for (slot, (r, icon_r)) in slots.zip(layout.buttons) {
        let item = &slot.item;
        let menu = slot.button == LayerFooterButton::AddFilter;
        let key = hash_key((6u8, std::mem::discriminant(&slot.button)));
        let enabled = item.enabled && (item.action.is_some() || !item.sections.is_empty());
        let part_key = if menu { super::PanelPartKey::Menu(key) } else { super::PanelPartKey::Action(key) };
        let (node, author) = match slot.button {
            LayerFooterButton::NewLayer => (ctx.scoped_node(LAYER_NEW_NODE_ID), Some("layer-new")),
            LayerFooterButton::Delete => (ctx.scoped_node(LAYER_DELETE_NODE_ID), Some("layer-delete")),
            _ => (ctx.button_node(&part_key).unwrap(), None),
        };
        let state = ctx.interaction_for_part(&part_key, Some(node)).with(Interaction::DISABLED, !enabled);
        if let Some(icon) = item.icon.as_deref() {
            paint_layer_footer_button(&mut ctx.paint, ctx.theme, r, icon_r, icon, state);
            ctx.record(ElementKind::Icon, icon_r, Some(icon));
        }
        ctx.record(if menu { ElementKind::MenuButton } else { ElementKind::Button }, r, Some(&item.label));
        if menu && enabled {
            bind_context_menu(ctx, r, key, &item.label, layer_ui_kit::CapyMenu::Button, ContextMenu { title: item.label.clone(), sections: item.sections.clone() });
            ctx.parts.mark_icon_tip(&super::PanelPartKey::Menu(key));
        } else {
            let part = item.action.clone().map_or(PanelPart::LocalButton { key }, |action| PanelPart::Action { key, action });
            super::bind_button_target(ctx, r, part, node, &item.label,
                PanelButtonOptions { enabled, has_popup: menu, author_id: author, icon_only: true, ..Default::default() });
        }
    }
    let ((more_r, more_ir), more_k) = (layout.more, footer_more_key());
    let enabled = snapshot.document.layer_tools.editing_layer.is_some() || snapshot.document.layer_tools.footer.iter().any(|slot| !slot.shown_for(rect.width, scale));
    let more_st = ctx.interaction_for_part(&super::PanelPartKey::Local(more_k), None).with(Interaction::DISABLED, !enabled);
    paint_layer_footer_button(&mut ctx.paint, ctx.theme, more_r, more_ir, "layer-more-small-symbolic", more_st);
    let label = loc.text(MessageId::WORKSPACE_CONTROL_LAYER_ACTIONS);
    ctx.record(ElementKind::MenuButton, more_r, Some(&label));
    ctx.record(ElementKind::Icon, more_ir, Some("layer-more-small-symbolic"));
    let document = snapshot.document.document_file.epoch;
    let target = snapshot.document.layer_tools.editing_layer.as_ref().map(|l| layer_ui::LayerContextTarget { document_epoch: document, layer: l.id, mask: l.mask_selected });
    let part = PanelPart::LayerFooterMore { document, width: rect.width, scale, target };
    let node = ctx.button_node(&part.key()).unwrap();
    super::bind_button_target(ctx, more_r, part, node, &label, PanelButtonOptions { enabled, has_popup: true, icon_only: true, ..Default::default() });
}

#[cfg(test)]
mod tests {
    use accesskit::Action;
    use ctk::{KeyModifiers, MountGeneration, MountId, MouseButton, PointerEvent, PointerPhase, PointerSource, ScrollAreaKey, UpdateOp, WidgetId};
    use super::*;

    use ctk_scene::DrawCmd;
    use layer_ui::{EffectAction, Platform, WorkspacePreset};
    use crate::{BuiltScene, TargetQuery, WorkspaceHost, WorkspaceInventory};
    use crate::tests::{OutcomeActions, apply_host_measurements, test_session_with_preset};

    const VIEWPORT: [f32; 2] = [1440., 900.];

    fn mounted_layers(preset: WorkspacePreset, dark: bool) -> (WorkspaceHost, BuiltScene, WorkspaceInventory) {
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], preset);
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.update_snapshot(apply_host_measurements(&mut session, VIEWPORT, 1., 1), 0);
        let (frame, inventory) = host.build_scene_with_inventory(VIEWPORT, 1., Some(dark), 1);
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);
        (host, frame, inventory)
    }

    fn midway(rect: Rect) -> [f32; 2] { [rect.x + rect.width / 2., rect.y + rect.height / 2.] }

    #[test]
    fn layers_header_paints_native_inline_track_and_readout_in_paint_and_photo() {
        for preset in [WorkspacePreset::Illustrator, WorkspacePreset::Photographer] {
            for dark in [false, true] {
                let (mut host, frame, inventory) = mounted_layers(preset, dark);
                let blend = host.target_rect(TargetQuery::LayerBlend).unwrap();
                let panel = Rect::from_array(inventory.panels["Layers"].rect);
                let slot = Rect::new(blend.max_x() + 6., blend.y, blend.width, 26.);
                let label = frame.scene.text_runs_in_view().find(|(run, r)| slot.contains(midway(*r)) && run.text.contains("100"))
                    .expect("painted opacity readout");
                assert_eq!(label.0.text.as_ref(), "100", "{preset:?}, dark={dark}");
                assert!((blend.x - panel.x - 6.).abs() <= 0.5 && (panel.max_x() - slot.max_x() - 6.).abs() <= 1.);
                assert_eq!(blend.height, 26.);
                let track = frame.scene.display_list.commands.iter().filter(|cmd| matches!(cmd, DrawCmd::QuadSdf { .. } | DrawCmd::FillQuad(_)))
                    .map(|cmd| cmd.world_bounds(&frame.scene.transforms)).find(|r| r.height == 4. && slot.contains(midway(*r))
                        && (r.x - slot.x).abs() <= 1. && (r.width - (slot.width - 48. - 6.)).abs() <= 1.)
                    .expect("4px trough before the separate 48px value control");
                assert!((midway(track)[1] - midway(slot)[1]).abs() <= 1.);
                assert!(label.1.x >= track.max_x() + 5. && label.1.max_x() <= slot.max_x() + 1.);
                let tree = host.build_accessibility_tree();
                let slider_bounds = ctk::a11y::ak_rect(Rect::new(track.x, slot.y, track.width, slot.height));
                assert!(tree.nodes.iter().any(|(_, n)| n.author_id() == Some("layer-opacity-slider") && n.bounds() == Some(slider_bounds)));
                let drag = |phase, fraction, time| PointerEvent::mouse(MouseButton::Primary, phase,
                    [track.x + track.width * fraction, midway(track)[1]], VIEWPORT, time);
                let down = host.dispatch_pointer(drag(PointerPhase::Down, 0.75, 10));
                assert!(down.ui_actions().any(|a| matches!(a, UiAction::Control { input: layer_ui::ControlInput::Down { .. } })));
                let _ = host.dispatch_pointer(drag(PointerPhase::Move, 0.25, 20));
                let up = host.dispatch_pointer(drag(PointerPhase::Up, 0.25, 30));
                assert!(up.ui_actions().any(|a| matches!(
                    a,
                    UiAction::Control { input: layer_ui::ControlInput::Up { action, .. } }
                        if matches!(action.as_ref(), UiAction::Effect { action: EffectAction::Gesture { action, .. } }
                            if matches!(action.as_ref(), EffectAction::LayerOpacity { opacity, .. } if (*opacity - 0.25).abs() < 0.03))
                )));
                let home = KeyPress { keysym: ctk::text_edit::KEYSYM_HOME, utf8: String::new(), modifiers: KeyModifiers::default() };
                assert!(host.key_event(&home, 40).ui_actions().any(|a| matches!(
                    a,
                    UiAction::Control { input: layer_ui::ControlInput::Activate { action, .. } }
                        if matches!(action.as_ref(), UiAction::Effect { action: EffectAction::LayerOpacity { opacity, .. } } if *opacity == 0.)
                )));
            }
        }
    }

    #[test]
    fn layer_header_toggles_publish_their_mounted_action_and_glyph() {
        let (mut host, _, inventory) = mounted_layers(WorkspacePreset::Illustrator, false);
        let snapshot = host.snapshot().unwrap().clone();
        let loc = &snapshot.settings.localization;
        let tools = &snapshot.document.layer_tools;
        let layer = tools.editing_layer.as_ref().unwrap();
        let tree = host.build_accessibility_tree();
        for (label, icon, on, enabled) in [
            (loc.text(MessageId::RESOURCES_LAYER_MENU_ALPHA_LOCK), "layer-alpha-lock-symbolic", layer.alpha_locked, tools.controls.alpha_lock),
            (loc.text(MessageId::RESOURCES_LAYER_MENU_LOCK_EDITING), "layer-lock-symbolic", layer.locked, tools.controls.edit_lock),
            (tools.attachment.label.as_str().into(), tools.attachment.icon, tools.attachment.checked, tools.attachment.action.is_some()),
            (loc.text(MessageId::COMMAND_SELECTION_REFERENCE), "layer-reference-symbolic", tools.references_selected, tools.can_reference),
        ] {
            let items = &inventory.panels["Layers"].elements;
            let control = items.iter().find(|e| e.kind == ElementKind::Toggle && e.text.as_deref() == Some(label.as_ref())).expect("labelled header toggle");
            let bounds = Rect::from_array(control.rect);
            let (id, node) = tree.nodes.iter().find(|(_, n)| n.label() == Some(label.as_ref()) && n.bounds() == Some(ctk::a11y::ak_rect(bounds))).unwrap();
            assert_eq!(node.toggled(), Some(ctk::a11y::toggled(on)));
            assert_eq!(node.supports_action(Action::Click), enabled);
            assert!(items.iter().any(|e| e.kind == ElementKind::Icon && e.text.as_deref() == Some(icon)
                && Rect::from_array(e.rect).width < bounds.width && bounds.contains(midway(Rect::from_array(e.rect)))));
            if icon == "layer-alpha-lock-symbolic" {
                let request = accesskit::ActionRequest { action: Action::Click, target_node: *id, target_tree: accesskit::TreeId::ROOT, data: None };
                let expected = UiAction::Layer { action: LayerAction::AlphaLock { id: layer.id, value: !layer.alpha_locked } };
                assert!(host.apply_accessibility_action(request, 10).ui_actions().any(|a| a.unscoped() == &expected));
                host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, midway(bounds), VIEWPORT, 20));
                assert!(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, midway(bounds), VIEWPORT, 30))
                    .ui_actions().any(|a| a.unscoped() == &expected));
            }
        }
    }

    #[test]
    fn layers_footer_fits_the_published_actions_and_binds_each_visible_control() {
        let (mut host, _, inventory) = mounted_layers(WorkspacePreset::Illustrator, false);
        let panel = &inventory.panels["Layers"];
        let slots = host.latest_layout().snapshot.as_ref().unwrap().document.layer_tools.footer.clone();
        let tree = host.build_accessibility_tree();
        let mut import = None;
        for slot in slots.iter().filter(|slot| slot.shown(panel.rect[2])) {
            let name = &slot.item.label;
            let control = panel.elements.iter().find(|e| e.text.as_deref() == Some(name.as_str()) && matches!(e.kind, ElementKind::Button | ElementKind::MenuButton))
                .unwrap_or_else(|| panic!("{name} is shown at the full panel width"));
            let bounds = ctk::a11y::ak_rect(Rect::from_array(control.rect));
            let (id, node) = tree.nodes.iter().find(|(_, n)| n.label() == Some(name.as_str()) && n.bounds() == Some(bounds))
                .unwrap_or_else(|| panic!("{name} has no accessible control at its painted bounds"));
            assert_eq!(node.supports_action(Action::Click), slot.item.enabled);
            if slot.button == LayerFooterButton::ImportImage { import = Some((*id, control.rect)); }
        }
        let (id, rect) = import.expect("242px fits the Import Image action");
        let request = accesskit::ActionRequest { action: Action::Click, target_node: id, target_tree: accesskit::TreeId::ROOT, data: None };
        let expected = UiAction::Invoke { command: layer_ui::CommandId::ImportImage };
        assert!(host.apply_accessibility_action(request, 10).ui_actions().any(|a| a == &expected));
        let point = midway(Rect::from_array(rect));
        host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, point, VIEWPORT, 20));
        assert!(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, point, VIEWPORT, 30))
            .ui_actions().any(|a| a == &expected));
    }

    #[test]
    fn layers_list_paints_and_hits_the_full_native_row_with_its_thumbnail_gutter() {
        let (mut host, frame, inventory) = mounted_layers(WorkspacePreset::Illustrator, false);
        let items = &inventory.panels["Layers"].elements;
        let row = items.iter().find(|e| e.kind == ElementKind::ListRow).unwrap();
        let bounds = Rect::from_array(row.rect);
        assert_eq!(bounds.height, 40.);
        let child = |kind, text: Option<&str>| {
            let e = items.iter().find(|e| e.kind == kind && e.text.as_deref() == text && bounds.contains(midway(Rect::from_array(e.rect)))).unwrap();
            Rect::from_array(e.rect).translate(-bounds.x, -bounds.y)
        };
        assert_eq!(child(ElementKind::Button, Some("Hide layer")), Rect::new(6., 2., 26., 36.));
        assert_eq!(child(ElementKind::Button, Some("Edit layer content")), Rect::new(67., 5., 30., 30.));
        let title = child(ElementKind::TextRun, row.text.as_deref());
        assert_eq!(title, Rect::new(105., 11., bounds.width - 143., 18.));
        let (run, _) = frame.scene.text_runs_in_view().find(|(run, rect)| Some(run.text.as_ref()) == row.text.as_deref()
            && bounds.contains(midway(*rect))).expect("painted layer title");
        assert_eq!(run.font_weight, 400.);
        let point = [bounds.x + title.x, bounds.max_y() - 1.];
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, point, VIEWPORT, 10));
        let up = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, point, VIEWPORT, 20));
        assert!(up.ui_actions().any(|a| matches!(a.unscoped(), UiAction::Layer { action: LayerAction::SelectRow { extend: false, toggle: false, .. } })));
    }

    #[test]
    fn drawing_target_and_layer_title_share_list_ink_in_both_themes() {
        for dark in [false, true] {
            let (host, built, inventory) = mounted_layers(WorkspacePreset::Illustrator, dark);
            let snapshot = host.snapshot().unwrap();
            let layer = snapshot.document.layers.iter().find(|l| l.drawing && l.selected).unwrap();
            let palette = snapshot.settings.palette_for(if dark { layer_ui::Theme::Dark } else { layer_ui::Theme::Light });
            let ink = layer_ui_kit::theme::color_from_glass(palette.controls.foreground).0;
            let row = inventory.panels["Layers"].elements.iter().find(|e|
                e.kind == ElementKind::ListRow && e.text.as_deref() == Some(layer.label.as_str())).unwrap();
            let row = Rect::from_array(row.rect);
            let (title, _) = built.scene.text_runs_in_view().find(|(run, r)|
                run.text.as_ref() == layer.label && row.contains(midway(*r))).unwrap();
            assert_eq!(title.color, ink);
            for glyph in [layer.selection_icon, "layer-eye-symbolic"] {
                let tint = built.scene.display_list.commands.iter().find_map(|cmd| match cmd {
                    DrawCmd::Icon { icon, tint, .. } if icon.as_str() == glyph && row.contains(midway(cmd.world_bounds(&built.scene.transforms))) => Some(*tint),
                    _ => None,
                });
                assert_eq!(tint, Some(ink), "{glyph} in selected layer");
            }
        }
    }

    #[test]
    fn mounted_layer_row_routes_the_thumbnail_and_retires_its_controls_with_the_document() {
        let (mut host, _, _) = mounted_layers(WorkspacePreset::Illustrator, false);
        host.set_accessibility_active(true);
        host.build_scene(VIEWPORT, 1., Some(false), 2);
        host.record_submitted_scene(2);
        host.ack_scene_presented(2);
        let layer = host.snapshot().unwrap().document.layers[0].clone();
        let tree = host.build_accessibility_tree();
        let find = |tag: &str| tree.nodes.iter().find(|(_, n)|
            n.author_id() == Some(format!("layer-{}-{tag}", layer.id).as_str())).unwrap();
        let (content, node) = find("content");
        let thumb = node.bounds().unwrap();
        let point = [(thumb.x0 + thumb.x1) as f32 / 2., (thumb.y0 + thumb.y1) as f32 / 2.];
        assert_eq!((node.role(), node.label()), (Role::Button, Some("Edit layer content")));
        let (_, hit, _) = host.latest_layout().hits.hit_test(point).unwrap();
        assert!(matches!(host.latest_layout().parts.panel(*hit), Some((layer_ui::Panel::Layers, PanelPart::LayerRow { id, .. })) if id == layer.id));
        assert_eq!(find("name").1.role(), Role::Label);
        assert_eq!(find("selection").1.is_selected(), Some(layer.selected));
        let click = |host: &mut WorkspaceHost, id, t| host.apply_accessibility_action(accesskit::ActionRequest {
            action: Action::Click, target_node: id, target_tree: accesskit::TreeId::ROOT, data: None,
        }, t);
        for (tag, control) in [("visibility", LayerRowControl::Visibility), ("selection", LayerRowControl::Selection), ("content", LayerRowControl::Content)] {
            assert_eq!(click(&mut host, find(tag).0, 3).into_ui_actions().next().map(|a| a.unscoped().clone()), control.action(&layer));
        }
        for t in [20, 30] {
            let down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, point, VIEWPORT, t));
            assert!(down.ui_actions().next().is_none());
            let up = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, point, VIEWPORT, t+1));
            assert_eq!(up.into_ui_actions().next().map(|a| a.unscoped().clone()), LayerRowControl::Content.action(&layer));
        }
        let mut next = (**host.snapshot().unwrap()).clone();
        Arc::make_mut(&mut next.document).document_file.epoch += 1;
        host.update_snapshot(Arc::new(next), 40);
        assert!(click(&mut host, *content, 41).ui_actions().next().is_none());
        host.build_scene(VIEWPORT, 1., Some(false), 42);
        host.record_submitted_scene(3);
        host.ack_scene_presented(3);
        let fresh = host.build_accessibility_tree();
        assert!(!fresh.nodes.iter().any(|(id, _)| id == content));
    }

    #[test]
    fn layers_header_readout_click_edits_the_number_without_dragging_the_track() {
        let (mut host, frame, _) = mounted_layers(WorkspacePreset::Illustrator, false);
        let blend = host.target_rect(TargetQuery::LayerBlend).unwrap();
        let slot = Rect::new(blend.max_x() + 6., blend.y, blend.width, blend.height);
        let (_, text) = frame.scene.text_runs_in_view().find(|(run, r)| slot.contains(midway(*r)) && run.text.contains("100"))
            .expect("visible opacity value");
        let point = midway(text);
        for (phase, time) in [(PointerPhase::Down, 10), (PointerPhase::Up, 20)] {
            let answer = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, phase, point, VIEWPORT, time));
            assert!(answer.ui_actions().next().is_none(), "clicking the readout must preserve the current opacity");
        }
        assert!(host.ime_state().enabled);
        let _ = host.ime_event(&ctk::ImeEvent { commit: Some("25".into()), ..Default::default() }, 30);
        let enter = KeyPress { keysym: ctk::text_edit::KEYSYM_RETURN, utf8: String::new(), modifiers: KeyModifiers::default() };
        let commit = host.key_event(&enter, 40);
        assert!(commit.ui_actions().any(|a| matches!(
            a,
            UiAction::Control { input: layer_ui::ControlInput::Activate { action, .. } }
                if matches!(action.as_ref(), UiAction::Effect { action: EffectAction::LayerOpacity { opacity, .. } } if (*opacity - 0.25).abs() < 0.001)
        )));
        assert!(!host.ime_state().enabled);
    }

    #[test]
    fn layers_value_editor_discards_pending_text_when_the_active_document_changes() {
        let (mut host, frame, _) = mounted_layers(WorkspacePreset::Illustrator, false);
        let blend = host.target_rect(TargetQuery::LayerBlend).unwrap();
        let point = frame.scene.text_runs_in_view().find(|(run, r)| run.text.as_ref() == "100"
            && r.x >= blend.max_x() && (midway(*r)[1] - midway(blend)[1]).abs() < 1.).map(|(_, r)| midway(r)).unwrap();
        for (phase, time) in [(PointerPhase::Down, 10), (PointerPhase::Up, 20)] {
            host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, phase, point, VIEWPORT, time));
        }
        assert!(host.ime_event(&ctk::ImeEvent { commit: Some("37".into()), ..Default::default() }, 30).consumed);
        let mut next = (**host.snapshot().unwrap()).clone();
        Arc::make_mut(&mut next.document).document_file.epoch += 1;
        host.update_snapshot(Arc::new(next), 40);
        let enter = KeyPress { keysym: ctk::text_edit::KEYSYM_RETURN, utf8: String::new(), modifiers: KeyModifiers::default() };
        assert!(!host.ime_state().enabled);
        assert!(host.key_event(&enter, 50).ui_actions().all(|a| !matches!(a, UiAction::SetLayerOpacity { .. })));
    }

    #[test]
    fn layers_and_properties_dropdown_arrows_use_the_full_native_mark_and_label_ink() {
        for dark in [false, true] {
            let (_, frame, inventory) = mounted_layers(WorkspacePreset::Illustrator, dark);
            for panel in ["Layers", "Properties"] {
                let menu = inventory.panels[panel].elements.iter().find(|e| e.kind == ElementKind::MenuButton && e.text.as_deref() == Some("Normal"))
                    .expect("mounted blend-mode menu");
                let menu = Rect::from_array(menu.rect);
                let (label, _) = frame.scene.text_runs_in_view().find(|(run, r)| run.text.as_ref() == "Normal" && menu.contains(midway(*r))).unwrap();
                let (arrow, ink) = frame.scene.display_list.commands.iter().find_map(|cmd| {
                    let DrawCmd::Icon { tint, .. } = cmd else { return None };
                    let bounds = cmd.world_bounds(&frame.scene.transforms);
                    (menu.contains(midway(bounds)) && bounds.x > midway(menu)[0]).then_some((bounds, tint))
                }).expect("arrow at the trailing side of the menu");
                assert_eq!((arrow.width, arrow.height), (16., 16.), "{panel}, dark={dark}");
                assert_eq!(*ink, label.color, "{panel}, dark={dark}");
            }
        }
    }

    #[test]
    fn mouse_drag_never_swipes_while_touch_does() {
        for source in [PointerSource::Mouse { button: MouseButton::Primary }, PointerSource::Touch { id: 1 }, PointerSource::Pen { tool_id: 1 }] {
            let (mut host, _, _) = mounted_layers(WorkspacePreset::Illustrator, false);
            let row = host.latest_layout().hits.iter().find_map(|(rect, hit)| {
                matches!(host.latest_layout().parts.panel(*hit), Some((_, PanelPart::LayerRow { swipe, .. })) if swipe.can_reveal()).then_some(*rect)
            }).unwrap();
            let start = midway(row);
            let end = [start[0] - 32., start[1]];
            host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Down, start, VIEWPORT, 1));
            host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Move, end, VIEWPORT, 2));
            host.build_scene(VIEWPORT, 1., Some(false), 3);
            let swiped = host.latest_layout().hits.iter().any(|(rect, hit)| {
                matches!(host.latest_layout().parts.panel(*hit), Some((_, PanelPart::LayerRow { .. })))
                    && rect.y == row.y && (rect.x - row.x + 32.).abs() < 0.1
            });
            assert_eq!(swiped, allows_drag_scroll(source), "{source:?}");
        }
    }

    #[test]
    fn footer_more_mask_ctrl_click_and_sel_shift_click_wire_actions() {
        let mut panel = LayersPanel::new(ScrollAreaKey(1), None);
        let (mut seq, mut bubbles, mut edits, parts, hits, nodes) = (1u64, layer_ui_kit::components::bubble::BubbleInteraction::default(), crate::host::RunningEdits::default(), crate::targets::ScenePartTables::default(), crate::hit::SceneHits::new(layer_ui::CAPY_CORNER_CURVE), crate::targets::ScrollBindings::default());
        let mut pctx = PanelEventCtx {
            panel_mount: MountId::new(WidgetId::next(), MountGeneration::INITIAL), is_primary: true, snapshot: None, live_snapshot: None, live_layout: None,
            hits: &hits, parts: &parts, scroll_offsets: &[], scroll_bindings: &nodes, outer_scroll: None, scale: 1.0, next_action_seq: &mut seq, bubbles: &mut bubbles, edits: &mut edits,
            control_surface: None, bar_slot: None,
        };
        let mut ev = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [10.0, 10.0], [400.0, 400.0], 0);
        ev.modifiers = KeyModifiers { ctrl: true, shift: true, ..KeyModifiers::default() };
        let mask_p = PanelPart::Action { key: mask_action_key(0, 42), action: UiAction::Layer { action: LayerAction::Select { id: 42, mask: true } } };
        let u1 = panel.handle_pointer(&ev, Some(&mask_p), Rect::new(0.0, 0.0, 28.0, 28.0), &mut pctx);
        assert!(u1.ops.iter().any(|op| matches!(op, UpdateOp::Intent(AppIntent::Session(crate::SessionCommand::Ui { action, .. })) if matches!(action.unscoped(), UiAction::Selection { action: SelectionAction::LoadThumbnail { id: 42, mask: true, shift: true, .. } }))));

        ev.modifiers = KeyModifiers { shift: true, ..KeyModifiers::default() };
        let sel_p = PanelPart::Action { key: sel_action_key(0, 42), action: UiAction::Layer { action: LayerAction::ToggleSelection { id: 42 } } };
        let u2 = panel.handle_pointer(&ev, Some(&sel_p), Rect::new(0.0, 0.0, 26.0, 26.0), &mut pctx);
        assert!(u2.ops.iter().any(|op| matches!(op, UpdateOp::Intent(AppIntent::Session(crate::SessionCommand::Ui { action, .. })) if matches!(action.unscoped(), UiAction::Layer { action: LayerAction::SelectRow { id: 42, extend: true, toggle: true } }))));

        let stale_mask = PanelPart::Action { key: mask_action_key(1, 42), action: UiAction::Layer { action: LayerAction::Select { id: 42, mask: true } } };
        let stale = panel.handle_pointer(&ev, Some(&stale_mask), Rect::new(0., 0., 28., 28.), &mut pctx);
        assert!(stale.consumed && stale.ops.is_empty());
        let stale_row = PanelPart::LayerRow { document: 1, id: 42,
            geometry: layer_ui_kit::components::layer_row::LayerRowHitGeometry { row: Rect::new(0., 0., 80., 40.), thumb: Rect::new(0., 0., 28., 28.), title: Rect::new(30., 0., 50., 18.), grip: None },
            swipe: LayerSwipePolicy::default(), right_swipe: None };
        let stale = panel.handle_pointer(&ev, Some(&stale_row), Rect::new(0., 0., 80., 40.), &mut pctx);
        assert!(stale.consumed && stale.ops.is_empty() && panel.row_drag.is_none());
    }

    #[test]
    fn inline_rename_never_flickers_on_unacked_snapshots_after_outside_click() {
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        let mut snap = apply_host_measurements(&mut session, VIEWPORT, 1., 1);
        host.update_snapshot(snap.clone(), 0);
        let _ = host.build_scene(VIEWPORT, 1., Some(true), 1);
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);

        let layer_id = snap.document.layers[0].id;
        let row = host.target_rect(TargetQuery::LayerRow(layer_id)).expect("layer row");
        let title_pt = [row.x + row.width * 0.6, row.y + row.height * 0.5];

        let apply_actions = |out: crate::UiEventOutcome, host: &mut WorkspaceHost, session: &mut layer_ui::UiSession<_>, snap: &mut Arc<UiSnapshot>, now: u64| {
            let mut next_snap = None;
            for action in out.into_ui_actions() {
                session.dispatch(action).unwrap();
                let seq = host.next_action_seq();
                next_snap = Some(crate::tests::snap_from(session, Some(snap), seq));
            }
            if let Some(s) = next_snap {
                *snap = s;
                host.update_snapshot(snap.clone(), now);
            }
        };

        let out = host.pointer_event(layer_ui::ContactPhase::Down, layer_ui::PointerButton::Primary, title_pt, VIEWPORT, 10_000_000);
        apply_actions(out, &mut host, &mut session, &mut snap, 10_000_001);
        let out = host.pointer_event(layer_ui::ContactPhase::Up, layer_ui::PointerButton::Primary, title_pt, VIEWPORT, 12_000_000);
        apply_actions(out, &mut host, &mut session, &mut snap, 12_000_001);
        let out = host.pointer_event(layer_ui::ContactPhase::Down, layer_ui::PointerButton::Primary, title_pt, VIEWPORT, 20_000_000);
        apply_actions(out, &mut host, &mut session, &mut snap, 20_000_001);
        let out = host.pointer_event(layer_ui::ContactPhase::Up, layer_ui::PointerButton::Primary, title_pt, VIEWPORT, 22_000_000);
        apply_actions(out, &mut host, &mut session, &mut snap, 22_000_001);
        let _ = host.ime_event(&ctk::ImeEvent { commit: Some("Renamed".into()), ..Default::default() }, 25_000_000);
        let frame_editing = host.build_scene(VIEWPORT, 1., Some(true), 26_000_000);
        host.record_submitted_scene(2);
        host.ack_scene_presented(2);
        let stale_open_snap = snap.clone();
        assert_eq!(stale_open_snap.document.layer_tools.rename_layer, Some(layer_id));

        let row_state = |host: &WorkspaceHost, scene: &ctk_scene::SceneTransaction| -> (bool, String) {
            let editing = host.target_rect(TargetQuery::LayerRenameInput).is_some();
            let text = scene.text_runs_in_view()
                .filter(|(_, r)| row.contains(midway(*r)))
                .map(|(run, _)| run.text.as_ref())
                .collect::<Vec<_>>()
                .join(" ");
            (editing, text)
        };

        let mut timeline = vec![row_state(&host, &frame_editing.scene)];
        assert!(timeline[0].0);

        let blur_out = host.focus_canvas(30_000_000);
        assert!(blur_out.ui_actions().any(|a| matches!(a.unscoped(), UiAction::Layer { action: LayerAction::Rename { id, name } } if *id == layer_id && name == "Renamed")));
        let f_commit = host.build_scene(VIEWPORT, 1., Some(true), 31_000_000);
        host.record_submitted_scene(3);
        host.ack_scene_presented(3);
        timeline.push(row_state(&host, &f_commit.scene));

        for step in 0..3u64 {
            let mut stale = (*stale_open_snap).clone();
            stale.revision = stale_open_snap.revision + step + 1;
            host.update_snapshot(Arc::new(stale), 32_000_000 + step * 1_000_000);
            let f_stale = host.build_scene(VIEWPORT, 1., Some(true), 32_500_000 + step * 1_000_000);
            host.record_submitted_scene(4 + step);
            host.ack_scene_presented(4 + step);
            timeline.push(row_state(&host, &f_stale.scene));
        }

        apply_actions(blur_out, &mut host, &mut session, &mut snap, 40_000_000);
        let f_acked = host.build_scene(VIEWPORT, 1., Some(true), 41_000_000);
        host.record_submitted_scene(7);
        host.ack_scene_presented(7);
        timeline.push(row_state(&host, &f_acked.scene));

        assert_eq!(
            timeline.iter().map(|(editing, _)| *editing).collect::<Vec<_>>(),
            vec![true, false, false, false, false, false],
            "rename must transition monotonically from editor to label without echoing back: {timeline:?}",
        );
        for (editing, text) in &timeline[1..] {
            assert!(!editing && text.contains("Renamed"), "every post-commit frame must paint the committed label: {timeline:?}");
        }
    }

    #[test]
    fn eye_alt_click_solos_without_changing_selection_and_drag_sweeps_mouse_and_pen_while_touch_scrolls() {
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        for _ in 0..14 {
            session.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
        }
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        let mut snap = apply_host_measurements(&mut session, VIEWPORT, 1., 1);
        let mut seq = 1u64;
        let mut now = 10_000_000u64;
        let present = |host: &mut WorkspaceHost, snap: &Arc<UiSnapshot>, seq: u64, now: u64| {
            host.update_snapshot(snap.clone(), now);
            let _ = host.build_scene(VIEWPORT, 1., Some(false), now + 1);
            host.record_submitted_scene(seq);
            host.ack_scene_presented(seq);
        };
        present(&mut host, &snap, seq, now);
        let apply = |out: crate::UiEventOutcome, host: &mut WorkspaceHost, session: &mut layer_ui::UiSession<_>, snap: &mut Arc<UiSnapshot>, seq: &mut u64, now: &mut u64| -> Vec<UiAction> {
            let actions: Vec<_> = out.into_ui_actions().collect();
            for action in actions.iter().cloned() {
                session.dispatch(action).unwrap();
                *seq += 1;
                *snap = crate::tests::snap_from(session, Some(snap), *seq);
                *now += 1_000_000;
                present(host, snap, *seq, *now);
            }
            actions
        };
        let eye_center = |host: &WorkspaceHost, id: u64| -> [f32; 2] {
            let r = host.latest_layout().hits.iter().find_map(|(r, h)| match host.latest_layout().parts.panel(*h) {
                Some((layer_ui::Panel::Layers, PanelPart::Action { action, .. }))
                    if matches!(action.unscoped(), UiAction::Layer { action: LayerAction::Visibility { id: row, .. } } if *row == id) => Some(*r),
                _ => None,
            }).expect("eye hit rect");
            midway(r)
        };
        let rows: Vec<u64> = snap.document.layers.iter().take(4).map(|l| l.id).collect();
        let selected_id = rows[0];
        let solo_id = rows[1];

        let mut alt_down = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, eye_center(&host, solo_id), VIEWPORT, now + 10);
        alt_down.modifiers.alt = true;
        let mut alt_actions = apply(host.dispatch_pointer(alt_down), &mut host, &mut session, &mut snap, &mut seq, &mut now);
        let mut alt_up = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, eye_center(&host, solo_id), VIEWPORT, now + 20);
        alt_up.modifiers.alt = true;
        alt_actions.extend(apply(host.dispatch_pointer(alt_up), &mut host, &mut session, &mut snap, &mut seq, &mut now));
        assert_eq!(alt_actions.iter().map(|a| a.unscoped().clone()).collect::<Vec<_>>(), [UiAction::Layer { action: LayerAction::Solo { id: solo_id } }]);
        assert!(snap.document.layers.iter().find(|l| l.id == solo_id).unwrap().visible);
        assert!(!snap.document.layers.iter().find(|l| l.id == selected_id).unwrap().visible);
        assert!(snap.document.layers.iter().find(|l| l.id == selected_id).unwrap().selected);
        assert!(!snap.document.layers.iter().find(|l| l.id == solo_id).unwrap().selected);

        let mut alt_down2 = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, eye_center(&host, solo_id), VIEWPORT, now + 30);
        alt_down2.modifiers.alt = true;
        apply(host.dispatch_pointer(alt_down2), &mut host, &mut session, &mut snap, &mut seq, &mut now);
        let mut alt_up2 = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, eye_center(&host, solo_id), VIEWPORT, now + 40);
        alt_up2.modifiers.alt = true;
        apply(host.dispatch_pointer(alt_up2), &mut host, &mut session, &mut snap, &mut seq, &mut now);
        assert!(snap.document.layers.iter().take(4).all(|l| l.visible));

        for source in [PointerSource::Mouse { button: MouseButton::Primary }, PointerSource::Pen { tool_id: 1 }] {
            session.dispatch(UiAction::Layer { action: LayerAction::Visibility { id: rows[1], value: false } }).unwrap();
            seq += 1;
            snap = crate::tests::snap_from(&mut session, Some(&snap), seq);
            now += 1_000_000;
            present(&mut host, &snap, seq, now);
            let p0 = eye_center(&host, rows[0]);
            let p1 = eye_center(&host, rows[1]);
            let p2 = eye_center(&host, rows[2]);

            let out = host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Down, p0, VIEWPORT, now + 10));
            apply(out, &mut host, &mut session, &mut snap, &mut seq, &mut now);
            let out = host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Move, p1, VIEWPORT, now + 20));
            apply(out, &mut host, &mut session, &mut snap, &mut seq, &mut now);
            assert!(!snap.document.layers.iter().find(|l| l.id == rows[0]).unwrap().visible, "{source:?}");
            let out = host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Move, p2, VIEWPORT, now + 30));
            apply(out, &mut host, &mut session, &mut snap, &mut seq, &mut now);
            assert!(!snap.document.layers.iter().find(|l| l.id == rows[2]).unwrap().visible, "{source:?}");
            let out = host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Up, p2, VIEWPORT, now + 40));
            apply(out, &mut host, &mut session, &mut snap, &mut seq, &mut now);
            assert!([rows[0], rows[1], rows[2]].iter().all(|id| !snap.document.layers.iter().find(|l| l.id == *id).unwrap().visible), "{source:?}");

            session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::Undo }).unwrap();
            seq += 1;
            snap = crate::tests::snap_from(&mut session, Some(&snap), seq);
            now += 1_000_000;
            present(&mut host, &snap, seq, now);
            assert!(snap.document.layers.iter().find(|l| l.id == rows[0]).unwrap().visible, "{source:?}");
            assert!(!snap.document.layers.iter().find(|l| l.id == rows[1]).unwrap().visible, "{source:?}");
            assert!(snap.document.layers.iter().find(|l| l.id == rows[2]).unwrap().visible, "{source:?}");
            session.dispatch(UiAction::Layer { action: LayerAction::Visibility { id: rows[1], value: true } }).unwrap();
            seq += 1;
            snap = crate::tests::snap_from(&mut session, Some(&snap), seq);
            now += 1_000_000;
            present(&mut host, &snap, seq, now);
        }

        let scroll_key = host.latest_layout().hits.iter().find_map(|(_, h)| match host.latest_layout().parts.panel(*h) {
            Some((layer_ui::Panel::Layers, PanelPart::ScrollArea { key, .. })) => Some(key),
            _ => None,
        }).expect("layers scroll area");
        let start = eye_center(&host, rows[2]);
        let before_scroll = host.scroll_offset(scroll_key);
        now += 1_010_000_000;
        let t_down = host.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Down, start, VIEWPORT, now + 10));
        let t_move = host.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Move, [start[0], start[1] - 80.], VIEWPORT, now + 20));
        let t_up = host.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Up, [start[0], start[1] - 80.], VIEWPORT, now + 30));
        assert!(t_down.ui_actions().chain(t_move.ui_actions()).chain(t_up.ui_actions()).next().is_none());
        let _ = host.build_scene(VIEWPORT, 1., Some(false), now + 40);
        let after_scroll = host.scroll_offset(scroll_key);
        assert!(after_scroll > before_scroll, "touch drag starting on an eye must scroll the list: {before_scroll} -> {after_scroll}");

        let bottom_handle = session.engine().document().scene().order().iter().rev()
            .copied().find(|&h| !layer_core::paper::is_paper_layer(session.engine().document().scene(), h)).unwrap();
        let scroll_before_pick = host.scroll_offset(scroll_key);
        session.dispatch(UiAction::Layer {
            action: LayerAction::Select { id: layer_ui::occurrence_token(bottom_handle), mask: false },
        }).unwrap();
        seq += 1;
        snap = crate::tests::snap_from(&mut session, Some(&snap), seq);
        now += 1_000_000;
        present(&mut host, &snap, seq, now);
        assert!(host.scroll_offset(scroll_key) > scroll_before_pick, "selecting a low layer scrolls the list to reveal it");
    }

    fn find_menu_action(menu: &layer_ui::ContextMenu, label: &str) -> Option<UiAction> {
        fn walk(sections: &[Vec<layer_ui::ContextMenuItem>], label: &str) -> Option<UiAction> {
            for item in sections.iter().flatten() {
                if item.label == label && item.action.is_some() {
                    return item.action.clone();
                }
                if let Some(found) = walk(&item.sections, label) {
                    return Some(found);
                }
            }
            None
        }
        walk(&menu.sections, label)
    }

    #[test]
    fn steer23_g1_stale_footer_delete_and_double_tap_do_not_delete_wrong_layer() {
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        session.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
        session.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
        let l3 = session.state().layers[0].id;
        let l2 = session.state().layers[1].id;
        let l1 = session.state().layers[2].id;
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        let snap = apply_host_measurements(&mut session, VIEWPORT, 1., 1);
        host.update_snapshot(snap, 1);
        let (_, inv) = host.build_scene_with_inventory(VIEWPORT, 1., Some(false), 1);
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);

        let del_label = layer_ui::Localizer::shared(layer_ui::UiLanguage::English).text(MessageId::RESOURCES_LAYER_MENU_DELETE_SELECTED_LAYERS);
        let del_rect = Rect::from_array(
            inv.panels["Layers"].elements.iter().find(|e| e.kind == ElementKind::Button && e.text.as_deref() == Some(del_label.as_ref()))
                .expect("Layers footer Delete button").rect,
        );
        let click_delete = |host: &mut WorkspaceHost, t: u64| -> Vec<UiAction> {
            let pt = midway(del_rect);
            let mut acts: Vec<_> = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pt, VIEWPORT, t)).into_ui_actions().collect();
            acts.extend(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pt, VIEWPORT, t + 5)).into_ui_actions());
            acts
        };

        let stale_delete = click_delete(&mut host, 10);
        assert!(!stale_delete.is_empty(), "footer Delete must emit an action");
        session.dispatch(UiAction::Layer { action: LayerAction::Select { id: l2, mask: false } }).unwrap();
        let before_ids: Vec<u64> = session.state().layers.iter().map(|l| l.id).collect();
        for a in stale_delete {
            session.dispatch_user_action(a).unwrap();
        }
        assert_eq!(session.state().layers.iter().map(|l| l.id).collect::<Vec<_>>(), before_ids, "stale footer Delete must not delete newly selected layer {l2}");
        assert!(session.state().notice.is_none());

        session.dispatch(UiAction::Layer { action: LayerAction::Select { id: l3, mask: false } }).unwrap();
        let snap2 = apply_host_measurements(&mut session, VIEWPORT, 1., 2);
        host.update_snapshot(snap2, 30);
        let _ = host.build_scene(VIEWPORT, 1., Some(false), 30);
        host.record_submitted_scene(2);
        host.ack_scene_presented(2);
        let tap1 = click_delete(&mut host, 40);
        let tap2 = click_delete(&mut host, 50);
        for a in tap1.into_iter().chain(tap2) {
            session.dispatch_user_action(a).unwrap();
        }
        let remaining: Vec<u64> = session.state().layers.iter().map(|l| l.id).collect();
        assert!(remaining.contains(&l2) && remaining.contains(&l1) && !remaining.contains(&l3), "double-tap Delete must delete only {l3}, kept {remaining:?}");

        session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::QuickMask }).unwrap();
        assert!(session.state().layer_tools.quick_mask);
        let snap3 = apply_host_measurements(&mut session, VIEWPORT, 1., 3);
        host.update_snapshot(snap3, 70);
        let _ = host.build_scene(VIEWPORT, 1., Some(false), 70);
        host.record_submitted_scene(3);
        host.ack_scene_presented(3);
        let qm1 = click_delete(&mut host, 80);
        let qm2 = click_delete(&mut host, 90);
        for a in qm1.into_iter().chain(qm2) {
            session.dispatch_user_action(a).unwrap();
        }
        assert!(!session.state().layer_tools.quick_mask);
        let after_qm: Vec<u64> = session.state().layers.iter().map(|l| l.id).collect();
        assert!(after_qm.contains(&l2) && after_qm.contains(&l1), "double-tap Delete in Quick Mask must not delete artwork layer {l2}: {after_qm:?}");

        session.dispatch_user_action(UiAction::Invoke { command: layer_ui::CommandId::DeleteLayer }).unwrap();
        assert!(!session.state().layers.iter().any(|l| l.id == l2), "keyboard DeleteLayer shortcut must still delete current layer");
    }

    #[test]
    fn steer23_g1_stale_pinch_merge_through_host_does_not_merge_inserted_layer() {
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        session.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
        let top = session.state().layers[0].id;
        let bottom = session.state().layers[1].id;
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        let snap = apply_host_measurements(&mut session, VIEWPORT, 1., 1);
        host.update_snapshot(snap, 1);
        let _ = host.build_scene(VIEWPORT, 1., Some(false), 1);
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);

        let row_pt = |host: &WorkspaceHost, id: u64| -> [f32; 2] {
            host.latest_layout().hits.iter().find_map(|(r, h)| match host.latest_layout().parts.panel(*h) {
                Some((layer_ui::Panel::Layers, PanelPart::LayerRow { id: row, .. })) if row == id => Some([r.x + r.width * 0.55, midway(*r)[1]]),
                _ => None,
            }).expect("layer row")
        };
        let p_top = row_pt(&host, top);
        let p_bot = row_pt(&host, bottom);
        let mid_y = (p_top[1] + p_bot[1]) * 0.5;
        let mut acts = Vec::new();
        acts.extend(host.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Down, p_top, VIEWPORT, 10_000_000)).into_ui_actions());
        acts.extend(host.dispatch_pointer(PointerEvent::touch(2, PointerPhase::Down, p_bot, VIEWPORT, 20_000_000)).into_ui_actions());
        acts.extend(host.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Move, [p_top[0], mid_y - 2.0], VIEWPORT, 60_000_000)).into_ui_actions());
        acts.extend(host.dispatch_pointer(PointerEvent::touch(2, PointerPhase::Move, [p_bot[0], mid_y + 2.0], VIEWPORT, 70_000_000)).into_ui_actions());
        acts.extend(host.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Up, [p_top[0], mid_y - 2.0], VIEWPORT, 90_000_000)).into_ui_actions());
        acts.extend(host.dispatch_pointer(PointerEvent::touch(2, PointerPhase::Up, [p_bot[0], mid_y + 2.0], VIEWPORT, 100_000_000)).into_ui_actions());
        assert!(acts.iter().any(|a| matches!(a, UiAction::LayerGesture { gesture: layer_ui::LayerGesture::Merge(..), .. })), "host must emit pinch Merge: {acts:?}");

        session.dispatch(UiAction::Layer { action: LayerAction::Select { id: bottom, mask: false } }).unwrap();
        session.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
        let before_ids: Vec<u64> = session.state().layers.iter().map(|l| l.id).collect();
        for a in acts {
            session.dispatch_user_action(a).unwrap();
        }
        assert_eq!(session.state().layers.iter().map(|l| l.id).collect::<Vec<_>>(), before_ids, "stale pinch Merge must not merge newly inserted middle layer");
    }

    #[test]
    fn steer23_g1_stale_layer_menu_merge_down_group_and_clear_do_not_hit_wrong_layer() {
        let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        session.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
        session.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
        let l3 = session.state().layers[0].id;
        let l2 = session.state().layers[1].id;

        let row_menu = session.layer_menu(l3, false).unwrap();
        let app_menu = session.application_menu(layer_ui::ApplicationMenu::Layer);
        let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let merge_down_row = find_menu_action(&row_menu, layer_ui::CommandId::MergeDown.localized_label(&loc).as_ref()).expect("row Merge Down");
        let merge_down_app = find_menu_action(&app_menu, layer_ui::CommandId::MergeDown.localized_label(&loc).as_ref()).expect("app Merge Down");
        let group_selected = find_menu_action(&row_menu, loc.text(MessageId::RESOURCES_LAYER_MENU_GROUP_SELECTED_LAYERS).as_ref()).expect("Group Selected Layers");
        let clear_label = layer_ui::CommandId::ClearLayer.localized_label(&loc);
        let clear_row = find_menu_action(&row_menu, clear_label.as_ref()).expect("row Clear");
        let clear_app = find_menu_action(&app_menu, clear_label.as_ref()).expect("app Clear");

        session.dispatch(UiAction::Layer { action: LayerAction::Select { id: l2, mask: false } }).unwrap();
        let before_ids: Vec<u64> = session.state().layers.iter().map(|l| l.id).collect();
        let before_checkpoint = session.engine().checkpoint();
        for stale in [merge_down_row, merge_down_app, group_selected, clear_row, clear_app] {
            session.dispatch_user_action(stale).unwrap();
            assert_eq!(session.state().layers.iter().map(|l| l.id).collect::<Vec<_>>(), before_ids);
            assert_eq!(session.engine().checkpoint(), before_checkpoint);
            assert!(session.state().notice.is_none());
        }

        let live_merge = find_menu_action(&session.application_menu(layer_ui::ApplicationMenu::Layer), layer_ui::CommandId::MergeDown.localized_label(&loc).as_ref()).expect("live Merge Down");
        session.dispatch(UiAction::Layer { action: LayerAction::Visibility { id: l3, value: false } }).unwrap();
        session.dispatch(UiAction::Layer { action: LayerAction::Visibility { id: l3, value: true } }).unwrap();
        session.dispatch_user_action(live_merge).unwrap();
        assert_eq!(session.state().layers.len(), before_ids.len() - 1, "live Merge Down still merges after non-selection edit");
    }

    #[test]
    fn steer23_g1_stale_swipe_delete_rename_header_toggles_and_drop_across_document_switch() {
        let mut doc1 = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        doc1.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
        let top_id = doc1.state().layers[0].id;
        let bot_id = doc1.state().layers[1].id;

        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        let snap1 = apply_host_measurements(&mut doc1, VIEWPORT, 1., 1);
        host.update_snapshot(snap1, 1);
        let (_, inv1) = host.build_scene_with_inventory(VIEWPORT, 1., Some(false), 1);
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);

        let row_rect = |host: &WorkspaceHost, id: u64| -> Rect {
            host.latest_layout().hits.iter().find_map(|(r, h)| match host.latest_layout().parts.panel(*h) {
                Some((layer_ui::Panel::Layers, PanelPart::LayerRow { id: row, .. })) if row == id => Some(*r),
                _ => None,
            }).expect("layer row rect")
        };
        let top_r = row_rect(&host, top_id);
        let bot_r = row_rect(&host, bot_id);

        let title_pt = [top_r.x + top_r.width * 0.55, midway(top_r)[1]];
        for t in [10_000_000u64, 20_000_000] {
            let _ = host.pointer_event(layer_ui::ContactPhase::Down, layer_ui::PointerButton::Primary, title_pt, VIEWPORT, t);
            let _ = host.pointer_event(layer_ui::ContactPhase::Up, layer_ui::PointerButton::Primary, title_pt, VIEWPORT, t + 2_000_000);
        }
        let _ = host.ime_event(&ctk::ImeEvent { commit: Some("WrongDocRename".into()), ..Default::default() }, 25_000_000);
        let rename_acts: Vec<_> = host.focus_canvas(30_000_000).into_ui_actions().collect();
        assert!(!rename_acts.is_empty());

        let header_click = |host: &mut WorkspaceHost, label: &str, t: u64| -> Vec<UiAction> {
            let r = Rect::from_array(inv1.panels["Layers"].elements.iter().find(|e| e.kind == ElementKind::Toggle && e.text.as_deref() == Some(label)).expect(label).rect);
            let pt = midway(r);
            let mut a: Vec<_> = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pt, VIEWPORT, t)).into_ui_actions().collect();
            a.extend(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pt, VIEWPORT, t + 5)).into_ui_actions());
            a
        };
        let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let lock_acts = header_click(&mut host, loc.text(MessageId::RESOURCES_LAYER_MENU_LOCK_EDITING).as_ref(), 40_000_000);
        let alpha_acts = header_click(&mut host, loc.text(MessageId::RESOURCES_LAYER_MENU_ALPHA_LOCK).as_ref(), 50_000_000);
        let ref_acts = header_click(&mut host, loc.text(MessageId::COMMAND_SELECTION_REFERENCE).as_ref(), 60_000_000);

        let drag_start = [top_r.x + top_r.width * 0.55, midway(top_r)[1]];
        let drag_end = [bot_r.x + bot_r.width * 0.55, bot_r.max_y() - 2.0];
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, drag_start, VIEWPORT, 70_000_000));
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, drag_end, VIEWPORT, 80_000_000));
        let drop_acts: Vec<_> = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, drag_end, VIEWPORT, 90_000_000)).into_ui_actions().collect();
        assert!(!drop_acts.is_empty());

        let swipe_start = [top_r.x + top_r.width * 0.55, midway(top_r)[1]];
        let _ = host.dispatch_pointer(PointerEvent::touch(9, PointerPhase::Down, swipe_start, VIEWPORT, 95_000_000));
        let _ = host.dispatch_pointer(PointerEvent::touch(9, PointerPhase::Move, [swipe_start[0] - 180.0, swipe_start[1]], VIEWPORT, 100_000_000));
        let _ = host.dispatch_pointer(PointerEvent::touch(9, PointerPhase::Up, [swipe_start[0] - 180.0, swipe_start[1]], VIEWPORT, 105_000_000));
        let _ = host.build_scene(VIEWPORT, 1., Some(false), 106_000_000);
        host.record_submitted_scene(2);
        host.ack_scene_presented(2);
        let _ = host.build_scene(VIEWPORT, 1., Some(false), 600_000_000);
        host.record_submitted_scene(3);
        host.ack_scene_presented(3);
        let swipe_delete_rect = host.latest_layout().hits.iter().find_map(|(r, h)| match host.latest_layout().parts.panel(*h) {
            Some((layer_ui::Panel::Layers, PanelPart::LayerSwipeAction { id, action, .. }))
                if id == top_id && matches!(action.unscoped(), UiAction::Layer { action: LayerAction::Delete { .. } }) => Some(*r),
            _ => None,
        }).expect("swipe Delete tray action");
        let _ = host.dispatch_pointer(PointerEvent::touch(10, PointerPhase::Down, midway(swipe_delete_rect), VIEWPORT, 610_000_000));
        let swipe_delete_acts: Vec<_> = host.dispatch_pointer(PointerEvent::touch(10, PointerPhase::Up, midway(swipe_delete_rect), VIEWPORT, 615_000_000)).into_ui_actions().collect();
        assert!(!swipe_delete_acts.is_empty());

        let row_menu_doc1 = doc1.layer_menu(top_id, false).unwrap();
        let delete_single = find_menu_action(&row_menu_doc1, layer_ui::CommandId::DeleteLayer.localized_label(&loc).as_ref()).expect("Delete Layer");
        let blend_multiply = find_menu_action(&row_menu_doc1, loc.text(MessageId::RESOURCES_BLEND_MULTIPLY).as_ref()).expect("Multiply blend");

        doc1.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
        let doc1_after_insert: Vec<u64> = doc1.state().layers.iter().map(|l| l.id).collect();
        let doc1_cp_before_stale = doc1.engine().checkpoint();
        for a in drop_acts.iter().cloned() {
            doc1.dispatch_user_action(a).unwrap();
        }
        assert_eq!(doc1.state().layers.iter().map(|l| l.id).collect::<Vec<_>>(), doc1_after_insert, "in-document stale Drop after layer insert must drop silently");
        assert_eq!(doc1.engine().checkpoint(), doc1_cp_before_stale);
        doc1.dispatch(UiAction::Layer { action: LayerAction::BeginRename { id: bot_id } }).unwrap();
        for a in rename_acts.iter().cloned() {
            doc1.dispatch_user_action(a).unwrap();
        }
        assert_eq!(doc1.state().layer_tools.rename_layer, Some(bot_id), "in-document stale Rename for {top_id} must not disrupt active rename on {bot_id}");
        assert_ne!(doc1.state().layers.iter().find(|l| l.id == top_id).unwrap().label, "WrongDocRename");

        let mut doc2 = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        doc2.inherit_window_state(&doc1).unwrap();
        doc2.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
        doc2.dispatch(UiAction::Layer { action: LayerAction::Rename { id: top_id, name: "Doc2 Keeper".into() } }).unwrap();
        assert_ne!(doc2.state().document_file.epoch, doc1.state().document_file.epoch);
        assert!(doc2.state().layers.iter().any(|l| l.id == top_id));
        let doc2_before_ids: Vec<u64> = doc2.state().layers.iter().map(|l| l.id).collect();
        let doc2_before_checkpoint = doc2.engine().checkpoint();

        for a in [delete_single, blend_multiply]
            .into_iter()
            .chain(swipe_delete_acts)
            .chain(rename_acts)
            .chain(lock_acts)
            .chain(alpha_acts)
            .chain(ref_acts)
            .chain(drop_acts)
        {
            doc2.dispatch_user_action(a).unwrap();
        }
        assert_eq!(doc2.state().layers.iter().map(|l| l.id).collect::<Vec<_>>(), doc2_before_ids, "stale Doc1 actions must not delete or reorder Doc2 layers");
        let keeper = doc2.state().layers.iter().find(|l| l.id == top_id).expect("Doc2 keeper layer intact");
        assert_eq!(keeper.label, "Doc2 Keeper");
        assert!(!keeper.locked && !keeper.alpha_locked && !keeper.reference);
        assert_eq!(keeper.blend, layer_core::LayerBlend::Normal.code());
        assert_eq!(doc2.engine().checkpoint(), doc2_before_checkpoint);
    }

    #[test]
    fn steer23_g1_stale_filter_insert_and_selection_layer_actions_drop_silently() {
        let mut doc1 = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        doc1.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
        let l2 = doc1.state().layers[0].id;
        let l1 = doc1.state().layers[1].id;
        let filter_menu = doc1.application_menu(layer_ui::ApplicationMenu::Filter);
        let insert_blur = find_menu_action(&filter_menu, "Gaussian Blur").expect("Filter menu Gaussian Blur");
        let layer_menu = doc1.application_menu(layer_ui::ApplicationMenu::Layer);
        let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let insert_solid = find_menu_action(&layer_menu, loc.text(MessageId::MENU_SOLID_COLOR_FILL).as_ref()).expect("Layer New Solid Color Fill");

        doc1.dispatch(UiAction::Layer { action: LayerAction::Select { id: l1, mask: false } }).unwrap();
        let before_count = doc1.state().layers.len();
        doc1.dispatch_user_action(insert_blur.clone()).unwrap();
        doc1.dispatch_user_action(insert_solid.clone()).unwrap();
        assert_eq!(doc1.state().layers.len(), before_count, "stale Filter/Fill Insert must drop after active layer changed from {l2} to {l1}");

        doc1.dispatch(UiAction::Invoke { command: layer_ui::CommandId::SelectAll }).unwrap();
        doc1.dispatch(UiAction::Selection { action: SelectionAction::NewLayer { parent: None, save_current: true } }).unwrap();
        let sel_id = doc1.state().layers.iter().find(|l| l.selection_layer).expect("selection layer").id;
        let sel_menu = doc1.layer_menu(sel_id, false).unwrap();
        let clear_sel = find_menu_action(&sel_menu, loc.text(MessageId::RESOURCES_SELECTION_MENU_CLEAR).as_ref()).expect("Selection Clear");
        let replace_sel = find_menu_action(&sel_menu, loc.text(MessageId::RESOURCES_SELECTION_MENU_REPLACE_FROM_CURRENT_SELECTION).as_ref()).expect("Selection Replace");

        doc1.dispatch(UiAction::Layer { action: LayerAction::Deselect }).unwrap();
        doc1.dispatch(UiAction::Invoke { command: layer_ui::CommandId::SelectAll }).unwrap();
        let cp_before_replace = doc1.engine().checkpoint();
        doc1.dispatch_user_action(replace_sel).unwrap();
        assert_eq!(doc1.engine().checkpoint(), cp_before_replace, "stale SelectionAction::ReplaceLayer must drop after selection changed");

        let mut doc2 = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
        doc2.inherit_window_state(&doc1).unwrap();
        doc2.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }).unwrap();
        doc2.dispatch(UiAction::Invoke { command: layer_ui::CommandId::SelectAll }).unwrap();
        doc2.dispatch(UiAction::Selection { action: SelectionAction::NewLayer { parent: None, save_current: true } }).unwrap();
        let doc2_sel = doc2.state().layers.iter().find(|l| l.selection_layer).expect("doc2 selection layer").id;
        assert_eq!(doc2_sel, sel_id);
        let doc2_cp = doc2.engine().checkpoint();
        doc2.dispatch_user_action(clear_sel).unwrap();
        doc2.dispatch_user_action(insert_blur).unwrap();
        doc2.dispatch_user_action(insert_solid).unwrap();
        assert_eq!(doc2.engine().checkpoint(), doc2_cp, "stale Doc1 Selection Clear and Filter Insert must drop on Doc2");
    }

    #[test]
    fn clip_line_paints_in_front_of_row_fills_and_behind_content_in_normal_and_compact_layouts() {
        use ctk_scene::StrokeAlign;
        use layer_ui::{BubbleAction, BubbleGrab, ContactPhase, Panel, ToolbarControl};

        let verify = |frame: &BuiltScene, row_bounds: Rect, label: &str, dark: bool, compact: bool| {
            let theme = if dark {
                layer_ui_kit::CapyTheme::dark_default()
            } else {
                layer_ui_kit::CapyTheme::light_default()
            };
            let cmds = &frame.scene.display_list.commands;
            let row_fill_idx = cmds.iter().position(|cmd| matches!(
                cmd,
                DrawCmd::QuadSdf { fill, .. }
                    if *fill == theme.palette.selection.0
                        && (cmd.world_bounds(&frame.scene.transforms).y - row_bounds.y).abs() < 1.0
                        && (cmd.world_bounds(&frame.scene.transforms).width - row_bounds.width).abs() < 1.0
            )).expect("selected row background fill");
            let (clip_idx, clip_rect) = cmds.iter().enumerate().find_map(|(i, cmd)| match cmd {
                DrawCmd::QuadSdf { fill, .. } if *fill == theme.palette.relationship.0 => {
                    let r = cmd.world_bounds(&frame.scene.transforms);
                    ((r.width - 2.0).abs() < 0.01 && r.y <= row_bounds.max_y() && r.max_y() >= row_bounds.y).then_some((i, r))
                }
                _ => None,
            }).expect("clip line quad");
            let (thumb_border_idx, border_left) = cmds.iter().enumerate().find_map(|(i, cmd)| match cmd {
                DrawCmd::StrokeQuad { align: StrokeAlign::Outside, color, .. }
                    if *color == theme.palette.accent.0 =>
                {
                    let r = cmd.world_bounds(&frame.scene.transforms);
                    row_bounds.contains(midway(r)).then_some((i, r.x))
                }
                _ => None,
            }).expect("selected thumbnail accent stroke");
            let title_idx = cmds.iter().position(|cmd| matches!(
                cmd,
                DrawCmd::TextRun(run) if run.text.as_ref() == label && row_bounds.contains(midway(cmd.world_bounds(&frame.scene.transforms)))
            )).expect("selected row title");

            assert!(row_fill_idx < clip_idx, "compact={compact} dark={dark}: clip line ({clip_idx}) must paint in front of row fill ({row_fill_idx})");
            assert!(clip_idx < thumb_border_idx, "compact={compact} dark={dark}: clip line ({clip_idx}) must stay behind thumbnail ({thumb_border_idx})");
            assert!(clip_idx < title_idx, "compact={compact} dark={dark}: clip line ({clip_idx}) must stay behind title ({title_idx})");
            assert!((border_left - clip_rect.max_x() - 2.0).abs() < 0.01,
                "compact={compact} dark={dark}: expected 2 px gap to selected thumbnail border, got {}", border_left - clip_rect.max_x());
        };

        for dark in [false, true] {
            let mut session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Illustrator);
            session.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: true } }).unwrap();
            let clipped_label = session.state().layers[0].label.clone();
            let mut host = WorkspaceHost::with_platform(Platform::Gtk);
            host.update_snapshot(apply_host_measurements(&mut session, VIEWPORT, 1., 1), 0);
            let (frame, inventory) = host.build_scene_with_inventory(VIEWPORT, 1., Some(dark), 1);
            let row = inventory.panels["Layers"].elements.iter()
                .find(|e| e.kind == ElementKind::ListRow && e.text.as_deref() == Some(clipped_label.as_str()))
                .expect("normal layout clipped row");
            verify(&frame, Rect::from_array(row.rect), &clipped_label, dark, false);

            let mut compact_session = test_session_with_preset(Platform::Gtk, [1440, 900], WorkspacePreset::Painter);
            compact_session.dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: true } }).unwrap();
            let clipped_id = compact_session.state().layers[0].id;
            let clipped_label = compact_session.state().layers[0].label.clone();
            let layout = &compact_session.state().workspace.layout;
            let grab = layout.panels.iter().find_map(|cfg| {
                let layer_ui::PanelContent::Toolbar { tiles, .. } = &cfg.content else { return None };
                tiles.iter().find(|t| t.control == ToolbarControl::Panel { panel: Panel::Layers })
                    .map(|t| BubbleGrab::Tile { panel: cfg.id, tile: t.id })
            }).or_else(|| layout.header.entries().find_map(|e| match e.item {
                layer_ui::HeaderItem::Tool { control: ToolbarControl::Panel { panel: Panel::Layers } } => Some(BubbleGrab::Header { id: e.id }),
                _ => None,
            })).expect("Painter Layers control");
            for (phase, pos) in [(ContactPhase::Down, [100., 24.]), (ContactPhase::Move, [720., 450.]), (ContactPhase::Up, [720., 450.])] {
                compact_session.dispatch(UiAction::Bubble { action: BubbleAction::Drag { grab, phase, position: pos, viewport: VIEWPORT, velocity: None, drop_under: layer_ui::DropSurface::Canvas } }).unwrap();
            }
            let snap = apply_host_measurements(&mut compact_session, VIEWPORT, 1., 1);
            let bubble = snap.bubbles.iter().find(|b| b.view.kind == layer_ui::BubbleKind::Layers).unwrap();
            if bubble.view.card.is_none() {
                compact_session.dispatch(UiAction::Bubble { action: BubbleAction::Tap { id: bubble.view.id, position: [720., 450.] } }).unwrap();
            }
            let mut host = WorkspaceHost::with_platform(Platform::Gtk);
            host.set_accessibility_active(true);
            host.update_snapshot(apply_host_measurements(&mut compact_session, VIEWPORT, 1., 2), 0);
            if let Some(measure) = crate::bubbles::BubblesController::measure_card(host.snapshot().map(|v| &**v), &layer_ui_kit::CAPY_METRICS) {
                compact_session.dispatch(measure).unwrap();
                host.update_snapshot(apply_host_measurements(&mut compact_session, VIEWPORT, 1., 3), 2);
            }
            let frame = host.build_scene(VIEWPORT, 1., Some(dark), 3);
            let tree = host.build_accessibility_tree();
            let row_author = format!("layer-row-{clipped_id}");
            let b = tree.nodes.iter()
                .find_map(|(_, n)| (n.author_id() == Some(row_author.as_str())).then(|| n.bounds()).flatten())
                .expect("compact bubble clipped row");
            let row_bounds = Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32);
            verify(&frame, row_bounds, &clipped_label, dark, true);
        }
    }

    #[test]
    fn layer_rename_keeps_typing_when_scrolled_out_and_ends_when_deleted() {
        let vp = [1280.0_f32, 600.0_f32];
        let mut session = test_session_with_preset(Platform::Gtk, [1280, 600], WorkspacePreset::Illustrator);
        for _ in 0..18 { session.dispatch(UiAction::Invoke { command: layer_ui::CommandId::AddLayer }).unwrap(); }
        let top_id = session.state().layers[0].id;
        session.dispatch(UiAction::Layer { action: LayerAction::BeginRename { id: top_id } }).unwrap();
        let mut snap = apply_host_measurements(&mut session, vp, 1.0, 1);
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.update_snapshot(snap.clone(), 0);
        let _ = host.build_scene(vp, 1.0, Some(true), 1_000_000);
        let rn_node = host.focus_entries().iter().find(|e| e.takes_text).expect("layer rename focus entry").node;
        host.set_focused_a11y_node_keyboard(Some(rn_node));
        let _ = host.build_scene(vp, 1.0, Some(true), 2_000_000);
        assert!(host.ime_state().enabled);

        let target = host.direct_scroll_targets().into_iter().find(|t| t.key == crate::panel_ctx::scroll_keys::LAYERS).expect("layers scroll");
        assert!(target.max_scroll_y > 200.0);
        host.sync_scroll_offset(target.key, target.max_scroll_y);
        let built = host.build_scene(vp, 1.0, Some(true), 3_000_000);
        assert!(host.target_rect(TargetQuery::LayerRenameInput).is_none(), "rename row scrolled out of view");
        assert!(built.actions.iter().all(|a| !matches!(a.unscoped(), UiAction::Layer { action: LayerAction::Rename { .. } | LayerAction::CancelRename })),
            "scrolling away must not commit or cancel: {:?}", built.actions);
        assert!(host.ime_state().enabled, "layer rename must keep typing when scrolled out");
        let _ = host.ime_event(&ctk::ImeEvent { commit: Some("Q".into()), ..Default::default() }, 4_000_000);
        assert!(host.ime_state().surrounding_text.ends_with('Q'));

        let bottom_id = session.state().layers.last().unwrap().id;
        let row = host.target_rect(TargetQuery::LayerRow(bottom_id)).expect("bottom layer in view");
        let tapped = host.pointer_click([row.x + row.width * 0.6, row.y + row.height * 0.5], vp, 4_500_000).into_ui_actions().collect::<Vec<_>>();
        assert!(tapped.iter().any(|a| matches!(a.unscoped(), UiAction::Layer { action: LayerAction::Rename { id, name } } if *id == top_id && name.ends_with('Q'))),
            "a tap on another layer commits the hidden rename: {tapped:?}");
        session.dispatch(UiAction::Layer { action: LayerAction::BeginRename { id: top_id } }).unwrap();
        snap = apply_host_measurements(&mut session, vp, 1.0, 2);
        host.update_snapshot(snap, 4_600_000);
        let _ = host.build_scene(vp, 1.0, Some(true), 4_700_000);
        host.set_focused_a11y_node_keyboard(Some(rn_node));
        let _ = host.build_scene(vp, 1.0, Some(true), 4_800_000);
        assert!(host.ime_state().enabled, "the rename opens again out of view");

        session.dispatch(UiAction::Layer { action: LayerAction::Delete { id: top_id } }).unwrap();
        snap = apply_host_measurements(&mut session, vp, 1.0, 3);
        host.update_snapshot(snap, 5_000_000);
        let _ = host.build_scene(vp, 1.0, Some(true), 6_000_000);
        assert!(!host.ime_state().enabled, "deleting the renamed layer must end the edit");
    }
}
