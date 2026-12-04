use std::collections::HashMap;

use accesskit::{Action, Node, NodeId, Role};
use ctk::a11y::{ak_rect, labeled_button};
use layer_ui::{
    CommandId, LayerAction, LayerDropSurface, LayerFooterButton, LayerState, MessageId,
    NativeCaption, NumericControl, Panel, PanelScrollMeasurement, UiAction, UiSnapshot,
};
use ctk_scene::{ClipId, DrawCmd, Radii, Rect, ScrollId, TextAlign, TransformId};
use ctk::{
    DEFAULT_DOUBLE_CLICK_DIST, DEFAULT_DOUBLE_CLICK_NS, DEFAULT_DRAG_SLOP, Effect, EventResponse, GestureArbiter, GestureDecision, ImeCursorState, ImeEvent, InlineEditResult,
    InlineEditorGeometry, InlineEditorView, InlineTextEditor, KeyPress, PointerEvent, PointerPhase, ScrollBinding,
    Flex, Main, ScrollFlingAnim, ScrollView, SliderGroup, Span, VirtualList, in_scroll_hit_range,
    place,
};
use crate::SliderId;

use crate::a11y::{
    LAYER_DELETE_NODE_ID, LAYER_NAME_BASE, LAYER_NEW_NODE_ID, LAYER_ROW_BASE, LAYER_SELECTION_BASE,
    LAYER_VISIBILITY_BASE, LAYERS_LIST_NODE_ID,
};
use crate::hit::HitTarget;
use crate::inventory::ElementKind;
use crate::host::DirectGestureBinding;
use crate::panel_ctx::{PanelContentContext, paint_compact_opacity_slider, scroll_keys};
use crate::panels::{
    AppMsg, AppSliderGroup, PanelDeps, PanelEventCtx, PanelHostEvent, PanelMeasureContext,
    PanelView, cancel_slider_group, handle_scroll_view_pointer, handle_slider_group_pointer,
    scroll_direct_gesture, slider_direct_gesture,
};
use crate::property_nodes::PropertyTarget;

pub const LAYER_THUMB_TEXTURE_BASE: u64 = 30_000;
pub const LAYER_THUMB_POOL_CAPACITY: usize = 96;

const SWIPE_REVEAL_WIDTH: f32 = 144.0;
const SWIPE_RIGHT_THRESHOLD: f32 = 56.0;

struct LayerRowDrag {
    id: u64,
    row_rect: Rect,
    transform_id: Option<TransformId>,
    scroll_binding: Option<(ScrollId, Option<TransformId>, f32, f32)>,
    can_swipe_left: bool,
    right_swipe: Option<LayerAction>,
    arbiter: GestureArbiter,
    drop_target: Option<(u64, f32)>,
}

pub struct LayersPanel {
    sliders: AppSliderGroup,
    scroll: ScrollView<AppMsg>,
    row_drag: Option<LayerRowDrag>,
    swipe_offsets: HashMap<u64, f32>,
    thumbnails: HashMap<(u64, bool), (u64, u64)>,
    inline_rename: Option<(u64, InlineTextEditor)>,
    optimistic_rename_layer: Option<u64>,
    last_layer_click: Option<(u64, u64, [f32; 2])>,
    revision: u64,
}

impl LayersPanel {
    pub fn new() -> Self {
        Self {
            sliders: SliderGroup::with_filter(|id| matches!(id, SliderId::LayerOpacity(_))),
            scroll: ScrollView::new(scroll_keys::LAYERS),
            row_drag: None,
            swipe_offsets: HashMap::new(),
            thumbnails: HashMap::new(),
            inline_rename: None,
            optimistic_rename_layer: None,
            last_layer_click: None,
            revision: 0,
        }
    }

    fn finish_rename(&mut self, id: u64, name: Option<&str>) -> EventResponse<AppMsg> {
        self.inline_rename = None;
        self.optimistic_rename_layer = None;
        self.revision = self.revision.wrapping_add(1);
        let action = match name.map(str::trim).filter(|s| !s.is_empty()) {
            Some(trimmed) => UiAction::Layer { action: LayerAction::Rename { id, name: trimmed.to_owned() } },
            None => UiAction::Layer { action: LayerAction::CancelRename },
        };
        EventResponse::action(AppMsg::Ui(action)).with_ime_a11y()
    }

    fn drop_hint(&self) -> Option<(u64, f32)> {
        self.row_drag.as_ref().and_then(|d| {
            (d.arbiter.decision == GestureDecision::Drag).then_some(d.drop_target).flatten()
        })
    }
}

impl PanelView for LayersPanel {
    fn panel(&self) -> Panel {
        Panel::Layers
    }

    fn deps(&self) -> PanelDeps {
        PanelDeps::DOCUMENT_LAYERS
    }

    fn scroll_view(&self) -> Option<&ScrollView<AppMsg>> {
        Some(&self.scroll)
    }

    fn scroll_view_mut(&mut self) -> Option<&mut ScrollView<AppMsg>> {
        Some(&mut self.scroll)
    }

    fn slider_group(&self) -> Option<&AppSliderGroup> {
        Some(&self.sliders)
    }

    fn slider_group_mut(&mut self) -> Option<&mut AppSliderGroup> {
        Some(&mut self.sliders)
    }

    fn extra_state_revision(&self) -> u64 {
        self.revision
    }

    fn has_extra_interaction(&self) -> bool {
        self.row_drag.is_some()
    }

    fn inline_rename_editor(&self) -> Option<(u64, &InlineTextEditor)> {
        self.inline_rename.as_ref().map(|(id, editor)| (*id, editor))
    }

    fn ime_state(&mut self) -> ImeCursorState {
        self.inline_rename.as_mut().map_or_else(ImeCursorState::default, |(_, editor)| editor.ime_state())
    }

    fn handle_host_event(&mut self, event: PanelHostEvent<'_>) -> EventResponse<AppMsg> {
        match event {
            PanelHostEvent::SetThumbnail { layer_id, mask, revision, texture_id } => {
                if self.thumbnails.insert((layer_id, mask), (revision, texture_id)) != Some((revision, texture_id)) {
                    self.revision = self.revision.wrapping_add(1);
                    return EventResponse::default().with_rebuild();
                }
                EventResponse::default()
            }
            PanelHostEvent::SetInlineRenameText(text) => {
                if let Some((_, editor)) = self.inline_rename.as_mut() {
                    editor.set_text_and_select_end(text);
                    self.revision = self.revision.wrapping_add(1);
                }
                EventResponse::default()
            }
            PanelHostEvent::SetInlineRenameRect { rect, scale } => {
                if let Some((_, editor)) = self.inline_rename.as_mut() {
                    editor.set_box_rect(rect, scale);
                }
                EventResponse::default()
            }
            PanelHostEvent::CommitInlineRename => {
                if let Some((id, editor)) = self.inline_rename.take() {
                    let text = editor.committed_text().to_owned();
                    let mut resp = self.finish_rename(id, Some(text.as_str()));
                    resp.consumed = false;
                    resp
                } else {
                    EventResponse::default()
                }
            }
            _ => EventResponse::default(),
        }
    }

