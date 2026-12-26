use crate::*;
use layer_core::{Point, RulerConstraint};
use layer_engine::{PenEvent, PenPhase, SampleFlags};
use layer_render::CanvasRenderer;
use std::collections::BTreeSet;

const RECHOOSE_FAR_PX: f32 = 14.;
pub(super) const RECHOOSE_REST_PX: f32 = 9.;
const RECHOOSE_DISCARD_PX: f32 = 7.;
const RECHOOSE_STILL_PX: f32 = 2.5;
const RECHOOSE_REST_NS: u64 = 170_000_000;

#[derive(Clone, Copy, Default)]
pub(super) struct ReturnToStart {
    far: bool,
    rest: Option<(Point, Option<u64>)>,
}
impl ReturnToStart {
    pub(super) fn from_distance(dist_px: f32) -> Self { Self { far: dist_px > RECHOOSE_FAR_PX, rest: None } }
    pub(super) fn sample(&mut self, pos: Point, dist_px: f32, px_per_unit: f32) {
        if dist_px > RECHOOSE_FAR_PX {
            (self.far, self.rest) = (true, None);
        } else if self.far && dist_px < RECHOOSE_REST_PX {
            if self.rest.is_none_or(|(anchor, _)| pos.distance(anchor) * px_per_unit > RECHOOSE_STILL_PX) { self.rest = Some((pos, None)); }
        } else {
            self.rest = None;
        }
    }
    pub(super) fn deadline(&self) -> Option<Option<u64>> {
        self.far.then(|| self.rest.map(|(_, since)| since.map(|at| at.saturating_add(RECHOOSE_REST_NS)))).flatten()
    }
    pub(super) fn advance(&mut self, now_ns: u64) -> bool {
        let Some((_, since)) = self.far.then_some(&mut self.rest).and_then(Option::as_mut) else { return false };
        now_ns.saturating_sub(*since.get_or_insert(now_ns)) >= RECHOOSE_REST_NS
    }
    pub(super) fn discards(&self, dist_px: f32) -> bool { self.far && dist_px < RECHOOSE_DISCARD_PX }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RechooseTarget { Paint, VectorLine, VectorErase }

enum RechoosePhase {
    Drawing { back: ReturnToStart, estimated: BTreeSet<u64> },
    Held { tap: bool },
}

struct PerspectiveRechoose {
    device_id: u64,
    first: PenEvent,
    orig_first_seq: u64,
    active_down_seq: u64,
    last_ts: u64,
    constraint: RulerConstraint,
    target: RechooseTarget,
    phase: RechoosePhase,
}

pub(super) struct RulerChoosing { active: Option<PerspectiveRechoose>, next_seq: u64 }
impl Default for RulerChoosing {
    fn default() -> Self { Self { active: None, next_seq: 1 << 62 } }
}

impl<B: CanvasRenderer> UiSession<B> {
    pub(super) fn rechoose_target(&self, event: &PenEvent) -> Option<RechooseTarget> {
        let r = self.rulers.choosing.active.as_ref()?;
        (r.device_id == event.device_id && (event.phase != PenPhase::Down || event.flags.contains(SampleFlags::PREDICTED))).then_some(r.target)
    }
    pub(super) fn held_perspective_constraint(&self) -> Option<RulerConstraint> {
        self.rulers.choosing.active.as_ref().filter(|r| matches!(r.phase, RechoosePhase::Held { .. })).map(|r| r.constraint)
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
        if let Some(RechoosePhase::Drawing { back, .. }) = self.rulers.choosing.active.as_ref().map(|r| &r.phase)
            && let Some(deadline) = back.deadline()
        {
            return Some(deadline);
        }
        self.ruler_edge_deadline().or_else(|| self.shape_drag_deadline())
    }
    pub(super) fn advance_perspective_rechoose(&mut self, now_ns: u64) -> bool {
        let expired = self.rulers.choosing.active.as_mut().is_some_and(|r| {
            let RechoosePhase::Drawing { back, .. } = &mut r.phase else { return false };
            back.advance(now_ns)
        });
        (expired && self.withdraw_perspective_rechoose().is_ok())
            || self.advance_ruler_edge(now_ns)
            || self.advance_shape_drag(now_ns)
    }
    fn withdraw_perspective_rechoose(&mut self) -> Result<(), PenEvent> {
        let Some(r) = self.rulers.choosing.active.as_ref() else { return Ok(()) };
        if matches!(r.phase, RechoosePhase::Held { .. }) { return Ok(()); }
        let (target, first, last_ts) = (r.target, r.first, r.last_ts);
        let cancel = self.rechoose_cancel_event(first, last_ts);
        self.deliver_paint_event(target, cancel)?;
        if let Some(r) = self.rulers.choosing.active.as_mut() { r.phase = RechoosePhase::Held { tap: false }; }
        self.pen_contact = true;
        self.layer_interaction.changed = true;
        Ok(())
    }
    pub(super) fn cancel_perspective_rechoose(&mut self) -> bool {
        let Some(r) = self.rulers.choosing.active.take() else { return false };
        match r.phase {
            RechoosePhase::Held { .. } => self.pen_contact = false,
            RechoosePhase::Drawing { .. } => {
                let cancel = self.rechoose_cancel_event(r.first, r.last_ts);
                let _ = self.deliver_paint_event(r.target, cancel);
                if r.target == RechooseTarget::Paint { self.pen_contact = false; }
            }
        }
        true
    }
    pub(super) fn rechoose_correction(&mut self, mut event: PenEvent) -> Option<PenEvent> {
        let Some(r) = self.rulers.choosing.active.as_mut() else { return Some(event) };
        if event.device_id != r.device_id { return Some(event); }
        if event.sequence == r.orig_first_seq {
            r.first.surface_position = event.surface_position;
            r.first.pressure = event.pressure;
            r.first.tilt_radians = event.tilt_radians;
            r.first.twist_radians = event.twist_radians;
            r.first.distance = event.distance;
            r.first.flags = SampleFlags((r.first.flags.0 & !SampleFlags::ESTIMATED.0) | (event.flags.0 & SampleFlags::ESTIMATED.0));
            if matches!(r.phase, RechoosePhase::Held { .. }) { return None; }
            event.sequence = r.active_down_seq;
            return Some(event);
        }
        match &mut r.phase {
            RechoosePhase::Drawing { estimated, .. } if estimated.contains(&event.sequence) => {
                if !event.flags.contains(SampleFlags::ESTIMATED) { estimated.remove(&event.sequence); }
                Some(event)
            }
            _ => None,
        }
    }
    pub(super) fn rechoose_pen(&mut self, target: RechooseTarget, event: PenEvent) -> Result<(), PenEvent> {
        let predicted = event.flags.contains(SampleFlags::PREDICTED);
        if event.phase == PenPhase::Down && !predicted {
            if let Some(r) = self.rulers.choosing.active.as_ref() {
                if r.device_id != event.device_id {
                    return if matches!(r.phase, RechoosePhase::Held { .. }) { Ok(()) } else { self.deliver_paint_event(target, event) };
                }
                if matches!(r.phase, RechoosePhase::Held { .. }) { self.pen_contact = false; }
                self.rulers.choosing.active = None;
            }
            let constraint = (self.rulers.visible && self.rulers.snapping).then(|| {
                let origin = self.state.camera.input_transform().map(event.surface_position);
                layer_core::choose_ruler(self.engine.document().working_rulers(), origin, self.ruler_reach(), Some((self.page_size().x, self.ruler_unit())))
            }).flatten().filter(|snap| snap.has_choices() || snap.has_grid_snap());
            let accepted = match target {
                RechooseTarget::Paint => self.engine.stroke_refusal(&event).is_none(),
                RechooseTarget::VectorLine => self.vector_drawing_layer().is_some_and(|l| !self.engine.document().is_locked(l)),
                RechooseTarget::VectorErase => self.vector_erasing_layer(self.erasing_event(&event)).is_some_and(|l| !self.engine.document().is_locked(l)),
            };
            if accepted && let Some(constraint) = constraint.filter(|snap| snap.has_grid_snap()) {
                self.rulers.choosing.active = Some(PerspectiveRechoose {
                    device_id: event.device_id, first: event, orig_first_seq: event.sequence, active_down_seq: event.sequence,
                    last_ts: event.timestamp_ns, constraint, target, phase: RechoosePhase::Held { tap: true },
                });
                self.pen_contact = true;
                self.layer_interaction.changed = true;
                return Ok(());
            }
            self.deliver_paint_event(target, event)?;
            let started = match target {
                RechooseTarget::Paint => accepted,
                RechooseTarget::VectorLine => self.vector_lines.active(),
                RechooseTarget::VectorErase => self.vector_lines.erasing(),
            };
            if started && let Some(constraint) = constraint {
                self.rulers.choosing.active = Some(PerspectiveRechoose {
                    device_id: event.device_id, first: event, orig_first_seq: event.sequence, active_down_seq: event.sequence,
                    last_ts: event.timestamp_ns, constraint, target,
                    phase: RechoosePhase::Drawing { back: ReturnToStart::default(), estimated: BTreeSet::new() },
                });
            }
            return Ok(());
        }
        let Some(r) = self.rulers.choosing.active.as_ref() else { return self.deliver_paint_event(target, event) };
        if r.device_id != event.device_id {
            return if matches!(r.phase, RechoosePhase::Held { .. }) { Ok(()) } else { self.deliver_paint_event(target, event) };
        }
        let (target, held_tap, start_surface) = (r.target, match r.phase { RechoosePhase::Held { tap } => Some(tap), _ => None }, r.first.surface_position);
        if predicted { return if held_tap.is_some() { Ok(()) } else { self.deliver_paint_event(target, event) }; }
        let scale = self.surface_scale().max(1e-6);
        match event.phase {
            PenPhase::Move => {
                let dist_px = event.surface_position.distance(start_surface) / scale;
                if let Some(tap) = held_tap {
                    if dist_px <= if tap { layer_core::PERSPECTIVE_CHOOSE_PX } else { RECHOOSE_REST_PX } {
                        if let Some(r) = self.rulers.choosing.active.as_mut() { r.last_ts = r.last_ts.max(event.timestamp_ns); }
                        return Ok(());
                    }
                    let override_ruler = r.constraint.has_grid_snap().then(|| {
                        let mut resolved = r.constraint;
                        resolved.resolve_at(self.state.camera.input_transform().map(event.surface_position), 1. / self.ruler_unit().max(1e-6));
                        resolved
                    });
                    if override_ruler.is_some_and(|c| c.direction.is_none() && c.curve().is_none()) {
                        if let Some(r) = self.rulers.choosing.active.as_mut() { r.last_ts = r.last_ts.max(event.timestamp_ns); }
                        return Ok(());
                    }
                    if target == RechooseTarget::Paint && self.engine.live_edit_settle_pending() { return Err(event); }
                    let (ts, first) = (event.timestamp_ns.max(r.last_ts), r.first);
                    let down_seq = self.alloc_rechoose_seq();
                    let down = PenEvent { phase: PenPhase::Down, timestamp_ns: ts, sequence: down_seq, view_revision: event.view_revision, flags: SampleFlags(first.flags.0 & !SampleFlags::CORRECTION.0), ..first };
                    if let Some(chosen) = override_ruler { self.engine.set_ruler_override(down_seq, chosen); }
                    self.deliver_paint_event(target, down).map_err(|_| { self.engine.take_ruler_override(down_seq); event })?;
                    if target != RechooseTarget::Paint { self.pen_contact = false; }
                    if let Some(r) = self.rulers.choosing.active.as_mut() {
                        let mut estimated = BTreeSet::new();
                        if event.flags.contains(SampleFlags::ESTIMATED) { estimated.insert(event.sequence); }
                        r.active_down_seq = down_seq;
                        r.last_ts = ts;
                        r.phase = RechoosePhase::Drawing { back: ReturnToStart::from_distance(dist_px), estimated };
                    }
                    return self.deliver_paint_event(target, PenEvent { timestamp_ns: ts, ..event });
                }
                if let Some(r) = self.rulers.choosing.active.as_mut() {
                    r.last_ts = r.last_ts.max(event.timestamp_ns);
                    let can_rechoose = r.constraint.has_choices();
                    if let RechoosePhase::Drawing { back, estimated } = &mut r.phase {
                        if can_rechoose { back.sample(event.surface_position, dist_px, 1. / scale); }
                        if event.flags.contains(SampleFlags::ESTIMATED) { estimated.insert(event.sequence); }
                    }
                }
                self.deliver_paint_event(target, event)
            }
            PenPhase::Up | PenPhase::Cancel => {
                let r = self.rulers.choosing.active.take().unwrap();
                match r.phase {
                    RechoosePhase::Held { tap: true } if event.phase == PenPhase::Up => {
                        self.pen_contact = false;
                        if self.deliver_paint_event(r.target, r.first).is_err() {
                            self.rulers.choosing.active = Some(r);
                            self.pen_contact = true;
                            return Err(event);
                        }
                        if r.target != RechooseTarget::Paint { self.pen_contact = false; }
                        self.deliver_paint_event(r.target, event)
                    }
                    RechoosePhase::Held { .. } => { self.pen_contact = false; Ok(()) }
                    RechoosePhase::Drawing { back, .. } if event.phase == PenPhase::Up && r.constraint.has_choices() && back.discards(event.surface_position.distance(start_surface) / scale) => {
                        let cancel = self.rechoose_cancel_event(event, event.timestamp_ns.max(r.last_ts));
                        self.deliver_paint_event(r.target, cancel)
                    }
                    RechoosePhase::Drawing { .. } => self.deliver_paint_event(r.target, event),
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
            let strong = segments.iter().filter(|seg| guide_alpha(seg) >= 0.99).count();
            let faint = segments.iter().filter(|seg| guide_alpha(seg) < 0.5).count();
            (strong, faint)
        };
        let (strong, faint) = hover(&mut s, [400., 350.]);
        assert_eq!(strong, 4, "horizon + 3 hover directions");
        assert!(faint >= 10, "fan lines are much fainter than lines at the pen");

        s.interaction.facts.popup_open = true;
        assert_eq!(hover(&mut s, [400., 350.]).0, 1, "only horizon when cursor is hidden");
        s.interaction.facts.popup_open = false;

        if let RulerGeometry::Perspective(ref mut p) = ruler.geometry {
            p.off.set(1, true);
        }
        s.layer_edit(s.engine.document().ruler_edit(vec![ruler]).unwrap()).unwrap();
        assert_eq!(hover(&mut s, [400., 350.]).0, 3, "horizon + 2 enabled directions");

        let straight = Ruler::new(
            layer_core::authored::PortableId::random(),
            RulerGeometry::Straight { start: Point { x: 200., y: 350. }, end: Point { x: 800., y: 350. } },
        );
        s.layer_edit(s.engine.document().ruler_edit(vec![ruler, straight]).unwrap()).unwrap();
        assert_eq!(hover(&mut s, [400., 350.]).0, 2, "horizon + straight ruler with no duplicate hover line");
        assert_eq!(hover(&mut s, [400., 650.]).0, 4, "away from straight ruler, perspective directions return");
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
        assert!(!s.engine.has_active_stroke());
        assert!(s.pen_contact && !s.canvas_idle());
        assert_eq!(s.stroke_lifecycle(), StrokeLifecycle::ContactHeld);
        assert!(!s.can_park_document() && !s.recovery_document().busy);
        let capture = s.capture_session().unwrap();
        assert_eq!(capture.artwork().artwork.paint, before_doc.paint, "recovery copy while held equals drawing without stroke");
        assert_eq!(s.engine.document().artwork, before_doc);
        assert_eq!(s.engine.checkpoint(), before_checkpoint);
        assert!(s.dispatch(UiAction::Invoke { command: CommandId::Ruler }).is_err());
        assert!(s.dispatch(UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Move } }).is_err());

        let mut overlay = Vec::new();
        s.append_ruler_overlay(&mut overlay);
        assert_eq!(overlay.iter().filter(|seg| (seg.distance as u32 & 63) >= 62).count(), 4, "horizon + 3 held directions");

        let mut other = pen_event_at(&s, 50, PenPhase::Down, [600., 600.], t0 + 200_000_000, 0.5, SampleFlags::PRIMARY);
        other.device_id = 2;
        s.pen(other);
        assert!(!s.engine.has_active_stroke());

        s.pen(pen_event_at(&s, 13, PenPhase::Move, [start[0], start[1] - 40. * unit], t0 + 205_000_000, 0.6, SampleFlags::PREDICTED));
        assert!(!s.engine.has_active_stroke());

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
        assert!(!s.engine.has_active_stroke() && s.held_perspective_constraint().is_some(), "late frame withdraws in one step");
        assert!(key(&mut s, "Escape", true, false, false).handled);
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

        invoke(&mut s, CommandId::Undo);
        settle_frames(&mut s, t1 + 200_000_000);
        let undo_with_redo = s.engine.undo_len();
        let redo_before = s.engine.redo_len();
        assert_eq!(redo_before, 1);
        let t2 = t1 + 500_000_000;
        s.pen(pen_event_at(&s, 30, PenPhase::Down, start, t2, 0.7, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 31, PenPhase::Move, [start[0] + 40. * unit, start[1]], t2 + 10_000_000, 0.7, SampleFlags::PRIMARY));
        s.frame(t2 + 10_000_000, t2 + 10_000_000).unwrap();
        s.pen(pen_event_at(&s, 32, PenPhase::Move, [start[0] + 3. * unit, start[1]], t2 + 20_000_000, 0.7, SampleFlags::PRIMARY));
        s.pen(pen_event_at(&s, 33, PenPhase::Up, [start[0] + 3. * unit, start[1]], t2 + 30_000_000, 0.7, SampleFlags::PRIMARY));
        settle_frames(&mut s, t2 + 40_000_000);
        assert_eq!(s.engine.undo_len(), undo_with_redo);
        assert_eq!(s.engine.redo_len(), redo_before);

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
        assert!(!s.engine.has_active_stroke() && s.held_perspective_constraint().is_some(), "7px tremble stays held inside rest circle");
        s.pen(pen_event_at(&s, 94, PenPhase::Up, rest_pt, t_tremble + 240_000_000, 0.7, SampleFlags::PRIMARY));
        settle_frames(&mut s, t_tremble + 250_000_000);
        assert_eq!(s.engine.undo_len(), undo_before_tremble);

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
                        RulerGeometry::Straight { start: Point { x: 400., y: 200. }, end: Point { x: 400., y: 800. } },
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
        for kind in [RulerKind::Straight, RulerKind::Parallel, RulerKind::Radial, RulerKind::Perspective] {
            let mut s = page_session();
            layer(&mut s, LayerAction::NewVector);
            let target = s.engine.document().working.occurrence.unwrap();
            match kind {
                RulerKind::Perspective => { put_perspective(&mut s, PerspectivePreset::OnePoint); }
                RulerKind::Radial => {
                    let r = Ruler::new(layer_core::authored::PortableId::random(), RulerGeometry::Radial { center: Point { x: 200., y: 500. } });
                    s.layer_edit(s.engine.document().ruler_edit(vec![r]).unwrap()).unwrap();
                }
                _ => {
                    let r = Ruler::new(layer_core::authored::PortableId::random(), RulerGeometry::from_drag(kind, Point { x: 100., y: 500. }, Point { x: 900., y: 500. }));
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
            assert_eq!(remaining, [2], "{kind:?}");
        }
    }

    #[test]
    fn perspective_rechoose_equals_lifting_and_pressing_again_across_all_modes() {
        let run_pair = |setup: &dyn Fn(&mut UiSession<Recorder>)| -> (UiSession<Recorder>, UiSession<Recorder>) {
            let mut a = page_session();
            let mut b = page_session();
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
            assert!(!a.engine.has_active_stroke() && a.held_perspective_constraint().is_some());

            b.pen(pen_event_at(&b, 10, PenPhase::Down, start, t0, 0.75, SampleFlags::PRIMARY));
            b.pen(pen_event_at(&b, 11, PenPhase::Move, dir1, t0 + 15_000_000, 0.75, SampleFlags::PRIMARY));
            b.frame(t0 + 15_000_000, t0 + 15_000_000).unwrap();
            b.pen(pen_event_at(&b, 12, PenPhase::Move, start, t0 + 30_000_000, 0.75, SampleFlags::PRIMARY));
            b.pen(pen_event_at(&b, 13, PenPhase::Up, start, t0 + 35_000_000, 0.75, SampleFlags::PRIMARY));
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
        sb.pen(pen_event_at(&sb, 13, PenPhase::Up, start, t0 + 35_000_000, 0.75, SampleFlags::PRIMARY));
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
}
