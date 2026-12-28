#![forbid(unsafe_code)]

pub mod cursor;
pub mod damage;
pub mod display;
pub mod extract;
pub mod geometry;
pub mod property;

pub use cursor::CursorIcon;
pub use display_geometry::{CornerCurve, DrawableTarget, PointHitTest, SharedHitTest, physical_to_buffer_extent};
pub use damage::DamageTracker;
pub use display::{
    BackgroundClip, Color, ContrastSide, ContrastStep, CustomDraw, CustomNodeId, CustomParamData, CustomParams, DEFAULT_BACKDROP_BLUR_LEVELS,
    DEFAULT_BACKDROP_BLUR_OFFSET, DisplayList, DrawCmd, FillQuad,
    FillStyle, GlassContrast, GlassMode, GradientStop, GradientStops, HitArc, HitMask, HitPointerFilter, HitRegion, HitRegionBuilder, HitTestRegions, NonmodalTransient, PopupOutline, PopupPointer, PresentedContentDismissal, PresentedEdgeCandidate, PresentedMenu, PresentedMenuPane,
    IconId, MAX_CUSTOM_PARAM_BYTES, RetainedLayer, MAX_GRADIENT_STOPS, ParamReader, ParamWriter, PolylineVertex,
    GlassStill, SceneTransaction, ShadowCutout, ShapeKind, StepDirection, StepMode, StrokeAlign, TextAlign, TextBaseline, TextRun, TextTruncate,
    TransformClipBand, WHITE_TEXTURE, WindowPart, apply_transform_bands, f32_key, rect_contains_shape, unapply_transform_bands,
};
pub use extract::SceneExtract;
pub use geometry::{
    Edges, FontFamilyKind, PixelRect, Radii, Rect, Rotation, Size, TextMeasureCache, TextMeasureRequest,
    TextMeasurer, TextStyle, TextWrap, fnv1a_bytes,
};
pub use property::{
    ClipId, ClipIdAllocator, ClipNode, ClipOffset, ClipTree, EffectId, EffectOffset, EffectTree, NodeId,
    OptimisticContact, PRESS_TRANSFORM_SLOTS, ScrollId, ScrollNode, ScrollOffset, ScrollTree, SyncedScrollOffset,
    TransformId, TransformIdAllocator, TransformTree,
};

#[cfg(test)]
mod tests;
