pub mod compositor;
pub mod custom;
pub mod icons;
pub mod layer_cache;
pub mod shaders;
pub mod text;

pub use compositor::{BackdropBinding, CompositorDriver, FrameProfile, UiRenderer};
pub use custom::{
    CustomDrawSpec, CustomPipelineSlot, CustomRenderInfo, CustomRenderNode, CustomStorageBuffer,
    PrewarmHandle, PrewarmQueue, create_custom_pipeline, custom_cache_format,
};
pub use icons::{ICON_ATLAS_SIZE, IconAtlas, IconEntry};
pub use layer_cache::{LAYER_BUCKET_PX, LayerCache, LayerHandle, bucket_size};
pub use shaders::{PipelineKind, SRGB_TO_BT2020, SRGB_TO_DISPLAY_P3, SurfaceColorSpace};
pub use text::{CachedGlyph, GLYPH_ATLAS_SIZE, GlyphAtlas, ShapedGlyph, ShapedText};

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
