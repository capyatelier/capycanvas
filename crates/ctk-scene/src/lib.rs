#![forbid(unsafe_code)]

pub mod damage;
pub mod display;
pub mod geometry;
pub mod property;

pub use damage::DamageTracker;
pub use display::{
    Color, CustomDraw, CustomNodeId, DisplayList, DrawCmd, GlassMode, HitRegion, HitRegionBuilder,
    HitTestRegions, SceneTransaction, ShapeKind, TextAlign, TextRun, f32_key,
};
pub use geometry::{Edges, PixelRect, Radii, Rect, Size, TextMeasurer};
pub use property::{
    ClipId, ClipNode, ClipOffset, ClipTree, EffectId, EffectTree, NodeId, OptimisticContact,
    ScrollId, ScrollNode, ScrollOffset, ScrollTree, SyncedScrollOffset, TransformId,
    TransformIdAllocator, TransformTree,
};

#[cfg(test)]
mod tests;
