use std::{collections::HashMap, sync::Arc};

use accesskit::{Action, NodeId, Role};
use ctk::a11y::{labeled_button, labeled_node};
use ctk::{
    DEFAULT_DRAG_SLOP, DoubleClickTracker, GestureArbiter,
    GestureDecision, ImeCursorState, ImeEvent, EditEnd, InlineEditorGeometry,
    InlineTextEditor, MountedTextEditor, TextEditEvent, Interaction, KeyPress, PointerEvent, PointerPhase, ScrollAreaKey,
    ScrollBinding, ScrollView, SliderGroup, Update, VirtualList, allows_drag_scroll,
    hash_key, in_scroll_hit_range,
};
use ctk_scene::{CursorIcon, Rect, ScrollId, TransformId};
use layer_ui::{
    CommandId, ContextMenu, LayerAction, LayerDropBand, LayerDropHint, LayerDropProbe, LayerDropSurface,
    LayerFooterButton, LayerState, LayerSwipePolicy, MessageId, NumericControl,
    PanelScrollMeasurement, PointerKind, SelectionAction, SelectionMode, UiAction, UiSnapshot,
};
use layer_ui_kit::components::{charts::paint_flat_icon_button, controls::paint_blend_menu_button};
use layer_ui_kit::components::layer_row::{
    LayerFooterSlots, LayerHeaderSlots, LayerRowA11yIds, LayerRowMountedBounds, LayerRowControl, LayerRowInteraction, LayerRowView,
    layer_footer_button_icon, layer_swipe_action_rect, layer_swipe_tray_rect, layer_swipe_visual,
    paint_add_paper_row, paint_layer_connections_mode, paint_layer_drag_ghost, paint_layer_drop_hint,
    paint_layer_footer_button, paint_layer_swipe_action,
};
use layer_ui_kit::metrics::layers::*;
use layer_ui_kit::components::panel_layout::LayerPanelLayout;

use crate::a11y::{
    LAYER_BLEND_NODE_ID, LAYER_DELETE_NODE_ID, LAYER_NEW_NODE_ID, LAYER_RENAME_NODE_ID, LAYER_RENAME_RUN_NODE_ID,
    LAYERS_LIST_NODE_ID, layer_name_node_id, layer_row_node_id, layer_selection_node_id,
    layer_visibility_node_id,
};
use crate::panels::{
    AppIntent, AppSliderGroup, PanelEvent, PanelEventCtx, PanelMeasureContext,
    PanelModule, PanelPart, cancel_slider_group, handle_scroll_view_pointer,
    handle_scrollbar_pointer, handle_slider_group_pointer, bind_context_menu, handle_menu_pointer, PanelButtonOptions,
};
use crate::popup::active_document_id_str;
use crate::{
    SliderId, inventory::ElementKind,
    panel_ctx::PanelContentContext,
    targets::{A11yBinding, hit_test_layer_row_scrolled, hit_test_scroll},
};

pub const LAYER_THUMB_TEXTURE_BASE: u64 = 30_000;
pub const LAYER_THUMB_POOL_CAPACITY: usize = 96;

const POLICY_SWIPE_OFFSET_EPSILON: f32 = 0.1;

pub(crate) fn footer_more_key() -> u64 { hash_key((9u8, 0u64)) }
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
        PanelPart::LayerRow { document: claimed, .. } | PanelPart::LayerFooterMore { document: claimed, .. } | PanelPart::LayerSwipeAction { document: claimed, .. } => *claimed == document,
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
        PanelPart::LayerSwipeAction { document, id, key, action: UiAction::Layer { action }, .. } => snapshot.document.layers.iter()
            .find(|l| l.id == *id).is_some_and(|l| l.swipe_actions.iter().any(|a| a.enabled && a.action == *action && *key == swipe_action_key(*document, *id, a.id))),
        PanelPart::LayerRow { id, .. } | PanelPart::Action { action: UiAction::Layer { action: LayerAction::ToggleSelection { id } }, .. } => exists(*id, false),
        PanelPart::Action { action: UiAction::Layer { action: LayerAction::Select { id, mask: true } }, .. } => exists(*id, true),
        _ => true,
    }
}

fn swipe_action_key(document: u64, id: u64, action: &str) -> u64 { hash_key((1u8, document, id, action)) }
fn row_swipe_offset(swipe: Option<(u64, u64, f32)>, document: u64, id: u64) -> f32 {
    swipe.filter(|(doc, row, _)| *doc == document && *row == id).map_or(0., |(_, _, offset)| offset)
}

