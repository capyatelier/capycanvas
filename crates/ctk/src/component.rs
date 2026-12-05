use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::Hash;

use accesskit::{ActionRequest, Node, NodeId, TreeUpdate};
use ctk_scene::{Rect, ScrollId, TransformId};

use crate::a11y::{NodeOwners, TreeBuilder};
use crate::dispatch::{
    CaptureTransition, DEFAULT_DRAG_SLOP, Effect, InputDispatcher, PointerEvent, PointerPhase, PointerSource,
    ScrollInput,
};
use crate::focus::{FocusManager, FocusModality, FocusScopeKind};
use crate::hit::{OwnedHits, RoutedHit};
use crate::interaction::{Interaction, InteractionSnapshot};
use crate::motion::{DirectGestureBinding, ScrollFlingAnim};
use crate::mount::{MountId, MountRegistry};
use crate::paint::PaintCtx;
use crate::pointer::{LongPressEvent, SecondaryClickEvent, allows_drag_scroll};
use crate::retained::{RetainedSubtree, SubtreeBuilder, SubtreeCache, SubtreeSpliceTarget};
use crate::style::ControlTransitions;
use crate::text_edit::{ImeEvent, KeyPress};
use crate::update::Update;
use crate::widget::scrollbar::{ScrollAreaKey, ScrollBinding, Scrollbar};
use crate::widget::slider::slider_thumb_offset;

