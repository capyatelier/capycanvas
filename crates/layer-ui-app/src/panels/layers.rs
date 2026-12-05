use std::{cell::Cell, collections::HashMap, sync::Arc};

use accesskit::{Action, NodeId, Role};
use ctk::a11y::{FocusPriority, labeled_button, labeled_node};
use ctk::{
    DEFAULT_DRAG_SLOP, DoubleClickTracker, Effect, GestureArbiter,
    GestureDecision, ImeCursorState, ImeEvent, InlineEditResult, InlineEditorGeometry,
    InlineTextEditor, Interaction, KeyPress, PointerEvent, PointerPhase, ScrollAreaKey,
    ScrollBinding, ScrollView, SliderGroup, Span, Update, VirtualList, allows_drag_scroll,
    hash_key, in_scroll_hit_range, place,
};
use ctk_scene::{CursorIcon, Rect, ScrollId, TransformId};
use layer_ui::{
    CommandId, ContextMenu, LayerAction, LayerDropSurface,
    LayerFooterButton, LayerState, MessageId, NativeCaption, NumericControl,
    PanelScrollMeasurement, PointerKind, SelectionAction, SelectionMode, UiAction, UiSnapshot,
};
use layer_ui_kit::components::controls::paint_blend_menu_button;
use layer_ui_kit::components::layer_row::{
    LAYER_SWIPE_RIGHT_OVERSCROLL, LAYER_SWIPE_RIGHT_THRESHOLD, LAYER_SWIPE_SNAP_FRACTION,
    LayerFooterSlots, LayerHeaderSlots, LayerRowControl, LayerRowElement, LayerRowInteraction, LayerRowView,
    SwipeReturn, layer_footer_button_icon, layer_swipe_action_rect, layer_swipe_visual,
    paint_add_paper_row, paint_layer_connections_mode, paint_layer_drag_ghost, paint_layer_drop_hint,
    paint_layer_footer_button, paint_layer_header_toggle, paint_layer_swipe_action,
    resolve_layer_drop_kind,
};
use layer_ui_kit::metrics::layers::*;

use crate::a11y::{
    LAYER_BLEND_NODE_ID, LAYER_DELETE_NODE_ID, LAYER_NEW_NODE_ID, LAYER_RENAME_NODE_ID, LAYER_RENAME_RUN_NODE_ID,
    LAYERS_LIST_NODE_ID, layer_name_node_id, layer_row_node_id, layer_selection_node_id,
    layer_visibility_node_id,
};
use crate::panels::{
    AppIntent, AppSliderGroup, PanelEvent, PanelEventCtx, PanelMeasureContext,
    PanelModule, PanelPart, cancel_slider_group, handle_scroll_view_pointer,
    handle_scrollbar_pointer, handle_slider_group_pointer, bind_context_menu, handle_menu_pointer, bind_panel_button, PanelButtonOptions,
};
use crate::popup::active_document_id_str;
use crate::{
    SliderId, host::DirectGestureBinding, inventory::ElementKind,
    panel_ctx::PanelContentContext, property_nodes::PropertyTarget,
    targets::{A11yBinding, LayerA11yKind, hit_test_layer_row_scrolled, hit_test_scroll},
};

pub const LAYER_THUMB_TEXTURE_BASE: u64 = 30_000;
pub const LAYER_THUMB_POOL_CAPACITY: usize = 96;

const POLICY_SWIPE_OFFSET_EPSILON: f32 = 0.1;
const POLICY_SWIPE_TRAY_SHOW_THRESHOLD: f32 = 4.0;

fn footer_more_key() -> u64 { hash_key((9u8, 0u64)) }
fn drop_target_at(ctx: &PanelEventCtx<'_>, source: u64, pos: [f32; 2]) -> Option<(u64, f32, LayerDropSurface)> {
    let (id, geometry) = hit_test_layer_row_scrolled(ctx.hits, ctx.parts, ctx.panel_mount, pos, ctx.scroll_offsets)?;
    if id == source { return None; }
    let fraction = ((pos[1] - geometry.row.y) / geometry.row.height.max(1.0)).clamp(0.0, 1.0);
    let surface = if geometry.thumb.contains(pos) { LayerDropSurface::Thumbnail } else { LayerDropSurface::Row };
    Some((id, fraction, surface))
}

pub(crate) fn mask_action_key(document: u64, id: u64) -> u64 { hash_key((3u8, document, id)) }
pub(crate) fn sel_action_key(document: u64, id: u64) -> u64 { hash_key((5u8, document, id)) }

fn row_control_claims(part: &PanelPart, document: u64) -> bool {
    match part {
        PanelPart::LayerRow { document: claimed, .. } => *claimed == document,
        PanelPart::Action { key, action: UiAction::Layer { action: LayerAction::Select { id, mask: true } } } =>
            *key == mask_action_key(document, *id),
        PanelPart::Action { key, action: UiAction::Layer { action: LayerAction::ToggleSelection { id } } } =>
            *key == sel_action_key(document, *id),
        _ => true,
    }
}
pub(crate) fn row_control_is_live(part: &PanelPart, snapshot: &UiSnapshot) -> bool {
    if !row_control_claims(part, snapshot.document.document_file.epoch) { return false; }
    let exists = |id, mask: bool| snapshot.document.layers.iter().any(|l| l.id == id && (!mask || l.has_mask));
    match part {
        PanelPart::LayerRow { id, .. } | PanelPart::Action { action: UiAction::Layer { action: LayerAction::ToggleSelection { id } }, .. } => exists(*id, false),
        PanelPart::Action { action: UiAction::Layer { action: LayerAction::Select { id, mask: true } }, .. } => exists(*id, true),
        _ => true,
    }
}

struct LayerRowDrag {
    document: u64,
    id: u64,
    thumbnail_rect: Rect,
    transform_id: Option<TransformId>,
    scroll_binding: Option<(ScrollId, Option<TransformId>, f32, f32)>,
    can_swipe_left: bool,
    can_reorder: bool,
    prefer_drag: bool,
    right_swipe: Option<LayerAction>,
    arbiter: GestureArbiter,
    drop_target: Option<(u64, f32, LayerDropSurface)>,
}

pub struct LayersPanel {
    pub(crate) sliders: AppSliderGroup,
    pub(crate) scroll: ScrollView,
    row_drag: Option<LayerRowDrag>,
    swipe_offsets: HashMap<u64, f32>,
    swipe_returns: HashMap<u64, SwipeReturn>,
    footer_more: Cell<Option<(NodeId, Rect, f32)>>,
    rename_node: NodeId,
    inline_rename: Option<(u64, InlineTextEditor)>,
    optimistic_rename_layer: Option<u64>,
    last_layer_click: DoubleClickTracker<u64>,
    rename_box: Cell<Option<(Rect, f32)>>,
    last_scale: f32,
    revision: u64,
}

fn layer_msg(action: LayerAction) -> AppIntent { AppIntent::Ui(UiAction::Layer { action }) }

impl LayersPanel {
    pub fn new(scroll_key: ScrollAreaKey, rename_node: NodeId) -> Self {
        Self {
            sliders: SliderGroup::with_filter(|id| matches!(id, SliderId::LayerOpacity(_))),
            scroll: ScrollView::new(scroll_key),
            row_drag: None, swipe_offsets: HashMap::new(), swipe_returns: HashMap::new(),
            footer_more: Cell::new(None),
            rename_node, inline_rename: None,
            optimistic_rename_layer: None, last_layer_click: DoubleClickTracker::new(),
            rename_box: Cell::new(None), last_scale: 1.0, revision: 0,
        }
    }

