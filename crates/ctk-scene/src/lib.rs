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
    FillStyle, GlassContrast, GlassMode, GradientStop, GradientStops, HitArc, HitMask, HitPointerFilter, HitPointerKind, HitPriority, HitRegion, HitRegionBuilder, HitTestRegions, HitWinner, PathMask, PathSegment, PopupOutline, PopupPointer, PresentedEdgeCandidate, PresentedMenu, PresentedMenuPane,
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
    ClipId, ClipIdAllocator, ClipNode, ClipOffset, ClipShape, ClipTree, EffectId, EffectOffset, EffectTree, NodeId,
    OptimisticContact, PRESS_TRANSFORM_SLOTS, ScrollId, ScrollNode, ScrollOffset, ScrollTree, SyncedScrollOffset,
    TransformId, TransformIdAllocator, TransformTree,
};
pub use contact_gestures::surfaces;
pub use contact_gestures::{
    CanvasSurfacePlan, DismissPhase, PopupDecision, PopupPressState, SteerKey, SteerKeys, SteerTarget, SurfaceDecision,
    SurfaceEntry, SurfaceId, SurfaceOwner, SurfacePreset, SurfacePress, SurfacePressTarget, decide_ordinary_surfaces,
    decide_popups, decide_surfaces, merge_surface_ids, resolve_close_ids,
};

#[cfg(test)]
mod tests;