#[derive(Clone, Copy, Debug)]
pub enum ComponentInput<'a> {
    Pointer(&'a PointerEvent, Interaction),
    SecondaryClick(SecondaryClickEvent),
    LongPress(LongPressEvent),
    Scroll(&'a ScrollInput),
    Key(&'a KeyPress),
    Ime(&'a ImeEvent),
    FocusLost(NodeId),
}

pub trait Component {
    type Key: Eq + Hash + Clone;
    type BuildCtx<'a>;
    type EventCtx<'a>;
    type Target;
    type Msg;

    fn key(&self) -> Self::Key;
    fn visible(&self, _ctx: &Self::BuildCtx<'_>) -> bool { true }
    fn translation(&self, _ctx: &Self::BuildCtx<'_>) -> [f32; 2] { [0.0, 0.0] }
    fn fingerprint(&self, ctx: &Self::BuildCtx<'_>) -> u64;
    fn build(&mut self, ctx: &Self::BuildCtx<'_>, out: &mut PaintCtx<'_, Self::Target, Self::Key>);
    fn accessibility(&self, _ctx: &Self::BuildCtx<'_>, _tree: &mut TreeBuilder<Self::Key>) {}

    fn handle(
        &mut self,
        _ctx: &mut Self::EventCtx<'_>,
        _hit: Option<&RoutedHit<Self::Target, Self::Key>>,
        _hit_rect: Rect,
        _input: ComponentInput<'_>,
    ) -> Update<Self::Msg> {
        Update::ignored()
    }

    fn accessibility_action(
        &mut self,
        _ctx: &mut Self::EventCtx<'_>,
        _req: &ActionRequest,
    ) -> Option<Update<Self::Msg>> {
        None
    }
}

type ComponentHit<C> = (RoutedHit<<C as Component>::Target, <C as Component>::Key>, Rect);
type ComponentCache<C> = SubtreeCache<(u64, u64), <C as Component>::Target, <C as Component>::Key>;

struct InteractionState<K, T> {
    hovered: Option<(K, T)>,
    pressed: Option<(K, T)>,
    owner_revs: HashMap<K, u64>,
}

impl<K, T> Default for InteractionState<K, T> {
    fn default() -> Self {
        Self { hovered: None, pressed: None, owner_revs: HashMap::new() }
    }
}

impl<K: Eq + Hash + Clone, T> InteractionState<K, T> {
    fn bump_in(owner_revs: &mut HashMap<K, u64>, key: &K) {
        let rev = owner_revs.entry(key.clone()).or_insert(0);
        *rev = rev.wrapping_add(1);
    }

    fn bump(&mut self, key: &K) {
        Self::bump_in(&mut self.owner_revs, key);
    }

    fn interaction_fp(&self, key: &K, subtree: &RetainedSubtree<T, K>) -> u64 {
        if !subtree.used_interaction() {
            return 0;
        }
        let mut h = self.owner_rev(key);
        for hit_owner in subtree.distinct_hit_owners() {
            if hit_owner != key {
                h = h.wrapping_mul(0x1000_0000_01b3) ^ self.owner_rev(hit_owner);
            }
        }
        h
    }

    fn owner_rev(&self, key: &K) -> u64 { self.owner_revs.get(key).copied().unwrap_or(0) }

    fn replace_slot(
        slot: &mut Option<(K, T)>, owner_revs: &mut HashMap<K, u64>, next: Option<(K, T)>,
    ) -> bool
    where
        T: PartialEq,
    {
        if *slot == next { return false; }
        let prev_key = slot.as_ref().map(|(k, _)| k.clone());
        if let Some(ref old) = prev_key { Self::bump_in(owner_revs, old); }
        if let Some((new_key, _)) = next.as_ref() && prev_key.as_ref() != Some(new_key) {
            Self::bump_in(owner_revs, new_key);
        }
        *slot = next;
        true
    }

    fn take_slot(slot: &mut Option<(K, T)>, owner_revs: &mut HashMap<K, u64>) -> Option<(K, T)> {
        let prev = slot.take()?;
        Self::bump_in(owner_revs, &prev.0);
        Some(prev)
    }

    fn set_hovered(&mut self, next: Option<(K, T)>) -> bool
    where
        T: PartialEq,
    {
        Self::replace_slot(&mut self.hovered, &mut self.owner_revs, next)
    }

    fn sync_hover(&mut self, is_touch: bool, next: Option<(K, T)>)
    where
        T: PartialEq,
    {
        if is_touch { self.clear_hovered(); } else { self.set_hovered(next); }
    }

    fn clear_hovered(&mut self) -> bool {
        Self::take_slot(&mut self.hovered, &mut self.owner_revs).is_some()
    }

    fn set_pressed(&mut self, next: Option<(K, T)>) -> bool
    where
        T: PartialEq,
    {
        Self::replace_slot(&mut self.pressed, &mut self.owner_revs, next)
    }

    fn take_pressed(&mut self) -> Option<(K, T)> {
        Self::take_slot(&mut self.pressed, &mut self.owner_revs)
    }

    fn take_pressed_routed(&mut self) -> Option<RoutedHit<T, K>> {
        self.take_pressed().map(|(owner, target)| RoutedHit { owner, target })
    }

    fn pressed_routed(&self) -> Option<RoutedHit<T, K>>
    where
        T: Clone,
        K: Clone,
    {
        self.pressed
            .as_ref()
            .map(|(owner, target)| RoutedHit { owner: owner.clone(), target: target.clone() })
    }

    fn snapshot(&self, focus: &FocusManager, show_press: bool) -> InteractionSnapshot<K, T>
    where
        T: Clone,
    {
        InteractionSnapshot {
            hovered: self.hovered.clone(),
            pressed: self.pressed.as_ref().filter(|_| show_press).cloned(),
            focused_node: focus.focused(),
            focus_visible: focus.focus_visible(),
        }
    }
}

pub struct Components<C: Component> {
    entries: Vec<C>,
    index: HashMap<C::Key, usize>,
    caches: HashMap<C::Key, ComponentCache<C>>,
    mounts: MountRegistry<C::Key>,
    focus: FocusManager,
    focus_owners: HashMap<NodeId, (C::Key, C::Key)>,
    fallback_focus: Option<NodeId>,
    pruned_focus_owner: Option<(C::Key, NodeId)>,
    dispatcher: InputDispatcher<C::Key>,
    interaction: InteractionState<C::Key, C::Target>,
    transitions: RefCell<ControlTransitions<C::Key>>,
    a11y_owners: RefCell<NodeOwners<C::Key>>,
    declares_a11y: bool,
}

impl<C: Component> Default for Components<C> {
    fn default() -> Self { Self::new() }
}

impl<C: Component> Components<C> {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(), index: HashMap::new(), caches: HashMap::new(),
            mounts: MountRegistry::new(), focus: FocusManager::new(),
            focus_owners: HashMap::new(), fallback_focus: None, pruned_focus_owner: None,
            dispatcher: InputDispatcher::new(), interaction: InteractionState::default(),
            transitions: RefCell::new(ControlTransitions::new()),
            a11y_owners: RefCell::new(NodeOwners::default()), declares_a11y: true,
        }
    }

    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.transitions.borrow_mut().set_reduced_motion(reduced);
    }

    pub fn sync_transition_theme(&mut self, epoch: u64) {
        self.transitions.borrow_mut().sync_theme_epoch(epoch);
    }

    pub fn has_active_transitions(&self) -> bool {
        self.transitions.borrow().has_active()
    }

    pub fn set_fallback_focus(&mut self, node: Option<NodeId>) {
        self.fallback_focus = node;
    }

    pub fn mounts(&self) -> &MountRegistry<C::Key> { &self.mounts }
    pub fn mount_id(&self, key: &C::Key) -> Option<MountId> { self.mounts.get(key) }
    pub fn focus(&self) -> &FocusManager { &self.focus }
    pub fn focus_mut(&mut self) -> &mut FocusManager { &mut self.focus }

    pub fn set_accessibility_active(&mut self, active: bool) -> bool {
        self.declares_a11y = active;
        active && self.caches.values().any(|c| c.last_visible && !c.subtree.declares_a11y())
    }

    pub fn push(&mut self, component: C) {
        let key = component.key();
        let _ = self.mounts.mount(&key);
        if let Some(&idx) = self.index.get(&key) {
            self.entries[idx] = component;
        } else {
            let idx = self.entries.len();
            self.entries.push(component);
            self.index.insert(key, idx);
        }
    }

    pub fn ensure(&mut self, key: &C::Key, create: impl FnOnce(&C::Key) -> C) {
        if !self.index.contains_key(key) {
            self.push(create(key));
        }
    }

    pub fn sync_order(&mut self, keys: &[C::Key], create: impl FnMut(&C::Key) -> C) {
        self.sync_order_inner(keys, create);
    }

    pub fn sync_order_with_ctx<'p>(
        &mut self,
        keys: &[C::Key],
        ctx: &mut C::EventCtx<'p>,
        now_ns: u64,
        create: impl FnMut(&C::Key) -> C,
    ) -> (Update<C::Msg>, CaptureTransition) {
        let (mut cancel_upd, transition) = if self
            .dispatcher
            .captured_owner()
            .is_some_and(|owner| !keys.iter().any(|k| k == &owner))
        {
            self.cancel_capture_now(ctx, now_ns)
        } else {
            (Update::ignored(), CaptureTransition::Unchanged)
        };
        if let Some(focused) = self.focus.focused()
            && let Some(render_owner) = self.render_owner_of(focused)
            && !keys.iter().any(|k| k == &render_owner)
        {
            let (_, lost) = self.transition_focus(ctx, self.fallback_focus, FocusModality::Programmatic);
            cancel_upd.merge(lost);
        }
        self.sync_order_inner(keys, create);
        (cancel_upd, transition)
    }

    fn sync_order_inner(&mut self, keys: &[C::Key], mut create: impl FnMut(&C::Key) -> C) {
        if self.entries.len() == keys.len()
            && self.mounts.len() == keys.len()
            && self.entries.iter().zip(keys.iter()).all(|(e, k)| e.key() == *k)
        {
            return;
        }
        let mut existing: HashMap<C::Key, C> =
            self.entries.drain(..).map(|entry| (entry.key(), entry)).collect();
        self.index.clear();
        for key in keys {
            if self.index.contains_key(key) { continue; }
            let component = existing.remove(key).unwrap_or_else(|| create(key));
            let idx = self.entries.len();
            self.entries.push(component);
            self.index.insert(key.clone(), idx);
        }
        self.mounts.sync_keys(keys);
        self.caches.retain(|key, _| self.index.contains_key(key));
        self.interaction.owner_revs.retain(|key, _| self.index.contains_key(key));
        self.transitions.borrow_mut().retain_owners(|key| self.index.contains_key(key));
        self.dispatcher.clear_capture_if(|key| !self.index.contains_key(key));
        if self.interaction.hovered.as_ref().is_some_and(|(k, _)| !self.index.contains_key(k)) {
            self.interaction.clear_hovered();
        }
        if self.interaction.pressed.as_ref().is_some_and(|(k, _)| !self.index.contains_key(k)) {
            self.interaction.take_pressed();
        }
        self.focus.reconcile_mounts(&self.mounts);
    }

    pub fn next_timer_ns(&self) -> Option<u64> {
        self.dispatcher.next_long_press_deadline_ns()
    }

    pub fn reconcile_long_press_target(&mut self, hits: &OwnedHits<C::Target, C::Key>) -> bool
    where
        C::Target: PartialEq,
    {
        if self.dispatcher.next_long_press_deadline_ns().is_none() {
            return false;
        }
        let mount_live = self
            .dispatcher
            .captured_mount_id()
            .is_none_or(|id| self.mounts.is_live(id));
        let target_live = self
            .interaction
            .pressed
            .as_ref()
            .is_some_and(|(owner, target)| hits.contains_owned_target(owner, target));
        if !mount_live || !target_live {
            return self.dispatcher.cancel_long_press();
        }
        false
    }

    pub fn get(&self, key: &C::Key) -> Option<&C> { self.index.get(key).map(|&i| &self.entries[i]) }
    pub fn iter(&self) -> std::slice::Iter<'_, C> { self.entries.iter() }
    pub fn revision(&self, key: &C::Key) -> Option<u64> {
        self.caches.get(key).map(|cache| cache.subtree.revision)
    }
    pub fn has_capture(&self) -> bool { self.dispatcher.has_capture() }
    pub fn captured_owner(&self) -> Option<C::Key> { self.dispatcher.captured_owner() }
    pub fn a11y_owner_of(&self, node: NodeId) -> Option<C::Key> {
        self.a11y_owners.borrow().owner_of(node)
    }
    pub fn hovered(&self) -> Option<&(C::Key, C::Target)> { self.interaction.hovered.as_ref() }
    pub fn pressed(&self) -> Option<&(C::Key, C::Target)> {
        self.interaction.pressed.as_ref().filter(|_| self.dispatcher.shows_press())
    }
    pub fn focused_node(&self) -> Option<NodeId> { self.focus.focused() }
    pub fn focus_visible(&self) -> bool { self.focus.focus_visible() }

    pub fn render_owner_of(&self, node: NodeId) -> Option<C::Key> {
        self.focus_owners
            .get(&node)
            .map(|(render, _)| render.clone())
            .or_else(|| self.focus.mount_of(node).and_then(|m| self.mounts.key_of(m)).cloned())
            .or_else(|| self.a11y_owners.borrow().owner_of(node))
    }

    pub fn event_owner_of(&self, node: NodeId) -> Option<C::Key> {
        self.focus_owners
            .get(&node)
            .map(|(_, event)| event.clone())
            .or_else(|| self.focus.mount_of(node).and_then(|m| self.mounts.key_of(m)).cloned())
            .or_else(|| self.a11y_owners.borrow().owner_of(node))
    }

    pub fn focused_owner(&self) -> Option<C::Key> {
        self.focus.focused().and_then(|id| self.event_owner_of(id))
    }

    pub fn focused_render_owner(&self) -> Option<C::Key> {
        self.focus.focused().and_then(|id| self.render_owner_of(id))
    }

    fn bump_focus_owners(&mut self, node: Option<NodeId>) {
        let Some(id) = node else { return };
        let render = self.render_owner_of(id);
        let event = self.event_owner_of(id);
        if let Some(ref r) = render { self.interaction.bump(r); }
        if let Some(ref e) = event && render.as_ref() != Some(e) {
            self.interaction.bump(e);
        }
    }

    fn update_focus(&mut self, node: Option<NodeId>, modality: FocusModality) -> bool {
        let prev = self.focus.focused();
        if !self.focus.set_focus(node, modality) {
            return false;
        }
        self.bump_focus_owners(prev);
        if node != prev {
            self.bump_focus_owners(node);
        }
        true
    }

    pub fn transition_focus<'p>(
        &mut self,
        ctx: &mut C::EventCtx<'p>,
        node: Option<NodeId>,
        modality: FocusModality,
    ) -> (bool, Update<C::Msg>) {
        let prev = self.focus.focused();
        let prev_event = prev.and_then(|id| self.event_owner_of(id));
        if !self.update_focus(node, modality) {
            return (false, Update::ignored());
        }
        let upd = if prev != node
            && let Some(prev_node) = prev
            && let Some(old_event) = prev_event
            && let Some(&idx) = self.index.get(&old_event)
        {
            self.entries[idx].handle(ctx, None, Rect::ZERO, ComponentInput::FocusLost(prev_node))
        } else {
            Update::ignored()
        };
        (true, upd)
    }

    pub fn traverse_focus<'p>(
        &mut self,
        ctx: &mut C::EventCtx<'p>,
        backwards: bool,
    ) -> (Option<NodeId>, Update<C::Msg>) {
        let Some(next) = self.focus.peek_traverse(backwards) else {
            return (None, Update::ignored());
        };
        let (_, upd) = self.transition_focus(ctx, Some(next), FocusModality::Keyboard);
        (Some(next), upd)
    }

    pub fn push_focus_scope(&mut self, kind: FocusScopeKind, opener: Option<(MountId, NodeId)>) {
        self.focus.push_scope(kind, opener);
    }

    pub fn pop_focus_scope<'p>(
        &mut self,
        ctx: &mut C::EventCtx<'p>,
        kind: FocusScopeKind,
    ) -> (bool, Update<C::Msg>) {
        let (target, popped) = self.focus.pop_scope_target(kind, &self.mounts);
        if !popped {
            return (false, Update::ignored());
        }
        let next = target.or(self.fallback_focus);
        let modality = self.focus.modality();
        let (changed, upd) = self.transition_focus(ctx, next, modality);
        (changed || popped, upd)
    }

    pub fn drain_pruned_focus<'p>(&mut self, ctx: &mut C::EventCtx<'p>) -> Update<C::Msg> {
        let Some((owner, node)) = self.pruned_focus_owner.take() else {
            return Update::ignored();
        };
        if let Some(&idx) = self.index.get(&owner) {
            self.entries[idx].handle(ctx, None, Rect::ZERO, ComponentInput::FocusLost(node))
        } else {
            Update::ignored()
        }
    }

    pub fn set_focus(&mut self, node: Option<NodeId>) -> bool {
        let modality = self.focus.modality();
        self.update_focus(node, modality)
    }

    pub fn set_focus_with_modality(&mut self, node: Option<NodeId>, visible: bool) -> bool {
        let modality = if visible { FocusModality::Keyboard } else { FocusModality::Pointer };
        self.update_focus(node, modality)
    }

    pub fn set_focus_visible(&mut self, visible: bool) -> bool {
        let node = self.focus.focused();
        let modality = if visible { FocusModality::Keyboard } else { FocusModality::Pointer };
        self.update_focus(node, modality)
    }

    pub fn interaction_snapshot(&self) -> InteractionSnapshot<C::Key, C::Target>
    where
        C::Target: Clone,
    {
        self.interaction.snapshot(&self.focus, self.dispatcher.shows_press())
    }

    fn hover_press_state(&self, pred: impl Fn(&(C::Key, C::Target)) -> bool) -> Interaction {
        Interaction::NONE
            .with(Interaction::HOVER, self.interaction.hovered.as_ref().is_some_and(&pred))
            .with(Interaction::PRESSED, self.pressed().is_some_and(&pred))
    }

    pub fn interaction(&self, key: &C::Key) -> Interaction {
        let mut state = self.hover_press_state(|(k, _)| k == key);
        if self.focused_owner().as_ref() == Some(key) {
            state |= Interaction::FOCUSED
                .with(Interaction::FOCUS_VISIBLE, self.focus.focus_visible());
        }
        state
    }

    pub fn target_interaction(&self, key: &C::Key, target: &C::Target) -> Interaction
    where
        C::Target: PartialEq,
    {
        self.hover_press_state(|(k, t)| k == key && t == target)
    }

    pub fn owner_uses_interaction(&self, key: &C::Key) -> bool {
        self.caches.iter().any(|(cache_key, cache)| {
            cache.last_visible
                && cache.subtree.used_interaction()
                && (cache_key == key || cache.subtree.distinct_hit_owners().contains(key))
        })
    }

    pub fn target_uses_interaction(&self, owner: &C::Key, target: &C::Target) -> bool
    where
        C::Target: std::hash::Hash,
    {
        self.caches.iter().any(|(cache_key, cache)| {
            cache.last_visible && cache.subtree.target_uses_interaction(cache_key, owner, target)
        })
    }

    pub fn route_hover(&mut self, hit: Option<(C::Key, C::Target)>) -> bool
    where
        C::Target: PartialEq,
    {
        if self.dispatcher.has_capture() { return false; }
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
        &mut self, ctx: &C::BuildCtx<'p>, viewport: [f32; 2], scale: f32,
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
        on_spliced: impl FnMut(&C, &RetainedSubtree<C::Target, C::Key>, [f32; 2]),
    ) where
        C::Target: Clone,
    {
        self.build_scene_with_time(ctx, viewport, scale, 0, target, on_spliced);
    }

    pub fn build_scene_with_time<'p>(
        &mut self,
        ctx: &C::BuildCtx<'p>,
        viewport: [f32; 2],
        scale: f32,
        now_ns: u64,
        target: &mut SubtreeSpliceTarget<'_, C::Target, C::Key>,
        mut on_spliced: impl FnMut(&C, &RetainedSubtree<C::Target, C::Key>, [f32; 2]),
    ) where
        C::Target: Clone,
    {
        let prev_focused = self.focus.focused();
        let prev_event = prev_focused.and_then(|id| self.event_owner_of(id));
        let prev_render = prev_focused.and_then(|id| self.render_owner_of(id));
        self.transitions.borrow_mut().step(now_ns, |owner| self.interaction.bump(owner));
        for cache in self.caches.values_mut() { cache.last_visible = false; }
        self.focus.begin_frame();
        self.focus_owners.clear();
        let declares_a11y = self.declares_a11y;
        let interaction = &self.interaction;
        let transitions = &self.transitions;
        let focus = &mut self.focus;
        let focus_owners = &mut self.focus_owners;
        for component in &mut self.entries {
            if !component.visible(ctx) { continue; }
            let key = component.key();
            let fp = component.fingerprint(ctx);
            let translation = component.translation(ctx);
            let cache = self.caches.entry(key.clone()).or_default();
            let interaction_fp = interaction.interaction_fp(&key, &cache.subtree);
            cache.last_visible = true;
            cache.last_translation = translation;
            let missing_a11y = declares_a11y && !cache.subtree.declares_a11y();
            let subtree = cache.ensure_built(
                (fp, interaction_fp),
                missing_a11y,
                |next_rev| {
                    let mut builder = SubtreeBuilder::new(
                        viewport,
                        scale,
                        declares_a11y,
                        interaction.snapshot(focus, self.dispatcher.shows_press()),
                    );
                    transitions.borrow_mut().set_current_owner(Some(key.clone()));
                    let mut paint = PaintCtx::from_builder(&mut builder)
                        .with_mounts(&self.mounts)
                        .with_transitions(transitions, now_ns);
                    component.build(ctx, &mut paint);
                    transitions.borrow_mut().set_current_owner(None);
                    builder.finish_owned(next_rev, key.clone())
                },
                |built| (fp, interaction.interaction_fp(&key, built)),
            );
            subtree.emit_focus_entries_with(|entry, hit_owner| {
                focus.register(entry);
                let event_owner = hit_owner.cloned().unwrap_or_else(|| key.clone());
                focus_owners.insert(entry.node, (key.clone(), event_owner));
            });
            let _ = subtree.splice_into(translation, target, |_| key.clone());
            on_spliced(&*component, subtree, translation);
        }
        if self.focus.reconcile_mounts(&self.mounts) {
            if let Some(ref r) = prev_render { self.interaction.bump(r); }
            if let (Some(e), Some(prev_node)) = (prev_event.as_ref(), prev_focused) {
                self.interaction.bump(e);
                self.pruned_focus_owner = Some((e.clone(), prev_node));
            }
            if let Some(fallback) = self.fallback_focus {
                let _ = self.focus.set_focus(Some(fallback), FocusModality::Programmatic);
            }
        }
    }

    pub fn build_accessibility<'p>(
        &self, ctx: &C::BuildCtx<'p>, mut tree: TreeBuilder<C::Key>, root_node: Node,
    ) -> TreeUpdate {
        if let Some(focus) = self.focus.focused() {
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
        &mut self, ctx: &mut C::EventCtx<'p>, hits: &OwnedHits<C::Target, C::Key>,
        event: PointerEvent,
    ) -> Update<C::Msg>
    where
        C::Target: Clone + PartialEq,
    {
        if event.phase == PointerPhase::Move && !self.dispatcher.has_capture() {
            let next =
                hits.hit_test_owned(event.pos).map(|(_, owner, target, _)| (owner, target.clone()));
            self.route_hover(next);
            return Update::ignored();
        }
        let hit = matches!(event.phase, PointerPhase::Down | PointerPhase::Move | PointerPhase::Up)
            .then(|| {
                hits.hit_test_owned(event.pos)
                    .map(|(_, owner, target, rect)| (RoutedHit { owner, target: target.clone() }, rect))
            })
            .flatten();
        self.route_pointer_with_hit(ctx, event, hit)
    }

    pub fn route_pointer_with_hit<'p>(
        &mut self, ctx: &mut C::EventCtx<'p>, event: PointerEvent, hit: Option<ComponentHit<C>>,
    ) -> Update<C::Msg>
    where
        C::Target: Clone + PartialEq,
    {
        self.route_pointer_with_hit_tracked(ctx, event, hit).0
    }

    pub fn route_pointer_with_hit_tracked<'p>(
        &mut self, ctx: &mut C::EventCtx<'p>, event: PointerEvent, hit: Option<ComponentHit<C>>,
    ) -> (Update<C::Msg>, CaptureTransition)
    where
        C::Target: Clone + PartialEq,
    {
        let is_down = event.phase == PointerPhase::Down;
        let prev_focused = self.focus.focused();
        let prev_takes_text = self.focus.focused_takes_text();
        let hit_is_none = hit.is_none();
        let hit_owner = hit.as_ref().map(|(r, _)| r.owner.clone());
        if event.phase == PointerPhase::Leave { self.interaction.clear_hovered(); }
        let entries = &mut self.entries;
        let index = &self.index;
        let mounts = &self.mounts;
        let interaction = &mut self.interaction;
        let hit_ref = hit.as_ref();
        let (resp, transition) = self.dispatcher.dispatch_pointer(
            event,
            |_| hit_ref.map(|(routed, rect)| (routed.owner.clone(), mounts.get(&routed.owner), *rect)),
            |owner, ev| {
                let Some(&idx) = index.get(&owner) else { return Update::ignored() };
                let is_touch = ev.source.is_touch();
                match ev.phase {
                    PointerPhase::Down => {
                        let pair = hit_ref.map(|(r, _)| (r.owner.clone(), r.target.clone()));
                        interaction.sync_hover(is_touch, pair.clone());
                        interaction.set_pressed(pair);
                        let (routed, rect) =
                            hit_ref.map_or((None, Rect::ZERO), |(r, rect)| (Some(r), *rect));
                        let state = Interaction::PRESSED.with(Interaction::HOVER, !is_touch);
                        entries[idx].handle(ctx, routed, rect, ComponentInput::Pointer(ev, state))
                    }
                    PointerPhase::Move | PointerPhase::Up => {
                        let over = interaction.pressed.as_ref().is_some_and(|(pk, pt)| {
                            hit_ref.is_some_and(|(r, _)| r.owner == *pk && r.target == *pt)
                        });
                        interaction.sync_hover(
                            is_touch, over.then(|| interaction.pressed.clone()).flatten(),
                        );
                        let is_up = ev.phase == PointerPhase::Up;
                        let routed = if is_up {
                            interaction.take_pressed_routed()
                        } else {
                            interaction.pressed.as_ref().map(|(k, t)| {
                                RoutedHit { owner: k.clone(), target: t.clone() }
                            })
                        };
                        let hovered = if is_up { over } else { over && !is_touch };
                        let state = Interaction::PRESSED.with(Interaction::HOVER, hovered);
                        entries[idx].handle(
                            ctx, routed.as_ref(), Rect::ZERO, ComponentInput::Pointer(ev, state),
                        )
                    }
                    PointerPhase::Cancel | PointerPhase::Leave => {
                        let routed = interaction.take_pressed_routed();
                        entries[idx].handle(
                            ctx,
                            routed.as_ref(),
                            Rect::ZERO,
                            ComponentInput::Pointer(ev, Interaction::PRESSED),
                        )
                    }
                }
            },
        );
        if !self.dispatcher.has_capture() { self.interaction.take_pressed(); }
        let mut combined = Update::ignored();
        if let Some(node) = resp.last_focus() {
            if let Some(owner) = hit_owner.or_else(|| self.dispatcher.captured_owner()) {
                self.focus_owners
                    .entry(node)
                    .or_insert_with(|| (owner.clone(), owner));
            }
            let (_, lost) = self.transition_focus(ctx, Some(node), FocusModality::Pointer);
            if resp.ime_changed {
                self.focus.set_focused_takes_text(true);
            }
            combined.merge(lost);
        } else if is_down {
            if (hit_is_none && self.fallback_focus.is_some() && prev_focused != self.fallback_focus)
                || prev_takes_text
            {
                let (changed, lost) =
                    self.transition_focus(ctx, self.fallback_focus, FocusModality::Pointer);
                combined.merge(lost);
                if changed && let Some(fb) = self.fallback_focus {
                    combined.push_focus(fb);
                }
            } else {
                self.set_focus_visible(false);
            }
        }
        combined.merge(resp);
        (combined, transition)
    }

    pub fn tick_long_press<'p>(
        &mut self,
        ctx: &mut C::EventCtx<'p>,
        now_ns: u64,
    ) -> (Update<C::Msg>, CaptureTransition)
    where
        C::Target: Clone,
    {
        let Some(due) = self.dispatcher.disarm_due_long_press(now_ns) else {
            return (Update::ignored(), CaptureTransition::Unchanged);
        };
        if due.mount_id.is_some_and(|id| !self.mounts.is_live(id)) {
            self.interaction.take_pressed();
            let transition = self
                .dispatcher
                .discard_stale_capture()
                .map_or(CaptureTransition::Unchanged, CaptureTransition::Cancelled);
            return (Update::ignored(), transition);
        }
        let Some(&idx) = self.index.get(&due.owner) else {
            self.interaction.take_pressed();
            let transition = self
                .dispatcher
                .discard_stale_capture()
                .map_or(CaptureTransition::Unchanged, CaptureTransition::Cancelled);
            return (Update::ignored(), transition);
        };
        let routed = self.interaction.pressed_routed();
        let lp_ev = LongPressEvent {
            source: due.source,
            pos: due.pos,
            modifiers: due.modifiers,
            now_ns,
        };
        let lp_upd = self.entries[idx].handle(
            ctx,
            routed.as_ref(),
            due.hit_rect,
            ComponentInput::LongPress(lp_ev),
        );
        if !lp_upd.consumed && lp_upd.ops.is_empty() {
            return (Update::ignored(), CaptureTransition::Unchanged);
        }
        let Some(cap) = self.dispatcher.commit_long_press() else {
            return (lp_upd, CaptureTransition::Unchanged);
        };
        let pressed = self.interaction.take_pressed_routed();
        let cancel_ev = cap.cancel_event(now_ns);
        let mut combined = self.entries[idx].handle(
            ctx,
            pressed.as_ref(),
            Rect::ZERO,
            ComponentInput::Pointer(&cancel_ev, Interaction::PRESSED),
        );
        combined.merge(lp_upd);
        if let Some(node) = combined.last_focus() {
            let (_, lost) = self.transition_focus(ctx, Some(node), FocusModality::Pointer);
            if lost.consumed || !lost.ops.is_empty() {
                let mut ordered = lost;
                ordered.merge(combined);
                combined = ordered;
            }
        }
        (combined, CaptureTransition::Cancelled(cap.source))
    }

    pub fn route_input<'p>(
        &mut self, key: &C::Key, ctx: &mut C::EventCtx<'p>,
        hit: Option<&RoutedHit<C::Target, C::Key>>, hit_rect: Rect, input: ComponentInput<'_>,
    ) -> Update<C::Msg> {
        let Some(&idx) = self.index.get(key) else { return Update::ignored() };
        let modality = if matches!(input, ComponentInput::Key(_)) {
            FocusModality::Keyboard
        } else {
            FocusModality::Pointer
        };
        let resp = self.entries[idx].handle(ctx, hit, hit_rect, input);
        if let Some(node) = resp.last_focus() {
            self.focus_owners
                .entry(node)
                .or_insert_with(|| (key.clone(), key.clone()));
            let (_, mut lost) = self.transition_focus(ctx, Some(node), modality);
            if resp.ime_changed {
                self.focus.set_focused_takes_text(true);
            }
            lost.merge(resp);
            return lost;
        }
        resp
    }

    pub fn cancel_capture<'p>(
        &mut self, ctx: &mut C::EventCtx<'p>, event: &PointerEvent,
    ) -> Update<C::Msg> {
        if event.phase == PointerPhase::Leave { self.interaction.clear_hovered(); }
        self.cancel_capture_now(ctx, event.now_ns).0
    }

    pub fn cancel_capture_now<'p>(
        &mut self,
        ctx: &mut C::EventCtx<'p>,
        now_ns: u64,
    ) -> (Update<C::Msg>, CaptureTransition) {
        let entries = &mut self.entries;
        let index = &self.index;
        let interaction = &mut self.interaction;
        let (resp, transition) = self.dispatcher.cancel_active(now_ns, |owner, cancel_ev| {
            let Some(&idx) = index.get(&owner) else { return Update::ignored() };
            let routed = interaction.take_pressed_routed();
            entries[idx].handle(
                ctx,
                routed.as_ref(),
                Rect::ZERO,
                ComponentInput::Pointer(cancel_ev, Interaction::PRESSED),
            )
        });
        if transition != CaptureTransition::Unchanged {
            self.interaction.take_pressed();
        }
        if let Some(node) = resp.last_focus() {
            let modality = self.focus.modality();
            let (_, mut lost) = self.transition_focus(ctx, Some(node), modality);
            lost.merge(resp);
            return (lost, transition);
        }
        (resp, transition)
    }

    pub fn route_accessibility_action<'p>(
        &mut self, ctx: &mut C::EventCtx<'p>, req: &ActionRequest,
    ) -> Option<Update<C::Msg>> {
        if req.action == accesskit::Action::Focus {
            if !self.focus.contains_entry(req.target_node) {
                match self.event_owner_of(req.target_node) {
                    Some(owner) => {
                        let &idx = self.index.get(&owner)?;
                        if let Some(update) = self.entries[idx].accessibility_action(ctx, req) {
                            return Some(update);
                        }
                    }
                    None if Some(req.target_node) != self.fallback_focus => return None,
                    None => {}
                }
            }
            let prev_render = self.focused_render_owner();
            let (changed, mut lost) =
                self.transition_focus(ctx, Some(req.target_node), FocusModality::Keyboard);
            if changed {
                let next_render = self.render_owner_of(req.target_node);
                if prev_render.as_ref().is_some_and(|o| self.owner_uses_interaction(o))
                    || next_render.as_ref().is_some_and(|o| self.owner_uses_interaction(o))
                {
                    lost.rebuild = true;
                }
                lost.push_focus(req.target_node);
            }
            lost.consumed = true;
            return Some(lost);
        }
        let resp = if let Some(key) = self.event_owner_of(req.target_node) {
            let &idx = self.index.get(&key)?;
            self.entries[idx].accessibility_action(ctx, req)
        } else {
            self.entries.iter_mut().find_map(|c| c.accessibility_action(ctx, req))
        };
        if let Some(r) = resp {
            if let Some(node) = r.last_focus() {
                let (_, mut lost) = self.transition_focus(ctx, Some(node), FocusModality::Keyboard);
                lost.merge(r);
                return Some(lost);
            }
            return Some(r);
        }
        None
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
    fn default() -> Self { Self::new() }
}