    fn on_scroll_built(&mut self, binding: ScrollBinding) {
        self.scroll.on_binding(binding);
        if let Some(drag) = self.row_drag.as_mut() {
            if let Some((scroll_id, stx, max_y, _)) = drag.scroll_binding.as_mut() {
                *scroll_id = binding.scroll_id;
                *stx = Some(binding.transform_id);
                *max_y = binding.max_scroll_y;
            }
        }
    }

    fn active_direct_gesture(&self) -> Option<DirectGestureBinding> {
        if let Some(binding) = slider_direct_gesture(&self.sliders) {
            return Some(binding);
        }
        if let Some(drag) = &self.row_drag {
            return match drag.arbiter.decision {
                GestureDecision::VerticalScroll => {
                    let (_, Some(tx), max_y, start_y) = drag.scroll_binding? else {
                        return None;
                    };
                    Some(DirectGestureBinding::Scroll {
                        key: scroll_keys::LAYERS,
                        transform_id: tx,
                        origin_y: drag.arbiter.origin[1],
                        start_offset_y: start_y,
                        max_scroll_y: max_y,
                        slop_cleared: true,
                    })
                }
                GestureDecision::HorizontalSwipe => {
                    let tx = drag.transform_id?;
                    let min_x = if drag.can_swipe_left { -SWIPE_REVEAL_WIDTH } else { 0.0 };
                    let max_x = if drag.right_swipe.is_some() { SWIPE_RIGHT_THRESHOLD + 24.0 } else { 0.0 };
                    Some(DirectGestureBinding::Translate {
                        transforms: vec![tx],
                        origin: drag.arbiter.origin,
                        base_offset: [0.0, 0.0],
                        axis_mask: [1.0, 0.0],
                        clamp_min: [min_x, 0.0],
                        clamp_max: [max_x, 0.0],
                    })
                }
                GestureDecision::Undecided | GestureDecision::Drag => None,
            };
        }
        scroll_direct_gesture(&self.scroll)
    }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let fixed = ctx.theme.layer_header_height + ctx.theme.layer_footer_height + 16.0;
        let stride = ctx.theme.layer_row_stride();
        (
            fixed + ctx.snapshot.document.layers.len() as f32 * stride,
            Some(PanelScrollMeasurement { fixed_height: fixed, unit_height: stride }),
        )
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        let drop_hint = self.drop_hint();
        let rename_geom = self.inline_rename.as_ref().map(|(id, e)| (*id, e.paint_geometry()));
        let state = LayersPaintState {
            thumbnails: &self.thumbnails,
            swipe_offsets: &self.swipe_offsets,
            drop_hint,
            inline_rename: rename_geom.as_ref().map(|(id, g)| (*id, g)),
        };
        paint_layers_panel(ctx, body, &state);
    }

    fn handle_pointer(
        &mut self,
        event: &PointerEvent,
        hit: Option<&HitTarget>,
        ctx: &mut PanelEventCtx<'_>,
    ) -> EventResponse<AppMsg> {
        if let Some(resp) = handle_slider_group_pointer(&mut self.sliders, event, hit, ctx) {
            return resp;
        }
        match event.phase {
            PointerPhase::Down => match hit {
                Some(HitTarget::LayerRenameInput { .. }) => EventResponse::consumed().with_rebuild(),
                Some(HitTarget::LayerRow { id, transform_id, row_rect, can_swipe_left, right_swipe }) => {
                    let is_double = self.last_layer_click.is_some_and(|(lid, prev_ns, prev_pos)| {
                        lid == *id
                            && event.now_ns.saturating_sub(prev_ns) <= DEFAULT_DOUBLE_CLICK_NS
                            && (event.pos[0] - prev_pos[0]).hypot(event.pos[1] - prev_pos[1]) <= DEFAULT_DOUBLE_CLICK_DIST
                    });
                    if is_double {
                        self.last_layer_click = None;
                        let initial = ctx
                            .snapshot
                            .and_then(|s| s.document.layers.iter().find(|l| l.id == *id))
                            .map_or("", |l| l.label.as_str());
                        self.inline_rename = Some((*id, InlineTextEditor::new(initial, 12.0, ctx.scale)));
                        self.optimistic_rename_layer = Some(*id);
                        self.revision = self.revision.wrapping_add(1);
                        return EventResponse::action(AppMsg::Ui(UiAction::Layer {
                            action: LayerAction::BeginRename { id: *id },
                        }))
                        .with_ime_a11y();
                    }
                    self.last_layer_click = Some((*id, event.now_ns, event.pos));
                    let prev_swipes = self.swipe_offsets.len();
                    self.swipe_offsets.retain(|k, _| *k == *id);
                    if self.swipe_offsets.len() != prev_swipes {
                        self.revision = self.revision.wrapping_add(1);
                    }
                    let scroll_binding = ctx
                        .hits
                        .hit_test_scroll(event.pos)
                        .filter(|(_, key, ..)| *key == scroll_keys::LAYERS)
                        .map(|(_, _, scroll_id, stx, max_y, _)| (scroll_id, Some(stx), max_y, self.scroll.offset_y()));
                    self.row_drag = Some(LayerRowDrag {
                        id: *id,
                        row_rect: *row_rect,
                        transform_id: Some(*transform_id),
                        scroll_binding,
                        can_swipe_left: *can_swipe_left,
                        right_swipe: right_swipe.clone(),
                        arbiter: GestureArbiter::new(event.pos, event.now_ns, DEFAULT_DRAG_SLOP),
                        drop_target: None,
                    });
                    EventResponse::consumed().with_capture().with_effect(Effect::CancelFling(scroll_keys::LAYERS))
                }
                _ => handle_scroll_view_pointer(&mut self.scroll, event, hit, ctx),
            },
            PointerPhase::Move => {
                if let Some(drag) = self.row_drag.as_mut() {
                    let mut resp = EventResponse::consumed();
                    let dx = event.pos[0] - drag.arbiter.origin[0];
                    let dy = event.pos[1] - drag.arbiter.origin[1];
                    let can_scroll = drag.scroll_binding.is_some_and(|(_, _, max_y, _)| max_y > 0.5);
                    let on_thumb = drag.arbiter.origin[0] <= drag.row_rect.x + 44.0;
                    match drag.arbiter.arbitrate(event.pos, event.source, drag.can_swipe_left, drag.right_swipe.is_some(), can_scroll, on_thumb) {
                        GestureDecision::Undecided => {}
                        GestureDecision::HorizontalSwipe => {
                            let clamped = if dx < 0.0 && drag.can_swipe_left {
                                dx.clamp(-SWIPE_REVEAL_WIDTH, 0.0)
                            } else if dx > 0.0 && drag.right_swipe.is_some() {
                                dx.clamp(0.0, SWIPE_RIGHT_THRESHOLD + 24.0)
                            } else {
                                0.0
                            };
                            self.swipe_offsets.insert(drag.id, clamped);
                            self.revision = self.revision.wrapping_add(1);
                            resp.effects.extend(drag.transform_id.map(|tx| Effect::OverrideTransform(tx, [clamped, 0.0])));
                            resp.needs_rebuild = true;
                        }
                        GestureDecision::VerticalScroll => {
                            drag.arbiter.update_velocity(event.pos, event.now_ns);
                            if let Some((_, scroll_tx, max_y, start_y)) = drag.scroll_binding {
                                let next_offset = (start_y - dy).clamp(0.0, max_y.max(0.0));
                                let need_rebuild = self.scroll.sync_offset(next_offset, Some(max_y));
                                resp.effects.push(Effect::ScrollTo(scroll_keys::LAYERS, next_offset));
                                resp.effects.extend(scroll_tx.map(|tx| Effect::OverrideTransform(tx, [0.0, -next_offset])));
                                resp.needs_rebuild |= need_rebuild;
                            }
                        }
                        GestureDecision::Drag => {
                            if let Some((target_id, target_rect)) =
                                ctx.hits.hit_test_layer_row_scrolled(event.pos, ctx.scroll_offsets)
                            {
                                if target_id != drag.id {
                                    let frac = ((event.pos[1] - target_rect.y) / target_rect.height.max(1.0)).clamp(0.0, 1.0);
                                    drag.drop_target = Some((target_id, frac));
                                    self.revision = self.revision.wrapping_add(1);
                                    resp.needs_rebuild = true;
                                }
                            }
                        }
                    }
                    return resp;
                }
                handle_scroll_view_pointer(&mut self.scroll, event, hit, ctx)
            }
            PointerPhase::Up => {
                if let Some(drag) = self.row_drag.take() {
                    let scroll_clear = match (drag.arbiter.decision, drag.scroll_binding) {
                        (GestureDecision::VerticalScroll, Some((_, Some(tx), _, _))) => Some(tx),
                        _ => drag.transform_id,
                    };
                    let mut resp = EventResponse::consumed()
                        .with_release()
                        .with_clear_override_opt(scroll_clear);
                    match drag.arbiter.decision {
                        GestureDecision::Undecided => {
                            resp.messages.push(AppMsg::Ui(UiAction::Layer {
                                action: LayerAction::Select { id: drag.id, mask: false },
                            }));
                            resp.needs_rebuild = true;
                        }
                        GestureDecision::HorizontalSwipe => {
                            let dx = event.pos[0] - drag.arbiter.origin[0];
                            if dx <= -(SWIPE_REVEAL_WIDTH * 0.35) {
                                self.swipe_offsets.insert(drag.id, -SWIPE_REVEAL_WIDTH);
                            } else if dx >= SWIPE_RIGHT_THRESHOLD {
                                self.swipe_offsets.remove(&drag.id);
                                if let Some(action) = drag.right_swipe {
                                    resp.messages.push(AppMsg::Ui(UiAction::Layer { action }));
                                }
                            } else {
                                self.swipe_offsets.remove(&drag.id);
                            }
                            self.revision = self.revision.wrapping_add(1);
                            resp.needs_rebuild = true;
                        }
                        GestureDecision::VerticalScroll => {
                            if let Some((scroll_id, Some(tx), max_scroll_y, _)) = drag.scroll_binding {
                                let vy = drag.arbiter.velocity[1];
                                if vy.abs() >= 30.0 && max_scroll_y > 0.0 {
                                    resp.effects.push(Effect::StartFling(ScrollFlingAnim {
                                        key: scroll_keys::LAYERS,
                                        scroll_id,
                                        transform: tx,
                                        offset_y: self.scroll.offset_y(),
                                        velocity_y: vy.clamp(-4000.0, 4000.0),
                                        max_scroll_y,
                                        last_ns: event.now_ns,
                                    }));
                                }
                            }
                            self.revision = self.revision.wrapping_add(1);
                            resp.needs_rebuild = true;
                        }
                        GestureDecision::Drag => {
                            if let Some((target, fraction)) = drag.drop_target {
                                resp.messages.push(AppMsg::Ui(UiAction::Layer {
                                    action: LayerAction::Drop {
                                        id: drag.id,
                                        target,
                                        fraction,
                                        surface: LayerDropSurface::Row,
                                    },
                                }));
                            }
                            self.revision = self.revision.wrapping_add(1);
                            resp.needs_rebuild = true;
                        }
                    }
                    return resp;
                }
                handle_scroll_view_pointer(&mut self.scroll, event, hit, ctx)
            }
            PointerPhase::Cancel | PointerPhase::Leave => self.cancel_interaction(ctx),
        }
    }

    fn handle_key(&mut self, key: &KeyPress, _ctx: &mut PanelEventCtx<'_>) -> EventResponse<AppMsg> {
        let Some((id, editor)) = self.inline_rename.as_mut() else { return EventResponse::default(); };
        let id = *id;
        let result = editor.handle_key(key);
        self.revision = self.revision.wrapping_add(1);
        match result {
            InlineEditResult::Continue => EventResponse::consumed().with_rebuild().with_ime_a11y(),
            InlineEditResult::Commit(name) => self.finish_rename(id, Some(name.as_str())),
            InlineEditResult::Cancel => self.finish_rename(id, None),
        }
    }

    fn handle_ime(&mut self, ime: &ImeEvent, _ctx: &mut PanelEventCtx<'_>) -> EventResponse<AppMsg> {
        let Some((_, editor)) = self.inline_rename.as_mut() else { return EventResponse::default(); };
        editor.apply_ime(ime);
        self.revision = self.revision.wrapping_add(1);
        EventResponse::consumed().with_rebuild().with_ime_a11y()
    }

    fn cancel_interaction(&mut self, _ctx: &mut PanelEventCtx<'_>) -> EventResponse<AppMsg> {
        let mut resp = cancel_slider_group(&mut self.sliders);
        resp.merge(self.scroll.cancel_drag());
        if let Some(drag) = self.row_drag.take() {
            self.swipe_offsets.remove(&drag.id);
            self.revision = self.revision.wrapping_add(1);
            let clear_tx = drag.scroll_binding.and_then(|(_, stx, _, _)| stx).or(drag.transform_id);
            resp.merge(EventResponse::consumed().with_rebuild().with_release().with_clear_override_opt(clear_tx));
        }
        resp
    }

    fn reconcile(&mut self, snapshot: &UiSnapshot, scale: f32) -> bool {
        let mut changed = self.sliders.reconcile(snapshot.acked_action_seq);
        match snapshot.document.layer_tools.rename_layer {
            Some(id) => {
                if self.optimistic_rename_layer == Some(id) {
                    self.optimistic_rename_layer = None;
                }
                if self.inline_rename.as_ref().map(|(rid, _)| *rid) != Some(id) {
                    let initial = snapshot.document.layers.iter().find(|l| l.id == id).map_or("", |l| l.label.as_str());
                    self.inline_rename = Some((id, InlineTextEditor::new(initial, 12.0, scale)));
                    self.revision = self.revision.wrapping_add(1);
                    changed = true;
                }
            }
            None => {
                if self.optimistic_rename_layer.is_none() && self.inline_rename.is_some() {
                    self.inline_rename = None;
                    self.revision = self.revision.wrapping_add(1);
                    changed = true;
                }
            }
        }
        changed
    }
}

