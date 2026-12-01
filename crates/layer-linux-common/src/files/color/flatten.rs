//! Share the portable full-composition copy writer with the other native hosts.
use layer_core::{Document, color::{ConversionOptions, DocumentColor}};
use layer_render_wgpu::snapshot::{CaptureControl, SnapshotGpu};

pub fn prepare(
    gpu: SnapshotGpu,
    project: Document,
    color: DocumentColor,
    options: ConversionOptions,
    context: layer_core::authored::EvaluationContext,
    control: CaptureControl,
) -> Result<layer_color::PreparedDocumentColor, String> {
    gpu.capture(layer_host::tasks::capture_document_at(&project, context), control)
        .map_err(|e| e.to_string())?
        .flattened_document(
            color,
            options,
            layer_color::photo::PhotoMemoryBudget::conversion_encode_limit(),
        )
}
