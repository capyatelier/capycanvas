use std::collections::HashMap;
use std::hash::Hash;

use ctk_scene::{Rect, ScrollId, TransformId};

use crate::dispatch::{CaptureAction, DEFAULT_DRAG_SLOP, EventResponse, PointerEvent, PointerPhase};
use crate::motion::ScrollFlingAnim;
use crate::sliders::{ScrollBinding, ScrollKey, slider_thumb_offset};
use crate::text_edit::{ImeEvent, KeyPress};

pub trait Component {
    type Props<'a>;
    type Msg;
    type PaintCtx<'a>;
    type EventCtx<'a>;

    fn paint(&mut self, props: Self::Props<'_>, bounds: Rect, ctx: &mut Self::PaintCtx<'_>);

    fn handle_pointer(
        &mut self,
        event: &PointerEvent,
        ctx: &mut Self::EventCtx<'_>,
    ) -> EventResponse<Self::Msg> {
        let _ = (event, ctx);
        EventResponse::default()
    }

    fn handle_key(
        &mut self,
        key: &KeyPress,
        ctx: &mut Self::EventCtx<'_>,
    ) -> EventResponse<Self::Msg> {
        let _ = (key, ctx);
        EventResponse::default()
    }

    fn handle_ime(
        &mut self,
        ime: &ImeEvent,
        ctx: &mut Self::EventCtx<'_>,
    ) -> EventResponse<Self::Msg> {
        let _ = (ime, ctx);
        EventResponse::default()
    }

    fn cancel_interaction(&mut self, ctx: &mut Self::EventCtx<'_>) -> EventResponse<Self::Msg> {
        let _ = ctx;
        EventResponse::default()
    }

    fn reconcile(&mut self, props: Self::Props<'_>) -> bool {
        let _ = props;
        false
    }

    fn state_revision(&self) -> u64 {
        0
    }
}

pub fn slider_fraction(track: Rect, vertical: bool, pos: [f32; 2]) -> f32 {
    if vertical {
        1.0 - ((pos[1] - track.y) / track.height.max(1.0)).clamp(0.0, 1.0)
    } else {
        ((pos[0] - track.x) / track.width.max(1.0)).clamp(0.0, 1.0)
    }
}

#[derive(Clone, Debug)]
struct ActiveSliderDrag<Id> {
    id: Id,
    transform_id: TransformId,
    track: Rect,
    vertical: bool,
    initial_value: f32,
    optimistic_value: f32,
}

#[derive(Clone, Debug)]
pub struct SliderController<Id: Eq + Hash> {
    active: Option<ActiveSliderDrag<Id>>,
    optimistic: HashMap<Id, (f32, Option<u64>)>,
    revision: u64,
}

