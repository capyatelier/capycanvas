//! Platform-client canvas orchestration for Layer.
//!
//! The engine has one mutable owner. Platform callbacks only touch the SPSC
//! producer. Renderers receive one borrowed packet per display frame. The two
//! queue halves may also run sequentially on one event loop.

use crate::brush::{DabGenerator, HeldStroke, Release, damage_for_dabs};
use crate::feedback::{
    FeedbackConfigError, InstantFeedbackConfig, MAX_FINALIZATION_LAG_MICROS, PreviewTip,
    TipInput, TipSource, finalized_count_at, tip_times,
};
use crate::input::{
    InputConsumer, PenEvent, PenPhase, PressureCurve, SampleFlags, StrokeBuilder, ToolKind,
    ViewTransform,
};
use layer_core::{
    BrushError, BrushExecution, BrushSnapshot, CloneSource, Document, DocumentError, DrawingRefusal,
    Edit, Editor, SourceTarget, Rect, Retouch, RetouchSource, Stroke, StrokeId, StrokeTool,
};
use layer_render::{
    CanvasRenderer, Dab, DabBatch, DabBatchKind, DabStyle, FramePacket, InkMark, RetouchPreparation,
    SubmissionTurn, ViewState,
};
use std::{collections::VecDeque, fmt, sync::Arc};

#[path = "corrections.rs"]
mod corrections;
#[path = "color_transition.rs"]
mod color_transition;
#[path = "frame_steps.rs"]
mod frame_steps;
#[path = "wet.rs"]
mod wet;
pub use wet::{written_paint, WetCapture, WetCaptureError};

struct PreparedFrame {
    reset: bool,
    time: f32,
    steps: Option<frame_steps::FrameSteps>,
    held: bool,
    shared_dabs: Option<Arc<[Dab]>>,
    live_work: u64,
    ink: Option<InkMark>,
}

const TRANSFORM_HISTORY: usize = 16;
const INPUT_BATCH: usize = 4096;
const STROKE_POINT_CAPACITY: usize = 65_536;
const DAB_CAPACITY: usize = 32_768;
const BATCH_CAPACITY: usize = 64;
pub(crate) const MAX_CONTACT_POINTS: usize = 131_072;
const MEMORY_REFUSAL: &str = "Not enough memory to submit the raster edit";
const MAX_SMUDGE_DABS_PER_BATCH: usize = layer_render::MAX_SMUDGE_DABS_PER_BATCH;
const MAX_DITHER_DABS_PER_BATCH: usize = 64;
const MAX_DITHER_BATCH_TILE_PASSES: u32 = 512;
const MAX_SMUDGE_TRAVEL_DIAMETERS: f32 = 0.24;
const MAX_SMUDGE_DAMAGE_DIAMETERS_SQUARED: f32 = 4.0;

#[cfg(any(test, feature = "bench"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommitRecord {
    pub ordinal: u64,
    pub stroke: StrokeId,
    pub input_events: u64,
}

#[cfg(any(test, feature = "bench"))]
pub const COMMIT_LOG_LEN: usize = 256;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EngineMetrics {
    pub input_events: u64,
    pub last_consumed_paint_ns: u64,
    pub frames: u64,
    pub committed_strokes: u64,
    pub input_budget_completions: u64,
    pub saved_tile_refusals: u64,
    pub stroke_memory_refusals: u64,
    pub platform_prediction_frames: u64,
    pub engine_prediction_frames: u64,
    #[cfg(any(test, feature = "bench"))]
    pub frame_ms: f64,
}

/// Why a stroke starting now would not paint as the brush is configured.
/// Every refusal except `DryMask` stops the stroke.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrokeRefusal {
    Target(DrawingRefusal),
    /// Erasing keeps an alpha-locked layer's transparency, so it changes nothing.
    AlphaLocked,
    /// Masks take dry coverage; the stroke paints without its wet, smudge or
    /// liquify behavior.
    DryMask,
    /// A retouching stroke would copy nothing: its layer is empty and it
    /// samples no reference layer below.
    EmptySource(RetouchSource),
    /// The Clone Stamp or Healing Brush has no source point yet.
    NoCloneSource,
}

#[derive(Clone, Copy)]
struct StrokeTarget {
    target: SourceTarget,
    mask: bool,
    alpha_locked: bool,
    inverted: bool,
}

#[derive(Clone, Debug)]
pub struct LiquifyMember {
    pub target: SourceTarget,
    pub context: Arc<layer_core::liquify::Context>,
    pub alpha_locked: bool,
}

pub struct LiquifyTarget<'a> {
    pub target: SourceTarget,
    pub context: &'a layer_core::liquify::Context,
    pub alpha_locked: bool,
    pub expected: &'a layer_core::raster::RasterRevision,
}

#[derive(Clone, Debug)]
struct ExtraLiquifyTarget {
    target: SourceTarget,
    before: layer_core::raster::RasterRevision,
    style: DabStyle,
    delta: [f32; 2],
    room: TileRoom,
}

#[derive(Clone, Debug)]
struct ActiveStroke {
    paint_color: Option<layer_core::color::RgbColor>,
    before: layer_core::raster::RasterRevision,
    id: StrokeId,
    target: SourceTarget,
    primary_delta: [f32; 2],
    extra_targets: Vec<ExtraLiquifyTarget>,
    tool: StrokeTool,
    brush: BrushSnapshot,
    style: DabStyle,
    feedback: InstantFeedbackConfig,
    tip: PreviewTip,
    persistent_started: bool,
    wet_submitted: bool,
    committed_chunk_dabs: usize,
    ruler: Option<layer_core::RulerConstraint>,
    /// The renderer could not sample this retouching stroke's whole source
    /// while the pen was down.
    retouch_missed: bool,
    /// The Clone source as this stroke found it, before anchoring it.
    clone_start: Option<CloneSource>,
    barrel_twist: bool,
    momentum: Option<(Vec<Dab>, usize)>,
    taper: Option<HeldStroke>,
    room: TileRoom,
    landing: Option<Landing>,
    last_real_frame_ns: Option<u64>,
    rests: Vec<(u32, u32)>,
    live_holds: Vec<(u32, u32)>,
    live_hold_anchor_silence: u32,
    live_holds_overflow: bool,
    live_eligible_brush: bool,
    live_contact: Option<crate::live_edit::LiveContactMetadata>,
    live_provisional: Option<crate::live_edit::ProvisionalLiveContact>,
    raw_tool: StrokeTool,
    tool_is_pen: bool,
    effective_tilt: bool,
    input_scale: f32,
    ordered_context: layer_core::OrderedStrokeContext,
    selection_version: Option<layer_core::raster::ContentStamp>,
    damage: Rect,
    wet: frame_steps::WetPending,
}

#[derive(Clone, Debug)]
struct ContactState {
    generator: DabGenerator,
    taper: Option<HeldStroke>,
    room: TileRoom,
    started: bool,
    finalized: usize,
    refusals: u64,
    wet: frame_steps::WetPending,
    ink: crate::ink_ledger::InkLedger,
}

#[derive(Clone, Debug)]
struct Landing {
    after: ContactState,
    dabs: Vec<Dab>,
    batches: Vec<DabBatch>,
    preview: Vec<Dab>,
    path_diameters: f32,
}

#[derive(Clone, Debug)]
struct TileRoom {
    before: Option<Arc<layer_core::raster::RasterData>>,
    plane: layer_core::raster::RasterPlane,
    layer_planes: usize,
    pages: [u32; 2],
    free: usize,
    added: std::collections::BTreeSet<[u32; 2]>,
    refused: bool,
    watercolor: bool,
}
impl TileRoom {
    fn whole(&self) -> usize {
        (self.pages[0] as usize).saturating_mul(self.pages[1] as usize).saturating_mul(self.layer_planes)
    }
    fn fresh_tiles(&self, dab: Dab) -> Vec<[u32; 2]> {
        let reached: Vec<_> = if self.watercolor { layer_render::watercolor_footprint(&[dab], true, self.pages).collect() } else {
            let damage = damage_for_dabs(&[dab]);
            let page = |value: f32, pages: u32| ((value / layer_core::raster::TILE_SIZE as f32).max(0.) as u32).min(pages);
            let columns = page(damage.min.x.floor(), self.pages[0])..page(damage.max.x.ceil() + layer_core::raster::TILE_SIZE as f32 - 1., self.pages[0]);
            let rows = page(damage.min.y.floor(), self.pages[1])..page(damage.max.y.ceil() + layer_core::raster::TILE_SIZE as f32 - 1., self.pages[1]);
            rows.flat_map(|y| columns.clone().map(move |x| [x, y])).collect()
        };
        reached.into_iter().filter(|coordinate| !self.added.contains(coordinate)
            && self.before.as_ref().is_none_or(|data| !data.tiles.contains_key(&layer_core::raster::TileKey { plane: self.plane, coordinate: *coordinate }))).collect()
    }
    fn admits(&mut self, contact: impl Iterator<Item = Dab>) -> bool {
        if self.free >= self.whole() { return true; }
        let fresh: std::collections::BTreeSet<_> = contact.flat_map(|dab| self.fresh_tiles(dab)).collect();
        if fresh.len() > self.free { self.refused = true; return false; }
        self.free -= fresh.len();
        self.added.extend(fresh);
        true
    }
    fn bound_with_free(&self, before: &layer_core::raster::RasterRevision, free: usize) -> usize {
        if free >= self.whole() { return self.whole(); }
        before.tile_bound(self.whole()).saturating_add(self.added.len()).min(self.whole())
    }
    fn bound(&self, before: &layer_core::raster::RasterRevision) -> usize {
        self.bound_with_free(before, self.free)
    }
}

#[derive(Clone)]
struct ContactSettings {
    brush: BrushSnapshot,
    tool: StrokeTool,
    retouch: Option<RetouchSource>,
    clone_source: CloneSource,
    clone_generation: u64,
    paint_color: Option<layer_core::color::RgbColor>,
    pressure: PressureCurve,
    tilt: crate::TiltCurve,
    instant_feedback: InstantFeedbackConfig,
    ruler_snapping: Option<f32>,
    active_guide: layer_core::ActiveGuide,
    live_contact: Option<crate::live_edit::LiveContactMetadata>,
    display_scale: f32,
    finger_pressure_enabled: bool,
}
#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
pub(crate) enum CompletedStroke {
    Owned(Stroke),
    Shared(Arc<Stroke>),
}

impl std::ops::Deref for CompletedStroke {
    type Target = Stroke;

    fn deref(&self) -> &Stroke {
        match self {
            Self::Owned(stroke) => stroke,
            Self::Shared(stroke) => stroke,
        }
    }
}

impl CompletedStroke {
    fn make_mut(&mut self) -> &mut Stroke {
        match self {
            Self::Owned(stroke) => stroke,
            Self::Shared(stroke) => Arc::make_mut(stroke),
        }
    }
}

pub struct CanvasEngine<B: CanvasRenderer> {
    settings: ContactSettings,
    used_colors: Vec<layer_core::color::RgbColor>,
    pub recording: crate::recording::Recording,
    backend: B,
    editor: Editor,
    input: InputConsumer<PenEvent>,
    queued_contacts: VecDeque<((u64, u64), ContactSettings, Option<crate::live_edit::ProvisionalLiveContact>)>,
    ruler_overrides: Vec<(u64, layer_core::RulerConstraint)>,
    contact_settings: Option<ContactSettings>,
    view: ViewState,
    transforms: VecDeque<ViewTransform>,
    /// The live clone stroke's document offset.
    clone_stroke: Option<[f32; 2]>,
    retouch_points: Vec<layer_core::Point>,
    prepared_retouch: Option<(u64, layer_core::Revision, RetouchPreparation)>,
    builder: StrokeBuilder,
    dab_generator: DabGenerator,
    finalized_real_points: usize,
    active_stroke: Option<ActiveStroke>,
    hover_epoch: u64,
    paint_grant: frame_steps::PaintGrant,
    live_preview_grant: frame_steps::PaintGrant,
    pending_up: Option<(PenEvent, u64)>,
    frame_clock_ns: Option<u64>,
    completed_stroke: Option<CompletedStroke>,
    completed_publication: Option<layer_core::raster::RasterRevision>,
    completed_extra_publications: Vec<(SourceTarget, layer_core::raster::RasterRevision)>,
    completed_before: Option<layer_core::raster::RasterRevision>,
    completed_dab_limit: Option<(u32, u32)>,
    stamp_journal: crate::stamp_journal::StampJournal,
    recently_published_stamp: Option<StrokeId>,
    stamp_failures: Vec<String>,
    completed_clone_start: Option<CloneSource>,
    late_clone: Option<LateClone>,
    restore_rasters: Vec<(SourceTarget, layer_core::raster::RasterRevision)>,
    handed_rasters: (Option<(u64, layer_core::Revision)>, Vec<layer_core::raster::RasterRevision>),
    admitted_samples: Vec<(u64, u64, usize)>,
    ink: Option<InkMark>,
    ink_ledger: crate::ink_ledger::InkLedger,
    preview_ink: Option<InkMark>,
    ink_observed: bool,
    unsettled_strokes: VecDeque<StrokeId>,
    unpainted_tail: Option<(u64, InkMark)>,
    pending_frame: Option<PreparedFrame>,
    rebuild_completed: bool,
    estimates: corrections::Estimates,
    stroke_dabs: std::collections::BTreeMap<(StrokeId, SourceTarget), u64>,
    pending_chunk_dabs: Vec<Dab>,
    dabs: Vec<Dab>,
    batches: Vec<DabBatch>,
    liquify_preview: Vec<DabBatch>,
    transform_preview: Option<layer_render::TransformPreview>,
    transform_selection: std::sync::OnceLock<Option<layer_core::Selection>>,
    selection_display: Option<Option<layer_core::Selection>>,
    scene_preview: Option<ScenePreview>,
    next_preview_revision: layer_core::Revision,
    rebuild_all: bool,
    composite_all: bool,
    raster_dirty: bool,
    animation_origin_ns: Option<u64>,
    animation_time: f32,
    animation_seed: f32,
    effects_paused: bool,
    evaluation_context: layer_core::authored::EvaluationContext,
    metrics: EngineMetrics,
    #[cfg(any(test, feature = "bench"))]
    commit_log: std::collections::VecDeque<CommitRecord>,
    admitted_pen: bool,
    predicting_tools: Vec<ToolKind>,
    wet: wet::WetTargets,
    live_edit: crate::live_edit::LiveEditState,
}

/// Published pixels with no watercolor or wet material state, so an erase
/// can rewrite only the pages it covers instead of settling the whole layer.
fn plain_color(raster: &layer_core::raster::RasterRevision) -> bool {
    matches!(raster.try_data(), Some(Ok(data)) if data.watercolor.is_none()
        && data.tiles.keys().all(|key| key.plane == layer_core::raster::RasterPlane::Color))
}

pub(crate) fn resolve_input_brush(
    brush: &BrushSnapshot,
    pen: bool,
    exact: bool,
    guided: bool,
    tilted: bool,
    input_scale: Option<f32>,
) -> std::borrow::Cow<'_, BrushSnapshot> {
    let untilted = !tilted && brush.contact.is_some_and(|contact| contact.dry.is_some());
    let taper = brush.taper_for_input(pen || exact);
    let second_taper = brush.second_brush.as_ref().and_then(|second| {
        let taper = second.brush.taper_for_input(pen || exact);
        (taper != second.brush.taper).then_some(taper)
    });
    let scale = input_scale.map(|scale| scale.max(f32::EPSILON));
    let drop_stab = guided && brush.stabilization.strength != 0.0;
    if !untilted
        && !exact
        && !drop_stab
        && taper == brush.taper
        && second_taper.is_none()
        && scale.is_none_or(|scale| scale == brush.stabilization.input_scale)
    {
        return std::borrow::Cow::Borrowed(brush);
    }
    let mut resolved = brush.clone();
    resolved.taper = taper;
    if let Some((second, taper)) = resolved.second_brush.as_mut().zip(second_taper) {
        second.brush.taper = taper;
    }
    if untilted && let Some(contact) = &mut resolved.contact {
        contact.dry = contact.dry.map(layer_core::BrushDryMedia::without_tilt);
    }
    if exact {
        resolved.stabilization.strength = 0.0;
        resolved.stabilization.pressure_smoothing = 0.0;
    } else if guided {
        resolved.stabilization.strength = 0.0;
    }
    if let Some(scale) = scale {
        resolved.stabilization.input_scale = scale;
    }
    std::borrow::Cow::Owned(resolved)
}

#[derive(Clone, Debug)]
pub struct ScenePreview {
    pub above: layer_core::authored::OccurrenceHandle,
    pub scene: Arc<layer_core::SceneSnapshot>,
    pub full_replace: bool,
}

impl<B: CanvasRenderer> CanvasEngine<B> {
    pub fn new(
        mut backend: B,
        document: Document,
        input: InputConsumer<PenEvent>,
        view: ViewState,
        input_transform: ViewTransform,
    ) -> Result<Self, EngineError<B::Error>> {
        if backend.document_color() != document.composition().color {
            return Err(EngineError::Document(DocumentError::InvalidLayerOperation(
                "The renderer is not configured for this document's color space and precision",
            )));
        }
        backend
            .resize_surface(view.width_px, view.height_px)
            .map_err(EngineError::Backend)?;
        let mut transforms = VecDeque::with_capacity(TRANSFORM_HISTORY);
        transforms.push_back(input_transform);
        let dab_generator = DabGenerator::new(document.composition().color.space);
        let evaluation_context = document.output().context.clone();
        backend.seed_evaluation_context(evaluation_context.clone());
        Ok(Self {
            settings: ContactSettings {
                brush: BrushSnapshot::default(), tool: StrokeTool::Brush, retouch: None,
                clone_source: CloneSource::default(), clone_generation: 0, paint_color: None,
                pressure: PressureCurve::default(), tilt: crate::TiltCurve::default(), instant_feedback: InstantFeedbackConfig::default(), ruler_snapping: Some(12.), active_guide: layer_core::ActiveGuide::Auto, live_contact: None,
                display_scale: 1.0, finger_pressure_enabled: false,
            },
            used_colors: Vec::new(),
            recording: Default::default(),
            backend,
            editor: Editor::new(document),
            input,
            queued_contacts: VecDeque::new(),
            ruler_overrides: Vec::new(),
            contact_settings: None,
            view,
            transforms,
            clone_stroke: None,
            retouch_points: Vec::new(),
            prepared_retouch: None,
            builder: StrokeBuilder::with_capacity(STROKE_POINT_CAPACITY),
            dab_generator,
            finalized_real_points: 0,
            active_stroke: None,
            hover_epoch: 0,
            paint_grant: frame_steps::PaintGrant::default(),
            live_preview_grant: frame_steps::PaintGrant::live_preview(),
            pending_up: None,
            frame_clock_ns: None,
            completed_stroke: None,
            completed_publication: None,
            completed_extra_publications: Vec::new(),
            completed_before: None,
            completed_dab_limit: None,
            stamp_journal: crate::stamp_journal::StampJournal::new(),
            recently_published_stamp: None,
            stamp_failures: Vec::new(),
            completed_clone_start: None,
            late_clone: None,
            restore_rasters: Vec::new(),
            handed_rasters: Default::default(),
            admitted_samples: Vec::new(),
            ink: None,
            ink_ledger: Default::default(),
            preview_ink: None,
            ink_observed: false,
            unsettled_strokes: VecDeque::new(),
            unpainted_tail: None,
            pending_frame: None,
            rebuild_completed: false,
            estimates: Default::default(),
            stroke_dabs: Default::default(),
            pending_chunk_dabs: Vec::with_capacity(MAX_SMUDGE_DABS_PER_BATCH),
            dabs: Vec::with_capacity(DAB_CAPACITY),
            batches: Vec::with_capacity(BATCH_CAPACITY),
            liquify_preview: Vec::new(),
            transform_preview: None,
            transform_selection: Default::default(),
            selection_display: None,
            scene_preview: None,
            next_preview_revision: layer_core::Revision::MAX,
            rebuild_all: true,
            composite_all: true,
            raster_dirty: false,
            animation_origin_ns: None,
            animation_time: evaluation_context.elapsed,
            animation_seed: evaluation_context.elapsed,
            effects_paused: false,
            evaluation_context,
            metrics: EngineMetrics::default(),
            #[cfg(any(test, feature = "bench"))]
            commit_log: std::collections::VecDeque::with_capacity(COMMIT_LOG_LEN),
            admitted_pen: false,
            predicting_tools: Vec::new(),
            wet: Default::default(),
            live_edit: crate::live_edit::LiveEditState::default(),
        })
    }

    /// Time of the last successfully submitted document frame, frozen when
    /// capturing an export so animated filters match that revision's view.
    pub fn animation_time(&self) -> f32 {
        self.animation_time
    }

    pub fn document(&self) -> &Document {
        self.editor.document()
    }

    pub fn import_layers_edit(
        &self,
        source: &layer_core::SceneSnapshot,
        roots: &[layer_core::OccurrenceHandle],
        parent: Option<layer_core::OccurrenceHandle>,
        index: usize,
        delta: [i64; 2],
    ) -> Result<(Edit, Vec<layer_core::OccurrenceHandle>), DocumentError> {
        self.editor.import_layers_edit(source, roots, parent, index, delta)
    }

    pub fn paste_vector_items_edit(
        &self,
        source: &layer_core::authored::vector::VectorObject,
        ids: &std::collections::BTreeSet<layer_core::authored::vector::ItemId>,
        target: layer_core::OccurrenceHandle,
        affine: Option<layer_core::authored::Affine64>,
    ) -> Result<(Edit, std::collections::BTreeSet<layer_core::authored::vector::ItemId>), DocumentError> {
        self.editor.paste_vector_items_edit(source, ids, target, affine)
    }

    pub fn raster_edit_pending(&self) -> bool {
        self.rebuild_completed
            || self.backend.has_pending_submission()
            || self.stamp_journal.has_unpublished()
            || self.live_edit.settle_pending()
            || self.batches.iter().any(|batch| {
                matches!(batch.kind, DabBatchKind::RasterOperation(_))
                    || self.pending_frame.is_some() && batch.stroke_end
            })
    }

    pub fn session_capture_pending(&self) -> bool {
        self.editor.has_unpublished_rasters()
            || self.live_edit.settle_pending()
            || self.batches.iter().any(|batch| {
                matches!(batch.kind, DabBatchKind::RasterOperation(_))
                    || (!batch.style.is_stamp() && batch.stroke_end)
            })
    }

    pub fn capture_artwork(&self, session_generation: u64) -> Result<layer_core::authored::ArtworkCapture, DocumentError> {
        if self.raster_edit_pending() {
            return Err(DocumentError::InvalidLayerOperation("Wait for the preceding raster edit"));
        }
        self.editor.capture(session_generation, self.evaluation_context.clone())
    }

    pub fn capture_session(&self, session_generation: u64) -> Result<layer_core::package::session::EditorCapture, DocumentError> {
        let Self {editor,settings:_,used_colors:_,recording:_,backend:_,input:_,queued_contacts:_,ruler_overrides:_,contact_settings:_,
            view:_,transforms:_,clone_stroke:_,retouch_points:_,prepared_retouch:_,builder:_,dab_generator:_,
            finalized_real_points:_,active_stroke:_,hover_epoch:_,paint_grant:_,live_preview_grant:_,pending_up:_,frame_clock_ns:_,completed_stroke:_,completed_publication:_,completed_extra_publications:_,completed_before:_,
            completed_dab_limit:_,stamp_journal:_,recently_published_stamp:_,stamp_failures:_,completed_clone_start:_,late_clone:_,restore_rasters:_,handed_rasters:_,admitted_samples:_,ink:_,ink_ledger:_,preview_ink:_,ink_observed:_,unsettled_strokes:_,unpainted_tail:_,pending_frame:_,rebuild_completed:_,estimates:_,stroke_dabs:_,
            pending_chunk_dabs:_,dabs:_,batches:_,liquify_preview:_,transform_preview:_,transform_selection:_,selection_display:_,
            scene_preview:_,next_preview_revision:_,rebuild_all:_,composite_all:_,raster_dirty:_,animation_origin_ns:_,animation_time:_,
            animation_seed:_,effects_paused:_,evaluation_context:_,metrics:_,#[cfg(any(test, feature = "bench"))] commit_log:_,admitted_pen:_,predicting_tools:_,wet:_,live_edit:_}=self;
        if self.session_capture_pending() {
            return Err(DocumentError::InvalidLayerOperation("Wait for the preceding raster edit"));
        }
        let artwork = editor.capture(session_generation, self.evaluation_context.clone())?;
        editor.capture_session(artwork)
    }

    pub fn restore_editor(&mut self, editor: Editor) -> Result<(), DocumentError> {
        if self.has_pending_input() || self.has_active_stroke() || self.pending_frame.is_some()
            || !self.batches.is_empty() || self.rebuild_completed || self.raster_dirty
            || self.stamp_journal.has_unpublished() || self.live_edit.settle_pending()
        {
            return Err(DocumentError::InvalidLayerOperation("Finish the current operation before restoring a session"));
        }
        if editor.document() != self.document() {
            return Err(DocumentError::InvalidLayerOperation("The restored session does not match the prepared drawing"));
        }
        self.editor = editor;
        self.release_completed_stroke();
        self.invalidate_live_edit();
        self.clear_provisional_contacts();
        self.recently_published_stamp = None;
        self.stamp_failures.clear();
        self.stamp_journal.clear();
        Ok(())
    }

    pub fn scene_snapshot(&self) -> Arc<layer_core::SceneSnapshot> {
        let mut context = self.evaluation_context.clone();
        context.retain_effects(&self.document().artwork);
        self.document().snapshot_with_context(context)
    }

    pub fn retained_images(&self) -> Vec<layer_core::Image> {
        self.editor.retained_images()
    }

    pub fn checkpoint(&self) -> u64 {
        self.editor.checkpoint()
    }

    pub fn history_reaches(&self, checkpoint: u64) -> bool {
        self.editor.history_reaches(checkpoint)
    }

    pub fn history_contains(&self, checkpoint: u64) -> bool {
        self.editor.history_contains(checkpoint)
    }

    pub fn view(&self) -> ViewState {
        self.view
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }

    pub fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    pub fn prepare_context(&mut self, context: layer_render::PreparationContext) {
        let brush = self.brush().clone();
        self.backend.prepare_context(self.editor.document(), &brush, context);
    }

    pub fn retained_tiles(&self) -> layer_core::raster_storage::RetainedTiles {
        self.editor.retained_tiles()
    }

    /// Normal tab parking waits for submission, unlike device-failure recovery.
    pub fn can_park(&self) -> bool {
        !self.has_pending_input() && !self.has_active_stroke() && !self.has_pending_document_edits() && !self.wet_refresh_pending()
    }

    pub fn release_idle_buffers(&mut self) {
        if !self.can_park() { return; }
        self.editor.flush_memory();
        self.builder = StrokeBuilder::with_capacity(0);
        self.builder.record_sample_times(self.ink_observed);
        self.dabs = Vec::new();
        self.batches = Vec::new();
        self.pending_chunk_dabs = Vec::new();
        self.release_completed_stroke();
        self.invalidate_live_edit();
    }

    pub fn replace_document_idle(&mut self, document: Document) {
        self.editor = Editor::new(document);
        self.queued_contacts.clear();
        self.ruler_overrides.clear();
        self.contact_settings = None;
        self.clone_stroke = None;
        self.retouch_points.clear();
        self.prepared_retouch = None;
        self.active_stroke = None;
        self.pending_up = None;
        self.completed_stroke = None;
        self.completed_publication = None;
        self.completed_before = None;
        self.completed_dab_limit = None;
        self.pending_frame = None;
        self.stroke_dabs.clear();
        self.pending_chunk_dabs.clear();
        self.dabs.clear();
        self.batches.clear();
        self.liquify_preview.clear();
        self.transform_preview = None;
        self.transform_selection = std::sync::OnceLock::new();
        self.selection_display = None;
        self.scene_preview = None;
        self.wet = wet::WetTargets::default();
        self.live_edit = self.live_edit.cleared();
        self.release_idle_buffers();
    }

    /// Replace GPU state while retaining committed raster roots and history.
    /// Prepare sources and resize before adoption; failure leaves live input intact.
    /// The active builder and queued samples survive; completed history restores
    /// immutable rasters without replaying historical strokes.
    pub fn replace_backend(&mut self, mut backend: B) -> Result<B, EngineError<B::Error>> {
        self.clear_liquify_preview();
        self.invalidate_live_edit();
        if backend.document_color() != self.editor.document().composition().color {
            return Err(EngineError::Document(DocumentError::InvalidLayerOperation(
                "The replacement renderer is not configured for this document's color space and precision",
            )));
        }
        if self.pending_frame.is_some() && (self.backend.has_pending_submission()
            || self.batches.iter().any(|batch| batch.kind!=DabBatchKind::Preview)) {
            return Err(EngineError::Document(DocumentError::InvalidLayerOperation(
                "Raster restoration is busy; retry renderer replacement",
            )));
        }
        backend
            .resize_surface(self.view.width_px, self.view.height_px)
            .map_err(EngineError::Backend)?;
        backend.seed_evaluation_context(self.evaluation_context.clone());
        self.editor.discard_liquify_maps();
        if let Some(active) = &mut self.active_stroke && let Some(context) = &mut active.style.liquify {
            let context = Arc::make_mut(context);
            context.field = None;
            context.original = context.current.clone();
        }
        self.restore_rasters.clear();
        self.renderer_stopped();
        if !backend.resume_retained(self.editor.document()) {
            self.rebuild_all = true;
            self.composite_all = true;
        }
        self.prepared_retouch = None;
        backend.adopt_committed_pages(&mut self.backend);
        if let Some(hertz) = self.display_rate() { backend.set_display_rate(hertz); }
        if let Some(evaporation) = self.wet.evaporation { backend.set_watercolor_evaporation(evaporation); }
        self.pending_frame=None;
        Ok(std::mem::replace(&mut self.backend, backend))
    }

    pub fn metrics(&self) -> EngineMetrics {
        self.metrics
    }

    #[cfg(any(test, feature = "bench"))]
    pub fn commit_log(&self) -> &std::collections::VecDeque<CommitRecord> {
        &self.commit_log
    }

    #[cfg(any(test, feature = "bench"))]
    fn log_commit(&mut self, stroke: StrokeId) {
        if self.commit_log.len() == COMMIT_LOG_LEN {
            self.commit_log.pop_front();
        }
        self.commit_log.push_back(CommitRecord { ordinal: self.metrics.committed_strokes, stroke, input_events: self.metrics.input_events });
    }

    pub fn can_undo(&self) -> bool {
        self.editor.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.editor.can_redo()
    }

    pub fn undo_len(&self) -> usize {
        self.editor.undo_len()
    }

    pub fn redo_len(&self) -> usize {
        self.editor.redo_len()
    }

    pub fn set_stamp_display(&mut self, display: layer_render::StampDisplay) {
        if display.is_empty() && !self.stamp_journal.has_unpublished() {
            self.recently_published_stamp = None;
        }
        self.backend.set_stamp_display(display);
    }

    pub fn take_stamp_failures(&mut self) -> Vec<String> {
        std::mem::take(&mut self.stamp_failures)
    }

    pub fn stamp_display_chain(&self) -> (Option<StrokeId>, Option<StrokeId>) {
        (
            self.recently_published_stamp,
            self.stamp_journal.pending_stroke_id(),
        )
    }

    pub fn poll_stamp_publication(&mut self) -> Result<bool, EngineError<B::Error>> {
        let published = self.publish_ready_stamp_head()?;
        let promoted = self.poll_pending_live_original();
        Ok(published || promoted)
    }

    pub fn raster_backing_pending(&self) -> bool {
        self.pending_up.is_some()
            || self.pending_frame.is_some()
            || self.backend.has_pending_submission()
            || self.stamp_journal.has_unpublished()
            || self.live_edit.settle_pending()
            || self.batches.iter().any(raster_edit_batch)
    }

    pub fn set_live_contact(&mut self, contact: Option<crate::live_edit::LiveContactMetadata>) {
        self.settings.live_contact = contact;
    }

    fn latest_provisional_contact(&self) -> Option<&crate::live_edit::ProvisionalLiveContact> {
        self.queued_contacts
            .iter()
            .rev()
            .find_map(|(_, _, p)| p.as_ref())
            .or_else(|| self.active_stroke.as_ref().and_then(|a| a.live_provisional.as_ref()))
    }

    fn provisional_generation_for_down(&self, down_key: (u64, u64)) -> Option<u64> {
        self.queued_contacts
            .iter()
            .find_map(|(key, _, p)| (*key == down_key).then_some(p.as_ref()?.target_generation))
    }

    fn clear_provisional_contacts(&mut self) {
        if let Some(active) = self.active_stroke.as_mut() {
            active.live_provisional = None;
        }
        for (_, _, provisional) in &mut self.queued_contacts {
            *provisional = None;
        }
    }

    fn invalidate_all_provisional_contacts(&mut self, notify: bool) {
        if let Some(target_gen) = self.active_stroke.as_mut().and_then(|active| {
            let provisional = active.live_provisional.as_mut()?;
            provisional.invalidated = true;
            Some(provisional.target_generation)
        }) {
            self.live_edit.fail_settles_for(target_gen, notify);
        }
        for index in 0..self.queued_contacts.len() {
            if let Some(provisional) = self.queued_contacts[index].2.as_mut() {
                provisional.invalidated = true;
                let target_gen = provisional.target_generation;
                self.live_edit.fail_settles_for(target_gen, notify);
            }
        }
        self.live_edit.invalidate_pending_original(notify);
    }

    pub fn live_edit_status(&self) -> crate::live_edit::LiveEditStatus {
        self.live_edit.status(self.latest_provisional_contact())
    }

    pub fn live_edit_too_long_generation(&self) -> Option<u64> {
        self.live_edit
            .too_long_generation(self.latest_provisional_contact())
    }

    pub fn live_edit_target(&self) -> Option<(u64, SourceTarget)> {
        if self.latest_provisional_contact().is_some() {
            return None;
        }
        self.live_edit
            .editable
            .as_ref()
            .filter(|e| self.live_edit.contact_generation_valid(&e.contact))
            .map(|e| (e.target_generation, e.target))
    }

    pub fn live_edit_preset_id(&self) -> Option<u32> {
        self.live_edit
            .active_preset_id(self.latest_provisional_contact())
    }

    pub fn live_edit_accepted_brush(&self) -> Option<&BrushSnapshot> {
        self.live_edit
            .accepted_brush(self.latest_provisional_contact())
    }

    pub fn live_edit_settle_pending(&self) -> bool {
        self.live_edit.settle_pending()
    }

    pub fn live_edit_work_pending(&self) -> bool {
        self.live_edit.has_work_to_submit()
            || self.live_edit.split.is_some()
            || (self.pending_frame.is_some() && self.live_edit.frame_tag.is_some())
    }

    pub fn live_edit_preview_active(&self) -> bool {
        self.live_edit.active_preview.is_some() || self.live_edit.split.is_some()
    }

    pub fn take_live_edit_notices(&mut self) -> Vec<crate::live_edit::LiveEditNotice> {
        self.live_edit.notices.drain(..).collect()
    }

    pub fn take_live_edit_dab_job(&mut self) -> Option<crate::live_edit::LiveEditDabJob> {
        if self.live_edit.split.as_ref().is_some_and(|split| split.final_sent && split.waiting.is_some()) {
            self.poll_live_edit_outcomes();
        }
        self.live_edit.pending_dab_job.take()
    }

    fn expand_live_edit_dabs(
        &self, target: SourceTarget, style: &mut DabStyle, dabs: Vec<Dab>, bounds: Rect, max_dabs: usize,
    ) -> Result<(Vec<Dab>, Rect), crate::live_edit::LiveEditNotice> {
        let mixed = style.stamp_wet_mix() && !target.is_coverage();
        let copies = crate::symmetry::placed_copies(style);
        if !mixed && copies == 1 {
            return Ok((dabs, bounds));
        }
        let mut expanded = if mixed {
            frame_steps::WetPending::default().push(style, &dabs, self.editor.document().target_extent(target), true)
        } else { dabs };
        if expanded.len() * copies > max_dabs {
            return Err(crate::live_edit::LiveEditNotice::TooManyDabs);
        }
        if copies > 1 {
            let mut placed = Vec::with_capacity(expanded.len() * copies);
            crate::symmetry::place(style, &expanded, &mut placed);
            expanded = placed;
        }
        let bounds = damage_for_dabs(&expanded);
        Ok((expanded, bounds))
    }

    pub fn complete_live_edit_dab_job(
        &mut self,
        job_id: u64,
        output: crate::live_edit::LiveEditDabOutput,
    ) -> bool {
        use crate::live_edit::{LiveEditNotice, admit_live_replacement, is_authorized};
        let dabs_result = output.0;
        if self.live_edit.in_flight_settle.as_ref().is_some_and(|(id, _)| *id == job_id) {
            let (_, prep) = self.live_edit.in_flight_settle.take().unwrap();
            let valid = self
                .live_edit
                .editable
                .as_ref()
                .is_some_and(|e| e.target_generation == prep.target_generation);
            if !valid {
                return false;
            }
            self.live_edit.prepared_settle = Some((prep, crate::live_edit::LiveEditDabOutput(dabs_result)));
            return true;
        }
        if let Some(preview) = self.live_edit.active_preview.as_mut().filter(|p| p.pending_job_id == Some(job_id)) {
            let (target_generation, style) = (preview.target_generation, preview.pending_style.take());
            preview.pending_job_id = None;
            let editable = self.live_edit.editable.as_ref().filter(|e| is_authorized(&self.editor, e, target_generation));
            let Some((mut style, target)) = style.zip(editable.map(|e| e.target)) else {
                self.cancel_live_edit_preview(None);
                return true;
            };
            let dabs_result = dabs_result.and_then(|(dabs, bounds)| {
                self.expand_live_edit_dabs(target, &mut style, dabs, bounds, crate::live_edit::LIVE_PREVIEW_MAX_DABS)
            });
            let fallback = match &dabs_result {
                Err(LiveEditNotice::TooManyDabs) => true,
                Err(_) => false,
                Ok((dabs, _)) => self.live_edit.editable.as_ref().is_some_and(|editable| {
                    admit_live_replacement(self.editor.document(), editable, &style, dabs).is_err()
                }),
            };
            if fallback {
                self.live_edit.fall_back_on_release();
                return true;
            }
            match dabs_result {
                Ok((dabs, bounds)) => {
                    if let Some(preview) = self.live_edit.active_preview.as_mut() {
                        #[cfg_attr(target_arch="wasm32",expect(clippy::arc_with_non_send_sync,reason="Shared single-threaded Wasm ownership preserves the native Arc contract"))]
                        let prepared = Arc::new((style, dabs, bounds));
                        (preview.prepared, preview.visible_bounds, preview.needs_submit) = (Some(prepared), bounds, true);
                    }
                }
                Err(notice) => {
                    self.live_edit.notices.push_back(notice);
                    self.cancel_live_edit_preview(None);
                }
            }
            return true;
        }
        false
    }

    pub fn invalidate_live_edit_generation(&mut self, min_contact_generation: u64) {
        self.live_edit.min_contact_generation =
            self.live_edit.min_contact_generation.max(min_contact_generation);
        self.invalidate_live_edit();
    }

    fn retire_previous_live_target(&mut self, before_generation: Option<u64>) {
        let previous = |generation: u64| before_generation.is_none_or(|gen_id| generation < gen_id);
        if self.live_edit.active_preview.as_ref().is_some_and(|p| previous(p.target_generation))
            || self.live_edit.split.as_ref().is_some_and(|split| previous(split.target_generation))
        {
            self.cancel_live_edit_preview(None);
        }
        self.live_edit.too_long_generation = None;
        if let Some(pending) = self.live_edit.pending_original.as_mut()
            && before_generation.is_none_or(|gen_id| pending.target_generation < gen_id)
        {
            pending.invalidated = true;
            let target_gen = pending.target_generation;
            self.live_edit.fail_settles_for(target_gen, false);
        }
        if self
            .live_edit
            .editable
            .as_ref()
            .is_some_and(|e| before_generation.is_none_or(|gen_id| e.target_generation < gen_id))
            && let Some(editable) = self.live_edit.editable.take()
        {
            let target_gen = editable.target_generation;
            let had_transient = self.live_edit.transient_scene.take().is_some();
            self.live_edit.fail_settles_for(target_gen, false);
            if had_transient {
                let attempt = self.live_edit.next_attempt_id();
                self.live_edit.pending_restore =
                    Some((editable.target, editable.last_good_revision, attempt));
            }
        }
    }

    pub fn invalidate_live_edit(&mut self) {
        self.cancel_live_edit_preview(None);
        self.invalidate_all_provisional_contacts(true);
        self.live_edit.too_long_generation = None;
        if let Some(editable) = self.live_edit.editable.take() {
            let target_gen = editable.target_generation;
            let had_transient = self.live_edit.transient_scene.take().is_some();
            let mut discarded_settle = false;
            let mut needs_restore = false;
            let mut withdrew_settle = false;
            if let Some(settle) = self.live_edit.active_settle.take() {
                discarded_settle = true;
                withdrew_settle = self.withdraw_live_edit_attempt(
                    settle.attempt,
                    editable.target,
                    Some(editable.before.identity()),
                );
                let _ = settle.publication.fail(
                    layer_core::raster::RasterFailure::Stopped(
                        "Live stroke edit invalidated".into(),
                    ),
                );
                if settle.stage != crate::live_edit::AttemptStage::Queued {
                    self.backend.cancel_active_stamp(editable.target, settle.attempt);
                    needs_restore = true;
                } else {
                    needs_restore |= settle.had_transient_before;
                }
            }
            let prev_accepted = self.live_edit.accepted_settles.len();
            let had_prep = self.live_edit.in_flight_settle.as_ref().is_some_and(|(_, s)| s.target_generation == target_gen)
                || self.live_edit.prepared_settle.as_ref().is_some_and(|(s, _)| s.target_generation == target_gen);
            self.live_edit.fail_settles_for(target_gen, false);
            discarded_settle |= had_prep || self.live_edit.accepted_settles.len() != prev_accepted;
            if discarded_settle {
                self.live_edit
                    .notices
                    .push_back(crate::live_edit::LiveEditNotice::CouldNotRedraw);
            }
            if needs_restore || (had_transient && !withdrew_settle) {
                let attempt = self.live_edit.next_attempt_id();
                self.live_edit.pending_restore =
                    Some((editable.target, editable.last_good_revision, attempt));
            }
        }
        self.live_edit.transient_scene = None;
    }

    fn withdraw_live_edit_attempt(
        &mut self,
        attempt: StrokeId,
        target: SourceTarget,
        before: Option<layer_core::raster::RasterIdentity>,
    ) -> bool {
        let withdrew_batches =
            layer_render::withdraw_stroke(&mut self.batches, &mut self.dabs, attempt, false);
        let matches_tag = self
            .live_edit
            .frame_tag
            .is_some_and(|tag| tag.attempt == attempt);
        if matches_tag {
            self.live_edit.frame_tag = None;
        }
        if withdrew_batches || matches_tag {
            let before_id = before.or_else(|| {
                self.live_edit
                    .editable
                    .as_ref()
                    .map(|e| e.before.identity())
            });
            if let Some(before_id) = before_id {
                self.restore_rasters
                    .retain(|(t, r)| *t != target || r.identity() != before_id);
            }
            if self.batches.is_empty() && self.restore_rasters.is_empty() {
                self.pending_frame = None;
            } else if self.pending_frame.is_some() {
                let (steps, live_work) = self.plan_frame_steps();
                let frame = self.pending_frame.as_mut().unwrap();
                frame.steps = steps;
                frame.live_work = live_work;
            }
            true
        } else {
            false
        }
    }

    pub fn cancel_live_edit_preview(&mut self, gesture_id: Option<u64>) {
        let owned = |id: u64| gesture_id.is_none_or(|gesture| gesture == id);
        let active = self.live_edit.active_preview.as_ref().filter(|p| owned(p.gesture_id)).map(|p| p.attempt);
        let split = self.live_edit.split.as_ref().filter(|split| {
            owned(split.gesture_id) || split.waiting.as_ref().is_some_and(|(_, id, _)| owned(*id))
        });
        if active.is_none() && split.is_none() {
            return;
        }
        let shown = self.live_edit.transient_scene.as_ref().and_then(|t| t.shown.as_ref()).map(|shown| shown.frame);
        let fence = [active, split.map(|split| split.frame.attempt), shown.map(|frame| frame.attempt)].into_iter().flatten().max();
        let target = self.live_edit.editable.as_ref().map(|e| e.target).or(split.map(|split| split.frame.target)).or(shown.map(|frame| frame.target));
        self.release_live_split();
        self.release_live_edit_preview();
        if let Some((fence, target)) = fence.zip(target) {
            self.backend.cancel_active_stamp(target, fence);
        }
        if !self.live_edit.settle_pending() {
            self.live_edit.restore_last_good();
        }
    }

    fn release_live_split(&mut self) -> Option<crate::live_edit::SplitPreview> {
        let split = self.live_edit.split.take()?;
        self.withdraw_live_edit_attempt(split.frame.attempt, split.frame.target, None);
        self.live_edit.repair_debt = true;
        Some(split)
    }

    fn release_live_edit_preview(&mut self) {
        let Some(preview) = self.live_edit.active_preview.take() else {
            return;
        };
        self.live_edit.pending_dab_job.take_if(|job| preview.pending_job_id == Some(job.id));
        if let Some(target) = self.live_edit.editable.as_ref().map(|e| e.target).or_else(|| self.live_edit.frame_tag.map(|tag| tag.target)) {
            self.withdraw_live_edit_attempt(preview.attempt, target, None);
        }
        if self.live_edit.active_settle.is_none() {
            self.live_edit.transient_scene.take_if(|transient| transient.shown.is_none());
        }
    }

    pub fn preview_last_stroke(
        &mut self,
        gesture_id: u64,
        edit: crate::live_edit::LiveBrushEdit,
    ) -> crate::live_edit::LiveEditSubmitResult {
        use crate::live_edit::{ActiveLivePreview, LiveEditNotice, LiveEditSubmitResult, is_authorized};
        let blocked = self.live_edit.split.is_none()
            && (self.stamp_journal.has_unpublished()
                || self.editor.has_unpublished_rasters()
                || self.live_edit.pending_original.is_some()
                || self.live_edit.settle_pending()
                || self.latest_provisional_contact().is_some());
        let target_generation = if blocked {
            self.live_edit.active_target_generation(self.latest_provisional_contact())
        } else {
            let split = self.live_edit.split.as_ref().map(|split| split.target_generation);
            split.or(self.live_edit.editable.as_ref().map(|e| e.target_generation))
        };
        let Some(target_generation) = target_generation else {
            return if !blocked && self.live_edit.too_long_generation(None).is_some() {
                LiveEditSubmitResult::Declined(LiveEditNotice::TooLong)
            } else {
                LiveEditSubmitResult::NoTarget
            };
        };
        if !blocked && !self.live_edit.editable.as_ref().is_some_and(|e| is_authorized(&self.editor, e, target_generation)) {
            self.invalidate_live_edit();
            return LiveEditSubmitResult::NoTarget;
        }
        if let Some(split) = self.live_edit.split.as_mut() {
            split.waiting = Some((target_generation, gesture_id, edit));
            return LiveEditSubmitResult::Accepted;
        }
        let visible_bounds = self.live_edit.editable.as_ref().filter(|_| !blocked).map_or(Rect::EMPTY, |e| e.current_visible_bounds);
        let (pending_edit, brush, job) = if blocked {
            (Some(edit), None, None)
        } else {
            let brush = self.live_edit.editable.as_ref().and_then(|e| edit.apply(e.accepted_brush()));
            let Some((brush, job)) = brush.and_then(|brush| self.queue_live_preview_job(target_generation, &brush).map(|job| (brush, job))) else {
                return LiveEditSubmitResult::Declined(LiveEditNotice::CouldNotRedraw);
            };
            self.release_live_edit_preview();
            (None, Some(brush), Some(job))
        };
        let (attempt, candidate) = (self.live_edit.next_attempt_id(), self.live_edit.next_candidate_id());
        self.live_edit.active_preview = Some(ActiveLivePreview {
            target_generation,
            gesture_id,
            attempt,
            candidate,
            pending_edit,
            brush,
            pending_job_id: job.as_ref().map(|(id, _)| *id),
            pending_style: job.map(|(_, style)| style),
            visible_bounds,
            needs_submit: blocked,
            ..Default::default()
        });
        LiveEditSubmitResult::Accepted
    }

    fn queue_live_preview_job(&mut self, target_generation: u64, brush: &BrushSnapshot) -> Option<(u64, DabStyle)> {
        let editable = self.live_edit.editable.as_ref()?;
        let (brush, style) = crate::live_edit::resolve_live_brush_and_style(&self.backend, self.editor.document(), editable, brush)?;
        let (stroke, live_holds, seed_stroke_id) = (Arc::clone(&editable.stroke), Arc::clone(&editable.live_holds), editable.seed_stroke_id);
        let space = self.editor.document().composition().color.space;
        let id = self.live_edit.next_dab_job_id();
        let max_dabs = crate::live_edit::LIVE_PREVIEW_MAX_DABS;
        self.live_edit.pending_dab_job = Some(crate::live_edit::LiveEditDabJob { id, target_generation, is_settle: false, stroke, live_holds, seed_stroke_id, brush, space, max_dabs });
        Some((id, style))
    }

    pub fn settle_last_stroke(
        &mut self,
        edit: crate::live_edit::LiveBrushEdit,
    ) -> crate::live_edit::LiveEditSubmitResult {
        use crate::live_edit::{
            AcceptedLiveSettle, LiveEditNotice, LiveEditSubmitResult, MAX_ACCEPTED_SETTLES,
            is_authorized,
        };
        if let Some(split) = self.release_live_split() {
            self.backend.cancel_active_stamp(split.frame.target, split.frame.attempt);
        }
        self.release_live_edit_preview();
        let latest_provisional = self.latest_provisional_contact();
        let Some(target_generation) = self.live_edit.active_target_generation(latest_provisional)
        else {
            return if self.live_edit.too_long_generation(latest_provisional).is_some() {
                LiveEditSubmitResult::Declined(LiveEditNotice::TooLong)
            } else {
                LiveEditSubmitResult::NoTarget
            };
        };
        let queued_settles = self.live_edit.accepted_settles.len()
            + usize::from(self.live_edit.in_flight_settle.is_some())
            + usize::from(self.live_edit.prepared_settle.is_some());
        if queued_settles >= MAX_ACCEPTED_SETTLES {
            self.live_edit.notices.push_back(LiveEditNotice::QueueFull);
            return LiveEditSubmitResult::Declined(LiveEditNotice::QueueFull);
        }
        if let Some(editable) = self.live_edit.editable.as_ref()
            && editable.target_generation == target_generation
            && !self.live_edit.settle_pending()
            && !self.stamp_journal.has_unpublished()
            && !self.editor.has_unpublished_rasters()
            && !is_authorized(&self.editor, editable, target_generation)
        {
            self.invalidate_live_edit();
            return LiveEditSubmitResult::NoTarget;
        }
        self.live_edit.accepted_settles.push_back(AcceptedLiveSettle {
            target_generation,
            edit,
        });
        self.advance_live_edit_dab_jobs();
        LiveEditSubmitResult::Accepted
    }

    pub fn has_active_stroke(&self) -> bool {
        self.active_stroke.is_some()
    }
    pub fn take_admitted_pen(&mut self) -> bool { std::mem::take(&mut self.admitted_pen) }

    pub fn brush(&self) -> &BrushSnapshot {
        self.active_stroke
            .as_ref()
            .map_or(&self.settings.brush, |active| &active.brush)
    }

    /// Optional source definition, captured alongside the brush at contact down.
    /// It is metadata for completed artwork, never a display RGB approximation.
    pub fn set_paint_color(&mut self, color: layer_core::color::RgbColor) {
        self.settings.paint_color = Some(color);
    }
    pub fn take_used_colors(&mut self) -> impl Iterator<Item = layer_core::color::RgbColor> + '_ {
        self.used_colors.drain(..)
    }

    /// Editable configuration for the next stroke, independent of an active
    /// stroke's immutable snapshot. UI edits must not restore old stroke values.
    pub fn configured_brush(&self) -> &BrushSnapshot {
        &self.settings.brush
    }

    /// Cursor-only evaluation at current input, sharing the live stroke's
    /// pressure curve, sensors and random sequence. No paint is submitted.
    pub fn cursor_contacts(
        &self,
        event: PenEvent,
        hover: &mut DabGenerator,
        hover_start_ns: u64,
    ) -> Vec<Dab> {
        let mut point = crate::input::calibrated_stroke_point(
            event,
            *self.transforms.back().unwrap(),
            self.pressure_for_event(event).clone(),
            self.tilt_for_event(event),
            hover_start_ns,
        );
        let ruler = self.active_stroke.as_ref().map_or_else(
            || {
                self.settings.ruler_snapping.and_then(|reach| {
                    layer_core::choose_ruler(self.document().working_rulers_for(self.settings.active_guide), point.position, reach, None)
                })
            },
            |active| active.ruler,
        );
        if let Some(ruler) = ruler {
            point.position = ruler.project(point.position);
        }
        let offset = self.stroke_space_offset(&event);
        // Stroke dynamics run in layer-local coordinates; outlines are returned
        // in document coordinates, including for translated layers.
        point.position.x -= offset.x;
        point.position.y -= offset.y;
        let mut contacts = if self.active_stroke.is_some() {
            point.elapsed_micros = self
                .builder
                .elapsed_micros_at(event.timestamp_ns)
                .unwrap_or(0);
            let mut preview = self.dab_generator.preview();
            let mut ignored = Vec::new();
            for &sample in &self.builder.real_points()[self.finalized_real_points..] {
                preview.append(sample, self.brush(), &mut ignored);
            }
            preview.cursor_contacts(point, self.brush())
        } else {
            // Hovering pens report zero pressure; show the nominal footprint.
            point.pressure = 1.0;
            hover.sync_hover_epoch(self.hover_epoch);
            hover.set_space(self.document().composition().color.space);
            hover.set_barrel_twist(event.flags.contains(SampleFlags::BARREL_TWIST));
            let brush = self.input_brush(&event);
            hover.cursor_seed(self.document().next_stroke_id(), &brush);
            hover.hover_cursor_contacts(
                point,
                &brush,
                event.surface_position,
                self.transforms.back().unwrap().surface_to_document,
            )
        };
        for dab in &mut contacts {
            dab.center.x += offset.x;
            dab.center.y += offset.y;
        }
        contacts
    }

    pub fn allocate_coverage_handle(&mut self) -> layer_core::authored::CoverageHandle {
        self.editor.allocate_coverage_handle()
    }
    pub fn allocate_stroke_id(&mut self) -> StrokeId {
        self.editor.allocate_stroke_id()
    }
    pub fn amend_edit(&mut self, edit: Edit) -> Result<(), DocumentError> {
        self.require_renderer_color(edit.resulting_color(self.document().composition().color))?;
        self.require_edit_handed_off(&edit)?;
        let image = edit.changes_image(self.editor.document());
        self.editor.amend(edit)?;
        self.invalidate_live_edit();
        self.composite_all |= image;
        Ok(())
    }
    pub fn preview_edit(&mut self, edit: Edit) -> Result<(), DocumentError> {
        self.preview_edit_inner(edit, None)
    }
    pub fn preview_reserved_edit(&mut self, edit: Edit, reservation: layer_core::MemoryReservation) -> Result<(), DocumentError> {
        self.preview_edit_inner(edit, Some(reservation))
    }
    pub fn cancel_preview_edit(&mut self, edit: Edit) -> Result<(), DocumentError> {
        self.require_renderer_color(edit.resulting_color(self.document().composition().color))?;
        let image=edit.changes_image(self.document());
        self.editor.cancel_preview(edit)?;
        self.invalidate_live_edit();
        self.composite_all|=image;
        Ok(())
    }
    fn preview_edit_inner(&mut self, edit: Edit, reservation: Option<layer_core::MemoryReservation>) -> Result<(), DocumentError> {
        self.require_renderer_color(edit.resulting_color(self.document().composition().color))?;
        self.require_edit_handed_off(&edit)?;
        let image = edit.changes_image(self.editor.document());
        if let Some(reservation) = reservation { self.editor.preview_reserved(edit, reservation)?; }
        else { self.editor.preview(edit)?; }
        self.invalidate_live_edit();
        self.composite_all |= image;
        Ok(())
    }

    /// Show `preview` on the canvas until it is replaced or cleared. History
    /// and the document never hold it.
    pub fn set_scene_preview(&mut self, mut preview: Option<ScenePreview>) {
        if let Some(preview) = &mut preview {
            Arc::make_mut(&mut preview.scene).revision = self.next_preview_revision;
            self.next_preview_revision -= 1;
        }
        self.scene_preview = preview;
        self.composite_all = true;
    }
    pub fn has_scene_preview(&self) -> bool {
        self.scene_preview.is_some()
    }
    fn presented_scene(&self) -> layer_core::authored::SceneView<'_> {
        self.scene_preview
            .as_ref()
            .map(|preview| preview.scene.view())
            .or_else(|| self.live_edit.transient_scene.as_ref().map(|t| t.scene.view()))
            .unwrap_or_else(|| self.editor.document().scene())
    }
    pub fn set_fill_preview(&mut self,preview:Option<layer_render::FillPreview>) {
        self.backend.set_fill_preview(preview);
        self.composite_all=true;
    }
    pub fn set_fill_reveal(&mut self,reveal:Option<layer_render::FillReveal>) {
        self.backend.set_fill_reveal(reveal);
    }
    pub fn showing_drawing(&self) -> bool { self.backend.showing_drawing() }
    pub fn showing_navigator(&self) -> bool { self.backend.showing_navigator() }
    pub fn set_canvas_transition(&mut self, fade: layer_render::CanvasFade) { self.backend.set_canvas_transition(fade); }
    pub fn flush_canvas_transition(&mut self) { self.backend.flush_canvas_transition(); }
    pub fn set_reduced_motion(&mut self, reduced: bool) { self.backend.set_reduced_motion(reduced); }

    /// Current disposable transform, including its startup shader dependency.
    pub fn transform_preview(&self) -> Option<&layer_render::TransformPreview> {
        self.transform_preview.as_ref()
    }

    /// Disposable absolute pixel transform. History changes only on Apply.
    pub fn set_transform_preview(
        &mut self,
        preview: Option<layer_render::TransformPreview>,
    ) -> Result<(), DocumentError> {
        if let Some(preview) = preview.as_ref() {
            if !preview.has_unique_targets() {
                return Err(DocumentError::InvalidLayerOperation(
                    "Select an unlocked paint layer and finish the stroke",
                ));
            }
            self.require_handed_off(preview.targets.iter().map(|entry| entry.target))?;
            let mask_only = preview.targets.first().is_some_and(|entry| matches!(entry.target, SourceTarget::Coverage(_)));
            for entry in &preview.targets {
                let doc = self.document();
                let locked = doc.target_owner(entry.target).is_some_and(|owner| match entry.target {
                    SourceTarget::Paint(_) if mask_only => doc.is_position_locked(owner),
                    SourceTarget::Paint(_) => doc.is_pixels_locked(owner) || doc.is_position_locked(owner),
                    SourceTarget::Coverage(_) => doc.is_locked(owner) || (doc.scene().occurrence(owner).and_then(|o| o.mask.as_ref()).is_some_and(|m| m.linked) && doc.is_position_locked(owner)),
                    SourceTarget::Selection(_) => true,
                });
                if self.has_active_stroke()
                    || locked
                    || doc.target_raster(entry.target).is_none()
                    || entry.transform.validate().is_err()
                    || entry.selection.as_ref().is_some_and(|s| {
                        s.affine.inverse().is_none()
                            || entry.transform.as_affine().is_some_and(|a| s.transformed(a).is_err())
                    })
                {
                    return Err(DocumentError::InvalidLayerOperation(
                        "Select an unlocked paint layer and finish the stroke",
                    ));
                }
            }
        }
        if preview.is_some() {
            self.invalidate_live_edit();
        }
        self.transform_preview = preview;
        self.transform_selection = Default::default();
        Ok(())
    }

    /// Append a command for the next raster submission. Its resulting immutable
    /// pixels become the edit's undo/save state; the command is then discarded.
    pub fn append_raster_operation(
        &mut self,
        id: SourceTarget,
        operation: layer_core::RasterOperation,
    ) -> Result<(), DocumentError> {
        self.append_operations(Vec::new(), vec![(id, operation)], None, false, None, None)
    }

    pub fn amend_raster_operations(&mut self,operations:Vec<(SourceTarget,layer_core::RasterOperation)>,checkpoint:u64)->Result<(),DocumentError> {
        self.append_operations(Vec::new(),operations,None,false,Some(checkpoint),None)
    }

    /// Apply `prefix` edits, such as inserting layers, and run pixel operations
    /// on their result as one undo step. An inserted target starts from the
    /// pixels it was inserted with. `selection_after`: None keeps the
    /// selection; Some(None) clears it.
    pub fn insert_with_operations(
        &mut self,
        prefix: Vec<Edit>,
        operations: Vec<(SourceTarget, layer_core::RasterOperation)>,
        selection_after: Option<Option<layer_core::Selection>>,
    ) -> Result<(), DocumentError> {
        self.append_operations(prefix, operations, selection_after, false, None, None)
    }
    pub fn insert_with_operations_reserved(&mut self, prefix: Vec<Edit>, operations: Vec<(SourceTarget, layer_core::RasterOperation)>,
        selection_after: Option<Option<layer_core::Selection>>, reservation: layer_core::MemoryReservation) -> Result<(), DocumentError> {
        self.append_operations(prefix, operations, selection_after, false, None, Some(reservation))
    }

    /// Commit the displayed pixels and moved selection as one undoable edit.
    /// The GPU can keep the matching preview result instead of resampling it.
    /// `resampled` is the coverage `transform_selection_request` produced; the
    /// preview's inversion is kept.
    pub fn commit_transform(
        &mut self,
        resampled: Option<std::sync::Arc<layer_core::SelectionPixels>>,
    ) -> Result<bool, DocumentError> {
        let preview = self
            .transform_preview
            .clone()
            .ok_or(DocumentError::InvalidLayerOperation("No transform to apply"))?;
        if preview.is_identity() {
            self.transform_preview = None;
            return Ok(false);
        }
        let primary = preview
            .primary()
            .ok_or(DocumentError::InvalidLayerOperation("No transform to apply"))?;
        let basis = self.document().local_to_document(primary.target);
        let selection = match (resampled, &primary.selection) {
            (Some(pixels), _) if pixels.extent() != self.document().target_extent(primary.target) => {
                return Err(DocumentError::InvalidLayerOperation(
                    "The resampled selection belongs to another layer",
                ));
            }
            (Some(pixels), selection) => Some(
                layer_core::Selection {
                    inverted: selection.as_ref().is_some_and(|s| s.inverted),
                    ..layer_core::Selection::pixels(pixels)
                }
                .transformed(basis)?,
            ),
            (None, Some(selection)) if self.selection_display.is_none() => {
                Some(selection.mapped(&primary.transform.placement)?.transformed(basis)?)
            }
            (None, _) => self.display_selection().map(|s| s.into_owned()),
        };
        let mut operations = Vec::with_capacity(preview.targets.len());
        for entry in preview.targets {
            let mut coverage = layer_core::CoverageSnapshot::reveal_all(
                self.allocate_coverage_handle(),
                self.document().target_extent(entry.target),
                [0; 2],
            );
            coverage.source.default_coverage = f32::from(entry.selection.is_none());
            coverage.selection = entry.selection;
            operations.push((
                entry.target,
                layer_core::RasterOperation {
                    placement: layer_core::Affine::IDENTITY,
                    coverage,
                    kind: layer_core::RasterOperationKind::Transform(entry.transform),
                },
            ));
        }
        self.append_operations(Vec::new(), operations, Some(selection), false, None, None)?;
        Ok(true)
    }

    /// The GPU request that carries the preview's pixel selection through a
    /// map its metadata cannot express, in the transformed target's pixels.
    /// Apply waits for its result and passes it to `commit_transform`.
    pub fn transform_selection_request(
        &self,
        request_id: u64,
    ) -> Option<layer_render::RegionRequest> {
        let preview = self.transform_preview.as_ref()?;
        let primary = preview.primary()?;
        let selection = primary.selection.as_ref().filter(|s| {
            !preview.is_identity()
                && self.selection_display.is_none()
                && s.needs_resample(&primary.transform.placement)
        })?;
        Some(layer_render::RegionRequest { trail: None, fill_areas: None, colour_mode: Default::default(), fill: None, reference_count: None, paper: None,
            enclosure: None, contiguous: false,
            selection: None,
            request_id,
            source: layer_render::RegionSource::TransformedSelection {
                target: primary.target,
                selection: std::sync::Arc::new(selection.clone()),
                map: primary.transform.placement.clone(),
            },
            position: [0, 0],
            tolerance: 0.,
            refinement: Default::default(),
            limit: None,
        })
    }

    /// Override only the display mask. Artwork clipping always uses the document selection.
    pub fn set_selection_display(&mut self, selection: Option<Option<layer_core::Selection>>) {
        self.selection_display = selection;
    }

    /// Provisional selection placement is view state, never another history edit.
    pub fn display_selection(&self) -> Option<std::borrow::Cow<'_, layer_core::Selection>> {
        if let Some(selection) = &self.selection_display {
            return selection.as_ref().map(std::borrow::Cow::Borrowed);
        }
        if let Some(preview) = &self.transform_preview {
            let primary = preview.primary()?;
            let mapped = self.transform_selection.get_or_init(|| {
                primary.selection.as_ref()?.mapped(&primary.transform.placement).ok()
            });
            let basis = self.document().local_to_document(primary.target);
            return mapped.as_ref()?.transformed(basis).ok().map(std::borrow::Cow::Owned);
        }
        self.document()
            .working.selection
            .as_ref()
            .map(std::borrow::Cow::Borrowed)
    }

    #[cfg_attr(target_arch="wasm32",expect(clippy::arc_with_non_send_sync,reason="Shared single-threaded Wasm ownership preserves the native Arc contract"))]
    fn append_operations(
        &mut self,
        prefix: Vec<Edit>,
        operations: Vec<(SourceTarget, layer_core::RasterOperation)>,
        selection_after: Option<Option<layer_core::Selection>>,
        reaches_locked_sources: bool,
        amend:Option<u64>,
        reservation: Option<layer_core::MemoryReservation>,
    ) -> Result<(), DocumentError> {
        if amend.is_some_and(|checkpoint|checkpoint!=self.checkpoint()) {return Err(DocumentError::InvalidLayerOperation("The fill changed"));}
        for edit in &prefix { self.require_edit_handed_off(edit)?; }
        self.require_handed_off(operations.iter().map(|(target, _)| *target))?;
        self.flush_pending_edits()?;
        if self.has_active_stroke() {
            return Err(DocumentError::InvalidLayerOperation("Finish the stroke first"));
        }
        let mut staged = self.document().clone();
        if !prefix.is_empty() { staged.apply(Edit::Batch(prefix.clone()))?; }
        let document = &staged;
        let mut sources = std::collections::BTreeMap::new();
        let mut batches = Vec::with_capacity(operations.len());
        let mut restores = Vec::new();
        let mut reservations = std::collections::BTreeMap::<SourceTarget, Rect>::new();
        for (target, operation) in operations {
            let pixels = document.target_raster(target)
                .ok_or(DocumentError::InvalidLayerOperation("Missing paint source"))?.clone();
            let blocked = !reaches_locked_sources && document.target_owner(target).is_some_and(|owner| match target {
                SourceTarget::Paint(_) => document.is_pixels_locked(owner) || (matches!(operation.kind, layer_core::RasterOperationKind::Transform(_)) && document.is_position_locked(owner)),
                SourceTarget::Coverage(_) => document.is_locked(owner) || (matches!(operation.kind, layer_core::RasterOperationKind::Transform(_)) && document.scene().occurrence(owner).and_then(|o| o.mask.as_ref()).is_some_and(|m| m.linked) && document.is_position_locked(owner)),
                SourceTarget::Selection(_) => true,
            });
            if matches!(target, SourceTarget::Selection(_)) || blocked {
                return Err(DocumentError::InvalidLayerOperation("Select an unlocked paint layer"));
            }
            if operation.kind == layer_core::RasterOperationKind::Coverage && !target.is_coverage() {
                return Err(DocumentError::InvalidLayerOperation("Mask coverage applies only to masks"));
            }
            let replaced = self.document().target_raster(target).is_none_or(|current| *current != pixels);
            if replaced && !restores.iter().any(|(t, _)| *t == target) { restores.push((target, pixels.clone())); }
            let extent = document.target_extent(target);
            let damage = if matches!(operation.kind, layer_core::RasterOperationKind::Erase { .. }) && !plain_color(&pixels) {
                Rect::from_extent(extent)
            } else { operation.bounds(extent) };
            let plane = if matches!(target, SourceTarget::Paint(_)) { layer_core::raster::RasterPlane::Color } else { layer_core::raster::RasterPlane::Mask };
            let color = document.composition().color;
            let mut page_bytes = layer_core::raster::TileBlob::max_compressed_len(plane.descriptor(color)).ok_or(DocumentError::InvalidLayerOperation("Unsupported raster capture representation"))? as u64;
            if matches!(target, SourceTarget::Paint(_)) && !plain_color(&pixels) {
                let wetness = layer_core::raster::TileBlob::max_compressed_len(layer_core::raster::RasterPlane::WatercolorWetness.descriptor(color)).ok_or(DocumentError::InvalidLayerOperation("Unsupported raster capture representation"))? as u64;
                page_bytes = page_bytes.checked_add(wetness).ok_or(DocumentError::InvalidLayerOperation("Raster capture exceeds the memory limit"))?;
            }
            let output_bounds = if pixels.is_empty() { damage } else { Rect::from_extent(extent) };
            let bytes = layer_core::raster::page_count(output_bounds, extent).checked_mul(page_bytes)
                .ok_or(DocumentError::InvalidLayerOperation("Raster capture exceeds the memory limit"))?;
            let (_, history) = sources.entry(target).or_insert_with(|| (
                layer_core::raster::RasterRevision::pending_within(bytes),
                document.target_operations(target).unwrap_or_default().to_vec(),
            ));
            let index = history.len() as u32;
            history.push(operation);
            reservations.entry(target).and_modify(|r| *r = r.union(damage)).or_insert(damage);
            batches.push(DabBatch {
                preview_end: None,
                stroke_id: StrokeId(0), target,
                kind: DabBatchKind::RasterOperation(index), stroke_start: false, stroke_end: false, held_preview: false,
                first_dab: 0, dab_count: 0, first_stroke_dab: 0,
                style: DabStyle::for_brush(&BrushSnapshot::default(), StrokeTool::Brush), damage,
            });
        }
        for (target, damage) in reservations {
            let plane = if matches!(target, SourceTarget::Paint(_)) { layer_core::raster::RasterPlane::Color } else { layer_core::raster::RasterPlane::Mask };
            let tile = layer_core::raster::TileBlob::max_compressed_len(plane.descriptor(document.composition().color)).unwrap_or(0) as u64;
            let bytes = layer_core::raster::page_count(damage, document.target_extent(target)).checked_mul(tile)
                .ok_or(DocumentError::InvalidLayerOperation("Raster capture exceeds the memory limit"))?;
            let raster = &mut sources.get_mut(&target).unwrap().0;
            raster.reserve_pending_bytes(bytes);
        }
        let mut edits = prefix;
        for (target, (raster, operations)) in sources {
            match target {
                SourceTarget::Paint(handle) => {
                    let mut source = document.artwork.paint.get(handle).unwrap().clone();
                    source.raster = raster;
                    source.operations = Arc::new(operations);
                    edits.push(Edit::Paint(layer_core::RecordChange::replace(&document.artwork.paint, handle, Some(source)).map_err(DocumentError::InvalidLayerOperation)?));
                }
                SourceTarget::Coverage(handle) => {
                    let mut source = document.artwork.coverage.get(handle).unwrap().clone();
                    source.raster = raster; source.operations = Arc::new(operations);
                    edits.push(Edit::Coverage(layer_core::RecordChange::replace(&document.artwork.coverage, handle, Some(source)).map_err(DocumentError::InvalidLayerOperation)?));
                }
                SourceTarget::Selection(_) => unreachable!(),
            }
        }
        if let Some(selection) = selection_after {
            let mut working = document.working.clone(); working.selection = selection;
            edits.push(Edit::Working(working));
        }
        let removes = edits.iter().any(|edit| matches!(edit, Edit::Stack(_) | Edit::Occurrence(_)));
        if amend.is_some() {self.editor.amend(Edit::Batch(edits))?;}
        else if let Some(reservation) = reservation { self.editor.perform_reserved(Edit::Batch(edits), reservation)?; }
        else {self.editor.perform(Edit::Batch(edits))?;}
        self.release_completed_stroke();
        self.invalidate_live_edit();
        self.transform_preview = None;
        self.composite_all |= removes;
        self.batches.extend(batches);
        self.restore_rasters.extend(restores);
        Ok(())
    }

    /// Move the canvas to `geometry` in one undo step. Limits are checked
    /// before anything changes. A crop that keeps hidden pixels changes only
    /// metadata; resampling and erasing run as pixel operations in the same
    /// step, on locked layers too.
    pub fn apply_canvas_geometry(
        &mut self,
        geometry: &layer_core::CanvasGeometry,
    ) -> Result<(), layer_core::CanvasGeometryError> {
        self.apply_canvas_geometry_with(geometry, Vec::new())
    }

    /// `apply_canvas_geometry` with `then` applied in the same undo step.
    pub fn apply_canvas_geometry_with(
        &mut self,
        geometry: &layer_core::CanvasGeometry,
        then: Vec<Edit>,
    ) -> Result<(), layer_core::CanvasGeometryError> {
        let plan = self.canvas_geometry_plan(geometry)?;
        self.apply_canvas_plan(plan, then)
    }

    /// The batch a canvas change needs. Exact moves of base images in its
    /// `remaps` must be completed on a worker before it applies.
    pub fn canvas_geometry_plan(
        &mut self,
        geometry: &layer_core::CanvasGeometry,
    ) -> Result<layer_core::CanvasGeometryPlan, layer_core::CanvasGeometryError> {
        self.flush_pending_edits()?;
        if self.has_active_stroke() {
            return Err(DocumentError::InvalidLayerOperation("Finish the stroke first").into());
        }
        self.document().canvas_geometry_plan(geometry, layer_core::ProjectLimits::default())
    }

    /// Apply a completed canvas plan, with `then` in the same undo step.
    pub fn apply_canvas_plan(
        &mut self,
        mut plan: layer_core::CanvasGeometryPlan,
        then: Vec<Edit>,
    ) -> Result<(), layer_core::CanvasGeometryError> {
        if !plan.remaps.is_empty() {
            return Err(layer_core::CanvasGeometryError::Unsupported("Move the layers' pixels before applying the canvas change"));
        }
        self.flush_pending_edits()?;
        if self.has_active_stroke() {
            return Err(DocumentError::InvalidLayerOperation("Finish the stroke first").into());
        }
        plan.edits.extend(then);
        if plan.operations.is_empty() {
            self.apply_edit(Edit::Batch(plan.edits))?;
        } else {
            for (_, operation) in &mut plan.operations {
                let target = self.allocate_coverage_handle();
                operation.coverage.target = target;
                operation.coverage.use_.source = target;
            }
            self.append_operations(plan.edits, plan.operations, None, true, None, None)?;
            self.rebuild_all = true;
            self.composite_all = true;
        }
        debug_assert!(self.document().extents_cover_canvas());
        Ok(())
    }

    /// Where the canvas origin moves if the next undo, or redo, runs.
    pub fn history_view_origin_shift(&self, redo: bool) -> Option<[i64; 2]> {
        self.editor.next_history_edit(redo).and_then(|edit| edit.view_origin_shift(self.document().working.view_origin))
    }

    pub fn move_layer(&mut self, id: layer_core::authored::OccurrenceHandle, to: usize) -> Result<(), DocumentError> {
        self.apply_edit(self.document().move_occurrence_edit(id, to)?)
    }

    pub fn set_active_layer(&mut self, id: layer_core::authored::OccurrenceHandle) -> Result<(), DocumentError> {
        self.apply_edit(self.document().select_occurrence_edit(id)?)
    }

    /// Readbacks must follow the frame that applies document edits, not capture
    /// old GPU pixels under the new document revision.
    pub fn has_pending_document_edits(&self) -> bool {
        self.backend.has_pending_submission()
            || self.stamp_journal.has_unpublished()
            || self.live_edit.settle_pending()
            || self.live_edit.pending_restore.is_some()
            || self.document_edits_queued()
    }
    fn document_edits_queued(&self) -> bool {
        self.pending_up.is_some()
            || self.pending_frame.is_some()
            || self.wet.unsubmitted()
            || self.rebuild_all
            || self.rebuild_completed
            || self.composite_all
            || self.raster_dirty
            || self.stamp_journal.has_closing()
            || self.stamp_journal.has_ready_head()
            || self.live_edit.has_work_to_submit()
            || self.live_edit.has_ready_settle()
            || self.live_edit.has_ready_pending_original()
            || self.batches.iter().any(raster_edit_batch)
    }
    pub fn frame_demand(&self) -> layer_render::FrameDemand {
        use layer_render::FrameDemand;
        let backend = self.backend.next_frame();
        if self.waits_on_backend() {
            return if self.stamp_journal.has_ready_head()
                || self.live_edit.has_ready_settle()
                || self.live_edit.has_ready_pending_original()
            {
                FrameDemand::Work
            } else {
                backend
            };
        }
        let engine = if self.has_pending_input() || self.has_active_stroke() || self.plays_effects() || self.wet.flowing() {
            FrameDemand::Animate
        } else if self.document_edits_queued() || (self.can_park() && self.editor.memory_report_pending()) {
            FrameDemand::Work
        } else {
            self.wet.demand().unwrap_or(FrameDemand::Wait)
        };
        engine.sooner(backend)
    }
    fn plays_effects(&self) -> bool {
        !self.effects_paused && self.presented_scene().has_animated_effects()
    }
    pub fn pause_effects(&mut self, paused: bool) {
        if self.effects_paused != paused {
            self.effects_paused = paused;
            self.animation_origin_ns = None;
            self.animation_seed = self.animation_time;
        }
    }
    pub fn only_moving_effects(&self) -> bool {
        self.plays_effects() && !self.has_pending_input() && !self.has_active_stroke()
            && !self.wet.flowing() && !self.document_edits_queued() && !self.waits_on_backend()
    }
    fn waits_on_backend(&self) -> bool {
        self.backend.waits_for_frame_slot() || self.pending_frame.as_ref().is_some_and(|frame| frame.held)
            && !self.cancels_held_contact()
    }
    fn completed_replay_pending(&self) -> bool {
        self.rebuild_completed && self.completed_stroke.is_some()
    }
    fn cancels_held_contact(&self) -> bool {
        self.active_stroke.is_some() && self.input.find(|event| !event.flags.contains(SampleFlags::CORRECTION)
            && matches!(event.phase, PenPhase::Down | PenPhase::Up | PenPhase::Cancel)).is_some_and(|event| event.phase == PenPhase::Cancel)
    }
    pub fn has_pending_input(&self) -> bool {
        !self.input.is_empty()
    }

    pub fn set_layer_opacity(&mut self, id: layer_core::authored::OccurrenceHandle, opacity: f32) -> Result<(), DocumentError> {
        let mut occurrence = self.document().artwork.occurrences.get(id)
            .ok_or(DocumentError::InvalidLayerOperation("Missing layer"))?.clone();
        occurrence.opacity = opacity;
        self.apply_edit(Edit::Occurrence(layer_core::RecordChange::replace(&self.document().artwork.occurrences, id, Some(occurrence)).map_err(DocumentError::InvalidLayerOperation)?))
    }

    pub fn set_brush(&mut self, mut brush: BrushSnapshot) -> Result<(), BrushError> {
        brush.validate()?;
        brush.prepare_motion_kernels(self.settings.brush.motion_kernels.0.as_ref());
        self.settings.brush = brush;
        self.refresh_retouch();
        self.backend.prepare_liquify(self.liquify_targets());
        Ok(())
    }

    pub fn liquify_selection_targets(&self) -> Vec<SourceTarget> {
        self.liquify_stroke_targets(StrokeTool::Brush)
            .map(|targets| targets.into_iter().filter(|t| matches!(t.target, SourceTarget::Paint(_))).map(|t| t.target).collect())
            .unwrap_or_default()
    }

    pub fn liquify_targets(&self) -> Vec<SourceTarget> {
        if self.settings.brush.execution != BrushExecution::Liquify || self.settings.retouch.is_some() {
            return Vec::new();
        }
        self.liquify_stroke_targets(self.settings.tool)
            .map(|targets| targets.into_iter().filter(|t| matches!(t.target, SourceTarget::Paint(_))).map(|t| t.target).collect())
            .unwrap_or_default()
    }

    fn liquify_stroke_targets(&self, tool: StrokeTool) -> Result<Vec<StrokeTarget>, StrokeRefusal> {
        let document = self.document();
        let single_active = matches!(document.working.target, Some(SourceTarget::Coverage(_)))
            || document.active_alone().is_some_and(|h| {
                document.scene().occurrence(h).is_some_and(|o| o.kind() != layer_core::LayerKind::Group)
            });
        if single_active {
            return Ok(vec![self.stroke_target(tool)?]);
        }
        let leaves = document.paint_leaves(&document.selected_roots()).map_err(StrokeRefusal::Target)?;
        let mut out = Vec::with_capacity(leaves.len());
        for handle in leaves {
            let target = document.scene().source_target(handle).ok_or(StrokeRefusal::Target(DrawingRefusal::NoLayer))?;
            document.validate_content_write(target).map_err(StrokeRefusal::Target)?;
            let alpha_locked = document.scene().occurrence(handle).is_some_and(|o| o.alpha_locked);
            if alpha_locked && tool == StrokeTool::Eraser {
                return Err(StrokeRefusal::AlphaLocked);
            }
            out.push(StrokeTarget { target, mask: false, alpha_locked, inverted: false });
        }
        Ok(out)
    }

    fn active_stroke_offset(active: &ActiveStroke, doc: &Document) -> layer_core::Point {
        if active.style.execution == BrushExecution::Liquify && !matches!(active.target, SourceTarget::Coverage(_)) {
            layer_core::Point::default()
        } else {
            layer_core::offsets::point(doc.target_offset(active.target))
        }
    }

    fn stroke_space_offset(&self, event: &PenEvent) -> layer_core::Point {
        if let Some(active) = &self.active_stroke {
            return Self::active_stroke_offset(active, self.document());
        }
        let target = self.stroke_primary_target(self.stroke_tool(event));
        if self.settings.brush.execution == BrushExecution::Liquify
            && self.settings.retouch.is_none()
            && !matches!(target, Some(SourceTarget::Coverage(_)))
        {
            return layer_core::Point { x: 0., y: 0. };
        }
        layer_core::offsets::point(target.map_or_default(|target| self.document().target_offset(target)))
    }

    fn stroke_primary_target(&self, tool: StrokeTool) -> Option<SourceTarget> {
        if self.settings.brush.execution == BrushExecution::Liquify && self.settings.retouch.is_none()
            && let Ok(targets) = self.liquify_stroke_targets(tool)
            && let Some(first) = targets.first()
        {
            return Some(first.target);
        }
        self.document().drawing_target().or(self.document().working.target)
    }

    pub fn set_tool(&mut self, tool: StrokeTool) {
        self.settings.tool = tool;
    }

    /// Strokes copy from `source` while a retouching tool is selected; None
    /// returns to ordinary painting. The renderer prepares before pen-down.
    pub fn set_retouch(&mut self, source: Option<RetouchSource>) {
        self.settings.retouch = source;
        self.refresh_retouch();
    }

    /// Document points a retouching stroke is likely to sample next, such as
    /// its source and the hovering pen. The renderer may cache around them,
    /// so each is kept as the center of its raster tile.
    pub fn set_retouch_points(&mut self, points: &[layer_core::Point]) {
        let tile = layer_core::raster::TILE_SIZE as f32;
        let center = |v: f32| (v / tile).floor() * tile + tile / 2.;
        let points: Vec<_> = points.iter().map(|p| layer_core::Point { x: center(p.x), y: center(p.y) }).collect();
        if self.retouch_points != points {
            self.retouch_points = points;
            self.refresh_retouch();
        }
    }

    /// Where the Clone tool copies from. Strokes anchor and move an aligned
    /// source as they start and end.
    pub fn clone_source(&self) -> CloneSource {
        self.settings.clone_source
    }

    pub fn set_clone_source(&mut self, source: CloneSource) {
        self.settings.clone_generation = self.settings.clone_generation.wrapping_add(1);
        self.settings.clone_source = source;
    }

    /// The document offset the Clone stroke in contact copies with.
    pub fn clone_stroke_offset(&self) -> Option<[f32; 2]> {
        self.clone_stroke.filter(|_| self.active_stroke.is_some())
    }

    /// Tell the renderer what the selected retouching tool will sample, when
    /// that changed with the document, the source or the focus points.
    fn refresh_retouch(&mut self) {
        let document = self.editor.document();
        let fresh = self.prepared_retouch.as_ref().is_some_and(|(id, revision, prepared)| {
            *id == document.owner && *revision == document.revision && prepared.points == self.retouch_points
                && prepared.execution == self.settings.brush.execution
        });
        if self.settings.retouch.is_some() && fresh {
            return;
        }
        let prepared = self.settings.retouch.zip(document.try_drawing_content().ok()).map(|(source, target)| RetouchPreparation {
            execution: self.settings.brush.execution,
            target,
            retouch: Retouch::for_target(document, target, source),
            points: self.retouch_points.clone(),
        });
        if prepared.as_ref() == self.prepared_retouch.as_ref().map(|(.., p)| p) {
            return;
        }
        self.backend.prepare_retouch(prepared.as_ref());
        self.prepared_retouch = prepared.map(|p| (document.owner, document.revision, p));
    }

    /// Map a stroke that copies from the source point, starting at `first` in
    /// brush space shifted by the target's `offset`, to its source.
    fn begin_clone_stroke(&mut self, first: layer_core::Point, offset: layer_core::Point) {
        let Some(active) = self.active_stroke.as_mut().filter(|a| a.brush.execution.copies_from_source()) else {
            return;
        };
        active.clone_start = Some(self.settings.clone_source);
        let first = layer_core::Point { x: first.x + offset.x, y: first.y + offset.y };
        self.clone_stroke = self.settings.clone_source.begin_stroke(first);
        if let (Some(offset), Some(retouch)) = (self.clone_stroke, active.style.retouch.take()) {
            active.style.retouch = Some(clone_mapping(self.editor.document(), active.target, retouch, offset, self.settings.clone_source.flip));
        }
    }

    /// A corrected first point moves where the live Clone stroke anchors.
    fn reanchor_clone_stroke(&mut self) {
        let Some(active) = self.active_stroke.as_ref() else { return };
        if let Some(start) = active.clone_start {
            self.settings.clone_source = start;
            let first = self.builder.real_points()[0].position;
            self.begin_clone_stroke(first, layer_core::offsets::point(self.document().target_offset(active.target)));
        }
    }

    fn capture_pending(&self) -> bool {
        !self.backend.can_capture_raster()
            && (self.input.peek().is_some_and(|event| original_up(&event))
                || self.document().artwork.paint.iter().any(|(_, _, source)| source.raster.try_data().is_none())
                || self.document().artwork.coverage.iter().any(|(_, _, source)| source.raster.try_data().is_none()))
    }
    pub fn poll_completed_stroke(&mut self) {
        if self.backend.can_submit() && self.pending_frame.is_none() && !self.capture_pending() {
            self.retire_completed_stroke();
        }
    }
    fn queue_target_restore(&mut self, target: SourceTarget) {
        if let Some(current) = self.document().target_raster(target).cloned() {
            self.restore_rasters.retain(|(t, _)| *t != target);
            self.wet.expect_restore(target, current.identity());
            self.restore_rasters.push((target, current));
            self.raster_dirty = true;
        }
    }

    fn restore_failed_stamp_predecessor(
        &mut self,
        entry: crate::stamp_journal::StampJournalEntry,
        cause: String,
    ) {
        self.stamp_failures.push(cause);
        if self
            .completed_stroke
            .as_ref()
            .is_some_and(|s| s.id == entry.stroke_id)
            || self.completed_publication.as_ref() == entry.publication.as_ref()
                && entry.publication.is_some()
        {
            self.release_completed_stroke();
        }
        self.queue_target_restore(entry.target);
        if let Some(current) = self.document().target_raster(entry.target).cloned()
            && let Some(active) = self.active_stroke.as_mut().filter(|a| a.target == entry.target)
        {
            active.before = current.clone();
            active.room.before = current.try_data().and_then(Result::ok);
            self.stamp_journal.update_active_predecessor(entry.target, current);
            self.rebuild_all = true;
        }
    }

    fn reject_stamp_head(&mut self, cause: String) {
        let Some(entry) = self.stamp_journal.take_closed() else {
            return;
        };
        if let Some(pending) = self.live_edit.pending_original.take() {
            if pending.stroke_id == entry.stroke_id {
                self.live_edit.fail_settles_for(pending.target_generation, true);
            } else {
                self.live_edit.pending_original = Some(pending);
            }
        }
        self.restore_failed_stamp_predecessor(entry, cause);
    }

    fn publish_ready_stamp_head(&mut self) -> Result<bool, EngineError<B::Error>> {
        let Some(head) = self.stamp_journal.closed() else {
            return Ok(false);
        };
        if !head.sealed {
            return Ok(false);
        }
        let Some(pub_rev) = head.publication.clone() else {
            return Ok(false);
        };
        if pub_rev.failed() {
            let cause = match pub_rev.try_data() {
                Some(Err(msg)) => msg,
                _ => "Could not save the stroke".to_owned(),
            };
            self.reject_stamp_head(cause);
            return Ok(true);
        }
        if !pub_rev.host_backed() {
            return Ok(false);
        }
        let target = head.target;
        let expected_owner = head.expected_owner;
        let expected_pred = head.predecessor.clone();
        let matches_doc = self.document().owner == expected_owner
            && expected_pred
                .as_ref()
                .is_some_and(|pred| self.document().target_raster(target) == Some(pred));
        if !matches_doc {
            self.reject_stamp_head("Stroke predecessor changed before publication".to_owned());
            return Ok(true);
        }
        let entry = self.stamp_journal.take_closed().expect("checked above");
        let pub_rev_for_live = pub_rev.clone();
        match self.editor.perform(Edit::SetRaster {
            target,
            revision: pub_rev,
        }) {
            Ok(()) => {
                if entry.persistent_started
                    && let Some(color) = entry.paint_color
                {
                    self.used_colors.retain(|c| *c != color);
                    if self.used_colors.len() == 64 {
                        self.used_colors.remove(0);
                    }
                    self.used_colors.push(color);
                }
                if let Some(active) = self.active_stroke.as_mut().filter(|a| a.target == target) {
                    active.before = pub_rev_for_live.clone();
                    active.room.before = pub_rev_for_live.try_data().and_then(Result::ok);
                    self.stamp_journal
                        .update_active_predecessor(target, pub_rev_for_live.clone());
                }
                if self.active_stroke.is_none() {
                    self.recently_published_stamp = Some(entry.stroke_id);
                }
                self.promote_pending_live_original(entry.stroke_id, pub_rev_for_live);
                Ok(true)
            }
            Err(err) => {
                if let Some(pending) = self.live_edit.pending_original.take() {
                    if pending.stroke_id == entry.stroke_id {
                        self.live_edit.fail_settles_for(pending.target_generation, true);
                    } else {
                        self.live_edit.pending_original = Some(pending);
                    }
                }
                self.restore_failed_stamp_predecessor(entry, err.to_string());
                Ok(true)
            }
        }
    }

    fn promote_pending_live_original(
        &mut self,
        stroke_id: StrokeId,
        pub_rev_for_live: layer_core::raster::RasterRevision,
    ) {
        let Some(pending) = self.live_edit.pending_original.take() else {
            return;
        };
        if pending.stroke_id != stroke_id {
            self.live_edit.pending_original = Some(pending);
            return;
        }
        let contact_valid = self.live_edit.contact_generation_valid(&pending.contact);
        if !pending.invalidated
            && contact_valid
            && pending.original_complete
            && let Some(stroke) = pending.stroke
        {
            self.live_edit.too_long_generation = None;
            self.live_edit.editable = Some(crate::live_edit::EditableStroke {
                target_generation: pending.target_generation,
                owner: self.document().owner,
                target: pending.target,
                seed_stroke_id: stroke.id,
                stroke,
                live_holds: pending.live_holds,
                accepted_brush: None,
                before: pending.before,
                last_good_revision: pub_rev_for_live,
                selection_version: pending.selection_version,
                contact: pending.contact,
                raw_tool: pending.raw_tool,
                tool_is_pen: pending.tool_is_pen,
                effective_tilt: pending.effective_tilt,
                input_scale: pending.input_scale,
                current_visible_bounds: pending.visible_bounds,
                repaint_damage_bounds: pending.visible_bounds,
            });
            self.advance_live_edit_dab_jobs();
        } else if !pending.invalidated
            && contact_valid
            && pending.original_complete
            && pending.too_long
        {
            self.live_edit.too_long_generation = Some(pending.target_generation);
            self.live_edit.fail_settles_for(pending.target_generation, true);
        } else {
            self.live_edit.too_long_generation = None;
            self.live_edit.fail_settles_for(pending.target_generation, true);
        }
    }

    fn poll_pending_live_original(&mut self) -> bool {
        let Some((stroke_id, target, target_generation, before_id, pub_rev)) = self
            .live_edit
            .pending_original
            .as_ref()
            .and_then(|p| {
                let pub_rev = p.publication.as_ref()?;
                Some((
                    p.stroke_id,
                    p.target,
                    p.target_generation,
                    p.before.identity(),
                    pub_rev.clone(),
                ))
            })
        else {
            return false;
        };
        if pub_rev.failed() {
            self.live_edit.pending_original = None;
            self.live_edit.too_long_generation = None;
            self.live_edit.fail_settles_for(target_generation, true);
            return true;
        }
        if !pub_rev.host_backed() {
            return false;
        }
        let matches_doc = self.document().working.target == Some(target)
            && !self.editor.can_redo()
            && self
                .document()
                .target_raster(target)
                .is_some_and(|cur| cur.identity() == pub_rev.identity())
            && matches!(
                self.editor.next_history_edit(false),
                Some(Edit::SetRaster { target: edit_target, revision })
                    if *edit_target == target && revision.identity() == before_id
            );
        if !matches_doc {
            self.live_edit.pending_original = None;
            self.live_edit.too_long_generation = None;
            self.live_edit.fail_settles_for(target_generation, true);
            return true;
        }
        self.promote_pending_live_original(stroke_id, pub_rev);
        true
    }

    fn retire_completed_stroke(&mut self) {
        let Some(publication) = self.completed_publication.as_ref() else { return; };
        if self
            .stamp_journal
            .closed()
            .and_then(|h| h.publication.as_ref())
            .is_some_and(|p| p.identity() == publication.identity())
        {
            return;
        }
        let owned = self.completed_stroke.as_ref()
            .and_then(|stroke| self.document().target_raster(stroke.target))
            .is_some_and(|revision| revision.identity() == publication.identity())
            && self.completed_extra_publications.iter().all(|(target, extra)| {
                self.document().target_raster(*target).is_some_and(|revision| revision.identity() == extra.identity())
            });
        let failed = publication.failed() || self.completed_extra_publications.iter().any(|(_, extra)| extra.failed());
        let backed = publication.host_backed() && self.completed_extra_publications.iter().all(|(_, extra)| extra.host_backed());
        if !owned || failed {
            self.release_completed_stroke();
        } else if backed {
            if self.completed_stroke.as_ref().is_some_and(|stroke| stroke.retouch.is_some()) {
                self.completed_publication = None;
                self.completed_extra_publications.clear();
            } else {
                self.release_completed_stroke();
            }
        }
    }
    fn release_completed_stroke(&mut self) {
        self.completed_stroke = None;
        self.completed_publication = None;
        self.completed_extra_publications.clear();
        self.completed_before = None;
        self.completed_dab_limit = None;
        self.completed_clone_start = None;
        self.rebuild_completed = false;
        if self.active_stroke.is_none() && self.pending_up.is_none() {
            self.backend.retire_stroke_sources();
        }
    }

    /// Replay retouching strokes whose source the renderer could not sample
    /// during contact: the live stroke once it ends, a completed one now.
    fn replay_retouch_misses(&mut self) -> Result<(), DocumentError> {
        while let Some(stroke) = self.backend.take_retouch_miss() {
            if let Some(active) = self.active_stroke.as_mut().filter(|a| a.id == stroke) {
                active.retouch_missed = true;
            } else if self.completed_stroke.as_ref().is_some_and(|s| s.id == stroke) {
                self.replay_completed()?;
            }
        }
        Ok(())
    }

    /// Restore the completed retouching stroke's layer and paint the stroke
    /// again with the source mapping it captured, amending its history entry.
    fn replay_completed(&mut self) -> Result<(), DocumentError> {
        let Some((stroke, _)) = self.completed_stroke.as_ref().zip(self.completed_before.as_ref()).filter(|_| !self.rebuild_completed) else {
            return Ok(());
        };
        let layer = stroke.target;
        let publication = layer_core::raster::RasterRevision::pending();
        if let Some(previous) = &self.completed_publication { publication.bound_pending_tiles(previous.tile_bound(usize::MAX)); }
        self.editor.amend(Edit::SetRaster { target: layer, revision: publication.clone() })?;
        self.completed_publication = Some(publication);
        self.rebuild_completed = true;
        self.rebuild_all |= !self.backend.supports_raster_damage();
        Ok(())
    }

    /// Why a retouching stroke on `target` would copy nothing.
    fn retouch_refusal(&self, target: SourceTarget) -> Option<StrokeRefusal> {
        let source = self.settings.retouch?;
        let document = self.document();
        let layer = document.scene().paint(match target { SourceTarget::Paint(handle) => handle, _ => return None })?;
        if self.settings.brush.execution.copies_from_source() && self.settings.clone_source.point.is_none() {
            return Some(StrokeRefusal::NoCloneSource);
        }
        let empty = layer.base.is_none()
            && layer.raster.try_data().is_some_and(|data| data.is_ok_and(|data| data.tiles.is_empty()));
        (empty && Retouch::for_target(document, target, source).references.is_empty())
            .then_some(StrokeRefusal::EmptySource(source))
    }

    /// Why a stroke that starts with `event` would not paint as configured.
    /// Pen-down in `process_event` applies the same rule.
    pub fn stroke_refusal(&self, event: &PenEvent) -> Option<StrokeRefusal> {
        let tool = self.stroke_tool(event);
        if self.settings.brush.execution == BrushExecution::Liquify && self.settings.retouch.is_none() {
            return match self.liquify_stroke_targets(tool) {
                Err(refusal) => Some(refusal),
                Ok(targets) if targets.iter().any(|target| target.mask) => Some(StrokeRefusal::DryMask),
                Ok(_) => None,
            };
        }
        match self.stroke_target(tool) {
            Err(refusal) => Some(refusal),
            Ok(target)
                if target.mask && self.settings.brush.execution != BrushExecution::Dry =>
            {
                Some(StrokeRefusal::DryMask)
            }
            Ok(target) => self.retouch_refusal(target.target),
        }
    }

    fn stroke_tool(&self, event: &PenEvent) -> StrokeTool {
        if matches!(event.tool, ToolKind::Eraser) || event.flags.contains(SampleFlags::INVERTED) {
            StrokeTool::Eraser
        } else {
            self.settings.tool
        }
    }

    fn stroke_target(&self, tool: StrokeTool) -> Result<StrokeTarget, StrokeRefusal> {
        let document = self.document();
        let layer = if self.settings.retouch.is_some() {
            document.try_drawing_content()
        } else {
            document.try_drawing_target()
        }
        .map_err(StrokeRefusal::Target)?;
        let owner = document
            .target_owner(layer)
            .and_then(|owner| document.artwork.occurrences.get(owner))
            .ok_or(StrokeRefusal::Target(DrawingRefusal::NoLayer))?;
        let mask = matches!(layer, SourceTarget::Coverage(_));
        let alpha_locked = !mask && owner.alpha_locked;
        if alpha_locked && tool == StrokeTool::Eraser {
            return Err(StrokeRefusal::AlphaLocked);
        }
        Ok(StrokeTarget {
            target: layer,
            mask,
            alpha_locked,
            inverted: mask && owner.mask.as_ref().is_some_and(|m| m.inverted),
        })
    }

    fn recorded_contact(&self, stroke: StrokeId) -> String {
        let settings = &self.settings;
        let document = self.document();
        let working = &document.working;
        let artwork = &document.artwork;
        serde_json::to_string(&crate::recording::Contact {
            stroke: stroke.0,
            tool: settings.tool,
            brush: settings.brush.with_resolved_second_flow(),
            preset: settings.live_contact.map(|contact| contact.preset_id),
            pressure: settings.pressure.clone(),
            tilt: settings.tilt.clone(),
            feedback: settings.instant_feedback,
            ruler_snapping: settings.ruler_snapping,
            retouch: settings.retouch,
            clone_source: settings.clone_source,
            paint_color: settings.paint_color,
            layer: working.occurrence.and_then(|layer| artwork.occurrences.id(layer)),
            target: working.target.and_then(|target| crate::recording::ContactTarget::of(artwork, target)),
            selected_layers: working.layer_selection.iter().filter_map(|&layer| artwork.occurrences.id(layer)).collect(),
            selection: working.selection.is_some(),
        }).expect("contact settings serialize")
    }

    pub fn record_raw_input(&mut self, event: PenEvent, transform: ViewTransform) {
        let transform = self
            .transforms
            .iter()
            .rev()
            .find(|t| t.revision == event.view_revision)
            .copied()
            .unwrap_or(transform);
        self.recording.raw(event, transform, self.pressure_for_event(event).clone());
    }
    fn pressure_for_event(&self, event: PenEvent) -> &PressureCurve {
        if event.flags.contains(SampleFlags::CORRECTION) {
            self.estimates.capture(&(event.device_id, event.sequence)).map(|e| &e.curve)
        } else if event.phase != PenPhase::Hover {
            self.queued_contacts.iter().rev().find(|((device, _), _, _)| *device == event.device_id).map(|(_, s, _)| &s.pressure)
                .or_else(|| self.active_stroke.as_ref().and(self.contact_settings.as_ref()).map(|s| &s.pressure))
        } else { None }.unwrap_or(&self.settings.pressure)
    }

    pub fn configured_pressure_curve(&self) -> &PressureCurve { &self.settings.pressure }
    pub fn configured_tilt_curve(&self) -> &crate::TiltCurve { &self.settings.tilt }
    pub fn set_tilt_curve(&mut self, tilt: crate::TiltCurve) { self.settings.tilt = tilt; }
    fn tilt_for_event(&self, event: PenEvent) -> &crate::TiltCurve {
        if event.flags.contains(SampleFlags::CORRECTION) {
            self.estimates.capture(&(event.device_id,event.sequence)).map(|e| &e.tilt)
        } else if event.phase != PenPhase::Hover {
            self.queued_contacts.iter().rev().find(|((device,_),_,_)| *device == event.device_id).map(|(_,s,_)| &s.tilt)
                .or_else(|| self.active_stroke.as_ref().and(self.contact_settings.as_ref()).map(|s| &s.tilt))
        } else { None }.unwrap_or(&self.settings.tilt)
    }
    pub(crate) fn instant_feedback(&self) -> InstantFeedbackConfig { self.settings.instant_feedback }

    pub fn set_pressure_curve(&mut self, pressure: PressureCurve) {
        self.settings.pressure = pressure;
    }
    pub fn set_display_scale(&mut self, scale: f32) { if scale.is_finite() && scale > 0.0 { self.settings.display_scale = scale; } }
    pub fn set_finger_pressure_enabled(&mut self, enabled: bool) { self.settings.finger_pressure_enabled = enabled; }

    /// UI supplies a logical hit distance converted into document units.
    /// A stroke's selected guide remains fixed until that stroke ends.
    pub fn set_ruler_snapping(&mut self, reach: Option<f32>) {
        self.settings.ruler_snapping = reach.filter(|r| r.is_finite() && *r >= 0.);
    }
    pub fn set_active_guide(&mut self, guide: layer_core::ActiveGuide) {
        self.settings.active_guide = guide;
    }
    pub fn set_ruler_override(&mut self, down_sequence: u64, constraint: layer_core::RulerConstraint) {
        self.ruler_overrides.retain(|(seq, _)| *seq != down_sequence);
        self.ruler_overrides.push((down_sequence, constraint));
    }
    pub fn take_ruler_override(&mut self, down_sequence: u64) -> Option<layer_core::RulerConstraint> {
        let pos = self.ruler_overrides.iter().rposition(|(seq, _)| *seq == down_sequence)?;
        Some(self.ruler_overrides.remove(pos).1)
    }
    pub fn active_ruler_constraint(&self) -> Option<layer_core::RulerConstraint> {
        self.active_stroke.as_ref().and_then(|s| s.ruler)
    }

    pub fn set_instant_feedback(
        &mut self,
        config: InstantFeedbackConfig,
    ) -> Result<(), FeedbackConfigError> {
        config.validate()?;
        self.settings.instant_feedback = config;
        Ok(())
    }

    /// Both transforms must describe the same platform-view revision.
    pub fn set_view(&mut self, view: ViewState, input_transform: ViewTransform) {
        self.view = view;
        if self.transforms.back().map(|item| item.revision) != Some(input_transform.revision) {
            while self.input.is_empty() && self.transforms.len() >= TRANSFORM_HISTORY {
                self.transforms.pop_front();
            }
            self.transforms.push_back(input_transform);
        }
        // Camera movement only changes the viewport presentation. Persistent
        // canvas composition is document-space and remains reusable.
    }

    pub fn resize_surface(&mut self, width: u32, height: u32) -> Result<(), B::Error> {
        self.view.width_px = width;
        self.view.height_px = height;
        self.backend.resize_surface(width, height)?;
        Ok(())
    }

    pub fn undo(&mut self) -> Result<bool, DocumentError> {
        self.navigate(false)
    }

    pub fn redo(&mut self) -> Result<bool, DocumentError> {
        self.navigate(true)
    }

    fn navigate(&mut self, redo: bool) -> Result<bool, DocumentError> {
        self.clear_liquify_preview();
        self.require_renderer_color(self.history_color(redo))?;
        if self.wet.history_waits_for_refresh() {
            return Err(DocumentError::InvalidLayerOperation("Raster backing is busy; retry the edit"));
        }
        self.flush_pending_edits()?;
        self.navigation_handoff(redo)?;
        let next = self.editor.next_history_edit(redo);
        let image = next.is_some_and(|edit| edit.changes_image(self.editor.document()));
        let raster_only = self.backend.supports_raster_damage() && next.is_some_and(|edit| edit.only_raster_updates());
        let frame = |document: &Document| (document.composition().size, document.working.view_origin,
            document.scene().targets().map(|target| document.scene().target_extent(target)).collect::<Vec<_>>());
        let before = frame(self.document());
        let rasters: std::collections::BTreeMap<_, _> = self.document().scene().targets().filter_map(|target|
            self.document().target_raster(target).map(|raster| (target, raster.clone()))).collect();
        let changed = if redo {
            self.editor.redo()?
        } else {
            self.editor.undo()?
        };
        if changed {
            self.release_completed_stroke();
            self.invalidate_live_edit();
            self.recently_published_stamp = None;
            let changed: Vec<_> = self.document().scene().targets().filter_map(|target| {
                let raster = self.document().target_raster(target)?;
                (rasters.get(&target) != Some(raster)).then(|| (target, raster.clone()))
            }).collect();
            let document = self.editor.document();
            self.restore_rasters.retain(|(target, _)| {
                document.target_raster(*target).is_some()
                    && !changed.iter().any(|(id, _)| id == target)
            });
            for (target, root) in &changed { self.wet.expect_restore(*target, root.identity()); }
            self.restore_rasters.extend(changed);
        }
        self.transform_preview = None;
        self.rebuild_all |= changed && frame(self.document()) != before;
        self.composite_all |= changed && image && !raster_only;
        self.raster_dirty |= changed && raster_only;
        Ok(changed)
    }

    pub fn validate_edit(&self, edit: &Edit) -> Result<(), DocumentError> {
        self.editor.validate_edit(edit)
    }

    pub fn refine_selection(&mut self, target: layer_core::SelectionTarget, coverage: layer_core::Selection, revision: u64) -> Result<(), DocumentError> {
        self.flush_pending_edits()?;
        self.invalidate_live_edit();
        self.editor.refine_selection(target, coverage, revision)
    }

    pub fn withdraw_selection(&mut self, target: layer_core::SelectionTarget, revision: u64) -> Result<(), DocumentError> {
        self.flush_pending_edits()?;
        self.invalidate_live_edit();
        self.editor.withdraw_selection(target, revision)
    }

    fn require_renderer_color(&self, color: layer_core::color::DocumentColor) -> Result<(), DocumentError> {
        if color != self.document().composition().color || self.backend.document_color() != color {
            return Err(DocumentError::InvalidLayerOperation(
                "Prepare the matching renderer before applying document color or its history",
            ));
        }
        Ok(())
    }

    #[cfg_attr(target_arch="wasm32",expect(clippy::arc_with_non_send_sync,reason="Shared single-threaded Wasm ownership preserves the native Arc contract"))]
    pub fn liquify_contexts(&self) -> Vec<LiquifyMember> {
        let document = self.document();
        let Ok(targets) = self.liquify_stroke_targets(StrokeTool::Brush) else { return Vec::new(); };
        targets.into_iter().filter_map(|member| {
            let SourceTarget::Paint(handle) = member.target else { return None; };
            let context = layer_core::liquify::Context::for_source(document.scene().paint(handle)?, member.alpha_locked);
            context.field.is_some().then(|| LiquifyMember {
                target: member.target,
                context: Arc::new(context),
                alpha_locked: member.alpha_locked,
            })
        }).collect()
    }

    #[cfg_attr(target_arch="wasm32",expect(clippy::arc_with_non_send_sync,reason="Shared single-threaded Wasm ownership preserves the native Arc contract"))]
    fn liquify_batch(&self, stroke_id: StrokeId, allowed: &[StrokeTarget], member: &LiquifyTarget<'_>,
        amount: f32, kind: DabBatchKind) -> Result<DabBatch, DocumentError> {
        let LiquifyTarget { target, context, alpha_locked, expected } = *member;
        if !amount.is_finite() || !(0. ..=1.).contains(&amount) { return Err("Invalid Liquify amount".into()); }
        let document = self.document();
        let SourceTarget::Paint(handle) = target else { return Err("Liquify requires a paint source".into()); };
        let owner = document.scene().source_owner(target).ok_or("Missing Liquify target")?;
        let mut current = document.scene().paint(handle).ok_or("Missing Liquify target")?.clone();
        if !allowed.iter().any(|member| member.target == target && member.alpha_locked == alpha_locked)
            || document.is_pixels_locked(owner)
            || document.scene().occurrence(owner).is_none_or(|o| o.alpha_locked != alpha_locked)
            || current.raster.identity() != expected.identity() { return Err("Liquify target changed".into()); }
        current.raster = context.current.raster.clone();
        if current != *context.current { return Err("Liquify source changed".into()); }
        let field = context.field.as_ref().ok_or(DocumentError::InvalidLayerOperation("No Liquify changes"))?;
        let damage = field.tiles().iter().fold(Rect::EMPTY, |bounds, tile| {
            let min = layer_core::Point { x: (tile[0] * 256) as f32, y: (tile[1] * 256) as f32 };
            bounds.union(Rect { min, max: layer_core::Point { x: min.x + 256., y: min.y + 256. } })
        });
        let mut context = context.clone(); context.amount = Some(amount);
        let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::LiquifyReconstruct);
        let mut style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        style.alpha_locked = alpha_locked;
        style.liquify = Some(Arc::new(context));
        Ok(DabBatch {
            preview_end: None,
            stroke_id,
            target,
            kind,
            stroke_start: true, stroke_end: kind == DabBatchKind::Persistent, held_preview: false, first_dab: 0, dab_count: 0, first_stroke_dab: 0, style, damage })
    }

    pub fn preview_liquify(&mut self, members: &[LiquifyTarget<'_>], amount: f32) -> Result<(), DocumentError> {
        if members.is_empty() { return Err("Missing Liquify target".into()); }
        if self.active_stroke.is_some() || self.pending_up.is_some()
            || self.batches.iter().any(|batch| batch.kind != DabBatchKind::Preview)
            || self.pending_frame.is_some() && self.liquify_preview.is_empty() {
            return Err(DocumentError::InvalidLayerOperation("Raster backing is busy; retry the edit"));
        }
        let targets: Vec<_> = members.iter().map(|m| m.target).collect();
        self.require_handed_off(targets)?;
        let allowed = self.liquify_stroke_targets(StrokeTool::Brush).map_err(|_| DocumentError::InvalidLayerOperation("Liquify target changed"))?;
        let stroke_id = self.editor.allocate_stroke_id();
        let batches: Vec<_> = members.iter()
            .map(|m| self.liquify_batch(stroke_id, &allowed, m, amount, DabBatchKind::Preview))
            .collect::<Result<_, _>>()?;
        self.clear_liquify_preview();
        self.liquify_preview = batches;
        self.raster_dirty = true;
        Ok(())
    }

    pub fn clear_liquify_preview(&mut self) {
        if !self.liquify_preview.is_empty() {
            let ids: Vec<_> = self.liquify_preview.drain(..).map(|batch| batch.stroke_id).collect();
            self.batches.retain(|batch| batch.kind != DabBatchKind::Preview || !ids.contains(&batch.stroke_id));
            if self.batches.is_empty() { self.pending_frame = None; }
            self.raster_dirty = true;
        }
    }

    pub fn adjust_liquify(&mut self, members: &[LiquifyTarget<'_>], amount: f32,
        amend: Option<u64>) -> Result<Vec<layer_core::raster::RasterRevision>, DocumentError> {
        if members.is_empty() { return Err("Missing Liquify target".into()); }
        self.clear_liquify_preview();
        let targets: Vec<_> = members.iter().map(|m| m.target).collect();
        self.require_handed_off(targets.iter().copied())?;
        if amend != Some(self.checkpoint()) || self.pending_up.is_some() || self.pending_frame.is_some() {
            self.flush_pending_edits()?;
        }
        let allowed = self.liquify_stroke_targets(StrokeTool::Brush).map_err(|_| DocumentError::InvalidLayerOperation("Liquify target changed"))?;
        let stroke_id = self.editor.allocate_stroke_id();
        let batches: Vec<_> = members.iter()
            .map(|m| self.liquify_batch(stroke_id, &allowed, m, amount, DabBatchKind::Persistent))
            .collect::<Result<_, _>>()?;
        let revisions: Vec<_> = members.iter().map(|_| layer_core::raster::RasterRevision::pending()).collect();
        let mut edits: Vec<_> = members.iter().zip(&revisions)
            .map(|(m, revision)| Edit::SetRaster { target: m.target, revision: revision.clone() })
            .collect();
        let edit = if edits.len() == 1 { edits.pop().unwrap() } else { Edit::Batch(edits) };
        if amend == Some(self.checkpoint()) {
            self.editor.amend(edit)?;
            self.batches.retain(|batch| !targets.contains(&batch.target)
                || batch.style.liquify.as_ref().is_none_or(|context| context.amount.is_none()));
        } else { self.editor.perform(edit)?; }
        self.release_completed_stroke();
        self.batches.extend(batches);
        self.raster_dirty = true;
        Ok(revisions)
    }

    pub fn apply_edit(&mut self, edit: Edit) -> Result<(), DocumentError> {
        self.apply_edit_inner(edit, None)
    }
    pub fn apply_reserved_edit(&mut self, edit: Edit, reservation: layer_core::MemoryReservation) -> Result<(), DocumentError> {
        self.apply_edit_inner(edit, Some(reservation))
    }
    fn apply_edit_inner(&mut self, mut edit: Edit, reservation: Option<layer_core::MemoryReservation>) -> Result<(), DocumentError> {
        self.clear_liquify_preview();
        self.require_renderer_color(edit.resulting_color(self.document().composition().color))?;
        self.require_edit_handed_off(&edit)?;
        fn source_operations(edit: &mut Edit, document: &Document, batches: &mut Vec<DabBatch>, replacements: &mut Vec<SourceTarget>) {
            let (target, domain, raster, operations) = match edit {
                Edit::Batch(edits) => {
                    for edit in edits { source_operations(edit, document, batches, replacements); }
                    return;
                }
                Edit::SetRaster { target, .. } => { replacements.push(*target); return; }
                Edit::Paint(change) => {
                    let Some(source) = change.value.as_mut() else { return; };
                    (SourceTarget::Paint(change.handle), source.domain, &mut source.raster, &mut source.operations)
                }
                Edit::Coverage(change) => {
                    let Some(source) = change.value.as_mut() else { return; };
                    (SourceTarget::Coverage(change.handle), source.domain, &mut source.raster, &mut source.operations)
                }
                _ => return,
            };
            if let Some(old) = document.target_operations(target) && operations.starts_with(old) {
                Arc::make_mut(operations).drain(..old.len());
            }
            if !operations.is_empty() {
                *raster = layer_core::raster::RasterRevision::pending();
                for (index, operation) in operations.iter().enumerate() {
                    batches.push(DabBatch {
                        preview_end: None,
                        stroke_id: StrokeId(0), target,
                        kind: DabBatchKind::RasterOperation(index as u32),
                        stroke_start: false, stroke_end: false, held_preview: false, first_dab: 0, dab_count: 0, first_stroke_dab: 0,
                        style: DabStyle::for_brush(&BrushSnapshot::default(), StrokeTool::Brush),
                        damage: operation.bounds(domain),
                    });
                }
            } else { replacements.push(target); }
        }
        let mut operation_batches = Vec::new();
        let mut replacements = Vec::new();
        source_operations(&mut edit, self.document(), &mut operation_batches, &mut replacements);
        self.flush_pending_edits()?;
        fn rebuild_needed(document: &Document, edit: &Edit) -> bool {
            match edit {
                Edit::Composition(change) => change.value.as_ref().is_none_or(|next| document.artwork.compositions.get(change.handle)
                    .is_none_or(|old| old.size != next.size || old.color != next.color)),
                Edit::Paint(change) => change.value.as_ref().is_some_and(|next| document.artwork.paint.get(change.handle)
                    .map_or(next.base.is_some(), |old| old.base != next.base || old.domain != next.domain)),
                Edit::Coverage(change) => change.value.as_ref().is_some_and(|next| document.artwork.coverage.get(change.handle)
                    .is_some_and(|old| old.domain != next.domain || old.default_coverage != next.default_coverage)),
                Edit::Batch(edits) => edits.iter().any(|e| rebuild_needed(document, e)),
                _ => false,
            }
        }
        let rebuild = rebuild_needed(self.document(), &edit);
        let changes_composite = edit.changes_image(self.editor.document());
        if let Some(reservation) = reservation { self.editor.perform_reserved(edit, reservation)?; }
        else { self.editor.perform(edit)?; }
        self.release_completed_stroke();
        self.invalidate_live_edit();
        self.clear_provisional_contacts();
        self.recently_published_stamp = None;
        for (target, raster) in &mut self.restore_rasters {
            if replacements.contains(target)
                && let Some(current) = self.editor.document().target_raster(*target)
                && current.try_data().is_some_and(|data| data.is_ok()) { *raster = current.clone(); }
        }
        self.batches.extend(operation_batches);
        self.transform_preview = None;
        self.rebuild_all |= rebuild;
        self.composite_all |= changes_composite;
        Ok(())
    }

    fn flush_pending_edits(&mut self) -> Result<(), DocumentError> {
        let _ = self.publish_ready_stamp_head();
        self.poll_pending_live_original();
        self.poll_live_edit_outcomes();
        self.poll_live_edit_settle();
        if let Some((target, rev, attempt)) = self.live_edit.pending_restore.take() {
            self.live_edit.transient_scene = None;
            self.restore_rasters.retain(|(t, _)| *t != target);
            self.restore_rasters.push((target, rev));
            self.live_edit.frame_tag = Some(crate::live_edit::live_frame_for_restore(attempt, target));
            self.raster_dirty = true;
            self.composite_all = true;
        }
        if self.pending_up.is_some()
            || self.backend.has_pending_submission()
            || self.stamp_journal.has_unpublished()
            || self.live_edit.settle_pending()
        {
            return Err(DocumentError::InvalidLayerOperation("Raster backing is busy; retry the edit"));
        }
        if self.pending_frame.is_some()
            || self
                .batches
                .iter()
                .any(raster_edit_batch)
        {
            if !self.backend.can_submit() || !self.backend.can_capture_raster() {
                return Err(DocumentError::InvalidLayerOperation(
                    "Raster backing is busy; retry the edit",
                ));
            }
            self.render_frame().map_err(|_| {
                DocumentError::InvalidLayerOperation("Could not submit the preceding raster edit")
            })?;
            if self.pending_frame.is_some() {
                return Err(DocumentError::InvalidLayerOperation(
                    "Raster restoration is busy; retry the edit",
                ));
            }
            if self.backend.has_pending_submission() || self.stamp_journal.has_unpublished() {
                return Err(DocumentError::InvalidLayerOperation(
                    "Raster backing is busy; retry the edit",
                ));
            }
        }
        Ok(())
    }

    /// Drain platform input, encode the newest incremental work, and return without
    /// waiting for GPU completion or presentation. Untimed calls publish pending
    /// pen-up boundaries; timed calls animate their settlement.
    pub fn render_frame(&mut self) -> Result<(), EngineError<B::Error>> {
        self.render_frame_inner(None, None)
    }

    /// Timed display-frame entry point. Native and Wasm frontends pass their
    /// monotonic display timestamp so stationary airbrushes advance without the
    /// shared core reading a platform clock.
    pub fn render_frame_at(&mut self, timestamp_ns: u64) -> Result<(), EngineError<B::Error>> {
        self.render_frame_inner(Some(timestamp_ns), None)
    }

    /// Frame entry point for adapters that know both the current monotonic time
    /// and the display's expected presentation time.
    pub fn render_frame_for(
        &mut self,
        timestamp_ns: u64,
        presentation_timestamp_ns: u64,
    ) -> Result<(), EngineError<B::Error>> {
        self.render_frame_inner(Some(timestamp_ns), Some(presentation_timestamp_ns))
    }

    pub fn awaits_contact(&self) -> bool {
        !self.queued_contacts.is_empty()
            || self.input.peek().is_some_and(|event| event.phase == PenPhase::Down && !event.flags.contains(SampleFlags::CORRECTION))
    }

    fn poll_live_edit_outcomes(&mut self) {
        if !self.backend.has_live_edit_outcomes() {
            return;
        }
        while let Some(outcome) = self.backend.take_live_edit_outcome() {
            let Some(split) = self.live_edit.split.take_if(|split| split.owns(&outcome.receipt)) else {
                self.live_edit.handle_outcome(outcome);
                continue;
            };
            self.live_edit.confirm_base(&outcome);
            if !outcome.drawn() {
                self.abandon_live_split(split, outcome.kind);
            } else if split.final_sent {
                self.finish_live_split(split);
            } else {
                self.live_edit.split = Some(split);
            }
        }
    }

    fn finish_live_split(&mut self, split: crate::live_edit::SplitPreview) {
        let frame = split.frame;
        self.live_edit.active_preview = Some(split.single(frame.attempt, None));
        if let Some(transient) = self.live_edit.transient_scene.as_mut().filter(|t| t.scene_id == frame.scene) {
            transient.shown = Some(crate::live_edit::ShownLivePreview { frame, redraw: None });
            self.live_edit.repair_debt = false;
        }
        if let Some((_, gesture_id, edit)) = split.waiting {
            self.promote_waiting_live_value(gesture_id, edit);
        }
    }

    fn abandon_live_split(&mut self, split: crate::live_edit::SplitPreview, kind: layer_render::LiveEditOutcomeKind) {
        self.withdraw_live_edit_attempt(split.frame.attempt, split.frame.target, None);
        self.backend.cancel_active_stamp(split.frame.target, split.frame.attempt);
        self.live_edit.repair_debt = true;
        if let Some((_, gesture_id, edit)) = split.waiting {
            self.promote_waiting_live_value(gesture_id, edit);
            return;
        }
        let attempt = self.live_edit.next_attempt_id();
        self.live_edit.active_preview = Some(split.single(attempt, Some(Arc::clone(&split.dabs))));
        if kind == layer_render::LiveEditOutcomeKind::Refused {
            self.live_edit.fall_back_on_release();
        }
    }

    fn promote_waiting_live_value(&mut self, gesture_id: u64, edit: crate::live_edit::LiveBrushEdit) {
        if self.preview_last_stroke(gesture_id, edit) != crate::live_edit::LiveEditSubmitResult::Accepted
            && self.live_edit.active_preview.is_none()
        {
            self.live_edit.restore_last_good();
        }
    }

    fn poll_live_edit_settle(&mut self) {
        use crate::live_edit::AttemptStage;
        let Some(settle) = self.live_edit.active_settle.as_ref() else {
            return;
        };
        let failed = settle.publication.failed();
        let backed = settle.stage == AttemptStage::FinalSubmitted && settle.publication.host_backed();
        if !backed && !failed {
            return;
        }
        let settle = self.live_edit.active_settle.take().unwrap();
        let Some(editable) = self.live_edit.editable.as_ref() else {
            self.live_edit.transient_scene = None;
            return;
        };
        let target = editable.target;
        let restore_rev = editable.last_good_revision.clone();
        if failed || !crate::live_edit::is_authorized(&self.editor, editable, settle.target_generation) {
            self.live_edit.transient_scene = None;
            if settle.stage != AttemptStage::Queued {
                self.backend.cancel_active_stamp(target, settle.attempt);
            }
            if settle.stage != AttemptStage::Queued || settle.had_transient_before {
                let attempt = self.live_edit.next_attempt_id();
                self.live_edit.pending_restore = Some((target, restore_rev, attempt));
            }
            self.live_edit
                .notices
                .push_back(crate::live_edit::LiveEditNotice::CouldNotRedraw);
            return;
        }
        let pub_rev = settle.publication.clone();
        match self.editor.amend_backed(target, settle.publication) {
            Ok(()) => {
                if let Some(editable) = self.live_edit.editable.as_mut() {
                    editable.last_good_revision = pub_rev;
                    editable.accepted_brush = Some(settle.brush);
                    editable.current_visible_bounds = settle.visible_bounds;
                    editable.repaint_damage_bounds =
                        editable.repaint_damage_bounds.union(settle.visible_bounds);
                }
                self.live_edit.transient_scene = None;
                self.composite_all = true;
            }
            Err(err) => {
                let attempt = self.live_edit.next_attempt_id();
                self.live_edit.transient_scene = None;
                self.live_edit.pending_restore = Some((target, restore_rev, attempt));
                self.live_edit
                    .notices
                    .push_back(crate::live_edit::amend_error_notice(&err));
            }
        }
        self.advance_live_edit_dab_jobs();
    }

    fn restore_live_transient_to_last_good(
        &mut self,
        target: SourceTarget,
        last_good: layer_core::raster::RasterRevision,
    ) -> bool {
        if self.live_edit.transient_scene.take().is_none() {
            return false;
        }
        let attempt = self.live_edit.next_attempt_id();
        self.restore_rasters.retain(|(t, _)| *t != target);
        self.restore_rasters.push((target, last_good));
        self.live_edit.frame_tag = Some(crate::live_edit::live_frame_for_restore(attempt, target));
        self.raster_dirty = true;
        self.composite_all = true;
        true
    }

    fn finish_prepared_live_settle(
        &mut self,
        prep: crate::live_edit::SettlePrep,
        output: crate::live_edit::LiveEditDabOutput,
    ) -> bool {
        use crate::live_edit::{
            ActiveLiveSettle, LiveEditNotice, admit_live_replacement, build_transient_before_scene,
            live_frame_for_restore,
        };
        let crate::live_edit::SettlePrep {
            target_generation,
            target,
            before,
            last_good,
            candidate_brush,
            mut style,
        } = prep;
        let (dabs, bounds) = match output.0.and_then(|(dabs, bounds)| {
            self.expand_live_edit_dabs(target, &mut style, dabs, bounds, crate::live_edit::MAX_LIVE_EDIT_DABS)
        }) {
            Ok(pair) => pair,
            Err(notice) => {
                self.live_edit.notices.push_back(notice);
                return self.restore_live_transient_to_last_good(target, last_good);
            }
        };
        let has_fed =
            style.opacity > 0.0 && dabs.iter().any(|d| crate::live_edit::live_dab_is_fed(&style, d));
        if !has_fed {
            match self.editor.amend_backed(target, before.clone()) {
                Ok(()) => {
                    if let Some(editable) = self.live_edit.editable.as_mut() {
                        editable.last_good_revision = before.clone();
                        editable.accepted_brush = Some(candidate_brush);
                        editable.current_visible_bounds = Rect::EMPTY;
                    }
                    self.live_edit.transient_scene = None;
                    let attempt = self.live_edit.next_attempt_id();
                    self.restore_rasters.retain(|(t, _)| *t != target);
                    self.restore_rasters.push((target, before));
                    self.live_edit.frame_tag = Some(live_frame_for_restore(attempt, target));
                    self.raster_dirty = true;
                    self.composite_all = true;
                    return true;
                }
                Err(err) => {
                    self.live_edit
                        .notices
                        .push_back(crate::live_edit::amend_error_notice(&err));
                    return self.restore_live_transient_to_last_good(target, last_good);
                }
            }
        }
        let tile_bound = match self.live_edit.editable.as_ref().map(|editable| {
            admit_live_replacement(self.editor.document(), editable, &style, &dabs)
        }) {
            Some(Ok(bound)) => bound,
            Some(Err(notice)) => {
                self.live_edit.notices.push_back(notice);
                return self.restore_live_transient_to_last_good(target, last_good);
            }
            None => return false,
        };
        let attempt = self.live_edit.next_attempt_id();
        let candidate = self.live_edit.next_candidate_id();
        let publication = layer_core::raster::RasterRevision::pending();
        publication.bound_pending_tiles(tile_bound);
        let had_transient_before = self.live_edit.transient_scene.is_some() || self.live_edit.pending_restore.is_some() || self.live_edit.repair_debt;
        let scene_id = self.live_edit.next_scene_id();
        let transient = build_transient_before_scene(
            self.editor.document(),
            target,
            &before,
            self.evaluation_context.clone(),
            scene_id,
        );
        let Some(transient) = transient else {
            self.live_edit.notices.push_back(LiveEditNotice::CouldNotRedraw);
            return self.restore_live_transient_to_last_good(target, last_good);
        };
        self.live_edit.pending_restore = None;
        self.live_edit.repair_debt = false;
        self.live_edit.transient_scene = Some(transient);
        self.restore_rasters.retain(|(t, _)| *t != target);
        self.restore_rasters.push((target, before));
        let first_dab = self.dabs.len().min(u32::MAX as usize) as u32;
        let dab_count = dabs.len().min(u32::MAX as usize) as u32;
        self.dabs.extend(dabs);
        push_batches(
            &mut self.batches,
            &self.dabs,
            DabBatch {
                preview_end: None,
                stroke_id: attempt,
                target,
                kind: DabBatchKind::Persistent,
                stroke_start: true,
                stroke_end: true,
                held_preview: false,
                first_dab,
                dab_count,
                first_stroke_dab: 0,
                style,
                damage: bounds,
            },
        );
        self.live_edit.frame_tag = Some(layer_render::LiveEditFrame::new(attempt, candidate, target, layer_render::LiveEditFrameMode::Settle));
        self.live_edit.active_settle = Some(ActiveLiveSettle {
            target_generation,
            attempt,
            brush: candidate_brush,
            visible_bounds: bounds,
            publication,
            stage: crate::live_edit::AttemptStage::Queued,
            had_transient_before,
        });
        self.composite_all = true;
        true
    }

    fn advance_live_edit_dab_jobs(&mut self) {
        self.start_next_accepted_settle_job();
        if self.live_edit.settle_pending()
            || !self.batches.is_empty()
            || self.active_stroke.is_some()
            || self.pending_up.is_some()
            || self.stamp_journal.has_unpublished()
            || self.editor.has_unpublished_rasters()
            || self.latest_provisional_contact().is_some()
            || self.live_edit.editable.is_none()
        {
            return;
        }
        if let Some(pending_edit) = self.live_edit.active_preview.as_mut().and_then(|p| p.pending_edit.take()) {
            let brush = self.live_edit.editable.as_ref().and_then(|e| pending_edit.apply(e.accepted_brush()));
            if brush.is_none() {
                self.cancel_live_edit_preview(None);
                return;
            }
            if let Some(preview) = self.live_edit.active_preview.as_mut() {
                preview.brush = brush;
            }
        }
        let Some((target_generation, brush)) = self
            .live_edit
            .active_preview
            .as_ref()
            .filter(|p| p.needs_submit && !p.fallback_on_release && p.prepared.is_none() && p.pending_job_id.is_none())
            .and_then(|p| Some((p.target_generation, p.brush.clone()?)))
        else {
            return;
        };
        let authorized = self.live_edit.editable.as_ref().is_some_and(|e| crate::live_edit::is_authorized(&self.editor, e, target_generation));
        let Some((id, style)) = authorized.then(|| self.queue_live_preview_job(target_generation, &brush)).flatten() else {
            self.cancel_live_edit_preview(None);
            return;
        };
        if let Some(preview) = self.live_edit.active_preview.as_mut() {
            (preview.pending_job_id, preview.pending_style, preview.needs_submit) = (Some(id), Some(style), false);
        }
    }

    fn start_next_accepted_settle_job(&mut self) {
        use crate::live_edit::{
            LiveEditDabJob, LiveEditNotice, MAX_LIVE_EDIT_DABS, SettlePrep, is_authorized,
            resolve_live_brush_and_style,
        };
        if !self.batches.is_empty()
            || self.active_stroke.is_some()
            || self.pending_up.is_some()
            || self.stamp_journal.has_unpublished()
            || self.editor.has_unpublished_rasters()
            || self.latest_provisional_contact().is_some()
            || self.live_edit.active_settle.is_some()
            || self.live_edit.in_flight_settle.is_some()
            || self.live_edit.prepared_settle.is_some()
            || self.live_edit.editable.is_none()
        {
            return;
        }
        while let Some(accepted) = self.live_edit.accepted_settles.pop_front() {
            let prepared_info = {
                let Some(editable) = self.live_edit.editable.as_ref() else {
                    break;
                };
                if !is_authorized(&self.editor, editable, accepted.target_generation) {
                    self.live_edit.notices.push_back(LiveEditNotice::CouldNotRedraw);
                    continue;
                }
                let Some(candidate_brush) = accepted.edit.apply(editable.accepted_brush()) else {
                    self.live_edit.notices.push_back(LiveEditNotice::CouldNotRedraw);
                    continue;
                };
                let Some((resolved_brush, style)) =
                    resolve_live_brush_and_style(&self.backend, self.editor.document(), editable, &candidate_brush)
                else {
                    self.invalidate_live_edit();
                    return;
                };
                let space = self.editor.document().composition().color.space;
                (
                    SettlePrep {
                        target_generation: accepted.target_generation,
                        target: editable.target,
                        before: editable.before.clone(),
                        last_good: editable.last_good_revision.clone(),
                        candidate_brush,
                        style,
                    },
                    editable.seed_stroke_id,
                    Arc::clone(&editable.stroke),
                    Arc::clone(&editable.live_holds),
                    resolved_brush,
                    space,
                )
            };
            let (prep, seed_stroke_id, stroke, live_holds, resolved_brush, space) = prepared_info;
            let job_id = self.live_edit.next_dab_job_id();
            self.live_edit.in_flight_settle = Some((job_id, prep));
            self.live_edit.pending_dab_job = Some(LiveEditDabJob {
                id: job_id,
                target_generation: accepted.target_generation,
                is_settle: true,
                stroke,
                live_holds,
                seed_stroke_id,
                brush: resolved_brush,
                space,
                max_dabs: MAX_LIVE_EDIT_DABS,
            });
            return;
        }
        if self.live_edit.active_preview.is_none() && self.live_edit.split.is_none() {
            self.live_edit.restore_last_good();
        }
    }

    fn prepare_live_edit_frame(&mut self) {
        use crate::live_edit::live_frame_for_restore;
        self.live_edit.frame_tag = None;
        if !self.batches.is_empty()
            || self.active_stroke.is_some()
            || self.pending_up.is_some()
            || self.stamp_journal.has_unpublished()
            || self.editor.has_unpublished_rasters()
        {
            return;
        }
        if let Some((target, rev, attempt)) = self.live_edit.pending_restore.take() {
            self.live_edit.transient_scene = None;
            if self
                .editor
                .document()
                .target_raster(target)
                .is_some_and(|cur| cur.identity() == rev.identity())
            {
                self.restore_rasters.retain(|(t, _)| *t != target);
                self.restore_rasters.push((target, rev));
                self.live_edit.frame_tag = Some(live_frame_for_restore(attempt, target));
                self.raster_dirty = true;
                self.composite_all = true;
                return;
            }
        }
        if self.live_edit.active_settle.is_none()
            && let Some((prep, dabs_result)) = self.live_edit.prepared_settle.take()
            && self.finish_prepared_live_settle(prep, dabs_result)
        {
            return;
        }
        self.advance_live_edit_dab_jobs();
        if self.live_edit.active_settle.is_none() && !self.prepare_live_preview_frame() {
            self.repeat_shown_preview();
        }
    }

    fn repeat_shown_preview(&mut self) {
        if let Some(split) = self.live_edit.split.as_ref().filter(|split| split.final_sent) {
            self.live_edit.frame_tag = Some(split.frame);
            return;
        }
        let shown = self.live_edit.transient_scene.as_ref().map(|t| t.shown.as_ref());
        if self.live_edit.repair_debt && self.live_edit.split.is_none() && shown.is_some_and(|shown| shown.is_none()) {
            self.live_edit.restore_last_good();
            return self.prepare_live_edit_frame();
        }
        let Some(shown) = shown.flatten() else {
            return;
        };
        self.live_edit.frame_tag = Some(shown.frame);
        if let Some(dabs) = shown.redraw.clone() {
            self.push_live_preview_batch(shown.frame, &dabs);
        }
    }

    fn push_live_preview_batch(&mut self, frame: layer_render::LiveEditFrame, (style, dabs, _): &crate::live_edit::LiveDabs) {
        let first_dab = self.dabs.len().min(u32::MAX as usize) as u32;
        self.dabs.extend_from_slice(dabs);
        self.batches.push(DabBatch {
            preview_end: None,
            stroke_id: frame.attempt,
            target: frame.target,
            kind: DabBatchKind::Preview,
            stroke_start: true,
            stroke_end: false,
            held_preview: false,
            first_dab,
            dab_count: dabs.len().min(u32::MAX as usize) as u32,
            first_stroke_dab: 0,
            style: style.clone(),
            damage: style.damage(dabs),
        });
    }

    fn prepare_live_preview_frame(&mut self) -> bool {
        use crate::live_edit::{build_transient_before_scene, is_authorized, live_dab_is_fed};
        let Some(preview) = self
            .live_edit
            .active_preview
            .as_ref()
            .filter(|p| !p.fallback_on_release && !self.live_edit.settle_pending())
        else {
            return false;
        };
        let Some(editable) = self.live_edit.editable.as_ref() else {
            self.live_edit.active_preview = None;
            return false;
        };
        if !is_authorized(&self.editor, editable, preview.target_generation) {
            self.invalidate_live_edit();
            return false;
        }
        let Some(dabs) = preview.prepared.clone().filter(|_| preview.needs_submit) else {
            return false;
        };
        let (target, before) = (editable.target, editable.before.clone());
        let has_fed = dabs.0.opacity > 0.0 && dabs.1.iter().any(|d| live_dab_is_fed(&dabs.0, d));
        let (attempt, candidate) = (preview.attempt, preview.candidate);
        if self.live_edit.transient_scene.is_none() {
            let scene_id = self.live_edit.next_scene_id();
            let Some(transient) = build_transient_before_scene(
                self.editor.document(),
                target,
                &before,
                self.evaluation_context.clone(),
                scene_id,
            ) else {
                self.invalidate_live_edit();
                return false;
            };
            self.live_edit.transient_scene = Some(transient);
        }
        let carried_before = !self.live_edit.base_confirmed();
        if carried_before {
            self.restore_rasters.retain(|(t, _)| *t != target);
            self.restore_rasters.push((target, before));
        }
        let mode = if has_fed {
            layer_render::LiveEditFrameMode::Preview
        } else {
            layer_render::LiveEditFrameMode::IntentionalEmpty
        };
        let frame = layer_render::LiveEditFrame {
            scene: self.live_edit.transient_scene.as_ref().map_or(0, |t| t.scene_id),
            ordinal: self.live_edit.next_ordinal(),
            carried_before,
            ..layer_render::LiveEditFrame::new(attempt, candidate, target, mode)
        };
        if let Some(preview) = self.live_edit.active_preview.as_mut() {
            preview.visible_bounds = dabs.2;
            preview.needs_submit = false;
            preview.ordinal = frame.ordinal;
        }
        if has_fed {
            self.push_live_preview_batch(frame, &dabs);
        }
        self.live_edit.frame_tag = Some(frame);
        self.composite_all = true;
        true
    }

    fn split_live_preview(&mut self, frame: layer_render::LiveEditFrame) {
        let Some(preview) = self.live_edit.active_preview.take_if(|p| p.attempt == frame.attempt && p.prepared.is_some()) else {
            return;
        };
        if let Some(transient) = self.live_edit.transient_scene.as_mut() {
            transient.shown = None;
        }
        self.live_edit.repair_debt = true;
        let (target_generation, gesture_id, dabs) = (preview.target_generation, preview.gesture_id, preview.prepared.unwrap());
        self.live_edit.split = Some(crate::live_edit::SplitPreview { target_generation, gesture_id, frame, dabs, final_sent: false, waiting: None });
    }

    fn render_frame_inner(
        &mut self,
        timestamp_ns: Option<u64>,
        presentation_timestamp_ns: Option<u64>,
    ) -> Result<(), EngineError<B::Error>> {
        #[cfg(any(test, feature = "bench"))]
        let started = web_time::Instant::now();
        let rendered = self.render_and_submit_frame(timestamp_ns, presentation_timestamp_ns);
        #[cfg(any(test, feature = "bench"))]
        {
            self.metrics.frame_ms = started.elapsed().as_secs_f64() * 1e3;
        }
        rendered
    }

    fn render_and_submit_frame(
        &mut self,
        timestamp_ns: Option<u64>,
        presentation_timestamp_ns: Option<u64>,
    ) -> Result<(), EngineError<B::Error>> {
        if let Some(active) = &mut self.active_stroke {
            active.tip.frame_lift = None;
        }
        self.frame_clock_ns = timestamp_ns;
        if let Some(presentation_ns) = presentation_timestamp_ns { self.presented(presentation_ns); }
        let view = self.view();
        if self.stamp_journal.has_unpublished() && self.awaits_contact() {
            self.backend.expedite_pending_merge();
        }
        match self.backend.poll_pending(view) {
            Err(error) if B::is_memory_refusal(&error) => if !self.refuse_reported_edits()? {
                self.metrics.stroke_memory_refusals = self.metrics.stroke_memory_refusals.saturating_add(1);
            },
            result => result.map_err(EngineError::Backend)?,
        }
        if let Some((cells, gpu_ms, live_preview)) = self.backend.take_paint_timing() {
            if live_preview {
                self.live_preview_grant.target_ms = 250. / f64::from(self.display_rate().unwrap_or(60).max(1));
                self.live_preview_grant.observe(cells, gpu_ms);
            } else {
                self.paint_grant.observe(cells, gpu_ms);
            }
        }
        self.poll_wet().map_err(EngineError::Document)?;
        self.publish_ready_stamp_head()?;
        self.poll_pending_live_original();
        self.poll_live_edit_outcomes();
        self.poll_live_edit_settle();
        if self.can_park() { self.editor.flush_memory(); }
        if !self.backend.can_submit() {
            return Ok(());
        }
        if let Some(frame) = self.pending_frame.take() {
            if !frame.held || !self.cancels_held_contact() { return self.submit_prepared_frame(frame); }
            self.rebuild_all |= frame.reset;
        }
        if self.capture_pending() {
            return Ok(());
        }
        self.retire_completed_stroke();
        self.replay_retouch_misses().map_err(EngineError::Document)?;
        if self.settings.retouch.is_some() {
            self.refresh_retouch();
        }
        let input_limit_finished=self.finish_over_budget_contact()?;
        let mut rebuilt = false;
        let replaying_completed = self.completed_replay_pending();
        if self.rebuild_all || self.rebuild_completed {
            rebuilt |= self.rebuild_all;
            self.build_full_scene();
            self.rebuild_all = false;
        }
        if !input_limit_finished
            && !replaying_completed
            && !self
                .batches
                .iter()
                .any(|b| matches!(b.kind, DabBatchKind::RasterOperation(_)) || b.stroke_end)
        {
            self.process_input()?;
        }
        let awaiting_boundary = self
            .input
            .peek()
            .is_some_and(|e| e.phase == PenPhase::Up || e.flags.contains(SampleFlags::CORRECTION));
        let silence = self.rest_silence_micros(timestamp_ns, awaiting_boundary);
        self.advance_finalized_prefix(silence);
        if silence > 0 {
            self.append_rest(silence);
        }
        self.observe_live_hold(timestamp_ns, awaiting_boundary);
        self.release_taper(Release::Settled);
        if self.rebuild_all || self.rebuild_completed {
            rebuilt |= self.rebuild_all;
            self.build_full_scene();
            self.rebuild_all = false;
        }
        let awaiting_up = self.input.peek().is_some_and(|e| e.phase == PenPhase::Up);
        self.build_predicted_preview(timestamp_ns, presentation_timestamp_ns, awaiting_up);
        self.prepare_live_edit_frame();
        self.composite_all |= rebuilt;
        crate::symmetry::place_copies(&mut self.batches, &mut self.dabs);

        let time = timestamp_ns.filter(|now| *now != 0 && !self.effects_paused).map_or(self.animation_time, |now| {
            self.animation_seed + now.saturating_sub(*self.animation_origin_ns.get_or_insert(now)) as f32 * 1e-9
        });
        let (steps, live_work) = self.plan_frame_steps();
        let ink = self.preview_ink.take();
        self.submit_prepared_frame(PreparedFrame { reset: rebuilt, time, steps, held: false, shared_dabs: None, live_work, ink })
    }

    fn current_frame_grant(&self) -> u64 {
        if self.live_edit.frame_tag.is_some_and(|tag| tag.mode == layer_render::LiveEditFrameMode::Preview)
            && self.batches.iter().any(|b| b.kind == DabBatchKind::Preview && b.style.is_stamp())
        {
            self.live_preview_grant.cells
        } else {
            self.paint_grant.cells
        }
    }

    fn plan_frame_steps(&mut self) -> (Option<frame_steps::FrameSteps>, u64) {
        self.number_stroke_dabs();
        let pair_limit = self.live_edit.frame_tag.and_then(|tag| match tag.mode {
            layer_render::LiveEditFrameMode::Preview => Some(layer_render::LIVE_EDIT_PREVIEW_PAIRS),
            layer_render::LiveEditFrameMode::Settle => Some(layer_render::MAX_STAMP_PAIRS_PER_SUBMISSION),
            _ => None,
        });
        frame_steps::FrameSteps::new(
            self.editor.document(), &self.batches, &self.dabs, self.current_frame_grant(), pair_limit,
        )
    }

    fn number_stroke_dabs(&mut self) {
        layer_render::number_stroke_dabs(&mut self.batches, self.stroke_dabs.clone());
    }

    fn carry_stroke_dabs(&mut self) {
        for batch in self.batches.iter().filter(|batch| batch.kind == DabBatchKind::Persistent) {
            self.stroke_dabs.insert((batch.stroke_id, batch.target), batch.first_stroke_dab + u64::from(batch.dab_count));
        }
        let active = self.active_stroke.as_ref().map(|active| active.id);
        self.stroke_dabs.retain(|(stroke, _), _| Some(*stroke) == active);
    }

    fn submit_prepared_frame(
        &mut self,
        frame: PreparedFrame,
    ) -> Result<(), EngineError<B::Error>> {
        self.number_stroke_dabs();
        let grant = self.current_frame_grant();
        let document = self.editor.document();
        let step = frame.steps.map(|steps| {
            steps.next(document, &self.batches, &self.dabs, grant)
        });
        let shared_dabs = if frame.steps.is_some() && !self.dabs.is_empty() {
            Some(frame.shared_dabs.clone().unwrap_or_else(|| Arc::from(self.dabs.as_slice())))
        } else {
            None
        };
        let commit_rasters = step.as_ref().is_none_or(|(_, _, next)| next.is_none());
        let dab_batches: &[DabBatch] = step.as_ref().map_or(&self.batches, |(batches, _, _)| batches);
        let (ink, credited, settled) = self.published_ink(dab_batches, frame.ink, commit_rasters);
        let live_tag = self.live_edit.frame_tag.map(|mut tag| {
            let plan = step.as_ref().map(|(_, plan, _)| *plan);
            (tag.sub_range, tag.tile_size) = (plan.and_then(|p| p.sub_range), plan.and_then(|p| p.tile_size));
            tag.step_work = plan.map_or(frame.live_work, |p| p.cost.work);
            tag
        });
        let owned_stamp_publication = if commit_rasters {
            self.stamp_journal
                .closed()
                .and_then(|head| {
                    let pub_rev = head.publication.as_ref()?;
                    let ends_head = dab_batches.iter().any(|batch| {
                        batch.kind == DabBatchKind::Persistent
                            && batch.style.is_stamp()
                            && batch.stroke_id == head.stroke_id
                            && batch.stroke_end
                    });
                    (ends_head && pub_rev.try_data().is_none()).then(|| (head.target, pub_rev.clone()))
                })
                .or_else(|| {
                    let settle = self.live_edit.active_settle.as_ref()?;
                    let target = self.live_edit.editable.as_ref()?.target;
                    let ends_settle = dab_batches.iter().any(|batch| {
                        batch.kind == DabBatchKind::Persistent
                            && batch.stroke_id == settle.attempt
                            && batch.stroke_end
                    });
                    (ends_settle && settle.publication.try_data().is_none())
                        .then(|| (target, settle.publication.clone()))
                })
        } else {
            None
        };
        let full_replace = self.scene_preview.as_ref().is_some_and(|preview| preview.full_replace);
        let scene = self
            .scene_preview
            .as_ref()
            .map(|preview| preview.scene.view())
            .or_else(|| self.live_edit.transient_scene.as_ref().map(|t| t.scene.view()))
            .unwrap_or_else(|| self.editor.document().scene());
        let packet = FramePacket {
            time_seconds: frame.time,
            view: self.view(),
            document_extent: [self.editor.document().composition().size[0], self.editor.document().composition().size[1]],
            scene,
            inspect_mask: if full_replace { None } else { self.editor.document().working.inspect_mask },
            selection_overlays: if full_replace { None } else { Some(&self.editor.document().working.selection_overlays) },
            dabs: &self.dabs,
            dab_batches,
            restore_rasters: &self.restore_rasters,
            stamp_publication: owned_stamp_publication.as_ref().map(|(target, revision)| (*target, revision)),
            reset_layers: frame.reset,
            commit_rasters,
            composite_all: self.composite_all,
            blend_space: self.editor.document().composition().blend,
        };
        let selection = (!full_replace).then(|| self.display_selection().map(|s| s.into_owned())).flatten();
        self.backend.set_vector_selection(if full_replace { None } else { self.editor.document().working.vector_items.as_ref() });
        self.backend.set_working_layer(if full_replace { None } else { self.editor.document().working.occurrence });
        self.backend.set_live_edit_frame(live_tag);
        self.backend.set_scene_preview_active(self.scene_preview.is_some());
        self.backend.set_shared_dabs(shared_dabs.clone());
        self.backend.prepare_liquify(self.liquify_targets());
        let result = self
            .backend
            .set_selection_outline(selection.as_ref())
            .and_then(|_| {
                self.backend
                    .set_transform_preview(self.transform_preview.as_ref())
            });
        let operation = packet.operation();
        let result = match result.map(|()| self.backend.submission_turn(packet, self.transform_preview.as_ref())) {
            Ok(SubmissionTurn::Ready(ready)) => {
                self.backend.set_ink(ink);
                self.backend.submit_ready(ready, packet).map_err(|e| (None, e))
            }
            Ok(SubmissionTurn::Held) => { self.pending_frame = Some(PreparedFrame { held: true, shared_dabs, ..frame }); return Ok(()); }
            Ok(SubmissionTurn::Refused(refusal, error)) => Err((Some(refusal), error)),
            Err(error) => Err((None, error)),
        };
        let result = match result {
            Ok(()) => Ok(()),
            Err((refusal, error)) => {
                for restore in layer_render::refuse_wet_restores(&mut self.backend, packet.restore_rasters) { self.wet.acknowledge(restore); }
                if B::is_memory_refusal(&error) {
                    if let Some(refusal) = refusal { return self.refuse_operation(refusal); }
                    let (drawn, hits) = self.admitted_samples.last().filter(|_| self.active_stroke.as_ref().is_some_and(|active| active.id == operation)).map_or((0, 0), |(dabs, hits, _)| (*dabs, *hits));
                    let refusal = self.backend.take_refused_stroke().unwrap_or(layer_render::Refusal { stroke: operation, drawn, hits });
                    self.refuse_operation(refusal)?;
                    return self.refuse_reported_edits().map(drop);
                }
                Err(EngineError::Backend(error))
            }
        };
        if result.is_ok() {
            self.ink = ink.mark;
            self.ink_ledger.credit(credited);
            self.unsettled_strokes.drain(..settled);
            for batch in packet
                .dab_batches
                .iter()
                .filter(|b| b.kind == DabBatchKind::Persistent && b.style.is_stamp() && b.stroke_end)
            {
                self.stamp_journal.finalize_seal(batch.stroke_id);
            }
        } else {
            self.ink_ledger = Default::default();
            self.unsettled_strokes.clear();
        }
        if result.is_ok() && let Some(active) = &self.active_stroke {
            let own = |batch: &&DabBatch| batch.stroke_id == active.id && batch.target == active.target && batch.kind == DabBatchKind::Persistent;
            if packet.dab_batches.iter().filter(own).any(|batch| batch.stroke_start) { self.admitted_samples.clear(); }
            let dabs: u64 = packet.dab_batches.iter().filter(own).map(|batch| u64::from(batch.primary_count(packet.dabs))).sum();
            let hits: u64 = packet.dab_batches.iter().filter(own).map(|batch| u64::from(batch.dab_count)).sum::<u64>() - dabs;
            let (total, total_hits, samples) = self.admitted_samples.last().copied().unwrap_or_default();
            if dabs + hits != 0 { self.admitted_samples.push((total + dabs, total_hits + hits, if commit_rasters { self.finalized_real_points } else { samples })); }
        }
        if result.is_ok() {
            let active = self.active_stroke.as_ref().map(|active| active.id);
            self.wet.capture_receipt(packet, self.completed_publication.as_ref());
            if self.wet.submitted(packet.dab_batches, commit_rasters, active) && let Some(active) = &mut self.active_stroke { active.wet_submitted = true; }
        }

        self.metrics.frames = self.metrics.frames.saturating_add(1);
        if result.is_ok() && !commit_rasters {
            self.restore_rasters.clear();
            self.pending_frame = Some(PreparedFrame {
                reset: false, time: frame.time, steps: step.unwrap().2, held: false, shared_dabs, live_work: 0, ink: frame.ink,
            });
            if let Some(live) = self.live_edit.frame_tag {
                if live.mode == layer_render::LiveEditFrameMode::Preview {
                    self.split_live_preview(live);
                } else if let Some(settle) = self.live_edit.active_settle.as_mut().filter(|s| s.attempt == live.attempt) {
                    settle.stage = crate::live_edit::AttemptStage::Started;
                }
            }
            return Ok(());
        }
        if result.is_ok() { self.carry_stroke_dabs(); }
        self.dabs.clear();
        self.batches.clear();
        self.restore_rasters.clear();
        let finished_tag = self.live_edit.frame_tag.take();
        if result.is_ok()
            && let Some(live) = finished_tag
        {
            if matches!(
                live.mode,
                layer_render::LiveEditFrameMode::Preview | layer_render::LiveEditFrameMode::IntentionalEmpty
            ) {
                if let Some(split) = self.live_edit.split.as_mut().filter(|split| split.frame.attempt == live.attempt) {
                    split.final_sent = true;
                }
                self.live_edit.note_shown_preview(live);
            } else if live.mode == layer_render::LiveEditFrameMode::Settle
                && let Some(s) = self.live_edit.active_settle.as_mut().filter(|s| s.attempt == live.attempt)
            {
                s.stage = crate::live_edit::AttemptStage::FinalSubmitted;
            } else if live.mode == layer_render::LiveEditFrameMode::Restore {
                self.live_edit.repair_debt = false;
            }
        }
        if result.is_err() {
            self.rebuild_all = true;
            if let Some(split) = self.live_edit.split.take_if(|split| finished_tag.is_some_and(|live| live.attempt == split.frame.attempt)) {
                self.abandon_live_split(split, layer_render::LiveEditOutcomeKind::Refused);
            }
            let failed_pub = owned_stamp_publication.map(|(_, rev)| rev).or_else(|| {
                finished_tag
                    .filter(|live| live.mode == layer_render::LiveEditFrameMode::Settle)
                    .and_then(|live| self.live_edit.active_settle.as_ref().filter(|s| s.attempt == live.attempt))
                    .map(|s| s.publication.clone())
            });
            if let Some(pub_rev) = failed_pub {
                if pub_rev.try_data().is_none() {
                    let _ = pub_rev.publish(Err("Stroke submission failed".into()));
                }
                if self.live_edit.active_settle.as_ref().is_some_and(|s| s.publication.identity() == pub_rev.identity()) {
                    self.poll_live_edit_settle();
                } else {
                    self.reject_stamp_head("Stroke submission failed".into());
                }
            } else if self.stamp_journal.closed().is_some_and(|h| h.closing) {
                if let Some(pub_rev) = self
                    .stamp_journal
                    .closed()
                    .and_then(|h| h.publication.clone())
                {
                    let _ = pub_rev.publish(Err("Stroke submission failed".into()));
                }
                self.reject_stamp_head("Stroke submission failed".into());
            }
        } else {
            self.animation_time = frame.time;
            self.evaluation_context = self.backend.evaluation_context();
            self.composite_all = false;
            self.raster_dirty = false;
            self.editor.finish_raster_submission();
            let handed = Some((self.document().owner, self.document().revision));
            if self.handed_rasters.0 != handed { self.handed_rasters = (handed, pending_rasters(self.document()).cloned().collect()); }
            self.publish_ready_stamp_head()?;
            self.poll_pending_live_original();
            self.poll_live_edit_outcomes();
            self.poll_live_edit_settle();
        }
        result
    }

    fn rest_silence_micros(&self, timestamp_ns: Option<u64>, awaiting_boundary: bool) -> u32 {
        if awaiting_boundary || self.pending_up.is_some() { return 0; }
        let (Some(now_ns), Some(active)) = (timestamp_ns, self.active_stroke.as_ref()) else { return 0; };
        let timed = active.brush.path.continuous_rate_hz > 0.0
            || active.brush.active_second_brush().is_some_and(|s| s.brush.path.continuous_rate_hz > 0.0);
        if !timed || self.builder.real_points().len() >= MAX_CONTACT_POINTS { return 0; }
        active.last_real_frame_ns.map_or(0, |last_ns| (now_ns.saturating_sub(last_ns) / 1_000).min(u64::from(u32::MAX)) as u32)
    }

    fn observe_live_hold(&mut self, timestamp_ns: Option<u64>, awaiting_boundary: bool) {
        if awaiting_boundary || self.pending_up.is_some() {
            return;
        }
        let Some(now_ns) = timestamp_ns else {
            return;
        };
        let count = self.builder.real_points().len();
        if count == 0 || count >= MAX_CONTACT_POINTS {
            return;
        }
        let Some(active) = self.active_stroke.as_mut() else {
            return;
        };
        if !active.live_eligible_brush || !active.brush.is_stamp() {
            return;
        }
        let Some(last_ns) = active.last_real_frame_ns else {
            return;
        };
        let silence = (now_ns.saturating_sub(last_ns) / 1_000).min(u64::from(u32::MAX)) as u32;
        if silence == 0 {
            return;
        }
        let mark = count.min(u32::MAX as usize) as u32;
        if let Some(last) = active.live_holds.last_mut().filter(|(n, _)| *n == mark)
            && silence.saturating_sub(active.live_hold_anchor_silence) < 250_000
        {
            last.1 = last.1.max(silence);
            return;
        }
        if active.live_holds.len() < crate::live_edit::MAX_EDITABLE_HOLDS {
            active.live_hold_anchor_silence = silence;
            active.live_holds.push((mark, silence));
        } else {
            active.live_holds_overflow = true;
        }
    }

    fn append_rest(&mut self, silence_micros: u32) {
        let count = self.builder.real_points().len();
        if count == 0 || self.finalized_real_points < count { return; }
        let Some(active) = self.active_stroke.as_ref() else { return; };
        let chunked = matches!(active.style.execution, BrushExecution::Smudge | BrushExecution::Liquify);
        let start = if chunked { self.pending_chunk_dabs.len() } else { self.dabs.len() };
        let Some(mut damage) = self.dab_generator.append_rest(
            silence_micros, &active.brush, if chunked { &mut self.pending_chunk_dabs } else { &mut self.dabs },
        ) else { return; };
        let mark = count.min(u32::MAX as usize) as u32;
        let active = self.active_stroke.as_mut().expect("stroke remains active");
        let untapered_stamp = active.brush.is_stamp() && active.taper.is_none();
        if untapered_stamp {
            active.rests.push((mark, silence_micros));
        } else if let Some(last) = active.rests.last_mut().filter(|(n, _)| *n == mark) {
            last.1 = silence_micros;
        } else {
            active.rests.push((mark, silence_micros));
        }
        if chunked { self.flush_material_chunks(false); return; }
        damage = damage.union(self.dab_generator.drain_second(&mut self.dabs));
        if self.admit_stroke_dabs(start) {
            let active = self.active_stroke.as_ref().expect("stroke remains active");
            damage = active.style.damage(&self.dabs[start..]);
        }
        self.push_persistent_dabs(start, damage);
    }

    fn advance_finalized_prefix(&mut self, silence_micros: u32) {
        if self.pending_up.is_some() { return; }
        let Some(active) = self.active_stroke.as_ref() else {
            return;
        };
        let real = self.builder.real_points();
        let geometry = if active.feedback.enabled && !(active.style.stamp_wet_mix() && !active.target.is_coverage()) {
            finalized_count_at(real, self.finalized_real_points, silence_micros)
        } else {
            real.len()
        };
        let count = if self.estimates.live.is_empty() {
            geometry
        } else {
            // A driver may never resolve its estimated sensor values. Give updates
            // the maximum feedback window.
            let cutoff = real.last().map_or(0, |point| point.elapsed_micros.saturating_add(silence_micros).saturating_sub(MAX_FINALIZATION_LAG_MICROS));
            self.estimates.frontier(geometry, cutoff)
        };
        if self.finalized_real_points >= count {
            return;
        }
        while self.finalized_real_points < count {
            self.append_real_point(self.finalized_real_points, false);
        }
        self.estimates.seal(self.finalized_real_points);
    }

    fn finalize_active_tail(&mut self) {
        let count = self.builder.real_points().len();
        if self.finalized_real_points == count {
            self.append_real_dab(None, true);
        }
        while self.finalized_real_points < count {
            self.append_real_point(self.finalized_real_points, self.finalized_real_points + 1 == count);
        }
    }

    fn append_real_point(&mut self, index: usize, terminal: bool) {
        let point = self.builder.real_points()[index];
        self.append_real_dab(Some((point, index)), terminal);
        self.finalized_real_points = index + 1;
        if self.ink_observed && !self.holds_back_dabs() {
            self.batch_ink_through(index + 1);
        }
    }

    pub fn observe_ink(&mut self, observed: bool) {
        self.ink_observed = observed;
        self.builder.record_sample_times(observed);
        if !observed {
            (self.ink_ledger, self.preview_ink, self.unpainted_tail) = Default::default();
            self.unsettled_strokes.clear();
        }
    }

    pub fn take_unpainted_ink(&mut self) -> Option<(u64, InkMark)> {
        self.unpainted_tail.take()
    }

    fn first_sample_after(&self, ns: u64) -> Option<u64> {
        (0..self.builder.real_points().len()).find_map(|index| self.builder.sample_ns_through(index).filter(|&sample| sample > ns))
    }

    fn ink_mark_through(&self, points: usize) -> Option<InkMark> {
        let real = &self.builder.real_points()[..points.min(self.builder.real_points().len())];
        let points = self.dab_generator.staged_from_micros()
            .map_or(real.len(), |staged| real.partition_point(|point| point.elapsed_micros < staged));
        let active = self.active_stroke.as_ref()?;
        let through_ns = points.checked_sub(1).and_then(|last| self.builder.sample_ns_through(last))?;
        Some(InkMark { stroke: active.id, through_ns })
    }

    fn published_ink(&self, batches: &[DabBatch], preview: Option<InkMark>, commit_rasters: bool) -> (layer_render::InkFrame, usize, usize) {
        if !self.ink_observed {
            return Default::default();
        }
        use crate::ink_ledger::paints;
        let preview = preview.filter(|mark| paints(batches, DabBatchKind::Preview, mark.stroke));
        let (credited, painted) = self.ink_ledger.reached(batches).unzip();
        let mark = InkMark::advanced(InkMark::advanced(self.ink, painted), preview);
        let canvas_update = mark.is_some_and(|mark| {
            paints(batches, DabBatchKind::Persistent, mark.stroke) || preview.is_some() && Some(mark) != self.ink
        });
        let credited = credited.unwrap_or(0);
        let settled = if commit_rasters && !self.late_raster_work() {
            self.unsettled_strokes.iter().take_while(|stroke| !self.ink_ledger.holds(credited, **stroke)).count()
        } else {
            0
        };
        let final_stroke = settled.checked_sub(1).map(|last| self.unsettled_strokes[last]);
        (layer_render::InkFrame { mark, canvas_update, final_stroke }, credited, settled)
    }

    fn late_raster_work(&self) -> bool {
        self.rebuild_completed
            || self.backend.has_pending_submission()
            || self.live_edit.settle_pending()
            || self.batches.iter().any(|batch| matches!(batch.kind, DabBatchKind::RasterOperation(_)))
    }

    fn holds_back_dabs(&self) -> bool {
        !self.pending_chunk_dabs.is_empty()
            || self.active_stroke.as_ref().is_some_and(|active| active.taper.is_some())
    }

    fn batch_ink_through(&mut self, points: usize) {
        if !self.ink_observed { return; }
        let (Some(active), Some(mark)) = (self.active_stroke.as_ref(), self.ink_mark_through(points)) else { return };
        let (id, target) = (active.id, active.target);
        let pushed = self.batches
            .iter()
            .filter(|batch| batch.kind == DabBatchKind::Persistent && batch.stroke_id == id && batch.target == target)
            .fold(self.stroke_dabs.get(&(id, target)).copied().unwrap_or(0), |next, batch| {
                (if batch.stroke_start { 0 } else { next }) + u64::from(batch.dab_count) * crate::symmetry::placed_copies(&batch.style) as u64
            });
        self.ink_ledger.paint_through(target, pushed + (active.wet.pending.len() * crate::symmetry::placed_copies(&active.style)) as u64, mark);
    }

    /// Retire queued and active input after a renderer stops. Only already
    /// submitted raster boundaries belong to history; CPU-only sample draining
    /// cannot create a saveable raster edit. The producer must be quiescent.
    pub fn discard_unsubmitted_input(&mut self) {
        while self.input.pop().is_some() {}
        self.queued_contacts.clear();
        self.ruler_overrides.clear();
        self.contact_settings = None;
        self.handed_rasters = Default::default();
        self.fail_unsubmitted_edits("Renderer stopped before raster submission");
        self.renderer_stopped();
    }

    fn refuse_reported_edits(&mut self) -> Result<bool, EngineError<B::Error>> {
        let mut reported = false;
        while let Some(refusal) = self.backend.take_refused_stroke() { reported = true; self.refuse_operation(refusal)?; }
        Ok(reported)
    }

    fn refuse_operation(&mut self, refusal: layer_render::Refusal) -> Result<(), EngineError<B::Error>> {
        self.metrics.stroke_memory_refusals = self.metrics.stroke_memory_refusals.saturating_add(1);
        if refusal.stroke.is_transient() {
            let target = self
                .live_edit
                .editable
                .as_ref()
                .map(|e| e.target)
                .or_else(|| self.live_edit.frame_tag.map(|tag| tag.target));
            if let Some(target) = target {
                self.withdraw_live_edit_attempt(refusal.stroke, target, None);
            } else if layer_render::withdraw_stroke(&mut self.batches, &mut self.dabs, refusal.stroke, false)
                && self.batches.is_empty()
            {
                self.pending_frame = None;
            }
            if let Some(settle) = self
                .live_edit
                .active_settle
                .as_ref()
                .filter(|s| s.attempt == refusal.stroke)
            {
                if settle.publication.try_data().is_none() {
                    let _ = settle.publication.publish(Err(MEMORY_REFUSAL.into()));
                }
                self.poll_live_edit_settle();
            } else {
                self.poll_live_edit_outcomes();
                match self.live_edit.split.take_if(|split| split.frame.attempt == refusal.stroke) {
                    Some(split) => self.abandon_live_split(split, layer_render::LiveEditOutcomeKind::Refused),
                    None => self.live_edit.refuse_preview(refusal.stroke),
                }
            }
            return Ok(());
        }
        if refusal.drawn == 0 { self.wet.refused(refusal.stroke); }
        if refusal.drawn == 0 || !self.close_drawn_stroke(refusal)? { self.withdraw_operation(refusal.stroke); }
        if let Some(late) = self.late_clone.take_if(|late| late.stroke == refusal.stroke) && self.settings.clone_source.point == late.shown {
            self.settings.clone_source.point = late.ends.iter().rev().find(|(dabs, _)| *dabs <= refusal.drawn).map_or(late.before, |(_, end)| Some(*end));
        }
        let artwork = &self.document().artwork;
        if artwork.paint.iter().map(|(_, _, source)| &source.raster).chain(artwork.coverage.iter().map(|(_, _, source)| &source.raster)).any(|root| root.failed()) {
            self.recover_failed_rasters().map_err(EngineError::Document)?;
        }
        Ok(())
    }

    fn withdraw_operation(&mut self, stroke: StrokeId) {
        let completed = stroke.0 != 0 && self.completed_stroke.as_ref().is_some_and(|completed| completed.id == stroke);
        let owned: Vec<_> = if stroke.0 != 0 {
            self.completed_publication.iter()
                .chain(self.completed_extra_publications.iter().map(|(_, rev)| rev))
                .filter(|_| completed).cloned().collect()
        } else {
            let kept = self.completed_publication.as_ref();
            pending_rasters(self.document()).filter(|root| {
                !self.handed_rasters.1.contains(root)
                    && kept != Some(root)
                    && !self.completed_extra_publications.iter().any(|(_, extra)| extra == *root)
            }).cloned().collect()
        };
        for root in owned { let _ = root.publish(Err(MEMORY_REFUSAL.into())); }
        let active = self.active_stroke.as_ref().is_some_and(|active| active.id == stroke);
        if active { self.cancel_active(); self.liquify_preview.clear(); }
        if layer_render::withdraw_stroke(&mut self.batches, &mut self.dabs, stroke, false) || active { self.pending_frame = None; }
        if stroke.0 == 0 {
            self.restore_rasters.retain(|(target, root)| self.wet.awaits_restore(*target, root.identity()));
            return;
        }
        if let Some(pending) = self.live_edit.pending_original.take() {
            if pending.stroke_id == stroke {
                self.live_edit.fail_settles_for(pending.target_generation, true);
            } else {
                self.live_edit.pending_original = Some(pending);
            }
        }
        if let Some(cancelled) = self.stamp_journal.cancel(stroke) {
            if let Some(pub_rev) = cancelled.publication
                && pub_rev.try_data().is_none()
            {
                let _ = pub_rev.publish(Err(MEMORY_REFUSAL.into()));
            }
            self.queue_target_restore(cancelled.target);
        }
        self.rebuild_completed &= !completed;
        self.ink_ledger.withdraw(stroke);
        self.unsettled_strokes.retain(|queued| *queued != stroke);
        if active || completed { self.release_completed_stroke(); }
    }

    fn late_clone(&self) -> Option<LateClone> {
        let (stroke, start) = self.completed_stroke.as_ref().zip(self.completed_clone_start)
            .filter(|_| self.completed_publication.as_ref().is_some_and(|publication| publication.try_data().is_none()))?;
        let shift = layer_core::offsets::point(self.editor.document().target_offset(stroke.target));
        let ends = self.admitted_samples.iter().filter(|(_, _, samples)| (1..=stroke.points.len()).contains(samples)).filter_map(|(dabs, _, samples)| {
            let last = stroke.points[samples - 1].position;
            self.settings.clone_source.source_of(layer_core::Point { x: last.x + shift.x, y: last.y + shift.y }).map(|end| (*dabs, end))
        }).collect();
        Some(LateClone { stroke: stroke.id, ends, shown: self.settings.clone_source.point, before: start.point })
    }

    fn close_drawn_stroke(&mut self, refusal: layer_render::Refusal) -> Result<bool, EngineError<B::Error>> {
        let layer_render::Refusal { stroke: id, drawn, hits } = refusal;
        self.live_edit.invalidate_pending_original_stroke(id);
        let active = self.active_stroke.as_ref().is_some_and(|active| active.id == id);
        if !active && self.completed_stroke.as_ref().is_none_or(|stroke| stroke.id != id) { return Ok(false); }
        if active
            && self.active_stroke.as_ref().is_some_and(|stroke| stroke.brush.is_stamp())
            && self.stamp_journal.has_unpublished()
        {
            return Ok(false);
        }
        let samples = self.admitted_samples.iter().rev().find(|(dabs, drawn_hits, samples)| *dabs <= drawn && *drawn_hits <= hits && *samples != 0).map_or(usize::MAX, |(_, _, samples)| *samples);
        if !active && self.completed_clone_start.is_some()
            && let Some(stroke) = self.completed_stroke.as_ref().filter(|stroke| samples < stroke.points.len())
        {
            let (last, offset) = (stroke.points[samples - 1].position, layer_core::offsets::point(self.editor.document().target_offset(stroke.target)));
            self.settings.clone_source.end_stroke(layer_core::Point { x: last.x + offset.x, y: last.y + offset.y });
        }
        let mut keep_pending_stamp = false;
        if active || self.batches.iter().any(|batch| batch.stroke_id == id) {
            (self.pending_frame, self.pending_up) = (None, None);
            self.liquify_preview.clear();
            self.pending_chunk_dabs.clear();
            if let Some(stroke) = self.active_stroke.as_mut().filter(|_| active) {
                let saved_taper_cuts: Vec<u32> = stroke
                    .taper
                    .as_ref()
                    .map_or_else(Vec::new, |taper| taper.cuts().to_vec());
                (stroke.taper, stroke.retouch_missed) = (None, false);
                let target = stroke.target;
                let is_stamp = stroke.brush.is_stamp();
                let copies = crate::symmetry::placed_copies(&stroke.style) as u64;
                let keep = [drawn, hits].map(|dabs| (dabs / copies).min(u64::from(u32::MAX)) as u32).into();
                self.builder.truncate_real(samples);
                stroke.rests.retain(|&(n, _)| (n as usize) <= self.builder.real_points().len());
                stroke.live_holds.retain(|&(n, _)| (n as usize) <= self.builder.real_points().len());
                self.commit_active(layer_core::offsets::point(self.document().target_offset(target)))?;
                self.live_edit.invalidate_pending_original_stroke(id);
                keep_pending_stamp = is_stamp
                    && self
                        .completed_publication
                        .as_ref()
                        .is_some_and(|p| p.try_data().is_none());
                if keep_pending_stamp {
                    self.completed_dab_limit = Some(keep);
                    if !saved_taper_cuts.is_empty()
                        && let Some(completed) = self.completed_stroke.as_mut()
                    {
                        completed.make_mut().taper_cuts = Arc::from(saved_taper_cuts);
                    }
                    self.stamp_journal.finalize_seal(id);
                }
            }
            layer_render::withdraw_stroke(&mut self.batches, &mut self.dabs, id, true);
            self.rebuild_completed = false;
        }
        if !keep_pending_stamp {
            self.release_completed_stroke();
        }
        Ok(true)
    }

    fn fail_unsubmitted_edits(&mut self, cause: &str) {
        self.pending_frame = None;
        for root in pending_rasters(self.document()).filter(|root| !self.handed_rasters.1.contains(root)) {
            let _ = root.fail(layer_core::raster::RasterFailure::Stopped(cause.into()));
        }
        self.stamp_journal.fail_unpublished(cause);
        self.dabs.clear();
        self.batches.clear();
        self.restore_rasters.clear();
        if self.active_stroke.is_some() {
            self.cancel_active();
        }
        self.pending_up = None;
        self.liquify_preview.clear();
        self.rebuild_completed = false;
        self.release_completed_stroke();
        self.invalidate_live_edit();
        self.clear_provisional_contacts();
        self.recently_published_stamp = None;
        self.stamp_journal.clear();
    }

    /// Retired asynchronous frame producers have published their failures.
    /// Discard only the affected history suffix and restore the surviving roots.
    pub fn recover_failed_rasters(&mut self) -> Result<usize, DocumentError> {
        let discarded = self.editor.recover_failed_rasters()?;
        if discarded > 0 {
            self.stamp_journal
                .fail_unpublished("Failed raster recovery cleared pending stamps");
            self.stamp_journal.clear();
            self.invalidate_live_edit();
            self.recently_published_stamp = None;
        }
        self.rebuild_all = true;
        self.composite_all = true;
        Ok(discarded)
    }

    pub fn capture_queued_contact(&mut self, event: PenEvent) {
        if event.flags.contains(SampleFlags::CORRECTION) || event.flags.contains(SampleFlags::PREDICTED) {
            return;
        }
        match event.phase {
            PenPhase::Down => {
                if !self.live_edit.settle_pending() {
                    self.retire_previous_live_target(None);
                } else {
                    self.cancel_live_edit_preview(None);
                }
                let target_generation = self.live_edit.next_target_generation();
                let contact = self.settings.live_contact.unwrap_or(crate::live_edit::LiveContactMetadata {
                    preset_id: 0,
                    contact_generation: 0,
                    primary_color_linear: self.settings.brush.color_rgba_linear,
                });
                let tool = self.stroke_tool(&event);
                let eligible = crate::live_edit::is_live_edit_eligible(
                    &self.settings.brush,
                    tool,
                    self.document().try_drawing_target().ok(),
                );
                let provisional = Some(crate::live_edit::ProvisionalLiveContact {
                    down_key: (event.device_id, event.sequence),
                    target_generation,
                    contact,
                    eligible,
                    ended: false,
                    invalidated: false,
                });
                self.queued_contacts
                    .push_back(((event.device_id, event.sequence), self.settings.clone(), provisional));
            }
            PenPhase::Up => {
                if let Some(p) = self
                    .queued_contacts
                    .iter_mut()
                    .rev()
                    .filter_map(|(_, _, p)| p.as_mut())
                    .chain(self.active_stroke.as_mut().and_then(|a| a.live_provisional.as_mut()))
                    .find(|p| p.down_key.0 == event.device_id && !p.ended)
                {
                    p.ended = true;
                }
            }
            PenPhase::Cancel => {
                let target_gen = self
                    .queued_contacts
                    .iter_mut()
                    .rev()
                    .filter_map(|(_, _, p)| p.as_mut())
                    .chain(self.active_stroke.as_mut().and_then(|a| a.live_provisional.as_mut()))
                    .find(|p| p.down_key.0 == event.device_id && !p.ended)
                    .map(|p| {
                        p.ended = true;
                        p.invalidated = true;
                        p.target_generation
                    });
                if let Some(target_gen) = target_gen {
                    self.live_edit.fail_settles_for(target_gen, false);
                }
            }
            PenPhase::Move | PenPhase::Hover => {}
        }
    }

    fn sync_clone_source(&mut self, generation: u64, source: CloneSource) {
        for (_, queued, _) in &mut self.queued_contacts {
            if queued.clone_generation == generation { queued.clone_source = source; }
        }
        if let Some(contact) = &mut self.contact_settings && contact.clone_generation == generation {
            contact.clone_source = source;
        }
        if self.settings.clone_generation == generation {
            self.settings.clone_source = source;
        }
    }

    fn process_captured_event(&mut self, event: PenEvent) -> Result<(), EngineError<B::Error>> {
        let mut down_provisional = None;
        if event.phase == PenPhase::Down && !event.flags.contains(SampleFlags::CORRECTION) {
            let key = (event.device_id, event.sequence);
            let (settings, provisional) = if self.queued_contacts.front().is_some_and(|(found, _, _)| *found == key) {
                let (_, settings, provisional) = self.queued_contacts.pop_front().unwrap();
                (settings, provisional)
            } else {
                (self.settings.clone(), None)
            };
            if self.active_stroke.is_some() {
                self.take_ruler_override(event.sequence);
                if let Some(dropped) = provisional {
                    self.live_edit.fail_settles_for(dropped.target_generation, true);
                }
                return Ok(());
            }
            self.retire_previous_live_target(provisional.as_ref().map(|p| p.target_generation));
            down_provisional = provisional;
            self.contact_settings = Some(settings);
        }
        let down_gen = down_provisional.as_ref().map(|p| p.target_generation);
        let Some(mut settings) = self.contact_settings.take() else {
            return self.process_event(event, down_gen);
        };
        std::mem::swap(&mut settings, &mut self.settings);
        let source = self.settings.clone_source;
        let result = self.process_event(event, down_gen);
        let updated = (source != self.settings.clone_source).then_some((self.settings.clone_generation, self.settings.clone_source));
        std::mem::swap(&mut settings, &mut self.settings);
        self.contact_settings = Some(settings);
        if let Some((generation, source)) = updated {
            self.sync_clone_source(generation, source);
        }
        if let Some(provisional) = down_provisional {
            if let Some(active) = self.active_stroke.as_mut() {
                active.live_provisional = Some(provisional);
            } else {
                self.live_edit.fail_settles_for(provisional.target_generation, true);
            }
        }
        result
    }

    fn process_input(&mut self) -> Result<(), EngineError<B::Error>> {
        self.reach_wet_boundaries();
        let mut wash = frame_steps::WashInterval::default();
        if self.pending_up.is_none() {
            for _ in 0..INPUT_BATCH {
                if self.finish_over_budget_contact()? {break;}
                if self.active_stroke.is_some() && self.builder.real_points().len()>=MAX_CONTACT_POINTS {break;}
                if self.input.peek().is_some_and(|event| original_up(&event))
                    && (!self.backend.can_capture_raster() || self.stamp_journal.has_unpublished())
                {
                    break;
                }
                if self.active_stroke.is_none()
                    && let Some(down_key) = self
                        .input
                        .peek()
                        .filter(|event| {
                            event.phase == PenPhase::Down
                                && !event.flags.contains(SampleFlags::CORRECTION)
                        })
                        .map(|event| (event.device_id, event.sequence))
                {
                    let next_gen = self.provisional_generation_for_down(down_key);
                    if self
                        .live_edit
                        .active_preview
                        .as_ref()
                        .is_some_and(|p| next_gen.is_none_or(|g| p.target_generation < g))
                    {
                        self.cancel_live_edit_preview(None);
                    }
                    let down_settings = self
                        .queued_contacts
                        .front()
                        .filter(|(found, _, _)| *found == down_key)
                        .map_or(&self.settings, |(_, settings, _)| settings);
                    let down_is_stamp =
                        down_settings.retouch.is_none() && down_settings.brush.is_stamp();
                    let stamp_blocked = if down_is_stamp {
                        !self.stamp_journal.can_admit_next()
                    } else {
                        self.stamp_journal.head().is_some()
                    };
                    if stamp_blocked
                        || self.live_edit.has_settle_before(next_gen)
                        || self.live_edit.pending_restore.is_some()
                        || !self.backend.can_submit()
                    {
                        break;
                    }
                    self.replay_retouch_misses().map_err(EngineError::Document)?;
                    if self.completed_replay_pending() {
                        break;
                    }
                }
                let next = self.input.peek().map(|event| *event);
                if let Some(event) = next && self.contact_waits_for_refresh(&event)? {
                    break;
                }
                let Some(event) = self.input.pop() else {
                    break;
                };
                let first = self.dabs.len();
                self.process_captured_event(event)?;
                self.wet_input_consumed();
                if !event.flags.contains(SampleFlags::CORRECTION)
                    && (event.phase == PenPhase::Up
                        || (event.phase == PenPhase::Cancel
                            && self.input.peek().is_none_or(|next| next.phase != PenPhase::Down)))
                {
                    break;
                }
                if self.active_stroke.as_ref().is_some_and(|stroke| {
                    (stroke.style.execution != BrushExecution::Dry
                        || (stroke.style.stamp_wet_mix() && !stroke.target.is_coverage()))
                        && !stroke.style.execution.retouches()
                }) {
                    self.advance_finalized_prefix(0);
                    if let Some(active) = &self.active_stroke
                        && active.style.execution == BrushExecution::Watercolor
                        && wash.accept(active.style.diameter, self.dabs.get(first..).unwrap_or_default()) {
                        break;
                    }
                    self.number_stroke_dabs();
                    if frame_steps::paint_work(self.document(), &self.batches, &self.dabs) >= self.paint_grant.cells {
                        break;
                    }
                }
            }
        }
        let Some((up, _)) = self.pending_up else { return Ok(()); };
        for _ in 0..INPUT_BATCH {
            if !self.input.peek().is_some_and(|event| event.phase == PenPhase::Hover || event.flags.contains(SampleFlags::CORRECTION)) { break; }
            let event = self.input.pop().unwrap();
            self.process_captured_event(event)?;
            self.wet_input_consumed();
        }
        let parked = self.pending_up.unwrap().1;
        let settled = self.frame_clock_ns.map_or(u32::MAX, |now| (now.saturating_sub(parked) / 1_000).min(u64::from(u32::MAX)) as u32);
        let active = self.active_stroke.as_ref().unwrap();
        let duration = active.momentum.as_ref().map_or_else(
            || self.dab_generator.pen_up_settlement_micros(&active.brush, !self.estimates.live.is_empty()),
            |(tail, _)| (tail.len() as u32 * 1_000_000).div_ceil(60));
        let interrupted = self.input.peek().is_some_and(|event| event.phase != PenPhase::Hover && !event.flags.contains(SampleFlags::CORRECTION));
        let finish = self.frame_clock_ns.is_none() || settled >= duration || interrupted
            || active.momentum.as_ref().is_some_and(|(tail, emitted)| *emitted == tail.len());
        self.advance_momentum(if finish { u32::MAX } else { settled });
        if finish && self.backend.can_capture_raster() && !self.stamp_journal.has_unpublished() {
            self.process_captured_event(up)?;
        }
        Ok(())
    }

    fn resolve_brush_for_input<'a>(
        brush: &'a BrushSnapshot,
        event: &PenEvent,
        guided: bool,
        input_scale: Option<f32>,
    ) -> std::borrow::Cow<'a, BrushSnapshot> {
        let tilted = event.flags.contains(SampleFlags::MEASURED_TILT) || event.tilt_radians != [0.; 2];
        resolve_input_brush(brush, event.tool.is_pen(), event.flags.contains(SampleFlags::EXACT), guided, tilted, input_scale)
    }

    fn input_brush(&self, event: &PenEvent) -> std::borrow::Cow<'_, BrushSnapshot> {
        Self::resolve_brush_for_input(&self.settings.brush, event, false, None)
    }

    pub(crate) fn stroke_brush_for(&self, event: &PenEvent, guided: bool) -> BrushSnapshot {
        let input_scale = self.view.document_to_surface[0].hypot(self.view.document_to_surface[1]);
        Self::resolve_brush_for_input(&self.settings.brush, event, guided, Some(input_scale)).into_owned()
    }

    fn resolve_ordered_context(
        &self, event: &PenEvent, tool: StrokeTool, brush: &BrushSnapshot, zoom: f32, in_pad: bool, guided: bool,
    ) -> layer_core::OrderedStrokeContext {
        let is_pen = event.tool.is_pen();
        let tilt_measured = is_pen
            && (event.flags.contains(SampleFlags::MEASURED_TILT) || event.tilt_radians != [0.; 2]);
        let slot = match (tool, brush.execution) {
            (StrokeTool::Eraser, _) => 2, (_, BrushExecution::Smudge) => 1, _ => 0,
        };
        let finger_force = (!is_pen && self.settings.finger_pressure_enabled)
            .then(|| brush.options.as_ref().map_or(1.0, |o| o.finger_pressure[slot]).clamp(0.0, 1.0));
        let [va, vb] = [self.view.document_to_surface[0], self.view.document_to_surface[1]];
        let view_rotation = if !in_pad && va.hypot(vb) > 1e-6 { vb.atan2(va) } else { 0.0 };
        let route_eligible = brush.is_stamp() && brush.second_brush.is_none() && brush.second_color.is_none()
            && !brush.mixes_stamp_paint() && !brush.options.as_deref().is_some_and(|o| o.recursive_mixing);
        let destep_until = if !in_pad && !guided && zoom.is_finite() && zoom > 0.0 && route_eligible
            && crate::brush::ordered_filter::is_exact_integer(event.surface_position)
        { u32::MAX } else { 0 };
        layer_core::OrderedStrokeContext {
            is_pen, tilt_measured, zoom: layer_core::OrderedStrokeContext::positive_or_one(zoom),
            display_scale: self.settings.display_scale,
            pressure_enabled: is_pen || finger_force.is_some(), finger_force,
            view_rotation, in_pad, exact: event.flags.contains(SampleFlags::EXACT), guided, destep_until, ..Default::default()
        }
    }

    pub(super) fn cut_ordered_destep(&mut self, index: usize, surface_position: layer_core::Point) {
        if crate::brush::ordered_filter::is_exact_integer(surface_position) { return; }
        let Some(active) = self.active_stroke.as_mut() else { return; };
        let candidate = if self.builder.real_points()[index].elapsed_micros == 0 { 0 } else { index as u32 };
        let cut = active.ordered_context.destep_until.min(candidate);
        if cut != active.ordered_context.destep_until {
            active.ordered_context.destep_until = cut;
            self.dab_generator.set_ordered_destep_until(cut);
        }
    }

    fn push_event_and_observe(&mut self, event: PenEvent, transform: ViewTransform, step: Option<crate::input::CurveStep>) {
        let prev = self.builder.real_points().len();
        self.builder.push(event, transform, self.settings.pressure.clone(), step);
        let len = self.builder.real_points().len();
        if len > prev { self.cut_ordered_destep(len - 1, event.surface_position); }
        self.record_builder_sample(event);
    }

    pub fn resolve_preview_stroke(
        &self,
        brush: &BrushSnapshot,
        events: &[PenEvent],
        surface_to_document: [f32; 6],
        input_scale: f32,
        apply_calibration: bool,
    ) -> Result<(BrushSnapshot, Vec<layer_core::StrokePoint>, Vec<Dab>), layer_core::DocumentError> {
        let Some(&first) = events.first() else {
            return Ok((brush.clone(), Vec::new(), Vec::new()));
        };
        let resolved = Self::resolve_brush_for_input(brush, &first, false, Some(input_scale)).into_owned();
        let mut ordered_context = self.resolve_ordered_context(&first, StrokeTool::Brush, &resolved, input_scale, true, false);
        if !apply_calibration {
            ordered_context.tilt_measured = first.flags.contains(SampleFlags::MEASURED_TILT);
            ordered_context.steady = true;
        }
        let transform = ViewTransform { revision: 0, surface_to_document };
        let (pressure_curve, tilt_curve) = if apply_calibration {
            (self.settings.pressure.clone(), self.settings.tilt.clone())
        } else {
            (PressureCurve::default(), crate::TiltCurve::default())
        };
        let mut builder = StrokeBuilder::with_capacity(events.len());
        builder.begin(first, transform, pressure_curve.clone(), tilt_curve, None);
        for &event in &events[1..] {
            builder.push(event, transform, pressure_curve.clone(), None);
        }
        let points = builder.finish().unwrap_or_else(|| std::sync::Arc::from([]));
        let target = self
            .document()
            .working
            .target
            .unwrap_or(SourceTarget::Paint(layer_core::authored::PaintHandle::INVALID));
        let mut stroke = Stroke::new(StrokeId(1), target, StrokeTool::Brush, resolved, points)?;
        stroke.barrel_twist = first.flags.contains(SampleFlags::BARREL_TWIST);
        stroke.ordered_context = Some(ordered_context);
        stroke.pen_up = true;
        let mut dabs = Vec::new();
        DabGenerator::generate(&stroke, self.document().composition().color.space, &mut dabs);
        Ok((stroke.brush, stroke.points.to_vec(), dabs))
    }

    pub(crate) fn event_transform(&self, event: &PenEvent) -> ViewTransform {
        self.transforms.iter().rev().find(|item| item.revision == event.view_revision).copied()
            .unwrap_or_else(|| *self.transforms.back().expect("one transform is always retained"))
    }

    fn stroke_symmetry(&self, style: &DabStyle) -> Option<layer_core::Symmetry> {
        self.settings.ruler_snapping.filter(|_| style.execution.mirrors()).and_then(|_| self.document().symmetry())
    }

    pub(crate) fn snap_to_ruler(
        &mut self, event: &PenEvent, transform: &mut ViewTransform, active: Option<layer_core::RulerConstraint>,
    ) -> (Option<layer_core::RulerConstraint>, Option<crate::input::CurveStep>) {
        let point = transform.map(event.surface_position);
        let mut ruler = if event.phase == PenPhase::Down {
            self.take_ruler_override(event.sequence).or_else(|| {
                self.settings.ruler_snapping.and_then(|reach| layer_core::choose_ruler(self.document().working_rulers_for(self.settings.active_guide), point, reach, None))
            })
        } else { active };
        let Some(snap) = &mut ruler else { return (None, None); };
        let doc_per_px = transform.surface_to_document[0].hypot(transform.surface_to_document[1]).max(1e-6);
        let predicted = event.flags.contains(SampleFlags::PREDICTED);
        if !predicted { snap.resolve_at(point, 1. / (doc_per_px * self.settings.display_scale.max(1e-6))); }
        if !snap.is_curved() {
            transform.surface_to_document = snap.transform(transform.surface_to_document);
            return (ruler, None);
        }
        let mut probe = *snap;
        let target = if predicted { &mut probe } else { snap };
        let step = match target.curve().zip(target.follow(point)) {
            Some((curve, (from, to, position))) => Some(crate::input::CurveStep {
                position,
                fill: (predicted || event.phase != PenPhase::Down).then_some(from).flatten()
                    .map(|from| (curve, from, to, layer_core::CURVE_FILL_TOLERANCE_PX * f64::from(doc_per_px))),
            }),
            None => Some(crate::input::CurveStep { position: target.origin, fill: None }),
        };
        (ruler, step)
    }

    #[cfg_attr(target_arch="wasm32",expect(clippy::arc_with_non_send_sync,reason="Shared single-threaded Wasm ownership preserves the native Arc contract"))]
    fn process_event(&mut self, event: PenEvent, down_gen: Option<u64>) -> Result<(), EngineError<B::Error>> {
        if event.phase != PenPhase::Up || self.pending_up.is_none() || event.flags.contains(SampleFlags::CORRECTION) {
            self.metrics.input_events = self.metrics.input_events.saturating_add(1);
        }
        if event.flags.contains(SampleFlags::CORRECTION) {
            if self.correct_input(event) && let Some((_, parked)) = &mut self.pending_up {
                *parked = self.frame_clock_ns.unwrap_or(event.timestamp_ns);
                if let Some(active) = self.active_stroke.as_mut() {
                    active.landing = None;
                }
            }
            return Ok(());
        }
        if matches!(event.phase, PenPhase::Down | PenPhase::Move) && !event.flags.contains(SampleFlags::PREDICTED) {
            self.metrics.last_consumed_paint_ns = self.metrics.last_consumed_paint_ns.max(event.timestamp_ns);
        }
        let mut transform = self.event_transform(&event);
        let pre_guide = transform.surface_to_document;
        let (ruler, step) = self.snap_to_ruler(&event, &mut transform, self.active_ruler_constraint());
        if let Some(active) = &mut self.active_stroke {
            active.ruler = ruler;
        }
        let offset = self.stroke_space_offset(&event);
        transform.surface_to_document[4] -= offset.x;
        transform.surface_to_document[5] -= offset.y;
        match event.phase {
            PenPhase::Down => {
                self.retire_previous_live_target(down_gen);
                self.estimates.clear();
                self.transform_preview = None;
                let mut tool = self.stroke_tool(&event);
                let raw_tool = tool;
                let tool_is_pen = event.tool.is_pen();
                let effective_tilt = event.flags.contains(SampleFlags::MEASURED_TILT)
                    || event.tilt_radians != [0.; 2];
                let selection_version = self
                    .document()
                    .working
                    .selection
                    .as_ref()
                    .map(|s| s.content_version().identity());
                let guided = ruler.is_some_and(|r| r.is_curved());
                let mut brush = self.stroke_brush_for(&event, guided);
                let is_liquify = brush.execution == BrushExecution::Liquify && self.settings.retouch.is_none();
                let mut resolved_targets = if is_liquify {
                    let Ok(targets) = self.liquify_stroke_targets(tool) else { return Ok(()); };
                    targets
                } else {
                    let Ok(target) = self.stroke_target(tool) else { return Ok(()); };
                    vec![target]
                };
                if is_liquify && brush.deform.mode == layer_core::LiquifyMode::Reconstruct
                    && !resolved_targets.first().is_some_and(|t| t.mask)
                {
                    let doc = self.document();
                    resolved_targets.retain(|member| {
                        let SourceTarget::Paint(handle) = member.target else { return false; };
                        doc.scene().paint(handle)
                            .is_some_and(|source| layer_core::liquify::Context::for_source(source, member.alpha_locked).field.is_some())
                    });
                    if resolved_targets.is_empty() { return Ok(()); }
                }
                let StrokeTarget {
                    target,
                    mask: is_mask,
                    alpha_locked,
                    inverted,
                } = resolved_targets.remove(0);
                let primary_offset = layer_core::offsets::point(self.document().target_offset(target));
                let liquify_document_space = is_liquify && !is_mask;
                let primary_delta = if liquify_document_space {
                    transform.surface_to_document[4] += offset.x;
                    transform.surface_to_document[5] += offset.y;
                    [-primary_offset.x, -primary_offset.y]
                } else {
                    transform.surface_to_document[4] += offset.x - primary_offset.x;
                    transform.surface_to_document[5] += offset.y - primary_offset.y;
                    [0., 0.]
                };
                if self.retouch_refusal(target).is_some() {
                    return Ok(());
                }
                let id = self.editor.allocate_stroke_id();
                let mut feedback = self.settings.instant_feedback;
                let live_eligible_brush =
                    crate::live_edit::is_live_edit_eligible(&brush, raw_tool, Some(target));
                if is_mask {
                    brush = brush.normalized_for_mask();
                    brush.color_rgba_linear = [1.0, 1.0, 1.0, brush.color_rgba_linear[3]];
                    brush.color_dynamics = Default::default();
                    feedback.enabled = false;
                    brush.stabilization.strength = 0.;
                    if inverted {
                        tool = if tool == StrokeTool::Brush {
                            StrokeTool::Eraser
                        } else {
                            StrokeTool::Brush
                        };
                    }
                }
                let det = (f64::from(pre_guide[0]) * f64::from(pre_guide[3])
                    - f64::from(pre_guide[1]) * f64::from(pre_guide[2])).abs();
                let zoom = if det > 1e-12 && det.is_finite() { (1.0 / det.sqrt()) as f32 } else { 1.0 };
                let mut style = prepare_stroke_style(&self.backend, &mut brush, tool);
                let ordered_context = self.resolve_ordered_context(&event, tool, &brush, zoom, false, guided);
                style.diameter = ordered_context.scale_diameter(&brush, style.diameter);
                style.alpha_locked = alpha_locked;
                if brush.execution == BrushExecution::Liquify
                    && let SourceTarget::Paint(handle) = target
                    && let Some(source) = self.document().scene().paint(handle)
                {
                    style.liquify = Some(std::sync::Arc::new(layer_core::liquify::Context::for_source(source, alpha_locked)));
                }
                self.late_clone = self.late_clone();
                style.blend_space = if is_mask { layer_core::BlendSpace::Linear } else { self.document().composition().blend };
                style.paper = style.needs_document_paper().then(|| self.document().paper_binding(target));
                style.retouch = self.settings.retouch.map(|source| Retouch::for_target(self.document(), target, source));
                let into_target = layer_core::offsets::point(self.document().target_offset(target).map(|v| -v));
                style.selection = self.document().working.selection.as_ref().map(|selection| std::sync::Arc::new(selection.translated(into_target)));
                style.symmetry = self.stroke_symmetry(&style).map(|guide| layer_render::DabSymmetry { guide: guide.translated(into_target), placed: false });
                let free_tiles = layer_core::ProjectLimits::default().tile_capacity().saturating_sub(self.document().saved_tiles());
                let extra_targets: Vec<ExtraLiquifyTarget> = resolved_targets.into_iter().filter_map(|member| {
                    let SourceTarget::Paint(handle) = member.target else { return None; };
                    let doc = self.document();
                    let source = doc.scene().paint(handle)?;
                    let mut member_style = style.clone();
                    member_style.alpha_locked = member.alpha_locked;
                    member_style.liquify = Some(std::sync::Arc::new(layer_core::liquify::Context::for_source(source, member.alpha_locked)));
                    let member_offset = layer_core::offsets::point(doc.target_offset(member.target));
                    member_style.selection = doc.working.selection.as_ref().map(|selection| {
                        std::sync::Arc::new(selection.translated(layer_core::offsets::point(doc.target_offset(member.target).map(|v| -v))))
                    });
                    let member_before = doc.target_raster(member.target)?.clone();
                    let member_room = TileRoom {
                        before: member_before.try_data().and_then(Result::ok),
                        plane: layer_core::raster::RasterPlane::Color,
                        layer_planes: 2,
                        pages: doc.target_extent(member.target).map(|side| side.div_ceil(layer_core::raster::TILE_SIZE)),
                        free: free_tiles,
                        added: Default::default(),
                        refused: false,
                        watercolor: false,
                    };
                    Some(ExtraLiquifyTarget {
                        target: member.target,
                        before: member_before,
                        style: member_style,
                        delta: [-member_offset.x, -member_offset.y],
                        room: member_room,
                    })
                }).collect();
                let before = if brush.is_stamp() {
                    self.stamp_journal
                        .closed_publication(target)
                        .unwrap_or_else(|| self.document().target_raster(target).unwrap().clone())
                } else {
                    self.document().target_raster(target).unwrap().clone()
                };
                if brush.is_stamp() {
                    let admitted = self.stamp_journal.begin(id, target, Some(before.clone()));
                    debug_assert!(admitted);
                }
                self.recently_published_stamp = None;
                (self.completed_stroke, self.completed_publication, self.completed_before, self.completed_dab_limit, self.completed_clone_start) = (None, None, None, None, None);
                self.completed_extra_publications.clear();
                self.admitted_samples.clear();
                let room = TileRoom {
                    before: before.try_data().and_then(Result::ok),
                    plane: if is_mask { layer_core::raster::RasterPlane::Mask } else { layer_core::raster::RasterPlane::Color },
                    layer_planes: if is_mask { 1 } else { 2 },
                    pages: self.document().target_extent(target).map(|side| side.div_ceil(layer_core::raster::TILE_SIZE)),
                    free: free_tiles,
                    added: Default::default(),
                    refused: false,
                    watercolor: !is_mask && style.execution == BrushExecution::Watercolor && style.mode == layer_render::DabMode::Paint,
                };
                let input_scale = brush.stabilization.input_scale;
                let active = ActiveStroke {
                    paint_color: (!is_mask
                        && tool == StrokeTool::Brush
                        && !matches!(brush.execution, BrushExecution::Smudge | BrushExecution::Liquify)
                        && !brush.execution.retouches()
                        && crate::brush::can_paint(&brush)
                        && brush.color_rgba_linear[3] > 0.)
                        .then_some(self.settings.paint_color)
                        .flatten(),
                    before,
                    id,
                    target,
                    primary_delta,
                    extra_targets,
                    tool,
                    brush,
                    style,
                    feedback,
                    tip: PreviewTip::default(),
                    persistent_started: false,
                    wet_submitted: false,
                    committed_chunk_dabs: 0,
                    ruler,
                    retouch_missed: false,
                    clone_start: None,
                    barrel_twist: event.flags.contains(SampleFlags::BARREL_TWIST),
                    momentum: None,
                    taper: None,
                    room,
                    landing: None,
                    last_real_frame_ns: self.frame_clock_ns,
                    rests: Vec::new(),
                    live_holds: Vec::new(),
                    live_hold_anchor_silence: 0,
                    live_holds_overflow: false,
                    live_eligible_brush,
                    live_contact: self.settings.live_contact,
                    live_provisional: None,
                    raw_tool,
                    tool_is_pen,
                    effective_tilt,
                    input_scale,
                    ordered_context,
                    selection_version,
                    damage: Rect::EMPTY,
                    wet: frame_steps::WetPending::default(),
                };
                self.active_stroke = Some(active);
                self.hover_epoch = self.hover_epoch.wrapping_add(1);
                self.admitted_pen |= event.tool.is_pen() && !event.flags.contains(SampleFlags::UNCLASSIFIED);
                self.recording.begin(
                    event.timestamp_ns,
                    crate::recording::Policy {
                        config: feedback,
                        transform: self.view.document_to_surface,
                    },
                    || self.recorded_contact(id),
                );
                if feedback.enabled {
                    self.recording.observe(event);
                    self.active_stroke
                        .as_mut()
                        .unwrap()
                        .tip
                        .prediction
                        .observe(event);
                }
                self.pending_chunk_dabs.clear();
                self.finalized_real_points = 0;
                let shift = Self::active_stroke_offset(self.active_stroke.as_ref().expect("set above"), self.document());
                self.builder.begin(event, transform, self.settings.pressure.clone(), self.settings.tilt.clone(), step.map(|s| s.translated(layer_core::Point { x: -shift.x, y: -shift.y })));
                self.record_builder_sample(event);
                let active = self.active_stroke.as_mut().expect("set above");
                self.dab_generator.reset_for_stroke_with_context(id, &active.brush, active.ordered_context);
                self.dab_generator.set_barrel_twist(active.barrel_twist);
                active.style.stroke_color = Some(self.dab_generator.stroke_color(&active.brush));
                active.taper = self.dab_generator.begin_taper(&active.brush).then(HeldStroke::default);
                let point = *self
                    .builder
                    .real_points()
                    .last()
                    .expect("begin adds a point");
                self.begin_clone_stroke(point.position, offset);
                self.track_estimate(event, transform, 0, guided);
            }
            PenPhase::Move => {
                if self.active_stroke.is_none() {
                    return Ok(());
                }
                let prev_len = self.builder.real_points().len();
                let guided = self.active_stroke.as_ref().unwrap().ordered_context.guided;
                self.push_event_and_observe(event, transform, step.map(|s| s.translated(layer_core::Point { x: -offset.x, y: -offset.y })));
                let active = self.active_stroke.as_mut().unwrap();
                if !event.flags.contains(SampleFlags::PREDICTED) {
                    active.last_real_frame_ns = self.frame_clock_ns;
                } else if !self.predicting_tools.contains(&event.tool) {
                    self.predicting_tools.push(event.tool);
                }
                if active.feedback.enabled {
                    self.recording.observe(event);
                    active.tip.prediction.observe(event);
                }
                self.track_estimate(event, transform, prev_len, guided);
            }
            PenPhase::Up => {
                if self.active_stroke.is_none() {
                    return Ok(());
                }
                if let Some(p) = self.active_stroke.as_mut().and_then(|a| a.live_provisional.as_mut()) {
                    p.ended = true;
                }
                let momentum = self.active_stroke.as_ref().unwrap().momentum.is_some();
                if self.pending_up.take().is_none() && !momentum && self.builder.real_points().len()<MAX_CONTACT_POINTS {
                    let prev_len = self.builder.real_points().len();
                    let guided = self.active_stroke.as_ref().unwrap().ordered_context.guided;
                    self.push_event_and_observe(event, transform, step.map(|s| s.translated(layer_core::Point { x: -offset.x, y: -offset.y })));
                    self.ramp_estimates_to_lift(event);
                    let active = self.active_stroke.as_ref().unwrap();
                    let settles = self.dab_generator.pen_up_settlement_micros(&active.brush, false) > 0
                        && active.tip.curve_preview.is_present();
                    if self.frame_clock_ns.is_some() && (settles || !self.estimates.live.is_empty()) {
                        let frozen = if crate::brush::has_completions(&active.brush) {
                            let real = self.builder.real_points();
                            let lift = self.dab_generator.prepare_lift(
                                &active.brush,
                                &real[self.finalized_real_points.min(real.len() - 1)
                                    ..real.len() - 1],
                                false,
                                real.last().unwrap().elapsed_micros,
                            );
                            let frozen = lift.frozen();
                            if !frozen {
                                self.active_stroke.as_mut().unwrap().tip.frame_lift = Some(lift);
                            }
                            frozen
                        } else {
                            self.dab_generator.frozen()
                        };
                        if !frozen {
                            self.track_estimate(event, transform, prev_len, guided);
                            self.pending_up = Some((event, self.frame_clock_ns.unwrap()));
                            return Ok(());
                        }
                    }
                }
                if !momentum && !event.flags.contains(SampleFlags::PREDICTED) {
                    match self.active_stroke.as_mut().expect("checked above").landing.take() {
                        Some(landing) => self.install_landing(landing),
                        None => self.finish_contact_dabs(),
                    }
                    self.estimates.clear();
                    let tail = self.dab_generator.momentum(&self.active_stroke.as_ref().unwrap().brush);
                    if !tail.is_empty() {
                        self.active_stroke.as_mut().unwrap().momentum = Some((tail, 0));
                        if let Some(now) = self.frame_clock_ns {
                            self.pending_up = Some((event, now));
                            return Ok(());
                        }
                        self.advance_momentum(u32::MAX);
                    }
                }
                self.commit_active(offset)?;
            }
            PenPhase::Cancel => self.cancel_active(),
            PenPhase::Hover => {}
        }
        Ok(())
    }

    fn append_real_dab(&mut self, input: Option<(layer_core::StrokePoint, usize)>, terminal: bool) {
        let active = self.active_stroke.as_ref().expect("stroke is active");
        if matches!(active.style.execution, BrushExecution::Smudge | BrushExecution::Liquify) {
            if let Some((point, _)) = input {
                if terminal && self.builder.ending() {
                    self.dab_generator.append_end(point, &active.brush, &mut self.pending_chunk_dabs);
                } else {
                    self.dab_generator.append_committed(point, &active.brush, &mut self.pending_chunk_dabs);
                }
            }
            if terminal { self.dab_generator.finish_contact(&active.brush, &mut self.pending_chunk_dabs); }
            self.flush_material_chunks(false);
            return;
        }
        let start = self.dabs.len();
        let mut damage = match input {
            Some((point, _)) if terminal && self.builder.ending() => {
                self.dab_generator.append_end(point, &active.brush, &mut self.dabs)
            }
            Some((point, _)) => self.dab_generator.append_committed(point, &active.brush, &mut self.dabs),
            None => Rect::EMPTY,
        };
        if terminal {
            damage = damage.union(self.dab_generator.finish(&active.brush, &mut self.dabs));
        }
        let point_index = input.map_or(self.builder.real_points().len(), |(_, index)| index);
        let has_taper = self.active_stroke.as_ref().expect("stroke remains active").taper.is_some();
        if has_taper {
            self.admit_stroke_dabs(start);
            let active = self.active_stroke.as_mut().expect("stroke remains active");
            let taper = active.taper.as_mut().expect("checked above");
            let end = (point_index + usize::from(input.is_some())).min(u32::MAX as usize) as u32;
            taper.stage(&mut self.dab_generator, self.dabs.drain(start..), end);
            if input.is_some() && taper.at_cut(end) {
                taper.seal();
            }
            let second_start = self.dabs.len();
            let mut second_damage = self.dab_generator.drain_second(&mut self.dabs);
            if self.admit_stroke_dabs(second_start) {
                let active = self.active_stroke.as_ref().expect("stroke remains active");
                second_damage = active.style.damage(&self.dabs[second_start..]);
            }
            self.push_persistent_dabs(second_start, second_damage);
            return;
        }
        damage = damage.union(self.dab_generator.drain_second(&mut self.dabs));
        if self.admit_stroke_dabs(start) {
            let active = self.active_stroke.as_ref().expect("stroke remains active");
            damage = active.style.damage(&self.dabs[start..]);
        }
        self.push_persistent_dabs(start, damage);
    }

    fn flush_wet(&mut self, slice: &[Dab], flush_tail: bool) {
        let extent = self.editor.document().target_extent(self.active_stroke.as_ref().unwrap().target);
        let active = self.active_stroke.as_mut().unwrap();
        let ready = active.wet.push(&active.style, slice, extent, flush_tail);
        if !ready.is_empty() {
            let start = self.dabs.len();
            let damage = active.style.damage(&ready);
            self.dabs.extend_from_slice(&ready);
            if push_persistent_range(
                &mut self.batches, &self.dabs, active.id, active.target, &active.style,
                start, damage, &mut active.persistent_started,
            ) {
                active.damage = active.damage.union(damage);
            }
        }
    }

    fn push_persistent_dabs(&mut self, start: usize, damage: Rect) {
        let active = self.active_stroke.as_mut().expect("stroke remains active");
        if active.style.stamp_wet_mix() && !active.target.is_coverage() {
            let raw: Vec<Dab> = self.dabs.drain(start..).collect();
            self.flush_wet(&raw, false);
            return;
        }
        if push_persistent_range(
            &mut self.batches, &self.dabs, active.id, active.target, &active.style,
            start, damage, &mut active.persistent_started,
        ) {
            active.damage = active.damage.union(damage);
        }
    }

    fn admit_stroke_dabs(&mut self, start: usize) -> bool {
        let Some(active) = self.active_stroke.as_mut() else { return false };
        let refused = active.room.refused;
        let generated = self.dabs.len();
        let mut kept = start;
        let total_whole = active.room.whole().saturating_add(active.extra_targets.iter().map(|e| e.room.whole()).sum::<usize>());
        let second_expands = active.style.second_brush.as_ref().is_some_and(|s| s.join.paints_outside_main());
        for index in start..generated {
            let dab = self.dabs[index];
            let primary_dab = translate_dab(dab, active.primary_delta);
            let admitted = if dab.is_second_tip() && !second_expands {
                true
            } else if active.extra_targets.is_empty() {
                active.room.admits(active.style.placements(primary_dab))
            } else if active.room.free >= total_whole {
                true
            } else {
                let primary_fresh = active.room.fresh_tiles(primary_dab);
                let extra_fresh: Vec<_> = active.extra_targets.iter()
                    .map(|extra| extra.room.fresh_tiles(translate_dab(dab, extra.delta)))
                    .collect();
                let total = primary_fresh.len() + extra_fresh.iter().map(Vec::len).sum::<usize>();
                if total > active.room.free {
                    active.room.refused = true;
                    false
                } else {
                    active.room.free -= total;
                    active.room.added.extend(primary_fresh);
                    for (extra, fresh) in active.extra_targets.iter_mut().zip(extra_fresh) {
                        extra.room.added.extend(fresh);
                    }
                    true
                }
            };
            if admitted {
                self.dabs[kept] = dab;
                kept += 1;
            }
        }
        self.dabs.truncate(kept);
        if active.room.refused && !refused {
            self.metrics.saved_tile_refusals = self.metrics.saved_tile_refusals.saturating_add(1);
        }
        kept != generated
    }

    fn finish_contact_dabs(&mut self) {
        self.finalize_active_tail();
        self.release_taper(Release::All);
    }

    fn contact_state(&self) -> ContactState {
        let active = self.active_stroke.as_ref().expect("stroke is active");
        ContactState {
            generator: self.dab_generator.clone(),
            taper: active.taper.clone(),
            room: active.room.clone(),
            started: active.persistent_started,
            finalized: self.finalized_real_points,
            refusals: self.metrics.saved_tile_refusals,
            wet: active.wet.clone(),
            ink: self.ink_ledger.clone(),
        }
    }

    fn swap_contact_state(&mut self, mut state: ContactState) -> ContactState {
        let active = self.active_stroke.as_mut().expect("stroke is active");
        std::mem::swap(&mut self.dab_generator, &mut state.generator);
        std::mem::swap(&mut active.taper, &mut state.taper);
        std::mem::swap(&mut active.room, &mut state.room);
        std::mem::swap(&mut active.persistent_started, &mut state.started);
        std::mem::swap(&mut self.finalized_real_points, &mut state.finalized);
        std::mem::swap(&mut self.metrics.saved_tile_refusals, &mut state.refusals);
        std::mem::swap(&mut active.wet, &mut state.wet);
        std::mem::swap(&mut self.ink_ledger, &mut state.ink);
        state
    }

    fn prepare_landing(&mut self) {
        let Some(active) = self.active_stroke.as_ref() else {
            return;
        };
        if self.pending_up.is_none()
            || active.landing.is_some()
            || active.momentum.is_some()
            || crate::brush::has_completions(&active.brush)
            || matches!(active.style.execution, BrushExecution::Smudge | BrushExecution::Liquify)
        {
            return;
        }
        let before = self.contact_state();
        let dabs = std::mem::take(&mut self.dabs);
        let batches = std::mem::take(&mut self.batches);
        self.finish_contact_dabs();
        let landed = std::mem::replace(&mut self.dabs, dabs);
        let landed_batches = std::mem::replace(&mut self.batches, batches);
        let path_diameters = self.active_stroke.as_ref().map_or(0., |active| self.dab_generator.path_diameters(&active.brush));
        let after = self.swap_contact_state(before);
        let scale = self.view.document_to_surface[0].hypot(self.view.document_to_surface[1]);
        let active = self.active_stroke.as_mut().expect("stroke is active");
        active.landing = Some(Landing {
            preview: crate::brush::landing_preview(&active.brush, &landed, scale),
            dabs: landed,
            batches: landed_batches,
            after,
            path_diameters,
        });
    }

    fn install_landing(&mut self, landing: Landing) {
        self.swap_contact_state(landing.after);
        let base = self.dabs.len().min(u32::MAX as usize) as u32;
        self.dabs.extend(landing.dabs);
        self.batches.extend(landing.batches.into_iter().map(|batch| DabBatch { first_dab: batch.first_dab.saturating_add(base), ..batch }));
    }

    fn release_taper(&mut self, release: Release) {
        let Some(active) = self.active_stroke.as_mut() else { return };
        let Some(taper) = active.taper.as_mut() else { return };
        taper.seal();
        let held = taper.released();
        taper.release(&self.dab_generator, &active.brush, release, |slice| {
            push_slice(
                &mut self.dabs, &mut self.batches, slice,
                active.id, active.target, &active.style, &mut active.persistent_started,
            );
        });
        if self.ink_observed && taper.released() > held {
            let points = taper.released_points();
            self.batch_ink_through(points);
        }
    }

    fn advance_momentum(&mut self, elapsed_micros: u32) {
        let Some((tail, emitted)) = self.active_stroke.as_mut().and_then(|a| a.momentum.as_mut()) else { return; };
        let end = ((u64::from(elapsed_micros) * 60 / 1_000_000) as usize).min(tail.len()).max(*emitted);
        self.pending_chunk_dabs.extend_from_slice(&tail[*emitted..end]);
        *emitted = end;
        self.flush_material_chunks(false);
    }

    pub fn complete_liquify_momentum(&mut self) {
        self.advance_momentum(u32::MAX);
    }

    fn flush_material_chunks(&mut self, flush_tail: bool) {
        let Some(active) = self.active_stroke.as_ref() else {
            return;
        };
        if !matches!(active.style.execution, BrushExecution::Smudge | BrushExecution::Liquify) {
            return;
        }
        let liquify = active.style.execution == BrushExecution::Liquify;

        let mut consumed = 0;
        loop {
            let pending = &self.pending_chunk_dabs[consumed..];
            let chunk_len = if liquify { pending.len().min(layer_core::liquify::CHUNK_DABS) } else { next_smudge_chunk_len(pending, DabBatchKind::Persistent, false) };
            if chunk_len == 0 {
                break;
            }
            let reached_boundary =
                chunk_len == if liquify { layer_core::liquify::CHUNK_DABS } else { MAX_SMUDGE_DABS_PER_BATCH } || chunk_len < pending.len();
            if !flush_tail && !reached_boundary {
                break;
            }

            let start = self.dabs.len();
            self.dabs.extend_from_slice(&pending[..chunk_len]);
            consumed += chunk_len;
            self.admit_stroke_dabs(start);
            if self.dabs.len() == start {
                continue;
            }
            let active = self.active_stroke.as_mut().expect("stroke remains active");
            push_translated_batches(
                active, &mut self.dabs, &mut self.batches, start,
                DabBatchKind::Persistent, !active.persistent_started, None,
            );
            active.persistent_started = true;
            active.committed_chunk_dabs = active.committed_chunk_dabs.saturating_add(chunk_len);
        }
        if consumed > 0 {
            // One compaction after the event keeps a long coalesced segment
            // linear; draining each tiny chunk would repeatedly shift the
            // unconsumed tail.
            self.pending_chunk_dabs.drain(..consumed);
        }
    }

    fn finish_persistent_stroke(&mut self) {
        if self.active_stroke.as_ref().is_some_and(|a| a.style.stamp_wet_mix() && !a.target.is_coverage()) {
            self.flush_wet(&[], true);
        }
        let active = self.active_stroke.as_ref().expect("stroke is active");
        let targets: Vec<_> = std::iter::once((active.target, active.style.clone()))
            .chain(active.extra_targets.iter().map(|e| (e.target, e.style.clone())))
            .collect();
        let (id, started) = (active.id, active.persistent_started);
        for (target, style) in targets {
            if let Some(batch) =
                self.batches.iter_mut().rev().find(|batch| {
                    batch.stroke_id == id && batch.target == target && batch.kind == DabBatchKind::Persistent
                })
            {
                batch.stroke_end = true;
                continue;
            }
            // Preserve pen-up even when spacing emitted no contact in this frame.
            // Stateful renderers still need to finalize accumulated stroke state.
            self.batches.push(DabBatch {
                preview_end: None,
                stroke_id: id,
                target,
                kind: DabBatchKind::Persistent,
                stroke_start: !started,
                stroke_end: true,
                held_preview: false,
                first_dab: self.dabs.len().min(u32::MAX as usize) as u32,
                dab_count: 0,
                first_stroke_dab: 0,
                style,
                damage: Rect::EMPTY,
            });
        }
    }

    fn build_predicted_preview(
        &mut self,
        timestamp_ns: Option<u64>,
        presentation_timestamp_ns: Option<u64>,
        boundary: bool,
    ) {
        self.batches.extend(self.liquify_preview.iter().cloned());
        self.prepare_landing();
        let Some(active) = self.active_stroke.as_mut() else {
            return;
        };
        if active.style.stamp_wet_mix() && !active.target.is_coverage() {
            return;
        }
        let start = self.dabs.len();
        if matches!(active.style.execution, BrushExecution::Smudge | BrushExecution::Liquify) {
            self.dabs.extend_from_slice(&self.pending_chunk_dabs);
        }
        if active.momentum.is_some() {
            self.push_active_preview(start);
            return;
        }
        let latest = match self.builder.real_points().last().copied() {
            Some(point) => point,
            None => {
                self.push_active_preview(start);
                return;
            }
        };
        let policy = InstantFeedbackConfig {
            use_platform_prediction: active.feedback.use_platform_prediction
                && self.builder.last_event().is_some_and(|event| self.predicting_tools.contains(&event.tool)),
            ..active.feedback
        };
        let feedback = if active.style.execution == BrushExecution::Liquify {
            InstantFeedbackConfig { use_platform_prediction: false, prediction_horizon_micros: 0, ..policy }
        } else {
            policy
        };
        let (now_elapsed, requested_elapsed) = tip_times(feedback, latest,
            |timestamp| self.builder.elapsed_micros_at(timestamp).unwrap_or(latest.elapsed_micros), timestamp_ns, presentation_timestamp_ns);
        if active.feedback.enabled {
            self.recording.query(
                crate::recording::Policy {
                    config: policy,
                    transform: self.view.document_to_surface,
                },
                now_elapsed,
                requested_elapsed,
            );
        }
        let stroke_offset = Self::active_stroke_offset(active, self.editor.document());
        let tol_doc = layer_core::CURVE_FILL_TOLERANCE_PX
            / f64::from(self.view.document_to_surface[0].hypot(self.view.document_to_surface[1]).max(1e-6));
        let curve = active.ruler.and_then(|r| {
            r.curve().map(|c| (c.translated(layer_core::Point { x: -stroke_offset.x, y: -stroke_offset.y }), r.progress(), tol_doc))
        });
        let input = TipInput {
            real: self.builder.real_points(),
            pending: &self.builder.real_points()[self.finalized_real_points..],
            platform: if feedback.use_platform_prediction { self.builder.predicted_points() } else { &[] }, brush: &active.brush, feedback,
            transform: self.view.document_to_surface, now: now_elapsed, requested: requested_elapsed,
            ending: self.pending_up.and_then(|(_, parked)| self.builder.elapsed_micros_at(parked)),
            boundary,
            held: active.taper.as_ref(),
            landing: active.landing.as_ref().map(|landing| (landing.preview.as_slice(), landing.path_diameters)),
            curve,
        };
        let source = active.tip.build(&self.dab_generator, input, start, &mut self.dabs);
        self.push_active_preview(start);
        match source {
            Some(TipSource::Platform) => self.metrics.platform_prediction_frames = self.metrics.platform_prediction_frames.saturating_add(1),
            Some(TipSource::Engine) => self.metrics.engine_prediction_frames = self.metrics.engine_prediction_frames.saturating_add(1),
            _ => {}
        }
    }

    fn push_active_preview(&mut self, start: usize) {
        let active = self.active_stroke.as_ref().expect("stroke is active");
        if self.dabs.len() == start && !(active.persistent_started && active.style.execution == BrushExecution::Liquify) {
            return;
        }
        let preview_end = self.dabs[start..]
            .iter()
            .rposition(|dab| dab.is_completion() && dab.previous_contact[2..] == [0.; 2])
            .map(|index| index as u32);
        push_translated_batches(
            active, &mut self.dabs, &mut self.batches, start,
            DabBatchKind::Preview, !active.persistent_started, preview_end,
        );
        if self.ink_observed && self.dabs.len() > start {
            let estimated = self.estimates.by_index.first().map(|&(index, _)| index);
            self.preview_ink = InkMark::advanced(self.preview_ink, self.ink_mark_through(estimated.unwrap_or(self.builder.real_points().len())));
        }
    }

    fn rebuild_wet_batches(&mut self, id: StrokeId, target: SourceTarget, style: &DabStyle, limit: Option<(u32, u32)>, drop_tail: usize) {
        if !style.stamp_wet_mix() || target.is_coverage() {
            return;
        }
        let extent = self.document().target_extent(target);
        let raw = std::mem::take(&mut self.dabs);
        self.batches.clear();
        let expanded = frame_steps::WetPending::default().push(style, &raw, extent, true);
        let (mut second, mut primary): (Vec<Dab>, Vec<Dab>) = expanded.into_iter().partition(|d| d.is_second_tip());
        if let Some((max_primary, max_second)) = limit {
            primary.truncate(max_primary as usize);
            second.truncate(max_second as usize);
        } else if drop_tail > 0 {
            primary.truncate(primary.len().saturating_sub(drop_tail));
        }
        primary.extend(second);
        let mut started = false;
        push_slice(&mut self.dabs, &mut self.batches, &primary, id, target, style, &mut started);
    }

    #[cfg_attr(target_arch="wasm32",expect(clippy::arc_with_non_send_sync,reason="Shared single-threaded Wasm ownership preserves the native Arc contract"))]
    fn build_full_scene(&mut self) {
        if self.active_stroke.is_none() && !self.rebuild_completed {
            return;
        }
        self.dabs.clear();
        self.batches.clear();
        if self.rebuild_completed
            && let Some(stroke) = self.completed_stroke.as_ref()
        {
            self.rebuild_completed = false;
            if let Some(before) = &self.completed_before {
                self.restore_rasters.push((stroke.target, before.clone()));
            }
            let mut style = stroke_style(&self.backend, &stroke.brush, stroke.tool);
            if let Some(ctx) = stroke.ordered_context { style.diameter = ctx.scale_diameter(&stroke.brush, style.diameter); }
            style.alpha_locked = stroke.alpha_locked;
            if stroke.brush.execution == BrushExecution::Liquify
                && let SourceTarget::Paint(handle) = stroke.target
                && let Some(source) = self.document().scene().paint(handle)
            {
                let mut source = source.clone();
                if let Some(before) = &self.completed_before { source.raster = before.clone(); }
                style.liquify = Some(std::sync::Arc::new(layer_core::liquify::Context::for_source(&source, stroke.alpha_locked)));
            }
            style.blend_space = stroke.blend_space;
            style.selection = stroke.selection.clone();
            style.retouch = stroke.retouch.clone();
            style.paper = stroke.paper.clone();
            style.symmetry = stroke.symmetry.map(|guide| layer_render::DabSymmetry { guide, placed: false });
            let wet_stamp = style.stamp_wet_mix() && !stroke.target.is_coverage();
            let raw_limit = if wet_stamp { None } else { self.completed_dab_limit };
            let mut generator = DabGenerator::new(self.document().composition().color.space);
            generator.reset_for_replay(stroke);
            style.stroke_color = Some(generator.stroke_color(&stroke.brush));
            let mut started = false;
            let liquify = stroke.brush.execution == BrushExecution::Liquify;
            if crate::brush::tapers(&stroke.brush) {
                replay_tapered(
                    stroke,
                    &mut generator,
                    &style,
                    raw_limit,
                    &mut self.dabs,
                    &mut self.batches,
                );
            } else {
                let mut rests: &[_] = &stroke.rests;
                let mut remaining = raw_limit.map(|(dabs, hits)| (dabs as usize, hits as usize));
                for (point_index, point) in stroke.points.iter().copied().enumerate() {
                    let start = if liquify { 0 } else { self.dabs.len() };
                    let last = point_index + 1 == stroke.points.len();
                    let mut damage = if stroke.pen_up && last {
                        generator.append_end(point, &stroke.brush, &mut self.dabs)
                    } else {
                        generator.append_committed(point, &stroke.brush, &mut self.dabs)
                    };
                    damage = damage.union(generator.append_rests_after(point_index as u32 + 1, &mut rests, &stroke.brush, &mut self.dabs));
                    match remaining.as_mut() {
                        Some((dabs, hits)) => {
                            let kept = (self.dabs.len() - start).min(*dabs);
                            self.dabs.truncate(start + kept);
                            *dabs -= kept;
                            let mut second = Vec::new();
                            generator.drain_second(&mut second);
                            second.truncate(*hits);
                            *hits -= second.len();
                            self.dabs.append(&mut second);
                            damage = style.damage(&self.dabs[start..]);
                        }
                        None => {
                            if last {
                                damage = damage.union(generator.finish(&stroke.brush, &mut self.dabs));
                            }
                            damage = damage.union(generator.drain_second(&mut self.dabs));
                        }
                    }
                    if liquify {
                        if point_index + 1 != stroke.points.len() { continue; }
                        let delta = if matches!(stroke.target, SourceTarget::Coverage(_)) {
                            [0., 0.]
                        } else {
                            let o = layer_core::offsets::point(self.document().target_offset(stroke.target));
                            [-o.x, -o.y]
                        };
                        let raw_damage = damage_for_dabs(&self.dabs);
                        damage = translate_dabs_in_place(&mut self.dabs, delta, raw_damage);
                    }
                    push_persistent_range(
                        &mut self.batches, &self.dabs, stroke.id, stroke.target, &style, start, damage, &mut started,
                    );
                }
            }
            let (id, target, is_stamp) = (stroke.id, stroke.target, stroke.brush.is_stamp());
            self.rebuild_wet_batches(id, target, &style, self.completed_dab_limit, 0);
            if let Some(batch) = self
                .batches
                .iter_mut()
                .rev()
                .find(|batch| batch.stroke_id == id)
            {
                batch.stroke_end = true;
            } else if is_stamp {
                self.batches.push(DabBatch {
                    preview_end: None,
                    stroke_id: id,
                    target,
                    kind: DabBatchKind::Persistent,
                    stroke_start: true,
                    stroke_end: true,
                    held_preview: false,
                    first_dab: self.dabs.len().min(u32::MAX as usize) as u32,
                    dab_count: 0,
                    first_stroke_dab: 0,
                    style: style.clone(),
                    damage: Rect::EMPTY,
                });
            }
        }
        if let Some(active) = self.active_stroke.as_ref() {
            let mut generator = DabGenerator::new(self.document().composition().color.space);
            generator.reset_for_stroke_with_context(active.id, &active.brush, active.ordered_context);
            generator.set_barrel_twist(active.barrel_twist);
            let point_count = self.finalized_real_points;
            if matches!(active.style.execution, BrushExecution::Smudge | BrushExecution::Liquify) {
                let mut replay_dabs = Vec::new();
                let ending = self.builder.ending() && point_count == self.builder.real_points().len();
                generator.append_points_checked(
                    &self.builder.real_points()[..point_count], &active.rests, &active.brush, ending, &mut replay_dabs,
                    |_, _| true,
                );
                if let Some((tail, emitted)) = &active.momentum {
                    generator.finish_contact(&active.brush, &mut replay_dabs);
                    replay_dabs.extend_from_slice(&tail[..*emitted]);
                }
                replay_dabs.truncate(active.committed_chunk_dabs.min(replay_dabs.len()));
                if !replay_dabs.is_empty() {
                    let start = self.dabs.len();
                    self.dabs.extend_from_slice(&replay_dabs);
                    push_translated_batches(
                        active, &mut self.dabs, &mut self.batches, start, DabBatchKind::Persistent, true, None,
                    );
                }
                return;
            }
            let (id, target, style) = (active.id, active.target, active.style.clone());
            if let Some(held) = &active.taper {
                generator.begin_taper(&active.brush);
                let mut replica = HeldStroke::with_cuts(held.cuts());
                let mut fed = Vec::new();
                for (index, point) in self.builder.real_points()[..held.fed() as usize].iter().copied().enumerate() {
                    let end = index as u32 + 1;
                    generator.append_committed(point, &active.brush, &mut fed);
                    replica.stage(&mut generator, fed.drain(..), end);
                    if replica.at_cut(end) {
                        replica.seal();
                    }
                }
                let (dabs, batches, mut started) = (&mut self.dabs, &mut self.batches, false);
                replica.release(&generator, &active.brush, Release::First(held.released()), |slice| {
                    push_slice(dabs, batches, slice, id, target, &style, &mut started);
                });
                let mut hits = Vec::new();
                generator.drain_second(&mut hits);
                push_slice(dabs, batches, &hits, id, target, &style, &mut started);
            } else {
                let mut started = false;
                let mut rests = active.rests.as_slice();
                for (point_index, point) in self.builder.real_points()[..point_count]
                    .iter()
                    .copied()
                    .enumerate()
                {
                    let start = self.dabs.len();
                    let damage = generator.append_committed(point, &active.brush, &mut self.dabs)
                        .union(generator.append_rests_after(point_index as u32 + 1, &mut rests, &active.brush, &mut self.dabs))
                        .union(generator.drain_second(&mut self.dabs));
                    push_persistent_range(
                        &mut self.batches, &self.dabs, id, target, &style, start, damage, &mut started,
                    );
                }
            }
            let drop_tail = active.wet.pending.len();
            self.rebuild_wet_batches(id, target, &style, None, drop_tail);
        }
    }

    fn record_builder_sample(&mut self, event: PenEvent) {
        use crate::recording::Event;
        if event.flags.contains(SampleFlags::PREDICTED) {
            if let Some(&p) = self.builder.predicted_points().last() {
                self.recording.event(Event::Predicted(p.into()));
            }
        } else if let Some(&p) = self.builder.real_points().last() {
            self.recording.event(Event::Sample(p.into()));
        }
    }

    fn cancel_active(&mut self) {
        self.pending_up = None;
        self.recording.end(true);
        self.active_restore();
        if let Some(start) = self.active_stroke.as_ref().and_then(|active| active.clone_start) {
            let generation = self.contact_settings.as_ref().unwrap_or(&self.settings).clone_generation;
            self.sync_clone_source(generation, start);
        }
        let keep_unpublished_stamp = self
            .active_stroke
            .as_ref()
            .filter(|active| active.brush.is_stamp() && self.stamp_journal.has_unpublished())
            .map(|active| (active.target, active.id));
        if let Some(active) = &self.active_stroke {
            layer_render::withdraw_stroke(&mut self.batches, &mut self.dabs, active.id, false);
            self.stamp_journal.cancel(active.id);
            self.ink_ledger.withdraw(active.id);
            self.preview_ink = None;
        }
        if let Some(p) = self.active_stroke.as_mut().and_then(|a| a.live_provisional.take()) {
            self.live_edit.fail_settles_for(p.target_generation, false);
        }
        self.estimates.clear();
        self.builder.cancel();
        self.active_stroke = None;
        self.clone_stroke = None;
        self.pending_chunk_dabs.clear();
        self.finalized_real_points = 0;
        self.dab_generator.reset();
        if let Some((target, stroke_id)) = keep_unpublished_stamp {
            self.backend.cancel_active_stamp(target, stroke_id);
            self.composite_all = true;
        } else {
            self.rebuild_all = true;
        }
    }

    fn commit_active(&mut self, offset: layer_core::Point) -> Result<(), EngineError<B::Error>> {
        self.flush_material_chunks(true);
        self.finish_persistent_stroke();
        self.batch_ink_through(self.builder.real_points().len());
        self.replay_retouch_misses().map_err(EngineError::Document)?;
        let active = self.active_stroke.take().expect("stroke is active");
        if self.ink_observed {
            let shown = self.ink.filter(|shown| shown.stroke == active.id).map_or(0, |shown| shown.through_ns);
            let tail = self.ink_ledger.seal(active.id)
                .map(|(painted, tail)| (painted.max(shown), tail))
                .filter(|(covered, tail)| tail.through_ns > *covered)
                .and_then(|(covered, tail)| Some((self.first_sample_after(covered)?, tail)));
            self.unpainted_tail = tail.or(self.unpainted_tail);
            self.unsettled_strokes.push_back(active.id);
        }
        #[cfg(any(test, feature = "bench"))]
        let stroke_id = active.id;
        let provisional = active.live_provisional;
        self.estimates.clear();
        self.recording.end(false);
        let pen_up = self.builder.ending();
        let points = self.builder.finish().unwrap_or_default();
        if self.clone_stroke.take().is_some()
            && let Some(last) = points.last()
        {
            self.settings.clone_source
                .end_stroke(layer_core::Point { x: last.position.x + offset.x, y: last.position.y + offset.y });
        }
        if active.brush.execution == BrushExecution::Liquify && !active.persistent_started {
            if let Some(p) = provisional {
                self.live_edit.fail_settles_for(p.target_generation, true);
            }
            self.batches.retain(|b| b.stroke_id != active.id);
            self.finalized_real_points = 0;
            return Ok(());
        }
        let replay = active.retouch_missed;
        let alpha_locked = active.style.alpha_locked;
        let mut stroke = Stroke::new(
            active.id,
            active.target,
            active.tool,
            active.brush,
            points,
        )
        .map_err(EngineError::Document)?;
        stroke.pen_up = pen_up;
        stroke.alpha_locked = alpha_locked;
        stroke.blend_space = active.style.blend_space;
        stroke.barrel_twist = active.barrel_twist;
        stroke.ordered_context = Some(active.ordered_context);
        stroke.taper_cuts = active.taper.as_ref().map_or_else(Default::default, |taper| taper.cuts().into());
        stroke.rests = active.rests.into();
        stroke.selection = active.style.selection.clone();
        stroke.retouch = active.style.retouch.clone();
        stroke.paper = active.style.paper.clone();
        stroke.symmetry = active.style.symmetry.map(|symmetry| symmetry.guide);
        let drawn_damage = stroke.symmetry.map_or(active.damage, |guide| guide.reach(active.damage));
        let is_stamp = stroke.brush.is_stamp();
        let tile_bound = active.room.bound(&active.before);
        let stroke_drawn_complete = !active.room.refused && active.persistent_started;
        if is_stamp {
            let expected_owner = self.document().owner;
            let publication = layer_core::raster::RasterRevision::pending();
            publication.bound_pending_tiles(tile_bound);
            self.stamp_journal.mark_closing(
                active.id,
                Some(publication.clone()),
                expected_owner,
                active.paint_color,
                active.persistent_started,
            );
            let completed_stroke = self.capture_live_pending_original(
                stroke,
                &active.before,
                drawn_damage,
                active.live_contact,
                active.raw_tool,
                active.tool_is_pen,
                active.effective_tilt,
                active.input_scale,
                active.selection_version,
                stroke_drawn_complete,
                active.live_eligible_brush,
                active.live_holds,
                active.live_holds_overflow,
                None,
                provisional,
            );
            self.completed_stroke = Some(completed_stroke);
            self.completed_dab_limit = None;
            self.completed_before = Some(active.before);
            self.completed_clone_start = None;
            self.completed_publication = Some(publication);
            if replay {
                self.rebuild_all |= !self.backend.supports_raster_damage();
                self.rebuild_completed = true;
            }
            self.metrics.committed_strokes = self.metrics.committed_strokes.saturating_add(1);
            #[cfg(any(test, feature = "bench"))]
            self.log_commit(stroke_id);
            self.finalized_real_points = 0;
            return Ok(());
        }
        let publication = layer_core::raster::RasterRevision::pending();
        publication.bound_pending_tiles(tile_bound);
        let mut extra_publications = Vec::with_capacity(active.extra_targets.len());
        let has_extras = !active.extra_targets.is_empty();
        let edit = if !has_extras {
            Edit::SetRaster {
                target: active.target,
                revision: publication.clone(),
            }
        } else {
            let mut edits = Vec::with_capacity(active.extra_targets.len() + 1);
            edits.push(Edit::SetRaster {
                target: active.target,
                revision: publication.clone(),
            });
            for extra in active.extra_targets {
                let extra_pub = layer_core::raster::RasterRevision::pending();
                extra_pub.bound_pending_tiles(extra.room.bound_with_free(&extra.before, active.room.free));
                edits.push(Edit::SetRaster {
                    target: extra.target,
                    revision: extra_pub.clone(),
                });
                extra_publications.push((extra.target, extra_pub));
            }
            Edit::Batch(edits)
        };
        if let Err(err) = self.editor.perform(edit) {
            if let Some(p) = provisional {
                self.live_edit.fail_settles_for(p.target_generation, !p.invalidated);
            }
            return Err(EngineError::Document(err));
        }
        let completed_stroke = if !has_extras {
            self.capture_live_pending_original(
                stroke,
                &active.before,
                drawn_damage,
                active.live_contact,
                active.raw_tool,
                active.tool_is_pen,
                active.effective_tilt,
                active.input_scale,
                active.selection_version,
                stroke_drawn_complete,
                active.live_eligible_brush,
                active.live_holds,
                active.live_holds_overflow,
                Some(publication.clone()),
                provisional,
            )
        } else {
            if let Some(p) = provisional {
                self.live_edit.fail_settles_for(p.target_generation, !p.invalidated);
            }
            self.live_edit.pending_original = None;
            CompletedStroke::Owned(stroke)
        };
        self.completed_stroke = Some(completed_stroke);
        self.completed_dab_limit = None;
        self.completed_before = Some(active.before);
        self.completed_clone_start = active.clone_start;
        self.completed_publication = Some(publication);
        self.completed_extra_publications = extra_publications;
        if active.persistent_started
            && let Some(color) = active.paint_color
        {
            self.used_colors.retain(|c| *c != color);
            if self.used_colors.len() == 64 {
                self.used_colors.remove(0);
            }
            self.used_colors.push(color);
        }
        if replay {
            self.rebuild_all |= !self.backend.supports_raster_damage();
            self.rebuild_completed = true;
        }
        self.metrics.committed_strokes = self.metrics.committed_strokes.saturating_add(1);
        #[cfg(any(test, feature = "bench"))]
        self.log_commit(stroke_id);
        self.finalized_real_points = 0;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn capture_live_pending_original(
        &mut self,
        stroke: Stroke,
        before: &layer_core::raster::RasterRevision,
        visible_bounds: Rect,
        live_contact: Option<crate::live_edit::LiveContactMetadata>,
        raw_tool: StrokeTool,
        tool_is_pen: bool,
        effective_tilt: bool,
        input_scale: f32,
        selection_version: Option<layer_core::raster::ContentStamp>,
        stroke_drawn_complete: bool,
        live_eligible_brush: bool,
        live_holds: Vec<(u32, u32)>,
        live_holds_overflow: bool,
        publication: Option<layer_core::raster::RasterRevision>,
        provisional: Option<crate::live_edit::ProvisionalLiveContact>,
    ) -> CompletedStroke {
        let live_contact = live_contact.unwrap_or(crate::live_edit::LiveContactMetadata {
            preset_id: 0,
            contact_generation: 0,
            primary_color_linear: stroke.brush.color_rgba_linear,
        });
        let eligible = live_eligible_brush
            && crate::live_edit::is_live_edit_eligible(
                &stroke.brush,
                raw_tool,
                Some(stroke.target),
            );
        let within_retention = stroke.points.len() <= crate::live_edit::MAX_EDITABLE_POINTS
            && stroke.taper_cuts.len() <= crate::live_edit::MAX_EDITABLE_TAPER_CUTS
            && !live_holds_overflow;
        let target_generation = provisional
            .as_ref()
            .map_or_else(|| self.live_edit.next_target_generation(), |p| p.target_generation);
        let contact_valid = self.live_edit.contact_generation_valid(&live_contact);
        let invalidated = provisional.as_ref().is_some_and(|p| p.invalidated) || !contact_valid;
        let original_complete = stroke_drawn_complete && eligible;
        let too_long = eligible && !within_retention;
        if invalidated || !original_complete || too_long {
            if too_long && !invalidated && original_complete {
                let had_settle = self
                    .live_edit
                    .accepted_settles
                    .iter()
                    .any(|s| s.target_generation == target_generation);
                self.live_edit.fail_settles_for(target_generation, false);
                if had_settle {
                    self.live_edit.notices.push_back(crate::live_edit::LiveEditNotice::TooLong);
                }
            } else {
                self.live_edit.fail_settles_for(target_generation, !invalidated);
            }
        }
        let stroke_id = stroke.id;
        let target = stroke.target;
        let (completed_stroke, pending_stroke) = if eligible && within_retention {
            let shared = Arc::new(stroke);
            let clone = Arc::clone(&shared);
            (CompletedStroke::Shared(shared), Some(clone))
        } else {
            (CompletedStroke::Owned(stroke), None)
        };
        if eligible {
            self.live_edit.pending_original = Some(crate::live_edit::PendingLiveStroke {
                stroke_id,
                target,
                target_generation,
                contact: live_contact,
                raw_tool,
                tool_is_pen,
                effective_tilt,
                input_scale,
                selection_version,
                original_complete,
                too_long,
                invalidated,
                stroke: pending_stroke,
                live_holds: Arc::from(live_holds),
                publication,
                before: before.clone(),
                visible_bounds,
            });
        } else {
            self.live_edit.pending_original = None;
        }
        completed_stroke
    }

    fn finish_over_budget_contact(&mut self) -> Result<bool,EngineError<B::Error>> {
        if self.active_stroke.is_some() && self.pending_up.is_none()
            && self.builder.real_points().len()>=MAX_CONTACT_POINTS
            && self.backend.can_capture_raster()
            && !self.stamp_journal.has_unpublished()
        {
            let event=self.builder.last_event().expect("an active stroke has input");
            self.process_captured_event(PenEvent { phase: PenPhase::Up, ..event })?;
            self.metrics.input_budget_completions=self.metrics.input_budget_completions.saturating_add(1);
            return Ok(true);
        }
        Ok(false)
    }
}

/// `retouch` copying through the document offset `offset`, in `layer`'s pixels.
fn clone_mapping(document: &Document, layer: SourceTarget, retouch: Retouch, offset: [f32; 2], flip: [bool; 2]) -> Retouch {
    retouch.cloning(offset, flip, layer_core::offsets::point(document.target_offset(layer)))
}

struct LateClone { stroke: StrokeId, ends: Vec<(u64, layer_core::Point)>, shown: Option<layer_core::Point>, before: Option<layer_core::Point> }

fn original_up(event: &PenEvent) -> bool {
    event.phase == PenPhase::Up && !event.flags.contains(SampleFlags::CORRECTION)
}

fn raster_edit_batch(batch: &DabBatch) -> bool {
    matches!(batch.kind, DabBatchKind::RasterOperation(_))
        || batch.kind == DabBatchKind::Persistent && batch.style.liquify.as_ref().is_some_and(|context| context.amount.is_some())
}

fn replay_tapered(
    stroke: &Stroke,
    generator: &mut DabGenerator,
    style: &DabStyle,
    dab_limit: Option<(u32, u32)>,
    dabs: &mut Vec<Dab>,
    batches: &mut Vec<DabBatch>,
) {
    let mut started = false;
    let mut replica = crate::live_edit::stage_tapered_stroke(
        &stroke.points,
        &stroke.taper_cuts,
        stroke.pen_up,
        &stroke.brush,
        generator,
        None,
    )
    .expect("unbounded replay");
    let mut remaining = dab_limit.map_or(usize::MAX, |(limit, _)| limit as usize);
    replica.release(generator, &stroke.brush, Release::All, |slice| {
        let take = slice.len().min(remaining);
        if take > 0 {
            push_slice(dabs, batches, &slice[..take], stroke.id, stroke.target, style, &mut started);
            remaining -= take;
        }
    });
    let mut hits = Vec::new();
    generator.drain_second(&mut hits);
    hits.truncate(dab_limit.map_or(usize::MAX, |(_, hits)| hits as usize));
    push_slice(dabs, batches, &hits, stroke.id, stroke.target, style, &mut started);
}

fn pending_rasters(document: &Document) -> impl Iterator<Item = &layer_core::raster::RasterRevision> {
    document.artwork.paint.iter().map(|(_, _, source)| &source.raster)
        .chain(document.artwork.coverage.iter().map(|(_, _, source)| &source.raster))
        .filter(|root| root.try_data().is_none())
}

pub(crate) fn stroke_style(renderer: &impl CanvasRenderer, brush: &BrushSnapshot, tool: StrokeTool) -> DabStyle {
    let mut style = DabStyle::for_brush(brush, tool);
    if style.is_stamp() {
        style.tip_bounds = style.ink_bounds(|id| renderer.tip_bounds(id));
    }
    style
}

pub(crate) fn prepare_stroke_style(
    renderer: &impl CanvasRenderer,
    brush: &mut BrushSnapshot,
    tool: StrokeTool,
) -> DabStyle {
    let style = stroke_style(renderer, brush, tool);
    if style.second_brush.is_none() {
        brush.second_brush = None;
    }
    if style.tip_colors.is_empty() {
        brush.tip_colors = Default::default();
    }
    if style.active_ribbon_color().is_none()
        && let Some(grain) = &mut brush.grain
    {
        grain.color = None;
    }
    style
}

fn push_slice(
    dabs: &mut Vec<Dab>,
    batches: &mut Vec<DabBatch>,
    slice: &[Dab],
    stroke_id: StrokeId,
    target: SourceTarget,
    style: &DabStyle,
    started: &mut bool,
) {
    if slice.is_empty() {
        return;
    }
    let first_dab = dabs.len();
    dabs.extend_from_slice(slice);
    batches.push(DabBatch {
        preview_end: None,
        stroke_id,
        target,
        kind: DabBatchKind::Persistent,
        stroke_start: !*started,
        stroke_end: false,
        held_preview: false,
        first_dab: first_dab.min(u32::MAX as usize) as u32,
        dab_count: slice.len().min(u32::MAX as usize) as u32,
        first_stroke_dab: 0,
        style: style.clone(),
        damage: style.damage(slice),
    });
    *started = true;
}

fn translate_dab(mut dab: Dab, delta: [f32; 2]) -> Dab {
    dab.center.x += delta[0];
    dab.center.y += delta[1];
    dab
}

fn translate_dabs_in_place(dabs: &mut [Dab], delta: [f32; 2], damage: Rect) -> Rect {
    if delta == [0., 0.] || dabs.is_empty() {
        return damage;
    }
    for dab in dabs.iter_mut() {
        dab.center.x += delta[0];
        dab.center.y += delta[1];
    }
    damage_for_dabs(dabs)
}

fn push_translated_dabs(dabs: &mut Vec<Dab>, start: usize, count: usize, delta: [f32; 2], damage: Rect) -> (usize, Rect) {
    if delta == [0., 0.] || count == 0 {
        return (start, damage);
    }
    let first = dabs.len();
    dabs.reserve(count);
    for index in start..start + count {
        dabs.push(translate_dab(dabs[index], delta));
    }
    (first, damage_for_dabs(&dabs[first..]))
}

fn push_translated_batches(
    active: &ActiveStroke,
    dabs: &mut Vec<Dab>,
    batches: &mut Vec<DabBatch>,
    start: usize,
    kind: DabBatchKind,
    stroke_start: bool,
    preview_end: Option<u32>,
) {
    let count = dabs.len() - start;
    let raw_damage = damage_for_dabs(&dabs[start..]);
    let extras: Vec<_> = active
        .extra_targets
        .iter()
        .map(|extra| {
            let (first, damage) = push_translated_dabs(dabs, start, count, extra.delta, raw_damage);
            (extra.target, &extra.style, first, damage)
        })
        .collect();
    let damage = translate_dabs_in_place(&mut dabs[start..start + count], active.primary_delta, raw_damage);
    let dab_count = count.min(u32::MAX as usize) as u32;
    let held_preview = kind == DabBatchKind::Preview
        && (active.taper.is_some() || active.landing.is_some() || stroke_start);
    let mut emit = |target, style: &DabStyle, first: usize, damage| {
        push_batches(
            batches,
            dabs,
            DabBatch {
                preview_end,
                stroke_id: active.id,
                target,
                kind,
                stroke_start,
                stroke_end: false,
                held_preview,
                first_dab: first.min(u32::MAX as usize) as u32,
                dab_count,
                first_stroke_dab: 0,
                style: style.clone(),
                damage,
            },
        );
    };
    emit(active.target, &active.style, start, damage);
    for (target, style, first, damage) in extras {
        emit(target, style, first, damage);
    }
}

#[allow(clippy::too_many_arguments)]
fn push_persistent_range(
    batches: &mut Vec<DabBatch>,
    dabs: &[Dab],
    stroke_id: StrokeId,
    target: SourceTarget,
    style: &DabStyle,
    start: usize,
    damage: Rect,
    started: &mut bool,
) -> bool {
    if dabs.len() <= start {
        return false;
    }
    push_batches(
        batches,
        dabs,
        DabBatch {
            preview_end: None,
            stroke_id,
            target,
            kind: DabBatchKind::Persistent,
            stroke_start: !*started,
            stroke_end: false,
            held_preview: false,
            first_dab: start.min(u32::MAX as usize) as u32,
            dab_count: dabs.len().saturating_sub(start).min(u32::MAX as usize) as u32,
            first_stroke_dab: 0,
            style: style.clone(),
            damage,
        },
    );
    *started = true;
    true
}

fn push_batches(batches: &mut Vec<DabBatch>, dabs: &[Dab], mut batch: DabBatch) {
    if !batch.style.tip_bounds.is_empty() {
        batch.damage = batch.style.damage(&dabs[batch.first_dab as usize..][..batch.dab_count as usize]);
    }
    if batch.style.execution == BrushExecution::Smudge {
        let original_first = batch.first_dab;
        let original_end = original_first.saturating_add(batch.dab_count);
        for first_dab in original_first..original_end {
            let index = first_dab as usize;
            push_mergeable_batch(
                batches,
                dabs,
                DabBatch {
                    stroke_start: batch.stroke_start && first_dab == original_first,
                    stroke_end: batch.stroke_end && first_dab + 1 == original_end,
                    first_dab,
                    dab_count: 1,
                    damage: damage_for_dabs(&dabs[index..index.saturating_add(1).min(dabs.len())]),
                    ..batch.clone()
                },
            );
        }
        return;
    }
    let max_dabs = match (batch.style.execution, batch.kind) {
        (BrushExecution::Dry | BrushExecution::Watercolor | BrushExecution::Clone | BrushExecution::Heal | BrushExecution::SpotHeal, _) => u32::MAX,
        (BrushExecution::Liquify, DabBatchKind::Preview) => u32::MAX,
        (BrushExecution::Liquify, _) => layer_core::liquify::CHUNK_DABS as u32,
        (BrushExecution::Smudge, _) => unreachable!("handled above"),
    };
    if batch.dab_count <= max_dabs {
        push_mergeable_batch(batches, dabs, batch);
        return;
    }

    let original_first = batch.first_dab;
    let original_end = original_first.saturating_add(batch.dab_count);
    let mut first_dab = original_first;
    while first_dab < original_end {
        let dab_count = (original_end - first_dab).min(max_dabs);
        let start = first_dab as usize;
        let end = start.saturating_add(dab_count as usize).min(dabs.len());
        push_mergeable_batch(
            batches,
            dabs,
            DabBatch {
                stroke_start: batch.stroke_start && first_dab == original_first,
                stroke_end: batch.stroke_end && first_dab + dab_count == original_end,
                first_dab,
                dab_count,
                damage: damage_for_dabs(&dabs[start..end]),
                ..batch.clone()
            },
        );
        first_dab += dab_count;
    }
}

fn push_mergeable_batch(batches: &mut Vec<DabBatch>, dabs: &[Dab], batch: DabBatch) {
    if let Some(last) = batches.last_mut()
        && (batch.style.execution == BrushExecution::Dry
            || batch.style.execution.retouches()
            || (batch.style.execution == BrushExecution::Smudge
                && smudge_batch_fits(
                    &dabs[last.first_dab as usize
                        ..batch.first_dab.saturating_add(batch.dab_count) as usize],
                    batch.kind,
                    batch.style.blender.kind == layer_core::BlenderKind::Dither,
                )))
        && last.stroke_id == batch.stroke_id
        && last.target == batch.target
        && last.kind == batch.kind
        && !last.stroke_end
        && last.first_dab.saturating_add(last.dab_count) == batch.first_dab
        && last.style == batch.style
        && (batch.style.blender.kind != layer_core::BlenderKind::Dither || batch.style.execution != BrushExecution::Smudge || {
            let passes = last.dab_count.saturating_add(batch.dab_count).div_ceil(MAX_SMUDGE_DABS_PER_BATCH as u32);
            layer_render::covered_tiles(last.damage.union(batch.damage)).saturating_mul(passes)
                <= MAX_DITHER_BATCH_TILE_PASSES
        })
    {
        last.dab_count = batch
            .first_dab
            .saturating_add(batch.dab_count)
            .saturating_sub(last.first_dab);
        last.damage = last.damage.union(batch.damage);
        last.stroke_end = batch.stroke_end;
        last.held_preview |= batch.held_preview;
        return;
    }
    batches.push(batch);
}

/// Committed chunks keep a fixed size so replays split a stroke the same way;
/// the disposable prediction tail takes as few passes as the travel limit allows.
fn next_smudge_chunk_len(dabs: &[Dab], kind: DabBatchKind, dither: bool) -> usize {
    let (most, diameters) = if dither { (MAX_DITHER_DABS_PER_BATCH, f32::INFINITY) }
        else if kind == DabBatchKind::Preview { (usize::MAX, f32::INFINITY) }
        else { (MAX_SMUDGE_DABS_PER_BATCH, MAX_SMUDGE_TRAVEL_DIAMETERS) };
    let mut damage = Rect::EMPTY;
    let mut travel = 0.0;
    let mut maximum_diameter = 0.0_f32;
    for (index, dab) in dabs.iter().take(most).enumerate() {
        let candidate_damage = damage.union(damage_for_dabs(std::slice::from_ref(dab)));
        let candidate_travel = travel + dab.motion[0].hypot(dab.motion[1]);
        let candidate_diameter = maximum_diameter.max(dab.radii[0].max(dab.radii[1]) * 2.0);
        if index > 0
            && ((!dither && candidate_travel > (candidate_diameter.max(0.01) * diameters).min(layer_core::SMUDGE_CHUNK_TRAVEL_LIMIT))
                || rect_area(candidate_damage)
                    > candidate_diameter.max(0.01).powi(2) * MAX_SMUDGE_DAMAGE_DIAMETERS_SQUARED)
        {
            return index;
        }
        damage = candidate_damage;
        travel = candidate_travel;
        maximum_diameter = candidate_diameter;
    }
    dabs.len().min(most)
}

fn smudge_batch_fits(dabs: &[Dab], kind: DabBatchKind, dither: bool) -> bool {
    !dabs.is_empty() && next_smudge_chunk_len(dabs, kind, dither) == dabs.len()
}

fn rect_area(rect: Rect) -> f32 {
    if rect.is_empty() {
        0.0
    } else {
        (rect.max.x - rect.min.x).max(0.0) * (rect.max.y - rect.min.y).max(0.0)
    }
}

#[derive(Debug)]
pub enum EngineError<E> {
    Document(DocumentError),
    Backend(E),
}

impl<E: fmt::Display> fmt::Display for EngineError<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Document(error) => write!(formatter, "document edit failed: {error}"),
            Self::Backend(error) => write!(formatter, "canvas renderer failed: {error}"),
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for EngineError<E> {}

impl<E> From<DocumentError> for EngineError<E> {
    fn from(error: DocumentError) -> Self { Self::Document(error) }
}

#[cfg(test)]
pub(crate) use tests::RecordingRenderer;

#[cfg(test)]
mod tests {
    include!("dry_tap_tests.rs");
    include!("canvas_fullscreen_tests.rs");
    include!("wet_tests.rs");
    include!("recording/canvas_tests.rs");
    include!("pencil_delivery_tests.rs");
    include!("ink_mark_tests.rs");
    use super::*;
    use crate::brush::dabs_cover_point;
    fn assert_authored_eq(left: &layer_core::authored::Artwork, right: &layer_core::authored::Artwork) {
        assert_eq!(left.id, right.id);
        assert_eq!(left.root, right.root);
        assert_eq!(left.default_output, right.default_output);
        assert_eq!(left.metadata, right.metadata);
        assert_eq!(left.extensions, right.extensions);
        macro_rules! records { ($($field:ident),*) => { $(assert_eq!(left.$field.iter().collect::<Vec<_>>(), right.$field.iter().collect::<Vec<_>>()));* }; }
        records!(compositions, stacks, occurrences, paint, coverage, effects, selections, guides, outputs);
    }
    fn active_paint(document: &Document) -> &layer_core::authored::PaintSource {
        let SourceTarget::Paint(handle) = document.working.target.unwrap() else { panic!("paint target"); };
        document.artwork.paint.get(handle).unwrap()
    }
    fn active_paint_mut(document: &mut Document) -> &mut layer_core::authored::PaintSource {
        let SourceTarget::Paint(handle) = document.working.target.unwrap() else { panic!("paint target"); };
        document.artwork.paint.get_mut(handle).unwrap()
    }
    fn composition_mut(document: &mut Document) -> &mut layer_core::authored::Composition {
        document.artwork.compositions.get_mut(document.artwork.root).unwrap()
    }
    fn active_occurrence(document: &Document) -> &layer_core::authored::Occurrence {
        document.artwork.occurrences.get(document.working.occurrence.unwrap()).unwrap()
    }
    fn active_occurrence_mut(document: &mut Document) -> &mut layer_core::authored::Occurrence {
        document.artwork.occurrences.get_mut(document.working.occurrence.unwrap()).unwrap()
    }
    fn paint_insert(document: &Document, source: layer_core::authored::PaintSource, name: &str, position: usize) -> (layer_core::authored::OccurrenceHandle, SourceTarget, Vec<Edit>) {
        let paint = layer_core::RecordChange::insert(&document.artwork.paint, source);
        let target = SourceTarget::Paint(paint.handle);
        let occurrence = layer_core::RecordChange::insert(&document.artwork.occurrences,
            layer_core::authored::Occurrence::new(layer_core::authored::OccurrenceContent::Paint(paint.handle), name));
        let handle = occurrence.handle;
        let stack = document.composition().result;
        let mut entries = document.artwork.stacks.get(stack).unwrap().clone(); entries.entries.insert(document.content_insertion(None, position).0, handle);
        (handle, target, vec![Edit::Paint(paint), Edit::Occurrence(occurrence),
            Edit::Stack(layer_core::RecordChange::replace(&document.artwork.stacks, stack, Some(entries)).unwrap())])
    }
    fn empty_paint(document: &Document) -> layer_core::authored::PaintSource {
        layer_core::authored::PaintSource { domain:document.composition().size, raster:Default::default(), base:None, operations:Arc::default() }
    }
    fn mask_edit(engine: &mut CanvasEngine<RecordingRenderer>, offset: [i64; 2]) -> Edit {
        let mut candidate = engine.document().clone();
        let handle = candidate.allocate_coverage_handle();
        let coverage = layer_core::CoverageSnapshot::reveal_all(handle, candidate.composition().size, offset);
        let mut occurrence = active_occurrence(&candidate).clone(); occurrence.mask = Some(coverage.use_);
        Edit::Batch(vec![Edit::Coverage(layer_core::RecordChange::insert(&engine.document().artwork.coverage, coverage.source)),
            replace_occurrence(engine.document(), occurrence)])
    }
    fn photo_handle() -> layer_core::authored::OccurrenceHandle { layer_core::authored::OccurrenceHandle::from_index(2) }
    fn replace_occurrence(document: &Document, value: layer_core::authored::Occurrence) -> Edit {
        Edit::Occurrence(layer_core::RecordChange::replace(&document.artwork.occurrences, document.working.occurrence.unwrap(), Some(value)).unwrap())
    }
    fn references(document: &Document, members: std::collections::BTreeSet<layer_core::authored::OccurrenceHandle>) -> Edit {
        Edit::Batch(document.artwork.occurrences.iter().filter_map(|(handle, _, occurrence)| {
            let reference = members.contains(&handle);
            (reference != occurrence.reference).then(|| {
                let mut value = occurrence.clone(); value.reference = reference;
                Edit::Occurrence(layer_core::RecordChange::replace(&document.artwork.occurrences, handle, Some(value)).unwrap())
            })
        }).collect())
    }
    fn selection_edit(document: &Document, selection: Option<layer_core::Selection>) -> Edit {
        let mut working = document.working.clone(); working.selection = selection; Edit::Working(working)
    }
    fn mask_target_edit(document: &Document, mask: bool) -> Edit {
        let mut working = document.working.clone();
        working.target = if mask { Some(SourceTarget::Coverage(active_occurrence(document).mask.as_ref().unwrap().source)) }
            else { document.scene().source_target(working.occurrence.unwrap()) };
        Edit::Working(working)
    }
    fn add_mask(document: &mut Document, offset: [i64; 2]) -> layer_core::authored::CoverageHandle {
        let coverage = layer_core::CoverageSnapshot::reveal_all(document.allocate_coverage_handle(), document.composition().size, offset);
        let target = coverage.target;
        document.artwork.coverage.install(target, coverage.source).unwrap();
        let mut occurrence = active_occurrence(document).clone(); occurrence.mask = Some(coverage.use_);
        document.apply(replace_occurrence(document, occurrence)).unwrap();
        target
    }
    fn rulers_edit(document: &Document, rulers: Vec<layer_core::Ruler>) -> Edit {
        let value = layer_core::authored::Guides { rulers };
        if let Some((handle, _, _)) = document.artwork.guides.iter().next() {
            Edit::Guides(layer_core::RecordChange::replace(&document.artwork.guides, handle, Some(value)).unwrap())
        } else { Edit::Guides(layer_core::RecordChange::insert(&document.artwork.guides, value)) }
    }
    fn color_edit(document: &Document, color: layer_core::color::DocumentColor) -> Edit {
        let mut composition = document.composition().clone(); composition.color = color;
        Edit::Composition(layer_core::RecordChange::replace(&document.artwork.compositions, document.artwork.root, Some(composition)).unwrap())
    }

    use crate::brush::pen_up_settlement_micros;
    use crate::feedback::surface_distance;
    use crate::input::{InputProducer, SampleFlags, ToolKind, input_queue};
    use crate::test_support::{event, view};
    use layer_core::{AssetId, DefaultBrushPreset, Point, default_brush};
    use layer_render::{BackendError, CanvasRenderer, FramePacket, HostImage};

    const TRANSFORM: ViewTransform = ViewTransform {
        revision: 1,
        ..ViewTransform::IDENTITY
    };

    fn engine(
        _name: &str,
        width: u32,
        height: u32,
    ) -> (InputProducer<PenEvent>, CanvasEngine<RecordingRenderer>) {
        engine_with(
            RecordingRenderer::default(),
            Document::new(layer_core::authored::PortableId::random(), width, height, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() }),
            view(width, height),
            TRANSFORM,
        )
    }

    #[test]
    fn queued_input_behind_a_full_frame_slot_waits_for_its_wake() {
        let (mut input, mut engine) = engine("Frame slot", 64, 64);
        engine.render_frame().unwrap();
        assert_eq!(engine.frame_demand(), layer_render::FrameDemand::Wait);
        engine.backend_mut().slot_full = true;
        input.push(event(1, PenPhase::Down, 16.)).unwrap();
        assert!(engine.has_pending_input());
        assert_eq!(engine.frame_demand(), layer_render::FrameDemand::Wait, "input behind a full frame slot must not poll frames");
        engine.backend_mut().open_slot_in_next_frame = true;
        let before = engine.backend().next_frame_calls.get();
        assert_eq!(engine.frame_demand(), layer_render::FrameDemand::Animate, "a slot that opens during next_frame must not leave queued input asleep");
        assert_eq!(engine.backend().next_frame_calls.get() - before, 1, "reading slot state after next_frame needs one backend scan");
        engine.backend_mut().open_slot_in_next_frame = false;
        engine.backend_mut().slot_opened.set(false);
        assert_eq!(engine.frame_demand(), layer_render::FrameDemand::Wait, "a slot that stays full still waits for its wake");
        engine.backend_mut().slot_full = false;
        assert_eq!(engine.frame_demand(), layer_render::FrameDemand::Animate);
    }

    #[test]
    fn a_root_published_during_the_backend_scan_wakes_pending_inventory_on_the_first_poll() {
        let (_input, mut engine) = engine("Published root during scan", 64, 64);
        engine.render_frame().unwrap();
        let handle = engine.document().working.occurrence.unwrap();
        let mut occurrence = engine.document().artwork.occurrences.get(handle).unwrap().clone();
        occurrence.name = "Pending inventory".into();
        let edit = Edit::Occurrence(layer_core::RecordChange::replace(
            &engine.document().artwork.occurrences, handle, Some(occurrence)).unwrap());
        engine.editor.perform(edit).unwrap();
        let root = layer_core::raster::RasterRevision::pending();
        engine.backend_mut().publish_root_in_next_frame = Some(root.clone());
        assert!(engine.editor.memory_report_pending());
        assert!(engine.backend().has_pending_submission());
        assert!(!engine.can_park());
        assert!(!engine.waits_on_backend());
        let before = engine.backend().next_frame_calls.get();
        let demand = engine.frame_demand();
        assert_eq!(engine.backend().next_frame_calls.get() - before, 1);
        assert!(root.try_data().is_some());
        assert!(engine.can_park());
        assert_eq!(demand, layer_render::FrameDemand::Work, "a root published during the backend scan must wake pending inventory on the first poll");
    }

    #[test]
    fn inventory_reports_wake_an_idle_frame_and_yield_to_active_input() {
        let (mut input, mut engine) = engine("Inventory idle", 64, 64);
        engine.render_frame().unwrap();
        let rename = |engine: &mut CanvasEngine<RecordingRenderer>, name: &str| {
            let handle = engine.document().working.occurrence.unwrap();
            let mut occurrence = engine.document().artwork.occurrences.get(handle).unwrap().clone();
            occurrence.name = name.into();
            let edit = Edit::Occurrence(layer_core::RecordChange::replace(
                &engine.document().artwork.occurrences, handle, Some(occurrence)).unwrap());
            engine.editor.perform(edit).unwrap();
        };
        rename(&mut engine, "Idle rename");
        assert!(engine.editor.memory_report_pending());
        assert!(engine.can_park());
        assert!(engine.frame_demand() != layer_render::FrameDemand::Wait);
        engine.render_frame().unwrap();
        assert!(!engine.editor.memory_report_pending());
        assert!(engine.frame_demand() == layer_render::FrameDemand::Wait);

        input.push(event(1, PenPhase::Down, 16.)).unwrap();
        engine.render_frame().unwrap();
        assert!(engine.has_active_stroke());
        rename(&mut engine, "Active rename");
        assert!(engine.editor.memory_report_pending());
        engine.release_idle_buffers();
        assert!(engine.editor.memory_report_pending());
        engine.render_frame().unwrap();
        assert!(engine.has_active_stroke());
        assert!(engine.editor.memory_report_pending());
        input.push(event(2, PenPhase::Up, 16.)).unwrap();
        engine.render_frame().unwrap();
        engine.render_frame().unwrap();
        assert!(!engine.editor.memory_report_pending());
        rename(&mut engine, "Parking rename");
        engine.release_idle_buffers();
        assert!(!engine.editor.memory_report_pending());
    }

    fn second_brush_test(join: layer_core::SecondBrushJoin, strength: f32, size_ratio: f64, spacing: f32, count: u8) -> layer_core::BrushSecond {
        let mut second = layer_core::BrushSecond { join, strength, size_ratio, ..Default::default() };
        second.brush.spacing = spacing;
        second.brush.shape.count = count;
        second
    }

    #[test]
    fn a_second_tip_stroke_commits_its_hits_after_the_first_tip_and_predicts_them_too() {
        let (mut input, mut engine) = engine("second tip", 256, 128);
        engine.set_brush(BrushSnapshot {
            diameter: 20.,
            second_brush: Some(second_brush_test(layer_core::SecondBrushJoin::Multiply, 1., 0.5, 0.5, 1)),
            ..Default::default()
        }).unwrap();
        input.push(event(1, PenPhase::Down, 32.)).unwrap();
        engine.render_frame_at(1_000_000).unwrap();
        let mut predicted = 0;
        for i in 2..12u64 {
            input.push(event(i, PenPhase::Move, 32. + 16. * (i - 1) as f32)).unwrap();
            engine.render_frame_for(i * 1_000_000, i * 1_000_000 + 8_000_000).unwrap();
            predicted += engine.backend.preview.iter().filter(|dab| dab.is_second_tip()).count();
        }
        input.push(event(12, PenPhase::Up, 192.)).unwrap();
        for frame in 13..30u64 {
            engine.render_frame_at(frame * 8_000_000).unwrap();
        }
        let persistent = &engine.backend.persistent;
        let hits = persistent.iter().filter(|dab| dab.is_second_tip()).count();
        assert!(hits >= 30, "a hit every 5 px over 160 px, got {hits}");
        assert!(predicted > 0, "predicted strokes show their second tip too");
        let mut distances: Vec<_> = persistent.iter().filter(|dab| dab.is_second_tip()).map(|dab| dab.contact[2]).collect();
        let committed = distances.len();
        distances.dedup();
        assert_eq!(distances.len(), committed, "each hit is committed once");
    }

    #[test]
    fn a_tapered_second_tip_stroke_counts_and_replays_its_hits_apart_from_its_first_tip() {
        let (mut input, mut engine) = engine("counted second tip", 256, 128);
        let brush = BrushSnapshot {
            diameter: 20.,
            taper: layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [60., 60.], ..Default::default() },
            second_brush: Some(second_brush_test(layer_core::SecondBrushJoin::Multiply, 1., 0.5, 0.25, 1)),
            ..Default::default()
        };
        engine.set_brush(brush.clone()).unwrap();
        engine.render_frame().unwrap();
        input.push(event(1, PenPhase::Down, 32.)).unwrap();
        engine.render_frame_at(1_000_000_000).unwrap();
        for (sequence, x) in [(10, 48.), (20, 64.), (30, 80.), (40, 96.)] {
            input.push(event(sequence, PenPhase::Move, x)).unwrap();
            engine.render_frame_at(sequence * 1_000_000_000).unwrap();
        }
        let count = |dabs: &[Dab]| (dabs.iter().filter(|dab| !dab.is_second_tip()).count() as u64, dabs.iter().filter(|dab| dab.is_second_tip()).count() as u64);
        let drawn = count(&engine.backend().persistent);
        assert!(drawn.1 > drawn.0, "hits outpace the held first tip: {drawn:?}");
        let admitted = engine.admitted_samples.last().map(|(dabs, hits, _)| (*dabs, *hits));
        assert_eq!(admitted, Some(drawn), "a refusal keeps the first-tip and second-tip prefixes apart");
        let stroke = layer_core::Stroke {
            id: StrokeId(77),
            target: engine.active_stroke.as_ref().unwrap().target,
            tool: StrokeTool::Brush,
            brush,
            points: (0..8).map(|i| crate::test_support::point(32. + 16. * i as f32, 64., 1., i * 8_000)).collect(),
            pen_up: true,
            taper_cuts: std::sync::Arc::from([]),
            rests: std::sync::Arc::from([]),
            bounds: layer_core::Rect::EMPTY,
            alpha_locked: false,
            barrel_twist: false,
            selection: None,
            retouch: None,
            blend_space: Default::default(),
            paper: None,
            ordered_context: None,
            symmetry: None,
        };
        let replay = |limit| {
            let mut generator = DabGenerator::new(engine.document().composition().color.space);
            generator.reset_for_replay(&stroke);
            let (mut dabs, mut batches) = (Vec::new(), Vec::new());
            replay_tapered(&stroke, &mut generator, &DabStyle::for_brush(&stroke.brush, stroke.tool), limit, &mut dabs, &mut batches);
            count(&dabs)
        };
        let whole = replay(None);
        let limit = (whole.0 / 2, whole.1 / 2 + 1);
        assert_eq!(replay(Some((limit.0 as u32, limit.1 as u32))), limit, "replay keeps each accepted prefix whole");
    }

    #[test]
    fn a_second_tip_with_automatic_taper_comes_to_a_point_only_without_a_pen() {
        let hits = |tool: ToolKind, mode: layer_core::TaperMode| {
            let (mut input, mut engine) = engine("automatic second taper", 256, 128);
            let mut second = second_brush_test(layer_core::SecondBrushJoin::Normal, 1., 1., 0.25, 1);
            second.brush.taper.mode = mode;
            second.brush.mappings = std::sync::Arc::from([layer_core::BrushMapping {
                sensor: layer_core::BrushSensor::Pressure, target: layer_core::BrushTarget::Diameter, combine: layer_core::BrushCombine::Multiply,
                input_min: 0., input_max: 1., output_scale: 0.8, output_bias: 0.2, curve: layer_core::BrushCurve::LINEAR, rule: None,
            }]);
            engine.set_brush(BrushSnapshot { diameter: 20., second_brush: Some(second), ..Default::default() }).unwrap();
            let mut draw = |sequence: u64, phase, x| {
                input.push(PenEvent { tool, ..event(sequence, phase, x) }).unwrap();
                engine.render_frame_at(sequence * 8_000_000).unwrap();
                engine.backend().persistent.iter().filter(|dab| dab.is_second_tip()).copied().collect::<Vec<_>>()
            };
            draw(1, PenPhase::Down, 32.);
            for i in 1..11u64 { draw(10 * i, PenPhase::Move, 32. + 16. * i as f32); }
            let while_drawing = draw(110, PenPhase::Move, 208.);
            draw(120, PenPhase::Up, 224.);
            (while_drawing, draw(200, PenPhase::Hover, 224.))
        };
        use layer_core::TaperMode::{Auto, Off};
        let plain = hits(ToolKind::Pen, Off);
        assert!(plain.0.len() > 20, "the hits land while the pen moves, got {}", plain.0.len());
        assert_eq!(hits(ToolKind::Pen, Auto), plain);
        assert_ne!(hits(ToolKind::Mouse, Auto).1, hits(ToolKind::Mouse, Off).1);
    }

    #[test]
    fn an_untapered_second_tip_replay_stops_at_both_accepted_counts() {
        let (_input, mut engine) = engine("capped replay", 256, 128);
        let stroke = layer_core::Stroke {
            id: StrokeId(78),
            target: engine.document().drawing_target().unwrap(),
            tool: StrokeTool::Brush,
            brush: BrushSnapshot {
                diameter: 20.,
                second_brush: Some(second_brush_test(layer_core::SecondBrushJoin::Multiply, 1., 0.5, 0.25, 1)),
                ..Default::default()
            },
            points: (0..8).map(|i| crate::test_support::point(32. + 16. * i as f32, 64., 1., i * 8_000)).collect(),
            pen_up: false,
            taper_cuts: std::sync::Arc::from([]),
            rests: std::sync::Arc::from([(1, 100_000)]),
            bounds: layer_core::Rect::EMPTY,
            alpha_locked: false,
            barrel_twist: false,
            selection: None,
            retouch: None,
            blend_space: Default::default(),
            paper: None,
            ordered_context: None,
            symmetry: None,
        };
        let mut replay = |limit| {
            (engine.completed_stroke, engine.completed_dab_limit, engine.rebuild_completed) = (Some(CompletedStroke::Owned(stroke.clone())), limit, true);
            engine.build_full_scene();
            let count = |second: bool| engine.dabs.iter().filter(|dab| dab.is_second_tip() == second).count() as u32;
            let replayed = (count(false), count(true));
            let damage = engine.batches.iter().fold(Rect::EMPTY, |damage, batch| damage.union(batch.damage));
            let style = DabStyle::for_brush(&stroke.brush, stroke.tool);
            (replayed, damage, style.damage(&engine.dabs))
        };
        let (whole, ..) = replay(None);
        let limit = (whole.0 / 2, whole.1 / 2 + 1);
        let (capped, damage, inked) = replay(Some(limit));
        assert_eq!(capped, limit, "replay keeps each accepted prefix and nothing past it");
        assert_eq!(damage, inked, "replay damage covers only the kept dabs");
    }

    #[test]
    fn liquify_zero_dab_preview_continues_only_after_persistent_work_starts() {
        let (mut input, mut engine) = engine("liquify zero dab preview", 256, 128);
        engine.set_brush(default_brush(DefaultBrushPreset::LiquifyPush)).unwrap();
        input.push(event(1, PenPhase::Down, 32.)).unwrap();
        engine.render_frame_at(10_000_000).unwrap();
        assert!(engine.active_stroke.is_some());

        engine.dabs.clear();
        engine.pending_chunk_dabs.clear();
        engine.batches.clear();
        engine.active_stroke.as_mut().unwrap().persistent_started = false;
        engine.push_active_preview(0);
        assert!(engine.batches.is_empty());

        engine.active_stroke.as_mut().unwrap().persistent_started = true;
        engine.push_active_preview(0);
        assert_eq!(engine.batches.len(), 1);
        assert_eq!(engine.batches[0].kind, DabBatchKind::Preview);
        assert_eq!(engine.batches[0].dab_count, 0);
        assert!(!engine.batches[0].stroke_start);
        assert!(!engine.batches[0].stroke_end);

        engine.batches.clear();
        engine.active_stroke.take();
        engine.build_predicted_preview(None, None, false);
        assert!(engine.batches.is_empty());
    }

    #[test]
    fn a_liquify_preview_shows_its_real_input_without_an_extrapolated_tip() {
        let (mut input, mut engine) = engine("liquify without tip", 1024, 128);
        engine.set_instant_feedback(InstantFeedbackConfig { use_platform_prediction: false, prediction_horizon_micros: 64_000, ..Default::default() }).unwrap();
        engine.set_brush(default_brush(DefaultBrushPreset::LiquifyPush)).unwrap();
        let mut last = event(1, PenPhase::Down, 100.);
        for index in 0..41 {
            last = PenEvent {
                timestamp_ns: 1_000_000_000 + index * 10_000_000,
                surface_position: Point { x: 100. + index as f32 * 4., y: 64. },
                phase: if index == 0 { PenPhase::Down } else { PenPhase::Move },
                sequence: index + 1,
                ..last
            };
            input.push(last).unwrap();
            engine.render_frame_for(last.timestamp_ns, last.timestamp_ns + 8_000_000).unwrap();
        }
        assert_eq!((engine.metrics().engine_prediction_frames, engine.metrics().platform_prediction_frames), (0, 0));
        assert!(engine.backend().preview.iter().all(|dab| dab.center.x <= last.surface_position.x + 0.5), "the preview reaches no further than the pen");
        assert!(!engine.backend().preview.is_empty(), "the preview still shows the stroke's uncommitted input");
    }

    #[derive(Debug)]
    struct PreviewField;
    impl layer_core::liquify::Field for PreviewField {
    fn content_version(&self)->layer_core::raster::ContentVersion {layer_core::raster::ContentVersion::derive(0,&[])}
        fn as_any(&self) -> &dyn std::any::Any { self }
        fn resources(&self, _: &mut dyn FnMut(u64, usize)) {}
        fn tiles(&self) -> Vec<[u32; 2]> { vec![[0, 0]] }
    }

    #[test]
    fn liquify_amount_preview_rejects_other_raster_work() {
        let (mut input, mut engine) = engine("liquify amount busy", 256, 128);
        let target = engine.document().working.target.unwrap();
        let SourceTarget::Paint(handle) = target else { panic!() };
        let source = engine.document().scene().paint(handle).unwrap().clone();
        let mut original = source.clone();
        original.raster = original.raster.without_liquify();
        source.raster.set_liquify(Arc::new(layer_core::liquify::State::new(
            Arc::new(original), Arc::new(PreviewField), &source, false)));
        let member = engine.liquify_contexts().into_iter().next().unwrap();
        let expected = source.raster.clone();
        let slice = [LiquifyTarget { target: member.target, context: &member.context, alpha_locked: member.alpha_locked, expected: &expected }];
        engine.preview_liquify(&slice, 0.5).unwrap();
        engine.clear_liquify_preview();

        let allowed = engine.liquify_stroke_targets(StrokeTool::Brush).unwrap();
        let stroke_id = engine.editor.allocate_stroke_id();
        let other = engine.liquify_batch(stroke_id, &allowed, &slice[0], 0.5, DabBatchKind::Persistent).unwrap();
        engine.batches.push(other);
        assert!(engine.preview_liquify(&slice, 0.4).is_err());
        assert!(engine.liquify_preview.is_empty());
        engine.batches.clear();

        engine.pending_frame = Some(PreparedFrame { reset: false, time: 0., steps: None, held: false, shared_dabs: None, live_work: 0, ink: None });
        assert!(engine.preview_liquify(&slice, 0.4).is_err());
        assert!(engine.liquify_preview.is_empty());
        engine.pending_frame = None;

        engine.set_brush(default_brush(DefaultBrushPreset::LiquifyPush)).unwrap();
        input.push(event(1, PenPhase::Down, 32.)).unwrap();
        engine.render_frame_at(10_000_000).unwrap();
        assert!(engine.active_stroke.is_some());
        assert!(engine.preview_liquify(&slice, 0.4).is_err());
        assert!(engine.liquify_preview.is_empty());
    }

    #[test]
    fn liquify_momentum_is_one_stroke_and_matches_replay_at_every_frame_rate() {
        for preset in [DefaultBrushPreset::LiquifyPush, DefaultBrushPreset::LiquifyTwirl,
            DefaultBrushPreset::LiquifyCrystals, DefaultBrushPreset::LiquifyEdge] {
            let mut expected = None;
            for (interval, interrupt) in [(8_333_333, false), (33_333_333, false), (16_666_667, true)] {
                let (mut input, mut engine) = engine("momentum", 256, 128);
                let mut brush = default_brush(preset);
                brush.diameter = 64.; brush.deform.momentum = 0.5;
                engine.set_brush(brush).unwrap();
                engine.settings.instant_feedback.enabled = false;
                for (sequence, phase, x) in [(1, PenPhase::Down, 32.), (21, PenPhase::Move, 64.),
                    (41, PenPhase::Move, 96.), (42, PenPhase::Up, 96.)] {
                    input.push(event(sequence, phase, x)).unwrap();
                }
                engine.render_frame_at(42_000_000).unwrap();
                assert!(engine.active_stroke.as_ref().unwrap().momentum.is_some(), "{preset:?}");
                assert_eq!(engine.metrics.committed_strokes, 0);
                if interrupt { engine.complete_liquify_momentum(); }
                let mut now = 42_000_000;
                while engine.has_active_stroke() {
                    now += interval;
                    assert!(now < 1_000_000_000);
                    engine.render_frame_at(now).unwrap();
                }
                assert_eq!(engine.metrics.committed_strokes, 1);
                assert_eq!(engine.commit_log().iter().map(|commit| (commit.ordinal, commit.input_events)).collect::<Vec<_>>(), [(1, 4)], "{preset:?}");
                let mut replay = Vec::new();
                DabGenerator::generate(engine.completed_stroke.as_ref().unwrap(),
                    engine.document().composition().color.space, &mut replay);
                assert_eq!(engine.backend().persistent, replay, "{preset:?}, {interval}");
                if let Some(previous) = &expected { assert_eq!(&replay, previous, "{preset:?}"); }
                expected = Some(replay);
                assert!(engine.undo().unwrap());
                assert!(!engine.can_undo());
            }
        }
    }

    #[test]
    fn liquify_momentum_cancellation_and_late_sensor_updates_keep_the_tail() {
        for cancel in [false, true] {
            let (mut input, mut engine) = engine("momentum correction", 256, 128);
            let mut brush = default_brush(DefaultBrushPreset::LiquifyPush);
            brush.diameter = 64.; brush.deform.momentum = 1.;
            engine.set_brush(brush).unwrap();
            engine.settings.instant_feedback.enabled = false;
            input.push(event(1, PenPhase::Down, 32.)).unwrap();
            let mut sample = event(21, PenPhase::Move, 96.);
            sample.flags = SampleFlags::ESTIMATED;
            input.push(sample).unwrap();
            input.push(event(22, PenPhase::Up, 96.)).unwrap();
            engine.render_frame_at(22_000_000).unwrap();
            engine.render_frame_at(122_000_000).unwrap();
            if cancel {
                input.push(event(123, PenPhase::Cancel, 96.)).unwrap();
                engine.render_frame().unwrap();
                engine.render_frame().unwrap();
                assert!(!engine.has_active_stroke());
                assert_eq!(engine.metrics.committed_strokes, 1);
            } else {
                assert!(engine.active_stroke.as_ref().unwrap().momentum.is_some() && no_tokens(&engine), "the installed tail seals its tokens");
                let lifted = engine.builder.real_points().to_vec();
                sample.flags = SampleFlags::CORRECTION;
                sample.pressure = 0.4;
                sample.surface_position.x = 60.;
                input.push(sample).unwrap();
                engine.backend_mut().saw_reset = false;
                engine.render_frame_at(140_000_000).unwrap();
                assert_eq!(engine.builder.real_points(), lifted, "neither pressure nor position changes the momentum source");
                let mut closed = engine.completed_stroke.clone();
                engine.render_frame().unwrap();
                closed = engine.completed_stroke.clone().or(closed);
                let stroke = closed.unwrap();
                assert_eq!(stroke.points[..], lifted[..]);
                assert!(!engine.backend().saw_reset);
                let mut replay = Vec::new();
                DabGenerator::generate(&stroke, engine.document().composition().color.space, &mut replay);
                assert_eq!(engine.backend().persistent, replay);
            }
        }
    }

    #[test]
    fn capture_uses_successful_renderer_phases_and_seeds_replacement() {
        use layer_core::authored::{EffectApplication, EvaluationContext, PortableId};
        let mut document = Document::new(PortableId::random(), 64, 64, layer_core::DocumentNames {paint:"Ink".into(),paper:"Paper".into()});
        let program = layer_core::bundled_effect_catalog().get("gaussian_blur").unwrap().program();
        let values = layer_core::EffectInstance::new(program.clone()).values;

        let effect = document.artwork.effects.insert(PortableId::random(), EffectApplication::new(program, values, document.composition().size)).unwrap();
        let saved = EvaluationContext {elapsed:3.,phases:vec![(effect,7.)].into()};
        document.artwork.outputs.get_mut(document.artwork.default_output).unwrap().context = saved.clone();
        let (_, mut canvas) = engine_with(RecordingRenderer::default(), document, view(64,64), TRANSFORM);
        assert_eq!(canvas.backend().evaluation_context(), saved);
        canvas.backend_mut().phases = vec![(effect,-2.)];
        canvas.render_frame_at(1_000_000_000).unwrap();
        let captured = canvas.capture_artwork(9).unwrap();
        assert_eq!(captured.output().context.phases.as_slice(), &[(effect,-2.)]);
        assert_eq!(captured.checkpoint.session_generation,9);
        assert_eq!(captured.checkpoint.owner,canvas.document().owner);
        assert_eq!(captured.artwork.paint,canvas.document().artwork.paint);
        assert_eq!(canvas.document().output().context,saved);
        canvas.backend_mut().fail_submit = true;
        assert!(canvas.render_frame_at(2_000_000_000).is_err());
        assert_eq!(canvas.capture_artwork(9).unwrap().output().context,captured.output().context);
        canvas.replace_backend(RecordingRenderer::default()).unwrap();
        assert_eq!(canvas.backend().evaluation_context(),captured.output().context);
        assert_eq!(canvas.scene_snapshot().context,captured.output().context);
    }

    #[test]
    fn restored_editor_keeps_redo_and_checkpoint_without_rendering() {
        let (_, source) = engine("Session history", 64, 64);
        let mut editor = Editor::new(source.document().clone());
        let mut occurrence = active_occurrence(editor.document()).clone();
        occurrence.opacity = 0.25;
        editor.perform(replace_occurrence(editor.document(), occurrence)).unwrap();
        let changed = editor.checkpoint();
        editor.undo().unwrap();
        let (_, mut restored) = engine_with(RecordingRenderer::default(), editor.document().clone(), view(64,64), TRANSFORM);
        restored.restore_editor(editor).unwrap();
        assert_eq!(restored.checkpoint(), 0);
        assert!(restored.can_redo());
        assert_eq!(restored.metrics().frames, 0);
        restored.redo().unwrap();
        assert_eq!(restored.checkpoint(), changed);
        assert_eq!(active_occurrence(restored.document()).opacity, 0.25);
        restored.render_frame().unwrap();
        restored.undo().unwrap();
        assert_eq!(restored.checkpoint(), 0);
        assert_eq!(active_occurrence(restored.document()).opacity, 1.);
    }

    #[test]
    fn another_down_keeps_the_owned_stroke_and_captured_settings() {
        let (mut input,mut canvas)=engine("Owned input",64,64);
        let down=event(1,PenPhase::Down,8.);
        canvas.capture_queued_contact(down);input.push(down).unwrap();canvas.render_frame().unwrap();
        let id=canvas.active_stroke.as_ref().unwrap().id;
        let points=canvas.builder.real_points().len();
        let captured=canvas.contact_settings.as_ref().unwrap().brush.clone();
        let mut brush=canvas.configured_brush().clone();brush.flow=0.5;canvas.set_brush(brush).unwrap();
        let duplicate=event(2,PenPhase::Down,40.);
        canvas.capture_queued_contact(duplicate);input.push(duplicate).unwrap();canvas.render_frame().unwrap();
        assert_eq!(canvas.active_stroke.as_ref().unwrap().id,id);
        assert_eq!(canvas.builder.real_points().len(),points);
        assert!(canvas.queued_contacts.is_empty());
        assert_eq!(canvas.contact_settings.as_ref().unwrap().brush,captured);
        for (sequence,phase) in [(3,PenPhase::Move),(4,PenPhase::Up)] {
            input.push(event(sequence,phase,48.)).unwrap();canvas.render_frame().unwrap();
        }
        assert_eq!(canvas.metrics().committed_strokes,1);
        canvas.undo().unwrap();assert!(!canvas.can_undo());
    }

    #[test]
    fn exhausting_contact_input_commits_its_prefix_and_keeps_rendering() {
        for remaining in [0,1] {
            let (mut input,mut canvas)=engine("Input budget",64,64);
            for (sequence,phase) in [(1,PenPhase::Down),(2,PenPhase::Up)] {
                input.push(event(sequence,phase,16.)).unwrap();canvas.render_frame().unwrap();
            }
            let document=canvas.document().clone();let checkpoint=canvas.checkpoint();
            input.push(event(3,PenPhase::Down,24.)).unwrap();canvas.render_frame().unwrap();
            for sequence in 4..(MAX_CONTACT_POINTS-remaining+3) {
                canvas.builder.push(event(sequence as u64,PenPhase::Move,24.),TRANSFORM,PressureCurve::default(),None);
            }
            if remaining!=0 {
                for sequence in [200_000,200_001] {input.push(event(sequence,PenPhase::Move,24.)).unwrap();}
            }
            canvas.render_frame().expect("a contact limit cannot stop the canvas");
            input.push(event(200_002,PenPhase::Up,24.)).unwrap();canvas.render_frame().unwrap();
            assert!(!canvas.has_active_stroke());
            assert_eq!(canvas.metrics().input_budget_completions,1);
            assert_ne!(canvas.checkpoint(),checkpoint);
            assert_ne!(canvas.document().artwork,document.artwork);
            assert_eq!(canvas.document().working,document.working);
            for (sequence,phase) in [(200_003,PenPhase::Down),(200_004,PenPhase::Up)] {
                input.push(event(sequence,phase,32.)).unwrap();canvas.render_frame().unwrap();
            }
            assert_eq!(canvas.metrics().committed_strokes,3);
            canvas.undo().unwrap();canvas.undo().unwrap();assert_eq!(canvas.checkpoint(),checkpoint);
            canvas.redo().unwrap();assert!(canvas.capture_artwork(0).is_ok());
        }
    }

    #[test]
    fn restoring_an_editor_rejects_another_document_or_queued_input() {
        let (mut input, mut canvas) = engine("Session restore fence", 64, 64);
        let document = canvas.document().clone();
        let (_, different) = engine("Other session", 64, 64);
        assert!(canvas.restore_editor(Editor::new(different.document().clone())).is_err());
        assert_eq!(canvas.document(), &document);
        input.push(event(1, PenPhase::Down, 16.)).unwrap();
        assert!(canvas.restore_editor(Editor::new(document.clone())).is_err());
        assert_eq!(canvas.document(), &document);
        assert!(canvas.has_pending_input());
    }

    #[test]
    fn a_stroke_held_by_refused_memory_keeps_its_input_queued_and_waits_for_the_renderer() {
        let (mut input, mut canvas) = engine("Held stroke",64,64);
        canvas.render_frame_at(1_000_000_000).unwrap();
        input.push(event(1, PenPhase::Down, 16.)).unwrap();
        canvas.backend_mut().restore_blocked = true;
        canvas.render_frame_at(2_000_000_000).unwrap();
        assert!(canvas.has_active_stroke() && !canvas.has_pending_input());
        assert_eq!(canvas.frame_demand(), layer_render::FrameDemand::Wait, "a stroke waiting only on memory sleeps until the renderer wakes it");
        for (sequence, phase, x) in [(2, PenPhase::Move, 20.), (3, PenPhase::Move, 28.), (4, PenPhase::Up, 36.)] { input.push(event(sequence, phase, x)).unwrap(); }
        canvas.render_frame_at(3_000_000_000).unwrap();
        assert_eq!(canvas.metrics().input_events, 1, "input that arrives while the stroke waits stays queued in order");
        assert!(canvas.has_active_stroke() && canvas.has_pending_input(), "the waiting stroke is never cancelled");
        assert_eq!(canvas.frame_demand(), layer_render::FrameDemand::Wait, "queued input cannot advance the held frame, so it waits with the stroke");
        assert!(!canvas.can_park(), "a drawing whose stroke waits on memory keeps its renderer and is never parked");
        canvas.backend_mut().restore_blocked = false;
        for frame in 4..16 { canvas.render_frame_at(frame * 1_000_000_000).unwrap(); }
        assert_eq!(canvas.metrics().input_events, 4, "the queued input is consumed once memory returns");
        assert!(!canvas.has_active_stroke() && !canvas.has_pending_input());
        assert_eq!(canvas.metrics().committed_strokes, 1, "the stroke finishes with all of its input");
    }

    #[test]
    fn a_frame_the_renderer_holds_waits_on_the_renderer_and_a_forced_draw_does_not_submit_it() {
        let (mut input, mut canvas) = engine("Held frame", 64, 64);
        canvas.render_frame_at(1_000_000_000).unwrap();
        canvas.backend_mut().held = true;
        input.push(event(1, PenPhase::Down, 16.)).unwrap();
        input.push(event(2, PenPhase::Up, 24.)).unwrap();
        canvas.render_frame().unwrap();
        assert!(canvas.pending_frame.is_some(), "the renderer holds the stroke's frame");
        assert_eq!(canvas.frame_demand(), layer_render::FrameDemand::Wait, "a held frame asks for frames only when the renderer does");
        for _ in 0..3 { canvas.render_frame().unwrap(); }
        assert_eq!((canvas.backend().persistent_dabs, canvas.metrics().committed_strokes), (0, 1), "a forced draw does not submit the held frame");
        canvas.backend_mut().held = false;
        canvas.render_frame().unwrap();
        assert!(canvas.pending_frame.is_none() && canvas.backend().persistent_dabs > 0, "the frame submits on the renderer's turn");
    }

    #[test]
    fn a_cancel_queued_behind_samples_of_a_held_frame_takes_its_turn_and_ends_the_stroke() {
        let (mut input, mut canvas) = engine("Held cancel", 64, 64);
        canvas.render_frame_at(1_000_000_000).unwrap();
        canvas.backend_mut().held = true;
        input.push(event(1, PenPhase::Down, 16.)).unwrap();
        input.push(event(2, PenPhase::Move, 24.)).unwrap();
        canvas.render_frame_at(2_000_000_000).unwrap();
        assert!(canvas.pending_frame.is_some() && canvas.has_active_stroke(), "the renderer holds the stroke's frame");
        input.push(event(3, PenPhase::Move, 32.)).unwrap();
        input.push(event(4, PenPhase::Cancel, 32.)).unwrap();
        assert_ne!(canvas.frame_demand(), layer_render::FrameDemand::Wait, "a cancel queued behind other samples asks for its turn while the renderer holds the frame");
        canvas.render_frame_at(3_000_000_000).unwrap();
        assert!(!canvas.has_active_stroke(), "the cancel ends the stroke while the renderer still holds its frame");
        canvas.backend_mut().held = false;
        for frame in 4..8 { canvas.render_frame_at(frame * 1_000_000_000).unwrap(); }
        assert!(!canvas.has_pending_input() && !canvas.has_pending_document_edits() && canvas.metrics().committed_strokes == 0, "the cancelled stroke commits nothing");
    }

    #[test]
    fn a_stroke_refused_after_it_drew_commits_exactly_what_it_drew_once_with_one_notice() {
        for (lifted, preset) in [false, true].into_iter().flat_map(|lifted| [DefaultBrushPreset::GPen, DefaultBrushPreset::OpaqueGouache].map(|preset| (lifted, preset))) {
            let (mut input, mut canvas) = engine("Refused drawn stroke", 128, 128);
            canvas.set_brush(BrushSnapshot { diameter: 6., ..default_brush(preset) }).unwrap();
            canvas.render_frame().unwrap();
            let checkpoint = canvas.checkpoint();
            input.push(event(1, PenPhase::Down, 20.)).unwrap();
            input.push(event(2, PenPhase::Move, 30.)).unwrap();
            input.push(event(12, PenPhase::Move, 40.)).unwrap();
            canvas.render_frame_at(1_000_000_000).unwrap();
            let (drawn, stroke) = (canvas.backend().persistent_dabs, canvas.backend().persistent_batches[0].0);
            assert!(drawn > 0 && canvas.has_active_stroke(), "lifted {lifted}: the contact's first dabs are drawn");
            input.push(event(13, PenPhase::Move, 60.)).unwrap();
            if lifted { input.push(event(14, PenPhase::Up, 90.)).unwrap(); }
            canvas.backend_mut().refuse_memory = true;
            canvas.render_frame_at(2_000_000_000).unwrap();
            canvas.backend_mut().refuse_memory = false;
            assert!(!canvas.has_active_stroke(), "lifted {lifted}: the refused stroke ends where it was drawn");
            if !lifted { for (sequence, phase, x) in [(14, PenPhase::Move, 80.), (15, PenPhase::Up, 90.)] { input.push(event(sequence, phase, x)).unwrap(); } }
            for frame in 3..8 { canvas.render_frame_at(frame * 1_000_000_000).unwrap(); }
            assert!(!canvas.has_pending_input() && !canvas.has_pending_document_edits() && !canvas.has_active_stroke(), "lifted {lifted}: the rest of the contact is consumed");
            assert_eq!(canvas.backend().persistent_dabs, drawn, "lifted {lifted}: the close adds no dabs");
            assert_eq!(canvas.backend().persistent_batches.last().copied(), Some((stroke, false, true, 0)), "lifted {lifted}: the stroke ends at its last drawn dab");
            assert!(active_paint(canvas.document()).raster.try_data().is_some_and(|data| data.is_ok()), "lifted {lifted}: what was drawn is published");
            assert_eq!(canvas.metrics().stroke_memory_refusals, 1, "lifted {lifted}: the painter is told once");
            assert!(canvas.undo().unwrap() && canvas.checkpoint() == checkpoint && !canvas.undo().unwrap(), "lifted {lifted}: history gains exactly one entry");
        }
    }

    #[test]
    fn a_closing_stroke_end_and_the_next_contact_are_never_admitted_in_one_frame() {
        let (mut input, mut canvas) = engine("Split stroke end", 128, 128);
        canvas.render_frame().unwrap();
        let checkpoint = canvas.checkpoint();
        input.push(event(1, PenPhase::Down, 20.)).unwrap();
        input.push(event(2, PenPhase::Move, 30.)).unwrap();
        input.push(event(12, PenPhase::Move, 40.)).unwrap();
        canvas.render_frame_at(1_000_000_000).unwrap();
        input.push(event(13, PenPhase::Move, 60.)).unwrap();
        input.push(event(14, PenPhase::Up, 90.)).unwrap();
        canvas.backend_mut().refuse_memory = true;
        canvas.render_frame_at(2_000_000_000).unwrap();
        canvas.backend_mut().refuse_memory = false;
        let drawn = canvas.backend().persistent_dabs;
        for (sequence, phase, x) in [(15, PenPhase::Down, 30.), (16, PenPhase::Move, 50.), (17, PenPhase::Up, 70.)] { input.push(event(sequence, phase, x)).unwrap(); }
        for frame in 3..10 { canvas.render_frame_at(frame * 1_000_000_000).unwrap(); }
        assert!(!canvas.backend().mixed_stroke_end, "the closing stroke end is admitted without the next contact's dabs");
        assert!(canvas.backend().persistent_dabs > drawn && !canvas.has_pending_document_edits(), "the next contact draws in full");
        assert_eq!(canvas.metrics().committed_strokes, 2);
        assert!(canvas.undo().unwrap() && canvas.undo().unwrap() && canvas.checkpoint() == checkpoint, "both strokes are in history");
    }

    #[test]
    fn a_stroke_refused_memory_is_cancelled_and_its_queued_input_is_consumed_in_order() {
        for lifted in [false, true] {
            let (mut input, mut canvas) = engine("Refused stroke", 128, 128);
            input.push(event(1, PenPhase::Down, 20.)).unwrap();
            input.push(event(2, PenPhase::Up, 80.)).unwrap();
            canvas.render_frame().unwrap();
            canvas.poll_completed_stroke();
            let document = canvas.document().clone();
            let checkpoint = canvas.checkpoint();
            let queued = |input: &mut InputProducer<PenEvent>, lifted: bool| {
                if !lifted { input.push(event(4, PenPhase::Move, 60.)).unwrap(); }
                input.push(event(5, PenPhase::Up, 90.)).unwrap();
                for (sequence, phase) in [(6, PenPhase::Down), (7, PenPhase::Move), (8, PenPhase::Up)] { input.push(event(sequence, phase, 40.)).unwrap(); }
            };
            input.push(event(3, PenPhase::Down, 30.)).unwrap();
            if lifted { queued(&mut input, lifted); }
            canvas.backend_mut().refuse_memory = true;
            let retired = canvas.backend().retired_sources;
            if lifted { canvas.render_frame().unwrap(); } else { canvas.render_frame_at(2_000_000_000).unwrap(); }
            assert_eq!(canvas.metrics().committed_strokes, if lifted { 2 } else { 1 }, "the frame is refused {}", if lifted { "as the contact commits" } else { "during the contact" });
            assert!(!canvas.has_active_stroke() && canvas.pending_frame.is_none() && canvas.batches.is_empty() && canvas.dabs.is_empty(),
                "the refused contact leaves no frame and no paint behind");
            if !lifted { queued(&mut input, lifted); }
            assert_eq!(canvas.document().artwork, document.artwork, "the refused stroke leaves the committed pixels in place");
            assert_eq!(canvas.checkpoint(), checkpoint, "the refused stroke leaves history");
            assert_eq!(canvas.backend().retired_sources, retired + 1, "the refused stroke releases its renderer sources");
            canvas.backend_mut().refuse_memory = false;
            for frame in 3..12 { canvas.render_frame_at(frame * 1_000_000_000).unwrap(); }
            assert!(!canvas.has_pending_input() && !canvas.has_pending_document_edits() && !canvas.has_active_stroke(),
                "the input queued behind the refused frame is consumed");
            assert_eq!(canvas.metrics().input_events, if lifted { 7 } else { 8 }, "every queued sample is delivered in order");
            assert_eq!(canvas.metrics().committed_strokes, if lifted { 3 } else { 2 }, "the contact after the refused one commits");
            assert!(canvas.undo().unwrap());
            assert_eq!(canvas.document().artwork, document.artwork, "undoing the next stroke returns to the pixels from before the refused one");
            assert_eq!(canvas.checkpoint(), checkpoint);
            assert!(canvas.redo().unwrap() && canvas.undo().unwrap() && canvas.undo().unwrap() && !canvas.undo().unwrap());
        }
    }

    #[test]
    fn a_refused_contact_fails_only_its_own_roots_and_an_earlier_capture_in_flight_lands() {
        let (mut input, mut canvas) = engine("Refused beside a capture", 128, 128);
        canvas.set_brush(default_brush(DefaultBrushPreset::GPen)).unwrap();
        canvas.render_frame().unwrap();
        let checkpoint = canvas.checkpoint();
        canvas.backend_mut().hold_captures = true;
        input.push(event(1, PenPhase::Down, 20.)).unwrap();
        input.push(event(2, PenPhase::Up, 80.)).unwrap();
        canvas.render_frame().unwrap();
        let landing = active_paint(canvas.document()).raster.clone();
        assert!(landing.try_data().is_none() && canvas.metrics().committed_strokes == 1, "the first stroke's capture is in flight");
        canvas.backend_mut().refuse_memory = true;
        input.push(event(3, PenPhase::Down, 30.)).unwrap();
        canvas.render_frame_at(1_000_000_000).unwrap();
        canvas.backend_mut().refuse_memory = false;
        assert!(!canvas.has_active_stroke() && canvas.metrics().stroke_memory_refusals == 1, "the refused contact is withdrawn once");
        assert!(landing.try_data().is_none(), "the refusal leaves the earlier capture in flight");
        canvas.backend_mut().hold_captures = false;
        for (sequence, phase) in [(4, PenPhase::Move), (5, PenPhase::Up)] { input.push(event(sequence, phase, 60.)).unwrap(); }
        for frame in 2..8 { canvas.render_frame_at(frame * 1_000_000_000).unwrap(); }
        assert!(landing.try_data().is_some_and(|data| data.is_ok()) && !canvas.has_pending_document_edits(), "the earlier capture lands");
        assert!(canvas.undo().unwrap() && canvas.checkpoint() == checkpoint && !canvas.undo().unwrap(), "the earlier stroke stays one history entry");
    }

    #[test]
    fn a_refusal_the_renderer_reports_for_a_settled_stroke_leaves_the_live_contact_drawing() {
        let (mut input, mut canvas) = engine("Refused settled stroke", 128, 128);
        canvas.set_brush(default_brush(DefaultBrushPreset::GPen)).unwrap();
        canvas.render_frame().unwrap();
        let checkpoint = canvas.checkpoint();
        canvas.backend_mut().hold_captures = true;
        input.push(event(1, PenPhase::Down, 20.)).unwrap();
        input.push(event(2, PenPhase::Up, 80.)).unwrap();
        canvas.render_frame().unwrap();
        input.push(event(3, PenPhase::Down, 30.)).unwrap();
        input.push(event(4, PenPhase::Move, 50.)).unwrap();
        canvas.render_frame_at(1_000_000_000).unwrap();
        assert!(canvas.has_active_stroke() && canvas.metrics().committed_strokes == 1, "the first stroke settles while the next contact draws");
        canvas.backend_mut().refuse_queued = true;
        canvas.render_frame_at(2_000_000_000).unwrap();
        assert!(canvas.has_active_stroke(), "a refusal the renderer reports for the settled stroke leaves the live contact drawing");
        canvas.backend_mut().hold_captures = false;
        input.push(event(5, PenPhase::Up, 70.)).unwrap();
        for frame in 3..8 { canvas.render_frame_at(frame * 1_000_000_000).unwrap(); }
        assert!(!canvas.has_pending_input() && !canvas.has_pending_document_edits() && !canvas.has_active_stroke(), "the live contact finishes");
        assert_eq!(canvas.metrics().stroke_memory_refusals, 1, "the painter is told once");
        assert!(canvas.undo().unwrap() && canvas.checkpoint() == checkpoint && !canvas.undo().unwrap(), "the live contact commits and the stroke whose capture failed leaves history");
    }

    #[test]
    fn a_refusal_the_renderer_reports_for_a_queued_frame_cancels_the_contact_painting() {
        let (mut input, mut canvas) = engine("Refused queued frame", 128, 128);
        input.push(event(1, PenPhase::Down, 20.)).unwrap();
        input.push(event(2, PenPhase::Up, 80.)).unwrap();
        canvas.render_frame().unwrap();
        let (document, checkpoint) = (canvas.document().clone(), canvas.checkpoint());
        input.push(event(3, PenPhase::Down, 30.)).unwrap();
        canvas.render_frame_at(1_000_000_000).unwrap();
        assert!(canvas.has_active_stroke() && canvas.pending_frame.is_none(), "the renderer queued the contact's frame");
        for (sequence, phase) in [(4, PenPhase::Move), (5, PenPhase::Up), (6, PenPhase::Down), (7, PenPhase::Up)] { input.push(event(sequence, phase, 60.)).unwrap(); }
        canvas.backend_mut().refuse_queued = true;
        for frame in 2..12 { canvas.render_frame_at(frame * 1_000_000_000).unwrap(); }
        assert!(!canvas.has_pending_input() && !canvas.has_pending_document_edits() && !canvas.has_active_stroke());
        assert_eq!((canvas.metrics().input_events, canvas.metrics().committed_strokes), (7, 2), "the refused contact's samples are consumed and the next contact commits");
        assert!(canvas.undo().unwrap());
        assert_eq!((&canvas.document().artwork, canvas.checkpoint()), (&document.artwork, checkpoint), "the refused contact left no history");
    }

    #[test]
    fn an_amend_refused_memory_returns_to_the_revision_it_replaced() {
        let (mut input, mut canvas) = engine("Refused amend", 128, 128);
        input.push(event(1, PenPhase::Down, 20.)).unwrap();
        input.push(event(2, PenPhase::Up, 80.)).unwrap();
        canvas.render_frame().unwrap();
        let (root, checkpoint) = (active_paint(canvas.document()).raster.clone(), canvas.checkpoint());
        let target = canvas.document().working.target.unwrap();
        canvas.amend_edit(Edit::SetRaster { target, revision: layer_core::raster::RasterRevision::pending() }).unwrap();
        canvas.backend_mut().refuse_memory = true;
        canvas.render_frame().unwrap();
        assert_eq!((&active_paint(canvas.document()).raster, canvas.checkpoint()), (&root, checkpoint), "the refused amend leaves the committed stroke");
        canvas.backend_mut().refuse_memory = false;
        canvas.render_frame().unwrap();
        assert!(!canvas.has_pending_document_edits());
        assert!(canvas.undo().unwrap() && active_paint(canvas.document()).raster.is_empty() && !canvas.undo().unwrap(), "the stroke is still one Undo step");
    }

    #[test]
    fn contact_preview_and_camera_wait_do_not_replace_the_capture_boundary() {
        let (mut input, mut canvas) = engine("Capture boundary",64,64);
        canvas.render_frame_at(1_000_000_000).unwrap();
        let before = canvas.capture_artwork(3).unwrap();
        input.push(event(1, PenPhase::Down, 16.)).unwrap();
        canvas.backend_mut().restore_blocked = true;
        canvas.render_frame_at(2_000_000_000).unwrap();
        assert!(canvas.has_active_stroke());
        let contact = canvas.capture_artwork(3).unwrap();
        assert_eq!(before.artwork.paint,contact.artwork.paint);
        assert_eq!(before.output().context,contact.output().context);
    }

    #[test]
    fn frame_time_stays_precise_after_untimed_preparation_and_flushes() {
        let (_, mut engine) = engine("Frame timing", 64, 64);
        engine.render_frame_for(0, 0).unwrap();
        let uptime = 30 * 24 * 60 * 60 * 1_000_000_000u64;
        for step in 0..12 {
            engine.render_frame_at(uptime + step * 16_666_667).unwrap();
            let time = engine.backend().time_seconds;
            assert!((time - step as f32 / 60.).abs() < 1e-6, "frame {step}: {time}");
            engine.render_frame().unwrap();
            assert_eq!(engine.backend().time_seconds, time);
            engine.render_frame_for(0, 0).unwrap();
            assert_eq!(engine.backend().time_seconds, time);
        }
    }

    fn engine_with(
        renderer: RecordingRenderer,
        document: Document,
        view: ViewState,
        transform: ViewTransform,
    ) -> (InputProducer<PenEvent>, CanvasEngine<RecordingRenderer>) {
        let (input, consumer) = input_queue(2 * INPUT_BATCH);
        let engine = CanvasEngine::new(renderer, document, consumer, view, transform).unwrap();
        (input, engine)
    }

    const MEMORY_REFUSED: &str = "stroke memory refused";

    #[derive(Default)]
    pub(crate) struct RecordingRenderer {
        color: layer_core::color::DocumentColor,
        prepared_color: Option<layer_core::color::DocumentColor>,
        fail_color_adoption: bool,
        color_adoptions: usize,
        capture_blocked: bool,
        restore_blocked: bool,
        slot_full: bool,
        open_slot_in_next_frame: bool,
        slot_opened: std::cell::Cell<bool>,
        next_frame_calls: std::cell::Cell<usize>,
        publish_root_in_next_frame: Option<layer_core::raster::RasterRevision>,
        unrelated_submission: bool,
        time_seconds: f32,
        phases: Vec<(layer_core::authored::EffectHandle, f32)>,
        fail_submit: bool,
        refuse_memory: bool,
        refuse_queued: bool,
        hold_captures: bool,
        pending_preparation: bool,
        held: bool,
        fail_resize: bool,
        size: [u32; 2],
        persistent_dabs: usize,
        persistent: Vec<Dab>,
        persistent_batches: Vec<(StrokeId, bool, bool, u32)>,
        mixed_stroke_end: bool,
        frame_cells: u64,
        timing_model: Option<(f64, f64)>,
        last_paint_timing: std::cell::Cell<Option<(u64, f64, bool)>>,
        shared_dab_ptrs: Vec<usize>,
        operation_batches: Vec<(SourceTarget, u32, layer_core::Rect, bool)>,
        restored_rasters: Vec<(SourceTarget, u64)>,
        preview: Vec<Dab>,
        styles: Vec<DabStyle>,
        saw_reset: bool,
        transform: Option<layer_render::TransformPreview>,
        visibility: Vec<(layer_core::authored::OccurrenceHandle, bool)>,
        bake_members: Vec<Vec<layer_core::authored::OccurrenceHandle>>,
        retouch: Vec<Option<RetouchPreparation>>,
        retouch_misses: Vec<StrokeId>,
        arriving_misses: Vec<StrokeId>,
        retired_sources: usize,
        drawn: layer_render::DrawnInk,
        operation: StrokeId,
        settling: Option<(layer_render::Refusal, Vec<layer_core::raster::RasterRevision>)>,
        refusals: Vec<layer_render::Refusal>,
        wet: layer_render::WetStatus,
        ended: Vec<(SourceTarget, u64)>,
        live_edit_frame: Option<layer_render::LiveEditFrame>,
        packets: Vec<(Option<layer_render::LiveEditFrame>, bool, usize)>,
        live_edit_outcomes: std::collections::VecDeque<layer_render::LiveEditOutcome>,
        live_edit_outcome_polls: usize,
        defer_live_outcomes: bool,
        live_preview_submits: usize,
        live_preview_frame_pairs: Vec<(StrokeId, u64, usize, bool)>,
        live_settle_frame_costs: Vec<(StrokeId, u64, u64, usize, bool)>,
        cancelled_stamps: Vec<(SourceTarget, StrokeId)>,
        submitted_live_frames: Vec<layer_render::LiveEditFrame>,
        display_rates: Vec<u32>,
        keep_pending_on_poll: bool,
        stamp_display: layer_render::StampDisplay,
        ink: layer_render::InkFrame,
        inks: Vec<layer_render::InkFrame>,
        tip_bounds: Option<layer_render::TipBounds>,
        damages: Vec<[Rect; 2]>,
    }

    impl CanvasRenderer for RecordingRenderer {
        fn wet_status(&mut self) -> layer_render::WetStatus {
            layer_render::WetStatus {
                wet: self.wet.wet.clone(), dropped: std::mem::take(&mut self.wet.dropped), quiet: std::mem::take(&mut self.wet.quiet),
                unowned: std::mem::take(&mut self.wet.unowned), restores: self.wet.restores.as_mut().map(std::mem::take),
            }
        }
        fn end_wash(&mut self, target: SourceTarget, pending: layer_core::raster::RasterIdentity) { self.ended.push((target, pending)); }
        fn set_display_rate(&mut self, hertz: u32) { self.display_rates.push(hertz); }
        fn set_live_edit_frame(&mut self, frame: Option<layer_render::LiveEditFrame>) {
            self.live_edit_frame = frame;
        }
        fn take_live_edit_outcome(&mut self) -> Option<layer_render::LiveEditOutcome> {
            self.live_edit_outcome_polls += 1;
            self.live_edit_outcomes.pop_front()
        }
        fn has_live_edit_outcomes(&self) -> bool {
            !self.live_edit_outcomes.is_empty()
        }
        fn cancel_active_stamp(&mut self, target: SourceTarget, stroke_id: StrokeId) {
            self.cancelled_stamps.push((target, stroke_id));
        }
        type Error = BackendError;
        fn is_memory_refusal(error: &Self::Error) -> bool { error.0 == MEMORY_REFUSED }
        fn evaluation_context(&self) -> layer_core::authored::EvaluationContext {
            layer_core::authored::EvaluationContext { elapsed:self.time_seconds, phases:self.phases.clone().into() }
        }
        fn seed_evaluation_context(&mut self, context: layer_core::authored::EvaluationContext) {
            self.time_seconds = context.elapsed;
            self.phases = context.phases.as_ref().clone();
        }
        fn document_color(&self) -> layer_core::color::DocumentColor {
            self.color
        }
        fn tip_bounds(&self, _: &AssetId) -> Option<layer_render::TipBounds> { self.tip_bounds }
        fn set_shared_dabs(&mut self, dabs: Option<Arc<[Dab]>>) {
            if let Some(d) = dabs {
                self.shared_dab_ptrs.push(d.as_ptr() as usize);
            }
        }
        fn set_ink(&mut self, ink: layer_render::InkFrame) {
            self.ink = ink;
        }
        fn take_paint_timing(&self) -> Option<(u64, f64, bool)> {
            self.last_paint_timing.take()
        }
        fn adopt_prepared_color(&mut self, color: layer_core::color::DocumentColor) -> Result<bool, Self::Error> {
            self.color_adoptions += 1;
            if self.fail_color_adoption { return Err(BackendError("color adoption failed")); }
            if self.prepared_color != Some(color) { return Ok(false); }
            self.color = color;
            self.prepared_color = None;
            Ok(true)
        }
        fn poll_pending(&mut self, _view: ViewState) -> Result<(), Self::Error> {
            if !self.keep_pending_on_poll {
                self.unrelated_submission = false;
            }
            if !std::mem::take(&mut self.refuse_queued) {
                if !self.hold_captures && !self.unrelated_submission
                    && let Some((_, roots)) = self.settling.take()
                {
                    for root in roots {
                        if root.try_data().is_none() {
                            publish_backed(&root, layer_core::raster::RasterPlane::Color, self.color);
                        }
                    }
                }
                return Ok(());
            }
            let refusal = match self.settling.take() {
                Some((refusal, roots)) => { for root in roots { let _ = root.publish(Err("settled capture refused".into())); } refusal },
                None => layer_render::Refusal { stroke: self.operation, drawn: 0, hits: 0 },
            };
            self.refusals.push(refusal);
            Err(BackendError(MEMORY_REFUSED))
        }
        fn take_refused_stroke(&mut self) -> Option<layer_render::Refusal> { (!self.refusals.is_empty()).then(|| self.refusals.remove(0)) }
        fn has_pending_submission(&self) -> bool {
            self.unrelated_submission || self.publish_root_in_next_frame.as_ref().is_some_and(|root| root.try_data().is_none())
        }
        fn set_stamp_display(&mut self, display: layer_render::StampDisplay) {
            self.stamp_display = display;
        }
        fn next_frame(&self) -> layer_render::FrameDemand {
            self.next_frame_calls.set(self.next_frame_calls.get() + 1);
            if self.open_slot_in_next_frame { self.slot_opened.set(true); }
            if let Some(root) = &self.publish_root_in_next_frame
                && root.try_data().is_none()
            {
                publish_backed(root, layer_core::raster::RasterPlane::Color, self.color);
            }
            if self.publish_root_in_next_frame.as_ref().is_some_and(|root| root.try_data().is_none()) {
                layer_render::FrameDemand::Work
            } else {
                layer_render::FrameDemand::Wait
            }
        }
        fn can_submit(&self) -> bool { !(self.slot_full && !self.slot_opened.get()) }
        fn waits_for_frame_slot(&self) -> bool { self.slot_full && !self.slot_opened.get() }
        fn submission_turn(&mut self, packet: FramePacket<'_>, _preview: Option<&layer_render::TransformPreview>) -> SubmissionTurn<Self::Error> {
            if std::mem::take(&mut self.pending_preparation)
                || self.restore_blocked
                || self.held
                || packet.restore_rasters.iter().any(|(_, r)| r.try_data().is_none())
            {
                return SubmissionTurn::Held;
            }
            if self.refuse_memory { return SubmissionTurn::Refused(self.drawn.refusal(packet.operation()), BackendError(MEMORY_REFUSED)); }
            SubmissionTurn::Ready(layer_render::ReadySubmission::new(0, packet))
        }
        fn can_capture_raster(&self) -> bool {
            !self.capture_blocked
        }
        fn prepare_retouch(&mut self, retouch: Option<&RetouchPreparation>) {
            self.retouch.push(retouch.cloned());
        }
        fn take_retouch_miss(&mut self) -> Option<StrokeId> {
            self.retouch_misses.pop().or_else(|| {
                self.retouch_misses.append(&mut self.arriving_misses);
                None
            })
        }
        fn retire_stroke_sources(&mut self) {
            self.retired_sources += 1;
        }
        fn set_transform_preview(
            &mut self,
            preview: Option<&layer_render::TransformPreview>,
        ) -> Result<(), Self::Error> {
            self.transform = preview.cloned();
            Ok(())
        }

        fn resize_surface(&mut self, width: u32, height: u32) -> Result<(), Self::Error> {
            if self.fail_resize {
                return Err(BackendError("replacement resize failed"));
            }
            self.size = [width, height];
            Ok(())
        }

        fn prepare_asset(
            &mut self,
            _asset: &AssetId,
            _image: HostImage<'_>,
        ) -> Result<(), Self::Error> {
            Ok(())
        }

        fn release_asset(&mut self, _asset: &AssetId) {}

        fn submit(&mut self, packet: FramePacket<'_>) -> Result<(), Self::Error> {
            if self.fail_submit { return Err(BackendError("submission failed")); }
            self.inks.push(self.ink);
            let preview_dabs = packet.dab_batches.iter().filter(|b| b.kind == DabBatchKind::Preview).map(|b| b.dab_count as usize).sum();
            self.packets.push((self.live_edit_frame, packet.commit_rasters, preview_dabs));
            self.restored_rasters = packet.restore_rasters.iter().map(|(target, raster)| (*target, raster.identity())).collect();
            self.time_seconds = packet.time_seconds;
            self.bake_members = packet.dab_batches.iter().filter_map(|batch| {
                let DabBatchKind::RasterOperation(index) = batch.kind else { return None; };
                let operation = packet.scene.operations(batch.target)?.get(index as usize)?;
                match &operation.kind {
                    layer_core::RasterOperationKind::Bake { scene, scope:layer_core::SceneScope::Members(members), .. } => {
                        assert!(members.iter().all(|h| scene.view().occurrence(*h).is_some()));
                        Some(members.to_vec())
                    }
                    _ => None,
                }
            }).collect();
            self.operation_batches.extend(packet.dab_batches.iter().filter_map(|batch| {
                let DabBatchKind::RasterOperation(index) = batch.kind else { return None; };
                Some((batch.target, index, batch.damage, packet.commit_rasters))
            }));
            self.visibility = packet.scene.order().iter().map(|h| (*h, packet.scene.occurrence(*h).unwrap().visible)).collect();
            if self.size != [packet.view.width_px, packet.view.height_px] {
                return Err(BackendError("surface size mismatch"));
            }
            if packet.reset_layers
                && packet
                    .dab_batches
                    .iter()
                    .any(|b| b.kind == DabBatchKind::Persistent)
            {
                self.persistent.clear();
            }
            for (revision, plane) in packet.scene.artwork().paint.iter().map(|(_, _, source)| (&source.raster, layer_core::raster::RasterPlane::Color))
                .chain(packet.scene.artwork().coverage.iter().map(|(_, _, source)| (&source.raster, layer_core::raster::RasterPlane::Mask)))
                .chain(packet.stamp_publication.into_iter().map(|(target, revision)| (
                    revision,
                    if target.is_coverage() {
                        layer_core::raster::RasterPlane::Mask
                    } else {
                        layer_core::raster::RasterPlane::Color
                    },
                )))
                .filter(|_| packet.commit_rasters && !self.hold_captures)
            {
                if revision.try_data().is_none() {
                    publish_backed(revision, plane, self.color);
                }
            }
            self.preview.clear();
            self.styles.clear();
            let is_live_preview = self.live_edit_frame.is_some_and(|l| l.mode == layer_render::LiveEditFrameMode::Preview);
            let cells = match self.live_edit_frame {
                Some(live) if matches!(live.mode, layer_render::LiveEditFrameMode::Preview | layer_render::LiveEditFrameMode::Settle) => {
                    live.step_work
                }
                _ => layer_render::paint_work(
                    packet.dab_batches,
                    packet.dabs,
                    |target| packet.scene.target_extent(target),
                ),
            };
            self.frame_cells = cells;
            if cells > 0 && let Some((base_ms, ms_per_cell)) = self.timing_model {
                self.last_paint_timing.set(Some((cells, base_ms + cells as f64 * ms_per_cell, is_live_preview)));
            }
            self.mixed_stroke_end |= packet.dab_batches.iter().any(|end| end.stroke_end
                && packet.dab_batches.iter().any(|batch| batch.stroke_id != end.stroke_id));
            let record_dabs = self.live_edit_frame.and_then(|l| l.sub_range).is_none_or(|r| r.is_first);
            for batch in packet.dab_batches {
                self.styles.push(batch.style.clone());
                let start = batch.first_dab as usize;
                let end = start + batch.dab_count as usize;
                let dabs = &packet.dabs[start..end];
                if batch.style.is_stamp() && !dabs.is_empty() { self.damages.push([batch.damage, damage_for_dabs(dabs)]); }
                match batch.kind {
                    DabBatchKind::RasterOperation(_) => {}
                    DabBatchKind::Persistent => {
                        if record_dabs {
                            self.persistent_dabs += dabs.len();
                            self.persistent.extend_from_slice(dabs);
                        }
                        self.persistent_batches.push((
                            batch.stroke_id,
                            batch.stroke_start,
                            batch.stroke_end,
                            batch.dab_count,
                        ));
                    }
                    DabBatchKind::Preview if record_dabs => self.preview.extend_from_slice(dabs),
                    DabBatchKind::Preview => {}
                }
            }
            self.saw_reset |= packet.reset_layers;
            let held: Vec<_> = packet.scene.artwork().paint.iter().map(|(_, _, source)| source.raster.clone())
                .chain(packet.stamp_publication.into_iter().map(|(_, root)| root.clone()))
                .filter(|root| self.hold_captures && packet.commit_rasters && root.try_data().is_none()).collect();
            if !held.is_empty() && self.settling.is_none() { self.settling = Some((self.drawn.refusal(packet.operation()), held)); }
            if let Some(live) = self.live_edit_frame {
                self.submitted_live_frames.push(live);
                match live.mode {
                    layer_render::LiveEditFrameMode::Preview => {
                        if packet.dab_batches.iter().any(|b| b.kind == DabBatchKind::Preview) {
                            self.live_preview_submits += 1;
                            let mut frame_pairs = 0u64;
                            let mut frame_dabs = 0usize;
                            for batch in packet.dab_batches.iter().filter(|b| b.kind == DabBatchKind::Preview) {
                                frame_dabs += batch.dab_count as usize;
                                if batch.style.is_stamp() {
                                    let extent = packet.scene.target_extent(batch.target);
                                    frame_pairs = frame_pairs.saturating_add(recorded_stamp_pairs(batch, packet.dabs, extent, live));
                                }
                            }
                            self.live_preview_frame_pairs.push((live.attempt, frame_pairs, frame_dabs, packet.commit_rasters));
                            if !self.defer_live_outcomes && packet.commit_rasters {
                                self.live_edit_outcomes.push_back(live.outcome(layer_render::LiveEditOutcomeKind::Rendered));
                            }
                        }
                    }
                    layer_render::LiveEditFrameMode::Settle => {
                        let (mut pairs, mut dabs_n) = (0u64, 0usize);
                        for batch in packet.dab_batches.iter().filter(|b| b.kind == DabBatchKind::Persistent && b.style.is_stamp()) {
                            let extent = packet.scene.target_extent(batch.target);
                            pairs = pairs.saturating_add(recorded_stamp_pairs(batch, packet.dabs, extent, live));
                            dabs_n += batch.dab_count as usize;
                        }
                        if dabs_n > 0 {
                            self.live_settle_frame_costs.push((live.attempt, pairs, live.step_work, dabs_n, packet.commit_rasters));
                        }
                    }
                    layer_render::LiveEditFrameMode::IntentionalEmpty
                        if !self.defer_live_outcomes =>
                    {
                        self.live_edit_outcomes.push_back(live.outcome(layer_render::LiveEditOutcomeKind::IntentionalEmpty));
                    }
                    _ => {}
                }
            }
            self.drawn.record(packet);
            self.operation = packet.operation();
            Ok(())
        }
    }

    fn no_tokens(engine: &CanvasEngine<RecordingRenderer>) -> bool {
        engine.estimates.live.is_empty() && engine.estimates.by_index.is_empty() && engine.estimates.sealed.is_empty()
    }

    fn publish_backed(revision: &layer_core::raster::RasterRevision, plane: layer_core::raster::RasterPlane, color: layer_core::color::DocumentColor) {
        use layer_core::raster::*;
        let descriptor = plane.descriptor(color);
        let blob = TileBlob::encode(descriptor, &vec![1; descriptor.byte_len([TILE_SIZE; 2]).unwrap()]).unwrap();
        let mut data = RasterData::default();
        data.tiles.insert(TileKey { plane, coordinate: [0, 0] }, RasterTile::backed(blob));
        revision.publish(Ok(data)).unwrap();
    }

    fn retouch_document() -> Document {
        let mut document = Document::new(layer_core::authored::PortableId::random(), 64, 64, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        let (_, _, edits) = paint_insert(&document, empty_paint(&document), "Photo", document.scene().order().len());
        document.apply(Edit::Batch(edits)).unwrap();
        document
    }

    #[test]
    fn retouch_strokes_capture_their_source_and_replay_with_it() {
        let (mut input, mut engine) =
            engine_with(RecordingRenderer::default(), retouch_document(), view(64, 64), TRANSFORM);
        let target = engine.document().working.target.unwrap();
        engine
            .apply_edit(references(engine.document(), [photo_handle()].into()))
            .unwrap();
        engine.set_retouch(Some(RetouchSource::References));
        engine.set_retouch_points(&[Point { x: 8., y: 8. }]);
        let prepared = engine.backend().retouch.last().cloned().flatten().unwrap();
        assert_eq!(prepared.target, target);
        assert_eq!(*prepared.retouch.references, [photo_handle()].into());
        assert_eq!(prepared.points, [Point { x: 128., y: 128. }], "a focus point is kept as its tile's center");
        let sent = engine.backend().retouch.len();
        engine.render_frame().unwrap();
        assert_eq!(engine.backend().retouch.len(), sent, "an unchanged tool is prepared once");
        for (sequence, phase, x) in [(1, PenPhase::Down, 8.), (2, PenPhase::Move, 20.), (3, PenPhase::Up, 30.)] {
            input.push(event(sequence, phase, x)).unwrap();
            engine.render_frame().unwrap();
            assert!(engine.backend().styles.iter().all(|style| style.retouch == Some(prepared.retouch.clone())));
        }
        let stroke = engine.completed_stroke.clone().unwrap();
        assert_eq!(stroke.retouch, Some(prepared.retouch.clone()));
        engine.completed_stroke.as_mut().unwrap().make_mut().retouch = Some(Retouch::default());
        engine.replay_completed().unwrap();
        engine.render_frame().unwrap();
        assert!(!engine.backend().styles.is_empty());
        assert!(
            engine.backend().styles.iter().all(|style| style.retouch == Some(Retouch::default())),
            "a replay samples what its stroke captured"
        );
        let retired = engine.backend().retired_sources;
        engine.render_frame().unwrap();
        engine.poll_completed_stroke();
        assert!(engine.completed_stroke.is_some(), "a backed retouching stroke stays until its next boundary");
        assert_eq!(engine.backend().retired_sources, retired);
        engine.apply_edit(references(engine.document(), Default::default())).unwrap();
        assert!(engine.completed_stroke.is_none());
        assert_eq!(engine.backend().retired_sources, retired + 1, "an accepted edit releases it");
        engine.render_frame().unwrap();
        assert!(engine.backend().retouch.last().cloned().flatten().unwrap().retouch.references.is_empty());
        engine.set_retouch(None);
        assert_eq!(engine.backend().retouch.last(), Some(&None));
    }

    #[test]
    fn active_stroke_sources_survive_edits_and_retire_after_contact() {
        let (mut input, mut engine) = engine("Stroke source lifetime", 64, 64);
        engine.set_brush(default_brush(DefaultBrushPreset::DitherBlender)).unwrap();
        engine.render_frame().unwrap();
        input.push(event(1, PenPhase::Down, 16.)).unwrap();
        engine.render_frame().unwrap();
        assert!(engine.has_active_stroke());
        let retired = engine.backend().retired_sources;
        assert!(engine.append_operations(Vec::new(), Vec::new(), None, false, None, None).is_err());
        assert_eq!(engine.backend().retired_sources, retired, "a rejected operation cannot retire active originals");
        let mut occurrence = active_occurrence(engine.document()).clone();
        occurrence.opacity = 0.8;
        engine.apply_edit(replace_occurrence(engine.document(), occurrence)).unwrap();
        assert_eq!(engine.backend().retired_sources, retired, "an edit cannot retire active originals");
        input.push(event(2, PenPhase::Up, 32.)).unwrap();
        engine.render_frame().unwrap();
        engine.flush_pending_edits().unwrap();
        assert!(!engine.has_active_stroke());
        engine.poll_completed_stroke();
        assert_eq!(engine.backend().retired_sources, retired + 1, "completed originals can be released");
    }

    #[test]
    fn a_retouch_miss_replays_the_stroke_once_contact_ends() {
        for late in [false, true] {
            let (mut input, mut engine) =
                engine_with(RecordingRenderer::default(), retouch_document(), view(64, 64), TRANSFORM);
            engine.apply_edit(references(engine.document(), [photo_handle()].into())).unwrap();
            engine.set_retouch(Some(RetouchSource::References));
            engine.render_frame().unwrap();
            engine.backend_mut().saw_reset = false;
            let target = engine.document().working.target.unwrap();
            let empty = engine.document().target_raster(target).unwrap().identity();
            input.push(event(1, PenPhase::Down, 8.)).unwrap();
            engine.render_frame().unwrap();
            input.push(event(2, PenPhase::Move, 14.)).unwrap();
            input.push(event(12, PenPhase::Move, 20.)).unwrap();
            engine.render_frame().unwrap();
            let stroke = engine.active_stroke.as_ref().unwrap().id;
            if !late {
                engine.backend_mut().retouch_misses.push(stroke);
            }
            engine.render_frame().unwrap();
            assert!(!engine.backend().saw_reset, "contact is never replayed while the pen is down");
            let live: Vec<_> = engine.backend().persistent.clone();
            input.push(event(22, PenPhase::Up, 30.)).unwrap();
            engine.render_frame().unwrap();
            if late {
                assert!(!engine.backend().saw_reset);
                engine.backend_mut().retouch_misses.push(stroke);
                engine.render_frame().unwrap();
            }
            assert!(engine.backend().saw_reset, "late={late}");
            let batches = &engine.backend().persistent_batches;
            let replay = &batches[batches.iter().rposition(|b| b.1).unwrap()..];
            assert!(replay.iter().all(|b| b.0 == stroke));
            assert!(replay.last().unwrap().2, "the replay paints the whole stroke to its end");
            assert!(engine.backend().persistent.starts_with(&live[..1]));
            let replays = engine.backend().persistent_batches.len();
            engine.render_frame().unwrap();
            assert_eq!(engine.backend().persistent_batches.len(), replays, "a stroke replays once");
            assert!(engine.completed_stroke.is_some());
            engine.undo().unwrap();
            assert_eq!(
                engine.document().target_raster(target).unwrap().identity(),
                empty,
                "the replay stays one undo step"
            );
        }
    }

    #[test]
    fn a_backed_stroke_releases_its_sources_without_a_deadline() {
        let (mut input, mut engine) = engine("backed release", 64, 64);
        engine.set_brush(default_brush(DefaultBrushPreset::GPen)).unwrap();
        engine.render_frame().unwrap();
        engine.backend_mut().hold_captures = true;
        for (sequence, phase, x) in [(1, PenPhase::Down, 8.), (2, PenPhase::Move, 20.), (3, PenPhase::Up, 30.)] {
            input.push(event(sequence, phase, x)).unwrap();
            engine.render_frame().unwrap();
        }
        let root = active_paint(engine.document()).raster.clone();
        assert!(root.try_data().is_none() && engine.completed_stroke.is_some());
        let retired = engine.backend().retired_sources;
        engine.render_frame().unwrap();
        engine.poll_completed_stroke();
        assert!(engine.completed_stroke.is_some(), "a pending root keeps its close for refusal");
        assert_eq!(engine.backend().retired_sources, retired);
        assert_eq!(engine.frame_demand(), layer_render::FrameDemand::Wait);
        publish_backed(&root, layer_core::raster::RasterPlane::Color, engine.document().composition().color);
        engine.poll_completed_stroke();
        assert_eq!(engine.backend().retired_sources, retired + 1, "the worker's backing releases the stroke without a frame");
        assert!(engine.completed_stroke.is_none() && engine.completed_before.is_none());
        engine.poll_completed_stroke();
        engine.render_frame().unwrap();
        assert_eq!(engine.backend().retired_sources, retired + 1, "idle polls retire once");
        assert_eq!(engine.frame_demand(), layer_render::FrameDemand::Wait);
    }

    #[test]
    fn a_completed_retouch_stroke_waits_for_its_source_notification() {
        let (mut input, mut engine) =
            engine_with(RecordingRenderer::default(), retouch_document(), view(64, 64), TRANSFORM);
        engine.apply_edit(references(engine.document(), [photo_handle()].into())).unwrap();
        engine.set_retouch(Some(RetouchSource::References));
        engine.render_frame().unwrap();
        let target = engine.document().working.target.unwrap();
        let before = active_paint(engine.document()).raster.identity();
        for (sequence, phase, x) in [(1, PenPhase::Down, 8.), (2, PenPhase::Move, 20.), (3, PenPhase::Up, 30.)] {
            input.push(event(sequence, phase, x)).unwrap();
            engine.render_frame().unwrap();
        }
        let stroke = engine.completed_stroke.as_ref().unwrap().id;
        let retired = engine.backend().retired_sources;
        for _ in 0..3 {
            engine.render_frame().unwrap();
            engine.poll_completed_stroke();
        }
        assert!(engine.completed_stroke.is_some(), "a backed retouching stroke stays replayable");
        assert_eq!(engine.backend().retired_sources, retired);
        assert_eq!(engine.frame_demand(), layer_render::FrameDemand::Wait, "it waits for the renderer's notification, not a deadline");
        engine.backend_mut().saw_reset = false;
        engine.backend_mut().retouch_misses.push(stroke);
        engine.render_frame().unwrap();
        assert!(engine.backend().saw_reset, "the reported stroke replays");
        assert_eq!(engine.backend().restored_rasters, [(target, before)]);
        engine.render_frame().unwrap();
        assert!(engine.completed_stroke.is_some());
        input.push(event(4, PenPhase::Down, 40.)).unwrap();
        engine.render_frame().unwrap();
        assert!(engine.completed_stroke.is_none(), "the next contact takes ownership");
    }

    fn retained_retouch_stroke() -> (InputProducer<PenEvent>, CanvasEngine<RecordingRenderer>, StrokeId) {
        let (mut input, mut engine) =
            engine_with(RecordingRenderer::default(), retouch_document(), view(64, 64), TRANSFORM);
        engine.apply_edit(references(engine.document(), [photo_handle()].into())).unwrap();
        engine.set_retouch(Some(RetouchSource::References));
        engine.render_frame().unwrap();
        for (sequence, phase, x) in [(1, PenPhase::Down, 8.), (2, PenPhase::Move, 20.), (3, PenPhase::Up, 30.)] {
            input.push(event(sequence, phase, x)).unwrap();
            engine.render_frame().unwrap();
        }
        engine.render_frame().unwrap();
        engine.poll_completed_stroke();
        let stroke = engine.completed_stroke.as_ref().unwrap().id;
        (input, engine, stroke)
    }

    #[test]
    fn only_an_accepted_supersession_releases_a_retained_retouch_stroke() {
        for case in 0..6 {
            let (mut input, mut engine, stroke) = retained_retouch_stroke();
            let retired = engine.backend().retired_sources;
            match case {
                0 => {
                    let target = engine.document().working.target.unwrap();
                    let coverage = layer_core::CoverageSnapshot::reveal_all(engine.document().artwork.coverage.next_handle(), [64, 64], [0; 2]);
                    let operation = layer_core::RasterOperation { placement: layer_core::Affine::IDENTITY, coverage, kind: layer_core::RasterOperationKind::Coverage };
                    assert!(engine.append_raster_operation(target, operation).is_err());
                }
                1 => assert!(!engine.redo().unwrap()),
                2 => {
                    engine.set_brush(default_brush(DefaultBrushPreset::CloneStamp)).unwrap();
                    input.push(event(10, PenPhase::Down, 20.)).unwrap();
                    engine.render_frame().unwrap();
                    assert!(!engine.has_active_stroke(), "a Clone without a source is refused");
                }
                3 => engine.discard_unsubmitted_input(),
                4 => assert!(engine.undo().unwrap()),
                _ => engine.release_idle_buffers(),
            }
            let retained = case < 3;
            assert_eq!(engine.completed_stroke.is_some(), retained, "case {case}");
            assert_eq!(engine.backend().retired_sources, retired + usize::from(!retained), "case {case}");
            if retained {
                engine.backend_mut().saw_reset = false;
                engine.backend_mut().retouch_misses.push(stroke);
                engine.render_frame().unwrap();
                assert!(engine.backend().saw_reset, "case {case}: the miss still repairs the stroke");
            }
        }
    }

    #[test]
    fn a_new_contact_takes_over_the_completed_stroke_only_when_accepted() {
        for accepted in [false, true] {
            let (mut input, mut engine) =
                engine_with(RecordingRenderer::default(), retouch_document(), view(64, 64), TRANSFORM);
            engine.apply_edit(references(engine.document(), [photo_handle()].into())).unwrap();
            engine.set_brush(default_brush(DefaultBrushPreset::CloneStamp)).unwrap();
            engine.set_retouch(Some(RetouchSource::References));
            let source = CloneSource { point: Some(Point { x: 40., y: 30. }), ..CloneSource::default() };
            engine.set_clone_source(source);
            let first = clone_stroke(&mut engine, &mut input, 1, 8.);
            engine.render_frame().unwrap();
            assert!(engine.completed_before.is_some() && engine.completed_clone_start == Some(source));
            let retired = engine.backend().retired_sources;
            if !accepted {
                engine.set_clone_source(CloneSource::default());
            }
            input.push(event(10, PenPhase::Down, 20.)).unwrap();
            engine.render_frame().unwrap();
            assert_eq!(engine.has_active_stroke(), accepted);
            assert_eq!(engine.backend().retired_sources, retired, "accepted={accepted}: a new contact retires no shared sources");
            if accepted {
                assert!(engine.completed_stroke.is_none() && engine.completed_before.is_none() && engine.completed_clone_start.is_none(),
                    "B releases A's references");
            } else {
                assert_eq!(engine.completed_stroke.as_ref().map(|stroke| stroke.id), Some(first.id), "a refused contact keeps A's repair");
                assert!(engine.completed_before.is_some() && engine.completed_clone_start == Some(source));
                engine.backend_mut().saw_reset = false;
                engine.backend_mut().retouch_misses.push(first.id);
                engine.render_frame().unwrap();
                assert!(engine.backend().saw_reset, "A's miss still repairs it");
            }
        }
    }

    #[test]
    fn a_retouch_miss_arriving_during_the_drain_is_repaired_before_the_next_contact() {
        let (mut input, mut engine, stroke) = retained_retouch_stroke();
        let target = engine.document().working.target.unwrap();
        let before = engine.completed_before.as_ref().unwrap().identity();
        engine.backend_mut().arriving_misses.push(stroke);
        input.push(event(10, PenPhase::Down, 20.)).unwrap();
        let consumed = engine.metrics().input_events;
        engine.render_frame().unwrap();
        assert_eq!(engine.metrics().input_events, consumed, "B waits for A's repair turn");
        assert_eq!(engine.backend().restored_rasters, [(target, before)]);
        let repaired = active_paint(engine.document()).raster.identity();
        engine.render_frame().unwrap();
        assert!(engine.has_active_stroke());
        assert_eq!(engine.active_stroke.as_ref().unwrap().before.identity(), repaired, "B starts on A's repair");
    }

    #[test]
    fn dabs_follow_the_documents_blending_and_masks_blend_linearly() {
        let mut document = Document::new(layer_core::authored::PortableId::random(), 64, 64, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        composition_mut(&mut document).blend = layer_core::BlendSpace::Perceptual;
        let (mut input, mut engine) = engine_with(RecordingRenderer::default(), document, view(64, 64), TRANSFORM);
        let mut spaces = Vec::new();
        let mut paint = |engine: &mut CanvasEngine<RecordingRenderer>, input: &mut InputProducer<PenEvent>, sequence: u64| {
            spaces.clear();
            for (i, phase) in [PenPhase::Down, PenPhase::Move, PenPhase::Up].into_iter().enumerate() {
                input.push(event(sequence + i as u64, phase, 8. + 6. * i as f32)).unwrap();
                engine.render_frame().unwrap();
                spaces.extend(engine.backend().styles.iter().map(|s| s.blend_space));
            }
            assert!(!spaces.is_empty());
            spaces.clone()
        };
        let painted = paint(&mut engine, &mut input, 1);
        assert!(painted.iter().all(|s| *s == layer_core::BlendSpace::Perceptual));
        assert_eq!(engine.completed_stroke.as_ref().unwrap().blend_space, layer_core::BlendSpace::Perceptual);
        engine.replay_completed().unwrap();
        engine.render_frame().unwrap();
        let replayed = &engine.backend().styles;
        assert!(!replayed.is_empty() && replayed.iter().all(|s| s.blend_space == layer_core::BlendSpace::Perceptual), "a replay keeps the stroke's space");
        let edit = mask_edit(&mut engine, [0; 2]);
        engine.apply_edit(edit).unwrap();
        engine.apply_edit(mask_target_edit(engine.document(), true)).unwrap();
        let mask = paint(&mut engine, &mut input, 10);
        assert!(mask.iter().all(|s| *s == layer_core::BlendSpace::Linear), "mask coverage blends linearly");
    }

    #[test]
    fn a_layer_mask_paints_a_two_tip_stamp_without_its_second_tip() {
        let (mut input, mut engine) = engine("two tips on a mask", 64, 64);
        engine.set_brush(BrushSnapshot {
            second_brush: Some(second_brush_test(layer_core::SecondBrushJoin::Multiply, 1., 1., 0.25, 1)),
            ..Default::default()
        }).unwrap();
        let paint = |engine: &mut CanvasEngine<RecordingRenderer>, input: &mut InputProducer<PenEvent>, sequence: u64| {
            for (i, phase) in [PenPhase::Down, PenPhase::Move, PenPhase::Move, PenPhase::Up].into_iter().enumerate() {
                input.push(event(sequence + i as u64, phase, 8. + 12. * i as f32)).unwrap();
                engine.render_frame().unwrap();
            }
            let hits = engine.backend().persistent.iter().filter(|dab| dab.is_second_tip()).count();
            engine.backend.persistent.clear();
            hits
        };
        assert!(paint(&mut engine, &mut input, 1) > 0, "a paint layer takes the second tip");
        let edit = mask_edit(&mut engine, [0; 2]);
        engine.apply_edit(edit).unwrap();
        engine.apply_edit(mask_target_edit(engine.document(), true)).unwrap();
        assert_eq!(paint(&mut engine, &mut input, 10), 0, "a layer mask paints the first tip alone");
    }

    #[test]
    fn retouch_strokes_refuse_masks_and_empty_sources() {
        let (_input, mut engine) =
            engine_with(RecordingRenderer::default(), retouch_document(), view(64, 64), TRANSFORM);
        let down = event(1, PenPhase::Down, 8.);
        assert_eq!(engine.stroke_refusal(&down), None);
        engine.set_retouch(Some(RetouchSource::References));
        assert_eq!(engine.stroke_refusal(&down), Some(StrokeRefusal::EmptySource(RetouchSource::References)));
        engine.set_retouch(Some(RetouchSource::Editing));
        assert_eq!(engine.stroke_refusal(&down), Some(StrokeRefusal::EmptySource(RetouchSource::Editing)));
        engine.apply_edit(references(engine.document(), [photo_handle()].into())).unwrap();
        assert_eq!(engine.stroke_refusal(&down), Some(StrokeRefusal::EmptySource(RetouchSource::Editing)));
        engine.set_retouch(Some(RetouchSource::References));
        assert_eq!(engine.stroke_refusal(&down), None);
        let edit = mask_edit(&mut engine, [0; 2]);
        engine.apply_edit(edit).unwrap();
        engine.apply_edit(mask_target_edit(engine.document(), true)).unwrap();
        assert_eq!(engine.stroke_refusal(&down), Some(StrokeRefusal::Target(DrawingRefusal::Mask)));
        engine.set_retouch(None);
        assert_eq!(engine.stroke_refusal(&down), None, "ordinary brushes still paint masks");
    }

    fn clone_stroke(engine: &mut CanvasEngine<RecordingRenderer>, input: &mut InputProducer<PenEvent>, sequence: u64, x: f32) -> Stroke {
        for (i, phase) in [PenPhase::Down, PenPhase::Move, PenPhase::Up].into_iter().enumerate() {
            input.push(event(sequence + i as u64, phase, x + 6. * i as f32)).unwrap();
            engine.render_frame().unwrap();
        }
        let stroke = engine.completed_stroke.clone().unwrap();
        let mapping = stroke.retouch.clone().unwrap();
        assert!(engine.backend().styles.iter().rev().take(1).all(|s| s.retouch.as_ref() == Some(&mapping)));
        (*stroke).clone()
    }

    #[test]
    fn retouch_execution_changes_prepare_before_the_next_frame() {
        let (_,mut engine)=engine_with(RecordingRenderer::default(),retouch_document(),view(64,64),TRANSFORM);
        engine.set_brush(default_brush(DefaultBrushPreset::CloneStamp)).unwrap();
        engine.set_retouch(Some(RetouchSource::Editing));
        let original=engine.backend().retouch.last().unwrap().as_ref().unwrap().clone();
        for (preset,execution) in [(DefaultBrushPreset::HealingBrush,BrushExecution::Heal),(DefaultBrushPreset::SpotHealingBrush,BrushExecution::SpotHeal)] {
            engine.set_brush(default_brush(preset)).unwrap();
            let prepared=engine.backend().retouch.last().unwrap().as_ref().unwrap();
            assert_eq!(prepared.execution,execution);assert_eq!(prepared.target,original.target);
            assert_eq!(prepared.retouch,original.retouch);assert_eq!(prepared.points,original.points);
        }
        let preparations=engine.backend().retouch.len();
        engine.set_brush(default_brush(DefaultBrushPreset::SpotHealingBrush)).unwrap();
        assert_eq!(engine.backend().retouch.len(),preparations);
    }

    #[test]
    fn clone_strokes_copy_through_their_source_and_an_aligned_source_follows_them() {
        let (mut input, mut engine) =
            engine_with(RecordingRenderer::default(), retouch_document(), view(64, 64), TRANSFORM);
        engine.apply_edit(references(engine.document(), [photo_handle()].into())).unwrap();
        engine.set_brush(default_brush(DefaultBrushPreset::CloneStamp)).unwrap();
        engine.set_retouch(Some(RetouchSource::References));
        let down = event(1, PenPhase::Down, 8.);
        assert_eq!(engine.stroke_refusal(&down), Some(StrokeRefusal::NoCloneSource));
        input.push(down).unwrap();
        engine.render_frame().unwrap();
        assert!(engine.active_stroke.is_none(), "a clone without a source paints nothing");
        let at = |x, y| Point { x, y };
        engine.set_clone_source(CloneSource { point: Some(at(40., 30.)), ..CloneSource::default() });
        assert_eq!(engine.stroke_refusal(&down), None);

        let first = clone_stroke(&mut engine, &mut input, 10, 8.);
        let start = first.points[0].position;
        let end = first.points.last().unwrap().position;
        let offset = [40. - start.x, 30. - start.y];
        assert_eq!(first.retouch.as_ref().unwrap().offset, offset);
        assert_eq!(engine.clone_source().offset, Some(offset), "an aligned source keeps its first offset");
        assert_eq!(engine.clone_source().point, Some(at(end.x + offset[0], end.y + offset[1])), "and follows the stroke");
        assert_eq!(engine.clone_stroke_offset(), None);
        let second = clone_stroke(&mut engine, &mut input, 20, 30.);
        assert_eq!(second.retouch.as_ref().unwrap().offset, offset);

        engine.set_clone_source(CloneSource { point: Some(at(40., 30.)), aligned: false, ..CloneSource::default() });
        let loose = clone_stroke(&mut engine, &mut input, 30, 20.);
        let start = loose.points[0].position;
        assert_eq!(loose.retouch.as_ref().unwrap().offset, [40. - start.x, 30. - start.y], "each stroke starts at the source");
        assert_eq!(engine.clone_source().point, Some(at(40., 30.)));

        let mut moved = active_occurrence(engine.document()).clone();
        moved.offset = [4, 6];
        engine.apply_edit(replace_occurrence(engine.document(), moved.clone())).unwrap();
        engine.set_clone_source(CloneSource { point: Some(at(40., 30.)), flip: [true, false], ..CloneSource::default() });
        let flipped = clone_stroke(&mut engine, &mut input, 40, 20.);
        let first = flipped.points[0].position;
        let first = at(first.x + 4., first.y + 6.);
        let mapping = flipped.retouch.unwrap();
        assert_eq!(mapping.flip, [true, false]);
        assert_eq!(mapping.offset, [40. + first.x - 8., 30. - first.y], "layer pixels map through the layer's position");
    }

    #[test]
    fn cancelling_the_first_aligned_clone_stroke_restores_the_unanchored_source() {
        let (mut input, mut engine) =
            engine_with(RecordingRenderer::default(), retouch_document(), view(64, 64), TRANSFORM);
        engine.apply_edit(references(engine.document(), [photo_handle()].into())).unwrap();
        engine.set_brush(default_brush(DefaultBrushPreset::CloneStamp)).unwrap();
        engine.set_retouch(Some(RetouchSource::References));
        let source = CloneSource { point: Some(Point { x: 40., y: 30. }), ..CloneSource::default() };
        engine.set_clone_source(source);
        for (i, phase) in [PenPhase::Down, PenPhase::Move, PenPhase::Cancel].into_iter().enumerate() {
            input.push(event(10 + i as u64, phase, 8. + 6. * i as f32)).unwrap();
            engine.render_frame().unwrap();
        }
        assert_eq!(engine.clone_source(), source);
        let next = clone_stroke(&mut engine, &mut input, 20, 30.);
        let start = next.points[0].position;
        assert_eq!(next.retouch.as_ref().unwrap().offset, [40. - start.x, 30. - start.y]);

        engine.set_clone_source(source);
        let first_down = event(30, PenPhase::Down, 8.);
        engine.capture_queued_contact(first_down);
        input.push(first_down).unwrap();
        engine.render_frame().unwrap();
        let queued_down = event(40, PenPhase::Down, 30.);
        engine.capture_queued_contact(queued_down);
        input.push(event(31, PenPhase::Cancel, 12.)).unwrap();
        input.push(queued_down).unwrap();
        input.push(event(41, PenPhase::Move, 36.)).unwrap();
        input.push(event(42, PenPhase::Up, 42.)).unwrap();
        engine.render_frame().unwrap();
        engine.render_frame().unwrap();
        let queued = engine.completed_stroke.clone().unwrap();
        let qstart = queued.points[0].position;
        assert_eq!(queued.retouch.as_ref().unwrap().offset, [40. - qstart.x, 30. - qstart.y]);
    }

    #[test]
    fn a_clone_stroke_refused_after_it_drew_records_only_the_samples_it_drew() {
        for (lifted, feedback) in [(false, false), (true, false), (false, true), (true, true)] {
            let (mut input, mut engine) = engine_with(RecordingRenderer::default(), retouch_document(), view(64, 64), TRANSFORM);
            engine.apply_edit(references(engine.document(), [photo_handle()].into())).unwrap();
            let mut brush = default_brush(DefaultBrushPreset::CloneStamp);
            brush.stabilization.strength = 0.;
            engine.set_brush(brush).unwrap();
            engine.set_retouch(Some(RetouchSource::References));
            engine.set_instant_feedback(InstantFeedbackConfig { enabled: feedback, ..InstantFeedbackConfig::default() }).unwrap();
            engine.set_clone_source(CloneSource { point: Some(Point { x: 40., y: 30. }), ..CloneSource::default() });
            let at = |sequence: u64, phase, x, y| PenEvent { surface_position: Point { x, y }, ..event(sequence, phase, x) };
            let mut inked = 0;
            for (sequence, phase, x, y) in [(1, PenPhase::Down, 8., 16.), (40, PenPhase::Move, 20., 44.), (80, PenPhase::Move, 32., 16.), (120, PenPhase::Move, 44., 44.)] {
                let before = engine.backend().persistent_dabs;
                input.push(at(sequence, phase, x, y)).unwrap();
                engine.render_frame().unwrap();
                if engine.backend().persistent_dabs > before { inked = if feedback { engine.finalized_real_points } else { engine.builder.real_points().len() }; }
            }
            assert!(inked > usize::from(!feedback), "lifted {lifted}, feedback {feedback}: ink lands up to sample {inked}");
            let (drawn, last) = (engine.backend().persistent_dabs, engine.builder.real_points()[inked - 1].position);
            let offset = engine.clone_source().offset.unwrap();
            input.push(at(160, PenPhase::Move, 56., 16.)).unwrap();
            if lifted { input.push(at(161, PenPhase::Up, 58., 20.)).unwrap(); }
            engine.backend_mut().refuse_memory = true;
            engine.render_frame().unwrap();
            engine.backend_mut().refuse_memory = false;
            assert!(!engine.has_active_stroke() && engine.backend().persistent_dabs == drawn, "lifted {lifted}, feedback {feedback}: the refused stroke closes at what it drew");
            assert_eq!(engine.clone_source().point, Some(Point { x: last.x + offset[0], y: last.y + offset[1] }),
                "lifted {lifted}, feedback {feedback}: an aligned source follows the stroke only as far as it drew");
        }
    }

    #[test]
    fn a_clone_stroke_refused_after_the_next_contact_began_returns_the_source_to_what_it_drew() {
        let (mut input, mut engine) = engine_with(RecordingRenderer::default(), retouch_document(), view(64, 64), TRANSFORM);
        engine.apply_edit(references(engine.document(), [photo_handle()].into())).unwrap();
        let mut brush = default_brush(DefaultBrushPreset::CloneStamp);
        brush.stabilization.strength = 0.;
        engine.set_brush(brush).unwrap();
        engine.set_retouch(Some(RetouchSource::References));
        engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..InstantFeedbackConfig::default() }).unwrap();
        engine.set_clone_source(CloneSource { point: Some(Point { x: 40., y: 30. }), ..CloneSource::default() });
        let at = |sequence: u64, phase, x, y| PenEvent { surface_position: Point { x, y }, ..event(sequence, phase, x) };
        let mut inked = 0;
        for (sequence, phase, x, y) in [(1, PenPhase::Down, 8., 16.), (40, PenPhase::Move, 20., 44.), (80, PenPhase::Move, 32., 16.), (120, PenPhase::Move, 44., 44.)] {
            let before = engine.backend().persistent_dabs;
            input.push(at(sequence, phase, x, y)).unwrap();
            engine.render_frame().unwrap();
            if engine.backend().persistent_dabs > before { inked = engine.builder.real_points().len(); }
        }
        assert!(inked > 1, "ink lands up to sample {inked}");
        let (last, offset) = (engine.builder.real_points()[inked - 1].position, engine.clone_source().offset.unwrap());
        engine.backend_mut().hold_captures = true;
        input.push(at(160, PenPhase::Move, 56., 16.)).unwrap();
        input.push(at(161, PenPhase::Up, 58., 20.)).unwrap();
        engine.render_frame().unwrap();
        assert_ne!(engine.clone_source().point, Some(Point { x: last.x + offset[0], y: last.y + offset[1] }), "the lifted stroke moved the source to its full end");
        input.push(at(200, PenPhase::Down, 12., 20.)).unwrap();
        engine.render_frame().unwrap();
        assert!(engine.has_active_stroke(), "the next contact began before the renderer refused the first stroke's last frame");
        engine.backend_mut().refuse_queued = true;
        engine.render_frame().unwrap();
        assert_eq!(engine.clone_source().point, Some(Point { x: last.x + offset[0], y: last.y + offset[1] }),
            "the source follows the refused stroke only as far as it drew, even after the next contact began");
        assert!(engine.has_active_stroke() && engine.metrics().stroke_memory_refusals == 1, "the next contact keeps drawing and the painter is told once");
    }

    #[test]
    fn queued_clone_contacts_share_alignment_without_overwriting_a_later_source() {
        let (mut input, mut engine) = engine_with(RecordingRenderer::default(), retouch_document(), view(64, 64), TRANSFORM);
        engine.apply_edit(references(engine.document(), [photo_handle()].into())).unwrap();
        engine.set_brush(default_brush(DefaultBrushPreset::CloneStamp)).unwrap();
        engine.set_retouch(Some(RetouchSource::References));
        let source = |x| CloneSource { point: Some(Point { x, y: 30. }), ..CloneSource::default() };
        engine.set_clone_source(source(40.));
        for (sequence, x) in [(10, 8.), (20, 20.), (30, 30.)] {
            if sequence == 30 { engine.set_clone_source(source(20.)); }
            for (i, phase) in [PenPhase::Down, PenPhase::Move, PenPhase::Up].into_iter().enumerate() {
                let event = event(sequence + i as u64, phase, x + 6. * i as f32);
                input.push(event).unwrap();
                engine.capture_queued_contact(event);
            }
        }
        engine.set_clone_source(source(7.));
        engine.render_frame().unwrap();
        let offset = engine.completed_stroke.as_ref().unwrap().retouch.as_ref().unwrap().offset;
        engine.render_frame().unwrap();
        assert_eq!(engine.completed_stroke.as_ref().unwrap().retouch.as_ref().unwrap().offset, offset);
        engine.render_frame().unwrap();
        let third = engine.completed_stroke.as_ref().unwrap();
        assert_eq!(third.retouch.as_ref().unwrap().offset, [20. - third.points[0].position.x, 30. - third.points[0].position.y]);
        assert_eq!(engine.clone_source(), source(7.));
    }

    #[test]
    fn healing_maps_through_the_source_and_spot_healing_needs_none() {
        let (mut input, mut engine) =
            engine_with(RecordingRenderer::default(), retouch_document(), view(64, 64), TRANSFORM);
        engine.apply_edit(references(engine.document(), [photo_handle()].into())).unwrap();
        engine.set_retouch(Some(RetouchSource::References));
        let down = event(1, PenPhase::Down, 8.);
        engine.set_brush(default_brush(DefaultBrushPreset::HealingBrush)).unwrap();
        assert_eq!(engine.stroke_refusal(&down), Some(StrokeRefusal::NoCloneSource));
        engine.set_clone_source(CloneSource { point: Some(Point { x: 40., y: 30. }), ..CloneSource::default() });
        let healed = clone_stroke(&mut engine, &mut input, 10, 8.);
        let start = healed.points[0].position;
        assert_eq!(healed.retouch.unwrap().offset, [40. - start.x, 30. - start.y]);
        assert_eq!(engine.backend().styles.last().unwrap().execution, BrushExecution::Heal);

        engine.set_brush(default_brush(DefaultBrushPreset::SpotHealingBrush)).unwrap();
        engine.set_clone_source(CloneSource::default());
        assert_eq!(engine.stroke_refusal(&down), None, "spot healing finds its own source");
        let spot = clone_stroke(&mut engine, &mut input, 20, 30.);
        let retouch = spot.retouch.unwrap();
        assert_eq!(retouch.offset, [0.; 2]);
        assert_eq!(*retouch.references, [photo_handle()].into());
        assert_eq!(engine.clone_source(), CloneSource::default(), "spot healing leaves the clone source alone");
    }

    #[test]
    fn backend_replacement_restores_committed_roots_and_rebuilds_only_the_active_contact() {
        for preset in [
            DefaultBrushPreset::GPen,
            DefaultBrushPreset::NaturalBlender,
            DefaultBrushPreset::WatercolorWash,
        ] {
            let (mut input, mut canvas) = engine("device recovery", 128, 128);
            canvas.set_brush(default_brush(preset)).unwrap();
            for (sequence, phase, x) in [
                (1, PenPhase::Down, 10.),
                (2, PenPhase::Move, 40.),
                (3, PenPhase::Up, 70.),
                (4, PenPhase::Down, 20.),
                (5, PenPhase::Move, 60.),
            ] {
                input.push(event(sequence, phase, x)).unwrap();
                canvas.render_frame_at(sequence * 16_000_000).unwrap();
            }
            let checkpoint = canvas.checkpoint();
            let document = canvas.document().clone();
            input.push(event(6, PenPhase::Up, 90.)).unwrap();
            canvas
                .replace_backend(RecordingRenderer::default())
                .unwrap();
            assert!(canvas.has_active_stroke() && canvas.has_pending_input());
            assert_eq!(canvas.document(), &document);
            assert_eq!(canvas.checkpoint(), checkpoint);
            canvas.render_frame_at(96_000_000).unwrap();
            canvas.render_frame_at(128_000_000).unwrap();
            assert!(canvas.backend().saw_reset);
            assert!(!canvas.has_active_stroke() && !canvas.has_pending_input());
            assert_eq!(canvas.metrics().committed_strokes, 2);
            assert!(canvas.backend().persistent_dabs > 0);
            assert!(
                canvas
                    .backend()
                    .persistent_batches
                    .iter()
                    .all(|(id, _, _, _)| id.0 == 2),
                "only the live contact is rebuilt; completed ink comes from raster roots"
            );
            assert!(navigate(&mut canvas, false));
            canvas.render_frame().unwrap();
            assert_eq!(
                active_paint(canvas.document()).raster,
                active_paint(&document).raster
            );
            assert_eq!(canvas.checkpoint(), checkpoint);
            assert!(canvas.undo().unwrap());
            canvas.render_frame().unwrap();
            assert!(active_paint(canvas.document()).raster.is_empty());
            canvas
                .replace_backend(RecordingRenderer::default())
                .unwrap();
            canvas.render_frame().unwrap();
            assert!(canvas.can_redo());
            assert!(canvas.redo().unwrap());
            canvas.render_frame().unwrap();
            assert_eq!(
                canvas.backend().persistent_dabs,
                0,
                "history restoration uses raster roots"
            );
            assert_eq!(
                active_paint(canvas.document()).raster,
                active_paint(&document).raster
            );
            assert_eq!(canvas.checkpoint(), checkpoint);
        }
    }

    #[test]
    fn backend_replacement_reprepares_a_waiting_display_without_losing_queued_input() {
        for queued in [false,true] {
            let (mut input,mut canvas)=engine("waiting display",128,128);
            canvas.backend_mut().restore_blocked=true;
            canvas.render_frame_at(16_000_000).unwrap();
            assert!(canvas.pending_frame.is_some());
            assert!(canvas.dabs.is_empty() && canvas.batches.is_empty());
            let document=canvas.document().clone();let checkpoint=canvas.checkpoint();
            if queued {
                input.push(event(1,PenPhase::Down,20.)).unwrap();
                input.push(event(2,PenPhase::Up,80.)).unwrap();
            }
            canvas.backend_mut().unrelated_submission=true;
            assert!(canvas.replace_backend(RecordingRenderer::default()).is_err(),"unfinished submission retains its renderer");
            assert!(canvas.pending_frame.is_some());
            canvas.backend_mut().unrelated_submission=false;
            let previous=canvas.replace_backend(RecordingRenderer::default()).unwrap();
            assert!(previous.restore_blocked);
            assert!(canvas.pending_frame.is_none());
            assert_eq!(canvas.document(),&document);
            assert_eq!(canvas.checkpoint(),checkpoint);
            assert_eq!(canvas.metrics().input_events,0);
            assert_eq!(canvas.has_pending_input(),queued);
            canvas.render_frame_at(32_000_000).unwrap();
            assert!(canvas.backend().saw_reset,"the new renderer prepares its own reset frame");
            assert!(!canvas.has_pending_input() && !canvas.has_pending_document_edits());
            assert_eq!(canvas.metrics().frames,1);
            assert_eq!(canvas.metrics().committed_strokes,u64::from(queued));
            if queued {
                assert!(canvas.backend().persistent_dabs>0);
                assert!(canvas.undo().unwrap());
                assert!(active_paint(canvas.document()).raster.is_empty());
                assert!(!canvas.undo().unwrap());
            }
        }
    }

    #[test]
    fn failed_backend_replacement_keeps_a_waiting_display_and_queued_input() {
        let (mut input,mut canvas)=engine("failed waiting display",128,128);
        canvas.backend_mut().restore_blocked=true;
        canvas.render_frame().unwrap();
        input.push(event(1,PenPhase::Down,20.)).unwrap();
        input.push(event(2,PenPhase::Up,80.)).unwrap();
        match canvas.replace_backend(RecordingRenderer {fail_resize:true,..Default::default()}) {
            Err(error)=>assert!(error.to_string().contains("replacement resize failed"),"{error}"),
            Ok(_)=>panic!("the replacement resize must fail"),
        }
        assert!(canvas.pending_frame.is_some() && canvas.backend().restore_blocked);
        assert_eq!(canvas.metrics().input_events,0);
        canvas.backend_mut().restore_blocked=false;
        canvas.render_frame().unwrap();
        assert!(canvas.backend().saw_reset);
        assert!(canvas.has_pending_input());
        assert_eq!(canvas.metrics().input_events,0);
        canvas.render_frame().unwrap();
        assert!(!canvas.has_pending_input() && !canvas.has_pending_document_edits());
        assert_eq!(canvas.metrics().committed_strokes,1);
        assert!(canvas.backend().persistent_dabs>0);
    }

    #[test]
    fn input_retirement_preserves_only_submitted_raster_boundaries() {
        let (mut input, mut canvas) = engine("retirement", 128, 128);
        input.push(event(1, PenPhase::Down, 20.)).unwrap();
        input.push(event(2, PenPhase::Up, 80.)).unwrap();
        canvas.render_frame().unwrap();
        let root = active_paint(canvas.document()).raster.clone();
        let checkpoint = canvas.checkpoint();
        for index in 0..=INPUT_BATCH + 1 {
            let phase = if index == 0 {
                PenPhase::Down
            } else if index == INPUT_BATCH + 1 {
                PenPhase::Up
            } else {
                PenPhase::Move
            };
            input.push(event(index as u64 + 3, phase, 30.)).unwrap();
        }
        canvas.discard_unsubmitted_input();
        assert!(!canvas.has_active_stroke() && !canvas.has_pending_input());
        assert_eq!(active_paint(canvas.document()).raster, root);
        assert_eq!(canvas.checkpoint(), checkpoint);
        assert_eq!(canvas.metrics().committed_strokes, 1);
        assert!(canvas.undo().unwrap());
        assert!(active_paint(canvas.document()).raster.is_empty());
        assert!(canvas.redo().unwrap());
        assert_eq!(active_paint(canvas.document()).raster, root);
        canvas.discard_unsubmitted_input();
        assert_eq!(canvas.checkpoint(), checkpoint, "retirement is idempotent");
    }

    #[test]
    fn a_stroke_whose_commit_frame_failed_is_dropped_when_the_renderer_stops() {
        let (mut input, mut canvas) = engine("failed commit", 128, 128);
        canvas.set_brush(default_brush(DefaultBrushPreset::GPen)).unwrap();
        input.push(event(1, PenPhase::Down, 20.)).unwrap();
        input.push(event(2, PenPhase::Up, 80.)).unwrap();
        canvas.render_frame().unwrap();
        let root = active_paint(canvas.document()).raster.clone();
        let checkpoint = canvas.checkpoint();
        input.push(event(3, PenPhase::Down, 30.)).unwrap();
        input.push(event(4, PenPhase::Up, 90.)).unwrap();
        canvas.backend_mut().fail_submit = true;
        assert!(canvas.render_frame().is_err());
        assert_eq!(canvas.metrics().committed_strokes, 2);
        assert!(canvas.pending_frame.is_none() && active_paint(canvas.document()).raster.try_data().is_none());
        canvas.discard_unsubmitted_input();
        assert_eq!(canvas.recover_failed_rasters().unwrap(), 1, "the stroke whose pixels were never submitted leaves history");
        assert_eq!(active_paint(canvas.document()).raster, root);
        assert_eq!(canvas.checkpoint(), checkpoint);
        canvas.replace_backend(RecordingRenderer::default()).unwrap();
        canvas.render_frame().unwrap();
        assert_eq!(active_paint(canvas.document()).raster, root, "a new renderer restores the pixels from before the failed stroke");
        assert!(canvas.undo().unwrap());
        assert!(active_paint(canvas.document()).raster.is_empty());
    }

    #[test]
    fn failed_backend_replacement_retains_backend_history_and_pending_input() {
        let (mut input, mut canvas) = engine("failed recovery", 128, 128);
        canvas.render_frame().unwrap();
        input.push(event(1, PenPhase::Down, 20.)).unwrap();
        input.push(event(2, PenPhase::Up, 80.)).unwrap();
        assert!(
            canvas
                .replace_backend(RecordingRenderer {
                    fail_resize: true,
                    ..Default::default()
                })
                .is_err()
        );
        assert!(!canvas.backend().fail_resize);
        canvas.render_frame().unwrap();
        assert_eq!(canvas.metrics().committed_strokes, 1);
        assert!(canvas.undo().unwrap());
        assert!(canvas.redo().unwrap());
    }

    #[test]
    fn strokes_capture_layer_local_selection_for_preview_commit_and_replay() {
        use layer_core::Selection;
        use std::sync::Arc;
        for mask_target in [false, true] {
            let selection = Selection::polygon(vec![
                Point { x: 4., y: 4. },
                Point { x: 50., y: 4. },
                Point { x: 50., y: 40. },
                Point { x: 4., y: 40. },
            ])
            .unwrap();
            let mut doc = Document::new(layer_core::authored::PortableId::random(), 128, 128, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
            doc.working.selection = Some(selection.clone());
            active_occurrence_mut(&mut doc).offset = [3, 7];
            let offset = if mask_target {
                add_mask(&mut doc, [11, 2]);
                active_occurrence_mut(&mut doc).mask.as_mut().unwrap().linked = false;
                Point { x: 11., y: 2. }
            } else { layer_core::offsets::point(active_occurrence(&doc).offset) };
            doc.apply(mask_target_edit(&doc, mask_target)).unwrap();
            let expected = Arc::new(selection.translated(Point {
                x: -offset.x,
                y: -offset.y,
            }));
            let (mut producer, mut engine) =
                engine_with(RecordingRenderer::default(), doc, view(128, 128), TRANSFORM);
            producer.push(event(1, PenPhase::Down, 8.)).unwrap();
            engine.render_frame().unwrap();
            assert_eq!(
                engine
                    .active_stroke
                    .as_ref()
                    .unwrap()
                    .style
                    .selection
                    .as_ref(),
                Some(&expected)
            );
            assert!(!engine.backend.styles.is_empty());
            assert!(
                engine
                    .backend
                    .styles
                    .iter()
                    .all(|s| s.selection.as_ref() == Some(&expected))
            );
            // Even a programmatic selection edit during contact must not change
            // its preview, final dabs, or recorded geometry.
            let mut inverse = selection;
            inverse.inverted = true;
            engine
                .apply_edit(selection_edit(engine.document(), Some(inverse)))
                .unwrap();
            producer.push(event(2, PenPhase::Up, 48.)).unwrap();
            engine.render_frame().unwrap();
            let stroke = engine.completed_stroke.as_ref().unwrap();
            assert_eq!(stroke.selection.as_ref(), Some(&expected));
            assert_eq!(Some(stroke.target), engine.document().active_target());
            let committed = engine
                .document()
                .target_raster(stroke.target)
                .unwrap()
                .identity();
            engine.apply_edit(selection_edit(engine.document(), None)).unwrap();
            engine.rebuild_all = true;
            engine.render_frame().unwrap();
            assert!(engine.backend.styles.is_empty());
            engine.undo().unwrap(); // Deselect.
            engine.undo().unwrap(); // Stroke.
            engine.render_frame().unwrap();
            assert!(
                engine
                    .document()
                    .target_raster(engine.document().active_target().unwrap())
                    .unwrap()
                    .is_empty()
            );
            engine.redo().unwrap();
            engine.redo().unwrap();
            engine.render_frame().unwrap();
            assert_eq!(
                engine
                    .document()
                    .target_raster(engine.document().active_target().unwrap())
                    .unwrap()
                    .identity(),
                committed
            );
            producer.push(event(3, PenPhase::Down, 60.)).unwrap();
            engine.render_frame().unwrap();
            assert!(
                engine
                    .active_stroke
                    .as_ref()
                    .unwrap()
                    .style
                    .selection
                    .is_none()
            );
            producer.push(event(4, PenPhase::Cancel, 64.)).unwrap();
            engine.render_frame().unwrap();
            assert_eq!(engine.metrics().committed_strokes, 1);
        }
    }

    #[test]
    fn transform_preview_is_not_history_and_edits_or_new_strokes_cancel_it() {
        let (mut producer, mut engine) = engine("preview", 128, 128);
        engine.render_frame().unwrap();
        let initial = engine.document().clone();
        let mut preview = layer_render::TransformPreview::single(
            1,
            false,
            initial.working.target.unwrap(),
            None,
            layer_core::ImageTransform::default(),
        );
        for x in [12., 100., -23.] {
            preview.targets[0].transform.placement = layer_core::LayerPlacement::from_affine(layer_core::Affine::translation(Point { x, y: 4. }));
            engine.set_transform_preview(Some(preview.clone())).unwrap();
            engine.render_frame().unwrap();
            assert_eq!(engine.backend.transform.as_ref(), Some(&preview));
            assert_eq!(engine.document().revision, initial.revision);
            assert_authored_eq(&engine.document().artwork, &initial.artwork);
            assert!(!engine.can_undo());
        }
        engine.set_transform_preview(None).unwrap();
        engine.render_frame().unwrap();
        assert!(engine.backend.transform.is_none());
        engine.set_transform_preview(Some(preview.clone())).unwrap();
        producer.push(event(1, PenPhase::Down, 20.)).unwrap();
        engine.render_frame().unwrap();
        assert!(engine.backend.transform.is_none());
        assert!(engine.set_transform_preview(Some(preview.clone())).is_err());
        producer.push(event(2, PenPhase::Up, 80.)).unwrap();
        engine.render_frame().unwrap();
        engine.set_transform_preview(Some(preview.clone())).unwrap();
        engine.undo().unwrap();
        engine.render_frame().unwrap();
        assert!(engine.backend.transform.is_none());
        engine.set_transform_preview(Some(preview)).unwrap();
        engine.set_layer_opacity(initial.working.occurrence.unwrap(), 0.5).unwrap();
        engine.render_frame().unwrap();
        assert!(engine.backend.transform.is_none());
    }

    #[test]
    fn linked_mask_transform_commits_both_histories_and_selection_as_one_edit() {
        use layer_core::{Affine, ImageTransform, RasterOperationKind, Selection};
        for primary_mask in [false, true] {
            let mut doc = Document::new(layer_core::authored::PortableId::random(), 128, 128, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
            active_occurrence_mut(&mut doc).offset = [7, 3];
            let mask_handle = add_mask(&mut doc, [15, 11]);
            doc.working.selection = Some(
                Selection::polygon(vec![
                    Point { x: 20., y: 20. },
                    Point { x: 60., y: 20. },
                    Point { x: 60., y: 60. },
                ])
                .unwrap(),
            );
            let before = doc.clone();
            let target = if primary_mask {
                SourceTarget::Coverage(mask_handle)
            } else {
                doc.working.target.unwrap()
            };
            let other = if primary_mask {
                doc.working.target.unwrap()
            } else {
                SourceTarget::Coverage(mask_handle)
            };
            let origin = layer_core::offsets::point(doc.target_offset(target));
            let preview = layer_render::TransformPreview::with_targets(
                doc.scene(),
                1,
                false,
                layer_render::TransformTarget {
                    target,
                    selection: doc.working.selection.as_ref().map(|s| {
                        s.translated(Point {
                            x: -origin.x,
                            y: -origin.y,
                        })
                    }),
                    transform: ImageTransform::affine(Affine::around(
                        Point { x: 30., y: 30. },
                        [1.2, 0.7],
                        0.2,
                        Point { x: 5., y: 8. },
                    )),
                },
                [other],
            )
            .unwrap();
            let (_, mut engine) =
                engine_with(RecordingRenderer::default(), doc, view(128, 128), TRANSFORM);
            engine.render_frame().unwrap();
            engine.set_transform_preview(Some(preview.clone())).unwrap();
            let moved = engine.display_selection().unwrap().into_owned();
            assert!(engine.commit_transform(None).unwrap());
            let document = engine.document();
            for p in &preview.targets {
                let ops = document.target_operations(p.target).unwrap();
                assert_eq!(ops.len(), 1);
                assert_eq!(ops[0].kind, RasterOperationKind::Transform(p.transform.clone()));
                assert_eq!(ops[0].coverage.selection, p.selection);
            }
            assert_eq!(engine.batches.len(), 2);
            assert!(engine.retained_tiles().resident_bytes() < layer_core::raster::MAX_CAPTURE_BYTES as usize,
                "linked small-source producers reserve their source domains");
            assert_eq!(engine.document().working.selection.as_ref(), Some(&moved));
            assert!(engine.undo().unwrap());
            assert_authored_eq(&engine.document().artwork, &before.artwork);
            assert_eq!(engine.document().working.selection, before.working.selection);
            assert!(!engine.can_undo());
            assert!(engine.redo().unwrap());
            engine.render_frame().unwrap();
            assert!(
                engine.batches.is_empty(),
                "redo must restore pixels without replaying operations"
            );
            assert_eq!(engine.document().working.selection.as_ref(), Some(&moved));
            assert!(!active_paint(engine.document()).raster.is_empty());
            assert!(!engine.document().target_raster(SourceTarget::Coverage(mask_handle)).unwrap().is_empty());
        }
    }

    #[test]
    fn applying_transform_moves_selection_atomically_and_cancel_keeps_original() {
        use layer_core::{Affine, ImageTransform, Selection};
        let mut doc = Document::new(layer_core::authored::PortableId::random(), 128, 128, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        let layer = doc.working.target.unwrap();
        active_occurrence_mut(&mut doc).offset = [12, 7];
        let selection = Selection::polygon(vec![
            Point { x: 20., y: 20. },
            Point { x: 60., y: 20. },
            Point { x: 20., y: 60. },
        ])
        .unwrap();
        doc.working.selection = Some(selection.clone());
        let (_, mut engine) =
            engine_with(RecordingRenderer::default(), doc, view(128, 128), TRANSFORM);
        let preview = layer_render::TransformPreview::single(
            1,
            false,
            layer,
            Some(selection.translated(Point { x: -12., y: -7. })),
            ImageTransform::affine(Affine::around(
                Point { x: 28., y: 33. },
                [1.5, 0.7],
                0.5,
                Point { x: 3., y: -2. },
            )),
        );
        engine.set_transform_preview(Some(preview.clone())).unwrap();
        let placed = engine.display_selection().unwrap().into_owned();
        assert_ne!(placed, selection);
        assert_eq!(engine.document().working.selection.as_ref(), Some(&selection));
        engine.set_transform_preview(None).unwrap();
        assert_eq!(engine.display_selection().as_deref(), Some(&selection));
        assert!(!engine.can_undo());
        engine.set_transform_preview(Some(preview.clone())).unwrap();
        assert!(engine.commit_transform(None).unwrap());
        assert!(engine.transform_preview.is_none());
        assert_eq!(engine.document().working.selection.as_ref(), Some(&placed));
        let operation = &engine.document().target_operations(layer).unwrap()[0];
        assert_eq!(operation.coverage.selection, preview.targets[0].selection);
        assert_eq!(
            operation.kind,
            layer_core::RasterOperationKind::Transform(preview.targets[0].transform.clone())
        );
        assert!(engine.undo().unwrap());
        assert_eq!(engine.document().working.selection.as_ref(), Some(&selection));
        assert!(
            engine.document().target_operations(layer).unwrap()
                .is_empty()
        );
        assert!(
            !engine.can_undo(),
            "one undo restores both pixels and selection"
        );
        assert!(engine.redo().unwrap());
        assert_eq!(engine.document().working.selection.as_ref(), Some(&placed));
        let mut inverted = preview.clone();
        inverted.targets[0].selection.as_mut().unwrap().inverted = true;
        engine.set_transform_preview(Some(inverted)).unwrap();
        assert!(engine.commit_transform(None).unwrap());
        assert!(engine.document().working.selection.as_ref().unwrap().inverted);
        assert!(engine.undo().unwrap());
        assert_eq!(engine.document().working.selection.as_ref(), Some(&placed));
        let mut identity = preview.clone();
        identity.targets[0].transform = Default::default();
        engine
            .set_transform_preview(Some(identity))
            .unwrap();
        assert!(
            !engine.commit_transform(None).unwrap(),
            "identity must not add history"
        );
    }

    #[test]
    fn perspective_transform_carries_contours_and_waits_for_pixel_coverage() {
        use layer_core::{ImageTransform, Projective, Selection, SelectionPixels, LayerPlacement};
        let mut doc = Document::new(layer_core::authored::PortableId::random(), 128, 128, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        let layer = doc.working.target.unwrap();
        let selection = Selection::polygon(vec![
            Point { x: 20., y: 20. },
            Point { x: 60., y: 20. },
            Point { x: 20., y: 60. },
        ])
        .unwrap();
        doc.working.selection = Some(selection.clone());
        let (_, mut engine) =
            engine_with(RecordingRenderer::default(), doc, view(128, 128), TRANSFORM);
        let source = layer_core::Rect {
            min: Point { x: 20., y: 20. },
            max: Point { x: 60., y: 60. },
        };
        let quad = [
            Point { x: 30., y: 10. },
            Point { x: 50., y: 10. },
            Point { x: 80., y: 70. },
            Point { x: 0., y: 70. },
        ];
        let map = LayerPlacement::from_projective(Projective::rect_to_quad(source, quad).unwrap());
        let preview = layer_render::TransformPreview::single(
            1,
            false,
            layer,
            Some(selection.clone()),
            ImageTransform { placement: map.clone(), ..Default::default() },
        );
        engine.set_transform_preview(Some(preview.clone())).unwrap();
        let expected = selection.mapped(&map).unwrap();
        assert_eq!(engine.display_selection().as_deref(), Some(&expected));
        assert!(engine.commit_transform(None).unwrap());
        assert_eq!(engine.document().working.selection.as_ref(), Some(&expected));
        assert!(engine.undo().unwrap());
        assert_eq!(engine.document().working.selection.as_ref(), Some(&selection));
        let pixels = Selection::pixels(std::sync::Arc::new(
            SelectionPixels::new([128, 128], [0, 0, 8, 8], vec![0; 16 * 128]).unwrap(),
        ));
        let mut pixel_preview = preview.clone();
        pixel_preview.targets[0].selection = Some(pixels);
        engine
            .set_transform_preview(Some(pixel_preview))
            .unwrap();
        assert!(engine.display_selection().is_none(), "no outline until coverage is resampled");
        assert_eq!(
            engine.commit_transform(None),
            Err(DocumentError::InvalidLayerOperation(Selection::RESAMPLE_PIXELS))
        );
        assert!(engine.transform_preview().is_some());
        assert!(engine.can_redo(), "the refused commit leaves history untouched");
        let request = engine.transform_selection_request(41).unwrap();
        assert_eq!(request.request_id, 41);
        let layer_render::RegionSource::TransformedSelection {
            target,
            selection: coverage,
            map: requested,
        } = &request.source
        else {
            panic!("a mapped selection request")
        };
        assert_eq!((*target, requested), (layer, &map));
        assert!(matches!(coverage.shape, layer_core::SelectionShape::Pixels(_)));
        let pending = engine.transform_preview().unwrap().clone();
        let before = engine.document().working.selection.clone();
        let moved = std::sync::Arc::new(
            SelectionPixels::bytes([128, 128], [4, 4, 12, 12], vec![0x80ff_ff80; 32 * 128])
                .unwrap(),
        );
        let elsewhere = std::sync::Arc::new(SelectionPixels::bytes([64, 64], [0; 4], vec![0; 16 * 64]).unwrap());
        assert!(engine.commit_transform(Some(elsewhere)).is_err());
        assert!(engine.can_redo(), "a mismatched result leaves history untouched");
        for inverted in [false, true] {
            let mut preview = pending.clone();
            preview.targets[0].selection.as_mut().unwrap().inverted = inverted;
            engine.set_transform_preview(Some(preview)).unwrap();
            assert!(engine.commit_transform(Some(moved.clone())).unwrap());
            let mut expected = Selection::pixels(moved.clone());
            expected.inverted = inverted;
            assert_eq!(engine.document().working.selection.as_ref(), Some(&expected));
            assert!(engine.transform_preview().is_none());
            assert!(engine.undo().unwrap());
            assert_eq!(engine.document().working.selection, before, "pixels and selection are one step");
        }
        let mut contours = pending;
        contours.targets[0].selection = Some(selection.clone());
        engine.set_transform_preview(Some(contours)).unwrap();
        assert!(engine.transform_selection_request(42).is_none(), "contours map on the CPU");
    }

    fn erase(
        engine: &mut CanvasEngine<RecordingRenderer>,
        selection: &layer_core::Selection,
    ) -> layer_core::RasterOperation {
        let mut coverage =
            layer_core::CoverageSnapshot::reveal_all(engine.allocate_coverage_handle(), engine.document().composition().size, [0; 2]);
        coverage.source.default_coverage = f32::from(selection.inverted);
        coverage.selection = Some(selection.clone());
        layer_core::RasterOperation {
            placement: layer_core::Affine::IDENTITY,
            coverage,
            kind: layer_core::RasterOperationKind::Erase { alpha_locked: false },
        }
    }

    #[test]
    fn inserted_layers_take_operations_from_their_source_pixels_in_one_step() {
        let (_, mut engine) = engine("insert with operations", 1024, 768);
        engine.render_frame().unwrap();
        let source = engine.document().working.target.unwrap();
        let pixels = engine.document().target_raster(source).unwrap().clone();
        let selection = layer_core::Selection::polygon(vec![
            Point { x: 300., y: 280. },
            Point { x: 420., y: 280. },
            Point { x: 420., y: 400. },
            Point { x: 300., y: 400. },
        ])
        .unwrap();
        engine
            .apply_edit(selection_edit(engine.document(), Some(selection.clone())))
            .unwrap();
        let before = engine.document().clone();
        let (_, id, insertion) = paint_insert(&before, active_paint(&before).clone(), "Copy", 0);
        let mut outside = selection.clone();
        outside.inverted = true;
        let operations = vec![
            (id, erase(&mut engine, &outside)),
            (source, erase(&mut engine, &selection)),
        ];
        engine
            .insert_with_operations(
                insertion,
                operations,
                Some(None),
            )
            .unwrap();
        assert_eq!(engine.restore_rasters, [(id, pixels)], "the copy starts from its source pixels");
        assert!(engine.document().working.selection.is_none());
        let damage: Vec<_> = engine.batches.iter().map(|b| (b.target, b.damage)).collect();
        assert_eq!(damage[0], (id, Rect::from_extent([1024, 768])), "erasing outside touches every page");
        assert_eq!(damage[1], (source, selection.bounds()), "erasing inside stays within the selection");
        for layer in [id, source] {
            assert!(engine.document().target_raster(layer).unwrap().try_data().is_none());
        }
        engine.render_frame().unwrap();
        assert!(engine.restore_rasters.is_empty());
        assert!(engine.undo().unwrap());
        assert_authored_eq(&engine.document().artwork, &before.artwork);
        assert_eq!(engine.document().working.selection, before.working.selection);
        assert!(engine.redo().unwrap());
        assert_eq!(engine.document().artwork.occurrences.len(), before.artwork.occurrences.len() + 1);
    }

    #[test]
    fn undo_then_operation_before_a_frame_restores_the_operation_input() {
        for mask in [false, true] {
            let (_, mut engine) = engine("undo then operation", 64, 64);
            let target = if mask {
                let edit = mask_edit(&mut engine, [0; 2]);
                engine.apply_edit(edit).unwrap();
                SourceTarget::Coverage(active_occurrence(engine.document()).mask.as_ref().unwrap().source)
            } else { engine.document().working.target.unwrap() };
            engine.render_frame().unwrap();
            let original = engine.document().target_raster(target).unwrap().identity();
            let selection = layer_core::Selection::polygon(Rect::from_extent([32, 32]).corners().to_vec()).unwrap();
            let operation = erase(&mut engine, &selection);
            engine.append_raster_operation(target, operation).unwrap();
            engine.render_frame().unwrap();
            assert_ne!(engine.document().target_raster(target).unwrap().identity(), original);
            assert!(engine.undo().unwrap());
            let operation = erase(&mut engine, &selection);
            engine.append_raster_operation(target, operation).unwrap();
            engine.render_frame().unwrap();
            assert_eq!(engine.backend().restored_rasters, [(target, original)]);
            assert!(engine.restore_rasters.is_empty());
            engine.render_frame().unwrap();
            assert!(engine.backend().restored_rasters.is_empty(), "the restored input is submitted once");
        }
    }

    #[test]
    fn canvas_remap_replaces_a_queued_history_restore_before_rendering() {
        use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey};
        use layer_core::{CanvasGeometry, ImageOrientation, RecordChange};
        use layer_core::color::{SampleDepth, source::{SourceBuilder, SourceChannels, SourceInterpretation}};
        let (_, mut engine) = engine("queued canvas restore", 512, 256);
        let target = engine.document().working.target.unwrap();
        let SourceTarget::Paint(handle) = target else { unreachable!() };
        let descriptor = engine.document().composition().color.paint_descriptor();
        let tile = RasterTile::backed(TileBlob::encode(descriptor, &vec![255; descriptor.byte_len([256; 2]).unwrap()]).unwrap());
        let mut source = active_paint(engine.document()).clone();
        let mut photo = SourceBuilder::new([512, 256], SourceInterpretation {
            channels: SourceChannels::Rgba, depth: SampleDepth::U8, profile: Default::default(), profile_assumed: false,
        }, 1024 * 1024).unwrap();
        for _ in 0..256 { photo.push_row(&[255; 512 * 4]).unwrap(); }
        source.base = Some(layer_core::authored::PaintBase::new(std::sync::Arc::new(photo.finish().unwrap()).into()));
        source.raster = RasterRevision::backed(RasterData {
            tiles: [(TileKey { plane: RasterPlane::Color, coordinate: [1, 0] }, tile)].into(),
            ..Default::default()
        });
        engine.apply_edit(Edit::Paint(RecordChange::replace(&engine.document().artwork.paint, handle, Some(source)).unwrap())).unwrap();
        engine.render_frame().unwrap();
        let original = engine.document().target_raster(target).unwrap().identity();
        for (index, orientation) in [ImageOrientation::FlipHorizontal, ImageOrientation::RotateRight].into_iter().enumerate() {
            let geometry = CanvasGeometry::orient(engine.document().composition().size, orientation);
            let plan = engine.canvas_geometry_plan(&geometry).unwrap();
            let remap = plan.remap_plan(engine.document()).unwrap();
            let results = remap.run(&engine.document().artwork, &Default::default(), &std::sync::atomic::AtomicBool::new(false)).unwrap();
            engine.apply_canvas_plan(plan.with_remapped(results).unwrap(), Vec::new()).unwrap();
            if index == 0 {
                engine.render_frame().unwrap();
                assert!(engine.undo().unwrap());
                assert_eq!(engine.restore_rasters.iter().map(|(id, raster)| (*id, raster.identity())).collect::<Vec<_>>(), [(target, original)]);
            }
        }
        assert_eq!(active_paint(engine.document()).domain, [256, 512]);
        let raster = engine.document().target_raster(target).unwrap();
        let current = raster.identity();
        assert_ne!(current, original);
        let data = raster.try_data().unwrap().unwrap();
        assert!(data.tiles.contains_key(&TileKey { plane: RasterPlane::Color, coordinate: [0, 1] }));
        assert!(!data.tiles.contains_key(&TileKey { plane: RasterPlane::Color, coordinate: [1, 0] }));
        engine.render_frame().unwrap();
        assert_eq!(engine.backend().restored_rasters, [(target, current)]);
    }

    #[test]
    fn consecutive_history_steps_keep_each_targets_latest_restore_until_submission() {
        for redo in [false, true] {
            let (_, mut engine) = engine("multiple history restores", 64, 64);
            let paint = engine.document().working.target.unwrap();
            let edit = mask_edit(&mut engine, [0; 2]);
            engine.apply_edit(edit).unwrap();
            let mask = SourceTarget::Coverage(active_occurrence(engine.document()).mask.as_ref().unwrap().source);
            engine.render_frame().unwrap();
            let original: std::collections::BTreeMap<_, _> = [paint, mask].map(|target|
                (target, engine.document().target_raster(target).unwrap().identity())).into();
            let selection = layer_core::Selection::polygon(Rect::from_extent([32, 32]).corners().to_vec()).unwrap();
            for target in [paint, mask] {
                let operation = erase(&mut engine, &selection);
                engine.append_raster_operation(target, operation).unwrap();
                engine.render_frame().unwrap();
            }
            let changed_paint = engine.document().target_raster(paint).unwrap().identity();
            assert!(engine.undo().unwrap());
            assert!(engine.undo().unwrap());
            let mut expected = original;
            if redo {
                assert!(engine.redo().unwrap());
                expected.insert(paint, changed_paint);
            }
            let operation = erase(&mut engine, &selection);
            engine.append_raster_operation(mask, operation).unwrap();
            engine.render_frame().unwrap();
            assert_eq!(engine.backend().restored_rasters.iter().copied().collect::<std::collections::BTreeMap<_, _>>(), expected);
            assert_eq!(engine.backend().restored_rasters.len(), 2, "only the latest restored version of each target is submitted");
        }
    }

    #[test]
    fn undoing_a_layer_insertion_drops_its_queued_raster_restore() {
        let (_, mut engine) = engine("removed restore target", 64, 64);
        engine.render_frame().unwrap();
        let (_, target, insertion) = paint_insert(engine.document(), empty_paint(engine.document()), "Pasted", 0);
        engine.apply_edit(Edit::Batch(insertion)).unwrap();
        engine.render_frame().unwrap();
        let selection = layer_core::Selection::polygon(Rect::from_extent([32, 32]).corners().to_vec()).unwrap();
        let operation = erase(&mut engine, &selection);
        engine.append_raster_operation(target, operation).unwrap();
        engine.render_frame().unwrap();
        assert!(engine.undo().unwrap());
        assert_eq!(engine.restore_rasters.len(), 1);
        assert!(engine.undo().unwrap());
        assert!(engine.document().target_raster(target).is_none());
        engine.render_frame().unwrap();
        assert!(engine.backend().restored_rasters.is_empty());
    }

    #[test]
    fn inserting_paint_and_effect_masks_preserves_existing_raster_pages() {
        use layer_core::authored::{EffectApplication, Occurrence, OccurrenceContent};
        use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey};
        use layer_core::{CoverageSnapshot, RecordChange};
        let (_, mut engine) = engine("source insertion", 64, 64);
        let target = engine.document().working.target.unwrap();
        let descriptor = engine.document().composition().color.paint_descriptor();
        let tile = RasterTile::backed(TileBlob::encode(descriptor, &vec![47; descriptor.byte_len([256; 2]).unwrap()]).unwrap());
        let raster = RasterRevision::backed(RasterData {
            tiles: [(TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, tile)].into(),
            ..Default::default()
        });
        engine.apply_edit(Edit::SetRaster { target, revision: raster.clone() }).unwrap();
        engine.render_frame().unwrap();
        engine.backend_mut().saw_reset = false;
        for copied in [false, true] {
            let source = if copied { active_paint(engine.document()).clone() } else { empty_paint(engine.document()) };
            let (_, _, edits) = paint_insert(engine.document(), source, "Inserted paint", 0);
            engine.apply_edit(Edit::Batch(edits)).unwrap();
            engine.render_frame().unwrap();
            assert!(!engine.backend().saw_reset, "new paint initializes its own pages");
            assert_eq!(engine.document().target_raster(target), Some(&raster));
        }
        for kind in 0..2 {
            let document = engine.document();
            let mut mask = CoverageSnapshot::reveal_all(document.artwork.coverage.next_handle(), [64; 2], [0; 2]);
            mask.source.default_coverage = 0.25;
            if kind == 1 {
                let descriptor = document.composition().color.coverage_descriptor();
                let tile = RasterTile::backed(TileBlob::encode(descriptor, &vec![97; descriptor.byte_len([256; 2]).unwrap()]).unwrap());
                mask.source.raster = RasterRevision::backed(RasterData {
                    tiles: [(TileKey { plane: RasterPlane::Mask, coordinate: [0, 0] }, tile)].into(),
                    ..Default::default()
                });
            }
            let coverage = RecordChange::insert(&document.artwork.coverage, mask.source.clone());
            let handle = coverage.handle;
            mask.use_.source = handle;
            let draft = layer_core::EffectInstance::new(layer_core::bundled_effect_catalog().get("exposure").unwrap().program());

            let effect = RecordChange::insert(&document.artwork.effects, EffectApplication::new(draft.program, draft.values, document.composition().size));
            let mut occurrence = Occurrence::new(OccurrenceContent::Effect(effect.handle), "Masked exposure");
            occurrence.mask = Some(mask.use_);
            let occurrence = RecordChange::insert(&document.artwork.occurrences, occurrence);
            let stack = document.composition().result;
            let mut entries = document.artwork.stacks.get(stack).unwrap().clone();
            entries.entries.insert(0, occurrence.handle);
            engine.apply_edit(Edit::Batch(vec![Edit::Coverage(coverage), Edit::Effect(effect), Edit::Occurrence(occurrence),
                Edit::Stack(RecordChange::replace(&document.artwork.stacks, stack, Some(entries)).unwrap())])).unwrap();
            engine.render_frame().unwrap();
            assert!(!engine.backend().saw_reset, "new mask initializes without restoring existing paint");
            assert_eq!(engine.document().target_raster(target), Some(&raster));
            assert_eq!(engine.document().artwork.coverage.get(handle), Some(&mask.source));
        }
        let handle = engine.document().artwork.coverage.iter().next().unwrap().0;
        for kind in 0..2 {
            let mut source = engine.document().artwork.coverage.get(handle).unwrap().clone();
            match kind {
                0 => source.domain = [128; 2],
                _ => source.default_coverage = 0.75,
            }
            engine.backend_mut().saw_reset = false;
            engine.apply_edit(Edit::Coverage(RecordChange::replace(&engine.document().artwork.coverage, handle, Some(source)).unwrap())).unwrap();
            engine.render_frame().unwrap();
            assert!(engine.backend().saw_reset, "changed mask initialization still replaces resident pages");
        }
    }

    #[test]
    fn mask_inspection_apply_undo_redo_recomposite_without_changing_checkpoint() {
        let (_, mut engine) = engine("mask inspection", 64, 64);
        let document = engine.document();
        let owner = document.working.occurrence.unwrap();
        let mut mask = layer_core::CoverageSnapshot::reveal_all(document.artwork.coverage.next_handle(), [64; 2], [0; 2]);
        let coverage = layer_core::RecordChange::insert(&document.artwork.coverage, mask.source);
        mask.use_.source = coverage.handle;
        let target = SourceTarget::Coverage(coverage.handle);
        let mut occurrence = document.artwork.occurrences.get(owner).unwrap().clone();
        occurrence.mask = Some(mask.use_);
        let occurrence = layer_core::RecordChange::replace(&document.artwork.occurrences, owner, Some(occurrence)).unwrap();
        engine.apply_edit(Edit::Batch(vec![Edit::Coverage(coverage), Edit::Occurrence(occurrence)])).unwrap();
        let mut working = engine.document().working.clone();
        working.target = Some(target);
        working.selection = Some(layer_core::Selection::full());
        engine.apply_edit(Edit::Working(working)).unwrap();
        engine.render_frame().unwrap();
        assert!(!engine.composite_all);
        let checkpoint = engine.editor.checkpoint();
        let mut working = engine.document().working.clone();
        working.inspect_mask = Some(owner);
        engine.apply_edit(Edit::Working(working)).unwrap();
        assert_eq!(engine.document().working.inspect_mask, Some(owner));
        assert!(engine.composite_all);
        assert_eq!(engine.editor.checkpoint(), checkpoint);
        engine.render_frame().unwrap();
        assert!(!engine.composite_all);
        assert!(engine.undo().unwrap());
        assert_eq!(engine.document().working.inspect_mask, None);
        assert!(engine.composite_all);
        assert_eq!(engine.editor.checkpoint(), checkpoint);
        engine.render_frame().unwrap();
        assert!(!engine.composite_all);
        assert!(engine.redo().unwrap());
        assert_eq!(engine.document().working.inspect_mask, Some(owner));
        assert!(engine.composite_all);
        assert_eq!(engine.editor.checkpoint(), checkpoint);
    }

    #[test]
    fn a_bake_retains_its_removed_occurrences_and_roots_until_it_has_run() {
        let (_, mut engine) = engine("bake", 1024, 768);
        let lower = engine.document().working.occurrence.unwrap();
        let (upper, _, insertion) = paint_insert(engine.document(), empty_paint(engine.document()), "Upper", 0);
        engine.apply_edit(Edit::Batch(insertion)).unwrap();
        engine.set_active_layer(upper).unwrap();
        engine.render_frame().unwrap();
        let before = engine.document().clone();
        let plan = engine.document().merge_plan(layer_core::MergeKind::Down).unwrap();
        let target = plan.target;
        engine.insert_with_operations(plan.edits, vec![(target, plan.operation)], None).unwrap();
        assert!(engine.composite_all, "the members' area is recomposited");
        assert!(engine.document().scene().occurrence(upper).is_none() && engine.document().scene().occurrence(lower).is_none());
        engine.render_frame().unwrap();
        assert_eq!(engine.backend().bake_members, [vec![upper, lower]], "the bake resolves both retired occurrences against its immutable scene");
        engine.render_frame().unwrap();
        assert!(engine.backend().bake_members.is_empty(), "released once the bake has run");
        assert!(engine.undo().unwrap());
        assert_authored_eq(&engine.document().artwork, &before.artwork);
    }

    #[test]
    fn large_operations_reserve_their_pages_and_erase_settles_material_state() {
        use layer_core::raster::{RasterPlane, TileBlob, TILE_SIZE};
        let [width, height] = [12288, 8192];
        let (_, mut engine) = engine("large erase", width, height);
        engine.render_frame().unwrap();
        let layer = engine.document().working.target.unwrap();
        let mut everything = layer_core::Selection::polygon(vec![
            Point { x: 0., y: 0. },
            Point { x: 1., y: 0. },
            Point { x: 1., y: 1. },
        ])
        .unwrap();
        everything.inverted = true;
        let op = erase(&mut engine, &everything);
        engine.append_raster_operation(layer, op).unwrap();
        let pages = u64::from(width.div_ceil(TILE_SIZE) * height.div_ceil(TILE_SIZE));
        let tile = TileBlob::max_compressed_len(RasterPlane::Color.descriptor(engine.document().composition().color)).unwrap() as u64;
        assert!(pages * tile > layer_core::raster::MAX_CAPTURE_BYTES);
        assert!(
            engine.retained_tiles().resident_bytes() as u64 >= pages * tile,
            "the pending pixels reserve every page they may write"
        );
        engine.render_frame().unwrap();

        let small = layer_core::Selection::polygon(vec![
            Point { x: 10., y: 10. },
            Point { x: 20., y: 10. },
            Point { x: 20., y: 20. },
        ])
        .unwrap();
        let op = erase(&mut engine, &small);
        engine.append_raster_operation(layer, op).unwrap();
        assert_eq!(engine.batches[0].damage, small.bounds(), "plain pixels erase only the selected pages");

        let mut document = Document::new(layer_core::authored::PortableId::random(), 512, 512, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        active_paint_mut(&mut document).raster = layer_core::raster::RasterRevision::backed(layer_core::raster::RasterData {
            watercolor: Some(layer_core::raster::RasterWatercolor { wet_edge: 0.5, burnt_edge: 0.2, edge_width: 2. }),
            ..Default::default()
        });
        let (_, mut engine) = engine_with(RecordingRenderer::default(), document, view(512, 512), TRANSFORM);
        let layer = engine.document().working.target.unwrap();
        let op = erase(&mut engine, &small);
        engine.append_raster_operation(layer, op).unwrap();
        assert_eq!(
            engine.batches[0].damage,
            Rect::from_extent([512, 512]),
            "watercolor settles across the whole layer before erasing"
        );
    }

    #[test]
    fn appended_raster_operations_are_incremental_and_undo_restores_revisions() {
        for kind in [
            layer_core::RasterOperationKind::Transform(layer_core::ImageTransform::affine(layer_core::Affine::translation(Point { x: 10., y: 4. }))),
            layer_core::RasterOperationKind::Gradient { texture: Default::default(),
                start: Point::default(),
                end: Point { x: 128.0, y: 0.0 },
                gradient: layer_core::GradientDefinition::new(vec![layer_core::GradientStop {position:0.,color:layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb,[1.,0.,0.,1.]).unwrap()},layer_core::GradientStop {position:1.,color:layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb,[0.,0.,1.,1.]).unwrap()}]),
                shape:layer_core::GradientShape::Linear, reverse:false, opacity:1.,
                alpha_locked: false,
            },
        ] {
            let (mut producer, mut engine) = engine("gradient", 128, 128);
            let id = engine.document().working.target.unwrap();
            engine.render_frame().unwrap();
            engine.backend.saw_reset = false;
            producer.push(event(1, PenPhase::Down, 20.0)).unwrap();
            producer.push(event(2, PenPhase::Up, 80.0)).unwrap();
            engine.render_frame().unwrap();
            let count = engine.backend.persistent_dabs;
            let coverage =
                layer_core::CoverageSnapshot::reveal_all(engine.allocate_coverage_handle(), engine.document().composition().size, [0; 2]);
            let op = layer_core::RasterOperation { placement: layer_core::Affine::IDENTITY, coverage, kind };
            engine.append_raster_operation(id, op).unwrap();
            assert!(engine.has_pending_document_edits());
            let operated = engine.document().target_raster(id).unwrap().identity();
            assert_eq!(
                engine.document().target_operations(id).unwrap()
                    .len(),
                1
            );
            assert!(matches!(
                engine.batches[0].kind,
                DabBatchKind::RasterOperation(0)
            ));
            engine.render_frame().unwrap();
            assert!(!engine.backend.saw_reset);
            assert_eq!(
                engine.backend.persistent_dabs, count,
                "must not replay old strokes when appending a raster operation"
            );
            assert!(!engine.has_pending_document_edits());
            engine.undo().unwrap();
            assert!(
                engine.document().target_operations(id).unwrap()
                    .is_empty()
            );
            engine.render_frame().unwrap();
            assert!(!engine.backend.saw_reset);
            engine.redo().unwrap();
            engine.render_frame().unwrap();
            assert_eq!(
                engine.document().target_raster(id).unwrap().identity(),
                operated
            );
            assert!(
                engine.document().target_operations(id).unwrap()
                    .is_empty()
            );
            assert_eq!(engine.backend.persistent_dabs, count);
        }
    }


    fn predicted_session(feedback: bool, forecast: Option<f32>, cancel: bool, rebuild: bool) -> Vec<layer_render::Dab> {
        let (mut input, mut engine) = engine("ordered", 256, 128);
        let mut b = layer_core::BrushSnapshot::default();
        b.stabilization.filter = layer_core::InputFilter::Ordered;
        b.stabilization.strength = 0.;
        b.shape.follow_direction = 1.;
        engine.set_brush(b).unwrap();
        engine.set_instant_feedback(InstantFeedbackConfig { enabled: feedback, ..Default::default() }).unwrap();
        engine.render_frame().unwrap();
        engine.backend.saw_reset = false;
        for (i, (micros, x)) in [(0,32.25),(4_000,57.25),(12_000,72.25),(80_000,72.25),(84_000,36.25)].into_iter().enumerate() {
            let phase = if i == 0 {PenPhase::Down} else {PenPhase::Move};
            let time = 1_000_000_000 + micros * 1000;
            let first_after_reset = rebuild && i == 3;
            if first_after_reset {
                engine.rebuild_all = true;
            }
            let submitted = engine.backend.persistent.len();
            input.push(PenEvent {timestamp_ns: time, ..event(i as u64 + 1,phase,x)}).unwrap();
            if let Some(px) = forecast.filter(|_| i == 2) {
                input.push(PenEvent {timestamp_ns: time + 8_000_000, flags: SampleFlags::PREDICTED, ..event(84,PenPhase::Move,px)}).unwrap();
            }
            assert_eq!(engine.backend.persistent.len(), submitted);
            engine.render_frame_for(time, time+8_000_000).unwrap();
            assert_eq!(engine.backend.saw_reset, first_after_reset);
            engine.backend.saw_reset = false;
            assert!(!engine.backend.persistent.is_empty() || !engine.backend.preview.is_empty(), "blank frame {i}");
        }
        input.push(PenEvent {timestamp_ns: 1_090_000_000, ..event(9,if cancel {PenPhase::Cancel} else {PenPhase::Up},36.25)}).unwrap();
        engine.render_frame_for(1_090_000_000,1_098_000_000).unwrap();
        assert!(!engine.has_active_stroke());
        assert!(engine.backend.preview.is_empty());
        if cancel {
            assert_eq!(engine.metrics.committed_strokes,0);
            assert!(!engine.undo().unwrap());
            return vec![];
        }
        let real = engine.completed_stroke.as_ref().unwrap();
        assert!(real.points.iter().all(|point|point.position.x <= 72.25));
        let mut replay=Vec::new();
        DabGenerator::generate(real,engine.document().composition().color.space,&mut replay);
        assert!(!replay.is_empty());
        assert!(engine.backend.persistent==replay, "live {} vs replay {}", engine.backend.persistent.len(),replay.len());
        replay
    }

    #[test]
    fn pen_without_tilt_retains_ungated_hue_variation() {
        let sample = |gate: bool, measured: bool| {
            let (mut input, mut engine) = engine("d3-hue-gate", 256, 128);
            let mut b = layer_core::BrushSnapshot::default();
            b.shape.amplitude_law = layer_core::AmplitudeLaw::OneSided;
            b.shape.count = 16;
            b.stabilization.filter = layer_core::InputFilter::Ordered;
            b.stabilization.strength = 0.;
            b.color_rgba_linear = [1., 0., 0., 1.];
            b.color_dynamics.stamp_hue_jitter = 0.25;
            let mut options = layer_core::BrushOptions::default();
            options.tilt_gates.insert(layer_core::TiltGateChannel::HueJitter,
                layer_core::TiltGate { enabled: gate, angle: Some(1.) });
            b.options = Some(Arc::new(options));
            engine.set_brush(b).unwrap();
            engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();
            engine.render_frame().unwrap();
            for (i, phase, x) in [(1, PenPhase::Down, 32.25), (5, PenPhase::Move, 74.25), (9, PenPhase::Up, 96.25)] {
                let mut p = event(i, phase, x);
                assert_eq!(p.tool, ToolKind::Pen);
                assert_eq!(p.tilt_radians, [0.; 2]);
                if measured { p.flags = SampleFlags(p.flags.0 | SampleFlags::MEASURED_TILT.0); }
                input.push(p).unwrap();
                engine.render_frame().unwrap();
            }
            let dabs = &engine.backend.persistent;
            assert!(dabs.len() >= 16);
            let peak = dabs.iter().map(|d| {
                let [_, g, b, _] = d.color_rgba_linear;
                let enc = |v| layer_core::color::RgbSpace::Srgb.encode(f64::from(v));
                (enc(g) - enc(b)).abs() / 6.
            }).fold(0.0_f64, f64::max);
            eprintln!("gate {gate}, measured {measured}, {} dabs, peak {peak} turns", dabs.len());
            peak
        };
        let open = sample(false, false);
        let upright = sample(true, true);
        let unknown = sample(true, false);
        assert!(open > 0.05);
        assert!(upright <= 0.125 / 1024. + 1e-5);
        assert!(unknown > 0.05);
    }

    #[test]
    fn unmeasured_tilt_direct_offset_replay_and_rebuild() {
        let run = |measured: bool| {
            let (mut input, mut engine) = engine("d3-tilt-direct", 256, 128);
            let mut b = layer_core::BrushSnapshot::default();
            b.shape.amplitude_law = layer_core::AmplitudeLaw::OneSided;
            b.stabilization.filter = layer_core::InputFilter::Ordered;
            b.stabilization.strength = 0.;
            b.color_rgba_linear = [1., 0., 0., 1.];
            b.mappings = Arc::from([layer_core::BrushMapping {
                sensor: layer_core::BrushSensor::TiltMagnitude,
                target: layer_core::BrushTarget::Hue,
                combine: layer_core::BrushCombine::Add,
                input_min: 0.0,
                input_max: 1.0,
                output_scale: 0.5,
                output_bias: 0.0,
                curve: layer_core::BrushCurve::LINEAR, rule: None,
            }]);
            let mut options = layer_core::BrushOptions::default();
            options.tilt_gates.insert(
                layer_core::TiltGateChannel::Hue,
                layer_core::TiltGate { enabled: false, angle: Some(1.0) },
            );
            b.options = Some(Arc::new(options));
            engine.set_brush(b).unwrap();
            engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();
            engine.render_frame().unwrap();
            for (i, phase, x) in [(1, PenPhase::Down, 32.25), (5, PenPhase::Move, 74.25), (9, PenPhase::Up, 96.25)] {
                let mut p = event(i, phase, x);
                if measured { p.flags = SampleFlags(p.flags.0 | SampleFlags::MEASURED_TILT.0); }
                input.push(p).unwrap();
                engine.render_frame().unwrap();
            }
            let live = engine.backend.persistent.clone();
            let stroke = engine.completed_stroke.as_ref().unwrap().clone();
            assert_eq!(stroke.ordered_context.unwrap().tilt_measured, measured);
            let mut replayed = Vec::new();
            crate::DabGenerator::generate(&stroke, layer_core::color::RgbSpace::Srgb, &mut replayed);
            assert_eq!(replayed, live);
            let job = crate::live_edit::LiveEditDabJob {
                id: 1,
                target_generation: 1,
                is_settle: true,
                stroke: Arc::new((*stroke).clone()),
                live_holds: Arc::from([]),
                seed_stroke_id: stroke.id,
                brush: stroke.brush.clone(),
                space: layer_core::color::RgbSpace::Srgb,
                max_dabs: 100_000,
            };
            let rebuilt = crate::live_edit::LiveEditDabJob::decode_reply(
                crate::live_edit::live_edit_dabs_worker_job(job.encode_request().unwrap()),
            ).0.unwrap().0;
            assert_eq!(rebuilt, live);
            let enc = |v| layer_core::color::RgbSpace::Srgb.encode(f64::from(v));
            let [_, g, bl, _] = live[0].color_rgba_linear;
            (enc(g) - enc(bl)).abs() / 6.0
        };
        assert_eq!(run(false), 0.0);
        assert!((run(true) - 0.5 / 1024.0).abs() < 1e-5);
    }

    #[test]
    fn lift_replaces_predictions() {
        let clean=predicted_session(false,None,false,false);
        for f in [None,Some(150.25),Some(14.25)] {
            assert!(clean==predicted_session(true,f,false,false), "{f:?}");
        }
    }

    #[test]
    fn rebuild_after_prediction_preserves_the_real_stroke() {
        let clean = predicted_session(false, None, false, false);
        for forecast in [Some(150.25), Some(14.25)] {
            let restored = predicted_session(true, forecast, false, true);
            assert!(clean == restored, "rebuilt {} vs clean {}", restored.len(), clean.len());
        }
    }

    #[test]
    fn cancel_removes_the_real_and_forecast_tail() {
        for feedback in [false,true] {
            predicted_session(feedback,Some(150.25),true,false);
        }
    }

    fn ordered_first_group_session(
        brush: layer_core::BrushSnapshot,
        xs: [(u64, f32); 5],
        end_x: f32,
        feedback: bool,
        forecast: Option<f32>,
        cancel: bool,
        rebuild: bool,
    ) -> Vec<layer_render::Dab> {
        let (mut input, mut engine) = engine("ordered-first-group", 256, 128);
        engine.set_brush(brush).unwrap();
        engine.set_instant_feedback(InstantFeedbackConfig { enabled: feedback, ..Default::default() }).unwrap();
        engine.render_frame().unwrap();
        engine.backend.saw_reset = false;
        for (i, (micros, x)) in xs.into_iter().enumerate() {
            let phase = if i == 0 { PenPhase::Down } else { PenPhase::Move };
            let time = 1_000_000_000 + micros * 1000;
            let first_after_reset = rebuild && i == 3;
            if first_after_reset {
                engine.rebuild_all = true;
            }
            let submitted = engine.backend.persistent.len();
            input.push(PenEvent { timestamp_ns: time, ..event(i as u64 + 1, phase, x) }).unwrap();
            if let Some(px) = forecast.filter(|_| i == 2) {
                input.push(PenEvent {
                    timestamp_ns: time + 8_000_000,
                    flags: SampleFlags::PREDICTED,
                    ..event(84, PenPhase::Move, px)
                }).unwrap();
            }
            assert_eq!(engine.backend.persistent.len(), submitted);
            engine.render_frame_for(time, time + 8_000_000).unwrap();
            assert_eq!(engine.backend.saw_reset, first_after_reset);
            engine.backend.saw_reset = false;
            assert!(!engine.backend.persistent.is_empty() || !engine.backend.preview.is_empty(), "blank frame {i}");
        }
        input.push(PenEvent {
            timestamp_ns: 1_090_000_000,
            ..event(9, if cancel { PenPhase::Cancel } else { PenPhase::Up }, end_x)
        }).unwrap();
        engine.render_frame_for(1_090_000_000, 1_098_000_000).unwrap();
        assert!(!engine.has_active_stroke());
        assert!(engine.backend.preview.is_empty());
        if cancel {
            assert_eq!(engine.metrics.committed_strokes, 0);
            assert!(!engine.undo().unwrap());
            return vec![];
        }
        let real = engine.completed_stroke.as_ref().unwrap();
        let mut replay = Vec::new();
        DabGenerator::generate(real, engine.document().composition().color.space, &mut replay);
        assert!(!replay.is_empty());
        assert_eq!(engine.backend.persistent, replay);
        replay
    }

    #[test]
    fn ordered_simultaneous_first_group_direction_matches_replay() {
        let mut brush = layer_core::BrushSnapshot::default();
        brush.stabilization.filter = layer_core::InputFilter::Ordered;
        brush.stabilization.strength = 0.;
        brush.shape.follow_direction = 1.;
        brush.shape.angle_law = layer_core::AngleLaw::Simultaneous;
        let xs = [(0, 32.25), (4_000, 57.25), (12_000, 72.25), (80_000, 72.25), (84_000, 36.25)];
        let clean = ordered_first_group_session(brush.clone(), xs, 36.25, false, None, false, false);
        assert!((clean[0].rotation[0] - 1.0).abs() < 1e-4 && clean[0].rotation[1].abs() < 1e-4);
        for (feedback, forecast, rebuild) in [
            (true, None, false),
            (true, Some(150.25), false),
            (true, Some(14.25), false),
            (true, Some(150.25), true),
            (true, Some(14.25), true),
            (false, None, true),
        ] {
            let run = ordered_first_group_session(brush.clone(), xs, 36.25, feedback, forecast, false, rebuild);
            assert_eq!(clean, run);
        }
        for feedback in [false, true] {
            ordered_first_group_session(brush.clone(), xs, 36.25, feedback, Some(150.25), true, false);
        }
    }

    #[test]
    fn ordered_gated_count_tap_commits_single_copy_live_and_on_replay() {
        let mut brush = layer_core::BrushSnapshot::default();
        brush.stabilization.filter = layer_core::InputFilter::Ordered;
        brush.stabilization.strength = 0.;
        brush.shape.count = 16;
        brush.shape.count_law = layer_core::CountLaw::GatedExcess;
        brush.shape.angle_law = layer_core::AngleLaw::Simultaneous;
        let xs = [(0, 32.25), (4_000, 32.25), (12_000, 32.25), (80_000, 32.25), (84_000, 32.25)];
        let clean = ordered_first_group_session(brush.clone(), xs, 32.25, false, None, false, false);
        assert_eq!(clean.len(), 1);
        for (feedback, forecast, rebuild) in [
            (true, None, false),
            (true, Some(150.25), false),
            (true, Some(14.25), false),
            (true, Some(150.25), true),
            (true, Some(14.25), true),
            (false, None, true),
        ] {
            let run = ordered_first_group_session(brush.clone(), xs, 32.25, feedback, forecast, false, rebuild);
            assert_eq!(clean, run);
        }
        for feedback in [false, true] {
            ordered_first_group_session(brush.clone(), xs, 32.25, feedback, Some(150.25), true, false);
        }
    }

    #[test]
    fn ordered_opacity_admission_handles_zero_flow_recursive_and_true_zero() {
        let stroke = |mut brush: layer_core::BrushSnapshot| {
            let (mut input, mut engine) = engine("d2-admission", 128, 128);
            brush.color_rgba_linear = [0.5, 0.2, 0.1, 1.0];
            engine.set_paint_color(
                layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.5, 0.2, 0.1, 1.0]).unwrap(),
            );
            engine.set_brush(brush).unwrap();
            engine.render_frame().unwrap();
            input.push(event(1, PenPhase::Down, 32.25)).unwrap();
            engine.render_frame().unwrap();
            input.push(event(2, PenPhase::Up, 32.25)).unwrap();
            engine.render_frame().unwrap();
            (!engine.backend.persistent.is_empty(), !engine.used_colors.is_empty())
        };
        let mut zero_flow = layer_core::BrushSnapshot::default();
        zero_flow.shape.amplitude_law = layer_core::AmplitudeLaw::OneSided;
        zero_flow.flow = 0.0;
        zero_flow.bounds.minimum_opacity = 0.4;
        zero_flow.bounds.maximum_opacity = 0.8;
        assert_eq!(stroke(zero_flow), (true, true));

        let mut recursive = layer_core::BrushSnapshot::default();
        recursive.shape.amplitude_law = layer_core::AmplitudeLaw::OneSided;
        recursive.bounds.minimum_opacity = 0.8;
        recursive.bounds.maximum_opacity = 0.0;
        recursive.opacity = 1.0;
        recursive.flow = 0.5_f32.powf(2.5);
        recursive.options = Some(Arc::new(layer_core::BrushOptions {
            recursive_mixing: true, ..Default::default()
        }));
        assert_eq!(stroke(recursive), (true, true));

        let mut true_zero = layer_core::BrushSnapshot::default();
        true_zero.shape.amplitude_law = layer_core::AmplitudeLaw::OneSided;
        true_zero.opacity = 0.0;
        assert_eq!(stroke(true_zero), (false, false));

        let legacy_zero = layer_core::BrushSnapshot { flow: 0.0, ..Default::default() };
        assert_eq!(stroke(legacy_zero), (false, false));
    }

    #[test]
    fn captured_rapid_lifts_match_replay_without_repainting_the_committed_prefix() {
        let rows: Vec<Vec<f32>> = include_str!("../tests/fixtures/wacom-rapid-lift.csv")
            .lines()
            .skip(1)
            .map(|line| line.split(',').map(|v| v.parse().unwrap()).collect())
            .collect();
        for capture in 0..5 {
            let samples: Vec<_> = rows.iter().filter(|r| r[0] as usize == capture).collect();
            let mut reference = None;
            for feedback in [false, true] {
                for cadence in [1, 4, 64] {
                    let (mut input, mut engine) = engine("rapid lift", 1024, 512);
                    let mut brush = default_brush(DefaultBrushPreset::GPen);
                    brush.diameter = samples[0][6];
                    brush.stabilization.strength = 0.;
                    engine.set_brush(brush).unwrap();
                    engine
                        .set_instant_feedback(InstantFeedbackConfig {
                            enabled: feedback,
                            ..Default::default()
                        })
                        .unwrap();
                    engine.render_frame().unwrap();
                    engine.backend.saw_reset = false;
                    let mut before_up = None;
                    for (i, row) in samples.iter().enumerate() {
                        let phase = if i == 0 {
                            PenPhase::Down
                        } else if i + 1 == samples.len() {
                            PenPhase::Up
                        } else {
                            PenPhase::Move
                        };
                        input
                            .push(PenEvent {
                                timestamp_ns: 1_000_000_000 + row[5] as u64 * 1000,
                                surface_position: Point {
                                    x: row[2],
                                    y: row[3],
                                },
                                pressure: row[4],
                                ..event(i as u64 + 1, phase, row[2])
                            })
                            .unwrap();
                        if (i + 1) % cadence == 0 || i + 1 == samples.len() {
                            engine.render_frame().unwrap();
                        }
                        if cadence == 1 && i + 2 == samples.len() {
                            let mut visible = engine.backend.persistent.clone();
                            visible.extend_from_slice(&engine.backend.preview);
                            before_up = Some(visible);
                        }
                    }
                    let stroke = engine.completed_stroke.as_ref().unwrap();
                    assert_eq!(stroke.points.len(), samples.len());
                    for (point, row) in stroke.points.iter().zip(&samples) {
                        assert_eq!(point.pressure, row[4], "raw pressure must survive release");
                    }
                    let mut replay = Vec::new();
                    DabGenerator::generate(stroke, engine.document().composition().color.space, &mut replay);
                    assert_eq!(
                        engine.backend.persistent, replay,
                        "capture={capture}, cadence={cadence}, feedback={feedback}"
                    );
                    assert_eq!(
                        replay.last().unwrap().center,
                        stroke.points.last().unwrap().position
                    );
                    assert!(replay.last().unwrap().contact[0] > 0.);
                    if !feedback
                        && let Some(preview) = before_up
                    {
                        assert_eq!(preview, replay, "preview capture={capture}");
                    }
                    if let Some(reference) = &reference {
                        assert_eq!(&replay, reference);
                    } else {
                        reference = Some(replay);
                    }
                    assert!(
                        !engine.backend.saw_reset,
                        "ordinary release must not repaint the stroke"
                    );
                    assert!(engine.backend.preview.is_empty());
                    if !feedback {
                        assert_eq!(engine.metrics.engine_prediction_frames, 0);
                    }
                    let raster = active_paint(engine.document()).raster.identity();
                    assert!(engine.undo().unwrap());
                    assert!(active_paint(engine.document()).raster.is_empty());
                    assert!(!engine.undo().unwrap());
                    assert!(engine.redo().unwrap());
                    assert_eq!(active_paint(engine.document()).raster.identity(), raster);
                }
            }
        }
    }

    #[test]
    fn cancellation_needs_no_release_tail_for_any_tool() {
        for tool in [
            ToolKind::Pen,
            ToolKind::Mouse,
            ToolKind::Finger,
            ToolKind::Eraser,
        ] {
            let (mut input, mut engine) = engine("release tools", 128, 128);
            let mut brush = default_brush(DefaultBrushPreset::GPen);
            brush.stabilization.strength = 0.;
            engine
                .set_brush(brush)
                .unwrap();
            engine
                .set_instant_feedback(InstantFeedbackConfig {
                    enabled: false,
                    ..Default::default()
                })
                .unwrap();
            engine.render_frame().unwrap();
            for (i, phase) in [PenPhase::Down, PenPhase::Move].into_iter().enumerate() {
                input
                    .push(PenEvent {
                        tool,
                        ..event(i as u64 + 1, phase, 16. + i as f32 * 20.)
                    })
                    .unwrap();
                engine.render_frame().unwrap();
            }
            assert!(!engine.active_stroke.as_ref().unwrap().feedback.enabled);
            assert!(engine.backend.preview.is_empty());
            input
                .push(PenEvent {
                    tool,
                    ..event(3, PenPhase::Cancel, 36.)
                })
                .unwrap();
            engine.render_frame().unwrap();
            assert!(!engine.has_active_stroke());
            assert!(engine.backend.preview.is_empty());
            assert_eq!(engine.metrics.committed_strokes, 0);
            assert!(!engine.undo().unwrap());
        }
    }

    #[test]
    fn native_color_dynamics_match_cursor_corrections_recovery_and_next_contact() {
        use layer_core::color::{DocumentColor, SampleDepth, RgbSpace};
        use layer_core::{BrushCombine, BrushCurve, BrushMapping, BrushSensor, BrushTarget};
        for space in RgbSpace::ALL {
            let mut depths = Vec::new();
            for depth in [SampleDepth::U8, SampleDepth::U16] {
                let color = DocumentColor { space, depth };
                let mut variants = Vec::new();
                for recover in [false, true] {
                    for correct_after_up in [false, true] {
                        let mut document = Document::new(layer_core::authored::PortableId::random(), 128, 128, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
                        composition_mut(&mut document).color = color;
                        let (mut input, mut engine) = engine_with(
                            RecordingRenderer {
                                color,
                                ..Default::default()
                            },
                            document,
                            view(128, 128),
                            TRANSFORM,
                        );
                        let mut brush = BrushSnapshot {
                            color_rgba_linear: [0.8, 0.15, 0.31, 0.37],
                            mappings: [BrushMapping {
                                sensor: BrushSensor::Pressure,
                                target: BrushTarget::Hue,
                                combine: BrushCombine::Replace,
                                input_min: 0.,
                                input_max: 1.,
                                output_scale: 0.2,
                                output_bias: 0.1,
                                curve: BrushCurve::LINEAR, rule: None,
                            }]
                            .into(),
                            ..Default::default()
                        };
                        brush.color_dynamics.stamp_hue_jitter = 0.15;
                        brush.color_dynamics.stroke_saturation_jitter = 0.12;
                        brush.color_dynamics.stamp_secondary_jitter = 0.3;
                        brush.shape.count = 3;
                        engine.set_brush(brush.clone()).unwrap();
                        engine.render_frame().unwrap();
                        let down = event(1, PenPhase::Down, 8.);
                        // The host may reuse the same hover state across documents.
                        let mut hover = DabGenerator::default();
                        let actual = engine.cursor_contacts(down, &mut hover, down.timestamp_ns);
                        let mut expected_hover = DabGenerator::new(space);
                        expected_hover.cursor_seed(engine.document().next_stroke_id(), &brush);
                        let expected = expected_hover.cursor_contacts(
                            layer_core::StrokePoint {
                                position: down.surface_position,
                                pressure: 1.,
                                tilt: [0.; 2],
                                twist: 0.,
                                elapsed_micros: 0,
                            },
                            &brush,
                        );
                        assert_eq!(actual, expected);
                        let mut estimated = down;
                        estimated.pressure = 0.3;
                        estimated.flags = SampleFlags::ESTIMATED;
                        input.push(estimated).unwrap();
                        input.push(event(2, PenPhase::Move, 32.)).unwrap();
                        engine.render_frame_at(2_000_000).unwrap();
                        if recover {
                            engine
                                .replace_backend(RecordingRenderer {
                                    color,
                                    ..Default::default()
                                })
                                .unwrap();
                            engine.render_frame_at(2_000_000).unwrap();
                        }
                        let mut correction = down;
                        correction.flags = SampleFlags::CORRECTION;
                        let up = event(3, PenPhase::Up, 64.);
                        for e in if correct_after_up {
                            [up, correction]
                        } else {
                            [correction, up]
                        } {
                            input.push(e).unwrap();
                            engine.render_frame_at(3_000_000).unwrap();
                        }
                        engine.render_frame().unwrap();
                        let stroke = engine.completed_stroke.as_ref().unwrap();
                        assert_eq!(stroke.points[0].pressure, stroke.points[1].pressure, "the update reaches the uncommitted sample");
                        let mut expected = Vec::new();
                        DabGenerator::generate(stroke, space, &mut expected);
                        assert_eq!(
                            engine.backend().persistent,
                            expected,
                            "{color:?}, recover {recover}, late {correct_after_up}"
                        );
                        variants.push(expected);
                        assert_eq!(engine.metrics().committed_strokes, 1);
                        assert!(engine.undo().unwrap());
                        engine.render_frame().unwrap();
                        assert!(!engine.can_undo());
                        // Undo/reset does not reset document color for the next contact.
                        // The recorder logs submitted dabs, not raster restoration.
                        engine.backend_mut().persistent.clear();
                        input.push(event(5, PenPhase::Down, 16.)).unwrap();
                        input.push(event(6, PenPhase::Up, 48.)).unwrap();
                        engine.render_frame().unwrap();
                        let mut expected = Vec::new();
                        DabGenerator::generate(
                            engine.completed_stroke.as_ref().unwrap(),
                            space,
                            &mut expected,
                        );
                        assert_eq!(engine.backend().persistent, expected);
                    }
                }
                assert!(variants.windows(2).all(|pair| pair[0] == pair[1]));
                depths.push(variants.remove(0));
            }
            assert_eq!(
                depths[0], depths[1],
                "depth never changes dab color arithmetic"
            );
        }
    }

    #[test]
    fn native_document_adoption_and_recovery_require_matching_renderer_interpretation() {
        use layer_core::color::{DocumentColor, SampleDepth, RgbSpace};
        for space in RgbSpace::ALL {
            for depth in [SampleDepth::U8, SampleDepth::U16] {
                let color = DocumentColor { space, depth };
                let mut document = Document::new(layer_core::authored::PortableId::random(), 64, 64, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
                composition_mut(&mut document).color = color;
                if color != Default::default() {
                    let (_, consumer) = input_queue(8);
                    let result = CanvasEngine::new(
                        RecordingRenderer {
                            fail_resize: true,
                            ..Default::default()
                        },
                        document.clone(),
                        consumer,
                        view(64, 64),
                        ViewTransform::IDENTITY,
                    );
                    assert!(
                        matches!(result, Err(EngineError::Document(_))),
                        "color mismatch must fail before resize"
                    );
                }
                let (mut input, mut engine) = engine_with(
                    RecordingRenderer {
                        color,
                        ..Default::default()
                    },
                    document,
                    view(64, 64),
                    TRANSFORM,
                );
                engine.render_frame().unwrap();
                input.push(event(1, PenPhase::Down, 8.)).unwrap();
                input.push(event(2, PenPhase::Up, 24.)).unwrap();
                let wrong = DocumentColor {
                    space,
                    depth: if depth == SampleDepth::U8 {
                        SampleDepth::U16
                    } else {
                        SampleDepth::U8
                    },
                };
                let before = engine.checkpoint();
                assert!(matches!(
                    engine.replace_backend(RecordingRenderer {
                        color: wrong,
                        fail_resize: true,
                        ..Default::default()
                    }),
                    Err(EngineError::Document(_))
                ));
                assert_eq!(engine.document().composition().color, color);
                assert_eq!(engine.backend().color, color);
                assert_eq!(engine.checkpoint(), before);
                assert_eq!(engine.metrics().input_events, 0);
                engine.render_frame().unwrap();
                assert_eq!(engine.metrics().input_events, 2);
                engine
                    .replace_backend(RecordingRenderer {
                        color,
                        ..Default::default()
                    })
                    .unwrap();
                assert_eq!(engine.document().composition().color, color);
            }
        }
    }

    #[test]
    fn color_edits_and_history_reject_an_unprepared_renderer_without_consuming_input() {
        use layer_core::color::{DocumentColor, SampleDepth, RgbSpace};
        let (mut input, mut engine) = engine("color edit", 64, 64);
        engine.render_frame().unwrap();
        let original = engine.document().clone();
        let color = DocumentColor { space: RgbSpace::ProPhoto, depth: SampleDepth::U16 };
        let edit = color_edit(&original, color);
        input.push(event(1, PenPhase::Down, 8.)).unwrap();
        input.push(event(2, PenPhase::Up, 24.)).unwrap();
        for edit in [edit.clone(), Edit::Batch(vec![edit.clone()])] {
            assert!(engine.preview_edit(edit.clone()).unwrap_err().to_string().contains("matching renderer"));
            assert!(engine.apply_edit(edit).unwrap_err().to_string().contains("matching renderer"));
            assert_eq!(engine.document(), &original);
            assert_eq!(engine.checkpoint(), 0);
            assert_eq!(engine.metrics().input_events, 0);
        }
        // Arrange a valid model color history to check both direction guards.
        engine.editor.perform(edit).unwrap();
        engine.backend.color = color;
        let converted = engine.document().clone();
        let checkpoint = engine.checkpoint();
        assert!(engine.undo().unwrap_err().to_string().contains("matching renderer"));
        assert_eq!(engine.document(), &converted);
        assert_eq!(engine.checkpoint(), checkpoint);
        engine.editor.undo().unwrap();
        engine.backend.color = original.composition().color;
        let restored = engine.document().clone();
        assert!(engine.redo().unwrap_err().to_string().contains("matching renderer"));
        assert_eq!(engine.document(), &restored);
        assert_eq!(engine.checkpoint(), 0);
        assert_eq!(engine.metrics().input_events, 0);
        engine.render_frame().unwrap();
        assert_eq!(engine.metrics().input_events, 2);
    }

    #[test]
    fn prepared_color_and_history_publish_together_and_reject_failure_or_staleness() {
        use layer_core::{ColorTransition, color::{DocumentColor, SampleDepth, RgbSpace}};
        let (_, mut engine) = engine("atomic color", 64, 64);
        engine.render_frame().unwrap();
        let original = engine.document().clone();
        let old_brush = engine.brush().clone();
        let target = DocumentColor { space: RgbSpace::ProPhoto, depth: SampleDepth::U16 };
        let prepare = |engine: &CanvasEngine<RecordingRenderer>| engine.prepare_color_transition(ColorTransition::Apply {
            edit: Box::new(color_edit(engine.document(), target)),
        }).unwrap();
        for fail in [false, true] {
            let prepared = prepare(&engine);
            engine.backend.fail_color_adoption = fail;
            let error = engine.commit_color_transition(prepared).unwrap_err();
            assert_eq!(matches!(error, EngineError::Backend(_)), fail);
            assert_eq!(engine.document(), &original);
            assert_eq!(engine.checkpoint(), 0);
            assert!(!engine.can_undo());
            assert_eq!(engine.backend.color, original.composition().color);
            assert_eq!(engine.brush(), &old_brush);
        }
        engine.backend.fail_color_adoption = false;
        let stale = prepare(&engine);
        engine.set_layer_opacity(original.working.occurrence.unwrap(), 0.5).unwrap();
        let changed = engine.document().clone();
        let adoptions = engine.backend.color_adoptions;
        engine.backend.prepared_color = Some(target);
        assert!(engine.commit_color_transition(stale).unwrap_err().to_string().contains("changed during"));
        assert_eq!(engine.document(), &changed);
        assert_eq!(engine.backend.color_adoptions, adoptions);
        assert_eq!(engine.backend.color, original.composition().color);
        let before_color_checkpoint = engine.checkpoint();
        let prepared = prepare(&engine);
        let expected = prepared.document().clone();
        engine.commit_color_transition(prepared).unwrap();
        assert_eq!(engine.document(), &expected);
        assert_eq!(engine.backend.color, target);
        let after_color_checkpoint = engine.checkpoint();
        assert_eq!(engine.history_color(false), original.composition().color);
        engine.render_frame().unwrap();
        assert!(engine.backend.saw_reset);
        for _ in 0..3 {
            let prepared = engine.prepare_color_transition(ColorTransition::Undo).unwrap();
            engine.backend.prepared_color = Some(original.composition().color);
            engine.commit_color_transition(prepared).unwrap();
            assert_eq!(engine.document().composition().color, original.composition().color);
            assert_eq!(engine.backend.color, original.composition().color);
            assert_authored_eq(&engine.document().artwork, &changed.artwork);
            assert_eq!(engine.checkpoint(), before_color_checkpoint);
            let prepared = engine.prepare_color_transition(ColorTransition::Redo).unwrap();
            engine.backend.prepared_color = Some(target);
            engine.commit_color_transition(prepared).unwrap();
            assert_eq!(engine.document().composition().color, target);
            assert_eq!(engine.backend.color, target);
            assert_authored_eq(&engine.document().artwork, &expected.artwork);
            assert_eq!(engine.checkpoint(), after_color_checkpoint);
        }
    }

    #[test]
    fn prepared_color_does_not_consume_queued_input_or_overflow_tool_coordinates() {
        use layer_core::{ColorTransition, color::{DocumentColor, SampleDepth, RgbSpace}};
        let mut document = Document::new(layer_core::authored::PortableId::random(), 64, 64, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        composition_mut(&mut document).color = DocumentColor { space: RgbSpace::ProPhoto, depth: SampleDepth::U16 };
        let (mut input, mut engine) = engine_with(
            RecordingRenderer { color: document.composition().color, ..Default::default() }, document,
            view(64, 64), TRANSFORM,
        );
        engine.render_frame().unwrap();
        let target = DocumentColor::default();
        let prepare = |engine: &CanvasEngine<RecordingRenderer>| engine.prepare_color_transition(ColorTransition::Apply {
            edit: Box::new(color_edit(engine.document(), target)),
        }).unwrap();
        let mut brush = engine.configured_brush().clone();
        brush.color_rgba_linear = [f32::MAX, 0., 0., 1.];
        engine.set_brush(brush).unwrap();
        let prepared = prepare(&engine);
        let before = engine.document().clone();
        engine.backend.prepared_color = Some(target);
        assert!(matches!(engine.commit_color_transition(prepared), Err(EngineError::Document(DocumentError::InvalidBrush(_)))));
        assert_eq!(engine.document(), &before);
        assert_eq!(engine.backend.color_adoptions, 0);
        engine.set_brush(default_brush(DefaultBrushPreset::GPen)).unwrap();
        let prepared = prepare(&engine);
        input.push(event(1, PenPhase::Down, 8.)).unwrap();
        assert!(engine.commit_color_transition(prepared).unwrap_err().to_string().contains("current canvas operation"));
        assert_eq!(engine.document(), &before);
        assert_eq!(engine.backend.color_adoptions, 0);
        assert_eq!(engine.metrics().input_events, 0);
        engine.render_frame().unwrap();
        assert_eq!(engine.metrics().input_events, 1);
        assert!(engine.has_active_stroke());
        assert!(engine.prepare_color_transition(ColorTransition::Apply {
            edit: Box::new(color_edit(engine.document(), target)),
        }).is_err());
    }

    #[test]
    fn preparation_pending_retains_the_prepared_stroke_and_up_until_one_submission() {
        let (mut input, mut engine) = engine("pending submission", 64, 64);
        engine.set_brush(default_brush(DefaultBrushPreset::GPen)).unwrap();
        engine.render_frame().unwrap();
        let frames = engine.metrics().frames;
        engine.backend_mut().pending_preparation = true;
        input.push(event(1, PenPhase::Down, 8.)).unwrap();
        input.push(event(2, PenPhase::Up, 24.)).unwrap();
        engine.render_frame().unwrap();
        assert!(engine.pending_frame.is_some());
        assert!(!engine.dabs.is_empty() && !engine.batches.is_empty());
        assert_eq!(engine.backend().persistent_dabs, 0);
        assert_eq!(engine.metrics().frames, frames);
        assert!(active_paint(engine.document()).raster.try_data().is_none());
        let dabs = engine.dabs.clone();
        let batches = engine.batches.len();
        input.push(event(3, PenPhase::Down, 32.)).unwrap();
        engine.render_frame().unwrap();
        assert!(engine.pending_frame.is_none());
        assert!(engine.dabs.is_empty() && engine.batches.is_empty());
        assert_eq!(engine.metrics().input_events, 2);
        assert_eq!(engine.metrics().frames, frames + 1);
        assert_eq!(engine.backend().persistent, dabs);
        assert_eq!(engine.backend().persistent_batches.len(), batches);
        assert!(active_paint(engine.document()).raster.host_backed());
        assert!(!engine.has_active_stroke());
        assert_eq!(engine.metrics().committed_strokes, 1);
    }

    #[test]
    fn pending_restore_retains_one_prepared_frame_without_consuming_the_next_contact() {
        let (mut input, mut engine) = engine("deferred frame", 64, 64);
        engine.set_brush(default_brush(DefaultBrushPreset::GPen)).unwrap();
        engine.render_frame().unwrap();
        let frames = engine.metrics().frames;
        engine.backend_mut().restore_blocked = true;
        input.push(event(1, PenPhase::Down, 8.)).unwrap();
        input.push(event(2, PenPhase::Up, 24.)).unwrap();
        engine.render_frame().unwrap();
        assert_eq!(engine.metrics().input_events, 2);
        assert_eq!(engine.metrics().frames, frames);
        assert!(engine.has_pending_document_edits());
        assert!(active_paint(engine.document()).raster.try_data().is_none());
        assert!(engine.can_undo());
        assert!(engine.raster_backing_pending());
        assert!(engine.undo().is_err());
        input.push(event(3, PenPhase::Down, 32.)).unwrap();
        input.push(event(4, PenPhase::Up, 48.)).unwrap();
        engine.render_frame().unwrap();
        assert_eq!(engine.metrics().input_events, 2);
        assert_eq!(engine.backend().persistent_dabs, 0);
        assert!(
            engine
                .replace_backend(RecordingRenderer::default())
                .is_err()
        );
        assert!(
            engine.backend().restore_blocked,
            "a prepared frame keeps its owning renderer"
        );
        assert_eq!(engine.metrics().input_events, 2);
        engine.backend_mut().restore_blocked = false;
        engine.render_frame().unwrap();
        assert_eq!(engine.metrics().frames, frames + 1);
        assert_eq!(engine.metrics().input_events, 2);
        assert!(active_paint(engine.document()).raster.host_backed());
        assert!(engine.backend().persistent_dabs > 0);
        assert!(engine.can_undo());
        engine.render_frame().unwrap();
        assert_eq!(engine.metrics().input_events, 4);
        assert_eq!(engine.metrics().committed_strokes, 2);
        assert!(engine.undo().unwrap());
        assert!(engine.undo().unwrap());
        assert!(!engine.undo().unwrap());
    }

    #[test]
    fn capture_backpressure_allows_live_moves_and_defers_only_the_commit_boundary() {
        let (mut input, mut engine) = engine("backpressure", 64, 64);
        engine.set_brush(BrushSnapshot { mappings: std::sync::Arc::from([]), ..Default::default() }).unwrap();
        engine.render_frame().unwrap();
        engine.backend_mut().capture_blocked = true;
        for (sequence, phase, x) in [
            (1, PenPhase::Down, 8.),
            (2, PenPhase::Move, 16.),
            (3, PenPhase::Up, 24.),
        ] {
            input.push(event(sequence, phase, x)).unwrap();
        }
        engine.render_frame_for(10_000_000, 18_000_000).unwrap();
        assert_eq!(engine.metrics().input_events, 2);
        assert!(engine.backend().persistent_dabs > 0);
        assert!(engine.has_active_stroke() && engine.has_pending_input());
        assert_eq!(engine.metrics().committed_strokes, 0);
        assert!(active_paint(engine.document()).raster.is_empty());
        let frames = engine.metrics().frames;
        let dabs = engine.backend().persistent_dabs;
        engine.render_frame_for(200_000_000, 208_000_000).unwrap();
        assert_eq!(engine.metrics().frames, frames);
        assert_eq!(
            engine.backend().persistent_dabs,
            dabs,
            "waiting pen-up must not advance continuous ink"
        );
        engine.backend_mut().capture_blocked = false;
        engine.render_frame_for(210_000_000, 218_000_000).unwrap();
        assert_eq!(engine.metrics().input_events, 3);
        engine.render_frame_for(250_000_000, 258_000_000).unwrap();
        assert_eq!(engine.metrics().committed_strokes, 1);
        assert!(!engine.has_active_stroke() && !engine.has_pending_input());
        assert!(engine.undo().unwrap());
        assert!(!engine.undo().unwrap());
    }

    #[test]
    fn live_contact_budget_commits_the_drawn_prefix() {
        let (mut input, mut engine) = engine("bounded", 64, 64);
        input.push(event(1, PenPhase::Down, 8.)).unwrap();
        engine.render_frame().unwrap();
        let checkpoint = engine.checkpoint();
        for sequence in 2..=MAX_CONTACT_POINTS as u64 {
            engine.builder.push(
                event(sequence, PenPhase::Move, 8.),
                ViewTransform::IDENTITY,
                PressureCurve::default(),
                None,
            );
        }
        engine.render_frame().unwrap();
        assert_eq!(engine.metrics().input_budget_completions,1);
        assert!(!engine.has_active_stroke());
        assert_ne!(engine.checkpoint(), checkpoint);
        assert!(engine.can_undo());
        engine.render_frame().unwrap();
        assert!(!active_paint(engine.document()).raster.is_empty());
    }

    #[test]
    fn unresolved_estimates_bound_the_preview_and_commit_their_values() {
        for platform_prediction in [false, true] {
            let (mut input, mut engine) = engine("unresolved estimates", 128, 128);
            engine
                .set_instant_feedback(InstantFeedbackConfig {
                    use_platform_prediction: platform_prediction,
                    ..InstantFeedbackConfig::default()
                })
                .unwrap();
            let mut down = event(1, PenPhase::Down, 8.);
            down.flags = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0);
            // A driver may mark every sample as awaiting sensor updates without
            // ever delivering a correction. Reproduce two seconds at 240 Hz.
            for index in 0..481 {
                let sample = PenEvent {
                    sequence: index + 1,
                    timestamp_ns: down.timestamp_ns + index * 4_166_667,
                    phase: if index == 0 {
                        PenPhase::Down
                    } else {
                        PenPhase::Move
                    },
                    surface_position: Point {
                        x: 8. + (index as f32 * 0.07).sin() * 6.,
                        y: 16.,
                    },
                    ..down
                };
                input.push(sample).unwrap();
                input
                    .push(PenEvent {
                        timestamp_ns: sample.timestamp_ns + 8_000_000,
                        phase: PenPhase::Move,
                        flags: SampleFlags::PREDICTED,
                        ..sample
                    })
                    .unwrap();
                engine
                    .render_frame_for(sample.timestamp_ns, sample.timestamp_ns + 8_000_000)
                    .unwrap();
                assert!(
                    engine.builder.real_points().len() - engine.finalized_real_points <= 13,
                    "unresolved estimates must not make preview work grow with stroke length"
                );
                let estimates = &engine.estimates;
                assert!(estimates.live.len() <= 13 && estimates.live.len() == estimates.by_index.len(), "only uncommitted samples keep live tokens");
                assert!(estimates.live.values().all(|estimate| estimate.indices.iter().all(|index| *index >= engine.finalized_real_points)));
                assert_eq!(estimates.live.len() + estimates.sealed.len(), index as usize + 1, "committed observations keep only their capture facts");
            }
            assert!(!engine.backend().persistent.is_empty());
            let committed = engine.builder.real_points()[0];
            engine.backend_mut().saw_reset = false;
            input.push(PenEvent { flags: SampleFlags::CORRECTION, pressure: 0.2, ..down }).unwrap();
            engine.render_frame().unwrap();
            assert_eq!(engine.builder.real_points()[0], committed, "committed ink keeps its values");
            assert!(!engine.backend().saw_reset);

            input
                .push(PenEvent {
                    sequence: 482,
                    timestamp_ns: down.timestamp_ns + 2_010_000_000,
                    phase: PenPhase::Up,
                    flags: SampleFlags::PRIMARY,
                    ..down
                })
                .unwrap();
            engine.render_frame().unwrap();
            let stroke = engine.completed_stroke.as_ref().unwrap();
            assert_eq!(stroke.points.len(), 482);
            assert_eq!(stroke.points[0], committed);
            let mut replay = Vec::new();
            DabGenerator::generate(stroke, engine.document().composition().color.space, &mut replay);
            assert_eq!(engine.backend().persistent, replay);
            assert_eq!(engine.backend().persistent_dabs, replay.len(), "every dab is submitted once");
            assert!(engine.backend().preview.is_empty());
            let raster = active_paint(engine.document()).raster.identity();
            assert!(engine.undo().unwrap());
            assert!(active_paint(engine.document()).raster.is_empty());
            assert!(!engine.undo().unwrap());
            assert!(engine.redo().unwrap());
            assert_eq!(active_paint(engine.document()).raster.identity(), raster);
        }
    }

    #[test]
    fn streamed_sensor_corrections_never_repaint_committed_ink() {
        for (feedback, latency) in [(false, 5), (false, 19), (true, 5), (true, 19)] {
            let label = format!("feedback={feedback} latency={latency}");
            let down = event(1, PenPhase::Down, 16.);
            let samples: Vec<PenEvent> = (0..600u64)
                .map(|index| PenEvent {
                    sequence: index + 1,
                    timestamp_ns: down.timestamp_ns + index * 4_166_667,
                    phase: if index == 0 { PenPhase::Down } else { PenPhase::Move },
                    surface_position: Point { x: 16. + index as f32 * 3., y: 128. },
                    pressure: 0.3,
                    flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0),
                    ..down
                })
                .collect();
            let corrected = |sample: &PenEvent| PenEvent { flags: SampleFlags::CORRECTION, pressure: 0.6, ..*sample };
            let draw = |stream: &[PenEvent], late: bool| {
                let (mut input, mut engine) = engine("streamed corrections", 2048, 256);
                engine.set_brush(default_brush(DefaultBrushPreset::Pencil)).unwrap();
                engine
                    .set_instant_feedback(InstantFeedbackConfig { enabled: feedback, use_platform_prediction: false, ..Default::default() })
                    .unwrap();
                engine.render_frame().unwrap();
                let mut resets = 0;
                for (index, sample) in stream.iter().enumerate() {
                    input.push(*sample).unwrap();
                    if late && let Some(late) = index.checked_sub(latency) {
                        input.push(corrected(&stream[late])).unwrap();
                    }
                    if index % 2 == 1 {
                        engine.backend_mut().saw_reset = false;
                        engine.render_frame_for(sample.timestamp_ns, sample.timestamp_ns + 8_333_333).unwrap();
                        resets += usize::from(engine.backend().saw_reset);
                    }
                }
                if late {
                    for sample in &stream[stream.len() - latency..] {
                        input.push(corrected(sample)).unwrap();
                    }
                }
                let last = *stream.last().unwrap();
                input
                    .push(PenEvent { sequence: last.sequence + 1, timestamp_ns: last.timestamp_ns + 4_166_667, phase: PenPhase::Up,
                        pressure: 0.6, flags: SampleFlags::PRIMARY, ..last })
                    .unwrap();
                let mut closed = None;
                for frame in 0..8 {
                    engine.render_frame_for(last.timestamp_ns + frame * 16_000_000, last.timestamp_ns + (frame + 1) * 16_000_000).unwrap();
                    closed = engine.completed_stroke.clone().or(closed);
                }
                (resets, closed.unwrap(), engine.backend().persistent.clone(), engine.backend().persistent_dabs)
            };
            let (resets, stroke, persistent, submitted) = draw(&samples, true);
            assert_eq!(resets, 0, "{label}: no frame repaints the stroke");
            assert_eq!(submitted, persistent.len(), "{label}: every committed dab is submitted once");
            let high = PressureCurve::default().map(0.6);
            let accepted = stroke.points[..samples.len()].iter().filter(|point| point.pressure == high).count();
            if latency == 5 {
                assert_eq!(accepted, samples.len(), "{label}: timely updates reach the uncommitted suffix");
            } else {
                assert!(accepted > 0 && accepted < samples.len(), "{label}: {accepted} updates beat the sensor wait");
            }
            let direct: Vec<PenEvent> = samples.iter().zip(stroke.points.iter()).map(|(sample, point)| PenEvent {
                pressure: if point.pressure == high { 0.6 } else { 0.3 }, flags: SampleFlags::PRIMARY, ..*sample }).collect();
            let (_, reference, expected, _) = draw(&direct, false);
            assert!(stroke.points == reference.points, "{label}: the stroke keeps the values its commit boundary accepted");
            assert!(persistent == expected, "{label}: committed ink matches the same values drawn directly");
        }
    }

    #[test]
    fn native_prediction_starts_only_for_a_pointer_kind_that_has_predicted() {
        fn stroke(input: &mut InputProducer<PenEvent>, engine: &mut CanvasEngine<RecordingRenderer>, contact: u64, predicted: bool) -> (u64, u64) {
            let before = (engine.metrics().engine_prediction_frames, engine.metrics().platform_prediction_frames);
            let start = contact * 1_000_000_000;
            let mut last = event(contact * 100, PenPhase::Down, 4.);
            for index in 0..12u64 {
                last = PenEvent {
                    sequence: contact * 100 + index,
                    timestamp_ns: start + index * 4_166_667,
                    phase: if index == 0 { PenPhase::Down } else { PenPhase::Move },
                    surface_position: Point { x: 4. + index as f32 * 8., y: 64. },
                    ..last
                };
                input.push(last).unwrap();
                if predicted && index > 0 {
                    input.push(PenEvent { timestamp_ns: last.timestamp_ns + 16_666_667, surface_position: Point { x: last.surface_position.x + 32., y: 64. },
                        flags: SampleFlags::PREDICTED, ..last }).unwrap();
                }
                engine.render_frame_for(last.timestamp_ns, last.timestamp_ns + 8_333_333).unwrap();
            }
            input.push(PenEvent { sequence: last.sequence + 1, phase: PenPhase::Up, timestamp_ns: last.timestamp_ns + 4_166_667, ..last }).unwrap();
            let mut clock = last.timestamp_ns;
            while engine.has_active_stroke() || engine.has_pending_input() {
                clock += 8_333_333;
                assert!(clock < start + 900_000_000, "contact {contact} did not finish");
                engine.render_frame_at(clock).unwrap();
            }
            (engine.metrics().engine_prediction_frames - before.0, engine.metrics().platform_prediction_frames - before.1)
        }
        let (mut input, mut engine) = engine("native per pointer kind", 256, 128);
        engine.set_brush(default_brush(DefaultBrushPreset::Pencil)).unwrap();
        engine.render_frame().unwrap();
        for contact in 1..=2 {
            let (smooth, native) = stroke(&mut input, &mut engine, contact, false);
            assert!(smooth > 0 && native == 0, "contact {contact}: {smooth} Smooth Motion, {native} native frames");
        }
        let (_, native) = stroke(&mut input, &mut engine, 3, true);
        assert!(native > 0);
        let (smooth, native) = stroke(&mut input, &mut engine, 4, false);
        assert!(smooth == 0 && native > 0, "{smooth} Smooth Motion, {native} native frames");
    }

    #[test]
    fn sensor_only_corrections_keep_the_platform_tip_and_moved_samples_drop_it() {
        for (correction, kept) in [(None, true), (Some((0.5, 20.)), true), (Some((0.7, 20.)), true), (Some((0.5, 22.)), false)] {
            let (mut input, mut engine) = engine("platform tip", 256, 128);
            engine.set_brush(default_brush(DefaultBrushPreset::Pencil)).unwrap();
            engine.render_frame().unwrap();
            let first = event(1, PenPhase::Down, 4.);
            let mut last = first;
            for index in 0..5u64 {
                last = PenEvent {
                    sequence: index + 1,
                    timestamp_ns: first.timestamp_ns + index * 4_166_667,
                    phase: if index == 0 { PenPhase::Down } else { PenPhase::Move },
                    surface_position: Point { x: 4. + index as f32 * 4., y: 64. },
                    pressure: 0.5,
                    flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0),
                    ..first
                };
                input.push(last).unwrap();
                engine.render_frame_for(last.timestamp_ns, last.timestamp_ns + 8_333_333).unwrap();
            }
            input.push(PenEvent { timestamp_ns: last.timestamp_ns + 16_666_667, surface_position: Point { x: 52., y: 64. },
                flags: SampleFlags::PREDICTED, ..last }).unwrap();
            if let Some((pressure, x)) = correction {
                input.push(PenEvent { pressure, surface_position: Point { x, y: 64. }, flags: SampleFlags::CORRECTION, ..last }).unwrap();
            }
            let before = engine.metrics().platform_prediction_frames;
            engine.render_frame_for(last.timestamp_ns + 4_166_667, last.timestamp_ns + 12_500_000).unwrap();
            assert!(engine.metrics().platform_prediction_frames > before, "correction {correction:?}");
            assert_eq!(!engine.builder.predicted_points().is_empty(), kept, "correction {correction:?}");
        }
    }

    #[test]
    fn calibration_changes_keep_contact_cursor_and_recorded_pressure_on_the_captured_curve() {
        let (mut input,mut engine)=engine("pressure preview",512,512);
        engine.settings.instant_feedback.enabled=false;
        let original=layer_core::PressureResponse::default();engine.set_pressure_curve(original.clone().into());
        engine.recording.lock().unwrap().start("pressure-test").unwrap();
        let mut down=event(1,PenPhase::Down,20.);down.pressure=0.2;
        engine.capture_queued_contact(down);input.push(down).unwrap();engine.record_raw_input(down,ViewTransform::IDENTITY);
        engine.render_frame().unwrap();
        let mut cursor=DabGenerator::new(layer_core::color::RgbSpace::Srgb);
        let before=engine.cursor_contacts(down,&mut cursor,0);
        assert!(!before.is_empty());
        engine.set_pressure_curve(PressureCurve::default());
        let after=engine.cursor_contacts(down,&mut cursor,0);
        assert_eq!(before.iter().map(|d|d.radii).collect::<Vec<_>>(),after.iter().map(|d|d.radii).collect::<Vec<_>>());
        let mut moved=event(2,PenPhase::Move,24.);moved.pressure=0.2;
        engine.record_raw_input(moved,ViewTransform::IDENTITY);input.push(moved).unwrap();engine.render_frame().unwrap();
        assert!(engine.builder.real_points().iter().all(|p|(p.pressure-original.map(0.2)).abs()<0.00101));
        let mut recorder=engine.recording.lock().unwrap();recorder.stop(crate::recording::StopReason::Manual);
        let records=crate::recording::read(recorder.bytes().unwrap().as_slice()).unwrap();
        for record in records {if let crate::recording::Record::Raw {pressure,..}=record {assert_eq!(pressure,original);}}
    }

    #[test]
    fn tilt_calibration_is_captured_for_queued_cursor_predicted_and_corrected_input() {
        use layer_core::{TiltAxes,TiltCalibration,TiltResponse};
        let (mut input,mut engine)=engine("tilt calibration",512,512);
        let source=TiltCalibration{response:TiltResponse::try_from(vec![[0.,0.],[0.5,1.]]).unwrap(),axes:TiltAxes{reverse_horizontal:true,..Default::default()}};
        let curve=crate::TiltCurve::new(&source,TiltAxes::default());engine.set_tilt_curve(curve.clone());
        let mut down=event(1,PenPhase::Down,20.);down.tilt_radians=[0.3,0.];down.flags=SampleFlags::ESTIMATED;
        engine.capture_queued_contact(down);input.push(down).unwrap();
        engine.set_tilt_curve(crate::TiltCurve::default());engine.render_frame().unwrap();
        assert_eq!(engine.builder.real_points()[0].tilt,curve.projected(down.tilt_radians));
        let mut cursor=DabGenerator::new(layer_core::color::RgbSpace::Srgb);
        let before=engine.cursor_contacts(down,&mut cursor,0);
        engine.set_tilt_curve(curve.clone());let after=engine.cursor_contacts(down,&mut cursor,0);
        assert_eq!(before.iter().map(|d|d.radii).collect::<Vec<_>>(),after.iter().map(|d|d.radii).collect::<Vec<_>>());
        let mut moved=event(2,PenPhase::Move,24.);moved.tilt_radians=[0.4,0.];
        engine.set_tilt_curve(crate::TiltCurve::default());input.push(moved).unwrap();engine.render_frame().unwrap();
        let mut predicted=moved;predicted.sequence=3;predicted.flags=SampleFlags::PREDICTED;predicted.surface_position.x=28.;
        input.push(predicted).unwrap();engine.render_frame().unwrap();
        assert!(engine.builder.real_points().iter().all(|p|p.tilt[0]<0.));
        assert!(engine.builder.predicted_points().iter().all(|p|p.tilt[0]<0.));
        let mut correction=down;correction.flags=SampleFlags::CORRECTION;correction.tilt_radians=[0.,0.2];
        input.push(correction).unwrap();engine.render_frame().unwrap();
        assert_eq!(engine.builder.real_points()[0].tilt,curve.projected(correction.tilt_radians));
        let mut up=moved;up.phase=PenPhase::Up;up.sequence=4;input.push(up).unwrap();engine.render_frame().unwrap();
        assert_eq!(engine.completed_stroke.as_ref().unwrap().points[0].tilt,curve.projected(correction.tilt_radians));
        assert_eq!(engine.configured_tilt_curve(),&crate::TiltCurve::default());
    }

    #[test]
    fn queued_contacts_keep_their_brush_pressure_and_camera() {
        let (mut input, mut engine) = engine("queued contacts", 512, 512);
        engine.settings.instant_feedback.enabled = false;
        engine.settings.brush.diameter = 19.;
        engine.settings.pressure = layer_core::PressureResponse::try_from(vec![[0.,0.],[0.5,0.],[1.,1.]]).unwrap().into();
        let first_pressure=engine.settings.pressure.map(event(1,PenPhase::Down,20.).pressure);
        for event in [event(1, PenPhase::Down, 20.), event(2, PenPhase::Up, 24.)] {
            input.push(event).unwrap();
            engine.capture_queued_contact(event);
        }
        engine.settings.brush.diameter = 43.;
        engine.settings.pressure = layer_core::PressureResponse::try_from(vec![[0.,0.],[1./3.,0.],[2./3.,0.],[1.,1.]]).unwrap().into();
        let second_pressure=engine.settings.pressure.map(event(3,PenPhase::Down,30.).pressure);
        assert!((first_pressure-second_pressure).abs()>0.01);
        for revision in 2..100 {
            engine.set_view(view(512, 512), ViewTransform { revision, surface_to_document: [1., 0., 0., 1., 100., 80.] });
        }
        for mut event in [event(3, PenPhase::Down, 30.), event(4, PenPhase::Up, 34.)] {
            event.view_revision = 99;
            input.push(event).unwrap();
            engine.capture_queued_contact(event);
        }
        engine.settings.brush.diameter = 7.;
        engine.settings.pressure = PressureCurve::default();
        engine.render_frame().unwrap();
        let first = engine.completed_stroke.as_ref().unwrap();
        assert_eq!(first.brush.diameter, 19.);
        assert_eq!(first.points[0].position, Point { x: 20., y: 16. });
        assert_eq!(first.points[0].pressure,first_pressure);
        engine.render_frame().unwrap();
        let second = engine.completed_stroke.as_ref().unwrap();
        assert_eq!(second.brush.diameter, 43.);
        assert_eq!(second.points[0].position, Point { x: 130., y: 96. });
        assert_eq!(second.points[0].pressure,second_pressure);
        assert_eq!(engine.brush().diameter, 7.);
        assert_eq!(engine.settings.pressure, PressureCurve::default());
        assert!(engine.queued_contacts.is_empty());
        assert!(engine.undo().unwrap());
        assert!(engine.undo().unwrap());
        assert!(!engine.undo().unwrap());
    }

    fn assert_next_stroke_restores(canvas: &mut CanvasEngine<RecordingRenderer>, amended: &layer_core::raster::RasterRevision) {
        assert!(amended.try_data().unwrap().is_ok());
        canvas.render_frame().unwrap();
        assert_eq!(canvas.metrics().committed_strokes, 2);
        assert!(canvas.backend().restored_rasters.is_empty());
        assert_eq!(canvas.completed_before.as_ref().unwrap().identity(), amended.identity(), "the next contact starts on the repair");
        let second = &active_paint(canvas.document()).raster;
        assert_ne!(second.identity(), amended.identity());
        assert!(second.try_data().unwrap().is_ok());
    }

    #[test]
    fn a_held_empty_retouch_repair_publishes_before_the_next_contact() {
        let (mut input, mut canvas) = engine_with(RecordingRenderer::default(), retouch_document(), view(64, 64), TRANSFORM);
        canvas.apply_edit(references(canvas.document(), [photo_handle()].into())).unwrap();
        canvas.set_retouch(Some(RetouchSource::References));
        canvas.render_frame().unwrap();
        let target = canvas.document().working.target.unwrap();
        let before = active_paint(canvas.document()).raster.identity();
        let mut brush = default_brush(DefaultBrushPreset::SpotHealingBrush);
        brush.opacity = 0.;
        canvas.set_brush(brush).unwrap();
        canvas.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();
        for pen in [event(1, PenPhase::Down, 6.), event(2, PenPhase::Move, 12.), event(3, PenPhase::Up, 50.)] {
            input.push(pen).unwrap();
        }
        canvas.render_frame().unwrap();
        let original = active_paint(canvas.document()).raster.clone();
        assert!(original.host_backed());
        canvas.render_frame().unwrap();
        let stroke = canvas.completed_stroke.as_ref().unwrap().id;
        canvas.backend_mut().retouch_misses.push(stroke);
        canvas.backend_mut().pending_preparation = true;
        canvas.render_frame().unwrap();
        let amended = active_paint(canvas.document()).raster.clone();
        assert_ne!(amended.identity(), original.identity());
        assert!(amended.try_data().is_none() && canvas.pending_frame.as_ref().is_some_and(|frame| frame.held));

        canvas.set_retouch(None);
        canvas.set_brush(default_brush(DefaultBrushPreset::Pencil)).unwrap();
        for pen in [event(11, PenPhase::Down, 20.), event(12, PenPhase::Move, 32.), event(13, PenPhase::Up, 60.),
            event(14, PenPhase::Down, 24.), event(15, PenPhase::Cancel, 24.)] {
            input.push(pen).unwrap();
        }
        let consumed = canvas.metrics().input_events;
        assert_eq!(canvas.frame_demand(), layer_render::FrameDemand::Wait, "a later contact's Cancel cannot wake the held repair");
        canvas.render_frame().unwrap();
        assert_eq!(canvas.metrics().input_events, consumed, "the next contact waits for the repair's submission");
        assert_eq!(canvas.backend().restored_rasters, [(target, before)]);
        assert_eq!(canvas.backend().persistent_dabs, 0);
        assert_next_stroke_restores(&mut canvas, &amended);
        canvas.render_frame().unwrap();
        assert!(!canvas.has_pending_input() && !canvas.has_active_stroke() && !canvas.has_pending_document_edits());
        assert_eq!(canvas.metrics().committed_strokes, 2);
        assert!(canvas.undo().unwrap());
        assert_eq!(active_paint(canvas.document()).raster.identity(), amended.identity());
        assert!(canvas.undo().unwrap());
        assert_eq!(active_paint(canvas.document()).raster.identity(), before, "the repair amends the stroke's own undo step");
    }

    fn hatch_frame(canvas: &mut CanvasEngine<RecordingRenderer>) -> bool {
        canvas.backend_mut().saw_reset = false;
        canvas.render_frame().unwrap();
        canvas.backend().saw_reset || !canvas.backend().restored_rasters.is_empty()
    }

    #[test]
    fn a_quick_hatch_keeps_each_stroke_as_it_was_first_committed() {
        let estimated = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0);
        let a = [PenEvent { flags: estimated, ..event(1, PenPhase::Down, 6.) }, PenEvent { flags: estimated, ..event(2, PenPhase::Move, 20.) },
            PenEvent { flags: estimated, ..event(3, PenPhase::Up, 40.) }];
        let b = [event(4, PenPhase::Down, 10.), event(5, PenPhase::Move, 30.), event(6, PenPhase::Up, 50.)];
        let partial = |sample: PenEvent| PenEvent { pressure: 0.3, flags: SampleFlags(SampleFlags::CORRECTION.0 | SampleFlags::ESTIMATED.0), ..sample };
        let last = |sample: PenEvent| PenEvent { pressure: 0.3, flags: SampleFlags::CORRECTION, ..sample };
        for feedback in [false, true] {
            for backed in [false, true] {
                let label = format!("feedback={feedback} backed={backed}");
                let hatch = |corrected: bool| {
                    let (mut input, mut canvas) = engine("quick hatch", 64, 64);
                    canvas.set_brush(default_brush(DefaultBrushPreset::Pencil)).unwrap();
                    canvas.set_instant_feedback(InstantFeedbackConfig { enabled: feedback, use_platform_prediction: false, ..Default::default() }).unwrap();
                    canvas.render_frame().unwrap();
                    let empty = active_paint(canvas.document()).raster.identity();
                    let mut repaired = false;
                    for sample in &a[..2] {
                        input.push(*sample).unwrap();
                        repaired |= hatch_frame(&mut canvas);
                    }
                    canvas.backend_mut().hold_captures = !backed;
                    let mut queued = vec![a[2]];
                    if corrected { queued.extend([partial(a[1]), last(a[2])]); }
                    queued.push(b[0]);
                    if corrected { queued.extend([last(a[0]), partial(a[1])]); }
                    queued.push(b[1]);
                    for sample in queued { input.push(sample).unwrap(); }
                    repaired |= hatch_frame(&mut canvas);
                    assert_eq!(canvas.metrics().committed_strokes, 1, "{label}");
                    assert!(no_tokens(&canvas), "{label}: closing retires A's tokens");
                    let first = active_paint(canvas.document()).raster.clone();
                    assert_eq!(first.try_data().is_some(), backed, "{label}");
                    repaired |= hatch_frame(&mut canvas);
                    assert_eq!(canvas.active_stroke.as_ref().unwrap().before.identity(), first.identity(), "{label}: B starts on A's original root");
                    if !backed {
                        canvas.backend_mut().hold_captures = false;
                        publish_backed(&first, layer_core::raster::RasterPlane::Color, canvas.document().composition().color);
                    }
                    if corrected { input.push(last(a[1])).unwrap(); }
                    input.push(b[2]).unwrap();
                    while canvas.has_pending_input() || canvas.has_active_stroke() || canvas.has_pending_document_edits() {
                        repaired |= hatch_frame(&mut canvas);
                    }
                    assert_eq!(canvas.metrics().committed_strokes, 2, "{label}");
                    let second = active_paint(canvas.document()).raster.identity();
                    let persistent = canvas.backend().persistent.clone();
                    assert!(canvas.undo().unwrap());
                    canvas.render_frame().unwrap();
                    assert_eq!(active_paint(canvas.document()).raster.identity(), first.identity(), "{label}: undoing B reveals A");
                    assert!(canvas.undo().unwrap());
                    canvas.render_frame().unwrap();
                    assert_eq!(active_paint(canvas.document()).raster.identity(), empty, "{label}: A is one undo step");
                    assert!(!canvas.can_undo(), "{label}");
                    if corrected {
                        input.push(last(a[0])).unwrap();
                        canvas.render_frame().unwrap();
                    }
                    assert!(canvas.can_redo(), "{label}: a stale update keeps Redo");
                    assert!(canvas.redo().unwrap() && canvas.redo().unwrap());
                    canvas.render_frame().unwrap();
                    assert_eq!(active_paint(canvas.document()).raster.identity(), second, "{label}");
                    (repaired, persistent)
                };
                let (reference, corrected) = (hatch(false), hatch(true));
                assert!(!reference.0 && !corrected.0, "{label}: no stroke is restored or repainted");
                assert!(corrected.1 == reference.1, "{label}: each stroke keeps the values it committed");
            }
        }
    }

    #[test]
    fn correction_records_never_wait_for_capture_capacity() {
        let (mut input, mut engine, up) = settling_stroke();
        engine.backend_mut().capture_blocked = true;
        let consumed = engine.metrics().input_events;
        let moved = Point { y: up.surface_position.y + 30., ..up.surface_position };
        input.push(PenEvent { sequence: 900, flags: SampleFlags::CORRECTION, ..up }).unwrap();
        input.push(PenEvent { surface_position: moved, flags: SampleFlags::CORRECTION, ..up }).unwrap();
        engine.render_frame_at(up.timestamp_ns + 4_000_000).unwrap();
        assert_eq!(engine.metrics().input_events, consumed + 2, "stale and live Up-phase updates are consumed without capture");
        assert_eq!(engine.pending_up.unwrap().1, up.timestamp_ns + 4_000_000, "the live update restarts settlement");
        assert_eq!(engine.builder.real_points().last().unwrap().position.y, moved.y);
        engine.render_frame_at(up.timestamp_ns + 400_000_000).unwrap();
        assert!(engine.pending_up.is_some() && engine.metrics().committed_strokes == 0, "the real lift still waits for capture");
        engine.backend_mut().capture_blocked = false;
        engine.render_frame_at(up.timestamp_ns + 404_000_000).unwrap();
        assert_eq!(engine.metrics().committed_strokes, 1);
        engine.backend_mut().capture_blocked = true;
        let next = PenEvent { sequence: up.sequence + 10, phase: PenPhase::Down, flags: SampleFlags::PRIMARY, timestamp_ns: up.timestamp_ns + 410_000_000, ..up };
        input.push(next).unwrap();
        input.push(PenEvent { sequence: next.sequence + 1, phase: PenPhase::Up, timestamp_ns: next.timestamp_ns + 4_000_000, ..next }).unwrap();
        engine.render_frame().unwrap();
        assert!(engine.has_active_stroke() && engine.has_pending_input(), "an ordinary Up waits for capture");
        engine.backend_mut().capture_blocked = false;
        engine.render_frame().unwrap();
        assert_eq!(engine.metrics().committed_strokes, 2);
    }

    #[test]
    fn a_held_stroke_publication_keeps_its_original_values_and_one_undo_step() {
        let (mut input, mut engine) = engine("delayed stroke publication", 64, 64);
        engine.set_brush(default_brush(DefaultBrushPreset::GPen)).unwrap();
        engine.render_frame().unwrap();
        let before = active_paint(engine.document()).raster.identity();
        engine.backend_mut().restore_blocked = true;
        let mut down = event(1, PenPhase::Down, 8.);
        down.flags = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0);
        input.push(down).unwrap();
        input.push(event(2, PenPhase::Up, 12.)).unwrap();
        engine.render_frame().unwrap();
        let pending = active_paint(engine.document()).raster.clone();
        assert!(pending.try_data().is_none());
        input.push(PenEvent { flags: SampleFlags::CORRECTION, pressure: 0.1, ..down }).unwrap();
        engine.render_frame().unwrap();
        assert_eq!(engine.metrics().input_events, 2, "the held close keeps the update queued");
        engine.backend_mut().restore_blocked = false;
        engine.render_frame().unwrap();
        assert!(pending.try_data().is_some_and(|data| data.is_ok()));
        engine.backend_mut().saw_reset = false;
        engine.render_frame().unwrap();
        assert_eq!(engine.metrics().input_events, 3);
        assert!(!engine.backend().saw_reset && engine.backend().restored_rasters.is_empty());
        assert_eq!(engine.metrics().committed_strokes, 1);
        assert_eq!(active_paint(engine.document()).raster.identity(), pending.identity(), "the update after the close is ignored");
        assert!(engine.completed_stroke.is_none() && no_tokens(&engine));
        assert!(engine.undo().unwrap());
        engine.render_frame().unwrap();
        assert_eq!(active_paint(engine.document()).raster.identity(), before);
        assert!(!engine.can_undo());
        assert!(engine.redo().unwrap());
        engine.render_frame().unwrap();
        assert_eq!(active_paint(engine.document()).raster.identity(), pending.identity());
    }

    #[test]
    fn a_closed_stroke_retires_its_tokens_and_ignores_late_updates() {
        let (mut input, mut engine) = engine("retired tokens", 64, 64);
        let mut down = event(1, PenPhase::Down, 8.);
        down.flags = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0);
        input.push(down).unwrap();
        input.push(event(2, PenPhase::Up, 12.)).unwrap();
        engine.render_frame().unwrap();
        assert!(no_tokens(&engine), "closing retires the stroke's tokens");
        let root = active_paint(engine.document()).raster.identity();
        let (checkpoint, dabs) = (engine.checkpoint(), engine.backend().persistent_dabs);
        engine.backend_mut().saw_reset = false;
        input.push(PenEvent { flags: SampleFlags::CORRECTION, pressure: 0.1, ..down }).unwrap();
        engine.render_frame().unwrap();
        assert_eq!(engine.metrics().input_events, 3);
        assert!(engine.completed_stroke.is_none() && engine.completed_before.is_none());
        assert_eq!((active_paint(engine.document()).raster.identity(), engine.checkpoint(), engine.backend().persistent_dabs), (root, checkpoint, dabs));
        assert!(!engine.backend().saw_reset);
    }

    #[test]
    fn estimated_samples_use_original_transforms_until_their_ink_is_committed() {
        for feedback in [false, true] {
            let (mut input, mut engine) = engine("estimates", 64, 64);
            engine.settings.instant_feedback.enabled = feedback;
            let mut down = event(1, PenPhase::Down, 8.);
            down.pressure = 0.2;
            down.flags = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0);
            input.push(down).unwrap();
            engine.render_frame().unwrap();
            let original = engine.builder.real_points()[0];
            // Evict the original camera from the ordinary input history. Its
            // captured transform must remain attached to the estimated point.
            for revision in 2..32 {
                engine.set_view(
                    view(64, 64),
                    ViewTransform {
                        revision,
                        surface_to_document: [1., 0., 0., 1., 500., 300.],
                    },
                );
            }
            engine.settings.pressure = layer_core::PressureResponse::try_from(vec![[0.,0.],[1./3.,0.],[2./3.,0.],[1.,1.]]).unwrap().into();
            let mut correction = down;
            correction.flags = SampleFlags(SampleFlags::CORRECTION.0 | SampleFlags::ESTIMATED.0);
            correction.surface_position.x = 12.;
            correction.pressure = 0.9;
            correction.tilt_radians = [std::f32::consts::FRAC_PI_4, -std::f32::consts::FRAC_PI_4];
            correction.twist_radians = 1.7;
            input.push(correction).unwrap();
            engine.render_frame().unwrap();
            let corrected = engine.builder.real_points()[0];
            assert_ne!(corrected, original);
            assert_eq!(corrected.position, Point { x: 12., y: 16. });
            assert_eq!(corrected.pressure, 0.9);
            let axis = 2f32.sqrt().atan() / 2f32.sqrt();
            assert!((corrected.tilt[0] - axis).abs() < 1e-6);
            assert!((corrected.tilt[1] + axis).abs() < 1e-6);
            assert_eq!(corrected.twist, 1.7);
            let mut up = event(3, PenPhase::Up, -480.);
            up.surface_position.y = -284.;
            up.view_revision = 31;
            input.push(up).unwrap();
            engine.render_frame().unwrap();
            let stroke = engine.completed_stroke.as_ref().unwrap();
            assert_eq!(stroke.points.len(), 2);
            assert_eq!(stroke.points[0], corrected);
            assert!(no_tokens(&engine));
            let target = engine.document().active_target().unwrap();
            let committed = engine.document().target_raster(target).unwrap().identity();
            let saved = engine.checkpoint();
            correction.pressure = 0.7;
            correction.twist_radians = 2.1;
            correction.flags = SampleFlags::CORRECTION;
            engine.backend_mut().saw_reset = false;
            input.push(correction).unwrap();
            engine.render_frame().unwrap();
            assert_eq!(engine.document().target_raster(target).unwrap().identity(), committed, "committed ink ignores later updates");
            assert_eq!(engine.checkpoint(), saved);
            assert!(!engine.backend().saw_reset);
            assert_eq!(engine.metrics.committed_strokes, 1);
            engine.undo().unwrap();
            engine.render_frame().unwrap();
            assert!(engine.document().target_raster(target).unwrap().is_empty());
            correction.pressure = 0.1;
            input.push(correction).unwrap();
            engine.render_frame().unwrap();
            assert!(engine.can_redo(), "a stale update keeps Redo");
            engine.redo().unwrap();
            engine.render_frame().unwrap();
            assert_eq!(engine.document().target_raster(target).unwrap().identity(), committed);
            engine.undo().unwrap();
            assert!(!engine.undo().unwrap(), "sensor updates must not add undo steps");
        }
    }

    #[test]
    fn estimate_copies_change_only_where_still_uncommitted() {
        let start = 1_000_000_000;
        let (mut input, mut engine) = engine("estimate copies", 512, 128);
        let mut brush = default_brush(DefaultBrushPreset::GPen);
        brush.diameter = 8.;
        brush.stabilization.strength = 1.;
        brush.path.continuous_rate_hz = 60.;
        engine.set_brush(brush).unwrap();
        engine.set_instant_feedback(InstantFeedbackConfig { use_platform_prediction: false, ..Default::default() }).unwrap();
        let frame = |engine: &mut CanvasEngine<RecordingRenderer>, ms: u64| {
            engine.render_frame_for(start + ms * 1_000_000, start + (ms + 8) * 1_000_000).unwrap();
        };
        let [low, mid] = [0.3, 0.5].map(|pressure| engine.settings.pressure.map(pressure));
        let moved = PenEvent { timestamp_ns: start + 4_000_000, flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0),
            ..event(2, PenPhase::Move, 120.) };
        let update = |pressure: f32, estimated: bool| PenEvent { pressure,
            flags: SampleFlags(SampleFlags::CORRECTION.0 | if estimated { SampleFlags::ESTIMATED.0 } else { 0 }), ..moved };
        input.push(PenEvent { timestamp_ns: start, ..event(1, PenPhase::Down, 100.) }).unwrap();
        frame(&mut engine, 0);
        input.push(moved).unwrap();
        for ms in (4..=40).step_by(4) {
            frame(&mut engine, ms);
        }
        assert_eq!(engine.builder.real_points().len(), 2);
        assert_eq!(engine.finalized_real_points, 1, "the Move waits within the estimate window");
        input.push(update(0.3, true)).unwrap();
        frame(&mut engine, 40);
        assert_eq!(engine.builder.real_points()[1].pressure, low, "uncommitted Move takes the update");
        for ms in (44..=80).step_by(4) {
            frame(&mut engine, ms);
        }
        let before = engine.builder.real_points().to_vec();
        let sealed = engine.finalized_real_points;
        assert_eq!((sealed, before.len()), (2, 2), "the aged Move commits during a spraying hold");
        input.push(update(0.4, true)).unwrap();
        frame(&mut engine, 80);
        assert_eq!(engine.builder.real_points(), before.as_slice(), "committed occurrences keep their values");

        input.push(PenEvent { phase: PenPhase::Up, timestamp_ns: start + 84_000_000, pressure: 0.3, ..moved }).unwrap();
        frame(&mut engine, 84);
        assert!(engine.pending_up.is_some(), "the lift settles");
        let lift = engine.builder.real_points().len() - 1;
        frame(&mut engine, 88);
        assert!(engine.active_stroke.as_ref().unwrap().landing.is_some(), "the landing is prepared ahead of time");
        input.push(update(0.5, true)).unwrap();
        frame(&mut engine, 92);
        assert_eq!(engine.builder.real_points()[lift].pressure, mid, "the prepared landing keeps the lift's token");
        assert_eq!(engine.pending_up.unwrap().1, start + 92_000_000, "a changed update restarts settlement");
        input.push(update(0.5, false)).unwrap();
        frame(&mut engine, 96);
        assert_eq!(engine.pending_up.unwrap().1, start + 92_000_000, "an identical final keeps settlement running");
        assert!(no_tokens(&engine), "the final releases the token");
        input.push(update(0.9, false)).unwrap();
        frame(&mut engine, 100);
        assert_eq!(engine.builder.real_points()[lift].pressure, mid);
        let lifted = engine.builder.real_points().to_vec();
        let mut closed = None;
        for ms in (104..=600).step_by(8) {
            frame(&mut engine, ms);
            closed = engine.completed_stroke.clone().or(closed);
            if closed.is_some() { break; }
        }
        assert_eq!(closed.expect("the lift commits").points[..], lifted[..]);
        assert_eq!(engine.metrics().committed_strokes, 1);
        let root = active_paint(engine.document()).raster.identity();
        engine.backend_mut().saw_reset = false;
        input.push(PenEvent { surface_position: Point { x: 200., y: 50. }, ..update(0.1, false) }).unwrap();
        frame(&mut engine, 610);
        assert_eq!(active_paint(engine.document()).raster.identity(), root);
        assert!(!engine.backend().saw_reset);
    }

    #[test]
    fn the_token_table_sheds_committed_capture_facts_before_live_tokens() {
        let (mut input, mut engine) = engine("token bound", 4096, 64);
        engine.set_instant_feedback(InstantFeedbackConfig { use_platform_prediction: false, ..Default::default() }).unwrap();
        let estimated = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0);
        let count = 8300u64;
        for index in 0..count {
            input.push(PenEvent { timestamp_ns: 1_000_000_000 + index * 4_000_000, flags: estimated,
                ..event(index + 1, if index == 0 { PenPhase::Down } else { PenPhase::Move }, 8. + (index % 1000) as f32) }).unwrap();
            if index % 64 == 63 {
                engine.render_frame().unwrap();
            }
        }
        engine.render_frame().unwrap();
        let estimates = &engine.estimates;
        assert_eq!(estimates.live.len() + estimates.sealed.len(), 8192, "one bound covers live tokens and kept capture facts");
        assert_eq!(estimates.live.len(), estimates.by_index.len());
        assert!(!estimates.sealed.contains_key(&(1, 1)), "the oldest committed observation is shed first");
        let mutable = engine.builder.real_points().len() - engine.finalized_real_points;
        assert!(!estimates.live.is_empty() && estimates.live.len() <= mutable, "uncommitted observations keep their tokens");
        assert!(estimates.live.contains_key(&(1, count)), "the newest observation is live");
    }

    #[test]
    fn cancelled_refused_and_limit_closed_contacts_leave_no_reusable_token() {
        for close in 0..3 {
            let (mut input, mut engine) = engine("closed tokens", 64, 64);
            let down = PenEvent { flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0), ..event(1, PenPhase::Down, 8.) };
            input.push(down).unwrap();
            engine.render_frame_at(1_000_000).unwrap();
            assert!(!no_tokens(&engine));
            match close {
                0 => {
                    input.push(event(2, PenPhase::Cancel, 8.)).unwrap();
                    engine.render_frame().unwrap();
                }
                1 => {
                    input.push(event(2, PenPhase::Move, 20.)).unwrap();
                    engine.backend_mut().refuse_memory = true;
                    engine.render_frame_at(2_000_000).unwrap();
                    engine.backend_mut().refuse_memory = false;
                }
                _ => {
                    for sequence in 2..=MAX_CONTACT_POINTS as u64 {
                        engine.builder.push(event(sequence, PenPhase::Move, 8. + (sequence % 32) as f32), TRANSFORM, PressureCurve::default(), None);
                    }
                    engine.render_frame().unwrap();
                    assert_eq!(engine.metrics().input_budget_completions, 1);
                }
            }
            assert!(!engine.has_active_stroke() && no_tokens(&engine), "close {close}");
            input.push(event(10, PenPhase::Down, 30.)).unwrap();
            input.push(PenEvent { flags: SampleFlags::CORRECTION, pressure: 0.1, surface_position: Point { x: 40., y: 16. }, ..down }).unwrap();
            engine.render_frame_at(20_000_000).unwrap();
            let point = engine.builder.real_points()[0];
            assert_eq!((point.position, point.pressure), (Point { x: 30., y: 16. }, engine.settings.pressure.map(0.8)), "close {close}");
        }
    }

    #[test]
    fn a_resting_estimated_pen_waits_in_sample_time_without_a_deadline() {
        let (mut input, mut engine) = engine("resting pen", 64, 64);
        engine.set_instant_feedback(InstantFeedbackConfig { use_platform_prediction: false, ..Default::default() }).unwrap();
        let down = PenEvent { timestamp_ns: 1_000_000_000, flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0),
            ..event(1, PenPhase::Down, 8.) };
        input.push(down).unwrap();
        for frame in 0..150u64 {
            let now = down.timestamp_ns + frame * 16_666_667;
            engine.render_frame_for(now, now + 8_000_000).unwrap();
        }
        assert_eq!(engine.finalized_real_points, 0, "a resting pen keeps its only sample correctable");
        assert_eq!(engine.builder.real_points().len(), 1);
        input.push(PenEvent { pressure: 0.3, flags: SampleFlags::CORRECTION, ..down }).unwrap();
        engine.render_frame_for(down.timestamp_ns + 2_600_000_000, down.timestamp_ns + 2_608_000_000).unwrap();
        let pressure = engine.settings.pressure.map(0.3);
        assert_eq!(engine.builder.real_points()[0].pressure, pressure, "the update still applies after any wall-clock delay");
        assert!(no_tokens(&engine) && engine.finalized_real_points == 1, "the equal final releases the frontier on its turn");
        input.push(PenEvent { phase: PenPhase::Up, flags: SampleFlags::PRIMARY, ..event(2, PenPhase::Up, 8.) }).unwrap();
        engine.render_frame().unwrap();
        assert_eq!(engine.completed_stroke.as_ref().unwrap().points[0].pressure, pressure);
    }

    #[test]
    fn stationary_synthesis_stops_at_the_contact_limit_while_the_close_waits_for_capture() {
        let (mut input, mut engine) = engine("synthesis limit", 64, 64);
        engine.settings.brush.path.continuous_rate_hz = 60.;
        input.push(event(1, PenPhase::Down, 8.)).unwrap();
        engine.render_frame_at(1_000_000).unwrap();
        for sequence in 2..=MAX_CONTACT_POINTS as u64 {
            engine.builder.push(event(sequence, PenPhase::Move, 8. + (sequence % 32) as f32), TRANSFORM, PressureCurve::default(), None);
        }
        engine.backend_mut().capture_blocked = true;
        for frame in 1..6u64 {
            engine.render_frame_at(200_000_000_000 + frame * 16_000_000).unwrap();
        }
        assert!(engine.has_active_stroke(), "the forced close waits for capture");
        assert_eq!(engine.builder.real_points().len(), MAX_CONTACT_POINTS, "no stationary sample exceeds the contact limit");
        engine.backend_mut().capture_blocked = false;
        engine.render_frame_at(200_100_000_000).unwrap();
        assert_eq!(engine.metrics().input_budget_completions, 1);
        assert_eq!(engine.completed_stroke.as_ref().unwrap().points.len(), MAX_CONTACT_POINTS);
        assert!(engine.completed_stroke.as_ref().unwrap().rests.is_empty());
    }

    #[test]
    fn recordings_keep_every_raw_update_and_only_the_replacements_ink_used() {
        use crate::recording::{Event, Record};
        let (mut input, mut engine) = engine("recorded updates", 512, 128);
        engine.set_instant_feedback(InstantFeedbackConfig { use_platform_prediction: false, ..Default::default() }).unwrap();
        engine.recording.lock().unwrap().start("engine-test").unwrap();
        let estimated = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0);
        let samples: Vec<PenEvent> = (0..30u64).map(|index| PenEvent { timestamp_ns: 1_000_000_000 + index * 4_000_000, flags: estimated,
            ..event(index + 1, if index == 0 { PenPhase::Down } else { PenPhase::Move }, 20. + index as f32 * 4.) }).collect();
        let deliver = |engine: &mut CanvasEngine<RecordingRenderer>, input: &mut InputProducer<PenEvent>, event: PenEvent| {
            engine.record_raw_input(event, TRANSFORM);
            input.push(event).unwrap();
        };
        for sample in &samples {
            deliver(&mut engine, &mut input, *sample);
            engine.render_frame_for(sample.timestamp_ns, sample.timestamp_ns + 8_000_000).unwrap();
        }
        let sealed = engine.finalized_real_points;
        assert!(sealed > 1 && sealed <= 28, "{sealed}");
        let dropped = PenEvent { pressure: 0.3, flags: SampleFlags::CORRECTION, ..samples[1] };
        let pressed = PenEvent { pressure: 0.3, flags: SampleFlags::CORRECTION, ..samples[29] };
        let moved = PenEvent { surface_position: Point { x: samples[28].surface_position.x, y: 21. }, flags: SampleFlags::CORRECTION, ..samples[28] };
        for update in [dropped, pressed, moved] {
            deliver(&mut engine, &mut input, update);
        }
        let last = samples[29].timestamp_ns;
        engine.render_frame_for(last + 1_000_000, last + 9_000_000).unwrap();
        deliver(&mut engine, &mut input, PenEvent { timestamp_ns: last + 4_000_000, ..event(31, PenPhase::Up, 140.) });
        engine.render_frame().unwrap();
        assert_eq!(engine.metrics().committed_strokes, 1);
        let mut recorder = engine.recording.lock().unwrap();
        recorder.stop(crate::recording::StopReason::Manual);
        let bytes = recorder.bytes().unwrap();
        drop(recorder);
        let records = crate::recording::read(bytes.as_slice()).unwrap();
        let raw: Vec<_> = records.iter().filter_map(|record| match record {
            Record::Raw { event, .. } if event.flags.contains(SampleFlags::CORRECTION) => Some((event.sequence, event.pressure, event.surface_position)),
            _ => None,
        }).collect();
        assert_eq!(raw, [dropped, pressed, moved].map(|update| (update.sequence, update.pressure, update.surface_position)), "raw input keeps every delivered update");
        let replaced: Vec<_> = records.iter().filter_map(|record| match record { Record::Predictor(Event::Replace(index, _)) => Some(*index), _ => None }).collect();
        assert_eq!(replaced, [29, 28], "only accepted occurrences are replaced");
        assert_eq!(records.iter().filter(|record| matches!(record, Record::Predictor(Event::Reset))).count(), 1, "only the moved sample resets the predictor");
        #[cfg(feature = "prediction-bench")]
        {
            let summary = crate::prediction_bench::replay(std::io::BufReader::new(bytes.as_slice()), &mut Vec::new()).unwrap();
            assert_eq!(summary.samples, 31);
        }
    }

    #[test]
    fn estimated_stationary_airbrush_samples_and_cancellation_keep_contact_ownership() {
        let (mut input, mut engine) = engine("stationary", 64, 64);
        engine.settings.brush.path.continuous_rate_hz = 60.;
        let mut down = event(1, PenPhase::Down, 8.);
        down.flags = SampleFlags::ESTIMATED;
        input.push(down).unwrap();
        engine.render_frame_at(2_000_000).unwrap();
        engine.render_frame_at(3_000_000).unwrap();
        let mut correction = down;
        correction.pressure = 0.3;
        correction.flags = SampleFlags::CORRECTION;
        input.push(correction).unwrap();
        engine.render_frame_at(4_000_000).unwrap();
        assert_eq!(engine.builder.real_points().len(), 1);
        assert_eq!(engine.builder.real_points()[0].pressure, 0.3);
        engine.render_frame_at(202_000_000).unwrap();
        assert!(engine.backend().persistent.len() > 1);
        assert!(engine.backend().persistent.iter().all(|dab| dab.contact[0] == 0.3));
        input.push(event(5, PenPhase::Cancel, 8.)).unwrap();
        engine.render_frame().unwrap();
        input.push(event(6, PenPhase::Down, 30.)).unwrap();
        input.push(correction).unwrap();
        engine.render_frame().unwrap();
        assert!(
            engine
                .builder
                .real_points()
                .iter()
                .all(|p| p.pressure == 0.8)
        );
        assert!(
            engine
                .document()
                .target_raster(engine.document().active_target().unwrap())
                .unwrap()
                .is_empty()
        );
        assert!(no_tokens(&engine));
    }

    #[test]
    fn a_repeated_original_keeps_the_sealed_observations_capture_camera() {
        let mut results = Vec::new();
        for revision in [1, 2] {
            let (mut input, mut engine) = engine("repeated estimate", 2048, 512);
            let mut brush = default_brush(DefaultBrushPreset::GPen);
            brush.diameter = 8.;
            brush.stabilization.strength = 1.;
            engine.set_brush(brush).unwrap();
            engine.set_instant_feedback(InstantFeedbackConfig { use_platform_prediction: false, ..Default::default() }).unwrap();
            let mut admission = crate::PenInput::default();
            let estimated = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0);
            let mut original = event(1000, PenPhase::Move, 104.);
            for index in 0..200 {
                let sample = PenEvent {
                    sequence: if index == 180 { 1000 } else { index + 1 },
                    timestamp_ns: 1_000_000_000 + index * 4_000_000,
                    phase: if index == 0 { PenPhase::Down } else { PenPhase::Move },
                    surface_position: Point { x: 100. + index as f32 * 4., y: 100. },
                    flags: if index == 180 { estimated } else { SampleFlags::PRIMARY },
                    ..event(1, PenPhase::Down, 100.)
                };
                if index == 180 { original = sample; }
                input.push(admission.filter(sample).unwrap()).unwrap();
                engine.render_frame_for(sample.timestamp_ns, sample.timestamp_ns + 8_000_000).unwrap();
            }
            assert!(engine.finalized_real_points > 180, "retained capture facts do not hold the frontier");
            assert!(engine.estimates.sealed.contains_key(&(1, 1000)) && !engine.estimates.live.contains_key(&(1, 1000)));
            let sealed = engine.builder.real_points()[180];
            engine.set_view(view(2048, 512), ViewTransform { revision: 2, surface_to_document: [1., 0., 0., 1., 100., 0.] });
            let up = PenEvent { phase: PenPhase::Up, view_revision: revision,
                surface_position: Point { x: 824. - if revision == 2 { 100. } else { 0. }, y: 100. }, ..original };
            input.push(admission.filter(PenEvent { flags: SampleFlags(SampleFlags::CORRECTION.0 | SampleFlags::ESTIMATED.0), ..original }).unwrap()).unwrap();
            input.push(admission.filter(up).unwrap()).unwrap();
            engine.render_frame_for(1_797_000_000, 1_805_000_000).unwrap();
            assert!(engine.pending_up.is_some());
            input.push(admission.filter(PenEvent { flags: SampleFlags::CORRECTION, surface_position: Point { x: 824., y: 110. }, ..original }).unwrap()).unwrap();
            engine.render_frame_for(1_798_000_000, 1_806_000_000).unwrap();
            assert_eq!(engine.builder.real_points()[180], sealed, "revision {revision}: the sealed occurrence stays retired");
            results.push(*engine.builder.real_points().last().unwrap());
        }
        assert_eq!(results[0].position, Point { x: 824., y: 110. }, "the update is read in the original observation's camera");
        assert_eq!(results[0], results[1], "the repeat delivery's camera does not replace the original");
    }

    #[test]
    fn stationary_copies_follow_only_an_estimated_source() {
        for estimated_source in [false, true] {
            let (mut input, mut engine) = engine("stationary source", 128, 128);
            engine.settings.brush.path.continuous_rate_hz = 60.;
            let estimated = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0);
            let down = PenEvent { timestamp_ns: 1_000_000, pressure: 0.2, flags: estimated, ..event(2, PenPhase::Down, 8.) };
            let source = PenEvent { sequence: if estimated_source { 3 } else { 2 }, timestamp_ns: 2_000_000,
                flags: if estimated_source { estimated } else { SampleFlags::PRIMARY }, ..event(2, PenPhase::Move, 30.) };
            input.push(down).unwrap();
            engine.render_frame_at(1_000_000).unwrap();
            input.push(source).unwrap();
            engine.render_frame_at(3_000_000).unwrap();
            let before = engine.builder.real_points().to_vec();
            assert_eq!(before.len(), 2, "only pen samples enter the stroke");
            assert_eq!(engine.finalized_real_points, 0);
            let fix = |sample: PenEvent, pressure| PenEvent { flags: SampleFlags::CORRECTION, pressure, ..sample };
            input.push(fix(down, 0.4)).unwrap();
            if estimated_source { input.push(fix(source, 0.6)).unwrap(); }
            engine.render_frame_at(4_000_000).unwrap();
            let after = engine.builder.real_points();
            let map = |pressure| engine.settings.pressure.map(pressure);
            assert_eq!(after[0], layer_core::StrokePoint { pressure: map(0.4), ..before[0] }, "estimated_source={estimated_source}");
            let expected = if estimated_source { layer_core::StrokePoint { pressure: map(0.6), ..before[1] } } else { before[1] };
            assert_eq!(after[1], expected, "estimated_source={estimated_source}: source keeps its own ownership");
            engine.render_frame_at(203_000_000).unwrap();
            let spray: Vec<_> = engine.backend().persistent.iter().filter(|dab| dab.motion == [0., 0.] && dab.center == expected.position).collect();
            assert_eq!(spray.len(), 6, "estimated_source={estimated_source}");
            assert!(spray.iter().all(|dab| dab.contact[0] == expected.pressure), "estimated_source={estimated_source}: spray uses source pose");
        }
    }

    #[test]
    fn rulers_project_real_prediction_and_replay_without_repainting_guide_edits() {
        use layer_core::{Ruler, RulerGeometry};
        for geometry in [
            RulerGeometry::Straight { start: Point { x: 0., y: 16. }, end: Point { x: 100., y: 16. }, parallel: false },
            RulerGeometry::Straight { start: Point { x: 0., y: 16. }, end: Point { x: 100., y: 16. }, parallel: true },
            RulerGeometry::Radial { center: Point { x: 0., y: 16. } },
        ] {
            let (mut producer, mut engine) = engine("ruler", 128, 128);
            engine
                .set_brush(default_brush(DefaultBrushPreset::GPen))
                .unwrap();
            engine.render_frame().unwrap();
            engine.backend.saw_reset = false;
            let guide = Ruler {
                paused: false, layer: None,
                id: layer_core::authored::PortableId::random(),
                geometry,
            };
            engine.apply_edit(rulers_edit(engine.document(), vec![guide])).unwrap();
            assert!(!engine.has_pending_document_edits());
            engine.render_frame().unwrap();
            assert!(!engine.backend.saw_reset);
            engine.undo().unwrap();
            engine.render_frame().unwrap();
            assert!(!engine.backend.saw_reset);
            engine.redo().unwrap();
            engine.render_frame().unwrap();
            assert!(!engine.backend.saw_reset);
            producer.push(event(1, PenPhase::Down, 10.)).unwrap();
            engine.render_frame().unwrap();
            // A subsequent guide change does not redirect an active stroke.
            engine
                .apply_edit(rulers_edit(engine.document(), vec![Ruler {
                    paused: false, layer: None,
                    id: layer_core::authored::PortableId::random(),
                    geometry: RulerGeometry::Straight {
                        start: Point { x: 0., y: 0. },
                        end: Point { x: 0., y: 100. },
                        parallel: true,
                    },
                }]))
                .unwrap();
            let mut predicted = event(3, PenPhase::Move, 50.);
            predicted.flags = SampleFlags::PREDICTED;
            predicted.surface_position.y = 45.;
            producer.push(predicted).unwrap();
            let mut real = event(2, PenPhase::Move, 28.);
            real.surface_position.y = 30.;
            producer.push(real).unwrap();
            engine.render_frame().unwrap();
            assert!(
                engine
                    .builder
                    .real_points()
                    .iter()
                    .chain(engine.builder.predicted_points())
                    .all(|p| (p.position.y - 16.).abs() < 0.001)
            );
            assert!(
                engine
                    .backend
                    .preview
                    .iter()
                    .all(|d| (d.center.y - 16.).abs() < 0.001)
            );
            let mut up = event(4, PenPhase::Up, 60.);
            up.surface_position.y = 50.;
            producer.push(up).unwrap();
            engine.render_frame().unwrap();
            let stroke = engine.completed_stroke.as_ref().unwrap().clone();
            assert!(
                stroke
                    .points
                    .iter()
                    .all(|p| (p.position.y - 16.).abs() < 0.001)
            );
            assert_eq!(
                stroke.points.len(),
                3,
                "predicted samples are not document truth"
            );
            assert_eq!(stroke.points[1].pressure, 0.8);
            let pigment = engine.backend.persistent.clone();
            engine.rebuild_all = true;
            engine.render_frame().unwrap();
            assert_eq!(
                engine.backend.persistent, pigment,
                "replay ignores changed rulers"
            );
            engine.set_ruler_snapping(None);
            producer.push(event(5, PenPhase::Down, 3.)).unwrap();
            let mut free = event(6, PenPhase::Up, 30.);
            free.surface_position.y = 35.;
            producer.push(free).unwrap();
            engine.render_frame().unwrap();
            assert_eq!(
                engine
                    .completed_stroke
                    .as_ref()
                    .unwrap()
                    .points
                    .last()
                    .unwrap()
                    .position
                    .y,
                35.
            );
        }
    }

    fn mirrored_at(x: f32) -> layer_core::Ruler {
        layer_core::Ruler::new(layer_core::authored::PortableId::random(), layer_core::RulerGeometry::Symmetry {
            center: Point { x, y: 64. }, end: Point { x, y: 0. }, mode: layer_core::SymmetryMode::Mirror, sections: 2,
        })
    }

    fn paired(dabs: &[Dab], x: f32) -> bool {
        !dabs.is_empty() && dabs.chunks(2).all(|pair| pair.len() == 2 && pair[0].center.y == pair[1].center.y && (pair[0].center.x + pair[1].center.x - 2. * x).abs() < 0.001)
    }

    #[test]
    fn a_symmetry_guide_pairs_live_predicted_and_replayed_contacts_as_one_stroke() {
        let (mut producer, mut engine) = engine("symmetry", 128, 128);
        engine.set_brush(default_brush(DefaultBrushPreset::GPen)).unwrap();
        engine.apply_edit(rulers_edit(engine.document(), vec![mirrored_at(64.)])).unwrap();
        engine.render_frame().unwrap();
        engine.backend.persistent.clear();
        let unpainted = engine.document().target_raster(engine.document().drawing_content().unwrap()).unwrap().clone();
        producer.push(event(1, PenPhase::Down, 4.)).unwrap();
        engine.render_frame().unwrap();
        engine.apply_edit(rulers_edit(engine.document(), vec![mirrored_at(100.)])).unwrap();
        producer.push(event(2, PenPhase::Move, 40.)).unwrap();
        producer.push(PenEvent { flags: SampleFlags::PREDICTED, ..event(3, PenPhase::Move, 50.) }).unwrap();
        engine.render_frame().unwrap();
        assert!(paired(&engine.backend.preview, 64.), "the preview keeps the guide the stroke started with");
        producer.push(event(4, PenPhase::Up, 60.)).unwrap();
        engine.render_frame().unwrap();
        let live = engine.backend.persistent.clone();
        assert!(paired(&live, 64.));
        engine.rebuild_all = true;
        engine.render_frame().unwrap();
        assert_eq!(engine.backend.persistent, live, "a replay repeats the same contacts");
        assert!(engine.undo().unwrap());
        assert_eq!(engine.document().target_raster(engine.document().drawing_content().unwrap()).unwrap(), &unpainted, "one undo removes both sides");
    }

    #[test]
    fn a_paused_or_hidden_guide_and_a_vanished_one_leave_strokes_alone() {
        let paused = layer_core::Ruler { paused: true, ..mirrored_at(64.) };
        for (rulers, snapping, repeated) in [(vec![mirrored_at(64.)], Some(12.), true), (vec![paused], Some(12.), false), (vec![mirrored_at(64.)], None, false), (Vec::new(), Some(12.), false)] {
            let (mut producer, mut engine) = engine("symmetry-off", 128, 128);
            engine.set_brush(default_brush(DefaultBrushPreset::GPen)).unwrap();
            engine.set_ruler_snapping(snapping);
            if !rulers.is_empty() { engine.apply_edit(rulers_edit(engine.document(), rulers)).unwrap(); }
            engine.render_frame().unwrap();
            engine.backend.persistent.clear();
            for (sequence, phase, x) in [(1, PenPhase::Down, 4.), (2, PenPhase::Move, 30.), (3, PenPhase::Up, 40.)] {
                producer.push(event(sequence, phase, x)).unwrap();
                engine.render_frame().unwrap();
            }
            assert_eq!(engine.backend.persistent.iter().any(|dab| dab.center.x > 64.), repeated);
        }
    }

    #[test]
    fn a_full_drawing_refuses_a_contact_with_all_of_its_copies() {
        let style = DabStyle { symmetry: Some(layer_render::DabSymmetry { guide: mirrored_at(512.).geometry.symmetry().unwrap(), placed: false }), ..DabStyle::for_brush(&default_brush(DefaultBrushPreset::GPen), StrokeTool::Brush) };
        let mut room = TileRoom { before: None, plane: layer_core::raster::RasterPlane::Color, layer_planes: 1, pages: [4, 4], free: 1, added: Default::default(), refused: false, watercolor: false };
        let (mut producer, mut painted) = engine("symmetry-room", 128, 128);
        painted.set_brush(default_brush(DefaultBrushPreset::GPen)).unwrap();
        producer.push(event(1, PenPhase::Down, 40.)).unwrap();
        producer.push(event(2, PenPhase::Up, 60.)).unwrap();
        painted.render_frame().unwrap();
        let contact = Dab { center: Point { x: 100., y: 100. }, radii: [8.; 2], ..painted.backend.persistent[0] };
        assert!(!room.admits(style.placements(contact)), "one free tile holds one side only");
        assert_eq!((room.free, room.added.len(), room.refused), (1, 0, true));
        room.free = 2;
        assert!(room.admits(style.placements(contact)));
        assert_eq!((room.free, room.added.len()), (0, 2));
    }

    #[test]
    fn hover_heading_holds_across_pan_zoom_rotate_and_preserves_hover_independent_down() {
        let brush = default_brush(DefaultBrushPreset::PaintMarker);
        let angle_of = |d: Dab| d.rotation[1].atan2(d.rotation[0]);
        let angle_diff = |a: f32, b: f32| (a - b).sin().atan2((a - b).cos()).abs();
        let make_ev = |seq: u64, phase: PenPhase, x: f32, y: f32, ms: u64, rev: u64| {
            let mut e = event(seq, phase, x);
            e.surface_position = Point { x, y };
            e.timestamp_ns = ms * 1_000_000;
            e.view_revision = rev;
            e
        };

        let (_producer, mut eng) = engine("hover-surface-space", 512, 512);
        eng.set_brush(brush.clone()).unwrap();
        let mut hover = DabGenerator::default();
        let mut seq = 1;
        let mut ms = 0;
        let _ = eng.cursor_contacts(make_ev(seq, PenPhase::Hover, 100., 100., ms, 0), &mut hover, 0);
        let mut before_pan = 0.0;
        for step in 1..=15 {
            seq += 1;
            ms += 8;
            let outline = eng.cursor_contacts(
                make_ev(seq, PenPhase::Hover, 100. + 4. * step as f32, 100., ms, 0),
                &mut hover,
                0,
            );
            before_pan = angle_of(outline[0]);
        }
        assert!(angle_diff(before_pan, brush.angle_radians) < 0.05);

        let pan = ViewTransform { revision: 1, surface_to_document: [1., 0., 0., 1., 80., -50.] };
        eng.set_view(view(512, 512), pan);
        seq += 1;
        ms += 8;
        let after_pan = angle_of(eng.cursor_contacts(make_ev(seq, PenPhase::Hover, 160., 100., ms, 1), &mut hover, 0)[0]);
        assert!(angle_diff(after_pan, before_pan) < 1e-5, "pan rotated still pointer: {after_pan} vs {before_pan}");

        let zoom = ViewTransform { revision: 2, surface_to_document: [0.4, 0., 0., 0.4, 80., -50.] };
        eng.set_view(view(512, 512), zoom);
        seq += 1;
        ms += 8;
        let after_zoom = angle_of(eng.cursor_contacts(make_ev(seq, PenPhase::Hover, 160., 100., ms, 2), &mut hover, 0)[0]);
        assert!(angle_diff(after_zoom, before_pan) < 1e-5, "zoom rotated still pointer: {after_zoom} vs {before_pan}");

        let (s, c) = (std::f32::consts::FRAC_PI_4.sin(), std::f32::consts::FRAC_PI_4.cos());
        let rot = ViewTransform { revision: 3, surface_to_document: [c, -s, s, c, 0., 0.] };
        eng.set_view(ViewState { width_px: 512, height_px: 512, document_to_surface: [c, s, -s, c, 0., 0.] }, rot);
        seq += 1;
        ms += 8;
        let rot_dab = eng.cursor_contacts(make_ev(seq, PenPhase::Hover, 160., 100., ms, 3), &mut hover, 0)[0];
        let screen_vec = [
            c.mul_add(rot_dab.rotation[0], -s * rot_dab.rotation[1]),
            s.mul_add(rot_dab.rotation[0], c * rot_dab.rotation[1]),
        ];
        let after_rot_screen = screen_vec[1].atan2(screen_vec[0]);
        assert!(angle_diff(after_rot_screen, before_pan) < 1e-5, "rotate shifted screen outline: {after_rot_screen} vs {before_pan}");

        let run_stroke = |with_hover: bool, drag_down: bool| -> (Option<f32>, Vec<Dab>) {
            let (mut prod, mut e) = engine("hover-into-down", 512, 512);
            e.set_brush(brush.clone()).unwrap();
            let mut h = DabGenerator::default();
            let mut hover_angle = None;
            let mut n = 1u64;
            let mut t_ms = 0u64;
            if with_hover {
                let _ = e.cursor_contacts(make_ev(n, PenPhase::Hover, 100., 100., t_ms, 0), &mut h, 0);
                for step in 1..=12 {
                    n += 1;
                    t_ms += 8;
                    let _ = e.cursor_contacts(make_ev(n, PenPhase::Hover, 100. + 5. * step as f32, 100., t_ms, 0), &mut h, 0);
                }
                for step in 1..=12 {
                    n += 1;
                    t_ms += 8;
                    let out = e.cursor_contacts(make_ev(n, PenPhase::Hover, 160., 100. + step as f32, t_ms, 0), &mut h, 0);
                    hover_angle = Some(angle_of(out[0]));
                }
            }
            n += 1;
            t_ms += 8;
            prod.push(make_ev(n, PenPhase::Down, 160., 112., t_ms, 0)).unwrap();
            if drag_down {
                for step in 1..=8 {
                    n += 1;
                    t_ms += 8;
                    prod.push(make_ev(n, PenPhase::Move, 160., 112. + 5. * step as f32, t_ms, 0)).unwrap();
                }
            }
            n += 1;
            t_ms += 8;
            let end_y = if drag_down { 152. } else { 112. };
            prod.push(make_ev(n, PenPhase::Up, 160., end_y, t_ms, 0)).unwrap();
            e.render_frame_at((t_ms + 20) * 1_000_000).unwrap();
            let stroke = e.completed_stroke.clone().expect("stroke committed");
            let mut dabs = Vec::new();
            DabGenerator::generate(&stroke, e.document().composition().color.space, &mut dabs);
            (hover_angle, dabs)
        };

        let (hover_before_tap, tap_with_hover) = run_stroke(true, false);
        let (_, tap_without_hover) = run_stroke(false, false);
        assert_eq!(tap_with_hover, tap_without_hover, "tap replay must be hover-independent");

        let (hover_before_drag, drag_with_hover) = run_stroke(true, true);
        let (_, drag_without_hover) = run_stroke(false, true);
        assert_eq!(drag_with_hover, drag_without_hover, "drag replay must be hover-independent");

        let hover_ang = hover_before_tap.unwrap();
        let tap_ang = angle_of(tap_with_hover[0]);
        let drag_ang = angle_of(drag_with_hover[0]);
        assert!(angle_diff(hover_ang, drag_ang) < 0.4, "hover={hover_ang} drag_first={drag_ang} tap={tap_ang} hover_drag={:?}", hover_before_drag);
        assert!(angle_diff(hover_ang, tap_ang) > 0.8, "hover={hover_ang} tap={tap_ang} drag={drag_ang}");
    }

    #[test]
    fn hover_heading_resets_at_lift_without_leave_and_matches_fresh_reentry() {
        let brush = default_brush(DefaultBrushPreset::PaintMarker);
        let (mut prod, mut eng) = engine("hover-lift-reset", 512, 512);
        eng.set_brush(brush.clone()).unwrap();
        let make_ev = |seq: u64, phase: PenPhase, x: f32, y: f32, ms: u64| {
            let mut e = event(seq, phase, x);
            e.surface_position = Point { x, y };
            e.timestamp_ns = ms * 1_000_000;
            e
        };
        let angle_of = |d: Dab| d.rotation[1].atan2(d.rotation[0]);
        let angle_diff = |a: f32, b: f32| (a - b).sin().atan2((a - b).cos()).abs();

        let mut hover = DabGenerator::default();
        let mut seq = 1;
        let mut ms = 0;
        let _ = eng.cursor_contacts(make_ev(seq, PenPhase::Hover, 100., 100., ms), &mut hover, 0);
        let mut right_angle = 0.0;
        for step in 1..=12 {
            seq += 1;
            ms += 8;
            let out = eng.cursor_contacts(make_ev(seq, PenPhase::Hover, 100. + 5. * step as f32, 100., ms), &mut hover, 0);
            right_angle = angle_of(out[0]);
        }
        assert!(angle_diff(right_angle, brush.angle_radians) < 0.05);

        seq += 1;
        ms += 8;
        prod.push(make_ev(seq, PenPhase::Down, 160., 100., ms)).unwrap();
        for step in 1..=4 {
            seq += 1;
            ms += 8;
            prod.push(make_ev(seq, PenPhase::Move, 160., 100. + 10. * step as f32, ms)).unwrap();
        }
        for step in 1..=4 {
            seq += 1;
            ms += 8;
            prod.push(make_ev(seq, PenPhase::Move, 160. + 10. * step as f32, 140., ms)).unwrap();
        }
        seq += 1;
        ms += 8;
        prod.push(make_ev(seq, PenPhase::Up, 200., 140., ms)).unwrap();
        eng.render_frame_at((ms + 20) * 1_000_000).unwrap();

        seq += 1;
        ms += 24;
        let lift_hover = make_ev(seq, PenPhase::Hover, 200., 140., ms);
        let after_lift = eng.cursor_contacts(lift_hover, &mut hover, 0);
        let mut fresh = DabGenerator::default();
        let fresh_reentry = eng.cursor_contacts(lift_hover, &mut fresh, 0);
        assert_eq!(after_lift, fresh_reentry, "outline after lift without leave diverged from fresh re-entry");

        seq += 1;
        ms += 8;
        let jitter = make_ev(seq, PenPhase::Hover, 201., 140., ms);
        assert_eq!(eng.cursor_contacts(jitter, &mut hover, 0), eng.cursor_contacts(jitter, &mut fresh, 0));

        seq += 1;
        ms += 8;
        let up_move = make_ev(seq, PenPhase::Hover, 200., 134., ms);
        assert_eq!(eng.cursor_contacts(up_move, &mut hover, 0), eng.cursor_contacts(up_move, &mut fresh, 0));
    }

    #[test]
    fn ruler_input_and_cursor_respect_view_layer_offsets_and_radial_origin() {
        use layer_core::{Ruler, RulerGeometry};
        let (mut producer, mut engine) = engine_with(
            RecordingRenderer::default(),
            Document::new(layer_core::authored::PortableId::random(), 128, 128, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() }),
            view(256, 256),
            ViewTransform {
                revision: 1,
                surface_to_document: [0., 0.5, -0.5, 0., 64., 0.],
            },
        );
        engine
            .set_brush(default_brush(DefaultBrushPreset::GPen))
            .unwrap();
        let mut layer = active_occurrence(engine.document()).clone();
        layer.offset = [3, 5];
        engine
            .apply_edit(replace_occurrence(engine.document(), layer))
            .unwrap();
        engine
            .apply_edit(rulers_edit(engine.document(), vec![Ruler {
                paused: false, layer: None,
                id: layer_core::authored::PortableId::random(),
                geometry: RulerGeometry::Straight {
                    start: Point { x: 0., y: 32. },
                    end: Point { x: 100., y: 32. },
                    parallel: false,
                },
            }]))
            .unwrap();
        let sample = |sequence, phase, p: [f32; 2]| {
            let mut e = event(sequence, phase, 0.);
            e.surface_position = Point {
                x: 2. * p[1],
                y: 2. * (64. - p[0]),
            };
            e
        };
        let mut hover = DabGenerator::default();
        let down = sample(1, PenPhase::Down, [10., 34.]);
        assert!(
            engine
                .cursor_contacts(down, &mut hover, 0)
                .iter()
                .all(|d| (d.center.y - 32.).abs() < 0.001)
        );
        producer.push(down).unwrap();
        engine.render_frame().unwrap();
        let next = sample(2, PenPhase::Move, [40., 45.]);
        let contacts = engine.cursor_contacts(next, &mut hover, 0);
        assert!(!contacts.is_empty());
        assert!(
            contacts.iter().all(|d| (d.center.y - 32.).abs() < 0.001),
            "outline is document-local, not layer-local"
        );
        producer.push(next).unwrap();
        producer.push(sample(3, PenPhase::Up, [60., 45.])).unwrap();
        engine.render_frame().unwrap();
        assert!(
            engine
                .completed_stroke
                .as_ref()
                .unwrap()
                .points
                .iter()
                .all(|p| (p.position.y - 27.).abs() < 0.001)
        );
        engine
            .apply_edit(rulers_edit(engine.document(), vec![Ruler {
                paused: false, layer: None,
                id: layer_core::authored::PortableId::random(),
                geometry: RulerGeometry::Radial {
                    center: Point { x: 16., y: 32. },
                },
            }]))
            .unwrap();
        producer
            .push(sample(4, PenPhase::Down, [16., 32.]))
            .unwrap();
        engine.render_frame().unwrap();
        assert!(
            engine
                .active_ruler_constraint()
                .unwrap()
                .direction
                .is_none()
        );
        let mut prediction = sample(6, PenPhase::Move, [50., 60.]);
        prediction.flags = SampleFlags::PREDICTED;
        producer.push(prediction).unwrap();
        engine.render_frame().unwrap();
        assert!(
            engine
                .active_ruler_constraint()
                .unwrap()
                .direction
                .is_none(),
            "prediction cannot fix the ray"
        );
        producer
            .push(sample(5, PenPhase::Move, [40., 32.]))
            .unwrap();
        engine.render_frame().unwrap();
        assert_eq!(
            engine.active_ruler_constraint().unwrap().direction,
            Some(Point { x: 1., y: 0. })
        );
        producer.push(sample(7, PenPhase::Up, [60., 45.])).unwrap();
        engine.render_frame().unwrap();
        assert!(
            engine
                .completed_stroke
                .as_ref()
                .unwrap()
                .points
                .iter()
                .all(|p| (p.position.y - 27.).abs() < 0.001)
        );
    }

    #[test]
    fn perspective_ruler_picks_nearest_direction_ignores_predictions_and_handles_off_and_on_point() {
        use layer_core::{Perspective, PerspectiveOff, PerspectivePreset, Ruler, RulerGeometry};
        let page = Point { x: 200., y: 200. };
        let sample = |seq, phase, p: [f32; 2], flags| {
            let mut e = event(seq, phase, 0.);
            e.surface_position = Point { x: p[0], y: p[1] };
            e.flags = flags;
            e
        };
        for preset in [
            PerspectivePreset::OnePoint,
            PerspectivePreset::TwoPoint,
            PerspectivePreset::ThreePoint,
            PerspectivePreset::Isometric,
        ] {
            let guide = Perspective::preset(preset, page, None);
            let start = Point { x: 40., y: 150. };
            let targets = guide.targets();
            for (slot, target) in targets.into_iter().enumerate() {
                let dir = Perspective::target_direction(target, start).unwrap();
                for sign in [1.0f32, -1.0f32] {
                    let (mut producer, mut engine) = engine("persp", 200, 200);
                    engine.set_brush(default_brush(DefaultBrushPreset::GPen)).unwrap();
                    engine.set_display_scale(2.0);
                    engine.apply_edit(rulers_edit(engine.document(), vec![Ruler::new(
                        layer_core::authored::PortableId::random(),
                        RulerGeometry::Perspective(guide),
                    )])).unwrap();
                    producer.push(sample(1, PenPhase::Down, [start.x, start.y], SampleFlags::PRIMARY)).unwrap();
                    engine.render_frame().unwrap();
                    assert!(engine.active_ruler_constraint().unwrap().direction.is_none());

                    let near = [start.x + dir.x * sign * 8., start.y + dir.y * sign * 8.];
                    producer.push(sample(2, PenPhase::Move, near, SampleFlags::PRIMARY)).unwrap();
                    engine.render_frame().unwrap();
                    assert!(engine.active_ruler_constraint().unwrap().direction.is_none(), "{preset:?} slot {slot}: 4 screen px stays on start");
                    assert!(engine.builder.real_points().iter().all(|p| (p.position.x - start.x).hypot(p.position.y - start.y) < 0.01));

                    let perp = Point { x: -dir.y, y: dir.x };
                    let pred = [start.x + perp.x * 60., start.y + perp.y * 60.];
                    producer.push(sample(3, PenPhase::Move, pred, SampleFlags::PREDICTED)).unwrap();
                    engine.render_frame().unwrap();
                    assert!(engine.active_ruler_constraint().unwrap().direction.is_none(), "{preset:?} slot {slot}: prediction never picks");

                    let far = [start.x + dir.x * sign * 24., start.y + dir.y * sign * 24.];
                    producer.push(sample(4, PenPhase::Move, far, SampleFlags::PRIMARY)).unwrap();
                    engine.render_frame().unwrap();
                    let picked = engine.active_ruler_constraint().unwrap().direction.unwrap();
                    assert!((picked.x * dir.y - picked.y * dir.x).abs() < 0.001, "{preset:?} slot {slot} sign {sign}: picked {picked:?} vs {dir:?}");

                    let end = [start.x + dir.x * sign * 50. + perp.x * 20., start.y + dir.y * sign * 50. + perp.y * 20.];
                    producer.push(sample(5, PenPhase::Up, end, SampleFlags::PRIMARY)).unwrap();
                    engine.render_frame().unwrap();
                    let stroke = engine.completed_stroke.as_ref().unwrap();
                    assert!(stroke.points.iter().all(|p| ((p.position.x - start.x) * dir.y - (p.position.y - start.y) * dir.x).abs() < 0.01));
                }
            }
        }

        let one = Perspective::preset(PerspectivePreset::OnePoint, page, None);
        let vp = Point { x: 100., y: 100. };
        for (move_to, expect_dir) in [([140., 102.], Point { x: 1., y: 0. }), ([130., 130.], Point { x: 0.707_106_77, y: 0.707_106_77 })] {
            let (mut producer, mut engine) = engine("persp-vp", 200, 200);
            engine.set_brush(default_brush(DefaultBrushPreset::GPen)).unwrap();
            engine.apply_edit(rulers_edit(engine.document(), vec![Ruler::new(
                layer_core::authored::PortableId::random(),
                RulerGeometry::Perspective(one),
            )])).unwrap();
            producer.push(sample(1, PenPhase::Down, [vp.x, vp.y], SampleFlags::PRIMARY)).unwrap();
            producer.push(sample(2, PenPhase::Move, move_to, SampleFlags::PRIMARY)).unwrap();
            engine.render_frame().unwrap();
            let picked = engine.active_ruler_constraint().unwrap().direction.unwrap();
            assert!((picked.x * expect_dir.y - picked.y * expect_dir.x).abs() < 0.01, "on point {move_to:?}: got {picked:?}");
            producer.push(sample(3, PenPhase::Up, move_to, SampleFlags::PRIMARY)).unwrap();
            engine.render_frame().unwrap();
        }

        let mut all_off = one;
        all_off.off = PerspectiveOff::EMPTY;
        for slot in 0..3 { all_off.off.set(slot, true); }
        let mut only_vertical = one;
        only_vertical.off.set(0, true);
        only_vertical.off.set(1, true);
        {
            let (mut producer, mut engine) = engine("persp-off", 200, 200);
            engine.set_brush(default_brush(DefaultBrushPreset::GPen)).unwrap();
            engine.apply_edit(rulers_edit(engine.document(), vec![Ruler::new(
                layer_core::authored::PortableId::random(),
                RulerGeometry::Perspective(only_vertical),
            )])).unwrap();
            producer.push(sample(1, PenPhase::Down, [40., 150.], SampleFlags::PRIMARY)).unwrap();
            producer.push(sample(2, PenPhase::Move, [80., 150.], SampleFlags::PRIMARY)).unwrap();
            producer.push(sample(3, PenPhase::Up, [80., 180.], SampleFlags::PRIMARY)).unwrap();
            engine.render_frame().unwrap();
            assert!(engine.completed_stroke.as_ref().unwrap().points.iter().all(|p| (p.position.x - 40.).abs() < 0.01));
        }

        let stroke_dabs = |rulers: Vec<Ruler>| {
            let (mut producer, mut engine) = engine("persp-unchanged", 200, 200);
            engine.set_brush(default_brush(DefaultBrushPreset::GPen)).unwrap();
            if !rulers.is_empty() {
                engine.apply_edit(rulers_edit(engine.document(), rulers)).unwrap();
            }
            producer.push(sample(1, PenPhase::Down, [30., 40.], SampleFlags::PRIMARY)).unwrap();
            producer.push(sample(2, PenPhase::Move, [70., 65.], SampleFlags::PRIMARY)).unwrap();
            producer.push(sample(3, PenPhase::Up, [110., 80.], SampleFlags::PRIMARY)).unwrap();
            engine.render_frame().unwrap();
            engine.backend.persistent.clone()
        };
        let baseline = stroke_dabs(Vec::new());
        assert_eq!(stroke_dabs(vec![Ruler::new(layer_core::authored::PortableId::random(), RulerGeometry::Perspective(all_off))]), baseline);
        let mut paused = Ruler::new(layer_core::authored::PortableId::random(), RulerGeometry::Perspective(one));
        paused.paused = true;
        assert_eq!(stroke_dabs(vec![paused]), baseline);
    }

    #[test]
    fn persistent_batches_are_incremental_and_preserve_stroke_boundaries() {
        let (mut producer, mut engine) = engine("incremental-batches", 64, 64);
        engine
            .set_instant_feedback(InstantFeedbackConfig {
                enabled: false,
                ..InstantFeedbackConfig::default()
            })
            .unwrap();

        producer.push(event(1, PenPhase::Down, 8.0)).unwrap();
        producer.push(event(2, PenPhase::Move, 20.0)).unwrap();
        engine.render_frame().unwrap();
        producer.push(event(3, PenPhase::Up, 32.0)).unwrap();
        engine.render_frame().unwrap();
        producer.push(event(4, PenPhase::Down, 12.0)).unwrap();
        producer.push(event(5, PenPhase::Up, 40.0)).unwrap();
        engine.render_frame().unwrap();

        let batches = &engine.backend().persistent_batches;
        assert_eq!(batches.len(), 3);
        assert_eq!((batches[0].1, batches[0].2), (true, false));
        assert_eq!((batches[1].1, batches[1].2), (false, true));
        assert_eq!(batches[0].0, batches[1].0);
        assert_ne!(batches[1].0, batches[2].0);
        assert_eq!((batches[2].1, batches[2].2), (true, true));
        assert!(batches.iter().all(|batch| batch.3 > 0));
    }

    #[test]
    fn brush_changes_apply_to_the_next_stroke_only() {
        let (mut producer, mut engine) = engine("brush-snapshot", 64, 64);
        producer.push(event(1, PenPhase::Down, 8.0)).unwrap();
        engine.render_frame().unwrap();

        let next_brush = BrushSnapshot {
            diameter: 40.0,
            stabilization: layer_core::BrushStabilization { strength: 1., ..Default::default() },
            ..BrushSnapshot::default()
        };
        engine.set_brush(next_brush).unwrap();
        producer.push(event(2, PenPhase::Up, 24.0)).unwrap();
        engine.render_frame().unwrap();

        let stroke = engine.completed_stroke.as_ref().unwrap();
        assert_eq!(stroke.brush.diameter, BrushSnapshot::default().diameter);
        assert_eq!(stroke.brush.stabilization, BrushSnapshot::default().stabilization);
    }

    #[test]
    fn vector_strokes_smooth_weigh_and_predict_input_like_raster_strokes() {
        for tool in [ToolKind::Pen, ToolKind::Mouse] {
            let (mut input, mut engine) = engine("vector smoothing", 1024, 512);
            let mut brush = default_brush(DefaultBrushPreset::GPen);
            brush.stabilization.strength = 0.5;
            engine.set_brush(brush).unwrap();
            engine.set_view(ViewState { document_to_surface: [2., 0., 0., 2., 0., 0.], ..view(1024, 512) },
                ViewTransform { revision: 2, surface_to_document: [0.5, 0., 0., 0.5, 0., 0.] });
            let events: Vec<PenEvent> = (0..120u64).map(|i| {
                let mut sample = event(i + 1, if i == 0 { PenPhase::Down } else if i == 119 { PenPhase::Up } else { PenPhase::Move }, 100. + i as f32 * 3.);
                sample.view_revision = 2;
                sample.tool = tool;
                sample.timestamp_ns = 1_000_000_000 + i * 4_000_000;
                sample.surface_position.y = 200. + (i as f32 * 0.05).sin() * 60.;
                sample.pressure = 0.9 - 0.7 * (i as f32 / 119.);
                sample
            }).collect();
            let centers = |samples: Vec<crate::VectorSample>| samples.into_iter().map(|(p, r)| [p[0] as f32, p[1] as f32, r as f32]).collect::<Vec<_>>();
            let same = |drawn: &[[f32; 3]], expected: &[[f32; 3]], label: String| {
                assert_eq!(drawn.len(), expected.len(), "{label}");
                for (a, b) in drawn.iter().zip(expected) { assert!(a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-3), "{label}: {a:?} vs {b:?}"); }
            };
            let mut vector = engine.begin_vector_stroke(1, events[0], [0.; 2], 0.5);
            let mut predicted_frames = 0;
            for (i, sample) in events.iter().enumerate() {
                let (now, presented) = (sample.timestamp_ns, sample.timestamp_ns + 8_000_000);
                input.push(*sample).unwrap();
                if i > 0 { engine.push_vector_stroke(&mut vector, *sample); }
                if sample.phase == PenPhase::Move && i % 2 == 0 {
                    let mut predicted = *sample;
                    predicted.sequence += 1_000;
                    predicted.timestamp_ns = presented;
                    predicted.surface_position.x += 6.;
                    predicted.flags = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::PREDICTED.0);
                    input.push(predicted).unwrap();
                    engine.push_vector_stroke(&mut vector, predicted);
                }
                engine.render_frame_for(now, presented).unwrap();
                if sample.phase == PenPhase::Up { continue; }
                let backend = engine.backend();
                predicted_frames += usize::from(!backend.preview.is_empty() && i % 2 == 0 && tool == ToolKind::Pen);
                same(&centers(vector.preview(Some(now), Some(presented))),
                    &centers(crate::vector_stroke::samples(backend.persistent.iter().chain(&backend.preview))), format!("{tool:?} frame {i}"));
            }
            assert!(tool == ToolKind::Mouse || predicted_frames > 20 && engine.metrics().platform_prediction_frames > 20, "{tool:?}");
            if engine.pending_up.is_some() {
                let now = 1_000_000_000 + 119 * 4_000_000 + u64::from(pen_up_settlement_micros(&engine.settings.brush.stabilization, false)) * 1000;
                engine.render_frame_for(now, now + 8_000_000).unwrap();
            }
            let stroke = engine.completed_stroke.as_ref().unwrap();
            assert_eq!(vector.brush(), &stroke.brush, "{tool:?}");
            let mut raster = Vec::new();
            DabGenerator::generate(stroke, layer_core::color::RgbSpace::Srgb, &mut raster);
            let expected: Vec<_> = raster.iter().map(|dab| [dab.center.x, dab.center.y, dab.radii[0]]).collect();
            same(&centers(vector.samples()), &expected, format!("{tool:?} commit"));
        }
    }

    fn tapered_engine(taper: layer_core::BrushTaper, feedback: bool) -> (InputProducer<PenEvent>, CanvasEngine<RecordingRenderer>) {
        let (input, mut engine) = engine("taper", 1024, 1024);
        let mut brush = default_brush(DefaultBrushPreset::GPen);
        brush.stabilization.strength = 0.;
        brush.taper = taper;
        engine.set_brush(brush).unwrap();
        engine.set_instant_feedback(InstantFeedbackConfig { enabled: feedback, use_platform_prediction: false, ..Default::default() }).unwrap();
        (input, engine)
    }

    fn pen_stroke(first: u64, last: usize, start_ns: u64, at: impl Fn(usize) -> ([f32; 2], f32)) -> Vec<PenEvent> {
        (0..=last)
            .map(|i| {
                let phase = if i == 0 { PenPhase::Down } else if i == last { PenPhase::Up } else { PenPhase::Move };
                let ([x, y], pressure) = at(i);
                let mut sample = event(first + i as u64, phase, x);
                sample.surface_position.y = y;
                sample.pressure = pressure;
                sample.timestamp_ns = start_ns + i as u64 * 4_000_000;
                sample
            })
            .collect()
    }

    fn circle(count: usize) -> Vec<PenEvent> {
        pen_stroke(1, count - 1, 1_000_000_000, |i| {
            let angle = i as f32 / 400.;
            ([512. + 400. * angle.cos(), 512. + 400. * angle.sin()], if i % 2 == 0 { 0.7 } else { 0.85 })
        })
    }

    fn draw_tapered(
        engine: &mut CanvasEngine<RecordingRenderer>,
        input: &mut InputProducer<PenEvent>,
        events: &[PenEvent],
        every: usize,
        mut during: impl FnMut(&mut CanvasEngine<RecordingRenderer>, usize),
    ) -> Vec<(StrokeId, bool, bool, u32)> {
        let first = engine.backend.persistent_batches.len();
        for (i, sample) in events.iter().enumerate() {
            input.push(*sample).unwrap();
            if i % every == every - 1 || i + 1 == events.len() {
                engine.render_frame_at(sample.timestamp_ns).unwrap();
                during(engine, i);
            }
        }
        let mut clock = events.last().unwrap().timestamp_ns;
        while engine.completed_stroke.is_none() || engine.has_pending_input() || engine.has_pending_document_edits() {
            clock += 4_000_000;
            engine.render_frame_at(clock).unwrap();
        }
        engine.backend.persistent_batches[first..].to_vec()
    }

    fn assert_matches_replay(engine: &mut CanvasEngine<RecordingRenderer>, live: &[(StrokeId, bool, bool, u32)]) {
        let mut replay = Vec::new();
        DabGenerator::generate(engine.completed_stroke.as_ref().unwrap(), engine.document().composition().color.space, &mut replay);
        assert_eq!(engine.backend.persistent, replay);
        let first = engine.backend.persistent_batches.len();
        engine.replay_completed().unwrap();
        let mut clock = 9_000_000_000;
        while engine.has_pending_document_edits() || engine.backend.persistent_batches.len() == first {
            clock += 4_000_000;
            engine.render_frame_at(clock).unwrap();
        }
        assert_eq!(engine.backend.persistent, replay);
        let published = &live[live.iter().rposition(|batch| batch.1).unwrap_or(0)..];
        assert_eq!(&engine.backend.persistent_batches[first..], published, "the replay keeps the live slices");
    }

    #[test]
    fn live_taper_slices_match_the_replay_batch_for_batch() {
        for feedback in [false, true] {
            let taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [2., 3.], ..Default::default() };
            let (mut input, mut engine) = tapered_engine(taper, feedback);
            let live = draw_tapered(&mut engine, &mut input, &circle(240), 4, |_, _| {});
            assert!(live.len() > 10, "slices are saved separately: {live:?}");
            assert!(!engine.completed_stroke.as_ref().unwrap().taper_cuts.is_empty());
            let width = |dab: &layer_render::Dab| dab.radii[0] * 2.;
            let persistent = &engine.backend.persistent;
            assert!(width(&persistent[0]) <= 0.15 * 18. && width(persistent.last().unwrap()) <= 0.15 * 18.);
            assert_matches_replay(&mut engine, &live);
        }
    }

    #[test]
    fn ordered_strokes_never_hold_dabs_for_a_mapped_taper() {
        let fixed = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [2., 3.], ..Default::default() };
        for (feedback, moving) in [(false, true), (true, true), (false, false), (true, false)] {
            let draw = |taper| {
                let (mut input, mut engine) = tapered_engine(taper, feedback);
                let mut brush = layer_core::BrushSnapshot { taper, ..Default::default() };
                brush.stabilization.filter = layer_core::InputFilter::Ordered;
                brush.shape.count = 4;
                brush.shape.follow_direction = 1.;
                brush.shape.angle_law = layer_core::AngleLaw::Simultaneous;
                brush.shape.amplitude_law = layer_core::AmplitudeLaw::OneSided;
                engine.set_brush(brush).unwrap();
                let events = if moving { circle(240) } else { pen_stroke(1, 30, 1_000_000_000, |_| ([512.; 2], 0.8)) };
                draw_tapered(&mut engine, &mut input, &events, 4, |_, _| {});
                let mut replay = Vec::new();
                let space = engine.document().composition().color.space;
                DabGenerator::generate(engine.completed_stroke.as_ref().unwrap(), space, &mut replay);
                assert_eq!(engine.backend.persistent, replay);
                replay
            };
            assert_eq!(draw(fixed), draw(Default::default()), "{feedback} {moving}");
        }
    }

    #[test]
    fn auto_taper_tapers_only_strokes_without_pen_pressure() {
        let auto = layer_core::BrushTaper { mode: layer_core::TaperMode::Auto, ..Default::default() };
        for (tool, tapered) in [(ToolKind::Pen, false), (ToolKind::Mouse, true), (ToolKind::Finger, true)] {
            let (mut input, mut engine) = tapered_engine(auto, false);
            let events: Vec<_> = circle(240).into_iter().map(|sample| PenEvent { tool, ..sample }).collect();
            draw_tapered(&mut engine, &mut input, &events, 4, |_, _| {});
            let expected = if tapered {
                layer_core::BrushTaper { mode: layer_core::TaperMode::Auto, fixed_widths: [5.; 2], pointiness: 0.5, ..auto }
            } else {
                layer_core::BrushTaper { mode: layer_core::TaperMode::Off, ..auto }
            };
            assert_eq!(engine.completed_stroke.as_ref().unwrap().brush.taper, expected, "{tool:?}");
            let width = |dab: &layer_render::Dab| dab.radii[0] * 2.;
            assert_eq!(width(&engine.backend.persistent[0]) < 0.5 * 18., tapered, "{tool:?}");
        }
    }

    #[test]
    fn auto_taper_speed_shaped_ends_match_replay_across_gestures() {
        let auto = layer_core::BrushTaper { mode: layer_core::TaperMode::Auto, ..Default::default() };
        for feedback in [false, true] {
            let (mut input, mut engine) = tapered_engine(auto, feedback);
            let make_mouse = |seq: u64, phase: PenPhase, x: f32, t_ns: u64| {
                let mut e = event(seq, phase, x);
                e.tool = ToolKind::Mouse;
                e.surface_position.y = 512.0;
                e.pressure = 1.0;
                e.timestamp_ns = t_ns;
                e
            };
            let flick: Vec<_> = (0..=48)
                .map(|i| {
                    let phase = if i == 0 { PenPhase::Down } else if i == 48 { PenPhase::Up } else { PenPhase::Move };
                    make_mouse(i + 1, phase, 100.0 + i as f32 * 8.0, 1_000_000_000 + i * 6_000_000)
                })
                .collect();
            let live_flick = draw_tapered(&mut engine, &mut input, &flick, 4, |_, _| {});
            let flick_end_r = engine.backend.persistent.last().unwrap().radii[0];
            assert_matches_replay(&mut engine, &live_flick);

            let (mut input, mut engine) = tapered_engine(auto, feedback);
            let mut stop: Vec<_> = (0..=48)
                .map(|i| {
                    let phase = if i == 0 { PenPhase::Down } else { PenPhase::Move };
                    make_mouse(i + 1, phase, 100.0 + i as f32 * 8.0, 2_000_000_000 + i * 6_000_000)
                })
                .collect();
            let tail = *stop.last().unwrap();
            for step in 1..=4u64 {
                let phase = if step == 4 { PenPhase::Up } else { PenPhase::Move };
                stop.push(PenEvent {
                    sequence: tail.sequence + step,
                    phase,
                    timestamp_ns: tail.timestamp_ns + step * 35_000_000,
                    ..tail
                });
            }
            let live_stop = draw_tapered(&mut engine, &mut input, &stop, 4, |_, _| {});
            let stop_end_r = engine.backend.persistent.last().unwrap().radii[0];
            assert_matches_replay(&mut engine, &live_stop);

            assert!(flick_end_r < 2.5, "feedback={feedback}: mouse flick tapers sharply ({flick_end_r})");
            assert!(stop_end_r > 8.5, "feedback={feedback}: mouse stop-then-lift keeps round cap ({stop_end_r})");
        }
    }

    #[test]
    fn dry_live_taper_slices_match_replay_batch_for_batch_and_hold_across_rest() {
        for preset in [DefaultBrushPreset::Pencil, DefaultBrushPreset::PastelBlock] {
            for (feedback, widths) in [(false, [2., 3.]), (true, [2., 3.]), (true, [5., 0.])] {
                let (mut input, mut engine) = engine("dry-taper", 1024, 1024);
                let mut brush = default_brush(preset);
                brush.stabilization.strength = 0.;
                brush.taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: widths, ..Default::default() };
                engine.set_brush(brush).unwrap();
                engine.set_instant_feedback(InstantFeedbackConfig { enabled: feedback, use_platform_prediction: false, ..Default::default() }).unwrap();
                let live = draw_tapered(&mut engine, &mut input, &circle(240), 4, |_, _| {});
                assert!(!engine.backend.persistent.is_empty(), "{preset:?} {widths:?}");
                assert_matches_replay(&mut engine, &live);
            }
        }
        let (mut input, mut rest_engine) = engine("dry-rest", 1024, 1024);
        let mut brush = default_brush(DefaultBrushPreset::Pencil);
        brush.stabilization.strength = 0.;
        brush.taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [5., 5.], ..Default::default() };
        rest_engine.set_brush(brush).unwrap();
        rest_engine.set_instant_feedback(InstantFeedbackConfig { enabled: true, use_platform_prediction: false, ..Default::default() }).unwrap();
        let mut events = pen_stroke(1, 30, 1_000_000_000, |i| ([200. + 4. * i as f32, 512.], 1.));
        let last_move = events[29];
        events.pop();
        for sample in &events { input.push(*sample).unwrap(); }
        rest_engine.render_frame_at(last_move.timestamp_ns).unwrap();
        let released_before = rest_engine.backend.persistent.len();
        rest_engine.render_frame_at(last_move.timestamp_ns + 150_000_000).unwrap();
        assert_eq!(rest_engine.backend.persistent.len(), released_before, "rest freeze never commits held contacts early");
        assert!(rest_engine.backend.preview.iter().any(|d| !d.is_completion())
            && rest_engine.backend.preview.last().is_some_and(|d| d.is_completion()),
            "frozen preview keeps tapered held dabs and end cap");
        input.push(PenEvent { phase: PenPhase::Up, sequence: 31, timestamp_ns: last_move.timestamp_ns + 160_000_000, ..last_move }).unwrap();
        let mut clock = last_move.timestamp_ns + 160_000_000;
        while rest_engine.completed_stroke.is_none() || rest_engine.has_pending_input() || rest_engine.has_pending_document_edits() {
            clock += 4_000_000;
            rest_engine.render_frame_at(clock).unwrap();
        }
        let live = rest_engine.backend.persistent_batches.clone();
        assert_matches_replay(&mut rest_engine, &live);

        let (mut input, mut auto_engine) = engine("dry-auto", 1024, 1024);
        let mut brush = default_brush(DefaultBrushPreset::Pencil);
        brush.stabilization.strength = 0.;
        brush.taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Auto, ..Default::default() };
        auto_engine.set_brush(brush).unwrap();
        auto_engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, use_platform_prediction: false, ..Default::default() }).unwrap();
        for (tool, tapered) in [(ToolKind::Pen, false), (ToolKind::Mouse, true), (ToolKind::Finger, true)] {
            let events: Vec<_> = circle(160).into_iter().map(|sample| PenEvent { tool, ..sample }).collect();
            draw_tapered(&mut auto_engine, &mut input, &events, 4, |_, _| {});
            assert_eq!(auto_engine.completed_stroke.as_ref().unwrap().brush.taper.mode == layer_core::TaperMode::Auto, tapered, "{tool:?}");
        }

        for (correction, kept) in [((0.7, 20.), true), ((0.5, 22.), false)] {
            let (mut input, mut tip_engine) = engine("taper-dry-tip", 256, 128);
            let mut brush = default_brush(DefaultBrushPreset::Pencil);
            brush.taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [5., 5.], ..Default::default() };
            tip_engine.set_brush(brush).unwrap();
            tip_engine.render_frame().unwrap();
            let first = event(1, PenPhase::Down, 4.);
            let mut last = first;
            for index in 0..5u64 {
                last = PenEvent {
                    sequence: index + 1,
                    timestamp_ns: first.timestamp_ns + index * 4_166_667,
                    phase: if index == 0 { PenPhase::Down } else { PenPhase::Move },
                    surface_position: Point { x: 4. + index as f32 * 4., y: 64. },
                    pressure: 0.5,
                    flags: SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0),
                    ..first
                };
                input.push(last).unwrap();
                tip_engine.render_frame_for(last.timestamp_ns, last.timestamp_ns + 8_333_333).unwrap();
            }
            input.push(PenEvent { timestamp_ns: last.timestamp_ns + 16_666_667, surface_position: Point { x: 52., y: 64. },
                flags: SampleFlags::PREDICTED, ..last }).unwrap();
            input.push(PenEvent { pressure: correction.0, surface_position: Point { x: correction.1, y: 64. },
                flags: SampleFlags::CORRECTION, ..last }).unwrap();
            let before = tip_engine.metrics().platform_prediction_frames;
            tip_engine.render_frame_for(last.timestamp_ns + 4_166_667, last.timestamp_ns + 12_500_000).unwrap();
            assert!(tip_engine.metrics().platform_prediction_frames > before, "tapered Pencil correction {correction:?}");
            assert_eq!(!tip_engine.builder.predicted_points().is_empty(), kept, "tapered Pencil correction {correction:?}");
        }
    }

    #[test]
    fn input_without_tilt_draws_dry_brushes_upright_at_their_full_size() {
        use layer_core::DefaultBrushPreset as P;
        for preset in [P::Pencil, P::PointyPencil, P::ShadingPencil, P::Charcoal, P::Chalk, P::PastelBlock, P::Crayon] {
            let dry = default_brush(preset).contact.unwrap().dry.unwrap();
            let upright = dry.poses[0].radii[0].max(dry.poses[0].radii[1]);
            for (tool, flags, long) in [
                (ToolKind::Mouse, SampleFlags::PRIMARY, 1.),
                (ToolKind::Finger, SampleFlags::PRIMARY, 1.),
                (ToolKind::Pen, SampleFlags::PRIMARY, 1.),
                (ToolKind::Pen, SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::MEASURED_TILT.0), upright),
            ] {
                let (mut input, mut engine) = engine("upright", 1024, 1024);
                let mut brush = default_brush(preset);
                (brush.diameter, brush.stabilization.strength) = (18., 0.);
                engine.set_brush(brush).unwrap();
                engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();
                let events: Vec<_> = pen_stroke(1, 40, 1_000_000_000, |i| ([300. + 6. * i as f32, 512.], 1.))
                    .into_iter().map(|sample| PenEvent { tool, flags, ..sample }).collect();
                let mut hover = DabGenerator::default();
                let outline = engine.cursor_contacts(PenEvent { phase: PenPhase::Hover, ..events[0] }, &mut hover, events[0].timestamp_ns);
                draw_tapered(&mut engine, &mut input, &events, 4, |_, _| {});
                let widest = |dabs: &[layer_render::Dab]| dabs.iter().map(|dab| dab.radii[0].max(dab.radii[1])).fold(0f32, f32::max);
                let label = format!("{preset:?} {tool:?} {flags:?}");
                assert!((widest(&engine.backend.persistent) - 9. * long).abs() < 1e-3, "{label}: {}", widest(&engine.backend.persistent));
                assert!((widest(&outline) - 9. * long).abs() < 1e-3, "{label}: hover outline {}", widest(&outline));
            }
        }
    }

    fn wide_fixed_engine(feedback: bool) -> (InputProducer<PenEvent>, CanvasEngine<RecordingRenderer>) {
        let taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [10., 10.], ..Default::default() };
        let (input, mut engine) = tapered_engine(taper, feedback);
        engine.set_brush(BrushSnapshot { diameter: 100., ..engine.configured_brush().clone() }).unwrap();
        (input, engine)
    }

    #[test]
    fn a_fixed_taper_holds_only_its_live_end_zone() {
        let step = 2. * 318. * (0.5f32 / 318.).sin();
        let events = pen_stroke(1, 4000, 1_000_000_000, |i| {
            let angle = i as f32 / 318.;
            ([512. + 318. * angle.cos(), 512. + 318. * angle.sin()], 1.)
        });
        for feedback in [false, true] {
            let (mut input, mut engine) = wide_fixed_engine(feedback);
            let mut spans = Vec::new();
            let live = draw_tapered(&mut engine, &mut input, &events, 4, |engine, _| {
                if engine.active_stroke.is_some() {
                    let accepted = if feedback { engine.finalized_real_points } else { engine.builder.real_points().len() };
                    let released = engine.backend.persistent.last().map_or(0., |dab| dab.contact[2] * 100.);
                    let length = step * accepted.saturating_sub(1) as f32;
                    spans.push((length, length - released));
                }
            });
            let distances: Vec<_> = engine.backend.persistent.iter().map(|dab| dab.contact[2] * 100.).collect();
            let spacing = distances.windows(2).map(|pair| pair[1] - pair[0]).fold(0., f32::max);
            let widest = spans.iter().filter(|(length, _)| *length >= 2000. + 2. * spacing).map(|(_, span)| *span).fold(0., f32::max);
            assert!(widest <= 1000. + spacing + step, "feedback {feedback}: held {widest} px with contacts {spacing} px apart");
            assert!(spans.iter().filter(|(length, _)| *length < 2000.).all(|(length, span)| span == length), "feedback {feedback}: the line is held until it passes both ends");
            assert!(spans.iter().any(|(_, span)| *span < step * 3900.), "feedback {feedback}: contacts are saved during the stroke");
            assert_eq!(live.iter().filter(|batch| batch.1).count(), 1, "feedback {feedback}: the stroke never repairs");
            assert_matches_replay(&mut engine, &live);
        }
    }

    #[test]
    fn a_pressed_fixed_end_or_start_stays_finite_and_no_wider_than_the_pen() {
        let events = pen_stroke(1, 160, 1_000_000_000, |i| {
            let (dx, dy) = [(0., 0.), (0.3, 0.1), (0.1, -0.2), (-0.2, 0.1), (0.4, 0.3)][i % 5];
            if i < 40 { ([300. + dx + 0.05 * i as f32, 384. + dy], (0.05 + 0.03 * i as f32).min(0.8)) } else { ([302. + 3. * (i - 40) as f32, 384.], 0.8) }
        });
        let width = |dab: &layer_render::Dab| dab.radii[0] * 2.;
        let finite = |dab: &layer_render::Dab| {
            [dab.center.x, dab.center.y, dab.flow, dab.hardness].into_iter().chain(dab.radii).chain(dab.rotation).chain(dab.contact).chain(dab.previous_contact).all(f32::is_finite)
        };
        for feedback in [false, true] {
            let frames = |taper| {
                let (mut input, mut engine) = tapered_engine(taper, feedback);
                let mut frames = Vec::new();
                let live = draw_tapered(&mut engine, &mut input, &events, 1, |engine, _| {
                    frames.push(engine.backend.persistent.iter().chain(&engine.backend.preview).copied().collect::<Vec<_>>());
                });
                (frames, engine, live)
            };
            let (plain, ..) = frames(layer_core::BrushTaper::default());
            for lengths in [[0., 4.], [0., 10.], [4., 0.], [10., 0.]] {
                let (tapered, mut engine, live) = frames(layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: lengths, ..Default::default() });
                let mut start = 0f32;
                for (i, (dabs, plain)) in tapered.iter().zip(&plain).enumerate() {
                    let case = format!("{lengths:?}, feedback {feedback}, frame {i}");
                    assert!(dabs.iter().all(finite), "{case}: every dab is finite");
                    assert!(dabs.iter().any(|dab| (dab.center.x - 300.).hypot(dab.center.y - 384.) <= dab.radii[0]), "{case}: the press point stays covered");
                    let widest = plain.iter().map(width).fold(0., f32::max);
                    assert!(dabs.iter().all(|dab| width(dab) <= widest + 1e-3), "{case}: no dab is wider than the untapered {widest}");
                    if lengths[0] == 0. {
                        let drawn = dabs.iter().filter(|dab| dab.contact[2] * 18. <= 1.).map(width).fold(0., f32::max);
                        assert!(drawn >= start - 1e-3, "{case}: the start shrank from {start} to {drawn}");
                        start = drawn;
                    }
                }
                assert_matches_replay(&mut engine, &live);
            }
        }
    }

    #[test]
    fn a_short_fixed_line_holds_its_start_until_it_reaches_both_ends() {
        let taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [10., 10.], ..Default::default() };
        let events = pen_stroke(1, 300, 1_000_000_000, |i| ([100. + 2. * i as f32, 384.], 1.));
        for feedback in [false, true] {
            let (mut input, mut engine) = tapered_engine(taper, feedback);
            let (mut early, mut saved) = (false, false);
            let live = draw_tapered(&mut engine, &mut input, &events, 4, |engine, _| {
                if engine.active_stroke.is_some() {
                    let held = engine.backend.persistent.is_empty();
                    early |= !held && engine.dab_generator.modeled_length() < 360.;
                    saved |= !held;
                }
            });
            assert!(!early && saved, "feedback {feedback}: the start is saved only once the line passes both ends");
            assert_matches_replay(&mut engine, &live);
        }
    }

    #[test]
    fn a_stroke_shorter_than_both_zones_is_held_and_meets_in_the_middle() {
        let events = pen_stroke(1, 300, 1_000_000_000, |i| ([100. + 2. * i as f32, 384.], 1.));
        let (mut input, mut engine) = wide_fixed_engine(false);
        let live = draw_tapered(&mut engine, &mut input, &events, 4, |engine, _| {
            assert!(engine.active_stroke.is_none() || engine.backend.persistent.is_empty(), "the whole stroke is held");
        });
        let saved = &engine.backend.persistent;
        let widest = saved.iter().max_by(|a, b| a.radii[0].total_cmp(&b.radii[0])).unwrap();
        let tips = [saved[0].radii[0], saved.last().unwrap().radii[0]].map(|radius| radius * 2.);
        assert!(tips.iter().all(|tip| *tip <= 0.15 * 100.) && (widest.center.x - 400.).abs() <= 30., "tips {tips:?}, widest at {}", widest.center.x);
        assert_eq!(live.len(), 1, "{live:?}");
        assert_matches_replay(&mut engine, &live);
    }

    fn benchmark_circle(first: u64, count: usize, start_ns: u64) -> Vec<PenEvent> {
        pen_stroke(first, count, start_ns, |i| {
            let seconds = i as f32 * 0.004;
            let angle = 0.05 * std::f32::consts::TAU * seconds;
            ([512. + 318. * angle.cos(), 512. + 318. * angle.sin()], 0.7 + 0.3 * (std::f32::consts::TAU * seconds).sin())
        })
    }

    #[test]
    fn a_wide_fixed_taper_on_a_slow_circle_keeps_its_whole_end() {
        let taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [2., 3.], ..Default::default() };
        let (mut input, mut engine) = tapered_engine(taper, true);
        engine.set_brush(BrushSnapshot { diameter: 100., ..engine.configured_brush().clone() }).unwrap();
        let mut capped = false;
        let live = draw_tapered(&mut engine, &mut input, &benchmark_circle(1, 1250, 1_000_000_000), 4, |engine, _| {
            capped |= engine.active_stroke.as_ref().and_then(|active| active.taper.as_ref()).is_some_and(HeldStroke::capped);
        });
        assert!(!capped, "the held stroke stays under its allowance");
        assert_matches_replay(&mut engine, &live);
    }

    #[test]
    fn a_wide_brush_around_the_benchmark_photo_keeps_its_whole_end() {
        let (mut input, mut engine) = engine("taper", 4248, 2832);
        let mut brush = default_brush(DefaultBrushPreset::GPen);
        brush.diameter = 256.;
        brush.stabilization.strength = 0.;
        brush.taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, ..Default::default() };
        engine.set_brush(brush).unwrap();
        engine.set_instant_feedback(InstantFeedbackConfig { enabled: true, use_platform_prediction: false, ..Default::default() }).unwrap();
        let events = pen_stroke(1, 1000, 1_000_000_000, |i| {
            let t = i as f32 / 1000.;
            let angle = 2.5 * std::f32::consts::PI * t;
            ([1998.6 + 759.5 * angle.cos(), 1294.8 + 759.5 * angle.sin()], 0.7 + 0.3 * (30. * t).sin())
        });
        let mut capped = false;
        draw_tapered(&mut engine, &mut input, &events, 4, |engine, _| {
            capped |= engine.active_stroke.as_ref().and_then(|active| active.taper.as_ref()).is_some_and(HeldStroke::capped);
        });
        assert!(!capped, "the held end of a 256 px stroke stays under its page allowance");
    }

    #[test]
    fn consecutive_wide_strokes_at_the_default_taper_never_repair() {
        let (mut input, mut engine) = engine("taper", 1024, 1024);
        let mut brush = default_brush(DefaultBrushPreset::GPen);
        brush.diameter = 256.;
        brush.taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, ..Default::default() };
        engine.set_brush(brush).unwrap();
        for stroke in 0..5u64 {
            let events = benchmark_circle(1 + stroke * 1000, 600, 1_000_000_000 + stroke * 10_000_000_000);
            let mut capped = false;
            let live = draw_tapered(&mut engine, &mut input, &events, 4, |engine, _| {
                capped |= engine.active_stroke.as_ref().and_then(|active| active.taper.as_ref()).is_some_and(HeldStroke::capped);
            });
            assert!(!capped, "stroke {stroke} reached its allowance");
            assert_eq!(live.iter().filter(|batch| batch.1).count(), 1, "stroke {stroke} repaired");
        }
    }

    #[test]
    fn start_only_tapers_settle_and_match_their_replay() {
        let tap = pen_stroke(1, 2, 1_000_000_000, |_| ([512., 512.], 0.8));
        for feedback in [false, true] {
            for (mode, events) in [
                (layer_core::TaperMode::Fixed, circle(240)),
                (layer_core::TaperMode::Fixed, tap.clone()),
                (layer_core::TaperMode::Proportional, circle(2000)),
                (layer_core::TaperMode::Proportional, tap.clone()),
            ] {
                let taper = layer_core::BrushTaper { mode, fixed_widths: [2., 0.], proportional_shares: [0.5, 0.], ..Default::default() };
                let (mut input, mut engine) = tapered_engine(taper, feedback);
                let live = draw_tapered(&mut engine, &mut input, &events, 4, |_, _| {});
                assert_matches_replay(&mut engine, &live);
            }
        }
    }

    #[test]
    fn an_end_edge_between_a_saved_slice_and_the_held_contacts_matches_the_replay() {
        let taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [2., 3.], ..Default::default() };
        for fade in [4, 8, 12, 16, 24, 40] {
            let events = pen_stroke(1, 150 + fade, 1_000_000_000, |i| match i.checked_sub(150) {
                None => ([100. + 2. * i as f32, 384.], if i % 2 == 0 { 0.7 } else { 0.85 }),
                Some(j) => ([400. + 0.1 * j as f32, 384.], 0.85 - 0.8 * j as f32 / fade as f32),
            });
            let (mut input, mut engine) = tapered_engine(taper, false);
            let live = draw_tapered(&mut engine, &mut input, &events, 4, |_, _| {});
            assert_matches_replay(&mut engine, &live);
        }
    }

    type CappedStroke = (Vec<(StrokeId, bool, bool, u32)>, Vec<layer_render::Dab>, bool);

    fn draw_uncapped_or_capped(
        engine: &mut CanvasEngine<RecordingRenderer>,
        input: &mut InputProducer<PenEvent>,
        events: &[PenEvent],
        every: usize,
    ) -> CappedStroke {
        engine.render_frame_at(events[0].timestamp_ns - 4_000_000).unwrap();
        engine.backend.saw_reset = false;
        let (mut saved, mut capped) = (Vec::new(), false);
        let live = draw_tapered(engine, input, events, every, |engine, i| {
            capped |= engine.active_stroke.as_ref().and_then(|active| active.taper.as_ref()).is_some_and(HeldStroke::capped);
            if i + 1 < events.len() && i + 1 + every >= events.len() {
                saved = engine.backend.persistent.clone();
            }
        });
        assert!(!engine.backend.saw_reset, "the stroke is never repaired");
        assert!(engine.backend.persistent.starts_with(&saved), "what was saved while drawing is what the stroke keeps");
        (live, saved, capped)
    }

    #[test]
    fn long_slow_proportional_lines_keep_what_they_save_while_drawing() {
        let taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Proportional, ..Default::default() };
        let events = pen_stroke(1, 25_000, 1_000_000_000, |i| ([100. + 0.1 * i as f32, 1024. + 200. * (i as f32 * 1e-4).sin()], if i % 2 == 0 { 0.55 } else { 0.65 }));
        for diameter in [18., 30., 60.] {
            let (mut input, mut engine) = engine("taper", 4096, 4096);
            let mut brush = default_brush(DefaultBrushPreset::GPen);
            (brush.diameter, brush.stabilization.strength, brush.taper) = (diameter, 0., taper);
            engine.set_brush(brush).unwrap();
            engine.set_instant_feedback(InstantFeedbackConfig { enabled: true, use_platform_prediction: false, ..Default::default() }).unwrap();
            let (live, saved, _) = draw_uncapped_or_capped(&mut engine, &mut input, &events, 128);
            let length = engine.completed_stroke.as_ref().unwrap().points.windows(2)
                .map(|pair| (pair[1].position.x - pair[0].position.x).hypot(pair[1].position.y - pair[0].position.y)).sum::<f32>();
            let reached = saved.iter().map(|dab| dab.contact[2] * diameter).fold(0., f32::max);
            assert!(reached >= 0.5 * length, "{diameter} px: the start was saved while drawing, up to {reached} of {length}");
            assert_matches_replay(&mut engine, &live);
        }
    }

    #[test]
    fn a_fixed_end_longer_than_the_allowance_is_capped_without_a_repair() {
        let (mut input, mut engine) = engine("taper", 4096, 4096);
        let mut brush = default_brush(DefaultBrushPreset::GPen);
        (brush.diameter, brush.stabilization.strength) = (2048., 0.);
        brush.taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, ..Default::default() };
        engine.set_brush(brush).unwrap();
        let events = pen_stroke(1, 3000, 1_000_000_000, |i| {
            let angle = i as f32 / 750.;
            ([2048. + 1500. * angle.cos(), 2048. + 1500. * angle.sin()], 0.6 + 0.3 * (i as f32 * 0.01).sin())
        });
        let (live, saved, capped) = draw_uncapped_or_capped(&mut engine, &mut input, &events, 4);
        assert!(capped && !saved.is_empty(), "a 2048 px end of 10 widths holds more than its allowance");
        let tip = engine.backend.persistent.last().unwrap();
        assert!(tip.radii[0] * 2. <= 0.15 * 2048., "the capped end still comes to a point: {}", tip.radii[0] * 2.);
        assert_matches_replay(&mut engine, &live);
    }

    #[test]
    fn a_predicted_tip_leaves_the_held_proportional_start_as_it_saves() {
        let taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Proportional, ..Default::default() };
        for diameter in [18., 60.] {
            let (mut input, mut engine) = engine("taper", 4096, 1024);
            let mut brush = default_brush(DefaultBrushPreset::GPen);
            (brush.diameter, brush.stabilization.strength, brush.taper) = (diameter, 0., taper);
            engine.set_brush(brush).unwrap();
            engine.set_instant_feedback(InstantFeedbackConfig { enabled: true, use_platform_prediction: false, ..Default::default() }).unwrap();
            let events = pen_stroke(1, 401, 1_000_000_000, |i| ([256. + 5. * i.min(400) as f32, 384.], 1.));
            let mut shown = Vec::new();
            draw_tapered(&mut engine, &mut input, &events, 1, |engine, i| {
                if i + 2 == events.len() {
                    shown = engine.backend.preview.clone();
                }
            });
            let saved = &engine.backend.persistent;
            let start = |dab: &&layer_render::Dab| dab.center.x < 256. + 1200.;
            let matched: Vec<_> = shown.iter().filter(start).filter_map(|dab| saved.iter().find(|kept| kept.center == dab.center).map(|kept| (dab, kept))).collect();
            assert!(matched.len() > 4, "{diameter} px: the preview draws held contacts");
            for (dab, kept) in matched {
                assert_eq!(dab.radii, kept.radii, "{diameter} px at {}: the preview shapes the held start as the saved stroke", dab.center.x);
            }
        }
    }

    #[test]
    fn a_held_proportional_line_over_its_allowance_freezes_its_zones_without_a_repair() {
        let taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Proportional, proportional_shares: [0.5, 0.5], ..Default::default() };
        for feedback in [false, true] {
            let (mut input, mut engine) = tapered_engine(taper, feedback);
            engine.set_brush(BrushSnapshot { diameter: 1024., ..engine.configured_brush().clone() }).unwrap();
            let events = pen_stroke(1, 3000, 1_000_000_000, |i| ([4. * i as f32, 512.], if i % 2 == 0 { 0.7 } else { 0.85 }));
            let (live, saved, capped) = draw_uncapped_or_capped(&mut engine, &mut input, &events, 4);
            assert!(capped && !saved.is_empty(), "feedback {feedback}: the held line reached its allowance and saved its start");
            assert_matches_replay(&mut engine, &live);
        }
    }

    #[test]
    fn an_end_press_saves_the_light_contacts_before_it_unchanged() {
        let taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [2., 10.], ..Default::default() };
        for feedback in [false, true] {
            let draw = |press: bool| {
                let events = pen_stroke(1, 240, 1_000_000_000, |i| ([100. + 2. * i as f32, 384.], if press && (229..=232).contains(&i) { 1. } else { 0.3 }));
                let (mut input, mut engine) = tapered_engine(taper, feedback);
                let live = draw_tapered(&mut engine, &mut input, &events, 4, |_, _| {});
                assert_matches_replay(&mut engine, &live);
                engine.backend.persistent.iter().filter(|dab| dab.center.x < 538.).copied().collect::<Vec<_>>()
            };
            assert_eq!(draw(true), draw(false), "feedback {feedback}: a press near the lift leaves the light end before it alone");
        }
    }

    #[test]
    fn held_slices_take_sensor_corrections_only_before_their_points_are_consumed() {
        let taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [2., 3.], ..Default::default() };
        for feedback in [false, true] {
            let (mut input, mut engine) = tapered_engine(taper, feedback);
            let mut events = circle(240);
            let mut correction = events[50];
            events[50].flags = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0);
            events[50].pressure = 0.2;
            correction.flags = SampleFlags::CORRECTION;
            correction.pressure = 0.95;
            events.insert(if feedback { 52 } else { 150 }, correction);
            engine.render_frame().unwrap();
            engine.backend.saw_reset = false;
            let live = draw_tapered(&mut engine, &mut input, &events, 4, |_, _| {});
            assert!(!engine.backend.saw_reset, "feedback={feedback}: no correction rebuilds the stroke");
            let accepted = PressureCurve::default().map(if feedback { 0.95 } else { 0.2 });
            assert_eq!(engine.completed_stroke.as_ref().unwrap().points[50].pressure, accepted, "feedback={feedback}");
            assert_matches_replay(&mut engine, &live);
        }
    }

    #[test]
    fn a_tapered_stroke_closed_by_the_input_limit_matches_its_replay() {
        let taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [2., 3.], ..Default::default() };
        for feedback in [false, true] {
            let (mut input, mut canvas) = tapered_engine(taper, feedback);
            canvas.backend_mut().hold_captures = true;
            input.push(event(1, PenPhase::Down, 24.)).unwrap();
            canvas.render_frame().unwrap();
            for sequence in 2..=MAX_CONTACT_POINTS {
                let mut sample = event(sequence as u64, PenPhase::Move, 24. + (sequence % 640) as f32);
                sample.surface_position.y = 24. + (sequence / 640) as f32 * 4.;
                sample.pressure = if sequence % 3 == 0 { 0.5 } else { 0.9 };
                if feedback {
                    canvas.builder.push(sample, TRANSFORM, PressureCurve::default(), None);
                } else {
                    input.push(sample).unwrap();
                    if sequence % 512 == 0 { canvas.render_frame().unwrap(); }
                }
            }
            canvas.render_frame().unwrap();
            while canvas.has_active_stroke() || canvas.has_pending_document_edits() {
                canvas.render_frame().unwrap();
            }
            assert_eq!(canvas.metrics().input_budget_completions, 1, "feedback {feedback}");
            let live = canvas.backend.persistent_batches.clone();
            assert_matches_replay(&mut canvas, &live);
        }
    }

    #[test]
    fn a_held_stroke_is_saved_in_one_batch_at_lift() {
        let taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Proportional, proportional_shares: [0.3, 0.3], ..Default::default() };
        let (mut input, mut engine) = tapered_engine(taper, true);
        let live = draw_tapered(&mut engine, &mut input, &circle(400), 4, |_, _| {});
        assert_eq!(live.len(), 1, "{live:?}");
        assert_eq!(*engine.completed_stroke.as_ref().unwrap().taper_cuts, [400]);
        assert_matches_replay(&mut engine, &live);
    }

    #[test]
    fn the_held_mark_is_drawn_in_every_preview_ahead_of_the_tip() {
        let taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Proportional, proportional_shares: [0.3, 0.3], ..Default::default() };
        let (mut input, mut engine) = tapered_engine(taper, true);
        let events = circle(400);
        let first = events[0].surface_position;
        for (i, sample) in events.iter().take(399).enumerate() {
            input.push(*sample).unwrap();
            if i % 4 == 3 {
                engine.render_frame_at(sample.timestamp_ns).unwrap();
                if i < 40 {
                    continue;
                }
                assert!(engine.backend.persistent.is_empty(), "a Proportional start holds the whole stroke at {i}");
                let preview = &engine.backend.preview;
                let start = preview.first().unwrap();
                assert!((start.center.x - first.x).hypot(start.center.y - first.y) < 1., "the held start leads the preview at {i}");
                assert!(start.radii[0] * 2. <= 0.15 * 18., "the held start is pointed at {i}");
                assert!(preview.windows(2).all(|pair| pair[1].previous[..2] == pair[0].radii), "the preview is one linked chain at {i}");
            }
        }
        let held = engine.active_stroke.as_ref().unwrap().taper.as_ref().unwrap().clone();
        engine.dabs.clear();
        engine.batches.clear();
        engine.build_predicted_preview(None, None, true);
        let shown = engine.batches.iter().filter(|batch| batch.kind == DabBatchKind::Preview).map(|batch| batch.dab_count).sum::<u32>();
        assert!(shown > 0 && held.released() == 0, "an input boundary still shows the held mark");
    }

    #[test]
    fn a_scene_rebuild_keeps_the_slice_cuts() {
        let taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [2., 3.], ..Default::default() };
        let (mut input, mut engine) = tapered_engine(taper, true);
        draw_tapered(&mut engine, &mut input, &circle(240), 4, |_, _| {});
        let cuts = engine.completed_stroke.as_ref().unwrap().taper_cuts.clone();
        let (mut input, mut engine) = tapered_engine(taper, true);
        let live = draw_tapered(&mut engine, &mut input, &circle(240), 4, |engine, i| {
            if i == 119 {
                engine.rebuild_all = true;
            }
        });
        assert_eq!(engine.completed_stroke.as_ref().unwrap().taper_cuts, cuts);
        let mut replay = Vec::new();
        DabGenerator::generate(engine.completed_stroke.as_ref().unwrap(), engine.document().composition().color.space, &mut replay);
        assert_eq!(engine.backend.persistent, replay);
        assert!(!live.is_empty());
    }

    #[test]
    fn smoothing_committed_ink_matches_replay_across_delivery_cadences() {

            for feedback in [false, true] {
                let mut reference = None;
                for cadence in [1, 7, 256] {
                    let (mut input, mut engine) = engine("smoothing replay", 1024, 512);
                    let mut brush = default_brush(DefaultBrushPreset::GPen);
                    brush.diameter = 8.;
                    brush.stabilization.strength = 0.5;

                    engine.set_brush(brush).unwrap();
                    engine.set_instant_feedback(InstantFeedbackConfig { enabled: feedback, use_platform_prediction: false, ..Default::default() }).unwrap();
                    let mut prefix = Vec::new();
                    for i in 0..180 {
                        let mut sample = event(i + 1, if i == 0 { PenPhase::Down } else if i == 179 { PenPhase::Up } else { PenPhase::Move }, 100. + i as f32 * 2.);
                        sample.timestamp_ns = 1_000_000_000 + i * 4_000_000;
                        sample.surface_position.y = 100. + (i as f32 * 0.04).sin() * 30.;
                        input.push(sample).unwrap();
                        if i % cadence == 0 || i == 179 {
                            engine.render_frame_for(sample.timestamp_ns, sample.timestamp_ns + 8_000_000).unwrap();
                            assert!(engine.backend.persistent.starts_with(&prefix), "Curve fit: committed prefix is immutable");
                            prefix = engine.backend.persistent.clone();
                        }
                    }
                    if engine.pending_up.is_some() {
                        let now = 1_000_000_000 + 179 * 4_000_000 + u64::from(pen_up_settlement_micros(&engine.settings.brush.stabilization, false)) * 1000;
                        engine.render_frame_for(now, now + 8_000_000).unwrap();
                    }
                    let stroke = engine.completed_stroke.as_ref().unwrap();
                    assert_eq!(stroke.points.len(), 180);
                    assert_eq!(stroke.points.last().unwrap().position.x, 458.);
                    let mut restored = (**stroke).clone();
                    restored.brush = serde_json::from_slice(&serde_json::to_vec(&stroke.brush).unwrap()).unwrap();
                    assert_eq!(restored, **stroke);
                    let mut replay = Vec::new();
                    DabGenerator::generate(&restored, engine.document().composition().color.space, &mut replay);
                    assert_eq!(engine.backend.persistent, replay, "Curve fit, feedback={feedback}, cadence={cadence}");
                    assert!(engine.backend.preview.is_empty());
                    if let Some(reference) = &reference { assert_eq!(reference, &replay); } else { reference = Some(replay); }
                }
            }

    }

    #[test]
    fn recorded_curve_preview_has_no_hook_and_pen_up_matches_replay() {
        use crate::brush::PositionField;
        use crate::recording::{Event, Record};
        let records = crate::recording::read(include_bytes!("../tests/data/wacom-pro-27.capystrokes").as_slice()).unwrap();
        let begin = records.iter().position(|r| matches!(r, Record::Begin { id: 49, .. })).unwrap();
        let first = records[..begin].iter().rposition(|r| matches!(r, Record::Raw { event, .. } if event.phase == PenPhase::Down)).unwrap();
        let (mut input, mut engine) = engine("recorded curve tail", 8192, 8192);
        let mut brush = default_brush(DefaultBrushPreset::GPen);
        brush.diameter = 8.;
        brush.stabilization.strength = 0.5;
        engine.set_brush(brush).unwrap();
        let mut start = 0;
        let mut last_time = 0;
        let mut policy = crate::recording::Policy { config: InstantFeedbackConfig::default(), transform: [1.,0.,0.,1.,0.,0.] };
        let mut checked = false;
        for record in &records[first..] {
            match record {
                Record::Raw { event, transform, pressure, .. } => {
                    engine.set_view(ViewState { width_px: 8192, height_px: 8192, document_to_surface: policy.transform }, *transform);
                    engine.set_pressure_curve(pressure.clone().into());
                    last_time = event.timestamp_ns;
                    input.push(*event).unwrap();
                }
                Record::Begin { policy: recorded, .. } | Record::Predictor(Event::Policy(recorded)) => {
                    if let Record::Begin { timestamp_ns, .. } = record { start = *timestamp_ns; }
                    policy = *recorded;
                    policy.config.enabled = true;
                    policy.config.use_platform_prediction = false;
                    policy.config.prediction_horizon_micros = 8000;
                    engine.set_instant_feedback(policy.config).unwrap();
                }
                Record::Predictor(Event::Query(query, now, _)) => {
                    let clock = start + u64::from(*now) * 1000;
                    engine.render_frame_for(clock, clock + 8_000_000).unwrap();
                    if *query == 427 {
                        let latest = *engine.builder.real_points().last().unwrap();
                        let preview = &engine.active_stroke.as_ref().unwrap().tip.curve_preview;
                        let end = preview.endpoint(latest).unwrap().elapsed_micros;
                        let y = |time| { let p = preview.sample(time).0; policy.transform[1] * p.x + policy.transform[3] * p.y };
                        let mut previous = y(f64::from(latest.elapsed_micros) * 1e-6);
                        let mut reversal = 0.;
                        for i in 1..=256 {
                            let time = (f64::from(latest.elapsed_micros) + f64::from(end - latest.elapsed_micros) * i as f64 / 256.) * 1e-6;
                            let next = y(time);
                            reversal += (previous - next).max(0.);
                            previous = next;
                        }
                        assert!(reversal < 0.2, "recorded preview hook: {reversal} physical pixels");
                        checked = true;
                    }
                }
                Record::End { cancelled, interrupted } => {
                    assert!(!cancelled && !interrupted);
                    engine.render_frame_for(last_time, last_time + 8_000_000).unwrap();
                    let clock = last_time + 100_000_000;
                    engine.render_frame_for(clock, clock + 8_000_000).unwrap();
                    break;
                }
                _ => (),
            }
        }
        assert!(checked);
        assert!(engine.pending_up.is_none());
        let stroke = engine.completed_stroke.as_ref().unwrap();
        let endpoint = stroke.points.last().unwrap().position;
        let rendered = engine.backend.persistent.last().unwrap().center;
        assert!((rendered.x - endpoint.x).hypot(rendered.y - endpoint.y) < 0.001);
        let mut replay = Vec::new();
        DabGenerator::generate(stroke, engine.document().composition().color.space, &mut replay);
        assert_eq!(engine.backend.persistent, replay);
        assert!(engine.backend.preview.is_empty());
    }

    #[test]
    fn smoothing_strength_reduces_preview_reach_on_the_fitted_curve() {
        use crate::brush::PositionField;
        let mut offsets = Vec::new();
        for strength in [0.06, 0.5, 1.] {
            let (mut input, mut engine) = engine("initial preview tracking", 2048, 512);
            let mut brush = default_brush(DefaultBrushPreset::GPen);
            brush.diameter = 8.;

            brush.stabilization.strength = strength;
            engine.set_brush(brush).unwrap();
            engine.set_instant_feedback(InstantFeedbackConfig { use_platform_prediction: false, prediction_horizon_micros: 8000, ..Default::default() }).unwrap();
            let mut tips = Vec::new();
            for i in 0..100 {
                let mut sample = event(i + 1, if i == 0 { PenPhase::Down } else { PenPhase::Move }, 100. + i as f32 * 2.);
                sample.timestamp_ns = 1_000_000_000 + i * 4_000_000;
                input.push(sample).unwrap();
                engine.render_frame_for(sample.timestamp_ns, sample.timestamp_ns + 8_000_000).unwrap();
                if i > 30 {
                    let active = engine.active_stroke.as_ref().unwrap();
                    let source = active.tip.curve_preview.endpoint(*engine.builder.real_points().last().unwrap()).unwrap().elapsed_micros;
                    let tip = active.tip.curve_preview.sample(f64::from(source) * 1e-6).0;
                    assert!(tip.x <= sample.surface_position.x + 4.01, "strength={strength}, tip={tip:?}, pen={:?}", sample.surface_position);
                    tips.push(tip);
                }
            }
            offsets.push(tips.last().unwrap().x - 298.);
        }
        assert!(offsets[0] > offsets[1] && offsets[1] > offsets[2] && offsets[2] < 0., "{offsets:?}");
    }

    #[test]
    fn smoothed_preview_of_a_spaced_brush_follows_the_pen() {
        let (mut input, mut engine) = engine("spaced smoothing preview", 1600, 1000);
        let mut brush = default_brush(DefaultBrushPreset::Smudge);
        brush.diameter = 300.;
        brush.stabilization.strength = 0.06;
        engine.set_brush(brush).unwrap();
        engine.set_instant_feedback(InstantFeedbackConfig { use_platform_prediction: false, ..Default::default() }).unwrap();
        for i in 0..120 {
            let mut sample = event(i + 1, if i == 0 { PenPhase::Down } else { PenPhase::Move }, 480. + i as f32 * 1.78);
            sample.timestamp_ns = 1_000_000_000 + i * 4_166_667;
            input.push(sample).unwrap();
            engine.render_frame_for(sample.timestamp_ns, sample.timestamp_ns + 8_333_333).unwrap();
            let tip = engine.backend.preview.last().map(|dab| dab.center.x);
            assert!(i < 30 || tip.is_some_and(|x| (x - sample.surface_position.x).abs() < 15.), "sample {i}: preview tip {tip:?}, pen {}", sample.surface_position.x);
        }
    }

    #[test]
    fn disabling_prediction_publishes_curve_fit_without_a_smoothing_wait() {

            for strength in [0.06, 0.3, 1.] {
                let (mut input, mut engine) = engine("no prediction wait", 1024, 512);
                let mut brush = default_brush(DefaultBrushPreset::GPen);

                brush.stabilization.strength = strength;
                engine.set_brush(brush).unwrap();
                engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();
                for i in 0..50 {
                    let mut sample = event(i + 1, if i == 0 { PenPhase::Down } else if i == 49 { PenPhase::Up } else { PenPhase::Move }, 100. + i as f32 * 4.);
                    sample.timestamp_ns = 1_000_000_000 + i * 4_000_000;
                    input.push(sample).unwrap();
                    engine.render_frame_for(sample.timestamp_ns, sample.timestamp_ns + 8_000_000).unwrap();
                    assert!(engine.pending_up.is_none());
                    if let Some(active) = engine.active_stroke.as_ref() {
                        assert!(!active.feedback.enabled);
                        assert!(!active.tip.curve_preview.is_present());
                        assert!(engine.dab_generator.modeled_position().is_some());
                    }
                }
                assert_eq!(engine.metrics.committed_strokes, 1);
                assert!(engine.backend.preview.is_empty());
                let mut replay = Vec::new();
                DabGenerator::generate(engine.completed_stroke.as_ref().unwrap(), engine.document().composition().color.space, &mut replay);
                assert_eq!(engine.backend.persistent, replay);
            }

    }

    fn settling_stroke() -> (InputProducer<PenEvent>, CanvasEngine<RecordingRenderer>, PenEvent) {
        settling_stroke_with_frame_offset(0)
    }

    fn settling_stroke_with_frame_offset(frame_offset_ns: u64) -> (InputProducer<PenEvent>, CanvasEngine<RecordingRenderer>, PenEvent) {
        let (mut input, mut engine) = engine("settling", 2048, 512);
        let mut brush = default_brush(DefaultBrushPreset::GPen);
        brush.diameter = 8.;
        brush.stabilization.strength = 1.;

        engine.set_brush(brush).unwrap();
        engine.set_instant_feedback(InstantFeedbackConfig { use_platform_prediction: false, ..Default::default() }).unwrap();
        let mut last = event(1, PenPhase::Down, 100.);
        for index in 0..200 {
            last = PenEvent { sequence: index + 1, timestamp_ns: 1_000_000_000 + index * 4_000_000,
                phase: if index == 0 { PenPhase::Down } else { PenPhase::Move },
                surface_position: Point { x: 100. + index as f32 * 4., y: 100. }, ..last };
            input.push(last).unwrap();
            engine.render_frame_for(last.timestamp_ns + frame_offset_ns, last.timestamp_ns + frame_offset_ns + 8_000_000).unwrap();
        }
        let committed = engine.backend.persistent.clone();
        last.phase = PenPhase::Up;
        last.surface_position.y += 30.;
        last.flags = SampleFlags::ESTIMATED;
        last.sequence += 1;
        last.timestamp_ns += 1_000_000;
        input.push(last).unwrap();
        engine.render_frame_for(last.timestamp_ns + frame_offset_ns, last.timestamp_ns + frame_offset_ns + 8_000_000).unwrap();
        assert!(engine.pending_up.is_some());
        assert_eq!(engine.backend.persistent, committed);
        (input, engine, last)
    }

    fn ink_gap(dab: &Dab, point: Point, share: f32, slack: f32) -> f32 {
        let [dx, dy] = dab.motion;
        let (qx, qy) = (point.x - dab.center.x + dx, point.y - dab.center.y + dy);
        let (from, grow) = (share * dab.previous[0] + slack, share * (dab.radii[0] - dab.previous[0]));
        let length = dx * dx + dy * dy;
        let along = qx * dx + qy * dy;
        let t = if length <= grow * grow {
            if grow > 0. { 1. } else { 0. }
        } else {
            let height = (qx * qx + qy * qy - along * along / length).max(0.).sqrt();
            ((along + grow * height / (1. - grow * grow / length).sqrt()) / length).clamp(0., 1.)
        };
        (qx - t * dx).hypot(qy - t * dy) - (from + t * grow)
    }

    fn inked(dabs: &[Dab], point: Point, share: f32, slack: f32) -> bool {
        dabs.iter().any(|dab| ink_gap(dab, point, share, slack) <= 0.)
    }

    fn samples_inside(dab: &Dab, step: f32) -> impl Iterator<Item = Point> + '_ {
        let (lo, hi) = ink_bounds(dab);
        let [x, y] = [(lo[0] / step).ceil() as i32, (lo[1] / step).ceil() as i32];
        let columns = ((hi[0] / step).floor() as i32 - x + 1).max(0);
        (0..columns * ((hi[1] / step).floor() as i32 - y + 1).max(0))
            .map(move |index| Point { x: (x + index % columns) as f32 * step, y: (y + index / columns) as f32 * step })
            .filter(move |point| ink_gap(dab, *point, 0.96, 0.) <= 0.)
    }

    fn near(dabs: &[Dab], dab: &Dab) -> Vec<Dab> {
        let (lo, hi) = ink_bounds(dab);
        dabs.iter()
            .filter(|other| {
                let (a, b) = ink_bounds(other);
                a[0] <= hi[0] && a[1] <= hi[1] && b[0] >= lo[0] && b[1] >= lo[1]
            })
            .copied()
            .collect()
    }

    fn ink_bounds(dab: &Dab) -> ([f32; 2], [f32; 2]) {
        let reach = dab.radii[0].max(dab.previous[0]);
        let start = [dab.center.x - dab.motion[0], dab.center.y - dab.motion[1]];
        ([dab.center.x.min(start[0]) - reach, dab.center.y.min(start[1]) - reach],
            [dab.center.x.max(start[0]) + reach, dab.center.y.max(start[1]) + reach])
    }

    fn landing_ink_errors(brush: BrushSnapshot, scale: f32, turn: f32, events: usize) -> Vec<[usize; 2]> {
        let (ink, frames) = landing_frames(brush, scale, turn, events);
        landing_frame_errors(&ink, &frames, scale)
    }

    type LandingFrame = (usize, Vec<Dab>, bool);

    fn landing_frames(brush: BrushSnapshot, scale: f32, turn: f32, events: usize) -> (Vec<Dab>, Vec<LandingFrame>) {
        let (mut input, mut engine) = engine_with(
            RecordingRenderer::default(),
            Document::new(layer_core::authored::PortableId::random(), 9504, 6336, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() }),
            ViewState { document_to_surface: [scale, 0., 0., scale, 0., 0.], ..view((9504. * scale) as u32, (6336. * scale) as u32) },
            ViewTransform { revision: 1, surface_to_document: [1. / scale, 0., 0., 1. / scale, 0., 0.] },
        );
        engine.set_brush(brush).unwrap();
        engine.set_instant_feedback(InstantFeedbackConfig { use_platform_prediction: false, prediction_horizon_micros: 16_000, ..Default::default() }).unwrap();
        let mut frames = Vec::new();
        let mut clock = 1_000_000_000;
        for sample in pen_stroke(1, events - 1, clock, |i| {
            let angle = i as f32 * turn;
            ([scale * (4752. + 2851. * angle.cos()), scale * (3168. + 1900. * angle.sin())], 1.)
        }) {
            input.push(sample).unwrap();
            while clock <= sample.timestamp_ns || sample.phase == PenPhase::Up && engine.completed_stroke.is_none() {
                engine.render_frame_for(clock, clock + 8_000_000).unwrap();
                frames.push((engine.backend.persistent.len(), engine.backend.preview.clone(), engine.pending_up.is_some()));
                clock += 8_333_333;
            }
        }
        (engine.backend.persistent.clone(), frames)
    }

    fn landing_frame_errors(ink: &[Dab], frames: &[LandingFrame], scale: f32) -> Vec<[usize; 2]> {
        let slack = 0.5 / scale;
        let step = |dabs: &[Dab]| dabs.iter().map(|dab| dab.radii[0].max(dab.previous[0])).fold(0., f32::max) / 16.;
        frames.windows(2).filter(|pair| pair[1].2).map(|pair| {
            let (before, (persistent, preview, _)) = (&pair[0].1, &pair[1]);
            let shown: Vec<Dab> = preview.iter().chain(&ink[..*persistent]).copied().collect();
            let lost = before.iter().map(|dab| {
                let (committed, shown) = (near(ink, dab), near(&shown, dab));
                samples_inside(dab, step(before))
                    .filter(|point| inked(&committed, *point, 0.96, 0.) && !inked(&shown, *point, 1.04, slack))
                    .count()
            }).sum();
            let extra = preview.iter().map(|dab| {
                let committed = near(ink, dab);
                samples_inside(dab, step(preview)).filter(|point| !inked(&committed, *point, 1.04, slack)).count()
            }).sum();
            [lost, extra]
        }).collect()
    }

    #[test]
    fn a_stabilized_two_tip_landing_never_shows_a_dab_further_along_the_path_than_one_it_hides() {
        let paintbrush = default_brush(DefaultBrushPreset::Paintbrush);
        let stabilization = layer_core::BrushStabilization { strength: 1., ..paintbrush.stabilization };
        let dense = BrushSnapshot {
            diameter: 40.,
            stabilization,
            second_brush: Some(second_brush_test(layer_core::SecondBrushJoin::Multiply, 1., 1., 0.25, 2)),
            ..paintbrush.clone()
        };
        let sparse = BrushSnapshot {
            diameter: 10.,
            spacing: 1.,
            stabilization,
            shape: layer_core::BrushShape { count: 2, ..paintbrush.shape },
            second_brush: Some(second_brush_test(layer_core::SecondBrushJoin::Multiply, 0.5, 4., 10., 1)),
            ..paintbrush
        };
        for (label, brush, turn) in [("dense", &dense, 0.0166), ("dense", &dense, 0.08), ("sparse", &sparse, 0.003)] {
            let (ink, frames) = landing_frames(brush.clone(), 1., turn, 60);
            let landing: Vec<_> = frames.iter().filter(|frame| frame.2).collect();
            assert!(landing.len() > 1, "{label}: the stabilized stroke lands over several frames");
            let main_d = brush.diameter.max(0.01);
            let second_d = brush.active_second_brush().unwrap().resolved_diameter(brush.resolved_diameter()).max(0.01);
            for (persistent, preview, _) in landing {
                let mut unmatched: Vec<&Dab> = ink[..*persistent].iter().chain(preview).collect();
                let shown: Vec<bool> = ink.iter().map(|dab| {
                    unmatched.iter().position(|candidate| *candidate == dab).map(|index| unmatched.swap_remove(index)).is_some()
                }).collect();
                let edge = |visible: bool, pick: fn(f32, f32) -> f32, start: f32| {
                    ink.iter().zip(&shown).filter(|(_, shown)| **shown == visible)
                        .map(|(dab, _)| dab.contact[2] * if dab.is_second_tip() { second_d } else { main_d })
                        .fold(start, pick)
                };
                let (last_shown, first_hidden) = (edge(true, f32::max, 0.), edge(false, f32::min, f32::INFINITY));
                assert!(last_shown < first_hidden, "{label} turn {turn}: shown to {last_shown} while hiding from {first_hidden}");
            }
        }
    }

    #[test]
    fn landing_frames_show_only_the_final_stroke_and_keep_what_the_frame_before_shares_with_it() {
        let pen = default_brush(DefaultBrushPreset::GPen);
        let taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [10., 10.], ..Default::default() };
        let proportional = layer_core::BrushTaper { mode: layer_core::TaperMode::Proportional, proportional_shares: [0.25, 0.25], ..Default::default() };
        let smoothed = layer_core::BrushStabilization { strength: 1., ..pen.stabilization };
        let errors: Vec<_> = [
            ("wide", BrushSnapshot { diameter: 2000., ..pen.clone() }, 0.3, 0.0166, 228),
            ("tapered", BrushSnapshot { diameter: 100., taper, ..pen.clone() }, 1., 0.0166, 228),
            ("smoothed taper", BrushSnapshot { diameter: 100., taper, stabilization: smoothed, ..pen.clone() }, 1., 0.0166, 228),
            ("blotty", BrushSnapshot { taper: proportional, ..default_brush(DefaultBrushPreset::BlottyInk) }, 1., 0.0166, 228),
            ("thin", pen.clone(), 1., 0.0166, 228),
            ("fast", pen, 1., 0.0497, 76),
            ("airbrush", BrushSnapshot { diameter: 100., ..default_brush(DefaultBrushPreset::Airbrush) }, 1., 0.0166, 228),
            ("eraser", BrushSnapshot { diameter: 15., ..default_brush(DefaultBrushPreset::Eraser) }, 1., 0.0166, 228),
        ]
        .into_iter()
        .map(|(label, brush, scale, turn, events)| (label, landing_ink_errors(brush, scale, turn, events)))
        .collect();
        assert!(errors.iter().all(|(_, errors)| !errors.is_empty() && errors.iter().all(|error| *error == [0, 0])), "[lost, extra] samples per landing frame: {errors:?}");
    }

    #[test]
    fn sensor_corrections_queued_behind_pen_up_keep_the_landing_tail_on_screen() {
        let mut brush = default_brush(DefaultBrushPreset::GPen);
        brush.stabilization.strength = 0.1;
        let estimated = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0);
        let stroke: Vec<_> = pen_stroke(1, 72, 1_000_000_000, |i| ([100. + i as f32 * 12., 256. + (i as f32 * 0.05).sin() * 40.], 0.5))
            .into_iter()
            .map(|sample| PenEvent { flags: estimated, ..sample })
            .collect();
        let up = stroke.last().unwrap().timestamp_ns;
        let errors: Vec<_> = [(false, 6_000_000), (false, 12_000_000), (true, 6_000_000), (true, 12_000_000), (true, 21_000_000)].map(|(platform, latency)| {
            let (mut input, mut engine) = engine("late corrections", 2048, 512);
            engine.set_brush(brush.clone()).unwrap();
            engine.set_instant_feedback(InstantFeedbackConfig { use_platform_prediction: platform, ..Default::default() }).unwrap();
            let mut arrivals: Vec<_> = stroke
                .iter()
                .flat_map(|sample| [(sample.timestamp_ns, *sample),
                    (sample.timestamp_ns + latency, PenEvent { flags: SampleFlags::CORRECTION, pressure: 0.4, ..*sample })])
                .collect();
            arrivals.sort_by_key(|(arrival, _)| *arrival);
            let mut arrivals = arrivals.into_iter().peekable();
            let mut frames = Vec::new();
            let mut clock = 1_000_000_000;
            while clock < up + 100_000_000 {
                let mut latest = None;
                while let Some((_, sample)) = arrivals.next_if(|(arrival, _)| *arrival <= clock) {
                    input.push(sample).unwrap();
                    if !sample.flags.contains(SampleFlags::CORRECTION) { latest = Some(sample); }
                }
                if platform && let Some(sample) = latest.filter(|sample| sample.phase == PenPhase::Move) {
                    let position = Point { x: sample.surface_position.x + 24., ..sample.surface_position };
                    input.push(PenEvent { timestamp_ns: sample.timestamp_ns + 8_000_000, surface_position: position, flags: SampleFlags::PREDICTED, ..sample }).unwrap();
                }
                engine.render_frame_for(clock, clock + 8_333_333).unwrap();
                frames.push((engine.backend.persistent.len(), engine.backend.preview.clone(), engine.pending_up.is_some()));
                clock += 8_333_333;
            }
            assert_eq!(engine.metrics.committed_strokes, 1);
            (platform, latency, landing_frame_errors(&engine.backend.persistent, &frames, 1.))
        }).into();
        assert!(errors.iter().all(|(_, _, errors)| !errors.is_empty() && errors.iter().all(|[lost, _]| *lost == 0)),
            "(platform prediction, correction latency, [lost, extra] samples per landing frame): {errors:?}");
    }

    #[test]
    fn pen_up_settlement_uses_frame_clock_with_old_event_times() {
        let offset = 30 * 24 * 60 * 60 * 1_000_000_000;
        let (_, mut engine, up) = settling_stroke_with_frame_offset(offset);
        assert!(engine.pending_up.is_some());
        engine.render_frame_at(up.timestamp_ns + offset + 1_000_000).unwrap();
        assert!(engine.has_active_stroke());
        assert_eq!(engine.metrics.committed_strokes, 0);
        engine.render_frame_at(up.timestamp_ns + offset + 40_000_000).unwrap();
        assert!(!engine.has_active_stroke());
        assert_eq!(engine.metrics.committed_strokes, 1);
        assert!(engine.can_undo());
    }

    #[test]
    fn pen_up_lands_on_final_ink_before_publishing_its_raster_boundary() {
        let (_, mut engine, up) = settling_stroke();
        let final_point = engine.builder.real_points().last().unwrap().position;
        let mut distances = Vec::new();
        for milliseconds in [0, 8, 16, 24, 31] {
            engine.render_frame_for(up.timestamp_ns + milliseconds * 1_000_000, up.timestamp_ns + milliseconds * 1_000_000).unwrap();
            let latest = *engine.builder.real_points().last().unwrap();
            let point = engine.active_stroke.as_ref().unwrap().tip.curve_preview.endpoint(latest).map_or(final_point, |point| point.position);
            distances.push((point.x - final_point.x).hypot(point.y - final_point.y));
            assert_eq!(engine.metrics.committed_strokes, 0);
            assert!(!engine.backend.preview.is_empty());
            assert_eq!(engine.builder.real_points().len(), 201);
        }
        assert!(distances[0] > 0.001);
        assert!(distances[3] < distances[2] && distances[4] < distances[3], "late landing: {distances:?}");
        assert!(distances[3] - distances[4] < distances[2] - distances[3], "late corrections shrink: {distances:?}");
        assert!(distances[4] < distances[0] * 0.02);
        let landing_radii = engine.backend.preview.last().unwrap().radii;
        engine.render_frame_for(up.timestamp_ns + 32_000_000, up.timestamp_ns + 32_000_000).unwrap();
        assert!(!engine.has_active_stroke());
        assert!(engine.backend.preview.is_empty());
        assert_eq!(engine.metrics.committed_strokes, 1);
        let final_radii = engine.backend.persistent.last().unwrap().radii;
        for axis in 0..2 { assert!((landing_radii[axis] / final_radii[axis] - 1.).abs() < 0.001, "publication width seam: {landing_radii:?} -> {final_radii:?}"); }
        let stroke = engine.completed_stroke.as_ref().unwrap();
        assert_eq!(stroke.points.len(), 201);
        let mut replay = Vec::new();
        DabGenerator::generate(stroke, engine.document().composition().color.space, &mut replay);
        assert_eq!(engine.backend.persistent, replay);
    }

    #[test]
    fn following_contact_does_not_wait_for_the_pen_up_settling_deadline() {
        let (mut input, mut engine, up) = settling_stroke();
        let mut down = up;
        down.phase = PenPhase::Down;
        down.sequence += 1;
        down.timestamp_ns += 2_000_000;
        down.surface_position.y += 20.;
        input.push(down).unwrap();
        engine.render_frame_for(down.timestamp_ns, down.timestamp_ns + 8_000_000).unwrap();
        assert_eq!(engine.metrics.committed_strokes, 1);
        assert!(engine.has_pending_input());
        assert!(engine.pending_up.is_none());
        engine.render_frame_for(down.timestamp_ns, down.timestamp_ns + 8_000_000).unwrap();
        assert!(engine.has_active_stroke());
        assert_eq!(engine.builder.real_points().len(), 1);
        assert_eq!(engine.builder.real_points()[0].position, down.surface_position);
        assert!(!engine.backend.preview.is_empty());
        assert!(engine.metrics.input_events == 202);
    }

    #[test]
    fn untimed_frames_publish_a_settling_stroke_when_capture_capacity_returns() {
        let (_, mut engine, _) = settling_stroke();
        engine.backend_mut().capture_blocked = true;
        engine.render_frame().unwrap();
        assert!(engine.pending_up.is_some());
        assert_eq!(engine.metrics.committed_strokes, 0);
        engine.backend_mut().capture_blocked = false;
        engine.render_frame().unwrap();
        assert!(engine.pending_up.is_none());
        assert_eq!(engine.metrics.committed_strokes, 1);
        assert_eq!(engine.completed_stroke.as_ref().unwrap().points.len(), 201);
    }

    #[test]
    fn only_changed_sensor_corrections_restart_pen_up_settlement() {
        for correction_kind in 0..3 {
            let (mut input, mut engine, up) = settling_stroke();
            let original_parked = engine.pending_up.unwrap().1;
            let mut correction = up;
            correction.flags = SampleFlags::CORRECTION;
            if correction_kind == 0 { correction.sequence += 100; }
            if correction_kind == 2 { correction.surface_position.y += 30.; }
            input.push(correction).unwrap();
            engine.render_frame_at(up.timestamp_ns + 20_000_000).unwrap();
            assert_eq!(engine.builder.real_points().len(), 201);
            assert_eq!(engine.pending_up.unwrap().1, original_parked + if correction_kind == 2 { 20_000_000 } else { 0 });
            engine.render_frame_at(up.timestamp_ns + 32_000_000).unwrap();
            if correction_kind == 2 {
                assert_eq!(engine.metrics.committed_strokes, 0);
                engine.render_frame_at(up.timestamp_ns + 52_000_000).unwrap();
            }
            assert_eq!(engine.metrics.committed_strokes, 1);
            let stroke = engine.completed_stroke.as_ref().unwrap();
            let mut replay = Vec::new();
            DabGenerator::generate(stroke, engine.document().composition().color.space, &mut replay);
            assert_eq!(engine.backend.persistent, replay);
        }
    }

    #[test]
    fn manual_prediction_amount_reaches_beyond_the_cursor_with_display_timing() {
        let mut leads = Vec::new();
        for horizon in [0, 8_000, 16_000, 64_000] {
            let (mut input, mut engine) = engine("manual prediction", 1024, 128);
            engine
                .set_instant_feedback(InstantFeedbackConfig {
                    use_platform_prediction: false,
                    prediction_horizon_micros: horizon,
                    ..Default::default()
                })
                .unwrap();
            engine
                .set_brush(BrushSnapshot {
                    diameter: 4.,
                    stabilization: layer_core::BrushStabilization { strength: 0., ..Default::default() },
                    ..Default::default()
                })
                .unwrap();
            let mut last = event(1, PenPhase::Down, 100.);
            // Constant 400 px/s motion with steady pressure, long enough for
            // the lead filter to settle. The host supplies a display target.
            for index in 0..101 {
                last = PenEvent {
                    timestamp_ns: 1_000_000_000 + index * 10_000_000,
                    surface_position: Point {
                        x: 100. + index as f32 * 4.,
                        y: 16.,
                    },
                    phase: if index == 0 {
                        PenPhase::Down
                    } else {
                        PenPhase::Move
                    },
                    sequence: index + 1,
                    ..last
                };
                input.push(last).unwrap();
                engine
                    .render_frame_for(last.timestamp_ns, last.timestamp_ns + 8_000_000)
                    .unwrap();
            }
            let tip = engine.backend().preview.last().unwrap().center.x;
            let lead = tip - last.surface_position.x;
            eprintln!(
                "manual={horizon}us cursor={} predicted_tip={tip} lead={lead}px engine_frames={}",
                last.surface_position.x,
                engine.metrics().engine_prediction_frames
            );
            leads.push(lead);
            let mut up = last;
            up.phase = PenPhase::Up;
            up.timestamp_ns += 1_000_000;
            input.push(up).unwrap();
            engine
                .render_frame_for(up.timestamp_ns, up.timestamp_ns + 8_000_000)
                .unwrap();
            let stroke = engine.completed_stroke.as_ref().unwrap();
            assert_eq!(
                stroke.points.last().unwrap().position,
                last.surface_position
            );
            let mut replay = Vec::new();
            DabGenerator::generate(stroke, engine.document().composition().color.space, &mut replay);
            assert_eq!(engine.backend().persistent, replay);
            assert!(engine.backend().preview.is_empty());
        }
        assert!(leads[0].abs() < 0.05);
        assert!(leads.windows(2).all(|pair| pair[1] > pair[0] + 1.));
        for (lead, maximum) in leads.into_iter().zip([0., 3.2, 6.4, 25.6]) {
            assert!(lead <= maximum + 0.25, "prediction amount is an upper limit");
        }
    }

    #[test]
    fn preview_renders_the_prediction_curve_and_expires_without_new_input() {
        let (mut input, mut engine) = engine("trajectory preview", 256, 256);
        engine
            .set_instant_feedback(InstantFeedbackConfig {
                use_platform_prediction: false,
                prediction_horizon_micros: 16_000,
                ..Default::default()
            })
            .unwrap();
        engine
            .set_brush(BrushSnapshot {
                diameter: 2.,
                spacing: 0.1,
                stabilization: layer_core::BrushStabilization { strength: 0., ..Default::default() },
                ..Default::default()
            })
            .unwrap();
        let position = |t: f32| Point {
            x: 100. + 30. * (40. * t).cos(),
            y: 100. + 30. * (40. * t).sin(),
        };
        let mut last = event(1, PenPhase::Down, 130.);
        for i in 0..100 {
            last = PenEvent {
                timestamp_ns: 1_000_000_000 + i * 4_000_000,
                surface_position: position(i as f32 * 0.004),
                phase: if i == 0 {
                    PenPhase::Down
                } else {
                    PenPhase::Move
                },
                sequence: i + 1,
                ..last
            };
            input.push(last).unwrap();
            engine
                .render_frame_for(last.timestamp_ns, last.timestamp_ns + 8_000_000)
                .unwrap();
        }
        assert!(engine.metrics().engine_prediction_frames > 0);
        let preview = &engine.backend().preview;
        assert!(!preview.is_empty());
        // Follow the predictor's complete accepted curve, including adaptive
        // horizon and fitted-anchor correction, instead of assuming a perfect
        // circle at a fixed 16 ms lookahead from the retired model.
        let now = engine.builder.elapsed_micros_at(last.timestamp_ns).unwrap();
        let active = engine.active_stroke.as_mut().unwrap();
        let tip = active.tip.prediction.estimate_for(engine.builder.real_points(), &[],
            now + 16_000, now, engine.view.document_to_surface, active.feedback).unwrap();
        for point in active.tip.prediction.engine_intermediates().chain([tip.point]) {
            assert!(dabs_cover_point(&engine.backend.preview, point.position));
        }
        let rendered = engine.backend.preview.last().unwrap().center;
        assert!((rendered.x - tip.point.position.x).hypot(rendered.y - tip.point.position.y) < 0.3);
        engine
            .render_frame_for(
                last.timestamp_ns + 500_000_000,
                last.timestamp_ns + 508_000_000,
            )
            .unwrap();
        let tip = engine.backend().preview.last().unwrap().center;
        assert!((tip.x - last.surface_position.x).hypot(tip.y - last.surface_position.y) < 0.3);
    }

    #[test]
    fn prediction_taper_changes_only_predicted_width_and_preserves_swept_joins() {
        let render = |prediction, contact| {
            let (mut input, mut engine) = engine("taper", 256, 128);
            engine
                .set_instant_feedback(InstantFeedbackConfig {
                    use_platform_prediction: false,
                    prediction_horizon_micros: if prediction { 16_000 } else { 0 },
                    ..Default::default()
                })
                .unwrap();
            let mut brush = if contact {
                layer_core::default_brush(layer_core::DefaultBrushPreset::GPen)
            } else {
                BrushSnapshot::default()
            };
            brush.diameter = 10.;
            brush.stabilization.strength = 0.;
            engine.set_brush(brush).unwrap();
            let mut last = event(1, PenPhase::Down, 20.);
            for i in 0..41 {
                last = PenEvent {
                    timestamp_ns: 1_000_000_000 + i * 4_000_000,
                    surface_position: Point {
                        x: 20. + 4. * i as f32,
                        y: 40.,
                    },
                    phase: if i == 0 {
                        PenPhase::Down
                    } else {
                        PenPhase::Move
                    },
                    sequence: i + 1,
                    ..last
                };
                input.push(last).unwrap();
                engine
                    .render_frame_for(last.timestamp_ns, last.timestamp_ns + 8_000_000)
                    .unwrap();
            }
            let now = engine.builder.elapsed_micros_at(last.timestamp_ns).unwrap();
            let active = engine.active_stroke.as_mut().unwrap();
            let expected = active.tip.prediction.estimate_for(engine.builder.real_points(), &[], now + 16_000,
                now, engine.view.document_to_surface, active.feedback).unwrap().point.position;
            let preview = engine.backend().preview.clone();
            last.phase = PenPhase::Up;
            last.timestamp_ns += 1_000_000;
            input.push(last).unwrap();
            engine
                .render_frame_for(last.timestamp_ns, last.timestamp_ns + 8_000_000)
                .unwrap();
            (preview, engine.backend().persistent.clone(), expected)
        };
        for contact in [false, true] {
            let (plain, plain_ink, _) = render(false, contact);
            let (tapered, tapered_ink, expected) = render(true, contact);
            assert_eq!(plain_ink, tapered_ink);
            let tip = tapered.last().unwrap();
            assert!(surface_distance(tip.center, expected, [1., 0., 0., 1., 0., 0.]) < 0.01);
            for (tip_radius, plain_radius) in tip.radii.into_iter().zip(plain.last().unwrap().radii) {
                assert!((tip_radius / plain_radius - 0.75).abs() < 0.001);
            }
            for dab in &tapered {
                if let Some(original) = plain.iter().find(|p| p.center == dab.center) {
                    assert_eq!(original.contact, dab.contact);
                    assert_eq!(original.color_rgba_linear, dab.color_rgba_linear);
                    if dab.center.x <= 180. {
                        assert_eq!(
                            original.radii, dab.radii,
                            "measured tail keeps normal width"
                        );
                    }
                }
            }
            if contact {
                for pair in tapered.windows(2) {
                    assert_eq!(&pair[1].previous[..2], &pair[0].radii, "swept join width");
                }
            }
        }
    }

    #[test]
    fn feedback_tail_reaches_platform_prediction_without_committing_it() {
        let (mut producer, mut engine) = engine("feedback", 128, 128);
        engine
            .set_brush(BrushSnapshot {
                diameter: 8.0,
                spacing: 0.08,
                stabilization: layer_core::BrushStabilization {
                    strength: 0.,
                    ..layer_core::BrushStabilization::default()
                },
                ..BrushSnapshot::default()
            })
            .unwrap();

        let mut down = event(1, PenPhase::Down, 4.0);
        down.timestamp_ns = 1_000_000;
        let mut moved = event(2, PenPhase::Move, 20.0);
        moved.timestamp_ns = 5_000_000;
        let mut predicted = event(3, PenPhase::Move, 52.0);
        predicted.timestamp_ns = 13_000_000;
        predicted.flags = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::PREDICTED.0);
        producer.push(down).unwrap();
        producer.push(moved).unwrap();
        producer.push(predicted).unwrap();
        engine
            .render_frame_for(moved.timestamp_ns, predicted.timestamp_ns)
            .unwrap();

        assert!(!engine.backend().preview.is_empty());
        assert!(dabs_cover_point(&engine.backend().preview, Point { x: 52., y: 16. }));
        assert_eq!(engine.metrics().platform_prediction_frames, 1);

        let mut up = event(4, PenPhase::Up, 28.0);
        up.timestamp_ns = 9_000_000;
        producer.push(up).unwrap();
        engine
            .render_frame_for(up.timestamp_ns, up.timestamp_ns)
            .unwrap();
        let stroke = engine.completed_stroke.as_ref().unwrap();
        assert_eq!(stroke.points.len(), 3);
        assert_eq!(stroke.points.last().unwrap().position.x, 28.0);
        let mut replay = Vec::new();
        DabGenerator::generate(stroke, engine.document().composition().color.space, &mut replay);
        assert_eq!(engine.backend().persistent, replay);
        assert!(engine.backend().preview.is_empty());
    }

    #[test]
    fn native_lift_prediction_uses_raw_pressure_and_never_changes_commit_or_next_contact() {
        for floor in [0., 0.5] {
            let (mut producer, mut engine) = engine("lift", 128, 128);
            let mut brush = engine.settings.brush.clone();
            brush.stabilization.strength = 0.;
            engine.set_brush(brush).unwrap();
            engine.set_pressure_curve(layer_core::PressureResponse::try_from(vec![[0., floor], [1., 1.]]).unwrap().into());
            let mut inputs = Vec::new();
            for (i, pressure) in [0.8, 0.6, 0.4, 0.2].into_iter().enumerate() {
                let mut sample = event(
                    i as u64 + 1,
                    if i == 0 {
                        PenPhase::Down
                    } else {
                        PenPhase::Move
                    },
                    4. + i as f32 * 16.,
                );
                sample.timestamp_ns = 1_000_000 + i as u64 * 4_000_000;
                sample.pressure = pressure;
                inputs.push(sample);
                producer.push(sample).unwrap();
                producer.push(PenEvent {
                    timestamp_ns: sample.timestamp_ns + 8_000_000,
                    surface_position: Point { x: sample.surface_position.x + 32., y: sample.surface_position.y },
                    flags: SampleFlags::PREDICTED,
                    phase: PenPhase::Move,
                    ..sample
                }).unwrap();
                engine
                    .render_frame_for(sample.timestamp_ns, sample.timestamp_ns + 8_000_000)
                    .unwrap();
            }
            assert!(dabs_cover_point(
                &engine.backend().preview,
                Point { x: 60., y: 16. }
            ));
            assert!(
                engine
                    .backend()
                    .preview
                    .iter()
                    .all(|dab| dab.center.x <= 60.01)
            );
            let mut up = event(5, PenPhase::Up, 56.);
            up.timestamp_ns = 14_000_000;
            up.pressure = 0.;
            inputs.push(up);
            producer.push(up).unwrap();
            engine
                .render_frame_for(up.timestamp_ns, up.timestamp_ns)
                .unwrap();
            let stroke = engine.completed_stroke.as_ref().unwrap();
            assert_eq!(stroke.points.len(), inputs.len());
            for (point, input) in stroke.points.iter().zip(inputs) {
                assert_eq!(point.position, input.surface_position);
                assert_eq!(point.pressure, floor + (1. - floor) * input.pressure);
            }
            let mut replay = Vec::new();
            DabGenerator::generate(stroke, engine.document().composition().color.space, &mut replay);
            assert_eq!(engine.backend().persistent, replay);
            assert!(engine.backend().preview.is_empty());
            for phase in [PenPhase::Up, PenPhase::Cancel] {
                let mut down = event(6, PenPhase::Down, 4.);
                down.timestamp_ns = 20_000_000;
                let mut moved = event(7, PenPhase::Move, 20.);
                moved.timestamp_ns = 24_000_000;
                producer.push(down).unwrap();
                producer.push(moved).unwrap();
                producer.push(PenEvent {
                    timestamp_ns: 32_000_000,
                    surface_position: Point { x: 52., y: 16. },
                    flags: SampleFlags::PREDICTED,
                    ..moved
                }).unwrap();
                engine.render_frame_for(24_000_000, 32_000_000).unwrap();
                assert!(
                    dabs_cover_point(&engine.backend().preview, Point { x: 52., y: 16. }),
                    "new contact has no old pressure or lead history"
                );
                producer
                    .push(PenEvent {
                        phase,
                        timestamp_ns: 25_000_000,
                        ..moved
                    })
                    .unwrap();
                engine.render_frame().unwrap();
                assert!(engine.backend().preview.is_empty());
            }
        }
    }

        #[test]
        fn real_suffix_without_prediction() {
            let (mut input, mut engine) = engine("held", 128, 128);
            let mut brush = layer_core::BrushSnapshot::default();
            brush.stabilization.filter = layer_core::InputFilter::Ordered;
            brush.stabilization.strength = 0.;
            brush.options = Some(std::sync::Arc::new(layer_core::BrushOptions { motion: [0., 0., 0.3], ..Default::default() }));
            engine.set_brush(brush).unwrap();
            engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();
            input.push(event(1, PenPhase::Down, 30.)).unwrap();
            engine.render_frame().unwrap();
            assert_eq!(engine.finalized_real_points, 1);
            assert!(!engine.backend().preview.is_empty());
        }

        #[test]
        fn integer_screen_settlement() {
            let (mut input, mut engine) = engine("integers", 128, 128);
            let mut brush = layer_core::BrushSnapshot::default();
            brush.stabilization.filter = layer_core::InputFilter::Ordered;
            brush.stabilization.strength = 0.;
            brush.diameter = 1.;
            brush.spacing = 0.2;
            engine.set_brush(brush).unwrap();
            engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();
            input.push(event(1, PenPhase::Down, 30.)).unwrap();
            input.push(event(2, PenPhase::Move, 31.)).unwrap();
            engine.render_frame().unwrap();
            assert_eq!(engine.finalized_real_points, 2);
            assert!(!engine.backend().preview.is_empty(), "unsettled last 1 px should be visible in preview");
        }

        #[test]
        fn ordered_context_live_replay_rebuild_finger_force_screen_size_and_destep_cut() {
            let (mut input, mut engine) = engine("ordered-e2e", 256, 256);
            engine.set_view(
                ViewState { document_to_surface: [2., 0., 0., 2., 0., 0.], ..view(256, 256) },
                ViewTransform { revision: 2, surface_to_document: [0.5, 0., 0., 0.5, 0., 0.] },
            );
            engine.set_display_scale(1.0);
            engine.set_finger_pressure_enabled(true);
            let mut brush = layer_core::BrushSnapshot::default();
            brush.stabilization.filter = layer_core::InputFilter::Ordered;
            brush.stabilization.strength = 0.5;
            brush.diameter = 16.0;
            brush.options = Some(std::sync::Arc::new(layer_core::BrushOptions {
                motion: [0.25, 0.2, 0.0],
                finger_pressure: [0.4, 0.8, 0.6],
                screen_size: true,
                ..Default::default()
            }));
            engine.set_brush(brush).unwrap();
            let prepared_kernel = std::sync::Arc::clone(engine.settings.brush.motion_kernels.0.as_ref().unwrap());
            engine.set_brush(engine.settings.brush.clone()).unwrap();
            assert!(std::sync::Arc::ptr_eq(&prepared_kernel, engine.settings.brush.motion_kernels.0.as_ref().unwrap()));

            let make_ev = |seq: u64, phase: PenPhase, x: f32, y: f32| PenEvent {
                tool: ToolKind::Finger,
                view_revision: 2,
                surface_position: layer_core::Point { x, y },
                pressure: 1.0,
                timestamp_ns: 1_000_000_000 + seq * 8_333_000,
                ..event(seq, phase, x)
            };
            input.push(make_ev(1, PenPhase::Down, 20., 40.)).unwrap();
            for i in 2..=12u64 {
                let frac = if i >= 8 { 0.25 } else { 0.0 };
                input.push(make_ev(i, PenPhase::Move, 20. + i as f32 * 4. + frac, 40. + (i as f32).sin() * 6.)).unwrap();
            }
            input.push(make_ev(13, PenPhase::Up, 72.25, 42.0)).unwrap();
            engine.render_frame().unwrap();

            let live_dabs = engine.backend().persistent.clone();
            assert!(!live_dabs.is_empty());
            let stroke = engine.completed_stroke.as_ref().unwrap().clone();
            let ctx = stroke.ordered_context.expect("ordered context sealed on stroke");
            assert!(!ctx.is_pen);
            assert_eq!(ctx.finger_force, Some(0.4));
            assert!((ctx.zoom - 2.0).abs() < 1e-5);
            assert_eq!(ctx.destep_until, 1);

            let mut replay_dabs = Vec::new();
            DabGenerator::generate(&stroke, engine.document().composition().color.space, &mut replay_dabs);
            assert_eq!(live_dabs, replay_dabs);

            let live_job = crate::live_edit::LiveEditDabJob {
                id: 1,
                target_generation: 1,
                is_settle: true,
                stroke: std::sync::Arc::new((*stroke).clone()),
                live_holds: std::sync::Arc::from([]),
                seed_stroke_id: stroke.id,
                brush: stroke.brush.clone(),
                space: engine.document().composition().color.space,
                max_dabs: 100_000,
            };
            let encoded = live_job.encode_request().unwrap();
            let worker_reply = crate::live_edit::live_edit_dabs_worker_job(encoded);
            let rebuilt_worker = crate::live_edit::LiveEditDabJob::decode_reply(worker_reply).0.unwrap().0;
            let rebuilt_direct = live_job.run().0.unwrap().0;
            assert_eq!(live_dabs, rebuilt_direct);
            assert_eq!(live_dabs, rebuilt_worker);
            for dab in &live_dabs {
                assert!(dab.radii[0] <= 4.0 + 1e-4, "screen_size + finger_force should scale radius, got {}", dab.radii[0]);
            }
        }


    #[test]
    fn recheck_p1b_corrected_fractional_down() {
        let (mut input, mut engine) = engine("correction", 128, 128);
        let mut b = layer_core::BrushSnapshot::default();
        b.stabilization.filter = layer_core::InputFilter::Ordered;
        b.stabilization.strength = 0.;
        engine.set_brush(b).unwrap();
        let mut down = event(1, PenPhase::Down, 8.);
        down.flags = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0);
        input.push(down).unwrap();
        engine.render_frame().unwrap();
        let mut change = down;
        change.flags = SampleFlags(SampleFlags::CORRECTION.0 | SampleFlags::ESTIMATED.0);
        change.surface_position.x = 8.25;
        input.push(change).unwrap();
        engine.render_frame().unwrap();
        assert_eq!(engine.builder.real_points()[0].position.x, 8.25);
        assert_eq!(engine.active_stroke.as_ref().unwrap().ordered_context.destep_until, 0);
    }

    #[test]
    fn recheck_p1b_in_place_skips_pixel_destep() {
        let (mut input, mut engine) = engine("direct", 128, 128);
        let mut brush = layer_core::BrushSnapshot::default();
        brush.stabilization.filter = layer_core::InputFilter::Ordered;
        brush.stabilization.strength = 0.;
        brush.rendering.accumulation = layer_core::BrushAccumulation::Gradual;
        brush.options = Some(std::sync::Arc::new(layer_core::BrushOptions { recursive_mixing: true, ..Default::default() }));
        engine.set_brush(brush).unwrap();
        input.push(event(1, PenPhase::Down, 15.)).unwrap();
        engine.render_frame().unwrap();
        assert_eq!(engine.active_stroke.as_ref().unwrap().ordered_context.destep_until, 0);
    }

    #[test]
    fn recheck_p1b_zoom_uses_admitted_view_revision() {
        let (mut input, mut engine) = engine("revision", 128, 128);
        let mut b = layer_core::BrushSnapshot::default();
        b.stabilization.filter = layer_core::InputFilter::Ordered;
        b.stabilization.strength = 0.;
        b.options = Some(std::sync::Arc::new(layer_core::BrushOptions { screen_size: true, ..Default::default() }));
        engine.set_brush(b).unwrap();
        engine.set_view(view(128,128), ViewTransform { revision: 2, ..ViewTransform::IDENTITY });
        input.push(PenEvent { view_revision: 2, ..event(1, PenPhase::Down, 30.) }).unwrap();
        engine.set_view(ViewState { document_to_surface: [2.,0.,0.,2.,0.,0.], ..view(128,128) },
            ViewTransform { revision: 3, surface_to_document: [0.5,0.,0.,0.5,0.,0.] });
        engine.render_frame().unwrap();
        assert_eq!(engine.builder.real_points()[0].position.x, 30.);
        assert_eq!(engine.active_stroke.as_ref().unwrap().ordered_context.zoom, 1.);
    }

    #[test]
    fn p1c_first_batch_fractional_disables_destep() {
        let (mut input, mut engine) = engine("first-batch", 128, 128);
        let mut b = layer_core::BrushSnapshot::default();
        b.stabilization.filter = layer_core::InputFilter::Ordered;
        b.stabilization.strength = 0.;
        engine.set_brush(b).unwrap();
        let down = event(1, PenPhase::Down, 10.);
        let mut second = event(2, PenPhase::Move, 11.25);
        second.timestamp_ns = down.timestamp_ns;
        input.push(down).unwrap();
        input.push(second).unwrap();
        engine.render_frame().unwrap();
        assert_eq!(engine.active_stroke.as_ref().unwrap().ordered_context.destep_until, 0);
    }
    #[test]
    fn disabled_feedback_has_no_preview_work() {
        let (mut producer, mut engine) = engine("feedback-off", 64, 64);
        engine
            .set_instant_feedback(InstantFeedbackConfig {
                enabled: false,
                ..InstantFeedbackConfig::default()
            })
            .unwrap();
        producer.push(event(1, PenPhase::Down, 8.0)).unwrap();
        producer.push(event(2, PenPhase::Move, 20.0)).unwrap();
        let mut predicted = event(3, PenPhase::Move, 32.0);
        predicted.flags = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::PREDICTED.0);
        producer.push(predicted).unwrap();
        engine.render_frame().unwrap();
        assert!(engine.backend().preview.is_empty());
    }

    const MATERIAL_STROKE_SAMPLES: usize = 3000;

    fn material_stroke(preset: DefaultBrushPreset) -> (InputProducer<PenEvent>, CanvasEngine<RecordingRenderer>) {
        let mut brush = default_brush(preset);
        brush.diameter = 512.;
        let (producer, mut engine) = engine("material stroke", 4096, 4096);
        engine.set_brush(brush).unwrap();
        engine.set_instant_feedback(InstantFeedbackConfig { enabled: true, ..Default::default() }).unwrap();
        (producer, engine)
    }

    fn queue_material_samples(producer: &mut InputProducer<PenEvent>, samples: std::ops::Range<usize>) {
        let count = MATERIAL_STROKE_SAMPLES;
        for index in samples {
            let t = index as f32 / (count - 1) as f32;
            let phase = if index == 0 { PenPhase::Down } else if index + 1 == count { PenPhase::Up } else { PenPhase::Move };
            let mut sample = event(index as u64 + 1, phase, 256. + 3584. * (t * 3.).fract());
            sample.surface_position.y = 256. + 3584. * t;
            producer.push(sample).unwrap();
        }
    }

    fn assert_replays_completed_stroke(engine: &CanvasEngine<RecordingRenderer>, preset: DefaultBrushPreset) {
        let stroke = engine.completed_stroke.as_ref().unwrap();
        let mut replay = Vec::new();
        DabGenerator::generate(stroke, engine.document().composition().color.space, &mut replay);
        assert_eq!(engine.backend().persistent, replay, "{preset:?}");
    }

    #[test]
    fn a_later_cancel_preserves_the_submitted_prefix_of_a_held_material_stroke() {
        let preset = DefaultBrushPreset::LoadedOil;
        let (mut input, mut canvas) = material_stroke(preset);
        let lift = MATERIAL_STROKE_SAMPLES - 1;
        queue_material_samples(&mut input, 0..lift);
        for _ in 0..MATERIAL_STROKE_SAMPLES {
            if !canvas.has_pending_input() && !canvas.has_pending_document_edits() { break; }
            canvas.render_frame().unwrap();
        }
        assert!(canvas.has_active_stroke() && !canvas.has_pending_input() && !canvas.has_pending_document_edits());
        canvas.recover_failed_rasters().unwrap();
        canvas.render_frame().unwrap();
        assert!(!canvas.backend().persistent.is_empty() && canvas.pending_frame.is_some());
        canvas.backend_mut().pending_preparation = true;
        canvas.render_frame().unwrap();
        assert!(canvas.pending_frame.as_ref().is_some_and(|frame| frame.held));

        queue_material_samples(&mut input, lift..MATERIAL_STROKE_SAMPLES);
        let next = MATERIAL_STROKE_SAMPLES as u64 + 1;
        input.push(event(next, PenPhase::Down, 30.)).unwrap();
        input.push(event(next + 1, PenPhase::Cancel, 35.)).unwrap();
        let demand = canvas.frame_demand();
        for _ in 0..MATERIAL_STROKE_SAMPLES {
            canvas.render_frame().unwrap();
            if canvas.metrics().committed_strokes == 1 && canvas.pending_frame.is_none() { break; }
        }
        let stroke = canvas.completed_stroke.as_ref().unwrap();
        let mut expected = Vec::new();
        DabGenerator::generate(stroke, canvas.document().composition().color.space, &mut expected);
        assert_eq!(canvas.backend().persistent.len(), expected.len(), "each material dab is submitted once after the reset");
        assert!(canvas.backend().persistent == expected, "material dabs retain their order through the held submission");
        assert_eq!(demand, layer_render::FrameDemand::Wait, "B's cancel cannot wake A's held frame");
        let root = active_paint(canvas.document()).raster.clone();
        assert!(root.try_data().is_some_and(|data| data.is_ok()));
        canvas.render_frame().unwrap();
        assert_eq!(canvas.metrics().committed_strokes, 1);
        assert!(!canvas.has_pending_input() && !canvas.has_active_stroke() && !canvas.has_pending_document_edits());
        assert_eq!(active_paint(canvas.document()).raster.identity(), root.identity());
    }

    #[test]
    fn material_replays_are_submitted_in_bounded_windows() {
        for preset in [DefaultBrushPreset::LoadedOil] {
            for rebuild in [false, true] {
                let (mut producer, mut engine) = material_stroke(preset);
                let mut clock = MATERIAL_STROKE_SAMPLES as u64;
                let mut largest = 0u64;
                let mut drain = |engine: &mut CanvasEngine<RecordingRenderer>| {
                    while engine.has_pending_input() || engine.has_pending_document_edits() {
                        assert!(clock < 10 * MATERIAL_STROKE_SAMPLES as u64, "{preset:?} replay did not finish");
                        engine.render_frame_at(clock * 1_000_000).unwrap();
                        largest = largest.max(engine.backend().frame_cells);
                        clock += 1;
                    }
                };
                queue_material_samples(&mut producer, 0..MATERIAL_STROKE_SAMPLES / 2);
                drain(&mut engine);
                if rebuild {
                    engine.recover_failed_rasters().unwrap();
                }
                queue_material_samples(&mut producer, MATERIAL_STROKE_SAMPLES / 2..MATERIAL_STROKE_SAMPLES);
                drain(&mut engine);
                if !rebuild {
                    engine.replay_completed().unwrap();
                    drain(&mut engine);
                }
                assert!(largest <= 2 * frame_steps::MIN_CELLS, "{preset:?} rebuild {rebuild}: {largest}");
                assert_replays_completed_stroke(&engine, preset);
            }
        }
    }

    #[test]
    fn a_correction_left_at_the_queue_head_keeps_the_tip() {
        let (mut producer, mut engine) = material_stroke(DefaultBrushPreset::NaturalBlender);
        let count = 1200;
        for index in 0..count {
            let t = index as f32 / (count - 1) as f32;
            let mut sample = event(index as u64 + 1, if index == 0 { PenPhase::Down } else { PenPhase::Move }, 256. + 3584. * (t * 3.).fract());
            sample.surface_position.y = 256. + 3584. * t;
            sample.flags = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0);
            producer.push(sample).unwrap();
            producer.push(PenEvent { pressure: 0.7, flags: SampleFlags::CORRECTION, ..sample }).unwrap();
        }
        let tips = |engine: &CanvasEngine<RecordingRenderer>| engine.metrics().platform_prediction_frames + engine.metrics().engine_prediction_frames;
        let mut waiting = 0;
        for frame in 0..1000u64 {
            let before = tips(&engine);
            engine.render_frame_at((count as u64 + frame) * 1_000_000).unwrap();
            if engine.input.peek().is_some_and(|event| event.flags.contains(SampleFlags::CORRECTION)) {
                waiting += 1;
                assert!(tips(&engine) > before, "frame {frame}");
            }
            if !engine.has_pending_input() {
                break;
            }
        }
        assert!(waiting > 0);
    }

    #[test]
    fn a_backlogged_wash_keeps_every_dab_in_stroke_order() {
        let (mut producer, mut engine) = material_stroke(DefaultBrushPreset::WatercolorWash);
        queue_material_samples(&mut producer, 0..MATERIAL_STROKE_SAMPLES);
        let mut largest = 0;
        let mut intervals = 0;
        for frame in 0..MATERIAL_STROKE_SAMPLES {
            let before = engine.backend().persistent.len();
            engine.render_frame_at((MATERIAL_STROKE_SAMPLES + frame) as u64 * 1_000_000).unwrap();
            let emitted = engine.backend().persistent.len() - before;
            if emitted > 0 {
                assert!(engine.pending_frame.is_none(), "live ink must be eligible for display at every accepted prefix");
                largest = largest.max(emitted);
                intervals += 1;
            }
            if engine.completed_stroke.is_some() && engine.pending_frame.is_none() { break; }
        }
        assert!(intervals > 1 && largest <= layer_render::MAX_WATERCOLOR_INTERVAL_DABS, "{intervals} intervals, largest {largest}");
        assert_replays_completed_stroke(&engine, DefaultBrushPreset::WatercolorWash);
    }

    #[test]
    fn material_input_backlog_is_consumed_in_bounded_frames() {
        for preset in [DefaultBrushPreset::NaturalBlender, DefaultBrushPreset::DitherBlender, DefaultBrushPreset::LiquifyPush] {
            let (mut producer, mut engine) = material_stroke(preset);
            let count = MATERIAL_STROKE_SAMPLES;
            queue_material_samples(&mut producer, 0..count);
            let mut frames = 0;
            while engine.completed_stroke.is_none() {
                assert!(frames < 1000, "{preset:?} backlog did not drain");
                engine.render_frame_at((count as u64 + frames) * 1_000_000).unwrap();
                let cells = engine.backend().frame_cells;
                assert!(engine.completed_stroke.is_some() || cells <= 2 * frame_steps::MIN_CELLS, "{preset:?} frame {frames}: {cells}");
                frames += 1;
            }
            assert!(frames > 3, "{preset:?} drained in {frames} frames");
            assert_replays_completed_stroke(&engine, preset);
        }
    }

    #[test]
    fn stamp_wet_mix_backlog_and_replay_stay_bounded_per_frame() {
        let (mut producer, mut engine) = engine("wet-stamp-bound", 4096, 4096);
        let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
        brush.diameter = 512.0;
        brush.spacing = 0.005;
        brush.shape.count = 4;
        brush.wet_mix = layer_core::BrushWetMix {
            pull: 0.9,
            blur: 0.02,
            mix_space: layer_core::ColorMixSpace::Classic,
            ..Default::default()
        };
        engine.set_brush(brush.clone()).unwrap();
        let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        assert!(style.stamp_wet_mix());

        let count = 80usize;
        for index in 0..count {
            let t = index as f32 / (count - 1) as f32;
            let angle = t * std::f32::consts::TAU;
            let phase = if index == 0 {
                PenPhase::Down
            } else if index + 1 == count {
                PenPhase::Up
            } else {
                PenPhase::Move
            };
            let mut sample = event(index as u64 + 1, phase, 2048.0 + 900.0 * angle.cos());
            sample.surface_position.y = 2048.0 + 600.0 * angle.sin();
            producer.push(sample).unwrap();
        }

        let mut live_frames = 0usize;
        let mut live_max_cells = 0u64;
        while engine.has_pending_input() || engine.has_pending_document_edits() || engine.completed_stroke.is_none() {
            assert!(live_frames < 5000, "wet stamp backlog did not drain");
            engine.render_frame_at((count + live_frames) as u64 * 1_000_000).unwrap();
            live_max_cells = live_max_cells.max(engine.backend().frame_cells);
            live_frames += 1;
        }
        assert!(live_frames > 10, "expected multi-frame wet drain, got {live_frames}");
        assert!(
            live_max_cells <= 2 * frame_steps::MIN_CELLS,
            "per-frame wet cells exceeded bound: {live_max_cells}"
        );
        let live_dabs = engine.backend().persistent.clone();
        assert!(live_dabs.len() > 2000, "stroke must emit dense wet dabs, got {}", live_dabs.len());

        engine.replay_completed().unwrap();
        let mut replay_frames = 0usize;
        let mut replay_max_cells = 0u64;
        while engine.has_pending_document_edits() || replay_frames == 0 {
            assert!(replay_frames < 5000, "wet stamp replay did not finish");
            engine.render_frame_at((count + live_frames + replay_frames) as u64 * 1_000_000).unwrap();
            replay_max_cells = replay_max_cells.max(engine.backend().frame_cells);
            replay_frames += 1;
        }
        assert!(replay_frames > 10, "expected multi-frame wet replay, got {replay_frames}");
        assert!(
            replay_max_cells <= 2 * frame_steps::MIN_CELLS,
            "per-frame replay wet cells exceeded bound: {replay_max_cells}"
        );
        assert_eq!(engine.backend().persistent, live_dabs, "bounded wet replay must match live dabs");
        assert!(engine.undo().unwrap());
    }

    #[test]
    fn wet_brushes_recover_from_11_frame_hold_within_5_frames() {
        use layer_core::color::{DocumentColor, RgbSpace, SampleDepth};
        let mut dense_wet_stamp = default_brush(DefaultBrushPreset::OpaqueGouache);
        dense_wet_stamp.diameter = 100.0;
        dense_wet_stamp.spacing = 0.025;
        dense_wet_stamp.wet_mix.blur = 0.05;
        let mut wet_512 = default_brush(DefaultBrushPreset::OpaqueGouache);
        wet_512.diameter = 512.0;
        let mut wet_2048 = default_brush(DefaultBrushPreset::OpaqueGouache);
        wet_2048.diameter = 2048.0;
        let cases: Vec<(&str, BrushSnapshot, SampleDepth, u64)> = vec![
            ("OpaqueGouache", default_brush(DefaultBrushPreset::OpaqueGouache), SampleDepth::U8, frame_steps::MIN_CELLS),
            ("DenseWetStamp100", dense_wet_stamp, SampleDepth::U8, frame_steps::MIN_CELLS),
            ("WetStamp512-SDR", wet_512.clone(), SampleDepth::U8, frame_steps::MIN_CELLS),
            ("WetStamp512-F32", wet_512, SampleDepth::F32, frame_steps::MIN_CELLS),
            ("WetStamp2048-SDR", wet_2048.clone(), SampleDepth::U8, frame_steps::MIN_CELLS),
            ("WetStamp2048-F32", wet_2048, SampleDepth::F32, frame_steps::MIN_CELLS),
            ("WetRound", default_brush(DefaultBrushPreset::WetRound), SampleDepth::U8, frame_steps::MIN_CELLS),
            ("LoadedOil", default_brush(DefaultBrushPreset::LoadedOil), SampleDepth::U8, frame_steps::MIN_CELLS),
            ("PaletteKnife", default_brush(DefaultBrushPreset::PaletteKnife), SampleDepth::U8, frame_steps::MIN_CELLS),
            ("WetBlender", default_brush(DefaultBrushPreset::WetBlender), SampleDepth::U8, frame_steps::MIN_CELLS),
            ("ColorMixer", default_brush(DefaultBrushPreset::ColorMixer), SampleDepth::U8, frame_steps::MIN_CELLS),
            ("MixingBrush", default_brush(DefaultBrushPreset::MixingBrush), SampleDepth::U8, frame_steps::MIN_CELLS),
        ];
        let period_ns = 16_666_667u64;
        let sample_ns = 4_166_667u64;
        for (name, brush, depth, start_grant) in cases {
            let color = DocumentColor { space: RgbSpace::Srgb, depth };
            let renderer = RecordingRenderer { color, timing_model: Some((0.5, 0.5e-6)), ..Default::default() };
            let mut document = Document::new(
                layer_core::authored::PortableId::random(),
                4096,
                4096,
                layer_core::DocumentNames { paint: name.into(), paper: "Paper".into() },
            );
            let root = document.artwork.root;
            document.artwork.compositions.get_mut(root).unwrap().color = color;
            let (mut producer, mut engine) = engine_with(renderer, document, view(4096, 4096), TRANSFORM);
            engine.paint_grant.cells = start_grant;
            engine.set_brush(brush).unwrap();
            engine.render_frame_at(1).unwrap();
            engine.backend_mut().pending_preparation = true;

            let mut seq = 1u64;
            let mut sample_idx = 0u64;
            let mut push_frame_events = |producer: &mut InputProducer<PenEvent>, frame: u64| {
                for sub in 0..4u64 {
                    let t_ns = frame * period_ns + (sub + 1) * sample_ns;
                    let travel = sample_idx as f32 * (8000.0 / 240.0);
                    let leg = (travel / 3200.0).floor() as u32;
                    let frac = travel % 3200.0;
                    let x = if leg.is_multiple_of(2) { 400.0 + frac } else { 3600.0 - frac };
                    let y = 400.0 + (leg as f32 * 160.0) % 3200.0;
                    let phase = if sample_idx == 0 { PenPhase::Down } else { PenPhase::Move };
                    let mut sample = event(seq, phase, x);
                    sample.surface_position.y = y;
                    sample.timestamp_ns = t_ns;
                    sample.pressure = 0.7;
                    producer.push(sample).unwrap();
                    seq += 1;
                    sample_idx += 1;
                }
            };

            for frame in 0..11u64 {
                push_frame_events(&mut producer, frame);
                engine.render_frame_at((frame + 1) * period_ns).unwrap();
            }
            engine.backend_mut().pending_preparation = false;
            let mut recovered_in = None;
            for step in 1..=10u64 {
                let frame = 10 + step;
                push_frame_events(&mut producer, frame);
                engine.render_frame_at((frame + 1) * period_ns).unwrap();
                if !engine.has_pending_input() && engine.pending_frame.is_none() {
                    recovered_in = Some(step);
                    break;
                }
            }
            assert!(
                recovered_in.is_some_and(|s| s <= 5),
                "{name}: expected recovery within 5 frames from floor grant after 11-frame hold, got {recovered_in:?} (grant={})",
                engine.paint_grant.cells
            );
        }
    }

    #[test]
    fn builtin_wet_and_blender_frame_work_fits_floor_and_initial_grant() {
        let period_ns = 16_666_667u64;
        let sample_ns = 4_166_667u64;
        for preset in layer_core::DefaultBrushPreset::ALL {
            let base = default_brush(preset);
            let style = DabStyle::for_brush(&base, StrokeTool::Brush);
            let wet = style.stamp_wet_mix();
            let blender = matches!(style.execution, BrushExecution::Smudge | BrushExecution::Liquify);
            if !wet && !blender { continue; }
            for (label, diam, pressure) in [
                ("def@1.0", base.diameter, 1.0f32),
                ("def@0.5", base.diameter, 0.5f32),
                ("512@1.0", 512.0, 1.0f32),
                ("2048@1.0", 2048.0, 1.0f32),
            ] {
                let mut brush = base.clone();
                brush.diameter = diam;
                let document = Document::new(
                    layer_core::authored::PortableId::random(), 4096, 4096,
                    layer_core::DocumentNames { paint: format!("{preset:?}").into(), paper: "Paper".into() },
                );
                let (mut producer, mut engine) = engine_with(RecordingRenderer::default(), document, view(4096, 4096), TRANSFORM);
                engine.set_brush(brush).unwrap();
                engine.render_frame_at(1).unwrap();
                let mut max_cells = 0u64;
                let mut fell_behind = false;
                let mut seq = 1u64;
                let mut idx = 0u64;
                for frame in 0..8u64 {
                    for sub in 0..4u64 {
                        let t_ns = frame * period_ns + (sub + 1) * sample_ns;
                        let x = 1024.0 + idx as f32 * (8000.0 / 240.0);
                        let phase = if idx == 0 { PenPhase::Down } else { PenPhase::Move };
                        let mut sample = event(seq, phase, x.min(3500.0));
                        sample.surface_position.y = 2048.0;
                        sample.timestamp_ns = t_ns;
                        sample.pressure = pressure;
                        producer.push(sample).unwrap();
                        seq += 1;
                        idx += 1;
                    }
                    engine.render_frame_at((frame + 1) * period_ns).unwrap();
                    max_cells = max_cells.max(engine.backend().frame_cells);
                    if engine.has_pending_input() || engine.pending_frame.is_some() {
                        fell_behind = true;
                    }
                }
                if diam == base.diameter {
                    assert!(!fell_behind, "{preset:?} {label}: fell behind at default size");
                    if wet {
                        assert!(
                            max_cells.saturating_mul(2) <= frame_steps::MIN_CELLS,
                            "{preset:?} {label}: 2x frame cells {} > floor {}",
                            max_cells * 2,
                            frame_steps::MIN_CELLS
                        );
                    }
                }
                if !style.stamp_wet_mix() {
                    assert!(!fell_behind, "{preset:?} {label}: blender fell behind at {diam} px");
                    assert!(
                        max_cells <= frame_steps::MIN_CELLS,
                        "{preset:?} {label}: blender cells {max_cells} > floor {}",
                        frame_steps::MIN_CELLS
                    );
                }
            }
        }
    }

    #[test]
    fn forty_ms_composition_does_not_shrink_grant_behind_paint() {
        use layer_core::color::{DocumentColor, RgbSpace, SampleDepth};
        let period_ns = 16_666_667u64;
        let sample_ns = 4_166_667u64;
        let cases = [
            ("default-medium-SDR", 82.0f32, SampleDepth::U8, 3.0e-6, 0u64),
            ("default-slow-SDR", 82.0, SampleDepth::U8, 18.0e-6, 0),
            ("512-SDR", 512.0, SampleDepth::U8, 0.5e-6, 0),
            ("512-F32", 512.0, SampleDepth::F32, 0.5e-6, 0),
            ("2048-SDR", 2048.0, SampleDepth::U8, 0.5e-6, 1),
            ("2048-F32", 2048.0, SampleDepth::F32, 0.5e-6, 1),
        ];
        for (label, diameter, depth, ms_per_cell, warmup_frames) in cases {
            let color = DocumentColor { space: RgbSpace::Srgb, depth };
            let renderer = RecordingRenderer {
                color,
                timing_model: Some((40.0, ms_per_cell)),
                ..Default::default()
            };
            let mut document = Document::new(
                layer_core::authored::PortableId::random(),
                4096,
                4096,
                layer_core::DocumentNames { paint: label.into(), paper: "Paper".into() },
            );
            let root = document.artwork.root;
            document.artwork.compositions.get_mut(root).unwrap().color = color;
            let (mut producer, mut engine) = engine_with(renderer, document, view(4096, 4096), TRANSFORM);
            let mut brush = default_brush(DefaultBrushPreset::OpaqueGouache);
            brush.diameter = diameter;
            engine.set_brush(brush).unwrap();
            engine.render_frame_at(1).unwrap();

            let mut seq = 1u64;
            let mut sample_idx = 0u64;
            let mut max_cells = 0u64;
            for frame in 0..40u64 {
                for sub in 0..4u64 {
                    let t_ns = frame * period_ns + (sub + 1) * sample_ns;
                    let travel = sample_idx as f32 * (8000.0 / 240.0);
                    let leg = (travel / 3200.0).floor() as u32;
                    let frac = travel % 3200.0;
                    let x = if leg.is_multiple_of(2) { 400.0 + frac } else { 3600.0 - frac };
                    let y = 400.0 + (leg as f32 * 140.0) % 3200.0;
                    let phase = if sample_idx == 0 { PenPhase::Down } else { PenPhase::Move };
                    let mut sample = event(seq, phase, x);
                    sample.surface_position.y = y;
                    sample.timestamp_ns = t_ns;
                    sample.pressure = 0.7;
                    producer.push(sample).unwrap();
                    seq += 1;
                    sample_idx += 1;
                }
                engine.render_frame_at((frame + 1) * period_ns).unwrap();
                max_cells = max_cells.max(engine.backend().frame_cells);
                assert!(
                    engine.backend().frame_cells <= 2 * frame_steps::MAX_CELLS,
                    "{label} frame {frame} exceeded 2*MAX_CELLS: {}",
                    engine.backend().frame_cells
                );
                if frame >= warmup_frames {
                    assert!(
                        !engine.has_pending_input() && engine.pending_frame.is_none(),
                        "{label} fell behind on frame {frame} (grant={})",
                        engine.paint_grant.cells
                    );
                }
            }
            assert!(max_cells > 0 && engine.paint_grant.cells >= frame_steps::MIN_CELLS, "{label}: grant={}", engine.paint_grant.cells);
        }
    }

    #[test]
    fn single_event_7000_wet_dabs_stays_under_max_cells_in_order() {
        let mut brush = default_brush(DefaultBrushPreset::OpaqueGouache);
        brush.diameter = 128.0;
        brush.spacing = 0.005;
        brush.shape.count = 4;
        brush.mappings = Arc::from([]);
        let renderer = RecordingRenderer::default();
        let document = Document::new(
            layer_core::authored::PortableId::random(),
            8192,
            8192,
            layer_core::DocumentNames { paint: "HugeEvent".into(), paper: "Paper".into() },
        );
        let (mut producer, mut engine) = engine_with(renderer, document, view(8192, 8192), TRANSFORM);
        engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();
        engine.set_brush(brush).unwrap();
        engine.render_frame_at(1).unwrap();

        let mut down = event(1, PenPhase::Down, 200.0);
        down.surface_position.y = 4096.0;
        down.timestamp_ns = 10_000_000;
        let mut giant_move = event(2, PenPhase::Move, 6200.0);
        giant_move.surface_position.y = 4096.0;
        giant_move.timestamp_ns = 20_000_000;
        let mut up = event(3, PenPhase::Up, 6200.0);
        up.surface_position.y = 4096.0;
        up.timestamp_ns = 30_000_000;
        producer.push(down).unwrap();
        producer.push(giant_move).unwrap();
        producer.push(up).unwrap();

        let mut frames = 0usize;
        while engine.has_pending_input() || engine.has_pending_document_edits() || engine.completed_stroke.is_none() {
            assert!(frames < 2000, "7000-dab event did not finish");
            engine.render_frame_at((frames as u64 + 4) * 16_666_667).unwrap();
            assert!(
                engine.backend().frame_cells <= 2 * frame_steps::MAX_CELLS,
                "frame {frames} exceeded 2*MAX_CELLS: {}",
                engine.backend().frame_cells
            );
            frames += 1;
        }
        assert!(frames > 3, "expected multi-frame splitting, got {frames}");
        let submitted = engine.backend().persistent.clone();
        assert!(submitted.len() >= 7_000, "expected >= 7000 dabs from single move, got {}", submitted.len());

        let stroke = engine.completed_stroke.as_ref().unwrap();
        let style = DabStyle::for_brush(&stroke.brush, stroke.tool);
        let mut raw = Vec::new();
        DabGenerator::generate(stroke, engine.document().composition().color.space, &mut raw);
        let expected = frame_steps::WetPending::default().push(&style, &raw, [8192, 8192], true);
        assert_eq!(submitted, expected, "split 7000-dab event must deliver every dab in exact order");

        let mut giant = default_brush(DefaultBrushPreset::OpaqueGouache);
        giant.diameter = 8192.0;
        giant.mappings = Arc::from([]);
        let giant_doc = Document::new(
            layer_core::authored::PortableId::random(),
            8192,
            8192,
            layer_core::DocumentNames { paint: "Giant8192".into(), paper: "Paper".into() },
        );
        let (mut p8, mut e8) = engine_with(RecordingRenderer::default(), giant_doc, view(8192, 8192), TRANSFORM);
        e8.paint_grant.cells = frame_steps::MAX_CELLS;
        e8.set_brush(giant).unwrap();
        e8.render_frame_at(1).unwrap();
        let mut s8 = 1u64;
        for frame in 0..8u64 {
            for sub in 0..4u64 {
                let idx = frame * 4 + sub;
                let mut sample = event(s8, if idx == 0 { PenPhase::Down } else { PenPhase::Move }, 4096.0 + idx as f32 * (8000.0 / 240.0));
                sample.surface_position.y = 4096.0;
                sample.timestamp_ns = frame * 16_666_667 + (sub + 1) * 4_166_667;
                sample.pressure = 1.0;
                p8.push(sample).unwrap();
                s8 += 1;
            }
            e8.render_frame_at((frame + 1) * 16_666_667).unwrap();
            assert!(
                e8.backend().frame_cells <= frame_steps::MAX_CELLS,
                "8192 px wet brush exceeded MAX_CELLS on frame {frame}: {}",
                e8.backend().frame_cells
            );
            assert!(!e8.has_pending_input() && e8.pending_frame.is_none(), "8192 px wet brush fell behind on frame {frame}");
        }
    }

    #[test]
    fn wet_stamp_commits_without_finalization_hold_or_preview_batch() {
        let period_ns = 16_666_667u64;
        let sample_ns = 4_166_667u64;
        let run = |feedback: bool, with_estimate: bool| {
            let brush = default_brush(DefaultBrushPreset::OpaqueGouache);
            let doc = Document::new(
                layer_core::authored::PortableId::random(),
                4096,
                512,
                layer_core::DocumentNames { paint: "WetNoHold".into(), paper: "Paper".into() },
            );
            let (mut producer, mut engine) = engine_with(RecordingRenderer::default(), doc, view(4096, 512), TRANSFORM);
            engine
                .set_instant_feedback(InstantFeedbackConfig { enabled: feedback, ..Default::default() })
                .unwrap();
            engine.set_brush(brush).unwrap();
            engine.render_frame_at(1).unwrap();
            let mut seq = 1u64;
            let mut idx = 0u64;
            let mut max_pending_points = 0usize;
            let mut preview_dabs = 0usize;
            for frame in 0..6u64 {
                for sub in 0..4u64 {
                    let t_ns = (frame + 1) * period_ns + sub * sample_ns;
                    let x = 200.0 + idx as f32 * (8000.0 / 240.0);
                    let mut sample = event(seq, if idx == 0 { PenPhase::Down } else { PenPhase::Move }, x);
                    sample.surface_position.y = 256.0;
                    sample.timestamp_ns = t_ns;
                    sample.pressure = 0.75;
                    if with_estimate && frame == 5 && sub == 3 {
                        sample.flags = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0);
                    }
                    producer.push(sample).unwrap();
                    seq += 1;
                    idx += 1;
                }
                let frame_t = (frame + 1) * period_ns + 4 * sample_ns;
                engine.render_frame_at(frame_t).unwrap();
                let pending = engine.builder.real_points().len() - engine.finalized_real_points;
                if !with_estimate {
                    max_pending_points = max_pending_points.max(pending);
                }
                preview_dabs += engine.backend().preview.len();
            }
            let end_pending = engine.builder.real_points().len() - engine.finalized_real_points;
            let last_x = engine.backend().persistent.last().map_or(0.0, |d| d.center.x);
            if with_estimate {
                let mut fix = event(seq - 1, PenPhase::Move, 200.0 + (idx - 1) as f32 * (8000.0 / 240.0));
                fix.surface_position.y = 256.0;
                fix.timestamp_ns = 6 * period_ns + 3 * sample_ns;
                fix.pressure = 0.75;
                fix.flags = SampleFlags::CORRECTION;
                producer.push(fix).unwrap();
            }
            let mut up = event(seq, PenPhase::Up, 200.0 + idx as f32 * (8000.0 / 240.0));
            up.surface_position.y = 256.0;
            up.timestamp_ns = 7 * period_ns;
            up.pressure = 0.0;
            producer.push(up).unwrap();
            engine.render_frame_at(7 * period_ns + sample_ns).unwrap();
            (max_pending_points, end_pending, preview_dabs, last_x, engine.backend().persistent.clone())
        };

        let (max_pending_on, _, preview_on, last_x_on, committed_on) = run(true, false);
        let (_, _, preview_off, last_x_off, committed_off) = run(false, false);
        let (_, est_pending, est_preview, _, committed_est) = run(true, true);

        assert_eq!(preview_on, 0, "wet-pickup stamps must not emit preview dabs");
        assert_eq!(preview_off, 0);
        assert_eq!(est_preview, 0);
        assert_eq!(max_pending_on, 0, "wet-pickup stamps without preview must not hold back 8 ms of real input");
        assert_eq!(last_x_on, last_x_off, "wet-pickup committed front must match feedback-off");
        assert_eq!(committed_on, committed_off, "committed wet-pickup stroke must be identical");
        assert_eq!(est_pending, 1, "unresolved estimated samples must still wait for correction");
        assert_eq!(committed_est, committed_off);
    }

    #[test]
    fn wet_stamp_never_holds_dabs_for_taper_during_contact() {
        use layer_core::{BrushTaper, TaperMode};
        for (preset, diameter, tool, mode) in [
            (DefaultBrushPreset::HogFlat, 110.0, ToolKind::Mouse, TaperMode::Auto),
            (DefaultBrushPreset::HogFlat, 512.0, ToolKind::Mouse, TaperMode::Auto),
            (DefaultBrushPreset::HogFlat, 512.0, ToolKind::Finger, TaperMode::Auto),
            (DefaultBrushPreset::PaintingKnife, 512.0, ToolKind::Mouse, TaperMode::Auto),
            (DefaultBrushPreset::OpaqueGouache, 512.0, ToolKind::Mouse, TaperMode::Auto),
            (DefaultBrushPreset::HogFlat, 2048.0, ToolKind::Mouse, TaperMode::Auto),
            (DefaultBrushPreset::HogFlat, 512.0, ToolKind::Pen, TaperMode::Fixed),
        ] {
            let mut brush = default_brush(preset);
            brush.diameter = diameter;
            brush.stabilization.strength = 0.1;
            brush.taper = BrushTaper { mode, ..Default::default() };
            let (mut producer, mut engine) = engine("wet-no-taper-hold", 4096, 1024);
            engine.set_brush(brush).unwrap();
            engine.render_frame_at(1).unwrap();
            let mut ts = 16_000_000u64;
            for i in 0..=6u64 {
                let mut sample = event(i + 1, if i == 0 { PenPhase::Down } else { PenPhase::Move }, 200.0 + i as f32 * 140.0);
                sample.surface_position.y = 512.0;
                sample.timestamp_ns = ts;
                sample.tool = tool;
                sample.pressure = 1.0;
                producer.push(sample).unwrap();
                engine.render_frame_at(ts).unwrap();
                ts += 16_000_000;
            }
            assert!(engine.active_stroke.as_ref().unwrap().taper.is_none(), "{preset:?} {diameter} {tool:?} {mode:?}");
            assert!(
                !engine.backend().persistent.is_empty(),
                "{preset:?} {diameter} {tool:?} {mode:?}: persistent wet dabs must emit during contact"
            );
            assert!(engine.backend().preview.is_empty());
        }
    }

    #[test]
    fn finalized_contacts_are_independent_of_frame_cadence() {
        let mut smudge = default_brush(DefaultBrushPreset::NaturalBlender);
        smudge.diameter = 40.0;
        for brush in [BrushSnapshot::default(), smudge] {
            let chunked = brush.execution == BrushExecution::Smudge;
            let render = |one_event_per_frame: bool, feedback: bool| {
                let (mut producer, mut engine) = engine("cadence", 256, 256);
                engine.set_brush(brush.clone()).unwrap();
                engine
                    .set_instant_feedback(InstantFeedbackConfig {
                        enabled: feedback,
                        ..Default::default()
                    })
                    .unwrap();
                let events = [
                    event(1, PenPhase::Down, 8.0),
                    event(2, PenPhase::Move, 70.0),
                    event(3, PenPhase::Move, 130.0),
                    event(4, PenPhase::Move, 190.0),
                    event(5, PenPhase::Up, 248.0),
                ];
                let mut closed = None;
                for event in events {
                    producer.push(event).unwrap();
                    if one_event_per_frame {
                        engine.render_frame_at(event.timestamp_ns).unwrap();
                        closed = engine.completed_stroke.clone().or(closed);
                        if chunked && event.phase == PenPhase::Down {
                            assert!(engine.backend().persistent.is_empty());
                            assert!(!engine.backend().preview.is_empty());
                        }
                    }
                }
                if !one_event_per_frame {
                    engine
                        .render_frame_at(events.last().unwrap().timestamp_ns)
                        .unwrap();
                    closed = engine.completed_stroke.clone().or(closed);
                }
                engine.render_frame().unwrap();
                let stroke = engine.completed_stroke.clone().or(closed).unwrap();
                let mut replay = Vec::new();
                DabGenerator::generate(&stroke, engine.document().composition().color.space, &mut replay);
                assert_eq!(engine.backend().persistent, replay);
                assert!(engine.backend().preview.is_empty());
                let batches: Vec<_> = engine
                    .backend()
                    .persistent_batches
                    .iter()
                    .map(|batch| (batch.1, batch.2, batch.3))
                    .collect();
                (replay, batches)
            };
            let (reference, batches) = render(true, false);
            for feedback in [false, true] {
                for one_event_per_frame in [true, false] {
                    let (dabs, chunks) = render(one_event_per_frame, feedback);
                    assert_eq!(dabs, reference);
                    assert!(!chunked || chunks == batches);
                }
            }
            if chunked {
                assert!(batches.iter().any(|batch| batch.2 > 1));
                assert!(
                    batches
                        .iter()
                        .all(|batch| batch.2 as usize <= MAX_SMUDGE_DABS_PER_BATCH)
                );
            }
        }
    }

    #[test]
    fn active_smudge_rebuild_restores_only_the_committed_frontier() {
        let (mut producer, mut engine) = engine("active-smudge-rebuild", 256, 256);
        let mut brush = default_brush(DefaultBrushPreset::NaturalBlender);
        brush.diameter = 40.0;
        brush.stabilization.strength = 0.;
        engine.set_brush(brush).unwrap();
        engine
            .set_instant_feedback(InstantFeedbackConfig {
                enabled: false,
                ..InstantFeedbackConfig::default()
            })
            .unwrap();

        producer.push(event(1, PenPhase::Down, 8.0)).unwrap();
        producer.push(event(2, PenPhase::Move, 100.0)).unwrap();
        engine.render_frame().unwrap();
        let committed = engine.backend().persistent.clone();
        let preview = engine.backend().preview.clone();
        assert!(!committed.is_empty());
        assert!(!preview.is_empty());

        engine.rebuild_all = true;
        engine.render_frame().unwrap();
        assert_eq!(engine.backend().persistent, committed);
        assert_eq!(engine.backend().preview, preview);

        producer.push(event(3, PenPhase::Up, 200.0)).unwrap();
        engine.render_frame().unwrap();
        let stroke = engine.completed_stroke.as_ref().unwrap();
        let mut replay = Vec::new();
        DabGenerator::generate(stroke, engine.document().composition().color.space, &mut replay);
        assert_eq!(engine.backend().persistent, replay);
        assert!(engine.backend().preview.is_empty());
    }

    #[test]
    fn destination_feedback_batches_preserve_the_required_ordering() {
        let test_dabs = (0..7)
            .map(|index| Dab {
                center: Point {
                    x: index as f32,
                    y: 1.0,
                },
                radii: [1.0, 1.0],
                rotation: [1.0, 0.0],
                dilution: 0.0, motion: [1.0, 0.0],
                color_rgba_linear: [0.0, 0.0, 0.0, 1.0],
                flow: 1.0,
                hardness: 1.0,
                texture_sign: [1.0, 1.0],
                material: [0.0; 4],
                previous: [0.0; 4],
                contact: [0.0; 4],
                previous_contact: [0.0; 4],
            })
            .collect::<Vec<_>>();
        let make_batch = |execution, first_dab, dab_count| {
            let mut style = DabStyle::for_brush(&BrushSnapshot::default(), StrokeTool::Brush);
            style.execution = execution;
            DabBatch {
                preview_end: None,
                stroke_id: StrokeId(7),
                target: SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(3)),
                kind: DabBatchKind::Persistent,
                stroke_start: first_dab == 0,
                stroke_end: false,
                held_preview: false,
                first_dab,
                dab_count,
                first_stroke_dab: 0,
                style,
                damage: Rect {
                    min: Point { x: 1.0, y: 1.0 },
                    max: Point { x: 2.0, y: 2.0 },
                },
            }
        };

        let smudge_dabs = vec![Dab { radii: [10.0, 10.0], motion: [0.05, 0.0], ..test_dabs[0] }; MAX_SMUDGE_DABS_PER_BATCH + 1];
        let counts = |dabs: &[Dab], kind| {
            let mut batches = Vec::new();
            push_batches(&mut batches, dabs, DabBatch { kind, ..make_batch(BrushExecution::Smudge, 0, dabs.len() as u32) });
            batches.iter().map(|batch| batch.dab_count).collect::<Vec<_>>()
        };
        assert_eq!(counts(&smudge_dabs, DabBatchKind::Persistent), vec![MAX_SMUDGE_DABS_PER_BATCH as u32, 1]);
        assert_eq!(counts(&smudge_dabs, DabBatchKind::Preview), vec![smudge_dabs.len() as u32], "prediction takes one pass");
        let blade: Vec<_> = smudge_dabs.iter().map(|dab| Dab { radii: [2.0, 10.0], ..*dab }).collect();
        assert_eq!(counts(&blade, DabBatchKind::Persistent), vec![MAX_SMUDGE_DABS_PER_BATCH as u32, 1],
            "a broadside blade is chunked by its length");

        for kind in [DabBatchKind::Persistent, DabBatchKind::Preview] {
            let mut dither = make_batch(BrushExecution::Smudge, 0, smudge_dabs.len() as u32);
            dither.style.blender.kind = layer_core::BlenderKind::Dither;
            dither.kind = kind;
            let mut batches = Vec::new();
            push_batches(&mut batches, &smudge_dabs, dither);
            assert_eq!(batches.len(), 1, "Dither exposure can accumulate without repeated color selection");
            assert_eq!(batches[0].dab_count as usize, smudge_dabs.len());
        }
        let large: Vec<_> = smudge_dabs.iter().copied().cycle().take(192).map(|d| Dab {
            center: Point { x: 4096., y: 4096. }, radii: [2048.; 2], ..d
        }).collect();
        let mut dither = make_batch(BrushExecution::Smudge, 0, large.len() as u32);
        dither.style.blender.kind = layer_core::BlenderKind::Dither;
        let mut batches = Vec::new();
        push_batches(&mut batches, &large, dither);
        assert!(batches.iter().all(|batch| {
            let passes = batch.dab_count.div_ceil(MAX_SMUDGE_DABS_PER_BATCH as u32);
            layer_render::covered_tiles(batch.damage).saturating_mul(passes) <= MAX_DITHER_BATCH_TILE_PASSES
        }), "large Dither contacts cannot merge beyond the 512 tile-pass batch bound");

        let mut liquify = Vec::new();
        push_batches(
            &mut liquify,
            &test_dabs,
            make_batch(BrushExecution::Liquify, 0, 4),
        );
        assert_eq!(liquify.len(), 1);
        assert_eq!(liquify[0].dab_count, 4);
    }
    #[test]
    fn large_selected_bake_and_cut_erase_stay_bounded_ordered_and_settle_once() {
        use layer_core::{CoverageSnapshot, RasterOperation, RasterOperationKind, Rect, Selection};
        use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey, TILE_SIZE};
        let mut document = Document::new(layer_core::authored::PortableId::random(), 3072, 2048, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let descriptor = RasterPlane::Color.descriptor(document.composition().color);
        let tile = RasterTile::backed(TileBlob::encode(descriptor, &vec![255; descriptor.byte_len([TILE_SIZE; 2]).unwrap()]).unwrap());
        active_paint_mut(&mut document).raster = RasterRevision::backed(RasterData {
            tiles: [[0, 0], [11, 7]].map(|coordinate| (TileKey { plane: RasterPlane::Color, coordinate }, tile.clone())).into(),
            ..Default::default()
        });
        let (_, mut engine) = engine_with(RecordingRenderer::default(), document, view(3072, 2048), TRANSFORM);
        engine.render_frame().unwrap();
        let original = engine.document().clone();
        let source_id = original.working.target.unwrap();
        let (_, output_id, insertion) = paint_insert(engine.document(), empty_paint(engine.document()), "Selected pixels", 0);
        let selected = Rect { min: Point { x: 300., y: 300. }, max: Point { x: 2700., y: 1700. } };
        let selection = Selection::polygon(selected.corners().to_vec()).unwrap();
        let mut coverage = CoverageSnapshot::reveal_all(engine.allocate_coverage_handle(), engine.document().composition().size, [0; 2]);
        coverage.source.default_coverage = 0.;
        coverage.selection = Some(selection);
        let bake = RasterOperation { placement: layer_core::Affine::IDENTITY, coverage: coverage.clone(),
            kind: RasterOperationKind::Bake { scene: original.snapshot(), scope: layer_core::SceneScope::Members(vec![original.working.occurrence.unwrap()].into()), offset: Point::default() } };
        let erase = RasterOperation { placement: layer_core::Affine::IDENTITY, coverage,
            kind: RasterOperationKind::Erase { alpha_locked: false } };
        engine.insert_with_operations(insertion, vec![(output_id, bake), (source_id, erase)], None).unwrap();
        let mut frames = 0;
        while engine.frame_demand() != layer_render::FrameDemand::Wait {
            engine.render_frame().unwrap();
            frames += 1;
            assert!(frames <= 8, "only the bounded bake pieces and one erase are submitted");
        }
        let operations = &engine.backend().operation_batches;
        assert!(operations.len() > 2, "Cut does not disable bounded bake stepping");
        let (last, pieces) = operations.split_last().unwrap();
        assert_eq!(last.0, source_id);
        assert!(last.3, "the mixed operation publishes one final settlement");
        assert!(pieces.iter().all(|(target, _, damage, commit)| *target == output_id && !commit
            && damage.max.x - damage.min.x <= 1024. && damage.max.y - damage.min.y <= 1024.));
        let area: f32 = pieces.iter().map(|(_, _, damage, _)| (damage.max.x - damage.min.x) * (damage.max.y - damage.min.y)).sum();
        assert_eq!(area, 2560. * 1536., "only the page-aligned selected window is baked");
        let after = engine.document().clone();
        assert!(engine.undo().unwrap());
        assert_authored_eq(&engine.document().artwork, &original.artwork);
        assert!(!engine.can_undo(), "Bake and Cut are one undo step");
        assert!(engine.redo().unwrap());
        assert_authored_eq(&engine.document().artwork, &after.artwork);
    }

    #[test]
    fn airbrush_and_liquify_late_delivery_never_sprays_while_moving() {
        let schedules = [
            ("125Hz+6ms", 8_000_000u64, 6_000_000u64, 30usize),
            ("120Hz+12ms", 8_333_333u64, 12_000_000u64, 30usize),
            ("1kHz+4ms", 1_000_000u64, 4_000_000u64, 120usize),
        ];
        for preset in [DefaultBrushPreset::Airbrush, DefaultBrushPreset::LiquifyTwirl] {
            for strength in [0.0f32, 0.1, 0.3] {
                for (label, period_ns, delay_ns, samples) in schedules {
                    let mut brush = default_brush(preset);
                    brush.diameter = 48.;
                    brush.stabilization.strength = strength;
                    let start = 1_000_000_000u64;
                    let step_x = 320. / samples as f32;
                    let events: Vec<PenEvent> = (0..=samples)
                        .map(|index| {
                            let phase = if index == 0 {
                                PenPhase::Down
                            } else if index == samples {
                                PenPhase::Up
                            } else {
                                PenPhase::Move
                            };
                            let mut sample = event(index as u64 + 1, phase, 80. + index as f32 * step_x);
                            sample.surface_position.y = 120. + (index as f32 * 0.25).sin() * 24.;
                            sample.timestamp_ns = start + index as u64 * period_ns;
                            sample
                        })
                        .collect();
                    let min_x = events.iter().map(|e| e.surface_position.x).fold(f32::INFINITY, f32::min);
                    let max_x = events.iter().map(|e| e.surface_position.x).fold(f32::NEG_INFINITY, f32::max);
                    let min_y = events.iter().map(|e| e.surface_position.y).fold(f32::INFINITY, f32::min);
                    let max_y = events.iter().map(|e| e.surface_position.y).fold(f32::NEG_INFINITY, f32::max);

                    let (mut base_input, mut base_engine) = engine("late-base", 512, 256);
                    base_engine.set_brush(brush.clone()).unwrap();
                    base_engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();
                    for sample in &events {
                        base_input.push(*sample).unwrap();
                    }
                    while base_engine.metrics().committed_strokes == 0 {
                        base_engine.render_frame().unwrap();
                    }
                    let baseline = base_engine.backend().persistent.clone();

                    let (mut input, mut engine) = engine("late-live", 512, 256);
                    engine.set_brush(brush).unwrap();
                    engine.set_instant_feedback(InstantFeedbackConfig { use_platform_prediction: false, ..Default::default() }).unwrap();
                    let frame_step = 8_333_333u64;
                    let mut next_event = 0usize;
                    let mut clock = start + delay_ns;
                    while engine.metrics().committed_strokes == 0 {
                        while next_event < events.len() && events[next_event].timestamp_ns + delay_ns <= clock {
                            input.push(events[next_event]).unwrap();
                            next_event += 1;
                        }
                        engine.render_frame_for(clock, clock + frame_step).unwrap();
                        clock += frame_step;
                        assert!(clock < start + 10_000_000_000);
                    }
                    let live = &engine.backend().persistent;
                    assert_eq!(live, &baseline, "{preset:?} strength={strength} {label}");
                    assert!(
                        live.iter().skip(1).all(|dab| dab.motion != [0., 0.]),
                        "{preset:?} strength={strength} {label}: unexpected stationary spray while moving"
                    );
                    assert!(
                        live.iter().all(|dab| {
                            dab.center.x >= min_x - 0.5
                                && dab.center.x <= max_x + 0.5
                                && dab.center.y >= min_y - 0.5
                                && dab.center.y <= max_y + 0.5
                        }),
                        "{preset:?} strength={strength} {label}: dab escaped pen path bounds"
                    );
                }
            }
        }
    }

    #[test]
    fn rest_hold_sprays_exact_count_for_silent_exact_and_jittering_holds() {
        #[derive(Clone, Copy, Debug)]
        enum HoldKind {
            Silent,
            Exact,
            Jitter,
        }
        let run = |preset: DefaultBrushPreset, strength: f32, hold_ms: u64, kind: HoldKind| {
            let (mut input, mut engine) = engine("rest-hold", 512, 256);
            let mut brush = default_brush(preset);
            brush.diameter = 48.;
            brush.stabilization.strength = strength;
            let rate = brush.path.continuous_rate_hz;
            engine.set_brush(brush).unwrap();
            engine.set_instant_feedback(InstantFeedbackConfig { use_platform_prediction: false, ..Default::default() }).unwrap();
            let start = 1_000_000_000u64;
            let mut sequence = 1u64;
            let hold = Point { x: 200., y: 120. };
            for step in 0..=10u64 {
                let phase = if step == 0 { PenPhase::Down } else { PenPhase::Move };
                let mut sample = event(sequence, phase, 40. + step as f32 * 16.);
                sample.surface_position.y = hold.y;
                sample.timestamp_ns = start + step * 8_000_000;
                sequence += 1;
                input.push(sample).unwrap();
                engine.render_frame_for(sample.timestamp_ns, sample.timestamp_ns + 8_000_000).unwrap();
            }
            let hold_start = start + 80_000_000;
            match kind {
                HoldKind::Silent => {
                    let mut elapsed = 16u64;
                    while elapsed < hold_ms {
                        let clock = hold_start + elapsed * 1_000_000;
                        engine.render_frame_for(clock, clock + 8_000_000).unwrap();
                        elapsed += 16;
                    }
                    let end = hold_start + hold_ms * 1_000_000;
                    engine.render_frame_for(end, end + 8_000_000).unwrap();
                }
                HoldKind::Exact | HoldKind::Jitter => {
                    let mut elapsed = 5u64;
                    let mut step = 0u64;
                    while elapsed <= hold_ms {
                        let offset = if matches!(kind, HoldKind::Jitter) {
                            let angle = step as f32 * 1.1;
                            Point { x: angle.cos() * 0.45, y: angle.sin() * 0.45 }
                        } else {
                            Point { x: 0., y: 0. }
                        };
                        let mut sample = event(sequence, PenPhase::Move, hold.x + offset.x);
                        sample.surface_position.y = hold.y + offset.y;
                        sample.timestamp_ns = hold_start + elapsed * 1_000_000;
                        sequence += 1;
                        step += 1;
                        input.push(sample).unwrap();
                        engine.render_frame_for(sample.timestamp_ns, sample.timestamp_ns + 8_000_000).unwrap();
                        elapsed += 5;
                    }
                }
            }
            let resume = hold_start + hold_ms * 1_000_000;
            for step in 1..=10u64 {
                let phase = if step == 10 { PenPhase::Up } else { PenPhase::Move };
                let mut sample = event(sequence, phase, hold.x + step as f32 * 16.);
                sample.surface_position.y = hold.y;
                sample.timestamp_ns = resume + step * 8_000_000;
                sequence += 1;
                input.push(sample).unwrap();
                engine.render_frame_for(sample.timestamp_ns, sample.timestamp_ns + 8_000_000).unwrap();
            }
            let mut settle = resume + 88_000_000;
            while engine.metrics().committed_strokes == 0 {
                engine.render_frame_for(settle, settle + 8_000_000).unwrap();
                settle += 8_000_000;
            }
            let spray: Vec<Dab> = engine
                .backend()
                .persistent
                .iter()
                .copied()
                .filter(|dab| {
                    dab.motion == [0., 0.]
                        && (dab.center.x - hold.x).hypot(dab.center.y - hold.y) <= 1.5
                })
                .collect();
            (spray, rate)
        };
        for preset in [DefaultBrushPreset::Airbrush, DefaultBrushPreset::LiquifyTwirl] {
            for strength in [0.0f32, 0.1] {
                for kind in [HoldKind::Silent, HoldKind::Exact, HoldKind::Jitter] {
                    let (spray, rate) = run(preset, strength, 500, kind);
                    let expected = ((0.4f64 * f64::from(rate)).floor()) as usize;
                    assert_eq!(spray.len(), expected, "{preset:?} strength={strength} {kind:?}");
                    if preset == DefaultBrushPreset::Airbrush {
                        for dab in &spray {
                            assert_eq!(dab.previous, [0.0; 4]);
                        }
                    }
                    let (short_spray, _) = run(preset, strength, 60, kind);
                    assert_eq!(short_spray.len(), 0, "{preset:?} strength={strength} {kind:?} 60ms pause");
                }
            }
        }
    }

    #[test]
    fn spraying_stroke_live_matches_replay_with_hold_and_smoothing() {
        for preset in [DefaultBrushPreset::Airbrush, DefaultBrushPreset::LiquifyTwirl] {
            for feedback in [false, true] {
                let (mut input, mut engine) = engine("spray-replay", 512, 256);
                let mut brush = default_brush(preset);
                brush.diameter = 48.;
                brush.stabilization.strength = 0.1;
                let rate = brush.path.continuous_rate_hz;
                engine.set_brush(brush).unwrap();
                engine.set_instant_feedback(InstantFeedbackConfig { enabled: feedback, use_platform_prediction: false, ..Default::default() }).unwrap();
                let start = 1_000_000_000u64;
                let frame_offset = 6_000_000u64;
                let mut sequence = 1u64;
                let hold = Point { x: 200., y: 120. };
                for step in 0..=10u64 {
                    let phase = if step == 0 { PenPhase::Down } else { PenPhase::Move };
                    let mut sample = event(sequence, phase, 40. + step as f32 * 16.);
                    sample.surface_position.y = hold.y;
                    sample.timestamp_ns = start + step * 8_000_000;
                    sequence += 1;
                    input.push(sample).unwrap();
                    let clock = sample.timestamp_ns + frame_offset;
                    engine.render_frame_for(clock, clock + 8_000_000).unwrap();
                }
                let hold_frame = start + 80_000_000 + frame_offset;
                for ms in (16..=500u64).step_by(16) {
                    let clock = hold_frame + ms * 1_000_000;
                    engine.render_frame_for(clock, clock + 8_000_000).unwrap();
                }
                engine.render_frame_for(hold_frame + 500_000_000, hold_frame + 508_000_000).unwrap();
                engine.rebuild_all = true;
                engine.render_frame_for(hold_frame + 500_000_000, hold_frame + 508_000_000).unwrap();
                let resume = start + 580_000_000;
                for step in 1..=10u64 {
                    let phase = if step == 10 { PenPhase::Up } else { PenPhase::Move };
                    let mut sample = event(sequence, phase, hold.x + step as f32 * 16.);
                    sample.surface_position.y = hold.y;
                    sample.timestamp_ns = resume + step * 8_000_000;
                    sequence += 1;
                    input.push(sample).unwrap();
                    let clock = sample.timestamp_ns + frame_offset;
                    engine.render_frame_for(clock, clock + 8_000_000).unwrap();
                }
                let mut settle = resume + 88_000_000 + frame_offset;
                while engine.metrics().committed_strokes == 0 {
                    engine.render_frame_for(settle, settle + 8_000_000).unwrap();
                    settle += 8_000_000;
                }
                let stroke = engine.completed_stroke.as_ref().expect("stroke committed");
                assert_eq!(stroke.points.len(), 21, "{preset:?} feedback={feedback}: pen samples only");
                let mut replay = Vec::new();
                DabGenerator::generate(stroke, engine.document().composition().color.space, &mut replay);
                assert_eq!(engine.backend().persistent, replay, "{preset:?} feedback={feedback}");
                let spray = replay
                    .iter()
                    .filter(|dab| {
                        dab.motion == [0., 0.]
                            && (dab.center.x - hold.x).hypot(dab.center.y - hold.y) <= 1.5
                    })
                    .count();
                assert_eq!(spray, (0.4f64 * f64::from(rate)).floor() as usize, "{preset:?} feedback={feedback}");
            }
        }
        let (mut input, mut engine) = engine("spray-lift", 512, 256);
        let mut brush = default_brush(DefaultBrushPreset::Airbrush);
        brush.diameter = 48.;
        brush.stabilization.strength = 0.1;
        engine.set_brush(brush).unwrap();
        engine.set_instant_feedback(InstantFeedbackConfig { use_platform_prediction: false, ..Default::default() }).unwrap();
        let mut down = event(1, PenPhase::Down, 120.);
        down.timestamp_ns = 1_000_000_000;
        down.pressure = 0.7;
        input.push(down).unwrap();
        engine.render_frame_for(down.timestamp_ns, down.timestamp_ns + 8_000_000).unwrap();
        let mut up = event(2, PenPhase::Up, 120.);
        up.timestamp_ns = down.timestamp_ns + 300_000_000;
        up.pressure = 0.0;
        input.push(up).unwrap();
        engine.render_frame_for(up.timestamp_ns, up.timestamp_ns + 8_000_000).unwrap();
        while engine.metrics().committed_strokes == 0 {
            engine.render_frame().unwrap();
        }
        let stroke = engine.completed_stroke.as_ref().unwrap();
        let mut replay = Vec::new();
        DabGenerator::generate(stroke, engine.document().composition().color.space, &mut replay);
        assert_eq!(engine.backend().persistent, replay);
        assert_eq!(replay.len(), 13);
        assert!(replay.iter().all(|dab| (dab.contact[0] - engine.settings.pressure.map(0.7)).abs() < 1e-5));
    }

    #[test]
    fn resting_airbrush_preview_has_no_zero_motion_duplicate() {
        for strength in [0.0f32, 0.1] {
            let (mut input, mut engine) = engine("airbrush-preview", 512, 256);
            let mut brush = default_brush(DefaultBrushPreset::Airbrush);
            brush.diameter = 40.;
            brush.stabilization.strength = strength;
            engine.set_brush(brush).unwrap();
            engine.set_instant_feedback(InstantFeedbackConfig::default()).unwrap();
            let mut down = event(1, PenPhase::Down, 100.);
            down.timestamp_ns = 8_000_000;
            input.push(down).unwrap();
            for step in 1..=3u64 {
                engine.render_frame_at(step * 8_000_000 + 2_000_000).unwrap();
                let persistent = &engine.backend().persistent;
                let preview = &engine.backend().preview;
                let duplicates = preview
                    .iter()
                    .filter(|dab| {
                        dab.motion == [0., 0.]
                            && !dab.is_completion()
                            && persistent.iter().any(|committed| committed.center == dab.center)
                    })
                    .count();
                assert_eq!(duplicates, 0, "strength={strength} step={step}: preview={preview:?}");
            }
        }
    }

    #[test]
    fn untapered_stamp_replay_preserves_live_batch_cuts() {
        let (mut input, mut engine) = engine("stamp-cuts", 512, 256);
        let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
        brush.diameter = 24.0;
        brush.stabilization.strength = 0.0;
        brush.taper.mode = layer_core::TaperMode::Off;
        engine.set_brush(brush).unwrap();
        engine
            .set_instant_feedback(InstantFeedbackConfig {
                enabled: false,
                use_platform_prediction: false,
                ..Default::default()
            })
            .unwrap();
        let mut down = event(1, PenPhase::Down, 20.0);
        down.timestamp_ns = 1_000_000;
        input.push(down).unwrap();
        let mut m1 = event(2, PenPhase::Move, 80.0);
        m1.timestamp_ns = 9_000_000;
        input.push(m1).unwrap();
        engine.render_frame_at(10_000_000).unwrap();
        let mut m2 = event(3, PenPhase::Move, 160.0);
        m2.timestamp_ns = 17_000_000;
        input.push(m2).unwrap();
        engine.render_frame_at(18_000_000).unwrap();
        let mut up = event(4, PenPhase::Up, 240.0);
        up.timestamp_ns = 25_000_000;
        input.push(up).unwrap();
        engine.render_frame_at(26_000_000).unwrap();
        while engine.metrics().committed_strokes == 0 {
            engine.render_frame().unwrap();
        }
        let live_dabs = engine.backend().persistent.clone();
        assert!(!live_dabs.is_empty());
        engine.rebuild_all = true;
        engine.render_frame().unwrap();
        assert_eq!(engine.backend().persistent, live_dabs);
    }

    #[test]
    fn untapered_stationary_spray_replay_preserves_rest_dabs() {
        let (mut input, mut engine) = engine("stamp-rest-cuts", 512, 256);
        let mut brush = default_brush(DefaultBrushPreset::Spray);
        brush.diameter = 24.0;
        brush.spacing = 0.5;
        brush.path.continuous_rate_hz = 60.0;
        brush.shape.count = 2;
        brush.shape.count_jitter = 0.0;
        brush.stabilization.strength = 0.0;
        brush.taper.mode = layer_core::TaperMode::Off;
        engine.set_brush(brush).unwrap();
        engine
            .set_instant_feedback(InstantFeedbackConfig {
                enabled: false,
                use_platform_prediction: false,
                ..Default::default()
            })
            .unwrap();
        let mut down = event(1, PenPhase::Down, 120.0);
        down.timestamp_ns = 1_000_000;
        down.pressure = 0.8;
        input.push(down).unwrap();
        engine.render_frame_at(1_000_000).unwrap();
        for step in 1..=6u64 {
            let now = 1_000_000 + step * 50_000_000;
            engine.render_frame_at(now).unwrap();
        }
        let mut up = event(2, PenPhase::Up, 120.0);
        up.timestamp_ns = 350_000_000;
        up.pressure = 0.0;
        input.push(up).unwrap();
        engine.render_frame_at(350_000_000).unwrap();
        while engine.metrics().committed_strokes == 0 {
            engine.render_frame().unwrap();
        }
        let live_dabs = engine.backend().persistent.clone();
        let stroke = engine.completed_stroke.as_ref().unwrap();
        assert!(stroke.rests.len() >= 2);
        engine.rebuild_all = true;
        engine.render_frame().unwrap();
        assert_eq!(engine.backend().persistent, live_dabs);
    }

    #[test]
    fn serialized_stamp_publication_holds_history_until_backed_and_rejects_failed_backing() {
        let (mut input, mut engine) = engine("stamp-serialized-pub", 512, 256);
        let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
        brush.diameter = 24.0;
        brush.stabilization.strength = 0.0;
        brush.taper.mode = layer_core::TaperMode::Off;
        engine.set_brush(brush).unwrap();
        let target = engine.document().working.target.unwrap();
        let s0_id = engine.document().target_raster(target).unwrap().identity();
        engine.backend_mut().hold_captures = true;

        input.push(event(1, PenPhase::Down, 20.0)).unwrap();
        input.push(event(2, PenPhase::Up, 80.0)).unwrap();
        engine.render_frame().unwrap();
        assert_eq!(engine.metrics().committed_strokes, 1);
        assert_eq!(engine.document().target_raster(target).unwrap().identity(), s0_id);
        assert!(!engine.can_undo());
        assert!(engine.raster_edit_pending());
        assert!(engine.capture_artwork(1).is_err());
        assert!(!engine.session_capture_pending());
        assert!(engine.capture_session(1).is_ok());
        assert!(engine.undo().is_err());

        engine.backend_mut().hold_captures = false;
        engine.render_frame().unwrap();
        let s1_id = engine.document().target_raster(target).unwrap().identity();
        assert_ne!(s1_id, s0_id);
        assert!(engine.can_undo());
        assert!(!engine.can_redo());
        assert!(!engine.raster_edit_pending());
        assert!(engine.capture_artwork(1).is_ok());
        assert!(engine.undo().unwrap());
        assert_eq!(engine.document().target_raster(target).unwrap().identity(), s0_id);
        assert!(engine.redo().unwrap());
        assert_eq!(engine.document().target_raster(target).unwrap().identity(), s1_id);
        let cp_before_failure = engine.checkpoint();
        let undo_before_failure = engine.undo_len();
        let redo_before_failure = engine.redo_len();

        engine.backend_mut().hold_captures = true;
        input.push(event(3, PenPhase::Down, 120.0)).unwrap();
        input.push(event(4, PenPhase::Up, 180.0)).unwrap();
        engine.render_frame().unwrap();
        let pub2 = engine.stamp_journal.head().unwrap().publication.clone().unwrap();
        pub2.publish(Err("backing failed".into())).unwrap();
        assert!(engine.poll_stamp_publication().unwrap());
        assert_eq!(engine.document().target_raster(target).unwrap().identity(), s1_id);
        assert_eq!(engine.checkpoint(), cp_before_failure);
        assert_eq!(engine.undo_len(), undo_before_failure);
        assert_eq!(engine.redo_len(), redo_before_failure);
        assert_eq!(engine.take_stamp_failures().len(), 1);
        assert!(!engine.stamp_journal.has_unpublished());

        engine.backend_mut().hold_captures = true;
        input.push(event(5, PenPhase::Down, 120.0)).unwrap();
        input.push(event(6, PenPhase::Up, 180.0)).unwrap();
        engine.render_frame().unwrap();
        let pub3 = engine.stamp_journal.head().unwrap().publication.clone().unwrap();
        let pending_tile = layer_core::raster::RasterTile::pending(
            layer_core::raster::RasterPlane::Color.descriptor(engine.document().composition().color),
        );
        let mut tiles = std::collections::BTreeMap::new();
        tiles.insert(
            layer_core::raster::TileKey {
                plane: layer_core::raster::RasterPlane::Color,
                coordinate: [0, 0],
            },
            pending_tile.clone(),
        );
        pub3.publish(Ok(layer_core::raster::RasterData { tiles: tiles.into(), watercolor: None })).unwrap();
        assert!(pub3.try_data().is_some());
        assert!(!pub3.host_backed());
        assert!(!pub3.failed());
        assert!(!engine.poll_stamp_publication().unwrap());
        assert!(engine.capture_session(1).is_ok());

        pending_tile.publish(Err("tile backing failed".into())).unwrap();
        assert!(pub3.failed());
        assert!(engine.poll_stamp_publication().unwrap());
        assert_eq!(engine.document().target_raster(target).unwrap().identity(), s1_id);
        assert_eq!(engine.checkpoint(), cp_before_failure);
        assert_eq!(engine.undo_len(), undo_before_failure);
        assert_eq!(engine.redo_len(), redo_before_failure);
        assert_eq!(engine.take_stamp_failures().len(), 1);
        assert!(!engine.stamp_journal.has_unpublished());
        assert!(engine.capture_session(1).is_ok());
    }

    #[test]
    fn single_pending_stamp_holds_next_contact_until_publish_or_failure() {
        let (mut input, mut engine) = engine("stamp-single-queue", 512, 256);
        let mut brush1 = default_brush(DefaultBrushPreset::Paintbrush);
        brush1.diameter = 24.0;
        brush1.stabilization.strength = 0.0;
        brush1.taper.mode = layer_core::TaperMode::Off;
        brush1.color_rgba_linear = [0.8, 0.1, 0.1, 1.0];
        let mut brush2 = brush1.clone();
        brush2.color_rgba_linear = [0.1, 0.8, 0.1, 1.0];
        engine.set_brush(brush1).unwrap();
        engine
            .set_instant_feedback(InstantFeedbackConfig {
                enabled: false,
                use_platform_prediction: false,
                ..Default::default()
            })
            .unwrap();
        let target = engine.document().working.target.unwrap();
        let s0_id = engine.document().target_raster(target).unwrap().identity();
        engine.backend_mut().hold_captures = true;

        input.push(event(1, PenPhase::Down, 20.0)).unwrap();
        input.push(event(2, PenPhase::Move, 80.0)).unwrap();
        input.push(event(3, PenPhase::Up, 120.0)).unwrap();
        engine.render_frame().unwrap();
        assert_eq!(engine.metrics().committed_strokes, 1);
        let pub1 = engine.stamp_journal.head().unwrap().publication.clone().unwrap();
        assert!(pub1.try_data().is_none());
        assert_eq!(engine.document().target_raster(target).unwrap().identity(), s0_id);

        engine.set_brush(brush2).unwrap();
        let mut s2_down = event(4, PenPhase::Down, 160.0);
        s2_down.timestamp_ns = 20_000_000;
        engine.capture_queued_contact(s2_down);
        input.push(s2_down).unwrap();
        let mut s2_up = event(5, PenPhase::Up, 220.0);
        s2_up.timestamp_ns = 30_000_000;
        input.push(s2_up).unwrap();
        engine.render_frame_at(30_000_000).unwrap();
        assert!(engine.has_pending_input());
        assert!(!engine.has_active_stroke());
        assert_eq!(engine.metrics().committed_strokes, 1);
        assert!(engine.capture_artwork(1).is_err());
        assert!(engine.capture_session(1).is_ok());

        publish_backed(&pub1, layer_core::raster::RasterPlane::Color, engine.document().composition().color);
        engine.backend_mut().hold_captures = false;
        engine.backend_mut().settling = None;

        engine.render_frame_at(40_000_000).unwrap();
        engine.render_frame_at(50_000_000).unwrap();
        assert!(!engine.has_pending_input());
        assert_eq!(engine.metrics().committed_strokes, 2);
        assert_eq!(engine.undo_len(), 2);
        assert!(engine.capture_artwork(1).is_ok());

        let (mut input2, mut engine2) = self::engine("stamp-single-s1-fail", 512, 256);
        let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
        brush.diameter = 24.0;
        brush.stabilization.strength = 0.0;
        brush.taper.mode = layer_core::TaperMode::Off;
        engine2.set_brush(brush).unwrap();
        engine2
            .set_instant_feedback(InstantFeedbackConfig {
                enabled: false,
                use_platform_prediction: false,
                ..Default::default()
            })
            .unwrap();
        let target2 = engine2.document().working.target.unwrap();
        let base2 = engine2.document().target_raster(target2).unwrap().identity();
        engine2.backend_mut().hold_captures = true;

        input2.push(event(1, PenPhase::Down, 20.0)).unwrap();
        input2.push(event(2, PenPhase::Up, 80.0)).unwrap();
        engine2.render_frame().unwrap();
        let bad_pub1 = engine2.stamp_journal.head().unwrap().publication.clone().unwrap();

        input2.push(event(3, PenPhase::Down, 140.0)).unwrap();
        input2.push(event(4, PenPhase::Up, 200.0)).unwrap();
        engine2.render_frame().unwrap();
        assert!(engine2.has_pending_input());
        assert_eq!(engine2.metrics().committed_strokes, 1);

        bad_pub1.publish(Err("s1 failed".into())).unwrap();
        engine2.backend_mut().hold_captures = false;
        engine2.backend_mut().settling = None;

        engine2.render_frame().unwrap();
        assert_eq!(engine2.undo_len(), 1);
        assert_ne!(engine2.document().target_raster(target2).unwrap().identity(), base2);
        assert_eq!(engine2.take_stamp_failures().len(), 1);
        assert!(!engine2.stamp_journal.has_unpublished());
    }

    #[test]
    fn stamp_next_contact_begins_before_previous_host_backing_completes() {
        let setup_engine = |name: &str| {
            let (input, mut eng) = engine(name, 512, 256);
            let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
            brush.diameter = 24.0;
            brush.stabilization.strength = 0.0;
            brush.taper.mode = layer_core::TaperMode::Off;
            eng.set_brush(brush).unwrap();
            eng.set_instant_feedback(InstantFeedbackConfig {
                enabled: false,
                use_platform_prediction: false,
                ..Default::default()
            })
            .unwrap();
            eng.backend_mut().hold_captures = true;
            (input, eng)
        };
        let publish_unbacked = |rev: &layer_core::raster::RasterRevision,
                                color: layer_core::color::DocumentColor| {
            let tile = layer_core::raster::RasterTile::pending(
                layer_core::raster::RasterPlane::Color
                    .descriptor(color),
            );
            let mut tiles = std::collections::BTreeMap::new();
            tiles.insert(
                layer_core::raster::TileKey {
                    plane: layer_core::raster::RasterPlane::Color,
                    coordinate: [0, 0],
                },
                tile.clone(),
            );
            rev.publish(Ok(layer_core::raster::RasterData {
                tiles: tiles.into(),
                watercolor: None,
            }))
            .unwrap();
            tile
        };
        let back_tile = |tile: &layer_core::raster::RasterTile| {
            let desc = tile.descriptor();
            let blob = layer_core::raster::TileBlob::encode(
                desc,
                &vec![1; desc.byte_len([layer_core::raster::TILE_SIZE; 2]).unwrap()],
            )
            .unwrap();
            tile.publish(Ok(blob)).unwrap();
        };

        let (mut input, mut eng) = setup_engine("stamp-overlap-normal");
        let color = eng.document().composition().color;
        let target = eng.document().working.target.unwrap();
        let s0_id = eng.document().target_raster(target).unwrap().identity();
        input.push(event(1, PenPhase::Down, 20.0)).unwrap();
        input.push(event(2, PenPhase::Move, 60.0)).unwrap();
        input.push(event(3, PenPhase::Up, 80.0)).unwrap();
        eng.render_frame().unwrap();
        let pub1 = eng.stamp_journal.head().unwrap().publication.clone().unwrap();
        let tile1 = publish_unbacked(&pub1, color);
        eng.backend_mut().settling = None;
        assert!(pub1.try_data().is_some() && !pub1.host_backed());

        let persistent_before = eng.backend().persistent.len();
        input.push(event(4, PenPhase::Down, 140.0)).unwrap();
        input.push(event(5, PenPhase::Move, 180.0)).unwrap();
        input.push(event(6, PenPhase::Up, 200.0)).unwrap();
        eng.render_frame().unwrap();
        assert!(eng.has_active_stroke());
        assert!(eng.backend().persistent.len() > persistent_before);
        assert_eq!(eng.metrics().committed_strokes, 1);
        assert_eq!(eng.undo_len(), 0);
        assert!(eng.has_pending_input());

        back_tile(&tile1);
        eng.render_frame().unwrap();
        assert_eq!(eng.undo_len(), 1);
        assert_eq!(eng.metrics().committed_strokes, 2);
        assert_eq!(eng.document().target_raster(target).unwrap().identity(), pub1.identity());
        let pub2 = eng.stamp_journal.head().unwrap().publication.clone().unwrap();
        publish_backed(&pub2, layer_core::raster::RasterPlane::Color, color);
        eng.backend_mut().hold_captures = false;
        eng.backend_mut().settling = None;
        eng.render_frame().unwrap();
        assert_eq!(eng.undo_len(), 2);
        assert!(!eng.has_pending_input());
        assert!(!eng.stamp_journal.has_unpublished());
        assert_eq!(eng.document().target_raster(target).unwrap().identity(), pub2.identity());
        assert!(eng.undo().unwrap());
        assert_eq!(eng.document().target_raster(target).unwrap().identity(), pub1.identity());
        assert!(eng.undo().unwrap());
        assert_eq!(eng.document().target_raster(target).unwrap().identity(), s0_id);

        let (mut input_fail, mut eng_fail) = setup_engine("stamp-overlap-s1-fail");
        let s0_fail = eng_fail.document().target_raster(target).unwrap().identity();
        input_fail.push(event(1, PenPhase::Down, 20.0)).unwrap();
        input_fail.push(event(2, PenPhase::Up, 80.0)).unwrap();
        eng_fail.render_frame().unwrap();
        let fail_pub1 = eng_fail.stamp_journal.head().unwrap().publication.clone().unwrap();
        let fail_tile1 = publish_unbacked(&fail_pub1, color);
        eng_fail.backend_mut().settling = None;

        input_fail.push(event(3, PenPhase::Down, 140.0)).unwrap();
        input_fail.push(event(4, PenPhase::Move, 180.0)).unwrap();
        eng_fail.render_frame().unwrap();
        assert!(eng_fail.has_active_stroke());

        fail_tile1.publish(Err("tile backing failed".into())).unwrap();
        eng_fail.backend_mut().hold_captures = false;
        eng_fail.render_frame().unwrap();
        assert_eq!(eng_fail.take_stamp_failures().len(), 1);
        assert!(eng_fail.has_active_stroke());
        assert_eq!(
            eng_fail.active_stroke.as_ref().unwrap().before.identity(),
            s0_fail
        );
        input_fail.push(event(5, PenPhase::Up, 220.0)).unwrap();
        eng_fail.render_frame().unwrap();
        eng_fail.render_frame().unwrap();
        assert_eq!(eng_fail.undo_len(), 1);
        assert_ne!(
            eng_fail.document().target_raster(target).unwrap().identity(),
            s0_fail
        );

        let (mut input_cancel, mut eng_cancel) = setup_engine("stamp-overlap-cancel-s2");
        input_cancel.push(event(1, PenPhase::Down, 20.0)).unwrap();
        input_cancel.push(event(2, PenPhase::Up, 80.0)).unwrap();
        eng_cancel.render_frame().unwrap();
        let cancel_pub1 = eng_cancel.stamp_journal.head().unwrap().publication.clone().unwrap();
        let cancel_tile1 = publish_unbacked(&cancel_pub1, color);
        eng_cancel.backend_mut().settling = None;

        input_cancel.push(event(3, PenPhase::Down, 140.0)).unwrap();
        input_cancel.push(event(4, PenPhase::Move, 180.0)).unwrap();
        eng_cancel.render_frame().unwrap();
        assert!(eng_cancel.has_active_stroke());

        input_cancel.push(event(5, PenPhase::Cancel, 180.0)).unwrap();
        eng_cancel.render_frame().unwrap();
        assert!(!eng_cancel.has_active_stroke());
        assert!(eng_cancel.stamp_journal.has_unpublished());

        back_tile(&cancel_tile1);
        eng_cancel.backend_mut().hold_captures = false;
        eng_cancel.render_frame().unwrap();
        assert_eq!(eng_cancel.undo_len(), 1);
        assert_eq!(
            eng_cancel.document().target_raster(target).unwrap().identity(),
            cancel_pub1.identity()
        );

        let (mut input_live, mut eng_live) = setup_engine("stamp-overlap-live-edit");
        let meta = |generation: u64| crate::live_edit::LiveContactMetadata {
            preset_id: 7,
            contact_generation: generation,
            primary_color_linear: [0.8, 0.1, 0.1, 1.0],
        };
        eng_live.set_live_contact(Some(meta(1)));
        let s1_down = event(1, PenPhase::Down, 20.0);
        eng_live.capture_queued_contact(s1_down);
        input_live.push(s1_down).unwrap();
        input_live.push(event(2, PenPhase::Up, 80.0)).unwrap();
        eng_live.render_frame().unwrap();
        let live_pub1 = eng_live.stamp_journal.head().unwrap().publication.clone().unwrap();
        let live_tile1 = publish_unbacked(&live_pub1, color);
        eng_live.backend_mut().settling = None;

        eng_live.set_live_contact(Some(meta(2)));
        let s2_down = event(3, PenPhase::Down, 140.0);
        eng_live.capture_queued_contact(s2_down);
        input_live.push(s2_down).unwrap();
        input_live.push(event(4, PenPhase::Move, 180.0)).unwrap();
        eng_live.render_frame().unwrap();
        assert!(eng_live.has_active_stroke());

        back_tile(&live_tile1);
        eng_live.backend_mut().hold_captures = false;
        eng_live.render_frame().unwrap();
        assert_eq!(eng_live.undo_len(), 1);
        assert_ne!(eng_live.live_edit_target().map(|(g, _)| g), Some(1));

        input_live.push(event(5, PenPhase::Up, 220.0)).unwrap();
        eng_live.render_frame().unwrap();
        eng_live.render_frame().unwrap();
        assert_eq!(eng_live.undo_len(), 2);
        assert!(matches!(
            eng_live.live_edit_status(),
            crate::live_edit::LiveEditStatus::Ready { .. }
        ));
        assert_eq!(eng_live.live_edit_target().map(|(g, _)| g), Some(2));
    }

    #[test]
    fn closing_stamp_non_memory_submission_error_fails_publication_and_unblocks_painting() {
        let (mut input, mut eng) = engine("stamp-sync-submit-err", 512, 256);
        let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
        brush.diameter = 24.0;
        brush.stabilization.strength = 0.0;
        brush.taper.mode = layer_core::TaperMode::Off;
        eng.set_brush(brush).unwrap();
        eng.set_instant_feedback(InstantFeedbackConfig {
            enabled: false,
            use_platform_prediction: false,
            ..Default::default()
        })
        .unwrap();
        eng.backend_mut().fail_submit = true;

        input.push(event(1, PenPhase::Down, 20.0)).unwrap();
        input.push(event(2, PenPhase::Up, 80.0)).unwrap();
        assert!(eng.render_frame().is_err());
        assert!(!eng.stamp_journal.has_unpublished());
        assert_eq!(eng.undo_len(), 0);
        assert_eq!(eng.take_stamp_failures().len(), 1);

        eng.backend_mut().fail_submit = false;
        input.push(event(3, PenPhase::Down, 120.0)).unwrap();
        input.push(event(4, PenPhase::Up, 180.0)).unwrap();
        eng.render_frame().unwrap();
        assert_eq!(eng.undo_len(), 1);
    }

    #[test]
    fn serialized_session_capture_reads_published_editor_directly() {
        let (mut input, mut eng) = engine("stamp-unpublished-current", 512, 256);
        let target = eng.document().working.target.unwrap();
        let initial_rev = eng.document().revision;
        let initial_cp = eng.checkpoint();
        let initial_raster_id = eng.document().target_raster(target).unwrap().identity();
        let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
        brush.diameter = 24.0;
        brush.stabilization.strength = 0.0;
        brush.taper.mode = layer_core::TaperMode::Off;
        eng.set_brush(brush).unwrap();
        eng.backend_mut().hold_captures = true;

        input.push(event(1, PenPhase::Down, 20.0)).unwrap();
        input.push(event(2, PenPhase::Up, 60.0)).unwrap();
        eng.render_frame().unwrap();

        assert!(!eng.backend().has_pending_submission());
        assert!(eng.raster_edit_pending());
        assert_eq!(eng.document().target_raster(target).unwrap().identity(), initial_raster_id);
        assert!(!eng.session_capture_pending());
        let captured = eng.capture_session(1).unwrap();
        assert_eq!(captured.artwork().checkpoint.artwork_generation, initial_rev);
        assert_eq!(captured.artwork().checkpoint.edit_checkpoint, initial_cp);
        let SourceTarget::Paint(handle) = target else { panic!("paint target") };
        let captured_raster = &captured.artwork().artwork.paint.get(handle).unwrap().raster;
        assert_eq!(captured_raster.identity(), initial_raster_id);
        assert!(captured_raster.try_data().is_some_and(|d| d.is_ok()));

        let (_, mut non_stamp) = engine("nonstamp-unpublished-current", 512, 256);
        let target2 = non_stamp.document().working.target.unwrap();
        let pending = layer_core::raster::RasterRevision::pending();
        non_stamp
            .apply_edit(Edit::SetRaster { target: target2, revision: pending })
            .unwrap();
        assert!(!non_stamp.raster_edit_pending());
        assert!(non_stamp.session_capture_pending());
        assert!(non_stamp.capture_session(1).is_err());
    }

    #[test]
    fn resolve_preview_stroke_matches_live_canvas_stroke() {
        for (preset, tool, taper_mode) in [
            (DefaultBrushPreset::Pencil, ToolKind::Mouse, layer_core::TaperMode::Auto),
            (DefaultBrushPreset::GPen, ToolKind::Mouse, layer_core::TaperMode::Auto),
            (DefaultBrushPreset::Paintbrush, ToolKind::Pen, layer_core::TaperMode::Fixed),
            (DefaultBrushPreset::Airbrush, ToolKind::Pen, layer_core::TaperMode::Off),
        ] {
            let (mut input, mut live) = engine("preview-parity", 1024, 512);
            let mut brush = default_brush(preset);
            brush.taper.mode = taper_mode;
            brush.stabilization.strength = 0.25;
            live.set_brush(brush.clone()).unwrap();
            live.set_instant_feedback(InstantFeedbackConfig {
                enabled: false,
                use_platform_prediction: false,
                ..Default::default()
            })
            .unwrap();
            live.render_frame().unwrap();
            let transform = *live.transforms.back().unwrap();
            let view_revision = transform.revision;
            let flags = SampleFlags(
                SampleFlags::PRIMARY.0 | SampleFlags::MEASURED_TILT.0 | SampleFlags::BARREL_TWIST.0,
            );
            let events: Vec<PenEvent> = (0..=40u64)
                .map(|i| {
                    let t = i as f32 / 40.0;
                    PenEvent {
                        device_id: 1,
                        sequence: i + 1,
                        timestamp_ns: 1_000_000_000 + i * 5_000_000,
                        view_revision,
                        surface_position: Point {
                            x: 80.0 + 480.0 * t,
                            y: 256.0 + 40.0 * (std::f32::consts::TAU * t).sin(),
                        },
                        pressure: 0.35 + 0.65 * (std::f32::consts::PI * t).sin().max(0.0),
                        tilt_radians: [0.55, 0.1],
                        twist_radians: 0.4 * t,
                        distance: 0.0,
                        phase: if i == 0 {
                            PenPhase::Down
                        } else if i == 40 {
                            PenPhase::Up
                        } else {
                            PenPhase::Move
                        },
                        tool,
                        flags,
                    }
                })
                .collect();
            for &ev in &events {
                input.push(ev).unwrap();
            }
            let mut clock = events.last().unwrap().timestamp_ns;
            while live.completed_stroke.is_none()
                || live.has_pending_input()
                || live.has_pending_document_edits()
            {
                clock += 5_000_000;
                live.render_frame_at(clock).unwrap();
            }
            let committed = live.completed_stroke.clone().expect("live stroke committed");
            let mut live_dabs = Vec::new();
            DabGenerator::generate(
                &committed,
                live.document().composition().color.space,
                &mut live_dabs,
            );
            let surface_to_document = transform.surface_to_document;
            let input_scale = live.view().document_to_surface[0].hypot(live.view().document_to_surface[1]);
            let (_, _, preview_dabs) = live
                .resolve_preview_stroke(&brush, &events, surface_to_document, input_scale, true)
                .unwrap();
            assert_eq!(preview_dabs, live_dabs, "{preset:?} {tool:?} {taper_mode:?}");
        }
    }

    #[test]
    fn equal_and_backwards_timestamps_never_throw_pencil_dabs_beyond_input_path() {
        for (smoothing, feedback_enabled) in [(0.0, false), (0.1, false), (0.0, true), (0.1, true)] {
            let (mut input, mut live) = engine("pencil-monotonic", 1024, 512);
            let mut brush = default_brush(DefaultBrushPreset::Pencil);
            brush.diameter = 14.0;
            brush.opacity = 0.7;
            brush.stabilization.strength = smoothing;
            live.set_brush(brush).unwrap();
            live.set_instant_feedback(InstantFeedbackConfig {
                enabled: feedback_enabled,
                use_platform_prediction: false,
                timestamp_resolution_micros: 1_000,
                ..Default::default()
            })
            .unwrap();
            live.render_frame().unwrap();
            let transform = *live.transforms.back().unwrap();
            let view_revision = transform.revision;
            let device = std::sync::Arc::new(content_input::InputDevice::pen(
                1,
                content_input::Axes(content_input::Axes::PRESSURE.0 | content_input::Axes::TILT.0),
                content_input::DeviceFeatures::HISTORY,
                1,
            ));

            let path = [
                (120.0f32, 220.0f32, 0u64),
                (140.0, 222.0, 0),
                (160.0, 226.0, 0),
                (180.0, 232.0, 1),
                (200.0, 238.0, 1),
                (380.0, 420.0, 0),
                (220.0, 244.0, 4),
                (240.0, 250.0, 2),
                (260.0, 256.0, 8),
                (280.0, 260.0, 8),
                (300.0, 264.0, 12),
                (320.0, 268.0, 11),
            ];
            let base_ns = 1_000_000_000u64;
            let mut normalizer = content_input::ContactNormalizer::with_bounds(
                content_input::SurfaceBounds::from_size(1024.0, 512.0),
            );
            let mut pen_input = crate::PenInput::default();
            let mut accepted_bounds = (f32::INFINITY, f32::NEG_INFINITY, f32::INFINITY, f32::NEG_INFINITY);
            let mut seq = 0u64;
            let raw: Vec<content_input::Sample> = path
                .iter()
                .enumerate()
                .map(|(index, &(x, y, ms))| {
                    let phase = if index == 0 {
                        PenPhase::Down
                    } else if index + 1 == path.len() {
                        PenPhase::Up
                    } else {
                        PenPhase::Move
                    };
                    content_input::Sample {
                        position: [x, y],
                        pressure: if phase == PenPhase::Up { 0.0 } else { 0.65 },
                        tilt: [0.3, -0.2],
                        twist: 0.0,
                        distance: 0.0,
                        time_ns: base_ns + ms * 1_000_000,
                        phase,
                        estimate: None,
                    }
                })
                .collect();
            let meta = content_input::BatchMeta::new(
                device,
                1,
                ToolKind::Pen,
                SampleFlags::MEASURED_TILT,
                base_ns + 20_000_000,
            )
            .with_view_revision(view_revision);
            for batch in normalizer.normalize_real(meta, &raw) {
                for sample in batch.samples() {
                    seq += 1;
                    let ev = PenEvent::from_sample(&batch, sample, seq);
                    if let Some(filtered) = pen_input.filter(ev) {
                        let doc_pos = transform.map(filtered.surface_position);
                        accepted_bounds.0 = accepted_bounds.0.min(doc_pos.x);
                        accepted_bounds.1 = accepted_bounds.1.max(doc_pos.x);
                        accepted_bounds.2 = accepted_bounds.2.min(doc_pos.y);
                        accepted_bounds.3 = accepted_bounds.3.max(doc_pos.y);
                        input.push(filtered).unwrap();
                        live.render_frame_at(filtered.timestamp_ns + 1_000_000).unwrap();
                        let reach = if feedback_enabled { 48.0 } else { 14.0 };
                        for dab in live.backend().persistent.iter().chain(&live.backend().preview) {
                            assert!(
                                dab.center.x >= accepted_bounds.0 - reach
                                    && dab.center.x <= accepted_bounds.1 + reach
                                    && dab.center.y >= accepted_bounds.2 - reach
                                    && dab.center.y <= accepted_bounds.3 + reach,
                                "smoothing={smoothing} feedback={feedback_enabled}: dab {:?} left path reach {:?}",
                                dab.center,
                                accepted_bounds
                            );
                        }
                    }
                }
            }
            let mut clock = base_ns + 20_000_000;
            while live.completed_stroke.is_none()
                || live.has_pending_input()
                || live.has_pending_document_edits()
            {
                clock += 5_000_000;
                live.render_frame_at(clock).unwrap();
            }
            let committed = live.completed_stroke.clone().expect("pencil stroke committed");
            let mut dabs = Vec::new();
            DabGenerator::generate(&committed, live.document().composition().color.space, &mut dabs);
            assert!(!dabs.is_empty());
            for dab in &dabs {
                assert!(
                    dab.center.x >= accepted_bounds.0 - 14.0
                        && dab.center.x <= accepted_bounds.1 + 14.0
                        && dab.center.y >= accepted_bounds.2 - 14.0
                        && dab.center.y <= accepted_bounds.3 + 14.0,
                    "smoothing={smoothing} feedback={feedback_enabled}: committed dab {:?} left path reach {:?}",
                    dab.center,
                    accepted_bounds
                );
            }
        }
    }

    #[test]
    fn liquify_dabs_match_document_space_translation_across_layer_offsets() {
        use layer_core::authored::{Artwork, Occurrence, OccurrenceContent, PaintSource, PortableId};
        #[derive(Default)]
        struct Capture {
            inner: RecordingRenderer,
            by_target: std::collections::BTreeMap<SourceTarget, Vec<Dab>>,
        }
        impl CanvasRenderer for Capture {
            type Error = BackendError;
            fn document_color(&self) -> layer_core::color::DocumentColor { self.inner.document_color() }
            fn resize_surface(&mut self, w: u32, h: u32) -> Result<(), Self::Error> { self.inner.resize_surface(w, h) }
            fn prepare_asset(&mut self, a: &AssetId, i: HostImage<'_>) -> Result<(), Self::Error> { self.inner.prepare_asset(a, i) }
            fn release_asset(&mut self, a: &AssetId) { self.inner.release_asset(a) }
            fn submit(&mut self, packet: FramePacket<'_>) -> Result<(), Self::Error> {
                for b in packet.dab_batches.iter().filter(|b| b.kind == DabBatchKind::Persistent) {
                    let s = b.first_dab as usize;
                    let e = s + b.dab_count as usize;
                    self.by_target.entry(b.target).or_default().extend_from_slice(&packet.dabs[s..e]);
                }
                self.inner.submit(packet)
            }
            fn poll_pending(&mut self, v: ViewState) -> Result<(), Self::Error> { self.inner.poll_pending(v) }
            fn has_pending_submission(&self) -> bool { self.inner.has_pending_submission() }
            fn wet_status(&mut self) -> layer_render::WetStatus { self.inner.wet_status() }
            fn end_wash(&mut self, t: SourceTarget, p: layer_core::raster::RasterIdentity) { self.inner.end_wash(t, p) }
            fn set_display_rate(&mut self, h: u32) { self.inner.set_display_rate(h) }
        }
        let offsets = [[0, 0], [-24, 5], [15, 16], [6, -22]];
        let make_doc = || {
            let mut art = Artwork::new([640, 480]).unwrap();
            let mut rows = Vec::new();
            let mut targets = Vec::new();
            for (n, offset) in offsets.into_iter().enumerate() {
                let paint = art.paint.insert(PortableId::random(), PaintSource {
                    domain: [640, 480], raster: Default::default(), base: None, operations: Arc::default(),
                }).unwrap();
                let mut occ = Occurrence::new(OccurrenceContent::Paint(paint), format!("Paint {n}"));
                occ.offset = offset;
                rows.push(art.occurrences.insert(PortableId::random(), occ).unwrap());
                targets.push(SourceTarget::Paint(paint));
            }
            let root = art.compositions.get(art.root).unwrap().result;
            art.stacks.get_mut(root).unwrap().entries = rows.clone();
            (Document::from_artwork(art).unwrap(), rows, targets)
        };
        let d2s = [0.9140625f32, 0., 0., 0.9140625, 366.5, 272.625];
        let inv = 1. / 0.9140625f32;
        let s2d = [inv, 0., 0., inv, -366.5 * inv, -272.625 * inv];
        let transform = ViewTransform { revision: 1, surface_to_document: s2d };
        let v = ViewState { width_px: 1280, height_px: 900, document_to_surface: d2s };
        let run = |indices: &[usize]| {
            let (doc, rows, targets) = make_doc();
            let mut cap = Capture::default();
            cap.inner.size = [1280, 900];
            let (mut input, consumer) = input_queue(256);
            let mut engine = CanvasEngine::new(cap, doc, consumer, v, transform).unwrap();
            let mut w = engine.document().working.clone();
            w.occurrence = Some(rows[indices[0]]);
            w.target = Some(targets[indices[0]]);
            w.layer_selection = indices.iter().map(|&i| rows[i]).collect();
            engine.apply_edit(Edit::Working(w)).unwrap();
            let mut brush = default_brush(DefaultBrushPreset::LiquifyPush);
            brush.diameter = 180.;
            engine.set_brush(brush).unwrap();
            let start_ns = 3_000_000_000u64;
            for i in 0..21u64 {
                let u = 195. + i as f32 * 7.;
                let vv = 185. + i as f32 * 3.;
                let ts = start_ns + i * 16_000_000;
                input.push(PenEvent {
                    sequence: i + 1,
                    timestamp_ns: ts,
                    phase: if i == 0 { PenPhase::Down } else { PenPhase::Move },
                    tool: ToolKind::Pen,
                    device_id: 0,
                    surface_position: Point { x: d2s[0] * u + d2s[4], y: d2s[3] * vv + d2s[5] },
                    pressure: 1.,
                    tilt_radians: [0.; 2],
                    twist_radians: 0.,
                    distance: 0.,
                    view_revision: 1,
                    flags: SampleFlags::NONE,
                }).unwrap();
                engine.render_frame_at(ts).unwrap();
            }
            let up_ts = start_ns + 21 * 16_000_000;
            input.push(PenEvent {
                sequence: 22,
                timestamp_ns: up_ts,
                phase: PenPhase::Up,
                tool: ToolKind::Pen,
                device_id: 0,
                surface_position: Point { x: d2s[0] * (195. + 20. * 7.) + d2s[4], y: d2s[3] * (185. + 20. * 3.) + d2s[5] },
                pressure: 0.,
                tilt_radians: [0.; 2],
                twist_radians: 0.,
                distance: 0.,
                view_revision: 1,
                flags: SampleFlags::NONE,
            }).unwrap();
            let mut now = up_ts;
            for _ in 0..40 {
                engine.render_frame_at(now).unwrap();
                now += 16_000_000;
            }
            (targets, std::mem::take(&mut engine.backend_mut().by_target))
        };
        let (doc_targets, doc_run) = run(&[0]);
        let doc_dabs = &doc_run[&doc_targets[0]];
        assert!(!doc_dabs.is_empty());
        let (multi_targets, multi) = run(&[1, 2, 3]);
        for n in 1..4 {
            let expected: Vec<_> = doc_dabs
                .iter()
                .map(|&dab| translate_dab(dab, [-offsets[n][0] as f32, -offsets[n][1] as f32]))
                .collect();
            assert_eq!(multi[&multi_targets[n]], expected, "multi-layer member {n} dabs diverged from translated document-space dabs");
            let (single_targets, single) = run(&[n]);
            assert_eq!(single[&single_targets[n]], expected, "single-layer member {n} dabs diverged from translated document-space dabs");
        }
    }

    fn draw_simple_stamp_stroke(
        producer: &mut crate::InputProducer<PenEvent>,
        engine: &mut CanvasEngine<RecordingRenderer>,
        seq_start: u64,
        y: f32,
    ) {
        let ev = |seq: u64, phase: PenPhase, x: f32| {
            let mut e = event(seq, phase, x);
            e.surface_position.y = y;
            e
        };
        for e in [
            ev(seq_start, PenPhase::Down, 40.0),
            ev(seq_start + 1, PenPhase::Move, 80.0),
            ev(seq_start + 2, PenPhase::Move, 120.0),
            ev(seq_start + 3, PenPhase::Up, 120.0),
        ] {
            producer.push(e).unwrap();
            engine.capture_queued_contact(e);
        }
    }

    fn pump_live_edit_dabs<B: CanvasRenderer>(engine: &mut CanvasEngine<B>) {
        while let Some(job) = engine.take_live_edit_dab_job() {
            let id = job.id;
            let output = job.run();
            engine.complete_live_edit_dab_job(id, output);
        }
    }

    fn render_live_frame<B: CanvasRenderer>(engine: &mut CanvasEngine<B>, now_ns: u64) {
        pump_live_edit_dabs(engine);
        engine.render_frame_at(now_ns).unwrap();
        pump_live_edit_dabs(engine);
    }

    fn live_test_engine() -> (crate::InputProducer<PenEvent>, CanvasEngine<RecordingRenderer>) {
        let (producer, mut engine) = engine("Live edit", 512, 256);
        let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
        engine.set_brush(brush.clone()).unwrap();
        engine.set_live_contact(Some(crate::LiveContactMetadata {
            preset_id: 1,
            contact_generation: 1,
            primary_color_linear: brush.color_rgba_linear,
        }));
        (producer, engine)
    }

    #[test]
    fn live_edit_holds_next_pen_down_and_blocks_parking_while_settle_pending() {
        let (mut producer, mut engine) = live_test_engine();
        let brush = engine.configured_brush().clone();

        engine.backend_mut().hold_captures = true;
        draw_simple_stamp_stroke(&mut producer, &mut engine, 1, 64.0);
        render_live_frame(&mut engine, 10_000_000);
        let CompletedStroke::Shared(shared_completed) = engine.completed_stroke.as_ref().unwrap() else {
            panic!("retained stamp stroke must share Arc<Stroke>");
        };
        assert!(Arc::ptr_eq(
            shared_completed,
            engine.live_edit.pending_original.as_ref().unwrap().stroke.as_ref().unwrap(),
        ));
        assert!(!engine.live_edit_settle_pending());
        assert!(!engine.session_capture_pending());

        engine.backend_mut().hold_captures = false;
        render_live_frame(&mut engine, 20_000_000);
        engine.poll_stamp_publication().unwrap();
        assert!(matches!(engine.live_edit_status(), crate::LiveEditStatus::Ready { .. }));

        engine.backend_mut().hold_captures = true;
        let mut bigger = brush.clone();
        bigger.diameter = 48.0;
        assert_eq!(
            engine.settle_last_stroke(crate::LiveBrushEdit::replace(bigger)),
            crate::LiveEditSubmitResult::Accepted
        );
        assert!(engine.live_edit_settle_pending());
        assert!(!engine.can_park());
        assert!(engine.raster_backing_pending());
        assert!(engine.raster_edit_pending());

        draw_simple_stamp_stroke(&mut producer, &mut engine, 10, 128.0);
        render_live_frame(&mut engine, 30_000_000);
        assert!(engine.live_edit_settle_pending());
        assert!(!engine.can_park());
        assert!(engine.has_pending_input());
        assert!(!engine.has_active_stroke());

        assert!(engine.flush_pending_edits().is_err());
        assert!(engine.live_edit_settle_pending());
        assert!(!engine.can_park());

        engine.backend_mut().hold_captures = false;
        render_live_frame(&mut engine, 40_000_000);
        render_live_frame(&mut engine, 50_000_000);
        assert!(!engine.live_edit_settle_pending());
        assert!(engine.can_park());
        assert!(!engine.has_pending_input());
    }

    #[test]
    fn live_edit_pre_publication_invalidation_rejection_and_queue_bound() {
        let (mut producer, mut engine) = live_test_engine();
        let brush = engine.configured_brush().clone();

        engine.backend_mut().hold_captures = true;
        draw_simple_stamp_stroke(&mut producer, &mut engine, 1, 64.0);
        render_live_frame(&mut engine, 10_000_000);
        engine.invalidate_live_edit();
        engine.backend_mut().hold_captures = false;
        render_live_frame(&mut engine, 20_000_000);
        engine.poll_stamp_publication().unwrap();
        assert_eq!(engine.live_edit_status(), crate::LiveEditStatus::NoStroke);

        engine.backend_mut().hold_captures = true;
        draw_simple_stamp_stroke(&mut producer, &mut engine, 10, 96.0);
        render_live_frame(&mut engine, 30_000_000);
        assert_eq!(engine.live_edit_status(), crate::LiveEditStatus::PendingPublication);
        let mut bigger = brush.clone();
        bigger.diameter = 36.0;
        assert_eq!(
            engine.settle_last_stroke(crate::LiveBrushEdit::replace(bigger.clone())),
            crate::LiveEditSubmitResult::Accepted
        );
        engine.backend_mut().refuse_queued = true;
        engine.backend_mut().hold_captures = false;
        render_live_frame(&mut engine, 40_000_000);
        engine.poll_stamp_publication().unwrap();
        assert!(!engine.live_edit_settle_pending());
        assert_eq!(engine.live_edit_status(), crate::LiveEditStatus::NoStroke);
        assert!(engine.take_live_edit_notices().contains(&crate::LiveEditNotice::CouldNotRedraw));

        draw_simple_stamp_stroke(&mut producer, &mut engine, 20, 128.0);
        render_live_frame(&mut engine, 50_000_000);
        engine.poll_stamp_publication().unwrap();
        assert!(matches!(engine.live_edit_status(), crate::LiveEditStatus::Ready { .. }));
        for i in 0..crate::MAX_ACCEPTED_SETTLES {
            let mut next = brush.clone();
            next.diameter = 20.0 + i as f32;
            assert_eq!(
                engine.settle_last_stroke(crate::LiveBrushEdit::replace(next)),
                crate::LiveEditSubmitResult::Accepted
            );
        }
        assert_eq!(
            engine.settle_last_stroke(crate::LiveBrushEdit::replace(bigger)),
            crate::LiveEditSubmitResult::Declined(crate::LiveEditNotice::QueueFull)
        );
    }

    #[test]
    fn live_edit_held_escape_withdraws_preview_and_gated_cancel_skips_restore() {
        let (mut producer, mut engine) = live_test_engine();
        let brush = engine.configured_brush().clone();

        draw_simple_stamp_stroke(&mut producer, &mut engine, 1, 64.0);
        render_live_frame(&mut engine, 10_000_000);
        engine.poll_stamp_publication().unwrap();
        let stroke_id_after_draw = engine.document().next_stroke_id();

        engine.backend_mut().held = true;
        let mut preview_brush = brush.clone();
        preview_brush.diameter = 44.0;
        assert_eq!(
            engine.preview_last_stroke(7, crate::LiveBrushEdit::replace(preview_brush.clone())),
            crate::LiveEditSubmitResult::Accepted
        );
        render_live_frame(&mut engine, 20_000_000);
        assert_eq!(engine.backend().live_preview_submits, 0);

        engine.cancel_live_edit_preview(Some(7));
        engine.backend_mut().held = false;
        render_live_frame(&mut engine, 30_000_000);
        assert_eq!(engine.backend().live_preview_submits, 0);
        assert_eq!(engine.document().next_stroke_id(), stroke_id_after_draw);

        engine.backend_mut().hold_captures = true;
        assert_eq!(
            engine.settle_last_stroke(crate::LiveBrushEdit::replace(preview_brush)),
            crate::LiveEditSubmitResult::Accepted
        );
        render_live_frame(&mut engine, 40_000_000);
        let mut b_brush = brush.clone();
        b_brush.diameter = 60.0;
        assert_eq!(
            engine.preview_last_stroke(8, crate::LiveBrushEdit::replace(b_brush)),
            crate::LiveEditSubmitResult::Accepted
        );
        engine.cancel_live_edit_preview(Some(8));
        assert!(engine.live_edit.pending_restore.is_none());
        engine.backend_mut().hold_captures = false;
        render_live_frame(&mut engine, 50_000_000);
        assert!(!engine.live_edit_settle_pending());
        assert_eq!(engine.document().next_stroke_id(), stroke_id_after_draw);
    }

    #[test]
    fn live_edit_scope_admits_airbrush_and_charges_renderer_page_set() {
        let doc = Document::new(
            layer_core::authored::PortableId::random(),
            512,
            256,
            layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() },
        );
        let target = doc.working.target.unwrap();
        let airbrush = layer_core::default_brush(layer_core::DefaultBrushPreset::Airbrush);
        assert!(crate::is_live_edit_eligible(&airbrush, StrokeTool::Brush, Some(target)));

        let mut paintbrush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
        paintbrush.rendering.wet_edge = 1.0;
        let style = DabStyle::for_brush(&paintbrush, StrokeTool::Brush);
        assert!(crate::is_live_edit_eligible(&paintbrush, StrokeTool::Brush, Some(target)));

        let dab = Dab {
            center: Point { x: 210.0, y: 100.0 },
            radii: [3.0, 3.0],
            rotation: [1.0, 0.0],
            dilution: 0.0, motion: [0.0; 2],
            color_rgba_linear: [1.0, 0.0, 0.0, 1.0],
            flow: 1.0,
            hardness: 1.0,
            texture_sign: [1.0, 1.0],
            material: [0.0, 0.0, 1.0, 0.0],
            previous: [0.0; 4],
            contact: [0.0; 4],
            previous_contact: [0.0; 4],
        };
        let pages = layer_render::stamp_touched_pages(&style, &[dab], [512, 256], 0);
        assert_eq!(pages.into_iter().collect::<Vec<_>>(), [[0, 0]], "a wet edge stays on the pages its paint touches");

        let mut rotated_tip_brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
        let analytic_style = DabStyle::for_brush(&rotated_tip_brush, StrokeTool::Brush);
        rotated_tip_brush.tip = layer_core::BrushTip::Mask(AssetId::from("tip:test"));
        let rotated_style = DabStyle::for_brush(&rotated_tip_brush, StrokeTool::Brush);
        let angled = Dab {
            center: Point { x: 244.0, y: 100.0 },
            radii: [14.0, 4.0],
            rotation: [std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2],
            ..dab
        };
        assert!(!layer_render::stamp_touched_pages(&analytic_style, &[angled], [512, 256], 0).contains(&[1, 0]));
        let rotated_pages = layer_render::stamp_touched_pages(&rotated_style, &[angled], [512, 256], 0);
        assert!(rotated_pages.contains(&[1, 0]));
    }

    fn paint_damages_only_the_ink_of_its_tip(mirrored: bool) {
        let (mut producer, mut engine) = live_test_engine();
        engine.backend_mut().tip_bounds = Some(layer_render::TipBounds { extent: [256; 2], min: [96; 2], max: [160; 2] });
        let mut brush = engine.configured_brush().clone();
        brush.tip = layer_core::BrushTip::Mask(AssetId::from("tip:margins"));
        brush.diameter = 100.0;
        engine.set_brush(brush.clone()).unwrap();
        if mirrored { engine.apply_edit(rulers_edit(engine.document(), vec![mirrored_at(64.)])).unwrap(); }
        let only_ink = |engine: &mut CanvasEngine<RecordingRenderer>, stage: &str| {
            let damages = std::mem::take(&mut engine.backend_mut().damages);
            assert!(!damages.is_empty(), "{stage} drew nothing");
            for [damage, whole] in damages {
                let height = |rect: Rect| rect.max.y - rect.min.y;
                assert!(height(damage) < height(whole) * 0.5 && !damage.is_empty(), "{stage}: {damage:?} of {whole:?}");
            }
        };

        engine.backend_mut().hold_captures = true;
        draw_simple_stamp_stroke(&mut producer, &mut engine, 1, 128.0);
        render_live_frame(&mut engine, 10_000_000);
        only_ink(&mut engine, "stroke");

        engine.rebuild_completed = true;
        engine.build_full_scene();
        let replayed = engine.batches.iter().fold(Rect::EMPTY, |all, batch| all.union(batch.damage));
        let whole = damage_for_dabs(&engine.dabs);
        assert!(!replayed.is_empty() && replayed.max.y - replayed.min.y < (whole.max.y - whole.min.y) * 0.5, "replay: {replayed:?} of {whole:?}");

        engine.backend_mut().hold_captures = false;
        render_live_frame(&mut engine, 20_000_000);
        engine.poll_stamp_publication().unwrap();
        engine.backend_mut().damages.clear();

        brush.opacity = 0.5;
        assert_eq!(engine.preview_last_stroke(1, crate::LiveBrushEdit::replace(brush.clone())), crate::LiveEditSubmitResult::Accepted);
        render_live_frame(&mut engine, 30_000_000);
        render_live_frame(&mut engine, 40_000_000);
        only_ink(&mut engine, "live edit preview");

        assert_eq!(engine.settle_last_stroke(crate::LiveBrushEdit::replace(brush)), crate::LiveEditSubmitResult::Accepted);
        render_live_frame(&mut engine, 50_000_000);
        render_live_frame(&mut engine, 60_000_000);
        only_ink(&mut engine, "live edit settle");
    }

    #[test]
    fn a_tip_with_empty_margins_damages_only_its_ink_live_edited_and_replayed() {
        for mirrored in [false, true] { paint_damages_only_the_ink_of_its_tip(mirrored); }
    }

    #[test]
    fn live_edit_amend_error_maps_only_memory_budget_to_out_of_memory() {
        let (mut producer, mut engine) = live_test_engine();
        let brush = engine.configured_brush().clone();
        draw_simple_stamp_stroke(&mut producer, &mut engine, 1, 64.0);
        render_live_frame(&mut engine, 10_000_000);
        engine.poll_stamp_publication().unwrap();
        assert!(matches!(engine.live_edit_status(), crate::LiveEditStatus::Ready { .. }));

        let target_generation = engine.live_edit.editable.as_ref().unwrap().target_generation;
        let desc = layer_core::raster::RasterPlane::Color
            .descriptor(engine.document().composition().color);
        let blob = layer_core::raster::TileBlob::encode(
            desc,
            &vec![0u8; desc.byte_len([layer_core::raster::TILE_SIZE; 2]).unwrap()],
        )
        .unwrap();
        let mut tiles = std::collections::BTreeMap::new();
        tiles.insert(
            layer_core::raster::TileKey {
                plane: layer_core::raster::RasterPlane::Color,
                coordinate: [99, 99],
            },
            layer_core::raster::RasterTile::backed(blob),
        );
        let bad_extent = layer_core::raster::RasterRevision::backed(layer_core::raster::RasterData {
            tiles: tiles.into(),
            watercolor: None,
        });
        engine.live_edit.active_settle = Some(crate::live_edit::ActiveLiveSettle {
            target_generation,
            attempt: StrokeId::transient(99),
            brush: brush.clone(),
            visible_bounds: Rect::EMPTY,
            publication: bad_extent,
            stage: crate::live_edit::AttemptStage::FinalSubmitted,
            had_transient_before: false,
        });
        let last_good = engine
            .document()
            .target_raster(engine.document().working.target.unwrap())
            .unwrap()
            .identity();
        engine.poll_live_edit_settle();
        assert_eq!(
            engine.take_live_edit_notices(),
            vec![crate::LiveEditNotice::CouldNotRedraw]
        );
        assert_eq!(
            engine
                .document()
                .target_raster(engine.document().working.target.unwrap())
                .unwrap()
                .identity(),
            last_good
        );
        let failed_capture = layer_core::raster::RasterRevision::pending();
        let _ = failed_capture.publish(Err("capture failed".into()));
        engine.live_edit.active_settle = Some(crate::live_edit::ActiveLiveSettle {
            target_generation,
            attempt: StrokeId::transient(100),
            brush,
            visible_bounds: Rect::EMPTY,
            publication: failed_capture,
            stage: crate::live_edit::AttemptStage::FinalSubmitted,
            had_transient_before: false,
        });
        engine.poll_live_edit_settle();
        assert_eq!(
            engine.take_live_edit_notices(),
            vec![crate::LiveEditNotice::CouldNotRedraw]
        );
        assert_eq!(
            engine
                .document()
                .target_raster(engine.document().working.target.unwrap())
                .unwrap()
                .identity(),
            last_good
        );
        assert!(engine.live_edit.pending_restore.is_some());
        assert_eq!(
            crate::live_edit::amend_error_notice(&layer_core::DocumentError::MemoryBudgetExceeded),
            crate::LiveEditNotice::OutOfMemory
        );
        assert_eq!(
            crate::live_edit::amend_error_notice(&layer_core::DocumentError::InvalidLayerOperation(
                "other"
            )),
            crate::LiveEditNotice::CouldNotRedraw
        );
    }

    #[test]
    fn live_edit_truncated_stroke_is_not_editable_in_either_lift_order() {
        for lifted in [false, true] {
            let (mut input, mut canvas) = live_test_engine();
            canvas.set_brush(BrushSnapshot::default()).unwrap();
            canvas.render_frame().unwrap();
            let ev = |seq: u64, phase: PenPhase, x: f32| {
                let mut e = event(seq, phase, x);
                e.surface_position.y = 64.0;
                e
            };
            input.push(ev(1, PenPhase::Down, 20.)).unwrap();
            input.push(ev(2, PenPhase::Move, 30.)).unwrap();
            input.push(ev(12, PenPhase::Move, 40.)).unwrap();
            canvas.render_frame_at(1_000_000_000).unwrap();
            assert!(
                canvas.backend().persistent_dabs > 0 && canvas.has_active_stroke(),
                "lifted {lifted}: dabs={} active={}",
                canvas.backend().persistent_dabs,
                canvas.has_active_stroke()
            );
            input.push(ev(13, PenPhase::Move, 60.)).unwrap();
            if lifted {
                input.push(ev(14, PenPhase::Up, 90.)).unwrap();
            }
            canvas.backend_mut().refuse_memory = true;
            canvas.render_frame_at(2_000_000_000).unwrap();
            canvas.backend_mut().refuse_memory = false;
            if !lifted {
                for (sequence, phase, x) in [(14, PenPhase::Move, 80.), (15, PenPhase::Up, 90.)] {
                    input.push(ev(sequence, phase, x)).unwrap();
                }
            }
            for frame in 3..8 {
                canvas.render_frame_at(frame * 1_000_000_000).unwrap();
                canvas.poll_stamp_publication().unwrap();
            }
            assert_eq!(canvas.metrics().committed_strokes, 1, "lifted {lifted}");
            assert_eq!(
                canvas.live_edit_status(),
                crate::LiveEditStatus::NoStroke,
                "lifted {lifted}: renderer-truncated stroke must not become editable"
            );
        }
    }

    #[test]
    fn live_edit_held_zero_preview_withdraws_on_escape() {
        let (mut producer, mut engine) = live_test_engine();
        let brush = engine.configured_brush().clone();
        draw_simple_stamp_stroke(&mut producer, &mut engine, 1, 64.0);
        render_live_frame(&mut engine, 10_000_000);
        engine.poll_stamp_publication().unwrap();
        assert!(matches!(engine.live_edit_status(), crate::LiveEditStatus::Ready { .. }));

        engine.backend_mut().held = true;
        let mut zero_brush = brush.clone();
        zero_brush.opacity = 0.0;
        assert_eq!(
            engine.preview_last_stroke(11, crate::LiveBrushEdit::replace(zero_brush)),
            crate::LiveEditSubmitResult::Accepted
        );
        render_live_frame(&mut engine, 20_000_000);
        assert!(engine.backend().submitted_live_frames.is_empty());

        engine.cancel_live_edit_preview(Some(11));
        let restores_before = engine.backend().restored_rasters.len();
        engine.backend_mut().held = false;
        render_live_frame(&mut engine, 30_000_000);
        assert!(
            engine.backend().submitted_live_frames.is_empty(),
            "cancelled held zero preview must not submit: {:?}",
            engine.backend().submitted_live_frames
        );
        assert_eq!(engine.backend().restored_rasters.len(), restores_before);
    }

    #[test]
    fn live_edit_admission_charges_one_dry_tile_per_page_and_reduced_bitmap_pad() {
        let (mut producer, mut engine) = engine("Admission dry pad", 512, 512);
        let brush = BrushSnapshot::default();
        engine.set_brush(brush.clone()).unwrap();
        engine.set_live_contact(Some(crate::LiveContactMetadata {
            preset_id: 1,
            contact_generation: 1,
            primary_color_linear: brush.color_rgba_linear,
        }));
        draw_simple_stamp_stroke(&mut producer, &mut engine, 1, 64.0);
        render_live_frame(&mut engine, 10_000_000);
        engine.poll_stamp_publication().unwrap();
        let editable = engine.live_edit.editable.as_ref().unwrap();
        let base_saved = engine
            .document()
            .saved_tiles_replacing(editable.target, &editable.before);
        let single_dab = Dab {
            center: Point { x: 64.0, y: 64.0 },
            radii: [8.0, 8.0],
            rotation: [1.0, 0.0],
            dilution: 0.0, motion: [0.0; 2],
            color_rgba_linear: [1.0, 0.0, 0.0, 1.0],
            flow: 1.0,
            hardness: 1.0,
            texture_sign: [1.0, 1.0],
            material: [0.0, 0.0, 1.0, 0.0],
            previous: [0.0; 4],
            contact: [0.0; 4],
            previous_contact: [0.0; 4],
        };
        let analytic_style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        assert_eq!(
            crate::live_edit::admit_live_replacement_with_capacity(
                engine.document(),
                editable,
                &analytic_style,
                &[single_dab],
                base_saved + 1,
            ),
            Ok(1),
            "one free dry tile must admit one dry Color page"
        );
        assert_eq!(
            crate::live_edit::admit_live_replacement_with_capacity(
                engine.document(),
                editable,
                &analytic_style,
                &[single_dab],
                base_saved,
            ),
            Err(crate::LiveEditNotice::OutOfMemory)
        );

        let mut bitmap_brush = brush;
        bitmap_brush.tip = layer_core::BrushTip::Mask(AssetId::from("tip:reduced"));
        let bitmap_style = DabStyle::for_brush(&bitmap_brush, StrokeTool::Brush);
        assert_eq!(layer_render::stamp_conservative_reduced_pad(&bitmap_style, false), 4);
        let pitch4_dab = Dab {
            center: Point { x: 128.0, y: 128.0 },
            radii: [112.0, 112.0],
            ..single_dab
        };
        assert_eq!(
            layer_render::stamp_touched_pages(&bitmap_style, &[pitch4_dab], [512, 512], 0).len(),
            1
        );
        assert_eq!(
            layer_render::stamp_touched_pages(&bitmap_style, &[pitch4_dab], [512, 512], 4).len(),
            4
        );
        assert_eq!(
            crate::live_edit::admit_live_replacement_with_capacity(
                engine.document(),
                editable,
                &bitmap_style,
                &[pitch4_dab],
                base_saved + 3,
            ),
            Err(crate::LiveEditNotice::OutOfMemory),
            "reduced bitmap pad expands slot [192,256) across all 4 pages"
        );
        assert_eq!(
            crate::live_edit::admit_live_replacement_with_capacity(
                engine.document(),
                editable,
                &bitmap_style,
                &[pitch4_dab],
                base_saved + 4,
            ),
            Ok(4)
        );
    }

    #[test]
    fn live_edit_enforces_dab_budget_inside_emission_without_second_pass_on_move() {
        let mut dense = BrushSnapshot {
            diameter: 4.0,
            spacing: 0.0625,
            ..Default::default()
        };
        dense.shape.count = 100;
        let mut generator = DabGenerator::new(layer_core::color::RgbSpace::Srgb);
        generator.reset_for_stroke(StrokeId(1), &dense);
        generator.set_dab_budget(Some(crate::LIVE_PREVIEW_MAX_DABS));
        let mut out = Vec::new();
        let p0 = layer_core::StrokePoint {
            position: Point { x: 10.0, y: 10.0 },
            pressure: 1.0,
            tilt: [0.0; 2],
            twist: 0.0,
            elapsed_micros: 0,
        };
        let p1 = layer_core::StrokePoint {
            position: Point { x: 610.0, y: 10.0 },
            pressure: 1.0,
            tilt: [0.0; 2],
            twist: 0.0,
            elapsed_micros: 16_000,
        };
        generator.append(p0, &dense, &mut out);
        generator.append_end(p1, &dense, &mut out);
        assert!(generator.budget_exceeded());
        assert_eq!(out.len(), crate::LIVE_PREVIEW_MAX_DABS);

        let (mut producer, mut engine) = live_test_engine();
        draw_simple_stamp_stroke(&mut producer, &mut engine, 1, 64.0);
        render_live_frame(&mut engine, 10_000_000);
        engine.poll_stamp_publication().unwrap();
        let mut fitting = engine.configured_brush().clone();
        fitting.diameter = 24.0;
        assert_eq!(
            engine.preview_last_stroke(1, crate::LiveBrushEdit::replace(fitting)),
            crate::LiveEditSubmitResult::Accepted
        );
        pump_live_edit_dabs(&mut engine);
        assert!(engine.live_edit.active_preview.as_ref().unwrap().prepared.is_some());
        render_live_frame(&mut engine, 20_000_000);
        assert!(engine.live_edit.active_preview.as_ref().unwrap().prepared.is_none());

        assert_eq!(
            engine.preview_last_stroke(1, crate::LiveBrushEdit::replace(dense)),
            crate::LiveEditSubmitResult::Accepted
        );
        pump_live_edit_dabs(&mut engine);
        assert!(matches!(
            engine.live_edit_status(),
            crate::LiveEditStatus::FallbackOnRelease { .. }
        ));
    }

    #[test]
    fn live_edit_second_frame_before_ack_keeps_preview_tag_and_late_cancel_restores() {
        let (mut producer, mut engine) = live_test_engine();
        let brush = engine.configured_brush().clone();
        draw_simple_stamp_stroke(&mut producer, &mut engine, 1, 64.0);
        render_live_frame(&mut engine, 10_000_000);
        engine.poll_stamp_publication().unwrap();

        let mut larger = brush.clone();
        larger.diameter = 42.0;
        engine.backend_mut().defer_live_outcomes = true;
        assert_eq!(
            engine.preview_last_stroke(21, crate::LiveBrushEdit::replace(larger)),
            crate::LiveEditSubmitResult::Accepted
        );
        render_live_frame(&mut engine, 20_000_000);
        assert!(!engine.live_edit.base_confirmed());

        engine.backend_mut().submitted_live_frames.clear();
        render_live_frame(&mut engine, 30_000_000);
        assert_eq!(
            engine.backend().submitted_live_frames.last().map(|f| f.mode),
            Some(layer_render::LiveEditFrameMode::Preview),
            "second frame before ack must preserve the live preview tag"
        );

        engine.cancel_live_edit_preview(Some(21));
        engine.backend_mut().submitted_live_frames.clear();
        render_live_frame(&mut engine, 40_000_000);
        assert_eq!(
            engine.backend().submitted_live_frames.last().map(|f| f.mode),
            Some(layer_render::LiveEditFrameMode::Restore),
            "cancelling an unacknowledged submitted preview must restore last good pixels"
        );
    }

    #[test]
    fn live_edit_lift_repeats_the_shown_preview_until_the_settled_stroke_replaces_it() {
        use layer_render::LiveEditFrameMode;
        for preset in [DefaultBrushPreset::Paintbrush, DefaultBrushPreset::GPen] {
            let (mut producer, mut engine) = live_test_engine();
            let brush = default_brush(preset);
            let larger = BrushSnapshot { diameter: brush.diameter + 12.0, ..brush.clone() };
            engine.set_brush(brush).unwrap();
            draw_simple_stamp_stroke(&mut producer, &mut engine, 1, 64.0);
            let mut now = 0;
            let mut frame = |engine: &mut CanvasEngine<RecordingRenderer>| {
                now += 10_000_000;
                engine.render_frame_at(now).unwrap();
                engine.poll_stamp_publication().unwrap();
                std::mem::take(&mut engine.backend_mut().submitted_live_frames)
            };
            while !matches!(engine.live_edit_status(), crate::LiveEditStatus::Ready { .. }) {
                frame(&mut engine);
            }

            engine.backend_mut().defer_live_outcomes = true;
            engine.preview_last_stroke(1, crate::LiveBrushEdit::replace(larger.clone()));
            pump_live_edit_dabs(&mut engine);
            let shown = frame(&mut engine)[0];
            assert_eq!(shown.mode, LiveEditFrameMode::Preview);

            engine.settle_last_stroke(crate::LiveBrushEdit::replace(larger.clone()));
            let job = engine.take_live_edit_dab_job().unwrap();
            engine.backend_mut().live_edit_outcomes.push_back(shown.outcome(layer_render::LiveEditOutcomeKind::Rendered));
            let same_preview = |frames: Vec<layer_render::LiveEditFrame>| {
                frames.into_iter().map(|f| (f.attempt, f.candidate, f.target, f.mode)).collect::<Vec<_>>()
            };
            let shown_key = (shown.attempt, shown.candidate, shown.target, shown.mode);
            assert_eq!(same_preview(frame(&mut engine)), [shown_key], "{preset:?}: a late reply keeps the preview");
            assert_eq!(same_preview(frame(&mut engine)), [shown_key], "{preset:?}: waiting keeps the preview");
            engine.preview_last_stroke(2, crate::LiveBrushEdit::replace(larger));
            assert_eq!(same_preview(frame(&mut engine)), [shown_key], "{preset:?}: the next drag keeps the preview");
            engine.cancel_live_edit_preview(Some(2));
            assert_eq!(same_preview(frame(&mut engine)), [shown_key], "{preset:?}: cancelling the next drag keeps the preview");
            let id = job.id;
            engine.complete_live_edit_dab_job(id, job.run());
            let settled = frame(&mut engine);
            assert_eq!(settled.iter().map(|f| f.mode).collect::<Vec<_>>(), [LiveEditFrameMode::Settle], "{preset:?}");
            assert_eq!(frame(&mut engine), [], "{preset:?}: the settled stroke needs no restore");
            assert!(!engine.live_edit_settle_pending());

            engine.preview_last_stroke(3, crate::LiveBrushEdit::Apply(Box::new(|accepted| Some(accepted.clone()))));
            pump_live_edit_dabs(&mut engine);
            assert_eq!(frame(&mut engine)[0].mode, LiveEditFrameMode::Preview);
            engine.settle_last_stroke(crate::LiveBrushEdit::Apply(Box::new(|_| None)));
            assert_eq!(frame(&mut engine)[0].mode, LiveEditFrameMode::Restore, "{preset:?}: a refused release restores the stroke");
        }
    }

    #[test]
    fn live_edit_preserves_too_long_status_for_over_cap_stroke() {
        let (mut producer, mut engine) = live_test_engine();
        let brush = BrushSnapshot::default();
        engine.set_brush(brush.clone()).unwrap();
        let count = crate::MAX_EDITABLE_POINTS + 1;
        let mut seq = 1u64;
        for i in 0..count {
            let phase = if i == 0 {
                PenPhase::Down
            } else if i + 1 == count {
                PenPhase::Up
            } else {
                PenPhase::Move
            };
            let mut e = event(seq, phase, 40.0 + (i % 64) as f32);
            e.surface_position.y = 64.0;
            e.timestamp_ns = seq * 100_000;
            producer.push(e).unwrap();
            seq += 1;
            if seq.is_multiple_of(200) || phase == PenPhase::Up {
                render_live_frame(&mut engine, e.timestamp_ns);
            }
        }
        let mut now_ns = seq * 100_000;
        for _ in 0..8 {
            now_ns += 25_000_000;
            render_live_frame(&mut engine, now_ns);
            if !engine.has_active_stroke() {
                break;
            }
        }
        engine.poll_stamp_publication().unwrap();
        assert_eq!(engine.live_edit_status(), crate::LiveEditStatus::TooLong);
        assert_eq!(
            engine.settle_last_stroke(crate::LiveBrushEdit::replace(brush)),
            crate::LiveEditSubmitResult::Declined(crate::LiveEditNotice::TooLong)
        );
    }

    #[test]
    fn live_edit_redraws_an_exact_mouse_line_as_a_fresh_exact_line() {
        let mut plain = default_brush(DefaultBrushPreset::GPen);
        plain.taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Auto, ..Default::default() };
        plain.stabilization.strength = 0.5;
        plain.stabilization.pressure_smoothing = 0.5;
        let mut speed_sized = plain.clone();
        speed_sized.mappings = plain.mappings.iter().cloned().chain([layer_core::BrushMapping {
            sensor: layer_core::BrushSensor::Speed,
            target: layer_core::BrushTarget::Diameter,
            combine: layer_core::BrushCombine::Multiply,
            input_min: 0.,
            input_max: 500.,
            output_scale: -0.4,
            output_bias: 1.,
            curve: layer_core::BrushCurve::LINEAR, rule: None,
        }]).collect();
        let draw = |brush: &BrushSnapshot, flags: SampleFlags| {
            let (mut producer, mut engine) = engine("Exact line", 512, 256);
            engine.set_brush(brush.clone()).unwrap();
            engine.set_live_contact(Some(crate::LiveContactMetadata {
                preset_id: 1,
                contact_generation: 1,
                primary_color_linear: brush.color_rgba_linear,
            }));
            for i in 0..=40u64 {
                let phase = match i {
                    0 => PenPhase::Down,
                    40 => PenPhase::Up,
                    _ => PenPhase::Move,
                };
                let mut e = PenEvent { tool: ToolKind::Mouse, pressure: 1., flags, ..event(i + 1, phase, 40. + 10. * i as f32) };
                e.surface_position.y = 128.;
                e.timestamp_ns = 1_000_000_000 + i * 20_000_000;
                producer.push(e).unwrap();
                engine.capture_queued_contact(e);
            }
            for step in 0..16u64 {
                render_live_frame(&mut engine, 1_800_000_000 + step * 25_000_000);
                engine.poll_stamp_publication().unwrap();
            }
            assert!(matches!(engine.live_edit_status(), crate::LiveEditStatus::Ready { .. }));
            engine
        };
        for configured in [&plain, &speed_sized] {
            let mut resized = configured.clone();
            resized.diameter *= 1.5;
            for flags in [SampleFlags::PRIMARY, SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::EXACT.0)] {
                for edited in [configured, &resized] {
                    let label = format!(
                        "{} mappings, exact {} at {} px",
                        configured.mappings.len(),
                        flags.contains(SampleFlags::EXACT),
                        edited.diameter
                    );
                    let mut engine = draw(configured, flags);
                    assert_eq!(
                        engine.settle_last_stroke(crate::LiveBrushEdit::replace(edited.clone())),
                        crate::LiveEditSubmitResult::Accepted
                    );
                    engine.render_frame_at(2_400_000_000).unwrap();
                    let job = engine.take_live_edit_dab_job().expect("the settle redraws the stroke");
                    let settled = job.run().0.unwrap().0;
                    let fresh = draw(edited, flags);
                    let mut expected = Vec::new();
                    DabGenerator::generate(
                        &fresh.live_edit.editable.as_ref().unwrap().stroke,
                        fresh.document().composition().color.space,
                        &mut expected,
                    );
                    assert_eq!(settled.len(), expected.len(), "{label}");
                    assert!(settled == expected, "{label}: the redrawn line differs from a fresh line");
                }
            }
        }
    }

    #[test]
    fn live_edit_queued_stroke_retires_previous_and_binds_post_up_releases_to_new_stroke() {
        let (mut producer, mut engine) = live_test_engine();
        let brush = BrushSnapshot { diameter: 12.0, ..Default::default() };
        engine.set_brush(brush.clone()).unwrap();

        draw_simple_stamp_stroke(&mut producer, &mut engine, 1, 64.0);
        render_live_frame(&mut engine, 10_000_000);
        engine.poll_stamp_publication().unwrap();
        assert!(matches!(engine.live_edit_status(), crate::LiveEditStatus::Ready { .. }));
        let stroke1_rev = engine
            .document()
            .target_raster(engine.document().working.target.unwrap())
            .unwrap()
            .identity();
        let stroke1_id = engine.live_edit.editable.as_ref().unwrap().seed_stroke_id;

        draw_simple_stamp_stroke(&mut producer, &mut engine, 10, 128.0);
        assert_eq!(engine.live_edit_status(), crate::LiveEditStatus::PendingPublication);
        assert!(engine.live_edit.editable.is_none());

        let mut larger = brush.clone();
        larger.diameter = 36.0;
        assert_eq!(
            engine.settle_last_stroke(crate::LiveBrushEdit::replace(larger.clone())),
            crate::LiveEditSubmitResult::Accepted
        );
        for step in 0..6u64 {
            render_live_frame(&mut engine, 20_000_000 + step * 16_000_000);
            engine.poll_stamp_publication().unwrap();
        }
        assert!(!engine.live_edit_settle_pending());
        assert_eq!(engine.undo_len(), 2);
        let editable = engine.live_edit.editable.as_ref().expect("stroke 2 editable");
        assert_ne!(editable.seed_stroke_id, stroke1_id);
        assert_eq!(editable.before.identity(), stroke1_rev);
        assert_eq!(editable.accepted_brush().diameter, 36.0);

        let ev = |seq: u64, phase: PenPhase, x: f32, ts: u64| {
            let mut e = event(seq, phase, x);
            e.surface_position.y = 180.0;
            e.timestamp_ns = ts;
            e
        };
        for e in [
            ev(30, PenPhase::Down, 40.0, 200_000_000),
            ev(31, PenPhase::Move, 80.0, 204_000_000),
            ev(32, PenPhase::Move, 120.0, 208_000_000),
        ] {
            producer.push(e).unwrap();
            engine.capture_queued_contact(e);
        }
        engine.backend_mut().capture_blocked = true;
        render_live_frame(&mut engine, 208_000_000);
        let up3 = ev(33, PenPhase::Up, 120.0, 212_000_000);
        producer.push(up3).unwrap();
        engine.capture_queued_contact(up3);
        render_live_frame(&mut engine, 212_000_000);
        assert!(engine.has_active_stroke(), "stroke 3 still active before commit_active");
        let mut biggest = brush.clone();
        biggest.diameter = 48.0;
        assert_eq!(
            engine.settle_last_stroke(crate::LiveBrushEdit::replace(biggest)),
            crate::LiveEditSubmitResult::Accepted
        );
        engine.backend_mut().capture_blocked = false;
        for step in 1..8u64 {
            render_live_frame(&mut engine, 212_000_000 + step * 25_000_000);
            engine.poll_stamp_publication().unwrap();
        }
        assert!(!engine.live_edit_settle_pending());
        assert_eq!(engine.undo_len(), 3);
        assert_eq!(
            engine.live_edit_accepted_brush().map(|b| b.diameter),
            Some(48.0),
            "edit after Down+Up before commit_active must amend stroke 3"
        );

        engine.set_brush(brush).unwrap();
        draw_simple_stamp_stroke(&mut producer, &mut engine, 50, 200.0);
        engine.invalidate_live_edit_generation(2);
        for step in 0..6u64 {
            render_live_frame(&mut engine, 600_000_000 + step * 16_000_000);
            engine.poll_stamp_publication().unwrap();
        }
        assert_eq!(engine.undo_len(), 4);
        assert_eq!(engine.live_edit_status(), crate::LiveEditStatus::NoStroke);
    }

    #[test]
    fn live_edit_forced_invalidation_withdraws_held_settle_and_restores_submitted_settle() {
        let (mut producer, mut engine) = live_test_engine();
        let brush = BrushSnapshot::default();
        engine.set_brush(brush.clone()).unwrap();
        draw_simple_stamp_stroke(&mut producer, &mut engine, 1, 64.0);
        render_live_frame(&mut engine, 10_000_000);
        engine.poll_stamp_publication().unwrap();
        let last_good = engine
            .document()
            .target_raster(engine.document().working.target.unwrap())
            .unwrap()
            .identity();

        let mut bigger = brush.clone();
        bigger.diameter = 42.0;
        assert_eq!(
            engine.settle_last_stroke(crate::LiveBrushEdit::replace(bigger.clone())),
            crate::LiveEditSubmitResult::Accepted
        );
        engine.backend_mut().held = true;
        render_live_frame(&mut engine, 20_000_000);
        let held_pub = engine.live_edit.active_settle.as_ref().unwrap().publication.clone();
        assert!(engine.pending_frame.is_some());
        assert!(!engine.batches.is_empty());

        engine.invalidate_live_edit();
        assert!(held_pub.failed());
        assert!(engine.pending_frame.is_none());
        assert!(engine.batches.is_empty());
        assert!(engine.restore_rasters.is_empty());
        assert!(engine.live_edit.frame_tag.is_none());
        assert!(engine.take_live_edit_notices().contains(&crate::LiveEditNotice::CouldNotRedraw));

        engine.backend_mut().held = false;
        engine.backend_mut().persistent.clear();
        engine.backend_mut().submitted_live_frames.clear();
        render_live_frame(&mut engine, 30_000_000);
        assert!(
            engine.backend().persistent.is_empty(),
            "withdrawn held settle must not draw on the next submission"
        );
        assert_eq!(
            engine
                .document()
                .target_raster(engine.document().working.target.unwrap())
                .unwrap()
                .identity(),
            last_good
        );

        draw_simple_stamp_stroke(&mut producer, &mut engine, 20, 128.0);
        render_live_frame(&mut engine, 40_000_000);
        engine.poll_stamp_publication().unwrap();
        let last_good_2 = engine
            .document()
            .target_raster(engine.document().working.target.unwrap())
            .unwrap()
            .identity();
        engine.backend_mut().hold_captures = true;
        assert_eq!(
            engine.settle_last_stroke(crate::LiveBrushEdit::replace(bigger)),
            crate::LiveEditSubmitResult::Accepted
        );
        render_live_frame(&mut engine, 50_000_000);
        let submitted_pub = engine.live_edit.active_settle.as_ref().unwrap().publication.clone();
        assert_eq!(engine.live_edit.active_settle.as_ref().unwrap().stage, crate::live_edit::AttemptStage::FinalSubmitted);

        engine.invalidate_live_edit();
        assert!(submitted_pub.failed());
        assert!(engine.take_live_edit_notices().contains(&crate::LiveEditNotice::CouldNotRedraw));
        engine.backend_mut().hold_captures = false;
        engine.backend_mut().submitted_live_frames.clear();
        engine.backend_mut().restored_rasters.clear();
        render_live_frame(&mut engine, 60_000_000);
        assert_eq!(
            engine.backend().submitted_live_frames.last().map(|f| f.mode),
            Some(layer_render::LiveEditFrameMode::Restore),
            "forced invalidation of a submitted settle must restore last good pixels"
        );
        assert!(
            engine
                .backend()
                .restored_rasters
                .iter()
                .any(|(_, rev)| *rev == last_good_2)
        );
    }

    #[test]
    fn live_edit_ordinary_painting_polls_zero_outcomes() {
        let (mut producer, mut engine) = live_test_engine();
        draw_simple_stamp_stroke(&mut producer, &mut engine, 1, 64.0);
        render_live_frame(&mut engine, 10_000_000);
        render_live_frame(&mut engine, 20_000_000);
        engine.poll_stamp_publication().unwrap();
        assert_eq!(
            engine.backend().live_edit_outcome_polls,
            0,
            "ordinary painting without live editing must not poll live edit outcomes"
        );
        assert!(matches!(engine.live_edit_status(), crate::LiveEditStatus::Ready { .. }));
    }

    #[test]
    fn live_edit_refused_settle_submission_retires_and_clears_attempt() {
        let (mut producer, mut engine) = live_test_engine();
        let brush = BrushSnapshot::default();
        engine.set_brush(brush.clone()).unwrap();
        draw_simple_stamp_stroke(&mut producer, &mut engine, 1, 64.0);
        render_live_frame(&mut engine, 10_000_000);
        engine.poll_stamp_publication().unwrap();

        let mut bigger = brush;
        bigger.diameter = 42.0;
        assert_eq!(
            engine.settle_last_stroke(crate::LiveBrushEdit::replace(bigger)),
            crate::LiveEditSubmitResult::Accepted
        );
        engine.backend_mut().refuse_memory = true;
        render_live_frame(&mut engine, 20_000_000);
        engine.backend_mut().refuse_memory = false;

        assert!(
            !engine.live_edit_settle_pending(),
            "refused settle submission must retire immediately instead of sticking forever"
        );
        assert!(engine.restore_rasters.is_empty());
        assert!(engine.live_edit.frame_tag.is_none());
        assert!(engine.take_live_edit_notices().contains(&crate::LiveEditNotice::CouldNotRedraw));
    }

    #[test]
    fn live_edit_pan_cancel_off_stops_polling_outcomes() {
        let (mut producer, mut engine) = live_test_engine();
        let brush = BrushSnapshot::default();
        engine.set_brush(brush.clone()).unwrap();
        draw_simple_stamp_stroke(&mut producer, &mut engine, 1, 64.0);
        render_live_frame(&mut engine, 10_000_000);
        engine.poll_stamp_publication().unwrap();

        let mut bigger = brush.clone();
        bigger.diameter = 40.0;
        assert_eq!(
            engine.preview_last_stroke(7, crate::LiveBrushEdit::replace(bigger)),
            crate::LiveEditSubmitResult::Accepted
        );
        render_live_frame(&mut engine, 20_000_000);
        render_live_frame(&mut engine, 36_000_000);
        engine.cancel_live_edit_preview(Some(7));
        render_live_frame(&mut engine, 52_000_000);

        let polls_after_cancel = engine.backend().live_edit_outcome_polls;
        render_live_frame(&mut engine, 68_000_000);
        render_live_frame(&mut engine, 84_000_000);
        assert_eq!(
            engine.backend().live_edit_outcome_polls,
            polls_after_cancel,
            "ordinary frames after preview + pan + cancel must not keep polling live edit outcomes"
        );
    }

    #[test]
    fn live_edit_noop_liquify_tap_does_not_disable_next_stroke() {
        let (mut producer, mut engine) = live_test_engine();
        let mut liquify = BrushSnapshot {
            execution: BrushExecution::Liquify,
            ..Default::default()
        };
        liquify.deform.mode = layer_core::LiquifyMode::Push;
        engine.set_brush(liquify).unwrap();
        engine.set_live_contact(Some(crate::LiveContactMetadata {
            preset_id: 99,
            contact_generation: 1,
            primary_color_linear: [0.0, 0.0, 0.0, 1.0],
        }));
        let down = event(1, PenPhase::Down, 64.0);
        let up = event(2, PenPhase::Up, 64.0);
        for ev in [down, up] {
            producer.push(ev).unwrap();
            engine.capture_queued_contact(ev);
        }
        render_live_frame(&mut engine, 10_000_000);

        let dry = BrushSnapshot::default();
        engine.set_brush(dry).unwrap();
        engine.set_live_contact(Some(crate::LiveContactMetadata {
            preset_id: 42,
            contact_generation: 2,
            primary_color_linear: [0.0, 0.0, 0.0, 1.0],
        }));
        draw_simple_stamp_stroke(&mut producer, &mut engine, 10, 64.0);
        render_live_frame(&mut engine, 20_000_000);
        engine.poll_stamp_publication().unwrap();

        assert!(
            matches!(engine.live_edit_status(), crate::LiveEditStatus::Ready { .. }),
            "a no-op Liquify tap must not leave a stale provisional contact blocking later strokes"
        );
        assert_eq!(engine.live_edit_preset_id(), Some(42));
    }

    #[test]
    fn live_edit_superseded_preview_reply_does_not_erase_newer_preview() {
        let (mut producer, mut engine) = live_test_engine();
        let brush = BrushSnapshot::default();
        engine.set_brush(brush.clone()).unwrap();
        draw_simple_stamp_stroke(&mut producer, &mut engine, 1, 64.0);
        render_live_frame(&mut engine, 10_000_000);
        engine.poll_stamp_publication().unwrap();

        engine.backend_mut().defer_live_outcomes = true;
        let mut a = brush.clone();
        a.diameter = 40.0;
        assert_eq!(
            engine.preview_last_stroke(1, crate::LiveBrushEdit::replace(a)),
            crate::LiveEditSubmitResult::Accepted
        );
        render_live_frame(&mut engine, 20_000_000);
        let frame_a = *engine.backend().submitted_live_frames.last().unwrap();

        let mut b = brush;
        b.diameter = 56.0;
        assert_eq!(
            engine.preview_last_stroke(1, crate::LiveBrushEdit::replace(b)),
            crate::LiveEditSubmitResult::Accepted
        );
        render_live_frame(&mut engine, 36_000_000);
        let frame_b = *engine.backend().submitted_live_frames.last().unwrap();

        engine.backend_mut().submitted_live_frames.clear();
        engine.backend_mut().live_edit_outcomes.push_back(frame_a.outcome(layer_render::LiveEditOutcomeKind::Rendered));
        engine.backend_mut().live_edit_outcomes.push_back(frame_b.outcome(layer_render::LiveEditOutcomeKind::Rendered));
        render_live_frame(&mut engine, 52_000_000);

        assert!(
            !engine
                .backend()
                .submitted_live_frames
                .iter()
                .any(|f| f.mode == layer_render::LiveEditFrameMode::Restore),
            "superseded Rendered(A) followed by Rendered(B) must not schedule a restore over B"
        );
        assert!(engine.live_edit.base_confirmed());
    }

    #[test]
    fn live_edit_dormant_second_tip_qualifies_provisionally_before_first_frame() {
        let (mut producer, mut engine) = live_test_engine();
        let brush = BrushSnapshot {
            second_brush: Some(layer_core::BrushSecond {
                join: layer_core::SecondBrushJoin::Off,
                ..Default::default()
            }),
            ..Default::default()
        };
        engine.set_brush(brush).unwrap();
        engine.set_live_contact(Some(crate::LiveContactMetadata {
            preset_id: 42,
            contact_generation: 1,
            primary_color_linear: [0.0, 0.0, 0.0, 1.0],
        }));
        draw_simple_stamp_stroke(&mut producer, &mut engine, 1, 64.0);

        assert_eq!(engine.live_edit_status(), crate::LiveEditStatus::PendingPublication);
        assert_eq!(engine.live_edit_preset_id(), Some(42));
    }

    #[test]
    fn live_edit_preview_started_after_queued_up_survives_consuming_down() {
        let (mut producer, mut engine) = live_test_engine();
        let brush = BrushSnapshot::default();
        engine.set_brush(brush.clone()).unwrap();
        engine.set_live_contact(Some(crate::LiveContactMetadata {
            preset_id: 42,
            contact_generation: 1,
            primary_color_linear: [0.0, 0.0, 0.0, 1.0],
        }));
        draw_simple_stamp_stroke(&mut producer, &mut engine, 1, 64.0);

        let mut bigger = brush;
        bigger.diameter = 48.0;
        assert_eq!(
            engine.preview_last_stroke(11, crate::LiveBrushEdit::replace(bigger)),
            crate::LiveEditSubmitResult::Accepted
        );
        render_live_frame(&mut engine, 10_000_000);
        engine.poll_stamp_publication().unwrap();
        render_live_frame(&mut engine, 26_000_000);

        assert!(
            engine.live_edit.active_preview.is_some(),
            "preview saved for a queued contact must survive consuming that contact's Down"
        );
        assert!(engine.backend().live_preview_submits >= 1);
    }

    #[test]
    fn live_edit_deferred_preview_reuses_prepared_dabs_without_regenerating() {
        let (mut producer, mut engine) = live_test_engine();
        let brush = BrushSnapshot::default();
        engine.set_brush(brush.clone()).unwrap();
        draw_simple_stamp_stroke(&mut producer, &mut engine, 1, 64.0);
        render_live_frame(&mut engine, 10_000_000);
        engine.poll_stamp_publication().unwrap();

        engine.backend_mut().defer_live_outcomes = true;
        let mut bigger = brush;
        bigger.diameter = 44.0;
        assert_eq!(
            engine.preview_last_stroke(12, crate::LiveBrushEdit::replace(bigger)),
            crate::LiveEditSubmitResult::Accepted
        );
        render_live_frame(&mut engine, 20_000_000);
        let frame = *engine.backend().submitted_live_frames.last().unwrap();
        assert!(
            engine
                .live_edit
                .active_preview
                .as_ref()
                .is_some_and(|p| p.prepared.is_some()),
            "prepared preview dabs must stay cached until Rendered/IntentionalEmpty/Refused"
        );
        engine.backend_mut().live_edit_outcomes.push_back(frame.outcome(layer_render::LiveEditOutcomeKind::Deferred));
        render_live_frame(&mut engine, 36_000_000);
        assert_eq!(engine.backend().live_preview_submits, 2);
        assert!(
            engine
                .live_edit
                .active_preview
                .as_ref()
                .is_some_and(|p| p.prepared.is_some()),
            "Deferred retry must keep and reuse prepared preview dabs"
        );
        engine.backend_mut().live_edit_outcomes.push_back(frame.outcome(layer_render::LiveEditOutcomeKind::Rendered));
        render_live_frame(&mut engine, 44_000_000);
        assert!(
            engine.live_edit.active_preview.as_ref().is_some_and(|p| p.prepared.is_some()),
            "the deferred submission's late reply does not complete its retry"
        );
        let retry = *engine.backend().submitted_live_frames.last().unwrap();
        engine.backend_mut().live_edit_outcomes.push_back(retry.outcome(layer_render::LiveEditOutcomeKind::Rendered));
        render_live_frame(&mut engine, 52_000_000);
        assert!(
            engine
                .live_edit
                .active_preview
                .as_ref()
                .is_some_and(|p| p.prepared.is_none()),
            "Rendered outcome must drop cached prepared preview dabs"
        );
    }

    #[test]
    fn live_edit_ordinary_non_stamp_and_unamended_stamp_avoid_extra_shared_alloc_and_brush_clone() {
        let (mut producer, mut engine) = live_test_engine();
        let smudge = layer_core::default_brush(layer_core::DefaultBrushPreset::Smudge);
        engine.set_brush(smudge).unwrap();
        engine.backend_mut().hold_captures = true;
        draw_simple_stamp_stroke(&mut producer, &mut engine, 1, 64.0);
        render_live_frame(&mut engine, 10_000_000);
        assert!(
            matches!(engine.completed_stroke, Some(CompletedStroke::Owned(_))),
            "non-stamp stroke must not allocate a shared Arc<Stroke>"
        );
        engine.backend_mut().hold_captures = false;
        render_live_frame(&mut engine, 20_000_000);

        let paintbrush = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
        engine.set_brush(paintbrush.clone()).unwrap();
        engine.backend_mut().hold_captures = true;
        draw_simple_stamp_stroke(&mut producer, &mut engine, 10, 96.0);
        render_live_frame(&mut engine, 30_000_000);
        assert!(matches!(engine.completed_stroke, Some(CompletedStroke::Shared(_))));
        engine.backend_mut().hold_captures = false;
        render_live_frame(&mut engine, 40_000_000);
        engine.poll_stamp_publication().unwrap();
        let editable = engine.live_edit.editable.as_ref().expect("stamp editable");
        assert!(
            editable.accepted_brush.is_none(),
            "unamended editable stroke must borrow original brush without cloning"
        );
        assert_eq!(editable.accepted_brush().diameter, paintbrush.diameter);

        let mut larger = paintbrush;
        larger.diameter = 42.0;
        assert_eq!(
            engine.settle_last_stroke(crate::LiveBrushEdit::replace(larger)),
            crate::LiveEditSubmitResult::Accepted
        );
        render_live_frame(&mut engine, 50_000_000);
        render_live_frame(&mut engine, 60_000_000);
        let editable = engine.live_edit.editable.as_ref().expect("amended stamp editable");
        assert!(editable.accepted_brush.is_some());
        assert_eq!(editable.accepted_brush().diameter, 42.0);
    }

    #[test]
    fn live_edit_dab_job_preview_settle_supersession_and_gpu_only_preview() {
        let (mut producer, mut engine) = live_test_engine();
        let base = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
        engine.set_brush(base.clone()).unwrap();
        draw_simple_stamp_stroke(&mut producer, &mut engine, 1, 80.0);
        engine.render_frame_at(10_000_000).unwrap();
        engine.poll_stamp_publication().unwrap();
        assert!(engine.live_edit.editable.is_some());

        let mut first = base.clone();
        first.diameter = 32.0;
        assert_eq!(
            engine.preview_last_stroke(1, crate::LiveBrushEdit::replace(first)),
            crate::LiveEditSubmitResult::Accepted
        );
        let stale_job = engine.take_live_edit_dab_job().expect("first preview dab job");
        assert!(!stale_job.is_settle);

        let mut second = base.clone();
        second.diameter = 68.0;
        assert_eq!(
            engine.preview_last_stroke(1, crate::LiveBrushEdit::replace(second.clone())),
            crate::LiveEditSubmitResult::Accepted
        );
        let active_job = engine.take_live_edit_dab_job().expect("second preview dab job");
        assert_ne!(active_job.id, stale_job.id);

        let stale_reply = crate::live_edit::live_edit_dabs_worker_job(stale_job.encode_request().unwrap());
        assert!(!engine.complete_live_edit_dab_job(
            stale_job.id,
            crate::LiveEditDabJob::decode_reply(stale_reply)
        ));
        assert_eq!(engine.backend().live_preview_submits, 0);

        let active_reply = crate::live_edit::live_edit_dabs_worker_job(active_job.encode_request().unwrap());
        assert!(engine.complete_live_edit_dab_job(
            active_job.id,
            crate::LiveEditDabJob::decode_reply(active_reply)
        ));
        engine.backend_mut().hold_captures = true;
        engine.render_frame_at(20_000_000).unwrap();
        assert_eq!(engine.backend().live_preview_submits, 1);
        assert!(
            engine
                .backend()
                .submitted_live_frames
                .iter()
                .all(|f| f.mode == layer_render::LiveEditFrameMode::Preview),
            "GPU-only preview must not submit a Settle or capture tiles"
        );
        assert!(!engine.live_edit_settle_pending());
        engine.backend_mut().hold_captures = false;

        let mut huge = base.clone();
        huge.diameter = 1.0;
        huge.spacing = 0.001;
        huge.shape.count = 16;
        assert_eq!(
            engine.preview_last_stroke(1, crate::LiveBrushEdit::replace(huge)),
            crate::LiveEditSubmitResult::Accepted
        );
        let over_job = engine.take_live_edit_dab_job().expect("bounded preview dab job");
        let over_reply = crate::live_edit::live_edit_dabs_worker_job(over_job.encode_request().unwrap());
        assert!(engine.complete_live_edit_dab_job(
            over_job.id,
            crate::LiveEditDabJob::decode_reply(over_reply)
        ));
        assert!(matches!(
            engine.live_edit_status(),
            crate::LiveEditStatus::FallbackOnRelease { .. }
        ));

        assert_eq!(
            engine.settle_last_stroke(crate::LiveBrushEdit::replace(second)),
            crate::LiveEditSubmitResult::Accepted
        );
        let settle_job = match engine.take_live_edit_dab_job() {
            Some(job) => job,
            None => {
                engine.render_frame_at(30_000_000).unwrap();
                engine.take_live_edit_dab_job().expect("settle dab job")
            }
        };
        assert!(settle_job.is_settle);
        assert!(engine.live_edit_settle_pending());
        let settle_reply = crate::live_edit::live_edit_dabs_worker_job(settle_job.encode_request().unwrap());
        assert!(engine.complete_live_edit_dab_job(
            settle_job.id,
            crate::LiveEditDabJob::decode_reply(settle_reply)
        ));
        engine.render_frame_at(40_000_000).unwrap();
        engine.render_frame_at(50_000_000).unwrap();
        assert!(!engine.live_edit_settle_pending());
        assert!(
            engine
                .backend()
                .submitted_live_frames
                .iter()
                .any(|f| f.mode == layer_render::LiveEditFrameMode::Settle)
        );
        assert_eq!(engine.live_edit_accepted_brush().unwrap().diameter, 68.0);
    }

    #[test]
    fn live_edit_contact_dry_media_promotes_and_admits_swept_capsule_pages() {
        let (mut producer, mut engine) = live_test_engine();
        let pencil = layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
        engine.set_brush(pencil.clone()).unwrap();
        engine.backend_mut().hold_captures = true;

        draw_simple_stamp_stroke(&mut producer, &mut engine, 1, 64.0);
        render_live_frame(&mut engine, 10_000_000);
        assert_eq!(engine.live_edit_status(), crate::LiveEditStatus::PendingPublication);

        let mut wider = pencil.clone();
        wider.diameter = 28.0;
        assert_eq!(
            engine.preview_last_stroke(1, crate::LiveBrushEdit::replace(wider)),
            crate::LiveEditSubmitResult::Accepted
        );

        engine.backend_mut().hold_captures = false;
        let target = engine.document().working.target.unwrap();
        let pending_pub = engine.document().target_raster(target).unwrap().clone();
        pending_pub
            .publish(Ok(layer_core::raster::RasterData::default()))
            .unwrap();
        engine.poll_stamp_publication().unwrap();
        assert!(matches!(engine.live_edit_status(), crate::LiveEditStatus::Ready { .. }));

        render_live_frame(&mut engine, 20_000_000);
        assert_eq!(engine.backend().live_preview_submits, 1);
        assert!(
            engine
                .live_edit
                .active_preview
                .as_ref()
                .is_some_and(|p| p.prepared.is_some()),
            "non-stamp contact preview must keep prepared dabs for subsequent repaint frames"
        );
        render_live_frame(&mut engine, 36_000_000);
        assert_eq!(engine.backend().live_preview_submits, 2);
        engine.cancel_live_edit_preview(Some(1));
        render_live_frame(&mut engine, 52_000_000);
        assert!(engine.live_edit.active_preview.is_none() && engine.live_edit.split.is_none());

        let editable = engine.live_edit.editable.as_ref().unwrap();
        let base_saved = engine
            .document()
            .saved_tiles_replacing(editable.target, &editable.before);
        let style = DabStyle::for_brush(&pencil, StrokeTool::Brush);
        let swept = Dab {
            center: Point { x: 270.0, y: 64.0 },
            radii: [4.0, 4.0],
            rotation: [1.0, 0.0],
            dilution: 0.0, motion: [40.0, 0.0],
            color_rgba_linear: [1.0, 0.0, 0.0, 1.0],
            flow: 1.0,
            hardness: 1.0,
            texture_sign: [1.0, 1.0],
            material: [0.0, 0.0, 1.0, 0.0],
            previous: [4.0, 4.0, 1.0, 0.0],
            contact: [1.0, 0.0, 0.0, 0.0],
            previous_contact: [0.0; 4],
        };
        assert_eq!(
            crate::live_edit::admit_live_replacement_with_capacity(
                engine.document(),
                editable,
                &style,
                &[swept],
                base_saved + 1,
            ),
            Err(crate::LiveEditNotice::OutOfMemory),
            "swept capsule spanning x=230..270 must charge both page [0,0] and page [1,0]"
        );
        assert_eq!(
            crate::live_edit::admit_live_replacement_with_capacity(
                engine.document(),
                editable,
                &style,
                &[swept],
                base_saved + 2,
            ),
            Ok(2)
        );
    }

    #[test]
    fn live_edit_timed_emission_hold_observer_survives_rate_increase_taper_change_and_post_hold_motion() {
        let (mut producer, mut engine) = live_test_engine();
        engine
            .set_instant_feedback(InstantFeedbackConfig {
                enabled: false,
                use_platform_prediction: false,
                ..Default::default()
            })
            .unwrap();

        let mut airbrush = layer_core::default_brush(layer_core::DefaultBrushPreset::Airbrush);
        airbrush.color_rgba_linear = engine.configured_brush().color_rgba_linear;
        airbrush.path.continuous_rate_hz = 0.0;
        airbrush.taper.mode = layer_core::TaperMode::Off;
        airbrush.stabilization.strength = 0.0;
        engine.set_brush(airbrush.clone()).unwrap();

        engine.backend_mut().persistent.clear();
        let mut down = event(1, PenPhase::Down, 80.0);
        down.surface_position.y = 80.0;
        down.timestamp_ns = 100_000_000;
        down.pressure = 0.8;
        producer.push(down).unwrap();
        engine.capture_queued_contact(down);
        render_live_frame(&mut engine, 100_000_000);
        for step in 1..=6u64 {
            render_live_frame(&mut engine, 100_000_000 + step * 50_000_000);
        }
        let mut up = event(2, PenPhase::Up, 220.0);
        up.surface_position.y = 80.0;
        up.timestamp_ns = 450_000_000;
        up.pressure = 0.0;
        producer.push(up).unwrap();
        engine.capture_queued_contact(up);
        for step in 0..4u64 {
            render_live_frame(&mut engine, 450_000_000 + step * 16_000_000);
            engine.poll_stamp_publication().unwrap();
        }
        let orig_dabs = engine.backend().persistent.len();
        let editable = engine.live_edit.editable.as_ref().expect("airbrush editable");
        assert!(editable.stroke.rests.is_empty());
        assert!(!editable.live_holds.is_empty());
        let captured_holds = editable.live_holds.to_vec();

        let mut faster = airbrush.clone();
        faster.path.continuous_rate_hz = 60.0;
        let (mut ref_producer, mut ref_engine) = live_test_engine();
        ref_engine
            .set_instant_feedback(InstantFeedbackConfig {
                enabled: false,
                use_platform_prediction: false,
                ..Default::default()
            })
            .unwrap();
        ref_engine.set_brush(faster.clone()).unwrap();
        ref_engine.backend_mut().persistent.clear();
        ref_producer.push(down).unwrap();
        ref_engine.capture_queued_contact(down);
        render_live_frame(&mut ref_engine, 100_000_000);
        for step in 1..=6u64 {
            render_live_frame(&mut ref_engine, 100_000_000 + step * 50_000_000);
        }
        ref_producer.push(up).unwrap();
        ref_engine.capture_queued_contact(up);
        for step in 0..4u64 {
            render_live_frame(&mut ref_engine, 450_000_000 + step * 16_000_000);
            ref_engine.poll_stamp_publication().unwrap();
        }
        let ref_faster_dabs = ref_engine.backend().persistent.clone();

        engine.backend_mut().persistent.clear();
        assert_eq!(
            engine.settle_last_stroke(crate::LiveBrushEdit::replace(faster)),
            crate::LiveEditSubmitResult::Accepted
        );
        for step in 0..4u64 {
            render_live_frame(&mut engine, 500_000_000 + step * 16_000_000);
            engine.poll_stamp_publication().unwrap();
        }
        let faster_dabs = engine.backend().persistent.len();
        assert!(
            faster_dabs > orig_dabs + 5,
            "increasing rate 0->60 Hz must emit timed dabs for the hold ({faster_dabs} vs {orig_dabs})"
        );
        assert_eq!(
            engine.backend().persistent,
            ref_faster_dabs,
            "replayed 0->60 Hz hold+motion dabs must be bit-identical to a fresh 60 Hz timed stroke"
        );
        assert_eq!(
            engine.live_edit.editable.as_ref().unwrap().live_holds.as_ref(),
            captured_holds.as_slice(),
            "original timing records must never change across edits"
        );

        engine.backend_mut().persistent.clear();
        assert_eq!(
            engine.settle_last_stroke(crate::LiveBrushEdit::replace(airbrush.clone())),
            crate::LiveEditSubmitResult::Accepted
        );
        for step in 0..4u64 {
            render_live_frame(&mut engine, 600_000_000 + step * 16_000_000);
            engine.poll_stamp_publication().unwrap();
        }
        assert_eq!(engine.backend().persistent.len(), orig_dabs);

        let mut tapered = airbrush.clone();
        tapered.path.continuous_rate_hz = 60.0;
        tapered.taper.mode = layer_core::TaperMode::Fixed;
        tapered.taper.fixed_widths = [0.0, 40.0];
        let (mut tapered_producer, mut tapered_engine) = live_test_engine();
        tapered_engine
            .set_instant_feedback(InstantFeedbackConfig {
                enabled: false,
                use_platform_prediction: false,
                ..Default::default()
            })
            .unwrap();
        tapered_engine.set_brush(tapered.clone()).unwrap();
        tapered_engine.backend_mut().persistent.clear();
        tapered_producer.push(down).unwrap();
        tapered_engine.capture_queued_contact(down);
        render_live_frame(&mut tapered_engine, 100_000_000);
        for step in 1..=6u64 {
            render_live_frame(&mut tapered_engine, 100_000_000 + step * 50_000_000);
        }
        tapered_producer.push(up).unwrap();
        tapered_engine.capture_queued_contact(up);
        for step in 0..6u64 {
            render_live_frame(&mut tapered_engine, 450_000_000 + step * 16_000_000);
            tapered_engine.poll_stamp_publication().unwrap();
        }
        let tapered_dabs = tapered_engine.backend().persistent.len();
        assert!(tapered_engine.live_edit.editable.as_ref().unwrap().stroke.rests.is_empty());
        assert!(!tapered_engine.live_edit.editable.as_ref().unwrap().live_holds.is_empty());

        let mut untapered = tapered;
        untapered.taper.mode = layer_core::TaperMode::Off;
        tapered_engine.backend_mut().persistent.clear();
        assert_eq!(
            tapered_engine.settle_last_stroke(crate::LiveBrushEdit::replace(untapered)),
            crate::LiveEditSubmitResult::Accepted
        );
        for step in 0..4u64 {
            render_live_frame(&mut tapered_engine, 600_000_000 + step * 16_000_000);
            tapered_engine.poll_stamp_publication().unwrap();
        }
        assert!(
            tapered_engine.backend().persistent.len() > tapered_dabs + 5,
            "disabling taper must unlock timed dabs from the immutable hold observer"
        );
        assert_eq!(
            tapered_engine.backend().persistent,
            ref_faster_dabs,
            "taper ON -> OFF settle must be bit-identical to fresh 60 Hz timed stroke"
        );
    }

    #[test]
    fn live_edit_layer_mask_dry_only_inverted_and_alpha_locked_owner() {
        let (mut producer, mut engine) = live_test_engine();
        let edit = mask_edit(&mut engine, [0; 2]);
        engine.apply_edit(edit).unwrap();
        engine.apply_edit(mask_target_edit(engine.document(), true)).unwrap();

        let owner = engine.document().working.occurrence.unwrap();
        let mut locked_occ = engine.document().artwork.occurrences.get(owner).unwrap().clone();
        locked_occ.alpha_locked = true;
        engine
            .apply_edit(Edit::Occurrence(
                layer_core::RecordChange::replace(
                    &engine.document().artwork.occurrences,
                    owner,
                    Some(locked_occ),
                )
                .unwrap(),
            ))
            .unwrap();

        let dry = BrushSnapshot { diameter: 24.0, ..Default::default() };
        engine.set_brush(dry.clone()).unwrap();
        draw_simple_stamp_stroke(&mut producer, &mut engine, 1, 64.0);
        for step in 0..4u64 {
            render_live_frame(&mut engine, 100_000_000 + step * 16_000_000);
            engine.poll_stamp_publication().unwrap();
        }
        assert!(matches!(engine.live_edit_status(), crate::LiveEditStatus::Ready { .. }));

        let mut bigger = dry.clone();
        bigger.diameter = 40.0;
        assert_eq!(
            engine.settle_last_stroke(crate::LiveBrushEdit::replace(bigger)),
            crate::LiveEditSubmitResult::Accepted
        );
        for step in 0..4u64 {
            render_live_frame(&mut engine, 200_000_000 + step * 16_000_000);
            engine.poll_stamp_publication().unwrap();
        }
        assert!(matches!(engine.live_edit_status(), crate::LiveEditStatus::Ready { .. }));

        let mut wet_paint = dry.clone();
        wet_paint.wet_mix.dilution = 0.5;
        assert_eq!(
            engine.settle_last_stroke(crate::LiveBrushEdit::replace(wet_paint)),
            crate::LiveEditSubmitResult::Accepted
        );
        for step in 0..4u64 {
            render_live_frame(&mut engine, 240_000_000 + step * 16_000_000);
            engine.poll_stamp_publication().unwrap();
        }
        assert!(matches!(engine.live_edit_status(), crate::LiveEditStatus::Ready { .. }));

        let mut smudge = dry.clone();
        smudge.execution = BrushExecution::Smudge;
        assert_eq!(
            engine.settle_last_stroke(crate::LiveBrushEdit::replace(smudge)),
            crate::LiveEditSubmitResult::Accepted
        );
        render_live_frame(&mut engine, 280_000_000);
        assert_eq!(engine.live_edit_status(), crate::LiveEditStatus::NoStroke);

        let mut inverted_occ = engine.document().artwork.occurrences.get(owner).unwrap().clone();
        inverted_occ.mask.as_mut().unwrap().inverted = true;
        engine
            .apply_edit(Edit::Occurrence(
                layer_core::RecordChange::replace(
                    &engine.document().artwork.occurrences,
                    owner,
                    Some(inverted_occ),
                )
                .unwrap(),
            ))
            .unwrap();
        engine.set_brush(dry.clone()).unwrap();
        draw_simple_stamp_stroke(&mut producer, &mut engine, 20, 96.0);
        for step in 0..4u64 {
            render_live_frame(&mut engine, 300_000_000 + step * 16_000_000);
            engine.poll_stamp_publication().unwrap();
        }
        assert!(matches!(engine.live_edit_status(), crate::LiveEditStatus::Ready { .. }));
        engine.backend_mut().styles.clear();
        let mut wider = dry;
        wider.diameter = 36.0;
        assert_eq!(
            engine.settle_last_stroke(crate::LiveBrushEdit::replace(wider)),
            crate::LiveEditSubmitResult::Accepted
        );
        let mut observed_modes = Vec::new();
        for step in 0..4u64 {
            render_live_frame(&mut engine, 400_000_000 + step * 16_000_000);
            observed_modes.extend(engine.backend().styles.iter().map(|s| s.mode));
            engine.poll_stamp_publication().unwrap();
        }
        assert!(
            !observed_modes.is_empty()
                && observed_modes.iter().all(|&m| m == layer_render::DabMode::Erase),
            "inverted mask live settle must preserve inverted erase mode"
        );

        for non_dry in [
            layer_core::default_brush(layer_core::DefaultBrushPreset::Smudge),
            layer_core::default_brush(layer_core::DefaultBrushPreset::WatercolorWash),
        ] {
            engine.set_brush(non_dry).unwrap();
            draw_simple_stamp_stroke(&mut producer, &mut engine, 40, 128.0);
            for step in 0..4u64 {
                render_live_frame(&mut engine, 500_000_000 + step * 16_000_000);
                engine.poll_stamp_publication().unwrap();
            }
            assert_eq!(
                engine.live_edit_status(),
                crate::LiveEditStatus::NoStroke,
                "non-dry brush on layer mask must never become editable after mask normalization"
            );
        }
    }

    #[test]
    fn live_edit_wet_burst_finishes_started_preview_bounds_all_pairs_and_drains_late_outcomes() {
        let (mut producer, mut engine) = engine("wet-burst", 2048, 1024);
        let make_oil = |diameter: f32, flow: f32| {
            let mut b = layer_core::default_brush(DefaultBrushPreset::HogFlat);
            b.diameter = diameter;
            b.flow = flow;
            b.stabilization.strength = 0.0;
            b
        };
        let initial = make_oil(260.0, 0.8);
        engine.set_brush(initial.clone()).unwrap();
        engine.set_live_contact(Some(crate::LiveContactMetadata {
            preset_id: DefaultBrushPreset::HogFlat as u32,
            contact_generation: 1,
            primary_color_linear: initial.color_rgba_linear,
        }));
        let mut ts = 10_000_000u64;
        for i in 0..=16u64 {
            let phase = if i == 0 { PenPhase::Down } else if i == 16 { PenPhase::Up } else { PenPhase::Move };
            let mut ev = event(i + 1, phase, 700.0 + i as f32 * 30.0);
            ev.surface_position.y = 512.0;
            ev.pressure = 0.85;
            ev.timestamp_ns = ts;
            producer.push(ev).unwrap();
            engine.capture_queued_contact(ev);
            ts += 10_000_000;
        }
        for _ in 0..32 {
            render_live_frame(&mut engine, ts);
            let _ = engine.poll_stamp_publication().unwrap();
            ts += 16_000_000;
            if matches!(engine.live_edit_status(), crate::LiveEditStatus::Ready { .. }) {
                break;
            }
        }
        assert!(matches!(engine.live_edit_status(), crate::LiveEditStatus::Ready { .. }));

        engine.backend_mut().live_preview_frame_pairs.clear();
        assert_eq!(
            engine.preview_last_stroke(1, crate::LiveBrushEdit::replace(make_oil(340.0, 0.7))),
            crate::LiveEditSubmitResult::Accepted
        );
        pump_live_edit_dabs(&mut engine);
        engine.render_frame_at(ts).unwrap();
        ts += 16_000_000;
        assert!(engine.live_edit_work_pending());
        let first_attempt = engine.backend().live_preview_frame_pairs[0].0;

        for &diameter in &[410.0f32, 470.0] {
            assert_eq!(
                engine.preview_last_stroke(1, crate::LiveBrushEdit::replace(make_oil(diameter, 0.7))),
                crate::LiveEditSubmitResult::Accepted
            );
            engine.render_frame_at(ts).unwrap();
            ts += 16_000_000;
        }
        let final_brush = make_oil(512.0, 0.55);
        assert_eq!(
            engine.preview_last_stroke(1, crate::LiveBrushEdit::replace(final_brush.clone())),
            crate::LiveEditSubmitResult::Accepted
        );

        let mut steps = 0usize;
        while engine.live_edit_work_pending() || engine.live_edit.pending_dab_job.is_some() {
            pump_live_edit_dabs(&mut engine);
            engine.render_frame_at(ts).unwrap();
            ts += 16_000_000;
            steps += 1;
            assert!(steps < 512);
        }
        let mut seen_attempts = Vec::new();
        for &(attempt, pairs, _, commit) in &engine.backend().live_preview_frame_pairs {
            assert!(
                pairs <= layer_render::LIVE_EDIT_PREVIEW_PAIRS,
                "preview attempt {attempt:?} exceeded hard preview pair bound: {pairs}"
            );
            if seen_attempts.last().copied() != Some(attempt) {
                seen_attempts.push(attempt);
            }
            if commit && attempt == first_attempt {
                assert_eq!(seen_attempts.len(), 1);
            }
        }
        assert_eq!(seen_attempts.len(), 2, "only started attempt and newest pending value should run: {seen_attempts:?}");
        assert!(engine.backend().live_preview_frame_pairs.iter().any(|&(a, _, _, c)| a == first_attempt && c));
        assert!(engine.backend().live_preview_frame_pairs.last().unwrap().3);

        for &diameter in &[512.0f32, 640.0, 1024.0] {
            engine.backend_mut().live_preview_frame_pairs.clear();
            engine.backend_mut().live_settle_frame_costs.clear();
            let brush = make_oil(diameter, 0.55);
            assert_eq!(
                engine.preview_last_stroke(2, crate::LiveBrushEdit::replace(brush.clone())),
                crate::LiveEditSubmitResult::Accepted
            );
            let mut n = 0usize;
            while engine.live_edit_work_pending() || engine.live_edit.pending_dab_job.is_some() {
                pump_live_edit_dabs(&mut engine);
                engine.render_frame_at(ts).unwrap();
                ts += 16_000_000;
                n += 1;
                assert!(n < 1024);
            }
            for &(_, pairs, _, _) in &engine.backend().live_preview_frame_pairs {
                assert!(pairs <= layer_render::LIVE_EDIT_PREVIEW_PAIRS, "{diameter}px preview pairs {pairs}");
            }
            assert_eq!(
                engine.settle_last_stroke(crate::LiveBrushEdit::replace(brush)),
                crate::LiveEditSubmitResult::Accepted
            );
            let mut sn = 0usize;
            while engine.live_edit_settle_pending() || engine.live_edit_work_pending() || engine.live_edit.pending_dab_job.is_some() {
                render_live_frame(&mut engine, ts);
                ts += 16_000_000;
                sn += 1;
                assert!(sn < 1024);
            }
            assert!(!engine.backend().live_settle_frame_costs.is_empty());
            for &(_, pairs, _, _, _) in &engine.backend().live_settle_frame_costs {
                assert!(pairs <= layer_render::MAX_STAMP_PAIRS_PER_SUBMISSION, "{diameter}px settle pairs {pairs}");
            }
        }

        engine.backend_mut().defer_live_outcomes = true;
        assert_eq!(
            engine.preview_last_stroke(3, crate::LiveBrushEdit::replace(make_oil(440.0, 0.5))),
            crate::LiveEditSubmitResult::Accepted
        );
        pump_live_edit_dabs(&mut engine);
        engine.render_frame_at(ts).unwrap();
        ts += 16_000_000;
        let withdrawn = engine.live_edit.frame_tag.unwrap();
        engine.cancel_live_edit_preview(Some(3));
        engine.backend_mut().live_edit_outcomes.push_back(withdrawn.outcome(layer_render::LiveEditOutcomeKind::Refused));
        assert!(engine.backend().has_live_edit_outcomes());
        engine.render_frame_at(ts).unwrap();
        assert!(!engine.backend().has_live_edit_outcomes());
    }

    #[test]
    fn live_edit_partial_settle_refusal_and_invalidation_cancel_and_restore() {
        let setup = |name: &str| {
            let (mut producer, mut engine) = engine(name, 2048, 1024);
            let mut oil = layer_core::default_brush(DefaultBrushPreset::HogFlat);
            oil.diameter = 260.0;
            oil.flow = 0.8;
            oil.stabilization.strength = 0.0;
            engine.set_brush(oil.clone()).unwrap();
            engine.set_live_contact(Some(crate::LiveContactMetadata {
                preset_id: DefaultBrushPreset::HogFlat as u32,
                contact_generation: 1,
                primary_color_linear: oil.color_rgba_linear,
            }));
            let mut ts = 10_000_000u64;
            for i in 0..=16u64 {
                let phase = if i == 0 { PenPhase::Down } else if i == 16 { PenPhase::Up } else { PenPhase::Move };
                let mut ev = event(i + 1, phase, 700.0 + i as f32 * 30.0);
                ev.surface_position.y = 512.0;
                ev.pressure = 0.85;
                ev.timestamp_ns = ts;
                producer.push(ev).unwrap();
                engine.capture_queued_contact(ev);
                ts += 10_000_000;
            }
            for _ in 0..32 {
                render_live_frame(&mut engine, ts);
                let _ = engine.poll_stamp_publication().unwrap();
                ts += 16_000_000;
                if matches!(engine.live_edit_status(), crate::LiveEditStatus::Ready { .. }) {
                    break;
                }
            }
            assert!(matches!(engine.live_edit_status(), crate::LiveEditStatus::Ready { .. }));
            (producer, engine, oil, ts)
        };

        let (_, control, oil_ctl, ts_ctl) = setup("settle-control");
        let target = control.document().working.target.unwrap();
        let control_rev = control.document().target_raster(target).unwrap().identity();

        for &refuse_instead_of_invalidate in &[true, false] {
            let (mut producer, mut engine, mut oil, mut ts) = setup("settle-abort");
            let last_good = engine.document().target_raster(target).unwrap().identity();
            oil.diameter = 512.0;
            oil.flow = 0.55;
            assert_eq!(engine.settle_last_stroke(crate::LiveBrushEdit::replace(oil.clone())), crate::LiveEditSubmitResult::Accepted);
            pump_live_edit_dabs(&mut engine);
            engine.backend_mut().cancelled_stamps.clear();
            engine.backend_mut().submitted_live_frames.clear();
            engine.render_frame_at(ts).unwrap();
            ts += 16_000_000;
            let settle_attempt = engine.live_edit.active_settle.as_ref().unwrap().attempt;
            assert_eq!(engine.live_edit.active_settle.as_ref().unwrap().stage, crate::live_edit::AttemptStage::Started);

            if refuse_instead_of_invalidate {
                engine.backend_mut().refuse_memory = true;
                engine.render_frame_at(ts).unwrap();
                ts += 16_000_000;
                engine.backend_mut().refuse_memory = false;
            } else {
                engine.invalidate_live_edit();
            }
            assert_eq!(engine.take_live_edit_notices(), vec![crate::LiveEditNotice::CouldNotRedraw]);
            assert!(engine.backend().cancelled_stamps.contains(&(target, settle_attempt)));
            assert!(engine.live_edit.pending_restore.is_some());
            engine.backend_mut().submitted_live_frames.clear();
            render_live_frame(&mut engine, ts);
            ts += 16_000_000;
            assert!(engine.backend().submitted_live_frames.iter().any(|f| f.mode == layer_render::LiveEditFrameMode::Restore));
            assert_eq!(engine.document().target_raster(target).unwrap().identity(), last_good);

            let mut next_brush = oil_ctl.clone();
            next_brush.diameter = 64.0;
            engine.set_brush(next_brush.clone()).unwrap();
            for i in 0..=4u64 {
                let phase = if i == 0 { PenPhase::Down } else if i == 4 { PenPhase::Up } else { PenPhase::Move };
                let mut ev = event(100 + i, phase, 400.0 + i as f32 * 40.0);
                ev.surface_position.y = 300.0;
                ev.pressure = 0.8;
                ev.timestamp_ns = ts;
                producer.push(ev).unwrap();
                ts += 10_000_000;
            }
            for _ in 0..16 {
                render_live_frame(&mut engine, ts);
                let _ = engine.poll_stamp_publication().unwrap();
                ts += 16_000_000;
            }
            assert!(engine.can_undo());
            engine.undo().unwrap();
            assert_eq!(engine.document().target_raster(target).unwrap().identity(), last_good);
            engine.redo().unwrap();
            assert_ne!(engine.document().target_raster(target).unwrap().identity(), last_good);
        }

        let (_, mut cheap, mut oil, ts) = setup("settle-queued-cheap");
        oil.diameter = 512.0;
        assert_eq!(cheap.settle_last_stroke(crate::LiveBrushEdit::replace(oil)), crate::LiveEditSubmitResult::Accepted);
        pump_live_edit_dabs(&mut cheap);
        cheap.backend_mut().cancelled_stamps.clear();
        cheap.invalidate_live_edit();
        assert!(cheap.backend().cancelled_stamps.is_empty());
        assert!(cheap.live_edit.pending_restore.is_none());
        let _ = (control_rev, ts_ctl, ts);
    }

    #[test]
    fn live_edit_late_outcome_from_earlier_attempt_cannot_corrupt_active_preview() {
        let (mut producer, mut engine) = engine("late-outcome", 2048, 1024);
        let mut oil = layer_core::default_brush(DefaultBrushPreset::HogFlat);
        oil.diameter = 260.0;
        oil.stabilization.strength = 0.0;
        engine.set_brush(oil.clone()).unwrap();
        engine.set_live_contact(Some(crate::LiveContactMetadata {
            preset_id: DefaultBrushPreset::HogFlat as u32,
            contact_generation: 1,
            primary_color_linear: oil.color_rgba_linear,
        }));
        let mut ts = 10_000_000u64;
        for i in 0..=12u64 {
            let phase = if i == 0 { PenPhase::Down } else if i == 12 { PenPhase::Up } else { PenPhase::Move };
            let mut ev = event(i + 1, phase, 700.0 + i as f32 * 30.0);
            ev.surface_position.y = 512.0;
            ev.pressure = 0.85;
            ev.timestamp_ns = ts;
            producer.push(ev).unwrap();
            engine.capture_queued_contact(ev);
            ts += 10_000_000;
        }
        for _ in 0..32 {
            render_live_frame(&mut engine, ts);
            let _ = engine.poll_stamp_publication().unwrap();
            ts += 16_000_000;
            if matches!(engine.live_edit_status(), crate::LiveEditStatus::Ready { .. }) {
                break;
            }
        }
        engine.backend_mut().defer_live_outcomes = true;
        let mut oil_a = oil.clone();
        oil_a.diameter = 280.0;
        assert_eq!(engine.preview_last_stroke(1, crate::LiveBrushEdit::replace(oil_a)), crate::LiveEditSubmitResult::Accepted);
        pump_live_edit_dabs(&mut engine);
        engine.render_frame_at(ts).unwrap();
        ts += 16_000_000;
        let frame_a = *engine.backend().submitted_live_frames.last().unwrap();
        engine.cancel_live_edit_preview(Some(1));
        engine.render_frame_at(ts).unwrap();
        ts += 16_000_000;

        let mut oil_b = oil;
        oil_b.diameter = 480.0;
        assert_eq!(engine.preview_last_stroke(2, crate::LiveBrushEdit::replace(oil_b)), crate::LiveEditSubmitResult::Accepted);
        pump_live_edit_dabs(&mut engine);
        engine.render_frame_at(ts).unwrap();
        let b_attempt = engine.live_edit.split.as_ref().unwrap().frame.attempt;
        assert!(engine.live_edit.transient_scene.as_ref().unwrap().shown.is_none());

        engine.backend_mut().live_edit_outcomes.push_back(frame_a.outcome(layer_render::LiveEditOutcomeKind::Rendered));
        engine.poll_live_edit_outcomes();
        let split = engine.live_edit.split.as_ref().unwrap();
        assert_eq!((split.frame.attempt, split.final_sent), (b_attempt, false));
        assert!(engine.live_edit.active_preview.is_none());
        assert!(engine.live_edit.transient_scene.as_ref().unwrap().shown.is_none());
    }

    #[test]
    fn live_edit_small_tips_coverage_masks_adaptive_grant_and_arc_dabs() {
        let (mut producer, mut eng) = engine("small-tip", 2048, 1024);
        let mut analytic = layer_core::default_brush(DefaultBrushPreset::HogFlat);
        analytic.second_brush = None;
        analytic.tip = layer_core::BrushTip::AnalyticEllipse;
        analytic.diameter = 20.0;
        analytic.spacing = 0.03;
        analytic.stabilization.strength = 0.0;
        eng.set_brush(analytic.clone()).unwrap();
        eng.set_live_contact(Some(crate::LiveContactMetadata {
            preset_id: DefaultBrushPreset::HogFlat as u32,
            contact_generation: 1,
            primary_color_linear: analytic.color_rgba_linear,
        }));
        let mut ts = 10_000_000u64;
        for i in 0..=16u64 {
            let phase = if i == 0 { PenPhase::Down } else if i == 16 { PenPhase::Up } else { PenPhase::Move };
            let mut ev = event(i + 1, phase, 700.0 + i as f32 * 30.0);
            ev.surface_position.y = 512.0;
            ev.pressure = 0.85;
            ev.timestamp_ns = ts;
            producer.push(ev).unwrap();
            eng.capture_queued_contact(ev);
            ts += 10_000_000;
        }
        for _ in 0..32 {
            render_live_frame(&mut eng, ts);
            let _ = eng.poll_stamp_publication().unwrap();
            ts += 16_000_000;
            if matches!(eng.live_edit_status(), crate::LiveEditStatus::Ready { .. }) { break; }
        }
        let mut tiny = analytic.clone();
        tiny.diameter = 3.0;
        eng.backend_mut().live_preview_frame_pairs.clear();
        eng.backend_mut().shared_dab_ptrs.clear();
        assert_eq!(eng.preview_last_stroke(1, crate::LiveBrushEdit::replace(tiny.clone())), crate::LiveEditSubmitResult::Accepted);
        let mut n = 0usize;
        while eng.live_edit_work_pending() || eng.live_edit.pending_dab_job.is_some() {
            pump_live_edit_dabs(&mut eng);
            eng.render_frame_at(ts).unwrap();
            ts += 16_000_000;
            n += 1;
            assert!(n < 256);
        }
        assert!(eng.backend().live_preview_frame_pairs.len() > 1, "3px analytic tip must split preview");
        for &(_, pairs, _, _) in &eng.backend().live_preview_frame_pairs {
            assert!(pairs <= layer_render::LIVE_EDIT_PREVIEW_PAIRS, "3px analytic preview pairs {pairs}");
        }
        assert!(eng.backend().shared_dab_ptrs.len() > 1);
        assert!(eng.backend().shared_dab_ptrs.windows(2).all(|w| w[0] == w[1]), "split steps must share one Arc<[Dab]>");

        eng.backend_mut().live_settle_frame_costs.clear();
        assert_eq!(eng.settle_last_stroke(crate::LiveBrushEdit::replace(tiny)), crate::LiveEditSubmitResult::Accepted);
        for _ in 0..256 {
            render_live_frame(&mut eng, ts);
            ts += 16_000_000;
            if !eng.live_edit_settle_pending() && !eng.live_edit_work_pending() { break; }
        }
        assert!(eng.backend().live_settle_frame_costs.len() > 1, "3px analytic tip must split settle");
        for &(_, pairs, _, _, _) in &eng.backend().live_settle_frame_costs {
            assert!(pairs <= layer_render::MAX_STAMP_PAIRS_PER_SUBMISSION, "3px analytic settle pairs {pairs}");
        }

        let (mut wp, mut we) = engine("wide-1px", 16384, 1024);
        let mut wide_oil = layer_core::default_brush(DefaultBrushPreset::HogFlat);
        wide_oil.second_brush = None;
        wide_oil.diameter = 100.0;
        wide_oil.stabilization.strength = 0.0;
        we.set_brush(wide_oil.clone()).unwrap();
        we.set_live_contact(Some(crate::LiveContactMetadata {
            preset_id: DefaultBrushPreset::HogFlat as u32,
            contact_generation: 1,
            primary_color_linear: wide_oil.color_rgba_linear,
        }));
        let mut wts = 10_000_000u64;
        for i in 0..=16u64 {
            let phase = if i == 0 { PenPhase::Down } else if i == 16 { PenPhase::Up } else { PenPhase::Move };
            let mut ev = event(i + 1, phase, 200.0 + i as f32 * 1000.0);
            ev.surface_position.y = 512.0;
            ev.pressure = 0.85;
            ev.timestamp_ns = wts;
            wp.push(ev).unwrap();
            we.capture_queued_contact(ev);
            wts += 10_000_000;
        }
        for _ in 0..64 {
            render_live_frame(&mut we, wts);
            let _ = we.poll_stamp_publication().unwrap();
            wts += 16_000_000;
            if matches!(we.live_edit_status(), crate::LiveEditStatus::Ready { .. }) { break; }
        }
        let mut one_px = wide_oil;
        one_px.diameter = 1.0;
        we.paint_grant.cells = frame_steps::MAX_CELLS;
        we.backend_mut().live_settle_frame_costs.clear();
        assert_eq!(we.settle_last_stroke(crate::LiveBrushEdit::replace(one_px)), crate::LiveEditSubmitResult::Accepted);
        pump_live_edit_dabs(&mut we);
        we.render_frame_at(wts).unwrap();
        let (_, pairs1, work1, dabs1, _) = we.backend().live_settle_frame_costs[0];
        assert!(pairs1 <= layer_render::MAX_STAMP_PAIRS_PER_SUBMISSION);
        assert!(work1 <= frame_steps::MAX_CELLS, "1px settle packet 1 must obey paint grant: work={work1}, dabs={dabs1}");
        assert!(dabs1 < 20_000, "1px settle packet 1 must not send 55k dabs: {dabs1}");

        let (mut mp, mut me) = engine("mask-bounds", 2048, 1024);
        let med = mask_edit(&mut me, [0; 2]);
        me.apply_edit(med).unwrap();
        me.apply_edit(mask_target_edit(me.document(), true)).unwrap();
        let mut mask_oil = layer_core::default_brush(DefaultBrushPreset::HogFlat);
        mask_oil.diameter = 110.0;
        mask_oil.stabilization.strength = 0.0;
        me.set_brush(mask_oil.clone()).unwrap();
        me.set_live_contact(Some(crate::LiveContactMetadata {
            preset_id: DefaultBrushPreset::HogFlat as u32,
            contact_generation: 1,
            primary_color_linear: mask_oil.color_rgba_linear,
        }));
        let mut mts = 10_000_000u64;
        for i in 0..=16u64 {
            let phase = if i == 0 { PenPhase::Down } else if i == 16 { PenPhase::Up } else { PenPhase::Move };
            let mut ev = event(i + 1, phase, 700.0 + i as f32 * 30.0);
            ev.surface_position.y = 512.0;
            ev.pressure = 0.85;
            ev.timestamp_ns = mts;
            mp.push(ev).unwrap();
            me.capture_queued_contact(ev);
            mts += 10_000_000;
        }
        for _ in 0..32 {
            render_live_frame(&mut me, mts);
            let _ = me.poll_stamp_publication().unwrap();
            mts += 16_000_000;
            if matches!(me.live_edit_status(), crate::LiveEditStatus::Ready { .. }) { break; }
        }
        for &diameter in &[110.0f32, 512.0] {
            let mut mb = mask_oil.clone();
            mb.diameter = diameter;
            me.backend_mut().live_preview_frame_pairs.clear();
            me.backend_mut().live_settle_frame_costs.clear();
            assert_eq!(me.preview_last_stroke(1, crate::LiveBrushEdit::replace(mb.clone())), crate::LiveEditSubmitResult::Accepted);
            let mut k = 0usize;
            while me.live_edit_work_pending() || me.live_edit.pending_dab_job.is_some() {
                pump_live_edit_dabs(&mut me);
                me.render_frame_at(mts).unwrap();
                mts += 16_000_000;
                k += 1;
                assert!(k < 512);
            }
            assert!(me.backend().live_preview_frame_pairs.len() > 1, "{diameter}px mask preview must split");
            for &(_, pairs, _, _) in &me.backend().live_preview_frame_pairs {
                assert!(pairs <= layer_render::LIVE_EDIT_PREVIEW_PAIRS, "{diameter}px mask preview pairs {pairs}");
            }
            assert_eq!(me.settle_last_stroke(crate::LiveBrushEdit::replace(mb)), crate::LiveEditSubmitResult::Accepted);
            let mut sk = 0usize;
            while me.live_edit_settle_pending() || me.live_edit_work_pending() || me.live_edit.pending_dab_job.is_some() {
                render_live_frame(&mut me, mts);
                mts += 16_000_000;
                sk += 1;
                assert!(sk < 512);
            }
            assert!(me.backend().live_settle_frame_costs.len() > 1, "{diameter}px mask settle must split");
            for &(_, pairs, _, _, _) in &me.backend().live_settle_frame_costs {
                assert!(pairs <= layer_render::MAX_STAMP_PAIRS_PER_SUBMISSION, "{diameter}px mask settle pairs {pairs}");
            }
        }

        let initial_paint_grant = eng.paint_grant.cells;
        eng.set_display_period(Some(1_000_000_000 / 90));
        eng.backend_mut().timing_model = Some((0.0, 14e-6));
        let mut slow_oil = analytic;
        slow_oil.diameter = 320.0;
        assert_eq!(eng.preview_last_stroke(9, crate::LiveBrushEdit::replace(slow_oil.clone())), crate::LiveEditSubmitResult::Accepted);
        for _ in 0..64 {
            pump_live_edit_dabs(&mut eng);
            eng.render_frame_at(ts).unwrap();
            ts += 16_000_000;
            if !eng.live_edit_work_pending() && eng.live_edit.pending_dab_job.is_none() { break; }
        }
        assert!(eng.live_preview_grant.cells < 210_000, "Mali-G57 timing must shrink live_preview_grant: {}", eng.live_preview_grant.cells);
        assert!(eng.live_preview_grant.cells >= frame_steps::LIVE_PREVIEW_MIN_CELLS);
        assert_eq!(eng.paint_grant.cells, initial_paint_grant);

        eng.set_display_period(Some(1_000_000_000 / 60));
        eng.backend_mut().timing_model = Some((0.0, 0.5e-6));
        assert_eq!(eng.preview_last_stroke(10, crate::LiveBrushEdit::replace(slow_oil)), crate::LiveEditSubmitResult::Accepted);
        for _ in 0..64 {
            pump_live_edit_dabs(&mut eng);
            eng.render_frame_at(ts).unwrap();
            ts += 16_000_000;
            if !eng.live_edit_work_pending() && eng.live_edit.pending_dab_job.is_none() { break; }
        }
        assert_eq!(eng.live_preview_grant.cells, layer_render::LIVE_EDIT_PREVIEW_PAIRS);
        assert_eq!(eng.paint_grant.cells, initial_paint_grant);
    }

    fn recorded_stamp_pairs(batch: &DabBatch, dabs: &[Dab], extent: [u32; 2], live: layer_render::LiveEditFrame) -> u64 {
        let slice = &dabs[batch.first_dab as usize..][..batch.dab_count as usize];
        let wet = batch.style.stamp_wet_mix() && !batch.target.is_coverage();
        let second = layer_render::stamp_second_field(&batch.style, batch.target.is_coverage())
            .filter(|_| !wet).map(|s| layer_render::stamp_second_style(&batch.style, s));
        let clip = live.sub_range.map_or([0, 0, u32::MAX, u32::MAX], |r| r.tile_clip);
        let groups: Vec<&[Dab]> = if wet && live.tile_size.is_none() {
            layer_render::stamp_wet_groups(&batch.style, slice, batch.first_stroke_dab as u32).collect()
        } else {
            vec![slice]
        };
        let streams = groups.into_iter().flat_map(|g| [Some((g, None)), second.as_ref().map(|s| (g, Some(s)))].into_iter().flatten());
        streams.map(|(group, hit_style)| {
            let style = hit_style.unwrap_or(&batch.style);
            let stream: Vec<Dab> = group.iter().filter(|d| d.is_second_tip() == hit_style.is_some())
                .map(|d| layer_render::stamp_hairline(if hit_style.is_some() { layer_render::stamp_second_hit(d) } else { *d }, style, 0))
                .collect();
            if stream.is_empty() { return 0; }
            let ts = live.tile_size.unwrap_or_else(|| layer_render::stamp_tile_size(style, &stream, extent, 0));
            let [cx0, cy0, cx1, cy1] = [clip[0] / ts, clip[1] / ts, clip[2].div_ceil(ts), clip[3].div_ceil(ts)];
            stream.iter().filter(|d| layer_render::stamp_dab_is_fed(style.rendering.accumulation, d))
                .filter_map(|d| layer_render::stamp_dab_pixel_bounds_for_style(d, style, extent, 0))
                .map(|(x0, y0, x1, y1)| {
                    let w = x1.div_ceil(ts).min(cx1).saturating_sub((x0 / ts).max(cx0));
                    let h = y1.div_ceil(ts).min(cy1).saturating_sub((y0 / ts).max(cy0));
                    u64::from(w) * u64::from(h) * u64::from(ts * ts)
                }).sum::<u64>()
        }).sum()
    }

    #[test]
    fn live_edit_r3_hard_cap_first_tile_and_every_processed_dab() {
        let (mut producer, mut eng) = engine("r3-hard-cap", 2048, 1024);
        let med = mask_edit(&mut eng, [0; 2]);
        eng.apply_edit(med).unwrap();
        eng.apply_edit(mask_target_edit(eng.document(), true)).unwrap();

        let mut brush = layer_core::default_brush(DefaultBrushPreset::HogFlat);
        brush.wet_mix = Default::default();
        brush.rendering = Default::default();
        brush.grain = None;
        brush.tip = layer_core::BrushTip::AnalyticEllipse;
        brush.aspect = 1.0;
        brush.angle_radians = 0.0;
        brush.hardness = 1.0;
        brush.opacity = 1.0;
        brush.spacing = 0.005;
        brush.diameter = 48.0;
        brush.flow = 160.0 / 65535.0;
        brush.stabilization.strength = 0.0;
        brush.mappings = Arc::from([layer_core::BrushMapping {
            sensor: layer_core::BrushSensor::Pressure,
            target: layer_core::BrushTarget::Diameter,
            combine: layer_core::BrushCombine::Multiply,
            input_min: 0.2,
            input_max: 0.8,
            output_scale: 0.96,
            output_bias: 0.04,
            curve: layer_core::BrushCurve::LINEAR, rule: None,
        }]);
        eng.set_brush(brush.clone()).unwrap();
        eng.set_live_contact(Some(crate::LiveContactMetadata {
            preset_id: DefaultBrushPreset::HogFlat as u32,
            contact_generation: 1,
            primary_color_linear: [1.0; 4],
        }));

        let mut ts = 10_000_000u64;
        for i in 0..91u64 {
            let phase = if i == 0 { PenPhase::Down } else if i == 90 { PenPhase::Up } else { PenPhase::Move };
            let x = if i <= 51 { 29.0 + 6.0 * (i % 2) as f32 } else { 133.0 + 6.0 * (i % 2) as f32 };
            let mut ev = event(i + 1, phase, x);
            ev.surface_position.y = 32.0;
            ev.pressure = if i <= 50 { 1.0 } else { 0.1 };
            ev.timestamp_ns = ts;
            producer.push(ev).unwrap();
            eng.capture_queued_contact(ev);
            ts += 10_000_000;
        }
        for _ in 0..32 {
            render_live_frame(&mut eng, ts);
            let _ = eng.poll_stamp_publication().unwrap();
            ts += 16_000_000;
            if matches!(eng.live_edit_status(), crate::LiveEditStatus::Ready { .. }) {
                break;
            }
        }
        assert!(matches!(eng.live_edit_status(), crate::LiveEditStatus::Ready { .. }));

        eng.backend_mut().live_preview_frame_pairs.clear();
        eng.backend_mut().live_settle_frame_costs.clear();
        eng.backend_mut().submitted_live_frames.clear();
        let initial_preview_grant = eng.live_preview_grant.cells;
        assert_eq!(
            eng.preview_last_stroke(1, crate::LiveBrushEdit::replace(brush.clone())),
            crate::LiveEditSubmitResult::Accepted
        );
        let mut steps = 0usize;
        while eng.live_edit_work_pending() || eng.live_edit.pending_dab_job.is_some() {
            pump_live_edit_dabs(&mut eng);
            eng.render_frame_at(ts).unwrap();
            ts += 16_000_000;
            steps += 1;
            assert!(steps < 512);
        }
        let preview_frames: Vec<_> = eng.backend().submitted_live_frames.iter()
            .filter(|f| f.mode == layer_render::LiveEditFrameMode::Preview).copied().collect();
        assert!(preview_frames.len() > 1);
        assert_eq!(preview_frames.len(), eng.backend().live_preview_frame_pairs.len());
        for (&(attempt, pairs, _, _), frame) in eng.backend().live_preview_frame_pairs.iter().zip(&preview_frames) {
            assert!(
                pairs <= layer_render::LIVE_EDIT_PREVIEW_PAIRS && frame.step_work <= initial_preview_grant,
                "preview {attempt:?} exceeded cap: pairs={pairs}, work={}, grant={initial_preview_grant}",
                frame.step_work
            );
            assert!(frame.step_work > pairs, "every processed dab must be charged in preview work={} vs pairs={pairs}", frame.step_work);
        }

        let initial_settle_grant = eng.paint_grant.cells;
        assert_eq!(
            eng.settle_last_stroke(crate::LiveBrushEdit::replace(brush)),
            crate::LiveEditSubmitResult::Accepted
        );
        let mut s_steps = 0usize;
        while eng.live_edit_settle_pending() || eng.live_edit_work_pending() || eng.live_edit.pending_dab_job.is_some() {
            pump_live_edit_dabs(&mut eng);
            eng.render_frame_at(ts).unwrap();
            ts += 16_000_000;
            s_steps += 1;
            assert!(s_steps < 512);
        }
        assert!(!eng.backend().live_settle_frame_costs.is_empty());
        for &(attempt, pairs, work, _, _) in &eng.backend().live_settle_frame_costs {
            assert!(
                pairs <= layer_render::MAX_STAMP_PAIRS_PER_SUBMISSION && work <= initial_settle_grant,
                "settle {attempt:?} exceeded cap: pairs={pairs}, work={work}, grant={initial_settle_grant}"
            );
            assert!(work > pairs, "every processed dab must be charged in settle work={work} vs pairs={pairs}");
        }
    }

    #[test]
    fn live_edit_r3_release_during_split_and_deferred_escape_restore_last_good() {
        let make_wet_engine = || {
            let (mut producer, mut eng) = engine("r3-high4", 2048, 1024);
            let mut oil = layer_core::default_brush(DefaultBrushPreset::HogFlat);
            oil.diameter = 260.0;
            oil.flow = 0.8;
            oil.stabilization.strength = 0.0;
            eng.set_brush(oil.clone()).unwrap();
            eng.set_live_contact(Some(crate::LiveContactMetadata {
                preset_id: DefaultBrushPreset::HogFlat as u32,
                contact_generation: 1,
                primary_color_linear: oil.color_rgba_linear,
            }));
            let mut ts = 10_000_000u64;
            for i in 0..=16u64 {
                let phase = if i == 0 { PenPhase::Down } else if i == 16 { PenPhase::Up } else { PenPhase::Move };
                let mut ev = event(i + 1, phase, 700.0 + i as f32 * 30.0);
                ev.surface_position.y = 512.0;
                ev.pressure = 0.85;
                ev.timestamp_ns = ts;
                producer.push(ev).unwrap();
                eng.capture_queued_contact(ev);
                ts += 10_000_000;
            }
            for _ in 0..32 {
                render_live_frame(&mut eng, ts);
                let _ = eng.poll_stamp_publication().unwrap();
                ts += 16_000_000;
                if matches!(eng.live_edit_status(), crate::LiveEditStatus::Ready { .. }) {
                    break;
                }
            }
            assert!(matches!(eng.live_edit_status(), crate::LiveEditStatus::Ready { .. }));
            (eng, oil, ts)
        };

        for with_prior_a in [true, false] {
            let (mut eng, oil, mut ts) = make_wet_engine();
            let last_good = eng.live_edit.editable.as_ref().unwrap().last_good_revision.identity();
            let before = eng.live_edit.editable.as_ref().unwrap().before.identity();
            assert_ne!(last_good, before);

            if with_prior_a {
                let mut oil_a = oil.clone();
                oil_a.diameter = 110.0;
                oil_a.flow = 0.55;
                assert_eq!(eng.preview_last_stroke(1, crate::LiveBrushEdit::replace(oil_a)), crate::LiveEditSubmitResult::Accepted);
                while eng.live_edit_work_pending() || eng.live_edit.pending_dab_job.is_some() {
                    pump_live_edit_dabs(&mut eng);
                    eng.render_frame_at(ts).unwrap();
                    ts += 16_000_000;
                }
            }

            let mut oil_b = oil.clone();
            oil_b.diameter = 512.0;
            oil_b.flow = 0.55;
            assert_eq!(eng.preview_last_stroke(1, crate::LiveBrushEdit::replace(oil_b.clone())), crate::LiveEditSubmitResult::Accepted);
            pump_live_edit_dabs(&mut eng);
            eng.render_frame_at(ts).unwrap();
            ts += 16_000_000;
            assert!(eng.live_edit.split.as_ref().is_some_and(|split| !split.final_sent));

            assert_eq!(eng.settle_last_stroke(crate::LiveBrushEdit::replace(oil_b)), crate::LiveEditSubmitResult::Accepted);
            let held_job = eng.take_live_edit_dab_job().expect("settle dab job must be queued");
            assert!(held_job.is_settle);

            eng.backend_mut().submitted_live_frames.clear();
            eng.backend_mut().restored_rasters.clear();
            let mut panned = eng.view();
            panned.document_to_surface[4] += 11.0;
            eng.set_view(panned, ViewTransform::IDENTITY);
            eng.render_frame_at(ts).unwrap();
            assert_eq!(
                eng.backend().submitted_live_frames.last().map(|f| f.mode),
                Some(layer_render::LiveEditFrameMode::Restore),
                "with_prior_a={with_prior_a}: pan while settle job held after cancelling split preview must restore last_good"
            );
            assert!(
                eng.backend().restored_rasters.iter().any(|&(_, id)| id == last_good),
                "with_prior_a={with_prior_a}: pan must restore accepted last_good raster, not before"
            );
            assert!(eng.live_edit.transient_scene.is_none());
        }

        let (mut eng, oil, mut ts) = make_wet_engine();
        let last_good = eng.live_edit.editable.as_ref().unwrap().last_good_revision.identity();
        eng.backend_mut().defer_live_outcomes = true;
        let mut oil_b = oil;
        oil_b.diameter = 512.0;
        oil_b.flow = 0.55;
        assert_eq!(eng.preview_last_stroke(7, crate::LiveBrushEdit::replace(oil_b)), crate::LiveEditSubmitResult::Accepted);
        pump_live_edit_dabs(&mut eng);
        eng.render_frame_at(ts).unwrap();
        ts += 16_000_000;
        let split = eng.live_edit.split.as_ref().unwrap().frame;
        eng.backend_mut().live_edit_outcomes.push_back(split.outcome(layer_render::LiveEditOutcomeKind::Deferred));
        eng.poll_live_edit_outcomes();
        let retry = eng.live_edit.active_preview.as_ref().unwrap();
        assert!(retry.needs_submit && retry.prepared.is_some() && retry.attempt > split.attempt);
        assert!(eng.live_edit.repair_debt);

        eng.backend_mut().restored_rasters.clear();
        eng.backend_mut().submitted_live_frames.clear();
        eng.cancel_live_edit_preview(Some(7));
        assert!(eng.live_edit.pending_restore.is_some());
        eng.render_frame_at(ts).unwrap();
        assert_eq!(eng.backend().submitted_live_frames.last().map(|f| f.mode), Some(layer_render::LiveEditFrameMode::Restore));
        assert!(eng.backend().restored_rasters.iter().any(|&(_, id)| id == last_good));
    }

    #[test]
    fn live_edit_r3_refusal_promotes_newest_queued_preview() {
        let (_producer, mut eng, oil, mut ts) = r4_wet_live_engine();
        eng.backend_mut().defer_live_outcomes = true;
        let mut huge = oil.clone();
        huge.diameter = 1024.0;
        huge.flow = 0.55;
        assert_eq!(eng.preview_last_stroke(1, crate::LiveBrushEdit::replace(huge)), crate::LiveEditSubmitResult::Accepted);
        pump_live_edit_dabs(&mut eng);
        eng.render_frame_at(ts).unwrap();
        ts += 16_000_000;
        let split_a = eng.live_edit.split.as_ref().unwrap().frame;
        let mut small = oil;
        small.diameter = 110.0;
        small.flow = 0.55;
        assert_eq!(eng.preview_last_stroke(1, crate::LiveBrushEdit::replace(small)), crate::LiveEditSubmitResult::Accepted);
        assert!(eng.live_edit.split.as_ref().unwrap().waiting.is_some());

        eng.backend_mut().live_edit_outcomes.push_back(split_a.outcome(layer_render::LiveEditOutcomeKind::Refused));
        eng.render_frame_at(ts).unwrap();
        ts += 16_000_000;
        assert!(eng.live_edit.split.is_none());
        let promoted_job = eng.take_live_edit_dab_job().expect("refusing A must promote queued 110px B");
        assert!(!promoted_job.is_settle);
        assert!(matches!(eng.live_edit_status(), crate::LiveEditStatus::Ready { .. }));
        let id = promoted_job.id;
        assert!(eng.complete_live_edit_dab_job(id, promoted_job.run()));
        eng.backend_mut().defer_live_outcomes = false;
        while eng.live_edit_work_pending() || eng.live_edit.pending_dab_job.is_some() {
            pump_live_edit_dabs(&mut eng);
            eng.render_frame_at(ts).unwrap();
            ts += 16_000_000;
        }
        assert!(matches!(eng.live_edit_status(), crate::LiveEditStatus::Ready { .. }));
        assert!(eng.live_edit.active_preview.as_ref().is_some_and(|p| !p.needs_submit && p.prepared.is_none()));
    }

    fn r4_wet_live_engine() -> (InputProducer<PenEvent>, CanvasEngine<RecordingRenderer>, BrushSnapshot, u64) {
        let (mut producer, mut eng) = engine("r4-owner", 2048, 1024);
        let mut oil = layer_core::default_brush(DefaultBrushPreset::HogFlat);
        oil.diameter = 260.0;
        oil.flow = 0.8;
        oil.stabilization.strength = 0.0;
        eng.set_brush(oil.clone()).unwrap();
        eng.set_live_contact(Some(crate::LiveContactMetadata {
            preset_id: DefaultBrushPreset::HogFlat as u32,
            contact_generation: 1,
            primary_color_linear: oil.color_rgba_linear,
        }));
        let mut ts = 10_000_000u64;
        for i in 0..=16u64 {
            let phase = if i == 0 { PenPhase::Down } else if i == 16 { PenPhase::Up } else { PenPhase::Move };
            let mut ev = event(i + 1, phase, 700.0 + i as f32 * 30.0);
            ev.surface_position.y = 512.0;
            ev.pressure = 0.85;
            ev.timestamp_ns = ts;
            producer.push(ev).unwrap();
            eng.capture_queued_contact(ev);
            ts += 10_000_000;
        }
        for _ in 0..32 {
            render_live_frame(&mut eng, ts);
            let _ = eng.poll_stamp_publication().unwrap();
            ts += 16_000_000;
            if matches!(eng.live_edit_status(), crate::LiveEditStatus::Ready { .. }) { break; }
        }
        assert!(matches!(eng.live_edit_status(), crate::LiveEditStatus::Ready { .. }));
        (producer, eng, oil, ts)
    }

    fn r4_preview_until(eng: &mut CanvasEngine<RecordingRenderer>, brush: &BrushSnapshot, diameter: f32, ts: &mut u64, done: impl Fn(&crate::live_edit::LiveEditState) -> bool) -> StrokeId {
        let mut edit = brush.clone();
        edit.diameter = diameter;
        assert_eq!(eng.preview_last_stroke(1, crate::LiveBrushEdit::replace(edit)), crate::LiveEditSubmitResult::Accepted);
        for _ in 0..64 {
            pump_live_edit_dabs(eng);
            eng.render_frame_at(*ts).unwrap();
            *ts += 16_000_000;
            if done(&eng.live_edit) { break; }
        }
        assert!(done(&eng.live_edit));
        eng.live_edit.split.as_ref().map(|split| split.frame.attempt).or(eng.live_edit.active_preview.as_ref().map(|p| p.attempt)).unwrap()
    }

    #[test]
    fn live_edit_r4_escape_and_replacement_cancel_the_committed_preview_owner() {
        use crate::live_edit::LiveEditState;
        let final_submitted = |live: &LiveEditState| {
            live.split.as_ref().is_some_and(|split| split.final_sent)
                || live.active_preview.as_ref().is_some_and(|p| !p.needs_submit && p.prepared.is_some())
        };
        let complete = |live: &LiveEditState| live.active_preview.as_ref().is_some_and(|p| !p.needs_submit && p.prepared.is_none());

        let (_producer, mut eng, oil, mut ts) = r4_wet_live_engine();
        let target = eng.live_edit.editable.as_ref().unwrap().target;
        eng.backend_mut().defer_live_outcomes = true;
        let attempt_a = r4_preview_until(&mut eng, &oil, 48.0, &mut ts, final_submitted);
        let mut b = oil.clone();
        b.diameter = 110.0;
        assert_eq!(eng.preview_last_stroke(1, crate::LiveBrushEdit::replace(b)), crate::LiveEditSubmitResult::Accepted);
        assert!(eng.live_edit.split.as_ref().is_some_and(|split| split.waiting.is_some()) && eng.live_edit.pending_dab_job.is_none());
        eng.backend_mut().cancelled_stamps.clear();
        eng.cancel_live_edit_preview(Some(1));
        let newest = eng.backend().cancelled_stamps.iter().map(|(t, id)| { assert_eq!(*t, target); id.0 }).max();
        assert!(newest >= Some(attempt_a.0), "Escape before A's reply cancels A");
        assert!(eng.live_edit.split.is_none() && eng.live_edit.active_preview.is_none());
        assert!(eng.live_edit.pending_restore.is_some());

        for replace_document in [false, true] {
            let (_producer, mut eng, oil, mut ts) = r4_wet_live_engine();
            let target = eng.live_edit.editable.as_ref().unwrap().target;
            let attempt_a = r4_preview_until(&mut eng, &oil, 48.0, &mut ts, complete);
            eng.backend_mut().cancelled_stamps.clear();
            if replace_document { eng.invalidate_live_edit() } else { eng.cancel_live_edit_preview(Some(1)) }
            assert_eq!(eng.backend().cancelled_stamps, vec![(target, attempt_a)], "a rendered, unpresented A loses its pixels (replace {replace_document})");
        }

        let (_producer, mut eng, oil, mut ts) = r4_wet_live_engine();
        let attempt_a = r4_preview_until(&mut eng, &oil, 48.0, &mut ts, complete);
        let mut b = oil.clone();
        b.diameter = 110.0;
        assert_eq!(eng.preview_last_stroke(1, crate::LiveBrushEdit::replace(b)), crate::LiveEditSubmitResult::Accepted);
        assert!(eng.live_edit.active_preview.as_ref().unwrap().pending_job_id.is_some());
        eng.backend_mut().cancelled_stamps.clear();
        eng.cancel_live_edit_preview(Some(1));
        let newest = eng.backend().cancelled_stamps.iter().map(|(_, id)| id.0).max().unwrap();
        assert!(newest >= attempt_a.0, "Escape while B builds still invalidates the displayed A");
    }

    #[test]
    fn live_edit_slider_moves_over_a_submitted_dry_preview_draw_one_frame_per_value() {
        let (mut producer, mut eng) = live_test_engine();
        draw_simple_stamp_stroke(&mut producer, &mut eng, 1, 64.0);
        render_live_frame(&mut eng, 10_000_000);
        eng.poll_stamp_publication().unwrap();
        assert!(matches!(eng.live_edit_status(), crate::LiveEditStatus::Ready { .. }));
        eng.backend_mut().defer_live_outcomes = true;
        let mut brush = eng.configured_brush().clone();
        let (frames, previews, mut ts) = (eng.metrics().frames, eng.backend().live_preview_frame_pairs.len(), 20_000_000u64);
        for value in 0..40u16 {
            brush.diameter = 40.0 + f32::from(value);
            assert_eq!(eng.preview_last_stroke(1, crate::LiveBrushEdit::replace(brush.clone())), crate::LiveEditSubmitResult::Accepted);
            pump_live_edit_dabs(&mut eng);
            if let Some(shown) = eng.backend().submitted_live_frames.last().copied() {
                let outcome = shown.outcome(layer_render::LiveEditOutcomeKind::Rendered);
                eng.backend_mut().live_edit_outcomes.push_back(outcome);
            }
            eng.render_frame_at(ts).unwrap();
            ts += 16_000_000;
        }
        assert_eq!(eng.metrics().frames - frames, 40);
        assert_eq!(eng.backend().live_preview_frame_pairs.len() - previews, 40, "each value reaches the canvas in the frame after it");
    }

    fn oil_value(eng: &mut CanvasEngine<RecordingRenderer>, oil: &BrushSnapshot, diameter: f32) {
        let mut edit = oil.clone();
        edit.diameter = diameter;
        edit.flow = 0.7;
        assert_eq!(eng.preview_last_stroke(1, crate::LiveBrushEdit::replace(edit)), crate::LiveEditSubmitResult::Accepted);
    }

    fn split_until_final_sent(eng: &mut CanvasEngine<RecordingRenderer>, ts: &mut u64, drawn: &mut Vec<f32>) -> layer_render::LiveEditFrame {
        for _ in 0..256 {
            if eng.live_edit.split.as_ref().is_some_and(|split| split.final_sent) { break; }
            *ts += 16_000_000;
            pump_live_edit_dabs(eng);
            eng.render_frame_at(*ts).unwrap();
            drawn.extend(eng.backend().styles.last().map(|style| style.diameter));
        }
        let split = eng.live_edit.split.as_ref().unwrap();
        assert!(split.final_sent);
        split.frame
    }

    #[test]
    fn live_edit_value_made_over_a_submitted_split_replaces_the_waiting_value_in_every_reply_order() {
        for order in ["reply before the pump", "reply after the pump", "reply before the newest value"] {
            let (_producer, mut eng, oil, mut ts) = r4_wet_live_engine();
            eng.backend_mut().defer_live_outcomes = true;
            let mut drawn = Vec::new();
            oil_value(&mut eng, &oil, 340.0);
            pump_live_edit_dabs(&mut eng);
            eng.render_frame_at(ts).unwrap();
            assert!(eng.live_edit.split.is_some(), "{order}: 340 px splits");
            oil_value(&mut eng, &oil, 110.0);
            assert!(eng.live_edit.pending_dab_job.is_none(), "{order}: 110 px only waits");
            let split = split_until_final_sent(&mut eng, &mut ts, &mut drawn);
            let done = split.outcome(layer_render::LiveEditOutcomeKind::Rendered);
            if order == "reply before the newest value" {
                eng.backend_mut().live_edit_outcomes.push_back(done);
                ts += 16_000_000;
                eng.render_frame_at(ts).unwrap();
            }
            oil_value(&mut eng, &oil, 180.0);
            if order == "reply before the pump" { eng.backend_mut().live_edit_outcomes.push_back(done); }
            pump_live_edit_dabs(&mut eng);
            if order == "reply before the pump" {
                assert!(eng.live_edit.split.is_none() && eng.live_edit.active_preview.as_ref().is_some_and(|p| p.needs_submit), "the reply hands 180 px its dab job in the same pump");
            }
            if order == "reply after the pump" { eng.backend_mut().live_edit_outcomes.push_back(done); }
            eng.backend_mut().defer_live_outcomes = false;
            for _ in 0..80 {
                ts += 16_000_000;
                render_live_frame(&mut eng, ts);
                drawn.extend(eng.backend().styles.last().map(|style| style.diameter));
            }
            assert!(!drawn.contains(&110.0), "{order}: the replaced value is never drawn");
            assert_eq!(drawn.last(), Some(&180.0), "{order}: the newest value is drawn last");
            assert!(eng.live_edit.split.is_none() && !eng.live_edit_work_pending(), "{order}");
        }
    }

    #[test]
    fn live_edit_frames_over_a_final_slice_in_flight_repeat_its_tag_until_its_reply_ends_it() {
        use layer_render::LiveEditOutcomeKind::{Refused, Rendered};
        for ending in ["success", "refusal", "escape"] {
            let (_producer, mut eng, oil, mut ts) = r4_wet_live_engine();
            let last_good = eng.live_edit.editable.as_ref().unwrap().last_good_revision.identity();
            eng.backend_mut().defer_live_outcomes = true;
            oil_value(&mut eng, &oil, 340.0);
            let split = split_until_final_sent(&mut eng, &mut ts, &mut Vec::new());
            eng.backend_mut().packets.clear();
            let stale = layer_render::LiveEditOutcome { receipt: layer_render::LiveEditReceipt { ordinal: split.ordinal + 1, ..split.receipt() }, kind: Rendered };
            eng.backend_mut().live_edit_outcomes.push_back(stale);
            let mut panned = eng.view();
            panned.document_to_surface[4] += 11.0;
            eng.set_view(panned, ViewTransform::IDENTITY);
            for _ in 0..3 {
                ts += 16_000_000;
                render_live_frame(&mut eng, ts);
            }
            let packets = std::mem::take(&mut eng.backend_mut().packets);
            assert!(!packets.is_empty() && packets.iter().all(|&(live, _, dabs)| live == Some(split) && dabs == 0), "{ending}: packets over the final slice repeat its tag: {packets:?}");
            assert!(eng.backend().restored_rasters.is_empty());
            assert!(eng.live_edit.split.as_ref().is_some_and(|s| s.final_sent && s.frame == split), "{ending}: only the split's own reply ends it");
            match ending {
                "success" => eng.backend_mut().live_edit_outcomes.push_back(split.outcome(Rendered)),
                "refusal" => eng.backend_mut().live_edit_outcomes.push_back(split.outcome(Refused)),
                _ => eng.cancel_live_edit_preview(None),
            }
            panned.document_to_surface[4] += 11.0;
            eng.set_view(panned, ViewTransform::IDENTITY);
            ts += 16_000_000;
            render_live_frame(&mut eng, ts);
            let packets = std::mem::take(&mut eng.backend_mut().packets);
            if ending == "success" {
                assert!(eng.live_edit.split.is_none() && !eng.live_edit.repair_debt);
                assert_eq!(eng.live_edit.active_preview.as_ref().map(|p| (p.attempt, p.needs_submit)), Some((split.attempt, false)));
                assert!(packets.iter().all(|&(live, _, dabs)| live.map(|l| l.receipt()) == Some(split.receipt()) && dabs == 0), "the finished split repeats without redrawing: {packets:?}");
            } else {
                assert_eq!(packets.first().and_then(|p| p.0).map(|l| l.mode), Some(layer_render::LiveEditFrameMode::Restore), "{ending}: {packets:?}");
                assert!(eng.live_edit.split.is_none() && eng.backend().restored_rasters.iter().any(|&(_, id)| id == last_good) == (packets.len() == 1));
            }
        }
    }

    #[test]
    fn live_edit_failed_split_with_a_building_successor_shows_last_good_until_the_successor_draws() {
        use layer_render::LiveEditOutcomeKind::{Deferred, Refused};
        for (when, kind) in [("early", Deferred), ("early", Refused), ("final", Deferred), ("final", Refused)] {
            let (_producer, mut eng, oil, mut ts) = r4_wet_live_engine();
            let last_good = eng.live_edit.editable.as_ref().unwrap().last_good_revision.identity();
            eng.backend_mut().defer_live_outcomes = true;
            oil_value(&mut eng, &oil, 512.0);
            pump_live_edit_dabs(&mut eng);
            eng.render_frame_at(ts).unwrap();
            let split = if when == "final" { split_until_final_sent(&mut eng, &mut ts, &mut Vec::new()) } else { eng.live_edit.split.as_ref().unwrap().frame };
            oil_value(&mut eng, &oil, 300.0);
            eng.backend_mut().packets.clear();
            eng.backend_mut().live_edit_outcomes.push_back(split.outcome(kind));
            eng.backend_mut().defer_live_outcomes = false;
            ts += 16_000_000;
            eng.render_frame_at(ts).unwrap();
            assert_eq!(eng.backend().packets.first().and_then(|p| p.0).map(|l| l.mode), Some(layer_render::LiveEditFrameMode::Restore), "{when} {kind:?}: {:?}", eng.backend().packets);
            assert!(eng.backend().restored_rasters.iter().any(|&(_, id)| id == last_good));
            let mut drawn = Vec::new();
            for _ in 0..120 {
                ts += 16_000_000;
                render_live_frame(&mut eng, ts);
                drawn.extend(eng.backend().styles.last().map(|style| style.diameter));
            }
            let first_preview = eng.backend().packets.iter().find_map(|p| p.0.filter(|l| l.mode == layer_render::LiveEditFrameMode::Preview));
            assert!(first_preview.is_some_and(|l| l.carried_before && l.attempt > split.attempt), "{when} {kind:?}: the successor carries before again: {first_preview:?}");
            assert_eq!(drawn.last(), Some(&300.0), "{when} {kind:?}");
            assert!(eng.live_edit.split.is_none() && !eng.live_edit_work_pending());
        }
    }

    #[test]
    fn live_edit_split_slice_that_fails_to_submit_hands_over_to_the_waiting_value() {
        let (_producer, mut eng, oil, mut ts) = r4_wet_live_engine();
        eng.backend_mut().defer_live_outcomes = true;
        oil_value(&mut eng, &oil, 340.0);
        pump_live_edit_dabs(&mut eng);
        eng.render_frame_at(ts).unwrap();
        assert!(eng.live_edit.split.is_some());
        oil_value(&mut eng, &oil, 110.0);
        eng.backend_mut().fail_submit = true;
        ts += 16_000_000;
        assert!(eng.render_frame_at(ts).is_err());
        (eng.backend_mut().fail_submit, eng.backend_mut().defer_live_outcomes) = (false, false);
        let mut drawn = Vec::new();
        for _ in 0..120 {
            ts += 16_000_000;
            render_live_frame(&mut eng, ts);
            drawn.extend(eng.backend().styles.last().map(|style| style.diameter));
        }
        assert_eq!(drawn.last(), Some(&110.0), "{drawn:?}");
        assert!(eng.live_edit.split.is_none() && !eng.live_edit_work_pending());
    }

    #[test]
    fn live_edit_dab_job_alone_is_not_canvas_work() {
        let (mut producer, mut eng) = live_test_engine();
        eng.set_brush(layer_core::default_brush(DefaultBrushPreset::Paintbrush)).unwrap();
        draw_simple_stamp_stroke(&mut producer, &mut eng, 1, 64.0);
        render_live_frame(&mut eng, 10_000_000);
        eng.poll_stamp_publication().unwrap();
        let mut brush = eng.configured_brush().clone();
        brush.diameter = 20.0;
        assert_eq!(eng.preview_last_stroke(1, crate::LiveBrushEdit::replace(brush)), crate::LiveEditSubmitResult::Accepted);
        assert!(eng.live_edit.pending_dab_job.is_some() && !eng.live_edit.has_work_to_submit());
        let job = eng.take_live_edit_dab_job().unwrap();
        assert!(!eng.live_edit.has_work_to_submit());
        let id = job.id;
        let output = job.run();
        eng.complete_live_edit_dab_job(id, output);
        assert!(eng.live_edit.has_work_to_submit());
    }

    #[test]
    fn live_edit_deferred_split_slice_withdraws_its_tail_and_restarts_from_the_first_slice() {
        let (_producer, mut eng, oil, ts) = r4_wet_live_engine();
        let target = eng.live_edit.editable.as_ref().unwrap().target;
        eng.backend_mut().defer_live_outcomes = true;
        oil_value(&mut eng, &oil, 512.0);
        pump_live_edit_dabs(&mut eng);
        eng.render_frame_at(ts).unwrap();
        let split = eng.live_edit.split.as_ref().unwrap().frame;
        assert!(eng.pending_frame.is_some());
        eng.backend_mut().cancelled_stamps.clear();
        eng.backend_mut().submitted_live_frames.clear();
        eng.backend_mut().live_edit_outcomes.push_back(split.outcome(layer_render::LiveEditOutcomeKind::Deferred));
        eng.render_frame_at(ts + 16_000_000).unwrap();
        assert!(eng.backend().cancelled_stamps.contains(&(target, split.attempt)));
        let frames = &eng.backend().submitted_live_frames;
        assert!(!frames.is_empty() && frames.iter().all(|f| f.attempt > split.attempt && f.candidate == split.candidate));
        assert!(frames[0].sub_range.is_none_or(|range| range.is_first), "the retry starts again from its first slice");
        assert!(eng.live_edit.repair_debt);
    }

    #[test]
    fn live_edit_settle_after_an_abandoned_split_restores_last_good_when_it_fails() {
        let (_producer, mut eng, oil, ts) = r4_wet_live_engine();
        let last_good = eng.live_edit.editable.as_ref().unwrap().last_good_revision.identity();
        eng.backend_mut().defer_live_outcomes = true;
        oil_value(&mut eng, &oil, 512.0);
        pump_live_edit_dabs(&mut eng);
        eng.render_frame_at(ts).unwrap();
        let split = eng.live_edit.split.as_ref().unwrap().frame;
        oil_value(&mut eng, &oil, 110.0);
        eng.backend_mut().live_edit_outcomes.push_back(split.outcome(layer_render::LiveEditOutcomeKind::Deferred));
        eng.poll_live_edit_outcomes();
        assert!(eng.live_edit.repair_debt && eng.live_edit.pending_restore.is_none() && eng.live_edit.split.is_none());
        let mut settled = oil.clone();
        settled.diameter = 110.0;
        assert_eq!(eng.settle_last_stroke(crate::LiveBrushEdit::replace(settled)), crate::LiveEditSubmitResult::Accepted);
        pump_live_edit_dabs(&mut eng);
        eng.backend_mut().fail_submit = true;
        assert!(eng.render_frame_at(ts + 32_000_000).is_err());
        eng.backend_mut().fail_submit = false;
        eng.backend_mut().submitted_live_frames.clear();
        eng.render_frame_at(ts + 48_000_000).unwrap();
        assert_eq!(eng.backend().submitted_live_frames.last().map(|f| f.mode), Some(layer_render::LiveEditFrameMode::Restore));
        assert!(eng.backend().restored_rasters.iter().any(|&(_, id)| id == last_good));
    }

    fn live_restores(eng: &CanvasEngine<RecordingRenderer>) -> usize {
        eng.backend().packets.iter().filter(|p| p.0.is_some_and(|l| l.mode == layer_render::LiveEditFrameMode::Restore)).count()
    }

    #[test]
    fn live_edit_unfed_release_over_a_split_restores_before_once() {
        let (_producer, mut eng, oil, mut ts) = r4_wet_live_engine();
        oil_value(&mut eng, &oil, 340.0);
        pump_live_edit_dabs(&mut eng);
        eng.render_frame_at(ts).unwrap();
        assert!(eng.live_edit.split.is_some());
        let mut released = oil.clone();
        (released.diameter, released.opacity) = (112.0, 0.0);
        assert_eq!(eng.settle_last_stroke(crate::LiveBrushEdit::replace(released)), crate::LiveEditSubmitResult::Accepted);
        pump_live_edit_dabs(&mut eng);
        eng.backend_mut().packets.clear();
        for _ in 0..16 {
            ts += 16_000_000;
            render_live_frame(&mut eng, ts);
        }
        assert!(matches!(eng.frame_demand(), layer_render::FrameDemand::Wait));
        assert_eq!(live_restores(&eng), 1, "{:?}", eng.backend().packets);
    }

    #[test]
    fn live_edit_repair_after_invalidation_leaves_the_next_contact_alone() {
        let (mut producer, mut eng, oil, mut ts) = r4_wet_live_engine();
        oil_value(&mut eng, &oil, 340.0);
        pump_live_edit_dabs(&mut eng);
        eng.render_frame_at(ts).unwrap();
        let mut released = oil.clone();
        released.diameter = 112.0;
        assert_eq!(eng.settle_last_stroke(crate::LiveBrushEdit::replace(released)), crate::LiveEditSubmitResult::Accepted);
        let job = eng.take_live_edit_dab_job().expect("the release builds off the canvas");
        eng.invalidate_live_edit();
        eng.backend_mut().packets.clear();
        for _ in 0..8 {
            ts += 16_000_000;
            eng.render_frame_at(ts).unwrap();
        }
        assert_eq!(live_restores(&eng), 1, "the invalidated edit repairs last good: {:?}", eng.backend().packets);
        let id = job.id;
        eng.complete_live_edit_dab_job(id, job.run());
        eng.backend_mut().packets.clear();
        eng.set_live_contact(Some(crate::LiveContactMetadata {
            preset_id: DefaultBrushPreset::HogFlat as u32,
            contact_generation: 2,
            primary_color_linear: oil.color_rgba_linear,
        }));
        for i in 0..=4u64 {
            let phase = if i == 0 { PenPhase::Down } else if i == 4 { PenPhase::Up } else { PenPhase::Move };
            let mut ev = event(100 + i, phase, 600.0 + i as f32 * 30.0);
            ev.surface_position.y = 200.0;
            ev.timestamp_ns = ts;
            producer.push(ev).unwrap();
            eng.capture_queued_contact(ev);
            ts += 10_000_000;
        }
        for _ in 0..16 {
            ts += 16_000_000;
            render_live_frame(&mut eng, ts);
            let _ = eng.poll_stamp_publication().unwrap();
        }
        assert!(!eng.backend().packets.is_empty());
        assert_eq!(live_restores(&eng), 0, "{:?}", eng.backend().packets);
    }

    #[test]
    fn live_edit_ids_stay_monotone_across_an_idle_document_replacement() {
        let preview = |producer: &mut crate::InputProducer<PenEvent>, eng: &mut CanvasEngine<RecordingRenderer>, seq: u64, ts: u64| {
            draw_simple_stamp_stroke(producer, eng, seq, 64.0);
            render_live_frame(eng, ts);
            eng.poll_stamp_publication().unwrap();
            let mut brush = eng.configured_brush().clone();
            brush.diameter = 40.0;
            assert_eq!(eng.preview_last_stroke(1, crate::LiveBrushEdit::replace(brush)), crate::LiveEditSubmitResult::Accepted);
            render_live_frame(eng, ts + 16_000_000);
            *eng.backend().submitted_live_frames.last().unwrap()
        };
        let (mut producer, mut eng) = live_test_engine();
        let first = preview(&mut producer, &mut eng, 1, 10_000_000);
        let document = eng.document().clone();
        eng.replace_document_idle(document);
        let second = preview(&mut producer, &mut eng, 100, 100_000_000);
        assert!(second.attempt > first.attempt && second.candidate > first.candidate && second.scene > first.scene, "{first:?} then {second:?}");
    }

    fn dry_edit_with_late_replies(preset: DefaultBrushPreset) -> (crate::InputProducer<PenEvent>, CanvasEngine<RecordingRenderer>) {
        let (mut producer, mut eng) = live_test_engine();
        eng.set_brush(layer_core::default_brush(preset)).unwrap();
        draw_simple_stamp_stroke(&mut producer, &mut eng, 1, 64.0);
        render_live_frame(&mut eng, 10_000_000);
        eng.poll_stamp_publication().unwrap();
        assert!(matches!(eng.live_edit_status(), crate::LiveEditStatus::Ready { .. }), "{preset:?}");
        eng.backend_mut().defer_live_outcomes = true;
        (producer, eng)
    }

    #[test]
    fn live_edit_slider_moves_with_late_replies_draw_each_value_once_and_restore_the_base_only_until_its_first_reply() {
        for preset in [DefaultBrushPreset::GPen, DefaultBrushPreset::Paintbrush] {
            for lag in [1usize, 2] {
                let (_producer, mut eng) = dry_edit_with_late_replies(preset);
                let mut brush = eng.configured_brush().clone();
                let (frames, previews, mut ts, mut restores) = (eng.metrics().frames, eng.backend().live_preview_frame_pairs.len(), 20_000_000u64, 0);
                for value in 0..40u16 {
                    brush.diameter = 19.0 + f32::from(value);
                    assert_eq!(eng.preview_last_stroke(1, crate::LiveBrushEdit::replace(brush.clone())), crate::LiveEditSubmitResult::Accepted);
                    pump_live_edit_dabs(&mut eng);
                    let sent = &eng.backend().submitted_live_frames;
                    if let Some(shown) = sent.len().checked_sub(lag).map(|i| sent[i]) {
                        eng.backend_mut().live_edit_outcomes.push_back(shown.outcome(layer_render::LiveEditOutcomeKind::Rendered));
                    }
                    eng.render_frame_at(ts).unwrap();
                    restores += usize::from(!eng.backend().restored_rasters.is_empty());
                    ts += 16_000_000;
                }
                let shown: std::collections::BTreeSet<_> = eng.backend().live_preview_frame_pairs[previews..].iter().map(|p| p.0).collect();
                assert_eq!(eng.metrics().frames - frames, 40, "{preset:?} lag {lag}");
                assert_eq!(shown.len(), 40, "{preset:?} lag {lag}: each value reaches the canvas once, in the frame after it");
                assert_eq!(restores, lag, "{preset:?} lag {lag}: before-stroke restores, as on main");
            }
        }
    }

    #[test]
    fn live_edit_late_reply_confirms_only_a_base_it_carried_in_the_current_scene() {
        let value = |eng: &mut CanvasEngine<RecordingRenderer>, diameter: f32| {
            let mut brush = eng.configured_brush().clone();
            brush.diameter = diameter;
            assert_eq!(eng.preview_last_stroke(1, crate::LiveBrushEdit::replace(brush)), crate::LiveEditSubmitResult::Accepted);
            pump_live_edit_dabs(eng);
        };
        let frame = |eng: &mut CanvasEngine<RecordingRenderer>, ts: u64| {
            eng.render_frame_at(ts).unwrap();
            !eng.backend().restored_rasters.is_empty()
        };
        for boundary in ["replacement", "uncarried", "escape", "refusal"] {
            let (_producer, mut eng) = dry_edit_with_late_replies(DefaultBrushPreset::Paintbrush);
            value(&mut eng, 30.0);
            assert!(frame(&mut eng, 20_000_000), "{boundary}: the first value restores the base");
            let base = *eng.backend().submitted_live_frames.last().unwrap();
            value(&mut eng, 34.0);
            assert!(frame(&mut eng, 36_000_000), "{boundary}: the base is not confirmed yet");
            let latest = *eng.backend().submitted_live_frames.last().unwrap();
            let mut reply = base.outcome(layer_render::LiveEditOutcomeKind::Rendered);
            match boundary {
                "uncarried" => reply.receipt.carried_before = false,
                "escape" => eng.cancel_live_edit_preview(Some(1)),
                "refusal" => eng.backend_mut().live_edit_outcomes.push_back(latest.outcome(layer_render::LiveEditOutcomeKind::Refused)),
                _ => {}
            }
            if matches!(boundary, "escape" | "refusal") {
                eng.poll_live_edit_outcomes();
                frame(&mut eng, 52_000_000);
                value(&mut eng, 38.0);
                assert!(frame(&mut eng, 68_000_000), "{boundary}: the next value restores the base in a new scene");
            }
            eng.backend_mut().live_edit_outcomes.push_back(reply);
            eng.poll_live_edit_outcomes();
            if boundary == "replacement" {
                assert!(eng.live_edit.base_confirmed(), "the base attempt's reply confirms the shared base");
                assert!(eng.live_edit.active_preview.as_ref().unwrap().prepared.is_some(), "only its own reply completes the shown value");
                continue;
            }
            assert!(!eng.live_edit.base_confirmed(), "{boundary}: the reply confirms nothing");
            value(&mut eng, 42.0);
            assert!(frame(&mut eng, 84_000_000), "{boundary}: the next value still restores the base");
        }
    }

    #[test]
    fn paint_grant_ordinary_keeps_underfilled_sample_guard() {
        let mut ordinary = frame_steps::PaintGrant::default();
        ordinary.cells = 16 << 20;
        ordinary.observe(1 << 20, 120.0);
        assert_eq!(ordinary.cells, 16 << 20);

        let mut preview = frame_steps::PaintGrant::live_preview();
        let before = preview.cells;
        preview.observe(64 << 10, 12.0);
        assert!(preview.cells < before);
    }

    #[test]
    fn uncurved_strokes_leave_guided_off_and_keep_one_point_per_event() {
        use layer_core::{InputFilter, Ruler, RulerGeometry};
        let run = |brush: BrushSnapshot, ruler: Option<RulerGeometry>| {
            let (mut producer, mut eng) = engine("uncurved", 256, 256);
            eng.set_brush(brush).unwrap();
            if let Some(geom) = ruler {
                let r = Ruler::new(layer_core::authored::PortableId::from_bytes([7; 16]), geom);
                eng.apply_edit(rulers_edit(eng.document(), vec![r])).unwrap();
                eng.set_ruler_snapping(Some(12.));
            }
            for i in 0..=16 {
                let t = i as f32 / 16.;
                let phase = if i == 0 { PenPhase::Down } else if i == 16 { PenPhase::Up } else { PenPhase::Move };
                let mut ev = event(i as u64 + 1, phase, 24. + 180. * t);
                ev.surface_position.y = 120. + 24. * (t * std::f32::consts::PI).sin();
                ev.pressure = 0.25 + 0.65 * (t * std::f32::consts::PI).sin();
                ev.timestamp_ns = (i as u64 + 1) * 8_000_000;
                producer.push(ev).unwrap();
                eng.render_frame().unwrap();
            }
            let stroke = eng.completed_stroke.as_ref().unwrap();
            assert!(!stroke.ordered_context.expect("context set").guided);
            assert_eq!(stroke.points.len(), 17);
        };
        let mut stamp = default_brush(DefaultBrushPreset::Airbrush);
        stamp.stabilization.filter = InputFilter::Causal;
        stamp.stabilization.strength = 0.5;
        let mut ordered = default_brush(DefaultBrushPreset::Monoline);
        ordered.stabilization.filter = InputFilter::Ordered;
        ordered.stabilization.strength = 0.5;
        let mut tapered = default_brush(DefaultBrushPreset::GPen);
        tapered.taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [5., 5.], ..Default::default() };
        let line = RulerGeometry::Straight { start: Point { x: 20., y: 120. }, end: Point { x: 220., y: 120. }, parallel: false };
        for (brush, ruler) in [
            (stamp, None),
            (ordered, None),
            (default_brush(DefaultBrushPreset::Pencil), None),
            (default_brush(DefaultBrushPreset::BristleDab), None),
            (default_brush(DefaultBrushPreset::WetWatercolor), None),
            (tapered, None),
            (default_brush(DefaultBrushPreset::GPen), Some(line)),
        ] {
            run(brush, ruler);
        }
    }

    #[test]
    fn curved_strokes_follow_oval_and_fisheye_across_engines_zooms_turns_speed_and_prediction() {
        use layer_core::{Affine, GuideCurve, InputFilter, Ruler, RulerConstraint, RulerGeometry};

        let dist_to_curve = |curve: GuideCurve, p: Point| curve.at(curve.follow(None, p)).distance(p);

        let engines = |name: &str| -> BrushSnapshot {
            let mut b = match name {
                "causal" => {
                    let mut b = default_brush(DefaultBrushPreset::Airbrush);
                    b.stabilization.filter = InputFilter::Causal;
                    b
                }
                "ordered" => {
                    let mut b = default_brush(DefaultBrushPreset::Monoline);
                    b.stabilization.filter = InputFilter::Ordered;
                    b
                }
                "dry" => default_brush(DefaultBrushPreset::Pencil),
                "wet" => default_brush(DefaultBrushPreset::BristleDab),
                "watercolor" => default_brush(DefaultBrushPreset::WetWatercolor),
                _ => unreachable!(),
            };
            b.stabilization.strength = 1.0;
            b.path.jitter_along = 0.;
            b.path.jitter_across = 0.;
            b.diameter = 12.0;
            b
        };

        let oval_curve = GuideCurve::Ellipse {
            center: Point { x: 256., y: 256. },
            axis_a: Point { x: 180., y: 0. },
            axis_b: Point { x: 0., y: 100. },
        };
        let fish_curve = GuideCurve::fisheye(
            Affine::translation(Point { x: 256., y: 256. }),
            Point::default(),
            200.,
            1.0,
            Point { x: 0., y: 90. },
            Point { x: 1., y: 0. },
        )
        .unwrap();

        for zoom in [0.1f32, 1.0, 64.0] {
            let bar = (0.25 / zoom).max(0.25);
            for kind in ["causal", "ordered", "dry", "wet", "watercolor"] {
                for (label, curve, range) in [
                    ("oval", oval_curve, (0.0f64, 2.2f64)),
                    ("fisheye", fish_curve, (-1.1f64, 1.1f64)),
                ] {
                    let (mut producer, mut eng) = engine("curved", 512, 512);
                    let base_view = eng.view();
                    eng.set_view(
                        ViewState { document_to_surface: [zoom, 0., 0., zoom, 0., 0.], ..base_view },
                        ViewTransform { revision: 1, surface_to_document: [1. / zoom, 0., 0., 1. / zoom, 0., 0.] },
                    );
                    eng.set_brush(engines(kind)).unwrap();
                    let start_doc = curve.at(range.0);
                    eng.set_ruler_override(
                        1,
                        RulerConstraint::curved(start_doc, curve, Some(range.0)),
                    );
                    for i in 0..=14 {
                        let u = i as f64 / 14.;
                        let t = range.0 + (range.1 - range.0) * u;
                        let doc_p = curve.at(t);
                        let phase = if i == 0 { PenPhase::Down } else if i == 14 { PenPhase::Up } else { PenPhase::Move };
                        let mut ev = event(i as u64 + 1, phase, doc_p.x * zoom);
                        ev.view_revision = 1;
                        ev.surface_position = Point { x: doc_p.x * zoom, y: doc_p.y * zoom };
                        ev.pressure = 0.7;
                        ev.timestamp_ns = (i as u64 + 1) * 8_000_000;
                        producer.push(ev).unwrap();
                        eng.render_frame().unwrap();
                    }
                    assert!(!eng.backend.persistent.is_empty(), "{kind}/{label}@{zoom}");
                    for dab in &eng.backend.persistent {
                        let err = dist_to_curve(curve, dab.center);
                        assert!(err <= bar, "{kind}/{label}@{zoom}: dab err {err} > {bar}");
                    }
                }
            }
        }

        let (mut producer, mut eng) = engine("turns", 512, 512);
        let mut brush = engines("ordered");
        brush.diameter = 10.;
        eng.set_brush(brush).unwrap();
        let oval_geom = RulerGeometry::Ellipse {
            center: Point { x: 256., y: 256. },
            axis_a: Point { x: 150., y: 0. },
            axis_b: Point { x: 0., y: 90. },
            rings: false,
            wall_center: None,
        };
        let oval = GuideCurve::Ellipse { center: Point { x: 256., y: 256. }, axis_a: Point { x: 150., y: 0. }, axis_b: Point { x: 0., y: 90. } };
        eng.apply_edit(rulers_edit(eng.document(), vec![Ruler::new(layer_core::authored::PortableId::from_bytes([2; 16]), oval_geom)])).unwrap();
        eng.set_ruler_snapping(Some(12.));
        let steps = 80u32;
        for i in 0..=steps {
            let ang = f64::from(i) * (2.2 * std::f64::consts::TAU / f64::from(steps));
            let pos = oval.at(ang);
            let phase = if i == 0 { PenPhase::Down } else if i == steps { PenPhase::Up } else { PenPhase::Move };
            let mut ev = event(u64::from(i) + 1, phase, pos.x);
            ev.surface_position = pos;
            ev.timestamp_ns = (u64::from(i) + 1) * 6_000_000;
            producer.push(ev).unwrap();
            eng.render_frame().unwrap();
        }
        let real = &eng.completed_stroke.as_ref().unwrap().points;
        assert!(real.len() > 80);
        for w in real.windows(2) {
            assert!(w[0].position.distance(w[1].position) < 40., "no jump across two turns");
            assert!(dist_to_curve(oval, w[1].position) <= 0.25);
        }

        let (mut producer, mut eng) = engine("thin-cross", 512, 512);
        eng.set_brush(engines("ordered")).unwrap();
        let thin = GuideCurve::Ellipse { center: Point { x: 256., y: 256. }, axis_a: Point { x: 100., y: 0. }, axis_b: Point { x: 0., y: 1. } };
        eng.set_ruler_override(1, RulerConstraint::curved(Point { x: 256., y: 257. }, thin, Some(std::f64::consts::FRAC_PI_2)));
        for (seq, (phase, x, y)) in [
            (PenPhase::Down, 256., 257.),
            (PenPhase::Move, 256., 255.),
            (PenPhase::Move, 280., 255.),
            (PenPhase::Up, 300., 255.),
        ].into_iter().enumerate() {
            let mut ev = event(seq as u64 + 1, phase, x);
            ev.surface_position = Point { x, y };
            ev.timestamp_ns = (seq as u64 + 1) * 8_000_000;
            producer.push(ev).unwrap();
            eng.render_frame().unwrap();
        }
        for dab in &eng.backend.persistent {
            assert!(dab.center.y >= 256. - 0.1, "crossing center of 100x1 oval stays on near side: {:?}", dab.center);
            assert!(dist_to_curve(thin, dab.center) <= 0.25);
        }

        let (mut producer, mut eng) = engine("fast-pred", 512, 512);
        eng.set_brush(engines("ordered")).unwrap();
        eng.set_ruler_override(1, RulerConstraint::curved(oval.at(0.), oval, Some(0.)));
        for i in 0..8u32 {
            let ang = f64::from(i) * 0.28;
            let pos = oval.at(ang);
            let mut ev = event(u64::from(i) + 1, if i == 0 { PenPhase::Down } else { PenPhase::Move }, pos.x);
            ev.surface_position = pos;
            ev.timestamp_ns = (u64::from(i) + 1) * 4_000_000;
            producer.push(ev).unwrap();
            eng.render_frame().unwrap();
        }
        let mut pred = event(9, PenPhase::Move, oval.at(2.5).x);
        pred.surface_position = oval.at(2.5);
        pred.flags = SampleFlags::PREDICTED;
        pred.timestamp_ns = 36_000_000;
        producer.push(pred).unwrap();
        eng.render_frame().unwrap();
        assert!(!eng.backend.preview.is_empty());
        for dab in &eng.backend.preview {
            assert!(dist_to_curve(oval, dab.center) <= 0.25, "predicted tip off curve: {:?}", dab.center);
        }
        let mut up = event(10, PenPhase::Up, oval.at(2.5).x);
        up.surface_position = oval.at(2.5);
        up.timestamp_ns = 36_000_000;
        producer.push(up).unwrap();
        eng.render_frame().unwrap();
        for dab in &eng.backend.persistent {
            assert!(dist_to_curve(oval, dab.center) <= 0.25, "5000 px/s off curve: {:?}", dab.center);
        }

        let (mut producer, mut eng) = engine("engine-pred", 512, 512);
        eng.set_brush(engines("ordered")).unwrap();
        eng.set_instant_feedback(InstantFeedbackConfig { use_platform_prediction: false, ..Default::default() }).unwrap();
        eng.set_ruler_override(1, RulerConstraint::curved(oval.at(0.), oval, Some(0.)));
        for i in 0..8u32 {
            let ang = f64::from(i) * 0.2;
            let pos = oval.at(ang);
            let mut ev = event(u64::from(i) + 1, if i == 0 { PenPhase::Down } else { PenPhase::Move }, pos.x);
            ev.surface_position = pos;
            ev.timestamp_ns = (u64::from(i) + 1) * 4_000_000;
            producer.push(ev).unwrap();
            eng.render_frame_at(ev.timestamp_ns).unwrap();
        }
        assert!(!eng.backend.preview.is_empty());
        for dab in &eng.backend.preview {
            assert!(dist_to_curve(oval, dab.center) <= 0.25, "engine extrapolated tip off curve: {:?}", dab.center);
        }

        let (mut producer, mut eng) = engine("taper-ext", 512, 512);
        let mut classic = default_brush(DefaultBrushPreset::GPen);
        classic.stabilization.filter = InputFilter::Causal;
        classic.stabilization.strength = 1.0;
        classic.taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [5., 5.], ..Default::default() };
        eng.set_brush(classic).unwrap();
        eng.set_ruler_override(1, RulerConstraint::curved(oval.at(0.), oval, Some(0.)));
        for i in 0..=16u32 {
            let ang = f64::from(i) * (1.8 / 16.);
            let pos = oval.at(ang);
            let mut ev = event(u64::from(i) + 1, if i == 0 { PenPhase::Down } else if i == 16 { PenPhase::Up } else { PenPhase::Move }, pos.x);
            ev.surface_position = pos;
            ev.timestamp_ns = (u64::from(i) + 1) * 8_000_000;
            producer.push(ev).unwrap();
            eng.render_frame().unwrap();
        }
        let max_taper_err = eng.backend.persistent.iter().map(|d| dist_to_curve(oval, d.center)).fold(0.0f32, f32::max);
        assert!(max_taper_err <= 1.0, "classic taper extension left oval by {max_taper_err} px");
    }

    #[test]
    fn curved_stroke_correction_refills_both_sides_without_moving_and_rebuilds_equally() {
        use layer_core::{GuideCurve, RulerConstraint};
        let oval = GuideCurve::Ellipse { center: Point { x: 256., y: 256. }, axis_a: Point { x: 180., y: 0. }, axis_b: Point { x: 0., y: 120. } };

        let (mut producer, mut eng) = engine("curve-correct", 512, 512);
        let mut brush = default_brush(DefaultBrushPreset::GPen);
        brush.stabilization.strength = 1.0;
        eng.set_brush(brush.clone()).unwrap();
        eng.set_ruler_override(1, RulerConstraint::curved(oval.at(0.), oval, Some(0.)));

        let mut down = event(1, PenPhase::Down, oval.at(0.).x);
        down.surface_position = oval.at(0.);
        down.pressure = 0.2;
        down.timestamp_ns = 1_000_000;
        producer.push(down).unwrap();

        let mut est = event(2, PenPhase::Move, oval.at(0.6).x);
        est.surface_position = oval.at(0.6);
        est.pressure = 0.2;
        est.flags = SampleFlags::ESTIMATED;
        est.timestamp_ns = 5_000_000;
        producer.push(est).unwrap();

        let mut next = event(3, PenPhase::Move, oval.at(1.2).x);
        next.surface_position = oval.at(1.2);
        next.pressure = 0.2;
        next.timestamp_ns = 5_000_000;
        producer.push(next).unwrap();
        eng.render_frame().unwrap();

        let before: Vec<_> = eng.builder.real_points().to_vec();
        assert!(before.len() > 5, "wide oval spans must emit filled points on both sides");
        let mid_idx = before.iter().position(|p| p.position.distance(oval.at(0.6)) < 1e-2).unwrap();
        assert!(mid_idx > 1 && mid_idx + 1 < before.len());

        let mut corr = est;
        corr.pressure = 0.95;
        corr.flags = SampleFlags::CORRECTION;
        corr.surface_position = Point { x: 10., y: 10. };
        let dabs_before = eng.backend.preview.clone();
        producer.push(corr).unwrap();
        eng.render_frame().unwrap();
        let dabs_after = eng.backend.preview.clone();
        let max_radius = |dabs: &[Dab]| dabs.iter().map(|d| d.radii[0]).fold(0.0f32, f32::max);
        assert!(max_radius(&dabs_after) > max_radius(&dabs_before) + 0.5, "correction grows dab width between points");

        let after: Vec<_> = eng.builder.real_points().to_vec();
        assert_eq!(after.len(), before.len());
        for (a, b) in after.iter().zip(&before) {
            assert_eq!(a.position, b.position, "correction keeps every curve position");
        }
        assert!(after[mid_idx - 1].pressure > before[mid_idx - 1].pressure + 0.1, "left filled neighbor updated");
        assert!(after[mid_idx + 1].pressure > before[mid_idx + 1].pressure + 0.1, "right filled neighbor updated");

        let mut up = event(4, PenPhase::Up, oval.at(1.5).x);
        up.surface_position = oval.at(1.5);
        up.pressure = 0.5;
        up.timestamp_ns = 12_000_000;
        producer.push(up).unwrap();
        eng.render_frame().unwrap();

        let live_dabs = eng.backend.persistent.clone();
        let stroke = eng.completed_stroke.as_ref().unwrap().clone();
        let mut rebuilt = Vec::new();
        DabGenerator::generate(&stroke, eng.document().composition().color.space, &mut rebuilt);
        assert_eq!(live_dabs, rebuilt, "rebuild matches live curved stroke");

        let mut live_edit_dabs = Vec::new();
        let editable = eng.live_edit.editable.as_ref().unwrap();
        let (resolved_brush, _) = crate::live_edit::resolve_live_brush_and_style(&eng.backend, eng.document(), editable, &brush).unwrap();
        let mut live_gen = DabGenerator::new(eng.document().composition().color.space);
        live_gen.reset_for_stroke_with_context(editable.seed_stroke_id, &resolved_brush, stroke.ordered_context.unwrap());
        live_gen.set_barrel_twist(stroke.barrel_twist);
        live_gen.append_points(&stroke.points, &resolved_brush, true, &mut live_edit_dabs);
        live_gen.finish(&resolved_brush, &mut live_edit_dabs);
        live_gen.drain_second(&mut live_edit_dabs);
        assert_eq!(live_dabs, live_edit_dabs, "live edit matches live curved stroke");

        let (mut r_in, mut r_eng) = engine_with(RecordingRenderer::default(), retouch_document(), view(64, 64), TRANSFORM);
        r_eng.apply_edit(references(r_eng.document(), [photo_handle()].into())).unwrap();
        r_eng.set_retouch(Some(RetouchSource::References));
        let mut r_brush = default_brush(DefaultBrushPreset::GPen);
        r_brush.stabilization.strength = 1.0;
        r_eng.set_brush(r_brush).unwrap();
        r_eng.render_frame().unwrap();
        let small_oval = GuideCurve::Ellipse { center: Point { x: 32., y: 32. }, axis_a: Point { x: 20., y: 0. }, axis_b: Point { x: 0., y: 14. } };
        r_eng.set_ruler_override(1, RulerConstraint::curved(small_oval.at(0.), small_oval, Some(0.)));
        for (seq, (phase, ang)) in [(PenPhase::Down, 0.0), (PenPhase::Move, 0.9), (PenPhase::Up, 1.8)].into_iter().enumerate() {
            let pos = small_oval.at(ang);
            let mut ev = event(seq as u64 + 1, phase, pos.x);
            ev.surface_position = pos;
            ev.timestamp_ns = (seq as u64 + 1) * 10_000_000;
            r_in.push(ev).unwrap();
            r_eng.render_frame().unwrap();
        }
        let retouch_live = r_eng.backend.persistent.clone();
        let retouch_id = r_eng.completed_stroke.as_ref().unwrap().id;
        r_eng.backend.persistent.clear();
        r_eng.backend_mut().retouch_misses.push(retouch_id);
        r_eng.render_frame().unwrap();
        assert_eq!(r_eng.backend.persistent, retouch_live, "retouch replay matches live curved stroke");

        let (_, mut vec_eng) = engine("vec-curve", 512, 512);
        let mut vbrush = default_brush(DefaultBrushPreset::GPen);
        vbrush.stabilization.strength = 1.0;
        vbrush.taper = layer_core::BrushTaper { mode: layer_core::TaperMode::Fixed, fixed_widths: [4., 4.], ..Default::default() };
        vec_eng.set_brush(vbrush).unwrap();
        vec_eng.set_ruler_override(1, RulerConstraint::curved(oval.at(0.), oval, Some(0.)));
        let mut vstroke = vec_eng.begin_vector_stroke(1, down, [0., 0.], 0.5);
        assert!(vec_eng.push_vector_stroke(&mut vstroke, est));
        assert!(vec_eng.push_vector_stroke(&mut vstroke, next));
        assert!(vec_eng.push_vector_stroke(&mut vstroke, corr));
        assert!(vec_eng.push_vector_stroke(&mut vstroke, up));
        let vsamples = vstroke.samples();
        assert!(vsamples.len() > 5);
        for &(pt, _) in &vsamples {
            let p = Point { x: pt[0] as f32, y: pt[1] as f32 };
            assert!(oval.at(oval.follow(None, p)).distance(p) <= 0.5, "vector stroke sample off oval: {pt:?}");
        }
    }

    #[test]
    fn curved_stroke_fisheye_chooses_by_page_tangent_stops_at_rim_and_is_free_outside() {
        use layer_core::{Perspective, PerspectivePreset, Ruler, RulerGeometry};
        let (mut producer, mut eng) = engine("fisheye-stroke", 512, 512);
        let mut brush = default_brush(DefaultBrushPreset::GPen);
        brush.stabilization.strength = 1.0;
        eng.set_brush(brush).unwrap();
        let page = Point { x: 512., y: 512. };
        let fish = Perspective::preset(PerspectivePreset::TwoPoint, page, None).toggle_fisheye(page);
        let fe = fish.active_fisheye().unwrap();
        let center = fish.place.map(fe.center);
        let ruler = Ruler::new(layer_core::authored::PortableId::random(), RulerGeometry::Perspective(fish));
        eng.apply_edit(eng.document().ruler_edit(vec![ruler]).unwrap()).unwrap();
        eng.set_ruler_snapping(Some(12.));

        let send = |producer: &mut InputProducer<PenEvent>, eng: &mut CanvasEngine<RecordingRenderer>, seq: u64, phase: PenPhase, pos: Point| {
            let mut ev = event(seq, phase, pos.x);
            ev.surface_position = pos;
            ev.timestamp_ns = seq * 10_000_000;
            producer.push(ev).unwrap();
            eng.render_frame().unwrap();
        };

        let start = Point { x: 256., y: 360. };
        send(&mut producer, &mut eng, 1, PenPhase::Down, start);
        let active = eng.active_ruler_constraint().unwrap();
        assert!(active.is_curved() && active.curve().is_none());
        assert!(eng.active_stroke.as_ref().unwrap().ordered_context.guided);
        send(&mut producer, &mut eng, 2, PenPhase::Move, Point { x: start.x + 3., y: start.y });
        assert!(eng.active_ruler_constraint().unwrap().curve().is_none());
        assert!(eng.builder.real_points().iter().all(|pt| pt.position.distance(start) < 1e-3), "no hook before choosing");

        send(&mut producer, &mut eng, 3, PenPhase::Move, Point { x: start.x + 60., y: start.y - 8. });
        let curve = eng.active_ruler_constraint().unwrap().curve().expect("resolved onto fisheye arc");
        assert!(eng.builder.real_points().len() > 2, "first stretch filled along curve");

        let rim_end = curve.at(curve.limit().unwrap());
        let beyond = Point { x: center.x + (rim_end.x - center.x) * 1.6, y: center.y + (rim_end.y - center.y) * 1.6 };
        send(&mut producer, &mut eng, 4, PenPhase::Move, beyond);
        let at_rim = eng.builder.real_points().last().unwrap().position;
        assert!((at_rim.distance(center) - fe.radius).abs() < 0.5, "stroke stops at rim: {at_rim:?}");
        assert!(at_rim.distance(rim_end) < 0.5);

        send(&mut producer, &mut eng, 5, PenPhase::Move, Point { x: 340., y: 340. });
        let resumed = eng.builder.real_points().last().unwrap().position;
        assert!(resumed.distance(center) < fe.radius - 10., "stroke resumes when pen comes back in");
        send(&mut producer, &mut eng, 6, PenPhase::Up, Point { x: 340., y: 340. });
        assert!(eng.backend.persistent.len() > 10);
        for dab in &eng.backend.persistent {
            let on = curve.at(curve.follow(None, dab.center));
            assert!(on.distance(dab.center) <= 0.25, "fisheye dab off curve: {:?}", dab.center);
            assert!(dab.center.distance(center) <= fe.radius + 0.5, "dab stayed inside rim");
        }

        eng.backend.persistent.clear();
        send(&mut producer, &mut eng, 10, PenPhase::Down, Point { x: 256., y: 360. });
        send(&mut producer, &mut eng, 11, PenPhase::Up, Point { x: 340., y: 350. });
        let flick = eng.completed_stroke.as_ref().unwrap();
        assert!(flick.points.len() > 2, "first stretch filled on Up too");

        eng.backend.persistent.clear();
        let outside = Point { x: 20., y: 20. };
        send(&mut producer, &mut eng, 20, PenPhase::Down, outside);
        assert!(eng.active_ruler_constraint().is_none(), "outside circle is free");
        assert!(!eng.active_stroke.as_ref().unwrap().ordered_context.guided);
        send(&mut producer, &mut eng, 21, PenPhase::Move, Point { x: 60., y: 25. });
        send(&mut producer, &mut eng, 22, PenPhase::Up, Point { x: 90., y: 30. });
        assert!(eng.backend.persistent.first().unwrap().center.distance(outside) < 1.0);

        let flat = Ruler { geometry: RulerGeometry::Perspective(fish.with_fisheye_bend(0.)), ..ruler };
        eng.apply_edit(eng.document().ruler_edit(vec![flat]).unwrap()).unwrap();
        eng.backend.persistent.clear();
        send(&mut producer, &mut eng, 30, PenPhase::Down, start);
        assert!(!eng.active_stroke.as_ref().unwrap().ordered_context.guided, "Bend 0 uses straight path");
        send(&mut producer, &mut eng, 31, PenPhase::Move, Point { x: start.x + 80., y: start.y });
        send(&mut producer, &mut eng, 32, PenPhase::Up, Point { x: start.x + 80., y: start.y });
        assert!(!eng.backend.persistent.is_empty());
    }

    #[test]
    fn corners_live_matches_lift_generate_undo_redo_and_live_edit() {
        use crate::brush::is_corner_dab;
        use layer_core::color::RgbSpace;
        use layer_core::{BrushTaper, DefaultBrushPreset, TaperMode};

        let samples: Vec<[f32; 2]> = {
            let half = 30.0f32.to_radians();
            let (d_in, d_out) = ([half.cos(), -half.sin()], [-half.cos(), -half.sin()]);
            let (v, leg, n) = ([220.0f32, 220.0f32], 120.0f32, 48usize);
            let mut pts = Vec::with_capacity(2 * n + 1);
            for i in 0..=n {
                let s = leg * (1.0 - i as f32 / n as f32);
                pts.push([v[0] - d_in[0] * s, v[1] - d_in[1] * s]);
            }
            for i in 1..=n {
                let s = leg * (i as f32 / n as f32);
                pts.push([v[0] + d_out[0] * s, v[1] + d_out[1] * s]);
            }
            pts
        };
        let make_ev = |i: usize, phase: PenPhase| {
            let mut ev = event(i as u64 + 1, phase, samples[i][0]);
            ev.surface_position = Point { x: samples[i][0], y: samples[i][1] };
            ev.pressure = 0.9;
            ev.timestamp_ns = 1_000_000_000 + (i as u64 + 1) * 4_000_000;
            ev
        };
        let make_brush = |mode: TaperMode, sharpness: f32| {
            let mut b = layer_core::default_brush(DefaultBrushPreset::GPen);
            b.diameter = 20.0;
            b.stabilization.strength = 0.0;
            b.corner_sharpness = sharpness;
            b.taper = BrushTaper { mode, ..BrushTaper::default() };
            b
        };
        let split_dabs = |dabs: &[Dab]| -> (Vec<Dab>, Vec<Dab>) { dabs.iter().copied().partition(is_corner_dab) };
        let corners_of = |dabs: &[Dab]| -> Vec<Dab> { dabs.iter().copied().filter(is_corner_dab).collect() };
        let lift_at = |brush: &BrushSnapshot, cfg: InstantFeedbackConfig, k: usize| -> Vec<Dab> {
            let (mut p, mut eng) = engine("Corner lift", 512, 512);
            eng.set_brush(brush.clone()).unwrap();
            eng.set_instant_feedback(cfg).unwrap();
            for i in 0..=k {
                let phase = if i == 0 { PenPhase::Down } else { PenPhase::Move };
                p.push(make_ev(i, phase)).unwrap();
                eng.render_frame_at(1_000_000_000 + (i as u64 + 1) * 4_000_000).unwrap();
            }
            let mut up = make_ev(k, PenPhase::Up);
            up.sequence = k as u64 + 2;
            p.push(up).unwrap();
            eng.render_frame_at(1_000_000_000 + (k as u64 + 1) * 4_000_000).unwrap();
            eng.backend().persistent.clone()
        };

        for mode in [TaperMode::Off, TaperMode::Auto, TaperMode::Fixed, TaperMode::Proportional] {
            let brush = make_brush(mode, 1.0);
            for (feedback, prediction) in [(false, false), (true, false), (true, true)] {
                let cfg = InstantFeedbackConfig {
                    enabled: feedback,
                    use_platform_prediction: false,
                    prediction_horizon_micros: if prediction { 12_000 } else { 0 },
                    ..Default::default()
                };
                let (mut producer, mut eng) = engine("Corner live", 512, 512);
                eng.set_brush(brush.clone()).unwrap();
                eng.set_instant_feedback(cfg).unwrap();
                for i in 0..samples.len() {
                    let phase = if i == 0 { PenPhase::Down } else { PenPhase::Move };
                    producer.push(make_ev(i, phase)).unwrap();
                    let ts = 1_000_000_000 + (i as u64 + 1) * 4_000_000;
                    eng.render_frame_at(ts).unwrap();
                    let mut shown = eng.backend().persistent.clone();
                    shown.extend_from_slice(&eng.backend().preview);
                    let shown_corners = corners_of(&shown);
                    assert!(shown_corners.len() <= 3, "no duplicate point mode={mode:?} fb={feedback} pred={prediction} i={i} len={}", shown_corners.len());
                    if !prediction && (i % 6 == 0 || (44..=68).contains(&i) || i + 1 == samples.len()) {
                        let lifted = lift_at(&brush, cfg, i);
                        let lifted_corners = corners_of(&lifted);
                        assert_eq!(shown_corners, lifted_corners, "shown != lift corners mode={mode:?} fb={feedback} i={i}");
                        if mode == TaperMode::Off {
                            assert_eq!(split_dabs(&shown), split_dabs(&lifted), "shown != lift dabs fb={feedback} i={i}");
                        }
                    }
                }
                let mut up = make_ev(samples.len() - 1, PenPhase::Up);
                up.sequence = samples.len() as u64 + 1;
                producer.push(up).unwrap();
                eng.render_frame_at(1_000_000_000 + samples.len() as u64 * 4_000_000).unwrap();
                let finished = eng.backend().persistent.clone();
                let completed: &Stroke = eng.completed_stroke.as_ref().unwrap();
                let mut generated = Vec::new();
                DabGenerator::generate(completed, RgbSpace::Srgb, &mut generated);
                assert_eq!(split_dabs(&finished), split_dabs(&generated), "finished != generate mode={mode:?} fb={feedback} pred={prediction}");
                assert_eq!(corners_of(&finished).len(), 3, "exact 1 corner mode={mode:?} fb={feedback} pred={prediction}");
            }
        }

        for mode in [TaperMode::Off, TaperMode::Fixed] {
            let brush = make_brush(mode, 1.0);
            let (mut producer, mut eng) = engine("Corner undo live edit", 512, 512);
            eng.set_brush(brush.clone()).unwrap();
            eng.set_instant_feedback(InstantFeedbackConfig { enabled: false, use_platform_prediction: false, ..Default::default() }).unwrap();
            eng.set_live_contact(Some(crate::LiveContactMetadata {
                preset_id: 1,
                contact_generation: 1,
                primary_color_linear: brush.color_rgba_linear,
            }));
            for i in 0..samples.len() {
                let phase = if i == 0 { PenPhase::Down } else if i + 1 == samples.len() { PenPhase::Up } else { PenPhase::Move };
                let ev = make_ev(i, phase);
                producer.push(ev).unwrap();
                eng.capture_queued_contact(ev);
            }
            let mut ts = 2_000_000_000u64;
            for _ in 0..16 {
                render_live_frame(&mut eng, ts);
                let _ = eng.poll_stamp_publication().unwrap();
                ts += 16_000_000;
                if matches!(eng.live_edit_status(), crate::LiveEditStatus::Ready { .. }) { break; }
            }
            let finished = eng.backend().persistent.clone();
            let completed: Stroke = (**eng.completed_stroke.as_ref().unwrap()).clone();
            assert_eq!(corners_of(&finished).len(), 3);

            let half_brush = make_brush(mode, 0.5);
            assert_eq!(eng.preview_last_stroke(1, crate::LiveBrushEdit::replace(half_brush.clone())), crate::LiveEditSubmitResult::Accepted);
            for _ in 0..16 {
                render_live_frame(&mut eng, ts);
                ts += 16_000_000;
            }
            let mut half_stroke = completed.clone();
            half_stroke.brush = half_brush.clone();
            let mut expected_half = Vec::new();
            DabGenerator::generate(&half_stroke, RgbSpace::Srgb, &mut expected_half);
            assert_eq!(split_dabs(&eng.backend().preview), split_dabs(&expected_half));

            eng.backend_mut().persistent.clear();
            assert_eq!(eng.settle_last_stroke(crate::LiveBrushEdit::replace(half_brush.clone())), crate::LiveEditSubmitResult::Accepted);
            for _ in 0..16 {
                render_live_frame(&mut eng, ts);
                let _ = eng.poll_stamp_publication().unwrap();
                ts += 16_000_000;
            }
            assert_eq!(split_dabs(&eng.backend().persistent), split_dabs(&expected_half));

            eng.backend_mut().persistent.clear();
            assert_eq!(eng.settle_last_stroke(crate::LiveBrushEdit::replace(brush.clone())), crate::LiveEditSubmitResult::Accepted);
            for _ in 0..16 {
                render_live_frame(&mut eng, ts);
                let _ = eng.poll_stamp_publication().unwrap();
                ts += 16_000_000;
            }
            assert_eq!(split_dabs(&eng.backend().persistent), split_dabs(&finished));

            let settled_rev = eng.document().target_raster(completed.target).unwrap().identity();
            assert!(eng.undo().unwrap());
            eng.render_frame_at(ts).unwrap();
            assert_ne!(eng.document().target_raster(completed.target).unwrap().identity(), settled_rev);
            assert!(eng.redo().unwrap());
            eng.render_frame_at(ts + 16_000_000).unwrap();
            assert_eq!(eng.document().target_raster(completed.target).unwrap().identity(), settled_rev);

            eng.completed_stroke = Some(CompletedStroke::Owned(completed));
            eng.rebuild_completed = true;
            eng.build_full_scene();
            assert_eq!(split_dabs(&eng.dabs), split_dabs(&finished));
        }
    }

    #[test]
    fn corners_landing_ordered_and_symmetry() {
        use crate::brush::is_corner_dab;
        use layer_core::color::RgbSpace;
        use layer_core::{BrushTaper, DefaultBrushPreset, InputFilter, TaperMode};

        let samples: Vec<[f32; 2]> = {
            let half = 30.0f32.to_radians();
            let (d_in, d_out) = ([half.cos(), -half.sin()], [-half.cos(), -half.sin()]);
            let (v, leg, n) = ([220.0f32, 220.0f32], 120.0f32, 48usize);
            let mut pts = Vec::with_capacity(2 * n + 1);
            for i in 0..=n {
                let s = leg * (1.0 - i as f32 / n as f32);
                pts.push([v[0] - d_in[0] * s, v[1] - d_in[1] * s]);
            }
            for i in 1..=n {
                let s = leg * (i as f32 / n as f32);
                pts.push([v[0] + d_out[0] * s, v[1] + d_out[1] * s]);
            }
            pts
        };
        let make_ev = |i: usize, phase: PenPhase| {
            let mut ev = event(i as u64 + 1, phase, samples[i][0]);
            ev.surface_position = Point { x: samples[i][0], y: samples[i][1] };
            ev.pressure = 0.9;
            ev.timestamp_ns = 1_000_000_000 + (i as u64 + 1) * 4_000_000;
            ev
        };

        let mut smooth_brush = layer_core::default_brush(DefaultBrushPreset::GPen);
        smooth_brush.diameter = 20.0;
        smooth_brush.stabilization.strength = 0.6;
        smooth_brush.taper = BrushTaper { mode: TaperMode::Fixed, ..BrushTaper::default() };
        smooth_brush.corner_sharpness = 1.0;
        let landing_samples = &samples[..=62];
        let (mut p, mut eng) = engine("Corner landing", 512, 512);
        eng.set_brush(smooth_brush).unwrap();
        eng.set_instant_feedback(InstantFeedbackConfig { enabled: true, use_platform_prediction: false, ..Default::default() }).unwrap();
        for i in 0..landing_samples.len() {
            let phase = if i == 0 { PenPhase::Down } else if i + 1 == landing_samples.len() { PenPhase::Up } else { PenPhase::Move };
            p.push(make_ev(i, phase)).unwrap();
            eng.render_frame_at(1_000_000_000 + (i as u64 + 1) * 4_000_000).unwrap();
        }
        assert!(eng.active_stroke.as_ref().and_then(|a| a.landing.as_ref()).is_some());
        let mut saw_landing_corner = false;
        let mut ts = 1_000_000_000 + (landing_samples.len() as u64 + 1) * 4_000_000;
        for _ in 0..80 {
            eng.render_frame_at(ts).unwrap();
            if eng.active_stroke.is_some() {
                if eng.backend().preview.iter().any(is_corner_dab) { saw_landing_corner = true; }
            } else {
                break;
            }
            ts += 8_000_000;
        }
        assert!(eng.active_stroke.is_none());
        assert!(saw_landing_corner);
        let landed_corners: Vec<Dab> = eng.backend().persistent.iter().copied().filter(is_corner_dab).collect();
        assert_eq!(landed_corners.len(), 3);
        let mut generated = Vec::new();
        DabGenerator::generate(eng.completed_stroke.as_ref().unwrap(), RgbSpace::Srgb, &mut generated);
        assert_eq!(
            eng.backend().persistent.iter().copied().partition::<Vec<_>, _>(is_corner_dab),
            generated.iter().copied().partition::<Vec<_>, _>(is_corner_dab),
        );

        let mut ordered_brush = layer_core::default_brush(DefaultBrushPreset::GPen);
        ordered_brush.diameter = 20.0;
        ordered_brush.stabilization.filter = InputFilter::Ordered;
        ordered_brush.stabilization.strength = 0.0;
        ordered_brush.taper.mode = TaperMode::Off;
        ordered_brush.corner_sharpness = 1.0;
        let (mut p, mut eng) = engine("Corner ordered", 512, 512);
        eng.set_brush(ordered_brush).unwrap();
        eng.set_instant_feedback(InstantFeedbackConfig { enabled: false, use_platform_prediction: false, ..Default::default() }).unwrap();
        for i in 0..samples.len() {
            let phase = if i == 0 { PenPhase::Down } else if i + 1 == samples.len() { PenPhase::Up } else { PenPhase::Move };
            p.push(make_ev(i, phase)).unwrap();
            eng.render_frame_at(1_000_000_000 + (i as u64 + 1) * 4_000_000).unwrap();
        }
        let ordered_corners: Vec<Dab> = eng.backend().persistent.iter().copied().filter(is_corner_dab).collect();
        assert_eq!(ordered_corners.len(), 3);
        let mut ordered_gen = Vec::new();
        DabGenerator::generate(eng.completed_stroke.as_ref().unwrap(), RgbSpace::Srgb, &mut ordered_gen);
        assert_eq!(eng.backend().persistent, ordered_gen);

        let mut sym_brush = layer_core::default_brush(DefaultBrushPreset::GPen);
        sym_brush.diameter = 20.0;
        sym_brush.stabilization.strength = 0.0;
        sym_brush.taper.mode = TaperMode::Off;
        sym_brush.corner_sharpness = 1.0;
        let (mut p, mut eng) = engine("Corner symmetry", 512, 512);
        eng.set_brush(sym_brush).unwrap();
        eng.apply_edit(rulers_edit(eng.document(), vec![mirrored_at(256.0)])).unwrap();
        eng.render_frame().unwrap();
        eng.set_instant_feedback(InstantFeedbackConfig { enabled: false, use_platform_prediction: false, ..Default::default() }).unwrap();
        for i in 0..samples.len() {
            let phase = if i == 0 { PenPhase::Down } else if i + 1 == samples.len() { PenPhase::Up } else { PenPhase::Move };
            p.push(make_ev(i, phase)).unwrap();
            eng.render_frame_at(1_000_000_000 + (i as u64 + 1) * 4_000_000).unwrap();
        }
        let sym_corners: Vec<Dab> = eng.backend().persistent.iter().copied().filter(is_corner_dab).collect();
        assert_eq!(sym_corners.len(), 6);
        assert!(sym_corners.iter().any(|d| d.center.x < 256.0) && sym_corners.iter().any(|d| d.center.x > 256.0));
    }

    #[test]
    fn drifting_tap_preview_grows_matches_lift_updates_undoes_and_cancels() {
        let mut brush = layer_core::default_brush(DefaultBrushPreset::BrushNib);
        brush.stabilization.strength = 0.25;
        let (mut p, mut eng) = engine("Drifting tap", 512, 512);
        eng.set_brush(brush.clone()).unwrap();
        eng.set_instant_feedback(InstantFeedbackConfig { enabled: true, use_platform_prediction: false, ..Default::default() }).unwrap();
        eng.render_frame_at(1).unwrap();

        let bell = [0.05_f32, 0.2, 0.5, 0.8, 1.0, 1.0, 0.85, 0.6, 0.3, 0.08];
        let mut previews = Vec::new();
        for (i, &pressure) in bell.iter().enumerate() {
            let phase = if i == 0 { PenPhase::Down } else if i + 1 == bell.len() { PenPhase::Up } else { PenPhase::Move };
            let mut ev = event(i as u64 + 1, phase, 200.0 + 2.0 * (i as f32 / 9.0));
            ev.surface_position.y = 200.0;
            ev.pressure = pressure;
            ev.timestamp_ns = 1_000_000_000 + i as u64 * 8_000_000;
            p.push(ev).unwrap();
            eng.render_frame_at(ev.timestamp_ns).unwrap();
            if phase != PenPhase::Up {
                assert!(!eng.backend().preview.is_empty(), "frame {i} shows the held preview at once");
                assert!(eng.backend().persistent.is_empty(), "frame {i} stays held inside landing");
                previews.push(eng.backend().preview.clone());
            }
        }
        let mut ts = 1_000_000_000 + bell.len() as u64 * 8_000_000;
        for _ in 0..40 {
            if !eng.has_active_stroke() && !eng.has_pending_input() { break; }
            eng.render_frame_at(ts).unwrap();
            ts += 8_000_000;
        }
        assert!(!eng.has_active_stroke());
        let paint = |dabs: &[Dab]| -> f32 { dabs.iter().map(|d| d.flow * std::f32::consts::PI * d.radii[0] * d.radii[1]).sum() };
        assert!(paint(&previews[5]) > paint(&previews[0]) * 5.0, "preview grows as pressure rises");
        assert_eq!(previews.last().unwrap().as_slice(), eng.backend().persistent.as_slice(), "preview matches laid print");
        let mut replayed = Vec::new();
        DabGenerator::generate(eng.completed_stroke.as_ref().unwrap(), layer_core::color::RgbSpace::Srgb, &mut replayed);
        assert_eq!(eng.backend().persistent, replayed, "live edit replay matches committed print");

        assert!(eng.undo().unwrap());
        assert!(eng.redo().unwrap());

        let before_cancel = eng.backend().persistent.len();
        for (i, &pressure) in bell[..5].iter().enumerate() {
            let phase = if i == 0 { PenPhase::Down } else { PenPhase::Move };
            let mut ev = event(100 + i as u64, phase, 300.0 + 1.5 * (i as f32 / 9.0));
            ev.surface_position.y = 200.0;
            ev.pressure = pressure;
            ev.timestamp_ns = ts + i as u64 * 8_000_000;
            p.push(ev).unwrap();
            eng.render_frame_at(ev.timestamp_ns).unwrap();
            assert!(!eng.backend().preview.is_empty());
        }
        let mut cancel = event(200, PenPhase::Cancel, 301.5);
        cancel.surface_position.y = 200.0;
        cancel.timestamp_ns = ts + 48_000_000;
        p.push(cancel).unwrap();
        eng.render_frame_at(cancel.timestamp_ns).unwrap();
        assert!(!eng.has_active_stroke());
        assert_eq!(eng.backend().persistent.len(), before_cancel);
        assert!(eng.backend().preview.is_empty());
    }
}
