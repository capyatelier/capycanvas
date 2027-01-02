use crate::brush::{DabGenerator, HeldStroke, Release, damage_for_dabs};
use layer_core::{
    BrushExecution, BrushSnapshot, Document, Edit, Editor, ProjectLimits, Rect,
    SourceTarget, Stroke, StrokeId, StrokeTool,
    raster::{ContentStamp, MAX_CAPTURE_BYTES, RasterRevision, TILE_SIZE},
};
use layer_render::{
    Dab, DabStyle, LiveEditFrame, LiveEditFrameMode, LiveEditOutcome, LiveEditOutcomeKind, stamp_touched_pages,
};
use std::{collections::VecDeque, sync::Arc};

pub const MAX_EDITABLE_POINTS: usize = 16_384;
pub const MAX_EDITABLE_TAPER_CUTS: usize = 4_096;
pub const MAX_EDITABLE_HOLDS: usize = 4_096;
pub const MAX_LIVE_EDIT_DABS: usize = 65_536;
pub const LIVE_PREVIEW_MAX_DABS: usize = 4_096;
pub const MAX_ACCEPTED_SETTLES: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiveContactMetadata {
    pub preset_id: u32,
    pub contact_generation: u64,
    pub primary_color_linear: [f32; 4],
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

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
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
    Declined(LiveEditNotice),
    NoTarget,
}

#[derive(Clone, Debug)]
pub(crate) struct ProvisionalLiveContact {
    pub down_key: (u64, u64),
    pub target_generation: u64,
    pub contact: LiveContactMetadata,
    pub end_ink: Option<[f32; 2]>,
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
    pub down_diameter: f32,
    pub ink_ref: [f32; 2],
    pub ink_scale: f32,
    pub selection_version: Option<ContentStamp>,
    pub original_complete: bool,
    pub too_long: bool,
    pub invalidated: bool,
    pub stroke: Option<Arc<Stroke>>,
    pub chosen_brush: Option<BrushSnapshot>,
    pub live_holds: Arc<[(u32, u32)]>,
    pub publication: Option<RasterRevision>,
    pub before: RasterRevision,
    pub visible_bounds: Rect,
}

pub(crate) struct EditableStroke {
    pub target_generation: u64,
    pub owner: u64,
    pub target: SourceTarget,
    pub seed_stroke_id: StrokeId,
    pub stroke: Arc<Stroke>,
    pub live_holds: Arc<[(u32, u32)]>,
    pub last_ink: Option<[[f32; 4]; 2]>,
    pub down_diameter: f32,
    pub ink_ref: [f32; 2],
    pub ink_scale: f32,
    pub accepted_brush: Option<BrushSnapshot>,
    pub accepted_secondary: Option<[f32; 4]>,
    pub accepted_tip_overrides: u16,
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