struct LayersPaintState<'a> {
    thumbnails: &'a HashMap<(u64, bool), (u64, u64)>,
    swipe_offsets: &'a HashMap<u64, f32>,
    drop_hint: Option<(u64, f32)>,
    inline_rename: Option<(u64, &'a InlineEditorGeometry)>,
}

#[derive(Default)]
struct LayersA11y {
    list: Option<Rect>,
    rows: Vec<(usize, RowHits)>,
    new: Option<Rect>,
    delete: Option<Rect>,
}

struct RowHits {
    body: Rect,
    row: Rect,
    visibility: Option<Rect>,
    selection: Option<Rect>,
}

fn paint_layers_panel(ctx: &mut PanelContentContext<'_>, body: Rect, state: &LayersPaintState<'_>) {
    let mut hits = LayersA11y::default();
    if body.width >= 32.0 && body.height >= 48.0 {
        paint_layers_content(ctx, body, state, &mut hits);
    }
    declare_layers(ctx, hits);
}

fn declare_layers(ctx: &mut PanelContentContext<'_>, hits: LayersA11y) {
    if !ctx.declares_a11y() {
        return;
    }
    let snapshot = ctx.snapshot;
    let loc = &*snapshot.settings.localization;
    let mut list = Node::new(Role::List);
    list.set_author_id("layer-list");
    list.set_label(loc.text(MessageId::WORKSPACE_PANEL_LAYERS).as_ref());
    if let Some(r) = hits.list {
        list.set_bounds(ak_rect(r));
    }
    ctx.declare(None, LAYERS_LIST_NODE_ID, || list);
    for (idx, layer) in snapshot.document.layers.iter().take(512).enumerate() {
        let rid = NodeId(LAYER_ROW_BASE + idx as u64);
        let mut row = Node::new(Role::ListItem);
        row.set_author_id(format!("layer-row-{}", layer.id));
        row.set_label(NativeCaption::LayerRow { title: layer.label.clone() }.message(loc));
        row.add_action(Action::Click);
        row.add_action(Action::ScrollIntoView);
        row.add_action(Action::Focus);
        let row_hits = hits.rows.iter().find(|(i, _)| *i == idx).map(|(_, h)| h);
        if let Some(h) = row_hits {
            row.set_bounds(ak_rect(h.row));
        }
        ctx.declare(Some(LAYERS_LIST_NODE_ID), rid, || row);
        if let Some(h) = row_hits {
            if let Some(r) = h.visibility {
                let label = loc.text(MessageId::RESOURCES_LAYER_MENU_VISIBILITY);
                let vis = labeled_button(format!("layer-{}-visibility", layer.id), label.as_ref(), r);
                ctx.declare(Some(rid), NodeId(LAYER_VISIBILITY_BASE + idx as u64), || vis);
            }
            if let Some(r) = h.selection {
                let selected = loc.text(MessageId::NATIVE_SEARCH_SELECTED);
                let mut sel = labeled_button(format!("layer-{}-selection", layer.id), selected.as_ref(), r);
                if layer.selected {
                    sel.set_state_description(selected.as_ref());
                }
                ctx.declare(Some(rid), NodeId(LAYER_SELECTION_BASE + idx as u64), || sel);
            }
            let name = labeled_button(format!("layer-{}-name", layer.id), layer.label.as_str(), h.body);
            ctx.declare(Some(rid), NodeId(LAYER_NAME_BASE + idx as u64), || name);
        }
    }
    if let Some(r) = hits.new {
        ctx.declare(None, LAYER_NEW_NODE_ID, || labeled_button("layer-new", loc.text(MessageId::COMMAND_ADD_LAYER).as_ref(), r));
    }
    if let Some(r) = hits.delete {
        let label = loc.text(MessageId::RESOURCES_LAYER_MENU_DELETE_SELECTED_LAYERS);
        ctx.declare(None, LAYER_DELETE_NODE_ID, || labeled_button("layer-delete", label.as_ref(), r));
    }
}

