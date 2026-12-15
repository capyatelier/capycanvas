pub mod compositor;
mod composed;
pub mod custom;
pub mod icons;
pub mod layer_cache;
mod pipeline_host;
mod presentation;
pub mod shaders;
pub use presentation::{ChromeOutput, ChromeWorkingSpace, OutputPrimaries, OutputTransfer, SurfaceComposition, rotate_to_buffer};
pub mod text;

pub use composed::{
    BackdropMask, BackdropMaskShape, CHROME_FORMAT, CHROME_USAGE, CanvasGpu, ChromeBackdrop,
    ChromeConfigure, ChromeFrame, ChromeOverlay, CommitConfigure, ComposedChrome, GlassClassification,
    GlassFallback, GlassPunch, PresentChrome, RequestFeedback, chrome_coverage, classify_glass,
    classify_glass_into, glass_damage, glass_path_triangles,
};
pub use compositor::{BackdropBinding, BackdropSampleSpace, CompositorDriver, PassTarget, UiRenderer, backdrop_covers};
pub use icons::IconSet;
pub use pipeline_host::{CompiledPipeline, DevicePipelineCompiler, PendingPipeline, PipelineCompiler, PipelineHost};
pub use custom::{
    CustomDrawSpec, CustomPipelineSlot, CustomRenderInfo, CustomRenderNode, CustomStorageBuffer,
    PrewarmQueue, custom_cache_format,
};
pub use shaders::{SRGB_TO_BT2020, SRGB_TO_DISPLAY_P3, SurfaceColorSpace};
pub use text::TextShaper;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
mod path_mask;
