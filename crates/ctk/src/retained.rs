use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use ctk_scene::{
    ClipNode, ClipOffset, ClipTree, DisplayList, DrawCmd, EffectId, EffectOffset, EffectTree, Rect, RetainedLayer,
    SceneExtract, SceneTransaction, ScrollNode, ScrollOffset, ScrollTree, Size, TransformId, TransformTree,
};

use crate::a11y::{FocusPriority, TreeBuilder};
use crate::dispatch::ContactLane;
use crate::focus::{FocusEntry, FocusManager, ModalFocus};
use crate::hit::{HitEntry, HitRegistry, OwnedHits};
use crate::interaction::InteractionSnapshot;
use crate::anim::Transition;
use crate::motion::{
    CompositorMotionState, DeclaredLiveTranslation, DeclaredOpacity, DeclaredScale,
    DeclaredSettleTranslation, DeclaredTranslation,
};
use crate::style::SurfaceFrame;
use crate::tree::PodDamageTracker;

pub struct InputLayouts<L> {
    submitted: VecDeque<(u64, Arc<L>)>,
    presented: u64,
    captures: [Option<(u64, Arc<L>)>; ContactLane::COUNT],
}

impl<L> Default for InputLayouts<L> {
    fn default() -> Self { Self { submitted: VecDeque::new(), presented: 0, captures: [None, None, None] } }
}

impl<L> InputLayouts<L> {
    pub fn submit(&mut self, seq: u64, layout: Arc<L>) {
        if seq != 0 && self.submitted.back().is_none_or(|(last, _)| seq > *last) {
            self.submitted.push_back((seq, layout));
        }
    }

    pub fn at(&self, seq: u64) -> Option<&Arc<L>> {
        self.submitted
            .iter()
            .rev()
            .chain(self.captures.iter().flatten())
            .find(|(id, _)| *id == seq)
            .map(|(_, layout)| layout)
    }

    pub fn at_mut(&mut self, seq: u64) -> Option<&mut Arc<L>> {
        self.submitted.iter_mut().rev().find(|(id, _)| *id == seq).map(|(_, layout)| layout)
    }

    pub fn present(&mut self, seq: u64, retain_from: u64) -> Option<Arc<L>> {
        let next = (seq > self.presented).then(|| self.at(seq).cloned()).flatten();
        if next.is_some() { self.presented = seq; }
        let oldest = retain_from.min(self.presented);
        while self.submitted.front().is_some_and(|(id, _)| *id < oldest) { self.submitted.pop_front(); }
        next
    }

