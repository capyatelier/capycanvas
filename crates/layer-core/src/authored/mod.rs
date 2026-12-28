mod identity;
mod resource;
mod store;
mod topology;
pub use identity::PortableId;
pub use resource::{EncodedBytes, Resource, ResourceEncoding};
pub(crate) use resource::{EncodedIntegrity, IntegrityCache};
pub use store::{Handle, RecordChange, Store};
pub use topology::{Content, GraphError, GraphLimits, GraphShape, Shape, Support};

#[cfg(test)]
mod tests;

mod artwork;
pub use artwork::*;
mod import_report;
pub use import_report::{
    ImportDocumentExtras, ImportNoteRecord, ImportReportGroup, ImportReportItem, ImportReportKind,
    ImportReportRecord, ImportReportSummary, ImportStyleKind, ImportSubstitutedBlend,
    ImportTextSetting, MAX_REPORT_ITEM_LIST, bound_report_string,
};
pub(crate) use import_report::{
    decode_import_note_items, decode_import_report_data, encode_import_note_data,
    encode_import_report_data,
};
mod extensions;
pub use extensions::{Extensions, OpaqueResource};
mod scene;
pub use scene::{EffectBaseline, SceneIndex, SceneScope, SceneSnapshot, SceneView};

mod occurrence_edits;
pub use occurrence_edits::{OccurrenceDropPlan, OccurrenceDropPosition};

pub mod text;
pub mod text_edits;
pub mod text_reading;
#[cfg(test)]
mod text_tree_tests;
pub mod vector;
mod objects;
mod object_edits;
pub use object_edits::{placed_bounds};
pub use objects::{Image, Affine64, Affine64Error, ImageInterpolation, ImageObject, PreservedVector, PaintBase, PaintBasePolicy, MAX_NAME_BYTES, MAX_NAME_CHARS, bounded_name};