impl<Id: Eq + Hash> Default for SliderController<Id> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Id: Eq + Hash> SliderController<Id> {
    pub fn new() -> Self {
        Self {
            active: None,
            optimistic: HashMap::new(),
            revision: 0,
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn value(&self, id: &Id, base: f32) -> f32 {
        self.optimistic.get(id).map_or(base, |(v, _)| *v)
    }

    pub fn optimistic_value(&self, id: &Id) -> Option<f32> {
        self.optimistic.get(id).map(|(v, _)| *v)
    }

    pub fn has_optimistic(&self) -> bool {
        !self.optimistic.is_empty()
    }

    pub fn iter_optimistic(&self) -> impl Iterator<Item = (&Id, f32)> {
        self.optimistic.iter().map(|(k, (v, _))| (k, *v))
    }

    pub fn optimistic_map(&self) -> HashMap<Id, f32>
    where
        Id: Clone,
    {
        self.optimistic
            .iter()
            .map(|(k, (v, _))| (k.clone(), *v))
            .collect()
    }

    pub fn has_active(&self) -> bool {
        self.active.is_some() || self.optimistic.values().any(|(_, seq)| seq.is_some())
    }

    pub fn is_dragging(&self) -> bool {
        self.active.is_some()
    }

    pub fn active_id(&self) -> Option<&Id> {
        self.active.as_ref().map(|a| &a.id)
    }

    pub fn active_drag_info(&self) -> Option<(TransformId, Rect, bool)> {
        self.active
            .as_ref()
            .map(|a| (a.transform_id, a.track, a.vertical))
    }

    pub fn set_value(&mut self, id: Id, value: f32, release_seq: Option<u64>) {
        self.optimistic.insert(id, (value, release_seq));
        self.revision = self.revision.wrapping_add(1);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn begin_drag(
        &mut self,
        id: Id,
        transform_id: TransformId,
        track: Rect,
        vertical: bool,
        initial_value: f32,
        pos: [f32; 2],
        resolve: impl FnOnce(f32) -> (f32, f32),
    ) -> (f32, [f32; 2])
    where
        Id: Clone,
    {
        let frac = slider_fraction(track, vertical, pos);
        let (next, fill) = resolve(frac);
        self.optimistic.insert(id.clone(), (next, None));
        self.active = Some(ActiveSliderDrag {
            id,
            transform_id,
            track,
            vertical,
            initial_value,
            optimistic_value: next,
        });
        self.revision = self.revision.wrapping_add(1);
        (next, slider_thumb_offset(track, vertical, fill))
    }

    pub fn move_drag(
        &mut self,
        pos: [f32; 2],
        resolve: impl FnOnce(&Id, f32, f32) -> (f32, f32),
    ) -> Option<(Id, f32, TransformId, [f32; 2])>
    where
        Id: Clone,
    {
        let active = self.active.as_mut()?;
        let frac = slider_fraction(active.track, active.vertical, pos);
        let (next, fill) = resolve(&active.id, active.optimistic_value, frac);
        if (next - active.optimistic_value).abs() <= 1e-6 {
            return None;
        }
        active.optimistic_value = next;
        let id = active.id.clone();
        let tx = active.transform_id;
        let offset = slider_thumb_offset(active.track, active.vertical, fill);
        self.optimistic.insert(id.clone(), (next, None));
        self.revision = self.revision.wrapping_add(1);
        Some((id, next, tx, offset))
    }

    pub fn end_drag(
        &mut self,
        pos: [f32; 2],
        release_seq: u64,
        resolve: impl FnOnce(&Id, f32, f32) -> (f32, f32),
    ) -> Option<(Id, f32, TransformId)>
    where
        Id: Clone,
    {
        let active = self.active.take()?;
        let frac = slider_fraction(active.track, active.vertical, pos);
        let (next, _) = resolve(&active.id, active.optimistic_value, frac);
        self.optimistic
            .insert(active.id.clone(), (next, Some(release_seq)));
        if (next - active.optimistic_value).abs() > 1e-6 {
            self.revision = self.revision.wrapping_add(1);
        }
        Some((active.id, next, active.transform_id))
    }

    pub fn cancel_drag(&mut self) -> Option<(Id, f32, TransformId)> {
        let active = self.active.take()?;
        self.optimistic.remove(&active.id);
        self.revision = self.revision.wrapping_add(1);
        Some((active.id, active.initial_value, active.transform_id))
    }

    pub fn reconcile(&mut self, acked_action_seq: u64) -> bool {
        let before = self.optimistic.len();
        self.optimistic.retain(|_, (_, release_seq)| {
            release_seq.is_none_or(|seq| acked_action_seq < seq)
        });
        let changed = self.optimistic.len() != before;
        if changed {
            self.revision = self.revision.wrapping_add(1);
        }
        changed
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SliderHit<'a, Id, Meta> {
    pub id: &'a Id,
    pub transform_id: TransformId,
    pub track: Rect,
    pub vertical: bool,
    pub value: f32,
    pub meta: &'a Meta,
}

fn accept_all_sliders<Id>(_: &Id) -> bool {
    true
}

#[derive(Clone, Debug)]
pub struct SliderGroup<Id: Eq + Hash, Meta> {
    controller: SliderController<Id>,
    metas: HashMap<Id, Meta>,
    accepts: fn(&Id) -> bool,
}

impl<Id: Eq + Hash, Meta> Default for SliderGroup<Id, Meta> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Id: Eq + Hash, Meta> SliderGroup<Id, Meta> {
    pub fn new() -> Self {
        Self::with_filter(accept_all_sliders::<Id>)
    }

    pub fn with_filter(accepts: fn(&Id) -> bool) -> Self {
        Self {
            controller: SliderController::new(),
            metas: HashMap::new(),
            accepts,
        }
    }

    pub fn accepts(&self, id: &Id) -> bool {
        (self.accepts)(id)
    }

    pub fn controller(&self) -> &SliderController<Id> {
        &self.controller
    }

    pub fn revision(&self) -> u64 {
        self.controller.revision()
    }

    pub fn has_active(&self) -> bool {
        self.controller.has_active()
    }

    pub fn is_dragging(&self) -> bool {
        self.controller.is_dragging()
    }

    pub fn has_optimistic(&self) -> bool {
        self.controller.has_optimistic()
    }

    pub fn iter_optimistic(&self) -> impl Iterator<Item = (&Id, f32)> {
        self.controller.iter_optimistic()
    }

    pub fn optimistic_value(&self, id: &Id) -> Option<f32> {
        self.controller.optimistic_value(id)
    }

    pub fn set_value<Msg>(
        &mut self,
        id: Id,
        value: f32,
        release_seq: Option<u64>,
        msg: Msg,
    ) -> EventResponse<Msg> {
        self.controller.set_value(id, value, release_seq);
        EventResponse::action(msg)
    }

    pub fn reconcile(&mut self, acked_action_seq: u64) -> bool {
        self.controller.reconcile(acked_action_seq)
    }

    pub fn cancel<Msg>(&mut self, make_msg: impl FnOnce(&Id, f32) -> Msg) -> EventResponse<Msg> {
        let Some((id, initial_value, tx)) = self.controller.cancel_drag() else {
            return EventResponse::default();
        };
        EventResponse::action(make_msg(&id, initial_value))
            .with_release()
            .with_clear_override(tx)
    }

    pub fn handle_pointer<Msg>(
        &mut self,
        event: &PointerEvent,
        hit: Option<SliderHit<'_, Id, Meta>>,
        alloc_seq: impl FnOnce() -> u64,
        mut resolve: impl FnMut(&Meta, f32, f32) -> (f32, f32),
        make_msg: impl FnOnce(&Id, PointerPhase, f32) -> Msg,
    ) -> Option<EventResponse<Msg>>
    where
        Id: Clone,
        Meta: Clone,
    {
        match event.phase {
            PointerPhase::Down => {
                let hit = hit?;
                self.metas.insert(hit.id.clone(), hit.meta.clone());
                let (next, thumb_offset) = self.controller.begin_drag(
                    hit.id.clone(),
                    hit.transform_id,
                    hit.track,
                    hit.vertical,
                    hit.value,
                    event.pos,
                    |frac| resolve(hit.meta, hit.value, frac),
                );
                Some(
                    EventResponse::action(make_msg(hit.id, PointerPhase::Down, next))
                        .with_capture()
                        .with_override(hit.transform_id, thumb_offset),
                )
            }
            PointerPhase::Move => {
                if !self.controller.is_dragging() {
                    return None;
                }
                let metas = &self.metas;
                let mut resp = EventResponse::consumed();
                if let Some((id, next, tx, thumb_offset)) =
                    self.controller.move_drag(event.pos, |id, current, frac| {
                        metas
                            .get(id)
                            .map_or((current, frac), |meta| resolve(meta, current, frac))
                    })
                {
                    resp.messages.push(make_msg(&id, PointerPhase::Move, next));
                    resp.compositor_override = Some((tx, thumb_offset));
                    resp.needs_rebuild = true;
                }
                Some(resp)
            }
            PointerPhase::Up => {
                if !self.controller.is_dragging() {
                    return None;
                }
                let release_seq = alloc_seq();
                let metas = &self.metas;
                let (id, next, tx) =
                    self.controller
                        .end_drag(event.pos, release_seq, |id, current, frac| {
                            metas
                                .get(id)
                                .map_or((current, frac), |meta| resolve(meta, current, frac))
                        })?;
                Some(
                    EventResponse::action(make_msg(&id, PointerPhase::Up, next))
                        .with_release()
                        .with_clear_override(tx),
                )
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                if !self.controller.is_dragging() {
                    return None;
                }
                Some(self.cancel(|id, val| make_msg(id, PointerPhase::Cancel, val)))
            }
        }
    }
}

#[derive(Clone, Debug)]
struct ScrollDragState<Msg> {
    scroll_id: ScrollId,
    transform_id: Option<TransformId>,
    max_scroll_y: f32,
    origin_y: f32,
    start_offset_y: f32,
    last_y: f32,
    last_ns: u64,
    velocity_y: f32,
    moved: bool,
    pending_tap_msg: Option<Msg>,
}

#[derive(Clone, Debug)]
pub struct ScrollView<Msg> {
    key: ScrollKey,
    offset_y: f32,
    built_offset_y: f32,
    rebuild_threshold: f32,
    drag: Option<ScrollDragState<Msg>>,
    revision: u64,
}

pub type ScrollController<Msg> = ScrollView<Msg>;

impl<Msg> ScrollView<Msg> {
    pub fn new(key: ScrollKey) -> Self {
        Self {
            key,
            offset_y: 0.0,
            built_offset_y: 0.0,
            rebuild_threshold: 44.0,
            drag: None,
            revision: 0,
        }
    }

    pub fn key(&self) -> ScrollKey {
        self.key
    }

    pub fn offset_y(&self) -> f32 {
        self.offset_y
    }

    pub fn built_offset_y(&self) -> f32 {
        self.built_offset_y
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn has_active_drag(&self) -> bool {
        self.drag.is_some()
    }

    pub fn active_drag_info(&self) -> Option<(ScrollKey, TransformId, f32, f32, f32, bool)> {
        let drag = self.drag.as_ref()?;
        let tx = drag.transform_id?;
        Some((
            self.key,
            tx,
            drag.origin_y,
            drag.start_offset_y,
            drag.max_scroll_y,
            drag.moved,
        ))
    }

    pub fn sync_offset(&mut self, offset_y: f32, max_scroll_y: Option<f32>) -> bool {
        let clamped = max_scroll_y.map_or(offset_y.max(0.0), |m| offset_y.clamp(0.0, m.max(0.0)));
        self.offset_y = clamped;
        let needs_rebuild = (clamped - self.built_offset_y).abs() >= self.rebuild_threshold;
        if needs_rebuild {
            self.revision = self.revision.wrapping_add(1);
        }
        needs_rebuild
    }

    pub fn on_binding(&mut self, binding: ScrollBinding) {
        self.on_built(binding.scroll_id, binding.transform_id, binding.max_scroll_y);
    }

    pub fn handle_pointer(
        &mut self,
        event: &PointerEvent,
        area: Option<(ScrollId, TransformId, f32)>,
        tap_msg: Option<Msg>,
    ) -> EventResponse<Msg> {
        match event.phase {
            PointerPhase::Down => match (area, tap_msg) {
                (Some((scroll_id, transform_id, max_scroll_y)), msg)
                    if msg.is_none() || max_scroll_y > 0.5 =>
                {
                    self.begin_drag(
                        scroll_id,
                        Some(transform_id),
                        max_scroll_y,
                        event.pos,
                        event.now_ns,
                        msg,
                    )
                }
                (_, Some(msg)) => EventResponse::action(msg),
                _ => EventResponse::default(),
            },
            PointerPhase::Move => self.move_drag(event.pos, event.now_ns),
            PointerPhase::Up => self.end_drag(event.now_ns),
            PointerPhase::Cancel | PointerPhase::Leave => self.cancel_drag(),
        }
    }

    pub fn on_built(&mut self, scroll_id: ScrollId, transform_id: TransformId, max_scroll_y: f32) {
        self.offset_y = self.offset_y.clamp(0.0, max_scroll_y.max(0.0));
        self.built_offset_y = self.offset_y;
        if let Some(drag) = self.drag.as_mut() {
            drag.scroll_id = scroll_id;
            drag.transform_id = Some(transform_id);
            drag.max_scroll_y = max_scroll_y;
        }
    }

    pub fn handle_wheel(
        &mut self,
        delta_y: f32,
        max_scroll_y: f32,
        transform_id: Option<TransformId>,
    ) -> EventResponse<Msg> {
        let mut resp = EventResponse::default();
        resp.consumed = true;
        resp.cancel_scroll_fling = Some(self.key);
        let prev = self.offset_y;
        let next = (prev + delta_y).clamp(0.0, max_scroll_y.max(0.0));
        self.offset_y = next;
        resp.scroll_update = Some((self.key, next));
        if let Some(tx) = transform_id {
            resp.compositor_override = Some((tx, [0.0, -next]));
        }
        if (next - self.built_offset_y).abs() >= self.rebuild_threshold {
            self.revision = self.revision.wrapping_add(1);
            resp.needs_rebuild = true;
        }
        resp
    }

    pub fn begin_drag(
        &mut self,
        scroll_id: ScrollId,
        transform_id: Option<TransformId>,
        max_scroll_y: f32,
        pos: [f32; 2],
        now_ns: u64,
        pending_tap_msg: Option<Msg>,
    ) -> EventResponse<Msg> {
        self.drag = Some(ScrollDragState {
            scroll_id,
            transform_id,
            max_scroll_y,
            origin_y: pos[1],
            start_offset_y: self.offset_y,
            last_y: pos[1],
            last_ns: now_ns,
            velocity_y: 0.0,
            moved: false,
            pending_tap_msg,
        });
        EventResponse {
            consumed: true,
            capture: CaptureAction::Request,
            cancel_scroll_fling: Some(self.key),
            ..Default::default()
        }
    }

    pub fn move_drag(&mut self, pos: [f32; 2], now_ns: u64) -> EventResponse<Msg> {
        let mut resp = EventResponse::default();
        let Some(drag) = self.drag.as_mut() else {
            return resp;
        };
        resp.consumed = true;
        let dy_total = drag.origin_y - pos[1];
        if !drag.moved && dy_total.abs() < DEFAULT_DRAG_SLOP {
            return resp;
        }
        drag.moved = true;
        let dt_s = (now_ns.saturating_sub(drag.last_ns) as f32 / 1_000_000_000.0).max(0.001);
        let inst_v = (drag.last_y - pos[1]) / dt_s;
        drag.velocity_y = drag.velocity_y * 0.4 + inst_v * 0.6;
        drag.last_y = pos[1];
        drag.last_ns = now_ns;
        let next = (drag.start_offset_y + dy_total).clamp(0.0, drag.max_scroll_y.max(0.0));
        self.offset_y = next;
        resp.scroll_update = Some((self.key, next));
        if let Some(tx) = drag.transform_id {
            resp.compositor_override = Some((tx, [0.0, -next]));
        }
        if (next - self.built_offset_y).abs() >= self.rebuild_threshold {
            self.revision = self.revision.wrapping_add(1);
            resp.needs_rebuild = true;
        }
        resp
    }

    pub fn end_drag(&mut self, now_ns: u64) -> EventResponse<Msg> {
        let mut resp = EventResponse::default();
        let Some(drag) = self.drag.take() else {
            return resp;
        };
        resp.consumed = true;
        resp.capture = CaptureAction::Release;
        if let Some(tx) = drag.transform_id {
            resp.clear_compositor_override = Some(tx);
        }
        if !drag.moved {
            if let Some(msg) = drag.pending_tap_msg {
                resp.messages.push(msg);
                resp.needs_rebuild = true;
            }
        } else {
            if drag.velocity_y.abs() >= 30.0 && drag.max_scroll_y > 0.0 {
                if let Some(tx) = drag.transform_id {
                    resp.start_scroll_fling = Some(ScrollFlingAnim {
                        key: self.key,
                        scroll_id: drag.scroll_id,
                        transform: tx,
                        offset_y: self.offset_y,
                        velocity_y: drag.velocity_y.clamp(-4000.0, 4000.0),
                        max_scroll_y: drag.max_scroll_y,
                        last_ns: now_ns,
                    });
                }
            }
            self.revision = self.revision.wrapping_add(1);
            resp.needs_rebuild = true;
        }
        resp
    }

    pub fn cancel_drag(&mut self) -> EventResponse<Msg> {
        let mut resp = EventResponse::default();
        let Some(drag) = self.drag.take() else {
            return resp;
        };
        resp.consumed = true;
        resp.capture = CaptureAction::Release;
        if let Some(tx) = drag.transform_id {
            resp.clear_compositor_override = Some(tx);
        }
        resp
    }
}