    pub fn presented_seq(&self) -> u64 { self.presented }
    pub fn presented(&self) -> Option<&Arc<L>> { if self.presented == 0 { None } else { self.at(self.presented) } }
    pub fn captured(&self) -> Option<&Arc<L>> {
        ContactLane::PRIORITY
            .into_iter()
            .find_map(|lane| self.captures[lane.index()].as_ref().map(|(_, layout)| layout))
    }
    pub fn captured_for(&self, lane: ContactLane) -> Option<&Arc<L>> {
        self.captures[lane.index()].as_ref().map(|(_, layout)| layout)
    }
    pub fn capture(&mut self, seq: u64, layout: Arc<L>) { self.capture_for(ContactLane::Mouse, seq, layout); }
    pub fn capture_for(&mut self, lane: ContactLane, seq: u64, layout: Arc<L>) {
        self.captures[lane.index()] = Some((seq, layout));
    }
    pub fn release(&mut self) { self.captures = [None, None, None]; }
    pub fn release_lane(&mut self, lane: ContactLane) { self.captures[lane.index()] = None; }
    pub fn submitted_count(&self) -> usize { self.submitted.len() }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeclaredA11yNode<O> {
    pub parent: Option<accesskit::NodeId>,
    pub id: accesskit::NodeId,
    pub node: accesskit::Node,
    pub owner: Option<O>,
    scroll: Option<ScrollA11yBounds>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollA11yBounds {
    pub transform: TransformId,
    pub rect: Rect,
    pub clip: Rect,
    pub offset_y: f32,
    pub axis: contact_gestures::Axis,
}
impl ScrollA11yBounds {
    fn translated(mut self, dx: f32, dy: f32) -> Self {
        self.rect = self.rect.translate(dx, dy); self.clip = self.clip.translate(dx, dy); self
    }
    pub fn apply(&self, node: &mut accesskit::Node, offset_y: f32) {
        let [dx, dy] = self.axis.vector(-offset_y);
        let rect = self.rect.translate(dx, dy).intersect(self.clip);
        if rect.is_empty() { node.clear_bounds(); }
        else { node.set_bounds(crate::a11y::ak_rect(rect)); }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SubtreeTransform {
    pub id: TransformId,
    pub parent: Option<TransformId>,
    pub translation: [f32; 2],
    pub scale: [f32; 2],
}

pub fn rect_bits(r: Rect) -> [u32; 4] {
    [r.x.to_bits(), r.y.to_bits(), r.width.to_bits(), r.height.to_bits()]
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SpliceOffsets {
    hit_base: usize,
    pub(crate) clip: ClipOffset,
    effect: EffectOffset,
    pub scroll: ScrollOffset,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PaintPosition { pub commands: usize, pub hits: usize }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PaintOverlay {
    pub start: PaintPosition, pub end: PaintPosition, pub generation: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum SurfaceExit {
    Transition { to: SurfaceFrame, transition: Transition },
    SlideSettle { settle: crate::DragSettle, captured: f32, travel: f32 },
    FadeSettle { settle: crate::DragSettle, travel: f32 },
}

impl SurfaceExit {
    fn reach(self) -> f32 {
        match self {
            Self::Transition { to, .. } => to.offset[0].abs().max(to.offset[1].abs()),
            Self::SlideSettle { captured, travel, .. } => (travel - captured).max(0.0),
            Self::FadeSettle { .. } => 0.0,
        }
    }

    fn frame(self, start_ns: u64, now_ns: u64) -> Option<SurfaceFrame> {
        match self {
            Self::Transition { to, transition } =>
                crate::style::motion::exit_frame(to, transition, now_ns.saturating_sub(start_ns)),
            Self::SlideSettle { settle, captured, travel } => {
                let y = settle.sample(now_ns);
                (y < travel && settle.settling(now_ns)).then_some(SurfaceFrame {
                    opacity: 1.0, scale: 1.0, offset: [0.0, y - captured],
                })
            }
            Self::FadeSettle { settle, travel } => {
                let y = settle.sample(now_ns);
                (y < travel && settle.settling(now_ns)).then_some(SurfaceFrame {
                    opacity: (1.0 - y / travel.max(1.0)).clamp(0.0, 1.0), scale: 1.0, offset: [0.0, 0.0],
                })
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PaintedSurface {
    pub key: u64, pub commands: std::ops::Range<usize>, pub base: TransformId, pub exit: SurfaceExit, pub pivot: [f32; 2],
}

pub(crate) struct RetiredSurface<K> {
    pub owner: K, pub bounds: Rect, pub key: u64, start_ns: u64,
    base: TransformId, exit: SurfaceExit, pivot: [f32; 2],
    commands: Vec<DrawCmd>, clips: Vec<ClipNode>, effects: Vec<(EffectId, f32)>, transforms: Vec<SubtreeTransform>,
}

impl<K> RetiredSurface<K> {
    fn retire<T, O>(owner: K, subtree: &RetainedSubtree<T, O>, surface: &PaintedSurface, now_ns: u64) -> Self {
        let effect = |id: EffectId| match id.local_index() {
            Some(index) => EffectId::local(index + 1),
            None if id == EffectId::ROOT => EffectId::local(0),
            None => id,
        };
        let commands: Vec<DrawCmd> = subtree.commands[surface.commands.clone()].iter().map(|cmd| {
            let mut cmd = cmd.clone();
            let id = cmd.properties_mut().2;
            *id = effect(*id);
            cmd
        }).collect();
        let mut resolved = TransformTree::new();
        for st in &subtree.transforms { resolved.set_node(st.id, st.parent, st.translation, st.scale); }
        resolved.resolve();
        let base = subtree.content_damage_base.iter().fold(subtree.base_rect, |b, r| b.union(*r));
        let bounds = commands.iter().map(|c| c.world_bounds(&resolved)).filter(|r| !r.is_empty()).fold(base, |a, r| a.union(r)).expand(surface.exit.reach());
        Self {
            owner, key: surface.key, start_ns: now_ns, base: surface.base, exit: surface.exit, pivot: surface.pivot,
            bounds,
            commands, clips: subtree.clips.clone(), effects: subtree.effects.iter().map(|&(parent, opacity)| (effect(parent), opacity)).collect(),
            transforms: subtree.transforms.iter().filter(|st| st.id != surface.base).copied().collect(),
        }
    }

    pub(crate) fn frame(&self, now_ns: u64) -> Option<SurfaceFrame> {
        self.exit.frame(self.start_ns, now_ns)
    }

    pub(crate) fn splice<T, O>(&self, frame: SurfaceFrame, target: &mut SubtreeSpliceTarget<'_, T, O>) {
        let (translation, scale) = frame.transform(self.pivot);
        let exit = target.transforms.push(Some(self.base), translation, scale);
        let mut transforms = HashMap::from([(self.base, exit)]);
        for st in &self.transforms {
            let parent = st.parent.map(|parent| transforms.get(&parent).copied().unwrap_or(parent));
            transforms.insert(st.id, target.transforms.push(parent, st.translation, st.scale));
        }
        let transform = |id| transforms.get(&id).copied().unwrap_or(id);
        let clips: Vec<_> = self.clips.iter().map(|clip| ClipNode { transform: transform(clip.transform), ..*clip }).collect();
        let clip = target.clips.splice(&clips);
        let effects: Vec<_> = std::iter::once((EffectId::ROOT, frame.opacity)).chain(self.effects.iter().copied()).collect();
        let effect = target.effects.splice(&effects);
        for cmd in &self.commands {
            let mut cmd = cmd.clone();
            let (t, c, e) = cmd.properties_mut();
            (*t, *c, *e) = (transform(*t), c.map(|id| clip.rebase(id)), effect.rebase(*e));
            target.list.push(cmd);
        }
        target.damage.push(self.bounds);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RetainedSubtree<T, O> {
    pub revision: u64,
    pub root_transform: Option<TransformId>,
    commands: Vec<DrawCmd>,
    layers: Vec<RetainedLayer>,
    clips: Vec<ClipNode>,
    effects: Vec<(EffectId, f32)>,
    pub(crate) surfaces: Vec<PaintedSurface>,
    scrolls: Vec<ScrollNode>,
    transforms: Vec<SubtreeTransform>,
    declared_scales: Vec<DeclaredScale>,
    declared_translations: Vec<DeclaredTranslation>,
    declared_settle_translations: Vec<DeclaredSettleTranslation>,
    declared_live_translations: Vec<DeclaredLiveTranslation>,
    declared_opacities: Vec<DeclaredOpacity>,
    pub(crate) hits: Vec<HitEntry<T>>,
    hit_owners: Vec<O>,
    pub(crate) overlays: Vec<PaintOverlay>,
    pub(crate) transient: Option<ctk_scene::NonmodalTransient>,
    pub(crate) popup_triggers: Vec<crate::PopupTrigger>,
    pub(crate) pen_surfaces: Vec<Rect>,
    distinct_hit_owners: Vec<O>,
    a11y_nodes: Vec<DeclaredA11yNode<O>>,
    a11y_focus: Option<(FocusPriority, accesskit::NodeId)>,
    focus_entries: Vec<(FocusEntry, Option<O>)>,
    modal: Option<ModalFocus>,
    interactive_targets: Vec<u64>,
    declares_a11y: bool,
    used_interaction: bool,
    pub base_rect: Rect,
    pub content_damage_base: Vec<Rect>,
    pub elevated: bool,
}

impl<T, O> Default for RetainedSubtree<T, O> {
    fn default() -> Self {
        Self {
            revision: 0, root_transform: None,
            commands: Vec::new(), layers: Vec::new(), clips: Vec::new(), effects: Vec::new(), surfaces: Vec::new(), scrolls: Vec::new(), transforms: Vec::new(),
            declared_scales: Vec::new(),
            declared_translations: Vec::new(),
            declared_settle_translations: Vec::new(),
            declared_live_translations: Vec::new(),
            declared_opacities: Vec::new(),
            hits: Vec::new(), hit_owners: Vec::new(), overlays: Vec::new(), transient: None, popup_triggers: Vec::new(), pen_surfaces: Vec::new(), distinct_hit_owners: Vec::new(),
            a11y_nodes: Vec::new(), a11y_focus: None,
            focus_entries: Vec::new(), modal: None,
            interactive_targets: Vec::new(),
            declares_a11y: false, used_interaction: false,
            base_rect: Rect::ZERO, content_damage_base: Vec::new(), elevated: false,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct SubtreeCache<K, T, O> {
    pub(crate) key: Option<K>,
    pub(crate) last_visible: bool,
    pub(crate) live: bool,
    pub(crate) last_translation: [f32; 2],
    pub(crate) rest_translation: [f32; 2],
    pub(crate) last_live_scalars: Vec<(u64, u32)>,
    pub(crate) subtree: RetainedSubtree<T, O>,
}

impl<K, T, O> Default for SubtreeCache<K, T, O> {
    fn default() -> Self {
        Self {
            key: None, last_visible: false, live: false, last_translation: [0.0, 0.0], rest_translation: [0.0, 0.0],
            last_live_scalars: Vec::new(),
            subtree: RetainedSubtree::default(),
        }
    }
}

pub struct SubtreeBuilder<T, O> {
    pub list: DisplayList,
    pub clips: ClipTree,
    pub(crate) effects: Vec<(EffectId, f32)>,
    pub(crate) surfaces: Vec<PaintedSurface>,
    pub scrolls: ScrollTree,
    pub hits: HitRegistry<T>,
    hit_owners: Vec<O>,
    pub(crate) overlays: Vec<PaintOverlay>,
    pub(crate) transient: Option<ctk_scene::NonmodalTransient>,
    pub(crate) popup_triggers: Vec<crate::PopupTrigger>,
    pub(crate) pen_surfaces: Vec<Rect>,
    pub interaction: InteractionSnapshot<O, T>,
    pub transforms: Vec<SubtreeTransform>,
    pub(crate) declared_scales: Vec<DeclaredScale>,
    pub(crate) declared_translations: Vec<DeclaredTranslation>,
    pub(crate) declared_settle_translations: Vec<DeclaredSettleTranslation>,
    pub(crate) declared_live_translations: Vec<DeclaredLiveTranslation>,
    pub(crate) declared_opacities: Vec<DeclaredOpacity>,
    a11y_nodes: Vec<DeclaredA11yNode<O>>,
    a11y_focus: Option<(FocusPriority, accesskit::NodeId)>,
    focus_entries: Vec<(FocusEntry, Option<O>)>,
    modal: Option<ModalFocus>,
    interactive_targets: Vec<u64>,
    declares_a11y: bool,
    used_interaction: bool,
    pub content_damage_base: Vec<Rect>,
    root_transform: Option<TransformId>,
    pub base_rect: Rect,
    pub elevated: bool,
}

impl<T, O> SubtreeBuilder<T, O> {
    pub(crate) fn new(
        viewport: [f32; 2], scale: f32, declares_a11y: bool,
        interaction: InteractionSnapshot<O, T>,
    ) -> Self {
        Self {
            list: DisplayList::new(Size::new(viewport[0], viewport[1]), scale),
            clips: ClipTree::new(), effects: Vec::new(), surfaces: Vec::new(), scrolls: ScrollTree::new(), hits: HitRegistry::new(),
            hit_owners: Vec::new(), overlays: Vec::new(), transient: None, popup_triggers: Vec::new(), pen_surfaces: Vec::new(), interaction, transforms: Vec::new(),
            declared_scales: Vec::new(),
            declared_translations: Vec::new(),
            declared_settle_translations: Vec::new(),
            declared_live_translations: Vec::new(),
            declared_opacities: Vec::new(),
            a11y_nodes: Vec::new(), a11y_focus: None,
            focus_entries: Vec::new(), modal: None,
            interactive_targets: Vec::new(),
            declares_a11y, used_interaction: false, content_damage_base: Vec::new(),
            root_transform: None, base_rect: Rect::ZERO, elevated: false,
        }
    }

    pub fn declares_a11y(&self) -> bool { self.declares_a11y }
    pub(crate) fn set_declares_a11y(&mut self, enabled: bool) -> bool {
        std::mem::replace(&mut self.declares_a11y, enabled)
    }

    pub fn interaction_for(
        &mut self, target: &T, node: Option<accesskit::NodeId>,
    ) -> crate::Interaction
    where
        T: PartialEq + std::hash::Hash,
    {
        self.used_interaction = true;
        let tok = crate::hash_key((0u8, target));
        if !self.interactive_targets.contains(&tok) {
            self.interactive_targets.push(tok);
        }
        self.interaction.for_target(target, node)
    }

    pub fn interaction_for_owned(
        &mut self, owner: &O, target: &T, node: Option<accesskit::NodeId>,
    ) -> crate::Interaction
    where
        O: PartialEq + std::hash::Hash,
        T: PartialEq + std::hash::Hash,
    {
        self.used_interaction = true;
        let tok = crate::hash_key((1u8, owner, target));
        if !self.interactive_targets.contains(&tok) {
            self.interactive_targets.push(tok);
        }
        self.interaction.for_owned_target(owner, target, node)
    }

    pub fn interaction_for_node(&mut self, node: accesskit::NodeId) -> crate::Interaction {
        self.used_interaction = true;
        self.interaction.for_node(node)
    }

    pub fn mark_used_interaction(&mut self) {
        self.used_interaction = true;
    }

    fn push_declared_a11y(
        &mut self, parent: Option<accesskit::NodeId>, id: accesskit::NodeId,
        node: impl FnOnce() -> accesskit::Node, owner: Option<O>, scroll: Option<ScrollA11yBounds>,
    ) {
        if self.declares_a11y {
            self.a11y_nodes.push(DeclaredA11yNode { parent, id, node: node(), owner, scroll });
        }
    }

    pub fn push_a11y(
        &mut self, parent: Option<accesskit::NodeId>, id: accesskit::NodeId,
        node: impl FnOnce() -> accesskit::Node,
    ) {
        self.push_declared_a11y(parent, id, node, None, None);
    }

    pub fn push_a11y_owned(
        &mut self, parent: Option<accesskit::NodeId>, id: accesskit::NodeId,
        node: impl FnOnce() -> accesskit::Node, owner: O,
    ) {
        self.push_declared_a11y(parent, id, node, Some(owner), None);
    }

    pub(crate) fn push_a11y_owned_scrolled(&mut self, parent: Option<accesskit::NodeId>, id: accesskit::NodeId,
        node: impl FnOnce() -> accesskit::Node, owner: O, scroll: ScrollA11yBounds,
    ) {
        self.push_declared_a11y(parent, id, || {
            let mut node = node();
            scroll.apply(&mut node, scroll.offset_y);
            node
        }, Some(owner), Some(scroll));
    }

    pub fn request_a11y_focus(&mut self, priority: FocusPriority, id: accesskit::NodeId) {
        if self.declares_a11y && self.a11y_focus.is_none_or(|(cur, _)| priority >= cur) {
            self.a11y_focus = Some((priority, id));
        }
    }

    pub fn push_focus_entry(&mut self, entry: FocusEntry) {
        self.focus_entries.push((entry, None));
    }

    pub fn push_focus_entry_owned(&mut self, entry: FocusEntry, owner: O) {
        self.focus_entries.push((entry, Some(owner)));
    }

    pub(crate) fn declare_modal(&mut self, modal: ModalFocus) {
        self.modal = Some(modal);
    }

    pub(crate) fn push_root_transform(&mut self, id: TransformId) {
        self.transforms.push(SubtreeTransform {
            id, parent: Some(TransformId::ROOT), translation: [0.0, 0.0], scale: [1.0, 1.0],
        });
    }

    pub fn set_root_transform(&mut self, id: TransformId) {
        self.root_transform = Some(id);
        self.push_root_transform(id);
    }

    pub fn stamp_owner(&mut self, owner: O)
    where
        O: Clone,
    {
        if self.hits.len() > self.hit_owners.len() {
            self.hit_owners.resize(self.hits.len(), owner);
        }
    }

    pub fn stamp_hit_owners(&mut self, owner: impl Fn(&T) -> O) {
        let current_len = self.hits.len();
        if current_len <= self.hit_owners.len() { return; }
        let entries: Vec<O> = self.hits.iter().skip(self.hit_owners.len())
            .map(|(_, target)| owner(target))
            .collect();
        self.hit_owners.extend(entries);
    }

    pub(crate) fn finish_owned(mut self, revision: u64, default_owner: O) -> RetainedSubtree<T, O>
    where
        O: Clone + PartialEq,
    {
        self.stamp_owner(default_owner);
        let (root_transform, base_rect, elevated) =
            (self.root_transform, self.base_rect, self.elevated);
        self.into_retained(revision, root_transform, base_rect, elevated)
    }

    pub fn finish(
        mut self, revision: u64, root_transform: Option<TransformId>, base_rect: Rect,
        elevated: bool, default_owner: impl Fn(&T) -> O,
    ) -> RetainedSubtree<T, O>
    where
        O: Clone + PartialEq,
    {
        self.stamp_hit_owners(default_owner);
        self.into_retained(revision, root_transform, base_rect, elevated)
    }

    fn into_retained(
        mut self, revision: u64, root_transform: Option<TransformId>, base_rect: Rect,
        elevated: bool,
    ) -> RetainedSubtree<T, O>
    where
        O: Clone + PartialEq,
    {
        let mut distinct_hit_owners = Vec::new();
        for owner in &self.hit_owners {
            if !distinct_hit_owners.contains(owner) {
                distinct_hit_owners.push(owner.clone());
            }
        }
        RetainedSubtree {
            revision, root_transform, commands: self.list.commands, layers: self.list.layers,
            clips: self.clips.nodes().to_vec(), effects: self.effects, surfaces: self.surfaces, scrolls: self.scrolls.nodes().to_vec(),
            transforms: self.transforms, declared_scales: self.declared_scales,
            declared_translations: self.declared_translations,
            declared_settle_translations: self.declared_settle_translations,
            declared_live_translations: self.declared_live_translations,
            declared_opacities: self.declared_opacities,
            hits: self.hits.drain_entries(),
            hit_owners: self.hit_owners, overlays: self.overlays, transient: self.transient, popup_triggers: self.popup_triggers, pen_surfaces: self.pen_surfaces, distinct_hit_owners,
            a11y_nodes: self.a11y_nodes, a11y_focus: self.a11y_focus,
            focus_entries: self.focus_entries, modal: self.modal,
            interactive_targets: self.interactive_targets,
            declares_a11y: self.declares_a11y, used_interaction: self.used_interaction,
            base_rect, content_damage_base: self.content_damage_base, elevated,
        }
    }
}

pub struct SubtreeSpliceTarget<'a, T, O> {
    pub transforms: &'a mut TransformTree,
    pub clips: &'a mut ClipTree,
    pub effects: &'a mut EffectTree,
    pub scrolls: &'a mut ScrollTree,
    pub list: &'a mut DisplayList,
    pub hits: &'a mut OwnedHits<T, O>,
    pub damage: &'a mut Vec<Rect>,
    pub declared_scales: &'a mut Vec<DeclaredScale>,
    pub declared_translations: &'a mut Vec<DeclaredTranslation>,
    pub declared_settle_translations: &'a mut Vec<DeclaredSettleTranslation>,
    pub declared_opacities: &'a mut Vec<DeclaredOpacity>,
}

pub struct SceneAssembly<T, O> {
    pub transforms: TransformTree,
    pub clips: ClipTree,
    pub effects: EffectTree,
    pub scrolls: ScrollTree,
    pub list: DisplayList,
    pub hits: OwnedHits<T, O>,
    pub damage: Vec<Rect>,
    pub declared_scales: Vec<DeclaredScale>,
    pub declared_translations: Vec<DeclaredTranslation>,
    pub declared_settle_translations: Vec<DeclaredSettleTranslation>,
    pub declared_opacities: Vec<DeclaredOpacity>,
}

impl<T, O> SceneAssembly<T, O> {
    pub fn new(
        transforms: TransformTree, viewport: [f32; 2], scale: f32, outer_corner_radius: f32,
    ) -> Self {
        let list = DisplayList::new(Size::new(viewport[0], viewport[1]), scale)
            .with_corner_radius(outer_corner_radius);
        Self {
            transforms, clips: ClipTree::new(), effects: EffectTree::new(),
            scrolls: ScrollTree::new(), list, hits: OwnedHits::new(), damage: Vec::new(),
            declared_scales: Vec::new(),
            declared_translations: Vec::new(),
            declared_settle_translations: Vec::new(),
            declared_opacities: Vec::new(),
        }
    }

    pub fn splice_target(&mut self) -> SubtreeSpliceTarget<'_, T, O> {
        SubtreeSpliceTarget {
            transforms: &mut self.transforms, clips: &mut self.clips, effects: &mut self.effects, scrolls: &mut self.scrolls,
            list: &mut self.list, hits: &mut self.hits, damage: &mut self.damage,
            declared_scales: &mut self.declared_scales,
            declared_translations: &mut self.declared_translations,
            declared_settle_translations: &mut self.declared_settle_translations,
            declared_opacities: &mut self.declared_opacities,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn finalize(
        mut self, viewport: [f32; 2], surface_hash: u64,
        force_full: bool, now_ns: u64, damage: &mut PodDamageTracker,
        motion: &mut CompositorMotionState,
    ) -> (SceneTransaction, OwnedHits<T, O>) {
        motion.set_declared_scales(self.declared_scales);
        motion.set_declared_translations(self.declared_translations);
        motion.set_declared_settle_translations(self.declared_settle_translations);
        motion.set_declared_opacities(self.declared_opacities);
        let reduced = motion.reduced_motion();
        for decl in motion.declared_translations() {
            let tr = decl.transition.effective(reduced);
            let (value, moving) = match tr.progress(now_ns.saturating_sub(decl.started_ns)) {
                Some(p) => (
                    [
                        decl.from[0] + (decl.to[0] - decl.from[0]) * p,
                        decl.from[1] + (decl.to[1] - decl.from[1]) * p,
                    ],
                    true,
                ),
                None => (decl.to, false),
            };
            self.transforms.set_translation(decl.transform, value);
            self.transforms.set_moving(decl.transform, moving);
        }
        for decl in motion.declared_settle_translations() {
            let settle = if reduced { decl.settle.reduced() } else { decl.settle };
            let moving = settle.settling(now_ns);
            let value = if moving { settle.sample(now_ns) } else { settle.target() };
            self.transforms.set_translation(
                decl.transform,
                [decl.base[0] + decl.scale[0] * value, decl.base[1] + decl.scale[1] * value],
            );
            self.transforms.set_moving(decl.transform, moving);
        }
        for decl in motion.declared_opacities() {
            let tr = decl.transition.effective(reduced);
            let value = match tr.progress(now_ns.saturating_sub(decl.started_ns)) {
                Some(p) => (decl.from + (decl.to - decl.from) * p).clamp(0.0, 1.0),
                None => decl.to.clamp(0.0, 1.0),
            };
            self.effects.set_opacity(decl.effect, value);
        }
        self.transforms.resolve();
        self.effects.resolve();
        let hit_regions = self.hits.to_hit_test_regions();
        let (full_redraw, mut dirty_rects) = damage.finish_frame(surface_hash, viewport, force_full);
        if !full_redraw { dirty_rects.append(&mut self.damage); }
        let mut scene = SceneTransaction {
            display_list: Arc::new(self.list), transforms: self.transforms, clips: self.clips,
            effects: self.effects, scrolls: self.scrolls, hit_regions, dirty_rects, full_redraw,
        };
        if motion.is_active() {
            let step = motion.clone().apply_and_step(now_ns, &mut scene);
            if !step.dirty_rects.is_empty() && !scene.full_redraw {
                scene.dirty_rects.extend(step.dirty_rects);
            }
        }
        (scene, self.hits)
    }
}

impl SceneAssembly<(), ()> {
    pub fn standalone(viewport: [f32; 2], scale: f32, paint: impl FnOnce(&mut crate::PaintCtx<'_>)) -> SceneTransaction {
        let mut out = SubtreeBuilder::new(viewport, scale, false, InteractionSnapshot::empty());
        paint(&mut crate::PaintCtx::from_builder(&mut out));
        let mut assembly = Self::new(TransformTree::new(), viewport, scale, 0.0);
        out.finish(0, None, Rect::from_size(viewport), false, |()| ())
            .splice_into([0.0; 2], false, false, &mut assembly.splice_target(), |()| ());
        assembly.finalize(viewport, 0, true, 0, &mut PodDamageTracker::default(), &mut CompositorMotionState::default()).0
    }
}

impl<T, O> RetainedSubtree<T, O> {
    pub(crate) fn retire_surfaces<K: Clone + PartialEq>(&self, owner: &K, live: &[PaintedSurface], now_ns: u64, retired: &mut Vec<RetiredSurface<K>>) {
        retired.retain(|surface| surface.owner != *owner || !live.iter().any(|painted| painted.key == surface.key));
        let gone = |surface: &&PaintedSurface| !live.iter().any(|painted| painted.key == surface.key);
        for surface in self.surfaces.iter().filter(gone) {
            let nested = self.surfaces.iter().filter(gone).any(|outer| outer.key != surface.key
                && outer.commands.start <= surface.commands.start && surface.commands.end <= outer.commands.end);
            if !nested { retired.push(RetiredSurface::retire(owner.clone(), self, surface, now_ns)); }
        }
    }

    pub fn has_declared_a11y(&self) -> bool { !self.a11y_nodes.is_empty() }
    pub(crate) fn declares_a11y(&self) -> bool { self.declares_a11y }
    pub(crate) fn distinct_hit_owners(&self) -> &[O] { &self.distinct_hit_owners }
    pub(crate) fn used_interaction(&self) -> bool { self.used_interaction }

    pub(crate) fn target_uses_interaction(&self, cache_key: &O, owner: &O, target: &T) -> bool
    where
        O: PartialEq + std::hash::Hash,
        T: std::hash::Hash,
    {
        if !self.used_interaction {
            return false;
        }
        let owned_tok = crate::hash_key((1u8, owner, target));
        if self.interactive_targets.contains(&owned_tok) {
            return true;
        }
        cache_key == owner && self.interactive_targets.contains(&crate::hash_key((0u8, target)))
    }

    pub fn modal(&self) -> Option<ModalFocus> { self.modal }

    pub(crate) fn inherit_layer_revisions(&mut self, previous: &Self) {
        let commands = &self.commands;
        for (index, layer) in self.layers.iter_mut().enumerate() {
            let old = previous.layers.get(index);
            let unchanged = old.is_some_and(|old| commands.get(layer.commands()) == previous.commands.get(old.commands()));
            layer.revision = old.map_or(1, |old| if unchanged { old.revision } else { old.revision.wrapping_add(1) });
        }
    }

    pub fn emit_focus_entries(&self, focus: &mut FocusManager) {
        for &(entry, _) in &self.focus_entries {
            focus.register(entry);
        }
    }

    pub fn emit_focus_entries_with(&self, mut f: impl FnMut(FocusEntry, Option<&O>)) {
        for (entry, owner) in &self.focus_entries {
            f(*entry, owner.as_ref());
        }
    }

    pub fn emit_declared_a11y(&self, translation: [f32; 2], tree: &mut TreeBuilder<O>, scroll_bounds: &mut HashMap<accesskit::NodeId, ScrollA11yBounds>)
    where
        O: Clone,
    {
        let moved = translation[0].abs() > 1e-4 || translation[1].abs() > 1e-4;
        let (dx, dy) = (f64::from(translation[0]), f64::from(translation[1]));
        for entry in &self.a11y_nodes {
            let mut node = entry.node.clone();
            if moved && let Some(b) = node.bounds() {
                node.set_bounds(accesskit::Rect::new(b.x0 + dx, b.y0 + dy, b.x1 + dx, b.y1 + dy));
            }
            if let Some(scroll) = entry.scroll { scroll_bounds.insert(entry.id, scroll.translated(translation[0], translation[1])); }
            match (&entry.owner, entry.parent) {
                (Some(owner), parent) => tree.defer(owner.clone(), parent, entry.id, node),
                (None, Some(parent)) => { tree.push_child(parent, entry.id, node); }
                (None, None) => { tree.push_node(entry.id, node); }
            }
        }
        if let Some((prio, id)) = self.a11y_focus {
            tree.request_focus(prio, id);
        }
    }

    pub(crate) fn splice_into(
        &self, live_translation: [f32; 2], moving: bool, takes_input: bool, target: &mut SubtreeSpliceTarget<'_, T, O>,
        fallback_owner: impl FnMut(&T) -> O,
    ) -> SpliceOffsets
    where
        T: Clone,
        O: Clone,
    {
        for st in &self.transforms {
            let translation =
                if Some(st.id) == self.root_transform { live_translation } else { st.translation };
            target.transforms.set_node(st.id, st.parent, translation, st.scale);
        }
        if let Some(root) = self.root_transform { target.transforms.set_moving(root, moving); }
        target.declared_scales.extend_from_slice(&self.declared_scales);
        let shift_damage = |damage: Rect| {
            if damage.is_empty() { damage } else { damage.translate(live_translation[0], live_translation[1]) }
        };
        target.declared_translations.extend(self.declared_translations.iter().map(|decl| DeclaredTranslation {
            damage: shift_damage(decl.damage),
            ..*decl
        }));
        target.declared_settle_translations.extend(self.declared_settle_translations.iter().map(|decl| {
            DeclaredSettleTranslation {
                damage: shift_damage(decl.damage),
                ..*decl
            }
        }));
        let clip = target.clips.splice(&self.clips);
        let effect = target.effects.splice(&self.effects);
        target.declared_opacities.extend(self.declared_opacities.iter().map(|decl| DeclaredOpacity {
            effect: effect.rebase(decl.effect),
            damage: shift_damage(decl.damage),
            ..*decl
        }));
        let scroll = target.scrolls.splice(&self.scrolls);
        let offsets = SpliceOffsets { clip, effect, scroll, hit_base: target.hits.len() };
        let mut start = PaintPosition::default();
        let mut fallback_owner = fallback_owner;
        for range in &self.overlays {
            self.splice_paint(start..range.start, offsets, live_translation, takes_input, target, &mut fallback_owner);
            start = range.end;
        }
        let end = PaintPosition { commands: self.commands.len(), hits: self.hits.len() };
        self.splice_paint(start..end, offsets, live_translation, takes_input, target, &mut fallback_owner);
        offsets
    }

    pub(crate) fn apply_live_translations(
        &self,
        live_translation: [f32; 2],
        last_scalars: &mut Vec<(u64, u32)>,
        mut read_scalar: impl FnMut(u64) -> Option<f32>,
        target: &mut SubtreeSpliceTarget<'_, T, O>,
    ) {
        if self.declared_live_translations.is_empty() {
            last_scalars.clear();
            return;
        }
        let mut next_scalars: Vec<(u64, u32)> = Vec::new();
        let mut damaged: Vec<Rect> = Vec::new();
        for decl in &self.declared_live_translations {
            let Some(value) = read_scalar(decl.key) else { continue };
            let bits = value.to_bits();
            let prev = last_scalars.iter().find_map(|&(k, v)| (k == decl.key).then_some(v));
            if !next_scalars.iter().any(|&(k, _)| k == decl.key) {
                next_scalars.push((decl.key, bits));
            }
            target.transforms.set_translation(
                decl.transform,
                [decl.base[0] + decl.scale[0] * value, decl.base[1] + decl.scale[1] * value],
            );
            target.transforms.set_moving(decl.transform, true);
            if prev != Some(bits) && !decl.damage.is_empty() {
                let shifted = decl.damage.translate(live_translation[0], live_translation[1]);
                if !damaged.contains(&shifted) {
                    damaged.push(shifted);
                }
            }
        }
        *last_scalars = next_scalars;
        target.damage.extend(damaged);
    }

    #[cfg(debug_assertions)]
    pub(crate) fn matches_cached(&self, other: &Self) -> bool
    where
        T: Clone + PartialEq,
        O: Clone + PartialEq,
    {
        if self.declared_live_translations.is_empty() && other.declared_live_translations.is_empty() {
            return self == other;
        }
        let normalize = |tree: &Self| {
            let mut copy = tree.clone();
            for decl in &copy.declared_live_translations {
                if let Some(st) = copy.transforms.iter_mut().find(|st| st.id == decl.transform) {
                    st.translation = decl.base;
                }
            }
            copy
        };
        normalize(self) == normalize(other)
    }

    pub(crate) fn splice_overlays(&self, offsets: SpliceOffsets, translation: [f32; 2], takes_input: bool,
        target: &mut SubtreeSpliceTarget<'_, T, O>, mut fallback_owner: impl FnMut(&T) -> O,
        surface_ranges: &mut Vec<(u64, std::ops::Range<usize>)>,
    ) where T: Clone, O: Clone {
        for range in &self.overlays {
            let start = target.list.commands.len();
            self.splice_paint(range.start..range.end, offsets, translation, takes_input, target, &mut fallback_owner);
            if let Some(generation) = range.generation { surface_ranges.push((generation, start..target.list.commands.len())); }
        }
    }

    fn splice_paint(&self, items: std::ops::Range<PaintPosition>, offsets: SpliceOffsets, translation: [f32; 2], takes_input: bool,
        target: &mut SubtreeSpliceTarget<'_, T, O>, fallback_owner: impl FnMut(&T) -> O,
    ) where T: Clone, O: Clone {
        let (first, base) = (items.start.commands, target.list.commands.len());
        for cmd in &self.commands[first..items.end.commands] {
            target.list.push(rebase_draw_cmd(cmd, offsets));
        }
        for (ordinal, layer) in self.layers.iter().enumerate()
            .filter(|(_, layer)| layer.start >= first && layer.end <= items.end.commands)
        {
            target.list.layers.push(RetainedLayer {
                id: crate::hash_key((layer.transform, ordinal)),
                start: base + layer.start - first, end: base + layer.end - first,
                clip: layer.clip.map(|id| offsets.clip.rebase(id)), effect: offsets.effect.rebase(layer.effect), ..*layer
            });
        }
        if !takes_input { return; }
        let hits = items.start.hits..items.end.hits;
        let run = target.hits.len();
        let parent_index = |parent| {
            if parent >= hits.start { return run + (parent - hits.start); }
            let skipped: usize = self.overlays.iter().take_while(|r| r.end.hits <= parent)
                .map(|r| r.end.hits - r.start.hits).sum();
            offsets.hit_base + parent - skipped
        };
        target.hits.splice_entries(&self.hits[hits.clone()], &self.hit_owners[hits.clone()], parent_index, translation, offsets.scroll, fallback_owner);
    }
}

fn rebase_draw_cmd(cmd: &DrawCmd, offsets: SpliceOffsets) -> DrawCmd {
    let mut copy = cmd.clone();
    let (_, clip, effect) = copy.properties_mut();
    *clip = clip.map(|id| offsets.clip.rebase(id));
    *effect = offsets.effect.rebase(*effect);
    copy
}

pub(crate) fn take_surface_commands(scene: &mut SceneTransaction, range: std::ops::Range<usize>) -> Option<(Rect, SceneTransaction)> {
    let list = &scene.display_list;
    let window = Rect::new(0., 0., list.viewport.width, list.viewport.height);
    let visible = |cmd: &DrawCmd| {
        let bounds = cmd.world_bounds(&scene.transforms).intersect(window);
        cmd.clip().and_then(|id| scene.clips.resolved(id, &scene.transforms))
            .map_or(bounds, |(clip, _)| bounds.intersect(clip))
    };
    let paint = list.commands.get(range.clone())?.iter().try_fold(Rect::ZERO, |bounds, cmd| {
        match cmd {
            DrawCmd::GlassPanel { mode, .. } | DrawCmd::GlassPath { mode, .. } | DrawCmd::GlassArc { mode, .. }
                if *mode == ctk_scene::GlassMode::ElevatedBlur => None,
            DrawCmd::GlassPanel { .. } | DrawCmd::GlassPath { .. } | DrawCmd::GlassArc { .. }
                if {
                    let b = visible(cmd);
                    !b.is_empty()
                        && list.commands[..range.start]
                            .iter()
                            .any(|prev| !matches!(prev, DrawCmd::ShadowSdf { .. }) && !visible(prev).intersect(b).is_empty())
                } => None,
            _ => Some(bounds.union(visible(cmd))),
        }
    })?;
    if paint.is_empty() { return None; }
    let bounds = Rect::from_min_max(paint.x.floor(), paint.y.floor(), paint.max_x().ceil(), paint.max_y().ceil()).intersect(window);
    if list.commands[range.end..].iter().any(|cmd| !bounds.intersect(visible(cmd)).is_empty()) { return None; }
    let list = Arc::make_mut(&mut scene.display_list);
    list.layers.retain(|layer| layer.end <= range.start);
    let commands: Vec<DrawCmd> = list.commands.drain(range).collect();
    let mut child = SceneExtract::new(scene, [bounds.x, bounds.y], Size::new(bounds.width, bounds.height));
    commands.into_iter().for_each(|cmd| child.push(cmd));
    Some((bounds, child.finish()))
}

#[cfg(test)]
mod overlay_surface_tests {
    use super::*;
    use accesskit::{Node, NodeId, Role};
    use crate::{BuildInputs, Component, Components, PaintCtx, StableTransformPool};
    use ctk_scene::{Color, EffectId, Radii};

    struct Panel { overlaps: bool }

    impl Component for Panel {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();

        fn key(&self) -> u8 { 1 }

        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, u8, u8>) {
            out.declare(Rect::new(0., 0., 80., 40.)).fill(Color::WHITE).finish();
            let scope = out.begin_overlay();
            let tx = out.alloc_transform(&StableTransformPool::new(), 1, [69.25, 5.5], [2., 1.]);
            out.with_transform(tx, |out| {
                out.with_clip(Rect::new(2., 1., 20., 14.), Radii::uniform(2.), |out| {
                    out.declare(Rect::new(0., 0., 20., 20.)).fill(Color::WHITE).finish();
                });
            });
            out.hit_raw(Rect::new(74., 8., 5., 4.), None, 7);
            out.a11y(Some(NodeId(1)), NodeId(7), || Node::new(Role::Button));
            out.end_surface_overlay(scope, 10);
            let scope = out.begin_overlay();
            let x = if self.overlaps { 75. } else { 2. };
            out.declare(Rect::new(x, 8., 3., 2.)).fill(Color::WHITE).finish();
            out.end_overlay(scope);
        }
    }

    fn assemble(components: &mut Components<Panel>, size: [f32; 2]) -> SceneTransaction {
        let mut assembly = SceneAssembly::new(TransformTree::new(), size, 1.25, 0.);
        components.build_scene(&(), size, 1.25, &mut assembly.splice_target());
        let (scene, hits) = assembly.finalize(size, 1, true, 0, &mut PodDamageTracker::new(), &mut CompositorMotionState::new());
        assert_eq!(hits.hit_test_owned([75., 9.]).map(|(_, owner, target, _)| (owner, *target)), Some((1, 7)));
        scene
    }

    #[test]
    fn retained_surface_rebases_only_its_visible_paint_and_keeps_mounted_input() {
        let mut components = Components::new();
        components.push(Panel { overlaps: false });
        let mut previous = None;
        for frame in 0..2 {
            let mut parent = assemble(&mut components, [80., 40.]);
            if frame == 1 {
                parent.transforms.push(None, [20., 10.], [1., 1.]);
                parent.transforms.resolve();
                parent.dirty_rects.push(Rect::new(1., 2., 3., 4.));
                parent.full_redraw = false;
            }
            let before = parent.clone();
            assert!(components.take_overlay_surface(9, &mut parent).is_none());
            let (rect, surface) = components.take_overlay_surface(10, &mut parent).expect("native surface");
            assert_eq!(rect, Rect::new(73., 6., 7., 15.));
            assert_eq!(surface.display_list.viewport, Size::new(7., 15.));
            assert_eq!(surface.display_list.scale, 1.25);
            assert_eq!(surface.display_list.commands.len(), 1);
            assert_eq!(parent.display_list.commands, [before.display_list.commands[0].clone(), before.display_list.commands[2].clone()]);
            let local = &surface.display_list.commands[0];
            let original = &before.display_list.commands[1];
            assert_eq!(local.world_bounds(&surface.transforms), original.world_bounds(&parent.transforms).translate(-rect.x, -rect.y));
            let (clip, radii) = before.clips.resolved(original.clip().unwrap(), &before.transforms).unwrap();
            assert_eq!(surface.clips.resolved(local.clip().unwrap(), &surface.transforms), Some((clip.translate(-rect.x, -rect.y), radii)));
            assert_eq!(parent.hit_regions, before.hit_regions);
            assert!(!parent.hit_regions.0.is_empty());
            assert_eq!(surface.hit_regions, Default::default());
            assert!(surface.dirty_rects.is_empty() && surface.full_redraw);
            let semantics = components.build_accessibility(&(), TreeBuilder::new(NodeId(1), NodeId(1)), Node::new(Role::Window));
            assert!(semantics.nodes.iter().any(|(id, node)| *id == NodeId(7) && node.role() == Role::Button));
            if let Some(previous) = &previous { assert_eq!(previous, &surface); }
            previous = Some(surface);
        }
    }


    #[test]
    fn mounted_native_surface_covers_fractional_parent_edge_and_damages_its_vacated_pixels() {
        let mut components = Components::new();
        components.push(Panel { overlaps: false });
        let mut stack = crate::PopupStack::<(), ()>::new();
        let mut parent = assemble(&mut components, [79.5, 40.]);
        let rect = Rect::new(73., 6., 6.5, 15.);
        parent.hit_regions.1 = Some(ctk_scene::NonmodalTransient {
            generation: 10, opener: Rect::new(3., 2., 5., 4.), bounds: ctk_scene::PopupOutline::rectangular(rect),
        });
        parent.full_redraw = false;
        parent.dirty_rects.clear();
        stack.sync_mounted_surface(&mut components, &mut parent, crate::MotionTokens::DEFAULT.popup(), 0);
        let spec = stack.surface_spec(crate::PopupSlot::Menu, 1.25, || panic!("mounted paint owns its theme")).unwrap();
        assert_eq!(spec.placed_origin, Some([73., 6.]));
        assert_eq!(spec.logical_size, [7, 15]);
        assert_eq!(parent.dirty_rects, [rect]);
        parent.hit_regions.1 = None;
        parent.dirty_rects.clear();
        stack.sync_mounted_surface(&mut components, &mut parent, crate::MotionTokens::DEFAULT.popup(), 0);
        assert_eq!(parent.dirty_rects, [rect]);
        assert!(stack.mounted_surface_generation().is_none());
    }

    #[test]
    fn parent_destination_reads_stay_in_the_original_surface() {
        let mut components = Components::new();
        components.push(Panel { overlaps: false });
        let mut parent = assemble(&mut components, [80., 40.]);
        let cmd = &mut Arc::make_mut(&mut parent.display_list).commands[1];
        *cmd = DrawCmd::GlassPanel { rect: Rect::new(73., 7., 6., 12.), radii: Radii::ZERO, shape: ctk_scene::ShapeKind::Squircle,
            tint: [0.; 4], border_color: [0.; 4], border_width: 0., mode: ctk_scene::GlassMode::ElevatedBlur,
            transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT, contrast: None };
        let before = parent.clone();
        assert!(components.take_overlay_surface(10, &mut parent).is_none());
        assert_eq!(parent, before);
    }

    #[test]
    fn later_overlapping_overlay_keeps_original_scene_and_z_order() {
        let mut components = Components::new();
        components.push(Panel { overlaps: true });
        let mut parent = assemble(&mut components, [80., 40.]);
        let original = parent.clone();
        assert!(components.take_overlay_surface(10, &mut parent).is_none());
        assert_eq!(parent, original);
        assert!(Arc::ptr_eq(&parent.display_list, &original.display_list));
    }
}
