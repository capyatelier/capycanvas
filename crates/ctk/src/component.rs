use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::Hash;

use accesskit::{ActionRequest, Node, NodeId, TreeUpdate};
use ctk_scene::{Rect, ScrollId, TransformId};

use crate::a11y::{NodeOwners, TreeBuilder};
use crate::dispatch::{
    CaptureAction, DEFAULT_DRAG_SLOP, Effect, EventResponse, InputDispatcher, PointerEvent, PointerPhase,
    ScrollInput,
};
use crate::hit::{OwnedHits, RoutedHit};
use crate::interaction::{Interaction, InteractionSnapshot};
use crate::motion::{DirectGestureBinding, ScrollFlingAnim};
use crate::retained::{
    RetainedSubtree, SubtreeBuilder, SubtreeCache, SubtreeSpliceTarget,
};
use crate::sliders::{ScrollBinding, ScrollAreaKey, slider_thumb_offset};
use crate::text_edit::{ImeEvent, KeyPress};

#[derive(Clone, Copy, Debug)]
pub enum ComponentInput<'a> {
    Pointer(&'a PointerEvent, Interaction),
    Scroll(&'a ScrollInput),
    Key(&'a KeyPress),
    Ime(&'a ImeEvent),
}

pub trait Component {
    type Key: Eq + Hash + Clone;
    type BuildCtx<'a>;
    type EventCtx<'a>;
    type Target;
    type Msg;

    fn key(&self) -> Self::Key;

    fn visible(&self, _ctx: &Self::BuildCtx<'_>) -> bool {
        true
    }

    fn translation(&self, _ctx: &Self::BuildCtx<'_>) -> [f32; 2] {
        [0.0, 0.0]
    }

    fn fingerprint(&self, ctx: &Self::BuildCtx<'_>) -> u64;

    fn build(&mut self, ctx: &Self::BuildCtx<'_>, out: &mut SubtreeBuilder<Self::Target, Self::Key>);

    fn accessibility(&self, _ctx: &Self::BuildCtx<'_>, _tree: &mut TreeBuilder<Self::Key>) {}

    fn handle(
        &mut self,
        _ctx: &mut Self::EventCtx<'_>,
        _hit: Option<&RoutedHit<Self::Target, Self::Key>>,
        _hit_rect: Rect,
        _input: ComponentInput<'_>,
    ) -> EventResponse<Self::Msg> {
        EventResponse::ignored()
    }

    fn accessibility_action(
        &mut self,
        _ctx: &mut Self::EventCtx<'_>,
        _req: &ActionRequest,
    ) -> Option<EventResponse<Self::Msg>> {
        None
    }
}

type ComponentHit<C> = (RoutedHit<<C as Component>::Target, <C as Component>::Key>, Rect);

struct InteractionState<K, T> {
    hovered: Option<(K, T)>,
    pressed: Option<(K, T)>,
    focused_node: Option<NodeId>,
    focus_visible: bool,
    owner_revs: HashMap<K, u64>,
}

impl<K, T> Default for InteractionState<K, T> {
    fn default() -> Self {
        Self {
            hovered: None,
            pressed: None,
            focused_node: None,
            focus_visible: false,
            owner_revs: HashMap::new(),
        }
    }
}

impl<K: Eq + Hash + Clone, T> InteractionState<K, T> {
    fn bump_owner(&mut self, key: &K) {
        let rev = self.owner_revs.entry(key.clone()).or_insert(0);
        *rev = rev.wrapping_add(1);
    }

    fn owner_rev(&self, key: &K) -> u64 {
        self.owner_revs.get(key).copied().unwrap_or(0)
    }

    fn set_hovered(&mut self, next: Option<(K, T)>) -> bool
    where
        T: PartialEq,
    {
        if self.hovered == next {
            return false;
        }
        if let Some((old, _)) = self.hovered.as_ref().map(|(k, _)| (k.clone(), ())) {
            self.bump_owner(&old);
        }
        if let Some((new_key, _)) = next.as_ref() {
            let same = self.hovered.as_ref().is_some_and(|(old, _)| old == new_key);
            if !same {
                self.bump_owner(new_key);
            }
        }
        self.hovered = next;
        true
    }

    fn clear_hovered(&mut self) -> bool {
        if let Some((old, _)) = self.hovered.take() {
            self.bump_owner(&old);
            true
        } else {
            false
        }
    }

    fn set_pressed(&mut self, next: Option<(K, T)>) -> bool
    where
        T: PartialEq,
    {
        if self.pressed == next {
            return false;
        }
        if let Some(old) = self.pressed.as_ref().map(|(k, _)| k.clone()) {
            self.bump_owner(&old);
        }
        if let Some((new_key, _)) = next.as_ref() {
            let same = self.pressed.as_ref().is_some_and(|(old, _)| old == new_key);
            if !same {
                self.bump_owner(new_key);
            }
        }
        self.pressed = next;
        true
    }

    fn take_pressed(&mut self) -> Option<(K, T)> {
        let prev = self.pressed.take()?;
        self.bump_owner(&prev.0);
        Some(prev)
    }

    fn set_focus(&mut self, node: Option<NodeId>, visible: Option<bool>, prev_owner: Option<K>, next_owner: Option<K>) -> bool {
        let next_visible = visible.unwrap_or(self.focus_visible);
        if self.focused_node == node && self.focus_visible == next_visible {
            return false;
        }
        if let Some(ref prev) = prev_owner {
            self.bump_owner(prev);
        }
        if let Some(ref next) = next_owner && prev_owner.as_ref() != Some(next) {
            self.bump_owner(next);
        }
        self.focused_node = node;
        self.focus_visible = next_visible;
        true
    }

    fn snapshot(&self) -> InteractionSnapshot<K, T>
    where
        T: Clone,
    {
        InteractionSnapshot {
            hovered: self.hovered.clone(),
            pressed: self.pressed.clone(),
            focused_node: self.focused_node,
            focus_visible: self.focus_visible,
        }
    }
}

pub struct Components<C: Component> {
    entries: Vec<C>,
    index: HashMap<C::Key, usize>,
    caches: HashMap<C::Key, SubtreeCache<(u64, u64), C::Target, C::Key>>,
    dispatcher: InputDispatcher<C::Key>,
    interaction: InteractionState<C::Key, C::Target>,
    a11y_owners: RefCell<NodeOwners<C::Key>>,
    declares_a11y: bool,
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
            interaction: InteractionState::default(),
            a11y_owners: RefCell::new(NodeOwners::default()),
            declares_a11y: true,
        }
    }

    pub fn set_accessibility_active(&mut self, active: bool) -> bool {
        self.declares_a11y = active;
        active
            && self
                .caches
                .values()
                .any(|cache| cache.last_visible && !cache.subtree.declares_a11y())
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
        self.interaction.owner_revs.retain(|key, _| self.index.contains_key(key));
        if self
            .interaction
            .hovered
            .as_ref()
            .is_some_and(|(k, _)| !self.index.contains_key(k))
        {
            self.interaction.clear_hovered();
        }
        if self
            .interaction
            .pressed
            .as_ref()
            .is_some_and(|(k, _)| !self.index.contains_key(k))
        {
            self.interaction.take_pressed();
        }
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

    pub fn hovered(&self) -> Option<&(C::Key, C::Target)> {
        self.interaction.hovered.as_ref()
    }

    pub fn pressed(&self) -> Option<&(C::Key, C::Target)> {
        self.interaction.pressed.as_ref()
    }

    pub fn focused_node(&self) -> Option<NodeId> {
        self.interaction.focused_node
    }

    pub fn focus_visible(&self) -> bool {
        self.interaction.focus_visible
    }

    pub fn focused_owner(&self) -> Option<C::Key> {
        self.interaction
            .focused_node
            .and_then(|id| self.a11y_owners.borrow().owner_of(id))
    }

    pub fn set_focus(&mut self, node: Option<NodeId>) -> bool {
        let prev_owner = self.focused_owner();
        let next_owner = node.and_then(|id| self.a11y_owners.borrow().owner_of(id));
        self.interaction.set_focus(node, None, prev_owner, next_owner)
    }

    pub fn set_focus_with_modality(&mut self, node: Option<NodeId>, visible: bool) -> bool {
        let prev_owner = self.focused_owner();
        let next_owner = node.and_then(|id| self.a11y_owners.borrow().owner_of(id));
        self.interaction.set_focus(node, Some(visible), prev_owner, next_owner)
    }

    pub fn set_focus_visible(&mut self, visible: bool) -> bool {
        let owner = self.focused_owner();
        self.interaction.set_focus(self.interaction.focused_node, Some(visible), owner.clone(), owner)
    }

    pub fn interaction_snapshot(&self) -> InteractionSnapshot<C::Key, C::Target>
    where
        C::Target: Clone,
    {
        self.interaction.snapshot()
    }

    pub fn interaction(&self, key: &C::Key) -> Interaction {
        let mut state = Interaction::NONE;
        if self.interaction.hovered.as_ref().is_some_and(|(k, _)| k == key) {
            state.insert(Interaction::HOVER);
        }
        if self.interaction.pressed.as_ref().is_some_and(|(k, _)| k == key) {
            state.insert(Interaction::PRESSED);
        }
        if self.focused_owner().as_ref() == Some(key) {
            state.insert(Interaction::FOCUSED);
            if self.interaction.focus_visible {
                state.insert(Interaction::FOCUS_VISIBLE);
            }
        }
        state
    }

    pub fn target_interaction(&self, key: &C::Key, target: &C::Target) -> Interaction
    where
        C::Target: PartialEq,
    {
        let mut state = Interaction::NONE;
        if self
            .interaction
            .hovered
            .as_ref()
            .is_some_and(|(k, t)| k == key && t == target)
        {
            state.insert(Interaction::HOVER);
        }
        if self
            .interaction
            .pressed
            .as_ref()
            .is_some_and(|(k, t)| k == key && t == target)
        {
            state.insert(Interaction::PRESSED);
        }
        state
    }

    pub fn route_hover(&mut self, hit: Option<(C::Key, C::Target)>) -> bool
    where
        C::Target: PartialEq,
    {
        if self.dispatcher.has_capture() {
            return false;
        }
        self.set_hover(hit)
    }

    pub fn set_hover(&mut self, hit: Option<(C::Key, C::Target)>) -> bool
    where
        C::Target: PartialEq,
    {
        self.interaction.set_hovered(hit)
    }

    pub fn clear_hover_for(&mut self, key: &C::Key) -> bool {
        self.clear_hover_if(|k, _| k == key)
    }

    pub fn clear_hover_if(&mut self, pred: impl Fn(&C::Key, &C::Target) -> bool) -> bool {
        if self.interaction.hovered.as_ref().is_some_and(|(k, t)| pred(k, t)) {
            self.interaction.clear_hovered()
        } else {
            false
        }
    }

    pub fn clear_interaction_if(&mut self, pred: impl Fn(&C::Key, &C::Target) -> bool) -> bool {
        let mut changed = self.clear_hover_if(&pred);
        if self.interaction.pressed.as_ref().is_some_and(|(k, t)| pred(k, t)) {
            self.interaction.take_pressed();
            changed = true;
        }
        changed
    }

    pub fn build_scene<'p>(
        &mut self,
        ctx: &C::BuildCtx<'p>,
        viewport: [f32; 2],
        scale: f32,
        target: &mut SubtreeSpliceTarget<'_, C::Target, C::Key>,
    ) where
        C::Target: Clone,
    {
        self.build_scene_with(ctx, viewport, scale, target, |_, _, _| {});
    }

    pub fn build_scene_with<'p>(
        &mut self,
        ctx: &C::BuildCtx<'p>,
        viewport: [f32; 2],
        scale: f32,
        target: &mut SubtreeSpliceTarget<'_, C::Target, C::Key>,
        mut on_spliced: impl FnMut(&C, &RetainedSubtree<C::Target, C::Key>, [f32; 2]),
    ) where
        C::Target: Clone,
    {
        for cache in self.caches.values_mut() {
            cache.last_visible = false;
        }
        let declares_a11y = self.declares_a11y;
        let interaction = &self.interaction;
        for component in &mut self.entries {
            if !component.visible(ctx) {
                continue;
            }
            let key = component.key();
            let fp = component.fingerprint(ctx);
            let translation = component.translation(ctx);
            let cache = self.caches.entry(key.clone()).or_default();
            let interaction_fp = if cache.subtree.used_interaction() {
                let mut h = interaction.owner_rev(&key);
                for hit_owner in cache.subtree.distinct_hit_owners() {
                    if hit_owner != &key {
                        h = h.wrapping_mul(0x1000_0000_01b3) ^ interaction.owner_rev(hit_owner);
                    }
                }
                h
            } else {
                0
            };
            cache.last_visible = true;
            cache.last_translation = translation;
            let missing_a11y = declares_a11y && !cache.subtree.declares_a11y();
            let subtree = cache.ensure_built((fp, interaction_fp), missing_a11y, |next_rev| {
                let mut builder = SubtreeBuilder::new(viewport, scale, declares_a11y, interaction.snapshot());
                component.build(ctx, &mut builder);
                builder.finish_owned(next_rev, key.clone())
            });
            let _ = subtree.splice_into(translation, target, |_| key.clone());
            on_spliced(&*component, subtree, translation);
        }
    }

    pub fn build_accessibility<'p>(
        &self,
        ctx: &C::BuildCtx<'p>,
        mut tree: TreeBuilder<C::Key>,
        root_node: Node,
    ) -> TreeUpdate {
        if let Some(focus) = self.interaction.focused_node {
            tree = tree.with_requested_focus(Some(focus));
        }
        for component in &self.entries {
            let key = component.key();
            let cached = self.caches.get(&key);
            tree.emit_keyed(key, |builder| {
                if let Some(cache) = cached
                    && cache.last_visible
                    && cache.subtree.has_declared_a11y()
                {
                    cache.subtree.emit_declared_a11y(cache.last_translation, builder);
                }
                component.accessibility(ctx, builder);
                builder.flush_deferred();
            });
        }
        let built = tree.finish(root_node);
        *self.a11y_owners.borrow_mut() = built.owners;
        built.update
    }

    pub fn route_pointer<'p>(
        &mut self,
        ctx: &mut C::EventCtx<'p>,
        hits: &OwnedHits<C::Target, C::Key>,
        event: PointerEvent,
    ) -> EventResponse<C::Msg>
    where
        C::Target: Clone + PartialEq,
    {
        if event.phase == PointerPhase::Move && !self.dispatcher.has_capture() {
            let next = hits
                .hit_test_owned(event.pos)
                .map(|(_, owner, target, _)| (owner, target.clone()));
            self.route_hover(next);
            return EventResponse::ignored();
        }
        let hit = matches!(
            event.phase,
            PointerPhase::Down | PointerPhase::Move | PointerPhase::Up
        )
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
        ctx: &mut C::EventCtx<'p>,
        event: PointerEvent,
        hit: Option<ComponentHit<C>>,
    ) -> EventResponse<C::Msg>
    where
        C::Target: Clone + PartialEq,
    {
        if event.phase == PointerPhase::Leave {
            self.interaction.clear_hovered();
        }
        if event.phase == PointerPhase::Down {
            let owner = self.focused_owner();
            self.interaction.set_focus(self.interaction.focused_node, Some(false), owner.clone(), owner);
        }
        let entries = &mut self.entries;
        let index = &self.index;
        let interaction = &mut self.interaction;
        let hit_ref = hit.as_ref();
        let resp = self.dispatcher.dispatch_pointer(
            event,
            |_| hit_ref.map(|(routed, _)| routed.owner.clone()),
            |owner, ev| {
                let Some(&idx) = index.get(&owner) else {
                    return EventResponse::ignored();
                };
                let is_touch = ev.source.is_touch();
                match ev.phase {
                    PointerPhase::Down => {
                        let pair = hit_ref.map(|(r, _)| (r.owner.clone(), r.target.clone()));
                        if is_touch {
                            interaction.clear_hovered();
                        } else {
                            interaction.set_hovered(pair.clone());
                        }
                        interaction.set_pressed(pair);
                        let (routed, rect) =
                            hit_ref.map_or((None, Rect::ZERO), |(r, rect)| (Some(r), *rect));
                        let state = Interaction::PRESSED.with(Interaction::HOVER, !is_touch);
                        entries[idx].handle(
                            ctx,
                            routed,
                            rect,
                            ComponentInput::Pointer(ev, state),
                        )
                    }
                    PointerPhase::Move => {
                        let over = interaction.pressed.as_ref().is_some_and(|(pk, pt)| {
                            hit_ref.is_some_and(|(r, _)| r.owner == *pk && r.target == *pt)
                        });
                        if is_touch {
                            interaction.clear_hovered();
                        } else {
                            interaction.set_hovered(over.then(|| interaction.pressed.clone()).flatten());
                        }
                        let pressed_routed = interaction.pressed.as_ref().map(|(k, t)| RoutedHit {
                            owner: k.clone(),
                            target: t.clone(),
                        });
                        let state = Interaction::PRESSED.with(Interaction::HOVER, over && !is_touch);
                        entries[idx].handle(
                            ctx,
                            pressed_routed.as_ref(),
                            Rect::ZERO,
                            ComponentInput::Pointer(ev, state),
                        )
                    }
                    PointerPhase::Up => {
                        let over = interaction.pressed.as_ref().is_some_and(|(pk, pt)| {
                            hit_ref.is_some_and(|(r, _)| r.owner == *pk && r.target == *pt)
                        });
                        if is_touch {
                            interaction.clear_hovered();
                        } else {
                            interaction.set_hovered(over.then(|| interaction.pressed.clone()).flatten());
                        }
                        let pressed_routed = interaction.take_pressed().map(|(k, t)| RoutedHit {
                            owner: k,
                            target: t,
                        });
                        let state = Interaction::PRESSED.with(Interaction::HOVER, over);
                        entries[idx].handle(
                            ctx,
                            pressed_routed.as_ref(),
                            Rect::ZERO,
                            ComponentInput::Pointer(ev, state),
                        )
                    }
                    PointerPhase::Cancel | PointerPhase::Leave => {
                        let pressed_routed = interaction.take_pressed().map(|(k, t)| RoutedHit {
                            owner: k,
                            target: t,
                        });
                        entries[idx].handle(
                            ctx,
                            pressed_routed.as_ref(),
                            Rect::ZERO,
                            ComponentInput::Pointer(ev, Interaction::PRESSED),
                        )
                    }
                }
            },
        );
        if !self.dispatcher.has_capture() {
            self.interaction.take_pressed();
        }
        if let Some(node) = resp.focus {
            self.set_focus_with_modality(Some(node), false);
        }
        resp
    }

    pub fn route_input<'p>(
        &mut self,
        key: &C::Key,
        ctx: &mut C::EventCtx<'p>,
        hit: Option<&RoutedHit<C::Target, C::Key>>,
        hit_rect: Rect,
        input: ComponentInput<'_>,
    ) -> EventResponse<C::Msg> {
        let Some(&idx) = self.index.get(key) else {
            return EventResponse::ignored();
        };
        let is_key = matches!(input, ComponentInput::Key(_));
        let resp = self.entries[idx].handle(ctx, hit, hit_rect, input);
        if let Some(node) = resp.focus {
            self.set_focus_with_modality(Some(node), is_key);
        }
        resp
    }

    pub fn cancel_capture<'p>(
        &mut self,
        ctx: &mut C::EventCtx<'p>,
        event: &PointerEvent,
    ) -> EventResponse<C::Msg> {
        if event.phase == PointerPhase::Leave {
            self.interaction.clear_hovered();
        }
        let entries = &mut self.entries;
        let index = &self.index;
        let interaction = &mut self.interaction;
        let resp = self.dispatcher.cancel_active(|owner| {
            let Some(&idx) = index.get(&owner) else {
                return EventResponse::ignored();
            };
            let pressed_routed = interaction.take_pressed().map(|(k, t)| RoutedHit {
                owner: k,
                target: t,
            });
            entries[idx].handle(
                ctx,
                pressed_routed.as_ref(),
                Rect::ZERO,
                ComponentInput::Pointer(event, Interaction::PRESSED),
            )
        });
        self.interaction.take_pressed();
        if let Some(node) = resp.focus {
            self.set_focus(Some(node));
        }
        resp
    }

    pub fn route_accessibility_action<'p>(
        &mut self,
        ctx: &mut C::EventCtx<'p>,
        req: &ActionRequest,
    ) -> Option<EventResponse<C::Msg>> {
        if req.action == accesskit::Action::Focus {
            self.set_focus_with_modality(Some(req.target_node), true);
            let mut resp = EventResponse::consumed();
            resp.a11y_changed = true;
            resp.needs_rebuild = true;
            return Some(resp);
        }
        let resp = if let Some(key) = self.a11y_owners.get_mut().owner_of(req.target_node) {
            let &idx = self.index.get(&key)?;
            self.entries[idx].accessibility_action(ctx, req)
        } else {
            self.entries
                .iter_mut()
                .find_map(|component| component.accessibility_action(ctx, req))
        };
        if let Some(ref r) = resp
            && let Some(node) = r.focus
        {
            self.set_focus_with_modality(Some(node), true);
        }
        resp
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

    pub fn direct_gesture(&self) -> Option<DirectGestureBinding> {
        self.active.as_ref().map(|a| DirectGestureBinding::SliderThumb {
            transform_id: a.transform_id,
            track: a.track,
            vertical: a.vertical,
        })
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

    pub fn direct_gesture(&self) -> Option<DirectGestureBinding> {
        self.controller.direct_gesture()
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
            .with_effect(Effect::ClearOverride(tx))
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
                        .with_effect(Effect::OverrideTransform(hit.transform_id, thumb_offset)),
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
                    resp.effects.push(Effect::OverrideTransform(tx, thumb_offset));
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
                        .with_effect(Effect::ClearOverride(tx)),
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

    pub fn direct_gesture(&self) -> Option<DirectGestureBinding> {
        let drag = self.drag.as_ref()?;
        let transform_id = drag.transform_id?;
        Some(DirectGestureBinding::Scroll {
            key: self.key,
            transform_id,
            origin_y: drag.origin_y,
            start_offset_y: drag.start_offset_y,
            max_scroll_y: drag.max_scroll_y,
            slop_cleared: drag.moved,
        })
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

    pub fn apply_offset(
        &mut self,
        offset_y: f32,
        max_scroll_y: f32,
        transform_id: Option<TransformId>,
        resp: &mut EventResponse<Msg>,
    ) {
        let next = offset_y.clamp(0.0, max_scroll_y.max(0.0));
        let needs_rebuild = self.sync_offset(next, Some(max_scroll_y));
        resp.effects.push(Effect::ScrollTo(self.key, next));
        if let Some(tx) = transform_id {
            resp.effects.push(Effect::OverrideTransform(tx, [0.0, -next]));
        }
        resp.needs_rebuild |= needs_rebuild;
    }

    pub fn maybe_start_fling(
        &self,
        scroll_id: ScrollId,
        transform_id: Option<TransformId>,
        velocity_y: f32,
        max_scroll_y: f32,
        now_ns: u64,
        resp: &mut EventResponse<Msg>,
    ) {
        if velocity_y.abs() >= 30.0
            && max_scroll_y > 0.0
            && let Some(tx) = transform_id
        {
            resp.effects.push(Effect::StartFling(ScrollFlingAnim {
                key: self.key,
                scroll_id,
                transform: tx,
                offset_y: self.offset_y,
                velocity_y: velocity_y.clamp(-4000.0, 4000.0),
                max_scroll_y,
                last_ns: now_ns,
            }));
        }
    }

    pub fn handle_wheel(
        &mut self,
        delta_y: f32,
        max_scroll_y: f32,
        transform_id: Option<TransformId>,
    ) -> EventResponse<Msg> {
        let mut resp = EventResponse::consumed().with_effect(Effect::CancelFling(self.key));
        self.apply_offset(self.offset_y + delta_y, max_scroll_y, transform_id, &mut resp);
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
            effects: vec![Effect::CancelFling(self.key)],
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
        let (next_y, max_y, tx) = (drag.start_offset_y + dy_total, drag.max_scroll_y, drag.transform_id);
        self.apply_offset(next_y, max_y, tx, &mut resp);
        resp
    }

    pub(crate) fn end_drag(&mut self, now_ns: u64) -> EventResponse<Msg> {
        let mut resp = EventResponse::default();
        let Some(drag) = self.drag.take() else {
            return resp;
        };
        resp.consumed = true;
        resp.capture = CaptureAction::Release;
        resp.effects.extend(drag.transform_id.map(Effect::ClearOverride));
        if !drag.moved {
            if let Some(msg) = drag.pending_tap_msg {
                resp.messages.push(msg);
                resp.needs_rebuild = true;
            }
        } else {
            self.maybe_start_fling(drag.scroll_id, drag.transform_id, drag.velocity_y, drag.max_scroll_y, now_ns, &mut resp);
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
        resp.effects.extend(drag.transform_id.map(Effect::ClearOverride));
        resp
    }
}

pub fn controls_revision<Id: Eq + Hash, Meta, Msg>(
    extra: u64,
    sliders: Option<&SliderGroup<Id, Meta>>,
    scroll: Option<&ScrollView<Msg>>,
) -> u64 {
    extra
        .wrapping_add(sliders.map_or(0, SliderGroup::revision).wrapping_mul(31))
        .wrapping_add(scroll.map_or(0, ScrollView::revision).wrapping_mul(131))
}

pub fn controls_active<Id: Eq + Hash, Meta, Msg>(
    extra: bool,
    sliders: Option<&SliderGroup<Id, Meta>>,
    scroll: Option<&ScrollView<Msg>>,
) -> bool {
    extra || sliders.is_some_and(SliderGroup::has_active) || scroll.is_some_and(ScrollView::has_active_drag)
}

pub fn controls_direct_gesture<Id: Eq + Hash, Meta, Msg>(
    sliders: Option<&SliderGroup<Id, Meta>>,
    scroll: Option<&ScrollView<Msg>>,
) -> Option<DirectGestureBinding> {
    sliders.and_then(SliderGroup::direct_gesture).or_else(|| scroll.and_then(ScrollView::direct_gesture))
}

pub fn cancel_controls<Id: Clone + Eq + Hash, Meta, Msg>(
    sliders: Option<&mut SliderGroup<Id, Meta>>,
    scroll: Option<&mut ScrollView<Msg>>,
    make_cancel_msg: impl FnOnce(&Id, f32) -> Msg,
) -> EventResponse<Msg> {
    let mut resp = sliders.map_or_else(EventResponse::default, |sg| sg.cancel(make_cancel_msg));
    if let Some(sv) = scroll { resp.merge(sv.cancel_drag()); }
    resp
}
