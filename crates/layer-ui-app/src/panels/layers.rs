use std::{cell::{Cell, RefCell}, collections::HashMap, sync::Arc};

use accesskit::{Action, HasPopup, NodeId, Role};
use ctk::a11y::{labeled_button, labeled_node};
use ctk::{
    DEFAULT_DRAG_SLOP, DoubleClickTracker, Effect, Flex, FocusEntry, FocusScopeId, GestureArbiter,
    GestureDecision, ImeCursorState, ImeEvent, InlineEditResult, InlineEditorGeometry,
    InlineTextEditor, Interaction, KeyPress, Main, MountId, PointerEvent, PointerPhase,
    ScrollAreaKey, ScrollBinding, ScrollView, SliderGroup, Span, Update, VirtualList, hash_key,
    in_scroll_hit_range, place,
};
use ctk_scene::{CursorIcon, Rect, ScrollId, TextAlign, TransformId};
use layer_ui::{
    CommandId, LayerAction, LayerDropSurface, LayerFooterButton, LayerState, MessageId,
    NativeCaption, NumericControl, Panel, PanelScrollMeasurement, UiAction, UiSnapshot,
};
use layer_ui_kit::components::controls::{TextRole, paint_blend_menu_button};
use layer_ui_kit::components::layer_row::{
    LayerIconTone, paint_layer_connection, paint_layer_drop_indicator, paint_layer_footer_button,
    paint_layer_header_toggle, paint_layer_icon, paint_layer_inline_rename,
    paint_layer_mask_thumbnail, paint_layer_row_frame, paint_layer_swipe_action,
    paint_layer_thumbnail_frame, paint_layer_title, paint_paper_tile,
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
    handle_scrollbar_pointer, handle_slider_group_pointer,
};
use crate::popup::active_document_id_str;
use crate::{
    SliderId, host::DirectGestureBinding, inventory::ElementKind,
    panel_ctx::PanelContentContext, property_nodes::PropertyTarget,
    targets::{A11yBinding, LayerA11yKind, hit_test_layer_row_scrolled, hit_test_scroll},
};

pub const LAYER_THUMB_TEXTURE_BASE: u64 = 30_000;
pub const LAYER_THUMB_POOL_CAPACITY: usize = 96;

const POLICY_SWIPE_RIGHT_THRESHOLD: f32 = 56.0;
const POLICY_SWIPE_RIGHT_OVERSCROLL: f32 = 24.0;
const POLICY_SWIPE_SNAP_RATIO: f32 = 0.35;
const POLICY_SWIPE_OFFSET_EPSILON: f32 = 0.1;
const POLICY_SWIPE_TRAY_SHOW_THRESHOLD: f32 = 4.0;
const POLICY_PERCENT_SCALE: f32 = 100.0;

struct LayerRowDrag {
    id: u64, row_rect: Rect, transform_id: Option<TransformId>,
    scroll_binding: Option<(ScrollId, Option<TransformId>, f32, f32)>,
    can_swipe_left: bool, right_swipe: Option<LayerAction>,
    arbiter: GestureArbiter, drop_target: Option<(u64, f32)>,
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
    pub(crate) sliders: AppSliderGroup, pub(crate) scroll: ScrollView<AppIntent>,
    row_drag: Option<LayerRowDrag>, swipe_offsets: HashMap<u64, f32>,
    pending_blend_press: Option<PendingBlendPress>,
    blend_anchor: RefCell<Option<BlendAnchor>>,
    rename_node: NodeId,
    inline_rename: Option<(u64, InlineTextEditor)>,
    optimistic_rename_layer: Option<u64>, last_layer_click: DoubleClickTracker<u64>,
    rename_box: Cell<Option<(Rect, f32)>>, last_scale: f32, revision: u64,
}

fn layer_msg(action: LayerAction) -> AppIntent { AppIntent::Ui(UiAction::Layer { action }) }

impl LayersPanel {
    pub fn new(scroll_key: ScrollAreaKey, rename_node: NodeId) -> Self {
        Self {
            sliders: SliderGroup::with_filter(|id| matches!(id, SliderId::LayerOpacity(_))),
            scroll: ScrollView::new(scroll_key),
            row_drag: None, swipe_offsets: HashMap::new(), pending_blend_press: None,
            blend_anchor: RefCell::new(None), rename_node,
            inline_rename: None, optimistic_rename_layer: None,
            last_layer_click: DoubleClickTracker::new(),
            rename_box: Cell::new(None), last_scale: 1.0, revision: 0,
        }
    }

