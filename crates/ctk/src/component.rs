use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::Hash;

use accesskit::{ActionRequest, Node, NodeId, TreeUpdate};
use ctk_scene::{Rect, ScrollId, ScrollOffset, TransformId};

use crate::a11y::{NodeOwners, TreeBuilder};
use crate::dispatch::{
    CaptureAction, DEFAULT_DRAG_SLOP, EventResponse, InputDispatcher, PointerEvent, PointerPhase,
    ScrollInput,
};
use crate::hit::{OwnedHits, RoutedHit};
use crate::motion::ScrollFlingAnim;
use crate::retained::{
    RetainedSubtree, SpliceOffsets, SubtreeBuilder, SubtreeCache, SubtreeSpliceTarget,
};
use crate::sliders::{ScrollBinding, ScrollAreaKey, slider_thumb_offset};
use crate::text_edit::{ImeEvent, KeyPress};

#[derive(Clone, Copy, Debug)]
pub enum ComponentInput<'a> {
    Pointer(&'a PointerEvent),
    Scroll(&'a ScrollInput),
    Key(&'a KeyPress),
    Ime(&'a ImeEvent),
}

pub trait Component {
    type Key: Eq + Hash + Clone;
    type Ctx<'a>;
    type Target;
    type Msg;

    fn key(&self) -> Self::Key;

    fn visible(&self, _ctx: &Self::Ctx<'_>) -> bool {
        true
    }

    fn translation(&self, _ctx: &Self::Ctx<'_>) -> [f32; 2] {
        [0.0, 0.0]
    }

    fn fingerprint(&self, ctx: &Self::Ctx<'_>) -> u64;

    fn build(&mut self, ctx: &Self::Ctx<'_>, out: &mut SubtreeBuilder<Self::Target, Self::Key>);

    fn accessibility(&self, _ctx: &Self::Ctx<'_>, _tree: &mut TreeBuilder<Self::Key>) {}

    fn handle(
        &mut self,
        _ctx: &mut Self::Ctx<'_>,
        _hit: Option<&RoutedHit<Self::Target, Self::Key>>,
        _hit_rect: Rect,
        _input: ComponentInput<'_>,
    ) -> EventResponse<Self::Msg> {
        EventResponse::ignored()
    }

    fn accessibility_action(
        &mut self,
        _ctx: &mut Self::Ctx<'_>,
        _req: &ActionRequest,
    ) -> Option<EventResponse<Self::Msg>> {
        None
    }
}

type ComponentHit<C> = (RoutedHit<<C as Component>::Target, <C as Component>::Key>, Rect);

pub struct Components<C: Component> {
    entries: Vec<C>,
    index: HashMap<C::Key, usize>,
    caches: HashMap<C::Key, SubtreeCache<u64, C::Target, C::Key>>,
    dispatcher: InputDispatcher<C::Key>,
    a11y_owners: RefCell<NodeOwners<C::Key>>,
}

impl<C: Component> Default for Components<C> {
    fn default() -> Self {
        Self::new()
    }
}

impl<C: Component> Components<C> {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            index: HashMap::new(),
            caches: HashMap::new(),
            dispatcher: InputDispatcher::new(),
            a11y_owners: RefCell::new(NodeOwners::default()),
        }
    }

    pub fn push(&mut self, component: C) {
        let key = component.key();
        if let Some(&idx) = self.index.get(&key) {
            self.entries[idx] = component;
        } else {
            let idx = self.entries.len();
            self.entries.push(component);
            self.index.insert(key, idx);
        }
    }

    pub fn sync_order(&mut self, keys: &[C::Key], mut create: impl FnMut(&C::Key) -> C) {
        if self.entries.len() == keys.len()
            && self
                .entries
                .iter()
                .zip(keys.iter())
                .all(|(entry, key)| entry.key() == *key)
        {
            return;
        }
        let mut existing: HashMap<C::Key, C> =
            self.entries.drain(..).map(|entry| (entry.key(), entry)).collect();
        self.index.clear();
        for key in keys {
            if self.index.contains_key(key) {
                continue;
            }
            let component = existing.remove(key).unwrap_or_else(|| create(key));
            let idx = self.entries.len();
            self.entries.push(component);
            self.index.insert(key.clone(), idx);
        }
        self.caches.retain(|key, _| self.index.contains_key(key));
    }

    pub fn get(&self, key: &C::Key) -> Option<&C> {
        self.index.get(key).map(|&idx| &self.entries[idx])
    }

    pub fn iter(&self) -> std::slice::Iter<'_, C> {
        self.entries.iter()
    }

    pub fn revision(&self, key: &C::Key) -> Option<u64> {
        self.caches.get(key).map(|cache| cache.subtree.revision)
    }

    pub fn has_capture(&self) -> bool {
        self.dispatcher.has_capture()
    }

    pub fn captured_owner(&self) -> Option<C::Key> {
        self.dispatcher.captured_owner()
    }

    pub fn a11y_owner_of(&self, node: NodeId) -> Option<C::Key> {
        self.a11y_owners.borrow().owner_of(node)
    }

    pub fn build_scene<'p>(
        &mut self,
        ctx: &C::Ctx<'p>,
        viewport: [f32; 2],
        scale: f32,
        target: &mut SubtreeSpliceTarget<'_, C::Target, C::Key>,
        rebase_target: impl FnMut(&C::Target, f32, f32, ScrollOffset) -> C::Target,
    ) {
        self.build_scene_with(ctx, viewport, scale, target, rebase_target, |_, _, _, _| {});
    }

    pub fn build_scene_with<'p>(
        &mut self,
        ctx: &C::Ctx<'p>,
        viewport: [f32; 2],
        scale: f32,
        target: &mut SubtreeSpliceTarget<'_, C::Target, C::Key>,
        mut rebase_target: impl FnMut(&C::Target, f32, f32, ScrollOffset) -> C::Target,
        mut on_spliced: impl FnMut(
            &C,
            &RetainedSubtree<C::Target, C::Key>,
            [f32; 2],
            SpliceOffsets,
        ),
    ) {
        for component in &mut self.entries {
            if !component.visible(ctx) {
                continue;
            }
            let key = component.key();
            let fp = component.fingerprint(ctx);
            let cache = self.caches.entry(key.clone()).or_default();
            let subtree = cache.ensure_built(fp, false, |next_rev| {
                let mut builder = SubtreeBuilder::new(viewport, scale);
                component.build(ctx, &mut builder);
                builder.finish_owned(next_rev, key.clone())
            });
            let translation = component.translation(ctx);
            let offsets =
                subtree.splice_into(translation, target, &mut rebase_target, |_| key.clone());
            on_spliced(&*component, subtree, translation, offsets);
        }
    }

    pub fn build_accessibility<'p>(
        &self,
        ctx: &C::Ctx<'p>,
        mut tree: TreeBuilder<C::Key>,
        root_node: Node,
    ) -> TreeUpdate {
        for component in &self.entries {
            let key = component.key();
            tree.emit_keyed(key, |builder| component.accessibility(ctx, builder));
        }
        let built = tree.finish(root_node);
        *self.a11y_owners.borrow_mut() = built.owners;
        built.update
    }

    pub fn route_pointer<'p>(
        &mut self,
        ctx: &mut C::Ctx<'p>,
        hits: &OwnedHits<C::Target, C::Key>,
        event: PointerEvent,
    ) -> EventResponse<C::Msg>
    where
        C::Target: Clone,
    {
        let hit = (event.phase == PointerPhase::Down)
            .then(|| {
                hits.hit_test_owned(event.pos).map(|(_, owner, target, rect)| {
                    (
                        RoutedHit {
                            owner,
                            target: target.clone(),
                        },
                        rect,
                    )
                })
            })
            .flatten();
        self.route_pointer_with_hit(ctx, event, hit)
    }

    pub fn route_pointer_with_hit<'p>(
        &mut self,
        ctx: &mut C::Ctx<'p>,
        event: PointerEvent,
        hit: Option<ComponentHit<C>>,
    ) -> EventResponse<C::Msg> {
        let entries = &mut self.entries;
        let index = &self.index;
        let hit_ref = hit.as_ref();
        self.dispatcher.dispatch_pointer(
            event,
            |_| hit_ref.map(|(routed, _)| routed.owner.clone()),
            |owner, ev| {
                let Some(&idx) = index.get(&owner) else {
                    return EventResponse::ignored();
                };
                let (routed, rect) = if ev.phase == PointerPhase::Down {
                    hit_ref.map_or((None, Rect::ZERO), |(r, rect)| (Some(r), *rect))
                } else {
                    (None, Rect::ZERO)
                };
                entries[idx].handle(ctx, routed, rect, ComponentInput::Pointer(ev))
            },
        )
    }

    pub fn route_input<'p>(
        &mut self,
        key: &C::Key,
        ctx: &mut C::Ctx<'p>,
        hit: Option<&RoutedHit<C::Target, C::Key>>,
        hit_rect: Rect,
        input: ComponentInput<'_>,
    ) -> EventResponse<C::Msg> {
        let Some(&idx) = self.index.get(key) else {
            return EventResponse::ignored();
        };
        self.entries[idx].handle(ctx, hit, hit_rect, input)
    }

    pub fn cancel_capture<'p>(
        &mut self,
        ctx: &mut C::Ctx<'p>,
        event: &PointerEvent,
    ) -> EventResponse<C::Msg> {
        let entries = &mut self.entries;
        let index = &self.index;
        self.dispatcher.cancel_active(|owner| {
            let Some(&idx) = index.get(&owner) else {
                return EventResponse::ignored();
            };
            entries[idx].handle(ctx, None, Rect::ZERO, ComponentInput::Pointer(event))
        })
    }

    pub fn route_accessibility_action<'p>(
        &mut self,
        ctx: &mut C::Ctx<'p>,
        req: &ActionRequest,
    ) -> Option<EventResponse<C::Msg>> {
        if let Some(key) = self.a11y_owners.get_mut().owner_of(req.target_node) {
            let &idx = self.index.get(&key)?;
            return self.entries[idx].accessibility_action(ctx, req);
        }
        self.entries
            .iter_mut()
            .find_map(|component| component.accessibility_action(ctx, req))
    }
}

