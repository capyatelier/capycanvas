use layer_core::ArtworkCapture;
use layer_render_wgpu::snapshot::{CaptureControl, SnapshotGpu};
use layer_ui::{ColorFeatureError, ExportDialogPreview, ExportRecipe};

pub type Pixels = ([u32; 2], Vec<u8>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptureDelivery {
    pub clipped: u64,
    pub durability_warning: Option<String>,
}

pub struct Comparison {
    pub before: Option<Pixels>,
    pub after: Pixels,
    pub preview: ExportDialogPreview,
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn compare(gpu: SnapshotGpu, capture: ArtworkCapture, recipe: ExportRecipe, control: CaptureControl, shown: Option<Option<bool>>,
) -> Result<Comparison, ColorFeatureError> {
    let space = layer_core::color::RgbSpace::Srgb;
    let bounds = layer_ui::color_comparison::RASTER_BOUNDS;
    let before = shown.is_none().then(|| {
        let mut renderer = gpu.capture(capture.clone(), control.clone()).map_err(|e| e.to_string())?;
        let (preview, transparent) = renderer.preview_document_with_coverage(bounds, space, 1.)?;
        Ok::<_, ColorFeatureError>((comparison_rgba(&preview), transparent))
    }).transpose()?;
    let mut renderer = gpu.capture(capture, control).map_err(|e| e.to_string())?;
    let after = crate::export::preview_recipe(&mut renderer, bounds, space, 1., &recipe)?;
    let (before, transparent) = before.unzip();
    Ok(Comparison {
        before,
        after: comparison_rgba(after.sdr_base.as_ref().unwrap_or(&after.after)),
        preview: ExportDialogPreview { ready: !after.range_blocked, transparent: transparent.or(shown.flatten()), range_exceeded: after.range_blocked },
    })
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn compare_documents(gpu: SnapshotGpu, documents: [layer_core::Document; 2], context: layer_core::authored::EvaluationContext,
    control: CaptureControl,
) -> Result<(Pixels, Pixels), String> {
    let [before, after] = documents.map(|document| {
        let mut renderer = gpu.capture(crate::tasks::capture_document_at(&document, context.clone()), control.clone()).map_err(|e| e.to_string())?;
        let (preview, _) = renderer.preview_document_with_coverage(layer_ui::color_comparison::RASTER_BOUNDS, layer_core::color::RgbSpace::Srgb, 1.)
            .map_err(|e| e.to_string())?;
        Ok::<_, String>(comparison_rgba(&preview))
    });
    Ok((before?, after?))
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn compare_color(gpu: SnapshotGpu, original: layer_core::Document, context: layer_core::authored::EvaluationContext,
    plan: layer_ui::ColorPreparation, control: CaptureControl,
) -> Result<(layer_core::Document, bool, [Pixels; 2]), String> {
    let prepared = crate::tasks::prepare_color(&gpu, &original, &context, plan, &control)?.ok_or("Color candidate is missing")?;
    let clipped = prepared.statistics.clipped_channels > 0;
    let (before, after) = compare_documents(gpu, [original, prepared.document.clone()], context, control).await?;
    Ok((prepared.document, clipped, [before, after]))
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn deliver(gpu: SnapshotGpu, capture: ArtworkCapture, recipe: ExportRecipe, path: std::path::PathBuf, control: CaptureControl,
    publish: impl FnOnce() -> Result<(), String>,
) -> Result<CaptureDelivery, ColorFeatureError> {
    crate::export::write_capture(&gpu, capture, &recipe, &path, control, publish)
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn deliver_bytes(gpu: SnapshotGpu, capture: ArtworkCapture, recipe: ExportRecipe, control: CaptureControl,
) -> Result<(Vec<u8>, u64), ColorFeatureError> {
    crate::export::write_capture_to_bytes(&gpu, capture, &recipe, control)
}

#[cfg(target_arch = "wasm32")]
pub async fn compare(_gpu: SnapshotGpu, _capture: ArtworkCapture, _recipe: ExportRecipe, _control: CaptureControl, _shown: Option<Option<bool>>,
) -> Result<Comparison, ColorFeatureError> {
    Err("Export previews in the browser need their worker".into())
}

#[cfg(target_arch = "wasm32")]
pub async fn compare_documents(_gpu: SnapshotGpu, _documents: [layer_core::Document; 2], _context: layer_core::authored::EvaluationContext,
    _control: CaptureControl,
) -> Result<(Pixels, Pixels), String> {
    Err("Source comparisons in the browser need their worker".into())
}

#[cfg(target_arch = "wasm32")]
pub async fn compare_color(_gpu: SnapshotGpu, _original: layer_core::Document, _context: layer_core::authored::EvaluationContext,
    _plan: layer_ui::ColorPreparation, _control: CaptureControl,
) -> Result<(layer_core::Document, bool, [Pixels; 2]), String> {
    Err("Color changes in the browser need their worker".into())
}

#[cfg(target_arch = "wasm32")]
pub async fn deliver(_gpu: SnapshotGpu, _capture: ArtworkCapture, _recipe: ExportRecipe, _path: std::path::PathBuf, _control: CaptureControl,
    _publish: impl FnOnce() -> Result<(), String>,
) -> Result<CaptureDelivery, ColorFeatureError> {
    Err("Exporting in the browser needs its worker".into())
}

#[cfg(target_arch = "wasm32")]
pub async fn deliver_bytes(_gpu: SnapshotGpu, _capture: ArtworkCapture, _recipe: ExportRecipe, _control: CaptureControl,
) -> Result<(Vec<u8>, u64), ColorFeatureError> {
    Err("Exporting in the browser needs its worker".into())
}

#[cfg(not(target_arch = "wasm32"))]
fn comparison_rgba(preview: &layer_render_wgpu::snapshot::SnapshotPreview) -> Pixels {
    let checker = layer_ui::TRANSPARENCY_CHECKER.map(|gray| gray.linear()[0]);
    let width = preview.extent[0].max(1);
    let rgba = preview.pixels.iter().enumerate().flat_map(|(i, pixel)| {
        let rgb = layer_ui::color_comparison::over_checker(*pixel, [i as u32 % width, i as u32 / width], checker);
        let [r, g, b] = rgb.map(|v| (preview.space.encode(v).clamp(0., 1.) * 255.).round() as u8);
        [r, g, b, 255]
    }).collect();
    (preview.extent, rgba)
}