fn paint_layers_content(ctx: &mut PanelContentContext<'_>, body: Rect, state: &LayersPaintState<'_>, hits: &mut LayersA11y) {
    let theme = *ctx.theme;
    let pad = theme.spacing.pad_compact;
    let header_r = place(body, Span::inset(pad, 20.0), Span::start(pad, theme.layer_header_height));
    paint_layers_header(ctx, header_r);

    let show_footer = body.height >= theme.layer_header_height + theme.layer_footer_height + 52.0;
    let footer_h = if show_footer { theme.layer_footer_height + pad } else { 0.0 };
    let list_y = header_r.max_y() + theme.spacing.sm;
    let list_vp = Rect::new(header_r.x, list_y, header_r.width, (body.max_y() - list_y - footer_h - pad).max(24.0));

    let layers = &ctx.snapshot.document.layers;
    let list = VirtualList::new(layers.len(), theme.layer_row_stride(), theme.layer_row_height);
    let (scroll_id, scroll_tx, scroll_clip, scroll_y) =
        ctx.begin_vertical_scroll(scroll_keys::LAYERS, list_vp, list.height());
    hits.list = ctx.interactive.then_some(list_vp);
    let rows = list.rows(-scroll_y, list_vp.height);

    paint_layer_connections(ctx, list_vp, rows.start, rows.end, scroll_tx, scroll_clip);

    for idx in rows {
        let layer = &layers[idx];
        let indent = (layer.depth as f32 * theme.layer_indent_step).min(theme.layer_indent_max);
        let row_r = place(list.row(list_vp.width, idx).translate(list_vp.x, list_vp.y), Span::Fill { before: indent, after: 0.0, min: 32.0 }, Span::FILL);
        let swipe_dx = state.swipe_offsets.get(&layer.id).copied().unwrap_or(0.0);
        let row_offset = if swipe_dx.abs() > 0.1 { [swipe_dx, 0.0] } else { [0.0, 0.0] };
        let row_tx = ctx.alloc_transform(PropertyTarget::LayerRow(layer.id), Some(scroll_tx), row_offset, [1.0, 1.0]);
        ctx.layer_row_transforms.insert(layer.id, row_tx);

        if swipe_dx < -4.0 && !layer.swipe_actions.is_empty() {
            let action_count = layer.swipe_actions.len().min(3);
            let btn_w = theme.layer_swipe_action_width;
            let tray_x = row_r.max_x() - action_count as f32 * btn_w;
            for (ai, swipe_act) in layer.swipe_actions.iter().take(action_count).enumerate() {
                let ar = Rect::new(tray_x + ai as f32 * btn_w + theme.spacing.xs, row_r.y + theme.spacing.xs, btn_w - theme.spacing.sm, row_r.height - theme.spacing.sm);
                let destructive = swipe_act.id == "delete";
                let fill = if destructive { [0.82, 0.22, 0.22, 0.92] } else { ctx.colors.control_fill.0 };
                let fg = if destructive { ctx.colors.accent_fg.0 } else { ctx.colors.text.0 };
                ctx.quad(ar, theme.radius.control, fill, scroll_tx, scroll_clip);
                let tr = place(ar, Span::Fill { before: theme.spacing.xs, after: theme.spacing.sm - theme.spacing.xs, min: 8.0 }, Span::Center { size: theme.typography.sm.line_height });
                ctx.text(swipe_act.label.as_ref(), tr, theme.typography.xs.size, fg, theme.typography.body.weight, TextAlign::Center, Some(1), scroll_tx, scroll_clip);
                if swipe_act.enabled {
                    ctx.push_scrolled_action_hit(ar, list_vp, scroll_id, scroll_y, UiAction::Layer { action: swipe_act.action.clone() });
                }
            }
        }

        let row_hits = paint_layer_row(
            ctx,
            state,
            layer,
            LayerRowLayout {
                row_r,
                list_vp,
                row_tx,
                scroll_clip,
                scroll_id,
                scroll_y,
                swipe_dx,
            },
        );
        hits.rows.extend(row_hits.map(|h| (idx, h)));

        if let Some((drop_target, fraction)) = state.drop_hint {
            if drop_target == layer.id {
                let line_y = if fraction < 0.5 { row_r.y - theme.spacing.xs } else { row_r.max_y() + 1.0 };
                ctx.quad(Rect::new(row_r.x, line_y, row_r.width, 3.0), theme.grip_dot_radius, ctx.colors.accent.0, scroll_tx, scroll_clip);
            }
        }
    }

    if show_footer {
        ctx.active_scroll_y = 0.0;
        ctx.visible_clip = body;
        let footer_r = Rect::new(header_r.x, body.max_y() - theme.layer_footer_height - pad, header_r.width, theme.layer_footer_height);
        paint_layers_footer(ctx, footer_r, hits);
    }
}

