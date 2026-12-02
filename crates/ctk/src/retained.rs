use std::sync::Arc;

use ctk_scene::{
    ClipId, ClipNode, ClipTree, DisplayList, DrawCmd, EffectId, GlassMode, Radii, Rect, ScrollId,
    ScrollNode, ScrollTree, ShapeKind, Size, TextAlign, TextRun, TransformId, TransformTree,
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

pub fn write_transform_node(
    tree: &mut TransformTree,
    id: TransformId,
    parent: Option<TransformId>,
    translation: [f32; 2],
    scale: [f32; 2],
) {
    while tree.len() <= id.0 as usize {
        tree.push(None, [0.0, 0.0], [1.0, 1.0]);
    }
    if let Some(node) = tree.get_mut(id) {
        node.parent = parent;
        node.translation = translation;
        node.scale = scale;
    }
}

pub fn rect_bits(r: Rect) -> [u32; 4] {
    [r.x.to_bits(), r.y.to_bits(), r.width.to_bits(), r.height.to_bits()]
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SpliceOffsets {
    pub clip_base: u32,
    pub scroll_base: u32,
}

#[derive(Clone, Debug)]
pub struct RetainedSubtree<T, O, E = ()> {
    pub revision: u64,
    pub root_transform: Option<TransformId>,
    pub commands: Vec<DrawCmd>,
    pub clips: Vec<ClipNode>,
    pub scrolls: Vec<ScrollNode>,
    pub transforms: Vec<SubtreeTransform>,
    pub hits: Vec<HitEntry<T>>,
    pub hit_owners: Vec<O>,
    pub still_backdrops: Vec<StillBackdropRect>,
    pub base_rect: Rect,
    pub content_damage_base: Vec<Rect>,
    pub elevated: bool,
    pub dirty: bool,
    pub extra: E,
}

impl<T, O, E: Default> Default for RetainedSubtree<T, O, E> {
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
            extra: E::default(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct SubtreeCache<K, T, O, E = ()> {
    key: Option<K>,
    pub subtree: RetainedSubtree<T, O, E>,
}

impl<K, T, O, E: Default> Default for SubtreeCache<K, T, O, E> {
    fn default() -> Self {
        Self {
            key: None,
            subtree: RetainedSubtree::default(),
        }
    }
}

impl<K: PartialEq, T, O, E> SubtreeCache<K, T, O, E> {
    pub fn ensure_built(
        &mut self,
        key: K,
        force: bool,
        build: impl FnOnce(u64) -> RetainedSubtree<T, O, E>,
    ) -> &RetainedSubtree<T, O, E> {
        if self.subtree.dirty || force || self.key.as_ref() != Some(&key) {
            let next_rev = self.subtree.revision.wrapping_add(1);
            self.subtree = build(next_rev);
            self.key = Some(key);
        }
        &self.subtree
    }
}

pub struct SubtreeBuilder<T, O, E = ()> {
    pub list: DisplayList,
    pub clips: ClipTree,
    pub scrolls: ScrollTree,
    pub hits: HitRegistry<T>,
    pub hit_owners: Vec<O>,
    pub transforms: Vec<SubtreeTransform>,
    pub still_backdrops: Vec<StillBackdropRect>,
    pub content_damage_base: Vec<Rect>,
    pub extra: E,
}

impl<T, O, E: Default> SubtreeBuilder<T, O, E> {
    pub fn new(viewport: [f32; 2], scale: f32) -> Self {
        Self {
            list: DisplayList::new(Size::new(viewport[0], viewport[1]), scale),
            clips: ClipTree::new(),
            scrolls: ScrollTree::new(),
            hits: HitRegistry::new(),
            hit_owners: Vec::new(),
            transforms: Vec::new(),
            still_backdrops: Vec::new(),
            content_damage_base: Vec::new(),
            extra: E::default(),
        }
    }
}

impl<T, O, E> SubtreeBuilder<T, O, E> {
    pub fn push_root_transform(&mut self, id: TransformId) {
        self.transforms.push(SubtreeTransform {
            id,
            parent: Some(TransformId(0)),
            translation: [0.0, 0.0],
            scale: [1.0, 1.0],
        });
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

    pub fn finish(
        mut self,
        revision: u64,
        root_transform: Option<TransformId>,
        base_rect: Rect,
        elevated: bool,
        default_owner: impl Fn(&T) -> O,
    ) -> RetainedSubtree<T, O, E> {
        self.stamp_hit_owners(default_owner);
        let mut clips = Vec::with_capacity(self.clips.len());
        for i in 0..self.clips.len() {
            if let Some(&node) = self.clips.get(ClipId(i as u32)) {
                clips.push(node);
            }
        }
        let mut scrolls = Vec::with_capacity(self.scrolls.len());
        for i in 0..self.scrolls.len() {
            if let Some(&node) = self.scrolls.get(ScrollId(i as u32)) {
                scrolls.push(node);
            }
        }
        RetainedSubtree {
            revision,
            root_transform,
            commands: self.list.commands,
            clips,
            scrolls,
            transforms: self.transforms,
            hits: self.hits.drain_entries(),
            hit_owners: self.hit_owners,
            still_backdrops: self.still_backdrops,
            base_rect,
            content_damage_base: self.content_damage_base,
            elevated,
            dirty: false,
            extra: self.extra,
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

impl<T, O, E> RetainedSubtree<T, O, E> {
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub fn splice_into(
        &self,
        live_translation: [f32; 2],
        target: &mut SubtreeSpliceTarget<'_, T, O>,
        rebase_target: impl FnMut(&T, f32, f32, u32) -> T,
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
            write_transform_node(target.transforms, st.id, st.parent, translation, st.scale);
        }

        let clip_base = target.clips.len() as u32;
        for clip in &self.clips {
            target.clips.push(ClipNode {
                parent: clip.parent.map(|p| ClipId(p.0 + clip_base)),
                rect: clip.rect,
                radii: clip.radii,
                transform: clip.transform,
            });
        }

        let scroll_base = target.scrolls.len() as u32;
        for scroll in &self.scrolls {
            target.scrolls.push(*scroll);
        }

        for cmd in &self.commands {
            target.list.push(rebase_draw_cmd_clip(cmd, clip_base));
        }

        target.hits.splice_entries(
            &self.hits,
            &self.hit_owners,
            live_translation,
            scroll_base,
            rebase_target,
            fallback_owner,
        );

        for bd in &self.still_backdrops {
            target.still_backdrops.push(StillBackdropRect {
                rect: bd.rect.translate(live_translation[0], live_translation[1]),
                radii: bd.radii,
            });
        }

        SpliceOffsets {
            clip_base,
            scroll_base,
        }
    }
}

fn rebase_draw_cmd_clip(cmd: &DrawCmd, clip_base: u32) -> DrawCmd {
    if clip_base == 0 {
        return cmd.clone();
    }
    let shift = |clip: Option<ClipId>| clip.map(|c| ClipId(c.0 + clip_base));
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
