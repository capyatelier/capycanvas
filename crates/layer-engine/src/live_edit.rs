use crate::brush::{DabGenerator, HeldStroke, Release, damage_for_dabs};
use layer_core::{
    BrushExecution, BrushSnapshot, Document, Edit, Editor, ProjectLimits, Rect,
    SourceTarget, Stroke, StrokeId, StrokeTool,
    raster::{ContentStamp, MAX_CAPTURE_BYTES, RasterRevision, TILE_SIZE},
};
use layer_render::{
    Dab, DabStyle, LiveEditFrame, LiveEditFrameMode, LiveEditOutcome, stamp_touched_pages,
};
use std::{collections::VecDeque, sync::Arc};

pub const MAX_EDITABLE_POINTS: usize = 16_384;
pub const MAX_EDITABLE_TAPER_CUTS: usize = 4_096;
pub const MAX_LIVE_EDIT_DABS: usize = 65_536;
pub const LIVE_PREVIEW_MAX_DABS: usize = 4_096;
pub const MAX_ACCEPTED_SETTLES: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiveContactMetadata {
    pub preset_id: u32,
    pub contact_generation: u64,
    pub primary_color_linear: [f32; 4],
    pub secondary_color_linear: [f32; 4],
    pub is_builtin_airbrush: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum LiveEditStatus {
    #[default]
    NoStroke,
    TooLong,
    PendingPublication,
    Ready {
        visible_bounds: Rect,
    },
    FallbackOnRelease {
        visible_bounds: Rect,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LiveEditNotice {
    TooLong,
    TooManyDabs,
    OutOfMemory,
    QueueFull,
    CouldNotRedraw,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LiveEditSubmitResult {
    Accepted,
    FallbackOnRelease,
    Declined(LiveEditNotice),
    NoTarget,
}

#[derive(Clone, Debug)]
pub(crate) struct ProvisionalLiveContact {
    pub down_key: (u64, u64),
    pub target_generation: u64,
    pub contact: LiveContactMetadata,
    pub eligible: bool,
    pub ended: bool,
    pub invalidated: bool,
}

pub(crate) struct PendingLiveStroke {
    pub stroke_id: StrokeId,
    pub target: SourceTarget,
    pub target_generation: u64,
    pub contact: LiveContactMetadata,
    pub raw_tool: StrokeTool,
    pub tool_is_pen: bool,
    pub effective_tilt: bool,
    pub input_scale: f32,
    pub selection_version: Option<ContentStamp>,
    pub original_complete: bool,
    pub too_long: bool,
    pub invalidated: bool,
    pub stroke: Option<Arc<Stroke>>,
    pub before: RasterRevision,
    pub visible_bounds: Rect,
}

pub(crate) struct EditableStroke {
    pub target_generation: u64,
    pub owner: u64,
    pub target: SourceTarget,
    pub seed_stroke_id: StrokeId,
    pub stroke: Arc<Stroke>,
    pub accepted_brush: Option<BrushSnapshot>,
    pub before: RasterRevision,
    pub last_good_revision: RasterRevision,
    pub selection_version: Option<ContentStamp>,
    pub contact: LiveContactMetadata,
    pub raw_tool: StrokeTool,
    pub tool_is_pen: bool,
    pub effective_tilt: bool,
    pub input_scale: f32,
    pub current_visible_bounds: Rect,
    pub repaint_damage_bounds: Rect,
}

impl EditableStroke {
    pub fn accepted_brush(&self) -> &BrushSnapshot {
        self.accepted_brush.as_ref().unwrap_or(&self.stroke.brush)
    }
}

pub(crate) struct ActiveLiveSettle {
    pub target_generation: u64,
    pub attempt: StrokeId,
    pub brush: BrushSnapshot,
    pub visible_bounds: Rect,
    pub publication: RasterRevision,
    pub submitted: bool,
    pub had_transient_before: bool,
}

pub type LiveBrushEditFn = Box<dyn FnOnce(&BrushSnapshot) -> Option<BrushSnapshot> + Send>;

pub enum LiveBrushEdit {
    Replace(Box<BrushSnapshot>),
    Apply(LiveBrushEditFn),
}

impl LiveBrushEdit {
    pub fn replace(brush: BrushSnapshot) -> Self {
        Self::Replace(Box::new(brush))
    }

    pub fn apply(self, base: &BrushSnapshot) -> Option<BrushSnapshot> {
        match self {
            Self::Replace(brush) => Some(*brush),
            Self::Apply(f) => f(base),
        }
    }
}

pub(crate) struct AcceptedLiveSettle {
    pub target_generation: u64,
    pub edit: LiveBrushEdit,
}

pub(crate) struct ActiveLivePreview {
    pub target_generation: u64,
    pub gesture_id: u64,
    pub attempt: StrokeId,
    pub candidate: u64,
    pub pending_edit: Option<LiveBrushEdit>,
    pub brush: Option<BrushSnapshot>,
    pub prepared: Option<(DabStyle, Vec<Dab>, Rect)>,
    pub visible_bounds: Rect,
    pub needs_submit: bool,
    pub fallback_on_release: bool,
    pub intentional_empty: bool,
    pub in_transient_base: bool,
    pub submitted_attempt: Option<StrokeId>,
}

#[derive(Default)]
pub(crate) struct LiveEditState {
    next_attempt_seq: u64,
    next_candidate_seq: u64,
    next_target_generation: u64,
    pub min_contact_generation: u64,
    pub pending_original: Option<PendingLiveStroke>,
    pub editable: Option<EditableStroke>,
    pub too_long_generation: Option<u64>,
    pub active_settle: Option<ActiveLiveSettle>,
    pub accepted_settles: VecDeque<AcceptedLiveSettle>,
    pub active_preview: Option<ActiveLivePreview>,
    pub transient_scene: Option<Arc<layer_core::SceneSnapshot>>,
    pub pending_restore: Option<(SourceTarget, RasterRevision, StrokeId)>,
    pub frame_tag: Option<LiveEditFrame>,
    pub pending_preview_outcomes: Vec<(StrokeId, u64)>,
    pub notices: VecDeque<LiveEditNotice>,
}

impl LiveEditState {
    pub fn next_attempt_id(&mut self) -> StrokeId {
        self.next_attempt_seq = self.next_attempt_seq.wrapping_add(1).max(1);
        StrokeId::transient(self.next_attempt_seq)
    }

    pub fn next_candidate_id(&mut self) -> u64 {
        self.next_candidate_seq = self.next_candidate_seq.wrapping_add(1).max(1);
        self.next_candidate_seq
    }

    pub fn next_target_generation(&mut self) -> u64 {
        self.next_target_generation = self.next_target_generation.wrapping_add(1).max(1);
        self.next_target_generation
    }

    pub fn settle_pending(&self) -> bool {
        self.active_settle.is_some() || !self.accepted_settles.is_empty()
    }

    pub fn should_poll_outcomes(&self) -> bool {
        !self.pending_preview_outcomes.is_empty()
    }

    pub fn has_settle_before(&self, target_generation: Option<u64>) -> bool {
        match target_generation {
            Some(gen_id) => {
                self.active_settle
                    .as_ref()
                    .is_some_and(|s| s.target_generation < gen_id)
                    || self
                        .accepted_settles
                        .iter()
                        .any(|s| s.target_generation < gen_id)
            }
            None => self.settle_pending(),
        }
    }

    pub fn contact_generation_valid(&self, contact: &LiveContactMetadata) -> bool {
        contact.contact_generation == 0 || contact.contact_generation >= self.min_contact_generation
    }

    pub fn has_ready_settle(&self) -> bool {
        self.active_settle.as_ref().is_some_and(|settle| {
            settle.publication.failed() || (settle.submitted && settle.publication.host_backed())
        })
    }

    pub fn has_work_to_submit(&self) -> bool {
        self.pending_restore.is_some()
            || self.active_settle.as_ref().is_some_and(|settle| !settle.submitted)
            || (self.active_settle.is_none()
                && !self.accepted_settles.is_empty()
                && self.editable.is_some())
            || (self.active_settle.is_none()
                && self.accepted_settles.is_empty()
                && self.editable.is_some()
                && self.active_preview.as_ref().is_some_and(|preview| {
                    preview.needs_submit && !preview.fallback_on_release
                }))
    }

    pub fn too_long_generation(&self, latest_provisional: Option<&ProvisionalLiveContact>) -> Option<u64> {
        if latest_provisional.is_some() {
            return None;
        }
        self.too_long_generation.or_else(|| {
            self.pending_original
                .as_ref()
                .filter(|p| {
                    !p.invalidated
                        && self.contact_generation_valid(&p.contact)
                        && p.original_complete
                        && p.too_long
                })
                .map(|p| p.target_generation)
        })
    }

    pub fn status(&self, latest_provisional: Option<&ProvisionalLiveContact>) -> LiveEditStatus {
        if let Some(p) = latest_provisional {
            return if !p.invalidated
                && p.eligible
                && p.ended
                && self.contact_generation_valid(&p.contact)
            {
                LiveEditStatus::PendingPublication
            } else {
                LiveEditStatus::NoStroke
            };
        }
        if let Some(p) = self.pending_original.as_ref() {
            return if !p.invalidated
                && self.contact_generation_valid(&p.contact)
                && p.original_complete
            {
                if p.stroke.is_some() {
                    LiveEditStatus::PendingPublication
                } else if p.too_long {
                    LiveEditStatus::TooLong
                } else {
                    LiveEditStatus::NoStroke
                }
            } else {
                LiveEditStatus::NoStroke
            };
        }
        if let Some(editable) = &self.editable
            && self.contact_generation_valid(&editable.contact)
        {
            let fallback = self
                .active_preview
                .as_ref()
                .is_some_and(|p| p.fallback_on_release);
            if fallback {
                LiveEditStatus::FallbackOnRelease {
                    visible_bounds: editable.current_visible_bounds,
                }
            } else {
                LiveEditStatus::Ready {
                    visible_bounds: editable.current_visible_bounds,
                }
            }
        } else if self.too_long_generation(None).is_some() {
            LiveEditStatus::TooLong
        } else {
            LiveEditStatus::NoStroke
        }
    }

    pub fn active_target_generation(&self, latest_provisional: Option<&ProvisionalLiveContact>) -> Option<u64> {
        if let Some(p) = latest_provisional {
            return (!p.invalidated
                && p.eligible
                && p.ended
                && self.contact_generation_valid(&p.contact))
            .then_some(p.target_generation);
        }
        if let Some(p) = self.pending_original.as_ref() {
            return (!p.invalidated
                && self.contact_generation_valid(&p.contact)
                && p.original_complete
                && p.stroke.is_some())
            .then_some(p.target_generation);
        }
        self.editable
            .as_ref()
            .filter(|e| self.contact_generation_valid(&e.contact))
            .map(|e| e.target_generation)
    }

    pub fn active_preset_id(&self, latest_provisional: Option<&ProvisionalLiveContact>) -> Option<u32> {
        if let Some(p) = latest_provisional {
            return (!p.invalidated
                && p.eligible
                && p.ended
                && self.contact_generation_valid(&p.contact))
            .then_some(p.contact.preset_id);
        }
        if let Some(p) = self.pending_original.as_ref() {
            return (!p.invalidated
                && self.contact_generation_valid(&p.contact)
                && p.original_complete
                && p.stroke.is_some())
            .then_some(p.contact.preset_id);
        }
        self.editable
            .as_ref()
            .filter(|e| self.contact_generation_valid(&e.contact))
            .map(|e| e.contact.preset_id)
    }

    pub fn accepted_brush(&self, latest_provisional: Option<&ProvisionalLiveContact>) -> Option<&BrushSnapshot> {
        if latest_provisional.is_some() {
            return None;
        }
        if let Some(p) = self.pending_original.as_ref() {
            return (!p.invalidated
                && self.contact_generation_valid(&p.contact)
                && p.original_complete)
                .then(|| p.stroke.as_deref().map(|s| &s.brush))
                .flatten();
        }
        self.editable
            .as_ref()
            .filter(|e| self.contact_generation_valid(&e.contact))
            .map(EditableStroke::accepted_brush)
    }

    pub fn invalidate_pending_original(&mut self, notify: bool) {
        if let Some(target_gen) = self.pending_original.as_mut().map(|pending| {
            pending.invalidated = true;
            pending.target_generation
        }) {
            self.fail_settles_for(target_gen, notify);
        }
    }

    pub fn invalidate_pending_original_stroke(&mut self, stroke_id: StrokeId) {
        if let Some(target_gen) = self
            .pending_original
            .as_mut()
            .filter(|p| p.stroke_id == stroke_id)
            .map(|pending| {
                pending.original_complete = false;
                pending.invalidated = true;
                pending.stroke = None;
                pending.target_generation
            })
        {
            self.fail_settles_for(target_gen, true);
        }
    }

    pub fn fail_settles_for(&mut self, target_generation: u64, notify: bool) {
        let mut failed_any = false;
        let prev_len = self.accepted_settles.len();
        self.accepted_settles
            .retain(|s| s.target_generation != target_generation);
        if self.accepted_settles.len() != prev_len {
            failed_any = true;
        }
        if self
            .active_settle
            .as_ref()
            .is_some_and(|s| s.target_generation == target_generation)
        {
            self.active_settle = None;
            failed_any = true;
        }
        if self
            .active_preview
            .as_ref()
            .is_some_and(|p| p.target_generation == target_generation)
        {
            self.active_preview = None;
        }
        if failed_any && notify {
            self.notices.push_back(LiveEditNotice::CouldNotRedraw);
        }
    }

    pub fn handle_outcome(&mut self, outcome: LiveEditOutcome) -> Option<(SourceTarget, RasterRevision, StrokeId)> {
        let attempt = match outcome {
            LiveEditOutcome::Rendered { attempt, .. }
            | LiveEditOutcome::IntentionalEmpty { attempt, .. }
            | LiveEditOutcome::Deferred { attempt, .. }
            | LiveEditOutcome::Refused { attempt, .. } => attempt,
        };
        let attempt_target_gen = self
            .pending_preview_outcomes
            .iter()
            .position(|(pending_id, _)| *pending_id == attempt)
            .map(|pos| self.pending_preview_outcomes.remove(pos).1);
        match outcome {
            LiveEditOutcome::Rendered { attempt, .. }
            | LiveEditOutcome::IntentionalEmpty { attempt, .. } => {
                let is_empty = matches!(outcome, LiveEditOutcome::IntentionalEmpty { .. });
                if let Some(preview) = self.active_preview.as_mut() {
                    if preview.attempt == attempt {
                        preview.in_transient_base = true;
                        preview.needs_submit = false;
                        preview.prepared = None;
                        if is_empty {
                            preview.intentional_empty = true;
                        }
                        preview.submitted_attempt = Some(attempt);
                        return None;
                    }
                    if attempt_target_gen == Some(preview.target_generation) {
                        if !preview.fallback_on_release {
                            preview.in_transient_base = true;
                            return None;
                        }
                        if let Some(editable) = &self.editable {
                            self.transient_scene = None;
                            return Some((
                                editable.target,
                                editable.last_good_revision.clone(),
                                self.next_attempt_id(),
                            ));
                        }
                    }
                    return None;
                }
                if self.active_settle.is_none()
                    && let Some(editable) = &self.editable
                    && attempt_target_gen == Some(editable.target_generation)
                {
                    self.transient_scene = None;
                    return Some((
                        editable.target,
                        editable.last_good_revision.clone(),
                        self.next_attempt_id(),
                    ));
                }
                None
            }
            LiveEditOutcome::Deferred { attempt, .. } => {
                if let Some(preview) = self.active_preview.as_mut()
                    && preview.attempt == attempt
                {
                    preview.needs_submit = true;
                    if !preview.in_transient_base {
                        preview.submitted_attempt = None;
                    }
                }
                None
            }
            LiveEditOutcome::Refused { attempt, .. } => {
                let mut restore_target = None;
                if let Some(preview) = self.active_preview.as_mut()
                    && preview.attempt == attempt
                {
                    preview.fallback_on_release = true;
                    preview.needs_submit = false;
                    preview.prepared = None;
                    preview.submitted_attempt = None;
                    if !preview.in_transient_base {
                        self.transient_scene = None;
                    } else if let Some(editable) = &self.editable {
                        preview.in_transient_base = false;
                        self.transient_scene = None;
                        restore_target = Some((editable.target, editable.last_good_revision.clone()));
                    }
                }
                restore_target.map(|(target, rev)| (target, rev, self.next_attempt_id()))
            }
        }
    }
}

pub fn is_phase1_eligible(
    brush: &BrushSnapshot,
    tool: StrokeTool,
    target: Option<SourceTarget>,
    is_builtin_airbrush: bool,
) -> bool {
    matches!(target, Some(SourceTarget::Paint(_)))
        && !is_builtin_airbrush
        && brush.is_stamp()
        && brush.path.continuous_rate_hz <= 0.0
        && brush.execution == BrushExecution::Dry
        && brush.contact.is_none()
        && brush.second_tip_for(tool, false).is_none()
        && !(tool == StrokeTool::Brush && brush.wet_mix.is_active())
}

pub(crate) fn is_authorized(editor: &Editor, editable: &EditableStroke, target_generation: u64) -> bool {
    if editable.target_generation != target_generation {
        return false;
    }
    let doc = editor.document();
    if doc.owner != editable.owner || doc.working.target != Some(editable.target) || editor.can_redo() {
        return false;
    }
    let Some(Edit::SetRaster { target, revision }) = editor.next_history_edit(false) else {
        return false;
    };
    if *target != editable.target || revision.identity() != editable.before.identity() {
        return false;
    }
    if doc
        .target_raster(editable.target)
        .is_none_or(|current| current.identity() != editable.last_good_revision.identity())
    {
        return false;
    }
    let current_selection = doc.working.selection.as_ref().map(|s| s.content_version().identity());
    if current_selection != editable.selection_version {
        return false;
    }
    let Some(owner_handle) = doc.target_owner(editable.target) else {
        return false;
    };
    let Some(owner) = doc.artwork.occurrences.get(owner_handle) else {
        return false;
    };
    if !owner.visible || owner.locked {
        return false;
    }
    if owner.alpha_locked && editable.raw_tool == StrokeTool::Eraser {
        return false;
    }
    if owner.alpha_locked != editable.stroke.alpha_locked {
        return false;
    }
    true
}

pub(crate) fn resolve_live_brush_and_style(
    doc: &Document,
    editable: &EditableStroke,
    candidate_brush: &BrushSnapshot,
) -> Option<(BrushSnapshot, DabStyle)> {
    let mut brush = candidate_brush.clone();
    brush.color_rgba_linear = editable.contact.primary_color_linear;
    if let Some(bristles) = brush.contact.as_mut().and_then(|c| c.bristles.as_mut()) {
        bristles.streak_rgba_linear = editable.contact.secondary_color_linear;
    }
    brush.taper = brush.taper.for_input(editable.tool_is_pen);
    if !editable.effective_tilt
        && let Some(contact) = &mut brush.contact
    {
        contact.dry = contact.dry.map(layer_core::BrushDryMedia::without_tilt);
    }
    brush.stabilization.input_scale = editable.input_scale.max(f32::EPSILON);

    let mut style = DabStyle::for_brush(&brush, editable.raw_tool);
    if style.second_tip.is_none() {
        brush.second_tip = None;
    }
    style.alpha_locked = editable.stroke.alpha_locked;
    style.blend_space = editable.stroke.blend_space;
    style.selection = editable.stroke.selection.clone();
    style.paper = style
        .grain
        .is_some()
        .then(|| editable.stroke.paper.clone().unwrap_or_else(|| doc.paper_binding(editable.target)));
    style.grain_seed = Some(editable.seed_stroke_id.0);

    if !is_phase1_eligible(
        &brush,
        editable.raw_tool,
        Some(editable.target),
        editable.contact.is_builtin_airbrush,
    ) {
        return None;
    }
    Some((brush, style))
}

pub(crate) fn stage_tapered_stroke(
    stroke: &Stroke,
    brush: &BrushSnapshot,
    generator: &mut DabGenerator,
    max_dabs: Option<usize>,
) -> Option<HeldStroke> {
    let count = stroke.points.len() as u32;
    let whole = [count];
    let mut replica = HeldStroke::with_cuts(if stroke.taper_cuts.is_empty() {
        &whole
    } else {
        &stroke.taper_cuts
    });
    let mut fed = Vec::new();
    let mut staged_count = 0usize;
    for (index, &point) in stroke.points.iter().enumerate() {
        let end = index as u32 + 1;
        if stroke.pen_up && end == count {
            generator.append_end(point, brush, &mut fed);
        } else {
            generator.append(point, brush, &mut fed);
        }
        staged_count = staged_count.saturating_add(fed.len());
        if generator.budget_exceeded() || max_dabs.is_some_and(|limit| staged_count > limit) {
            return None;
        }
        replica.stage(generator, fed.drain(..), end);
        if replica.at_cut(end) && (end < count || replica.finishes_alone(end)) {
            replica.seal();
        }
    }
    generator.finish(brush, &mut fed);
    staged_count = staged_count.saturating_add(fed.len());
    if generator.budget_exceeded() || max_dabs.is_some_and(|limit| staged_count > limit) {
        return None;
    }
    replica.stage(generator, fed.drain(..), count);
    replica.seal();
    Some(replica)
}

pub(crate) fn generate_live_dabs(
    stroke: &Stroke,
    seed_stroke_id: StrokeId,
    brush: &BrushSnapshot,
    space: layer_core::color::RgbSpace,
    max_dabs: usize,
) -> Result<(Vec<Dab>, Rect), LiveEditNotice> {
    let mut generator = DabGenerator::new(space);
    generator.reset_for_stroke(seed_stroke_id, brush);
    generator.set_barrel_twist(stroke.barrel_twist);
    generator.set_dab_budget(Some(max_dabs));
    generator.begin_taper(brush);
    let mut dabs = Vec::new();
    let count = stroke.points.len() as u32;
    if count == 0 {
        return Ok((dabs, Rect::EMPTY));
    }
    if crate::brush::tapers(brush) {
        let mut replica = stage_tapered_stroke(stroke, brush, &mut generator, Some(max_dabs))
            .ok_or(LiveEditNotice::TooManyDabs)?;
        let mut exceeded = false;
        replica.release(&generator, brush, Release::All, |slice| {
            if dabs.len().saturating_add(slice.len()) > max_dabs {
                exceeded = true;
            } else {
                dabs.extend_from_slice(slice);
            }
        });
        if exceeded {
            return Err(LiveEditNotice::TooManyDabs);
        }
    } else {
        for (index, &point) in stroke.points.iter().enumerate() {
            let last = index + 1 == stroke.points.len();
            if stroke.pen_up && last {
                generator.append_end(point, brush, &mut dabs);
            } else {
                generator.append(point, brush, &mut dabs);
            }
            if generator.budget_exceeded() || dabs.len() > max_dabs {
                return Err(LiveEditNotice::TooManyDabs);
            }
        }
        generator.finish(brush, &mut dabs);
        if generator.budget_exceeded() || dabs.len() > max_dabs {
            return Err(LiveEditNotice::TooManyDabs);
        }
    }
    let bounds = damage_for_dabs(&dabs);
    Ok((dabs, bounds))
}

pub(crate) fn admit_live_replacement(
    doc: &Document,
    editable: &EditableStroke,
    style: &DabStyle,
    dabs: &[Dab],
) -> Result<usize, LiveEditNotice> {
    admit_live_replacement_with_capacity(
        doc,
        editable,
        style,
        dabs,
        ProjectLimits::default().tile_capacity(),
    )
}

pub(crate) fn admit_live_replacement_with_capacity(
    doc: &Document,
    editable: &EditableStroke,
    style: &DabStyle,
    dabs: &[Dab],
    tile_capacity: usize,
) -> Result<usize, LiveEditNotice> {
    let extent = doc.target_extent(editable.target);
    let pad = layer_render::stamp_conservative_reduced_pad(style, editable.target.is_coverage());
    let pages = stamp_touched_pages(style, dabs, extent, pad);
    let capture_bytes = (pages.len() as u64)
        .saturating_mul(u64::from(TILE_SIZE) * u64::from(TILE_SIZE) * 8);
    if capture_bytes > MAX_CAPTURE_BYTES {
        return Err(LiveEditNotice::OutOfMemory);
    }
    let before_data = editable.before.try_data().and_then(Result::ok);
    let plane = if editable.target.is_coverage() {
        layer_core::raster::RasterPlane::Mask
    } else {
        layer_core::raster::RasterPlane::Color
    };
    let mut added_tiles = 0usize;
    for page in &pages {
        let existing = before_data.as_ref().is_some_and(|data| {
            data.tiles.contains_key(&layer_core::raster::TileKey {
                plane,
                coordinate: *page,
            })
        });
        if !existing {
            added_tiles = added_tiles.saturating_add(1);
        }
    }
    let base_saved = doc.saved_tiles_replacing(editable.target, &editable.before);
    let free = tile_capacity.saturating_sub(base_saved);
    if added_tiles > free {
        return Err(LiveEditNotice::OutOfMemory);
    }
    let whole = extent[0]
        .div_ceil(TILE_SIZE)
        .saturating_mul(extent[1].div_ceil(TILE_SIZE)) as usize;
    let tile_bound = editable
        .before
        .tile_bound(whole)
        .saturating_add(added_tiles)
        .min(whole);
    Ok(tile_bound)
}

pub(crate) fn build_transient_before_scene(
    doc: &Document,
    target: SourceTarget,
    before: &RasterRevision,
    context: layer_core::authored::EvaluationContext,
) -> Option<Arc<layer_core::SceneSnapshot>> {
    let mut transient = doc.clone();
    transient
        .apply(Edit::SetRaster {
            target,
            revision: before.clone(),
        })
        .ok()?;
    let mut ctx = context;
    ctx.retain_effects(&transient.artwork);
    Some(transient.snapshot_with_context(ctx))
}

pub(crate) fn amend_error_notice(err: &layer_core::DocumentError) -> LiveEditNotice {
    match err {
        layer_core::DocumentError::MemoryBudgetExceeded => LiveEditNotice::OutOfMemory,
        _ => LiveEditNotice::CouldNotRedraw,
    }
}

pub(crate) fn live_frame_for_restore(
    attempt: StrokeId,
    target: SourceTarget,
) -> LiveEditFrame {
    LiveEditFrame {
        attempt,
        candidate: 0,
        target,
        mode: LiveEditFrameMode::Restore,
    }
}
