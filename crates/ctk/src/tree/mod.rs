pub mod invalidation;

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicU64, Ordering};

use ctk_scene::{TransformId, TransformIdAllocator, TransformTree};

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paint::PaintCtx;
    use crate::retained::SubtreeBuilder;
    use crate::style::TypeStyle;
    use ctk_scene::{Color, Radii, Rect, TextAlign};

    #[test]
    fn paint_ctx_emits_element_and_stable_transform_pool_reuses_ids() {
        let pool = StableTransformPool::new();
        let w = WidgetId::next();
        let tx = pool.id_for(w);
        assert_eq!(pool.id_for(w), tx);
        assert_eq!(pool.lookup(&w), Some(tx));

        let mut transforms = pool.build_tree();
        transforms.set_translation(tx, [10.0, 20.0]);
        transforms.resolve();
        assert_eq!(transforms.world_offset(tx), [10.0, 20.0]);

        let mut builder: SubtreeBuilder<(), ()> =
            SubtreeBuilder::new([200.0, 100.0], 1.0, false, crate::InteractionSnapshot::empty());
        let mut ctx = PaintCtx::from_builder(&mut builder);
        ctx.with_transform(tx, |ctx| {
            ctx.declare(Rect::new(4.0, 6.0, 80.0, 28.0))
                .radii(Radii::uniform(6.0))
                .fill(Color([0.2, 0.4, 0.8, 1.0]))
                .text("Apply", TypeStyle { size: 12.0, line_height: 16.0, weight: 500.0 }, Color::WHITE, TextAlign::Center)
                .finish();
        });
        assert_eq!(builder.list.commands.len(), 2);
    }
}
