pub const RASTER_TILE_SIZE: u32 = 256;
pub(crate) const SELECTION_CHUNK_BYTES: usize = 65536;

mod backing;
pub(crate) mod lease;
pub use lease::PackageLease;
pub use lease::normalize_filtered_tile;
pub(crate) mod json;
mod legacy_color_mode;
pub use backing::{ByteRange, ByteSource, ImmutableBacking, RangeState, MAX_RANGE_BYTES};
pub use json::{admit_json, parse_json, references, remap_references};

#[cfg(test)]
mod tests;

pub mod archive;

pub mod transport;

pub mod manifest;
pub mod registry;
pub mod values;
pub mod effect_records;
mod trusted_programs;
pub use trusted_programs::{HashWriter, TrustedPrograms};
pub mod selection_records;
pub mod vector_records;
pub(crate) mod text_wire;
pub(crate) mod text_story;
pub(crate) mod text_frame;
pub mod text_result;
#[cfg(test)]
mod text_tests;
#[cfg(test)]
mod text_outcome_table_tests;
#[cfg(test)]
mod text_suite_tests;
#[cfg(test)]
mod text_review_tests;
#[cfg(test)]
mod vector_tests;
pub mod resources;
pub mod preview;
pub mod artwork_records;
pub mod codec;

pub mod transfer;

pub mod session;
pub mod store_io;
pub mod storage_budget;
#[cfg(not(target_arch = "wasm32"))]
pub mod spool;

pub mod session_store;
