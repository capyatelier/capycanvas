use std::{cell::{Cell, RefCell}, collections::HashMap, sync::Arc};

use accesskit::{Action, HasPopup, NodeId, Role};
use ctk::a11y::{labeled_button, labeled_node};
use ctk::{
    DEFAULT_DRAG_SLOP, DoubleClickTracker, Effect, FocusEntry, FocusScopeId, GestureArbiter,
    GestureDecision, ImeCursorState, ImeEvent, InlineEditResult, InlineEditorGeometry,
    InlineTextEditor, Interaction, KeyPress, MountId, PointerEvent, PointerPhase, ScrollAreaKey,
    ScrollBinding, ScrollView, SliderGroup, Span, Update, VirtualList, allows_drag_scroll,
    hash_key, in_scroll_hit_range, place,
};
use ctk_scene::{CursorIcon, Rect, ScrollId, TransformId};
use layer_ui::{
    ApplicationMenu, CommandId, CustomizationAction, LayerAction, LayerDropSurface,
    LayerFooterButton, LayerRelationKind, LayerState, MessageId, NativeCaption, NumericControl,
    Panel, PanelScrollMeasurement, SelectionAction, SelectionMode, UiAction, UiSnapshot,
};
use layer_ui_kit::components::controls::paint_blend_menu_button;
use layer_ui_kit::components::layer_row::{
    LAYER_SWIPE_RIGHT_OVERSCROLL, LAYER_SWIPE_RIGHT_THRESHOLD, LAYER_SWIPE_SNAP_FRACTION,
    LAYER_THUMB_SIZE, LayerConnectionKind, LayerFooterSlots, LayerHeaderSlots, LayerIconTone,
    LayerRowSlots, LayerThumbSpec, SwipeReturn, layer_connection_span, layer_footer_button_icon,
    layer_rename_box_rect, layer_row_subtitle, layer_row_thumb_x, layer_swipe_action_rect,
    layer_swipe_visual, paint_add_paper_row, paint_layer_connection, paint_layer_drag_ghost,
    paint_layer_drop_hint, paint_layer_footer_button, paint_layer_header_toggle, paint_layer_icon,
    paint_layer_inline_rename, paint_layer_mask_thumbnail, paint_layer_row_frame,
    paint_layer_row_labels, paint_layer_swipe_action, paint_layer_thumbnail, paint_paper_tile,
    resolve_layer_drop_kind,
};
use layer_ui_kit::metrics::layers::*;

