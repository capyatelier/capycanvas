use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Arc;

use ctk_scene::{
    ClipId, ClipNode, ClipOffset, ClipTree, DisplayList, DrawCmd, EffectId, EffectTree, GlassMode,
    Radii, Rect, SceneTransaction, ScrollNode, ScrollOffset, ScrollTree, ShapeKind, Size,
    TextAlign, TextRun, TransformId, TransformTree,
};

use crate::a11y::{FocusPriority, TreeBuilder};
use crate::sliders::{ScrollAreaKey, ScrollBinding};
use crate::glass::{StillBackdropRect, clip_concentric_backdrops};
use crate::hit::{HitEntry, HitRegistry, OwnedHits};
use crate::interaction::InteractionSnapshot;
use crate::motion::CompositorMotionState;
use crate::style::Tokens;
use crate::tree::PodDamageTracker;

#[derive(Clone, Debug)]
pub struct DeclaredA11yNode<O> {
    pub parent: Option<accesskit::NodeId>,
    pub id: accesskit::NodeId,
    pub node: accesskit::Node,
    pub owner: Option<O>,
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
    pub(crate) clip: ClipOffset,
    pub scroll: ScrollOffset,
}

#[derive(Clone, Debug)]
pub struct RetainedSubtree<T, O> {
    pub revision: u64,
    pub root_transform: Option<TransformId>,
    commands: Vec<DrawCmd>,
    clips: Vec<ClipNode>,
    scrolls: Vec<ScrollNode>,
    transforms: Vec<SubtreeTransform>,
    pub(crate) hits: Vec<HitEntry<T>>,
    hit_owners: Vec<O>,
    distinct_hit_owners: Vec<O>,
    still_backdrops: Vec<StillBackdropRect>,
    a11y_nodes: Vec<DeclaredA11yNode<O>>,
    a11y_focus: Option<(FocusPriority, accesskit::NodeId)>,
    declares_a11y: bool,
    used_interaction: bool,
    pub base_rect: Rect,
    pub content_damage_base: Vec<Rect>,
    pub elevated: bool,
    dirty: bool,
}