    fn open_footer_more(&self, ctx: &mut PanelEventCtx<'_>) -> Update<AppIntent> {
        let Some((node, anchor, width)) = self.footer_more.get() else { return Update::ignored() };
        let Some(snapshot) = ctx.snapshot else { return Update::ignored() };
        let overflow = layer_ui::layer_footer_overflow(&snapshot.document.layer_tools.footer, width);
        if let Some(layer) = snapshot.document.layer_tools.editing_layer.as_ref() {
            let target = layer_ui::LayerContextTarget { document_epoch: snapshot.document.document_file.epoch, layer: layer.id, mask: layer.mask_selected };
            return Update::intent(AppIntent::RequestLayerContextMenu { request: ctx.alloc_action_seq(), target, anchor, mount: ctx.panel_mount, opener: Some(node), overflow }).with_focus(node);
        }
        if overflow.is_empty() { return Update::ignored(); }
        let model = ContextMenu { title: snapshot.settings.localization.text(MessageId::WORKSPACE_CONTROL_LAYER_ACTIONS).to_string(), sections: vec![overflow] };
        Update::intent(AppIntent::OpenContextMenu { key: crate::AppPopupKey::ContextMenu(footer_more_key()), model, anchor, opener: Some((ctx.panel_mount, Some(node))) }).with_focus(node)
    }

    fn open_row_context(&self, part: Option<&PanelPart>, anchor: Rect, opener: Option<NodeId>, ctx: &mut PanelEventCtx<'_>) -> Update<AppIntent> {
        if self.inline_rename.is_some() { return Update::ignored(); }
        let Some(snapshot) = ctx.snapshot else { return Update::ignored() };
        let Some(part) = part.filter(|part| row_control_is_live(part, snapshot)) else { return Update::ignored() };
        let document = snapshot.document.document_file.epoch;
        let (layer, mask) = match part {
            PanelPart::LayerRow { id, .. } => (*id, false),
            PanelPart::Action { action: UiAction::Layer { action: LayerAction::Select { id, mask: true } }, .. } => (*id, true),
            _ => return Update::ignored(),
        };
        let opener = opener.or_else(|| {
            if mask {
                let base = crate::panel_ctx::panel_button_base_node(layer_ui::Panel::Layers, &super::PanelPartKey::Action(mask_action_key(document, layer)))?;
                Some(if self.rename_node == LAYER_RENAME_NODE_ID { base } else { ctk::a11y::keyed_node(base.0, ctx.panel_mount) })
            } else {
                Some(layer_row_node_id(ctx.panel_mount, active_document_id_str(snapshot), layer))
            }
        });
        let target = layer_ui::LayerContextTarget { document_epoch: document, layer, mask };
        let update = Update::intent(AppIntent::RequestLayerContextMenu { request: ctx.alloc_action_seq(), target, anchor, mount: ctx.panel_mount, opener, overflow: Vec::new() });
        if let Some(node) = opener { update.with_focus(node) } else { update }
    }

    pub(crate) fn extra_revision(&self) -> u64 { self.revision }
    pub(crate) fn has_extra_interaction(&self) -> bool { self.row_drag.is_some() }
    fn bump(&mut self) { self.revision = self.revision.wrapping_add(1); }

    pub(crate) fn inline_rename_editor(&self) -> Option<(u64, &InlineTextEditor)> {
        self.inline_rename.as_ref().map(|(id, editor)| (*id, editor))
    }
    pub(crate) fn rename_focus_node(&self) -> NodeId { self.rename_node }
    pub(crate) fn set_inline_rename_text(&mut self, text: &str) {
        if let Some((_, e)) = self.inline_rename.as_mut() { e.set_text_and_select_end(text); self.bump(); }
    }
    pub(crate) fn sync_rename_box(&mut self) {
        if let (Some((_, ed)), Some((r, s))) = (self.inline_rename.as_mut(), self.rename_box.get()) {
            ed.set_box_rect(r, s);
        }
    }
    pub(crate) fn on_scroll_built(&mut self, binding: ScrollBinding) {
        self.scroll.on_binding(binding);
        if let Some(d) = self.row_drag.as_mut() && let Some(b) = d.scroll_binding.as_mut() {
            (b.0, b.1, b.2) = (binding.scroll_id, Some(binding.transform_id), binding.max_scroll_y);
        }
    }

    fn begin_swipe_return(&mut self, id: u64, from: f32, to: f32, now_ns: u64) {
        if (from - to).abs() > POLICY_SWIPE_OFFSET_EPSILON {
            self.swipe_returns.insert(id, SwipeReturn { from, to, start_ns: now_ns });
        } else {
            self.swipe_returns.remove(&id);
        }
        if to.abs() <= POLICY_SWIPE_OFFSET_EPSILON { self.swipe_offsets.remove(&id); }
        else { self.swipe_offsets.insert(id, to); }
    }

    pub(crate) fn active_direct_gesture(&self) -> Option<DirectGestureBinding> {
        if let Some(binding) = self.sliders.direct_gesture() { return Some(binding); }
        let Some(drag) = &self.row_drag else { return self.scroll.direct_gesture() };
        match drag.arbiter.decision {
            GestureDecision::VerticalScroll => {
                let (_, Some(tx), max_y, start_y) = drag.scroll_binding? else { return None };
                Some(DirectGestureBinding::Scroll {
                    key: self.scroll.key(), transform_id: tx, origin_y: drag.arbiter.origin[1],
                    start_offset_y: start_y, max_scroll_y: max_y, slop_cleared: true,
                })
            }
            GestureDecision::HorizontalSwipe => {
                let min_x = if drag.can_swipe_left { -SWIPE_REVEAL_WIDTH } else { 0.0 };
                let max_x = drag.right_swipe.as_ref().map_or(0.0, |_| LAYER_SWIPE_RIGHT_THRESHOLD + LAYER_SWIPE_RIGHT_OVERSCROLL);
                Some(DirectGestureBinding::Translate {
                    transforms: ctk::DirectTransforms::One(drag.transform_id?), origin: drag.arbiter.origin, base_offset: [0.0, 0.0],
                    axis_mask: [1.0, 0.0], clamp_min: [min_x, 0.0], clamp_max: [max_x, 0.0],
                })
            }
            GestureDecision::Undecided | GestureDecision::Drag => None,
        }
    }