struct LayerRowDrag {
    document: u64,
    contact: u64,
    workspace: Option<String>,
    id: u64,
    thumbnail_rect: Rect,
    scroll_binding: Option<(ScrollId, Option<TransformId>, f32, f32)>,
    swipe: LayerSwipePolicy,
    swipe_origin: f32,
    can_reorder: bool,
    prefer_drag: bool,
    right_swipe: Option<LayerAction>,
    tap_action: Option<(u64, UiAction)>,
    arbiter: GestureArbiter,
    preview: Option<LayerDropProbe>,
    hint: Option<LayerDropHint>,
}
impl LayerRowDrag {
    fn owner_hint(&self, snapshot: &UiSnapshot) -> Option<LayerDropHint> {
        let probe = self.preview.as_ref()?;
        if self.arbiter.decision != GestureDecision::Drag
            || !probe.matches_context(snapshot.document.document_file.epoch, snapshot.document.document_file.revision,
                snapshot.layout.workspace_id.as_deref()) { return None; }
        snapshot.layer_drop_receipt.as_ref().filter(|r| r.probe == *probe).and_then(|r| r.hint)
    }
}

pub struct LayersPanel {
    pub(crate) sliders: AppSliderGroup,
    pub(crate) scroll: ScrollView,
    row_drag: Option<LayerRowDrag>,
    swipe: Option<(u64, u64, f32)>,
    rename_node: NodeId,
    inline_rename: Option<u64>,
    rename_editor: MountedTextEditor,
    optimistic_rename_layer: Option<u64>,
    last_layer_click: DoubleClickTracker<u64>,
    revision: u64,
}

fn layer_msg(action: LayerAction) -> AppIntent { AppIntent::from(UiAction::Layer { action }) }

impl LayersPanel {
    pub fn new(scroll_key: ScrollAreaKey, rename_node: NodeId) -> Self {
        Self {
            sliders: SliderGroup::with_filter(|id| matches!(id, SliderId::LayerOpacity(_))),
            scroll: ScrollView::new(scroll_key),
            row_drag: None, swipe: None,
            rename_node, inline_rename: None, rename_editor: MountedTextEditor::default(),
            optimistic_rename_layer: None, last_layer_click: DoubleClickTracker::new(),
            revision: 0,
        }
    }

