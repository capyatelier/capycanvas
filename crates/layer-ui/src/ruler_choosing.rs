use crate::*;
use layer_core::{Point, RulerConstraint};
use layer_engine::{PenEvent, PenPhase, SampleFlags};
use layer_render::CanvasRenderer;
use std::collections::BTreeSet;

pub(super) const RECHOOSE_REST_PX: f32 = 9.;
const RECHOOSE_OPEN_PX: f32 = 160.;
const RECHOOSE_SWITCH_PX: f32 = 6.;
const RECHOOSE_SHADE_FAR_PX: f32 = 16.;
const RECHOOSE_SHADE_BACK_PX: f32 = 8.;
const RECHOOSE_STILL_PX: f32 = 2.5;
const RECHOOSE_REST_NS: u64 = 170_000_000;
const RECHOOSE_MAX_EVENTS: usize = 2048;

#[derive(Clone, Copy, Default)]
pub(super) struct ReturnToStart {
    far: f32,
    rest: Option<(Point, Option<u64>)>,
}
impl ReturnToStart {
    pub(super) fn from_distance(dist_px: f32) -> Self { Self { far: dist_px, rest: None } }
    pub(super) fn sample(&mut self, pos: Point, dist_px: f32, px_per_unit: f32) {
        self.far = self.far.max(dist_px);
        if dist_px < RECHOOSE_REST_PX.min(self.far * 0.5) {
            if self.rest.is_none_or(|(anchor, _)| pos.distance(anchor) * px_per_unit > RECHOOSE_STILL_PX) {
                self.rest = Some((pos, None));
            }
        } else {
            self.rest = None;
        }
    }
    pub(super) fn far(&self) -> f32 { self.far }
    pub(super) fn deadline(&self) -> Option<Option<u64>> {
        self.rest.map(|(_, since)| since.map(|at| at.saturating_add(RECHOOSE_REST_NS)))
    }
    pub(super) fn advance(&mut self, now_ns: u64) -> bool {
        let Some((_, since)) = &mut self.rest else { return false };
        now_ns.saturating_sub(*since.get_or_insert(now_ns)) >= RECHOOSE_REST_NS
    }
    pub(super) fn returned_near_start(&self, dist_px: f32) -> bool {
        self.far > layer_core::PERSPECTIVE_CHOOSE_PX && dist_px <= layer_core::PERSPECTIVE_CHOOSE_PX
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RechooseTarget { Paint, VectorLine, VectorErase(VectorEraser) }

enum RechoosePhase {
    GridTap,
    Drawing {
        cur: Option<usize>,
        open: bool,
        paused: bool,
        back: ReturnToStart,
        recorded: Vec<(PenEvent, Option<layer_core::StrokeInk>)>,
        estimated: BTreeSet<u64>,
    },
}

struct PerspectiveRechoose {
    device_id: u64,
    first: PenEvent,
    orig_first_seq: u64,
    active_down_seq: u64,
    last_ts: u64,
    constraint: RulerConstraint,
    resolved: Option<RulerConstraint>,
    target: RechooseTarget,
    down: layer_engine::ContactSettings,
    phase: RechoosePhase,
}

pub(super) struct RulerChoosing { active: Option<PerspectiveRechoose>, next_seq: u64 }
impl Default for RulerChoosing {
    fn default() -> Self { Self { active: None, next_seq: 1 << 62 } }
}

fn patch_sample(saved: &mut PenEvent, correction: PenEvent) {
    saved.surface_position = correction.surface_position;
    saved.pressure = correction.pressure;
    saved.tilt_radians = correction.tilt_radians;
    saved.twist_radians = correction.twist_radians;
    saved.distance = correction.distance;
    saved.flags = SampleFlags((saved.flags.0 & !SampleFlags::ESTIMATED.0) | (correction.flags.0 & SampleFlags::ESTIMATED.0));
}

struct Redirect {
    target: RechooseTarget,
    chosen: RulerConstraint,
    next_cur: Option<usize>,
    replay: Vec<(PenEvent, Option<layer_core::StrokeInk>)>,
    down_ts: u64,
    down_view: u64,
    cancel_ts: u64,
    reset_leg: bool,
    dist_px: f32,
}

impl<B: CanvasRenderer> UiSession<B> {
    pub(super) fn rechoose_down(&self) -> Option<&layer_engine::ContactSettings> {
        self.rulers.choosing.active.as_ref().map(|r| &r.down)
    }
    pub(super) fn rechoose_target(&self, event: &PenEvent) -> Option<RechooseTarget> {
        let r = self.rulers.choosing.active.as_ref()?;
        (r.device_id == event.device_id && (event.phase != PenPhase::Down || event.flags.contains(SampleFlags::PREDICTED))).then_some(r.target)
    }
    pub(super) fn held_perspective_constraint(&self) -> Option<RulerConstraint> {
        self.rulers.choosing.active.as_ref()
            .filter(|r| matches!(r.phase, RechoosePhase::GridTap | RechoosePhase::Drawing { paused: true, .. }))
            .map(|r| r.constraint)
    }
    fn alloc_rechoose_seq(&mut self) -> u64 {
        let seq = self.rulers.choosing.next_seq;
        self.rulers.choosing.next_seq = self.rulers.choosing.next_seq.wrapping_add(1).max(1 << 62);
        seq
    }
    fn rechoose_cancel_event(&mut self, sample: PenEvent, timestamp_ns: u64) -> PenEvent {
        PenEvent {
            phase: PenPhase::Cancel,
            timestamp_ns,
            sequence: self.alloc_rechoose_seq(),
            flags: SampleFlags(sample.flags.0 & !(SampleFlags::PREDICTED.0 | SampleFlags::CORRECTION.0 | SampleFlags::ESTIMATED.0)),
            ..sample
        }
    }
    pub(super) fn perspective_rechoose_deadline(&self) -> Option<Option<u64>> {
        if let Some(RechoosePhase::Drawing { paused: false, back, .. }) = self.rulers.choosing.active.as_ref().map(|r| &r.phase)
            && let Some(deadline) = back.deadline()
        {
            return Some(deadline);
        }
        self.ruler_edge_deadline().or_else(|| self.shape_drag_deadline())
    }
    pub(super) fn advance_perspective_rechoose(&mut self, now_ns: u64) -> bool {
        let paused = self.rulers.choosing.active.as_mut().is_some_and(|r| {
            let RechoosePhase::Drawing { paused, back, .. } = &mut r.phase else { return false };
            if *paused || !back.advance(now_ns) { return false; }
            *paused = true;
            back.rest = None;
            true
        });
        if paused {
            self.layer_interaction.changed = true;
        }
        paused || self.advance_ruler_edge(now_ns) || self.advance_shape_drag(now_ns)
    }
    pub(super) fn cancel_perspective_rechoose(&mut self) -> bool {
        let Some(r) = self.rulers.choosing.active.take() else { return false };
        match r.phase {
            RechoosePhase::GridTap => self.pen_contact = false,
            RechoosePhase::Drawing { .. } => {
                let cancel = self.rechoose_cancel_event(r.first, r.last_ts);
                let _ = self.deliver_paint_event(r.target, cancel, None, None);
                if r.target == RechooseTarget::Paint { self.pen_contact = false; }
            }
        }
        self.end_live_stroke(Some(r.device_id));
        self.sync_stroke_pinned_masks();
        self.layer_interaction.changed = true;
        true
    }
    pub(super) fn rechoose_correction(&mut self, mut event: PenEvent) -> Option<PenEvent> {
        let Some(r) = self.rulers.choosing.active.as_mut() else { return Some(event) };
        if event.device_id != r.device_id { return Some(event); }
        if event.sequence == r.orig_first_seq {
            patch_sample(&mut r.first, event);
            if matches!(r.phase, RechoosePhase::GridTap) { return None; }
            event.sequence = r.active_down_seq;
            return Some(event);
        }
        match &mut r.phase {
            RechoosePhase::Drawing { recorded, estimated, .. } if estimated.contains(&event.sequence) => {
                if let Some((saved, _)) = recorded.iter_mut().find(|(e, _)| e.sequence == event.sequence) {
                    patch_sample(saved, event);
                }
                if !event.flags.contains(SampleFlags::ESTIMATED) { estimated.remove(&event.sequence); }
                Some(event)
            }
            _ => None,
        }
    }
    fn paint_queue_ready(&self, target: RechooseTarget, needed: usize) -> bool {
        target != RechooseTarget::Paint || (!self.engine.live_edit_settle_pending() && self.pen.free_slots() >= needed)
    }
    fn redirect_stroke(&mut self, next: Redirect) -> bool {
        if !self.paint_queue_ready(next.target, 2 + next.replay.len()) { return false; }
        let (old_down, first, carried) = {
            let r = self.rulers.choosing.active.as_ref().unwrap();
            ((r.device_id, r.active_down_seq), r.first, r.down.clone())
        };
        let cancel = self.rechoose_cancel_event(first, next.cancel_ts);
        let down_seq = self.alloc_rechoose_seq();
        let down = PenEvent {
            phase: PenPhase::Down,
            timestamp_ns: next.down_ts,
            sequence: down_seq,
            view_revision: next.down_view,
            flags: SampleFlags(first.flags.0 & !SampleFlags::CORRECTION.0),
            ..first
        };
        let had_held = next.target == RechooseTarget::Paint && self.live_stroke.is_some_and(|s| s.key.0 == first.device_id && s.held_pending);
        if self.deliver_paint_event(next.target, cancel, None, None).is_err() { return false; }
        if next.target == RechooseTarget::Paint {
            self.engine.set_ruler_redirect(
                down_seq, next.chosen, old_down,
                (!next.reset_leg).then_some(next.replay.as_slice()).into_iter().flatten().map(|(e, _)| e.sequence),
            );
        } else {
            self.engine.set_ruler_override(down_seq, next.chosen);
        }
        if self.deliver_paint_event(next.target, down, Some(&carried), None).is_err() {
            self.engine.take_ruler_override(down_seq);
            return false;
        }
        let replay_len = next.replay.len();
        for (idx, &(mv, mv_ink)) in next.replay.iter().enumerate() {
            if had_held && idx + 1 == replay_len && let Some(s) = self.live_stroke.as_mut().filter(|s| s.key.0 == first.device_id) {
                s.held_pending = true;
            }
            if self.deliver_paint_event(next.target, mv, None, mv_ink).is_err() { break; }
        }
        if next.target == RechooseTarget::Paint {
            self.engine.bind_redirect_held_ink(old_down, (first.device_id, down_seq));
            if had_held && let Some(s) = self.live_stroke.as_mut().filter(|s| s.key.0 == first.device_id) { s.held_pending = true; }
        }
        if let Some(r) = self.rulers.choosing.active.as_mut() {
            if next.reset_leg {
                r.first.timestamp_ns = next.down_ts;
                r.first.view_revision = next.down_view;
            }
            r.active_down_seq = down_seq;
            r.last_ts = next.cancel_ts;
            r.resolved = Some(next.chosen);
            if let RechoosePhase::Drawing { cur, open, paused, back, recorded, estimated } = &mut r.phase {
                *cur = next.next_cur;
                *paused = false;
                if next.reset_leg {
                    *open = r.constraint.has_choices()
                        && next.dist_px <= RECHOOSE_OPEN_PX
                        && next.replay.len() < RECHOOSE_MAX_EVENTS;
                    *back = ReturnToStart::from_distance(next.dist_px);
                    estimated.clear();
                    for &(mv, _) in &next.replay {
                        if mv.flags.contains(SampleFlags::ESTIMATED) { estimated.insert(mv.sequence); }
                    }
                } else {
                    if let Some(&(last, _)) = next.replay.last() && last.flags.contains(SampleFlags::ESTIMATED) {
                        estimated.insert(last.sequence);
                    }
                    if next.replay.len() >= RECHOOSE_MAX_EVENTS { *open = false; }
                }
                *recorded = if *open { next.replay } else { Vec::new() };
            }
        }
        self.layer_interaction.changed = true;
        true
    }
    fn confirm_paint_contact(
        &mut self, target: RechooseTarget, event: &PenEvent,
        down: Option<&layer_engine::ContactSettings>, delivered_key: Option<(u64, u64)>,
    ) {
        if target == RechooseTarget::Paint {
            self.confirm_raster_paint(event, delivered_key);
        } else {
            let b = down.map_or_else(|| self.engine.configured_brush(), |d| d.brush());
            if let Some(meta) = super::deferred_edits::StrokeInkMeta::for_vector(target, b) { self.confirm_selection_paint(event, None, meta, layer_core::StrokeInk::from_brush(b)); }
        }
    }
    pub(super) fn rechoose_pen(
        &mut self, target: RechooseTarget, event: PenEvent,
        down: Option<&layer_engine::ContactSettings>, ink: Option<layer_core::StrokeInk>,
    ) -> Result<(), PenEvent> {
        let predicted = event.flags.contains(SampleFlags::PREDICTED);
        if event.phase == PenPhase::Down && !predicted {
            if let Some(r) = self.rulers.choosing.active.as_ref() {
                if r.device_id != event.device_id {
                    return if matches!(r.phase, RechoosePhase::GridTap) { Ok(()) } else { self.deliver_paint_event(target, event, down, None) };
                }
                let prev = self.rulers.choosing.active.take().unwrap();
                match prev.phase {
                    RechoosePhase::GridTap => self.pen_contact = false,
                    RechoosePhase::Drawing { .. } => {
                        let cancel = self.rechoose_cancel_event(prev.first, prev.last_ts);
                        let _ = self.deliver_paint_event(prev.target, cancel, None, None);
                    }
                }
                self.end_live_stroke(Some(prev.device_id));
            }
            let origin = self.state.camera.input_transform().map(event.surface_position);
            let constraint = self.choose_tool_ruler(origin, true)
                .filter(|snap| snap.has_choices() || snap.has_grid_snap());
            let accepted = match target {
                RechooseTarget::Paint => down.map_or_else(|| self.engine.stroke_refusal(&event), |d| self.engine.stroke_refusal_for(&event, d)).is_none(),
                RechooseTarget::VectorLine => self.vector_drawing_layer_for(down).is_some_and(|l| !self.engine.document().is_locked(l)),
                RechooseTarget::VectorErase(_) => self.vector_erasing_layer_for(&event, down).is_some_and(|l| !self.engine.document().is_locked(l)),
            };
            if accepted && let Some(constraint) = constraint.filter(|snap| snap.has_grid_snap()) {
                if !self.drop_held_controls() { return Err(event); }
                if target != RechooseTarget::Paint { self.engine.invalidate_live_edit(); }
                if target == RechooseTarget::Paint && down.is_none() { self.sync_live_contact_metadata(); }
                self.rulers.choosing.active = Some(PerspectiveRechoose {
                    device_id: event.device_id, first: event, orig_first_seq: event.sequence, active_down_seq: event.sequence,
                    last_ts: event.timestamp_ns, constraint, resolved: None, target,
                    down: down.cloned().unwrap_or_else(|| self.engine.contact_settings()), phase: RechoosePhase::GridTap,
                });
                self.pen_contact = true;
                self.confirm_paint_contact(target, &event, down, None);
                self.layer_interaction.changed = true;
                return Ok(());
            }
            self.deliver_paint_event(target, event, down, None)?;
            let started = match target {
                RechooseTarget::Paint => accepted,
                RechooseTarget::VectorLine => self.vector_lines.active(),
                RechooseTarget::VectorErase(_) => self.vector_lines.erasing(),
            };
            if started { self.confirm_paint_contact(target, &event, down, Some((event.device_id, event.sequence))); }
            if started && let Some(constraint) = constraint {
                self.rulers.choosing.active = Some(PerspectiveRechoose {
                    device_id: event.device_id, first: event, orig_first_seq: event.sequence, active_down_seq: event.sequence,
                    last_ts: event.timestamp_ns, constraint, resolved: None, target,
                    down: down.cloned().unwrap_or_else(|| self.engine.contact_settings()),
                    phase: RechoosePhase::Drawing {
                        cur: None, open: constraint.has_choices(), paused: false,
                        back: ReturnToStart::default(), recorded: Vec::new(), estimated: BTreeSet::new(),
                    },
                });
            }
            return Ok(());
        }
        let Some(r) = self.rulers.choosing.active.as_ref() else { return self.deliver_paint_event(target, event, down, ink) };
        if r.device_id != event.device_id {
            return if matches!(r.phase, RechoosePhase::GridTap | RechoosePhase::Drawing { paused: true, .. }) {
                Ok(())
            } else {
                self.deliver_paint_event(target, event, down, ink)
            };
        }
        let (target, start_surface, constraint, prev_resolved, last_ts, first_ts, first_view) =
            (r.target, r.first.surface_position, r.constraint, r.resolved, r.last_ts, r.first.timestamp_ns, r.first.view_revision);
        let suppress_predicted = matches!(r.phase, RechoosePhase::GridTap | RechoosePhase::Drawing { paused: true, .. });
        if predicted { return if suppress_predicted { Ok(()) } else { self.deliver_paint_event(target, event, None, None) }; }
        let scale = self.surface_scale().max(1e-6);
        match event.phase {
            PenPhase::Move => {
                let dist_px = event.surface_position.distance(start_surface) / scale;
                let doc_point = self.state.camera.input_transform().map(event.surface_position);
                let px_per_doc = 1. / self.ruler_unit().max(1e-6);
                match &r.phase {
                    RechoosePhase::GridTap => {
                        if dist_px <= layer_core::PERSPECTIVE_CHOOSE_PX {
                            if let Some(r) = self.rulers.choosing.active.as_mut() { r.last_ts = r.last_ts.max(event.timestamp_ns); }
                            return Ok(());
                        }
                        let mut chosen = constraint;
                        let Some(picked) = chosen.resolve_choice_at(doc_point, px_per_doc) else {
                            if let Some(r) = self.rulers.choosing.active.as_mut() { r.last_ts = r.last_ts.max(event.timestamp_ns); }
                            return Ok(());
                        };
                        if !self.paint_queue_ready(target, 2) { return Err(event); }
                        let ts = event.timestamp_ns.max(last_ts);
                        let (first, carried) = {
                            let r = self.rulers.choosing.active.as_ref().unwrap();
                            (r.first, r.down.clone())
                        };
                        let down_seq = self.alloc_rechoose_seq();
                        let down = PenEvent {
                            phase: PenPhase::Down, timestamp_ns: ts, sequence: down_seq, view_revision: event.view_revision,
                            flags: SampleFlags(first.flags.0 & !SampleFlags::CORRECTION.0), ..first
                        };
                        self.engine.set_ruler_override(down_seq, chosen);
                        self.deliver_paint_event(target, down, Some(&carried), None).map_err(|_| { self.engine.take_ruler_override(down_seq); event })?;
                        if target != RechooseTarget::Paint { self.pen_contact = false; }
                        let moved = PenEvent { timestamp_ns: ts, ..event };
                        let open = constraint.has_choices() && dist_px <= RECHOOSE_OPEN_PX;
                        if let Some(r) = self.rulers.choosing.active.as_mut() {
                            let mut estimated = BTreeSet::new();
                            if event.flags.contains(SampleFlags::ESTIMATED) { estimated.insert(event.sequence); }
                            r.first.timestamp_ns = ts;
                            r.first.view_revision = event.view_revision;
                            r.active_down_seq = down_seq;
                            r.last_ts = ts;
                            r.resolved = Some(chosen);
                            r.phase = RechoosePhase::Drawing {
                                cur: picked, open, paused: false,
                                back: ReturnToStart::from_distance(dist_px),
                                recorded: if open { vec![(moved, ink)] } else { Vec::new() },
                                estimated,
                            };
                        }
                        self.layer_interaction.changed = true;
                        self.deliver_paint_event(target, moved, None, ink)
                    }
                    RechoosePhase::Drawing { paused: true, .. } => {
                        if dist_px <= RECHOOSE_REST_PX {
                            if let Some(r) = self.rulers.choosing.active.as_mut() { r.last_ts = r.last_ts.max(event.timestamp_ns); }
                            return Ok(());
                        }
                        let mut chosen = constraint;
                        let Some(picked) = chosen.resolve_choice_at(doc_point, px_per_doc) else {
                            if let Some(r) = self.rulers.choosing.active.as_mut() { r.last_ts = r.last_ts.max(event.timestamp_ns); }
                            return Ok(());
                        };
                        let ts = event.timestamp_ns.max(last_ts);
                        let moved = PenEvent { timestamp_ns: ts, ..event };
                        if prev_resolved.is_some_and(|prev| prev.same_resolved(chosen, doc_point, px_per_doc, RECHOOSE_SWITCH_PX)) {
                            let open = constraint.has_choices() && dist_px <= RECHOOSE_OPEN_PX;
                            if let Some(r) = self.rulers.choosing.active.as_mut() {
                                r.first.timestamp_ns = ts;
                                r.first.view_revision = event.view_revision;
                                r.last_ts = ts;
                                if let RechoosePhase::Drawing { open: r_open, paused, back, recorded, estimated, .. } = &mut r.phase {
                                    *paused = false;
                                    *r_open = open;
                                    *back = ReturnToStart::from_distance(dist_px);
                                    *recorded = if open { vec![(moved, ink)] } else { Vec::new() };
                                    if event.flags.contains(SampleFlags::ESTIMATED) { estimated.insert(event.sequence); }
                                }
                            }
                            self.layer_interaction.changed = true;
                            return self.deliver_paint_event(target, moved, None, ink);
                        }
                        if !self.paint_queue_ready(target, 3) { return Err(event); }
                        if !self.redirect_stroke(Redirect {
                            target, chosen, next_cur: picked, replay: vec![(moved, ink)],
                            down_ts: ts, down_view: event.view_revision, cancel_ts: ts, reset_leg: true, dist_px,
                        }) { return Err(event); }
                        Ok(())
                    }
                    RechoosePhase::Drawing { cur, open, paused: false, back, recorded, .. } => {
                        let (mut cur, mut resolved, open, far, recorded_len) = (*cur, prev_resolved, *open, back.far(), recorded.len());
                        if resolved.is_none() && dist_px > layer_core::PERSPECTIVE_CHOOSE_PX {
                            let mut probe = constraint;
                            if let Some(picked) = probe.resolve_choice_at(doc_point, px_per_doc) {
                                cur = picked;
                                resolved = Some(probe);
                            }
                        }
                        let next_far = far.max(dist_px);
                        let still_open = open
                            && dist_px <= RECHOOSE_OPEN_PX
                            && !(next_far > RECHOOSE_SHADE_FAR_PX && dist_px < next_far - RECHOOSE_SHADE_BACK_PX);
                        let switch_to = if resolved.is_some() && still_open && let Some(cur_idx) = cur {
                            constraint.better_choice(cur_idx, doc_point, px_per_doc, RECHOOSE_SWITCH_PX)
                                .and_then(|next| constraint.resolved_choice(next).map(|c| (next, c)))
                        } else {
                            None
                        };
                        if let Some((next_idx, chosen)) = switch_to {
                            if !self.paint_queue_ready(target, 3 + recorded_len) { return Err(event); }
                            let cancel_ts = event.timestamp_ns.max(last_ts);
                            let mut replay = if let Some(RechoosePhase::Drawing { back, recorded, .. }) =
                                self.rulers.choosing.active.as_mut().map(|r| &mut r.phase)
                            {
                                if constraint.has_choices() { back.sample(event.surface_position, dist_px, 1. / scale); }
                                recorded.clone()
                            } else {
                                Vec::new()
                            };
                            replay.push((event, ink));
                            if !self.redirect_stroke(Redirect {
                                target, chosen, next_cur: Some(next_idx), replay,
                                down_ts: first_ts, down_view: first_view, cancel_ts, reset_leg: false, dist_px,
                            }) { return Err(event); }
                            return Ok(());
                        }
                        if let Some(r) = self.rulers.choosing.active.as_mut() {
                            r.last_ts = r.last_ts.max(event.timestamp_ns);
                            r.resolved = resolved;
                            if let RechoosePhase::Drawing { cur: r_cur, open: r_open, back, recorded, estimated, .. } = &mut r.phase {
                                *r_cur = cur;
                                if resolved.is_some() && constraint.has_choices() {
                                    back.sample(event.surface_position, dist_px, 1. / scale);
                                }
                                if !still_open {
                                    *r_open = false;
                                    recorded.clear();
                                } else if *r_open {
                                    recorded.push((event, ink));
                                    if recorded.len() >= RECHOOSE_MAX_EVENTS {
                                        *r_open = false;
                                        recorded.clear();
                                    }
                                }
                                if event.flags.contains(SampleFlags::ESTIMATED) { estimated.insert(event.sequence); }
                            }
                        }
                        self.deliver_paint_event(target, event, None, ink)
                    }
                }
            }
            PenPhase::Up | PenPhase::Cancel => {
                let r = self.rulers.choosing.active.take().unwrap();
                self.layer_interaction.changed = true;
                match r.phase {
                    RechoosePhase::GridTap if event.phase == PenPhase::Up => {
                        self.pen_contact = false;
                        if self.deliver_paint_event(r.target, r.first, Some(&r.down), None).is_err() {
                            self.rulers.choosing.active = Some(r);
                            self.pen_contact = true;
                            return Err(event);
                        }
                        if r.target != RechooseTarget::Paint { self.pen_contact = false; }
                        let out = self.deliver_paint_event(r.target, event, None, ink);
                        self.sync_stroke_pinned_masks();
                        out
                    }
                    RechoosePhase::GridTap => { self.pen_contact = false; self.sync_stroke_pinned_masks(); Ok(()) }
                    RechoosePhase::Drawing { .. } => {
                        let out = self.deliver_paint_event(r.target, event, None, if event.phase == PenPhase::Up { ink } else { None });
                        self.sync_stroke_pinned_masks();
                        out
                    }
                }
            }
            PenPhase::Down | PenPhase::Hover => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::test_support::{Recorder, event, invoke, key, layer, on_surface, session};
    use layer_core::authored::OccurrenceHandle;
    use layer_core::authored::vector::{Anchor, AnchorKind, Cap, ItemId, Join, Paint, PaintEntry, PathGeometry, PathItem, Record, Stroke, Style, Subpath, VectorObject};
    use layer_core::{DefaultBrushPreset, Perspective, PerspectivePreset, Ruler, RulerGeometry};
    use layer_render::FrameDemand;

    fn page_session() -> UiSession<Recorder> {
        let mut s = session(Platform::Gtk);
        s.set_viewport([1600., 1000.], [1600, 1000]).unwrap();
        invoke(&mut s, CommandId::FitCanvas);
        s
    }

    fn put_perspective(s: &mut UiSession<Recorder>, preset: PerspectivePreset) -> Ruler {
        let [w, h] = s.engine.document().composition().size;
        let guide = Perspective::preset(preset, Point { x: w as f32, y: h as f32 }, None);
        let ruler = Ruler::new(layer_core::authored::PortableId::random(), RulerGeometry::Perspective(guide));
        let mut all: Vec<_> = s.engine.document().rulers().collect();
        all.push(ruler);
        s.layer_edit(s.engine.document().ruler_edit(all).unwrap()).unwrap();
        s.sync_ruler_snapping();
        ruler
    }

    fn pen_event_at(s: &UiSession<Recorder>, seq: u64, phase: PenPhase, doc: [f32; 2], time_ns: u64, pressure: f32, flags: SampleFlags) -> PenEvent {
        let mut e = event(s, seq, phase, pressure);
        e.device_id = 1;
        e.timestamp_ns = time_ns;
        e.surface_position = on_surface(s, Point { x: doc[0], y: doc[1] });
        e.flags = flags;
        e
    }

    fn settle_frames(s: &mut UiSession<Recorder>, start_ns: u64) {
        for step in 0..8 {
            let t = start_ns + step * 16_000_000;
            s.frame(t, t).unwrap();
        }
    }

    fn straight_path(id: u64, points: &[[f64; 2]]) -> PathItem {
        let anchors: Vec<_> = points.iter().map(|&p| Anchor::new(p, [0.; 2], [0.; 2], AnchorKind::CORNER)).collect();
        let stroke = Stroke { cap: Cap::Round, join: Join::Round, ..Stroke::new(Paint::color(layer_core::color::RgbColor::BLACK), 4.) };
        PathItem::new(ItemId(id), std::sync::Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, false)]).unwrap()), std::sync::Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)])))
    }

    fn put_vector_paths(s: &mut UiSession<Recorder>, target: OccurrenceHandle, paths: Vec<PathItem>) {
        let object = VectorObject::from_records(paths.into_iter().map(Record::Path).collect());
        let edit = s.engine.document().vector_object_edit(target, object).unwrap();
        s.layer_edit(edit).unwrap();
        s.frame(1, 1).unwrap();
    }

    fn vector_paths_on(s: &UiSession<Recorder>, target: OccurrenceHandle) -> Vec<PathItem> {
        s.engine.document().scene().vector_layer(target).unwrap().paths().map(|(_, p)| p.clone()).collect()
    }

    #[test]
    fn perspective_hover_shows_enabled_directions_and_agrees_with_cursor_and_straight_ruler() {
        let mut s = page_session();
        let mut ruler = put_perspective(&mut s, PerspectivePreset::TwoPoint);
        invoke(&mut s, CommandId::Brush);
        let guide_alpha = |seg: &layer_render::CursorSegment| (seg.distance as u32 & 63) as f32 / 63.;
        let hover = |s: &mut UiSession<Recorder>, doc: [f32; 2]| {
            let e = pen_event_at(s, 1, PenPhase::Hover, doc, 1_000_000, 0., SampleFlags::PRIMARY);
            s.cursor_input(Some(e));
            let mut segments = Vec::new();
            s.append_ruler_overlay(&mut segments);
            let guides = segments.iter().filter(|seg| seg.marker < 0. && guide_alpha(seg) >= 0.99).count();
            let live = segments.iter().filter(|seg| seg.marker == 0.).count();
            let faint = segments.iter().filter(|seg| seg.marker < 0. && guide_alpha(seg) < 0.5).count();
            (guides, live, faint)
        };
        let (guides, live, faint) = hover(&mut s, [400., 350.]);
        assert_eq!((guides, live), (1, 3), "horizon + 3 striped hover directions");
        assert!(faint >= 10, "fan lines are much fainter than lines at the pen");

        s.interaction.facts.popup_open = true;
        assert_eq!(hover(&mut s, [400., 350.]).1, 0, "no live hover lines when cursor is hidden");
        s.interaction.facts.popup_open = false;

        if let RulerGeometry::Perspective(ref mut p) = ruler.geometry {
            p.off.set(1, true);
        }
        s.layer_edit(s.engine.document().ruler_edit(vec![ruler]).unwrap()).unwrap();
        assert_eq!(hover(&mut s, [400., 350.]).1, 2, "2 enabled striped directions");

        let straight = Ruler::new(
            layer_core::authored::PortableId::random(),
            RulerGeometry::Straight { start: Point { x: 200., y: 350. }, end: Point { x: 800., y: 350. }, parallel: false },
        );
        s.layer_edit(s.engine.document().ruler_edit(vec![ruler, straight]).unwrap()).unwrap();
        let (guides_on, live_on, _) = hover(&mut s, [400., 350.]);
        assert_eq!((guides_on, live_on), (2, 1), "horizon + straight ruler with 1 striped straight preview");
        let (guides_away, live_away, _) = hover(&mut s, [400., 650.]);
        assert_eq!((guides_away, live_away), (2, 2), "away from straight ruler, perspective directions return");
    }

    #[test]
    fn perspective_rest_late_frame_hatching_discard_tap_lost_up_escape_and_renderer_loss() {
        let mut s = page_session();
        put_perspective(&mut s, PerspectivePreset::TwoPoint);
        s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
        settle_frames(&mut s, 10_000_000);
        let start = [400., 700.];
        let unit = s.ruler_unit();
        let t0 = 1_000_000_000u64;

        let first_dab_radius = |pressure: f32| {
            let mut probe = page_session();
            put_perspective(&mut probe, PerspectivePreset::TwoPoint);
            probe.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
            settle_frames(&mut probe, 10_000_000);
            probe.engine.backend_mut().recorded_dabs.clear();
            probe.pen(pen_event_at(&probe, 1, PenPhase::Down, start, t0, pressure, SampleFlags::PRIMARY));
            probe.pen(pen_event_at(&probe, 2, PenPhase::Move, [start[0], start[1] - 45. * unit], t0, pressure, SampleFlags::PRIMARY));
            probe.pen(pen_event_at(&probe, 3, PenPhase::Up, [start[0], start[1] - 70. * unit], t0 + 15_000_000, pressure, SampleFlags::PRIMARY));
            settle_frames(&mut probe, t0 + 20_000_000);
            probe.engine.backend().recorded_dabs[0].radii[0]
        };
        let low_radius = first_dab_radius(0.2);
        let high_radius = first_dab_radius(0.85);
        assert!(high_radius > low_radius + 1.0);

        let before_doc = s.engine.document().artwork.clone();
        let before_checkpoint = s.engine.checkpoint();
        let est = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::ESTIMATED.0);
        s.pen(pen_event_at(&s, 10, PenPhase::Down, start, t0, 0.2, est));
        s.pen(pen_event_at(&s, 11, PenPhase::Move, [start[0] + 40. * unit, start[1]], t0 + 10_000_000, 0.6, est));
        s.frame(t0 + 10_000_000, t0 + 10_000_000).unwrap();
        assert!(s.engine.has_active_stroke());

        s.pen(pen_event_at(&s, 12, PenPhase::Move, [start[0] + 2. * unit, start[1]], t0 + 20_000_000, 0.6, SampleFlags::PRIMARY));
        s.frame(t0 + 20_000_000, t0 + 20_000_000).unwrap();
        assert!(s.engine.has_active_stroke());
        assert!(!matches!(s.frame_demand_raw(), FrameDemand::Wait));

        s.frame(t0 + 120_000_000, t0 + 120_000_000).unwrap();
        assert!(s.engine.has_active_stroke(), "100ms is too soon");

        s.frame(t0 + 195_000_000, t0 + 195_000_000).unwrap();
        assert!(s.engine.has_active_stroke(), "ink stays visible while paused");
        assert!(s.held_perspective_constraint().is_some());
        assert!(s.pen_contact && !s.canvas_idle());
        assert_eq!(s.stroke_lifecycle(), StrokeLifecycle::ContactHeld);
        assert!(!s.can_park_document());
        assert_eq!(s.engine.document().artwork, before_doc);
        assert_eq!(s.engine.checkpoint(), before_checkpoint);
        assert!(s.dispatch(UiAction::Invoke { command: CommandId::Ruler }).is_err());
        assert!(s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Move } }).is_err());

        let mut overlay = Vec::new();
        s.append_ruler_overlay(&mut overlay);
        assert_eq!(overlay.iter().filter(|seg| seg.marker < 0. && (seg.distance as u32 & 63) >= 62).count(), 1, "horizon");
        assert_eq!(overlay.iter().filter(|seg| seg.marker == 0.).count(), 3, "3 striped held directions");

        let dabs_before_other = canvas_dabs(&s);
        let mut other = pen_event_at(&s, 50, PenPhase::Down, [600., 600.], t0 + 200_000_000, 0.5, SampleFlags::PRIMARY);
        other.device_id = 2;
        s.pen(other);
        s.frame(t0 + 201_000_000, t0 + 201_000_000).unwrap();
        assert_eq!(canvas_dabs(&s), dabs_before_other);

        s.pen(pen_event_at(&s, 13, PenPhase::Move, [start[0], start[1] - 40. * unit], t0 + 205_000_000, 0.6, SampleFlags::PREDICTED));
        assert!(s.held_perspective_constraint().is_some());

        s.pen(pen_event_at(&s, 11, PenPhase::Move, [start[0] + 40. * unit, start[1]], t0 + 206_000_000, 0.99, SampleFlags::CORRECTION));
        s.pen(pen_event_at(&s, 10, PenPhase::Down, start, t0 + 207_000_000, 0.85, SampleFlags::CORRECTION));

        s.engine.backend_mut().recorded_dabs.clear();
        let undo_before = s.engine.undo_len();
        s.pen(pen_event_at(&s, 14, PenPhase::Move, [start[0], start[1] - 45. * unit], t0 + 210_000_000, 0.85, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 15, PenPhase::Up, [start[0], start[1] - 70. * unit], t0 + 225_000_000, 0.85, SampleFlags::PRIMARY));
        settle_frames(&mut s, t0 + 230_000_000);
        assert_eq!(s.engine.undo_len(), undo_before + 1);
        assert!(s.canvas_idle());
        let dabs = s.engine.backend().recorded_dabs.clone();
        assert!(!dabs.is_empty());
        assert!(dabs.iter().all(|d| (d.center.x - start[0]).abs() < 1.0));
        assert!((dabs[0].radii[0] - high_radius).abs() < 0.05);

        let t_late = t0 + 600_000_000;
        s.pen(pen_event_at(&s, 16, PenPhase::Down, start, t_late, 0.7, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 17, PenPhase::Move, [start[0] + 40. * unit, start[1]], t_late + 10_000_000, 0.7, SampleFlags::PRIMARY));
        s.frame(t_late + 10_000_000, t_late + 10_000_000).unwrap();
        s.pen(pen_event_at(&s, 18, PenPhase::Move, start, t_late + 20_000_000, 0.7, SampleFlags::PRIMARY));
        s.frame(t_late + 20_000_000, t_late + 20_000_000).unwrap();
        s.frame(t_late + 250_000_000, t_late + 250_000_000).unwrap();
        assert!(s.engine.has_active_stroke() && s.held_perspective_constraint().is_some(), "late frame enters pause with ink visible");
        assert!(key(&mut s, "Escape", true, false, false).handled);
        s.frame(t_late + 260_000_000, t_late + 260_000_000).unwrap();
        assert!(s.held_perspective_constraint().is_none() && !s.pen_contact && s.canvas_idle(), "Escape while held ends contact cleanly");

        let t_lost = t_late + 500_000_000;
        let undo_before_lost = s.engine.undo_len();
        s.pen(pen_event_at(&s, 70, PenPhase::Down, start, t_lost, 0.7, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 71, PenPhase::Move, [start[0] + 40. * unit, start[1]], t_lost + 10_000_000, 0.7, SampleFlags::PRIMARY));
        s.frame(t_lost + 10_000_000, t_lost + 10_000_000).unwrap();
        s.pen(pen_event_at(&s, 72, PenPhase::Move, start, t_lost + 20_000_000, 0.7, SampleFlags::PRIMARY));
        s.frame(t_lost + 20_000_000, t_lost + 20_000_000).unwrap();
        s.frame(t_lost + 220_000_000, t_lost + 220_000_000).unwrap();
        assert!(s.held_perspective_constraint().is_some());
        s.pen(pen_event_at(&s, 73, PenPhase::Down, start, t_lost + 230_000_000, 0.7, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 74, PenPhase::Move, [start[0], start[1] - 45. * unit], t_lost + 240_000_000, 0.7, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 75, PenPhase::Up, [start[0], start[1] - 70. * unit], t_lost + 250_000_000, 0.7, SampleFlags::PRIMARY));
        settle_frames(&mut s, t_lost + 260_000_000);
        assert_eq!(s.engine.undo_len(), undo_before_lost + 1, "a lost Up does not swallow the next Down from the same device");

        let undo_before = s.engine.undo_len();
        s.engine.backend_mut().recorded_dabs.clear();
        let t1 = t_lost + 500_000_000;
        s.pen(pen_event_at(&s, 20, PenPhase::Down, start, t1, 0.7, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 21, PenPhase::Move, [start[0], start[1] - 50. * unit], t1 + 10_000_000, 0.7, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 22, PenPhase::Move, [start[0], start[1] - 90. * unit], t1 + 20_000_000, 0.7, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 23, PenPhase::Move, start, t1 + 30_000_000, 0.7, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 24, PenPhase::Move, [start[0], start[1] + 50. * unit], t1 + 40_000_000, 0.7, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 25, PenPhase::Move, [start[0], start[1] + 90. * unit], t1 + 50_000_000, 0.7, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 26, PenPhase::Up, [start[0], start[1] + 90. * unit], t1 + 60_000_000, 0.7, SampleFlags::PRIMARY));
        settle_frames(&mut s, t1 + 70_000_000);
        assert_eq!(s.engine.undo_len(), undo_before + 1);
        let ys: Vec<f32> = s.engine.backend().recorded_dabs.iter().map(|d| d.center.y).collect();
        assert!(ys.iter().any(|&y| y < start[1] - 20. * unit) && ys.iter().any(|&y| y > start[1] + 20. * unit));

        let undo_before_return_lift = s.engine.undo_len();
        let t2 = t1 + 500_000_000;
        s.pen(pen_event_at(&s, 30, PenPhase::Down, start, t2, 0.7, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 31, PenPhase::Move, [start[0] + 40. * unit, start[1]], t2 + 10_000_000, 0.7, SampleFlags::PRIMARY));
        s.frame(t2 + 10_000_000, t2 + 10_000_000).unwrap();
        s.pen(pen_event_at(&s, 32, PenPhase::Move, [start[0] + 3. * unit, start[1]], t2 + 20_000_000, 0.7, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 33, PenPhase::Up, [start[0] + 3. * unit, start[1]], t2 + 30_000_000, 0.7, SampleFlags::PRIMARY));
        settle_frames(&mut s, t2 + 40_000_000);
        assert_eq!(s.engine.undo_len(), undo_before_return_lift + 1, "lifting near start keeps ink");

        let undo_before_tap = s.engine.undo_len();
        let t3 = t2 + 500_000_000;
        s.pen(pen_event_at(&s, 40, PenPhase::Down, start, t3, 0.7, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 41, PenPhase::Up, start, t3 + 10_000_000, 0.7, SampleFlags::PRIMARY));
        settle_frames(&mut s, t3 + 20_000_000);
        assert_eq!(s.engine.undo_len(), undo_before_tap + 1);

        let t_tremble = t3 + 500_000_000;
        let undo_before_tremble = s.engine.undo_len();
        let rest_pt = [start[0] + 5. * unit, start[1] - 4. * unit];
        s.pen(pen_event_at(&s, 90, PenPhase::Down, start, t_tremble, 0.7, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 91, PenPhase::Move, [start[0] + 40. * unit, start[1]], t_tremble + 10_000_000, 0.7, SampleFlags::PRIMARY));
        s.frame(t_tremble + 10_000_000, t_tremble + 10_000_000).unwrap();
        s.pen(pen_event_at(&s, 92, PenPhase::Move, rest_pt, t_tremble + 20_000_000, 0.7, SampleFlags::PRIMARY));
        s.frame(t_tremble + 20_000_000, t_tremble + 20_000_000).unwrap();
        s.frame(t_tremble + 220_000_000, t_tremble + 220_000_000).unwrap();
        assert!(s.held_perspective_constraint().is_some());
        s.pen(pen_event_at(&s, 93, PenPhase::Move, [start[0] + 7. * unit, start[1]], t_tremble + 230_000_000, 0.7, SampleFlags::PRIMARY));
        assert!(s.engine.has_active_stroke() && s.held_perspective_constraint().is_some(), "7px tremble stays paused inside rest circle with ink visible");
        s.pen(pen_event_at(&s, 94, PenPhase::Up, rest_pt, t_tremble + 240_000_000, 0.7, SampleFlags::PRIMARY));
        settle_frames(&mut s, t_tremble + 250_000_000);
        assert_eq!(s.engine.undo_len(), undo_before_tremble + 1, "lifting during pause keeps visible ink");

        let t_suspend = t_tremble + 500_000_000;
        s.pen(pen_event_at(&s, 80, PenPhase::Down, start, t_suspend, 0.7, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 81, PenPhase::Move, [start[0] + 40. * unit, start[1]], t_suspend + 10_000_000, 0.7, SampleFlags::PRIMARY));
        s.frame(t_suspend + 10_000_000, t_suspend + 10_000_000).unwrap();
        s.pen(pen_event_at(&s, 82, PenPhase::Move, start, t_suspend + 20_000_000, 0.7, SampleFlags::PRIMARY));
        s.frame(t_suspend + 20_000_000, t_suspend + 20_000_000).unwrap();
        s.frame(t_suspend + 220_000_000, t_suspend + 220_000_000).unwrap();
        assert!(s.held_perspective_constraint().is_some());
        s.suspend_renderer().unwrap();
        assert!(s.held_perspective_constraint().is_none() && !s.pen_contact);
    }

    #[test]
    fn held_vector_line_snaps_on_straight_ruler_but_not_on_perspective_guide() {
        let run = |mode: u8| {
            let mut s = page_session();
            layer(&mut s, LayerAction::NewVector);
            let target = s.engine.document().working.occurrence.unwrap();
            match mode {
                0 => {
                    let straight = Ruler::new(
                        layer_core::authored::PortableId::random(),
                        RulerGeometry::Straight { start: Point { x: 400., y: 200. }, end: Point { x: 400., y: 800. }, parallel: false },
                    );
                    s.layer_edit(s.engine.document().ruler_edit(vec![straight]).unwrap()).unwrap();
                    s.sync_ruler_snapping();
                }
                1 => { put_perspective(&mut s, PerspectivePreset::TwoPoint); }
                _ => {
                    let mut p = layer_core::Perspective::preset(PerspectivePreset::TwoPoint, s.page_size(), None);
                    p.off.set(0, true);
                    p.off.set(1, true);
                    let r = Ruler::new(layer_core::authored::PortableId::random(), RulerGeometry::Perspective(p));
                    s.layer_edit(s.engine.document().ruler_edit(vec![r]).unwrap()).unwrap();
                    s.sync_ruler_snapping();
                }
            }
            s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
            if mode == 2 {
                let hover = pen_event_at(&s, 0, PenPhase::Hover, [400., 700.], 500_000_000, 0., SampleFlags::PRIMARY);
                s.cursor_input(Some(hover));
                let snap = s.hover_ruler_constraint().expect("single enabled direction still shows hover line");
                assert!(snap.is_perspective() && !snap.has_choices());
                assert_eq!(snap.clipped_lines(layer_core::Rect { min: Point::default(), max: s.page_size() }, 1.).len(), 1);
            }
            let unit = s.ruler_unit();
            let start = [400., 700.];
            let t0 = 1_000_000_000u64;
            s.pen(pen_event_at(&s, 1, PenPhase::Down, start, t0, 0.3, SampleFlags::PRIMARY));
            for step in 1..=6 {
                let y = start[1] - 20. * step as f32 * unit;
                let t = t0 + step * 10_000_000;
                let pressure = 0.3 + 0.1 * step as f32;
                s.pen(pen_event_at(&s, 1 + step, PenPhase::Move, [start[0], y], t, pressure, SampleFlags::PRIMARY));
                s.frame(t, t).unwrap();
            }
            s.frame(t0 + 900_000_000, t0 + 900_000_000).unwrap();
            s.pen(pen_event_at(&s, 20, PenPhase::Up, [start[0], start[1] - 120. * unit], t0 + 920_000_000, 0.9, SampleFlags::PRIMARY));
            settle_frames(&mut s, t0 + 940_000_000);
            let paths = vector_paths_on(&s, target);
            assert_eq!(paths.len(), 1);
            let uniform_stroke = paths[0].style.strokes().next().is_some_and(|st| st.profile.is_none());
            uniform_stroke && paths[0].geometry.subpaths()[0].len() == 2
        };
        assert!(run(0), "straight ruler keeps shape snap");
        assert!(!run(1), "perspective guide disables shape snap");
        assert!(!run(2), "single-direction perspective guide keeps hover line and disables shape snap");
    }

    #[test]
    fn vector_eraser_follows_every_ruler_kind() {
        for (label, geometry) in [
            ("straight", Some(RulerGeometry::Straight { start: Point { x: 100., y: 500. }, end: Point { x: 900., y: 500. }, parallel: false })),
            ("parallel", Some(RulerGeometry::Straight { start: Point { x: 100., y: 500. }, end: Point { x: 900., y: 500. }, parallel: true })),
            ("radial", Some(RulerGeometry::Radial { center: Point { x: 200., y: 500. } })),
            ("perspective", None),
        ] {
            let mut s = page_session();
            layer(&mut s, LayerAction::NewVector);
            let target = s.engine.document().working.occurrence.unwrap();
            match geometry {
                None => { put_perspective(&mut s, PerspectivePreset::OnePoint); }
                Some(geometry) => {
                    let r = Ruler::new(layer_core::authored::PortableId::random(), geometry);
                    s.layer_edit(s.engine.document().ruler_edit(vec![r]).unwrap()).unwrap();
                }
            }
            s.sync_ruler_snapping();
            put_vector_paths(&mut s, target, vec![
                straight_path(1, &[[400., 400.], [400., 600.]]),
                straight_path(2, &[[400., 200.], [400., 320.]]),
            ]);
            invoke(&mut s, CommandId::Eraser);
            invoke(&mut s, CommandId::EraseWholePaths);
            s.dispatch(UiAction::SetBrushSize { value: 12. }).unwrap();
            let unit = s.ruler_unit();
            let start = [300., 500.];
            let t0 = 1_000_000_000u64;
            s.pen(pen_event_at(&s, 1, PenPhase::Down, start, t0, 1., SampleFlags::PRIMARY));
            s.pen(pen_event_at(&s, 2, PenPhase::Move, [start[0] + 40. * unit, start[1]], t0 + 10_000_000, 1., SampleFlags::PRIMARY));
            s.pen(pen_event_at(&s, 3, PenPhase::Move, [500., 260.], t0 + 20_000_000, 1., SampleFlags::PRIMARY));
            s.pen(pen_event_at(&s, 4, PenPhase::Up, [500., 260.], t0 + 30_000_000, 1., SampleFlags::PRIMARY));
            settle_frames(&mut s, t0 + 40_000_000);
            let remaining: Vec<_> = vector_paths_on(&s, target).into_iter().map(|p| p.id.0).collect();
            assert_eq!(remaining, [2], "{label}");
        }
    }

    #[test]
    fn perspective_rechoose_equals_lifting_and_pressing_again_across_all_modes() {
        let run_pair = |setup: &dyn Fn(&mut UiSession<Recorder>)| -> (Box<UiSession<Recorder>>, Box<UiSession<Recorder>>) {
            let mut a = Box::new(page_session());
            let mut b = Box::new(page_session());
            put_perspective(&mut a, PerspectivePreset::TwoPoint);
            put_perspective(&mut b, PerspectivePreset::TwoPoint);
            setup(&mut a);
            setup(&mut b);
            settle_frames(&mut a, 10_000_000);
            settle_frames(&mut b, 10_000_000);

            let unit = a.ruler_unit();
            let start = [400., 700.];
            let dir1 = [start[0] + 45. * unit, start[1]];
            let dir2_a = [start[0], start[1] - 40. * unit];
            let dir2_b = [start[0], start[1] - 80. * unit];
            let t0 = 1_000_000_000u64;
            let t_restart = t0 + 300_000_000;

            a.pen(pen_event_at(&a, 10, PenPhase::Down, start, t0, 0.75, SampleFlags::PRIMARY));
            a.pen(pen_event_at(&a, 11, PenPhase::Move, dir1, t0 + 15_000_000, 0.75, SampleFlags::PRIMARY));
            a.frame(t0 + 15_000_000, t0 + 15_000_000).unwrap();
            a.pen(pen_event_at(&a, 12, PenPhase::Move, start, t0 + 30_000_000, 0.75, SampleFlags::PRIMARY));
            a.frame(t0 + 30_000_000, t0 + 30_000_000).unwrap();
            a.frame(t0 + 210_000_000, t0 + 210_000_000).unwrap();
            assert!(a.held_perspective_constraint().is_some());

            b.pen(pen_event_at(&b, 10, PenPhase::Down, start, t0, 0.75, SampleFlags::PRIMARY));
            b.pen(pen_event_at(&b, 11, PenPhase::Move, dir1, t0 + 15_000_000, 0.75, SampleFlags::PRIMARY));
            b.frame(t0 + 15_000_000, t0 + 15_000_000).unwrap();
            b.pen(pen_event_at(&b, 12, PenPhase::Move, start, t0 + 30_000_000, 0.75, SampleFlags::PRIMARY));
            assert!(key(&mut b, "Escape", true, false, false).handled);
            b.frame(t0 + 40_000_000, t0 + 40_000_000).unwrap();
            assert!(b.canvas_idle());

            a.engine.backend_mut().recorded_dabs.clear();
            a.engine.backend_mut().recorded_liquify_batches.clear();
            b.engine.backend_mut().recorded_dabs.clear();
            b.engine.backend_mut().recorded_liquify_batches.clear();

            a.pen(pen_event_at(&a, 13, PenPhase::Move, dir2_a, t_restart, 0.75, SampleFlags::PRIMARY));
            a.pen(pen_event_at(&a, 14, PenPhase::Up, dir2_b, t_restart + 20_000_000, 0.75, SampleFlags::PRIMARY));

            b.pen(pen_event_at(&b, 20, PenPhase::Down, start, t_restart, 0.75, SampleFlags::PRIMARY));
            b.pen(pen_event_at(&b, 21, PenPhase::Move, dir2_a, t_restart, 0.75, SampleFlags::PRIMARY));
            b.pen(pen_event_at(&b, 22, PenPhase::Up, dir2_b, t_restart + 20_000_000, 0.75, SampleFlags::PRIMARY));

            settle_frames(&mut a, t_restart + 30_000_000);
            settle_frames(&mut b, t_restart + 30_000_000);
            (a, b)
        };

        let (a, b) = run_pair(&|s| { invoke(s, CommandId::Brush); });
        assert_eq!(a.engine.backend().recorded_dabs, b.engine.backend().recorded_dabs, "paint layer");
        assert_eq!(a.engine.undo_len(), b.engine.undo_len());

        let (a, b) = run_pair(&|s| {
            let active = occurrence_token(s.engine.document().working.occurrence.unwrap());
            layer(s, LayerAction::AddMask { id: active, replace: false });
            s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
        });
        assert_eq!(a.engine.backend().recorded_dabs, b.engine.backend().recorded_dabs, "layer mask");
        assert_eq!(a.engine.undo_len(), b.engine.undo_len());

        let (a, b) = run_pair(&|s| {
            layer(s, LayerAction::NewVector);
            s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
        });
        let target_a = a.engine.document().working.occurrence.unwrap();
        let target_b = b.engine.document().working.occurrence.unwrap();
        assert_eq!(vector_paths_on(&a, target_a), vector_paths_on(&b, target_b), "vector layer");
        assert_eq!(a.engine.undo_len(), b.engine.undo_len());

        let (a, b) = run_pair(&|s| {
            layer(s, LayerAction::NewVector);
            let target = s.engine.document().working.occurrence.unwrap();
            put_vector_paths(s, target, vec![
                straight_path(1, &[[440., 660.], [440., 740.]]),
                straight_path(2, &[[360., 640.], [440., 640.]]),
            ]);
            invoke(s, CommandId::Eraser);
            invoke(s, CommandId::EraseWholePaths);
            s.dispatch(UiAction::SetBrushSize { value: 12. }).unwrap();
        });
        let target_a = a.engine.document().working.occurrence.unwrap();
        let target_b = b.engine.document().working.occurrence.unwrap();
        assert_eq!(vector_paths_on(&a, target_a), vector_paths_on(&b, target_b), "vector eraser");
        assert_eq!(vector_paths_on(&a, target_a).iter().map(|p| p.id.0).collect::<Vec<_>>(), [1]);
        assert_eq!(a.engine.undo_len(), b.engine.undo_len());

        let (a, b) = run_pair(&|s| {
            s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Ruler { kind: RulerKind::Symmetry } } }).unwrap();
            invoke(s, CommandId::Brush);
        });
        assert_eq!(a.engine.backend().recorded_dabs, b.engine.backend().recorded_dabs, "with symmetry on");
        assert_eq!(a.engine.backend().last_style.as_ref().unwrap().symmetry, b.engine.backend().last_style.as_ref().unwrap().symmetry);
        assert!(a.engine.backend().last_style.as_ref().unwrap().symmetry.is_some());

        let (a, b) = run_pair(&|s| {
            s.select_brush(DefaultBrushPreset::WatercolorWash as u32).unwrap();
            let target = s.engine.document().working.target.unwrap();
            s.engine.backend_mut().wet.wet.push(layer_render::WetLayerStatus {
                target,
                stroke: layer_core::StrokeId(1),
                current_capture: None,
            });
            s.pen(pen_event_at(s, 1, PenPhase::Down, [150., 150.], 1_000_000, 0.7, SampleFlags::PRIMARY));
            s.pen(pen_event_at(s, 2, PenPhase::Up, [220., 150.], 2_000_000, 0.7, SampleFlags::PRIMARY));
            settle_frames(s, 3_000_000);
        });
        assert_eq!(a.engine.backend().recorded_dabs, b.engine.backend().recorded_dabs, "over wet watercolor");
        assert_eq!(a.engine.backend().ended.len(), b.engine.backend().ended.len());
        assert_eq!(a.engine.undo_len(), b.engine.undo_len());

        let mut sa = page_session();
        let mut sb = page_session();
        for s in [&mut sa, &mut sb] {
            put_perspective(s, PerspectivePreset::TwoPoint);
            s.select_brush(DefaultBrushPreset::Paintbrush as u32).unwrap();
            settle_frames(s, 10_000_000);
            s.renderer_mut().hold_captures = true;
            s.pen(pen_event_at(s, 1, PenPhase::Down, [120., 120.], 100_000_000, 0.6, SampleFlags::PRIMARY));
            s.pen(pen_event_at(s, 2, PenPhase::Up, [120., 120.], 110_000_000, 0.6, SampleFlags::PRIMARY));
            s.frame(120_000_000, 120_000_000).unwrap();
            assert!(s.engine.raster_edit_pending());
        }
        let unit = sa.ruler_unit();
        let start = [400., 700.];
        let dir1 = [start[0] + 45. * unit, start[1]];
        let dir2_a = [start[0], start[1] - 40. * unit];
        let dir2_b = [start[0], start[1] - 80. * unit];
        let t0 = 1_000_000_000u64;
        let t_restart = t0 + 300_000_000;
        sa.pen(pen_event_at(&sa, 10, PenPhase::Down, start, t0, 0.75, SampleFlags::PRIMARY));
        sa.pen(pen_event_at(&sa, 11, PenPhase::Move, dir1, t0 + 15_000_000, 0.75, SampleFlags::PRIMARY));
        sa.frame(t0 + 15_000_000, t0 + 15_000_000).unwrap();
        sa.pen(pen_event_at(&sa, 12, PenPhase::Move, start, t0 + 30_000_000, 0.75, SampleFlags::PRIMARY));
        sa.frame(t0 + 30_000_000, t0 + 30_000_000).unwrap();
        sa.frame(t0 + 210_000_000, t0 + 210_000_000).unwrap();
        assert!(sa.held_perspective_constraint().is_some());

        sb.pen(pen_event_at(&sb, 10, PenPhase::Down, start, t0, 0.75, SampleFlags::PRIMARY));
        sb.pen(pen_event_at(&sb, 11, PenPhase::Move, dir1, t0 + 15_000_000, 0.75, SampleFlags::PRIMARY));
        sb.frame(t0 + 15_000_000, t0 + 15_000_000).unwrap();
        sb.pen(pen_event_at(&sb, 12, PenPhase::Move, start, t0 + 30_000_000, 0.75, SampleFlags::PRIMARY));
        assert!(key(&mut sb, "Escape", true, false, false).handled);
        sb.frame(t0 + 40_000_000, t0 + 40_000_000).unwrap();
        assert!(sb.held_perspective_constraint().is_none());

        sa.engine.backend_mut().recorded_dabs.clear();
        sb.engine.backend_mut().recorded_dabs.clear();
        sa.pen(pen_event_at(&sa, 13, PenPhase::Move, dir2_a, t_restart, 0.75, SampleFlags::PRIMARY));
        sa.pen(pen_event_at(&sa, 14, PenPhase::Up, dir2_b, t_restart + 20_000_000, 0.75, SampleFlags::PRIMARY));
        sb.pen(pen_event_at(&sb, 20, PenPhase::Down, start, t_restart, 0.75, SampleFlags::PRIMARY));
        sb.pen(pen_event_at(&sb, 21, PenPhase::Move, dir2_a, t_restart, 0.75, SampleFlags::PRIMARY));
        sb.pen(pen_event_at(&sb, 22, PenPhase::Up, dir2_b, t_restart + 20_000_000, 0.75, SampleFlags::PRIMARY));
        sa.renderer_mut().hold_captures = false;
        sb.renderer_mut().hold_captures = false;
        settle_frames(&mut sa, t_restart + 30_000_000);
        settle_frames(&mut sb, t_restart + 30_000_000);
        assert!(sa.canvas_idle() && sb.canvas_idle());
        assert!(!sa.engine.raster_edit_pending() && !sb.engine.raster_edit_pending());
        assert_eq!(sa.engine.backend().recorded_dabs, sb.engine.backend().recorded_dabs, "right after unpublished stamp stroke");
        assert_eq!(sa.engine.undo_len(), sb.engine.undo_len());

        let (a, b) = run_pair(&|s| {
            let first = occurrence_token(s.engine.document().working.occurrence.unwrap());
            invoke(s, CommandId::AddLayer);
            layer(s, LayerAction::ToggleSelection { id: first });
            invoke(s, CommandId::Liquify);
        });
        assert_eq!(a.engine.backend().prepared_liquify.len(), 2);
        assert_eq!(b.engine.backend().prepared_liquify.len(), 2);
        assert_eq!(a.engine.backend().recorded_liquify_batches.len(), b.engine.backend().recorded_liquify_batches.len(), "liquify on several layers");
        assert_eq!(a.engine.backend().recorded_dabs, b.engine.backend().recorded_dabs, "liquify on several layers dabs");
        assert_eq!(a.engine.undo_len(), b.engine.undo_len());
    }

    fn canvas_dabs(s: &UiSession<Recorder>) -> Vec<layer_render::Dab> {
        s.engine.backend().canvas_batches.iter().flat_map(|(_, _, dabs)| dabs.iter().copied()).collect()
    }

    fn canvas_work(s: &UiSession<Recorder>) -> Vec<(layer_render::DabStyle, layer_render::Dab)> {
        s.engine.backend().canvas_batches.iter()
            .flat_map(|(_, style, dabs)| dabs.iter().map(|&dab| (style.clone(), dab)))
            .collect()
    }

    #[test]
    fn perspective_wrong_first_hook_redirects_and_matches_pixels_across_brushes_and_vector() {
        let setup_guide = |s: &mut UiSession<Recorder>, only_vertical: bool| {
            let [w, h] = s.engine.document().composition().size;
            let mut p = Perspective::preset(PerspectivePreset::TwoPoint, Point { x: w as f32, y: h as f32 }, None);
            if only_vertical {
                p.off.set(0, true);
                p.off.set(1, true);
            }
            let r = Ruler::new(layer_core::authored::PortableId::random(), RulerGeometry::Perspective(p));
            s.layer_edit(s.engine.document().ruler_edit(vec![r]).unwrap()).unwrap();
            s.sync_ruler_snapping();
        };
        let drive_hook = |s: &mut UiSession<Recorder>, start: [f32; 2], t0: u64| {
            let unit = s.ruler_unit();
            let hook = [start[0] + 10. * unit, start[1] - 3. * unit];
            let steer = [start[0] + 3. * unit, start[1] - 42. * unit];
            let end = [start[0], start[1] - 110. * unit];
            s.pen(pen_event_at(s, 10, PenPhase::Down, start, t0, 0.7, SampleFlags::PRIMARY));
            s.pen(pen_event_at(s, 11, PenPhase::Move, hook, t0 + 10_000_000, 0.72, SampleFlags::PRIMARY));
            s.frame(t0 + 10_000_000, t0 + 10_000_000).unwrap();
            s.pen(pen_event_at(s, 12, PenPhase::Move, steer, t0 + 20_000_000, 0.78, SampleFlags::PRIMARY));
            s.frame(t0 + 20_000_000, t0 + 20_000_000).unwrap();
            let redirect_dabs = canvas_dabs(s).len();
            s.pen(pen_event_at(s, 13, PenPhase::Move, end, t0 + 30_000_000, 0.8, SampleFlags::PRIMARY));
            s.pen(pen_event_at(s, 14, PenPhase::Up, end, t0 + 40_000_000, 0.8, SampleFlags::PRIMARY));
            settle_frames(s, t0 + 50_000_000);
            redirect_dabs
        };
        let start = [400., 700.];
        let t0 = 1_000_000_000u64;

        for (label, preset) in [("ordinary GPen", DefaultBrushPreset::GPen), ("wet WatercolorWash", DefaultBrushPreset::WatercolorWash)] {
            let mut redirected = page_session();
            let mut clean = page_session();
            setup_guide(&mut redirected, false);
            setup_guide(&mut clean, true);
            for s in [&mut redirected, &mut clean] {
                s.select_brush(preset as u32).unwrap();
                settle_frames(s, 10_000_000);
            }
            clean.pen(pen_event_at(&clean, 1, PenPhase::Down, start, 500_000_000, 0.7, SampleFlags::PRIMARY));
            clean.pen(pen_event_at(&clean, 2, PenPhase::Up, start, 510_000_000, 0.7, SampleFlags::PRIMARY));
            settle_frames(&mut clean, 520_000_000);
            invoke(&mut clean, CommandId::Undo);
            settle_frames(&mut clean, 700_000_000);
            for s in [&mut redirected, &mut clean] {
                s.engine.backend_mut().canvas_batches.clear();
                s.engine.backend_mut().recorded_dabs.clear();
                s.engine.backend_mut().reset_submits = 0;
            }
            let undo_before = redirected.engine.undo_len();
            let redirect_frame_dabs = drive_hook(&mut redirected, start, t0);
            drive_hook(&mut clean, start, t0);
            if preset == DefaultBrushPreset::GPen {
                assert!(redirect_frame_dabs > 0, "{label}: redirect frame renders immediately with no blank flicker");
            }
            assert_eq!(redirected.engine.undo_len(), undo_before + 1, "{label}: one undo step");
            assert!(redirected.engine.backend().reset_submits >= 1, "{label}: redirected stroke resets prior wrong-direction ink");
            let dabs_a = canvas_dabs(&redirected);
            assert!(!dabs_a.is_empty());
            assert!(dabs_a.iter().all(|d| (d.center.x - start[0]).abs() < 1.0), "{label}: zero ink left on wrong direction");
            assert_eq!(canvas_work(&redirected), canvas_work(&clean), "{label}: final batches match direct stroke");
        }

        let mut vec_a = page_session();
        let mut vec_b = page_session();
        setup_guide(&mut vec_a, false);
        setup_guide(&mut vec_b, true);
        for s in [&mut vec_a, &mut vec_b] {
            layer(s, LayerAction::NewVector);
            s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
            settle_frames(s, 10_000_000);
        }
        let target_a = vec_a.engine.document().working.occurrence.unwrap();
        let target_b = vec_b.engine.document().working.occurrence.unwrap();
        let undo_before = vec_a.engine.undo_len();
        drive_hook(&mut vec_a, start, t0);
        drive_hook(&mut vec_b, start, t0);
        assert_eq!(vec_a.engine.undo_len(), undo_before + 1);
        assert_eq!(vector_paths_on(&vec_a, target_a), vector_paths_on(&vec_b, target_b), "vector layer matches direct stroke");

        let mut ve = page_session();
        setup_guide(&mut ve, false);
        layer(&mut ve, LayerAction::NewVector);
        let target = ve.engine.document().working.occurrence.unwrap();
        put_vector_paths(&mut ve, target, vec![
            straight_path(1, &[[414., 660.], [414., 740.]]),
            straight_path(2, &[[360., 620.], [440., 620.]]),
        ]);
        invoke(&mut ve, CommandId::Eraser);
        invoke(&mut ve, CommandId::EraseWholePaths);
        ve.dispatch(UiAction::SetBrushSize { value: 12. }).unwrap();
        let undo_before = ve.engine.undo_len();
        drive_hook(&mut ve, start, t0);
        assert_eq!(ve.engine.undo_len(), undo_before + 1);
        let remaining: Vec<_> = vector_paths_on(&ve, target).into_iter().map(|p| p.id.0).collect();
        assert_eq!(remaining, [1], "vector eraser restores path touched by wrong hook and erases final direction");

        let mut sym_a = page_session();
        let mut sym_b = page_session();
        setup_guide(&mut sym_a, false);
        setup_guide(&mut sym_b, true);
        for s in [&mut sym_a, &mut sym_b] {
            s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Ruler { kind: RulerKind::Symmetry } } }).unwrap();
            invoke(s, CommandId::Brush);
            s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
            settle_frames(s, 10_000_000);
        }
        sym_b.pen(pen_event_at(&sym_b, 1, PenPhase::Down, start, 500_000_000, 0.7, SampleFlags::PRIMARY));
        sym_b.pen(pen_event_at(&sym_b, 2, PenPhase::Up, start, 510_000_000, 0.7, SampleFlags::PRIMARY));
        settle_frames(&mut sym_b, 520_000_000);
        invoke(&mut sym_b, CommandId::Undo);
        settle_frames(&mut sym_b, 700_000_000);
        for s in [&mut sym_a, &mut sym_b] {
            s.engine.backend_mut().canvas_batches.clear();
        }
        drive_hook(&mut sym_a, start, t0);
        drive_hook(&mut sym_b, start, t0);
        assert_eq!(canvas_work(&sym_a), canvas_work(&sym_b), "symmetry redirected stroke matches direct stroke");
        assert!(sym_a.engine.backend().last_style.as_ref().unwrap().symmetry.is_some());

        let mut fe = page_session();
        let mut guide = Perspective::preset(PerspectivePreset::TwoPoint, fe.page_size(), None);
        guide = guide.toggle_fisheye(fe.page_size());
        let r = Ruler::new(layer_core::authored::PortableId::random(), RulerGeometry::Perspective(guide));
        fe.layer_edit(fe.engine.document().ruler_edit(vec![r]).unwrap()).unwrap();
        fe.sync_ruler_snapping();
        fe.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
        settle_frames(&mut fe, 10_000_000);
        fe.engine.backend_mut().canvas_batches.clear();
        let fe_start = [480., 620.];
        let unit = fe.ruler_unit();
        let undo_fe = fe.engine.undo_len();
        fe.pen(pen_event_at(&fe, 1, PenPhase::Down, fe_start, t0, 0.7, SampleFlags::PRIMARY));
        fe.pen(pen_event_at(&fe, 2, PenPhase::Move, [fe_start[0] + 10. * unit, fe_start[1]], t0 + 10_000_000, 0.7, SampleFlags::PRIMARY));
        fe.frame(t0 + 10_000_000, t0 + 10_000_000).unwrap();
        fe.pen(pen_event_at(&fe, 3, PenPhase::Move, [fe_start[0], fe_start[1] - 48. * unit], t0 + 20_000_000, 0.7, SampleFlags::PRIMARY));
        fe.pen(pen_event_at(&fe, 4, PenPhase::Up, [fe_start[0], fe_start[1] - 96. * unit], t0 + 30_000_000, 0.7, SampleFlags::PRIMARY));
        settle_frames(&mut fe, t0 + 40_000_000);
        assert_eq!(fe.engine.undo_len(), undo_fe + 1);
        assert!(fe.engine.backend().reset_submits >= 1, "fisheye hook redirects onto curved ray");
        let fe_dabs = canvas_dabs(&fe);
        assert!(fe_dabs.iter().any(|d| d.center.y < fe_start[1] - 40. * unit));
        assert!(fe_dabs.iter().all(|d| (d.center.x - fe_start[0]).abs() < 20. * unit));

        let mut ex = page_session();
        let mut ex_guide = Perspective::preset(PerspectivePreset::TwoPoint, ex.page_size(), None);
        ex_guide = ex_guide.add_extra_point(Point { x: 400., y: 300. }).unwrap().0;
        let ex_r = Ruler::new(layer_core::authored::PortableId::random(), RulerGeometry::Perspective(ex_guide));
        ex.layer_edit(ex.engine.document().ruler_edit(vec![ex_r]).unwrap()).unwrap();
        ex.sync_ruler_snapping();
        ex.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
        settle_frames(&mut ex, 10_000_000);
        ex.engine.backend_mut().canvas_batches.clear();
        let ex_start = [600., 700.];
        let ex_u = ex.ruler_unit();
        let to_ex = Point { x: 400. - ex_start[0], y: 300. - ex_start[1] };
        let to_ex_len = to_ex.x.hypot(to_ex.y);
        let ex_dir = [to_ex.x / to_ex_len, to_ex.y / to_ex_len];
        let undo_ex = ex.engine.undo_len();
        ex.pen(pen_event_at(&ex, 1, PenPhase::Down, ex_start, t0, 0.7, SampleFlags::PRIMARY));
        ex.pen(pen_event_at(&ex, 2, PenPhase::Move, [ex_start[0], ex_start[1] - 10. * ex_u], t0 + 10_000_000, 0.7, SampleFlags::PRIMARY));
        ex.frame(t0 + 10_000_000, t0 + 10_000_000).unwrap();
        ex.pen(pen_event_at(&ex, 3, PenPhase::Move, [ex_start[0] + ex_dir[0] * 50. * ex_u, ex_start[1] + ex_dir[1] * 50. * ex_u], t0 + 20_000_000, 0.7, SampleFlags::PRIMARY));
        ex.pen(pen_event_at(&ex, 4, PenPhase::Up, [ex_start[0] + ex_dir[0] * 100. * ex_u, ex_start[1] + ex_dir[1] * 100. * ex_u], t0 + 30_000_000, 0.7, SampleFlags::PRIMARY));
        settle_frames(&mut ex, t0 + 40_000_000);
        assert_eq!(ex.engine.undo_len(), undo_ex + 1);
        let ex_dabs = canvas_dabs(&ex);
        assert!(ex_dabs.iter().all(|d| ((d.center.x - ex_start[0]) * ex_dir[1] - (d.center.y - ex_start[1]) * ex_dir[0]).abs() < 1.5), "extra point redirect aligns to extra ray");

        let mut gs = page_session();
        put_perspective(&mut gs, PerspectivePreset::TwoPoint);
        gs.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Ruler { kind: RulerKind::Perspective } } }).unwrap();
        gs.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGrid { face: Some(layer_core::PerspectiveFace::Floor) } }).unwrap();
        gs.set_ruler_control("ruler_grid_size", 64., true).unwrap();
        gs.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGridSnap }).unwrap();
        let gguide = gs.selected_ruler().unwrap().geometry.perspective().unwrap();
        let gmap = gguide.grid_map(gs.page_size().x).unwrap();
        let ginv = gmap.inverse().unwrap();
        let gsize = gguide.grid.unwrap().size;
        let is_grid = |v: f32| (v / gsize - (v / gsize).round()).abs() < 0.03;
        invoke(&mut gs, CommandId::Brush);
        gs.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
        settle_frames(&mut gs, 10_000_000);
        gs.engine.backend_mut().canvas_batches.clear();
        gs.engine.backend_mut().reset_submits = 0;
        let gpress = gmap.map(Point { x: gsize * 0.35, y: gsize * 0.35 }).unwrap();
        let gd0 = layer_core::Perspective::target_direction(gguide.targets()[0], gpress).unwrap();
        let gd1 = layer_core::Perspective::target_direction(gguide.targets()[1], gpress).unwrap();
        let gu = gs.ruler_unit();
        let undo_gs = gs.engine.undo_len();
        gs.pen(pen_event_at(&gs, 1, PenPhase::Down, [gpress.x, gpress.y], t0, 0.7, SampleFlags::PRIMARY));
        gs.pen(pen_event_at(&gs, 2, PenPhase::Move, [gpress.x + gd0.x * 10. * gu, gpress.y + gd0.y * 10. * gu], t0 + 10_000_000, 0.7, SampleFlags::PRIMARY));
        gs.frame(t0 + 10_000_000, t0 + 10_000_000).unwrap();
        gs.pen(pen_event_at(&gs, 3, PenPhase::Move, [gpress.x + gd1.x * 45. * gu, gpress.y + gd1.y * 45. * gu], t0 + 20_000_000, 0.7, SampleFlags::PRIMARY));
        gs.pen(pen_event_at(&gs, 4, PenPhase::Up, [gpress.x + gd1.x * 90. * gu, gpress.y + gd1.y * 90. * gu], t0 + 30_000_000, 0.7, SampleFlags::PRIMARY));
        settle_frames(&mut gs, t0 + 40_000_000);
        assert_eq!(gs.engine.undo_len(), undo_gs + 1);
        assert!(gs.engine.backend().reset_submits >= 1, "grid snap wrong hook redirects onto second grid axis");
        let gs_dabs = canvas_dabs(&gs);
        assert!(!gs_dabs.is_empty());
        assert!(gs_dabs.iter().all(|d| is_grid(ginv.map(d.center).unwrap().x)), "every grid-snap dab lies on redirected grid line");
    }

    #[test]
    fn perspective_shading_closed_circle_and_zigzag_never_discard_or_flip() {
        let mut s = page_session();
        put_perspective(&mut s, PerspectivePreset::TwoPoint);
        s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
        settle_frames(&mut s, 10_000_000);
        let unit = s.ruler_unit();
        let start = [400., 700.];
        let mut t = 1_000_000_000u64;
        let mut seq = 1u64;

        let undo_start = s.engine.undo_len();
        for end_px in [0.0_f32, 1.5, 3.0, 5.0, 6.5] {
            s.pen(pen_event_at(&s, seq, PenPhase::Down, start, t, 0.7, SampleFlags::PRIMARY));
            seq += 1; t += 10_000_000;
            s.pen(pen_event_at(&s, seq, PenPhase::Move, [start[0], start[1] - 48. * unit], t, 0.7, SampleFlags::PRIMARY));
            seq += 1; t += 10_000_000;
            s.frame(t, t).unwrap();
            s.pen(pen_event_at(&s, seq, PenPhase::Move, [start[0], start[1] - end_px * unit], t, 0.7, SampleFlags::PRIMARY));
            seq += 1; t += 10_000_000;
            s.pen(pen_event_at(&s, seq, PenPhase::Up, [start[0], start[1] - end_px * unit], t, 0.7, SampleFlags::PRIMARY));
            seq += 1; t += 10_000_000;
            settle_frames(&mut s, t);
            t += 200_000_000;
        }
        assert_eq!(s.engine.undo_len(), undo_start + 5, "all five shading marks ending 0..7px from start are kept");

        let undo_circle = s.engine.undo_len();
        let center = [520., 680.];
        let radius = 24. * unit;
        let p0 = [center[0] + radius, center[1]];
        s.pen(pen_event_at(&s, seq, PenPhase::Down, p0, t, 0.7, SampleFlags::PRIMARY));
        seq += 1; t += 10_000_000;
        for step in 1..=16 {
            let a = step as f32 * std::f32::consts::TAU / 16.;
            let pt = [center[0] + radius * a.cos(), center[1] + radius * a.sin()];
            s.pen(pen_event_at(&s, seq, PenPhase::Move, pt, t, 0.7, SampleFlags::PRIMARY));
            seq += 1; t += 8_000_000;
        }
        s.pen(pen_event_at(&s, seq, PenPhase::Up, p0, t, 0.7, SampleFlags::PRIMARY));
        seq += 1; t += 10_000_000;
        settle_frames(&mut s, t);
        assert_eq!(s.engine.undo_len(), undo_circle + 1, "closed circle beside perspective guide is kept");

        t += 300_000_000;
        s.engine.backend_mut().canvas_batches.clear();
        s.engine.backend_mut().reset_submits = 0;
        let undo_zig = s.engine.undo_len();
        s.pen(pen_event_at(&s, seq, PenPhase::Down, start, t, 0.7, SampleFlags::PRIMARY));
        seq += 1; t += 10_000_000;
        s.pen(pen_event_at(&s, seq, PenPhase::Move, [start[0], start[1] - 30. * unit], t, 0.7, SampleFlags::PRIMARY));
        seq += 1; t += 10_000_000;
        s.frame(t, t).unwrap();
        s.pen(pen_event_at(&s, seq, PenPhase::Move, [start[0], start[1] - 15. * unit], t, 0.7, SampleFlags::PRIMARY));
        seq += 1; t += 10_000_000;
        s.pen(pen_event_at(&s, seq, PenPhase::Move, [start[0] + 45. * unit, start[1]], t, 0.7, SampleFlags::PRIMARY));
        seq += 1; t += 10_000_000;
        s.pen(pen_event_at(&s, seq, PenPhase::Up, [start[0] + 45. * unit, start[1]], t, 0.7, SampleFlags::PRIMARY));
        t += 10_000_000;
        settle_frames(&mut s, t);
        assert_eq!(s.engine.undo_len(), undo_zig + 1);
        assert_eq!(s.engine.backend().reset_submits, 0, "zigzag inside 160px locks direction after >8px pullback");
        assert!(canvas_dabs(&s).iter().all(|d| (d.center.x - start[0]).abs() < 1.0), "zigzag stays on vertical");
    }

    #[test]
    fn perspective_pause_on_12px_line_same_direction_skips_redraw_and_lift_during_pause_keeps_ink() {
        let mut s = page_session();
        put_perspective(&mut s, PerspectivePreset::TwoPoint);
        s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
        settle_frames(&mut s, 10_000_000);
        let unit = s.ruler_unit();
        let start = [400., 700.];
        let t0 = 1_000_000_000u64;

        s.engine.backend_mut().canvas_batches.clear();
        s.engine.backend_mut().reset_submits = 0;
        let undo0 = s.engine.undo_len();
        s.pen(pen_event_at(&s, 1, PenPhase::Down, start, t0, 0.7, SampleFlags::PRIMARY));
        for step in 1u64..=12 {
            let y = start[1] - (step as f32 / 12. * 80.) * unit;
            s.pen(pen_event_at(&s, 1 + step, PenPhase::Move, [start[0], y], t0 + step * 8_000_000, 0.7, SampleFlags::PRIMARY));
        }
        s.frame(t0 + 100_000_000, t0 + 100_000_000).unwrap();
        s.pen(pen_event_at(&s, 14, PenPhase::Move, [start[0], start[1] - 3. * unit], t0 + 110_000_000, 0.7, SampleFlags::PRIMARY));
        s.frame(t0 + 110_000_000, t0 + 110_000_000).unwrap();
        s.frame(t0 + 300_000_000, t0 + 300_000_000).unwrap();
        assert!(s.engine.has_active_stroke() && s.held_perspective_constraint().is_some(), "pause keeps ink visible");

        s.pen(pen_event_at(&s, 15, PenPhase::Move, [start[0], start[1] - 21. * unit], t0 + 310_000_000, 0.7, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 16, PenPhase::Up, [start[0], start[1] - 21. * unit], t0 + 320_000_000, 0.7, SampleFlags::PRIMARY));
        settle_frames(&mut s, t0 + 330_000_000);
        assert_eq!(s.engine.backend().reset_submits, 0, "picking the same direction after pause redraws nothing");
        assert_eq!(s.engine.undo_len(), undo0 + 1);
        let top_y = canvas_dabs(&s).iter().map(|d| d.center.y).fold(f32::INFINITY, f32::min);
        assert!(top_y < start[1] - 50. * unit, "full 80px ink before pause stays after 21px lift: top_y={top_y}, start={} unit={unit}", start[1]);

        let t0b = t0 + 600_000_000;
        s.engine.backend_mut().reset_submits = 0;
        s.pen(pen_event_at(&s, 17, PenPhase::Down, start, t0b, 0.7, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 100, PenPhase::Move, [start[0], start[1] - 12. * unit], t0b + 10_000_000, 0.7, SampleFlags::PRIMARY));
        s.frame(t0b + 10_000_000, t0b + 10_000_000).unwrap();
        s.pen(pen_event_at(&s, 101, PenPhase::Move, [start[0], start[1] - 3. * unit], t0b + 20_000_000, 0.7, SampleFlags::PRIMARY));
        s.frame(t0b + 20_000_000, t0b + 20_000_000).unwrap();
        s.frame(t0b + 200_000_000, t0b + 200_000_000).unwrap();
        assert!(s.engine.has_active_stroke() && s.held_perspective_constraint().is_some(), "pause works on a 12px line with ink still visible");
        s.pen(pen_event_at(&s, 102, PenPhase::Move, [start[0], start[1] - 30. * unit], t0b + 210_000_000, 0.7, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 103, PenPhase::Up, [start[0], start[1] - 50. * unit], t0b + 220_000_000, 0.7, SampleFlags::PRIMARY));
        settle_frames(&mut s, t0b + 230_000_000);
        assert_eq!(s.engine.backend().reset_submits, 0, "12px pause same direction skips redraw");
        assert_eq!(s.engine.undo_len(), undo0 + 2);

        let t1 = t0b + 600_000_000;
        s.engine.backend_mut().canvas_batches.clear();
        s.engine.backend_mut().reset_submits = 0;
        let undo1 = s.engine.undo_len();
        s.pen(pen_event_at(&s, 110, PenPhase::Down, start, t1, 0.7, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 111, PenPhase::Move, [start[0] + 12. * unit, start[1]], t1 + 10_000_000, 0.7, SampleFlags::PRIMARY));
        s.frame(t1 + 10_000_000, t1 + 10_000_000).unwrap();
        s.pen(pen_event_at(&s, 112, PenPhase::Move, [start[0] + 3. * unit, start[1]], t1 + 20_000_000, 0.7, SampleFlags::PRIMARY));
        s.frame(t1 + 20_000_000, t1 + 20_000_000).unwrap();
        s.frame(t1 + 200_000_000, t1 + 200_000_000).unwrap();
        assert!(s.engine.has_active_stroke() && s.held_perspective_constraint().is_some());
        s.pen(pen_event_at(&s, 113, PenPhase::Move, [start[0], start[1] - 36. * unit], t1 + 210_000_000, 0.7, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 114, PenPhase::Up, [start[0], start[1] - 60. * unit], t1 + 220_000_000, 0.7, SampleFlags::PRIMARY));
        settle_frames(&mut s, t1 + 230_000_000);
        assert_eq!(s.engine.undo_len(), undo1 + 1);
        assert!(s.engine.backend().reset_submits >= 1, "picking a different direction after 12px pause replaces ink");
        assert!(canvas_dabs(&s).iter().all(|d| (d.center.x - start[0]).abs() < 1.0));

        let t2 = t1 + 600_000_000;
        s.engine.backend_mut().canvas_batches.clear();
        let undo2 = s.engine.undo_len();
        s.pen(pen_event_at(&s, 20, PenPhase::Down, start, t2, 0.7, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 21, PenPhase::Move, [start[0], start[1] - 12. * unit], t2 + 10_000_000, 0.7, SampleFlags::PRIMARY));
        s.frame(t2 + 10_000_000, t2 + 10_000_000).unwrap();
        s.pen(pen_event_at(&s, 22, PenPhase::Move, [start[0], start[1] - 2. * unit], t2 + 20_000_000, 0.7, SampleFlags::PRIMARY));
        s.frame(t2 + 20_000_000, t2 + 20_000_000).unwrap();
        s.frame(t2 + 200_000_000, t2 + 200_000_000).unwrap();
        assert!(s.held_perspective_constraint().is_some());
        s.pen(pen_event_at(&s, 23, PenPhase::Up, [start[0], start[1] - 2. * unit], t2 + 210_000_000, 0.7, SampleFlags::PRIMARY));
        settle_frames(&mut s, t2 + 220_000_000);
        assert_eq!(s.engine.undo_len(), undo2 + 1, "lifting during pause keeps the visible ink");
        assert!(!canvas_dabs(&s).is_empty());
    }

    #[test]
    fn perspective_bounded_queue_past_event_limit_holds_direction_without_losing_ink() {
        let mut s = page_session();
        put_perspective(&mut s, PerspectivePreset::TwoPoint);
        s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
        settle_frames(&mut s, 10_000_000);
        let unit = s.ruler_unit();
        let start = [400., 700.];
        let mut t = 1_000_000_000u64;
        let undo_before = s.engine.undo_len();
        s.engine.backend_mut().canvas_batches.clear();
        s.engine.backend_mut().reset_submits = 0;

        s.pen(pen_event_at(&s, 1, PenPhase::Down, start, t, 0.7, SampleFlags::PRIMARY));
        for i in 1..=(RECHOOSE_MAX_EVENTS as u64 + 60) {
            t += 4_000_000;
            let y = start[1] - (10. + (i % 5) as f32) * unit;
            s.pen(pen_event_at(&s, i + 1, PenPhase::Move, [start[0], y], t, 0.7, SampleFlags::PRIMARY));
            if i % 40 == 0 {
                s.frame(t, t).unwrap();
            }
        }
        t += 4_000_000;
        let far_end = [start[0] + 60. * unit, start[1] - 120. * unit];
        s.pen(pen_event_at(&s, RECHOOSE_MAX_EVENTS as u64 + 100, PenPhase::Move, far_end, t, 0.7, SampleFlags::PRIMARY));
        t += 4_000_000;
        s.pen(pen_event_at(&s, RECHOOSE_MAX_EVENTS as u64 + 101, PenPhase::Up, far_end, t, 0.7, SampleFlags::PRIMARY));
        settle_frames(&mut s, t + 16_000_000);
        assert_eq!(s.engine.undo_len(), undo_before + 1);
        assert_eq!(s.engine.backend().reset_submits, 0, "past recorded event bound, direction holds");
        let dabs = canvas_dabs(&s);
        assert!(dabs.iter().all(|d| (d.center.x - start[0]).abs() < 1.0));
        assert!(dabs.iter().any(|d| d.center.y < start[1] - 100. * unit), "stroke past event bound loses no ink");
    }

    #[test]
    fn radial_center_and_beside_start_take_angle_from_first_movement_and_pause_rechooses() {
        let mut s = page_session();
        let center = [500., 500.];
        let radial = Ruler::new(
            layer_core::authored::PortableId::random(),
            RulerGeometry::Radial { center: Point { x: center[0], y: center[1] } },
        );
        s.layer_edit(s.engine.document().ruler_edit(vec![radial]).unwrap()).unwrap();
        s.sync_ruler_snapping();
        s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
        settle_frames(&mut s, 10_000_000);
        let unit = s.ruler_unit();
        let t0 = 1_000_000_000u64;

        for (i, start) in [center, [center[0] + 4. * unit, center[1]]].into_iter().enumerate() {
            let base = t0 + (i as u64) * 1_000_000_000;
            let seq = (i as u64) * 100 + 1;
            s.engine.backend_mut().canvas_batches.clear();
            let undo_before = s.engine.undo_len();
            s.pen(pen_event_at(&s, seq, PenPhase::Down, start, base, 0.7, SampleFlags::PRIMARY));
            s.pen(pen_event_at(&s, seq + 1, PenPhase::Move, [start[0], start[1] - 4. * unit], base + 10_000_000, 0.7, SampleFlags::PRIMARY));
            s.frame(base + 10_000_000, base + 10_000_000).unwrap();
            assert!(s.engine.active_ruler_constraint().unwrap().direction.is_none(), "case {i}: within 6px waits before fixing radial angle");
            s.pen(pen_event_at(&s, seq + 2, PenPhase::Move, [start[0], start[1] - 40. * unit], base + 20_000_000, 0.7, SampleFlags::PRIMARY));
            s.frame(base + 20_000_000, base + 20_000_000).unwrap();
            let picked = s.engine.active_ruler_constraint().unwrap().direction.unwrap();
            assert!(picked.x.abs() < 0.01 && (picked.y + 1.).abs() < 0.01, "case {i}: first upward movement fixes vertical ray: {picked:?}");

            s.pen(pen_event_at(&s, seq + 3, PenPhase::Move, start, base + 30_000_000, 0.7, SampleFlags::PRIMARY));
            s.frame(base + 30_000_000, base + 30_000_000).unwrap();
            s.frame(base + 220_000_000, base + 220_000_000).unwrap();
            assert!(s.engine.has_active_stroke() && s.held_perspective_constraint().is_some(), "case {i}: pause at radial start keeps ink visible and enters re-aim");

            s.pen(pen_event_at(&s, seq + 4, PenPhase::Move, [start[0] + 45. * unit, start[1]], base + 230_000_000, 0.7, SampleFlags::PRIMARY));
            s.pen(pen_event_at(&s, seq + 5, PenPhase::Up, [start[0] + 90. * unit, start[1]], base + 240_000_000, 0.7, SampleFlags::PRIMARY));
            settle_frames(&mut s, base + 250_000_000);
            assert_eq!(s.engine.undo_len(), undo_before + 1, "case {i}: one undo step after radial pause rechoose");
            let dabs = canvas_dabs(&s);
            assert!(!dabs.is_empty());
            assert!(dabs.iter().all(|d| (d.center.y - center[1]).abs() < 1.0), "case {i}: redirected radial ray passes through center horizontally");
            assert!(dabs.iter().any(|d| d.center.x > center[0] + 60. * unit));
        }

        let t_out = t0 + 3_000_000_000;
        let outside = [center[0] + 15. * unit, center[1]];
        s.pen(pen_event_at(&s, 300, PenPhase::Down, outside, t_out, 0.7, SampleFlags::PRIMARY));
        s.frame(t_out, t_out).unwrap();
        let locked = s.engine.active_ruler_constraint().unwrap().direction.unwrap();
        assert!((locked.x - 1.).abs() < 0.01 && locked.y.abs() < 0.01, "starting outside 6px locks radial ray immediately");
        s.pen(pen_event_at(&s, 301, PenPhase::Up, outside, t_out + 10_000_000, 0.7, SampleFlags::PRIMARY));
        settle_frames(&mut s, t_out + 20_000_000);

        s.select_brush(DefaultBrushPreset::Pencil as u32).unwrap();
        settle_frames(&mut s, t_out + 100_000_000);
        for (i, start) in [center, [center[0] + 4. * unit, center[1]]].into_iter().enumerate() {
            let base = t_out + 500_000_000 + (i as u64) * 1_500_000_000;
            let seq = 400 + (i as u64) * 100;
            s.engine.backend_mut().canvas_batches.clear();
            s.engine.backend_mut().reset_submits = 0;
            let undo_before = s.engine.undo_len();
            s.pen(pen_event_at(&s, seq, PenPhase::Down, start, base, 0.7, SampleFlags::PRIMARY));
            for step in 1u64..=10 {
                let wobble = if step % 2 == 0 { 1. } else { -1. } * unit;
                let y = start[1] - (step as f32 * 8.) * unit;
                s.pen(pen_event_at(&s, seq + step, PenPhase::Move, [start[0] + wobble, y], base + step * 8_000_000, 0.7, SampleFlags::PRIMARY));
            }
            s.frame(base + 90_000_000, base + 90_000_000).unwrap();
            s.pen(pen_event_at(&s, seq + 11, PenPhase::Move, start, base + 100_000_000, 0.7, SampleFlags::PRIMARY));
            s.frame(base + 100_000_000, base + 100_000_000).unwrap();
            s.frame(base + 650_000_000, base + 650_000_000).unwrap();
            assert!(s.engine.has_active_stroke() && s.held_perspective_constraint().is_some(), "case {i}: radial pause holds ink");

            s.pen(pen_event_at(&s, seq + 12, PenPhase::Move, [start[0] + 1. * unit, start[1] - 21. * unit], base + 660_000_000, 0.7, SampleFlags::PRIMARY));
            s.pen(pen_event_at(&s, seq + 13, PenPhase::Up, [start[0] + 1. * unit, start[1] - 21. * unit], base + 670_000_000, 0.7, SampleFlags::PRIMARY));
            settle_frames(&mut s, base + 680_000_000);
            assert_eq!(s.engine.backend().reset_submits, 0, "case {i}: pulling same radial ray after pause keeps ink");
            assert_eq!(s.engine.undo_len(), undo_before + 1);
            let top_y = canvas_dabs(&s).iter().map(|d| d.center.y).fold(f32::INFINITY, f32::min);
            assert!(top_y < center[1] - 60. * unit, "case {i}: full 80px ink stays after 21px lift (top_y={top_y})");
        }
    }

    #[test]
    fn ellipse_rings_pause_same_ring_keeps_ink() {
        let mut s = page_session();
        let center = Point { x: 600., y: 500. };
        let ellipse = Ruler::new(
            layer_core::authored::PortableId::random(),
            RulerGeometry::Ellipse {
                center,
                axis_a: Point { x: 120., y: 0. },
                axis_b: Point { x: 0., y: 80. },
                rings: true,
                wall_center: None,
            },
        );
        s.layer_edit(s.engine.document().ruler_edit(vec![ellipse]).unwrap()).unwrap();
        s.sync_ruler_snapping();
        s.select_brush(DefaultBrushPreset::Pencil as u32).unwrap();
        settle_frames(&mut s, 10_000_000);
        let unit = s.ruler_unit();
        let start = Point { x: center.x + 180., y: center.y };
        let curve = ellipse.geometry.ellipse_ring_curve(start, unit).unwrap();
        let t_start = curve.follow(None, start);
        let t0 = 1_000_000_000u64;
        s.engine.backend_mut().canvas_batches.clear();
        s.engine.backend_mut().reset_submits = 0;
        let undo_before = s.engine.undo_len();

        s.pen(pen_event_at(&s, 1, PenPhase::Down, [start.x, start.y], t0, 0.7, SampleFlags::PRIMARY));
        for step in 1u64..=10 {
            let pt = curve.at(t_start + step as f64 * 0.08);
            s.pen(pen_event_at(&s, 1 + step, PenPhase::Move, [pt.x, pt.y], t0 + step * 8_000_000, 0.7, SampleFlags::PRIMARY));
        }
        s.frame(t0 + 90_000_000, t0 + 90_000_000).unwrap();
        s.pen(pen_event_at(&s, 12, PenPhase::Move, [start.x, start.y], t0 + 100_000_000, 0.7, SampleFlags::PRIMARY));
        s.frame(t0 + 100_000_000, t0 + 100_000_000).unwrap();
        s.frame(t0 + 650_000_000, t0 + 650_000_000).unwrap();
        let short_pt = curve.at(t_start + 0.16);
        s.pen(pen_event_at(&s, 13, PenPhase::Move, [short_pt.x, short_pt.y], t0 + 660_000_000, 0.7, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 14, PenPhase::Up, [short_pt.x, short_pt.y], t0 + 670_000_000, 0.7, SampleFlags::PRIMARY));
        settle_frames(&mut s, t0 + 680_000_000);

        assert_eq!(s.engine.backend().reset_submits, 0);
        assert_eq!(s.engine.undo_len(), undo_before + 1);
        let far_pt = curve.at(t_start + 0.75);
        let dabs = canvas_dabs(&s);
        assert!(dabs.iter().any(|d| d.center.distance(far_pt) < 12.), "full arc before pause stays after shorter pull and lift");
        assert!(dabs.iter().all(|d| curve.at(curve.follow(None, d.center)).distance(d.center) < 1.0));
    }

    #[test]
    fn ruler_redirects_transfer_held_spray_and_rebind_attached_ink_and_retire_old_key() {
        let mut s = page_session();
        let [w, h] = s.engine.document().composition().size;
        let p = Perspective::preset(PerspectivePreset::TwoPoint, Point { x: w as f32, y: h as f32 }, None);
        let r = Ruler::new(layer_core::authored::PortableId::random(), RulerGeometry::Perspective(p));
        s.layer_edit(s.engine.document().ruler_edit(vec![r]).unwrap()).unwrap();
        s.sync_ruler_snapping();
        let mut spray = layer_core::BrushSnapshot {
            tip: layer_core::BrushTip::AnalyticEllipse,
            diameter: 20.0,
            spacing: 0.25,
            flow: 1.0,
            opacity: 1.0,
            stamp_opacity: 1.0,
            path: layer_core::BrushPath { continuous_rate_hz: 100.0, ..Default::default() },
            mappings: std::sync::Arc::from([]),
            ..Default::default()
        };
        spray.stabilization.strength = 0.0;
        s.engine.set_brush(spray.clone()).unwrap();
        settle_frames(&mut s, 10_000_000);
        let down_ink = layer_core::StrokeInk::from_brush(&spray);
        let unit = s.ruler_unit();
        let start = [400., 700.];
        let t0 = 1_000_000_000u64;
        let hook = [start[0] + 10. * unit, start[1] - 3. * unit];
        let steer = [start[0] + 3. * unit, start[1] - 42. * unit];
        let end = [start[0], start[1] - 110. * unit];

        let ev_d = pen_event_at(&s, 10, PenPhase::Down, start, t0, 1.0, SampleFlags::PRIMARY);
        s.pen(ev_d);
        s.pen(pen_event_at(&s, 11, PenPhase::Move, hook, t0 + 10_000_000, 1.0, SampleFlags::PRIMARY));
        s.frame(t0 + 10_000_000, t0 + 10_000_000).unwrap();
        s.engine.set_held_ink((ev_d.device_id, 10), layer_core::StrokeInk { diameter: 40.0, ..down_ink });
        s.frame(t0 + 130_000_000, t0 + 130_000_000).unwrap();
        s.pen(pen_event_at(&s, 12, PenPhase::Move, steer, t0 + 140_000_000, 1.0, SampleFlags::PRIMARY));
        s.frame(t0 + 140_000_000, t0 + 140_000_000).unwrap();
        let redirected_seq = s.rulers.choosing.active.as_ref().unwrap().active_down_seq;
        assert_ne!(redirected_seq, 10);
        s.engine.set_held_ink((ev_d.device_id, 10), layer_core::StrokeInk { diameter: 60.0, ..down_ink });
        s.frame(t0 + 260_000_000, t0 + 260_000_000).unwrap();
        s.pen(pen_event_at(&s, 13, PenPhase::Move, end, t0 + 270_000_000, 1.0, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 14, PenPhase::Up, end, t0 + 280_000_000, 1.0, SampleFlags::PRIMARY));
        settle_frames(&mut s, t0 + 290_000_000);
        let dabs_open = canvas_dabs(&s);
        assert!(dabs_open.iter().any(|d| (d.radii[0] * 2.0 - 40.0).abs() < 1e-2), "open redirect keeps transferred 40 px schedule");
        assert!(dabs_open.iter().all(|d| d.radii[0] * 2.0 < 50.0), "retired old key is ignored after redirect");

        s.engine.backend_mut().canvas_batches.clear();
        let t_multi = 2_000_000_000u64;
        let hook_multi = [start[0] + 14. * unit, start[1] - 6. * unit];
        let dm = pen_event_at(&s, 30, PenPhase::Down, start, t_multi, 1.0, SampleFlags::PRIMARY);
        s.pen(dm);
        s.pen(pen_event_at(&s, 31, PenPhase::Move, hook_multi, t_multi + 10_000_000, 1.0, SampleFlags::PRIMARY));
        s.frame(t_multi + 10_000_000, t_multi + 10_000_000).unwrap();
        s.frame(t_multi + 120_000_000, t_multi + 120_000_000).unwrap();
        s.engine.set_held_ink((dm.device_id, 30), layer_core::StrokeInk { diameter: 40.0, ..down_ink });
        s.frame(t_multi + 130_000_000, t_multi + 130_000_000).unwrap();
        s.frame(t_multi + 140_000_000, t_multi + 140_000_000).unwrap();
        s.pen(pen_event_at(&s, 32, PenPhase::Move, steer, t_multi + 150_000_000, 1.0, SampleFlags::PRIMARY));
        s.frame(t_multi + 150_000_000, t_multi + 150_000_000).unwrap();
        assert_ne!(s.rulers.choosing.active.as_ref().unwrap().active_down_seq, 30);
        s.pen(pen_event_at(&s, 33, PenPhase::Up, steer, t_multi + 160_000_000, 1.0, SampleFlags::PRIMARY));
        settle_frames(&mut s, t_multi + 170_000_000);
        let dabs_multi = canvas_dabs(&s);
        let widths_40 = dabs_multi.iter().filter(|d| (d.radii[0] * 2.0 - 40.0).abs() < 1e-2).count();
        assert!(widths_40 >= 2, "multi-fill redirect drains all fills on retained Move (expected >=2 40 px prints, got {widths_40})");

        s.engine.backend_mut().canvas_batches.clear();
        let t1 = 3_000_000_000u64;
        let d2 = pen_event_at(&s, 50, PenPhase::Down, start, t1, 1.0, SampleFlags::PRIMARY);
        s.pen(d2);
        s.pen(pen_event_at(&s, 51, PenPhase::Move, [start[0] + 40. * unit, start[1] - 4. * unit], t1 + 10_000_000, 1.0, SampleFlags::PRIMARY));
        s.frame(t1 + 10_000_000, t1 + 10_000_000).unwrap();
        s.pen(pen_event_at(&s, 52, PenPhase::Move, start, t1 + 20_000_000, 1.0, SampleFlags::PRIMARY));
        s.frame(t1 + 20_000_000, t1 + 20_000_000).unwrap();
        s.frame(t1 + 580_000_000, t1 + 580_000_000).unwrap();
        assert!(s.held_perspective_constraint().is_some(), "paused at origin for reset leg");
        let mut moved_brush = spray.clone();
        moved_brush.diameter = 40.0;
        s.engine.set_brush(moved_brush).unwrap();
        s.engine.set_held_ink((d2.device_id, 50), layer_core::StrokeInk { diameter: 40.0, ..down_ink });
        s.pen(pen_event_at(&s, 53, PenPhase::Move, [start[0], start[1] - 30. * unit], t1 + 590_000_000, 1.0, SampleFlags::PRIMARY));
        s.frame(t1 + 590_000_000, t1 + 590_000_000).unwrap();
        s.frame(t1 + 710_000_000, t1 + 710_000_000).unwrap();
        s.pen(pen_event_at(&s, 54, PenPhase::Up, [start[0], start[1] - 30. * unit], t1 + 720_000_000, 1.0, SampleFlags::PRIMARY));
        settle_frames(&mut s, t1 + 730_000_000);
        let dabs_reset = canvas_dabs(&s);
        assert!(dabs_reset.iter().any(|d| (d.radii[0] * 2.0 - 20.0).abs() < 1e-2), "reset leg keeps frozen Down size");
        assert!(dabs_reset.iter().any(|d| (d.radii[0] * 2.0 - 40.0).abs() < 1e-2), "reset leg rebinds held ink after retained Move");

        s.engine.backend_mut().canvas_batches.clear();
        s.engine.set_brush(spray.clone()).unwrap();
        settle_frames(&mut s, 4_000_000_000);
        let t2 = 5_000_000_000u64;
        let d3 = pen_event_at(&s, 80, PenPhase::Down, start, t2, 1.0, SampleFlags::PRIMARY);
        s.pen(d3);
        s.pen(pen_event_at(&s, 81, PenPhase::Move, [start[0] + 40. * unit, start[1] - 4. * unit], t2 + 10_000_000, 1.0, SampleFlags::PRIMARY));
        s.frame(t2 + 10_000_000, t2 + 10_000_000).unwrap();
        s.pen(pen_event_at(&s, 82, PenPhase::Move, start, t2 + 20_000_000, 1.0, SampleFlags::PRIMARY));
        s.frame(t2 + 20_000_000, t2 + 20_000_000).unwrap();
        s.frame(t2 + 580_000_000, t2 + 580_000_000).unwrap();
        assert!(s.held_perspective_constraint().is_some());
        s.pen(pen_event_at(&s, 83, PenPhase::Move, [start[0] + 30. * unit, start[1] - 3. * unit], t2 + 590_000_000, 1.0, SampleFlags::PRIMARY));
        s.frame(t2 + 590_000_000, t2 + 590_000_000).unwrap();
        assert_eq!(s.rulers.choosing.active.as_ref().unwrap().active_down_seq, 80, "same-ray resume keeps key");
        s.engine.set_held_ink((d3.device_id, 80), layer_core::StrokeInk { diameter: 40.0, ..down_ink });
        s.frame(t2 + 710_000_000, t2 + 710_000_000).unwrap();
        s.pen(pen_event_at(&s, 84, PenPhase::Up, [start[0] + 30. * unit, start[1] - 3. * unit], t2 + 720_000_000, 1.0, SampleFlags::PRIMARY));
        settle_frames(&mut s, t2 + 730_000_000);
        assert!(canvas_dabs(&s).iter().any(|d| (d.radii[0] * 2.0 - 40.0).abs() < 1e-2), "kept key still accepts held ink after same-ray resume");

        let mut gs = page_session();
        put_perspective(&mut gs, PerspectivePreset::TwoPoint);
        gs.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Ruler { kind: RulerKind::Perspective } } }).unwrap();
        gs.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGrid { face: Some(layer_core::PerspectiveFace::Floor) } }).unwrap();
        gs.set_ruler_control("ruler_grid_size", 64., true).unwrap();
        gs.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGridSnap }).unwrap();
        invoke(&mut gs, CommandId::Brush);
        gs.engine.set_brush(spray).unwrap();
        settle_frames(&mut gs, 10_000_000);
        gs.engine.backend_mut().canvas_batches.clear();
        let t3 = 7_000_000_000u64;
        let dg = pen_event_at(&gs, 90, PenPhase::Down, [400., 700.], t3, 1.0, SampleFlags::PRIMARY);
        gs.pen(dg);
        gs.frame(t3 + 300_000_000, t3 + 300_000_000).unwrap();
        assert!(canvas_dabs(&gs).is_empty(), "no spray clock while GridTap Down waits outside the engine");
        gs.pen(pen_event_at(&gs, 91, PenPhase::Up, [400., 700.], t3 + 310_000_000, 1.0, SampleFlags::PRIMARY));
        settle_frames(&mut gs, t3 + 320_000_000);
    }

    fn final_leg_recording(s: &UiSession<Recorder>) -> (f32, Vec<(u32, f32)>) {
        let recs = layer_engine::recording::read(s.engine.recording.lock().unwrap().bytes().unwrap().as_slice()).unwrap();
        let mut contacts = Vec::new();
        for r in &recs {
            if let layer_engine::recording::Record::Contact(json) = r {
                let c: layer_engine::recording::Contact = serde_json::from_str(json).unwrap();
                contacts.push(c.brush.diameter);
            }
        }
        let last_id = contacts.len() as u64;
        assert!(last_id >= 1);
        let inks = recs.iter().filter_map(|r| match *r {
            layer_engine::recording::Record::Ink { contact, ordinal, ink } if contact == last_id => Some((ordinal, ink.diameter)),
            _ => None,
        }).collect();
        (contacts[last_id as usize - 1], inks)
    }

    #[test]
    fn perspective_rechoose_keeps_captured_start_through_redirect_grid_tap_and_full_fifo() {
        let make_grid = || {
            let mut gs = page_session();
            put_perspective(&mut gs, PerspectivePreset::TwoPoint);
            gs.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Ruler { kind: RulerKind::Perspective } } }).unwrap();
            gs.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGrid { face: Some(layer_core::PerspectiveFace::Floor) } }).unwrap();
            gs.set_ruler_control("ruler_grid_size", 64., true).unwrap();
            gs.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGridSnap }).unwrap();
            invoke(&mut gs, CommandId::Brush);
            gs.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
            gs.dispatch(UiAction::SetBrushSize { value: 18. }).unwrap();
            settle_frames(&mut gs, 10_000_000);
            gs.engine.backend_mut().canvas_batches.clear();
            gs
        };

        let mut tap = make_grid();
        let gguide = tap.selected_ruler().unwrap().geometry.perspective().unwrap();
        let gmap = gguide.grid_map(tap.page_size().x).unwrap();
        let gsize = gguide.grid.unwrap().size;
        let gpress = gmap.map(Point { x: gsize * 0.35, y: gsize * 0.35 }).unwrap();
        let t0 = 1_000_000_000u64;
        let cid = UiSession::<Recorder>::setting_contact_id(1).unwrap();
        tap.engine.recording.lock().unwrap().start("test").unwrap();
        tap.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(42.), gesture_id: 1 }).unwrap();
        tap.pen(pen_event_at(&tap, 1, PenPhase::Down, [gpress.x, gpress.y], t0, 1.0, SampleFlags::PRIMARY));
        assert!(tap.rulers.choosing.active.is_some());
        tap.dispatch(ControlInput::cancel(cid)).unwrap();
        assert_eq!(tap.state.brush.diameter, 18.);
        tap.pen(pen_event_at(&tap, 2, PenPhase::Up, [gpress.x, gpress.y], t0 + 10_000_000, 1.0, SampleFlags::PRIMARY));
        settle_frames(&mut tap, t0 + 20_000_000);
        tap.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        assert_eq!(final_leg_recording(&tap), (42.0, vec![(1, 18.0)]), "grid tap keeps Down 42 and delivers 18 on Up");

        let mut redir = make_grid();
        let gguide = redir.selected_ruler().unwrap().geometry.perspective().unwrap();
        let gd0 = layer_core::Perspective::target_direction(gguide.targets()[0], gpress).unwrap();
        let gd1 = layer_core::Perspective::target_direction(gguide.targets()[1], gpress).unwrap();
        let gu = redir.ruler_unit();
        let cid2 = UiSession::<Recorder>::setting_contact_id(2).unwrap();
        redir.engine.recording.lock().unwrap().start("test").unwrap();
        redir.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(42.), gesture_id: 2 }).unwrap();
        redir.pen(pen_event_at(&redir, 1, PenPhase::Down, [gpress.x, gpress.y], t0, 1.0, SampleFlags::PRIMARY));
        redir.dispatch(ControlInput::cancel(cid2)).unwrap();
        assert_eq!(redir.state.brush.diameter, 18.);
        redir.pen(pen_event_at(&redir, 2, PenPhase::Move, [gpress.x + gd0.x * 10. * gu, gpress.y + gd0.y * 10. * gu], t0 + 10_000_000, 1.0, SampleFlags::PRIMARY));
        redir.frame(t0 + 10_000_000, t0 + 10_000_000).unwrap();
        redir.pen(pen_event_at(&redir, 3, PenPhase::Move, [gpress.x + gd1.x * 45. * gu, gpress.y + gd1.y * 45. * gu], t0 + 20_000_000, 1.0, SampleFlags::PRIMARY));
        redir.pen(pen_event_at(&redir, 4, PenPhase::Up, [gpress.x + gd1.x * 90. * gu, gpress.y + gd1.y * 90. * gu], t0 + 30_000_000, 1.0, SampleFlags::PRIMARY));
        settle_frames(&mut redir, t0 + 40_000_000);
        redir.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        assert!(redir.engine.backend().reset_submits >= 1, "redirect must have run");
        assert_eq!(final_leg_recording(&redir), (42.0, vec![(1, 18.0)]), "redirected grid stroke keeps Down 42 and delivers 18 on first Move");

        let mut swallowed = make_grid();
        swallowed.engine.recording.lock().unwrap().start("test").unwrap();
        swallowed.pen(pen_event_at(&swallowed, 1, PenPhase::Down, [gpress.x, gpress.y], t0, 1.0, SampleFlags::PRIMARY));
        swallowed.dispatch(UiAction::SetBrushSize { value: 36. }).unwrap();
        swallowed.pen(pen_event_at(&swallowed, 2, PenPhase::Move, [gpress.x + gd0.x * 1. * gu, gpress.y + gd0.y * 1. * gu], t0 + 5_000_000, 1.0, SampleFlags::PRIMARY));
        swallowed.pen(pen_event_at(&swallowed, 3, PenPhase::Move, [gpress.x + gd0.x * 14. * gu, gpress.y + gd0.y * 14. * gu], t0 + 10_000_000, 1.0, SampleFlags::PRIMARY));
        swallowed.pen(pen_event_at(&swallowed, 4, PenPhase::Up, [gpress.x + gd0.x * 40. * gu, gpress.y + gd0.y * 40. * gu], t0 + 20_000_000, 1.0, SampleFlags::PRIMARY));
        settle_frames(&mut swallowed, t0 + 30_000_000);
        swallowed.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        assert_eq!(final_leg_recording(&swallowed), (18.0, vec![(1, 36.0)]), "change on swallowed grid Move reaches first delivered Move");

        let mut reset_leg = make_grid();
        reset_leg.engine.recording.lock().unwrap().start("test").unwrap();
        reset_leg.pen(pen_event_at(&reset_leg, 1, PenPhase::Down, [gpress.x, gpress.y], t0, 1.0, SampleFlags::PRIMARY));
        reset_leg.dispatch(UiAction::SetBrushSize { value: 42. }).unwrap();
        reset_leg.pen(pen_event_at(&reset_leg, 2, PenPhase::Move, [gpress.x + gd0.x * 40. * gu, gpress.y + gd0.y * 40. * gu], t0 + 10_000_000, 1.0, SampleFlags::PRIMARY));
        reset_leg.frame(t0 + 10_000_000, t0 + 10_000_000).unwrap();
        reset_leg.pen(pen_event_at(&reset_leg, 3, PenPhase::Move, [gpress.x, gpress.y], t0 + 20_000_000, 1.0, SampleFlags::PRIMARY));
        reset_leg.frame(t0 + 20_000_000, t0 + 20_000_000).unwrap();
        reset_leg.frame(t0 + 620_000_000, t0 + 620_000_000).unwrap();
        assert!(reset_leg.held_perspective_constraint().is_some());
        reset_leg.pen(pen_event_at(&reset_leg, 4, PenPhase::Move, [gpress.x + gd1.x * 40. * gu, gpress.y + gd1.y * 40. * gu], t0 + 630_000_000, 1.0, SampleFlags::PRIMARY));
        reset_leg.pen(pen_event_at(&reset_leg, 5, PenPhase::Up, [gpress.x + gd1.x * 60. * gu, gpress.y + gd1.y * 60. * gu], t0 + 640_000_000, 1.0, SampleFlags::PRIMARY));
        settle_frames(&mut reset_leg, t0 + 650_000_000);
        reset_leg.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        assert!(reset_leg.engine.backend().reset_submits >= 1, "reset leg redirected");
        assert_eq!(final_leg_recording(&reset_leg), (18.0, vec![(1, 42.0)]), "reset leg retaining one Move still delivers 42");

        let mut full = make_grid();
        full.pen(pen_event_at(&full, 1, PenPhase::Down, [gpress.x, gpress.y], t0, 1.0, SampleFlags::PRIMARY));
        full.pen(pen_event_at(&full, 2, PenPhase::Move, [gpress.x + gd0.x * 10. * gu, gpress.y + gd0.y * 10. * gu], t0 + 10_000_000, 1.0, SampleFlags::PRIMARY));
        full.frame(t0 + 10_000_000, t0 + 10_000_000).unwrap();
        let active_seq_before = full.rulers.choosing.active.as_ref().unwrap().active_down_seq;
        let filler = pen_event_at(&full, 50, PenPhase::Hover, [gpress.x, gpress.y], t0 + 11_000_000, 0., SampleFlags::PRIMARY);
        while full.pen.free_slots() > 1 { full.pen.push(filler).unwrap(); }
        let redirect_ev = pen_event_at(&full, 3, PenPhase::Move, [gpress.x + gd1.x * 45. * gu, gpress.y + gd1.y * 45. * gu], t0 + 20_000_000, 1.0, SampleFlags::PRIMARY);
        assert!(full.rechoose_pen(RechooseTarget::Paint, redirect_ev, None, None).is_err());
        assert_eq!(full.rulers.choosing.active.as_ref().unwrap().active_down_seq, active_seq_before, "full FIFO must not expose undelivered replacement");
    }

    #[test]
    fn perspective_redirect_keeps_eraser_mode_and_freezes_configured_start_when_none() {
        let make_grid = || {
            let mut gs = page_session();
            put_perspective(&mut gs, PerspectivePreset::TwoPoint);
            gs.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Ruler { kind: RulerKind::Perspective } } }).unwrap();
            gs.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGrid { face: Some(layer_core::PerspectiveFace::Floor) } }).unwrap();
            gs.set_ruler_control("ruler_grid_size", 64., true).unwrap();
            gs.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGridSnap }).unwrap();
            invoke(&mut gs, CommandId::Brush);
            gs.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
            gs.dispatch(UiAction::SetBrushSize { value: 18. }).unwrap();
            settle_frames(&mut gs, 10_000_000);
            gs.engine.backend_mut().canvas_batches.clear();
            gs
        };
        let t0 = 1_000_000_000u64;
        for via_contact in [false, true] {
            let mut tap = make_grid();
            let gguide = tap.selected_ruler().unwrap().geometry.perspective().unwrap();
            let gmap = gguide.grid_map(tap.page_size().x).unwrap();
            let gsize = gguide.grid.unwrap().size;
            let gpress = gmap.map(Point { x: gsize * 0.35, y: gsize * 0.35 }).unwrap();
            tap.engine.recording.lock().unwrap().start("test").unwrap();
            tap.pen(pen_event_at(&tap, 1, PenPhase::Down, [gpress.x, gpress.y], t0, 1.0, SampleFlags::PRIMARY));
            if via_contact {
                tap.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(42.), gesture_id: 1 }).unwrap();
            } else {
                tap.dispatch(UiAction::SetBrushSize { value: 42. }).unwrap();
            }
            tap.pen(pen_event_at(&tap, 2, PenPhase::Up, [gpress.x, gpress.y], t0 + 10_000_000, 1.0, SampleFlags::PRIMARY));
            settle_frames(&mut tap, t0 + 20_000_000);
            tap.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
            assert_eq!(final_leg_recording(&tap), (18.0, vec![(1, 42.0)]), "stationary tap Down 18 and Up 42 (via_contact={via_contact})");

            let mut redir = make_grid();
            let gguide = redir.selected_ruler().unwrap().geometry.perspective().unwrap();
            let gd0 = layer_core::Perspective::target_direction(gguide.targets()[0], gpress).unwrap();
            let gd1 = layer_core::Perspective::target_direction(gguide.targets()[1], gpress).unwrap();
            let gu = redir.ruler_unit();
            redir.engine.recording.lock().unwrap().start("test").unwrap();
            redir.pen(pen_event_at(&redir, 1, PenPhase::Down, [gpress.x, gpress.y], t0, 1.0, SampleFlags::PRIMARY));
            redir.pen(pen_event_at(&redir, 2, PenPhase::Move, [gpress.x + gd0.x * 10. * gu, gpress.y + gd0.y * 10. * gu], t0 + 10_000_000, 1.0, SampleFlags::PRIMARY));
            redir.frame(t0 + 10_000_000, t0 + 10_000_000).unwrap();
            if via_contact {
                redir.dispatch(UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(42.), gesture_id: 2 }).unwrap();
            } else {
                redir.dispatch(UiAction::SetBrushSize { value: 42. }).unwrap();
            }
            redir.pen(pen_event_at(&redir, 3, PenPhase::Move, [gpress.x + gd1.x * 45. * gu, gpress.y + gd1.y * 45. * gu], t0 + 20_000_000, 1.0, SampleFlags::PRIMARY));
            redir.pen(pen_event_at(&redir, 4, PenPhase::Up, [gpress.x + gd1.x * 90. * gu, gpress.y + gd1.y * 90. * gu], t0 + 30_000_000, 1.0, SampleFlags::PRIMARY));
            settle_frames(&mut redir, t0 + 40_000_000);
            redir.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
            assert!(redir.engine.backend().reset_submits >= 1);
            assert_eq!(final_leg_recording(&redir), (18.0, vec![(2, 42.0)]), "redirect Down 18, Move1 18, Move2 42, Up 42 (via_contact={via_contact})");
        }

        let make_ve = || {
            let mut ve = page_session();
            let [w, h] = ve.engine.document().composition().size;
            let p = Perspective::preset(PerspectivePreset::TwoPoint, Point { x: w as f32, y: h as f32 }, None);
            let r = Ruler::new(layer_core::authored::PortableId::random(), RulerGeometry::Perspective(p));
            ve.layer_edit(ve.engine.document().ruler_edit(vec![r]).unwrap()).unwrap();
            ve.sync_ruler_snapping();
            layer(&mut ve, LayerAction::NewVector);
            let target = ve.engine.document().working.occurrence.unwrap();
            put_vector_paths(&mut ve, target, vec![
                straight_path(1, &[[414., 660.], [414., 740.]]),
                straight_path(2, &[[360., 620.], [440., 620.]]),
            ]);
            invoke(&mut ve, CommandId::Eraser);
            invoke(&mut ve, CommandId::EraseWholePaths);
            ve.dispatch(UiAction::SetBrushSize { value: 12. }).unwrap();
            (ve, target)
        };
        let start = [400., 700.];
        for (change_mode, blocked) in [(true, false), (false, false), (true, true)] {
            let (mut ve, target) = make_ve();
            let unit = ve.ruler_unit();
            let hook = [start[0] + 10. * unit, start[1] - 3. * unit];
            let steer = [start[0] + 3. * unit, start[1] - 42. * unit];
            let end = [start[0], start[1] - 110. * unit];
            ve.renderer_mut().settling = blocked;
            ve.pen(pen_event_at(&ve, 10, PenPhase::Down, start, t0, 0.7, SampleFlags::PRIMARY));
            ve.pen(pen_event_at(&ve, 11, PenPhase::Move, hook, t0 + 10_000_000, 0.72, SampleFlags::PRIMARY));
            assert_eq!(ve.holding_input(), blocked, "blocked={blocked}: pending backing holds vector erase");
            ve.frame(t0 + 10_000_000, t0 + 10_000_000).unwrap();
            if change_mode {
                invoke(&mut ve, CommandId::EraseTouchedPart);
            } else {
                ve.dispatch(UiAction::SetBrushSize { value: 60. }).unwrap();
            }
            ve.renderer_mut().settling = false;
            ve.frame(t0 + 15_000_000, t0 + 15_000_000).unwrap();
            ve.pen(pen_event_at(&ve, 12, PenPhase::Move, steer, t0 + 20_000_000, 0.78, SampleFlags::PRIMARY));
            ve.frame(t0 + 20_000_000, t0 + 20_000_000).unwrap();
            ve.pen(pen_event_at(&ve, 13, PenPhase::Move, end, t0 + 30_000_000, 0.8, SampleFlags::PRIMARY));
            ve.pen(pen_event_at(&ve, 14, PenPhase::Up, end, t0 + 40_000_000, 0.8, SampleFlags::PRIMARY));
            settle_frames(&mut ve, t0 + 50_000_000);
            let remaining: Vec<_> = vector_paths_on(&ve, target).into_iter().map(|p| p.id.0).collect();
            let expected: &[u64] = if change_mode { &[1] } else { &[] };
            assert_eq!(remaining, expected, "redirected vector erase keeps Down mode and follows live Size (change_mode={change_mode}, blocked={blocked}): {remaining:?}");
            let next_mode = if change_mode { VectorEraser::TouchedPart } else { VectorEraser::WholePaths };
            assert_eq!(ve.state.settings.vector_eraser, next_mode, "the next erase uses the chosen mode (blocked={blocked})");
        }

        for later_diameter in [12.0f32, 60.0] {
            let (mut ve, target) = make_ve();
            put_vector_paths(&mut ve, target, vec![
                straight_path(1, &[[414., 660.], [414., 740.]]),
                straight_path(2, &[[360., 620.], [440., 620.]]),
                straight_path(3, &[[420., 540.], [420., 590.]]),
            ]);
            let mid = [start[0], 620.];
            let end = [start[0], 545.];
            let wider = layer_core::StrokeInk { diameter: later_diameter, flow: 1., color: [0., 0., 0., 1.], secondary: [0., 0., 0., 1.], tip: Default::default(), linked: Default::default() };
            ve.vector_erase_pen(pen_event_at(&ve, 20, PenPhase::Down, start, t0, 0.7, SampleFlags::PRIMARY), None, VectorEraser::WholePaths, None).unwrap();
            ve.vector_erase_pen(pen_event_at(&ve, 21, PenPhase::Move, mid, t0 + 10_000_000, 0.75, SampleFlags::PRIMARY), None, VectorEraser::WholePaths, None).unwrap();
            ve.sync_vector_erase().unwrap();
            ve.vector_erase_pen(pen_event_at(&ve, 22, PenPhase::Up, end, t0 + 30_000_000, 0.8, SampleFlags::PRIMARY), None, VectorEraser::WholePaths, Some(wider)).unwrap();
            let remaining: Vec<_> = vector_paths_on(&ve, target).into_iter().map(|p| p.id.0).collect();
            let expected: &[u64] = if later_diameter > 40. { &[1] } else { &[1, 3] };
            assert_eq!(remaining, expected, "later_diameter={later_diameter}: wider sweep removes later-leg witness whole without cutting path 1: {remaining:?}");
        }
    }

    #[test]
    fn grid_tap_press_finishes_live_brush_amendment_and_waits_for_settlement() {
        let mut s = page_session();
        put_perspective(&mut s, PerspectivePreset::TwoPoint);
        s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Ruler { kind: RulerKind::Perspective } } }).unwrap();
        s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGrid { face: Some(layer_core::PerspectiveFace::Floor) } }).unwrap();
        s.set_ruler_control("ruler_grid_size", 64., true).unwrap();
        s.dispatch(UiAction::Ruler { action: RulerAction::PerspectiveGridSnap }).unwrap();
        invoke(&mut s, CommandId::Brush);
        s.select_brush(DefaultBrushPreset::Paintbrush as u32).unwrap();
        let pb = s.state.brush.preset;
        s.dispatch(UiAction::SetBrushSize { value: 24.0 }).unwrap();
        invoke(&mut s, CommandId::EditLastStroke);
        let t0 = 1_000_000_000u64;
        s.pen(pen_event_at(&s, 1, PenPhase::Down, [300., 300.], t0, 1.0, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 2, PenPhase::Move, [380., 300.], t0 + 10_000_000, 1.0, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 3, PenPhase::Up, [380., 300.], t0 + 20_000_000, 1.0, SampleFlags::PRIMARY));
        settle_frames(&mut s, t0 + 30_000_000);
        assert_eq!(s.engine.live_edit_preset_id(), Some(pb));

        let gguide = s.selected_ruler().unwrap().geometry.perspective().unwrap();
        let gmap = gguide.grid_map(s.page_size().x).unwrap();
        let gsize = gguide.grid.unwrap().size;
        let gpress = gmap.map(Point { x: gsize * 0.35, y: gsize * 0.35 }).unwrap();

        let size_ref = s.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().edit;
        let cid1 = UiSession::<Recorder>::test_contact_id(501);
        let down_a = UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(24.0), gesture_id: 0 };
        let move_a = UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Move, value: Some(42.0), gesture_id: 0 };
        assert!(s.dispatch(ControlInput::down(size_ref, cid1, s.state.phone.turn_generation, down_a)).unwrap().control_admitted);
        assert!(matches!(s.controls.setting(cid1).unwrap().kind, control_offers::SettingEditKind::LiveBrush { .. }));
        assert!(s.dispatch(ControlInput::moved(cid1, move_a)).unwrap().control_admitted);
        s.frame(t0 + 60_000_000, t0 + 60_000_000).unwrap();
        let settles_before = s.engine.backend().live_settle_submits;

        s.pen(pen_event_at(&s, 10, PenPhase::Down, [gpress.x, gpress.y], t0 + 80_000_000, 1.0, SampleFlags::PRIMARY));
        assert!(s.controls.active_settings.is_empty(), "grid tap Down must finish held LiveBrush amendment");
        let mut now = t0 + 96_000_000;
        for _ in 0..40 {
            s.frame(now, now).unwrap();
            now += 16_000_000;
            if let Some(job) = s.engine.take_live_edit_dab_job() {
                let id = job.id;
                let out = job.run();
                s.engine.complete_live_edit_dab_job(id, out);
            }
            if !s.engine.live_edit_settle_pending() && s.rulers.choosing.active.is_some() { break; }
        }
        assert!(s.engine.backend().live_settle_submits > settles_before, "previous amendment settled");
        assert!(s.rulers.choosing.active.is_some(), "grid tap accepted after settlement");
        assert_eq!(s.working_write(None, pb, false, None), crate::session::deferred_edits::WorkingWrite::Feeds, "grid tap owns controls");

        let size_ref2 = s.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().edit;
        let cid2 = UiSession::<Recorder>::test_contact_id(502);
        let down_b = UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Down, value: Some(42.0), gesture_id: 0 };
        let up_b = UiAction::ToolSettingContact { id: "size".into(), phase: ContactPhase::Up, value: Some(56.0), gesture_id: 0 };
        assert!(s.dispatch(ControlInput::down(size_ref2, cid2, s.state.phone.turn_generation, down_b)).unwrap().control_admitted);
        assert!(matches!(s.controls.setting(cid2).unwrap().kind, control_offers::SettingEditKind::Brush(ref b) if b.participated));
        assert!(s.dispatch(ControlInput::up(cid2, up_b)).unwrap().control_admitted);
        s.pen(pen_event_at(&s, 11, PenPhase::Up, [gpress.x, gpress.y], now, 1.0, SampleFlags::PRIMARY));
        settle_frames(&mut s, now + 16_000_000);
        assert_eq!(s.engine.live_edit_preset_id(), Some(pb));
        assert!((s.tools.brush(pb).unwrap().diameter - 56.0).abs() < 1e-3);
    }

    #[test]
    fn dry_stroke_slider_cancel_before_up_through_perspective_redirect() {
        let mut s = page_session();
        put_perspective(&mut s, PerspectivePreset::TwoPoint);
        invoke(&mut s, CommandId::Brush);
        s.select_brush(DefaultBrushPreset::GPen as u32).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: 8.0 }).unwrap();
        settle_frames(&mut s, 10_000_000);
        let unit = s.ruler_unit();
        let start = [400., 700.];
        let hook = [start[0] + 10. * unit, start[1] - 3. * unit];
        let steer = [start[0] + 3. * unit, start[1] - 42. * unit];
        let end = [start[0], start[1] - 110. * unit];
        let t0 = 1_000_000_000u64;
        let size_act = |phase, value| UiAction::ToolSettingContact { id: "size".into(), phase, value, gesture_id: 0 };

        s.engine.recording.lock().unwrap().start("test").unwrap();
        s.pen(pen_event_at(&s, 1, PenPhase::Down, start, t0, 1.0, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 2, PenPhase::Move, hook, t0 + 10_000_000, 1.0, SampleFlags::PRIMARY));
        s.frame(t0 + 10_000_000, t0 + 10_000_000).unwrap();
        let size_ref = s.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().edit;
        let cid = UiSession::<Recorder>::test_contact_id(701);
        assert!(s.dispatch(ControlInput::down(size_ref, cid, s.state.phone.turn_generation, size_act(ContactPhase::Down, Some(8.0)))).unwrap().control_admitted);
        assert!(s.dispatch(ControlInput::moved(cid, size_act(ContactPhase::Move, Some(24.0)))).unwrap().control_admitted);
        s.pen(pen_event_at(&s, 3, PenPhase::Move, steer, t0 + 20_000_000, 1.0, SampleFlags::PRIMARY));
        s.frame(t0 + 20_000_000, t0 + 20_000_000).unwrap();
        assert!(s.engine.backend().reset_submits >= 1, "redirect ran");
        assert!(s.dispatch(ControlInput::cancel(cid)).unwrap().control_admitted);
        s.pen(pen_event_at(&s, 4, PenPhase::Move, end, t0 + 30_000_000, 1.0, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 5, PenPhase::Up, end, t0 + 40_000_000, 1.0, SampleFlags::PRIMARY));
        settle_frames(&mut s, t0 + 50_000_000);
        s.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        assert_eq!(final_leg_recording(&s), (8.0, vec![(2, 24.0), (3, 8.0)]));
    }

    #[test]
    fn timed_spray_live_controls_match_replay_across_child_queue_fifo_rename_and_redirect() {
        use crate::{BrushLibraryAction, LibraryKey, ManagedWorkspace};
        let size_act = |phase, value| UiAction::ToolSettingContact { id: "size".into(), phase, value, gesture_id: 0 };
        let configure_spray = |s: &mut UiSession<Recorder>, child_only: bool| {
            s.select_brush(DefaultBrushPreset::Airbrush as u32).unwrap();
            let p = s.state.brush.preset;
            s.dispatch(UiAction::SetBrushSize { value: 20.0 }).unwrap();
            s.try_mutate_session(|m| {
                m.tools.set_override(p, "stabilization", 0.0, m.localization)?;
                m.tools.set_override(p, "size@pressure", 0.0, m.localization)?;
                if child_only {
                    m.tools.set_override(p, "timed_emission", 0.0, m.localization)?;
                    m.tools.set_override(p, "second_mode", f32::from(layer_core::SecondBrushJoin::Normal as u8), m.localization)?;
                    m.tools.set_override(p, "second_size", 1.0, m.localization)?;
                    m.tools.set_override(p, "second_size@pressure", 0.0, m.localization)?;
                    m.tools.set_override(p, "second_timed_emission", 100.0, m.localization)
                } else {
                    m.tools.set_override(p, "timed_emission", 100.0, m.localization)
                }
            }).unwrap();
            s.reconfigure_active_brush().unwrap();
            settle_frames(s, 10_000_000);
            s.engine.backend_mut().canvas_batches.clear();
        };

        for child_only in [false, true] {
            let mut s = page_session();
            configure_spray(&mut s, child_only);
            let brush_at_down = s.engine.configured_brush().clone();
            let t0 = 1_000_000_000u64;
            s.engine.recording.lock().unwrap().start("test").unwrap();
            let ev_d = pen_event_at(&s, 1, PenPhase::Down, [400., 500.], t0, 1.0, SampleFlags::PRIMARY);
            s.pen(ev_d);
            s.frame(t0, t0).unwrap();
            s.frame(t0 + 120_000_000, t0 + 120_000_000).unwrap();
            let size_ref = s.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().edit;
            let cid = UiSession::<Recorder>::test_contact_id(801);
            assert!(s.dispatch(ControlInput::down(size_ref, cid, s.state.phone.turn_generation, size_act(ContactPhase::Down, Some(20.0)))).unwrap().control_admitted);
            assert!(s.dispatch(ControlInput::moved(cid, size_act(ContactPhase::Move, Some(40.0)))).unwrap().control_admitted);
            s.frame(t0 + 150_000_000, t0 + 150_000_000).unwrap();
            assert!(s.dispatch(ControlInput::cancel(cid)).unwrap().control_admitted);
            let ev_m = pen_event_at(&s, 2, PenPhase::Move, [460., 500.], t0 + 160_000_000, 1.0, SampleFlags::PRIMARY);
            let ev_u = pen_event_at(&s, 3, PenPhase::Up, [460., 500.], t0 + 170_000_000, 1.0, SampleFlags::PRIMARY);
            s.pen(ev_m);
            s.pen(ev_u);
            settle_frames(&mut s, t0 + 180_000_000);
            s.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);

            let live_dabs = canvas_dabs(&s);
            let match_tip = |d: &layer_render::Dab| if child_only { d.is_second_tip() } else { !d.is_second_tip() };
            assert!(live_dabs.iter().any(|d| match_tip(d) && (d.radii[0] * 2.0 - 40.0).abs() < 1.0), "child_only={child_only}: timed print at 40");
            assert!(live_dabs.iter().rev().find(|d| match_tip(d)).is_some_and(|d| (d.radii[0] * 2.0 - 20.0).abs() < 1.0), "child_only={child_only}: return to 20 on real Move");

            let recs = layer_engine::recording::read(s.engine.recording.lock().unwrap().bytes().unwrap().as_slice()).unwrap();
            let mut timed_by_ord: std::collections::BTreeMap<u32, (Vec<layer_core::TimedInkChange>, u32)> = Default::default();
            let mut ink_by_ord: std::collections::BTreeMap<u32, layer_core::StrokeInk> = Default::default();
            for r in &recs {
                match *r {
                    layer_engine::recording::Record::TimedInk { ordinal, silence_micros, entry, .. } => {
                        let slot = timed_by_ord.entry(ordinal).or_default();
                        if let Some(e) = entry { slot.0.push(e); }
                        slot.1 = slot.1.max(silence_micros);
                    }
                    layer_engine::recording::Record::Ink { ordinal, ink, .. } => { ink_by_ord.insert(ordinal, ink); }
                    _ => {}
                }
            }
            let mut rep = page_session();
            rep.engine.set_brush(brush_at_down).unwrap();
            settle_frames(&mut rep, 10_000_000);
            rep.engine.backend_mut().canvas_batches.clear();
            rep.pen.push(ev_d).unwrap();
            rep.engine.capture_queued_contact(ev_d);
            if let Some((entries, silence)) = timed_by_ord.get(&0) {
                rep.engine.queue_timed_ink_replay(ev_d, entries.clone(), *silence);
            }
            rep.pen.push(ev_m).unwrap();
            rep.engine.capture_queued_contact(ev_m);
            if let Some(&ink) = ink_by_ord.get(&1) { rep.engine.queue_ink_change(ev_m, ink); }
            rep.pen.push(ev_u).unwrap();
            rep.engine.capture_queued_contact(ev_u);
            if let Some(&ink) = ink_by_ord.get(&2) { rep.engine.queue_ink_change(ev_u, ink); }
            settle_frames(&mut rep, t0 + 180_000_000);
            let rep_dabs = canvas_dabs(&rep);
            let sig = |ds: &[layer_render::Dab]| ds.iter().map(|d| (d.is_second_tip(), (d.center.x * 10.0).round() as i32, (d.radii[0] * 10.0).round() as i32)).collect::<Vec<_>>();
            assert_eq!(sig(&rep_dabs), sig(&live_dabs), "recording replay matches live print and return (child_only={child_only})");
        }

        let mut withdrawn = page_session();
        configure_spray(&mut withdrawn, false);
        let t0 = 1_000_000_000u64;
        withdrawn.engine.recording.lock().unwrap().start("test").unwrap();
        withdrawn.pen(pen_event_at(&withdrawn, 1, PenPhase::Down, [400., 500.], t0, 1.0, SampleFlags::PRIMARY));
        withdrawn.frame(t0, t0).unwrap();
        let size_ref = withdrawn.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().edit;
        let cid = UiSession::<Recorder>::test_contact_id(802);
        assert!(withdrawn.dispatch(ControlInput::down(size_ref, cid, withdrawn.state.phone.turn_generation, size_act(ContactPhase::Down, Some(20.0)))).unwrap().control_admitted);
        assert!(withdrawn.dispatch(ControlInput::moved(cid, size_act(ContactPhase::Move, Some(40.0)))).unwrap().control_admitted);
        assert!(withdrawn.dispatch(ControlInput::cancel(cid)).unwrap().control_admitted);
        withdrawn.pen(pen_event_at(&withdrawn, 2, PenPhase::Move, [460., 500.], t0 + 10_000_000, 1.0, SampleFlags::PRIMARY));
        withdrawn.pen(pen_event_at(&withdrawn, 3, PenPhase::Up, [460., 500.], t0 + 20_000_000, 1.0, SampleFlags::PRIMARY));
        settle_frames(&mut withdrawn, t0 + 30_000_000);
        withdrawn.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        let recs = layer_engine::recording::read(withdrawn.engine.recording.lock().unwrap().bytes().unwrap().as_slice()).unwrap();
        assert!(!recs.iter().any(|r| matches!(r, layer_engine::recording::Record::Ink { .. } | layer_engine::recording::Record::TimedInk { entry: Some(_), .. })), "withdrawn before first due tick records no change");

        let mut lifted = page_session();
        configure_spray(&mut lifted, false);
        lifted.pen(pen_event_at(&lifted, 1, PenPhase::Down, [400., 500.], t0, 1.0, SampleFlags::PRIMARY));
        lifted.pen(pen_event_at(&lifted, 2, PenPhase::Up, [400., 500.], t0 + 10_000_000, 1.0, SampleFlags::PRIMARY));
        lifted.dispatch(UiAction::SetBrushSize { value: 40.0 }).unwrap();
        settle_frames(&mut lifted, t0 + 150_000_000);
        assert!(canvas_dabs(&lifted).iter().all(|d| d.radii[0] * 2.0 < 30.0), "no change after lift");

        let mut queued = page_session();
        configure_spray(&mut queued, false);
        queued.renderer_mut().painting_unready = true;
        queued.pen(pen_event_at(&queued, 1, PenPhase::Down, [400., 500.], t0, 1.0, SampleFlags::PRIMARY));
        let size_ref = queued.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().edit;
        let cid = UiSession::<Recorder>::test_contact_id(803);
        assert!(queued.dispatch(ControlInput::down(size_ref, cid, queued.state.phone.turn_generation, size_act(ContactPhase::Down, Some(20.0)))).unwrap().control_admitted);
        assert!(queued.dispatch(ControlInput::moved(cid, size_act(ContactPhase::Move, Some(40.0)))).unwrap().control_admitted);
        queued.renderer_mut().painting_unready = false;
        queued.frame(t0 + 10_000_000, t0 + 10_000_000).unwrap();
        queued.frame(t0 + 140_000_000, t0 + 140_000_000).unwrap();
        queued.pen(pen_event_at(&queued, 2, PenPhase::Up, [400., 500.], t0 + 150_000_000, 1.0, SampleFlags::PRIMARY));
        settle_frames(&mut queued, t0 + 160_000_000);
        assert!(canvas_dabs(&queued).iter().any(|d| (d.radii[0] * 2.0 - 40.0).abs() < 1.0), "queued Down delivers held ink once ready");

        let mut fifo = page_session();
        configure_spray(&mut fifo, false);
        fifo.engine.recording.lock().unwrap().start("test").unwrap();
        fifo.pen(pen_event_at(&fifo, 1, PenPhase::Down, [400., 500.], t0, 1.0, SampleFlags::PRIMARY));
        let filler = pen_event_at(&fifo, 50, PenPhase::Hover, [400., 500.], t0 + 1_000_000, 0.0, SampleFlags::PRIMARY);
        while fifo.pen.free_slots() > 0 { fifo.pen.push(filler).unwrap(); }
        fifo.pen(pen_event_at(&fifo, 2, PenPhase::Move, [440., 500.], t0 + 10_000_000, 1.0, SampleFlags::PRIMARY));
        assert!(!fifo.deferred_edits.is_empty(), "Move 1 waits behind full FIFO");
        let size_ref = fifo.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().edit;
        let cid = UiSession::<Recorder>::test_contact_id(804);
        assert!(fifo.dispatch(ControlInput::down(size_ref, cid, fifo.state.phone.turn_generation, size_act(ContactPhase::Down, Some(20.0)))).unwrap().control_admitted);
        assert!(fifo.dispatch(ControlInput::moved(cid, size_act(ContactPhase::Move, Some(40.0)))).unwrap().control_admitted);
        fifo.frame(t0 + 20_000_000, t0 + 20_000_000).unwrap();
        fifo.frame(t0 + 150_000_000, t0 + 150_000_000).unwrap();
        fifo.pen(pen_event_at(&fifo, 3, PenPhase::Move, [480., 500.], t0 + 160_000_000, 1.0, SampleFlags::PRIMARY));
        fifo.pen(pen_event_at(&fifo, 4, PenPhase::Up, [480., 500.], t0 + 170_000_000, 1.0, SampleFlags::PRIMARY));
        settle_frames(&mut fifo, t0 + 180_000_000);
        fifo.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        assert_eq!(final_leg_recording(&fifo), (20.0, vec![(2, 40.0)]), "full FIFO held ink does not overtake waiting Move 1");

        let mut ren = page_session();
        configure_spray(&mut ren, false);
        ren.configure_workspace_manager(ManagedWorkspace {
            id: "test".into(), name: "Painting".into(), baseline: crate::durable_layout(&ren.state.workspace.layout),
            switcher: Vec::new(), switcher_phone_grids: Default::default(), choices: Vec::new(),
        }).unwrap();
        ren.dispatch(UiAction::BrushLibrary { action: BrushLibraryAction::RenameLibrary { library: LibraryKey::Main, name: "Desk".into() } }).unwrap();
        ren.engine.recording.lock().unwrap().start("test").unwrap();
        ren.pen(pen_event_at(&ren, 1, PenPhase::Down, [400., 500.], t0, 1.0, SampleFlags::PRIMARY));
        ren.frame(t0, t0).unwrap();
        let size_ref = ren.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().edit;
        let cid = UiSession::<Recorder>::test_contact_id(805);
        assert!(ren.dispatch(ControlInput::down(size_ref, cid, ren.state.phone.turn_generation, size_act(ContactPhase::Down, Some(20.0)))).unwrap().control_admitted);
        assert!(ren.dispatch(ControlInput::moved(cid, size_act(ContactPhase::Move, Some(40.0)))).unwrap().control_admitted);
        assert!(ren.dispatch(ControlInput::up(cid, size_act(ContactPhase::Up, Some(40.0)))).unwrap().control_admitted);
        ren.frame(t0 + 130_000_000, t0 + 130_000_000).unwrap();
        assert!(canvas_dabs(&ren).iter().any(|d| (d.radii[0] * 2.0 - 40.0).abs() < 1.0), "projected spray prints 40 before rename reply");
        let op = ren.state.requests.iter().rev().find_map(|r| match &r.kind {
            HostRequestKind::Workspace { command: crate::WorkspaceCommand::BrushLibraryOp { op } } => Some(op.clone()),
            _ => None,
        }).unwrap();
        let loc = ren.localization().clone();
        let receipt = op.apply(&mut ren.tools.snapshot(), &mut ren.state.tool_slots.clone(), &loc).unwrap();
        ren.apply_accepted_brush_op(None, None, receipt).unwrap();
        ren.pen(pen_event_at(&ren, 2, PenPhase::Move, [460., 500.], t0 + 140_000_000, 1.0, SampleFlags::PRIMARY));
        ren.pen(pen_event_at(&ren, 3, PenPhase::Up, [460., 500.], t0 + 150_000_000, 1.0, SampleFlags::PRIMARY));
        settle_frames(&mut ren, t0 + 160_000_000);
        ren.engine.recording.lock().unwrap().stop(layer_engine::recording::StopReason::Manual);
        assert_eq!(final_leg_recording(&ren), (20.0, vec![(1, 40.0)]), "rename reply adds no duplicate change");

        let mut redir = page_session();
        put_perspective(&mut redir, PerspectivePreset::TwoPoint);
        configure_spray(&mut redir, false);
        let unit = redir.ruler_unit();
        let start = [400., 700.];
        let hook = [start[0] + 10. * unit, start[1] - 3. * unit];
        let steer = [start[0] + 3. * unit, start[1] - 42. * unit];
        let end = [start[0], start[1] - 110. * unit];
        redir.pen(pen_event_at(&redir, 10, PenPhase::Down, start, t0, 1.0, SampleFlags::PRIMARY));
        redir.pen(pen_event_at(&redir, 11, PenPhase::Move, hook, t0 + 10_000_000, 1.0, SampleFlags::PRIMARY));
        redir.frame(t0 + 10_000_000, t0 + 10_000_000).unwrap();
        let size_ref = redir.test_controls().resolve_toolbar_slider(ToolbarNumericBinding::BrushSize).unwrap().edit;
        let cid = UiSession::<Recorder>::test_contact_id(806);
        assert!(redir.dispatch(ControlInput::down(size_ref, cid, redir.state.phone.turn_generation, size_act(ContactPhase::Down, Some(20.0)))).unwrap().control_admitted);
        assert!(redir.dispatch(ControlInput::moved(cid, size_act(ContactPhase::Move, Some(40.0)))).unwrap().control_admitted);
        redir.frame(t0 + 130_000_000, t0 + 130_000_000).unwrap();
        redir.pen(pen_event_at(&redir, 12, PenPhase::Move, steer, t0 + 140_000_000, 1.0, SampleFlags::PRIMARY));
        redir.frame(t0 + 140_000_000, t0 + 140_000_000).unwrap();
        assert_ne!(redir.rulers.choosing.active.as_ref().unwrap().active_down_seq, 10);
        assert!(redir.dispatch(ControlInput::moved(cid, size_act(ContactPhase::Move, Some(56.0)))).unwrap().control_admitted);
        redir.frame(t0 + 260_000_000, t0 + 260_000_000).unwrap();
        assert!(redir.dispatch(ControlInput::cancel(cid)).unwrap().control_admitted);
        redir.pen(pen_event_at(&redir, 13, PenPhase::Move, end, t0 + 270_000_000, 1.0, SampleFlags::PRIMARY));
        redir.pen(pen_event_at(&redir, 14, PenPhase::Up, end, t0 + 280_000_000, 1.0, SampleFlags::PRIMARY));
        settle_frames(&mut redir, t0 + 290_000_000);
        let rdabs = canvas_dabs(&redir);
        assert!(rdabs.iter().any(|d| (d.radii[0] * 2.0 - 56.0).abs() < 1.0), "redirect rebinds live slider held ink to new key");
        assert!(rdabs.last().is_some_and(|d| (d.radii[0] * 2.0 - 20.0).abs() < 1.0), "cancel after redirect returns to 20");
    }
}
