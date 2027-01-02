use super::crop::{CropFrame, CropRatio};
use super::*;
use layer_core::authored::{OccurrenceHandle, SourceTarget};
use layer_core::{
    Affine, CanvasGeometry, CanvasGeometryError, CanvasRect, ContentBoundsCache, ContentBoundsRequest, ContentScope, Edit,
    ImageOrientation, Point, Rect,
};

/// Float noise in bounds must not add a pixel of canvas.
const TOLERANCE: f32 = 1e-3;

/// What a content bounds scan is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ContentUse {
    Trim,
    RevealAll,
    FitContent,
    Transform,
    Move,
    PrepareMove,
    PrepareSnap(OccurrenceHandle),
    Align(OccurrenceHandle),
}
impl ContentUse {
    fn scope(self, target: Option<SourceTarget>) -> Result<ContentScope, String> {
        Ok(match self {
            Self::PrepareSnap(id) => ContentScope::PlacedTarget(id),
            Self::Align(id) => ContentScope::AlignTarget(id),
            Self::Trim => ContentScope::Canvas,
            Self::FitContent => ContentScope::Visible,
            Self::RevealAll => ContentScope::All,
            Self::Transform | Self::Move | Self::PrepareMove => ContentScope::Target(target.ok_or("Select a paint layer or mask first")?),
        })
    }
}

pub(super) struct PendingMove {
    pub press: Point,
    pub latest: Option<(layer_engine::PenEvent, Point)>,
    pub keep_source: bool,
}
struct ContentJob {
    purpose: ContentUse,
    revision: u64,
    target: Option<SourceTarget>,
    roots: Vec<OccurrenceHandle>,
    request: ContentBoundsRequest,
    submitted: bool,
    captured: bool,
}

struct PixelBake {
    epoch: u64,
    revision: u64,
    plan: layer_core::TransformPixelsPlan,
    reservation: layer_core::MemoryReservation,
    submitted: bool,
}

enum RemapCompletion {
    Canvas { geometry: CanvasGeometry, then: Vec<Edit> },
    Layer(layer_core::CanvasGeometryPlan),
}

struct CanvasRemap {
    epoch: u64,
    revision: u64,
    completion: RemapCompletion,
    plan: layer_core::RemapPlan,
    submitted: bool,
}

#[derive(Default)]
pub(super) struct ContentBounds {
    cache: ContentBoundsCache,
    job: Option<ContentJob>,
    bake: Option<PixelBake>,
    remap: Option<CanvasRemap>,
    pub(super) moving: Option<PendingMove>,
    wet: Option<(ContentUse, layer_engine::WetCapture, Vec<SourceTarget>)>,
}
impl ContentBounds {
    pub(super) fn busy(&self) -> bool { self.job.is_some() || self.wet.is_some() || self.baking() }
    pub(super) fn wet_align_pending(&self) -> bool {
        self.wet.as_ref().is_some_and(|(purpose, ..)| matches!(purpose, ContentUse::Align(_)))
    }
    pub(super) fn baking(&self) -> bool { self.bake.is_some() || self.remap.is_some() }
    pub(super) fn owes_edit(&self) -> bool {
        let purpose = self.wet.as_ref().map(|(purpose, ..)| *purpose).or_else(|| self.job.as_ref().map(|job| job.purpose));
        matches!(purpose, Some(ContentUse::Trim | ContentUse::RevealAll | ContentUse::Move | ContentUse::Align(_)))
    }
    pub(super) fn opening_transform(&self) -> bool {
        self.wet.as_ref().is_some_and(|(purpose, ..)| *purpose == ContentUse::Transform)
            || self.job.as_ref().is_some_and(|job| job.purpose == ContentUse::Transform)
    }
    pub(super) fn diagnostics(&self) -> serde_json::Value {
        serde_json::json!({
            "scan": self.job.as_ref().map(|job| serde_json::json!({
                "purpose": format!("{:?}", job.purpose), "revision": job.revision,
                "target": job.target, "roots": job.roots, "scope": job.request.scope,
                "owner": job.request.snapshot.owner, "submitted": job.submitted,
            })),
            "bake": self.bake.as_ref().map(|job| serde_json::json!({
                "epoch": job.epoch, "revision": job.revision, "submitted": job.submitted,
            })),
            "remap": self.remap.as_ref().map(|job| serde_json::json!({
                "epoch": job.epoch, "revision": job.revision, "submitted": job.submitted,
            })),
            "moving": self.moving.is_some(),
        })
    }
}