    fn start_rename(&mut self, id: u64, snapshot: Option<&UiSnapshot>, scale: f32) {
        self.last_scale = scale;
        let init = snapshot.and_then(|s| s.document.layers.iter().find(|l| l.id == id)).map_or("", |l| l.label.as_str());
        self.inline_rename = Some((id, InlineTextEditor::new(init, RENAME_FONT_SIZE, scale)));
        self.bump();
    }
    fn finish_rename(&mut self, id: u64, name: Option<&str>) -> Update<AppIntent> {
        (self.inline_rename, self.optimistic_rename_layer) = (None, None);
        self.rename_box.set(None);
        self.bump();
        let action = match name.map(str::trim).filter(|s| !s.is_empty()) {
            Some(trimmed) => LayerAction::Rename { id, name: trimmed.to_owned() },
            None => LayerAction::CancelRename,
        };
        Update::intent(layer_msg(action)).with_ime_changed()
    }
    fn commit_rename_on_focus_lost(&mut self) -> Update<AppIntent> {
        let Some((id, ed)) = self.inline_rename.take() else { return Update::ignored() };
        let mut upd = self.finish_rename(id, Some(ed.committed_text().as_str()));
        upd.consumed = false;
        upd
    }
    fn active_drag_id(&self) -> Option<u64> {
        self.row_drag.as_ref().filter(|d| d.can_reorder && d.arbiter.decision == GestureDecision::Drag).map(|d| d.id)
    }
    fn drop_hint(&self) -> Option<(u64, f32, LayerDropSurface)> {
        self.row_drag.as_ref().filter(|d| d.arbiter.decision == GestureDecision::Drag)?.drop_target
    }

    fn handle_pointer(&mut self, event: &PointerEvent, part: Option<&PanelPart>, hit_r: Rect, ctx: &mut PanelEventCtx<'_>) -> Update<AppIntent> {
        self.last_scale = ctx.scale;
        let document = ctx.snapshot.map_or(0, |s| s.document.document_file.epoch);
        if self.row_drag.as_ref().is_some_and(|drag| drag.document != document) { return self.cancel_interaction(); }
        if event.phase == PointerPhase::Down && part.is_some_and(|part| !ctx.snapshot.map_or_else(|| row_control_claims(part, document), |snapshot| row_control_is_live(part, snapshot))) { return Update::consumed(); }
        if let Some(u) = handle_menu_pointer(event, part, hit_r, ctx) { return u; }
        if let Some(u) = handle_slider_group_pointer(&mut self.sliders, event, part, hit_r, ctx) { return u; }
        if let Some(u) = handle_scrollbar_pointer(&mut self.scroll, event, part) { return u; }
        match event.phase {
            PointerPhase::Down => match part {
                Some(PanelPart::Action { action, .. }) => {
                    if let UiAction::Layer { action: LayerAction::Select { id, mask: true } } = action {
                        if event.modifiers.ctrl || event.modifiers.logo {
                            return Update::intent(AppIntent::Ui(UiAction::Selection {
                                action: SelectionAction::LoadThumbnail { id: *id, mask: true, shift: event.modifiers.shift, alt: event.modifiers.alt },
                            }));
                        }
                    }
                    if let UiAction::Layer { action: LayerAction::ToggleSelection { id } } = action {
                        if event.modifiers.shift { return Update::intent(layer_msg(LayerAction::SelectRow { id: *id, extend: true, toggle: true })); }
                    }
                    handle_scroll_view_pointer(&mut self.scroll, event, part, ctx)
                }
                Some(PanelPart::LayerRenameInput { .. }) => {
                    self.sync_rename_box();
                    if let Some((_, editor)) = self.inline_rename.as_mut() {
                        editor.move_to_point(event.pos, layer_ui_kit::CAPY_METRICS.spacing.sm);
                    }
                    self.bump();
                    Update::consumed().with_focus(self.rename_node).with_ime_changed()
                },
                Some(PanelPart::LayerRow { id, tx, geometry, can_swipe_left, right_swipe, .. }) => {
                    let geometry = geometry.at_body(hit_r);
                    let can_rename = ctx.snapshot.and_then(|s| s.document.layers.iter().find(|l| l.id == *id)).is_some_and(|l| l.can_rename);
                    if self.last_layer_click.record(*id, event.pos, event.now_ns) && can_rename {
                        self.start_rename(*id, ctx.snapshot, ctx.scale);
                        self.optimistic_rename_layer = Some(*id);
                        return Update::intent(layer_msg(LayerAction::BeginRename { id: *id }))
                            .with_focus(self.rename_node).with_ime_changed();
                    }
                    let others: Vec<_> = self.swipe_offsets.iter().filter(|&(&k, _)| k != *id).map(|(&k, &v)| (k, v)).collect();
                    let cleared = !others.is_empty();
                    for (oid, ov) in others { self.begin_swipe_return(oid, ov, 0.0, event.now_ns); }
                    if cleared { self.bump(); }
                    let skey = self.scroll.key();
                    let scroll_binding = hit_test_scroll(ctx.hits, ctx.parts, event.pos)
                        .filter(|(_, _, key, ..)| *key == skey)
                        .map(|(_, _, _, sid, stx, max_y, _)| (sid, Some(stx), max_y, self.scroll.offset_y()));
                    let source = match event.source {
                        ctk::PointerSource::Mouse { .. } => PointerKind::Mouse,
                        ctk::PointerSource::Pen { .. } => PointerKind::Pen,
                        ctk::PointerSource::Touch { .. } => PointerKind::Touch,
                    };
                    let layer = ctx.snapshot.and_then(|s| s.document.layers.iter().find(|l| l.id == *id));
                    let handle = geometry.grip.is_some_and(|grip| grip.contains(event.pos));
                    let at_rest = self.swipe_offsets.get(id).is_none_or(|offset| offset.abs() <= POLICY_SWIPE_OFFSET_EPSILON);
                    let can_reorder = layer.is_some_and(|l| l.can_drag(source, handle, at_rest));
                    self.row_drag = Some(LayerRowDrag {
                        document, id: *id, thumbnail_rect: geometry.thumb, transform_id: Some(*tx), scroll_binding,
                        can_swipe_left: *can_swipe_left, can_reorder, prefer_drag: handle && can_reorder, right_swipe: right_swipe.clone(),
                        arbiter: GestureArbiter::new(event.pos, event.now_ns, DEFAULT_DRAG_SLOP), drop_target: None,
                    });
                    let mut upd = Update::consumed().with_scroll_capture(skey);
                    if self.inline_rename.is_none() {
                        upd = upd.with_long_press();
                    }
                    upd.rebuild = cleared;
                    upd
                }
                _ => handle_scroll_view_pointer(&mut self.scroll, event, part, ctx),
            },
            PointerPhase::Move => {
                let Some(drag) = self.row_drag.as_mut() else { return handle_scroll_view_pointer(&mut self.scroll, event, part, ctx); };
                let (mut resp, [ox, oy]) = (Update::consumed(), drag.arbiter.origin);
                let (dx, dy) = (event.pos[0] - ox, event.pos[1] - oy);
                let can_scroll = drag.scroll_binding.is_some_and(|(_, _, max_y, _)| max_y > 0.5);
                let allow_swipe = allows_drag_scroll(event.source);
                match drag.arbiter.arbitrate(event.pos, event.source, allow_swipe && drag.can_swipe_left, allow_swipe && drag.right_swipe.is_some(), can_scroll, drag.prefer_drag) {
                    GestureDecision::Undecided => {}
                    GestureDecision::HorizontalSwipe => {
                        let max_r = LAYER_SWIPE_RIGHT_THRESHOLD + LAYER_SWIPE_RIGHT_OVERSCROLL;
                        let clamped = if dx < 0.0 && drag.can_swipe_left { dx.clamp(-SWIPE_REVEAL_WIDTH, 0.0) }
                            else if dx > 0.0 && drag.right_swipe.is_some() { dx.clamp(0.0, max_r) } else { 0.0 };
                        self.swipe_returns.remove(&drag.id);
                        self.swipe_offsets.insert(drag.id, clamped);
                        if let Some(tx) = drag.transform_id { resp.push_effect(Effect::OverrideTransform(tx, [clamped, 0.0])); }
                        self.bump();
                        resp.rebuild = true;
                    }
                    GestureDecision::VerticalScroll => {
                        drag.arbiter.update_velocity(event.pos, event.now_ns);
                        if let Some((_, stx, max_y, start_y)) = drag.scroll_binding { self.scroll.apply_offset(start_y - dy, max_y, stx, &mut resp); }
                    }
                    GestureDecision::Drag => {
                        let next = drag.can_reorder.then(|| drop_target_at(ctx, drag.id, event.pos)).flatten();
                        if next != drag.drop_target {
                            drag.drop_target = next;
                            self.bump();
                            resp.rebuild = true;
                        }
                    }
                }
                resp
            }
            PointerPhase::Up => {
                let Some(drag) = self.row_drag.take() else { return handle_scroll_view_pointer(&mut self.scroll, event, part, ctx); };
                let clear_tx = match (drag.arbiter.decision, drag.scroll_binding) {
                    (GestureDecision::VerticalScroll, Some((_, Some(tx), _, _))) => Some(tx),
                    _ => drag.transform_id,
                };
                let mut resp = Update::consumed().with_release().with_clear_override_opt(clear_tx);
                match drag.arbiter.decision {
                    GestureDecision::Undecided => {
                        let layer = ctx.snapshot.and_then(|s| s.document.layers.iter().find(|l| l.id == drag.id));
                        let on_thumb = drag.thumbnail_rect.contains(event.pos);
                        let ctrl_meta = event.modifiers.ctrl || event.modifiers.logo;
                        if on_thumb && ctrl_meta && layer.is_some_and(|l| !l.group) {
                            resp.push_intent(AppIntent::Ui(UiAction::Selection { action: SelectionAction::LoadThumbnail { id: drag.id, mask: false, shift: event.modifiers.shift, alt: event.modifiers.alt } }));
                        } else if on_thumb && layer.is_some_and(|l| l.group) {
                            resp.push_intent(layer_msg(LayerAction::Collapse { id: drag.id }));
                        } else if event.modifiers.shift || ctrl_meta {
                            resp.push_intent(layer_msg(LayerAction::SelectRow { id: drag.id, extend: event.modifiers.shift, toggle: ctrl_meta }));
                        } else {
                            resp.push_intent(layer_msg(LayerAction::Select { id: drag.id, mask: false }));
                        }
                    }
                    GestureDecision::HorizontalSwipe => {
                        let dx = event.pos[0] - drag.arbiter.origin[0];
                        if dx <= -(SWIPE_REVEAL_WIDTH * LAYER_SWIPE_SNAP_FRACTION) {
                            self.begin_swipe_return(drag.id, dx.max(-SWIPE_REVEAL_WIDTH), -SWIPE_REVEAL_WIDTH, event.now_ns);
                        } else {
                            self.begin_swipe_return(drag.id, dx, 0.0, event.now_ns);
                            if dx >= LAYER_SWIPE_RIGHT_THRESHOLD && let Some(a) = drag.right_swipe { resp.push_intent(layer_msg(a)); }
                        }
                    }
                    GestureDecision::VerticalScroll => if let Some((sid, tx, max_y, _)) = drag.scroll_binding {
                        self.scroll.maybe_start_fling(sid, tx, drag.arbiter.velocity[1], max_y, event.now_ns, &mut resp);
                    },
                    GestureDecision::Drag => if drag.can_reorder && let Some((target, fraction, surface)) = drop_target_at(ctx, drag.id, event.pos) {
                        resp.push_intent(layer_msg(LayerAction::Drop { id: drag.id, target, fraction, surface }));
                    },
                }
                if drag.arbiter.decision != GestureDecision::Undecided { self.bump(); resp.rebuild = true; }
                resp
            }
            PointerPhase::Cancel | PointerPhase::Leave => self.cancel_interaction(),
        }
    }