fn paint_layers_header(ctx: &mut PanelContentContext<'_>, rect: Rect) {
    let theme = *ctx.theme;
    let tools = &ctx.snapshot.document.layer_tools;
    let editing = tools.editing_layer.as_ref();
    let controls = tools.controls;

    let row1_h = theme.layer_header_row1_height;
    let blend_w = ((rect.width - theme.spacing.md) * 0.5).clamp(theme.layer_blend_min_width, theme.layer_blend_max_width);
    let blend_r = place(rect, Span::start(0.0, blend_w), Span::start(1.0, row1_h - 2.0));
    let slider_x = blend_r.max_x() + theme.spacing.md;
    let slider_r = Rect::new(slider_x, blend_r.y, (rect.max_x() - slider_x).max(36.0), blend_r.height);
    ctx.bordered_quad(blend_r, theme.radius.control, ctx.colors.control_fill.0, ctx.colors.border.0, theme.border.standard, ctx.tx, ctx.clip);
    let blend_label = editing.map_or("Normal", |l| l.blend_label.as_str());
    let blend_text_r = place(blend_r, Span::Fill { before: theme.spacing.lg, after: 26.0 - theme.spacing.lg, min: 12.0 }, Span::Center { size: theme.typography.body.line_height });
    ctx.record(ElementKind::MenuButton, blend_r, Some(blend_label));
    ctx.record(ElementKind::TextRun, blend_text_r, Some(blend_label));
    let blend_col = if controls.blend { ctx.colors.text.0 } else { ctx.colors.secondary_text.0 };
    ctx.label(blend_label, blend_text_r, theme.typography.body.size, blend_col, ctx.tx, ctx.clip);
    let arrow_r = place(blend_r, Span::End { inset: 18.0 - theme.icon.chevron, size: theme.icon.chevron }, Span::Center { size: theme.icon.chevron });
    let arrow_tint = if controls.blend { ctx.colors.secondary_text.0 } else { ctx.colors.secondary_text.with_alpha(0.4).to_array() };
    ctx.record(ElementKind::Icon, arrow_r, Some("layer-chevron-down-symbolic"));
    ctx.icon(arrow_r, "layer-chevron-down-symbolic", arrow_tint, ctx.tx, ctx.clip);

    let (layer_id, opacity) = editing.map_or((0, 1.0), |l| (l.id, l.opacity));
    paint_compact_opacity_slider(ctx, SliderId::LayerOpacity(layer_id), &NumericControl::layer_opacity(), opacity, slider_r, controls.opacity && editing.is_some());

    let row2_y = rect.y + row1_h + 3.0;
    let btn_sz = (rect.max_y() - row2_y).clamp(theme.layer_toggle_min_size, theme.layer_toggle_max_size);
    let toggles = [
        ("alpha-lock", "layer-alpha-lock-symbolic", editing.is_some_and(|l| l.alpha_locked), controls.alpha_lock && editing.is_some(), editing.map(|l| LayerAction::AlphaLock { id: l.id, value: !l.alpha_locked })),
        ("lock", "layer-lock-symbolic", editing.is_some_and(|l| l.locked), controls.edit_lock && editing.is_some(), editing.map(|l| LayerAction::Lock { id: l.id, value: !l.locked })),
        ("clip", tools.attachment.icon, tools.attachment.checked, tools.attachment.action.is_some(), tools.attachment.action.clone()),
        ("reference", "layer-reference-symbolic", tools.references_selected, tools.can_reference, Some(LayerAction::ReferenceSelection)),
    ];
    let row2 = toggles.iter().fold(Flex::row().gap(theme.spacing.xs).overflow(0.5), |f, _| f.slot(Main::Fixed(btn_sz), Span::FILL));
    let isz = theme.icon.md.min(btn_sz - theme.spacing.md).max(theme.icon.xs);
    for (idx, r) in row2.place(Rect::new(rect.x, row2_y, rect.width, btn_sz)) {
        let (tag, icon_name, active, enabled, action) = toggles[idx].clone();
        ctx.selectable_quad(r, theme.radius.md, active, theme.border.standard, ctx.tx, ctx.clip);
        let icon_r = place(r, Span::Center { size: isz }, Span::Center { size: isz });
        let tint = if active { ctx.colors.accent.0 } else if enabled { ctx.colors.text.0 } else { ctx.colors.secondary_text.with_alpha(0.4).to_array() };
        ctx.record(ElementKind::Toggle, r, Some(tag));
        ctx.record(ElementKind::Icon, icon_r, Some(icon_name));
        ctx.icon(icon_r, icon_name, tint, ctx.tx, ctx.clip);
        if enabled {
            if let Some(layer_action) = action {
                ctx.push_action_hit(r, UiAction::Layer { action: layer_action });
            }
        }
    }
}

