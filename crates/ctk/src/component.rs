use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Arc;

use accesskit::{ActionRequest, Node, NodeId, TreeUpdate};
use contact_gestures::{Axis, Intent};
use ctk_scene::{Rect, ScrollId, TransformId};

use crate::a11y::{NodeOwners, TreeBuilder};
use crate::dispatch::{
    CaptureAction, CaptureTransition, ContactLane, DoubleClickPolicy, Effect,
    InputDispatcher, PointerEvent, PointerPhase, PointerSource, PressId, PressMap, ScrollInput, TapRole, TouchRisk,
};
use crate::focus::{FocusManager, FocusModality, FocusScopeKind};
use crate::hit::{OwnedHits, RoutedHit};
use crate::interaction::{Interaction, InteractionSnapshot};
use crate::motion::ScrollFlingAnim;
use crate::mount::{MountId, MountRegistry};
use crate::paint::PaintCtx;
use crate::pointer::{LongPressEvent, SecondaryClickEvent};
use crate::retained::{RetainedSubtree, SubtreeBuilder, SubtreeCache, SubtreeSpliceTarget};
use crate::style::ControlTransitions;
use crate::text_edit::{ImeEvent, KeyPress};
use crate::update::Update;
use crate::widget::scrollbar::{ScrollAreaKey, ScrollBinding, ScrollbarTrack};

mod gestures;
pub use gestures::{ClaimProgress, ContactGesture, DirectionalClaim, DragClaim, GestureOffers, LeafOffers};

#[derive(Clone, Copy, Debug)]
pub enum ComponentInput<'a, T = crate::LocalHit, K = crate::MountId> {
    Pointer(&'a PointerEvent, Interaction),
    ContactGesture(&'a ContactGesture<'a, T, K>),
    SecondaryClick(SecondaryClickEvent),
    LongPress(LongPressEvent),
    Scroll(&'a ScrollInput),
    Key(&'a KeyPress, crate::KeyPhase),
    KeyEnd(crate::KeyEnd),
    Ime(&'a ImeEvent),
    FocusLost(NodeId),
}

type ReadCheck<C> = Box<dyn for<'a> Fn(&<C as Component>::BuildCtx<'a>) -> bool + Send + Sync>;

pub struct BuildInputs<'a, 'frame, C: Component + 'a> {
    context: &'a C::BuildCtx<'frame>,
    checks: &'a mut Vec<ReadCheck<C>>,
    reusable: bool,
    verify: bool,
}

impl<'a, 'frame, C: Component> BuildInputs<'a, 'frame, C> {
    pub fn read<V, F>(&mut self, select: F) -> V
    where
        V: Clone + PartialEq + Send + Sync + 'static,
        F: for<'p> Fn(&C::BuildCtx<'p>) -> V + Send + Sync + 'static,
    {
        let value = select(self.context);
        let previous = value.clone();
        self.checks.push(Box::new(move |ctx| select(ctx) == previous));
        value
    }

    pub fn read_ref<V, F>(&mut self, select: F) -> Option<V>
    where
        V: Clone + PartialEq + Send + Sync + 'static,
        F: for<'p, 'b> Fn(&'b C::BuildCtx<'p>) -> Option<&'b V> + Send + Sync + 'static,
    {
        let value = select(self.context).cloned();
        let previous = value.clone();
        self.checks.push(Box::new(move |ctx| select(ctx) == previous.as_ref()));
        value
    }

    pub fn read_shared<V, F>(&mut self, select: F) -> Option<Arc<V>>
    where
        V: Send + Sync + 'static,
        F: for<'p> Fn(&C::BuildCtx<'p>) -> Option<Arc<V>> + Send + Sync + 'static,
    {
        let value = select(self.context);
        let previous = value.clone();
        self.checks.push(Box::new(move |ctx| match (select(ctx), &previous) {
            (Some(current), Some(previous)) => Arc::ptr_eq(&current, previous),
            (None, None) => true,
            _ => false,
        }));
        value
    }

    pub fn publish<V>(&self, value: V, write: fn(&C::BuildCtx<'frame>, V)) {
        if !self.verify { write(self.context, value); }
    }

    pub fn current_frame(&mut self) -> &'a C::BuildCtx<'frame> {
        self.reusable = false;
        self.context
    }
}