    fn handle_key(&mut self, key: &KeyPress, focused: Option<NodeId>) -> Update<AppIntent> {
        self.sync_rename_box();
        if let Some((id, editor)) = self.inline_rename.as_mut() {
            if focused.is_some_and(|f| f != self.rename_node) { return Update::ignored(); }
            let (id, res) = (*id, editor.handle_key(key));
            self.bump();
            return match res {
                InlineEditResult::Continue => Update::consumed().with_ime_changed(),
                InlineEditResult::Commit(name) => self.finish_rename(id, Some(name.as_str())),
                InlineEditResult::Cancel => self.finish_rename(id, None),
            };
        }
        Update::ignored()
    }
    fn handle_ime(&mut self, ime: &ImeEvent) -> Update<AppIntent> {
        self.sync_rename_box();
        let Some((_, e)) = self.inline_rename.as_mut() else { return Update::ignored() };
        e.apply_ime(ime);
        self.bump();
        Update::consumed().with_ime_changed()
    }
    fn cancel_interaction(&mut self) -> Update<AppIntent> {
        let mut resp = cancel_slider_group(&mut self.sliders);
        resp.merge(self.scroll.cancel_drag());
        if let Some(drag) = self.row_drag.take() {
            self.swipe_offsets.remove(&drag.id);
            self.swipe_returns.remove(&drag.id);
            self.bump();
            let clear_tx = drag.scroll_binding.and_then(|(_, stx, _, _)| stx).or(drag.transform_id);
            resp.merge(Update::consumed().with_release().with_clear_override_opt(clear_tx).with_rebuild());
        }
        resp
    }
    pub(crate) fn clear_rename_state(&mut self) -> bool {
        let had = self.inline_rename.is_some() || self.optimistic_rename_layer.is_some();
        self.inline_rename = None;
        self.optimistic_rename_layer = None;
        self.rename_box.set(None);
        if had { self.bump(); }
        had
    }
    pub(crate) fn reconcile_layers(&mut self, snapshot: &UiSnapshot, scale: f32, allow_rename: bool) -> bool {
        self.last_scale = scale;
        let mut changed = self.sliders.reconcile(snapshot.acked_action_seq);
        if !allow_rename {
            return changed | self.clear_rename_state();
        }
        match snapshot.document.layer_tools.rename_layer {
            Some(id) => {
                if self.optimistic_rename_layer == Some(id) { self.optimistic_rename_layer = None; }
                if self.inline_rename.as_ref().map(|(rid, _)| *rid) != Some(id) { self.start_rename(id, Some(snapshot), scale); changed = true; }
            }
            None if self.optimistic_rename_layer.is_none() && self.inline_rename.is_some() => {
                self.clear_rename_state();
                changed = true;
            }
            None => {}
        }
        self.sync_rename_box();
        changed
    }
}