use crate::a11y::{
    LAYER_BLEND_NODE_ID, LAYER_DELETE_NODE_ID, LAYER_NEW_NODE_ID, LAYER_RENAME_NODE_ID,
    LAYERS_LIST_NODE_ID, layer_name_node_id, layer_row_node_id, layer_selection_node_id,
    layer_visibility_node_id,
};
use crate::panels::{
    AppIntent, AppSliderGroup, PanelDeps, PanelEvent, PanelEventCtx, PanelMeasureContext,
    PanelModule, PanelPart, cancel_slider_group, handle_scroll_view_pointer,
    handle_scrollbar_pointer, handle_slider_group_pointer, srgb_from_rgb_color,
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
fn mask_action_key(id: u64) -> u64 { hash_key((3u8, id)) }
fn sel_action_key(id: u64) -> u64 { hash_key((5u8, id)) }

struct LayerRowDrag {
    id: u64,
    row_rect: Rect,
    transform_id: Option<TransformId>,
    scroll_binding: Option<(ScrollId, Option<TransformId>, f32, f32)>,
    can_swipe_left: bool,
    right_swipe: Option<LayerAction>,
    arbiter: GestureArbiter,
    drop_target: Option<(u64, f32, LayerDropSurface)>,
}

#[derive(Clone, Debug)]
struct BlendAnchor {
    document_id: Option<Arc<str>>,
    layer_id: u64,
    node: NodeId,
    rect: Rect,
}

struct PendingBlendPress {
    document_id: Option<Arc<str>>,
    layer_id: u64,
    mount: MountId,
    node: NodeId,
    rect: Rect,
}

pub struct LayersPanel {
    pub(crate) sliders: AppSliderGroup,
    pub(crate) scroll: ScrollView<AppIntent>,
    row_drag: Option<LayerRowDrag>,
    swipe_offsets: HashMap<u64, f32>,
    swipe_returns: HashMap<u64, SwipeReturn>,
    pending_blend_press: Option<PendingBlendPress>,
    blend_anchor: RefCell<Option<BlendAnchor>>,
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
            pending_blend_press: None, blend_anchor: RefCell::new(None), rename_node,
            inline_rename: None, optimistic_rename_layer: None,
            last_layer_click: DoubleClickTracker::new(),
            rename_box: Cell::new(None), last_scale: 1.0, revision: 0,
        }
    }

    pub(crate) fn extra_revision(&self) -> u64 { self.revision }
    pub(crate) fn has_extra_interaction(&self) -> bool { self.row_drag.is_some() || self.pending_blend_press.is_some() }
    fn bump(&mut self) { self.revision = self.revision.wrapping_add(1); }

    pub(crate) fn inline_rename_editor(&self) -> Option<(u64, &InlineTextEditor)> {
        self.inline_rename.as_ref().map(|(id, editor)| (*id, editor))
    }
    pub(crate) fn rename_focus_node(&self) -> NodeId { self.rename_node }
    pub(crate) fn set_inline_rename_text(&mut self, text: &str) {
        if let Some((_, e)) = self.inline_rename.as_mut() { e.set_text_and_select_end(text); self.bump(); }
    }
    pub(crate) fn has_ime_preedit(&self) -> bool {
        self.inline_rename.as_ref().is_some_and(|(_, e)| e.paint_geometry().preedit_underline.is_some())
    }
    pub(crate) fn sync_rename_box(&mut self) {
        if let (Some((_, ed)), Some((r, s))) = (self.inline_rename.as_mut(), self.rename_box.get()) {
            ed.set_box_rect(r, s);
        }
    }
    pub(crate) fn ime_state(&mut self) -> ImeCursorState {
        self.sync_rename_box();
        self.inline_rename.as_mut().map_or_else(ImeCursorState::default, |(_, e)| e.ime_state())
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
                    transforms: vec![drag.transform_id?], origin: drag.arbiter.origin, base_offset: [0.0, 0.0],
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
        self.row_drag.as_ref().filter(|d| d.arbiter.decision == GestureDecision::Drag).map(|d| d.id)
    }
    fn drop_hint(&self) -> Option<(u64, f32, LayerDropSurface)> {
        self.row_drag.as_ref().filter(|d| d.arbiter.decision == GestureDecision::Drag)?.drop_target
    }

    fn handle_pointer(&mut self, event: &PointerEvent, part: Option<&PanelPart>, hit_r: Rect, ctx: &mut PanelEventCtx<'_>) -> Update<AppIntent> {
        self.last_scale = ctx.scale;
        if let Some(u) = handle_slider_group_pointer(&mut self.sliders, event, part, hit_r, ctx) { return u; }
        if let Some(u) = handle_scrollbar_pointer(&mut self.scroll, event, part) { return u; }
        match event.phase {
            PointerPhase::Down => match part {
                Some(PanelPart::Action { key, .. }) if *key == footer_more_key() => {
                    Update::intent(AppIntent::OpenAppMenu { menu: ApplicationMenu::Layer, anchor: hit_r, opener: None })
                }
                Some(PanelPart::Action { key, action }) => {
                    if let UiAction::Layer { action: LayerAction::Select { id, mask: true } } = action
                        && *key == mask_action_key(*id) && (event.modifiers.ctrl || event.modifiers.logo)
                    {
                        return Update::intent(AppIntent::Ui(UiAction::Selection {
                            action: SelectionAction::LoadThumbnail { id: *id, mask: true, shift: event.modifiers.shift, alt: event.modifiers.alt },
                        }));
                    }
                    if let UiAction::Layer { action: LayerAction::ToggleSelection { id } } = action
                        && *key == sel_action_key(*id) && event.modifiers.shift
                    {
                        return Update::intent(layer_msg(LayerAction::SelectRow { id: *id, extend: true, toggle: true }));
                    }
                    handle_scroll_view_pointer(&mut self.scroll, event, part, ctx)
                }
                Some(PanelPart::LayerBlendButton { document_id, layer_id, node }) => {
                    let enabled = ctx.snapshot.is_some_and(|s| {
                        let t = &s.document.layer_tools;
                        active_document_id_str(s) == document_id.as_deref()
                            && t.controls.blend
                            && t.editing_layer.as_ref().is_some_and(|l| l.id == *layer_id)
                            && t.blend_menu.is_some()
                    });
                    if !enabled { return Update::consumed(); }
                    self.pending_blend_press = Some(PendingBlendPress {
                        document_id: document_id.clone(),
                        layer_id: *layer_id,
                        mount: ctx.panel_mount,
                        node: *node,
                        rect: hit_r,
                    });
                    Update::consumed().with_capture().with_focus(*node)
                }
                Some(PanelPart::LayerRenameInput { .. }) => Update::consumed().with_focus(self.rename_node),
                Some(PanelPart::LayerRow {
                    id, tx, row_offset_x, row_width, can_swipe_left, right_swipe,
                }) => {
                    let row_rect = Rect::new(hit_r.x + row_offset_x, hit_r.y, *row_width, hit_r.height);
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
                    self.row_drag = Some(LayerRowDrag {
                        id: *id, row_rect, transform_id: Some(*tx), scroll_binding,
                        can_swipe_left: *can_swipe_left, right_swipe: right_swipe.clone(),
                        arbiter: GestureArbiter::new(event.pos, event.now_ns, DEFAULT_DRAG_SLOP), drop_target: None,
                    });
                    let mut upd = Update::consumed().with_capture().with_effect(Effect::CancelFling(skey));
                    if self.inline_rename.is_none() {
                        upd = upd.with_long_press();
                    }
                    upd.rebuild = cleared;
                    upd
                }
                _ => handle_scroll_view_pointer(&mut self.scroll, event, part, ctx),
            },
            PointerPhase::Move => {
                if self.pending_blend_press.is_some() { return Update::consumed(); }
                let Some(drag) = self.row_drag.as_mut() else { return handle_scroll_view_pointer(&mut self.scroll, event, part, ctx); };
                let (mut resp, [ox, oy]) = (Update::consumed(), drag.arbiter.origin);
                let (dx, dy) = (event.pos[0] - ox, event.pos[1] - oy);
                let can_scroll = drag.scroll_binding.is_some_and(|(_, _, max_y, _)| max_y > 0.5);
                let allow_swipe = allows_drag_scroll(event.source);
                match drag.arbiter.arbitrate(event.pos, event.source, allow_swipe && drag.can_swipe_left, allow_swipe && drag.right_swipe.is_some(), can_scroll, ox <= drag.row_rect.x + THUMB_TAP_ZONE_WIDTH) {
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
                        if let Some((tid, tr)) = hit_test_layer_row_scrolled(ctx.hits, ctx.parts, ctx.panel_mount, event.pos, ctx.scroll_offsets) && tid != drag.id {
                            let frac = ((event.pos[1] - tr.y) / tr.height.max(1.0)).clamp(0.0, 1.0);
                            let td = ctx.snapshot.and_then(|s| s.document.layers.iter().find(|l| l.id == tid)).map_or(0, |l| l.depth);
                            let tx = layer_row_thumb_x(tr.x, td, &layer_ui_kit::CAPY_METRICS);
                            let surface = if event.pos[0] >= tx && event.pos[0] <= tx + LAYER_THUMB_SIZE { LayerDropSurface::Thumbnail } else { LayerDropSurface::Row };
                            drag.drop_target = Some((tid, frac, surface));
                            self.bump();
                            resp.rebuild = true;
                        }
                    }
                }
                resp
            }
            PointerPhase::Up => {
                if let Some(press) = self.pending_blend_press.take() {
                    let same_doc = ctx.snapshot.is_some_and(|s| {
                        active_document_id_str(s) == press.document_id.as_deref()
                    });
                    return if same_doc && press.rect.contains(event.pos) {
                        Update::intent(AppIntent::OpenLayerBlendMenu {
                            document_id: press.document_id,
                            layer_id: press.layer_id,
                            anchor: press.rect,
                            opener: Some((press.mount, Some(press.node))),
                        }).with_release().with_focus(press.node)
                    } else { Update::consumed().with_release() };
                }
                let Some(drag) = self.row_drag.take() else { return handle_scroll_view_pointer(&mut self.scroll, event, part, ctx); };
                let clear_tx = match (drag.arbiter.decision, drag.scroll_binding) {
                    (GestureDecision::VerticalScroll, Some((_, Some(tx), _, _))) => Some(tx),
                    _ => drag.transform_id,
                };
                let mut resp = Update::consumed().with_release().with_clear_override_opt(clear_tx);
                match drag.arbiter.decision {
                    GestureDecision::Undecided => {
                        let layer = ctx.snapshot.and_then(|s| s.document.layers.iter().find(|l| l.id == drag.id));
                        let thumb_x = layer_row_thumb_x(drag.row_rect.x, layer.map_or(0, |l| l.depth), &layer_ui_kit::CAPY_METRICS);
                        let (on_thumb, ctrl_meta) = (event.pos[0] >= thumb_x && event.pos[0] <= thumb_x + LAYER_THUMB_SIZE, event.modifiers.ctrl || event.modifiers.logo);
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
                    GestureDecision::Drag => if let Some((target, fraction, surface)) = drag.drop_target {
                        resp.push_intent(layer_msg(LayerAction::Drop { id: drag.id, target, fraction, surface }));
                    },
                }
                if drag.arbiter.decision != GestureDecision::Undecided { self.bump(); resp.rebuild = true; }
                resp
            }
            PointerPhase::Cancel | PointerPhase::Leave => self.cancel_interaction(),
        }
    }

    fn handle_key(&mut self, key: &KeyPress, focused: Option<NodeId>, ctx: &mut PanelEventCtx<'_>) -> Update<AppIntent> {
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
        let plain = !key.modifiers.ctrl && !key.modifiers.alt && !key.modifiers.logo;
        if plain && matches!(
            key.keysym,
            ctk::text_edit::KEYSYM_RETURN | ctk::text_edit::KEYSYM_KP_ENTER | ctk::text_edit::KEYSYM_SPACE
        ) && let Some(anchor) = self.blend_anchor.borrow().clone() && focused == Some(anchor.node)
        {
            let live = ctx.snapshot.is_some_and(|s| {
                let t = &s.document.layer_tools;
                active_document_id_str(s) == anchor.document_id.as_deref()
                    && t.controls.blend
                    && t.blend_menu.is_some()
                    && t.editing_layer.as_ref().is_some_and(|l| l.id == anchor.layer_id)
            });
            if !live { return Update::ignored(); }
            return Update::intent(AppIntent::OpenLayerBlendMenu {
                document_id: anchor.document_id,
                layer_id: anchor.layer_id,
                anchor: anchor.rect,
                opener: Some((ctx.panel_mount, Some(anchor.node))),
            });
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
        if self.pending_blend_press.take().is_some() { resp.merge(Update::consumed().with_release()); }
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
    fn panel(&self) -> Panel { Panel::Layers }
    fn deps(&self) -> PanelDeps { PanelDeps::DOCUMENT_LAYERS }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let (fixed, stride) = (HEADER_HEIGHT + FOOTER_HEIGHT + MEASURE_EXTRA_HEIGHT, ctx.metrics.layer_row_stride());
        let rows = ctx.snapshot.document.layers.len() + usize::from(ctx.snapshot.document.layer_tools.add_paper.is_some());
        (fixed + rows as f32 * stride, Some(PanelScrollMeasurement { fixed_height: fixed, unit_height: stride }))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        *self.blend_anchor.borrow_mut() = None;
        let rename_geom = self.inline_rename.as_ref().map(|(id, e)| (*id, e.paint_geometry()));
        let state = LayersPaintState {
            thumbnails: &ctx.shared.layer_thumbnails, swipe_offsets: &self.swipe_offsets,
            dragging_id: self.active_drag_id(), drop_hint: self.drop_hint(),
            inline_rename: rename_geom.as_ref().map(|(id, g)| (*id, g)), blend_anchor: &self.blend_anchor,
        };
        let rename_box = (body.width >= MIN_BODY_WIDTH && body.height >= MIN_BODY_HEIGHT)
            .then(|| paint_layers_content(ctx, body, &state)).flatten();
        self.rename_box.set(rename_box.map(|r| (r, self.last_scale)));
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => self.handle_pointer(event, part, hit_rect, ctx),
            PanelEvent::SecondaryClick { event: ctk::SecondaryClickEvent { pos, .. }, part, ctx, .. }
            | PanelEvent::LongPress { event: ctk::LongPressEvent { pos, .. }, part, ctx, .. }
                if self.inline_rename.is_none() =>
            {
                let target = match part {
                    Some(PanelPart::LayerRow { id, .. }) => Some((*id, false)),
                    Some(PanelPart::Action {
                        action: UiAction::Layer { action: LayerAction::Select { id, mask: true } },
                        ..
                    }) => Some((*id, true)),
                    _ => None,
                };
                let Some((layer_id, mask)) = target else { return Update::ignored() };
                let doc_id = ctx.snapshot.and_then(active_document_id_str);
                let row_node = layer_row_node_id(ctx.panel_mount, doc_id, layer_id);
                Update::intent(AppIntent::OpenLayerRowMenu {
                    document_id: doc_id.map(Arc::<str>::from),
                    layer_id,
                    mask,
                    anchor: Rect::new(pos[0], pos[1], 1.0, 1.0),
                    opener: Some((ctx.panel_mount, Some(row_node))),
                })
            }
            PanelEvent::Scroll { delta, part: PanelPart::ScrollArea { tx, max_scroll_y, .. } } => self.scroll.handle_wheel(delta[1], *max_scroll_y, Some(*tx)),
            PanelEvent::Key { key, focused, ctx } => self.handle_key(key, focused, ctx),
            PanelEvent::Ime(i) => self.handle_ime(i),
            PanelEvent::FocusLost(node) if node == self.rename_node => self.commit_rename_on_focus_lost(),
            PanelEvent::Cancel => self.cancel_interaction(),
            PanelEvent::Reconcile { snapshot: s, scale } => { self.reconcile_layers(s, scale, false); Update::ignored() }
            _ => Update::ignored(),
        }
    }
}

