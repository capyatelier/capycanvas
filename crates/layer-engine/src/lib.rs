//! Portable drawing runtime shared by Layer platform clients.
//!
//! `layer-engine` owns platform-event ingress, deterministic brush evaluation,
//! document edits, and construction of one incremental render packet per
//! display callback. It contains no window-system or GPU implementation.

mod brush;
mod canvas;
mod edge_snap;
mod feedback;
mod ink_ledger;
mod input;
mod live_edit;
mod selection_stroke;
mod shape_snap;
mod stamp_journal;
mod symmetry;
mod vector_stroke;
#[cfg(test)]
mod test_support;
pub use edge_snap::{EdgeMap, EdgeTrace, corner_strip, snapped_corner};
pub use selection_stroke::SelectionStroke;
pub use shape_snap::{SnappedCandidate, SnappedShapeKind, SnappedShapeSet, snap_stroke};
pub use vector_stroke::{VectorStroke, Sample as VectorSample, polyline, PathSimplify, PolylineFit, correct_line};
#[cfg(feature = "prediction-bench")]
pub mod prediction_bench;
pub mod recording;

pub use brush::{DabGenerator, can_sharpen, can_taper, ordered_filter, shows_stroke_tail, supports_timed_emission, supports_tip_variation};
#[cfg(feature = "bench")]
pub use canvas::CommitRecord;
pub use canvas::{written_paint, CanvasEngine, ContactSettings, EngineError, EngineMetrics, LiquifyMember, LiquifyTarget, MAX_CONTACT_POINTS, POOLED_ABOVE_PX, ScenePreview, StrokeRefusal, WetCapture, WetCaptureError};
pub use feedback::{FeedbackConfigError, InstantFeedbackConfig};
pub use input::{
    InputConsumer, InputProducer, PenEvent, PenInput, PenPhase, PressureCurve, TiltCurve, SampleFlags, ToolKind,
    ViewTransform, input_queue,
};
pub use live_edit::{
    LIVE_PREVIEW_MAX_DABS, LiveBrushEdit, LiveContactMetadata, LiveEditDabJob, LiveEditDabOutput,
    LiveEditNotice, LiveEditStatus, LiveEditSubmitResult, MAX_ACCEPTED_SETTLES,
    MAX_EDITABLE_HOLDS, MAX_EDITABLE_POINTS, MAX_LIVE_EDIT_DABS, is_live_edit_eligible,
    live_edit_dabs_worker_job,
};