impl PanelModule for LayersPanel {
    fn active_editor(&self, node: NodeId) -> Option<&InlineTextEditor> {
        if node != self.rename_node { return None; }
        self.inline_rename_editor().map(|(_, editor)| editor)
    }
    fn ime_state(&mut self) -> Option<ImeCursorState> {
        self.sync_rename_box();
        self.inline_rename.as_mut().map(|(_, editor)| editor.ime_state())
    }


    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let (height, measurement) = measure_layers(ctx, false);
        (height, Some(measurement))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        self.footer_more.set(None);
        let rename_geom = self.inline_rename.as_ref().map(|(id, e)| (*id, e.paint_geometry()));
        let state = LayersPaintState {
            thumbnails: &ctx.shared.layer_thumbnails, swipe_offsets: &self.swipe_offsets,
            dragging_id: self.active_drag_id(), drop_hint: self.drop_hint(),
            inline_rename: rename_geom.as_ref().map(|(id, g)| (*id, g)), footer_more: &self.footer_more,
        };
        let rename_box = (body.width >= MIN_BODY_WIDTH && body.height >= MIN_BODY_HEIGHT)
            .then(|| paint_layers_content(ctx, body, &state)).flatten();
        self.rename_box.set(rename_box.map(|r| (r, self.last_scale)));
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => self.handle_pointer(event, part, hit_rect, ctx),
            PanelEvent::SecondaryClick { event: ctk::SecondaryClickEvent { pos, .. }, part, ctx, .. }
            | PanelEvent::LongPress { event: ctk::LongPressEvent { pos, .. }, part, ctx, .. } => self.open_row_context(part, Rect::new(pos[0], pos[1], 1.0, 1.0), None, ctx),
            PanelEvent::ContextMenu { part, anchor, opener, ctx } => self.open_row_context(Some(part), anchor, Some(opener), ctx),
            PanelEvent::Activate { key, ctx, .. } if key == footer_more_key() => self.open_footer_more(ctx),
            PanelEvent::Scroll { delta, part: PanelPart::ScrollArea { tx, max_scroll_y, .. }, .. } => self.scroll.handle_wheel(delta[1], *max_scroll_y, Some(*tx)),
            PanelEvent::Key { key, focused, .. } => self.handle_key(key, focused),
            PanelEvent::Ime(i) => self.handle_ime(i),
            PanelEvent::FocusLost(node) if node == self.rename_node => self.commit_rename_on_focus_lost(),
            PanelEvent::Cancel => self.cancel_interaction(),
            PanelEvent::Reconcile { snapshot: s, scale } => { self.reconcile_layers(s, scale, false); Update::ignored() }
            _ => Update::ignored(),
        }
    }
}

pub(crate) fn measure_layers(ctx: &PanelMeasureContext<'_>, compact: bool) -> (f32, PanelScrollMeasurement) {
    let fixed = if compact { layer_ui::PANEL_CONTENT_INSET * 2. } else { HEADER_HEIGHT + FOOTER_HEIGHT + MEASURE_EXTRA_HEIGHT };
    let stride = ctx.metrics.layer_row_stride();
    let rows = ctx.snapshot.document.layers.len() + usize::from(ctx.snapshot.document.layer_tools.add_paper.is_some());
    (fixed + rows as f32 * stride, PanelScrollMeasurement { fixed_height: fixed, unit_height: stride })
}

struct LayersPaintState<'a> {
    thumbnails: &'a HashMap<(u64, bool), (u64, u64)>,
    swipe_offsets: &'a HashMap<u64, f32>,
    dragging_id: Option<u64>,
    drop_hint: Option<(u64, f32, LayerDropSurface)>,
    inline_rename: Option<(u64, &'a InlineEditorGeometry)>,
    footer_more: &'a Cell<Option<(NodeId, Rect, f32)>>,
}

fn resolve_thumbnail(ctx: &mut PanelContentContext<'_>, thumbs: &HashMap<(u64, bool), (u64, u64)>, id: u64, rev: u64, mask: bool) -> Option<u64> {
    let hit = thumbs.get(&(id, mask)).copied();
    if hit.is_none_or(|(r, _)| r != rev) { ctx.output.requested_thumbnails.push((id, rev, mask)); }
    hit.map(|(_, tex)| tex)
}

fn paint_layers_content(ctx: &mut PanelContentContext<'_>, body: Rect, state: &LayersPaintState<'_>) -> Option<Rect> {
    let (snapshot, m) = (ctx.snapshot, ctx.theme.metrics);
    let doc_id_str = active_document_id_str(snapshot);
    let doc_id_arc: Option<Arc<str>> = doc_id_str.map(Arc::<str>::from);
    let (sp, pad) = (m.spacing, m.spacing.pad_compact);
    let compact = ctx.bubble_card().is_some_and(|(_, card)| !card.full);
    let header_r = place(body, Span::inset(pad, HEADER_MIN_WIDTH), Span::start(pad, HEADER_HEIGHT));
    if !compact { paint_layers_header(ctx, header_r, doc_id_arc.as_ref()); }

    let show_footer = !compact && body.height >= HEADER_HEIGHT + FOOTER_HEIGHT + FOOTER_SHOW_MIN_LIST_HEIGHT;
    let footer_h = if show_footer { FOOTER_HEIGHT + pad } else { 0.0 };
    let (list_y, bottom_pad) = if compact { (body.y + layer_ui::PANEL_CONTENT_INSET, layer_ui::PANEL_CONTENT_INSET) } else { (header_r.max_y() + sp.sm, pad) };
    let list_vp = Rect::new(body.x, list_y, body.width, (body.max_y() - list_y - footer_h - bottom_pad).max(LIST_MIN_HEIGHT));
    let (layers, add_paper) = (&snapshot.document.layers, snapshot.document.layer_tools.add_paper.as_ref());
    let list = VirtualList::new(layers.len() + usize::from(add_paper.is_some()), m.layer_row_stride(), m.layer_row_height);
    let list_node = ctx.scoped_node(LAYERS_LIST_NODE_ID);
    if ctx.interactive() {
        ctx.declare(None, list_node, || labeled_node(Role::List, "layer-list", snapshot.settings.localization.text(MessageId::WORKSPACE_PANEL_LAYERS).as_ref(), Some(list_vp)));
    }
    let mut rename_box = None;
    ctx.with_scroll(list_vp, list.height(), |ctx, scope| {
        let rows = list.rows(-scope.offset_y, list_vp.height);
        paint_layer_connections_mode(&mut ctx.paint, ctx.theme, list_vp, layers, &snapshot.document.layer_tools.connections,
            rows.start.min(layers.len())..rows.end.min(layers.len()), compact);
        for idx in rows {
            let row_r = list.row(list_vp.width, idx).translate(list_vp.x, list_vp.y);
            if idx == layers.len() {
                if let Some(ap) = add_paper {
                    let key = hash_key((11u8, 0u64));
                    const ADD_PAPER_ICON: &str = "layer-paper-symbolic";
                    let (icon, st) = (ap.icon.as_deref().unwrap_or(ADD_PAPER_ICON), ctx.interaction_for_action(key, None));
                    paint_add_paper_row(&mut ctx.paint, ctx.theme, row_r, icon, &ap.label, st);
                    ctx.record(ElementKind::Button, row_r, Some(&ap.label));
                    if ctx.interactive() && in_scroll_hit_range(row_r.y - scope.offset_y, row_r.height, list_vp) {
                        ctx.push_action_hit(row_r, key, UiAction::Effect { action: ap.action.clone() });
                    }
                }
                continue;
            }
            let layer = &layers[idx];
            let swipe_dx = state.swipe_offsets.get(&layer.id).copied().unwrap_or(0.0);
            let off_x = if swipe_dx.abs() > POLICY_SWIPE_OFFSET_EPSILON { swipe_dx } else { 0.0 };
            let row_tx = ctx.alloc_transform(PropertyTarget::LayerRow(ctx.panel_mount, layer.id), Some(scope.transform), [off_x, 0.0], [1.0, 1.0]);
            if swipe_dx < -POLICY_SWIPE_TRAY_SHOW_THRESHOLD && !layer.swipe_actions.is_empty() {
                let count = layer.swipe_actions.len().min(3);
                for (ai, sa) in layer.swipe_actions.iter().take(count).enumerate() {
                    let (ar, key) = (layer_swipe_action_rect(row_r, count, ai), hash_key((1u8, layer.id, ai)));
                    let ((tone, icon), st) = (layer_swipe_visual(sa.id), ctx.action_state(key, sa.enabled));
                    paint_layer_swipe_action(&mut ctx.paint, ctx.theme, ar, icon, sa.label.as_ref(), tone, st);
                    if sa.enabled { ctx.push_action_hit(ar, key, UiAction::Layer { action: sa.action.clone() }); }
                }
            }
            let layout = LayerRowLayout { idx, row_r, row_tx, swipe_dx, list_node, compact };
            let (row_rename, thumb_r) = paint_layer_row(ctx, state, layer, layout, doc_id_str, doc_id_arc.as_ref());
            if row_rename.is_some() { rename_box = row_rename; }
            if state.dragging_id == Some(layer.id) { paint_layer_drag_ghost(&mut ctx.paint, ctx.theme, row_r, &layer.label); }
            if let Some((target, frac, surface)) = state.drop_hint && target == layer.id {
                let kind = resolve_layer_drop_kind(layer.group, layer.paper.is_some(), frac, surface == LayerDropSurface::Thumbnail);
                paint_layer_drop_hint(&mut ctx.paint, ctx.theme, row_r, thumb_r, kind);
            }
        }
    });
    if show_footer { state.footer_more.set(paint_layers_footer(ctx, Rect::new(header_r.x, body.max_y() - FOOTER_HEIGHT - pad, header_r.width, FOOTER_HEIGHT))); }
    rename_box
}