struct CacheInputs<C: Component> {
    reads: Vec<ReadCheck<C>>,
    results: Vec<crate::async_results::ResultRead>,
    reusable: bool,
    interaction: Vec<(C::Key, (u64, u64))>,
    viewport: [f32; 2],
    scale: f32,
    font_epoch: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Presence {
    Hidden,
    Inert,
    Live,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollParentDecl {
    pub axis: Axis,
    pub sign: f32,
    pub revision: u64,
}

#[derive(Debug)]
pub struct ScrollParentStep<Msg> {
    pub used: f32,
    pub update: Update<Msg>,
}

impl<Msg> ScrollParentStep<Msg> {
    pub fn from_used(used: f32) -> Self {
        Self {
            used,
            update: if used != 0.0 { Update::consumed().with_rebuild() } else { Update::ignored() },
        }
    }
}

pub trait ScrollParent<Msg> {
    fn is_full(&self, now_ns: u64) -> bool;
    fn unbuilt_extent_growth(&self, _now_ns: u64) -> f32 { 0.0 }
    fn begin_chain(&mut self, event: &PointerEvent, now_ns: u64) -> bool;
    fn pre_scroll(&mut self, source: PointerSource, delta: f32, device_ns: u64, now_ns: u64) -> ScrollParentStep<Msg>;
    fn post_scroll(&mut self, source: PointerSource, delta: f32, allow_overshoot: bool, device_ns: u64, now_ns: u64) -> ScrollParentStep<Msg>;
    fn release(&mut self, source: PointerSource, handoff: crate::ReleaseHandoff, began_by_scrolling: bool, now_ns: u64) -> Update<Msg>;
    fn finish_at_full(&mut self, source: PointerSource, now_ns: u64) -> Update<Msg>;
    fn cancel(&mut self, source: PointerSource, now_ns: u64) -> Update<Msg>;
}

pub trait Component: Sized {
    type Key: Eq + Hash + Clone;
    type BuildCtx<'a>;
    type EventCtx<'a>;
    type Target;
    type Msg;

    fn key(&self) -> Self::Key;
    fn target_mount(_target: &Self::Target) -> Option<MountId> { None }
    fn directional_claim(_ctx: &Self::EventCtx<'_>, _target: &RoutedHit<Self::Target, Self::Key>, _rect: Rect,
        _event: &PointerEvent) -> Option<DirectionalClaim<Self>> { None }
    fn gesture_offers(_ctx: &Self::EventCtx<'_>, _target: &Self::Target, _event: &PointerEvent, _rect: Rect) -> LeafOffers { LeafOffers::NONE }
    fn touch_risk(_ctx: &Self::EventCtx<'_>, _target: Option<&Self::Target>) -> TouchRisk { TouchRisk::Standard }
    fn drag_claims(_ctx: &Self::EventCtx<'_>, _target: &Self::Target) -> GestureOffers { GestureOffers::NONE }
    fn holds_for_context(_ctx: &Self::EventCtx<'_>, _target: &Self::Target) -> bool { false }
    fn holds_for_tooltip(_ctx: &Self::EventCtx<'_>, _target: &Self::Target) -> bool { false }
    fn additional_contact_reach(_ctx: &Self::EventCtx<'_>, _target: &Self::Target, _rect: Rect) -> Option<Rect> { None }
    fn shares_chord_target(_ctx: &Self::EventCtx<'_>, _first: &Self::Target, _second: &Self::Target) -> bool { true }
    fn same_adjustment_target(_ctx: &Self::EventCtx<'_>, a: &Self::Target, b: &Self::Target) -> bool where Self::Target: PartialEq { a == b }
    fn activate_on(_ctx: &Self::EventCtx<'_>, _target: &Self::Target) -> crate::ActivateOn { crate::ActivateOn::Release }
    fn holds_from_mouse(_ctx: &Self::EventCtx<'_>, _target: &Self::Target) -> bool { false }
    fn container_handle(_ctx: &Self::EventCtx<'_>, _target: &Self::Target) -> Option<crate::ContainerHandle> { None }
    fn scroll_area(_ctx: &Self::EventCtx<'_>, _target: &Self::Target) -> Option<ScrollBinding> { None }
    fn scroll_parent(_ctx: &Self::EventCtx<'_>, _target: &Self::Target) -> Option<ScrollParentDecl> { None }
    fn admits_scroll_parent(
        _ctx: &Self::EventCtx<'_>,
        _parent: &RoutedHit<Self::Target, Self::Key>,
        _leaf: &RoutedHit<Self::Target, Self::Key>,
        _leaf_rect: Rect,
        _leaf_offers: LeafOffers,
        _event: &PointerEvent,
        _decl: ScrollParentDecl,
    ) -> bool { true }
    fn with_scroll_parent<R>(
        &mut self,
        _ctx: &mut Self::EventCtx<'_>,
        _target: &Self::Target,
        _f: impl FnOnce(&mut dyn ScrollParent<Self::Msg>) -> R,
    ) -> Option<R> { None }
    fn takes_wheel(_ctx: &Self::EventCtx<'_>, _target: &Self::Target) -> bool { false }
    fn takes_secondary_press(_ctx: &Self::EventCtx<'_>, _target: &Self::Target) -> bool { false }
    fn has_running_edit(_ctx: &Self::EventCtx<'_>, _press: PressId) -> bool { false }
    fn opened_popup(_ctx: &Self::EventCtx<'_>, _ops: &[crate::UpdateOp<Self::Msg>]) -> bool { false }
    fn scroll_view<'a, 'b>(&'a mut self, _ctx: &'a mut Self::EventCtx<'b>, _target: &Self::Target) -> Option<&'a mut ScrollView> { None }
    fn can_reuse(&self) -> bool { true }
    fn presence(&self, _ctx: &Self::BuildCtx<'_>) -> Presence { Presence::Live }
    fn translation(&self, _ctx: &Self::BuildCtx<'_>) -> [f32; 2] { [0.0, 0.0] }
    fn live_scalar(&self, _ctx: &Self::BuildCtx<'_>, _key: u64) -> Option<f32> { None }
    fn live_clip(&self, _ctx: &Self::BuildCtx<'_>, _key: u64) -> Option<(Rect, ctk_scene::Radii)> { None }
    fn bind_surface(&self, _ctx: &Self::BuildCtx<'_>, _slot: crate::hit::SurfaceSlot) -> Option<ctk_scene::SurfaceId> { None }
    fn build(&mut self, ctx: &mut BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, Self::Target, Self::Key>);
    #[cfg(debug_assertions)]
    fn verify_cached(&self, _ctx: &mut BuildInputs<'_, '_, Self>, _out: &mut PaintCtx<'_, Self::Target, Self::Key>) -> bool { false }
    fn accessibility(&self, _ctx: &Self::BuildCtx<'_>, _tree: &mut TreeBuilder<Self::Key>) {}

    fn handle(
        &mut self,
        _ctx: &mut Self::EventCtx<'_>,
        _hit: Option<&RoutedHit<Self::Target, Self::Key>>,
        _hit_rect: Rect,
        _input: ComponentInput<'_, Self::Target, Self::Key>,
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

pub(crate) type ComponentHit<C> = (RoutedHit<<C as Component>::Target, <C as Component>::Key>, Rect);
pub(super) type HitContext<'a, C> = (&'a OwnedHits<<C as Component>::Target, <C as Component>::Key>, &'a [crate::ScrollHitOffset]);
type ComponentCache<C> = SubtreeCache<CacheInputs<C>, <C as Component>::Target, <C as Component>::Key>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PointerAdmission {
    Allow,
    Suppress,
    PenCancelTouch,
}

pub(crate) fn point_in_expanded_rect(rect: Rect, pos: [f32; 2], slop: f32) -> bool {
    let s = slop.max(0.0);
    !rect.is_empty() && pos[0] >= rect.x - s && pos[0] < rect.max_x() + s && pos[1] >= rect.y - s && pos[1] < rect.max_y() + s
}

pub(crate) fn point_in_expanded_bounds(
    rect: Rect, mask: Option<&ctk_scene::HitMask>, pos: [f32; 2], slop: f32, curve: ctk_scene::CornerCurve,
) -> bool {
    point_in_expanded_rect(rect, pos, slop) && mask.is_none_or(|m| m.contains_expanded(rect, pos, slop, curve))
}

#[derive(Clone)]
struct PressRecord {
    rect: Rect, mask: Option<ctk_scene::HitMask>, slop: f32,
    activate_on: crate::ActivateOn, eligible: bool, tap_live: bool,
    dismiss: Option<([f32; 2], Vec<ctk_scene::SurfaceId>)>,
    adjust_origin: Option<[f32; 2]>, adjusted_to: Option<[f32; 2]>,
}

impl PressRecord {
    fn track_adjustment(&mut self, event: &PointerEvent) {
        if self.adjusted_to.is_some() || self.adjust_origin.is_some_and(|origin| event.moved_past(origin)) {
            self.adjusted_to = Some(event.pos);
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct TapTarget<K, T> { owner: K, target: T, key: Option<u64>, role: TapRole }

impl<K: PartialEq, T: PartialEq> PartialEq for TapTarget<K, T> {
    fn eq(&self, other: &Self) -> bool {
        match (self.key, other.key) {
            (Some(a), Some(b)) => a == b,
            (None, None) => self.owner == other.owner && self.target == other.target,
            _ => false,
        }
    }
}

enum TapObservation<C: Component> {
    Continue(PointerEvent, Option<LeafOffers>, Option<gestures::MountedDownPlan<C>>),
    DirectText(PointerEvent),
    Handled((Update<C::Msg>, CaptureTransition)),
}

type PressSlot<K, T> = fn(&mut ActivePress<K, T>) -> &mut Option<(K, T)>;

struct ActivePress<K, T> {
    pressed: Option<(K, T)>,
    record: Option<PressRecord>,
    contact: Option<(K, T)>,
}

impl<K, T> ActivePress<K, T> {
    fn is_empty(&self) -> bool {
        self.pressed.is_none() && self.record.is_none() && self.contact.is_none()
    }
}

struct InteractionState<K, T> {
    hovered: Option<(K, T)>,
    presses: PressMap<ActivePress<K, T>>,
    clicks: [contact_gestures::TapSequence<TapTarget<K, T>>; ContactLane::COUNT],
    drained_taps: Vec<(contact_gestures::TapDevice, u64)>,
    owner_revs: HashMap<K, (u64, u64)>,
}

impl<K, T> Default for InteractionState<K, T> {
    fn default() -> Self {
        Self {
            hovered: None,
            presses: PressMap::new(),
            clicks: Default::default(),
            drained_taps: Vec::new(),
            owner_revs: HashMap::new(),
        }
    }
}

impl<K, T> InteractionState<K, T> {
    fn clear_all_clicks(&mut self) {
        for clicks in &mut self.clicks {
            clicks.clear();
        }
    }

    fn clear_drained_lane(&mut self, lane: ContactLane) {
        self.drained_taps.retain(|&(dev, _)| ContactLane::from_tap_device(dev) != lane);
    }
}

impl<K: Eq + Hash + Clone, T> InteractionState<K, T> {
    fn bump_in(owner_revs: &mut HashMap<K, (u64, u64)>, key: &K) {
        let rev = owner_revs.entry(key.clone()).or_insert((0, 0));
        *rev = (rev.0.wrapping_add(1), rev.1.wrapping_add(1));
    }
    fn bump(&mut self, key: &K) { Self::bump_in(&mut self.owner_revs, key); }
    fn bump_focus(&mut self, key: &K) {
        let rev = self.owner_revs.entry(key.clone()).or_insert((0, 0));
        rev.1 = rev.1.wrapping_add(1);
    }
    fn read_owners(&self, key: &K, subtree: &RetainedSubtree<T, K>) -> Vec<(K, (u64, u64))> {
        if !subtree.used_interaction() { return Vec::new(); }
        let focus = subtree.used_focus();
        std::iter::once(key).chain(subtree.distinct_hit_owners().iter().filter(|owner| *owner != key))
            .map(|o| { let r = self.owner_rev(o); (o.clone(), (r.0, if focus { r.1 } else { 0 })) }).collect()
    }

    fn owner_rev(&self, key: &K) -> (u64, u64) { self.owner_revs.get(key).copied().unwrap_or((0, 0)) }

    fn replace_slot(
        slot: &mut Option<(K, T)>, owner_revs: &mut HashMap<K, (u64, u64)>, next: Option<(K, T)>,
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

    fn take_slot(slot: &mut Option<(K, T)>, owner_revs: &mut HashMap<K, (u64, u64)>) -> Option<(K, T)> {
        let prev = slot.take()?;
        Self::bump_in(owner_revs, &prev.0);
        Some(prev)
    }

    fn prune_empty(&mut self, press: PressId) {
        if self.presses.get(press).is_some_and(ActivePress::is_empty) {
            self.presses.take(press);
        }
    }

    fn entry_mut(&mut self, press: PressId) -> &mut ActivePress<K, T> {
        if !self.presses.contains(press) {
            self.presses.insert(press, ActivePress { pressed: None, record: None, contact: None });
        }
        self.presses.get_mut(press).unwrap()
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

    fn set_press_slot(&mut self, press: PressId, next: Option<(K, T)>, slot: PressSlot<K, T>) -> bool
    where
        T: PartialEq,
    {
        if next.is_none() && !self.presses.contains(press) { return false; }
        if !self.presses.contains(press) {
            self.presses.insert(press, ActivePress { pressed: None, record: None, contact: None });
        }
        let changed = Self::replace_slot(slot(self.presses.get_mut(press).unwrap()), &mut self.owner_revs, next);
        self.prune_empty(press);
        changed
    }

    fn clear_press_slot_if(
        &mut self, mut pred: impl FnMut(&K, &T) -> bool, clear_record: bool, slot: PressSlot<K, T>,
    ) -> bool {
        let owner_revs = &mut self.owner_revs;
        let mut cleared = false;
        self.presses.retain(|_, entry| {
            if slot(entry).as_ref().is_some_and(|(k, t)| pred(k, t)) {
                if clear_record { entry.record = None; }
                Self::take_slot(slot(entry), owner_revs);
                cleared = true;
            }
            !entry.is_empty()
        });
        cleared
    }

    fn priority_slot(&self, pick: impl Fn(PressId, &ActivePress<K, T>) -> Option<&(K, T)>) -> Option<&(K, T)> {
        ContactLane::PRIORITY.into_iter().find_map(|lane| {
            self.presses.iter().filter(|(p, _)| p.lane() == lane).find_map(|(p, a)| pick(p, a))
        })
    }

    fn set_pressed(&mut self, press: PressId, next: Option<(K, T)>) -> bool where T: PartialEq {
        self.set_press_slot(press, next, |e| &mut e.pressed)
    }

    fn set_record(&mut self, press: PressId, record: Option<PressRecord>) {
        if record.is_none() && !self.presses.contains(press) { return; }
        self.entry_mut(press).record = record;
        self.prune_empty(press);
    }

    fn press_record(&self, press: PressId) -> Option<&PressRecord> { self.presses.get(press).and_then(|e| e.record.as_ref()) }
    fn press_record_mut(&mut self, press: PressId) -> Option<&mut PressRecord> { self.presses.get_mut(press).and_then(|e| e.record.as_mut()) }

    fn take_pressed(&mut self, press: PressId) -> Option<(K, T)> {
        let entry = self.presses.get_mut(press)?;
        entry.record = None;
        let prev = Self::take_slot(&mut entry.pressed, &mut self.owner_revs);
        self.prune_empty(press);
        prev
    }

    fn clear_contact(&mut self, press: PressId) {
        let Some(entry) = self.presses.get_mut(press) else { return };
        if let Some(record) = entry.record.as_mut() { record.tap_live = false; }
        Self::take_slot(&mut entry.contact, &mut self.owner_revs);
        self.prune_empty(press);
    }

    fn clear_contact_if(&mut self, pred: impl FnMut(&K, &T) -> bool) -> bool {
        self.clear_press_slot_if(pred, false, |e| &mut e.contact)
    }

    fn set_contact(&mut self, press: PressId, next: Option<(K, T)>) -> bool where T: PartialEq {
        self.set_press_slot(press, next, |e| &mut e.contact)
    }

    fn contact(&self) -> Option<&(K, T)> { self.priority_slot(|_, a| a.contact.as_ref()) }
    fn pressed_of(&self, press: PressId) -> Option<&(K, T)> { self.presses.get(press).and_then(|e| e.pressed.as_ref()) }
    fn pressed(&self, shows_press: impl Fn(PressId) -> bool) -> Option<&(K, T)> {
        self.priority_slot(|p, a| shows_press(p).then_some(a.pressed.as_ref()).flatten())
    }

    fn clear_pressed_if(&mut self, pred: impl FnMut(&K, &T) -> bool) -> bool {
        self.clear_press_slot_if(pred, true, |e| &mut e.pressed)
    }

    fn update_press_bounds(
        &mut self, press: PressId, pos: [f32; 2], live: Option<Option<(Rect, Option<ctk_scene::HitMask>)>>, within_target: bool,
        curve: ctk_scene::CornerCurve,
    ) -> bool {
        let Some(record) = self.press_record_mut(press) else { return within_target };
        if !record.eligible { record.tap_live = false; return false; }
        let in_bounds = match live {
            Some(Some((rect, mask))) => { (record.rect, record.mask) = (rect, mask); point_in_expanded_bounds(rect, record.mask.as_ref(), pos, record.slop, curve) }
            Some(None) => false,
            None if !record.rect.is_empty() => point_in_expanded_bounds(record.rect, record.mask.as_ref(), pos, record.slop, curve),
            None => within_target,
        };
        if !in_bounds { (record.eligible, record.tap_live) = (false, false); }
        record.eligible
    }

    fn activates_on_release(&self, press: PressId) -> bool {
        self.press_record(press).is_none_or(|record| record.activate_on == crate::ActivateOn::Release)
    }

    fn take_pressed_routed(&mut self, press: PressId) -> Option<RoutedHit<T, K>> {
        self.take_pressed(press).map(|(owner, target)| RoutedHit { owner, target })
    }

    fn fill_snapshot(
        &self,
        out: &mut InteractionSnapshot<K, T>,
        focus: &FocusManager,
        shows_press: impl Fn(PressId) -> bool,
    ) where
        T: Clone + PartialEq,
    {
        if out.hovered != self.hovered {
            out.hovered = self.hovered.clone();
        }
        out.pressed.clear();
        out.contact.clear();
        for (press, entry) in self.presses.iter() {
            if let Some(ref p) = entry.pressed && shows_press(press) {
                out.pressed.push(p.clone());
            }
            if let Some(ref c) = entry.contact {
                out.contact.push(c.clone());
            }
        }
        out.focused_node = focus.focused();
        out.focus_visible = focus.focus_visible();
        out.menu_opener = focus.menu_opener().map(|(_, node)| node);
    }

    fn snapshot(&self, focus: &FocusManager, shows_press: impl Fn(PressId) -> bool) -> InteractionSnapshot<K, T>
    where
        T: Clone + PartialEq,
    {
        let mut out = InteractionSnapshot::empty();
        self.fill_snapshot(&mut out, focus, shows_press);
        out
    }
}

pub struct SemanticLayout<K: Eq + Hash> {
    pub update: TreeUpdate,
    bounds: HashMap<NodeId, crate::retained::TransformA11yBounds>,
    owners: Arc<NodeOwners<K>>,
    mounts: HashMap<K, MountId>,
}
impl<K: Eq + Hash + Clone> SemanticLayout<K> {
    pub fn project_bounds(
        &self,
        update: &mut TreeUpdate,
        mut scroll_offset: impl FnMut(TransformId) -> Option<f32>,
        mut transform_offset: impl FnMut(TransformId) -> Option<[f32; 2]>,
    ) {
        for (id, node) in &mut update.nodes {
            if let Some(bounds) = self.bounds.get(id) {
                bounds.apply(node, &mut scroll_offset, &mut transform_offset);
            }
        }
    }
    pub fn project_scroll_bounds_in_place(
        &mut self,
        mut scroll_offset: impl FnMut(TransformId) -> Option<f32>,
        mut transform_offset: impl FnMut(TransformId) -> Option<[f32; 2]>,
    ) {
        for (id, node) in &mut self.update.nodes {
            if let Some(bounds) = self.bounds.get(id) && let Some(y) = bounds.scroll.and_then(|scroll| scroll_offset(scroll.transform)) {
                bounds.apply(node, |_| Some(y), &mut transform_offset);
            }
        }
    }
    pub fn owner_mount(&self, node: NodeId) -> Option<(K, MountId)> {
        let owner = self.owners.owner_of(node)?;
        let mount = *self.mounts.get(&owner)?;
        Some((owner, mount))
    }
}

struct HeldPointer {
    due: Option<u64>,
    event: PointerEvent,
    layout: u64,
}

#[derive(Clone, Copy, Debug)]
struct PressMotion {
    origin: [f32; 2],
    moved: bool,
}

pub struct Components<C: Component> {
    entries: Vec<C>,
    popups: Vec<ctk_scene::SurfaceEntry>,
    popup_triggers: Vec<(C::Key, crate::PopupTrigger)>,
    pen_surfaces: Vec<Rect>,
    input_mounts: Vec<MountId>,
    index: HashMap<C::Key, usize>,
    caches: HashMap<C::Key, ComponentCache<C>>,
    mounts: MountRegistry<C::Key>,
    focus: FocusManager,
    focus_owners: HashMap<NodeId, (C::Key, C::Key)>,
    fallback_focus: Option<NodeId>,
    mounted_focus: Option<NodeId>,
    pruned_focus_owner: Option<(C::Key, NodeId)>,
    pub(crate) dispatcher: InputDispatcher<C::Key>,
    gesture_policy: contact_gestures::Policy,
    double_click: DoubleClickPolicy,
    display_density: crate::DisplayDensity,
    gestures: PressMap<gestures::MountedContacts<C>>,
    waiting: PressMap<gestures::WaitingPress<C>>,
    captions: PressMap<gestures::CaptionHandle>,
    press_motion: PressMap<PressMotion>,
    intentional_cancel: Option<PressId>,
    pen_down: Vec<u64>,
    suppressed_touches: Vec<u64>,
    deadlines: Vec<(u64, u64, Update<C::Msg>)>,
    held_pointers: PressMap<HeldPointer>,
    precise_scroll: Option<PreciseScrollOwner<C::Target, C::Key>>,
    interaction: InteractionState<C::Key, C::Target>,
    build_snapshot: Arc<InteractionSnapshot<C::Key, C::Target>>,
    scratch_presses: Vec<PressId>,
    transitions: RefCell<ControlTransitions<C::Key>>,
    retired: Vec<crate::retained::RetiredSurface<C::Key>>,
    a11y_owners: RefCell<Arc<NodeOwners<C::Key>>>,
    declares_a11y: bool,
    reconcile_repaint: bool,
    last_transforms: Vec<(TransformId, [f32; 2])>,
    corner_curve: ctk_scene::CornerCurve,
}

impl<C: Component> Components<C> {
    pub fn new(corner_curve: ctk_scene::CornerCurve) -> Self {
        Self {
            entries: Vec::new(), popups: Vec::new(), popup_triggers: Vec::new(), pen_surfaces: Vec::new(), input_mounts: Vec::new(), index: HashMap::new(), caches: HashMap::new(),
            mounts: MountRegistry::new(), focus: FocusManager::new(),
            focus_owners: HashMap::new(), fallback_focus: None, mounted_focus: None, pruned_focus_owner: None,
            dispatcher: InputDispatcher::new(), gesture_policy: contact_gestures::Policy::logical(1.), double_click: DoubleClickPolicy::default(), display_density: crate::DisplayDensity::DEFAULT, gestures: PressMap::new(), waiting: PressMap::new(), captions: PressMap::new(), press_motion: PressMap::new(), intentional_cancel: None, pen_down: Vec::new(), suppressed_touches: Vec::new(), deadlines: Vec::new(), held_pointers: PressMap::new(), precise_scroll: None, interaction: InteractionState::default(),
            build_snapshot: Arc::new(InteractionSnapshot::empty()), scratch_presses: Vec::new(),
            transitions: RefCell::new(ControlTransitions::new()), retired: Vec::new(),
            a11y_owners: RefCell::new(Arc::default()), declares_a11y: true, reconcile_repaint: false, last_transforms: Vec::new(), corner_curve,
        }
    }

    pub fn corner_curve(&self) -> ctk_scene::CornerCurve {
        self.corner_curve
    }

    pub fn gesture_policy(&self) -> contact_gestures::Policy { self.gesture_policy }

    pub fn set_gesture_policy(&mut self, policy: contact_gestures::Policy) { self.gesture_policy = policy; }

    pub fn double_click_policy(&self) -> DoubleClickPolicy { self.double_click }

    pub fn set_double_click_policy(&mut self, policy: DoubleClickPolicy) { self.double_click = policy; }

    pub fn display_density(&self) -> crate::DisplayDensity { self.display_density }

    pub fn set_display_density(&mut self, density: crate::DisplayDensity) { self.display_density = density; }

    pub fn clear_double_click(&mut self) { self.interaction.clear_all_clicks(); }

    pub(crate) fn clear_tap_dismiss(&mut self, source: PointerSource) {
        if let Some(press) = self.active_press(source) {
            if let Some(record) = self.interaction.press_record_mut(press) {
                record.dismiss = None;
            }
            if let Some(group) = self.gestures.get_mut(press) {
                group.down_dismiss.clear();
            }
        }
    }

    pub fn has_other_live_adjustment(&self, source: PointerSource) -> bool {
        self.dispatcher.has_other_live_adjustment(source) || self.gestures.iter().any(|(p, g)| g.live_adjustment && !g.owns_source(p, source))
    }
    pub(crate) fn clear_adjustment_tap_dismiss(&mut self) {
        let mut presses: Vec<PressId> = self.dispatcher.live_adjustment_presses().collect();
        for (p, g) in self.gestures.iter_mut() {
            if g.live_adjustment { g.down_dismiss.clear(); presses.push(p); }
        }
        for press in presses {
            if let Some(record) = self.interaction.press_record_mut(press) { record.dismiss = None; }
        }
    }
    pub fn take_intentional_cancel(&mut self) -> Option<PressId> { self.intentional_cancel.take() }

    pub fn clear_double_click_if(&mut self, mut pred: impl FnMut(&C::Key) -> bool) {
        for clicks in &mut self.interaction.clicks {
            if clicks.seed_key().is_some_and(|s| pred(&s.owner))
                || clicks.pending_key().is_some_and(|p| pred(&p.owner))
            {
                clicks.clear();
            }
        }
    }

    pub(crate) fn admit_pointer(&mut self, event: &PointerEvent, risk: TouchRisk) -> PointerAdmission {
        match event.source {
            PointerSource::Touch { id } => {
                let mut suppressed = self.suppressed_touches.contains(&id);
                if event.phase != PointerPhase::Move { self.suppressed_touches.retain(|&k| k != id); }
                if event.phase == PointerPhase::Down {
                    suppressed = (!self.pen_down.is_empty() && !event.palm().paired_control)
                        || (event.palm().controls_ignored && risk != TouchRisk::AlwaysAllowFinger);
                    if suppressed { self.suppressed_touches.push(id); }
                }
                if suppressed { PointerAdmission::Suppress } else { PointerAdmission::Allow }
            }
            PointerSource::Pen { tool_id } => match event.phase {
                PointerPhase::Down => {
                    if !self.pen_down.contains(&tool_id) { self.pen_down.push(tool_id); }
                    PointerAdmission::PenCancelTouch
                }
                PointerPhase::Move => { if !self.pen_down.contains(&tool_id) { self.pen_down.push(tool_id); } PointerAdmission::Allow }
                _ => { self.pen_down.retain(|&k| k != tool_id); PointerAdmission::Allow }
            },
            PointerSource::Mouse { .. } => PointerAdmission::Allow,
        }
    }

    pub fn end_pointer_admission(&mut self, source: PointerSource) {
        match source {
            PointerSource::Touch { id } => self.suppressed_touches.retain(|&k| k != id),
            PointerSource::Pen { tool_id } => self.pen_down.retain(|&k| k != tool_id),
            PointerSource::Mouse { .. } => {}
        }
        if let Some(key) = source.tap_device_and_id() {
            self.interaction.drained_taps.retain(|&k| k != key);
        }
        self.waiting.retain(|p, _| !p.source.matches_continuation(source));
    }

    pub fn drained_touch_ids(&self) -> Vec<u64> {
        self.interaction.drained_taps.iter()
            .filter_map(|&(dev, id)| (dev == contact_gestures::TapDevice::Touch).then_some(id))
            .collect()
    }

    pub(crate) fn observe_press_motion(&mut self, press: PressId, event: &PointerEvent) {
        if !press.source.matches_continuation(event.source) { return; }
        match event.phase {
            PointerPhase::Down => {
                if !self.press_motion.contains(press) {
                    if self.press_motion.len() > 64 {
                        self.prune_press_motion();
                    }
                    self.press_motion.insert(press, PressMotion { origin: event.pos, moved: false });
                }
            }
            PointerPhase::Move | PointerPhase::Up => {
                if let Some(motion) = self.press_motion.get_mut(press) {
                    motion.moved |= event.moved_past(motion.origin);
                }
            }
            PointerPhase::Cancel | PointerPhase::Leave => {}
        }
    }

    pub fn press_moved(&self, press: PressId) -> bool {
        self.press_motion.get(press).is_some_and(|motion| motion.moved)
    }

    pub fn prune_press_motion(&mut self) {
        let dispatcher = &self.dispatcher;
        let gestures = &self.gestures;
        let captions = &self.captions;
        self.press_motion.retain(|press, _| {
            dispatcher.has_press_capture(press) || gestures.contains(press) || captions.contains(press)
        });
    }

    pub fn set_reduced_motion(&mut self, reduced: bool) {
        let mut transitions = self.transitions.borrow_mut();
        if transitions.reduced_motion() != reduced {
            for owner in transitions.press_owners() {
                self.interaction.bump(&owner);
            }
        }
        transitions.set_reduced_motion(reduced);
        if reduced { self.retired.clear(); }
    }

    pub fn sync_transition_theme(&mut self, epoch: u64) {
        self.transitions.borrow_mut().sync_theme_epoch(epoch);
    }

    pub fn handoff_page_swipe(&mut self, owner: &C::Key, stack: u64, handoff: Option<crate::PageSwipeHandoff>) {
        self.transitions.borrow_mut().handoff_page_swipe(owner, stack, handoff);
    }

    pub fn show_page(&mut self, owner: &C::Key, show: crate::PageShow) -> crate::PageSlide {
        self.transitions.borrow_mut().show_page(owner, show)
    }

    pub fn has_active_transitions(&self) -> bool {
        self.reconcile_repaint || self.transitions.borrow().has_active() || !self.retired.is_empty()
    }

    pub fn set_fallback_focus(&mut self, node: Option<NodeId>) {
        self.fallback_focus = node;
    }

    pub fn mounts(&self) -> &MountRegistry<C::Key> { &self.mounts }
    pub fn target_is_live(&self, target: &C::Target) -> bool {
        self.owner_is_mounted(target) && C::target_mount(target).is_none_or(|mount| self.input_mounts.contains(&mount))
    }
    pub(crate) fn owner_is_mounted(&self, target: &C::Target) -> bool { C::target_mount(target).is_none_or(|mount| self.mounts.is_live(mount)) }
    pub fn mount_id(&self, key: &C::Key) -> Option<MountId> { self.mounts.get(key) }
    pub fn focus(&self) -> &FocusManager { &self.focus }
    pub fn focus_mut(&mut self) -> &mut FocusManager { &mut self.focus }

    pub fn accessibility_active(&self) -> bool { self.declares_a11y }

    pub fn set_accessibility_active(&mut self, active: bool) -> bool {
        self.declares_a11y = active;
        active && self.caches.values().any(|c| c.last_visible && !c.subtree.declares_a11y())
    }

    pub fn push(&mut self, component: C) {
        let key = component.key();
        let _ = self.mounts.mount(&key);
        if let Some(&idx) = self.index.get(&key) {
            self.caches.remove(&key);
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
        let mut cancel_upd = Update::ignored();
        let mut transition = CaptureTransition::Unchanged;
        let to_cancel = self.collect_presses(|_, owner| {
            owner.is_some_and(|o| !keys.iter().any(|k| k == o))
        });
        for press in to_cancel {
            let (upd, tr) = self.cancel_press_now(press, ctx, now_ns);
            cancel_upd.merge(upd);
            transition.merge(tr);
        }
        if let Some(focused) = self.focus.focused()
            && [self.render_owner_of(focused), self.event_owner_of(focused)].into_iter()
                .flatten().any(|owner| !keys.contains(&owner))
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
        self.interaction.clear_pressed_if(|k, _| !self.index.contains_key(k));
        self.interaction.clear_contact_if(|k, _| !self.index.contains_key(k));
        for clicks in &mut self.interaction.clicks {
            if clicks.seed_key().is_some_and(|s| !self.index.contains_key(&s.owner)) {
                clicks.clear_seed();
            }
        }
        self.focus.reconcile_mounts(&self.mounts);
    }

    pub fn next_timer_ns(&self) -> Option<u64> {
        self.gestures
            .values()
            .filter_map(|g| g.deadline())
            .chain(self.deadlines.iter().map(|(_, due, _)| *due))
            .chain(self.held_pointers.iter().filter_map(|(press, held)| {
                self.dispatcher.has_press_capture(press).then_some(held.due).flatten()
            }))
            .chain(self.precise_scroll.as_ref().and_then(|owner| owner.release_ns))
            .min()
    }

    pub(crate) fn release_idle_scroll(&mut self, ctx: &mut C::EventCtx<'_>, now_ns: u64) -> Update<C::Msg> {
        if self.precise_scroll.as_ref().and_then(|owner| owner.release_ns).is_none_or(|due| due > now_ns) { return Update::ignored(); }
        let Some(owner) = self.precise_scroll.take() else { return Update::ignored() };
        self.release_scroll_view(ctx, &owner.hit, now_ns)
    }

    fn release_scroll_view(&mut self, ctx: &mut C::EventCtx<'_>, hit: &RoutedHit<C::Target, C::Key>, now_ns: u64) -> Update<C::Msg> {
        let Some(&idx) = self.index.get(&hit.owner) else { return Update::ignored() };
        self.entries[idx].scroll_view(ctx, &hit.target).map_or_else(Update::ignored, |view| view.release_scroll(now_ns))
    }

    pub(crate) fn hold_pointer(&mut self, press: PressId, event: PointerEvent, due_ns: Option<u64>) {
        if let Some(owner) = self.dispatcher.captured_owner_of(press) {
            let layout = self.held_pointers.get(press)
                .map_or_else(|| Self::held_layout_signature_in(&self.caches, &owner), |prev| prev.layout);
            self.held_pointers.insert(press, HeldPointer { due: due_ns, event, layout });
        } else {
            self.held_pointers.take(press);
        }
    }

    fn reaim_held_pointer(&mut self, now_ns: u64) {
        let dispatcher = &self.dispatcher;
        self.held_pointers.retain(|press, held| {
            if !dispatcher.has_press_capture(press) { return false; }
            held.due = Some(held.due.map_or(now_ns, |existing| existing.min(now_ns)));
            true
        });
    }

    fn held_layout_signature_in(caches: &HashMap<C::Key, ComponentCache<C>>, owner: &C::Key) -> u64 {
        let mut state = std::collections::hash_map::DefaultHasher::new();
        if let Some(cache) = caches.get(owner) {
            cache.last_translation.map(f32::to_bits).hash(&mut state);
            crate::retained::rect_bits(cache.subtree.base_rect).hash(&mut state);
            for scroll in &cache.subtree.scrolls {
                (scroll.viewport_size.width.to_bits(), scroll.viewport_size.height.to_bits(),
                    scroll.content_size.width.to_bits(), scroll.content_size.height.to_bits()).hash(&mut state);
            }
        }
        std::hash::Hasher::finish(&state)
    }

    pub fn take_held_pointer(&mut self, now_ns: u64) -> Option<PointerEvent> {
        if self.held_pointers.is_empty() { return None; }
        let dispatcher = &self.dispatcher;
        self.held_pointers.retain(|press, _| dispatcher.has_press_capture(press));
        let earliest = self.held_pointers.iter()
            .filter_map(|(press, held)| held.due.filter(|&due| due <= now_ns).map(|due| (press, due)))
            .min_by_key(|&(_, due)| due)
            .map(|(press, _)| press)?;
        let held = self.held_pointers.get_mut(earliest)?;
        held.due = None;
        Some(held.event.held_at(now_ns))
    }

    pub fn schedule(&mut self, key: u64, deadline: Option<(u64, Update<C::Msg>)>) {
        self.deadlines.retain(|(scheduled, ..)| *scheduled != key);
        self.deadlines.extend(deadline.map(|(due, update)| (key, due, update)));
    }

    pub(crate) fn take_due(&mut self, now_ns: u64) -> Update<C::Msg> {
        let (due, pending) = std::mem::take(&mut self.deadlines).into_iter().partition::<Vec<_>, _>(|(_, due, _)| *due <= now_ns);
        self.deadlines = pending;
        due.into_iter().fold(Update::ignored(), |mut update, (.., fired)| { update.merge(fired); update })
    }

    pub fn reconcile_long_press_target(&mut self, hits: &OwnedHits<C::Target, C::Key>) -> bool
    where C::Target: Clone + PartialEq {
        if self.gestures.is_empty() && self.interaction.presses.is_empty() && self.waiting.is_empty() {
            return false;
        }
        self.waiting.retain(|p, w| {
            let live = hits.contains_owned_target(&w.hit.0.owner, &w.hit.0.target);
            if !live && let Some(key) = p.source.tap_device_and_id() && !self.interaction.drained_taps.contains(&key) {
                self.interaction.drained_taps.push(key);
            }
            live
        });
        let before = self.contact().cloned();
        let mut disarmed = false;
        let mut synced = std::mem::take(&mut self.scratch_presses);
        synced.clear();
        for (press, g) in self.gestures.iter_mut() {
            let armed = g.deadline().is_some();
            g.reconcile(hits);
            disarmed |= armed && g.deadline().is_none();
            synced.push(press);
        }
        for (press, entry) in self.interaction.presses.iter_mut() {
            if let Some(record) = entry.record.as_mut()
                && (record.eligible || record.tap_live)
                && entry.pressed.as_ref().is_some_and(|(k, t)| !hits.contains_owned_target(k, t))
            {
                record.eligible = false;
                record.tap_live = false;
            }
            if !synced.contains(&press) {
                synced.push(press);
            }
        }
        for &press in &synced {
            self.sync_contact(press);
        }
        self.scratch_presses = synced;
        if before.as_ref() != self.contact() {
            self.reconcile_repaint = true;
        }
        disarmed
    }

    fn derived_contact(&self, press: PressId) -> Option<(C::Key, C::Target)>
    where C::Target: Clone {
        if let Some(g) = self.gestures.get(press).filter(|g| !g.is_direct()) {
            g.pending_tap_contact()
        } else if self.interaction.press_record(press).is_some_and(|record| record.tap_live) {
            self.interaction.pressed_of(press).cloned()
        } else {
            None
        }
    }

    pub(crate) fn sync_contact(&mut self, press: PressId) -> bool
    where C::Target: Clone + PartialEq {
        let next = self.derived_contact(press);
        self.interaction.set_contact(press, next)
    }

    pub fn press_scale_at(&self, owner: &C::Key, key: impl Hash, now_ns: u64) -> f32 {
        let scoped = crate::tree::hash_key((owner, crate::tree::hash_key(("press", key))));
        self.transitions.borrow().press_scale_at(scoped, now_ns)
    }

    pub fn get(&self, key: &C::Key) -> Option<&C> { self.index.get(key).map(|&i| &self.entries[i]) }
    #[cfg(test)]
    pub(crate) fn get_mut(&mut self, key: &C::Key) -> Option<&mut C> { self.index.get(key).copied().map(|i| &mut self.entries[i]) }
    pub fn iter(&self) -> std::slice::Iter<'_, C> { self.entries.iter() }
    pub fn revision(&self, key: &C::Key) -> Option<u64> {
        self.caches.get(key).map(|cache| cache.subtree.revision)
    }
    pub fn has_mounted_contact(&self) -> bool { self.gestures.values().any(|g| !g.is_direct()) }
    pub fn press_held_for_drag(&self, press: PressId) -> bool { self.gestures.get(press).is_some_and(gestures::MountedContacts::held_for_drag) }
    pub(crate) fn has_any_press(&self) -> bool { self.dispatcher.has_capture() || !self.gestures.is_empty() }
    pub fn has_mounted_contact_for(&self, press: PressId) -> bool { self.gestures.get(press).is_some_and(|g| !g.is_direct()) }
    pub fn has_mounted_contact_in(&self, lane: ContactLane) -> bool { self.gestures.iter().any(|(p, g)| p.lane() == lane && !g.is_direct()) }
    pub fn has_capture(&self) -> bool { self.has_mounted_contact() || self.dispatcher.has_capture() }
    pub fn has_press_capture(&self, press: PressId) -> bool { self.has_mounted_contact_for(press) || self.dispatcher.has_press_capture(press) || self.waiting.contains(press) }
    pub fn has_lane_capture(&self, lane: ContactLane) -> bool { self.has_mounted_contact_in(lane) || self.dispatcher.has_lane_capture(lane) }
    pub fn active_press(&self, source: PointerSource) -> Option<PressId> {
        self.dispatcher.press_for_source(source)
            .or_else(|| self.gesture_press_for_source(source))
            .or_else(|| self.waiting.press_for_source(source))
            .or_else(|| self.captions.press_for_source(source))
    }
    pub(crate) fn gesture_press_for_source(&self, source: PointerSource) -> Option<PressId> {
        self.gestures.iter().find_map(|(press, g)| g.owns_source(press, source).then_some(press))
    }
    pub fn has_lane_contact(&self, lane: ContactLane) -> bool { self.gestures.any_lane(lane) || self.dispatcher.has_lane_capture(lane) || self.waiting.any_lane(lane) }
    pub fn has_pointer_lane_capture(&self) -> bool { self.has_lane_capture(ContactLane::Mouse) || self.has_lane_capture(ContactLane::Pen) }
    pub fn is_background_touch(&self, event: &PointerEvent) -> bool { event.source.is_touch() && self.has_pointer_lane_capture() }
    pub fn is_exclusive_secondary_touch(&self, event: &PointerEvent) -> bool {
        event.source.is_touch() && self.dispatcher.has_exclusive_touch_capture()
            && !self.dispatcher.matches_capture_in(ContactLane::Touch, event.source)
    }
    pub fn captured_owner(&self) -> Option<C::Key> { self.dispatcher.captured_owner() }
    pub fn captured_primary_owner(&self) -> Option<C::Key> { self.dispatcher.captured_primary_owner() }
    pub fn captured_owner_of(&self, press: PressId) -> Option<C::Key> { self.dispatcher.captured_owner_of(press) }
    pub fn captured_owner_in(&self, lane: ContactLane) -> Option<C::Key> { self.dispatcher.captured_owner_in(lane) }
    pub fn has_captured_owner(&self, owner: &C::Key) -> bool { self.dispatcher.captured_owners().any(|c| c == owner) }
    pub fn pointer_owner(&self) -> Option<C::Key> {
        self.dispatcher.captured_owner().or_else(|| {
            ContactLane::PRIORITY.into_iter().find_map(|lane| self.gestures.find_lane(lane).and_then(|(_, g)| g.owner()))
        })
    }
    pub fn a11y_owner_of(&self, node: NodeId) -> Option<C::Key> {
        self.a11y_owners.borrow().owner_of(node)
    }
    pub fn hovered(&self) -> Option<&(C::Key, C::Target)> { self.interaction.hovered.as_ref() }
    pub fn pressed(&self) -> Option<&(C::Key, C::Target)> {
        self.interaction.pressed(|press| self.dispatcher.shows_press(press))
    }
    pub fn contact(&self) -> Option<&(C::Key, C::Target)> { self.interaction.contact() }
    pub fn pressed_of(&self, press: PressId) -> Option<&(C::Key, C::Target)> {
        self.interaction.pressed_of(press).filter(|_| self.dispatcher.shows_press(press))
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
        if let Some(ref r) = render { self.interaction.bump_focus(r); }
        if let Some(ref e) = event && render.as_ref() != Some(e) {
            self.interaction.bump_focus(e);
        }
    }

    pub fn focus_when_mounted(&mut self, node: NodeId) { self.mounted_focus = Some(node); }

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

    fn tap_is_text(&self) -> bool {
        self.interaction.clicks.iter().any(|clicks| {
            clicks.seed_key().or_else(|| clicks.pending_key()).is_some_and(|t| t.role == TapRole::Text)
        })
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
            let stayed = node.and_then(|id| self.event_owner_of(id)).as_ref() == Some(&old_event);
            if !stayed && !self.tap_is_text() {
                for clicks in &mut self.interaction.clicks {
                    if clicks.seed_key().is_some_and(|s| s.owner == old_event) {
                        clicks.clear_seed();
                    }
                }
            }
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
        self.traverse_focus_in(ctx, None, backwards)
    }

    pub fn traverse_focus_in<'p>(
        &mut self,
        ctx: &mut C::EventCtx<'p>,
        scope: Option<crate::FocusScopeId>,
        backwards: bool,
    ) -> (Option<NodeId>, Update<C::Msg>) {
        let Some(next) = self.focus.peek_traverse_in(scope, backwards) else {
            return (None, Update::ignored());
        };
        let (_, upd) = self.transition_focus(ctx, Some(next), FocusModality::Keyboard);
        (Some(next), upd)
    }

    fn bump_menu_opener(&mut self, prev: Option<(MountId, NodeId)>) {
        let next = self.focus.menu_opener();
        if prev == next { return; }
        for (mount, node) in [prev, next].into_iter().flatten() {
            if let Some(owner) = self.mounts.key_of(mount).cloned() {
                self.interaction.bump(&owner);
                self.interaction.bump_focus(&owner);
            }
            self.bump_focus_owners(Some(node));
        }
    }

    pub fn push_focus_scope(&mut self, kind: FocusScopeKind, opener: Option<(MountId, NodeId)>) {
        let prev = self.focus.menu_opener();
        self.focus.push_scope(kind, opener);
        self.bump_menu_opener(prev);
    }

    pub fn replace_focus_scope_opener(&mut self, kind: FocusScopeKind, opener: Option<(MountId, NodeId)>) {
        let prev = self.focus.menu_opener();
        self.focus.replace_scope_opener(kind, opener);
        self.bump_menu_opener(prev);
    }

    pub fn pop_focus_scope<'p>(
        &mut self,
        ctx: &mut C::EventCtx<'p>,
        kind: FocusScopeKind,
    ) -> (bool, Update<C::Msg>) {
        let prev = self.focus.menu_opener();
        let (target, popped) = self.focus.pop_scope_target(kind, &self.mounts);
        self.bump_menu_opener(prev);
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

    pub fn rest_translation(&self, key: &C::Key) -> Option<[f32; 2]> { self.caches.get(key).map(|c| c.rest_translation) }

    pub fn interaction_snapshot(&self) -> InteractionSnapshot<C::Key, C::Target>
    where
        C::Target: Clone + PartialEq,
    {
        self.interaction.snapshot(&self.focus, |press| self.dispatcher.shows_press(press))
    }

    pub(crate) fn fill_interaction_snapshot(&self, out: &mut InteractionSnapshot<C::Key, C::Target>)
    where
        C::Target: Clone + PartialEq,
    {
        self.interaction.fill_snapshot(out, &self.focus, |press| self.dispatcher.shows_press(press));
    }

    pub(crate) fn pressed_targets(&self) -> impl Iterator<Item = &(C::Key, C::Target)> + Clone {
        self.interaction.presses.iter()
            .filter(|&(press, _)| self.dispatcher.shows_press(press))
            .filter_map(|(_, entry)| entry.pressed.as_ref())
    }

    pub(crate) fn contact_targets(&self) -> impl Iterator<Item = &(C::Key, C::Target)> + Clone {
        self.interaction.presses.values().filter_map(|entry| entry.contact.as_ref())
    }

    fn hover_press_state(&self, pred: impl Fn(&(C::Key, C::Target)) -> bool) -> Interaction {
        Interaction::NONE
            .with(Interaction::HOVER, self.interaction.hovered.as_ref().is_some_and(&pred))
            .with(Interaction::PRESSED, self.interaction.presses.iter().any(|(p, a)| self.dispatcher.shows_press(p) && a.pressed.as_ref().is_some_and(&pred)))
            .with(Interaction::CONTACT, self.interaction.presses.values().any(|a| a.contact.as_ref().is_some_and(&pred)))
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
        if self.dispatcher.has_pointer_lane_capture() { return false; }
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

    pub fn clear_retired(&mut self, owner: &C::Key) {
        self.retired.retain(|retired| &retired.owner != owner);
        if let Some(cache) = self.caches.get_mut(owner) {
            cache.subtree.surfaces.clear();
            cache.key = None;
        }
    }

    pub fn clear_interaction_if(&mut self, pred: impl Fn(&C::Key, &C::Target) -> bool) -> bool {
        let mut changed = self.clear_hover_if(&pred);
        changed |= self.interaction.clear_pressed_if(&pred);
        changed |= self.interaction.clear_contact_if(&pred);
        changed
    }

    pub fn build_scene<'p>(
        &mut self, ctx: &C::BuildCtx<'p>, viewport: [f32; 2], scale: f32,
        target: &mut SubtreeSpliceTarget<'_, C::Target, C::Key>,
    ) where
        C::Target: Clone + PartialEq + Hash,
    {
        self.build_selected(ctx, (viewport, scale), 0, target, |_| true, |_, _, _| {});
    }

    pub fn build_selected<'p>(
        &mut self,
        ctx: &C::BuildCtx<'p>,
        (viewport, scale): ([f32; 2], f32),
        now_ns: u64,
        target: &mut SubtreeSpliceTarget<'_, C::Target, C::Key>,
        rebuild: impl Fn(&C::Key) -> bool,
        mut on_spliced: impl FnMut(&C, &RetainedSubtree<C::Target, C::Key>, [f32; 2]),
    ) where
        C::Target: Clone + PartialEq + Hash,
    {
        self.reconcile_repaint = false;
        self.last_transforms.clear();
        let prev_focused = self.focus.focused();
        let prev_event = prev_focused.and_then(|id| self.event_owner_of(id));
        let prev_render = prev_focused.and_then(|id| self.render_owner_of(id));
        let presences: Vec<Presence> = self.entries.iter().map(|component| component.presence(ctx)).collect();
        let revoked = self.interaction.hovered.as_ref().is_some_and(|(_, hovered)| self.entries.iter().zip(&presences)
            .any(|(component, presence)| *presence != Presence::Live && self.caches.get(&component.key())
                .is_some_and(|cache| cache.last_visible && cache.live && cache.subtree.hits.iter().any(|hit| &hit.target == hovered))));
        if revoked { self.interaction.clear_hovered(); }
        self.transitions.borrow_mut().step(now_ns, |owner| self.interaction.bump(owner));
        self.transitions.borrow_mut().retiring = self.retired.iter().filter_map(|retired| Some((crate::tree::hash_key((&retired.owner, retired.key)), retired.frame(now_ns)?))).collect();
        for cache in self.caches.values_mut() { cache.last_visible = false; }
        self.focus.begin_frame();
        self.focus_owners.clear();
        let declares_a11y = self.declares_a11y;
        let interaction = &self.interaction;
        let transitions = &self.transitions;
        let focus = &mut self.focus;
        let focus_owners = &mut self.focus_owners;
        let font_epoch = crate::style::with_shared_measurer(|measurer| { measurer.sync_fonts(); measurer.font_epoch() });
        #[cfg(debug_assertions)]
        let verify = *{
            static VERIFY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            VERIFY.get_or_init(|| std::env::var_os("CTK_VERIFY_RETAINED").is_some())
        };
        debug_assert_eq!(target.hits.corner_curve(), self.corner_curve);
        self.popups.clear();
        self.popup_triggers.clear();
        self.pen_surfaces.clear();
        let mut overlays = Vec::new();
        let mut modal = None;
        let build_snapshot = &mut self.build_snapshot;
        let mut snapshot_ready = false;
        for (component, presence) in self.entries.iter_mut().zip(presences) {
            let animate = !self.transitions.borrow().reduced_motion();
            if presence == Presence::Hidden {
                if let Some(cache) = self.caches.get_mut(&component.key()) {
                    cache.last_live_scalars.clear();
                    cache.last_live_clips.clear();
                    if !cache.subtree.surfaces.is_empty() {
                        if animate { cache.subtree.retire_surfaces(&component.key(), &[], now_ns, &mut self.retired); }
                        cache.subtree.surfaces.clear();
                        cache.key = None;
                    }
                }
                continue;
            }
            let key = component.key();
            let translation = component.translation(ctx);
            let contact = self.dispatcher.has_capture();
            let cache = self.caches.entry(key.clone()).or_default();
            let dragged = contact && translation != cache.rest_translation;
            if !contact { cache.rest_translation = translation; }
            let interaction_changed = cache.key.as_ref().is_some_and(|input| input.interaction.iter()
                .any(|(o, (r0, r1))| { let r = interaction.owner_rev(o); r.0 != *r0 || (cache.subtree.used_focus() && r.1 != *r1) }));
            cache.last_visible = true;
            cache.live = presence == Presence::Live;
            cache.last_translation = translation;
            let missing_a11y = declares_a11y && !cache.subtree.declares_a11y();
            let can_reuse = component.can_reuse();
            let retained = !rebuild(&key);
            let hit = !missing_a11y && cache.key.as_ref().is_some_and(|input|
                input.viewport == viewport && input.scale == scale && input.font_epoch == font_epoch
                    && !interaction_changed && input.results.iter().all(crate::async_results::ResultRead::unchanged)
                    && (retained || (can_reuse && input.reusable && input.reads.iter().all(|check| check(ctx)))));
            if !hit {
                let (mut checks, results) = cache.key.take().map_or_else(Default::default, |input| (input.reads, input.results));
                checks.clear();
                let mut inputs = BuildInputs { context: ctx, checks: &mut checks, reusable: true, verify: false };
                if !snapshot_ready {
                    interaction.fill_snapshot(Arc::make_mut(build_snapshot), focus, |press| self.dispatcher.shows_press(press));
                    snapshot_ready = true;
                }
                let mut builder = SubtreeBuilder::with_shared_interaction(viewport, scale, declares_a11y, Arc::clone(build_snapshot), self.corner_curve);
                transitions.borrow_mut().set_current_owner(Some(key.clone()));
                let mut paint = PaintCtx::from_builder(&mut builder).with_mounts(&self.mounts).with_transitions(transitions, now_ns);
                let results = crate::async_results::recording_reads(results, || component.build(&mut inputs, &mut paint));
                transitions.borrow_mut().set_current_owner(None);
                let reusable = can_reuse && inputs.reusable;
                let mut product = builder.finish_owned(cache.subtree.revision, key.clone());
                product.inherit_layer_revisions(&cache.subtree);
                if animate { cache.subtree.retire_surfaces(&key, &product.surfaces, now_ns, &mut self.retired); }
                if cache.subtree.revision == 0 || product != cache.subtree {
                    product.revision = product.revision.wrapping_add(1);
                    cache.subtree = product;
                }
                cache.key = Some(CacheInputs { reads: checks, results, reusable, viewport, scale, font_epoch,
                    interaction: interaction.read_owners(&key, &cache.subtree) });
            } else {
                if let Some(input) = &cache.key { crate::async_results::forward(&input.results); }
                #[cfg(debug_assertions)]
                if verify && !retained {
                    let mut checks = Vec::new();
                    let mut inputs = BuildInputs { context: ctx, checks: &mut checks, reusable: true, verify: true };
                    if !snapshot_ready {
                        interaction.fill_snapshot(Arc::make_mut(build_snapshot), focus, |press| self.dispatcher.shows_press(press));
                        snapshot_ready = true;
                    }
                    let mut builder = SubtreeBuilder::with_shared_interaction(viewport, scale, cache.subtree.declares_a11y(), Arc::clone(build_snapshot), self.corner_curve);
                    let preview_transitions = RefCell::new(transitions.borrow().clone());
                    preview_transitions.borrow_mut().set_current_owner(Some(key.clone()));
                    let mut paint = PaintCtx::from_builder(&mut builder).with_mounts(&self.mounts).with_transitions(&preview_transitions, now_ns);
                    if component.verify_cached(&mut inputs, &mut paint) {
                        let check = builder.finish_owned(cache.subtree.revision, key.clone());
                        assert!(inputs.reusable && cache.subtree.matches_cached(&check), "cached component differs from fresh output");
                    }
                }
            }
            let SubtreeCache { subtree, last_live_scalars, last_live_clips, live, .. } = cache;
            let live = *live;
            if live {
                modal = subtree.modal().or(modal);
                subtree.emit_focus_entries_with(|entry, hit_owner| {
                    focus.register(entry);
                    let event_owner = hit_owner.cloned().unwrap_or_else(|| key.clone());
                    focus_owners.insert(entry.node, (key.clone(), event_owner));
                });
                for &(mut entry, parent_slot) in &subtree.popups {
                    if entry.parent.is_none() && let Some(slot) = parent_slot {
                        entry.parent = component.bind_surface(ctx, slot);
                    }
                    self.popups.push(entry);
                }
                self.popup_triggers.extend(subtree.popup_triggers.iter().map(|&t| (key.clone(), t)));
                self.pen_surfaces.extend(subtree.pen_surfaces.iter().map(|rect| rect.translate(translation[0], translation[1])));
            }
            subtree.update_live_clips(translation, last_live_clips, |k| component.live_clip(ctx, k), target.damage);
            let offsets = subtree.splice_into_with_clips(translation, dragged, live, last_live_clips, target, |_| key.clone(), |slot| component.bind_surface(ctx, slot));
            subtree.apply_live_translations(translation, last_live_clips, last_live_scalars, |k| component.live_scalar(ctx, k), target);
            for band in &subtree.a11y_transforms {
                if band.transform != TransformId::ROOT
                    && let Some(node) = target.transforms.get(band.transform)
                {
                    if let Some((_, off)) = self.last_transforms.iter_mut().find(|(tx, _)| *tx == band.transform) {
                        *off = node.translation;
                    } else {
                        self.last_transforms.push((band.transform, node.translation));
                    }
                }
            }
            if !subtree.overlays.is_empty() { overlays.push((key, translation, offsets, live)); }
            on_spliced(&*component, subtree, translation);
        }
        for (key, translation, offsets, live) in overlays {
            let cache = &self.caches[&key];
            let entry = self.index.get(&key).map(|&i| &self.entries[i]);
            cache.subtree.splice_overlays(offsets, translation, live, &cache.last_live_clips, target, |_| key.clone(), |slot| entry.and_then(|c| c.bind_surface(ctx, slot)));
        }
        self.input_mounts.clear();
        for (_, hit) in target.hits.iter() {
            if let Some(mount) = C::target_mount(hit) && self.input_mounts.last() != Some(&mount) && !self.input_mounts.contains(&mount) {
                self.input_mounts.push(mount);
            }
        }
        self.transitions.borrow_mut().retain_painted(
            |owner| self.caches.get(owner).is_some_and(|cache| cache.last_visible),
            |owner| self.interaction.bump(owner),
        );
        self.retired.retain(|retired| match retired.frame(now_ns) {
            Some(frame) => { retired.splice(frame, target); true }
            None => { target.damage.push(retired.bounds); false }
        });
        let before_modal = self.focus.focused();
        let before_visible = self.focus.focus_visible();
        let before_text = self.focus.focused_takes_text();
        if self.focus.sync_modal(modal, &self.mounts) {
            if self.focus.focused().is_none() {
                self.focus.set_focus(self.fallback_focus, FocusModality::Programmatic);
            }
            if let Some(prev) = before_modal && let Some(owner) = self.event_owner_of(prev) {
                self.pruned_focus_owner = Some((owner, prev));
            }
            if before_visible || self.focus.focus_visible() || before_text || self.focus.focused_takes_text() {
                self.bump_focus_owners(before_modal);
                self.bump_focus_owners(self.focus.focused());
            }
        }
        if let Some(node) = self.mounted_focus.take_if(|node| self.focus.contains_entry(*node)) {
            let modality = self.focus.modality();
            self.reconcile_repaint |= self.update_focus(Some(node), modality);
            let takes_text = self.focus.focused_entry().is_some_and(|entry| entry.takes_text);
            self.focus.set_focused_takes_text(takes_text);
        }
        for lane in 0..ContactLane::COUNT {
            if self.interaction.clicks[lane].seed_key().is_some_and(|s| !self.target_is_live(&s.target) || !target.hits.contains_owned_target(&s.owner, &s.target)) {
                self.interaction.clicks[lane].clear_seed();
            }
        }
        if self.focus.reconcile_mounts(&self.mounts) {
            if let Some(ref r) = prev_render { self.interaction.bump_focus(r); }
            if let (Some(e), Some(prev_node)) = (prev_event.as_ref(), prev_focused) {
                self.interaction.bump_focus(e);
                self.pruned_focus_owner = Some((e.clone(), prev_node));
            }
            if let Some(fallback) = self.fallback_focus {
                let _ = self.focus.set_focus(Some(fallback), FocusModality::Programmatic);
            }
        }
        if !self.held_pointers.is_empty() {
            let dispatcher = &self.dispatcher;
            let caches = &self.caches;
            self.held_pointers.retain(|press, held| {
                let Some(owner) = dispatcher.captured_owner_of(press) else { return false };
                let next = Self::held_layout_signature_in(caches, &owner);
                held.event.viewport = viewport;
                if next != held.layout {
                    held.layout = next;
                    held.due = Some(held.due.map_or(now_ns, |existing| existing.min(now_ns)));
                }
                true
            });
        }
    }

    pub fn publish_input_receipts(&self, regions: &mut ctk_scene::HitTestRegions) {
        regions.3 = self.pen_surfaces.iter().copied().collect();
    }

    pub fn surface_bounds(&self, key: impl Hash) -> Option<Rect> {
        let key = crate::hash_key(("surface", key));
        self.entries.iter().rev().find_map(|component| {
            let cache = self.caches.get(&component.key())?;
            if !cache.last_visible { return None; }
            let [dx, dy] = cache.last_translation;
            cache.subtree.surface_bounds(key).map(|rect| rect.translate(dx, dy))
        })
    }

    pub fn scene_popups(&self) -> &[ctk_scene::SurfaceEntry] {
        &self.popups
    }

    pub fn popup_trigger(&self, node: NodeId) -> Option<&(C::Key, crate::PopupTrigger)> {
        self.popup_triggers.iter().find(|(_, t)| t.node == node)
    }

    pub fn popup_sibling(&self, node: NodeId, forward: bool) -> Option<&(C::Key, crate::PopupTrigger)> {
        let group = self.popup_trigger(node)?.1.group;
        let members: Vec<_> = self.popup_triggers.iter().filter(|(_, t)| t.group == group).collect();
        let at = members.iter().position(|(_, t)| t.node == node)?;
        members.get((at + if forward { 1 } else { members.len() - 1 }) % members.len()).copied()
    }

    pub fn last_transform_offset(&self, id: TransformId) -> Option<[f32; 2]> {
        self.last_transforms.iter().rev().find_map(|&(tx, off)| (tx == id).then_some(off))
    }

    pub fn build_accessibility<'p>(
        &self, ctx: &C::BuildCtx<'p>, tree: TreeBuilder<C::Key>, root_node: Node,
    ) -> TreeUpdate {
        self.build_semantic_layout(ctx, tree, root_node).update
    }

    pub fn build_accessibility_with<'p>(
        &self,
        ctx: &C::BuildCtx<'p>,
        tree: TreeBuilder<C::Key>,
        root_node: Node,
        transform_offset: impl FnMut(TransformId) -> Option<[f32; 2]>,
    ) -> TreeUpdate {
        self.build_semantic_layout_with(ctx, tree, root_node, transform_offset).update
    }

    pub fn build_semantic_layout<'p>(
        &self, ctx: &C::BuildCtx<'p>, tree: TreeBuilder<C::Key>, root_node: Node,
    ) -> SemanticLayout<C::Key> {
        self.build_semantic_layout_with(ctx, tree, root_node, |tx| self.last_transform_offset(tx))
    }

    pub fn build_semantic_layout_with<'p>(
        &self,
        ctx: &C::BuildCtx<'p>,
        mut tree: TreeBuilder<C::Key>,
        root_node: Node,
        mut transform_offset: impl FnMut(TransformId) -> Option<[f32; 2]>,
    ) -> SemanticLayout<C::Key> {
        if let Some(focus) = self.focus.focused() {
            tree = tree.with_requested_focus(Some(focus));
        }
        let mut bounds = HashMap::new();
        for component in &self.entries {
            let key = component.key();
            let cached = self.caches.get(&key);
            tree.emit_keyed(key, |builder| {
                let inert = cached.is_some_and(|cache| cache.last_visible && !cache.live);
                if let Some(cache) = cached.filter(|cache| !inert && cache.last_visible && cache.subtree.has_declared_a11y()) {
                    cache.subtree.emit_declared_a11y(
                        cache.last_translation,
                        |tx| transform_offset(tx).or_else(|| self.last_transform_offset(tx)),
                        &cache.last_live_clips,
                        builder,
                        &mut bounds,
                    );
                }
                if !inert { component.accessibility(ctx, builder); }
                builder.flush_deferred();
            });
        }
        let built = tree.finish(root_node);
        let owners = Arc::new(built.owners);
        *self.a11y_owners.borrow_mut() = owners.clone();
        let mounts = self.entries.iter().filter_map(|component| {
            let key = component.key();
            self.mounts.get(&key).map(|mount| (key, mount))
        }).collect();
        SemanticLayout { update: built.update, bounds, owners, mounts }
    }

    pub fn route_pointer<'p>(
        &mut self, ctx: &mut C::EventCtx<'p>, hits: &OwnedHits<C::Target, C::Key>,
        event: PointerEvent,
    ) -> Update<C::Msg>
    where
        C::Target: Clone + PartialEq,
    {
        if event.phase == PointerPhase::Move && !self.dispatcher.has_lane_capture(ContactLane::of(event.source)) {
            let next = hits.resolve_press(event.pos, &[], Some(event.source)).hit().map(|(r, _)| (r.owner.clone(), r.target.clone()));
            self.route_hover(next);
            return Update::ignored();
        }
        let hit = matches!(event.phase, PointerPhase::Down | PointerPhase::Move | PointerPhase::Up)
            .then(|| hits.resolve_press(event.pos, &[], Some(event.source)).hit().map(|(r, rect)| (r.clone(), rect)))
            .flatten();
        self.route_pointer_entry(ctx, Some((hits, &[])), false, event, hit, Vec::new()).0
    }

    pub fn route_pointer_with_hit<'p>(&mut self, ctx: &mut C::EventCtx<'p>, event: PointerEvent, hit: Option<ComponentHit<C>>) -> Update<C::Msg>
    where C::Target: Clone + PartialEq {
        self.route_pointer_with_hit_tracked(ctx, event, hit).0
    }

    pub fn route_pointer_with_hit_tracked<'p>(&mut self, ctx: &mut C::EventCtx<'p>, event: PointerEvent, hit: Option<ComponentHit<C>>)
        -> (Update<C::Msg>, CaptureTransition) where C::Target: Clone + PartialEq {
        self.route_pointer_entry(ctx, None, false, event, hit, Vec::new())
    }

    pub(crate) fn matches_capture_in(&self, lane: ContactLane, source: PointerSource) -> bool {
        self.dispatcher.matches_capture_in(lane, source)
    }

    pub fn takes_secondary_click(&self, ctx: &C::EventCtx<'_>, source: PointerSource, target: &C::Target) -> bool {
        self.dispatcher.matches_capture_in(ContactLane::of(source), source) || C::takes_secondary_press(ctx, target)
    }

    pub(crate) fn route_mounted_pointer<'p>(
        &mut self, ctx: &mut C::EventCtx<'p>, hits: &OwnedHits<C::Target, C::Key>,
        scrolls: &[crate::ScrollHitOffset], event: PointerEvent, current: Option<ComponentHit<C>>,
    ) -> (Update<C::Msg>, CaptureTransition) where C::Target: Clone + PartialEq {
        self.route_pointer_entry(ctx, Some((hits, scrolls)), true, event, current, Vec::new())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn route_mounted_pointer_with_dismiss<'p>(
        &mut self, ctx: &mut C::EventCtx<'p>, hits: &OwnedHits<C::Target, C::Key>,
        scrolls: &[crate::ScrollHitOffset], event: PointerEvent, current: Option<ComponentHit<C>>,
        tap_dismiss: Vec<ctk_scene::SurfaceId>,
    ) -> (Update<C::Msg>, CaptureTransition) where C::Target: Clone + PartialEq {
        self.route_pointer_entry(ctx, Some((hits, scrolls)), true, event, current, tap_dismiss)
    }

    fn dropped_adjustment(&mut self, press: Option<PressId>, event: &PointerEvent) -> Option<PointerEvent> {
        if event.phase != PointerPhase::Cancel || event.is_palm_rollback() || !crate::allows_drag_scroll(event.source) {
            return None;
        }
        let press = press.filter(|&p| self.dispatcher.has_press_capture(p))?;
        let record = self.interaction.press_record_mut(press)?;
        let pos = record.adjusted_to?;
        record.eligible = false;
        record.tap_live = false;
        record.dismiss = None;
        self.interaction.clicks[press.lane().index()].clear();
        let mut dropped = event.with_phase(PointerPhase::Up).with_press_id(Some(press));
        dropped.pos = pos;
        Some(dropped)
    }

    pub(crate) fn interrupt_touch<'p>(
        &mut self, ctx: &mut C::EventCtx<'p>, hits: &OwnedHits<C::Target, C::Key>, scrolls: &[crate::ScrollHitOffset], now_ns: u64,
        paired_control: bool, pen_leaf: Option<&RoutedHit<C::Target, C::Key>>,
    ) -> (Update<C::Msg>, CaptureTransition) where C::Target: Clone + PartialEq {
        if paired_control {
            return self.cancel_presses_now(&self.touches_ended_by_paired_pen(ctx, pen_leaf), ctx, now_ns);
        }
        let mut combined = Update::ignored();
        let mut transition = CaptureTransition::Unchanged;
        let cancels = self.dispatcher.lane_cancel_events(ContactLane::Touch, now_ns);
        let mut handled_any = false;
        for (press, cancel) in cancels {
            let (upd, tr) = match self.dropped_adjustment(Some(press), &cancel) {
                Some(dropped) => self.route_mounted_pointer(ctx, hits, scrolls, dropped, None),
                None => self.cancel_press_now(press, ctx, now_ns),
            };
            combined.merge(upd);
            transition.merge(tr);
            handled_any = true;
        }
        if !handled_any || self.has_lane_contact(ContactLane::Touch) {
            let (upd, tr) = self.cancel_lane_now(ContactLane::Touch, ctx, now_ns);
            combined.merge(upd);
            transition.merge(tr);
        }
        (combined, transition)
    }

    fn drain_touch(&mut self, source: PointerSource) -> (Update<C::Msg>, CaptureTransition) {
        if let Some(key) = source.tap_device_and_id() && !self.interaction.drained_taps.contains(&key) {
            self.interaction.drained_taps.push(key);
        }
        (Update::consumed(), CaptureTransition::Unchanged)
    }

    fn waiting_owns(&self, ctx: &C::EventCtx<'_>, hits_and_scrolls: Option<HitContext<'_, C>>, mounted: bool, event: &PointerEvent, hit: Option<&ComponentHit<C>>) -> bool
    where C::Target: Clone + PartialEq {
        !mounted || hits_and_scrolls.is_none_or(|hs| matches!(self.decide_touch_down(ctx, hs, event, hit), gestures::TouchDownPlan::Own))
    }

    #[allow(clippy::too_many_arguments)]
    fn route_pointer_entry<'p>(
        &mut self, ctx: &mut C::EventCtx<'p>, hits_and_scrolls: Option<HitContext<'_, C>>, mounted: bool,
        event: PointerEvent, hit: Option<ComponentHit<C>>, tap_dismiss: Vec<ctk_scene::SurfaceId>,
    ) -> (Update<C::Msg>, CaptureTransition) where C::Target: Clone + PartialEq {
        if self.is_exclusive_secondary_touch(&event) {
            return (Update::ignored(), CaptureTransition::Unchanged);
        }
        if event.phase == PointerPhase::Down && self.dispatcher.is_full_for(event.source) {
            return (Update::ignored(), CaptureTransition::Unchanged);
        }
        let press = match event.phase {
            PointerPhase::Down => Some(event.press_or_alloc()),
            _ => event.press_id().or_else(|| self.active_press(event.source)),
        };
        let event = event
            .with_press_id(press)
            .with_policy(self.gesture_policy)
            .with_double_click(self.double_click)
            .with_display_density(self.display_density)
            .with_presses(self.dispatcher.presses());
        if event.phase == PointerPhase::Down {
            self.waiting.retain(|p, _| !p.source.matches_continuation(event.source));
            if event.waits_for_slop() {
                self.interaction.clicks[ContactLane::Touch.index()].clear();
                if self.waiting_owns(ctx, hits_and_scrolls, mounted, &event, hit.as_ref())
                    && event.is_live_adjustment()
                    && let (Some(press), Some(hit)) = (press, hit)
                {
                    let saved = event.with_phase(PointerPhase::Down)
                        .with_palm(crate::PalmTouch { wait_for_slop: false, ..event.palm() });
                    self.waiting.insert(press, gestures::WaitingPress { down: saved, hit });
                    return (Update::consumed(), CaptureTransition::Unchanged);
                }
                return self.drain_touch(event.source);
            }
        } else if let Some(wait_press) = self.waiting.press_for_source(event.source) {
            let mut w = self.waiting.take(wait_press).unwrap();
            if event.phase != PointerPhase::Move {
                return (Update::consumed(), CaptureTransition::Unchanged);
            }
            let live = hits_and_scrolls.map_or_else(
                || self.target_is_live(&w.hit.0.target),
                |(hits, _)| hits.contains_owned_target(&w.hit.0.owner, &w.hit.0.target),
            );
            if !live {
                return self.drain_touch(event.source);
            }
            if !event.moved_past(w.down.pos) {
                self.waiting.insert(wait_press, w);
                return (Update::consumed(), CaptureTransition::Unchanged);
            }
            if self.dispatcher.is_full_for(w.down.source)
                || !self.waiting_owns(ctx, hits_and_scrolls, mounted, &w.down, Some(&w.hit))
            {
                return self.drain_touch(event.source);
            }
            self.interaction.clicks[ContactLane::Touch.index()].clear();
            w.down.now_ns = event.now_ns;
            w.down.device_ns = event.device_ns;
            let (mut upd, mut tr) = self.route_pointer_entry(ctx, hits_and_scrolls, mounted, w.down, Some(w.hit), Vec::new());
            let (mv_upd, mv_tr) = self.route_pointer_entry(ctx, hits_and_scrolls, mounted, event.with_press_id(Some(wait_press)), hit, Vec::new());
            upd.merge(mv_upd);
            tr.merge(mv_tr);
            return (upd, tr);
        }
        if let Some(press) = press {
            self.observe_press_motion(press, &event);
        }
        let event = self.dropped_adjustment(press, &event).unwrap_or(event);
        if event.is_palm_rollback() && let Some(press) = press {
            self.intentional_cancel = Some(press);
        }
        if let Some(drained) = self.consume_drained_tap(&event) {
            if let Some(press) = event.press_id() { self.sync_contact(press); }
            return drained;
        }
        if event.phase == PointerPhase::Down
            && mounted && event.source.is_touch()
            && let Some(hs) = hits_and_scrolls
        {
            match self.decide_touch_down(ctx, hs, &event, hit.as_ref()) {
                gestures::TouchDownPlan::Own => {}
                gestures::TouchDownPlan::JoinDirect(g_press, path) => {
                    let out = self.take_over_as_chord(g_press, ctx, path, event);
                    self.sync_contact(g_press);
                    return out;
                }
                gestures::TouchDownPlan::JoinPending(g_press, path) => {
                    self.interaction.clicks[ContactLane::Touch.index()].clear();
                    return self.route_mounted_pointer_inner(
                        ctx, hs, event, hit,
                        gestures::MountedDownInput { leaf_offers: None, plan: None, tap_dismiss, join_pending: Some((g_press, path)) },
                    );
                }
                gestures::TouchDownPlan::Drain => return self.drain_touch(event.source),
            }
        }
        let raw = (event.source, event.phase, event.pos, event.device_ns);
        let mut pending_event = Some(event);
        let mut mouse_stop = Update::ignored();
        let mut out = if mounted && let Some((hits, scrolls)) = hits_and_scrolls
            && let Some(caught) = self.catch_coasting_scroll(ctx, hits, scrolls, &mut pending_event, &mut mouse_stop)
        {
            caught
        } else {
            let event = pending_event.unwrap();
            let mounted_hits = mounted.then_some(hits_and_scrolls).flatten();
            match self.observe_raw_tap(ctx, mounted_hits, event, hit.as_ref(), !tap_dismiss.is_empty()) {
                TapObservation::Handled(mut out) => {
                    if !mouse_stop.ops.is_empty() { mouse_stop.merge(out.0); out.0 = mouse_stop; }
                    if let Some(press) = press { self.sync_contact(press); }
                    return out;
                }
                TapObservation::DirectText(ev) => self.route_pointer_tracked(ctx, hits_and_scrolls, ev, hit, tap_dismiss),
                TapObservation::Continue(ev, leaf_offers, plan) => match hits_and_scrolls {
                    Some(hits) if mounted => self.route_mounted_pointer_inner(
                        ctx,
                        hits,
                        ev,
                        hit,
                        gestures::MountedDownInput { leaf_offers, plan, tap_dismiss, join_pending: None },
                    ),
                    _ => self.route_pointer_tracked(ctx, hits_and_scrolls, ev, hit, tap_dismiss),
                },
            }
        };
        if !mouse_stop.ops.is_empty() {
            mouse_stop.merge(out.0);
            out.0 = mouse_stop;
        }
        self.finish_raw_tap(raw, &out.0);
        if let Some(press) = press { self.sync_contact(press); }
        out
    }

    fn consume_drained_tap(&mut self, event: &PointerEvent) -> Option<(Update<C::Msg>, CaptureTransition)> {
        if self.interaction.drained_taps.is_empty() { return None; }
        let key = event.source.tap_device_and_id()?;
        let idx = self.interaction.drained_taps.iter().position(|&k| k == key)?;
        if event.phase == PointerPhase::Down {
            self.interaction.drained_taps.swap_remove(idx);
            return None;
        }
        if matches!(event.phase, PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave) {
            self.interaction.drained_taps.swap_remove(idx);
        }
        Some((Update::consumed(), CaptureTransition::Unchanged))
    }

    fn observe_raw_tap(&mut self, ctx: &mut C::EventCtx<'_>, mounted_hits: Option<HitContext<'_, C>>, event: PointerEvent, current: Option<&ComponentHit<C>>, has_tap_dismiss: bool) -> TapObservation<C>
    where C::Target: Clone + PartialEq {
        let lane = ContactLane::of(event.source);
        let slot = lane.index();
        match event.phase {
            PointerPhase::Move => {
                if let Some((dev, id)) = event.source.tap_device_and_id() {
                    self.interaction.clicks[slot].moved(dev, id, event.pos, event.device_ns);
                }
                TapObservation::Continue(event, None, None)
            }
            PointerPhase::Cancel | PointerPhase::Leave => { self.interaction.clicks[slot].clear(); TapObservation::Continue(event, None, None) }
            PointerPhase::Up => TapObservation::Continue(event, None, None),
            PointerPhase::Down => {
                let leaf_offers = current.map(|(leaf, rect)| C::gesture_offers(ctx, &leaf.target, &event, *rect));
                if has_tap_dismiss || self.gestures.any_lane(lane) || self.dispatcher.has_lane_capture(lane) {
                    self.interaction.clicks[slot].clear();
                    return TapObservation::Continue(event, leaf_offers, None);
                }
                let (Some((dev, id)), Some((leaf, rect)), Some(offers), Some(binding)) = (
                    event.source.tap_device_and_id(),
                    current,
                    leaf_offers,
                    leaf_offers.and_then(|offers| offers.tap),
                ) else {
                    self.interaction.clicks[slot].clear();
                    return TapObservation::Continue(event, leaf_offers, None);
                };
                let mut spec = binding.resolve_spec(event.source, event.viewport, event.policy, event.double_click);
                let mut down_plan = None;
                if spec.clock == contact_gestures::TapClock::UpToDown && binding.role == TapRole::Control {
                    let ordinary = GestureOffers::from_declared::<C>(ctx, &leaf.target, &event, offers, true);
                    let yields_or_drags = offers.gestures.is_some_and(GestureOffers::yields_to_competitor)
                        || ordinary.is_some_and(GestureOffers::has_drag_or_scroll)
                        || mounted_hits.is_some_and(|hits| {
                            let plan = self.plan_mounted_down(ctx, hits, &event, (leaf, *rect), offers, ordinary);
                            let competes = plan.has_drag_competitor();
                            down_plan = Some(plan);
                            competes
                        });
                    if yields_or_drags {
                        spec.clock = contact_gestures::TapClock::UpToDownOnRelease;
                    }
                }
                let key = TapTarget { owner: leaf.owner.clone(), target: leaf.target.clone(), key: binding.key, role: binding.role };
                if lane != ContactLane::Touch {
                    for other in ContactLane::ALL {
                        if other != lane
                            && self.interaction.clicks[other.index()].seed_key().is_some_and(|s| *s != key)
                        {
                            self.interaction.clicks[other.index()].clear_seed();
                        }
                    }
                }
                let Some(hit) = self.interaction.clicks[slot].down(key.clone(), dev, id, event.pos, event.device_ns, spec) else {
                    return TapObservation::Continue(event, leaf_offers, down_plan);
                };
                if binding.role == TapRole::Text { return TapObservation::DirectText(event.with_tap_hit(hit.count, hit.first, hit.down)); }
                if let Some(handled) = self.deliver_discrete_double_tap(ctx, leaf, *rect, &event, hit, binding.key) {
                    if !self.interaction.drained_taps.contains(&(dev, id)) {
                        self.interaction.drained_taps.push((dev, id));
                    }
                    return TapObservation::Handled((handled, CaptureTransition::Unchanged));
                }
                self.interaction.clicks[slot].decline_down(key, dev, id, event.pos, event.device_ns, spec);
                TapObservation::Continue(event, leaf_offers, down_plan)
            }
        }
    }

    fn finish_raw_tap(&mut self, (source, phase, pos, device_ns): (PointerSource, PointerPhase, [f32; 2], u64), update: &Update<C::Msg>)
    where C::Target: PartialEq {
        let slot = ContactLane::of(source).index();
        if phase == PointerPhase::Up && let Some((dev, id)) = source.tap_device_and_id() && self.interaction.clicks[slot].has_pending(dev, id) {
            let release = self.interaction.clicks[slot].finish_up(dev, id, pos, device_ns, false);
            self.interaction.clicks[slot].commit_release(release, false);
        }
        if update.tap_vetoed || update.ops.iter().any(|op| matches!(op, crate::UpdateOp::WindowCommand(crate::WindowCommand::StartMove(_)))) {
            self.interaction.clicks[slot].clear();
        }
    }

    fn deliver_discrete_double_tap(
        &mut self, ctx: &mut C::EventCtx<'_>, leaf: &RoutedHit<C::Target, C::Key>, rect: Rect, event: &PointerEvent, hit: contact_gestures::TapHit, key: Option<u64>,
    ) -> Option<Update<C::Msg>> where C::Target: Clone + PartialEq {
        let &idx = self.index.get(&leaf.owner)?;
        let (prev_focused, prev_takes_text, is_touch) = (self.focus.focused(), self.focus.focused_takes_text(), event.source.is_touch());
        if !(is_touch && self.dispatcher.has_pointer_lane_capture()) {
            self.interaction.sync_hover(is_touch, Some((leaf.owner.clone(), leaf.target.clone())));
        }
        let delivered = event.delivered(true, None, hit.count, Some((hit.first, hit.down))).with_tap_key(key);
        let mut resp = self.entries[idx].handle(ctx, Some(leaf), rect, ComponentInput::Pointer(&delivered, Interaction::PRESSED.with(Interaction::HOVER, !is_touch)));
        if !resp.consumed && resp.ops.is_empty() { return None; }
        resp.capture = CaptureAction::None;
        Some(self.finish_pointer_focus(ctx, true, Some(leaf.owner.clone()), ContactLane::of(event.source), (prev_focused, prev_takes_text), resp))
    }

    fn finish_pointer_focus(
        &mut self,
        ctx: &mut C::EventCtx<'_>,
        is_down: bool,
        hit_owner: Option<C::Key>,
        lane: ContactLane,
        (prev_focused, prev_takes_text): (Option<NodeId>, bool),
        mut resp: Update<C::Msg>,
    ) -> Update<C::Msg> {
        let mut combined = Update::ignored();
        resp.resolve_initial_focus(self.focus.primary_input());
        if let Some(node) = resp.last_focus() {
            if let Some(owner) = hit_owner.or_else(|| self.dispatcher.captured_owner_in(lane)) {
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
            if (hit_owner.is_none() && self.fallback_focus.is_some() && prev_focused != self.fallback_focus)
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
        combined
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn route_pointer_tracked<'p>(
        &mut self, ctx: &mut C::EventCtx<'p>, hits_and_scrolls: Option<HitContext<'_, C>>,
        event: PointerEvent, hit: Option<ComponentHit<C>>, tap_dismiss: Vec<ctk_scene::SurfaceId>,
    ) -> (Update<C::Msg>, CaptureTransition) where C::Target: Clone + PartialEq {
        let lane = ContactLane::of(event.source);
        let press = event.press_id().or_else(|| if event.phase == PointerPhase::Down {
            Some(event.press_or_alloc())
        } else {
            self.active_press(event.source)
        });
        let mut event = event.with_press_id(press).with_presses(self.dispatcher.presses());
        let is_down = event.phase == PointerPhase::Down;
        if is_down && self.gestures.iter_mut().fold(false, |any, (k, g)| if !g.owns_source(k, event.source) { g.overlapped = true; true } else { any }) {
            event = event.with_concurrent_overlap(true);
        }
        let is_secondary = event.source.is_secondary();
        let prev_focused = self.focus.focused();
        let prev_takes_text = self.focus.focused_takes_text();
        let hit_owner = hit.as_ref().map(|(r, _)| r.owner.clone());
        if event.phase == PointerPhase::Leave && !event.source.is_touch() { self.interaction.clear_hovered(); }
        let preserve_hover = event.source.is_touch() && self.dispatcher.has_pointer_lane_capture();
        if let Some(direct_out) = self.observe_direct_pointer(ctx, hits_and_scrolls, &event) {
            if let Some(press) = press { self.sync_contact(press); }
            return direct_out;
        }
        let entries = &mut self.entries;
        let index = &self.index;
        let interaction = &mut self.interaction;
        let curve = self.corner_curve;
        let hit_ref = hit.as_ref();
        let mut surfaces_dismissed = Vec::new();
        let mut tap_dismiss = Some(tap_dismiss);
        let allow_secondary = is_down && hit.as_ref().is_some_and(|(r, _)| C::takes_secondary_press(ctx, &r.target));
        let (mut resp, transition) = self.dispatcher.dispatch_pointer(
            &event, hit_owner.clone(), allow_secondary,
            |owner, press, ev| {
                let Some(&idx) = index.get(&owner) else { return Update::ignored() };
                let is_touch = ev.source.is_touch();
                match ev.phase {
                    PointerPhase::Down => {
                        if ev.source.is_secondary() {
                            let (routed, rect) = hit_ref.map_or((None, Rect::ZERO), |(r, rect)| (Some(r), *rect));
                            return entries[idx].handle(ctx, routed, rect, ComponentInput::Pointer(ev, Interaction::NONE));
                        }
                        let pair = hit_ref.map(|(r, _)| (r.owner.clone(), r.target.clone()));
                        if !preserve_hover {
                            interaction.sync_hover(is_touch, pair.clone());
                        }
                        let primary = ev.source.contact_device().is_some();
                        let claimed_drag = ev.gesture.is_some_and(|g| g != Intent::Tap(1));
                        if claimed_drag { interaction.clicks[lane.index()].clear(); }
                        interaction.set_pressed(press, pair);
                        let declared = hit_ref.map(|(r, _)| (C::activate_on(ctx, &r.target), C::container_handle(ctx, &r.target)));
                        let activate_on = declared.map_or_default(|(on, _)| on);
                        let (routed, rect) =
                            hit_ref.map_or((None, Rect::ZERO), |(r, rect)| (Some(r), *rect));
                        let mask = hits_and_scrolls
                            .and_then(|(hits, scrolls)| routed.and_then(|r| hits.target_bounds(scrolls, &r.owner, &r.target, rect)))
                            .and_then(|(_, mask)| mask);
                        let down_dismiss = tap_dismiss
                            .take()
                            .filter(|ids| !ids.is_empty() && ev.source.is_primary() && !claimed_drag);
                        interaction.set_record(press, Some(PressRecord {
                            rect,
                            mask,
                            slop: ev.slop(),
                            activate_on,
                            eligible: !claimed_drag,
                            tap_live: primary && ev.gesture.is_none(),
                            dismiss: down_dismiss.map(|ids| (ev.pos, ids)),
                            adjust_origin: routed.filter(|_| crate::allows_drag_scroll(ev.source))
                                .and_then(|r| C::gesture_offers(ctx, &r.target, ev, rect).gestures)
                                .filter(|offers| offers.adjusts())
                                .map(|_| ev.pos),
                            adjusted_to: None,
                        }));
                        let ev = &ev.delivered(
                            activate_on == crate::ActivateOn::Press,
                            declared.and_then(|(_, handle)| handle),
                            ev.click_count(),
                            ev.double_click_origins(),
                        );
                        let state = Interaction::PRESSED.with(Interaction::HOVER, !is_touch);
                        let handled = entries[idx].handle(ctx, routed, rect, ComponentInput::Pointer(ev, state));
                        if handled.tap_vetoed {
                            interaction.clicks[lane.index()].clear();
                            if let Some(record) = interaction.press_record_mut(press) { (record.eligible, record.tap_live) = (false, false); }
                        } else if matches!(ev.source, PointerSource::Mouse { button: crate::MouseButton::Primary }) && !handled.button_press
                            && interaction.clicks[lane.index()].pending_key().is_some_and(|p| p.role == TapRole::Control)
                            && let Some((dev, id)) = ev.source.tap_device_and_id()
                        {
                            interaction.clicks[lane.index()].set_pending_slop(dev, id, contact_gestures::TapSlop::Strict(ev.slop()));
                        }
                        handled
                    }
                    PointerPhase::Move | PointerPhase::Up => {
                        if ev.source.is_secondary() {
                            return entries[idx].handle(ctx, None, Rect::ZERO, ComponentInput::Pointer(ev, Interaction::NONE));
                        }
                        let over_physical = interaction.pressed_of(press).is_some_and(|(pk, pt)| {
                            hit_ref.is_some_and(|(r, _)| r.owner == *pk && r.target == *pt)
                        });
                        if !preserve_hover {
                            interaction.sync_hover(
                                is_touch, over_physical.then(|| interaction.pressed_of(press).cloned()).flatten(),
                            );
                        }
                        let prev_rect = interaction.press_record(press).map_or(Rect::ZERO, |p| p.rect);
                        let live = hits_and_scrolls.map(|(hits, scrolls)| {
                            interaction.pressed_of(press).and_then(|(k, t)| hits.target_bounds(scrolls, k, t, prev_rect))
                        });
                        let eligible = interaction.update_press_bounds(press, ev.pos, live, over_physical, curve);
                        if !eligible { interaction.clicks[lane.index()].clear(); }
                        let is_up = ev.phase == PointerPhase::Up;
                        if let Some(record) = interaction.press_record_mut(press) {
                            record.track_adjustment(ev);
                            if record.dismiss.as_ref().is_some_and(|(origin, _)| ev.moved_past(*origin)) {
                                record.dismiss = None;
                            }
                            if is_up {
                                record.tap_live = false;
                            }
                        }
                        let release_activates = interaction.activates_on_release(press);
                        let dismiss = is_up
                            .then(|| interaction.press_record_mut(press).and_then(|p| p.dismiss.take()))
                            .flatten();
                        let routed = if is_up {
                            interaction.take_pressed_routed(press)
                        } else {
                            interaction.pressed_of(press).map(|(k, t)| {
                                RoutedHit { owner: k.clone(), target: t.clone() }
                            })
                        };
                        let hovered = if is_up { eligible } else { over_physical && !is_touch };
                        let activated = is_up && eligible && release_activates;
                        if activated && let Some((_, surfaces)) = dismiss {
                            surfaces_dismissed = surfaces;
                            interaction.clicks[lane.index()].clear();
                            let cancel_ev = ev.cancelled();
                            let mut resp = entries[idx].handle(
                                ctx,
                                routed.as_ref(),
                                Rect::ZERO,
                                ComponentInput::Pointer(&cancel_ev, Interaction::PRESSED),
                            );
                            resp.consumed = true;
                            return resp;
                        }
                        let tap_eligible = eligible && release_activates && ev.gesture.is_none_or(|g| g == Intent::Tap(1)) && routed.is_some();
                        let mut pending_key = None;
                        let tap_release = is_up.then(|| ev.source.tap_device_and_id().map(|(dev, id)| {
                            pending_key = interaction.clicks[lane.index()].pending_key().and_then(|k| k.key);
                            interaction.clicks[lane.index()].finish_up(dev, id, ev.pos, ev.device_ns, tap_eligible)
                        })).flatten();
                        let tap_hit = tap_release.as_ref().and_then(|r| r.hit);
                        let click_count = tap_hit.map_or(u8::from(activated), |hit| hit.count);
                        let ev = &ev.delivered(activated, None, click_count, tap_hit.map(|h| (h.first, h.down)))
                            .with_tap_key(tap_hit.and(pending_key))
                            .with_second_tap(tap_release.as_ref().and_then(|r| r.second_tap));
                        let resp = entries[idx].handle(ctx, routed.as_ref(), Rect::ZERO, ComponentInput::Pointer(ev, Interaction::PRESSED.with(Interaction::HOVER, hovered)));
                        if resp.tap_vetoed {
                            interaction.clicks[lane.index()].clear();
                            if let Some(record) = interaction.press_record_mut(press) { (record.eligible, record.tap_live) = (false, false); }
                        }
                        else if let Some(release) = tap_release { interaction.clicks[lane.index()].commit_release(release, true); }
                        resp
                    }
                    PointerPhase::Cancel | PointerPhase::Leave => {
                        interaction.clicks[lane.index()].clear();
                        let routed = interaction.take_pressed_routed(press);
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
        if !surfaces_dismissed.is_empty() {
            resp.surfaces_dismissed = surfaces_dismissed;
        }
        let held = press.map(|press| {
            if is_down && event.source.is_touch() && self.dispatcher.has_press_capture(press)
                && hits_and_scrolls.is_some_and(|(hits, scrolls)| hits.exclusive_touch_at(event.pos, scrolls, Some(event.source)))
            {
                self.dispatcher.mark_press_exclusive_touch(press);
            }
            let held = event.held_at(event.now_ns);
            if resp.tap_vetoed {
                if let Some(g) = self.gestures.get_mut(press) { g.decline_hold(); }
            } else if is_down && !is_secondary && resp.requests_capture() && event.gesture.is_none()
                && let Some(hit) = hit.filter(|(routed, _)| crate::allows_long_press(event.source) || C::holds_from_mouse(ctx, &routed.target)) {
                let context = C::holds_for_context(ctx, &hit.0.target);
                if context || resp.long_press {
                    self.gestures.insert(press, gestures::MountedContacts::hold_after_down(event, hit, self.gesture_policy, context));
                }
            }
            if !self.dispatcher.has_press_capture(press) { self.interaction.take_pressed(press); }
            self.sync_contact(press);
            (press, held)
        });
        let combined = self.finish_pointer_focus(ctx, is_down && !is_secondary, hit_owner, lane, (prev_focused, prev_takes_text), resp);
        if let Some((press, held)) = held {
            self.hold_pointer(press, held, combined.pointer_tick);
        }
        (combined, transition)
    }

    pub fn route_wheel(
        &mut self, ctx: &mut C::EventCtx<'_>, hits: &OwnedHits<C::Target, C::Key>, scrolls: &[crate::ScrollHitOffset], input: &crate::ScrollInput,
    ) -> Option<Update<C::Msg>> where C::Target: Clone + PartialEq {
        let mut path = hits.hit_path_for(input.pos, scrolls, None).peekable();
        if !path.peek().is_some_and(|(hit, _)| self.target_is_live(&hit.target)) { return None; }
        for (hit, rect) in path {
            let Some(&idx) = self.index.get(&hit.owner) else { continue };
            if input.delta != [0.0; 2] && C::takes_wheel(ctx, &hit.target) {
                let update = self.route_input(&hit.owner, ctx, Some(hit), rect, ComponentInput::Scroll(input));
                if update.consumed {
                    self.interaction.clear_all_clicks();
                    return Some(update);
                }
            } else if let Some(b) = C::scroll_area(ctx, &hit.target).filter(|b| b.max_scroll_y > 0.0)
                && let Some(key) = self.entries[idx].scroll_view(ctx, &hit.target).map(|view| view.key()) {
                self.interaction.clear_all_clicks();
                let mut update = match self.precise_scroll.take() {
                    Some(previous) if previous.key != key => self.release_scroll_view(ctx, &previous.hit, input.now_ns),
                    _ => Update::ignored(),
                };
                let view = self.entries[idx].scroll_view(ctx, &hit.target)?;
                let before = view.presented_offset_y();
                view.refresh_binding(b);
                update.merge(view.handle_scroll(input, b));
                let scrolled = (view.presented_offset_y() - before).abs() > f32::EPSILON;
                self.precise_scroll = view.has_scroll_gesture()
                    .then(|| PreciseScrollOwner { hit: RoutedHit::clone(hit), key, release_ns: view.scroll_release_due() });
                if scrolled {
                    self.reaim_held_pointer(input.now_ns);
                }
                return Some(update);
            }
        }
        None
    }

    pub fn route_input<'p>(
        &mut self, key: &C::Key, ctx: &mut C::EventCtx<'p>,
        hit: Option<&RoutedHit<C::Target, C::Key>>, hit_rect: Rect, input: ComponentInput<'_, C::Target, C::Key>,
    ) -> Update<C::Msg> {
        let Some(&idx) = self.index.get(key) else { return Update::ignored() };
        match input {
            ComponentInput::Key(key, _) if !(self.tap_is_text() && (matches!(key.keysym, crate::text_edit::KEYSYM_TAB | crate::text_edit::KEYSYM_ISO_LEFT_TAB)
                || matches!(crate::text_edit::clipboard_command(key), Some(crate::text_edit::ClipboardCommand::Copy)))) => self.interaction.clear_all_clicks(),
            ComponentInput::FocusLost(_) if !self.tap_is_text() => self.interaction.clear_all_clicks(),
            _ => {}
        }
        let modality = if matches!(input, ComponentInput::Key(..)) {
            FocusModality::Keyboard
        } else {
            FocusModality::Pointer
        };
        let mut resp = self.entries[idx].handle(ctx, hit, hit_rect, input);
        if resp.tap_vetoed { self.interaction.clear_all_clicks(); }
        resp.resolve_initial_focus(self.focus.primary_input());
        if let Some(node) = resp.last_focus() {
            self.focus_owners
                .entry(node)
                .or_insert_with(|| (key.clone(), key.clone()));
            let (moved, mut lost) = self.transition_focus(ctx, Some(node), modality);
            lost.rebuild |= moved;
            if resp.ime_changed {
                self.focus.set_focused_takes_text(true);
            }
            lost.merge(resp);
            return lost;
        }
        if self.focus.on_screen_keyboard() && resp.blurred().is_some_and(|node| self.focus.focused() == Some(node)) {
            let (moved, mut lost) = self.transition_focus(ctx, None, FocusModality::Programmatic);
            self.focus.suppress_modal_refocus();
            lost.rebuild |= moved;
            lost.merge(resp.with_ime_changed());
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

    pub(crate) fn cancel_press_with<'p>(
        &mut self,
        press: PressId,
        ctx: &mut C::EventCtx<'p>,
        device_ns: u64,
        now_ns: u64,
        window_leave: bool,
    ) -> (Update<C::Msg>, CaptureTransition) {
        let lane = press.lane();
        if self.waiting.take(press).is_some() {
            return self.drain_touch(press.source);
        }
        self.captions.take(press);
        self.held_pointers.take(press);
        let mut mounted = self.gestures.take(press);
        if let Some(chain) = mounted.as_mut().and_then(|g| g.take_scroll_chain()) {
            self.interaction.clicks[lane.index()].clear();
            let mut resp = self.cancel_scroll_chain(chain, ctx, now_ns);
            let transition = self.dispatcher.release_capture(press, true);
            self.interaction.take_pressed(press);
            self.interaction.clear_contact(press);
            resp.consumed = true;
            return (resp, transition);
        }
        let entries = &mut self.entries;
        let index = &self.index;
        let interaction = &mut self.interaction;
        interaction.clicks[lane.index()].clear();
        let (mut resp, mut transition) = self.dispatcher.cancel_press_with(press, device_ns, now_ns, window_leave, |owner, cancel_ev| {
            let Some(&idx) = index.get(&owner) else { return Update::ignored() };
            let routed = interaction.take_pressed_routed(press);
            entries[idx].handle(
                ctx,
                routed.as_ref(),
                Rect::ZERO,
                ComponentInput::Pointer(cancel_ev, Interaction::PRESSED),
            )
        });
        if let Some(mounted) = mounted {
            resp.merge(mounted.cancel(ctx, &mut self.entries, &self.index, now_ns));
            resp.consumed = true;
            if transition == CaptureTransition::Unchanged {
                transition = CaptureTransition::Cancelled(mounted.source);
            }
        }
        self.interaction.take_pressed(press);
        self.interaction.clear_contact(press);
        resp.resolve_initial_focus(self.focus.primary_input());
        if let Some(node) = resp.last_focus() {
            let modality = self.focus.modality();
            let (_, mut lost) = self.transition_focus(ctx, Some(node), modality);
            lost.merge(resp);
            return (lost, transition);
        }
        (resp, transition)
    }

    pub fn cancel_press_now<'p>(&mut self, press: PressId, ctx: &mut C::EventCtx<'p>, now_ns: u64) -> (Update<C::Msg>, CaptureTransition) {
        self.cancel_press_with(press, ctx, now_ns, now_ns, false)
    }

    pub(crate) fn collect_presses(&self, mut pred: impl FnMut(PressId, Option<&C::Key>) -> bool) -> Vec<PressId> {
        let mut presses: Vec<PressId> = self.dispatcher.captured_presses()
            .filter(|&(press, owner)| pred(press, Some(owner)))
            .map(|(press, _)| press)
            .collect();
        for (press, g) in self.gestures.iter() {
            if !presses.contains(&press) && pred(press, g.owner().as_ref()) { presses.push(press); }
        }
        for (press, w) in self.waiting.iter() {
            if !presses.contains(&press) && pred(press, Some(&w.hit.0.owner)) { presses.push(press); }
        }
        presses
    }

    pub fn matching_captured_presses(&self, mut matches: impl FnMut(&C::Key, Option<MountId>) -> bool) -> Vec<PressId> {
        self.collect_presses(|_, owner| owner.is_some_and(|o| matches(o, self.mounts.get(o))))
    }

    fn cancel_presses_with<'p>(
        &mut self, presses: &[PressId], ctx: &mut C::EventCtx<'p>, device_ns: u64, now_ns: u64, window_leave: bool,
    ) -> (Update<C::Msg>, CaptureTransition) {
        let mut combined = Update::ignored();
        let mut transition = CaptureTransition::Unchanged;
        for &press in presses {
            let (upd, tr) = self.cancel_press_with(press, ctx, device_ns, now_ns, window_leave);
            combined.merge(upd);
            transition.merge(tr);
        }
        (combined, transition)
    }

    pub fn cancel_presses_now<'p>(&mut self, presses: &[PressId], ctx: &mut C::EventCtx<'p>, now_ns: u64) -> (Update<C::Msg>, CaptureTransition) {
        self.cancel_presses_with(presses, ctx, now_ns, now_ns, false)
    }

    pub(crate) fn cancel_lane_with<'p>(
        &mut self, lane: ContactLane, ctx: &mut C::EventCtx<'p>, device_ns: u64, now_ns: u64, window_leave: bool,
    ) -> (Update<C::Msg>, CaptureTransition) {
        self.interaction.clicks[lane.index()].clear();
        self.interaction.clear_drained_lane(lane);
        if window_leave { self.captions.retain(|press, _| press.lane() != lane); }
        let presses = self.collect_presses(|press, _| press.lane() == lane);
        self.cancel_presses_with(&presses, ctx, device_ns, now_ns, window_leave)
    }

    pub fn cancel_lane_now<'p>(&mut self, lane: ContactLane, ctx: &mut C::EventCtx<'p>, now_ns: u64) -> (Update<C::Msg>, CaptureTransition) {
        self.cancel_lane_with(lane, ctx, now_ns, now_ns, false)
    }

    pub(crate) fn cancel_capture_with<'p>(&mut self, ctx: &mut C::EventCtx<'p>, now_ns: u64, window_leave: bool) -> (Update<C::Msg>, CaptureTransition) {
        let mut resp = Update::ignored();
        let mut transition = CaptureTransition::Unchanged;
        for lane in ContactLane::PRIORITY {
            let (upd, tr) = self.cancel_lane_with(lane, ctx, now_ns, now_ns, window_leave);
            resp.merge(upd);
            transition.merge(tr);
        }
        (resp, transition)
    }

    pub fn cancel_capture_now<'p>(&mut self, ctx: &mut C::EventCtx<'p>, now_ns: u64) -> (Update<C::Msg>, CaptureTransition) {
        self.cancel_capture_with(ctx, now_ns, false)
    }

    pub fn route_accessibility_action<'p>(
        &mut self, ctx: &mut C::EventCtx<'p>, req: &ActionRequest,
    ) -> Option<Update<C::Msg>> {
        let owner = self.event_owner_of(req.target_node);
        self.route_accessibility_action_owned(ctx, req, owner, true)
    }

    pub fn route_accessibility_action_for_layout<'p>(
        &mut self, ctx: &mut C::EventCtx<'p>, req: &ActionRequest, layout: &SemanticLayout<C::Key>,
    ) -> Option<Update<C::Msg>> {
        let (owner, mount) = layout.owner_mount(req.target_node)?;
        if self.mounts.get(&owner) != Some(mount) || !self.a11y_owners.borrow().emits(&owner) { return None; }
        self.route_accessibility_action_owned(ctx, req, Some(owner), false)
    }

    pub fn route_accessibility_action_owned<'p>(
        &mut self, ctx: &mut C::EventCtx<'p>, req: &ActionRequest, owner: Option<C::Key>, allow_fallback: bool,
    ) -> Option<Update<C::Msg>> {
        if req.action == accesskit::Action::Focus {
            if !self.focus.contains_entry(req.target_node) {
                match owner.clone() {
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
        let resp = if let Some(key) = owner {
            let &idx = self.index.get(&key)?;
            self.entries[idx].accessibility_action(ctx, req)
        } else if allow_fallback {
            let caches = &self.caches;
            self.entries.iter_mut().filter(|c| caches.get(&c.key()).is_none_or(|cache| !cache.last_visible || cache.live))
                .find_map(|c| c.accessibility_action(ctx, req))
        } else { None };
        if let Some(mut r) = resp {
            r.resolve_initial_focus(self.focus.primary_input());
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
    initial_value: f32,
    optimistic_value: f32,
    drag: TrackDrag,
}

#[derive(Clone, Debug)]
pub struct SliderController<Id: Eq + Hash> {
    active: PressMap<ActiveSliderDrag<Id>>,
    optimistic: HashMap<Id, (f32, Option<u64>)>,
    revision: u64,
}

impl<Id: Eq + Hash> Default for SliderController<Id> {
    fn default() -> Self { Self::new() }
}

impl<Id: Eq + Hash> SliderController<Id> {
    pub(crate) fn new() -> Self { Self { active: PressMap::new(), optimistic: HashMap::new(), revision: 0 } }
    fn revision(&self) -> u64 { self.revision }
    fn optimistic_value(&self, id: &Id) -> Option<f32> { self.optimistic.get(id).map(|(v, _)| *v) }
    pub fn has_optimistic(&self) -> bool { !self.optimistic.is_empty() }
    pub fn iter_optimistic(&self) -> impl Iterator<Item = (&Id, f32)> {
        self.optimistic.iter().map(|(k, (v, _))| (k, *v))
    }
    pub(crate) fn has_active(&self) -> bool {
        !self.active.is_empty() || self.optimistic.values().any(|(_, seq)| seq.is_some())
    }
    pub(crate) fn is_dragging(&self) -> bool { !self.active.is_empty() }
    pub(crate) fn resolve(&self, event: &PointerEvent) -> Option<PressId> {
        self.active.resolve(event)
    }

    fn set_value(&mut self, id: Id, value: f32, release_seq: Option<u64>) {
        self.optimistic.insert(id, (value, release_seq));
        self.revision = self.revision.wrapping_add(1);
    }

    pub(crate) fn begin_drag(
        &mut self, press: PressId, id: Id, initial_value: f32, initial_fill: f32,
        drag: TrackDrag, resolve: impl FnOnce(f32) -> f32,
    ) -> f32
    where
        Id: Clone,
    {
        let next = resolve(initial_fill);
        self.optimistic.insert(id.clone(), (next, None));
        self.active.insert(press, ActiveSliderDrag {
            id, initial_value, optimistic_value: next, drag,
        });
        self.revision = self.revision.wrapping_add(1);
        next
    }

    pub(crate) fn move_drag(
        &mut self, press: PressId, event: &PointerEvent, resolve: impl FnOnce(&Id, f32, f32) -> f32,
    ) -> Option<(Id, f32)>
    where
        Id: Clone,
    {
        let active = self.active.get_mut(press)?;
        let frac = active.drag.fill(event);
        let next = resolve(&active.id, active.optimistic_value, frac);
        if (next - active.optimistic_value).abs() <= 1e-6 { return None; }
        active.optimistic_value = next;
        let id = active.id.clone();
        self.optimistic.insert(id.clone(), (next, None));
        self.revision = self.revision.wrapping_add(1);
        Some((id, next))
    }

    pub(crate) fn end_drag(
        &mut self, press: PressId, event: &PointerEvent, release_seq: u64,
        resolve: impl FnOnce(&Id, f32, f32) -> f32,
    ) -> Option<(Id, f32)>
    where
        Id: Clone,
    {
        let mut active = self.active.take(press)?;
        let frac = active.drag.fill(event);
        let next = resolve(&active.id, active.optimistic_value, frac);
        self.optimistic.insert(active.id.clone(), (next, Some(release_seq)));
        if (next - active.optimistic_value).abs() > 1e-6 {
            self.revision = self.revision.wrapping_add(1);
        }
        Some((active.id, next))
    }

    pub(crate) fn cancel_press(&mut self, press: PressId) -> Option<(Id, f32)> {
        let active = self.active.take(press)?;
        self.optimistic.remove(&active.id);
        self.revision = self.revision.wrapping_add(1);
        Some((active.id, active.initial_value))
    }

    pub(crate) fn cancel_all(&mut self) -> Vec<(PressId, Id, f32)> {
        let cancelled: Vec<_> = self
            .active
            .take_all()
            .map(|(press, active)| {
                self.optimistic.remove(&active.id);
                (press, active.id, active.initial_value)
            })
            .collect();
        if !cancelled.is_empty() {
            self.revision = self.revision.wrapping_add(1);
        }
        cancelled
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
    pub track: Rect,
    pub vertical: bool,
    pub value: f32,
    pub meta: &'a Meta,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SliderPrecision {
    start_ns: u64,
    hold_ns: u64,
    base_pos: [f32; 2],
    base_fill: f32,
    last_pos: [f32; 2],
    last_fill: f32,
    held: bool,
    pending: bool,
    gain: f32,
}

impl SliderPrecision {
    pub(crate) fn new(event: &PointerEvent, fill: f32) -> Self {
        Self {
            start_ns: event.device_ns, hold_ns: event.policy.hold_ns(), base_pos: event.pos, base_fill: fill,
            last_pos: event.pos, last_fill: fill, held: false,
            pending: true, gain: if event.modifiers.shift { 0.25 } else { 1.0 },
        }
    }

    pub(crate) fn mapped_pos(&mut self, event: &PointerEvent, track: Rect, vertical: bool) -> [f32; 2] {
        if self.pending {
            if event.device_ns.saturating_sub(self.start_ns) >= self.hold_ns {
                self.held = true;
                self.pending = false;
            } else if event.moved_past(self.base_pos) {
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

}

#[derive(Clone, Copy, Debug)]
pub(crate) struct TrackDrag {
    track: Rect,
    vertical: bool,
    precision: Option<SliderPrecision>,
}

impl TrackDrag {
    pub(crate) fn begin(track: Rect, vertical: bool, precise_hold: bool, event: &PointerEvent) -> (Self, f32) {
        let fill = slider_fraction(track, vertical, event.pos);
        let precision = (precise_hold && matches!(event.source, PointerSource::Mouse { .. }))
            .then(|| SliderPrecision::new(event, fill));
        (Self { track, vertical, precision }, fill)
    }

    pub(crate) fn mapped_pos(&mut self, event: &PointerEvent) -> [f32; 2] {
        self.precision.as_mut().map_or(event.pos, |p| p.mapped_pos(event, self.track, self.vertical))
    }

    pub(crate) fn fill(&mut self, event: &PointerEvent) -> f32 {
        let pos = self.mapped_pos(event);
        slider_fraction(self.track, self.vertical, pos)
    }
}

fn accept_all_sliders<Id>(_: &Id) -> bool { true }

#[derive(Clone, Debug)]
pub struct SliderGroup<Id: Eq + Hash, Meta> {
    controller: SliderController<Id>,
    metas: HashMap<Id, Meta>,
    accepts: fn(&Id) -> bool,
    precise_hold: bool,
}

impl<Id: Eq + Hash, Meta> Default for SliderGroup<Id, Meta> {
    fn default() -> Self { Self::new() }
}

impl<Id: Eq + Hash, Meta> SliderGroup<Id, Meta> {
    fn new() -> Self { Self::with_filter(accept_all_sliders::<Id>) }

    pub fn with_filter(accepts: fn(&Id) -> bool) -> Self {
        Self { controller: SliderController::new(), metas: HashMap::new(), accepts, precise_hold: false }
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
    pub fn holds(&self, event: &PointerEvent) -> bool { self.controller.resolve(event).is_some() }
    pub fn optimistic_value(&self, id: &Id) -> Option<f32> { self.controller.optimistic_value(id) }

    pub fn set_optimistic_value(&mut self, id: Id, value: f32, release_seq: Option<u64>) {
        self.controller.set_value(id, value, release_seq);
    }

    pub fn set_value<Msg>(
        &mut self, id: Id, value: f32, release_seq: Option<u64>, msg: Msg,
    ) -> Update<Msg> {
        self.set_optimistic_value(id, value, release_seq);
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

    pub fn cancel<Msg>(&mut self, mut make_msg: impl FnMut(&Id, PointerPhase, f32, PressId) -> Option<Msg>) -> Update<Msg> {
        let cancelled = self.controller.cancel_all();
        if cancelled.is_empty() {
            return Update::ignored();
        }
        let mut upd = Update::consumed().with_release().with_rebuild();
        for (press, id, initial_value) in cancelled {
            if let Some(msg) = make_msg(&id, PointerPhase::Cancel, initial_value, press) {
                upd.push_intent(msg);
            }
        }
        upd
    }

    pub fn handle_pointer<Msg>(
        &mut self,
        event: &PointerEvent,
        hit: Option<SliderHit<'_, Id, Meta>>,
        alloc_seq: impl FnOnce() -> u64,
        mut resolve: impl FnMut(&Meta, f32, f32) -> f32,
        make_msg: impl FnOnce(&Id, PointerPhase, f32, PressId) -> Option<Msg>,
    ) -> Option<Update<Msg>>
    where
        Id: Clone,
        Meta: Clone,
    {
        match event.phase {
            PointerPhase::Down => {
                let hit = hit?;
                if self.controller.active.iter().any(|(p, d)| d.id == *hit.id && event.yields_to(p)) {
                    return Some(Update::consumed());
                }
                self.controller.active.retain_live(event);
                self.controller.active.retain(|p, _| !p.source.matches_continuation(event.source));
                let press = event.press_or_alloc();
                self.metas.insert(hit.id.clone(), hit.meta.clone());
                let initial = self.controller.optimistic_value(hit.id).unwrap_or(hit.value);
                let (drag, initial_fill) = TrackDrag::begin(hit.track, hit.vertical, self.precise_hold, event);
                let next = self.controller.begin_drag(
                    press, hit.id.clone(), initial, initial_fill, drag,
                    |frac| resolve(hit.meta, initial, frac),
                );
                let mut resp = Update::consumed().with_capture().with_rebuild();
                if let Some(msg) = make_msg(hit.id, PointerPhase::Down, next, press) {
                    resp.push_intent(msg);
                }
                Some(resp)
            }
            PointerPhase::Move => {
                let press = self.controller.resolve(event)?;
                let metas = &self.metas;
                let mut resp = Update::consumed();
                if let Some((id, next)) =
                    self.controller.move_drag(press, event, |id, cur, frac| {
                        metas.get(id).map_or(cur, |meta| resolve(meta, cur, frac))
                    })
                {
                    if let Some(msg) = make_msg(&id, PointerPhase::Move, next, press) {
                        resp.push_intent(msg);
                    }
                    resp.rebuild = true;
                }
                Some(resp)
            }
            PointerPhase::Up => {
                let press = self.controller.resolve(event)?;
                let metas = &self.metas;
                let (id, next) =
                    self.controller.end_drag(press, event, alloc_seq(), |id, cur, frac| {
                        metas.get(id).map_or(cur, |meta| resolve(meta, cur, frac))
                    })?;
                let mut resp = Update::consumed().with_release().with_rebuild();
                if let Some(msg) = make_msg(&id, PointerPhase::Up, next, press) {
                    resp.push_intent(msg);
                } else {
                    self.controller.optimistic.remove(&id);
                }
                Some(resp)
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                let press = self.controller.resolve(event)?;
                let (id, initial_value) = self.controller.cancel_press(press)?;
                let mut resp = Update::consumed().with_release().with_rebuild();
                if let Some(msg) = make_msg(&id, PointerPhase::Cancel, initial_value, press) {
                    resp.push_intent(msg);
                }
                Some(resp)
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct ThumbDragState {
    track: ScrollbarTrack,
    origin_y: f32,
    start_offset_y: f32,
    press: PressId,
}

const SCROLL_REACH: f32 = 400.0;
use crate::settle::SCROLL_FLING_MAX;

pub fn scroll_settle_spec(max_scroll_y: f32, edge: crate::settle::Zone) -> crate::SettleSpec {
    crate::SettleSpec {
        free: [0.0, max_scroll_y.max(0.0)], below: edge, above: edge, detents: Vec::new(), snaps: crate::SnapPoints::Scroll,
        spring: crate::settle::CAROUSEL_SPRING, fling_velocity: 0.0, first_stop_fling: crate::FirstStopFling::Ordinary, no_overshoot: false,
    }
}

pub fn wheel_delta(axis: Axis, delta: [f32; 2]) -> f32 {
    match axis {
        Axis::Vertical => delta[1],
        Axis::Horizontal if delta[0] != 0.0 => delta[0],
        Axis::Horizontal => delta[1],
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollEdgeMode { Both, LockMin, LockMax }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutPhase { Stable, Transient }

#[derive(Clone, Debug)]
struct ScrollDragState {
    scroll_id: ScrollId,
    transform_id: TransformId,
    max_scroll_y: f32,
    raw_y: f32,
    edge: crate::settle::Zone,
    settle: crate::DragSettle,
}

#[derive(Clone, Debug)]
struct PreciseScrollOwner<T, K> {
    hit: RoutedHit<T, K>,
    key: ScrollAreaKey,
    release_ns: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct ScrollView {
    key: ScrollAreaKey,
    offset_y: f32,
    overshoot: f32,
    built_offset_y: f32,
    rebuild_threshold: f32,
    rebuild_at_zero: bool,
    swipe: crate::ScrollSwipe,
    held: Option<Box<ScrollDragState>>,
    thumb_drag: Option<ThumbDragState>,
    chain: Option<crate::settle::Zone>,
    revision: u64,
    bound: Option<ScrollBinding>,
}

pub type ScrollController = ScrollView;

impl ScrollView {
    pub fn new(key: ScrollAreaKey) -> Self {
        Self {
            key, offset_y: 0.0, overshoot: 0.0, built_offset_y: 0.0,
            rebuild_threshold: 44.0, rebuild_at_zero: false, swipe: crate::ScrollSwipe::default(), held: None, thumb_drag: None, chain: None, revision: 0, bound: None,
        }
    }

    pub fn with_zero_crossing_rebuild(mut self) -> Self {
        self.rebuild_at_zero = true;
        self
    }

    fn needs_rebuild_at(&self, clamped: f32) -> bool {
        (clamped - self.built_offset_y).abs() >= self.rebuild_threshold
            || (self.rebuild_at_zero && (self.built_offset_y > 0.0) != (clamped > 0.0))
    }

    pub fn viewport(&self) -> Rect { self.bound.map_or(Rect::ZERO, |b| b.viewport_rect) }
    pub fn binding(&self) -> Option<ScrollBinding> { self.bound }

    pub fn scroll_by<Msg>(&mut self, delta_y: f32) -> Update<Msg> {
        match self.bound {
            Some(b) if delta_y != 0.0 => self.handle_wheel(delta_y, b.max_scroll_y),
            _ => Update::ignored(),
        }
    }

    pub fn key(&self) -> ScrollAreaKey { self.key }
    pub fn offset_y(&self) -> f32 { self.offset_y }
    pub fn presented_offset_y(&self) -> f32 {
        self.bound.map_or(self.offset_y, |b| self.offset_y.clamp(0.0, b.max_scroll_y.max(0.0)))
    }
    pub fn shown_offset_y(&self) -> f32 { self.presented_offset_y() + self.overshoot }
    pub fn held_offset_y(&self) -> f32 {
        if self.has_active_drag() || self.follows_scroll() { self.shown_offset_y() } else { self.presented_offset_y() }
    }
    pub fn built_offset_y(&self) -> f32 { self.built_offset_y }
    pub fn revision(&self) -> u64 { self.revision }
    pub fn has_active_drag(&self) -> bool { self.thumb_drag.is_some() || self.chain.is_some() }
    pub(crate) fn has_chain_drag(&self) -> bool { self.chain.is_some() }

    pub(crate) fn begin_chain_scroll<Msg>(&mut self, binding: ScrollBinding, presented_y: Option<f32>) -> Update<Msg> {
        self.drop_swipe();
        self.refresh_binding(binding);
        let max = binding.max_scroll_y.max(0.0);
        if let Some(caught) = presented_y { self.hold_at(caught, max); }
        let shown = self.shown_offset_y();
        self.chain = Some(self.touch_edge());
        let mut resp = Update::ignored();
        if (shown - shown.clamp(0.0, max)).abs() > 1e-4 { resp.push_effect(Effect::ScrollTo(self.key, shown)); }
        resp
    }

    pub fn consume_delta<Msg>(&mut self, delta: f32, max_scroll_y: f32, edges: ScrollEdgeMode) -> (f32, Update<Msg>) {
        if max_scroll_y <= 0.5 || delta == 0.0 { return (0.0, Update::ignored()); }
        let max = max_scroll_y.max(0.0);
        let edge = self.chain.unwrap_or_else(|| self.touch_edge());
        let mut spec = scroll_settle_spec(max, edge);
        if edges == ScrollEdgeMode::LockMin { spec.below = crate::settle::Zone::Locked; }
        if edges == ScrollEdgeMode::LockMax { spec.above = crate::settle::Zone::Locked; }
        let cur_raw = spec.raw(self.presented_offset_y().min(max) + self.overshoot);
        let (cur_raw, next_raw) = match edges {
            ScrollEdgeMode::Both => (cur_raw, cur_raw + delta),
            ScrollEdgeMode::LockMin => { let c = cur_raw.max(0.0); (c, (c + delta).max(0.0)) }
            ScrollEdgeMode::LockMax => { let c = cur_raw.min(max); (c, (c + delta).min(max)) }
        };
        let used = next_raw - cur_raw;
        self.chain = Some(edge);
        if used.abs() <= 1e-4 { return (0.0, Update::ignored()); }
        let mut resp = Update::consumed();
        self.show_held(spec.present(next_raw), max, &mut resp);
        (used, resp)
    }

    pub(crate) fn release_chain_fling<Msg>(&mut self, binding: ScrollBinding, velocity_y: f32, max_scroll_y: f32, start_ns: u64, now_ns: u64) -> Update<Msg> {
        self.refresh_binding(binding);
        let from = self.shown_offset_y();
        let edge = self.chain.take().unwrap_or_else(|| self.touch_edge());
        let mut resp = Update::consumed().with_rebuild();
        self.start_settle(binding.scroll_id, binding.transform_id, max_scroll_y.max(0.0), edge, crate::DragSettle::at(from), from, velocity_y, start_ns, now_ns, &mut resp);
        self.revision = self.revision.wrapping_add(1);
        resp
    }

    pub(crate) fn finish_chain_at_rest<Msg>(&mut self) -> Update<Msg> {
        self.chain = None;
        let mut resp = Update::ignored();
        if std::mem::take(&mut self.overshoot) != 0.0 {
            resp.push_effect(Effect::ScrollTo(self.key, self.presented_offset_y()));
            resp.rebuild = true;
        }
        self.revision = self.revision.wrapping_add(1);
        resp
    }

    pub(crate) fn cancel_chain_scroll<Msg>(&mut self, now_ns: u64) -> Update<Msg> {
        let from = self.shown_offset_y();
        let edge = self.chain.take().unwrap_or_else(|| self.touch_edge());
        let max = self.bound.map_or(0.0, |b| b.max_scroll_y.max(0.0));
        let clamped = from.clamp(0.0, max);
        let mut resp = Update::ignored();
        if self.overshoot != 0.0 {
            if let Some(binding) = self.bound {
                self.start_settle(binding.scroll_id, binding.transform_id, max, edge, crate::DragSettle::at(from), from, 0.0, now_ns, now_ns, &mut resp);
                resp.rebuild = true;
            } else {
                self.apply_offset(clamped, max, &mut resp);
            }
        }
        resp
    }

    #[cfg(test)]
    pub(crate) fn active_chain_state(&self) -> Option<crate::settle::Zone> { self.chain }

    #[cfg(test)]
    pub(crate) fn overshoot(&self) -> f32 { self.overshoot }

    pub(crate) fn has_overshoot(&self) -> bool { self.overshoot != 0.0 }

    pub(crate) fn stop_coasting_at<Msg>(&mut self, presented_y: Option<f32>, max_scroll_y: f32) -> Update<Msg> {
        let shown = presented_y.unwrap_or_else(|| self.shown_offset_y());
        let clamped = shown.clamp(0.0, max_scroll_y.max(0.0));
        self.offset_y = clamped;
        self.overshoot = shown - clamped;
        self.revision = self.revision.wrapping_add(1);
        Update::ignored()
            .with_effect(Effect::CancelFling(self.key))
            .with_effect(Effect::ScrollTo(self.key, shown))
    }

    pub(crate) fn settle_stopped_overshoot<Msg>(&mut self, presented_y: Option<f32>, now_ns: u64) -> Update<Msg> {
        let Some(b) = self.bound else { return Update::ignored() };
        let from = presented_y.unwrap_or_else(|| self.shown_offset_y());
        self.hold_at(from, b.max_scroll_y);
        self.revision = self.revision.wrapping_add(1);
        if self.overshoot == 0.0 { return Update::ignored().with_rebuild(); }
        let edge = self.touch_edge();
        let mut resp = Update::ignored().with_rebuild();
        self.start_settle(b.scroll_id, b.transform_id, b.max_scroll_y.max(0.0), edge, crate::DragSettle::at(from), from, 0.0, now_ns, now_ns, &mut resp);
        resp
    }

    pub fn sync_offset(&mut self, offset_y: f32, max_scroll_y: Option<f32>) -> bool {
        let clamped = max_scroll_y.map_or(offset_y.max(0.0), |m| offset_y.clamp(0.0, m.max(0.0)));
        self.offset_y = clamped;
        self.overshoot = if self.chain.is_some() || self.follows_scroll() { 0.0 } else { offset_y - clamped };
        let needs_rebuild = self.needs_rebuild_at(clamped);
        if needs_rebuild { self.revision = self.revision.wrapping_add(1); }
        needs_rebuild
    }

    pub fn handle_scrollbar_pointer<Msg>(
        &mut self,
        event: &PointerEvent,
        track: Option<ScrollbarTrack>,
    ) -> Option<Update<Msg>> {
        match event.phase {
            PointerPhase::Down => {
                let track = track?;
                if !track.band().contains(event.pos) { return None; }
                if event.yields_to(self.thumb_drag.map(|td| td.press)) { return Some(Update::consumed()); }
                let presented = self.presented_offset_y();
                let thumb = track.thumb(presented);
                let mut u = Update::consumed().with_capture().with_effect(Effect::CancelFling(self.key));
                if !thumb.expand(4.).contains(event.pos) {
                    let warped = track.drag_offset(presented, event.pos[1] - (thumb.y + thumb.height * 0.5));
                    u = u.with_rebuild();
                    self.apply_offset(warped, track.max_offset, &mut u);
                    self.revision = self.revision.wrapping_add(1);
                }
                self.thumb_drag = Some(ThumbDragState { track, origin_y: event.pos[1], start_offset_y: self.presented_offset_y(), press: event.press_or_alloc() });
                Some(u)
            }
            PointerPhase::Move => {
                let td = self.thumb_drag.filter(|td| event.belongs_to(td.press))?;
                let next = td.track.drag_offset(td.start_offset_y, event.pos[1] - td.origin_y);
                let mut u = Update::consumed().with_rebuild();
                self.apply_offset(next, td.track.max_offset, &mut u);
                Some(u)
            }
            PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => {
                if !self.thumb_drag.is_some_and(|td| event.belongs_to(td.press)) { return None; }
                self.thumb_drag = None;
                self.revision = self.revision.wrapping_add(1);
                Some(
                    Update::consumed()
                        .with_release()
                        .with_rebuild(),
                )
            }
        }
    }

    fn reach(&self) -> f32 { self.bound.map_or(SCROLL_REACH, |b| b.length()).max(1.0) }

    fn touch_edge(&self) -> crate::settle::Zone {
        crate::settle::Zone::Resist { max_travel: self.reach(), stiffness: crate::settle::RUBBER_BAND }
    }

    fn touchpad_edge(&self) -> crate::settle::Zone {
        crate::settle::Zone::Elastic { max_travel: self.reach(), stiffness: crate::settle::TRACKPAD_RUBBER_BAND }
    }

    pub fn on_binding(&mut self, binding: ScrollBinding, phase: LayoutPhase) {
        self.refresh_binding(binding);
        if phase == LayoutPhase::Stable && self.chain.is_none() && !self.follows_scroll() {
            self.offset_y = self.offset_y.clamp(0.0, binding.max_scroll_y.max(0.0));
        }
    }

    pub(crate) fn refresh_binding(&mut self, binding: ScrollBinding) {
        self.bound = Some(binding);
        let ScrollBinding { scroll_id, transform_id, max_scroll_y, built_offset_y, .. } = binding;
        self.built_offset_y = built_offset_y.clamp(0.0, max_scroll_y.max(0.0));
        if let Some(held) = self.held.as_deref_mut() { (held.scroll_id, held.transform_id, held.max_scroll_y) = (scroll_id, transform_id, max_scroll_y); }
    }

    pub fn apply_offset<Msg>(
        &mut self,
        offset_y: f32,
        max_scroll_y: f32,
        resp: &mut Update<Msg>,
    ) {
        self.drop_swipe();
        let next = offset_y.clamp(0.0, max_scroll_y.max(0.0));
        let needs_rebuild = self.sync_offset(next, Some(max_scroll_y));
        resp.push_effect(Effect::ScrollTo(self.key, next));
        resp.rebuild |= needs_rebuild;
    }

    #[allow(clippy::too_many_arguments)]
    fn start_settle<Msg>(
        &mut self,
        scroll_id: ScrollId,
        transform: TransformId,
        max_scroll_y: f32,
        edge: crate::settle::Zone,
        mut settle: crate::DragSettle,
        from: f32,
        velocity_y: f32,
        start_ns: u64,
        now_ns: u64,
        resp: &mut Update<Msg>,
    ) {
        let velocity_y = velocity_y.clamp(-SCROLL_FLING_MAX, SCROLL_FLING_MAX);
        settle.settle_from(&scroll_settle_spec(max_scroll_y, edge), from, velocity_y, start_ns, false);
        let shown = settle.sample(now_ns);
        self.sync_offset(shown, Some(max_scroll_y));
        if settle.settling(now_ns) && max_scroll_y > 0.0 {
            resp.push_effect(Effect::StartFling(ScrollFlingAnim {
                key: self.key, scroll_id, transform, offset_y: shown, velocity_y,
                max_scroll_y, edge, settle, settled_max: max_scroll_y,
            }));
        } else {
            self.apply_offset(settle.target(), max_scroll_y, resp);
        }
    }

    pub fn reveal<Msg>(&mut self, start: f32, size: f32, binding: ScrollBinding) -> Update<Msg> {
        let delta = crate::widget::scrollbar::reveal_delta(start, size, self.presented_offset_y(), binding.length(), crate::widget::RevealAlign::Nearest);
        if delta == 0. { return Update::consumed(); }
        let mut resp = self.handle_wheel(delta, binding.max_scroll_y);
        if !resp.rebuild {
            self.revision = self.revision.wrapping_add(1);
            resp.rebuild = true;
        }
        resp
    }

    pub fn handle_wheel<Msg>(
        &mut self,
        delta_y: f32,
        max_scroll_y: f32,
    ) -> Update<Msg> {
        let mut resp = Update::consumed().with_effect(Effect::CancelFling(self.key));
        self.apply_offset(self.presented_offset_y() + delta_y, max_scroll_y, &mut resp);
        resp
    }

    pub fn handle_scroll<Msg>(&mut self, input: &crate::ScrollInput, binding: ScrollBinding) -> Update<Msg> {
        let delta = wheel_delta(binding.axis, input.delta);
        if input.gesture == crate::ScrollGesture::Detent { return self.handle_wheel(delta, binding.max_scroll_y); }
        let mut resp = Update::consumed();
        let step = self.swipe.receive(&crate::ScrollPacket { delta: [delta, 0.0], gesture: input.gesture, input_ns: input.input_ns, now_ns: input.now_ns });
        if step == crate::ScrollStep::Ignore { return resp; }
        if step == crate::ScrollStep::Begin || self.held.is_none() {
            resp.push_effect(Effect::CancelFling(self.key));
            let shown = self.shown_offset_y();
            self.hold_at(shown, binding.max_scroll_y);
            let mut settle = crate::DragSettle::at(shown);
            settle.hold_at(shown, input.now_ns);
            let edge = self.touchpad_edge();
            self.held = Some(Box::new(ScrollDragState {
                scroll_id: binding.scroll_id, transform_id: binding.transform_id, max_scroll_y: binding.max_scroll_y,
                raw_y: scroll_settle_spec(binding.max_scroll_y, edge).raw(shown), edge, settle,
            }));
        }
        if delta != 0.0 { self.follow_swipe(delta, input.now_ns, binding.max_scroll_y, &mut resp); }
        if self.swipe.has_lifted() { resp.merge(self.release_scroll(input.now_ns)); }
        resp
    }

    fn follow_swipe<Msg>(&mut self, delta: f32, now_ns: u64, max_scroll_y: f32, resp: &mut Update<Msg>) {
        let Some(mut held) = self.held.take() else { return };
        let spec = scroll_settle_spec(max_scroll_y, held.edge);
        let (from, raw) = (held.settle.sample(now_ns), held.raw_y + delta);
        let shown = spec.present(raw);
        if self.swipe.is_platform_glide() && shown != raw {
            self.swipe.stop();
            let (edge, crossed) = (raw.clamp(spec.free[0], spec.free[1]), spec.present(held.raw_y) == held.raw_y);
            let (span, travel) = self.swipe.last_interval();
            let (span, travel) = (span as f32, travel.copysign(delta));
            let lead = if crossed { (span * (raw - edge) / travel) as u64 } else { 0 };
            let velocity = if span > 0.0 && delta * (raw - edge) > 0.0 { travel * 1e9 / span } else { 0.0 };
            let handoff = crate::ReleaseHandoff { from: [if crossed { edge } else { from }, 0.0], velocity: [velocity, 0.0], start_ns: now_ns.saturating_sub(lead) };
            resp.merge(self.settle_scroll(*held, handoff, now_ns));
            return;
        }
        held.raw_y = raw;
        held.settle.hold_at(shown, now_ns);
        self.held = Some(held);
        self.swipe.moved_by([shown - from, 0.0]);
        self.show_held(shown, max_scroll_y, resp);
    }

    pub fn has_scroll_gesture(&self) -> bool { self.swipe.is_live() }

    fn drop_swipe(&mut self) {
        self.swipe.clear();
        self.held = None;
    }

    pub fn stop_motion<Msg>(&mut self) -> Update<Msg> {
        self.drop_swipe();
        let had_drag = self.chain.take().is_some() || self.thumb_drag.take().is_some();
        let update = Update::ignored().with_effect(Effect::CancelFling(self.key));
        if had_drag { update.with_release() } else { update }
    }

    fn follows_scroll(&self) -> bool { self.held.is_some() }

    pub fn scroll_release_due(&self) -> Option<u64> { self.swipe.release_due_ns() }

    pub fn release_scroll<Msg>(&mut self, now_ns: u64) -> Update<Msg> {
        let shown = self.held.as_ref().map_or(0.0, |held| held.settle.sample(now_ns));
        let Some((handoff, held)) = self.swipe.release([shown, 0.0], now_ns).zip(self.held.take()) else { return Update::ignored() };
        self.settle_scroll(*held, handoff, now_ns)
    }

    fn settle_scroll<Msg>(&mut self, drag: ScrollDragState, handoff: crate::ReleaseHandoff, now_ns: u64) -> Update<Msg> {
        let mut resp = Update::consumed().with_rebuild();
        self.start_settle(drag.scroll_id, drag.transform_id, drag.max_scroll_y, drag.edge, drag.settle, handoff.from[0], handoff.velocity[0], handoff.start_ns, now_ns, &mut resp);
        self.revision = self.revision.wrapping_add(1);
        resp
    }

    fn hold_at(&mut self, shown: f32, max_scroll_y: f32) -> f32 {
        self.offset_y = shown.clamp(0.0, max_scroll_y.max(0.0));
        self.overshoot = shown - self.offset_y;
        self.offset_y
    }

    fn show_held<Msg>(&mut self, shown: f32, max_scroll_y: f32, resp: &mut Update<Msg>) {
        let clamped = self.hold_at(shown, max_scroll_y);
        let needs_rebuild = self.needs_rebuild_at(clamped);
        if needs_rebuild { self.revision = self.revision.wrapping_add(1); }
        resp.push_effect(Effect::ScrollTo(self.key, shown));
        resp.rebuild |= needs_rebuild;
    }

    pub fn cancel_drag<Msg>(&mut self) -> Update<Msg> {
        if self.thumb_drag.take().is_some() {
            return Update::consumed()
                .with_release()
                .with_rebuild();
        }
        Update::ignored()
    }
}

pub fn controls_revision<Id: Eq + Hash, Meta>(
    extra: u64, sliders: Option<&SliderGroup<Id, Meta>>, scroll: Option<&ScrollView>,
) -> u64 {
    extra
        .wrapping_add(sliders.map_or(0, SliderGroup::revision).wrapping_mul(31))
        .wrapping_add(scroll.map_or(0, ScrollView::revision).wrapping_mul(131))
}