struct LayersPaintState<'a> {
    thumbnails: &'a HashMap<(u64, bool), (u64, u64)>,
    swipe_offsets: &'a HashMap<u64, f32>,
    dragging_id: Option<u64>,
    drop_hint: Option<(u64, f32, LayerDropSurface)>,
    inline_rename: Option<(u64, &'a InlineEditorGeometry)>,
    blend_anchor: &'a RefCell<Option<BlendAnchor>>,
}

fn resolve_thumbnail(ctx: &mut PanelContentContext<'_>, thumbs: &HashMap<(u64, bool), (u64, u64)>, id: u64, rev: u64, mask: bool) -> Option<u64> {
    let hit = thumbs.get(&(id, mask)).copied();
    if hit.is_none_or(|(r, _)| r != rev) { ctx.requested_thumbnails.push((id, rev, mask)); }
    hit.map(|(_, tex)| tex)
}

fn paint_layers_content(ctx: &mut PanelContentContext<'_>, body: Rect, state: &LayersPaintState<'_>) -> Option<Rect> {
    let (snapshot, m) = (ctx.snapshot, ctx.theme.metrics);
    let doc_id_str = active_document_id_str(snapshot);
    let doc_id_arc: Option<Arc<str>> = doc_id_str.map(Arc::<str>::from);
    let (sp, pad) = (m.spacing, m.spacing.pad_compact);
    let header_r = place(body, Span::inset(pad, HEADER_MIN_WIDTH), Span::start(pad, HEADER_HEIGHT));
    paint_layers_header(ctx, header_r, state.blend_anchor, doc_id_arc.as_ref());

    let show_footer = body.height >= HEADER_HEIGHT + FOOTER_HEIGHT + FOOTER_SHOW_MIN_LIST_HEIGHT;
    let footer_h = if show_footer { FOOTER_HEIGHT + pad } else { 0.0 };
    let list_y = header_r.max_y() + sp.sm;
    let list_vp = Rect::new(body.x, list_y, body.width, (body.max_y() - list_y - footer_h - pad).max(LIST_MIN_HEIGHT));
    let (layers, add_paper) = (&snapshot.document.layers, snapshot.document.layer_tools.add_paper.as_ref());
    let list = VirtualList::new(layers.len() + usize::from(add_paper.is_some()), m.layer_row_stride(), m.layer_row_height);
    let list_node = ctx.scoped_node(LAYERS_LIST_NODE_ID);
    if ctx.interactive() {
        ctx.declare(None, list_node, || labeled_node(Role::List, "layer-list", snapshot.settings.localization.text(MessageId::WORKSPACE_PANEL_LAYERS).as_ref(), Some(list_vp)));
    }
    let mut rename_box = None;
    ctx.with_scroll(list_vp, list.height(), |ctx, scope| {
        let rows = list.rows(-scope.offset_y, list_vp.height);
        paint_layer_connections(ctx, list_vp, rows.start.min(layers.len()), rows.end.min(layers.len()));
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
            let layout = LayerRowLayout { idx, row_r, list_vp, row_tx, scroll_id: scope.scroll_id, scroll_y: scope.offset_y, swipe_dx, list_node };
            let (row_rename, thumb_r) = paint_layer_row(ctx, state, layer, layout, doc_id_str, doc_id_arc.as_ref());
            if row_rename.is_some() { rename_box = row_rename; }
            if state.dragging_id == Some(layer.id) { paint_layer_drag_ghost(&mut ctx.paint, ctx.theme, row_r, &layer.label); }
            if let Some((target, frac, surface)) = state.drop_hint && target == layer.id {
                let kind = resolve_layer_drop_kind(layer.group, layer.paper.is_some(), frac, surface == LayerDropSurface::Thumbnail);
                paint_layer_drop_hint(&mut ctx.paint, ctx.theme, row_r, thumb_r, kind);
            }
        }
    });
    if show_footer { paint_layers_footer(ctx, Rect::new(header_r.x, body.max_y() - FOOTER_HEIGHT - pad, header_r.width, FOOTER_HEIGHT)); }
    rename_box
}