fn paint_layers_header(ctx: &mut PanelContentContext<'_>, rect: Rect, doc_id: Option<&Arc<str>>) {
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
    let bl = paint_blend_menu_button(&mut ctx.paint, ctx.theme, hs.blend, blend_label, blend_state);
    ctx.record(ElementKind::MenuButton, hs.blend, Some(blend_label));
    ctx.record(ElementKind::TextRun, bl.text_rect, Some(blend_label));
    ctx.record(ElementKind::Icon, bl.chevron_rect, Some("layer-chevron-down-symbolic"));
    super::bind_button_target(ctx, hs.blend, blend_part, blend_node, blend_label, PanelButtonOptions {
        enabled: blend_enabled, has_popup: true, author_id: Some("layer-blend"), cursor: CursorIcon::Default, ..Default::default()
    });
    ctx.compact_opacity_slider(SliderId::LayerOpacity(layer_id), &NumericControl::layer_opacity(), opacity, hs.slider, controls.opacity && ed.is_some());

    let att = &tools.attachment;
    let toggles = [
        ("alpha-lock", "layer-alpha-lock-symbolic", ed.is_some_and(|l| l.alpha_locked), controls.alpha_lock && ed.is_some(), ed.map(|l| LayerAction::AlphaLock { id: l.id, value: !l.alpha_locked })),
        ("lock", "layer-lock-symbolic", ed.is_some_and(|l| l.locked), controls.edit_lock && ed.is_some(), ed.map(|l| LayerAction::Lock { id: l.id, value: !l.locked })),
        ("clip", att.icon, att.checked, att.action.is_some(), att.action.clone()),
        ("reference", "layer-reference-symbolic", tools.references_selected, tools.can_reference, Some(LayerAction::ReferenceSelection)),
    ];
    for (idx, (tag, icon, active, enabled, action)) in toggles.into_iter().enumerate() {
        let r = hs.toggles[idx];
        if r.is_empty() { continue; }
        let (key, ui_action) = (hash_key((2u8, idx)), action.map(|a| UiAction::Layer { action: a }));
        let st = ctx.action_state(key, enabled && ui_action.is_some()).with(Interaction::SELECTED, active);
        paint_layer_header_toggle(&mut ctx.paint, ctx.theme, r, icon, hs.toggle_icon_size, st);
        ctx.record(ElementKind::Toggle, r, Some(tag));
        ctx.record(ElementKind::Icon, r, Some(icon));
        if enabled && let Some(act) = ui_action { ctx.push_action_hit(r, key, act); }
    }
}

struct LayerRowLayout { idx: usize, row_r: Rect, row_tx: TransformId, swipe_dx: f32, list_node: NodeId, compact: bool }

fn control_action(document: u64, layer: &LayerState, control: LayerRowControl) -> (u64, Option<UiAction>) {
    use LayerRowControl as C;
    let id = layer.id;
    let action = |action| Some(UiAction::Layer { action });
    match control {
        C::Visibility => (hash_key((4u8, id)), action(LayerAction::Visibility { id, value: !layer.visible })),
        C::Selection => (sel_action_key(document, id), action(LayerAction::ToggleSelection { id })),
        C::Load => (hash_key((7u8, id)), Some(UiAction::Selection {
            action: SelectionAction::LoadLayer { id, mode: SelectionMode::New, inverted: false },
        })),
        C::Link => (hash_key((8u8, id)), (!layer.locked).then(|| UiAction::Layer {
            action: LayerAction::LinkMask { id, value: !layer.mask_linked },
        })),
        C::Mask => (mask_action_key(document, id), action(LayerAction::Select { id, mask: true })),
        C::Paper => (hash_key((10u8, id)), action(LayerAction::Select { id, mask: false })),
    }
}