impl<Id: Eq + Hash> SliderController<Id> {
    pub(crate) fn new() -> Self { Self { active: None, optimistic: HashMap::new(), revision: 0 } }
    fn revision(&self) -> u64 { self.revision }
    fn optimistic_value(&self, id: &Id) -> Option<f32> { self.optimistic.get(id).map(|(v, _)| *v) }
    pub fn has_optimistic(&self) -> bool { !self.optimistic.is_empty() }
    pub fn iter_optimistic(&self) -> impl Iterator<Item = (&Id, f32)> {
        self.optimistic.iter().map(|(k, (v, _))| (k, *v))
    }
    pub(crate) fn has_active(&self) -> bool {
        self.active.is_some() || self.optimistic.values().any(|(_, seq)| seq.is_some())
    }
    pub(crate) fn is_dragging(&self) -> bool { self.active.is_some() }

    pub fn direct_gesture(&self) -> Option<DirectGestureBinding> {
        self.active.as_ref().map(|a| DirectGestureBinding::SliderThumb {
            transform_id: a.transform_id, track: a.track, vertical: a.vertical,
        })
    }

    fn set_value(&mut self, id: Id, value: f32, release_seq: Option<u64>) {
        self.optimistic.insert(id, (value, release_seq));
        self.revision = self.revision.wrapping_add(1);
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn begin_drag(
        &mut self, id: Id, transform_id: TransformId, track: Rect, vertical: bool,
        initial_value: f32, pos: [f32; 2], resolve: impl FnOnce(f32) -> (f32, f32),
    ) -> (f32, [f32; 2])
    where
        Id: Clone,
    {
        let (next, fill) = resolve(slider_fraction(track, vertical, pos));
        self.optimistic.insert(id.clone(), (next, None));
        self.active = Some(ActiveSliderDrag {
            id, transform_id, track, vertical, initial_value, optimistic_value: next,
        });
        self.revision = self.revision.wrapping_add(1);
        (next, slider_thumb_offset(track, vertical, fill))
    }

    pub(crate) fn move_drag(
        &mut self, pos: [f32; 2], resolve: impl FnOnce(&Id, f32, f32) -> (f32, f32),
    ) -> Option<(Id, f32, TransformId, [f32; 2])>
    where
        Id: Clone,
    {
        let active = self.active.as_mut()?;
        let frac = slider_fraction(active.track, active.vertical, pos);
        let (next, fill) = resolve(&active.id, active.optimistic_value, frac);
        if (next - active.optimistic_value).abs() <= 1e-6 { return None; }
        active.optimistic_value = next;
        let (id, tx) = (active.id.clone(), active.transform_id);
        let offset = slider_thumb_offset(active.track, active.vertical, fill);
        self.optimistic.insert(id.clone(), (next, None));
        self.revision = self.revision.wrapping_add(1);
        Some((id, next, tx, offset))
    }

    pub(crate) fn end_drag(
        &mut self, pos: [f32; 2], release_seq: u64,
        resolve: impl FnOnce(&Id, f32, f32) -> (f32, f32),
    ) -> Option<(Id, f32, TransformId)>
    where
        Id: Clone,
    {
        let active = self.active.take()?;
        let frac = slider_fraction(active.track, active.vertical, pos);
        let (next, _) = resolve(&active.id, active.optimistic_value, frac);
        self.optimistic.insert(active.id.clone(), (next, Some(release_seq)));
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
        self.optimistic.retain(|_, (_, seq)| seq.is_none_or(|s| acked_action_seq < s));
        let changed = self.optimistic.len() != before;
        if changed { self.revision = self.revision.wrapping_add(1); }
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

#[derive(Clone, Copy, Debug)]
struct SliderPrecision {
    start_ns: u64,
    base_pos: [f32; 2],
    base_fill: f32,
    last_pos: [f32; 2],
    last_fill: f32,
    held: bool,
    pending: bool,
    gain: f32,
}

impl SliderPrecision {
    fn new(event: &PointerEvent, fill: f32) -> Self {
        Self {
            start_ns: event.now_ns, base_pos: event.pos, base_fill: fill,
            last_pos: event.pos, last_fill: fill, held: false,
            pending: true, gain: if event.modifiers.shift { 0.25 } else { 1.0 },
        }
    }

    fn mapped_pos(&mut self, event: &PointerEvent, track: Rect, vertical: bool) -> [f32; 2] {
        if self.pending {
            let delta = [event.pos[0] - self.base_pos[0], event.pos[1] - self.base_pos[1]];
            if event.now_ns.saturating_sub(self.start_ns) >= crate::pointer::LONG_PRESS_NS {
                self.held = true;
                self.pending = false;
            } else if delta[0].hypot(delta[1]) >= crate::DEFAULT_DRAG_SLOP {
                self.pending = false;
            }
        }
        let gain = if self.held || event.modifiers.shift { 0.25 } else { 1.0 };
        if gain != self.gain {
            self.base_pos = self.last_pos;
            self.base_fill = self.last_fill;
            self.gain = gain;
        }
        let mut pos = event.pos;
        let pixel_delta = |axis: usize, origin: f32| {
            (event.pos[axis] - origin).floor() - (self.base_pos[axis] - origin).floor()
        };
        if vertical {
            pos[1] = track.max_y() - track.height * self.base_fill + pixel_delta(1, track.y) * gain;
        } else {
            pos[0] = track.x + track.width * self.base_fill + pixel_delta(0, track.x) * gain;
        }
        self.last_pos = event.pos;
        self.last_fill = slider_fraction(track, vertical, pos);
        pos
    }

    fn direct_gesture(&self, tx: TransformId, track: Rect, vertical: bool) -> Option<DirectGestureBinding> {
        if self.pending { return None; }
        let base_offset = slider_thumb_offset(track, vertical, self.base_fill);
        let (axis_mask, clamp_min, clamp_max) = if vertical {
            ([0.0, self.gain], [0.0, -track.height - base_offset[1]], [0.0, -base_offset[1]])
        } else {
            ([self.gain, 0.0], [-base_offset[0], 0.0], [track.width - base_offset[0], 0.0])
        };
        Some(DirectGestureBinding::Translate {
            transforms: crate::DirectTransforms::One(tx), origin: self.base_pos, base_offset, axis_mask, clamp_min, clamp_max,
        })
    }
}

fn accept_all_sliders<Id>(_: &Id) -> bool { true }

#[derive(Clone, Debug)]
pub struct SliderGroup<Id: Eq + Hash, Meta> {
    controller: SliderController<Id>,
    metas: HashMap<Id, Meta>,
    accepts: fn(&Id) -> bool,
    precise_hold: bool,
    precision: Option<SliderPrecision>,
}

impl<Id: Eq + Hash, Meta> Default for SliderGroup<Id, Meta> {
    fn default() -> Self { Self::new() }
}

impl<Id: Eq + Hash, Meta> SliderGroup<Id, Meta> {
    fn new() -> Self { Self::with_filter(accept_all_sliders::<Id>) }

    pub fn with_filter(accepts: fn(&Id) -> bool) -> Self {
        Self { controller: SliderController::new(), metas: HashMap::new(), accepts, precise_hold: false, precision: None }
    }

    pub fn with_hold_precision(mut self) -> Self {
        self.precise_hold = true;
        self
    }

    pub fn accepts(&self, id: &Id) -> bool { (self.accepts)(id) }
    pub fn controller(&self) -> &SliderController<Id> { &self.controller }
    pub fn revision(&self) -> u64 { self.controller.revision() }
    pub fn has_active(&self) -> bool { self.controller.has_active() }
    pub fn is_dragging(&self) -> bool { self.controller.is_dragging() }
    pub fn direct_gesture(&self) -> Option<DirectGestureBinding> {
        if let Some(precision) = self.precision {
            let active = self.controller.active.as_ref()?;
            precision.direct_gesture(active.transform_id, active.track, active.vertical)
        } else {
            self.controller.direct_gesture()
        }
    }
    pub fn optimistic_value(&self, id: &Id) -> Option<f32> { self.controller.optimistic_value(id) }

    pub fn set_value<Msg>(
        &mut self, id: Id, value: f32, release_seq: Option<u64>, msg: Msg,
    ) -> Update<Msg> {
        self.controller.set_value(id, value, release_seq);
        Update::intent(msg).with_rebuild()
    }

    pub fn reconcile(&mut self, acked_action_seq: u64) -> bool {
        self.controller.reconcile(acked_action_seq)
    }
    pub fn discard_optimistic_where(&mut self, discard: impl Fn(&Id) -> bool) -> bool {
        let before = self.controller.optimistic.len();
        self.controller.optimistic.retain(|id, _| !discard(id));
        let changed = self.controller.optimistic.len() != before;
        if changed { self.controller.revision = self.controller.revision.wrapping_add(1); }
        changed
    }

    pub fn cancel<Msg>(&mut self, make_msg: impl FnOnce(&Id, f32) -> Msg) -> Update<Msg> {
        self.precision = None;
        let Some((id, initial_value, tx)) = self.controller.cancel_drag() else {
            return Update::ignored();
        };
        Update::intent(make_msg(&id, initial_value))
            .with_release()
            .with_effect(Effect::ClearOverride(tx))
            .with_rebuild()
    }

    pub fn handle_pointer<Msg>(
        &mut self,
        event: &PointerEvent,
        hit: Option<SliderHit<'_, Id, Meta>>,
        alloc_seq: impl FnOnce() -> u64,
        mut resolve: impl FnMut(&Meta, f32, f32) -> (f32, f32),
        make_msg: impl FnOnce(&Id, PointerPhase, f32) -> Msg,
    ) -> Option<Update<Msg>>
    where
        Id: Clone,
        Meta: Clone,
    {
        match event.phase {
            PointerPhase::Down => {
                let hit = hit?;
                self.metas.insert(hit.id.clone(), hit.meta.clone());
                let initial = self.controller.optimistic_value(hit.id).unwrap_or(hit.value);
                let (next, thumb_offset) = self.controller.begin_drag(
                    hit.id.clone(), hit.transform_id, hit.track, hit.vertical, initial,
                    event.pos, |frac| resolve(hit.meta, initial, frac),
                );
                if self.precise_hold && matches!(event.source, PointerSource::Mouse { .. }) {
                    let fill = slider_fraction(hit.track, hit.vertical, event.pos);
                    self.precision = Some(SliderPrecision::new(event, fill));
                }
                Some(
                    Update::intent(make_msg(hit.id, PointerPhase::Down, next))
                        .with_capture()
                        .with_effect(Effect::OverrideTransform(hit.transform_id, thumb_offset))
                        .with_rebuild(),
                )
            }
            PointerPhase::Move => {
                if !self.controller.is_dragging() { return None; }
                let pos = if let (Some(p), Some(active)) = (&mut self.precision, &self.controller.active) {
                    p.mapped_pos(event, active.track, active.vertical)
                } else { event.pos };
                let metas = &self.metas;
                let mut resp = Update::consumed();
                if let Some((id, next, tx, offset)) =
                    self.controller.move_drag(pos, |id, cur, frac| {
                        metas.get(id).map_or((cur, frac), |meta| resolve(meta, cur, frac))
                    })
                {
                    resp.push_intent(make_msg(&id, PointerPhase::Move, next));
                    resp.push_effect(Effect::OverrideTransform(tx, offset));
                    resp.rebuild = true;
                }
                Some(resp)
            }
            PointerPhase::Up => {
                if !self.controller.is_dragging() { return None; }
                let pos = if let (Some(mut p), Some(active)) = (self.precision.take(), &self.controller.active) {
                    p.mapped_pos(event, active.track, active.vertical)
                } else { event.pos };
                let metas = &self.metas;
                let (id, next, tx) =
                    self.controller.end_drag(pos, alloc_seq(), |id, cur, frac| {
                        metas.get(id).map_or((cur, frac), |meta| resolve(meta, cur, frac))
                    })?;
                Some(
                    Update::intent(make_msg(&id, PointerPhase::Up, next))
                        .with_release()
                        .with_effect(Effect::ClearOverride(tx))
                        .with_rebuild(),
                )
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                if !self.controller.is_dragging() { return None; }
                Some(self.cancel(|id, val| make_msg(id, PointerPhase::Cancel, val)))
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct ThumbDragState {
    transform_id: Option<TransformId>,
    viewport: Rect,
    content_height: f32,
    max_scroll_y: f32,
    origin_y: f32,
    start_offset_y: f32,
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
    thumb_drag: Option<ThumbDragState>,
    revision: u64,
}

pub type ScrollController<Msg> = ScrollView<Msg>;

impl<Msg> ScrollView<Msg> {
    pub fn new(key: ScrollAreaKey) -> Self {
        Self {
            key, offset_y: 0.0, built_offset_y: 0.0,
            rebuild_threshold: 44.0, drag: None, thumb_drag: None, revision: 0,
        }
    }

    pub fn key(&self) -> ScrollAreaKey { self.key }
    pub fn offset_y(&self) -> f32 { self.offset_y }
    pub fn built_offset_y(&self) -> f32 { self.built_offset_y }
    pub fn revision(&self) -> u64 { self.revision }
    pub fn has_active_drag(&self) -> bool { self.drag.is_some() || self.thumb_drag.is_some() }

    pub fn direct_gesture(&self) -> Option<DirectGestureBinding> {
        let drag = self.drag.as_ref()?;
        let transform_id = drag.transform_id?;
        Some(DirectGestureBinding::Scroll {
            key: self.key, transform_id, origin_y: drag.origin_y,
            start_offset_y: drag.start_offset_y, max_scroll_y: drag.max_scroll_y,
            slop_cleared: drag.moved,
        })
    }

    pub fn sync_offset(&mut self, offset_y: f32, max_scroll_y: Option<f32>) -> bool {
        let clamped = max_scroll_y.map_or(offset_y.max(0.0), |m| offset_y.clamp(0.0, m.max(0.0)));
        self.offset_y = clamped;
        let needs_rebuild = (clamped - self.built_offset_y).abs() >= self.rebuild_threshold;
        if needs_rebuild { self.revision = self.revision.wrapping_add(1); }
        needs_rebuild
    }

    pub fn on_binding(&mut self, binding: ScrollBinding) {
        self.on_built(binding.scroll_id, binding.transform_id, binding.max_scroll_y);
    }

    pub fn handle_scrollbar_pointer(
        &mut self,
        event: &PointerEvent,
        viewport: Rect,
        content_height: f32,
        transform_id: Option<TransformId>,
    ) -> Option<Update<Msg>> {
        let max_scroll_y = (content_height - viewport.height).max(0.0);
        if max_scroll_y <= 0.5 && self.thumb_drag.is_none() {
            return None;
        }
        let bar = Scrollbar {
            class: (),
            viewport,
            content_height,
            offset_y: self.offset_y,
            state: Interaction::HOVER,
        };
        match event.phase {
            PointerPhase::Down => {
                let thumb = bar.thumb_rect(6.0, 2.0, 20.0)?;
                let track_band = Rect::new(
                    viewport.max_x() - 12.0,
                    viewport.y,
                    12.0,
                    viewport.height,
                );
                if !track_band.contains(event.pos) {
                    return None;
                }
                if thumb.expand(4.0).contains(event.pos) {
                    self.thumb_drag = Some(ThumbDragState {
                        transform_id,
                        viewport,
                        content_height,
                        max_scroll_y,
                        origin_y: event.pos[1],
                        start_offset_y: self.offset_y,
                    });
                    return Some(
                        Update::consumed()
                            .with_capture()
                            .with_effect(Effect::CancelFling(self.key)),
                    );
                }
                let next = bar.track_click_offset(event.pos[1], 2.0, 20.0)?;
                let mut u = Update::consumed().with_effect(Effect::CancelFling(self.key)).with_rebuild();
                self.apply_offset(next, max_scroll_y, transform_id, &mut u);
                self.revision = self.revision.wrapping_add(1);
                Some(u)
            }
            PointerPhase::Move => {
                let td = self.thumb_drag?;
                let drag_bar = Scrollbar {
                    class: (),
                    viewport: td.viewport,
                    content_height: td.content_height,
                    offset_y: self.offset_y,
                    state: Interaction::PRESSED,
                };
                let next = drag_bar.drag_offset(td.start_offset_y, event.pos[1] - td.origin_y, 2.0, 20.0);
                let mut u = Update::consumed().with_rebuild();
                self.apply_offset(next, td.max_scroll_y, td.transform_id, &mut u);
                Some(u)
            }
            PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => {
                let td = self.thumb_drag.take()?;
                self.revision = self.revision.wrapping_add(1);
                Some(
                    Update::consumed()
                        .with_release()
                        .with_clear_override_opt(td.transform_id)
                        .with_rebuild(),
                )
            }
        }
    }

    pub fn handle_pointer(
        &mut self,
        event: &PointerEvent,
        area: Option<(ScrollId, TransformId, f32)>,
        tap_msg: Option<Msg>,
    ) -> Update<Msg> {
        match event.phase {
            PointerPhase::Down => match (area, tap_msg) {
                (Some((scroll_id, transform_id, max_scroll_y)), msg)
                    if allows_drag_scroll(event.source) && (msg.is_none() || max_scroll_y > 0.5) =>
                {
                    self.begin_drag(
                        scroll_id, Some(transform_id), max_scroll_y, event.pos, event.now_ns, msg,
                    )
                }
                (_, Some(msg)) => Update::intent(msg),
                _ => Update::ignored(),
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
        resp: &mut Update<Msg>,
    ) {
        let next = offset_y.clamp(0.0, max_scroll_y.max(0.0));
        let needs_rebuild = self.sync_offset(next, Some(max_scroll_y));
        resp.push_effect(Effect::ScrollTo(self.key, next));
        if let Some(tx) = transform_id {
            resp.push_effect(Effect::OverrideTransform(tx, [0.0, -next]));
        }
        resp.rebuild |= needs_rebuild;
    }

    pub fn maybe_start_fling(
        &self,
        scroll_id: ScrollId,
        transform_id: Option<TransformId>,
        velocity_y: f32,
        max_scroll_y: f32,
        now_ns: u64,
        resp: &mut Update<Msg>,
    ) {
        if velocity_y.abs() >= 30.0
            && max_scroll_y > 0.0
            && let Some(tx) = transform_id
        {
            resp.push_effect(Effect::StartFling(ScrollFlingAnim {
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
    ) -> Update<Msg> {
        let mut resp = Update::consumed().with_effect(Effect::CancelFling(self.key));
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
    ) -> Update<Msg> {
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
        Update::consumed().with_scroll_capture(self.key)
    }

    pub(crate) fn move_drag(&mut self, pos: [f32; 2], now_ns: u64) -> Update<Msg> {
        let mut resp = Update::ignored();
        let Some(drag) = self.drag.as_mut() else { return resp };
        resp.consumed = true;
        let dy_total = drag.origin_y - pos[1];
        if !drag.moved && dy_total.abs() < DEFAULT_DRAG_SLOP { return resp; }
        drag.moved = true;
        let dt_s = (now_ns.saturating_sub(drag.last_ns) as f32 / 1_000_000_000.0).max(0.001);
        let inst_v = (drag.last_y - pos[1]) / dt_s;
        drag.velocity_y = drag.velocity_y * 0.4 + inst_v * 0.6;
        drag.last_y = pos[1];
        drag.last_ns = now_ns;
        let (next_y, max_y, tx) =
            (drag.start_offset_y + dy_total, drag.max_scroll_y, drag.transform_id);
        self.apply_offset(next_y, max_y, tx, &mut resp);
        resp
    }

    pub(crate) fn end_drag(&mut self, now_ns: u64) -> Update<Msg> {
        if let Some(td) = self.thumb_drag.take() {
            self.revision = self.revision.wrapping_add(1);
            return Update::consumed()
                .with_release()
                .with_clear_override_opt(td.transform_id)
                .with_rebuild();
        }
        let Some(drag) = self.drag.take() else { return Update::ignored() };
        let mut resp = Update::consumed()
            .with_release()
            .with_clear_override_opt(drag.transform_id);
        if !drag.moved {
            if let Some(msg) = drag.pending_tap_msg {
                resp.push_intent(msg);
                resp.rebuild = true;
            }
        } else {
            self.maybe_start_fling(
                drag.scroll_id,
                drag.transform_id,
                drag.velocity_y,
                drag.max_scroll_y,
                now_ns,
                &mut resp,
            );
            self.revision = self.revision.wrapping_add(1);
            resp.rebuild = true;
        }
        resp
    }

    pub fn cancel_drag(&mut self) -> Update<Msg> {
        if let Some(td) = self.thumb_drag.take() {
            return Update::consumed()
                .with_release()
                .with_clear_override_opt(td.transform_id)
                .with_rebuild();
        }
        let Some(drag) = self.drag.take() else { return Update::ignored() };
        Update::consumed()
            .with_release()
            .with_clear_override_opt(drag.transform_id)
    }
}

pub fn controls_revision<Id: Eq + Hash, Meta, Msg>(
    extra: u64, sliders: Option<&SliderGroup<Id, Meta>>, scroll: Option<&ScrollView<Msg>>,
) -> u64 {
    extra
        .wrapping_add(sliders.map_or(0, SliderGroup::revision).wrapping_mul(31))
        .wrapping_add(scroll.map_or(0, ScrollView::revision).wrapping_mul(131))
}
