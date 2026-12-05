use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use ctk_scene::{
    ClipId, ClipNode, ClipOffset, ClipTree, DisplayList, DrawCmd, EffectTree, Rect,
    SceneTransaction, ScrollNode, ScrollOffset, ScrollTree, Size, TransformId, TransformTree,
};

use crate::a11y::{FocusPriority, TreeBuilder};
use crate::focus::{FocusEntry, FocusManager};
use crate::glass::{StillBackdropRect, clip_concentric_backdrops};
use crate::hit::{HitEntry, HitRegistry, OwnedHits};
use crate::interaction::InteractionSnapshot;
use crate::motion::CompositorMotionState;
use crate::tree::PodDamageTracker;

pub struct InputLayouts<L> {
    submitted: VecDeque<(u64, Arc<L>)>,
    presented: u64,
    capture: Option<(u64, Arc<L>)>,
}

impl<L> Default for InputLayouts<L> {
    fn default() -> Self { Self { submitted: VecDeque::new(), presented: 0, capture: None } }
}

impl<L> InputLayouts<L> {
    pub fn submit(&mut self, seq: u64, layout: Arc<L>) {
        if seq != 0 && self.submitted.back().is_none_or(|(last, _)| seq > *last) {
            self.submitted.push_back((seq, layout));
        }
    }

    pub fn at(&self, seq: u64) -> Option<&Arc<L>> {
        self.submitted.iter().rev().chain(&self.capture).find(|(id, _)| *id == seq).map(|(_, layout)| layout)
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
    pub fn captured(&self) -> Option<&Arc<L>> { self.capture.as_ref().map(|(_, layout)| layout) }
    pub fn capture(&mut self, seq: u64, layout: Arc<L>) { self.capture = Some((seq, layout)); }
    pub fn release(&mut self) { self.capture = None; }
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
}
impl ScrollA11yBounds {
    fn translated(mut self, dx: f32, dy: f32) -> Self {
        self.rect = self.rect.translate(dx, dy); self.clip = self.clip.translate(dx, dy); self
    }
    pub fn apply(&self, node: &mut accesskit::Node, offset_y: f32) {
        let rect = self.rect.translate(0., -offset_y).intersect(self.clip);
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
    pub scroll: ScrollOffset,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PaintPosition { pub commands: usize, pub hits: usize }

#[derive(Clone, Debug, PartialEq)]
pub struct RetainedSubtree<T, O> {
    pub revision: u64,
    pub root_transform: Option<TransformId>,
    commands: Vec<DrawCmd>,
    clips: Vec<ClipNode>,
    scrolls: Vec<ScrollNode>,
    transforms: Vec<SubtreeTransform>,
    pub(crate) hits: Vec<HitEntry<T>>,
    hit_owners: Vec<O>,
    pub(crate) overlays: Vec<std::ops::Range<PaintPosition>>,
    distinct_hit_owners: Vec<O>,
    still_backdrops: Vec<StillBackdropRect>,
    a11y_nodes: Vec<DeclaredA11yNode<O>>,
    a11y_focus: Option<(FocusPriority, accesskit::NodeId)>,
    focus_entries: Vec<(FocusEntry, Option<O>)>,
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
            commands: Vec::new(), clips: Vec::new(), scrolls: Vec::new(), transforms: Vec::new(),
            hits: Vec::new(), hit_owners: Vec::new(), overlays: Vec::new(), distinct_hit_owners: Vec::new(),
            still_backdrops: Vec::new(), a11y_nodes: Vec::new(), a11y_focus: None,
            focus_entries: Vec::new(),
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
    pub(crate) last_translation: [f32; 2],
    pub(crate) subtree: RetainedSubtree<T, O>,
}

impl<K, T, O> Default for SubtreeCache<K, T, O> {
    fn default() -> Self {
        Self {
            key: None, last_visible: false, last_translation: [0.0, 0.0],
            subtree: RetainedSubtree::default(),
        }
    }
}

pub struct SubtreeBuilder<T, O> {
    pub list: DisplayList,
    pub clips: ClipTree,
    pub scrolls: ScrollTree,
    pub hits: HitRegistry<T>,
    hit_owners: Vec<O>,
    pub(crate) overlays: Vec<std::ops::Range<PaintPosition>>,
    pub interaction: InteractionSnapshot<O, T>,
    pub transforms: Vec<SubtreeTransform>,
    pub still_backdrops: Vec<StillBackdropRect>,
    a11y_nodes: Vec<DeclaredA11yNode<O>>,
    a11y_focus: Option<(FocusPriority, accesskit::NodeId)>,
    focus_entries: Vec<(FocusEntry, Option<O>)>,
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
            clips: ClipTree::new(), scrolls: ScrollTree::new(), hits: HitRegistry::new(),
            hit_owners: Vec::new(), overlays: Vec::new(), interaction, transforms: Vec::new(),
            still_backdrops: Vec::new(), a11y_nodes: Vec::new(), a11y_focus: None,
            focus_entries: Vec::new(),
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
            revision, root_transform, commands: self.list.commands,
            clips: self.clips.nodes().to_vec(), scrolls: self.scrolls.nodes().to_vec(),
            transforms: self.transforms, hits: self.hits.drain_entries(),
            hit_owners: self.hit_owners, overlays: self.overlays, distinct_hit_owners,
            still_backdrops: self.still_backdrops,
            a11y_nodes: self.a11y_nodes, a11y_focus: self.a11y_focus,
            focus_entries: self.focus_entries,
            interactive_targets: self.interactive_targets,
            declares_a11y: self.declares_a11y, used_interaction: self.used_interaction,
            base_rect, content_damage_base: self.content_damage_base, elevated,
        }
    }
}

pub struct SubtreeSpliceTarget<'a, T, O> {
    pub transforms: &'a mut TransformTree,
    pub clips: &'a mut ClipTree,
    pub scrolls: &'a mut ScrollTree,
    pub list: &'a mut DisplayList,
    pub hits: &'a mut OwnedHits<T, O>,
    pub still_backdrops: &'a mut Vec<StillBackdropRect>,
}

