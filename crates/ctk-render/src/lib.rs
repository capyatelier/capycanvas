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
    BackdropMask, BackdropMaskShape, CHROME_FORMAT, CHROME_USAGE, CanvasGpu, ChromeAcceptance,
    ChromeBackdrop, ChromeConfigure, ChromeDamage, ChromeFrame, ChromeOverlay, CommitConfigure,
    ComposedChrome, ElevatedChromeLayer, ElevatedLayerMasks, GlassClassification, GlassFallback,
    GlassPunch, MAX_ELEVATED_LAYERS, PresentChrome, RequestFeedback, chrome_coverage,
    chrome_coverage_range, classify_glass, classify_glass_into, glass_path_triangles,
};
pub use compositor::{CompositorDriver, LayerRenderOutput, PassTarget, UiRenderer, shape_param};
pub use icons::IconSet;
pub use pipeline_host::{CompiledPipeline, DevicePipelineCompiler, PendingPipeline, PipelineCompiler, PipelineHost};
pub use custom::{
    CustomDrawSpec, CustomPipelineSlot, CustomRenderInfo, CustomRenderNode, CustomStorageBuffer,
    PrewarmQueue, custom_cache_format,
};
pub use shaders::{SRGB_TO_BT2020, SRGB_TO_DISPLAY_P3, SurfaceColorSpace};
#[cfg(not(target_arch = "wasm32"))]
pub use shaders::validate_ui_shaders;
pub use text::{LetterFinder, TextShaper};

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
mod path_mask;
