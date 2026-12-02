use std::sync::Arc;

use ctk_scene::{
    ClipId, ClipNode, ClipOffset, ClipTree, DisplayList, DrawCmd, EffectId, GlassMode, Radii, Rect,
    ScrollNode, ScrollOffset, ScrollTree, ShapeKind, Size, TextAlign, TextRun, TransformId,
    TransformTree,
};

use crate::glass::StillBackdropRect;
use crate::hit::{HitEntry, HitRegistry, OwnedHits};
use crate::palette::ResolvedColors;
use crate::theme::ThemeMetrics;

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
    still_backdrops: Vec<StillBackdropRect>,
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
            still_backdrops: Vec::new(),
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
    pub(crate) subtree: RetainedSubtree<T, O>,
}

impl<K, T, O> Default for SubtreeCache<K, T, O> {
    fn default() -> Self {
        Self {
            key: None,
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
    pub transforms: Vec<SubtreeTransform>,
    pub still_backdrops: Vec<StillBackdropRect>,
    pub content_damage_base: Vec<Rect>,
    root_transform: Option<TransformId>,
    pub base_rect: Rect,
    pub elevated: bool,
}

impl<T, O> SubtreeBuilder<T, O> {
    pub(crate) fn new(viewport: [f32; 2], scale: f32) -> Self {
        Self {
            list: DisplayList::new(Size::new(viewport[0], viewport[1]), scale),
            clips: ClipTree::new(),
            scrolls: ScrollTree::new(),
            hits: HitRegistry::new(),
            hit_owners: Vec::new(),
            transforms: Vec::new(),
            still_backdrops: Vec::new(),
            content_damage_base: Vec::new(),
            root_transform: None,
            base_rect: Rect::ZERO,
            elevated: false,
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
        colors: &ResolvedColors,
        theme: &ThemeMetrics,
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
            color: if elevated { colors.expanded_shadow } else { colors.shadow },
            offset: [0.0, if elevated { theme.expanded_shadow_offset } else { theme.panel_shadow_offset }],
            blur_radius: if elevated { theme.expanded_shadow_blur } else { theme.panel_shadow_blur },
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
        O: Clone,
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
    ) -> RetainedSubtree<T, O> {
        self.stamp_hit_owners(default_owner);
        self.into_retained(revision, root_transform, base_rect, elevated)
    }

    fn into_retained(
        mut self,
        revision: u64,
        root_transform: Option<TransformId>,
        base_rect: Rect,
        elevated: bool,
    ) -> RetainedSubtree<T, O> {
        RetainedSubtree {
            revision,
            root_transform,
            commands: self.list.commands,
            clips: self.clips.nodes().to_vec(),
            scrolls: self.scrolls.nodes().to_vec(),
            transforms: self.transforms,
            hits: self.hits.drain_entries(),
            hit_owners: self.hit_owners,
            still_backdrops: self.still_backdrops,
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

impl<T, O> RetainedSubtree<T, O> {
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub(crate) fn splice_into(
        &self,
        live_translation: [f32; 2],
        target: &mut SubtreeSpliceTarget<'_, T, O>,
        rebase_target: impl FnMut(&T, f32, f32, ScrollOffset) -> T,
        fallback_owner: impl FnMut(&T) -> O,
    ) -> SpliceOffsets
    where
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
            rebase_target,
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