fn paint_layer_connections(
    ctx: &mut PanelContentContext<'_>,
    list_vp: Rect,
    start: usize,
    end: usize,
    scroll_tx: TransformId,
    scroll_clip: ClipId,
) {
    let connections = &ctx.snapshot.document.layer_tools.connections;
    if connections.is_empty() || start >= end {
        return;
    }
    let theme = *ctx.theme;
    let row_stride = theme.layer_row_stride();
    let visible = &ctx.snapshot.document.layers[start..end];
    let find_visible = |id: u64| visible.iter().position(|l| l.id == id).map(|off| start + off);
    let line_color = ctx.colors.accent.with_alpha(0.55).to_array();
    for conn in connections {
        let (a, b) = match (find_visible(conn.from), find_visible(conn.to)) {
            (Some(a), Some(b)) => (a.min(b), a.max(b)),
            (Some(a), None) => (a, end.saturating_sub(1)),
            (None, Some(b)) => (start, b),
            (None, None) => continue,
        };
        let y0 = list_vp.y + a as f32 * row_stride + theme.layer_row_height * 0.5;
        let y1 = list_vp.y + b as f32 * row_stride + theme.layer_row_height * 0.5;
        let x = list_vp.x + conn.depth as f32 * theme.spacing.xl + theme.spacing.sm;
        ctx.quad(Rect::new(x, y0, 2.0, (y1 - y0).max(2.0)), theme.radius.tiny, line_color, scroll_tx, scroll_clip);
    }
}

struct LayerRowLayout {
    row_r: Rect,
    list_vp: Rect,
    row_tx: TransformId,
    scroll_clip: ClipId,
    scroll_id: ScrollId,
    scroll_y: f32,
    swipe_dx: f32,
}