fn paint_layer_row(ctx: &mut PanelContentContext<'_>, state: &LayersPaintState<'_>, layer: &LayerState, layout: LayerRowLayout, doc_id_str: Option<&str>, doc_id: Option<&Arc<str>>) -> (Option<Rect>, Rect) {
    let LayerRowLayout { idx, row_r, row_tx, swipe_dx, list_node, compact } = layout;
    let active_rename = state.inline_rename.and_then(|(id, g)| (id == layer.id).then_some(g));
    let view = LayerRowView::with_mode(row_r, layer, &ctx.theme.metrics, active_rename, ctx.slider_override(&SliderId::LayerOpacity(layer.id)), compact);
    let shifted = |rect: Rect| rect.translate(swipe_dx, 0.0);
    let row_node = layer_row_node_id(ctx.panel_mount, doc_id_str, layer.id);
    let document = ctx.snapshot.document.document_file.epoch;
    let row_part = PanelPart::LayerRow {
        document, id: layer.id, tx: row_tx, geometry: view.hit_geometry(),
        can_swipe_left: !layer.swipe_actions.is_empty(), right_swipe: layer.right_swipe.clone(),
    };
    let mut interaction = LayerRowInteraction::default();
    interaction.row = ctx.interaction_for(&row_part, Some(row_node));
    let body_hit = ctx.mount_control(shifted(view.body), row_part, row_node, CursorIcon::Default, crate::panel_ctx::MountedFocus::Button, None).map(|(_, bounds)| bounds);
    let (mut vis_hit, mut sel_hit) = (None, None);
    for (control, rect) in view.controls() {
        let (key, action) = control_action(document, layer, control);
        interaction.set(control, ctx.action_state(key, action.is_some()));
        if control == LayerRowControl::Mask {
            if let Some(action) = action {
                let part = PanelPart::Action { key, action };
                let node = ctx.button_node(&part.key()).unwrap();
                if let Some((hit, bounds)) = ctx.mount_control(shifted(rect), part, node, CursorIcon::Pointer, crate::panel_ctx::MountedFocus::Button, None)
                    && idx < 512 && ctx.declares_a11y()
                {
                    let label = ctx.snapshot.settings.localization.text(MessageId::NATIVE_LAYERS_MASK_PREVIEW);
                    let bounds = bounds.intersect(ctx.visible_clip());
                    ctx.bind_a11y(node, A11yBinding::PanelButton(hit));
                    ctx.declare(Some(row_node), node, || {
                        let mut n = labeled_button(format!("layer-{}-mask", layer.id), label.as_ref(), bounds);
                        n.set_selected(layer.mask_selected);
                        n.add_action(Action::ShowContextMenu);
                        n
                    });
                }
            }
            continue;
        }
        let hit = action.and_then(|action| ctx.push_action_hit(shifted(rect), key, action));
        match control { LayerRowControl::Visibility => vis_hit = hit, LayerRowControl::Selection => sel_hit = hit, _ => {} }
    }
    let rn = ctx.scoped_node(LAYER_RENAME_NODE_ID);
    let rename_hit = view.rename_box.and_then(|rect| {
        let part = PanelPart::LayerRenameInput { id: layer.id };
        interaction.rename = ctx.interaction_for(&part, Some(rn));
        ctx.mount_control(shifted(rect), part, rn, CursorIcon::Text, crate::panel_ctx::MountedFocus::Text, None).map(|(_, bounds)| bounds)
    });
    let thumb_tex = view.wants_thumbnail().then(|| resolve_thumbnail(ctx, state.thumbnails, layer.id, layer.paint_revision, false)).flatten();
    let mask_tex = view.slots.mask.and_then(|_| layer.mask_id.and_then(|id| resolve_thumbnail(ctx, state.thumbnails, id, layer.mask_revision, true)));
    let sy = ctx.paint.scroll_y();
    let clip = ctx.visible_clip();
    let prev_tx = std::mem::replace(&mut ctx.paint.transform, row_tx);
    let mut inventory = ctx.inventory.as_deref_mut();
    view.paint(&mut ctx.paint, ctx.theme, &interaction, thumb_tex, mask_tex, state.dragging_id == Some(layer.id),
        |kind, rect, label| if let Some(inv) = inventory.as_deref_mut() {
            let kind = match kind {
                LayerRowElement::Row => ElementKind::ListRow, LayerRowElement::Button => ElementKind::Button,
                LayerRowElement::Drawing => ElementKind::CustomDrawing, LayerRowElement::Label => ElementKind::TextRun,
            };
            inv.record_visible(kind, shifted(rect), label, sy, clip);
        });
    ctx.paint.transform = prev_tx;

    if idx < 512 && ctx.declares_a11y() && let Some(body_hit) = body_hit {
        let loc = &*ctx.snapshot.settings.localization;
        let bind = |ctx: &mut PanelContentContext<'_>, n, k| ctx.bind_a11y(n, A11yBinding::Layer { kind: k, document_id: doc_id.cloned(), layer_id: layer.id });
        bind(ctx, row_node, LayerA11yKind::Row);
        let row_hit = view.hit_geometry().at_body(body_hit).row.intersect(ctx.visible_clip());
        ctx.declare(Some(list_node), row_node, || {
            let mut row = labeled_node(Role::ListItem, format!("layer-row-{}", layer.id), NativeCaption::LayerRow { title: layer.label.clone() }.message(loc), Some(row_hit));
            row.add_action(Action::Click); row.add_action(Action::ScrollIntoView); row.add_action(Action::Focus); row.add_action(Action::ShowContextMenu);
            row
        });
        if let Some(r) = vis_hit.map(|r| r.intersect(ctx.visible_clip())).filter(|r| !r.is_empty()) {
            let n = layer_visibility_node_id(ctx.panel_mount, doc_id_str, layer.id);
            bind(ctx, n, LayerA11yKind::Visibility);
            ctx.declare(Some(row_node), n, || labeled_button(format!("layer-{}-visibility", layer.id), loc.text(MessageId::RESOURCES_LAYER_MENU_VISIBILITY).as_ref(), r));
        }
        if let Some(r) = sel_hit.map(|r| r.intersect(ctx.visible_clip())).filter(|r| !r.is_empty()) {
            let n = layer_selection_node_id(ctx.panel_mount, doc_id_str, layer.id);
            bind(ctx, n, LayerA11yKind::Selection);
            ctx.declare(Some(row_node), n, || {
                let s = loc.text(MessageId::NATIVE_SEARCH_SELECTED);
                let mut sel = labeled_button(format!("layer-{}-selection", layer.id), s.as_ref(), r);
                if layer.selected { sel.set_state_description(s.as_ref()); }
                sel
            });
        }
        if let (Some(geom), Some(bounds)) = (active_rename, rename_hit.map(|r| r.intersect(ctx.visible_clip())).filter(|r| !r.is_empty())) {
            let run = ctx.scoped_node(LAYER_RENAME_RUN_NODE_ID);
            bind(ctx, rn, LayerA11yKind::RenameInput);
            let (input, text) = geom.accessibility(format!("layer-{}-rename", layer.id), "Rename layer", bounds, run);
            ctx.paint.a11y_owned(None, run, ctx.component_key(), || text);
            ctx.declare(Some(row_node), rn, || input);
            ctx.paint.request_focus(FocusPriority::INLINE_EDIT, rn);
        }
        let name_hit = body_hit.intersect(ctx.visible_clip());
        if !name_hit.is_empty() {
            let nn = layer_name_node_id(ctx.panel_mount, doc_id_str, layer.id);
            bind(ctx, nn, LayerA11yKind::Name);
            ctx.declare(Some(row_node), nn, || labeled_button(format!("layer-{}-name", layer.id), layer.label.as_str(), name_hit));
        }
    }
    (view.rename_box.map(|r| shifted(r).translate(0.0, -sy)), view.slots.thumb)
}

