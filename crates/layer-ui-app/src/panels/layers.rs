use std::cell::Cell;
use std::collections::HashMap;

use accesskit::{Action, HasPopup, NodeId, Role};
use ctk::a11y::{labeled_button, labeled_node};
use ctk::{
    DEFAULT_DRAG_SLOP, DoubleClickTracker, Effect, Flex, FocusEntry, FocusScopeId, GestureArbiter,
    GestureDecision, ImeCursorState, ImeEvent, InlineEditResult, InlineEditorGeometry,
    InlineTextEditor, Interaction, KeyPress, Main, PointerEvent, PointerPhase,
    ScrollBinding, ScrollView, SliderGroup, Span, Update, VirtualList, in_scroll_hit_range, place,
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

use crate::SliderId;
use crate::a11y::{
    LAYER_BLEND_NODE_ID, LAYER_DELETE_NODE_ID, LAYER_NAME_BASE, LAYER_NEW_NODE_ID,
    LAYER_RENAME_NODE_ID, LAYER_ROW_BASE, LAYER_SELECTION_BASE, LAYER_VISIBILITY_BASE,
    LAYERS_LIST_NODE_ID,
};
use crate::host::DirectGestureBinding;
use crate::inventory::ElementKind;
use crate::panel_ctx::{PanelContentContext, scroll_keys};
use crate::panels::{
    AppIntent, AppSliderGroup, PanelDeps, PanelEvent, PanelEventCtx, PanelHostEvent,
    PanelMeasureContext, PanelModule, PanelPart, cancel_slider_group, handle_scroll_view_pointer,
    handle_scrollbar_pointer, handle_slider_group_pointer,
};
use crate::property_nodes::PropertyTarget;
use crate::targets::{hit_test_layer_row_scrolled, hit_test_scroll};

pub const LAYER_THUMB_TEXTURE_BASE: u64 = 30_000;
pub const LAYER_THUMB_POOL_CAPACITY: usize = 96;

const POLICY_SWIPE_RIGHT_THRESHOLD: f32 = 56.0;
const POLICY_SWIPE_RIGHT_OVERSCROLL: f32 = 24.0;
const POLICY_SWIPE_SNAP_RATIO: f32 = 0.35;
const POLICY_SWIPE_OFFSET_EPSILON: f32 = 0.1;
const POLICY_SWIPE_TRAY_SHOW_THRESHOLD: f32 = 4.0;
const POLICY_PERCENT_SCALE: f32 = 100.0;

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
    pub(crate) sliders: AppSliderGroup,
    pub(crate) scroll: ScrollView<AppIntent>,
    row_drag: Option<LayerRowDrag>,
    swipe_offsets: HashMap<u64, f32>,
    thumbnails: HashMap<(u64, bool), (u64, u64)>,
    inline_rename: Option<(u64, InlineTextEditor)>,
    optimistic_rename_layer: Option<u64>,
    last_layer_click: DoubleClickTracker<u64>,
    rename_box: Cell<Option<(Rect, f32)>>,
    last_scale: f32,
    revision: u64,
}

