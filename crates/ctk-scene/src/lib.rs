#![forbid(unsafe_code)]

pub mod damage;
pub mod display;
pub mod geometry;
pub mod property;
pub mod tree;

pub use damage::{DamageTracker, MAX_DAMAGE_HISTORY};
pub use display::{
    Color, CustomDraw, CustomNodeId, DisplayList, DrawCmd, GlassMode, HitRegion, HitTestRegions,
    PositionedGlyph, SceneTransaction, ShapeKind, TextAlign, TextRun, f32_key, text_hash,
};
pub use geometry::{Constraints, Edges, PixelRect, Point, Radii, Rect, Size};
pub use property::{
    ClipId, ClipNode, ClipTree, EffectId, EffectNode, EffectTree, OptimisticContact, ScrollId,
    ScrollNode, ScrollTree, SyncedScrollOffset, TransformId, TransformNode, TransformTree,
};
pub use tree::{LayoutCtx, NodeId, PaintCtx, SceneTree, Widget};

#[cfg(test)]
mod tests;
