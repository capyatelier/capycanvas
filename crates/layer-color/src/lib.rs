//! Portable color services. Hosts create transforms on their file/render workers
//! and reuse them for bounded strips. No display transform changes document data.
mod icc;
pub use icc::*;
pub mod photo;
pub mod screen;
pub const TRANSPARENCY_CHECKER_SRGB: [u8; 2] = [255, 204];
pub mod gamut;
mod hdr_arc;
pub mod okhsv;
mod ui_color;
pub use hdr_arc::HdrIntensityArc;
pub use okhsv::{ColorHueStop, okhsv_hue_parameters};
pub use ui_color::{GlassColor, HexColor, TRANSPARENCY_CHECKER_CELL};
mod photo_project;
pub use photo_project::{
    assume_source_profile, photo_layers_project, photo_project, reinterpret_photo_document,
};
mod resize;
pub use resize::{AreaPreview, RowResampler};
mod output_rows;
pub use output_rows::{build_local_tone_guide, encode_working_rows_with_guide, preview_encoded_rows, EncodedPreview, WorkingRowsOptions};

mod rasterize;
pub use rasterize::{rasterize_source,rasterize_source_async};
mod document;
pub use document::{DocumentColorChange, PreparedDocumentColor, prepare_document_color, prepare_document_color_async, validate_document_color, color_job_artwork, adopt_color_job_artwork};

mod document_info;
pub use document_info::{DocumentInfo, InspectedDocumentInfo, InspectedSourceInfo};

mod flatten;
pub use flatten::flattened_document;

mod clip;
pub use clip::{ClipRows, source_png, srgb_png_interpretation, write_clip_rows, SourceRows};

/// Validate a new interpretation without changing retained sample ownership.
pub fn repair_source_interpretation(
    mut interpretation: layer_core::color::source::SourceInterpretation,
    working: layer_core::color::RgbSpace,
    profile: layer_core::color::ColorProfile,
) -> Result<layer_core::color::source::SourceInterpretation, String> {
    interpretation.profile = profile;
    interpretation.profile_assumed = false;
    WorkingDecoder::new(&interpretation, working, Default::default())?;
    Ok(interpretation)
}

use layer_core::package::archive::ready;