fn same_destination(actual: &Edit, expected: &Edit) -> bool {
    match (actual, expected) {
        (Edit::Batch(a), Edit::Batch(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_destination(a, b)),
        (Edit::Paint(a), Edit::Paint(b)) => a.handle == b.handle && a.id == b.id,
        (Edit::Coverage(a), Edit::Coverage(b)) => a.handle == b.handle && a.id == b.id,
        (Edit::Occurrence(a), Edit::Occurrence(b)) => a.handle == b.handle && a.id == b.id,
        _ => false,
    }
}

pub(super) fn orientation(command: CommandId) -> Option<ImageOrientation> {
    Some(match command {
        CommandId::RotateImageLeft => ImageOrientation::RotateLeft,
        CommandId::RotateImageRight => ImageOrientation::RotateRight,
        CommandId::RotateImage180 => ImageOrientation::Rotate180,
        CommandId::FlipImageHorizontal => ImageOrientation::FlipHorizontal,
        CommandId::FlipImageVertical => ImageOrientation::FlipVertical,
        _ => return None,
    })
}

/// The whole pixels covering `bounds`.
fn pixel_rect(bounds: Rect) -> CanvasRect {
    let min = [bounds.min.x, bounds.min.y].map(|v| (v + TOLERANCE).floor());
    let max = [bounds.max.x, bounds.max.y].map(|v| (v - TOLERANCE).ceil());
    CanvasRect {
        origin: min.map(|v| v as i32),
        size: std::array::from_fn(|axis| (max[axis] - min[axis]).max(1.) as u32),
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    /// Move the canvas in one undo step, with `then` in the same step, and
    /// keep the image still on screen.
    pub(super) fn apply_canvas_geometry(&mut self, geometry: &CanvasGeometry, then: Vec<Edit>) -> Result<(), CanvasGeometryError> {
        let plan = self.engine.canvas_geometry_plan(geometry)?;
        if let Some(plan) = plan.remap_plan(self.engine.document()) {
            return self.start_remap(plan, RemapCompletion::Canvas { geometry: *geometry, then })
                .map_err(|e| CanvasGeometryError::Document(layer_core::DocumentError::InvalidArtwork(e)));
        }
        self.engine.apply_canvas_plan(plan, then)?;
        self.follow_canvas_geometry(geometry)
    }

    /// Flip or turn a photo layer exactly, on the worker, when `map` allows it.
    pub(super) fn start_exact_layer_transform(&mut self, target: SourceTarget, map: &layer_core::LayerPlacement) -> Option<Result<(), String>> {
        let plan = self.engine.document().exact_layer_transform_plan(target, map, layer_core::ProjectLimits::default())?;
        Some(plan.and_then(|plan| {
            let remap = plan.remap_plan(self.engine.document()).ok_or("The layer has nothing to move")?;
            self.start_remap(remap, RemapCompletion::Layer(plan))
        }))
    }

    fn start_remap(&mut self, plan: layer_core::RemapPlan, completion: RemapCompletion) -> Result<(), String> {
        self.cancel_auto_levels();
        self.yield_histogram();
        let submitted = self.engine.backend_mut().request_snapshot(layer_render::SnapshotRequest::Remap(plan.clone())).map_err(error)?;
        self.content_bounds.remap = Some(CanvasRemap { epoch: self.state.document_file.epoch, revision: self.engine.document().revision, completion, plan, submitted });
        self.refresh_tools();
        self.refresh_commands();
        Ok(())
    }

    fn follow_canvas_geometry(&mut self, geometry: &CanvasGeometry) -> Result<(), CanvasGeometryError> {
        let to_canvas = geometry.to_canvas();
        if let Some(reselect) = &mut self.selection_masks.reselect {
            *reselect = reselect.transformed(to_canvas)?;
        }
        self.follow_canvas_map(to_canvas);
        Ok(())
    }

    fn poll_canvas_remap(&mut self) -> u32 {
        let l = self.localization().clone();
        let Some(remap) = self.content_bounds.remap.as_mut() else { return 0; };
        let result = if remap.epoch != self.state.document_file.epoch || remap.revision != self.engine.document().revision {
            if remap.submitted { self.engine.backend_mut().cancel_snapshot(); }
            Err(l.text(MessageId::COMMANDS_CANVAS_CHANGE_DRAWING_CHANGED).to_string())
        } else if !remap.submitted {
            match self.engine.backend_mut().request_snapshot(layer_render::SnapshotRequest::Remap(remap.plan.clone())).map_err(error) {
                Ok(accepted) => { remap.submitted = accepted; return 0; }
                Err(error) => Err(error),
            }
        } else {
            match self.engine.backend_mut().take_snapshot() {
                None => return 0,
                Some(result) => result.map_err(error),
            }
        };
        let remap = self.content_bounds.remap.take().unwrap();
        let result = result.and_then(|result| {
            let layer_render::SnapshotResult::Remap(results) = result else { return Err(l.text(MessageId::COMMANDS_CANVAS_CHANGE_DRAWING_CHANGED).to_string()); };
            match remap.completion {
                RemapCompletion::Canvas { geometry, then } => {
                    let plan = self.engine.canvas_geometry_plan(&geometry).map_err(|e| e.to_string())?.with_remapped(results)?;
                    self.engine.apply_canvas_plan(plan, then).map_err(|e| e.to_string())?;
                    self.follow_canvas_geometry(&geometry).map_err(|e| e.to_string())?;
                }
                RemapCompletion::Layer(plan) => {
                    if self.operation.transforming() { let _ = self.cancel_transform(); }
                    let plan = plan.with_remapped(results)?;
                    self.source_edit_candidates(&Edit::Batch(plan.edits.clone()), Default::default())?;
                    self.engine.apply_edit(Edit::Batch(plan.edits)).map_err(error)?;
                }
            }
            self.refresh_document();
            Ok(0)
        });
        let changed = match result { Ok(changed) => changed, Err(message) => { self.discard_mode_actions(); self.notify(message); 0 } };
        self.refresh_tools();
        self.refresh_commands();
        changed | regions::DOCUMENT | regions::COMMANDS | regions::HOST
    }

    /// Keep the image where it was on screen after the canvas moves through
    /// `to_canvas`: exactly for a crop, and about the view's centre for a turn,
    /// flip or scale.
    fn follow_canvas_map(&mut self, to_canvas: Affine) {
        let camera = &mut self.state.camera;
        let [a, b, c, d, x, y] = to_canvas.0;
        if [a, b, c, d] == [1., 0., 0., 1.] {
            camera.follow_document_origin([-x, -y]);
        } else {
            let [cx, cy] = camera.view_center();
            let center = to_canvas.map(camera.input_transform().map(Point { x: cx, y: cy }));
            camera.center_on([center.x, center.y]);
        }
        self.sync_camera();
    }

    pub(super) fn orient_image(&mut self, orientation: ImageOrientation) -> Result<(), String> {
        self.require_document_idle()?;
        refused(self.canvas_geometry_refusal())?;
        let doc = self.engine.document();
        let geometry = CanvasGeometry::orient(doc.composition().size, orientation);
        self.apply_canvas_geometry(&geometry, Vec::new()).map_err(|e| e.to_string())
    }

    /// Why a content bounds command can't run.
    pub(super) fn content_bounds_refusal(&self, purpose: ContentUse) -> Option<std::sync::Arc<str>> {
        let l = self.localization();
        match purpose {
            ContentUse::PrepareSnap(_) | ContentUse::Align(_) => None,
            ContentUse::FitContent => (!self.cropping()).then_some(l.text(MessageId::COMMANDS_CHOOSE_THE_CROP_TOOL_FIRST)),
            ContentUse::Trim | ContentUse::RevealAll => self.canvas_geometry_refusal(),
            ContentUse::Move | ContentUse::PrepareMove if self.layer_transforming() =>
                self.engine.document().layer_move_targets(&self.engine.document().selected_roots()).err().map(|_| l.text(MessageId::COMMANDS_SELECT_UNLOCKED_PAINT_CONTENT_OR_A_LAYER_MASK)),
            ContentUse::Transform | ContentUse::Move | ContentUse::PrepareMove => (!self.can_transform()).then_some(l.text(MessageId::COMMANDS_SELECT_UNLOCKED_PAINT_CONTENT_OR_A_LAYER_MASK)),
        }
    }

    /// Fit Content edits the open crop; Trim and Reveal All edit the document.
    fn require_content_idle(&self, purpose: ContentUse) -> Result<(), String> {
        match purpose {
            ContentUse::Move => Ok(()),
            ContentUse::FitContent | ContentUse::Transform | ContentUse::PrepareMove | ContentUse::PrepareSnap(_) => self.require_idle(),
            ContentUse::Trim | ContentUse::RevealAll | ContentUse::Align(_) => self.require_document_idle(),
        }
    }

    pub(super) fn request_content_bounds(&mut self, purpose: ContentUse) -> Result<(), String> {
        self.cancel_auto_levels();self.yield_histogram();
        self.require_content_idle(purpose)?;
        refused(self.content_bounds_refusal(purpose))?;
        let targets = self.transform_targets().unwrap_or_default();
        let writes: Vec<_> = targets.iter().copied().chain(self.bounds_targets()).collect();
        if matches!(purpose, ContentUse::Transform | ContentUse::Move) && let Some(capture) = self.handoff_for(Some(&writes), &[])? {
            self.content_bounds.wet = Some((purpose, capture, targets));
            return Ok(());
        }
        let doc = self.engine.document();
        let primary = self.bounds_targets().first().copied().or(doc.active_target());
        let mut request = self.content_request(purpose.scope(primary)?);
        if matches!(request.scope, ContentScope::Target(_)) {
            if let Some(bounds) = self.measured_target_bounds() { return self.use_content_bounds(purpose, bounds); }
            if let Some(target) = self.bounds_targets().into_iter().find(|id| {
                let request = ContentBoundsRequest::new(doc, ContentScope::Target(*id));
                self.content_bounds.cache.get(&request).or_else(|| request.known_bounds()).is_none()
            }) { request = ContentBoundsRequest::new(doc, ContentScope::Target(target)); }
        } else if let Some(bounds) = self.content_bounds.cache.get(&request) {
            return self.use_content_bounds(purpose, bounds);
        }
        let revision = doc.revision;
        let target = doc.active_target();
        let roots = if matches!(request.scope, ContentScope::Target(_) | ContentScope::PlacedTarget(_)) { doc.selected_roots() } else { Vec::new() };
        if let Some(job) = &mut self.content_bounds.job && job.request == request {
            job.purpose = purpose;
            return Ok(());
        }
        self.engine.backend_mut().cancel_content_bounds();
        self.content_bounds.job = Some(ContentJob { purpose, revision, target, roots, request, submitted: false, captured: self.wet_waits.captured });
        self.submit_content_bounds()
    }

    pub(super) fn start_align_wet(&mut self, primary: OccurrenceHandle, capture: layer_engine::WetCapture, writes: Vec<SourceTarget>) {
        self.cancel_auto_levels();
        self.yield_histogram();
        self.engine.backend_mut().cancel_content_bounds();
        self.content_bounds.job = None;
        self.content_bounds.wet = Some((ContentUse::Align(primary), capture, writes));
    }

    pub(super) fn start_align_scan(&mut self, handle: OccurrenceHandle) -> Result<(), String> {
        self.cancel_auto_levels();
        self.yield_histogram();
        let doc = self.engine.document();
        let request = self.content_request(ContentScope::AlignTarget(handle));
        let revision = doc.revision;
        let target = doc.active_target();
        let roots = doc.selected_roots();
        self.engine.backend_mut().cancel_content_bounds();
        self.content_bounds.job = Some(ContentJob {
            purpose: ContentUse::Align(handle),
            revision,
            target,
            roots,
            request,
            submitted: false,
            captured: self.wet_waits.captured,
        });
        self.submit_content_bounds()
    }

    fn content_request(&self, scope: ContentScope) -> ContentBoundsRequest {
        let doc = self.engine.document();
        let mut request = ContentBoundsRequest::new(doc, scope);
        if !matches!(scope, ContentScope::Target(_)) && doc.has_animated_effects() {
            request.snapshot = self.engine.scene_snapshot();
        }
        request
    }

    fn submit_content_bounds(&mut self) -> Result<(), String> {
        if self.engine.raster_backing_pending() { return Ok(()); }
        let Some(scope) = self.content_bounds.job.as_ref().map(|job| job.request.scope) else { return Ok(()); };
        let snapshot = self.content_request(scope).snapshot;
        let job = self.content_bounds.job.as_mut().unwrap();
        job.request.snapshot = snapshot;
        match self.engine.backend_mut().request_content_bounds(job.request.clone()) {
            Ok(submitted) => { job.submitted = submitted; Ok(()) }
            Err(reason) => {
                let job = self.content_bounds.job.take().unwrap();
                if matches!(job.purpose, ContentUse::PrepareSnap(_)) { self.content_bounds.cache.insert(job.request, Rect::EMPTY); }
                Err(error(reason))
            }
        }
    }

    pub(super) fn bounds_targets(&self) -> Vec<SourceTarget> {
        let doc = self.engine.document();
        if self.layer_transforming() {
            return doc.layer_move_targets(&doc.selected_roots()).unwrap_or_default().into_iter()
                .filter_map(|h| doc.scene().paint_source(h).and_then(|_| doc.scene().source_target(h))).collect();
        }
        if doc.selected_roots().len() <= 1 && matches!(doc.working.target, Some(SourceTarget::Coverage(_))) {
            return doc.active_target().into_iter().chain(self.bounds_companion()).collect();
        }
        if let Ok(targets) = self.transform_targets() {
            let scene = doc.scene();
            let result: Vec<_> = targets.into_iter().filter(|t| {
                matches!(t, SourceTarget::Paint(_))
                    || scene.source_owner(*t).and_then(|o| scene.occurrence(o)).is_some_and(|o| o.kind() == layer_core::LayerKind::Paint)
            }).collect();
            if !result.is_empty() {
                return result;
            }
        }
        doc.active_target().into_iter().chain(self.bounds_companion()).collect()
    }
    fn snap_target_ids(&self) -> Vec<OccurrenceHandle> {
        let doc = self.engine.document();
        let scene = doc.scene();
        let roots = doc.selected_roots();
        let mut excluded = doc.layer_subtrees(&roots);
        for root in roots {
            let mut parent = scene.parent(root);
            while let Some(id) = parent {
                if !excluded.insert(id) { break; }
                parent = scene.parent(id);
            }
        }
        let mut ids: Vec<_> = scene.order().iter().copied().filter(|h| {
            let Some(occurrence) = scene.occurrence(*h) else { return false; };
            if !matches!(occurrence.kind(), layer_core::LayerKind::Paint | layer_core::LayerKind::Group | layer_core::LayerKind::Object)
                || excluded.contains(h) { return false; }
            let mut current = Some(*h);
            while let Some(handle) = current {
                let Some(occurrence) = scene.occurrence(handle) else { return false; };
                if !occurrence.visible || occurrence.attachment == layer_core::Attachment::Clip || occurrence.opacity <= 0. { return false; }
                current = scene.parent(handle);
            }
            true
        }).collect();
        ids.sort_unstable();
        ids
    }
    pub(super) fn measured_snap_bounds(&self) -> Vec<(OccurrenceHandle, Rect)> {
        let doc = self.engine.document();
        self.snap_target_ids().into_iter().filter_map(|id| {
            self.object_layer_bounds(id).or_else(|| self.content_bounds.cache.current(doc, ContentScope::PlacedTarget(id)))
                .filter(|bounds| !bounds.is_empty()).map(|bounds| (id, bounds))
        }).collect()
    }
    pub(super) fn prepare_transform_snapping(&mut self) -> Result<(), String> {
        if !self.operation.snapping {
            if self.content_bounds.job.as_ref().is_some_and(|job| matches!(job.purpose, ContentUse::PrepareSnap(_))) {
                self.cancel_content_bounds();
            }
            return Ok(());
        }
        if self.operation.dragging() || self.operation.nudging() || self.content_bounds.busy() || !self.canvas_idle()
            || (!self.operation.transforming() && self.layer_interaction.tool != LayerCanvasTool::Move) { return Ok(()); }
        if self.layer_interaction.tool == LayerCanvasTool::Move && self.layer_transforming()
            && self.measured_target_bounds().is_none() {
            return self.request_content_bounds(ContentUse::PrepareMove);
        }
        let doc = self.engine.document();
        if let Some(id) = self.snap_target_ids().into_iter().find(|id| doc.scene().object_layer(*id).is_none()
            && self.content_bounds.cache.current(doc, ContentScope::PlacedTarget(*id)).is_none()) {
            self.request_content_bounds(ContentUse::PrepareSnap(id))?;
        }
        Ok(())
    }
    pub(super) fn measured_target_bounds(&self) -> Option<Rect> {
        let doc = self.engine.document();
        let targets = self.bounds_targets();
        if self.layer_transforming() && (targets.len() != 1 || doc.selected_roots() != targets.iter().filter_map(|t| doc.scene().source_owner(*t)).collect::<Vec<_>>()) {
            return self.measured_union_bounds(&targets, [0; 2]);
        }
        let primary = targets.first().copied()?;
        self.measured_union_bounds(&targets, doc.target_offset(primary))
    }
    pub(super) fn measured_transform_bounds(&self, primary: SourceTarget) -> Option<Rect> {
        let doc = self.engine.document();
        let targets = self.bounds_targets();
        self.measured_union_bounds(&targets, doc.target_offset(primary))
    }
    fn measured_union_bounds(&self, targets: &[SourceTarget], origin: [i64; 2]) -> Option<Rect> {
        if targets.is_empty() {
            return None;
        }
        let doc = self.engine.document();
        let mut union = Rect::EMPTY;
        for &id in targets {
            let request = ContentBoundsRequest::new(doc, ContentScope::Target(id));
            let bounds = self.content_bounds.cache.get(&request).or_else(|| request.known_bounds())?;
            if bounds.is_empty() { continue; }
            let shift = layer_core::offsets::checked_sub(doc.target_offset(id), origin)?;
            union = union.union(bounds.translated(layer_core::offsets::point(shift)));
        }
        Some(union)
    }

    fn bounds_companion(&self) -> Option<SourceTarget> {
        let doc = self.engine.document();
        let active = doc.active_target()?;
        let owner = doc.target_owner(active)?;
        let occurrence = doc.scene().occurrence(owner)?;
        if occurrence.kind() != layer_core::LayerKind::Paint
            || (!matches!(doc.working.target, Some(SourceTarget::Coverage(_))) && doc.working.selection.is_none()) { return None; }
        let mask = occurrence.mask.as_ref().filter(|mask| mask.linked)?;
        let paint = doc.scene().source_target(owner)?;
        Some(if active == paint { SourceTarget::Coverage(mask.source) } else { paint })
    }

    pub(super) fn cancel_content_bounds(&mut self) -> bool {
        self.pending_tool_drawer = None;
        self.content_bounds.moving = None;
        let align_queue = self.align.clear_queue();
        let job = self.content_bounds.job.take();
        let wet = self.content_bounds.wet.take().map(|(_, capture, _)| self.engine.cancel_wet_capture(capture)).is_some();
        let bake = self.content_bounds.bake.take().is_some() | self.content_bounds.remap.take().is_some() | wet | align_queue;
        if job.is_none() && !bake { return false; }
        self.engine.backend_mut().cancel_content_bounds();
        bake || job.is_some_and(|job| !matches!(job.purpose, ContentUse::PrepareSnap(_)))
    }

    pub(super) fn cancel_crop_fit(&mut self) {
        if self.content_bounds.job.as_ref().is_some_and(|j| j.purpose == ContentUse::FitContent)
            || self.content_bounds.wet.as_ref().is_some_and(|(p, _, _)| *p == ContentUse::FitContent)
        { self.cancel_content_bounds(); }
    }

    pub(super) fn start_layer_transform(&mut self, plan: layer_core::TransformPixelsPlan) -> Result<(), String> {
        self.engine.validate_edit(&plan.output).map_err(error)?;
        let reservation = self.engine.document().memory().admit(plan.worst_case_output_bytes()).ok_or(layer_core::MEMORY_BUDGET_EXCEEDED)?;
        let mut bake = PixelBake { epoch: self.state.document_file.epoch, revision: self.engine.document().revision, plan, reservation, submitted: false };
        self.cancel_auto_levels();self.yield_histogram();
        bake.submitted = self.engine.backend_mut().request_snapshot(layer_render::SnapshotRequest::TransformPixels(bake.plan.clone())).map_err(error)?;
        self.content_bounds.bake = Some(bake);
        self.refresh_tools();
        self.refresh_commands();
        Ok(())
    }

    fn poll_transform_pixels(&mut self) -> u32 {
        let l = self.localization().clone();
        let Some(bake) = self.content_bounds.bake.as_mut() else { return 0; };
        let changed = bake.epoch != self.state.document_file.epoch || bake.revision != self.engine.document().revision
            || bake.plan.targets.iter().any(|entry| self.engine.document().layer_transform_refusal(entry.target).is_some());
        let result = if changed {
            if bake.submitted { self.engine.backend_mut().cancel_snapshot(); }
            Err(l.text(MessageId::COMMANDS_TRANSFORM_PIXELS_DRAWING_CHANGED).to_string())
        } else if !bake.submitted {
            match self.engine.backend_mut().request_snapshot(layer_render::SnapshotRequest::TransformPixels(bake.plan.clone())).map_err(error) {
                Ok(accepted) => { bake.submitted = accepted; return 0; }
                Err(error) => Err(error),
            }
        } else {
            match self.engine.backend_mut().take_snapshot() {
                None => return 0,
                Some(result) => result.map_err(error),
            }
        };
        let bake = self.content_bounds.bake.take().unwrap();
        if self.operation.transforming() { let _ = self.cancel_transform(); }
        let result = result.and_then(|result| {
            let layer_render::SnapshotResult::TransformPixels(edit) = result else { return Err(l.text(MessageId::COMMANDS_TRANSFORM_PIXELS_UNEXPECTED_RESULT).to_string()); };
            if !same_destination(&edit, &bake.plan.output) { return Err(l.text(MessageId::COMMANDS_TRANSFORM_PIXELS_LAYER_CHANGED).to_string()); }
            for entry in &bake.plan.targets {
                if let Some(reason) = self.engine.document().layer_transform_refusal(entry.target) { return Err(reason.to_string()); }
            }
            self.source_edit_candidates(&edit, Default::default())?;
            self.engine.apply_reserved_edit(edit, bake.reservation).map_err(error)?;
            self.refresh_document();
            Ok(0)
        });
        let changed = match result { Ok(changed) => changed, Err(message) => { self.discard_mode_actions(); self.notify(message); 0 } };
        self.refresh_tools();
        self.refresh_commands();
        changed | regions::DOCUMENT | regions::BRUSH | regions::COMMANDS | regions::HOST
    }

    pub(super) fn poll_content_bounds(&mut self) -> u32 {
        if self.content_bounds.remap.is_some() { return self.poll_canvas_remap(); }
        if self.content_bounds.baking() { return self.poll_transform_pixels(); }
        if let Some((purpose, capture, targets)) = self.content_bounds.wet.take() {
            if self.engine.wet_capture(capture).is_none() {
                self.content_bounds.wet = Some((purpose, capture, targets));
                return 0;
            }
            if matches!(purpose, ContentUse::Align(_)) {
                if !self.align_queue_matches(true) {
                    self.engine.cancel_wet_capture(capture);
                    self.align.clear_queue();
                } else if let Err(message) = self.with_wet_capture(capture, |session| session.continue_align_after_wet()) {
                    self.align.clear_queue();
                    self.notify(message);
                }
            } else if self.transform_targets().unwrap_or_default() != targets {
                self.engine.cancel_wet_capture(capture);
                self.content_bounds.moving = None;
            } else if let Err(message) = self.with_wet_capture(capture, |session| session.request_content_bounds(purpose)) {
                self.content_bounds.moving = None;
                self.notify(message);
            }
            return regions::DOCUMENT | regions::BRUSH | regions::COMMANDS | regions::HOST;
        }
        self.content_bounds.cache.discard_changed(self.engine.document());
        let Some(job) = &self.content_bounds.job else { return 0 };
        if let ContentUse::Align(handle) = job.purpose {
            if !self.align_queue_matches(false) {
                self.engine.backend_mut().cancel_content_bounds();
                self.content_bounds.job = None;
                self.align.clear_queue();
                self.refresh_tools();
                return regions::COMMANDS | regions::HOST;
            }
            let submitted = job.submitted;
            let result = if !submitted {
                if let Err(message) = self.submit_content_bounds() {
                    self.align.clear_queue();
                    self.notify(message);
                }
                return regions::HOST;
            } else if !self.canvas_idle() {
                return 0;
            } else {
                match self.engine.backend_mut().take_content_bounds() {
                    None => return 0,
                    Some(result) => result.map_err(error),
                }
            };
            let job = self.content_bounds.job.take().unwrap();
            let captured = std::mem::replace(&mut self.wet_waits.captured, job.captured);
            let outcome = result.and_then(|bounds| self.finish_align_measurement(handle, bounds));
            self.wet_waits.captured = captured;
            if let Err(message) = outcome {
                self.align.clear_queue();
                self.notify(message);
            }
            self.refresh_tools();
            self.refresh_commands();
            return regions::DOCUMENT | regions::BRUSH | regions::COMMANDS | regions::HOST;
        }
        let doc = self.engine.document();
        let roots = if job.roots.is_empty() { Vec::new() } else { doc.selected_roots() };
        let changed = doc.revision != job.revision || doc.owner != job.request.snapshot.owner
            || (!job.roots.is_empty() && job.roots != roots)
            || (matches!(job.purpose, ContentUse::Transform | ContentUse::Move | ContentUse::PrepareMove) && (doc.active_target() != job.target
                || doc.working.selection != job.request.selection));
        let cancelled = (job.purpose == ContentUse::FitContent && self.operation.crop.is_none()) || changed;
        let (purpose, submitted) = (job.purpose, job.submitted);
        let result = if cancelled {
            self.engine.backend_mut().cancel_content_bounds();
            Err("The content bounds scan stopped because the drawing changed".into())
        } else if !submitted {
            let Err(message) = self.submit_content_bounds() else { return 0 };
            self.content_bounds.moving = None;
            if !matches!(purpose, ContentUse::PrepareMove | ContentUse::PrepareSnap(_)) { self.notify(message); }
            return regions::HOST;
        } else if purpose != ContentUse::Move && !self.canvas_idle() {
            return 0;
        } else {
            match self.engine.backend_mut().take_content_bounds() {
                None => return 0,
                Some(result) => result.map_err(error),
            }
        };
        let job = self.content_bounds.job.take().unwrap();
        let camera = self.state.camera.revision;
        if matches!(job.purpose, ContentUse::PrepareSnap(_)) && !cancelled && result.is_err() {
            self.content_bounds.cache.insert(job.request.clone(), Rect::EMPTY);
        }
        let captured = std::mem::replace(&mut self.wet_waits.captured, job.captured);
        let outcome = result.and_then(|bounds| {
            refused(self.content_bounds_refusal(job.purpose))?;
            self.require_content_idle(job.purpose)?;
            let paired = matches!(job.request.scope, ContentScope::Target(_));
            self.content_bounds.cache.insert(job.request, bounds);
            if paired { self.request_content_bounds(job.purpose) } else { self.use_content_bounds(job.purpose, bounds) }
        });
        self.wet_waits.captured = captured;
        if let Err(message) = outcome {
            self.content_bounds.moving = None;
            if !matches!(job.purpose, ContentUse::PrepareMove | ContentUse::PrepareSnap(_)) { self.notify(message); }
        }
        self.refresh_tools();
        regions::DOCUMENT | regions::BRUSH | regions::COMMANDS | regions::HOST
            | if self.state.camera.revision == camera { 0 } else { regions::CAMERA }
    }

    fn use_content_bounds(&mut self, purpose: ContentUse, bounds: Rect) -> Result<(), String> {
        let doc = self.engine.document();
        let canvas = Rect { min: Point::default(), max: Point { x: doc.composition().size[0] as f32, y: doc.composition().size[1] as f32 } };
        let whole = CanvasRect { origin: [0; 2], size: doc.composition().size };
        match purpose {
            ContentUse::PrepareMove | ContentUse::Align(_) => Ok(()),
            ContentUse::PrepareSnap(_) => self.prepare_transform_snapping(),
            ContentUse::Move => {
                let Some(moving) = self.content_bounds.moving.take() else { return Ok(()); };
                if bounds.is_empty() { return Err(self.empty_transform_bounds_error(true)); }
                self.begin_move_transform(moving.press, moving.keep_source)?;
                if let Some((event, point)) = moving.latest { self.transform_pen(event, point)?; }
                Ok(())
            }
            ContentUse::Transform => {
                if bounds.is_empty() { return Err(self.empty_transform_bounds_error(false)); }
                self.begin_transform()
            }
            ContentUse::Trim => {
                if bounds.is_empty() {
                    return Err("There are no visible pixels to trim to".into());
                }
                let rect = pixel_rect(bounds);
                if rect == whole {
                    return Err("The visible pixels already reach every edge of the canvas".into());
                }
                self.apply_canvas_geometry(&CanvasGeometry::crop(rect), Vec::new()).map_err(|e| e.to_string())
            }
            ContentUse::RevealAll => {
                let rect = pixel_rect(bounds.union(canvas));
                if rect == whole {
                    return Err("Every pixel is already on the canvas".into());
                }
                self.apply_canvas_geometry(&CanvasGeometry::crop(rect), Vec::new()).map_err(|e| e.to_string())
            }
            ContentUse::FitContent => {
                if bounds.is_empty() {
                    return Err("There are no visible pixels to fit the crop to".into());
                }
                let rect = pixel_rect(bounds);
                self.fit_crop(rect)
            }
        }
    }

    /// Set the crop frame to `rect`, upright and with a free ratio.
    fn fit_crop(&mut self, rect: CanvasRect) -> Result<(), String> {
        if self.operation.crop.is_none() { return Err("Choose the Crop tool first".into()); }
        self.defer_retire_controls_str(control_offers::RetireEnd::Finish, Self::holds_step_slider)?;
        let session = self.operation.crop.as_mut().unwrap();
        let size = rect.size.map(|v| v as f32);
        session.set_frame(CropFrame {
            center: Point { x: rect.origin[0] as f32 + size[0] / 2., y: rect.origin[1] as f32 + size[1] / 2. },
            size,
            angle: 0.,
        });
        self.operation.crop_options.ratio = CropRatio::Free;
        self.layer_interaction.changed = true;
        self.sync_crop_overlay();
        let _ = self.settle_open_step();
        Ok(())
    }
}