    fn open_footer_more(part: &PanelPart, anchor: Rect, ctx: &mut PanelEventCtx<'_>) -> Update<AppIntent> {
        let PanelPart::LayerFooterMore { document, width, target } = part else { return Update::ignored() };
        let Some(snapshot) = ctx.snapshot.filter(|s| s.document.document_file.epoch == *document) else { return Update::ignored() };
        let tools = &snapshot.document.layer_tools;
        let current = tools.editing_layer.as_ref().map(|l| layer_ui::LayerContextTarget { document_epoch: *document, layer: l.id, mask: l.mask_selected });
        if current != *target { return Update::ignored(); }
        let key = footer_more_key();
        let base = crate::panel_ctx::panel_button_base_node(layer_ui::Panel::Layers, &super::PanelPartKey::Local(key)).unwrap();
        let node = ctx.scoped_node(base);
        let overflow = layer_ui::layer_footer_overflow(&tools.footer, *width);
        if let Some(target) = target {
            return Update::intent(AppIntent::RequestLayerContextMenu { request: ctx.alloc_action_seq(), target: *target, anchor, mount: ctx.panel_mount, opener: Some(node), overflow }).with_focus(node);
        }
        if overflow.is_empty() { return Update::ignored(); }
        let model = ContextMenu { title: snapshot.settings.localization.text(MessageId::WORKSPACE_CONTROL_LAYER_ACTIONS).to_string(), sections: vec![overflow] };
        let key = crate::popup::PanelMenuKey::new(key, layer_ui::Panel::Layers, snapshot);
        let menu = crate::popup::MenuSource::Frozen(crate::popup::AppPopupKey::PanelContext(key), model.into());
        Update::intent(menu.open(anchor, Some((ctx.panel_mount, Some(node))))).with_focus(node)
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

    fn bump(&mut self) { self.revision = self.revision.wrapping_add(1); }

    pub(crate) fn inline_rename_editor(&self) -> Option<(u64, &InlineTextEditor)> {
        Some((self.inline_rename?, self.rename_editor.editor()?))
    }
    pub(crate) fn rename_focus_node(&self) -> NodeId { self.rename_node }
    pub(crate) fn set_inline_rename_text(&mut self, text: &str) {
        self.rename_editor.handle(TextEditEvent::SetText(text), false);
    }
    pub(crate) fn sync_rename_box(&mut self) {
        self.rename_editor.sync();
    }
    pub(crate) fn on_scroll_built(&mut self, binding: ScrollBinding, built_offset_y: f32) {
        self.scroll.on_binding(binding, built_offset_y);
        if let Some(d) = self.row_drag.as_mut() && let Some(b) = d.scroll_binding.as_mut() {
            (b.0, b.1, b.2) = (binding.scroll_id, Some(binding.transform_id), binding.max_scroll_y);
        }
    }

    fn set_swipe(&mut self, document: u64, id: u64, offset: f32) {
        self.swipe = (offset.abs() > POLICY_SWIPE_OFFSET_EPSILON).then_some((document, id, offset));
    }

    fn start_rename(&mut self, id: u64, snapshot: Option<&UiSnapshot>, scale: f32) {
        let init = snapshot.and_then(|s| s.document.layers.iter().find(|l| l.id == id)).map_or("", |l| l.label.as_str());
        self.inline_rename = Some(id);
        self.rename_editor.place(self.rename_node, None);
        self.rename_editor.begin(init, RENAME_FONT_SIZE, scale, None);
    }
    fn finish_rename(&mut self, id: u64, name: Option<&str>) -> Update<AppIntent> {
        (self.inline_rename, self.optimistic_rename_layer) = (None, None);
        self.rename_editor.close();
        self.rename_editor.place(self.rename_node, None);
        let action = match name.map(str::trim).filter(|s| !s.is_empty()) {
            Some(trimmed) => LayerAction::Rename { id, name: trimmed.to_owned() },
            None => LayerAction::CancelRename,
        };
        Update::intent(layer_msg(action)).with_ime_changed()
    }
    fn commit_rename_on_focus_lost(&mut self) -> Update<AppIntent> {
        let Some(id) = self.inline_rename else { return Update::ignored() };
        if self.rename_editor.handle(TextEditEvent::Blur(self.rename_node), false).is_none() { return Update::ignored(); }
        let text = self.rename_editor.editor().unwrap().committed_text();
        let mut upd = self.finish_rename(id, Some(&text));
        upd.consumed = false;
        upd
    }
    fn active_drag_id(&self) -> Option<u64> {
        self.row_drag.as_ref().filter(|d| d.can_reorder && d.arbiter.decision == GestureDecision::Drag).map(|d| d.id)
    }
    fn drop_hint(&self, snapshot: &UiSnapshot) -> Option<LayerDropHint> {
        self.row_drag.as_ref()?.owner_hint(snapshot)
    }

    fn handle_pointer(&mut self, event: &PointerEvent, part: Option<&PanelPart>, hit_r: Rect, ctx: &mut PanelEventCtx<'_>) -> Update<AppIntent> {
        self.rename_editor.set_scale(ctx.scale);
        let document = ctx.snapshot.map_or(0, |s| s.document.document_file.epoch);
        if self.row_drag.as_ref().is_some_and(|drag| drag.document != document
            || drag.workspace.as_deref() != ctx.snapshot.and_then(|s| s.layout.workspace_id.as_deref())) { return self.cancel_interaction(); }
        if event.phase == PointerPhase::Down && part.is_some_and(|part| !ctx.snapshot.map_or_else(|| row_control_claims(part, document), |snapshot| row_control_is_live(part, snapshot))) { return Update::consumed(); }
        if let Some(u) = handle_menu_pointer(event, part, hit_r, ctx) { return u; }
        if let Some(u) = handle_slider_group_pointer(&mut self.sliders, event, part, hit_r, ctx) { return u; }
        if let Some(u) = handle_scrollbar_pointer(&mut self.scroll, event, part) { return u; }
        match event.phase {
            PointerPhase::Down => match part {
                Some(PanelPart::Action { action, .. }) => {
                    if let UiAction::Layer { action: LayerAction::Select { id, mask: true } } = action
                        && (event.modifiers.ctrl || event.modifiers.logo)
                    {
                        return Update::intent(AppIntent::from(UiAction::Selection {
                            action: SelectionAction::LoadThumbnail { id: *id, mask: true, shift: event.modifiers.shift, alt: event.modifiers.alt },
                        }));
                    }
                    if let UiAction::Layer { action: LayerAction::ToggleSelection { id } } = action
                        && event.modifiers.shift
                    {
                        return Update::intent(layer_msg(LayerAction::SelectRow { id: *id, extend: true, toggle: true }));
                    }
                    handle_scroll_view_pointer(&mut self.scroll, event, part, ctx)
                }
                Some(PanelPart::LayerRenameInput { .. }) => {
                    self.rename_editor.handle(TextEditEvent::Press { rect: hit_r, pos: event.pos, padding: layer_ui_kit::CAPY_METRICS.spacing.sm }, false);
                    Update::consumed().with_focus(self.rename_node).with_ime_changed()
                },
                Some(part @ (PanelPart::LayerRow { .. } | PanelPart::LayerSwipeAction { .. })) => {
                    let (id, geometry, swipe, right_swipe, tap_action) = match part {
                        PanelPart::LayerRow { id, geometry, swipe, right_swipe, .. } =>
                            (*id, Some(geometry.at_body(hit_r)), *swipe, right_swipe.clone(), None),
                        PanelPart::LayerSwipeAction { id, key, swipe, action, .. } =>
                            (*id, None, *swipe, None, Some((*key, action.clone()))),
                        _ => unreachable!(),
                    };
                    let layer = ctx.snapshot.and_then(|s| s.document.layers.iter().find(|l| l.id == id));
                    if geometry.is_some() && self.last_layer_click.record(id, event.pos, event.now_ns)
                        && layer.is_some_and(|l| l.can_rename)
                    {
                        self.start_rename(id, ctx.snapshot, ctx.scale);
                        self.optimistic_rename_layer = Some(id);
                        return Update::intent(layer_msg(LayerAction::BeginRename { id }))
                            .with_focus(self.rename_node).with_ime_changed();
                    }
                    let cleared = self.swipe.is_some_and(|(doc, row, _)| doc != document || row != id);
                    if cleared { self.swipe = None; self.bump(); }
                    let swipe_origin = swipe.offset(0., -row_swipe_offset(self.swipe, document, id)).max(0.);
                    let skey = self.scroll.key();
                    let scroll_binding = hit_test_scroll(ctx.hits, ctx.parts, ctx.property_nodes, event.pos)
                        .filter(|(_, key, _)| *key == skey)
                        .map(|(_, _, b)| (b.scroll_id, Some(b.transform_id), b.max_scroll_y, self.scroll.offset_y()));
                    let source = match event.source {
                        ctk::PointerSource::Mouse { .. } => PointerKind::Mouse,
                        ctk::PointerSource::Pen { .. } => PointerKind::Pen,
                        ctk::PointerSource::Touch { .. } => PointerKind::Touch,
                    };
                    let handle = geometry.as_ref().and_then(|g| g.grip).is_some_and(|grip| grip.contains(event.pos));
                    let at_rest = swipe_origin == 0.;
                    let can_reorder = geometry.is_some() && layer.is_some_and(|l| l.can_drag(source, handle, at_rest));
                    self.row_drag = Some(LayerRowDrag {
                        document, id, contact: ctx.alloc_action_seq(), workspace: ctx.snapshot.and_then(|s| s.layout.workspace_id.clone()), thumbnail_rect: geometry.as_ref().map_or(Rect::ZERO, |g| g.thumb), scroll_binding,
                        swipe, swipe_origin, can_reorder, prefer_drag: handle && can_reorder, right_swipe, tap_action,
                        arbiter: GestureArbiter::new(event.pos, event.now_ns, DEFAULT_DRAG_SLOP), preview: None, hint: None,
                    });
                    let mut upd = Update::consumed().with_scroll_capture(skey);
                    if self.inline_rename.is_none() && geometry.is_some() {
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
                let allow_swipe = allows_drag_scroll(event.source) && !drag.prefer_drag;
                let previous_decision = drag.arbiter.decision;
                let decision = drag.arbiter.arbitrate(event.pos, event.source, allow_swipe && drag.swipe.can_reveal(), allow_swipe && drag.swipe.can_swipe_right(drag.swipe_origin), can_scroll, drag.prefer_drag);
                if previous_decision == GestureDecision::Undecided && decision != GestureDecision::Undecided {
                    self.last_layer_click.clear();
                }
                match decision {
                    GestureDecision::Undecided => {}
                    GestureDecision::HorizontalSwipe => {
                        let (document, id, offset) = (drag.document, drag.id, drag.swipe.offset(drag.swipe_origin, dx));
                        self.set_swipe(document, id, offset);
                        self.bump();
                        resp.rebuild = true;
                    }
                    GestureDecision::VerticalScroll => {
                        drag.arbiter.update_velocity(event.pos, event.now_ns);
                        if let Some((_, _, max_y, start_y)) = drag.scroll_binding { self.scroll.apply_offset(start_y - dy, max_y, &mut resp); }
                    }
                    GestureDecision::Drag => {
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
                        if !same || previous_decision != GestureDecision::Drag {
                            self.bump();
                            resp.rebuild = true;
                        }
                    }
                }
                resp
            }
            PointerPhase::Up => {
                let Some(drag) = self.row_drag.take() else { return handle_scroll_view_pointer(&mut self.scroll, event, part, ctx); };
                let mut resp = Update::consumed().with_release();
                match drag.arbiter.decision {
                    GestureDecision::Undecided => {
                        if let Some((key, action)) = drag.tap_action {
                            if row_swipe_offset(self.swipe, drag.document, drag.id) > 0.
                                && part.is_some_and(|p| matches!(p, PanelPart::LayerSwipeAction { key: current, action: a, .. } if *current == key && *a == action)
                                && ctx.snapshot.is_some_and(|s| row_control_is_live(p, s)))
                            {
                                self.swipe = None;
                                self.bump();
                                return Update::intent(AppIntent::from(action)).with_release().with_rebuild();
                            }
                            return resp;
                        }
                        let layer = ctx.snapshot.and_then(|s| s.document.layers.iter().find(|l| l.id == drag.id));
                        let on_thumb = drag.thumbnail_rect.contains(event.pos);
                        let ctrl_meta = event.modifiers.ctrl || event.modifiers.logo;
                        if on_thumb && ctrl_meta && layer.is_some_and(|l| !l.group) {
                            resp.push_intent(AppIntent::from(UiAction::Selection { action: SelectionAction::LoadThumbnail { id: drag.id, mask: false, shift: event.modifiers.shift, alt: event.modifiers.alt } }));
                        } else if on_thumb && layer.is_some_and(|l| l.group) {
                            resp.push_intent(layer_msg(LayerAction::Collapse { id: drag.id }));
                        } else if event.modifiers.shift || ctrl_meta {
                            resp.push_intent(layer_msg(LayerAction::SelectRow { id: drag.id, extend: event.modifiers.shift, toggle: ctrl_meta }));
                        } else {
                            resp.push_intent(layer_msg(LayerAction::Select { id: drag.id, mask: false }));
                        }
                    }
                    GestureDecision::HorizontalSwipe => {
                        let offset = row_swipe_offset(self.swipe, drag.document, drag.id);
                        let (target, toggle) = drag.swipe.release(drag.swipe_origin, offset, true);
                        self.set_swipe(drag.document, drag.id, target);
                        if toggle && let Some(action) = drag.right_swipe
                            && ctx.snapshot.is_some_and(|s| s.document.layers.iter().find(|l| l.id == drag.id)
                                .and_then(|l| l.right_swipe.as_ref()) == Some(&action))
                        { resp.push_intent(layer_msg(action)); }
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
        let Some(id) = self.inline_rename else { return Update::ignored(); };
        let Some(edit) = self.rename_editor.handle(TextEditEvent::Key { key, focused: focused.or(Some(self.rename_node)) }, false) else { return Update::ignored(); };
        match edit.end {
            EditEnd::Commit => {
                let text = self.rename_editor.editor().unwrap().committed_text();
                self.finish_rename(id, Some(&text))
            }
            EditEnd::Cancel => self.finish_rename(id, None),
            _ => Update::consumed().with_ime_changed(),
        }
    }
    fn handle_ime(&mut self, ime: &ImeEvent) -> Update<AppIntent> {
        self.rename_editor.handle(TextEditEvent::Ime(ime), false)
            .map_or_else(Update::ignored, |_| Update::consumed().with_ime_changed())
    }
    fn cancel_interaction(&mut self) -> Update<AppIntent> {
        let mut resp = cancel_slider_group(&mut self.sliders);
        resp.merge(self.scroll.cancel_drag());
        if let Some(drag) = self.row_drag.take() {
            if self.swipe.is_some_and(|(doc, id, _)| doc == drag.document && id == drag.id) { self.swipe = None; }
            self.bump();
            resp.merge(Update::consumed().with_release().with_rebuild());
        }
        resp
    }
    pub(crate) fn clear_rename_state(&mut self) -> bool {
        let had = self.inline_rename.is_some() || self.optimistic_rename_layer.is_some();
        self.inline_rename = None;
        self.optimistic_rename_layer = None;
        self.rename_editor.close();
        self.rename_editor.place(self.rename_node, None);
        if had { self.bump(); }
        had
    }
    pub(crate) fn reconcile_layers(&mut self, snapshot: &UiSnapshot, scale: f32, allow_rename: bool) -> bool {
        self.rename_editor.set_scale(scale);
        let mut changed = self.sliders.reconcile(snapshot.acked_action_seq);
        if let Some(drag) = &mut self.row_drag {
            let hint = drag.owner_hint(snapshot);
            if hint != drag.hint {
                drag.hint = hint;
                self.bump();
                changed = true;
            }
        }
        if self.swipe.is_some_and(|(document, id, offset)| document != snapshot.document.document_file.epoch
            || snapshot.document.layers.iter().find(|l| l.id == id).is_none_or(|layer|
                (offset > 0. && !layer.swipe_actions.iter().any(|a| a.enabled)) || (offset < 0. && layer.right_swipe.is_none())))
        {
            self.swipe = None;
            self.bump();
            changed = true;
        }
        if !allow_rename {
            return changed | self.clear_rename_state();
        }
        match snapshot.document.layer_tools.rename_layer {
            Some(id) => {
                if self.optimistic_rename_layer == Some(id) { self.optimistic_rename_layer = None; }
                if self.inline_rename != Some(id) { self.start_rename(id, Some(snapshot), scale); changed = true; }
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
    fn extra_revision(&self) -> u64 { self.revision.wrapping_add(self.rename_editor.revision()) }
    fn has_extra_interaction(&self) -> bool { self.row_drag.is_some() }
    fn active_editor(&self, node: NodeId) -> Option<&InlineTextEditor> {
        self.rename_editor.active_editor(node)
    }
    fn ime_state(&mut self) -> Option<ImeCursorState> {
        self.rename_editor.ime_state()
    }



    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        let rename_geom = self.inline_rename_editor().map(|(id, e)| (id, e.paint_geometry()));
        let state = LayersPaintState {
            thumbnails: &ctx.shared.layer_thumbnails, swipe: self.swipe,
            dragging_id: self.active_drag_id(), drop_hint: self.drop_hint(ctx.snapshot),
            inline_rename: rename_geom.as_ref().map(|(id, g)| (*id, g)),
        };
        let rename_box = (body.width >= MIN_BODY_WIDTH && body.height >= MIN_BODY_HEIGHT)
            .then(|| paint_layers_content(ctx, body, &state)).flatten();
        self.rename_editor.place(self.rename_node, rename_box);
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => self.handle_pointer(event, part, hit_rect, ctx),
            PanelEvent::SecondaryClick { event: ctk::SecondaryClickEvent { pos, .. }, part, ctx, .. }
            | PanelEvent::LongPress { event: ctk::LongPressEvent { pos, .. }, part, ctx, .. } => self.open_row_context(part, ctk::overlay::pointer_anchor(pos), None, ctx),
            PanelEvent::ContextMenu { part, anchor, opener, ctx } => self.open_row_context(Some(part), anchor, Some(opener), ctx),
            PanelEvent::Activate { part: part @ PanelPart::LayerSwipeAction { document, id, action, .. }, ctx, .. } => {
                if row_swipe_offset(self.swipe, *document, *id) > 0.
                    && ctx.snapshot.is_some_and(|s| row_control_is_live(part, s))
                {
                    self.swipe = None;
                    self.bump();
                    Update::intent(AppIntent::from(action.clone())).with_rebuild()
                } else { Update::ignored() }
            }
            PanelEvent::Activate { part, hit_rect, ctx } => Self::open_footer_more(part, hit_rect, ctx),
            PanelEvent::Scroll { delta, part: PanelPart::ScrollArea { max_scroll_y, .. }, .. } => self.scroll.handle_wheel(delta[1], *max_scroll_y),
            PanelEvent::Key { key, focused, .. } => self.handle_key(key, focused),
            PanelEvent::Ime(i) => self.handle_ime(i),
            PanelEvent::FocusLost(node) if node == self.rename_node => self.commit_rename_on_focus_lost(),

            PanelEvent::Reconcile { snapshot: s, scale } => { self.reconcile_layers(s, scale, false); Update::ignored() }
            _ => Update::ignored(),
        }
    }
}

pub(crate) fn measure_layers(ctx: &PanelMeasureContext<'_>, compact: bool) -> (f32, PanelScrollMeasurement) {
    let rows = ctx.snapshot.document.layer_tools.presented_rows(&ctx.snapshot.document.layers);
    LayerPanelLayout::measure(rows, compact, ctx.metrics)
}

struct LayersPaintState<'a> {
    thumbnails: &'a HashMap<(u64, bool), (u64, u64)>,
    swipe: Option<(u64, u64, f32)>,
    dragging_id: Option<u64>,
    drop_hint: Option<LayerDropHint>,
    inline_rename: Option<(u64, &'a InlineEditorGeometry)>,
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
    let compact = ctx.bubble_card().is_some_and(|(_, card)| !card.full);
    let frame = LayerPanelLayout::new(body, compact, &m);
    if let Some(header) = frame.header { paint_layers_header(ctx, header, doc_id_arc.as_ref()); }
    let list_vp = frame.list;
    let (layers, add_paper) = (&snapshot.document.layers, snapshot.document.layer_tools.add_paper.as_ref());
    let list = VirtualList::new(snapshot.document.layer_tools.presented_rows(layers), m.layer_row_stride(), m.layer_row_height);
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
            let document = snapshot.document.document_file.epoch;
            let swipe = LayerSwipePolicy::for_layer(layer, row_r.width);
            let offset = swipe.offset(0., -row_swipe_offset(state.swipe, document, layer.id));
            if offset > 0. && !layer.swipe_actions.is_empty() {
                let count = layer.swipe_actions.len();
                let clip = layer_swipe_tray_rect(row_r, offset);
                for (ai, sa) in layer.swipe_actions.iter().enumerate() {
                    let (ar, key) = (layer_swipe_action_rect(row_r, count, ai), swipe_action_key(document, layer.id, sa.id));
                    let visible = ar.intersect(clip);
                    if visible.is_empty() { continue; }
                    let ((tone, icon), st) = (layer_swipe_visual(sa.id), ctx.action_state(key, sa.enabled));
                    ctx.paint.with_clip(clip, ctk_scene::Radii::ZERO, |paint|
                        paint_layer_swipe_action(paint, ctx.theme, ar, icon, sa.label.as_ref(), tone, st));
                    let part = PanelPart::LayerSwipeAction { document, id: layer.id, key, swipe, action: UiAction::Layer { action: sa.action.clone() } };
                    let node = ctx.button_node(&part.key()).unwrap();
                    super::bind_button_target(ctx, visible, part, node, sa.label.as_ref(), PanelButtonOptions { enabled: sa.enabled, ..Default::default() });
                }
            }
            let row_r = row_r.translate(-offset, 0.0);
            let layout = LayerRowLayout { idx, row_r, list_node, compact, swipe };
            let (row_rename, thumb_r) = paint_layer_row(ctx, state, layer, layout, doc_id_str, doc_id_arc.as_ref());
            if row_rename.is_some() { rename_box = row_rename; }
            if state.dragging_id == Some(layer.id) { paint_layer_drag_ghost(&mut ctx.paint, ctx.theme, row_r, &layer.label); }
            if let Some(hint) = state.drop_hint && hint.target == layer.id {
                paint_layer_drop_hint(&mut ctx.paint, ctx.theme, row_r, thumb_r, hint.position);
            }
        }
    });
    if let Some(footer) = frame.footer { paint_layers_footer(ctx, footer); }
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
    ctx.numeric_slider(SliderId::LayerOpacity(layer_id), None, &NumericControl::layer_opacity(), opacity, hs.slider, controls.opacity && ed.is_some());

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
        paint_flat_icon_button(&mut ctx.paint, ctx.theme, r, icon, hs.toggle_icon_size, st);
        ctx.record(ElementKind::Toggle, r, Some(tag));
        ctx.record(ElementKind::Icon, r, Some(icon));
        if enabled && let Some(act) = ui_action { ctx.push_action_hit(r, key, act); }
    }
}

struct LayerRowLayout { idx: usize, row_r: Rect, list_node: NodeId, compact: bool, swipe: LayerSwipePolicy }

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
    let LayerRowLayout { idx, row_r, list_node, compact, swipe } = layout;
    let active_rename = state.inline_rename.and_then(|(id, g)| (id == layer.id).then_some(g));
    let view = LayerRowView::with_mode(row_r, layer, &ctx.theme.metrics, active_rename, ctx.slider_override(&SliderId::LayerOpacity(layer.id)), compact);
    let row_node = layer_row_node_id(ctx.panel_mount, doc_id_str, layer.id);
    let document = ctx.snapshot.document.document_file.epoch;
    let row_part = PanelPart::LayerRow {
        document, id: layer.id, geometry: view.hit_geometry(),
        swipe, right_swipe: layer.right_swipe.clone(),
    };
    let mut interaction = LayerRowInteraction::default();
    interaction.row = ctx.interaction_for(&row_part, Some(row_node));
    let body_hit = ctx.mount_control(view.body, row_part, crate::panel_ctx::MountedFocus::Button.control(row_node, CursorIcon::Default), None).map(|(_, bounds)| bounds);
    let (mut vis_hit, mut sel_hit) = (None, None);
    for (control, rect) in view.controls() {
        let (key, action) = control_action(document, layer, control);
        interaction.set(control, ctx.action_state(key, action.is_some()));
        if control == LayerRowControl::Mask {
            if let Some(action) = action {
                let part = PanelPart::Action { key, action };
                let node = ctx.button_node(&part.key()).unwrap();
                if let Some((hit, bounds)) = ctx.mount_control(rect, part, crate::panel_ctx::MountedFocus::Button.control(node, CursorIcon::Pointer), None)
                    && idx < 512 && ctx.declares_a11y()
                {
                    let label = ctx.snapshot.settings.localization.text(MessageId::NATIVE_LAYERS_MASK_PREVIEW);
                    let bounds = bounds.intersect(ctx.visible_clip());
                    ctx.bind_a11y(node, A11yBinding::PanelButton(hit));
                    ctx.declare_scrolled(Some(row_node), node, rect, || {
                        let mut n = labeled_button(format!("layer-{}-mask", layer.id), label.as_ref(), bounds);
                        n.set_selected(layer.mask_selected);
                        n.add_action(Action::ShowContextMenu);
                        n
                    });
                }
            }
            continue;
        }
        let hit = action.and_then(|action| ctx.push_action_hit(rect, key, action));
        match control { LayerRowControl::Visibility => vis_hit = hit, LayerRowControl::Selection => sel_hit = hit, _ => {} }
    }
    let rn = ctx.scoped_node(LAYER_RENAME_NODE_ID);
    let rename_hit = view.rename_box.and_then(|rect| {
        let part = PanelPart::LayerRenameInput { id: layer.id };
        interaction.rename = ctx.interaction_for(&part, Some(rn));
        ctx.mount_control(rect, part, crate::panel_ctx::MountedFocus::Text.control(rn, CursorIcon::Text), None).map(|(_, bounds)| bounds)
    });
    let thumb_tex = view.wants_thumbnail().then(|| resolve_thumbnail(ctx, state.thumbnails, layer.id, layer.paint_revision, false)).flatten();
    let mask_tex = view.slots.mask.and_then(|_| layer.mask_id.and_then(|id| resolve_thumbnail(ctx, state.thumbnails, id, layer.mask_revision, true)));
    let sy = ctx.paint.scroll_y();
    let clip = ctx.visible_clip();
    let record = crate::inventory::PanelInventory::recorder(ctx.output.inventory.as_mut(), sy, clip);
    view.paint(&mut ctx.paint, ctx.theme, &interaction, thumb_tex, mask_tex, state.dragging_id == Some(layer.id), record);

    if idx < 512 && ctx.declares_a11y() && let Some(body) = body_hit {
        let ids = LayerRowA11yIds {
            list: list_node, row: row_node,
            visibility: layer_visibility_node_id(ctx.panel_mount, doc_id_str, layer.id),
            selection: layer_selection_node_id(ctx.panel_mount, doc_id_str, layer.id),
            name: layer_name_node_id(ctx.panel_mount, doc_id_str, layer.id),
            rename: rn, rename_run: ctx.scoped_node(LAYER_RENAME_RUN_NODE_ID),
        };
        let owner = ctx.component_key();
        let bounds = LayerRowMountedBounds { body, visibility: vis_hit, selection: sel_hit, rename: rename_hit, clip };
        let bindings = &mut *ctx.a11y_bindings;
        view.declare_accessibility(&mut ctx.paint, &ctx.snapshot.settings.localization, ids, bounds, owner, |node, kind| {
            bindings.insert(node, A11yBinding::Layer { kind, document_id: doc_id.cloned(), layer_id: layer.id });
        });
    }
    (view.rename_box.map(|r| r.translate(0.0, -sy)), view.slots.thumb)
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
    let document = snapshot.document.document_file.epoch;
    let target = snapshot.document.layer_tools.editing_layer.as_ref().map(|l| layer_ui::LayerContextTarget { document_epoch: document, layer: l.id, mask: l.mask_selected });
    let part = PanelPart::LayerFooterMore { document, width: rect.width, target };
    let node = ctx.button_node(&part.key()).unwrap();
    super::bind_button_target(ctx, more_r, part, node, &label, PanelButtonOptions { enabled, has_popup: true, ..Default::default() });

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
        let (mut seq, parts, hits, nodes) = (1u64, crate::targets::ScenePartTables::default(), crate::hit::SceneHits::new(), crate::property_nodes::ScenePropertyNodes::default());
        let mut pctx = PanelEventCtx {
            panel_mount: MountId::new(WidgetId::next(), MountGeneration::INITIAL), is_primary: true, snapshot: None,
            hits: &hits, parts: &parts, scroll_offsets: &[], property_nodes: &nodes, scale: 1.0, next_action_seq: &mut seq,
        };
        let mut ev = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [10.0, 10.0], [400.0, 400.0], 0);
        ev.modifiers = KeyModifiers { ctrl: true, shift: true, ..KeyModifiers::default() };
        let mask_p = PanelPart::Action { key: mask_action_key(0, 42), action: UiAction::Layer { action: LayerAction::Select { id: 42, mask: true } } };
        let u1 = panel.handle_pointer(&ev, Some(&mask_p), Rect::new(0.0, 0.0, 28.0, 28.0), &mut pctx);
        assert!(u1.ops.iter().any(|op| matches!(op, UpdateOp::Intent(AppIntent::Session(crate::SessionCommand::Ui(UiAction::Selection { action: SelectionAction::LoadThumbnail { id: 42, mask: true, shift: true, .. } }))))));

        ev.modifiers = KeyModifiers { shift: true, ..KeyModifiers::default() };
        let sel_p = PanelPart::Action { key: sel_action_key(0, 42), action: UiAction::Layer { action: LayerAction::ToggleSelection { id: 42 } } };
        let u2 = panel.handle_pointer(&ev, Some(&sel_p), Rect::new(0.0, 0.0, 26.0, 26.0), &mut pctx);
        assert!(u2.ops.iter().any(|op| matches!(op, UpdateOp::Intent(AppIntent::Session(crate::SessionCommand::Ui(UiAction::Layer { action: LayerAction::SelectRow { id: 42, extend: true, toggle: true } }))))));

        let stale_mask = PanelPart::Action { key: mask_action_key(1, 42), action: UiAction::Layer { action: LayerAction::Select { id: 42, mask: true } } };
        let stale = panel.handle_pointer(&ev, Some(&stale_mask), Rect::new(0., 0., 28., 28.), &mut pctx);
        assert!(stale.consumed && stale.ops.is_empty());
        let stale_row = PanelPart::LayerRow { document: 1, id: 42,
            geometry: layer_ui_kit::components::layer_row::LayerRowHitGeometry { row: Rect::new(0., 0., 80., 40.), thumb: Rect::new(0., 0., 28., 28.), grip: None },
            swipe: LayerSwipePolicy::default(), right_swipe: None };
        let stale = panel.handle_pointer(&ev, Some(&stale_row), Rect::new(0., 0., 80., 40.), &mut pctx);
        assert!(stale.consumed && stale.ops.is_empty() && panel.row_drag.is_none());
    }
}