fn paint_layer_row(
    ctx: &mut PanelContentContext<'_>,
    state: &LayersPaintState<'_>,
    layer: &LayerState,
    layout: LayerRowLayout,
) -> Option<RowHits> {
    let LayerRowLayout {
        row_r,
        list_vp,
        row_tx,
        scroll_clip,
        scroll_id,
        scroll_y,
        swipe_dx,
    } = layout;
    let theme = *ctx.theme;
    let selected = layer.selected || layer.editing;
    let opacity_override = ctx.slider_overrides.iter().find_map(|(id, v)| (*id == SliderId::LayerOpacity(layer.id)).then_some(*v));
    let effective_opacity = opacity_override.unwrap_or(layer.opacity);

    let row_fill = if selected { ctx.colors.selection.0 } else { ctx.colors.control_fill.0 };
    let row_border = if layer.editing {
        ctx.colors.accent.0
    } else if layer.selected {
        ctx.colors.accent.with_alpha(0.55).to_array()
    } else {
        [0.0; 4]
    };
    ctx.record(ElementKind::ListRow, row_r, Some(layer.label.as_str()));
    ctx.bordered_quad(row_r, theme.radius.control, row_fill, row_border, if selected { theme.border.emphasis } else { 0.0 }, row_tx, scroll_clip);

    let btn_sz = theme.layer_action_btn_size;
    let thumb_sz = theme.layer_thumb_size;
    let depth = (layer.depth as f32 * theme.layer_depth_step).min(theme.layer_depth_max);
    let center = |size| Span::Center { size };
    let mut slots = Flex::row()
        .slot_after(theme.spacing.sm, Main::Fixed(btn_sz), center(btn_sz))
        .slot_after(theme.spacing.xs, Main::Fixed(btn_sz), center(btn_sz))
        .slot_after(theme.spacing.xs + depth, Main::Fixed(thumb_sz), center(thumb_sz));
    let mut trail = theme.spacing.sm;
    if layer.selection_layer {
        slots = slots.slot_after(trail, Main::Fixed(btn_sz), center(btn_sz));
        trail = theme.spacing.xs;
    }
    if layer.has_mask {
        slots = slots
            .slot_after(trail, Main::Fixed(theme.icon.sm), center(theme.icon.xl))
            .slot_after(theme.spacing.xs, Main::Fixed(theme.layer_mask_width), center(thumb_sz));
        trail = theme.spacing.sm;
    }
    if layer.paper.is_some() {
        slots = slots.slot_after(trail, Main::Fixed(theme.layer_paper_size), center(theme.layer_paper_size));
        trail = theme.spacing.sm;
    }
    slots = slots
        .slot_after(trail + theme.spacing.xs, Main::Fill { min: 16.0 }, Span::FILL)
        .slot_after(theme.spacing.sm, Main::Fixed(theme.icon.chevron), center(theme.icon.chevron));
    if layer.can_drop_below {
        slots = slots.slot_after(theme.spacing.sm, Main::Fixed(theme.icon.md), center(theme.icon.md));
    }
    let placed = slots.place(place(row_r, Span::Fill { before: 0.0, after: theme.spacing.sm, min: 0.0 }, Span::FILL));
    let mut rects = placed.into_iter().map(|(_, r)| r);
    let mut next = || rects.next().unwrap_or(Rect::ZERO);
    let (eye_r, sel_r, thumb_r) = (next(), next(), next());
    let load_r = layer.selection_layer.then(&mut next);
    let mask_rs = layer.has_mask.then(|| (next(), next()));
    let paper_r = layer.paper.is_some().then(&mut next);
    let (label_r, lock_r) = (next(), next());
    let grip_r = layer.can_drop_below.then(&mut next);
    let inset = |r: Rect, at: f32, size: f32| place(r, Span::start(at, size), Span::start(at, size));
    let visible_now = layer.visible && !layer.visibility_blocked;
    let eye_icon = if visible_now { "layer-eye-symbolic" } else { "layer-eye-hidden-symbolic" };
    let eye_icon_r = inset(eye_r, theme.spacing.sm, theme.icon.md);
    let eye_tint = if visible_now { ctx.colors.text.0 } else { ctx.colors.secondary_text.with_alpha(0.35).to_array() };
    ctx.record(ElementKind::Button, eye_r, Some("visibility"));
    ctx.record(ElementKind::Icon, eye_icon_r, Some(eye_icon));
    ctx.icon(eye_icon_r, eye_icon, eye_tint, row_tx, scroll_clip);

    let sel_icon_r = inset(sel_r, theme.spacing.sm, theme.icon.md);
    let sel_tint = if layer.drawing || layer.selected { ctx.colors.accent.0 } else { ctx.colors.secondary_text.0 };
    ctx.record(ElementKind::Button, sel_r, Some(layer.selection_icon));
    ctx.record(ElementKind::Icon, sel_icon_r, Some(layer.selection_icon));
    ctx.icon(sel_icon_r, layer.selection_icon, sel_tint, row_tx, scroll_clip);

    let thumb_border = if layer.content_selected { ctx.colors.accent.0 } else { ctx.colors.border.0 };
    let thumb_bw = if layer.content_selected { theme.border.emphasis } else { theme.border.standard };
    ctx.record(ElementKind::Button, thumb_r, None);
    ctx.bordered_quad(thumb_r, theme.radius.md, [0.82, 0.84, 0.88, 0.22], thumb_border, thumb_bw, row_tx, scroll_clip);

    if layer.has_thumbnail && !layer.adjustment_effect {
        ctx.record(ElementKind::CustomDrawing, thumb_r, None);
        if let Some(&(cached_rev, tex_id)) = state.thumbnails.get(&(layer.id, false)) {
            ctx.out.list.push(DrawCmd::Image {
                rect: thumb_r,
                texture_id: tex_id,
                uv: [0.0, 0.0, 1.0, 1.0],
                tint: [1.0; 4],
                radii: Radii::uniform(theme.radius.md),
                transform: row_tx,
                clip: Some(scroll_clip),
                effect: ctx.effect,
            });
            if cached_rev != layer.paint_revision {
                ctx.requested_thumbnails.push((layer.id, layer.paint_revision, false));
            }
        } else {
            ctx.requested_thumbnails.push((layer.id, layer.paint_revision, false));
        }
    } else if layer.group {
        let folder_icon = if layer.collapsed { "layer-folder-symbolic" } else { "layer-folder-open-symbolic" };
        let icon_r = inset(thumb_r, theme.spacing.md, theme.icon.xl);
        ctx.record(ElementKind::Icon, icon_r, Some(folder_icon));
        ctx.icon(icon_r, folder_icon, ctx.colors.text.0, row_tx, scroll_clip);
    } else if let Some(icon) = &layer.content_icon {
        let icon_name: &'static str = match icon.as_str() {
            "layer-curves-symbolic" => "layer-curves-symbolic",
            "layer-levels-symbolic" => "layer-levels-symbolic",
            "layer-path-symbolic" => "layer-path-symbolic",
            "layer-selection-brush-symbolic" => "layer-selection-brush-symbolic",
            _ => "layer-adjustments-symbolic",
        };
        let icon_r = inset(thumb_r, theme.spacing.md, theme.icon.xl);
        ctx.record(ElementKind::Icon, icon_r, Some(icon_name));
        ctx.icon(icon_r, icon_name, ctx.colors.text.0, row_tx, scroll_clip);
    }
    if layer.pass_through {
        let corner = Span::End { inset: 13.0 - theme.icon.chevron, size: theme.icon.chevron };
        let badge_r = place(thumb_r, corner, corner);
        ctx.record(ElementKind::Icon, badge_r, Some("layer-group-pass-through-symbolic"));
        ctx.icon(badge_r, "layer-group-pass-through-symbolic", ctx.colors.text.0, row_tx, scroll_clip);
    }

    if let Some(load_r) = load_r {
        let load_icon_r = inset(load_r, theme.spacing.sm, theme.icon.md);
        ctx.record(ElementKind::Button, load_r, Some("layer-selection-load-symbolic"));
        ctx.record(ElementKind::Icon, load_icon_r, Some("layer-selection-load-symbolic"));
        ctx.icon(load_icon_r, "layer-selection-load-symbolic", ctx.colors.text.0, row_tx, scroll_clip);
    }

    if let Some((link_r, mask_r)) = mask_rs {
        let link_icon = if layer.mask_linked { "layer-link-symbolic" } else { "layer-unlink-symbolic" };
        let link_icon_r = place(link_r, Span::start(theme.spacing.xs, theme.icon.xs), Span::start(theme.spacing.pad_compact, theme.icon.xs));
        ctx.record(ElementKind::Button, link_r, Some(link_icon));
        ctx.record(ElementKind::Icon, link_icon_r, Some(link_icon));
        ctx.icon(link_icon_r, link_icon, ctx.colors.secondary_text.0, row_tx, scroll_clip);

        let mask_border = if layer.mask_selected { ctx.colors.accent.0 } else { ctx.colors.border.0 };
        let mask_bw = if layer.mask_selected { theme.border.emphasis } else { theme.border.standard };
        ctx.record(ElementKind::Button, mask_r, None);
        ctx.record(ElementKind::CustomDrawing, mask_r, None);
        ctx.bordered_quad(mask_r, theme.radius.input, [0.92, 0.92, 0.92, 0.35], mask_border, mask_bw, row_tx, scroll_clip);
        if let Some(mask_id) = layer.mask_id {
            if let Some(&(cached_rev, tex_id)) = state.thumbnails.get(&(mask_id, true)) {
                ctx.out.list.push(DrawCmd::Image {
                    rect: mask_r,
                    texture_id: tex_id,
                    uv: [0.0, 0.0, 1.0, 1.0],
                    tint: [1.0, 1.0, 1.0, if layer.mask_enabled { 1.0 } else { 0.4 }],
                    radii: Radii::uniform(theme.radius.input),
                    transform: row_tx,
                    clip: Some(scroll_clip),
                    effect: ctx.effect,
                });
                if cached_rev != layer.mask_revision {
                    ctx.requested_thumbnails.push((mask_id, layer.mask_revision, true));
                }
            } else {
                ctx.requested_thumbnails.push((mask_id, layer.mask_revision, true));
            }
        }
        ctx.push_scrolled_action_hit(mask_r.translate(swipe_dx, 0.0), list_vp, scroll_id, scroll_y, UiAction::Layer { action: LayerAction::Select { id: layer.id, mask: true } });
    }

    if let Some(paper_r) = paper_r {
        ctx.record(ElementKind::Button, paper_r, Some("paper-texture"));
        ctx.bordered_quad(paper_r, theme.radius.md, [0.88, 0.87, 0.84, 0.42], ctx.colors.border.0, theme.border.standard, row_tx, scroll_clip);
    }

    if let Some(grip_r) = grip_r {
        ctx.record(ElementKind::Icon, grip_r, Some("layer-grip-symbolic"));
        ctx.icon(grip_r, "layer-grip-symbolic", ctx.colors.secondary_text.with_alpha(0.65).to_array(), row_tx, scroll_clip);
    }

    if layer.locked || layer.alpha_locked {
        let lock_icon = if layer.locked { "layer-lock-symbolic" } else { "layer-alpha-lock-symbolic" };
        ctx.record(ElementKind::Icon, lock_r, Some(lock_icon));
        ctx.icon(lock_r, lock_icon, ctx.colors.secondary_text.0, row_tx, scroll_clip);
    }
    let (label_x, label_w) = (label_r.x, label_r.width);
    let active_rename = state.inline_rename.and_then(|(rid, geom)| (rid == layer.id).then_some(geom));
    let subtitle = if active_rename.is_some() {
        None
    } else if opacity_override.is_some() {
        Some(format!("{}%", (effective_opacity * 100.0).round() as i32))
    } else if !layer.description.is_empty() {
        Some(layer.description.clone())
    } else {
        None
    };

    if let Some(geom) = active_rename {
        let box_h = theme.layer_rename_box_height.min(row_r.height - theme.spacing.md).max(16.0);
        let box_r = Rect::new(label_x, row_r.y + (row_r.height - box_h) * 0.5, label_w, box_h);
        let screen_box = Rect::new(box_r.x + swipe_dx, box_r.y - scroll_y, box_r.width, box_r.height);
        *ctx.inline_rename_rect = Some(screen_box);
        ctx.record(ElementKind::TextRun, box_r, Some(geom.display_text.as_str()));
        ctx.paint_widget(&mut InlineEditorView { geometry: geom, tokens: &theme, rect: box_r }, row_tx, scroll_clip);
        if ctx.interactive {
            let sy = box_r.y - scroll_y;
            if in_scroll_hit_range(sy, box_r.height, list_vp) {
                ctx.out.hits.push(screen_box, true, Some(scroll_id), HitTarget::LayerRenameInput { id: layer.id });
            }
        }
    } else {
        let label_y = if subtitle.is_some() { row_r.y + theme.spacing.md } else { row_r.y + (row_r.height - theme.typography.label.line_height) * 0.5 };
        let label_r = Rect::new(label_x, label_y, label_w, theme.typography.label.line_height);
        let col = if visible_now { ctx.colors.text.0 } else { ctx.colors.secondary_text.0 };
        let weight = if layer.editing { theme.typography.title.weight } else { theme.typography.body.weight };
        ctx.record(ElementKind::TextRun, label_r, Some(layer.label.as_str()));
        ctx.text(layer.label.as_str(), label_r, theme.typography.label.size, col, weight, TextAlign::Start, Some(1), row_tx, scroll_clip);
    }

    if let Some(sub) = subtitle {
        let sub_r = Rect::new(label_x, row_r.y + 23.0, label_w, theme.typography.sm.line_height);
        ctx.record(ElementKind::TextRun, sub_r, Some(sub.as_str()));
        ctx.label(sub, sub_r, theme.typography.sm.size, ctx.colors.secondary_text.0, row_tx, scroll_clip);
    }

    let sy = row_r.y - scroll_y;
    if !ctx.interactive || !in_scroll_hit_range(sy, row_r.height, list_vp) {
        return None;
    }
    let body_hit = Rect::new(thumb_r.x + swipe_dx, sy, (row_r.max_x() - thumb_r.x).max(12.0), row_r.height);
    let row_hit = Rect::new(row_r.x, sy, row_r.width, row_r.height);
    ctx.out.hits.push(
        body_hit,
        true,
        Some(scroll_id),
        HitTarget::LayerRow {
            id: layer.id,
            transform_id: row_tx,
            row_rect: row_hit,
            can_swipe_left: !layer.swipe_actions.is_empty(),
            right_swipe: layer.right_swipe.clone(),
        },
    );
    Some(RowHits {
        body: body_hit,
        row: row_hit,
        visibility: ctx.push_scrolled_action_hit(eye_r.translate(swipe_dx, 0.0), list_vp, scroll_id, scroll_y, UiAction::Layer { action: LayerAction::Visibility { id: layer.id, value: !layer.visible } }),
        selection: ctx.push_scrolled_action_hit(sel_r.translate(swipe_dx, 0.0), list_vp, scroll_id, scroll_y, UiAction::Layer { action: LayerAction::ToggleSelection { id: layer.id } }),
    })
}

