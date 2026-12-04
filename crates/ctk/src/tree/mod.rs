pub mod invalidation;

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::num::NonZeroU64;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ctk_scene::{
    ClipId, ClipNode, ClipTree, Color, DisplayList, DrawCmd, EffectId, GlassMode, Radii, Rect,
    ShapeKind, TextAlign, TextRun, TransformId, TransformIdAllocator, TransformTree,
};

use crate::interaction::Interaction;

pub use invalidation::{DepGenerations, DepMask, KeyedGenerations, PodDamageTracker, hash_key};

const DYNAMIC_WIDGET_ID_BASE: u64 = 1u64 << 48;
const KEYED_WIDGET_ID_BIT: u64 = 1u64 << 63;

static NEXT_WIDGET_ID: AtomicU64 = AtomicU64::new(DYNAMIC_WIDGET_ID_BASE);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WidgetId(NonZeroU64);

impl WidgetId {
    pub fn next() -> Self {
        Self(
            NonZeroU64::new(NEXT_WIDGET_ID.fetch_add(1, Ordering::Relaxed))
                .expect("widget id overflow"),
        )
    }

    pub fn keyed(parent: Self, key: impl Hash) -> Self {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        parent.0.get().hash(&mut h);
        key.hash(&mut h);
        let raw = (h.finish() | KEYED_WIDGET_ID_BIT).max(1);
        Self(NonZeroU64::new(raw).expect("non-zero keyed id"))
    }

    pub const fn from_raw(raw: NonZeroU64) -> Self {
        Self(raw)
    }

    pub const fn to_accesskit(self) -> accesskit::NodeId {
        accesskit::NodeId(self.0.get())
    }
}

#[derive(Clone, Debug)]
struct TransformPoolInner<K> {
    ids: HashMap<K, TransformId>,
    allocator: TransformIdAllocator,
}

#[derive(Clone, Debug)]
pub struct StableTransformPool<K = WidgetId> {
    inner: RefCell<TransformPoolInner<K>>,
}

impl<K: Eq + Hash> Default for StableTransformPool<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Eq + Hash> StableTransformPool<K> {
    pub fn new() -> Self {
        Self {
            inner: RefCell::new(TransformPoolInner {
                ids: HashMap::new(),
                allocator: TransformIdAllocator::new(),
            }),
        }
    }

    pub fn id_for(&self, key: K) -> TransformId {
        let mut inner = self.inner.borrow_mut();
        let TransformPoolInner { ids, allocator } = &mut *inner;
        *ids.entry(key).or_insert_with(|| allocator.alloc())
    }

    pub fn lookup(&self, key: &K) -> Option<TransformId> {
        self.inner.borrow().ids.get(key).copied()
    }

    pub fn slot_count(&self) -> usize {
        self.inner.borrow().allocator.slot_count()
    }

    pub fn seed_tree(&self, target: &mut TransformTree) {
        self.inner.borrow().allocator.seed_tree(target);
    }

    pub fn build_tree(&self) -> TransformTree {
        let mut tree = TransformTree::new();
        self.seed_tree(&mut tree);
        tree
    }
}

pub struct PaintCtx<'a> {
    pub origin: [f32; 2],
    pub interaction: Interaction,
    pub transform: TransformId,
    pub clip: Option<ClipId>,
    pub effect: EffectId,
    pub list: &'a mut DisplayList,
    pub clips: &'a mut ClipTree,
}

impl<'a> PaintCtx<'a> {
    pub fn world_rect(&self, local: Rect) -> Rect {
        local.translate(self.origin[0], self.origin[1])
    }

    pub fn with_clip<R>(
        &mut self,
        local_rect: Rect,
        radii: Radii,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let prev = self.clip;
        let clip_id = self.clips.push(ClipNode {
            parent: prev,
            rect: self.world_rect(local_rect),
            radii,
            transform: self.transform,
        });
        self.clip = Some(clip_id);
        let res = f(self);
        self.clip = prev;
        res
    }

    pub fn with_transform<R>(&mut self, transform: TransformId, f: impl FnOnce(&mut Self) -> R) -> R {
        let prev = self.transform;
        self.transform = transform;
        let res = f(self);
        self.transform = prev;
        res
    }

    pub fn declare<'p>(&'p mut self, rect: Rect) -> Element<'p, 'a> {
        Element {
            ctx: self,
            rect,
            shape: ShapeKind::Squircle,
            radii: Radii::ZERO,
            fill: None,
            border: None,
            shadow: None,
            glass: None,
            image: None,
            text: None,
            max_lines: None,
            icon: None,
        }
    }
}

pub struct Element<'p, 'a> {
    ctx: &'p mut PaintCtx<'a>,
    rect: Rect,
    shape: ShapeKind,
    radii: Radii,
    fill: Option<Color>,
    border: Option<(Color, f32)>,
    shadow: Option<(Color, [f32; 2], f32)>,
    glass: Option<(Color, GlassMode)>,
    image: Option<(u64, [f32; 4], Color)>,
    text: Option<(Arc<str>, f32, f32, Color, TextAlign)>,
    max_lines: Option<u32>,
    icon: Option<(&'static str, Color, Option<f32>)>,
}

impl Element<'_, '_> {
    pub fn shape(mut self, shape: ShapeKind) -> Self {
        self.shape = shape;
        self
    }

    pub fn radii(mut self, radii: Radii) -> Self {
        self.radii = radii;
        self
    }