    pub(crate) fn extra_revision(&self) -> u64 { self.revision }
    pub(crate) fn has_extra_interaction(&self) -> bool {
        self.row_drag.is_some() || self.pending_blend_press.is_some()
    }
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
                let tx = drag.transform_id?;
                let min_x = if drag.can_swipe_left { -SWIPE_REVEAL_WIDTH } else { 0.0 };
                let max_x = drag.right_swipe.as_ref().map_or(0.0, |_| {
                    POLICY_SWIPE_RIGHT_THRESHOLD + POLICY_SWIPE_RIGHT_OVERSCROLL
                });
                Some(DirectGestureBinding::Translate {
                    transforms: vec![tx], origin: drag.arbiter.origin, base_offset: [0.0, 0.0],
                    axis_mask: [1.0, 0.0], clamp_min: [min_x, 0.0], clamp_max: [max_x, 0.0],
                })
            }
            GestureDecision::Undecided | GestureDecision::Drag => None,
        }
    }

    fn start_rename(&mut self, id: u64, snapshot: Option<&UiSnapshot>, scale: f32) {
        self.last_scale = scale;
        let initial = snapshot.and_then(|s| s.document.layers.iter().find(|l| l.id == id))
            .map_or("", |l| l.label.as_str());
        self.inline_rename = Some((id, InlineTextEditor::new(initial, RENAME_FONT_SIZE, scale)));
        self.bump();
    }
    fn finish_rename(&mut self, id: u64, name: Option<&str>) -> Update<AppIntent> {
        (self.inline_rename, self.optimistic_rename_layer) = (None, None);
        self.rename_box.set(None); self.bump();
        let action = match name.map(str::trim).filter(|s| !s.is_empty()) {
            Some(trimmed) => LayerAction::Rename { id, name: trimmed.to_owned() },
            None => LayerAction::CancelRename,
        };
        Update::intent(layer_msg(action)).with_ime_changed()
    }
    fn commit_rename_on_focus_lost(&mut self) -> Update<AppIntent> {
        let Some((id, editor)) = self.inline_rename.take() else { return Update::ignored() };
        let mut upd = self.finish_rename(id, Some(editor.committed_text().as_str()));
        upd.consumed = false;
        upd
    }
    fn drop_hint(&self) -> Option<(u64, f32)> {
        self.row_drag.as_ref().filter(|d| d.arbiter.decision == GestureDecision::Drag)?.drop_target
    }
    fn handle_pointer(
        &mut self, event: &PointerEvent, part: Option<&PanelPart>,
        hit_r: Rect, ctx: &mut PanelEventCtx<'_>,
    ) -> Update<AppIntent> {
        self.last_scale = ctx.scale;
        if let Some(u) = handle_slider_group_pointer(&mut self.sliders, event, part, hit_r, ctx) { return u; }
        if let Some(u) = handle_scrollbar_pointer(&mut self.scroll, event, part) { return u; }
        match event.phase {
            PointerPhase::Down => match part {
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
                    if self.last_layer_click.record(*id, event.pos, event.now_ns) {
                        self.start_rename(*id, ctx.snapshot, ctx.scale);
                        self.optimistic_rename_layer = Some(*id);
                        return Update::intent(layer_msg(LayerAction::BeginRename { id: *id }))
                            .with_focus(self.rename_node).with_ime_changed();
                    }
                    let prev_swipes = self.swipe_offsets.len();
                    self.swipe_offsets.retain(|k, _| *k == *id);
                    let cleared = self.swipe_offsets.len() != prev_swipes;
                    if cleared { self.bump(); }
                    let skey = self.scroll.key();
                    let scroll_binding = hit_test_scroll(ctx.hits, ctx.parts, event.pos)
                        .filter(|(_, _, key, ..)| *key == skey)
                        .map(|(_, _, _, sid, stx, max_y, _)| (sid, Some(stx), max_y, self.scroll.offset_y()));
                    self.row_drag = Some(LayerRowDrag {
                        id: *id, row_rect, transform_id: Some(*tx), scroll_binding,
                        can_swipe_left: *can_swipe_left, right_swipe: right_swipe.clone(),
                        arbiter: GestureArbiter::new(event.pos, event.now_ns, DEFAULT_DRAG_SLOP),
                        drop_target: None,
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
                let Some(drag) = self.row_drag.as_mut() else {
                    return handle_scroll_view_pointer(&mut self.scroll, event, part, ctx);
                };
                let (mut resp, [ox, oy]) = (Update::consumed(), drag.arbiter.origin);
                let (dx, dy) = (event.pos[0] - ox, event.pos[1] - oy);
                let can_scroll = drag.scroll_binding.is_some_and(|(_, _, max_y, _)| max_y > 0.5);
                let decision = drag.arbiter.arbitrate(
                    event.pos, event.source, drag.can_swipe_left, drag.right_swipe.is_some(),
                    can_scroll, ox <= drag.row_rect.x + THUMB_TAP_ZONE_WIDTH,
                );
                match decision {
                    GestureDecision::Undecided => {}
                    GestureDecision::HorizontalSwipe => {
                        let max_r = POLICY_SWIPE_RIGHT_THRESHOLD + POLICY_SWIPE_RIGHT_OVERSCROLL;
                        let clamped = if dx < 0.0 && drag.can_swipe_left { dx.clamp(-SWIPE_REVEAL_WIDTH, 0.0) }
                            else if dx > 0.0 && drag.right_swipe.is_some() { dx.clamp(0.0, max_r) }
                            else { 0.0 };
                        self.swipe_offsets.insert(drag.id, clamped);
                        if let Some(tx) = drag.transform_id {
                            resp.push_effect(Effect::OverrideTransform(tx, [clamped, 0.0]));
                        }
                        self.bump(); resp.rebuild = true;
                    }
                    GestureDecision::VerticalScroll => {
                        drag.arbiter.update_velocity(event.pos, event.now_ns);
                        if let Some((_, stx, max_y, start_y)) = drag.scroll_binding {
                            self.scroll.apply_offset(start_y - dy, max_y, stx, &mut resp);
                        }
                    }
                    GestureDecision::Drag => {
                        if let Some((tid, tr)) = hit_test_layer_row_scrolled(
                            ctx.hits, ctx.parts, ctx.panel_mount, event.pos, ctx.scroll_offsets,
                        ) && tid != drag.id
                        {
                            let frac = ((event.pos[1] - tr.y) / tr.height.max(1.0)).clamp(0.0, 1.0);
                            drag.drop_target = Some((tid, frac));
                            self.bump(); resp.rebuild = true;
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
                let Some(drag) = self.row_drag.take() else {
                    return handle_scroll_view_pointer(&mut self.scroll, event, part, ctx);
                };
                let scroll_clear = match (drag.arbiter.decision, drag.scroll_binding) {
                    (GestureDecision::VerticalScroll, Some((_, Some(tx), _, _))) => Some(tx),
                    _ => drag.transform_id,
                };
                let mut resp = Update::consumed().with_release().with_clear_override_opt(scroll_clear);
                match drag.arbiter.decision {
                    GestureDecision::Undecided =>
                        resp.push_intent(layer_msg(LayerAction::Select { id: drag.id, mask: false })),
                    GestureDecision::HorizontalSwipe => {
                        let dx = event.pos[0] - drag.arbiter.origin[0];
                        if dx <= -(SWIPE_REVEAL_WIDTH * POLICY_SWIPE_SNAP_RATIO) {
                            self.swipe_offsets.insert(drag.id, -SWIPE_REVEAL_WIDTH);
                        } else {
                            self.swipe_offsets.remove(&drag.id);
                            if dx >= POLICY_SWIPE_RIGHT_THRESHOLD && let Some(a) = drag.right_swipe {
                                resp.push_intent(layer_msg(a));
                            }
                        }
                    }
                    GestureDecision::VerticalScroll => if let Some((sid, tx, max_y, _)) = drag.scroll_binding {
                        self.scroll.maybe_start_fling(
                            sid, tx, drag.arbiter.velocity[1], max_y, event.now_ns, &mut resp,
                        );
                    },
                    GestureDecision::Drag => if let Some((target, fraction)) = drag.drop_target {
                        resp.push_intent(layer_msg(LayerAction::Drop {
                            id: drag.id, target, fraction, surface: LayerDropSurface::Row,
                        }));
                    },
                }
                if drag.arbiter.decision != GestureDecision::Undecided { self.bump(); resp.rebuild = true; }
                resp
            }
            PointerPhase::Cancel | PointerPhase::Leave => self.cancel_interaction(),
        }
    }

    fn handle_key(
        &mut self, key: &KeyPress, focused: Option<NodeId>, ctx: &mut PanelEventCtx<'_>,
    ) -> Update<AppIntent> {
        self.sync_rename_box();
        if let Some((id, editor)) = self.inline_rename.as_mut() {
            if focused.is_some_and(|f| f != self.rename_node) { return Update::ignored(); }
            let (id, result) = (*id, editor.handle_key(key));
            self.bump();
            return match result {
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
        e.apply_ime(ime); self.bump(); Update::consumed().with_ime_changed()
    }
    fn cancel_interaction(&mut self) -> Update<AppIntent> {
        let mut resp = cancel_slider_group(&mut self.sliders);
        resp.merge(self.scroll.cancel_drag());
        if self.pending_blend_press.take().is_some() {
            resp.merge(Update::consumed().with_release());
        }
        if let Some(drag) = self.row_drag.take() {
            self.swipe_offsets.remove(&drag.id);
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
                if self.inline_rename.as_ref().map(|(rid, _)| *rid) != Some(id) {
                    self.start_rename(id, Some(snapshot), scale);
                    changed = true;
                }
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
        let fixed = HEADER_HEIGHT + FOOTER_HEIGHT + MEASURE_EXTRA_HEIGHT;
        let stride = ctx.metrics.layer_row_stride();
        let h = fixed + ctx.snapshot.document.layers.len() as f32 * stride;
        (h, Some(PanelScrollMeasurement { fixed_height: fixed, unit_height: stride }))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        *self.blend_anchor.borrow_mut() = None;
        let rename_geom = self.inline_rename.as_ref().map(|(id, e)| (*id, e.paint_geometry()));
        let state = LayersPaintState {
            thumbnails: &ctx.shared.layer_thumbnails, swipe_offsets: &self.swipe_offsets,
            drop_hint: self.drop_hint(), inline_rename: rename_geom.as_ref().map(|(id, g)| (*id, g)),
            blend_anchor: &self.blend_anchor,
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
            PanelEvent::Scroll { delta, part: PanelPart::ScrollArea { tx, max_scroll_y, .. } } => {
                self.scroll.handle_wheel(delta[1], *max_scroll_y, Some(*tx))
            }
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
    thumbnails: &'a HashMap<(u64, bool), (u64, u64)>, swipe_offsets: &'a HashMap<u64, f32>,
    drop_hint: Option<(u64, f32)>, inline_rename: Option<(u64, &'a InlineEditorGeometry)>,
    blend_anchor: &'a RefCell<Option<BlendAnchor>>,
}

fn layer_icon(ctx: &mut PanelContentContext<'_>, rect: Rect, icon: &'static str, tone: LayerIconTone) {
    ctx.record(ElementKind::Icon, rect, Some(icon));
    paint_layer_icon(&mut ctx.paint, ctx.theme, rect, icon, tone);
}
fn layer_icon_button(
    ctx: &mut PanelContentContext<'_>, btn_r: Rect, tag: &str,
    icon_r: Rect, icon: &'static str, tone: LayerIconTone,
) {
    ctx.record(ElementKind::Button, btn_r, Some(tag));
    layer_icon(ctx, icon_r, icon, tone);
}
fn resolve_thumbnail(
    ctx: &mut PanelContentContext<'_>, thumbs: &HashMap<(u64, bool), (u64, u64)>,
    id: u64, rev: u64, mask: bool,
) -> Option<u64> {
    let hit = thumbs.get(&(id, mask)).copied();
    if hit.is_none_or(|(r, _)| r != rev) { ctx.requested_thumbnails.push((id, rev, mask)); }
    hit.map(|(_, tex)| tex)
}

fn paint_layers_content(
    ctx: &mut PanelContentContext<'_>, body: Rect, state: &LayersPaintState<'_>,
) -> Option<Rect> {
    let (snapshot, m) = (ctx.snapshot, ctx.theme.metrics);
    let doc_id_str = active_document_id_str(snapshot);
    let doc_id_arc: Option<Arc<str>> = doc_id_str.map(Arc::<str>::from);
    let (sp, pad) = (m.spacing, m.spacing.pad_compact);
    let header_r = place(body, Span::inset(pad, HEADER_MIN_WIDTH), Span::start(pad, HEADER_HEIGHT));
    paint_layers_header(ctx, header_r, state.blend_anchor, doc_id_arc.as_ref());

    let show_footer = body.height >= HEADER_HEIGHT + FOOTER_HEIGHT + FOOTER_SHOW_MIN_LIST_HEIGHT;
    let footer_h = if show_footer { FOOTER_HEIGHT + pad } else { 0.0 };
    let list_y = header_r.max_y() + sp.sm;
    let list_h = (body.max_y() - list_y - footer_h - pad).max(LIST_MIN_HEIGHT);
    let list_vp = Rect::new(body.x, list_y, body.width, list_h);
    let layers = &snapshot.document.layers;
    let list = VirtualList::new(layers.len(), m.layer_row_stride(), m.layer_row_height);
    let list_node = ctx.scoped_node(LAYERS_LIST_NODE_ID);
    if ctx.interactive() {
        ctx.declare(None, list_node, || {
            let label = snapshot.settings.localization.text(MessageId::WORKSPACE_PANEL_LAYERS);
            labeled_node(Role::List, "layer-list", label.as_ref(), Some(list_vp))
        });
    }
    let mut rename_box = None;
    ctx.with_scroll(list_vp, list.height(), |ctx, scope| {
        let rows = list.rows(-scope.offset_y, list_vp.height);
        paint_layer_connections(ctx, list_vp, rows.start, rows.end);
        for idx in rows {
            let layer = &layers[idx];
            let row_r = list.row(list_vp.width, idx).translate(list_vp.x, list_vp.y);
            let swipe_dx = state.swipe_offsets.get(&layer.id).copied().unwrap_or(0.0);
            let off_x = if swipe_dx.abs() > POLICY_SWIPE_OFFSET_EPSILON { swipe_dx } else { 0.0 };
            let row_tx = ctx.alloc_transform(
                PropertyTarget::LayerRow(ctx.panel_mount, layer.id),
                Some(scope.transform), [off_x, 0.0], [1.0, 1.0],
            );
            if swipe_dx < -POLICY_SWIPE_TRAY_SHOW_THRESHOLD && !layer.swipe_actions.is_empty() {
                let count = layer.swipe_actions.len().min(3);
                let tray_x = row_r.max_x() - count as f32 * SWIPE_ACTION_WIDTH;
                for (ai, sa) in layer.swipe_actions.iter().take(count).enumerate() {
                    let ar = Rect::new(
                        tray_x + ai as f32 * SWIPE_ACTION_WIDTH + sp.xs, row_r.y + sp.xs,
                        SWIPE_ACTION_WIDTH - sp.sm, row_r.height - sp.sm,
                    );
                    let key = hash_key((1u8, layer.id, ai));
                    let act = UiAction::Layer { action: sa.action.clone() };
                    let s = if sa.enabled {
                        ctx.interaction_for_action(key, None)
                    } else { Interaction::DISABLED };
                    let del = sa.id == "delete";
                    paint_layer_swipe_action(&mut ctx.paint, ctx.theme, ar, sa.label.as_ref(), del, s);
                    if sa.enabled { ctx.push_action_hit(ar, key, act); }
                }
            }
            let layout = LayerRowLayout {
                idx, row_r, list_vp, row_tx, scroll_id: scope.scroll_id, scroll_y: scope.offset_y,
                swipe_dx, list_node,
            };
            if let Some(b) = paint_layer_row(ctx, state, layer, layout, doc_id_str, doc_id_arc.as_ref()) {
                rename_box = Some(b);
            }
            if let Some((target, frac)) = state.drop_hint && target == layer.id {
                let y = if frac < 0.5 { row_r.y - sp.xs } else { row_r.max_y() + 1.0 };
                let ind = Rect::new(row_r.x, y, row_r.width, DROP_INDICATOR_HEIGHT);
                paint_layer_drop_indicator(&mut ctx.paint, ctx.theme, ind);
            }
        }
    });
    if show_footer {
        let fr = Rect::new(header_r.x, body.max_y() - FOOTER_HEIGHT - pad, header_r.width, FOOTER_HEIGHT);
        paint_layers_footer(ctx, fr);
    }
    rename_box
}

fn paint_layers_header(
    ctx: &mut PanelContentContext<'_>, rect: Rect, blend_anchor: &RefCell<Option<BlendAnchor>>,
    doc_id: Option<&Arc<str>>,
) {
    let (snapshot, m) = (ctx.snapshot, ctx.theme.metrics);
    let (tools, loc) = (&snapshot.document.layer_tools, &snapshot.settings.localization);
    let (ed, controls) = (tools.editing_layer.as_ref(), tools.controls);

    let blend_w = ((rect.width - m.spacing.md) * 0.5).clamp(BLEND_MIN_WIDTH, BLEND_MAX_WIDTH);
    let blend_r = place(rect, Span::start(0.0, blend_w), Span::start(1.0, HEADER_ROW1_HEIGHT - 2.0));
    let slider_x = blend_r.max_x() + m.spacing.md;
    let slider_w = (rect.max_x() - slider_x).max(OPACITY_SLIDER_MIN_WIDTH);
    let slider_r = Rect::new(slider_x, blend_r.y, slider_w, blend_r.height);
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
    let blend_state = ctx.interaction_for(&blend_part, Some(blend_node))
        .with(Interaction::DISABLED, !blend_enabled);
    let bl = paint_blend_menu_button(&mut ctx.paint, ctx.theme, blend_r, blend_label, blend_state);
    ctx.record(ElementKind::MenuButton, blend_r, Some(blend_label));
    ctx.record(ElementKind::TextRun, bl.text_rect, Some(blend_label));
    ctx.record(ElementKind::Icon, bl.chevron_rect, Some("layer-chevron-down-symbolic"));
    let owner = ctx.component_key();
    if blend_enabled {
        ctx.paint.register_focus_owned(
            FocusEntry {
                node: blend_node, mount: ctx.panel_mount, part_key: blend_part.part_key(),
                scope: FocusScopeId::ROOT, takes_text: false, takes_space: true,
            },
            owner,
        );
    }
    let blend_cursor = if blend_enabled { CursorIcon::Pointer } else { CursorIcon::Default };
    if let Some(world_r) = ctx.push_part_cursor(blend_r, blend_cursor, blend_part) {
        if blend_enabled {
            *blend_anchor.borrow_mut() = Some(BlendAnchor {
                document_id: doc_id.cloned(),
                layer_id,
                node: blend_node,
                rect: world_r,
            });
            ctx.bind_a11y(blend_node, A11yBinding::LayerBlend {
                layer_id, anchor: world_r, document_id: doc_id.cloned(),
            });
        }
        ctx.declare(None, blend_node, || {
            let mut b = labeled_node(Role::Button, "layer-blend", blend_label, Some(world_r));
            b.set_has_popup(HasPopup::Menu); b.add_action(Action::Focus);
            if blend_enabled { b.add_action(Action::Click); } else { b.set_disabled(); }
            b
        });
    }
    ctx.compact_opacity_slider(
        SliderId::LayerOpacity(layer_id), &NumericControl::layer_opacity(),
        opacity, slider_r, controls.opacity && ed.is_some(),
    );

    let row2_y = rect.y + HEADER_ROW1_HEIGHT + HEADER_ROW2_GAP;
    let btn_sz = (rect.max_y() - row2_y).clamp(TOGGLE_MIN_SIZE, TOGGLE_MAX_SIZE);
    let att = &tools.attachment;
    let toggles = [
        ("alpha-lock", "layer-alpha-lock-symbolic", ed.is_some_and(|l| l.alpha_locked),
            controls.alpha_lock && ed.is_some(),
            ed.map(|l| LayerAction::AlphaLock { id: l.id, value: !l.alpha_locked })),
        ("lock", "layer-lock-symbolic", ed.is_some_and(|l| l.locked),
            controls.edit_lock && ed.is_some(),
            ed.map(|l| LayerAction::Lock { id: l.id, value: !l.locked })),
        ("clip", att.icon, att.checked, att.action.is_some(), att.action.clone()),
        ("reference", "layer-reference-symbolic", tools.references_selected,
            tools.can_reference, Some(LayerAction::ReferenceSelection)),
    ];
    let row2 = toggles.iter().fold(Flex::row().gap(m.spacing.xs).overflow(0.5), |f, _| {
        f.slot(Main::Fixed(btn_sz), Span::FILL)
    });
    let isz = m.icon.md.min(btn_sz - m.spacing.md).max(m.icon.xs);
    for (idx, r) in row2.place(Rect::new(rect.x, row2_y, rect.width, btn_sz)) {
        let (tag, icon, active, enabled, action) = toggles[idx].clone();
        let icon_r = place(r, Span::Center { size: isz }, Span::Center { size: isz });
        let key = hash_key((2u8, idx));
        let ui_action = action.map(|a| UiAction::Layer { action: a });
        let live = if enabled && ui_action.is_some() {
            ctx.interaction_for_action(key, None)
        } else { Interaction::NONE };
        let state = live.with(Interaction::SELECTED, active).with(Interaction::DISABLED, !enabled);
        paint_layer_header_toggle(&mut ctx.paint, ctx.theme, r, icon_r, icon, state);
        ctx.record(ElementKind::Toggle, r, Some(tag));
        ctx.record(ElementKind::Icon, icon_r, Some(icon));
        if enabled && let Some(ui_action) = ui_action { ctx.push_action_hit(r, key, ui_action); }
    }
}

fn paint_layer_connections(ctx: &mut PanelContentContext<'_>, list_vp: Rect, start: usize, end: usize) {
    let connections = &ctx.snapshot.document.layer_tools.connections;
    if connections.is_empty() || start >= end { return; }
    let (m, visible) = (ctx.theme.metrics, &ctx.snapshot.document.layers[start..end]);
    let stride = m.layer_row_stride();
    let find = |id: u64| visible.iter().position(|l| l.id == id).map(|off| start + off);
    for conn in connections {
        let (a, b) = match (find(conn.from), find(conn.to)) {
            (Some(a), Some(b)) => (a.min(b), a.max(b)),
            (Some(a), None) => (a, end.saturating_sub(1)),
            (None, Some(b)) => (start, b),
            (None, None) => continue,
        };
        let (y0, y1) = (
            list_vp.y + a as f32 * stride + m.layer_row_height * 0.5,
            list_vp.y + b as f32 * stride + m.layer_row_height * 0.5,
        );
        let x = list_vp.x + m.spacing.pad_compact + conn.depth as f32 * m.spacing.xl + m.spacing.sm;
        paint_layer_connection(&mut ctx.paint, ctx.theme, Rect::new(x, y0, 2.0, (y1 - y0).max(2.0)));
    }
}

struct LayerRowLayout {
    idx: usize, row_r: Rect, list_vp: Rect, row_tx: TransformId,
    scroll_id: ScrollId, scroll_y: f32, swipe_dx: f32, list_node: NodeId,
}

fn paint_layer_row(
    ctx: &mut PanelContentContext<'_>, state: &LayersPaintState<'_>,
    layer: &LayerState, layout: LayerRowLayout, doc_id_str: Option<&str>, doc_id: Option<&Arc<str>>,
) -> Option<Rect> {
    use LayerIconTone as Tone;
    let LayerRowLayout { idx, row_r, list_vp, row_tx, scroll_id, scroll_y, swipe_dx, list_node } = layout;
    let (m, sp, ic) = (ctx.theme.metrics, ctx.theme.metrics.spacing, ctx.theme.metrics.icon);
    let opacity_override = ctx.slider_overrides.iter()
        .find_map(|(id, v)| (*id == SliderId::LayerOpacity(layer.id)).then_some(*v));
    let effective_opacity = opacity_override.unwrap_or(layer.opacity);

    let depth = (layer.depth as f32 * INDENT_STEP).min(INDENT_MAX);
    let sq = |size| Span::Center { size };
    let btn = (Main::Fixed(ACTION_BTN_SIZE), sq(ACTION_BTN_SIZE));
    let mut slots = Flex::row()
        .slot_after(sp.xs, btn.0, btn.1).slot_after(sp.xs, btn.0, btn.1)
        .slot_after(sp.xs + depth, Main::Fixed(THUMB_SIZE), sq(THUMB_SIZE));
    let mut trail = sp.sm;
    if layer.selection_layer { slots = slots.slot_after(trail, btn.0, btn.1); trail = sp.xs; }
    if layer.has_mask {
        slots = slots.slot_after(trail, Main::Fixed(ic.sm), sq(ic.xl))
            .slot_after(sp.xs, Main::Fixed(MASK_WIDTH), sq(THUMB_SIZE));
        trail = sp.sm;
    }
    if layer.paper.is_some() {
        slots = slots.slot_after(trail, Main::Fixed(PAPER_SIZE), sq(PAPER_SIZE)); trail = sp.sm;
    }
    slots = slots.slot_after(trail + sp.xs, Main::Fill { min: LABEL_MIN_WIDTH }, Span::FILL)
        .slot_after(sp.sm, Main::Fixed(ic.chevron), sq(ic.chevron));
    if layer.can_drop_below { slots = slots.slot_after(sp.sm, Main::Fixed(ic.md), sq(ic.md)); }
    let inner_r = place(row_r, Span::inset(sp.pad_compact, 0.0), Span::FILL);
    let mut rects = slots.place(inner_r).map(|(_, r)| r);
    let mut next = || rects.next().unwrap_or(Rect::ZERO);
    let (eye_r, sel_r, thumb_r) = (next(), next(), next());
    let (load_r, mask_rs, paper_r) = (
        layer.selection_layer.then(&mut next), layer.has_mask.then(|| (next(), next())),
        layer.paper.is_some().then(&mut next),
    );
    let (label_r, lock_r, grip_r) = (next(), next(), layer.can_drop_below.then(&mut next));
    let centered = |r: Rect, size: f32| place(r, sq(size), sq(size));

    let sy = row_r.y - scroll_y;
    let body_hit = Rect::new(
        thumb_r.x + swipe_dx, sy, (row_r.max_x() - thumb_r.x).max(BODY_HIT_MIN_WIDTH), row_r.height,
    );
    let row_part = PanelPart::LayerRow {
        id: layer.id, tx: row_tx, row_offset_x: row_r.x - body_hit.x, row_width: row_r.width,
        can_swipe_left: !layer.swipe_actions.is_empty(), right_swipe: layer.right_swipe.clone(),
    };
    let row_node = layer_row_node_id(ctx.panel_mount, doc_id_str, layer.id);
    let row_state = ctx.interaction_for(&row_part, (idx < 512).then_some(row_node))
        .with(Interaction::SELECTED, layer.selected);

    let prev_tx = std::mem::replace(&mut ctx.paint.transform, row_tx);
    ctx.record(ElementKind::ListRow, row_r, Some(layer.label.as_str()));
    paint_layer_row_frame(&mut ctx.paint, ctx.theme, row_r, layer.editing, row_state);

    let vis_now = layer.visible && !layer.visibility_blocked;
    let (eye_i, eye_t) = if vis_now { ("layer-eye-symbolic", Tone::Normal) }
        else { ("layer-eye-hidden-symbolic", Tone::Muted) };
    layer_icon_button(ctx, eye_r, "visibility", centered(eye_r, ic.md), eye_i, eye_t);

    let sel_t = if layer.drawing || layer.selected { Tone::Accent } else { Tone::Secondary };
    let sel_i = layer.selection_icon;
    layer_icon_button(ctx, sel_r, sel_i, centered(sel_r, ic.md), sel_i, sel_t);

    ctx.record(ElementKind::Button, thumb_r, None);
    let wants_thumb = layer.has_thumbnail && !layer.adjustment_effect;
    let thumb_tex = if wants_thumb {
        ctx.record(ElementKind::CustomDrawing, thumb_r, None);
        resolve_thumbnail(ctx, state.thumbnails, layer.id, layer.paint_revision, false)
    } else { None };
    paint_layer_thumbnail_frame(&mut ctx.paint, ctx.theme, thumb_r, layer.content_selected, thumb_tex);
    if !wants_thumb {
        if layer.group {
            let icon = if layer.collapsed { "layer-folder-symbolic" } else { "layer-folder-open-symbolic" };
            layer_icon(ctx, centered(thumb_r, ic.xl), icon, Tone::Normal);
        } else if let Some(icon) = &layer.content_icon {
            const ICONS: [&str; 4] = [
                "layer-curves-symbolic", "layer-levels-symbolic",
                "layer-path-symbolic", "layer-selection-brush-symbolic",
            ];
            let found = ICONS.into_iter().find(|&n| n == icon.as_str());
            const ADJUSTMENTS_ICON: &str = "layer-adjustments-symbolic";
            let name = found.unwrap_or(ADJUSTMENTS_ICON);
            layer_icon(ctx, centered(thumb_r, ic.xl), name, Tone::Normal);
        }
    }
    if layer.pass_through {
        let corner = Span::End { inset: PASS_THROUGH_BADGE_END - ic.chevron, size: ic.chevron };
        layer_icon(ctx, place(thumb_r, corner, corner), "layer-group-pass-through-symbolic", Tone::Normal);
    }
    if let Some(load_r) = load_r {
        let i = "layer-selection-load-symbolic";
        layer_icon_button(ctx, load_r, i, centered(load_r, ic.md), i, Tone::Normal);
    }
    if let Some((link_r, mask_r)) = mask_rs {
        let link_i = if layer.mask_linked { "layer-link-symbolic" } else { "layer-unlink-symbolic" };
        layer_icon_button(ctx, link_r, link_i, centered(link_r, ic.xs), link_i, Tone::Secondary);
        ctx.record(ElementKind::Button, mask_r, None);
        ctx.record(ElementKind::CustomDrawing, mask_r, None);
        let mask_tex = layer.mask_id
            .and_then(|id| resolve_thumbnail(ctx, state.thumbnails, id, layer.mask_revision, true));
        paint_layer_mask_thumbnail(
            &mut ctx.paint, ctx.theme, mask_r, layer.mask_selected, layer.mask_enabled, mask_tex,
        );
    }
    if let Some(paper_r) = paper_r {
        ctx.record(ElementKind::Button, paper_r, Some("paper-texture"));
        paint_paper_tile(&mut ctx.paint, ctx.theme, paper_r);
    }
    if let Some(grip_r) = grip_r { layer_icon(ctx, grip_r, "layer-grip-symbolic", Tone::Grip); }
    if layer.locked || layer.alpha_locked {
        let icon = if layer.locked { "layer-lock-symbolic" } else { "layer-alpha-lock-symbolic" };
        layer_icon(ctx, lock_r, icon, Tone::Secondary);
    }

    let (label_x, label_w) = (label_r.x, label_r.width);
    let active_rename = state.inline_rename.and_then(|(rid, geom)| (rid == layer.id).then_some(geom));
    let subtitle = if active_rename.is_some() { None }
        else if opacity_override.is_some() {
            Some(format!("{}%", (effective_opacity * POLICY_PERCENT_SCALE).round() as i32))
        } else if !layer.description.is_empty() { Some(layer.description.clone()) } else { None };
    let (mut rename_box, mut rename_hit) = (None, None);
    if let Some(geom) = active_rename {
        let box_h = RENAME_BOX_HEIGHT.min(row_r.height - sp.sm).max(RENAME_BOX_MIN_HEIGHT);
        let box_r = Rect::new(label_x, row_r.y + (row_r.height - box_h) * 0.5, label_w, box_h);
        let (rename_part, rename_node) = (PanelPart::LayerRenameInput { id: layer.id }, ctx.scoped_node(LAYER_RENAME_NODE_ID));
        let rename_state = ctx.interaction_for(&rename_part, Some(rename_node));
        ctx.record(ElementKind::TextRun, box_r, Some(geom.display_text.as_str()));
        paint_layer_inline_rename(&mut ctx.paint, ctx.theme, box_r, geom, rename_state);
        ctx.paint.register_focus_owned(FocusEntry {
            node: rename_node, mount: ctx.panel_mount, part_key: rename_part.part_key(),
            scope: FocusScopeId::ROOT, takes_text: true, takes_space: true,
        }, ctx.component_key());
        ctx.bind_a11y(rename_node, A11yBinding::Layer {
            kind: LayerA11yKind::RenameInput, document_id: doc_id.cloned(), layer_id: layer.id,
        });
        rename_box = Some(box_r.translate(swipe_dx, -ctx.paint.scroll_y()));
        rename_hit = Some((box_r, rename_part));
    } else {
        let lh = m.typography.label.line_height;
        let ly = if subtitle.is_some() { row_r.y + sp.xs } else { row_r.y + (row_r.height - lh) * 0.5 };
        let title_r = Rect::new(label_x, ly, label_w, lh);
        ctx.record(ElementKind::TextRun, title_r, Some(layer.label.as_str()));
        paint_layer_title(&mut ctx.paint, ctx.theme, title_r, &layer.label, vis_now, layer.editing);
    }
    if let Some(sub) = subtitle {
        let sub_r = Rect::new(label_x, row_r.y + SUBTITLE_TOP_OFFSET, label_w, m.typography.sm.line_height);
        ctx.text(sub_r, sub.as_str(), TextRole::SmallSecondary, TextAlign::Start);
    }
    ctx.paint.transform = prev_tx;

    if !ctx.interactive() || !in_scroll_hit_range(sy, row_r.height, list_vp) { return rename_box; }
    let row_hit = Rect::new(row_r.x, sy, row_r.width, row_r.height);
    ctx.push_part_raw_cursor(body_hit, CursorIcon::Grab, Some(scroll_id), row_part);
    if let Some((_, mask_r)) = mask_rs {
        let action = LayerAction::Select { id: layer.id, mask: true };
        ctx.push_action_hit(mask_r.translate(swipe_dx, 0.0), hash_key((3u8, layer.id)), UiAction::Layer { action });
    }
    if let Some((box_r, rename_part)) = rename_hit {
        ctx.push_part_cursor(box_r.translate(swipe_dx, 0.0), CursorIcon::Text, rename_part);
    }
    let vis = UiAction::Layer { action: LayerAction::Visibility { id: layer.id, value: !layer.visible } };
    let sel = UiAction::Layer { action: LayerAction::ToggleSelection { id: layer.id } };
    let vis_hit = ctx.push_action_hit(eye_r.translate(swipe_dx, 0.0), hash_key((4u8, layer.id)), vis);
    let sel_hit = ctx.push_action_hit(sel_r.translate(swipe_dx, 0.0), hash_key((5u8, layer.id)), sel);
    if idx < 512 && ctx.declares_a11y() {
        let loc = &*ctx.snapshot.settings.localization;
        let bind = |ctx: &mut PanelContentContext<'_>, node, kind| {
            ctx.bind_a11y(node, A11yBinding::Layer { kind, document_id: doc_id.cloned(), layer_id: layer.id });
        };
        bind(ctx, row_node, LayerA11yKind::Row);
        ctx.declare(Some(list_node), row_node, || {
            let title = NativeCaption::LayerRow { title: layer.label.clone() }.message(loc);
            let mut row = labeled_node(Role::ListItem, format!("layer-row-{}", layer.id), title, Some(row_hit));
            row.add_action(Action::Click); row.add_action(Action::ScrollIntoView); row.add_action(Action::Focus);
            row
        });
        if let Some(r) = vis_hit {
            let n = layer_visibility_node_id(ctx.panel_mount, doc_id_str, layer.id);
            bind(ctx, n, LayerA11yKind::Visibility);
            ctx.declare(Some(row_node), n, || {
                let lbl = loc.text(MessageId::RESOURCES_LAYER_MENU_VISIBILITY);
                labeled_button(format!("layer-{}-visibility", layer.id), lbl.as_ref(), r)
            });
        }
        if let Some(r) = sel_hit {
            let n = layer_selection_node_id(ctx.panel_mount, doc_id_str, layer.id);
            bind(ctx, n, LayerA11yKind::Selection);
            ctx.declare(Some(row_node), n, || {
                let selected = loc.text(MessageId::NATIVE_SEARCH_SELECTED);
                let mut sel = labeled_button(format!("layer-{}-selection", layer.id), selected.as_ref(), r);
                if layer.selected { sel.set_state_description(selected.as_ref()); }
                sel
            });
        }
        let name_node = layer_name_node_id(ctx.panel_mount, doc_id_str, layer.id);
        bind(ctx, name_node, LayerA11yKind::Name);
        ctx.declare(Some(row_node), name_node, || {
            labeled_button(format!("layer-{}-name", layer.id), layer.label.as_str(), body_hit)
        });
    }
    rename_box
}

fn paint_layers_footer(ctx: &mut PanelContentContext<'_>, rect: Rect) {
    let (snapshot, m) = (ctx.snapshot, ctx.theme.metrics);
    let (loc, gap) = (&*snapshot.settings.localization, m.spacing.xs);
    let btn_sz = (rect.height - m.spacing.md).clamp(FOOTER_BTN_MIN_SIZE, FOOTER_BTN_MAX_SIZE);
    let more_r = place(rect, Span::End { inset: 0.0, size: btn_sz }, Span::Center { size: btn_sz });
    let slots: Vec<_> = snapshot.document.layer_tools.footer.iter().filter(|s| s.shown(rect.width)).collect();
    let row = slots.iter().fold(Flex::row().gap(gap).overflow(0.5), |f, _| {
        f.slot(Main::Fixed(btn_sz), Span::Center { size: btn_sz })
    });
    let row_bounds = place(rect, Span::Fill { before: 0.0, after: btn_sz + gap, min: 0.0 }, Span::FILL);
    let (new_node, del_node) = (ctx.scoped_node(LAYER_NEW_NODE_ID), ctx.scoped_node(LAYER_DELETE_NODE_ID));
    let mut declared = [false; 2];
    for (idx, r) in row.place(row_bounds) {
        let slot = slots[idx];
        let icon_name = footer_button_icon(slot.button);
        let icon_r = place(r, Span::Center { size: m.icon.md }, Span::Center { size: m.icon.md });
        let kind = if slot.button == LayerFooterButton::AddFilter { ElementKind::MenuButton }
            else { ElementKind::Button };
        let a11y_info = slot.item.action.as_ref().and_then(|a| match a {
            UiAction::Layer { action: LayerAction::New { group: false, .. } }
            | UiAction::Invoke { command: CommandId::AddLayer } => Some((0, new_node, "layer-new", MessageId::COMMAND_ADD_LAYER)),
            UiAction::Layer { action: LayerAction::DeleteSelected }
            | UiAction::Invoke { command: CommandId::DeleteLayer } => {
                Some((1, del_node, "layer-delete", MessageId::RESOURCES_LAYER_MENU_DELETE_SELECTED_LAYERS))
            }
            _ => None,
        });
        let key = hash_key((6u8, std::mem::discriminant(&slot.button), idx));
        let live = if slot.item.enabled && slot.item.action.is_some() {
            ctx.interaction_for_action(key, a11y_info.map(|(_, n, ..)| n))
        } else { Interaction::NONE };
        paint_layer_footer_button(&mut ctx.paint, ctx.theme, r, icon_r, icon_name, live.with(Interaction::DISABLED, !slot.item.enabled));
        ctx.record(kind, r, Some(icon_name));
        ctx.record(ElementKind::Icon, icon_r, Some(icon_name));
        if slot.item.enabled
            && let Some(action) = &slot.item.action
            && let Some(hit) = ctx.push_action_hit(r, key, action.clone())
            && let Some((di, node, aid, msg)) = a11y_info
            && !declared[di]
        {
            declared[di] = true;
            ctx.bind_a11y(node, A11yBinding::Action(action.clone()));
            ctx.declare(None, node, || labeled_button(aid, loc.text(msg).as_ref(), hit));
        }
    }
    let more_ir = place(more_r, Span::Center { size: m.icon.md }, Span::Center { size: m.icon.md });
    let more_icon = "layer-more-small-symbolic";
    paint_layer_footer_button(&mut ctx.paint, ctx.theme, more_r, more_ir, more_icon, Interaction::NONE);
    ctx.record(ElementKind::Button, more_r, Some(more_icon));
    ctx.record(ElementKind::Icon, more_ir, Some(more_icon));
}

fn footer_button_icon(button: LayerFooterButton) -> &'static str {
    use LayerFooterButton as B;
    match button {
        B::NewLayer => "list-add-symbolic", B::NewVectorLayer => "layer-path-symbolic",
        B::NewGroup => "folder-new-symbolic", B::NewSelectionLayer => "layer-selection-brush-symbolic",
        B::AddMask => "layer-mask-symbolic", B::AddFilter => "layer-adjustments-symbolic",
        B::ImportImage => "insert-image-symbolic", B::Delete => "user-trash-symbolic",
    }
}