impl<T, O> Default for RetainedSubtree<T, O> {
    fn default() -> Self {
        Self {
            revision: 0,
            root_transform: None,
            commands: Vec::new(),
            clips: Vec::new(),
            scrolls: Vec::new(),
            transforms: Vec::new(),
            hits: Vec::new(),
            hit_owners: Vec::new(),
            distinct_hit_owners: Vec::new(),
            still_backdrops: Vec::new(),
            a11y_nodes: Vec::new(),
            a11y_focus: None,
            declares_a11y: false,
            used_interaction: false,
            base_rect: Rect::ZERO,
            content_damage_base: Vec::new(),
            elevated: false,
            dirty: false,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct SubtreeCache<K, T, O> {
    key: Option<K>,
    pub(crate) last_visible: bool,
    pub(crate) last_translation: [f32; 2],
    pub(crate) subtree: RetainedSubtree<T, O>,
}

impl<K, T, O> Default for SubtreeCache<K, T, O> {
    fn default() -> Self {
        Self {
            key: None,
            last_visible: false,
            last_translation: [0.0, 0.0],
            subtree: RetainedSubtree::default(),
        }
    }
}

impl<K: PartialEq, T, O> SubtreeCache<K, T, O> {
    pub(crate) fn ensure_built(
        &mut self,
        key: K,
        force: bool,
        build: impl FnOnce(u64) -> RetainedSubtree<T, O>,
    ) -> &RetainedSubtree<T, O> {
        if self.subtree.dirty || force || self.key.as_ref() != Some(&key) {
            let next_rev = self.subtree.revision.wrapping_add(1);
            self.subtree = build(next_rev);
            self.key = Some(key);
        }
        &self.subtree
    }
}

pub struct SubtreeBuilder<T, O> {
    pub list: DisplayList,
    pub clips: ClipTree,
    pub scrolls: ScrollTree,
    pub hits: HitRegistry<T>,
    hit_owners: Vec<O>,
    pub interaction: InteractionSnapshot<O, T>,
    pub transforms: Vec<SubtreeTransform>,
    pub still_backdrops: Vec<StillBackdropRect>,
    a11y_nodes: Vec<DeclaredA11yNode<O>>,
    a11y_focus: Option<(FocusPriority, accesskit::NodeId)>,
    declares_a11y: bool,
    used_interaction: bool,
    pub content_damage_base: Vec<Rect>,
    root_transform: Option<TransformId>,
    pub base_rect: Rect,
    pub elevated: bool,
}

impl<T, O> SubtreeBuilder<T, O> {
    pub(crate) fn new(
        viewport: [f32; 2],
        scale: f32,
        declares_a11y: bool,
        interaction: InteractionSnapshot<O, T>,
    ) -> Self {
        Self {
            list: DisplayList::new(Size::new(viewport[0], viewport[1]), scale),
            clips: ClipTree::new(),
            scrolls: ScrollTree::new(),
            hits: HitRegistry::new(),
            hit_owners: Vec::new(),
            interaction,
            transforms: Vec::new(),
            still_backdrops: Vec::new(),
            a11y_nodes: Vec::new(),
            a11y_focus: None,
            declares_a11y,
            used_interaction: false,
            content_damage_base: Vec::new(),
            root_transform: None,
            base_rect: Rect::ZERO,
            elevated: false,
        }
    }

    pub fn declares_a11y(&self) -> bool {
        self.declares_a11y
    }

    pub fn interaction_for(&mut self, target: &T, node: Option<accesskit::NodeId>) -> crate::Interaction
    where
        T: PartialEq,
    {
        self.used_interaction = true;
        self.interaction.for_target(target, node)
    }

    pub fn interaction_for_owned(&mut self, owner: &O, target: &T, node: Option<accesskit::NodeId>) -> crate::Interaction
    where
        O: PartialEq,
        T: PartialEq,
    {
        self.used_interaction = true;
        self.interaction.for_owned_target(owner, target, node)
    }

    pub fn interaction_for_node(&mut self, node: accesskit::NodeId) -> crate::Interaction {
        self.used_interaction = true;
        self.interaction.for_node(node)
    }

    pub fn push_a11y(
        &mut self,
        parent: Option<accesskit::NodeId>,
        id: accesskit::NodeId,
        node: impl FnOnce() -> accesskit::Node,
    ) {
        if self.declares_a11y {
            self.a11y_nodes.push(DeclaredA11yNode { parent, id, node: node(), owner: None });
        }
    }

    pub fn push_a11y_owned(
        &mut self,
        parent: Option<accesskit::NodeId>,
        id: accesskit::NodeId,
        node: impl FnOnce() -> accesskit::Node,
        owner: O,
    ) {
        if self.declares_a11y {
            self.a11y_nodes.push(DeclaredA11yNode { parent, id, node: node(), owner: Some(owner) });
        }
    }

    pub fn request_a11y_focus(&mut self, priority: FocusPriority, id: accesskit::NodeId) {
        if self.declares_a11y && self.a11y_focus.is_none_or(|(cur, _)| priority >= cur) {
            self.a11y_focus = Some((priority, id));
        }
    }

    pub(crate) fn push_root_transform(&mut self, id: TransformId) {
        self.transforms.push(SubtreeTransform {
            id,
            parent: Some(TransformId::ROOT),
            translation: [0.0, 0.0],
            scale: [1.0, 1.0],
        });
    }

    pub fn set_root_transform(&mut self, id: TransformId) {
        self.root_transform = Some(id);
        self.push_root_transform(id);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_glass_surface(
        &mut self,
        rect: Rect,
        radii: Radii,
        shape: ShapeKind,
        tint: [f32; 4],
        border_color: [f32; 4],
        border_width: f32,
        elevated: bool,
        mode: GlassMode,
        include_in_backdrops: bool,
        tokens: &Tokens,
        tx: TransformId,
        effect: EffectId,
    ) {
        if include_in_backdrops {
            self.still_backdrops.push(StillBackdropRect { rect, radii });
        }
        self.list.push(DrawCmd::ShadowSdf {
            rect,
            radii,
            shape,
            color: if elevated { tokens.color.expanded_shadow.0 } else { tokens.color.shadow.0 },
            offset: [0.0, if elevated { tokens.elevation.expanded_offset } else { tokens.elevation.panel_offset }],
            blur_radius: if elevated { tokens.elevation.expanded_blur } else { tokens.elevation.panel_blur },
            transform: tx,
            clip: None,
            effect,
        });
        self.list.push(DrawCmd::GlassPanel {
            rect,
            radii,
            tint,
            border_color,
            border_width,
            mode,
            transform: tx,
            clip: None,
            effect,
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_sheet_surface(
        &mut self, rect: Rect, conn_rect: Option<Rect>, radii: Radii, mode: GlassMode,
        include_in_backdrops: bool, tokens: &Tokens, tx: TransformId, effect: EffectId,
    ) -> ClipId {
        self.push_sheet_surface_clipped(rect, conn_rect, radii, mode, include_in_backdrops, None, tokens, tx, effect)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_sheet_surface_clipped(
        &mut self, rect: Rect, conn_rect: Option<Rect>, radii: Radii, mode: GlassMode,
        include_in_backdrops: bool, parent_clip: Option<ClipId>, tokens: &Tokens, tx: TransformId, effect: EffectId,
    ) -> ClipId {
        let colors = &tokens.color;
        let mut outer_bounds = rect;
        if let Some(cr) = conn_rect {
            outer_bounds = outer_bounds.union(cr);
            self.list.push(DrawCmd::GlassPanel {
                rect: cr, radii: Radii::ZERO, tint: colors.surface.0, border_color: [0.0; 4],
                border_width: 0.0, mode, transform: tx, clip: parent_clip, effect,
            });
            if include_in_backdrops {
                self.still_backdrops.push(StillBackdropRect { rect: cr, radii: Radii::ZERO });
            }
        }
        if include_in_backdrops {
            self.still_backdrops.push(StillBackdropRect { rect, radii });
        }
        self.list.push(DrawCmd::ShadowSdf {
            rect,
            radii,
            shape: ShapeKind::Squircle,
            color: tokens.color.expanded_shadow.0,
            offset: [0.0, tokens.elevation.expanded_offset],
            blur_radius: tokens.elevation.expanded_blur,
            transform: tx,
            clip: parent_clip,
            effect,
        });
        self.list.push(DrawCmd::GlassPanel {
            rect,
            radii,
            tint: colors.surface.0,
            border_color: colors.border.0,
            border_width: tokens.border.standard,
            mode,
            transform: tx,
            clip: parent_clip,
            effect,
        });
        self.base_rect = outer_bounds;
        self.elevated = true;
        self.clips.push(ClipNode { parent: parent_clip, rect, radii, transform: tx })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_quad(
        &mut self,
        rect: Rect,
        radii: Radii,
        shape: ShapeKind,
        fill: [f32; 4],
        border_color: [f32; 4],
        border_width: f32,
        tx: TransformId,
        clip: Option<ClipId>,
        effect: EffectId,
    ) {
        self.list.push(DrawCmd::QuadSdf {
            rect,
            radii,
            shape,
            fill,
            border_color,
            border_width,
            transform: tx,
            clip,
            effect,
        });
    }

    pub fn push_icon(
        &mut self,
        rect: Rect,
        name: &'static str,
        tint: [f32; 4],
        tx: TransformId,
        clip: Option<ClipId>,
        effect: EffectId,
    ) {
        self.list.push(DrawCmd::Icon { rect, name, tint, transform: tx, clip, effect });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_text(
        &mut self,
        text: impl Into<Arc<str>>,
        rect: Rect,
        font_size: f32,
        color: [f32; 4],
        weight: f32,
        align: TextAlign,
        tx: TransformId,
        clip: Option<ClipId>,
        effect: EffectId,
    ) {
        self.list.push(DrawCmd::TextRun(
            TextRun::new(text, rect, font_size, color, tx, clip, effect)
                .with_weight(weight)
                .with_align(align)
                .with_max_lines(Some(1)),
        ));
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
        if current_len <= self.hit_owners.len() {
            return;
        }
        let entries: Vec<O> = self
            .hits
            .iter()
            .skip(self.hit_owners.len())
            .map(|(_, target)| owner(target))
            .collect();
        self.hit_owners.extend(entries);
    }

    pub(crate) fn finish_owned(mut self, revision: u64, default_owner: O) -> RetainedSubtree<T, O>
    where
        O: Clone + PartialEq,
    {
        self.stamp_owner(default_owner);
        let root_transform = self.root_transform;
        let base_rect = self.base_rect;
        let elevated = self.elevated;
        self.into_retained(revision, root_transform, base_rect, elevated)
    }

    pub fn finish(
        mut self,
        revision: u64,
        root_transform: Option<TransformId>,
        base_rect: Rect,
        elevated: bool,
        default_owner: impl Fn(&T) -> O,
    ) -> RetainedSubtree<T, O>
    where
        O: Clone + PartialEq,
    {
        self.stamp_hit_owners(default_owner);
        self.into_retained(revision, root_transform, base_rect, elevated)
    }

    fn into_retained(
        mut self,
        revision: u64,
        root_transform: Option<TransformId>,
        base_rect: Rect,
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
            revision,
            root_transform,
            commands: self.list.commands,
            clips: self.clips.nodes().to_vec(),
            scrolls: self.scrolls.nodes().to_vec(),
            transforms: self.transforms,
            hits: self.hits.drain_entries(),
            hit_owners: self.hit_owners,
            distinct_hit_owners,
            still_backdrops: self.still_backdrops,
            a11y_nodes: self.a11y_nodes,
            a11y_focus: self.a11y_focus,
            declares_a11y: self.declares_a11y,
            used_interaction: self.used_interaction,
            base_rect,
            content_damage_base: self.content_damage_base,
            elevated,
            dirty: false,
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliderTransformBinding {
    pub transform_id: TransformId,
    pub track: Rect,
    pub vertical: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TransformRegistry<K: Eq + Hash, S: Eq + Hash> {
    pub transforms: HashMap<K, TransformId>,
    pub scrolls: HashMap<ScrollAreaKey, ScrollBinding>,
    pub sliders: HashMap<S, SliderTransformBinding>,
}

impl<K: Eq + Hash, S: Eq + Hash> Default for TransformRegistry<K, S> {
    fn default() -> Self { Self { transforms: HashMap::new(), scrolls: HashMap::new(), sliders: HashMap::new() } }
}

impl<K: Eq + Hash, S: Eq + Hash> TransformRegistry<K, S> {
    pub fn clear(&mut self) {
        self.transforms.clear();
        self.scrolls.clear();
        self.sliders.clear();
    }
    pub fn insert_transform(&mut self, key: K, id: TransformId) { self.transforms.insert(key, id); }
    pub fn transform(&self, key: &K) -> Option<TransformId> { self.transforms.get(key).copied() }
    pub fn insert_scroll(&mut self, key: ScrollAreaKey, binding: ScrollBinding) { self.scrolls.insert(key, binding); }
    pub fn scroll(&self, key: ScrollAreaKey) -> Option<ScrollBinding> { self.scrolls.get(&key).copied() }
    pub fn scroll_transform(&self, key: ScrollAreaKey) -> Option<TransformId> { self.scrolls.get(&key).map(|b| b.transform_id) }
    pub fn insert_slider(&mut self, key: S, binding: SliderTransformBinding) { self.sliders.insert(key, binding); }
    pub fn slider(&self, key: &S) -> Option<SliderTransformBinding> { self.sliders.get(key).copied() }
    pub fn slider_transform(&self, key: &S) -> Option<TransformId> { self.sliders.get(key).map(|b| b.transform_id) }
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
    pub fn new(transforms: TransformTree, viewport: [f32; 2], scale: f32, outer_corner_radius: f32) -> Self {
        Self {
            transforms,
            clips: ClipTree::new(),
            effects: EffectTree::new(),
            scrolls: ScrollTree::new(),
            list: DisplayList::new(Size::new(viewport[0], viewport[1]), scale).with_corner_radius(outer_corner_radius),
            hits: OwnedHits::new(),
            still_backdrops: Vec::new(),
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
        mut self, viewport: [f32; 2], outer_corner_radius: f32, surface_hash: u64, force_full: bool,
        now_ns: u64, damage: &mut PodDamageTracker, motion: &CompositorMotionState,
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
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub fn has_declared_a11y(&self) -> bool {
        !self.a11y_nodes.is_empty()
    }

    pub(crate) fn declares_a11y(&self) -> bool {
        self.declares_a11y
    }

    pub(crate) fn distinct_hit_owners(&self) -> &[O] {
        &self.distinct_hit_owners
    }

    pub(crate) fn used_interaction(&self) -> bool {
        self.used_interaction
    }

    pub fn emit_declared_a11y(&self, translation: [f32; 2], tree: &mut TreeBuilder<O>)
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
            match (&entry.owner, entry.parent) {
                (Some(owner), parent) => tree.defer(owner.clone(), parent, entry.id, node),
                (None, Some(parent)) => {
                    tree.push_child(parent, entry.id, node);
                }
                (None, None) => {
                    tree.push_node(entry.id, node);
                }
            }
        }
        if let Some((prio, id)) = self.a11y_focus {
            tree.request_focus(prio, id);
        }
    }

    pub(crate) fn splice_into(
        &self,
        live_translation: [f32; 2],
        target: &mut SubtreeSpliceTarget<'_, T, O>,
        fallback_owner: impl FnMut(&T) -> O,
    ) -> SpliceOffsets
    where
        T: Clone,
        O: Clone,
    {
        for st in &self.transforms {
            let translation = if Some(st.id) == self.root_transform {
                live_translation
            } else {
                st.translation
            };
            target.transforms.set_node(st.id, st.parent, translation, st.scale);
        }

        let clip = target.clips.splice(&self.clips);
        let scroll = target.scrolls.splice(&self.scrolls);

        for cmd in &self.commands {
            target.list.push(rebase_draw_cmd_clip(cmd, clip));
        }

        target.hits.splice_entries(
            &self.hits,
            &self.hit_owners,
            live_translation,
            scroll,
            fallback_owner,
        );

        for bd in &self.still_backdrops {
            target.still_backdrops.push(StillBackdropRect {
                rect: bd.rect.translate(live_translation[0], live_translation[1]),
                radii: bd.radii,
            });
        }

        SpliceOffsets { clip, scroll }
    }
}

fn rebase_draw_cmd_clip(cmd: &DrawCmd, clip_offset: ClipOffset) -> DrawCmd {
    if clip_offset.is_zero() {
        return cmd.clone();
    }
    let shift = |clip: Option<ClipId>| clip.map(|c| clip_offset.rebase(c));
    let mut copy = cmd.clone();
    match &mut copy {
        DrawCmd::QuadSdf { clip, .. }
        | DrawCmd::ShadowSdf { clip, .. }
        | DrawCmd::GlassPanel { clip, .. }
        | DrawCmd::GlyphRun { clip, .. }
        | DrawCmd::Image { clip, .. }
        | DrawCmd::Icon { clip, .. }
        | DrawCmd::PunchHole { clip, .. } => {
            *clip = shift(*clip);
        }
        DrawCmd::Custom(draw) => {
            draw.clip = shift(draw.clip);
        }
        DrawCmd::TextRun(run) => {
            run.clip = shift(run.clip);
        }
    }
    copy
}
