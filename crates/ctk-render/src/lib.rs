pub mod compositor;
pub mod custom;
pub mod icons;
pub mod layer_cache;
mod presentation;
pub mod shaders;
pub use presentation::{ChromeOutput, ChromeWorkingSpace, OutputPrimaries, OutputTransfer, SurfaceComposition, rotate_to_buffer};
pub mod text;

pub use compositor::{BackdropBinding, BackdropSampleSpace, CompositorDriver, PassTarget, UiRenderer};
pub use icons::IconSet;
pub use custom::{
    CustomDrawSpec, CustomPipelineSlot, CustomRenderInfo, CustomRenderNode, CustomStorageBuffer,
    PrewarmQueue, custom_cache_format,
};
pub use shaders::{SRGB_TO_BT2020, SRGB_TO_DISPLAY_P3, SurfaceColorSpace};
pub use text::TextShaper;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
mod path_mask;