    pub fn accept_settle(&mut self, revision: RasterRevision, brush: BrushSnapshot, color_slot: Option<bool>, tip_overrides: u16, visible_bounds: Rect) {
        self.last_good_revision = revision;
        if color_slot == Some(false) { self.contact.primary_color_linear = brush.color_rgba_linear; }
        else if color_slot == Some(true) { self.accepted_secondary = Some(brush.color_dynamics.secondary_color_rgba_linear); }
        self.accepted_brush = Some(brush);
        self.accepted_tip_overrides = tip_overrides;
        self.current_visible_bounds = visible_bounds;
        self.repaint_damage_bounds = self.repaint_damage_bounds.union(visible_bounds);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum AttemptStage {
    #[default]
    Queued,
    Started,
    FinalSubmitted,
}

pub(crate) struct ActiveLiveSettle {
    pub target_generation: u64,
    pub attempt: StrokeId,
    pub brush: BrushSnapshot,
    pub color_slot: Option<bool>,
    pub tip_overrides: u16,
    pub visible_bounds: Rect,
    pub publication: RasterRevision,
    pub stage: AttemptStage,
    pub had_transient_before: bool,
}

pub type LiveBrushEditFn = Box<dyn FnOnce(&BrushSnapshot) -> Option<BrushSnapshot> + Send>;

pub enum LiveBrushEdit {
    Replace(Box<BrushSnapshot>),
    Apply(LiveBrushEditFn),
    Request { size_and_flow: [Option<f32>; 2], tip_overrides: u16, apply: LiveBrushEditFn },
    InkColor { secondary: bool, rgb: [f32; 3] },
}

impl LiveBrushEdit {
    pub fn replace(brush: BrushSnapshot) -> Self {
        Self::Replace(Box::new(brush))
    }

    pub fn ink_color(secondary: bool, rgb: [f32; 3]) -> Self { Self::InkColor { secondary, rgb } }
    pub(crate) fn color_slot(&self) -> Option<bool> { match self { Self::InkColor { secondary, .. } => Some(*secondary), _ => None } }
    pub(crate) fn tip_overrides(&self) -> u16 {
        match self { Self::Replace(_) => u16::from(layer_core::StrokeInkTip::ALL) * 0x101, Self::Request { tip_overrides, .. } => *tip_overrides, _ => 0 }
    }

    pub fn apply(self, base: &BrushSnapshot) -> Option<BrushSnapshot> {
        match self {
            Self::Replace(brush) => Some(*brush),
            Self::Apply(f) | Self::Request { apply: f, .. } => f(base),
            Self::InkColor { secondary, rgb } => {
                if !rgb.iter().all(|v| v.is_finite()) { return None; }
                let mut next = base.clone();
                if secondary { next.color_dynamics.secondary_color_rgba_linear[..3].copy_from_slice(&rgb); }
                else { next.color_rgba_linear[..3].copy_from_slice(&rgb); }
                Some(next)
            }
        }
    }
}

pub(crate) struct AcceptedLiveSettle {
    pub target_generation: u64,
    pub edit: LiveBrushEdit,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct LiveInkMap {
    pub ref_diameter: f32, pub ref_flow: f32, pub req_diameter: f32, pub req_flow: f32,
    pub down_scale: f32, pub req_scale: f32,
    #[serde(skip)] pub tip_overrides: u16,
}

#[derive(Clone, Debug)]
pub struct LiveEditDabJob {
    pub id: u64,
    pub target_generation: u64,
    pub is_settle: bool,
    pub(crate) stroke: Arc<Stroke>,
    pub(crate) live_holds: Arc<[(u32, u32)]>,
    pub(crate) last_ink: Option<[[f32; 4]; 2]>,
    pub(crate) ink_map: Option<LiveInkMap>,
    pub(crate) seed_stroke_id: StrokeId,
    pub(crate) brush: BrushSnapshot,
    pub(crate) space: layer_core::color::RgbSpace,
    pub(crate) max_dabs: usize,
}

pub struct LiveEditDabOutput(pub(crate) Result<(Vec<Dab>, Rect), LiveEditNotice>);

pub(crate) fn stroke_last_ink(stroke: &Stroke, last_ink: Option<[[f32; 4]; 2]>) -> [[f32; 4]; 2] {
    last_ink.or_else(|| stroke.last_ink_colors()).unwrap_or([stroke.brush.color_rgba_linear, stroke.brush.color_dynamics.secondary_color_rgba_linear])
}

fn brush_spray_rates(brush: &BrushSnapshot) -> [f32; 2] {
    [brush.path.continuous_rate_hz, brush.active_second_brush().map_or(0.0, |s| s.brush.path.continuous_rate_hz)]
}

impl LiveEditDabJob {
    pub fn run(self) -> LiveEditDabOutput {
        let second_flow = self.stroke.brush.second_brush.as_ref().map(|s| (s.brush.flow, s.main_flow));
        let original_ink = self.ink_map.filter(|_| self.stroke.has_ink_changes()).map(|ink_map| (
            layer_core::StrokeInk::from_brush(&self.stroke.brush), stroke_last_ink(&self.stroke, self.last_ink), second_flow,
            self.stroke.ink_changes.as_deref().unwrap_or(&[]), self.stroke.timed_ink_changes.as_ref(),
            brush_spray_rates(&self.stroke.brush), ink_map,
        ));
        LiveEditDabOutput(generate_live_dabs(
            &self.stroke.points, &self.stroke.taper_cuts, &self.live_holds, original_ink, self.stroke.pen_up,
            self.stroke.barrel_twist, self.stroke.ordered_context, self.seed_stroke_id, &self.brush, self.space, self.max_dabs,
        ))
    }

    pub fn encode_request(&self) -> Result<Vec<u8>, String> {
        let request = LiveEditDabRequest {
            points: self.stroke.points.to_vec(),
            taper_cuts: self.stroke.taper_cuts.to_vec(),
            live_holds: self.live_holds.to_vec(),
            pen_up: self.stroke.pen_up,
            barrel_twist: self.stroke.barrel_twist,
            ordered_context: self.stroke.ordered_context,
            seed_stroke_id: self.seed_stroke_id.0,
            brush_json: serde_json::to_vec(&self.brush.with_resolved_second_flow()).map_err(|e| e.to_string())?,
            space: self.space,
            max_dabs: self.max_dabs,
        };
        let mut bytes = bincode::serde::encode_to_vec(&request, bincode::config::standard()).map_err(|e| e.to_string())?;
        if self.stroke.has_ink_changes() && let Some(ink_map) = self.ink_map {
            let changes = self.stroke.ink_changes.as_deref().unwrap_or(&[]);
            let timed = self.stroke.timed_ink_changes.as_deref().unwrap_or(&[]);
            let suffix = LiveEditInkSuffix {
                down: layer_core::StrokeInk::from_brush(&self.stroke.brush),
                last: stroke_last_ink(&self.stroke, self.last_ink),
                second_flow: self.stroke.brush.second_brush.as_ref().map(|s| (s.brush.flow, s.main_flow)),
                changes: changes.to_vec(),
                timed: timed.to_vec(),
                orig_rates: brush_spray_rates(&self.stroke.brush),
                ink_map,
            };
            bytes.extend(bincode::serde::encode_to_vec(&suffix, bincode::config::standard()).map_err(|e| e.to_string())?);
            let tips: Vec<_> = changes.iter().map(|(_, i)| i.tip).chain(timed.iter().map(|e| e.ink.tip))
                .chain(changes.iter().map(|(_, i)| i.linked))
                .enumerate().filter_map(|(pos, tip)| (!tip.is_empty()).then_some((pos as u32, tip))).collect();
            if !tips.is_empty() {
                let has_second = tips.last().is_some_and(|&(p, _)| p as usize >= changes.len() + timed.len()) || timed.iter().any(|e| e.second && !e.ink.tip.is_empty());
                let ext = LiveEditTipSuffix { overrides: ink_map.tip_overrides & if has_second { 0x7f7f } else { 0x7f }, tips };
                bytes.extend(bincode::serde::encode_to_vec(&ext, bincode::config::standard()).map_err(|e| e.to_string())?);
            }
        }
        Ok(bytes)
    }

    pub fn decode_reply(reply: Result<Vec<u8>, String>) -> LiveEditDabOutput {
        LiveEditDabOutput(reply.map_err(|_| LiveEditNotice::CouldNotRedraw).and_then(|bytes| {
            let (reply, _): (LiveEditDabReply, _) =
                bincode::serde::decode_from_slice(&bytes, bincode::config::standard())
                    .map_err(|_| LiveEditNotice::CouldNotRedraw)?;
            reply.result.map(|(packed, bounds)| (packed.into_iter().map(unpack_dab).collect(), bounds))
        }))
    }
}

pub(crate) struct SettlePrep {
    pub target_generation: u64,
    pub target: SourceTarget,
    pub before: RasterRevision,
    pub last_good: RasterRevision,
    pub candidate_brush: BrushSnapshot,
    pub color_slot: Option<bool>,
    pub tip_overrides: u16,
    pub style: DabStyle,
    pub down_ink: (f32, [[f32; 4]; 2]),
}

pub(crate) type LiveDabs = (DabStyle, Vec<Dab>, Rect);

pub(crate) struct TransientScene {
    pub scene_id: u64,
    pub scene: Arc<layer_core::SceneSnapshot>,
    pub shown: Option<ShownLivePreview>,
    pub base_confirmed: bool,
}

pub(crate) struct ShownLivePreview {
    pub frame: LiveEditFrame,
    pub redraw: Option<Arc<LiveDabs>>,
}

#[derive(Default)]
pub(crate) struct ActiveLivePreview {
    pub target_generation: u64,
    pub gesture_id: u64,
    pub attempt: StrokeId,
    pub candidate: u64,
    pub ordinal: u32,
    pub pending_edit: Option<LiveBrushEdit>,
    pub brush: Option<BrushSnapshot>,
    pub color_slot: Option<bool>,
    pub tip_overrides: u16,
    pub pending_job_id: Option<u64>,
    pub pending_style: Option<DabStyle>,
    pub pending_down: (f32, [[f32; 4]; 2]),
    pub prepared: Option<Arc<LiveDabs>>,
    pub visible_bounds: Rect,
    pub needs_submit: bool,
    pub fallback_on_release: bool,
}

pub(crate) struct SplitPreview {
    pub target_generation: u64,
    pub gesture_id: u64,
    pub frame: LiveEditFrame,
    pub dabs: Arc<LiveDabs>,
    pub final_sent: bool,
    pub waiting: Option<(u64, u64, LiveBrushEdit)>,
}

impl SplitPreview {
    pub fn owns(&self, receipt: &layer_render::LiveEditReceipt) -> bool {
        self.frame.receipt() == *receipt
    }

    pub fn single(&self, attempt: StrokeId, prepared: Option<Arc<LiveDabs>>) -> ActiveLivePreview {
        ActiveLivePreview {
            target_generation: self.target_generation,
            gesture_id: self.gesture_id,
            attempt,
            candidate: self.frame.candidate,
            ordinal: self.frame.ordinal,
            needs_submit: prepared.is_some(),
            prepared,
            visible_bounds: self.dabs.2,
            ..Default::default()
        }
    }
}

#[derive(Default)]
pub(crate) struct LiveEditState {
    next_attempt_seq: u64,
    next_candidate_seq: u64,
    next_target_generation: u64,
    next_dab_job_seq: u64,
    next_scene_seq: u64,
    next_ordinal: u32,
    pub min_contact_generation: u64,
    pub pending_original: Option<PendingLiveStroke>,
    pub editable: Option<EditableStroke>,
    pub too_long_generation: Option<u64>,
    pub active_settle: Option<ActiveLiveSettle>,
    pub in_flight_settle: Option<(u64, SettlePrep)>,
    pub prepared_settle: Option<(SettlePrep, LiveEditDabOutput)>,
    pub accepted_settles: VecDeque<AcceptedLiveSettle>,
    pub active_preview: Option<ActiveLivePreview>,
    pub split: Option<SplitPreview>,
    pub pending_dab_job: Option<LiveEditDabJob>,
    pub transient_scene: Option<TransientScene>,
    pub pending_restore: Option<(SourceTarget, RasterRevision, StrokeId)>,
    pub repair_debt: bool,
    pub frame_tag: Option<LiveEditFrame>,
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

    pub fn next_dab_job_id(&mut self) -> u64 {
        self.next_dab_job_seq = self.next_dab_job_seq.wrapping_add(1).max(1);
        self.next_dab_job_seq
    }

    pub fn next_scene_id(&mut self) -> u64 {
        self.next_scene_seq = self.next_scene_seq.wrapping_add(1).max(1);
        self.next_scene_seq
    }

    pub fn next_ordinal(&mut self) -> u32 {
        self.next_ordinal = self.next_ordinal.wrapping_add(1).max(1);
        self.next_ordinal
    }

    pub fn cleared(&self) -> Self {
        let Self { next_attempt_seq, next_candidate_seq, next_target_generation, next_dab_job_seq, next_scene_seq, next_ordinal, .. } = *self;
        Self { next_attempt_seq, next_candidate_seq, next_target_generation, next_dab_job_seq, next_scene_seq, next_ordinal, ..Self::default() }
    }

    pub fn settle_pending(&self) -> bool {
        self.active_settle.is_some()
            || self.in_flight_settle.is_some()
            || self.prepared_settle.is_some()
            || !self.accepted_settles.is_empty()
    }

    pub fn has_settle_before(&self, target_generation: Option<u64>) -> bool {
        match target_generation {
            Some(g) => {
                self.active_settle.as_ref().is_some_and(|s| s.target_generation < g)
                    || self.in_flight_settle.as_ref().is_some_and(|(_, s)| s.target_generation < g)
                    || self.prepared_settle.as_ref().is_some_and(|(s, _)| s.target_generation < g)
                    || self.accepted_settles.iter().any(|s| s.target_generation < g)
            }
            None => self.settle_pending(),
        }
    }

    pub fn contact_generation_valid(&self, contact: &LiveContactMetadata) -> bool {
        contact.contact_generation == 0 || contact.contact_generation >= self.min_contact_generation
    }

    pub fn has_ready_settle(&self) -> bool {
        self.active_settle.as_ref().is_some_and(|settle| {
            settle.publication.failed()
                || (settle.stage == AttemptStage::FinalSubmitted && settle.publication.host_backed())
        })
    }

    pub fn has_ready_pending_original(&self) -> bool {
        self.pending_original.as_ref().is_some_and(|pending| {
            pending
                .publication
                .as_ref()
                .is_some_and(|pub_rev| pub_rev.host_backed() || pub_rev.failed())
        })
    }

    pub fn has_work_to_submit(&self) -> bool {
        self.pending_restore.is_some()
            || self.active_settle.as_ref().is_some_and(|s| s.stage == AttemptStage::Queued)
            || self.prepared_settle.is_some()
            || (self.active_settle.is_none() && self.in_flight_settle.is_none() && !self.accepted_settles.is_empty() && self.editable.is_some())
            || (!self.settle_pending()
                && self.editable.is_some()
                && self.active_preview.as_ref().is_some_and(|p| p.needs_submit && !p.fallback_on_release && p.pending_job_id.is_none()))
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
                .then(|| p.chosen_brush.as_ref().or(p.stroke.as_deref().map(|s| &s.brush)))
                .flatten();
        }
        self.editable
            .as_ref()
            .filter(|e| self.contact_generation_valid(&e.contact))
            .map(EditableStroke::accepted_brush)
    }

    pub fn has_ink_profile(&self, latest_provisional: Option<&ProvisionalLiveContact>) -> bool {
        if latest_provisional.is_some() { return false; }
        if let Some(p) = self.pending_original.as_ref() {
            return !p.invalidated && self.contact_generation_valid(&p.contact) && p.original_complete
                && p.stroke.as_deref().is_some_and(Stroke::has_ink_changes);
        }
        self.editable.as_ref().filter(|e| self.contact_generation_valid(&e.contact)).is_some_and(|e| e.stroke.has_ink_changes())
    }

    pub fn varying_tip_mask(&self, latest_provisional: Option<&ProvisionalLiveContact>) -> u16 {
        if latest_provisional.is_some() { return u16::from(layer_core::StrokeInkTip::ALL) * 0x101; }
        if let Some(p) = self.pending_original.as_ref() {
            return if !p.invalidated && self.contact_generation_valid(&p.contact) && p.original_complete {
                p.stroke.as_deref().map_or(0, Stroke::tip_variation_mask)
            } else { 0 };
        }
        self.editable.as_ref().filter(|e| self.contact_generation_valid(&e.contact))
            .map_or(0, |e| e.stroke.tip_variation_mask() & !e.accepted_tip_overrides)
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
        if self.in_flight_settle.as_ref().is_some_and(|(_, s)| s.target_generation == target_generation) {
            self.in_flight_settle = None;
            failed_any = true;
        }
        if self.prepared_settle.as_ref().is_some_and(|(s, _)| s.target_generation == target_generation) {
            self.prepared_settle = None;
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
        if let Some(split) = self.split.as_mut().filter(|split| split.target_generation == target_generation) {
            split.waiting = None;
        }
        if self
            .pending_dab_job
            .as_ref()
            .is_some_and(|j| j.target_generation == target_generation)
        {
            self.pending_dab_job = None;
        }
        if failed_any && notify {
            self.notices.push_back(LiveEditNotice::CouldNotRedraw);
        }
    }

    pub fn restore_last_good(&mut self) {
        let shown = self.transient_scene.take().is_some_and(|transient| transient.shown.is_some());
        let repair = std::mem::take(&mut self.repair_debt) || shown;
        let last_good = self.editable.as_ref().map(|e| (e.target, e.last_good_revision.clone()));
        if let Some((target, revision)) = last_good.filter(|_| repair) {
            self.pending_restore = Some((target, revision, self.next_attempt_id()));
        }
    }

    pub fn base_confirmed(&self) -> bool {
        self.transient_scene.as_ref().is_some_and(|t| t.base_confirmed)
    }

    pub fn note_shown_preview(&mut self, frame: LiveEditFrame) {
        if let Some(preview) = self.active_preview.as_ref().filter(|p| p.attempt == frame.attempt)
            && let Some(transient) = self.transient_scene.as_mut()
        {
            let redraw = preview
                .prepared
                .clone()
                .filter(|dabs| !dabs.0.is_stamp() && frame.mode == LiveEditFrameMode::Preview);
            transient.shown = Some(ShownLivePreview { frame, redraw });
        }
    }

    fn forget_undrawn_preview(&mut self) {
        if let Some(transient) = self.transient_scene.as_mut() {
            transient.shown.take_if(|_| !transient.base_confirmed);
        }
    }

    pub fn fall_back_on_release(&mut self) {
        if let Some(preview) = self.active_preview.as_mut() {
            preview.fallback_on_release = true;
            preview.needs_submit = false;
            preview.prepared = None;
        }
        self.restore_last_good();
    }

    pub fn refuse_preview(&mut self, attempt: StrokeId) {
        if self.active_preview.as_ref().is_some_and(|p| p.attempt == attempt) {
            self.forget_undrawn_preview();
            self.fall_back_on_release();
        }
    }

    pub fn confirm_base(&mut self, outcome: &LiveEditOutcome) {
        if outcome.drawn()
            && outcome.receipt.carried_before
            && let Some(transient) = self.transient_scene.as_mut().filter(|t| t.scene_id == outcome.receipt.scene)
        {
            transient.base_confirmed = true;
        }
    }

    pub fn handle_outcome(&mut self, outcome: LiveEditOutcome) {
        self.confirm_base(&outcome);
        let receipt = outcome.receipt;
        let current = self.transient_scene.as_ref().map(|t| t.scene_id);
        let Some(preview) = self.active_preview.as_mut().filter(|p| {
            (p.attempt, p.candidate, p.ordinal) == (receipt.attempt, receipt.candidate, receipt.ordinal) && current == Some(receipt.scene)
        }) else {
            return;
        };
        match outcome.kind {
            LiveEditOutcomeKind::Rendered | LiveEditOutcomeKind::IntentionalEmpty => {
                preview.needs_submit = false;
                preview.prepared.take_if(|prepared| prepared.0.is_stamp());
            }
            LiveEditOutcomeKind::Deferred => {
                preview.needs_submit = true;
                self.forget_undrawn_preview();
            }
            LiveEditOutcomeKind::Refused => self.refuse_preview(receipt.attempt),
        }
    }
}

pub fn is_live_edit_eligible(
    brush: &BrushSnapshot,
    _tool: StrokeTool,
    target: Option<SourceTarget>,
) -> bool {
    matches!(target, Some(SourceTarget::Paint(_) | SourceTarget::Coverage(_)))
        && brush.execution == BrushExecution::Dry
}

pub(crate) fn live_dab_is_fed(style: &DabStyle, dab: &Dab) -> bool {
    if style.execution == BrushExecution::Watercolor && style.mode == layer_render::DabMode::Paint {
        dab.contact[0] > 0.0 && dab.flow > 0.0 && layer_render::watercolor_dab_load(style, dab) > 0.0
    } else if style.contact.is_some_and(|c| c.dry.is_some()) {
        dab.contact[0] > 0.0 && dab.color_rgba_linear[3] > 0.0
    } else {
        layer_render::stamp_dab_is_fed(style.rendering.accumulation, dab)
    }
}

pub(crate) fn is_authorized(editor: &Editor, editable: &EditableStroke, target_generation: u64) -> bool {
    if editable.target_generation != target_generation {
        return false;
    }
    let doc = editor.document();
    if doc.owner != editable.owner
        || doc.try_drawing_target().ok() != Some(editable.target)
        || editor.can_redo()
    {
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
    if !owner.visible || doc.validate_content_write(editable.target).is_err() {
        return false;
    }
    let alpha_locked = !editable.target.is_coverage() && owner.alpha_locked;
    if alpha_locked && editable.raw_tool == StrokeTool::Eraser {
        return false;
    }
    if alpha_locked != editable.stroke.alpha_locked {
        return false;
    }
    if editable.target.is_coverage() {
        let inverted = owner.mask.as_ref().is_some_and(|m| m.inverted);
        if inverted != (editable.stroke.tool != editable.raw_tool) {
            return false;
        }
    }
    true
}

pub(crate) fn accepts_live_pigment(
    brush: &BrushSnapshot, tool: StrokeTool, target: SourceTarget, retouch: bool, down_alpha: f32,
) -> bool {
    tool == StrokeTool::Brush && matches!(target, SourceTarget::Paint(_)) && down_alpha > 0.0
        && !retouch && brush.follows_live_color()
}

fn ink_color_eligible(editable: &EditableStroke, brush: &BrushSnapshot, secondary: bool) -> bool {
    let (retouch, alpha) = (editable.stroke.retouch.is_some(), editable.contact.primary_color_linear[3]);
    accepts_live_pigment(&editable.stroke.brush, editable.stroke.tool, editable.target, retouch, alpha)
        && accepts_live_pigment(brush, editable.stroke.tool, editable.target, retouch, alpha)
        && (!secondary || (editable.stroke.brush.follows_live_secondary() && brush.follows_live_secondary()))
}

#[allow(clippy::type_complexity)]
pub(crate) fn resolve_live_brush_and_style(
    renderer: &impl layer_render::CanvasRenderer,
    doc: &Document,
    editable: &EditableStroke,
    candidate_brush: &BrushSnapshot,
    color_slot: Option<bool>,
    tip_overrides: u16,
) -> Option<(BrushSnapshot, DabStyle, (f32, [[f32; 4]; 2]), Option<LiveInkMap>)> {
    if !is_live_edit_eligible(candidate_brush, editable.raw_tool, Some(editable.target)) {
        return None;
    }
    let exact = editable.stroke.ordered_context.is_some_and(|ctx| ctx.exact);
    let guided = editable.stroke.ordered_context.is_some_and(|ctx| ctx.guided);
    let mut brush = crate::canvas::resolve_input_brush(
        candidate_brush,
        editable.tool_is_pen,
        exact,
        guided,
        editable.effective_tilt,
        Some(editable.input_scale),
    )
    .into_owned();
    if let Some(secondary) = color_slot {
        if !ink_color_eligible(editable, &brush, secondary) { return None; }
        if secondary {
            brush.color_rgba_linear = editable.contact.primary_color_linear;
            brush.color_dynamics.secondary_color_rgba_linear[3] =
                editable.accepted_secondary.unwrap_or(editable.stroke.brush.color_dynamics.secondary_color_rgba_linear)[3];
        } else {
            brush.color_rgba_linear[3] = editable.contact.primary_color_linear[3];
        }
    } else {
        brush.color_rgba_linear = editable.contact.primary_color_linear;
    }
    if color_slot != Some(true)
        && let Some(sec) = editable.accepted_secondary
        && brush.color_dynamics.secondary_color_source == layer_core::SecondColorSource::ColorPanel
    {
        brush.color_dynamics.secondary_color_rgba_linear = sec;
    }
    if editable.target.is_coverage() {
        brush = brush.normalized_for_mask();
        brush.color_rgba_linear = [1.0, 1.0, 1.0, editable.contact.primary_color_linear[3]];
        brush.color_dynamics = Default::default();
        brush.stabilization.strength = 0.0;
    }

    brush.prepare_motion_kernels(editable.stroke.brush.motion_kernels.0.as_ref());
    let (req_d, req_f) = (brush.resolved_diameter(), brush.flow.clamp(0.0, 1.0));
    let [ref_d, ref_f] = editable.ink_ref;
    let (down_d, down_f) = (editable.down_diameter, editable.stroke.brush.flow.clamp(0.0, 1.0));
    let has_changes = editable.stroke.has_ink_changes();
    if has_changes || down_d != ref_d || down_f != ref_f {
        brush.diameter = map_live_control_diameter(&brush, down_d, ref_d, req_d);
        brush.flow = map_live_flow(down_f, ref_f, req_f);
    }
    let mut style = crate::canvas::prepare_stroke_style(renderer, &mut brush, editable.stroke.tool);
    let req_scale = editable.stroke.ordered_context.map_or(1.0, |ctx| ctx.diameter_scale(&brush));
    if let Some(ctx) = editable.stroke.ordered_context { crate::canvas::size_for_view(renderer, ctx, &mut brush, &mut style, editable.stroke.tool); }
    let mut down_for_style = None;
    let mut down_ink = (brush.flow.clamp(0.0, 1.0), [brush.color_rgba_linear, brush.color_dynamics.secondary_color_rgba_linear]);
    let mut ink_map = None;
    if has_changes {
        if req_d == ref_d && req_scale == editable.ink_scale { brush.diameter = editable.stroke.brush.diameter; }
        let down = layer_core::StrokeInk::from_brush(&editable.stroke.brush);
        let second_flow = editable.stroke.brush.second_brush.as_ref().map(|s| (s.brush.flow, s.main_flow));
        let mut down_brush = brush.clone();
        if let (Some((f, mf)), Some(s)) = (second_flow, down_brush.second_brush.as_mut()) { (s.brush.flow, s.main_flow) = (f, mf); }
        down_ink = (down_brush.flow.clamp(0.0, 1.0), [down.color, down.secondary]);
        let ([lc, ls], space) = (stroke_last_ink(&editable.stroke, editable.last_ink), doc.composition().color.space);
        let (rc, rs) = (brush.color_rgba_linear, brush.color_dynamics.secondary_color_rgba_linear);
        down_brush.color_rgba_linear = if rc[..3] != lc[..3] { crate::brush::ColorSlotShift::new(space, lc, rc).apply(space, down.color) } else { down.color };
        down_brush.color_dynamics.secondary_color_rgba_linear = if rs[..3] != ls[..3] { crate::brush::ColorSlotShift::new(space, ls, rs).apply(space, down.secondary) } else { down.secondary };
        style = crate::canvas::stroke_style(renderer, &down_brush, editable.stroke.tool);
        down_for_style = Some(down_brush);
        ink_map = Some(LiveInkMap { ref_diameter: ref_d, ref_flow: ref_f, req_diameter: req_d, req_flow: req_f, down_scale: editable.ink_scale, req_scale, tip_overrides });
    }
    style.stroke_color = Some(DabGenerator::stroke_color_for(
        doc.composition().color.space,
        editable.seed_stroke_id,
        down_for_style.as_ref().unwrap_or(&brush),
    ));
    style.alpha_locked = editable.stroke.alpha_locked;
    style.blend_space = editable.stroke.blend_space;
    style.selection = editable.stroke.selection.clone();
    style.paper = style
        .needs_document_paper()
        .then(|| editable.stroke.paper.clone().unwrap_or_else(|| doc.paper_binding(editable.target)));
    style.grain_seed = Some(editable.seed_stroke_id.0);
    style.symmetry = editable.stroke.symmetry.map(|guide| layer_render::DabSymmetry { guide, placed: false });

    if !is_live_edit_eligible(
        &brush,
        editable.raw_tool,
        Some(editable.target),
    ) {
        return None;
    }
    Some((brush, style, down_ink, ink_map))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn stage_tapered_stroke(
    points: &[layer_core::StrokePoint],
    taper_cuts: &[u32],
    ink_changes: &[(u32, layer_core::StrokeInk)],
    mut rests: &[(u32, u32)],
    pen_up: bool,
    brush: &BrushSnapshot,
    generator: &mut DabGenerator,
    max_dabs: Option<usize>,
) -> Option<HeldStroke> {
    let count = points.len() as u32;
    let whole = [count];
    let mut replica = HeldStroke::with_cuts(if taper_cuts.is_empty() {
        &whole
    } else {
        taper_cuts
    });
    let mut fed = Vec::new();
    let mut staged_count = 0usize;
    for (index, &point) in points.iter().enumerate() {
        let end = index as u32 + 1;
        generator.advance_ink(index, ink_changes, brush);
        if pen_up && end == count {
            generator.append_end(point, brush, &mut fed);
        } else {
            generator.append_committed(point, brush, &mut fed);
        }
        generator.append_rests_after(end, &mut rests, brush, &mut fed);
        staged_count = staged_count.saturating_add(fed.len());
        if generator.budget_exceeded()
            || max_dabs.is_some_and(|limit| staged_count.saturating_add(generator.pending_second_dabs()) > limit)
        {
            return None;
        }
        replica.stage(generator, fed.drain(..), end);
        if replica.at_cut(end) && (end < count || replica.finishes_alone(end)) {
            replica.seal();
        }
    }
    generator.finish(brush, &mut fed);
    staged_count = staged_count.saturating_add(fed.len());
    if generator.budget_exceeded()
        || max_dabs.is_some_and(|limit| staged_count.saturating_add(generator.pending_second_dabs()) > limit)
    {
        return None;
    }
    replica.stage(generator, fed.drain(..), count);
    replica.seal();
    Some(replica)
}

type LiveInkProfile<'a> = (
    layer_core::StrokeInk, [[f32; 4]; 2], Option<(f32, Option<f32>)>,
    &'a [(u32, layer_core::StrokeInk)], Option<&'a Arc<[layer_core::TimedInkChange]>>, [f32; 2], LiveInkMap,
);

fn map_live_control_diameter(brush: &BrushSnapshot, orig_ctrl: f32, ref_d: f32, req_d: f32) -> f32 {
    if req_d == ref_d { return orig_ctrl; }
    let ctrl = if ref_d <= 0.0 { req_d } else { (f64::from(orig_ctrl) * f64::from(req_d) / f64::from(ref_d)) as f32 };
    let ctrl = ctrl.clamp(0.5, layer_core::MAX_CHOSEN_BRUSH_DIAMETER);
    let (lo, hi) = brush.size_bounds_for(ctrl);
    ctrl.clamp(lo, hi).clamp(0.01, layer_core::MAX_BRUSH_DIAMETER)
}

fn map_live_doc_diameter(brush: &BrushSnapshot, orig_doc: f32, map: LiveInkMap) -> f32 {
    let same_d = map.req_diameter == map.ref_diameter;
    if same_d && map.req_scale == map.down_scale { return orig_doc; }
    let orig_ctrl = (f64::from(orig_doc) / f64::from(map.down_scale.max(f32::EPSILON))) as f32;
    let ctrl = if same_d {
        orig_ctrl
    } else if map.ref_diameter <= 0.0 {
        map.req_diameter
    } else {
        (f64::from(orig_ctrl) * f64::from(map.req_diameter) / f64::from(map.ref_diameter)) as f32
    }
    .clamp(if same_d { 0.0 } else { 0.5 }, layer_core::MAX_CHOSEN_BRUSH_DIAMETER);
    let doc = (f64::from(ctrl) * f64::from(map.req_scale)) as f32;
    let (lo, hi) = brush.size_bounds_for(doc);
    doc.clamp(lo, hi).clamp(0.01, layer_core::MAX_BRUSH_DIAMETER)
}

fn map_live_flow(orig: f32, ref_f: f32, req_f: f32) -> f32 {
    let (a, v) = (ref_f.clamp(0.0, 1.0), req_f.clamp(0.0, 1.0));
    if v == a { return orig; }
    let (x, a, v) = (f64::from(orig.clamp(0.0, 1.0)), f64::from(a), f64::from(v));
    let mapped = if v > a && x >= a { v + (x - a) * (1.0 - v) / (1.0 - a) } else { x * (v / a) };
    (mapped as f32).clamp(0.0, 1.0)
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn scale_live_down(
    brush: &BrushSnapshot, down: layer_core::StrokeInk, second_flow: Option<(f32, Option<f32>)>,
    changes: &[(u32, layer_core::StrokeInk)], timed: Option<&Arc<[layer_core::TimedInkChange]>>,
    orig_rates: [f32; 2], map: LiveInkMap,
) -> (BrushSnapshot, Option<Vec<(u32, layer_core::StrokeInk)>>, Option<Arc<[layer_core::TimedInkChange]>>) {
    let mut down_brush = brush.clone();
    if let (Some((f, mf)), Some(s)) = (second_flow, down_brush.second_brush.as_mut()) { (s.brush.flow, s.main_flow) = (f, mf); }
    (down_brush.color_rgba_linear, down_brush.color_dynamics.secondary_color_rgba_linear) = (down.color, down.secondary);
    let same_d = map.req_diameter == map.ref_diameter && map.req_scale == map.down_scale;
    let same_f = map.req_flow.clamp(0.0, 1.0) == map.ref_flow.clamp(0.0, 1.0);
    let new_rates = brush_spray_rates(&down_brush);
    let remap = |e: layer_core::TimedInkChange| {
        let (orig_r, new_r) = (orig_rates[usize::from(e.second)], new_rates[usize::from(e.second)]);
        if orig_r == new_r || new_r <= 0.0 { e } else {
            let ordinal = (f64::from(e.elapsed_micros.saturating_sub(1)) * f64::from(new_r) / 1_000_000.0).floor().min(f64::from(u32::MAX)) as u32;
            layer_core::TimedInkChange { ordinal, ..e }
        }
    };
    let (m_ovr, l_ovr, slice) = (map.tip_overrides as u8, (map.tip_overrides >> 8) as u8, timed.map_or(&[][..], |t| t.as_ref()));
    let clears_real = map.tip_overrides != 0 && changes.iter().any(|(_, i)| (i.tip.mask & m_ovr) | (i.linked.mask & l_ovr) != 0);
    let clears_timed = map.tip_overrides != 0 && slice.iter().any(|e| e.ink.tip.mask & if e.second { l_ovr } else { m_ovr } != 0);
    if same_d && same_f && !clears_real && !clears_timed {
        let tm = timed.filter(|t| !t.is_empty()).map(|t| if orig_rates == new_rates { Arc::clone(t) } else { t.iter().copied().map(remap).collect() });
        return (down_brush, None, tm);
    }
    let scale = |i: layer_core::StrokeInk, t_ovr: u8| layer_core::StrokeInk {
        diameter: if same_d { i.diameter } else { map_live_doc_diameter(brush, i.diameter, map) },
        flow: if same_f { i.flow } else { map_live_flow(i.flow, map.ref_flow, map.req_flow) },
        tip: i.tip.clear(t_ovr), linked: i.linked.clear(l_ovr), ..i
    };
    let scaled = (!changes.is_empty() && (!same_d || !same_f || clears_real)).then(|| changes.iter().map(|&(idx, i)| (idx, scale(i, m_ovr))).collect());
    let tm = (!slice.is_empty()).then(|| if same_d && same_f && !clears_timed && orig_rates == new_rates { Arc::clone(timed.unwrap()) }
        else { slice.iter().copied().map(|e| { let e = remap(e); layer_core::TimedInkChange { ink: scale(e.ink, if e.second { l_ovr } else { m_ovr }), ..e } }).collect() });
    (down_brush, scaled, tm)
}

#[allow(clippy::too_many_arguments)]
fn generate_live_dabs(
    points: &[layer_core::StrokePoint],
    taper_cuts: &[u32],
    live_holds: &[(u32, u32)],
    original_ink: Option<LiveInkProfile<'_>>,
    pen_up: bool,
    barrel_twist: bool,
    ordered_context: Option<layer_core::OrderedStrokeContext>,
    seed_stroke_id: StrokeId,
    brush: &BrushSnapshot,
    space: layer_core::color::RgbSpace,
    max_dabs: usize,
) -> Result<(Vec<Dab>, Rect), LiveEditNotice> {
    let mut scaled_brush = None;
    let scaled_changes;
    let mut timed_schedule = None;
    let mut color_shift = None;
    let (brush, ink_changes): (&BrushSnapshot, &[(u32, layer_core::StrokeInk)]) = match original_ink {
        Some((down, [orig_last_c, orig_last_s], second_flow, changes, timed, orig_rates, ink_map)) if !changes.is_empty() || timed.is_some_and(|t| !t.is_empty()) => {
            let (req_c, req_s) = (brush.color_rgba_linear, brush.color_dynamics.secondary_color_rgba_linear);
            let (same_c, same_s) = (req_c[..3] == orig_last_c[..3], req_s[..3] == orig_last_s[..3]);
            if !same_c || !same_s {
                color_shift = Some([
                    (!same_c).then(|| crate::brush::ColorSlotShift::new(space, orig_last_c, req_c)),
                    (!same_s).then(|| crate::brush::ColorSlotShift::new(space, orig_last_s, req_s)),
                ]);
            }
            let (down_brush, scaled, tm) = scale_live_down(brush, down, second_flow, changes, timed, orig_rates, ink_map);
            (scaled_changes, timed_schedule) = (scaled, tm);
            (scaled_brush.insert(down_brush), scaled_changes.as_deref().unwrap_or(changes))
        }
        _ => (brush, &[]),
    };
    let mut generator = DabGenerator::new(space);
    let ctx = ordered_context.unwrap_or_else(|| layer_core::OrderedStrokeContext::for_view(true, brush.stabilization.input_scale, 1.0));
    generator.reset_for_stroke_with_context(seed_stroke_id, brush, ctx);
    generator.set_timed_schedule(timed_schedule);
    generator.set_color_shift(color_shift);
    generator.set_barrel_twist(barrel_twist);
    generator.set_dab_budget(Some(max_dabs));
    generator.begin_taper(brush);
    let mut dabs = Vec::new();
    if points.is_empty() {
        return Ok((dabs, Rect::EMPTY));
    }
    if crate::brush::tapers(brush) {
        let mut replica = stage_tapered_stroke(points, taper_cuts, ink_changes, live_holds, pen_up, brush, &mut generator, Some(max_dabs))
            .ok_or(LiveEditNotice::TooManyDabs)?;
        let mut exceeded = false;
        replica.release(&generator, brush, Release::All, |slice| {
            if dabs.len().saturating_add(slice.len()) > max_dabs {
                exceeded = true;
            } else {
                dabs.extend_from_slice(slice);
            }
        });
        if exceeded || generator.budget_exceeded() {
            return Err(LiveEditNotice::TooManyDabs);
        }
    } else {
        let mut exceeded = false;
        generator.append_points_with_ink_checked(points, 0, ink_changes, live_holds, brush, pen_up, &mut dabs, |g, out| {
            g.drain_second(out);
            exceeded = g.budget_exceeded() || out.len() > max_dabs;
            !exceeded
        });
        if exceeded { return Err(LiveEditNotice::TooManyDabs); }
        generator.finish(brush, &mut dabs);
    }
    generator.drain_second(&mut dabs);
    if generator.budget_exceeded() || dabs.len() > max_dabs {
        return Err(LiveEditNotice::TooManyDabs);
    }
    let bounds = damage_for_dabs(&dabs);
    Ok((dabs, bounds))
}

#[derive(serde::Serialize, serde::Deserialize)]
struct LiveEditDabRequest {
    points: Vec<layer_core::StrokePoint>,
    taper_cuts: Vec<u32>,
    live_holds: Vec<(u32, u32)>,
    pen_up: bool,
    barrel_twist: bool,
    #[serde(default)]
    ordered_context: Option<layer_core::OrderedStrokeContext>,
    seed_stroke_id: u64,
    brush_json: Vec<u8>,
    space: layer_core::color::RgbSpace,
    max_dabs: usize,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct LiveEditInkSuffix {
    down: layer_core::StrokeInk, last: [[f32; 4]; 2], second_flow: Option<(f32, Option<f32>)>,
    changes: Vec<(u32, layer_core::StrokeInk)>,
    #[serde(default)] timed: Vec<layer_core::TimedInkChange>,
    #[serde(default)] orig_rates: [f32; 2],
    ink_map: LiveInkMap,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct LiveEditTipSuffix { overrides: u16, tips: Vec<(u32, layer_core::StrokeInkTip)> }

type PackedDab = ([f32; 32], f32, f32, f32, bool, Option<[[f32; 4]; 2]>);

#[derive(serde::Serialize, serde::Deserialize)]
struct LiveEditDabReply {
    result: Result<(Vec<PackedDab>, Rect), LiveEditNotice>,
}

fn pack_dab(d: Dab) -> PackedDab {
    ([
        d.center.x, d.center.y, d.radii[0], d.radii[1], d.rotation[0], d.rotation[1],
        d.motion[0], d.motion[1], d.color_rgba_linear[0], d.color_rgba_linear[1],
        d.color_rgba_linear[2], d.color_rgba_linear[3], d.flow, d.hardness,
        d.texture_sign[0], d.texture_sign[1], d.material[0], d.material[1], d.material[2],
        d.material[3], d.previous[0], d.previous[1], d.previous[2], d.previous[3],
        d.contact[0], d.contact[1], d.contact[2], d.contact[3],
        d.previous_contact[0], d.previous_contact[1], d.previous_contact[2], d.previous_contact[3],
    ], d.dilution, d.live.size_scale, d.live.strength, d.live.run_start, d.live.base_colors())
}

fn unpack_dab((w, dilution, size_scale, strength, run_start, colors): PackedDab) -> Dab {
    Dab {
        center: layer_core::Point { x: w[0], y: w[1] },
        radii: [w[2], w[3]],
        rotation: [w[4], w[5]],
        motion: [w[6], w[7]],
        color_rgba_linear: [w[8], w[9], w[10], w[11]],
        flow: w[12],
        hardness: w[13],
        texture_sign: [w[14], w[15]],
        material: [w[16], w[17], w[18], w[19]],
        previous: [w[20], w[21], w[22], w[23]],
        contact: [w[24], w[25], w[26], w[27]],
        previous_contact: [w[28], w[29], w[30], w[31]],
        dilution,
        live: layer_render::DabLive { size_scale, strength, run_start, ..Default::default() }.with_base_colors(colors),
    }
}

pub fn live_edit_dabs_worker_job(input: Vec<u8>) -> Result<Vec<u8>, String> {
    let (req, consumed): (LiveEditDabRequest, _) =
        bincode::serde::decode_from_slice(&input, bincode::config::standard())
            .map_err(|e| e.to_string())?;
    let suffix: Option<LiveEditInkSuffix> = if consumed < input.len() {
        let (mut s, used): (LiveEditInkSuffix, _) =
            bincode::serde::decode_from_slice(&input[consumed..], bincode::config::standard())
                .map_err(|e| e.to_string())?;
        let tail = consumed + used;
        if tail < input.len() {
            let (ext, ext_used): (LiveEditTipSuffix, _) =
                bincode::serde::decode_from_slice(&input[tail..], bincode::config::standard())
                    .map_err(|e| e.to_string())?;
            let (main_len, total) = (s.changes.len() + s.timed.len(), 2 * s.changes.len() + s.timed.len());
            if tail + ext_used != input.len() || ext.tips.len() > total || ext.overrides & !0x7f7f != 0 {
                return Err("malformed tip suffix".into());
            }
            let mut prev = None;
            for (pos, tip) in ext.tips {
                let pos = pos as usize;
                if pos >= total || prev.is_some_and(|p| pos <= p)
                    || tip.mask == 0 || tip.mask & !layer_core::StrokeInkTip::ALL != 0
                    || (tip.mask & layer_core::StrokeInkTip::HARDNESS != 0 && !(0.0..=1.0).contains(&tip.hardness))
                    || (tip.mask & layer_core::StrokeInkTip::ASPECT != 0 && !(0.02..=50.0).contains(&tip.aspect))
                    || (tip.mask & layer_core::StrokeInkTip::ANGLE != 0 && !tip.angle.is_finite())
                    || (0..2).any(|i| (tip.mask & layer_core::StrokeInkTip::scatter_bit(i) != 0 && !(0.0..=layer_core::MAX_BRUSH_SCATTER_DIAMETERS).contains(&tip.scatter[i]))
                        || (tip.mask & layer_core::StrokeInkTip::shift_bit(i) != 0 && !(-layer_core::MAX_BRUSH_SHIFT_DIAMETERS..=layer_core::MAX_BRUSH_SHIFT_DIAMETERS).contains(&tip.shift[i])))
                {
                    return Err("invalid tip suffix entry".into());
                }
                prev = Some(pos);
                if pos < s.changes.len() { s.changes[pos].1.tip = tip; } else if pos < main_len { s.timed[pos - s.changes.len()].ink.tip = tip; } else { s.changes[pos - main_len].1.linked = tip; }
            }
            s.ink_map.tip_overrides = ext.overrides;
        }
        Some(s)
    } else {
        None
    };
    let mut brush: BrushSnapshot = serde_json::from_slice(&req.brush_json).map_err(|e| e.to_string())?;
    brush.prepare_motion_kernels(None);
    let timed_arc: Option<Arc<[layer_core::TimedInkChange]>> = suffix.as_ref().filter(|s| !s.timed.is_empty()).map(|s| Arc::from(s.timed.as_slice()));
    let original_ink = suffix.as_ref().map(|s| (s.down, s.last, s.second_flow, s.changes.as_slice(), timed_arc.as_ref(), s.orig_rates, s.ink_map));
    let result = generate_live_dabs(
        &req.points, &req.taper_cuts, &req.live_holds, original_ink, req.pen_up, req.barrel_twist,
        req.ordered_context, StrokeId(req.seed_stroke_id), &brush, req.space, req.max_dabs,
    )
    .map(|(dabs, bounds)| (dabs.into_iter().map(pack_dab).collect(), bounds));
    bincode::serde::encode_to_vec(&LiveEditDabReply { result }, bincode::config::standard())
        .map_err(|e| e.to_string())
}

fn contact_touched_pages(
    dabs: &[Dab],
    extent: [u32; 2],
) -> std::collections::BTreeSet<[u32; 2]> {
    let mut pages = std::collections::BTreeSet::new();
    let tile = TILE_SIZE;
    for dab in dabs {
        if dab.is_second_tip() {
            continue;
        }
        let b = dab.bounds();
        if b.is_empty() {
            continue;
        }
        let min_x = b.min.x.floor().max(0.0) as u32;
        let min_y = b.min.y.floor().max(0.0) as u32;
        let max_x = (b.max.x.ceil().max(0.0) as u32).min(extent[0]);
        let max_y = (b.max.y.ceil().max(0.0) as u32).min(extent[1]);
        if min_x >= max_x || min_y >= max_y {
            continue;
        }
        for py in (min_y / tile)..max_y.div_ceil(tile) {
            for px in (min_x / tile)..max_x.div_ceil(tile) {
                pages.insert([px, py]);
            }
        }
    }
    pages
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
    let pages = if style.is_stamp() {
        let pad = layer_render::stamp_conservative_reduced_pad(style, editable.target.is_coverage());
        stamp_touched_pages(style, dabs, extent, pad)
    } else {
        contact_touched_pages(dabs, extent)
    };
    let bytes_per_pixel: u64 = if editable.target.is_coverage() { 4 } else { 8 };
    let capture_bytes = (pages.len() as u64)
        .saturating_mul(u64::from(TILE_SIZE) * u64::from(TILE_SIZE) * bytes_per_pixel);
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
    scene_id: u64,
) -> Option<TransientScene> {
    let mut transient = doc.clone();
    transient
        .apply(Edit::SetRaster {
            target,
            revision: before.clone(),
        })
        .ok()?;
    let mut ctx = context;
    ctx.retain_effects(&transient.artwork);
    Some(TransientScene { scene_id, scene: transient.snapshot_with_context(ctx), shown: None, base_confirmed: false })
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
    LiveEditFrame::new(attempt, 0, target, LiveEditFrameMode::Restore)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::type_complexity)]
    fn bits(dab: Dab) -> ([u32; 32], u32, u32, u32, bool, Option<[[u32; 4]; 2]>) {
        let (values, dilution, size_scale, strength, run_start, colors) = pack_dab(dab);
        (
            values.map(f32::to_bits),
            dilution.to_bits(),
            size_scale.to_bits(),
            strength.to_bits(),
            run_start,
            colors.map(|p| p.map(|c| c.map(f32::to_bits))),
        )
    }

    fn rich_stroke_points() -> Vec<layer_core::StrokePoint> {
        (0..12)
            .map(|i| {
                let t = i as f32 / 11.0;
                layer_core::StrokePoint {
                    position: layer_core::Point {
                        x: 24.25 + t * 213.75 + (t * 4.0).sin() * 17.5,
                        y: 61.5 + t * 94.25 + (t * 3.0).cos() * 23.25,
                    },
                    pressure: (0.18 + 0.78 * (t * std::f32::consts::PI).sin()).clamp(0.05, 1.0),
                    tilt: [0.15 + 0.35 * t, -0.22 + 0.41 * t],
                    twist: -0.75 + 2.1 * t,
                    elapsed_micros: i * 8_333,
                }
            })
            .collect()
    }

    fn rich_stroke(brush: &BrushSnapshot, pen_up: bool, barrel_twist: bool, taper_cuts: &[u32]) -> Arc<Stroke> {
        let mut stroke = Stroke::new(
            StrokeId(42),
            SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
            StrokeTool::Brush,
            brush.clone(),
            rich_stroke_points(),
        )
        .unwrap();
        stroke.pen_up = pen_up;
        stroke.barrel_twist = barrel_twist;
        stroke.taper_cuts = Arc::from(taper_cuts);
        Arc::new(stroke)
    }

    fn assert_wire_matches_run(label: &str, job: LiveEditDabJob) {
        let direct = job.clone().run().0;
        let request = job.encode_request().unwrap_or_else(|e| panic!("{label}: encode failed: {e}"));
        let reply = live_edit_dabs_worker_job(request);
        let via_wire = LiveEditDabJob::decode_reply(reply).0;
        match (direct, via_wire) {
            (Ok((a_dabs, a_bounds)), Ok((b_dabs, b_bounds))) => {
                assert!(!a_dabs.is_empty(), "{label}: expected non-empty dabs");
                assert_eq!(a_dabs.len(), b_dabs.len(), "{label}: dab count mismatch");
                for (index, (a, b)) in a_dabs.iter().zip(b_dabs.iter()).enumerate() {
                    assert_eq!(
                        bits(*a),
                        bits(*b),
                        "{label}: dab {index} bits differed",
                    );
                }
                assert_eq!(
                    [a_bounds.min.x, a_bounds.min.y, a_bounds.max.x, a_bounds.max.y].map(f32::to_bits),
                    [b_bounds.min.x, b_bounds.min.y, b_bounds.max.x, b_bounds.max.y].map(f32::to_bits),
                    "{label}: bounds bits differed",
                );
            }
            (Err(a), Err(b)) => assert_eq!(a, b, "{label}: error notice mismatch"),
            (a, b) => panic!("{label}: outcome mismatch: direct={a:?} wire={b:?}"),
        }
    }

    #[test]
    fn dab_wire_pack_preserves_every_field() {
        let pair = [[0.25, 0.5, 0.75, 1.0], [0.1, 0.9, 0.3, 0.8]];
        let dab = Dab {
            center: layer_core::Point { x: 1.0, y: 2.0 },
            radii: [3.0, 4.0],
            rotation: [5.0, 6.0],
            dilution: 33.0, motion: [7.0, 8.0],
            color_rgba_linear: [9.0, 10.0, 11.0, 12.0],
            flow: 13.0,
            hardness: 14.0,
            texture_sign: [15.0, 16.0],
            material: [17.0, 18.0, 19.0, 20.0],
            previous: [21.0, 22.0, 23.0, 24.0],
            contact: [25.0, 26.0, 27.0, 28.0],
            previous_contact: [29.0, 30.0, 31.0, 32.0],
            live: layer_render::DabLive { size_scale: 1.5, strength: 0.42, run_start: true, ..Default::default() }.with_base_colors(Some(pair)),
        };
        let packed = pack_dab(dab);
        let unpacked = unpack_dab(packed);
        assert_eq!(unpacked, dab);
        assert_eq!(bits(unpacked), bits(dab));
        assert_eq!(unpacked.live.size_scale.to_bits(), 1.5_f32.to_bits());
        assert_eq!(unpacked.live.strength.to_bits(), 0.42_f32.to_bits());
        assert_eq!(unpacked.live.base_strength(), Some(0.42));
        assert!(unpacked.live.run_start);
        assert_eq!(unpacked.live.base_colors(), Some(pair));
        let zero_strength = Dab { live: layer_render::DabLive { strength: 0.0, ..Default::default() }, ..dab };
        let unpacked_zero = unpack_dab(pack_dab(zero_strength));
        assert_eq!(unpacked_zero.live.strength.to_bits(), 0.0_f32.to_bits());
        assert_eq!(unpacked_zero.live.base_strength(), Some(0.0));
        assert_eq!(unpacked_zero.live.base_colors(), None);
        let plain = Dab { live: Default::default(), ..dab };
        assert_eq!(bits(unpack_dab(pack_dab(plain))).0, bits(dab).0);
        assert_eq!(unpack_dab(pack_dab(plain)).live, layer_render::DabLive::default());
        assert_eq!(unpack_dab(pack_dab(plain)).live.base_strength(), None);
        assert_eq!(unpack_dab(pack_dab(plain)).live.base_colors(), None);
        assert_eq!(bits(unpack_dab(pack_dab(plain))).5, None);
    }

    #[test]
    fn live_edit_dab_job_wire_round_trip_is_bit_identical_to_run() {
        use layer_core::{
            AssetId, BrushColorDynamics, BrushCurve, BrushGrain, BrushMapping, BrushPath,
            BrushSecond, BrushSensor, BrushShape, BrushTaper, BrushTarget, BrushTip,
            BrushTipOrder, DefaultBrushPreset, GrainBlendMode, GrainPlacement, SecondBrushJoin,
            TaperMode, color::RgbSpace, default_brush,
        };

        let rich_dynamics = BrushColorDynamics {
            secondary_color_source: layer_core::SecondColorSource::Brush,
            secondary_color_rgba_linear: [0.13, 0.47, 0.89, 1.0],
            classic_second_color_mix: true,
            stamp_hue_jitter: 0.17,
            stamp_saturation_jitter: 0.23,
            stamp_lightness_jitter: 0.19,
            stamp_secondary_jitter: 0.37,
            stroke_hue_jitter: 0.11,
            stroke_saturation_jitter: 0.13,
            stroke_lightness_jitter: 0.09,
            stroke_secondary_jitter: 0.29,
        };

        let mut charcoal = default_brush(DefaultBrushPreset::Charcoal);
        charcoal.color_rgba_linear = [0.71, 0.21, 0.09, 1.0];
        charcoal.color_dynamics = rich_dynamics;
        charcoal.taper = BrushTaper {
            mode: TaperMode::Fixed,
            fixed_widths: [3.5, 4.25],
            proportional_shares: [0.0, 0.0],
            pointiness: 0.65,
        };
        let charcoal_stroke = rich_stroke(&charcoal, true, true, &[5, 10]);
        assert_wire_matches_run(
            "charcoal",
            LiveEditDabJob {
                id: 1,
                target_generation: 1,
                is_settle: false,
                stroke: charcoal_stroke,
                live_holds: Arc::from([]),
                last_ink: None,
                ink_map: None,
                seed_stroke_id: StrokeId(101),
                brush: charcoal,
                space: RgbSpace::Srgb,
                max_dabs: LIVE_PREVIEW_MAX_DABS,
            },
        );

        let mut ink = default_brush(DefaultBrushPreset::BrushedInk);
        ink.color_rgba_linear = [0.15, 0.58, 0.34, 1.0];
        ink.color_dynamics = rich_dynamics;
        ink.taper = BrushTaper {
            mode: TaperMode::Proportional,
            fixed_widths: [0.0, 0.0],
            proportional_shares: [0.22, 0.31],
            pointiness: 0.42,
        };
        let ink_stroke = rich_stroke(&ink, true, true, &[6]);
        assert_wire_matches_run(
            "brushed_ink",
            LiveEditDabJob {
                id: 2,
                target_generation: 2,
                is_settle: true,
                stroke: ink_stroke,
                live_holds: Arc::from([]),
                last_ink: None,
                ink_map: None,
                seed_stroke_id: StrokeId(202),
                brush: ink,
                space: RgbSpace::DisplayP3,
                max_dabs: MAX_LIVE_EDIT_DABS,
            },
        );

        let mut second_tip_brush = default_brush(DefaultBrushPreset::Paintbrush);
        second_tip_brush.tip = BrushTip::Masks {
            assets: Arc::from([AssetId::from("tip-a"), AssetId::from("tip-b")]),
            order: BrushTipOrder::Random,
        };
        second_tip_brush.diameter = 37.0 / 3.0;
        second_tip_brush.spacing = 0.17;
        second_tip_brush.aspect = 0.63;
        second_tip_brush.angle_radians = std::f32::consts::FRAC_PI_6;
        second_tip_brush.color_rgba_linear = [0.64, 0.12, 0.77, 1.0];
        second_tip_brush.color_dynamics = rich_dynamics;
        second_tip_brush.grain = Some(BrushGrain {
            depth: 0.73,
            texture: Some(AssetId::from("grain-tex")),
            placement: GrainPlacement::PerStroke,
            mode: GrainBlendMode::Multiply,
            scale: 1.37,
            rotation_radians: 0.41,
            brightness: 0.08,
            contrast: 0.21,
            invert: true,
            offset_jitter: true,
            scale_with_size: 0.5,
            rotate_with_stroke: 0.35,
            tilt_size_compression: true,
            ..BrushGrain::paper(0.73)
        });
        second_tip_brush.shape = BrushShape {
            count: 3,
            count_jitter: 0.4,
            size_jitter: 0.25,
            rotation_jitter: 0.55,
            follow_direction: 0.8,
            follow_tilt: 0.45,
            follow_twist: 0.6,
            flip_x_probability: 0.35,
            flip_y_probability: 0.25,
            initial_direction: true,
            tilt_gradation: 0.3,
            ..BrushShape::default()
        };
        second_tip_brush.path = BrushPath {
            spacing_jitter: 0.2,
            jitter_along: 0.35,
            jitter_across: 0.45,
            scatter_radial: true,
            ..BrushPath::default()
        };
        second_tip_brush.taper = BrushTaper {
            mode: TaperMode::Fixed,
            fixed_widths: [2.75, 5.25],
            proportional_shares: [0.0, 0.0],
            pointiness: 0.7,
        };
        second_tip_brush.mappings = Arc::from([
            BrushMapping::pressure_size(),
            BrushMapping {
                sensor: BrushSensor::TiltMagnitude,
                target: BrushTarget::Flow,
                output_scale: 0.65,
                output_bias: 0.35,
                curve: BrushCurve {
                    samples: std::array::from_fn(|i| (i as f32 / 15.0).powf(0.75)),
                },
                ..BrushMapping::pressure_size()
            },
            BrushMapping {
                sensor: BrushSensor::Twist,
                target: BrushTarget::Rotation,
                output_scale: 1.0,
                output_bias: 0.0,
                ..BrushMapping::pressure_size()
            },
        ]);
        second_tip_brush.second_brush = Some({
            let mut second = BrushSecond {
                join: SecondBrushJoin::Multiply,
                strength: 0.68,
                size_ratio: 1.35,
                ..Default::default()
            };
            second.brush.tip = BrushTip::Mask(AssetId::from("second-tip-mask"));
            second.brush.spacing = 0.28;
            second.brush.aspect = 1.0 / 0.72;
            second.brush.angle_radians = 0.44;
            second.brush.shape.follow_direction = 0.5;
            second.brush.shape.rotation_jitter = 0.31;
            second.brush.path.jitter_along = 0.22;
            second.brush.path.jitter_across = 0.33;
            second.brush.shape.count = 2;
            second
        });

        let pen_up_stroke = rich_stroke(&second_tip_brush, true, true, &[4, 9]);
        let tapered_second_job = LiveEditDabJob {
            id: 3,
            target_generation: 3,
            is_settle: true,
            stroke: Arc::clone(&pen_up_stroke),
            live_holds: Arc::from([]),
            last_ink: None,
            ink_map: None,
            seed_stroke_id: StrokeId(303),
            brush: second_tip_brush.clone(),
            space: RgbSpace::Srgb,
            max_dabs: MAX_LIVE_EDIT_DABS,
        };
        let tapered_second_dabs = tapered_second_job.clone().run().0.unwrap().0;
        assert!(tapered_second_dabs.iter().any(|d| d.is_second_tip()));
        assert_wire_matches_run("second_tip_pen_up_taper", tapered_second_job);

        let mut untapered_second = second_tip_brush.clone();
        untapered_second.taper.mode = TaperMode::Off;
        let pen_down_stroke = rich_stroke(&untapered_second, false, false, &[]);
        let untapered_second_job = LiveEditDabJob {
            id: 4,
            target_generation: 4,
            is_settle: false,
            stroke: pen_down_stroke,
            live_holds: Arc::from([]),
            last_ink: None,
            ink_map: None,
            seed_stroke_id: StrokeId(404),
            brush: untapered_second.clone(),
            space: RgbSpace::Srgb,
            max_dabs: LIVE_PREVIEW_MAX_DABS,
        };
        let untapered_second_dabs = untapered_second_job.clone().run().0.unwrap().0;
        assert!(untapered_second_dabs.iter().any(|d| d.is_second_tip()));
        assert_wire_matches_run("second_tip_pen_down", untapered_second_job);

        let mut dense_second = untapered_second;
        dense_second.spacing = 10.0;
        let dense_sec = dense_second.second_brush.as_mut().unwrap();
        dense_sec.brush.spacing = 0.05;
        dense_sec.brush.shape.count = 4;
        let dense_stroke = rich_stroke(&dense_second, true, false, &[]);
        let budget_hit = LiveEditDabJob {
            id: 8,
            target_generation: 8,
            is_settle: false,
            stroke: dense_stroke,
            live_holds: Arc::from([]),
            last_ink: None,
            ink_map: None,
            seed_stroke_id: StrokeId(808),
            brush: dense_second,
            space: RgbSpace::Srgb,
            max_dabs: 10,
        }
        .run()
        .0;
        assert_eq!(budget_hit, Err(LiveEditNotice::TooManyDabs));

        assert_wire_matches_run(
            "too_many_dabs_error",
            LiveEditDabJob {
                id: 5,
                target_generation: 5,
                is_settle: false,
                stroke: pen_up_stroke,
                live_holds: Arc::from([]),
                last_ink: None,
                ink_map: None,
                seed_stroke_id: StrokeId(505),
                brush: second_tip_brush,
                space: RgbSpace::Srgb,
                max_dabs: 2,
            },
        );

        let mut airbrush = default_brush(DefaultBrushPreset::Airbrush);
        airbrush.path.continuous_rate_hz = 60.0;
        airbrush.taper.mode = TaperMode::Off;
        let airbrush_stroke = rich_stroke(&airbrush, true, false, &[]);
        let no_hold_dabs = LiveEditDabJob {
            id: 6,
            target_generation: 6,
            is_settle: true,
            stroke: Arc::clone(&airbrush_stroke),
            live_holds: Arc::from([]),
            last_ink: None,
            ink_map: None,
            seed_stroke_id: StrokeId(606),
            brush: airbrush.clone(),
            space: RgbSpace::Srgb,
            max_dabs: MAX_LIVE_EDIT_DABS,
        }
        .run()
        .0
        .unwrap()
        .0
        .len();
        let timed_job = LiveEditDabJob {
            id: 7,
            target_generation: 7,
            is_settle: true,
            stroke: airbrush_stroke,
            live_holds: Arc::from([(1, 250_000), (1, 350_000)]),
            last_ink: None,
            ink_map: None,
            seed_stroke_id: StrokeId(606),
            brush: airbrush,
            space: RgbSpace::Srgb,
            max_dabs: MAX_LIVE_EDIT_DABS,
        };
        let with_hold_dabs = timed_job.clone().run().0.unwrap().0.len();
        assert!(with_hold_dabs > no_hold_dabs + 5);
        assert_wire_matches_run("timed_airbrush_with_holds", timed_job);

        for (label, preset, id, seed) in [
            ("wet_oil_paint", DefaultBrushPreset::HogFlat, 9, 909),
            ("smudge_textured_blender", DefaultBrushPreset::TexturedSmear, 10, 1010),
        ] {
            let mut brush = default_brush(preset);
            brush.stabilization.strength = 0.0;
            let stroke = rich_stroke(&brush, true, false, &[]);
            assert_wire_matches_run(
                label,
                LiveEditDabJob {
                    id,
                    target_generation: id,
                    is_settle: true,
                    stroke,
                    live_holds: Arc::from([]),
                    last_ink: None,
                    ink_map: None,
                    seed_stroke_id: StrokeId(seed),
                    brush,
                    space: RgbSpace::Srgb,
                    max_dabs: MAX_LIVE_EDIT_DABS,
                },
            );
        }

        let mut wet_live = default_brush(DefaultBrushPreset::HogFlat);
        wet_live.diameter = 24.0;
        wet_live.flow = 0.4;
        wet_live.color_rgba_linear = [0.85, 0.15, 0.1, 1.0];
        wet_live.stabilization.strength = 0.0;
        let down = layer_core::StrokeInk::from_brush(&wet_live);
        let wet_changes = Arc::from([
            (0u32, down),
            (2, layer_core::StrokeInk { diameter: 48.0, flow: 0.0, color: [0.1, 0.25, 0.9, 1.0], ..down }),
            (5, layer_core::StrokeInk { diameter: 60.0, flow: 0.85, color: [0.1, 0.25, 0.9, 1.0], ..down }),
            (7, layer_core::StrokeInk { diameter: 60.0, flow: 0.85, color: [0.1, 0.25, 0.9, 1.0], ..down }),
            (10, down),
            (11, down),
        ]);
        let mut wet_stroke = Stroke::new_with_timed_ink(
            StrokeId(1111),
            SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
            StrokeTool::Brush,
            wet_live.clone(),
            rich_stroke_points(),
            Some(wet_changes),
            None,
        )
        .unwrap();
        wet_stroke.pen_up = true;
        let wet_job = LiveEditDabJob {
            id: 11,
            target_generation: 11,
            is_settle: true,
            stroke: Arc::new(wet_stroke),
            live_holds: Arc::from([]),
            last_ink: Some([down.color, down.secondary]),
            ink_map: Some(LiveInkMap {
                ref_diameter: down.diameter, ref_flow: down.flow,
                req_diameter: down.diameter, req_flow: down.flow,
                down_scale: 1.0, req_scale: 1.0, tip_overrides: 0,
            }),
            seed_stroke_id: StrokeId(1111),
            brush: wet_live,
            space: RgbSpace::Srgb,
            max_dabs: MAX_LIVE_EDIT_DABS,
        };
        let wet_direct = wet_job.clone().run().0.unwrap().0;
        assert!(wet_direct.iter().any(|d| d.live.base_strength() == Some(0.85)));
        assert!(wet_direct.iter().any(|d| d.live.run_start));
        assert!(wet_direct.iter().any(|d| d.live.base_colors().is_some()));
        assert!(wet_direct.iter().any(|d| d.live.base_colors().is_none() && d.live.base_strength().is_none()));
        assert_wire_matches_run("wet_oil_live_varied", wet_job);
    }

    #[test]
    fn live_edit_eligibility_covers_every_stamp_preset_and_excludes_non_stamp_engines() {
        use layer_core::{CoverageHandle, DefaultBrushPreset, PaintHandle, default_brush};
        let paint = Some(SourceTarget::Paint(PaintHandle::from_index(1)));
        let mask = Some(SourceTarget::Coverage(CoverageHandle::from_index(1)));
        let mut stamp_wet_count = 0usize;
        let mut non_stamp_count = 0usize;
        for preset in DefaultBrushPreset::ALL {
            let brush = default_brush(preset);
            let expect = brush.execution == BrushExecution::Dry;
            if brush.is_stamp() && brush.mixes_stamp_paint() {
                stamp_wet_count += 1;
            }
            if !expect {
                non_stamp_count += 1;
            }
            for target in [paint, mask] {
                assert_eq!(
                    is_live_edit_eligible(&brush, StrokeTool::Brush, target),
                    expect,
                    "{preset:?} on {target:?}"
                );
            }
            assert!(!is_live_edit_eligible(&brush, StrokeTool::Brush, None));
        }
        assert!(stamp_wet_count >= 14);
        assert!(non_stamp_count >= 40);

        let mut imported_wet = default_brush(DefaultBrushPreset::HogFlat);
        imported_wet.wet_mix = default_brush(DefaultBrushPreset::TexturedSmear).wet_mix;
        assert!(is_live_edit_eligible(&imported_wet, StrokeTool::Brush, paint));
        assert!(is_live_edit_eligible(&imported_wet, StrokeTool::Brush, mask));
    }

    #[test]
    fn live_edit_reproduces_multi_diameter_tapered_strokes_via_worker_job() {
        use layer_core::{
            BrushBlendMode, BrushCombine, BrushCurve, BrushMapping, BrushSensor, BrushTaper, BrushTarget,
            DefaultBrushPreset, TaperMode, color::RgbSpace, default_brush,
        };
        let mut marker_130 = default_brush(DefaultBrushPreset::Monoline);
        marker_130.diameter = 8.0;
        marker_130.stabilization.strength = 0.0;
        marker_130.rendering.blend_mode = BrushBlendMode::Multiply;
        marker_130.taper = BrushTaper { mode: TaperMode::Auto, ..BrushTaper::default() };
        marker_130.taper = marker_130.taper_for_input(false);
        marker_130.mappings = Arc::from([
            BrushMapping {
                sensor: BrushSensor::Pressure,
                target: BrushTarget::Diameter,
                combine: BrushCombine::Multiply,
                input_min: 0.0,
                input_max: 1.0,
                output_scale: 0.0,
                output_bias: 1.0,
                curve: BrushCurve::LINEAR, rule: None,
            },
            BrushMapping {
                sensor: BrushSensor::Speed,
                target: BrushTarget::Diameter,
                combine: BrushCombine::Multiply,
                input_min: 0.0,
                input_max: 85.0,
                output_scale: -0.16,
                output_bias: 1.16,
                curve: BrushCurve::LINEAR, rule: None,
            },
        ]);

        let mut dagger_138 = default_brush(DefaultBrushPreset::GPen);
        dagger_138.diameter = 62.0;
        dagger_138.opacity = 0.96;
        dagger_138.stabilization.strength = 0.0;
        dagger_138.taper = BrushTaper { mode: TaperMode::Auto, ..BrushTaper::default() };
        dagger_138.taper = dagger_138.taper_for_input(false);
        dagger_138.mappings = Arc::from([
            BrushMapping {
                sensor: BrushSensor::Pressure,
                target: BrushTarget::Diameter,
                combine: BrushCombine::Multiply,
                input_min: 0.0,
                input_max: 1.0,
                output_scale: 0.965,
                output_bias: 0.035,
                curve: BrushCurve::LINEAR, rule: None,
            },
            BrushMapping {
                sensor: BrushSensor::Speed,
                target: BrushTarget::Diameter,
                combine: BrushCombine::Multiply,
                input_min: 110.0,
                input_max: 600.0,
                output_scale: -0.42,
                output_bias: 1.0,
                curve: BrushCurve::LINEAR, rule: None,
            },
        ]);

        let mut blotty_139 = default_brush(DefaultBrushPreset::BlottyInk);
        blotty_139.diameter = 54.0;
        blotty_139.shape.size_jitter = 0.1;
        blotty_139.stabilization.strength = 0.0;
        blotty_139.taper = BrushTaper { mode: TaperMode::Auto, ..BrushTaper::default() };
        blotty_139.taper = blotty_139.taper_for_input(false);
        blotty_139.mappings = Arc::from([
            BrushMapping {
                sensor: BrushSensor::Pressure,
                target: BrushTarget::Diameter,
                combine: BrushCombine::Multiply,
                input_min: 0.0,
                input_max: 1.0,
                output_scale: 0.94,
                output_bias: 0.06,
                curve: BrushCurve::LINEAR, rule: None,
            },
            BrushMapping {
                sensor: BrushSensor::Speed,
                target: BrushTarget::Diameter,
                combine: BrushCombine::Multiply,
                input_min: 125.0,
                input_max: 680.0,
                output_scale: -0.35,
                output_bias: 1.0,
                curve: BrushCurve::LINEAR, rule: None,
            },
            BrushMapping {
                sensor: BrushSensor::TiltMagnitude,
                target: BrushTarget::Diameter,
                combine: BrushCombine::Multiply,
                input_min: 0.2,
                input_max: 1.0,
                output_scale: 0.52,
                output_bias: 1.0,
                curve: BrushCurve::LINEAR, rule: None,
            },
            BrushMapping {
                sensor: BrushSensor::StrokeDistance,
                target: BrushTarget::Diameter,
                combine: BrushCombine::Multiply,
                input_min: 0.0,
                input_max: 720.0,
                output_scale: -0.33,
                output_bias: 1.0,
                curve: BrushCurve::LINEAR, rule: None,
            },
        ]);

        for (label, original) in [
            ("marker_130", marker_130),
            ("dagger_138", dagger_138),
            ("blotty_139", blotty_139),
        ] {
            let mut resized = original.clone();
            resized.diameter *= 1.35;
            for (case, edited) in [("same", &original), ("resized", &resized)] {
                let tag = format!("{label}_{case}");
                let stroke = rich_stroke(&original, true, true, &[6, 12]);
                let job = LiveEditDabJob {
                    id: 88,
                    target_generation: 4,
                    is_settle: true,
                    stroke: stroke.clone(),
                    live_holds: Arc::from([]),
                    last_ink: None,
                    ink_map: None,
                    seed_stroke_id: StrokeId(808),
                    brush: edited.clone(),
                    space: RgbSpace::Srgb,
                    max_dabs: MAX_LIVE_EDIT_DABS,
                };
                assert_wire_matches_run(&tag, job.clone());
                let (dabs, _) = job.run().0.unwrap();

                let mut independent = (*stroke).clone();
                independent.id = StrokeId(808);
                independent.brush = edited.clone();
                independent.taper_cuts = Arc::from([]);
                let mut expected = Vec::new();
                crate::brush::DabGenerator::generate(&independent, RgbSpace::Srgb, &mut expected);
                assert_eq!(dabs.len(), expected.len(), "{tag} dab count");
                for (index, (a, b)) in dabs.iter().zip(&expected).enumerate() {
                    assert_eq!(
                        bits(*a),
                        bits(*b),
                        "{tag} dab {index} mismatch"
                    );
                }
                assert!(
                    dabs.first().unwrap().radii[0] < dabs[dabs.len() / 2].radii[0] * 0.5,
                    "{tag} start must taper"
                );
            }
        }
    }

    #[test]
    fn live_edit_wire_round_trip_keeps_scaled_normal_second_tip_flow() {
        let second = BrushSnapshot {
            flow: 0.6,
            spacing: 0.25,
            mappings: Arc::from([]),
            ..Default::default()
        };
        let own = BrushSnapshot {
            flow: 0.8,
            spacing: 0.25,
            mappings: Arc::from([]),
            second_brush: Some(layer_core::BrushSecond {
                brush: Box::new(second),
                join: layer_core::SecondBrushJoin::Normal,
                strength: 0.7,
                size_ratio: 1.0,
                size_offset: 0.0,
                main_size: None,
                main_flow: Some(0.8),
            }),
            ..Default::default()
        };
        let tenth = BrushSnapshot { flow: 0.08, ..own.clone() };
        let stroke = rich_stroke(&own, true, false, &[]);
        let job = LiveEditDabJob {
            id: 91,
            target_generation: 5,
            is_settle: true,
            stroke,
            live_holds: Arc::from([]),
            last_ink: None,
            ink_map: None,
            seed_stroke_id: StrokeId(909),
            brush: tenth,
            space: layer_core::color::RgbSpace::Srgb,
            max_dabs: MAX_LIVE_EDIT_DABS,
        };
        assert_wire_matches_run("normal_second_tip_ten_percent", job.clone());
        let (dabs, _) = job.run().0.unwrap();
        let main_flow = dabs.iter().find(|d| !d.is_second_tip()).expect("main dab").flow;
        let second_flow = dabs.iter().find(|d| d.is_second_tip()).expect("second dab").flow;
        assert!((main_flow - 0.08).abs() < 1e-4, "main flow {main_flow}");
        assert!((second_flow - 0.06).abs() < 1e-4, "second flow {second_flow}");
    }

    #[test]
    fn live_edit_wire_round_trip_matches_gpen_size_profile_identity_and_scaled() {
        let mut down_brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        down_brush.diameter = 8.0;
        down_brush.stabilization.strength = 0.0;
        let pts: Vec<_> = (0..12u32)
            .map(|i| layer_core::StrokePoint {
                position: layer_core::Point { x: 40.0 + i as f32 * 8.0, y: 80.0 },
                pressure: 1.0,
                tilt: [0.0; 2],
                twist: 0.0,
                elapsed_micros: i * 4_000,
            })
            .collect();
        let changes: Arc<[(u32, layer_core::StrokeInk)]> = Arc::from([
            (4, layer_core::StrokeInk { diameter: 8.0, ..layer_core::StrokeInk::from_brush(&down_brush) }),
            (5, layer_core::StrokeInk { diameter: 24.0, ..layer_core::StrokeInk::from_brush(&down_brush) }),
        ]);
        let stroke = Arc::new(
            Stroke::new_with_ink(
                StrokeId(950),
                SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
                StrokeTool::Brush,
                down_brush.clone(),
                pts,
                Some(changes),
            )
            .unwrap(),
        );

        let mut expected = Vec::new();
        crate::brush::DabGenerator::generate(&stroke, layer_core::color::RgbSpace::Srgb, &mut expected);

        let identity_job = LiveEditDabJob {
            id: 92,
            target_generation: 6,
            is_settle: true,
            stroke: stroke.clone(),
            live_holds: Arc::from([]),
            last_ink: None,
            ink_map: Some(LiveInkMap {
                ref_diameter: 24.0, ref_flow: down_brush.flow,
                req_diameter: 24.0, req_flow: down_brush.flow,
                down_scale: 1.0, req_scale: 1.0, tip_overrides: 0,
            }),
            seed_stroke_id: StrokeId(950),
            brush: down_brush.clone(),
            space: layer_core::color::RgbSpace::Srgb,
            max_dabs: MAX_LIVE_EDIT_DABS,
        };
        assert_wire_matches_run("gpen_size_profile_identity", identity_job.clone());
        let (identity_dabs, _) = identity_job.run().0.unwrap();
        assert_eq!(identity_dabs.len(), expected.len());
        for (i, (a, b)) in identity_dabs.iter().zip(&expected).enumerate() {
            assert_eq!(bits(*a), bits(*b), "identity dab {i} must match bitwise");
        }

        let halved_down = BrushSnapshot { diameter: 4.0, ..down_brush.clone() };
        let scaled_job = LiveEditDabJob {
            id: 93,
            target_generation: 6,
            is_settle: true,
            stroke,
            live_holds: Arc::from([]),
            last_ink: None,
            ink_map: Some(LiveInkMap {
                ref_diameter: 24.0, ref_flow: down_brush.flow,
                req_diameter: 12.0, req_flow: down_brush.flow,
                down_scale: 1.0, req_scale: 1.0, tip_overrides: 0,
            }),
            seed_stroke_id: StrokeId(950),
            brush: halved_down,
            space: layer_core::color::RgbSpace::Srgb,
            max_dabs: MAX_LIVE_EDIT_DABS,
        };
        assert_wire_matches_run("gpen_size_profile_scaled_24_to_12", scaled_job.clone());
        let (scaled_dabs, _) = scaled_job.run().0.unwrap();
        assert!((scaled_dabs.first().unwrap().radii[0] * 2.0 - 4.0).abs() < 1e-3);
        assert!((scaled_dabs.last().unwrap().radii[0] * 2.0 - 12.0).abs() < 1e-3);

        let mut screen_chosen = down_brush;
        screen_chosen.options = Some(Arc::new(layer_core::BrushOptions { screen_size: true, ..Default::default() }));
        let zoom_ctx = layer_core::OrderedStrokeContext::for_view(true, 0.33, 1.0);
        let zoom_scale = zoom_ctx.diameter_scale(&screen_chosen);
        let screen_down = zoom_ctx.sized(&screen_chosen).unwrap();
        let screen_peak_doc = (24.0 * zoom_scale).clamp(0.01, layer_core::MAX_BRUSH_DIAMETER);
        let screen_changes: Arc<[(u32, layer_core::StrokeInk)]> = Arc::from([
            (4, layer_core::StrokeInk { diameter: screen_down.resolved_diameter(), ..layer_core::StrokeInk::from_brush(&screen_down) }),
            (5, layer_core::StrokeInk { diameter: screen_peak_doc, ..layer_core::StrokeInk::from_brush(&screen_down) }),
        ]);
        let screen_pts: Vec<_> = (0..12u32)
            .map(|i| layer_core::StrokePoint {
                position: layer_core::Point { x: 40.0 + i as f32 * 8.0, y: 80.0 },
                pressure: 1.0,
                tilt: [0.0; 2],
                twist: 0.0,
                elapsed_micros: i * 4_000,
            })
            .collect();
        let mut screen_stroke = Stroke::new_with_ink(
            StrokeId(951),
            SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
            StrokeTool::Brush,
            screen_down.clone(),
            screen_pts,
            Some(screen_changes),
        )
        .unwrap();
        screen_stroke.ordered_context = Some(zoom_ctx);
        let screen_stroke = Arc::new(screen_stroke);
        let mut screen_expected = Vec::new();
        crate::brush::DabGenerator::generate(&screen_stroke, layer_core::color::RgbSpace::Srgb, &mut screen_expected);
        let screen_identity_job = LiveEditDabJob {
            id: 94,
            target_generation: 7,
            is_settle: true,
            stroke: screen_stroke.clone(),
            live_holds: Arc::from([]),
            last_ink: None,
            ink_map: Some(LiveInkMap {
                ref_diameter: 24.0, ref_flow: screen_chosen.flow,
                req_diameter: 24.0, req_flow: screen_chosen.flow,
                down_scale: zoom_scale, req_scale: zoom_scale, tip_overrides: 0,
            }),
            seed_stroke_id: StrokeId(951),
            brush: screen_down,
            space: layer_core::color::RgbSpace::Srgb,
            max_dabs: MAX_LIVE_EDIT_DABS,
        };
        assert_wire_matches_run("gpen_screen_size_zoom_033_identity", screen_identity_job.clone());
        let (screen_id_dabs, _) = screen_identity_job.run().0.unwrap();
        assert!(screen_id_dabs.iter().all(|d| !d.is_uniform_change()));
        assert_eq!(screen_id_dabs.len(), screen_expected.len());
        for (i, (a, b)) in screen_id_dabs.iter().zip(&screen_expected).enumerate() {
            assert_eq!(bits(*a), bits(*b), "zoom 0.33 screen-sized identity dab {i} must match bitwise");
        }

        let screen_half_down = zoom_ctx.sized(&BrushSnapshot { diameter: 4.0, ..screen_chosen.clone() }).unwrap();
        let screen_half_job = LiveEditDabJob {
            id: 95,
            target_generation: 7,
            is_settle: true,
            stroke: screen_stroke,
            live_holds: Arc::from([]),
            last_ink: None,
            ink_map: Some(LiveInkMap {
                ref_diameter: 24.0, ref_flow: screen_chosen.flow,
                req_diameter: 12.0, req_flow: screen_chosen.flow,
                down_scale: zoom_scale, req_scale: zoom_scale, tip_overrides: 0,
            }),
            seed_stroke_id: StrokeId(951),
            brush: screen_half_down,
            space: layer_core::color::RgbSpace::Srgb,
            max_dabs: MAX_LIVE_EDIT_DABS,
        };
        assert_wire_matches_run("gpen_screen_size_zoom_033_scaled_24_to_12", screen_half_job.clone());
        let (screen_half_dabs, _) = screen_half_job.run().0.unwrap();
        assert!((screen_half_dabs.first().unwrap().radii[0] * 2.0 - 4.0 * zoom_scale).abs() < 1e-2);
        assert!((screen_half_dabs.last().unwrap().radii[0] * 2.0 - 12.0 * zoom_scale).abs() < 1e-2);

        let mut spray = BrushSnapshot { diameter: 20.0, flow: 0.8, ..Default::default() };
        spray.path.continuous_rate_hz = 50.0;
        let down = layer_core::StrokeInk::from_brush(&spray);
        let timed_in: Arc<[layer_core::TimedInkChange]> = Arc::from([layer_core::TimedInkChange {
            point_count: 2, rest_sample: 1, ordinal: 1, elapsed_micros: 20_000, silence_micros: 0, second: false, ink: down,
        }]);
        let (_, _, timed_out) = scale_live_down(
            &spray, down, None, &[], Some(&timed_in), [50.0, 0.0],
            LiveInkMap { ref_diameter: 20.0, ref_flow: 0.8, req_diameter: 20.0, req_flow: 0.8, down_scale: 1.0, req_scale: 1.0, tip_overrides: 0 },
        );
        assert!(Arc::ptr_eq(timed_out.as_ref().unwrap(), &timed_in), "unchanged rate and scale must pass input Arc through");
    }

    #[test]
    fn live_edit_tip_wire_round_trip_overrides_malformed_extensions_and_zero_overhead() {
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Airbrush);
        brush.tip = layer_core::BrushTip::AnalyticEllipse;
        brush.diameter = 24.0;
        brush.hardness = 0.9;
        brush.flow = 0.8;
        brush.spacing = 0.25;
        brush.path.continuous_rate_hz = 100.0;
        brush.stabilization.strength = 0.0;
        brush.mappings = Arc::from([]);
        let down = layer_core::StrokeInk::from_brush(&brush);
        let soft = layer_core::StrokeInk { tip: layer_core::StrokeInkTip::with_hardness(0.1), ..down };
        let mid = layer_core::StrokeInk { tip: layer_core::StrokeInkTip::with_hardness(0.45), ..down };
        let pts: Vec<_> = (0..8u32).map(|i| layer_core::StrokePoint {
            position: layer_core::Point { x: 40.0 + i as f32 * 16.0, y: 80.0 },
            pressure: 1.0, tilt: [0.0; 2], twist: 0.0, elapsed_micros: i * 10_000,
        }).collect();

        let plain_changes: Arc<[(u32, layer_core::StrokeInk)]> = Arc::from([(0, down), (4, layer_core::StrokeInk { diameter: 36.0, ..down })]);
        let plain_stroke = Arc::new(Stroke::new_with_ink(
            StrokeId(960), SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)), StrokeTool::Brush, brush.clone(), pts.clone(), Some(plain_changes),
        ).unwrap());
        let plain_job = LiveEditDabJob {
            id: 1, target_generation: 1, is_settle: true, stroke: plain_stroke, live_holds: Arc::from([]), last_ink: None,
            ink_map: Some(LiveInkMap { ref_diameter: 36.0, ref_flow: 0.8, req_diameter: 36.0, req_flow: 0.8, down_scale: 1.0, req_scale: 1.0, tip_overrides: 0 }),
            seed_stroke_id: StrokeId(960), brush: brush.clone(), space: layer_core::color::RgbSpace::Srgb, max_dabs: MAX_LIVE_EDIT_DABS,
        };
        let plain_bytes = plain_job.encode_request().unwrap();
        let (_, req_used): (LiveEditDabRequest, _) = bincode::serde::decode_from_slice(&plain_bytes, bincode::config::standard()).unwrap();
        let (_, suf_used): (LiveEditInkSuffix, _) = bincode::serde::decode_from_slice(&plain_bytes[req_used..], bincode::config::standard()).unwrap();
        assert_eq!(req_used + suf_used, plain_bytes.len(), "unmarked ink appends zero tip suffix bytes");
        assert_wire_matches_run("plain_no_tip_suffix", plain_job);

        let changes: Arc<[(u32, layer_core::StrokeInk)]> = Arc::from([(1, down), (3, soft), (6, down)]);
        let timed: Arc<[layer_core::TimedInkChange]> = Arc::from([
            layer_core::TimedInkChange { rest_sample: 0, point_count: 1, silence_micros: 120_000, ordinal: 1, elapsed_micros: 20_000, second: false, ink: mid },
            layer_core::TimedInkChange { rest_sample: 0, point_count: 1, silence_micros: 120_000, ordinal: 1, elapsed_micros: 20_000, second: true, ink: soft },
        ]);
        let stroke = Arc::new(Stroke::new_with_timed_ink(
            StrokeId(961), SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)), StrokeTool::Brush, brush.clone(), pts, Some(changes), Some(timed.clone()),
        ).unwrap());
        let base_job = LiveEditDabJob {
            id: 2, target_generation: 1, is_settle: true, stroke, live_holds: Arc::from([(1, 130_000)]), last_ink: None,
            ink_map: Some(LiveInkMap { ref_diameter: 24.0, ref_flow: 0.8, req_diameter: 24.0, req_flow: 0.8, down_scale: 1.0, req_scale: 1.0, tip_overrides: 0 }),
            seed_stroke_id: StrokeId(961), brush: brush.clone(), space: layer_core::color::RgbSpace::Srgb, max_dabs: MAX_LIVE_EDIT_DABS,
        };
        assert_wire_matches_run("varied_tip_identity", base_job.clone());
        let (id_dabs, _) = base_job.clone().run().0.unwrap();
        assert!(id_dabs.iter().any(|d| (d.hardness - 0.1).abs() < 1e-3), "identity preserves soft hardness");
        assert!(id_dabs.iter().any(|d| (d.hardness - 0.45).abs() < 1e-3), "identity preserves timed hardness");
        assert!(id_dabs.iter().any(|d| (d.hardness - 0.9).abs() < 1e-3), "identity preserves down/return hardness");

        let mut size_brush = brush.clone();
        size_brush.diameter = 48.0;
        let size_job = LiveEditDabJob {
            brush: size_brush,
            ink_map: Some(LiveInkMap { ref_diameter: 24.0, ref_flow: 0.8, req_diameter: 48.0, req_flow: 0.8, down_scale: 1.0, req_scale: 1.0, tip_overrides: 0 }),
            ..base_job.clone()
        };
        assert_wire_matches_run("varied_tip_size_only", size_job.clone());
        let (size_dabs, _) = size_job.run().0.unwrap();
        assert!(size_dabs.iter().any(|d| (d.hardness - 0.1).abs() < 1e-3) && size_dabs.iter().all(|d| (d.radii[0] * 2.0 - 48.0).abs() < 1e-2));

        let mut flat_brush = brush.clone();
        flat_brush.hardness = 0.65;
        let override_job = LiveEditDabJob {
            brush: flat_brush,
            ink_map: Some(LiveInkMap {
                ref_diameter: 24.0, ref_flow: 0.8, req_diameter: 24.0, req_flow: 0.8, down_scale: 1.0, req_scale: 1.0,
                tip_overrides: u16::from(layer_core::StrokeInkTip::HARDNESS),
            }),
            ..base_job.clone()
        };
        assert_wire_matches_run("varied_tip_hardness_override", override_job.clone());
        let (flat_dabs, _) = override_job.run().0.unwrap();
        assert!(flat_dabs.iter().all(|d| (d.hardness - 0.65).abs() < 1e-4), "override clears both real and timed tip hardness");

        let rich_a = layer_core::StrokeInk { tip: layer_core::StrokeInkTip { mask: layer_core::StrokeInkTip::ALL, hardness: 0.2, aspect: 2.5, angle: 0.6, scatter: [0.3, 0.6], shift: [0.25, -0.5] }, ..down };
        let rich_b = layer_core::StrokeInk { tip: layer_core::StrokeInkTip { mask: layer_core::StrokeInkTip::ALL, hardness: 0.5, aspect: 0.5, angle: -0.6, scatter: [0.1, 0.2], shift: [-0.25, 0.5] }, ..down };
        let rich_pts: Vec<_> = (0..8u32).map(|i| layer_core::StrokePoint {
            position: layer_core::Point { x: 40.0 + i as f32 * 16.0, y: 80.0 },
            pressure: 1.0, tilt: [0.0; 2], twist: 0.0, elapsed_micros: i * 10_000,
        }).collect();
        let rich_stroke = Arc::new(Stroke::new_with_ink(
            StrokeId(962), SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)), StrokeTool::Brush, brush.clone(), rich_pts,
            Some(Arc::from([(0, down), (2, rich_a), (5, rich_b), (7, down)])),
        ).unwrap());
        let rich_job = LiveEditDabJob {
            id: 3, target_generation: 1, is_settle: true, stroke: rich_stroke, live_holds: Arc::from([]), last_ink: None,
            ink_map: Some(LiveInkMap { ref_diameter: 24.0, ref_flow: 0.8, req_diameter: 24.0, req_flow: 0.8, down_scale: 1.0, req_scale: 1.0, tip_overrides: 0 }),
            seed_stroke_id: StrokeId(962), brush: brush.clone(), space: layer_core::color::RgbSpace::Srgb, max_dabs: MAX_LIVE_EDIT_DABS,
        };
        assert_wire_matches_run("rich_tip_identity", rich_job.clone());
        let (rich_dabs, _) = rich_job.clone().run().0.unwrap();
        let mut bigger = brush.clone();
        bigger.diameter = 48.0;
        let size_amend = LiveEditDabJob {
            brush: bigger,
            ink_map: Some(LiveInkMap { ref_diameter: 24.0, ref_flow: 0.8, req_diameter: 48.0, req_flow: 0.8, down_scale: 1.0, req_scale: 1.0, tip_overrides: 0 }),
            ..rich_job.clone()
        };
        assert_wire_matches_run("rich_tip_size_preserves_placement", size_amend.clone());
        let (sz_dabs, _) = size_amend.run().0.unwrap();
        assert!(sz_dabs.iter().any(|d| (d.center.y - 80.0).abs() > 12.0), "Size amendment keeps live scatter/shift");
        let mut flat_aspect = brush.clone();
        flat_aspect.aspect = 1.5;
        let aspect_override = LiveEditDabJob {
            brush: flat_aspect,
            ink_map: Some(LiveInkMap { ref_diameter: 24.0, ref_flow: 0.8, req_diameter: 24.0, req_flow: 0.8, down_scale: 1.0, req_scale: 1.0, tip_overrides: u16::from(layer_core::StrokeInkTip::ASPECT) }),
            ..rich_job.clone()
        };
        assert_wire_matches_run("rich_tip_aspect_override", aspect_override.clone());
        let (ao_dabs, _) = aspect_override.run().0.unwrap();
        assert!(ao_dabs.iter().all(|d| (d.radii[0] / d.radii[1] - 1.5).abs() < 1e-3));
        assert!(ao_dabs.iter().any(|d| (d.hardness - 0.2).abs() < 0.05) && ao_dabs.iter().any(|d| d.rotation[1].atan2(d.rotation[0]).abs() > 0.3));
        assert!(ao_dabs.iter().any(|d| (d.center.y - 80.0).abs() > 6.0));
        let mut flat_place = brush.clone();
        flat_place.path.jitter_along = 0.0;
        flat_place.path.jitter_across = 0.0;
        flat_place.path.shift = [0.0, 0.0];
        let place_override = LiveEditDabJob {
            brush: flat_place,
            ink_map: Some(LiveInkMap { ref_diameter: 24.0, ref_flow: 0.8, req_diameter: 24.0, req_flow: 0.8, down_scale: 1.0, req_scale: 1.0, tip_overrides: u16::from(layer_core::StrokeInkTip::PLACEMENT) }),
            ..rich_job.clone()
        };
        assert_wire_matches_run("rich_tip_placement_override", place_override.clone());
        let (po_dabs, _) = place_override.run().0.unwrap();
        assert!(po_dabs.iter().all(|d| (d.center.y - 80.0).abs() < 1e-3) && rich_dabs.iter().any(|d| (d.center.y - 80.0).abs() > 6.0));
        assert!(po_dabs.iter().any(|d| (d.hardness - 0.2).abs() < 0.05) && po_dabs.iter().any(|d| d.rotation[1].atan2(d.rotation[0]).abs() > 0.3));
        assert_eq!(LiveBrushEdit::Replace(Box::new(brush.clone())).tip_overrides(), u16::from(layer_core::StrokeInkTip::ALL) * 0x101);

        let (_, _, kept_arc) = scale_live_down(
            &brush, down, None, &[], Some(&timed), [100.0, 0.0],
            LiveInkMap { ref_diameter: 24.0, ref_flow: 0.8, req_diameter: 24.0, req_flow: 0.8, down_scale: 1.0, req_scale: 1.0, tip_overrides: 0 },
        );
        assert!(Arc::ptr_eq(kept_arc.as_ref().unwrap(), &timed));
        let (_, _, cleared_arc) = scale_live_down(
            &brush, down, None, &[], Some(&timed), [100.0, 0.0],
            LiveInkMap {
                ref_diameter: 24.0, ref_flow: 0.8, req_diameter: 24.0, req_flow: 0.8, down_scale: 1.0, req_scale: 1.0,
                tip_overrides: u16::from(layer_core::StrokeInkTip::HARDNESS) * 0x101,
            },
        );
        assert!(!Arc::ptr_eq(cleared_arc.as_ref().unwrap(), &timed));
        assert!(cleared_arc.unwrap().iter().all(|e| e.ink.tip.is_empty()));

        let valid_bytes = base_job.encode_request().unwrap();
        let (_, r_used): (LiveEditDabRequest, _) = bincode::serde::decode_from_slice(&valid_bytes, bincode::config::standard()).unwrap();
        let (_, s_used): (LiveEditInkSuffix, _) = bincode::serde::decode_from_slice(&valid_bytes[r_used..], bincode::config::standard()).unwrap();
        let prefix = &valid_bytes[..r_used + s_used];
        assert!(live_edit_dabs_worker_job([prefix, &[0xff]].concat()).is_err(), "truncated tip suffix");
        let mut trailing = valid_bytes.clone();
        trailing.push(0);
        assert!(live_edit_dabs_worker_job(trailing).is_err(), "trailing tip suffix bytes");
        for bad in [
            LiveEditTipSuffix { overrides: 0, tips: vec![(99, layer_core::StrokeInkTip::with_hardness(0.5))] },
            LiveEditTipSuffix { overrides: 0, tips: vec![(1, layer_core::StrokeInkTip::with_hardness(0.5)), (1, layer_core::StrokeInkTip::with_hardness(0.4))] },
            LiveEditTipSuffix { overrides: 0, tips: vec![(1, layer_core::StrokeInkTip { mask: 0, hardness: f32::NAN, ..Default::default() })] },
            LiveEditTipSuffix { overrides: 0, tips: vec![(1, layer_core::StrokeInkTip { mask: 0, hardness: 0.5, ..Default::default() })] },
            LiveEditTipSuffix { overrides: 0, tips: vec![(1, layer_core::StrokeInkTip { mask: 128, hardness: 0.5, ..Default::default() })] },
            LiveEditTipSuffix { overrides: 0, tips: vec![(1, layer_core::StrokeInkTip::with_aspect(0.01))] },
            LiveEditTipSuffix { overrides: 0, tips: vec![(1, layer_core::StrokeInkTip::with_aspect(60.0))] },
            LiveEditTipSuffix { overrides: 0, tips: vec![(1, layer_core::StrokeInkTip::with_angle(f32::NAN))] },
            LiveEditTipSuffix { overrides: 0, tips: vec![(1, layer_core::StrokeInkTip::with_hardness(f32::NAN))] },
            LiveEditTipSuffix { overrides: 0, tips: vec![(1, layer_core::StrokeInkTip::with_hardness(1.5))] },
            LiveEditTipSuffix { overrides: 0, tips: vec![(1, layer_core::StrokeInkTip::with_scatter(0, -0.1))] },
            LiveEditTipSuffix { overrides: 0, tips: vec![(1, layer_core::StrokeInkTip::with_scatter(1, layer_core::MAX_BRUSH_SCATTER_DIAMETERS + 1.0))] },
            LiveEditTipSuffix { overrides: 0, tips: vec![(1, layer_core::StrokeInkTip::with_scatter(0, f32::NAN))] },
            LiveEditTipSuffix { overrides: 0, tips: vec![(1, layer_core::StrokeInkTip::with_shift(0, -layer_core::MAX_BRUSH_SHIFT_DIAMETERS - 1.0))] },
            LiveEditTipSuffix { overrides: 0, tips: vec![(1, layer_core::StrokeInkTip::with_shift(1, layer_core::MAX_BRUSH_SHIFT_DIAMETERS + 1.0))] },
            LiveEditTipSuffix { overrides: 0, tips: vec![(1, layer_core::StrokeInkTip::with_shift(1, f32::NAN))] },
        ] {
            let ext = bincode::serde::encode_to_vec(&bad, bincode::config::standard()).unwrap();
            assert!(live_edit_dabs_worker_job([prefix, ext.as_slice()].concat()).is_err(), "malformed tip suffix rejected");
        }
    }

    #[test]
    fn normal_child_timed_only_replay_secondary_edit_size_and_wire_parity() {
        let red = [0.9, 0.1, 0.1, 1.0];
        let green = [0.1, 0.8, 0.2, 1.0];
        let blue = [0.1, 0.2, 0.9, 1.0];
        let yellow = [0.9, 0.85, 0.1, 1.0];
        let cyan = [0.1, 0.85, 0.9, 1.0];

        let mut child = layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush);
        child.diameter = 16.0;
        child.spacing = 0.5;
        child.flow = 0.8;
        child.color_rgba_linear = green;
        child.path.continuous_rate_hz = 50.0;
        child.stabilization.strength = 0.0;
        child.taper = layer_core::BrushTaper::default();
        child.mappings = Arc::from([]);

        let mut parent = child.clone();
        parent.diameter = 24.0;
        parent.path.continuous_rate_hz = 0.0;
        parent.color_rgba_linear = red;
        parent.color_dynamics.secondary_color_source = layer_core::SecondColorSource::Brush;
        parent.color_dynamics.secondary_color_rgba_linear = yellow;
        parent.color_dynamics.stroke_secondary_jitter = 0.5;
        parent.second_brush = Some(layer_core::BrushSecond {
            brush: Box::new(child),
            join: layer_core::SecondBrushJoin::Normal,
            strength: 1.0,
            size_ratio: 0.5,
            size_offset: 0.0,
            main_size: None,
            main_flow: Some(0.8),
        });

        let down = layer_core::StrokeInk::from_brush(&parent);
        let timed = Arc::from([
            layer_core::TimedInkChange {
                rest_sample: 0, point_count: 1, silence_micros: 0, ordinal: 1, elapsed_micros: 40_000,
                second: true, ink: layer_core::StrokeInk { color: blue, secondary: cyan, ..down },
            },
            layer_core::TimedInkChange {
                rest_sample: 0, point_count: 1, silence_micros: 0, ordinal: 3, elapsed_micros: 80_000,
                second: true, ink: down,
            },
        ]);
        let points = vec![
            layer_core::StrokePoint { position: layer_core::Point { x: 60.0, y: 60.0 }, pressure: 0.8, tilt: [0.0; 2], twist: 0.0, elapsed_micros: 0 },
            layer_core::StrokePoint { position: layer_core::Point { x: 60.0, y: 60.0 }, pressure: 0.8, tilt: [0.0; 2], twist: 0.0, elapsed_micros: 240_000 },
        ];
        let mut stroke = layer_core::Stroke::new(
            StrokeId(810),
            SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
            StrokeTool::Brush,
            parent.clone(),
            points,
        ).unwrap();
        stroke.timed_ink_changes = Some(Arc::clone(&timed));

        let base_map = LiveInkMap {
            ref_diameter: 24.0, ref_flow: 0.8, req_diameter: 24.0, req_flow: 0.8,
            down_scale: 1.0, req_scale: 1.0, tip_overrides: 0,
        };
        let timed_job = LiveEditDabJob {
            id: 1, target_generation: 1, is_settle: true,
            stroke: Arc::new(stroke.clone()),
            live_holds: Arc::from([]),
            last_ink: Some([red, yellow]),
            ink_map: Some(base_map),
            seed_stroke_id: StrokeId(810),
            brush: parent.clone(),
            space: layer_core::color::RgbSpace::Srgb,
            max_dabs: MAX_LIVE_EDIT_DABS,
        };
        assert_wire_matches_run("normal_child_timed_only_replay", timed_job.clone());
        let (base_dabs, base_bounds) = timed_job.clone().run().0.unwrap();
        let base_sec: Vec<Dab> = base_dabs.iter().copied().filter(|d| d.is_second_tip()).collect();
        assert!(base_sec.len() >= 5);
        assert!(base_sec.iter().any(|d| d.live.base_colors() == Some([blue, cyan])));
        assert!(base_sec.first().unwrap().live.base_colors().is_none() && base_sec.last().unwrap().live.base_colors().is_none());
        assert!(!base_bounds.is_empty());

        let doc = Document::new(
            layer_core::authored::PortableId::random(),
            256,
            256,
            layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
        );
        let backend = crate::canvas::RecordingRenderer::default();
        let make_editable = |last_ink: Option<[[f32; 4]; 2]>| EditableStroke {
            target_generation: 1,
            owner: 1,
            target: stroke.target,
            seed_stroke_id: StrokeId(810),
            stroke: Arc::new(stroke.clone()),
            live_holds: Arc::from([]),
            last_ink,
            down_diameter: parent.diameter,
            ink_ref: [parent.diameter, parent.flow],
            ink_scale: 1.0,
            accepted_brush: None,
            accepted_secondary: None,
            accepted_tip_overrides: 0,
            before: RasterRevision::pending(),
            last_good_revision: RasterRevision::pending(),
            selection_version: None,
            contact: LiveContactMetadata { preset_id: 0, contact_generation: 0, primary_color_linear: red },
            raw_tool: StrokeTool::Brush,
            tool_is_pen: true,
            effective_tilt: false,
            input_scale: 1.0,
            current_visible_bounds: Rect::EMPTY,
            repaint_damage_bounds: Rect::EMPTY,
        };

        let space = layer_core::color::RgbSpace::Srgb;
        let mut sec_edited = parent.clone();
        sec_edited.color_dynamics.secondary_color_rgba_linear = cyan;
        let editable = make_editable(Some([red, yellow]));
        let (sec_brush, sec_style, sec_down_ink, sec_map) =
            resolve_live_brush_and_style(&backend, &doc, &editable, &sec_edited, None, 0).unwrap();
        let mut style_down = sec_brush.clone();
        style_down.color_rgba_linear = red;
        style_down.color_dynamics.secondary_color_rgba_linear = cyan;
        assert_eq!(sec_style.stroke_color, Some(DabGenerator::stroke_color_for(space, StrokeId(810), &style_down)));
        assert_eq!(sec_down_ink.1, [red, yellow]);
        let sec_job = LiveEditDabJob { brush: sec_brush.clone(), ink_map: sec_map, ..timed_job.clone() };
        assert_wire_matches_run("normal_child_secondary_setting", sec_job.clone());
        let (sec_dabs, _) = sec_job.run().0.unwrap();
        let sec_hits: Vec<Dab> = sec_dabs.into_iter().filter(|d| d.is_second_tip()).collect();
        let marked_sec: Vec<Dab> = sec_hits.iter().copied().filter(|d| d.live.base_colors().is_some()).collect();
        assert!(!marked_sec.is_empty());
        assert!(sec_hits.first().unwrap().live.base_colors().is_none() && sec_hits.last().unwrap().live.base_colors().is_none());
        for d in &marked_sec {
            let pair = d.live.base_colors().unwrap();
            assert_eq!(pair[0], blue);
            assert_ne!(pair[1], cyan, "secondary shift applied once to marked child pair");
            let mut cp = sec_brush.clone();
            (cp.color_rgba_linear, cp.color_dynamics.secondary_color_rgba_linear) = (pair[0], pair[1]);
            assert_eq!(&d.color_rgba_linear[..3], &DabGenerator::stroke_color_for(space, StrokeId(810), &cp)[..]);
        }

        let mut sized = sec_edited.clone();
        sized.diameter = 48.0;
        let (sz_brush, sz_style, sz_down_ink, sz_map) =
            resolve_live_brush_and_style(&backend, &doc, &editable, &sized, None, 0).unwrap();
        assert_eq!(sz_style.stroke_color, sec_style.stroke_color);
        assert_eq!(sz_down_ink.1, [red, yellow]);
        let sized_job = LiveEditDabJob { brush: sz_brush, ink_map: sz_map, ..timed_job.clone() };
        assert_wire_matches_run("normal_child_secondary_setting_then_size", sized_job.clone());
        let (sz_dabs, sz_bounds) = sized_job.run().0.unwrap();
        let sz_sec: Vec<Dab> = sz_dabs.into_iter().filter(|d| d.is_second_tip()).collect();
        assert!(sz_bounds.max.x - sz_bounds.min.x > base_bounds.max.x - base_bounds.min.x, "size edit expands Normal child bounds");
        let sz_marked: Vec<Dab> = sz_sec.iter().copied().filter(|d| d.live.base_colors().is_some()).collect();
        assert_eq!(sz_marked.len(), marked_sec.len());
        for (a, b) in sz_marked.iter().zip(&marked_sec) {
            assert_eq!(a.live.base_colors(), b.live.base_colors(), "marked pair survives Size edit");
            assert_eq!(&a.color_rgba_linear[..3], &b.color_rgba_linear[..3], "marked RGB survives Size edit");
            assert!(a.radii[0] > b.radii[0] * 1.5, "Size edit scales Normal child radius");
        }

        let mut sec_only_stroke = stroke.clone();
        sec_only_stroke.timed_ink_changes = Some(Arc::from([
            layer_core::TimedInkChange {
                rest_sample: 0, point_count: 1, silence_micros: 0, ordinal: 1, elapsed_micros: 40_000,
                second: true, ink: layer_core::StrokeInk { secondary: cyan, ..down },
            },
            layer_core::TimedInkChange {
                rest_sample: 0, point_count: 1, silence_micros: 0, ordinal: 3, elapsed_micros: 80_000,
                second: true, ink: down,
            },
        ]));
        let shift_back_editable = EditableStroke {
            stroke: Arc::new(sec_only_stroke.clone()),
            ..make_editable(Some([red, cyan]))
        };
        let mut back_req = parent.clone();
        back_req.color_dynamics.secondary_color_rgba_linear = yellow;
        let (back_brush, back_style, _, back_map) =
            resolve_live_brush_and_style(&backend, &doc, &shift_back_editable, &back_req, None, 0).unwrap();
        let down_rgb = DabGenerator::stroke_color_for(space, StrokeId(810), &parent);
        assert_ne!(back_style.stroke_color.unwrap(), down_rgb, "unmarked hits use rebuilt shifted Down uniform");
        let back_job = LiveEditDabJob {
            stroke: Arc::new(sec_only_stroke),
            brush: back_brush,
            last_ink: Some([red, cyan]),
            ink_map: back_map,
            ..timed_job
        };
        assert_wire_matches_run("normal_child_shifted_back_to_down", back_job.clone());
        let (back_dabs, _) = back_job.run().0.unwrap();
        let back_sec: Vec<Dab> = back_dabs.into_iter().filter(|d| d.is_second_tip()).collect();
        let back_marked: Vec<Dab> = back_sec.iter().copied().filter(|d| d.live.base_colors().is_some()).collect();
        assert_eq!(back_marked.len(), marked_sec.len(), "shifting back onto original Down keeps the mark");
        assert!(back_sec.first().unwrap().live.base_colors().is_none() && back_sec.last().unwrap().live.base_colors().is_none());
        for d in &back_marked {
            let pair = d.live.base_colors().unwrap();
            assert_eq!(pair[0], red);
            assert!((0..3).all(|i| (pair[1][i] - yellow[i]).abs() < 1e-4), "shifted secondary equals original Down");
            let mut cp = parent.clone();
            (cp.color_rgba_linear, cp.color_dynamics.secondary_color_rgba_linear) = (pair[0], pair[1]);
            assert_eq!(&d.color_rgba_linear[..3], &DabGenerator::stroke_color_for(space, StrokeId(810), &cp)[..]);
        }
        assert_eq!(stroke.brush.color_rgba_linear, red);
        assert_eq!(stroke.brush.color_dynamics.secondary_color_rgba_linear, yellow);
    }

    #[test]
    fn live_edit_linked_tips_worker_roundtrip_independent_overrides_byte_identity_and_malformed_refusal() {
        use layer_core::{BrushSecond, BrushTip, DefaultBrushPreset, SecondBrushJoin, StrokeInk, StrokeInkTip, default_brush};

        let mut child = default_brush(DefaultBrushPreset::Airbrush);
        child.tip = BrushTip::AnalyticEllipse;
        child.execution = layer_core::BrushExecution::Dry;
        child.contact = None;
        child.diameter = 16.0;
        child.hardness = 0.3;
        child.aspect = 2.0;
        child.angle_radians = 0.2;
        child.spacing = 0.25;
        child.flow = 1.0;
        child.opacity = 1.0;
        child.stamp_opacity = 1.0;
        child.path.continuous_rate_hz = 100.0;
        child.stabilization.strength = 0.0;
        child.mappings = Arc::from([]);

        let mut brush = child.clone();
        brush.diameter = 24.0;
        brush.hardness = 0.9;
        brush.aspect = 1.0;
        brush.path.continuous_rate_hz = 50.0;
        brush.second_brush = Some(BrushSecond {
            brush: Box::new(child), join: SecondBrushJoin::Normal, strength: 1.0,
            size_ratio: 16.0 / 24.0, size_offset: 0.0, main_size: Some(24.0), main_flow: Some(1.0),
        });

        let down = StrokeInk::from_brush(&brush);
        let paired = StrokeInk {
            tip: StrokeInkTip::with_hardness(0.15).merge(StrokeInkTip::with_aspect(2.5)),
            linked: StrokeInkTip::with_hardness(0.85).merge(StrokeInkTip::with_aspect(0.4)),
            ..down
        };
        let pts: Vec<_> = (0..6u32).map(|i| layer_core::StrokePoint {
            position: layer_core::Point { x: 40.0 + i as f32 * 24.0, y: 90.0 },
            pressure: 1.0, tilt: [0.0; 2], twist: 0.0, elapsed_micros: i * 10_000,
        }).collect();
        let changes: Arc<[(u32, StrokeInk)]> = Arc::from([(0, down), (2, paired), (4, down)]);
        let timed: Arc<[layer_core::TimedInkChange]> = Arc::from([
            layer_core::TimedInkChange { rest_sample: 0, point_count: 1, silence_micros: 120_000, ordinal: 0, elapsed_micros: 20_000, second: false, ink: StrokeInk { tip: StrokeInkTip::with_hardness(0.45), ..down } },
            layer_core::TimedInkChange { rest_sample: 0, point_count: 1, silence_micros: 120_000, ordinal: 0, elapsed_micros: 10_000, second: true, ink: StrokeInk { tip: StrokeInkTip::with_hardness(0.75), ..down } },
        ]);
        let stroke = Arc::new(Stroke::new_with_timed_ink(
            StrokeId(990), SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)), StrokeTool::Brush, brush.clone(), pts.clone(), Some(changes), Some(timed.clone()),
        ).unwrap());
        assert_eq!(stroke.tip_variation_mask(), u16::from(StrokeInkTip::HARDNESS | StrokeInkTip::ASPECT) * 0x101);

        let base_job = LiveEditDabJob {
            id: 10, target_generation: 1, is_settle: true, stroke, live_holds: Arc::from([(1, 130_000)]), last_ink: None,
            ink_map: Some(LiveInkMap { ref_diameter: 24.0, ref_flow: 1.0, req_diameter: 24.0, req_flow: 1.0, down_scale: 1.0, req_scale: 1.0, tip_overrides: 0 }),
            seed_stroke_id: StrokeId(990), brush: brush.clone(), space: layer_core::color::RgbSpace::Srgb, max_dabs: MAX_LIVE_EDIT_DABS,
        };
        assert_wire_matches_run("linked_identity", base_job.clone());
        let (id_dabs, _) = base_job.clone().run().0.unwrap();
        let (id_m, id_c): (Vec<_>, Vec<_>) = id_dabs.into_iter().partition(|d| !d.is_second_tip());
        assert!(id_m.iter().any(|d| (d.hardness - 0.15).abs() < 1e-3) && (id_m.last().unwrap().hardness - 0.9).abs() < 1e-3);
        assert!(id_c.iter().any(|d| (d.hardness - 0.85).abs() < 1e-3) && (id_c.last().unwrap().hardness - 0.3).abs() < 1e-3);

        let mut big = brush.clone();
        big.diameter = 48.0;
        let size_job = LiveEditDabJob {
            brush: big,
            ink_map: Some(LiveInkMap { ref_diameter: 24.0, ref_flow: 1.0, req_diameter: 48.0, req_flow: 1.0, down_scale: 1.0, req_scale: 1.0, tip_overrides: 0 }),
            ..base_job.clone()
        };
        assert_wire_matches_run("linked_size_preserves_both", size_job.clone());
        let (sz_dabs, _) = size_job.run().0.unwrap();
        assert!(sz_dabs.iter().any(|d| !d.is_second_tip() && (d.hardness - 0.15).abs() < 1e-3));
        assert!(sz_dabs.iter().any(|d| d.is_second_tip() && (d.hardness - 0.85).abs() < 1e-3));

        let mut main_ovr_b = brush.clone();
        main_ovr_b.hardness = 0.6;
        let main_ovr_job = LiveEditDabJob {
            brush: main_ovr_b,
            ink_map: Some(LiveInkMap { ref_diameter: 24.0, ref_flow: 1.0, req_diameter: 24.0, req_flow: 1.0, down_scale: 1.0, req_scale: 1.0, tip_overrides: u16::from(StrokeInkTip::HARDNESS) }),
            ..base_job.clone()
        };
        assert_wire_matches_run("linked_main_only_override", main_ovr_job.clone());
        let (mo_dabs, _) = main_ovr_job.run().0.unwrap();
        assert!(mo_dabs.iter().filter(|d| !d.is_second_tip()).all(|d| (d.hardness - 0.6).abs() < 1e-4), "main override flattens main");
        assert!(mo_dabs.iter().any(|d| d.is_second_tip() && (d.hardness - 0.85).abs() < 1e-3), "main override preserves child real variation");
        assert!(mo_dabs.iter().any(|d| d.is_second_tip() && (d.hardness - 0.75).abs() < 1e-3), "main override preserves child timed variation");

        let mut child_ovr_b = brush.clone();
        child_ovr_b.second_brush.as_mut().unwrap().brush.hardness = 0.5;
        let child_ovr_job = LiveEditDabJob {
            brush: child_ovr_b,
            ink_map: Some(LiveInkMap { ref_diameter: 24.0, ref_flow: 1.0, req_diameter: 24.0, req_flow: 1.0, down_scale: 1.0, req_scale: 1.0, tip_overrides: u16::from(StrokeInkTip::HARDNESS) << 8 }),
            ..base_job.clone()
        };
        assert_wire_matches_run("linked_child_only_override", child_ovr_job.clone());
        let (co_dabs, _) = child_ovr_job.run().0.unwrap();
        assert!(co_dabs.iter().filter(|d| d.is_second_tip()).all(|d| (d.hardness - 0.5).abs() < 1e-4), "child override flattens child");
        assert!(co_dabs.iter().any(|d| !d.is_second_tip() && (d.hardness - 0.15).abs() < 1e-3), "child override preserves main real variation");
        assert!(co_dabs.iter().any(|d| !d.is_second_tip() && (d.hardness - 0.45).abs() < 1e-3), "child override preserves main timed variation");

        let (_, _, m_timed) = scale_live_down(&brush, down, None, &[], Some(&timed), [50.0, 100.0], LiveInkMap {
            ref_diameter: 24.0, ref_flow: 1.0, req_diameter: 24.0, req_flow: 1.0, down_scale: 1.0, req_scale: 1.0, tip_overrides: u16::from(StrokeInkTip::HARDNESS),
        });
        let m_timed = m_timed.unwrap();
        assert!(m_timed[0].ink.tip.is_empty() && m_timed[1].ink.tip.hardness() == Some(0.75), "main override clears only main timed");
        let (_, _, c_timed) = scale_live_down(&brush, down, None, &[], Some(&timed), [50.0, 100.0], LiveInkMap {
            ref_diameter: 24.0, ref_flow: 1.0, req_diameter: 24.0, req_flow: 1.0, down_scale: 1.0, req_scale: 1.0, tip_overrides: u16::from(StrokeInkTip::HARDNESS) << 8,
        });
        let c_timed = c_timed.unwrap();
        assert!(c_timed[0].ink.tip.hardness() == Some(0.45) && c_timed[1].ink.tip.is_empty(), "child override clears only child timed");

        let single_stroke = Arc::new(Stroke::new_with_ink(
            StrokeId(991), SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)), StrokeTool::Brush, brush.clone(), pts,
            Some(Arc::from([(0, down), (2, StrokeInk { tip: StrokeInkTip::with_hardness(0.2), ..down }), (4, down)])),
        ).unwrap());
        let single_replace = LiveEditDabJob {
            id: 11, stroke: single_stroke, live_holds: Arc::from([]),
            ink_map: Some(LiveInkMap { ref_diameter: 24.0, ref_flow: 1.0, req_diameter: 24.0, req_flow: 1.0, down_scale: 1.0, req_scale: 1.0, tip_overrides: u16::from(StrokeInkTip::ALL) * 0x101 }),
            ..base_job.clone()
        };
        let single_bytes = single_replace.encode_request().unwrap();
        let (_, r_u): (LiveEditDabRequest, _) = bincode::serde::decode_from_slice(&single_bytes, bincode::config::standard()).unwrap();
        let (_, s_u): (LiveEditInkSuffix, _) = bincode::serde::decode_from_slice(&single_bytes[r_u..], bincode::config::standard()).unwrap();
        #[derive(serde::Serialize)]
        struct OldTipSuffix { overrides: u8, tips: Vec<(u32, StrokeInkTip)> }
        let expected_old = bincode::serde::encode_to_vec(&OldTipSuffix { overrides: StrokeInkTip::ALL, tips: vec![(1, StrokeInkTip::with_hardness(0.2))] }, bincode::config::standard()).unwrap();
        assert_eq!(&single_bytes[r_u + s_u..], expected_old.as_slice(), "single-series Replace encodes byte-identically to u8 suffix");

        let valid = base_job.encode_request().unwrap();
        let (_, vr): (LiveEditDabRequest, _) = bincode::serde::decode_from_slice(&valid, bincode::config::standard()).unwrap();
        let (_, vs): (LiveEditInkSuffix, _) = bincode::serde::decode_from_slice(&valid[vr..], bincode::config::standard()).unwrap();
        let prefix = &valid[..vr + vs];
        for bad in [
            LiveEditTipSuffix { overrides: 0, tips: vec![(8, StrokeInkTip::with_hardness(0.5))] },
            LiveEditTipSuffix { overrides: 0, tips: vec![(6, StrokeInkTip::with_hardness(0.5)), (1, StrokeInkTip::with_hardness(0.5))] },
            LiveEditTipSuffix { overrides: 0, tips: vec![(6, StrokeInkTip::with_hardness(0.5)), (6, StrokeInkTip::with_hardness(0.4))] },
            LiveEditTipSuffix { overrides: 0x0080, tips: vec![(6, StrokeInkTip::with_hardness(0.5))] },
            LiveEditTipSuffix { overrides: 0x8000, tips: vec![(6, StrokeInkTip::with_hardness(0.5))] },
            LiveEditTipSuffix { overrides: 0, tips: vec![(6, StrokeInkTip { mask: StrokeInkTip::HARDNESS, hardness: f32::NAN, ..Default::default() })] },
        ] {
            let enc = bincode::serde::encode_to_vec(&bad, bincode::config::standard()).unwrap();
            assert!(live_edit_dabs_worker_job([prefix, enc.as_slice()].concat()).is_err(), "malformed second-series suffix must fail");
        }
        let mut extra = valid.clone();
        extra.push(0);
        assert!(live_edit_dabs_worker_job(extra).is_err(), "trailing byte after paired suffix must fail");
    }
}