fn layer_msg(action: LayerAction) -> AppIntent {
    AppIntent::Ui(UiAction::Layer { action })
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
            last_layer_click: DoubleClickTracker::new(),
            rename_box: Cell::new(None),
            last_scale: 1.0,
            revision: 0,
        }
    }

    pub(crate) fn extra_revision(&self) -> u64 { self.revision }
    pub(crate) fn has_extra_interaction(&self) -> bool { self.row_drag.is_some() }

    fn bump(&mut self) { self.revision = self.revision.wrapping_add(1); }

    pub(crate) fn inline_rename_editor(&self) -> Option<(u64, &InlineTextEditor)> {
        self.inline_rename.as_ref().map(|(id, editor)| (*id, editor))
    }

    pub(crate) fn set_inline_rename_text(&mut self, text: &str) {
        if let Some((_, editor)) = self.inline_rename.as_mut() {
            editor.set_text_and_select_end(text);
            self.bump();
        }
    }

    pub(crate) fn has_ime_preedit(&self) -> bool {
        self.inline_rename
            .as_ref()
            .is_some_and(|(_, e)| e.paint_geometry().preedit_underline.is_some())
    }

    fn sync_rename_box(&mut self) {
        if let (Some((_, editor)), Some((rect, scale))) =
            (self.inline_rename.as_mut(), self.rename_box.get())
        {
            editor.set_box_rect(rect, scale);
        }
    }

    pub(crate) fn ime_state(&mut self) -> ImeCursorState {
        self.sync_rename_box();
        self.inline_rename
            .as_mut()
            .map_or_else(ImeCursorState::default, |(_, editor)| editor.ime_state())
    }

    pub(crate) fn on_scroll_built(&mut self, binding: ScrollBinding) {
        self.scroll.on_binding(binding);
        if let Some(drag) = self.row_drag.as_mut()
            && let Some((scroll_id, stx, max_y, _)) = drag.scroll_binding.as_mut()
        {
            *scroll_id = binding.scroll_id;
            *stx = Some(binding.transform_id);
            *max_y = binding.max_scroll_y;
        }
    }

    pub(crate) fn active_direct_gesture(&self) -> Option<DirectGestureBinding> {
        if let Some(binding) = self.sliders.direct_gesture() {
            return Some(binding);
        }
        if let Some(drag) = &self.row_drag {
            return match drag.arbiter.decision {
                GestureDecision::VerticalScroll => {
                    let (_, Some(tx), max_y, start_y) = drag.scroll_binding? else { return None };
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
                    let max_x = if drag.right_swipe.is_some() {
                        POLICY_SWIPE_RIGHT_THRESHOLD + POLICY_SWIPE_RIGHT_OVERSCROLL
                    } else {
                        0.0
                    };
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
        self.scroll.direct_gesture()
    }

    fn start_rename(&mut self, id: u64, snapshot: Option<&UiSnapshot>, scale: f32) {
        self.last_scale = scale;
        let initial = snapshot
            .and_then(|s| s.document.layers.iter().find(|l| l.id == id))
            .map_or("", |l| l.label.as_str());
        self.inline_rename = Some((id, InlineTextEditor::new(initial, RENAME_FONT_SIZE, scale)));
        self.bump();
    }

    fn finish_rename(&mut self, id: u64, name: Option<&str>) -> Update<AppIntent> {
        self.inline_rename = None;
        self.optimistic_rename_layer = None;
        self.rename_box.set(None);
        self.bump();
        let action = match name.map(str::trim).filter(|s| !s.is_empty()) {
            Some(trimmed) => LayerAction::Rename { id, name: trimmed.to_owned() },
            None => LayerAction::CancelRename,
        };
        Update::intent(layer_msg(action))
    }

    fn commit_rename_on_focus_lost(&mut self) -> Update<AppIntent> {
        let Some((id, editor)) = self.inline_rename.take() else {
            return Update::ignored();
        };
        let text = editor.committed_text();
        let mut upd = self.finish_rename(id, Some(text.as_str()));
        upd.consumed = false;
        upd
    }

    fn drop_hint(&self) -> Option<(u64, f32)> {
        self.row_drag.as_ref().and_then(|d| {
            (d.arbiter.decision == GestureDecision::Drag).then_some(d.drop_target).flatten()
        })
    }

    fn handle_host_event(&mut self, event: PanelHostEvent) -> Update<AppIntent> {
        match event {
            PanelHostEvent::SetThumbnail { layer_id, mask, revision, texture_id } => {
                let entry = (revision, texture_id);
                if self.thumbnails.insert((layer_id, mask), entry) != Some(entry) {
                    self.bump();
                }
                Update::ignored()
            }
            PanelHostEvent::SetProofTextureReady(_) => Update::ignored(),
        }
    }

    fn handle_pointer(
        &mut self,
        event: &PointerEvent,
        part: Option<&PanelPart>,
        hit_rect: Rect,
        ctx: &mut PanelEventCtx<'_>,
    ) -> Update<AppIntent> {
        self.last_scale = ctx.scale;
        if let Some(upd) = handle_slider_group_pointer(&mut self.sliders, event, part, hit_rect, ctx) {
            return upd;
        }
        if let Some(upd) = handle_scrollbar_pointer(&mut self.scroll, event, part) {
            return upd;
        }
        match event.phase {
            PointerPhase::Down => match part {
                Some(PanelPart::LayerBlendButton { layer_id, container_mount }) => {
                    let can_open = ctx.snapshot.is_some_and(|s| {
                        let tools = &s.document.layer_tools;
                        tools.controls.blend
                            && tools.blend_menu.is_some()
                            && tools.editing_layer.as_ref().is_some_and(|l| l.id == *layer_id)
                    });
                    if can_open {
                        Update::intent(AppIntent::OpenLayerBlendMenu {
                            layer_id: *layer_id,
                            anchor: hit_rect,
                            opener: Some((*container_mount, Some(LAYER_BLEND_NODE_ID))),
                        })
                        .with_focus(LAYER_BLEND_NODE_ID)
                    } else {
                        Update::consumed()
                    }
                }
                Some(PanelPart::LayerRenameInput { .. }) => {
                    Update::consumed().with_focus(LAYER_RENAME_NODE_ID)
                }
                Some(PanelPart::LayerRow {
                    id,
                    tx,
                    row_offset_x,
                    row_width,
                    can_swipe_left,
                    right_swipe,
                }) => {
                    let row_rect = Rect::new(
                        hit_rect.x + row_offset_x,
                        hit_rect.y,
                        *row_width,
                        hit_rect.height,
                    );
                    if self.last_layer_click.record(*id, event.pos, event.now_ns) {
                        self.start_rename(*id, ctx.snapshot, ctx.scale);
                        self.optimistic_rename_layer = Some(*id);
                        return Update::intent(layer_msg(LayerAction::BeginRename { id: *id }))
                            .with_focus(LAYER_RENAME_NODE_ID);
                    }
                    let prev_swipes = self.swipe_offsets.len();
                    self.swipe_offsets.retain(|k, _| *k == *id);
                    if self.swipe_offsets.len() != prev_swipes {
                        self.bump();
                    }
                    let scroll_binding = hit_test_scroll(ctx.hits, ctx.parts, event.pos)
                        .filter(|(_, key, ..)| *key == scroll_keys::LAYERS)
                        .map(|(_, _, sid, stx, max_y, _)| {
                            (sid, Some(stx), max_y, self.scroll.offset_y())
                        });
                    self.row_drag = Some(LayerRowDrag {
                        id: *id,
                        row_rect,
                        transform_id: Some(*tx),
                        scroll_binding,
                        can_swipe_left: *can_swipe_left,
                        right_swipe: right_swipe.clone(),
                        arbiter: GestureArbiter::new(event.pos, event.now_ns, DEFAULT_DRAG_SLOP),
                        drop_target: None,
                    });
                    Update::consumed()
                        .with_capture()
                        .with_effect(Effect::CancelFling(scroll_keys::LAYERS))
                }
                _ => handle_scroll_view_pointer(&mut self.scroll, event, part, ctx),
            },
            PointerPhase::Move => {
                if let Some(drag) = self.row_drag.as_mut() {
                    let mut resp = Update::consumed();
                    let dx = event.pos[0] - drag.arbiter.origin[0];
                    let dy = event.pos[1] - drag.arbiter.origin[1];
                    let can_scroll =
                        drag.scroll_binding.is_some_and(|(_, _, max_y, _)| max_y > 0.5);
                    let on_thumb = drag.arbiter.origin[0] <= drag.row_rect.x + THUMB_TAP_ZONE_WIDTH;
                    let decision = drag.arbiter.arbitrate(
                        event.pos,
                        event.source,
                        drag.can_swipe_left,
                        drag.right_swipe.is_some(),
                        can_scroll,
                        on_thumb,
                    );
                    match decision {
                        GestureDecision::Undecided => {}
                        GestureDecision::HorizontalSwipe => {
                            let max_right =
                                POLICY_SWIPE_RIGHT_THRESHOLD + POLICY_SWIPE_RIGHT_OVERSCROLL;
                            let clamped = if dx < 0.0 && drag.can_swipe_left {
                                dx.clamp(-SWIPE_REVEAL_WIDTH, 0.0)
                            } else if dx > 0.0 && drag.right_swipe.is_some() {
                                dx.clamp(0.0, max_right)
                            } else {
                                0.0
                            };
                            self.swipe_offsets.insert(drag.id, clamped);
                            self.revision = self.revision.wrapping_add(1);
                            resp.effects.extend(
                                drag.transform_id
                                    .map(|tx| Effect::OverrideTransform(tx, [clamped, 0.0])),
                            );
                        }
                        GestureDecision::VerticalScroll => {
                            drag.arbiter.update_velocity(event.pos, event.now_ns);
                            if let Some((_, scroll_tx, max_y, start_y)) = drag.scroll_binding {
                                self.scroll.apply_offset(start_y - dy, max_y, scroll_tx, &mut resp);
                            }
                        }
                        GestureDecision::Drag => {
                            if let Some((target_id, target_rect)) = hit_test_layer_row_scrolled(
                                ctx.hits,
                                ctx.parts,
                                event.pos,
                                ctx.scroll_offsets,
                            ) && target_id != drag.id
                            {
                                let h = target_rect.height.max(1.0);
                                let frac = ((event.pos[1] - target_rect.y) / h).clamp(0.0, 1.0);
                                drag.drop_target = Some((target_id, frac));
                                self.bump();
                            }
                        }
                    }
                    return resp;
                }
                handle_scroll_view_pointer(&mut self.scroll, event, part, ctx)
            }
            PointerPhase::Up => {
                if let Some(drag) = self.row_drag.take() {
                    let scroll_clear = match (drag.arbiter.decision, drag.scroll_binding) {
                        (GestureDecision::VerticalScroll, Some((_, Some(tx), _, _))) => Some(tx),
                        _ => drag.transform_id,
                    };
                    let mut resp =
                        Update::consumed().with_release().with_clear_override_opt(scroll_clear);
                    match drag.arbiter.decision {
                        GestureDecision::Undecided => {
                            resp.intents
                                .push(layer_msg(LayerAction::Select { id: drag.id, mask: false }));
                        }
                        GestureDecision::HorizontalSwipe => {
                            let dx = event.pos[0] - drag.arbiter.origin[0];
                            if dx <= -(SWIPE_REVEAL_WIDTH * POLICY_SWIPE_SNAP_RATIO) {
                                self.swipe_offsets.insert(drag.id, -SWIPE_REVEAL_WIDTH);
                            } else if dx >= POLICY_SWIPE_RIGHT_THRESHOLD {
                                self.swipe_offsets.remove(&drag.id);
                                if let Some(action) = drag.right_swipe {
                                    resp.intents.push(layer_msg(action));
                                }
                            } else {
                                self.swipe_offsets.remove(&drag.id);
                            }
                            self.bump();
                        }
                        GestureDecision::VerticalScroll => {
                            if let Some((scroll_id, tx, max_scroll_y, _)) = drag.scroll_binding {
                                self.scroll.maybe_start_fling(
                                    scroll_id,
                                    tx,
                                    drag.arbiter.velocity[1],
                                    max_scroll_y,
                                    event.now_ns,
                                    &mut resp,
                                );
                            }
                            self.bump();
                        }
                        GestureDecision::Drag => {
                            if let Some((target, fraction)) = drag.drop_target {
                                resp.intents.push(layer_msg(LayerAction::Drop {
                                    id: drag.id,
                                    target,
                                    fraction,
                                    surface: LayerDropSurface::Row,
                                }));
                            }
                            self.bump();
                        }
                    }
                    return resp;
                }
                handle_scroll_view_pointer(&mut self.scroll, event, part, ctx)
            }
            PointerPhase::Cancel | PointerPhase::Leave => self.cancel_interaction(),
        }
    }

    fn handle_key(&mut self, key: &KeyPress) -> Update<AppIntent> {
        self.sync_rename_box();
        let Some((id, editor)) = self.inline_rename.as_mut() else {
            return Update::ignored();
        };
        let (id, result) = (*id, editor.handle_key(key));
        self.bump();
        match result {
            InlineEditResult::Continue => Update::consumed(),
            InlineEditResult::Commit(name) => self.finish_rename(id, Some(name.as_str())),
            InlineEditResult::Cancel => self.finish_rename(id, None),
        }
    }

    fn handle_ime(&mut self, ime: &ImeEvent) -> Update<AppIntent> {
        self.sync_rename_box();
        let Some((_, editor)) = self.inline_rename.as_mut() else {
            return Update::ignored();
        };
        editor.apply_ime(ime);
        self.bump();
        Update::consumed()
    }

    fn cancel_interaction(&mut self) -> Update<AppIntent> {
        let mut resp = cancel_slider_group(&mut self.sliders);
        resp.merge(self.scroll.cancel_drag());
        if let Some(drag) = self.row_drag.take() {
            self.swipe_offsets.remove(&drag.id);
            self.bump();
            let clear_tx =
                drag.scroll_binding.and_then(|(_, stx, _, _)| stx).or(drag.transform_id);
            resp.merge(Update::consumed().with_release().with_clear_override_opt(clear_tx));
        }
        resp
    }

    fn reconcile(&mut self, snapshot: &UiSnapshot, scale: f32) -> bool {
        self.last_scale = scale;
        let mut changed = self.sliders.reconcile(snapshot.acked_action_seq);
        match snapshot.document.layer_tools.rename_layer {
            Some(id) => {
                if self.optimistic_rename_layer == Some(id) {
                    self.optimistic_rename_layer = None;
                }
                if self.inline_rename.as_ref().map(|(rid, _)| *rid) != Some(id) {
                    self.start_rename(id, Some(snapshot), scale);
                    changed = true;
                }
            }
            None => {
                if self.optimistic_rename_layer.is_none() && self.inline_rename.is_some() {
                    self.inline_rename = None;
                    self.rename_box.set(None);
                    self.bump();
                    changed = true;
                }
            }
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
        (
            fixed + ctx.snapshot.document.layers.len() as f32 * stride,
            Some(PanelScrollMeasurement { fixed_height: fixed, unit_height: stride }),
        )
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        self.rename_box.set(None);
        let drop_hint = self.drop_hint();
        let rename_geom = self.inline_rename.as_ref().map(|(id, e)| (*id, e.paint_geometry()));
        let state = LayersPaintState {
            thumbnails: &self.thumbnails,
            swipe_offsets: &self.swipe_offsets,
            drop_hint,
            inline_rename: rename_geom.as_ref().map(|(id, g)| (*id, g)),
        };
        let mut hits = LayersA11y::default();
        if body.width >= MIN_BODY_WIDTH && body.height >= MIN_BODY_HEIGHT {
            paint_layers_content(ctx, body, &state, &mut hits);
        }
        self.rename_box.set(hits.rename_box.map(|r| (r, self.last_scale)));
        declare_layers(ctx, hits);
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => {
                self.handle_pointer(event, part, hit_rect, ctx)
            }
            PanelEvent::Scroll { delta, part } => match part {
                PanelPart::ScrollArea { tx, max_scroll_y, .. } => {
                    self.scroll.handle_wheel(delta[1], *max_scroll_y, Some(*tx))
                }
                _ => Update::ignored(),
            },
            PanelEvent::Key(key) => self.handle_key(key),
            PanelEvent::Ime(ime) => self.handle_ime(ime),
            PanelEvent::FocusLost => self.commit_rename_on_focus_lost(),
            PanelEvent::Cancel => self.cancel_interaction(),
            PanelEvent::Reconcile { snapshot, scale } => {
                let _ = self.reconcile(snapshot, scale);
                Update::ignored()
            }
            PanelEvent::Host(host_event) => self.handle_host_event(host_event),
        }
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
    blend: Option<(Rect, bool)>,
    rename_box: Option<Rect>,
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

fn layer_icon(
    ctx: &mut PanelContentContext<'_>,
    rect: Rect,
    icon: &'static str,
    tone: LayerIconTone,
) {
    ctx.record(ElementKind::Icon, rect, Some(icon));
    paint_layer_icon(&mut ctx.paint, ctx.theme, rect, icon, tone);
}

fn layer_icon_button(
    ctx: &mut PanelContentContext<'_>,
    btn_r: Rect,
    tag: &str,
    icon_r: Rect,
    icon: &'static str,
    tone: LayerIconTone,
) {
    ctx.record(ElementKind::Button, btn_r, Some(tag));
    layer_icon(ctx, icon_r, icon, tone);
}

fn resolve_thumbnail(
    ctx: &mut PanelContentContext<'_>,
    thumbnails: &HashMap<(u64, bool), (u64, u64)>,
    id: u64,
    rev: u64,
    mask: bool,
) -> Option<u64> {
    if let Some(&(cached_rev, tex_id)) = thumbnails.get(&(id, mask)) {
        if cached_rev != rev {
            ctx.requested_thumbnails.push((id, rev, mask));
        }
        Some(tex_id)
    } else {
        ctx.requested_thumbnails.push((id, rev, mask));
        None
    }
}

fn declare_layers(ctx: &mut PanelContentContext<'_>, hits: LayersA11y) {
    if !ctx.declares_a11y() {
        return;
    }
    let snapshot = ctx.snapshot;
    let loc = &*snapshot.settings.localization;
    if let Some((r, enabled)) = hits.blend {
        let default_blend;
        let label = match snapshot.document.layer_tools.editing_layer.as_ref() {
            Some(l) => l.blend_label.as_str(),
            None => {
                default_blend = loc.text(MessageId::RESOURCES_BLEND_NORMAL);
                default_blend.as_ref()
            }
        };
        ctx.declare(None, LAYER_BLEND_NODE_ID, || {
            let mut btn = labeled_node(Role::Button, "layer-blend", label, Some(r));
            btn.set_has_popup(HasPopup::Menu);
            btn.add_action(Action::Focus);
            if enabled {
                btn.add_action(Action::Click);
            } else {
                btn.set_disabled();
            }
            btn
        });
    }
    let list_label = loc.text(MessageId::WORKSPACE_PANEL_LAYERS);
    let list = labeled_node(Role::List, "layer-list", list_label.as_ref(), hits.list);
    ctx.declare(None, LAYERS_LIST_NODE_ID, || list);
    for (idx, layer) in snapshot.document.layers.iter().take(512).enumerate() {
        let rid = NodeId(LAYER_ROW_BASE + idx as u64);
        let row_hits = hits.rows.iter().find(|(i, _)| *i == idx).map(|(_, h)| h);
        let mut row = labeled_node(
            Role::ListItem,
            format!("layer-row-{}", layer.id),
            NativeCaption::LayerRow { title: layer.label.clone() }.message(loc),
            row_hits.map(|h| h.row),
        );
        row.add_action(Action::Click);
        row.add_action(Action::ScrollIntoView);
        row.add_action(Action::Focus);
        ctx.declare(Some(LAYERS_LIST_NODE_ID), rid, || row);
        if let Some(h) = row_hits {
            if let Some(r) = h.visibility {
                let label = loc.text(MessageId::RESOURCES_LAYER_MENU_VISIBILITY);
                let vis = labeled_button(format!("layer-{}-visibility", layer.id), label.as_ref(), r);
                ctx.declare(Some(rid), NodeId(LAYER_VISIBILITY_BASE + idx as u64), || vis);
            }
            if let Some(r) = h.selection {
                let selected = loc.text(MessageId::NATIVE_SEARCH_SELECTED);
                let mut sel =
                    labeled_button(format!("layer-{}-selection", layer.id), selected.as_ref(), r);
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
        ctx.declare(None, LAYER_NEW_NODE_ID, || {
            labeled_button("layer-new", loc.text(MessageId::COMMAND_ADD_LAYER).as_ref(), r)
        });
    }
    if let Some(r) = hits.delete {
        let label = loc.text(MessageId::RESOURCES_LAYER_MENU_DELETE_SELECTED_LAYERS);
        ctx.declare(None, LAYER_DELETE_NODE_ID, || {
            labeled_button("layer-delete", label.as_ref(), r)
        });
    }
}

fn paint_layers_content(
    ctx: &mut PanelContentContext<'_>,
    body: Rect,
    state: &LayersPaintState<'_>,
    hits: &mut LayersA11y,
) {
    let snapshot = ctx.snapshot;
    let m = ctx.theme.metrics;
    let pad = m.spacing.pad_compact;
    let header_r = place(body, Span::inset(pad, HEADER_MIN_WIDTH), Span::start(pad, HEADER_HEIGHT));
    paint_layers_header(ctx, header_r, hits);

    let show_footer = body.height >= HEADER_HEIGHT + FOOTER_HEIGHT + FOOTER_SHOW_MIN_LIST_HEIGHT;
    let footer_h = if show_footer { FOOTER_HEIGHT + pad } else { 0.0 };
    let list_y = header_r.max_y() + m.spacing.sm;
    let list_h = (body.max_y() - list_y - footer_h - pad).max(LIST_MIN_HEIGHT);
    let list_vp = Rect::new(body.x, list_y, body.width, list_h);

    let layers = &snapshot.document.layers;
    let list = VirtualList::new(layers.len(), m.layer_row_stride(), m.layer_row_height);
    hits.list = ctx.interactive().then_some(list_vp);
    ctx.with_scroll(scroll_keys::LAYERS, list_vp, list.height(), |ctx, scope| {
        let rows = list.rows(-scope.offset_y, list_vp.height);
        paint_layer_connections(ctx, list_vp, rows.start, rows.end);

        for idx in rows {
            let layer = &layers[idx];
            let row_r = list.row(list_vp.width, idx).translate(list_vp.x, list_vp.y);
            let swipe_dx = state.swipe_offsets.get(&layer.id).copied().unwrap_or(0.0);
            let row_offset = if swipe_dx.abs() > POLICY_SWIPE_OFFSET_EPSILON {
                [swipe_dx, 0.0]
            } else {
                [0.0, 0.0]
            };
            let row_tx = ctx.alloc_transform(
                PropertyTarget::LayerRow(layer.id),
                Some(scope.transform),
                row_offset,
                [1.0, 1.0],
            );

            if swipe_dx < -POLICY_SWIPE_TRAY_SHOW_THRESHOLD && !layer.swipe_actions.is_empty() {
                let action_count = layer.swipe_actions.len().min(3);
                let btn_w = SWIPE_ACTION_WIDTH;
                let tray_x = row_r.max_x() - action_count as f32 * btn_w;
                for (ai, swipe_act) in layer.swipe_actions.iter().take(action_count).enumerate() {
                    let ar = Rect::new(
                        tray_x + ai as f32 * btn_w + m.spacing.xs,
                        row_r.y + m.spacing.xs,
                        btn_w - m.spacing.sm,
                        row_r.height - m.spacing.sm,
                    );
                    let destructive = swipe_act.id == "delete";
                    let label = swipe_act.label.as_ref();
                    let action = UiAction::Layer { action: swipe_act.action.clone() };
                    let swipe_state = if swipe_act.enabled {
                        ctx.interaction_for_action(&action, None)
                    } else {
                        Interaction::DISABLED
                    };
                    paint_layer_swipe_action(
                        &mut ctx.paint,
                        ctx.theme,
                        ar,
                        label,
                        destructive,
                        swipe_state,
                    );
                    if swipe_act.enabled {
                        ctx.push_action_hit(ar, action);
                    }
                }
            }

            let row_layout = LayerRowLayout {
                idx,
                row_r,
                list_vp,
                row_tx,
                scroll_id: scope.scroll_id,
                scroll_y: scope.offset_y,
                swipe_dx,
            };
            let (row_hits, rename_box) = paint_layer_row(ctx, state, layer, row_layout);
            if let Some(box_r) = rename_box {
                hits.rename_box = Some(box_r);
            }
            hits.rows.extend(row_hits.map(|h| (idx, h)));

            if let Some((drop_target, fraction)) = state.drop_hint
                && drop_target == layer.id
            {
                let line_y =
                    if fraction < 0.5 { row_r.y - m.spacing.xs } else { row_r.max_y() + 1.0 };
                let ind_r = Rect::new(row_r.x, line_y, row_r.width, DROP_INDICATOR_HEIGHT);
                paint_layer_drop_indicator(&mut ctx.paint, ctx.theme, ind_r);
            }
        }
    });

    if show_footer {
        let footer_r = Rect::new(
            header_r.x,
            body.max_y() - FOOTER_HEIGHT - pad,
            header_r.width,
            FOOTER_HEIGHT,
        );
        paint_layers_footer(ctx, footer_r, hits);
    }
}

fn paint_layers_header(ctx: &mut PanelContentContext<'_>, rect: Rect, hits: &mut LayersA11y) {
    let m = ctx.theme.metrics;
    let tools = &ctx.snapshot.document.layer_tools;
    let editing = tools.editing_layer.as_ref();
    let controls = tools.controls;

    let blend_w = ((rect.width - m.spacing.md) * 0.5).clamp(BLEND_MIN_WIDTH, BLEND_MAX_WIDTH);
    let blend_r = place(rect, Span::start(0.0, blend_w), Span::start(1.0, HEADER_ROW1_HEIGHT - 2.0));
    let slider_x = blend_r.max_x() + m.spacing.md;
    let slider_w = (rect.max_x() - slider_x).max(OPACITY_SLIDER_MIN_WIDTH);
    let slider_r = Rect::new(slider_x, blend_r.y, slider_w, blend_r.height);
    let default_blend;
    let blend_label = match editing {
        Some(l) => l.blend_label.as_str(),
        None => {
            default_blend = ctx.snapshot.settings.localization.text(MessageId::RESOURCES_BLEND_NORMAL);
            default_blend.as_ref()
        }
    };
    let (layer_id, opacity) = editing.map_or((0, 1.0), |l| (l.id, l.opacity));
    let blend_part = PanelPart::LayerBlendButton { layer_id, container_mount: ctx.container_mount };
    let blend_enabled = controls.blend && editing.is_some() && tools.blend_menu.is_some();
    let blend_state = ctx
        .interaction_for(&blend_part, Some(LAYER_BLEND_NODE_ID))
        .with(Interaction::DISABLED, !blend_enabled);
    let blend_layout =
        paint_blend_menu_button(&mut ctx.paint, ctx.theme, blend_r, blend_label, blend_state);
    ctx.record(ElementKind::MenuButton, blend_r, Some(blend_label));
    ctx.record(ElementKind::TextRun, blend_layout.text_rect, Some(blend_label));
    ctx.record(ElementKind::Icon, blend_layout.chevron_rect, Some("layer-chevron-down-symbolic"));
    if blend_enabled {
        ctx.paint.register_focus(FocusEntry {
            node: LAYER_BLEND_NODE_ID,
            mount: ctx.container_mount,
            part_key: blend_part.part_key(),
            scope: FocusScopeId::ROOT,
            takes_text: false,
            takes_space: true,
        });
    }
    let blend_cursor = if blend_enabled { CursorIcon::Pointer } else { CursorIcon::Default };
    if let Some(world_r) = ctx.push_part_cursor(blend_r, blend_cursor, blend_part) {
        hits.blend = Some((world_r, blend_enabled));
    }

    let opacity_num = NumericControl::layer_opacity();
    ctx.compact_opacity_slider(
        SliderId::LayerOpacity(layer_id),
        &opacity_num,
        opacity,
        slider_r,
        controls.opacity && editing.is_some(),
    );

    let row2_y = rect.y + HEADER_ROW1_HEIGHT + HEADER_ROW2_GAP;
    let btn_sz = (rect.max_y() - row2_y).clamp(TOGGLE_MIN_SIZE, TOGGLE_MAX_SIZE);
    let toggles = [
        (
            "alpha-lock",
            "layer-alpha-lock-symbolic",
            editing.is_some_and(|l| l.alpha_locked),
            controls.alpha_lock && editing.is_some(),
            editing.map(|l| LayerAction::AlphaLock { id: l.id, value: !l.alpha_locked }),
        ),
        (
            "lock",
            "layer-lock-symbolic",
            editing.is_some_and(|l| l.locked),
            controls.edit_lock && editing.is_some(),
            editing.map(|l| LayerAction::Lock { id: l.id, value: !l.locked }),
        ),
        (
            "clip",
            tools.attachment.icon,
            tools.attachment.checked,
            tools.attachment.action.is_some(),
            tools.attachment.action.clone(),
        ),
        (
            "reference",
            "layer-reference-symbolic",
            tools.references_selected,
            tools.can_reference,
            Some(LayerAction::ReferenceSelection),
        ),
    ];
    let row2 = toggles.iter().fold(Flex::row().gap(m.spacing.xs).overflow(0.5), |f, _| {
        f.slot(Main::Fixed(btn_sz), Span::FILL)
    });
    let isz = m.icon.md.min(btn_sz - m.spacing.md).max(m.icon.xs);
    for (idx, r) in row2.place(Rect::new(rect.x, row2_y, rect.width, btn_sz)) {
        let (tag, icon_name, active, enabled, action) = toggles[idx].clone();
        let icon_r = place(r, Span::Center { size: isz }, Span::Center { size: isz });
        let ui_action = action.map(|a| UiAction::Layer { action: a });
        let live = ui_action
            .as_ref()
            .filter(|_| enabled)
            .map_or(Interaction::NONE, |a| ctx.interaction_for_action(a, None));
        let toggle_state =
            live.with(Interaction::SELECTED, active).with(Interaction::DISABLED, !enabled);
        paint_layer_header_toggle(&mut ctx.paint, ctx.theme, r, icon_r, icon_name, toggle_state);
        ctx.record(ElementKind::Toggle, r, Some(tag));
        ctx.record(ElementKind::Icon, icon_r, Some(icon_name));
        if enabled && let Some(ui_action) = ui_action {
            ctx.push_action_hit(r, ui_action);
        }
    }
}

fn paint_layer_connections(
    ctx: &mut PanelContentContext<'_>,
    list_vp: Rect,
    start: usize,
    end: usize,
) {
    let connections = &ctx.snapshot.document.layer_tools.connections;
    if connections.is_empty() || start >= end {
        return;
    }
    let m = ctx.theme.metrics;
    let row_stride = m.layer_row_stride();
    let visible = &ctx.snapshot.document.layers[start..end];
    let find_visible = |id: u64| visible.iter().position(|l| l.id == id).map(|off| start + off);
    for conn in connections {
        let (a, b) = match (find_visible(conn.from), find_visible(conn.to)) {
            (Some(a), Some(b)) => (a.min(b), a.max(b)),
            (Some(a), None) => (a, end.saturating_sub(1)),
            (None, Some(b)) => (start, b),
            (None, None) => continue,
        };
        let y0 = list_vp.y + a as f32 * row_stride + m.layer_row_height * 0.5;
        let y1 = list_vp.y + b as f32 * row_stride + m.layer_row_height * 0.5;
        let x = list_vp.x + m.spacing.pad_compact + conn.depth as f32 * m.spacing.xl + m.spacing.sm;
        paint_layer_connection(&mut ctx.paint, ctx.theme, Rect::new(x, y0, 2.0, (y1 - y0).max(2.0)));
    }
}

struct LayerRowLayout {
    idx: usize,
    row_r: Rect,
    list_vp: Rect,
    row_tx: TransformId,
    scroll_id: ScrollId,
    scroll_y: f32,
    swipe_dx: f32,
}

fn paint_layer_row(
    ctx: &mut PanelContentContext<'_>,
    state: &LayersPaintState<'_>,
    layer: &LayerState,
    layout: LayerRowLayout,
) -> (Option<RowHits>, Option<Rect>) {
    let LayerRowLayout { idx, row_r, list_vp, row_tx, scroll_id, scroll_y, swipe_dx } = layout;
    let m = ctx.theme.metrics;
    let opacity_override = ctx
        .slider_overrides
        .iter()
        .find_map(|(id, v)| (*id == SliderId::LayerOpacity(layer.id)).then_some(*v));
    let effective_opacity = opacity_override.unwrap_or(layer.opacity);

    let depth = (layer.depth as f32 * INDENT_STEP).min(INDENT_MAX);
    let center = |size| Span::Center { size };
    let mut slots = Flex::row()
        .slot_after(m.spacing.xs, Main::Fixed(ACTION_BTN_SIZE), center(ACTION_BTN_SIZE))
        .slot_after(m.spacing.xs, Main::Fixed(ACTION_BTN_SIZE), center(ACTION_BTN_SIZE))
        .slot_after(m.spacing.xs + depth, Main::Fixed(THUMB_SIZE), center(THUMB_SIZE));
    let mut trail = m.spacing.sm;
    if layer.selection_layer {
        slots = slots.slot_after(trail, Main::Fixed(ACTION_BTN_SIZE), center(ACTION_BTN_SIZE));
        trail = m.spacing.xs;
    }
    if layer.has_mask {
        slots = slots
            .slot_after(trail, Main::Fixed(m.icon.sm), center(m.icon.xl))
            .slot_after(m.spacing.xs, Main::Fixed(MASK_WIDTH), center(THUMB_SIZE));
        trail = m.spacing.sm;
    }
    if layer.paper.is_some() {
        slots = slots.slot_after(trail, Main::Fixed(PAPER_SIZE), center(PAPER_SIZE));
        trail = m.spacing.sm;
    }
    slots = slots
        .slot_after(trail + m.spacing.xs, Main::Fill { min: LABEL_MIN_WIDTH }, Span::FILL)
        .slot_after(m.spacing.sm, Main::Fixed(m.icon.chevron), center(m.icon.chevron));
    if layer.can_drop_below {
        slots = slots.slot_after(m.spacing.sm, Main::Fixed(m.icon.md), center(m.icon.md));
    }
    let inner_r = place(
        row_r,
        Span::Fill { before: m.spacing.pad_compact, after: m.spacing.pad_compact, min: 0.0 },
        Span::FILL,
    );
    let mut rects = slots.place(inner_r).map(|(_, r)| r);
    let mut next = || rects.next().unwrap_or(Rect::ZERO);
    let (eye_r, sel_r, thumb_r) = (next(), next(), next());
    let load_r = layer.selection_layer.then(&mut next);
    let mask_rs = layer.has_mask.then(|| (next(), next()));
    let paper_r = layer.paper.is_some().then(&mut next);
    let (label_r, lock_r) = (next(), next());
    let grip_r = layer.can_drop_below.then(&mut next);
    let centered = |r: Rect, size: f32| place(r, center(size), center(size));

    let sy = row_r.y - scroll_y;
    let body_w = (row_r.max_x() - thumb_r.x).max(BODY_HIT_MIN_WIDTH);
    let body_hit = Rect::new(thumb_r.x + swipe_dx, sy, body_w, row_r.height);
    let row_part = PanelPart::LayerRow {
        id: layer.id,
        tx: row_tx,
        row_offset_x: row_r.x - body_hit.x,
        row_width: row_r.width,
        can_swipe_left: !layer.swipe_actions.is_empty(),
        right_swipe: layer.right_swipe.clone(),
    };
    let row_node = NodeId(LAYER_ROW_BASE + idx as u64);
    let row_state = ctx
        .interaction_for(&row_part, Some(row_node))
        .with(Interaction::SELECTED, layer.selected);

    let prev_tx = ctx.paint.transform;
    ctx.paint.transform = row_tx;

    ctx.record(ElementKind::ListRow, row_r, Some(layer.label.as_str()));
    paint_layer_row_frame(&mut ctx.paint, ctx.theme, row_r, layer.editing, row_state);

    let visible_now = layer.visible && !layer.visibility_blocked;
    let eye_icon = if visible_now { "layer-eye-symbolic" } else { "layer-eye-hidden-symbolic" };
    let eye_tone = if visible_now { LayerIconTone::Normal } else { LayerIconTone::Muted };
    layer_icon_button(ctx, eye_r, "visibility", centered(eye_r, m.icon.md), eye_icon, eye_tone);

    let sel_tone =
        if layer.drawing || layer.selected { LayerIconTone::Accent } else { LayerIconTone::Secondary };
    let sel_ir = centered(sel_r, m.icon.md);
    layer_icon_button(ctx, sel_r, layer.selection_icon, sel_ir, layer.selection_icon, sel_tone);

    ctx.record(ElementKind::Button, thumb_r, None);
    let wants_thumb = layer.has_thumbnail && !layer.adjustment_effect;
    let thumb_tex = if wants_thumb {
        ctx.record(ElementKind::CustomDrawing, thumb_r, None);
        resolve_thumbnail(ctx, state.thumbnails, layer.id, layer.paint_revision, false)
    } else {
        None
    };
    paint_layer_thumbnail_frame(&mut ctx.paint, ctx.theme, thumb_r, layer.content_selected, thumb_tex);
    if !wants_thumb {
        if layer.group {
            let folder_icon =
                if layer.collapsed { "layer-folder-symbolic" } else { "layer-folder-open-symbolic" };
            layer_icon(ctx, centered(thumb_r, m.icon.xl), folder_icon, LayerIconTone::Normal);
        } else if let Some(icon) = &layer.content_icon {
            let icon_name: &'static str = match icon.as_str() {
                "layer-curves-symbolic" => "layer-curves-symbolic",
                "layer-levels-symbolic" => "layer-levels-symbolic",
                "layer-path-symbolic" => "layer-path-symbolic",
                "layer-selection-brush-symbolic" => "layer-selection-brush-symbolic",
                _ => "layer-adjustments-symbolic",
            };
            layer_icon(ctx, centered(thumb_r, m.icon.xl), icon_name, LayerIconTone::Normal);
        }
    }
    if layer.pass_through {
        let corner =
            Span::End { inset: PASS_THROUGH_BADGE_END - m.icon.chevron, size: m.icon.chevron };
        let badge_r = place(thumb_r, corner, corner);
        layer_icon(ctx, badge_r, "layer-group-pass-through-symbolic", LayerIconTone::Normal);
    }

    if let Some(load_r) = load_r {
        let load_ir = centered(load_r, m.icon.md);
        let icon = "layer-selection-load-symbolic";
        layer_icon_button(ctx, load_r, icon, load_ir, icon, LayerIconTone::Normal);
    }

    if let Some((link_r, mask_r)) = mask_rs {
        let link_icon = if layer.mask_linked { "layer-link-symbolic" } else { "layer-unlink-symbolic" };
        let link_ir = centered(link_r, m.icon.xs);
        layer_icon_button(ctx, link_r, link_icon, link_ir, link_icon, LayerIconTone::Secondary);

        ctx.record(ElementKind::Button, mask_r, None);
        ctx.record(ElementKind::CustomDrawing, mask_r, None);
        let mask_tex = layer
            .mask_id
            .and_then(|id| resolve_thumbnail(ctx, state.thumbnails, id, layer.mask_revision, true));
        paint_layer_mask_thumbnail(
            &mut ctx.paint,
            ctx.theme,
            mask_r,
            layer.mask_selected,
            layer.mask_enabled,
            mask_tex,
        );
    }

    if let Some(paper_r) = paper_r {
        ctx.record(ElementKind::Button, paper_r, Some("paper-texture"));
        paint_paper_tile(&mut ctx.paint, ctx.theme, paper_r);
    }

    if let Some(grip_r) = grip_r {
        layer_icon(ctx, grip_r, "layer-grip-symbolic", LayerIconTone::Grip);
    }

    if layer.locked || layer.alpha_locked {
        let lock_icon = if layer.locked { "layer-lock-symbolic" } else { "layer-alpha-lock-symbolic" };
        layer_icon(ctx, lock_r, lock_icon, LayerIconTone::Secondary);
    }

    let (label_x, label_w) = (label_r.x, label_r.width);
    let active_rename = state.inline_rename.and_then(|(rid, geom)| (rid == layer.id).then_some(geom));
    let subtitle = if active_rename.is_some() {
        None
    } else if opacity_override.is_some() {
        Some(format!("{}%", (effective_opacity * POLICY_PERCENT_SCALE).round() as i32))
    } else if !layer.description.is_empty() {
        Some(layer.description.clone())
    } else {
        None
    };

    let mut rename_box = None;
    let mut rename_hit = None;
    if let Some(geom) = active_rename {
        let box_h = RENAME_BOX_HEIGHT.min(row_r.height - m.spacing.sm).max(RENAME_BOX_MIN_HEIGHT);
        let box_r = Rect::new(label_x, row_r.y + (row_r.height - box_h) * 0.5, label_w, box_h);
        let rename_part = PanelPart::LayerRenameInput { id: layer.id };
        let rename_state = ctx.interaction_for(&rename_part, Some(LAYER_RENAME_NODE_ID));
        ctx.record(ElementKind::TextRun, box_r, Some(geom.display_text.as_str()));
        paint_layer_inline_rename(&mut ctx.paint, ctx.theme, box_r, geom, rename_state);
        ctx.paint.register_focus(FocusEntry {
            node: LAYER_RENAME_NODE_ID,
            mount: ctx.container_mount,
            part_key: rename_part.part_key(),
            scope: FocusScopeId::ROOT,
            takes_text: true,
            takes_space: true,
        });
        rename_box = Some(box_r.translate(swipe_dx, -ctx.paint.scroll_y()));
        rename_hit = Some((box_r, rename_part));
    } else {
        let lh = m.typography.label.line_height;
        let label_y =
            if subtitle.is_some() { row_r.y + m.spacing.xs } else { row_r.y + (row_r.height - lh) * 0.5 };
        let title_r = Rect::new(label_x, label_y, label_w, lh);
        ctx.record(ElementKind::TextRun, title_r, Some(layer.label.as_str()));
        paint_layer_title(&mut ctx.paint, ctx.theme, title_r, &layer.label, visible_now, layer.editing);
    }

    if let Some(sub) = subtitle {
        let sub_r =
            Rect::new(label_x, row_r.y + SUBTITLE_TOP_OFFSET, label_w, m.typography.sm.line_height);
        ctx.text(sub_r, sub.as_str(), TextRole::SmallSecondary, TextAlign::Start);
    }

    ctx.paint.transform = prev_tx;

    if !ctx.interactive() || !in_scroll_hit_range(sy, row_r.height, list_vp) {
        return (None, rename_box);
    }
    let row_hit = Rect::new(row_r.x, sy, row_r.width, row_r.height);
    ctx.push_part_raw_cursor(body_hit, CursorIcon::Grab, Some(scroll_id), row_part);
    if let Some((_, mask_r)) = mask_rs {
        let select_mask = LayerAction::Select { id: layer.id, mask: true };
        ctx.push_action_hit(mask_r.translate(swipe_dx, 0.0), UiAction::Layer { action: select_mask });
    }
    if let Some((box_r, rename_part)) = rename_hit {
        ctx.push_part_cursor(box_r.translate(swipe_dx, 0.0), CursorIcon::Text, rename_part);
    }
    let vis = UiAction::Layer { action: LayerAction::Visibility { id: layer.id, value: !layer.visible } };
    let sel = UiAction::Layer { action: LayerAction::ToggleSelection { id: layer.id } };
    (
        Some(RowHits {
            body: body_hit,
            row: row_hit,
            visibility: ctx.push_action_hit(eye_r.translate(swipe_dx, 0.0), vis),
            selection: ctx.push_action_hit(sel_r.translate(swipe_dx, 0.0), sel),
        }),
        rename_box,
    )
}

fn paint_layers_footer(ctx: &mut PanelContentContext<'_>, rect: Rect, hits: &mut LayersA11y) {
    let m = ctx.theme.metrics;
    let gap = m.spacing.xs;
    let btn_sz = (rect.height - m.spacing.md).clamp(FOOTER_BTN_MIN_SIZE, FOOTER_BTN_MAX_SIZE);
    let more_r = place(rect, Span::End { inset: 0.0, size: btn_sz }, Span::Center { size: btn_sz });
    let slots: Vec<_> =
        ctx.snapshot.document.layer_tools.footer.iter().filter(|s| s.shown(rect.width)).collect();
    let row = slots.iter().fold(Flex::row().gap(gap).overflow(0.5), |f, _| {
        f.slot(Main::Fixed(btn_sz), Span::Center { size: btn_sz })
    });
    let row_bounds = place(rect, Span::Fill { before: 0.0, after: btn_sz + gap, min: 0.0 }, Span::FILL);
    for (idx, r) in row.place(row_bounds) {
        let slot = slots[idx];
        let icon_name = footer_button_icon(slot.button);
        let icon_r = place(r, Span::Center { size: m.icon.md }, Span::Center { size: m.icon.md });
        let kind = if slot.button == LayerFooterButton::AddFilter {
            ElementKind::MenuButton
        } else {
            ElementKind::Button
        };
        let a11y_node = slot.item.action.as_ref().and_then(|a| match a {
            UiAction::Layer { action: LayerAction::New { group: false, .. } }
            | UiAction::Invoke { command: CommandId::AddLayer } => Some(LAYER_NEW_NODE_ID),
            UiAction::Layer { action: LayerAction::DeleteSelected }
            | UiAction::Invoke { command: CommandId::DeleteLayer } => Some(LAYER_DELETE_NODE_ID),
            _ => None,
        });
        let live = slot
            .item
            .action
            .as_ref()
            .filter(|_| slot.item.enabled)
            .map_or(Interaction::NONE, |a| ctx.interaction_for_action(a, a11y_node));
        let btn_state = live.with(Interaction::DISABLED, !slot.item.enabled);
        paint_layer_footer_button(&mut ctx.paint, ctx.theme, r, icon_r, icon_name, btn_state);
        ctx.record(kind, r, Some(icon_name));
        ctx.record(ElementKind::Icon, icon_r, Some(icon_name));
        if slot.item.enabled
            && let Some(action) = &slot.item.action
            && let Some(hit) = ctx.push_action_hit(r, action.clone())
        {
            let found = match action {
                UiAction::Layer { action: LayerAction::New { group: false, .. } }
                | UiAction::Invoke { command: CommandId::AddLayer } => Some(&mut hits.new),
                UiAction::Layer { action: LayerAction::DeleteSelected }
                | UiAction::Invoke { command: CommandId::DeleteLayer } => Some(&mut hits.delete),
                _ => None,
            };
            if let Some(found) = found {
                found.get_or_insert(hit);
            }
        }
    }

    let more_ir = place(more_r, Span::Center { size: m.icon.md }, Span::Center { size: m.icon.md });
    let more_icon = "layer-more-small-symbolic";
    paint_layer_footer_button(&mut ctx.paint, ctx.theme, more_r, more_ir, more_icon, Interaction::NONE);
    ctx.record(ElementKind::Button, more_r, Some(more_icon));
    ctx.record(ElementKind::Icon, more_ir, Some(more_icon));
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
