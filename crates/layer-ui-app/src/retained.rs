use ctk::LocalHit;
use crate::hit::ComponentKey;

pub type RetainedSubtree = ctk::RetainedSubtree<LocalHit, ComponentKey>;
pub type SubtreeBuilder = ctk::SubtreeBuilder<LocalHit, ComponentKey>;
pub type CapyPaintCtx<'a> = ctk::PaintCtx<'a, LocalHit, ComponentKey>;