fn paint_layers_footer(ctx: &mut PanelContentContext<'_>, rect: Rect) -> Option<(NodeId, Rect, f32)> {
    let (snapshot, m) = (ctx.snapshot, ctx.theme.metrics);
    let loc = &*snapshot.settings.localization;
    let slots: Vec<_> = snapshot.document.layer_tools.footer.iter().filter(|s| s.shown(rect.width)).collect();
    let layout = LayerFooterSlots::compute(rect, slots.len(), &m);
    let (new_node, del_node, mut declared) = (ctx.scoped_node(LAYER_NEW_NODE_ID), ctx.scoped_node(LAYER_DELETE_NODE_ID), [false; 2]);
    for (idx, (r, icon_r)) in layout.buttons.into_iter().enumerate() {
        let slot = slots[idx];
        let icon_name = layer_footer_button_icon(slot.button);
        let kind = if slot.button == LayerFooterButton::AddFilter { ElementKind::MenuButton } else { ElementKind::Button };
        let a11y = slot.item.action.as_ref().and_then(|a| match a {
            UiAction::Layer { action: LayerAction::New { group: false, .. } } | UiAction::Invoke { command: CommandId::AddLayer } => Some((0, new_node, "layer-new", MessageId::COMMAND_ADD_LAYER)),
            UiAction::Layer { action: LayerAction::DeleteSelected } | UiAction::Invoke { command: CommandId::DeleteLayer } => Some((1, del_node, "layer-delete", MessageId::RESOURCES_LAYER_MENU_DELETE_SELECTED_LAYERS)),
            _ => None,
        });
        let resolved = slot.item.action.as_ref();
        let menu = slot.button == LayerFooterButton::AddFilter && !slot.item.sections.is_empty();
        let (key, enabled) = (hash_key((6u8, std::mem::discriminant(&slot.button), idx)), slot.item.enabled && (resolved.is_some() || menu));
        let st = if enabled { ctx.interaction_for_action(key, a11y.map(|(_, n, ..)| n)) } else { Interaction::DISABLED };
        paint_layer_footer_button(&mut ctx.paint, ctx.theme, r, icon_r, icon_name, st);
        ctx.record(kind, r, Some(icon_name));
        ctx.record(ElementKind::Icon, icon_r, Some(icon_name));
        if enabled && menu {
            bind_context_menu(ctx, r, key, &slot.item.label, ContextMenu { title: slot.item.label.clone(), sections: slot.item.sections.clone() });
        }
        if enabled && let Some(act) = resolved && let Some(hit) = ctx.push_action_hit(r, key, act.clone())
            && let Some((di, node, aid, msg)) = a11y && !declared[di]
        {
            declared[di] = true;
            ctx.bind_a11y(node, A11yBinding::Action(act.clone()));
            ctx.declare(None, node, || labeled_button(aid, loc.text(msg).as_ref(), hit));
        }
    }
    let ((more_r, more_ir), more_k) = (layout.more, footer_more_key());
    let enabled = snapshot.document.layer_tools.editing_layer.is_some() || snapshot.document.layer_tools.footer.iter().any(|slot| !slot.shown(rect.width));
    let more_st = ctx.interaction_for_part(&super::PanelPartKey::Local(more_k), None).with(Interaction::DISABLED, !enabled);
    paint_layer_footer_button(&mut ctx.paint, ctx.theme, more_r, more_ir, "layer-more-small-symbolic", more_st);
    ctx.record(ElementKind::MenuButton, more_r, Some("layer-more-small-symbolic"));
    ctx.record(ElementKind::Icon, more_ir, Some("layer-more-small-symbolic"));
    let label = loc.text(MessageId::WORKSPACE_CONTROL_LAYER_ACTIONS);
    bind_panel_button(ctx, more_r, more_k, None, &label, PanelButtonOptions { enabled, has_popup: true, ..Default::default() });
    enabled.then(|| (ctx.button_node(&super::PanelPartKey::Local(more_k)).unwrap(), more_r, rect.width))

}

#[cfg(test)]
mod tests {
    use ctk::{KeyModifiers, MountGeneration, MountId, MouseButton, PointerEvent, PointerPhase, PointerSource, ScrollAreaKey, UpdateOp, WidgetId};
    use super::*;

    #[test]
    fn mouse_drag_never_swipes_while_touch_does() {
        let mut am = GestureArbiter::new([100.0, 50.0], 0, DEFAULT_DRAG_SLOP);
        let ms = PointerSource::Mouse { button: MouseButton::Primary };
        let am_allow = allows_drag_scroll(ms);
        assert_ne!(am.arbitrate([60.0, 50.0], ms, am_allow, am_allow, true, false), GestureDecision::HorizontalSwipe);

        let mut at = GestureArbiter::new([100.0, 50.0], 0, DEFAULT_DRAG_SLOP);
        let ts = PointerSource::Touch { id: 1 };
        let at_allow = allows_drag_scroll(ts);
        assert_eq!(at.arbitrate([60.0, 50.0], ts, at_allow, at_allow, true, false), GestureDecision::HorizontalSwipe);
    }

    #[test]
    fn footer_more_mask_ctrl_click_and_sel_shift_click_wire_actions() {
        let mut panel = LayersPanel::new(ScrollAreaKey(1), LAYER_RENAME_NODE_ID);
        let (mut seq, parts, hits, nodes) = (1u64, crate::targets::ScenePartTables::new(), crate::hit::SceneHits::new(), crate::property_nodes::ScenePropertyNodes::default());
        let mut pctx = PanelEventCtx {
            panel_mount: MountId::new(WidgetId::next(), MountGeneration::INITIAL), is_primary: true, snapshot: None,
            hits: &hits, parts: &parts, scroll_offsets: &[], property_nodes: &nodes, scale: 1.0, next_action_seq: &mut seq,
        };
        let mut ev = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [10.0, 10.0], [400.0, 400.0], 0);
        ev.modifiers = KeyModifiers { ctrl: true, shift: true, ..KeyModifiers::default() };
        let mask_p = PanelPart::Action { key: mask_action_key(0, 42), action: UiAction::Layer { action: LayerAction::Select { id: 42, mask: true } } };
        let u1 = panel.handle_pointer(&ev, Some(&mask_p), Rect::new(0.0, 0.0, 28.0, 28.0), &mut pctx);
        assert!(u1.ops.iter().any(|op| matches!(op, UpdateOp::Intent(AppIntent::Ui(UiAction::Selection { action: SelectionAction::LoadThumbnail { id: 42, mask: true, shift: true, .. } })))));

        ev.modifiers = KeyModifiers { shift: true, ..KeyModifiers::default() };
        let sel_p = PanelPart::Action { key: sel_action_key(0, 42), action: UiAction::Layer { action: LayerAction::ToggleSelection { id: 42 } } };
        let u2 = panel.handle_pointer(&ev, Some(&sel_p), Rect::new(0.0, 0.0, 26.0, 26.0), &mut pctx);
        assert!(u2.ops.iter().any(|op| matches!(op, UpdateOp::Intent(AppIntent::Ui(UiAction::Layer { action: LayerAction::SelectRow { id: 42, extend: true, toggle: true } })))));

        let stale_mask = PanelPart::Action { key: mask_action_key(1, 42), action: UiAction::Layer { action: LayerAction::Select { id: 42, mask: true } } };
        let stale = panel.handle_pointer(&ev, Some(&stale_mask), Rect::new(0., 0., 28., 28.), &mut pctx);
        assert!(stale.consumed && stale.ops.is_empty());
        let stale_row = PanelPart::LayerRow { document: 1, id: 42, tx: TransformId::ROOT,
            geometry: layer_ui_kit::components::layer_row::LayerRowHitGeometry { row: Rect::new(0., 0., 80., 40.), thumb: Rect::new(0., 0., 28., 28.), grip: None },
            can_swipe_left: false, right_swipe: None };
        let stale = panel.handle_pointer(&ev, Some(&stale_row), Rect::new(0., 0., 80., 40.), &mut pctx);
        assert!(stale.consumed && stale.ops.is_empty() && panel.row_drag.is_none());
    }
}