    pub fn fill(mut self, color: Color) -> Self {
        self.fill = Some(color);
        self
    }

    pub fn border(mut self, color: Color, width: f32) -> Self {
        self.border = Some((color, width));
        self
    }

    pub fn shadow(mut self, color: Color, offset: [f32; 2], blur_radius: f32) -> Self {
        self.shadow = Some((color, offset, blur_radius));
        self
    }

    pub fn glass(mut self, tint: Color, mode: GlassMode) -> Self {
        self.glass = Some((tint, mode));
        self
    }

    pub fn image(mut self, texture_id: u64, uv: [f32; 4], tint: Color) -> Self {
        self.image = Some((texture_id, uv, tint));
        self
    }

    pub fn icon(mut self, name: &'static str, tint: Color, size: Option<f32>) -> Self {
        self.icon = Some((name, tint, size));
        self
    }

    pub fn max_lines(mut self, max_lines: Option<u32>) -> Self {
        self.max_lines = max_lines;
        self
    }

    pub fn text(
        mut self,
        text: impl Into<Arc<str>>,
        size: f32,
        weight: f32,
        color: Color,
        align: TextAlign,
    ) -> Self {
        self.text = Some((text.into(), size, weight, color, align));
        self
    }

    pub fn finish(self) {
        let world = self.ctx.world_rect(self.rect);
        let (tx, clip, effect) = (self.ctx.transform, self.ctx.clip, self.ctx.effect);
        let (border_color, border_width) = self.border.map_or(([0.0; 4], 0.0), |(c, w)| (c.0, w));

        if let Some((color, offset, blur_radius)) = self.shadow {
            self.ctx.list.push(DrawCmd::ShadowSdf {
                rect: world,
                radii: self.radii,
                shape: self.shape,
                color: color.0,
                offset,
                blur_radius,
                transform: tx,
                clip,
                effect,
            });
        }
        if let Some((tint, mode)) = self.glass {
            self.ctx.list.push(DrawCmd::GlassPanel {
                rect: world,
                radii: self.radii,
                tint: tint.0,
                border_color,
                border_width,
                mode,
                transform: tx,
                clip,
                effect,
            });
        } else if self.fill.is_some() || self.border.is_some() {
            self.ctx.list.push(DrawCmd::QuadSdf {
                rect: world,
                radii: self.radii,
                shape: self.shape,
                fill: self.fill.map_or([0.0; 4], |c| c.0),
                border_color,
                border_width,
                transform: tx,
                clip,
                effect,
            });
        }
        if let Some((texture_id, uv, tint)) = self.image {
            self.ctx.list.push(DrawCmd::Image {
                rect: world,
                uv,
                texture_id,
                tint: tint.0,
                radii: self.radii,
                transform: tx,
                clip,
                effect,
            });
        }
        if let Some((name, tint, sz)) = self.icon {
            let rect = match sz {
                Some(s) => Rect::new(
                    world.x + (world.width - s) * 0.5,
                    world.y + (world.height - s) * 0.5,
                    s,
                    s,
                ),
                None => world,
            };
            self.ctx.list.push(DrawCmd::Icon {
                rect,
                name,
                tint: tint.0,
                transform: tx,
                clip,
                effect,
            });
        }
        if let Some((text, font_size, font_weight, text_color, text_align)) = self.text {
            let run = TextRun::new(text, world, font_size, text_color.0, tx, clip, effect)
                .with_weight(font_weight)
                .with_align(text_align)
                .with_max_lines(self.max_lines);
            self.ctx.list.push(DrawCmd::TextRun(run));
        }
    }
}

pub trait Widget {
    fn paint(&mut self, ctx: &mut PaintCtx<'_>);
}

pub fn paint_widget(
    widget: &mut dyn Widget,
    interaction: Interaction,
    list: &mut DisplayList,
    clips: &mut ClipTree,
    transform: TransformId,
    clip: Option<ClipId>,
    effect: EffectId,
) {
    let mut ctx = PaintCtx {
        origin: [0.0, 0.0],
        interaction,
        transform,
        clip,
        effect,
        list,
        clips,
    };
    widget.paint(&mut ctx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk_scene::Size;

    struct DemoButton(&'static str);

    impl Widget for DemoButton {
        fn paint(&mut self, ctx: &mut PaintCtx<'_>) {
            ctx.declare(Rect::new(4.0, 6.0, 80.0, 28.0))
                .radii(Radii::uniform(6.0))
                .fill(Color([0.2, 0.4, 0.8, 1.0]))
                .text(self.0, 12.0, 500.0, Color([1.0, 1.0, 1.0, 1.0]), TextAlign::Center)
                .finish();
        }
    }

    #[test]
    fn paint_widget_emits_element_and_stable_transform_pool_reuses_ids() {
        let pool = StableTransformPool::new();
        let w = WidgetId::next();
        let tx = pool.id_for(w);
        assert_eq!(pool.id_for(w), tx);
        assert_eq!(pool.lookup(&w), Some(tx));

        let mut transforms = pool.build_tree();
        transforms.set_translation(tx, [10.0, 20.0]);
        transforms.resolve();
        assert_eq!(transforms.world_offset(tx), [10.0, 20.0]);

        let mut list = DisplayList::new(Size::new(200.0, 100.0), 1.0);
        let mut clips = ClipTree::new();
        paint_widget(&mut DemoButton("Apply"), Interaction::NONE, &mut list, &mut clips, tx, None, EffectId::ROOT);
        assert_eq!(list.commands.len(), 2);
    }
}