pub struct SceneAssembly<T, O> {
    pub transforms: TransformTree,
    pub clips: ClipTree,
    pub effects: EffectTree,
    pub scrolls: ScrollTree,
    pub list: DisplayList,
    pub hits: OwnedHits<T, O>,
    pub still_backdrops: Vec<StillBackdropRect>,
}

impl<T, O> SceneAssembly<T, O> {
    pub fn new(
        transforms: TransformTree, viewport: [f32; 2], scale: f32, outer_corner_radius: f32,
    ) -> Self {
        let list = DisplayList::new(Size::new(viewport[0], viewport[1]), scale)
            .with_corner_radius(outer_corner_radius);
        Self {
            transforms, clips: ClipTree::new(), effects: EffectTree::new(),
            scrolls: ScrollTree::new(), list, hits: OwnedHits::new(), still_backdrops: Vec::new(),
        }
    }

    pub fn splice_target(&mut self) -> SubtreeSpliceTarget<'_, T, O> {
        SubtreeSpliceTarget {
            transforms: &mut self.transforms, clips: &mut self.clips, scrolls: &mut self.scrolls,
            list: &mut self.list, hits: &mut self.hits, still_backdrops: &mut self.still_backdrops,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn finalize(
        mut self, viewport: [f32; 2], outer_corner_radius: f32, surface_hash: u64,
        force_full: bool, now_ns: u64, damage: &mut PodDamageTracker,
        motion: &CompositorMotionState,
    ) -> (SceneTransaction, OwnedHits<T, O>, Vec<StillBackdropRect>) {
        clip_concentric_backdrops(&mut self.still_backdrops, viewport, outer_corner_radius);
        self.transforms.resolve();
        self.effects.resolve();
        let hit_regions = self.hits.to_hit_test_regions();
        let (full_redraw, dirty_rects) = damage.finish_frame(surface_hash, viewport, force_full);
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
        (scene, self.hits, self.still_backdrops)
    }
}

impl<T, O> RetainedSubtree<T, O> {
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
        &self, live_translation: [f32; 2], target: &mut SubtreeSpliceTarget<'_, T, O>,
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
        let clip = target.clips.splice(&self.clips);
        let scroll = target.scrolls.splice(&self.scrolls);
        let offsets = SpliceOffsets { clip, scroll, hit_base: target.hits.len() };
        let mut start = PaintPosition::default();
        let mut fallback_owner = fallback_owner;
        for range in &self.overlays {
            self.splice_paint(start..range.start, offsets, live_translation, target, &mut fallback_owner);
            start = range.end;
        }
        let end = PaintPosition { commands: self.commands.len(), hits: self.hits.len() };
        self.splice_paint(start..end, offsets, live_translation, target, &mut fallback_owner);
        for bd in &self.still_backdrops {
            target.still_backdrops.push(StillBackdropRect {
                rect: bd.rect.translate(live_translation[0], live_translation[1]),
                radii: bd.radii,
            });
        }
        offsets
    }

    pub(crate) fn splice_overlays(&self, offsets: SpliceOffsets, translation: [f32; 2],
        target: &mut SubtreeSpliceTarget<'_, T, O>, mut fallback_owner: impl FnMut(&T) -> O,
    ) where T: Clone, O: Clone {
        for range in &self.overlays {
            self.splice_paint(range.clone(), offsets, translation, target, &mut fallback_owner);
        }
    }

    fn splice_paint(&self, items: std::ops::Range<PaintPosition>, offsets: SpliceOffsets, translation: [f32; 2],
        target: &mut SubtreeSpliceTarget<'_, T, O>, fallback_owner: impl FnMut(&T) -> O,
    ) where T: Clone, O: Clone {
        for cmd in &self.commands[items.start.commands..items.end.commands] {
            target.list.push(rebase_draw_cmd_clip(cmd, offsets.clip));
        }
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

fn rebase_draw_cmd_clip(cmd: &DrawCmd, clip_offset: ClipOffset) -> DrawCmd {
    if clip_offset.is_zero() { return cmd.clone(); }
    let shift = |clip: Option<ClipId>| clip.map(|c| clip_offset.rebase(c));
    let mut copy = cmd.clone();
    match &mut copy {
        DrawCmd::QuadSdf { clip, .. }
        | DrawCmd::Popover { clip, .. }
        | DrawCmd::ShadowSdf { clip, .. }
        | DrawCmd::GlassPanel { clip, .. }
        | DrawCmd::GlassPath { clip, .. }
        | DrawCmd::StrokeQuad { clip, .. }
        | DrawCmd::RingArc { clip, .. }
        | DrawCmd::GlassArc { clip, .. }
        | DrawCmd::ConcaveFillet { clip, .. }
        | DrawCmd::StepArea { clip, .. }
        | DrawCmd::Polyline { clip, .. }
        | DrawCmd::GlyphRun { clip, .. }
        | DrawCmd::Image { clip, .. }
        | DrawCmd::Icon { clip, .. }
        | DrawCmd::PunchHole { clip, .. } => *clip = shift(*clip),
        DrawCmd::FillQuad(quad) => quad.clip = shift(quad.clip),
        DrawCmd::Custom(draw) => draw.clip = shift(draw.clip),
        DrawCmd::TextRun(run) => run.clip = shift(run.clip),
    }
    copy
}