fn paint_layers_footer(ctx: &mut PanelContentContext<'_>, rect: Rect, hits: &mut LayersA11y) {
    let theme = *ctx.theme;
    let gap = theme.spacing.xs;
    let btn_sz = (rect.height - theme.spacing.md).clamp(24.0, 28.0);
    let more_r = place(rect, Span::End { inset: 0.0, size: btn_sz }, Span::Center { size: btn_sz });
    let slots: Vec<_> = ctx.snapshot.document.layer_tools.footer.iter().filter(|s| s.shown(rect.width)).collect();
    let row = slots.iter().fold(Flex::row().gap(gap).overflow(0.5), |f, _| f.slot(Main::Fixed(btn_sz), Span::Center { size: btn_sz }));
    for (idx, r) in row.place(place(rect, Span::Fill { before: 0.0, after: btn_sz + gap, min: 0.0 }, Span::FILL)) {
        let slot = slots[idx];
        ctx.quad(r, theme.radius.control, ctx.colors.control_fill.0, ctx.tx, ctx.clip);
        let icon_name = footer_button_icon(slot.button);
        let icon_r = place(r, Span::Center { size: theme.icon.md }, Span::Center { size: theme.icon.md });
        let kind = if slot.button == LayerFooterButton::AddFilter { ElementKind::MenuButton } else { ElementKind::Button };
        let tint = if slot.item.enabled { ctx.colors.text.0 } else { ctx.colors.secondary_text.with_alpha(0.4).to_array() };
        ctx.record(kind, r, Some(icon_name));
        ctx.record(ElementKind::Icon, icon_r, Some(icon_name));
        ctx.icon(icon_r, icon_name, tint, ctx.tx, ctx.clip);
        if slot.item.enabled
            && let Some(action) = &slot.item.action
            && let Some(hit) = ctx.push_action_hit(r, action.clone())
        {
            let found = match action {
                UiAction::Layer { action: LayerAction::New { group: false, .. } } | UiAction::Invoke { command: CommandId::AddLayer } => Some(&mut hits.new),
                UiAction::Layer { action: LayerAction::DeleteSelected } | UiAction::Invoke { command: CommandId::DeleteLayer } => Some(&mut hits.delete),
                _ => None,
            };
            if let Some(found) = found {
                found.get_or_insert(hit);
            }
        }
    }

    ctx.quad(more_r, theme.radius.control, ctx.colors.control_fill.0, ctx.tx, ctx.clip);
    let more_icon_r = place(more_r, Span::Center { size: theme.icon.md }, Span::Center { size: theme.icon.md });
    ctx.record(ElementKind::Button, more_r, Some("layer-more-small-symbolic"));
    ctx.record(ElementKind::Icon, more_icon_r, Some("layer-more-small-symbolic"));
    ctx.icon(more_icon_r, "layer-more-small-symbolic", ctx.colors.text.0, ctx.tx, ctx.clip);
}

fn footer_button_icon(button: LayerFooterButton) -> &'static str {
    match button {
        LayerFooterButton::NewLayer => "list-add-symbolic",
        LayerFooterButton::NewVectorLayer => "layer-path-symbolic",
        LayerFooterButton::NewGroup => "folder-new-symbolic",
        LayerFooterButton::NewSelectionLayer => "layer-selection-brush-symbolic",
        LayerFooterButton::AddMask => "layer-mask-symbolic",
        LayerFooterButton::AddFilter => "layer-adjustments-symbolic",
        LayerFooterButton::ImportImage => "insert-image-symbolic",
        LayerFooterButton::Delete => "user-trash-symbolic",
    }
}