fn paint_layers_header(
    ctx: &mut PanelContentContext<'_>, rect: Rect, blend_anchor: &RefCell<Option<BlendAnchor>>,
    doc_id: Option<&Arc<str>>,
) {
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
    if blend_enabled {
        ctx.paint.register_focus_owned(FocusEntry {
            node: blend_node, mount: ctx.panel_mount, part_key: blend_part.part_key(),
            scope: FocusScopeId::ROOT, takes_text: false, takes_space: true,
        }, ctx.component_key());
    }
    if let Some(wr) = ctx.push_part_cursor(hs.blend, if blend_enabled { CursorIcon::Pointer } else { CursorIcon::Default }, blend_part) {
        if blend_enabled {
            *blend_anchor.borrow_mut() = Some(BlendAnchor {
                document_id: doc_id.cloned(),
                layer_id,
                node: blend_node,
                rect: wr,
            });
            ctx.bind_a11y(blend_node, A11yBinding::LayerBlend {
                layer_id, anchor: wr, document_id: doc_id.cloned(),
            });
        }
        ctx.declare(None, blend_node, || {
            let mut b = labeled_node(Role::Button, "layer-blend", blend_label, Some(wr));
            b.set_has_popup(HasPopup::Menu); b.add_action(Action::Focus);
            if blend_enabled { b.add_action(Action::Click); } else { b.set_disabled(); }
            b
        });
    }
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

fn paint_layer_connections(ctx: &mut PanelContentContext<'_>, list_vp: Rect, start: usize, end: usize) {
    let connections = &ctx.snapshot.document.layer_tools.connections;
    if connections.is_empty() || start >= end { return; }
    let (m, visible) = (ctx.theme.metrics, &ctx.snapshot.document.layers[start..end]);
    let find = |id: u64| visible.iter().position(|l| l.id == id).map(|off| start + off);
    for conn in connections {
        let (a, b) = match (find(conn.from), find(conn.to)) {
            (Some(a), Some(b)) => (a.min(b), a.max(b)),
            (Some(a), None) => (a, end.saturating_sub(1)),
            (None, Some(b)) => (start, b),
            (None, None) => continue,
        };
        let kind = match conn.kind { LayerRelationKind::Clip => LayerConnectionKind::Clip, LayerRelationKind::Effect => LayerConnectionKind::Effect };
        let (yt, yb) = layer_connection_span(kind, list_vp.y, m.layer_row_stride(), m.layer_row_height, a, b);
        paint_layer_connection(&mut ctx.paint, ctx.theme, kind, layer_row_thumb_x(list_vp.x, conn.depth, &m), yt, yb);
    }
}

struct LayerRowLayout { idx: usize, row_r: Rect, list_vp: Rect, row_tx: TransformId, scroll_id: ScrollId, scroll_y: f32, swipe_dx: f32, list_node: NodeId }

fn paint_layer_row(ctx: &mut PanelContentContext<'_>, state: &LayersPaintState<'_>, layer: &LayerState, layout: LayerRowLayout, doc_id_str: Option<&str>, doc_id: Option<&Arc<str>>) -> (Option<Rect>, Rect) {
    use LayerIconTone as Tone;
    let LayerRowLayout { idx, row_r, list_vp, row_tx, scroll_id, scroll_y, swipe_dx, list_node } = layout;
    let (m, ic) = (ctx.theme.metrics, ctx.theme.metrics.icon);
    let opacity_override = ctx.slider_overrides.iter().find_map(|(id, v)| (*id == SliderId::LayerOpacity(layer.id)).then_some(*v));
    let slots = LayerRowSlots::compute(row_r, layer.depth, layer.selection_layer, layer.has_mask, layer.paper.is_some(), layer.can_drop_below, &m);
    let sy = row_r.y - scroll_y;
    let body_hit = Rect::new(slots.thumb.x + swipe_dx, sy, (row_r.max_x() - slots.thumb.x).max(BODY_HIT_MIN_WIDTH), row_r.height);
    let row_part = PanelPart::LayerRow {
        id: layer.id, tx: row_tx, row_offset_x: row_r.x - body_hit.x, row_width: row_r.width,
        can_swipe_left: !layer.swipe_actions.is_empty(), right_swipe: layer.right_swipe.clone(),
    };
    let row_node = layer_row_node_id(ctx.panel_mount, doc_id_str, layer.id);
    let row_state = ctx.interaction_for(&row_part, (idx < 512).then_some(row_node)).with(Interaction::SELECTED, layer.selected);
    let (vis_k, sel_k, load_k, link_k, mask_k, paper_k) = (hash_key((4u8, layer.id)), sel_action_key(layer.id), hash_key((7u8, layer.id)), hash_key((8u8, layer.id)), mask_action_key(layer.id), hash_key((10u8, layer.id)));
    let (vis_st, sel_st) = (ctx.interaction_for_action(vis_k, None), ctx.interaction_for_action(sel_k, None));
    let load_st = slots.load.map(|_| ctx.interaction_for_action(load_k, None));
    let link_st = slots.mask.map(|_| ctx.action_state(link_k, !layer.locked));
    let mask_st = slots.mask.map(|_| ctx.interaction_for_action(mask_k, None));
    let paper_st = slots.paper.map(|_| ctx.interaction_for_action(paper_k, None));

    let prev_tx = std::mem::replace(&mut ctx.paint.transform, row_tx);
    ctx.record(ElementKind::ListRow, row_r, Some(layer.label.as_str()));
    paint_layer_row_frame(&mut ctx.paint, ctx.theme, row_r, state.dragging_id == Some(layer.id), row_state);

    let vis_now = layer.visible && !layer.visibility_blocked;
    paint_layer_icon(&mut ctx.paint, ctx.theme, slots.eye, if vis_now { "layer-eye-symbolic" } else { "layer-eye-hidden-symbolic" }, ic.md, if vis_now { Tone::Active } else { Tone::Dim }, vis_st);
    ctx.record(ElementKind::Button, slots.eye, Some("visibility"));
    paint_layer_icon(&mut ctx.paint, ctx.theme, slots.sel, layer.selection_icon, ic.md, if layer.drawing || layer.selected { Tone::Accent } else { Tone::Subtle }, sel_st);
    ctx.record(ElementKind::Button, slots.sel, Some(layer.selection_icon));

    ctx.record(ElementKind::Button, slots.thumb, None);
    let wants_thumb = layer.has_thumbnail && !layer.adjustment_effect;
    let thumb_tex = wants_thumb.then(|| { ctx.record(ElementKind::CustomDrawing, slots.thumb, None); resolve_thumbnail(ctx, state.thumbnails, layer.id, layer.paint_revision, false) }).flatten();
    let folder_icon = layer.group.then_some(if layer.collapsed { "layer-folder-symbolic" } else { "layer-folder-open-symbolic" });
    paint_layer_thumbnail(&mut ctx.paint, ctx.theme, &LayerThumbSpec {
        rect: slots.thumb, texture_id: thumb_tex,
        fill_color: layer.fill_color.as_ref().map(|fc| srgb_from_rgb_color(fc.color)),
        fallback_icon: (!wants_thumb).then(|| folder_icon.or(layer.content_icon.as_deref())).flatten(),
        editing: layer.content_selected,
        type_badge_icon: wants_thumb.then(|| folder_icon.or_else(|| (!layer.selection_layer).then_some(layer.content_icon.as_deref()).flatten())).flatten(),
        pass_through_icon: layer.pass_through.then_some("layer-group-pass-through-symbolic"),
        state: row_state,
    });
    if let (Some(lr), Some(lst)) = (slots.load, load_st) {
        paint_layer_icon(&mut ctx.paint, ctx.theme, lr, "layer-selection-load-symbolic", ic.md, Tone::Active, lst);
        ctx.record(ElementKind::Button, lr, Some("layer-selection-load-symbolic"));
    }
    if let (Some((link_r, mask_r)), Some(lst), Some(mst)) = (slots.mask, link_st, mask_st) {
        let li = if layer.mask_linked { "layer-link-symbolic" } else { "layer-unlink-symbolic" };
        paint_layer_icon(&mut ctx.paint, ctx.theme, link_r, li, ic.xs, Tone::Subtle, lst);
        ctx.record(ElementKind::Button, link_r, Some(li));
        ctx.record(ElementKind::Button, mask_r, None);
        ctx.record(ElementKind::CustomDrawing, mask_r, None);
        let mask_tex = layer.mask_id.and_then(|id| resolve_thumbnail(ctx, state.thumbnails, id, layer.mask_revision, true));
        paint_layer_mask_thumbnail(&mut ctx.paint, ctx.theme, mask_r, mask_tex, layer.mask_selected, !layer.mask_enabled, mst);
    }
    if let (Some(pr), Some(pst)) = (slots.paper, paper_st) {
        ctx.record(ElementKind::Button, pr, Some("paper-texture"));
        paint_paper_tile(&mut ctx.paint, ctx.theme, pr, None, layer.content_selected && !wants_thumb, pst);
    }
    if let Some(gr) = slots.grip { paint_layer_icon(&mut ctx.paint, ctx.theme, gr, "layer-grip-symbolic", ic.md, Tone::Dim, Interaction::default()); }
    if layer.locked || layer.alpha_locked {
        paint_layer_icon(&mut ctx.paint, ctx.theme, slots.lock, if layer.locked { "layer-lock-symbolic" } else { "layer-alpha-lock-symbolic" }, ic.chevron, Tone::Subtle, Interaction::default());
    }

    let active_rename = state.inline_rename.and_then(|(rid, g)| (rid == layer.id).then_some(g));
    let subtitle = layer_row_subtitle(active_rename.is_some(), opacity_override, &layer.description);
    let (mut rename_box, mut rename_hit) = (None, None);
    if let Some(geom) = active_rename {
        let box_r = layer_rename_box_rect(row_r, slots.label, &m);
        let (rp, rn) = (PanelPart::LayerRenameInput { id: layer.id }, ctx.scoped_node(LAYER_RENAME_NODE_ID));
        let r_st = ctx.interaction_for(&rp, Some(rn));
        ctx.record(ElementKind::TextRun, box_r, Some(geom.display_text.as_str()));
        paint_layer_inline_rename(&mut ctx.paint, ctx.theme, box_r, geom, r_st);
        ctx.paint.register_focus_owned(FocusEntry { node: rn, mount: ctx.panel_mount, part_key: rp.part_key(), scope: FocusScopeId::ROOT, takes_text: true, takes_space: true }, ctx.component_key());
        ctx.bind_a11y(rn, A11yBinding::Layer { kind: LayerA11yKind::RenameInput, document_id: doc_id.cloned(), layer_id: layer.id });
        (rename_box, rename_hit) = (Some(box_r.translate(swipe_dx, -ctx.paint.scroll_y())), Some((box_r, rp)));
    } else {
        let title_r = paint_layer_row_labels(&mut ctx.paint, ctx.theme, row_r, slots.label, &layer.label, subtitle.as_deref(), !vis_now);
        ctx.record(ElementKind::TextRun, title_r, Some(layer.label.as_str()));
    }
    ctx.paint.transform = prev_tx;

    if !ctx.interactive() || !in_scroll_hit_range(sy, row_r.height, list_vp) { return (rename_box, slots.thumb); }
    ctx.push_part_raw_cursor(body_hit, CursorIcon::Default, Some(scroll_id), row_part);
    if let Some(lr) = slots.load {
        ctx.push_action_hit(lr.translate(swipe_dx, 0.0), load_k, UiAction::Selection { action: SelectionAction::LoadLayer { id: layer.id, mode: SelectionMode::New, inverted: false } });
    }
    if let Some((link_r, mask_r)) = slots.mask {
        if !layer.locked { ctx.push_action_hit(link_r.translate(swipe_dx, 0.0), link_k, UiAction::Layer { action: LayerAction::LinkMask { id: layer.id, value: !layer.mask_linked } }); }
        ctx.push_action_hit(mask_r.translate(swipe_dx, 0.0), mask_k, UiAction::Layer { action: LayerAction::Select { id: layer.id, mask: true } });
    }
    if let Some(pr) = slots.paper {
        ctx.push_action_hit(pr.translate(swipe_dx, 0.0), paper_k, UiAction::Layer { action: LayerAction::Select { id: layer.id, mask: false } });
    }
    if let Some((box_r, rp)) = rename_hit { ctx.push_part_cursor(box_r.translate(swipe_dx, 0.0), CursorIcon::Text, rp); }
    let vis_hit = ctx.push_action_hit(slots.eye.translate(swipe_dx, 0.0), vis_k, UiAction::Layer { action: LayerAction::Visibility { id: layer.id, value: !layer.visible } });
    let sel_hit = ctx.push_action_hit(slots.sel.translate(swipe_dx, 0.0), sel_k, UiAction::Layer { action: LayerAction::ToggleSelection { id: layer.id } });
    if idx < 512 && ctx.declares_a11y() {
        let loc = &*ctx.snapshot.settings.localization;
        let bind = |ctx: &mut PanelContentContext<'_>, n, k| ctx.bind_a11y(n, A11yBinding::Layer { kind: k, document_id: doc_id.cloned(), layer_id: layer.id });
        bind(ctx, row_node, LayerA11yKind::Row);
        let row_hit = Rect::new(row_r.x, sy, row_r.width, row_r.height);
        ctx.declare(Some(list_node), row_node, || {
            let mut row = labeled_node(Role::ListItem, format!("layer-row-{}", layer.id), NativeCaption::LayerRow { title: layer.label.clone() }.message(loc), Some(row_hit));
            row.add_action(Action::Click); row.add_action(Action::ScrollIntoView); row.add_action(Action::Focus);
            row
        });
        if let Some(r) = vis_hit {
            let n = layer_visibility_node_id(ctx.panel_mount, doc_id_str, layer.id);
            bind(ctx, n, LayerA11yKind::Visibility);
            ctx.declare(Some(row_node), n, || labeled_button(format!("layer-{}-visibility", layer.id), loc.text(MessageId::RESOURCES_LAYER_MENU_VISIBILITY).as_ref(), r));
        }
        if let Some(r) = sel_hit {
            let n = layer_selection_node_id(ctx.panel_mount, doc_id_str, layer.id);
            bind(ctx, n, LayerA11yKind::Selection);
            ctx.declare(Some(row_node), n, || {
                let s = loc.text(MessageId::NATIVE_SEARCH_SELECTED);
                let mut sel = labeled_button(format!("layer-{}-selection", layer.id), s.as_ref(), r);
                if layer.selected { sel.set_state_description(s.as_ref()); }
                sel
            });
        }
        let nn = layer_name_node_id(ctx.panel_mount, doc_id_str, layer.id);
        bind(ctx, nn, LayerA11yKind::Name);
        ctx.declare(Some(row_node), nn, || labeled_button(format!("layer-{}-name", layer.id), layer.label.as_str(), body_hit));
    }
    (rename_box, slots.thumb)
}

fn paint_layers_footer(ctx: &mut PanelContentContext<'_>, rect: Rect) {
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
        let fb_act = (slot.button == LayerFooterButton::AddFilter && slot.item.action.is_none())
            .then_some(UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel: Panel::Adjustments, visible: true } });
        let resolved = slot.item.action.as_ref().or(fb_act.as_ref());
        let (key, enabled) = (hash_key((6u8, std::mem::discriminant(&slot.button), idx)), slot.item.enabled && resolved.is_some());
        let st = if enabled { ctx.interaction_for_action(key, a11y.map(|(_, n, ..)| n)) } else { Interaction::DISABLED };
        paint_layer_footer_button(&mut ctx.paint, ctx.theme, r, icon_r, icon_name, st);
        ctx.record(kind, r, Some(icon_name));
        ctx.record(ElementKind::Icon, icon_r, Some(icon_name));
        if enabled && let Some(act) = resolved && let Some(hit) = ctx.push_action_hit(r, key, act.clone())
            && let Some((di, node, aid, msg)) = a11y && !declared[di]
        {
            declared[di] = true;
            ctx.bind_a11y(node, A11yBinding::Action(act.clone()));
            ctx.declare(None, node, || labeled_button(aid, loc.text(msg).as_ref(), hit));
        }
    }
    let ((more_r, more_ir), more_k) = (layout.more, footer_more_key());
    let more_st = ctx.interaction_for_action(more_k, None);
    paint_layer_footer_button(&mut ctx.paint, ctx.theme, more_r, more_ir, "layer-more-small-symbolic", more_st);
    ctx.record(ElementKind::MenuButton, more_r, Some("layer-more-small-symbolic"));
    ctx.record(ElementKind::Icon, more_ir, Some("layer-more-small-symbolic"));
    ctx.push_action_hit(more_r, more_k, UiAction::Invoke { command: CommandId::AddLayer });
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
            panel_mount: MountId::new(WidgetId::next(), MountGeneration::INITIAL), snapshot: None,
            hits: &hits, parts: &parts, scroll_offsets: &[], property_nodes: &nodes, scale: 1.0, next_action_seq: &mut seq,
        };
        let mut ev = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [10.0, 10.0], [400.0, 400.0], 0);
        let more = PanelPart::Action { key: footer_more_key(), action: UiAction::Invoke { command: CommandId::AddLayer } };
        let u0 = panel.handle_pointer(&ev, Some(&more), Rect::new(0.0, 0.0, 26.0, 26.0), &mut pctx);
        assert!(u0.ops.iter().any(|op| matches!(op, UpdateOp::Intent(AppIntent::OpenAppMenu { menu: ApplicationMenu::Layer, .. }))));

        ev.modifiers = KeyModifiers { ctrl: true, shift: true, ..KeyModifiers::default() };
        let mask_p = PanelPart::Action { key: mask_action_key(42), action: UiAction::Layer { action: LayerAction::Select { id: 42, mask: true } } };
        let u1 = panel.handle_pointer(&ev, Some(&mask_p), Rect::new(0.0, 0.0, 28.0, 28.0), &mut pctx);
        assert!(u1.ops.iter().any(|op| matches!(op, UpdateOp::Intent(AppIntent::Ui(UiAction::Selection { action: SelectionAction::LoadThumbnail { id: 42, mask: true, shift: true, .. } })))));

        ev.modifiers = KeyModifiers { shift: true, ..KeyModifiers::default() };
        let sel_p = PanelPart::Action { key: sel_action_key(42), action: UiAction::Layer { action: LayerAction::ToggleSelection { id: 42 } } };
        let u2 = panel.handle_pointer(&ev, Some(&sel_p), Rect::new(0.0, 0.0, 26.0, 26.0), &mut pctx);
        assert!(u2.ops.iter().any(|op| matches!(op, UpdateOp::Intent(AppIntent::Ui(UiAction::Layer { action: LayerAction::SelectRow { id: 42, extend: true, toggle: true } })))));
    }
}