pub(crate) fn slider_fraction(track: Rect, vertical: bool, pos: [f32; 2]) -> f32 {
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
    pub(crate) fn new() -> Self {
        Self {
            active: None,
            optimistic: HashMap::new(),
            revision: 0,
        }
    }

    fn revision(&self) -> u64 {
        self.revision
    }

    fn optimistic_value(&self, id: &Id) -> Option<f32> {
        self.optimistic.get(id).map(|(v, _)| *v)
    }

    pub fn has_optimistic(&self) -> bool {
        !self.optimistic.is_empty()
    }

    pub fn iter_optimistic(&self) -> impl Iterator<Item = (&Id, f32)> {
        self.optimistic.iter().map(|(k, (v, _))| (k, *v))
    }

    pub(crate) fn has_active(&self) -> bool {
        self.active.is_some() || self.optimistic.values().any(|(_, seq)| seq.is_some())
    }

    pub(crate) fn is_dragging(&self) -> bool {
        self.active.is_some()
    }

    pub fn active_drag_info(&self) -> Option<(TransformId, Rect, bool)> {
        self.active
            .as_ref()
            .map(|a| (a.transform_id, a.track, a.vertical))
    }

    fn set_value(&mut self, id: Id, value: f32, release_seq: Option<u64>) {
        self.optimistic.insert(id, (value, release_seq));
        self.revision = self.revision.wrapping_add(1);
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn begin_drag(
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

    pub(crate) fn move_drag(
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

    pub(crate) fn end_drag(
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

    pub(crate) fn cancel_drag(&mut self) -> Option<(Id, f32, TransformId)> {
        let active = self.active.take()?;
        self.optimistic.remove(&active.id);
        self.revision = self.revision.wrapping_add(1);
        Some((active.id, active.initial_value, active.transform_id))
    }

    pub(crate) fn reconcile(&mut self, acked_action_seq: u64) -> bool {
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
    fn new() -> Self {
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
    key: ScrollAreaKey,
    offset_y: f32,
    built_offset_y: f32,
    rebuild_threshold: f32,
    drag: Option<ScrollDragState<Msg>>,
    revision: u64,
}

pub type ScrollController<Msg> = ScrollView<Msg>;

impl<Msg> ScrollView<Msg> {
    pub fn new(key: ScrollAreaKey) -> Self {
        Self {
            key,
            offset_y: 0.0,
            built_offset_y: 0.0,
            rebuild_threshold: 44.0,
            drag: None,
            revision: 0,
        }
    }

    pub fn key(&self) -> ScrollAreaKey {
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

    pub fn active_drag_info(&self) -> Option<(ScrollAreaKey, TransformId, f32, f32, f32, bool)> {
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

    fn on_built(&mut self, scroll_id: ScrollId, transform_id: TransformId, max_scroll_y: f32) {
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

    pub(crate) fn begin_drag(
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

    pub(crate) fn move_drag(&mut self, pos: [f32; 2], now_ns: u64) -> EventResponse<Msg> {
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

    pub(crate) fn end_drag(&mut self, now_ns: u64) -> EventResponse<Msg> {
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
